//! How busy a server is: processor, memory, disks, GPUs and the user's own programs. Linux only.
//!
//! One small script waits for a line of input, prints a reading, and waits again. When the
//! channel closes its input ends and so does the script, so nothing is left running.

use std::sync::Arc;
use std::time::Duration;

use bytes::Bytes;
use russh::client::Msg;
use russh::{Channel, ChannelMsg};
use serde::Serialize;
use tokio_util::sync::CancellationToken;

use super::connect::Connection;
use super::shell::End;
use super::{Event, Sink};
use crate::error::{AppError, Code, Result};
use crate::validate::printable;

const EVERY: u64 = 2;
/// Only programs that have run for a while are listed, in seconds.
const LASTING: u64 = 60;
const MOST_LINES: usize = 6000;
const END: &str = "@end";
const SCRIPT: &str = r#"sh -c 'LC_ALL=C; export LC_ALL; [ -r /proc/stat ] || { echo @none; uname -s; exit 0; }; g=$(command -v nvidia-smi 2>/dev/null); echo "@cores $(grep -c ^processor /proc/cpuinfo)"; while IFS= read -r _; do grep "^cpu " /proc/stat; echo "@load $(cat /proc/loadavg)"; echo "@up $(cat /proc/uptime)"; grep -E "^(MemTotal|MemAvailable|MemFree|Buffers|Cached|SwapTotal|SwapFree):" /proc/meminfo; sed -n "s/^ *\([^ :]*\): */@net \1 /p" /proc/net/dev; df -kP 2>/dev/null | sed -n "s/^\/dev/@disk \/dev/p"; [ -n "$g" ] && "$g" --query-gpu=index,name,utilization.gpu,memory.used,memory.total,temperature.gpu --format=csv,noheader,nounits 2>/dev/null | sed "s/^/@gpu /"; p=$(ps -u "$(id -u)" -o pid=,ppid=,etimes=,pcpu=,args= 2>/dev/null) && { echo @programs; printf "%s\n" "$p" | cut -c1-300 | head -n 3000 | sed "s/^ */@ps /"; }; echo @end; done'"#;

#[derive(Debug, Clone, Default, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stats {
    pub cores: u32,
    /// Percent, across all cores. Missing in the first reading.
    pub cpu: Option<f32>,
    pub load: [f32; 3],
    pub uptime_secs: u64,
    /// Bytes.
    pub memory_used: u64,
    pub memory_total: u64,
    pub swap_used: u64,
    pub swap_total: u64,
    /// Bytes each second.
    pub net_in: Option<u64>,
    pub net_out: Option<u64>,
    pub disks: Vec<Disk>,
    pub gpus: Vec<Gpu>,
    /// The user's own programs that have run for a while, the busiest first. Missing if the server
    /// did not say, which is not the same as none.
    pub programs: Option<Vec<Program>>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Program {
    pub pid: u32,
    pub secs: u64,
    /// Of one core.
    pub percent: f32,
    pub command: String,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    pub mount: String,
    pub used: u64,
    pub total: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Gpu {
    pub index: u32,
    pub name: String,
    pub percent: Option<f32>,
    pub memory_used: Option<u64>,
    pub memory_total: Option<u64>,
    pub degrees: Option<f32>,
}

/// Running totals from the last reading, to work out rates.
#[derive(Default)]
struct Before {
    busy: u64,
    all: u64,
    net: Option<(u64, u64)>,
}

/// Whether someone may be waiting for this to end. Shells and services are always there.
fn is_work(command: &str) -> bool {
    const SHELLS: [&str; 8] = ["sh", "bash", "zsh", "fish", "dash", "ksh", "tcsh", "csh"];
    const STANDING: [&str; 16] = [
        "systemd", "(sd-pam)", "sshd", "sshd-session", "sftp-server", "ssh-agent", "gpg-agent", "dbus-daemon", "dbus-broker", "tmux", "screen", "login", "su", "pipewire", "wireplumber", "ps",
    ];
    let mut words = command.split_whitespace();
    let first = words.next().unwrap_or_default();
    let name = first.rsplit('/').next().unwrap_or_default().trim_start_matches('-').trim_end_matches(':').to_lowercase();
    if name.is_empty() || STANDING.contains(&name.as_str()) || ["/.vscode-server", "/.cursor-server"].iter().any(|p| command.contains(p)) {
        return false;
    }
    // A shell that runs a script counts. One that waits for the user, or runs a line for another program, does not.
    !SHELLS.contains(&name.as_str()) || words.next().is_some_and(|w| !w.starts_with('-'))
}

/// `@ps pid parent seconds percent command…`
fn program(line: &str) -> Option<(Program, u32)> {
    let mut rest = line.strip_prefix("@ps ")?;
    let mut next = || {
        let (word, after) = rest.trim_start().split_once(' ')?;
        rest = after;
        Some(word)
    };
    let (pid, parent, secs, percent) = (next()?.parse().ok()?, next()?.parse().ok()?, next()?.parse().ok()?, next()?.parse().ok()?);
    Some((Program { pid, secs, percent, command: printable(rest.trim(), 300) }, parent))
}

fn programs(lines: &[String]) -> Option<Vec<Program>> {
    lines.iter().any(|l| l == "@programs").then(|| {
        let all: Vec<_> = lines.iter().filter_map(|l| program(l)).filter(|(p, _)| p.secs >= LASTING && is_work(&p.command)).collect();
        // Workers that a program starts as copies of itself end with it.
        let copy = |p: &Program, parent: u32| all.iter().any(|(q, _)| q.pid == parent && q.command == p.command);
        let mut own: Vec<Program> = all.iter().filter(|(p, parent)| !copy(p, *parent)).map(|(p, _)| p.clone()).collect();
        own.sort_by(|a, b| b.percent.total_cmp(&a.percent).then(b.secs.cmp(&a.secs)));
        own.truncate(200);
        own
    })
}

fn reading(lines: &[String], cores: u32, before: &mut Before, secs: f32) -> Stats {
    const MIB: u64 = 1024 * 1024;
    let mut s = Stats { cores, programs: programs(lines), ..Stats::default() };
    let num = |t: Option<&&str>| t.and_then(|x| x.parse::<u64>().ok()).unwrap_or(0);
    let (mut available, mut loose, mut swap_free) = (None, 0, 0);
    let (mut rx, mut tx) = (0u64, 0u64);
    for line in lines {
        let w: Vec<&str> = line.split_whitespace().collect();
        match w.first().copied().unwrap_or_default() {
            "cpu" => {
                let n: Vec<u64> = w[1..].iter().take(8).map(|x| x.parse().unwrap_or(0)).collect();
                let all: u64 = n.iter().sum();
                // Idle and waiting for the disk both count as free.
                let busy = all - n.get(3).unwrap_or(&0) - n.get(4).unwrap_or(&0);
                if before.all > 0 && all > before.all {
                    s.cpu = Some((busy.saturating_sub(before.busy) as f32 * 100.0 / (all - before.all) as f32).clamp(0.0, 100.0));
                }
                (before.busy, before.all) = (busy, all);
            }
            "@load" => (0..3).for_each(|i| s.load[i] = w.get(i + 1).and_then(|x| x.parse().ok()).unwrap_or(0.0)),
            "@up" => s.uptime_secs = w.get(1).and_then(|x| x.parse::<f64>().ok()).unwrap_or(0.0) as u64,
            "MemTotal:" => s.memory_total = num(w.get(1)) * 1024,
            "MemAvailable:" => available = Some(num(w.get(1)) * 1024),
            "MemFree:" | "Buffers:" | "Cached:" => loose += num(w.get(1)) * 1024,
            "SwapTotal:" => s.swap_total = num(w.get(1)) * 1024,
            "SwapFree:" => swap_free = num(w.get(1)) * 1024,
            // Bridges and containers would count the same bytes twice.
            "@net" if !["lo", "docker", "veth", "br-", "virbr", "tun", "tap"].iter().any(|p| w.get(1).is_some_and(|n| n.starts_with(p))) => {
                rx += num(w.get(2));
                tx += num(w.get(10));
            }
            "@disk" if w.len() >= 7 => {
                let d = Disk { mount: printable(&w[6..].join(" "), 100), used: num(w.get(3)) * 1024, total: num(w.get(2)) * 1024 };
                let boring = d.total == 0 || ["/boot", "/snap/", "/var/lib/docker/", "/etc/"].iter().any(|p| d.mount.starts_with(p));
                if !boring && s.disks.len() < 12 {
                    s.disks.push(d);
                }
            }
            "@gpu" => {
                let f: Vec<&str> = line["@gpu".len()..].split(',').map(str::trim).collect();
                if let [index, name, percent, used, total, degrees] = f[..] {
                    s.gpus.push(Gpu {
                        index: index.parse().unwrap_or(0),
                        name: printable(name, 80),
                        percent: percent.parse().ok(),
                        memory_used: used.parse::<u64>().ok().map(|m| m * MIB),
                        memory_total: total.parse::<u64>().ok().map(|m| m * MIB),
                        degrees: degrees.parse().ok(),
                    });
                }
            }
            _ => {}
        }
    }
    s.memory_used = s.memory_total.saturating_sub(available.unwrap_or(loose));
    s.swap_used = s.swap_total.saturating_sub(swap_free);
    if let Some((r, t)) = before.net.filter(|_| secs > 0.0) {
        let rate = |now: u64, then: u64| Some((now.saturating_sub(then) as f32 / secs) as u64);
        (s.net_in, s.net_out) = (rate(rx, r), rate(tx, t));
    }
    before.net = Some((rx, tx));
    s
}

pub async fn run(conn: &Arc<Connection>, mut channel: Channel<Msg>, every: Option<u64>, stop: &CancellationToken, sink: &Arc<dyn Sink>, ready: impl FnOnce()) -> Result<End> {
    let every = Duration::from_secs(every.unwrap_or(EVERY).clamp(EVERY, 600));
    channel.exec(true, SCRIPT).await.map_err(|_| AppError::new(Code::ChannelRefused, "The server refused to run a command."))?;
    ready();
    let mut buf = String::new();
    let (mut lines, mut cores, mut before): (Vec<String>, u32, Before) = (vec![], 0, Before::default());
    let mut last = std::time::Instant::now();
    // Asks for the next reading only once the last one has arrived, so a slow server is not flooded.
    let mut ask = Some(tokio::time::Instant::now());
    loop {
        let at = ask.unwrap_or_else(tokio::time::Instant::now);
        tokio::select! {
            () = tokio::time::sleep_until(at), if ask.is_some() => {
                ask = None;
                if channel.data_bytes(Bytes::from_static(b"\n")).await.is_err() {
                    return Ok(End::Lost(conn.end_reason().unwrap_or_else(|| "The connection was lost.".into())));
                }
            }
            m = channel.wait() => match m {
                Some(ChannelMsg::Data { data }) => {
                    buf.push_str(&String::from_utf8_lossy(&data));
                    if buf.len() > 256 * 1024 {
                        return Err(AppError::new(Code::Internal, "The server sent far more than expected."));
                    }
                    while let Some(i) = buf.find('\n') {
                        let line: String = buf.drain(..=i).collect();
                        let line = line.trim_end();
                        if line == END {
                            // A quick first reading, so there is something to compare with.
                            let first = before.all == 0;
                            sink.event(Event::Stats { stats: reading(&lines, cores, &mut before, last.elapsed().as_secs_f32()) });
                            last = std::time::Instant::now();
                            lines.clear();
                            ask = Some(tokio::time::Instant::now() + if first { Duration::from_millis(500) } else { every });
                        } else if line == "@none" {
                            return Err(AppError::new(Code::ChannelRefused, "Live status works on Linux servers only."));
                        } else if let Some(n) = line.strip_prefix("@cores ") {
                            cores = n.trim().parse().unwrap_or(0);
                        } else if lines.len() < MOST_LINES {
                            lines.push(line.to_string());
                        }
                    }
                }
                Some(ChannelMsg::Failure | ChannelMsg::Close | ChannelMsg::ExitStatus { .. }) => {
                    return Err(AppError::new(Code::ChannelRefused, "This server did not say how busy it is."));
                }
                None => return Ok(End::Lost(conn.ended().await)),
                Some(_) => {}
            },
            () = stop.cancelled() => {
                let _ = channel.close().await;
                return Ok(End::ByUser);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_reading() {
        assert_eq!(SCRIPT.matches('\'').count(), 2);
        let text = |cpu: &str, rx: u64| -> Vec<String> {
            format!(
                "cpu  {cpu}\n@load 1.50 2.25 3.00 4/999 12345\n@up 93784.21 100.0\nMemTotal: 1000 kB\nMemFree: 100 kB\nMemAvailable: 400 kB\nSwapTotal: 50 kB\nSwapFree: 20 kB\n\
                 @net lo 999999 0 0 0 0 0 0 0 999999 0\n@net eth0 {rx} 5 0 0 0 0 0 0 77 1\n@net veth12 5000 0 0 0 0 0 0 0 1 1\n\
                 @disk /dev/sda1 100 40 60 40% /\n@disk /dev/sda2 9 1 8 9% /boot\n@disk /dev/sdb 200 20 180 10% /mnt/my data\n\
                 @gpu 0, NVIDIA H100, 87, 40000, 81559, 61\n@gpu 1, NVIDIA H100, [N/A], 0, 81559, 30\n@gpu broken"
            )
            .lines()
            .map(str::to_owned)
            .collect()
        };
        let mut b = Before::default();
        let s = reading(&text("100 0 100 800 0 0 0 0 50 0", 1000), 8, &mut b, 1.0);
        assert_eq!((s.cpu, s.net_in, s.cores, s.uptime_secs), (None, None, 8, 93784));
        let s = reading(&text("150 0 150 900 0 0 0 0 50 0", 3000), 8, &mut b, 2.0);
        assert_eq!((s.cpu, s.net_in, s.net_out), (Some(50.0), Some(1000), Some(0)));
        assert_eq!((s.memory_used, s.memory_total, s.swap_used), (600 * 1024, 1000 * 1024, 30 * 1024));
        assert_eq!(s.disks.iter().map(|d| d.mount.as_str()).collect::<Vec<_>>(), ["/", "/mnt/my data"]);
        assert_eq!((s.gpus.len(), s.gpus[0].percent, s.gpus[1].percent, s.gpus[0].memory_total), (2, Some(87.0), None, Some(81559 * 1024 * 1024)));
        assert_eq!(s.load, [1.5, 2.25, 3.0]);
        assert_eq!(s.programs, None, "the server did not say");
        // Nonsense does no harm.
        reading(&["cpu".into(), "@gpu".into(), "@disk".into(), "@net".into(), "@ps".into(), "@ps 1 2 x".into(), String::new()], 0, &mut b, 0.0);
    }

    #[test]
    fn programs_worth_waiting_for() {
        let lines = |t: &str| t.lines().map(str::to_owned).collect::<Vec<_>>();
        let found = programs(&lines(
            "@programs\n@ps 10 1 9000 0.0 sshd: ada@pts/0\n@ps 11 10 9000 0.0 -bash\n@ps 12 11 8000 95.5 python train.py --lr 0.1\n@ps 13 12 8000 40.0 python train.py --lr 0.1\n\
             @ps 14 1 500 1.0 bash run all.sh\n@ps 15 14 500 99.0 /usr/bin/make -j8\n@ps 16 1 500 9.0 sh -c while true\n@ps 17 1 20 9.0 make quick\n@ps 18 1 99999 0.1 /usr/lib/systemd/systemd --user\n\
             @ps 19 1 999 3.0 /home/ada/.vscode-server/bin/node x\n@ps 20 1 999 3.0 tmux: server",
        ))
        .unwrap();
        assert_eq!(found.iter().map(|p| p.pid).collect::<Vec<_>>(), [15, 12, 14]);
        assert_eq!((found[1].secs, found[1].command.as_str()), (8000, "python train.py --lr 0.1"));
        assert_eq!(programs(&lines("@programs")), Some(vec![]));
        assert_eq!(programs(&lines("@ps 1 1 99 1 make")), None);
    }
}

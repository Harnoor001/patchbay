//! Files on servers that do not offer SFTP, such as routers and small boxes. Folders are read with
//! ordinary commands, and contents travel with `scp`, or with `cat` where even that is missing.
//!
//! Every path reaches the server as an argument in single quotes, never as part of a script.

use std::io;
use std::sync::{Arc, Weak};
use std::time::Duration;

use bytes::{Buf, Bytes};
use russh::client::Msg;
use russh::{ChannelMsg, ChannelReadHalf, ChannelWriteHalf};
use tokio::sync::{OwnedSemaphorePermit, Semaphore};

use super::connect::Connection;
use super::disk::{Gone, Kind, Meta, Said};
use super::shell::sh_quote;
use crate::error::{AppError, Code};

/// How this server's `stat` is spoken to.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Stat {
    /// GNU and BusyBox.
    Gnu,
    /// macOS and the BSDs.
    Bsd,
    /// There is none, so `ls` has to do. It gives no dates that can be relied on.
    None,
}

pub struct Commands {
    conn: Weak<Connection>,
    /// Servers allow only a few channels at a time, and terminals need some.
    turn: Arc<Semaphore>,
    scp: bool,
    stat: Stat,
}

const LIMIT: Duration = Duration::from_secs(60);

pub fn said(text: &[u8]) -> io::Error {
    // `sh: 1: cat: …` and `scp: …` say who is speaking, which helps nobody.
    let s = String::from_utf8_lossy(text);
    let line = s.lines().find(|l| !l.trim().is_empty()).unwrap_or_default();
    io::Error::other(Said(line.trim().trim_start_matches("scp: ").to_string()))
}

fn gone() -> io::Error {
    io::Error::other(Gone)
}

/// A script and its arguments, quoted for whatever shell the account has.
pub fn command(script: &str, args: &[&str]) -> String {
    let mut c = format!("sh -c {} sh", sh_quote(script));
    for a in args {
        c.push(' ');
        c.push_str(&sh_quote(a));
    }
    c
}

/// Seconds since 1970 the way `touch -t` wants them, in UTC.
fn touch_time(t: u32) -> String {
    let (days, s) = (i64::from(t / 86_400), t % 86_400);
    // Counts years from March, so that the leap day comes last.
    let z = days + 719_468;
    let era = z / 146_097;
    let doe = z % 146_097;
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let (d, m) = (doy - (153 * mp + 2) / 5 + 1, if mp < 10 { mp + 3 } else { mp - 9 });
    let y = yoe + era * 400 + i64::from(m <= 2);
    format!("{y:04}{m:02}{d:02}{:02}{:02}.{:02}", s / 3600, s / 60 % 60, s % 60)
}

/// `81a4 120 1700000000 ./name`, one to a line. A line that does not fit belongs to a name with a
/// line break in it, which cannot be used from here and is marked by keeping a stand-in letter.
fn parse_stat(out: &str) -> Vec<(String, Meta)> {
    let mut all: Vec<(String, Meta)> = vec![];
    let mut followed: Vec<(String, Meta)> = vec![];
    for line in out.lines() {
        let (into, rest) = match line.strip_prefix("L ") {
            Some(r) => (&mut followed, r),
            None => (&mut all, line),
        };
        let mut f = rest.splitn(4, ' ');
        let one = (|| {
            let mode = u32::from_str_radix(f.next()?, 16).ok()?;
            let size = f.next()?.parse().ok()?;
            let modified = f.next()?.parse::<i64>().ok()?;
            let name = f.next()?.strip_prefix("./")?;
            Some((name.to_string(), Meta::from_mode(mode, size, u32::try_from(modified).ok())))
        })();
        match one {
            Some(x) => into.push(x),
            None => {
                if let Some(x) = into.last_mut() {
                    x.0.push('\u{fffd}');
                }
            }
        }
    }
    for (name, meta) in followed {
        if let Some(x) = all.iter_mut().find(|x| x.0 == name) {
            x.1 = Meta { link: true, ..meta };
        }
    }
    for x in &mut all {
        if x.1.link && x.1.mode.is_some_and(|m| m == 0o777) && x.1.kind == Kind::Other {
            (x.1.mode, x.1.size) = (None, 0);
        }
    }
    all
}

/// One line of `ls -ln`: `drwxr-xr-x 2 0 0 4096 Jan 1 10:00 name`.
fn parse_ls_line(line: &str) -> Option<(String, Meta)> {
    let mut rest = line;
    let mut next = || {
        rest = rest.trim_start_matches(' ');
        let (a, b) = rest.split_once(' ')?;
        rest = b;
        Some(a)
    };
    let perms = next()?;
    let kind = match perms.chars().next()? {
        'd' => Kind::Folder,
        '-' => Kind::File,
        'l' | 'c' | 'b' | 'p' | 's' => Kind::Other,
        _ => return None,
    };
    if perms.len() < 10 {
        return None;
    }
    let mode = perms.chars().skip(1).take(9).fold(0, |m, c| m << 1 | u32::from(!matches!(c, '-' | 'S' | 'T')));
    for _ in 0..3 {
        next()?;
    }
    let mut size = next()?;
    if size.ends_with(',') {
        // Devices have two numbers instead of a size.
        next()?;
        size = "0";
    }
    let size = size.parse().ok()?;
    for _ in 0..3 {
        next()?;
    }
    let link = perms.starts_with('l');
    (!rest.is_empty()).then(|| (rest.to_string(), Meta { kind, link, size, mode: Some(mode), modified: None, owner: None }))
}

/// Two lists of the same folder: the links themselves, and what they lead to.
fn parse_ls(out: &str) -> Vec<(String, Meta)> {
    let (own, followed) = out.split_once("\n--\n").unwrap_or((out, ""));
    let followed: Vec<_> = followed.lines().filter_map(parse_ls_line).collect();
    own.lines()
        .filter_map(parse_ls_line)
        .map(|(shown, meta)| {
            if !meta.link {
                return (shown, meta);
            }
            // The arrow is part of the line, and could be part of a name.
            let target = followed.iter().filter(|(n, _)| shown.strip_prefix(n.as_str()).is_some_and(|r| r.starts_with(" -> "))).max_by_key(|(n, _)| n.len());
            match target {
                Some((n, m)) if !m.link => (n.clone(), Meta { link: true, ..*m }),
                _ => (shown.split(" -> ").next().unwrap_or_default().to_string(), Meta { mode: None, size: 0, ..meta }),
            }
        })
        .collect()
}

/// BusyBox shows letters outside of ASCII as question marks. The shell knows the real names, so
/// they are put back where only one fits. Where that is not certain, the name is marked as unusable.
fn unmask(all: &mut [(String, Meta)], names: &str) {
    let mask = |s: &str| {
        let mut m = String::new();
        for c in s.chars() {
            let c = if (' '..='~').contains(&c) { c } else { '?' };
            if c != '?' || !m.ends_with('?') {
                m.push(c);
            }
        }
        m
    };
    let shown: Vec<String> = all.iter().map(|x| mask(&x.0)).collect();
    for (i, x) in all.iter_mut().enumerate().filter(|(_, x)| x.0.contains('?')) {
        let mut fit = names.lines().filter(|n| mask(n) == shown[i]);
        match (fit.next(), fit.next()) {
            (Some(n), None) => x.0 = n.to_string(),
            _ => x.0.push('\u{fffd}'),
        }
    }
}

impl Commands {
    /// Looks at what the server has. `None` if it does not run commands either.
    pub async fn open(conn: &Arc<Connection>) -> Option<(Self, String)> {
        let look = "pwd; command -v scp >/dev/null 2>&1 && echo scp; \
                    if stat -c %s / >/dev/null 2>&1; then echo gnu; elif stat -f %z / >/dev/null 2>&1; then echo bsd; fi; echo done";
        let out = conn.exec(&command(look, &[]), &[], Duration::from_secs(20)).await.ok()?;
        let text = String::from_utf8_lossy(&out.stdout).into_owned();
        // Some servers greet every command.
        let mut lines = text.lines().skip_while(|l| !l.starts_with('/'));
        let home = lines.next()?.to_string();
        let has: Vec<&str> = lines.collect();
        if has.last() != Some(&"done") {
            return None;
        }
        let stat = if has.contains(&"gnu") { Stat::Gnu } else if has.contains(&"bsd") { Stat::Bsd } else { Stat::None };
        Some((Self { conn: Arc::downgrade(conn), turn: Arc::new(Semaphore::new(3)), scp: has.contains(&"scp"), stat }, home))
    }

    fn conn(&self) -> io::Result<Arc<Connection>> {
        self.conn.upgrade().ok_or_else(gone)
    }

    /// Runs a script with `args` as `$1`, `$2` and so on.
    pub async fn run(&self, script: &str, args: &[&str]) -> io::Result<String> {
        let _turn = self.turn.acquire().await.map_err(|_| gone())?;
        let out = self.conn()?.exec(&command(script, args), &[], LIMIT).await.map_err(from_app)?;
        if !out.ok() {
            return Err(said(&out.stderr));
        }
        Ok(String::from_utf8_lossy(&out.stdout).into_owned())
    }

    pub async fn real(&self, path: &str) -> io::Result<String> {
        // `ls` is there for its reason: `cd` alone does not say why it cannot.
        let out = self.run("if [ -d \"$1\" ]; then ls -d \"$1/.\" >/dev/null && cd \"$1\" && pwd -P; else ls -d \"$1\" >/dev/null && readlink -f \"$1\"; fi", &[path]).await?;
        let p = out.strip_suffix('\n').unwrap_or(&out);
        if p.starts_with('/') { Ok(p.to_string()) } else { Err(said(b"it could not be found")) }
    }

    pub async fn look(&self, path: &str) -> io::Result<Option<Meta>> {
        let show = match self.stat {
            Stat::Gnu => "stat -c \"%f %s %Y ./x\" \"$1\"; [ -L \"$1\" ] && stat -L -c \"L %f %s %Y ./x\" \"$1\" 2>/dev/null",
            Stat::Bsd => "stat -f \"%Xp %z %m ./x\" \"$1\"; [ -L \"$1\" ] && stat -L -f \"L %Xp %z %m ./x\" \"$1\" 2>/dev/null",
            Stat::None => "ls -ldn \"$1\"; echo --; ls -ldLn \"$1\" 2>/dev/null",
        };
        let out = self.run(&format!("if [ -e \"$1\" ] || [ -L \"$1\" ]; then {show}; fi; exit 0"), &[path]).await?;
        Ok(match self.stat {
            Stat::None => parse_ls(&out).pop(),
            _ => parse_stat(&out).pop(),
        }
        .map(|(_, m)| m))
    }

    pub async fn inside(&self, dir: &str) -> io::Result<Vec<(String, Meta)>> {
        let find = |own: &str, led: &str| {
            format!("find . -maxdepth 1 ! -name . -exec {own} {{}} + ; find . -maxdepth 1 -type l -exec {led} {{}} + 2>/dev/null; exit 0")
        };
        let list = match self.stat {
            Stat::Gnu => find("stat -c \"%f %s %Y %n\"", "stat -L -c \"L %f %s %Y %n\""),
            Stat::Bsd => find("stat -f \"%Xp %z %m %N\"", "stat -L -f \"L %Xp %z %m %N\""),
            Stat::None => "ls -lAn .; echo --; ls -lALn . 2>/dev/null; exit 0".into(),
        };
        let out = self.run(&format!("ls \"$1/\" >/dev/null && cd \"$1\" || exit 1; {list}"), &[dir]).await?;
        if self.stat != Stat::None {
            return Ok(parse_stat(&out));
        }
        let mut all = parse_ls(&out);
        if all.iter().any(|x| x.0.contains('?')) {
            let names = self.run("cd \"$1\" && for f in * .*; do printf \"%s\\n\" \"$f\"; done", &[dir]).await?;
            unmask(&mut all, &names);
        }
        Ok(all)
    }

    /// Deletes a folder and everything in it, and says how much that was. Links are not followed.
    pub async fn remove_tree(&self, path: &str) -> io::Result<usize> {
        let out = self.run("n=$(find \"$1\" | wc -l); rm -rf \"$1\" && echo $n", &[path]).await?;
        Ok(out.trim().parse().unwrap_or(1))
    }

    pub async fn stamp(&self, path: &str, mode: Option<u32>, modified: Option<u32>) {
        let (mode, time) = (mode.map(|m| format!("{m:o}")).unwrap_or_default(), modified.map(touch_time).unwrap_or_default());
        let script = "[ -n \"$2\" ] && chmod \"$2\" \"$1\"; [ -n \"$3\" ] && TZ=UTC0 touch -c -t \"$3\" \"$1\"; exit 0";
        let _ = self.run(script, &[path, &mode, &time]).await;
    }

    /// Starts a command that stays open for contents to pass through.
    async fn start(&self, command: &str) -> io::Result<Pipe> {
        let turn = self.turn.clone().acquire_owned().await.map_err(|_| gone())?;
        let conn = self.conn()?;
        let ch = conn.target().channel_open_session().await.map_err(|_| if conn.is_dead() { gone() } else { said(b"it does not allow another session") })?;
        ch.exec(true, command).await.map_err(|_| gone())?;
        let (rx, tx) = ch.split();
        Ok(Pipe { rx, tx, spare: Bytes::new(), complaint: vec![], status: None, over: false, _turn: turn })
    }

    pub async fn pull(&self, path: &str) -> io::Result<Pull> {
        if !self.scp {
            let pipe = self.start(&command("cat \"$1\"", &[path])).await?;
            return Ok(Pull { pipe, left: None });
        }
        let mut pipe = self.start(&format!("scp -f {}", sh_quote(path))).await?;
        pipe.send(&[0]).await?;
        loop {
            let line = pipe.line().await?;
            // `C0644 1234 name`. A `T` line before it has the dates, if they were asked for.
            if let Some(rest) = line.strip_prefix('C') {
                let size = rest.split(' ').nth(1).and_then(|s| s.parse().ok()).ok_or_else(|| said(b"it gave an answer that was not understood"))?;
                pipe.send(&[0]).await?;
                return Ok(Pull { pipe, left: Some(size) });
            }
            if !line.starts_with('T') {
                return Err(said(line.as_bytes()));
            }
            pipe.send(&[0]).await?;
        }
    }

    pub async fn push(&self, path: &str, size: u64) -> io::Result<Push> {
        if !self.scp {
            let pipe = self.start(&command("cat > \"$1\"", &[path])).await?;
            return Ok(Push { pipe, left: None });
        }
        let mut pipe = self.start(&format!("scp -t {}", sh_quote(path))).await?;
        pipe.agreed().await?;
        // The name in this line is not used, because the path above is a file and not a folder.
        pipe.send(format!("C0644 {size} file\n").as_bytes()).await?;
        pipe.agreed().await?;
        Ok(Push { pipe, left: Some(size) })
    }
}

fn from_app(e: AppError) -> io::Error {
    if e.code == Code::ConnectionLost { gone() } else { said(e.message.trim_end_matches('.').as_bytes()) }
}

/// A running command.
struct Pipe {
    rx: ChannelReadHalf,
    tx: ChannelWriteHalf<Msg>,
    spare: Bytes,
    complaint: Vec<u8>,
    status: Option<u32>,
    over: bool,
    _turn: OwnedSemaphorePermit,
}

impl Pipe {
    fn heard(&mut self, m: Option<ChannelMsg>) {
        match m {
            Some(ChannelMsg::Data { data }) => {
                if self.spare.is_empty() {
                    self.spare = data;
                } else {
                    self.spare = [&self.spare[..], &data[..]].concat().into();
                }
            }
            Some(ChannelMsg::ExtendedData { data, .. }) if self.complaint.len() < 4096 => self.complaint.extend_from_slice(&data),
            Some(ChannelMsg::ExitStatus { exit_status }) => self.status = Some(exit_status),
            Some(ChannelMsg::ExitSignal { .. }) => self.status = Some(255),
            Some(ChannelMsg::Failure) => {
                self.complaint = b"it does not allow commands for this account".to_vec();
                self.over = true;
            }
            Some(ChannelMsg::Close) | None => self.over = true,
            Some(_) => {}
        }
    }

    /// Waits until something has arrived. False when nothing more will.
    async fn more(&mut self) -> bool {
        while self.spare.is_empty() && !self.over {
            let m = self.rx.wait().await;
            self.heard(m);
        }
        !self.spare.is_empty()
    }

    fn trouble(&self) -> io::Error {
        if self.complaint.is_empty() && self.status.is_none() { gone() } else { said(&self.complaint) }
    }

    async fn send(&mut self, bytes: &[u8]) -> io::Result<()> {
        let done = self.tx.data_bytes(Bytes::copy_from_slice(bytes));
        tokio::pin!(done);
        // The server may give up halfway, and then nobody makes room for the rest.
        loop {
            let m = tokio::select! {
                r = &mut done => return r.map_err(|_| gone()),
                m = self.rx.wait() => m,
            };
            match m {
                Some(ChannelMsg::ExtendedData { data, .. }) if self.complaint.len() < 4096 => self.complaint.extend_from_slice(&data),
                Some(ChannelMsg::Data { data }) => self.spare = [&self.spare[..], &data[..]].concat().into(),
                Some(ChannelMsg::ExitStatus { exit_status }) => self.status = Some(exit_status),
                Some(ChannelMsg::Failure) => {
                    self.over = true;
                    return Err(said(b"it does not allow commands for this account"));
                }
                Some(ChannelMsg::Close) | None => {
                    self.over = true;
                    // An error from scp itself comes the ordinary way, after a byte that says so.
                    if self.complaint.is_empty() && self.spare.len() > 1 {
                        return Err(said(&self.spare[1..]));
                    }
                    return Err(if self.complaint.is_empty() && self.status.is_none() { gone() } else { said(&self.complaint) });
                }
                Some(_) => {}
            }
        }
    }

    /// One line of the conversation. Answers that begin with 1 or 2 are complaints.
    async fn line(&mut self) -> io::Result<String> {
        let mut line = vec![];
        loop {
            if !self.more().await {
                return Err(self.trouble());
            }
            let b = self.spare.get_u8();
            match b {
                b'\n' => break,
                0 if line.is_empty() => {}
                _ if line.len() > 8192 => return Err(said(b"it gave an answer that was not understood")),
                _ => line.push(b),
            }
        }
        if matches!(line.first(), Some(1 | 2)) {
            return Err(said(&line[1..]));
        }
        Ok(String::from_utf8_lossy(&line).into_owned())
    }

    /// Waits for the zero byte that means "go on".
    async fn agreed(&mut self) -> io::Result<()> {
        if !self.more().await {
            return Err(self.trouble());
        }
        if self.spare[0] == 0 {
            self.spare.advance(1);
            return Ok(());
        }
        let line = self.line().await?;
        Err(said(line.as_bytes()))
    }

    /// Lets the command end and looks at how it went.
    async fn end(&mut self) -> io::Result<()> {
        let _ = self.tx.eof().await;
        while !self.over {
            let m = self.rx.wait().await;
            self.heard(m);
        }
        if self.status == Some(0) { Ok(()) } else { Err(self.trouble()) }
    }
}

/// The contents of a file on their way here.
pub struct Pull {
    pipe: Pipe,
    /// Still to come, where the server has said how much there is.
    left: Option<u64>,
}

impl Pull {
    pub async fn read(&mut self, buf: &mut [u8]) -> io::Result<usize> {
        if self.left == Some(0) {
            self.pipe.agreed().await?;
            self.pipe.send(&[0]).await?;
            self.left = None;
            self.pipe.end().await?;
            return Ok(0);
        }
        if self.pipe.over && self.pipe.spare.is_empty() {
            return Ok(0);
        }
        if !self.pipe.more().await {
            if self.left.is_none() && self.pipe.status == Some(0) {
                return Ok(0);
            }
            return Err(self.pipe.trouble());
        }
        let most = self.left.map_or(usize::MAX, |l| usize::try_from(l).unwrap_or(usize::MAX));
        let n = self.pipe.spare.len().min(buf.len()).min(most);
        self.pipe.spare.copy_to_slice(&mut buf[..n]);
        self.left = self.left.map(|l| l - n as u64);
        Ok(n)
    }
}

/// The contents of a file on their way to the server.
pub struct Push {
    pipe: Pipe,
    left: Option<u64>,
}

impl Push {
    pub async fn write_all(&mut self, buf: &[u8]) -> io::Result<()> {
        if let Some(left) = &mut self.left {
            // `scp` was told a length, so a file that grew meanwhile cannot go on.
            *left = left.checked_sub(buf.len() as u64).ok_or_else(changed)?;
        }
        self.pipe.send(buf).await
    }

    pub async fn finish(mut self) -> io::Result<()> {
        match self.left {
            Some(0) => {
                self.pipe.send(&[0]).await?;
                self.pipe.agreed().await?;
            }
            Some(_) => return Err(changed()),
            None => {}
        }
        self.pipe.end().await
    }
}

fn changed() -> io::Error {
    io::Error::other("the file changed while it was being copied")
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn paths_stay_arguments() {
        assert_eq!(command("cat \"$1\"", &["/a b/it's; $(id)"]), "sh -c 'cat \"$1\"' sh '/a b/it'\\''s; $(id)'");
    }

    #[test]
    fn dates_for_touch() {
        assert_eq!(touch_time(0), "197001010000.00");
        assert_eq!(touch_time(951_782_399), "200002282359.59");
        assert_eq!(touch_time(951_782_400), "200002290000.00");
        assert_eq!(touch_time(1_709_210_096), "202402291234.56");
        assert_eq!(touch_time(u32::MAX), "210602070628.15");
    }

    #[test]
    fn folders_from_stat() {
        let all = parse_stat("41ed 4096 1700000000 ./a folder\n81a4 12 1700000001 ./x -> y\na1ff 5 1700000002 ./link\na1ff 5 1700000002 ./lost\n81a4 1 1 ./two\nlines\nL 81ed 99 1700000003 ./link\n");
        let get = |n: &str| all.iter().find(|x| x.0 == n).unwrap().1;
        assert!(get("a folder").is_real_folder());
        assert_eq!((get("x -> y").size, get("x -> y").modified), (12, Some(1_700_000_001)));
        assert_eq!(get("link"), Meta { kind: Kind::File, link: true, size: 99, mode: Some(0o755), modified: Some(1_700_000_003), owner: None });
        assert!(get("lost").link && get("lost").kind == Kind::Other && get("lost").mode.is_none());
        assert!(all.iter().any(|x| x.0 == "two\u{fffd}") && all.len() == 5);
    }

    #[test]
    fn letters_that_ls_cannot_show() {
        let m = Meta { kind: Kind::File, link: false, size: 1, mode: None, modified: None, owner: None };
        let mut all: Vec<_> = ["caf??.txt", "plain", "??", "a?b"].map(|n| (n.to_string(), m)).into();
        unmask(&mut all, "caf\u{e9}.txt\nplain\n\u{e4}\n\u{f6}\na?b\n.\n..\n");
        assert_eq!(all.iter().map(|x| x.0.as_str()).collect::<Vec<_>>(), ["caf\u{e9}.txt", "plain", "??\u{fffd}", "a?b"]);
    }

    #[test]
    fn folders_from_ls() {
        let out = "total 8\n\
            drwxr-xr-x    2 0        0             4096 Jan  1 10:00 etc\n\
            -rwxr-x---    1 0        0              120 Dec 24  2023 run it.sh\n\
            -rw-r--r--    1 0        0                3 Dec 24  2023  leading space\n\
            crw-rw-rw-    1 0        0           1,   3 Jan  1 10:00 null\n\
            lrwxrwxrwx    1 0        0                3 Jan  1 10:00 a -> b -> etc\n\
            lrwxrwxrwx    1 0        0                3 Jan  1 10:00 lost -> nowhere\n--\n\
            drwxr-xr-x    2 0        0             4096 Jan  1 10:00 a -> b\n\
            lrwxrwxrwx    1 0        0                3 Jan  1 10:00 lost\n";
        let all = parse_ls(out);
        let get = |n: &str| all.iter().find(|x| x.0 == n).unwrap_or_else(|| panic!("{n} in {all:?}")).1;
        assert!(get("etc").is_real_folder());
        assert_eq!((get("run it.sh").size, get("run it.sh").mode, get("run it.sh").modified), (120, Some(0o750), None));
        assert_eq!(get(" leading space").size, 3);
        assert_eq!((get("null").kind, get("null").size), (Kind::Other, 0));
        assert!(get("a -> b").link && get("a -> b").kind == Kind::Folder);
        assert!(get("lost").link && get("lost").kind == Kind::Other);
        assert_eq!(all.len(), 6);
    }
}

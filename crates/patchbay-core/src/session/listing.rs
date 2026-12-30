//! Reading the lists of files that FTP servers give. `MLSD` is meant for programs. `LIST` is meant
//! for people, and every kind of server writes it a little differently.

use super::disk::{Kind, Meta};

#[derive(Debug, Clone, PartialEq)]
pub struct Found {
    pub name: String,
    pub meta: Meta,
    /// What a link leads to, where the list says so.
    pub to: Option<String>,
    /// The time is to the minute, but in whatever time zone the server likes.
    pub local: bool,
}

/// Seconds since 1970 for a date and time without a time zone.
fn seconds((y, m, d): (i64, i64, i64), (h, min, s): (i64, i64, i64)) -> Option<i64> {
    if !(1..=12).contains(&m) || !(1..=31).contains(&d) || h > 23 || min > 59 || s > 60 || !(1970..2106).contains(&y) {
        return None;
    }
    // Years start in March here, so that the odd day comes last.
    let (y, m) = if m > 2 { (y, m - 3) } else { (y - 1, m + 9) };
    let days = 365 * y + y / 4 - y / 100 + y / 400 + (153 * m + 2) / 5 + d - 1 - 719_468;
    Some(days * 86_400 + h * 3600 + min * 60 + s)
}

fn year_of(t: i64) -> i64 {
    let about = 1970 + t.div_euclid(31_556_952);
    (about - 1..=about + 1).rev().find(|y| seconds((*y, 1, 1), (0, 0, 0)).is_some_and(|s| s <= t)).unwrap_or(1970)
}

/// `20240203040506`, as `MDTM` and `MLSD` give it. Always in UTC.
pub fn stamp(s: &str) -> Option<u32> {
    let s = s.trim();
    let n = |a: usize, b: usize| s.get(a..b).filter(|x| x.bytes().all(|b| b.is_ascii_digit()))?.parse::<i64>().ok();
    u32::try_from(seconds((n(0, 4)?, n(4, 6)?, n(6, 8)?), (n(8, 10)?, n(10, 12)?, n(12, 14)?))?).ok()
}

/// The other way round, for `MFMT`.
pub fn stamped(t: u32) -> String {
    let t = i64::from(t);
    let (year, mut left) = (year_of(t), t);
    left -= seconds((year, 1, 1), (0, 0, 0)).unwrap_or(0);
    let month = (1..=12).rev().find(|m| seconds((year, *m, 1), (0, 0, 0)).is_some_and(|s| s <= t)).unwrap_or(1);
    let first = seconds((year, month, 1), (0, 0, 0)).unwrap_or(0) - seconds((year, 1, 1), (0, 0, 0)).unwrap_or(0);
    left -= first;
    format!("{year:04}{month:02}{:02}{:02}{:02}{:02}", left / 86_400 + 1, left % 86_400 / 3600, left % 3600 / 60, left % 60)
}

/// One line of `MLSD`: facts, a space, and the name.
pub fn facts(line: &str) -> Option<Found> {
    let (facts, name) = line.split_once(' ')?;
    if !facts.contains('=') || name.is_empty() {
        return None;
    }
    let mut meta = Meta { kind: Kind::Other, link: false, size: 0, mode: None, modified: None, owner: None };
    let mut to = None;
    for f in facts.split(';') {
        let Some((key, value)) = f.split_once('=') else { continue };
        match key.to_ascii_lowercase().as_str() {
            "type" => match value.to_ascii_lowercase().as_str() {
                "file" => meta.kind = Kind::File,
                "dir" => meta.kind = Kind::Folder,
                "cdir" | "pdir" => return None,
                v if v.starts_with("os.unix=slink") || v.starts_with("os.unix=symlink") => {
                    meta.link = true;
                    to = value.split_once(':').map(|(_, t)| t.to_string()).filter(|t| !t.is_empty());
                }
                _ => {}
            },
            "size" => meta.size = value.parse().unwrap_or(0),
            "modify" => meta.modified = stamp(value),
            "unix.mode" => meta.mode = u32::from_str_radix(value, 8).ok().map(|m| m & 0o7777),
            _ => {}
        }
    }
    Some(Found { name: name.into(), meta, to, local: false })
}

/// The words of a line and where they end.
fn words(line: &str) -> Vec<(&str, usize)> {
    let start = line.as_ptr() as usize;
    line.split_ascii_whitespace().map(|w| (w, w.as_ptr() as usize - start + w.len())).collect()
}

fn month(s: &str) -> Option<i64> {
    let s = s.get(..3).filter(|_| s.len() == 3)?.to_ascii_lowercase();
    ["jan", "feb", "mar", "apr", "may", "jun", "jul", "aug", "sep", "oct", "nov", "dec"].iter().position(|m| *m == s).map(|i| i as i64 + 1)
}

fn number(s: &str) -> Option<i64> {
    s.bytes().all(|b| b.is_ascii_digit()).then(|| s.parse().ok())?
}

/// `22:42`, `22:42:10` or `04:05PM`.
fn clock(s: &str) -> Option<(i64, i64, i64)> {
    let upper = s.to_ascii_uppercase();
    let (s, half) = if let Some(s) = upper.strip_suffix("PM") { (s, Some(12)) } else if let Some(s) = upper.strip_suffix("AM") { (s, Some(0)) } else { (upper.as_str(), None) };
    let mut p = s.split(':').map(number);
    let (h, m) = (p.next()??, p.next()??);
    let s = p.next().unwrap_or(Some(0))?;
    Some((half.map_or(h, |x| h % 12 + x), m, s))
}

/// `2024-02-03`.
fn iso(s: &str) -> Option<(i64, i64, i64)> {
    let mut p = s.split('-').map(number);
    let d = (p.next()??, p.next()??, p.next()??);
    (d.0 > 1900 && p.next().is_none()).then_some(d)
}

fn permissions(s: &str) -> Option<u32> {
    let b = s.as_bytes().get(1..10)?;
    let mut mode = 0;
    for (i, c) in b.iter().enumerate() {
        let bit = 0o400 >> i;
        // The last of each three also shows one of the special bits.
        let special = 0o4000 >> (i / 3);
        mode |= match c {
            b'-' => 0,
            b'r' | b'w' | b'x' => bit,
            b's' | b't' => bit | special,
            b'S' | b'T' | b'l' | b'L' => special,
            _ => return None,
        };
    }
    Some(mode)
}

/// A line the way `ls -l` writes it.
fn unix(line: &str, now: i64) -> Option<Found> {
    let kind = match line.chars().next()? {
        '-' => Kind::File,
        'd' => Kind::Folder,
        'l' | 'p' | 's' | 'c' | 'b' | 'D' => Kind::Other,
        _ => return None,
    };
    let w = words(line);
    let mode = permissions(w.first()?.0)?;
    // Some servers leave out the group or the number of links, so the date is what is looked for.
    for i in 1..w.len() {
        let Some(size) = number(w[i].0) else { continue };
        let at = |n: usize| w.get(i + n).map(|x| x.0);
        let Some(a) = at(1) else { break };
        let (date, last) = if let (Some(d), Some(t)) = (iso(a), at(2).and_then(clock)) {
            ((seconds(d, t), true), i + 2)
        } else {
            let Some((m, d)) = at(2).and_then(|b| month(a).zip(number(b)).or_else(|| month(b).zip(number(a)))) else { continue };
            let Some(c) = at(3) else { continue };
            let date = match (clock(c), number(c)) {
                (Some(t), _) => {
                    // Without a year it was in the last twelve months. The server may be a day ahead.
                    let y = year_of(now + 86_400);
                    let guess = seconds((y, m, d), t).filter(|s| *s <= now + 86_400).or_else(|| seconds((y - 1, m, d), t));
                    (guess, true)
                }
                (_, Some(y)) if y > 1900 => (seconds((y, m, d), (0, 0, 0)), false),
                _ => continue,
            };
            (date, i + 3)
        };
        // One space, and everything after it is the name, which may begin with spaces too.
        let name = line.get(w[last].1 + 1..)?;
        let link = line.starts_with('l');
        let (name, to) = match name.split_once(" -> ").filter(|_| link) {
            Some((n, t)) => (n, Some(t.to_string())),
            None => (name, None),
        };
        let meta = Meta { kind, link, size: size as u64, mode: Some(mode), modified: date.0.and_then(|t| u32::try_from(t).ok()), owner: None };
        return (!name.is_empty()).then(|| Found { name: name.into(), meta, to, local: date.1 });
    }
    None
}

/// A line the way `dir` writes it on Windows.
fn windows(line: &str) -> Option<Found> {
    let w = words(line);
    let date = iso(w.first()?.0).or_else(|| {
        let mut p = w[0].0.split(['-', '/']).map(number);
        let (m, d, y) = (p.next()??, p.next()??, p.next()??);
        Some((if y < 70 { y + 2000 } else if y < 100 { y + 1900 } else { y }, m, d))
    })?;
    let time = clock(w.get(1)?.0)?;
    let (what, end) = *w.get(2)?;
    let rest = line.get(end..)?;
    let (kind, link, size, name) = match what.to_ascii_uppercase().as_str() {
        "<DIR>" => (Kind::Folder, false, 0, rest.trim_start()),
        "<JUNCTION>" | "<SYMLINKD>" | "<SYMLINK>" => (Kind::Other, true, 0, rest.trim_start()),
        n => (Kind::File, false, number(&n.replace(',', ""))? as u64, rest.get(1..)?),
    };
    let (name, to) = match name.strip_suffix(']').and_then(|n| n.split_once(" [")).filter(|_| link) {
        Some((n, t)) => (n, Some(t.to_string())),
        None => (name, None),
    };
    let meta = Meta { kind, link, size, mode: None, modified: seconds(date, time).and_then(|t| u32::try_from(t).ok()), owner: None };
    (!name.is_empty()).then(|| Found { name: name.into(), meta, to, local: true })
}

/// Everything in a list, or `None` if it is written in a way that is not known here. `now` is what
/// a date without a year is measured against.
pub fn read(text: &str, for_programs: bool, now: i64) -> Option<Vec<Found>> {
    let (mut all, mut odd) = (vec![], false);
    for line in text.split('\n').map(|l| l.strip_suffix('\r').unwrap_or(l)).filter(|l| !l.trim().is_empty()) {
        let found = if for_programs { facts(line) } else { unix(line, now).or_else(|| windows(line)) };
        match found {
            Some(f) => all.push(f),
            None => odd |= !(line.to_ascii_lowercase().starts_with("total ") || for_programs && line.contains('=')),
        }
    }
    (!all.is_empty() || !odd).then_some(all)
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 30 December 2026, 22:50.
    const NOW: i64 = 1_798_671_000;

    fn one(line: &str) -> Found {
        read(line, false, NOW).unwrap_or_default().pop().unwrap_or_else(|| panic!("{line}"))
    }

    #[test]
    fn dates_go_both_ways() {
        assert_eq!(stamp("19700101000000"), Some(0));
        assert_eq!(stamp("20240203040506"), Some(1_706_933_106));
        assert_eq!(stamp("20240203040506.123"), Some(1_706_933_106));
        for bad in ["", "2024", "2024020304050x", "20241303040506", "18991231000000", "é0240203040506"] {
            assert_eq!(stamp(bad), None, "{bad}");
        }
        for t in [0, 951_782_399, 951_782_400, 951_868_800, 1_582_934_400, 1_704_067_199, 1_704_067_200, 1_735_689_599, 1_798_671_000, 4_102_444_800] {
            assert_eq!(stamp(&stamped(t)), Some(t), "{}", stamped(t));
        }
        assert_eq!(stamped(1_582_934_400), "20200229000000");
    }

    #[test]
    fn lists_for_people() {
        let f = one("-rw-r-----    1 1000     1000            6 Feb 03  2024 plain.txt");
        assert_eq!((f.name.as_str(), f.meta.kind, f.meta.size, f.meta.mode, f.meta.modified, f.local), ("plain.txt", Kind::File, 6, Some(0o640), stamp("20240203000000"), false));
        // To the minute, this year or the one before.
        assert_eq!(one("-rw-r--r--    1 1000     1000            2 Dec 30 22:42  leading").meta.modified, stamp("20261230224200"));
        assert_eq!(one("-rw-r--r--    1 1000     1000            2 Dec 31 10:00 ahead").meta.modified, stamp("20261231100000"));
        assert_eq!(one("-rw-r--r--    1 1000     1000            2 Dec 31 23:00 last year").meta.modified, stamp("20251231230000"));
        assert_eq!(one("-rw-r--r--    1 1000     1000            2 Dec 30 22:42  leading").name, " leading");
        let f = one("lrwxrwxrwx   1 tester   tester          6 Dec 30 22:42 to -> it -> folder");
        assert_eq!((f.name.as_str(), f.to.as_deref(), f.meta.link, f.meta.kind), ("to", Some("it -> folder"), true, Kind::Other));
        assert_eq!(one("-rw-r--r-- 1 a b 2 Dec 30 22:42 x -> y").name, "x -> y", "only a link is one");
        assert!(one("drwxr-xr-x+  2 tester   tester       4096 Jan  2  2025 a folder").meta.is_real_folder());
        assert_eq!(one("drwxrwsr-t   2 0 0 4096 Jan  2  2025 x").meta.mode, Some(0o3775));
        assert_eq!(one("-rwSr--r-T   1 0 0 4096 Jan  2  2025 x").meta.mode, Some(0o5644));
        // Without a group, with the day first, with other dates, and a device instead of a size.
        assert_eq!(one("-rw-r--r-- 1 owner 1803128 Jul 10 10:18 ls-lR.Z").meta.size, 1_803_128);
        assert_eq!(one("-rw-r--r-- 1 owner group 77 2 Jan 2025 day first").name, "day first");
        assert_eq!(one("-rw-r--r-- 1 o g 77 2024-02-03 04:05 iso").meta.modified, stamp("20240203040500"));
        assert_eq!(one("crw-rw-rw- 1 root root 1, 3 Jan 2 2025 null").meta.kind, Kind::Other);
        assert_eq!(one("-rw-r--r-- 1 11 12 5 Jan 2 2025 5 Feb 6 2024 y").name, "5 Feb 6 2024 y");
    }

    #[test]
    fn lists_from_windows() {
        let f = one("02-03-24  04:05PM       <DIR>          my folder");
        assert_eq!((f.name.as_str(), f.meta.kind, f.meta.modified, f.meta.mode), ("my folder", Kind::Folder, stamp("20240203160500"), None));
        let f = one("12-31-2025  12:00AM            1,234,567 a file.txt");
        assert_eq!((f.name.as_str(), f.meta.size, f.meta.modified), ("a file.txt", 1_234_567, stamp("20251231000000")));
        let f = one("02-03-24  04:05AM       <SYMLINKD>     here [C:\\there]");
        assert_eq!((f.name.as_str(), f.to.as_deref(), f.meta.link), ("here", Some("C:\\there"), true));
    }

    #[test]
    fn lists_for_programs() {
        let text = "modify=20261230224207;perm=adfrw;size=6;type=OS.unix=symlink;UNIX.mode=0777; to-folder\r\n\
                    modify=20261230224207;perm=flcdmpe;type=pdir;UNIX.mode=0755; ..\r\n\
                    modify=20261230224207;perm=flcdmpe;type=cdir;UNIX.mode=0755; .\r\n\
                    Type=file;Size=2;Modify=20250102030405.5;  leading; and = more\r\n\
                    type=dir;sizd=4096; a folder\r\n\
                    type=OS.unix=slink:/etc/x;size=1; to-x\r\n";
        let all = read(text, true, NOW).unwrap();
        assert_eq!(all.iter().map(|f| (f.name.as_str(), f.meta.kind, f.meta.link, f.to.as_deref())).collect::<Vec<_>>(), [
            ("to-folder", Kind::Other, true, None),
            (" leading; and = more", Kind::File, false, None),
            ("a folder", Kind::Folder, false, None),
            ("to-x", Kind::Other, true, Some("/etc/x")),
        ]);
        assert_eq!((all[1].meta.size, all[1].meta.modified, all[0].meta.mode), (2, stamp("20250102030405"), Some(0o777)));
    }

    #[test]
    fn what_is_not_a_list() {
        assert_eq!(read("", false, NOW), Some(vec![]));
        assert_eq!(read("total 0\r\n", false, NOW), Some(vec![]));
        assert_eq!(read("Directory DISK$USER:[ME]\r\nLOGIN.COM;1   2/3\r\n", false, NOW), None);
        assert_eq!(read("type=cdir; .\r\n", true, NOW), Some(vec![]));
        for odd in ["-", "-rw", "-rw-r--r--", "-rw-r--r-- 1 a b 2 Dec 30 22:42", "-rw-r--r-- 1 a b 2 Dec 30 22:42 ", "é", "d\u{0}", "02-03-24 04:05PM", "-rw-r--r-- 1 a b 99999999999999999999 Dec 30 22:42 x"] {
            assert_eq!(read(odd, false, NOW), None, "{odd:?}");
        }
    }
}

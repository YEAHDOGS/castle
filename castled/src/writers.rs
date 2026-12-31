//! Which programs are reading and writing the box's disks right now.
//!
//! Linux counts, for every process, how many bytes it has caused to be read from and
//! written to storage (`read_bytes` and `write_bytes` in /proc/<pid>/io). Those files are
//! closed to other accounts, so the daemon, running as the unprivileged `castle` account,
//! cannot read them for anyone but itself. As with the terminal (console.rs), the part that
//! needs root is a second, tiny job of this same binary: `castled activity`, started by
//! systemd once per connection on a socket only `castle` may open
//! (os/tools/castle/box/castle-activity.socket).
//!
//! What it does, every time, and nothing else:
//!   * It reads nothing from the connection. Whatever the other end sends is never looked at,
//!     so there is no request to get wrong: the answer is always the same kind of report.
//!   * It reads every process's counters, waits about a second, reads them again, and writes
//!     one JSON document: the busiest ~15 by bytes written per second (then read), with the
//!     program's name, its account and the start of its command line. Then it exits.
//!
//! What it does not do or protect against:
//!   * A command line can hold a secret someone typed as an argument. Admins see the first
//!     120 characters, the same as `ps` shows anyone on the box.
//!   * A program that starts and ends inside the second is not seen, and bytes are counted
//!     when a program hands them to the system, which may write them to the disk a few
//!     seconds later. The numbers say who is causing the writes, not which disk took them:
//!     Linux does not split these counters by disk.
//!   * Accounts are named from /etc/passwd only; one from elsewhere (a directory server)
//!     shows as its number.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::{
    collections::HashMap,
    io::{Read, Write},
    path::Path,
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

/// The time between the two readings.
pub const GAP: Duration = Duration::from_millis(5000);
/// How many programs the report lists.
pub const MOST: usize = 15;
/// How much of a command line is shown.
pub const COMMAND_CHARS: usize = 120;

/// Bytes a process has caused to be read from and written to storage since it started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct IoCounters {
    pub read_bytes: u64,
    pub write_bytes: u64,
}

#[derive(Serialize, Debug, Clone, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Writer {
    pub pid: u32,
    pub name: String,
    pub account: String,
    pub command: String,
    pub write_bytes: u64,
    pub read_bytes: u64,
    pub write_bytes_per_sec: u64,
    pub read_bytes_per_sec: u64,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub available: bool,
    /// Milliseconds since 1970, by the box's clock, when the second reading was taken.
    pub at: u64,
    /// How far apart the two readings were.
    pub sampled_ms: u64,
    pub writers: Vec<Writer>,
}

/// Reads `read_bytes:` and `write_bytes:` out of the text of /proc/<pid>/io.
pub fn parse_io(text: &str) -> Option<IoCounters> {
    let mut read_bytes = None;
    let mut write_bytes = None;
    for line in text.lines() {
        let Some((key, value)) = line.split_once(':') else { continue };
        let value = value.trim().parse::<u64>().ok();
        match key.trim() {
            "read_bytes" => read_bytes = value,
            "write_bytes" => write_bytes = value,
            _ => {}
        }
    }
    Some(IoCounters { read_bytes: read_bytes?, write_bytes: write_bytes? })
}

/// The real account number from the text of /proc/<pid>/status ("Uid:\t1000\t1000\t...").
pub fn parse_uid(status: &str) -> Option<u32> {
    status.lines().find_map(|line| line.strip_prefix("Uid:")).and_then(|rest| rest.split_whitespace().next()).and_then(|uid| uid.parse().ok())
}

/// Account numbers to names, from the text of /etc/passwd.
pub fn parse_accounts(passwd: &str) -> HashMap<u32, String> {
    passwd
        .lines()
        .filter(|line| !line.starts_with('#'))
        .filter_map(|line| {
            let mut fields = line.split(':');
            let name = fields.next()?;
            let uid = fields.nth(1)?.parse().ok()?;
            Some((uid, name.to_string()))
        })
        .collect()
}

/// A command line from /proc/<pid>/cmdline (arguments separated by NUL), one line, cut short.
pub fn parse_command(raw: &[u8]) -> String {
    let text = String::from_utf8_lossy(raw);
    let joined = text.split('\0').filter(|part| !part.is_empty()).collect::<Vec<_>>().join(" ");
    let clean: String = joined.chars().map(|c| if c.is_control() { ' ' } else { c }).collect();
    let mut cut: String = clean.chars().take(COMMAND_CHARS).collect();
    if clean.chars().count() > COMMAND_CHARS {
        cut.push('…');
    }
    cut
}

/// Every process's counters under a /proc folder. Processes whose counters cannot be read
/// (gone, or closed to this account) are left out.
pub fn sample(proc_root: &Path) -> HashMap<u32, IoCounters> {
    let Ok(entries) = std::fs::read_dir(proc_root) else { return HashMap::new() };
    entries
        .flatten()
        .filter_map(|entry| {
            let pid: u32 = entry.file_name().to_str()?.parse().ok()?;
            let text = std::fs::read_to_string(entry.path().join("io")).ok()?;
            Some((pid, parse_io(&text)?))
        })
        .collect()
}

/// The processes that read or wrote between two samples, busiest writers first, as
/// (pid, bytes written per second, bytes read per second). A counter that went backwards
/// (the number now belongs to a different process) counts as nothing.
pub fn busiest(before: &HashMap<u32, IoCounters>, after: &HashMap<u32, IoCounters>, seconds: f64, most: usize) -> Vec<(u32, u64, u64)> {
    let seconds = seconds.max(0.001);
    let mut found: Vec<(u32, u64, u64)> = after
        .iter()
        .filter_map(|(pid, now)| {
            let then = before.get(pid)?;
            let wrote = now.write_bytes.saturating_sub(then.write_bytes);
            let read = now.read_bytes.saturating_sub(then.read_bytes);
            (wrote > 0 || read > 0).then(|| (*pid, (wrote as f64 / seconds) as u64, (read as f64 / seconds) as u64))
        })
        .collect();
    found.sort_by(|a, b| b.1.cmp(&a.1).then(b.2.cmp(&a.2)).then(a.0.cmp(&b.0)));
    found.truncate(most);
    found
}

/// Names one process: its program, its account and its command line.
fn describe(proc_root: &Path, pid: u32, accounts: &HashMap<u32, String>, rates: (u64, u64), totals: IoCounters) -> Writer {
    let dir = proc_root.join(pid.to_string());
    let name = std::fs::read_to_string(dir.join("comm")).map(|n| n.trim().to_string()).unwrap_or_default();
    let uid = std::fs::read_to_string(dir.join("status")).ok().as_deref().and_then(parse_uid);
    let account = uid.map(|uid| accounts.get(&uid).cloned().unwrap_or_else(|| uid.to_string())).unwrap_or_default();
    let mut command = std::fs::read(dir.join("cmdline")).map(|raw| parse_command(&raw)).unwrap_or_default();
    if command.is_empty() {
        command = format!("[{name}]"); // a kernel thread has no command line
    }
    Writer { pid, name, account, command, write_bytes: totals.write_bytes, read_bytes: totals.read_bytes, write_bytes_per_sec: rates.0, read_bytes_per_sec: rates.1 }
}

/// Two readings `gap` apart, and the busiest processes between them.
pub fn report(proc_root: &Path, passwd: &Path, gap: Duration) -> Report {
    let started = Instant::now();
    let before = sample(proc_root);
    std::thread::sleep(gap);
    let after = sample(proc_root);
    let elapsed = started.elapsed();
    let accounts = std::fs::read_to_string(passwd).map(|text| parse_accounts(&text)).unwrap_or_default();
    let me = std::process::id();
    let writers = busiest(&before, &after, elapsed.as_secs_f64(), MOST + 1)
        .into_iter()
        .filter(|(pid, _, _)| *pid != me)
        .take(MOST)
        .map(|(pid, wrote, read)| describe(proc_root, pid, &accounts, (wrote, read), after[&pid]))
        .collect();
    Report {
        available: true,
        at: SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0),
        sampled_ms: elapsed.as_millis() as u64,
        writers,
    }
}

/// One answer on one connection. `_input` is the connection's incoming side, and is never
/// read: taking it here and dropping it unread is the whole of how a request is handled.
pub fn answer<R: Read, W: Write>(_input: R, mut out: W, proc_root: &Path, passwd: &Path, gap: Duration) -> std::io::Result<()> {
    let report = report(proc_root, passwd, gap);
    let json = serde_json::to_vec(&report).map_err(std::io::Error::other)?;
    out.write_all(&json)?;
    out.flush()
}

/// `castled activity`: one report on standard output (a socket systemd hands over), then
/// exit. Linux only.
pub fn serve() -> i32 {
    #[cfg(target_os = "linux")]
    {
        match answer(std::io::stdin(), std::io::stdout().lock(), Path::new("/proc"), Path::new("/etc/passwd"), GAP) {
            Ok(()) => 0,
            Err(err) => {
                eprintln!("[castle-activity] could not answer: {err}");
                1
            }
        }
    }
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("castled activity runs on a Linux box only");
        2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const IO: &str = "rchar: 3260131\nwchar: 1873\nsyscr: 1150\nsyscw: 32\nread_bytes: 4096\nwrite_bytes: 20480\ncancelled_write_bytes: 0\n";

    #[test]
    fn the_io_file_is_read() {
        assert_eq!(parse_io(IO), Some(IoCounters { read_bytes: 4096, write_bytes: 20480 }));
        // rchar and wchar count every read and write, cached or not: only the storage ones matter.
        assert_eq!(parse_io("rchar: 5\nwchar: 9\n"), None);
        assert_eq!(parse_io(""), None);
        assert_eq!(parse_io("read_bytes: x\nwrite_bytes: 1\n"), None);
    }

    #[test]
    fn accounts_and_command_lines_are_read() {
        let status = "Name:\tnews\nUmask:\t0022\nState:\tS (sleeping)\nUid:\t1001\t1001\t1001\t1001\nGid:\t1001\n";
        assert_eq!(parse_uid(status), Some(1001));
        assert_eq!(parse_uid("Name:\tx\n"), None);
        let accounts = parse_accounts("root:x:0:0::/root:/bin/bash\n# a comment\ntrader:x:1001:1001::/home/trader:/usr/bin/nologin\nbroken\n");
        assert_eq!(accounts.get(&0).map(String::as_str), Some("root"));
        assert_eq!(accounts.get(&1001).map(String::as_str), Some("trader"));
        assert_eq!(accounts.len(), 2);
        assert_eq!(parse_command(b"/usr/bin/python3\0collector.py\0--every\x001s\0"), "/usr/bin/python3 collector.py --every 1s");
        let long = "a".repeat(300);
        let cut = parse_command(long.as_bytes());
        assert_eq!(cut.chars().count(), COMMAND_CHARS + 1);
        assert!(cut.ends_with('…'));
        assert_eq!(parse_command(b"evil\x1b[2Jline\0"), "evil [2Jline");
    }

    #[test]
    fn the_busiest_writers_come_first() {
        let c = |r, w| IoCounters { read_bytes: r, write_bytes: w };
        let before = HashMap::from([(1, c(0, 0)), (2, c(100, 1000)), (3, c(0, 500)), (4, c(10, 10)), (5, c(0, 9000))]);
        // 1 started reading, 2 wrote 20 KB, 3 did nothing, 4's number was reused (counters
        // went backwards), 5 ended, 6 is new.
        let after = HashMap::from([(1, c(4096, 0)), (2, c(100, 21480)), (3, c(0, 500)), (4, c(0, 0)), (6, c(0, 50000))]);
        let found = busiest(&before, &after, 2.0, 10);
        assert_eq!(found, vec![(2, 10240, 0), (1, 0, 2048)]);
        assert_eq!(busiest(&before, &after, 2.0, 1), vec![(2, 10240, 0)]);
    }

    /// A connection's incoming side that fails the test if anything reads it.
    struct MustNotRead;
    impl Read for MustNotRead {
        fn read(&mut self, _: &mut [u8]) -> std::io::Result<usize> {
            panic!("the helper read from its connection");
        }
    }

    #[test]
    fn the_helper_ignores_its_input_and_answers_one_report() {
        let root = std::env::temp_dir().join(format!("castled-writers-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&root);
        let proc_root = root.join("proc");
        let pid = proc_root.join("4242");
        std::fs::create_dir_all(&pid).unwrap();
        std::fs::write(pid.join("io"), IO).unwrap();
        std::fs::write(pid.join("comm"), "collector\n").unwrap();
        std::fs::write(pid.join("status"), "Uid:\t1001\t1001\t1001\t1001\n").unwrap();
        std::fs::write(pid.join("cmdline"), b"python3\0collector.py\0").unwrap();
        std::fs::create_dir_all(proc_root.join("self")).unwrap(); // not a number: skipped
        std::fs::write(root.join("passwd"), "trader:x:1001:1001::/:/bin/false\n").unwrap();

        let mut out = Vec::new();
        answer(MustNotRead, &mut out, &proc_root, &root.join("passwd"), Duration::ZERO).unwrap();
        let json: serde_json::Value = serde_json::from_slice(&out).unwrap();
        assert_eq!(json["available"], true);
        // Nothing changed between the two readings, so nobody is listed.
        assert_eq!(json["writers"], serde_json::json!([]));

        // The same process, described, as the report would list it.
        let accounts = parse_accounts("trader:x:1001:1001::/:/bin/false\n");
        let writer = describe(&proc_root, 4242, &accounts, (20480, 0), parse_io(IO).unwrap());
        assert_eq!((writer.write_bytes, writer.read_bytes), (20480, 4096));
        assert_eq!((writer.name.as_str(), writer.account.as_str(), writer.command.as_str()), ("collector", "trader", "python3 collector.py"));
        let _ = std::fs::remove_dir_all(&root);
    }
}

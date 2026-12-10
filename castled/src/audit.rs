//! The kernel's audit records, read into the global log: who changed what on BIGSHIP and in
//! Castle's own setup, whoever did it (root included) and however (Castle, a shell, a script,
//! a program run over the network).
//!
//! The box's auditd watches (/etc/audit/rules.d/castle.rules), each with a key:
//!   castle-bigship   every write, removal, rename, permission or date change on BIGSHIP
//!   castle-config    /etc/castle (folder types), fstab, udev rules, systemd units
//!   castle-binaries  /opt/castle (Castle's own programs and pages)
//!   castle-audit     the audit setup itself, and every run of auditctl
//!   castle-mount     mounting and unmounting (only Castle's drives are kept)
//!
//! auditd writes /var/log/audit/audit.log, readable by the castle group. Castle reads what is
//! new every LOOK_EVERY, gathers the records of one program doing one kind of thing in one
//! folder into one entry ("rm, run as root by wellacruz, removed 3 items in BIGSHIP/Music:
//! …"), and writes that into the global log. What anything but Castle changes is an alert,
//! so every watching app hears of it. Castle's own changes are written too, quietly: Castle's
//! access log already says who asked for them.
//!
//! Each file's own records stay in the audit log (20 files of 8 MB, rotated by auditd); an
//! entry here names at most EXAMPLES of them. Where the audit log was read up to is kept in
//! the global log's state file, with the file's inode, so a rotation is followed.

use std::{
    collections::BTreeMap,
    io::{Read, Seek, SeekFrom},
    path::Path,
    time::Duration,
};

use serde::{Deserialize, Serialize};

pub const AUDIT_LOG: &str = "/var/log/audit/audit.log";
/// How often the box looks for new audit records.
pub const LOOK_EVERY: Duration = Duration::from_secs(10);
/// The most read in one look; the rest waits for the next.
const MAX_READ: u64 = 8 << 20;
/// How many of the changed files an entry names.
const EXAMPLES: usize = 5;
/// An event this fresh at the very end of what was read may still be being written.
const SETTLE_MS: u64 = 2000;
/// Castle's own program: what it changes is in its access log already.
const CASTLED: &str = "/opt/castle/bin/castled";
const BIGSHIP: &str = "/srv/castle/drives/bigship";
const DRIVES: &str = "/srv/castle/drives";
/// The audit id of something no person signed in to start (a service).
const NO_LOGIN: u32 = u32::MAX;

/// Where the audit log was read up to.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Place {
    pub inode: u64,
    pub offset: u64,
}

/// One audit event: a system call and the files it named.
#[derive(Debug, Default, Clone, PartialEq)]
pub struct Event {
    pub serial: u64,
    /// ms since 1970.
    pub at: u64,
    pub key: String,
    pub syscall: u32,
    pub success: bool,
    pub auid: u32,
    pub uid: u32,
    pub comm: String,
    pub exe: String,
    pub cwd: String,
    /// (name, nametype) of each PATH record.
    pub paths: Vec<(String, String)>,
}

/// One line for the global log.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub at: u64,
    pub action: &'static str,
    pub detail: String,
}

/// `key=value` pairs of one record; values may be "quoted". Stops at the enriched part (\x1d).
fn fields(line: &str) -> BTreeMap<&str, &str> {
    let line = line.split('\u{1d}').next().unwrap_or("");
    let mut out = BTreeMap::new();
    let mut rest = line;
    while let Some(eq) = rest.find('=') {
        let key = rest[..eq].trim_start().rsplit(' ').next().unwrap_or("");
        let after = &rest[eq + 1..];
        let (value, next) = if let Some(quoted) = after.strip_prefix('"') {
            match quoted.find('"') {
                Some(end) => (&quoted[..end], &quoted[end + 1..]),
                None => (quoted, ""),
            }
        } else {
            match after.find(' ') {
                Some(end) => (&after[..end], &after[end..]),
                None => (after, ""),
            }
        };
        out.entry(key).or_insert(value);
        rest = next;
    }
    out
}

/// A name auditd wrote unquoted is hex (it had a space or an odd character in it).
fn name_of(raw: &str, quoted: bool) -> String {
    if quoted || raw.len() % 2 == 1 || !raw.bytes().all(|b| b.is_ascii_hexdigit()) {
        return raw.to_string();
    }
    let bytes: Option<Vec<u8>> = (0..raw.len()).step_by(2).map(|i| u8::from_str_radix(&raw[i..i + 2], 16).ok()).collect();
    bytes.map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_else(|| raw.to_string())
}

/// `audit(1765350000.123:456)` -> (ms, serial).
fn stamp(line: &str) -> Option<(u64, u64)> {
    let inside = line.split("msg=audit(").nth(1)?.split(')').next()?;
    let (time, serial) = inside.split_once(':')?;
    let (secs, millis) = time.split_once('.').unwrap_or((time, "0"));
    Some((secs.parse::<u64>().ok()? * 1000 + millis.parse::<u64>().unwrap_or(0), serial.parse().ok()?))
}

/// The audit events in `text` that carry one of Castle's keys, in order.
pub fn parse(text: &str) -> Vec<Event> {
    let mut events: BTreeMap<u64, Event> = BTreeMap::new();
    for line in text.lines() {
        let Some(kind) = line.strip_prefix("type=").and_then(|t| t.split(' ').next()) else { continue };
        let Some((at, serial)) = stamp(line) else { continue };
        let f = fields(line);
        let event = events.entry(serial).or_insert_with(|| Event { serial, at, auid: NO_LOGIN, ..Default::default() });
        match kind {
            "SYSCALL" => {
                event.key = f.get("key").filter(|k| **k != "(null)").unwrap_or(&"").to_string();
                event.syscall = f.get("syscall").and_then(|s| s.parse().ok()).unwrap_or(0);
                event.success = f.get("success") == Some(&"yes");
                event.auid = f.get("auid").and_then(|s| s.parse().ok()).unwrap_or(NO_LOGIN);
                event.uid = f.get("uid").and_then(|s| s.parse().ok()).unwrap_or(0);
                event.comm = f.get("comm").unwrap_or(&"").to_string();
                event.exe = f.get("exe").unwrap_or(&"").to_string();
            }
            "CWD" => event.cwd = f.get("cwd").unwrap_or(&"").to_string(),
            "PATH" => {
                let quoted = line.contains("name=\"");
                if let Some(name) = f.get("name").filter(|n| **n != "(null)") {
                    event.paths.push((name_of(name, quoted), f.get("nametype").unwrap_or(&"").to_string()));
                }
            }
            _ => {}
        }
    }
    events.into_values().filter(|e| e.key.starts_with("castle-")).collect()
}

/// What a system call did, said of the files (x86_64 numbers).
fn verb(syscall: u32, created: bool) -> &'static str {
    match syscall {
        87 | 263 | 84 => "removed",
        82 | 264 | 316 => "moved or renamed",
        83 | 258 => "made",
        2 | 257 | 437 | 85 if created => "made",
        2 | 257 | 437 | 85 | 76 | 77 => "wrote to",
        90 | 91 | 268 | 452 | 92 | 93 | 94 | 260 => "changed the permissions of",
        188..=190 | 197..=199 => "changed the attributes of",
        132 | 235 | 280 | 261 => "changed the dates of",
        86 | 265 | 88 | 266 => "linked",
        165 => "mounted",
        166 => "unmounted",
        59 | 322 => "ran",
        _ => "changed",
    }
}

fn absolute(name: &str, cwd: &str) -> String {
    if name.starts_with('/') || cwd.is_empty() { name.to_string() } else { format!("{}/{}", cwd.trim_end_matches('/'), name.trim_start_matches("./")) }
}

/// The folder a change is reported under: BIGSHIP/<top folder>, or the file's own folder.
fn area(path: &str) -> String {
    if let Some(inside) = path.strip_prefix(BIGSHIP) {
        let top = inside.trim_start_matches('/').split('/').next().unwrap_or("");
        let is_file_at_top = !inside.trim_start_matches('/').contains('/');
        return if top.is_empty() || is_file_at_top { "BIGSHIP".into() } else { format!("BIGSHIP/{top}") };
    }
    Path::new(path).parent().map(|p| p.display().to_string()).unwrap_or_else(|| path.to_string())
}

/// Who, in words: "root, signed in as sam", "sam", "a service running as root".
fn who(uid: u32, auid: u32, name: &dyn Fn(u32) -> String) -> String {
    match (auid == NO_LOGIN, uid == auid) {
        (true, _) => format!("a service running as {}", name(uid)),
        (false, true) => name(uid),
        (false, false) => format!("{}, signed in as {},", name(uid), name(auid)),
    }
}

fn action_for(key: &str, by_castle: bool) -> &'static str {
    match key {
        "castle-bigship" if by_castle => "files.by-castle",
        "castle-bigship" => "files.changed",
        "castle-config" => "box.config-changed",
        "castle-binaries" => "box.castle-changed",
        "castle-audit" => "box.audit-changed",
        "castle-mount" => "box.drive-mount",
        _ => "box.config-changed",
    }
}

/// The events gathered into global log lines: one per program, person, kind of change and
/// folder, in the order they began. `name` turns a uid into an account name.
pub fn changes(events: &[Event], name: &dyn Fn(u32) -> String) -> Vec<Change> {
    struct Group {
        at: u64,
        action: &'static str,
        head: String,
        files: Vec<String>,
        count: usize,
    }
    let mut groups: Vec<(String, Group)> = Vec::new();
    for e in events {
        let real: Vec<&(String, String)> = e.paths.iter().filter(|(_, t)| t != "PARENT").collect();
        let created = real.iter().any(|(_, t)| t == "CREATE");
        let mut files: Vec<String> = real.iter().map(|(n, _)| absolute(n, &e.cwd)).collect();
        files.dedup();
        if e.key == "castle-mount" {
            // Every mount on the box is seen; only Castle's drives belong here.
            files.retain(|f| f.starts_with(DRIVES));
            if files.is_empty() {
                continue;
            }
        }
        if e.key == "castle-audit" && e.syscall == 59 && e.comm == "auditctl" && !e.success {
            continue;
        }
        let Some(first) = files.first().cloned().or_else(|| (!e.exe.is_empty()).then(|| e.exe.clone())) else { continue };
        let by_castle = e.exe == CASTLED;
        let action = action_for(&e.key, by_castle);
        let what = verb(e.syscall, created);
        let program = if e.comm.is_empty() { e.exe.clone() } else if e.exe.is_empty() { e.comm.clone() } else { format!("{} ({})", e.comm, e.exe) };
        let place = area(&first);
        let head = if e.success {
            format!("{} {what}", who(e.uid, e.auid, name))
        } else {
            format!("{} tried, and was refused: {what}", who(e.uid, e.auid, name))
        };
        let head = format!("{head} {{n}} in {place}, with {program}");
        let group_key = format!("{action}|{head}");
        let at = e.at;
        match groups.iter_mut().find(|(k, _)| *k == group_key) {
            Some((_, g)) => {
                g.count += 1;
                for f in files {
                    if g.files.len() < EXAMPLES && !g.files.contains(&f) {
                        g.files.push(f);
                    }
                }
            }
            None => {
                files.truncate(EXAMPLES);
                groups.push((group_key, Group { at, action, head, files, count: 1 }));
            }
        }
    }
    groups
        .into_iter()
        .map(|(_, g)| {
            let n = if g.count == 1 { "1 item".to_string() } else { format!("{} items", g.count) };
            let shown: Vec<String> = g.files.iter().map(|f| f.rsplit('/').next().unwrap_or(f).to_string()).collect();
            let more = g.count.saturating_sub(shown.len());
            let tail = if shown.is_empty() { String::new() } else if more > 0 { format!(": {} and {more} more", shown.join(", ")) } else { format!(": {}", shown.join(", ")) };
            Change { at: g.at, action: g.action, detail: format!("{}{tail}.", g.head.replace("{n}", &n)) }
        })
        .collect()
}

/// Account names by uid, from /etc/passwd.
pub fn account_names() -> impl Fn(u32) -> String {
    let table: BTreeMap<u32, String> = std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut parts = l.split(':');
            let name = parts.next()?.to_string();
            let uid = parts.nth(1)?.parse().ok()?;
            Some((uid, name))
        })
        .collect();
    move |uid| table.get(&uid).cloned().unwrap_or_else(|| format!("user {uid}"))
}

/// Reads what is new in the audit log since `place`, following a rotation. Returns the text
/// to look at and moves `place` to its end, holding back an event that may be half written.
#[cfg(unix)]
pub fn read_new(place: &mut Place, now_ms: u64) -> String {
    use std::os::unix::fs::MetadataExt;
    let Ok(meta) = std::fs::metadata(AUDIT_LOG) else { return String::new() };
    let mut text = String::new();
    if place.inode != 0 && meta.ino() != place.inode {
        // auditd rotated: the rest of the file read before is now audit.log.1.
        let old = format!("{AUDIT_LOG}.1");
        if std::fs::metadata(&old).is_ok_and(|m| m.ino() == place.inode) {
            text.push_str(&read_from(&old, place.offset).0);
        }
        *place = Place { inode: meta.ino(), offset: 0 };
    }
    if place.inode == 0 {
        place.inode = meta.ino();
    }
    if meta.len() < place.offset {
        place.offset = 0;
    }
    let (fresh, used) = read_from(AUDIT_LOG, place.offset);
    let held = hold_back(&fresh, now_ms);
    place.offset += (used.min(held)) as u64;
    text.push_str(&fresh[..held.min(fresh.len())]);
    text
}

#[cfg(not(unix))]
pub fn read_new(_place: &mut Place, _now_ms: u64) -> String {
    String::new()
}

/// Whole lines from `offset`, at most MAX_READ; and how many bytes they are.
fn read_from(file: &str, offset: u64) -> (String, usize) {
    let Ok(mut f) = std::fs::File::open(file) else { return (String::new(), 0) };
    if f.seek(SeekFrom::Start(offset)).is_err() {
        return (String::new(), 0);
    }
    let mut bytes = Vec::new();
    let _ = f.by_ref().take(MAX_READ).read_to_end(&mut bytes);
    let whole = bytes.iter().rposition(|b| *b == b'\n').map_or(0, |i| i + 1);
    bytes.truncate(whole);
    (String::from_utf8_lossy(&bytes).into_owned(), whole)
}

/// How much of `text` to take now: all of it, unless its last event is younger than
/// SETTLE_MS (its records may still be coming), which then waits for the next look.
fn hold_back(text: &str, now_ms: u64) -> usize {
    let Some(last) = text.lines().last().and_then(stamp) else { return text.len() };
    if now_ms.saturating_sub(last.0) >= SETTLE_MS {
        return text.len();
    }
    let mut at = 0;
    for line in text.split_inclusive('\n') {
        if stamp(line).is_some_and(|s| s.1 == last.1) {
            return at;
        }
        at += line.len();
    }
    text.len()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LOG: &str = r#"type=SYSCALL msg=audit(1765350000.100:40): arch=c000003e syscall=263 success=yes exit=0 a0=ffffff9c items=2 ppid=1 pid=7 auid=1000 uid=0 gid=0 euid=0 comm="rm" exe="/usr/bin/rm" subj=unconfined key="castle-bigship"ARCH=x86_64 SYSCALL=unlinkat AUID="sam" UID="root"
type=CWD msg=audit(1765350000.100:40): cwd="/srv/castle/drives/bigship/Music"
type=PATH msg=audit(1765350000.100:40): item=0 name="/srv/castle/drives/bigship/Music" inode=5 nametype=PARENT
type=PATH msg=audit(1765350000.100:40): item=1 name="a.mp3" inode=6 nametype=DELETE
type=PROCTITLE msg=audit(1765350000.100:40): proctitle=726D
type=SYSCALL msg=audit(1765350000.200:41): arch=c000003e syscall=263 success=yes exit=0 auid=1000 uid=0 comm="rm" exe="/usr/bin/rm" key="castle-bigship"
type=CWD msg=audit(1765350000.200:41): cwd="/srv/castle/drives/bigship/Music"
type=PATH msg=audit(1765350000.200:41): item=1 name=6220632E6D7033 inode=7 nametype=DELETE
type=SYSCALL msg=audit(1765350001.000:42): arch=c000003e syscall=258 success=yes exit=0 auid=4294967295 uid=956 comm="castled" exe="/opt/castle/bin/castled" key="castle-bigship"
type=PATH msg=audit(1765350001.000:42): item=1 name="/srv/castle/drives/bigship/New" nametype=CREATE
type=SYSCALL msg=audit(1765350002.000:43): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=0 comm="nano" exe="/usr/bin/nano" key="castle-config"
type=PATH msg=audit(1765350002.000:43): item=1 name="/etc/castle/folders.json" nametype=NORMAL
type=SYSCALL msg=audit(1765350003.000:44): arch=c000003e syscall=165 success=yes exit=0 auid=4294967295 uid=0 comm="mount" exe="/usr/bin/mount" key="castle-mount"
type=PATH msg=audit(1765350003.000:44): item=0 name="/run/user/1000/doc" nametype=NORMAL
type=SYSCALL msg=audit(1765350004.000:45): arch=c000003e syscall=4 success=yes exit=0 auid=1000 uid=0 comm="ls" exe="/usr/bin/ls" key=(null)
"#;

    fn names(uid: u32) -> String {
        match uid {
            0 => "root".into(),
            1000 => "sam".into(),
            956 => "castle".into(),
            _ => format!("user {uid}"),
        }
    }

    #[test]
    fn audit_records_become_plain_lines_about_who_changed_what() {
        let events = parse(LOG);
        assert_eq!(events.len(), 5, "the ls has no Castle key");
        assert_eq!(events[1].paths[0].0, "b c.mp3", "a hex name is read back");
        let said = changes(&events, &names);
        assert_eq!(said.len(), 3, "the mount of something else is left out");
        assert_eq!(said[0].action, "files.changed");
        assert_eq!(said[0].at, 1765350000100);
        assert_eq!(said[0].detail, "root, signed in as sam, removed 2 items in BIGSHIP/Music, with rm (/usr/bin/rm): a.mp3, b c.mp3.");
        assert_eq!(said[1].action, "files.by-castle");
        assert_eq!(said[1].detail, "a service running as castle made 1 item in BIGSHIP, with castled (/opt/castle/bin/castled): New.");
        assert_eq!(said[2].action, "box.config-changed");
        assert!(said[2].detail.contains("wrote to 1 item in /etc/castle, with nano"), "{}", said[2].detail);
    }

    #[test]
    fn a_refused_change_says_so_and_many_files_are_counted_not_listed() {
        let mut lines = String::new();
        for i in 0..12 {
            lines.push_str(&format!("type=SYSCALL msg=audit(1765350000.{i:03}:{}): syscall=87 success={} auid=1000 uid=1000 comm=\"rm\" exe=\"/usr/bin/rm\" key=\"castle-bigship\"\ntype=PATH msg=audit(1765350000.{i:03}:{}): item=1 name=\"/srv/castle/drives/bigship/Videos/x/{i}.mkv\" nametype=DELETE\n", 100 + i, if i < 11 { "yes" } else { "no" }, 100 + i));
        }
        let said = changes(&parse(&lines), &names);
        assert_eq!(said.len(), 2);
        assert!(said[0].detail.starts_with("sam removed 11 items in BIGSHIP/Videos, with rm (/usr/bin/rm): 0.mkv, 1.mkv, 2.mkv, 3.mkv, 4.mkv and 6 more."), "{}", said[0].detail);
        assert!(said[1].detail.starts_with("sam tried, and was refused: removed 1 item"), "{}", said[1].detail);
    }

    #[test]
    fn a_half_written_last_event_waits_for_the_next_look() {
        let text = "type=SYSCALL msg=audit(1000.000:1): key=\"castle-bigship\"\ntype=SYSCALL msg=audit(5000.000:2): key=\"castle-bigship\"\n";
        let first_line = text.find('\n').unwrap() + 1;
        assert_eq!(hold_back(text, 5_000_500), first_line, "the event from half a second ago waits");
        assert_eq!(hold_back(text, 5_010_000), text.len(), "ten seconds on, it is taken");
    }
}

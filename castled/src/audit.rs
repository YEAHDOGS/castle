//! The kernel's audit records, read into the global log: who changed what on Castle's drives
//! and in its setup, and everything a signed-in person does on the box, whoever did it (root
//! included) and however (Castle, a shell, a script, a program run over the network). Things
//! done to the box behind Castle's back (over SSH, with sudo) are in the global log like
//! everything done through Castle: the kernel sees both the same way.
//!
//! The box's auditd watches (/etc/audit/rules.d/castle.rules), each with a key:
//!   castle-drives        every write, removal, rename, permission or date change on any of
//!                        Castle's drives under /srv/castle/drives (castle-bigship: older rules)
//!   castle-config        /etc/castle (folder types), fstab, udev rules, systemd units
//!   castle-binaries      /opt/castle (Castle's own programs and pages)
//!   castle-audit         the audit setup itself, and every run of auditctl
//!   castle-mount         mounting and unmounting (only Castle's drives are kept)
//!   castle-person-ran    every program a signed-in person runs, as any account, with its
//!                        command line
//!   castle-person-wrote  every file a signed-in person writes anywhere on the box
//!   castle-person-exit   how each program a signed-in person ran ended (exit_group's status);
//!                        not written to the global log, read by runs.rs for a sign-in's commands
//!
//! auditd writes /var/log/audit/audit.log, readable by the castle group. Castle reads what is
//! new every LOOK_EVERY, gathers the records of one program doing one kind of thing in one
//! folder into one entry ("rm, run as root by sam, removed 3 items in BIGSHIP/Music:
//! …"), and writes that into the global log. A command a person ran is an entry of its own,
//! word for word. What anything but Castle changes on its drives is an alert, so every
//! watching app hears of it. Castle's own changes are written too, quietly: Castle's access
//! log already says who asked for them.
//!
//! A hosted app (Money24) runs under its own account, and systemd starts its services with
//! that account as their audit id, so the kernel files its work with what signed-in people do.
//! What it does as itself, with no terminal, in its own account (writing its files, running
//! its programs) is `app.wrote` and `app.ran`, not `person.*`: it comes all day and is not a
//! person's doing. What it changes on Castle's drives or setup is not set apart: that is an
//! alert like anything else's.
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
/// Castle's own accounts: castle, and castle-<something> for its helpers (torrents, tether).
const CASTLE_ACCOUNT: &str = "castle";
/// The most commands written for one look; past that, one line says how many more there were.
const MAX_COMMANDS: usize = 80;
/// A command line longer than this is cut, with an ellipsis.
const MAX_COMMAND_CHARS: usize = 400;
/// What a person writes under these is not a file (a terminal, /dev/null, the kernel's knobs).
const NOT_FILES: [&str; 3] = ["/dev/", "/proc/", "/sys/"];
/// The programs of signing in, by their exact place (a copy elsewhere is not one of them): what
/// they write outside Castle's drives is their own bookkeeping (lastlog, faillock, sudo's
/// timestamps, the session's own service manager), and the sign-in itself is in the log already.
/// Their writes to Castle's drives and setup are still written down.
const SIGN_IN_HELPERS: [&str; 10] = [
    "/usr/lib/ssh/sshd-session",
    "/usr/lib/openssh/sshd-session",
    "/usr/bin/sshd",
    "/usr/sbin/sshd",
    "/usr/bin/sudo",
    "/usr/lib/systemd/systemd",
    "/usr/bin/login",
    "/usr/bin/su",
    "/usr/bin/unix_chkpwd",
    "/usr/sbin/unix_chkpwd",
];
/// PAM's password check, run by sudo and su each time: part of the sign-in, not a command.
pub(crate) const PASSWORD_CHECKS: [&str; 2] = ["/usr/bin/unix_chkpwd", "/usr/sbin/unix_chkpwd"];

/// Folders being moved into Lock (lock_move.rs): what Castle does in them is not written in
/// its log, by name or at all. What anyone else does there still is.
static QUIET: std::sync::RwLock<Vec<std::path::PathBuf>> = std::sync::RwLock::new(Vec::new());

pub(crate) fn keep_quiet(folders: impl Iterator<Item = std::path::PathBuf>) {
    let mut quiet = QUIET.write().unwrap_or_else(|broken| broken.into_inner());
    for folder in folders {
        if !quiet.contains(&folder) {
            quiet.push(folder);
        }
    }
}

fn is_quiet(file: &str) -> bool {
    file.contains(&format!("/{}", crate::lock::GOING)) || QUIET.read().unwrap_or_else(|broken| broken.into_inner()).iter().any(|folder| Path::new(file).starts_with(folder))
}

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
    /// The account it acted as (sudo's root, say).
    pub euid: u32,
    /// The terminal it ran on ("pts0"), or "(none)".
    pub tty: String,
    pub comm: String,
    pub exe: String,
    pub cwd: String,
    /// (name, nametype) of each PATH record.
    pub paths: Vec<(String, String)>,
    /// The command line of a program that was run (the EXECVE record), word by word.
    pub argv: Vec<String>,
    pub pid: u32,
    pub ppid: u32,
    /// The login session it belongs to (the kernel's audit session id).
    pub ses: u32,
    /// The system call's first argument, as auditd wrote it (hex): exit_group's status.
    pub a0: String,
    /// What the system call returned (a negative errno when it failed).
    pub exit: i64,
}

/// One line for the global log.
#[derive(Debug, Clone, PartialEq)]
pub struct Change {
    pub at: u64,
    pub action: &'static str,
    pub detail: String,
}

/// `key=value` pairs of one record; values may be "quoted". Stops at the enriched part (\x1d).
pub(crate) fn fields(line: &str) -> BTreeMap<&str, &str> {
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
pub(crate) fn stamp(line: &str) -> Option<(u64, u64)> {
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
                event.euid = f.get("euid").and_then(|s| s.parse().ok()).unwrap_or(event.uid);
                event.comm = f.get("comm").unwrap_or(&"").to_string();
                event.tty = f.get("tty").unwrap_or(&"").to_string();
                event.exe = f.get("exe").unwrap_or(&"").to_string();
                event.pid = f.get("pid").and_then(|s| s.parse().ok()).unwrap_or(0);
                event.ppid = f.get("ppid").and_then(|s| s.parse().ok()).unwrap_or(0);
                event.ses = f.get("ses").and_then(|s| s.parse().ok()).unwrap_or(NO_LOGIN);
                event.a0 = f.get("a0").unwrap_or(&"").to_string();
                event.exit = f.get("exit").and_then(|s| s.parse().ok()).unwrap_or(0);
            }
            "EXECVE" => {
                // argc=3 a0="install" a1="-m" a2=2F746D70... (hex when the word has a space or
                // an odd character in it).
                let argc: usize = f.get("argc").and_then(|s| s.parse().ok()).unwrap_or(0);
                event.argv = (0..argc)
                    .map_while(|i| {
                        let key = format!("a{i}");
                        let raw = f.get(key.as_str())?;
                        Some(name_of(raw, line.contains(&format!(" {key}=\""))))
                    })
                    .collect();
                if event.argv.len() < argc {
                    // A word too long for one record is split over several (a1[0]=, a1[1]=).
                    event.argv.push("…".into());
                }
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

/// If `path` is inside a private member space (`People/<id>/`, `Castle/user/<id>/`,
/// `user/<id>/` on Castle drives) or Castle Lock (`.castle/lock/`), returns its top-level
/// folder scope (`People/<id>`, `Castle/user/<id>`, `user/<id>`, or `.castle/lock`) with
/// zero nested folders or filenames.
fn private_scope(path: &str, on_drives: bool) -> Option<String> {
    let norm = path.replace('\\', "/");
    let segs: Vec<&str> = norm.split('/').filter(|s| !s.is_empty()).collect();
    for (i, seg) in segs.iter().enumerate() {
        if seg.eq_ignore_ascii_case(".castle")
            && segs.get(i + 1).is_some_and(|s| s.eq_ignore_ascii_case("lock"))
        {
            return Some(".castle/lock".to_string());
        }
        if seg.eq_ignore_ascii_case("people")
            && let Some(id) = segs.get(i + 1)
        {
            return Some(format!("People/{id}"));
        }
        if seg.eq_ignore_ascii_case("castle")
            && segs.get(i + 1).is_some_and(|s| s.eq_ignore_ascii_case("user"))
            && let Some(id) = segs.get(i + 2)
        {
            return Some(format!("Castle/user/{id}"));
        }
        if on_drives
            && seg.eq_ignore_ascii_case("user")
            && (i == 0 || !segs[i - 1].eq_ignore_ascii_case("run"))
            && let Some(id) = segs.get(i + 1)
        {
            return Some(format!("user/{id}"));
        }
    }
    None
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
        "castle-drives" | "castle-bigship" if by_castle => "files.by-castle",
        "castle-drives" | "castle-bigship" => "files.changed",
        "castle-person-wrote" => "person.wrote",
        "castle-config" => "box.config-changed",
        "castle-binaries" => "box.castle-changed",
        "castle-audit" => "box.audit-changed",
        "castle-mount" => "box.drive-mount",
        _ => "box.config-changed",
    }
}

/// Castle itself, or one of its own services that nobody signed in to start.
fn by_castle(e: &Event, name: &dyn Fn(u32) -> String) -> bool {
    if e.exe == CASTLED {
        return true;
    }
    let account = name(e.uid);
    e.auid == NO_LOGIN && (account == CASTLE_ACCOUNT || account.starts_with("castle-"))
}

/// A hosted app doing its own work: its account is the audit id, the account it runs as and
/// the one it acts as (no sudo or su to anything else), and there is no terminal (nobody is
/// typing). `apps` are the hosted apps' accounts (notices.rs).
fn by_app(e: &Event, name: &dyn Fn(u32) -> String, apps: &[String]) -> bool {
    let no_terminal = e.tty.is_empty() || e.tty == "(none)";
    e.auid != NO_LOGIN && e.uid == e.auid && e.euid == e.auid && no_terminal && apps.contains(&name(e.auid))
}

/// One word of a command line as a person would type it: quoted when it has a space.
fn shell_word(word: &str) -> String {
    if word.is_empty() {
        return "''".into();
    }
    if word.chars().any(|c| c.is_whitespace() || c == '\'' || c == '"') {
        return format!("'{}'", word.replace('\'', "'\\''"));
    }
    word.to_string()
}

pub(crate) fn command_line(e: &Event) -> String {
    let words: Vec<String> = if e.argv.is_empty() { vec![if e.exe.is_empty() { e.comm.clone() } else { e.exe.clone() }] } else { e.argv.iter().map(|w| shell_word(w)).collect() };
    let line = words.join(" ");
    if line.chars().count() <= MAX_COMMAND_CHARS {
        return line;
    }
    let cut: String = line.chars().take(MAX_COMMAND_CHARS).collect();
    format!("{cut}…")
}

/// The programs people ran, one line each, word for word, in the order they ran. The same
/// command run again by the same person in one look is one line with a count.
fn commands(events: &[&Event], name: &dyn Fn(u32) -> String, action: &'static str) -> Vec<Change> {
    let mut lines: Vec<(String, Change, usize)> = Vec::new();
    for e in events {
        let as_whom = if e.euid != e.uid { format!(" as {}", name(e.euid)) } else { String::new() };
        let head = if e.success { format!("{}{as_whom} ran", who(e.uid, e.auid, name)) } else { format!("{}{as_whom} tried to run, and was refused,", who(e.uid, e.auid, name)) };
        let command = command_line(e);
        let place = if e.cwd.is_empty() { String::new() } else { format!(" (in {})", e.cwd) };
        let key = format!("{head}|{command}|{place}");
        match lines.iter_mut().find(|(k, _, _)| *k == key) {
            Some((_, _, count)) => *count += 1,
            None => lines.push((key, Change { at: e.at, action, detail: format!("{head}: {command}{place}") }, 1)),
        }
    }
    let total = lines.len();
    let mut out: Vec<Change> = lines
        .into_iter()
        .take(MAX_COMMANDS)
        .map(|(_, mut c, count)| {
            if count > 1 {
                c.detail.push_str(&format!(" ({count} times)"));
            }
            c.detail.push('.');
            c
        })
        .collect();
    if total > MAX_COMMANDS {
        let at = out.last().map_or(0, |c| c.at);
        out.push(Change { at, action, detail: format!("…and {} more commands in the same seconds; every one is in the box's audit log ({AUDIT_LOG}).", total - MAX_COMMANDS) });
    }
    out
}

/// The events gathered into global log lines: one per program, person, kind of change and
/// folder, in the order they began; and every program a person ran, word for word (commands).
/// `name` turns a uid into an account name; `apps` are the hosted apps' accounts.
pub fn changes(events: &[Event], name: &dyn Fn(u32) -> String, apps: &[String]) -> Vec<Change> {
    // How each program ended is for a sign-in's own list of commands (runs.rs), not a line here.
    let events: Vec<&Event> = events.iter().filter(|e| e.key != "castle-person-exit").collect();
    let (mut ran, rest): (Vec<&Event>, Vec<&Event>) = events.into_iter().partition(|e| e.key == "castle-person-ran");
    ran.retain(|e| !PASSWORD_CHECKS.contains(&e.exe.as_str()));
    let (app_ran, person_ran): (Vec<&Event>, Vec<&Event>) = ran.into_iter().partition(|e| by_app(e, name, apps));
    let mut out = file_changes(&rest, name, apps);
    out.extend(commands(&person_ran, name, "person.ran"));
    out.extend(commands(&app_ran, name, "app.ran"));
    out.sort_by_key(|c| c.at);
    out
}

fn file_changes(events: &[&Event], name: &dyn Fn(u32) -> String, apps: &[String]) -> Vec<Change> {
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
        if e.key == "castle-person-wrote" {
            files.retain(|f| !NOT_FILES.iter().any(|skip| f.starts_with(skip)));
            if files.is_empty() {
                continue;
            }
        }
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
        if e.key == "castle-person-wrote" && SIGN_IN_HELPERS.contains(&e.exe.as_str()) {
            continue;
        }
        // A change through a file it already had open (fchmod, say) names no file.
        let on_drives = matches!(e.key.as_str(), "castle-drives" | "castle-bigship");
        let castle_did_it = by_castle(e, name);
        // Castle writing its own bookkeeping (the global log among it): writing that down would
        // be another write to write down, without end. The box's rules leave it out already;
        // this holds wherever the vault is.
        if castle_did_it && files.iter().all(|f| f.contains("/.castle/")) {
            continue;
        }
        // Normal Castle operations inside People/<id>/, Castle/user/<id>/, user/<id>/, or
        // .castle/lock/ must never emit private member filenames into global.log or /alerts.
        if castle_did_it {
            let had_files = !files.is_empty();
            files.retain(|f| private_scope(f, on_drives).is_none() && !f.contains("/.castle/") && !is_quiet(f));
            if had_files && files.is_empty() {
                continue;
            }
        }
        // Non-Castle tampering inside a private space or Lock keeps the security alert at the
        // top-level folder (count only), with zero private filenames or nested paths.
        let private_hit = if castle_did_it { None } else { files.iter().find_map(|f| private_scope(f, on_drives)) };
        let place = if let Some(scope) = private_hit {
            files.clear();
            format!("in {scope}")
        } else {
            match files.first() {
                // A name the program gave relative to a folder it had opened (install into a folder,
                // say) comes without that folder, and the working folder is not it. The drive watch
                // matched, so it was on Castle's drives; the command line (person.ran) names the rest.
                Some(f) if on_drives && !f.starts_with(DRIVES) => "in a folder it had open on Castle's drives".to_string(),
                Some(f) => format!("in {}", area(f)),
                None if !e.exe.is_empty() => "it had open".to_string(),
                None => continue,
            }
        };
        // Only what an app writes outside Castle's drives and setup (the person-wrote watch;
        // the narrower watches match first) is its own work.
        let action = if e.key == "castle-person-wrote" && by_app(e, name, apps) { "app.wrote" } else { action_for(&e.key, castle_did_it) };
        let what = verb(e.syscall, created);
        let program = if e.comm.is_empty() { e.exe.clone() } else if e.exe.is_empty() { e.comm.clone() } else { format!("{} ({})", e.comm, e.exe) };
        let head = if e.success {
            format!("{} {what}", who(e.uid, e.auid, name))
        } else {
            format!("{} tried, and was refused: {what}", who(e.uid, e.auid, name))
        };
        let head = format!("{head} {{n}} {place}, with {program}");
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
            949 => "castle-torrent".into(),
            1001 => "money24".into(),
            1002 => "backupd".into(),
            _ => format!("user {uid}"),
        }
    }

    /// What happened at 03:14 on 2026-12-10: a file copied into a person's Downloads over SSH
    /// with sudo, which the box's history did not show.
    const BEHIND_CASTLES_BACK: &str = r#"type=SYSCALL msg=audit(1796290477.100:900): arch=c000003e syscall=59 success=yes exit=0 auid=1000 uid=1000 euid=1000 comm="sudo" exe="/usr/bin/sudo" key="castle-person-ran"
type=EXECVE msg=audit(1796290477.100:900): argc=6 a0="sudo" a1="-S" a2="-p" a3="" a4="bash" a5=2D6320696E7374616C6C
type=CWD msg=audit(1796290477.100:900): cwd="/home/sam"
type=SYSCALL msg=audit(1796290477.300:901): arch=c000003e syscall=59 success=yes exit=0 auid=1000 uid=0 euid=0 comm="install" exe="/usr/bin/install" key="castle-person-ran"
type=EXECVE msg=audit(1796290477.300:901): argc=4 a0="install" a1="-m" a2="644" a3="/tmp/app.apk"
type=SYSCALL msg=audit(1796290477.400:902): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=0 euid=0 comm="install" exe="/usr/bin/install" key="castle-drives"
type=PATH msg=audit(1796290477.400:902): item=0 name="/srv/castle/drives/data/People/owner/Downloads/" nametype=PARENT
type=PATH msg=audit(1796290477.400:902): item=1 name="/srv/castle/drives/data/People/owner/Downloads/app.apk" nametype=CREATE
type=SYSCALL msg=audit(1796290477.500:903): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=1000 euid=1000 comm="bash" exe="/usr/bin/bash" key="castle-person-wrote"
type=PATH msg=audit(1796290477.500:903): item=0 name="/dev/null" nametype=NORMAL
type=SYSCALL msg=audit(1796290477.600:904): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=1000 euid=1000 comm="scp" exe="/usr/bin/scp" key="castle-person-wrote"
type=PATH msg=audit(1796290477.600:904): item=1 name="/tmp/app.apk" nametype=CREATE
type=SYSCALL msg=audit(1796290477.700:905): arch=c000003e syscall=257 success=yes exit=3 auid=4294967295 uid=949 euid=949 comm="qbittorrent" exe="/usr/bin/qbittorrent" key="castle-drives"
type=PATH msg=audit(1796290477.700:905): item=1 name="/srv/castle/drives/data/Open/Torrents/a.mkv" nametype=CREATE
type=SYSCALL msg=audit(1796290477.800:906): arch=c000003e syscall=257 success=yes exit=3 auid=4294967295 uid=956 euid=956 comm="castled" exe="/opt/castle/bin/castled" key="castle-drives"
type=PATH msg=audit(1796290477.800:906): item=1 name="/srv/castle/drives/data/Castle/.castle/security/global.log" nametype=NORMAL
type=SYSCALL msg=audit(1796290477.900:907): arch=c000003e syscall=59 success=yes exit=0 auid=1000 uid=0 euid=0 comm="install" exe="/usr/bin/install" key="castle-person-ran"
type=EXECVE msg=audit(1796290477.900:907): argc=4 a0="install" a1="-m" a2="644" a3="/tmp/app.apk"
type=SYSCALL msg=audit(1796290477.910:908): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=0 euid=0 comm="sshd-session" exe="/usr/lib/ssh/sshd-session" key="castle-person-wrote"
type=PATH msg=audit(1796290477.910:908): item=0 name="/var/lib/lastlog/lastlog2.db" nametype=NORMAL
type=SYSCALL msg=audit(1796290477.920:909): arch=c000003e syscall=59 success=yes exit=0 auid=1000 uid=0 euid=0 comm="unix_chkpwd" exe="/usr/bin/unix_chkpwd" key="castle-person-ran"
type=EXECVE msg=audit(1796290477.920:909): argc=3 a0="/usr/bin/unix_chkpwd" a1="sam" a2="nullok"
type=SYSCALL msg=audit(1796290477.950:910): arch=c000003e syscall=91 success=yes exit=0 auid=1000 uid=0 euid=0 comm="install" exe="/usr/bin/install" key="castle-drives"
type=SYSCALL msg=audit(1796290477.960:911): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=0 euid=0 comm="install" exe="/usr/bin/install" key="castle-drives"
type=CWD msg=audit(1796290477.960:911): cwd="/home/sam"
type=PATH msg=audit(1796290477.960:911): item=0 name="b.apk" nametype=PARENT
type=PATH msg=audit(1796290477.960:911): item=1 name="b.apk" nametype=CREATE
"#;

    #[test]
    fn what_a_person_does_over_ssh_and_sudo_is_written_down() {
        let said = changes(&parse(BEHIND_CASTLES_BACK), &names, &[]);
        let lines: Vec<(&str, &str)> = said.iter().map(|c| (c.action, c.detail.as_str())).collect();
        assert_eq!(
            lines,
            vec![
                ("person.ran", "sam ran: sudo -S -p '' bash '-c install' (in /home/sam)."),
                ("person.ran", "root, signed in as sam, ran: install -m 644 /tmp/app.apk (2 times)."),
                ("files.changed", "root, signed in as sam, made 1 item in People/owner, with install (/usr/bin/install)."),
                ("person.wrote", "sam made 1 item in /tmp, with scp (/usr/bin/scp): app.apk."),
                ("files.by-castle", "a service running as castle-torrent made 1 item in /srv/castle/drives/data/Open/Torrents, with qbittorrent (/usr/bin/qbittorrent): a.mkv."),
                ("files.changed", "root, signed in as sam, changed the permissions of 1 item it had open, with install (/usr/bin/install)."),
                ("files.changed", "root, signed in as sam, made 1 item in a folder it had open on Castle's drives, with install (/usr/bin/install): b.apk."),
            ],
            "the sudo, both commands, the copy into the drive (an alert), the upload to /tmp, a change through an open file; /dev/null is not a file, Castle's helper is Castle, Castle writing its own log, sshd's lastlog and PAM's password check are left out"
        );
        assert_eq!(crate::global::level("files.changed"), "alert");
        assert_eq!(crate::global::level("person.ran"), "notice");
    }

    /// Money24 at work on the box (its services run under systemd's user manager for the
    /// money24 account, which gives them money24 as their audit id), and the things around it
    /// that are not its own work.
    const MONEY24: &str = r#"type=SYSCALL msg=audit(1796300000.100:950): arch=c000003e syscall=257 success=yes exit=21 auid=1001 uid=1001 euid=1001 tty=(none) ses=1 comm="m24d" exe="/home/money24/money24/.run/m24d" key="castle-person-wrote"
type=CWD msg=audit(1796300000.100:950): cwd="/home/money24/money24"
type=PATH msg=audit(1796300000.100:950): item=1 name=".run/state.json.tmp" nametype=CREATE
type=SYSCALL msg=audit(1796300000.200:951): arch=c000003e syscall=257 success=yes exit=22 auid=1001 uid=1001 euid=1001 tty=(none) ses=1 comm="m24d" exe="/home/money24/money24/.run/m24d" key="castle-person-wrote"
type=PATH msg=audit(1796300000.200:951): item=1 name="/home/money24/money24/.run/prices.json" nametype=CREATE
type=SYSCALL msg=audit(1796300000.300:952): arch=c000003e syscall=59 success=yes exit=0 auid=1001 uid=1001 euid=1001 tty=(none) ses=1 comm="git" exe="/usr/bin/git" key="castle-person-ran"
type=EXECVE msg=audit(1796300000.300:952): argc=2 a0="git" a1="fetch"
type=SYSCALL msg=audit(1796300000.400:953): arch=c000003e syscall=257 success=yes exit=3 auid=1001 uid=1001 euid=1001 tty=(none) ses=1 comm="node" exe="/usr/bin/node" key="castle-drives"
type=PATH msg=audit(1796300000.400:953): item=1 name="/srv/castle/drives/data/People/owner/report.csv" nametype=CREATE
type=SYSCALL msg=audit(1796300000.500:954): arch=c000003e syscall=257 success=yes exit=3 auid=1001 uid=0 euid=0 tty=(none) ses=1 comm="tee" exe="/usr/bin/tee" key="castle-person-wrote"
type=PATH msg=audit(1796300000.500:954): item=1 name="/etc/hosts" nametype=NORMAL
type=SYSCALL msg=audit(1796300000.600:955): arch=c000003e syscall=257 success=yes exit=3 auid=1001 uid=1001 euid=1001 tty=pts0 ses=7 comm="nano" exe="/usr/bin/nano" key="castle-person-wrote"
type=PATH msg=audit(1796300000.600:955): item=1 name="/home/money24/.bashrc" nametype=NORMAL
type=SYSCALL msg=audit(1796300000.700:956): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=1000 euid=1000 tty=(none) ses=3 comm="scp" exe="/usr/bin/scp" key="castle-person-wrote"
type=PATH msg=audit(1796300000.700:956): item=1 name="/tmp/notes.txt" nametype=CREATE
type=SYSCALL msg=audit(1796300000.800:957): arch=c000003e syscall=257 success=yes exit=3 auid=1002 uid=1002 euid=1002 tty=(none) ses=9 comm="backupd" exe="/usr/local/bin/backupd" key="castle-person-wrote"
type=PATH msg=audit(1796300000.800:957): item=1 name="/var/tmp/backupd/state" nametype=CREATE
"#;

    #[test]
    fn a_hosted_apps_own_work_is_told_apart_from_people_and_from_changes_to_castle() {
        let apps = ["money24".to_string()];
        let said = changes(&parse(MONEY24), &names, &apps);
        let lines: Vec<(&str, &str)> = said.iter().map(|c| (c.action, c.detail.as_str())).collect();
        assert_eq!(
            lines,
            vec![
                ("app.wrote", "money24 made 2 items in /home/money24/money24/.run, with m24d (/home/money24/money24/.run/m24d): state.json.tmp, prices.json."),
                ("app.ran", "money24 ran: git fetch."),
                ("files.changed", "money24 made 1 item in People/owner, with node (/usr/bin/node)."),
                ("person.wrote", "root, signed in as money24, wrote to 1 item in /etc, with tee (/usr/bin/tee): hosts."),
                ("person.wrote", "money24 wrote to 1 item in /home/money24, with nano (/usr/bin/nano): .bashrc."),
                ("person.wrote", "sam made 1 item in /tmp, with scp (/usr/bin/scp): notes.txt."),
                ("person.wrote", "backupd made 1 item in /var/tmp/backupd, with backupd (/usr/local/bin/backupd): state."),
            ],
            "Money24 writing its own files and running its programs is the app's; Money24 changing Castle's drives stays an alert;              sudo to root from its account, someone typing at a terminal as money24, a person, and an account that is not a hosted app stay people's"
        );
        assert_eq!(crate::global::level("app.wrote"), "info");
        assert_eq!(crate::global::level("files.changed"), "alert");
        // An entry of an app's says whose it is first, for the alert stream (notices.rs).
        assert!(said.iter().filter(|c| c.action.starts_with("app.")).all(|c| crate::notices::app_of(&c.detail) == "money24"));
        // With no hosted apps known, the same work is a person's, as before.
        let plain = changes(&parse(MONEY24), &names, &[]);
        assert!(plain.iter().all(|c| !c.action.starts_with("app.")), "{plain:?}");
    }

    #[test]
    fn a_flood_of_commands_is_cut_with_a_count() {
        let mut lines = String::new();
        for i in 0..(MAX_COMMANDS + 7) {
            lines.push_str(&format!("type=SYSCALL msg=audit(1796290000.000:{i}): syscall=59 success=yes auid=1000 uid=1000 euid=1000 comm=\"cc\" exe=\"/usr/bin/cc\" key=\"castle-person-ran\"\ntype=EXECVE msg=audit(1796290000.000:{i}): argc=2 a0=\"cc\" a1=\"f{i}.c\"\n"));
        }
        let said = changes(&parse(&lines), &names, &[]);
        assert_eq!(said.len(), MAX_COMMANDS + 1);
        assert!(said.last().unwrap().detail.starts_with("…and 7 more commands"), "{}", said.last().unwrap().detail);
    }

    #[test]
    fn audit_records_become_plain_lines_about_who_changed_what() {
        let events = parse(LOG);
        assert_eq!(events.len(), 5, "the ls has no Castle key");
        assert_eq!(events[1].paths[0].0, "b c.mp3", "a hex name is read back");
        let said = changes(&events, &names, &[]);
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
        let said = changes(&parse(&lines), &names, &[]);
        assert_eq!(said.len(), 2);
        assert!(said[0].detail.starts_with("sam removed 11 items in BIGSHIP/Videos, with rm (/usr/bin/rm): 0.mkv, 1.mkv, 2.mkv, 3.mkv, 4.mkv and 6 more."), "{}", said[0].detail);
        assert!(said[1].detail.starts_with("sam tried, and was refused: removed 1 item"), "{}", said[1].detail);
    }

    #[test]
    fn castle_writes_to_private_spaces_and_lock_are_excluded_from_global_log() {
        let log = r#"type=SYSCALL msg=audit(1796400000.100:1100): arch=c000003e syscall=257 success=yes exit=3 auid=4294967295 uid=956 euid=956 comm="castled" exe="/opt/castle/bin/castled" key="castle-drives"
type=PATH msg=audit(1796400000.100:1100): item=0 name="/srv/castle/drives/data/People/mom/Taxes/" nametype=PARENT
type=PATH msg=audit(1796400000.100:1100): item=1 name="/srv/castle/drives/data/People/mom/Taxes/w2.pdf" nametype=CREATE
type=SYSCALL msg=audit(1796400000.200:1101): arch=c000003e syscall=257 success=yes exit=3 auid=4294967295 uid=956 euid=956 comm="castled" exe="/opt/castle/bin/castled" key="castle-drives"
type=PATH msg=audit(1796400000.200:1101): item=1 name="/srv/castle/drives/data/Castle/user/mom/Taxes/1099.pdf" nametype=CREATE
type=SYSCALL msg=audit(1796400000.300:1102): arch=c000003e syscall=257 success=yes exit=3 auid=4294967295 uid=956 euid=956 comm="castled" exe="/opt/castle/bin/castled" key="castle-drives"
type=PATH msg=audit(1796400000.300:1102): item=1 name="/srv/castle/drives/data/user/third/Medical/rx.pdf" nametype=CREATE
type=SYSCALL msg=audit(1796400000.400:1103): arch=c000003e syscall=257 success=yes exit=3 auid=4294967295 uid=956 euid=956 comm="castled" exe="/opt/castle/bin/castled" key="castle-drives"
type=PATH msg=audit(1796400000.400:1103): item=1 name="/srv/castle/drives/data/.castle/lock/secret-blob" nametype=CREATE
"#;
        let said = changes(&parse(log), &names, &[]);
        assert!(said.is_empty(), "castled private/lock writes must emit zero rows: {said:?}");
        for row in &said {
            for forbidden in ["mom", "third", "Taxes", "w2.pdf", "1099.pdf", "rx.pdf", "secret-blob"] {
                assert!(!row.detail.contains(forbidden), "{forbidden} leaked: {}", row.detail);
            }
        }
    }

    #[test]
    fn what_castle_moves_into_lock_is_not_named() {
        let dir = "/srv/castle/drives/bigship/quiet-test-folder";
        keep_quiet([std::path::PathBuf::from(dir)].into_iter());
        let log = |uid: u32, exe: &str| {
            format!(
                "type=SYSCALL msg=audit(1796400200.100:1300): arch=c000003e syscall=82 success=yes exit=0 auid=4294967295 uid={uid} euid={uid} comm=\"x\" exe=\"{exe}\" key=\"castle-drives\"\n\
                 type=PATH msg=audit(1796400200.100:1300): item=0 name=\"{dir}/\" nametype=PARENT\n\
                 type=PATH msg=audit(1796400200.100:1300): item=1 name=\"{dir}/zebra.jpg\" nametype=DELETE\n\
                 type=PATH msg=audit(1796400200.100:1300): item=2 name=\"{dir}/{}00ff\" nametype=CREATE\n\
                 type=SYSCALL msg=audit(1796400200.200:1301): arch=c000003e syscall=84 success=yes exit=0 auid=4294967295 uid={uid} euid={uid} comm=\"x\" exe=\"{exe}\" key=\"castle-drives\"\n\
                 type=PATH msg=audit(1796400200.200:1301): item=1 name=\"/srv/castle/drives/bigship/{}aa11\" nametype=DELETE\n",
                crate::lock::GOING,
                crate::lock::GOING
            )
        };
        assert!(changes(&parse(&log(956, CASTLED)), &names, &[]).is_empty());
        assert!(!changes(&parse(&log(0, "/usr/bin/rm")), &names, &[]).is_empty(), "anyone else doing it is still said");
    }

    #[test]
    fn non_castle_tampering_in_private_spaces_emits_count_only_without_filenames() {
        let log = r#"type=SYSCALL msg=audit(1796400100.100:1200): arch=c000003e syscall=263 success=yes exit=0 auid=1000 uid=0 euid=0 comm="rm" exe="/usr/bin/rm" key="castle-drives"
type=PATH msg=audit(1796400100.100:1200): item=0 name="/srv/castle/drives/data/People/mom/Taxes/" nametype=PARENT
type=PATH msg=audit(1796400100.100:1200): item=1 name="/srv/castle/drives/data/People/mom/Taxes/w2.pdf" nametype=DELETE
type=SYSCALL msg=audit(1796400100.200:1201): arch=c000003e syscall=263 success=yes exit=0 auid=1000 uid=0 euid=0 comm="rm" exe="/usr/bin/rm" key="castle-drives"
type=PATH msg=audit(1796400100.200:1201): item=1 name="/srv/castle/drives/data/People/mom/Medical/lab.pdf" nametype=DELETE
type=SYSCALL msg=audit(1796400100.300:1202): arch=c000003e syscall=257 success=yes exit=3 auid=1000 uid=0 euid=0 comm="cp" exe="/usr/bin/cp" key="castle-drives"
type=PATH msg=audit(1796400100.300:1202): item=1 name="/srv/castle/drives/data/user/third/Legal/will.pdf" nametype=CREATE
type=SYSCALL msg=audit(1796400100.400:1203): arch=c000003e syscall=263 success=yes exit=0 auid=1000 uid=0 euid=0 comm="rm" exe="/usr/bin/rm" key="castle-drives"
type=PATH msg=audit(1796400100.400:1203): item=1 name="/srv/castle/drives/data/.castle/lock/blob-99" nametype=DELETE
"#;
        let said = changes(&parse(log), &names, &[]);
        let lines: Vec<(&str, &str)> = said.iter().map(|c| (c.action, c.detail.as_str())).collect();
        assert_eq!(
            lines,
            vec![
                ("files.changed", "root, signed in as sam, removed 2 items in People/mom, with rm (/usr/bin/rm)."),
                ("files.changed", "root, signed in as sam, made 1 item in user/third, with cp (/usr/bin/cp)."),
                ("files.changed", "root, signed in as sam, removed 1 item in .castle/lock, with rm (/usr/bin/rm)."),
            ]
        );
        for (_, detail) in &lines {
            for forbidden in ["Taxes", "w2.pdf", "Medical", "lab.pdf", "Legal", "will.pdf", "blob-99"] {
                assert!(!detail.contains(forbidden), "{forbidden} leaked in tampering alert: {detail}");
            }
        }
    }

    #[test]
    fn a_half_written_last_event_waits_for_the_next_look() {
        let text = "type=SYSCALL msg=audit(1000.000:1): key=\"castle-bigship\"\ntype=SYSCALL msg=audit(5000.000:2): key=\"castle-bigship\"\n";
        let first_line = text.find('\n').unwrap() + 1;
        assert_eq!(hold_back(text, 5_000_500), first_line, "the event from half a second ago waits");
        assert_eq!(hold_back(text, 5_010_000), text.len(), "ten seconds on, it is taken");
    }
}

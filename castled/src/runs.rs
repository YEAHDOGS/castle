//! What a sign-in did: every program run in its login session, from the kernel's audit records.
//!
//! A sign-in in the global log (an SSH or console sign-in, a desktop or lock screen, sudo) is
//! matched to the audit session it opened: PAM writes a USER_START record with the account, the
//! address and the kernel's session id (`ses=`) when a session opens, and USER_END when it
//! closes. Every program a signed-in person runs carries that id (castle-person-ran, see
//! castle-audit.rules), and so does every process ending (castle-person-exit: exit_group, whose
//! first argument is the exit status). So each command is listed with when it ran, as whom, in
//! which folder, whether it could start at all (and why not), how it ended and how long it took.
//!
//! sudo opens no session of its own: its list is the sudo itself and what it started, followed
//! down from its process. A lock screen or polkit password unlocks a session already open: its
//! list is that session from the moment of the sign-in.
//!
//! Before the exit rule was loaded only starts were recorded; such commands say so.

use std::collections::{BTreeMap, HashMap, HashSet};

use serde::Serialize;

use crate::audit::{self, Event};

/// How far a sign-in's journal line and its audit record may be apart.
const MATCH_MS: u64 = 30_000;
/// The most commands one answer lists.
const MAX_RUNS: usize = 5_000;
/// Audit files: the live one and auditd's rotations (num_logs = 20).
#[cfg(unix)]
const ROTATIONS: usize = 20;

#[derive(Serialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub at: u64,
    pub pid: u32,
    pub ppid: u32,
    /// The account it ran as (root under sudo, say).
    pub as_whom: String,
    pub command: String,
    pub cwd: String,
    /// Whether the program could start at all.
    pub started: bool,
    /// Why it could not (no such file, permission denied, ...).
    pub refused: String,
    /// How it ended: its exit code, when the box recorded it.
    pub exit_code: Option<i32>,
    /// When it ended (ms; 0 unknown).
    pub ended: u64,
    /// What the exit code usually means, or how it ended without one.
    pub outcome: String,
}

#[derive(Serialize, Debug, Clone, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct SessionRuns {
    pub found: bool,
    /// Why nothing could be listed, or a note about what is listed.
    pub note: String,
    pub user: String,
    pub from: String,
    pub ses: u32,
    pub began: u64,
    /// When the session closed (ms; 0 while it is open or unknown).
    pub ended: u64,
    /// Whether how programs ended is recorded for this session.
    pub exits_recorded: bool,
    pub total: usize,
    pub runs: Vec<Run>,
    pub succeeded: usize,
    pub failed: usize,
}

/// What a sign-in in the global log asks to be listed.
#[derive(Debug, Clone, PartialEq)]
pub struct Ask {
    /// ssh, console, desktop, unlock, polkit, vnc, other, sudo, su (signin.<kind>).
    pub kind: String,
    pub user: String,
    pub from: String,
    pub at: u64,
}

impl Ask {
    /// From a global log entry: `signin.ssh` and "sam signed in over SSH from 10.0.0.2 (publickey)."
    pub fn from_entry(action: &str, detail: &str, at: u64) -> Option<Ask> {
        let kind = action.strip_prefix("signin.")?;
        if kind.ends_with(".refused") {
            return None; // nobody got in: nothing was run
        }
        let user = detail.split_whitespace().next()?.to_string();
        let from = detail.split(" from ").nth(1).and_then(|r| r.split_whitespace().next()).unwrap_or("").to_string();
        Some(Ask { kind: kind.to_string(), user, from, at })
    }
}

#[derive(Debug, Clone, Default)]
struct Opened {
    at: u64,
    ses: u32,
    acct: String,
    addr: String,
    exe: String,
}

/// The records a session lookup needs: sessions opening and closing, programs run, programs ending.
#[derive(Debug, Default)]
pub struct Records {
    opened: Vec<Opened>,
    closed: HashMap<u32, u64>,
    ran: Vec<Event>,
    exits: Vec<Event>,
}

pub fn read_records(text: &str) -> Records {
    let mut records = Records::default();
    for line in text.lines() {
        let Some(kind) = line.strip_prefix("type=").and_then(|t| t.split(' ').next()) else { continue };
        if kind != "USER_START" && kind != "USER_END" {
            continue;
        }
        let Some((at, _)) = audit::stamp(line) else { continue };
        let f = audit::fields(line);
        if !line.contains("res=success") {
            continue;
        }
        let ses: u32 = f.get("ses").and_then(|s| s.parse().ok()).unwrap_or(u32::MAX);
        if ses == u32::MAX {
            continue;
        }
        if kind == "USER_START" {
            let addr = f.get("addr").filter(|a| **a != "?").unwrap_or(&"").to_string();
            records.opened.push(Opened { at, ses, acct: f.get("acct").unwrap_or(&"").to_string(), addr, exe: f.get("exe").unwrap_or(&"").to_string() });
        } else {
            records.closed.entry(ses).or_insert(at);
        }
    }
    for e in audit::parse(text) {
        match e.key.as_str() {
            "castle-person-ran" if !audit::PASSWORD_CHECKS.contains(&e.exe.as_str()) && !sign_in_hook(&e) => records.ran.push(e),
            "castle-person-exit" => records.exits.push(e),
            _ => {}
        }
    }
    records
}

/// castle-signin-hook and its helpers (the box's PAM hook, run on every accepted password): part
/// of signing in, like the password check, not something the person ran.
fn sign_in_hook(e: &Event) -> bool {
    let line = e.argv.join(" ");
    line.contains("castle-signin") || line == "/usr/bin/tr -c A-Za-z0-9._:/@- _" || line == "/usr/bin/cut -c1-64"
}

/// The audit text that may hold a session from `since` (ms) on: the files written since then, oldest first.
#[cfg(unix)]
pub fn audit_text(since: u64) -> String {
    let mut files = vec![audit::AUDIT_LOG.to_string()];
    files.extend((1..=ROTATIONS).map(|n| format!("{}.{n}", audit::AUDIT_LOG)));
    let mut text = String::new();
    for file in files.iter().rev() {
        let Ok(meta) = std::fs::metadata(file) else { continue };
        let written = meta.modified().ok().and_then(|t| t.duration_since(std::time::UNIX_EPOCH).ok()).map(|d| d.as_millis() as u64).unwrap_or(u64::MAX);
        if written + 60_000 < since {
            continue; // everything in it is older than the sign-in
        }
        if let Ok(bytes) = std::fs::read(file) {
            text.push_str(&String::from_utf8_lossy(&bytes));
        }
    }
    text
}

#[cfg(not(unix))]
pub fn audit_text(_since: u64) -> String {
    String::new()
}

/// What an exit code usually means.
pub fn meaning(code: i32) -> String {
    match code {
        0 => "Succeeded".into(),
        1 => "Failed (exit 1)".into(),
        2 => "Failed: used wrongly (exit 2)".into(),
        126 => "Could not run: not allowed or not a program (exit 126)".into(),
        127 => "Command not found (exit 127)".into(),
        130 => "Stopped with Ctrl+C (exit 130)".into(),
        c if c > 128 && c < 160 => format!("Ended by signal {} (exit {c})", c - 128),
        c => format!("Failed (exit {c})"),
    }
}

/// Why a program could not start, from the errno execve returned.
fn refused(errno: i64) -> String {
    match -errno {
        2 => "No such file or program".into(),
        13 => "Permission denied".into(),
        8 => "Not a program this box can run".into(),
        7 => "Command line too long".into(),
        12 => "Out of memory".into(),
        20 => "A folder in its path is not a folder".into(),
        n => format!("Refused (error {n})"),
    }
}

/// The session's commands, in order, with how each ended.
/// How programs ended is known from the first exit the records hold (when the rule was loaded,
/// or as far back as the audit files go).
fn runs_of(records: &Records, chosen: &[&Event], name: &dyn Fn(u32) -> String, session_end: u64) -> Vec<Run> {
    let exits_since = records.exits.iter().map(|x| x.at).min();
    // Exits by pid, in time order: a program ends with the first exit of its pid after it starts,
    // unless the same process ran another program first (exec replaces it).
    let mut exits: HashMap<u32, Vec<&Event>> = HashMap::new();
    for e in &records.exits {
        exits.entry(e.pid).or_default().push(e);
    }
    let mut next_exec: HashMap<u64, u64> = HashMap::new(); // serial -> when the same pid ran something else
    let mut last_by_pid: HashMap<u32, (u64, u64)> = HashMap::new();
    for e in &records.ran {
        if let Some((serial, _)) = last_by_pid.insert(e.pid, (e.serial, e.at)) {
            next_exec.insert(serial, e.at);
        }
    }
    chosen
        .iter()
        .map(|e| {
            let mut run = Run {
                at: e.at,
                pid: e.pid,
                ppid: e.ppid,
                as_whom: name(e.euid),
                command: audit::command_line(e),
                cwd: e.cwd.clone(),
                started: e.success,
                ..Run::default()
            };
            if !e.success {
                run.refused = refused(e.exit);
                run.outcome = run.refused.clone();
                return run;
            }
            let replaced_at = next_exec.get(&e.serial).copied();
            let end = exits.get(&e.pid).and_then(|list| list.iter().find(|x| x.at >= e.at && replaced_at.is_none_or(|r| x.at <= r)));
            match (end, replaced_at) {
                (Some(x), _) => {
                    let code = (i64::from_str_radix(&x.a0, 16).unwrap_or(0) & 0xff) as i32;
                    run.exit_code = Some(code);
                    run.ended = x.at;
                    run.outcome = meaning(code);
                }
                (None, Some(r)) => {
                    run.ended = r;
                    run.outcome = "Became the next program it started (exec)".into();
                }
                (None, None) if exits_since.is_none_or(|t| e.at < t) => run.outcome = "Started; how it ended was not recorded then".into(),
                (None, None) if session_end > 0 => run.outcome = "Ended without an exit code: stopped by a signal, or with the session".into(),
                (None, None) => run.outcome = "Still running, or stopped by a signal".into(),
            }
            run
        })
        .collect()
}

/// Lists what a sign-in ran, from the audit records. `uid` turns an account name into its uid.
pub fn session_runs(ask: &Ask, records: &Records, uid_of: &dyn Fn(&str) -> Option<u32>, name: &dyn Fn(u32) -> String) -> SessionRuns {
    let mut out = SessionRuns { user: ask.user.clone(), from: ask.from.clone(), ..SessionRuns::default() };
    let Some(uid) = uid_of(&ask.user) else {
        out.note = format!("There is no account called {} on the box.", ask.user);
        return out;
    };
    let near = |at: u64| at.abs_diff(ask.at) <= MATCH_MS;
    let mut chosen: Vec<&Event>;
    match ask.kind.as_str() {
        "sudo" | "su" => {
            let program = if ask.kind == "sudo" { "/usr/bin/sudo" } else { "/usr/bin/su" };
            // sudo starts before the password is typed: the latest one by this person up to the sign-in.
            let Some(root) = records.ran.iter().filter(|e| e.exe == program && e.auid == uid && e.at <= ask.at + 2_000 && e.at + 10 * 60_000 >= ask.at).last() else {
                out.note = format!("The box's audit records do not reach this {}.", ask.kind);
                return out;
            };
            out.ses = root.ses;
            out.began = root.at;
            let mut family: HashSet<u32> = HashSet::from([root.pid]);
            chosen = vec![root];
            for e in records.ran.iter().filter(|e| e.serial > root.serial && e.ses == root.ses) {
                if family.contains(&e.ppid) || family.contains(&e.pid) {
                    family.insert(e.pid);
                    chosen.push(e);
                }
            }
            out.ended = records.exits.iter().find(|x| x.pid == root.pid && x.at >= root.at).map_or(0, |x| x.at);
            out.note = format!("What this {} ran, and what that started.", ask.kind);
        }
        kind => {
            // A new session (SSH, the console, a desktop): the USER_START closest to the sign-in.
            let opened = records
                .opened
                .iter()
                .filter(|o| o.acct == ask.user && near(o.at) && (ask.from.is_empty() || o.addr == ask.from || o.addr.is_empty()))
                .filter(|o| kind != "ssh" || o.exe.contains("sshd"))
                .min_by_key(|o| o.at.abs_diff(ask.at));
            let (ses, began, from_now) = match opened {
                Some(o) if matches!(kind, "ssh" | "console" | "desktop" | "session" | "vnc") => (o.ses, o.at, false),
                // A lock screen or polkit unlocks a session already open: the person's newest one
                // still open then, listed from the sign-in on.
                _ => match records.opened.iter().filter(|o| o.acct == ask.user && o.at <= ask.at && records.closed.get(&o.ses).is_none_or(|end| *end >= ask.at)).last() {
                    Some(o) => (o.ses, ask.at, true),
                    None => {
                        out.note = "The box's audit records do not reach this sign-in, or it opened no session.".into();
                        return out;
                    }
                },
            };
            out.ses = ses;
            out.began = began;
            out.ended = records.closed.get(&ses).copied().unwrap_or(0);
            chosen = records.ran.iter().filter(|e| e.ses == ses && e.at + 1_000 >= began && (out.ended == 0 || e.at <= out.ended + 1_000)).collect();
            if from_now {
                out.note = "The session this unlocked, from the moment of the sign-in.".into();
            }
        }
    }
    out.found = true;
    out.exits_recorded = records.exits.iter().map(|x| x.at).min().is_some_and(|t| t <= out.began);
    out.total = chosen.len();
    chosen.truncate(MAX_RUNS);
    out.runs = runs_of(records, &chosen, name, out.ended);
    out.succeeded = out.runs.iter().filter(|r| r.exit_code == Some(0)).count();
    out.failed = out.runs.iter().filter(|r| !r.started || r.exit_code.is_some_and(|c| c != 0)).count();
    out
}

/// Account uids by name, from /etc/passwd.
pub fn uids() -> impl Fn(&str) -> Option<u32> {
    let table: BTreeMap<String, u32> = std::fs::read_to_string("/etc/passwd")
        .unwrap_or_default()
        .lines()
        .filter_map(|l| {
            let mut parts = l.split(':');
            let name = parts.next()?.to_string();
            let uid = parts.nth(1)?.parse().ok()?;
            Some((name, uid))
        })
        .collect();
    move |name| table.get(name).copied()
}

#[cfg(test)]
mod tests {
    use super::*;

    // An SSH session (ses=12) by sam (uid 1000): bash, ls, a missing command, sudo with a child, then a close.
    const LOG: &str = r#"type=SYSCALL msg=audit(1765349990.000:0): arch=c000003e syscall=231 success=yes exit=0 a0=0 ppid=1 pid=50 auid=1001 uid=1001 euid=1001 ses=3 comm="true" exe="/usr/bin/true" key="castle-person-exit"
type=USER_START msg=audit(1765350000.000:1): pid=900 uid=0 auid=1000 ses=12 msg='op=PAM:session_open grantors=pam_unix acct="sam" exe="/usr/lib/ssh/sshd-session" hostname=10.0.0.2 addr=10.0.0.2 terminal=ssh res=success'
type=SYSCALL msg=audit(1765350001.000:2): arch=c000003e syscall=59 success=yes exit=0 a0=55 ppid=900 pid=901 auid=1000 uid=1000 euid=1000 ses=12 comm="bash" exe="/usr/bin/bash" key="castle-person-ran"
type=EXECVE msg=audit(1765350001.000:2): argc=1 a0="-bash"
type=CWD msg=audit(1765350001.000:2): cwd="/home/sam"
type=SYSCALL msg=audit(1765350002.000:3): arch=c000003e syscall=59 success=yes exit=0 a0=55 ppid=901 pid=902 auid=1000 uid=1000 euid=1000 ses=12 comm="ls" exe="/usr/bin/ls" key="castle-person-ran"
type=EXECVE msg=audit(1765350002.000:3): argc=2 a0="ls" a1="-la"
type=CWD msg=audit(1765350002.000:3): cwd="/home/sam"
type=SYSCALL msg=audit(1765350002.050:4): arch=c000003e syscall=231 success=yes exit=0 a0=0 ppid=901 pid=902 auid=1000 uid=1000 euid=1000 ses=12 comm="ls" exe="/usr/bin/ls" key="castle-person-exit"
type=SYSCALL msg=audit(1765350003.000:5): arch=c000003e syscall=59 success=no exit=-2 a0=55 ppid=901 pid=903 auid=1000 uid=1000 euid=1000 ses=12 comm="bash" exe="/usr/bin/bash" key="castle-person-ran"
type=EXECVE msg=audit(1765350003.000:5): argc=1 a0="nosuch"
type=SYSCALL msg=audit(1765350004.000:6): arch=c000003e syscall=59 success=yes exit=0 a0=55 ppid=901 pid=904 auid=1000 uid=1000 euid=0 ses=12 comm="sudo" exe="/usr/bin/sudo" key="castle-person-ran"
type=EXECVE msg=audit(1765350004.000:6): argc=3 a0="sudo" a1="pacman" a2="-Syu"
type=SYSCALL msg=audit(1765350009.000:7): arch=c000003e syscall=59 success=yes exit=0 a0=55 ppid=904 pid=905 auid=1000 uid=0 euid=0 ses=12 comm="pacman" exe="/usr/bin/pacman" key="castle-person-ran"
type=EXECVE msg=audit(1765350009.000:7): argc=2 a0="pacman" a1="-Syu"
type=SYSCALL msg=audit(1765350019.000:8): arch=c000003e syscall=231 success=yes exit=0 a0=1 ppid=904 pid=905 auid=1000 uid=0 euid=0 ses=12 comm="pacman" exe="/usr/bin/pacman" key="castle-person-exit"
type=SYSCALL msg=audit(1765350019.100:9): arch=c000003e syscall=231 success=yes exit=0 a0=1 ppid=901 pid=904 auid=1000 uid=0 euid=0 ses=12 comm="sudo" exe="/usr/bin/sudo" key="castle-person-exit"
type=USER_END msg=audit(1765350030.000:10): pid=900 uid=0 auid=1000 ses=12 msg='op=PAM:session_close grantors=pam_unix acct="sam" exe="/usr/lib/ssh/sshd-session" hostname=10.0.0.2 addr=10.0.0.2 terminal=ssh res=success'
"#;

    fn names(uid: u32) -> String {
        if uid == 0 { "root".into() } else { "sam".into() }
    }
    fn uid_of(name: &str) -> Option<u32> {
        (name == "sam").then_some(1000)
    }

    #[test]
    fn an_ssh_sign_in_lists_its_session_with_how_each_command_ended() {
        let records = read_records(LOG);
        let ask = Ask::from_entry("signin.ssh", "sam signed in over SSH from 10.0.0.2 (publickey).", 1_765_350_000_400).unwrap();
        assert_eq!((ask.user.as_str(), ask.from.as_str()), ("sam", "10.0.0.2"));
        let s = session_runs(&ask, &records, &uid_of, &names);
        assert!(s.found, "{s:?}");
        assert_eq!((s.ses, s.began, s.ended, s.total), (12, 1_765_350_000_000, 1_765_350_030_000, 5));
        assert_eq!(s.runs[1].command, "ls -la");
        assert_eq!((s.runs[1].exit_code, s.runs[1].outcome.as_str(), s.runs[1].ended), (Some(0), "Succeeded", 1_765_350_002_050));
        assert_eq!((s.runs[2].started, s.runs[2].refused.as_str()), (false, "No such file or program"));
        assert_eq!((s.runs[4].command.as_str(), s.runs[4].as_whom.as_str(), s.runs[4].exit_code), ("pacman -Syu", "root", Some(1)));
        assert_eq!(s.runs[0].outcome, "Ended without an exit code: stopped by a signal, or with the session");
        assert_eq!((s.succeeded, s.failed), (1, 3));
    }

    #[test]
    fn sudo_lists_only_what_it_ran() {
        let records = read_records(LOG);
        let ask = Ask::from_entry("signin.sudo", "sam ran, as root with sudo: /usr/bin/pacman -Syu (in /home/sam)", 1_765_350_008_000).unwrap();
        let s = session_runs(&ask, &records, &uid_of, &names);
        let commands: Vec<&str> = s.runs.iter().map(|r| r.command.as_str()).collect();
        assert_eq!(commands, ["sudo pacman -Syu", "pacman -Syu"]);
        assert_eq!(s.ended, 1_765_350_019_100);
        assert!(Ask::from_entry("signin.ssh.refused", "sam was refused", 1).is_none(), "nobody got in, nothing ran");
    }

    #[test]
    fn exit_codes_read_like_a_person_says_them() {
        assert_eq!(meaning(127), "Command not found (exit 127)");
        assert_eq!(meaning(137), "Ended by signal 9 (exit 137)");
        let mut no_exits = read_records(LOG);
        no_exits.exits.clear();
        // The hook that writes the sign-in down is not listed as something the person ran.
        let hook = read_records("type=SYSCALL msg=audit(1765350001.000:2): arch=c000003e syscall=59 success=yes exit=0 a0=55 ppid=900 pid=901 auid=1000 uid=0 euid=0 ses=12 comm=\"sh\" exe=\"/usr/bin/bash\" key=\"castle-person-ran\"
type=EXECVE msg=audit(1765350001.000:2): argc=2 a0=\"/bin/sh\" a1=\"/opt/castle/bin/castle-signin-hook\"
");
        assert!(hook.ran.is_empty());
        let ask = Ask::from_entry("signin.ssh", "sam signed in over SSH from 10.0.0.2 (publickey).", 1_765_350_000_400).unwrap();
        let s = session_runs(&ask, &no_exits, &uid_of, &names);
        assert!(!s.exits_recorded);
        assert_eq!(s.runs[1].outcome, "Started; how it ended was not recorded then");
    }
}

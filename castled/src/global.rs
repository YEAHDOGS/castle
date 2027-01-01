//! Castle's global log: what happened to the box itself, in one place, including the times
//! nothing was running to see it.
//!
//! What goes in:
//!
//! - the box starting, shutting down cleanly, and going down without shutting down (a power
//!   cut, a held power button, a freeze). The box cannot write anything while its power is
//!   gone, so this is worked out afterwards from the system journal: every boot the journal
//!   knows, when its first and last records are, and whether it ended with the journal's own
//!   "Journal stopped" line, which only a clean shutdown writes;
//! - Castle starting and stopping, written live. When the system is shutting down, Castle
//!   says so (and whether it is a restart) before it stops, and tells every app that is
//!   watching (`/alerts`);
//! - the wired network going and coming back, from castle-link-watch;
//! - the 06:20 update window's results, from castle-update;
//! - sign-ins to the box itself: SSH, sudo (with the command it ran), su and the console (the
//!   same lines Security > Access log shows);
//! - every change to Castle's drives and its own setup, by anyone, root included, and
//!   everything a signed-in person does on the box (each program they run, word for word,
//!   and each file they write), from the kernel's audit records (audit.rs). What is done
//!   over SSH or with sudo is written here just like what is done through Castle. What
//!   anything but Castle changes on its drives is an alert. What a hosted app (Money24) does in
//!   its own account is written as the app's (`app.*`), not a person's; each person chooses
//!   whether they are told of it as it happens (notices.rs). It is in the log either way.
//!
//! How it is kept. One append-only file in the box's private security folder where every
//! entry carries the hash of the one before it (security.rs), so an entry changed or removed
//! in the middle shows. Entries are in the order Castle learned of them; each has the time
//! it happened, which the view sorts by. Where the journal was read up to, and which boots are
//! already in the log, are in a small state file beside it, so nothing is written twice.
//!
//! The first look reads back up to BACKFILL_DAYS of the journal. After that the box looks
//! once a minute and writes only when something new is there.
//!
//! What it cannot see: anything the journal no longer holds (it is capped in size), the last
//! seconds before a power cut (they were never written to disk), and a box whose castle
//! account cannot read the journal (it needs the systemd-journal group). Times are the box's
//! clock.

use std::{
    collections::{BTreeMap, BTreeSet},
    io::Write,
    path::PathBuf,
    sync::Mutex,
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{
    access,
    security::{Entry, Security, Verdict},
};

mod pages;
pub use pages::GlobalQuery;

const LOG_FILE: &str = "global.log";
const STATE_FILE: &str = "global-state.json";
/// How far back the first look reads the journal.
const BACKFILL_DAYS: u64 = 90;
const DAY_MS: u64 = 24 * 60 * 60 * 1000;
/// The most journal lines read in one look.
const JOURNAL_LINES: &str = "20000";
/// How many lines at the end of a past boot are searched for the clean-shutdown line.
const END_LINES: &str = "40";
/// How often the box looks at the journal for something new.
pub const LOOK_EVERY: Duration = Duration::from_secs(60);
/// How long Castle waits, after telling watching apps it is stopping, before it goes.
pub const ALERT_GRACE: Duration = Duration::from_millis(1500);
/// How often a watching app hears from the box when nothing happens.
pub const STREAM_PING: Duration = Duration::from_secs(10);
const ALERTS_QUEUED: usize = 64;
const RECENT_IN_HELLO: usize = 12;
const MAX_ENTRIES: usize = 5000;
/// The box's own helpers whose journal lines belong here.
const IO_GUARD: &str = "castle-io-guard";
const LINK_WATCH: &str = "castle-link-watch";
const UPDATE: &str = "castle-update";
/// The boot seal (what changed on the disks while the box was off) and the lockdown, both
/// root helpers on the box (os/tools/castle/box/castle-seal, castle-lockdown).
const SEAL: &str = "castle-seal";
const LOCKDOWN: &str = "castle-lockdown";
/// The kernel: the firewall's refused packets (someone on the network knocking on the box).
const KERNEL: &str = "kernel";
/// One knock entry per address this often at most; the knocks between are counted.
const KNOCK_EVERY_MS: u64 = 10 * 60_000;
/// Where castle-seal leaves the fingerprint of the seal it made at shutdown and of the one it
/// checked at start, so Castle can hand them to the phone, which keeps them off the box.
const SEAL_RUN: &str = "/run/castle-seal";
/// The line systemd-journald writes as the last thing of a clean shutdown.
const CLEAN_END: &str = "Journal stopped";

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What an entry is about, for the view's filters: box, castle, network, update, signin,
/// files, person (what people did on the box) or app (what a hosted app did in its own account).
pub fn group(action: &str) -> &str {
    action.split('.').next().unwrap_or("")
}

/// How much an entry matters. `alert`: the box or its network went away. `notice`: it came
/// back, or Castle started or stopped. `warn`: something failed or was refused.
pub fn level(action: &str) -> &'static str {
    match action {
        "box.disk-guard" | "box.power-lost" | "box.shutdown" | "castle.stopping" | "network.lost" => "alert",
        // Hands on the box (touch.rs, the boot seal, the lockdown): every one is an alert but
        // the lockdown's own on and off, and a seal that found nothing.
        "touch.lockdown-on" | "touch.lockdown-off" => "notice",
        "touch.seal-ok" => "info",
        "touch.seal-note" => "warn",
        a if a.starts_with("touch.") => "alert",
        "files.changed" | "box.config-changed" | "box.audit-changed" => "alert",
        "box.castle-changed" | "box.drive-mount" | "files.marked-system" | "files.unmarked-system" => "notice",
        "box.started" | "castle.started" | "network.back" | "person.ran" => "notice",
        "download.finished" | "door.join-request" => "notice",
        "storage.root-set" | "storage.root-moved" => "notice",
        "update.failed" | "update.rolled-back" | "network.reconnect" | "network.bounce" | "network.tailscale" | "download.failed" => "warn",
        a if a.ends_with(".refused") => "warn",
        _ => "info",
    }
}

/// "17 minutes", "2 hours 5 minutes", "3 days 4 hours".
pub fn span(ms: u64) -> String {
    let minutes = ms / 60_000;
    let plural = |n: u64, word: &str| format!("{n} {word}{}", if n == 1 { "" } else { "s" });
    if minutes < 1 {
        return plural((ms / 1000).max(1), "second");
    }
    let (days, hours, mins) = (minutes / 1440, minutes / 60 % 24, minutes % 60);
    match (days, hours, mins) {
        (0, 0, m) => plural(m, "minute"),
        (0, h, 0) => plural(h, "hour"),
        (0, h, m) => format!("{} {}", plural(h, "hour"), plural(m, "minute")),
        (d, 0, _) => plural(d, "day"),
        (d, h, _) => format!("{} {}", plural(d, "day"), plural(h, "hour")),
    }
}

#[derive(Serialize, Clone, Debug, PartialEq)]
pub struct Event {
    pub seq: u64,
    /// When it happened, ms since 1970 by the box's clock.
    pub at: u64,
    pub action: String,
    pub group: String,
    pub level: &'static str,
    pub detail: String,
}

impl From<Entry> for Event {
    fn from(e: Entry) -> Self {
        Event { seq: e.seq, at: e.at, group: group(&e.action).to_string(), level: level(&e.action), action: e.action, detail: e.detail }
    }
}

/// One boot, as `journalctl --list-boots -o json` gives it.
#[derive(Deserialize, Debug, Clone, PartialEq)]
pub struct Boot {
    pub boot_id: String,
    /// Microseconds since 1970.
    pub first_entry: u64,
    pub last_entry: u64,
}

#[derive(Serialize, Deserialize, Default, Clone, Copy, Debug)]
struct Seen {
    started: bool,
    ended: bool,
}

#[derive(Serialize, Deserialize, Default)]
struct State {
    /// Where the journal was read up to.
    cursor: Option<String>,
    /// Where the kernel's audit log was read up to.
    #[serde(default)]
    audit: crate::audit::Place,
    /// The boots already in the log, by the journal's boot id.
    boots: BTreeMap<String, Seen>,
}

/// What the box says to an app that starts watching.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Hello {
    pub boot: String,
    pub booted_at: u64,
    pub castle_started_at: u64,
    pub recent: Vec<Event>,
}

pub struct Global {
    record: Security,
    state_file: PathBuf,
    state: Mutex<State>,
    /// When each address that knocked was last told, so a scan is one entry, not thousands.
    knocks: Mutex<BTreeMap<String, u64>>,
    alerts: tokio::sync::broadcast::Sender<Event>,
    stopping: tokio::sync::watch::Sender<bool>,
    /// This boot's id in the journal's form (no dashes); empty where there is no journal.
    boot: String,
    booted_at: u64,
    started_at: u64,
}

impl Global {
    /// `dir` is the box's private security folder.
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        let record = Security::open_file(dir.clone(), LOG_FILE)?;
        let state_file = dir.join(STATE_FILE);
        let state = std::fs::read_to_string(&state_file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let (alerts, _) = tokio::sync::broadcast::channel(ALERTS_QUEUED);
        let (stopping, _) = tokio::sync::watch::channel(false);
        let boot = std::fs::read_to_string("/proc/sys/kernel/random/boot_id").map(|id| id.trim().replace('-', "")).unwrap_or_default();
        let uptime_ms = std::fs::read_to_string("/proc/uptime")
            .ok()
            .and_then(|t| t.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()))
            .map(|s| (s * 1000.0) as u64);
        let started_at = now_ms();
        let booted_at = uptime_ms.map(|up| started_at.saturating_sub(up)).unwrap_or(0);
        Ok(Self { record, state_file, state: Mutex::new(state), knocks: Mutex::new(BTreeMap::new()), alerts, stopping, boot, booted_at, started_at })
    }

    /// Writes one entry and tells every watching app.
    fn record_at(&self, at: u64, action: &str, detail: &str) {
        if let Some(entry) = self.record.record_at(at, action, detail) {
            let _ = self.alerts.send(entry.into());
        }
    }

    fn save(&self, state: &State) {
        let Ok(text) = serde_json::to_string(state) else { return };
        let tmp = self.state_file.with_extension("json.tmp");
        let written = std::fs::File::create(&tmp).and_then(|mut f| {
            f.write_all(text.as_bytes())?;
            f.sync_all()
        });
        if written.and_then(|()| std::fs::rename(&tmp, &self.state_file)).is_err() {
            eprintln!("[castled] could not keep the global log's place");
        }
    }

    /// Something Castle did that belongs in the box's story, written now (a download, say).
    pub fn note(&self, action: &str, detail: &str) {
        self.record_at(now_ms(), action, detail);
    }

    /// Castle has started. Called once, after the first look, so it follows the box's start.
    pub fn castle_started(&self, version: &str) {
        let since_boot = self.started_at.saturating_sub(self.booted_at);
        let detail = if self.booted_at > 0 && since_boot < 10 * 60_000 {
            format!("Castle {version} started, {} after the box did.", span(since_boot))
        } else {
            format!("Castle {version} started.")
        };
        self.record_at(self.started_at, "castle.started", &detail);
    }

    /// Castle is stopping. Says whether the whole box is going (and how), tells watching
    /// apps, and ends their streams. Blocking: it asks systemd.
    pub fn stopping(&self) {
        match system_stopping() {
            Some(how) => {
                let seal = std::fs::read_to_string(format!("{SEAL_RUN}/sealed")).map(|s| s.trim().to_string()).unwrap_or_default();
                let seal = if seal.is_empty() { String::new() } else { format!(" Sealed {seal}.") };
                self.record_at(now_ms(), "box.shutdown", &format!("The box is shutting down cleanly ({how}). Castle stops now.{seal}"));
                if let Ok(mut state) = self.state.lock() {
                    if !self.boot.is_empty() {
                        state.boots.entry(self.boot.clone()).or_default().ended = true;
                        self.save(&state);
                    }
                }
            }
            None => self.record_at(now_ms(), "castle.stopping", "Castle is stopping. The box itself stays on."),
        }
        let _ = self.stopping.send(true);
    }

    /// Reads what is new in the journal into the log. Blocking.
    pub fn look(&self) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let Ok(mut state) = self.state.lock() else { return };
        let before = (state.cursor.clone(), state.boots.len(), state.boots.values().filter(|s| s.ended).count());
        let cutoff = now_ms().saturating_sub(BACKFILL_DAYS * DAY_MS);
        if let Some(boots) = journal_boots() {
            self.look_at_boots(&mut state, &boots, cutoff);
        }
        self.look_at_journal(&mut state, cutoff);
        let after = (state.cursor.clone(), state.boots.len(), state.boots.values().filter(|s| s.ended).count());
        if before != after {
            self.save(&state);
        }
    }

    /// Reads what is new in the kernel's audit log into the log (audit.rs). `apps` are the
    /// hosted apps' accounts (notices.rs). Blocking.
    pub fn look_at_audit(&self, apps: &[String]) {
        if !cfg!(target_os = "linux") {
            return;
        }
        let Ok(mut state) = self.state.lock() else { return };
        let before = state.audit.clone();
        let text = crate::audit::read_new(&mut state.audit, now_ms());
        if !text.is_empty() {
            let names = crate::audit::account_names();
            for change in crate::audit::changes(&crate::audit::parse(&text), &names, apps) {
                self.record_at(change.at, change.action, &change.detail);
            }
        }
        if state.audit != before {
            self.save(&state);
        }
    }

    fn look_at_boots(&self, state: &mut State, boots: &[Boot], cutoff: u64) {
        let mut previous_last: Option<u64> = None;
        for b in boots {
            let (first, last) = (b.first_entry / 1000, b.last_entry / 1000);
            if first < cutoff {
                previous_last = Some(last);
                continue;
            }
            let seen = state.boots.get(&b.boot_id).copied().unwrap_or_default();
            if !seen.started {
                self.record_at(first, "box.started", &started_detail(first, previous_last));
                state.boots.entry(b.boot_id.clone()).or_default().started = true;
            }
            if b.boot_id != self.boot && !seen.ended {
                // None: the journal could not say; the next look tries again.
                let told = match ended_cleanly(&b.boot_id) {
                    Some(true) => Some(self.record_at(last, "box.shutdown", "The box shut down cleanly.")),
                    Some(false) => Some(self.record_at(last, "box.power-lost", POWER_LOST)),
                    None => None,
                };
                if told.is_some() {
                    state.boots.entry(b.boot_id.clone()).or_default().ended = true;
                }
            }
            previous_last = Some(last);
        }
    }

    fn look_at_journal(&self, state: &mut State, cutoff: u64) {
        let mut cmd = access::quiet("journalctl");
        // At most JOURNAL_LINES at a time (the newest of them), so a first look at a long
        // journal finishes inside the read's time limit instead of failing every minute.
        cmd.args(["-o", "json", "--no-pager", "-n", JOURNAL_LINES, "--output-fields=MESSAGE,SYSLOG_IDENTIFIER"]);
        match &state.cursor {
            Some(cursor) => cmd.arg(format!("--after-cursor={cursor}")),
            None => cmd.arg(format!("--since=@{}", cutoff / 1000)),
        };
        cmd.args([IO_GUARD, LINK_WATCH, UPDATE, SEAL, LOCKDOWN, KERNEL].iter().chain(access::LOGIN_SOURCES.iter()).map(|s| format!("SYSLOG_IDENTIFIER={s}")));
        let Ok((out, _)) = access::run_bounded(cmd) else { return };
        // Knocks in this read, by address: (first time, count, ports, the line's own details).
        let mut knocks: BTreeMap<String, (u64, u64, BTreeSet<String>, Knock)> = BTreeMap::new();
        for line in out.lines() {
            if let Some((at, knock)) = knock_of(line) {
                let k = knocks.entry(knock.from.clone()).or_insert_with(|| (at, 0, BTreeSet::new(), knock.clone()));
                k.1 += 1;
                if k.2.len() < 12 {
                    k.2.insert(knock.port.clone());
                }
            } else if let Some((at, action, detail)) = journal_event(line) {
                self.record_at(at, &action, &detail);
            }
            if let Some(cursor) = cursor_of(line) {
                state.cursor = Some(cursor);
            }
        }
        if let Ok(mut told) = self.knocks.lock() {
            for (from, (at, count, ports, k)) in knocks {
                if told.get(&from).is_some_and(|last| at.saturating_sub(*last) < KNOCK_EVERY_MS) {
                    continue;
                }
                told.insert(from.clone(), at);
                let ports: Vec<String> = ports.into_iter().collect();
                let mac = if k.mac.is_empty() { String::new() } else { format!(" (hardware address {})", k.mac) };
                let through = if k.port_in.is_empty() { String::new() } else { format!(" on {}", k.port_in) };
                self.record_at(at, "touch.knock", &format!("{from}{mac} knocked on the box{through} {count} time{}, the firewall refused it: {}.", if count == 1 { "" } else { "s" }, ports.join(", ")));
            }
        }
    }

    /// Newest first, at most `limit`, only `group` when one is given.
    pub fn entries(&self, limit: usize, group_filter: Option<&str>) -> Vec<Event> {
        let mut all: Vec<Event> = self
            .record
            .entries(MAX_ENTRIES)
            .into_iter()
            .map(Event::from)
            .filter(|e| group_filter.is_none_or(|g| g.is_empty() || e.group == g))
            .collect();
        all.sort_by(|a, b| b.at.cmp(&a.at).then(b.seq.cmp(&a.seq)));
        all.truncate(limit);
        all
    }

    pub fn verify(&self) -> Verdict {
        self.record.verify()
    }

    /// One entry, by its number.
    pub fn entry(&self, seq: u64) -> Option<Event> {
        self.record.entries(usize::MAX).into_iter().find(|e| e.seq == seq).map(Event::from)
    }

    /// This boot's id ("" where there is no journal).
    pub fn boot_id(&self) -> &str {
        &self.boot
    }

    /// The box's private security folder the log is in.
    pub fn dir(&self) -> PathBuf {
        self.state_file.parent().map(PathBuf::from).unwrap_or_default()
    }

    pub fn hello(&self) -> Hello {
        let recent = self.entries(RECENT_IN_HELLO, None).into_iter().filter(|e| e.group == "box" || e.group == "castle").collect();
        Hello { boot: self.boot.clone(), booted_at: self.booted_at, castle_started_at: self.started_at, recent }
    }

    pub fn subscribe(&self) -> (tokio::sync::broadcast::Receiver<Event>, tokio::sync::watch::Receiver<bool>) {
        (self.alerts.subscribe(), self.stopping.subscribe())
    }
}

const POWER_LOST: &str = "The box went down without shutting down: the power was cut, the power button was held, or it froze. \
This is its last record; the half minute before it may not have reached the disk.";

fn started_detail(first: u64, previous_last: Option<u64>) -> String {
    match previous_last {
        Some(last) if first > last => format!("The box started, {} after its last record before that.", span(first - last)),
        _ => "The box started.".into(),
    }
}

/// "restart" or "power off" when the whole system is shutting down; None when only Castle is.
fn system_stopping() -> Option<&'static str> {
    if !cfg!(target_os = "linux") {
        return None;
    }
    let mut jobs = access::quiet("systemctl");
    jobs.args(["list-jobs", "--no-legend", "--no-pager"]);
    let jobs = access::run_bounded(jobs).map(|(out, _)| out).unwrap_or_default();
    if jobs.contains("reboot.target") || jobs.contains("kexec.target") {
        return Some("restart");
    }
    if jobs.contains("poweroff.target") || jobs.contains("halt.target") {
        return Some("power off");
    }
    let mut running = access::quiet("systemctl");
    running.arg("is-system-running");
    let state = access::run_bounded(running).map(|(out, _)| out).unwrap_or_default();
    (state.trim() == "stopping").then_some("shutting down")
}

pub(crate) fn journal_boots() -> Option<Vec<Boot>> {
    let mut cmd = access::quiet("journalctl");
    cmd.args(["--list-boots", "-o", "json", "--no-pager"]);
    let (out, _) = access::run_bounded(cmd).ok()?;
    parse_boots(&out)
}

pub fn parse_boots(text: &str) -> Option<Vec<Boot>> {
    let mut boots: Vec<Boot> = serde_json::from_str(text.trim()).ok()?;
    boots.sort_by_key(|b| b.first_entry);
    Some(boots)
}

/// Whether a past boot ended with a clean shutdown. None when the journal cannot be read.
pub(crate) fn ended_cleanly(boot: &str) -> Option<bool> {
    if boot.is_empty() || !boot.chars().all(|c| c.is_ascii_hexdigit()) {
        return None;
    }
    let mut cmd = access::quiet("journalctl");
    cmd.args(["-b", boot, "-n", END_LINES, "-o", "json", "--no-pager", "--output-fields=MESSAGE,SYSLOG_IDENTIFIER"]);
    let (out, _) = access::run_bounded(cmd).ok()?;
    if out.trim().is_empty() {
        return None;
    }
    Some(ends_cleanly(&out))
}

pub fn ends_cleanly(journal_json: &str) -> bool {
    journal_json.lines().any(|line| {
        let Ok(v) = serde_json::from_str::<serde_json::Value>(line) else { return false };
        v.get("SYSLOG_IDENTIFIER").and_then(|s| s.as_str()) == Some("systemd-journald") && v.get("MESSAGE").and_then(|m| m.as_str()) == Some(CLEAN_END)
    })
}

fn cursor_of(line: &str) -> Option<String> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    v.get("__CURSOR")?.as_str().map(str::to_string)
}

/// One journal line as a global log entry: (when, action, detail). None for lines that are not.
pub fn journal_event(line: &str) -> Option<(u64, String, String)> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    let source = v.get("SYSLOG_IDENTIFIER").and_then(|s| s.as_str()).unwrap_or("");
    let at = v.get("__REALTIME_TIMESTAMP").and_then(|t| t.as_str()).and_then(|t| t.parse::<u64>().ok()).map(|us| us / 1000)?;
    let message = v.get("MESSAGE").and_then(|m| m.as_str()).unwrap_or("").trim();
    match source {
        IO_GUARD if !message.is_empty() => Some((at, "box.disk-guard".into(), message.to_string())),
        LINK_WATCH => Some((at, network_action(message).to_string(), message.to_string())),
        SEAL => seal_event(message).map(|(action, detail)| (at, action.to_string(), detail)),
        LOCKDOWN => lockdown_event(message).map(|(action, detail)| (at, action.to_string(), detail)),
        KERNEL => None,
        "systemd-logind" if message.contains("key pressed") || message.contains("Key pressed") => Some((at, "touch.power-key".into(), format!("Someone pressed a button on the box: {}", message.trim_end_matches('.').to_string() + "."))),
        UPDATE => update_event(message).map(|(action, detail)| (at, action, detail)),
        _ => {
            let login = access::journal_login(line)?;
            if login.kind == "session" {
                return None; // the SSH or console line before it already says who
            }
            let action = format!("signin.{}{}", login.kind, if login.ok { "" } else { ".refused" });
            Some((at, action, signin_detail(&login)))
        }
    }
}

/// castle-seal's lines: "alert: ...", "note: ...", "ok: ...".
pub fn seal_event(message: &str) -> Option<(&'static str, String)> {
    let (kind, rest) = message.split_once(": ")?;
    let action = match kind {
        "alert" => "touch.while-off",
        "note" => "touch.seal-note",
        "ok" => "touch.seal-ok",
        _ => return None,
    };
    Some((action, rest.to_string()))
}

/// castle-lockdown's lines: "on: ...", "off: ...", "blocked: ...", "failed: ...".
pub fn lockdown_event(message: &str) -> Option<(&'static str, String)> {
    let (kind, rest) = message.split_once(": ")?;
    let action = match kind {
        "on" => "touch.lockdown-on",
        "off" => "touch.lockdown-off",
        "blocked" => "touch.blocked",
        "failed" => "touch.lockdown-failed",
        _ => return None,
    };
    Some((action, rest.to_string()))
}

/// One packet the box's firewall refused, from the kernel's log line (firewalld's LogDenied).
#[derive(Clone, Debug, PartialEq)]
pub struct Knock {
    pub from: String,
    pub mac: String,
    pub port_in: String,
    /// "TCP 22"
    pub port: String,
}

/// The firewall's refused-packet line, if this is one worth telling: not Tailscale's own
/// direct connections from devices on the home network (UDP 41641), and not the network's
/// own chatter (DHCP, mDNS, SSDP, NetBIOS, LLMNR).
pub fn knock_of(line: &str) -> Option<(u64, Knock)> {
    let v: serde_json::Value = serde_json::from_str(line).ok()?;
    if v.get("SYSLOG_IDENTIFIER").and_then(|s| s.as_str()) != Some(KERNEL) {
        return None;
    }
    let at = v.get("__REALTIME_TIMESTAMP").and_then(|t| t.as_str()).and_then(|t| t.parse::<u64>().ok()).map(|us| us / 1000)?;
    let message = v.get("MESSAGE").and_then(|m| m.as_str())?;
    if !(message.contains("_REJECT") || message.contains("_DROP") || message.contains("REJECT:") || message.contains("DROP:")) {
        return None;
    }
    let field = |name: &str| message.split_whitespace().find_map(|w| w.strip_prefix(name)).unwrap_or("").to_string();
    let from = field("SRC=");
    if from.is_empty() {
        return None;
    }
    let proto = field("PROTO=");
    let dport = field("DPT=");
    let quiet_udp = ["41641", "67", "68", "5353", "1900", "137", "138", "5355", "3702"];
    if proto == "UDP" && quiet_udp.contains(&dport.as_str()) {
        return None;
    }
    // MAC= is the box's address, the sender's, then the frame type: the sender is bytes 7 to 12.
    let mac_field = field("MAC=");
    let bytes: Vec<&str> = mac_field.split(':').collect();
    let mac = if bytes.len() >= 12 { bytes[6..12].join(":") } else { String::new() };
    let port = if dport.is_empty() { proto.clone() } else { format!("{proto} {dport}") };
    Some((at, Knock { from, mac, port_in: field("IN="), port }))
}

/// castle-link-watch's sentences, by what they report.
pub fn network_action(message: &str) -> &'static str {
    if message.starts_with("back on the network") {
        "network.back"
    } else if message.starts_with("no signal") {
        "network.lost"
    } else if message.starts_with("still no signal") {
        "network.bounce"
    } else if message.starts_with("signal on") {
        "network.reconnect"
    } else if message.contains("Tailscale") {
        "network.tailscale"
    } else {
        "network.note"
    }
}

/// castle-update's result line ("06:20:13  result: ok (updated)") and its restart line.
pub fn update_event(message: &str) -> Option<(String, String)> {
    if let Some(rest) = message.split_once("result: ").map(|(_, r)| r) {
        let (outcome, why) = rest.split_once(" (").unwrap_or((rest, ""));
        let why = why.trim_end_matches(')');
        let outcome = outcome.trim();
        let action = match outcome {
            "ok" | "failed" | "rolled-back" | "offline" => format!("update.{outcome}"),
            _ => "update.note".into(),
        };
        let detail = if why.is_empty() { format!("The update window ended: {outcome}.") } else { format!("The update window ended: {outcome} ({why}).") };
        return Some((action, detail));
    }
    message.contains("a new kernel is installed").then(|| ("update.restart".into(), "The update window installed a new kernel and restarted the box.".into()))
}

/// The command in sudo's line ("… ; USER=root ; COMMAND=/usr/bin/install -m 644 a b"), with
/// the folder it ran in when the line says. The audit records hold every program it started.
fn sudo_command(line: &str) -> Option<String> {
    let command = line.split("COMMAND=").nth(1)?.trim();
    if command.is_empty() {
        return None;
    }
    let folder = line.split("PWD=").nth(1).and_then(|r| r.split(" ;").next()).map(str::trim).filter(|p| !p.is_empty());
    Some(match folder {
        Some(pwd) => format!("{command} (in {pwd})"),
        None => command.to_string(),
    })
}

fn signin_detail(l: &access::Login) -> String {
    let refused = !l.ok;
    match l.kind {
        "ssh" if refused => format!("{} was refused over SSH from {} ({}).", l.user, l.from, l.method),
        "ssh" => format!("{} signed in over SSH from {} ({}).", l.user, l.from, l.method),
        "sudo" if refused => format!("{} was refused sudo ({}).", l.user, l.method),
        "sudo" => match sudo_command(&l.what) {
            Some(command) => format!("{} ran, {} with sudo: {command}", l.user, l.method),
            None => format!("{} ran a command {} with sudo.", l.user, l.method),
        },
        "su" if refused => format!("{} was refused su {}.", l.user, l.method),
        "su" => format!("{} switched account {}.", l.user, l.method),
        "unlock" if refused => format!("{} typed a wrong password at the box's lock screen.", l.user),
        "unlock" => format!("{} unlocked the box's screen ({}).", l.user, l.method),
        "polkit" => format!("{} gave their password to act as admin (polkit).", l.user),
        "vnc" => format!("{} signed in to the box's screen over VNC.", l.user),
        "other" => format!("{} gave their password to {}.", l.user, l.method),
        kind => {
            let from = if l.from.is_empty() { String::new() } else { format!(" on {}", l.from) };
            if refused { format!("{} was refused at the {kind}{from}.", l.user) } else { format!("{} signed in at the {kind}{from}.", l.user) }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn line(source: &str, message: &str, at_us: u64) -> String {
        serde_json::json!({ "SYSLOG_IDENTIFIER": source, "MESSAGE": message, "__REALTIME_TIMESTAMP": at_us.to_string(), "__CURSOR": format!("s=1;i={at_us}") }).to_string()
    }

    #[test]
    fn a_clean_shutdown_is_told_from_a_power_cut() {
        let clean = [line("systemd-shutdown", "Syncing filesystems and block devices.", 1), line("systemd-journald", "Journal stopped", 2)].join("\n");
        let cut = [line("systemd", "Finished Castle box: one look at the wired network, reconnecting it if needed.", 1)].join("\n");
        assert!(ends_cleanly(&clean));
        assert!(!ends_cleanly(&cut));
        // Someone else saying the words is not the journal stopping.
        assert!(!ends_cleanly(&line("sshd", "Journal stopped", 3)));
    }

    #[test]
    fn boots_are_read_oldest_first() {
        let text = r#"[{"index":0,"boot_id":"bb","first_entry":3000000,"last_entry":4000000},{"index":-1,"boot_id":"aa","first_entry":1000000,"last_entry":2000000}]"#;
        let boots = parse_boots(text).unwrap();
        assert_eq!(boots.iter().map(|b| b.boot_id.as_str()).collect::<Vec<_>>(), ["aa", "bb"]);
        assert!(parse_boots("not json").is_none());
    }

    #[test]
    fn the_network_watchers_sentences_become_actions() {
        assert_eq!(network_action("no signal on enp30s0: the cable is out"), "network.lost");
        assert_eq!(network_action("back on the network as 192.168.1.127/24 after 6 minute(s) off it"), "network.back");
        assert_eq!(network_action("signal on enp30s0 but no address after 3 minute(s)"), "network.reconnect");
        assert_eq!(network_action("still no signal on enp30s0 after 15 minute(s)"), "network.bounce");
        assert_eq!(network_action("Tailscale is running again"), "network.tailscale");
        let (at, action, detail) = journal_event(&line("castle-link-watch", "no signal on enp30s0", 1_796_273_658_000_000)).unwrap();
        assert_eq!((at, action.as_str()), (1_796_273_658_000, "network.lost"));
        assert_eq!(detail, "no signal on enp30s0");
    }

    #[test]
    fn update_results_are_read() {
        assert_eq!(update_event("06:20:13  result: ok (updated)"), Some(("update.ok".into(), "The update window ended: ok (updated).".into())));
        assert_eq!(update_event("06:20:13  result: offline (no internet; everything answers, nothing downloaded)").unwrap().0, "update.offline");
        assert_eq!(update_event("06:20:13  result: rolled-back (an update broke something)").unwrap().0, "update.rolled-back");
        assert_eq!(update_event("06:21:00  a new kernel is installed: restarting, and checking again").unwrap().0, "update.restart");
        assert_eq!(update_event("06:20:13  Money24: asking for the newest signed release"), None);
    }

    #[test]
    fn sign_ins_come_from_the_same_lines_as_the_access_log() {
        let ssh = line("sshd-session", "Accepted publickey for sam from 192.168.1.129 port 61360 ssh2: ED25519 SHA256:abc", 5_000_000);
        let (_, action, detail) = journal_event(&ssh).unwrap();
        assert_eq!(action, "signin.ssh");
        assert!(detail.contains("sam") && detail.contains("192.168.1.129"), "{detail}");
        let sudo = line("sudo", "sam : PWD=/home/sam ; USER=root ; COMMAND=/usr/bin/bash -s", 6_000_000);
        assert_eq!(journal_event(&sudo).unwrap().1, "signin.sudo");
        assert_eq!(journal_event(&sudo).unwrap().2, "sam ran, as root with sudo: /usr/bin/bash -s (in /home/sam)", "what sudo ran is said");
        let bad = line("sudo", "sam : 3 incorrect password attempts ; TTY=pts/0 ; PWD=/home/sam ; USER=root ; COMMAND=/usr/bin/ls", 7_000_000);
        assert_eq!(journal_event(&bad).unwrap().1, "signin.sudo.refused");
        assert_eq!(level("signin.sudo.refused"), "warn");
        // The box's PAM hook: the Screen's lock screen, unlocked; and a wrong password there.
        let unlock = line("castle-signin", "ok service=swaylock user=sam tty=- rhost=- ruser=-", 7_500_000);
        assert_eq!(journal_event(&unlock).unwrap(), (7_500, "signin.unlock".to_string(), "sam unlocked the box's screen (swaylock).".to_string()));
        let wrong = line("swaylock", "pam_unix(swaylock:auth): authentication failure; logname= uid=1000 euid=1000 tty= ruser= rhost=  user=sam", 7_600_000);
        assert_eq!(journal_event(&wrong).unwrap().1, "signin.unlock.refused");
        // A new logind session repeats the SSH line before it.
        assert_eq!(journal_event(&line("systemd-logind", "New session 12 of user sam.", 8_000_000)), None);
        // Lines that are not about anything here are skipped.
        assert_eq!(journal_event(&line("sshd-session", "Connection closed by 1.2.3.4 port 22", 9_000_000)), None);
    }

    #[test]
    fn knocks_and_the_helpers_lines_are_read() {
        let knock = serde_json::json!({ "SYSLOG_IDENTIFIER": "kernel", "__REALTIME_TIMESTAMP": "7000000", "MESSAGE": "filter_IN_block_REJECT: IN=enp30s0 OUT= MAC=00:11:22:33:44:55:aa:bb:cc:dd:ee:ff:08:00 SRC=192.168.1.55 DST=192.168.1.127 LEN=60 PROTO=TCP SPT=40000 DPT=22 SYN" }).to_string();
        let (at, k) = knock_of(&knock).unwrap();
        assert_eq!(at, 7000);
        assert_eq!(k, Knock { from: "192.168.1.55".into(), mac: "aa:bb:cc:dd:ee:ff".into(), port_in: "enp30s0".into(), port: "TCP 22".into() });
        let tailscale = knock.replace("PROTO=TCP SPT=40000 DPT=22 SYN", "PROTO=UDP SPT=41641 DPT=41641");
        assert!(knock_of(&tailscale).is_none());
        assert!(journal_event(&knock).is_none());
        assert_eq!(seal_event("alert: /etc/shadow changed while the box was off").unwrap().0, "touch.while-off");
        assert_eq!(seal_event("ok: nothing changed").unwrap().0, "touch.seal-ok");
        assert_eq!(lockdown_event("blocked: a keyboard").unwrap().0, "touch.blocked");
        assert_eq!(level("touch.usb-in"), "alert");
        assert_eq!(level("touch.lockdown-on"), "notice");
        let power = serde_json::json!({ "SYSLOG_IDENTIFIER": "systemd-logind", "__REALTIME_TIMESTAMP": "7000000", "MESSAGE": "Power key pressed short." }).to_string();
        assert_eq!(journal_event(&power).unwrap().1, "touch.power-key");
    }

    #[test]
    fn spans_read_like_a_person_says_them() {
        assert_eq!(span(17 * 60_000), "17 minutes");
        assert_eq!(span(60_000), "1 minute");
        assert_eq!(span(125 * 60_000), "2 hours 5 minutes");
        assert_eq!(span(120 * 60_000), "2 hours");
        assert_eq!(span((3 * 1440 + 4 * 60) * 60_000), "3 days 4 hours");
        assert_eq!(span(4_000), "4 seconds");
    }

    #[test]
    fn past_boots_go_in_once_in_order_with_how_each_ended() {
        let dir = std::env::temp_dir().join(format!("castle-global-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let g = Global::open(dir.clone()).unwrap();
        let now = now_ms() * 1000;
        let boots = vec![
            Boot { boot_id: "aa".into(), first_entry: now - 7_200_000_000, last_entry: now - 3_600_000_000 },
            Boot { boot_id: g.boot.clone(), first_entry: now - 2_580_000_000, last_entry: now },
        ];
        let mut state = State::default();
        // Past boots whose ending the journal cannot say are left for the next look.
        g.look_at_boots(&mut state, &boots, 0);
        let first: Vec<String> = g.entries(10, None).into_iter().map(|e| e.action).collect();
        assert_eq!(first.iter().filter(|a| *a == "box.started").count(), 2, "{first:?}");
        assert!(state.boots["aa"].started && !state.boots["aa"].ended);
        assert!(g.entries(10, None).iter().any(|e| e.detail.contains("17 minutes")), "the gap between boots is told");
        // Seen boots are not written again.
        g.look_at_boots(&mut state, &boots, 0);
        assert_eq!(g.entries(10, Some("box")).len(), 2);
        assert!(g.verify().intact);
        let _ = std::fs::remove_dir_all(&dir);
    }
}

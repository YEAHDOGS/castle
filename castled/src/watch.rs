//! Machines: what was installed, updated, removed or set to run on every computer Castle
//! watches (the box itself, and any PC whose Castle app reports to it), and when, where,
//! how, by whom and, as far as the machine recorded it, why. Shown in Security > Machines.
//!
//! Where it comes from. A look is a read-only script compiled into this binary and fed to
//! the machine's own shell on its standard input, so there is no script on disk to swap:
//!   * Windows (watch/windows.ps1, Windows PowerShell, no window): Windows Installer,
//!     Windows Update, app packages, new services, restarts and crashes, Microsoft Defender,
//!     and Google's updater log, which is the only record of a Chrome update anywhere on the
//!     PC. Then the lists of programs, apps, services, scheduled tasks and startup entries.
//!   * Linux (watch/linux.sh, bash): pacman's and dpkg's logs, commands run with sudo, and
//!     the lists of services, timers, unit files, crontabs, autostart entries, accounts,
//!     sudo rules and SSH keys.
//! A script prints rows (see `parse`). Events carry the time the machine logged them. The
//! lists are compared with the previous look: what appeared, went or changed is written as
//! an event too, timed "between the last look and this one", since nothing logged it. The
//! first look of a machine only notes the lists down; it reports nothing as new.
//!
//! The box looks at itself every LOOK_EVERY. Another computer is added here by an admin,
//! which makes it a key (shown once, kept only as a hash, like a presence node's). That
//! computer's Castle app runs `castled watch-report` with it every so often and sends what
//! it saw to POST /watch/report. A machine key can report for its machine and nothing else.
//!
//! What is kept: each machine's events in `<vault>/.castle/watch/events/<id>.jsonl`, one per
//! line, each carrying the fingerprint of the one before it, so changing or removing one in
//! the middle breaks the chain (`verify`). The newest MAX_EVENTS are kept per machine; the
//! chain then starts at the oldest one kept. The last lists are in `items/<id>.json`.
//!
//! What it judges. Each event gets a plain reason when it deserves a look (`analyze`): a new
//! service, startup entry or scheduled task, something that changed by itself without
//! asking, a failure, a threat. Routine noise (virus definitions, winget's catalogue,
//! shutting the PC down) is marked routine and hidden unless asked for. These are prompts
//! to look, not verdicts.
//!
//! What it cannot see, said plainly. Windows sign-ins and which program started which need
//! the Security log, which needs an administrator; the box runs without one, so the look
//! says so. Something that writes files and logs nothing, and leaves no entry in any list,
//! is not seen. A machine that lies about itself (one already taken over) can send a false
//! report; the chain proves only that the box did not change what it was sent. Phones are
//! not watched here: Android and iOS do not let an app read this about other apps.

use std::{
    collections::{BTreeMap, HashMap, HashSet},
    io::Write,
    path::PathBuf,
    process::Stdio,
    sync::{
        Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

pub type WatchResult<T> = Result<T, String>;

/// The box itself, which needs no key.
pub const THIS_BOX: &str = "box";
/// How often the box looks at itself.
pub const LOOK_EVERY: Duration = Duration::from_secs(15 * 60);
/// What one report from another machine may weigh.
pub const MAX_REPORT_BYTES: usize = 8 * 1024 * 1024;
/// Events kept per machine; older ones are let go.
const MAX_EVENTS: usize = 20_000;
const MAX_MACHINES: usize = 64;
const MAX_NAME_LEN: usize = 60;
const MAX_CELL: usize = 1200;
/// A machine reports at most this often.
const MIN_REPORT_GAP_MS: u64 = 60_000;
const LOOK_TIMEOUT: Duration = Duration::from_secs(180);
const LOOK_POLL: Duration = Duration::from_millis(100);
const MAX_PAGE: usize = 1000;
const DAY_MS: u64 = 86_400_000;
const CHART_DAYS: u64 = 30;
const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const ID_BYTES: usize = 6;
const SECRET_BYTES: usize = 24;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

const WINDOWS_SCRIPT: &str = include_str!("../watch/windows.ps1");
const LINUX_SCRIPT: &str = include_str!("../watch/linux.sh");

/// The kinds of event, in the words the app shows.
pub const KINDS: [&str; 11] = ["install", "update", "remove", "change", "failed", "service", "task", "startup", "account", "admin", "security"];

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the operating system provides randomness");
    hex(&buf)
}

fn hash_secret(secret: &str) -> String {
    hex(&Sha256::digest(secret.as_bytes()))
}

/// One cell as kept: no control characters, not too long.
fn cell(text: &str) -> String {
    text.chars().map(|c| if c.is_control() { ' ' } else { c }).take(MAX_CELL).collect::<String>().trim().to_string()
}

// ---------------------------------------------------------------------------------------
// Events
// ---------------------------------------------------------------------------------------

fn is_zero(n: &u64) -> bool {
    *n == 0
}

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Event {
    /// Counts up per machine, from 1.
    pub seq: u64,
    /// The fingerprint of what happened, so the same thing read twice is kept once.
    pub id: String,
    /// When it happened, by the machine's clock (ms).
    pub at: u64,
    /// Set when the time is not known exactly: it happened after this and by `at`.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub after: u64,
    /// When Castle wrote it down.
    pub seen: u64,
    pub kind: String,
    /// What recorded it: Windows Installer, Google Updater, pacman, the program list...
    pub source: String,
    pub what: String,
    #[serde(default)]
    pub from: String,
    #[serde(default)]
    pub to: String,
    #[serde(default)]
    pub how: String,
    #[serde(default)]
    pub why: String,
    #[serde(default)]
    pub who: String,
    /// The file, folder, package or log it concerns.
    #[serde(default, rename = "where")]
    pub place: String,
    #[serde(default)]
    pub detail: String,
    /// Why it deserves a look, or empty.
    #[serde(default)]
    pub flag: String,
    #[serde(default)]
    pub routine: bool,
    pub prev: String,
    pub hash: String,
}

/// The text an event's fingerprint is made from: every field but the fingerprint itself.
fn fingerprint(e: &Event) -> String {
    let text = [
        e.seq.to_string(),
        e.id.clone(),
        e.at.to_string(),
        e.after.to_string(),
        e.seen.to_string(),
        e.kind.clone(),
        e.source.clone(),
        e.what.clone(),
        e.from.clone(),
        e.to.clone(),
        e.how.clone(),
        e.why.clone(),
        e.who.clone(),
        e.place.clone(),
        e.detail.clone(),
        e.flag.clone(),
        e.routine.to_string(),
        e.prev.clone(),
    ]
    .join("\u{1f}");
    hex(&Sha256::digest(text.as_bytes()))
}

fn event_id(e: &Event) -> String {
    let text = [e.kind.as_str(), &e.source, &e.what, &e.from, &e.to, &e.place, &e.at.to_string()].join("\u{1f}");
    hex(&Sha256::digest(text.as_bytes())[..12])
}

/// Software that lets another computer see or control this one. Its install, service or
/// startup entry is always worth a look, whoever put it there.
const REMOTE_CONTROL: [&str; 16] = [
    "remote desktop", "anydesk", "teamviewer", "vnc", "screenconnect", "connectwise", "rustdesk", "splashtop", "logmein",
    "remote utilities", "supremo", "ammyy", "atera", "meshagent", "netsupport", "remotepc",
];

/// Says why an event deserves a look, and whether it is routine. Plain prompts, not verdicts.
pub fn analyze(e: &mut Event) {
    let what = e.what.to_lowercase();
    let detail = e.detail.to_lowercase();
    let how = e.how.to_lowercase();
    e.routine = (e.source == "Windows Update" && (what.contains("security intelligence update") || what.contains("kb2267602")))
        || (e.source == "App packages" && what.starts_with("microsoft.winget.source"))
        || (e.kind == "system" && (what.contains("power off was asked") || what.contains("restart was asked")) && !e.who.is_empty())
        || (e.kind == "admin" && e.source == "sudo");
    let remote = REMOTE_CONTROL.iter().any(|name| what.contains(name) || e.to.to_lowercase().contains(name));
    e.flag = match e.kind.as_str() {
        "install" | "service" | "startup" | "task" if remote => {
            "Remote-control software: it lets another computer see or work this one.".into()
        }
        "failed" => "It did not finish.".into(),
        "security" => "Microsoft Defender reported this.".into(),
        "service" if e.from.is_empty() && !e.what.is_empty() && (how.contains("auto") || detail.contains("auto")) => {
            if how.contains("localsystem") || detail.contains("localsystem") {
                "A new service that starts with the computer and has full control of it.".into()
            } else {
                "A new service that starts with the computer.".into()
            }
        }
        "service" if e.source == "Service Control Manager" => "A new service.".into(),
        "service" if e.source == "Service list" && e.from.is_empty() => "A new service.".into(),
        "service" if e.source == "Service list" && !e.to.is_empty() => "A service now runs something else, or starts differently.".into(),
        "service" if e.source == "Unit files" => "A unit file was added or changed: it decides what runs on the box.".into(),
        "startup" if e.from.is_empty() && !e.to.is_empty() => "Now starts by itself when someone signs in.".into(),
        "startup" if !e.to.is_empty() => "A startup entry now runs something else.".into(),
        "task" if e.from.is_empty() && !e.to.is_empty() => "A new scheduled task: it can run on its own.".into(),
        "task" if !e.to.is_empty() => "A scheduled task now does something else.".into(),
        "account" if e.from.is_empty() => "A new account that can sign in.".into(),
        "account" => "An account changed.".into(),
        "admin" if e.source != "sudo" => "Who may act as administrator changed.".into(),
        "system" if what.contains("without") => "The machine stopped without shutting down cleanly.".into(),
        "update" | "install" | "remove" if e.source == "Google Updater" || how.contains("by itself") => {
            "Changed by a background updater, without asking anyone.".into()
        }
        "install" if e.source == "Program list" => "Installed with nothing on the machine logging it.".into(),
        "update" if e.source == "Program list" => "Updated with nothing on the machine logging it.".into(),
        _ => String::new(),
    };
}

// ---------------------------------------------------------------------------------------
// What a look prints
// ---------------------------------------------------------------------------------------

#[derive(Clone, Debug, Default, Serialize, Deserialize, PartialEq)]
pub struct Item {
    pub label: String,
    pub value: String,
    #[serde(default)]
    pub detail: String,
}

#[derive(Debug, Default)]
pub struct Look {
    pub name: String,
    pub system: String,
    pub account: String,
    pub events: Vec<Event>,
    /// "<type>\t<key>" to what is there.
    pub items: BTreeMap<String, Item>,
    pub notes: Vec<String>,
}

/// A time in the words a log uses: ms since 1970, or a timestamp with or without its zone
/// (one without is the machine's own clock).
pub fn parse_time(text: &str) -> Option<u64> {
    use chrono::{DateTime, Local, NaiveDateTime, TimeZone};
    let text = text.trim();
    if !text.is_empty() && text.bytes().all(|b| b.is_ascii_digit()) {
        return text.parse().ok();
    }
    let ms = |t: i64| u64::try_from(t).ok();
    if let Ok(t) = DateTime::parse_from_rfc3339(text) {
        return ms(t.timestamp_millis());
    }
    for format in ["%Y-%m-%dT%H:%M:%S%z", "%Y-%m-%dT%H:%M:%S%.f%z", "%Y-%m-%d %H:%M:%S%z"] {
        if let Ok(t) = DateTime::parse_from_str(text, format) {
            return ms(t.timestamp_millis());
        }
    }
    for format in ["%Y-%m-%d %H:%M:%S", "%Y-%m-%dT%H:%M:%S", "%Y-%m-%d %H:%M"] {
        if let Ok(t) = NaiveDateTime::parse_from_str(text, format) {
            return Local.from_local_datetime(&t).earliest().and_then(|t| ms(t.timestamp_millis()));
        }
    }
    None
}

/// Reads what a look printed (see the scripts' headers). Rows that do not fit are skipped.
pub fn parse(text: &str) -> Look {
    let mut look = Look::default();
    for line in text.lines() {
        let cells: Vec<&str> = line.trim_end_matches('\r').split('\t').collect();
        let at = |i: usize| cell(cells.get(i).copied().unwrap_or(""));
        match cells[0].trim_start_matches('\u{feff}') {
            "M" => {
                look.name = at(1);
                look.system = at(2);
                look.account = at(3);
            }
            "N" if look.notes.len() < 20 => look.notes.push(at(1)),
            "E" => {
                let Some(when) = parse_time(&at(1)) else { continue };
                let kind = at(2);
                if !(KINDS.contains(&kind.as_str()) || kind == "system") || at(4).is_empty() {
                    continue;
                }
                look.events.push(Event {
                    at: when,
                    kind,
                    source: at(3),
                    what: at(4),
                    from: at(5),
                    to: at(6),
                    how: at(7),
                    why: at(8),
                    who: at(9),
                    place: at(10),
                    detail: at(11),
                    ..Event::default()
                });
            }
            "I" => {
                let (kind, key) = (at(1), at(2));
                if kind.is_empty() || key.is_empty() {
                    continue;
                }
                look.items.entry(format!("{kind}\t{key}")).or_insert(Item { label: at(3), value: at(4), detail: at(5) });
            }
            _ => {}
        }
    }
    look
}

/// What each kind of list is called, and the kind of event a change in it is.
fn list_of(kind: &str) -> (&'static str, &'static str) {
    match kind {
        "program" => ("Program list", "install"),
        "app" => ("App list", "install"),
        "service" => ("Service list", "service"),
        "unitfile" => ("Unit files", "service"),
        "task" => ("Scheduled tasks", "task"),
        "startup" => ("Startup entries", "startup"),
        "account" => ("Accounts", "account"),
        "admin" => ("Administrators", "admin"),
        _ => ("Lists", "change"),
    }
}

/// What appeared, went or changed between two looks at the lists, as events timed between
/// the two looks. `logged` are events from the logs in the same span: a program change one
/// of them already tells (Chrome's update, from Google's log) is not told twice.
pub fn compare(before: &BTreeMap<String, Item>, after: &BTreeMap<String, Item>, since: u64, now: u64, logged: &[Event]) -> Vec<Event> {
    let told = |name: &str, version: &str| {
        let name = name.to_lowercase();
        logged.iter().any(|e| {
            let what = e.what.to_lowercase();
            (e.to == version || e.from == version) && !version.is_empty() && (what.contains(&name) || name.contains(&what))
        })
    };
    let mut out = Vec::new();
    let mut push = |key: &str, old: Option<&Item>, new: Option<&Item>| {
        let (kind, name) = key.split_once('\t').unwrap_or(("", key));
        let (source, base) = list_of(kind);
        let item = new.or(old).expect("one side is there");
        let packaged = matches!(kind, "program" | "app");
        let (event_kind, from, to) = match (old, new) {
            (None, Some(n)) => (base, String::new(), n.value.clone()),
            (Some(o), None) => (if packaged { "remove" } else { base }, o.value.clone(), String::new()),
            (Some(o), Some(n)) => (if packaged { "update" } else { base }, o.value.clone(), n.value.clone()),
            (None, None) => return,
        };
        if packaged && (told(&item.label, &to) || told(&item.label, &from)) {
            return;
        }
        let change = match (old, new) {
            (None, _) => "appeared in",
            (_, None) => "went from",
            _ => "changed in",
        };
        out.push(Event {
            at: now,
            after: since,
            kind: event_kind.into(),
            source: source.into(),
            what: if item.label.is_empty() { name.to_string() } else { item.label.clone() },
            from,
            to,
            how: format!("Noticed by comparing: it {change} the {} between two looks; nothing logged it", source.to_lowercase()),
            place: if kind == "program" || kind == "app" { item.detail.clone() } else { name.to_string() },
            detail: item.detail.clone(),
            ..Event::default()
        });
    };
    for (key, new) in after {
        match before.get(key) {
            None => push(key, None, Some(new)),
            Some(old) if old.value != new.value => push(key, Some(old), Some(new)),
            _ => {}
        }
    }
    for (key, old) in before {
        if !after.contains_key(key) {
            push(key, Some(old), None);
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// Running a look on this machine
// ---------------------------------------------------------------------------------------

/// Why this machine cannot look at itself, or None when it can.
pub fn unavailable() -> Option<&'static str> {
    if cfg!(windows) || cfg!(target_os = "linux") {
        None
    } else {
        Some("Castle can watch Windows and Linux machines. This one is neither.")
    }
}

/// Runs this machine's look script with no window and returns what it printed. `since` is
/// the last look (ms), or 0.
pub fn look_here(since: u64) -> WatchResult<String> {
    if let Some(reason) = unavailable() {
        return Err(reason.into());
    }
    let (mut cmd, script) = if cfg!(windows) {
        let mut cmd = crate::service_paths::command("powershell.exe");
        cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", "& ([scriptblock]::Create([Console]::In.ReadToEnd()))"])
            // Started from PowerShell 7, the box carries its module path, and Windows PowerShell
            // then cannot find its own commands. Without it, it uses its default.
            .env_remove("PSModulePath");
        (cmd, WINDOWS_SCRIPT.to_string())
    } else {
        let mut cmd = crate::service_paths::command("bash");
        cmd.arg("-s").env("LC_ALL", "C");
        // Windows checkouts may carry CRLF; bash needs LF.
        (cmd, LINUX_SCRIPT.replace("\r\n", "\n"))
    };
    cmd.env("CASTLE_WATCH_SINCE", since.to_string()).stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::null());
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    let mut child = cmd.spawn().map_err(|e| format!("the look could not start: {e}"))?;
    if let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(script.as_bytes());
    }
    let mut stdout = child.stdout.take().ok_or("the look could not be read")?;
    let reader = std::thread::spawn(move || {
        let mut bytes = Vec::new();
        let _ = std::io::Read::read_to_end(&mut stdout, &mut bytes);
        bytes
    });
    let deadline = Instant::now() + LOOK_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("the look took too long and was stopped".into());
            }
            Ok(None) => std::thread::sleep(LOOK_POLL),
            Err(_) => return Err("the look could not be watched".into()),
        }
    }
    let bytes = reader.join().map_err(|_| "the look could not be read".to_string())?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    if !text.lines().any(|l| l.starts_with("M\t")) {
        return Err("the look printed nothing Castle could read".into());
    }
    Ok(text)
}

// ---------------------------------------------------------------------------------------
// The keeper
// ---------------------------------------------------------------------------------------

#[derive(Clone, Default, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    name: String,
    #[serde(default)]
    system: String,
    #[serde(default)]
    account: String,
    added: u64,
    /// Empty for the box, which needs no key.
    #[serde(default)]
    key_hash: String,
    #[serde(default)]
    last_look: u64,
    #[serde(default)]
    last_problem: String,
    #[serde(default)]
    notes: Vec<String>,
}

#[derive(Default, Serialize, Deserialize)]
struct Snapshot {
    at: u64,
    items: BTreeMap<String, Item>,
}

#[derive(Default)]
struct Kept {
    loaded: bool,
    events: Vec<Event>,
    ids: HashSet<String>,
}

#[derive(Default)]
struct Inner {
    machines: Vec<Stored>,
    kept: HashMap<String, Kept>,
    reported: HashMap<String, u64>,
}

pub struct Watch {
    dir: PathBuf,
    inner: Mutex<Inner>,
    looking: AtomicBool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MachineView {
    pub id: String,
    pub name: String,
    pub system: String,
    pub account: String,
    /// The box itself.
    pub this: bool,
    pub added: u64,
    pub last_look: u64,
    pub last_problem: String,
    pub notes: Vec<String>,
    pub events: usize,
    /// Worth a look, in the last week.
    pub flagged: usize,
    pub programs: usize,
    pub newest: u64,
}

#[derive(Serialize, Default, Clone)]
pub struct Day {
    pub at: u64,
    pub install: usize,
    pub update: usize,
    pub remove: usize,
    pub other: usize,
    pub flagged: usize,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub machines: Vec<MachineView>,
    pub days: Vec<Day>,
    pub looking: bool,
    /// Why the box cannot look at itself, or empty.
    pub unavailable: String,
    pub look_every: u64,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct EventView {
    pub machine: String,
    pub machine_name: String,
    #[serde(flatten)]
    pub event: Event,
}

#[derive(Serialize)]
pub struct Page {
    pub events: Vec<EventView>,
    /// Pass as `before` for the next page, or null at the end.
    pub next: Option<String>,
}

#[derive(Deserialize, Default)]
pub struct Filter {
    #[serde(default)]
    pub machine: String,
    #[serde(default)]
    pub kind: String,
    #[serde(default)]
    pub q: String,
    #[serde(default)]
    pub from: Option<u64>,
    #[serde(default)]
    pub to: Option<u64>,
    #[serde(default)]
    pub flagged: Option<bool>,
    #[serde(default)]
    pub routine: Option<bool>,
    #[serde(default)]
    pub before: String,
    #[serde(default)]
    pub limit: Option<usize>,
    #[serde(default)]
    pub format: String,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub intact: bool,
    pub events: usize,
    pub head: String,
    pub broken_at: Option<u64>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Added {
    pub machine: MachineView,
    /// Shown once, never kept.
    pub key: String,
}

#[derive(Serialize, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Taken {
    pub added: usize,
    pub flagged: usize,
    /// What the machine should send as CASTLE_WATCH_SINCE next time.
    pub next: u64,
    pub first: bool,
}

/// Why a report was turned away.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Key,
    TooSoon,
    Bad(String),
}

impl Watch {
    pub fn open(dir: PathBuf) -> Self {
        let mut machines: Vec<Stored> = std::fs::read(dir.join("machines.json")).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        if !machines.iter().any(|m| m.id == THIS_BOX) {
            machines.insert(0, Stored { id: THIS_BOX.into(), name: "This box".into(), added: now_ms(), ..Stored::default() });
        }
        Self { dir, inner: Mutex::new(Inner { machines, ..Inner::default() }), looking: AtomicBool::new(false) }
    }

    fn lock(&self) -> WatchResult<std::sync::MutexGuard<'_, Inner>> {
        self.inner.lock().map_err(|_| "Machines is unavailable".to_string())
    }

    fn events_file(&self, id: &str) -> PathBuf {
        self.dir.join("events").join(format!("{id}.jsonl"))
    }

    fn items_file(&self, id: &str) -> PathBuf {
        self.dir.join("items").join(format!("{id}.json"))
    }

    fn write_file(&self, path: &PathBuf, bytes: &[u8]) -> WatchResult<()> {
        let fail = |e: std::io::Error| format!("could not save on the box: {e}");
        if let Some(dir) = path.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, bytes).map_err(fail)?;
        std::fs::rename(&tmp, path).map_err(fail)
    }

    fn save_machines(&self, machines: &[Stored]) -> WatchResult<()> {
        let raw = serde_json::to_vec_pretty(machines).map_err(|e| e.to_string())?;
        self.write_file(&self.dir.join("machines.json"), &raw)
    }

    /// The machine's events, read from disk the first time they are asked for.
    fn kept<'a>(&self, inner: &'a mut Inner, id: &str) -> &'a mut Kept {
        let kept = inner.kept.entry(id.to_string()).or_default();
        if !kept.loaded {
            kept.loaded = true;
            if let Ok(text) = std::fs::read_to_string(self.events_file(id)) {
                kept.events = text.lines().filter_map(|l| serde_json::from_str::<Event>(l).ok()).collect();
                kept.ids = kept.events.iter().map(|e| e.id.clone()).collect();
            }
        }
        kept
    }

    fn view(&self, inner: &mut Inner, m: &Stored, now: u64) -> MachineView {
        let programs = std::fs::read(self.items_file(&m.id))
            .ok()
            .and_then(|raw| serde_json::from_slice::<Snapshot>(&raw).ok())
            .map_or(0, |s| s.items.keys().filter(|k| k.starts_with("program\t") || k.starts_with("app\t")).count());
        let kept = self.kept(inner, &m.id);
        let week = now.saturating_sub(7 * DAY_MS);
        MachineView {
            id: m.id.clone(),
            name: m.name.clone(),
            system: m.system.clone(),
            account: m.account.clone(),
            this: m.id == THIS_BOX,
            added: m.added,
            last_look: m.last_look,
            last_problem: m.last_problem.clone(),
            notes: m.notes.clone(),
            events: kept.events.len(),
            flagged: kept.events.iter().filter(|e| e.at >= week && !e.flag.is_empty() && !e.routine).count(),
            programs,
            newest: kept.events.iter().map(|e| e.at).max().unwrap_or(0),
        }
    }

    pub fn overview(&self) -> WatchResult<Overview> {
        let now = now_ms();
        let mut inner = self.lock()?;
        let machines = inner.machines.clone();
        let views = machines.iter().map(|m| self.view(&mut inner, m, now)).collect();
        let first = (now / DAY_MS + 1).saturating_sub(CHART_DAYS) * DAY_MS;
        let mut days: Vec<Day> = (0..CHART_DAYS).map(|i| Day { at: first + i * DAY_MS, ..Day::default() }).collect();
        for m in &machines {
            for e in &self.kept(&mut inner, &m.id).events {
                if e.at < first || e.routine {
                    continue;
                }
                let Some(day) = days.get_mut(((e.at - first) / DAY_MS) as usize) else { continue };
                match e.kind.as_str() {
                    "install" => day.install += 1,
                    "update" => day.update += 1,
                    "remove" => day.remove += 1,
                    _ => day.other += 1,
                }
                if !e.flag.is_empty() {
                    day.flagged += 1;
                }
            }
        }
        Ok(Overview {
            machines: views,
            days,
            looking: self.looking.load(Ordering::Relaxed),
            unavailable: unavailable().unwrap_or("").into(),
            look_every: LOOK_EVERY.as_millis() as u64,
        })
    }

    /// Events across machines, newest first, a page at a time.
    pub fn events(&self, f: &Filter) -> WatchResult<Page> {
        let limit = f.limit.unwrap_or(200).clamp(1, MAX_PAGE);
        let q = f.q.trim().to_lowercase();
        // The cursor is "<at>:<machine>:<seq>" of the last event shown.
        let cursor = f.before.splitn(3, ':').collect::<Vec<_>>();
        let cursor = (cursor.len() == 3).then(|| (cursor[0].parse::<u64>().unwrap_or(0), cursor[1].to_string(), cursor[2].parse::<u64>().unwrap_or(0)));
        let mut inner = self.lock()?;
        let machines = inner.machines.clone();
        let mut found: Vec<EventView> = Vec::new();
        for m in machines.iter().filter(|m| f.machine.is_empty() || m.id == f.machine) {
            for e in &self.kept(&mut inner, &m.id).events {
                let key = (e.at, m.id.clone(), e.seq);
                if cursor.as_ref().is_some_and(|c| key >= *c) {
                    continue;
                }
                if f.from.is_some_and(|from| e.at < from) || f.to.is_some_and(|to| e.at > to) {
                    continue;
                }
                if !f.kind.is_empty() && !f.kind.split(',').any(|k| k == e.kind) {
                    continue;
                }
                if f.flagged == Some(true) && (e.flag.is_empty() || e.routine) {
                    continue;
                }
                if f.routine != Some(true) && e.routine {
                    continue;
                }
                if !q.is_empty() {
                    let hay = [&e.what, &e.from, &e.to, &e.how, &e.why, &e.who, &e.place, &e.detail, &e.source, &e.flag].map(|s| s.to_lowercase());
                    if !hay.iter().any(|h| h.contains(&q)) {
                        continue;
                    }
                }
                found.push(EventView { machine: m.id.clone(), machine_name: m.name.clone(), event: e.clone() });
            }
        }
        found.sort_by(|a, b| (b.event.at, &b.machine, b.event.seq).cmp(&(a.event.at, &a.machine, a.event.seq)));
        let more = found.len() > limit;
        found.truncate(limit);
        let next = more.then(|| found.last().map(|v| format!("{}:{}:{}", v.event.at, v.machine, v.event.seq))).flatten();
        Ok(Page { events: found, next })
    }

    /// Writes a look down: new events (each once, chained), and what changed in the lists.
    pub fn take(&self, id: &str, look: Look) -> WatchResult<Taken> {
        self.take_at(id, look, now_ms())
    }

    fn take_at(&self, id: &str, look: Look, now: u64) -> WatchResult<Taken> {
        let mut inner = self.lock()?;
        let at = inner.machines.iter().position(|m| m.id == id).ok_or("no such machine")?;

        // The lists, compared with the last look's.
        let items_file = self.items_file(id);
        let before: Option<Snapshot> = std::fs::read(&items_file).ok().and_then(|raw| serde_json::from_slice(&raw).ok());
        let first = before.is_none();
        let mut fresh: Vec<Event> = look.events;
        if let Some(before) = &before {
            if !look.items.is_empty() {
                let since = before.at;
                let logged: Vec<Event> = fresh.iter().filter(|e| e.at + DAY_MS >= since).cloned().collect();
                fresh.extend(compare(&before.items, &look.items, since, now, &logged));
            }
        }
        if !look.items.is_empty() {
            let snapshot = Snapshot { at: now, items: look.items };
            self.write_file(&items_file, &serde_json::to_vec(&snapshot).map_err(|e| e.to_string())?)?;
        }

        // Each event once, oldest first, chained to the one before.
        let kept = self.kept(&mut inner, id);
        for e in &mut fresh {
            e.id = event_id(e);
        }
        let mut seen_now = HashSet::new();
        fresh.retain(|e| !kept.ids.contains(&e.id) && seen_now.insert(e.id.clone()));
        fresh.sort_by_key(|e| (e.at, e.kind.clone(), e.what.clone()));
        let mut seq = kept.events.last().map_or(0, |e| e.seq);
        let mut prev = kept.events.last().map_or_else(|| GENESIS.to_string(), |e| e.hash.clone());
        let mut lines = String::new();
        let mut flagged = 0;
        for e in &mut fresh {
            analyze(e);
            seq += 1;
            e.seq = seq;
            e.seen = now;
            e.prev = prev.clone();
            e.hash = fingerprint(e);
            prev = e.hash.clone();
            if !e.flag.is_empty() && !e.routine {
                flagged += 1;
            }
            lines.push_str(&serde_json::to_string(e).map_err(|e| e.to_string())?);
            lines.push('\n');
        }
        let file = self.events_file(id);
        if !fresh.is_empty() {
            if let Some(dir) = file.parent() {
                std::fs::create_dir_all(dir).map_err(|e| format!("could not save on the box: {e}"))?;
            }
            let mut out = std::fs::OpenOptions::new().create(true).append(true).open(&file).map_err(|e| format!("could not save on the box: {e}"))?;
            out.write_all(lines.as_bytes()).map_err(|e| format!("could not save on the box: {e}"))?;
        }
        let added = fresh.len();
        for e in fresh {
            kept.ids.insert(e.id.clone());
            kept.events.push(e);
        }
        if kept.events.len() > MAX_EVENTS {
            let cut = kept.events.len() - MAX_EVENTS;
            kept.events.drain(..cut);
            kept.ids = kept.events.iter().map(|e| e.id.clone()).collect();
            let mut text = String::new();
            for e in &kept.events {
                text.push_str(&serde_json::to_string(e).map_err(|e| e.to_string())?);
                text.push('\n');
            }
            self.write_file(&file, text.as_bytes())?;
        }

        // What the machine says about itself.
        let mut machines = inner.machines.clone();
        let m = &mut machines[at];
        if !look.name.is_empty() && m.id == THIS_BOX {
            m.name = format!("This box ({})", look.name);
        } else if m.id != THIS_BOX && m.system.is_empty() && !look.name.is_empty() && m.name != look.name {
            m.notes = vec![format!("It calls itself {}.", look.name)];
        }
        m.system = look.system;
        m.account = look.account;
        m.last_look = now;
        m.last_problem.clear();
        m.notes.retain(|n| n.starts_with("It calls itself"));
        m.notes.extend(look.notes);
        self.save_machines(&machines)?;
        inner.machines = machines;
        Ok(Taken { added, flagged, next: now, first })
    }

    fn note_problem(&self, id: &str, problem: &str) {
        if let Ok(mut inner) = self.lock() {
            let mut machines = inner.machines.clone();
            if let Some(m) = machines.iter_mut().find(|m| m.id == id) {
                m.last_problem = problem.to_string();
                if self.save_machines(&machines).is_ok() {
                    inner.machines = machines;
                }
            }
        }
    }

    /// The box looks at itself. One look at a time; a second ask while one runs is told so.
    pub fn look_at_box(&self) -> WatchResult<Taken> {
        if self.looking.swap(true, Ordering::SeqCst) {
            return Err("a look is already running".into());
        }
        let since = self.lock().map(|i| i.machines.iter().find(|m| m.id == THIS_BOX).map_or(0, |m| m.last_look)).unwrap_or(0);
        let result = look_here(since).and_then(|text| self.take(THIS_BOX, parse(&text)));
        if let Err(problem) = &result {
            self.note_problem(THIS_BOX, problem);
        }
        self.looking.store(false, Ordering::SeqCst);
        result
    }

    pub fn is_looking(&self) -> bool {
        self.looking.load(Ordering::Relaxed)
    }

    pub fn add(&self, name: &str) -> WatchResult<Added> {
        let name = name.split_whitespace().collect::<Vec<_>>().join(" ");
        if name.is_empty() || name.chars().count() > MAX_NAME_LEN || name.chars().any(char::is_control) {
            return Err(format!("a machine needs a name of 1 to {MAX_NAME_LEN} letters"));
        }
        let mut inner = self.lock()?;
        if inner.machines.len() >= MAX_MACHINES {
            return Err(format!("a box watches at most {MAX_MACHINES} machines"));
        }
        if inner.machines.iter().any(|m| m.name.eq_ignore_ascii_case(&name)) {
            return Err("a machine already has that name".into());
        }
        let id = random_hex(ID_BYTES);
        let secret = random_hex(SECRET_BYTES);
        let stored = Stored { id: id.clone(), name, added: now_ms(), key_hash: hash_secret(&secret), ..Stored::default() };
        let mut machines = inner.machines.clone();
        machines.push(stored.clone());
        self.save_machines(&machines)?;
        inner.machines = machines;
        let machine = self.view(&mut inner, &stored, now_ms());
        Ok(Added { machine, key: format!("{id}.{secret}") })
    }

    /// Forgets a machine, its events and its lists. The box itself cannot be removed.
    pub fn remove(&self, id: &str) -> WatchResult<()> {
        if id == THIS_BOX {
            return Err("the box always watches itself".into());
        }
        let mut inner = self.lock()?;
        let machines: Vec<Stored> = inner.machines.iter().filter(|m| m.id != id).cloned().collect();
        if machines.len() == inner.machines.len() {
            return Err("no such machine".into());
        }
        self.save_machines(&machines)?;
        inner.machines = machines;
        inner.kept.remove(id);
        let _ = std::fs::remove_file(self.events_file(id));
        let _ = std::fs::remove_file(self.items_file(id));
        Ok(())
    }

    /// A new key for a machine; the old one stops working at once.
    pub fn rekey(&self, id: &str) -> WatchResult<String> {
        if id == THIS_BOX {
            return Err("the box needs no key".into());
        }
        let mut inner = self.lock()?;
        let mut machines = inner.machines.clone();
        let m = machines.iter_mut().find(|m| m.id == id).ok_or("no such machine")?;
        let secret = random_hex(SECRET_BYTES);
        m.key_hash = hash_secret(&secret);
        self.save_machines(&machines)?;
        inner.machines = machines;
        Ok(format!("{id}.{secret}"))
    }

    /// Which machine a key belongs to. Checked in constant time.
    fn machine_of(&self, key: &str) -> Result<String, Refused> {
        let (id, secret) = key.split_once('.').ok_or(Refused::Key)?;
        let inner = self.inner.lock().map_err(|_| Refused::Bad("Machines is unavailable".into()))?;
        let m = inner.machines.iter().find(|m| m.id == id && !m.key_hash.is_empty()).ok_or(Refused::Key)?;
        let matches: bool = hash_secret(secret).as_bytes().ct_eq(m.key_hash.as_bytes()).into();
        if matches { Ok(m.id.clone()) } else { Err(Refused::Key) }
    }

    /// A report from another machine: what its look printed. The key is checked before the
    /// body is read.
    pub fn report(&self, key: &str, body: &[u8]) -> Result<Taken, Refused> {
        self.report_at(key, body, now_ms())
    }

    fn report_at(&self, key: &str, body: &[u8], now: u64) -> Result<Taken, Refused> {
        let id = self.machine_of(key)?;
        {
            let mut inner = self.inner.lock().map_err(|_| Refused::Bad("Machines is unavailable".into()))?;
            let last = inner.reported.get(&id).copied().unwrap_or(0);
            if last > 0 && now.saturating_sub(last) < MIN_REPORT_GAP_MS {
                return Err(Refused::TooSoon);
            }
            inner.reported.insert(id.clone(), now);
        }
        let text = std::str::from_utf8(body).map_err(|_| Refused::Bad("a report is text".into()))?;
        let look = parse(text);
        if look.name.is_empty() {
            return Err(Refused::Bad("that is not a look from Castle".into()));
        }
        self.take_at(&id, look, now).map_err(Refused::Bad)
    }

    /// Re-reads a machine's events from disk and checks every link of the chain.
    pub fn verify(&self, id: &str) -> WatchResult<Verdict> {
        let inner = self.lock()?;
        if !inner.machines.iter().any(|m| m.id == id) {
            return Err("no such machine".into());
        }
        drop(inner);
        let text = std::fs::read_to_string(self.events_file(id)).unwrap_or_default();
        Ok(verify_text(&text))
    }
}

/// Checks a chain as written: each line's fingerprint, and that it follows the one before.
fn verify_text(text: &str) -> Verdict {
    let mut prev: Option<String> = None;
    let mut count = 0;
    for line in text.lines().filter(|l| !l.trim().is_empty()) {
        let Ok(e) = serde_json::from_str::<Event>(line) else {
            return Verdict { intact: false, events: count, head: prev.unwrap_or_default(), broken_at: Some(count as u64 + 1) };
        };
        let follows = prev.as_ref().is_none_or(|p| *p == e.prev);
        if !follows || fingerprint(&e) != e.hash {
            return Verdict { intact: false, events: count, head: prev.unwrap_or_default(), broken_at: Some(e.seq) };
        }
        prev = Some(e.hash.clone());
        count += 1;
    }
    Verdict { intact: true, events: count, head: prev.unwrap_or_else(|| GENESIS.into()), broken_at: None }
}

/// The matching events as one CSV or JSONL file.
pub fn export(page: &Page, format: &str) -> (String, &'static str) {
    if format == "jsonl" {
        let text = page.events.iter().filter_map(|e| serde_json::to_string(e).ok()).map(|l| l + "\n").collect();
        return (text, "application/x-ndjson");
    }
    let quote = |v: &str| {
        // A cell a spreadsheet would run as a formula is made plain text.
        let safe = if v.starts_with(['=', '+', '-', '@']) { format!("'{v}") } else { v.to_string() };
        if safe.contains([',', '"', '\n']) || safe != v { format!("\"{}\"", safe.replace('"', "\"\"")) } else { safe }
    };
    let iso = |ms: u64| {
        chrono::DateTime::from_timestamp_millis(ms as i64).map(|t| t.to_rfc3339()).unwrap_or_default()
    };
    let mut text = String::from("machine,seq,at,after,kind,source,what,from,to,how,why,who,where,detail,flag,routine,hash\n");
    for v in &page.events {
        let e = &v.event;
        let after = if e.after > 0 { iso(e.after) } else { String::new() };
        let row = [
            v.machine_name.clone(),
            e.seq.to_string(),
            iso(e.at),
            after,
            e.kind.clone(),
            e.source.clone(),
            e.what.clone(),
            e.from.clone(),
            e.to.clone(),
            e.how.clone(),
            e.why.clone(),
            e.who.clone(),
            e.place.clone(),
            e.detail.clone(),
            e.flag.clone(),
            e.routine.to_string(),
            e.hash.clone(),
        ];
        text.push_str(&row.iter().map(|c| quote(c)).collect::<Vec<_>>().join(","));
        text.push('\n');
    }
    (text, "text/csv")
}

// ---------------------------------------------------------------------------------------
// castled watch-report: another machine's side
// ---------------------------------------------------------------------------------------

/// `castled watch-report --box <address> [--since <ms>]`, with the machine's key in
/// CASTLE_WATCH_KEY (not on the command line, where other accounts could read it). Looks at
/// this machine, sends what it saw, and prints the box's answer ({ added, flagged, next })
/// for the Castle app to keep `next` for the next time.
pub fn report_command(args: impl Iterator<Item = String>) -> Result<(), String> {
    let mut address = String::new();
    let mut since = 0u64;
    let mut args = args;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--box" => address = value.trim_end_matches('/').to_string(),
            "--since" => since = value.parse().map_err(|_| "--since is a number of ms".to_string())?,
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    if address.is_empty() {
        return Err("usage: castled watch-report --box <address> [--since <ms>], with the key in CASTLE_WATCH_KEY".into());
    }
    let key = std::env::var("CASTLE_WATCH_KEY").map_err(|_| "CASTLE_WATCH_KEY holds this machine's key".to_string())?;
    let text = look_here(since)?;
    let answer = reqwest::blocking::Client::builder()
        .timeout(Duration::from_secs(120))
        .build()
        .map_err(|e| e.to_string())?
        .post(format!("{address}/api/v1/watch/report"))
        .header("Authorization", format!("Machine {}", key.trim()))
        .header("Content-Type", "text/plain; charset=utf-8")
        .body(text)
        .send()
        .map_err(|e| format!("the box could not be reached: {e}"))?;
    let status = answer.status();
    let body = answer.text().unwrap_or_default();
    if !status.is_success() {
        let words = serde_json::from_str::<serde_json::Value>(&body).ok().and_then(|v| v["error"].as_str().map(str::to_string)).unwrap_or(body);
        return Err(format!("the box said {status}: {words}"));
    }
    println!("{body}");
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-watch-{name}-{}", random_hex(4)));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    const CHROME: &str = "M\tDESKTOP-PC\tMicrosoft Windows 11 Pro 10.0.26100\tDESKTOP-PC\\someone\n\
E\t1796158268000\tupdate\tGoogle Updater\tGoogle Chrome\t158.0.8127.38\t158.0.8127.89\tGoogle Updater downloaded it from edgedl.me.gvt1.com and ran 158.0.8127.89_chrome_installer_uncompressed.exe --do-not-launch-chrome\tStarted by its own timer\tSYSTEM, as the Google Updater Windows service\tC:\\Program Files (x86)\\Google\\GoogleUpdater\\updater.log.old\tInstaller exit code 0\n\
E\t1796158268000\tupdate\tWindows Update\tSecurity Intelligence Update for Microsoft Defender Antivirus - KB2267602 (Version 1.463.572.0)\t\t\tWindows Update\t\tSYSTEM\t\t\n\
E\t2026-12-02 10:23:14\tinstall\tWindows Installer\tTailscale\t\t1.104.7\twinget\tSomeone ran winget\tDESKTOP-PC\\someone\tC:\\Users\\x\\AppData\\Local\\Temp\\WinGet\\tailscale.msi\t\n\
E\tnot a time\tinstall\tWindows Installer\tBroken\t\t1\t\t\t\t\t\n\
I\tprogram\tGoogle Chrome\tGoogle Chrome\t158.0.8127.89\tGoogle LLC\n\
I\tprogram\tTailscale\tTailscale\t1.104.7\tTailscale Inc.\n\
I\tservice\tTailscale\tTailscale\tAuto as LocalSystem: \"C:\\Program Files\\Tailscale\\tailscaled.exe\"\t\n\
N\tThe Security log needs an administrator.\n";

    #[test]
    fn a_look_is_read_row_by_row() {
        let look = parse(CHROME);
        assert_eq!(look.name, "DESKTOP-PC");
        assert_eq!(look.events.len(), 3, "the row with no time is skipped");
        assert_eq!(look.events[0].what, "Google Chrome");
        assert_eq!(look.events[0].from, "158.0.8127.38");
        assert_eq!(look.items.len(), 3);
        assert_eq!(look.notes, ["The Security log needs an administrator."]);
        assert!(look.events[2].at > 1_700_000_000_000, "a local timestamp is read");
    }

    #[test]
    fn times_in_every_logs_words() {
        assert_eq!(parse_time("1796158268000"), Some(1_796_158_268_000));
        assert_eq!(parse_time("2026-11-30T18:01:05-0600"), Some(1_796_083_265_000));
        assert_eq!(parse_time("2026-11-30T18:01:05-06:00"), Some(1_796_083_265_000));
        assert_eq!(parse_time("2026-12-01T00:01:05+00:00"), Some(1_796_083_265_000));
        assert!(parse_time("2026-12-01 10:00:00").is_some());
        assert_eq!(parse_time("yesterday"), None);
    }

    #[test]
    fn the_box_keeps_each_event_once_chained_and_judged() {
        let dir = temp_dir("chain");
        let watch = Watch::open(dir.clone());
        let taken = watch.take_at(THIS_BOX, parse(CHROME), 1_796_200_000_000).unwrap();
        assert!(taken.first);
        assert_eq!(taken.added, 3);
        let again = watch.take_at(THIS_BOX, parse(CHROME), 1_796_200_100_000).unwrap();
        assert_eq!(again.added, 0, "the same events read again are not kept twice");

        let page = watch.events(&Filter { routine: Some(true), ..Filter::default() }).unwrap();
        assert_eq!(page.events.len(), 3);
        let chrome = page.events.iter().find(|v| v.event.what == "Google Chrome").unwrap();
        assert_eq!(chrome.event.flag, "Changed by a background updater, without asking anyone.");
        let defender = page.events.iter().find(|v| v.event.source == "Windows Update").unwrap();
        assert!(defender.event.routine);
        assert_eq!(watch.events(&Filter::default()).unwrap().events.len(), 2, "routine events are hidden unless asked for");

        let verdict = watch.verify(THIS_BOX).unwrap();
        assert!(verdict.intact);
        assert_eq!(verdict.events, 3);

        // Change one line on disk: the chain says where.
        let file = dir.join("events").join("box.jsonl");
        let text = std::fs::read_to_string(&file).unwrap().replacen("Tailscale", "Tailscalf", 1);
        std::fs::write(&file, text).unwrap();
        let broken = Watch::open(dir.clone()).verify(THIS_BOX).unwrap();
        assert!(!broken.intact);
        assert!(broken.broken_at.is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_lists_are_compared_with_the_last_look() {
        let dir = temp_dir("lists");
        let watch = Watch::open(dir.clone());
        watch.take_at(THIS_BOX, parse(CHROME), 1_796_200_000_000).unwrap();
        // Later: Chrome updated with nothing logging it, a startup entry appeared, Tailscale went.
        let later = "M\tDESKTOP-PC\tWindows\tsomeone\n\
I\tprogram\tGoogle Chrome\tGoogle Chrome\t159.0.1.1\tGoogle LLC\n\
I\tservice\tTailscale\tTailscale\tAuto as LocalSystem: \"C:\\Program Files\\Tailscale\\tailscaled.exe\"\t\n\
I\tstartup\tHKCU\\Run\\Updater\tUpdater (HKCU\\Run)\tC:\\Users\\x\\AppData\\Roaming\\u.exe\t\n";
        let taken = watch.take_at(THIS_BOX, parse(later), 1_796_300_000_000).unwrap();
        assert!(!taken.first);
        assert_eq!(taken.added, 3);
        let page = watch.events(&Filter { kind: "update,remove,startup".into(), ..Filter::default() }).unwrap();
        let chrome = page.events.iter().find(|v| v.event.kind == "update").unwrap();
        assert_eq!((chrome.event.from.as_str(), chrome.event.to.as_str()), ("158.0.8127.89", "159.0.1.1"));
        assert_eq!(chrome.event.after, 1_796_200_000_000, "timed between the two looks");
        let gone = page.events.iter().find(|v| v.event.kind == "remove").unwrap();
        assert_eq!(gone.event.what, "Tailscale");
        let startup = page.events.iter().find(|v| v.event.kind == "startup").unwrap();
        assert_eq!(startup.event.flag, "Now starts by itself when someone signs in.");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn remote_control_and_new_services_are_worth_a_look() {
        let judged = |kind: &str, source: &str, what: &str, how: &str| {
            let mut e = Event { kind: kind.into(), source: source.into(), what: what.into(), how: how.into(), to: "1".into(), ..Event::default() };
            analyze(&mut e);
            e.flag
        };
        assert!(judged("install", "Windows Installer", "Chrome Remote Desktop Host", "").starts_with("Remote-control software"));
        assert!(judged("service", "Service Control Manager", "AnyDesk", "auto start").starts_with("Remote-control software"));
        assert_eq!(judged("service", "Service Control Manager", "Print helper", "demand start, runs as LocalSystem"), "A new service.");
        assert_eq!(judged("install", "Windows Installer", "7-Zip", ""), "");
    }

    #[test]
    fn a_logged_update_is_not_told_twice_by_the_lists() {
        let before = BTreeMap::from([("program\tGoogle Chrome".to_string(), Item { label: "Google Chrome".into(), value: "158.0.8127.38".into(), detail: String::new() })]);
        let after = BTreeMap::from([("program\tGoogle Chrome".to_string(), Item { label: "Google Chrome".into(), value: "158.0.8127.89".into(), detail: String::new() })]);
        let logged = parse(CHROME).events;
        assert!(compare(&before, &after, 1, 2, &logged).is_empty());
        assert_eq!(compare(&before, &after, 1, 2, &[]).len(), 1);
    }

    #[test]
    fn another_machine_reports_with_its_own_key_only() {
        let dir = temp_dir("keys");
        let watch = Watch::open(dir.clone());
        let added = watch.add("Laptop").unwrap();
        assert!(watch.add("laptop").is_err(), "names are unique");
        assert_eq!(watch.report_at("nope.nope", CHROME.as_bytes(), 1), Err(Refused::Key));
        let wrong = format!("{}.{}", added.machine.id, "0".repeat(48));
        assert_eq!(watch.report_at(&wrong, CHROME.as_bytes(), 1), Err(Refused::Key));
        assert!(matches!(watch.report_at("box.", CHROME.as_bytes(), 1), Err(Refused::Key)), "the box has no key to guess");
        let taken = watch.report_at(&added.key, CHROME.as_bytes(), 1_796_200_000_000).unwrap();
        assert_eq!(taken.added, 3);
        assert_eq!(watch.report_at(&added.key, CHROME.as_bytes(), 1_796_200_000_001).unwrap_err(), Refused::TooSoon);
        assert!(matches!(watch.report_at(&added.key, b"hello", 1_796_300_000_000), Err(Refused::Bad(_))));

        let new_key = watch.rekey(&added.machine.id).unwrap();
        assert_eq!(watch.report_at(&added.key, CHROME.as_bytes(), 1_796_400_000_000), Err(Refused::Key), "the old key stops at once");
        assert!(watch.report_at(&new_key, CHROME.as_bytes(), 1_796_400_000_000).is_ok());

        let overview = watch.overview().unwrap();
        assert_eq!(overview.machines.len(), 2);
        let laptop = overview.machines.iter().find(|m| m.id == added.machine.id).unwrap();
        assert_eq!(laptop.events, 3);
        assert_eq!(laptop.notes, ["It calls itself DESKTOP-PC.", "The Security log needs an administrator."]);
        assert!(watch.remove(THIS_BOX).is_err());
        watch.remove(&added.machine.id).unwrap();
        assert_eq!(watch.overview().unwrap().machines.len(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pages_follow_the_cursor() {
        let dir = temp_dir("pages");
        let watch = Watch::open(dir.clone());
        let mut text = String::from("M\tbox\tLinux\troot\n");
        for i in 0..25 {
            text.push_str(&format!("E\t{}\tinstall\tpacman\tpkg{i}\t\t1.{i}\tpacman\t\troot\t\t\n", 1_796_000_000_000u64 + i * 1000));
        }
        watch.take_at(THIS_BOX, parse(&text), 1_796_200_000_000).unwrap();
        let first = watch.events(&Filter { limit: Some(10), ..Filter::default() }).unwrap();
        assert_eq!(first.events[0].event.what, "pkg24");
        let second = watch.events(&Filter { limit: Some(10), before: first.next.clone().unwrap(), ..Filter::default() }).unwrap();
        assert_eq!(second.events[0].event.what, "pkg14");
        let third = watch.events(&Filter { limit: Some(10), before: second.next.unwrap(), ..Filter::default() }).unwrap();
        assert_eq!(third.events.len(), 5);
        assert!(third.next.is_none());
        let found = watch.events(&Filter { q: "PKG7".into(), ..Filter::default() }).unwrap();
        assert_eq!(found.events.len(), 1);
        let (csv, _) = export(&first, "csv");
        assert!(csv.starts_with("machine,seq,at"));
        assert_eq!(csv.lines().count(), 11);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_scripts_only_read() {
        for verb in ["Remove-Item", "Set-Item", "New-Item", "Stop-", "Start-Process", "Uninstall-", "msiexec /", "Set-Content", "Out-File", "Invoke-Expression", "Invoke-WebRequest"] {
            assert!(!WINDOWS_SCRIPT.contains(verb), "windows.ps1 must only read, but has {verb}");
        }
        for verb in [" rm ", "\nrm ", " mv ", "systemctl start", "systemctl stop", "systemctl enable", "pacman -S", "pacman -R", "apt-get", "> /"] {
            assert!(!LINUX_SCRIPT.contains(verb), "linux.sh must only read, but has {verb:?}");
        }
        assert!(LINUX_SCRIPT.starts_with("#!/usr/bin/env bash"));
    }

    #[cfg(any(windows, target_os = "linux"))]
    #[test]
    #[ignore = "reads this machine's real logs; run with --ignored"]
    fn this_machine_can_be_looked_at() {
        let text = look_here(0).unwrap();
        let look = parse(&text);
        assert!(!look.name.is_empty());
        assert!(!look.items.is_empty());
        eprintln!("{} events, {} list entries, notes {:?}", look.events.len(), look.items.len(), look.notes);
    }
}

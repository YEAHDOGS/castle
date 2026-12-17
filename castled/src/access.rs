//! Castle access log: one entry for every call the box answers under /api/v1, and the box's
//! own sign-ins (SSH, sudo, su, console) read from the system journal.
//!
//! What is written for each call: when, the method and path, the query with every secret in
//! it hidden, the answer's status, how long the box took to start answering, the size when it
//! is known, where the call came from, the browser or app that made it, and who it was (the
//! box token, a device's session, a ticket, or nobody) with the device and the person when
//! the box knows them. What is never written: the Authorization header, cookies, passwords,
//! request bodies, or the secret part of a session. Ticket and token values are replaced by
//! a short fingerprint (`~` and ten characters of their SHA-256), so one ticket used ten
//! times can be followed without the log holding the ticket. A member's calls keep the names
//! of their query fields but not the values: names in someone's private space are not for the
//! admin's log, the same rule the activity record follows.
//!
//! Where a call came from. The box is published by `tailscale serve`, which hands calls on
//! from 127.0.0.1, so the address the box sees is always loopback there. Only then are the
//! proxy's headers believed: the last hop of X-Forwarded-For, and Tailscale-User-Login and
//! Tailscale-User-Name. A call straight from another machine is shown by its own address and
//! its headers are ignored, since anyone can write them. A phone reaching the box through an
//! SSH port-forward looks like this computer, with no headers.
//!
//! How it is kept. A call adds its entry to a list in memory and goes on; nothing on the
//! request's path touches the disk. A background task writes the list every 30 seconds, and
//! only when there is something in it, so an idle box writes nothing. Identical successful
//! reads within one batch (the app polling) become one entry with a count. Entries go into
//! one JSONL file per day (UTC) under the box's private security folder, and each carries
//! the SHA-256 of the one before it across days, like the activity record (security.rs), so
//! changing or removing an entry breaks every hash after it. A day's file stops growing at
//! 48 MB and the whole log at 512 MB; past that, a batch writes one line saying how many
//! calls were not written. Files older than 90 days are deleted, oldest first when the size
//! limit is reached; the last hash of a deleted file is kept in `pruned.json` so the chain
//! still checks across the cut.
//!
//! What it does not protect against: someone with the disk rewriting every file, or cutting
//! entries off the end (the newest hash would have to be held elsewhere, which is not built);
//! a crash losing the last batch (up to 30 seconds); a program running on the box itself
//! forging the proxy's headers; and a flood beyond 20,000 calls in one batch, which is
//! counted but not itemised. Times are the box's clock.

use std::{
    collections::{HashMap, HashSet},
    io::Write,
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    process::{Command, Stdio},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Json,
    body::{Body, HttpBody},
    extract::{ConnectInfo, Query, Request, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    middleware::Next,
    response::{IntoResponse, Response},
};
use crate::breaks;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const API_PREFIX: &str = "/api/v1";
const FILE_PREFIX: &str = "access-";
const FILE_SUFFIX: &str = ".jsonl";
const PRUNED_FILE: &str = "pruned.json";
const ADDRESSES_FILE: &str = "addresses.json";
const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
/// How often the background task writes what has gathered. Nothing is written when nothing came.
const FLUSH_EVERY: Duration = Duration::from_secs(30);
/// This many entries waiting wakes the writer early.
const FLUSH_AT: usize = 2_000;
/// Past this many waiting, calls are counted but not itemised until the next write.
const MAX_PENDING: usize = 20_000;
/// How far back a waiting entry is compared with a new one, to fold repeats into a count.
const FOLD_LOOKBACK: usize = 64;
const RETAIN_DAYS: i64 = 90;
const MAX_DAY_BYTES: u64 = 48 * 1024 * 1024;
const MAX_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_PATH_CHARS: usize = 200;
const MAX_QUERY_CHARS: usize = 300;
const MAX_AGENT_CHARS: usize = 160;
const MAX_FIELD_CHARS: usize = 120;
const SESSION_SHOWN: usize = 8;
const FINGERPRINT_CHARS: usize = 10;
/// Addresses remembered with when they were first and last seen.
const MAX_ADDRESSES: usize = 5_000;
const DEFAULT_PAGE: usize = 200;
const MAX_PAGE: usize = 1_000;
const MAX_EXPORT: usize = 500_000;
const DEFAULT_HOURS: u64 = 24;
const MAX_HOURS: u64 = 31 * 24;
const TOP_SHOWN: usize = 12;
const HOUR_MS: u64 = 60 * 60 * 1000;
const DAY_MS: u64 = 24 * HOUR_MS;
const EXPORT_CHUNK: usize = 64 * 1024;
/// A query field whose name contains one of these has its value replaced by a fingerprint.
const SECRET_KEYS: [&str; 8] = ["token", "ticket", "key", "secret", "auth", "code", "session", "sig"];
/// These are hidden outright: a fingerprint of a guessable password could be tested offline.
const HIDDEN_KEYS: [&str; 3] = ["pass", "pwd", "recovery"];
/// Routes whose second path segment is the ticket itself.
const TICKET_ROUTES: [&str; 3] = ["download", "share", "media"];
/// Routes that answer to a device's own key (a radar node, a script run).
const KEY_ROUTES: [&str; 2] = ["/presence/report", "/clones/report"];

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn sha256_hex(text: &str) -> String {
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// One line, no control characters, at most `max` characters.
fn clip(text: &str, max: usize) -> String {
    text.chars().filter(|c| !c.is_control()).take(max).collect()
}

/// "2026-11-30" for a time in ms, by UTC.
fn day_of(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64).unwrap_or_default().format("%Y-%m-%d").to_string()
}

fn one() -> u32 {
    1
}

fn is_one(n: &u32) -> bool {
    *n == 1
}

fn is_zero(n: &u64) -> bool {
    *n == 0
}

// ---------------------------------------------------------------------------------------
// Entries
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Default)]
#[serde(rename_all = "camelCase")]
pub struct Entry {
    pub seq: u64,
    /// Milliseconds since 1970, by the box's clock. For a folded entry, the first call.
    pub at: u64,
    /// Identical successful reads folded into this one entry.
    #[serde(default = "one", skip_serializing_if = "is_one")]
    pub count: u32,
    /// The last of the folded calls.
    #[serde(default, skip_serializing_if = "is_zero")]
    pub last: u64,
    pub method: String,
    pub path: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub query: String,
    pub status: u16,
    /// Until the answer began; a long download keeps going after this.
    pub ms: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub bytes: Option<u64>,
    /// The address that connected to the box.
    pub peer: String,
    /// The client behind the proxy (X-Forwarded-For), believed only from a loopback peer.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub client: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tailnet_login: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub tailnet_name: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub agent: String,
    /// token (the box token), session, ticket, key, or none.
    pub caller: String,
    /// The first characters of the session's id (not its secret).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub session: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub person: String,
    /// Set on the box's own lines, such as "calls not written".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub note: String,
    pub prev: String,
    pub hash: String,
}

impl Entry {
    /// The SHA-256 of the entry as written, with its own hash left empty.
    fn digest(&self) -> String {
        let bare = Entry { hash: String::new(), ..self.clone() };
        sha256_hex(&serde_json::to_string(&bare).unwrap_or_default())
    }

    /// Where it came from, as one address: the client behind the proxy, or the peer.
    pub fn address(&self) -> &str {
        if self.client.is_empty() { &self.peer } else { &self.client }
    }

    fn denied(&self) -> bool {
        matches!(self.status, 401 | 403)
    }

    /// Two successful reads that differ only in time fold into one entry. So do the posts
    /// that carry typing to the box's terminal or screen (relay.rs): one each few keys. And
    /// the taps and typing sent to a docked phone (docked.rs) or a clone, one a touch, and
    /// the buttons of a game played on the castle (arcade_stream.rs).
    fn folds_with(&self, other: &Entry) -> bool {
        (self.method == "GET" || self.path.ends_with("/host/relay/in") || self.path.ends_with(crate::arcade_stream::INPUT) || self.path.ends_with("/docked/input") || self.path.ends_with("/clones/input"))
            && self.status < 400
            && self.note.is_empty()
            && (&self.method, &self.path, &self.query, self.status, &self.peer, &self.client, &self.tailnet_login, &self.agent, &self.caller, &self.session, &self.person)
                == (&other.method, &other.path, &other.query, other.status, &other.peer, &other.client, &other.tailnet_login, &other.agent, &other.caller, &other.session, &other.person)
    }
}

/// A line the box writes about its own log, such as calls it could not itemise.
fn box_note(note: String) -> Entry {
    Entry { at: now_ms(), count: 1, caller: "none".into(), note, ..Entry::default() }
}

// ---------------------------------------------------------------------------------------
// Redaction
// ---------------------------------------------------------------------------------------

/// Strips `/api/v1` or a door prefix `/{castle}/api/v1` from a request URI path.
/// Returns `None` for non-API paths (pages, app proxies, static assets).
pub fn strip_api_prefix(raw: &str) -> Option<&str> {
    if let Some(rest) = raw.strip_prefix(API_PREFIX).filter(|p| p.is_empty() || p.starts_with('/')) {
        return Some(rest);
    }
    let after_slash = raw.strip_prefix('/')?;
    let (castle, _) = after_slash.split_once('/')?;
    if castle.is_empty() {
        return None;
    }
    let tail = &after_slash[castle.len()..];
    tail.strip_prefix(API_PREFIX).filter(|p| p.is_empty() || p.starts_with('/'))
}

/// Whether a call (its path without `/api/v1` or `/{castle}/api/v1`, or with the prefix
/// still attached) targets Castle Lock: its query values and response byte count are never
/// recorded.
pub fn is_lock(path: &str) -> bool {
    let p = strip_api_prefix(path).unwrap_or(path);
    p.eq_ignore_ascii_case("/lock") || (p.len() > 6 && p[..6].eq_ignore_ascii_case("/lock/"))
}

/// Whether `path` (stripped of its API prefix) is a file-read endpoint whose response byte
/// count must be suppressed for member/private reads.
fn is_file_read_route(path: &str) -> bool {
    path == "/file"
        || path.starts_with("/file/")
        || path == "/thumb"
        || path.starts_with("/thumb/")
        || path == "/download"
        || path.starts_with("/download/")
}

fn hex_val(b: u8) -> Option<u8> {
    match b {
        b'0'..=b'9' => Some(b - b'0'),
        b'a'..=b'f' => Some(b - b'a' + 10),
        b'A'..=b'F' => Some(b - b'A' + 10),
        _ => None,
    }
}

fn percent_decode_lossy(input: &str) -> String {
    let bytes = input.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%'
            && i + 2 < bytes.len()
            && let (Some(hi), Some(lo)) = (hex_val(bytes[i + 1]), hex_val(bytes[i + 2]))
        {
            out.push((hi << 4) | lo);
            i += 3;
            continue;
        }
        out.push(if bytes[i] == b'+' { b' ' } else { bytes[i] });
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// Whether a query string references a private space (`People/<id>`, `user/<id>`,
/// `Castle/user/<id>`) or Castle Lock (`.castle/lock`), raw or percent-encoded.
pub fn targets_private_space(query: &str) -> bool {
    for field in query.split('&').filter(|f| !f.is_empty()) {
        let Some((_, raw_val)) = field.split_once('=') else { continue };
        if raw_val.is_empty() {
            continue;
        }
        let decoded = percent_decode_lossy(raw_val).replace('\\', "/");
        let segs: Vec<&str> = decoded.split('/').filter(|s| !s.is_empty()).collect();
        for (i, seg) in segs.iter().enumerate() {
            if seg.eq_ignore_ascii_case("people") && segs.get(i + 1).is_some() {
                return true;
            }
            if seg.eq_ignore_ascii_case("user")
                && (i == 0 || !segs[i - 1].eq_ignore_ascii_case("run"))
                && segs.get(i + 1).is_some()
            {
                return true;
            }
            if seg.eq_ignore_ascii_case(".castle") && segs.get(i + 1).is_some_and(|s| s.eq_ignore_ascii_case("lock")) {
                return true;
            }
        }
    }
    false
}

/// "~" and the first characters of the value's SHA-256: the same value gives the same mark.
pub fn fingerprint(value: &str) -> String {
    format!("~{}", &sha256_hex(value)[..FINGERPRINT_CHARS])
}

/// The path with any ticket in it replaced by its fingerprint.
pub fn redact_path(path: &str) -> String {
    let mut parts: Vec<String> = path.split('/').map(str::to_string).collect();
    if parts.len() > 2 && TICKET_ROUTES.contains(&parts[1].as_str()) && !parts[2].is_empty() && !(parts[1] == "share" && parts[2] == "end") {
        parts[2] = fingerprint(&parts[2]);
    }
    clip(&parts.join("/"), MAX_PATH_CHARS)
}

/// The query with secrets hidden. For a member, Lock/Wallet calls, or any request targeting
/// `People/<id>` or `user/<id>` (regardless of caller role), only the names of the fields are kept.
pub fn redact_query(query: &str, member: bool) -> String {
    let hide_all = member || targets_private_space(query);
    let fields: Vec<String> = query
        .split('&')
        .filter(|field| !field.is_empty())
        .map(|field| {
            let (key, value) = field.split_once('=').unwrap_or((field, ""));
            let lower = key.to_ascii_lowercase();
            if value.is_empty() {
                key.to_string()
            } else if hide_all {
                format!("{key}=…")
            } else if HIDDEN_KEYS.iter().any(|k| lower.contains(k)) {
                format!("{key}=[hidden]")
            } else if SECRET_KEYS.iter().any(|k| lower.contains(k)) {
                format!("{key}={}", fingerprint(value))
            } else {
                field.to_string()
            }
        })
        .collect();
    clip(&fields.join("&"), MAX_QUERY_CHARS)
}

/// Who a call was from when the token check did not say: a ticket, a device key, or nobody.
fn caller_by_path(path: &str) -> &'static str {
    let first = path.split('/').nth(1).unwrap_or("");
    if KEY_ROUTES.contains(&path) {
        "key"
    } else if TICKET_ROUTES.contains(&first) && path.split('/').nth(2).is_some_and(|s| !s.is_empty() && s != "end") {
        "ticket"
    } else {
        "none"
    }
}

// ---------------------------------------------------------------------------------------
// Who the token check found: filled in by main.rs's checked_call, read here afterwards
// ---------------------------------------------------------------------------------------

#[derive(Clone, Default, Debug)]
pub struct Seen {
    /// "token" or "session".
    pub caller: &'static str,
    pub session: String,
    pub device: String,
    pub person: String,
    /// A member, not an admin: their query values are not kept.
    pub member: bool,
}

/// Put on every /api/v1 request; the token check writes who it found into it.
#[derive(Clone, Default)]
pub struct Note(Arc<Mutex<Seen>>);

impl Note {
    pub fn set(&self, caller: &'static str, session: &str, device: &str, person: &str, member: bool) {
        if let Ok(mut seen) = self.0.lock() {
            *seen = Seen { caller, session: session.chars().take(SESSION_SHOWN).collect(), device: clip(device, MAX_FIELD_CHARS), person: clip(person, MAX_FIELD_CHARS), member };
        }
    }

    fn take(&self) -> Seen {
        self.0.lock().map(|seen| seen.clone()).unwrap_or_default()
    }
}

fn header_text(headers: &HeaderMap, name: &str, max: usize) -> String {
    headers.get(name).map(|v| clip(String::from_utf8_lossy(v.as_bytes()).trim(), max)).unwrap_or_default()
}

/// The peer's address, and the proxy's word on who is behind it when the peer is this computer.
fn origin(peer: Option<IpAddr>, headers: &HeaderMap) -> (String, String, String, String) {
    let Some(peer) = peer.map(|ip| ip.to_canonical()) else { return Default::default() };
    if !peer.is_loopback() {
        return (peer.to_string(), String::new(), String::new(), String::new());
    }
    // The last hop is the one the proxy on this computer added; earlier ones are the client's word.
    let forwarded = header_text(headers, "x-forwarded-for", 512);
    let client = forwarded.rsplit(',').next().map(|hop| clip(hop.trim(), 64)).unwrap_or_default();
    (peer.to_string(), client, header_text(headers, "tailscale-user-login", MAX_FIELD_CHARS), header_text(headers, "tailscale-user-name", MAX_FIELD_CHARS))
}

/// The middleware: around every request, so it sees the final status, and only `/api/v1`
/// and door `/{castle}/api/v1` calls are written.
pub async fn watch(State(log): State<Arc<Access>>, mut req: Request, next: Next) -> Response {
    let Some(path) = strip_api_prefix(req.uri().path()).map(str::to_string) else {
        return next.run(req).await;
    };
    let started = Instant::now();
    let at = now_ms();
    let note = Note::default();
    req.extensions_mut().insert(note.clone());
    let method = req.method().as_str().to_string();
    let query = req.uri().query().unwrap_or("").to_string();
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip());
    let (peer, client, tailnet_login, tailnet_name) = origin(peer, req.headers());
    let agent = header_text(req.headers(), header::USER_AGENT.as_str(), MAX_AGENT_CHARS);
    let res = next.run(req).await;
    let raw_bytes = res.body().size_hint().exact().or_else(|| res.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse().ok()));
    let seen = note.take();
    let lock = is_lock(&path);
    let private_target = targets_private_space(&query);
    let suppress_bytes = lock || ((seen.member || private_target || path.starts_with("/download/")) && is_file_read_route(&path));
    let bytes = if suppress_bytes { None } else { raw_bytes };
    log.record(Entry {
        at,
        count: 1,
        // Wallet, Lock, member calls, and any call targeting People/<id> or user/<id>
        // keep only their query field names, whoever made them.
        query: redact_query(&query, seen.member || crate::wallet::is_wallet(&path) || lock || private_target),
        status: res.status().as_u16(),
        ms: started.elapsed().as_millis().min(u32::MAX as u128) as u32,
        bytes,
        caller: if seen.caller.is_empty() { caller_by_path(&path).to_string() } else { seen.caller.to_string() },
        // Which of Lock's calls it was is not for the log, nor is the ticket in a link of its.
        path: if lock { "/lock".into() } else { redact_path(&path) },
        method,
        peer,
        client,
        tailnet_login,
        tailnet_name,
        agent,
        session: seen.session,
        device: seen.device,
        person: seen.person,
        ..Entry::default()
    });
    res
}

// ---------------------------------------------------------------------------------------
// The log
// ---------------------------------------------------------------------------------------

#[derive(Default)]
struct Pending {
    entries: Vec<Entry>,
    /// Calls not itemised because too many were waiting.
    dropped: u64,
}

#[derive(Serialize, Deserialize, Clone, Default)]
struct Pruned {
    seq: u64,
    hash: String,
    /// The newest file deleted.
    file: String,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase")]
struct Sighting {
    first: u64,
    last: u64,
    count: u64,
}

struct Disk {
    seq: u64,
    head: String,
    /// The day of `day_bytes`, "" until the first write.
    day: String,
    day_bytes: u64,
    total_bytes: u64,
    /// The day the old files were last cleared out.
    pruned_on: String,
    addresses: HashMap<String, Sighting>,
    addresses_changed: bool,
    /// Calls that could not be written (the log's drive gone, say), from when to when, and why.
    /// The chain is not moved on for them; a note says so once writing works again.
    lost: u64,
    lost_from: u64,
    lost_to: u64,
    lost_why: String,
}

/// One sealed line waiting to be appended, with the chain as it was before it.
struct Sealed {
    day: String,
    text: String,
    seq_before: u64,
    head_before: String,
    /// The calls it stands for (0 for a note).
    calls: u64,
    at: u64,
}

pub struct Access {
    dir: PathBuf,
    pending: Mutex<Pending>,
    disk: Mutex<Disk>,
    wake: tokio::sync::Notify,
}

fn file_day(name: &str) -> Option<&str> {
    name.strip_prefix(FILE_PREFIX)?.strip_suffix(FILE_SUFFIX).filter(|d| d.len() == 10)
}

/// The day files, oldest first.
fn day_files(dir: &Path) -> Vec<(String, PathBuf)> {
    let mut files: Vec<(String, PathBuf)> = std::fs::read_dir(dir)
        .into_iter()
        .flatten()
        .flatten()
        .filter_map(|e| {
            let name = e.file_name().to_string_lossy().to_string();
            file_day(&name).map(|day| (day.to_string(), e.path()))
        })
        .collect();
    files.sort();
    files
}

fn read_lines(file: &Path) -> Vec<Result<Entry, ()>> {
    let Ok(text) = std::fs::read_to_string(file) else { return Vec::new() };
    text.lines().filter(|line| !line.trim().is_empty()).map(|line| serde_json::from_str(line).map_err(|_| ())).collect()
}

fn read_pruned(dir: &Path) -> Option<Pruned> {
    serde_json::from_str(&std::fs::read_to_string(dir.join(PRUNED_FILE)).ok()?).ok()
}

/// Writes a small file whole or not at all.
fn write_whole(file: &Path, text: &str) -> std::io::Result<()> {
    let temp = file.with_extension("tmp");
    std::fs::write(&temp, text)?;
    std::fs::rename(&temp, file)
}

impl Access {
    /// `dir` is the access log's own folder inside the box's private security folder.
    pub fn open(dir: PathBuf) -> std::io::Result<Self> {
        std::fs::create_dir_all(&dir)?;
        let files = day_files(&dir);
        let total_bytes = files.iter().filter_map(|(_, f)| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
        // New entries continue from the last readable one, so a damaged file keeps logging;
        // `verify` still reports where it broke.
        let last = files.iter().rev().find_map(|(_, f)| read_lines(f).into_iter().rev().find_map(Result::ok));
        let (seq, head) = match (last, read_pruned(&dir)) {
            (Some(e), _) => (e.seq, e.hash),
            (None, Some(p)) => (p.seq, p.hash),
            (None, None) => (0, GENESIS.to_string()),
        };
        let addresses = std::fs::read_to_string(dir.join(ADDRESSES_FILE)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let disk = Disk { seq, head, day: String::new(), day_bytes: 0, total_bytes, pruned_on: String::new(), addresses, addresses_changed: false, lost: 0, lost_from: 0, lost_to: 0, lost_why: String::new() };
        let access = Self { dir, pending: Mutex::default(), disk: Mutex::new(disk), wake: tokio::sync::Notify::new() };
        if let Ok(mut disk) = access.disk.lock() {
            access.prune(&mut disk, now_ms());
        }
        Ok(access)
    }

    /// Writes what has gathered every FLUSH_EVERY, or sooner when a lot is waiting.
    pub fn spawn_writer(self: &Arc<Self>) {
        let access = self.clone();
        tokio::spawn(async move {
            loop {
                tokio::select! {
                    _ = tokio::time::sleep(FLUSH_EVERY) => {}
                    _ = access.wake.notified() => {}
                }
                if access.waiting() {
                    let writer = access.clone();
                    let _ = tokio::task::spawn_blocking(move || writer.flush()).await;
                }
            }
        });
    }

    fn waiting(&self) -> bool {
        self.pending.lock().is_ok_and(|p| !p.entries.is_empty() || p.dropped > 0)
    }

    /// Adds one call. Never touches the disk: the writer does that later.
    pub fn record(&self, entry: Entry) {
        let Ok(mut pending) = self.pending.lock() else { return };
        let start = pending.entries.len().saturating_sub(FOLD_LOOKBACK);
        if let Some(same) = pending.entries[start..].iter_mut().rev().find(|e| e.folds_with(&entry)) {
            same.count = same.count.saturating_add(1);
            same.last = entry.at;
            same.ms = same.ms.max(entry.ms);
            same.bytes = match (same.bytes, entry.bytes) {
                (Some(a), Some(b)) => Some(a.saturating_add(b)),
                (a, b) => a.or(b),
            };
            return;
        }
        if pending.entries.len() >= MAX_PENDING {
            pending.dropped += 1;
            return;
        }
        pending.entries.push(entry);
        if pending.entries.len() >= FLUSH_AT {
            self.wake.notify_one();
        }
    }

    /// Writes everything waiting. Also run before reading, so a read sees the newest calls.
    pub fn flush(&self) {
        let Ok(mut disk) = self.disk.lock() else { return };
        // Taken under the disk's lock, so two writes cannot put batches out of order.
        let (batch, dropped) = match self.pending.lock() {
            Ok(mut p) => (std::mem::take(&mut p.entries), std::mem::take(&mut p.dropped)),
            Err(_) => return,
        };
        if batch.is_empty() && dropped == 0 && disk.lost == 0 {
            return;
        }
        let now = now_ms();
        let mut lines: Vec<Sealed> = Vec::with_capacity(batch.len() + 3);
        let mut unwritten = 0u64;
        let seal = |disk: &mut Disk, mut entry: Entry, lines: &mut Vec<Sealed>, calls: u64| {
            let (seq_before, head_before) = (disk.seq, disk.head.clone());
            entry.seq = disk.seq + 1;
            entry.prev = disk.head.clone();
            entry.hash = entry.digest();
            let Ok(text) = serde_json::to_string(&entry) else { return };
            disk.seq = entry.seq;
            disk.head = entry.hash.clone();
            lines.push(Sealed { day: day_of(entry.at), text, seq_before, head_before, calls, at: entry.at });
        };
        // Calls lost while the log could not be written, said before anything new.
        let lost_before = (disk.lost, disk.lost_from, disk.lost_to);
        let lost_note = (disk.lost > 0).then(|| {
            let note = format!(
                "{} calls from {} to {} were not written: {}. The chain goes on from the last entry that was.",
                disk.lost,
                breaks::local_clock(disk.lost_from),
                breaks::local_clock(disk.lost_to),
                disk.lost_why
            );
            seal(&mut disk, box_note(note), &mut lines, 0);
            (disk.lost, disk.lost_from, disk.lost_to) = (0, 0, 0);
            lines.len() - 1
        });
        for entry in batch {
            let day = day_of(entry.at);
            if disk.day != day {
                disk.day_bytes = std::fs::metadata(self.day_file(&day)).map(|m| m.len()).unwrap_or(0);
                disk.day = day;
            }
            if disk.day_bytes >= MAX_DAY_BYTES || disk.total_bytes >= MAX_TOTAL_BYTES {
                unwritten += u64::from(entry.count);
                continue;
            }
            if entry.note.is_empty() {
                let seen = disk.addresses.entry(entry.address().to_string()).or_insert(Sighting { first: entry.at, last: 0, count: 0 });
                seen.last = seen.last.max(entry.last.max(entry.at));
                seen.count += u64::from(entry.count);
                disk.addresses_changed = true;
            }
            let before = lines.len();
            let calls = u64::from(entry.count);
            seal(&mut disk, entry, &mut lines, calls);
            if let Some(line) = lines.get(before) {
                let written = line.text.len() as u64 + 1;
                disk.day_bytes += written;
                disk.total_bytes += written;
            }
        }
        if dropped > 0 {
            seal(&mut disk, box_note(format!("{dropped} calls came too fast to itemise and were only counted")), &mut lines, 0);
        }
        if unwritten > 0 {
            seal(&mut disk, box_note(format!("{unwritten} calls not written: the log reached its size limit")), &mut lines, 0);
        }
        // One append per day file in the batch.
        let mut index = 0;
        while index < lines.len() {
            let start = index;
            let day = lines[index].day.clone();
            let mut text = String::new();
            while index < lines.len() && lines[index].day == day {
                text.push_str(&lines[index].text);
                text.push('\n');
                index += 1;
            }
            let written = std::fs::OpenOptions::new().create(true).append(true).open(self.day_file(&day)).and_then(|mut f| {
                f.write_all(text.as_bytes())?;
                // To the disk now (once a batch, every 30 seconds at most), so a power cut loses
                // what came after the last batch, not a line left half in memory (breaks.rs).
                f.sync_data()
            });
            if let Err(e) = written {
                eprintln!("[castled] could not write the access log: {e}");
                // Nothing from here on reached the disk: the chain goes back to the last line that
                // did, so the next one written follows from it, and the calls are counted as lost.
                disk.seq = lines[start].seq_before;
                disk.head = lines[start].head_before.clone();
                if lost_note.is_some_and(|i| i >= start) {
                    (disk.lost, disk.lost_from, disk.lost_to) = lost_before;
                }
                for l in lines[start..].iter().filter(|l| l.calls > 0) {
                    disk.lost += l.calls;
                    disk.lost_from = if disk.lost_from == 0 { l.at } else { disk.lost_from.min(l.at) };
                    disk.lost_to = disk.lost_to.max(l.at);
                }
                disk.lost_why = if e.kind() == std::io::ErrorKind::NotFound { "the log's folder was not there (its drive gone?)".to_string() } else { format!("the disk refused them ({e})") };
                break;
            }
        }
        if disk.addresses_changed {
            if disk.addresses.len() > MAX_ADDRESSES {
                let mut by_last: Vec<(String, u64)> = disk.addresses.iter().map(|(a, s)| (a.clone(), s.last)).collect();
                by_last.sort_by_key(|(_, last)| *last);
                let extra = disk.addresses.len() - MAX_ADDRESSES;
                for (address, _) in by_last.into_iter().take(extra) {
                    disk.addresses.remove(&address);
                }
            }
            if let Ok(text) = serde_json::to_string(&disk.addresses) {
                let _ = write_whole(&self.dir.join(ADDRESSES_FILE), &text);
            }
            disk.addresses_changed = false;
        }
        if disk.pruned_on != day_of(now) || disk.total_bytes >= MAX_TOTAL_BYTES {
            self.prune(&mut disk, now);
        }
    }

    fn day_file(&self, day: &str) -> PathBuf {
        self.dir.join(format!("{FILE_PREFIX}{day}{FILE_SUFFIX}"))
    }

    /// Deletes files older than RETAIN_DAYS, then the oldest until the log fits its size
    /// limit. Today's file is never deleted. The last hash of what goes is kept so the chain
    /// still checks across the cut.
    fn prune(&self, disk: &mut Disk, now: u64) {
        disk.pruned_on = day_of(now);
        let today = day_of(now);
        let cutoff = day_of(now.saturating_sub(RETAIN_DAYS as u64 * DAY_MS));
        let mut files = day_files(&self.dir);
        let mut total: u64 = files.iter().filter_map(|(_, f)| std::fs::metadata(f).ok()).map(|m| m.len()).sum();
        let mut gone: Option<Pruned> = None;
        while let Some((day, file)) = files.first().cloned() {
            let too_old = day.as_str() < cutoff.as_str();
            let too_big = total > MAX_TOTAL_BYTES * 9 / 10;
            if day >= today || !(too_old || too_big) {
                break;
            }
            if let Some(last) = read_lines(&file).into_iter().rev().find_map(Result::ok) {
                gone = Some(Pruned { seq: last.seq, hash: last.hash, file: file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default() });
            }
            let size = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
            if let Some(p) = &gone
                && let Ok(text) = serde_json::to_string(p)
                && write_whole(&self.dir.join(PRUNED_FILE), &text).is_err()
            {
                break; // without the seam kept, deleting would make the chain unprovable
            }
            if std::fs::remove_file(&file).is_err() {
                break;
            }
            total = total.saturating_sub(size);
            files.remove(0);
        }
        disk.total_bytes = total;
    }

    /// Every entry, newest first, from the days that can hold [from, to]. `visit` returns
    /// false to stop.
    fn scan(&self, from: u64, to: u64, mut visit: impl FnMut(Entry) -> bool) {
        let (first, last) = (day_of(from), day_of(to));
        for (day, file) in day_files(&self.dir).into_iter().rev() {
            if day > last {
                continue;
            }
            if day < first {
                break;
            }
            for entry in read_lines(&file).into_iter().rev().filter_map(Result::ok) {
                if !visit(entry) {
                    return;
                }
            }
        }
    }

    /// One page of entries that match, newest first; `next` is the cursor for the page after.
    pub fn page(&self, filter: &Filter) -> Page {
        self.flush();
        let limit = filter.limit.unwrap_or(DEFAULT_PAGE).clamp(1, MAX_PAGE);
        let mut entries = Vec::new();
        let mut next = None;
        let (from, to) = filter.window();
        self.scan(from, to, |entry| {
            if !filter.matches(&entry) {
                return true;
            }
            if entries.len() == limit {
                next = entries.last().map(|e: &Entry| e.seq);
                return false;
            }
            entries.push(entry);
            true
        });
        Page { entries, next }
    }

    /// Counts per hour for the last `hours`, who and where calls came from, and how many were refused.
    pub fn summary(&self, hours: Option<u64>) -> Summary {
        self.flush();
        let hours = hours.unwrap_or(DEFAULT_HOURS).clamp(1, MAX_HOURS);
        let now = now_ms();
        let first_hour = (now / HOUR_MS + 1).saturating_sub(hours) * HOUR_MS;
        let mut buckets: Vec<Hour> = (0..hours).map(|i| Hour { at: first_hour + i * HOUR_MS, total: 0, denied: 0 }).collect();
        let mut summary = Summary { from: first_hour, to: now, ..Summary::default() };
        let mut addresses: HashMap<String, AddressCount> = HashMap::new();
        let mut people: HashMap<(String, String, String), WhoCount> = HashMap::new();
        let mut sessions: HashSet<String> = HashSet::new();
        self.scan(first_hour, now, |e| {
            if e.at < first_hour || !e.note.is_empty() {
                return true;
            }
            let n = u64::from(e.count);
            let denied = if e.denied() { n } else { 0 };
            summary.total += n;
            summary.denied += denied;
            if e.status >= 500 {
                summary.errors += n;
            }
            if let Some(bucket) = buckets.get_mut(((e.at - first_hour) / HOUR_MS) as usize) {
                bucket.total += n;
                bucket.denied += denied;
            }
            let address = addresses.entry(e.address().to_string()).or_insert_with(|| AddressCount { address: e.address().to_string(), ..AddressCount::default() });
            address.count += n;
            address.denied += denied;
            address.last = address.last.max(e.last.max(e.at));
            if address.tailnet.is_empty() {
                address.tailnet = if e.tailnet_name.is_empty() { e.tailnet_login.clone() } else { e.tailnet_name.clone() };
            }
            if !e.session.is_empty() {
                sessions.insert(e.session.clone());
            }
            if e.caller == "token" || e.caller == "session" {
                let who = people.entry((e.person.clone(), e.session.clone(), e.device.clone())).or_insert_with(|| WhoCount {
                    person: e.person.clone(),
                    session: e.session.clone(),
                    device: if e.caller == "token" { "Box token".into() } else { e.device.clone() },
                    ..WhoCount::default()
                });
                who.count += n;
                who.denied += denied;
                who.last = who.last.max(e.last.max(e.at));
            }
            true
        });
        let known = self.disk.lock().map(|d| d.addresses.clone()).unwrap_or_default();
        for address in addresses.values_mut() {
            address.first = known.get(&address.address).map(|s| s.first).unwrap_or(0);
            address.new = address.first >= first_hour;
        }
        summary.distinct_addresses = addresses.len();
        summary.new_addresses = addresses.values().filter(|a| a.new).count();
        summary.devices = sessions.len();
        let mut addresses: Vec<AddressCount> = addresses.into_values().collect();
        addresses.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.address.cmp(&b.address)));
        addresses.truncate(TOP_SHOWN);
        let mut people: Vec<WhoCount> = people.into_values().collect();
        people.sort_by(|a, b| b.count.cmp(&a.count).then_with(|| a.device.cmp(&b.device)));
        people.truncate(TOP_SHOWN);
        summary.hours = buckets;
        summary.addresses = addresses;
        summary.people = people;
        summary
    }

    /// Checks every entry in every file follows from the one before, across the days.
    pub fn verify(&self) -> Verdict {
        self.flush();
        let _guard = self.disk.lock();
        let pruned = read_pruned(&self.dir);
        let mut prev = pruned.as_ref().map(|p| p.hash.clone()).unwrap_or_else(|| GENESIS.into());
        let mut expected = pruned.as_ref().map(|p| p.seq).unwrap_or(0);
        let mut verdict = Verdict { intact: true, pruned_before: expected, head: prev.clone(), ..Verdict::default() };
        // The last good entry's time, and the breaks still waiting for the next one's.
        let mut last_at = 0u64;
        let mut waiting: Vec<usize> = Vec::new();
        for (_, file) in day_files(&self.dir) {
            verdict.files += 1;
            let name = file.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
            let text = std::fs::read(&file).map(|b| String::from_utf8_lossy(&b).into_owned()).unwrap_or_default();
            for (line, raw) in text.lines().enumerate().filter(|(_, l)| !l.trim().is_empty()) {
                expected += 1;
                verdict.entries += 1;
                match serde_json::from_str::<Entry>(raw) {
                    Ok(e) => {
                        let kind = if e.hash != e.digest() {
                            Some(breaks::CHANGED)
                        } else if e.prev != prev {
                            Some(breaks::RELINKED)
                        } else if e.seq != expected {
                            Some(breaks::RENUMBERED)
                        } else {
                            None
                        };
                        if let Some(kind) = kind {
                            waiting.push(verdict.breaks.len());
                            let missing = if kind == breaks::CHANGED { 0 } else { e.seq.saturating_sub(expected) };
                            verdict.breaks.push(breaks::Break { missing, ..breaks::found(expected, &name, line + 1, kind, last_at) });
                        } else {
                            for i in waiting.drain(..) {
                                verdict.breaks[i].after = e.at;
                            }
                        }
                        last_at = e.at.max(e.last);
                        // Carry on from what is there, so one break is reported once, not for every line after it.
                        expected = e.seq;
                        prev = e.hash;
                    }
                    Err(_) => {
                        waiting.push(verdict.breaks.len());
                        verdict.breaks.push(breaks::found(expected, &name, line + 1, breaks::damage(raw), last_at));
                        // A damaged line usually still ends with its own fingerprint: the next line follows from that.
                        let (seq, hash) = breaks::salvage(raw);
                        if let Some(seq) = seq {
                            expected = seq;
                        }
                        if let Some(hash) = hash {
                            prev = hash;
                        }
                    }
                }
            }
        }
        if let Some(first) = verdict.breaks.first() {
            verdict.intact = false;
            verdict.broken_at = Some(first.seq);
            verdict.broken_file = Some(first.file.clone());
            verdict.broken_line = Some(first.line);
        }
        drop(_guard);
        breaks::explain_from_journal(&mut verdict.breaks, Some("could not write the access log"));
        verdict.explained = !verdict.breaks.is_empty() && verdict.breaks.iter().all(|b| b.likely == "power" || b.likely == "lost");
        verdict.summary = if verdict.breaks.is_empty() { String::new() } else { breaks::summary(&verdict.breaks) };
        verdict.head = prev;
        verdict
    }

    /// Every matching entry, oldest last, written out as CSV or JSONL, a chunk at a time.
    pub fn export(self: Arc<Self>, filter: Filter, csv: bool) -> Body {
        let (send, mut receive) = tokio::sync::mpsc::channel::<Vec<u8>>(4);
        tokio::task::spawn_blocking(move || {
            self.flush();
            let mut chunk: Vec<u8> = Vec::with_capacity(EXPORT_CHUNK);
            if csv {
                chunk.extend_from_slice(CSV_HEADER.as_bytes());
            }
            let mut rows = 0usize;
            let (from, to) = filter.window();
            let mut open = true;
            self.scan(from, to, |entry| {
                if !filter.matches(&entry) {
                    return true;
                }
                if csv {
                    chunk.extend_from_slice(csv_row(&entry).as_bytes());
                } else if let Ok(line) = serde_json::to_string(&entry) {
                    chunk.extend_from_slice(line.as_bytes());
                    chunk.push(b'\n');
                }
                rows += 1;
                if chunk.len() >= EXPORT_CHUNK {
                    open = send.blocking_send(std::mem::take(&mut chunk)).is_ok();
                }
                open && rows < MAX_EXPORT
            });
            if open && !chunk.is_empty() {
                let _ = send.blocking_send(chunk);
            }
        });
        let stream = futures_util::stream::poll_fn(move |cx| receive.poll_recv(cx).map(|chunk| chunk.map(Ok::<_, std::io::Error>)));
        Body::from_stream(stream)
    }
}

// ---------------------------------------------------------------------------------------
// Reading: filters, pages, the summary, the chain check, exports
// ---------------------------------------------------------------------------------------

#[derive(Deserialize, Default, Clone, Debug)]
pub struct Filter {
    pub from: Option<u64>,
    pub to: Option<u64>,
    pub person: Option<String>,
    /// Part of a device's name or its session's short id.
    pub device: Option<String>,
    /// Part of an address, or of the tailnet login or name.
    pub addr: Option<String>,
    /// "2xx", "3xx", "4xx", "5xx", "error" (400 and up) or "denied" (401 and 403).
    pub status: Option<String>,
    pub method: Option<String>,
    /// Part of the path.
    pub path: Option<String>,
    /// Anywhere in the entry.
    pub q: Option<String>,
    /// Only entries before this one (the `next` of the page before).
    pub before: Option<u64>,
    pub limit: Option<usize>,
    /// For exports: "csv" or "jsonl".
    pub format: Option<String>,
}

fn has(text: &str, part: &str) -> bool {
    text.to_lowercase().contains(part)
}

fn given(value: &Option<String>) -> Option<String> {
    value.as_deref().map(str::trim).filter(|v| !v.is_empty()).map(str::to_lowercase)
}

impl Filter {
    fn window(&self) -> (u64, u64) {
        (self.from.unwrap_or(0), self.to.unwrap_or(u64::MAX / 2).min(now_ms() + DAY_MS))
    }

    pub fn matches(&self, e: &Entry) -> bool {
        let (from, to) = self.window();
        if e.at.max(e.last) < from || e.at > to || self.before.is_some_and(|before| e.seq >= before) {
            return false;
        }
        if let Some(person) = given(&self.person)
            && e.person.to_lowercase() != person
        {
            return false;
        }
        if let Some(device) = given(&self.device)
            && !has(&e.device, &device)
            && !e.session.to_lowercase().starts_with(&device)
        {
            return false;
        }
        if let Some(addr) = given(&self.addr)
            && ![&e.peer, &e.client, &e.tailnet_login, &e.tailnet_name].iter().any(|f| has(f, &addr))
        {
            return false;
        }
        if let Some(method) = given(&self.method)
            && e.method.to_lowercase() != method
        {
            return false;
        }
        if let Some(path) = given(&self.path)
            && !has(&e.path, &path)
        {
            return false;
        }
        if let Some(status) = given(&self.status) {
            let ok = match status.as_str() {
                "denied" => e.denied(),
                "error" => e.status >= 400,
                class if class.len() == 3 && class.ends_with("xx") => class[..1].parse::<u16>().is_ok_and(|c| e.status / 100 == c),
                exact => exact.parse::<u16>().is_ok_and(|s| s == e.status),
            };
            if !ok {
                return false;
            }
        }
        if let Some(q) = given(&self.q) {
            let status = e.status.to_string();
            let fields = [&e.method, &e.path, &e.query, &status, &e.peer, &e.client, &e.tailnet_login, &e.tailnet_name, &e.agent, &e.caller, &e.session, &e.device, &e.person, &e.note];
            if !fields.iter().any(|f| has(f, &q)) {
                return false;
            }
        }
        true
    }
}

#[derive(Serialize)]
pub struct Page {
    pub entries: Vec<Entry>,
    pub next: Option<u64>,
}

#[derive(Serialize, Default, Clone, Debug)]
pub struct Hour {
    pub at: u64,
    pub total: u64,
    pub denied: u64,
}

#[derive(Serialize, Default, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct AddressCount {
    pub address: String,
    /// The tailnet name or login seen with it, if any.
    pub tailnet: String,
    pub count: u64,
    pub denied: u64,
    /// When the box first saw this address, as far back as it remembers.
    pub first: u64,
    pub last: u64,
    /// First seen inside the window.
    pub new: bool,
}

#[derive(Serialize, Default, Clone, Debug)]
pub struct WhoCount {
    pub person: String,
    pub session: String,
    pub device: String,
    pub count: u64,
    pub denied: u64,
    pub last: u64,
}

#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Summary {
    pub from: u64,
    pub to: u64,
    pub total: u64,
    pub denied: u64,
    pub errors: u64,
    pub distinct_addresses: usize,
    pub new_addresses: usize,
    /// Distinct device sessions seen.
    pub devices: usize,
    pub hours: Vec<Hour>,
    pub addresses: Vec<AddressCount>,
    pub people: Vec<WhoCount>,
}

#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub intact: bool,
    pub entries: u64,
    pub files: usize,
    /// The newest hash. Holding a copy of it elsewhere is what would expose a rewrite.
    pub head: String,
    /// Entries up to this one were deleted by age or size; the chain is checked from the cut.
    pub pruned_before: u64,
    pub broken_at: Option<u64>,
    pub broken_file: Option<String>,
    pub broken_line: Option<usize>,
    /// Every break, oldest first, each with its likeliest cause.
    pub breaks: Vec<breaks::Break>,
    /// Every break is a power cut matched to the box's journal.
    pub explained: bool,
    pub summary: String,
}

const CSV_HEADER: &str = "seq,time,count,last,method,path,query,status,ms,bytes,peer,client,tailnet_login,tailnet_name,agent,caller,session,device,person,note,hash\n";

/// One CSV cell: quoted when needed, and never read as a formula by a spreadsheet.
fn csv_cell(text: &str) -> String {
    let guarded = if text.starts_with(['=', '+', '-', '@', '\t', '\r']) { format!("'{text}") } else { text.to_string() };
    if guarded.contains([',', '"', '\n', '\r']) || guarded != text { format!("\"{}\"", guarded.replace('"', "\"\"")) } else { guarded }
}

fn iso(ms: u64) -> String {
    chrono::DateTime::from_timestamp_millis(ms as i64).map(|t| t.format("%Y-%m-%dT%H:%M:%S%.3fZ").to_string()).unwrap_or_default()
}

fn csv_row(e: &Entry) -> String {
    let cells = [
        e.seq.to_string(),
        iso(e.at),
        e.count.to_string(),
        if e.last > 0 { iso(e.last) } else { String::new() },
        e.method.clone(),
        e.path.clone(),
        e.query.clone(),
        e.status.to_string(),
        e.ms.to_string(),
        e.bytes.map(|b| b.to_string()).unwrap_or_default(),
        e.peer.clone(),
        e.client.clone(),
        e.tailnet_login.clone(),
        e.tailnet_name.clone(),
        e.agent.clone(),
        e.caller.clone(),
        e.session.clone(),
        e.device.clone(),
        e.person.clone(),
        e.note.clone(),
        e.hash.clone(),
    ];
    let mut row = cells.iter().map(|c| csv_cell(c)).collect::<Vec<_>>().join(",");
    row.push('\n');
    row
}

// ---------------------------------------------------------------------------------------
// Routes (admin only: they sit behind the token check, and members may not call them)
// ---------------------------------------------------------------------------------------

fn failed(message: &str) -> Response {
    (StatusCode::INTERNAL_SERVER_ERROR, Json(serde_json::json!({ "error": message }))).into_response()
}

pub async fn list(State(log): State<Arc<Access>>, Query(filter): Query<Filter>) -> Response {
    match tokio::task::spawn_blocking(move || log.page(&filter)).await {
        Ok(page) => Json(page).into_response(),
        Err(_) => failed("the access log could not be read"),
    }
}

#[derive(Deserialize)]
pub struct SummaryQuery {
    hours: Option<u64>,
}

pub async fn summary(State(log): State<Arc<Access>>, Query(q): Query<SummaryQuery>) -> Response {
    match tokio::task::spawn_blocking(move || log.summary(q.hours)).await {
        Ok(summary) => Json(summary).into_response(),
        Err(_) => failed("the access log could not be read"),
    }
}

pub async fn verify(State(log): State<Arc<Access>>) -> Response {
    match tokio::task::spawn_blocking(move || log.verify()).await {
        Ok(verdict) => Json(verdict).into_response(),
        Err(_) => failed("the access log could not be checked"),
    }
}

pub async fn export(State(log): State<Arc<Access>>, Query(filter): Query<Filter>) -> Response {
    let csv = filter.format.as_deref() != Some("jsonl");
    let stamp = chrono::Utc::now().format("%Y%m%d-%H%M");
    let (kind, extension) = if csv { ("text/csv; charset=utf-8", "csv") } else { ("application/x-ndjson", "jsonl") };
    let mut res = Response::new(log.export(filter, csv));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static(kind));
    if let Ok(value) = HeaderValue::from_str(&format!("attachment; filename=\"castle-access-{stamp}.{extension}\"")) {
        headers.insert(header::CONTENT_DISPOSITION, value);
    }
    res
}

#[derive(Deserialize)]
pub struct LoginsQuery {
    days: Option<u64>,
}

pub async fn logins(Query(q): Query<LoginsQuery>) -> Response {
    let days = q.days.unwrap_or(LOGIN_DAYS).clamp(1, MAX_LOGIN_DAYS);
    match tokio::task::spawn_blocking(move || box_logins(days)).await {
        Ok(found) => Json(found).into_response(),
        Err(_) => failed("the box's sign-ins could not be read"),
    }
}

// ---------------------------------------------------------------------------------------
// Box sign-ins: SSH, sudo, su, console and new sessions, from the system journal
// ---------------------------------------------------------------------------------------

const LOGIN_DAYS: u64 = 7;
const MAX_LOGIN_DAYS: u64 = 31;
/// Journal lines read at most; most sshd lines are not sign-ins and are skipped.
const JOURNAL_LINES: usize = 4_000;
const MAX_LOGINS: usize = 1_000;
const HISTORY_LINES: usize = 50;
const COMMAND_TIMEOUT: Duration = Duration::from_secs(15);
const COMMAND_POLL: Duration = Duration::from_millis(50);
/// The programs whose journal lines are about signing in.
/// castle-signin is the box's own PAM hook (os/tools/castle/box/castle-signin-hook): one line for
/// every password the system accepted, whatever asked for it (the Screen's lock, polkit, ...).
pub(crate) const LOGIN_SOURCES: [&str; 11] = ["sshd", "sshd-session", "sudo", "su", "login", "systemd-logind", "sddm-helper", "lightdm", "gdm-password]", "castle-signin", "swaylock"];
const NO_JOURNAL: &str = "The castle account cannot read the system journal. On the box run: sudo usermod -aG systemd-journal castle, then restart castled.";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Clone, Debug, PartialEq, Default)]
pub struct Login {
    pub at: u64,
    /// Accepted (true) or refused (false).
    pub ok: bool,
    /// ssh, sudo, su, console, desktop, session, unlock (a lock screen), polkit, vnc or other.
    pub kind: &'static str,
    pub user: String,
    /// The address it came from, or the terminal.
    pub from: String,
    /// password, publickey, a sudo command's target, ...
    pub method: String,
    /// The journal's own line, cut short.
    pub what: String,
}

#[derive(Serialize, Default)]
pub struct Logins {
    pub available: bool,
    pub reason: String,
    pub since: u64,
    pub entries: Vec<Login>,
    /// `last`'s list of past sessions, line by line, when it can be read.
    pub history: Vec<String>,
}

pub(crate) fn quiet(program: &str) -> Command {
    let mut cmd = crate::service_paths::command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped()).env("LC_ALL", "C");
    cmd
}

/// Runs a command that only reads, stopping it after COMMAND_TIMEOUT. (stdout, stderr).
pub(crate) fn run_bounded(mut cmd: Command) -> Result<(String, String), String> {
    let mut child = cmd.spawn().map_err(|_| "not installed".to_string())?;
    let mut out = child.stdout.take().ok_or("no output")?;
    let mut err = child.stderr.take().ok_or("no output")?;
    let out_reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut out, &mut text);
        text
    });
    let err_reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut err, &mut text);
        text
    });
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return Err("took too long and was stopped".into());
            }
            Ok(None) => std::thread::sleep(COMMAND_POLL),
            Err(_) => return Err("could not be watched".into()),
        }
    }
    Ok((out_reader.join().unwrap_or_default(), err_reader.join().unwrap_or_default()))
}

fn box_logins(days: u64) -> Logins {
    let since = now_ms().saturating_sub(days * DAY_MS);
    let mut found = Logins { since, ..Logins::default() };
    if !cfg!(target_os = "linux") {
        found.reason = "Box sign-ins come from the system journal of a Linux box. This box is not running Linux.".into();
        return found;
    }
    let mut cmd = quiet("journalctl");
    cmd.args(["-o", "json", "--no-pager", "-r", "-n", &JOURNAL_LINES.to_string(), &format!("--since=@{}", since / 1000)]);
    cmd.args(LOGIN_SOURCES.iter().map(|s| format!("SYSLOG_IDENTIFIER={s}")));
    let (out, err) = match run_bounded(cmd) {
        Ok(result) => result,
        Err(why) => {
            found.reason = format!("journalctl {why}.");
            return found;
        }
    };
    // Without the group, journalctl shows only the account's own lines and says so.
    let lower = err.to_lowercase();
    if lower.contains("insufficient permissions") || lower.contains("not seeing messages from other users") || lower.contains("permission denied") {
        found.reason = NO_JOURNAL.into();
        return found;
    }
    found.available = true;
    found.entries = out.lines().filter_map(journal_login).take(MAX_LOGINS).collect();
    let mut last = quiet("last");
    last.args(["-F", "-w", "-i", "-n", &HISTORY_LINES.to_string()]);
    if let Ok((out, _)) = run_bounded(last) {
        found.history = out.lines().map(str::trim_end).filter(|l| !l.trim().is_empty() && !l.contains(" begins ")).map(|l| clip(l, 200)).collect();
    }
    found
}

/// One journal line (JSON) as a sign-in, when it is one.
pub(crate) fn journal_login(line: &str) -> Option<Login> {
    let value: serde_json::Value = serde_json::from_str(line).ok()?;
    let message = match value.get("MESSAGE")? {
        serde_json::Value::String(text) => text.clone(),
        // The journal gives a message that is not UTF-8 as its bytes.
        serde_json::Value::Array(bytes) => String::from_utf8_lossy(&bytes.iter().filter_map(|b| b.as_u64().map(|b| b as u8)).collect::<Vec<_>>()).to_string(),
        _ => return None,
    };
    let source = value.get("SYSLOG_IDENTIFIER").and_then(|v| v.as_str()).unwrap_or("");
    let at = value.get("__REALTIME_TIMESTAMP").and_then(|v| v.as_str()).and_then(|v| v.parse::<u64>().ok()).map(|us| us / 1000).unwrap_or(0);
    let mut login = parse_login(source, &message)?;
    login.at = at;
    login.what = clip(&message, 240);
    Some(login)
}

/// The word after `marker` in `text`.
fn word_after<'a>(text: &'a str, marker: &str) -> Option<&'a str> {
    let rest = &text[text.find(marker)? + marker.len()..];
    rest.split_whitespace().next().map(|w| w.trim_end_matches([';', ',', '.']))
}

/// "key=value" out of a PAM line: "... rhost=1.2.3.4  user=alex".
fn pam_field<'a>(text: &'a str, key: &str) -> &'a str {
    text.split_whitespace().find_map(|w| w.strip_prefix(key).and_then(|w| w.strip_prefix('='))).unwrap_or("")
}

fn login(ok: bool, kind: &'static str, user: &str, from: &str, method: &str) -> Login {
    Login { ok, kind, user: clip(user, MAX_FIELD_CHARS), from: clip(from, MAX_FIELD_CHARS), method: clip(method, MAX_FIELD_CHARS), ..Login::default() }
}

/// What a sign-in line says. None for the lines around it that are not sign-ins.
pub fn parse_login(source: &str, message: &str) -> Option<Login> {
    let m = message.trim();
    match source {
        "sshd" | "sshd-session" => {
            if let Some(rest) = m.strip_prefix("Accepted ") {
                // Accepted publickey for alex from 100.64.0.5 port 51234 ssh2: ED25519 SHA256:...
                let method = rest.split_whitespace().next().unwrap_or("");
                return Some(login(true, "ssh", word_after(rest, " for ")?, word_after(rest, " from ").unwrap_or(""), method));
            }
            if let Some(rest) = m.strip_prefix("Failed ") {
                // Failed password for (invalid user) bob from 203.0.113.9 port 4444 ssh2
                let method = rest.split_whitespace().next().unwrap_or("");
                let user = word_after(rest, " for invalid user ").or_else(|| word_after(rest, " for "))?;
                let method = if rest.contains(" for invalid user ") { format!("{method}, unknown user") } else { method.to_string() };
                return Some(login(false, "ssh", user, word_after(rest, " from ").unwrap_or(""), &method));
            }
            if let Some(rest) = m.strip_prefix("Invalid user ") {
                // Invalid user admin from 203.0.113.9 port 4444
                let user = if rest.trim_start().starts_with("from ") { "" } else { rest.split_whitespace().next().unwrap_or("") };
                return Some(login(false, "ssh", user, word_after(rest, "from ").unwrap_or(""), "unknown user"));
            }
            if m.contains("maximum authentication attempts exceeded for ") {
                let user = word_after(m, " for invalid user ").or_else(|| word_after(m, " exceeded for ")).unwrap_or("");
                return Some(login(false, "ssh", user, word_after(m, " from ").unwrap_or(""), "too many tries"));
            }
            None
        }
        "sudo" => {
            // alex : TTY=pts/0 ; PWD=/home/alex ; USER=root ; COMMAND=/usr/bin/pacman -Syu
            // alex : 3 incorrect password attempts ; TTY=pts/0 ; ...
            if m.contains("pam_unix(sudo:auth): authentication failure") {
                let user = pam_field(m, "logname");
                return Some(login(false, "sudo", if user.is_empty() { pam_field(m, "ruser") } else { user }, pam_field(m, "tty"), "wrong password"));
            }
            let (user, rest) = m.split_once(" : ")?;
            let tty = word_after(rest, "TTY=").unwrap_or("");
            let target = word_after(rest, "USER=").unwrap_or("");
            if rest.contains("incorrect password") || rest.contains("NOT in sudoers") || rest.contains("command not allowed") {
                let why = if rest.contains("incorrect password") { "wrong password" } else { "not allowed" };
                return Some(login(false, "sudo", user.trim(), tty, why));
            }
            rest.contains("COMMAND=").then(|| login(true, "sudo", user.trim(), tty, &format!("as {target}")))
        }
        "su" => {
            if m.contains("pam_unix(su:auth): authentication failure") || m.contains("pam_unix(su-l:auth): authentication failure") {
                return Some(login(false, "su", pam_field(m, "ruser"), pam_field(m, "tty"), &format!("to {}", pam_field(m, "user"))));
            }
            if let Some(rest) = m.strip_prefix("FAILED SU (to ") {
                // FAILED SU (to root) alex on pts/0
                let (target, rest) = rest.split_once(") ")?;
                let user = rest.split_whitespace().next().unwrap_or("");
                return Some(login(false, "su", user, word_after(rest, " on ").unwrap_or(""), &format!("to {target}")));
            }
            if let Some(rest) = m.strip_prefix("(to ") {
                // (to root) alex on pts/0
                let (target, rest) = rest.split_once(") ")?;
                let user = rest.split_whitespace().next().unwrap_or("");
                return Some(login(true, "su", user, word_after(rest, " on ").unwrap_or(""), &format!("to {target}")));
            }
            None
        }
        "login" | "sddm-helper" | "lightdm" | "gdm-password]" => {
            let kind = if source == "login" { "console" } else { "desktop" };
            if m.contains(":auth): authentication failure") {
                return Some(login(false, kind, pam_field(m, "user"), pam_field(m, "tty"), "wrong password"));
            }
            if let Some(rest) = m.strip_prefix("FAILED LOGIN ") {
                // FAILED LOGIN 1 FROM tty1 FOR alex, Authentication failure
                return Some(login(false, kind, word_after(rest, " FOR ").unwrap_or(""), word_after(rest, " FROM ").unwrap_or(""), "wrong password"));
            }
            if let Some(rest) = m.strip_prefix("LOGIN ON ") {
                // LOGIN ON tty1 BY alex
                return Some(login(true, kind, word_after(rest, " BY ").unwrap_or(""), rest.split_whitespace().next().unwrap_or(""), "password"));
            }
            if m.contains(":session): session opened for user ") && source != "login" {
                let user = word_after(m, "session opened for user ").unwrap_or("");
                return Some(login(true, kind, user.split('(').next().unwrap_or(user), "", "password"));
            }
            None
        }
        "castle-signin" => {
            // castle-signin-hook, run by pam_exec only after the password was accepted:
            // "ok service=swaylock user=alex tty=:0 rhost=- ruser=-". Anyone can write a line under
            // this name with logger, so a false one can be made up; a real one cannot be hidden.
            let rest = m.strip_prefix("ok ")?;
            let field = |key: &str| match pam_field(rest, key) {
                "-" => "",
                value => value,
            };
            let service = field("service");
            let kind = match service {
                // Their own lines say these already, with more (the command, the address).
                "sshd" | "sudo" | "su" | "su-l" | "login" | "sddm" | "lightdm" | "gdm-password" | "" => return None,
                "swaylock" | "kde" | "kscreensaver" | "hyprlock" | "gtklock" | "xscreensaver" | "i3lock" => "unlock",
                "polkit-1" => "polkit",
                "wayvnc" => "vnc",
                _ => "other",
            };
            let from = if field("rhost").is_empty() { field("tty") } else { field("rhost") };
            Some(login(true, kind, field("user"), from, service))
        }
        "swaylock" => {
            // pam_unix(swaylock:auth): authentication failure; logname= uid=1000 euid=1000 tty= ruser= rhost=  user=alex
            m.contains(":auth): authentication failure").then(|| login(false, "unlock", pam_field(m, "user"), "", "wrong password"))
        }
        "systemd-logind" => {
            // New session 12 of user alex.
            let rest = m.strip_prefix("New session ")?;
            let user = word_after(rest, " of user ")?;
            Some(login(true, "session", user, "", &format!("session {}", rest.split_whitespace().next().unwrap_or(""))))
        }
        _ => None,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-access-{name}-{}-{}", std::process::id(), now_ms()));
        let _ = std::fs::remove_dir_all(&dir);
        dir
    }

    fn hit(path: &str, status: u16, at: u64) -> Entry {
        Entry { at, count: 1, method: "GET".into(), path: path.into(), status, peer: "100.64.0.7".into(), caller: "session".into(), session: "a1b2c3d4".into(), device: "Pixel".into(), person: "owner".into(), ..Entry::default() }
    }

    #[test]
    fn tickets_tokens_and_passwords_never_reach_the_log() {
        let ticket = "f00dfeedf00dfeedf00dfeedf00dfeed";
        for route in ["download", "share", "media"] {
            let shown = redact_path(&format!("/{route}/{ticket}/sub/1"));
            assert!(!shown.contains(ticket), "{shown}");
            assert!(shown.starts_with(&format!("/{route}/~")));
            assert_eq!(shown, redact_path(&format!("/{route}/{ticket}/sub/1")), "the same ticket gives the same mark");
        }
        assert_eq!(redact_path("/share/end"), "/share/end");
        assert_eq!(redact_path("/list"), "/list");
        let query = redact_query("id=Photos/a.jpg&token=abc123&ticket=t&password=hunter2&apiKey=k&code=1234&limit=5", false);
        assert!(query.contains("id=Photos/a.jpg") && query.contains("limit=5"), "{query}");
        for secret in ["abc123", "hunter2", "=k&", "1234", "ticket=t&"] {
            assert!(!query.contains(secret), "{secret} leaked: {query}");
        }
        assert!(query.contains("password=[hidden]"));
        assert!(query.contains(&format!("token={}", fingerprint("abc123"))));
        // A member's query keeps the field names only.
        assert_eq!(redact_query("parent=People/mom/private&limit=5", true), "parent=…&limit=…");
        assert_eq!(caller_by_path("/download/abc"), "ticket");
        assert_eq!(caller_by_path("/presence/report"), "key");
        assert_eq!(caller_by_path("/hello"), "none");
    }

    #[test]
    fn the_proxy_is_believed_only_from_this_computer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", HeaderValue::from_static("6.6.6.6, 100.64.0.9"));
        headers.insert("tailscale-user-login", HeaderValue::from_static("alex@example.com"));
        let (peer, client, login, _) = origin(Some("127.0.0.1".parse().unwrap()), &headers);
        assert_eq!((peer.as_str(), client.as_str(), login.as_str()), ("127.0.0.1", "100.64.0.9", "alex@example.com"));
        let (peer, client, login, _) = origin(Some("192.168.1.50".parse().unwrap()), &headers);
        assert_eq!((peer.as_str(), client.as_str(), login.as_str()), ("192.168.1.50", "", ""));
        let (peer, _, _, _) = origin(Some("::ffff:10.0.0.2".parse().unwrap()), &headers);
        assert_eq!(peer, "10.0.0.2");
    }

    #[test]
    fn entries_chain_across_days_and_a_restart_and_edits_are_caught() {
        let dir = temp_dir("chain");
        let log = Access::open(dir.clone()).unwrap();
        let now = now_ms();
        log.record(hit("/list", 200, now - DAY_MS));
        log.record(hit("/stats", 401, now));
        log.flush();
        assert_eq!(day_files(&dir).len(), 2, "one file per day");
        let reopened = Access::open(dir.clone()).unwrap();
        reopened.record(hit("/tree", 200, now));
        let verdict = reopened.verify();
        assert!(verdict.intact, "{verdict:?}");
        assert_eq!(verdict.entries, 3);
        // Change one entry in the middle.
        let (_, today) = day_files(&dir).pop().unwrap();
        let text = std::fs::read_to_string(&today).unwrap().replacen("\"status\":401", "\"status\":200", 1);
        std::fs::write(&today, text).unwrap();
        let verdict = reopened.verify();
        assert!(!verdict.intact);
        assert_eq!(verdict.broken_at, Some(2));
        assert_eq!(verdict.broken_line, Some(1));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_line_lost_to_a_power_cut_is_one_break_and_the_chain_goes_on() {
        let dir = temp_dir("power");
        let log = Access::open(dir.clone()).unwrap();
        for (i, path) in ["/a", "/b", "/c", "/d"].into_iter().enumerate() {
            log.record(hit(path, 404, now_ms() + i as u64));
        }
        log.flush();
        let (_, file) = day_files(&dir).pop().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        // What ext4 gives back after the power goes: the line's start is zero bytes, its end survives.
        let lines: Vec<String> = text.lines().enumerate().map(|(i, l)| if i == 1 { format!("{}{}", "\0".repeat(40), &l[40..]) } else { l.to_string() }).collect();
        std::fs::write(&file, lines.join("\n") + "\n").unwrap();
        let verdict = log.verify();
        assert!(!verdict.intact);
        assert_eq!(verdict.breaks.len(), 1, "the lines after it follow from the fingerprint it still carries: {verdict:?}");
        assert_eq!((verdict.breaks[0].seq, verdict.breaks[0].line, verdict.breaks[0].kind), (2, 2, breaks::UNWRITTEN));
        assert!(verdict.breaks[0].before > 0 && verdict.breaks[0].after >= verdict.breaks[0].before);
        // A changed line further on is its own break, and never put down to the power.
        let changed = std::fs::read_to_string(&file).unwrap().replacen("\"path\":\"/d\"", "\"path\":\"/x\"", 1);
        std::fs::write(&file, changed).unwrap();
        let verdict = log.verify();
        assert_eq!(verdict.breaks.len(), 2, "{verdict:?}");
        assert_eq!((verdict.breaks[1].kind, verdict.breaks[1].likely), (breaks::CHANGED, "tamper"));
        assert!(!verdict.explained);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn calls_that_cannot_be_written_do_not_move_the_chain_and_are_said_once_writing_works() {
        let dir = temp_dir("gone");
        let away = dir.with_extension("away");
        let log = Access::open(dir.clone()).unwrap();
        log.record(hit("/a", 404, now_ms()));
        log.flush();
        // The drive drops off: the folder is not there for two batches.
        std::fs::rename(&dir, &away).unwrap();
        log.record(hit("/b", 404, now_ms()));
        log.flush();
        log.record(hit("/c", 404, now_ms()));
        log.flush();
        std::fs::rename(&away, &dir).unwrap();
        log.record(hit("/d", 404, now_ms()));
        let verdict = log.verify();
        assert!(verdict.intact, "the next line follows from the last one written: {verdict:?}");
        let (_, file) = day_files(&dir).pop().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        assert_eq!(text.lines().count(), 3, "{text}");
        assert!(text.contains("2 calls from ") && text.contains("were not written: the log's folder was not there"), "{text}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_removed_entry_is_caught() {
        let dir = temp_dir("remove");
        let log = Access::open(dir.clone()).unwrap();
        for (i, path) in ["/a", "/b", "/c"].into_iter().enumerate() {
            log.record(hit(path, 404, now_ms() + i as u64));
        }
        log.flush();
        let (_, file) = day_files(&dir).pop().unwrap();
        let text = std::fs::read_to_string(&file).unwrap();
        let kept: Vec<&str> = text.lines().enumerate().filter(|(i, _)| *i != 1).map(|(_, l)| l).collect();
        std::fs::write(&file, kept.join("\n")).unwrap();
        assert_eq!(log.verify().broken_at, Some(2));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repeated_polling_folds_into_a_count_and_failures_do_not() {
        let dir = temp_dir("fold");
        let log = Access::open(dir.clone()).unwrap();
        let now = now_ms();
        for i in 0..10 {
            log.record(hit("/stats", 200, now + i));
            log.record(hit("/stats", 401, now + i));
        }
        let page = log.page(&Filter::default());
        let ok: Vec<&Entry> = page.entries.iter().filter(|e| e.status == 200).collect();
        assert_eq!(ok.len(), 1);
        assert_eq!((ok[0].count, ok[0].at, ok[0].last), (10, now, now + 9));
        assert_eq!(page.entries.iter().filter(|e| e.status == 401).count(), 10);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn taps_on_a_docked_phone_fold_like_typing_does() {
        let dir = temp_dir("fold-docked");
        let log = Access::open(dir.clone()).unwrap();
        let now = now_ms();
        let post = |path: &str, at: u64| Entry { method: "POST".into(), ..hit(path, 200, at) };
        for i in 0..5 {
            log.record(post("/api/v1/docked/input", now + i));
            log.record(post("/api/v1/rename", now + i));
        }
        let page = log.page(&Filter::default());
        let taps: Vec<&Entry> = page.entries.iter().filter(|e| e.path.ends_with("/docked/input")).collect();
        assert_eq!((taps.len(), taps[0].count), (1, 5));
        assert_eq!(page.entries.iter().filter(|e| e.path.ends_with("/rename")).count(), 5, "other posts stay one each");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_idle_box_writes_nothing() {
        let dir = temp_dir("idle");
        let log = Access::open(dir.clone()).unwrap();
        log.flush();
        assert!(day_files(&dir).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn old_days_are_deleted_and_the_chain_still_checks_across_the_cut() {
        let dir = temp_dir("retain");
        let log = Access::open(dir.clone()).unwrap();
        let now = now_ms();
        for days_ago in [120u64, 100, 2, 0] {
            log.record(hit("/list", 200 + days_ago as u16, now - days_ago * DAY_MS));
        }
        log.flush();
        assert_eq!(day_files(&dir).len(), 4);
        if let Ok(mut disk) = log.disk.lock() {
            log.prune(&mut disk, now);
        }
        let left: Vec<String> = day_files(&dir).into_iter().map(|(day, _)| day).collect();
        assert_eq!(left, [day_of(now - 2 * DAY_MS), day_of(now)]);
        let verdict = log.verify();
        assert!(verdict.intact, "{verdict:?}");
        assert_eq!(verdict.pruned_before, 2);
        assert_eq!(verdict.entries, 2);
        // A file going missing from the middle is not a cut the log made, and is caught.
        log.record(hit("/next", 200, now));
        log.flush();
        std::fs::remove_file(&day_files(&dir)[0].1).unwrap();
        assert!(!log.verify().intact);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn filters_and_pages_go_newest_first() {
        let dir = temp_dir("filter");
        let log = Access::open(dir.clone()).unwrap();
        let now = now_ms();
        for i in 0..5 {
            log.record(Entry { method: "POST".into(), ..hit(&format!("/rename/{i}"), 200, now + i) });
        }
        log.record(Entry { peer: "203.0.113.9".into(), person: String::new(), caller: "none".into(), agent: "curl/8".into(), ..hit("/stats", 401, now + 10) });
        log.record(Entry { person: "mom".into(), device: "Galaxy".into(), ..hit("/list", 403, now + 11) });

        let page = log.page(&Filter { limit: Some(2), ..Filter::default() });
        assert_eq!(page.entries.len(), 2);
        assert!(page.entries[0].seq > page.entries[1].seq, "newest first");
        let rest = log.page(&Filter { before: page.next, limit: Some(100), ..Filter::default() });
        assert_eq!(rest.entries.len(), 5);
        assert!(rest.entries.iter().all(|e| e.seq < page.entries[1].seq));

        let denied = log.page(&Filter { status: Some("denied".into()), ..Filter::default() });
        assert_eq!(denied.entries.len(), 2);
        assert_eq!(log.page(&Filter { addr: Some("203.0".into()), ..Filter::default() }).entries.len(), 1);
        assert_eq!(log.page(&Filter { person: Some("MOM".into()), ..Filter::default() }).entries.len(), 1);
        assert_eq!(log.page(&Filter { device: Some("gal".into()), ..Filter::default() }).entries.len(), 1);
        assert_eq!(log.page(&Filter { method: Some("post".into()), ..Filter::default() }).entries.len(), 5);
        assert_eq!(log.page(&Filter { q: Some("curl".into()), ..Filter::default() }).entries.len(), 1);
        assert_eq!(log.page(&Filter { status: Some("2xx".into()), path: Some("rename/3".into()), ..Filter::default() }).entries.len(), 1);
        assert_eq!(log.page(&Filter { from: Some(now + 10), ..Filter::default() }).entries.len(), 2);

        let summary = log.summary(Some(24));
        assert_eq!((summary.total, summary.denied, summary.distinct_addresses, summary.new_addresses), (7, 2, 2, 2));
        assert_eq!(summary.hours.len(), 24);
        assert_eq!(summary.hours.iter().map(|h| h.total).sum::<u64>(), 7);
        assert_eq!(summary.addresses[0].address, "100.64.0.7");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn the_middleware_records_the_final_answer_and_no_secret() {
        use axum::{Router, routing::get};
        use tower::ServiceExt;
        let dir = temp_dir("watch");
        let log = Arc::new(Access::open(dir.clone()).unwrap());
        // Stands in for main.rs's token check: says who it found, or refuses.
        async fn check(req: Request, next: Next) -> Response {
            if req.headers().contains_key(header::AUTHORIZATION) {
                if let Some(note) = req.extensions().get::<Note>() {
                    note.set("session", "0123456789abcdef", "Pixel 9", "mom", true);
                }
                next.run(req).await
            } else {
                StatusCode::UNAUTHORIZED.into_response()
            }
        }
        let app = Router::new()
            .nest("/api/v1", Router::new().route("/list", get(|| async { "twelve bytes" })).route("/download/{ticket}", get(|| async { "file" })).layer(axum::middleware::from_fn(check)))
            .route("/index.html", get(|| async { "page" }))
            .layer(axum::middleware::from_fn_with_state(log.clone(), watch));
        let peer = ConnectInfo(SocketAddr::from(([127, 0, 0, 1], 50000)));
        let send = |uri: &str, auth: bool| {
            let mut req = Request::builder().uri(uri).header("x-forwarded-for", "100.64.0.9").header(header::USER_AGENT, "CastleTest/1");
            if auth {
                req = req.header(header::AUTHORIZATION, "Bearer s3cret-session");
            }
            let mut req = req.body(Body::empty()).unwrap();
            req.extensions_mut().insert(peer);
            app.clone().oneshot(req)
        };
        assert_eq!(send("/api/v1/list?parent=People/mom", true).await.unwrap().status(), StatusCode::OK);
        assert_eq!(send("/api/v1/list", false).await.unwrap().status(), StatusCode::UNAUTHORIZED);
        assert_eq!(send("/api/v1/download/f00dfeedf00dfeed?token=zzsecret", false).await.unwrap().status(), StatusCode::UNAUTHORIZED);
        send("/index.html", false).await.unwrap();
        let page = log.page(&Filter::default());
        assert_eq!(page.entries.len(), 3, "the app's own page is not an API call");
        let [ticket, refused, listed] = [&page.entries[0], &page.entries[1], &page.entries[2]];
        assert_eq!((listed.status, listed.caller.as_str(), listed.session.as_str(), listed.person.as_str()), (200, "session", "01234567", "mom"));
        assert_eq!((listed.query.as_str(), listed.client.as_str(), listed.agent.as_str(), listed.bytes), ("parent=…", "100.64.0.9", "CastleTest/1", Some(12)));
        assert_eq!((refused.status, refused.caller.as_str()), (401, "none"));
        assert_eq!(ticket.caller, "ticket");
        let written = day_files(&dir).iter().map(|(_, f)| std::fs::read_to_string(f).unwrap()).collect::<String>();
        for secret in ["s3cret", "f00dfeedf00dfeed", "zzsecret", "People/mom", "0123456789abcdef"] {
            assert!(!written.contains(secret), "{secret} reached the disk");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_private_paths_and_door_prefixes_are_redacted_for_all_callers() {
        assert!(is_lock("/lock"));
        assert!(is_lock("/lock/items"));
        assert!(is_lock("/api/v1/lock/blob"));
        assert!(is_lock("/homebox/api/v1/lock/blob"));
        assert!(!is_lock("/locked"));
        assert!(!is_lock("/list"));

        assert_eq!(strip_api_prefix("/api/v1/list"), Some("/list"));
        assert_eq!(strip_api_prefix("/homebox/api/v1/list"), Some("/list"));
        assert_eq!(strip_api_prefix("/homebox/api/v1/lock/items"), Some("/lock/items"));
        assert_eq!(strip_api_prefix("/homebox/api/v1"), Some(""));
        assert_eq!(strip_api_prefix("/homebox/apps/notes/api/v1/x"), None);
        assert_eq!(strip_api_prefix("/index.html"), None);

        // Even when member == false (admin / multi-admin), queries targeting People/<id> or user/<id>
        // (plain or percent-encoded) have every value stripped.
        assert_eq!(redact_query("parent=People/mom/Taxes&limit=20", false), "parent=…&limit=…");
        assert_eq!(redact_query("id=People%2Fmom%2FTaxes%2Fw2.pdf", false), "id=…");
        assert_eq!(redact_query("id=user/third/Docs/secret.pdf&dl=1", false), "id=…&dl=…");
        assert_eq!(redact_query("path=Castle%2Fuser%2Fmom%2Fprivate.txt", false), "path=…");
        assert_eq!(redact_query("id=.castle/lock/blob-1", false), "id=…");
        // Shared paths for an admin still keep non-secret query values.
        assert_eq!(redact_query("id=Shared/Photos/beach.jpg&limit=5", false), "id=Shared/Photos/beach.jpg&limit=5");
    }

    #[tokio::test]
    async fn middleware_redacts_lock_private_reads_and_door_routes() {
        use axum::{Router, routing::{get, post}};
        use tower::ServiceExt;
        let dir = temp_dir("watch-privacy");
        let log = Arc::new(Access::open(dir.clone()).unwrap());

        async fn auth_middleware(req: Request, next: Next) -> Response {
            if let Some(note) = req.extensions().get::<Note>() {
                let role = req.headers().get("x-test-role").and_then(|v| v.to_str().ok()).unwrap_or("admin");
                if role == "member" {
                    note.set("session", "aaaaaaaa11111111", "Pixel", "mom", true);
                } else {
                    note.set("session", "bbbbbbbb22222222", "Desktop", "owner", false);
                }
            }
            next.run(req).await
        }

        let api = Router::new()
            .route("/lock/items", get(|| async { "encrypted-lock-payload" }))
            .route("/file", get(|| async { "0123456789abcdef" }))
            .route("/thumb", get(|| async { "thumb-bytes-here" }))
            .route("/download", post(|| async { "download-link-json" }))
            .route("/download/{ticket}", get(|| async { "zip-file-contents" }))
            .layer(axum::middleware::from_fn(auth_middleware));

        let app = Router::new()
            .nest("/api/v1", api.clone())
            .nest("/mycastle/api/v1", api)
            .layer(axum::middleware::from_fn_with_state(log.clone(), watch));

        let send = |method: &str, uri: &str, role: &str| {
            let req = Request::builder()
                .method(method)
                .uri(uri)
                .header("x-test-role", role)
                .body(Body::empty())
                .unwrap();
            app.clone().oneshot(req)
        };

        // 1. Admin Lock call over direct /api/v1: query redacted and bytes suppressed.
        assert_eq!(send("GET", "/api/v1/lock/items?folder=vault-secret&id=k1", "admin").await.unwrap().status(), StatusCode::OK);
        // 2. Admin Lock call over door /{castle}/api/v1: prefix stripped, query redacted, bytes suppressed.
        assert_eq!(send("GET", "/mycastle/api/v1/lock/items?item=secret-key", "admin").await.unwrap().status(), StatusCode::OK);
        // 3. Member private file/thumb/download reads over door route: query redacted and bytes suppressed.
        assert_eq!(send("GET", "/mycastle/api/v1/file?id=People%2Fmom%2FTaxes%2Fw2.pdf", "member").await.unwrap().status(), StatusCode::OK);
        assert_eq!(send("GET", "/mycastle/api/v1/thumb?id=user%2Fmom%2Fphoto.jpg", "member").await.unwrap().status(), StatusCode::OK);
        assert_eq!(send("POST", "/mycastle/api/v1/download", "member").await.unwrap().status(), StatusCode::OK);
        // 4. Ticket download over door route: ticket fingerprinted and bytes suppressed.
        assert_eq!(send("GET", "/mycastle/api/v1/download/deadbeefdeadbeef", "member").await.unwrap().status(), StatusCode::OK);
        // 5. Admin targeting People/mom over /file: query redacted and bytes suppressed even for admin!
        assert_eq!(send("GET", "/api/v1/file?id=People/mom/Taxes/w2.pdf", "admin").await.unwrap().status(), StatusCode::OK);
        // 6. Admin reading Shared file: keeps query and bytes.
        assert_eq!(send("GET", "/api/v1/file?id=Shared/beach.jpg", "admin").await.unwrap().status(), StatusCode::OK);

        let page = log.page(&Filter::default());
        assert_eq!(page.entries.len(), 8);

        let shared = page.entries.iter().find(|e| e.query == "id=Shared/beach.jpg").expect("shared entry");
        assert_eq!(shared.bytes, Some(16));

        for entry in page.entries.iter().filter(|e| e.query != "id=Shared/beach.jpg") {
            assert_eq!(entry.bytes, None, "bytes must be suppressed for {entry:?}");
            assert!(!entry.path.starts_with("/mycastle"), "door prefix must be stripped: {}", entry.path);
        }

        let written = day_files(&dir).iter().map(|(_, f)| std::fs::read_to_string(f).unwrap()).collect::<String>();
        for secret in ["vault-secret", "secret-key", "w2.pdf", "Taxes", "photo.jpg", "deadbeefdeadbeef"] {
            assert!(!written.contains(secret), "{secret} leaked to access log");
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn csv_cells_are_quoted_and_never_formulas() {
        assert_eq!(csv_cell("plain"), "plain");
        assert_eq!(csv_cell("a,b"), "\"a,b\"");
        assert_eq!(csv_cell("say \"hi\""), "\"say \"\"hi\"\"\"");
        assert_eq!(csv_cell("=HYPERLINK(\"x\")"), "\"'=HYPERLINK(\"\"x\"\")\"");
        assert_eq!(csv_cell("-1"), "\"'-1\"");
        assert_eq!(csv_row(&hit("/list", 200, 0)).matches(',').count(), CSV_HEADER.matches(',').count());
    }

    #[test]
    fn sign_in_lines_are_read() {
        let ssh = parse_login("sshd-session", "Accepted publickey for alex from 100.64.0.5 port 51234 ssh2: ED25519 SHA256:abc").unwrap();
        assert_eq!((ssh.ok, ssh.kind, ssh.user.as_str(), ssh.from.as_str(), ssh.method.as_str()), (true, "ssh", "alex", "100.64.0.5", "publickey"));
        let bad = parse_login("sshd", "Failed password for invalid user admin from 203.0.113.9 port 4444 ssh2").unwrap();
        assert_eq!((bad.ok, bad.user.as_str(), bad.from.as_str()), (false, "admin", "203.0.113.9"));
        let bad = parse_login("sshd", "Failed password for root from 203.0.113.9 port 4444 ssh2").unwrap();
        assert_eq!((bad.user.as_str(), bad.method.as_str()), ("root", "password"));
        let invalid = parse_login("sshd", "Invalid user oracle from 198.51.100.4 port 22").unwrap();
        assert_eq!((invalid.ok, invalid.user.as_str(), invalid.from.as_str()), (false, "oracle", "198.51.100.4"));
        assert!(parse_login("sshd", "Received disconnect from 1.2.3.4 port 5: 11: bye").is_none());
        let sudo = parse_login("sudo", "    alex : TTY=pts/0 ; PWD=/home/alex ; USER=root ; COMMAND=/usr/bin/pacman -Syu").unwrap();
        assert_eq!((sudo.ok, sudo.user.as_str(), sudo.from.as_str(), sudo.method.as_str()), (true, "alex", "pts/0", "as root"));
        let sudo = parse_login("sudo", "alex : 3 incorrect password attempts ; TTY=pts/1 ; PWD=/ ; USER=root ; COMMAND=/bin/sh").unwrap();
        assert!(!sudo.ok);
        let su = parse_login("su", "FAILED SU (to root) alex on pts/2").unwrap();
        assert_eq!((su.ok, su.user.as_str(), su.method.as_str()), (false, "alex", "to root"));
        let su = parse_login("su", "(to root) alex on pts/2").unwrap();
        assert!(su.ok);
        let console = parse_login("login", "FAILED LOGIN 1 FROM tty1 FOR alex, Authentication failure").unwrap();
        assert_eq!((console.ok, console.user.as_str(), console.from.as_str()), (false, "alex", "tty1"));
        let unlock = parse_login("castle-signin", "ok service=swaylock user=alex tty=- rhost=- ruser=-").unwrap();
        assert_eq!((unlock.ok, unlock.kind, unlock.user.as_str(), unlock.from.as_str(), unlock.method.as_str()), (true, "unlock", "alex", "", "swaylock"));
        let polkit = parse_login("castle-signin", "ok service=polkit-1 user=alex tty=- rhost=- ruser=alex").unwrap();
        assert_eq!(polkit.kind, "polkit");
        assert!(parse_login("castle-signin", "ok service=sudo user=alex tty=/dev/pts/1 rhost=- ruser=alex").is_none(), "sudo says it itself");
        assert!(parse_login("castle-signin", "something else").is_none());
        let wrong = parse_login("swaylock", "pam_unix(swaylock:auth): authentication failure; logname= uid=1000 euid=1000 tty= ruser= rhost=  user=alex").unwrap();
        assert_eq!((wrong.ok, wrong.kind, wrong.user.as_str()), (false, "unlock", "alex"));
        assert!(parse_login("swaylock", "unlocked").is_none());
        let session = parse_login("systemd-logind", "New session 12 of user alex.").unwrap();
        assert_eq!((session.user.as_str(), session.method.as_str()), ("alex", "session 12"));
        let line = r#"{"MESSAGE":"Accepted password for alex from 10.0.0.2 port 1 ssh2","SYSLOG_IDENTIFIER":"sshd","__REALTIME_TIMESTAMP":"1764500000000000"}"#;
        assert_eq!(journal_login(line).unwrap().at, 1_764_500_000_000);
    }
}

//! The sending side of a backup (backups.rs), run on the device that has the folder: the
//! Castle desktop app runs it with no window, so a 150 GB job does not depend on a browser
//! tab and carries on after the app, the computer or the box restarts.
//!
//! `castled backup-analyze --state <file>` looks at the folder named in the state file,
//! measures the compression sample (sample.rs), keeps both in the file and prints a summary
//! for the app's dialog. `castled backup-send --state <file>`, with the person's session in
//! CASTLE_BACKUP_BEARER (never on the command line), then runs the job:
//!
//! 1. starts it on the box (`POST /backups/new`), which makes its folders;
//! 2. checks the folder against the checksum lists it ships with, and stops on a mismatch;
//! 3. hashes each file (SHA-256, MD5, CRC32 in one read) and sends it in pieces, the SHA-256
//!    said up front so the box refuses anything else before the file gets its name, then
//!    tells the box the file's checksums;
//! 4. asks the box to read everything back from its disk, and waits for the verdict.
//!
//! Everything it learns is kept in the state file as it goes (the job, each file's hashes,
//! the files that landed, the upload under way), so a run that is stopped (a pause, a
//! reboot) picks up where it was: mid-file from where the box is. A box that cannot be
//! reached, is restarting, is moving everyone's files or signed this computer out does not
//! fail the job: the run ends `waiting`, and the desktop app carries it on later. It prints one
//! JSON line per event for the app to show:
//! `{"event":"step"|"progress"|"waiting"|"done"|"failed", ...}`.
//!
//! Only to a box reached straight (`direct_box`: this computer, the home network, the tailnet).
//! The sender talks plain HTTP with the session as a bearer: it has no sealed channel and no
//! device proof (`Castle-Proof`), which is what a castle's door at castle.dogs.red takes
//! (notes/zero-trust.md, "The channel"). Pointed at a door it would hand the session and every
//! file to the relay in the clear, and then hang. So a job that names anything else is refused
//! before a client is made (`NOT_DIRECT`, the job `failed` with those words), and the client
//! follows no redirects, so a box cannot send the session or a file on to another address.

use std::collections::{BTreeMap, BTreeSet};
use std::io::{Read, Seek, SeekFrom};
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::{Value, json};

use crate::backups::{Mode, Route, Step};
use crate::sample::{self, Analysis, SampleResult};
use crate::sums::{self, Hashes};

/// Pieces of a file sent per request: well under the 100 MB Cloudflare takes in one.
pub const PIECE: u64 = 64 * 1024 * 1024;
/// Failed tries in a row, with nothing arriving in between, before the run gives up.
const TRIES: u32 = 6;
const POLL: Duration = Duration::from_secs(1);
/// Progress lines at most this often.
const PROGRESS_EVERY: Duration = Duration::from_millis(500);

/// What a job that names a box reached any other way is refused with. The same words as the
/// desktop app's (app/src-tauri/src/backups.rs NOT_DIRECT), which refuses it first.
pub const NOT_DIRECT: &str = "Folder backup from this computer only goes straight to the box for now: a box on this computer, on the home network, or over Tailscale. This castle is connected through castle.dogs.red (or another public address), where every call must go through the sealed channel, and the background sender cannot use that yet. Nothing was sent. Connect to the box at home or over Tailscale, then back the folder up again.";

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Whether `address` is a box reached straight, with nothing public in between: this computer,
/// the home network, or the tailnet (the app's `directHost`, app/src/lib/box.js; kept the same as
/// `direct_box` in app/src-tauri/src/backups.rs). Everything else is refused, not only
/// castle.dogs.red: a door can live at any public address, and it is always an address with a
/// path (`https://castle.dogs.red/<castle>`), which a box reached straight never has.
///
/// - http or https, no name or password in it, no path, query or fragment;
/// - `localhost`, a `.local` or `.ts.net` name, or a name with no dot (this network's own);
/// - 127.x, 10.x, 172.16-31.x, 192.168.x, and 100.64-127.x (Tailscale);
/// - `::1` and Tailscale's own IPv6 addresses (fd7a:115c:a1e0::/48).
pub fn direct_box(address: &str) -> bool {
    let Ok(url) = reqwest::Url::parse(address.trim()) else { return false };
    let plain = matches!(url.scheme(), "http" | "https") && url.username().is_empty() && url.password().is_none();
    if !plain || !matches!(url.path(), "" | "/") || url.query().is_some() || url.fragment().is_some() {
        return false;
    }
    let Some(host) = url.host_str() else { return false };
    let host = host.trim_start_matches('[').trim_end_matches(']');
    if let Ok(ip) = host.parse::<std::net::Ipv4Addr>() {
        let [a, b, ..] = ip.octets();
        return a == 127 || a == 10 || (a == 192 && b == 168) || (a == 172 && (16..=31).contains(&b)) || (a == 100 && (64..=127).contains(&b));
    }
    if let Ok(ip) = host.parse::<std::net::Ipv6Addr>() {
        let s = ip.segments();
        return ip.is_loopback() || (s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0);
    }
    host == "localhost" || host.ends_with(".local") || host.ends_with(".ts.net") || !host.contains('.')
}

/// A file's hashes, with what the file was like when they were worked out.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Hashed {
    pub modified: u64,
    #[serde(flatten)]
    pub hashes: Hashes,
}

/// The upload under way, so a restart carries on with it.
#[derive(Serialize, Deserialize, Clone, Debug)]
pub struct Current {
    pub path: String,
    pub upload: String,
}

/// Everything about one job on this device, kept in its state file.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct State {
    /// The folder on this device.
    pub source: String,
    #[serde(default, rename = "box")]
    pub box_url: String,
    #[serde(default)]
    pub mode: Mode,
    #[serde(default)]
    pub route: Route,
    /// Where the job's folder goes, and its name there.
    #[serde(default)]
    pub parent: String,
    #[serde(default)]
    pub folder: String,
    #[serde(default)]
    pub compression: String,
    #[serde(default)]
    pub analysis: Option<Analysis>,
    #[serde(default)]
    pub sample: Option<SampleResult>,
    /// analyze and sample, as they went: sent with the job when it starts.
    #[serde(default)]
    pub steps: Vec<Step>,
    #[serde(default)]
    pub job: String,
    #[serde(default)]
    pub place: String,
    #[serde(default)]
    pub checked: bool,
    #[serde(default)]
    pub hashed: BTreeMap<String, Hashed>,
    #[serde(default)]
    pub sent: BTreeSet<String>,
    #[serde(default)]
    pub current: Option<Current>,
    /// running, verified, failed or stopped.
    #[serde(default)]
    pub outcome: String,
    #[serde(default)]
    pub report: String,
    #[serde(default)]
    pub error: String,
}

impl State {
    pub fn load(path: &Path) -> Result<Self, String> {
        let raw = std::fs::read(path).map_err(|e| format!("the job's state could not be read: {e}"))?;
        serde_json::from_slice(&raw).map_err(|e| format!("the job's state is damaged: {e}"))
    }

    pub fn save(&self, path: &Path) -> Result<(), String> {
        let tmp = path.with_extension("tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
        std::fs::rename(&tmp, path).map_err(|e| e.to_string())
    }

    /// The files that go: everything but what the box would not take (and what is under it).
    pub fn files(&self) -> Vec<sample::FileInfo> {
        let Some(a) = &self.analysis else { return Vec::new() };
        a.files.iter().filter(|f| !left_out(a, &f.path)).cloned().collect()
    }

    fn folders(&self) -> Vec<String> {
        let Some(a) = &self.analysis else { return Vec::new() };
        a.folders.iter().filter(|f| !left_out(a, f)).cloned().collect()
    }
}

/// Whether `path` is a name the box refuses, or inside one.
fn left_out(a: &Analysis, path: &str) -> bool {
    a.bad_names.iter().any(|bad| path == bad || path.starts_with(&format!("{bad}/")))
}

fn source_file(root: &Path, inside: &str) -> PathBuf {
    let mut p = root.to_path_buf();
    for part in inside.split('/') {
        p.push(part);
    }
    p
}

// ---------------------------------------------------------------------------------------
// Analyze and sample
// ---------------------------------------------------------------------------------------

/// Looks at the folder and measures the sample, keeping both (and their steps) in `state`.
pub fn analyze(state: &mut State) -> Result<(), String> {
    let root = PathBuf::from(&state.source);
    let started = now_ms();
    let analysis = sample::analyze(&root, crate::valid_name).map_err(|e| format!("the folder could not be read: {e}"))?;
    let mut steps = vec![Step {
        key: "analyze".into(),
        step: "analyze".into(),
        state: "done".into(),
        started,
        ended: now_ms(),
        bytes: analysis.total,
        files: analysis.files.len() as u64,
        detail: format!("{} files in {} folders, {}", analysis.files.len(), analysis.folders.len(), sample::bytes_words(analysis.total)),
        result: json!({ "byType": analysis.by_type.iter().take(12).collect::<Vec<_>>(), "lists": analysis.lists, "leftOut": analysis.bad_names, "linksSkipped": analysis.links_skipped }),
    }];
    let started = now_ms();
    let plan = sample::plan(&analysis.files);
    let (big, rest) = sample::read_plan(&root, &plan).map_err(|e| format!("the sample could not be read: {e}"))?;
    let result = sample::measure(&big, &rest, plan.big_total, plan.rest_total, &analysis.by_type);
    let chosen = result.options.iter().find(|o| o.id == result.recommended);
    steps.push(Step {
        key: "sample".into(),
        step: "sample".into(),
        state: "done".into(),
        started,
        ended: now_ms(),
        bytes: result.sample_in,
        files: plan.slices.len() as u64,
        detail: if result.warning.is_empty() {
            format!("{} recommended: about {} for the whole folder", chosen.map_or("store", |c| c.label.as_str()), sample::bytes_words(chosen.map_or(analysis.total, |c| c.estimate)))
        } else {
            result.warning.clone()
        },
        result: serde_json::to_value(&result).unwrap_or(Value::Null),
    });
    if state.folder.is_empty() {
        state.folder = analysis.name.clone();
    }
    if state.compression.is_empty() {
        state.compression = result.recommended.clone();
    }
    state.analysis = Some(analysis);
    state.sample = Some(result);
    state.steps = steps;
    Ok(())
}

/// What the app's dialog shows: the analysis without its file list, and the sample.
pub fn summary(state: &State) -> Value {
    let a = state.analysis.as_ref();
    json!({
        "name": a.map(|a| a.name.clone()),
        "folder": state.folder,
        "files": a.map_or(0, |a| a.files.len()),
        "folders": a.map_or(0, |a| a.folders.len()),
        "total": a.map_or(0, |a| a.total),
        "byType": a.map(|a| a.by_type.iter().take(12).cloned().collect::<Vec<_>>()),
        "lists": a.map(|a| a.lists.clone()),
        "leftOut": a.map(|a| a.bad_names.clone()),
        "linksSkipped": a.map_or(0, |a| a.links_skipped),
        "sample": state.sample,
        "steps": state.steps,
    })
}

// ---------------------------------------------------------------------------------------
// Talking to the box
// ---------------------------------------------------------------------------------------

/// What went wrong with a call: the box's status and words, or no answer at all.
#[derive(Debug)]
pub struct CallError {
    pub status: Option<u16>,
    pub body: Value,
    pub words: String,
}

impl CallError {
    /// An answer that sending again will not change.
    fn is_final(&self) -> bool {
        matches!(self.status, Some(400 | 401 | 403 | 404 | 413 | 422 | 507))
    }

    /// The box is away or busy rather than saying no: it cannot be reached, it is restarting
    /// or overloaded, everyone's files are being moved, or this computer's session ended.
    /// A run that meets this waits and is carried on later; the job is not failed for it.
    fn is_passing(&self) -> bool {
        match self.status {
            None => true,
            Some(401 | 408 | 429 | 502 | 503 | 504) => true,
            Some(409) => self.words == crate::MOVING,
            Some(code) => (500..600).contains(&code),
        }
    }
}

pub struct BoxClient {
    base: String,
    bearer: String,
    http: reqwest::blocking::Client,
}

impl BoxClient {
    /// Only for a box reached straight (`direct_box`): the session goes with every call, as it is.
    pub fn new(base: &str, bearer: &str) -> Result<Self, String> {
        if !direct_box(base) {
            return Err(NOT_DIRECT.into());
        }
        let http = reqwest::blocking::Client::builder()
            .connect_timeout(Duration::from_secs(15))
            .timeout(Duration::from_secs(15 * 60))
            // A box answers its own calls. Followed, a redirect would carry a file on to
            // whatever address it names.
            .redirect(reqwest::redirect::Policy::none())
            .build()
            .map_err(|e| e.to_string())?;
        Ok(Self { base: format!("{}/api/v1", base.trim_end_matches('/')), bearer: bearer.to_string(), http })
    }

    fn send(&self, req: reqwest::blocking::RequestBuilder) -> Result<Value, CallError> {
        let answer = req.header("Authorization", format!("Bearer {}", self.bearer)).send().map_err(|e| CallError { status: None, body: Value::Null, words: format!("the box could not be reached: {e}") })?;
        let status = answer.status();
        let text = answer.text().unwrap_or_default();
        let body: Value = serde_json::from_str(&text).unwrap_or(Value::Null);
        if status.is_success() {
            return Ok(body);
        }
        let words = body["error"].as_str().map(str::to_string).unwrap_or_else(|| format!("the box said {status}"));
        Err(CallError { status: Some(status.as_u16()), body, words })
    }

    pub fn get(&self, path: &str) -> Result<Value, CallError> {
        self.send(self.http.get(format!("{}{path}", self.base)))
    }

    pub fn post(&self, path: &str, body: &Value) -> Result<Value, CallError> {
        self.send(self.http.post(format!("{}{path}", self.base)).json(body))
    }

    fn put(&self, path: &str, bytes: Vec<u8>) -> Result<Value, CallError> {
        self.send(self.http.put(format!("{}{path}", self.base)).body(bytes))
    }
}

fn query(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if b.is_ascii_alphanumeric() || b"-_.~".contains(&b) {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// The run
// ---------------------------------------------------------------------------------------

/// How a run behaves; the defaults are what `castled backup-send` uses.
pub struct Options {
    pub piece: u64,
    /// Stops the run (as a pause would) once this many bytes went in it: for tests.
    pub stop_after: Option<u64>,
    /// Waits between tries and polls; shorter in tests.
    pub pause: Duration,
}

impl Default for Options {
    fn default() -> Self {
        Self { piece: PIECE, stop_after: None, pause: Duration::from_secs(1) }
    }
}

/// What a run came to, beyond the state file.
#[derive(Debug, Default)]
pub struct Ran {
    /// Where a file already under way was carried on from, when one was.
    pub resumed_at: Option<u64>,
    pub sent_bytes: u64,
}

struct Run<'a> {
    state: State,
    /// Why the box could not be reached (or was busy), when that is what ended the run: the
    /// job then waits to be carried on, rather than failing.
    away: Option<String>,
    file: &'a Path,
    client: BoxClient,
    opts: &'a Options,
    say: &'a mut dyn FnMut(Value),
    ran: Ran,
    last_progress: Instant,
    send_started: Instant,
    total: u64,
    done_bytes: u64,
}

impl Run<'_> {
    fn save(&self) -> Result<(), String> {
        self.state.save(self.file)
    }

    /// A call's failure in words, noting when it was the box being away rather than a no.
    fn noted(&mut self, e: CallError) -> String {
        let words = if e.status == Some(401) { "the box signed this computer out: open Castle and sign in to carry on".to_string() } else { e.words.clone() };
        if e.is_passing() {
            self.away = Some(words.clone());
        }
        words
    }

    fn step(&mut self, step: &Step) -> Result<(), String> {
        (self.say)(json!({ "event": "step", "job": self.state.job, "step": step }));
        let path = format!("/backups/{}/step", self.state.job);
        let body = serde_json::to_value(step).unwrap_or_default();
        let answer = self.retry(|| self.client.post(&path, &body));
        answer.map(|_| ()).map_err(|e| self.noted(e))
    }

    fn progress(&mut self, file: &str, force: bool) {
        if !force && self.last_progress.elapsed() < PROGRESS_EVERY {
            return;
        }
        self.last_progress = Instant::now();
        let secs = self.send_started.elapsed().as_secs_f64().max(0.001);
        (self.say)(json!({ "event": "progress", "job": self.state.job, "step": "send", "file": file, "bytes": self.done_bytes, "total": self.total, "rate": (self.ran.sent_bytes as f64 / secs) as u64 }));
    }

    /// Stops the run where it is, as a pause does: everything so far is kept.
    fn should_stop(&self) -> bool {
        self.opts.stop_after.is_some_and(|n| self.ran.sent_bytes >= n)
    }

    /// Calls `f` until it answers, waiting longer each time, up to TRIES in a row.
    fn retry<T>(&self, mut f: impl FnMut() -> Result<T, CallError>) -> Result<T, CallError> {
        let mut failures = 0;
        loop {
            match f() {
                Ok(v) => return Ok(v),
                Err(e) if e.is_final() || (e.status == Some(409) && !e.is_passing()) => return Err(e),
                Err(e) => {
                    failures += 1;
                    if failures >= TRIES {
                        return Err(e);
                    }
                    std::thread::sleep(self.opts.pause * (1u32 << failures.min(5)));
                }
            }
        }
    }

    /// The folder a file goes into on the box.
    fn parent_of(&self, inside: &str) -> String {
        let dir = inside.rsplit_once('/').map(|(d, _)| d).unwrap_or("");
        match (self.state.route, dir.is_empty()) {
            (_, true) => self.state.place.clone(),
            (Route::Vault, false) => format!("{}/{dir}", self.state.place),
            (Route::Host, false) => format!("{}/{dir}", self.state.place.trim_end_matches(['/', '\\'])),
        }
    }

    /// A file's hashes, worked out again only when it changed since.
    fn hashes_of(&mut self, root: &Path, f: &sample::FileInfo) -> Result<Hashes, String> {
        let path = source_file(root, &f.path);
        let meta = std::fs::metadata(&path).map_err(|e| format!("{} could not be read: {e}", f.path))?;
        let modified = meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64);
        if let Some(h) = self.state.hashed.get(&f.path) {
            if h.hashes.size == meta.len() && h.modified == modified {
                return Ok(h.hashes.clone());
            }
        }
        let hashes = sums::hash_file(&path, |_| {}, &|| false).map_err(|e| format!("{} could not be read: {e}", f.path))?;
        self.state.hashed.insert(f.path.clone(), Hashed { modified, hashes: hashes.clone() });
        Ok(hashes)
    }

    /// Checks the folder against the lists it ships with. A mismatch ends the job: the
    /// source is damaged, and a backup of it would keep the damage.
    fn check_source(&mut self) -> Result<(), String> {
        let root = PathBuf::from(&self.state.source);
        let analysis = self.state.analysis.clone().unwrap_or_default();
        let mut step = Step { key: "source-check".into(), step: "source-check".into(), state: "running".into(), started: now_ms(), ..Step::default() };
        if analysis.lists.is_empty() {
            step.state = "skipped".into();
            step.ended = now_ms();
            step.detail = "the folder has no checksum lists".into();
            return self.step(&step);
        }
        step.detail = format!("checking against {}", analysis.lists.join(", "));
        self.step(&step)?;
        let by_path: BTreeMap<String, sample::FileInfo> = analysis.files.iter().map(|f| (f.path.to_lowercase(), f.clone())).collect();
        let (mut checked, mut bytes) = (0u64, 0u64);
        let mut problems: Vec<String> = Vec::new();
        let mut per_list = Vec::new();
        for list in &analysis.lists {
            let Some(algo) = sums::list_kind(list.rsplit('/').next().unwrap_or(list)) else { continue };
            let text = std::fs::read(source_file(&root, list)).map(|b| String::from_utf8_lossy(&b).into_owned()).map_err(|e| format!("{list} could not be read: {e}"))?;
            let lines = sums::parse_list(algo, &text);
            let mut ok = 0u64;
            for line in &lines {
                let Some(target) = sums::resolve(list, &line.name) else {
                    problems.push(format!("{list} line {} points outside the folder", line.line));
                    continue;
                };
                // Windows does not mind case in names, and lists made there do not either.
                let Some(file) = by_path.get(&target.to_lowercase()).cloned() else {
                    problems.push(format!("{target} is in {list} but not in the folder"));
                    continue;
                };
                let hashes = self.hashes_of(&root, &file)?;
                checked += 1;
                bytes += hashes.size;
                self.done_bytes = bytes;
                self.progress(&file.path, false);
                if algo.of(&hashes).eq_ignore_ascii_case(&line.want) {
                    ok += 1;
                } else {
                    problems.push(format!("{} does not match its {}: the source is damaged", file.path, algo.name()));
                }
            }
            per_list.push(json!({ "list": list, "algo": algo, "lines": lines.len(), "ok": ok }));
        }
        self.save()?;
        step.ended = now_ms();
        step.files = checked;
        step.bytes = bytes;
        step.result = json!({ "lists": per_list, "problems": problems.iter().take(50).collect::<Vec<_>>() });
        if let Some(first) = problems.first() {
            step.state = "failed".into();
            step.detail = if problems.len() > 1 { format!("{first} (and {} more)", problems.len() - 1) } else { first.clone() };
            let why = step.detail.clone();
            self.step(&step)?;
            return Err(why);
        }
        step.state = "done".into();
        step.detail = format!("{checked} files match {}", analysis.lists.join(", "));
        self.state.checked = true;
        self.step(&step)?;
        self.save()
    }

    /// Tells the box a file landed. Answers false when the box does not have it.
    fn tell_landed(&mut self, inside: &str, h: &Hashes) -> Result<bool, String> {
        let body = json!({ "path": inside, "size": h.size, "sha256": h.sha256, "md5": h.md5 });
        let answer = self.retry(|| self.client.post(&format!("/backups/{}/file", self.state.job), &body));
        match answer {
            Ok(_) => Ok(true),
            Err(e) if e.status == Some(404) => Ok(false),
            Err(e) => Err(self.noted(e)),
        }
    }

    /// Sends one file (or carries on with it) until the box has it under its name. An upload
    /// the box no longer knows (it restarted mid-file, and keeps uploads in memory) is begun
    /// again once.
    fn send_file(&mut self, root: &Path, f: &sample::FileInfo) -> Result<(), String> {
        match self.send_file_once(root, f) {
            Err(e) if e == UPLOAD_GONE => self.send_file_once(root, f),
            other => other,
        }
    }

    fn send_file_once(&mut self, root: &Path, f: &sample::FileInfo) -> Result<(), String> {
        let h = self.hashes_of(root, f)?;
        self.save()?;
        let name = f.path.rsplit('/').next().unwrap_or(&f.path).to_string();
        let parent = self.parent_of(&f.path);
        // An upload under way for this file: carry on from where the box is.
        let mut upload = String::new();
        let mut at = 0u64;
        if let Some(cur) = self.state.current.clone().filter(|c| c.path == f.path) {
            match self.client.get(&format!("/upload/parts/{}", cur.upload)) {
                Ok(seen) if seen["done"] == true => {
                    return self.landed(f, &h, &seen["node"], &name, &parent);
                }
                Ok(seen) if seen["error"].is_string() => {}
                Ok(seen) => {
                    upload = cur.upload.clone();
                    at = seen["got"].as_u64().unwrap_or(0);
                    self.ran.resumed_at = Some(at);
                }
                Err(_) => {}
            }
            if upload.is_empty() && self.tell_landed(&f.path, &h)? {
                return self.finish_file(f, &h);
            }
        }
        if h.size == 0 {
            // An empty file goes up in one request: unless it already did, and the run that
            // sent it stopped before keeping that (a second one would land as "name (2)").
            if self.tell_landed(&f.path, &h)? {
                return self.finish_file(f, &h);
            }
            let route = if self.state.route == Route::Host { "/host/upload" } else { "/upload" };
            let path = format!("{route}?parent={}&name={}&size=0&job={}", query(&parent), query(&name), query(&self.state.job));
            let answer = self.retry(|| self.client.put(&path, Vec::new()));
            let node = answer.map_err(|e| self.noted(e))?;
            return self.landed(f, &h, &node, &name, &parent);
        }
        if upload.is_empty() {
            let start = json!({
                "parent": parent, "name": name, "size": h.size, "sha256": h.sha256,
                "route": if self.state.route == Route::Host { "host" } else { "vault" },
                "job": self.state.job, "batch": self.state.job, "batchName": self.state.folder,
            });
            let answer = self.retry(|| self.client.post("/upload/parts/start", &start));
            let begun = answer.map_err(|e| self.noted(e))?;
            upload = begun["id"].as_str().unwrap_or_default().to_string();
            self.state.current = Some(Current { path: f.path.clone(), upload: upload.clone() });
            self.save()?;
        }
        let mut file = std::fs::File::open(source_file(root, &f.path)).map_err(|e| format!("{} could not be read: {e}", f.path))?;
        let mut failures = 0u32;
        let base_done = self.done_bytes;
        loop {
            if self.should_stop() {
                return Err(STOPPED.into());
            }
            let answer = if at < h.size {
                let len = (h.size - at).min(self.opts.piece);
                let mut piece = vec![0u8; len as usize];
                file.seek(SeekFrom::Start(at)).and_then(|_| file.read_exact(&mut piece)).map_err(|e| format!("{} could not be read: {e}", f.path))?;
                self.client.put(&format!("/upload/parts/{upload}?at={at}"), piece)
            } else {
                self.client.get(&format!("/upload/parts/{upload}"))
            };
            let seen = match answer {
                Ok(seen) => seen,
                Err(e) if e.status == Some(409) && e.body["got"].is_u64() => e.body,
                Err(e) if e.status == Some(404) => {
                    // The box has forgotten this upload (it restarted): begin the file again.
                    self.state.current = None;
                    self.save()?;
                    return Err(UPLOAD_GONE.into());
                }
                Err(e) if e.is_final() => return Err(format!("{}: {}", f.path, self.noted(e))),
                Err(e) => {
                    failures += 1;
                    if failures >= TRIES {
                        return Err(format!("{}: {}", f.path, self.noted(e)));
                    }
                    std::thread::sleep(self.opts.pause * (1u32 << failures.min(5)));
                    match self.client.get(&format!("/upload/parts/{upload}")) {
                        Ok(seen) => seen,
                        Err(_) => continue,
                    }
                }
            };
            if let Some(why) = seen["error"].as_str() {
                return Err(format!("{}: {why}", f.path));
            }
            if seen["done"] == true {
                self.ran.sent_bytes += h.size.saturating_sub(at);
                self.done_bytes = base_done + h.size;
                return self.landed(f, &h, &seen["node"], &name, &parent);
            }
            let got = seen["got"].as_u64().unwrap_or(at);
            if got > at {
                failures = 0;
                self.ran.sent_bytes += got - at;
            }
            at = got;
            self.done_bytes = base_done + at;
            self.progress(&f.path, false);
            if seen["finishing"] == true {
                std::thread::sleep(self.opts.pause);
            }
        }
    }

    /// The box added the file: it must have the name it was sent with (a folder made for
    /// this job holds nothing else), then the box is told its checksums.
    fn landed(&mut self, f: &sample::FileInfo, h: &Hashes, node: &Value, name: &str, parent: &str) -> Result<(), String> {
        let got_name = node["name"].as_str().unwrap_or(name);
        if got_name != name {
            return Err(format!("{} landed as {got_name} in {parent}: something else had its name", f.path));
        }
        if !self.tell_landed(&f.path, h)? {
            return Err(format!("{} landed but the box cannot find it", f.path));
        }
        self.finish_file(f, h)
    }

    fn finish_file(&mut self, f: &sample::FileInfo, _h: &Hashes) -> Result<(), String> {
        self.state.sent.insert(f.path.clone());
        self.state.current = None;
        self.save()
    }

    fn send_all(&mut self) -> Result<(), String> {
        let root = PathBuf::from(&self.state.source);
        let files = self.state.files();
        self.total = files.iter().map(|f| f.size).sum();
        self.done_bytes = files.iter().filter(|f| self.state.sent.contains(&f.path)).map(|f| f.size).sum();
        let mut step = Step { key: "send".into(), step: "send".into(), state: "running".into(), started: now_ms(), bytes: self.done_bytes, files: self.state.sent.len() as u64, detail: "hashing and sending".into(), ..Step::default() };
        self.step(&step)?;
        self.send_started = Instant::now();
        for f in &files {
            if self.state.sent.contains(&f.path) {
                continue;
            }
            self.progress(&f.path, true);
            if let Err(e) = self.send_file(&root, f) {
                // Stopped, or the box is away: the job is not over, so nothing says it failed.
                if e != STOPPED && self.away.is_none() {
                    step.state = "failed".into();
                    step.ended = now_ms();
                    step.detail = e.clone();
                    step.bytes = self.done_bytes;
                    step.files = self.state.sent.len() as u64;
                    let _ = self.step(&step);
                }
                return Err(e);
            }
            self.done_bytes = files.iter().filter(|f| self.state.sent.contains(&f.path)).map(|f| f.size).sum();
            self.progress(&f.path, true);
        }
        let secs = self.send_started.elapsed().as_secs_f64().max(0.001);
        step.state = "done".into();
        step.ended = now_ms();
        step.bytes = self.total;
        step.files = files.len() as u64;
        step.detail = format!("{} files, {}, hashed (SHA-256 + MD5) and sent", files.len(), sample::bytes_words(self.total));
        step.result = json!({ "rate": (self.ran.sent_bytes as f64 / secs) as u64 });
        self.step(&step)
    }

    fn verify(&mut self) -> Result<(), String> {
        let job = self.state.job.clone();
        let answer = self.retry(|| self.client.get(&format!("/backups/{job}")));
        let seen = answer.map_err(|e| self.noted(e))?;
        if seen["state"] == crate::backups::SENDING {
            let answer = self.retry(|| self.client.post(&format!("/backups/{job}/verify"), &json!({})));
            answer.map_err(|e| self.noted(e))?;
        }
        // Asked again once in this run (the box restarted mid read-back); a second time it is
        // the place not being there (an unplugged drive): the job waits, and is asked later.
        let mut asked_again = false;
        loop {
            let answer = self.retry(|| self.client.get(&format!("/backups/{job}")));
            let seen = answer.map_err(|e| self.noted(e))?;
            let state = seen["state"].as_str().unwrap_or_default().to_string();
            (self.say)(json!({ "event": "progress", "job": job, "step": "verify", "bytes": seen["verify"]["bytes"], "total": seen["verify"]["total"], "waiting": seen["verify"]["waiting"] }));
            if state == crate::backups::VERIFIED {
                self.state.outcome = "verified".into();
                self.state.report = seen["report"].as_str().unwrap_or_default().to_string();
                return self.save();
            }
            if state == crate::backups::FAILED || state == crate::backups::STOPPED {
                return Err(seen["error"].as_str().unwrap_or("the box could not verify it").to_string());
            }
            if state == crate::backups::SENDING && seen["verify"].is_null() {
                let why = seen["error"].as_str().unwrap_or_default();
                if asked_again && !why.is_empty() {
                    self.away = Some(why.to_string());
                    return Err(why.to_string());
                }
                asked_again = true;
                // The box restarted mid read-back: ask again.
                let answer = self.retry(|| self.client.post(&format!("/backups/{job}/verify"), &json!({})));
                answer.map_err(|e| self.noted(e))?;
            }
            std::thread::sleep(self.opts.pause.min(POLL));
        }
    }

    fn start_job(&mut self) -> Result<(), String> {
        let a = self.state.analysis.clone().unwrap_or_default();
        let files = self.state.files();
        let body = json!({
            "mode": self.state.mode, "route": self.state.route, "parent": self.state.parent, "folder": self.state.folder,
            "source": self.state.source, "filesTotal": files.len(), "bytesTotal": files.iter().map(|f| f.size).sum::<u64>(),
            "folders": self.state.folders(), "compression": self.state.compression, "sample": self.state.sample,
            "lists": a.lists, "leftOut": a.bad_names, "steps": self.state.steps,
        });
        let answer = self.client.post("/backups/new", &body);
        let job = answer.map_err(|e| self.noted(e))?;
        self.state.job = job["id"].as_str().unwrap_or_default().to_string();
        self.state.place = job["place"].as_str().unwrap_or_default().to_string();
        if self.state.job.is_empty() {
            return Err("the box did not start the job".into());
        }
        (self.say)(json!({ "event": "started", "job": self.state.job, "place": self.state.place }));
        self.save()
    }
}

const STOPPED: &str = "stopped";
/// Said inside a run when the box no longer knows the upload under way.
const UPLOAD_GONE: &str = "the box no longer knows this upload";

/// Runs (or carries on with) the job in the state file at `file`.
pub fn run(file: &Path, bearer: &str, opts: &Options, say: &mut dyn FnMut(Value)) -> Result<Ran, String> {
    let mut state = State::load(file)?;
    if state.box_url.is_empty() {
        return Err("the state file names no box".into());
    }
    if matches!(state.outcome.as_str(), "verified" | "failed") {
        return Ok(Ran::default());
    }
    // Before anything else is done, and before any client exists: the session and the files go
    // nowhere but a box reached straight. The job ends failed, in words the app shows as they are.
    if !direct_box(&state.box_url) {
        state.outcome = "failed".into();
        state.error = NOT_DIRECT.into();
        let _ = state.save(file);
        say(json!({ "event": "failed", "job": state.job, "error": NOT_DIRECT }));
        return Err(NOT_DIRECT.into());
    }
    if state.analysis.is_none() {
        analyze(&mut state)?;
    }
    state.outcome = "running".into();
    state.error.clear();
    let client = BoxClient::new(&state.box_url, bearer)?;
    let mut run = Run { state, away: None, file, client, opts, say, ran: Ran::default(), last_progress: Instant::now(), send_started: Instant::now(), total: 0, done_bytes: 0 };
    run.save()?;
    let result = (|| {
        if run.state.job.is_empty() {
            run.start_job()?;
        }
        if !run.state.checked {
            run.check_source()?;
        }
        run.send_all()?;
        run.verify()
    })();
    match result {
        Ok(()) => {
            (run.say)(json!({ "event": "done", "job": run.state.job, "state": "verified", "report": run.state.report }));
            Ok(run.ran)
        }
        Err(e) if e == STOPPED => {
            run.state.outcome = "stopped".into();
            run.save()?;
            (run.say)(json!({ "event": "paused", "job": run.state.job }));
            Ok(run.ran)
        }
        // The box is away or busy: everything so far is kept, and the app carries the job on
        // when it can (app/src-tauri/src/backups.rs tries waiting jobs every few minutes).
        Err(e) if run.away.is_some() => {
            run.state.outcome = "waiting".into();
            run.state.error = e.clone();
            run.save()?;
            (run.say)(json!({ "event": "waiting", "job": run.state.job, "error": e }));
            Ok(run.ran)
        }
        Err(e) => {
            run.state.outcome = "failed".into();
            run.state.error = e.clone();
            let _ = run.save();
            (run.say)(json!({ "event": "failed", "job": run.state.job, "error": e }));
            Err(e)
        }
    }
}

fn state_flag(args: impl Iterator<Item = String>) -> Result<PathBuf, String> {
    let mut args = args;
    let mut state = None;
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--state" => state = Some(PathBuf::from(value)),
            _ => return Err(format!("unknown flag {flag}")),
        }
    }
    state.ok_or_else(|| "usage: --state <file>".to_string())
}

/// `castled backup-analyze --state <file>`: prints the summary line.
pub fn analyze_command(args: impl Iterator<Item = String>) -> Result<(), String> {
    let file = state_flag(args)?;
    let mut state = State::load(&file)?;
    analyze(&mut state)?;
    state.save(&file)?;
    println!("{}", json!({ "event": "analyzed", "summary": summary(&state) }));
    Ok(())
}

/// `castled backup-send --state <file>`, the session in CASTLE_BACKUP_BEARER.
pub fn send_command(args: impl Iterator<Item = String>) -> Result<(), String> {
    let file = state_flag(args)?;
    let bearer = std::env::var("CASTLE_BACKUP_BEARER").map_err(|_| "CASTLE_BACKUP_BEARER holds the session to send with".to_string())?;
    let mut say = |line: Value| {
        use std::io::Write;
        let mut out = std::io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    };
    run(&file, &bearer, &Options::default(), &mut say).map(|_| ())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The same lists as app/src-tauri/src/backups.rs: both must refuse the same addresses.
    const STRAIGHT: [&str; 16] = [
        "http://127.0.0.1:8787",
        "http://127.0.0.1:8787/",
        "http://localhost:8787",
        "http://[::1]:8787",
        "http://192.168.1.20:8787",
        "http://10.0.0.5:8787",
        "http://172.16.4.2:8787",
        "http://172.31.255.254",
        "http://100.64.0.1:8787",
        "http://100.101.102.103:8787",
        "https://box.tail1234.ts.net",
        "https://BOX.Tail1234.TS.net/",
        "http://castle.local:8787",
        "http://nas:8787",
        "http://[fd7a:115c:a1e0::1234]:8787",
        "  http://192.168.1.20:8787  ",
    ];
    const NOT_STRAIGHT: [&str; 26] = [
        // A castle's door, and castle.dogs.red itself.
        "https://castle.dogs.red/home",
        "https://castle.dogs.red/home/",
        "https://castle.dogs.red",
        "https://c.dogs.red/sams-place",
        "http://castle.dogs.red/home",
        // A door anywhere else: any public name or address, and any address with a path.
        "https://relay.example.com/home",
        "https://box.example.com",
        "http://8.8.8.8:8787",
        "http://192.168.1.20:8787/home",
        "https://box.tail1234.ts.net/castle",
        "http://127.0.0.1:8787/?next=https://castle.dogs.red",
        "http://127.0.0.1:8787/#x",
        // Just outside the private and Tailscale ranges.
        "http://172.32.0.1",
        "http://172.15.0.1",
        "http://100.128.0.1",
        "http://100.63.255.255",
        "http://192.169.1.1",
        "http://[2001:db8::1]:8787",
        "http://[::ffff:8.8.8.8]",
        // Names made to look like a box at home.
        "https://192.168.1.20.example.com",
        "https://localhost.example.com",
        "https://evil-ts.net",
        "https://box.ts.net.example.com",
        "http://127.0.0.1@castle.dogs.red",
        "http://user:pass@192.168.1.20:8787",
        "ftp://192.168.1.20",
    ];

    #[test]
    fn only_a_box_reached_straight_is_sent_to() {
        for address in STRAIGHT {
            assert!(direct_box(address), "{address} is reached straight");
        }
        for address in NOT_STRAIGHT {
            assert!(!direct_box(address), "{address} must be refused");
        }
        for address in ["", "castle.dogs.red/home", "not an address", "http://", "//192.168.1.20"] {
            assert!(!direct_box(address), "{address:?} is no address at all");
        }
    }

    #[test]
    fn the_refusal_says_what_works_and_that_nothing_was_sent() {
        for words in ["home network", "Tailscale", "castle.dogs.red", "sealed channel", "Nothing was sent"] {
            assert!(NOT_DIRECT.contains(words), "{words}");
        }
    }

    #[test]
    fn no_client_is_made_for_a_door() {
        for address in NOT_STRAIGHT {
            let refused = BoxClient::new(address, "the-session").err();
            assert_eq!(refused.as_deref(), Some(NOT_DIRECT), "{address}");
        }
        assert!(BoxClient::new("http://127.0.0.1:8787", "the-session").is_ok());
    }

    #[test]
    fn a_job_for_a_door_fails_before_anything_is_read_or_sent() {
        let dir = std::env::temp_dir().join(format!("castle-backup-send-door-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        for (n, address) in ["https://castle.dogs.red/home", "https://relay.example.com/home", "https://box.example.com"].iter().enumerate() {
            let file = dir.join(format!("{n}.json"));
            // The folder is not even there: a run that got as far as reading it would say so.
            let state = State { source: dir.join("not-there").to_string_lossy().into_owned(), box_url: address.to_string(), outcome: "running".into(), ..State::default() };
            state.save(&file).unwrap();
            let mut said = Vec::new();
            let ran = run(&file, "the-session", &Options::default(), &mut |line| said.push(line));
            assert_eq!(ran.err().as_deref(), Some(NOT_DIRECT), "{address}");
            // The app hears it as the job failing, in the same words, and nothing else.
            assert_eq!(said.len(), 1, "{said:?}");
            assert_eq!((said[0]["event"].as_str(), said[0]["error"].as_str()), (Some("failed"), Some(NOT_DIRECT)));
            // Kept as failed: the app does not start it again, and forgets the session.
            let kept = State::load(&file).unwrap();
            assert_eq!((kept.outcome.as_str(), kept.error.as_str()), ("failed", NOT_DIRECT));
            assert!(kept.job.is_empty() && kept.analysis.is_none(), "it never started");
            // Asked again (the app starting up): still over, and nothing more is said.
            let mut again = Vec::new();
            assert!(run(&file, "the-session", &Options::default(), &mut |line| again.push(line)).is_ok());
            assert!(again.is_empty());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }
}

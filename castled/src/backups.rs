//! Backups: a folder from a device backed up or copied into Castle, every file checked end to
//! end, and what happened kept for good.
//!
//! A job is started by the device that has the folder (the desktop app runs `castled
//! backup-send`, backup_send.rs; a browser does the same from Storage). Before anything is
//! sent, the device has looked at the folder and measured a compression sample (sample.rs),
//! and the person chose Back up or Copy and where it goes. `POST /backups/new` checks the
//! place (it must fit, and take new files), makes the job's folder and its folders inside,
//! and answers the job. The device then checks the folder against the checksum lists it
//! ships with, and sends each file through the uploads in pieces (parts.rs), which already
//! refuse a file whose size or SHA-256 is not what the device said. After each file lands
//! the device tells the box its SHA-256 and MD5 (`POST /backups/{id}/file`).
//!
//! When everything has landed, `POST /backups/{id}/verify` has the box read every file back
//! from the disk it was written to (not from what arrived) and compare it with what the
//! device worked out. Only then does it write SHA256SUMS, MD5SUMS and castle-manifest.json
//! beside the data, and for Back up make it all read-only where the drive keeps that. "Verify
//! again" (`{ "again": true }`) re-reads a finished job against its SHA256SUMS.
//!
//! One read-back runs at a time on the box, so two never fight over a disk. A job waiting
//! for another person's says only "another person's transfer": no name, file or size.
//!
//! Every job is strictly its starter's. Nobody else sees it, the owner included: not in the
//! list, not by id (someone else's is "not found", the same as none), not its steps, not its
//! files. Its uploads are kept from the owner's view of Transfers too (transfers.rs
//! `mine_only`), and its calls are recorded without what they carried (main.rs). This is
//! stricter than ordinary transfers, which the owner sees unless a person opts out.
//!
//! What happened is kept in one append-only file in the box's private security folder, a
//! line per event, each carrying the hash of the line before it (as transfers.rs does), so a
//! line changed or removed shows. The jobs are read back from it when the box starts: a box
//! that restarts mid-job loses nothing but the read-back under way, which is asked for again.

use std::collections::{BTreeMap, HashMap};
use std::io::{Read, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Mutex};
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use axum::body::Bytes;
use axum::extract::{Extension, Path as UrlPath, Query, State};
use axum::http::StatusCode;
use axum::Json;
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use sha2::{Digest, Sha256};

use crate::{ApiError, ApiResult, AppState, Caller, MASTER_OFF, Shared, Who, sample, sums};

const LOG_FILE: &str = "backups.log";
const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const MAX_TEXT: usize = 1024;
/// What a step's result may hold, written out.
const MAX_RESULT: usize = 64 * 1024;
/// Folders one job may make inside its own.
const MAX_FOLDERS: usize = 100_000;
/// Said to whoever waits behind someone else's read-back: nothing about it.
pub const ANOTHER: &str = "another person's transfer";
/// Said while the Owner moves the storage root (storage.rs): nothing about whose files.
const MOVING_WAIT: &str = "waiting for everyone's files to finish moving";
/// How often a waiting read-back looks whether the disk is free.
const WAIT_STEP: Duration = Duration::from_millis(250);
/// Room kept on top of the files themselves: the sums, the manifest, the drive's own needs.
const ROOM: u64 = 1024 * 1024;
const ROOM_PER_FILE: u64 = 512;

pub const SHA256SUMS: &str = "SHA256SUMS";
pub const MD5SUMS: &str = "MD5SUMS";
pub const MANIFEST: &str = "castle-manifest.json";

/// The steps a device reports; the box adds verify, sums and done.
const DEVICE_STEPS: [&str; 4] = ["analyze", "sample", "source-check", "send"];

pub const SENDING: &str = "sending";
pub const VERIFYING: &str = "verifying";
pub const VERIFIED: &str = "verified";
pub const FAILED: &str = "failed";
pub const STOPPED: &str = "stopped";

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// One line, no control characters, bounded.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Mode {
    /// Copy, keep the checksums, make it read-only.
    #[default]
    Backup,
    Copy,
}

#[derive(Serialize, Deserialize, Clone, Copy, PartialEq, Eq, Debug, Default)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    /// Into the vault (My Drive).
    #[default]
    Vault,
    /// Into a folder on the box's computer (its drives): needs Master.
    Host,
}

/// What a job is, as it was started.
#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Info {
    pub name: String,
    pub mode: Mode,
    /// Where the folder was on the device, as the device said.
    pub source: String,
    pub device: String,
    pub route: Route,
    /// The job's folder: a vault path, or a path on the box's computer.
    pub place: String,
    pub files_total: u64,
    pub bytes_total: u64,
    /// The compression chosen after the sample. Phase 1 sends files as they are.
    pub compression: String,
    /// The sample's result (sample.rs), kept as the device measured it.
    #[serde(default)]
    pub sample: Value,
    /// Checksum lists the folder shipped with.
    #[serde(default)]
    pub lists: Vec<String>,
    /// Items the box would not take, left out (with the person's say-so).
    #[serde(default)]
    pub left_out: Vec<String>,
    /// A folder already on the box, checked against its own lists (`POST /backups/adopt`).
    #[serde(default, skip_serializing_if = "std::ops::Not::not")]
    pub adopted: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Step {
    /// Steps replace the one with the same key; a timeline is in the order keys first came.
    #[serde(default)]
    pub key: String,
    pub step: String,
    /// running, done, failed or skipped.
    pub state: String,
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub ended: u64,
    #[serde(default)]
    pub bytes: u64,
    #[serde(default)]
    pub files: u64,
    /// In words.
    #[serde(default)]
    pub detail: String,
    #[serde(default)]
    pub result: Value,
}

/// A file that landed, with what the device worked out for it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Landed {
    pub path: String,
    pub size: u64,
    pub sha256: String,
    pub md5: String,
}

/// The names the sums and manifest were written under (free names, beside the data).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Written {
    pub sha256: String,
    pub md5: String,
    pub manifest: String,
}

/// A read-back under way: how far, and what it waits for.
#[derive(Default)]
struct Live {
    running: AtomicBool,
    bytes: AtomicU64,
    total: AtomicU64,
    waiting: Mutex<String>,
}

struct Job {
    id: String,
    person: String,
    created: u64,
    updated: u64,
    info: Info,
    steps: Vec<Step>,
    files: BTreeMap<String, Landed>,
    state: String,
    report: String,
    error: String,
    written: Written,
    live: Arc<Live>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct VerifyView {
    pub bytes: u64,
    pub total: u64,
    /// Empty, or what the read-back waits for ("another person's transfer").
    pub waiting: String,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    #[serde(flatten)]
    pub info: Info,
    pub created: u64,
    pub updated: u64,
    pub state: String,
    pub files_landed: u64,
    pub bytes_landed: u64,
    pub steps: Vec<Step>,
    pub report: String,
    pub error: String,
    pub written: Written,
    pub verify: Option<VerifyView>,
    /// The paths that landed, when asked for one job (`GET /backups/{id}?files=1`).
    #[serde(skip_serializing_if = "Option::is_none")]
    pub landed: Option<Vec<String>>,
}

impl Job {
    fn view(&self, with_files: bool) -> JobView {
        let running = self.live.running.load(Ordering::SeqCst);
        JobView {
            id: self.id.clone(),
            info: self.info.clone(),
            created: self.created,
            updated: self.updated,
            state: self.state.clone(),
            files_landed: self.files.len() as u64,
            bytes_landed: self.files.values().map(|f| f.size).sum(),
            steps: self.steps.clone(),
            report: self.report.clone(),
            error: self.error.clone(),
            written: self.written.clone(),
            verify: running.then(|| VerifyView {
                bytes: self.live.bytes.load(Ordering::SeqCst),
                total: self.live.total.load(Ordering::SeqCst),
                waiting: self.live.waiting.lock().map(|w| w.clone()).unwrap_or_default(),
            }),
            landed: with_files.then(|| self.files.keys().cloned().collect()),
        }
    }

    fn put_step(&mut self, mut step: Step) {
        if step.key.is_empty() {
            step.key = step.step.clone();
        }
        match self.steps.iter_mut().find(|s| s.key == step.key) {
            Some(old) => *old = step,
            None => self.steps.push(step),
        }
    }
}

/// One line of the history.
#[derive(Serialize, Deserialize, Clone, Debug)]
struct Line {
    seq: u64,
    at: u64,
    job: String,
    person: String,
    /// created, step, file or state.
    what: String,
    data: Value,
    prev: String,
    hash: String,
}

fn line_hash(line: &Line) -> String {
    let mut body = line.clone();
    body.hash = String::new();
    sums::hex(&Sha256::digest(serde_json::to_string(&body).unwrap_or_default().as_bytes()))
}

struct Chain {
    seq: u64,
    head: String,
}

#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub intact: bool,
    pub entries: u64,
    pub broken_at: Option<u64>,
}

pub struct Backups {
    file: PathBuf,
    chain: Mutex<Chain>,
    jobs: Mutex<HashMap<String, Job>>,
    /// Whose read-back has the disk now.
    disk: Mutex<Option<String>>,
}

/// A state change, as the history keeps it.
#[derive(Serialize, Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct StateData {
    state: String,
    #[serde(default)]
    report: String,
    #[serde(default)]
    error: String,
    #[serde(default)]
    written: Option<Written>,
}

fn apply(jobs: &mut HashMap<String, Job>, line: &Line) {
    if line.what == "created" {
        let Ok(info) = serde_json::from_value::<Info>(line.data.clone()) else { return };
        jobs.insert(
            line.job.clone(),
            Job {
                id: line.job.clone(),
                person: line.person.clone(),
                created: line.at,
                updated: line.at,
                info,
                steps: Vec::new(),
                files: BTreeMap::new(),
                state: SENDING.into(),
                report: String::new(),
                error: String::new(),
                written: Written::default(),
                live: Arc::default(),
            },
        );
        return;
    }
    let Some(job) = jobs.get_mut(&line.job) else { return };
    job.updated = line.at;
    match line.what.as_str() {
        "step" => {
            if let Ok(step) = serde_json::from_value::<Step>(line.data.clone()) {
                job.put_step(step);
            }
        }
        "file" => {
            if let Ok(file) = serde_json::from_value::<Landed>(line.data.clone()) {
                job.files.insert(file.path.clone(), file);
            }
        }
        "state" => {
            if let Ok(s) = serde_json::from_value::<StateData>(line.data.clone()) {
                job.state = s.state;
                job.report = s.report;
                job.error = s.error;
                if let Some(w) = s.written {
                    job.written = w;
                }
            }
        }
        _ => {}
    }
}

impl Backups {
    /// `dir` is the box's private security folder.
    pub fn open(dir: PathBuf) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(LOG_FILE);
        let mut jobs = HashMap::new();
        let mut count = 0u64;
        let mut head = GENESIS.to_string();
        if let Ok(f) = std::fs::File::open(&file) {
            use std::io::BufRead;
            for text in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if text.trim().is_empty() {
                    continue;
                }
                count += 1;
                if let Ok(line) = serde_json::from_str::<Line>(&text) {
                    apply(&mut jobs, &line);
                    head = line.hash;
                }
            }
        }
        let me = Arc::new(Self { file, chain: Mutex::new(Chain { seq: count, head }), jobs: Mutex::new(jobs), disk: Mutex::new(None) });
        // A read-back the box was in the middle of when it stopped is asked for again.
        let cut: Vec<(String, String, bool, bool)> = me.jobs.lock().unwrap().values().filter(|j| j.state == VERIFYING).map(|j| (j.id.clone(), j.person.clone(), !j.written.sha256.is_empty(), j.info.adopted)).collect();
        for (id, person, finished_before, adopted) in cut {
            // An adopted folder has no device to send it or ask again, and a first read-back
            // would write sums into it: it is over, to be checked again as a new one.
            let (state, error) = if finished_before {
                (VERIFIED, "")
            } else if adopted {
                (FAILED, "the box restarted while checking this folder: check it again")
            } else {
                (SENDING, "the box restarted while reading the files back: verify again")
            };
            let _ = me.append(&id, &person, "state", json!(StateData { state: state.into(), error: error.into(), ..StateData::default() }));
        }
        Ok(me)
    }

    /// Writes one line and applies it.
    fn append(&self, job: &str, person: &str, what: &str, data: Value) -> std::io::Result<()> {
        let mut chain = self.chain.lock().map_err(|_| std::io::Error::other("busy"))?;
        let mut line = Line { seq: chain.seq + 1, at: now_ms(), job: job.into(), person: person.into(), what: what.into(), data, prev: chain.head.clone(), hash: String::new() };
        line.hash = line_hash(&line);
        let text = serde_json::to_string(&line).map_err(std::io::Error::other)?;
        let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.file)?;
        writeln!(file, "{text}")?;
        file.sync_data()?;
        chain.seq = line.seq;
        chain.head = line.hash.clone();
        if let Ok(mut jobs) = self.jobs.lock() {
            apply(&mut jobs, &line);
        }
        Ok(())
    }

    /// Someone's own jobs, newest first. Never anyone else's.
    pub fn list(&self, person: &str) -> Vec<JobView> {
        let jobs = self.jobs.lock().unwrap();
        let mut out: Vec<JobView> = jobs.values().filter(|j| j.person.eq_ignore_ascii_case(person)).map(|j| j.view(false)).collect();
        out.sort_by(|a, b| b.created.cmp(&a.created).then_with(|| a.id.cmp(&b.id)));
        out
    }

    /// Whether `id` is one of `person`'s jobs.
    pub fn is_theirs(&self, person: &str, id: &str) -> bool {
        self.jobs.lock().map(|jobs| jobs.get(id).is_some_and(|j| j.person.eq_ignore_ascii_case(person))).unwrap_or(false)
    }

    /// One of `person`'s jobs; someone else's is the same as none.
    pub fn get(&self, person: &str, id: &str, with_files: bool) -> Option<JobView> {
        self.jobs.lock().unwrap().get(id).filter(|j| j.person.eq_ignore_ascii_case(person)).map(|j| j.view(with_files))
    }

    fn with_job<T>(&self, person: &str, id: &str, f: impl FnOnce(&Job) -> T) -> ApiResult<T> {
        let jobs = self.jobs.lock().map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "busy".into()))?;
        jobs.get(id).filter(|j| j.person.eq_ignore_ascii_case(person)).map(f).ok_or_else(ApiError::not_found)
    }

    /// Reads the whole history and checks every line follows from the one before.
    pub fn verify_log(&self) -> Verdict {
        use std::io::BufRead;
        let mut prev = GENESIS.to_string();
        let mut count = 0u64;
        let mut broken_at = None;
        if let Ok(f) = std::fs::File::open(&self.file) {
            for text in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if text.trim().is_empty() {
                    continue;
                }
                count += 1;
                let parsed = serde_json::from_str::<Line>(&text).ok();
                let follows = parsed.as_ref().is_some_and(|l| l.seq == count && l.prev == prev && l.hash == line_hash(l));
                if !follows && broken_at.is_none() {
                    broken_at = Some(count);
                }
                if let Some(l) = parsed {
                    prev = l.hash;
                }
            }
        }
        Verdict { intact: broken_at.is_none(), entries: count, broken_at }
    }

    fn set_state(&self, id: &str, person: &str, data: StateData) -> std::io::Result<()> {
        self.append(id, person, "state", serde_json::to_value(data).map_err(std::io::Error::other)?)
    }

    fn step(&self, id: &str, person: &str, step: &Step) -> std::io::Result<()> {
        self.append(id, person, "step", serde_json::to_value(step).map_err(std::io::Error::other)?)
    }

    /// Waits until no other read-back has the disk, saying what it waits for, then takes it.
    fn take_disk(&self, person: &str, live: &Live) -> DiskTurn<'_> {
        loop {
            {
                let mut disk = self.disk.lock().unwrap();
                match disk.as_deref() {
                    None => {
                        *disk = Some(person.to_string());
                        if let Ok(mut w) = live.waiting.lock() {
                            w.clear();
                        }
                        return DiskTurn { hub: self };
                    }
                    Some(other) => {
                        let words = if other.eq_ignore_ascii_case(person) { "your other transfer" } else { ANOTHER };
                        if let Ok(mut w) = live.waiting.lock() {
                            *w = format!("waiting for {words} to finish");
                        }
                    }
                }
            }
            std::thread::sleep(WAIT_STEP);
        }
    }
}

/// Waits while the Owner moves the storage root, then counts the read-back as a change to
/// everyone's files (main.rs `Changing`) until it is dropped. A read-back writes the sums and
/// the manifest and marks files read-only, after the request that started it has answered: a
/// move that copied the old root meanwhile would switch to a copy without them, so the move
/// waits for it (or is refused), and a read-back never starts in the middle of one.
fn wait_for_no_move(st: &AppState, live: &Live) -> crate::Changing {
    loop {
        let changing = crate::Changing::start();
        if !st.files.is_moving() {
            if let Ok(mut w) = live.waiting.lock() {
                w.clear();
            }
            return changing;
        }
        drop(changing);
        if let Ok(mut w) = live.waiting.lock() {
            *w = MOVING_WAIT.into();
        }
        std::thread::sleep(WAIT_STEP);
    }
}

/// The disk, while a read-back has it; given back when dropped.
struct DiskTurn<'a> {
    hub: &'a Backups,
}

impl Drop for DiskTurn<'_> {
    fn drop(&mut self) {
        if let Ok(mut disk) = self.hub.disk.lock() {
            *disk = None;
        }
    }
}

// ---------------------------------------------------------------------------------------
// Where a job's files are
// ---------------------------------------------------------------------------------------

/// A path inside a job's folder: plain names the box takes, `/` between them.
fn valid_inside(path: &str) -> bool {
    !path.is_empty() && path.len() <= 4096 && path.split('/').all(crate::valid_name)
}

/// The disk path of `inside` (a path in the job's folder, or empty for the folder itself).
/// A vault place is an id, resolved wherever it lives now: `user/...` and `shared/...` under
/// the storage root (storage.rs), so a job's files are found after the Owner moves the root.
fn disk_path(st: &AppState, info: &Info, inside: &str) -> ApiResult<PathBuf> {
    match info.route {
        Route::Vault => crate::resolve_id(st, crate::join_id(&info.place, inside).trim_end_matches('/')),
        Route::Host => {
            let mut path = crate::host::parse(&info.place)?;
            for part in inside.split('/').filter(|p| !p.is_empty()) {
                path.push(part);
            }
            Ok(path)
        }
    }
}

/// Re-checks that `who` may still reach the job's folder (a grant can be taken back).
fn still_reaches(st: &AppState, who: &Who, info: &Info) -> ApiResult<()> {
    match info.route {
        Route::Vault => crate::resolve_for(st, who, &info.place).map(|_| ()),
        Route::Host => {
            if !who.master {
                return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
            }
            let host = st.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, "this box does not open its drives".into()))?;
            host.rule(&crate::host::parse(&info.place)?).map(|_| ())
        }
    }
}

/// Opens a landed file for reading back: through its seal when it is in a sealed space.
fn open_landed(path: &Path, key: Option<&crate::space::Key>) -> std::io::Result<Box<dyn Read>> {
    let file = std::fs::File::open(path)?;
    match key {
        Some(key) if crate::space::is_sealed_file(path) => Ok(Box::new(crate::space::Opener::new(file, key)?)),
        _ => Ok(Box::new(file)),
    }
}

/// The size of a landed file as it was sent (a sealed file is bigger on the disk).
fn landed_size(path: &Path, key_holder: bool) -> std::io::Result<u64> {
    let meta = std::fs::metadata(path)?;
    if !meta.is_file() {
        return Err(std::io::Error::from(std::io::ErrorKind::NotFound));
    }
    Ok(if key_holder && crate::space::is_sealed_file(path) { crate::space::plain_len(meta.len()) } else { meta.len() })
}

/// Writes `bytes` beside the data under a free name (sealed in a sealed space); answers the name.
fn write_beside(dir: &Path, name: &str, bytes: &[u8], key: Option<&crate::space::Key>) -> std::io::Result<String> {
    let name = crate::free_name(dir, name);
    let tmp = dir.join(format!(".castle-{}.part", crate::random_hex(8)));
    let written = (|| {
        let file = std::fs::File::create(&tmp)?;
        match key {
            Some(key) => {
                let mut sealer = crate::space::Sealer::new(std::io::BufWriter::new(file), key)?;
                sealer.write_all(bytes)?;
                sealer.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()
            }
            None => {
                let mut file = file;
                file.write_all(bytes)?;
                file.sync_all()
            }
        }
    })();
    if let Err(e) = written.and_then(|_| std::fs::rename(&tmp, dir.join(&name))) {
        let _ = std::fs::remove_file(&tmp);
        return Err(e);
    }
    Ok(name)
}

/// Read-only where the drive keeps that: 0440 on Linux, the read-only mark on Windows.
fn make_read_only(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o440)).is_ok() && std::fs::metadata(path).is_ok_and(|m| m.permissions().mode() & 0o222 == 0)
    }
    #[cfg(not(unix))]
    {
        let Ok(meta) = std::fs::metadata(path) else { return false };
        let mut perms = meta.permissions();
        perms.set_readonly(true);
        std::fs::set_permissions(path, perms).is_ok() && std::fs::metadata(path).is_ok_and(|m| m.permissions().readonly())
    }
}

// ---------------------------------------------------------------------------------------
// The calls
// ---------------------------------------------------------------------------------------

fn not_yours_or_gone() -> ApiError {
    ApiError::not_found()
}

fn io_err(e: std::io::Error) -> ApiError {
    ApiError::from(e)
}

pub async fn list(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<Value> {
    Json(json!({ "jobs": st.backups.list(&who.person) }))
}

#[derive(Deserialize, Default)]
pub struct OneQuery {
    #[serde(default)]
    files: Option<u8>,
}

pub async fn one(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Query(q): Query<OneQuery>) -> ApiResult<Json<JobView>> {
    st.backups.get(&who.person, &id, q.files.is_some_and(|f| f > 0)).map(Json).ok_or_else(not_yours_or_gone)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct FitsBody {
    #[serde(default)]
    route: Route,
    #[serde(default)]
    parent: String,
    bytes: u64,
    #[serde(default)]
    files: u64,
}

/// The free space on the disk a folder is on; for one not made yet ("backups" the first time),
/// the disk of the nearest folder above it that is there.
fn space_at(path: &Path) -> u64 {
    path.ancestors().find(|p| p.is_dir()).and_then(|p| fs4::available_space(p).ok()).unwrap_or(0)
}

/// The free space where a job would go, and whether it fits.
async fn room_at(st: &Shared, who: &Who, route: Route, parent: &str) -> ApiResult<u64> {
    match route {
        Route::Vault => {
            let dir = crate::resolve_for(st, who, parent)?;
            Ok(space_at(&dir))
        }
        Route::Host => {
            if !who.master {
                return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
            }
            let parent = parent.to_string();
            crate::host_call(st.clone(), move |_, host| {
                let path = crate::host::parse(&parent)?;
                host.rule(&path)?;
                Ok(space_at(&path))
            })
            .await
        }
    }
}

fn need_for(bytes: u64, files: u64) -> u64 {
    bytes.saturating_add(ROOM).saturating_add(files.saturating_mul(ROOM_PER_FILE))
}

pub async fn fits(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<FitsBody>) -> ApiResult<Json<Value>> {
    let free = room_at(&st, &who, b.route, &b.parent).await?;
    let need = need_for(b.bytes, b.files);
    Ok(Json(json!({ "free": free, "need": need, "fits": free >= need })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct NewBody {
    #[serde(default)]
    mode: Mode,
    #[serde(default)]
    route: Route,
    /// Where the job's folder goes.
    #[serde(default)]
    parent: String,
    /// The job's folder's name (made free: "name (2)" when taken).
    folder: String,
    #[serde(default)]
    source: String,
    files_total: u64,
    bytes_total: u64,
    /// Every folder inside, parents first.
    #[serde(default)]
    folders: Vec<String>,
    #[serde(default)]
    compression: String,
    #[serde(default)]
    sample: Value,
    #[serde(default)]
    lists: Vec<String>,
    #[serde(default)]
    left_out: Vec<String>,
    /// Steps the device finished before the job existed (analyze, sample).
    #[serde(default)]
    steps: Vec<Step>,
}

fn checked_step(mut step: Step) -> ApiResult<Step> {
    if !DEVICE_STEPS.contains(&step.step.as_str()) {
        return Err(ApiError::bad("not a step a device reports"));
    }
    if !["running", "done", "failed", "skipped"].contains(&step.state.as_str()) {
        return Err(ApiError::bad("a step is running, done, failed or skipped"));
    }
    if serde_json::to_string(&step.result).map_or(0, |t| t.len()) > MAX_RESULT {
        return Err(ApiError::bad("that step's result is too big"));
    }
    step.key = clean(&step.key).chars().take(64).collect();
    step.detail = clean(&step.detail);
    Ok(step)
}

pub async fn new(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<NewBody>) -> ApiResult<Json<JobView>> {
    if !crate::valid_name(&b.folder) {
        return Err(ApiError::bad("that folder name will not do on the box"));
    }
    if b.folders.len() > MAX_FOLDERS || b.folders.iter().any(|f| !valid_inside(f)) {
        return Err(ApiError::bad("a folder inside has a name the box will not take"));
    }
    let steps = b.steps.into_iter().map(checked_step).collect::<ApiResult<Vec<_>>>()?;
    let free = room_at(&st, &who, b.route, &b.parent).await?;
    let need = need_for(b.bytes_total, b.files_total);
    if free < need {
        return Err(ApiError(
            StatusCode::INSUFFICIENT_STORAGE,
            format!("it will not fit there: it needs {} and the drive has {} free", crate::sample::bytes_words(need), crate::sample::bytes_words(free)),
        ));
    }
    // The job's folder, and every folder inside it, made now: files land into them.
    let (parent, folder, folders) = (b.parent.clone(), b.folder.clone(), b.folders.clone());
    let place = match b.route {
        Route::Vault => {
            // As a new folder would be: not at My Drive's top or beside everyone's folders
            // (`user/`, a person's own folder with a storage root; the vault's top and People
            // without Master).
            crate::closed_parent(&st, &who, &parent)?;
            if parent == crate::SPACES_DIR {
                return Err(ApiError::bad("a backup goes inside a shared space, not beside them"));
            }
            let dir = crate::resolve_for(&st, &who, &parent)?;
            if !dir.is_dir() {
                return Err(ApiError::not_found());
            }
            st.rules.may_add(&dir)?;
            let name = crate::free_name(&dir, &folder);
            std::fs::create_dir(dir.join(&name)).map_err(io_err)?;
            for inside in &folders {
                std::fs::create_dir_all(dir.join(&name).join(inside.replace('/', std::path::MAIN_SEPARATOR_STR))).map_err(io_err)?;
            }
            crate::join_id(&parent, &name)
        }
        Route::Host => {
            if !who.master {
                return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
            }
            crate::host_call(st.clone(), move |_, host| {
                let made = host.mkdir(&crate::host::parse(&parent)?, &folder)?;
                let top = PathBuf::from(&made.id);
                for inside in &folders {
                    let mut at = top.clone();
                    for part in inside.split('/') {
                        let next = at.join(part);
                        if !next.is_dir() {
                            host.mkdir(&at, part)?;
                        }
                        at = next;
                    }
                }
                Ok(made.id)
            })
            .await?
        }
    };
    let info = Info {
        name: clean(&b.folder),
        mode: b.mode,
        source: clean(&b.source),
        device: crate::device_of(&st, &caller),
        route: b.route,
        place,
        files_total: b.files_total,
        bytes_total: b.bytes_total,
        compression: clean(&b.compression).chars().take(32).collect(),
        sample: if serde_json::to_string(&b.sample).map_or(0, |t| t.len()) > MAX_RESULT { Value::Null } else { b.sample },
        lists: b.lists.iter().take(1000).map(|l| clean(l)).collect(),
        left_out: b.left_out.iter().take(1000).map(|l| clean(l)).collect(),
        adopted: false,
    };
    let id = crate::random_hex(12);
    let hub = st.backups.clone();
    let person = who.person.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        hub.append(&id2, &person, "created", serde_json::to_value(&info).map_err(std::io::Error::other)?)?;
        for step in steps {
            hub.step(&id2, &person, &step)?;
        }
        Ok(())
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map_err(io_err)?;
    st.backups.get(&who.person, &id, false).map(Json).ok_or_else(not_yours_or_gone)
}

pub async fn step(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Json(b): Json<Step>) -> ApiResult<Json<JobView>> {
    let step = checked_step(b)?;
    let state = st.backups.with_job(&who.person, &id, |j| j.state.clone())?;
    if state != SENDING {
        return Err(ApiError::conflict("this job is past sending"));
    }
    let hub = st.backups.clone();
    let person = who.person.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        hub.step(&id2, &person, &step)?;
        if step.state == "failed" {
            hub.set_state(&id2, &person, StateData { state: FAILED.into(), error: if step.detail.is_empty() { format!("{} failed", step.step) } else { step.detail.clone() }, ..StateData::default() })?;
        }
        Ok(())
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map_err(io_err)?;
    st.backups.get(&who.person, &id, false).map(Json).ok_or_else(not_yours_or_gone)
}

/// The device stops a job for good (a pause is the device's own: it simply stops sending).
pub async fn cancel(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> ApiResult<StatusCode> {
    let state = st.backups.with_job(&who.person, &id, |j| j.state.clone())?;
    if state == VERIFYING {
        return Err(ApiError::conflict("the box is reading this job back: let it finish"));
    }
    if state == SENDING {
        st.backups.set_state(&id, &who.person, StateData { state: STOPPED.into(), error: "stopped on the device".into(), ..StateData::default() }).map_err(io_err)?;
    }
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
pub struct FileBody {
    path: String,
    size: u64,
    sha256: String,
    md5: String,
}

/// The device says a file landed, with its checksums. The box checks it is there, at that
/// size, before keeping it as the job's.
pub async fn file(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Json(b): Json<FileBody>) -> ApiResult<Json<Value>> {
    let (info, state, known) = st.backups.with_job(&who.person, &id, |j| (j.info.clone(), j.state.clone(), j.files.get(&b.path).cloned()))?;
    if !valid_inside(&b.path) {
        return Err(ApiError::bad("that path will not do"));
    }
    let hex_ok = |h: &str, n: usize| h.len() == n && h.bytes().all(|c| c.is_ascii_hexdigit());
    if !hex_ok(&b.sha256, 64) || !hex_ok(&b.md5, 32) {
        return Err(ApiError::bad("a SHA-256 is 64 hex digits and an MD5 32"));
    }
    let landed = Landed { path: b.path.clone(), size: b.size, sha256: b.sha256.to_ascii_lowercase(), md5: b.md5.to_ascii_lowercase() };
    if known.as_ref() == Some(&landed) {
        return Ok(Json(json!({ "kept": true, "files": st.backups.with_job(&who.person, &id, |j| j.files.len())? })));
    }
    if state != SENDING {
        return Err(ApiError::conflict("this job is past sending"));
    }
    still_reaches(&st, &who, &info)?;
    let path = disk_path(&st, &info, &b.path)?;
    let sealed_space = info.route == Route::Vault && crate::in_sealed_space(&who, &info.place);
    match landed_size(&path, sealed_space) {
        Ok(size) if size == b.size => {}
        Ok(size) => return Err(ApiError(StatusCode::CONFLICT, format!("that file is {size} bytes on the box, not {}", b.size))),
        Err(_) => return Err(ApiError(StatusCode::NOT_FOUND, "that file is not on the box".into())),
    }
    st.backups.append(&id, &who.person, "file", serde_json::to_value(&landed).map_err(|e| io_err(std::io::Error::other(e)))?).map_err(io_err)?;
    Ok(Json(json!({ "kept": true, "files": st.backups.with_job(&who.person, &id, |j| j.files.len())? })))
}

#[derive(Deserialize, Default)]
pub struct VerifyBody {
    #[serde(default)]
    again: bool,
}

/// Starts the box's read-back of a job: the first, which writes the sums, or "Verify again".
pub async fn verify(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, body: Option<Json<VerifyBody>>) -> ApiResult<Json<JobView>> {
    let again = body.is_some_and(|b| b.again);
    let (info, state, landed, written, live) = st.backups.with_job(&who.person, &id, |j| (j.info.clone(), j.state.clone(), j.files.len() as u64, j.written.clone(), j.live.clone()))?;
    if again {
        if written.sha256.is_empty() {
            return Err(ApiError::conflict("this job has no SHA256SUMS yet: it was never verified"));
        }
    } else {
        if state != SENDING {
            return Err(ApiError::conflict(if state == VERIFIED { "already verified: use Verify again" } else { "this job is not waiting to be verified" }));
        }
        if landed < info.files_total {
            return Err(ApiError::conflict(&format!("{} of {} files have landed: send the rest first", landed, info.files_total)));
        }
    }
    still_reaches(&st, &who, &info)?;
    let key = match info.route {
        Route::Vault => crate::space_key_for(&who, &info.place)?,
        Route::Host => None,
    };
    start_read_back(&st, &who.person, &id, &live, key, if again { Turn::Again } else { Turn::First })?;
    st.backups.get(&who.person, &id, false).map(Json).ok_or_else(not_yours_or_gone)
}

/// Starts a read-back on its own thread (one per job at a time).
fn start_read_back(st: &Shared, person: &str, id: &str, live: &Live, key: Option<crate::space::Key>, turn: Turn) -> ApiResult<()> {
    if live.running.swap(true, Ordering::SeqCst) {
        return Err(ApiError::conflict("the box is already reading this job back"));
    }
    live.bytes.store(0, Ordering::SeqCst);
    live.total.store(0, Ordering::SeqCst);
    if turn != Turn::Again {
        st.backups.set_state(id, person, StateData { state: VERIFYING.into(), ..StateData::default() }).map_err(|e| {
            live.running.store(false, Ordering::SeqCst);
            io_err(e)
        })?;
    }
    let (worker, id2, person) = (st.clone(), id.to_string(), person.to_string());
    std::thread::spawn(move || {
        let outcome = read_back(&worker, &id2, &person, key, turn);
        if let Err(e) = outcome {
            eprintln!("[castled] a backup read-back could not be recorded: {e}");
        }
        if let Some(job) = worker.backups.jobs.lock().unwrap().get(&id2) {
            job.live.running.store(false, Ordering::SeqCst);
            if let Ok(mut w) = job.live.waiting.lock() {
                w.clear();
            }
        }
    });
    Ok(())
}

/// Which read-back: the first of a job sent here (it writes the sums), Verify again, or the
/// first of a folder already on the box with its own SHA256SUMS (adopted: nothing is written).
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Turn {
    First,
    Again,
    Adopt,
}

/// What a read-back found.
#[derive(Serialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
struct Found {
    files: u64,
    bytes: u64,
    matched: u64,
    /// Paths whose bytes on the disk are not what was sent (or what SHA256SUMS says).
    mismatched: Vec<String>,
    /// Paths that are not there any more.
    missing: Vec<String>,
    /// Where SHA256SUMS beside the data no longer says what the job sent (Verify again).
    #[serde(skip_serializing_if = "Vec::is_empty")]
    list: Vec<String>,
    millis: u64,
}

/// Reads every file of a job back from its disk and compares; on the first read-back also
/// writes the sums and the manifest. Runs on its own thread.
fn read_back(st: &AppState, id: &str, person: &str, key: Option<crate::space::Key>, turn: Turn) -> std::io::Result<()> {
    let again = turn == Turn::Again;
    let adopt = turn == Turn::Adopt;
    let hub = &st.backups;
    let snapshot = hub.jobs.lock().unwrap().get(id).map(|j| (j.info.clone(), j.files.clone(), j.written.clone(), j.live.clone(), j.steps.clone(), j.created));
    let Some((info, files, written, live, steps, created)) = snapshot else { return Ok(()) };
    if turn == Turn::First {
        // Packing on the box is the next phase: the timeline says the files went as they are.
        let words = if info.compression.is_empty() || info.compression == "store" { "sent as files, as they are".to_string() } else { format!("{} was chosen; for now every file is sent as it is, and packing on the box comes later", info.compression) };
        hub.step(id, person, &Step { key: "package".into(), step: "package".into(), state: "skipped".into(), started: now_ms(), ended: now_ms(), detail: words, ..Step::default() })?;
    }
    let turn_key = if again { format!("reverify-{}", now_ms()) } else { "verify".to_string() };
    let step_name = if again { "verify-again" } else { "verify" };
    let mut step = Step { key: turn_key.clone(), step: step_name.into(), state: "running".into(), started: now_ms(), detail: "waiting for the disk".into(), ..Step::default() };
    hub.step(id, person, &step)?;
    let _turn = hub.take_disk(person, &live);
    let _changing = wait_for_no_move(st, &live);
    step.detail = "reading every file back from the disk".into();
    hub.step(id, person, &step)?;

    let started = std::time::Instant::now();
    // The place not there now (the storage root's drive unplugged, a drive of the computer
    // not mounted) is not the files being wrong: the job waits to be read back again.
    let dir = match disk_path(st, &info, "").and_then(|dir| if dir.is_dir() { Ok(dir) } else { Err(ApiError::not_found()) }) {
        Ok(dir) => dir,
        Err(e) => {
            let why = if e.0 == StatusCode::NOT_FOUND { format!("{} is not there now: verify again when its drive is back", info.place) } else { e.1 };
            // An adopted folder has no device to ask again: it is simply not checked.
            return if adopt { fail(hub, id, person, step, &why, false) } else { not_now(hub, id, person, step, &why, again) };
        }
    };
    // What each file should be: what the device sent, as the history keeps it (hash-chained,
    // in the box's private folder). Verify again also reads SHA256SUMS beside the data and
    // checks it still says the same: a list that lost a line would otherwise check less than
    // the job sent and still say all is well.
    let expected: Vec<(String, String, String)> = files.values().map(|f| (f.path.clone(), f.sha256.clone(), f.md5.clone())).collect();
    let mut list_problems: Vec<String> = Vec::new();
    if again {
        let text = match open_landed(&dir.join(&written.sha256), key.as_ref()).and_then(|mut r| {
            let mut s = String::new();
            r.read_to_string(&mut s).map(|_| s)
        }) {
            Ok(text) => text,
            Err(_) => return fail(hub, id, person, step, &format!("{} is not there any more", written.sha256), again),
        };
        list_problems = sums_disagree(&written.sha256, &text, &files);
    }
    live.total.store(files.values().map(|f| f.size).sum(), Ordering::SeqCst);
    let mut found = Found::default();
    let mut md5_read: Vec<(String, String)> = Vec::new();
    for (path, sha, md5) in &expected {
        found.files += 1;
        let full = dir.join(path.replace('/', std::path::MAIN_SEPARATOR_STR));
        let hashed = open_landed(&full, key.as_ref()).and_then(|r| {
            sums::hash_reader(
                r,
                |n| {
                    live.bytes.fetch_add(n, Ordering::Relaxed);
                },
                &|| false,
            )
        });
        match hashed {
            Ok(h) => {
                found.bytes += h.size;
                // An adopted folder without MD5SUMS has no MD5 to check yet: it is kept from this read.
                if h.sha256.eq_ignore_ascii_case(sha) && (md5.is_empty() || h.md5.eq_ignore_ascii_case(md5)) {
                    found.matched += 1;
                    if md5.is_empty() {
                        md5_read.push((path.clone(), h.md5.clone()));
                    }
                } else {
                    found.mismatched.push(path.clone());
                }
            }
            Err(_) => found.missing.push(path.clone()),
        }
    }
    found.millis = started.elapsed().as_millis() as u64;
    // A job of only empty folders has nothing to read; any other job must have something.
    let nothing_to_read = expected.is_empty() && info.files_total == 0;
    found.list = list_problems;
    let good = found.mismatched.is_empty() && found.missing.is_empty() && found.list.is_empty() && (!expected.is_empty() || nothing_to_read);
    step.ended = now_ms();
    step.files = found.files;
    step.bytes = found.bytes;
    step.result = serde_json::to_value(&found).unwrap_or(Value::Null);
    if !good {
        let mut words = Vec::new();
        if let Some(first) = found.mismatched.first() {
            let against = match turn {
                Turn::First => "what the device sent",
                Turn::Again => "what was sent and verified",
                Turn::Adopt => "its SHA-256 in SHA256SUMS",
            };
            words.push(format!("{} does not match {} (of {} that do not)", first, against, found.mismatched.len()));
        }
        if let Some(first) = found.missing.first() {
            words.push(format!("{first} is missing (of {})", found.missing.len()));
        }
        if let Some(first) = found.list.first() {
            words.push(if found.list.len() > 1 { format!("{first} (and {} more)", found.list.len() - 1) } else { first.clone() });
        }
        return fail(hub, id, person, step, &words.join("; "), again);
    }
    step.state = "done".into();
    step.detail = format!("all {} files match (SHA-256 + MD5{}), {}", found.files, if again { ", and SHA256SUMS agrees" } else { "" }, sample::bytes_words(found.bytes));
    hub.step(id, person, &step)?;
    if adopt {
        return adopted(hub, id, person, &info, &files, md5_read, &found);
    }
    if again {
        let report = format!("Verified again: all {} files still match their SHA-256 and MD5, {}.", found.files, sample::bytes_words(found.bytes));
        let (state, error) = (VERIFIED.to_string(), String::new());
        return hub.set_state(id, person, StateData { state, report, error, written: None });
    }

    // The sums and the manifest, beside the data.
    let mut sums_step = Step { key: "sums".into(), step: "sums".into(), state: "running".into(), started: now_ms(), ..Step::default() };
    hub.step(id, person, &sums_step)?;
    let sha_text = sums::sums_text(files.values().map(|f| (f.path.as_str(), f.sha256.as_str())));
    let md5_text = sums::sums_text(files.values().map(|f| (f.path.as_str(), f.md5.as_str())));
    let mut written = Written::default();
    let wrote = (|| -> std::io::Result<()> {
        written.sha256 = write_beside(&dir, SHA256SUMS, sha_text.as_bytes(), key.as_ref())?;
        written.md5 = write_beside(&dir, MD5SUMS, md5_text.as_bytes(), key.as_ref())?;
        let finished = now_ms();
        let manifest = json!({
            "castle": "backup-manifest/1",
            "job": id,
            "person": person,
            "device": info.device,
            "mode": info.mode,
            "source": info.source,
            "target": info.place,
            "route": info.route,
            "started": created,
            "finished": finished,
            "files": files.len(),
            "bytes": files.values().map(|f| f.size).sum::<u64>(),
            "compression": { "chosen": info.compression, "sentAs": "files" },
            "sample": info.sample,
            "lists": info.lists,
            "leftOut": info.left_out,
            "sums": { "sha256": written.sha256, "md5": written.md5 },
            "steps": steps,
            "entries": files.values().collect::<Vec<_>>(),
        });
        written.manifest = write_beside(&dir, MANIFEST, serde_json::to_string_pretty(&manifest).map_err(std::io::Error::other)?.as_bytes(), key.as_ref())?;
        Ok(())
    })();
    if let Err(e) = wrote {
        sums_step.state = "failed".into();
        sums_step.ended = now_ms();
        sums_step.detail = format!("the sums could not be written: {e}");
        hub.step(id, person, &sums_step)?;
        return hub.set_state(id, person, StateData { state: FAILED.into(), error: sums_step.detail, ..StateData::default() });
    }
    // Back up: read-only, where the drive keeps that.
    let mut locked = 0u64;
    let mut lockable = 0u64;
    if info.mode == Mode::Backup {
        for path in files.keys().map(|p| p.replace('/', std::path::MAIN_SEPARATOR_STR)).chain([written.sha256.clone(), written.md5.clone(), written.manifest.clone()]) {
            lockable += 1;
            if make_read_only(&dir.join(path)) {
                locked += 1;
            }
        }
    }
    sums_step.state = "done".into();
    sums_step.ended = now_ms();
    sums_step.files = 3;
    sums_step.detail = match info.mode {
        Mode::Copy => format!("wrote {}, {} and {}", written.sha256, written.md5, written.manifest),
        Mode::Backup if locked == lockable => format!("wrote {}, {} and {}; all read-only", written.sha256, written.md5, written.manifest),
        Mode::Backup => format!("wrote {}, {} and {}; this drive kept {locked} of {lockable} read-only", written.sha256, written.md5, written.manifest),
    };
    sums_step.result = json!({ "written": written, "readOnly": locked, "of": lockable });
    hub.step(id, person, &sums_step)?;
    let total_ms = now_ms().saturating_sub(created).max(1);
    let report = format!(
        "All {} files verified (SHA-256 + MD5), {}, {}, {}/s.",
        found.files,
        sample::bytes_words(found.bytes),
        sample::duration_words(total_ms),
        sample::bytes_words(found.bytes.saturating_mul(1000) / total_ms)
    );
    hub.step(id, person, &Step { key: "done".into(), step: "done".into(), state: "done".into(), started: now_ms(), ended: now_ms(), files: found.files, bytes: found.bytes, detail: report.clone(), ..Step::default() })?;
    hub.set_state(id, person, StateData { state: VERIFIED.into(), report, error: String::new(), written: Some(written) })
}

/// Where the SHA256SUMS at `list` (its name in the job's folder) and the files a job sent
/// disagree: a file left out of it, a line changed, or a line for a file the job never sent.
fn sums_disagree(list: &str, text: &str, files: &BTreeMap<String, Landed>) -> Vec<String> {
    let mut said: BTreeMap<String, String> = BTreeMap::new();
    let mut out = Vec::new();
    for line in sums::parse_list(sums::Algo::Sha256, text) {
        match sums::resolve(list, &line.name) {
            Some(path) => {
                said.insert(path, line.want);
            }
            None => out.push(format!("{list} line {} points outside the folder", line.line)),
        }
    }
    for (path, f) in files {
        match said.remove(path) {
            None => out.push(format!("{path} is not in {list} any more")),
            Some(want) if !want.eq_ignore_ascii_case(&f.sha256) => out.push(format!("{list} was changed: its line for {path} is not what was sent")),
            Some(_) => {}
        }
    }
    out.extend(said.into_keys().map(|path| format!("{list} names {path}, which this job did not send")));
    out
}

/// An adopted folder read back whole: the MD5s read for files MD5SUMS did not list are kept, so
/// Verify again checks both from now on, and the job is verified with the lists it already had.
fn adopted(hub: &Backups, id: &str, person: &str, info: &Info, files: &BTreeMap<String, Landed>, md5_read: Vec<(String, String)>, found: &Found) -> std::io::Result<()> {
    for (path, md5) in md5_read {
        if let Some(f) = files.get(&path) {
            hub.append(id, person, "file", serde_json::to_value(Landed { md5, ..f.clone() }).map_err(std::io::Error::other)?)?;
        }
    }
    let lists = |algo: sums::Algo| info.lists.iter().find(|l| sums::list_kind(l) == Some(algo)).cloned().unwrap_or_default();
    let written = Written { sha256: lists(sums::Algo::Sha256), md5: lists(sums::Algo::Md5), manifest: String::new() };
    let report = format!(
        "Checked where it is: all {} files match {}, {}.",
        found.files,
        if written.md5.is_empty() { written.sha256.clone() } else { format!("{} and {}", written.sha256, written.md5) },
        sample::bytes_words(found.bytes)
    );
    hub.step(id, person, &Step { key: "done".into(), step: "done".into(), state: "done".into(), started: now_ms(), ended: now_ms(), files: found.files, bytes: found.bytes, detail: report.clone(), ..Step::default() })?;
    hub.set_state(id, person, StateData { state: VERIFIED.into(), report, error: String::new(), written: Some(written) })
}

/// A read-back that could not reach the files at all: said on its step, and the job is left as
/// it was (sending, or verified for Verify again) to be read back once they can be reached.
fn not_now(hub: &Backups, id: &str, person: &str, mut step: Step, why: &str, again: bool) -> std::io::Result<()> {
    step.state = "failed".into();
    step.ended = now_ms();
    step.detail = why.to_string();
    hub.step(id, person, &step)?;
    if again {
        return Ok(());
    }
    hub.set_state(id, person, StateData { state: SENDING.into(), error: why.to_string(), ..StateData::default() })
}

fn fail(hub: &Backups, id: &str, person: &str, mut step: Step, why: &str, again: bool) -> std::io::Result<()> {
    step.state = "failed".into();
    step.ended = now_ms();
    step.detail = why.to_string();
    hub.step(id, person, &step)?;
    if !again {
        hub.step(id, person, &Step { key: "done".into(), step: "done".into(), state: "failed".into(), started: now_ms(), ended: now_ms(), detail: why.to_string(), ..Step::default() })?;
    }
    hub.set_state(id, person, StateData { state: FAILED.into(), error: why.to_string(), report: String::new(), written: None })
}

#[derive(Deserialize)]
pub struct AdoptBody {
    #[serde(default)]
    route: Route,
    /// The folder: a vault id, or a path on the box's computer.
    place: String,
}

/// `POST /backups/adopt`: a folder already on the box that carries its own SHA256SUMS (and
/// perhaps MD5SUMS), such as a backup made by hand, becomes one of the person's jobs. The box
/// reads every file it lists back from the disk and checks it, and from then on it has a
/// history and "Verify again" like any other. Nothing in the folder is written or changed.
pub async fn adopt(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<AdoptBody>) -> ApiResult<Json<JobView>> {
    let place = b.place.trim_end_matches(['/', '\\']).to_string();
    let probe = Info { route: b.route, place: place.clone(), ..Info::default() };
    still_reaches(&st, &who, &probe)?;
    let key = match b.route {
        Route::Vault => crate::space_key_for(&who, &place)?,
        Route::Host => None,
    };
    let sealed_space = b.route == Route::Vault && crate::in_sealed_space(&who, &place);
    let dir = disk_path(&st, &probe, "")?;
    if !dir.is_dir() {
        return Err(ApiError::not_found());
    }
    let (sha_name, md5_name, files) = tokio::task::spawn_blocking(move || -> ApiResult<(String, String, BTreeMap<String, Landed>)> {
        let names: Vec<String> = std::fs::read_dir(&dir)?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
        let find = |want: &str| names.iter().find(|n| n.eq_ignore_ascii_case(want)).cloned();
        let sha_name = find(SHA256SUMS).ok_or_else(|| ApiError::bad("this folder has no SHA256SUMS to check it against"))?;
        let read = |name: &str| -> ApiResult<String> {
            let mut text = String::new();
            open_landed(&dir.join(name), key.as_ref())?.take(64 * 1024 * 1024).read_to_string(&mut text).map_err(|_| ApiError::bad("a checksum list here could not be read as text"))?;
            Ok(text)
        };
        let mut md5s: BTreeMap<String, String> = BTreeMap::new();
        let md5_name = find(MD5SUMS).unwrap_or_default();
        if !md5_name.is_empty() {
            for line in sums::parse_list(sums::Algo::Md5, &read(&md5_name)?) {
                if let Some(path) = sums::resolve(&md5_name, &line.name) {
                    md5s.insert(path, line.want);
                }
            }
        }
        let mut files = BTreeMap::new();
        for line in sums::parse_list(sums::Algo::Sha256, &read(&sha_name)?) {
            let path = sums::resolve(&sha_name, &line.name).filter(|p| valid_inside(p)).ok_or_else(|| ApiError::bad(&format!("{sha_name} line {} names a file outside this folder", line.line)))?;
            let size = landed_size(&dir.join(path.replace('/', std::path::MAIN_SEPARATOR_STR)), sealed_space).unwrap_or(0);
            let md5 = md5s.remove(&path).unwrap_or_default();
            files.insert(path.clone(), Landed { path, size, sha256: line.want, md5 });
        }
        if files.is_empty() {
            return Err(ApiError::bad(&format!("{sha_name} lists no files")));
        }
        Ok((sha_name, md5_name, files))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    let name = place.rsplit(['/', '\\']).find(|p| !p.is_empty()).unwrap_or("folder").to_string();
    let info = Info {
        name: clean(&name),
        mode: Mode::Backup,
        source: "already on the box".into(),
        device: crate::device_of(&st, &caller),
        route: b.route,
        place,
        files_total: files.len() as u64,
        bytes_total: files.values().map(|f| f.size).sum(),
        compression: "store".into(),
        sample: Value::Null,
        lists: [sha_name, md5_name].into_iter().filter(|n| !n.is_empty()).collect(),
        left_out: Vec::new(),
        adopted: true,
    };
    let id = crate::random_hex(12);
    let hub = st.backups.clone();
    let person = who.person.clone();
    let id2 = id.clone();
    tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        hub.append(&id2, &person, "created", serde_json::to_value(&info).map_err(std::io::Error::other)?)?;
        for f in files.values() {
            hub.append(&id2, &person, "file", serde_json::to_value(f).map_err(std::io::Error::other)?)?;
        }
        Ok(())
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map_err(io_err)?;
    let live = st.backups.with_job(&who.person, &id, |j| j.live.clone())?;
    start_read_back(&st, &who.person, &id, &live, key, Turn::Adopt)?;
    st.backups.get(&who.person, &id, false).map(Json).ok_or_else(not_yours_or_gone)
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct SampleQuery {
    /// The first `big` bytes of the body are the big group's slices; the rest the small files'.
    big: u64,
    big_total: u64,
    rest_total: u64,
    /// The folder's commonest endings by bytes, for the warning's examples ("bin,mp4").
    #[serde(default)]
    top: String,
}

/// Measures a sample a browser sent up (sample.rs): the same measure the desktop app runs.
pub async fn measure_sample(Query(q): Query<SampleQuery>, body: Bytes) -> ApiResult<Json<sample::SampleResult>> {
    if body.len() as u64 > sample::SAMPLE_MAX {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "a sample is at most 64 MB".into()));
    }
    let cut = (q.big as usize).min(body.len());
    let types: Vec<sample::TypeCount> = q.top.split(',').filter(|e| !e.is_empty()).take(5).map(|e| sample::TypeCount { ext: clean(e).chars().take(12).collect(), files: 0, bytes: 0 }).collect();
    let result = tokio::task::spawn_blocking(move || sample::measure(&body[..cut], &body[cut..], q.big_total, q.rest_total, &types))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the sample could not be measured".into()))?;
    Ok(Json(result))
}

/// Whether a call's record should leave out what it carried: everything about a backup job
/// is its starter's alone, including the names of the files it lands, in pieces (the job in
/// the body) or, for an empty file, in one request (the job in the query).
pub fn is_private_call(path: &str, query: Option<&str>, body: &[u8]) -> bool {
    let job_in_query = || query.unwrap_or("").split('&').any(|pair| pair.strip_prefix("job=").is_some_and(|j| !j.is_empty()));
    path == "/backups"
        || path.starts_with("/backups/")
        || (path == crate::parts::START && serde_json::from_slice::<Value>(body).is_ok_and(|v| v.get("job").and_then(Value::as_str).is_some_and(|j| !j.is_empty())))
        || ((path == "/upload" || path == "/host/upload") && job_in_query())
}

#[cfg(test)]
mod tests;

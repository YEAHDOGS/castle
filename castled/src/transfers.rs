//! Transfers: every upload into the box, every download out of it, and every file the box
//! fetched from the internet for someone, kept for good.
//!
//! Two parts. What is moving right now is held in memory, with a byte counter the request
//! body (or the download being sent) adds to as it goes, so an app can show how far each one
//! is. When one ends, done, failed or stopped, it is written to the history.
//!
//! The history is one append-only file in the box's private security folder. Each line is
//! one finished transfer and carries the hash of the line before it, as the activity record
//! does (security.rs), so a line changed or removed in the middle shows when the history is
//! checked. Nothing in Castle edits or deletes it: there is no call for that.
//!
//! Who sees what. Everyone sees their own. The owner also sees everyone else's, except the
//! people who turned that off for themselves ("keep my transfers from the owner"); that only
//! hides them from the owner's view, it removes nothing. The choice is kept beside the
//! history. A transfer marked `mine_only` (the files of a backup job, backups.rs) is seen by
//! the person who made it and nobody else, the owner included, whatever that choice is.
//!
//! Where a file went is written two ways: `place`, as Castle shows it (a vault path such as
//! `Shared/Photos/beach.jpg`, a path on the box's drives, or the bucket), and `disk`, the full
//! path on the box's disk, which the app shows to admins only.

use std::{
    collections::{BTreeSet, HashMap},
    io::{Read, Seek, SeekFrom, Write},
    path::{Path, PathBuf},
    sync::{
        atomic::{AtomicU64, Ordering},
        Arc, Mutex,
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

const LOG_FILE: &str = "transfers.log";
const PRIVATE_FILE: &str = "transfers-private.json";
const GENESIS: &str = "0000000000000000000000000000000000000000000000000000000000000000";
const MAX_TEXT: usize = 1024;
/// The most history rows one call answers.
pub const MAX_PAGE: usize = 500;
const READ_BACK_CHUNK: u64 = 64 * 1024;
/// The owner's person id (people.rs).
const OWNER: &str = crate::people::OWNER;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// One line, no control characters, bounded: what is safe to keep and to show.
fn clean(text: &str) -> String {
    text.chars().filter(|c| !c.is_control()).take(MAX_TEXT).collect()
}

fn random_id() -> String {
    let mut bytes = [0u8; 8];
    if getrandom::fill(&mut bytes).is_err() {
        // Unique enough for an id that is never a secret.
        bytes = now_ms().to_le_bytes();
    }
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    /// From a device into the box.
    Upload,
    /// From the box to a device.
    Download,
    /// From the internet into the box, by the box (Links and Downloads).
    Fetch,
}

/// What a transfer is about, when it starts.
#[derive(Clone, Debug, Default)]
pub struct Start {
    pub person: String,
    pub device: String,
    pub name: String,
    pub place: String,
    pub disk: String,
    /// Where it came from: the device's own file name, or an address on the internet.
    pub from: String,
    pub size: Option<u64>,
    /// Files sent together (a folder dropped on the app) share a batch and its name.
    pub batch: String,
    pub batch_name: String,
    /// Seen by its person alone, the owner included (a backup job's files).
    pub mine_only: bool,
}

fn is_false(b: &bool) -> bool {
    !*b
}

/// One finished transfer, as the history keeps it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Record {
    pub seq: u64,
    pub id: String,
    pub kind: Kind,
    /// done, failed or stopped.
    pub outcome: String,
    pub person: String,
    pub device: String,
    pub name: String,
    pub place: String,
    pub disk: String,
    pub from: String,
    /// Bytes that moved.
    pub bytes: u64,
    /// What the sender said it would be, when it said.
    pub size: Option<u64>,
    pub batch: String,
    pub batch_name: String,
    /// Left out of a line when false, so lines written before it hash as they did.
    #[serde(default, skip_serializing_if = "is_false")]
    pub mine_only: bool,
    pub started: u64,
    /// When it ended, ms since 1970 by the box's clock.
    pub at: u64,
    pub error: String,
    /// The hash of the line before this one.
    pub prev: String,
    pub hash: String,
}

/// Everything but the hash, in a fixed order: what the hash is taken over.
fn record_hash(r: &Record) -> String {
    let mut body = r.clone();
    body.hash = String::new();
    let text = serde_json::to_string(&body).unwrap_or_default();
    Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

/// Something moving right now.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LiveRow {
    pub id: String,
    pub kind: Kind,
    pub person: String,
    pub device: String,
    pub name: String,
    pub place: String,
    pub disk: String,
    pub from: String,
    pub bytes: u64,
    pub size: Option<u64>,
    pub batch: String,
    pub batch_name: String,
    pub started: u64,
    #[serde(skip)]
    pub mine_only: bool,
}

struct Live {
    kind: Kind,
    start: Start,
    started: u64,
    bytes: Arc<AtomicU64>,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Verdict {
    pub intact: bool,
    pub entries: u64,
    pub head: String,
    pub broken_at: Option<u64>,
}

/// Who is looking.
pub struct Viewer<'a> {
    pub person: &'a str,
}

impl Viewer<'_> {
    fn is_owner(&self) -> bool {
        self.person.eq_ignore_ascii_case(OWNER)
    }
}

/// What the app asks for.
#[derive(Deserialize, Default, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    /// The owner: one person's only. Empty: everyone the owner may see (or just your own).
    #[serde(default)]
    pub person: String,
    /// Only rows older than this seq (the next page).
    #[serde(default)]
    pub before: Option<u64>,
    #[serde(default)]
    pub limit: Option<usize>,
}

#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub running: Vec<LiveRow>,
    pub history: Vec<Record>,
    /// More history is there, older than the last row.
    pub more: bool,
    /// The asker keeps their transfers from the owner.
    pub private: bool,
    /// The asker sees other people's too (the owner).
    pub everyone: bool,
}

struct Chain {
    seq: u64,
    head: String,
}

pub struct Transfers {
    file: PathBuf,
    private_file: PathBuf,
    chain: Mutex<Chain>,
    live: Mutex<HashMap<String, Live>>,
    private: Mutex<BTreeSet<String>>,
}

impl Transfers {
    /// `dir` is the box's private security folder; it is made if missing.
    pub fn open(dir: PathBuf) -> std::io::Result<Arc<Self>> {
        std::fs::create_dir_all(&dir)?;
        let file = dir.join(LOG_FILE);
        let private_file = dir.join(PRIVATE_FILE);
        // New lines go on from the last readable one, so a damaged history keeps recording;
        // `verify` still says where it broke.
        let mut last: Option<Record> = None;
        let mut count = 0u64;
        if let Ok(f) = std::fs::File::open(&file) {
            use std::io::BufRead;
            for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                count += 1;
                if let Ok(r) = serde_json::from_str::<Record>(&line) {
                    last = Some(r);
                }
            }
        }
        let chain = Chain { seq: count, head: last.map(|r| r.hash).unwrap_or_else(|| GENESIS.into()) };
        let private: BTreeSet<String> = std::fs::read(&private_file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_default();
        Ok(Arc::new(Self { file, private_file, chain: Mutex::new(chain), live: Mutex::default(), private: Mutex::new(private) }))
    }

    /// A transfer starts: it shows as moving until the ticket ends it. A ticket dropped
    /// before that (the connection went) ends it as stopped.
    pub fn begin(self: &Arc<Self>, kind: Kind, start: Start) -> Ticket {
        let id = random_id();
        let bytes = Arc::new(AtomicU64::new(0));
        let start = Start {
            person: clean(&start.person),
            device: clean(&start.device),
            name: clean(&start.name),
            place: clean(&start.place),
            disk: clean(&start.disk),
            from: clean(&start.from),
            batch: clean(&start.batch).chars().take(64).collect(),
            batch_name: clean(&start.batch_name),
            size: start.size,
            mine_only: start.mine_only,
        };
        if let Ok(mut live) = self.live.lock() {
            live.insert(id.clone(), Live { kind, start, started: now_ms(), bytes: bytes.clone() });
        }
        Ticket { hub: self.clone(), id, bytes, ended: false }
    }

    /// A transfer that was watched elsewhere (the box's own downloads), written when it ended.
    pub fn record(&self, kind: Kind, start: Start, started: u64, bytes: u64, outcome: &str, error: &str) {
        self.write(kind, &random_id(), start, started, bytes, outcome, error, None);
    }

    fn end(&self, id: &str, outcome: &str, error: &str, landed: Option<(String, String, String)>) {
        let Some(live) = self.live.lock().ok().and_then(|mut l| l.remove(id)) else { return };
        let bytes = live.bytes.load(Ordering::Relaxed);
        self.write(live.kind, id, live.start, live.started, bytes, outcome, error, landed);
    }

    #[allow(clippy::too_many_arguments)]
    fn write(&self, kind: Kind, id: &str, mut start: Start, started: u64, bytes: u64, outcome: &str, error: &str, landed: Option<(String, String, String)>) {
        // Where it really landed: the box never overwrites, so the name may have changed.
        if let Some((name, place, disk)) = landed {
            start.name = clean(&name);
            start.place = clean(&place);
            start.disk = clean(&disk);
        }
        let Ok(mut chain) = self.chain.lock() else { return };
        let mut record = Record {
            seq: chain.seq + 1,
            id: id.into(),
            kind,
            outcome: outcome.into(),
            person: start.person,
            device: start.device,
            name: start.name,
            place: start.place,
            disk: start.disk,
            from: start.from,
            bytes,
            size: start.size,
            batch: start.batch,
            batch_name: start.batch_name,
            mine_only: start.mine_only,
            started,
            at: now_ms(),
            error: clean(error),
            prev: chain.head.clone(),
            hash: String::new(),
        };
        record.hash = record_hash(&record);
        let written = serde_json::to_string(&record).map_err(std::io::Error::other).and_then(|line| {
            let mut file = std::fs::OpenOptions::new().create(true).append(true).open(&self.file)?;
            writeln!(file, "{line}")?;
            file.sync_data()
        });
        match written {
            Ok(()) => {
                chain.seq = record.seq;
                chain.head = record.hash;
            }
            Err(e) => eprintln!("[castled] could not write the transfer history: {e}"),
        }
    }

    /// Whether `viewer` may see what `person` moved. `mine_only`: its person alone.
    fn may_see(&self, viewer: &Viewer, person: &str, mine_only: bool, private: &BTreeSet<String>) -> bool {
        person.eq_ignore_ascii_case(viewer.person) || (!mine_only && viewer.is_owner() && !private.contains(&person.to_ascii_lowercase()))
    }

    /// What `viewer` may see: what is moving now, and a page of the history, newest first.
    /// `extra` is what is moving that this module does not hold (the box's own downloads).
    pub fn view(&self, viewer: &Viewer, ask: &Ask, extra: Vec<LiveRow>) -> View {
        let private = self.private.lock().map(|p| p.clone()).unwrap_or_default();
        let wanted = |person: &str, mine_only: bool| self.may_see(viewer, person, mine_only, &private) && (ask.person.is_empty() || person.eq_ignore_ascii_case(&ask.person));
        let mut running: Vec<LiveRow> = self
            .live
            .lock()
            .map(|live| {
                live.iter()
                    .filter(|(_, l)| wanted(&l.start.person, l.start.mine_only))
                    .map(|(id, l)| LiveRow {
                        id: id.clone(),
                        kind: l.kind,
                        person: l.start.person.clone(),
                        device: l.start.device.clone(),
                        name: l.start.name.clone(),
                        place: l.start.place.clone(),
                        disk: l.start.disk.clone(),
                        from: l.start.from.clone(),
                        bytes: l.bytes.load(Ordering::Relaxed),
                        size: l.start.size,
                        batch: l.start.batch.clone(),
                        batch_name: l.start.batch_name.clone(),
                        started: l.started,
                        mine_only: l.start.mine_only,
                    })
                    .collect()
            })
            .unwrap_or_default();
        running.extend(extra.into_iter().filter(|r| wanted(&r.person, r.mine_only)));
        running.sort_by(|a, b| b.started.cmp(&a.started).then_with(|| a.name.cmp(&b.name)));

        let limit = ask.limit.unwrap_or(100).clamp(1, MAX_PAGE);
        let mut history = Vec::new();
        let mut more = false;
        scan_back(&self.file, |r| {
            if ask.before.is_some_and(|b| r.seq >= b) || !wanted(&r.person, r.mine_only) {
                return true;
            }
            if history.len() == limit {
                more = true;
                return false;
            }
            history.push(r);
            true
        });
        View { running, history, more, private: private.contains(&viewer.person.to_ascii_lowercase()), everyone: viewer.is_owner() }
    }

    /// A person keeps their transfers from the owner, or lets the owner see them again.
    pub fn set_private(&self, person: &str, private: bool) -> std::io::Result<()> {
        let mut set = self.private.lock().map_err(|_| std::io::Error::other("busy"))?;
        let key = person.to_ascii_lowercase();
        if private {
            set.insert(key);
        } else {
            set.remove(&key);
        }
        let tmp = self.private_file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&*set).map_err(std::io::Error::other)?)?;
        std::fs::rename(&tmp, &self.private_file)
    }

    /// Reads the whole history and checks every line follows from the one before.
    pub fn verify(&self) -> Verdict {
        use std::io::BufRead;
        let mut prev = GENESIS.to_string();
        let mut count = 0u64;
        let mut broken_at = None;
        if let Ok(f) = std::fs::File::open(&self.file) {
            for line in std::io::BufReader::new(f).lines().map_while(Result::ok) {
                if line.trim().is_empty() {
                    continue;
                }
                count += 1;
                let parsed = serde_json::from_str::<Record>(&line).ok();
                let follows = parsed.as_ref().is_some_and(|r| r.seq == count && r.prev == prev && r.hash == record_hash(r));
                if !follows && broken_at.is_none() {
                    broken_at = Some(count);
                }
                if let Some(r) = parsed {
                    prev = r.hash;
                }
            }
        }
        Verdict { intact: broken_at.is_none(), entries: count, head: prev, broken_at }
    }
}

/// Calls `keep` with each record from the newest back, until it answers false.
fn scan_back(file: &Path, mut keep: impl FnMut(Record) -> bool) {
    let Ok(mut f) = std::fs::File::open(file) else { return };
    let Ok(mut pos) = f.metadata().map(|m| m.len()) else { return };
    // The start of a line whose end was in the chunk read before (later in the file).
    let mut carry: Vec<u8> = Vec::new();
    while pos > 0 {
        let from = pos.saturating_sub(READ_BACK_CHUNK);
        let mut buf = vec![0u8; (pos - from) as usize];
        if f.seek(SeekFrom::Start(from)).is_err() || f.read_exact(&mut buf).is_err() {
            return;
        }
        buf.extend_from_slice(&carry);
        // Unless this is the file's start, what comes before the first newline is the end
        // of an earlier line: it waits for the next chunk.
        let cut = if from == 0 { 0 } else { buf.iter().position(|&b| b == b'\n').map(|i| i + 1).unwrap_or(buf.len()) };
        carry = buf[..cut].to_vec();
        if from == 0 {
            carry.clear();
        }
        for line in buf[cut..].split(|&b| b == b'\n').rev() {
            if line.iter().all(u8::is_ascii_whitespace) {
                continue;
            }
            if let Ok(r) = serde_json::from_slice::<Record>(line) {
                if !keep(r) {
                    return;
                }
            }
        }
        pos = from;
    }
}

/// A transfer in progress. End it with `done` or `fail`; dropped, it ends as stopped.
pub struct Ticket {
    hub: Arc<Transfers>,
    id: String,
    bytes: Arc<AtomicU64>,
    ended: bool,
}

impl Ticket {
    pub fn add(&self, n: u64) {
        self.bytes.fetch_add(n, Ordering::Relaxed);
    }

    /// The counter the body adds to as it arrives or leaves.
    pub fn counter(&self) -> Arc<AtomicU64> {
        self.bytes.clone()
    }

    /// It arrived: as `name`, at `place`, on the disk at `disk`.
    pub fn landed(mut self, name: &str, place: &str, disk: &str) {
        self.ended = true;
        self.hub.end(&self.id, "done", "", Some((name.into(), place.into(), disk.into())));
    }

    pub fn done(mut self) {
        self.ended = true;
        self.hub.end(&self.id, "done", "", None);
    }

    pub fn fail(mut self, why: &str) {
        self.ended = true;
        self.hub.end(&self.id, "failed", why, None);
    }
}

impl Drop for Ticket {
    fn drop(&mut self) {
        if !self.ended {
            self.hub.end(&self.id, "stopped", "the connection closed before it was finished", None);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn temp_dir(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-transfers-{name}-{}", random_id()));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn start(person: &str, name: &str) -> Start {
        Start { person: person.into(), device: "Chrome on Windows".into(), name: name.into(), place: format!("Shared/{name}"), disk: format!("/srv/vault/Shared/{name}"), size: Some(10), ..Start::default() }
    }

    #[test]
    fn a_transfer_is_live_until_it_ends_then_kept_in_the_history() {
        let dir = temp_dir("live");
        let hub = Transfers::open(dir.clone()).unwrap();
        let ticket = hub.begin(Kind::Upload, start("mom", "beach.jpg"));
        ticket.add(4);
        let me = Viewer { person: "mom" };
        let view = hub.view(&me, &Ask::default(), Vec::new());
        assert_eq!(view.running.len(), 1);
        assert_eq!(view.running[0].bytes, 4);
        assert!(view.history.is_empty());
        ticket.add(6);
        ticket.landed("beach (2).jpg", "Shared/beach (2).jpg", "/srv/vault/Shared/beach (2).jpg");
        let view = hub.view(&me, &Ask::default(), Vec::new());
        assert!(view.running.is_empty());
        assert_eq!(view.history.len(), 1);
        let r = &view.history[0];
        assert_eq!((r.outcome.as_str(), r.name.as_str(), r.bytes, r.place.as_str()), ("done", "beach (2).jpg", 10, "Shared/beach (2).jpg"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_dropped_ticket_is_written_as_stopped() {
        let dir = temp_dir("drop");
        let hub = Transfers::open(dir.clone()).unwrap();
        drop(hub.begin(Kind::Download, start("owner", "film.mkv")));
        let view = hub.view(&Viewer { person: "owner" }, &Ask::default(), Vec::new());
        assert_eq!(view.history[0].outcome, "stopped");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_owner_sees_everyone_but_those_who_keep_theirs_private() {
        let dir = temp_dir("see");
        let hub = Transfers::open(dir.clone()).unwrap();
        hub.begin(Kind::Upload, start("mom", "a.jpg")).done();
        hub.begin(Kind::Upload, start("owner", "b.jpg")).done();
        hub.begin(Kind::Upload, start("wife", "c.jpg")).done();
        let names = |v: View| v.history.into_iter().map(|r| r.name).collect::<Vec<_>>();
        assert_eq!(names(hub.view(&Viewer { person: "owner" }, &Ask::default(), Vec::new())), ["c.jpg", "b.jpg", "a.jpg"]);
        // Others see only their own, the owner's included.
        assert_eq!(names(hub.view(&Viewer { person: "mom" }, &Ask::default(), Vec::new())), ["a.jpg"]);
        hub.set_private("Wife", true).unwrap();
        assert_eq!(names(hub.view(&Viewer { person: "owner" }, &Ask::default(), Vec::new())), ["b.jpg", "a.jpg"]);
        // The choice outlives a restart, and hiding removed nothing.
        let again = Transfers::open(dir.clone()).unwrap();
        assert!(again.view(&Viewer { person: "wife" }, &Ask::default(), Vec::new()).private);
        assert_eq!(names(again.view(&Viewer { person: "wife" }, &Ask::default(), Vec::new())), ["c.jpg"]);
        // The owner can narrow to one person.
        let ask = Ask { person: "mom".into(), ..Ask::default() };
        assert_eq!(names(again.view(&Viewer { person: "owner" }, &ask, Vec::new())), ["a.jpg"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    // A backup job's files are their person's alone: the owner does not see them, while the
    // ordinary rule (the owner sees others' unless they opt out) stays as it was.
    #[test]
    fn a_mine_only_transfer_is_seen_by_its_person_alone() {
        let dir = temp_dir("mine");
        let hub = Transfers::open(dir.clone()).unwrap();
        hub.begin(Kind::Upload, start("mom", "ordinary.jpg")).done();
        let live = hub.begin(Kind::Upload, Start { mine_only: true, ..start("mom", "fg-01.bin") });
        let names = |v: &View| v.history.iter().map(|r| r.name.clone()).chain(v.running.iter().map(|r| r.name.clone())).collect::<Vec<_>>();
        let owner = hub.view(&Viewer { person: "owner" }, &Ask::default(), Vec::new());
        assert_eq!(names(&owner), ["ordinary.jpg"], "the owner sees the ordinary one, not the job's file under way");
        let mom = hub.view(&Viewer { person: "mom" }, &Ask::default(), Vec::new());
        assert_eq!(names(&mom), ["ordinary.jpg", "fg-01.bin"]);
        live.done();
        assert_eq!(names(&hub.view(&Viewer { person: "owner" }, &Ask { person: "mom".into(), ..Ask::default() }, Vec::new())), ["ordinary.jpg"]);
        assert_eq!(names(&hub.view(&Viewer { person: "mom" }, &Ask::default(), Vec::new())), ["fg-01.bin", "ordinary.jpg"]);
        // Old lines (without the mark) still check, and the chain holds.
        assert!(hub.verify().intact);
        let text = std::fs::read_to_string(dir.join(LOG_FILE)).unwrap();
        assert_eq!(text.matches("mineOnly").count(), 1, "only the marked line carries the mark");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn pages_go_back_in_order_across_chunks() {
        let dir = temp_dir("pages");
        let hub = Transfers::open(dir.clone()).unwrap();
        // Long names push the file past several read-back chunks.
        let long = "x".repeat(900);
        for i in 0..300 {
            hub.record(Kind::Fetch, start("owner", &format!("{i:03}{long}")), 0, 1, "done", "");
        }
        let me = Viewer { person: "owner" };
        let mut seen = Vec::new();
        let mut before = None;
        loop {
            let view = hub.view(&me, &Ask { before, limit: Some(70), ..Ask::default() }, Vec::new());
            seen.extend(view.history.iter().map(|r| r.seq));
            before = view.history.last().map(|r| r.seq);
            if !view.more {
                break;
            }
        }
        assert_eq!(seen, (1..=300).rev().collect::<Vec<u64>>());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_changed_line_breaks_the_chain() {
        let dir = temp_dir("chain");
        let hub = Transfers::open(dir.clone()).unwrap();
        for name in ["a", "b", "c"] {
            hub.begin(Kind::Upload, start("mom", name)).done();
        }
        assert!(hub.verify().intact);
        assert_eq!(hub.verify().entries, 3);
        let file = dir.join(LOG_FILE);
        let text = std::fs::read_to_string(&file).unwrap().replace("Shared/b", "Shared/z");
        std::fs::write(&file, text).unwrap();
        let verdict = hub.verify();
        assert!(!verdict.intact);
        assert_eq!(verdict.broken_at, Some(2));
        // Opened again, it goes on recording after the last line.
        let again = Transfers::open(dir.clone()).unwrap();
        again.begin(Kind::Upload, start("mom", "d")).done();
        assert_eq!(again.verify().entries, 4);
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! My Activity: a strictly per-account activity feed for the authenticated user's Home
//! Activity Center (recent transfers — running, done, failed, stopped — and backup job
//! outcomes), sorted newest-first.
//!
//! Isolation invariant: `feed_for` and `feed_with_backups` return ONLY items belonging to
//! `person` (case-insensitive exact match). The Owner never sees a member's items, a member
//! never sees the Owner's or another member's items, and Castle Lock (`.castle/lock`)
//! entries never appear in any feed.

use std::{
    collections::HashMap,
    io::BufRead,
    path::{Path, PathBuf},
};

use serde::{Deserialize, Serialize};
use serde_json::Value;

use crate::{
    backups::{Backups, Info as BackupInfo, JobView, Landed, Mode as BackupMode, SENDING},
    transfers::{self, Ask, Kind as TransferKind, LiveRow, Record, Transfers, Viewer},
};

const BACKUPS_LOG: &str = "backups.log";
/// Upper bound for one feed response.
pub const MAX_LIMIT: usize = 500;

/// One entry in a person's personal Activity Center feed.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq, Eq)]
#[serde(rename_all = "camelCase")]
pub struct ActivityItem {
    /// Stable identifier (transfer id or backup job id).
    pub id: String,
    /// Where this item came from: `"transfer"` or `"backup"`.
    pub source: String,
    /// Operation kind: `"upload"`, `"download"`, `"fetch"`, `"backup"`, or `"copy"`.
    pub kind: String,
    /// State or outcome: `"running"`, `"done"`, `"failed"`, `"stopped"`, `"sending"`,
    /// `"verifying"`, or `"verified"`.
    pub status: String,
    /// File name or backup job name.
    pub title: String,
    /// Vault or destination place (never a Lock path).
    pub place: String,
    /// Device name, when known.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub device: String,
    /// Bytes transferred or landed so far.
    pub bytes: u64,
    /// Total expected bytes, when known.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_bytes: Option<u64>,
    /// Primary sort timestamp (ms since 1970): completion/update time, or start time while live.
    pub at: u64,
    /// When the operation began (ms since 1970).
    pub started: u64,
    /// Failure or stop reason, if any.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub error: String,
}

fn transfer_kind_str(kind: TransferKind) -> &'static str {
    match kind {
        TransferKind::Upload => "upload",
        TransferKind::Download => "download",
        TransferKind::Fetch => "fetch",
    }
}

fn backup_mode_str(mode: BackupMode) -> &'static str {
    match mode {
        BackupMode::Backup => "backup",
        BackupMode::Copy => "copy",
    }
}

fn is_lock_entry(place: &str, disk_or_source: &str, title: &str) -> bool {
    transfers::is_lock_path(place)
        || transfers::is_lock_path(disk_or_source)
        || transfers::is_lock_path(title)
}

fn from_live_row(row: LiveRow) -> Option<ActivityItem> {
    if is_lock_entry(&row.place, &row.disk, &row.name) || transfers::is_lock_path(&row.from) {
        return None;
    }
    Some(ActivityItem {
        id: row.id,
        source: "transfer".into(),
        kind: transfer_kind_str(row.kind).into(),
        status: "running".into(),
        title: row.name,
        place: row.place,
        device: row.device,
        bytes: row.bytes,
        total_bytes: row.size,
        at: row.started,
        started: row.started,
        error: String::new(),
    })
}

fn from_record(r: Record) -> Option<ActivityItem> {
    if is_lock_entry(&r.place, &r.disk, &r.name) || transfers::is_lock_path(&r.from) {
        return None;
    }
    Some(ActivityItem {
        id: r.id,
        source: "transfer".into(),
        kind: transfer_kind_str(r.kind).into(),
        status: r.outcome,
        title: r.name,
        place: r.place,
        device: r.device,
        bytes: r.bytes,
        total_bytes: r.size,
        at: if r.at > 0 { r.at } else { r.started },
        started: r.started,
        error: r.error,
    })
}

fn from_backup_view(job: JobView) -> Option<ActivityItem> {
    if is_lock_entry(&job.info.place, &job.info.source, &job.info.name) {
        return None;
    }
    Some(ActivityItem {
        id: job.id,
        source: "backup".into(),
        kind: backup_mode_str(job.info.mode).into(),
        status: job.state,
        title: job.info.name,
        place: job.info.place,
        device: job.info.device,
        bytes: job.bytes_landed,
        total_bytes: Some(job.info.bytes_total),
        at: if job.updated > 0 { job.updated } else { job.created },
        started: job.created,
        error: job.error,
    })
}

#[derive(Deserialize)]
struct BackupLogLine {
    at: u64,
    job: String,
    person: String,
    what: String,
    data: Value,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase")]
struct BackupStateData {
    state: String,
    #[serde(default)]
    error: String,
}

struct ReadOnlyBackupJob {
    id: String,
    info: BackupInfo,
    created: u64,
    updated: u64,
    state: String,
    error: String,
    files: HashMap<String, u64>,
}

fn resolve_backups_log(root: &Path) -> Option<PathBuf> {
    if root.is_file() {
        return Some(root.to_path_buf());
    }
    let direct = root.join(BACKUPS_LOG);
    if direct.is_file() {
        return Some(direct);
    }
    let nested = root.join(crate::META_DIR).join("security").join(BACKUPS_LOG);
    if nested.is_file() {
        return Some(nested);
    }
    None
}

/// Reads `person`'s backup outcomes directly from `backups.log` (read-only, never mutates).
fn read_backups_for(person: &str, backups_root: &Path) -> Vec<ActivityItem> {
    let Some(file_path) = resolve_backups_log(backups_root) else {
        return Vec::new();
    };
    let Ok(file) = std::fs::File::open(file_path) else {
        return Vec::new();
    };
    let mut jobs: HashMap<String, ReadOnlyBackupJob> = HashMap::new();
    for raw in std::io::BufReader::new(file).lines().map_while(Result::ok) {
        if raw.trim().is_empty() {
            continue;
        }
        let Ok(line) = serde_json::from_str::<BackupLogLine>(&raw) else {
            continue;
        };
        if !line.person.eq_ignore_ascii_case(person) {
            continue;
        }
        if line.what == "created" {
            if let Ok(info) = serde_json::from_value::<BackupInfo>(line.data) {
                jobs.insert(
                    line.job.clone(),
                    ReadOnlyBackupJob {
                        id: line.job,
                        info,
                        created: line.at,
                        updated: line.at,
                        state: SENDING.into(),
                        error: String::new(),
                        files: HashMap::new(),
                    },
                );
            }
            continue;
        }
        let Some(job) = jobs.get_mut(&line.job) else {
            continue;
        };
        job.updated = line.at;
        match line.what.as_str() {
            "file" => {
                if let Ok(landed) = serde_json::from_value::<Landed>(line.data) {
                    job.files.insert(landed.path, landed.size);
                }
            }
            "state" => {
                if let Ok(s) = serde_json::from_value::<BackupStateData>(line.data) {
                    job.state = s.state;
                    job.error = s.error;
                }
            }
            _ => {}
        }
    }
    jobs.into_values()
        .filter_map(|job| {
            if is_lock_entry(&job.info.place, &job.info.source, &job.info.name) {
                return None;
            }
            let bytes_landed: u64 = job.files.values().copied().sum();
            Some(ActivityItem {
                id: job.id,
                source: "backup".into(),
                kind: backup_mode_str(job.info.mode).into(),
                status: job.state,
                title: job.info.name,
                place: job.info.place,
                device: job.info.device,
                bytes: bytes_landed,
                total_bytes: Some(job.info.bytes_total),
                at: if job.updated > 0 { job.updated } else { job.created },
                started: job.created,
                error: job.error,
            })
        })
        .collect()
}

fn collect_transfers(viewer: &Viewer, transfers: &Transfers, extra_live: Vec<LiveRow>, limit: usize) -> Vec<ActivityItem> {
    let person = viewer.person;
    let view = transfers.view(
        viewer,
        &Ask { limit: Some(limit.clamp(1, transfers::MAX_PAGE)), ..Ask::default() },
        extra_live,
    );
    let mut items = Vec::with_capacity(view.running.len() + view.history.len());
    for row in view.running {
        if row.person.eq_ignore_ascii_case(person)
            && let Some(item) = from_live_row(row)
        {
            items.push(item);
        }
    }
    for record in view.history {
        if record.person.eq_ignore_ascii_case(person)
            && let Some(item) = from_record(record)
        {
            items.push(item);
        }
    }
    items
}

fn sort_and_truncate(items: &mut Vec<ActivityItem>, limit: usize) {
    items.sort_by(|a, b| b.at.cmp(&a.at).then_with(|| b.started.cmp(&a.started)).then_with(|| a.id.cmp(&b.id)));
    items.truncate(limit);
}

/// Strictly per-account activity feed combining `person`'s own live and historical transfers
/// with `person`'s own backup outcomes from `backups_root` (if provided), newest first.
#[allow(dead_code)] // for a caller with the log and no hub; the box has one
pub fn feed_for(person: &str, transfers: &Transfers, backups_root: Option<&Path>, limit: usize) -> Vec<ActivityItem> {
    let person = person.trim();
    if person.is_empty() || limit == 0 {
        return Vec::new();
    }
    let effective = limit.min(MAX_LIMIT);
    let mut items = collect_transfers(&Viewer { person, folder: None }, transfers, Vec::new(), effective);
    if let Some(root) = backups_root {
        items.extend(read_backups_for(person, root));
    }
    sort_and_truncate(&mut items, effective);
    items
}

/// Same strictly per-account feed using an already-open `Backups` hub and live downloader rows
/// (`GET /api/v1/my-activity` in `main.rs`).
pub fn feed_with_backups(
    viewer: &Viewer,
    transfers: &Transfers,
    backups: Option<&Backups>,
    extra_live: Vec<LiveRow>,
    limit: usize,
) -> Vec<ActivityItem> {
    let person = viewer.person.trim();
    if person.is_empty() || limit == 0 {
        return Vec::new();
    }
    let effective = limit.min(MAX_LIMIT);
    let mut items = collect_transfers(&Viewer { person, folder: viewer.folder }, transfers, extra_live, effective);
    if let Some(hub) = backups {
        items.extend(hub.list(person).into_iter().filter_map(from_backup_view));
    }
    sort_and_truncate(&mut items, effective);
    items
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::collections::HashSet;
    use std::io::Write;

    use serde_json::json;
    use sha2::{Digest, Sha256};

    use crate::transfers::{Kind, Start};

    fn scratch(label: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-my-activity-{label}-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn write_backup_lines(dir: &Path, entries: &[(u64, &str, &str, &str, Value)]) {
        let mut prev = "0".repeat(64);
        let mut f = std::fs::File::create(dir.join(BACKUPS_LOG)).unwrap();
        for (idx, (at, job, person, what, data)) in entries.iter().enumerate() {
            let mut body = json!({
                "seq": (idx as u64) + 1,
                "at": at,
                "job": job,
                "person": person,
                "what": what,
                "data": data,
                "prev": prev,
                "hash": "",
            });
            let digest: String = Sha256::digest(serde_json::to_string(&body).unwrap().as_bytes())
                .iter()
                .map(|b| format!("{b:02x}"))
                .collect();
            body["hash"] = json!(digest);
            prev = digest;
            writeln!(f, "{}", serde_json::to_string(&body).unwrap()).unwrap();
        }
    }

    fn transfer_start(person: &str, name: &str, place: &str) -> Start {
        Start {
            person: person.into(),
            device: "TestBrowser".into(),
            name: name.into(),
            place: place.into(),
            disk: format!("/srv/vault/{place}"),
            size: Some(100),
            ..Start::default()
        }
    }

    #[test]
    fn owner_and_member_get_completely_disjoint_feeds() {
        let dir = scratch("disjoint");
        let transfers = Transfers::open(dir.clone()).unwrap();

        // Transfers across owner, mom, and third (running, done, failed, stopped).
        let mom_live = transfers.begin(Kind::Upload, transfer_start("mom", "mom-live.pdf", "People/mom/Docs/mom-live.pdf"));
        mom_live.add(42);
        transfers.record(Kind::Upload, transfer_start("mom", "mom-done.jpg", "People/mom/Photos/mom-done.jpg"), 1_000, 100, "done", "");
        transfers.record(Kind::Download, transfer_start("mom", "mom-failed.pdf", "People/mom/Taxes/mom-failed.pdf"), 1_100, 10, "failed", "disk full");
        drop(transfers.begin(Kind::Download, transfer_start("mom", "mom-stopped.zip", "People/mom/mom-stopped.zip")));

        transfers.record(Kind::Upload, transfer_start("owner", "owner-done.jpg", "Shared/owner-done.jpg"), 1_200, 100, "done", "");
        let owner_live = transfers.begin(Kind::Upload, transfer_start("owner", "owner-live.bin", "People/owner/owner-live.bin"));
        transfers.record(Kind::Fetch, transfer_start("third", "third-fetch.mkv", "People/third/third-fetch.mkv"), 1_300, 50, "done", "");

        // Backup jobs for owner, mom, and third.
        write_backup_lines(
            &dir,
            &[
                (
                    2_000,
                    "job-owner-1",
                    "owner",
                    "created",
                    json!({ "name": "Owner Laptop", "mode": "backup", "source": "/home/owner", "device": "ThinkPad", "route": "vault", "place": "People/owner/Backups", "filesTotal": 3, "bytesTotal": 300, "compression": "none" }),
                ),
                (
                    2_500,
                    "job-owner-1",
                    "owner",
                    "file",
                    json!({ "path": "a.txt", "size": 300, "sha256": "aa", "md5": "bb" }),
                ),
                (
                    3_000,
                    "job-owner-1",
                    "owner",
                    "state",
                    json!({ "state": "verified", "report": "ok", "error": "" }),
                ),
                (
                    4_000,
                    "job-mom-1",
                    "mom",
                    "created",
                    json!({ "name": "Mom Phone", "mode": "copy", "source": "/phone/DCIM", "device": "Pixel", "route": "vault", "place": "People/mom/Phone", "filesTotal": 1, "bytesTotal": 500, "compression": "none" }),
                ),
                (
                    4_500,
                    "job-mom-1",
                    "mom",
                    "state",
                    json!({ "state": "failed", "report": "", "error": "checksum mismatch" }),
                ),
                (
                    5_000,
                    "job-third-1",
                    "third",
                    "created",
                    json!({ "name": "Third Archive", "mode": "backup", "source": "/tmp/a", "device": "Mac", "route": "vault", "place": "People/third/Arc", "filesTotal": 1, "bytesTotal": 10, "compression": "none" }),
                ),
            ],
        );

        let owner_feed = feed_for("owner", &transfers, Some(&dir), 50);
        let mom_feed = feed_for("mom", &transfers, Some(&dir), 50);
        let third_feed = feed_for("third", &transfers, Some(&dir), 50);

        let owner_titles: Vec<&str> = owner_feed.iter().map(|i| i.title.as_str()).collect();
        let mom_titles: Vec<&str> = mom_feed.iter().map(|i| i.title.as_str()).collect();
        let third_titles: Vec<&str> = third_feed.iter().map(|i| i.title.as_str()).collect();

        // Owner sees ONLY owner's 2 transfers + 1 backup (never mom or third).
        assert_eq!(owner_feed.len(), 3, "{owner_feed:?}");
        for title in ["owner-live.bin", "owner-done.jpg", "Owner Laptop"] {
            assert!(owner_titles.contains(&title), "missing {title} in {owner_titles:?}");
        }
        assert!(owner_feed.iter().any(|i| i.source == "backup" && i.status == "verified" && i.bytes == 300));

        // Mom sees ONLY mom's 4 transfers + 1 backup (never owner or third).
        assert_eq!(mom_feed.len(), 5, "{mom_feed:?}");
        for title in ["mom-live.pdf", "mom-done.jpg", "mom-failed.pdf", "mom-stopped.zip", "Mom Phone"] {
            assert!(mom_titles.contains(&title), "missing {title} in {mom_titles:?}");
        }
        assert!(mom_feed.iter().any(|i| i.title == "mom-live.pdf" && i.status == "running" && i.bytes == 42));
        assert!(mom_feed.iter().any(|i| i.title == "mom-failed.pdf" && i.status == "failed" && i.error == "disk full"));
        assert!(mom_feed.iter().any(|i| i.title == "mom-stopped.zip" && i.status == "stopped"));
        assert!(mom_feed.iter().any(|i| i.source == "backup" && i.kind == "copy" && i.status == "failed" && i.error == "checksum mismatch"));

        // Third sees ONLY third's 1 transfer + 1 backup.
        assert_eq!(third_feed.len(), 2, "{third_feed:?}");
        for title in ["third-fetch.mkv", "Third Archive"] {
            assert!(third_titles.contains(&title), "missing {title} in {third_titles:?}");
        }

        // Feeds are completely disjoint across accounts (no shared ids or titles).
        let owner_ids: HashSet<&str> = owner_feed.iter().map(|i| i.id.as_str()).collect();
        let mom_ids: HashSet<&str> = mom_feed.iter().map(|i| i.id.as_str()).collect();
        let third_ids: HashSet<&str> = third_feed.iter().map(|i| i.id.as_str()).collect();
        assert!(owner_ids.is_disjoint(&mom_ids));
        assert!(owner_ids.is_disjoint(&third_ids));
        assert!(mom_ids.is_disjoint(&third_ids));

        // Every feed is sorted newest-first.
        for feed in [&owner_feed, &mom_feed, &third_feed] {
            assert!(feed.windows(2).all(|w| w[0].at >= w[1].at), "not sorted newest-first: {feed:?}");
        }

        // In-memory `feed_with_backups` matches `feed_for` for each person.
        let backups = Backups::open(dir.clone()).unwrap();
        assert_eq!(feed_with_backups(&Viewer { person: "owner", folder: None }, &transfers, Some(&backups), Vec::new(), 50), owner_feed);
        assert_eq!(feed_with_backups(&Viewer { person: "mom", folder: None }, &transfers, Some(&backups), Vec::new(), 50), mom_feed);

        drop(mom_live);
        drop(owner_live);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn lock_entries_are_excluded_from_activity_feed() {
        let dir = scratch("lock");
        let transfers = Transfers::open(dir.clone()).unwrap();

        transfers.record(Kind::Upload, transfer_start("mom", "lock-blob", ".castle/lock/blob-1"), 1_000, 50, "done", "");
        transfers.record(Kind::Upload, transfer_start("mom", "normal.pdf", "People/mom/normal.pdf"), 1_100, 50, "done", "");
        write_backup_lines(
            &dir,
            &[
                (
                    2_000,
                    "job-lock",
                    "mom",
                    "created",
                    json!({ "name": "Lock Backup", "mode": "backup", "source": "/srv/.castle/lock", "device": "Phone", "route": "vault", "place": ".castle/lock/backup", "filesTotal": 1, "bytesTotal": 10, "compression": "none" }),
                ),
                (
                    2_100,
                    "job-ok",
                    "mom",
                    "created",
                    json!({ "name": "Photos Backup", "mode": "backup", "source": "/phone/Photos", "device": "Phone", "route": "vault", "place": "People/mom/Photos", "filesTotal": 1, "bytesTotal": 10, "compression": "none" }),
                ),
            ],
        );

        let feed = feed_for("mom", &transfers, Some(&dir), 50);
        let titles: Vec<&str> = feed.iter().map(|i| i.title.as_str()).collect();
        assert_eq!(titles.len(), 2, "{feed:?}");
        assert!(titles.contains(&"normal.pdf"));
        assert!(titles.contains(&"Photos Backup"));
        assert!(!titles.contains(&"lock-blob"));
        assert!(!titles.contains(&"Lock Backup"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn empty_person_and_limit_are_enforced() {
        let dir = scratch("bounds");
        let transfers = Transfers::open(dir.clone()).unwrap();
        transfers.record(Kind::Upload, transfer_start("mom", "a.txt", "People/mom/a.txt"), 100, 1, "done", "");
        transfers.record(Kind::Upload, transfer_start("mom", "b.txt", "People/mom/b.txt"), 200, 1, "done", "");
        transfers.record(Kind::Upload, transfer_start("mom", "c.txt", "People/mom/c.txt"), 300, 1, "done", "");

        assert!(feed_for("", &transfers, None, 10).is_empty());
        assert!(feed_for("   ", &transfers, None, 10).is_empty());
        assert!(feed_for("mom", &transfers, None, 0).is_empty());

        let limited = feed_for("mom", &transfers, None, 2);
        assert_eq!(limited.len(), 2);
        assert!(limited[0].at >= limited[1].at);
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! What changed: every day the box lists the files in the folders it watches (name, size,
//! last change) and compares the list with yesterday's. What was added, removed or changed
//! is kept as a report, newest first, for Security > What changed.
//!
//! It only reads. Listing a folder reads no file's contents, so a drive of hundreds of
//! thousands of files is listed in minutes, once a day, and rests the rest of the time.
//! A change is a different size or a different time of last change; a file whose bytes
//! changed while both stayed the same is not seen (the checksum list made on the box by
//! castle-checksums covers that, by reading every byte).
//!
//! Rolling a change back needs a kept copy of the file as it was: this lists, it does not
//! keep copies.

use std::collections::HashMap;
use std::io::{BufRead, Write};
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::{SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};

/// Reports kept, across all folders.
const MAX_REPORTS: usize = 60;
/// Changes listed in one report; the counts are always whole.
const MAX_ITEMS: usize = 300;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Change {
    /// added, removed or changed
    pub kind: String,
    /// Under the watched folder, with forward slashes.
    pub path: String,
    pub size: u64,
    /// When the file says it last changed (ms); for a removed file, the last time known.
    pub modified: u64,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Report {
    pub at: u64,
    pub folder: String,
    /// The first look at this folder: everything is new, so nothing is listed as added.
    pub first: bool,
    pub files: u64,
    pub added: u64,
    pub removed: u64,
    pub changed: u64,
    /// The most recent changes first.
    pub items: Vec<Change>,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    reports: Vec<Report>,
}

pub struct Changes {
    dir: PathBuf,
    running: AtomicBool,
    kept: Mutex<Kept>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub folders: Vec<String>,
    pub running: bool,
    pub reports: Vec<Report>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// Every file under `root`: path below it -> (size, last change). Links are not followed;
/// the vault's own folder is left out.
pub fn list(root: &Path, meta_dir: &str) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    let mut stack = vec![(root.to_path_buf(), String::new())];
    while let Some((dir, prefix)) = stack.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().to_string();
            if name == meta_dir {
                continue;
            }
            let Ok(kind) = entry.file_type() else { continue };
            let rel = if prefix.is_empty() { name.clone() } else { format!("{prefix}/{name}") };
            if kind.is_symlink() {
                continue;
            } else if kind.is_dir() {
                stack.push((entry.path(), rel));
            } else if let Ok(meta) = entry.metadata() {
                out.insert(rel, (meta.len(), meta.modified().map(millis).unwrap_or(0)));
            }
        }
    }
    out
}

/// What is different between yesterday's list and today's.
pub fn compare(before: &HashMap<String, (u64, u64)>, now: &HashMap<String, (u64, u64)>) -> (Vec<Change>, u64, u64, u64) {
    let mut items = Vec::new();
    let (mut added, mut removed, mut changed) = (0, 0, 0);
    for (path, &(size, modified)) in now {
        match before.get(path) {
            None => {
                added += 1;
                items.push(Change { kind: "added".into(), path: path.clone(), size, modified });
            }
            Some(&(s, m)) if s != size || m != modified => {
                changed += 1;
                items.push(Change { kind: "changed".into(), path: path.clone(), size, modified });
            }
            _ => {}
        }
    }
    for (path, &(size, modified)) in before {
        if !now.contains_key(path) {
            removed += 1;
            items.push(Change { kind: "removed".into(), path: path.clone(), size, modified });
        }
    }
    items.sort_by(|a, b| b.modified.cmp(&a.modified).then_with(|| a.path.cmp(&b.path)));
    (items, added, removed, changed)
}

impl Changes {
    pub fn open(dir: PathBuf) -> Self {
        let kept = std::fs::read(dir.join("reports.json")).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self { dir, running: AtomicBool::new(false), kept: Mutex::new(kept) }
    }

    pub fn overview(&self, folders: &[PathBuf]) -> Overview {
        let reports = self.kept.lock().map(|k| k.reports.clone()).unwrap_or_default();
        Overview { folders: folders.iter().map(|f| f.display().to_string()).collect(), running: self.running.load(Ordering::Relaxed), reports }
    }

    /// Lists each folder and compares it with its last list. One run at a time: false when
    /// one is already going.
    pub fn run(&self, folders: &[PathBuf], meta_dir: &str) -> bool {
        if self.running.swap(true, Ordering::SeqCst) {
            return false;
        }
        for folder in folders.iter().filter(|f| f.is_dir()) {
            if let Some(report) = self.check(folder, meta_dir) {
                if let Ok(mut kept) = self.kept.lock() {
                    kept.reports.insert(0, report);
                    kept.reports.truncate(MAX_REPORTS);
                    if let Ok(raw) = serde_json::to_vec(&*kept) {
                        crate::write_if_changed(&self.dir.join("reports.json"), &raw);
                    }
                }
            }
        }
        self.running.store(false, Ordering::SeqCst);
        true
    }

    fn manifest_file(&self, folder: &Path) -> PathBuf {
        use sha2::Digest;
        let key: String = sha2::Sha256::digest(folder.to_string_lossy().as_bytes()).iter().take(8).map(|b| format!("{b:02x}")).collect();
        self.dir.join(format!("{key}.tsv"))
    }

    fn check(&self, folder: &Path, meta_dir: &str) -> Option<Report> {
        let file = self.manifest_file(folder);
        let first = !file.is_file();
        let before = if first { HashMap::new() } else { read_manifest(&file) };
        let now = list(folder, meta_dir);
        let (mut items, added, removed, changed) = compare(&before, &now);
        if !first && added + removed + changed == 0 {
            return None; // nothing to say, nothing to write
        }
        write_manifest(&file, &now);
        if first {
            items.clear();
        }
        items.truncate(MAX_ITEMS);
        Some(Report {
            at: now_ms(),
            folder: folder.display().to_string(),
            first,
            files: now.len() as u64,
            added: if first { 0 } else { added },
            removed,
            changed,
            items,
        })
    }
}

fn read_manifest(file: &Path) -> HashMap<String, (u64, u64)> {
    let mut out = HashMap::new();
    let Ok(handle) = std::fs::File::open(file) else { return out };
    for line in std::io::BufReader::new(handle).lines().map_while(Result::ok) {
        let mut parts = line.rsplitn(3, '\t');
        let (Some(modified), Some(size), Some(path)) = (parts.next(), parts.next(), parts.next()) else { continue };
        if let (Ok(size), Ok(modified)) = (size.parse(), modified.parse()) {
            out.insert(path.to_string(), (size, modified));
        }
    }
    out
}

fn write_manifest(file: &Path, files: &HashMap<String, (u64, u64)>) {
    let Some(dir) = file.parent() else { return };
    let _ = std::fs::create_dir_all(dir);
    let tmp = file.with_extension("tsv.tmp");
    let Ok(handle) = std::fs::File::create(&tmp) else { return };
    let mut out = std::io::BufWriter::new(handle);
    let mut paths: Vec<&String> = files.keys().collect();
    paths.sort();
    for path in paths {
        let (size, modified) = files[path];
        if path.contains('\n') {
            continue;
        }
        let _ = writeln!(out, "{path}\t{size}\t{modified}");
    }
    if out.flush().is_ok() {
        drop(out);
        let _ = std::fs::rename(&tmp, file);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-changes-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn a_second_look_reports_what_was_added_removed_and_changed() {
        let root = scratch();
        let watched = root.join("drive");
        std::fs::create_dir_all(watched.join("Photos")).unwrap();
        std::fs::create_dir_all(watched.join(".castle")).unwrap();
        std::fs::write(watched.join("Photos/a.jpg"), b"a").unwrap();
        std::fs::write(watched.join("Photos/b.jpg"), b"b").unwrap();
        std::fs::write(watched.join(".castle/token"), b"secret").unwrap();
        let changes = Changes::open(root.join("state"));
        assert!(changes.run(&[watched.clone()], ".castle"));
        let first = changes.overview(&[]).reports;
        assert_eq!(first.len(), 1);
        assert!(first[0].first && first[0].files == 2 && first[0].items.is_empty());

        // Nothing different: no new report.
        changes.run(&[watched.clone()], ".castle");
        assert_eq!(changes.overview(&[]).reports.len(), 1);

        std::fs::remove_file(watched.join("Photos/a.jpg")).unwrap();
        std::fs::write(watched.join("Photos/b.jpg"), b"bigger").unwrap();
        std::fs::write(watched.join("Photos/c.jpg"), b"c").unwrap();
        changes.run(&[watched.clone()], ".castle");
        let latest = &changes.overview(&[]).reports[0];
        assert_eq!((latest.added, latest.removed, latest.changed), (1, 1, 1));
        let kinds: Vec<(&str, &str)> = latest.items.iter().map(|c| (c.kind.as_str(), c.path.as_str())).collect();
        assert!(kinds.contains(&("added", "Photos/c.jpg")) && kinds.contains(&("removed", "Photos/a.jpg")) && kinds.contains(&("changed", "Photos/b.jpg")));
        // Kept across a restart.
        assert_eq!(Changes::open(root.join("state")).overview(&[]).reports.len(), 2);
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_name_with_tabs_survives_the_list() {
        let root = scratch();
        let file = root.join("m.tsv");
        let mut files = HashMap::new();
        files.insert("odd\tname.txt".to_string(), (5, 7));
        write_manifest(&file, &files);
        assert_eq!(read_manifest(&file).get("odd\tname.txt"), Some(&(5, 7)));
        std::fs::remove_dir_all(root).unwrap();
    }
}

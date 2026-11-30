//! Work on files that takes longer than one request should wait: copying.
//!
//! A copy is started, answers at once with a job, and carries on in the background. The app
//! asks how far it is (`list`) and can stop it (`stop`). A copy never writes over anything:
//! a name that is taken becomes "name (2)". A copy that is stopped or fails takes away the
//! unfinished item it was on; items it had already finished stay.
//!
//! Jobs live in memory. A box that restarts mid-copy forgets the job, and what it had half
//! written is left under the name it was being copied to.

use std::{
    io::{Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, Ordering},
    },
    time::{SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

/// Finished jobs are kept this long so the app can show how they ended.
const KEPT_MS: u64 = 10 * 60 * 1000;
const MAX_JOBS: usize = 50;
const BUFFER_BYTES: usize = 1024 * 1024;
const RUNNING: &str = "running";
const DONE: &str = "done";
const FAILED: &str = "failed";
const STOPPED: &str = "stopped";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    /// What it is doing: "copy".
    pub what: &'static str,
    /// What is being copied, in words: a name, or "3 items".
    pub name: String,
    /// The folder it goes into.
    pub to: String,
    /// running, done, failed or stopped.
    pub state: &'static str,
    pub error: String,
    pub bytes: u64,
    pub bytes_total: u64,
    pub files: u64,
    pub files_total: u64,
    pub started: u64,
    pub ended: u64,
}

struct Job {
    view: Mutex<JobView>,
    stop: AtomicBool,
}

#[derive(Default)]
pub struct Jobs {
    list: Mutex<Vec<Arc<Job>>>,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

enum Halt {
    Stopped,
    Failed(std::io::Error),
}

impl From<std::io::Error> for Halt {
    fn from(e: std::io::Error) -> Self {
        Self::Failed(e)
    }
}

/// The size and number of files under `path`. Links are not followed and not counted.
fn measure(path: &Path, bytes: &mut u64, files: &mut u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return };
    if meta.file_type().is_symlink() {
        return;
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
            measure(&entry.path(), bytes, files);
        }
    } else {
        *bytes += meta.len();
        *files += 1;
    }
}

impl Job {
    fn update(&self, change: impl FnOnce(&mut JobView)) {
        change(&mut self.view.lock().unwrap_or_else(|e| e.into_inner()));
    }

    fn copy_file(&self, from: &Path, to: &Path) -> Result<(), Halt> {
        let mut source = std::fs::File::open(from)?;
        let mut made = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        let mut buffer = vec![0u8; BUFFER_BYTES];
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(Halt::Stopped);
            }
            let read = source.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            made.write_all(&buffer[..read])?;
            self.update(|v| v.bytes += read as u64);
        }
        made.sync_all()?;
        // The copy keeps the original's date, so sorting by date still means something.
        if let Ok(modified) = source.metadata().and_then(|m| m.modified()) {
            let _ = made.set_modified(modified);
        }
        self.update(|v| v.files += 1);
        Ok(())
    }

    fn copy_tree(&self, from: &Path, to: &Path) -> Result<(), Halt> {
        let meta = std::fs::symlink_metadata(from)?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        if !meta.is_dir() {
            return self.copy_file(from, to);
        }
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            self.copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        Ok(())
    }

    fn run(&self, items: &[PathBuf], target: &Path) {
        let (mut bytes, mut files) = (0, 0);
        for item in items {
            measure(item, &mut bytes, &mut files);
        }
        self.update(|v| {
            v.bytes_total = bytes;
            v.files_total = files;
        });
        let mut ended = (DONE, String::new());
        for item in items {
            let Some(name) = item.file_name().map(|n| n.to_string_lossy().to_string()) else { continue };
            let made = target.join(crate::free_name(target, &name));
            if let Err(halt) = self.copy_tree(item, &made) {
                remove_unfinished(&made);
                ended = match halt {
                    Halt::Stopped => (STOPPED, String::new()),
                    Halt::Failed(e) => {
                        eprintln!("[castled] a copy failed: {e}");
                        (FAILED, format!("{name} could not be copied: {}", plain_reason(&e)))
                    }
                };
                break;
            }
        }
        self.update(|v| {
            v.state = ended.0;
            v.error = ended.1;
            v.ended = now();
        });
    }
}

fn plain_reason(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => "that folder cannot be written to",
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => "the drive is full",
        std::io::ErrorKind::NotFound => "it is no longer there",
        _ => "the drive reported an error",
    }
}

fn remove_unfinished(path: &Path) {
    let _ = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(_) => Ok(()),
    };
}

impl Jobs {
    /// Starts copying `items` into the folder `target`. The caller has already checked that
    /// each may be read and that the folder may be added to.
    pub fn copy(&self, items: Vec<PathBuf>, target: PathBuf) -> JobView {
        let name = match items.as_slice() {
            [one] => one.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            many => format!("{} items", many.len()),
        };
        let view = JobView {
            id: crate::random_hex(8),
            what: "copy",
            name,
            to: target.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| target.display().to_string()),
            state: RUNNING,
            error: String::new(),
            bytes: 0,
            bytes_total: 0,
            files: 0,
            files_total: 0,
            started: now(),
            ended: 0,
        };
        let job = Arc::new(Job { view: Mutex::new(view.clone()), stop: AtomicBool::new(false) });
        {
            let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
            prune(&mut list);
            list.push(job.clone());
        }
        std::thread::spawn(move || job.run(&items, &target));
        view
    }

    /// Every job that is running or ended a short while ago, the newest first.
    pub fn list(&self) -> Vec<JobView> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut list);
        list.iter().rev().map(|job| job.view.lock().unwrap_or_else(|e| e.into_inner()).clone()).collect()
    }

    /// Asks a running job to stop. False when there is no such job.
    pub fn stop(&self, id: &str) -> bool {
        let list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = list.iter().find(|job| job.view.lock().is_ok_and(|v| v.id == id)) else { return false };
        job.stop.store(true, Ordering::Relaxed);
        true
    }
}

fn prune(list: &mut Vec<Arc<Job>>) {
    let cutoff = now().saturating_sub(KEPT_MS);
    list.retain(|job| job.view.lock().is_ok_and(|v| v.state == RUNNING || v.ended >= cutoff));
    if list.len() > MAX_JOBS {
        let extra = list.len() - MAX_JOBS;
        let mut dropped = 0;
        list.retain(|job| {
            let finished = job.view.lock().is_ok_and(|v| v.state != RUNNING);
            if finished && dropped < extra {
                dropped += 1;
                false
            } else {
                true
            }
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn wait_for(jobs: &Jobs, id: &str) -> JobView {
        for _ in 0..500 {
            let view = jobs.list().into_iter().find(|v| v.id == id).unwrap();
            if view.state != RUNNING {
                return view;
            }
            std::thread::sleep(std::time::Duration::from_millis(10));
        }
        panic!("the copy never ended");
    }

    #[test]
    fn a_copy_takes_everything_writes_over_nothing_and_counts_as_it_goes() {
        let dir = std::env::temp_dir().join(format!("castled-jobs-{}", crate::random_hex(6)));
        std::fs::create_dir_all(dir.join("from/album/deep")).unwrap();
        std::fs::create_dir_all(dir.join("to")).unwrap();
        std::fs::write(dir.join("from/album/deep/a.bin"), vec![7u8; 3000]).unwrap();
        std::fs::write(dir.join("from/album/b.txt"), b"hello").unwrap();
        std::fs::write(dir.join("from/one.txt"), b"one").unwrap();
        std::fs::write(dir.join("to/one.txt"), b"already here").unwrap();

        let jobs = Jobs::default();
        let started = jobs.copy(vec![dir.join("from/album"), dir.join("from/one.txt")], dir.join("to"));
        assert_eq!((started.name.as_str(), started.to.as_str(), started.state), ("2 items", "to", RUNNING));
        let ended = wait_for(&jobs, &started.id);
        assert_eq!((ended.state, ended.files, ended.files_total, ended.bytes, ended.bytes_total), (DONE, 3, 3, 3008, 3008));
        assert_eq!(std::fs::read(dir.join("to/album/deep/a.bin")).unwrap().len(), 3000);
        assert_eq!(std::fs::read(dir.join("to/one.txt")).unwrap(), b"already here", "nothing is written over");
        assert_eq!(std::fs::read(dir.join("to/one (2).txt")).unwrap(), b"one");
        assert!(dir.join("from/album/b.txt").exists(), "the originals stay");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_copy_that_fails_says_so_and_leaves_nothing_half_made() {
        let dir = std::env::temp_dir().join(format!("castled-jobs-{}", crate::random_hex(6)));
        std::fs::create_dir_all(dir.join("from")).unwrap();
        std::fs::write(dir.join("from/a.txt"), b"a").unwrap();
        let jobs = Jobs::default();
        // The folder to copy into is not there.
        let started = jobs.copy(vec![dir.join("from/a.txt")], dir.join("nowhere"));
        let ended = wait_for(&jobs, &started.id);
        assert_eq!(ended.state, FAILED);
        assert!(ended.error.starts_with("a.txt could not be copied"), "{}", ended.error);
        assert!(!dir.join("nowhere").exists());
        assert!(!jobs.stop("no-such-job"));
        let _ = std::fs::remove_dir_all(dir);
    }
}

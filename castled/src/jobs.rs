//! Work on files that takes longer than one request should wait: copying, and converting a
//! video into a kept copy that plays everywhere (only ever on command, never while playing).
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
/// Maximum conversion jobs allowed to run or wait in the queue at once.
pub const MAX_CONVERT_QUEUE: usize = 8;
/// Kill a stalled conversion if neither output time nor output bytes advance for this long.
const CONVERT_STALL: std::time::Duration = std::time::Duration::from_secs(5 * 60);
const BUFFER_BYTES: usize = 1024 * 1024;
const RUNNING: &str = "running";
const DONE: &str = "done";
const FAILED: &str = "failed";
const STOPPED: &str = "stopped";

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct JobView {
    pub id: String,
    /// What it is doing: "copy" or "convert". A conversion counts milliseconds of the
    /// video done in `bytes` / `bytes_total`.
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
    /// A conversion that puts the original in the bin once the new file is there (convert.rs).
    #[serde(skip_serializing_if = "std::ops::Not::not")]
    pub replaces: bool,
    /// The person who started it: only they see it (and can stop it).
    #[serde(skip)]
    pub owner: String,
}

struct Job {
    view: Mutex<JobView>,
    stop: AtomicBool,
    /// The space key the items are kept under, when they are in an encrypted space.
    from_key: Option<crate::space::Key>,
    /// The space key to keep the copies under, when the folder is in an encrypted space.
    to_key: Option<crate::space::Key>,
    /// What runs once every item is copied (a move of the storage root checks the copy and
    /// switches over): its error fails the job.
    then: Mutex<Option<Then>>,
    /// Copies keep their names exactly (a move of the storage root): a name that is taken
    /// fails the job, rather than becoming "name (2)". Each item made is listed here, so
    /// whoever started the job can take away exactly what it made.
    exact: Option<Made>,
}

/// The items an exact copy made, each once it was whole.
pub type Made = Arc<Mutex<Vec<PathBuf>>>;

/// Work done after a copy, before the job is called done.
pub type Then = Box<dyn FnOnce() -> Result<(), String> + Send>;

/// Work given to `run_work`: answers the name of the file it made, or why it did not
/// (None: it was asked to stop).
pub type Work = Box<dyn FnOnce(&Working) -> Result<String, Option<String>> + Send>;

/// What running work may ask of its job, and tell it.
pub struct Working<'a>(&'a Job);

impl Working<'_> {
    pub fn stopped(&self) -> bool {
        self.0.stop.load(Ordering::Relaxed)
    }

    pub fn progress(&self, done: u64) {
        self.0.update(|v| v.bytes = done.min(v.bytes_total));
    }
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

    /// `made` is set once `to` is there, made by this copy (never something that was there).
    fn copy_file(&self, from: &Path, to: &Path, made_it: &mut bool) -> Result<(), Halt> {
        let source = std::fs::File::open(from)?;
        let mut made = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
        *made_it = true;
        // Between two places kept the same way the bytes go across as they are; into an
        // encrypted space they are sealed, out of one they are opened.
        let same = self.from_key == self.to_key;
        let mut reader: Box<dyn Read> = match self.from_key.filter(|_| !same && crate::space::is_sealed_file(from)) {
            Some(key) => Box::new(crate::space::Opener::new(std::fs::File::open(from)?, &key)?),
            None => Box::new(std::fs::File::open(from)?),
        };
        let mut sealer = match self.to_key.filter(|_| !same) {
            Some(key) => Some(crate::space::Sealer::new(made.try_clone()?, &key)?),
            None => None,
        };
        let mut buffer = vec![0u8; BUFFER_BYTES];
        loop {
            if self.stop.load(Ordering::Relaxed) {
                return Err(Halt::Stopped);
            }
            let read = reader.read(&mut buffer)?;
            if read == 0 {
                break;
            }
            match sealer.as_mut() {
                Some(s) => s.write_all(&buffer[..read])?,
                None => made.write_all(&buffer[..read])?,
            }
            self.update(|v| v.bytes += read as u64);
        }
        if let Some(s) = sealer {
            s.finish()?;
        }
        made.sync_all()?;
        // The copy keeps the original's date, so sorting by date still means something.
        if let Ok(modified) = source.metadata().and_then(|m| m.modified()) {
            let _ = made.set_modified(modified);
        }
        self.update(|v| v.files += 1);
        Ok(())
    }

    /// Copies `from` to `to`, which must not be there. `made_it` is set once `to` is made by
    /// this copy: only then may a copy that fails take it away.
    fn copy_tree(&self, from: &Path, to: &Path, made_it: &mut bool) -> Result<(), Halt> {
        let meta = std::fs::symlink_metadata(from)?;
        if meta.file_type().is_symlink() {
            return Ok(());
        }
        if !meta.is_dir() {
            return self.copy_file(from, to, made_it);
        }
        std::fs::create_dir(to)?;
        *made_it = true;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            self.copy_tree(&entry.path(), &to.join(entry.file_name()), &mut false)?;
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
            let Some(os_name) = item.file_name() else { continue };
            let name = os_name.to_string_lossy();
            let made = if self.exact.is_some() { target.join(os_name) } else { target.join(crate::free_name(target, &name)) };
            let mut made_it = false;
            let copied = match std::fs::symlink_metadata(&made) {
                // Never written over, and never taken away: it was there before.
                Ok(_) => Err(Halt::Failed(std::io::Error::from(std::io::ErrorKind::AlreadyExists))),
                Err(_) => self.copy_tree(item, &made, &mut made_it),
            };
            if made_it {
                if let Some(list) = &self.exact {
                    list.lock().unwrap_or_else(|e| e.into_inner()).push(made.clone());
                }
            }
            if let Err(halt) = copied {
                if made_it && self.exact.is_none() {
                    remove_unfinished(&made);
                }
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
        // Taken whatever happened: a copy that did not finish lets go of it now.
        let then = self.then.lock().unwrap_or_else(|e| e.into_inner()).take();
        if ended.0 == DONE {
            if let Some(Err(why)) = then.map(|then| then()) {
                ended = (FAILED, why);
            }
        } else {
            drop(then);
        }
        self.update(|v| {
            v.state = ended.0;
            v.error = ended.1;
            v.ended = now();
        });
    }
}

/// One conversion at a time: the box keeps serving while it works.
pub(crate) static CONVERTING: Mutex<()> = Mutex::new(());
/// How often a running conversion looks whether it was asked to stop.
const CONVERT_POLL: std::time::Duration = std::time::Duration::from_millis(250);

/// What a conversion makes: H.264 video at the chosen height (or the video's own), AAC
/// stereo sound, the index at the front so it plays while it streams.
pub fn convert_args(source: &Path, out: &Path, height: Option<u32>) -> Vec<std::ffi::OsString> {
    let mut args: Vec<std::ffi::OsString> = ["-hide_banner", "-nostdin", "-nostats", "-y", "-i"].iter().map(Into::into).collect();
    args.push(source.into());
    for a in ["-map", "0:v:0", "-map", "0:a:0?", "-c:v", "libx264", "-preset", "veryfast", "-crf", "21", "-pix_fmt", "yuv420p", "-threads", "3"] {
        args.push(a.into());
    }
    if let Some(h) = height {
        args.push("-vf".into());
        args.push(format!("scale=-2:'min({h},ih)'").into());
    }
    for a in ["-c:a", "aac", "-b:a", "160k", "-ac", "2", "-movflags", "+faststart", "-progress", "pipe:1", "-f", "mp4"] {
        args.push(a.into());
    }
    args.push(out.into());
    args
}

impl Job {
    fn run_convert(&self, ffmpeg: &Path, source: &Path, out: &Path, height: Option<u32>) {
        let _turn = CONVERTING.lock().unwrap_or_else(|e| e.into_inner());
        if self.stop.load(Ordering::Relaxed) {
            self.update(|v| {
                v.state = STOPPED;
                v.ended = now();
            });
            return;
        }
        let tmp = out.with_extension("converting");
        let mut command = crate::service_paths::command(ffmpeg);
        command.args(convert_args(source, &tmp, height)).stdin(std::process::Stdio::null()).stdout(std::process::Stdio::piped()).stderr(std::process::Stdio::null());
        let ended = match command.spawn() {
            Err(_) => (FAILED, "ffmpeg could not be started".to_string()),
            Ok(mut child) => {
                // ffmpeg says how far it is on its standard output, a line at a time.
                let stdout = child.stdout.take();
                let progress = Arc::new(Mutex::new(0u64));
                let reader = stdout.map(|out| {
                    let progress = progress.clone();
                    std::thread::spawn(move || {
                        use std::io::BufRead;
                        for line in std::io::BufReader::new(out).lines().map_while(Result::ok) {
                            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<u64>().ok()) {
                                if let Ok(mut p) = progress.lock() {
                                    *p = us / 1000;
                                }
                            }
                        }
                    })
                });
                let mut last_progress = std::time::Instant::now();
                let mut prev = (0u64, 0u64);
                let mut stalled = false;
                let status = loop {
                    if self.stop.load(Ordering::Relaxed) {
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    match child.try_wait() {
                        Ok(Some(status)) => break Some(status),
                        Ok(None) => {}
                        Err(_) => break None,
                    }
                    let done = progress.lock().map(|p| *p).unwrap_or(0);
                    let written = std::fs::metadata(&tmp).map(|m| m.len()).unwrap_or(0);
                    if (done, written) != prev {
                        prev = (done, written);
                        last_progress = std::time::Instant::now();
                    } else if last_progress.elapsed() >= CONVERT_STALL {
                        stalled = true;
                        let _ = child.kill();
                        let _ = child.wait();
                        break None;
                    }
                    self.update(|v| v.bytes = done.min(v.bytes_total.max(done)));
                    std::thread::sleep(CONVERT_POLL);
                };
                if let Some(reader) = reader {
                    let _ = reader.join();
                }
                match status {
                    None if stalled => (FAILED, "the conversion stalled and was stopped".to_string()),
                    None => (STOPPED, String::new()),
                    Some(s) if s.success() => {
                        let published = out
                            .parent()
                            .zip(out.file_name().and_then(|n| n.to_str()))
                            .ok_or_else(|| std::io::Error::from(std::io::ErrorKind::InvalidInput))
                            .and_then(|(dir, name)| crate::landing::publish(&tmp, dir, name));
                        match published {
                            Ok(path) => {
                                if let Some(name) = path.file_name().map(|n| n.to_string_lossy().into_owned()) {
                                    self.update(|v| v.to = name);
                                }
                                (DONE, String::new())
                            }
                            Err(e) => (FAILED, format!("the copy could not be saved: {}", plain_reason(&e))),
                        }
                    }
                    Some(_) => (FAILED, "ffmpeg could not convert this file".to_string()),
                }
            }
        };
        if ended.0 != DONE {
            let _ = std::fs::remove_file(&tmp);
        }
        self.update(|v| {
            v.state = ended.0;
            v.error = ended.1.clone();
            if ended.0 == DONE {
                v.bytes = v.bytes_total;
                v.files = 1;
            }
            v.ended = now();
        });
    }
}

fn plain_reason(e: &std::io::Error) -> &'static str {
    match e.kind() {
        std::io::ErrorKind::PermissionDenied | std::io::ErrorKind::ReadOnlyFilesystem => "that folder cannot be written to",
        std::io::ErrorKind::StorageFull | std::io::ErrorKind::QuotaExceeded => "the drive is full",
        std::io::ErrorKind::NotFound => "it is no longer there",
        std::io::ErrorKind::AlreadyExists => "something of that name is there already",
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
    pub fn copy(&self, items: Vec<PathBuf>, target: PathBuf, owner: &str) -> JobView {
        self.copy_between(items, target, owner, None, None)
    }

    /// A copy out of or into an encrypted space: `from_key` opens the items, `to_key` seals
    /// the copies.
    pub fn copy_between(&self, items: Vec<PathBuf>, target: PathBuf, owner: &str, from_key: Option<crate::space::Key>, to_key: Option<crate::space::Key>) -> JobView {
        self.copy_with(items, target, owner, from_key, to_key, None, None)
    }

    /// A copy whose `then` runs once every item is copied; its error fails the job. A
    /// stopped or failed copy never runs it.
    /// Each item keeps its name exactly (one that is taken fails the job), and `made` lists
    /// each item once it is whole.
    pub fn copy_then(&self, items: Vec<PathBuf>, target: PathBuf, owner: &str, made: Made, then: Then) -> JobView {
        self.copy_with(items, target, owner, None, None, Some(then), Some(made))
    }

    /// How many jobs are running, anyone's.
    pub fn running_count(&self) -> usize {
        let list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().filter(|job| job.view.lock().is_ok_and(|v| v.state == RUNNING)).count()
    }

    /// Whether a job is running, anyone's (a copy, a conversion).
    pub fn any_running(&self) -> bool {
        let list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        list.iter().any(|job| job.view.lock().is_ok_and(|v| v.state == RUNNING))
    }

    #[allow(clippy::too_many_arguments)]
    fn copy_with(&self, items: Vec<PathBuf>, target: PathBuf, owner: &str, from_key: Option<crate::space::Key>, to_key: Option<crate::space::Key>, then: Option<Then>, exact: Option<Made>) -> JobView {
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
            replaces: false,
            owner: owner.to_string(),
        };
        let job = Arc::new(Job { view: Mutex::new(view.clone()), stop: AtomicBool::new(false), from_key, to_key, then: Mutex::new(then), exact });
        {
            let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
            prune(&mut list);
            list.push(job.clone());
        }
        std::thread::spawn(move || job.run(&items, &target));
        view
    }

    /// Starts converting `source` into the new file `out` (a name nothing has yet), at
    /// `height` lines or the video's own. Waits its turn behind another conversion.
    pub fn convert(&self, ffmpeg: PathBuf, source: PathBuf, out: PathBuf, height: Option<u32>, duration_ms: u64, owner: &str) -> Result<JobView, &'static str> {
        let view = JobView {
            id: crate::random_hex(8),
            what: "convert",
            name: source.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            to: out.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default(),
            state: RUNNING,
            error: String::new(),
            bytes: 0,
            bytes_total: duration_ms,
            files: 0,
            files_total: 1,
            started: now(),
            ended: 0,
            replaces: false,
            owner: owner.to_string(),
        };
        let job = Arc::new(Job { view: Mutex::new(view.clone()), stop: AtomicBool::new(false), from_key: None, to_key: None, then: Mutex::new(None), exact: None });
        {
            let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
            prune(&mut list);
            let active = list.iter().filter(|j| j.view.lock().is_ok_and(|v| v.what == "convert" && v.state == RUNNING)).count();
            if active >= MAX_CONVERT_QUEUE {
                return Err("too many conversions are already running or queued: wait for one to finish");
            }
            list.push(job.clone());
        }
        std::thread::spawn(move || job.run_convert(&ffmpeg, &source, &out, height));
        Ok(view)
    }

    /// Starts work that does its own steps (convert.rs) and is followed and stopped like any
    /// other job. `total` is what its progress counts up to.
    pub fn run_work(&self, name: String, to: String, total: u64, replaces: bool, owner: &str, work: Work) -> Result<JobView, &'static str> {
        let view = JobView {
            id: crate::random_hex(8),
            what: "convert",
            name,
            to,
            state: RUNNING,
            error: String::new(),
            bytes: 0,
            bytes_total: total,
            files: 0,
            files_total: 1,
            started: now(),
            ended: 0,
            replaces,
            owner: owner.to_string(),
        };
        let job = Arc::new(Job { view: Mutex::new(view.clone()), stop: AtomicBool::new(false), from_key: None, to_key: None, then: Mutex::new(None), exact: None });
        {
            let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
            prune(&mut list);
            let active = list.iter().filter(|j| j.view.lock().is_ok_and(|v| v.what == "convert" && v.state == RUNNING)).count();
            if active >= MAX_CONVERT_QUEUE {
                return Err("too many conversions are already running or queued: wait for one to finish");
            }
            list.push(job.clone());
        }
        std::thread::spawn(move || {
            // Work that panics is work that failed: a job must not run forever.
            let ended = std::panic::catch_unwind(std::panic::AssertUnwindSafe(|| work(&Working(&job)))).unwrap_or_else(|_| Err(Some("the conversion broke off".into())));
            job.update(|v| {
                (v.state, v.error) = match ended {
                    Ok(made) => {
                        v.to = made;
                        v.bytes = v.bytes_total;
                        v.files = 1;
                        (DONE, String::new())
                    }
                    Err(Some(why)) => (FAILED, why),
                    Err(None) => (STOPPED, String::new()),
                };
                v.ended = now();
            });
        });
        Ok(view)
    }

    /// Every job of `owner` that is running or ended a short while ago, the newest first.
    pub fn list(&self, owner: &str) -> Vec<JobView> {
        let mut list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        prune(&mut list);
        list.iter().rev().map(|job| job.view.lock().unwrap_or_else(|e| e.into_inner()).clone()).filter(|v| v.owner == owner).collect()
    }

    /// Asks a running job of `owner` to stop. False when there is no such job.
    pub fn stop(&self, id: &str, owner: &str) -> bool {
        let list = self.list.lock().unwrap_or_else(|e| e.into_inner());
        let Some(job) = list.iter().find(|job| job.view.lock().is_ok_and(|v| v.id == id && v.owner == owner)) else { return false };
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
            let view = jobs.list("owner").into_iter().find(|v| v.id == id).unwrap();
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
        let started = jobs.copy(vec![dir.join("from/album"), dir.join("from/one.txt")], dir.join("to"), "owner");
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
    fn an_exact_copy_keeps_names_refuses_a_taken_one_and_lists_only_what_it_made() {
        let dir = std::env::temp_dir().join(format!("castled-jobs-{}", crate::random_hex(6)));
        std::fs::create_dir_all(dir.join("from/a")).unwrap();
        std::fs::create_dir_all(dir.join("to/b")).unwrap();
        std::fs::write(dir.join("from/a/x.txt"), b"x").unwrap();
        std::fs::create_dir_all(dir.join("from/b")).unwrap();
        std::fs::write(dir.join("to/b/mine.txt"), b"mine").unwrap();
        let jobs = Jobs::default();
        let made: Made = Arc::default();
        let ran = Arc::new(AtomicBool::new(false));
        let flag = ran.clone();
        let started = jobs.copy_then(vec![dir.join("from/a"), dir.join("from/b")], dir.join("to"), "owner", made.clone(), Box::new(move || {
            flag.store(true, Ordering::SeqCst);
            Ok(())
        }));
        let ended = wait_for(&jobs, &started.id);
        assert_eq!(ended.state, FAILED);
        assert!(ended.error.contains("is there already"), "{}", ended.error);
        assert!(!ran.load(Ordering::SeqCst), "a failed copy never runs what comes after");
        assert_eq!(*made.lock().unwrap(), vec![dir.join("to/a")], "only what it made is listed");
        assert_eq!(std::fs::read(dir.join("to/b/mine.txt")).unwrap(), b"mine", "what was there is never taken away");
        assert!(!dir.join("to/b (2)").exists(), "no other name is made");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_copy_that_fails_says_so_and_leaves_nothing_half_made() {
        let dir = std::env::temp_dir().join(format!("castled-jobs-{}", crate::random_hex(6)));
        std::fs::create_dir_all(dir.join("from")).unwrap();
        std::fs::write(dir.join("from/a.txt"), b"a").unwrap();
        let jobs = Jobs::default();
        // The folder to copy into is not there.
        let started = jobs.copy(vec![dir.join("from/a.txt")], dir.join("nowhere"), "owner");
        let ended = wait_for(&jobs, &started.id);
        assert_eq!(ended.state, FAILED);
        assert!(ended.error.starts_with("a.txt could not be copied"), "{}", ended.error);
        assert!(!dir.join("nowhere").exists());
        assert!(!jobs.stop("no-such-job", "owner"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn convert_queue_rejects_excess_pending_jobs() {
        let jobs = Jobs::default();
        let release = Arc::new(AtomicBool::new(false));
        let mut ids = Vec::new();
        for i in 0..MAX_CONVERT_QUEUE {
            let flag = release.clone();
            let view = jobs
                .run_work(
                    format!("clip-{i}.mp4"),
                    format!("clip-{i}.webm"),
                    100,
                    false,
                    "owner",
                    Box::new(move |w| {
                        while !flag.load(Ordering::Relaxed) && !w.stopped() {
                            std::thread::sleep(std::time::Duration::from_millis(10));
                        }
                        Ok(format!("clip-{i}.webm"))
                    }),
                )
                .unwrap();
            ids.push(view.id);
        }
        // The next conversion over the queue bound must be rejected cleanly without spawning.
        let rejected = jobs.run_work("overflow.mp4".into(), "overflow.webm".into(), 100, false, "owner", Box::new(|_| Ok("overflow.webm".into())));
        assert!(rejected.is_err(), "queue over MAX_CONVERT_QUEUE must be rejected");

        // Once one finishes, a new conversion is accepted again.
        release.store(true, Ordering::Relaxed);
        for id in &ids {
            assert_eq!(wait_for(&jobs, id).state, DONE);
        }
        let next = jobs.run_work("after.mp4".into(), "after.webm".into(), 100, false, "owner", Box::new(|_| Ok("after.webm".into()))).unwrap();
        assert_eq!(wait_for(&jobs, &next.id).state, DONE);
    }
}

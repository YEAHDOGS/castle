//! Moving what is on the box's own drives into Lock (lock.rs): a real move, with nothing left
//! behind. An upload from a device only ever makes a copy; this is for what is already here.
//!
//! In two steps, because only the Owner knows the PIN. First the folders are named (`/lock/
//! waiting`), by the Owner or a helper signed in as them, which moves nothing. Then, with Lock
//! open, `/lock/move-in` moves them, file by file, so a stop at any moment leaves every file
//! whole in at least one of the two places:
//!
//! 1. the file is read and its encrypted copy written, synced and named (`Lock::put`);
//! 2. that copy is read back from the drive, opened, and its SHA-256 compared with what was
//!    read in step 1, and the original is checked to be the same size and age still;
//! 3. only then, while nothing in Lock can change and the copy is looked up once more, the
//!    original gets a name that says nothing (its last step with a name of its own); it is then
//!    written over with zeros where it lies, synced and deleted.
//!
//! Folders that end up empty go the same way. Begun again after a stop, what is already in Lock
//! is known by its contents and not put in twice, and an original that step 3 had begun on is
//! finished: it is known by a tag kept in the list, never by what a file merely looks like. What cannot be moved (a link, a file with a second name, one that cannot be read)
//! stays where it was, and the app says which and why.
//!
//! What this cannot promise, honestly: a drive's file system keeps a journal and may have kept
//! older copies of a file that was changed or moved before, and a backup made earlier is still
//! a backup. Castle's own small pictures of the files are removed too (theater.rs), and what
//! Castle does here is not written in its log by name (audit.rs).

use std::sync::atomic::{AtomicBool, Ordering};

use super::*;

const WAITING_FILE: &str = "lock-waiting.json";
const MAX_WAITING_FILE: u64 = 1 << 20;
const MAX_ASKED: usize = 100;
/// What an original is called while it is being wiped.
pub(crate) const GOING: &str = ".castle-gone-";
/// The kernel's records of the move are read a few seconds later (audit.rs): until then the
/// list stays on the disk, so a restart still knows which names are not to be written down.
const KEEP_LIST: Duration = Duration::from_secs(if cfg!(test) { 0 } else { 30 });
/// How many that stayed are named.
const MAX_LEFT: usize = 50;

/// One thing to move in: where it is, and what it is called in Lock (empty: its own name).
pub struct Asked {
    pub from: PathBuf,
    pub to: String,
}

#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Waits {
    from: PathBuf,
    to: String,
    files: u64,
    bytes: u64,
    /// In the names of the originals this move is wiping, so no one else's file is ever taken
    /// for one.
    tag: String,
}

impl Waits {
    fn going(&self) -> String {
        format!("{GOING}{}-", self.tag)
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct WaitingNow {
    pub things: u64,
    pub files: u64,
    pub bytes: u64,
    /// What they will be called in Lock. Only while it is open.
    pub names: Vec<String>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Left {
    pub path: String,
    pub why: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct MovingNow {
    pub running: bool,
    pub files: u64,
    pub files_done: u64,
    pub bytes: u64,
    pub bytes_done: u64,
    /// How many stayed where they were, and (only while Lock is open) the first of them.
    pub left_count: u64,
    pub left: Vec<Left>,
    /// Why it stopped before the end, or empty.
    pub stopped: String,
}

pub(super) struct Mover {
    file: PathBuf,
    list: Mutex<Vec<Waits>>,
    now: Mutex<Option<MovingNow>>,
    running: AtomicBool,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

impl Mover {
    pub(super) fn open(keys: &Path) -> Self {
        let file = keys.join(WAITING_FILE);
        let list: Vec<Waits> = read_whole(&file, MAX_WAITING_FILE).ok().flatten().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        keep_quiet(&list);
        Self { file, list: Mutex::new(list), now: Mutex::default(), running: AtomicBool::new(false) }
    }

    pub(super) fn waiting(&self, open: bool) -> Option<WaitingNow> {
        let list: Vec<Waits> = held(&self.list).iter().filter(|w| w.from.symlink_metadata().is_ok()).cloned().collect();
        (!list.is_empty()).then(|| WaitingNow {
            things: list.len() as u64,
            files: list.iter().map(|w| w.files).sum(),
            bytes: list.iter().map(|w| w.bytes).sum(),
            names: if open { list.into_iter().map(|w| w.to).collect() } else { Vec::new() },
        })
    }

    pub(super) fn moving(&self, open: bool) -> Option<MovingNow> {
        let mut now = held(&self.now).clone()?;
        if !open {
            now.left.clear();
        }
        Some(now)
    }

    fn save(&self) -> Result<()> {
        let list = held(&self.list);
        if list.is_empty() {
            return match std::fs::remove_file(&self.file) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(storage(e)),
                _ => Ok(()),
            };
        }
        write_atomic(&self.file, &serde_json::to_vec(&*list).map_err(|_| LockError::Storage)?)
    }

    fn note(&self, change: impl FnOnce(&mut MovingNow)) {
        if let Some(now) = held(&self.now).as_mut() {
            change(now);
        }
    }
}

/// Castle's log never names these (audit.rs).
fn keep_quiet(list: &[Waits]) {
    crate::audit::keep_quiet(list.iter().map(|w| w.from.clone()));
}

/// Everything under a folder, by where it is in it. Links are not followed.
#[derive(Default)]
struct Tree {
    /// Each before what is in it; the first is the top itself.
    folders: Vec<PathBuf>,
    files: Vec<(PathBuf, u64)>,
    left: Vec<(PathBuf, &'static str)>,
    /// Originals a move that stopped had begun to wipe.
    going: Vec<PathBuf>,
}

impl Tree {
    /// `going`: how the names of this move's own leftovers begin.
    fn of(top: &Path, going: &str) -> Self {
        let mut tree = Self::default();
        let drive = top.symlink_metadata().ok().and_then(|meta| drive_of(&meta));
        tree.walk(top, PathBuf::new(), drive, going);
        tree
    }

    fn walk(&mut self, top: &Path, at: PathBuf, drive: Option<u64>, going: &str) {
        let path = if at.as_os_str().is_empty() { top.to_path_buf() } else { top.join(&at) };
        let Ok(meta) = path.symlink_metadata() else { return self.left.push((at, "it could not be read")) };
        if drive_of(&meta) != drive {
            self.left.push((at, "another drive is mounted there"));
        } else if meta.is_dir() && path.file_name().is_some_and(|name| name.eq_ignore_ascii_case(META_DIR)) {
            self.left.push((at, "it is a private folder of Castle's"));
        } else if meta.is_dir() {
            let Ok(entries) = std::fs::read_dir(&path).and_then(|all| all.collect::<io::Result<Vec<_>>>()) else { return self.left.push((at, "that folder could not be read")) };
            let mut names: Vec<_> = entries.into_iter().map(|e| e.file_name()).collect();
            names.sort();
            self.folders.push(at.clone());
            for name in names {
                self.walk(top, at.join(name), drive, going);
            }
        } else if !meta.is_file() {
            self.left.push((at, "it is a link, not a file"));
        } else if has_second_name(&meta) {
            // Writing over it would take it from the other place as well.
            self.left.push((at, "it has a second name somewhere else on the drive"));
        } else if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(going)) {
            self.going.push(at);
        } else {
            self.files.push((at, meta.len()));
        }
    }
}

fn drive_of(_meta: &std::fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    return Some(std::os::unix::fs::MetadataExt::dev(_meta));
    #[cfg(not(unix))]
    None
}

/// Which file this is and how it was when it was read: any change since shows.
#[derive(Clone, PartialEq)]
pub(super) struct Seen {
    len: u64,
    modified: Option<SystemTime>,
    /// The drive, the file's number on it, and when anything about it last changed.
    unix: Option<(u64, u64, i64, i64)>,
}

impl Seen {
    pub(super) fn of(meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let unix = {
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
        };
        #[cfg(not(unix))]
        let unix = None;
        Self { len: meta.len(), modified: meta.modified().ok(), unix }
    }

    fn modified_ms(&self) -> u64 {
        self.modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
    }
}

fn has_second_name(_meta: &std::fs::Metadata) -> bool {
    #[cfg(unix)]
    return std::os::unix::fs::MetadataExt::nlink(_meta) > 1;
    #[cfg(not(unix))]
    false
}

/// `at` under `to`, as a path in Lock. None for a name that is not text.
fn inside(to: &str, at: &Path) -> Option<String> {
    let mut out = to.to_string();
    for part in at.components() {
        out = join(&out, part.as_os_str().to_str()?);
    }
    Some(out)
}

/// "Pics/a.jpg", then "Pics/a (2).jpg" and on.
fn numbered(path: &str, n: usize) -> String {
    if n < 2 {
        return path.to_string();
    }
    let name = path.rfind('/').map_or(0, |at| at + 1);
    match path.rfind('.').filter(|dot| *dot > name) {
        Some(dot) => format!("{} ({n}){}", &path[..dot], &path[dot..]),
        None => format!("{path} ({n})"),
    }
}

/// The first half of removing an original: a name that says nothing. Only the very file that
/// was read, unchanged; one that may not be written to keeps its name and contents.
pub(super) fn take_name(path: &Path, seen: &Seen, going: &str) -> std::result::Result<(File, PathBuf), Stays> {
    let stuck = |_: io::Error| Stays::Left("a locked copy is in, but the original could not be removed".into());
    let file = patiently(|| std::fs::OpenOptions::new().write(true).open(path)).map_err(stuck)?;
    if Seen::of(&file.metadata().map_err(stuck)?) != *seen {
        return Err(Stays::Left(CHANGED.into()));
    }
    let gone = path.with_file_name(format!("{going}{}", random_hex(8)));
    patiently(|| std::fs::rename(path, &gone)).map_err(stuck)?;
    // Another file put in its place in between: it gets its name back, if that is still free.
    let same = |meta: &std::fs::Metadata| Seen::of(meta).unix.map(|(drive, number, ..)| (drive, number)) == seen.unix.map(|(drive, number, ..)| (drive, number));
    if !gone.symlink_metadata().is_ok_and(|meta| same(&meta) && meta.len() == seen.len) {
        if path.symlink_metadata().is_err() {
            let _ = std::fs::rename(&gone, path);
        }
        return Err(Stays::Left(CHANGED.into()));
    }
    Ok((file, gone))
}

const CHANGED: &str = "it changed while it was being moved";

/// The second half: zeros where it lies, synced, deleted.
fn wipe_out(mut file: File, path: &Path) -> io::Result<()> {
    let zeros = vec![0u8; 1 << 20];
    let mut left = file.metadata()?.len();
    while left > 0 {
        let part = left.min(zeros.len() as u64);
        file.write_all(&zeros[..part as usize])?;
        left -= part;
    }
    file.sync_all()?;
    file.set_len(0)?;
    drop(file);
    patiently(|| std::fs::remove_file(path))
}

/// An empty folder, the same way. One that is not empty stays.
fn remove_folder(path: &Path, going: &str) -> io::Result<()> {
    sync_dir(path)?;
    if std::fs::read_dir(path)?.next().is_some() {
        return Ok(());
    }
    let gone = path.with_file_name(format!("{going}{}", random_hex(8)));
    patiently(|| std::fs::rename(path, &gone))?;
    patiently(|| std::fs::remove_dir(&gone))?;
    path.parent().map_or(Ok(()), sync_dir)
}

/// Whether a folder may be moved in at all.
fn may_go(lock: &Lock, from: &Path) -> Result<()> {
    if !from.is_absolute() || !from.symlink_metadata().is_ok_and(|meta| meta.is_dir()) {
        return Err(LockError::BadInput("one of those is not a folder that is there"));
    }
    if is_lock_path(&from.to_string_lossy()) || lock.dir().is_ok_and(|dir| dir.starts_with(from)) {
        return Err(LockError::BadInput("that is where Locked itself is kept"));
    }
    Ok(())
}

/// Why one file did not go: it stays and the rest go on, or nothing more can be done.
pub(super) enum Stays {
    Left(String),
    End(LockError),
}

impl From<LockError> for Stays {
    fn from(e: LockError) -> Self {
        match e {
            LockError::BadInput(BROKE_OFF) => Self::Left("it could not be read to the end".into()),
            LockError::BadInput(_) | LockError::NotFound | LockError::Exists => Self::Left(e.to_string()),
            _ => Self::End(e),
        }
    }
}

fn unread(_: io::Error) -> Stays {
    Stays::Left("it could not be read".into())
}

impl Lock {
    /// Says what is to be moved in, in place of what was said before; nothing, for none. The
    /// caller has checked that each may go.
    pub(super) fn set_waiting(&self, person_id: &str, session_id: &str, asked: Vec<Asked>) -> Result<()> {
        Self::owner(person_id, session_id)?;
        if self.mover.running.load(Ordering::SeqCst) {
            return Err(LockError::BadInput("files are being moved in now: wait for that to finish"));
        }
        if asked.len() > MAX_ASKED {
            return Err(LockError::BadInput("that is too many at once"));
        }
        let mut list: Vec<Waits> = Vec::new();
        for Asked { from, to } in asked {
            may_go(self, &from)?;
            if list.iter().any(|w| w.from.starts_with(&from) || from.starts_with(&w.from)) {
                return Err(LockError::BadInput("one of those is inside another"));
            }
            let own = from.file_name().and_then(|n| n.to_str()).unwrap_or_default();
            let to = split(if to.is_empty() { own } else { &to })?.join("/");
            if to.is_empty() {
                return Err(LockError::BadInput("that has no name Locked can keep"));
            }
            // Named again, it goes on wiping what it had begun on.
            let tag = held(&self.mover.list).iter().find(|w| w.from == from).map_or_else(|| random_hex(8), |w| w.tag.clone());
            let mut waits = Waits { from, to, files: 0, bytes: 0, tag };
            let files = Tree::of(&waits.from, &waits.going()).files;
            (waits.files, waits.bytes) = (files.len() as u64, files.iter().map(|(_, size)| size).sum());
            list.push(waits);
        }
        keep_quiet(&list);
        *held(&self.mover.list) = list;
        *held(&self.mover.now) = None;
        self.mover.save()
    }

    /// Starts moving what waits. `forget` is told which originals are gone, for what else Castle
    /// kept about them. It goes on until it is done or this session's Lock is shut.
    pub fn move_in(self: &Arc<Self>, person_id: &str, session_id: &str, forget: impl Fn(&[PathBuf]) + Send + 'static) -> Result<()> {
        let pass = self.enter(person_id, session_id)?;
        let list = held(&self.mover.list).clone();
        if list.iter().all(|w| w.from.symlink_metadata().is_err()) {
            return Err(LockError::BadInput("nothing is waiting to be moved in"));
        }
        if self.mover.running.swap(true, Ordering::SeqCst) {
            return Ok(());
        }
        *held(&self.mover.now) = Some(MovingNow { running: true, files: list.iter().map(|w| w.files).sum(), bytes: list.iter().map(|w| w.bytes).sum(), ..MovingNow::default() });
        let lock = self.clone();
        std::thread::spawn(move || {
            /// However it ends, it has ended.
            struct Ends(Arc<Lock>);
            impl Drop for Ends {
                fn drop(&mut self) {
                    self.0.mover.note(|now| now.running = false);
                    self.0.mover.running.store(false, Ordering::SeqCst);
                }
            }
            {
                let ends = Ends(lock.clone());
                if let Err(e) = ends.0.move_all(&pass, &list, &forget) {
                    let why = if e == LockError::Locked { "Locked was shut before everything was in. Nothing is lost: open it and go on.".to_string() } else { e.to_string() };
                    ends.0.mover.note(|now| now.stopped = why);
                }
                held(&ends.0.mover.list).retain(|w| w.from.symlink_metadata().is_ok());
            }
            std::thread::sleep(KEEP_LIST);
            let _ = lock.mover.save();
        });
        Ok(())
    }

    pub(super) fn move_all(&self, pass: &Pass, list: &[Waits], forget: &dyn Fn(&[PathBuf])) -> Result<()> {
        let trees: Vec<Tree> = list.iter().map(|w| if may_go(self, &w.from).is_ok() { Tree::of(&w.from, &w.going()) } else { Tree::default() }).collect();
        let files = trees.iter().flat_map(|t| &t.files);
        let (count, bytes) = (files.clone().count() as u64, files.map(|(_, size)| size).sum());
        self.mover.note(|now| (now.files, now.bytes) = (count, bytes));
        for (waits, tree) in list.iter().zip(trees) {
            let mut gone = Vec::new();
            let moved = self.move_tree(pass, waits, &tree, &mut gone);
            forget(&gone);
            moved?;
        }
        Ok(())
    }

    fn move_tree(&self, pass: &Pass, waits: &Waits, tree: &Tree, gone: &mut Vec<PathBuf>) -> Result<()> {
        let real = |at: &Path| if at.as_os_str().is_empty() { waits.from.clone() } else { waits.from.join(at) };
        let stays = |at: &Path, why: String| {
            let path = inside(&waits.to, at).unwrap_or_else(|| waits.to.clone());
            self.mover.note(|now| {
                now.left_count += 1;
                if now.left.len() < MAX_LEFT {
                    now.left.push(Left { path, why });
                }
            });
        };
        tree.left.iter().for_each(|(at, why)| stays(at, why.to_string()));
        for at in &tree.going {
            let path = real(at);
            let wiped = patiently(|| std::fs::OpenOptions::new().write(true).open(&path)).and_then(|file| wipe_out(file, &path));
            if wiped.is_err() {
                stays(at, "a wiped original could not be deleted".into());
            }
        }
        for at in &tree.folders {
            match inside(&waits.to, at).ok_or(LockError::BadInput("its name is not text")).and_then(|to| self.make_folders(pass, &to)) {
                Ok(()) => {}
                // What is in it says so for itself.
                Err(LockError::BadInput(_) | LockError::Exists) => {}
                Err(e) => return Err(e),
            }
        }
        for (at, size) in &tree.files {
            let moved = match inside(&waits.to, at) {
                Some(to) => self.move_one(pass, &real(at), &to, &waits.going()),
                None => Err(Stays::Left("its name is not text".into())),
            };
            match moved {
                Ok(()) => {
                    gone.push(real(at));
                    self.mover.note(|now| {
                        now.files_done += 1;
                        now.bytes_done += size;
                    });
                }
                Err(Stays::Left(why)) => stays(at, why),
                Err(Stays::End(e)) => return Err(e),
            }
        }
        for at in tree.folders.iter().rev() {
            if remove_folder(&real(at), &waits.going()).is_err() {
                stays(at, "the empty folder could not be removed".into());
            }
        }
        Ok(())
    }

    /// The folder at `path`, and the ones on the way to it, made where they are missing.
    fn make_folders(&self, pass: &Pass, path: &str) -> Result<()> {
        let parts = split(path)?;
        if self.manifest(pass)?.root.folder(&parts).is_some() {
            return Ok(());
        }
        self.edit(pass, |root| {
            let mut at = root;
            for part in &parts {
                if at.files.contains_key(*part) {
                    return Err(LockError::Exists);
                }
                at = at.folders.entry(part.to_string()).or_insert_with(Folder::new);
            }
            Ok(())
        })
    }

    pub(super) fn move_one(&self, pass: &Pass, from: &Path, to: &str, going: &str) -> std::result::Result<(), Stays> {
        // Read through one handle, so what is hashed, copied and checked is one and the same file.
        let mut file = File::open(from).map_err(unread)?;
        let meta = file.metadata().map_err(unread)?;
        let seen = Seen::of(&meta);
        if !meta.is_file() {
            return Err(Stays::Left(CHANGED.into()));
        }
        let mut own_sha: Option<String> = None;
        let mut kept = None;
        for n in 1..1000 {
            let at = numbered(to, n);
            match self.find(pass, &at) {
                Ok(there) => {
                    // In already, from a move that stopped? Then not twice, if it is whole.
                    if there.size == seen.len {
                        if own_sha.is_none() {
                            own_sha = Some(self.sha_of(pass, &mut file)?);
                        }
                        if own_sha.as_ref() == Some(&there.sha256) && self.reads_back(pass, &there.blob_id, there.size, &there.sha256)? {
                            kept = Some((at, there.blob_id));
                            break;
                        }
                    }
                }
                Err(LockError::NotFound) => {
                    let mime = mime_guess::from_path(from).first_or_octet_stream().to_string();
                    file.seek(SeekFrom::Start(0)).map_err(unread)?;
                    let stored = match self.put(pass, &at, &mut file, &mime, seen.modified_ms()) {
                        Ok(stored) => stored,
                        Err(LockError::Exists) => continue, // a folder of that name
                        Err(e) => return Err(e.into()),
                    };
                    if stored.size != seen.len || !self.reads_back(pass, &stored.entry_id, stored.size, &stored.sha256)? {
                        self.take_back(pass, &at, &stored.entry_id);
                        return Err(Stays::Left("its locked copy did not read back the same".into()));
                    }
                    kept = Some((at, stored.entry_id));
                    break;
                }
                Err(e) => return Err(e.into()),
            }
        }
        let Some((at, blob_id)) = kept else { return Err(Stays::Left("too many files have that name".into())) };
        let taken = {
            // Nothing in Lock changes while this is held, so nobody deletes the copy in between.
            let _reading = self.tree.read().unwrap_or_else(|broken| broken.into_inner());
            let (parents, name) = split_last(&at)?;
            let manifest = self.load(&self.with_master(pass, manifest_key)?)?;
            let named = manifest.root.folder(&parents).and_then(|f| f.files.get(name)).is_some_and(|e| e.blob_id == blob_id && e.size == seen.len);
            let there = std::fs::metadata(self.blob(&blob_id)?).is_ok_and(|meta| Some(meta.len()) == sealed_len(seen.len));
            if !named || !there {
                return Err(Stays::Left("its locked copy was moved or deleted meanwhile".into()));
            }
            take_name(from, &seen, going)
        };
        // When it was refused the copy stays: it is whole, and the Owner's to delete.
        let (old, gone) = taken?;
        drop(file);
        wipe_out(old, &gone).map_err(|_| Stays::Left("a locked copy is in, but the original could not be wiped".into()))
    }

    /// Takes out what this move itself put in and cannot vouch for: that very copy, and
    /// nothing else that may be at its path by now.
    fn take_back(&self, pass: &Pass, at: &str, blob_id: &str) {
        let out = split_last(at).and_then(|(parents, name)| {
            self.edit(pass, |root| {
                let folder = root.folder_mut(&parents).ok_or(LockError::NotFound)?;
                if folder.files.get(name).is_none_or(|e| e.blob_id != blob_id) {
                    return Err(LockError::NotFound);
                }
                folder.files.remove(name);
                Ok(())
            })
        });
        if out.is_ok()
            && let Ok(blob) = self.blob(blob_id)
        {
            let _ = std::fs::remove_file(blob);
        }
    }

    fn sha_of(&self, pass: &Pass, file: &mut File) -> std::result::Result<String, Stays> {
        file.seek(SeekFrom::Start(0)).map_err(unread)?;
        let mut hasher = Sha256::new();
        let mut buf = Plain(vec![0u8; CHUNK]);
        loop {
            self.still_open(pass)?;
            match file.read(&mut buf.0).map_err(unread)? {
                0 => return Ok(to_hex(&hasher.finalize())),
                n => hasher.update(&buf.0[..n]),
            }
        }
    }

    /// Whether the encrypted copy on the drive opens whole, with the contents that went in.
    fn reads_back(&self, pass: &Pass, blob_id: &str, size: u64, sha256: &str) -> Result<bool> {
        let mut hasher = Sha256::new();
        match self.read_blob(pass, blob_id, size, 0, size, &mut |part| {
            hasher.update(part);
            Ok(())
        }) {
            Ok(()) => Ok(to_hex(&hasher.finalize()) == sha256),
            Err(LockError::Damaged(_)) => Ok(false),
            Err(e) => Err(e),
        }
    }
}

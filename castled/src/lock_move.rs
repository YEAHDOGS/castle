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

const SEALED_WAITING_FILE: &str = "lock-waiting.cstl";
/// Legacy plaintext queue file, migrated to `SEALED_WAITING_FILE` and deleted once Lock opens.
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
    legacy_file: PathBuf,
    list: Mutex<Vec<Waits>>,
    loaded: AtomicBool,
    now: Mutex<Option<MovingNow>>,
    running: AtomicBool,
}

fn held<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(|broken| broken.into_inner())
}

fn seal_waiting(list: &[Waits], key: &ZeroizingKey) -> Result<Vec<u8>> {
    let mut plain = Plain(vec![0u8; 8]);
    serde_json::to_writer(&mut plain.0, list).map_err(|_| LockError::Storage)?;
    let json = (plain.0.len() - 8) as u64;
    plain.0[..8].copy_from_slice(&json.to_le_bytes());
    let padded = plain.0.len().next_multiple_of(PAD);
    if padded > MAX_WAITING_FILE as usize {
        return Err(LockError::BadInput("too much is waiting to be moved in"));
    }
    plain.0.resize(padded, 0);
    seal(key, WAITING, &plain.0)
}

fn open_waiting(sealed: &[u8], key: &ZeroizingKey) -> Option<Vec<Waits>> {
    let plain = open(key, WAITING, sealed)?;
    let (len, rest) = plain.0.split_first_chunk::<8>()?;
    let json = usize::try_from(u64::from_le_bytes(*len)).ok().and_then(|len| rest.get(..len))?;
    serde_json::from_slice(json).ok()
}

fn remove_if_present(path: &Path) -> Result<()> {
    match std::fs::remove_file(path) {
        Err(e) if e.kind() != io::ErrorKind::NotFound => Err(storage(e)),
        _ => Ok(()),
    }
}

impl Mover {
    pub(super) fn open(keys: &Path) -> Self {
        let file = keys.join(SEALED_WAITING_FILE);
        let legacy_file = keys.join(WAITING_FILE);
        // Sealed queue stays opaque on disk until Lock is unlocked with the master key.
        if file.symlink_metadata().is_ok() {
            return Self { file, legacy_file, list: Mutex::default(), loaded: AtomicBool::new(false), now: Mutex::default(), running: AtomicBool::new(false) };
        }
        let list: Vec<Waits> = read_whole(&legacy_file, MAX_WAITING_FILE).ok().flatten().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        keep_quiet(&list);
        Self { file, legacy_file, list: Mutex::new(list), loaded: AtomicBool::new(true), now: Mutex::default(), running: AtomicBool::new(false) }
    }

    /// Decrypts the sealed queue on first unlock, and migrates/removes any legacy plaintext queue.
    pub(super) fn ensure_loaded(&self, key: &ZeroizingKey) -> Result<()> {
        if !self.loaded.load(Ordering::SeqCst) {
            let mut list = held(&self.list);
            if !self.loaded.load(Ordering::SeqCst) {
                let max = MAX_WAITING_FILE + (NONCE + TAG) as u64;
                if let Some(raw) = read_whole(&self.file, max)? {
                    if let Some(items) = open_waiting(&raw, key) {
                        keep_quiet(&items);
                        *list = items;
                    }
                }
                self.loaded.store(true, Ordering::SeqCst);
            }
            drop(list);
            let _ = remove_if_present(&self.legacy_file);
            return Ok(());
        }
        if self.legacy_file.symlink_metadata().is_ok() {
            self.save(key)?;
        }
        Ok(())
    }

    pub(super) fn waiting(&self, open: bool) -> Option<WaitingNow> {
        if !open {
            return None;
        }
        let list: Vec<Waits> = held(&self.list).iter().filter(|w| w.from.symlink_metadata().is_ok()).cloned().collect();
        (!list.is_empty()).then(|| WaitingNow {
            things: list.len() as u64,
            files: list.iter().map(|w| w.files).sum(),
            bytes: list.iter().map(|w| w.bytes).sum(),
            names: list.into_iter().map(|w| w.to).collect(),
        })
    }

    pub(super) fn moving(&self, open: bool) -> Option<MovingNow> {
        if !open {
            return None;
        }
        held(&self.now).clone()
    }

    fn save(&self, key: &ZeroizingKey) -> Result<()> {
        let list = held(&self.list);
        if list.is_empty() {
            remove_if_present(&self.file)?;
            remove_if_present(&self.legacy_file)?;
            return Ok(());
        }
        write_atomic(&self.file, &seal_waiting(&list, key)?)?;
        let _ = remove_if_present(&self.legacy_file);
        Ok(())
    }

    fn note(&self, change: impl FnOnce(&mut MovingNow)) {
        if let Some(now) = held(&self.now).as_mut() {
            change(now);
        }
    }

    #[cfg(test)]
    pub(super) fn tag_of(&self, from: &Path) -> Option<String> {
        held(&self.list).iter().find(|w| w.from == from).map(|w| w.tag.clone())
    }

    #[cfg(test)]
    pub(super) fn is_running(&self) -> bool {
        self.running.load(Ordering::SeqCst)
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
        if crate::storage_link(&meta) {
            self.left.push((at, "it is a link, not a file"));
        } else if drive_of(&meta) != drive {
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
        } else if path.file_name().is_some_and(|name| name.to_string_lossy().starts_with(going)) {
            self.going.push(at);
        } else {
            match link_count_at(&path, &meta) {
                None => self.left.push((at, "its identity could not be checked")),
                Some(n) if n > 1 => {
                    // Writing over it would take it from the other place as well.
                    self.left.push((at, "it has a second name somewhere else on the drive"));
                }
                Some(_) => self.files.push((at, meta.len())),
            }
        }
    }
}

#[cfg(windows)]
mod win_file {
    use std::fs::File;
    use std::os::windows::io::AsRawHandle;

    #[repr(C)]
    struct FileTime {
        low: u32,
        high: u32,
    }

    #[repr(C)]
    struct ByHandleFileInformation {
        file_attributes: u32,
        creation_time: FileTime,
        last_access_time: FileTime,
        last_write_time: FileTime,
        volume_serial_number: u32,
        file_size_high: u32,
        file_size_low: u32,
        number_of_links: u32,
        file_index_high: u32,
        file_index_low: u32,
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetFileInformationByHandle(h_file: *mut std::ffi::c_void, lp_file_information: *mut ByHandleFileInformation) -> i32;
    }

    #[derive(Clone, Copy, Debug, PartialEq, Eq)]
    pub(super) struct WinId {
        pub volume_serial: u32,
        pub file_index_high: u32,
        pub file_index_low: u32,
    }

    #[derive(Clone, Copy, Debug)]
    pub(super) struct WinInfo {
        pub id: WinId,
        pub links: u32,
    }

    pub(super) fn info(file: &File) -> Option<WinInfo> {
        let mut out = std::mem::MaybeUninit::<ByHandleFileInformation>::zeroed();
        let ok = unsafe { GetFileInformationByHandle(file.as_raw_handle(), out.as_mut_ptr()) };
        if ok == 0 {
            return None;
        }
        let info = unsafe { out.assume_init() };
        Some(WinInfo {
            id: WinId { volume_serial: info.volume_serial_number, file_index_high: info.file_index_high, file_index_low: info.file_index_low },
            links: info.number_of_links,
        })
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
    #[cfg(unix)]
    unix: Option<(u64, u64, i64, i64)>,
    #[cfg(windows)]
    win: Option<win_file::WinId>,
}

impl Seen {
    pub(super) fn of_file(file: &File, meta: &std::fs::Metadata) -> Self {
        #[cfg(unix)]
        let unix = {
            let _ = file;
            use std::os::unix::fs::MetadataExt;
            Some((meta.dev(), meta.ino(), meta.ctime(), meta.ctime_nsec()))
        };
        #[cfg(windows)]
        let win = win_file::info(file).map(|i| i.id);
        Self {
            len: meta.len(),
            modified: meta.modified().ok(),
            #[cfg(unix)]
            unix,
            #[cfg(windows)]
            win,
        }
    }

    #[cfg(test)]
    pub(super) fn of_path(path: &Path) -> io::Result<Self> {
        let file = File::open(path)?;
        let meta = file.metadata()?;
        Ok(Self::of_file(&file, &meta))
    }

    fn has_identity(&self) -> bool {
        #[cfg(unix)]
        return self.unix.is_some();
        #[cfg(windows)]
        return self.win.is_some();
        #[cfg(not(any(unix, windows)))]
        return false;
    }

    fn same_identity(&self, other: &Self) -> bool {
        #[cfg(unix)]
        return match (self.unix, other.unix) {
            (Some((d1, i1, ..)), Some((d2, i2, ..))) => (d1, i1) == (d2, i2),
            _ => false,
        };
        #[cfg(windows)]
        return match (self.win, other.win) {
            (Some(a), Some(b)) => a == b,
            _ => false,
        };
        #[cfg(not(any(unix, windows)))]
        {
            let _ = other;
            false
        }
    }

    fn modified_ms(&self) -> u64 {
        self.modified.and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
    }
}

fn link_count_of(file: &File, meta: &std::fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        let _ = file;
        Some(std::os::unix::fs::MetadataExt::nlink(meta))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        win_file::info(file).map(|i| u64::from(i.links))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (file, meta);
        None
    }
}

fn link_count_at(path: &Path, meta: &std::fs::Metadata) -> Option<u64> {
    #[cfg(unix)]
    {
        let _ = path;
        Some(std::os::unix::fs::MetadataExt::nlink(meta))
    }
    #[cfg(windows)]
    {
        let _ = meta;
        let file = patiently(|| File::open(path)).ok()?;
        win_file::info(&file).map(|i| u64::from(i.links))
    }
    #[cfg(not(any(unix, windows)))]
    {
        let _ = (path, meta);
        None
    }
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
/// was read, unchanged, with a single link and verified identity; one that may not be written to
/// keeps its name and contents.
pub(super) fn take_name(path: &Path, seen: &Seen, going: &str) -> std::result::Result<(File, PathBuf), Stays> {
    if !seen.has_identity() {
        return Err(Stays::Left("its identity could not be checked".into()));
    }
    let stuck = |_: io::Error| Stays::Left("a locked copy is in, but the original could not be removed".into());
    if !path.symlink_metadata().is_ok_and(|meta| !crate::storage_link(&meta) && meta.is_file()) {
        return Err(Stays::Left(CHANGED.into()));
    }
    let file = patiently(|| std::fs::OpenOptions::new().write(true).open(path)).map_err(stuck)?;
    let meta = file.metadata().map_err(stuck)?;
    match link_count_of(&file, &meta) {
        None => return Err(Stays::Left("its identity could not be checked".into())),
        Some(n) if n > 1 => return Err(Stays::Left("it has a second name somewhere else on the drive".into())),
        Some(_) => {}
    }
    if Seen::of_file(&file, &meta) != *seen {
        return Err(Stays::Left(CHANGED.into()));
    }
    let gone = path.with_file_name(format!("{going}{}", random_hex(8)));
    patiently(|| std::fs::rename(path, &gone)).map_err(stuck)?;
    // Another file put in its place in between: it gets its name back, if that is still free.
    let verified = gone.symlink_metadata().ok().filter(|meta| !crate::storage_link(meta) && meta.is_file() && meta.len() == seen.len).is_some_and(|meta| {
        #[cfg(unix)]
        {
            let after = Seen::of_file(&file, &meta);
            let _ = &after;
            use std::os::unix::fs::MetadataExt;
            let same_id = match seen.unix {
                Some((d, i, ..)) => (meta.dev(), meta.ino()) == (d, i),
                None => false,
            };
            same_id && meta.nlink() == 1
        }
        #[cfg(windows)]
        {
            let _ = meta;
            patiently(|| File::open(&gone)).ok().and_then(|f| {
                let fmeta = f.metadata().ok()?;
                let after = Seen::of_file(&f, &fmeta);
                let links = link_count_of(&f, &fmeta)?;
                Some(seen.same_identity(&after) && fmeta.len() == seen.len && links == 1)
            }).unwrap_or(false)
        }
        #[cfg(not(any(unix, windows)))]
        {
            let _ = meta;
            false
        }
    });
    if !verified {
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
    /// caller has checked that each may go. Requires Lock to be open so the queue is sealed.
    pub(super) fn set_waiting(&self, person_id: &str, session_id: &str, asked: Vec<Asked>) -> Result<()> {
        let pass = self.enter(person_id, session_id)?;
        let key = self.with_master(&pass, waiting_key)?;
        self.mover.ensure_loaded(&key)?;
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
        self.mover.save(&key)
    }

    /// Starts moving what waits. `forget` is told which originals are gone, for what else Castle
    /// kept about them. It goes on until it is done or this session's Lock is shut.
    pub fn move_in(self: &Arc<Self>, person_id: &str, session_id: &str, forget: impl Fn(&[PathBuf]) + Send + 'static) -> Result<()> {
        let pass = self.enter(person_id, session_id)?;
        let save_key = self.with_master(&pass, waiting_key)?;
        self.mover.ensure_loaded(&save_key)?;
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
            let _ = lock.mover.save(&save_key);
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
        if !from.symlink_metadata().is_ok_and(|meta| !crate::storage_link(&meta) && meta.is_file()) {
            return Err(Stays::Left(CHANGED.into()));
        }
        // Read through one handle, so what is hashed, copied and checked is one and the same file.
        let mut file = File::open(from).map_err(unread)?;
        let meta = file.metadata().map_err(unread)?;
        if !meta.is_file() {
            return Err(Stays::Left(CHANGED.into()));
        }
        match link_count_of(&file, &meta) {
            None => return Err(Stays::Left("its identity could not be checked".into())),
            Some(n) if n > 1 => return Err(Stays::Left("it has a second name somewhere else on the drive".into())),
            Some(_) => {}
        }
        let seen = Seen::of_file(&file, &meta);
        if !seen.has_identity() {
            return Err(Stays::Left("its identity could not be checked".into()));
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
                    let mime = crate::mime_of(from);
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

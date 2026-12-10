//! The storage root: where everyone's files really live, apart from the vault.
//!
//! ```text
//! <root>/                          any folder the Owner picks (Settings > Storage), e.g. a
//!                                  folder on a big NTFS drive
//!   user/<name>/                   one per person, theirs alone: Documents Music Videos
//!                                  Pictures Games Projects Downloads Backups
//!   shared/                        the castle's shared folder: the same eight
//!   .castle-trash/<key>/<name>     what was deleted from here, kept on the same drive so a
//!                                  delete is a rename (hidden: no listing shows a dot name)
//! ```
//!
//! **Ids.** Storage names files by vault ids ("Shared/a.jpg"). An id whose first part is
//! `user` or `shared` is resolved against the storage root; every other id against the
//! vault, as before. So stars, trash records, grants and search keep working with one kind
//! of id, and the vault's own folders (`People/<id>`, each person's encrypted Private space)
//! stay where they are.
//!
//! **What stays in the vault.** Castle's private state (`<vault>/.castle`: the token, sessions,
//! people, grants, stars, trash records, logs, ...) never moves: it needs a real Unix
//! filesystem (the token is mode 0600), and the storage root may be on one that keeps no
//! per-file permissions. This file is kept there too (`storage.json`): the root, each
//! person's folder by their id (a rename never moves or loses a folder), and the old roots a
//! move left behind.
//!
//! **No root set.** Everything is as it was: files live in the vault, `People/`, `Shared/`
//! and `Spaces/` at its top.
//!
//! **Privacy.** `user/<name>` opens for that person alone, an admin included, Master or not,
//! as `People/<id>` does; `shared/` opens for everyone signed in, narrowed by grants as
//! `Shared/` is. The daemon decides that on every call (main.rs `rules_open`, grants.rs).

use std::collections::BTreeMap;
use std::io::{self, Read};
use std::path::{Path, PathBuf};
use std::sync::{
    Mutex, RwLock,
    atomic::{AtomicBool, Ordering},
};

use serde::{Deserialize, Serialize};

/// Each person's folder: `user/<name>`.
pub const USER_DIR: &str = "user";
/// The castle's shared folder.
pub const SHARED_DIR: &str = "shared";
/// The folders every person has, and the shared folder has, in the order they are shown.
pub const FOLDERS: [&str; 8] = ["Documents", "Music", "Videos", "Pictures", "Games", "Projects", "Downloads", "Backups"];
/// The folder that grows into the Backups section later (devices, phones, old backups).
pub const BACKUPS: &str = "Backups";
pub const DOWNLOADS: &str = "Downloads";
/// What was deleted from the storage root, on its own drive.
pub const TRASH_DIR: &str = ".castle-trash";
/// Kept in the vault's `.castle`.
pub const STATE_FILE: &str = "storage.json";
/// The storage root for a first start, before one is kept (or `--files`).
pub const ENV: &str = "CASTLE_FILES_DIR";
/// Where drives are mounted on a Linux box: a root under one of these must be on a mounted
/// drive, never on the empty folder a drive is mounted on.
const DRIVE_HOMES: [&str; 4] = ["/srv/castle/drives", "/mnt", "/media", "/run/media"];

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
struct Kept {
    #[serde(default)]
    root: Option<PathBuf>,
    /// Person id -> their folder's name under `user/`.
    #[serde(default)]
    folders: BTreeMap<String, String>,
    /// Roots a move copied from: kept until the Owner removes them.
    #[serde(default)]
    old: Vec<PathBuf>,
    /// Person id -> the folders of the eight they hid from My Drive's top. Each stays on the
    /// disk, as it is: hiding is only what the top shows.
    #[serde(default, skip_serializing_if = "BTreeMap::is_empty")]
    hidden: BTreeMap<String, Vec<String>>,
    /// Where a move is copying to, until it switches or is called off. Everyone's folders in
    /// it stay closed to This computer meanwhile; one left by a stop mid-move (power, a crash)
    /// is kept as an old copy at the next start.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    moving_to: Option<PathBuf>,
}

/// The storage root and each person's folder in it.
pub struct Files {
    file: PathBuf,
    kept: RwLock<Kept>,
    /// A move is running: a second one waits until it ends.
    moving: Mutex<bool>,
    /// The root is there to be used. False while its drive is not mounted (found at start):
    /// nothing is made there, and nothing under it is served, until it is back.
    ready: AtomicBool,
}

impl Files {
    /// What is kept in `file`; `first` (from `--files` or CASTLE_FILES_DIR) is the root only
    /// while none is kept, and is kept once the box has made its folders (`ensure_all`).
    pub fn open(file: PathBuf, first: Option<PathBuf>) -> Self {
        let mut kept: Kept = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        if kept.root.is_none() {
            kept.root = first.filter(|p| p.is_absolute());
        }
        // A move was stopped before it switched: its partial copy is an old copy now (closed
        // in this run even when that cannot be saved).
        let left = kept.moving_to.clone();
        let files = Self { file, kept: RwLock::new(kept), moving: Mutex::new(false), ready: AtomicBool::new(true) };
        if let Some(left) = left {
            let there = std::fs::symlink_metadata(&left).is_ok().then_some(left);
            if let Err(why) = files.end_target(there.clone()) {
                eprintln!("[castled] storage: {why}");
                let mut kept = files.write();
                kept.moving_to = None;
                if let Some(there) = there.filter(|t| !kept.old.contains(t)) {
                    kept.old.push(there);
                }
            }
        }
        files
    }

    fn read(&self) -> std::sync::RwLockReadGuard<'_, Kept> {
        self.kept.read().unwrap_or_else(|e| e.into_inner())
    }

    fn write(&self) -> std::sync::RwLockWriteGuard<'_, Kept> {
        self.kept.write().unwrap_or_else(|e| e.into_inner())
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(kept).map_err(|_| "the storage setting could not be saved".to_string())?;
        if crate::write_if_changed(&self.file, &raw) { Ok(()) } else { Err("the storage setting could not be saved".into()) }
    }

    /// The storage root, when one is set.
    pub fn root(&self) -> Option<PathBuf> {
        self.read().root.clone()
    }

    /// The name of `person`'s folder under `user/`, once they have one.
    pub fn folder_of(&self, person: &str) -> Option<String> {
        self.read().folders.get(person).cloned()
    }

    /// Roots a move left behind.
    pub fn old(&self) -> Vec<PathBuf> {
        self.read().old.clone()
    }

    /// Every copy of everyone's folders that is not the root: the old ones, and where a move
    /// is copying to. Closed like the root's own (host.rs, pins).
    pub fn closed_copies(&self) -> Vec<PathBuf> {
        let kept = self.read();
        kept.old.iter().cloned().chain(kept.moving_to.clone()).collect()
    }

    /// Notes where a move copies to, before it copies anything.
    pub fn set_target(&self, to: &Path) -> Result<(), String> {
        let mut kept = self.write();
        let mut next = kept.clone();
        next.moving_to = Some(to.to_path_buf());
        self.save(&next)?;
        *kept = next;
        Ok(())
    }

    /// A move that did not switch is over. `keep`: its target still holds some of what was
    /// copied, so it is listed as an old copy (closed, and deleted forever only).
    pub fn end_target(&self, keep: Option<PathBuf>) -> Result<(), String> {
        let mut kept = self.write();
        let mut next = kept.clone();
        next.moving_to = None;
        if let Some(keep) = keep.filter(|k| next.root.as_ref() != Some(k) && !next.old.contains(k)) {
            next.old.push(keep);
        }
        if next == *kept {
            return Ok(());
        }
        self.save(&next)?;
        *kept = next;
        Ok(())
    }

    /// Gives `person` a folder name, once: their Castle name lowercased and made safe for any
    /// filesystem, and never one another person has (or had: a removed person's folder is not
    /// handed to a newcomer of the same name).
    pub fn assign(&self, person: &str, name: &str) -> Result<String, String> {
        if let Some(folder) = self.folder_of(person) {
            return Ok(folder);
        }
        let mut kept = self.write();
        if let Some(folder) = kept.folders.get(person) {
            return Ok(folder.clone());
        }
        let base = [folder_name(name), folder_name(person)].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| "person".into());
        let taken = |n: &str| kept.folders.values().any(|f| f.eq_ignore_ascii_case(n));
        let folder = if taken(&base) { (2..).map(|n| format!("{base}-{n}")).find(|n| !taken(n)).expect("a free name exists") } else { base };
        let mut next = kept.clone();
        next.folders.insert(person.to_string(), folder.clone());
        self.save(&next)?;
        *kept = next;
        Ok(folder)
    }

    /// `person`'s folder with its eight folders made, when a root is set. Answers its name.
    pub fn ensure_person(&self, person: &str, name: &str) -> Result<Option<String>, String> {
        let Some(root) = self.root() else { return Ok(None) };
        self.refuse_unready()?;
        let folder = self.assign(person, name)?;
        make_person(&root, &folder)?;
        Ok(Some(folder))
    }

    /// The whole layout under the root: `shared/` and every person's folder, made where
    /// missing. Keeps the root (a first start's `--files` is kept from now on).
    pub fn ensure_all(&self, people: &[(String, String)]) -> Result<(), String> {
        let Some(root) = self.root() else { return Ok(()) };
        self.refuse_unready()?;
        make_shared(&root)?;
        for (id, name) in people {
            let folder = self.assign(id, name)?;
            make_person(&root, &folder)?;
        }
        let kept = self.read().clone();
        self.save(&kept)
    }

    /// Makes `root` the storage root. `old`, the root before it (after a move), is kept in
    /// the list of old copies.
    pub fn set_root(&self, root: PathBuf, old: Option<PathBuf>) -> Result<(), String> {
        // Saved first: what is in use is never a root the vault does not keep.
        let mut kept = self.write();
        let mut next = kept.clone();
        next.root = Some(root.clone());
        next.moving_to = None;
        next.old.retain(|p| *p != root);
        if let Some(old) = old.filter(|o| *o != root) {
            if !next.old.contains(&old) {
                next.old.push(old);
            }
        }
        self.save(&next)?;
        *kept = next;
        self.set_ready(true);
        Ok(())
    }

    /// Sets no root at all (a first root whose layout could not be made is not kept).
    pub fn clear_root(&self) -> Result<(), String> {
        let mut kept = self.write();
        let mut next = kept.clone();
        next.root = None;
        self.save(&next)?;
        *kept = next;
        Ok(())
    }

    /// Whether the root is there to be used (see `ready`).
    pub fn is_ready(&self) -> bool {
        self.ready.load(Ordering::SeqCst)
    }

    pub fn set_ready(&self, ready: bool) {
        self.ready.store(ready, Ordering::SeqCst);
    }

    fn refuse_unready(&self) -> Result<(), String> {
        if self.is_ready() { Ok(()) } else { Err("the storage root's drive is not there now: nothing is made on it until it is back".into()) }
    }

    /// Forgets an old copy (the Owner removed it, or keeps it as their own).
    pub fn forget_old(&self, path: &Path) -> Result<bool, String> {
        let mut kept = self.write();
        let mut next = kept.clone();
        next.old.retain(|p| p != path);
        let gone = next.old.len() != kept.old.len();
        if gone {
            self.save(&next)?;
            *kept = next;
        }
        Ok(gone)
    }

    /// The folders of the eight `person` hid from My Drive's top, in the usual order.
    pub fn hidden_of(&self, person: &str) -> Vec<&'static str> {
        let kept = self.read();
        let hid = kept.hidden.get(person);
        FOLDERS.into_iter().filter(|f| hid.is_some_and(|h| h.iter().any(|n| n == f))).collect()
    }

    /// Which of the eight folders `person` sees at My Drive's top.
    pub fn visible_folders(&self, person: &str) -> Vec<&'static str> {
        let hidden = self.hidden_of(person);
        FOLDERS.into_iter().filter(|f| !hidden.contains(f)).collect()
    }

    /// Hides one of the eight from `person`'s My Drive top, or shows it again. Nothing on the
    /// disk changes. Answers what is hidden now.
    pub fn set_hidden(&self, person: &str, name: &str, hide: bool) -> Result<Vec<&'static str>, String> {
        let Some(folder) = FOLDERS.into_iter().find(|f| *f == name) else { return Err("that is not one of the folders My Drive keeps".into()) };
        {
            let mut kept = self.write();
            let mut next = kept.clone();
            let list = next.hidden.entry(person.to_string()).or_default();
            list.retain(|n| n != folder);
            if hide {
                list.push(folder.to_string());
            }
            if list.is_empty() {
                next.hidden.remove(person);
            }
            self.save(&next)?;
            *kept = next;
        }
        Ok(self.hidden_of(person))
    }

    /// Marks a move as running; false when one already is.
    pub fn begin_move(&self) -> bool {
        let mut moving = self.moving.lock().unwrap_or_else(|e| e.into_inner());
        !std::mem::replace(&mut *moving, true)
    }

    pub fn end_move(&self) {
        *self.moving.lock().unwrap_or_else(|e| e.into_inner()) = false;
    }

    pub fn is_moving(&self) -> bool {
        *self.moving.lock().unwrap_or_else(|e| e.into_inner())
    }
}

/// "Sam", "Ana María", "CON" -> "sam", "ana-maria", "con-1": a person's folder name. Empty
/// when nothing usable is left.
pub fn folder_name(name: &str) -> String {
    let slug = crate::people::slug(name);
    if slug.is_empty() || crate::valid_name(&slug) {
        slug
    } else {
        // A name Windows keeps for itself (con, nul, com1, ...).
        format!("{slug}-1")
    }
}


/// Whether `id` is the top of the storage root's tree or one of the folders Castle keeps
/// there (`user`, `user/<name>`, `user/<name>/Documents`, `shared`, `shared/Music`): they
/// stay where they are and are never deleted.
pub fn is_kept_folder(id: &str) -> bool {
    let parts: Vec<&str> = id.split('/').collect();
    match parts.as_slice() {
        [USER_DIR] | [USER_DIR, _] | [SHARED_DIR] => true,
        [USER_DIR, _, name] | [SHARED_DIR, name] => FOLDERS.contains(name),
        _ => false,
    }
}

/// Whether nothing new may be made directly in `id`: the top of My Drive, `user/` and a
/// person's own folder (only the eight are shown there).
pub fn is_closed_parent(id: &str) -> bool {
    let parts: Vec<&str> = id.split('/').collect();
    matches!(parts.as_slice(), [""] | [USER_DIR] | [USER_DIR, _])
}

fn make_dir(path: &Path) -> Result<(), String> {
    std::fs::create_dir_all(path).map_err(|e| format!("{} could not be made: {e}", path.display()))
}

/// `shared/` and its eight folders.
pub fn make_shared(root: &Path) -> Result<(), String> {
    for name in FOLDERS {
        make_dir(&root.join(SHARED_DIR).join(name))?;
    }
    Ok(())
}

/// `user/<folder>/` and its eight folders.
pub fn make_person(root: &Path, folder: &str) -> Result<(), String> {
    if !crate::valid_name(folder) {
        return Err("that is not a folder name".into());
    }
    for name in FOLDERS {
        make_dir(&root.join(USER_DIR).join(folder).join(name))?;
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Moving between drives
// ---------------------------------------------------------------------------------------

/// Moves `from` to `to` (which must not be there yet). A rename when both are on one drive;
/// across drives (the vault and the storage root), a copy that keeps dates, then the
/// original is removed only once the whole copy is made.
pub fn move_path(from: &Path, to: &Path) -> io::Result<()> {
    move_path_with(from, to, |a, b| std::fs::rename(a, b))
}

/// `move_path`, with the rename given (a test makes it fail as a move across drives does).
pub fn move_path_with(from: &Path, to: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>) -> io::Result<()> {
    if std::fs::symlink_metadata(to).is_ok() {
        return Err(io::Error::new(io::ErrorKind::AlreadyExists, "that name is already taken"));
    }
    match rename(from, to) {
        Ok(()) => Ok(()),
        Err(e) if crate::is_other_drive(&e) => {
            // A copy leaves links out: what holds one is not moved, or the link would be lost.
            if contents(from)?.links > 0 {
                return Err(io::Error::other("it holds links, which cannot be carried to another drive"));
            }
            let copied = copy_tree(from, to).and_then(|()| same_tree(from, to));
            if let Err(e) = copied {
                let _ = remove_any(to);
                return Err(e);
            }
            remove_any(from)
        }
        Err(e) => Err(e),
    }
}

/// Fails unless `to` holds every folder and file `from` does and nothing else, each file
/// with the same bytes: a copy is read back before its original goes.
fn same_tree(from: &Path, to: &Path) -> io::Result<()> {
    let (a, b) = (std::fs::symlink_metadata(from)?, std::fs::symlink_metadata(to)?);
    let same = if a.is_dir() { b.is_dir() && first_difference(from, to)?.is_none() } else { b.is_file() && same_bytes(from, to)? };
    if same { Ok(()) } else { Err(io::Error::other("the copy did not read back the same, so the original was kept")) }
}

/// Fills `buf` from `file` as far as the file goes. Answers how much it read.
fn read_full(file: &mut std::fs::File, buf: &mut [u8]) -> io::Result<usize> {
    let mut got = 0;
    while got < buf.len() {
        match file.read(&mut buf[got..])? {
            0 => break,
            n => got += n,
        }
    }
    Ok(got)
}

/// Whether two files hold the same bytes, read side by side.
pub fn same_bytes(a: &Path, b: &Path) -> io::Result<bool> {
    let (mut x, mut y) = (std::fs::File::open(a)?, std::fs::File::open(b)?);
    if x.metadata()?.len() != y.metadata()?.len() {
        return Ok(false);
    }
    let (mut p, mut q) = (vec![0u8; 1 << 20], vec![0u8; 1 << 20]);
    loop {
        let (n, m) = (read_full(&mut x, &mut p)?, read_full(&mut y, &mut q)?);
        if n != m || p[..n] != q[..m] {
            return Ok(false);
        }
        if n == 0 {
            return Ok(true);
        }
    }
}

/// The first thing that is not the same under the folders `from` and `to`, by its path inside
/// them: a folder or file one has and the other has not, or a file whose bytes differ. None
/// when all of it is the same. Links are left out on both sides, as a copy leaves them.
pub fn first_difference(from: &Path, to: &Path) -> io::Result<Option<String>> {
    let (a, b) = (inventory(from)?, inventory(to)?);
    if let Some(path) = a.keys().chain(b.keys()).find(|k| a.get(*k) != b.get(*k)) {
        return Ok(Some(path.clone()));
    }
    for (path, size) in &a {
        if size.is_some() && !same_bytes(&from.join(path), &to.join(path))? {
            return Ok(Some(path.clone()));
        }
    }
    Ok(None)
}

/// Holds the vault for one Castle at a time: the daemon for as long as it runs, the one-time
/// migration while it moves things (each would write the stars back over the other's).
/// None when another holds it. Let go when the file is dropped (or the process ends).
pub fn vault_lock(vault: &Path) -> io::Result<Option<std::fs::File>> {
    let file = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(vault.join(crate::META_DIR).join("daemon.lock"))?;
    match file.try_lock() {
        Ok(()) => Ok(Some(file)),
        Err(std::fs::TryLockError::WouldBlock) => Ok(None),
        Err(std::fs::TryLockError::Error(e)) => Err(e),
    }
}

/// What is under a path: files, the bytes in them, and links (never followed).
#[derive(Debug, Default, Clone, Copy, PartialEq)]
pub struct Contents {
    pub files: u64,
    pub bytes: u64,
    pub links: u64,
}

/// Counts what is under `path`. Anything that cannot be read is an error, never taken for
/// empty.
pub fn contents(path: &Path) -> io::Result<Contents> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        return Ok(Contents { links: 1, ..Contents::default() });
    }
    if !meta.is_dir() {
        return Ok(Contents { files: 1, bytes: meta.len(), links: 0 });
    }
    let mut sum = Contents::default();
    for entry in std::fs::read_dir(path)? {
        let c = contents(&entry?.path())?;
        sum.files += c.files;
        sum.bytes += c.bytes;
        sum.links += c.links;
    }
    Ok(sum)
}

/// Whether nothing under `path` holds data: no file with a byte in it and no link, and all
/// of it could be read.
pub fn is_empty_tree(path: &Path) -> bool {
    contents(path).is_ok_and(|c| c.bytes == 0 && c.links == 0)
}

/// Removes `path` only when nothing in it holds data (`is_empty_tree`): its empty files and
/// folders, from the bottom up, each folder only once it is empty. Anything that held data
/// by then makes it stop with an error, having removed nothing that held any.
pub fn remove_if_empty(path: &Path) -> io::Result<()> {
    if !is_empty_tree(path) {
        return Err(io::Error::other("it is not empty, so it was kept"));
    }
    fn down(path: &Path) -> io::Result<()> {
        let meta = std::fs::symlink_metadata(path)?;
        if meta.file_type().is_symlink() {
            return Err(io::Error::other("it holds a link, so it was kept"));
        }
        if meta.is_dir() {
            for entry in std::fs::read_dir(path)? {
                down(&entry?.path())?;
            }
            // Fails, rather than removing anything, if something was put in it meanwhile.
            return std::fs::remove_dir(path);
        }
        if meta.len() > 0 {
            return Err(io::Error::other("something was written in it meanwhile, so it was kept"));
        }
        std::fs::remove_file(path)
    }
    down(path)
}

/// The id of `path` under `base` (the vault, or the storage root): its parts joined by `/`.
pub fn id_in(base: &Path, path: &Path) -> Option<String> {
    let rel = path.strip_prefix(base).ok()?;
    let parts: Vec<String> = rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// Copies a file or a folder and everything in it. Links are not followed and not copied.
pub fn copy_tree(from: &Path, to: &Path) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if meta.file_type().is_symlink() {
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    let mut source = std::fs::File::open(from)?;
    let mut made = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    io::copy(&mut source, &mut made)?;
    made.sync_all()?;
    if let Ok(modified) = meta.modified() {
        let _ = made.set_modified(modified);
    }
    Ok(())
}

/// Removes a file or a whole folder.
pub fn remove_any(path: &Path) -> io::Result<()> {
    match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() => std::fs::remove_dir_all(path),
        Ok(_) => std::fs::remove_file(path),
        Err(e) if e.kind() == io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(e),
    }
}

/// Every file and folder under `dir`, by its path inside it, with a file's size (a folder's
/// is None). Links are left out, as a copy leaves them. What a move compares to say the copy
/// is complete.
pub fn inventory(dir: &Path) -> io::Result<BTreeMap<String, Option<u64>>> {
    fn walk(base: &Path, dir: &Path, out: &mut BTreeMap<String, Option<u64>>) -> io::Result<()> {
        for entry in std::fs::read_dir(dir)? {
            let entry = entry?;
            let meta = std::fs::symlink_metadata(entry.path())?;
            if meta.file_type().is_symlink() {
                continue;
            }
            let rel = entry.path().strip_prefix(base).map(|r| r.to_string_lossy().replace('\\', "/")).unwrap_or_default();
            if meta.is_dir() {
                out.insert(rel, None);
                walk(base, &entry.path(), out)?;
            } else {
                out.insert(rel, Some(meta.len()));
            }
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(dir, dir, &mut out)?;
    Ok(out)
}

/// The first thing in `dir` that is not Castle's own layout (`user`, `shared`, the trash) or
/// a hidden name, by its name: a folder that holds other things is not made a root. None for
/// an empty folder, or one not there yet.
pub fn stranger_in(dir: &Path) -> Option<String> {
    let list = match std::fs::read_dir(dir) {
        Ok(list) => list,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return None,
        // A folder that cannot be read is never taken for an empty one.
        Err(_) => return Some("things that could not be read".into()),
    };
    let mut names: Vec<String> = list.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names.into_iter().find(|n| !n.starts_with('.') && n != USER_DIR && n != SHARED_DIR)
}

// ---------------------------------------------------------------------------------------
// Choosing a root
// ---------------------------------------------------------------------------------------

/// Whether `path` may become the storage root: an absolute folder (or a new one in a folder
/// that is there), outside the vault and its `.castle`, not holding the vault, open by its
/// folder type, and on a drive that is mounted. Answers the path to use.
pub fn check_root(path: &Path, vault: &Path, rules: &crate::rules::Rules) -> Result<PathBuf, String> {
    let mounts = if cfg!(target_os = "linux") { std::fs::read_to_string("/proc/self/mountinfo").ok() } else { None };
    check_root_with(path, vault, rules, mounts.as_deref())
}

/// `check_root` with the mount table given (`/proc/self/mountinfo`'s text; None where there
/// is none to read).
pub fn check_root_with(path: &Path, vault: &Path, rules: &crate::rules::Rules, mounts: Option<&str>) -> Result<PathBuf, String> {
    if !path.is_absolute() {
        return Err("give the folder's whole path".into());
    }
    let canon = |p: &Path| crate::plain_path(&p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
    let real = match std::fs::symlink_metadata(path) {
        Ok(meta) if meta.is_dir() || path.is_dir() => canon(path),
        Ok(_) => return Err("that is a file, not a folder".into()),
        Err(_) => {
            let (Some(parent), Some(name)) = (path.parent(), path.file_name()) else { return Err("that folder is not there".into()) };
            if !parent.is_dir() {
                return Err("that folder is not there, and neither is the folder it would be made in".into());
            }
            canon(parent).join(name)
        }
    };
    let vault = canon(vault);
    if crate::drives::is_within(&real, &vault.join(crate::META_DIR)) {
        return Err("that is inside Castle's own folder (.castle), which keeps the box's private state".into());
    }
    if crate::drives::is_within(&real, &vault) {
        return Err("the storage root goes outside the vault: the vault keeps Castle's own state and each person's Private space".into());
    }
    if crate::drives::is_within(&vault, &real) {
        return Err("that folder holds the vault: pick one beside it".into());
    }
    match rules.kind_of(&real) {
        crate::rules::Kind::Open => {}
        crate::rules::Kind::Sealed => return Err("that folder is sealed: type the storage root as open first".into()),
        crate::rules::Kind::System => return Err("that is a system folder: pick a folder that is not one".into()),
        crate::rules::Kind::Add => return Err("that folder is add only: type the storage root as open first".into()),
    }
    if let Some(table) = mounts {
        if let Some(why) = unmounted(&real, table) {
            return Err(why);
        }
    }
    Ok(real)
}

/// Why `path` is on a drive that is not mounted, when it is under a folder drives are
/// mounted in (/srv/castle/drives, /mnt, /media) and no mount there holds it: the files would
/// go onto the system disk, into the folder the drive should cover.
pub fn unmounted(path: &Path, mountinfo: &str) -> Option<String> {
    let points: Vec<PathBuf> = mountinfo.lines().filter_map(|line| line.split(' ').nth(4)).map(|p| PathBuf::from(unescape(p))).collect();
    for home in DRIVE_HOMES {
        let home = Path::new(home);
        if !crate::drives::is_within(path, home) || path == home {
            continue;
        }
        let covered = points.iter().any(|m| m != home && crate::drives::is_within(m, home) && crate::drives::is_within(path, m));
        if !covered {
            return Some(format!("{} is not on a mounted drive: plug the drive in (or mount it) first", path.display()));
        }
    }
    None
}

/// `/proc/self/mountinfo` writes a space as `\040`, a tab as `\011`, a backslash as `\134`.
fn unescape(field: &str) -> String {
    let bytes = field.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'\\' && i + 3 < bytes.len() && bytes[i + 1..i + 4].iter().all(|b| (b'0'..=b'7').contains(b)) {
            let code = (bytes[i + 1] - b'0') * 64 + (bytes[i + 2] - b'0') * 8 + (bytes[i + 3] - b'0');
            out.push(code);
            i += 4;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8_lossy(&out).into_owned()
}

// ---------------------------------------------------------------------------------------
// The one-time move of the old vault's files (castled storage migrate-old)
// ---------------------------------------------------------------------------------------

/// What `migrate-old` does with one item of the old vault.
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Nothing in it holds data (no file with a byte in it, no link): removed, and only
    /// while that is still so (`remove_if_empty`).
    Remove(PathBuf),
    /// Has data: moved (across drives a copy, read back, then the original goes).
    Move { from: PathBuf, to: PathBuf, files: u64, bytes: u64 },
    /// A folder whose items were moved into `into` one by one: removed once nothing with
    /// data is left in it; a star on it follows it to `into`.
    Tidy { from: PathBuf, into: PathBuf },
    /// Left where it is, and why.
    Keep(PathBuf, String),
}

/// Where the old vault's things go: the vault, the storage root, the Owner's folder name
/// under `user/`, the dated folder for what has no place of its own, and the box's folder
/// types (a folder with a type of its own, or holding one, stays where it is).
pub struct Migration<'a> {
    pub vault: &'a Path,
    pub root: &'a Path,
    pub owner: &'a str,
    pub dated: &'a str,
    pub rules: &'a crate::rules::Rules,
}

impl Migration<'_> {
    fn owner_home(&self) -> PathBuf {
        self.root.join(USER_DIR).join(self.owner)
    }

    /// Where what has no place of its own goes: a dated folder in the Owner's Documents (the
    /// top of their folder shows only the eight).
    fn dated_dir(&self) -> PathBuf {
        self.owner_home().join("Documents").join(self.dated)
    }

    /// One item: kept when its type, links or encrypted files hold it, removed when nothing
    /// in it holds data, otherwise moved to `to`.
    fn one(&self, from: PathBuf, to: PathBuf, steps: &mut Vec<Step>) {
        if self.rules.may_change(&from).is_err() {
            steps.push(Step::Keep(from, "its folder type keeps it where it is".into()));
            return;
        }
        let found = match contents(&from) {
            Ok(found) => found,
            Err(e) => {
                steps.push(Step::Keep(from, format!("it could not be read all through ({e}), so it is not touched")));
                return;
            }
        };
        if found.links > 0 {
            steps.push(Step::Keep(from, "it holds links, which a move to another drive cannot carry".into()));
        } else if found.bytes > 0 && self.rules.may_add(nearest_there(&to)).is_err() {
            steps.push(Step::Keep(from, format!("the folder type of {} takes nothing new", nearest_there(&to).display())));
        } else if found.bytes == 0 {
            steps.push(Step::Remove(from));
        } else if holds_sealed(&from) {
            steps.push(Step::Keep(from, "it holds encrypted files, which only open where they are".into()));
        } else {
            steps.push(Step::Move { from, to, files: found.files, bytes: found.bytes });
        }
    }

    /// The folder `from` into the folder `into`: where `into` is there, item by item (a
    /// folder there already is merged the same way, a file whose name is taken gets a free
    /// name), and then `from` is tidied away; otherwise the whole folder at once.
    fn merge(&self, from: PathBuf, into: PathBuf, steps: &mut Vec<Step>) {
        match std::fs::symlink_metadata(&into) {
            Err(_) => return self.one(from, into, steps),
            Ok(meta) if !meta.is_dir() => {
                let free = free_name(into.parent().unwrap_or(self.root), &name_text(&into));
                return self.one(from, into.with_file_name(free), steps);
            }
            Ok(_) => {}
        }
        if self.rules.may_change(&from).is_err() {
            steps.push(Step::Keep(from, "its folder type keeps it where it is".into()));
            return;
        }
        let mut items: Vec<_> = match std::fs::read_dir(&from) {
            Ok(list) => list.flatten().collect(),
            Err(e) => {
                steps.push(Step::Keep(from, format!("it could not be read ({e}), so it is not touched")));
                return;
            }
        };
        items.sort_by_key(|e| e.file_name());
        for item in items {
            let name = item.file_name().to_string_lossy().into_owned();
            let target = into.join(&name);
            let both_folders = item.file_type().is_ok_and(|t| t.is_dir()) && target.is_dir() && !target.is_symlink();
            if both_folders {
                self.merge(item.path(), target, steps);
            } else if std::fs::symlink_metadata(&target).is_ok() {
                self.one(item.path(), into.join(free_name(&into, &name)), steps);
            } else {
                self.one(item.path(), target, steps);
            }
        }
        steps.push(Step::Tidy { from, into });
    }

    /// The plan for the old vault's top. Hidden names (`.castle` above all) are never looked
    /// at. `People/`: everyone's Private space stays in the vault, untouched. `Shared/`: into
    /// the storage root's `shared/`, so what was everyone's stays everyone's (folder grants
    /// on it were renamed to `shared/` already, grants.rs `moved_to_shared`). `Spaces/`:
    /// stays in the vault, where its members alone open it (moved under someone's folder,
    /// it would open to them instead). A folder named like one
    /// of the eight (`Backups`) goes into the Owner's own of that name; anything else
    /// (a notes file, `Converted`) into the dated folder. Whatever holds no data is removed.
    pub fn plan(&self) -> Vec<Step> {
        let mut steps = Vec::new();
        let mut entries: Vec<_> = std::fs::read_dir(self.vault).into_iter().flatten().flatten().collect();
        entries.sort_by_key(|e| e.file_name());
        for entry in entries {
            let name = entry.file_name().to_string_lossy().into_owned();
            let path = entry.path();
            if name.starts_with('.') || name == "lost+found" {
                continue;
            }
            if entry.file_type().is_ok_and(|t| t.is_symlink()) {
                steps.push(Step::Keep(path, "a link: left as it is".into()));
                continue;
            }
            let is_dir = path.is_dir();
            if name == crate::PEOPLE_DIR && is_dir {
                steps.push(Step::Keep(path, "everyone's Private space stays in the vault".into()));
            } else if name == crate::SHARED_DIR && is_dir {
                self.merge(path, self.root.join(SHARED_DIR), &mut steps);
            } else if name == crate::SPACES_DIR && is_dir {
                steps.push(Step::Keep(path, "a shared space stays with its members, in the vault".into()));
            } else if let Some(folder) = FOLDERS.iter().find(|f| f.eq_ignore_ascii_case(&name)).filter(|_| is_dir) {
                self.merge(path, self.owner_home().join(folder), &mut steps);
            } else {
                self.one(path, self.dated_dir().join(&name), &mut steps);
            }
        }
        steps
    }
}

/// The folder `path` would be made in: its nearest folder that is there (a folder type is
/// set on a folder that is there, and holds for what is made inside it).
fn nearest_there(path: &Path) -> &Path {
    let mut at = path.parent().unwrap_or(path);
    while !at.is_dir() {
        match at.parent() {
            Some(up) => at = up,
            None => break,
        }
    }
    at
}

fn name_text(path: &Path) -> String {
    path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
}

/// `name`, or "name (2).ext" and so on: one not taken in `dir`.
fn free_name(dir: &Path, name: &str) -> String {
    if std::fs::symlink_metadata(dir.join(name)).is_err() {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..).map(|n| format!("{stem} ({n}){ext}")).find(|c| std::fs::symlink_metadata(dir.join(c)).is_err()).expect("a free name exists")
}

/// Whether a file under `path` is one a Private space encrypted (space.rs).
fn holds_sealed(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return false };
    if meta.file_type().is_symlink() {
        return false;
    }
    if meta.is_dir() {
        std::fs::read_dir(path).into_iter().flatten().flatten().any(|e| holds_sealed(&e.path()))
    } else {
        crate::space::is_sealed_file(path)
    }
}

fn plain_size(bytes: u64) -> String {
    const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
    let mut size = bytes as f64;
    let mut unit = 0;
    while size >= 1024.0 && unit + 1 < UNITS.len() {
        size /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} B") } else { format!("{size:.1} {}", UNITS[unit]) }
}

/// One line of the plan, as the dry run prints it.
pub fn describe(step: &Step) -> String {
    match step {
        Step::Remove(p) => format!("remove  {}  (nothing in it holds data)", p.display()),
        Step::Move { from, to, files, bytes } => format!("move    {}  ->  {}  ({files} files, {})", from.display(), to.display(), plain_size(*bytes)),
        Step::Tidy { from, .. } => format!("remove  {}  (once what is in it has moved, if nothing with data is left)", from.display()),
        Step::Keep(p, why) => format!("keep    {}  ({why})", p.display()),
    }
}

/// Carries out the plan, every step tried in order, and carries everyone's stars along
/// (stars.rs): a moved item's to its new id under the storage root, a removed one's away;
/// the same for stars on its place on the computer (This computer, BIGSHIP). Answers each
/// step's outcome.
pub fn apply(m: &Migration, steps: &[Step], stars: &crate::stars::Stars) -> Vec<Result<(), String>> {
    use crate::stars::Place;
    let carry = |from: &Path, to: Option<&Path>| -> Result<(), String> {
        let why = |e: io::Error| format!("done, but its stars could not be carried: {e}");
        if let Some(old) = id_in(m.vault, from) {
            stars.moved(Place::Vault, &old, to.and_then(|to| id_in(m.root, to)).as_deref()).map_err(why)?;
        }
        stars.moved(Place::Host, &crate::host::text_of(from), to.map(crate::host::text_of).as_deref()).map_err(why)
    };
    let mut out = Vec::new();
    for step in steps {
        let done = match step {
            Step::Remove(p) => remove_if_empty(p).map_err(|e| e.to_string()).and_then(|()| carry(p, None)),
            Step::Move { from, to, .. } => to
                .parent()
                .map_or(Ok(()), std::fs::create_dir_all)
                .and_then(|()| move_path(from, to))
                .map_err(|e| e.to_string())
                .and_then(|()| carry(from, Some(to))),
            // Everything in it has moved or was empty (each carried its own stars): one left on
            // the folder itself follows it.
            Step::Tidy { from, into } if from.exists() => remove_if_empty(from).map_err(|e| format!("{e}: what could not be moved is still in it")).and_then(|()| carry(from, Some(into))),
            Step::Tidy { .. } | Step::Keep(..) => Ok(()),
        };
        out.push(done);
    }
    out
}

/// What `migrate-old` is given: the vault, the box's folder types, and whether the daemon
/// answers on its address now (it keeps the stars in memory and would write them back over
/// the carried ones, so nothing is moved while it runs).
pub struct MigrateRun<'a> {
    pub vault: &'a Path,
    pub rules: &'a crate::rules::Rules,
    pub running: bool,
}

/// `castled storage migrate-old [--data VAULT] [--files ROOT] [--apply]`: the plan, printed;
/// carried out only with `--apply`. Answers the exit code.
pub fn run_migrate(run: MigrateRun, args: impl Iterator<Item = String>) -> i32 {
    let vault = run.vault;
    let mut apply_it = false;
    let mut files_flag: Option<PathBuf> = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--apply" => apply_it = true,
            "--files" => files_flag = args.next().map(PathBuf::from),
            // The daemon's own, read by `config` before this.
            "--data" | "--bind" | "--folder-types" => {
                args.next();
            }
            _ => {
                eprintln!("usage: castled storage migrate-old [--data VAULT] [--files ROOT] [--apply]");
                return 2;
            }
        }
    }
    let meta = vault.join(crate::META_DIR);
    if !meta.is_dir() {
        eprintln!("castled storage migrate-old: {} is not a Castle vault (no .castle in it)", vault.display());
        return 1;
    }
    let first = files_flag.or_else(|| std::env::var(ENV).ok().filter(|v| !v.is_empty()).map(PathBuf::from));
    let files = Files::open(meta.join(STATE_FILE), first);
    let Some(root) = files.root() else {
        eprintln!("castled storage migrate-old: no storage root is set (Settings > Storage, or --files)");
        return 1;
    };
    let root = crate::plain_path(&root.canonicalize().unwrap_or(root));
    if crate::drives::is_within(&root, vault) || crate::drives::is_within(vault, &root) {
        eprintln!("castled storage migrate-old: the storage root and the vault must not be inside each other");
        return 1;
    }
    if !root.is_dir() {
        eprintln!("castled storage migrate-old: the storage root {} is not there (is its drive mounted?)", root.display());
        return 1;
    }
    // The same checks as choosing it in Settings: above all, on a drive that is mounted, or the
    // files would go onto the system disk under the folder the drive covers.
    if let Err(why) = check_root(&root, vault, run.rules) {
        eprintln!("castled storage migrate-old: the storage root {}: {why}", root.display());
        return 1;
    }
    // Held to the end: a daemon started meanwhile finds the vault taken and does not start.
    let lock = match vault_lock(vault) {
        Ok(lock) => lock,
        Err(e) => {
            eprintln!("castled storage migrate-old: the vault's lock could not be taken: {e}");
            return 1;
        }
    };
    let running = run.running || lock.is_none();
    if apply_it && running {
        eprintln!("castled storage migrate-old: castled is running. Stop it first (it would write its stars back over the moved ones), then run this again.");
        return 1;
    }
    let book = crate::people::People::open(meta.join("people.json"));
    let owner_id = crate::people::OWNER;
    let owner_name = book.get(owner_id).map(|p| p.name).unwrap_or_else(|| owner_id.into());
    let owner = if apply_it {
        // The layout is made first, so what goes into the eight folders merges into them.
        let people: Vec<(String, String)> = book.list().into_iter().map(|p| (p.id, p.name)).collect();
        if let Err(e) = files.ensure_all(&people).and_then(|()| files.ensure_person(owner_id, &owner_name)) {
            eprintln!("castled storage migrate-old: {e}");
            return 1;
        }
        files.folder_of(owner_id)
    } else {
        // A dry run keeps nothing: the folder the Owner has, or would be given.
        Some(files.folder_of(owner_id).unwrap_or_else(|| [folder_name(&owner_name), folder_name(owner_id)].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| "person".into())))
    };
    let Some(owner) = owner else {
        eprintln!("castled storage migrate-old: the Owner has no folder under the storage root");
        return 1;
    };
    let dated = format!("Old vault {}", chrono::Local::now().format("%Y-%m-%d"));
    let m = Migration { vault, root: &root, owner: &owner, dated: &dated, rules: run.rules };
    let steps = m.plan();
    println!("{} the old vault at {} into the storage root at {}:", if apply_it { "Moving" } else { "Dry run: what would move from" }, vault.display(), root.display());
    for step in &steps {
        println!("  {}", describe(step));
    }
    if steps.is_empty() {
        println!("  nothing to do");
    }
    if !apply_it {
        if running {
            println!("castled is running: stop it before running this again with --apply.");
        }
        println!("Nothing was changed. Run again with --apply to do it.");
        return 0;
    }
    // Read as the daemon reads them (an old box's single list becomes the Owner's).
    let old_host: std::collections::BTreeSet<String> = std::fs::read(meta.join("host-stars.json")).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
    let stars = crate::stars::Stars::open(meta.join("stars.json"), old_host, owner_id);
    let outcomes = apply(&m, &steps, &stars);
    drop(lock);
    let mut failed = 0;
    for (step, outcome) in steps.iter().zip(&outcomes) {
        if let Err(why) = outcome {
            failed += 1;
            eprintln!("  not done: {}: {why}", describe(step));
        }
    }
    if failed == 0 {
        println!("Done.");
        0
    } else {
        eprintln!("{failed} steps were not done; nothing with data was removed. Run it again once the cause is fixed.");
        1
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(tag: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-storage-{tag}-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().unwrap()
    }

    #[test]
    fn folder_names_are_lowercase_safe_and_kept_by_id() {
        assert_eq!(folder_name("Sam"), "sam");
        assert_eq!(folder_name("Ana María"), "ana-maria");
        assert_eq!(folder_name("CON"), "con-1");
        assert_eq!(folder_name("../.."), "");
        let dir = scratch("names");
        let files = Files::open(dir.join(STATE_FILE), Some(dir.join("root")));
        assert_eq!(files.assign("sam", "Sam").unwrap(), "sam");
        // Another person whose name makes the same folder gets one of their own.
        assert_eq!(files.assign("sam2", "SAM").unwrap(), "sam-2");
        // A rename keeps the folder: it is kept by the person's id.
        assert_eq!(files.assign("sam", "Samantha").unwrap(), "sam");
        let again = Files::open(dir.join(STATE_FILE), None);
        assert_eq!(again.folder_of("sam").as_deref(), Some("sam"));
        assert_eq!(again.folder_of("sam2").as_deref(), Some("sam-2"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_eight_folders_are_made_for_a_new_person_and_in_shared() {
        let dir = scratch("layout");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let files = Files::open(dir.join(STATE_FILE), Some(root.clone()));
        files.ensure_all(&[("owner".into(), "Owner".into())]).unwrap();
        assert_eq!(files.ensure_person("alex", "Alex").unwrap().as_deref(), Some("alex"));
        for name in FOLDERS {
            assert!(root.join("shared").join(name).is_dir(), "shared/{name}");
            assert!(root.join("user/owner").join(name).is_dir(), "user/owner/{name}");
            assert!(root.join("user/alex").join(name).is_dir(), "user/alex/{name}");
        }
        // The first start's root is kept from now on.
        assert_eq!(Files::open(dir.join(STATE_FILE), None).root(), Some(root));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_person_hides_folders_they_do_not_use_and_nothing_on_the_disk_changes() {
        let dir = scratch("hidden");
        let root = dir.join("root");
        let files = Files::open(dir.join(STATE_FILE), Some(root.clone()));
        files.ensure_all(&[("sam".into(), "Sam".into()), ("alex".into(), "Alex".into())]).unwrap();
        assert_eq!(files.set_hidden("sam", "Games", true).unwrap(), ["Games"]);
        assert_eq!(files.set_hidden("sam", "Projects", true).unwrap(), ["Games", "Projects"]);
        assert!(files.set_hidden("sam", "Shared", true).is_err() && files.set_hidden("sam", "games", true).is_err());
        assert_eq!(files.visible_folders("sam"), ["Documents", "Music", "Videos", "Pictures", "Downloads", "Backups"]);
        assert_eq!(files.visible_folders("alex").len(), 8, "each person's own");
        assert!(root.join("user/sam/Games").is_dir(), "a hidden folder stays on the disk");
        let again = Files::open(dir.join(STATE_FILE), None);
        assert_eq!(again.hidden_of("sam"), ["Games", "Projects"]);
        assert_eq!(again.set_hidden("sam", "Games", false).unwrap(), ["Projects"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_root_set_means_nothing_is_made() {
        let dir = scratch("none");
        let files = Files::open(dir.join(STATE_FILE), None);
        assert_eq!(files.root(), None);
        assert_eq!(files.ensure_person("sam", "Sam").unwrap(), None);
        files.ensure_all(&[("sam".into(), "Sam".into())]).unwrap();
        assert!(!dir.join("user").exists() && !dir.join("shared").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn kept_folders_stay_and_closed_parents_take_nothing_new() {
        for id in ["user", "user/sam", "user/sam/Documents", "user/sam/Backups", "shared", "shared/Music"] {
            assert!(is_kept_folder(id), "{id}");
        }
        for id in ["user/sam/Documents/a.txt", "user/sam/Other", "shared/Trip", "Shared", "People/sam"] {
            assert!(!is_kept_folder(id), "{id}");
        }
        assert!(is_closed_parent("") && is_closed_parent("user") && is_closed_parent("user/sam"));
        assert!(!is_closed_parent("user/sam/Documents") && !is_closed_parent("shared"));
    }

    #[test]
    fn a_move_across_drives_copies_then_removes() {
        let dir = scratch("exdev");
        let from = dir.join("from");
        std::fs::create_dir_all(from.join("deep/er")).unwrap();
        std::fs::write(from.join("deep/er/a.txt"), b"hello").unwrap();
        std::fs::write(from.join("b.bin"), vec![7u8; 70_000]).unwrap();
        let other_drive = |_: &Path, _: &Path| -> io::Result<()> { Err(io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 })) };
        move_path_with(&from, &dir.join("to"), other_drive).unwrap();
        assert!(!from.exists(), "the original goes once the copy is made");
        assert_eq!(std::fs::read(dir.join("to/deep/er/a.txt")).unwrap(), b"hello");
        assert_eq!(std::fs::read(dir.join("to/b.bin")).unwrap().len(), 70_000);
        // A file, the same way; and a name that is taken is never written over.
        std::fs::write(dir.join("c.txt"), b"c").unwrap();
        move_path_with(&dir.join("c.txt"), &dir.join("to/c.txt"), other_drive).unwrap();
        assert_eq!(std::fs::read(dir.join("to/c.txt")).unwrap(), b"c");
        std::fs::write(dir.join("d.txt"), b"d").unwrap();
        assert!(move_path_with(&dir.join("d.txt"), &dir.join("to/c.txt"), other_drive).is_err());
        assert_eq!(std::fs::read(dir.join("to/c.txt")).unwrap(), b"c");
        // Any other failure is not taken for a move across drives: nothing is copied.
        let denied = |_: &Path, _: &Path| -> io::Result<()> { Err(io::Error::from(io::ErrorKind::PermissionDenied)) };
        assert!(move_path_with(&dir.join("d.txt"), &dir.join("e.txt"), denied).is_err());
        assert!(dir.join("d.txt").exists() && !dir.join("e.txt").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_root_is_refused_inside_the_vault_holding_it_sealed_or_unmounted() {
        let dir = scratch("check");
        let vault = dir.join("vault");
        std::fs::create_dir_all(vault.join(crate::META_DIR)).unwrap();
        let rules = crate::rules::Rules::open(None, &vault);
        assert!(check_root_with(Path::new("relative/files"), &vault, &rules, None).is_err());
        let castle = check_root_with(&vault.join(".castle/files"), &vault, &rules, None).unwrap_err();
        assert!(castle.contains(".castle"), "{castle}");
        assert!(check_root_with(&vault.join("Files"), &vault, &rules, None).is_err());
        assert!(check_root_with(&dir, &vault, &rules, None).is_err(), "it would hold the vault");
        assert!(check_root_with(&dir.join("nowhere/deeper"), &vault, &rules, None).is_err());
        std::fs::write(dir.join("a-file"), b"x").unwrap();
        assert!(check_root_with(&dir.join("a-file"), &vault, &rules, None).is_err());
        assert_eq!(check_root_with(&dir.join("files"), &vault, &rules, None).unwrap(), crate::plain_path(&dir).join("files"));
        // A sealed folder, by the box's folder types.
        let types = dir.join("folders.json");
        std::fs::write(&types, serde_json::json!({ "default": "open", "folders": [{ "path": crate::plain_path(&dir).join("locked"), "type": "sealed" }] }).to_string()).unwrap();
        std::fs::create_dir_all(dir.join("locked")).unwrap();
        let typed = crate::rules::Rules::open(Some(types), &vault);
        assert!(check_root_with(&dir.join("locked/files"), &vault, &typed, None).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_root_on_a_drive_that_is_not_mounted_is_refused() {
        let table = "22 1 8:1 / / rw,relatime - ext4 /dev/sda1 rw\n\
                     40 22 8:17 / /srv/castle/drives/data rw - ext4 /dev/sdb1 rw\n\
                     41 22 8:33 / /srv/castle/drives/big\\040ship rw - fuseblk /dev/sdc1 rw\n";
        assert!(unmounted(Path::new("/srv/castle/drives/bigship/Castle"), table).is_some());
        assert!(unmounted(Path::new("/srv/castle/drives/data/Castle"), table).is_none());
        assert!(unmounted(Path::new("/srv/castle/drives/big ship/Castle"), table).is_none());
        assert!(unmounted(Path::new("/mnt/usb/files"), table).is_some());
        assert!(unmounted(Path::new("/home/sam/files"), table).is_none(), "not a place drives are mounted");
    }

    #[test]
    fn migrate_old_moves_what_holds_data_removes_only_what_is_empty_and_carries_stars() {
        let dir = scratch("migrate");
        let vault = dir.join("vault");
        let root = dir.join("root");
        for d in [".castle/trash", "People/owner/Documents", "People/sam", "Shared/Photos", "Shared/Music", "Shared/Empty/Deeper", "Spaces/trip", "Spaces/gone/Deeper", "Backups/phone", "Archive"] {
            std::fs::create_dir_all(vault.join(d)).unwrap();
        }
        make_shared(&root).unwrap();
        make_person(&root, "owner").unwrap();
        std::fs::write(root.join("shared/notes.txt"), b"already there").unwrap();
        std::fs::write(vault.join(".castle/token"), b"secret").unwrap();
        std::fs::write(vault.join("People/owner/Documents/plan.txt"), b"plan").unwrap();
        std::fs::write(vault.join("People/sam/n.txt"), b"note").unwrap();
        std::fs::write(vault.join("Shared/Photos/beach.jpg"), b"jpg").unwrap();
        std::fs::write(vault.join("Shared/notes.txt"), b"old notes").unwrap();
        std::fs::write(vault.join("Shared/Empty/blank.txt"), b"").unwrap();
        std::fs::write(vault.join("Spaces/trip/a.jpg"), b"jpg").unwrap();
        std::fs::write(vault.join("Backups/phone/phone.zip"), b"zip").unwrap();
        std::fs::write(vault.join("nightmare notes.txt"), b"a long night").unwrap();
        std::fs::write(vault.join("empty notes.txt"), b"").unwrap();
        std::fs::write(vault.join("Archive/old.txt"), b"old").unwrap();
        // The box's folder types seal Archive: it stays where it is.
        let types = dir.join("folders.json");
        std::fs::write(&types, serde_json::json!({ "default": "open", "folders": [{ "path": crate::plain_path(&vault).join("Archive"), "type": "sealed" }] }).to_string()).unwrap();
        let rules = crate::rules::Rules::open(Some(types), &vault);
        let m = Migration { vault: &vault, root: &root, owner: "owner", dated: "Old vault 2026-12-10", rules: &rules };
        let plan = m.plan();
        let lines: Vec<String> = plan.iter().map(describe).collect();
        let dated = root.join("user/owner/Documents/Old vault 2026-12-10");
        let keeps = |p: PathBuf| plan.iter().any(|s| matches!(s, Step::Keep(k, _) if *k == p));
        assert!(keeps(vault.join("People")), "everyone's Private space stays: {lines:#?}");
        assert!(keeps(vault.join("Archive")), "a sealed folder stays: {lines:#?}");
        assert!(keeps(vault.join("Spaces")), "a shared space stays with its members: {lines:#?}");
        assert!(plan.contains(&Step::Move { from: vault.join("Backups/phone"), to: root.join("user/owner/Backups/phone"), files: 1, bytes: 3 }), "Backups goes into the Owner's own: {lines:#?}");
        assert!(plan.contains(&Step::Move { from: vault.join("nightmare notes.txt"), to: dated.join("nightmare notes.txt"), files: 1, bytes: 12 }), "{lines:#?}");
        assert!(plan.contains(&Step::Remove(vault.join("empty notes.txt"))), "{lines:#?}");
        assert!(plan.contains(&Step::Move { from: vault.join("Shared/Photos"), to: root.join("shared/Photos"), files: 1, bytes: 3 }), "{lines:#?}");
        assert!(plan.contains(&Step::Move { from: vault.join("Shared/notes.txt"), to: root.join("shared/notes (2).txt"), files: 1, bytes: 9 }), "a taken name gets a free one: {lines:#?}");
        assert!(plan.contains(&Step::Remove(vault.join("Shared/Empty"))), "{lines:#?}");
        assert!(plan.contains(&Step::Tidy { from: vault.join("Shared"), into: root.join("shared") }), "{lines:#?}");
        assert!(!lines.iter().any(|l| l.contains(".castle")), "the box's own folder is never in the plan");
        // A plan changes nothing.
        assert!(vault.join("Backups/phone/phone.zip").exists() && !dated.exists());
        // Carried out, with the stars.
        // Stars, each person's own (stars.rs): the Owner's on the vault and on the computer, Sam's.
        let stars = crate::stars::Stars::open(dir.join("stars.json"), Default::default(), crate::people::OWNER);
        for id in ["Shared/Photos/beach.jpg", "Shared", "Shared/Empty", "Backups/phone/phone.zip", "Spaces/trip", "nightmare notes.txt", "People/sam/n.txt", "Archive/old.txt"] {
            stars.toggle("owner", crate::stars::Place::Vault, id).unwrap();
        }
        stars.toggle("sam", crate::stars::Place::Vault, "Shared/Photos").unwrap();
        let on_disk = crate::host::text_of(&vault.join("Backups/phone"));
        stars.toggle("owner", crate::stars::Place::Host, &on_disk).unwrap();
        let outcomes = apply(&m, &plan, &stars);
        assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?}");
        assert_eq!(std::fs::read(root.join("shared/Photos/beach.jpg")).unwrap(), b"jpg");
        assert_eq!(std::fs::read(root.join("shared/notes (2).txt")).unwrap(), b"old notes");
        assert_eq!(std::fs::read(root.join("shared/notes.txt")).unwrap(), b"already there");
        assert_eq!(std::fs::read(root.join("user/owner/Backups/phone/phone.zip")).unwrap(), b"zip");
        assert_eq!(std::fs::read(vault.join("Spaces/trip/a.jpg")).unwrap(), b"jpg");
        assert_eq!(std::fs::read(dated.join("nightmare notes.txt")).unwrap(), b"a long night");
        for gone in ["Shared", "Backups", "nightmare notes.txt", "empty notes.txt"] {
            assert!(!vault.join(gone).exists(), "{gone}");
        }
        assert_eq!(std::fs::read(vault.join("People/owner/Documents/plan.txt")).unwrap(), b"plan");
        assert_eq!(std::fs::read(vault.join("People/sam/n.txt")).unwrap(), b"note");
        assert_eq!(std::fs::read(vault.join("Archive/old.txt")).unwrap(), b"old");
        assert_eq!(std::fs::read(vault.join(".castle/token")).unwrap(), b"secret");
        let want: std::collections::BTreeSet<String> = [
            "shared/Photos/beach.jpg",
            "shared",
            "user/owner/Backups/phone/phone.zip",
            "Spaces/trip",
            "user/owner/Documents/Old vault 2026-12-10/nightmare notes.txt",
            "People/sam/n.txt",
            "Archive/old.txt",
        ]
        .into_iter()
        .map(String::from)
        .collect();
        assert_eq!(stars.mine("owner").vault, want, "every star follows its item; the removed empty folder's goes");
        assert!(stars.mine("sam").vault.contains("shared/Photos"), "everyone's stars follow");
        assert!(stars.mine("owner").host.contains(&crate::host::text_of(&root.join("user/owner/Backups/phone"))), "a star on its place on the computer too");
        // Run again: nothing is left to move, and nothing kept is touched.
        let again = m.plan();
        assert!(again.iter().all(|s| matches!(s, Step::Keep(..))), "{:#?}", again.iter().map(describe).collect::<Vec<_>>());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_what_holds_no_data_is_ever_removed() {
        let dir = scratch("empty");
        std::fs::create_dir_all(dir.join("a/b/c")).unwrap();
        std::fs::write(dir.join("a/b/blank.txt"), b"").unwrap();
        std::fs::create_dir_all(dir.join("d/e")).unwrap();
        std::fs::write(dir.join("d/blank.txt"), b"").unwrap();
        std::fs::write(dir.join("d/e/data.txt"), b"x").unwrap();
        assert!(is_empty_tree(&dir.join("a")) && !is_empty_tree(&dir.join("d")));
        remove_if_empty(&dir.join("a")).unwrap();
        assert!(!dir.join("a").exists());
        assert!(remove_if_empty(&dir.join("d")).is_err());
        assert!(dir.join("d/blank.txt").exists() && dir.join("d/e/data.txt").exists(), "nothing of a folder with data is removed");
        assert!(remove_if_empty(&dir.join("not-there")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_move_across_drives_keeps_what_holds_a_link() {
        let dir = scratch("links");
        std::fs::create_dir_all(dir.join("from")).unwrap();
        std::fs::write(dir.join("from/a.txt"), b"a").unwrap();
        std::os::unix::fs::symlink(dir.join("from/a.txt"), dir.join("from/link")).unwrap();
        let other_drive = |_: &Path, _: &Path| -> io::Result<()> { Err(io::Error::from_raw_os_error(18)) };
        assert!(move_path_with(&dir.join("from"), &dir.join("to"), other_drive).is_err());
        assert!(dir.join("from/link").symlink_metadata().is_ok() && !dir.join("to").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_inventory_lists_what_a_copy_must_match() {
        let dir = scratch("inventory");
        std::fs::create_dir_all(dir.join("a/b")).unwrap();
        std::fs::write(dir.join("a/b/c.txt"), b"abc").unwrap();
        let list = inventory(&dir).unwrap();
        assert_eq!(list.get("a"), Some(&None));
        assert_eq!(list.get("a/b/c.txt"), Some(&Some(3)));
        let _ = std::fs::remove_dir_all(dir);
    }
}

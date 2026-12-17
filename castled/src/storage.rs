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
    /// The root switched, but references to its previous location still need updating.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    carry_from: Option<PathBuf>,
    /// Folders of people who were removed: never handed to anyone again, a newcomer who
    /// gets the same id included (ids come from names, and are used again).
    #[serde(default, skip_serializing_if = "Vec::is_empty")]
    retired: Vec<String>,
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
    /// What is kept in `file`, for the one that holds the vault (the daemon, or `migrate-old
    /// --apply`): a move a stop cut short is ended (`recover`). `first` (from `--files` or
    /// CASTLE_FILES_DIR) is the root only while none is kept, and is kept once the box has
    /// made its folders (`ensure_all`).
    #[cfg(test)]
    pub fn open(file: PathBuf, first: Option<PathBuf>) -> Result<Self, String> {
        let files = Self::load(file, first)?;
        files.recover();
        Ok(files)
    }

    /// What is kept in `file`, writing nothing (a dry run reads it while the daemon may be
    /// moving the root). A file that is there but cannot be read, or is not a storage setting,
    /// is an error: everyone's folders and old copies are never taken for none (that would
    /// hand their folders to others and open the old copies), and it is never written over.
    pub fn load(file: PathBuf, first: Option<PathBuf>) -> Result<Self, String> {
        let mut kept: Kept = match std::fs::read(&file) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("{} is not a storage setting ({e}): put back a good copy of it first", file.display()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Kept::default(),
            Err(e) => return Err(format!("{} could not be read: {e}", file.display())),
        };
        if kept.root.is_none() {
            kept.root = first.filter(|p| p.is_absolute());
        }
        Ok(Self { file, kept: RwLock::new(kept), moving: Mutex::new(false), ready: AtomicBool::new(true) })
    }

    /// A move was stopped before it switched (power, a crash): its partial copy is an old
    /// copy now, closed in this run even when that cannot be saved. One whose drive is away
    /// now stays listed too, so it is still closed when the drive comes back.
    pub fn recover(&self) {
        let Some(left) = self.read().moving_to.clone() else { return };
        let there = (std::fs::symlink_metadata(&left).is_ok() || offline(&left, mount_table().as_deref())).then_some(left);
        if let Err(why) = self.end_target(there.clone()) {
            eprintln!("[castled] storage: {why}");
            let mut kept = self.write();
            kept.moving_to = None;
            if let Some(there) = there.filter(|t| !kept.old.contains(t)) {
                kept.old.push(there);
            }
        }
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

    /// The folders under `user/` of people who were removed: no one's now.
    pub fn retired(&self) -> Vec<String> {
        self.read().retired.clone()
    }

    pub fn assigned_people(&self) -> Vec<String> {
        self.read().folders.keys().cloned().collect()
    }

    /// `person` was removed: their folder stays on the disk, and is no one's from now on.
    pub fn retire(&self, person: &str) -> Result<(), String> {
        self.retire_all(|id| id == person)
    }

    /// Retires the folder of everyone not in `people` (removed before folders were retired).
    pub fn retire_others(&self, people: &[String]) -> Result<(), String> {
        self.retire_all(|id| !people.iter().any(|p| p == id))
    }

    fn retire_all(&self, gone: impl Fn(&str) -> bool) -> Result<(), String> {
        let mut kept = self.write();
        let mut next = kept.clone();
        let leaving: Vec<String> = next.folders.keys().filter(|id| gone(id)).cloned().collect();
        if leaving.is_empty() {
            return Ok(());
        }
        for id in leaving {
            if let Some(folder) = next.folders.remove(&id) {
                next.retired.push(folder);
            }
            next.hidden.remove(&id);
        }
        self.save(&next)?;
        *kept = next;
        Ok(())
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
    /// copied, so it is listed as an old copy (closed, and deleted forever only). Kept too,
    /// whatever the caller saw, while the target cannot be seen to hold none of everyone's
    /// own folders: its drive is away (it would open with them when it is back), it cannot
    /// be read, or a `user` or trash folder is still in it.
    pub fn end_target(&self, keep: Option<PathBuf>) -> Result<(), String> {
        let target = self.read().moving_to.clone();
        let keep = keep.or_else(|| target.filter(|t| may_hold_copies(t, mount_table().as_deref())));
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
        let folder = pick(&kept, person, name)?;
        let mut next = kept.clone();
        next.folders.insert(person.to_string(), folder.clone());
        self.save(&next)?;
        *kept = next;
        Ok(folder)
    }

    /// The folder `assign` gives `person`, without keeping it (a dry run).
    pub fn would_assign(&self, person: &str, name: &str) -> Result<String, String> {
        let kept = self.read();
        match kept.folders.get(person) {
            Some(folder) => Ok(folder.clone()),
            None => pick(&kept, person, name),
        }
    }

    /// `person`'s folder with its eight folders made, when a root is set. Answers its name.
    pub fn ensure_person(&self, person: &str, name: &str) -> Result<Option<String>, String> {
        let Some(root) = self.root() else { return Ok(None) };
        self.refuse_unready()?;
        // Its drive went away since it was last looked at: nothing is made where it was.
        if !root.is_dir() {
            return Err("the storage root's drive is not there now: nothing is made on it until it is back".into());
        }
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
        // Saved as it is now, under the lock: a copy taken before would write over a change
        // made meanwhile (where a move copies to, above all).
        let kept = self.write();
        self.save(&kept)
    }

    /// Prepares and validates the layout and writability of `root` before committing it as the
    /// first storage root. On any failure, the previous configuration remains untouched.
    pub fn set_first_root(&self, root: PathBuf, people: &[(String, String)]) -> Result<(), String> {
        let mut kept = self.write();
        let mut next = kept.clone();
        next.root = Some(root.clone());
        next.moving_to = None;
        next.carry_from = None;
        next.old.retain(|p| *p != root);
        prepare_layout(&root, &mut next, people)?;
        self.save(&next)?;
        *kept = next;
        self.set_ready(true);
        Ok(())
    }

    /// Re-validates and completes any unfinished layout setup for the active storage root,
    /// marking it ready again once everything is in place.
    pub fn repair_root(&self, people: &[(String, String)]) -> Result<(), String> {
        let mut kept = self.write();
        let Some(root) = kept.root.clone() else { return Ok(()) };
        let mut next = kept.clone();
        prepare_layout(&root, &mut next, people)?;
        self.save(&next)?;
        *kept = next;
        self.set_ready(true);
        Ok(())
    }

    /// Makes `root` the storage root. `old`, the root before it (after a move), is kept in
    /// the list of old copies.
    pub fn set_root(&self, root: PathBuf, old: Option<PathBuf>) -> Result<(), String> {
        // Saved first: what is in use is never a root the vault does not keep.
        let mut kept = self.write();
        let mut next = kept.clone();
        next.carry_from = old.clone().filter(|from| from != &root);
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

    pub fn pending_carry(&self) -> Option<(PathBuf, PathBuf)> {
        let kept = self.read();
        Some((kept.carry_from.clone()?, kept.root.clone()?))
    }

    pub fn finish_carry(&self, from: &Path, to: &Path) -> Result<(), String> {
        let mut kept = self.write();
        if kept.carry_from.as_deref() != Some(from) || kept.root.as_deref() != Some(to) {
            return Err("the pending storage move changed".into());
        }
        let mut next = kept.clone();
        next.carry_from = None;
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

    /// Forgets an old copy (the Owner removed it, or keeps it as their own). Not while its
    /// drive is away: what is on it cannot be seen to be gone, and would open when it is back.
    pub fn forget_old(&self, path: &Path) -> Result<bool, String> {
        if std::fs::symlink_metadata(path).is_err() && offline(path, mount_table().as_deref()) {
            return Err(format!("the drive {} is on is not there now: plug it in first", path.display()));
        }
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

/// A new folder name for `person`: never one another person has, or had, and never one that
/// is under `user/` on the disk already (whoever's it is, it is not handed to a newcomer).
fn pick(kept: &Kept, person: &str, name: &str) -> Result<String, String> {
    let unlisted = |e: io::Error| format!("everyone's folders could not be listed: {e}");
    let there: Vec<String> = match kept.root.as_ref().map(|r| std::fs::read_dir(r.join(USER_DIR))) {
        None => Vec::new(),
        Some(Ok(list)) => list.map(|e| e.map(|e| e.file_name().to_string_lossy().into_owned())).collect::<io::Result<_>>().map_err(unlisted)?,
        Some(Err(e)) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
        Some(Err(e)) => return Err(unlisted(e)),
    };
    let base = [folder_name(name), folder_name(person)].into_iter().find(|n| !n.is_empty()).unwrap_or_else(|| "person".into());
    let taken = |n: &str| kept.folders.values().chain(&kept.retired).chain(&there).any(|f| f.eq_ignore_ascii_case(n));
    Ok(if taken(&base) { (2..).map(|n| format!("{base}-{n}")).find(|n| !taken(n)).expect("a free name exists") } else { base })
}

/// `/proc/self/mountinfo`'s text, where there is one (a Linux box).
fn mount_table() -> Option<String> {
    if cfg!(target_os = "linux") { std::fs::read_to_string("/proc/self/mountinfo").ok() } else { None }
}

/// Whether `path`, which is not there, may be on a drive that is away: the folder it is in is
/// not there either, or (by the mount table) its drive is not mounted.
fn offline(path: &Path, mounts: Option<&str>) -> bool {
    path.parent().is_some_and(|p| std::fs::symlink_metadata(p).is_err()) || mounts.is_some_and(|m| unmounted(path, m).is_some())
}

/// Whether a move's target may still hold copies of everyone's own folders: a `user` or
/// trash folder is in it, it cannot be read, or it is not there and its drive may be away.
fn may_hold_copies(target: &Path, mounts: Option<&str>) -> bool {
    match std::fs::symlink_metadata(target) {
        Ok(meta) if meta.is_dir() => match std::fs::read_dir(target) {
            Ok(_) => [USER_DIR, TRASH_DIR].iter().any(|n| !matches!(std::fs::symlink_metadata(target.join(n)), Err(e) if e.kind() == io::ErrorKind::NotFound)),
            Err(_) => true,
        },
        Ok(_) => false,
        Err(e) if e.kind() == io::ErrorKind::NotFound => offline(target, mounts),
        Err(_) => true,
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

/// Provision each component separately. An existing link must never be followed
/// when creating a user's home or a shared folder.
fn make_dir(path: &Path) -> Result<(), String> {
    match std::fs::create_dir(path) {
        Ok(()) => Ok(()),
        Err(e) if e.kind() == io::ErrorKind::AlreadyExists && std::fs::symlink_metadata(path).is_ok_and(|m| m.is_dir()) => Ok(()),
        Err(e) => Err(format!("{} could not be made: {e}", path.display())),
    }
}

/// Verifies `root` can be written to, creates `shared/` and every person's folders without
/// following links, and records any new folder assignments in `next`.
fn prepare_layout(root: &Path, next: &mut Kept, people: &[(String, String)]) -> Result<(), String> {
    std::fs::create_dir_all(root).map_err(|e| format!("that folder could not be made: {e}"))?;
    let probe = root.join(format!(".castle-write-check-{}", crate::random_hex(8)));
    match std::fs::OpenOptions::new().write(true).create_new(true).open(&probe) {
        Ok(file) => {
            drop(file);
            let _ = std::fs::remove_file(&probe);
        }
        Err(e) => return Err(format!("{} cannot be written to: {e}", root.display())),
    }
    make_shared(root)?;
    for (id, name) in people {
        let folder = match next.folders.get(id) {
            Some(existing) => existing.clone(),
            None => {
                let picked = pick(next, id, name)?;
                next.folders.insert(id.clone(), picked.clone());
                picked
            }
        };
        make_person(root, &folder)?;
    }
    Ok(())
}

/// `shared/` and its eight folders.
pub fn make_shared(root: &Path) -> Result<(), String> {
    make_dir(root)?;
    make_dir(&root.join(SHARED_DIR))?;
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
    make_dir(root)?;
    make_dir(&root.join(USER_DIR))?;
    make_dir(&root.join(USER_DIR).join(folder))?;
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
    move_path_impl(from, to, rename, || ())
}

#[cfg(test)]
pub(crate) fn move_path_with_after_copy(from: &Path, to: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>, after_copy: impl FnOnce()) -> io::Result<()> {
    move_path_impl(from, to, rename, after_copy)
}

fn move_path_impl(from: &Path, to: &Path, rename: impl Fn(&Path, &Path) -> io::Result<()>, after_copy: impl FnOnce()) -> io::Result<()> {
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
            // Each file as it was before the copy: only a file still just so is taken away.
            let before = stamps(from)?;
            let mut made = false;
            let copied = copy_tree_made(from, to, &mut made).and_then(|()| same_tree(from, to));
            if let Err(e) = copied {
                // Only what this copy made: a `to` someone made meanwhile is theirs.
                if made {
                    let _ = remove_any(to);
                }
                return Err(e);
            }
            after_copy();
            remove_copied(from, &before)
        }
        Err(e) => Err(e),
    }
}

/// A file's size and date: what says it is as it was.
type Stamp = (u64, Option<std::time::SystemTime>);

/// Every file under `path` (or `path`, a file) with its stamp.
fn stamps(path: &Path) -> io::Result<BTreeMap<PathBuf, Stamp>> {
    fn walk(path: &Path, out: &mut BTreeMap<PathBuf, Stamp>) -> io::Result<()> {
        let meta = std::fs::symlink_metadata(path)?;
        if crate::storage_link(&meta) {
            return Ok(());
        }
        if meta.is_dir() {
            for entry in std::fs::read_dir(path)? {
                walk(&entry?.path(), out)?;
            }
        } else if meta.is_file() {
            out.insert(path.to_path_buf(), (meta.len(), meta.modified().ok()));
        }
        Ok(())
    }
    let mut out = BTreeMap::new();
    walk(path, &mut out)?;
    Ok(out)
}

/// Removes the original of a copy that was read back: each file only while it is as it was
/// before the copy (`before`), each folder only once it is empty. Anything written, changed or
/// put there meanwhile stops it with an error, kept (its copy is whole too).
fn remove_copied(path: &Path, before: &BTreeMap<PathBuf, Stamp>) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if crate::storage_link(&meta) {
        return Err(io::Error::other(format!("{} changed while it was copied, so it was kept", path.display())));
    }
    if meta.is_dir() {
        for entry in std::fs::read_dir(path)? {
            remove_copied(&entry?.path(), before)?;
        }
        return std::fs::remove_dir(path);
    }
    if !meta.is_file() || before.get(path) != Some(&(meta.len(), meta.modified().ok())) {
        return Err(io::Error::other(format!("{} changed while it was copied, so it was kept", path.display())));
    }
    std::fs::remove_file(path)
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
    if crate::storage_link(&meta) {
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
    copy_tree_made(from, to, &mut false)
}

/// `copy_tree`; `made` is set once `to` was made by this copy (never one that was there).
fn copy_tree_made(from: &Path, to: &Path, made: &mut bool) -> io::Result<()> {
    let meta = std::fs::symlink_metadata(from)?;
    if crate::storage_link(&meta) {
        return Ok(());
    }
    if meta.is_dir() {
        std::fs::create_dir(to)?;
        *made = true;
        for entry in std::fs::read_dir(from)? {
            let entry = entry?;
            copy_tree(&entry.path(), &to.join(entry.file_name()))?;
        }
        return Ok(());
    }
    let mut source = std::fs::File::open(from)?;
    let mut file = std::fs::OpenOptions::new().write(true).create_new(true).open(to)?;
    *made = true;
    io::copy(&mut source, &mut file)?;
    file.sync_all()?;
    if let Ok(modified) = meta.modified() {
        let _ = file.set_modified(modified);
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
            if crate::storage_link(&meta) {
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
    let mounts = if cfg!(target_os = "linux") { Some(std::fs::read_to_string("/proc/self/mountinfo").map_err(|e| e.to_string())?) } else { None };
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

/// Whether the storage root's drive is there to be used: the folder is, and, under a folder
/// drives are mounted in, a mounted drive holds it. Folder types are not asked: a type given
/// to the root or a folder above it later (at the box, in its folder types file) narrows what
/// may be done there, and does not take everyone's files offline as a missing drive does.
pub fn drive_there(root: &Path) -> bool {
    root.is_dir() && mount_table().is_none_or(|table| unmounted(root, &table).is_none())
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
pub(crate) fn unescape(field: &str) -> String {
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
        if link_on_way(self.root, &to) {
            steps.push(Step::Keep(from, format!("a link is on the way to {}, which could lead anywhere", to.display())));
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
        if link_on_way(self.root, &into) {
            steps.push(Step::Keep(from, format!("a link is on the way to {}, which could lead anywhere", into.display())));
            return;
        }
        match std::fs::symlink_metadata(&into) {
            Err(_) => return self.one(from, free_target(into, steps), steps),
            Ok(meta) if !meta.is_dir() => return self.one(from, free_target(into, steps), steps),
            Ok(_) => {}
        }
        if self.rules.may_change(&from).is_err() {
            steps.push(Step::Keep(from, "its folder type keeps it where it is".into()));
            return;
        }
        // All of it read, or none of it is touched.
        let mut items: Vec<_> = match std::fs::read_dir(&from).and_then(|list| list.collect::<io::Result<Vec<_>>>()) {
            Ok(items) => items,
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
            } else {
                self.one(item.path(), free_target(target, steps), steps);
            }
        }
        steps.push(Step::Tidy { from, into });
    }

    /// Whether `from` may still be moved to `to` as planned, asked again just before it is
    /// (things may have changed since the plan was made).
    fn still_movable(&self, from: &Path, to: &Path) -> Result<(), String> {
        self.rules.may_change(from).map_err(|_| "its folder type keeps it where it is now".to_string())?;
        if link_on_way(self.root, to) {
            return Err(format!("a link is on the way to {} now", to.display()));
        }
        match contents(from) {
            Ok(found) if found.links > 0 => Err("it holds links now".into()),
            Ok(_) if holds_sealed(from) => Err("it holds encrypted files now".into()),
            Ok(_) => Ok(()),
            Err(e) => Err(format!("it could not be read all through now ({e})")),
        }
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
        // A vault that cannot be read all through is never taken for an empty one.
        let mut entries: Vec<_> = match std::fs::read_dir(self.vault).and_then(|list| list.collect::<io::Result<Vec<_>>>()) {
            Ok(entries) => entries,
            Err(e) => {
                steps.push(Step::Keep(self.vault.to_path_buf(), format!("it could not be read ({e}), so nothing in it is touched")));
                return steps;
            }
        };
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
                // A name taken there (by a run before, the same day) gets a free one.
                let to = free_target(self.dated_dir().join(&name), &steps);
                self.one(path, to, &mut steps);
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

/// Whether something is at `path` on the disk, or a step of the plan moves something there
/// (any case, for a drive that ignores it).
fn taken_in_plan(path: &Path, steps: &[Step]) -> bool {
    let text = path.to_string_lossy();
    std::fs::symlink_metadata(path).is_ok() || steps.iter().any(|s| matches!(s, Step::Move { to, .. } if to.to_string_lossy().eq_ignore_ascii_case(&text)))
}

/// `to`, or "name (2).ext" and so on beside it: one neither on the disk nor planned.
fn free_target(to: PathBuf, steps: &[Step]) -> PathBuf {
    if !taken_in_plan(&to, steps) {
        return to;
    }
    let name = name_text(&to);
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s.to_string(), format!(".{e}")),
        _ => (name.clone(), String::new()),
    };
    (2..).map(|n| to.with_file_name(format!("{stem} ({n}){ext}"))).find(|c| !taken_in_plan(c, steps)).expect("a free name exists")
}

/// Whether a link is at `to` or at a folder between the storage root and it: what goes
/// there would land wherever the link leads. Anything not under the root, or that cannot be
/// looked at, counts as one.
fn link_on_way(root: &Path, to: &Path) -> bool {
    let Ok(rest) = to.strip_prefix(root) else { return true };
    let mut at = root.to_path_buf();
    for part in rest.components() {
        at.push(part);
        match std::fs::symlink_metadata(&at) {
            Ok(meta) if meta.file_type().is_symlink() => return true,
            Ok(_) => {}
            Err(e) if e.kind() == io::ErrorKind::NotFound => return false,
            Err(_) => return true,
        }
    }
    false
}

/// Whether a file under `path` is one a Private space encrypted (space.rs). What cannot be
/// read to tell counts as one.
fn holds_sealed(path: &Path) -> bool {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return true };
    if meta.file_type().is_symlink() {
        return false;
    }
    if meta.is_dir() {
        match std::fs::read_dir(path) {
            Ok(list) => list.into_iter().any(|e| e.map_or(true, |e| holds_sealed(&e.path()))),
            Err(_) => true,
        }
    } else {
        std::fs::File::open(path).is_err() || crate::space::is_sealed_file(path)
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

/// Kept in the vault's `.castle` while `migrate-old` runs: each item it moves or removes,
/// noted before it is touched, until everyone's stars and share links have followed it. What
/// a run cut short (power, a crash) left there is carried at the next run.
pub const CARRY_FILE: &str = "storage-carry.json";

/// One item whose stars and share links follow it.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
struct Carry {
    from: PathBuf,
    /// None: it was removed (it held no data).
    to: Option<PathBuf>,
    /// What is in it follows too. A tidied folder carries only its own: each item in it
    /// carried theirs, and a stale one must not take whatever was there already.
    whole: bool,
}

/// What follows each item `apply` moves: everyone's stars (vault ids and places on the
/// computer) and share links, and the journal that finishes carrying them after a stop.
pub struct Follow<'a> {
    stars: &'a crate::stars::Stars,
    links: &'a crate::spaces::Spaces,
    journal: PathBuf,
    pending: std::cell::RefCell<Vec<Carry>>,
}

impl<'a> Follow<'a> {
    /// Fails when the journal is there but cannot be read: what it holds would be lost.
    pub fn open(stars: &'a crate::stars::Stars, links: &'a crate::spaces::Spaces, journal: PathBuf) -> Result<Self, String> {
        let pending = match std::fs::read(&journal) {
            Ok(raw) => serde_json::from_slice(&raw).map_err(|e| format!("{} is not readable ({e}): put back a good copy of it first", journal.display()))?,
            Err(e) if e.kind() == io::ErrorKind::NotFound => Vec::new(),
            Err(e) => return Err(format!("{} could not be read: {e}", journal.display())),
        };
        Ok(Self { stars, links, journal, pending: std::cell::RefCell::new(pending) })
    }

    fn save(&self, pending: &[Carry]) -> Result<(), String> {
        let unsaved = |e: String| format!("{} could not be written: {e}", self.journal.display());
        if pending.is_empty() {
            return match std::fs::remove_file(&self.journal) {
                Err(e) if e.kind() != io::ErrorKind::NotFound => Err(unsaved(e.to_string())),
                _ => Ok(()),
            };
        }
        let raw = serde_json::to_vec_pretty(pending).map_err(|e| unsaved(e.to_string()))?;
        if crate::write_if_changed(&self.journal, &raw) { Ok(()) } else { Err(unsaved("the disk refused it".into())) }
    }

    fn note(&self, c: &Carry) -> Result<(), String> {
        let mut pending = self.pending.borrow_mut();
        if !pending.contains(c) {
            let mut next = pending.clone();
            next.push(c.clone());
            self.save(&next)?;
            *pending = next;
        }
        Ok(())
    }

    /// Carries what of `c` is gone from where it was and is (unless removed) where it went:
    /// each star and link only once that is so, so a move cut short, or that failed part way,
    /// carries what did move and leaves the rest.
    fn carry(&self, m: &Migration, c: &Carry) -> Result<(), String> {
        use crate::stars::Place;
        let at = |base: &Path, rest: &str| {
            let rest = rest.trim_start_matches(['/', '\\']);
            if rest.is_empty() { base.to_path_buf() } else { base.join(rest) }
        };
        let gone = |p: &Path| matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == io::ErrorKind::NotFound);
        let pick = |rest: &str| (c.whole || rest.is_empty()) && gone(&at(&c.from, rest)) && c.to.as_ref().is_none_or(|to| std::fs::symlink_metadata(at(to, rest)).is_ok());
        if let Some(old) = id_in(m.vault, &c.from) {
            let new = match &c.to {
                Some(to) => Some(id_in(m.root, to).ok_or_else(|| format!("{} is not in the storage root", to.display()))?),
                None => None,
            };
            self.stars.moved_if(Place::Vault, &old, new.as_deref(), &pick).map_err(|e| e.to_string())?;
            self.links.moved_if(&old, new.as_deref(), &pick)?;
        }
        self.stars.moved_if(Place::Host, &crate::host::text_of(&c.from), c.to.as_deref().map(crate::host::text_of).as_deref(), &pick).map_err(|e| e.to_string())
    }

    /// Carries `c`, then lets go of it in the journal.
    fn follow(&self, m: &Migration, c: &Carry) -> Result<(), String> {
        self.carry(m, c).map_err(|e| format!("its stars and share links could not be carried yet ({e}): the next run carries them"))?;
        let mut pending = self.pending.borrow_mut();
        let next: Vec<Carry> = pending.iter().filter(|p| *p != c).cloned().collect();
        self.save(&next)?;
        *pending = next;
        Ok(())
    }

    /// Finishes carrying what a run cut short left in the journal. Answers what could not be.
    pub fn finish(&self, m: &Migration) -> Vec<String> {
        let left = self.pending.borrow().clone();
        left.iter().filter_map(|c| self.follow(m, c).err().map(|e| format!("{}: {e}", c.from.display()))).collect()
    }
}

/// Carries out the plan, every step tried in order, and carries everyone's stars and share
/// links along (`Follow`): a moved item's to its new id under the storage root, a removed
/// one's away; the same for stars on its place on the computer (This computer, BIGSHIP).
/// Answers each step's outcome.
pub fn apply(m: &Migration, steps: &[Step], follow: &Follow) -> Vec<Result<(), String>> {
    let mut out = Vec::new();
    for step in steps {
        let carry = match step {
            Step::Remove(p) => Carry { from: p.clone(), to: None, whole: true },
            Step::Move { from, to, .. } => Carry { from: from.clone(), to: Some(to.clone()), whole: true },
            // Everything in it has moved or was empty (each carried its own): what is on the
            // folder itself follows it.
            Step::Tidy { from, into } if from.exists() => Carry { from: from.clone(), to: Some(into.clone()), whole: false },
            Step::Tidy { .. } | Step::Keep(..) => {
                out.push(Ok(()));
                continue;
            }
        };
        // Noted before anything is touched: a stop between the two still carries them.
        if let Err(why) = follow.note(&carry) {
            out.push(Err(format!("not touched: {why}")));
            continue;
        }
        let done = match step {
            Step::Remove(p) => remove_if_empty(p).map_err(|e| e.to_string()),
            Step::Move { from, to, .. } => m.still_movable(from, to).and_then(|()| {
                to.parent()
                    .map_or(Ok(()), std::fs::create_dir_all)
                    .and_then(|()| move_path(from, to))
                    .map_err(|e| e.to_string())
            }),
            Step::Tidy { from, .. } => remove_if_empty(from).map_err(|e| format!("{e}: what could not be moved is still in it")),
            Step::Keep(..) => Ok(()),
        };
        // Whatever did move, even part way, takes its stars and links along.
        let carried = follow.follow(m, &carry);
        out.push(done.and(carried));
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
    // Held to the end: a daemon started meanwhile finds the vault taken and does not start.
    // A dry run takes no lock (and makes no lock file): it would keep the daemon from starting.
    let lock = if apply_it {
        match vault_lock(vault) {
            Ok(lock) => lock,
            Err(e) => {
                eprintln!("castled storage migrate-old: the vault's lock could not be taken: {e}");
                return 1;
            }
        }
    } else {
        None
    };
    let running = run.running || (apply_it && lock.is_none());
    if apply_it && running {
        eprintln!("castled storage migrate-old: castled is running. Stop it first (it would write its stars back over the moved ones), then run this again.");
        return 1;
    }
    let first = files_flag.or_else(|| std::env::var(ENV).ok().filter(|v| !v.is_empty()).map(PathBuf::from));
    // Read only: a dry run writes nothing, the daemon may be running (and moving the root).
    let files = match Files::load(meta.join(STATE_FILE), first) {
        Ok(files) => files,
        Err(why) => {
            eprintln!("castled storage migrate-old: {why}");
            return 1;
        }
    };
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
    let book = match crate::people::People::open_vault(vault, &files) {
        Ok(book) => book,
        Err(why) => {
            eprintln!("castled storage migrate-old: {why}");
            return 1;
        }
    };
    let owner_id = crate::people::OWNER;
    let references = if apply_it {
        let load = || -> Result<_, String> {
            let links = crate::spaces::Spaces::open(meta.join("spaces.json"))?;
            let old_host = crate::read_optional_json(&meta.join("host-stars.json"))?.unwrap_or_default();
            let stars = crate::stars::Stars::open(meta.join("stars.json"), old_host, owner_id)?;
            Ok((stars, links))
        };
        match load() {
            Ok(references) => {
                files.recover();
                Some(references)
            }
            Err(why) => {
                eprintln!("castled storage migrate-old: {why}");
                return 1;
            }
        }
    } else { None };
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
        match files.would_assign(owner_id, &owner_name) {
            Ok(folder) => Some(folder),
            Err(why) => {
                eprintln!("castled storage migrate-old: {why}");
                return 1;
            }
        }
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
    let (stars, links) = references.expect("apply loaded the references under the vault lock");
    let follow = match Follow::open(&stars, &links, meta.join(CARRY_FILE)) {
        Ok(follow) => follow,
        Err(why) => {
            eprintln!("castled storage migrate-old: {why}");
            return 1;
        }
    };
    // What a run before was cut short in the middle of: its stars and links follow first.
    let unfinished = follow.finish(&m);
    for why in &unfinished {
        eprintln!("  not carried: {why}");
    }
    let outcomes = apply(&m, &steps, &follow);
    drop(lock);
    let mut failed = unfinished.len();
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
    fn missing_member_roster_and_invalid_reference_records_are_preserved() {
        let dir = scratch("missing-roster");
        let meta = dir.join(crate::META_DIR);
        std::fs::create_dir_all(&meta).unwrap();
        let files = Files::load(meta.join(STATE_FILE), None).unwrap();
        assert!(crate::people::People::open_vault(&dir, &files).is_ok());
        std::fs::create_dir_all(dir.join("People/sam")).unwrap();
        assert!(crate::people::People::open_vault(&dir, &files).is_err());
        assert!(!meta.join("people-removed.json").exists());
        let invalid = br#"{"people":[]}"#;
        for name in ["people.json", "spaces.json", "stars.json"] {
            std::fs::write(meta.join(name), invalid).unwrap();
        }
        assert!(crate::people::People::open_vault(&dir, &files).is_err());
        assert!(crate::spaces::Spaces::open(meta.join("spaces.json")).is_err());
        assert!(crate::stars::Stars::open(meta.join("stars.json"), Default::default(), "owner").is_err());
        for name in ["people.json", "spaces.json", "stars.json"] {
            assert_eq!(std::fs::read(meta.join(name)).unwrap(), invalid);
        }
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn folder_names_are_lowercase_safe_and_kept_by_id() {
        assert_eq!(folder_name("Sam"), "sam");
        assert_eq!(folder_name("Ana María"), "ana-maria");
        assert_eq!(folder_name("CON"), "con-1");
        assert_eq!(folder_name("../.."), "");
        let dir = scratch("names");
        let files = Files::open(dir.join(STATE_FILE), Some(dir.join("root"))).unwrap();
        assert_eq!(files.assign("sam", "Sam").unwrap(), "sam");
        // Another person whose name makes the same folder gets one of their own.
        assert_eq!(files.assign("sam2", "SAM").unwrap(), "sam-2");
        // A rename keeps the folder: it is kept by the person's id.
        assert_eq!(files.assign("sam", "Samantha").unwrap(), "sam");
        let again = Files::open(dir.join(STATE_FILE), None).unwrap();
        assert_eq!(again.folder_of("sam").as_deref(), Some("sam"));
        assert_eq!(again.folder_of("sam2").as_deref(), Some("sam-2"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_eight_folders_are_made_for_a_new_person_and_in_shared() {
        let dir = scratch("layout");
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        let files = Files::open(dir.join(STATE_FILE), Some(root.clone())).unwrap();
        files.ensure_all(&[("owner".into(), "Owner".into())]).unwrap();
        assert_eq!(files.ensure_person("alex", "Alex").unwrap().as_deref(), Some("alex"));
        for name in FOLDERS {
            assert!(root.join("shared").join(name).is_dir(), "shared/{name}");
            assert!(root.join("user/owner").join(name).is_dir(), "user/owner/{name}");
            assert!(root.join("user/alex").join(name).is_dir(), "user/alex/{name}");
        }
        // The first start's root is kept from now on.
        assert_eq!(Files::open(dir.join(STATE_FILE), None).unwrap().root(), Some(root));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_person_hides_folders_they_do_not_use_and_nothing_on_the_disk_changes() {
        let dir = scratch("hidden");
        let root = dir.join("root");
        let files = Files::open(dir.join(STATE_FILE), Some(root.clone())).unwrap();
        files.ensure_all(&[("sam".into(), "Sam".into()), ("alex".into(), "Alex".into())]).unwrap();
        assert_eq!(files.set_hidden("sam", "Games", true).unwrap(), ["Games"]);
        assert_eq!(files.set_hidden("sam", "Projects", true).unwrap(), ["Games", "Projects"]);
        assert!(files.set_hidden("sam", "Shared", true).is_err() && files.set_hidden("sam", "games", true).is_err());
        assert_eq!(files.visible_folders("sam"), ["Documents", "Music", "Videos", "Pictures", "Downloads", "Backups"]);
        assert_eq!(files.visible_folders("alex").len(), 8, "each person's own");
        assert!(root.join("user/sam/Games").is_dir(), "a hidden folder stays on the disk");
        let again = Files::open(dir.join(STATE_FILE), None).unwrap();
        assert_eq!(again.hidden_of("sam"), ["Games", "Projects"]);
        assert_eq!(again.set_hidden("sam", "Games", false).unwrap(), ["Projects"]);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn no_root_set_means_nothing_is_made() {
        let dir = scratch("none");
        let files = Files::open(dir.join(STATE_FILE), None).unwrap();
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
        let stars = crate::stars::Stars::open(dir.join("stars.json"), Default::default(), crate::people::OWNER).unwrap();
        for id in ["Shared/Photos/beach.jpg", "Shared", "Shared/Empty", "Backups/phone/phone.zip", "Spaces/trip", "nightmare notes.txt", "People/sam/n.txt", "Archive/old.txt"] {
            stars.toggle("owner", crate::stars::Place::Vault, id).unwrap();
        }
        stars.toggle("sam", crate::stars::Place::Vault, "Shared/Photos").unwrap();
        let on_disk = crate::host::text_of(&vault.join("Backups/phone"));
        stars.toggle("owner", crate::stars::Place::Host, &on_disk).unwrap();
        // Share links: in a merged folder, renamed for a taken name, kept in place, removed.
        let links = crate::spaces::Spaces::open(dir.join("spaces.json")).unwrap();
        let share = |id: &str, maker: &str| links.share(id, maker, 0).unwrap();
        let beach = share("Shared/Photos/beach.jpg", "sam");
        let notes = share("Shared/notes.txt", "owner");
        let phone = share("Backups/phone/phone.zip", "owner");
        let kept = share("People/sam/n.txt", "sam");
        let blank = share("Shared/Empty/blank.txt", "owner");
        let follow = Follow::open(&stars, &links, dir.join(CARRY_FILE)).unwrap();
        let outcomes = apply(&m, &plan, &follow);
        assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?}");
        assert!(!dir.join(CARRY_FILE).exists(), "nothing is left to carry");
        let opens = |token: &str| links.opens(token);
        assert_eq!(opens(&beach), Some(("shared/Photos/beach.jpg".into(), "sam".into())), "a link follows its file, made by the same person");
        assert_eq!(opens(&notes), Some(("shared/notes (2).txt".into(), "owner".into())), "to the name it was given");
        assert_eq!(opens(&phone), Some(("user/owner/Backups/phone/phone.zip".into(), "owner".into())));
        assert_eq!(opens(&kept), Some(("People/sam/n.txt".into(), "sam".into())), "what stays keeps its link");
        assert_eq!(opens(&blank), None, "a link to what was removed ends");
        assert_eq!(crate::spaces::Spaces::open(dir.join("spaces.json")).unwrap().opens(&beach).map(|o| o.0).as_deref(), Some("shared/Photos/beach.jpg"), "kept on the disk");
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

    /// A vault and a storage root with the Owner's folder, for the migration's tests.
    fn migration_fixture(tag: &str) -> (PathBuf, PathBuf, PathBuf, crate::rules::Rules) {
        let dir = scratch(tag);
        let (vault, root) = (dir.join("vault"), dir.join("root"));
        std::fs::create_dir_all(vault.join(".castle")).unwrap();
        make_shared(&root).unwrap();
        make_person(&root, "owner").unwrap();
        let rules = crate::rules::Rules::open(None, &vault);
        (dir, vault, root, rules)
    }

    #[test]
    fn a_run_cut_short_carries_stars_and_links_at_the_next_and_a_stale_one_takes_nothing() {
        let (dir, vault, root, rules) = migration_fixture("carry");
        std::fs::create_dir_all(vault.join("Shared/Trip")).unwrap();
        std::fs::write(vault.join("Shared/Trip/a.jpg"), b"a").unwrap();
        std::fs::create_dir_all(root.join("shared/Photos")).unwrap();
        std::fs::write(root.join("shared/Photos/old.jpg"), b"someone else's").unwrap();
        std::fs::create_dir_all(vault.join("Shared/Photos")).unwrap();
        std::fs::write(vault.join("Shared/Photos/new.jpg"), b"n").unwrap();
        let m = Migration { vault: &vault, root: &root, owner: "owner", dated: "Old vault", rules: &rules };
        let stars = crate::stars::Stars::open(dir.join("stars.json"), Default::default(), crate::people::OWNER).unwrap();
        let links = crate::spaces::Spaces::open(dir.join("spaces.json")).unwrap();
        let trip = links.share("Shared/Trip/a.jpg", "sam", 0).unwrap();
        // A link to a file that was gone already: Photos merges into a folder that has a file of that name.
        let stale = links.share("Shared/Photos/old.jpg", "sam", 0).unwrap();
        stars.toggle("sam", crate::stars::Place::Vault, "Shared/Trip").unwrap();
        // The run noted the move, moved it, and stopped before carrying anything.
        let journal = dir.join(CARRY_FILE);
        {
            let follow = Follow::open(&stars, &links, journal.clone()).unwrap();
            let c = Carry { from: vault.join("Shared/Trip"), to: Some(root.join("shared/Trip")), whole: true };
            follow.note(&c).unwrap();
            // And one it noted but never got to: nothing of it moved.
            follow.note(&Carry { from: vault.join("Shared/Photos/new.jpg"), to: Some(root.join("shared/Photos/new.jpg")), whole: true }).unwrap();
            std::fs::rename(vault.join("Shared/Trip"), root.join("shared/Trip")).unwrap();
        }
        assert_eq!(links.opens(&trip).unwrap().0, "Shared/Trip/a.jpg", "not carried yet");
        // The next run finishes it first, then carries out its own plan.
        let follow = Follow::open(&stars, &links, journal.clone()).unwrap();
        assert!(follow.finish(&m).is_empty());
        assert_eq!(links.opens(&trip), Some(("shared/Trip/a.jpg".into(), "sam".into())));
        assert!(stars.mine("sam").vault.contains("shared/Trip"));
        assert!(!journal.exists(), "the one that never moved is let go of, untouched");
        let plan = m.plan();
        let outcomes = apply(&m, &plan, &follow);
        assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?} {:#?}", plan.iter().map(describe).collect::<Vec<_>>());
        assert_eq!(std::fs::read(root.join("shared/Photos/new.jpg")).unwrap(), b"n");
        assert_eq!(links.opens(&stale).unwrap().0, "Shared/Photos/old.jpg", "a stale link never opens what was there already");
        assert!(!journal.exists());
        // A journal that cannot be read stops the run, and is kept.
        std::fs::write(&journal, b"{ not json").unwrap();
        assert!(Follow::open(&stars, &links, journal.clone()).is_err());
        assert_eq!(std::fs::read(&journal).unwrap(), b"{ not json");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_plan_keeps_what_goes_through_a_link_gives_planned_names_once_and_reads_all_or_nothing() {
        let (dir, vault, root, rules) = migration_fixture("plan-safety");
        // Backups and backups (a vault on a drive that tells case apart) both go to the Owner's Backups.
        for top in ["Backups", "backups"] {
            std::fs::create_dir_all(vault.join(top).join("phone")).unwrap();
            std::fs::write(vault.join(top).join("phone/a.zip"), top.as_bytes()).unwrap();
        }
        std::fs::write(vault.join("notes.txt"), b"notes").unwrap();
        // A run before, the same day, already put a notes.txt in the dated folder.
        let dated = root.join("user/owner/Documents/Old vault");
        std::fs::create_dir_all(&dated).unwrap();
        std::fs::write(dated.join("notes.txt"), b"earlier").unwrap();
        let m = Migration { vault: &vault, root: &root, owner: "owner", dated: "Old vault", rules: &rules };
        let plan = m.plan();
        let lines: Vec<String> = plan.iter().map(describe).collect();
        let targets: Vec<&PathBuf> = plan.iter().filter_map(|s| if let Step::Move { to, .. } = s { Some(to) } else { None }).collect();
        let mut unique = targets.clone();
        unique.sort();
        unique.dedup();
        assert_eq!(targets.len(), unique.len(), "no two moves go to one place: {lines:#?}");
        assert!(plan.contains(&Step::Move { from: vault.join("notes.txt"), to: dated.join("notes (2).txt"), files: 1, bytes: 5 }), "{lines:#?}");
        let stars = crate::stars::Stars::open(dir.join("stars.json"), Default::default(), crate::people::OWNER).unwrap();
        let links = crate::spaces::Spaces::open(dir.join("spaces.json")).unwrap();
        let outcomes = apply(&m, &plan, &Follow::open(&stars, &links, dir.join(CARRY_FILE)).unwrap());
        if cfg!(windows) {
            // One folder on a drive that does not tell case apart: nothing to tell apart.
        } else {
            assert!(outcomes.iter().all(Result::is_ok), "{outcomes:?}");
            let mut got: Vec<Vec<u8>> = ["phone/a.zip", "phone (2)/a.zip"].iter().map(|p| std::fs::read(root.join("user/owner/Backups").join(p)).unwrap()).collect();
            got.sort();
            assert_eq!(got, [b"Backups".to_vec(), b"backups".to_vec()]);
        }
        assert_eq!(std::fs::read(dated.join("notes.txt")).unwrap(), b"earlier", "never written over");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_on_the_way_or_an_unreadable_folder_keeps_it_where_it_is() {
        use std::os::unix::fs::PermissionsExt;
        let (dir, vault, root, rules) = migration_fixture("plan-links");
        let elsewhere = dir.join("elsewhere");
        std::fs::create_dir_all(&elsewhere).unwrap();
        // The Owner's Backups is a link out of the root: nothing goes through it.
        std::fs::remove_dir(root.join("user/owner/Backups")).unwrap();
        std::os::unix::fs::symlink(&elsewhere, root.join("user/owner/Backups")).unwrap();
        std::fs::create_dir_all(vault.join("Backups")).unwrap();
        std::fs::write(vault.join("Backups/a.zip"), b"zip").unwrap();
        // Shared holds a folder that cannot be read.
        std::fs::create_dir_all(vault.join("Shared/locked")).unwrap();
        std::fs::write(vault.join("Shared/locked/x.txt"), b"x").unwrap();
        std::fs::write(vault.join("Shared/open.txt"), b"o").unwrap();
        std::fs::set_permissions(vault.join("Shared/locked"), std::fs::Permissions::from_mode(0o000)).unwrap();
        let unreadable = std::fs::read_dir(vault.join("Shared/locked")).is_err();
        let m = Migration { vault: &vault, root: &root, owner: "owner", dated: "Old vault", rules: &rules };
        let plan = m.plan();
        let lines: Vec<String> = plan.iter().map(describe).collect();
        assert!(plan.iter().any(|s| matches!(s, Step::Keep(p, why) if *p == vault.join("Backups") && why.contains("link"))), "{lines:#?}");
        if unreadable {
            assert!(plan.iter().any(|s| matches!(s, Step::Keep(p, _) if *p == vault.join("Shared/locked"))), "{lines:#?}");
            assert!(!plan.iter().any(|s| matches!(s, Step::Move { from, .. } | Step::Remove(from) if from.starts_with(vault.join("Shared/locked")))), "{lines:#?}");
        }
        let stars = crate::stars::Stars::open(dir.join("stars.json"), Default::default(), crate::people::OWNER).unwrap();
        let links = crate::spaces::Spaces::open(dir.join("spaces.json")).unwrap();
        let _ = apply(&m, &plan, &Follow::open(&stars, &links, dir.join(CARRY_FILE)).unwrap());
        std::fs::set_permissions(vault.join("Shared/locked"), std::fs::Permissions::from_mode(0o755)).unwrap();
        assert_eq!(std::fs::read(vault.join("Backups/a.zip")).unwrap(), b"zip", "kept where it is");
        assert!(std::fs::read_dir(&elsewhere).unwrap().next().is_none(), "nothing went through the link");
        if unreadable {
            assert_eq!(std::fs::read(vault.join("Shared/locked/x.txt")).unwrap(), b"x");
        }
        assert_eq!(std::fs::read(root.join("shared/open.txt")).unwrap(), b"o", "the rest moves");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_move_across_drives_keeps_what_was_written_after_the_read_back_and_never_takes_a_place_it_did_not_make() {
        let dir = scratch("exdev-late");
        std::fs::create_dir_all(dir.join("from/sub")).unwrap();
        std::fs::write(dir.join("from/sub/a.txt"), b"a").unwrap();
        // Written after the copy was read back, before the original went.
        let late = dir.join("from/sub/late.txt");
        let other_drive = |_: &Path, _: &Path| -> io::Result<()> { Err(io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 })) };
        let before = stamps(&dir.join("from")).unwrap();
        copy_tree(&dir.join("from"), &dir.join("to")).unwrap();
        same_tree(&dir.join("from"), &dir.join("to")).unwrap();
        std::fs::write(&late, b"late").unwrap();
        assert!(remove_copied(&dir.join("from"), &before).is_err());
        assert_eq!(std::fs::read(&late).unwrap(), b"late", "what came after is kept");
        // A file changed in place after the copy (same name, new bytes) is kept too.
        std::fs::create_dir_all(dir.join("f2")).unwrap();
        std::fs::write(dir.join("f2/b.txt"), b"one").unwrap();
        let before = stamps(&dir.join("f2")).unwrap();
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(dir.join("f2/b.txt"), b"two!").unwrap();
        assert!(remove_copied(&dir.join("f2"), &before).is_err());
        assert_eq!(std::fs::read(dir.join("f2/b.txt")).unwrap(), b"two!");
        // A place someone made between the check and the copy is never taken away.
        std::fs::write(dir.join("c.txt"), b"c").unwrap();
        std::fs::create_dir_all(dir.join("theirs")).unwrap();
        std::fs::write(dir.join("theirs/keep.txt"), b"theirs").unwrap();
        let mut made = false;
        assert!(copy_tree_made(&dir.join("c.txt"), &dir.join("theirs"), &mut made).is_err());
        assert!(!made, "it was there before");
        assert!(move_path_with(&dir.join("c.txt"), &dir.join("theirs"), other_drive).is_err());
        assert_eq!(std::fs::read(dir.join("theirs/keep.txt")).unwrap(), b"theirs");
        assert_eq!(std::fs::read(dir.join("c.txt")).unwrap(), b"c");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_storage_setting_that_cannot_be_read_is_never_taken_for_none_nor_written_over() {
        let dir = scratch("corrupt");
        let file = dir.join(STATE_FILE);
        for bad in [&b""[..], b"{ \"root\": ", b"[1, 2]", b"{\"folders\": 7}"] {
            std::fs::write(&file, bad).unwrap();
            assert!(Files::open(file.clone(), Some(dir.join("root"))).is_err(), "{:?}", String::from_utf8_lossy(bad));
            assert!(Files::load(file.clone(), None).is_err());
            assert_eq!(std::fs::read(&file).unwrap(), bad, "kept as it is");
        }
        // Not there at all: a first start.
        std::fs::remove_file(&file).unwrap();
        assert_eq!(Files::open(file.clone(), None).unwrap().root(), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn loading_writes_nothing_and_a_cut_short_move_whose_drive_is_away_stays_closed() {
        let dir = scratch("recover");
        let file = dir.join(STATE_FILE);
        let root = dir.join("root");
        std::fs::create_dir_all(&root).unwrap();
        // A move was copying to a drive that is not there now (its folder is gone too).
        let away = dir.join("unplugged/Castle");
        let files = Files::open(file.clone(), Some(root.clone())).unwrap();
        files.ensure_all(&[]).unwrap();
        files.set_target(&away).unwrap();
        let saved = std::fs::read(&file).unwrap();
        // Read only (a dry run, with the daemon running): nothing is written, the move is still running.
        let looked = Files::load(file.clone(), None).unwrap();
        assert_eq!(std::fs::read(&file).unwrap(), saved);
        assert!(looked.closed_copies().contains(&away));
        // Opened by the one that holds the vault: an old copy, closed when its drive is back.
        let opened = Files::open(file.clone(), None).unwrap();
        assert_eq!(opened.old(), vec![away.clone()]);
        assert!(Files::open(file.clone(), None).unwrap().closed_copies().contains(&away), "kept");
        // Not forgotten while its drive is away.
        assert!(opened.forget_old(&away).is_err());
        assert_eq!(opened.old(), vec![away.clone()]);
        // A move that ends without saying anything is left, when its drive went away meanwhile.
        let away2 = dir.join("gone-too/Castle");
        opened.set_target(&away2).unwrap();
        opened.end_target(None).unwrap();
        assert!(opened.old().contains(&away2));
        // And when what it made could not all be taken away.
        let there = dir.join("there");
        std::fs::create_dir_all(there.join(USER_DIR)).unwrap();
        opened.set_target(&there).unwrap();
        opened.end_target(None).unwrap();
        assert!(opened.old().contains(&there));
        // A target that is there and empty is let go of.
        let empty = dir.join("empty");
        std::fs::create_dir_all(&empty).unwrap();
        opened.set_target(&empty).unwrap();
        opened.end_target(None).unwrap();
        assert!(!opened.closed_copies().contains(&empty));
        // The mount table says the drive is away though its folder is there (Linux).
        let table = "22 1 8:1 / / rw - ext4 /dev/sda1 rw\n";
        assert!(may_hold_copies(Path::new("/srv/castle/drives/big/Castle"), Some(table)));
        assert!(!may_hold_copies(&dir.join("nowhere"), Some(table)));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn saving_the_layout_never_writes_back_an_older_setting_and_a_newcomer_never_gets_a_folder_that_is_there() {
        let dir = scratch("stale");
        let root = dir.join("root");
        let file = dir.join(STATE_FILE);
        let files = Files::open(file.clone(), Some(root.clone())).unwrap();
        // A folder no one has in the setting (from another box, or made by hand) is never handed over.
        std::fs::create_dir_all(root.join("user/sam/Documents")).unwrap();
        std::fs::write(root.join("user/sam/Documents/theirs.txt"), b"x").unwrap();
        files.ensure_all(&[("owner".into(), "Owner".into()), ("sam".into(), "Sam".into())]).unwrap();
        assert_eq!(files.folder_of("sam").as_deref(), Some("sam-2"));
        assert_eq!(files.would_assign("alex", "Sam").unwrap(), "sam-3", "a dry run picks as assign would");
        assert!(files.folder_of("alex").is_none(), "and keeps nothing");
        // A change made while the layout is saved is the one on the disk after.
        files.set_target(&dir.join("new")).unwrap();
        files.ensure_all(&[("owner".into(), "Owner".into())]).unwrap();
        assert!(Files::load(file.clone(), None).unwrap().closed_copies().contains(&dir.join("new")));
        // Saved side by side with other changes, the disk ends as the setting in use does.
        let files = std::sync::Arc::new(files);
        let saver = {
            let files = files.clone();
            std::thread::spawn(move || (0..200).for_each(|_| files.ensure_all(&[]).unwrap()))
        };
        for i in 0..200 {
            files.set_hidden("owner", "Games", i % 2 == 0).unwrap();
        }
        saver.join().unwrap();
        assert_eq!(Files::load(file, None).unwrap().hidden_of("owner"), files.hidden_of("owner"));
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

    #[test]
    fn first_root_layout_failure_leaves_no_active_root_and_retry_succeeds() {
        let dir = scratch("first-root-fail");
        let state = dir.join(STATE_FILE);
        let target = dir.join("Storage");
        std::fs::create_dir_all(&target).unwrap();
        // Put a regular file where `shared` must be a folder, forcing layout creation to fail.
        std::fs::write(target.join(SHARED_DIR), b"blocking file").unwrap();

        let files = Files::open(state.clone(), None).unwrap();
        let people = vec![("owner".to_string(), "Owner".to_string()), ("sam".to_string(), "Sam".to_string())];
        assert!(files.set_first_root(target.clone(), &people).is_err());
        assert!(files.root().is_none(), "failed setup must not leave the broken root active");
        assert!(Files::load(state.clone(), None).unwrap().root().is_none(), "failed setup must not persist the broken root");

        // Remove the blocker and retry with the exact same path: succeeds cleanly.
        std::fs::remove_file(target.join(SHARED_DIR)).unwrap();
        files.set_first_root(target.clone(), &people).unwrap();
        assert_eq!(files.root().as_deref(), Some(target.as_path()));
        assert!(files.is_ready());
        assert!(target.join(SHARED_DIR).join("Documents").is_dir());
        assert!(target.join(USER_DIR).join("sam").join("Documents").is_dir());
        assert_eq!(Files::load(state, None).unwrap().root().as_deref(), Some(target.as_path()));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn repair_root_completes_unfinished_layout_and_marks_ready() {
        let dir = scratch("repair-root");
        let state = dir.join(STATE_FILE);
        let target = dir.join("Storage");
        std::fs::create_dir_all(&target).unwrap();
        let files = Files::open(state.clone(), None).unwrap();
        files.set_root(target.clone(), None).unwrap();
        files.set_ready(false);
        let people = vec![("owner".to_string(), "Owner".to_string())];
        assert!(!files.is_ready());
        files.repair_root(&people).unwrap();
        assert!(files.is_ready());
        assert!(target.join(SHARED_DIR).join("Pictures").is_dir());
        assert!(target.join(USER_DIR).join("owner").join("Pictures").is_dir());
        let _ = std::fs::remove_dir_all(dir);
    }
}

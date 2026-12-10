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
use std::io;
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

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
}

/// The storage root and each person's folder in it.
pub struct Files {
    file: PathBuf,
    kept: RwLock<Kept>,
    /// A move is running: a second one waits until it ends.
    moving: Mutex<bool>,
}

impl Files {
    /// What is kept in `file`; `first` (from `--files` or CASTLE_FILES_DIR) is the root only
    /// while none is kept, and is kept once the box has made its folders (`ensure_all`).
    pub fn open(file: PathBuf, first: Option<PathBuf>) -> Self {
        let mut kept: Kept = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        if kept.root.is_none() {
            kept.root = first.filter(|p| p.is_absolute());
        }
        Self { file, kept: RwLock::new(kept), moving: Mutex::new(false) }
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
        kept.folders.insert(person.to_string(), folder.clone());
        self.save(&kept)?;
        Ok(folder)
    }

    /// `person`'s folder with its eight folders made, when a root is set. Answers its name.
    pub fn ensure_person(&self, person: &str, name: &str) -> Result<Option<String>, String> {
        let Some(root) = self.root() else { return Ok(None) };
        let folder = self.assign(person, name)?;
        make_person(&root, &folder)?;
        Ok(Some(folder))
    }

    /// The whole layout under the root: `shared/` and every person's folder, made where
    /// missing. Keeps the root (a first start's `--files` is kept from now on).
    pub fn ensure_all(&self, people: &[(String, String)]) -> Result<(), String> {
        let Some(root) = self.root() else { return Ok(()) };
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
        let mut kept = self.write();
        kept.root = Some(root.clone());
        kept.old.retain(|p| *p != root);
        if let Some(old) = old.filter(|o| *o != root) {
            if !kept.old.contains(&old) {
                kept.old.push(old);
            }
        }
        self.save(&kept)
    }

    /// Forgets an old copy (the Owner removed it, or keeps it as their own).
    pub fn forget_old(&self, path: &Path) -> Result<bool, String> {
        let mut kept = self.write();
        let before = kept.old.len();
        kept.old.retain(|p| p != path);
        let gone = kept.old.len() != before;
        if gone {
            self.save(&kept)?;
        }
        Ok(gone)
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

/// Which of the eight folders `person` sees at My Drive's top. All of them, for now: hiding
/// one per person is the place to add that.
pub fn visible_folders(_person: &str) -> Vec<&'static str> {
    FOLDERS.to_vec()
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
            if let Err(e) = copy_tree(from, to) {
                let _ = remove_any(to);
                return Err(e);
            }
            remove_any(from)
        }
        Err(e) => Err(e),
    }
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

/// What `migrate-old` does with one item at the vault's top (or in a person's folder).
#[derive(Debug, PartialEq)]
pub enum Step {
    /// Nothing in it but empty folders and empty files: removed.
    Remove(PathBuf),
    /// Has data: moved, under a dated folder, into a person's own folder.
    Move { from: PathBuf, to: PathBuf, files: u64, bytes: u64 },
    /// Left where it is, and why.
    Keep(PathBuf, String),
}

/// The Owner, for the migration: their folder's name under `user/`.
pub struct Owner<'a> {
    pub folder: &'a str,
}

/// Files and bytes under `path` (links not followed).
fn measure(path: &Path) -> (u64, u64) {
    let Ok(meta) = std::fs::symlink_metadata(path) else { return (0, 0) };
    if meta.file_type().is_symlink() {
        return (0, 0);
    }
    if !meta.is_dir() {
        return (1, meta.len());
    }
    let (mut files, mut bytes) = (0, 0);
    for entry in std::fs::read_dir(path).into_iter().flatten().flatten() {
        let (f, b) = measure(&entry.path());
        files += f;
        bytes += b;
    }
    (files, bytes)
}

/// The plan for the old vault's top. Hidden names (`.castle` above all) and links are never
/// looked at. `People/<id>`: a person whose Private space is encrypted keeps all of it there;
/// anyone else's plain files go into *their own* `user/<name>/<dated>` (never someone else's),
/// and an encrypted file found there stays. Everything else with data goes into the Owner's
/// `user/<owner>/<dated>/`, except a shared space the Owner is not a member of, which stays.
pub fn migration_plan(vault: &Path, root: &Path, dated: &str, owner: &Owner, people: &[(String, String, bool)], spaces_of_owner: &[String]) -> Vec<Step> {
    let mut steps = Vec::new();
    let into = |folder: &str| root.join(USER_DIR).join(folder).join(dated);
    let place = |from: PathBuf, to: PathBuf, steps: &mut Vec<Step>| {
        let (files, bytes) = measure(&from);
        if bytes == 0 {
            steps.push(Step::Remove(from));
        } else {
            steps.push(Step::Move { from, to, files, bytes });
        }
    };
    let mut entries: Vec<_> = std::fs::read_dir(vault).into_iter().flatten().flatten().collect();
    entries.sort_by_key(|e| e.file_name());
    for entry in entries {
        let name = entry.file_name().to_string_lossy().into_owned();
        let path = entry.path();
        if name.starts_with('.') || name == "lost+found" || std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            continue;
        }
        if name == crate::PEOPLE_DIR && path.is_dir() {
            let mut homes: Vec<_> = std::fs::read_dir(&path).into_iter().flatten().flatten().collect();
            homes.sort_by_key(|e| e.file_name());
            for home in homes {
                let id = home.file_name().to_string_lossy().into_owned();
                let person = people.iter().find(|(pid, _, _)| *pid == id);
                let Some((_, folder, sealed)) = person else {
                    steps.push(Step::Keep(home.path(), "no one on the box has this folder".into()));
                    continue;
                };
                if *sealed {
                    steps.push(Step::Keep(home.path(), "an encrypted Private space: it stays on the vault".into()));
                    continue;
                }
                let mut items: Vec<_> = std::fs::read_dir(home.path()).into_iter().flatten().flatten().collect();
                items.sort_by_key(|e| e.file_name());
                for item in items {
                    let item_name = item.file_name().to_string_lossy().into_owned();
                    if item_name.starts_with('.') || std::fs::symlink_metadata(item.path()).is_ok_and(|m| m.file_type().is_symlink()) {
                        continue;
                    }
                    if holds_sealed(&item.path()) {
                        steps.push(Step::Keep(item.path(), "holds encrypted files: it stays in the Private space".into()));
                        continue;
                    }
                    place(item.path(), into(folder).join(&item_name), &mut steps);
                }
            }
            continue;
        }
        if name == crate::SPACES_DIR && path.is_dir() {
            let mut spaces: Vec<_> = std::fs::read_dir(&path).into_iter().flatten().flatten().collect();
            spaces.sort_by_key(|e| e.file_name());
            for space in spaces {
                let id = space.file_name().to_string_lossy().into_owned();
                if id.starts_with('.') {
                    continue;
                }
                if measure(&space.path()).1 > 0 && !spaces_of_owner.iter().any(|s| s.eq_ignore_ascii_case(&id)) {
                    steps.push(Step::Keep(space.path(), "a shared space the Owner is not in: it stays for its members".into()));
                    continue;
                }
                place(space.path(), into(owner.folder).join(crate::SPACES_DIR).join(&id), &mut steps);
            }
            continue;
        }
        place(path, into(owner.folder).join(&name), &mut steps);
    }
    steps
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
        Step::Remove(p) => format!("remove  {}  (empty)", p.display()),
        Step::Move { from, to, files, bytes } => format!("move    {}  ->  {}  ({files} files, {})", from.display(), to.display(), plain_size(*bytes)),
        Step::Keep(p, why) => format!("keep    {}  ({why})", p.display()),
    }
}

/// Carries out the plan. Every step is tried; answers the lines that failed.
pub fn apply(steps: &[Step]) -> Vec<String> {
    let mut failed = Vec::new();
    for step in steps {
        let done = match step {
            Step::Remove(p) => remove_any(p),
            Step::Move { from, to, .. } => to.parent().map_or(Ok(()), std::fs::create_dir_all).and_then(|_| move_path(from, to)),
            Step::Keep(..) => Ok(()),
        };
        if let Err(e) = done {
            failed.push(format!("{}: {e}", describe(step)));
        }
    }
    failed
}

/// `castled storage migrate-old [--data VAULT] [--files ROOT] [--apply]`: the plan, printed;
/// carried out only with `--apply`. Answers the exit code.
pub fn run_migrate(vault: &Path, args: impl Iterator<Item = String>) -> i32 {
    let mut apply_it = false;
    let mut files_flag: Option<PathBuf> = None;
    let mut args = args;
    while let Some(arg) = args.next() {
        match arg.as_str() {
            "--apply" => apply_it = true,
            "--files" => files_flag = args.next().map(PathBuf::from),
            // --data is the daemon's own, read by `config` before this.
            "--data" => {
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
    if crate::drives::is_within(&root, vault) || crate::drives::is_within(vault, &root) {
        eprintln!("castled storage migrate-old: the storage root and the vault must not be inside each other");
        return 1;
    }
    let book = crate::people::People::open(meta.join("people.json"));
    let spaces = crate::spaces::Spaces::open(meta.join("spaces.json"));
    let mut people = Vec::new();
    for person in book.list() {
        let folder = match files.assign(&person.id, &person.name) {
            Ok(f) => f,
            Err(e) => {
                eprintln!("castled storage migrate-old: {e}");
                return 1;
            }
        };
        people.push((person.id.clone(), folder, person.sealed));
    }
    let owner_id = crate::people::OWNER;
    let owner_folder = match files.assign(owner_id, &book.get(owner_id).map(|p| p.name).unwrap_or_else(|| owner_id.into())) {
        Ok(f) => f,
        Err(e) => {
            eprintln!("castled storage migrate-old: {e}");
            return 1;
        }
    };
    if !people.iter().any(|(id, ..)| id == owner_id) {
        people.push((owner_id.to_string(), owner_folder.clone(), false));
    }
    let owner_spaces: Vec<String> = spaces.of(owner_id).into_iter().map(|s| s.id).collect();
    let dated = format!("Old vault {}", chrono::Local::now().format("%Y-%m-%d"));
    let steps = migration_plan(vault, &root, &dated, &Owner { folder: &owner_folder }, &people, &owner_spaces);
    println!("{} the old vault at {} into the storage root at {}:", if apply_it { "Moving" } else { "Dry run: what would move from" }, vault.display(), root.display());
    for step in &steps {
        println!("  {}", describe(step));
    }
    if steps.is_empty() {
        println!("  nothing to do");
    }
    if !apply_it {
        println!("Nothing was changed. Run again with --apply to do it.");
        return 0;
    }
    let failed = apply(&steps);
    for line in &failed {
        eprintln!("  failed: {line}");
    }
    if failed.is_empty() {
        println!("Done.");
        0
    } else {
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
    fn migrate_old_prints_a_plan_and_acts_only_when_asked() {
        let dir = scratch("migrate");
        let vault = dir.join("vault");
        let root = dir.join("root");
        for d in [".castle/trash", "People/owner/Documents", "People/sam/Notes", "People/mom", "Shared/Empty/Deeper", "Spaces/trip", "Spaces/theirs", "Backups"] {
            std::fs::create_dir_all(vault.join(d)).unwrap();
        }
        std::fs::create_dir_all(&root).unwrap();
        std::fs::write(vault.join(".castle/token"), b"secret").unwrap();
        std::fs::write(vault.join("People/owner/Documents/plan.txt"), b"plan").unwrap();
        std::fs::write(vault.join("People/sam/Notes/n.txt"), b"note").unwrap();
        std::fs::write(vault.join("People/mom/letter.txt"), b"sealed bytes").unwrap();
        std::fs::write(vault.join("Shared/Empty/blank.txt"), b"").unwrap();
        std::fs::write(vault.join("Spaces/trip/a.jpg"), b"jpg").unwrap();
        std::fs::write(vault.join("Spaces/theirs/b.jpg"), b"jpg").unwrap();
        std::fs::write(vault.join("Backups/phone.zip"), b"zip").unwrap();
        std::fs::write(vault.join("loose.txt"), b"").unwrap();
        let people = vec![("owner".to_string(), "owner".to_string(), false), ("sam".to_string(), "sam".to_string(), false), ("mom".to_string(), "mom".to_string(), true)];
        let owner = Owner { folder: "owner" };
        let plan = migration_plan(&vault, &root, "Old vault 2026-12-10", &owner, &people, &["trip".to_string()]);
        let lines: Vec<String> = plan.iter().map(describe).collect();
        let dated = root.join("user/owner/Old vault 2026-12-10");
        assert!(plan.contains(&Step::Move { from: vault.join("Backups"), to: dated.join("Backups"), files: 1, bytes: 3 }), "{lines:#?}");
        assert!(plan.contains(&Step::Remove(vault.join("Shared"))), "{lines:#?}");
        assert!(plan.contains(&Step::Remove(vault.join("loose.txt"))), "{lines:#?}");
        assert!(plan.iter().any(|s| matches!(s, Step::Keep(p, _) if *p == vault.join("People/mom"))), "an encrypted space stays: {lines:#?}");
        assert!(plan.iter().any(|s| matches!(s, Step::Keep(p, _) if *p == vault.join("Spaces/theirs"))), "{lines:#?}");
        // Sam's own plain files go to Sam's own folder, never the Owner's.
        assert!(plan.iter().any(|s| matches!(s, Step::Move { from, to, .. } if *from == vault.join("People/sam/Notes") && to.starts_with(root.join("user/sam")))), "{lines:#?}");
        assert!(!lines.iter().any(|l| l.contains(".castle")), "the box's own folder is never in the plan");
        // A dry run changes nothing.
        assert!(vault.join("Backups/phone.zip").exists() && !dated.exists());
        // Carried out.
        assert!(apply(&plan).is_empty());
        assert_eq!(std::fs::read(dated.join("Backups/phone.zip")).unwrap(), b"zip");
        assert_eq!(std::fs::read(dated.join("Spaces/trip/a.jpg")).unwrap(), b"jpg");
        assert_eq!(std::fs::read(root.join("user/owner/Old vault 2026-12-10/Documents/plan.txt")).unwrap(), b"plan");
        assert_eq!(std::fs::read(root.join("user/sam/Old vault 2026-12-10/Notes/n.txt")).unwrap(), b"note");
        assert!(!vault.join("Shared").exists() && !vault.join("loose.txt").exists() && !vault.join("Backups").exists());
        assert_eq!(std::fs::read(vault.join("People/mom/letter.txt")).unwrap(), b"sealed bytes");
        assert_eq!(std::fs::read(vault.join("Spaces/theirs/b.jpg")).unwrap(), b"jpg");
        assert_eq!(std::fs::read(vault.join(".castle/token")).unwrap(), b"secret");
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

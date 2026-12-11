//! Folder types: what may be done inside each folder.
//!
//! Every folder Castle shows has one of four types:
//!   * system: a folder the drive or its system keeps (a recycle bin, System Volume
//!     Information, found.000, LOST.DIR). View only, like sealed, and shown apart, grouped
//!     as System files, so nobody mistakes it for their own.
//!   * sealed: view only. Nothing in it can be added, changed, renamed, moved or removed.
//!   * add: new files and folders may be put in. What is there cannot be changed or removed.
//!   * open: everything is allowed.
//!
//! A folder has the type of the nearest folder above it that was given one, so naming one
//! folder covers everything inside it, and a folder deeper down can be given its own.
//!
//! The types come from a file the box is pointed at when it starts (--folder-types). Castle
//! only ever reads that file: there is no call that changes it, so a stolen token cannot
//! unseal a folder. On a Castle box the file belongs to the administrator and the daemon
//! cannot write to it; changing a type means being at the box.
//!
//! ```json
//! { "default": "sealed",
//!   "folders": [ { "path": "/srv/castle/drives/bigship", "type": "sealed" },
//!                { "path": "/srv/castle/drives/data/Open", "type": "open" } ] }
//! ```
//!
//! With no file, everything is open, as it was before folders had types. The vault is open
//! unless the file names it. A file that is named and cannot be read seals everything
//! outside the vault, so a typing mistake never unseals anything.
//!
//! The Owner can also mark any folder as a system folder from Castle, for everyone. Those
//! marks live in a file Castle writes (folder-marks.json in its private folder) and can only
//! make a folder stricter: a folder is the stricter of what the box's file and the marks say,
//! so taking a mark away never opens anything the box's file keeps closed.
//!
//! A folder that has a type of its own other than open (or holds one) cannot itself be renamed,
//! moved or removed, even from an open folder: types follow paths, so a move would unseal it
//! and a removal would take what it seals with it.
//!
//! A path is judged where it is written and where it really leads (through links), and the
//! stricter of the two wins: a link inside an open folder does not open what it points at.

use std::{
    path::{Path, PathBuf},
    sync::Mutex,
    time::{Duration, Instant, SystemTime},
};

use axum::http::StatusCode;
use serde::Deserialize;

use crate::{ApiError, ApiResult, drives::is_within};

/// How often the file is looked at again for a change.
const LOOK_AGAIN: Duration = Duration::from_secs(2);
const SEALED_SAYS: &str = "This folder is sealed: it can be viewed, and nothing in it can be changed.";
const SYSTEM_SAYS: &str = "These are system files the drive keeps: they can be viewed, and nothing in them can be changed.";
const KEPT_SAYS: &str = "This folder is sealed: it cannot be renamed, moved or removed.";
const ADD_ONLY_SAYS: &str = "This folder only takes new files: what is in it cannot be changed or removed.";

/// Ordered from the strictest: of two answers, the smaller is the one that holds.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    System,
    Sealed,
    Add,
    Open,
}

impl Kind {
    pub fn name(self) -> &'static str {
        match self {
            Self::System => "system",
            Self::Sealed => "sealed",
            Self::Add => "add",
            Self::Open => "open",
        }
    }

    /// May something new be put in a folder of this type?
    pub fn adds(self) -> bool {
        self == Self::Add || self == Self::Open
    }

    /// May what is in it be renamed, moved away or removed?
    pub fn changes(self) -> bool {
        self == Self::Open
    }
}

#[derive(Deserialize)]
struct FileEntry {
    path: PathBuf,
    #[serde(rename = "type")]
    kind: Kind,
}

#[derive(Deserialize)]
struct FileShape {
    #[serde(default = "open")]
    default: Kind,
    #[serde(default)]
    folders: Vec<FileEntry>,
}

fn open() -> Kind {
    Kind::Open
}

struct Table {
    default: Kind,
    folders: Vec<(PathBuf, Kind)>,
}

struct Loaded {
    table: Table,
    stamp: Option<SystemTime>,
    looked: Instant,
}

pub struct Rules {
    file: Option<PathBuf>,
    vault: PathBuf,
    loaded: Mutex<Loaded>,
    /// Folders the Owner marked as system from Castle, and the file they are kept in.
    marks: Mutex<Vec<PathBuf>>,
    marks_file: Option<PathBuf>,
}

#[derive(serde::Serialize, Deserialize, Default)]
struct MarksShape {
    #[serde(default)]
    system: Vec<PathBuf>,
}

impl Rules {
    /// `file` is the folder types file, if the box was given one; `vault` is always open
    /// unless the file says otherwise.
    pub fn open(file: Option<PathBuf>, vault: &Path) -> Self {
        let vault = crate::plain_path(&vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf()));
        let (table, stamp) = read(file.as_deref(), &vault);
        Self { file, vault, loaded: Mutex::new(Loaded { table, stamp, looked: Instant::now() }), marks: Mutex::new(Vec::new()), marks_file: None }
    }

    /// Keeps the Owner's system marks in `file` (read now if it is there).
    pub fn with_marks(mut self, file: PathBuf) -> Self {
        let shape: MarksShape = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        self.marks = Mutex::new(shape.system.iter().map(|p| crate::plain_path(p)).collect());
        self.marks_file = Some(file);
        self
    }

    fn marked(&self, path: &Path) -> bool {
        let marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        marks.iter().any(|m| is_within(path, m))
    }

    /// Is `folder` itself one the Owner marked (so the mark can be taken away)?
    pub fn is_marked(&self, folder: &Path) -> bool {
        let folder = crate::plain_path(folder);
        self.marks.lock().unwrap_or_else(|e| e.into_inner()).iter().any(|m| *m == folder)
    }

    /// Marks `folder` as a system folder for everyone, or takes the mark away. Taking it away
    /// only ends what the mark itself did: the box's own folder types still hold.
    pub fn mark_system(&self, folder: &Path, on: bool) -> ApiResult<()> {
        let Some(file) = self.marks_file.as_ref() else { return Err(refused("This box keeps no folder marks.")) };
        let folder = crate::plain_path(folder);
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        if on {
            if !marks.contains(&folder) {
                marks.push(folder);
            }
        } else {
            if !marks.contains(&folder) {
                return Err(refused("This folder is a system folder in the box's own folder types: that is changed at the box, not from Castle."));
            }
            marks.retain(|m| *m != folder);
        }
        save_marks(file, &marks)
    }

    /// After a move of the storage root from `from` to `to`: every mark inside `from` is made
    /// at the same place inside `to` too. The old marks stay (a mark only ever makes a folder
    /// stricter, and the old copy is kept). Answers how many were carried.
    pub fn carry_marks(&self, from: &Path, to: &Path) -> ApiResult<usize> {
        let Some(file) = self.marks_file.as_ref() else { return Ok(0) };
        let (from, to) = (crate::plain_path(from), crate::plain_path(to));
        let mut marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
        let carried: Vec<PathBuf> = marks.iter().filter_map(|m| m.strip_prefix(&from).ok().map(|rest| to.join(rest))).filter(|m| !marks.contains(m)).collect();
        if carried.is_empty() {
            return Ok(0);
        }
        let mut next = marks.clone();
        next.extend(carried.iter().cloned());
        save_marks(file, &next)?;
        *marks = next;
        Ok(carried.len())
    }

    /// The table, read again from the box's file when it changed (looked at every few
    /// seconds at most).
    fn fresh(&self) -> std::sync::MutexGuard<'_, Loaded> {
        let mut loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        if self.file.is_some() && loaded.looked.elapsed() > LOOK_AGAIN {
            loaded.looked = Instant::now();
            let stamp = self.file.as_deref().and_then(|f| std::fs::metadata(f).ok()).and_then(|m| m.modified().ok());
            if stamp != loaded.stamp {
                let (table, stamp) = read(self.file.as_deref(), &self.vault);
                loaded.table = table;
                loaded.stamp = stamp;
            }
        }
        loaded
    }

    /// A folder at or inside `path` that the box's own folder types give a type other than
    /// open. Castle cannot carry such a type anywhere (the file is the administrator's), so
    /// what it covers is not moved by Castle.
    pub fn typed_by_the_box_within(&self, path: &Path) -> Option<PathBuf> {
        let path = crate::plain_path(path);
        let loaded = self.fresh();
        loaded.table.folders.iter().find(|(folder, kind)| *kind != Kind::Open && is_within(folder, &path)).map(|(folder, _)| folder.clone())
    }

    /// The type of the folder at `path`: what may be done inside it.
    pub fn kind_of(&self, path: &Path) -> Kind {
        let loaded = self.fresh();
        let written = lookup(&loaded.table, path);
        let real = crate::host::Host::real(path);
        let kind = if real == path { written } else { written.min(lookup(&loaded.table, &real)) };
        drop(loaded);
        if self.marked(path) || (real != path && self.marked(&real)) { Kind::System } else { kind }
    }

    /// Refuses unless something new may be put in `folder`.
    pub fn may_add(&self, folder: &Path) -> ApiResult<()> {
        match self.kind_of(folder) {
            kind if kind.adds() => Ok(()),
            Kind::System => Err(refused(SYSTEM_SAYS)),
            _ => Err(refused(SEALED_SAYS)),
        }
    }

    /// Refuses unless `item` may be renamed, moved away or removed: that is up to the
    /// folder it is in.
    pub fn may_change(&self, item: &Path) -> ApiResult<()> {
        match self.kind_of(item.parent().unwrap_or(item)) {
            Kind::Open => {}
            Kind::Add => return Err(refused(ADD_ONLY_SAYS)),
            Kind::Sealed => return Err(refused(SEALED_SAYS)),
            Kind::System => return Err(refused(SYSTEM_SAYS)),
        }
        match self.kept_in(item) {
            Some(Kind::System) => Err(refused(SYSTEM_SAYS)),
            Some(_) => Err(refused(KEPT_SAYS)),
            None => Ok(()),
        }
    }

    /// The strictest type given to `item` itself or to a folder inside it, when that is not
    /// open: such a folder stays where it is.
    fn kept_in(&self, item: &Path) -> Option<Kind> {
        let real = crate::host::Host::real(item);
        {
            let marks = self.marks.lock().unwrap_or_else(|e| e.into_inner());
            if marks.iter().any(|m| is_within(m, item) || is_within(m, &real)) {
                return Some(Kind::System);
            }
        }
        let loaded = self.loaded.lock().unwrap_or_else(|e| e.into_inner());
        loaded
            .table
            .folders
            .iter()
            .filter(|(folder, kind)| *kind != Kind::Open && (is_within(folder, item) || is_within(folder, &real)))
            .map(|(_, kind)| *kind)
            .min()
    }
}

fn save_marks(file: &Path, marks: &[PathBuf]) -> ApiResult<()> {
    let text = serde_json::to_vec_pretty(&MarksShape { system: marks.to_vec() }).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e.to_string()))?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, file)).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, format!("the folder marks could not be kept: {e}")))
}

fn refused(msg: &str) -> ApiError {
    ApiError(StatusCode::FORBIDDEN, msg.into())
}

/// The nearest folder above `path` (or `path` itself) that has a type; else the default.
fn lookup(table: &Table, path: &Path) -> Kind {
    table
        .folders
        .iter()
        .filter(|(folder, _)| is_within(path, folder))
        .max_by_key(|(folder, _)| folder.components().count())
        .map_or(table.default, |(_, kind)| *kind)
}

fn read(file: Option<&Path>, vault: &Path) -> (Table, Option<SystemTime>) {
    let Some(file) = file else { return (Table { default: Kind::Open, folders: Vec::new() }, None) };
    let stamp = std::fs::metadata(file).ok().and_then(|m| m.modified().ok());
    let shape = std::fs::read(file).ok().and_then(|raw| serde_json::from_slice::<FileShape>(&raw).ok());
    let mut table = match shape {
        Some(shape) => Table { default: shape.default, folders: shape.folders.into_iter().map(|e| (crate::plain_path(&e.path), e.kind)).collect() },
        None => {
            eprintln!("[castled] the folder types file could not be read ({}): everything outside the vault is sealed until it can", file.display());
            Table { default: Kind::Sealed, folders: Vec::new() }
        }
    };
    if !table.folders.iter().any(|(folder, _)| folder == vault) {
        table.folders.push((vault.to_path_buf(), Kind::Open));
    }
    (table, stamp)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-rules-{}", crate::random_hex(6)));
        for sub in ["vault", "archive/open-part/deep", "archive/photos", "inbox", "elsewhere"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        dir.canonicalize().map(|d| crate::plain_path(&d)).unwrap()
    }

    fn write(dir: &Path, json: &serde_json::Value) -> PathBuf {
        let file = dir.join("folders.json");
        std::fs::write(&file, serde_json::to_vec(json).unwrap()).unwrap();
        file
    }

    #[test]
    fn with_no_file_everything_is_open() {
        let dir = scratch();
        let rules = Rules::open(None, &dir.join("vault"));
        assert_eq!(rules.kind_of(&dir.join("elsewhere")), Kind::Open);
        assert!(rules.may_change(&dir.join("elsewhere/a.txt")).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_folder_has_the_type_of_the_nearest_typed_folder_above_it() {
        let dir = scratch();
        let file = write(
            &dir,
            &serde_json::json!({ "default": "sealed", "folders": [
                { "path": dir.join("archive"), "type": "sealed" },
                { "path": dir.join("archive/open-part"), "type": "open" },
                { "path": dir.join("inbox"), "type": "add" },
            ] }),
        );
        let rules = Rules::open(Some(file), &dir.join("vault"));
        assert_eq!(rules.kind_of(&dir.join("archive")), Kind::Sealed);
        assert_eq!(rules.kind_of(&dir.join("archive/photos")), Kind::Sealed);
        assert_eq!(rules.kind_of(&dir.join("archive/open-part/deep")), Kind::Open, "a folder inside can have its own type");
        assert_eq!(rules.kind_of(&dir.join("inbox")), Kind::Add);
        assert_eq!(rules.kind_of(&dir.join("elsewhere")), Kind::Sealed, "the default");
        assert_eq!(rules.kind_of(&dir.join("vault/Documents")), Kind::Open, "the vault is open unless named");

        assert!(rules.may_add(&dir.join("archive/photos")).is_err());
        assert!(rules.may_change(&dir.join("archive/photos/a.jpg")).is_err());
        assert!(rules.may_add(&dir.join("inbox")).is_ok(), "an add-only folder takes new files");
        assert!(rules.may_change(&dir.join("inbox/new.jpg")).is_err(), "and lets nothing in it change");
        assert!(rules.may_change(&dir.join("archive/open-part/x.txt")).is_ok());
        assert!(rules.may_change(&dir.join("archive/open-part")).is_err(), "the open folder itself sits in a sealed one");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_file_that_cannot_be_read_seals_everything_but_the_vault() {
        let dir = scratch();
        let file = dir.join("folders.json");
        std::fs::write(&file, b"{ not json").unwrap();
        let rules = Rules::open(Some(file), &dir.join("vault"));
        assert_eq!(rules.kind_of(&dir.join("elsewhere")), Kind::Sealed);
        assert_eq!(rules.kind_of(&dir.join("vault")), Kind::Open);
        let missing = Rules::open(Some(dir.join("nothing-here.json")), &dir.join("vault"));
        assert_eq!(missing.kind_of(&dir.join("inbox")), Kind::Sealed);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[cfg(unix)]
    #[test]
    fn a_link_in_an_open_folder_does_not_open_what_it_leads_to() {
        let dir = scratch();
        let file = write(
            &dir,
            &serde_json::json!({ "default": "open", "folders": [ { "path": dir.join("archive"), "type": "sealed" } ] }),
        );
        std::os::unix::fs::symlink(dir.join("archive/photos"), dir.join("elsewhere/shortcut")).unwrap();
        let rules = Rules::open(Some(file), &dir.join("vault"));
        assert_eq!(rules.kind_of(&dir.join("elsewhere")), Kind::Open);
        assert_eq!(rules.kind_of(&dir.join("elsewhere/shortcut")), Kind::Sealed);
        assert!(rules.may_add(&dir.join("elsewhere/shortcut")).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_open_drive_keeps_its_sealed_and_system_folders_where_they_are() {
        let dir = scratch();
        for sub in ["drive/Music/old", "drive/$RECYCLE.BIN", "drive/Loose", "drive/Holder/Sealed"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        let drive = dir.join("drive");
        let file = write(
            &dir,
            &serde_json::json!({ "default": "sealed", "folders": [
                { "path": drive, "type": "open" },
                { "path": drive.join("Music"), "type": "sealed" },
                { "path": drive.join("Holder/Sealed"), "type": "sealed" },
                { "path": drive.join("$RECYCLE.BIN"), "type": "system" },
            ] }),
        );
        let rules = Rules::open(Some(file), &dir.join("vault"));
        assert_eq!(rules.kind_of(&drive.join("$RECYCLE.BIN")).name(), "system");
        assert!(rules.may_add(&drive).is_ok(), "the drive's top takes new folders");
        assert!(rules.may_change(&drive.join("Loose")).is_ok(), "an open folder at the top can be moved");
        assert!(rules.may_add(&drive.join("$RECYCLE.BIN")).is_err());
        assert!(rules.may_change(&drive.join("$RECYCLE.BIN")).unwrap_err().1.contains("system files"));
        assert!(rules.may_change(&drive.join("Music")).is_err(), "moving it would unseal it");
        assert!(rules.may_change(&drive.join("Music/old")).is_err());
        assert!(rules.may_change(&drive.join("Holder")).is_err(), "it holds a sealed folder");
        assert!(rules.may_change(&drive).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn marks_follow_a_moved_root_and_the_boxs_own_types_are_found_inside_a_folder() {
        let dir = scratch();
        let file = write(&dir, &serde_json::json!({ "default": "open", "folders": [{ "path": dir.join("archive/photos"), "type": "sealed" }] }));
        let rules = Rules::open(Some(file), &dir.join("vault")).with_marks(dir.join("folder-marks.json"));
        rules.mark_system(&dir.join("archive/open-part"), true).unwrap();
        assert_eq!(rules.carry_marks(&dir.join("archive"), &dir.join("elsewhere")).unwrap(), 1);
        assert_eq!(rules.kind_of(&dir.join("elsewhere/open-part/deep")), Kind::System);
        assert_eq!(rules.kind_of(&dir.join("archive/open-part")), Kind::System, "the old mark stays");
        assert_eq!(rules.carry_marks(&dir.join("archive"), &dir.join("elsewhere")).unwrap(), 0, "once");
        assert_eq!(rules.kind_of(&dir.join("inbox")), Kind::Open);
        assert_eq!(rules.typed_by_the_box_within(&dir.join("archive")), Some(dir.join("archive/photos")));
        assert_eq!(rules.typed_by_the_box_within(&dir.join("inbox")), None);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_owner_marks_a_folder_system_for_everyone_and_a_mark_never_opens_anything() {
        let dir = scratch();
        let file = write(&dir, &serde_json::json!({ "default": "open", "folders": [ { "path": dir.join("archive"), "type": "sealed" } ] }));
        let marks = dir.join("folder-marks.json");
        let rules = Rules::open(Some(file.clone()), &dir.join("vault")).with_marks(marks.clone());
        assert!(rules.mark_system(&dir.join("inbox"), true).is_ok());
        assert_eq!(rules.kind_of(&dir.join("inbox")), Kind::System);
        assert!(rules.may_change(&dir.join("inbox")).is_err(), "a marked folder stays where it is");
        assert!(rules.may_add(&dir.join("inbox")).is_err());
        let again = Rules::open(Some(file), &dir.join("vault")).with_marks(marks);
        assert_eq!(again.kind_of(&dir.join("inbox")), Kind::System, "the mark is kept");
        assert!(again.mark_system(&dir.join("archive"), false).is_err(), "the box's own types are not marks");
        assert!(again.mark_system(&dir.join("inbox"), false).is_ok());
        assert_eq!(again.kind_of(&dir.join("inbox")), Kind::Open);
        assert!(again.mark_system(&dir.join("archive"), true).is_ok());
        assert!(again.mark_system(&dir.join("archive"), false).is_ok());
        assert_eq!(again.kind_of(&dir.join("archive")), Kind::Sealed, "taking a mark away leaves the box's type");
        let _ = std::fs::remove_dir_all(dir);
    }
}

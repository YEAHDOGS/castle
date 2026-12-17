//! The rest of the computer: every drive and folder on the machine the box runs on, not
//! only the vault. Storage reaches it through the "../" tile at the top of My Drive.
//!
//! This is the whole computer, so it is on only when the box listens on this computer alone,
//! or was started with --host-files. What it keeps to:
//!   * A path is whole and plain ("C:\Users", "/home"). No "..", no device or network
//!     paths (\\.\, \\?\, \\server\share), no alternate streams ("a.txt:hidden").
//!   * Nothing inside the vault's own .castle folder: it holds the box token and the
//!     security record, which this must not be a way around.
//!   * A drive itself, and the folders that hold the vault, cannot be deleted, renamed or
//!     moved from here.
//!   * Delete sends things to the Recycle Bin (the bin on Linux); "delete forever" is its
//!     own call.
//!   * Every folder has a type (see rules.rs) that says whether things may be added to it
//!     and whether what is in it may be changed. A sealed folder is view only.
//!
//! Favourites are Castle's own note about a file, kept in the vault's private folder, so a
//! file in a sealed folder can be a favourite: nothing is written beside it.

use std::{
    collections::HashMap,
    io::ErrorKind,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime},
};

use axum::http::StatusCode;
use serde::Serialize;

use crate::{ApiError, ApiResult, drives::is_within, rules::Rules};

/// A listing stops here so one enormous folder cannot stall the box.
const MAX_LISTED: usize = 50_000;
const MAX_PATH_LEN: usize = 4096;
const MAX_NAME_LEN: usize = 255;
#[cfg(windows)]
const FILE_ATTRIBUTE_HIDDEN: u32 = 0x2;
#[cfg(windows)]
const FILE_ATTRIBUTE_SYSTEM: u32 = 0x4;

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct HostNode {
    /// The item's whole path, which is also how it is asked for again.
    pub id: String,
    pub name: String,
    pub kind: &'static str,
    /// The folder it is in; empty for a drive.
    pub parent_id: String,
    pub mime: String,
    pub size: u64,
    pub modified: u64,
    /// Hidden by the system (or, on Linux, a name starting with a dot).
    pub hidden: bool,
    /// A link to somewhere else (a symlink, or a Windows junction).
    pub link: bool,
    pub read_only: bool,
    /// A folder's type: sealed, add or open (rules.rs). On a file, the type of its folder.
    pub rule: &'static str,
    /// A favourite.
    pub starred: bool,
}

fn refused(msg: &str) -> ApiError {
    ApiError(StatusCode::FORBIDDEN, msg.into())
}

/// A path as the app sends it, checked and made plain. See the module notes for the rules.
pub fn parse(text: &str) -> ApiResult<PathBuf> {
    let text = text.trim();
    if text.is_empty() || text.len() > MAX_PATH_LEN || text.chars().any(char::is_control) {
        return Err(ApiError::bad("invalid path"));
    }
    #[cfg(windows)]
    {
        let text = text.replace('/', "\\");
        let bytes = text.as_bytes();
        let drive = bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':';
        if !drive || (bytes.len() > 2 && bytes[2] != b'\\') {
            return Err(ApiError::bad("a path on this computer starts with a drive, like C:\\"));
        }
        let mut path = format!("{}:\\", (bytes[0] as char).to_ascii_uppercase());
        let parts: Vec<&str> = text[2..].split('\\').filter(|p| !p.is_empty()).collect();
        for part in &parts {
            if *part == "." || *part == ".." || part.chars().any(|c| r#":*?"<>|"#.contains(c)) {
                return Err(ApiError::bad("invalid path"));
            }
        }
        path.push_str(&parts.join("\\"));
        Ok(PathBuf::from(path))
    }
    #[cfg(not(windows))]
    {
        if !text.starts_with('/') {
            return Err(ApiError::bad("a path on this computer starts with /"));
        }
        let parts: Vec<&str> = text.split('/').filter(|p| !p.is_empty()).collect();
        if parts.iter().any(|p| *p == "." || *p == "..") {
            return Err(ApiError::bad("invalid path"));
        }
        Ok(PathBuf::from(format!("/{}", parts.join("/"))))
    }
}

/// A name for something new on this computer. Looser than the vault's (a dot at the start
/// is fine here), but nothing that changes what folder it lands in.
pub fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NAME_LEN || name == "." || name == ".." {
        return false;
    }
    if name.chars().any(|c| c.is_control() || c == '/' || c == '\\') {
        return false;
    }
    if cfg!(windows) {
        if name.ends_with(' ') || name.ends_with('.') || name.chars().any(|c| r#":*?"<>|"#.contains(c)) {
            return false;
        }
        let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
        if crate::WINDOWS_RESERVED.contains(&stem.as_str()) {
            return false;
        }
    }
    true
}

pub fn text_of(path: &Path) -> String {
    crate::plain_path(path).to_string_lossy().to_string()
}

fn millis(t: SystemTime) -> u64 {
    crate::millis(t)
}

/// A drive or a mount point's top: there is nothing above it to put it in.
fn is_top(path: &Path) -> bool {
    path.parent().is_none()
}

fn hidden(name: &str, meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        let _ = name;
        meta.file_attributes() & (FILE_ATTRIBUTE_HIDDEN | FILE_ATTRIBUTE_SYSTEM) != 0 || name.starts_with('.')
    }
    #[cfg(not(windows))]
    {
        let _ = meta;
        name.starts_with('.')
    }
}

pub struct Host {
    /// The vault, and its private folder, as the system resolves them.
    vault: PathBuf,
    keep_out: PathBuf,
    /// The castle's state folder, when it is not the vault's own private one: the door's secret
    /// and Lock's part of the key are in it (door/pair.rs, lock.rs). As given and as it leads.
    state: Vec<PathBuf>,
    /// The vault's People folder: each person's private space, opened only through the
    /// vault's own calls, where the box knows who is asking. Never from here.
    people: PathBuf,
    /// One list of names per drive that has been searched (see `search`).
    names: Arc<Mutex<HashMap<PathBuf, Names>>>,
    rules: Arc<Rules>,
    /// The favourites, by whole path.
    /// The box's storage layout, when it has one: every person's folder and the box's secrets
    /// stay closed from here too (layout.rs, `is_private`).
    layout: Option<crate::layout::Layout>,
    /// Castle setup (setup.rs): when the rest of the computer is off, only these folders (by
    /// name), each as given and as its links really lead.
    allowed: Option<Vec<(String, PathBuf, PathBuf)>>,
    /// Castle setup: USB drives are off. `removable` is where they are, as last listed.
    usb_off: bool,
    removable: std::sync::RwLock<Vec<PathBuf>>,
    /// The storage root and the old roots a move left (storage.rs), as the system resolves
    /// them: everyone's `user/` folders and the root's trash open only from My Drive, where
    /// the box knows who is asking, never from here; the root and `shared/` stay put.
    roots: std::sync::RwLock<Vec<PathBuf>>,
}

/// A search looks through this many names at most; a drive with more is searched in part.
const MAX_NAMES: usize = 4_000_000;
/// A search answers with this many results at most, the best first.
const MAX_FOUND: usize = 300;
/// A list this old is made again, in the background, the next time its drive is searched.
const NAMES_LIFE: Duration = Duration::from_secs(6 * 60 * 60);

/// Every file and folder on one drive, by name, so a search does not walk the drive again.
/// It lives in memory only: nothing is written to the drive it describes.
struct Names {
    /// None while the first walk is still running.
    list: Option<Arc<Vec<Named>>>,
    made: Instant,
    walking: bool,
}

struct Named {
    /// The whole path, and the name in lower case to match against.
    path: PathBuf,
    name: String,
    folder: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Found {
    /// False while the drive's names are being read for the first time: ask again shortly.
    pub ready: bool,
    /// How many names the drive's list holds.
    pub names: usize,
    /// More matched than are shown.
    pub more: bool,
    pub results: Vec<HostNode>,
}

/// The top of the drive a path is on: on Linux the folder its filesystem is mounted at, on
/// Windows the drive letter. One list of names is kept per drive, whichever folder asks.
fn drive_of(path: &Path) -> PathBuf {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let Ok(dev) = std::fs::metadata(path).map(|m| m.dev()) else { return path.to_path_buf() };
        let mut top = path;
        while let Some(parent) = top.parent() {
            if std::fs::metadata(parent).map(|m| m.dev()).ok() != Some(dev) {
                break;
            }
            top = parent;
        }
        top.to_path_buf()
    }
    #[cfg(not(unix))]
    {
        path.ancestors().last().unwrap_or(path).to_path_buf()
    }
}

/// Whether this is in a hidden folder of Castle's own, on whatever drive: the vault's, or the
/// one Lock has on a big drive (lock.rs).
fn is_castles_own(path: &Path) -> bool {
    path.components().any(|part| part.as_os_str().eq_ignore_ascii_case(crate::META_DIR))
}

/// Reads every name on a drive, staying on it (another drive mounted inside is its own
/// search) and out of `keep_out`. Links are listed and not followed.
fn walk_names(top: &Path, keep_out: &Path) -> Vec<Named> {
    #[cfg(unix)]
    let dev = {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(top).map(|m| m.dev()).ok()
    };
    let mut out = Vec::new();
    let mut pending = vec![top.to_path_buf()];
    while let Some(dir) = pending.pop() {
        let Ok(entries) = std::fs::read_dir(&dir) else { continue };
        for entry in entries.flatten() {
            if out.len() >= MAX_NAMES {
                return out;
            }
            let Some(name) = entry.file_name().to_str().map(str::to_lowercase) else { continue };
            let path = entry.path();
            let Ok(kind) = entry.file_type() else { continue };
            if is_within(&path, keep_out) || name == crate::META_DIR {
                continue;
            }
            let folder = kind.is_dir();
            if folder {
                #[cfg(unix)]
                {
                    use std::os::unix::fs::MetadataExt;
                    if entry.metadata().map(|m| m.dev()).ok() != dev {
                        continue;
                    }
                }
                pending.push(path.clone());
            }
            out.push(Named { path, name, folder });
        }
    }
    out
}

/// How good a match is, lower first: folders before files, then a name that is the words,
/// then one that starts with them, then the shorter path.
fn rank(named: &Named, whole: &str) -> (u8, u8, usize) {
    let how = if named.name == whole {
        0
    } else if named.name.starts_with(whole) {
        1
    } else {
        2
    };
    (u8::from(!named.folder), how, named.path.as_os_str().len())
}

/// The names under `under` that hold every word of `words`, best first.
fn matching<'a>(list: &'a [Named], under: &Path, words: &[String]) -> Vec<&'a Named> {
    let whole = words.join(" ");
    let mut found: Vec<&Named> = list.iter().filter(|n| words.iter().all(|w| n.name.contains(w.as_str())) && is_within(&n.path, under)).collect();
    found.sort_by_key(|n| rank(n, &whole));
    found
}

impl Host {
    pub fn new(vault: &Path, rules: Arc<Rules>) -> Self {
        let vault = vault.canonicalize().unwrap_or_else(|_| vault.to_path_buf());
        let keep_out = crate::plain_path(&vault.join(crate::META_DIR));
        let people = crate::plain_path(&vault.join("People"));
        Self {
            keep_out,
            state: Vec::new(),
            people,
            vault: crate::plain_path(&vault),
            names: Arc::default(),
            rules,
            layout: None,
            allowed: None,
            usb_off: false,
            removable: std::sync::RwLock::default(),
            roots: Default::default(),
        }
    }

    /// Keeps the castle's state folder closed from here, as its own private folder is.
    pub fn with_state(mut self, state: &Path) -> Self {
        let plain = crate::plain_path(state);
        self.state = vec![Self::real(&plain), plain];
        self.state.dedup();
        self
    }

    fn is_state(&self, path: &Path) -> bool {
        self.state.iter().any(|closed| is_within(path, closed))
    }

    /// Castle setup (setup.rs): what this view may reach. `places` are (name, folder).
    pub fn with_setup(mut self, setup: &crate::setup::Setup) -> Self {
        self.usb_off = setup.usb == crate::setup::Usb::Off;
        if let Some(roots) = setup.allowed(&self.vault) {
            let named = |root: &PathBuf| {
                if *root == self.vault {
                    return "Castle".to_string();
                }
                let text = root.to_string_lossy();
                setup.places.iter().find(|p| p.path == text).map(|p| p.name.clone()).unwrap_or_else(|| root.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| text.to_string()))
            };
            self.allowed = Some(roots.iter().map(|root| (named(root), crate::plain_path(root), Self::real(root))).collect());
        }
        self
    }

    /// Where USB drives are now, from the latest list of drives.
    pub fn note_removable(&self, drives: &[crate::drives::Drive]) {
        if let Ok(mut removable) = self.removable.write() {
            *removable = drives.iter().filter(|d| d.removable).map(|d| PathBuf::from(&d.path)).collect();
        }
    }

    /// The drives this view shows under Castle setup: no USB drives when they are off, and only
    /// the chosen folders (each shown as a drive of its own) when the rest of the computer is.
    pub fn shown_drives(&self, drives: Vec<crate::drives::Drive>) -> Vec<crate::drives::Drive> {
        self.note_removable(&drives);
        let drives: Vec<_> = drives.into_iter().filter(|d| !(self.usb_off && d.removable)).collect();
        let Some(allowed) = &self.allowed else { return drives };
        allowed
            .iter()
            .filter_map(|(name, root, _)| {
                let on = drives.iter().filter(|d| is_within(root, Path::new(&d.path))).max_by_key(|d| d.path.len())?;
                let mut shown = on.clone();
                shown.path = text_of(root);
                shown.key = shown.path.clone();
                shown.name = name.clone();
                shown.label = name.clone();
                shown.vault = *root == self.vault;
                Some(shown)
            })
            .collect()
    }

    /// Keeps the private folders of the box's storage layout closed from this view as well.
    pub fn with_layout(mut self, layout: Option<crate::layout::Layout>) -> Self {
        self.layout = layout;
        self
    }

    /// The storage root first, then the old roots a move left.
    pub fn set_roots(&self, roots: Vec<PathBuf>) {
        let roots = roots.iter().map(|r| crate::plain_path(&r.canonicalize().unwrap_or_else(|_| r.clone()))).collect();
        *self.roots.write().unwrap_or_else(|e| e.into_inner()) = roots;
    }

    fn roots(&self) -> Vec<PathBuf> {
        self.roots.read().unwrap_or_else(|e| e.into_inner()).clone()
    }

    /// The vault's folder on this computer, so "../" from My Drive lands beside it.
    pub fn vault(&self) -> String {
        text_of(&self.vault)
    }

    /// Where a path really leads once links are followed: the path itself when it does not
    /// exist yet, under wherever its nearest existing folder leads.
    pub fn real(path: &Path) -> PathBuf {
        let mut rest = Vec::new();
        let mut at = path;
        loop {
            if let Ok(real) = at.canonicalize() {
                let mut out = crate::plain_path(&real);
                for part in rest.iter().rev() {
                    out.push(part);
                }
                return out;
            }
            match (at.parent(), at.file_name()) {
                (Some(parent), Some(name)) => {
                    rest.push(name.to_os_string());
                    at = parent;
                }
                _ => return path.to_path_buf(),
            }
        }
    }

    /// Refuses the vault's private folder, by its path or by any link leading into it.
    fn guard(&self, path: &Path) -> ApiResult<()> {
        if let Some(allowed) = &self.allowed {
            let real = Self::real(path);
            if !allowed.iter().any(|(_, root, real_root)| is_within(path, root) && (is_within(&real, real_root) || is_within(&real, root))) {
                return Err(refused("Castle setup keeps the rest of this computer closed."));
            }
        }
        if self.usb_off {
            let real = Self::real(path);
            let on_usb = self.removable.read().is_ok_and(|usb| usb.iter().any(|d| is_within(path, d) || is_within(&real, d)));
            if on_usb {
                return Err(refused("USB drives are off in Castle setup."));
            }
        }
        if is_within(path, &self.keep_out) || is_within(&Self::real(path), &self.keep_out) || is_castles_own(path) || is_castles_own(&Self::real(path)) || self.is_state(path) || self.is_state(&Self::real(path)) {
            return Err(refused("Castle's own private folder cannot be opened from here."));
        }
        if is_within(path, &self.people) || is_within(&Self::real(path), &self.people) {
            return Err(refused("People's own spaces open only from My Drive, by the person whose they are."));
        }
        if self.layout.as_ref().is_some_and(|l| l.is_private(path)) {
            return Err(refused("People's own folders and the box's own secrets cannot be opened from here."));
        }
        let real = Self::real(path);
        for root in self.roots() {
            for closed in [root.join(crate::storage::USER_DIR), root.join(crate::storage::TRASH_DIR)] {
                if is_within(path, &closed) || is_within(&real, &closed) {
                    return Err(refused("Everyone's own folders open only from My Drive, by the person whose they are."));
                }
            }
        }
        Ok(())
    }

    /// Whether `path` holds a folder `guard` keeps closed: copied whole, it would carry it
    /// somewhere open.
    fn holds_closed(&self, path: &Path) -> bool {
        let real = Self::real(path);
        let mut closed = vec![self.keep_out.clone(), self.people.clone()];
        closed.extend(self.state.iter().cloned());
        for root in self.roots() {
            closed.push(root.join(crate::storage::USER_DIR));
            closed.push(root.join(crate::storage::TRASH_DIR));
        }
        // Lock on a big drive (lock.rs): at its top, so only the drive itself holds it.
        path.join(crate::META_DIR).join("lock").is_dir() || closed.iter().any(|c| is_within(c, path) || is_within(c, &real) || is_within(&Self::real(c), &real)) || self.layout.as_ref().is_some_and(|l| l.holds_private(path))
    }

    /// A destructive operation must not cross or remove an actual mount, including
    /// bind mounts and drives mounted inside a selected folder.
    pub(crate) fn guard_mounts(path: &Path) -> ApiResult<()> {
        if is_top(path) {
            return Err(refused("A drive itself cannot be deleted, renamed or moved."));
        }
        #[cfg(target_os = "linux")]
        {
            let real = Self::real(path);
            let table = std::fs::read_to_string("/proc/self/mountinfo")?;
            let holds_mount = table.lines().filter_map(|line| line.split(' ').nth(4))
                .any(|field| Path::new(&crate::storage::unescape(field)).starts_with(&real));
            if holds_mount {
                return Err(refused("This folder is or contains a mounted drive."));
            }
        }
        Ok(())
    }

    /// For delete, rename and move: refuses a drive itself and the folders the vault is in.
    /// `forever`: a delete that leaves nothing behind (an old storage root may go that way, never
    /// renamed, moved or sent to a bin, where everyone's folders in it would open to anyone).
    fn guard_structure(&self, path: &Path, forever: bool) -> ApiResult<()> {
        self.guard(path)?;
        Self::guard_mounts(path)?;
        if is_within(&self.vault, path) || is_within(&self.vault, &Self::real(path)) {
            return Err(refused("The Castle vault is in this folder, so it stays where it is."));
        }
        // The storage root in use, what holds it, and its shared folders stay where they are.
        if let Some(root) = self.roots().into_iter().next() {
            let real = Self::real(path);
            let shared = root.join(crate::storage::SHARED_DIR);
            let kept = |p: &Path| is_within(&root, p) || p == shared || (p.parent() == Some(shared.as_path()) && p.file_name().is_some_and(|n| crate::storage::FOLDERS.iter().any(|f| n == *f)));
            if kept(path) || kept(&real) {
                return Err(refused("Everyone's files live here, so it stays where it is."));
            }
        }
        if !forever {
            let real = Self::real(path);
            if self.roots().iter().skip(1).any(|old| is_within(old, path) || is_within(old, &real)) {
                return Err(refused("An old copy of everyone's files holds their own folders: it is only ever deleted forever, never moved, renamed or sent to a bin."));
            }
        }
        Ok(())
    }

    /// `around` is the type of the folder the item is in, when the caller has it already
    /// (a listing asks once for the whole folder).
    fn node(&self, path: &Path, meta: &std::fs::Metadata, around: Option<crate::rules::Kind>) -> HostNode {
        let link = meta.file_type().is_symlink();
        // A link shows as what it leads to; a broken one as an empty file.
        let target = if link { std::fs::metadata(path).ok() } else { None };
        let shown = target.as_ref().unwrap_or(meta);
        let is_dir = shown.is_dir();
        let name = match path.file_name() {
            Some(name) => name.to_string_lossy().to_string(),
            None => text_of(path).trim_end_matches(['\\', '/']).to_string(),
        };
        let name = if name.is_empty() { "/".to_string() } else { name };
        let rule = if is_dir { self.rules.kind_of(path) } else { around.unwrap_or_else(|| self.rules.kind_of(path.parent().unwrap_or(path))) };
        let id = text_of(path);
        HostNode {
            // Each person's own: the handler marks the asker's (main.rs, stars.rs).
            starred: false,
            rule: rule.name(),
            id,
            kind: if is_dir { "folder" } else { "file" },
            parent_id: path.parent().map(text_of).unwrap_or_default(),
            mime: if is_dir { String::new() } else { crate::mime_of(path) },
            size: if is_dir { 0 } else { shown.len() },
            modified: shown.modified().map(millis).unwrap_or(0),
            hidden: hidden(&name, meta),
            link,
            read_only: shown.permissions().readonly(),
            name,
        }
    }

    pub fn stat(&self, path: &Path) -> ApiResult<HostNode> {
        self.guard(path)?;
        Ok(self.node(path, &std::fs::symlink_metadata(path)?, None))
    }

    /// The type of a folder: what may be done inside it.
    pub fn rule(&self, folder: &Path) -> ApiResult<crate::rules::Kind> {
        self.guard(folder)?;
        Ok(self.rules.kind_of(folder))
    }

    /// What a copy needs checked before it starts: each item may be read, the folder may be
    /// added to, and no folder is being copied into itself.
    pub fn copy_plan(&self, items: &[PathBuf], target: &Path) -> ApiResult<()> {
        self.guard(target)?;
        if !std::fs::metadata(target)?.is_dir() {
            return Err(ApiError::not_found());
        }
        self.rules.may_add(target)?;
        if items.is_empty() {
            return Err(ApiError::bad("nothing to copy"));
        }
        for item in items {
            self.guard(item)?;
            if self.holds_closed(item) {
                return Err(refused("This holds folders that stay closed here (everyone's own, or Castle's): copy what is inside it instead."));
            }
            std::fs::symlink_metadata(item)?;
            if is_within(target, item) || is_within(&Self::real(target), &Self::real(item)) {
                return Err(ApiError::bad("a folder cannot be copied into itself"));
            }
        }
        Ok(())
    }

    /// Whether a file or folder may leave its place for good (into Lock): where it really is.
    pub fn may_leave(&self, path: &Path) -> ApiResult<PathBuf> {
        self.guard_structure(path, false)?;
        if self.holds_closed(path) {
            return Err(refused("That holds a private folder of Castle's, so it stays where it is."));
        }
        if std::fs::symlink_metadata(path)?.is_symlink() {
            return Err(refused("That is a link, not the folder itself."));
        }
        Ok(crate::plain_path(&Self::real(path)))
    }

    /// What is in a folder. An entry the system will not describe is left out, not fatal.
    pub fn list(&self, path: &Path) -> ApiResult<Vec<HostNode>> {
        self.guard(path)?;
        let around = Some(self.rules.kind_of(path));
        let mut out = Vec::new();
        for entry in std::fs::read_dir(path)?.flatten() {
            if out.len() >= MAX_LISTED {
                break;
            }
            let child = entry.path();
            if entry.file_name().to_str().is_none() || is_castles_own(&child) || self.is_state(&child) || self.is_state(&Self::real(&child)) || is_within(&child, &self.keep_out) || is_within(&Self::real(&child), &self.keep_out) {
                continue;
            }
            let Ok(meta) = entry.metadata() else { continue };
            out.push(self.node(&child, &meta, around));
        }
        Ok(out)
    }

    /// Finds files and folders under `under` whose names hold every word of `query`, on
    /// the whole drive that folder is on, however deep.
    ///
    /// The first search of a drive reads all its names, which takes a while on a large one,
    /// so it answers at once with `ready: false` and reads in the background; later searches
    /// answer from memory. A list older than `NAMES_LIFE` is read again the same way while
    /// the old one keeps answering.
    pub fn search(&self, under: &Path, query: &str) -> ApiResult<Found> {
        self.guard(under)?;
        if !std::fs::metadata(under)?.is_dir() {
            return Err(ApiError::not_found());
        }
        let words: Vec<String> = query.to_lowercase().split_whitespace().map(str::to_string).collect();
        let drive = drive_of(under);
        let list = {
            let mut all = self.names.lock().map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "search is unavailable".into()))?;
            let entry = all.entry(drive.clone()).or_insert(Names { list: None, made: Instant::now(), walking: false });
            let stale = entry.list.is_none() || entry.made.elapsed() > NAMES_LIFE;
            if stale && !entry.walking {
                entry.walking = true;
                let (names, keep_out, top) = (self.names.clone(), self.keep_out.clone(), drive.clone());
                std::thread::spawn(move || {
                    let list = Arc::new(walk_names(&top, &keep_out));
                    if let Ok(mut all) = names.lock() {
                        all.insert(top, Names { list: Some(list), made: Instant::now(), walking: false });
                    }
                });
            }
            entry.list.clone()
        };
        let Some(list) = list else { return Ok(Found { ready: false, names: 0, more: false, results: Vec::new() }) };
        if words.is_empty() {
            return Ok(Found { ready: true, names: list.len(), more: false, results: Vec::new() });
        }
        let found = matching(&list, under, &words);
        let found: Vec<_> = found.into_iter().filter(|n| self.guard(&n.path).is_ok()).collect();
        let results = found.iter().take(MAX_FOUND).filter_map(|n| std::fs::symlink_metadata(&n.path).ok().map(|meta| self.node(&n.path, &meta, None))).collect();
        Ok(Found { ready: true, names: list.len(), more: found.len() > MAX_FOUND, results })
    }

    /// Finds text files under `under` that hold every word of `query` (see inside.rs). The
    /// folders are walked as the search goes, so a limit that stops the reading stops the
    /// walk too. Links are not followed, and Castle's own and people's folders are left out.
    /// Only reads: nothing on the drive is changed.
    pub fn search_text(&self, under: &Path, query: &str) -> ApiResult<crate::inside::Answer> {
        self.guard(under)?;
        if !std::fs::metadata(under)?.is_dir() {
            return Err(ApiError::not_found());
        }
        let words = crate::inside::words(query);
        if words.is_empty() {
            return Err(ApiError::bad("give a word of two letters or more"));
        }
        let mut pending = vec![under.to_path_buf()];
        let mut files: Vec<crate::inside::Candidate> = Vec::new();
        let candidates = std::iter::from_fn(move || {
            loop {
                if let Some(next) = files.pop() {
                    return Some(next);
                }
                let dir = pending.pop()?;
                let Ok(entries) = std::fs::read_dir(&dir) else { continue };
                let mut found = Vec::new();
                for entry in entries.flatten() {
                    let path = entry.path();
                    let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
                    let Ok(kind) = entry.file_type() else { continue };
                    if kind.is_symlink() || self.guard(&path).is_err() {
                        continue;
                    }
                    if kind.is_dir() {
                        pending.push(path);
                    } else if kind.is_file() {
                        let Ok(meta) = entry.metadata() else { continue };
                        found.push(crate::inside::Candidate { path: text_of(&path), name, size: meta.len(), modified: meta.modified().map(millis).unwrap_or(0) });
                    }
                }
                // Files come out in name order, folder by folder.
                found.sort_by(|a, b| b.name.cmp(&a.name));
                files = found;
            }
        });
        Ok(crate::inside::search(candidates, &words, |c| crate::inside::read_capped(std::fs::File::open(&c.path)?)))
    }

    /// A file to send, after the checks. Links are followed: it is the user's own computer.
    pub fn readable_file(&self, path: &Path) -> ApiResult<PathBuf> {
        self.guard(path)?;
        if !std::fs::metadata(path)?.is_file() {
            return Err(ApiError::not_found());
        }
        Ok(path.to_path_buf())
    }

    /// The folder something new goes into, after the checks.
    pub fn folder_for_new(&self, parent: &Path, name: &str) -> ApiResult<PathBuf> {
        if !valid_name(name) {
            return Err(ApiError::bad("invalid name"));
        }
        self.guard(&parent.join(name))?;
        if !std::fs::metadata(parent)?.is_dir() {
            return Err(ApiError::not_found());
        }
        self.rules.may_add(parent)?;
        Ok(parent.to_path_buf())
    }

    pub fn mkdir(&self, parent: &Path, name: &str) -> ApiResult<HostNode> {
        let dir = self.folder_for_new(parent, name)?;
        let name = crate::free_name(&dir, name);
        std::fs::create_dir(dir.join(&name))?;
        self.stat(&dir.join(name))
    }

    pub fn rename(&self, path: &Path, name: &str) -> ApiResult<HostNode> {
        if !valid_name(name) {
            return Err(ApiError::bad("invalid name"));
        }
        self.guard_structure(path, false)?;
        self.rules.may_change(path)?;
        std::fs::symlink_metadata(path)?;
        let parent = path.parent().ok_or_else(|| ApiError::bad("invalid path"))?;
        let dst = parent.join(name);
        self.guard(&dst)?;
        let old = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_default();
        if old == name {
            return self.stat(path);
        }
        // Windows names ignore case, so "a.txt" to "A.txt" finds itself already there.
        let case_only = cfg!(windows) && old.eq_ignore_ascii_case(name);
        if !case_only && std::fs::symlink_metadata(&dst).is_ok() {
            return Err(ApiError::conflict("that name is already taken"));
        }
        std::fs::rename(path, &dst)?;
        self.stat(&dst)
    }

    /// Moves an item into another folder, on the same drive or another one.
    pub fn move_to(&self, path: &Path, target: &Path) -> ApiResult<HostNode> {
        self.move_to_with(path, target, |a, b| std::fs::rename(a, b))
    }

    fn move_to_with(&self, path: &Path, target: &Path, rename: impl Fn(&Path, &Path) -> std::io::Result<()>) -> ApiResult<HostNode> {
        self.move_to_impl(path, target, |from, dst| crate::storage::move_path_with(from, dst, rename))
    }

    fn move_to_impl(&self, path: &Path, target: &Path, mover: impl FnOnce(&Path, &Path) -> std::io::Result<()>) -> ApiResult<HostNode> {
        self.guard_structure(path, false)?;
        self.guard(target)?;
        self.rules.may_change(path)?;
        if !std::fs::metadata(target)?.is_dir() {
            return Err(ApiError::not_found());
        }
        self.rules.may_add(target)?;
        if is_within(target, path) {
            return Err(ApiError::bad("a folder cannot be moved into itself"));
        }
        let name = path.file_name().ok_or_else(|| ApiError::bad("invalid path"))?;
        let dst = target.join(name);
        if std::fs::symlink_metadata(&dst).is_ok() {
            return Err(ApiError::conflict("that name is already taken"));
        }
        mover(path, &dst).map_err(|e| match e.kind() {
            ErrorKind::Other => ApiError::conflict(&e.to_string()),
            _ => e.into(),
        })?;
        self.stat(&dst)
    }

    /// To the Recycle Bin, from where it can be put back with the system's own tools.
    pub fn recycle(&self, path: &Path) -> ApiResult<()> {
        self.guard_structure(path, false)?;
        self.rules.may_change(path)?;
        std::fs::symlink_metadata(path)?;
        trash::delete(path).map_err(|e| {
            eprintln!("[castled] recycle failed: {e}");
            ApiError::conflict("This could not go to the Recycle Bin. It may be in use, or on a drive with no bin; use Delete forever.")
        })
    }

    pub fn delete(&self, path: &Path, owner: bool) -> ApiResult<()> {
        let roots = self.roots();
        let real = Self::real(path);
        // A retired root may be the mount itself. Its two protected containers
        // can be discarded individually without granting anyone read access.
        let retired_container = roots.iter().skip(1).any(|old|
            [crate::storage::USER_DIR, crate::storage::TRASH_DIR].iter().any(|name| old.join(name) == real));
        if retired_container {
            if !owner || roots.first().is_some_and(|active| is_within(active, &real) || is_within(&real, active))
                || is_within(&self.vault, &real) || is_within(&real, &self.vault) || path.is_symlink() {
                return Err(refused("Only the Owner can discard a retired storage folder."));
            }
            Self::guard_mounts(path)?;
        } else {
            if roots.iter().skip(1).any(|old| is_within(old, &real) && (!owner || old != &real)) {
                return Err(refused("Select the old storage folder itself as the Owner to delete it."));
            }
            self.guard_structure(path, true)?;
        }
        self.rules.may_change(path)?;
        remove(path)?;
        Ok(())
    }
}

/// Removes a file, a folder and everything in it, or a link (never what the link leads to).
fn remove(path: &Path) -> std::io::Result<()> {
    let meta = std::fs::symlink_metadata(path)?;
    if meta.file_type().is_symlink() {
        // A link to a folder is removed as a folder on Windows, as a file elsewhere.
        if cfg!(windows) && std::fs::metadata(path).is_ok_and(|m| m.is_dir()) {
            std::fs::remove_dir(path)
        } else {
            std::fs::remove_file(path)
        }
    } else if meta.is_dir() {
        std::fs::remove_dir_all(path)
    } else {
        std::fs::remove_file(path)
    }
}

/// True when the path has nothing like "..", so two spellings cannot mean different places.
#[cfg(test)]
fn is_plain(path: &Path) -> bool {
    use std::path::Component;
    path.components().all(|c| !matches!(c, Component::ParentDir | Component::CurDir))
}

#[cfg(test)]
mod tests {
    #[test]
    fn a_search_finds_names_anywhere_under_a_folder_and_puts_folders_first() {
        let top = std::env::temp_dir().join(format!("castle-search-{}", crate::random_hex(6)));
        std::fs::create_dir_all(top.join("vault")).unwrap();
        std::fs::create_dir_all(top.join("Projects/2024/Holiday Tracy")).unwrap();
        std::fs::create_dir_all(top.join("Games")).unwrap();
        std::fs::write(top.join("Projects/2024/Holiday Tracy/tracy at the beach.jpg"), b"x").unwrap();
        std::fs::write(top.join("Games/Dick Tracy (USA).zip"), b"x").unwrap();
        std::fs::write(top.join("Games/other.zip"), b"x").unwrap();
        let top = top.canonicalize().unwrap();
        let list = super::walk_names(&top, &top.join("vault/.castle"));

        let words = |q: &str| q.split_whitespace().map(str::to_string).collect::<Vec<_>>();
        let names = |under: &std::path::Path, q: &str| super::matching(&list, under, &words(q)).iter().map(|n| n.name.clone()).collect::<Vec<_>>();
        assert_eq!(names(&top, "tracy"), ["holiday tracy", "tracy at the beach.jpg", "dick tracy (usa).zip"]);
        assert_eq!(names(&top, "tracy beach"), ["tracy at the beach.jpg"], "every word has to be in the name");
        assert_eq!(names(&top.join("Games"), "tracy"), ["dick tracy (usa).zip"], "only under the folder asked for");
        assert!(names(&top, "nothing like this").is_empty());
        std::fs::remove_dir_all(&top).unwrap();
    }

    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-host-{}", crate::random_hex(6)));
        std::fs::create_dir_all(dir.join("vault").join(crate::META_DIR)).unwrap();
        std::fs::write(dir.join("vault").join(crate::META_DIR).join("token"), b"secret").unwrap();
        dir
    }

    /// A host with no folder types file: everything is open.
    fn host_at(dir: &Path) -> Host {
        Host::new(&dir.join("vault"), Arc::new(Rules::open(None, &dir.join("vault"))))
    }

    /// The state folder (the door's secret, Lock's part of the key) is closed like the vault's
    /// own private folder: not listed, read, searched, or carried off inside what holds it.
    #[test]
    fn the_state_folder_is_closed() {
        let dir = scratch().canonicalize().map(|d| crate::plain_path(&d)).unwrap();
        std::fs::create_dir_all(dir.join("var/state")).unwrap();
        std::fs::write(dir.join("var/state/lock.key"), "secret words").unwrap();
        std::fs::write(dir.join("var/notes.txt"), "plain words").unwrap();
        let open = host_at(&dir);
        assert!(open.readable_file(&dir.join("var/state/lock.key")).is_ok(), "without it, nothing says so");
        let host = host_at(&dir).with_state(&dir.join("var/state"));
        assert!(host.readable_file(&dir.join("var/state/lock.key")).is_err());
        assert!(host.stat(&dir.join("var/state")).is_err() && host.list(&dir.join("var/state")).is_err());
        let names: Vec<String> = host.list(&dir.join("var")).unwrap().into_iter().map(|n| n.name).collect();
        assert_eq!(names, ["notes.txt"]);
        assert!(host.holds_closed(&dir.join("var")) && !host.holds_closed(&dir.join("vault/x")));
        assert!(host.search_text(&dir.join("var"), "secret").unwrap().results.is_empty());
        assert_eq!(host.search_text(&dir.join("var"), "plain").unwrap().results.len(), 1);
        let _ = std::fs::remove_dir_all(&dir);
    }

    /// Castle setup with the rest of the computer off: the vault and the chosen folders open,
    /// nothing else does, a link out of a chosen folder included.
    #[test]
    fn castle_setup_keeps_the_rest_of_the_computer_closed() {
        let dir = scratch().canonicalize().map(|d| crate::plain_path(&d)).unwrap();
        std::fs::create_dir_all(dir.join("films")).unwrap();
        std::fs::create_dir_all(dir.join("private")).unwrap();
        std::fs::write(dir.join("private/diary.txt"), "no").unwrap();
        std::fs::write(dir.join("films/a.mkv"), "film").unwrap();
        let setup = crate::setup::Setup {
            places: vec![crate::setup::Place { name: "Films".into(), path: dir.join("films").to_string_lossy().into(), default: false }],
            ..crate::setup::Setup::recommended(false)
        };
        let host = host_at(&dir).with_setup(&setup);
        assert!(host.stat(&dir.join("films/a.mkv")).is_ok());
        assert!(host.list(&dir.join("films")).is_ok());
        assert!(host.stat(&dir.join("vault")).is_ok());
        assert!(host.stat(&dir.join("private/diary.txt")).is_err());
        assert!(host.list(&dir).is_err(), "the folder above a chosen one");
        assert!(host.list(&dir.join("films/..")).is_err());
        #[cfg(unix)]
        {
            std::os::unix::fs::symlink(dir.join("private"), dir.join("films/out")).unwrap();
            assert!(host.list(&dir.join("films/out")).is_err(), "a link out of a chosen folder");
        }
        // Everything, as before, without the choice.
        assert!(host_at(&dir).stat(&dir.join("private/diary.txt")).is_ok());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_text_search_reads_text_files_under_a_folder_and_never_castles_own() {
        let dir = scratch().canonicalize().map(|d| crate::plain_path(&d)).unwrap();
        std::fs::create_dir_all(dir.join("docs/old")).unwrap();
        std::fs::write(dir.join("docs/old/letter.txt"), "Dear bank, about the loan").unwrap();
        std::fs::write(dir.join("docs/plan.md"), "pay the bank\nthen the loan").unwrap();
        std::fs::write(dir.join("docs/scan.pdf"), "bank loan").unwrap();
        std::fs::write(dir.join("vault").join(crate::META_DIR).join("notes.txt"), "bank loan").unwrap();
        let host = host_at(&dir);

        let found = host.search_text(&dir, "BANK loan").unwrap();
        let mut names: Vec<&str> = found.results.iter().map(|h| h.name.as_str()).collect();
        names.sort();
        assert_eq!(names, ["letter.txt", "plan.md"], "the pdf is not read, Castle's own folder is not entered");
        assert!(found.complete);
        let plan = found.results.iter().find(|h| h.name == "plan.md").unwrap();
        assert_eq!(plan.lines.iter().map(|l| l.line).collect::<Vec<_>>(), [1, 2]);
        assert_eq!(std::path::PathBuf::from(&plan.path), dir.join("docs").join("plan.md"));

        assert_eq!(host.search_text(&dir.join("docs/old"), "loan").unwrap().results.len(), 1, "only under the folder asked for");
        assert!(host.search_text(&dir, "x").is_err(), "a word of two letters or more");
        assert!(host.search_text(&dir.join("vault").join(crate::META_DIR), "bank").is_err());
        assert!(host.search_text(&dir.join("docs/plan.md"), "bank").is_err(), "a folder, not a file");
        std::fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn a_sealed_folder_can_be_read_and_starred_and_nothing_else() {
        let dir = scratch().canonicalize().map(|d| crate::plain_path(&d)).unwrap();
        for sub in ["archive/album", "inbox", "open"] {
            std::fs::create_dir_all(dir.join(sub)).unwrap();
        }
        std::fs::write(dir.join("archive/album/photo.jpg"), b"jpg").unwrap();
        std::fs::write(dir.join("inbox/kept.txt"), b"kept").unwrap();
        std::fs::write(dir.join("open/loose.txt"), b"loose").unwrap();
        let file = dir.join("folders.json");
        let types = serde_json::json!({ "default": "sealed", "folders": [
            { "path": dir.join("archive"), "type": "sealed" },
            { "path": dir.join("inbox"), "type": "add" },
            { "path": dir.join("open"), "type": "open" },
        ] });
        std::fs::write(&file, serde_json::to_vec(&types).unwrap()).unwrap();
        let host = Host::new(&dir.join("vault"), Arc::new(Rules::open(Some(file), &dir.join("vault"))));
        // Joined the way a listing joins it, so the path reads the same on Windows.
        let photo = dir.join("archive/album").join("photo.jpg");

        // Sealed: listed, read and starred; never added to, renamed, moved, binned or deleted.
        let listed = host.list(&dir.join("archive/album")).unwrap();
        assert_eq!((listed[0].name.as_str(), listed[0].rule, listed[0].starred), ("photo.jpg", "sealed", false));
        assert!(host.readable_file(&photo).is_ok());
        // A star is Castle's note, kept per person (stars.rs): it only needs the file seen.
        assert!(host.stat(&photo).is_ok());
        assert!(host.mkdir(&dir.join("archive/album"), "new").is_err());
        assert!(host.folder_for_new(&dir.join("archive"), "upload.jpg").is_err());
        assert!(host.rename(&photo, "renamed.jpg").is_err());
        assert!(host.move_to(&photo, &dir.join("open")).is_err(), "moving out would remove it");
        assert!(host.recycle(&photo).is_err());
        assert!(host.delete(&dir.join("archive/album"), true).is_err());
        assert_eq!(std::fs::read(&photo).unwrap(), b"jpg");

        // Copying out of it is reading; copying into it is not allowed.
        assert!(host.copy_plan(&[photo.clone()], &dir.join("open")).is_ok());
        assert!(host.copy_plan(&[dir.join("open/loose.txt")], &dir.join("archive")).is_err());
        assert!(host.copy_plan(&[dir.join("open")], &dir.join("open")).is_err(), "into itself");

        // Add only: takes new things, keeps what it has.
        assert_eq!(host.rule(&dir.join("inbox")).unwrap().name(), "add");
        assert!(host.mkdir(&dir.join("inbox"), "2026").is_ok());
        assert!(host.move_to(&dir.join("open/loose.txt"), &dir.join("inbox")).is_ok());
        assert!(host.rename(&dir.join("inbox/kept.txt"), "changed.txt").is_err());
        assert!(host.delete(&dir.join("inbox/loose.txt"), true).is_err());
        assert!(host.move_to(&dir.join("inbox/kept.txt"), &dir.join("open")).is_err());

        // Open: all hands.
        std::fs::write(dir.join("open/a.txt"), b"a").unwrap();
        assert!(host.rename(&dir.join("open/a.txt"), "b.txt").is_ok());
        assert!(host.delete(&dir.join("open/b.txt"), true).is_ok());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn only_whole_plain_paths_are_accepted() {
        let bad: &[&str] = if cfg!(windows) {
            &["", "relative\\x", "\\\\server\\share", "\\\\?\\C:\\x", "\\\\.\\PhysicalDrive0", "C:\\a\\..\\b", "C:\\a:stream", "C:x", "1:\\"]
        } else {
            &["", "relative/x", "/a/../b", "/a/./b"]
        };
        for text in bad {
            assert!(parse(text).is_err(), "{text:?} should be refused");
        }
        if cfg!(windows) {
            assert_eq!(parse("c:/Users//Brian/").unwrap(), PathBuf::from("C:\\Users\\Brian"));
            assert_eq!(parse("D:").unwrap(), PathBuf::from("D:\\"));
        } else {
            assert_eq!(parse("/home//x/").unwrap(), PathBuf::from("/home/x"));
            assert_eq!(parse("/").unwrap(), PathBuf::from("/"));
        }
        assert!(is_plain(&parse(if cfg!(windows) { "C:\\a\\b" } else { "/a/b" }).unwrap()));
    }

    #[test]
    fn new_names_cannot_change_folder() {
        for bad in ["", ".", "..", "a/b", "a\\b", "x\0y"] {
            assert!(!valid_name(bad), "{bad:?}");
        }
        for good in [".env", "notes.txt", "New folder", "résumé.pdf"] {
            assert!(valid_name(good), "{good:?}");
        }
    }

    #[test]
    fn the_vaults_private_folder_stays_out_of_reach() {
        let dir = scratch();
        let host = host_at(&dir);
        let vault = dir.join("vault");
        // Not listed...
        let names: Vec<String> = host.list(&vault).unwrap().into_iter().map(|n| n.name).collect();
        assert!(!names.contains(&crate::META_DIR.to_string()), "{names:?}");
        // ...and not opened, read, or made into, by its path.
        let private = vault.join(crate::META_DIR);
        assert!(host.list(&private).is_err());
        assert!(host.readable_file(&private.join("token")).is_err());
        assert!(host.mkdir(&private, "x").is_err());
        assert!(host.delete(&private, true).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn everyones_folders_under_the_storage_root_stay_out_of_reach() {
        let dir = scratch();
        let host = host_at(&dir);
        let root = dir.join("big").join("Castle");
        std::fs::create_dir_all(root.join("user/sam/Documents")).unwrap();
        std::fs::create_dir_all(root.join("shared/Music")).unwrap();
        std::fs::write(root.join("user/sam/Documents/a.txt"), b"sam's").unwrap();
        let old = dir.join("old");
        std::fs::create_dir_all(old.join("user/sam")).unwrap();
        host.set_roots(vec![root.clone(), old.clone()]);
        assert!(host.list(&root.join("user")).is_err());
        assert!(host.list(&root.join("user/sam/Documents")).is_err());
        assert!(host.readable_file(&root.join("user/sam/Documents/a.txt")).is_err());
        assert!(host.list(&old.join("user/sam")).is_err(), "an old copy's folders too");
        assert!(host.list(&root.join("shared/Music")).is_ok(), "shared opens as it does in My Drive");
        assert!(host.delete(&root.join("shared/Music"), true).is_err());
        assert!(host.delete(&root.join("shared"), true).is_err());
        assert!(host.delete(&root, true).is_err());
        assert!(host.delete(&dir.join("big"), true).is_err(), "what holds the root");
        assert!(host.rename(&root, "elsewhere").is_err());
        // The old copy is never renamed, moved or sent to a bin; only deleted forever.
        assert!(host.rename(&old, "elsewhere").is_err());
        assert!(host.move_to(&old, &dir.join("vault")).is_err());
        assert!(host.recycle(&old).is_err());
        // Nor copied whole somewhere open: the root, an old copy, what holds them, the vault.
        let open = dir.join("open");
        std::fs::create_dir_all(&open).unwrap();
        for whole in [root.clone(), old.clone(), dir.join("big"), dir.join("vault")] {
            assert!(host.copy_plan(std::slice::from_ref(&whole), &open).is_err(), "{}", whole.display());
        }
        assert!(host.copy_plan(&[root.join("shared/Music")], &open).is_ok(), "what is inside shared copies");
        assert!(host.delete(&old.join("user"), false).is_err());
        host.delete(&old.join("user"), true).unwrap();
        assert!(root.join("user/sam/Documents/a.txt").is_file());
        host.delete(&old, true).unwrap();
        assert!(!old.exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_vault_and_drives_cannot_be_pulled_out_from_under_the_box() {
        let dir = scratch();
        let host = host_at(&dir);
        assert!(host.delete(&dir.join("vault"), true).is_err());
        assert!(host.delete(&dir, true).is_err(), "the folder holding the vault");
        assert!(host.rename(&dir.join("vault"), "elsewhere").is_err());
        let top = if cfg!(windows) { PathBuf::from("C:\\") } else { PathBuf::from("/") };
        assert!(host.delete(&top, true).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn files_are_made_renamed_moved_and_deleted() {
        let dir = scratch();
        let host = host_at(&dir);
        let made = host.mkdir(&dir, "Work").unwrap();
        assert_eq!(made.kind, "folder");
        assert_eq!(host.mkdir(&dir, "Work").unwrap().name, "Work (2)", "nothing is overwritten");
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        let renamed = host.rename(&dir.join("a.txt"), "b.txt").unwrap();
        assert_eq!(renamed.name, "b.txt");
        assert!(host.rename(&dir.join("b.txt"), "Work").is_err(), "a taken name");
        let moved = host.move_to(&dir.join("b.txt"), &dir.join("Work")).unwrap();
        assert_eq!(PathBuf::from(&moved.parent_id), crate::plain_path(&dir.join("Work")));
        assert!(host.move_to(&dir.join("Work"), &dir.join("Work")).is_err(), "into itself");
        let listed = host.list(&dir.join("Work")).unwrap();
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].size, 5);
        host.delete(&dir.join("Work"), true).unwrap();
        assert!(!dir.join("Work").exists());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_case_only_rename_works_where_names_ignore_case() {
        let dir = scratch();
        let host = host_at(&dir);
        std::fs::write(dir.join("readme.txt"), b"x").unwrap();
        assert_eq!(host.rename(&dir.join("readme.txt"), "README.txt").unwrap().name, "README.txt");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cross_drive_move_copies_and_verifies_folder_contents() {
        let dir = scratch();
        let host = host_at(&dir);
        std::fs::create_dir_all(dir.join("src/deep")).unwrap();
        std::fs::create_dir_all(dir.join("dest")).unwrap();
        std::fs::write(dir.join("src/deep/f.bin"), b"123").unwrap();
        let exdev = |_: &Path, _: &Path| Err(std::io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 }));
        let moved = host.move_to_with(&dir.join("src"), &dir.join("dest"), exdev).unwrap();
        assert_eq!(moved.name, "src");
        assert!(!dir.join("src").exists());
        assert_eq!(std::fs::read(dir.join("dest/src/deep/f.bin")).unwrap(), b"123");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cross_drive_move_refuses_a_folder_containing_a_link() {
        let dir = scratch();
        let host = host_at(&dir);
        let src = dir.join("src");
        let dest = dir.join("dest");
        let outside = dir.join("outside");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::create_dir_all(&outside).unwrap();
        std::fs::write(src.join("keep.txt"), b"important").unwrap();
        std::fs::write(outside.join("target.txt"), b"external").unwrap();
        let link_path = src.join("linked");
        #[cfg(unix)]
        std::os::unix::fs::symlink(&outside, &link_path).unwrap();
        #[cfg(windows)]
        {
            let status = std::process::Command::new("cmd")
                .args(["/C", "mklink", "/J"])
                .arg(&link_path)
                .arg(&outside)
                .status()
                .unwrap();
            assert!(status.success(), "mklink /J should create a directory junction");
        }
        let exdev = |_: &Path, _: &Path| Err(std::io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 }));
        let err = host.move_to_with(&src, &dest, exdev).unwrap_err();
        assert!(err.1.contains("link"), "unexpected error: {}", err.1);
        assert!(src.join("keep.txt").is_file(), "original folder must remain intact");
        assert!(std::fs::symlink_metadata(&link_path).is_ok(), "link must not be discarded");
        assert!(!dest.join("src").exists(), "destination must not exist");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn cross_drive_move_preserves_files_added_or_changed_mid_move() {
        let dir = scratch();
        let host = host_at(&dir);
        let src = dir.join("src");
        let dest = dir.join("dest");
        std::fs::create_dir_all(&src).unwrap();
        std::fs::create_dir_all(&dest).unwrap();
        std::fs::write(src.join("a.txt"), b"original").unwrap();
        let exdev = |_: &Path, _: &Path| Err(std::io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 }));

        // Deterministically add a brand-new file and modify an existing file after the copy is
        // verified and right before originals are removed: neither may be discarded.
        let src_hook = src.clone();
        let err = host
            .move_to_impl(&src, &dest, |from, to| {
                crate::storage::move_path_with_after_copy(from, to, exdev, || {
                    std::fs::write(src_hook.join("arrived-late.txt"), b"brand new data").unwrap();
                    std::fs::write(src_hook.join("a.txt"), b"changed while copying!").unwrap();
                })
            })
            .unwrap_err();
        assert!(err.1.contains("changed"), "unexpected error: {}", err.1);
        assert_eq!(std::fs::read(src.join("arrived-late.txt")).unwrap(), b"brand new data");
        assert_eq!(std::fs::read(src.join("a.txt")).unwrap(), b"changed while copying!");
        let _ = std::fs::remove_dir_all(dir);
    }
}

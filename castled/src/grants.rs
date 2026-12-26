//! Grants: what each person may reach, kept on the box (`.castle/grants.json`).
//!
//! ```json
//! { "storage": { "shared": "none|read|write", "home": "none|read|write",
//!                "folders": [ { "path": "Shared/Photos", "mode": "read|write" } ] },
//!   "apps": [ "storage", "calendar", "app:money24" ] }
//! ```
//!
//! Who they bind: every person who is not an admin, on both routers. An admin has no grants
//! wherever they connect from (the castle.dogs.red door included, owner's decision
//! 2026-12-09: the web is the same Castle as the apps): they are the ones who give them.
//!
//! Enforcement is central and deny-by-default. `need_of` is the one map from every call to
//! what it needs; a call it does not know is refused to everyone but an admin at home, and a
//! test walks both routers and fails when a call has no entry here. The routers ask it in
//! one place each (main.rs `checked_call`, door.rs `member`); the storage calls then check
//! every vault path they touch against the grant, through main.rs `may_open` / `may_see`,
//! with the mode the call was mapped to here.
//!
//! Grants only ever narrow. They are checked on top of the box's own rules (a private space
//! opens for its person alone, administrative storage only with Master on, a shared space for
//! its members), never instead of them: a folder grant cannot open what those rules keep shut.
//!
//! **What "write" allows.** Everything a person may do with files: add, rename, move, copy,
//! trash, restore and delete, the same on every router. What differs for a person let in
//! through the door (an invite) is *where* their grants reach: Shared, their own space, the
//! shared spaces they are a member of and their folder grants, nothing else.
//!
//! Defaults, for a person with nothing kept here:
//! - a person the door let in (an invite): Shared (the World folder) to look and download,
//!   their own space write, no folders, and the sections that hold only what is theirs: storage,
//!   comms, contacts, calendar; and Theater, which shows the libraries for their kind of person.
//!   Adding to Shared is the Owner's to give;
//! - at home (a member an admin added): what a member could do before grants existed: Shared
//!   and their own space write, and the sections a member has (storage, calendar, wallet,
//!   transfers, home).
//!
//! A widening change takes effect on the person's next call; narrowing or revoking any grant
//! ends the person's door sessions, and the links any of their sessions asked for, at once so
//! a removed permission stops immediately.

use std::collections::BTreeMap;
use std::path::PathBuf;
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// How far a grant opens a place.
#[derive(Clone, Copy, Debug, PartialEq, Eq, PartialOrd, Ord, Serialize, Deserialize, Default)]
#[serde(rename_all = "lowercase")]
pub enum Level {
    #[default]
    None,
    Read,
    Write,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize)]
pub struct Folder {
    /// A vault path as Castle shows it: `Shared/Photos`, `People/sam/Recipes`, `Spaces/trip`.
    pub path: String,
    pub mode: Level,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct StorageGrant {
    #[serde(default)]
    pub shared: Level,
    #[serde(default)]
    pub home: Level,
    #[serde(default)]
    pub folders: Vec<Folder>,
}

#[derive(Clone, Debug, PartialEq, Serialize, Deserialize, Default)]
pub struct Grants {
    #[serde(default)]
    pub storage: StorageGrant,
    /// Section ids as app/src/lib/sections.js names them, and `app:<id>` for an app behind
    /// the door (door/apps.rs).
    #[serde(default)]
    pub apps: Vec<String>,
}

pub const STORAGE: &str = "storage";
const MAX_FOLDERS: usize = 50;
const MAX_APPS: usize = 64;
const MAX_PATH_CHARS: usize = 512;
const MAX_APP_CHARS: usize = 40;

impl Grants {
    /// What someone let in through the public door has unless the Owner says otherwise:
    /// Shared to read, a personal folder, personal apps and audience-filtered Theater.
    pub fn door_default() -> Self {
        Self {
            storage: StorageGrant { shared: Level::Read, home: Level::Write, folders: Vec::new() },
            apps: [STORAGE, "theater", "comms", "contacts", "calendar"].into_iter().map(String::from).collect(),
        }
    }

    /// What a member an admin added at home has unless the Owner says otherwise.
    pub fn home_default() -> Self {
        Self {
            storage: StorageGrant { shared: Level::Write, home: Level::Write, folders: Vec::new() },
            apps: ["home", STORAGE, "theater", "calendar", "wallet", "transfers"].into_iter().map(String::from).collect(),
        }
    }

    pub fn has_app(&self, id: &str) -> bool {
        self.apps.iter().any(|a| a == id)
    }

    /// Checks and tidies grants an admin sent: folder paths are plain vault paths, app ids
    /// are short and plain, nothing is repeated, nothing is too long.
    pub fn cleaned(mut self) -> Result<Self, String> {
        if self.storage.folders.len() > MAX_FOLDERS {
            return Err(format!("at most {MAX_FOLDERS} folders"));
        }
        let mut folders: Vec<Folder> = Vec::new();
        for f in self.storage.folders {
            let path = clean_path(&f.path).ok_or_else(|| format!("{:?} is not a folder Castle shows", f.path.chars().take(80).collect::<String>()))?;
            if f.mode == Level::None {
                continue;
            }
            match folders.iter_mut().find(|g| g.path == path) {
                Some(g) => g.mode = g.mode.max(f.mode),
                None => folders.push(Folder { path, mode: f.mode }),
            }
        }
        self.storage.folders = folders;
        if self.apps.len() > MAX_APPS {
            return Err(format!("at most {MAX_APPS} apps"));
        }
        let mut apps: Vec<String> = Vec::new();
        for a in self.apps {
            let ok = !a.is_empty() && a.len() <= MAX_APP_CHARS && a.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b':');
            if !ok {
                return Err(format!("{:?} is not an app Castle knows", a.chars().take(40).collect::<String>()));
            }
            if !apps.contains(&a) {
                apps.push(a);
            }
        }
        self.apps = apps;
        Ok(self)
    }
}

/// A vault path as Castle shows it, tidied: no leading or trailing slash, no empty, `.` or
/// `..` part, no backslash or control character. None when it is not one.
fn clean_path(raw: &str) -> Option<String> {
    let path = raw.trim().trim_matches('/');
    if path.is_empty() || path.len() > MAX_PATH_CHARS || path.contains('\\') || path.chars().any(char::is_control) {
        return None;
    }
    if path.split('/').any(|part| part.is_empty() || part == "." || part == "..") {
        return None;
    }
    Some(path.to_string())
}

// ---------------------------------------------------------------------------------------
// What each call needs
// ---------------------------------------------------------------------------------------

/// What a storage call does with the vault paths it is given.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub enum Mode {
    /// Look, list, download.
    #[default]
    Read,
    /// Add something new: upload, new folder, a copy. Never replaces anything.
    Add,
    /// Change or remove what is there: rename, move, trash, delete, share links. At home only.
    Change,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Need {
    /// Anyone signed in: their own account, their own session.
    Anyone,
    /// An admin, at home. Nobody else, ever.
    Admin,
    /// Administrative storage (main.rs `is_master_call`): Master on, and for a non-admin
    /// also the storage section.
    Master,
    /// A section of the app: its id in `grants.apps`.
    Section(&'static str),
    /// Storage: `grants.apps` has "storage", and every vault path passes `allows` in this mode.
    Storage(Mode),
}

use Mode::{Add, Change, Read};
use Need::{Admin, Anyone, Section, Storage};

/// Calls on the private router (paths without /api/v1) that anyone but an admin may need,
/// and the admin calls that would otherwise share a family with them. `{x}` matches one part.
const CALLS: &[(&str, Need)] = &[
    // Their own account and session.
    ("/hello", Anyone),
    ("/me", Anyone),
    ("/door/devices", Anyone),
    ("/door/devices/enroll", Anyone),
    ("/me/folders", Anyone),
    ("/me/notices", Anyone),
    // Their own recent transfers and backups, and nobody else's (my_activity.rs).
    ("/my-activity", Anyone),
    ("/session", Anyone),
    ("/session/end", Anyone),
    ("/people", Anyone),
    ("/people/password", Anyone),
    ("/people/rename", Anyone),
    // Turning Master on for this device: the box checks the person may (master.rs).
    ("/master", Anyone),
    // A connection test: filler both ways, no files.
    ("/link/down", Anyone),
    ("/link/up", Anyone),
    // The MCP door: each tool goes through the calls here again, one by one (mcp.rs).
    ("/mcp", Anyone),
    // Storage.
    ("/list", Storage(Read)),
    ("/tree", Storage(Read)),
    ("/find/text", Storage(Read)),
    ("/stat", Storage(Read)),
    ("/stats", Storage(Read)),
    ("/file", Storage(Read)),
    ("/thumb", Storage(Read)),
    ("/play", Storage(Read)),
    ("/rules", Storage(Read)),
    ("/jobs", Storage(Read)),
    ("/jobs/stop", Storage(Add)),
    ("/jobs/youtube", Storage(Add)),
    ("/jobs/media", Storage(Add)),
    ("/jobs/media/preview", Storage(Read)),
    ("/download", Storage(Read)),
    // Each person's own stars; the computer's only with Master on (main.rs, starred).
    ("/starred", Anyone),
    // Only ever the asking session's own links (download.rs), from Storage or Theater.
    ("/download-progress", Anyone),
    ("/spaces", Storage(Read)),
    ("/shares", Storage(Read)),
    ("/mkdir", Storage(Add)),
    ("/upload", Storage(Add)),
    // An upload in pieces (parts.rs). Into a folder on this computer it also needs Master,
    // as `/host/upload` does, which the start checks.
    ("/upload/parts/start", Storage(Add)),
    ("/upload/parts/{id}", Storage(Add)),
    // Backup jobs (backups.rs): each person's own, the places they go checked as an upload's.
    ("/backups", Storage(Read)),
    ("/backups/fits", Storage(Read)),
    ("/backups/sample", Storage(Read)),
    ("/backups/new", Storage(Add)),
    // A folder already on the box checked against its own SHA256SUMS: it reads, writes nothing.
    ("/backups/adopt", Storage(Read)),
    ("/backups/{id}", Storage(Read)),
    ("/backups/{id}/step", Storage(Add)),
    ("/backups/{id}/file", Storage(Add)),
    ("/backups/{id}/verify", Storage(Add)),
    ("/backups/{id}/cancel", Storage(Add)),
    ("/copy", Storage(Add)),
    ("/convert", Storage(Add)),
    ("/convert/look", Storage(Read)),
    ("/convert/start", Storage(Add)),
    ("/convert/replace", Storage(Change)),
    ("/rename", Storage(Change)),
    ("/move", Storage(Change)),
    ("/star", Storage(Change)),
    ("/trash", Storage(Change)),
    ("/restore", Storage(Change)),
    ("/delete", Storage(Change)),
    ("/spaces/add", Storage(Change)),
    ("/spaces/members", Storage(Change)),
    ("/spaces/remove", Storage(Change)),
    ("/share", Storage(Change)),
    ("/share/end", Storage(Change)),
    // Home links expose physical paths on the box.
    ("/home", Admin),
    ("/home/pin", Admin),
    // Their own uploads and downloads (transfers.rs); checking the whole record is an admin's.
    ("/transfers", Section("transfers")),
    ("/transfers/private", Section("transfers")),
    ("/transfers/verify", Admin),
    // Their own calendar (the box picks it from who is signed in).
    ("/calendar", Section("calendar")),
    ("/calendar/events", Section("calendar")),
    ("/calendar/upcoming", Section("calendar")),
    ("/calendar/save", Section("calendar")),
    ("/calendar/delete", Section("calendar")),
    ("/calendar/skip", Section("calendar")),
    ("/calendar/export", Section("calendar")),
    ("/calendar/import", Section("calendar")),
    // Theater, to watch: the libraries their kind of person may see (theater/cards.rs), which
    // the box decides from who is signed in, never from what the call says. Adding, changing
    // and scanning libraries, editing items and fetching subtitles stay an admin's.
    ("/theater", Section("theater")),
    ("/theater/items", Section("theater")),
    ("/theater/cards", Section("theater")),
    ("/theater/search", Section("theater")),
    ("/theater/details", Section("theater")),
    ("/theater/art", Section("theater")),
    ("/theater/play", Section("theater")),
    ("/theater/download", Section("theater")),
    // Their own messages and address book: the box picks whose from who is signed in.
    ("/comms", Section("comms")),
    ("/comms/thread", Section("comms")),
    ("/comms/search", Section("comms")),
    ("/comms/delete", Section("comms")),
    ("/comms/file", Section("comms")),
    ("/comms/import", Section("comms")),
    ("/contacts", Section("contacts")),
    ("/contacts/save", Section("contacts")),
    ("/contacts/delete", Section("contacts")),
    ("/contacts/export", Section("contacts")),
    ("/contacts/duplicates", Section("contacts")),
    ("/contacts/merge", Section("contacts")),
    ("/contacts/history", Section("contacts")),
    ("/contacts/restore", Section("contacts")),
    ("/contacts/photo", Section("contacts")),
    ("/contacts/import", Section("contacts")),
    // People admin, sessions, the door: admins.
    ("/people/add", Admin),
    ("/people/remove", Admin),
    ("/people/master", Admin),
    ("/people/{id}/grants", Admin),
    ("/session/start", Admin),
];

/// Whole families of admin calls: the path itself and everything under it.
const ADMIN_FAMILIES: &[&str] = &[
    "/theater", "/contacts", "/comms", "/links", "/steam", "/ai", "/phoenix", "/docked", "/deployments", "/clones", "/arcade", "/network",
    "/settings", "/box", "/system", "/specs", "/security", "/alerts", "/downloads", "/mullvad", "/torrents", "/addons", "/later", "/presence",
    "/watch", "/sites", "/changes", "/host", "/sessions", "/door", "/setup", "/updates", "/lock",
];

/// What a call on the private router needs. None: the call is not known here, and only an
/// admin at home may make it.
pub fn need_of(path: &str) -> Option<Need> {
    if let Some((_, need)) = CALLS.iter().find(|(pattern, _)| matches(pattern, path)) {
        return Some(*need);
    }
    if crate::is_master_call(path) {
        return Some(Need::Master);
    }
    if crate::wallet::CALLS.contains(&path) {
        return Some(Section("wallet"));
    }
    ADMIN_FAMILIES.iter().any(|f| path == *f || path.strip_prefix(f).is_some_and(|rest| rest.starts_with('/'))).then_some(Admin)
}

/// The calls the public door offers (door.rs): the member page's and the app's, inside the
/// door's own router. The door's other paths (the page, /enter, /apps/...) check for
/// themselves.
const DOOR_CALLS: &[(&str, Need)] = &[
    ("/signout", Anyone),
    ("/handoff", Anyone),
    ("/apps/{app}/approval", Anyone),
];

/// What one of the door's own calls needs (sign out, an app's device approval). Every other
/// call on the door is the private router's own and needs what `need_of` says: the web is
/// the same Castle as the apps (owner's decision, 2026-12-09).
pub fn door_need_of(path: &str) -> Option<Need> {
    DOOR_CALLS.iter().find(|(pattern, _)| matches(pattern, path)).map(|(_, need)| *need)
}

/// `/people/{id}/grants` matches `/people/sam/grants`: a `{..}` part matches any one part.
fn matches(pattern: &str, path: &str) -> bool {
    let (mut p, mut q) = (pattern.split('/'), path.split('/'));
    loop {
        match (p.next(), q.next()) {
            (None, None) => return true,
            (Some(a), Some(b)) if a.starts_with('{') && a.ends_with('}') && !b.is_empty() => {}
            (Some(a), Some(b)) if a == b => {}
            _ => return false,
        }
    }
}

// ---------------------------------------------------------------------------------------
// Storage
// ---------------------------------------------------------------------------------------

fn needed(mode: Mode) -> Level {
    match mode {
        Mode::Read => Level::Read,
        Mode::Add | Mode::Change => Level::Write,
    }
}

fn covers(folder: &str, id: &str) -> bool {
    id == folder || id.strip_prefix(folder).is_some_and(|rest| rest.starts_with('/'))
}

/// What the folder grants say about `id`, if any of them covers it. In `Spaces/` the letters'
/// case does not matter, as it does not for membership (main.rs `rules_open`).
fn folder_level(g: &Grants, id: &str) -> Option<Level> {
    let space = id.starts_with(&format!("{}/", crate::SPACES_DIR));
    let over = |f: &Folder| covers(&f.path, id) || (space && covers(&f.path.to_lowercase(), &id.to_lowercase()));
    g.storage.folders.iter().filter(|f| over(f)).map(|f| f.mode).max()
}

/// Whether grants `g` let `person` do `mode` to vault item `id`. `door`: the person came in
/// through the public door (an invite), so nothing outside Shared, their own space, the shared
/// spaces they are in and their folder grants is reached; "write" there means write, deleting
/// included, wherever they connect from.
///
/// At home, a shared space (`Spaces/<id>`) and administrative storage are left to the box's
/// own rules (space membership, Master), which are themselves an admin's grant.
#[cfg(test)]
pub fn allows(g: &Grants, person: &str, id: &str, mode: Mode, door: bool) -> bool {
    allows_for(g, person, false, None, &[], id, mode, door)
}

/// `allows`, on a box with a storage root (storage.rs, `on_root`): `folder` is the person's
/// folder under it, so `user/<folder>` is their own folder as `People/<id>` is ("home"), and
/// `shared/` is the castle's shared folder as `Shared/` is, whether or not the person has a
/// folder yet. `spaces`: the shared spaces they are a member of (spaces.rs). Being a member is
/// what opens one, to read and write, with no folder grant besides; a folder grant the Owner
/// did set on it still says how far (a space given to look at stays that).
#[allow(clippy::too_many_arguments)]
pub fn allows_for(g: &Grants, person: &str, on_root: bool, folder: Option<&str>, spaces: &[String], id: &str, mode: Mode, door: bool) -> bool {
    let id = id.trim_matches('/');
    let mut parts = id.split('/');
    let top = parts.next().unwrap_or("");
    let second = parts.next();
    let user_top = on_root && top == crate::storage::USER_DIR;
    let shared_top = top == crate::SHARED_DIR || (on_root && top == crate::storage::SHARED_DIR);
    // The vault's top and the People and Spaces folders themselves (and `user/`): listed,
    // never written.
    if id.is_empty() || (second.is_none() && (top == crate::PEOPLE_DIR || top == crate::SPACES_DIR || user_top)) {
        return mode == Mode::Read;
    }
    let given = folder_level(g, id);
    let mut level = given.unwrap_or(Level::None);
    if shared_top {
        level = level.max(g.storage.shared);
    } else if top == crate::PEOPLE_DIR && second.is_some_and(|p| p.eq_ignore_ascii_case(person)) {
        level = level.max(g.storage.home);
    } else if user_top && second.is_some() && second == folder {
        level = level.max(g.storage.home);
    } else if door && top == crate::SPACES_DIR && second.is_some_and(|s| spaces.iter().any(|m| m.eq_ignore_ascii_case(s))) {
        level = given.unwrap_or(Level::Write);
    } else if !door && top != crate::PEOPLE_DIR && !user_top {
        return true;
    }
    level >= needed(mode)
}

/// Whether `id` is a folder on the way to one the grants open (`Shared` when only
/// `Shared/Photos` is granted): it may be listed, showing only that way, and nothing more.
#[cfg(test)]
pub fn on_the_way(g: &Grants, person: &str, id: &str) -> bool {
    on_the_way_for(g, person, false, None, &[], id)
}

/// `on_the_way`, on a box with a storage root: the person's own folder is `user/<folder>`
/// as well, and the shared folder `shared` as well. `spaces`: as for `allows_for`.
pub fn on_the_way_for(g: &Grants, person: &str, on_root: bool, folder: Option<&str>, spaces: &[String], id: &str) -> bool {
    let id = id.trim_matches('/');
    let spaces: Vec<String> = spaces.iter().map(|s| format!("{}/{s}", crate::SPACES_DIR)).collect();
    let home = format!("{}/{person}", crate::PEOPLE_DIR);
    let user_home = folder.map(|f| format!("{}/{f}", crate::storage::USER_DIR));
    let mut opened: Vec<&str> = g.storage.folders.iter().filter(|f| f.mode >= Level::Read).map(|f| f.path.as_str()).collect();
    opened.extend(spaces.iter().map(String::as_str));
    if g.storage.shared >= Level::Read {
        opened.push(crate::SHARED_DIR);
        if on_root {
            opened.push(crate::storage::SHARED_DIR);
        }
    }
    if g.storage.home >= Level::Read {
        opened.push(&home);
        if let Some(user_home) = &user_home {
            opened.push(user_home);
        }
    }
    opened.iter().any(|open| id.is_empty() || open.strip_prefix(id).is_some_and(|rest| rest.starts_with('/')))
}

/// The same grants with every folder in the vault's `Shared/` named in the storage root's
/// `shared/` instead (storage.rs): what a folder grant points at once the castle's shared
/// folder has moved. None when nothing named Shared.
pub fn moved_to_shared(g: &Grants) -> Option<Grants> {
    let renamed = |path: &str| -> Option<String> {
        let rest = path.strip_prefix(crate::SHARED_DIR)?;
        (rest.is_empty() || rest.starts_with('/')).then(|| format!("{}{rest}", crate::storage::SHARED_DIR))
    };
    if !g.storage.folders.iter().any(|f| renamed(&f.path).is_some()) {
        return None;
    }
    let mut out = g.clone();
    out.storage.folders.clear();
    for f in &g.storage.folders {
        let path = renamed(&f.path).unwrap_or_else(|| f.path.clone());
        match out.storage.folders.iter_mut().find(|o| o.path == path) {
            Some(same) => same.mode = same.mode.max(f.mode),
            None => out.storage.folders.push(Folder { path, mode: f.mode }),
        }
    }
    Some(out)
}

/// Whether `new` removes or lowers any permission that `old` granted (storage or apps).
/// Used to end affected door sessions immediately when an admin narrows someone's grants.
pub fn narrowed(old: &Grants, new: &Grants) -> bool {
    if new.storage.shared < old.storage.shared || new.storage.home < old.storage.home {
        return true;
    }
    if old.apps.iter().any(|app| !new.has_app(app)) {
        return true;
    }
    for f in &old.storage.folders {
        if f.mode == Level::None {
            continue;
        }
        let top = f.path.split('/').next().unwrap_or("");
        let mut covered = new.storage.folders.iter().filter(|nf| covers(&nf.path, &f.path)).map(|nf| nf.mode).max().unwrap_or(Level::None);
        if top == crate::SHARED_DIR || top == crate::storage::SHARED_DIR {
            covered = covered.max(new.storage.shared);
        }
        if covered < f.mode {
            return true;
        }
    }
    false
}

/// Plain-word summary of a grant preset for the invite page, e.g.
/// `["Shared folder: add files", "Money24 (needs approval of each device)"]`.
pub fn summarize(grants: &Grants, apps: &[crate::door::apps::App]) -> Vec<String> {
    let mut lines = Vec::new();
    if grants.has_app(STORAGE) {
        match grants.storage.shared {
            Level::Write => lines.push("Shared folder: add files".into()),
            Level::Read => lines.push("Shared folder: view and download".into()),
            Level::None => {}
        }
        match grants.storage.home {
            Level::Write => lines.push("Your own folder: add files".into()),
            Level::Read => lines.push("Your own folder: view and download".into()),
            Level::None => {}
        }
        for f in &grants.storage.folders {
            match f.mode {
                Level::Write => lines.push(format!("Folder {}: add files", f.path)),
                Level::Read => lines.push(format!("Folder {}: view and download", f.path)),
                Level::None => {}
            }
        }
    }
    for id in &grants.apps {
        if id == STORAGE {
            continue;
        }
        if let Some(app_id) = id.strip_prefix("app:") {
            if let Some(app) = apps.iter().find(|a| a.id == app_id) {
                if app.owner_only {
                    // Never theirs, whatever the grant says (door/apps.rs).
                    continue;
                }
                if app.sensitive {
                    lines.push(format!("{} (needs approval of each device)", app.title));
                } else {
                    lines.push(app.title.clone());
                }
            } else {
                lines.push(format!("App: {app_id}"));
            }
        } else {
            let mut chars = id.chars();
            let label = match chars.next() {
                Some(first) => format!("{}{}", first.to_ascii_uppercase(), chars.as_str()),
                None => continue,
            };
            lines.push(label);
        }
    }
    lines
}

// ---------------------------------------------------------------------------------------
// The store
// ---------------------------------------------------------------------------------------

/// Each person's grants, by their id on the box. A person with none kept has a default.
pub struct Store {
    file: PathBuf,
    kept: Mutex<BTreeMap<String, Grants>>,
}

impl Store {
    pub fn open(file: PathBuf) -> Self {
        let kept = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self { file, kept: Mutex::new(kept) }
    }

    /// The grants kept for `person`, if any were set.
    pub fn kept(&self, person: &str) -> Option<Grants> {
        self.kept.lock().ok()?.get(person).cloned()
    }

    /// The grants that bind `person` now. `door`: they came in through the public door, or
    /// this call did; with nothing kept, the door's default applies, else the home default.
    pub fn of(&self, person: &str, door: bool) -> Grants {
        self.kept(person).unwrap_or_else(|| if door { Grants::door_default() } else { Grants::home_default() })
    }

    pub fn set(&self, person: &str, grants: Grants) -> Result<(), String> {
        let mut kept = self.kept.lock().map_err(|_| "grants are busy".to_string())?;
        kept.insert(person.to_string(), grants);
        self.save(&kept)
    }

    /// Every kept grant that names a folder in the vault's `Shared/` now names it in the
    /// storage root's `shared/` (`moved_to_shared`). Answers how many people's grants changed.
    pub fn move_to_shared(&self) -> Result<usize, String> {
        let mut kept = self.kept.lock().map_err(|_| "grants are busy".to_string())?;
        let mut changed = 0;
        for grants in kept.values_mut() {
            if let Some(moved) = moved_to_shared(grants) {
                *grants = moved;
                changed += 1;
            }
        }
        if changed > 0 {
            self.save(&kept)?;
        }
        Ok(changed)
    }

    pub fn remove(&self, person: &str) -> Result<(), String> {
        let mut kept = self.kept.lock().map_err(|_| "grants are busy".to_string())?;
        if kept.remove(person).is_some() {
            self.save(&kept)?;
        }
        Ok(())
    }

    fn save(&self, kept: &BTreeMap<String, Grants>) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(kept).map_err(|_| "grants could not be saved".to_string())?;
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(|_| "grants could not be saved".to_string())?;
        }
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, raw).and_then(|_| std::fs::rename(&tmp, &self.file)).map_err(|_| "grants could not be saved".to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn g(shared: Level, home: Level, folders: &[(&str, Level)]) -> Grants {
        Grants {
            storage: StorageGrant { shared, home, folders: folders.iter().map(|(p, m)| Folder { path: p.to_string(), mode: *m }).collect() },
            apps: vec![STORAGE.into()],
        }
    }

    #[test]
    fn the_wire_shape_is_the_contracts() {
        assert!(Grants::home_default().has_app("theater"));
        let text = serde_json::to_value(Grants::door_default()).unwrap();
        assert_eq!(text, serde_json::json!({ "storage": { "shared": "read", "home": "write", "folders": [] }, "apps": ["storage", "theater", "comms", "contacts", "calendar"] }));
        let read: Grants = serde_json::from_value(serde_json::json!({ "storage": { "shared": "read", "folders": [{ "path": "Shared/Photos", "mode": "write" }] }, "apps": ["app:money24"] })).unwrap();
        assert_eq!(read.storage.home, Level::None);
        assert_eq!(read.storage.folders[0].mode, Level::Write);
        assert!(serde_json::from_value::<Grants>(serde_json::json!({ "storage": { "shared": "all" } })).is_err());
    }

    #[test]
    fn shared_and_home_open_as_far_as_granted() {
        let read_only = g(Level::Read, Level::None, &[]);
        assert!(allows(&read_only, "sam", "Shared/a.jpg", Mode::Read, false));
        assert!(!allows(&read_only, "sam", "Shared", Mode::Add, false));
        assert!(!allows(&read_only, "sam", "People/sam/a.txt", Mode::Read, false));
        let full = g(Level::Write, Level::Write, &[]);
        assert!(allows(&full, "sam", "Shared/x", Mode::Change, false));
        assert!(allows(&full, "sam", "People/sam/x", Mode::Change, false));
        assert!(allows(&full, "Sam", "People/sam/x", Mode::Add, false));
        // Someone else's space is never theirs, whatever the grant (may_open says so too).
        assert!(!allows(&full, "sam", "People/alex/x", Mode::Read, false));
        let none = g(Level::None, Level::None, &[]);
        assert!(!allows(&none, "sam", "Shared/a.jpg", Mode::Read, false));
        // The top and the People and Spaces folders are listed, never written.
        assert!(allows(&none, "sam", "", Mode::Read, true) && !allows(&none, "sam", "", Mode::Add, false));
        assert!(allows(&none, "sam", "People", Mode::Read, false) && !allows(&full, "sam", "People", Mode::Add, false));
    }

    #[test]
    fn write_means_write_for_a_person_let_in_through_the_door_too() {
        let full = g(Level::Write, Level::Write, &[("Shared/Trip", Level::Write)]);
        for id in ["Shared/x", "People/sam/x", "Shared/Trip/a.jpg"] {
            assert!(allows(&full, "sam", id, Mode::Add, true), "{id}");
            assert!(allows(&full, "sam", id, Mode::Change, true), "{id}");
        }
        // Read stays read, and nothing outside their grants is reached.
        let read = g(Level::Read, Level::None, &[]);
        assert!(!allows(&read, "sam", "Shared/x", Mode::Change, true));
        assert!(!allows(&full, "sam", "People/alex/x", Mode::Change, true));
    }

    #[test]
    fn folder_grants_open_their_folder_and_only_show_the_way_to_it() {
        let photos = g(Level::None, Level::None, &[("Shared/Photos", Level::Read), ("Spaces/trip", Level::Write)]);
        assert!(allows(&photos, "sam", "Shared/Photos", Mode::Read, true));
        assert!(allows(&photos, "sam", "Shared/Photos/2024/a.jpg", Mode::Read, true));
        assert!(!allows(&photos, "sam", "Shared/Photos/a.jpg", Mode::Add, true));
        assert!(!allows(&photos, "sam", "Shared/PhotosX/a.jpg", Mode::Read, true));
        assert!(!allows(&photos, "sam", "Shared", Mode::Read, true));
        assert!(!allows(&photos, "sam", "Shared/list.txt", Mode::Read, true));
        assert!(allows(&photos, "sam", "Spaces/trip/a", Mode::Add, true));
        assert!(on_the_way(&photos, "sam", "Shared") && on_the_way(&photos, "sam", "") && on_the_way(&photos, "sam", "Spaces"));
        assert!(!on_the_way(&photos, "sam", "Shared/Photos") && !on_the_way(&photos, "sam", "Shared/Other") && !on_the_way(&photos, "sam", "People"));
        // Through the door nothing else is reached: a shared space or administrative storage
        // needs a folder grant there; at home those are left to the box's own rules.
        let shared = g(Level::Write, Level::None, &[]);
        assert!(!allows(&shared, "sam", "Spaces/trip/a", Mode::Read, true));
        assert!(!allows(&shared, "sam", "Projects/plan.txt", Mode::Read, true));
        assert!(allows(&shared, "sam", "Spaces/trip/a", Mode::Read, false));
    }

    #[test]
    fn a_shared_space_opens_for_its_members_with_no_folder_grant_besides() {
        let mine = ["family".to_string()];
        let may = |g: &Grants, spaces: &[String], id: &str, mode: Mode| allows_for(g, "mom", false, None, spaces, id, mode, true);
        let given = Grants::door_default();
        for mode in [Mode::Read, Mode::Add, Mode::Change] {
            assert!(may(&given, &mine, "Spaces/family", mode) && may(&given, &mine, "Spaces/family/a.jpg", mode));
            assert!(!may(&given, &[], "Spaces/family/a.jpg", mode), "not a member");
            assert!(!may(&given, &mine, "Spaces/family-2/a.jpg", mode) && !may(&given, &mine, "Spaces/trip/a.jpg", mode));
        }
        assert!(!may(&given, &mine, "Spaces", Mode::Add), "Spaces itself is listed, never written");
        // The way to it shows, and only to a member.
        assert!(on_the_way_for(&given, "mom", false, None, &mine, "Spaces") && !on_the_way_for(&given, "mom", false, None, &[], "Spaces"));
        // A grant the Owner set on the space still says how far, however its letters are written.
        let look = g(Level::Read, Level::Write, &[("Spaces/family", Level::Read)]);
        for id in ["Spaces/family/a.jpg", "Spaces/Family/a.jpg"] {
            assert!(may(&look, &mine, id, Mode::Read) && !may(&look, &mine, id, Mode::Add), "{id}");
        }
    }

    #[test]
    fn grants_an_admin_sends_are_checked_and_tidied() {
        let raw = g(Level::Read, Level::None, &[("/Shared/Photos/", Level::Read), ("Shared/Photos", Level::Write), ("Shared/Old", Level::None)]);
        let clean = raw.cleaned().unwrap();
        assert_eq!(clean.storage.folders, vec![Folder { path: "Shared/Photos".into(), mode: Level::Write }]);
        for bad in ["", "/", "Shared/../People/alex", "Shared//x", "Shared\\x", "Shared/./x", "Shared/\u{7}"] {
            assert!(g(Level::None, Level::None, &[(bad, Level::Read)]).cleaned().is_err(), "{bad:?}");
        }
        let mut apps = Grants::door_default();
        apps.apps = vec!["storage".into(), "app:money24".into(), "storage".into()];
        assert_eq!(apps.cleaned().unwrap().apps, ["storage", "app:money24"]);
        let mut bad = Grants::door_default();
        bad.apps = vec!["Storage".into()];
        assert!(bad.cleaned().is_err());
    }

    #[test]
    fn each_call_maps_to_one_need() {
        assert_eq!(need_of("/list"), Some(Storage(Read)));
        assert_eq!(need_of("/upload"), Some(Storage(Add)));
        assert_eq!(need_of("/delete"), Some(Storage(Change)));
        assert_eq!(need_of("/people/sam/grants"), Some(Admin));
        assert_eq!(need_of("/people//grants"), None);
        assert_eq!(need_of("/host/list"), Some(Need::Master));
        assert_eq!(need_of("/host/console"), Some(Admin));
        // Theater is watched by whoever was given it; its libraries are an admin's to change.
        assert_eq!(need_of("/theater/play"), Some(Section("theater")));
        for admins in ["/theater/library/add", "/theater/library/update", "/theater/library/remove", "/theater/scan", "/theater/edit", "/theater/subtitles"] {
            assert_eq!(need_of(admins), Some(Admin), "{admins}");
        }
        assert_eq!(need_of("/comms/thread"), Some(Section("comms")));
        assert_eq!(need_of("/contacts/photo"), Some(Section("contacts")));
        // Everything of the box itself stays an admin's.
        for admins in ["/links", "/links/add", "/settings", "/security/log", "/security/global", "/watch", "/clones", "/docked", "/box/stop", "/system", "/sessions", "/door", "/host/terminal/open", "/downloads", "/torrents", "/network", "/network/tests", "/updates", "/updates/install", "/alerts"] {
            assert_eq!(need_of(admins), Some(Admin), "{admins}");
        }
        assert_eq!(need_of("/wallet/items"), Some(Section("wallet")));
        assert_eq!(need_of("/transfers"), Some(Section("transfers")));
        assert_eq!(need_of("/transfers/verify"), Some(Admin));
        assert_eq!(need_of("/backups"), Some(Storage(Read)));
        assert_eq!(need_of("/backups/new"), Some(Storage(Add)));
        assert_eq!(need_of("/backups/0a1b/verify"), Some(Storage(Add)));
        assert_eq!(need_of("/door/apps/decide"), Some(Admin));
        assert_eq!(need_of("/doorway"), None);
        assert_eq!(need_of("/nothing"), None);
        assert_eq!(need_of("/my-activity"), Some(Anyone));
        for lock in ["/lock", "/lock/unlock", "/lock/ticket", "/lock/upload"] {
            assert_eq!(need_of(lock), Some(Admin), "{lock}");
        }
        // The door's own calls; every other call on the door is mapped by need_of.
        assert_eq!(door_need_of("/signout"), Some(Anyone));
        assert_eq!(door_need_of("/apps/money24/approval"), Some(Anyone));
        assert_eq!(door_need_of("/upload"), None);
    }

    #[test]
    fn narrowing_and_summarizing_grants() {
        let base = Grants {
            storage: StorageGrant { shared: Level::Write, home: Level::None, folders: vec![Folder { path: "Shared/Photos".into(), mode: Level::Read }] },
            apps: vec![STORAGE.into(), "app:money24".into()],
        };
        assert!(!narrowed(&base, &base));
        // Widening is not narrowing.
        let mut wider = base.clone();
        wider.storage.home = Level::Read;
        wider.apps.push("calendar".into());
        assert!(!narrowed(&base, &wider));
        // Lowering shared or removing an app IS narrowing.
        let mut less_shared = base.clone();
        less_shared.storage.shared = Level::Read;
        assert!(narrowed(&base, &less_shared));
        let mut less_app = base.clone();
        less_app.apps.retain(|a| a != "app:money24");
        assert!(narrowed(&base, &less_app));
        // Removing a folder that is NOT covered by shared IS narrowing.
        let with_space = Grants {
            storage: StorageGrant { shared: Level::None, home: Level::None, folders: vec![Folder { path: "Spaces/trip".into(), mode: Level::Write }] },
            apps: vec![STORAGE.into()],
        };
        let mut less_folder = with_space.clone();
        less_folder.storage.folders[0].mode = Level::Read;
        assert!(narrowed(&with_space, &less_folder));

        let registry = vec![
            crate::door::apps::App { id: "money24".into(), title: "Money24".into(), upstream: "http://127.0.0.1:8025".into(), sensitive: true, owner_only: false },
            crate::door::apps::App { id: "notes".into(), title: "Notes".into(), upstream: "http://127.0.0.1:8026".into(), sensitive: false, owner_only: false },
        ];
        let mut preset = Grants::door_default();
        preset.apps.push("app:money24".into());
        assert_eq!(
            summarize(&preset, &registry),
            vec!["Shared folder: view and download", "Your own folder: add files", "Theater", "Comms", "Contacts", "Calendar", "Money24 (needs approval of each device)"]
        );
    }

    #[test]
    fn the_store_keeps_grants_and_falls_back_to_the_right_default() {
        let file = std::env::temp_dir().join(format!("castled-grants-{}", crate::random_hex(6))).join("grants.json");
        let store = Store::open(file.clone());
        assert_eq!(store.of("sam", true), Grants::door_default());
        assert_eq!(store.of("sam", false), Grants::home_default());
        let mine = g(Level::Read, Level::Read, &[]);
        store.set("sam", mine.clone()).unwrap();
        assert_eq!(Store::open(file.clone()).of("sam", true), mine);
        store.remove("sam").unwrap();
        assert_eq!(Store::open(file.clone()).kept("sam"), None);
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }
}

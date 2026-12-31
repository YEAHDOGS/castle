//! castled -- the Castle box daemon.
//!
//! One small HTTP API over one directory (the vault). Every Castle client -- web, desktop,
//! Android, iOS -- talks to this and nothing else, so no client needs Samba or any other
//! file-sharing protocol. Samba can still export the same directory for people who want a
//! mapped drive; that is an extra, not the way the apps work.
//!
//! Safety rules this file keeps:
//!   * Listens on this machine only unless told otherwise (--bind).
//!   * Every call except /api/v1/hello, play links, presence reports and machine reports
//!     needs the box token (Authorization: Bearer ...). A presence node reports with its own
//!     key, and so does a watched machine; neither key can do anything else (see presence.rs
//!     and watch.rs).
//!   * A path can never leave the vault: names are validated and symlinks are refused.
//!   * Uploads stream to a temp file and are renamed into place, so a dropped connection
//!     never leaves half a file where a whole one is expected.

mod breaks;
mod setup;
mod runs;
mod access;
mod audit;
mod backup_send;
mod backups;
mod stars;
mod stable_proxy;
mod addons;
mod host_updates;
mod activity;
mod ai;
mod arcade;
mod arcade_here;
mod arcade_stream;
mod bucket;
mod calendar;
mod changes;
mod clones;
mod comms;
mod console;
mod contacts;
mod convert;
mod deployments;
mod dns;
mod docked;
mod door;
mod download;
mod downloads;
mod core_folders;
mod drives;
mod fscrypt;
mod global;
mod grants;
mod home;
mod homes;
mod host;
mod inside;
mod inventory;
mod jobs;
mod youtube;
mod landing;
mod layout;
mod links;
mod lock;
mod lookup;
mod master;
#[cfg(test)]
mod master_tests;
#[cfg(test)]
mod isolation_tests;
#[cfg(test)]
mod member_tests;
#[cfg(test)]
mod storage_tests;
mod mcp;
mod my_activity;
mod media_tags;
mod network;
mod notices;
mod owner;
mod parts;
mod people;
mod phoenix;
mod places;
mod presence;
mod relay;
mod results;
mod release;
mod rules;
mod sample;
mod saves;
mod script;
mod security;
mod service_paths;
mod sessions;
mod sites;
mod space;
mod spaces;
mod steam;
mod storage;
mod sums;
mod stream;
mod system;
mod tailnet;
mod tcp_owner;
mod theater;
mod transfers;
mod torrents;
mod totp;
mod wallet;
mod touch;
mod lockdown;
mod watch;
mod wiki;
mod winservice;
mod writers;

use std::{
    collections::BTreeSet,
    net::SocketAddr,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, RwLock},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Extension, Path as UrlPath, Query, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};
use subtle::ConstantTimeEq;
use tokio::io::AsyncWriteExt;
use tower_http::{
    cors::CorsLayer,
    services::{ServeDir, ServeFile},
};

const DEFAULT_BIND: &str = "127.0.0.1:8787";
/// Where the box's terminal and screen listen (os/tools/castle/box/castle-console.socket and
/// castle-screen.socket); CASTLE_CONSOLE_SOCKET and CASTLE_SCREEN_SOCKET change them.
const DEFAULT_CONSOLE_SOCKET: &str = "/run/castle/console.sock";
const DEFAULT_SCREEN_SOCKET: &str = "/run/castle/screen.sock";
/// The torrents desktop's screen (castle-torrent.service); CASTLE_TORRENTS_SCREEN_SOCKET
/// changes it.
const DEFAULT_TORRENTS_SCREEN_SOCKET: &str = "/run/castle-torrent-screen/vnc.sock";
/// When the box stops, how long open connections get to finish before it stops anyway.
const CONNECTION_GRACE: std::time::Duration = std::time::Duration::from_secs(5);
/// For `cargo run` in castled/ this is app/data/castle, which git ignores. The desktop app
/// and start.sh always pass --data (the vault the owner chose, ~/Castle by default).
const DEFAULT_DATA_DIR: &str = "../app/data/castle";
/// Everything the daemon keeps for itself lives here, hidden from every listing.
const META_DIR: &str = ".castle";
const TRASH_PREFIX: &str = "trash:";
const MAX_NAME_LEN: usize = 255;
/// A tree walk stops here so one huge vault cannot stall the box.
const MAX_TREE_NODES: usize = 50_000;
/// Origins the app runs on when the daemon is not the one serving it: the Vite dev server
/// and the Tauri webviews (desktop, Android, iOS).
const APP_ORIGINS: [&str; 5] = [
    "http://localhost:1420",
    "http://127.0.0.1:1420",
    "tauri://localhost",
    "http://tauri.localhost",
    "https://tauri.localhost",
];
const WINDOWS_RESERVED: [&str; 22] = [
    "CON", "PRN", "AUX", "NUL", "COM1", "COM2", "COM3", "COM4", "COM5", "COM6", "COM7", "COM8",
    "COM9", "LPT1", "LPT2", "LPT3", "LPT4", "LPT5", "LPT6", "LPT7", "LPT8", "LPT9",
];

struct AppState {
    /// The vault: Castle's own state (`.castle`) and each person's Private space. Files
    /// people keep live under the storage root (`files`) once one is set.
    root: PathBuf,
    /// The storage root and each person's folder in it (storage.rs). None set: files live in
    /// the vault, as before.
    files: storage::Files,
    /// Replaced when the token is rotated from the Security screen.
    token: RwLock<String>,
    security: security::Security,
    /// Every call the box answers, kept by day (see access.rs).
    access: Arc<access::Access>,
    /// What happened to the box itself: starts, shutdowns, power cuts, network, updates,
    /// sign-ins (see global.rs). Also tells watching apps when the box goes.
    global: Arc<global::Global>,
    /// Links and Downloads: files the box downloads for people (see downloads.rs).
    downloader: Arc<downloads::Downloads>,
    /// Torrents: the box's sealed qBittorrent, run from Castle (see torrents.rs).
    torrents: Arc<torrents::Torrents>,
    /// Every upload, download and box download: what is moving now, and the history that
    /// is kept for good (see transfers.rs).
    transfers: Arc<transfers::Transfers>,
    /// Settings > Add-ons: outside software Castle uses (see addons.rs).
    addons: Arc<addons::Addons>,
    /// Home > Specs > Updates: explicit OS update checks, changelogs and applies (see host_updates.rs).
    host_updates: Arc<host_updates::HostUpdates>,
    /// One per signed-in device (see sessions.rs).
    sessions: sessions::Sessions,
    /// The people on this box and their passwords (see people.rs).
    people: people::People,
    /// Shared spaces with chosen members, and share links (see spaces.rs).
    spaces: spaces::Spaces,
    /// Who has Master turned on, on which device (see master.rs).
    master: master::Master,
    /// The Owner's Lock (lock.rs).
    lock: Arc<lock::Lock>,
    /// The kernel's file encryption under each person's space, on a box set up for it
    /// (fscrypt.rs). Off everywhere else: nothing of it runs.
    fscrypt: fscrypt::Keeper,
    /// The box's storage layout (/castle, /var/lib/castle, /opt/castle), when it was started
    /// with --layout (see layout.rs).
    layout: Option<layout::Layout>,
    /// Where each person's home of links is kept (/home), when the box was started with
    /// --homes (see home.rs). None: no homes.
    home_root: Option<PathBuf>,
    /// Download links: files and zips a browser saves by itself (see download.rs).
    downloads: download::Downloads,
    /// What changed in the watched folders, day by day (see changes.rs).
    changes: changes::Changes,
    /// Each person's stars (stars.rs).
    stars: stars::Stars,
    /// What each person is told about as it happens (notices.rs).
    notices: notices::Notices,
    /// Each docked phone's saved tasks (docked/tasks.rs).
    docked_tasks: docked::tasks::Store,
    /// When Castle last used each docked phone from afar (docked/used.rs).
    docked_used: docked::used::Used,
    /// Set when the daemon was started with --clonewars, or when Clones was turned on later.
    clones: RwLock<Option<Arc<clones::Clones>>>,
    /// Set when the daemon was started with --arcade, or when Arcade was turned on later.
    arcade: RwLock<Option<Arc<arcade::Arcade>>>,
    network: network::Network,
    system: system::System,
    saves: saves::Saves,
    /// Games lent to another computer to play there (see arcade_here.rs).
    here: arcade_here::Here,
    /// The game the castle plays itself, shown on another screen (see arcade_stream.rs).
    stream: arcade_stream::Stream,
    /// What Wikipedia said about each game, so a game is looked up once.
    game_notes: wiki::Shelf,
    /// The rest of this computer, for Storage's "../". None when it is not allowed: the box
    /// can be reached from other machines and was not started with --host-files.
    host: Option<host::Host>,
    /// What may be done in each folder: sealed, add only or open (see rules.rs).
    rules: Arc<rules::Rules>,
    /// Copies running in the background (see jobs.rs).
    jobs: jobs::Jobs,
    /// The computer's drives, and when each was plugged in.
    drives: drives::Drives,
    /// Films, shows, music, photos and videos from folders on this computer.
    theater: theater::Theater,
    /// Each person's address book.
    contacts: contacts::Contacts,
    /// Each person's events.
    calendar: calendar::Calendar,
    /// Each person's texts, calls, email and chats.
    comms: comms::Comms,
    /// A cloud bucket shown in Storage beside the vault (see bucket.rs).
    bucket: bucket::Bucket,
    /// Each person's saved pages from the internet.
    links: links::Links,
    /// Radar nodes on the walls, and what they see (see presence.rs).
    presence: presence::Presence,
    /// Steam games kept for every PC in the home.
    steam: Arc<steam::SteamCache>,
    /// Websites served from folders in the vault, each on its own port (see sites.rs).
    sites: Arc<sites::Sites>,
    /// What was installed, updated or set to run on the box and the machines that report to
    /// it, and when, where, how and by whom (see watch.rs).
    watch: Arc<watch::Watch>,
    /// Where the box's DNS server listens, once it does.
    dns: Mutex<Option<SocketAddr>>,
    /// DOGS AI's server, which the AI section shows.
    ai: ai::Ai,
    /// Phoenix's engine: the cleaner and the set-up of a fresh Windows PC (see phoenix.rs).
    phoenix: phoenix::Phoenix,
    /// Deployments: plans of person steps and machine steps, and their runs (see deployments.rs).
    deployments: Arc<deployments::Deployments>,
    /// The content policy sent with every answer (see harden).
    policy: HeaderValue,
    /// The box's terminal and screen, carried to the app (see relay.rs).
    relays: Arc<relay::Relays>,
    /// What the daemon was started with, for the app's Settings screen.
    listen: String,
    loopback: bool,
    /// Other names the box answers to while it listens on this computer only (--names).
    names: Vec<String>,
    /// Serialises writes to settings.json.
    settings: Mutex<()>,
    /// Where the vault may be moved to, when the box was started with --places and --state.
    places: Option<places::Places>,
    /// The chosen place that was not there at start (an unplugged drive), if any.
    missing_place: Option<String>,
    /// Told when the box is asked to stop (POST /box/stop).
    stop: tokio::sync::Notify,
    /// The public door (door.rs), when the box was started with CASTLE_DOOR_NAME.
    door: Option<Arc<door::Door>>,
    /// What each person may reach (grants.rs).
    grants: grants::Store,
    /// What Castle may touch on this computer (setup.rs), as read at start.
    setup: setup::Setup,
    /// Built web app directory (--web / CASTLE_WEB_DIR), served on both the private box and the public door.
    web_dir: Option<PathBuf>,
    /// Uploads arriving in pieces (parts.rs).
    parts: parts::Parts,
    /// Backup jobs: each its starter's alone, with their history (backups.rs).
    backups: Arc<backups::Backups>,
}

type Shared = Arc<AppState>;

impl AppState {
    /// Ends every link a session asked for (play links, download links): it signed out.
    fn end_links_of(&self, session: &str) {
        self.lock.end_session(session);
        self.theater.end_links_of(session);
        self.downloads.end_links_of(session);
        self.relays.close_owner(session);
        self.stream.close_owner(session);
        // A session ended: whoever has no device signed in any more has their folder closed.
        self.fscrypt.settle(|| self.sessions.space_holders());
    }
}

// ---------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------

#[derive(Debug)]
struct ApiError(StatusCode, String);

impl ApiError {
    fn bad(msg: &str) -> Self {
        Self(StatusCode::BAD_REQUEST, msg.into())
    }
    fn not_found() -> Self {
        Self(StatusCode::NOT_FOUND, "not found".into())
    }
    fn conflict(msg: &str) -> Self {
        Self(StatusCode::CONFLICT, msg.into())
    }
}

impl From<std::io::Error> for ApiError {
    fn from(e: std::io::Error) -> Self {
        match e.kind() {
            std::io::ErrorKind::NotFound => Self::not_found(),
            std::io::ErrorKind::PermissionDenied => {
                Self(StatusCode::FORBIDDEN, "This computer will not let Castle open that.".into())
            }
            std::io::ErrorKind::AlreadyExists => Self::conflict("that name is already taken"),
            std::io::ErrorKind::DirectoryNotEmpty => Self::conflict("that folder is not empty"),
            // The detail goes to the box's own log, not to whoever is calling.
            _ => {
                eprintln!("[castled] io error: {e}");
                Self(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into())
            }
        }
    }
}

impl IntoResponse for ApiError {
    fn into_response(self) -> Response {
        (self.0, Json(serde_json::json!({ "error": self.1 }))).into_response()
    }
}

type ApiResult<T> = Result<T, ApiError>;

// ---------------------------------------------------------------------------------------
// Paths: the only way a request turns into a location on disk
// ---------------------------------------------------------------------------------------

/// A file or folder name the vault accepts. Deliberately strict: it has to be safe on
/// Linux (the box) and on Windows (where this is developed and tested).
fn valid_name(name: &str) -> bool {
    if name.is_empty() || name.len() > MAX_NAME_LEN || name.starts_with('.') {
        return false;
    }
    if name.ends_with(' ') || name.ends_with('.') {
        return false;
    }
    if name.chars().any(|c| c.is_control() || r#"/\:*?"<>|"#.contains(c)) {
        return false;
    }
    let stem = name.split('.').next().unwrap_or("").to_ascii_uppercase();
    !WINDOWS_RESERVED.contains(&stem.as_str())
}

/// Splits a vault id ("Photos/2026/a.jpg", or "" for the top) into validated names.
fn split_id(id: &str) -> ApiResult<Vec<&str>> {
    if id.is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = id.split('/').collect();
    if parts.iter().all(|p| valid_name(p)) {
        Ok(parts)
    } else {
        Err(ApiError::bad("invalid path"))
    }
}

// A Windows junction is a reparse point too, but is_symlink alone misses it.
fn storage_link(meta: &std::fs::Metadata) -> bool {
    #[cfg(windows)]
    {
        use std::os::windows::fs::MetadataExt;
        const FILE_ATTRIBUTE_REPARSE_POINT: u32 = 0x400;
        meta.file_attributes() & FILE_ATTRIBUTE_REPARSE_POINT != 0
    }
    #[cfg(not(windows))]
    meta.file_type().is_symlink()
}

/// Turns a vault id into a real path, refusing any symlink along the way so a link planted
/// in the vault cannot point a request at the rest of the disk.
fn resolve(root: &Path, id: &str) -> ApiResult<PathBuf> {
    let mut path = root.to_path_buf();
    for part in split_id(id)? {
        path.push(part);
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if storage_link(&meta) => return Err(ApiError::bad("invalid path")),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(path)
}

/// Links can change while an upload is in flight or a player holds a download ticket.
/// Walk from a configured root again before using the previously authorised location.
fn recheck_storage(st: &AppState, path: &Path) -> ApiResult<()> {
    // The deepest configured root holding it: the storage root may be inside the places folder.
    let roots = [Some(st.root.clone()), st.places.as_ref().map(|p| p.places.clone()), st.files.root()];
    let root = &roots.into_iter().flatten().filter(|r| path.starts_with(r)).max_by_key(|r| r.components().count()).ok_or_else(ApiError::not_found)?;
    let relative = path.strip_prefix(root).map_err(|_| ApiError::not_found())?;
    let parts: Option<Vec<_>> = relative.iter().map(|s| s.to_str()).collect();
    resolve(root, &parts.ok_or_else(ApiError::not_found)?.join("/"))?;
    Ok(())
}

fn member_ticket(st: &AppState, session: &str) -> bool {
    !session.is_empty() && !st.sessions.get(session).and_then(|s| st.people.get(&s.person)).is_some_and(|p| p.is_admin())
}

fn join_id(parent: &str, name: &str) -> String {
    if parent.is_empty() { name.to_string() } else { format!("{parent}/{name}") }
}

fn parent_of(id: &str) -> &str {
    id.rsplit_once('/').map(|(p, _)| p).unwrap_or("")
}

fn name_of(id: &str) -> &str {
    id.rsplit_once('/').map(|(_, n)| n).unwrap_or(id)
}

/// "report.pdf" -> "report (2).pdf" when the first name is taken. Nothing is ever
/// overwritten by an upload, a new folder, or a restore.
fn free_name(dir: &Path, name: &str) -> String {
    if !dir.join(name).exists() {
        return name.to_string();
    }
    let (stem, ext) = match name.rsplit_once('.') {
        Some((s, e)) if !s.is_empty() => (s, format!(".{e}")),
        _ => (name, String::new()),
    };
    (2..)
        .map(|n| format!("{stem} ({n}){ext}"))
        .find(|candidate| !dir.join(candidate).exists())
        .expect("an unused name exists")
}

/// Writes a file the box keeps for itself, through a temporary file, but only when what is
/// in it would change. The vault is often on a drive with an activity light, and a box that
/// rewrites the same bytes on a timer keeps that light blinking and the disk from resting.
/// True when the file holds `bytes` afterwards.
pub(crate) fn write_if_changed(file: &Path, bytes: &[u8]) -> bool {
    if std::fs::read(file).is_ok_and(|now| now == bytes) {
        return true;
    }
    if let Some(dir) = file.parent() {
        let _ = std::fs::create_dir_all(dir);
    }
    let tmp = file.with_extension(format!("tmp-{}", random_hex(4)));
    if std::fs::write(&tmp, bytes).is_err() {
        return false;
    }
    std::fs::rename(&tmp, file).is_ok() || {
        let _ = std::fs::remove_file(&tmp);
        false
    }
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the operating system provides randomness");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

// ---------------------------------------------------------------------------------------
// Nodes: what the apps see
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Clone)]
#[serde(rename_all = "camelCase")]
struct Node {
    id: String,
    name: String,
    kind: &'static str,
    parent_id: String,
    mime: String,
    size: u64,
    modified: u64,
    starred: bool,
    trashed: bool,
    shared: bool,
    /// A folder's type: sealed, add or open (rules.rs). On a file, the type of its folder.
    rule: &'static str,
    /// Where a tile at My Drive's top really is on the disk (storage.rs).
    #[serde(skip_serializing_if = "Option::is_none")]
    place: Option<String>,
    /// A tile at My Drive's top: "folder", "backups" or "shared".
    #[serde(skip_serializing_if = "Option::is_none")]
    tile: Option<&'static str>,
}

fn millis(t: SystemTime) -> u64 {
    t.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn node_from(st: &AppState, id: &str, meta: &std::fs::Metadata) -> Node {
    let is_dir = meta.is_dir();
    // A vault path has no links in it (`resolve` refuses them), so where it is written is
    // where it is.
    let folder = base_of(st, id).join(if is_dir { id } else { parent_of(id) });
    describe_node(id, meta, st.rules.kind_of(&folder))
}

fn describe_node(id: &str, meta: &std::fs::Metadata, rule: rules::Kind) -> Node {
    let is_dir = meta.is_dir();
    Node {
        rule: rule.name(),
        id: id.to_string(),
        name: name_of(id).to_string(),
        kind: if is_dir { "folder" } else { "file" },
        parent_id: parent_of(id).to_string(),
        mime: if is_dir {
            String::new()
        } else {
            crate::mime_of(name_of(id))
        },
        size: if is_dir { 0 } else { meta.len() },
        modified: meta.modified().map(millis).unwrap_or(0),
        // Stars are each person's own: the handler marks the asker's (mark_stars).
        starred: false,
        trashed: false,
        shared: false,
        place: None,
        tile: None,
    }
}

fn stat_node(st: &AppState, id: &str) -> ApiResult<Node> {
    let meta = std::fs::symlink_metadata(resolve_id(st, id)?)?;
    Ok(node_from(st, id, &meta))
}

/// The storage root, when one is set and `id` lives under it (`user/...`, `shared/...`).
fn root_of(st: &AppState, id: &str) -> Option<PathBuf> {
    let top = id.split('/').next().unwrap_or("");
    if top == storage::USER_DIR || top == storage::SHARED_DIR { st.files.root() } else { None }
}

/// Where the id `id` is resolved from: the storage root for its folders, the vault for
/// everything else.
fn base_of(st: &AppState, id: &str) -> PathBuf {
    root_of(st, id).unwrap_or_else(|| st.root.clone())
}

/// `resolve` against wherever `id` lives (see storage.rs).
fn resolve_id(st: &AppState, id: &str) -> ApiResult<PathBuf> {
    if root_of(st, id).is_some() {
        root_ready(st)?;
    }
    resolve(&base_of(st, id), id)
}

/// Refuses while the storage root's drive is not there (storage.rs `ready`): nothing is
/// shown from, or made on, the empty folder it is mounted on.
fn root_ready(st: &AppState) -> ApiResult<()> {
    if st.files.is_ready() { Ok(()) } else { Err(ApiError(StatusCode::SERVICE_UNAVAILABLE, "the drive everyone's files are on is not there now: plug it in (or mount it) and try again".into())) }
}

/// Whether nothing new may be made in `parent`, or moved into it: My Drive's top, `user/`
/// and a person's own folder once there is a storage root (only the eight folders are
/// shown); the vault's top and People without Master before.
fn closed_parent(st: &AppState, who: &Who, parent: &str) -> ApiResult<()> {
    if st.files.root().is_some() && storage::is_closed_parent(parent) {
        return Err(ApiError(StatusCode::FORBIDDEN, "open one of the folders first: things are kept inside them".into()));
    }
    if (parent.is_empty() || parent == PEOPLE_DIR) && !who.master {
        return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
    }
    Ok(())
}

/// Folders that stay where they are: People, Shared and Spaces and the folders in People and
/// Spaces, and with a storage root `user/`, each person's folder, `shared/` and their eight.
fn stays_put(st: &AppState, id: &str) -> bool {
    id.is_empty()
        || [PEOPLE_DIR, SHARED_DIR, SPACES_DIR].contains(&id)
        || parent_of(id) == PEOPLE_DIR
        || parent_of(id) == SPACES_DIR
        || (st.files.root().is_some() && storage::is_kept_folder(id))
}

/// My Drive's top once there is a storage root: the person's eight folders and the shared
/// folder, each with where it really is. Nothing else of the vault shows there; a person's
/// Private space (`People/<id>`) is opened from its own place in the app.
fn root_tiles(st: &AppState, who: &Who, root: &Path, every: bool) -> ApiResult<Vec<Node>> {
    root_ready(st)?;
    let mut out = Vec::new();
    let tile = |id: String, name: &str, kind: &'static str, out: &mut Vec<Node>| -> ApiResult<()> {
        if !may_see(who, &id) {
            return Ok(());
        }
        let path = resolve(root, &id)?;
        if !path.is_dir() {
            // Made when missing: every person always has all of them.
            let _ = std::fs::create_dir_all(&path);
        }
        let Ok(meta) = std::fs::symlink_metadata(&path) else { return Ok(()) };
        let mut node = node_from(st, &id, &meta);
        node.name = name.to_string();
        node.parent_id = String::new();
        node.place = (!who.door || who.admin).then(|| disk_text(&path));
        node.tile = Some(kind);
        out.push(node);
        Ok(())
    };
    if let Some(folder) = &who.folder {
        // The folders the person hid are left out of the top, unless `every` (a search, the
        // space used): they are still there.
        let names = if every { storage::FOLDERS.to_vec() } else { st.files.visible_folders(&who.person) };
        for name in names {
            let kind = if name == storage::BACKUPS { "backups" } else { "folder" };
            tile(format!("{}/{folder}/{name}", storage::USER_DIR), name, kind, &mut out)?;
        }
    }
    // The Owner's: the folders of people who were removed, named so, until they are cleared.
    for folder in &who.removed {
        let id = format!("{}/{folder}", storage::USER_DIR);
        if root.join(storage::USER_DIR).join(folder).is_dir() {
            tile(id, &format!("{folder} (removed)"), "folder", &mut out)?;
        }
    }
    tile(storage::SHARED_DIR.to_string(), "Shared", "shared", &mut out)?;
    Ok(out)
}

/// Children of one folder. Hidden names (the daemon's own folder included) and symlinks
/// are skipped, never listed.
fn list_dir(st: &AppState, who: &Who, id: &str) -> ApiResult<Vec<Node>> {
    if !may_list(who, id) {
        return Err(ApiError(StatusCode::FORBIDDEN, not_open_reason(id).into()));
    }
    if id.is_empty() {
        if let Some(root) = st.files.root() {
            return root_tiles(st, who, &root, false);
        }
    }
    let dir = resolve_id(st, id)?;
    let entries = match std::fs::read_dir(dir) {
        // Their own folder, not made yet: nothing is in it, and nothing is wrong.
        Err(e) if e.kind() == std::io::ErrorKind::NotFound && id == format!("{PEOPLE_DIR}/{}", who.person) => return Ok(Vec::new()),
        entries => entries?,
    };
    let mut out = Vec::new();
    for entry in entries {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_string) else { continue };
        if !valid_name(&name) {
            continue;
        }
        let meta = entry.metadata()?;
        if storage_link(&meta) {
            continue;
        }
        let child = join_id(id, &name);
        if !may_see(who, &child) {
            continue;
        }
        let mut node = node_from(st, &child, &meta);
        if node.kind == "file" && in_sealed_space(who, &child) && space::is_sealed_file(&entry.path()) {
            node.size = space::plain_len(node.size);
        }
        out.push(node);
    }
    Ok(out)
}

/// Everything below `id` that `who` may open; other people's folders are listed, never
/// walked into.
fn walk(st: &AppState, who: &Who, id: &str, out: &mut Vec<Node>) -> ApiResult<()> {
    let nodes = match st.files.root().filter(|_| id.is_empty()) {
        // Folders hidden from My Drive's top are still searched and counted.
        Some(root) => root_tiles(st, who, &root, true)?,
        None => list_dir(st, who, id)?,
    };
    for node in nodes {
        if out.len() >= MAX_TREE_NODES {
            return Ok(());
        }
        let is_folder = node.kind == "folder";
        let child = node.id.clone();
        out.push(node);
        if is_folder && may_list(who, &child) {
            walk(st, who, &child, out)?;
        }
    }
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Trash: a delete you can take back
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct TrashRecord {
    /// Vault id the item had before it was trashed.
    path: String,
    deleted: u64,
}

/// Where trash records are kept (always the vault's `.castle`), and what was deleted from
/// the vault.
fn trash_dir(st: &AppState) -> PathBuf {
    st.root.join(META_DIR).join("trash")
}

/// A pre-root trash record still has its payload in the vault. Keep using that slot
/// even if its original id now belongs to the storage root.
fn trash_slot(st: &AppState, key: &str, id: &str) -> ApiResult<PathBuf> {
    let vault_slot = trash_dir(st).join(key);
    match std::fs::symlink_metadata(&vault_slot) {
        Ok(meta) if meta.is_dir() => return Ok(vault_slot),
        Ok(_) => return Err(ApiError::bad("invalid trash folder")),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(e.into()),
    }
    let Some(root) = root_of(st, id) else { return Ok(vault_slot) };
    root_ready(st)?;
    let bin = root.join(storage::TRASH_DIR);
    for dir in [&bin, &bin.join(key)] {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if !meta.is_dir() => return Err(ApiError::bad("invalid trash folder")),
            Err(e) if e.kind() != std::io::ErrorKind::NotFound => return Err(e.into()),
            _ => {}
        }
    }
    Ok(bin.join(key))
}

impl TrashRecord {
    fn restore_id(&self, st: &AppState) -> String {
        if st.files.root().is_some() {
            if let Some(rest) = self.path.strip_prefix("Shared/") {
                return format!("{}/{rest}", storage::SHARED_DIR);
            }
        }
        self.path.clone()
    }
}

/// A trash key is the random hex this daemon generated; anything else is refused before it
/// touches a path.
fn trash_key(id: &str) -> ApiResult<&str> {
    let key = id.strip_prefix(TRASH_PREFIX).ok_or_else(|| ApiError::bad("not a trash item"))?;
    if key.len() == 32 && key.chars().all(|c| c.is_ascii_hexdigit()) {
        Ok(key)
    } else {
        Err(ApiError::bad("invalid trash item"))
    }
}

fn read_trash_record(st: &AppState, key: &str) -> ApiResult<TrashRecord> {
    let raw = std::fs::read(trash_dir(st).join(format!("{key}.json")))?;
    serde_json::from_slice(&raw).map_err(|_| ApiError::bad("damaged trash record"))
}

fn list_trash(st: &AppState, who: &Who) -> ApiResult<Vec<Node>> {
    let dir = trash_dir(st);
    let mut out = Vec::new();
    for entry in std::fs::read_dir(&dir)? {
        let entry = entry?;
        // One record per trashed item; the item itself is kept where `trash_slot` says.
        let Some(key) = entry.file_name().to_str().and_then(|n| n.strip_suffix(".json")).map(str::to_string) else { continue };
        if trash_key(&format!("{TRASH_PREFIX}{key}")).is_err() {
            continue;
        }
        let Ok(record) = read_trash_record(st, &key) else { continue };
        let id = record.restore_id(st);
        if !may_open(who, &id) {
            continue;
        }
        let Ok(slot) = trash_slot(st, &key, &record.path) else { continue };
        let Ok(meta) = std::fs::symlink_metadata(slot.join(name_of(&record.path))) else {
            continue;
        };
        let mut node = node_from(st, &id, &meta);
        node.id = format!("{TRASH_PREFIX}{key}");
        node.trashed = true;
        node.starred = false;
        node.modified = record.deleted;
        out.push(node);
    }
    Ok(out)
}

// ---------------------------------------------------------------------------------------
// Stars
// ---------------------------------------------------------------------------------------

fn stars_file(root: &Path) -> PathBuf {
    root.join(META_DIR).join("stars.json")
}

/// Keeps stars attached when an item (and everything under it) moves, and drops them when
/// it goes away (`to` is None), for everyone who starred it.
fn retarget_stars(st: &AppState, from: &str, to: Option<&str>) -> ApiResult<()> {
    Ok(st.stars.moved(stars::Place::Vault, from, to)?)
}

/// Marks what `who` starred among `nodes`: stars are each person's own (stars.rs).
fn mark_stars(st: &AppState, who: &Who, nodes: &mut [Node]) {
    let mine = st.stars.mine(&who.person);
    for n in nodes {
        n.starred = mine.vault.contains(&n.id);
    }
}

fn mark_host_stars(st: &AppState, who: &Who, nodes: &mut [host::HostNode]) {
    let mine = st.stars.mine(&who.person);
    for n in nodes {
        n.starred = mine.host.contains(&n.id);
    }
}

fn starred_node(st: &AppState, who: &Who, mut node: Node) -> Node {
    mark_stars(st, who, std::slice::from_mut(&mut node));
    node
}

fn starred_host_node(st: &AppState, who: &Who, mut node: host::HostNode) -> host::HostNode {
    mark_host_stars(st, who, std::slice::from_mut(&mut node));
    node
}

// ---------------------------------------------------------------------------------------
// Handlers
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct PathQuery {
    #[serde(default)]
    path: String,
}

#[derive(Deserialize)]
struct IdQuery {
    id: String,
}

#[derive(Deserialize)]
struct IdBody {
    id: String,
}

#[derive(Deserialize)]
struct MkdirBody {
    #[serde(default)]
    parent: String,
    name: String,
}

#[derive(Deserialize)]
struct RenameBody {
    id: String,
    name: String,
}

#[derive(Deserialize)]
struct MoveBody {
    id: String,
    #[serde(default)]
    target: String,
}

#[derive(Deserialize)]
struct UploadQuery {
    #[serde(default)]
    parent: String,
    name: String,
    /// What the sender says it is sending, when it knows: a file that arrives otherwise is
    /// refused with 422 and nothing is added (vault and box folder uploads look at these).
    #[serde(default)]
    size: Option<u64>,
    #[serde(default)]
    sha256: Option<String>,
    /// Files sent together (a dropped folder) share a batch id and the folder's name, so
    /// the transfer history can show them as one (transfers.rs).
    #[serde(default)]
    batch: String,
    #[serde(default, rename = "batchName")]
    batch_name: String,
    /// The backup job this file is for (backups.rs): its transfer is then its person's alone.
    #[serde(default)]
    job: String,
}

async fn hello(State(st): State<Shared>) -> Json<serde_json::Value> {
    Json(serde_json::json!({
        "name": "castle",
        "version": env!("CARGO_PKG_VERSION"),
        "build": release::built(),
        "auth": "token",
        // The token is traded for a session of the device's own (POST /session/start).
        "sessions": true,
        // The sealed channel's identity key and its code (door/seal.rs). An app pins it only
        // when it heard this straight from the box (this computer, the home network, the
        // tailnet), never through castle.dogs.red.
        "seal": st.door.as_ref().map(|d| d.seal.about(&d.config.name)).unwrap_or(serde_json::Value::Null),
    }))
}

async fn list(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<Node>>> {
    if q.path.starts_with(core_folders::PREFIX) {
        return tokio::task::spawn_blocking(move || core_folders::list(&st, &who, &q.path).map(Json))
            .await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    }
    let mut nodes = list_dir(&st, &who, &q.path)?;
    mark_stars(&st, &who, &mut nodes);
    Ok(Json(nodes))
}

#[derive(Deserialize)]
struct FindTextQuery {
    /// The vault folder to look in; empty for all of it the asker may open.
    #[serde(default)]
    path: String,
    #[serde(default)]
    q: String,
}

/// Finds text files in the vault that hold every word asked for (inside.rs), among those the
/// asker may open: their own space (opened with their key when it is encrypted, and passed
/// over while it is locked on this device), Shared, their shared spaces, and for an admin the
/// rest. The trash is not searched.
async fn find_text(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<FindTextQuery>) -> ApiResult<Json<inside::Answer>> {
    let words = inside::words(&q.q);
    if words.is_empty() {
        return Err(ApiError::bad("give a word of two letters or more"));
    }
    if !may_list(&who, &q.path) {
        return Err(ApiError(StatusCode::FORBIDDEN, not_open_reason(&q.path).into()));
    }
    let answer = tokio::task::spawn_blocking(move || -> ApiResult<inside::Answer> {
        let mut nodes = Vec::new();
        walk_all(&st, &who, &q.path, &mut nodes)?;
        // The walk stops at MAX_TREE_NODES: the files past it were never looked at.
        let cut = nodes.len() >= MAX_TREE_NODES;
        let candidates = nodes.into_iter().filter(|n| n.kind == "file").map(|n| inside::Candidate { path: n.id, name: n.name, size: n.size, modified: n.modified });
        let mut answer = inside::search(candidates, &words, |c| {
            let path = resolve_for(&st, &who, &c.path).map_err(|_| std::io::Error::other("not yours"))?;
            let key = space_key_for(&who, &c.path).map_err(|_| std::io::Error::other("locked"))?;
            match key.filter(|_| space::is_sealed_file(&path)) {
                Some(key) => inside::read_capped(space::Opener::new(std::fs::File::open(&path)?, &key)?),
                None => inside::read_capped(std::fs::File::open(&path)?),
            }
        });
        answer.complete &= !cut;
        Ok(answer)
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    Ok(Json(answer))
}

/// Everything below `id` that `who` may open, as `walk`; from My Drive's top with a storage
/// root, the person's Private space in the vault too, and each shared space they are a
/// member of (with the space's own folder), which the top does not list.
fn walk_all(st: &AppState, who: &Who, id: &str, out: &mut Vec<Node>) -> ApiResult<()> {
    walk(st, who, id, out)?;
    if id.is_empty() && st.files.root().is_some() {
        let private = format!("{PEOPLE_DIR}/{}", who.person);
        if may_list(who, &private) && resolve_id(st, &private).is_ok_and(|p| p.is_dir()) {
            walk(st, who, &private, out)?;
        }
        for space in member_spaces(st, who) {
            if out.len() >= MAX_TREE_NODES {
                break;
            }
            let Ok(node) = stat_node(st, &space) else { continue };
            out.push(node);
            walk(st, who, &space, out)?;
        }
    }
    Ok(())
}

/// The shared spaces `who` is a member of and may list (`Spaces/<id>`, a folder that is
/// there), in the order they were made. Nobody else's: membership and grants both decide.
fn member_spaces(st: &AppState, who: &Who) -> Vec<String> {
    who.spaces
        .iter()
        .map(|s| join_id(SPACES_DIR, s))
        .filter(|id| may_list(who, id) && may_see(who, id) && resolve_id(st, id).is_ok_and(|p| p.is_dir()))
        .collect()
}

/// Every item in the vault plus the trash, for search and the Recent / Starred / Trash views.
async fn tree(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Vec<Node>>> {
    let nodes = tokio::task::spawn_blocking(move || -> ApiResult<Vec<Node>> {
        let mut out = Vec::new();
        walk_all(&st, &who, "", &mut out)?;
        out.extend(list_trash(&st, &who)?);
        mark_stars(&st, &who, &mut out);
        Ok(out)
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    Ok(Json(nodes))
}

async fn stat(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Json<Node>> {
    if q.path.starts_with(core_folders::PREFIX) {
        return core_folders::item(&st, &who, &q.path)?.node(&st).map(Json);
    }
    if q.path.is_empty() || !may_see(&who, &q.path) {
        return Err(ApiError::bad("invalid path"));
    }
    Ok(Json(starred_node(&st, &who, stat_node(&st, &q.path)?)))
}

async fn mkdir(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<MkdirBody>) -> ApiResult<Json<Node>> {
    if !valid_name(&b.name) {
        return Err(ApiError::bad("invalid name"));
    }
    if b.parent.starts_with(core_folders::PREFIX) {
        return core_folders::mkdir(&st, &who, &b.parent, &b.name).map(Json);
    }
    // A folder made at the top or in People would be administrative storage or someone's
    // own space; with a storage root, the top shows only the folders Castle keeps.
    closed_parent(&st, &who, &b.parent)?;
    if b.parent == SPACES_DIR {
        return Err(ApiError(StatusCode::FORBIDDEN, "a shared space is made from Settings > People, with its members".into()));
    }
    let dir = resolve_for(&st, &who, &b.parent)?;
    if !dir.is_dir() {
        return Err(ApiError::not_found());
    }
    st.rules.may_add(&dir)?;
    let name = free_name(&dir, &b.name);
    std::fs::create_dir(dir.join(&name))?;
    Ok(Json(stat_node(&st, &join_id(&b.parent, &name))?))
}

/// Shared by rename and move: both are "this item now lives at that id".
fn relocate(st: &AppState, who: &Who, from: &str, to: &str) -> ApiResult<Node> {
    if from.is_empty() {
        return Err(ApiError::bad("invalid path"));
    }
    let src = resolve_for(st, who, from)?;
    if to == from {
        return stat_node(st, from);
    }
    if to.starts_with(&format!("{from}/")) {
        return Err(ApiError::bad("a folder cannot be moved into itself"));
    }
    let dst = resolve_for(st, who, to)?;
    // A person's own folder, People and Shared themselves stay where they are, and so do the
    // folders Castle keeps under the storage root.
    if stays_put(st, from) {
        return Err(ApiError(StatusCode::FORBIDDEN, "that folder stays where it is".into()));
    }
    if parent_of(from) != parent_of(to) && st.files.root().is_some() && storage::is_closed_parent(parent_of(to)) {
        closed_parent(st, who, parent_of(to))?;
    }
    // Into or out of an encrypted space, a file must be sealed or opened on the way: a copy
    // does that. A move would leave it the wrong way.
    if in_sealed_space(who, from) != in_sealed_space(who, to) {
        return Err(ApiError(StatusCode::CONFLICT, "into or out of your private space, copy it (then delete the original)".into()));
    }
    st.rules.may_change(&src)?;
    if parent_of(from) != parent_of(to) {
        st.rules.may_add(dst.parent().unwrap_or(&st.root))?;
    }
    std::fs::symlink_metadata(&src)?;
    if dst.exists() {
        return Err(ApiError::conflict("that name is already taken"));
    }
    // Between the vault and the storage root this crosses drives: a copy, then the original
    // goes (storage.rs).
    storage::move_path(&src, &dst)?;
    retarget_stars(st, from, Some(to))?;
    stat_node(st, to)
}

async fn rename(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<RenameBody>) -> ApiResult<Json<Node>> {
    if !valid_name(&b.name) {
        return Err(ApiError::bad("invalid name"));
    }
    if b.id.starts_with(core_folders::PREFIX) {
        return core_folders::relocate(&st, &who, &b.id, parent_of(&b.id), &b.name).map(Json);
    }
    Ok(Json(starred_node(&st, &who, relocate(&st, &who, &b.id, &join_id(parent_of(&b.id), &b.name))?)))
}

async fn move_item(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<MoveBody>) -> ApiResult<Json<Node>> {
    if b.id.starts_with(core_folders::PREFIX) {
        return core_folders::relocate(&st, &who, &b.id, &b.target, name_of(&b.id)).map(Json);
    }
    if !resolve_for(&st, &who, &b.target)?.is_dir() {
        return Err(ApiError::not_found());
    }
    Ok(Json(starred_node(&st, &who, relocate(&st, &who, &b.id, &join_id(&b.target, name_of(&b.id)))?)))
}

async fn star(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<Json<Node>> {
    if b.id.is_empty() {
        return Err(ApiError::bad("invalid path"));
    }
    std::fs::symlink_metadata(resolve_for(&st, &who, &b.id)?)?;
    st.stars.toggle(&who.person, stars::Place::Vault, &b.id)?;
    Ok(Json(starred_node(&st, &who, stat_node(&st, &b.id)?)))
}

async fn trash(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    trash_now(&st, &who, &b.id)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Moves a vault item to Castle's Trash, for `who`: what was deleted, and the original a
/// conversion replaced (convert.rs).
fn trash_now(st: &AppState, who: &Who, id: &str) -> ApiResult<()> {
    if stays_put(st, id) {
        return Err(ApiError::bad("that folder stays where it is"));
    }
    let src = resolve_for(st, who, id)?;
    st.rules.may_change(&src)?;
    std::fs::symlink_metadata(&src)?;
    let key = random_hex(16);
    let slot = trash_slot(st, &key, id)?;
    std::fs::create_dir_all(&slot)?;
    let record = TrashRecord { path: id.to_string(), deleted: millis(SystemTime::now()) };
    std::fs::write(
        trash_dir(st).join(format!("{key}.json")),
        serde_json::to_vec(&record).unwrap_or_default(),
    )?;
    if let Err(e) = storage::move_path(&src, &slot.join(name_of(id))) {
        // A cross-drive move may have copied the item but failed to remove the
        // source. Retain that copy and its record if the slot contains anything.
        if std::fs::remove_dir(&slot).is_ok() {
            let _ = std::fs::remove_file(trash_dir(st).join(format!("{key}.json")));
        }
        return Err(e.into());
    }
    retarget_stars(st, id, None)
}

/// Puts a trashed item back where it was. If that folder is gone it returns to the top of
/// the vault, and if the name has been reused it comes back as "name (2)".
async fn restore(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<Json<Node>> {
    let key = trash_key(&b.id)?;
    let record = read_trash_record(&st, key)?;
    let id = record.restore_id(&st);
    if !may_open(&who, &id) {
        return Err(ApiError(StatusCode::FORBIDDEN, NOT_YOURS.into()));
    }
    let name = name_of(&record.path);
    let mut parent = parent_of(&id).to_string();
    // Deleted from the vault's own folders before there was a storage root (its top, its
    // Backups, ...): those are out of sight in My Drive now, so it comes back into Documents.
    let top = id.split('/').next().unwrap_or("");
    let out_of_sight = who.folder.is_some() && root_of(&st, &id).is_none() && ![PEOPLE_DIR, SPACES_DIR, SHARED_DIR].contains(&top);
    if out_of_sight || !resolve_for(&st, &who, &parent)?.is_dir() {
        // Its folder is gone: back to the top of the person's own space, or the vault's; with
        // a storage root, into their Documents.
        let parts: Vec<_> = id.split('/').collect();
        parent = match parts.as_slice() {
            [PEOPLE_DIR | SPACES_DIR, person, ..] => join_id(parts[0], person),
            [storage::SHARED_DIR | SHARED_DIR, ..] => parts[0].to_string(),
            _ => match &who.folder {
                Some(folder) => format!("{}/{folder}/Documents", storage::USER_DIR),
                None if who.master => String::new(),
                None => format!("{PEOPLE_DIR}/{}", who.person),
            },
        };
    }
    let dir = resolve_for(&st, &who, &parent)?;
    std::fs::create_dir_all(&dir)?;
    st.rules.may_add(&dir)?;
    let final_name = free_name(&dir, name);
    let slot = trash_slot(&st, key, &record.path)?;
    storage::move_path(&slot.join(name), &dir.join(&final_name))?;
    std::fs::remove_dir(&slot)?;
    std::fs::remove_file(trash_dir(&st).join(format!("{key}.json")))?;
    Ok(Json(stat_node(&st, &join_id(&parent, &final_name))?))
}

/// Permanent delete. This removes the file from the vault; it is an ordinary filesystem
/// delete, not a guarantee the bytes are unrecoverable from the disk.
async fn delete(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    if b.id.starts_with(TRASH_PREFIX) {
        let key = trash_key(&b.id)?;
        let record = read_trash_record(&st, key)?;
        if !may_open(&who, &record.restore_id(&st)) {
            return Err(ApiError(StatusCode::FORBIDDEN, NOT_YOURS.into()));
        }
        let slot = trash_slot(&st, key, &record.path)?;
        std::fs::remove_dir_all(slot)?;
        std::fs::remove_file(trash_dir(&st).join(format!("{key}.json")))?;
        return Ok(StatusCode::NO_CONTENT);
    }
    if stays_put(&st, &b.id) {
        return Err(ApiError::bad("that folder stays where it is"));
    }
    let path = if b.id.starts_with(core_folders::PREFIX) {
        core_folders::item(&st, &who, &b.id)?.path
    } else {
        resolve_for(&st, &who, &b.id)?
    };
    st.rules.may_change(&path)?;
    if std::fs::symlink_metadata(&path)?.is_dir() {
        std::fs::remove_dir_all(&path)?;
    } else {
        std::fs::remove_file(&path)?;
    }
    retarget_stars(&st, &b.id, None)?;
    Ok(StatusCode::NO_CONTENT)
}

/// The same, sealing it on the way (space.rs): nothing of it is ever on disk as it was sent.
/// Answers with the size and SHA-256 of what was sent, before sealing.
async fn receive_sealed(body: Body, tmp: &Path, key: space::Key) -> ApiResult<landing::Landed> {
    let tmp_path = tmp.to_path_buf();
    let (tx, rx) = std::sync::mpsc::sync_channel::<axum::body::Bytes>(8);
    let writer = tokio::task::spawn_blocking(move || -> std::io::Result<()> {
        use std::io::Write as _;
        let mut sealer = space::Sealer::new(std::io::BufWriter::new(std::fs::File::create(&tmp_path)?), &key)?;
        while let Ok(chunk) = rx.recv() {
            sealer.write_all(&chunk)?;
        }
        sealer.finish()?.into_inner().map_err(|e| e.into_error())?.sync_all()
    });
    let mut stream = body.into_data_stream();
    let mut broke = false;
    let mut counter = landing::Counter::default();
    while let Some(chunk) = stream.next().await {
        match chunk {
            Ok(bytes) => {
                counter.add(&bytes);
                if tx.send(bytes).is_err() {
                    broke = true;
                    break;
                }
            }
            Err(_) => {
                broke = true;
                break;
            }
        }
    }
    drop(tx);
    let written = writer.await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    if broke || written.is_err() {
        let _ = tokio::fs::remove_file(tmp).await;
        return Err(ApiError::bad("the upload broke off"));
    }
    Ok(counter.finish())
}

/// Streams a request body into `tmp`, all of it on disk before this returns. A dropped
/// connection removes what had arrived.
async fn receive(body: Body, tmp: &Path) -> ApiResult<landing::Landed> {
    receive_at_most(body, tmp, u64::MAX).await
}

/// `receive`, refusing a body past `max` bytes (and removing what came of it).
async fn receive_at_most(body: Body, tmp: &Path, max: u64) -> ApiResult<landing::Landed> {
    let written: ApiResult<landing::Landed> = async {
        let mut file = tokio::fs::File::create(tmp).await?;
        let mut stream = body.into_data_stream();
        let mut counter = landing::Counter::default();
        let mut seen: u64 = 0;
        while let Some(chunk) = stream.next().await {
            let chunk = chunk.map_err(|_| ApiError::bad("upload interrupted"))?;
            seen += chunk.len() as u64;
            if seen > max {
                return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, format!("at most {} GB", max / (1 << 30))));
            }
            counter.add(&chunk);
            file.write_all(&chunk).await?;
        }
        file.sync_all().await?;
        Ok(counter.finish())
    }
    .await;
    if written.is_err() {
        let _ = tokio::fs::remove_file(tmp).await;
    }
    written
}

async fn upload(
    State(st): State<Shared>,
    Extension(caller): Extension<Caller>,
    Extension(who): Extension<Who>,
    Query(q): Query<UploadQuery>,
    body: Body,
) -> ApiResult<Json<Node>> {
    let ready = vault_upload_ready(&st, &caller, &who, &q)?;
    vault_upload_land(st, ready, q, body).await.map(Json)
}

/// An upload to the vault that passed every check before its first byte: where it goes, the
/// key that seals it in a private space, and its line in the transfer history.
struct VaultUpload {
    core: Option<core_folders::Location>,
    dir: PathBuf,
    key: Option<space::Key>,
    ticket: transfers::Ticket,
}

/// Everything an upload to the vault is checked against before its body is read. An upload
/// in pieces (parts.rs) is checked here once, when it starts.
fn vault_upload_ready(st: &AppState, caller: &Caller, who: &Who, q: &UploadQuery) -> ApiResult<VaultUpload> {
    if !valid_name(&q.name) {
        return Err(ApiError::bad("invalid name"));
    }
    closed_parent(st, who, &q.parent)?;
    let core = q.parent.starts_with(core_folders::PREFIX).then(|| core_folders::locate(st, who, &q.parent)).transpose()?;
    let dir = if let Some(location) = &core {
        location.destination(st)?;
        location.path.clone()
    } else {
        resolve_for(st, who, &q.parent)?
    };
    if !dir.is_dir() {
        return Err(ApiError::not_found());
    }
    st.rules.may_add(&dir)?;
    let key = match &core {
        Some(location) => location.key,
        None => space_key_for(who, &join_id(&q.parent, &q.name))?,
    };
    let ticket = st.transfers.begin(transfers::Kind::Upload, upload_start(st, caller, who, q, join_id(&q.parent, &q.name), disk_text(&dir.join(&q.name))));
    Ok(VaultUpload { core, dir, key, ticket })
}

/// Reads the body of a checked upload to the vault and adds it; answers what was added.
async fn vault_upload_land(st: Shared, ready: VaultUpload, q: UploadQuery, body: Body) -> ApiResult<Node> {
    let VaultUpload { core, dir, key, ticket } = ready;
    let body = counted_body(body, ticket.counter());
    let kept = upload_into_vault(&st, body, &dir, key, &q).await;
    match kept {
        Ok(kept) => {
            let place = join_id(&q.parent, &kept);
            ticket.landed(&kept, &place, &disk_text(&dir.join(&kept)));
            if let Some(mut location) = core {
                location.path.push(&kept);
                location.id = join_id(&location.id, &kept);
                return location.node(&st);
            }
            stat_node(&st, &place)
        }
        Err(e) => {
            ticket.fail(&e.1);
            Err(e)
        }
    }
}

/// The disk path as the box's people read it (no `\\?\` in front on Windows).
fn disk_text(path: &Path) -> String {
    plain_path(path).to_string_lossy().into_owned()
}

/// What the transfer history writes down about an upload as it starts.
fn upload_start(st: &AppState, caller: &Caller, who: &Who, q: &UploadQuery, place: String, disk: String) -> transfers::Start {
    transfers::Start {
        person: who.person.clone(),
        device: device_of(st, caller),
        name: q.name.clone(),
        place,
        disk,
        from: q.name.clone(),
        size: q.size,
        batch: q.batch.clone(),
        batch_name: q.batch_name.clone(),
        // A backup job's file is its person's alone, but only when the job is theirs: naming
        // someone else's (or none) does not hide an ordinary upload from the owner.
        mine_only: !q.job.is_empty() && st.backups.is_theirs(&who.person, &q.job),
    }
}

/// A request body that counts what passes through it into `counter`, for the live view.
fn counted_body(body: Body, counter: Arc<std::sync::atomic::AtomicU64>) -> Body {
    Body::from_stream(body.into_data_stream().map(move |chunk| {
        if let Ok(bytes) = &chunk {
            counter.fetch_add(bytes.len() as u64, std::sync::atomic::Ordering::Relaxed);
        }
        chunk
    }))
}

/// A response body that counts what is sent, and ends the ticket when the last byte has
/// gone (done) or the device stopped taking it (stopped, when the body is dropped).
fn sent_body(body: Body, ticket: transfers::Ticket) -> Body {
    let stream = body.into_data_stream();
    Body::from_stream(futures_util::stream::unfold((stream, Some(ticket)), |(mut stream, mut ticket)| async move {
        match stream.next().await {
            Some(Ok(bytes)) => {
                if let Some(t) = &ticket {
                    t.add(bytes.len() as u64);
                }
                Some((Ok(bytes), (stream, ticket)))
            }
            Some(Err(e)) => {
                if let Some(t) = ticket.take() {
                    t.fail(&e.to_string());
                }
                Some((Err(e), (stream, None)))
            }
            None => {
                if let Some(t) = ticket.take() {
                    t.done();
                }
                None
            }
        }
    }))
}

/// Receives an upload into the vault folder `dir`; answers the name it was kept under.
async fn upload_into_vault(st: &AppState, body: Body, dir: &Path, key: Option<space::Key>, q: &UploadQuery) -> ApiResult<String> {
    let tmp_dir = st.root.join(META_DIR).join("tmp");
    tokio::fs::create_dir_all(&tmp_dir).await?;
    let tmp = tmp_dir.join(random_hex(16));
    // What arrived is measured before any sealing, so the check is on what was sent.
    let landed = match key {
        Some(key) => receive_sealed(body, &tmp, key).await?,
        None => receive(body, &tmp).await?,
    };
    if let Err(msg) = landing::check(&landed, q.size, q.sha256.as_deref()) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, msg));
    }
    if let Err(error) = recheck_storage(st, dir).and_then(|_| st.rules.may_add(dir)) {
        let _ = tokio::fs::remove_file(&tmp).await;
        return Err(error);
    }
    let dir = dir.to_path_buf();
    let wanted = q.name.clone();
    let sealed = key.is_some();
    // The holding folder is in the vault, so this publishes atomically without ever replacing
    // an existing file. A folder on another drive (one mounted inside the vault) cannot take
    // a hard link or rename: there the file is copied, read back and checked like an upload to
    // a box folder. A sealed file is checked as it lies on the disk, which is all the copy can
    // be compared with.
    let moved = tokio::task::spawn_blocking(move || -> std::io::Result<String> {
        let path = match landing::publish(&tmp, &dir, &wanted) {
            Ok(path) => Ok(path),
            Err(e) if is_other_drive(&e) => {
                let on_disk = if sealed { landing::measure(&tmp)? } else { landed };
                let part = format!(".castle-upload-{}.part", random_hex(16));
                landing::commit(&tmp, &on_disk, &dir, &part, &wanted)
            }
            Err(e) => Err(e),
        }
        .inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        Ok(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or(wanted))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    let kept = moved?;
    Ok(kept)
}

/// A rename that failed because the two places are on different drives.
fn is_other_drive(e: &std::io::Error) -> bool {
    // EXDEV on Linux, ERROR_NOT_SAME_DEVICE on Windows.
    e.kind() == std::io::ErrorKind::CrossesDevices || e.raw_os_error() == Some(if cfg!(windows) { 17 } else { 18 })
}

async fn file(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>, headers: HeaderMap) -> ApiResult<Response> {
    if q.path.is_empty() {
        return Err(ApiError::bad("invalid path"));
    }
    let (path, key) = core_folders::readable(&st, &who, &q.path)?;
    if !std::fs::symlink_metadata(&path)?.is_file() {
        return Err(ApiError::not_found());
    }
    let mime = crate::mime_of(&path);
    match key.filter(|_| space::is_sealed_file(&path)) {
        Some(key) => Ok(stream::sealed(&path, key, headers.get(header::RANGE), &mime, stream::Offer::Download).await?),
        None => Ok(stream::file(&path, headers.get(header::RANGE), &mime, stream::Offer::Download).await?),
    }
}

/// What may be done in a folder, for the app to offer only what will work.
fn rule_answer(kind: rules::Kind) -> Json<serde_json::Value> {
    Json(serde_json::json!({ "rule": kind.name(), "add": kind.adds(), "change": kind.changes() }))
}

/// The type of a folder in the vault.
async fn folder_rule(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Json<serde_json::Value>> {
    if q.path.starts_with(core_folders::PREFIX) {
        return core_folders::rule(&st, &who, &q.path);
    }
    Ok(rule_answer(st.rules.kind_of(&resolve_for(&st, &who, &q.path)?)))
}

#[derive(Deserialize)]
struct CopyBody {
    ids: Vec<String>,
    #[serde(default)]
    target: String,
    /// The person said yes to a copy out of their encrypted space coming out readable.
    #[serde(default)]
    unseal: bool,
}

/// Said when a copy would take something out of a person's encrypted space unasked.
const UNSEAL_ASK: &str = "this copy leaves your private space: it will not be encrypted, and everyone who can open the folder it goes to can read it";

/// Starts copying vault items into a vault folder. Answers with the job (see jobs.rs).
///
/// Out of a person's encrypted space the copy is opened on the way: it comes out readable
/// by anyone who can open the folder it lands in. That is how something private is shared
/// (a share link cannot carry the key), so it is done only with `unseal`, once the person
/// has said yes. Without it the box answers 409 with `"unseal": true` and copies nothing.
async fn copy_items(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<CopyBody>) -> ApiResult<Response> {
    closed_parent(&st, &who, &b.target)?;
    let target = resolve_for(&st, &who, &b.target)?;
    if !target.is_dir() {
        return Err(ApiError::not_found());
    }
    st.rules.may_add(&target)?;
    if b.ids.is_empty() {
        return Err(ApiError::bad("nothing to copy"));
    }
    let mut items = Vec::new();
    // What is copied is only read: looking at it is enough, adding is for where it goes.
    let reading = Who { mode: grants::Mode::Read, ..who.clone() };
    for id in &b.ids {
        if id.is_empty() || b.target == *id || b.target.starts_with(&format!("{id}/")) {
            return Err(ApiError::bad("a folder cannot be copied into itself"));
        }
        if holds_everyones(&who, id) {
            return Err(ApiError(StatusCode::FORBIDDEN, HOLDS_EVERYONES.into()));
        }
        let path = resolve_for(&st, &reading, id)?;
        std::fs::symlink_metadata(&path)?;
        items.push(path);
    }
    let from_key = match b.ids.first() {
        Some(first) => space_key_for(&who, first)?,
        None => None,
    };
    if b.ids.iter().any(|id| in_sealed_space(&who, id) != from_key.is_some()) {
        return Err(ApiError::bad("copy from inside your private space and from outside it separately"));
    }
    let to_key = space_key_for(&who, &join_id(&b.target, "x"))?;
    if from_key.is_some() && to_key.is_none() && !b.unseal {
        return Ok((StatusCode::CONFLICT, Json(serde_json::json!({ "error": UNSEAL_ASK, "unseal": true }))).into_response());
    }
    Ok(Json(st.jobs.copy_between(items, target, &who.person, from_key, to_key)).into_response())
}

/// The id of a path inside the storage root or the vault, if it is in one.
fn id_of_path(st: &AppState, path: &Path) -> Option<String> {
    let text = |rel: &Path| rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/");
    if let Some(rel) = st.files.root().and_then(|root| path.strip_prefix(&root).ok().map(Path::to_path_buf)) {
        let id = text(&rel);
        if root_of(st, &id).is_some() {
            return Some(id);
        }
    }
    path.strip_prefix(&st.root).ok().map(text)
}

/// Copies that are running or ended a short while ago.
#[derive(Deserialize)]
struct ConvertBody {
    /// A vault id, or (with `host`) a path on the computer.
    #[serde(default)]
    id: String,
    #[serde(default)]
    host: String,
    /// "1080", "720", "480", or "" to keep the video's own size.
    #[serde(default)]
    quality: String,
}

/// Where a kept copy goes: beside the original when that folder takes new files, otherwise
/// into the vault's Converted folder.
const CONVERTED_FOLDER: &str = "Converted";

/// Converts a video into a kept copy that plays in the app and everywhere: only ever on
/// command, never while playing. The original is never touched.
async fn convert_start(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<ConvertBody>) -> ApiResult<Json<jobs::JobView>> {
    if !b.host.is_empty() && !who.master {
        return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
    }
    // Whether the file may be opened is answered before anything else is looked at.
    if b.host.is_empty() && !may_open(&who, &b.id) {
        return Err(ApiError(StatusCode::FORBIDDEN, not_open_reason(&b.id).into()));
    }
    let height = match b.quality.as_str() {
        "" | "original" => None,
        q => Some(q.parse::<u32>().ok().filter(|h| [480, 720, 1080, 1440, 2160].contains(h)).ok_or_else(|| ApiError::bad("pick 480, 720, 1080 or the original size"))?),
    };
    let st2 = st.clone();
    tokio::task::spawn_blocking(move || -> ApiResult<jobs::JobView> {
        let (ffmpeg, ffprobe) = theater::ffmpeg_paths().ok_or_else(|| ApiError(StatusCode::CONFLICT, "converting needs ffmpeg on the box".into()))?;
        let source = if !b.host.is_empty() {
            let host = st2.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, HOST_OFF.into()))?;
            host.readable_file(&host::parse(&b.host)?)?
        } else {
            if in_sealed_space(&who, &b.id) {
                return Err(ApiError(StatusCode::CONFLICT, "converting a file in your private space is not here yet".into()));
            }
            let path = resolve_for(&st2, &who, &b.id)?;
            if b.id.is_empty() || !path.is_file() {
                return Err(ApiError::not_found());
            }
            path
        };
        let stem = source.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "video".into());
        let label = height.map_or_else(|| "converted".to_string(), |h| format!("{h}p"));
        let name = format!("{stem} ({label}).mp4");
        let beside = source.parent().map(Path::to_path_buf);
        let may_add_beside = beside.as_ref().is_some_and(|dir| {
            if !b.host.is_empty() {
                st2.host.as_ref().is_some_and(|h| h.folder_for_new(dir, &name).is_ok())
            } else {
                st2.rules.may_add(dir).is_ok() && id_of_path(&st2, dir).is_some_and(|id| may_open(&who, &id))
            }
        });
        let dir = match beside.filter(|_| may_add_beside) {
            Some(dir) => dir,
            None => {
                // With Master on copies go to the vault's Converted folder, otherwise to the person's own.
                let dir = match (&who.folder, st2.files.root().filter(|_| st2.files.is_ready())) {
                    (Some(folder), Some(root)) => root.join(storage::USER_DIR).join(folder).join("Videos").join(CONVERTED_FOLDER),
                    _ if who.master => st2.root.join(CONVERTED_FOLDER),
                    _ => st2.root.join(PEOPLE_DIR).join(&who.person).join(CONVERTED_FOLDER),
                };
                std::fs::create_dir_all(&dir).map_err(|_| ApiError(StatusCode::CONFLICT, "the Converted folder could not be made".into()))?;
                dir
            }
        };
        let out = dir.join(free_name(&dir, &name));
        let duration = theater::duration_ms(&ffprobe, &source);
        st2.jobs
            .convert(ffmpeg, source, out, height, duration, &who.person)
            .map_err(|msg| ApiError(StatusCode::TOO_MANY_REQUESTS, msg.into()))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map(Json)
}

async fn jobs_list(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<Vec<jobs::JobView>> {
    Json(st.jobs.list(&who.person))
}

async fn jobs_stop(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    if st.jobs.stop(&b.id, &who.person) { Ok(StatusCode::NO_CONTENT) } else { Err(ApiError::not_found()) }
}

async fn stats(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<serde_json::Value>> {
    // The drive the files are on: the storage root's, once there is one.
    let root = st.files.root().filter(|r| r.is_dir()).unwrap_or_else(|| st.root.clone());
    let admin = who.admin;
    let used = tokio::task::spawn_blocking(move || -> ApiResult<u64> {
        let mut out = Vec::new();
        walk_all(&st, &who, "", &mut out)?;
        Ok(out.iter().map(|n| n.size).sum())
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    // "quota" is what the vault holds now plus what the disk still has free. That is an admin's
    // to know: everyone else would see other people's files come and go in it. Null for them.
    let quota = admin.then(|| used + fs4::available_space(&root).unwrap_or(0));
    Ok(Json(serde_json::json!({ "used": used, "quota": quota })))
}

// ---------------------------------------------------------------------------------------
// This computer: drives and folders beyond the vault (see host.rs and drives.rs)
// ---------------------------------------------------------------------------------------

const HOST_OFF: &str = "Opening the rest of this computer is off, because the box can be reached from other machines. Start it with --host-files to allow it.";
/// How often the box looks for a drive being plugged in or taken out.
const DRIVE_WATCH: std::time::Duration = std::time::Duration::from_secs(2);

#[derive(Deserialize)]
struct HostPathBody {
    path: String,
}

#[derive(Deserialize)]
struct HostMkdirBody {
    parent: String,
    name: String,
}

#[derive(Deserialize)]
struct HostRenameBody {
    path: String,
    name: String,
}

#[derive(Deserialize)]
struct HostMoveBody {
    path: String,
    target: String,
}

#[derive(Deserialize)]
struct SpeedBody {
    path: String,
    /// False for the test that only reads files already on the drive.
    #[serde(default = "yes")]
    write: bool,
}

fn yes() -> bool {
    true
}

/// Runs one action on this computer's files, off the async threads, if that is allowed.
async fn host_call<T, F>(st: Shared, action: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState, &host::Host) -> ApiResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || match &st.host {
        Some(host) => action(&st, host),
        None => Err(ApiError(StatusCode::FORBIDDEN, HOST_OFF.into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

// ---------------------------------------------------------------------------------------
// The link between a device and the box: how fast it is (Network > This device)
// ---------------------------------------------------------------------------------------

/** The most a link test sends or takes in one go. */
const LINK_TEST_MAX: u64 = 128 * 1024 * 1024;
const LINK_TEST_DEFAULT: u64 = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct LinkDownQuery {
    bytes: Option<u64>,
}

/// Sends `bytes` of filler for the device to time. Random-looking, so nothing on the way
/// can squeeze it smaller and flatter the result.
async fn link_down(Query(q): Query<LinkDownQuery>) -> Response {
    let total = q.bytes.unwrap_or(LINK_TEST_DEFAULT).clamp(1, LINK_TEST_MAX);
    let mut block = vec![0u8; 64 * 1024];
    let _ = getrandom::fill(&mut block);
    let block = axum::body::Bytes::from(block);
    let chunks = total.div_ceil(block.len() as u64);
    let last = total - (chunks - 1) * block.len() as u64;
    let stream = futures_util::stream::iter((0..chunks).map(move |i| {
        let piece = if i + 1 == chunks { block.slice(..last as usize) } else { block.clone() };
        Ok::<_, std::io::Error>(piece)
    }));
    let mut res = Response::new(Body::from_stream(stream));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    res.headers_mut().insert(header::CONTENT_LENGTH, HeaderValue::from(total));
    res
}

/// Takes what the device sends and throws it away, saying how much arrived and how long it
/// took from the first byte to the last.
async fn link_up(body: Body) -> ApiResult<Json<serde_json::Value>> {
    let mut stream = body.into_data_stream();
    let mut got: u64 = 0;
    let mut first: Option<std::time::Instant> = None;
    while let Some(chunk) = stream.next().await {
        let chunk = chunk.map_err(|_| ApiError::bad("the upload broke off"))?;
        first.get_or_insert_with(std::time::Instant::now);
        got += chunk.len() as u64;
        if got > LINK_TEST_MAX {
            return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "too much for a link test".into()));
        }
    }
    let ms = first.map_or(0, |at| at.elapsed().as_millis() as u64);
    Ok(Json(serde_json::json!({ "bytes": got, "ms": ms })))
}

// ---------------------------------------------------------------------------------------
// Downloads: files, several at once, whole folders (see download.rs)
// ---------------------------------------------------------------------------------------

/// The most things one download may name.
const MAX_DOWNLOAD_ITEMS: usize = 1000;

#[derive(Deserialize)]
struct DownloadBody {
    /// Vault ids.
    #[serde(default)]
    ids: Vec<String>,
    /// Paths on this computer, outside the vault.
    #[serde(default)]
    host: Vec<String>,
    /// A zip even for one file.
    #[serde(default)]
    zip: bool,
    /// Compress what goes in the zip.
    #[serde(default)]
    pack: bool,
}

/// A link that saves what was picked: one file as it is, or a zip of several things or of
/// any folder. The link carries no token and works for a few minutes, while the session
/// that asked for it is signed in.
async fn download_link(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<DownloadBody>) -> ApiResult<Json<serde_json::Value>> {
    if !b.host.is_empty() && !who.master {
        return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
    }
    let count = b.ids.len() + b.host.len();
    if count == 0 || count > MAX_DOWNLOAD_ITEMS {
        return Err(ApiError::bad("pick between one and a thousand things to download"));
    }
    let st2 = st.clone();
    let (items, single_file) = tokio::task::spawn_blocking(move || -> ApiResult<(Vec<download::Item>, bool)> {
        let mut items = Vec::new();
        for id in &b.ids {
            if holds_everyones(&who, id) {
                return Err(ApiError(StatusCode::FORBIDDEN, HOLDS_EVERYONES.into()));
            }
            let (path, key) = core_folders::readable(&st2, &who, id)?;
            if !path.exists() || id.is_empty() {
                return Err(ApiError::not_found());
            }
            items.push(download::Item { path, host: false, key });
        }
        if !b.host.is_empty() {
            let host = st2.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, HOST_OFF.into()))?;
            for raw in &b.host {
                let path = host::parse(raw)?;
                // A file must be readable by the folder rules; a folder must be listable.
                if path.is_dir() {
                    host.list(&path)?;
                } else {
                    host.readable_file(&path)?;
                }
                items.push(download::Item { path, host: true, key: None });
            }
        }
        let single_file = items.len() == 1 && items[0].path.is_file();
        Ok((items, single_file))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    let zip = b.zip || !single_file;
    let first = items[0].path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "files".into());
    let name = match (zip, items.len()) {
        (false, _) => first,
        (true, 1) => format!("{first}.zip"),
        (true, n) => format!("Castle, {n} items.zip"),
    };
    let ticket = st.downloads.open(name.clone(), items, zip, b.pack, caller.session()).ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "downloads are unavailable".into()))?;
    Ok(Json(serde_json::json!({ "url": format!("/api/v1/download/{ticket}"), "name": name, "zip": zip })))
}

#[derive(Deserialize)]
struct DownloadProgressBody {
    tickets: Vec<String>,
}

/// How far this session's download links have got: bytes sent, the full size, how it ended.
async fn download_progress(State(st): State<Shared>, Extension(caller): Extension<Caller>, Json(b): Json<DownloadProgressBody>) -> ApiResult<Json<serde_json::Value>> {
    if b.tickets.len() > download::MAX_ASKED {
        return Err(ApiError::bad("ask about fewer downloads at once"));
    }
    let seen: serde_json::Map<String, serde_json::Value> = st.downloads.progress(&b.tickets, caller.session()).into_iter().filter_map(|(t, s)| Some((t, serde_json::to_value(s).ok()?))).collect();
    Ok(Json(serde_json::json!({ "now": download::now_ms(), "links": seen })))
}

/// What a download link saves: the file, or a zip written as it is sent.
async fn download_get(State(st): State<Shared>, UrlPath(ticket): UrlPath<String>, headers: HeaderMap) -> ApiResult<Response> {
    if !valid_ticket(&ticket) {
        return Err(ApiError::not_found());
    }
    let download::Opened { name, items, zip, pack, owner, progress } = st.downloads.get(&ticket).ok_or_else(ApiError::not_found)?;
    if !owner.is_empty() && !st.sessions.alive_id(&owner) {
        return Err(ApiError::not_found());
    }
    let member = member_ticket(&st, &owner);
    if member {
        for item in &items {
            recheck_storage(&st, &item.path)?;
        }
    }
    // The transfer history: who saves what, from where on the box. A part of a file (a
    // resumed download) is one more transfer of the same file.
    let session = st.sessions.get(&owner);
    let place_of = |item: &download::Item| match item.path.strip_prefix(&st.root) {
        Ok(rel) if !item.host => rel.components().map(|c| c.as_os_str().to_string_lossy().into_owned()).collect::<Vec<_>>().join("/"),
        // Under the storage root: `user/<folder>/...` or `shared/...`, as an upload's place is.
        _ if !item.host => id_of_path(&st, &item.path).unwrap_or_else(|| disk_text(&item.path)),
        _ => disk_text(&item.path),
    };
    let more = if items.len() > 1 { format!(" and {} more", items.len() - 1) } else { String::new() };
    let single_size = if zip { None } else { std::fs::metadata(&items[0].path).ok().map(|m| m.len()) };
    let ranged = headers.contains_key(header::RANGE);
    let sending = st.transfers.begin(
        transfers::Kind::Download,
        transfers::Start {
            person: session.as_ref().map(|s| s.person.clone()).unwrap_or_else(|| people::OWNER.into()),
            device: session.as_ref().map(|s| s.device.clone()).unwrap_or_else(|| "box token".into()),
            name: name.clone(),
            place: format!("{}{more}", place_of(&items[0])),
            disk: format!("{}{more}", disk_text(&items[0].path)),
            from: if ranged { "part of the file (resumed)".into() } else { String::new() },
            size: single_size.filter(|_| !ranged),
            ..transfers::Start::default()
        },
    );
    let disposition = |name: &str| {
        let safe = download::saved_name(name);
        let ascii: String = safe.chars().map(|c| if c.is_ascii() { c } else { '_' }).collect();
        let encoded: String = safe.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        HeaderValue::from_str(&format!("attachment; filename=\"{ascii}\"; filename*=UTF-8''{encoded}")).unwrap_or_else(|_| HeaderValue::from_static("attachment"))
    };
    let res = if !zip {
        let path = items[0].path.clone();
        let mime = crate::mime_of(&path);
        let res = match items[0].key.filter(|_| space::is_sealed_file(&path)) {
            Some(key) => stream::sealed(&path, key, headers.get(header::RANGE), &mime, stream::Offer::Download).await?,
            None => stream::file(&path, headers.get(header::RANGE), &mime, stream::Offer::Download).await?,
        };
        let from = if res.status() == StatusCode::PARTIAL_CONTENT { headers.get(header::RANGE).and_then(|r| r.to_str().ok()).and_then(download::range_start).unwrap_or(0) } else { 0 };
        let sealed = items[0].key.is_some() && space::is_sealed_file(&path);
        progress.begin(from, std::fs::metadata(&path).ok().map(|m| if sealed { space::plain_len(m.len()) } else { m.len() }), true);
        res
    } else {
        let st2 = st.clone();
        let (files, size) = tokio::task::spawn_blocking(move || {
            let allowed = |item: &download::Item| {
                if item.host {
                    st2.host.as_ref().is_some_and(|h| h.readable_file(&item.path).is_ok())
                } else {
                    !member || st2.rules.kind_of(&item.path) != rules::Kind::System
                }
            };
            let files = download::files_of(&items, META_DIR, &allowed);
            let size = download::zip_size(&files);
            (files, size)
        })
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
        progress.begin(0, Some(size), !pack);
        let mut res = Response::new(download::zip_body(files, pack));
        res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/zip"));
        res
    };
    let (parts, body) = res.into_parts();
    let mut res = Response::from_parts(parts, sent_body(download::counted(body, progress), sending));
    res.headers_mut().insert(header::CONTENT_DISPOSITION, disposition(&name));
    private_answer(res.headers_mut());
    Ok(res)
}

/// Every drive, the ones seen before, and where the vault is.
async fn host_drives(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    host_call(st, |st, host| {
        let report = st.drives.report();
        Ok(Json(serde_json::json!({
            "vault": host.vault(),
            "separator": std::path::MAIN_SEPARATOR.to_string(),
            "drives": host.shown_drives(report.drives),
            "gone": report.gone,
            "at": report.at,
            "smartctl": report.smartctl,
        })))
    })
    .await
}

async fn host_list(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<host::HostNode>>> {
    host_call(st, move |st, host| {
        let mut nodes = host.list(&host::parse(&q.path)?)?;
        mark_host_stars(st, &who, &mut nodes);
        Ok(Json(nodes))
    })
    .await
}

#[derive(Deserialize)]
struct HostSearchQuery {
    /// The folder to look under; the whole drive it is on is what gets read.
    #[serde(default)]
    path: String,
    #[serde(default)]
    q: String,
}

/// Finds text files under a folder on the box that hold every word asked for (inside.rs).
async fn host_find_text(State(st): State<Shared>, Query(q): Query<HostSearchQuery>) -> ApiResult<Json<inside::Answer>> {
    host_call(st, move |_, host| host.search_text(&host::parse(&q.path)?, &q.q).map(Json)).await
}

/// Finds files and folders by name anywhere under a folder (see `host::Host::search`).
async fn host_search(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<HostSearchQuery>) -> ApiResult<Json<host::Found>> {
    host_call(st, move |st, host| {
        let mut found = host.search(&host::parse(&q.path)?, &q.q)?;
        mark_host_stars(st, &who, &mut found.results);
        Ok(Json(found))
    })
    .await
}

async fn host_stat(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Json<host::HostNode>> {
    host_call(st, move |st, host| Ok(Json(starred_host_node(st, &who, host.stat(&host::parse(&q.path)?)?)))).await
}

async fn host_file(State(st): State<Shared>, Query(q): Query<PathQuery>, headers: HeaderMap) -> ApiResult<Response> {
    let path = host_call(st, move |_, host| host.readable_file(&host::parse(&q.path)?)).await?;
    let mime = crate::mime_of(&path);
    Ok(stream::file(&path, headers.get(header::RANGE), &mime, stream::Offer::Download).await?)
}

async fn host_mkdir(State(st): State<Shared>, Json(b): Json<HostMkdirBody>) -> ApiResult<Json<host::HostNode>> {
    host_call(st, move |_, host| host.mkdir(&host::parse(&b.parent)?, &b.name).map(Json)).await
}

async fn host_rename(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<HostRenameBody>) -> ApiResult<Json<host::HostNode>> {
    host_call(st, move |st, host| {
        let from = host::parse(&b.path)?;
        let node = host.rename(&from, &b.name)?;
        st.stars.moved(stars::Place::Host, &host::text_of(&from), Some(&node.id))?;
        Ok(Json(starred_host_node(st, &who, node)))
    })
    .await
}

async fn host_move(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<HostMoveBody>) -> ApiResult<Json<host::HostNode>> {
    host_call(st, move |st, host| {
        let from = host::parse(&b.path)?;
        let node = host.move_to(&from, &host::parse(&b.target)?)?;
        st.stars.moved(stars::Place::Host, &host::text_of(&from), Some(&node.id))?;
        Ok(Json(starred_host_node(st, &who, node)))
    })
    .await
}

async fn host_rule(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Json<serde_json::Value>> {
    host_call(st, move |_, host| host.rule(&host::parse(&q.path)?).map(rule_answer)).await
}

async fn host_star(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<HostPathBody>) -> ApiResult<Json<host::HostNode>> {
    host_call(st, move |st, host| {
        // stat checks the path may be reached, and gives its id.
        let node = host.stat(&host::parse(&b.path)?)?;
        st.stars.toggle(&who.person, stars::Place::Host, &node.id)?;
        Ok(Json(starred_host_node(st, &who, node)))
    })
    .await
}

/// Everything the asker starred, on every device they use: vault items they may still see,
/// and, with Master on, the computer's files and folders (This computer, BIGSHIP). Ones that
/// are gone are left out.
async fn starred(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<serde_json::Value>> {
    let answer = tokio::task::spawn_blocking(move || {
        let mine = st.stars.mine(&who.person);
        let vault: Vec<Node> = mine
            .vault
            .iter()
            .filter(|id| may_see(&who, id))
            .filter_map(|id| stat_node(&st, id).ok())
            .map(|mut n| {
                n.starred = true;
                n
            })
            .collect();
        let host: Vec<host::HostNode> = match (&st.host, who.master) {
            (Some(host), true) => mine
                .host
                .iter()
                .filter_map(|p| host.stat(Path::new(p)).ok())
                .map(|mut n| {
                    n.starred = true;
                    n
                })
                .collect(),
            _ => Vec::new(),
        };
        serde_json::json!({ "vault": vault, "host": host })
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(answer))
}

#[derive(Deserialize)]
struct HostCopyBody {
    paths: Vec<String>,
    target: String,
}

/// Starts copying files and folders on this computer into another of its folders.
async fn host_copy(State(st): State<Shared>, Json(b): Json<HostCopyBody>) -> ApiResult<Json<jobs::JobView>> {
    host_call(st, move |st, host| {
        let target = host::parse(&b.target)?;
        let items = b.paths.iter().map(|p| host::parse(p)).collect::<ApiResult<Vec<_>>>()?;
        host.copy_plan(&items, &target)?;
        Ok(Json(st.jobs.copy(items, target, people::OWNER)))
    })
    .await
}

async fn host_trash(State(st): State<Shared>, Json(b): Json<HostPathBody>) -> ApiResult<StatusCode> {
    host_call(st, move |_, host| host.recycle(&host::parse(&b.path)?)).await?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct SystemMarkBody {
    path: String,
    on: bool,
}

/// The Owner marks a folder as a system folder for everyone, or takes the mark away
/// (rules.rs): view only, shown apart under System files.
async fn host_system_mark(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<SystemMarkBody>) -> ApiResult<Json<serde_json::Value>> {
    if who.person != people::OWNER {
        return Err(ApiError(StatusCode::FORBIDDEN, "Only the Owner marks system folders.".into()));
    }
    let global = st.global.clone();
    host_call(st, move |st, host| {
        let path = host::parse(&b.path)?;
        if !host.stat(&path)?.kind.eq("folder") {
            return Err(ApiError::bad("Only a folder can be a system folder."));
        }
        if b.on && st.files.root().is_some_and(|root| drives::is_within(&host::Host::real(&root), &host::Host::real(&path))) {
            return Err(ApiError::conflict("this folder contains the active storage root"));
        }
        st.rules.mark_system(&path, b.on)?;
        let action = if b.on { "files.marked-system" } else { "files.unmarked-system" };
        let said = if b.on { "marked as a system folder for everyone" } else { "is no longer marked as a system folder" };
        global.note(action, &format!("The Owner: {} {said}.", path.display()));
        Ok(rule_answer(st.rules.kind_of(&path)))
    })
    .await
}

async fn host_delete(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<HostPathBody>) -> ApiResult<StatusCode> {
    host_call(st, move |_, host| host.delete(&host::parse(&b.path)?, who.person == people::OWNER)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A file from another device into a folder on this computer. It lands whole in the box's
/// holding folder beside the vault (on the SSD), is checked against what the sender said, is
/// copied into its folder under a hidden name, and gets its real name only once the copy
/// reads back the same (landing.rs).
async fn host_upload(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Query(q): Query<UploadQuery>, body: Body) -> ApiResult<Json<host::HostNode>> {
    let ready = host_upload_ready(&st, &caller, &who, &q).await?;
    host_upload_land(st, ready, q, body).await.map(Json)
}

/// An upload to a folder on this computer that passed every check before its first byte.
struct HostUpload {
    dir: PathBuf,
    ticket: transfers::Ticket,
}

/// Everything an upload to a folder on this computer is checked against before its body is
/// read (an upload in pieces, parts.rs, is checked here once, when it starts).
async fn host_upload_ready(st: &Shared, caller: &Caller, who: &Who, q: &UploadQuery) -> ApiResult<HostUpload> {
    let (parent, wanted) = (q.parent.clone(), q.name.clone());
    let dir = host_call(st.clone(), move |_, host| host.folder_for_new(&host::parse(&parent)?, &wanted)).await?;
    let disk = disk_text(&dir.join(&q.name));
    let ticket = st.transfers.begin(transfers::Kind::Upload, upload_start(st, caller, who, q, disk.clone(), disk));
    Ok(HostUpload { dir, ticket })
}

/// Reads the body of a checked upload to a folder on this computer and adds it.
async fn host_upload_land(st: Shared, ready: HostUpload, q: UploadQuery, body: Body) -> ApiResult<host::HostNode> {
    let HostUpload { dir, ticket } = ready;
    let body = counted_body(body, ticket.counter());
    let added: ApiResult<host::HostNode> = async {
        let holding = st.root.join(META_DIR).join("tmp");
        tokio::fs::create_dir_all(&holding).await?;
        let staged = holding.join(random_hex(16));
        let landed = receive(body, &staged).await?;
        if let Err(msg) = landing::check(&landed, q.size, q.sha256.as_deref()) {
            let _ = tokio::fs::remove_file(&staged).await;
            return Err(ApiError(StatusCode::UNPROCESSABLE_ENTITY, msg));
        }
        let left = staged.clone();
        let name = q.name.clone();
        let added = host_call(st.clone(), move |_, host| {
            let part = format!(".castle-upload-{}.part", random_hex(16));
            let path = landing::commit(&staged, &landed, &dir, &part, &name)?;
            host.stat(&path)
        })
        .await;
        if added.is_err() {
            let _ = tokio::fs::remove_file(&left).await;
        }
        added
    }
    .await;
    match &added {
        Ok(node) => {
            let disk = disk_text(Path::new(&node.id));
            ticket.landed(&node.name, &disk, &disk);
        }
        Err(e) => ticket.fail(&e.1),
    }
    added
}

/// Times a drive. The write test puts one file on it and deletes it again.
async fn host_speedtest(State(st): State<Shared>, Json(b): Json<SpeedBody>) -> ApiResult<Json<drives::SpeedResult>> {
    host_call(st, move |st, _| st.drives.speed_test(&b.path, b.write).map(Json).map_err(|msg| ApiError::conflict(&msg))).await
}

// ---------------------------------------------------------------------------------------
// A cloud bucket: files kept with a storage provider (see bucket.rs)
// ---------------------------------------------------------------------------------------

impl From<bucket::Fail> for ApiError {
    fn from(fail: bucket::Fail) -> Self {
        match fail {
            bucket::Fail::NotFound => Self::not_found(),
            bucket::Fail::Bad(msg) => Self(StatusCode::BAD_REQUEST, msg),
            bucket::Fail::Conflict(msg) => Self(StatusCode::CONFLICT, msg),
            bucket::Fail::Refused(msg) => Self(StatusCode::FORBIDDEN, msg),
            bucket::Fail::Upstream(msg) => Self(StatusCode::BAD_GATEWAY, msg),
        }
    }
}

async fn bucket_status(State(st): State<Shared>) -> Json<bucket::Status> {
    Json(st.bucket.status())
}

/// Keeps a bucket's keys, once the provider has accepted them.
async fn bucket_connect(State(st): State<Shared>, Json(b): Json<bucket::ConnectBody>) -> ApiResult<Json<bucket::Status>> {
    Ok(Json(st.bucket.connect(b).await?))
}

async fn bucket_disconnect(State(st): State<Shared>) -> ApiResult<Json<bucket::Status>> {
    st.bucket.disconnect()?;
    Ok(Json(st.bucket.status()))
}

async fn bucket_usage(State(st): State<Shared>) -> ApiResult<Json<bucket::Usage>> {
    Ok(Json(st.bucket.usage().await?))
}

async fn bucket_list(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<bucket::BucketNode>>> {
    Ok(Json(st.bucket.list(&q.path).await?))
}

async fn bucket_stat(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Json<bucket::BucketNode>> {
    Ok(Json(st.bucket.stat(&q.path).await?))
}

async fn bucket_file(State(st): State<Shared>, Query(q): Query<PathQuery>, headers: HeaderMap) -> ApiResult<Response> {
    Ok(st.bucket.file(&q.path, headers.get(header::RANGE)).await?)
}

async fn bucket_mkdir(State(st): State<Shared>, Json(b): Json<HostMkdirBody>) -> ApiResult<Json<bucket::BucketNode>> {
    Ok(Json(st.bucket.mkdir(&b.parent, &b.name).await?))
}

async fn bucket_rename(State(st): State<Shared>, Json(b): Json<HostRenameBody>) -> ApiResult<Json<bucket::BucketNode>> {
    Ok(Json(st.bucket.rename(&b.path, &b.name).await?))
}

async fn bucket_move(State(st): State<Shared>, Json(b): Json<HostMoveBody>) -> ApiResult<Json<bucket::BucketNode>> {
    Ok(Json(st.bucket.move_to(&b.path, &b.target).await?))
}

async fn bucket_delete(State(st): State<Shared>, Json(b): Json<HostPathBody>) -> ApiResult<StatusCode> {
    st.bucket.delete(&b.path).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// A file from the app into the bucket, passed on as it arrives. The provider has to be
/// told the size first, so an upload that does not say how long it is is refused.
async fn bucket_upload(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Query(q): Query<UploadQuery>, headers: HeaderMap, body: Body) -> ApiResult<Json<bucket::BucketNode>> {
    let length = headers
        .get(header::CONTENT_LENGTH)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.parse::<u64>().ok())
        .ok_or(ApiError(StatusCode::LENGTH_REQUIRED, "the upload did not say how big it is".into()))?;
    let key = if q.parent.is_empty() { q.name.clone() } else { format!("{}/{}", q.parent.trim_end_matches('/'), q.name) };
    let mut start = upload_start(&st, &caller, &who, &q, format!("Bucket: {key}"), String::new());
    start.size = Some(length);
    let ticket = st.transfers.begin(transfers::Kind::Upload, start);
    let body = counted_body(body, ticket.counter());
    match st.bucket.upload(&q.parent, &q.name, length, body).await {
        Ok(node) => {
            ticket.done();
            Ok(Json(node))
        }
        Err(e) => {
            let e = ApiError::from(e);
            ticket.fail(&e.1);
            Err(e)
        }
    }
}

/// Replaces a small text file in the bucket (the app's catalog editor).
async fn bucket_write(State(st): State<Shared>, Query(q): Query<PathQuery>, body: axum::body::Bytes) -> ApiResult<Json<bucket::BucketNode>> {
    Ok(Json(st.bucket.write(&q.path, body.to_vec()).await?))
}

// ---------------------------------------------------------------------------------------
// Theater: films, shows, music, photos and videos from folders (see theater.rs)
// ---------------------------------------------------------------------------------------

/// How often every library is walked again, to pick up what was added.
const THEATER_RESCAN: std::time::Duration = std::time::Duration::from_secs(60 * 60);
/// The box setting that holds the OpenSubtitles API key.
const OPENSUBTITLES_SETTING: &str = "theater.opensubtitlesKey";
/// The Ollama DOGS AI chats through, which it then uses in every copy on this computer.
const OLLAMA_SETTING: &str = "ai.ollamaUrl";

// ---------------------------------------------------------------------------------------
// What changed: the watched folders, compared day by day (see changes.rs)
// ---------------------------------------------------------------------------------------

/// Folders to watch, separated by ";", from Settings; empty watches the vault and every
/// place the vault may live in (the box's drives).
const CHANGES_SETTING: &str = "changes.folders";
/// The hour of the night the daily look runs, on the box's own clock.
const CHANGES_HOUR: u32 = 4;

fn watched_folders(st: &AppState) -> Vec<PathBuf> {
    let named: Vec<PathBuf> = read_settings(&st.root)
        .get(CHANGES_SETTING)
        .and_then(|v| v.as_str())
        .unwrap_or("")
        .split(';')
        .map(str::trim)
        .filter(|p| !p.is_empty())
        .map(PathBuf::from)
        .collect();
    if !named.is_empty() {
        return named;
    }
    let mut folders: Vec<PathBuf> = Vec::new();
    if let Some(places) = &st.places {
        if let Ok(entries) = std::fs::read_dir(&places.places) {
            let mut dirs: Vec<PathBuf> = entries.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect();
            dirs.sort();
            folders.extend(dirs);
        }
    }
    // The vault, unless a place being watched already holds it.
    if !folders.iter().any(|f| st.root.starts_with(f)) {
        folders.push(plain_path(&st.root));
    }
    folders
}

async fn changes_overview(State(st): State<Shared>) -> ApiResult<Json<changes::Overview>> {
    let folders = watched_folders(&st);
    Ok(Json(st.changes.overview(&folders)))
}

/// Looks now rather than at night. Answers at once; the look runs in the background.
async fn changes_check(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    std::thread::spawn(move || {
        let folders = watched_folders(&st);
        st.changes.run(&folders, META_DIR);
    });
    Ok(Json(serde_json::json!({ "running": true })))
}

/// How long until the next daily look.
fn until_changes_hour() -> std::time::Duration {
    use chrono::{Local, Timelike};
    let now = Local::now();
    let seconds_now = now.num_seconds_from_midnight() as i64;
    let target = (CHANGES_HOUR * 3600) as i64;
    let wait = if seconds_now < target { target - seconds_now } else { 24 * 3600 - seconds_now + target };
    std::time::Duration::from_secs(wait.max(60) as u64)
}

fn ollama_setting(root: &Path) -> Option<String> {
    read_settings(root).get(OLLAMA_SETTING).and_then(|v| v.as_str()).map(str::trim).filter(|v| !v.is_empty()).map(str::to_string)
}

#[derive(Deserialize)]
struct LibraryAddBody {
    path: String,
    kind: String,
    #[serde(default)]
    name: String,
    #[serde(default = "everyone")]
    audience: String,
}

fn everyone() -> String {
    "everyone".into()
}

#[derive(Deserialize)]
struct LibraryUpdateBody {
    id: String,
    name: Option<String>,
    audience: Option<String>,
}

#[derive(Deserialize)]
struct ScanBody {
    #[serde(default)]
    id: Option<String>,
}

#[derive(Deserialize)]
struct ItemsQuery {
    library: Option<String>,
}

#[derive(Deserialize)]
struct DetailsQuery {
    id: String,
    /// Ask the internet when nothing is known yet.
    #[serde(default)]
    fetch: bool,
}

#[derive(Deserialize)]
struct TheaterArtQuery {
    id: String,
    /// thumb (from the file) or poster (from the internet)
    kind: String,
}

async fn theater_call<T, F>(st: Shared, action: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> theater::TheaterResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st).map_err(|msg| ApiError::conflict(&msg)))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

/// How Theater sees the asker. An admin is taken at their word (the app asks "what would a
/// child see?"). Everyone else is a member whatever the call says, or less when it asks for
/// less: the role a call names never opens a library.
fn theater_role(who: &Who, asked: &str) -> String {
    match (who.admin, asked) {
        (true, role) => role.to_string(),
        (false, "Child" | "Guest") => asked.to_string(),
        (false, _) => "Member".into(),
    }
}

/// Refuses an item that is not in a library the asker's kind of person sees, as if it were
/// not there at all.
fn theater_shown(st: &AppState, who: &Who, id: &str) -> theater::TheaterResult<()> {
    if who.admin || st.theater.shown_to(id, &theater_role(who, "")) { Ok(()) } else { Err("That is no longer in Theater. Scan again.".into()) }
}

async fn theater_overview(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<theater::Overview>> {
    theater_call(st, move |st| Ok(if who.admin { st.theater.overview() } else { st.theater.overview_for(&theater_role(&who, "")) })).await.map(Json)
}

/// A folder on this computer becomes a library, then is walked straight away. Reading any
/// folder is the same power as Storage's "../", so it is allowed exactly when that is.
async fn theater_library_add(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<LibraryAddBody>) -> ApiResult<Json<theater::Library>> {
    if !who.master {
        return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
    }
    let path = host_call(st.clone(), move |_, host| {
        let path = host::parse(&b.path)?;
        host.stat(&path)?;
        Ok((path, b.kind, b.name, b.audience))
    })
    .await?;
    let library = theater_call(st.clone(), move |st| st.theater.add_library(&path.0, &path.1, &path.2, &path.3)).await?;
    let id = library.id.clone();
    std::thread::spawn(move || st.theater.scan(Some(&id)));
    Ok(Json(library))
}

async fn theater_library_update(State(st): State<Shared>, Json(b): Json<LibraryUpdateBody>) -> ApiResult<Json<theater::Library>> {
    theater_call(st, move |st| st.theater.update_library(&b.id, b.name.as_deref(), b.audience.as_deref())).await.map(Json)
}

async fn theater_library_remove(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    theater_call(st, move |st| st.theater.remove_library(&b.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// Starts walking the libraries again; answers at once.
async fn theater_scan(State(st): State<Shared>, Json(b): Json<ScanBody>) -> ApiResult<Json<serde_json::Value>> {
    if st.theater.is_scanning() {
        return Ok(Json(serde_json::json!({ "started": false })));
    }
    std::thread::spawn(move || st.theater.scan(b.id.as_deref()));
    Ok(Json(serde_json::json!({ "started": true })))
}

async fn theater_items(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<ItemsQuery>) -> ApiResult<Json<Vec<theater::Item>>> {
    theater_call(st, move |st| Ok(if who.admin { st.theater.items(q.library.as_deref()) } else { st.theater.items_for(q.library.as_deref(), &theater_role(&who, "")) })).await.map(Json)
}

/// One page of a kind's cards, sorted and grouped on the box: `?kind=photos&sort=added&group=folder&offset=60&limit=60`.
async fn theater_cards(State(st): State<Shared>, Extension(who): Extension<Who>, Query(mut q): Query<theater::cards::CardsQuery>) -> ApiResult<Json<theater::cards::Page>> {
    q.role = theater_role(&who, &q.role);
    theater_call(st, move |st| Ok(st.theater.cards_for(who.admin, &q))).await.map(Json)
}

async fn theater_search(State(st): State<Shared>, Extension(who): Extension<Who>, Query(mut q): Query<theater::cards::SearchQuery>) -> ApiResult<Json<theater::cards::Found>> {
    q.role = theater_role(&who, &q.role);
    theater_call(st, move |st| Ok(st.theater.search_for(who.admin, &q))).await.map(Json)
}

#[derive(Deserialize)]
struct TheaterDownloadBody {
    ids: Vec<String>,
    /// The name of the zip when there are several (an album, a show).
    #[serde(default)]
    name: String,
}

/// A link that saves Theater's files to this device: one file as it is, an album or a show
/// as a zip. Whoever may play them may save them.
async fn theater_download(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<TheaterDownloadBody>) -> ApiResult<Json<serde_json::Value>> {
    if b.ids.is_empty() || b.ids.len() > MAX_DOWNLOAD_ITEMS {
        return Err(ApiError::bad("pick between one and a thousand things to download"));
    }
    let ids = b.ids.clone();
    let paths = theater_call(st.clone(), move |st| {
        for id in &ids {
            theater_shown(st, &who, id)?;
        }
        st.theater.files(&ids)
    })
    .await?;
    let zip = paths.len() > 1;
    let first = paths[0].file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
    let name = if !zip {
        first
    } else {
        let given: String = b.name.chars().filter(|c| !c.is_control() && !matches!(c, '/' | '\\')).take(120).collect();
        format!("{}.zip", if given.trim().is_empty() { format!("Castle, {} files", paths.len()) } else { given.trim().to_string() })
    };
    let items = paths.into_iter().map(|path| download::Item { path, host: false, key: None }).collect();
    let ticket = st.downloads.open(name.clone(), items, zip, false, caller.session()).ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "downloads are unavailable".into()))?;
    Ok(Json(serde_json::json!({ "url": format!("/api/v1/download/{ticket}"), "name": name, "zip": zip })))
}

async fn theater_details(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<DetailsQuery>) -> ApiResult<Json<theater::DetailsAnswer>> {
    theater_call(st, move |st| {
        theater_shown(st, &who, &q.id)?;
        st.theater.details(&q.id, q.fetch)
    })
    .await
    .map(Json)
}

async fn theater_art(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<TheaterArtQuery>) -> ApiResult<Response> {
    let (path, mime) = theater_call(st, move |st| {
        theater_shown(st, &who, &q.id)?;
        match q.kind.as_str() {
            "poster" => st.theater.poster(&q.id),
            _ => st.theater.thumb(&q.id),
        }
    })
    .await
    .map_err(|_| ApiError::not_found())?;
    let mut res = stream::file(&path, None, &mime, stream::Offer::Inline).await?;
    // Pictures of an item change only when its file does, which changes its address.
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(res)
}

async fn theater_edit(State(st): State<Shared>, Json(b): Json<theater::EditBody>) -> ApiResult<Json<theater::Item>> {
    theater_call(st, move |st| st.theater.edit(b)).await.map(Json)
}

async fn theater_play(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<Json<theater::PlayLink>> {
    theater_call(st, move |st| {
        theater_shown(st, &who, &b.id)?;
        st.theater.play(&b.id, caller.session())
    })
    .await
    .map(Json)
}

/// Sends the small picture Theater keeps for a file: a photo made small, a frame of a
/// video, a song's cover. 404 when the file has none.
async fn small_picture(st: Shared, path: PathBuf) -> ApiResult<Response> {
    if !theater::has_picture(&path) {
        return Err(ApiError::not_found());
    }
    let (picture, mime) = theater_call(st, move |st| st.theater.thumb_file(&path)).await.map_err(|_| ApiError::not_found())?;
    let mut res = stream::file(&picture, None, &mime, stream::Offer::Inline).await?;
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    Ok(res)
}

/// A small picture of a file in the vault, for Storage's grid.
async fn thumb_file(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    if q.path.is_empty() {
        return Err(ApiError::bad("invalid path"));
    }
    let (path, key) = core_folders::readable(&st, &who, &q.path)?;
    if !std::fs::symlink_metadata(&path)?.is_file() {
        return Err(ApiError::not_found());
    }
    if let Some(key) = key.filter(|_| space::is_sealed_file(&path)) {
        return sealed_picture(path, key).await;
    }
    small_picture(st, path).await
}

/// The biggest photo in an encrypted space shown whole as its own thumbnail.
const SEALED_PICTURE_MAX: u64 = 16 * 1024 * 1024;

/// A photo in an encrypted space: opened in memory and sent whole, never made small on disk
/// (a thumbnail kept in the cache would be the photo, readable). Not for videos.
async fn sealed_picture(path: PathBuf, key: space::Key) -> ApiResult<Response> {
    let mime = crate::mime_of(&path);
    if !mime.starts_with("image/") {
        return Err(ApiError::not_found());
    }
    let bytes = tokio::task::spawn_blocking(move || -> std::io::Result<Vec<u8>> {
        use std::io::Read as _;
        let mut opener = space::Opener::new(std::fs::File::open(&path)?, &key)?;
        if opener.len() > SEALED_PICTURE_MAX {
            return Err(std::io::Error::other("too big for a thumbnail"));
        }
        let mut out = Vec::with_capacity(opener.len() as usize);
        opener.read_to_end(&mut out)?;
        Ok(out)
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map_err(|_| ApiError::not_found())?;
    let mut res = Response::new(Body::from(bytes));
    if let Ok(v) = HeaderValue::from_str(&mime) {
        res.headers_mut().insert(header::CONTENT_TYPE, v);
    }
    private_answer(res.headers_mut());
    Ok(res)
}

/// The same for a file elsewhere on the computer.
async fn host_thumb(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    let path = host_call(st.clone(), move |_, host| host.readable_file(&host::parse(&q.path)?)).await?;
    small_picture(st, path).await
}

/// A play link for a file in the vault, so Storage can show a photo, a film or a song in the
/// same player Theater uses. The link carries no token (a player cannot send one) and stops
/// working after a few hours.
async fn play_file(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Query(q): Query<PathQuery>) -> ApiResult<Json<theater::PlayLink>> {
    if q.path.is_empty() {
        return Err(ApiError::bad("invalid path"));
    }
    let (path, key) = core_folders::readable(&st, &who, &q.path)?;
    if !std::fs::symlink_metadata(&path)?.is_file() {
        return Err(ApiError::not_found());
    }
    if let Some(key) = key.filter(|_| space::is_sealed_file(&path)) {
        return theater_call(st, move |st| st.theater.play_sealed(path, caller.session(), key)).await.map(Json);
    }
    theater_call(st, move |st| st.theater.play_file(path, caller.session())).await.map(Json)
}

/// The same for a file elsewhere on the computer, under the rules Storage reads it by.
async fn host_play(State(st): State<Shared>, Extension(caller): Extension<Caller>, Query(q): Query<PathQuery>) -> ApiResult<Json<theater::PlayLink>> {
    let path = host_call(st.clone(), move |_, host| host.readable_file(&host::parse(&q.path)?)).await?;
    theater_call(st, move |st| st.theater.play_file(path, caller.session())).await.map(Json)
}

async fn theater_subtitles(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<serde_json::Value>> {
    theater_call(st, move |st| {
        let key = read_settings(&st.root).get(OPENSUBTITLES_SETTING).and_then(|v| v.as_str()).unwrap_or("").to_string();
        st.theater.fetch_subtitles(&b.id, &key).map(|found| serde_json::json!({ "found": found }))
    })
    .await
    .map(Json)
}

/// A ticket is the 32 hex characters this box made; anything else is refused before lookup.
fn valid_ticket(ticket: &str) -> bool {
    ticket.len() == 32 && ticket.chars().all(|c| c.is_ascii_hexdigit())
}

/// What a play link opens, for a video or audio player. Needs no token: the ticket is the
/// permission, for one file, for a few hours.
/// Play links carry their own permission, but no more than the session that asked for them:
/// a link whose session has ended (signed out, unused too long) opens nothing. What they send
/// is not kept by any cache either.
async fn media_guard(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let ticket = req.uri().path().trim_start_matches("/api/v1/media/").split('/').next().unwrap_or("").to_string();
    let owner = st.theater.ticket_owner(&ticket);
    let allowed = match owner.as_deref() {
        None => true, // not a link: the handler answers 404
        Some("") => true, // asked for with the box token, which rotating ends
        Some(id) => st.sessions.alive_id(id),
    };
    let mut res = if allowed { next.run(req).await } else { ApiError::not_found().into_response() };
    private_answer(res.headers_mut());
    res
}

async fn media(State(st): State<Shared>, UrlPath(ticket): UrlPath<String>, headers: HeaderMap) -> ApiResult<Response> {
    if !valid_ticket(&ticket) {
        return Err(ApiError::not_found());
    }
    let path = st.theater.ticket_file(&ticket).ok_or_else(ApiError::not_found)?;
    if st.theater.ticket_owner(&ticket).is_some_and(|id| member_ticket(&st, &id)) {
        // A Theater library may live outside the vault and drives (a folder chosen in setup):
        // walk again from that library's folder, refusing links, as storage does from its root.
        match st.theater.library_root_of(&path) {
            Some(root) => {
                let relative = path.strip_prefix(&root).map_err(|_| ApiError::not_found())?;
                let parts: Option<Vec<_>> = relative.iter().map(|s| s.to_str()).collect();
                resolve(&root, &parts.ok_or_else(ApiError::not_found)?.join("/"))?;
            }
            None => recheck_storage(&st, &path)?,
        }
    }
    let mime = theater::media_type(&path.to_string_lossy());
    match st.theater.ticket_key(&ticket).filter(|_| space::is_sealed_file(&path)) {
        Some(key) => Ok(stream::sealed(&path, key, headers.get(header::RANGE), &mime, stream::Offer::Inline).await?),
        None => Ok(stream::file(&path, headers.get(header::RANGE), &mime, stream::Offer::Inline).await?),
    }
}

async fn media_subtitle(State(st): State<Shared>, UrlPath((ticket, n)): UrlPath<(String, usize)>) -> ApiResult<Response> {
    if !valid_ticket(&ticket) {
        return Err(ApiError::not_found());
    }
    let text = tokio::task::spawn_blocking(move || st.theater.ticket_subtitle(&ticket, n))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .ok_or_else(ApiError::not_found)?;
    Ok(vtt_response(text))
}

/// A play link's captions track: the captions file, or an empty track when there is none.
async fn media_captions(State(st): State<Shared>, UrlPath(ticket): UrlPath<String>) -> ApiResult<Response> {
    if !valid_ticket(&ticket) {
        return Err(ApiError::not_found());
    }
    let text = tokio::task::spawn_blocking(move || st.theater.ticket_captions(&ticket))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .ok_or_else(ApiError::not_found)?;
    Ok(vtt_response(text))
}

fn vtt_response(text: String) -> Response {
    let mut res = Response::new(Body::from(text));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/vtt; charset=utf-8"));
    res
}

// ---------------------------------------------------------------------------------------
// Contacts and Comms: each person's address book and messages (see contacts.rs, comms.rs)
// ---------------------------------------------------------------------------------------

/// A contacts file is at most this big. Comms' own import is streamed and has no cap.
const CONTACTS_UPLOAD_MAX: usize = 64 * 1024 * 1024;
/// A report from a script run carries at most one picture of its screen.
const CLONES_REPORT_MAX: usize = 10 * 1024 * 1024;
const CLONES_REPORT_PATH: &str = "/api/v1/clones/report";

/// The person a box has until it grows accounts (the app's OWNER).
fn owner() -> String {
    "owner".into()
}

#[derive(Deserialize)]
struct PersonQuery {
    #[serde(default = "owner")]
    person: String,
}

#[derive(Deserialize)]
struct PersonItemQuery {
    #[serde(default = "owner")]
    person: String,
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    /// For export: the cards to write, comma separated; all of them when absent.
    #[serde(default)]
    ids: Option<String>,
}

#[derive(Deserialize)]
struct ContactSaveBody {
    #[serde(default = "owner")]
    person: String,
    contact: contacts::Contact,
}

#[derive(Deserialize)]
struct PersonIdsBody {
    #[serde(default = "owner")]
    person: String,
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct PersonIdBody {
    #[serde(default = "owner")]
    person: String,
    id: String,
}

#[derive(Deserialize)]
struct RestoreCopyBody {
    #[serde(default = "owner")]
    person: String,
    at: u64,
}

#[derive(Deserialize)]
struct ThreadQuery {
    #[serde(default = "owner")]
    person: String,
    id: String,
    before: Option<u64>,
}

#[derive(Deserialize)]
struct CommsSearchQuery {
    #[serde(default = "owner")]
    person: String,
    #[serde(default)]
    q: String,
}

#[derive(Deserialize)]
struct CommsImportQuery {
    #[serde(default = "owner")]
    person: String,
    name: String,
    /// The phone's minutes behind UTC, as a browser's getTimezoneOffset says it.
    #[serde(default)]
    offset: i64,
}

/// Whose address book or messages a call is about. An admin names the person, as the app
/// always has. Everyone else reaches their own and nothing else, whatever the call names: the
/// box picks it from who is signed in, as it does for a calendar.
fn own_or(who: &Who, asked: String) -> String {
    if who.admin { asked } else { who.person.clone() }
}

async fn blocking<T, F>(st: Shared, action: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> Result<T, String> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st).map_err(|msg| ApiError::conflict(&msg)))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

/// A whole small body, refused past `max`.
async fn small_body(body: Body, max: usize) -> ApiResult<Vec<u8>> {
    axum::body::to_bytes(body, max)
        .await
        .map(|b| b.to_vec())
        .map_err(|_| ApiError(StatusCode::PAYLOAD_TOO_LARGE, "that file is too big".into()))
}

async fn contacts_list(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonQuery>) -> ApiResult<Json<Vec<contacts::Contact>>> {
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.contacts.list(&person)).await.map(Json)
}

async fn contacts_save(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<ContactSaveBody>) -> ApiResult<Json<contacts::Contact>> {
    let person = own_or(&who, b.person);
    blocking(st, move |st| st.contacts.save(&person, b.contact)).await.map(Json)
}

async fn contacts_delete(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PersonIdsBody>) -> ApiResult<Json<serde_json::Value>> {
    let person = own_or(&who, b.person);
    blocking(st, move |st| st.contacts.delete(&person, &b.ids)).await.map(|n| Json(serde_json::json!({ "deleted": n })))
}

/// A vCard file from a phone, Google or iCloud.
async fn contacts_import(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>, body: Body) -> ApiResult<Json<contacts::ImportReport>> {
    let bytes = small_body(body, CONTACTS_UPLOAD_MAX).await?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let source = if q.name.is_empty() { "a contacts file".to_string() } else { q.name };
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.contacts.import(&person, &text, &source)).await.map(Json)
}

/// The book as a .vcf, which an Android phone or an iPhone opens to add every card back.
async fn contacts_export(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>) -> ApiResult<Response> {
    let ids: Option<Vec<String>> = q.ids.map(|ids| ids.split(',').map(str::to_string).filter(|s| !s.is_empty()).collect());
    let person = own_or(&who, q.person);
    let text = blocking(st, move |st| st.contacts.export(&person, ids.as_deref())).await?;
    let mut res = Response::new(Body::from(text));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/vcard; charset=utf-8"));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"contacts.vcf\""));
    Ok(res)
}

async fn contacts_duplicates(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonQuery>) -> ApiResult<Json<Vec<contacts::Duplicate>>> {
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.contacts.duplicates(&person)).await.map(Json)
}

async fn contacts_merge(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PersonIdsBody>) -> ApiResult<Json<contacts::Contact>> {
    let person = own_or(&who, b.person);
    blocking(st, move |st| st.contacts.merge(&person, &b.ids)).await.map(Json)
}

async fn contacts_history(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonQuery>) -> ApiResult<Json<Vec<contacts::Snapshot>>> {
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.contacts.snapshots(&person)).await.map(Json)
}

async fn contacts_restore(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<RestoreCopyBody>) -> ApiResult<Json<serde_json::Value>> {
    let person = own_or(&who, b.person);
    blocking(st, move |st| st.contacts.restore(&person, b.at)).await.map(|n| Json(serde_json::json!({ "count": n })))
}

async fn contacts_photo(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>) -> ApiResult<Response> {
    let person = own_or(&who, q.person);
    let (path, mime) = blocking(st, move |st| st.contacts.photo(&person, &q.id)).await.map_err(|_| ApiError::not_found())?;
    let mut res = stream::file(&path, None, &mime, stream::Offer::Inline).await?;
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
    Ok(res)
}

/// Sets a card's picture: the image is the body. An empty body takes the picture away.
async fn contacts_photo_set(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>, headers: HeaderMap, body: Body) -> ApiResult<Json<contacts::Contact>> {
    let bytes = small_body(body, contacts::MAX_PHOTO).await?;
    let mime = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).unwrap_or("").split(';').next().unwrap_or("").trim().to_lowercase();
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.contacts.set_photo(&person, &q.id, &mime, &bytes)).await.map(Json)
}

async fn comms_overview(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonQuery>) -> ApiResult<Json<comms::Overview>> {
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.comms.overview(&person)).await.map(Json)
}

async fn comms_thread(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<ThreadQuery>) -> ApiResult<Json<comms::Thread>> {
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.comms.thread(&person, &q.id, q.before)).await.map(Json)
}

async fn comms_search(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<CommsSearchQuery>) -> ApiResult<Json<Vec<comms::Hit>>> {
    let person = own_or(&who, q.person);
    blocking(st, move |st| st.comms.search(&person, &q.q)).await.map(Json)
}

async fn comms_delete(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PersonIdBody>) -> ApiResult<StatusCode> {
    let person = own_or(&who, b.person);
    blocking(st, move |st| st.comms.delete(&person, &b.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn comms_file(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>, headers: HeaderMap) -> ApiResult<Response> {
    let person = own_or(&who, q.person);
    let (path, mime) = blocking(st, move |st| st.comms.file(&person, &q.name)).await.map_err(|_| ApiError::not_found())?;
    // Pictures and recordings are shown in place; anything else is only ever downloaded.
    let offer = if mime.starts_with("image/") || mime.starts_with("audio/") || mime.starts_with("video/") { stream::Offer::Inline } else { stream::Offer::Download };
    Ok(stream::file(&path, headers.get(header::RANGE), &mime, offer).await?)
}

// ---------------------------------------------------------------------------------------
// Links: pages a person saved from the internet (see links.rs)
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct LinkAddBody {
    #[serde(default = "owner")]
    person: String,
    /// An address, or the words a phone's Share sent with one in them.
    url: String,
    #[serde(default)]
    note: String,
}

#[derive(Deserialize)]
struct LinkUpdateBody {
    #[serde(default = "owner")]
    person: String,
    id: String,
    title: Option<String>,
    note: Option<String>,
    tags: Option<Vec<String>>,
}

async fn links_list(State(st): State<Shared>, Query(q): Query<CommsSearchQuery>) -> ApiResult<Json<Vec<links::Card>>> {
    blocking(st, move |st| st.links.list(&q.person, &q.q)).await.map(Json)
}

async fn links_item(State(st): State<Shared>, Query(q): Query<PersonItemQuery>) -> ApiResult<Json<links::Link>> {
    blocking(st, move |st| st.links.get(&q.person, &q.id)).await.map(Json).map_err(|_| ApiError::not_found())
}

async fn links_picture(State(st): State<Shared>, Query(q): Query<PersonItemQuery>, headers: HeaderMap) -> ApiResult<Response> {
    let (path, mime) = blocking(st, move |st| st.links.picture(&q.person, &q.id)).await.map_err(|_| ApiError::not_found())?;
    Ok(stream::file(&path, headers.get(header::RANGE), mime, stream::Offer::Inline).await?)
}

/// Reads the page before answering, which takes as long as the site does (a few seconds).
async fn links_add(State(st): State<Shared>, Json(b): Json<LinkAddBody>) -> ApiResult<Json<links::Link>> {
    blocking(st, move |st| st.links.add(&b.person, &b.url, &b.note)).await.map(Json)
}

async fn links_refresh(State(st): State<Shared>, Json(b): Json<PersonIdBody>) -> ApiResult<Json<links::Link>> {
    blocking(st, move |st| st.links.refresh(&b.person, &b.id)).await.map(Json)
}

async fn links_update(State(st): State<Shared>, Json(b): Json<LinkUpdateBody>) -> ApiResult<Json<links::Link>> {
    blocking(st, move |st| st.links.update(&b.person, &b.id, b.title, b.note, b.tags)).await.map(Json)
}

async fn links_delete(State(st): State<Shared>, Json(b): Json<PersonIdBody>) -> ApiResult<StatusCode> {
    blocking(st, move |st| st.links.delete(&b.person, &b.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

/// An export from a phone or a service, streamed to disk, then read in the background:
/// a whole Takeout can take minutes. The app watches /comms until it is done. Contacts
/// files found inside go to Contacts.
/// The largest messages export one import takes (it is unpacked and read on the box).
const COMMS_IMPORT_MAX: u64 = 2 << 30;

async fn comms_import(
    State(st): State<Shared>,
    Extension(who): Extension<Who>,
    Query(mut q): Query<CommsImportQuery>,
    headers: HeaderMap,
    body: Body,
) -> ApiResult<Json<serde_json::Value>> {
    let said = headers.get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok());
    if said.is_some_and(|n| n > COMMS_IMPORT_MAX) {
        return Err(ApiError(StatusCode::PAYLOAD_TOO_LARGE, "a messages export of at most 2 GB".into()));
    }
    let name: String = q.name.chars().filter(|c| !c.is_control() && *c != '/' && *c != '\\').take(200).collect();
    if name.trim().is_empty() {
        return Err(ApiError::bad("the file needs a name"));
    }
    q.person = own_or(&who, std::mem::take(&mut q.person));
    st.comms.begin(&q.person, &name).map_err(|e| ApiError::conflict(&e))?;
    let tmp_dir = st.root.join(META_DIR).join("tmp");
    let tmp = tmp_dir.join(random_hex(16));
    let received = async {
        tokio::fs::create_dir_all(&tmp_dir).await?;
        receive_at_most(body, &tmp, COMMS_IMPORT_MAX).await.map(|_| ())
    }
    .await;
    if let Err(e) = received {
        st.comms.cancel();
        return Err(e);
    }
    std::thread::spawn(move || {
        if let Ok(found) = st.comms.import(&q.person, &tmp, &name, q.offset) {
            println!("[castled] comms: {name} added {} messages", found.report.added());
            for (source, text) in found.vcards {
                let _ = st.contacts.import(&q.person, &text, &source);
            }
        }
        let _ = std::fs::remove_file(&tmp);
    });
    Ok(Json(serde_json::json!({ "started": true })))
}

// ---------------------------------------------------------------------------------------
// Steam cache: games downloaded once, shared over the home network (see steam.rs, dns.rs)
// ---------------------------------------------------------------------------------------

/// Where the cache listens when turned on from the app: every address, port 80, which is
/// where Steam looks for it.
const STEAM_CACHE_DEFAULT: &str = "0.0.0.0:80";
const DNS_DEFAULT: &str = "0.0.0.0:53";
/// Box settings that remember the cache and DNS were turned on, for the next start.
const STEAM_CACHE_SETTING: &str = "steam.cacheAddress";
const DNS_SETTING: &str = "steam.dnsAddress";
/// How often game details are matched and refreshed in the background.
const STEAM_REFRESH: std::time::Duration = std::time::Duration::from_secs(10 * 60);

#[derive(Deserialize)]
struct AppQuery {
    app: u32,
}

#[derive(Deserialize)]
struct SearchQuery {
    q: String,
}

#[derive(Deserialize)]
struct KeepBody {
    app: u32,
    #[serde(default = "yes")]
    keep: bool,
}

#[derive(Deserialize)]
struct AppBody {
    app: u32,
}

/// This computer's address in the home: the one it would use to reach the internet. No
/// packet is sent to find it.
fn home_address() -> Option<std::net::Ipv4Addr> {
    let socket = std::net::UdpSocket::bind("0.0.0.0:0").ok()?;
    socket.connect("1.1.1.1:53").ok()?;
    match socket.local_addr().ok()?.ip() {
        std::net::IpAddr::V4(ip) if !ip.is_unspecified() => Some(ip),
        _ => None,
    }
}

/// Starts the cache's own listener, for Steam clients in the home. No token: Steam cannot
/// send one, and the cache answers only Steam content requests.
async fn start_steam_cache(st: &Shared, addr: SocketAddr) -> Result<(), String> {
    if st.steam.listening.lock().map(|l| l.is_some()).unwrap_or(false) {
        return Ok(());
    }
    let listener = tokio::net::TcpListener::bind(addr).await.map_err(|e| format!("The Steam cache could not listen on {addr}: {e}. Another program may be using that port."))?;
    *st.steam.listening.lock().map_err(|_| "The cache is unavailable".to_string())? = Some(addr);
    let app = steam::router(st.steam.clone()).into_make_service_with_connect_info::<SocketAddr>();
    tokio::spawn(async move {
        let _ = axum::serve(listener, app).await;
    });
    println!("steam cache: listening on http://{addr}");
    Ok(())
}

async fn start_dns(st: &Shared, addr: SocketAddr) -> Result<(), String> {
    if st.dns.lock().map(|d| d.is_some()).unwrap_or(false) {
        return Ok(());
    }
    let ip = home_address().ok_or("This computer's address in the home could not be found.")?;
    let upstream: SocketAddr = std::env::var("CASTLE_DNS_UPSTREAM").unwrap_or_else(|_| dns::DEFAULT_UPSTREAM.into()).parse().map_err(|_| "CASTLE_DNS_UPSTREAM is not an address".to_string())?;
    // Bind first, so a port already taken is reported now rather than lost in a task.
    drop(tokio::net::UdpSocket::bind(addr).await.map_err(|e| format!("The DNS server could not listen on {addr}: {e}. Port 53 is often taken, or needs administrator rights."))?);
    *st.dns.lock().map_err(|_| "DNS is unavailable".to_string())? = Some(addr);
    tokio::spawn(async move {
        if let Err(e) = dns::run(addr, ip, upstream).await {
            eprintln!("[castled] dns stopped: {e}");
        }
    });
    println!("dns: listening on {addr}, sending Steam to {ip}");
    Ok(())
}

fn remember_setting(root: &Path, key: &str, value: &str) {
    let mut saved = read_settings(root);
    saved.insert(key.into(), serde_json::Value::String(value.into()));
    let tmp = settings_file(root).with_extension("json.tmp");
    if std::fs::write(&tmp, serde_json::to_vec_pretty(&saved).unwrap_or_default()).is_ok() {
        let _ = std::fs::rename(tmp, settings_file(root));
    }
}

async fn steam_overview(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let (resolved, points_here) = steam::steam_points_here().await;
    let state = st.clone();
    let (apps, downloading, totals, local) = tokio::task::spawn_blocking(move || {
        let local = steam::local_games();
        (state.steam.apps(&local), state.steam.downloading(), state.steam.totals(), local.len())
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(serde_json::json!({
        "listening": st.steam.listening.lock().ok().and_then(|l| l.map(|a| a.to_string())),
        "dns": st.dns.lock().ok().and_then(|d| d.map(|a| a.to_string())),
        "boxAddress": home_address().map(|ip| ip.to_string()),
        "cacheDir": plain_path(st.steam.dir()).to_string_lossy(),
        "steamPointsHere": points_here,
        "resolved": resolved,
        "totals": totals,
        "apps": apps,
        "downloading": downloading,
        "installedHere": local,
        "canTurnOn": st.loopback,
    })))
}

async fn steam_art(State(st): State<Shared>, Query(q): Query<AppQuery>) -> ApiResult<Response> {
    let path = st.steam.art(q.app).ok_or_else(ApiError::not_found)?;
    let mut res = stream::file(&path, None, "image/jpeg", stream::Offer::Inline).await?;
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(res)
}

async fn steam_search(Query(q): Query<SearchQuery>) -> ApiResult<Json<Vec<steam::Found>>> {
    let query = q.q.trim().chars().take(100).collect::<String>();
    if query.is_empty() {
        return Ok(Json(Vec::new()));
    }
    tokio::task::spawn_blocking(move || steam::search(&query))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
        .map_err(|msg| ApiError(StatusCode::BAD_GATEWAY, msg))
}

async fn steam_local() -> ApiResult<Json<Vec<steam::LocalGame>>> {
    tokio::task::spawn_blocking(steam::local_games).await.map(Json).map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

/// Chooses a game to keep (or stops keeping it), then fetches its details in the background.
async fn steam_keep(State(st): State<Shared>, Json(b): Json<KeepBody>) -> ApiResult<StatusCode> {
    st.steam.keep(b.app, b.keep);
    let state = st.clone();
    std::thread::spawn(move || state.steam.refresh(&steam::local_games()));
    Ok(StatusCode::NO_CONTENT)
}

async fn steam_purge(State(st): State<Shared>, Json(b): Json<AppBody>) -> ApiResult<Json<serde_json::Value>> {
    let freed = tokio::task::spawn_blocking(move || st.steam.purge(b.app, &steam::local_games()))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map_err(|msg| ApiError::conflict(&msg))?;
    Ok(Json(serde_json::json!({ "freed": freed })))
}

async fn steam_refresh(State(st): State<Shared>) -> ApiResult<StatusCode> {
    std::thread::spawn(move || st.steam.refresh(&steam::local_games()));
    Ok(StatusCode::ACCEPTED)
}

/// Turns the cache on from the app. It listens to the whole home network, so only from
/// this computer; it is remembered for the next start.
async fn steam_enable(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    let addr: SocketAddr = STEAM_CACHE_DEFAULT.parse().map_err(|_| ApiError::bad("bad address"))?;
    start_steam_cache(&st, addr).await.map_err(|msg| ApiError::conflict(&msg))?;
    remember_setting(&st.root, STEAM_CACHE_SETTING, STEAM_CACHE_DEFAULT);
    Ok(Json(serde_json::json!({ "listening": addr.to_string() })))
}

async fn steam_dns_enable(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    let addr: SocketAddr = DNS_DEFAULT.parse().map_err(|_| ApiError::bad("bad address"))?;
    start_dns(&st, addr).await.map_err(|msg| ApiError::conflict(&msg))?;
    remember_setting(&st.root, DNS_SETTING, DNS_DEFAULT);
    Ok(Json(serde_json::json!({ "dns": addr.to_string() })))
}

// ---------------------------------------------------------------------------------------
// AI: DOGS AI's server, run by the box (see ai.rs)
// ---------------------------------------------------------------------------------------

async fn ai_status(State(st): State<Shared>) -> ApiResult<Json<ai::Status>> {
    tokio::task::spawn_blocking(move || st.ai.status()).await.map(Json).map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

/// Starting and stopping run programs on this computer, so only from this computer.
async fn ai_start(State(st): State<Shared>) -> ApiResult<Json<ai::Status>> {
    local_only(&st)?;
    tokio::task::spawn_blocking(move || {
        st.ai.start(ollama_setting(&st.root).as_deref()).map_err(|msg| ApiError::conflict(&msg))?;
        // Give it a moment to open its port, so the answer says whether it is up.
        for _ in 0..20 {
            if st.ai.status().running {
                break;
            }
            std::thread::sleep(std::time::Duration::from_millis(250));
        }
        Ok(Json(st.ai.status()))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

async fn ai_stop(State(st): State<Shared>) -> ApiResult<Json<ai::Status>> {
    local_only(&st)?;
    tokio::task::spawn_blocking(move || {
        st.ai.stop();
        Json(st.ai.status())
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

// ---------------------------------------------------------------------------------------
// Phoenix: the cleaner and the set-up of a fresh Windows PC (see phoenix.rs)
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct PhoenixCleanQuery {
    #[serde(default)]
    platform: String,
    #[serde(default)]
    serial: String,
}

#[derive(Deserialize)]
struct PhoenixCleanBody {
    #[serde(default)]
    platform: String,
    #[serde(default)]
    serial: String,
    ids: Vec<String>,
}

#[derive(Deserialize)]
struct PhoenixSearchQuery {
    #[serde(default)]
    q: String,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct PhoenixAnswerBody {
    admin_password: String,
    #[serde(default)]
    user_password: String,
}

async fn phoenix_status(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let can_change = st.loopback;
    blocking(st, move |st| {
        let mut status = st.phoenix.status();
        status["canChange"] = serde_json::json!(can_change);
        Ok(status)
    })
    .await
    .map(Json)
}

async fn phoenix_devices(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    blocking(st, |st| st.phoenix.devices()).await.map(Json)
}

/// Looks, and deletes nothing. A PC with a full Temp folder takes ten to twenty seconds.
async fn phoenix_scan(State(st): State<Shared>, Query(q): Query<PhoenixCleanQuery>) -> ApiResult<Json<serde_json::Value>> {
    blocking(st, move |st| st.phoenix.scan(&q.platform, &q.serial)).await.map(Json)
}

/// Deleting files on this computer, or on a phone plugged into it, only from this computer.
async fn phoenix_clean(State(st): State<Shared>, Json(b): Json<PhoenixCleanBody>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    blocking(st, move |st| {
        let done = st.phoenix.clean(&b.platform, &b.serial, &b.ids)?;
        let freed = done["freedBytes"].as_u64().unwrap_or(0);
        st.security.record("phoenix.cleaned", &format!("{} rules, {} MB freed", b.ids.len(), freed / 1_048_576));
        Ok(done)
    })
    .await
    .map(Json)
}

async fn phoenix_setup(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    blocking(st, |st| st.phoenix.setup()).await.map(Json)
}

async fn phoenix_setup_save(State(st): State<Shared>, Json(b): Json<serde_json::Value>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    blocking(st, move |st| st.phoenix.save_setup(&b)).await.map(Json)
}

async fn phoenix_choco(State(st): State<Shared>, Query(q): Query<PhoenixSearchQuery>) -> ApiResult<Json<serde_json::Value>> {
    blocking(st, move |st| st.phoenix.search(&q.q)).await.map(Json)
}

async fn phoenix_script(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    blocking(st, |st| st.phoenix.script()).await.map(Json)
}

/// Takes account passwords, so only from this computer, where they never cross the network.
async fn phoenix_answer_file(State(st): State<Shared>, Json(b): Json<PhoenixAnswerBody>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    blocking(st, move |st| st.phoenix.answer_file(&b.admin_password, &b.user_password)).await.map(Json)
}

// ---------------------------------------------------------------------------------------
// Clones: machines and automations in Clonewars VMs (see clones.rs)
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct BotIdBody {
    id: String,
    #[serde(default)]
    bot: String,
}

/// Runs one clones action off the async threads: these read files, scan processes and
/// can wait on git.
async fn clones_call<T, F>(st: Shared, action: F) -> ApiResult<Json<T>>
where
    T: Send + 'static,
    F: FnOnce(&Arc<clones::Clones>) -> clones::ClonesResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || match st.clones.read().ok().and_then(|slot| slot.clone()) {
        Some(clones) => action(&clones).map(Json).map_err(|msg| ApiError(StatusCode::CONFLICT, msg)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --clonewars".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

// ---------------------------------------------------------------------------------------
// Arcade save data
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct RestoreBody {
    id: String,
    hash: String,
}

/// Runs a save-data action against the games folder, off the async threads.
async fn saves_call<T, F>(st: Shared, action: F) -> ApiResult<Json<T>>
where
    T: Send + 'static,
    F: FnOnce(&AppState, &arcade::Arcade) -> saves::SavesResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || match st.arcade.read().ok().and_then(|slot| slot.clone()) {
        Some(arcade) => action(&st, &arcade).map(Json).map_err(|msg| ApiError(StatusCode::CONFLICT, msg)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --arcade".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

async fn saves_list(State(st): State<Shared>) -> ApiResult<Json<Vec<saves::SaveFile>>> {
    saves_call(st, |st, arcade| Ok(st.saves.list(arcade.root(), &arcade.rom_index()))).await
}

async fn saves_record(State(st): State<Shared>) -> ApiResult<Json<saves::Recorded>> {
    saves_call(st, |st, arcade| st.saves.record(arcade.root())).await
}

async fn saves_history(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Json<Vec<saves::Version>>> {
    saves_call(st, move |st, _| Ok(st.saves.history(&q.path))).await
}

/// Writes to the games drive, so like launching a game it works from this computer only.
async fn saves_restore(State(st): State<Shared>, Json(b): Json<RestoreBody>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    saves_call(st, move |st, arcade| st.saves.restore(arcade.root(), &b.id, &b.hash).map(|()| serde_json::json!({ "restored": true }))).await
}

// ---------------------------------------------------------------------------------------
// Turning Clones and Arcade on while the box runs
// ---------------------------------------------------------------------------------------
//
// Both sections run programs, so the caller never names the folder: a web page must not be
// able to point the box at a folder of programs of its choosing. The box looks in a fixed
// set of places itself, and only when it is reachable from this computer alone.

/// The folders to look in for Castle's clonewars folder: CASTLE_CLONEWARS_DIR, then a
/// `clonewars` folder beside or above the daemon's own program and its working folder
/// (which is where it sits in a checkout of Castle).
/// As the Windows service (SYSTEM), never by looking around: service_paths.rs.
fn clonewars_candidates() -> Vec<PathBuf> {
    let around = || {
        let mut found = Vec::new();
        let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
        for start in starts.into_iter().flatten() {
            // In a checkout the daemon is castled/ and Clones is app/clonewars beside it.
            found.extend(start.ancestors().flat_map(|dir| [dir.join("clonewars"), dir.join("app").join("clonewars")]));
        }
        found
    };
    service_paths::places(std::env::var("CASTLE_CLONEWARS_DIR").ok().map(PathBuf::from), around, service_paths::as_service())
}

/// The folders to look in for a games folder: CASTLE_ARCADE_DIR, then `Games` at the top of
/// every drive (Windows) or of every mounted disk (Linux).
fn arcade_candidates() -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = std::env::var("CASTLE_ARCADE_DIR").ok().map(PathBuf::from).into_iter().collect();
    if service_paths::as_service() {
        return found; // drive roots are anyone's to fill
    }
    if cfg!(windows) {
        found.extend(('C'..='Z').map(|letter| PathBuf::from(format!(r"{letter}:\Games"))));
    } else {
        // Removable disks mount one or two folders deep under these.
        for base in ["/media", "/run/media", "/mnt", "/mount"] {
            let Ok(first) = std::fs::read_dir(base) else { continue };
            for mount in first.flatten().map(|entry| entry.path()) {
                found.push(mount.join("Games"));
                if let Ok(second) = std::fs::read_dir(&mount) {
                    found.extend(second.flatten().map(|entry| entry.path().join("Games")));
                }
            }
        }
    }
    found
}

/// The real location of a folder that programs will be started from.
///
/// On Windows, resolving a path yields the long form that starts with `\\?\`, which the
/// system accepts but many programs do not: RetroArch started with its own path, core and
/// game in that form sits there with no window. So the ordinary `C:\...` form is handed on.
fn program_folder(dir: &Path) -> std::io::Result<PathBuf> {
    let resolved = dir.canonicalize()?;
    Ok(plain_path(&resolved))
}

fn plain_path(path: &Path) -> PathBuf {
    const LONG_FORM: &str = r"\\?\";
    let text = path.to_string_lossy();
    match text.strip_prefix(LONG_FORM) {
        // Only a drive path can drop the prefix; a network path in this form cannot.
        Some(rest) if rest.as_bytes().get(1) == Some(&b':') => PathBuf::from(rest),
        _ => path.to_path_buf(),
    }
}

fn local_only(st: &AppState) -> ApiResult<()> {
    if st.loopback {
        Ok(())
    } else {
        Err(ApiError(StatusCode::FORBIDDEN, "this can only be turned on from the computer the box runs on".into()))
    }
}

async fn clones_enable(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    tokio::task::spawn_blocking(move || {
        // On already: what it runs is not forgotten for a second one.
        if st.clones.read().is_ok_and(|slot| slot.is_some()) {
            return Ok(Json(serde_json::json!({ "on": true })));
        }
        let dir = clonewars_candidates()
            .into_iter()
            .filter_map(|dir| program_folder(&dir).ok())
            .find(|dir| clones::looks_like_clonewars(dir))
            .ok_or_else(|| ApiError(StatusCode::CONFLICT, "No clonewars folder was found near the box. Start the box with --clonewars and its path.".into()))?;
        service_paths::runnable(&dir).map_err(|why| ApiError(StatusCode::CONFLICT, why))?;
        let port = st.listen.parse::<SocketAddr>().map(|a| a.port()).unwrap_or(8787);
        let clones = running_clones(clones::Clones::new(dir, st.root.join(META_DIR).join("clones"), st.loopback).with_policy(stable_proxy::policy(&st.setup, &st.root)), port);
        *st.clones.write().map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))? = Some(clones);
        Ok(Json(serde_json::json!({ "on": true })))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

async fn arcade_enable(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    local_only(&st)?;
    tokio::task::spawn_blocking(move || {
        let dir = arcade_candidates()
            .into_iter()
            .filter_map(|dir| program_folder(&dir).ok())
            .find(|dir| arcade::looks_like_arcade(dir))
            .ok_or_else(|| ApiError(StatusCode::CONFLICT, "No games folder was found. Plug in the drive that has Games (with Consoles and Roms inside) and try again.".into()))?;
        // As the Windows service this call is refused before it gets here (service_paths::off_as_service).
        service_paths::runnable(&dir).map_err(|why| ApiError(StatusCode::CONFLICT, why))?;
        *st.arcade.write().map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))? = Some(Arc::new(arcade::Arcade::new(dir, st.loopback).with_art(arcade_art_dir(&st.root))));
        Ok(Json(serde_json::json!({ "on": true })))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

type ClonesJson = ApiResult<Json<serde_json::Value>>;

/// Clones as the box runs it: script runs report to this port, and the scheduler is going.
fn running_clones(clones: clones::Clones, port: u16) -> Arc<clones::Clones> {
    clones.set_port(port);
    let clones = Arc::new(clones);
    clones.background();
    clones
}

#[derive(Deserialize)]
struct ScriptBody {
    #[serde(default)]
    script: String,
}

async fn clones_script_check(State(st): State<Shared>, Json(b): Json<ScriptBody>) -> ClonesJson {
    clones_call(st, move |c| Ok(c.check_script(&b.script))).await
}

async fn clones_results(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ClonesJson {
    clones_call(st, move |c| c.results_of(&q.path)).await
}

async fn clones_result_shot(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    let bytes = tokio::task::spawn_blocking(move || match st.clones.read().ok().and_then(|slot| slot.clone()) {
        Some(clones) => clones.result_shot(&q.path).map_err(|msg| ApiError(StatusCode::NOT_FOUND, msg)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --clonewars".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    let mut res = Response::new(Body::from(bytes));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    Ok(res)
}

/// A page a run kept (`save page as`), sent as a file to save, never shown as a page of the
/// box: it is another site's HTML. The app shows it in a sandboxed frame from its text.
async fn clones_result_page(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    let (name, bytes) = tokio::task::spawn_blocking(move || match st.clones.read().ok().and_then(|slot| slot.clone()) {
        Some(clones) => clones.result_page(&q.path).map_err(|msg| ApiError(StatusCode::NOT_FOUND, msg)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --clonewars".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    let file: String = name.chars().map(|c| if c.is_ascii_alphanumeric() || c == '-' || c == '_' || c == '.' { c } else { '-' }).take(100).collect();
    let mut res = Response::new(Body::from(bytes));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    headers.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("sandbox; default-src 'none'"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=86400"));
    if let Ok(v) = HeaderValue::from_str(&format!("attachment; filename=\"{}.html\"", if file.is_empty() { "page".into() } else { file })) {
        headers.insert(header::CONTENT_DISPOSITION, v);
    }
    Ok(res)
}

/// Run reports from the Stable's containers on a Linux box, on Docker's bridge address
/// (CASTLE_REPORT_BIND, like 172.17.0.1:8787): POST /api/v1/clones/report and nothing else, each
/// report opened by its run's own secret. The bridge may come up after the box: tried again
/// every RETRY until it binds.
async fn serve_reports(state: Shared, bind: String) {
    const RETRY: std::time::Duration = std::time::Duration::from_secs(15);
    let Ok(addr) = bind.parse::<SocketAddr>() else {
        eprintln!("[castled] CASTLE_REPORT_BIND is not an address and port: {bind}");
        return;
    };
    let app = Router::new()
        .route(CLONES_REPORT_PATH, post(clones_report).layer(DefaultBodyLimit::max(CLONES_REPORT_MAX)))
        .with_state(state);
    let mut said = false;
    loop {
        match tokio::net::TcpListener::bind(addr).await {
            Ok(listener) => {
                eprintln!("[castled] run reports from the Stable's containers on {addr}");
                let _ = axum::serve(listener, app).await;
                return;
            }
            Err(e) => {
                if !said {
                    eprintln!("[castled] run reports cannot listen on {addr} yet ({e}); trying again every {} s", RETRY.as_secs());
                    said = true;
                }
                tokio::time::sleep(RETRY).await;
            }
        }
    }
}

/// A Castle script reporting from inside its machine: steps, rows, tracked values, pictures,
/// and how it ended. It carries its run's own secret (`Authorization: Run <secret>`), which
/// opens nothing but that run's results, so this route needs no box token.
async fn clones_report(State(st): State<Shared>, headers: HeaderMap, body: axum::body::Bytes) -> ApiResult<Json<serde_json::Value>> {
    let token = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Run "))
        .unwrap_or("")
        .trim()
        .to_string();
    tokio::task::spawn_blocking(move || {
        let Some(clones) = st.clones.read().ok().and_then(|slot| slot.clone()) else {
            return Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --clonewars".into()));
        };
        // The secret is checked before the body is parsed, so a stranger learns nothing from it.
        let report = |b: &[u8]| serde_json::from_slice::<serde_json::Value>(b).map_err(|_| ApiError::bad("that is not a report"));
        if !clones.run_known(&token) {
            st.security.note_denied("/clones/report");
            return Err(ApiError(StatusCode::UNAUTHORIZED, clones::REFUSED.into()));
        }
        let mut answer = clones.report(&token, &report(&body)?).map_err(|msg| ApiError(StatusCode::CONFLICT, msg))?;
        // A run waiting for a person: the global log says so, and the owner's phone rings.
        if let Some(said) = answer.as_object_mut().and_then(|o| o.remove("notify")) {
            st.global.note("stable.waiting", said.as_str().unwrap_or_default());
            stable_proxy::waits(said.as_str().unwrap_or_default());
        }
        Ok(Json(answer))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

/// The Android phones plugged into the box. Not under /clones: it reads phones through
/// adb and works on a box that has no clonewars folder.
async fn docked_list(State(st): State<Shared>) -> ApiResult<Json<docked::Docked>> {
    tokio::task::spawn_blocking(move || {
        let mut docked = docked::list();
        st.docked_used.fill(&mut docked.phones);
        docked
    })
    .await
    .map(Json)
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the phones could not be read".into()))
}

#[derive(Deserialize)]
struct SerialQuery {
    serial: String,
}

fn docked_refused(refused: docked::Refused) -> ApiError {
    let status = match refused {
        docked::Refused::Bad(_) => StatusCode::BAD_REQUEST,
        docked::Refused::NotDocked => StatusCode::NOT_FOUND,
        docked::Refused::NoAnswer => StatusCode::CONFLICT,
    };
    ApiError(status, refused.message())
}

/// A docked phone's screen right now, as a PNG.
async fn docked_screen(Query(q): Query<SerialQuery>) -> ApiResult<Response> {
    let picture = tokio::task::spawn_blocking(move || docked::screen(&q.serial))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the phone could not be read".into()))?
        .map_err(docked_refused)?;
    let mut res = Response::new(Body::from(picture));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}

/// What is on a docked phone's screen, in words (docked::screen_words).
async fn docked_words(Query(q): Query<SerialQuery>) -> ApiResult<Json<docked::ScreenWords>> {
    tokio::task::spawn_blocking(move || docked::screen_words(&q.serial))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the phone could not be read".into()))?
        .map(Json)
        .map_err(docked_refused)
}

/// A tap, swipe, key or text on a docked phone. What is typed is never recorded (checked_call).
async fn docked_input(State(st): State<Shared>, Json(b): Json<docked::InputBody>) -> ApiResult<Json<docked::Done>> {
    tokio::task::spawn_blocking(move || {
        let done = docked::input(&b);
        if done.is_ok() {
            st.docked_used.mark(&b.serial, docked::used::how(&b.action));
        }
        done
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the phone could not be reached".into()))?
    .map(Json)
    .map_err(docked_refused)
}

/// Dark mode on a docked phone, or back to light (docked/dark.rs).
async fn docked_dark(State(st): State<Shared>, Json(b): Json<docked::dark::Body>) -> ApiResult<Json<docked::dark::View>> {
    tokio::task::spawn_blocking(move || {
        let done = docked::dark::set(&b);
        if done.is_ok() {
            st.docked_used.mark(&b.serial, if b.on { "dark mode on" } else { "dark mode off" });
        }
        done
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the phone could not be reached".into()))?
    .map(Json)
    .map_err(docked_refused)
}

async fn docked_tasks_call<F>(st: Shared, action: F) -> ApiResult<Json<docked::tasks::View>>
where
    F: FnOnce(&docked::tasks::Store) -> Result<docked::tasks::View, docked::Refused> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st.docked_tasks))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the phone could not be reached".into()))?
        .map(Json)
        .map_err(docked_refused)
}

/// A docked phone's saved tasks, and whether they run on it now (docked/tasks.rs).
async fn docked_tasks(State(st): State<Shared>, Query(q): Query<SerialQuery>) -> ApiResult<Json<docked::tasks::View>> {
    docked_tasks_call(st, move |store| docked::tasks::show(store, &q.serial)).await
}

/// Saves a docked phone's tasks. The activity record keeps only how many (checked_call).
async fn docked_tasks_save(State(st): State<Shared>, Json(b): Json<docked::tasks::SaveBody>) -> ApiResult<Json<docked::tasks::View>> {
    docked_tasks_call(st, move |store| docked::tasks::save(store, b)).await
}

async fn docked_tasks_start(State(st): State<Shared>, Json(b): Json<SerialQuery>) -> ApiResult<Json<docked::tasks::View>> {
    let used = st.clone();
    let view = docked_tasks_call(st, move |store| docked::tasks::start(store, &b.serial)).await?;
    used.docked_used.mark(&view.serial, "tasks started");
    Ok(view)
}

async fn docked_tasks_stop(State(st): State<Shared>, Json(b): Json<SerialQuery>) -> ApiResult<Json<docked::tasks::View>> {
    let used = st.clone();
    let view = docked_tasks_call(st, move |store| docked::tasks::stop(store, &b.serial)).await?;
    used.docked_used.mark(&view.serial, "tasks stopped");
    Ok(view)
}

async fn clones_list(State(st): State<Shared>) -> ApiResult<Json<Vec<serde_json::Value>>> {
    clones_call(st, |c| Ok(c.list())).await
}

async fn clones_automation_save(State(st): State<Shared>, Json(b): Json<clones::AutomationDef>) -> ClonesJson {
    clones_call(st, move |c| c.save_automation(b)).await
}

async fn clones_automation_delete(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<Vec<serde_json::Value>>> {
    clones_call(st, move |c| c.delete_automation(&b.id)).await
}

async fn clones_results_clear(State(st): State<Shared>, Json(b): Json<IdBody>) -> ClonesJson {
    let id = b.id.clone();
    let done = clones_call(st.clone(), move |c| c.clear_results(&b.id)).await;
    if done.is_ok() {
        st.security.record("clones.results.cleared", &id);
    }
    done
}

async fn clones_bot_save(State(st): State<Shared>, Json(b): Json<clones::BotBody>) -> ClonesJson {
    clones_call(st, move |c| c.save_bot(b)).await
}

async fn clones_bot_delete(State(st): State<Shared>, Json(b): Json<BotIdBody>) -> ClonesJson {
    clones_call(st, move |c| c.delete_bot(&b.id, &b.bot)).await
}

/// The key a start carries (results.rs): the Idempotency-Key header, or the body's field.
pub(crate) fn start_key(headers: &HeaderMap, body: Option<&str>) -> ApiResult<Option<String>> {
    let header = headers.get("idempotency-key").map(|v| v.to_str().map_err(|_| ApiError::bad("that Idempotency-Key has signs it cannot have"))).transpose()?;
    results::start_key(header, body).map_err(|why| ApiError::bad(&why))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct StartBody {
    id: String,
    #[serde(default)]
    bot: String,
    #[serde(default)]
    idempotency_key: Option<String>,
}

async fn clones_start(State(st): State<Shared>, headers: HeaderMap, Json(b): Json<StartBody>) -> ClonesJson {
    let key = start_key(&headers, b.idempotency_key.as_deref())?;
    clones_call(st, move |c| c.start(&b.id, &b.bot, key.as_deref())).await
}

/// The emergency stop: every machine and bot of Castle's, at once.
async fn clones_stop_all(State(st): State<Shared>) -> ClonesJson {
    clones_call(st, |c| c.stop_everything()).await
}

async fn clones_stop(State(st): State<Shared>, Json(b): Json<BotIdBody>) -> ClonesJson {
    clones_call(st, move |c| c.stop(&b.id, &b.bot)).await
}

async fn clones_machines(State(st): State<Shared>) -> ClonesJson {
    clones_call(st, |c| Ok(c.machines())).await
}

async fn clones_machine_start(State(st): State<Shared>, headers: HeaderMap, Json(b): Json<clones::MachineBody>) -> ClonesJson {
    let key = start_key(&headers, b.idempotency_key.as_deref())?;
    clones_call(st, move |c| c.start_machine(b, key.as_deref())).await
}

async fn clones_machine_stop(State(st): State<Shared>, Json(b): Json<IdBody>) -> ClonesJson {
    clones_call(st, move |c| c.stop_machine(&b.id)).await
}

async fn clones_machine_delete(State(st): State<Shared>, Json(b): Json<IdBody>) -> ClonesJson {
    clones_call(st, move |c| c.delete_machine(&b.id)).await
}

/// Live control of a container's screen (VNC behind a one-time password), on or off.
#[derive(Deserialize)]
struct LiveBody {
    key: String,
    on: bool,
}

async fn clones_live(State(st): State<Shared>, Json(b): Json<LiveBody>) -> ClonesJson {
    clones_call(st, move |c| c.live(&b.key, b.on)).await
}

/// A tap, swipe, scroll, key or text on a running machine, from any device. What is typed is
/// never recorded (recorded_for).
async fn clones_input(State(st): State<Shared>, Json(b): Json<clones::InputBody>) -> ClonesJson {
    clones_call(st, move |c| c.input(&b)).await
}

/// What this box has for running machines (Docker, QEMU, PowerShell 7), whether Automation
/// Stable is on, and whether it could be: the app picks where machines run from this.
async fn clones_host(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    tokio::task::spawn_blocking(move || {
        let on = st.clones.read().is_ok_and(|slot| slot.is_some());
        let folder = on || (st.loopback && clonewars_candidates().into_iter().filter_map(|dir| program_folder(&dir).ok()).any(|dir| clones::looks_like_clonewars(&dir)));
        Json(clones::host(on, st.loopback, folder))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

/// The same, asking every tool again now instead of using what it said a few seconds ago.
async fn clones_host_recheck(st: State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    clones::recheck_host();
    clones_host(st).await
}

/// One picture of a running automation's VM screen.
async fn clones_screen(State(st): State<Shared>, Query(q): Query<PathQuery>) -> ApiResult<Response> {
    let bytes = tokio::task::spawn_blocking(move || match st.clones.read().ok().and_then(|slot| slot.clone()) {
        Some(clones) => clones.screen(&q.path).map_err(|msg| ApiError(StatusCode::CONFLICT, msg)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --clonewars".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))??;
    let mut res = Response::new(Body::from(bytes));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    Ok(res)
}


// ---------------------------------------------------------------------------------------
// Arcade: read-only game library from a games folder (see arcade.rs)
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct SystemQuery {
    system: String,
}

#[derive(Deserialize)]
struct ArtQuery {
    system: String,
    game: usize,
    kind: String,
}

#[derive(Deserialize)]
struct PlayBody {
    system: String,
    game: usize,
    /// Which disc of a multi-disc game; the first when left out.
    #[serde(default)]
    disc: usize,
}

#[derive(Deserialize)]
struct AboutQuery {
    system: String,
    game: usize,
}

/// Runs one arcade action off the async threads: these read the drive.
async fn arcade_call<T, F>(st: Shared, action: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&arcade::Arcade) -> arcade::ArcadeResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || match st.arcade.read().ok().and_then(|slot| slot.clone()) {
        Some(arcade) => action(&arcade).map_err(|msg| ApiError(StatusCode::CONFLICT, msg)),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --arcade".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

/// A file's type by its name. A few kinds of sound the usual list does not know (a phone's
/// call recordings and voicemails) are sound here too, so the apps offer to play them; the
/// player is then handed a copy it can read (theater.rs CONVERTED_AUDIO).
pub(crate) fn mime_of(path: impl AsRef<Path>) -> String {
    let path = path.as_ref();
    match path.extension().and_then(|e| e.to_str()).map(str::to_ascii_lowercase).as_deref() {
        Some("amr") => "audio/amr".into(),
        Some("awb") => "audio/amr-wb".into(),
        Some("3ga") => "audio/3gpp".into(),
        _ => mime_guess::from_path(path).first_or_octet_stream().to_string(),
    }
}

/// Where the box art Castle fetches itself is kept: the vault's private folder (arcade.rs).
fn arcade_art_dir(vault: &Path) -> PathBuf {
    vault.join(META_DIR).join("arcade").join("thumbnails")
}

/// How fetching box art is going, or went.
async fn arcade_art_status(State(st): State<Shared>) -> ApiResult<Json<arcade::ArtFetch>> {
    arcade_call(st, |a| Ok(a.art_status())).await.map(Json)
}

#[derive(Deserialize)]
struct ArtFetchQuery {
    /// Ask again about games the collection had nothing for last time.
    #[serde(default)]
    again: bool,
}

/// An admin has the box art fetched for every game that has none. Answers at once.
async fn arcade_art_fetch(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<ArtFetchQuery>) -> ApiResult<Json<arcade::ArtFetch>> {
    if !who.admin {
        return Err(ApiError(StatusCode::FORBIDDEN, "only an admin has the box art fetched".into()));
    }
    let arcade = st.arcade.read().ok().and_then(|slot| slot.clone()).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "this box was not started with --arcade".into()))?;
    tokio::task::spawn_blocking(move || arcade.fetch_art(q.again).map_err(|msg| ApiError(StatusCode::CONFLICT, msg)))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
}

async fn arcade_systems(State(st): State<Shared>) -> ApiResult<Json<Vec<arcade::SystemSummary>>> {
    arcade_call(st, |a| Ok(a.systems())).await.map(Json)
}

async fn arcade_games(State(st): State<Shared>, Query(q): Query<SystemQuery>) -> ApiResult<Json<Vec<arcade::Game>>> {
    arcade_call(st, move |a| a.games(&q.system)).await.map(Json)
}

async fn arcade_art(State(st): State<Shared>, Query(q): Query<ArtQuery>) -> ApiResult<Response> {
    let path = arcade_call(st, move |a| a.art(&q.system, q.game, &q.kind))
        .await
        .map_err(|_| ApiError::not_found())?;
    let bytes = tokio::fs::read(path).await?;
    let mut res = Response::new(Body::from(bytes));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("image/png"));
    res.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    Ok(res)
}

async fn arcade_play(State(st): State<Shared>, Json(b): Json<PlayBody>) -> ApiResult<Json<serde_json::Value>> {
    let title = arcade_call(st, move |a| a.play(&b.system, b.game, b.disc)).await?;
    Ok(Json(serde_json::json!({ "started": title })))
}

/// What a game is, in a paragraph, from Wikipedia. The first time a game is asked about
/// its title is sent to Wikipedia; the answer is kept, so it is sent once. `about` is null
/// when Wikipedia has no article that is clearly about this game.
async fn arcade_about(State(st): State<Shared>, Query(q): Query<AboutQuery>) -> ApiResult<Json<serde_json::Value>> {
    let (title, short) = arcade_call(st.clone(), move |a| a.naming(&q.system, q.game)).await?;
    tokio::task::spawn_blocking(move || {
        let name = arcade::plain_title(&title);
        let key = format!("{short}|{name}");
        let about = match st.game_notes.get(&key) {
            Some(kept) => kept,
            None => {
                let http = wiki::client().map_err(|msg| ApiError(StatusCode::BAD_GATEWAY, msg))?;
                let found = wiki::find(&http, &format!("{name} video game"))
                    .map_err(|msg| ApiError(StatusCode::BAD_GATEWAY, msg))?
                    .filter(|article| wiki::is_about(&name, article));
                st.game_notes.put(&key, found.clone());
                found
            }
        };
        Ok(Json(serde_json::json!({ "about": about })))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

// ---------------------------------------------------------------------------------------
// Network: the box's own connection (see network.rs)
// ---------------------------------------------------------------------------------------

/// Runs one network action off the async threads: these wait on the operating system and,
/// for the speed test and provider lookup, on the internet.
async fn network_call<T, F>(st: Shared, action: F) -> ApiResult<Json<T>>
where
    T: Send + 'static,
    F: FnOnce(&network::Network) -> network::NetworkResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st.network).map(Json).map_err(|msg| ApiError(StatusCode::BAD_GATEWAY, msg)))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

async fn network_reading(State(st): State<Shared>) -> ApiResult<Json<network::Reading>> {
    network_call(st, |n| Ok(n.reading())).await
}

async fn network_speedtest(State(st): State<Shared>) -> ApiResult<Json<network::SpeedResult>> {
    network_call(st, |n| n.speed_test()).await
}

async fn network_provider(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    network_call(st, |n| n.provider()).await
}

// ---------------------------------------------------------------------------------------
// Settings: what the app saves on the box, and what the box was started with
// ---------------------------------------------------------------------------------------

const MAX_SETTINGS: usize = 200;
const MAX_SETTING_KEY: usize = 64;
const MAX_SETTING_TEXT: usize = 500;

/// The drives that hold people's open folders (homes.rs), the default first.
fn people_drives(st: &AppState) -> Vec<PathBuf> {
    homes::drives(&read_settings(&st.root), st.places.as_ref().map(|p| p.places.as_path()))
}

/// Every person's open folders, made where they are missing.
fn ensure_people_homes(st: &AppState) {
    let drives = people_drives(st);
    for person in st.people.list() {
        homes::ensure(&person.id, &drives);
        let private = st.root.join(PEOPLE_DIR).join(&person.id);
        // The Owner is there from the start and never added (add_person makes everyone else's).
        // Where the kernel encrypts these folders it makes them itself, empty (fscrypt.rs `hold`).
        if st.fscrypt.mode() == fscrypt::Mode::Off {
            let _ = std::fs::create_dir(&private); // there already is as good
        }
        // Documents, Music, Pictures, ... in their private Drive, where Storage opens.
        home::ensure_categories(&private);
    }
    refresh_homes(st, true);
}

/// After anything that changes what a person's home should hold (people, spaces, Master
/// grants, drives, pins): every home is brought up to date, off the request.
fn homes_changed(st: &Shared) {
    if st.home_root.is_some() {
        let st = st.clone();
        tokio::task::spawn_blocking(move || refresh_homes(&st, true));
    }
}

/// Whether `person` may pin `target` in their home: somewhere they could open themselves.
/// Answers where it really leads, links followed.
fn pin_allowed(st: &AppState, person: &people::Person, target: &Path) -> Result<PathBuf, String> {
    if !target.is_absolute() {
        return Err("give a full path on the box".into());
    }
    let canon = |p: &Path| plain_path(&p.canonicalize().unwrap_or_else(|_| p.to_path_buf()));
    let real = plain_path(&target.canonicalize().map_err(|_| "that is not there".to_string())?);
    let within = |dir: &Path| drives::is_within(&real, dir);
    // In the vault: their own Drive, Shared, and the spaces they are in. Nothing else of it.
    let vault = canon(&st.root);
    if within(&vault) {
        let theirs = within(&vault.join(PEOPLE_DIR).join(&person.id))
            || within(&vault.join(SHARED_DIR))
            || st.spaces.of(&person.id).iter().any(|s| within(&vault.join(SPACES_DIR).join(&s.id)));
        return if theirs { Ok(real) } else { Err("that is someone else's or the box's own".into()) };
    }
    // An old copy a move left: everyone's own folders and its trash stay out, as in the root.
    for old in st.files.closed_copies().iter().map(|r| canon(r)) {
        if within(&old.join(storage::USER_DIR)) || within(&old.join(storage::TRASH_DIR)) {
            return Err("that is in an old copy of everyone's own folders".into());
        }
    }
    // The storage root (storage.rs): their own folder and the shared folder, nothing else of
    // it, whatever drive it is on and whoever may have Master.
    if let Some(root) = st.files.root().map(|r| canon(&r)) {
        if within(&root) {
            let own = st.files.folder_of(&person.id).is_some_and(|f| within(&root.join(storage::USER_DIR).join(f)));
            return if own || within(&root.join(storage::SHARED_DIR)) { Ok(real) } else { Err("that is someone else's or the box's own".into()) };
        }
    }
    // The storage layout: their own vault and the shared tree; the public trees with Master allowed.
    if let Some(layout) = &st.layout {
        if layout.vault(&castle_name(st, &person.id)).is_some_and(|v| within(&canon(&v))) || within(&canon(&layout.shared())) {
            return Ok(real);
        }
        if within(&canon(&layout.sites())) || within(&canon(&layout.inboxes())) {
            return if person.master { Ok(real) } else { Err("the public folders are for someone who may have Master".into()) };
        }
        if layout.is_private(&real) || within(&canon(&layout.castle)) || within(&canon(&layout.var)) {
            return Err("that is someone else's or the box's own".into());
        }
    }
    // The drives: all of them with Master allowed, otherwise their own folder on each.
    if let Some(places) = st.places.as_ref().map(|p| canon(&p.places)) {
        if within(&places) {
            if person.master || people_drives(st).iter().any(|d| within(&canon(&d.join(homes::PEOPLE).join(&person.id)))) {
                return Ok(real);
            }
            return Err("that is not yours on the drives: someone who may have Master can pin it".into());
        }
    }
    Err("a pin leads into your Drive, the shared folders or the drives, nowhere else on the box".into())
}

/// A person's folder name, in /castle and /home alike: the name they chose, else their id.
fn castle_name(st: &AppState, id: &str) -> String {
    home::folder_name(id, home::read_pins(&st.root.join(META_DIR).join(home::PINS_FILE)).get(id))
}

/// What a person's home holds: its links, and the pins that cannot be made, with why.
fn home_plan(st: &AppState, person: &people::Person, pins: Option<&home::Pins>) -> (Vec<home::Link>, Vec<(String, String)>) {
    let drives = people_drives(st);
    let mut devices: Vec<(String, PathBuf)> = Vec::new();
    if person.master {
        // Someone who may have Master: every drive, whole.
        if let Some(places) = &st.places {
            let mut all: Vec<PathBuf> = std::fs::read_dir(&places.places).map(|d| d.flatten().map(|e| e.path()).filter(|p| p.is_dir()).collect()).unwrap_or_default();
            all.sort();
            for path in all {
                if let Some(name) = path.file_name().and_then(|n| n.to_str()).filter(|n| !n.starts_with('.')) {
                    devices.push((name.to_string(), path.clone()));
                }
            }
        }
    } else {
        for drive in &drives {
            if let Some(name) = drive.file_name().and_then(|n| n.to_str()) {
                devices.push((name.to_string(), drive.join(homes::PEOPLE).join(&person.id)));
            }
        }
    }
    let mut refused = Vec::new();
    let mut pinned = Vec::new();
    for (name, target) in pins.map(|p| p.links.iter()).into_iter().flatten() {
        match pin_allowed(st, person, Path::new(target)) {
            Ok(real) => pinned.push(home::Link { name: name.clone(), target: real }),
            Err(why) => refused.push((name.clone(), why)),
        }
    }
    // With a storage root, Shared and Downloads are the ones there (storage.rs).
    let on_root = st.files.root().zip(st.files.folder_of(&person.id));
    let plan = home::Plan {
        private: Some(st.root.join(PEOPLE_DIR).join(&person.id)),
        shared: Some(match &on_root {
            Some((root, _)) => root.join(storage::SHARED_DIR),
            None => st.root.join(SHARED_DIR),
        }),
        spaces: st.spaces.of(&person.id).into_iter().map(|s| (s.id.clone(), st.root.join(SPACES_DIR).join(&s.id))).collect(),
        downloads: match &on_root {
            Some((root, folder)) => Some(root.join(storage::USER_DIR).join(folder).join(storage::DOWNLOADS)),
            None => drives.first().map(|d| d.join(homes::PEOPLE).join(&person.id).join(homes::DOWNLOADS)),
        },
        drives: devices,
        public: st.layout.as_ref().filter(|_| person.master).map(|l| l.sites()),
        inboxes: st.layout.as_ref().filter(|_| person.master).map(|l| l.inboxes()),
        pins: pinned,
    };
    let (links, more) = home::links(&plan);
    refused.extend(more);
    (links, refused)
}

/// Brings every home up to date (home.rs, `reconcile`), and takes Castle's links out of the
/// homes of people no longer on the box. `say`: write what was done and what is in the way.
fn refresh_homes(st: &AppState, say: bool) {
    let Some(root) = &st.home_root else { return };
    let pins = home::read_pins(&st.root.join(META_DIR).join(home::PINS_FILE));
    let people = st.people.list();
    for person in &people {
        let mine = pins.get(&person.id);
        let (links, refused) = home_plan(st, person, mine);
        let folder = home::folder_name(&person.id, mine);
        let report = home::reconcile(&root.join(&folder), &person.id, &links);
        if say {
            if !report.made.is_empty() || !report.removed.is_empty() {
                println!("[castled] home {folder}: {} links made, {} taken away", report.made.len(), report.removed.len());
            }
            for (name, why) in report.problems.iter().chain(refused.iter()) {
                eprintln!("[castled] home {folder}: {name} {why}");
            }
        }
    }
    for path in std::fs::read_dir(root).map(|d| d.flatten().map(|e| e.path()).collect::<Vec<_>>()).unwrap_or_default() {
        if let Some(id) = home::home_person(&path).filter(|id| !people.iter().any(|p| &p.id == id)) {
            home::reconcile(&path, &id, &[]);
        }
    }
}

/// A person's own home: where it is, its links, their pins, and what cannot be made.
fn home_view(st: &AppState, id: &str) -> Result<serde_json::Value, String> {
    let person = st.people.get(id).ok_or_else(|| SIGNED_OUT.to_string())?;
    let pins = home::read_pins(&st.root.join(META_DIR).join(home::PINS_FILE));
    let mine = pins.get(id);
    let (links, refused) = home_plan(st, &person, mine);
    let folder = home::folder_name(id, mine);
    Ok(serde_json::json!({
        "configured": st.home_root.is_some(),
        "name": folder,
        "path": st.home_root.as_ref().map(|r| disk_text(&r.join(&folder))),
        "links": links.iter().map(|l| serde_json::json!({ "name": l.name, "target": disk_text(&l.target) })).collect::<Vec<_>>(),
        "pins": mine.map(|p| p.links.clone()).unwrap_or_default(),
        "refused": refused.iter().map(|(name, why)| serde_json::json!({ "name": name, "why": why })).collect::<Vec<_>>(),
    }))
}

fn settings_file(root: &Path) -> PathBuf {
    root.join(META_DIR).join("settings.json")
}

fn read_settings(root: &Path) -> serde_json::Map<String, serde_json::Value> {
    std::fs::read(settings_file(root))
        .ok()
        .and_then(|raw| serde_json::from_slice(&raw).ok())
        .unwrap_or_default()
}

/// A setting is a dotted lower-case name ("storage.trashDays") holding a switch, a number
/// or a short piece of text. The box stores them; it does not interpret them yet.
fn valid_setting(key: &str, value: &serde_json::Value) -> bool {
    let key_ok = !key.is_empty()
        && key.len() <= MAX_SETTING_KEY
        && key.chars().all(|c| c.is_ascii_alphanumeric() || c == '.');
    let value_ok = match value {
        serde_json::Value::Bool(_) | serde_json::Value::Number(_) => true,
        serde_json::Value::String(text) => text.len() <= MAX_SETTING_TEXT && !text.chars().any(|c| c.is_control()),
        _ => false,
    };
    key_ok && value_ok
}

async fn settings_get(State(st): State<Shared>) -> Json<serde_json::Map<String, serde_json::Value>> {
    Json(read_settings(&st.root))
}

/// Merges the given settings into the saved ones and returns the result.
async fn settings_put(
    State(st): State<Shared>,
    Json(changes): Json<serde_json::Map<String, serde_json::Value>>,
) -> ApiResult<Json<serde_json::Map<String, serde_json::Value>>> {
    if !changes.iter().all(|(k, v)| valid_setting(k, v)) {
        return Err(ApiError::bad("that setting cannot be saved"));
    }
    let ollama_changed = changes.contains_key(OLLAMA_SETTING);
    let homes_changed = changes.contains_key(homes::FIRST_SETTING) || changes.contains_key(homes::SECOND_SETTING);
    let _writing = st.settings.lock().unwrap();
    let mut saved = read_settings(&st.root);
    saved.extend(changes);
    if saved.len() > MAX_SETTINGS {
        return Err(ApiError::bad("too many settings"));
    }
    let tmp = settings_file(&st.root).with_extension("json.tmp");
    std::fs::write(&tmp, serde_json::to_vec_pretty(&saved).unwrap_or_default())?;
    std::fs::rename(tmp, settings_file(&st.root))?;
    // Another drive for people's folders: everyone gets theirs there now.
    if homes_changed {
        let homes = st.clone();
        tokio::task::spawn_blocking(move || ensure_people_homes(&homes));
    }
    // A new Ollama address reaches the running DOGS AI at once (and through it, every copy).
    if let Some(url) = saved.get(OLLAMA_SETTING).and_then(|v| v.as_str()).filter(|_| ollama_changed).map(str::to_string) {
        let ai = st.clone();
        tokio::task::spawn_blocking(move || ai.ai.set_ollama(Some(&url)));
    }
    Ok(Json(saved))
}

/// Processor, memory, disk and uptime of the machine the box runs on.
async fn system_vitals(State(st): State<Shared>) -> ApiResult<Json<system::Vitals>> {
    tokio::task::spawn_blocking(move || st.system.vitals(&st.root))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
        .map_err(|msg| ApiError(StatusCode::CONFLICT, msg))
}

// ---------------------------------------------------------------------------------------
// The box itself: its inventory, its terminal and its screen (inventory.rs, relay.rs)
// ---------------------------------------------------------------------------------------

async fn host_inventory() -> ApiResult<Json<inventory::ReportList>> {
    tokio::task::spawn_blocking(inventory::list).await.map(Json).map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

async fn host_inventory_report(Query(q): Query<IdQuery>) -> ApiResult<Json<inventory::Report>> {
    tokio::task::spawn_blocking(move || inventory::run(&q.id))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
        .map_err(|msg| ApiError(StatusCode::CONFLICT, msg))
}

async fn host_console(State(st): State<Shared>) -> Json<relay::Availability> {
    Json(st.relays.availability())
}

async fn host_relay_open(st: Shared, caller: Caller, kind: relay::Kind) -> ApiResult<Json<serde_json::Value>> {
    let id = st.relays.open(kind, caller.session(), random_hex(24)).await.map_err(|msg| ApiError::conflict(&msg))?;
    Ok(Json(serde_json::json!({ "id": id })))
}

/// Connects to the box's own sign-in prompt (console.rs). Signing in there takes an account
/// on the box and its password.
async fn host_terminal_open(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> ApiResult<Json<serde_json::Value>> {
    host_relay_open(st, caller, relay::Kind::Terminal).await
}

/// Connects to the box's screen: a desktop systemd starts for whoever is watching, locked
/// until the account's password is typed on it.
async fn host_screen_open(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> ApiResult<Json<serde_json::Value>> {
    host_relay_open(st, caller, relay::Kind::Screen).await
}

/// Connects to the torrents desktop: qBittorrent's own window (castle-torrent.service). It
/// is always running, so torrents go on with no one watching.
async fn host_torrents_open(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> ApiResult<Json<serde_json::Value>> {
    host_relay_open(st, caller, relay::Kind::Torrents).await
}

/// What the box's terminal or screen sends, as one long answer the app keeps reading.
async fn host_relay_out(State(st): State<Shared>, Extension(caller): Extension<Caller>, Query(q): Query<IdQuery>) -> ApiResult<Response> {
    let (reader, _, hangup) = st.relays.take_output(&q.id, caller.session()).map_err(|msg| ApiError::conflict(&msg))?;
    let stream = tokio_util::io::ReaderStream::with_capacity(reader, 64 * 1024).map(move |chunk| {
        let _ = &hangup; // held while the device reads; dropped with the answer, which closes it
        chunk
    });
    let mut res = Response::new(Body::from_stream(stream));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    res.headers_mut().insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    Ok(res)
}

/// What the app sends to the box's terminal or screen. Never recorded (see checked_call).
async fn host_relay_in(State(st): State<Shared>, Extension(caller): Extension<Caller>, Query(q): Query<IdQuery>, body: axum::body::Bytes) -> ApiResult<StatusCode> {
    st.relays.send(&q.id, caller.session(), &body).await.map_err(|msg| ApiError::conflict(&msg))?;
    Ok(StatusCode::NO_CONTENT)
}

async fn host_relay_close(State(st): State<Shared>, Extension(caller): Extension<Caller>, Json(b): Json<IdBody>) -> StatusCode {
    st.relays.close(&b.id, caller.session());
    StatusCode::NO_CONTENT
}

/// The box in a few numbers, for the spec card on Home: its processor, and its disks added
/// up with the oldest one's power-on hours. No paths and no names, so unlike the drive list
/// it needs no access to the computer's folders.
async fn specs(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    tokio::task::spawn_blocking(move || serde_json::json!({ "processor": st.system.processor(), "drives": st.drives.summary() }))
        .await
        .map(Json)
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

/// What this box is and how it was started: read-only facts for the Settings screen.
/// Stops the box and everything it started (POST /box/stop). Only a box that listens on this
/// computer alone, as the desktop app's and start.sh's do, can be stopped this way.
async fn box_stop(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    if !st.loopback {
        return Err(ApiError(StatusCode::FORBIDDEN, "A box other machines can reach is stopped on the computer it runs on.".into()));
    }
    st.stop.notify_one();
    Ok(Json(serde_json::json!({ "stopping": true })))
}

/// Where the vault is, and where it could be (see places.rs). A box that cannot move its
/// vault answers with the one it has and `canChoose: false`.
async fn storage_places(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let state = st.clone();
    let places = tokio::task::spawn_blocking(move || state.places.as_ref().map(|places| places.list(&state.root)))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(serde_json::json!({
        "current": st.root.display().to_string().trim_start_matches(r"\\?\"),
        "canChoose": places.is_some(),
        "missing": st.missing_place,
        "places": places.unwrap_or_default(),
    })))
}

/// Moves the vault to another place, then stops the box so that whatever runs it (Docker,
/// a service) starts it again there. Files are not moved.
async fn storage_place(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<serde_json::Value>> {
    if st.places.is_none() {
        return Err(ApiError::conflict("This box was not started with places to choose from."));
    }
    let vault = blocking(st.clone(), move |st| st.places.as_ref().ok_or("no places".to_string())?.choose(&b.id, &st.root)).await?;
    // After the answer has gone out.
    let stopping = st.clone();
    tokio::spawn(async move {
        tokio::time::sleep(std::time::Duration::from_millis(300)).await;
        stopping.stop.notify_one();
    });
    Ok(Json(serde_json::json!({ "restarting": true, "vault": vault.display().to_string() })))
}

/// The storage layout (layout.rs): whether this box has one, where it is, and which of its
/// folders are missing or have something in their way. It only looks.
async fn storage_layout(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let st2 = st.clone();
    tokio::task::spawn_blocking(move || {
        let Some(layout) = &st2.layout else { return serde_json::json!({ "configured": false }) };
        let people: Vec<String> = st2.people.list().into_iter().map(|p| castle_name(&st2, &p.id)).collect();
        let report = layout.provision(&people, true);
        let text = |p: &Path| disk_text(p);
        serde_json::json!({
            "configured": true,
            "castle": text(&layout.castle),
            "var": text(&layout.var),
            "opt": text(&layout.opt),
            "there": report.there.len(),
            "missing": report.made.iter().map(|p| text(p)).collect::<Vec<_>>(),
            "problems": report.problems.iter().map(|(p, why)| serde_json::json!({ "path": text(p), "why": why })).collect::<Vec<_>>(),
            "sitesInPublicFolder": st2.sites.public_only(),
        })
    })
    .await
    .map(Json)
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

/// `GET /storage/root`: where people's files live (storage.rs), whether a move is running,
/// the old copies a move left, and whether this person may change it (the Owner alone).
async fn storage_root(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<serde_json::Value> {
    Json(storage_root_view(&st, &who))
}

fn storage_root_view(st: &AppState, who: &Who) -> serde_json::Value {
    let root = st.files.root();
    serde_json::json!({
        "root": root.as_deref().map(disk_text),
        "vault": disk_text(&st.root),
        "there": st.files.is_ready() && root.as_deref().is_some_and(Path::is_dir),
        "folders": storage::FOLDERS,
        "user": root.as_deref().map(|r| disk_text(&r.join(storage::USER_DIR))),
        "shared": root.as_deref().map(|r| disk_text(&r.join(storage::SHARED_DIR))),
        "moving": st.files.is_moving(),
        "old": st.files.old().iter().map(|p| disk_text(p)).collect::<Vec<_>>(),
        "canSet": who.person == people::OWNER,
    })
}

#[derive(Deserialize)]
struct RootBody {
    path: String,
    /// Copy everything from the root there is now into the new one, then switch.
    #[serde(default, rename = "move")]
    move_files: bool,
}

/// Serializes the first layout and later moves, including all preflight checks.
struct RootChange(Shared);

impl Drop for RootChange {
    fn drop(&mut self) {
        self.0.files.end_move();
    }
}

/// Lets go of a move's guard: until it is told the move is done, dropping it takes away
/// what the move had copied (it was all new: the new root had none of it) and frees the
/// next move.
struct MoveGuard {
    st: Shared,
    /// The new root, closed to This computer while the copy runs (`set_target`).
    to: PathBuf,
    /// What the copy made in the new root, each item once it was whole (jobs.rs): never
    /// anything that was there before.
    made: jobs::Made,
    _change: RootChange,
    done: bool,
}

impl Drop for MoveGuard {
    fn drop(&mut self) {
        if !self.done {
            let made = self.made.lock().unwrap_or_else(|e| e.into_inner());
            let available = storage::check_root(&self.to, &self.st.root, &self.st.rules)
                .is_ok_and(|real| real == self.to);
            if available {
                for path in made.iter() {
                    if host::Host::guard_mounts(path).is_ok() && self.st.rules.may_change(path).is_ok() {
                        let _ = storage::remove_any(path);
                    }
                }
            }
            // An offline drive may still contain a partial copy.
            let left = !available || made.iter().any(|p|
                !matches!(std::fs::symlink_metadata(p), Err(e) if e.kind() == std::io::ErrorKind::NotFound));
            if let Err(why) = self.st.files.end_target(left.then(|| self.to.clone())) {
                eprintln!("[castled] storage move: {why}");
            }
            sync_host_roots(&self.st);
        }
    }
}

/// `POST /storage/root`: the Owner sets the storage root, or moves it. Setting the first one
/// makes the layout there. A move copies everything in the root there is now into the new
/// one as a background copy (jobs.rs), checks that every file is there with its size, and
/// only then switches; the old copy is kept until the Owner removes it.
async fn storage_root_set(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<RootBody>) -> ApiResult<Json<serde_json::Value>> {
    if who.person != people::OWNER {
        return Err(ApiError(StatusCode::FORBIDDEN, "only the Owner chooses where everyone's files live".into()));
    }
    let wanted = PathBuf::from(b.path.trim());
    let st2 = st.clone();
    tokio::task::spawn_blocking(move || -> ApiResult<serde_json::Value> {
        let st = st2;
        if !st.files.begin_move() {
            return Err(ApiError::conflict("a move is already running"));
        }
        let change = RootChange(st.clone());
        finish_storage_move(&st).map_err(|why| ApiError::conflict(&why))?;
        // Changes that started before the move was marked finish first; new ones are refused.
        let waited = std::time::Instant::now();
        while CHANGING.load(std::sync::atomic::Ordering::SeqCst) > 0 {
            if waited.elapsed() > std::time::Duration::from_secs(30) {
                return Err(ApiError::conflict("changes to everyone's files are still running (an upload?): try the move again when they are done"));
            }
            std::thread::sleep(std::time::Duration::from_millis(100));
        }
        let new = storage::check_root(&wanted, &st.root, &st.rules).map_err(|why| ApiError::conflict(&why))?;
        let people: Vec<(String, String)> = st.people.list().into_iter().map(|p| (p.id, p.name)).collect();
        // Only an empty folder (or one that holds Castle's own layout already) becomes the
        // root: what else is there would sit beside everyone's folders, unseen and unkept.
        if let Some(other) = storage::stranger_in(&new) {
            return Err(ApiError::conflict(&format!("{} already holds {other}: pick an empty folder, or a new one such as {}", disk_text(&new), disk_text(&new.join("Castle")))));
        }
        let Some(old) = st.files.root() else {
            st.files.set_first_root(new.clone(), &people).map_err(|why| ApiError::conflict(&why))?;
            sync_host_roots(&st);
            refresh_homes(&st, true);
            let moved = st.grants.move_to_shared().map_err(|why| ApiError::conflict(&why))?;
            drop(change);
            st.global.note("storage.root-set", &format!("Everyone's files now live in {} ({moved} people's folder grants now name its shared folder).", disk_text(&new)));
            return Ok(serde_json::json!({ "root": storage_root_view(&st, &who) }));
        };
        if drives::is_within(&new, &old) && drives::is_within(&old, &new) {
            st.files.repair_root(&people).map_err(|why| ApiError::conflict(&why))?;
            sync_host_roots(&st);
            refresh_homes(&st, true);
            let moved = st.grants.move_to_shared().map_err(|why| ApiError::conflict(&why))?;
            drop(change);
            if moved > 0 {
                st.global.note("storage.root-set", &format!("Everyone's files now live in {} ({moved} people's folder grants now name its shared folder).", disk_text(&old)));
            }
            return Ok(serde_json::json!({ "root": storage_root_view(&st, &who) }));
        }
        if st.files.old().iter().any(|retired| drives::is_within(&new, retired) || drives::is_within(retired, &new)) {
            return Err(ApiError::conflict("that folder overlaps an old storage copy: choose another folder"));
        }
        if !b.move_files {
            return Err(ApiError::conflict(&format!("everyone's files are in {} now: move them there", disk_text(&old))));
        }
        if drives::is_within(&new, &old) || drives::is_within(&old, &new) {
            return Err(ApiError::conflict("the new place cannot be inside the old one, or hold it"));
        }
        root_ready(&st)?;
        storage::check_root(&old, &st.root, &st.rules).map_err(|why| ApiError::conflict(&why))?;
        // A folder type the box's own file gives inside the old root cannot come along.
        if let Some(typed) = st.rules.typed_by_the_box_within(&old) {
            return Err(ApiError::conflict(&format!("the box's folder types give {} a type of its own, which cannot be moved from Castle: change it at the box first", disk_text(&typed))));
        }
        // A copy leaves links out: a root that holds one is not moved, or the link is lost.
        match storage::contents(&old) {
            Ok(found) if found.links > 0 => return Err(ApiError::conflict(&format!("{} holds links, which a move cannot carry: take them out first", disk_text(&old)))),
            Ok(_) => {}
            Err(e) => return Err(ApiError::conflict(&format!("the old place could not be read all through: {e}"))),
        }
        // A copy someone started could still be writing into the old root.
        if st.jobs.any_running() {
            return Err(ApiError::conflict("a copy or a conversion is still running: move everyone's files once it is done"));
        }
        // So could a download that is not done yet, now or once it is resumed.
        if st.downloader.unsettled_into(&old) {
            return Err(ApiError::conflict("a download into everyone's folders is not done yet: finish or cancel it first"));
        }
        // Dot-names already in the new place would read as a difference after the copy.
        if let Some(hidden) = std::fs::read_dir(&new).into_iter().flatten().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.starts_with('.')) {
            return Err(ApiError::conflict(&format!("{} already holds {hidden}: pick an empty folder", disk_text(&new))));
        }
        for name in [storage::USER_DIR, storage::SHARED_DIR, storage::TRASH_DIR] {
            if std::fs::symlink_metadata(new.join(name)).is_ok() {
                return Err(ApiError::conflict(&format!("{} already has a {name} folder: pick an empty folder", disk_text(&new))));
            }
        }
        st.parts.sweep(parts::IDLE);
        if st.parts.any_open() {
            return Err(ApiError::conflict("an upload is still under way: move everyone's files once it is done"));
        }
        // Everyone's folders in the new place are closed to This computer from before the
        // first is copied there.
        st.files.set_target(&new).map_err(|why| ApiError::conflict(&why))?;
        let made = jobs::Made::default();
        let guard = MoveGuard { st: st.clone(), to: new.clone(), made: made.clone(), _change: change, done: false };
        sync_host_roots(&st);
        std::fs::create_dir_all(&new).map_err(|e| ApiError::conflict(&format!("that folder could not be made: {e}")))?;
        let mut items = Vec::new();
        for entry in std::fs::read_dir(&old)? {
            let entry = entry?;
            if std::fs::symlink_metadata(new.join(entry.file_name())).is_ok() {
                return Err(ApiError::conflict(&format!("{} already has {}: pick an empty folder", disk_text(&new), entry.file_name().to_string_lossy())));
            }
            items.push(entry.path());
        }
        let job_state = st.clone();
        let (from, to) = (old.clone(), new.clone());
        let then: jobs::Then = Box::new(move || {
            let mut guard = guard;
            let st = job_state;
            storage::check_root(&from, &st.root, &st.rules)?;
            storage::check_root(&to, &st.root, &st.rules)?;
            // The box's folder types may have changed while the copy ran.
            if let Some(typed) = st.rules.typed_by_the_box_within(&from) {
                return Err(format!("the box's folder types now give {} a type of its own: nothing was switched", disk_text(&typed)));
            }
            // Asked before the read-back, so nothing lands in the old root after it.
            // A download or an upload in pieces that began before the move still writes into
            // the old root (it took its folder when it started): what it lands would be lost.
            if st.downloader.unsettled_into(&from) {
                return Err("a download into everyone's files is still running: nothing was switched. Try again when it is done.".into());
            }
            // No job but this move: none can start while it runs, and none was running when it began.
            if st.jobs.running_count() > 1 {
                return Err("another copy or conversion is running: nothing was switched. Try again when it is done.".into());
            }
            st.parts.sweep(parts::IDLE);
            if st.parts.any_open() {
                return Err("an upload is still under way: nothing was switched. Try again when it is done.".into());
            }
            // Read back: the new root holds every folder and file of the old one, each with
            // the same bytes, and nothing else.
            match storage::first_difference(&from, &to) {
                Ok(None) => {}
                Ok(Some(differs)) => return Err(format!("the copy is not the same ({differs} differs): nothing was switched. Try again.")),
                Err(e) => return Err(format!("the copy could not be read back: {e}")),
            }
            // The Owner's system marks inside the old root hold in the new one before anyone
            // can use it there: a mark that could not be carried keeps the old root in use.
            st.rules.carry_marks(&from, &to).map_err(|e| format!("the system marks could not be carried, so nothing was switched: {}", e.1))?;
            st.files.set_root(to.clone(), Some(from.clone()))?;
            // Switched: from here on the new copy is the one in use, and is never taken away.
            guard.done = true;
            sync_host_roots(&st);
            st.global.note("storage.root-moved", &format!("Everyone's files moved from {} to {}. The old copy stays until the Owner removes it.", disk_text(&from), disk_text(&to)));
            finish_storage_move(&st).map_err(|e| format!("Files are now in {}. Updating references will retry: {e}", disk_text(&to)))?;
            Ok(())
        });
        let job = st.jobs.copy_then(items, new.clone(), &who.person, made, then);
        Ok(serde_json::json!({ "root": storage_root_view(&st, &who), "job": job }))
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map(Json)
}

/// Complete the durable, idempotent part of a root switch before allowing another move.
fn finish_storage_move(st: &AppState) -> Result<(), String> {
    let Some((from, to)) = st.files.pending_carry() else { return Ok(()) };
    carry_pins(st, &from, &to)?;
    st.downloader.moved(&|p| moved_under(p, &from, &to))?;
    st.stars.moved(stars::Place::Host, &host::text_of(&from), Some(&host::text_of(&to))).map_err(|e| e.to_string())?;
    let people = st.people.list().into_iter().map(|p| (p.id, p.name)).collect::<Vec<_>>();
    st.files.ensure_all(&people)?;
    refresh_homes(st, true);
    st.files.finish_carry(&from, &to)
}

/// Whether the storage root is there to be used (storage.rs `ready`), and what changes when
/// that changes: noted in the global log; a root back again gets everyone's folders made.
fn watch_root(st: &AppState) {
    let Some(root) = st.files.root() else { return };
    if st.files.is_moving() {
        return;
    }
    // Only whether the drive is there: a folder type that changed is not a drive gone.
    let there = storage::drive_there(&root);
    if there == st.files.is_ready() {
        if there && st.files.pending_carry().is_some() && st.files.begin_move() {
            if let Err(why) = finish_storage_move(st) {
                eprintln!("[castled] storage references: {why}");
            }
            st.files.end_move();
        }
        return;
    }
    st.files.set_ready(there);
    if !there {
        st.global.note("storage.root-gone", &format!("The drive everyone's files are on is not there: {}. Nothing is made on it until it is back.", disk_text(&root)));
        return;
    }
    let people: Vec<(String, String)> = st.people.list().into_iter().map(|p| (p.id, p.name)).collect();
    match st.files.ensure_all(&people) {
        Ok(()) => {
            let _ = st.grants.move_to_shared();
            sync_host_roots(st);
            st.global.note("storage.root-back", &format!("The drive everyone's files are on is back: {}.", disk_text(&root)));
        }
        Err(why) => {
            st.files.set_ready(false);
            eprintln!("[castled] the storage root {} is not ready: {why}", root.display());
        }
    }
}

/// Tells This computer (host.rs) where the storage root and the old roots are, so everyone's
/// own folders there stay closed from it.
/// `path` under `from` (as kept, or where it leads), as the same place under `to`; None when
/// it is not under `from`.
fn moved_under(path: &Path, from: &Path, to: &Path) -> Option<PathBuf> {
    let roots = [plain_path(from), host::Host::real(from)];
    for path in [plain_path(path), host::Host::real(path)] {
        for root in &roots {
            if let Ok(rest) = path.strip_prefix(root) {
                return Some(if rest.as_os_str().is_empty() { to.to_path_buf() } else { to.join(rest) });
            }
        }
    }
    None
}

/// Every person's pins into `from` lead to the same place under `to` (the root moved).
fn carry_pins(st: &AppState, from: &Path, to: &Path) -> Result<(), String> {
    let _writing = st.settings.lock().map_err(|_| "the box is busy".to_string())?;
    let file = st.root.join(META_DIR).join(home::PINS_FILE);
    let mut all: std::collections::BTreeMap<String, home::Pins> = match std::fs::read(&file) {
        Ok(raw) => serde_json::from_slice(&raw).map_err(|e| e.to_string())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(()),
        Err(e) => return Err(e.to_string()),
    };
    let mut changed = false;
    for target in all.values_mut().flat_map(|p| p.links.values_mut()) {
        if let Some(moved) = moved_under(Path::new(target.as_str()), from, to) {
            *target = moved.to_string_lossy().into_owned();
            changed = true;
        }
    }
    if changed {
        home::write_pins(&file, &all).map_err(|e| e.to_string())?;
    }
    Ok(())
}

fn sync_host_roots(st: &AppState) {
    if let Some(host) = &st.host {
        host.set_roots(st.files.root().into_iter().chain(st.files.closed_copies()).collect());
    }
}

/// `POST /storage/root/forget`: the Owner no longer wants an old copy listed (they removed
/// it, or keep it as their own). Nothing on the disk is touched.
async fn storage_root_forget(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<RootBody>) -> ApiResult<Json<serde_json::Value>> {
    if who.person != people::OWNER {
        return Err(ApiError(StatusCode::FORBIDDEN, "only the Owner chooses where everyone's files live".into()));
    }
    let path = PathBuf::from(b.path.trim());
    if st.files.pending_carry().is_some() || st.files.is_moving() {
        return Err(ApiError::conflict(MOVING));
    }
    let kept = st.files.old().into_iter().find(|p| disk_text(p) == disk_text(&path)).ok_or_else(ApiError::not_found)?;
    if cfg!(target_os = "linux") {
        let mounts = std::fs::read_to_string("/proc/self/mountinfo")?;
        if let Some(why) = storage::unmounted(&kept, &mounts) {
            return Err(ApiError::conflict(&why));
        }
    }
    // Listed, everyone's folders in it stay closed to This computer and to pins: they are
    // let go only once they are gone.
    for name in [storage::USER_DIR, storage::TRASH_DIR] {
        match std::fs::symlink_metadata(kept.join(name)) {
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => continue,
            Err(e) => return Err(e.into()),
            Ok(_) => {}
        }
        return Err(ApiError::conflict(&format!("{} still holds everyone's own files: delete it forever from This computer first", disk_text(&kept.join(name)))));
    }
    st.files.forget_old(&kept).map_err(|why| ApiError::conflict(&why))?;
    sync_host_roots(&st);
    Ok(Json(storage_root_view(&st, &who)))
}

#[derive(Deserialize)]
struct HideBody {
    name: String,
    hidden: bool,
}

/// `POST /me/folders`: hides one of the eight folders from the asker's My Drive top, or shows
/// it again. Each person's own; nothing on the disk changes. Answers what is hidden now.
async fn me_folders(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<HideBody>) -> ApiResult<Json<serde_json::Value>> {
    if who.folder.is_none() {
        return Err(ApiError::conflict("this box keeps no storage root, so there are no folders to hide"));
    }
    let hidden = st.files.set_hidden(&who.person, &b.name, b.hidden).map_err(|why| ApiError::bad(&why))?;
    Ok(Json(serde_json::json!({ "hidden": hidden })))
}

async fn box_info(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let state = st.clone();
    let links = tokio::task::spawn_blocking(move || state.network.links())
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(serde_json::json!({
        "version": env!("CARGO_PKG_VERSION"),
        "listen": st.listen,
        "loopback": st.loopback,
        "clones": st.clones.read().is_ok_and(|slot| slot.is_some()) || stable_proxy::awake(&st).await,
        "arcade": st.arcade.read().is_ok_and(|slot| slot.is_some()),
        "hostFiles": st.host.is_some(),
        "links": links,
    })))
}

// ---------------------------------------------------------------------------------------
// Calendar: each person's events (see calendar.rs)
// ---------------------------------------------------------------------------------------

/// A calendar file is at most this big; a phone's whole calendar is far smaller.
const CALENDAR_UPLOAD_MAX: usize = 16 * 1024 * 1024;

#[derive(Deserialize)]
struct CalendarRangeQuery {
    from: String,
    to: String,
}

#[derive(Deserialize)]
struct CalendarUpcomingQuery {
    #[serde(default)]
    days: Option<u32>,
    #[serde(default)]
    limit: Option<usize>,
}

#[derive(Deserialize)]
struct CalendarSaveBody {
    event: calendar::Event,
}

#[derive(Deserialize)]
struct CalendarSkipBody {
    id: String,
    start: String,
}

/// Whose calendar a call reaches: always the signed-in person's own (the owner's for the box
/// token), whatever person the app named. Like a wallet, an admin has no way into another's.
fn calendar_person(who: &Who) -> String {
    who.person.clone()
}

/// Every time something happens from one day to another, repeats worked out.
async fn calendar_between(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<CalendarRangeQuery>) -> ApiResult<Json<Vec<calendar::Occurrence>>> {
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.between(&person, &q.from, &q.to)).await.map(Json)
}

async fn calendar_events(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Vec<calendar::Event>>> {
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.events(&person)).await.map(Json)
}

/// What is on next, for the Home screen.
async fn calendar_upcoming(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<CalendarUpcomingQuery>) -> ApiResult<Json<Vec<calendar::Occurrence>>> {
    let now = chrono::Local::now().naive_local();
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.upcoming(&person, now, q.days.unwrap_or(7), q.limit.unwrap_or(5))).await.map(Json)
}

async fn calendar_save(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<CalendarSaveBody>) -> ApiResult<Json<calendar::Event>> {
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.save(&person, b.event)).await.map(Json)
}

async fn calendar_delete(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PersonIdsBody>) -> ApiResult<Json<serde_json::Value>> {
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.delete(&person, &b.ids)).await.map(|n| Json(serde_json::json!({ "deleted": n })))
}

/// Takes one time out of a repeating event.
async fn calendar_skip(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<CalendarSkipBody>) -> ApiResult<Json<calendar::Event>> {
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.skip(&person, &b.id, &b.start)).await.map(Json)
}

/// An .ics file from a phone or another calendar: new events added, known ones updated.
async fn calendar_import(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>, body: Body) -> ApiResult<Json<calendar::ImportReport>> {
    let bytes = small_body(body, CALENDAR_UPLOAD_MAX).await?;
    let text = String::from_utf8_lossy(&bytes).into_owned();
    let source = if q.name.is_empty() { "a calendar file".to_string() } else { q.name };
    let person = calendar_person(&who);
    blocking(st, move |st| st.calendar.import(&person, &text, &source)).await.map(Json)
}

/// The calendar as an .ics file, which a phone or any calendar app opens.
async fn calendar_export(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<PersonItemQuery>) -> ApiResult<Response> {
    let ids: Option<Vec<String>> = q.ids.map(|ids| ids.split(',').map(str::to_string).filter(|s| !s.is_empty()).collect());
    let person = calendar_person(&who);
    let text = blocking(st, move |st| st.calendar.export(&person, ids.as_deref())).await?;
    let mut res = Response::new(Body::from(text));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/calendar; charset=utf-8"));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment; filename=\"calendar.ics\""));
    Ok(res)
}

// ---------------------------------------------------------------------------------------
// Security: the activity record, posture checks, the token, audits
// ---------------------------------------------------------------------------------------

const DEFAULT_LOG_ENTRIES: usize = 200;
const MAX_LOG_ENTRIES: usize = 2000;
/// A call's JSON body is read to record what it acted on; anything larger is refused.
const MAX_RECORDED_BODY: usize = 1024 * 1024;
/// Calls whose body is a file: passed on untouched, not read into the record.
const STREAMED_BODIES: [&str; 10] = ["/upload", "/host/upload", "/bucket/upload", "/comms/import", "/contacts/import", "/contacts/photo", "/calendar/import", "/link/up", "/backups/sample", arcade_here::SAVE_CALL];
/// Body fields worth recording. Never the whole body: a login's password must not land in the record.
const RECORDED_FIELDS: [&str; 8] = ["id", "name", "parent", "to", "system", "hash", "path", "target"];

async fn security_call<T, F>(st: Shared, action: F) -> ApiResult<Json<T>>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> security::SecurityResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
        .map_err(|msg| ApiError(StatusCode::CONFLICT, msg))
}

async fn security_overview(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    security_call(st, |st| {
        let private_link = st.network.links().private_link();
        let posture = security::Posture { root: &st.root, listen: &st.listen, loopback: st.loopback, private_link };
        let token_made = std::fs::metadata(st.root.join(META_DIR).join("token")).and_then(|m| m.modified()).map(millis).unwrap_or(0);
        Ok(serde_json::json!({
            "checks": security::checks(&st.security, &posture),
            "record": st.security.verify(),
            "deniedLastDay": st.security.denied_last_day(),
            "startedAt": st.security.started(),
            "tokenMadeAt": token_made,
        }))
    })
    .await
}

#[derive(Deserialize)]
struct LogQuery {
    limit: Option<usize>,
}

async fn security_log(State(st): State<Shared>, Query(q): Query<LogQuery>) -> ApiResult<Json<Vec<security::Entry>>> {
    let limit = q.limit.unwrap_or(DEFAULT_LOG_ENTRIES).min(MAX_LOG_ENTRIES);
    security_call(st, move |st| Ok(st.security.entries(limit))).await
}

async fn security_verify(State(st): State<Shared>) -> ApiResult<Json<security::Verdict>> {
    security_call(st, |st| Ok(st.security.verify())).await
}

#[derive(Deserialize, Default)]
struct GlobalQuery {
    limit: Option<usize>,
    /// box, castle, network, update or signin.
    group: Option<String>,
}

/// Security > Global log: the box's own story, newest first.
async fn global_list(State(st): State<Shared>, Query(q): Query<GlobalQuery>) -> ApiResult<Json<serde_json::Value>> {
    let limit = q.limit.unwrap_or(500).clamp(1, 5000);
    security_call(st, move |st| {
        let hello = st.global.hello();
        Ok(serde_json::json!({ "entries": st.global.entries(limit, q.group.as_deref()), "boot": hello.boot, "bootedAt": hello.booted_at, "castleStartedAt": hello.castle_started_at }))
    })
    .await
}

/// `GET /security/lockdown`: whether the box is locked down (lockdown.rs).
async fn lockdown_status(State(_st): State<Shared>) -> ApiResult<Json<lockdown::Status>> {
    Ok(Json(tokio::task::spawn_blocking(|| lockdown::ask("status")).await.unwrap_or_default()))
}

#[derive(Deserialize)]
struct LockdownBody {
    on: bool,
}

/// `POST /security/lockdown {on}`: the Owner locks the box down, or opens it again.
async fn lockdown_set(State(_st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<LockdownBody>) -> ApiResult<Json<lockdown::Status>> {
    if who.person != people::OWNER {
        return Err(ApiError(StatusCode::FORBIDDEN, "only the Owner locks the box down".into()));
    }
    let ask = format!("{} {}", if b.on { "on" } else { "off" }, who.person);
    let status = tokio::task::spawn_blocking(move || lockdown::ask(&ask)).await.unwrap_or_default();
    if !status.why.is_empty() && status.on != b.on {
        return Err(ApiError(StatusCode::CONFLICT, status.why));
    }
    Ok(Json(status))
}

async fn global_verify(State(st): State<Shared>) -> ApiResult<Json<security::Verdict>> {
    security_call(st, |st| Ok(st.global.verify())).await
}

#[derive(Deserialize)]
struct SessionQuery {
    seq: u64,
}

/// What a sign-in in the global log ran: every command of its session, with how each ended (runs.rs).
async fn global_session(State(st): State<Shared>, Query(q): Query<SessionQuery>) -> ApiResult<Json<runs::SessionRuns>> {
    security_call(st, move |st| {
        let entry = st.global.entry(q.seq).ok_or_else(|| "There is no such entry in the global log.".to_string())?;
        let ask = runs::Ask::from_entry(&entry.action, &entry.detail, entry.at).ok_or_else(|| "Only a sign-in that got in has commands to list.".to_string())?;
        let records = runs::read_records(&runs::audit_text(ask.at.saturating_sub(15 * 60_000)));
        Ok(runs::session_runs(&ask, &records, &runs::uids(), &audit::account_names()))
    })
    .await
}

#[derive(Deserialize)]
struct AlertsQuery {
    after: Option<u64>,
}

/// The apps this box hosts, each under its own account (notices.rs).
fn hosted_apps(st: &AppState) -> Vec<notices::HostedApp> {
    let registry: Vec<(String, String)> = st.door.as_ref().map(|d| d.apps.list().into_iter().map(|a| (a.id, a.title)).collect()).unwrap_or_default();
    notices::hosted(&registry)
}

/// `{ apps: [{ account, title, tell }] }`: each hosted app, and whether the asker is told of
/// its own work as it happens.
fn notices_answer(st: &AppState, who: &Who) -> serde_json::Value {
    let mine = st.notices.mine(&who.person);
    let apps: Vec<serde_json::Value> = hosted_apps(st)
        .into_iter()
        .map(|a| serde_json::json!({ "tell": mine.apps.contains(&a.account), "account": a.account, "title": a.title }))
        .collect();
    serde_json::json!({ "apps": apps })
}

/// `GET /me/notices`: what the asker is told about as it happens (Settings > Notifications).
async fn notices_get(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<serde_json::Value> {
    Json(notices_answer(&st, &who))
}

#[derive(Deserialize)]
struct NoticeBody {
    /// A hosted app's account.
    app: String,
    tell: bool,
}

/// `PUT /me/notices`: whether the asker is told of a hosted app's own work. Their own choice
/// alone; the global log keeps that work either way.
async fn notices_put(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<NoticeBody>) -> ApiResult<Json<serde_json::Value>> {
    if !hosted_apps(&st).iter().any(|a| a.account == b.app) {
        return Err(ApiError::bad("there is no such app on this box"));
    }
    st.notices.set_app(&who.person, &b.app, b.tell)?;
    Ok(Json(notices_answer(&st, &who)))
}

/// `/alerts`: a stream (text/event-stream) that stays open while an app watches the box.
/// It opens with `hello` (this boot, when it began, the latest box and Castle entries), then
/// sends every new global log entry the person is told of (notices.rs: a hosted app's own work
/// only if they asked) as `entry`, a `ping` every STREAM_PING so a dead line is noticed, and
/// `stopping` just before Castle goes, after which it ends.
///
/// `/alerts?after=<seq>` answers once instead: `hello` and the entries after that one, oldest
/// first. For an app that may not hold a line open: a self-hosted castle reached through
/// castle.dogs.red (notes/self-host.md, "Live updates").
async fn alerts_stream(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<AlertsQuery>) -> Response {
    if let Some(after) = q.after {
        let mut entries: Vec<_> = st.global.entries(100, None).into_iter().filter(|e| e.seq > after && st.notices.tells(&who.person, &e.action, &e.detail)).collect();
        entries.reverse();
        return Json(serde_json::json!({ "hello": st.global.hello(), "entries": entries })).into_response();
    }
    let (entries, stopping) = st.global.subscribe();
    let hello = sse("hello", &serde_json::to_value(st.global.hello()).unwrap_or_default());
    enum Step {
        Start,
        Live,
        Done,
    }
    let state = (Step::Start, entries, stopping, hello, st, who.person);
    let stream = futures_util::stream::unfold(state, |(step, mut entries, mut stopping, hello, st, person)| async move {
        match step {
            Step::Done => None,
            Step::Start => Some((hello.clone(), (Step::Live, entries, stopping, hello, st, person))),
            Step::Live => {
                enum Got {
                    Chunk(axum::body::Bytes),
                    Untold,
                    Stop,
                    End,
                }
                // The ping is due STREAM_PING after the last thing sent, however many untold
                // entries pass meanwhile: an app writing all day must not starve the line of
                // pings, or the watching app would think it dead.
                let ping_at = tokio::time::Instant::now() + global::STREAM_PING;
                loop {
                    // Biased: an entry already waiting (Castle saying it is stopping) goes out
                    // before the stream ends, never instead of it.
                    let got = tokio::select! {
                        biased;
                        got = entries.recv() => match got {
                            Ok(entry) if !st.notices.tells(&person, &entry.action, &entry.detail) => Got::Untold,
                            Ok(entry) => Got::Chunk(sse("entry", &serde_json::to_value(entry).unwrap_or_default())),
                            Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Got::Chunk(sse("ping", &serde_json::json!({ "missed": true }))),
                            Err(tokio::sync::broadcast::error::RecvError::Closed) => Got::End,
                        },
                        _ = async { let _ = stopping.wait_for(|going| *going).await; } => Got::Stop,
                        _ = tokio::time::sleep_until(ping_at) => Got::Chunk(sse("ping", &serde_json::json!({}))),
                    };
                    break match got {
                        Got::Untold => continue,
                        Got::Chunk(chunk) => Some((chunk, (Step::Live, entries, stopping, hello, st, person))),
                        Got::Stop => Some((sse("stopping", &serde_json::json!({})), (Step::Done, entries, stopping, hello, st, person))),
                        Got::End => None,
                    };
                }
            }
        }
    })
    .map(Ok::<_, std::convert::Infallible>);
    let mut res = Response::new(Body::from_stream(stream));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    // Proxies (tailscale serve) must pass each line on as it comes.
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}

// ---------------------------------------------------------------------------------------
// Links and Downloads (see downloads.rs)
// ---------------------------------------------------------------------------------------

/// The device a caller signed in from, for the global log ("owner (Chrome on Android)").
fn device_of(st: &AppState, caller: &Caller) -> String {
    st.sessions.get(caller.session()).map(|s| s.device).unwrap_or_else(|| if matches!(caller, Caller::Owner) { "box token".into() } else { String::new() })
}

async fn run_blocking<T: Send + 'static>(st: Shared, action: impl FnOnce(&AppState) -> Result<T, String> + Send + 'static) -> ApiResult<Json<T>> {
    tokio::task::spawn_blocking(move || action(&st))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "the box could not do that".into()))?
        .map(Json)
        .map_err(|msg| ApiError::conflict(&msg))
}

// ---------------------------------------------------------------------------------------
// Transfers: uploads, downloads and box downloads, live and kept (see transfers.rs)
// ---------------------------------------------------------------------------------------

/// What is moving now and a page of the history, as the asker may see them. The full disk
/// path is an admin's to see.
async fn transfers_view(State(st): State<Shared>, Extension(who): Extension<Who>, Query(ask): Query<transfers::Ask>) -> ApiResult<Json<transfers::View>> {
    run_blocking(st, move |st| {
        let mut view = st.transfers.view(&transfers::Viewer { person: &who.person, folder: who.folder.as_deref() }, &ask, st.downloader.moving());
        if !who.admin {
            view.running.iter_mut().for_each(|r| r.disk.clear());
            view.history.iter_mut().for_each(|r| r.disk.clear());
        }
        Ok(view)
    })
    .await
}

#[derive(Deserialize)]
struct PrivateBody {
    private: bool,
}

/// The asker keeps their transfers from the owner, or lets the owner see them again.
async fn transfers_private(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PrivateBody>) -> ApiResult<Json<serde_json::Value>> {
    if who.person.eq_ignore_ascii_case(people::OWNER) {
        return Err(ApiError::bad("the owner's transfers are the owner's own already"));
    }
    // Theirs to choose and nobody else's to read about: nothing is written to the activity
    // record, here or by `run_checked`.
    st.transfers.set_private(&who.person, b.private)?;
    Ok(Json(serde_json::json!({ "private": b.private })))
}

#[derive(Deserialize)]
struct MyActivityQuery {
    limit: Option<usize>,
}

/// `GET /my-activity?limit=100`: what the asker's own uploads, downloads and backups came to,
/// newest first, and nobody else's, whoever asks (my_activity.rs).
async fn my_activity_feed(State(st): State<Shared>, Extension(who): Extension<Who>, Query(q): Query<MyActivityQuery>) -> ApiResult<Json<Vec<my_activity::ActivityItem>>> {
    let limit = q.limit.unwrap_or(100).clamp(1, my_activity::MAX_LIMIT);
    run_blocking(st, move |st| {
        let viewer = transfers::Viewer { person: &who.person, folder: who.folder.as_deref() };
        Ok(my_activity::feed_with_backups(&viewer, &st.transfers, Some(&st.backups), st.downloader.moving(), limit))
    })
    .await
}

/// Reads the whole history and says whether every line still follows from the one before.
async fn transfers_verify(State(st): State<Shared>) -> ApiResult<Json<transfers::Verdict>> {
    run_blocking(st, |st| Ok(st.transfers.verify())).await
}

async fn downloads_overview(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<downloads::Overview>> {
    run_blocking(st, move |st| {
        let mut overview = st.downloader.overview(&who.person);
        // Where this person's downloads go unless they choose: their own Downloads folder, under
        // the storage root once there is one.
        overview.default_dest = if st.files.root().is_some() {
            root_downloads(st, &who)
        } else {
            homes::downloads(&who.person, &people_drives(st))
        }
            .map(|p| p.to_string_lossy().to_string())
            .unwrap_or_default();
        Ok(overview)
    })
    .await
}

/// `/downloads/stream`: every download's state as it changes (at most twice a second),
/// for the app's live list, with a ping every STREAM_PING.
async fn downloads_stream(State(st): State<Shared>, Extension(who): Extension<Who>) -> Response {
    use std::time::Duration;
    let changed = st.downloader.subscribe();
    let (_, stopping) = st.global.subscribe();
    let first = sse("downloads", &serde_json::to_value(st.downloader.overview(&who.person)).unwrap_or_default());
    let state = (Some(first), changed, stopping, st.clone(), who.person);
    let stream = futures_util::stream::unfold(state, |(first, mut changed, mut stopping, st, person)| async move {
        if let Some(chunk) = first {
            return Some((chunk, (None, changed, stopping, st, person)));
        }
        enum Got {
            Changed,
            Ping,
            End,
        }
        let got = tokio::select! {
            biased;
            _ = async { let _ = stopping.wait_for(|going| *going).await; } => Got::End,
            moved = changed.changed() => if moved.is_ok() { Got::Changed } else { Got::End },
            _ = tokio::time::sleep(global::STREAM_PING) => Got::Ping,
        };
        match got {
            Got::End => None,
            Got::Ping => Some((sse("ping", &serde_json::json!({})), (None, changed, stopping, st, person))),
            Got::Changed => {
                // Several changes close together go out as one.
                tokio::time::sleep(Duration::from_millis(500)).await;
                changed.borrow_and_update();
                let st2 = st.clone();
                let requester = person.clone();
                let overview = tokio::task::spawn_blocking(move || st2.downloader.overview(&requester)).await.ok();
                let chunk = sse("downloads", &overview.map(|o| serde_json::to_value(o).unwrap_or_default()).unwrap_or_default());
                Some((chunk, (None, changed, stopping, st, person)))
            }
        }
    })
    .map(Ok::<_, std::convert::Infallible>);
    let mut res = Response::new(Body::from_stream(stream));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}

#[derive(Deserialize)]
struct LookBody {
    text: String,
}

/// Reads pasted addresses with nothing sent anywhere.
async fn downloads_look(State(st): State<Shared>, Json(b): Json<LookBody>) -> ApiResult<Json<Vec<downloads::Look>>> {
    run_blocking(st, move |st| Ok(st.downloader.look_all(&b.text))).await
}

#[derive(Deserialize)]
struct CheckBody {
    url: String,
    #[serde(default)]
    route: downloads::Route,
}

/// Asks the server about one address, without downloading the file.
async fn downloads_check(State(st): State<Shared>, Json(b): Json<CheckBody>) -> ApiResult<Json<downloads::Look>> {
    run_blocking(st, move |st| Ok(st.downloader.check(&b.url, b.route))).await
}

/// The provisioned Downloads folder, with every component checked for links.
fn root_downloads(st: &AppState, who: &Who) -> Option<PathBuf> {
    let root = st.files.root().filter(|_| st.files.is_ready())?;
    let id = format!("{}/{}/{}", storage::USER_DIR, who.folder.as_ref()?, storage::DOWNLOADS);
    if !granted(who, &id, grants::Mode::Add) {
        return None;
    }
    let dir = resolve(&root, &id).ok()?;
    dir.is_dir().then_some(dir)
}

fn personal_download_destination(st: &AppState, who: &Who, path: &Path) -> bool {
    if root_downloads(st, who).as_deref() == Some(path) {
        return true;
    }
    let person = who.person.as_str();
    people_drives(st).iter().any(|drive| {
        let expected = drive.join(homes::PEOPLE).join(person).join(homes::DOWNLOADS);
        if path != expected {
            return false;
        }
        let Ok(base) = drive.canonicalize() else { return false };
        let trusted = base.join(homes::PEOPLE).join(person).join(homes::DOWNLOADS);
        expected.canonicalize().is_ok_and(|actual| actual == trusted)
    })
}

async fn downloads_start(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(mut ask): Json<downloads::Ask>) -> ApiResult<Json<downloads::Job>> {
    // The folder must take new files, by its type (sealed, add only, open).
    let wanted = ask.dest.clone();
    let asker = who.clone();
    let dir = host_call(st.clone(), move |st, host| {
        let path = host::parse(&wanted)?;
        // Their own Downloads under the storage root: closed in This computer (everyone's
        // folders are), theirs from My Drive. Only its folder type is asked.
        if root_downloads(st, &asker).as_deref() == Some(path.as_path()) {
            st.rules.may_add(&path)?;
            return Ok(path);
        }
        if !asker.master && !personal_download_destination(st, &asker, &path) {
            return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
        }
        host.folder_for_new(&path, "download")
    }).await?;
    ask.dest = dir.to_string_lossy().to_string();
    let person = who.person.clone();
    run_blocking(st, move |st| {
        let device = device_of(st, &caller);
        st.downloader.start(ask, &person, &device)
    })
    .await
}

#[derive(Deserialize)]
struct ActBody {
    job: String,
    #[serde(default)]
    item: String,
    action: String,
    #[serde(default)]
    to: String,
}

async fn downloads_act(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<ActBody>) -> ApiResult<Json<serde_json::Value>> {
    tokio::task::spawn_blocking(move || {
        let job = st.downloader.overview(&who.person).jobs.into_iter().find(|job| job.id == b.job).ok_or_else(ApiError::not_found)?;
        if !matches!(b.action.as_str(), "pause" | "cancel") {
            let dest = Path::new(&job.dest);
            if root_downloads(&st, &who).as_deref() == Some(dest) {
                st.rules.may_add(dest)?;
            } else {
                if !who.master && !personal_download_destination(&st, &who, dest) {
                    return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
                }
                let host = st.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, HOST_OFF.into()))?;
                host.folder_for_new(dest, "download")?;
            }
        }
        st.downloader.act(&b.job, &b.item, &b.action, &b.to).map_err(|message| ApiError::bad(&message))?;
        Ok(Json(serde_json::json!({ "ok": true })))
    }).await.map_err(|_| ApiError::bad("download worker stopped"))?
}

#[derive(Deserialize)]
struct SpeedTestBody {
    #[serde(default)]
    route: downloads::Route,
}

async fn downloads_speedtest(State(st): State<Shared>, Json(b): Json<SpeedTestBody>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, move |st| st.downloader.speed_test(b.route).map(|speed| serde_json::json!({ "bytesPerSecond": speed }))).await
}

async fn addons_list(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, |st| Ok(serde_json::json!({ "addons": st.addons.list(), "job": st.addons.job() }))).await
}

#[derive(Deserialize)]
struct AddonBody {
    id: String,
}

async fn addons_install(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<AddonBody>) -> ApiResult<Json<addons::Job>> {
    run_blocking(st, move |st| {
        let by = format!("{} ({})", who.person, device_of(st, &caller));
        st.addons.install(&b.id, &by)
    })
    .await
}

async fn host_updates_overview(State(st): State<Shared>) -> ApiResult<Json<host_updates::Overview>> {
    run_blocking(st, |st| Ok(st.host_updates.overview())).await
}

async fn host_updates_check(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>) -> ApiResult<Json<host_updates::Job>> {
    run_blocking(st, move |st| {
        let by = format!("{} ({})", who.person, device_of(st, &caller));
        st.host_updates.start("check", &by)
    })
    .await
}

async fn host_updates_apply(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>) -> ApiResult<Json<host_updates::Job>> {
    run_blocking(st, move |st| {
        let by = format!("{} ({})", who.person, device_of(st, &caller));
        st.host_updates.start("apply", &by)
    })
    .await
}

#[derive(Deserialize)]
struct HostUpdatesPolicyBody {
    auto: bool,
}

async fn host_updates_policy(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<HostUpdatesPolicyBody>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, move |st| {
        let by = format!("{} ({})", who.person, device_of(st, &caller));
        let auto = st.host_updates.set_auto(b.auto, &by)?;
        Ok(serde_json::json!({ "autoEnabled": auto }))
    })
    .await
}

#[derive(Deserialize)]
struct PkgQuery {
    pkg: String,
}

async fn host_updates_changelog(State(st): State<Shared>, Query(q): Query<PkgQuery>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, move |st| st.host_updates.changelog(&q.pkg)).await
}

// ---------------------------------------------------------------------------------------
// Torrents: the box's sealed qBittorrent (see torrents.rs)
// ---------------------------------------------------------------------------------------

async fn torrents_overview(State(st): State<Shared>) -> ApiResult<Json<torrents::Overview>> {
    run_blocking(st, |st| {
        let window = st.relays.availability_torrents();
        Ok(st.torrents.overview(window))
    })
    .await
}

#[derive(Deserialize)]
struct TorrentAdd {
    #[serde(default)]
    magnet: String,
    /// A .torrent file, base64.
    #[serde(default)]
    file: String,
    #[serde(default, rename = "fileName")]
    file_name: String,
}

/// Adds a torrent for the person asking: a magnet link or a .torrent file. Its trackers,
/// web seeds and named peers are checked first (torrents.rs, the tracker guard).
async fn torrents_add(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<TorrentAdd>) -> ApiResult<Json<torrents::TorrentView>> {
    let person = who.person.clone();
    run_blocking(st, move |st| {
        let device = device_of(st, &caller);
        let file = if b.file.trim().is_empty() { None } else { Some(clones::base64_decode(b.file.trim()).ok_or("That .torrent file did not arrive whole.")?) };
        let name = if b.file_name.trim().is_empty() { "added.torrent".to_string() } else { b.file_name };
        st.torrents.add(&b.magnet, file.as_deref().map(|bytes| (name.as_str(), bytes)), &person, &device)
    })
    .await
}

#[derive(Deserialize)]
struct TorrentAct {
    hash: String,
    action: String,
}

async fn torrents_act(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<TorrentAct>) -> ApiResult<Json<serde_json::Value>> {
    let by = who.person.clone();
    run_blocking(st, move |st| st.torrents.act(&b.hash.to_ascii_lowercase(), &b.action, &by).map(|_| serde_json::json!({ "ok": true }))).await
}

#[derive(Deserialize)]
struct HashQuery {
    hash: String,
}

async fn torrents_trackers(State(st): State<Shared>, Query(q): Query<HashQuery>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, move |st| st.torrents.trackers(&q.hash.to_ascii_lowercase())).await
}

async fn torrents_settings(State(st): State<Shared>) -> ApiResult<Json<torrents::Settings>> {
    run_blocking(st, |st| Ok(st.torrents.settings())).await
}

async fn torrents_settings_save(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<torrents::Settings>) -> ApiResult<Json<torrents::Settings>> {
    let by = who.person.clone();
    run_blocking(st, move |st| st.torrents.save_settings(b, &by)).await
}

#[derive(Deserialize)]
struct TorrentRaise {
    which: String,
    to: u32,
}

/// The one-tap raise on a "connection limit reached" notice.
async fn torrents_raise(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<TorrentRaise>) -> ApiResult<Json<torrents::Settings>> {
    let by = who.person.clone();
    run_blocking(st, move |st| st.torrents.raise(&b.which, b.to, &by)).await
}

/// `/torrents/notices`: what happens to the torrents of the person asking, and only theirs,
/// as it happens (an event stream): "hello" with their last notices, then "notice" and
/// "progress", and a ping every STREAM_PING. The apps make notifications of it.
async fn torrents_notices(State(st): State<Shared>, Extension(who): Extension<Who>) -> Response {
    let person = who.person.clone();
    let (notices, _) = st.torrents.subscribe();
    let (_, stopping) = st.global.subscribe();
    let hello = sse("hello", &serde_json::json!({ "person": person, "recent": st.torrents.recent_for(&person) }));
    let state = (Some(hello), notices, stopping, person);
    let stream = futures_util::stream::unfold(state, |(first, mut notices, mut stopping, person)| async move {
        if let Some(chunk) = first {
            return Some((chunk, (None, notices, stopping, person)));
        }
        loop {
            enum Got {
                Chunk(axum::body::Bytes),
                Skip,
                End,
            }
            let got = tokio::select! {
                biased;
                _ = async { let _ = stopping.wait_for(|going| *going).await; } => Got::End,
                got = notices.recv() => match got {
                    Ok(n) if n.person == person => Got::Chunk(sse(if n.kind == "progress" { "progress" } else { "notice" }, &serde_json::to_value(&n).unwrap_or_default())),
                    Ok(_) => Got::Skip,
                    Err(tokio::sync::broadcast::error::RecvError::Lagged(_)) => Got::Chunk(sse("ping", &serde_json::json!({ "missed": true }))),
                    Err(tokio::sync::broadcast::error::RecvError::Closed) => Got::End,
                },
                _ = tokio::time::sleep(global::STREAM_PING) => Got::Chunk(sse("ping", &serde_json::json!({}))),
            };
            match got {
                Got::Chunk(chunk) => return Some((chunk, (None, notices, stopping, person))),
                Got::Skip => continue,
                Got::End => return None,
            }
        }
    })
    .map(Ok::<_, std::convert::Infallible>);
    let mut res = Response::new(Body::from_stream(stream));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("text/event-stream"));
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert("x-accel-buffering", HeaderValue::from_static("no"));
    res
}


async fn mullvad_status(State(st): State<Shared>) -> ApiResult<Json<downloads::Tunnel>> {
    run_blocking(st, |_| Ok(downloads::tunnel())).await
}

#[derive(Deserialize)]
struct MullvadAsk {
    op: String,
    #[serde(default)]
    account: String,
    #[serde(default)]
    place: String,
    #[serde(default)]
    replace: String,
}

/// Mullvad from Castle: status, relays, login (the account number passes through to
/// castle-net and is not kept), logout, connect (to a place), disconnect.
async fn mullvad_ask(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<MullvadAsk>) -> ApiResult<Json<serde_json::Value>> {
    if !matches!(b.op.as_str(), "status" | "relays" | "login" | "logout" | "connect" | "disconnect") {
        return Err(ApiError::bad("castle-net does not know that"));
    }
    run_blocking(st, move |st| {
        let ask = serde_json::json!({ "op": b.op, "account": b.account, "place": b.place, "replace": b.replace });
        let answer = downloads::mullvad_control(&ask)?;
        if matches!(b.op.as_str(), "login" | "logout" | "connect" | "disconnect") {
            let who = format!("{} ({})", who.person, device_of(st, &caller));
            let said = answer.get("error").and_then(|e| e.as_str()).map(|e| format!(": {e}")).unwrap_or_default();
            let place = if b.place.is_empty() || b.place == "any" { String::new() } else { format!(" ({})", b.place) };
            let did = match b.op.as_str() {
                "login" => "signed the box in to Mullvad".to_string(),
                "logout" => "signed the box out of Mullvad".to_string(),
                "connect" => format!("connected Mullvad{place}"),
                _ => "disconnected Mullvad".to_string(),
            };
            let outcome = if said.is_empty() { String::new() } else { format!(", which failed{said}") };
            st.global.note(&format!("mullvad.{}", b.op), &format!("{who} {did}{outcome}."));
        }
        Ok(answer)
    })
    .await
}

async fn later_list(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<Vec<downloads::LaterView>>> {
    run_blocking(st, move |st| Ok(st.downloader.later(&who.person))).await
}

#[derive(Deserialize)]
struct LaterAddBody {
    text: String,
}

/// Keeps a note and its links for later. Nothing is fetched, now or ever, from here.
async fn later_add(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<LaterAddBody>) -> ApiResult<Json<downloads::Later>> {
    run_blocking(st, move |st| {
        let device = device_of(st, &caller);
        st.downloader.later_add(&who.person, &b.text, &device)
    })
    .await
}

#[derive(Deserialize)]
struct LaterEditBody {
    id: String,
    #[serde(default)]
    text: Option<String>,
    #[serde(default)]
    done: Option<bool>,
    #[serde(default)]
    delete: bool,
}

async fn later_edit(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<LaterEditBody>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, move |st| st.downloader.later_edit(&who.person, &b.id, b.text, b.done, b.delete).map(|()| serde_json::json!({ "ok": true }))).await
}

fn sse(event: &str, data: &serde_json::Value) -> axum::body::Bytes {
    axum::body::Bytes::from(format!("event: {event}\ndata: {data}\n\n"))
}

#[derive(Deserialize, Default)]
struct RotateBody {
    /// The box token in use now, from a device signed in with a session.
    #[serde(default)]
    token: String,
}

/// Replaces the box token. Every device holding the old one is locked out at once, and
/// every device signed in is signed out, but the one asking.
///
/// It takes the box token itself: the token in use now, as the credential or in the body.
/// A session alone is refused, because the answer is the new token, and a session that could
/// get it could sign itself in again after being signed out.
async fn security_rotate(State(st): State<Shared>, Extension(caller): Extension<Caller>, body: axum::body::Bytes) -> ApiResult<Json<serde_json::Value>> {
    let given: RotateBody = if body.is_empty() { RotateBody::default() } else { serde_json::from_slice(&body).map_err(|_| ApiError::bad("bad request"))? };
    let proven = matches!(caller, Caller::Owner)
        || st.token.read().is_ok_and(|token| is_box_token(&token, &given.token));
    if !proven {
        st.security.note_denied("/security/token/rotate");
        return Err(ApiError(StatusCode::FORBIDDEN, "replacing the token takes the box token in use now".into()));
    }
    security_call(st, move |st| {
        let token = random_hex(32);
        write_token(&st.root, &token).map_err(|_| "could not save the new token".to_string())?;
        *st.token.write().map_err(|_| "the token is unavailable".to_string())? = token.clone();
        for gone in st.sessions.end_all_but(caller.kept())? {
            st.end_links_of(&gone);
        }
        st.end_links_of(""); // the links the old token asked for
        Ok(serde_json::json!({ "token": token }))
    })
    .await
}

// ---------------------------------------------------------------------------------------
// Sessions: one per signed-in device (see sessions.rs)
// ---------------------------------------------------------------------------------------

/// Who a request comes from: whoever holds the box token, or one signed-in device.
#[derive(Clone)]
enum Caller {
    Owner,
    Session(String),
}

impl Caller {
    /// The session's id, or "" for the box token.
    fn session(&self) -> &str {
        match self {
            Caller::Owner => "",
            Caller::Session(id) => id,
        }
    }

    /// The session to keep when every other device is signed out: none for the box token.
    fn kept(&self) -> Option<&str> {
        match self {
            Caller::Owner => None,
            Caller::Session(id) => Some(id),
        }
    }
}

/// The person a request is from, as the box knows them: from their session, or the owner
/// for the box token.
#[derive(Clone)]
struct Who {
    person: String,
    admin: bool,
    /// Their private space is encrypted (people.rs).
    sealed: bool,
    /// What opens it, when this device signed in with their password (sessions.rs).
    space: Option<space::Key>,
    /// Still on the password an admin gave them: nothing goes into their space until they
    /// choose their own (that is when it is made, encrypted).
    first: bool,
    /// The shared spaces they are in (spaces.rs).
    spaces: Vec<String>,
    /// Master is on for this request (master.rs): the person may, and this device turned it
    /// on. Without it everyone, the Owner included, has only what is theirs and what was
    /// shared with them.
    master: bool,
    /// Why their private space stays shut for this call, on a box that keeps it under the
    /// kernel's file encryption and could not open that (fscrypt.rs). None everywhere else.
    shut: Option<String>,
    /// What binds them (grants.rs): None only for an admin at home.
    grants: Option<grants::Grants>,
    /// The person came in through the public door (an invite, door.json): they reach Shared,
    /// their own space, the shared spaces they are in and their folder grants, nothing else. Where this call came
    /// from does not matter: the web is the same Castle as the apps (owner, 2026-12-09).
    door: bool,
    /// What this call does with the vault paths it touches, as grants.rs maps the call.
    mode: grants::Mode,
    /// Their folder's name under the storage root's `user/` (storage.rs): Some only while a
    /// storage root is set. `user/<folder>` opens for them alone.
    folder: Option<String>,
    /// A storage root is set: `user/...` ids are the root's, whether or not this person's own
    /// folder could be found (a `folder` of None then opens none of them).
    on_root: bool,
    /// The folders under `user/` of people who were removed, for the Owner alone: the Owner
    /// has full access to everything (owner's decision, 2026-12-09), and a removed person's
    /// files would otherwise be shut to everyone for good. Empty for everyone else.
    removed: Vec<String>,
}

const LOCKED: &str = "your private space is locked: sign in on this device with your name and password to open it";

/// The key for the encrypted space `id` is in, when it is the asker's own: Some(key) to
/// read and write there through space.rs, None for anywhere kept as it is. A sealed space
/// on a device that did not sign in with the password is locked.
fn space_key_for(who: &Who, id: &str) -> ApiResult<Option<space::Key>> {
    let mut parts = id.split('/');
    if parts.next() != Some(PEOPLE_DIR) {
        return Ok(None);
    }
    let own = id.split('/').nth(1).is_some_and(|p| p.eq_ignore_ascii_case(&who.person));
    if own && who.first {
        return Err(ApiError(StatusCode::FORBIDDEN, "choose your own password first: that is what locks your private space".into()));
    }
    match parts.next() {
        Some(person) if person.eq_ignore_ascii_case(&who.person) && who.sealed => match &who.shut {
            Some(why) => Err(ApiError(StatusCode::FORBIDDEN, why.clone())),
            None => who.space.map(Some).ok_or_else(|| ApiError(StatusCode::FORBIDDEN, LOCKED.into())),
        },
        _ => Ok(None),
    }
}

/// Whether `id` is inside the asker's own encrypted space (no key needed to ask).
fn in_sealed_space(who: &Who, id: &str) -> bool {
    who.sealed && id.split('/').next() == Some(PEOPLE_DIR) && id.split('/').nth(1).is_some_and(|p| p.eq_ignore_ascii_case(&who.person))
}

/// Reads an optional state file, preserving parse and I/O errors.
fn read_optional_json<T: serde::de::DeserializeOwned>(file: &Path) -> Result<Option<T>, String> {
    match std::fs::read(file) {
        Ok(raw) => serde_json::from_slice(&raw).map(Some).map_err(|e| format!("{}: {e}", file.display())),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(None),
        Err(e) => Err(format!("{}: {e}", file.display())),
    }
}

/// Each person's private folder lives here: `People/<id>/`.
const PEOPLE_DIR: &str = "People";
/// Everyone signed in may open this.
const SHARED_DIR: &str = "Shared";
/// Shared spaces with chosen members: `Spaces/<id>/` opens for its members alone.
const SPACES_DIR: &str = "Spaces";
const NOT_YOURS: &str = "that is someone else's private space";
/// Said when the box's rules would open something and the person's grants do not.
const NOT_GRANTED: &str = "the Owner has not opened that for you";
const ADMINS_ONLY: &str = "only an admin can do that";
/// Said for anything in the box's administrative storage while Master is off.
const MASTER_OFF: &str = "Master is off: this is the box's administrative storage. Turn Master on for this device first (the Owner, or someone the Owner allowed).";

/// Whether `who` may open the vault item `id` (or look inside it). A person's own folder
/// is theirs alone: no one else opens it, an admin included, Master or not. Shared is
/// everyone's. The rest of the vault is administrative storage: it opens only with Master on
/// (master.rs), for the Owner like anyone else. The vault's top and the People folder itself
/// may be listed by anyone; what is listed is filtered (`may_see`).
fn may_open(who: &Who, id: &str) -> bool {
    rules_open(who, id) && granted(who, id, who.mode)
}

/// The box's own rules for opening `id`, before any grant (see `may_open`).
fn rules_open(who: &Who, id: &str) -> bool {
    let mut parts = id.split('/');
    let on_root = who.on_root;
    match (parts.next().unwrap_or(""), parts.next()) {
        ("", _) => true,
        // The storage root (storage.rs): `user/<folder>` is its person's alone, whoever else
        // asks, an admin with Master included; `shared/` is everyone's, as Shared is.
        (storage::USER_DIR, None) if on_root => true,
        // A removed person's folder is no one's: the Owner's alone (`Who::removed`).
        (storage::USER_DIR, Some(folder)) if on_root => who.folder.as_deref() == Some(folder) || who.removed.iter().any(|f| f == folder),
        (storage::SHARED_DIR, _) if on_root => true,
        (PEOPLE_DIR, None) => true,
        (PEOPLE_DIR, Some(person)) => person.eq_ignore_ascii_case(&who.person),
        (SHARED_DIR, _) => true,
        (SPACES_DIR, None) => true,
        (SPACES_DIR, Some(space)) => who.spaces.iter().any(|s| s.eq_ignore_ascii_case(space)),
        _ => who.admin && who.master,
    }
}

/// Whether `who` sees `id` listed at all. At the top, without Master, only People, Shared
/// and Spaces show. In People a person sees their own folder; with Master on the others'
/// folders are listed too (and still refuse to open).
fn may_see(who: &Who, id: &str) -> bool {
    let on_root = who.on_root;
    let by_rules = match id.split_once('/') {
        None if on_root && (id == storage::USER_DIR || id == storage::SHARED_DIR) => true,
        None => who.master || id == PEOPLE_DIR || id == SHARED_DIR || id == SPACES_DIR,
        // Nobody else's folder is even listed, with Master or without.
        Some((storage::USER_DIR, rest)) if on_root && !rest.contains('/') => who.folder.as_deref() == Some(rest) || who.removed.iter().any(|f| f == rest),
        Some((PEOPLE_DIR, rest)) if !rest.contains('/') => who.master || rest.eq_ignore_ascii_case(&who.person),
        _ => rules_open(who, id),
    };
    by_rules && grant_shows(who, id)
}

/// Whether the grants (grants.rs) let `who` do `mode` to `id`. No grants: an admin at home.
fn granted(who: &Who, id: &str, mode: grants::Mode) -> bool {
    who.grants.as_ref().is_none_or(|g| grants::allows_for(g, &who.person, who.on_root, who.folder.as_deref(), &who.spaces, id, mode, who.door))
}

/// Whether the grants show `id` in a listing: it opens, or it is on the way to a folder
/// that does. Through the door the People and Spaces folders show only on such a way.
fn grant_shows(who: &Who, id: &str) -> bool {
    let Some(g) = &who.grants else { return true };
    let container = id == PEOPLE_DIR || id == SPACES_DIR || (who.on_root && id == storage::USER_DIR);
    let folder = who.folder.as_deref();
    grants::on_the_way_for(g, &who.person, who.on_root, folder, &who.spaces, id) || (!(who.door && container) && grants::allows_for(g, &who.person, who.on_root, folder, &who.spaces, id, grants::Mode::Read, who.door))
}

/// Whether `who` may list the folder `id`: they may open it, or it is on the way to a folder
/// their grants open (and then the listing shows only that way, through `may_see`).
fn may_list(who: &Who, id: &str) -> bool {
    rules_open(who, id) && (granted(who, id, grants::Mode::Read) || who.grants.as_ref().is_some_and(|g| grants::on_the_way_for(g, &who.person, who.on_root, who.folder.as_deref(), &who.spaces, id)))
}

/// Whether `id` is a folder that holds everyone's own (the vault's top, `People`, `Spaces`,
/// the root's `user`): listed, never taken whole by a call that walks everything in it.
fn holds_everyones(who: &Who, id: &str) -> bool {
    let id = id.trim_matches('/');
    id.is_empty() || [PEOPLE_DIR, SPACES_DIR].iter().any(|d| id.eq_ignore_ascii_case(d)) || (who.on_root && id.eq_ignore_ascii_case(storage::USER_DIR))
}

const HOLDS_EVERYONES: &str = "this folder holds everyone's own folders: pick what is inside it instead";

/// A vault item's path, if `who` may open it.
fn resolve_for(st: &AppState, who: &Who, id: &str) -> ApiResult<PathBuf> {
    if !may_open(who, id) {
        return Err(ApiError(StatusCode::FORBIDDEN, not_open_reason(id).into()));
    }
    resolve_id(st, id)
}

/// Why an item the asker may not open is closed: someone's own space, or administrative
/// storage with Master off.
fn not_open_reason(id: &str) -> &'static str {
    match id.split('/').next() {
        Some(SHARED_DIR) | Some(storage::SHARED_DIR) => NOT_GRANTED,
        Some(PEOPLE_DIR) | Some(SPACES_DIR) | Some(storage::USER_DIR) => NOT_YOURS,
        _ => MASTER_OFF,
    }
}

/// Calls that reach administrative storage whatever they are given: the computer's drives
/// and folders, the cloud bucket, and where the vault lives. Each needs Master on, from
/// anyone, and with it on anyone who may have Master may make them (master.rs).
const MASTER_CALLS: [&str; 24] = [
    "/host/system-mark", "/host/drives", "/host/list", "/host/stat", "/host/search", "/host/find/text", "/host/file", "/host/play", "/host/thumb", "/host/rules",
    "/host/star", "/host/copy", "/host/mkdir", "/host/rename", "/host/move", "/host/trash", "/host/delete", "/host/upload", "/host/speedtest",
    "/storage/places", "/storage/place", "/storage/layout", "/storage/root", "/storage/root/forget",
];

/// File-changing calls running now (`changes_files`): a move of the storage root starts only
/// when none is, so nothing lands in the old root after it was copied.
static CHANGING: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);

/// What a change answers while the storage root moves.
pub(crate) const MOVING: &str = "everyone's files are being moved to their new place: changes wait until the move is done";

/// Counts one file-changing call for as long as it runs.
pub(crate) struct Changing;

impl Changing {
    pub(crate) fn start() -> Self {
        CHANGING.fetch_add(1, std::sync::atomic::Ordering::SeqCst);
        Changing
    }
}

impl Drop for Changing {
    fn drop(&mut self) {
        CHANGING.fetch_sub(1, std::sync::atomic::Ordering::SeqCst);
    }
}

/// The calls on This computer that change what is on a drive.
const HOST_WRITES: [&str; 10] = ["/host/system-mark", "/host/rules", "/host/star", "/host/copy", "/host/mkdir", "/host/rename", "/host/move", "/host/trash", "/host/delete", "/host/upload"];

/// Whether a call changes files: a storage call that adds or changes, or one on This
/// computer that writes. What waits while the storage root moves.
fn changes_files(path: &str, need: Option<grants::Need>, method: &Method) -> bool {
    // Stopping a copy changes nothing (and is how a move is called off).
    if method == Method::GET || path == "/jobs/stop" {
        return false;
    }
    matches!(need, Some(grants::Need::Storage(mode)) if mode != grants::Mode::Read) || HOST_WRITES.contains(&path) || DOWNLOAD_WRITES.contains(&path)
}

/// Downloads that start (or carry on) writing into a folder.
const DOWNLOAD_WRITES: [&str; 4] = ["/jobs/media", "/jobs/youtube", "/downloads/start", "/downloads/act"];

fn is_master_call(path: &str) -> bool {
    MASTER_CALLS.contains(&path) || path == "/bucket" || path.starts_with("/bucket/")
}

/// Calls someone who is not an admin may be granted (grants.rs `need_of`): their own files,
/// their account, their downloads and copies, their calendar and wallet. Everything else (this
/// computer's drives, the bucket, Security, settings, the other sections) is an admin's.
fn member_may_call(path: &str) -> bool {
    matches!(grants::need_of(path), Some(grants::Need::Anyone | grants::Need::Section(_) | grants::Need::Storage(_)))
}

// ---------------------------------------------------------------------------------------
// People: accounts, signing in by name and password (see people.rs)
// ---------------------------------------------------------------------------------------

#[derive(Deserialize)]
struct SignInBody {
    name: String,
    password: String,
    #[serde(default)]
    device: String,
}

/// Signs a device in as a person, by their name and password. Needs no token: this is how
/// someone without the box token gets in. Wrong answers slow the account down (people.rs).
async fn session_signin(State(st): State<Shared>, peer: Option<Extension<ConnectInfo<SocketAddr>>>, headers: HeaderMap, Json(b): Json<SignInBody>) -> ApiResult<Json<serde_json::Value>> {
    // Over the tailnet, Tailscale is asked who the device is (tailnet.rs) before anything starts.
    let via_tailnet = peer.and_then(|Extension(ConnectInfo(peer))| tailnet::caller(peer, &headers));
    let st2 = st.clone();
    let signed = tokio::task::spawn_blocking(move || st2.people.sign_in(&b.name, &b.password))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    let (person, key) = match signed {
        Ok(p) => p,
        Err(people::SignInError::Wait(wait)) => {
            st.security.note_denied("/session/signin");
            return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, format!("too many wrong passwords: try again in {} min", wait.as_secs().div_ceil(60))));
        }
        Err(people::SignInError::Wrong) => {
            st.security.note_denied("/session/signin");
            return Err(ApiError(StatusCode::UNAUTHORIZED, "that name and password do not match".into()));
        }
    };
    let device = b.device;
    let mut tailscale_login = String::new();
    if let Some(ip) = via_tailnet {
        let admin = person.is_admin();
        match tokio::task::spawn_blocking(move || tailnet::may_sign_in(ip, admin)).await {
            Ok(Ok(login)) => tailscale_login = login,
            Ok(Err(why)) => {
                st.security.note_denied("/session/signin");
                st.global.note("signin.castle.refused", &format!("{} was refused on {}: {why}.", person.id, if device.is_empty() { "a device" } else { device.as_str() }));
                return Err(ApiError(StatusCode::FORBIDDEN, why));
            }
            Err(_) => return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Tailscale could not be asked".into())),
        }
    }
    security_call(st, move |st| {
        let started = st.sessions.start(&device, &person.id, key.as_ref())?;
        let through = if tailscale_login.is_empty() { String::new() } else { format!(", over Tailscale as {tailscale_login}") };
        st.global.note("signin.castle", &format!("{} signed in to Castle on {}{through}.", person.id, if device.is_empty() { "a device" } else { device.as_str() }));
        st.security.record("session.signin", &format!("200 by={}", person.id));
        Ok(serde_json::json!({ "session": started.secret, "id": started.view.id, "ends": started.view.ends, "person": person }))
    })
    .await
}

#[derive(Deserialize)]
struct TailnetSignInBody {
    #[serde(default)]
    device: String,
}

/// Signs the Owner's device in with nothing typed, over Tailscale (tailnet.rs, owner_device):
/// the way in when castle.dogs.red cannot be reached. Tailscale proves the device; no password.
async fn session_tailnet(State(st): State<Shared>, peer: Option<Extension<ConnectInfo<SocketAddr>>>, headers: HeaderMap, Json(b): Json<TailnetSignInBody>) -> ApiResult<Json<serde_json::Value>> {
    let Some(Extension(ConnectInfo(peer))) = peer else {
        return Err(ApiError(StatusCode::FORBIDDEN, "this works only over Tailscale".into()));
    };
    let Some(ip) = tailnet::caller(peer, &headers) else {
        st.security.note_denied("/session/tailnet");
        return Err(ApiError(StatusCode::FORBIDDEN, "this works only over Tailscale".into()));
    };
    let device: String = if b.device.trim().is_empty() { "a device".into() } else { b.device.trim().chars().take(80).collect() };
    let asked = device.clone();
    let login = match tokio::task::spawn_blocking(move || tailnet::owner_device(peer, ip)).await {
        Ok(Ok(login)) => login,
        Ok(Err(why)) => {
            st.security.note_denied("/session/tailnet");
            st.global.note("signin.castle.refused", &format!("A Tailscale sign-in on {asked} was refused: {why}."));
            return Err(ApiError(StatusCode::FORBIDDEN, why));
        }
        Err(_) => return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, "Tailscale could not be asked".into())),
    };
    security_call(st, move |st| {
        let person = st.people.get(people::OWNER).ok_or_else(|| "this box has no owner yet".to_string())?;
        let started = st.sessions.start(&device, &person.id, None)?;
        st.global.note("signin.castle", &format!("{} signed in to Castle on {device}, over Tailscale as {login}, nothing typed.", person.id));
        st.security.record("session.tailnet", &format!("200 by={}", person.id));
        Ok(serde_json::json!({ "session": started.secret, "id": started.view.id, "ends": started.view.ends, "person": person }))
    })
    .await
}

#[derive(Deserialize)]
struct RecoverBody {
    name: String,
    recovery: String,
    password: String,
}

/// A forgotten password: the person's recovery key sets a new one, and their private space
/// opens with it as before. Needs no token. Wrong keys slow the account down.
async fn people_recover(State(st): State<Shared>, Json(b): Json<RecoverBody>) -> ApiResult<Json<serde_json::Value>> {
    let st2 = st.clone();
    let done = tokio::task::spawn_blocking(move || st2.people.recover(&b.name, &b.recovery, &b.password))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    match done {
        Ok(person) => {
            st.security.record("people.recover", &format!("200 by={}", person.id));
            Ok(Json(serde_json::json!({ "ok": true })))
        }
        Err(people::SignInError::Wait(wait)) => Err(ApiError(StatusCode::TOO_MANY_REQUESTS, format!("too many wrong tries: try again in {} min", wait.as_secs().div_ceil(60)))),
        Err(people::SignInError::Wrong) => {
            st.security.note_denied("/people/recover");
            Err(ApiError(StatusCode::UNAUTHORIZED, "that name and recovery key do not match (a new password needs 8 characters)".into()))
        }
    }
}

// ---------------------------------------------------------------------------------------
// Shared spaces and share links (see spaces.rs)
// ---------------------------------------------------------------------------------------

async fn spaces_list(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<Vec<spaces::Space>> {
    Json(st.spaces.of(&who.person))
}

#[derive(Deserialize)]
struct SpaceBody {
    #[serde(default)]
    id: String,
    #[serde(default)]
    name: String,
    #[serde(default)]
    members: Vec<String>,
}

/// Anyone signed in makes a shared space and picks its members; its folder is made with it.
async fn spaces_add(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<SpaceBody>) -> ApiResult<Json<spaces::Space>> {
    // Someone the door let in reaches only what they were given (grants.rs): a space is made
    // by a person whose grants explicitly reach Spaces (never merely by being a member of an
    // existing space of the same name).
    let target = format!("{SPACES_DIR}/{}", people::slug(&b.name));
    let may_create = who.grants.as_ref().is_none_or(|g| grants::allows_for(g, &who.person, who.on_root, who.folder.as_deref(), &[], &target, grants::Mode::Change, who.door));
    if !may_create {
        return Err(ApiError(StatusCode::FORBIDDEN, NOT_GRANTED.into()));
    }
    let done = st.clone();
    let answer = security_call(st, move |st| {
        let known = |p: &str| st.people.get(p).is_some();
        let space = st.spaces.add(&b.name, &who.person, &b.members, &known)?;
        std::fs::create_dir_all(st.root.join(SPACES_DIR).join(&space.id)).map_err(|_| "its folder could not be made".to_string())?;
        Ok(space)
    })
    .await;
    homes_changed(&done);
    answer
}

/// A manager of a space changes who is in it. Anyone else is refused, in it or not, and is
/// not told whether there is such a space.
async fn spaces_members(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<SpaceBody>) -> ApiResult<Json<spaces::Space>> {
    if !st.spaces.is_manager(&b.id, &who.person) {
        return Err(ApiError(StatusCode::FORBIDDEN, "only a manager of this shared space says who is in it".into()));
    }
    let done = st.clone();
    let answer = security_call(st, move |st| {
        let known = |p: &str| st.people.get(p).is_some();
        let before = st.spaces.get(&b.id).map(|s| s.members).unwrap_or_default();
        let space = st.spaces.set_members(&b.id, &who.person, &b.members, &known)?;
        // Whoever is out of it now loses the links they had asked for to what is in it.
        for gone in before.iter().filter(|m| !space.members.contains(m)) {
            end_links_of_person(st, gone);
        }
        Ok(space)
    })
    .await;
    homes_changed(&done);
    answer
}

/// Its maker deletes a space once its folder is empty: nothing in it is lost this way.
/// Anyone else is refused before checking the folder so non-members cannot probe space names.
async fn spaces_remove(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<SpaceBody>) -> ApiResult<StatusCode> {
    let Some(space) = st.spaces.get(&b.id).filter(|s| s.made_by == who.person) else {
        return Err(ApiError(StatusCode::FORBIDDEN, "only the person who made a shared space can delete it".into()));
    };
    let done = st.clone();
    let id = space.id;
    let _ = security_call(st, move |st| {
        let dir = st.root.join(SPACES_DIR).join(&id);
        if std::fs::read_dir(&dir).is_ok_and(|mut d| d.next().is_some()) {
            return Err("empty the space first: deleting it never deletes what is in it".to_string());
        }
        st.spaces.remove(&id, &who.person)?;
        let _ = std::fs::remove_dir(&dir);
        Ok(())
    })
    .await?;
    homes_changed(&done);
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ShareBody {
    id: String,
    /// How many days the link works; 0 until it is ended.
    #[serde(default)]
    days: u64,
}

/// A link that opens one file for anyone who has it and can reach the box.
async fn share_add(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<ShareBody>) -> ApiResult<Json<serde_json::Value>> {
    // Never by link, whoever asks: what is in a shared space is for its members, and what is
    // in Lock is for the Owner (lock.rs).
    if spaces::is_space_path(&b.id) {
        return Err(ApiError(StatusCode::FORBIDDEN, "what is in a shared space is for its members: it cannot be shared by link".into()));
    }
    if lock::is_lock_path(&b.id) {
        return Err(ApiError(StatusCode::FORBIDDEN, "what is in Lock cannot be shared by link".into()));
    }
    if in_sealed_space(&who, &b.id) {
        return Err(ApiError(StatusCode::CONFLICT, "a file in your encrypted private space cannot be shared by link: the link would have to carry your key. Copy it to a shared space first.".into()));
    }
    let path = resolve_for(&st, &who, &b.id)?;
    if !std::fs::symlink_metadata(&path)?.is_file() {
        return Err(ApiError::bad("a share link opens one file"));
    }
    let id = b.id.clone();
    security_call(st, move |st| {
        let token = st.spaces.share(&id, &who.person, b.days.min(365))?;
        Ok(serde_json::json!({ "url": format!("/api/v1/share/{token}"), "token": token }))
    })
    .await
}

async fn shares_list(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<Vec<spaces::LinkView>> {
    Json(st.spaces.links_of(&who.person))
}

#[derive(Deserialize)]
struct ShareEndBody {
    hint: String,
}

async fn share_end(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<ShareEndBody>) -> ApiResult<Json<serde_json::Value>> {
    security_call(st, move |st| Ok(serde_json::json!({ "ended": st.spaces.unshare(&b.hint, &who.person)? }))).await
}

/// What a share link opens, for anyone with it. The maker must still be able to open the
/// file themselves, and it must still be a file kept as it is (never a sealed one).
async fn share_open(State(st): State<Shared>, UrlPath(token): UrlPath<String>, headers: HeaderMap) -> ApiResult<Response> {
    let (id, maker) = st.spaces.opens(&token).ok_or_else(ApiError::not_found)?;
    if spaces::is_space_path(&id) || lock::is_lock_path(&id) {
        return Err(ApiError::not_found());
    }
    let person = st.people.get(&maker).ok_or_else(ApiError::not_found)?;
    let door = door_member(&st, &person.id);
    // A link into administrative storage was made with Master on; it keeps working only
    // while its maker may still have Master, whichever device they are on now.
    // Their grants bind the link as they bind them: one taken back closes it too.
    let grants = (!person.is_admin()).then(|| st.grants.of(&person.id, door));
    if grants.as_ref().is_some_and(|g| !g.has_app(grants::STORAGE)) {
        return Err(ApiError::not_found());
    }
    let folder = folder_for(&st, &person);
    let on_root = st.files.root().is_some();
    let removed = removed_folders(&st, &person.id);
    let who = Who { admin: person.is_admin(), sealed: person.sealed, first: false, space: None, spaces: st.spaces.of(&maker).into_iter().map(|s| s.id).collect(), master: person.master, shut: None, person: person.id, grants, door, mode: grants::Mode::Read, folder, on_root, removed };
    if !may_open(&who, &id) || in_sealed_space(&who, &id) {
        return Err(ApiError::not_found());
    }
    let path = resolve_id(&st, &id).map_err(|_| ApiError::not_found())?;
    if !std::fs::symlink_metadata(&path).is_ok_and(|m| m.is_file()) || space::is_sealed_file(&path) {
        return Err(ApiError::not_found());
    }
    let mime = crate::mime_of(&path);
    // Photos, films and songs open in the browser; anything else is saved, never shown as a page.
    let shown = mime.starts_with("image/") || mime.starts_with("video/") || mime.starts_with("audio/");
    let mut res = stream::file(&path, headers.get(header::RANGE), &mime, if shown { stream::Offer::Inline } else { stream::Offer::Download }).await?;
    private_answer(res.headers_mut());
    Ok(res)
}

/// Who is asking, and everyone on the box. Someone who is not an admin gets only themselves
/// and the people they share a space with, names and roles only.
async fn people_list(State(st): State<Shared>, Extension(who): Extension<Who>) -> Json<serde_json::Value> {
    // "unlocked": this device can open the person's encrypted space.
    // Who may have Master is for the Owner to see, and for each person about themselves.
    let mut people = st.people.list();
    if who.person != people::OWNER {
        for p in people.iter_mut().filter(|p| p.id != who.person) {
            p.master = false;
        }
    }
    // Whether someone else has a password, when they joined and how their space is kept is
    // an admin's to see: everyone else gets names and roles, and not of people they share
    // nothing with: who else has an account here is not theirs to know.
    if !who.admin {
        let known: BTreeSet<String> = st.spaces.of(&who.person).into_iter().flat_map(|s| s.members).collect();
        people.retain(|p| p.id == who.person || known.contains(&p.id));
        for p in people.iter_mut().filter(|p| p.id != who.person) {
            p.has_password = false;
            p.sealed = false;
            p.first_password = false;
            p.created = 0;
        }
    }
    let mut me = st.people.get(&who.person);
    for p in people.iter_mut().filter(|p| p.id == who.person).chain(me.iter_mut()) {
        // Nothing waits on a first password for someone the door made (`who_of`).
        p.first_password = who.first;
    }
    // "door": they sign in with a Castle account at castle.dogs.red, not with a password
    // here. Said of the asker, and to an admin of everyone.
    let shown = |p: &people::Person| {
        let mut one = serde_json::json!(p);
        if who.admin || p.id == who.person {
            one["door"] = serde_json::json!(door_member(&st, &p.id));
        }
        one
    };
    Json(serde_json::json!({ "me": me.as_ref().map(shown), "unlocked": who.space.is_some(), "people": people.iter().map(shown).collect::<Vec<_>>() }))
}

async fn home_get(State(st): State<Shared>, Extension(who): Extension<Who>) -> ApiResult<Json<serde_json::Value>> {
    run_blocking(st, move |st| home_view(st, &who.person)).await
}

#[derive(Deserialize)]
struct PinBody {
    /// The link's name in their home ("Videos/movies"); with no `path`, the pin is taken away.
    #[serde(default)]
    name: String,
    #[serde(default)]
    path: String,
    /// Another name for their home's folder ("sam"); it is made when the box next starts.
    #[serde(default)]
    home: Option<String>,
}

/// A person pins a folder into their own home, or takes a pin away, or names their home.
/// Only somewhere they could open themselves (`pin_allowed`).
async fn home_pin(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PinBody>) -> ApiResult<Json<serde_json::Value>> {
    let done = st.clone();
    let answer = run_blocking(st, move |st| {
        let person = st.people.get(&who.person).ok_or_else(|| SIGNED_OUT.to_string())?;
        let _writing = st.settings.lock().map_err(|_| "the box is busy".to_string())?;
        let file = st.root.join(META_DIR).join(home::PINS_FILE);
        let mut all = home::read_pins(&file);
        let old_folder = home::folder_name(&person.id, all.get(&person.id));
        if let Some(name) = &b.home {
            let name = name.trim().to_string();
            if !(home::valid_part(&name) && layout::valid_person(&name)) {
                return Err("a home's name is lower-case letters, digits and -".into());
            }
            let taken = st.people.list().iter().any(|p| p.id != person.id && (p.id == name || home::folder_name(&p.id, all.get(&p.id)) == name));
            if taken {
                return Err("someone else's home is called that".into());
            }
            all.entry(person.id.clone()).or_default().name = Some(name);
        }
        if !b.name.is_empty() {
            if b.path.trim().is_empty() {
                if let Some(mine) = all.get_mut(&person.id) {
                    mine.links.remove(&b.name);
                }
            } else {
                if !home::valid_link_name(&b.name) {
                    return Err("a pin's name is letters, digits, - _ . with at most one folder (Videos/movies)".into());
                }
                let real = pin_allowed(st, &person, Path::new(b.path.trim()))?;
                let mut mine = all.get(&person.id).cloned().unwrap_or_default();
                mine.links.insert(b.name.clone(), real.to_string_lossy().to_string());
                // A name Castle uses, or a link inside one of Castle's, is refused before it is kept.
                let (_, refused) = home_plan(st, &person, Some(&mine));
                if let Some((_, why)) = refused.iter().find(|(n, _)| *n == b.name) {
                    return Err(format!("{} {why}", b.name));
                }
                all.insert(person.id.clone(), mine);
            }
        }
        home::write_pins(&file, &all).map_err(|e| format!("the pins could not be kept: {e}"))?;
        // A home renamed: Castle's links come out of the old folder (root makes the new one).
        let new_folder = home::folder_name(&person.id, all.get(&person.id));
        if let (Some(root), true) = (&st.home_root, new_folder != old_folder) {
            home::reconcile(&root.join(&old_folder), &person.id, &[]);
        }
        home_view(st, &person.id)
    })
    .await?;
    homes_changed(&done);
    Ok(answer)
}

// ---------------------------------------------------------------------------------------
// Master: administrative storage, off until asked for (see master.rs)
// ---------------------------------------------------------------------------------------

/// Turns Master off on every device of a person, and ends the play and download links those
/// devices asked for while it was on: nothing opened with Master outlives it.
fn end_master_of(st: &AppState, person: &str) {
    for session in st.master.disable_person(person) {
        st.theater.end_links_of(&session);
        st.downloads.end_links_of(&session);
    }
}

/// What a device is told about Master: whether its person may, whether it is on here, when
/// it turns itself off, and whether turning it on takes their password.
fn master_view(st: &AppState, caller: &Caller, who: &Who) -> serde_json::Value {
    let person = st.people.get(&who.person);
    let may = person.as_ref().is_some_and(|p| p.master);
    let until = if may { st.master.until(caller.session(), &who.person) } else { None };
    serde_json::json!({
        "may": may,
        "on": who.master,
        "until": until,
        "needsPassword": person.as_ref().is_some_and(|p| p.has_password),
        "always": person.is_some_and(|p| p.id == people::OWNER),
    })
}

#[derive(Deserialize)]
struct MasterBody {
    on: bool,
    #[serde(default)]
    password: String,
}

/// Turns Master on or off for the asking device. On: the person must be one who may (the
/// Owner, or someone the Owner allowed), on a signed-in device, and gives their own password
/// again. An Owner who has no password yet can turn it on only at a box that listens on its
/// own computer alone. Off needs nothing, and always works.
async fn master_switch(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<MasterBody>) -> ApiResult<Json<serde_json::Value>> {
    let Caller::Session(session) = caller.clone() else {
        return Err(ApiError::bad("the box token has no device to switch: send X-Castle-Master: on with each call that needs it"));
    };
    if !b.on {
        if st.master.disable(&session) {
            st.theater.end_links_of(&session);
            st.downloads.end_links_of(&session);
            st.security.record("master.off", &format!("200 by={}", who.person));
        }
        let who = Who { master: false, ..who };
        return Ok(Json(master_view(&st, &caller, &who)));
    }
    let person = st.people.get(&who.person).ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, SIGNED_OUT.into()))?;
    if !person.master {
        st.security.note_denied("/master");
        return Err(ApiError(StatusCode::FORBIDDEN, "Master is the Owner's, and theirs to allow: ask the Owner to allow it for your account".into()));
    }
    if person.has_password {
        let st2 = st.clone();
        let id = person.id.clone();
        let checked = tokio::task::spawn_blocking(move || st2.people.sign_in_as(&id, &b.password))
            .await
            .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
        match checked {
            Ok(_) => {}
            Err(people::SignInError::Wait(wait)) => {
                st.security.note_denied("/master");
                return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, format!("too many wrong passwords: try again in {} min", wait.as_secs().div_ceil(60))));
            }
            Err(people::SignInError::Wrong) => {
                st.security.note_denied("/master");
                return Err(ApiError(StatusCode::UNAUTHORIZED, "that is not your password".into()));
            }
        }
    } else if !st.loopback {
        return Err(ApiError(StatusCode::FORBIDDEN, "set a password first: Master is turned on with it".into()));
    }
    // The grant is read again after the password was checked: it may have been taken back meanwhile.
    if !st.people.get(&person.id).is_some_and(|p| p.master) {
        return Err(ApiError(StatusCode::FORBIDDEN, "Master is the Owner's, and theirs to allow: ask the Owner to allow it for your account".into()));
    }
    st.master.enable(&session, &person.id);
    let device = device_of(&st, &caller);
    st.security.record("master.on", &format!("200 by={}", person.id));
    st.global.note("master.on", &format!("{} turned Master on, on {}.", person.id, if device.is_empty() { "a device" } else { device.as_str() }));
    let who = Who { master: true, ..who };
    Ok(Json(master_view(&st, &caller, &who)))
}

#[derive(Deserialize)]
struct MasterGrantBody {
    id: String,
    on: bool,
}

/// The Owner lets a named person have Master, or takes it back. Nobody else can, whatever
/// their role or their own Master: a grant cannot be passed on, and nobody gives it to
/// themselves. Taking it back turns Master off on every device of that person at once.
async fn people_master(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<MasterGrantBody>) -> ApiResult<Json<people::Person>> {
    if who.person != people::OWNER {
        st.security.note_denied("/people/master");
        return Err(ApiError(StatusCode::FORBIDDEN, "only the Owner says who may have Master".into()));
    }
    let done = st.clone();
    let answer = security_call(st, move |st| {
        let person = st.people.set_master(&b.id, b.on)?;
        if !b.on {
            end_master_of(st, &person.id);
        }
        st.global.note(if b.on { "master.grant" } else { "master.revoke" }, &format!("The Owner {} Master for {}.", if b.on { "allowed" } else { "took back" }, person.id));
        Ok(person)
    })
    .await;
    // Their home gets, or loses, the whole drives and the public folders.
    homes_changed(&done);
    answer
}

#[derive(Deserialize)]
struct PersonAddBody {
    name: String,
    password: String,
    #[serde(default)]
    role: String,
}

/// An admin adds a person with a first password; their private folder is made with them.
async fn people_add(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PersonAddBody>) -> ApiResult<Json<serde_json::Value>> {
    if !who.admin {
        return Err(ApiError(StatusCode::FORBIDDEN, ADMINS_ONLY.into()));
    }
    let done = st.clone();
    let answer = security_call(st, move |st| {
        // Their folders are made in the root: not while it moves (counted, as a change is).
        let _changing = Changing::start();
        if st.files.is_moving() {
            return Err(MOVING.into());
        }
        let role = if b.role.is_empty() { people::MEMBER } else { b.role.as_str() };
        let person = add_person(st, &b.name, &b.password, role)?;
        Ok(serde_json::json!({ "person": person }))
    })
    .await;
    homes_changed(&done);
    answer
}

#[derive(Deserialize)]
struct PasswordBody {
    #[serde(default)]
    old: String,
    new: String,
}

/// A person changes their own password. Nobody changes someone else's: an admin who could
/// would hold the key to that person's private space.
async fn people_password(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PasswordBody>) -> ApiResult<Json<serde_json::Value>> {
    // A password here encrypts the person's own folder, and a session from castle.dogs.red
    // carries no key (sessions.rs): a member the door made would lock their files away from
    // the only way in they have. Their sign-in is their Castle account.
    if who.door && !who.admin && !who.sealed {
        return Err(ApiError(StatusCode::CONFLICT, "you sign in with your Castle account: there is no password to set here".into()));
    }
    security_call(st, move |st| {
        // A first own password makes their encrypted space: its recovery key is in this answer
        // and nowhere else, ever. It is theirs to write down.
        let recovery = fscrypt::set_password(&st.fscrypt, &st.people, &who.person, &b.old, &b.new)?;
        // Master was turned on with the old password: it is asked for again with the new one.
        end_master_of(st, &who.person);
        Ok(serde_json::json!({ "ok": true, "recovery": recovery }))
    })
    .await
}

#[derive(Deserialize)]
struct PersonRenameBody {
    id: String,
    name: String,
}

/// A person renames themselves; an admin may rename anyone. The id and folder stay.
async fn people_rename(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<PersonRenameBody>) -> ApiResult<Json<people::Person>> {
    if !who.admin && b.id != who.person {
        return Err(ApiError(StatusCode::FORBIDDEN, ADMINS_ONLY.into()));
    }
    security_call(st, move |st| st.people.rename(&b.id, &b.name)).await
}

/// An admin takes a person off the box: their devices are signed out; their folder stays,
/// still closed to everyone.
async fn people_remove(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    if !who.admin || b.id == who.person {
        return Err(ApiError(StatusCode::FORBIDDEN, "an admin removes other people, not themselves".into()));
    }
    let done = st.clone();
    let removed = b.id.clone();
    let gone = done.door.as_ref().map(|d| d.accounts_of(&removed)).unwrap_or_default();
    let answer = security_call(st, move |st| remove_person(st, &b.id)).await;
    if done.people.get(&removed).is_some() {
        // Not removed at all: nothing else changes.
        let _ = answer?;
        return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, "they could not be removed".into()));
    }
    // They are gone, even when something after that could not be saved (which is answered):
    // castle.dogs.red is told, and the homes follow.
    if let Some(door) = done.door.clone() {
        if !gone.is_empty() {
            tokio::spawn(async move {
                for cloud in gone {
                    door.tell_gone(&cloud).await;
                }
            });
        }
    }
    homes_changed(&done);
    answer.map(|_| StatusCode::NO_CONTENT)
}

/// Adds a person (people.rs) and makes their folders: in the vault, under the storage root,
/// on the owner's chosen drives and in the storage layout. Their id is never one that was
/// someone's, nor one something on the box still holds (`person_id_in_use`). When a folder
/// cannot be made they are taken off again (`remove_person`): their id stays removed, so what
/// was made for them is not handed to anyone later. The caller keeps a move of the storage
/// root out (`Changing`).
pub(crate) fn add_person(st: &AppState, name: &str, password: &str, role: &str) -> Result<people::Person, String> {
    if st.files.root().is_some() {
        root_ready(st).map_err(|e| e.1)?;
    }
    let person = st.people.add_with(name, password, role, &|id| person_id_in_use(st, id))?;
    provision_person(st, person)
}

/// `add_person` for someone the door let in (people.rs `add_door_with`).
pub(crate) fn add_door_person(st: &AppState, name: &str) -> Result<people::Person, String> {
    if st.files.root().is_some() {
        root_ready(st).map_err(|e| e.1)?;
    }
    let person = st.people.add_door_with(name, &|id| person_id_in_use(st, id))?;
    provision_person(st, person)
}

fn provision_person(st: &AppState, person: people::Person) -> Result<people::Person, String> {
    let made = (|| -> Result<(), String> {
        std::fs::create_dir_all(st.root.join(PEOPLE_DIR).join(&person.id)).map_err(|_| "their folder could not be made".to_string())?;
        home::ensure_categories(&st.root.join(PEOPLE_DIR).join(&person.id));
        // Their folder under the storage root, with its eight folders (storage.rs).
        st.files.ensure_person(&person.id, &person.name)?;
        Ok(())
    })();
    if let Err(why) = made {
        if let Err(undo) = remove_person(st, &person.id) {
            eprintln!("[castled] people: {} was added but their folders were not made ({why}), and could not be taken off again: {undo}", person.id);
        }
        return Err(why);
    }
    // Their open folder on the owner's chosen drives, ready before they first sign in.
    homes::ensure(&person.id, &people_drives(st));
    // Their vault in the storage layout, when the box has one (layout.rs).
    if let Some(layout) = &st.layout {
        for (path, why) in layout.provision_person(&person.id).problems {
            eprintln!("[castled] storage layout: {} {why}", path.display());
        }
    }
    Ok(person)
}

/// Whether something on the box still belongs to the id `id` though no one has it: their
/// private folder, a folder under the storage root, kept grants, a door member. A box that
/// removed people before removed ids were kept (people.rs) has such ids: none is given again.
pub(crate) fn person_id_in_use(st: &AppState, id: &str) -> bool {
    std::fs::symlink_metadata(st.root.join(PEOPLE_DIR).join(id)).is_ok()
        || door::passed_over(st, id, core_folders::owner_folder().as_deref())
        || st.files.folder_of(id).is_some()
        || st.grants.kept(id).is_some()
        || st.door.as_ref().is_some_and(|d| d.lets_in(id))
}

/// Takes a person off the box. Their id is kept as removed before anything else (people.rs),
/// so whatever below fails, it is never given to anyone again. Then everything that let them
/// in ends, and their folder under the storage root is no one's; every step is tried, and the
/// first that failed is answered.
pub(crate) fn remove_person(st: &AppState, id: &str) -> Result<(), String> {
    st.people.remove(id)?;
    let mut failed: Option<String> = None;
    let mut note = |done: Result<(), String>| {
        if let Err(why) = done {
            eprintln!("[castled] people: removing {id}: {why}");
            failed.get_or_insert(why);
        }
    };
    end_master_of(st, id);
    match st.sessions.end_person(id) {
        Ok(ended) => ended.iter().for_each(|gone| st.end_links_of(gone)),
        Err(why) => note(Err(why)),
    }
    if let Some(door) = &st.door {
        note(door.forget_local(id).map(|_| ()));
        door.prune_approved(st);
    }
    note(st.spaces.unshare_all_of(id));
    note(st.spaces.remove_member_everywhere(id).map(|_| ()));
    note(st.grants.remove(id));
    note(st.files.retire(id));
    failed.map_or(Ok(()), |why| Err(format!("{id} was removed, but cleanup was incomplete: {why}")))
}

/// Keeps as removed every id a box that removed people before ids were kept left behind:
/// a `People/<id>` folder, a folder under the storage root, a door member nobody has
/// (people.rs `retire_leftovers`). Run at start, before those are cleared away.
pub(crate) fn retire_leftover_people(st: &AppState) {
    let mut ids: Vec<String> = std::fs::read_dir(st.root.join(PEOPLE_DIR)).map(|dir| dir.flatten().filter_map(|e| e.file_name().to_str().map(str::to_string)).collect()).unwrap_or_default();
    // storage.rs keeps each person's folder by id in `storage.json`.
    ids.extend(st.files.assigned_people());
    if let Some(door) = &st.door {
        ids.extend(door.locals());
    }
    match st.people.retire_leftovers(ids) {
        Ok(kept) if !kept.is_empty() => println!("[castled] people: kept as removed, never given again: {}", kept.join(", ")),
        Ok(_) => {}
        Err(why) => eprintln!("[castled] people: {why}"),
    }
}

#[derive(Deserialize)]
struct SessionStartBody {
    #[serde(default)]
    device: String,
}

/// Signs a device in: the box token is traded for a session of the device's own, which is
/// all the device keeps. Only the box token can do this; a session cannot make another.
async fn session_start(State(st): State<Shared>, Extension(caller): Extension<Caller>, Json(b): Json<SessionStartBody>) -> ApiResult<Json<serde_json::Value>> {
    if !matches!(caller, Caller::Owner) {
        return Err(ApiError(StatusCode::FORBIDDEN, "only the box token can sign a device in".into()));
    }
    security_call(st, move |st| {
        let started = st.sessions.start(&b.device, people::OWNER, None)?;
        Ok(serde_json::json!({ "session": started.secret, "id": started.view.id, "ends": started.view.ends }))
    })
    .await
}

/// The session the asking device is using; the app asks to make sure it is still signed in.
async fn session_get(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>) -> ApiResult<Json<serde_json::Value>> {
    let master = master_view(&st, &caller, &who);
    match caller {
        Caller::Owner => Ok(Json(serde_json::json!({ "owner": true, "master": master }))),
        Caller::Session(id) => {
            let view = st.sessions.get(&id).ok_or_else(|| ApiError(StatusCode::UNAUTHORIZED, SIGNED_OUT.into()))?;
            Ok(Json(serde_json::json!({ "owner": false, "session": view, "master": master })))
        }
    }
}

/// `GET /me`: who is signed in on this device and what they may reach, so the app leaves out
/// what is not granted. The door answers the same at its own `/api/v1/me` (door.rs).
async fn me(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>) -> Json<serde_json::Value> {
    Json(me_answer(&st, &who, caller.session()))
}

/// The shared spaces `who` may open, as `/me` lists them: `{ id: "Spaces/<id>", name }`.
fn spaces_shown(st: &AppState, who: &Who) -> Vec<serde_json::Value> {
    member_spaces(st, who)
        .into_iter()
        .map(|id| {
            let name = st.spaces.get(name_of(&id)).map(|s| s.name).unwrap_or_else(|| name_of(&id).to_string());
            serde_json::json!({ "id": id, "name": name })
        })
        .collect()
}

/// `{ person: { id, name }, admin, door, grants, apps, castle, spaces }`. `grants` is null for an
/// admin at home (nothing binds them); `apps` lists the apps behind the door this person is
/// granted (door/apps.rs).
fn me_answer(st: &AppState, who: &Who, session: &str) -> serde_json::Value {
    let name = st.people.get(&who.person).map(|p| p.name).unwrap_or_default();
    serde_json::json!({
        "person": { "id": who.person, "name": name },
        "admin": who.admin,
        "door": who.door,
        "grants": who.grants,
        "apps": door::apps::granted(st, who, session),
        "castle": st.door.as_ref().map(|d| d.config.name.clone()),
        // The shared spaces they are in, with or without a storage root: someone held to their
        // grants has each as a place of its own in Storage (app lib/grants.js storagePlaces).
        "spaces": spaces_shown(st, who),
        // With a storage root (storage.rs): the person's own folder and the shared folder, by
        // their ids. Null on a box without one: files are in the vault, as before.
        "files": who.folder.as_ref().map(|folder| serde_json::json!({
            "home": format!("{}/{folder}", storage::USER_DIR),
            "shared": storage::SHARED_DIR,
            "private": format!("{PEOPLE_DIR}/{}", who.person),
            "hidden": st.files.hidden_of(&who.person),
            // The shared spaces they are in, each a row of its own beside My Drive: the top
            // lists only the person's folders and Shared.
            "spaces": spaces_shown(st, who),
        })),
    })
}

/// `GET /people/<id>/grants`: what binds a person (the door's default when they came in
/// through it and nothing was set, else the home default), and whether it was set.
async fn grants_get(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>) -> ApiResult<Json<serde_json::Value>> {
    if !who.admin {
        return Err(ApiError(StatusCode::FORBIDDEN, ADMINS_ONLY.into()));
    }
    let person = st.people.get(&id).ok_or_else(ApiError::not_found)?;
    let door = door_member(&st, &person.id);
    Ok(Json(serde_json::json!({
        "person": person.id,
        "admin": person.is_admin(),
        "door": door,
        "set": st.grants.kept(&person.id).is_some(),
        "grants": st.grants.of(&person.id, door),
    })))
}

/// `PUT /people/<id>/grants`: sets what a person may reach. Widening takes effect on their
/// next call; narrowing or removing any grant ends their door sessions and every link any of
/// their devices asked for, immediately.
async fn grants_put(State(st): State<Shared>, Extension(who): Extension<Who>, UrlPath(id): UrlPath<String>, Json(b): Json<grants::Grants>) -> ApiResult<Json<serde_json::Value>> {
    if !who.admin {
        return Err(ApiError(StatusCode::FORBIDDEN, ADMINS_ONLY.into()));
    }
    let person = st.people.get(&id).ok_or_else(ApiError::not_found)?;
    let grants = b.cleaned().map_err(|e| ApiError::bad(&e))?;
    let old = st.grants.of(&person.id, door_member(&st, &person.id));
    st.grants.set(&person.id, grants.clone()).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if grants::narrowed(&old, &grants) {
        end_narrowed(&st, &person.id);
    }
    st.global.note("people.grants", &format!("what {} may reach was changed by {}", person.id, who.person));
    Ok(Json(serde_json::json!({ "person": person.id, "set": true, "grants": grants })))
}

/// `person` may reach less than before: their door sessions end, and so does every play,
/// download and screen link any of their sessions asked for. A device signed in with a password
/// at home stays signed in; its next call is checked against the new grants.
pub(crate) fn end_narrowed(st: &AppState, person: &str) {
    for session in st.sessions.end_person_door(person).unwrap_or_default() {
        st.end_links_of(&session);
    }
    end_links_of_person(st, person);
    if let Some(door) = &st.door {
        door.prune_approved(st);
    }
}

/// Ends every link `person`'s signed-in devices asked for; the devices stay signed in.
fn end_links_of_person(st: &AppState, person: &str) {
    for session in st.sessions.ids_of(person) {
        st.end_links_of(&session);
    }
}

/// Signs the asking device out. Its session opens nothing from now on, and neither do the
/// play links it asked for. The browser is told to drop what it kept from the box.
async fn session_end(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> ApiResult<Response> {
    if let Caller::Session(id) = caller {
        let _ = security_call(st, move |st| {
            st.sessions.end(&id)?;
            st.master.disable(&id);
            st.end_links_of(&id);
            Ok(())
        })
        .await?;
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(HeaderName::from_static("clear-site-data"), HeaderValue::from_static("\"cache\""));
    Ok(res)
}

async fn sessions_list(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Vec<sessions::SessionView>>> {
    Ok(Json(st.sessions.list(caller.kept())))
}

#[derive(Deserialize)]
struct SessionsEndBody {
    /// One device to sign out.
    #[serde(default)]
    id: String,
    /// Every device but the one asking.
    #[serde(default)]
    others: bool,
}

/// Signs out one device, or every device but the one asking.
async fn sessions_end(State(st): State<Shared>, Extension(caller): Extension<Caller>, Json(b): Json<SessionsEndBody>) -> ApiResult<Json<serde_json::Value>> {
    security_call(st, move |st| {
        let gone = if b.others {
            st.sessions.end_all_but(caller.kept())?
        } else if !b.id.is_empty() && st.sessions.end(&b.id)? {
            vec![b.id.clone()]
        } else {
            Vec::new()
        };
        for id in &gone {
            st.master.disable(id);
            st.end_links_of(id);
        }
        Ok(serde_json::json!({ "ended": gone.len() }))
    })
    .await
}

async fn security_audits() -> ApiResult<Json<security::AuditList>> {
    tokio::task::spawn_blocking(security::audit_list)
        .await
        .map(Json)
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))
}

async fn security_audit_run(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<security::AuditReport>> {
    security_call(st, move |_| security::run_audit(&b.id)).await
}

// ---------------------------------------------------------------------------------------
// Sites: websites served from folders in the vault (see sites.rs)
// ---------------------------------------------------------------------------------------

async fn sites_call<T, F>(st: Shared, action: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> sites::SitesResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map_err(|msg| ApiError::conflict(&msg))
}

async fn sites_list(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    let list = sites_call(st, |st| Ok(st.sites.list())).await?;
    Ok(Json(serde_json::json!({ "sites": list })))
}

/// Adds or changes a site, then starts it (or stops it, when it is off).
async fn sites_save(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<sites::SaveBody>) -> ApiResult<Json<sites::SiteView>> {
    // A folder site publishes files from the vault: naming the folder takes Master, like
    // opening it would.
    if b.app.is_none() && !who.master {
        return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
    }
    let site = sites_call(st.clone(), move |st| st.sites.save(b)).await?;
    st.sites.restart(&site.id).await;
    let site = st.sites.site(&site.id).ok_or_else(ApiError::not_found)?;
    Ok(Json(st.sites.view(site)))
}

async fn sites_delete(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    sites_call(st, move |st| st.sites.delete(&b.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn sites_requests(State(st): State<Shared>, Query(q): Query<IdBody>) -> ApiResult<Json<serde_json::Value>> {
    let hits = sites_call(st, move |st| st.sites.requests(&q.id)).await?;
    Ok(Json(serde_json::json!({ "requests": hits })))
}

// ---------------------------------------------------------------------------------------
// Presence: radar nodes on the walls (see presence.rs)
// ---------------------------------------------------------------------------------------

async fn presence_call<T, F>(st: Shared, action: F) -> ApiResult<Json<T>>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> presence::PresenceResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
        .map_err(|msg| ApiError::conflict(&msg))
}

async fn presence_overview(State(st): State<Shared>) -> ApiResult<Json<presence::Overview>> {
    presence_call(st, |st| st.presence.overview()).await
}

/// A new node. Its key is in this answer and nowhere else, ever.
async fn presence_node_add(State(st): State<Shared>, Json(b): Json<presence::AddBody>) -> ApiResult<Json<presence::Added>> {
    presence_call(st, move |st| st.presence.add(b)).await
}

async fn presence_node_update(State(st): State<Shared>, Json(b): Json<presence::UpdateBody>) -> ApiResult<Json<presence::NodeView>> {
    presence_call(st, move |st| st.presence.update(b)).await
}

async fn presence_node_remove(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    let _ = presence_call(st, move |st| st.presence.remove(&b.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn presence_node_rekey(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<serde_json::Value>> {
    presence_call(st, move |st| st.presence.rekey(&b.id).map(|key| serde_json::json!({ "key": key }))).await
}

/// What a node sees, sent several times a second. Needs the node's own key
/// (Authorization: Node <key>), never the box token. Readings are not written to the
/// activity record, which they would fill.
async fn presence_report(State(st): State<Shared>, headers: HeaderMap, body: axum::body::Bytes) -> ApiResult<StatusCode> {
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Node "))
        .unwrap_or("")
        .trim();
    // The key is checked before the body is read, so a stranger learns nothing from it.
    let report = |b: &[u8]| serde_json::from_slice::<presence::Report>(b).map_err(|_| "that is not a presence report".to_string());
    match st.presence.report_with(key, || report(&body)) {
        Ok(()) => Ok(StatusCode::NO_CONTENT),
        Err(presence::Refused::Key) => {
            st.security.note_denied("/presence/report");
            Err(ApiError(StatusCode::UNAUTHORIZED, "this node needs its own key".into()))
        }
        Err(presence::Refused::TooSoon) => Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many reports; slow down".into())),
        Err(presence::Refused::Bad(msg)) => Err(ApiError::bad(&msg)),
    }
}

// ---------------------------------------------------------------------------------------
// Machines: what was installed and changed on the box and the PCs that report to it
// (see watch.rs)
// ---------------------------------------------------------------------------------------

async fn watch_call<T, F>(st: Shared, action: F) -> ApiResult<Json<T>>
where
    T: Send + 'static,
    F: FnOnce(&AppState) -> watch::WatchResult<T> + Send + 'static,
{
    tokio::task::spawn_blocking(move || action(&st))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
        .map(Json)
        .map_err(|msg| ApiError::conflict(&msg))
}

async fn watch_overview(State(st): State<Shared>) -> ApiResult<Json<watch::Overview>> {
    watch_call(st, |st| st.watch.overview()).await
}

async fn watch_events(State(st): State<Shared>, Query(f): Query<watch::Filter>) -> ApiResult<Json<watch::Page>> {
    watch_call(st, move |st| st.watch.events(&f)).await
}

/// The matching events as one CSV or JSONL file (at most the newest 1000 of them).
async fn watch_export(State(st): State<Shared>, Query(mut f): Query<watch::Filter>) -> ApiResult<Response> {
    f.limit = Some(1000);
    f.before.clear();
    let format = if f.format == "jsonl" { "jsonl" } else { "csv" };
    let Json(page) = watch_call(st, move |st| st.watch.events(&f)).await?;
    let (text, kind) = watch::export(&page, format);
    let name = format!("castle-machines-{}.{format}", chrono::Local::now().format("%Y%m%d-%H%M"));
    Ok(([(header::CONTENT_TYPE, kind.to_string()), (header::CONTENT_DISPOSITION, format!("attachment; filename=\"{name}\""))], text).into_response())
}

/// The box looks at itself now rather than at its next turn. Answers at once.
async fn watch_check(State(st): State<Shared>) -> ApiResult<Json<serde_json::Value>> {
    if let Some(reason) = watch::unavailable() {
        return Err(ApiError::conflict(reason));
    }
    if !st.watch.is_looking() {
        std::thread::spawn(move || {
            if let Err(msg) = st.watch.look_at_box() {
                eprintln!("[castled] machines: {msg}");
            }
        });
    }
    Ok(Json(serde_json::json!({ "looking": true })))
}

async fn watch_verify(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<watch::Verdict>> {
    watch_call(st, move |st| st.watch.verify(&b.id)).await
}

#[derive(Deserialize)]
struct WatchAddBody {
    name: String,
}

/// A machine to watch. Its key is in this answer and nowhere else, ever.
async fn watch_machine_add(State(st): State<Shared>, Json(b): Json<WatchAddBody>) -> ApiResult<Json<watch::Added>> {
    watch_call(st, move |st| st.watch.add(&b.name)).await
}

async fn watch_machine_remove(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<StatusCode> {
    let _ = watch_call(st, move |st| st.watch.remove(&b.id)).await?;
    Ok(StatusCode::NO_CONTENT)
}

async fn watch_machine_rekey(State(st): State<Shared>, Json(b): Json<IdBody>) -> ApiResult<Json<serde_json::Value>> {
    watch_call(st, move |st| st.watch.rekey(&b.id).map(|key| serde_json::json!({ "key": key }))).await
}

/// What another machine's look saw. Needs that machine's own key (Authorization: Machine
/// <key>), never the box token, and the key is checked before the body is read. Reports
/// are not written to the activity record, which they would fill.
async fn watch_report(State(st): State<Shared>, headers: HeaderMap, body: axum::body::Bytes) -> ApiResult<Json<watch::Taken>> {
    let key = headers
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Machine "))
        .unwrap_or("")
        .trim()
        .to_string();
    let keeper = st.clone();
    let answer = tokio::task::spawn_blocking(move || keeper.watch.report(&key, &body))
        .await
        .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    match answer {
        Ok(taken) => Ok(Json(taken)),
        Err(watch::Refused::Key) => {
            st.security.note_denied("/watch/report");
            Err(ApiError(StatusCode::UNAUTHORIZED, "this machine needs its own key".into()))
        }
        Err(watch::Refused::TooSoon) => Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "too many reports; slow down".into())),
        Err(watch::Refused::Bad(msg)) => Err(ApiError::bad(&msg)),
    }
}

// ---------------------------------------------------------------------------------------
// Auth, and the record of what each call did
// ---------------------------------------------------------------------------------------

/// What a call acted on, taken from its query string or the named fields of its JSON body.
fn recorded_detail(query: Option<&str>, body: &[u8]) -> String {
    let mut parts: Vec<String> = Vec::new();
    if let Some(query) = query.filter(|q| !q.is_empty()) {
        parts.push(query.to_string());
    }
    if let Ok(serde_json::Value::Object(fields)) = serde_json::from_slice(body) {
        for key in RECORDED_FIELDS {
            if let Some(serde_json::Value::String(value)) = fields.get(key) {
                parts.push(format!("{key}={value}"));
            }
        }
    }
    parts.join(" ")
}

/// What the activity record keeps of a call. Taps and typing on a docked phone keep only
/// their kind ("text, 8 characters"): a password typed on the phone passes through.
fn recorded_for(path: &str, admin: bool, query: Option<&str>, body: &[u8]) -> String {
    if path == "/docked/input" {
        docked::recorded(body)
    } else if path == "/clones/input" {
        clones::recorded_input(body)
    } else if path == "/docked/tasks/save" {
        docked::tasks::recorded(body)
    } else if path == "/door/page" {
        // The castle's page, cover picture and all, is the Owner's to keep, not the record's.
        String::new()
    } else if backups::is_private_call(path, query, body) {
        // A backup job is its starter's alone: what it carried (names, places) is not the record's.
        String::new()
    } else if admin {
        recorded_detail(query, body)
    } else {
        String::new()
    }
}

/// The person behind a caller: the owner for the box token, a session's person otherwise.
///
/// `asked` is whether a box-token call asked for Master with its header; a session's Master
/// is the switch that session turned on. Either way the person must be one who may have it,
/// read from the people file now, so a grant taken back closes it on the very next call.
fn who_of(st: &AppState, caller: &Caller, space: Option<space::Key>, asked: bool) -> Option<Who> {
    let (id, door) = match caller {
        Caller::Owner => (people::OWNER.to_string(), false),
        Caller::Session(session) => st.sessions.get(session).map(|s| (s.person, s.door))?,
    };
    let person = st.people.get(&id)?;
    let spaces = st.spaces.of(&person.id).into_iter().map(|s| s.id).collect();
    // The Owner has full access everywhere, always (owner's decision, 2026-12-09): no switch.
    let master = person.id == people::OWNER
        || person.master
        && match caller {
            Caller::Owner => asked,
            Caller::Session(session) => st.master.until(session, &person.id).is_some(),
        };
    // Their folder's key goes into the kernel with the first call of a device that carries
    // what opens their space, and stays while one is signed in (fscrypt.rs).
    let shut = match (caller, &space) {
        (Caller::Session(session), Some(key)) => st.fscrypt.hold(&person.id, key, || st.sessions.alive_id(session)).err(),
        _ => None,
    };
    // The same powers wherever the call comes from: an admin is an admin on castle.dogs.red
    // too, and everyone else is bound by their grants (owner's decision, 2026-12-09). Which
    // router a session opens is still decided by where it started (`checked_call`, door.rs).
    let _ = door;
    let admin = person.is_admin();
    let door = door_member(st, &person.id);
    let grants = (!admin).then(|| st.grants.of(&person.id, door));
    // A member the door made signs in with their Castle account and was never given a
    // password here (older boxes made a random one nobody knows): nothing of theirs waits
    // on choosing one.
    let first = person.first_password && !(door && !admin);
    let folder = folder_for(st, &person);
    let on_root = st.files.root().is_some();
    let removed = removed_folders(st, &person.id);
    Some(Who { admin, sealed: person.sealed, first, space, spaces, master, shut, person: person.id, grants, door, mode: grants::Mode::Read, folder, on_root, removed })
}

/// The removed people's folders `person` opens: all of them for the Owner while a storage
/// root is set, none for anyone else (`Who::removed`).
fn removed_folders(st: &AppState, person: &str) -> Vec<String> {
    if person == people::OWNER && st.files.root().is_some() { st.files.retired() } else { Vec::new() }
}

/// `person`'s folder under the storage root, made the first time it is asked for; None
/// while no root is set.
fn folder_for(st: &AppState, person: &people::Person) -> Option<String> {
    st.files.root()?;
    st.files.folder_of(&person.id).or_else(|| st.files.ensure_person(&person.id, &person.name).ok().flatten())
}

/// Whether the public door let this person in (door.json): their grants then default to the
/// door's.
fn door_member(st: &AppState, person: &str) -> bool {
    st.door.as_ref().is_some_and(|d| d.lets_in(person))
}

/// Whether `who` may make a call that needs `need` (grants.rs `need_of`), and, for a storage
/// call, sets the mode its vault paths are checked in. Administrative storage needs Master on
/// whoever asks; anything else is an admin's, or granted.
fn needs_met(who: &mut Who, need: Option<grants::Need>) -> ApiResult<()> {
    use grants::Need;
    let granted_app = |who: &Who, app: &str| who.admin || who.grants.as_ref().is_some_and(|g| g.has_app(app));
    let ok = match need {
        Some(Need::Master) => {
            if !who.admin || !who.master {
                return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
            }
            granted_app(who, grants::STORAGE)
        }
        Some(Need::Anyone) => true,
        Some(Need::Section(app)) => granted_app(who, app),
        Some(Need::Storage(mode)) => {
            who.mode = mode;
            granted_app(who, grants::STORAGE)
        }
        Some(Need::Admin) | None => who.admin,
    };
    if ok {
        Ok(())
    } else if who.admin || who.grants.is_none() || matches!(need, Some(Need::Admin) | None) {
        Err(ApiError(StatusCode::FORBIDDEN, ADMINS_ONLY.into()))
    } else {
        Err(ApiError(StatusCode::FORBIDDEN, NOT_GRANTED.into()))
    }
}

/// What the box says to a device whose session has ended, or that never had one.
const SIGNED_OUT: &str = "signed out: connect to this box again";

/// Lets a request through when it carries the box token or a session that is still good,
/// and marks every answer as one no cache may keep (see `private_answer`).
async fn require_token(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let mut res = checked_call(st, req, next).await;
    private_answer(res.headers_mut());
    res
}

/// What the box answers with is for the device that asked, now. Neither the browser's cache
/// nor anything between keeps it, so after signing out Back finds nothing stored to show.
fn private_answer(headers: &mut HeaderMap) {
    headers.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    headers.insert(header::PRAGMA, HeaderValue::from_static("no-cache"));
}

/// Every box answer that does not say how long it may be kept is kept nowhere, so no cache
/// between a device and the box can hand one person's answer to another (security gate 10).
/// Pictures and media that set their own `private, max-age` keep it: a shared cache may
/// never keep a private answer either.
async fn api_private(req: Request, next: Next) -> Response {
    let mut res = next.run(req).await;
    if !res.headers().contains_key(header::CACHE_CONTROL) {
        private_answer(res.headers_mut());
    }
    res
}

/// Whether `given` is the box token. Constant-time (security gate 14): the answer takes as
/// long however much of a guess was right, so its timing cannot spell the token out.
fn is_box_token(token: &str, given: &str) -> bool {
    !given.is_empty() && bool::from(given.as_bytes().ct_eq(token.as_bytes()))
}

/// The box token, or a session the box still knows. The session is checked here, on the
/// box, on every request: nothing a device keeps or changes can sign it back in.
fn caller_of(st: &AppState, given: &str) -> Option<(Caller, Option<space::Key>)> {
    let owner = st.token.read().is_ok_and(|token| is_box_token(&token, given));
    if owner { Some((Caller::Owner, None)) } else { st.sessions.check(given).map(|(id, _, key)| (Caller::Session(id), key)) }
}

async fn checked_call(st: Shared, req: Request, next: Next) -> Response {
    let given = req
        .headers()
        .get(header::AUTHORIZATION)
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.strip_prefix("Bearer "))
        .unwrap_or("")
        .to_string();
    let path = req.uri().path().trim_start_matches("/api/v1").to_string();
    let Some((caller, space_key)) = caller_of(&st, &given) else {
        st.security.note_denied(&path);
        return ApiError(StatusCode::UNAUTHORIZED, SIGNED_OUT.into()).into_response();
    };
    let asked = req.headers().get(master::HEADER).and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("on"));
    let Some(who) = who_of(&st, &caller, space_key, asked) else {
        // The account behind the session is gone.
        return ApiError(StatusCode::UNAUTHORIZED, SIGNED_OUT.into()).into_response();
    };
    // A session started at the public door opens the door's router alone (door.rs).
    if let Caller::Session(session) = &caller {
        if st.sessions.get(session).is_some_and(|s| s.door) {
            st.security.note_denied(&path);
            return ApiError(StatusCode::UNAUTHORIZED, SIGNED_OUT.into()).into_response();
        }
    }
    let via = if matches!(caller, Caller::Owner) { "token" } else { "session" };
    run_checked(st, caller, who, path, via, req, next).await
}

/// What both routers do once they know who is calling: one map says what each call needs
/// (grants.rs; a call it does not know is an admin's), then the call runs and, unless it only
/// reads, is recorded. `path` is the call's path under `/api/v1`; `via` names how the caller
/// came in, for the access log.
/// Calls that change what the box may touch on its own computer (setup.rs, door/pair.rs).
const LOCAL_ONLY_CALLS: [&str; 3] = ["/setup", "/door/pair", "/door/pair/forget"];

pub(crate) async fn run_checked(st: Shared, caller: Caller, mut who: Who, path: String, via: &'static str, mut req: Request, next: Next) -> Response {
    if let Some(note) = req.extensions().get::<access::Note>() {
        let device = st.sessions.get(caller.session()).map(|s| s.device).unwrap_or_default();
        note.set(via, caller.session(), &device, &who.person, !who.admin);
    }
    // What Castle may touch, and making this computer a castle, change only at the computer
    // itself (the desktop app, or a shell on it): never from castle.dogs.red or the tailnet.
    if req.method() != Method::GET && LOCAL_ONLY_CALLS.contains(&path.as_str()) {
        let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
        // Anything a proxy brought (a tunnel, Tailscale) says where it came from: not here.
        let proxied = req.headers().contains_key("x-forwarded-for") || tailnet::caller(peer.unwrap_or(SocketAddr::from(([0, 0, 0, 0], 0))), req.headers()).is_some();
        let here = peer.is_some_and(|p| p.ip().is_loopback()) && !proxied;
        if via == "door" || !here {
            return ApiError(StatusCode::FORBIDDEN, "Only on the computer itself, in the Castle app.".into()).into_response();
        }
    }
    if let Some(why) = st.setup.refuses(&path) {
        return ApiError(StatusCode::FORBIDDEN, why.into()).into_response();
    }
    // As the Windows service: nothing that runs scripts or reaches phones (service_paths.rs).
    if let Some(why) = service_paths::off_as_service(&path, service_paths::as_service()) {
        return ApiError(StatusCode::CONFLICT, why.into()).into_response();
    }
    // The Stable and the docked phones are there, but not here: the worker of the person signed
    // in to Windows answers for them (stable_proxy.rs), once this call has passed every check.
    let worker = if stable_proxy::takes(&path) { stable_proxy::place(&st) } else { None };
    let need = if via == "door" { grants::door_need_of(&path).or_else(|| grants::need_of(&path)) } else { grants::need_of(&path) };
    if let Err(refused) = needs_met(&mut who, need) {
        return refused.into_response();
    }
    if worker.is_some() && !who.admin {
        return ApiError(StatusCode::FORBIDDEN, ADMINS_ONLY.into()).into_response();
    }
    // While everyone's files are copied to a new storage root, nothing in them changes: a
    // change made in the old root after it was copied would be lost at the switch.
    // Counted before the check: a move that begins between the two still waits for it.
    // Held until the answer is made (an upload's whole body included).
    let changing = changes_files(&path, need, req.method());
    let _changing = changing.then(Changing::start);
    if changing && (st.files.is_moving() || (DOWNLOAD_WRITES.contains(&path.as_str()) && st.files.pending_carry().is_some())) {
        return ApiError::conflict(MOVING).into_response();
    }
    let by = if who.person == people::OWNER { String::new() } else { format!(" by={}", who.person) };
    let admin = who.admin;
    req.extensions_mut().insert(caller);
    req.extensions_mut().insert(who);
    // Reads are not recorded, nor re-checking the record, nor a link test's filler.
    // Nor what is typed into the box's terminal or screen: a password passes through it.
    // Nor the buttons of a game played on the castle: many a second, and only buttons.
    // Nor each piece of an upload in pieces: its start is recorded (parts.rs).
    // Nor anything of Lock's: a passphrase is in its body, and an upload is not read here.
    // Nor that a person chose who sees their transfers.
    if req.method() == Method::GET || path == "/security/verify" || path == "/link/up" || path == "/host/relay/in" || path == arcade_stream::INPUT || parts::is_piece(&path) || lock::is_lock_path(&path) || path == "/transfers/private" {
        return match worker {
            Some(place) => stable_proxy::forward(&st, place, &path, req).await,
            None => next.run(req).await,
        };
    }

    let action = path.trim_start_matches('/').replace('/', ".");
    let query = req.uri().query().map(str::to_string);
    // An upload's body is the file itself and is streamed, not read here.
    // A wallet call's body (card numbers, passwords) is never read here nor recorded: only
    // that the call happened, and its status.
    let quiet = wallet::is_wallet(&path);
    let (req, body) = if quiet || STREAMED_BODIES.contains(&path.as_str()) {
        (req, Vec::new())
    } else {
        let (parts, body) = req.into_parts();
        let Ok(bytes) = axum::body::to_bytes(body, MAX_RECORDED_BODY).await else {
            return ApiError(StatusCode::PAYLOAD_TOO_LARGE, "request too large".into()).into_response();
        };
        let copy = bytes.to_vec();
        (Request::from_parts(parts, Body::from(bytes)), copy)
    };
    let response = match worker {
        Some(place) => stable_proxy::forward(&st, place, &path, req).await,
        None => next.run(req).await,
    };
    // A member's calls are recorded without what they touched: names in someone's private
    // space are not for the admin's record.
    // A wallet call is recorded as having happened, never with what it carried.
    let what = if quiet { String::new() } else { recorded_for(&path, admin, query.as_deref(), &body) };
    let detail = format!("{} {}{by}", response.status().as_u16(), what);
    let recorder = st.clone();
    let _ = tokio::task::spawn_blocking(move || recorder.security.record(&action, detail.trim())).await;
    response
}

/// What the browser is told about every page and answer the box serves: load code only
/// from the box itself, never show Castle inside another site's frame, and send no
/// address of this page to anyone.
const CONTENT_POLICY: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline';     img-src 'self' blob: data:; media-src 'self' blob:; font-src 'self' data:; connect-src 'self';     object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

/// The content policy, plus the one thing it lets in from elsewhere: DOGS AI's app, shown in
/// the AI section from its own server on this computer (or on the box, over the network).
fn content_policy(listen: SocketAddr) -> HeaderValue {
    let mut frames = String::from("'self' http://127.0.0.1:* http://localhost:*");
    if !listen.ip().is_loopback() && !listen.ip().is_unspecified() {
        frames.push_str(&format!(" http://{}:*", listen.ip()));
    } else if listen.ip().is_unspecified() {
        frames.push_str(" http:");
    }
    HeaderValue::from_str(&format!("{CONTENT_POLICY}; frame-src {frames}")).unwrap_or_else(|_| HeaderValue::from_static(CONTENT_POLICY))
}

/// Runs on every request, before anything else.
///
/// A box that listens only on this computer answers only to this computer's names. Without
/// that, a web page elsewhere could point a name of its own at 127.0.0.1 and have the
/// browser talk to the box as if it were that page's own server (DNS rebinding).
async fn harden(State(st): State<Shared>, req: Request, next: Next) -> Response {
    // A script run reports from inside its machine, which knows the box as host.docker.internal
    // or 10.0.2.2. That one route is let through: it answers only to a run's own secret and
    // gives a page nothing to read, so rebinding a name to it gains nothing.
    if st.loopback && req.uri().path() != CLONES_REPORT_PATH {
        let host = req.headers().get(header::HOST).and_then(|v| v.to_str().ok()).unwrap_or("");
        if !answers_to(host, &st.names) {
            return ApiError(StatusCode::FORBIDDEN, "this box answers only to this computer".into()).into_response();
        }
    }
    // An app behind the door keeps its own Content-Security-Policy when it sends one.
    let app = st.door.as_ref().is_some_and(|d| req.uri().path().starts_with(&format!("/{}/apps/", d.config.name)));
    let mut res = next.run(req).await;
    let headers = res.headers_mut();
    if !app || !headers.contains_key(header::CONTENT_SECURITY_POLICY) {
        headers.insert(header::CONTENT_SECURITY_POLICY, st.policy.clone());
    }
    headers.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    headers.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    // The app's page itself is never kept either: a page restored from a cache could show
    // what was on screen before its device signed out.
    let page = headers.get(header::CONTENT_TYPE).and_then(|v| v.to_str().ok()).is_some_and(|t| t.starts_with("text/html"));
    if page {
        private_answer(headers);
    }
    res
}

/// "a.example, B.example:443" -> ["a.example", "b.example"]: names only, lower case.
fn parse_names(list: &str) -> Vec<String> {
    list.split(',').map(|n| strip_port(n.trim()).to_ascii_lowercase()).filter(|n| !n.is_empty()).collect()
}

fn strip_port(host: &str) -> &str {
    match host.rsplit_once(':') {
        Some((name, port)) if !port.is_empty() && port.bytes().all(|b| b.is_ascii_digit()) => name,
        _ => host,
    }
}

/// Whether a box that listens on this computer only answers a request sent to `host` (a
/// Host header, with or without a port): this computer's own names, plus the ones it was
/// told a tunnel publishes it at. Those must be names nobody else can point at 127.0.0.1.
fn answers_to(host: &str, names: &[String]) -> bool {
    let name = strip_port(host);
    matches!(name, "127.0.0.1" | "localhost" | "[::1]") || names.iter().any(|n| n.eq_ignore_ascii_case(name))
}

fn write_token(root: &Path, token: &str) -> std::io::Result<()> {
    let path = root.join(META_DIR).join("token");
    let tmp = root.join(META_DIR).join("tmp").join(format!("token-{}", random_hex(8)));
    std::fs::create_dir_all(root.join(META_DIR).join("tmp"))?;
    std::fs::write(&tmp, token)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600))?;
    }
    std::fs::rename(tmp, path)
}

/// The startup line about the box token: the link (or the bare token) when `show`, else only
/// where the token file is, so a log never holds the token.
fn token_line(addr: &str, web: bool, show: bool, token: &str, file: &Path) -> String {
    match (show, web) {
        (true, true) => format!("open:  http://{addr}/#connect={token}"),
        (true, false) => format!("token: {token}   (paste into the Castle app's Connect screen)"),
        (false, _) => format!("token: in {} (not printed: this output may be kept in a log)", file.display().to_string().trim_start_matches(r"\\?\")),
    }
}

/// The box token: made once, kept in the vault's private folder, reused on every start.
fn load_or_create_token(root: &Path) -> std::io::Result<String> {
    let path = root.join(META_DIR).join("token");
    if let Ok(existing) = std::fs::read_to_string(&path) {
        let existing = existing.trim().to_string();
        if existing.len() >= 32 {
            return Ok(existing);
        }
    }
    let token = random_hex(32);
    write_token(root, &token)?;
    Ok(token)
}

// ---------------------------------------------------------------------------------------
// Startup
// ---------------------------------------------------------------------------------------

struct Config {
    data: PathBuf,
    bind: String,
    web: Option<PathBuf>,
    clonewars: Option<PathBuf>,
    arcade: Option<PathBuf>,
    /// Let Storage open the rest of this computer even when the box can be reached from
    /// other machines. It always can when the box listens on this computer only.
    host_files: bool,
    /// Names besides this computer's own that requests may arrive under: the address a
    /// tunnel such as `tailscale serve` publishes the box at.
    names: Vec<String>,
    /// Where the Steam cache listens for Steam clients in the home, and where it keeps games.
    steam_cache: Option<String>,
    steam_cache_dir: Option<PathBuf>,
    /// Where the DNS server that sends Steam to the cache listens.
    dns: Option<String>,
    places: Option<PathBuf>,
    state: Option<PathBuf>,
    /// The file that gives folders their types (see rules.rs).
    folder_types: Option<PathBuf>,
    /// The top of the storage layout (/castle) and of what the box keeps for itself
    /// (/var/lib/castle); see layout.rs. Without --layout nothing of it is made or used.
    layout: Option<PathBuf>,
    var: Option<PathBuf>,
    /// Where people's homes of links are (home.rs), e.g. /home.
    homes: Option<PathBuf>,
    /// The storage root for a first start (storage.rs): once one is kept in the vault
    /// (Settings > Storage), that one wins.
    files: Option<PathBuf>,
}

/// Whether a castled answers on `bind` now (an address it listens on everywhere is asked
/// on this computer).
fn daemon_answers(bind: &str) -> bool {
    use std::net::ToSocketAddrs;
    let Ok(addrs) = bind.to_socket_addrs() else { return false };
    addrs.into_iter().any(|mut addr| {
        if addr.ip().is_unspecified() {
            addr.set_ip(if addr.is_ipv4() { std::net::Ipv4Addr::LOCALHOST.into() } else { std::net::Ipv6Addr::LOCALHOST.into() });
        }
        std::net::TcpStream::connect_timeout(&addr, std::time::Duration::from_secs(1)).is_ok()
    })
}

fn usage() -> ! {
    eprintln!(
        "castled -- the Castle box daemon\n\n\
         usage: castled [--data DIR] [--bind ADDR:PORT] [--web DIR] [--clonewars DIR] [--arcade DIR] [--host-files]\n                [--steam-cache ADDR:PORT] [--steam-cache-dir DIR] [--dns ADDR:PORT]\n                [--places DIR --state DIR] [--folder-types FILE] [--layout DIR [--var DIR]]\n       castled layout [--castle DIR] [--var DIR] [--opt DIR] [--data VAULT] [--person ID]... [--check]: makes the\n                storage layout's folders (or with --check says what is missing); never moves or deletes\n       castled owner-password [the same --data, --bind, --places, --state]: the Owner's first password,\n                one line on stdin, set at the box without the token in hand\n       castled storage migrate-old [--data VAULT] [--files ROOT] [--apply]: once, after a storage root is set, moves\n                what the old vault's My Drive holds into the storage root: Shared into shared/, the rest
                into the Owner's folder; removes only what holds no data; carries stars (a dry run without
                --apply, which runs only while castled is stopped)\n       castled --stable-worker --token-file FILE --clonewars DIR --data DIR [--port N]: the Automation Stable of a\n                castle that runs as the Windows service, as the person signed in (the Castle app starts it)\n\n\
         --data  the vault directory            (default {DEFAULT_DATA_DIR}, or CASTLE_DATA_DIR)\n\
         --bind  address to listen on           (default {DEFAULT_BIND}, or CASTLE_BIND)\n\
         --web   built Castle app to serve at / (optional, or CASTLE_WEB_DIR)
         --clonewars  Castle's clonewars folder, to run automations (optional, or CASTLE_CLONEWARS_DIR)
         --arcade     a games folder (Consoles/ + Roms/) to show in Arcade (optional, or CASTLE_ARCADE_DIR)
         --host-files let Storage open the whole computer even when other machines can reach the box (or CASTLE_HOST_FILES=1)
         --steam-cache      where the Steam cache listens, e.g. 0.0.0.0:80 (or CASTLE_STEAM_CACHE)
         --steam-cache-dir  where it keeps games (default: the vault's private folder, or CASTLE_STEAM_CACHE_DIR)
         --dns              run a DNS server that sends Steam to the cache, e.g. 0.0.0.0:53 (or CASTLE_DNS)
         --places           a folder whose subfolders the vault may be moved to from the app (or CASTLE_PLACES)
         --state            a folder outside the vault where that choice is kept (or CASTLE_STATE_DIR)
         --names            other names the box answers to, comma separated: the address a tunnel publishes it at (or CASTLE_NAMES)
         --folder-types     a file saying which folders are sealed, add only or open; without it all are open (or CASTLE_FOLDER_TYPES)
         --layout           the top of the storage layout, e.g. /castle: its folders are made, sites live in its sites folder (or CASTLE_LAYOUT_ROOT)
         --var              what the box keeps for itself in that layout (default /var/lib/castle, or CASTLE_VAR_DIR)
         --files            the storage root for a first start: people's folders (user/<name>) and shared/ live there;
                            Castle's own state stays in the vault. After that Settings > Storage keeps it (or CASTLE_FILES_DIR)"
    );
    std::process::exit(2)
}

/// Picks the vault: one chosen from the app (Settings > Storage) wins over the one named at
/// start. Gives back the places to choose from, and the chosen one's name when it is missing.
fn chosen_vault(cfg: &mut Config) -> Result<(Option<places::Places>, Option<String>), String> {
    let places = match (cfg.places.take(), cfg.state.take()) {
        (Some(places), Some(state)) => Some(places::Places { places, state, default: cfg.data.clone() }),
        (None, None) => None,
        _ => return Err("--places and --state go together".into()),
    };
    let mut missing_place = None;
    if let Some(places) = &places {
        (cfg.data, missing_place) = places.at_start();
    }
    Ok((places, missing_place))
}

fn config(args: impl Iterator<Item = String>) -> Config {
    let mut cfg = Config {
        data: std::env::var("CASTLE_DATA_DIR").unwrap_or_else(|_| DEFAULT_DATA_DIR.into()).into(),
        bind: std::env::var("CASTLE_BIND").unwrap_or_else(|_| DEFAULT_BIND.into()),
        web: std::env::var("CASTLE_WEB_DIR").ok().map(PathBuf::from),
        clonewars: std::env::var("CASTLE_CLONEWARS_DIR").ok().map(PathBuf::from),
        arcade: std::env::var("CASTLE_ARCADE_DIR").ok().map(PathBuf::from),
        host_files: std::env::var("CASTLE_HOST_FILES").is_ok_and(|v| v == "1"),
        names: std::env::var("CASTLE_NAMES").map(|v| parse_names(&v)).unwrap_or_default(),
        steam_cache: std::env::var("CASTLE_STEAM_CACHE").ok(),
        steam_cache_dir: std::env::var("CASTLE_STEAM_CACHE_DIR").ok().map(PathBuf::from),
        dns: std::env::var("CASTLE_DNS").ok(),
        places: std::env::var("CASTLE_PLACES").ok().map(PathBuf::from),
        state: std::env::var("CASTLE_STATE_DIR").ok().map(PathBuf::from),
        folder_types: std::env::var("CASTLE_FOLDER_TYPES").ok().map(PathBuf::from),
        layout: std::env::var("CASTLE_LAYOUT_ROOT").ok().filter(|v| !v.is_empty()).map(PathBuf::from),
        var: std::env::var("CASTLE_VAR_DIR").ok().filter(|v| !v.is_empty()).map(PathBuf::from),
        homes: std::env::var("CASTLE_HOMES").ok().filter(|v| !v.is_empty()).map(PathBuf::from),
        files: std::env::var(storage::ENV).ok().filter(|v| !v.is_empty()).map(PathBuf::from),
    };
    let mut args = args;
    while let Some(flag) = args.next() {
        if flag == "--host-files" {
            cfg.host_files = true;
            continue;
        }
        let Some(value) = args.next() else { usage() };
        match flag.as_str() {
            "--data" => cfg.data = value.into(),
            "--bind" => cfg.bind = value,
            "--web" => cfg.web = Some(value.into()),
            "--clonewars" => cfg.clonewars = Some(value.into()),
            "--arcade" => cfg.arcade = Some(value.into()),
            "--steam-cache" => cfg.steam_cache = Some(value),
            "--steam-cache-dir" => cfg.steam_cache_dir = Some(value.into()),
            "--dns" => cfg.dns = Some(value),
            "--places" => cfg.places = Some(value.into()),
            "--state" => cfg.state = Some(value.into()),
            "--names" => cfg.names = parse_names(&value),
            "--folder-types" => cfg.folder_types = Some(value.into()),
            "--layout" => cfg.layout = Some(value.into()),
            "--var" => cfg.var = Some(value.into()),
            "--homes" => cfg.homes = Some(value.into()),
            "--files" => cfg.files = Some(value.into()),
            _ => usage(),
        }
    }
    cfg
}

/// Every call of the private router, with its path written down, so a test can walk them all
/// and find any that grants.rs does not map.
pub(crate) struct Calls {
    router: Router<Shared>,
    paths: Vec<&'static str>,
}

impl Calls {
    pub(crate) fn new() -> Self {
        Self { router: Router::new(), paths: Vec::new() }
    }

    pub(crate) fn route(mut self, path: &'static str, method: axum::routing::MethodRouter<Shared>) -> Self {
        self.paths.push(path);
        self.router = self.router.route(path, method);
        self
    }

    pub(crate) fn merge(mut self, other: Calls) -> Self {
        self.paths.extend(other.paths);
        self.router = self.router.merge(other.router);
        self
    }

    #[cfg(test)]
    pub(crate) fn paths(&self) -> &[&'static str] {
        &self.paths
    }
}

/// The private router's calls (under /api/v1), before the sign-in check. The public door
/// serves the very same calls (door.rs `router`).
pub(crate) fn calls(state: &Shared) -> Calls {
    Calls::new()
        .route("/list", get(list))
        .route("/tree", get(tree))
        .route("/starred", get(starred))
        .route("/find/text", get(find_text))
        .route("/stat", get(stat))
        .route("/stats", get(stats))
        .route("/file", get(file))
        .route("/mkdir", post(mkdir))
        .route("/rename", post(rename))
        .route("/move", post(move_item))
        .route("/star", post(star))
        .route("/rules", get(folder_rule))
        .route("/copy", post(copy_items))
        .route("/jobs", get(jobs_list))
        .route("/jobs/youtube", post(youtube::start))
        .route("/jobs/media", post(youtube::start))
        .route("/jobs/media/preview", post(youtube::preview))
        .route("/jobs/stop", post(jobs_stop))
        .route("/trash", post(trash))
        .route("/restore", post(restore))
        .route("/delete", post(delete))
        .route("/host/drives", get(host_drives))
        .route("/host/list", get(host_list))
        .route("/host/stat", get(host_stat))
        .route("/host/search", get(host_search))
        .route("/host/find/text", get(host_find_text))
        .route("/host/file", get(host_file))
        .route("/host/play", get(host_play))
        .route("/play", get(play_file))
        .route("/host/thumb", get(host_thumb))
        .route("/thumb", get(thumb_file))
        .route("/host/rules", get(host_rule))
        .route("/host/system-mark", post(host_system_mark))
        .route("/host/star", post(host_star))
        .route("/host/copy", post(host_copy))
        .route("/host/mkdir", post(host_mkdir))
        .route("/host/rename", post(host_rename))
        .route("/host/move", post(host_move))
        .route("/host/trash", post(host_trash))
        .route("/host/delete", post(host_delete))
        .route("/host/speedtest", post(host_speedtest))
        .route("/host/inventory", get(host_inventory))
        .route("/host/inventory/report", get(host_inventory_report))
        .route("/host/console", get(host_console))
        .route("/host/activity", get(activity::snapshot))
        .route("/host/activity/writers", get(activity::writers))
        .route("/host/updates", get(host_updates_overview))
        .route("/host/updates/check", post(host_updates_check))
        .route("/host/updates/apply", post(host_updates_apply))
        .route("/host/updates/policy", post(host_updates_policy))
        .route("/host/updates/changelog", get(host_updates_changelog))
        .route("/host/terminal/open", post(host_terminal_open))
        .route("/host/screen/open", post(host_screen_open))
        .route("/host/torrents/open", post(host_torrents_open))
        .route("/host/relay/out", get(host_relay_out))
        .route("/host/relay/in", post(host_relay_in).layer(DefaultBodyLimit::max(relay::MAX_INPUT)))
        .route("/host/relay/close", post(host_relay_close))
        .route("/theater", get(theater_overview))
        .route("/theater/library/add", post(theater_library_add))
        .route("/theater/library/update", post(theater_library_update))
        .route("/theater/library/remove", post(theater_library_remove))
        .route("/theater/scan", post(theater_scan))
        .route("/theater/items", get(theater_items))
        .route("/theater/cards", get(theater_cards))
        .route("/theater/search", get(theater_search))
        .route("/theater/download", post(theater_download))
        .route("/theater/details", get(theater_details))
        .route("/theater/art", get(theater_art))
        .route("/theater/edit", post(theater_edit))
        .route("/theater/play", post(theater_play))
        .route("/theater/subtitles", post(theater_subtitles))
        .route("/contacts", get(contacts_list))
        .route("/contacts/save", post(contacts_save))
        .route("/contacts/delete", post(contacts_delete))
        .route("/contacts/export", get(contacts_export))
        .route("/contacts/duplicates", get(contacts_duplicates))
        .route("/contacts/merge", post(contacts_merge))
        .route("/contacts/history", get(contacts_history))
        .route("/contacts/restore", post(contacts_restore))
        .route("/contacts/photo", get(contacts_photo).put(contacts_photo_set).layer(DefaultBodyLimit::max(contacts::MAX_PHOTO + 1024)))
        .route("/contacts/import", put(contacts_import).layer(DefaultBodyLimit::max(CONTACTS_UPLOAD_MAX)))
        .route("/calendar", get(calendar_between))
        .route("/calendar/events", get(calendar_events))
        .route("/calendar/upcoming", get(calendar_upcoming))
        .route("/calendar/save", post(calendar_save))
        .route("/calendar/delete", post(calendar_delete))
        .route("/calendar/skip", post(calendar_skip))
        .route("/calendar/export", get(calendar_export))
        .route("/calendar/import", put(calendar_import).layer(DefaultBodyLimit::max(CALENDAR_UPLOAD_MAX)))
        .route("/comms", get(comms_overview))
        .route("/comms/thread", get(comms_thread))
        .route("/comms/search", get(comms_search))
        .route("/comms/delete", post(comms_delete))
        .route("/comms/file", get(comms_file))
        .route("/comms/import", put(comms_import).layer(DefaultBodyLimit::disable()))
        .route("/links", get(links_list))
        .route("/links/item", get(links_item))
        .route("/links/picture", get(links_picture))
        .route("/links/add", post(links_add))
        .route("/links/refresh", post(links_refresh))
        .route("/links/update", post(links_update))
        .route("/links/delete", post(links_delete))
        .route("/steam", get(steam_overview))
        .route("/steam/art", get(steam_art))
        .route("/steam/search", get(steam_search))
        .route("/steam/local", get(steam_local))
        .route("/steam/keep", post(steam_keep))
        .route("/steam/purge", post(steam_purge))
        .route("/steam/refresh", post(steam_refresh))
        .route("/steam/enable", post(steam_enable))
        .route("/steam/dns/enable", post(steam_dns_enable))
        .route("/ai", get(ai_status))
        .route("/ai/start", post(ai_start))
        .route("/ai/stop", post(ai_stop))
        .route("/phoenix", get(phoenix_status))
        .route("/phoenix/devices", get(phoenix_devices))
        .route("/phoenix/clean", get(phoenix_scan).post(phoenix_clean))
        .route("/phoenix/setup", get(phoenix_setup).put(phoenix_setup_save))
        .route("/phoenix/choco", get(phoenix_choco))
        .route("/phoenix/script", post(phoenix_script))
        .route("/phoenix/answerfile", post(phoenix_answer_file))
        .route("/docked", get(docked_list))
        .route("/docked/screen", get(docked_screen))
        .route("/docked/words", get(docked_words))
        .route("/docked/input", post(docked_input))
        .route("/docked/dark", post(docked_dark))
        .route("/docked/tasks", get(docked_tasks))
        .route("/docked/tasks/save", post(docked_tasks_save))
        .route("/docked/tasks/start", post(docked_tasks_start))
        .route("/docked/tasks/stop", post(docked_tasks_stop))
        .route("/deployments", get(deployments::list).with_state(state.deployments.clone()))
        .route("/deployments/item", get(deployments::item).with_state(state.deployments.clone()))
        .route("/deployments/catalog", get(deployments::catalog))
        .route("/deployments/save", post(deployments::save).with_state(state.deployments.clone()))
        .route("/deployments/delete", post(deployments::delete).with_state(state.deployments.clone()))
        .route("/deployments/start", post(deployments::start).with_state(state.deployments.clone()))
        .route("/deployments/runs", get(deployments::runs).with_state(state.deployments.clone()))
        .route("/deployments/run", get(deployments::run).with_state(state.deployments.clone()))
        .route("/deployments/step", post(deployments::step).with_state(state.deployments.clone()))
        .route("/deployments/stop", post(deployments::stop).with_state(state.deployments.clone()))
        .route("/clones", get(clones_list))
        .route("/clones/enable", post(clones_enable))
        .route("/clones/screen", get(clones_screen))
        .route("/clones/live", post(clones_live))
        .route("/clones/input", post(clones_input))
        .route("/clones/host", get(clones_host))
        .route("/clones/host/recheck", post(clones_host_recheck))
        .route("/clones/script/check", post(clones_script_check))
        .route("/clones/results", get(clones_results))
        .route("/clones/results/shot", get(clones_result_shot))
        .route("/clones/results/page", get(clones_result_page))
        .route("/arcade/enable", post(arcade_enable))
        .route("/clones/automation/save", post(clones_automation_save))
        .route("/clones/automation/delete", post(clones_automation_delete))
        .route("/clones/results/clear", post(clones_results_clear))
        .route("/clones/bot/save", post(clones_bot_save))
        .route("/clones/bot/delete", post(clones_bot_delete))
        .route("/clones/machines", get(clones_machines))
        .route("/clones/machine/start", post(clones_machine_start))
        .route("/clones/machine/stop", post(clones_machine_stop))
        .route("/clones/machine/delete", post(clones_machine_delete))
        .route("/clones/start", post(clones_start))
        .route("/clones/stop", post(clones_stop))
        .route("/clones/stop-all", post(clones_stop_all))
        .route("/arcade", get(arcade_systems))
        .route("/arcade/games", get(arcade_games))
        .route("/arcade/art", get(arcade_art))
        .route("/arcade/art/fetch", get(arcade_art_status).post(arcade_art_fetch))
        .route("/arcade/about", get(arcade_about))
        .route("/arcade/play", post(arcade_play))
        .route("/arcade/saves", get(saves_list))
        .route("/arcade/saves/record", post(saves_record))
        .route("/arcade/saves/history", get(saves_history))
        .route("/arcade/saves/restore", post(saves_restore))
        .merge(arcade_here::routes())
        .merge(arcade_stream::routes())
        .route("/bucket", get(bucket_status))
        .route("/bucket/connect", post(bucket_connect))
        .route("/bucket/disconnect", post(bucket_disconnect))
        .route("/bucket/usage", get(bucket_usage))
        .route("/bucket/list", get(bucket_list))
        .route("/bucket/stat", get(bucket_stat))
        .route("/bucket/file", get(bucket_file))
        .route("/bucket/mkdir", post(bucket_mkdir))
        .route("/bucket/rename", post(bucket_rename))
        .route("/bucket/move", post(bucket_move))
        .route("/bucket/delete", post(bucket_delete))
        .route("/bucket/write", put(bucket_write).layer(DefaultBodyLimit::max(bucket::MAX_WRITE_BYTES)))
        .route("/network", get(network_reading))
        .route("/network/speedtest", post(network_speedtest))
        .route("/network/provider", get(network_provider))
        .route("/settings", get(settings_get).put(settings_put))
        .route("/storage/places", get(storage_places))
        .route("/storage/place", post(storage_place))
        .route("/storage/layout", get(storage_layout))
        .route("/storage/root", get(storage_root).post(storage_root_set))
        .route("/storage/root/forget", post(storage_root_forget))
        .route("/me/folders", post(me_folders))
        .route("/me/notices", get(notices_get).put(notices_put))
        .route("/box", get(box_info))
        .route("/box/stop", post(box_stop))
        .route("/system", get(system_vitals))
        .route("/specs", get(specs))
        .route("/security", get(security_overview))
        .route("/security/log", get(security_log))
        .route("/security/verify", post(security_verify))
        .route("/security/token/rotate", post(security_rotate))
        .route("/session", get(session_get))
        .route("/session/start", post(session_start))
        .route("/session/end", post(session_end))
        .route("/sessions", get(sessions_list))
        .route("/sessions/end", post(sessions_end))
        .route("/people", get(people_list))
        .route("/people/add", post(people_add))
        // The public door (door.rs): invites and join requests, kept at castle.dogs.red.
        .route("/door", get(door::status))
        .route("/door/devices", get(door::devices::list).post(door::devices::decide))
        .route("/door/devices/enroll", post(door::devices::enroll))
        .route("/door/invites", post(door::invite))
        .route("/door/invites/edit", post(door::invite_edit))
        .route("/door/invites/revoke", post(door::revoke))
        .route("/door/decide", post(door::decide))
        .route("/door/page", get(door::page_get).put(door::page_put).layer(DefaultBodyLimit::max(door::page::MAX_REQUEST)))
        .route("/door/link", post(door::link))
        .route("/door/pair", get(door::pair::status).post(door::pair::begin))
        .route("/door/pair/forget", post(door::pair::forget))
        .route("/setup", get(setup::get).put(setup::put))
        .route("/updates", get(release::status))
        .route("/door/apps", get(door::apps_status))
        .route("/door/apps/decide", post(door::apps_decide))
        .route("/people/{id}/grants", get(grants_get).put(grants_put))
        .route("/me", get(me))
        .route("/people/password", post(people_password))
        .route("/people/rename", post(people_rename))
        .route("/people/remove", post(people_remove))
        .route("/people/master", post(people_master))
        .route("/master", post(master_switch))
        .route("/home", get(home_get))
        .route("/home/pin", post(home_pin))
        .route("/spaces", get(spaces_list))
        .route("/spaces/add", post(spaces_add))
        .route("/spaces/members", post(spaces_members))
        .route("/spaces/remove", post(spaces_remove))
        .route("/share", post(share_add))
        .route("/shares", get(shares_list))
        .route("/share/end", post(share_end))
        .route("/download", post(download_link))
        .route("/download-progress", post(download_progress))
        .route("/convert", post(convert_start))
        .route("/convert/look", post(convert::look))
        .route("/convert/start", post(convert::start))
        .route("/convert/replace", post(convert::replace))
        .route("/changes", get(changes_overview))
        .route("/changes/check", post(changes_check))
        .route("/link/down", get(link_down))
        .route("/link/up", post(link_up).layer(DefaultBodyLimit::disable()))
        .route("/security/audits", get(security_audits))
        .route("/security/audits/run", post(security_audit_run))
        .route("/security/access", get(access::list).with_state(state.access.clone()))
        .route("/security/access/summary", get(access::summary).with_state(state.access.clone()))
        .route("/security/access/export", get(access::export).with_state(state.access.clone()))
        .route("/security/access/verify", post(access::verify).with_state(state.access.clone()))
        .route("/security/logins", get(access::logins))
        .route("/security/global", get(global_list))
        .route("/security/global/verify", post(global_verify))
        .route("/security/lockdown", get(lockdown_status).post(lockdown_set))
        .route("/security/global/session", get(global_session))
        .route("/alerts", get(alerts_stream))
        .route("/downloads", get(downloads_overview))
        .route("/transfers", get(transfers_view))
        .route("/transfers/private", post(transfers_private))
        .route("/my-activity", get(my_activity_feed))
        .route("/transfers/verify", get(transfers_verify))
        .route("/downloads/stream", get(downloads_stream))
        .route("/downloads/look", post(downloads_look))
        .route("/downloads/check", post(downloads_check))
        .route("/downloads/start", post(downloads_start))
        .route("/downloads/act", post(downloads_act))
        .route("/downloads/speedtest", post(downloads_speedtest))
        .route("/mullvad", get(mullvad_status).post(mullvad_ask))
        .route("/torrents", get(torrents_overview))
        .route("/torrents/notices", get(torrents_notices))
        .route("/torrents/add", post(torrents_add).layer(DefaultBodyLimit::max(8 * 1024 * 1024)))
        .route("/torrents/act", post(torrents_act))
        .route("/torrents/trackers", get(torrents_trackers))
        .route("/torrents/settings", get(torrents_settings).post(torrents_settings_save))
        .route("/torrents/raise", post(torrents_raise))
        .route("/addons", get(addons_list))
        .route("/addons/install", post(addons_install))
        .route("/later", get(later_list))
        .route("/later/add", post(later_add))
        .route("/later/edit", post(later_edit))
        .route("/presence", get(presence_overview))
        .route("/presence/node/add", post(presence_node_add))
        .route("/presence/node/update", post(presence_node_update))
        .route("/presence/node/remove", post(presence_node_remove))
        .route("/presence/node/rekey", post(presence_node_rekey))
        .route("/watch", get(watch_overview))
        .route("/watch/events", get(watch_events))
        .route("/watch/export", get(watch_export))
        .route("/watch/check", post(watch_check))
        .route("/watch/verify", post(watch_verify))
        .route("/watch/machine/add", post(watch_machine_add))
        .route("/watch/machine/remove", post(watch_machine_remove))
        .route("/watch/machine/rekey", post(watch_machine_rekey))
        .route("/sites", get(sites_list))
        .route("/sites/save", post(sites_save))
        .route("/sites/delete", post(sites_delete))
        .route("/sites/requests", get(sites_requests))
        .merge(wallet::routes())
        .merge(lock::routes(&state.lock))
        // Uploads are streamed straight to disk, so the usual in-memory body cap is lifted
        // for this one route only.
        .route("/upload", put(upload).layer(DefaultBodyLimit::disable()))
        .route("/host/upload", put(host_upload).layer(DefaultBodyLimit::disable()))
        .route("/bucket/upload", put(bucket_upload).layer(DefaultBodyLimit::disable()))
        // A file of any size in pieces, each under what Cloudflare takes in one request.
        .route(parts::START, post(parts::start))
        .route(parts::PIECE, get(parts::status).put(parts::piece).layer(DefaultBodyLimit::disable()))
        // Backup jobs (backups.rs): each its starter's alone.
        .route("/backups", get(backups::list))
        .route("/backups/fits", post(backups::fits))
        .route("/backups/new", post(backups::new))
        .route("/backups/adopt", post(backups::adopt))
        .route("/backups/sample", post(backups::measure_sample).layer(DefaultBodyLimit::max(sample::SAMPLE_MAX as usize + 1024)))
        .route("/backups/{id}", get(backups::one))
        .route("/backups/{id}/step", post(backups::step))
        .route("/backups/{id}/file", post(backups::file))
        .route("/backups/{id}/verify", post(backups::verify))
        .route("/backups/{id}/cancel", post(backups::cancel))
}

fn router(state: Shared, web: Option<PathBuf>) -> Router {
    let calls = calls(&state).router;
    // The MCP door (mcp.rs) answers each tool with one of the calls above, through the same
    // sign-in check, so an AI holds exactly the rights of the person who signed it in.
    let tools = calls.clone().route_layer(middleware::from_fn_with_state(state.clone(), require_token)).with_state(state.clone());
    let mcp_door = move |Extension(who): Extension<Who>, headers: HeaderMap, body: axum::body::Bytes| {
        let tools = tools.clone();
        async move { mcp::handle(tools, &headers, &body, &APP_ORIGINS, who.admin).await }
    };
    let protected = calls
        .route(mcp::PATH, post(mcp_door).layer(DefaultBodyLimit::max(mcp::MAX_REQUEST)))
        .route_layer(middleware::from_fn_with_state(state.clone(), require_token));

    // Play links carry their own permission (see theater.rs), so a video player can use them.
    // Presence nodes report with their own key, which opens nothing else (see presence.rs).
    // Watched machines report with their own key, which opens nothing else (see watch.rs).
    // Script runs report with their run's own secret, which opens nothing else (see clones.rs).
    let api = Router::new()
        .route("/hello", get(hello))
        .route("/presence/report", post(presence_report).layer(DefaultBodyLimit::max(presence::MAX_REPORT_BYTES)))
        .route("/watch/report", post(watch_report).layer(DefaultBodyLimit::max(watch::MAX_REPORT_BYTES)))
        .route("/clones/report", post(clones_report).layer(DefaultBodyLimit::max(CLONES_REPORT_MAX)))
        .route("/download/{ticket}", get(download_get))
        .route("/session/signin", post(session_signin))
        .route("/session/tailnet", post(session_tailnet))
        .route("/people/recover", post(people_recover))
        .route("/share/{token}", get(share_open))
        .merge(lock::open_routes(&state.lock))
        .merge(
            Router::new()
                .route("/media/{ticket}", get(media))
                .route("/media/{ticket}/sub/{n}", get(media_subtitle))
                .route("/media/{ticket}/captions", get(media_captions))
                .route_layer(middleware::from_fn_with_state(state.clone(), media_guard)),
        )
        .merge(protected);

    let cors = CorsLayer::new()
        .allow_origin(APP_ORIGINS.map(HeaderValue::from_static))
        .allow_methods([Method::GET, Method::POST, Method::PUT])
        .allow_headers([header::AUTHORIZATION, header::CONTENT_TYPE, header::RANGE, axum::http::HeaderName::from_static("idempotency-key")])
        .expose_headers([header::CONTENT_RANGE, header::ACCEPT_RANGES, header::CONTENT_LENGTH, axum::http::HeaderName::from_static(arcade_here::PIECE_HASH)]);

    let mut app = Router::new().nest("/api/v1", api.layer(middleware::from_fn(api_private)));
    // The apps behind the door, at this same address over Tailscale: for the Owner's own
    // devices when castle.dogs.red is down (door/apps.rs, tailnet_proxy).
    if let Some(name) = state.door.as_ref().map(|d| d.config.name.clone()).filter(|n| !n.is_empty()) {
        app = app
            .route(&format!("/{name}/apps/{{app}}"), axum::routing::any(door::apps::bare))
            .route(&format!("/{name}/apps/{{app}}/"), axum::routing::any(door::apps::tailnet_proxy))
            .route(&format!("/{name}/apps/{{app}}/{{*rest}}"), axum::routing::any(door::apps::tailnet_proxy));
    }
    let app = match web {
        Some(dir) => {
            let index = dir.join("index.html");
            app.fallback_service(ServeDir::new(dir).fallback(ServeFile::new(index)))
        }
        None => app,
    };
    // The access log sits outside harden, so it sees every answer, refusals included.
    let access = middleware::from_fn_with_state(state.access.clone(), access::watch);
    app.layer(middleware::from_fn_with_state(state.clone(), harden)).layer(access).layer(cors).with_state(state)
}

#[tokio::main]
async fn main() -> Result<(), Box<dyn std::error::Error>> {
    // First of all: the kernel never writes this process's memory to a core dump, whatever
    // collects crashes on this computer (fscrypt.rs, `no_core_dumps`). Keys live in it.
    let core_dumps_off = fscrypt::no_core_dumps();
    if let Err(why) = &core_dumps_off {
        eprintln!("[castled] {why}");
    }
    // `castled console`: the terminal's other end, run by systemd as root once per
    // connection (see console.rs). Nothing else of the daemon starts.
    if std::env::args().nth(1).as_deref() == Some("console") {
        std::process::exit(console::serve());
    }

    // `castled arcade`: one game played on this computer, run by systemd as an account of its
    // own once per connection (see arcade_stream/stage.rs). Nothing else of the daemon starts.
    if std::env::args().nth(1).as_deref() == Some("arcade") {
        std::process::exit(arcade_stream::stage());
    }

    // `castled activity`: which programs are using the disks, run by systemd as root once per
    // connection (see writers.rs). It answers one report and exits.
    if std::env::args().nth(1).as_deref() == Some("activity") {
        std::process::exit(writers::serve());
    }
    // `castled watch-report --box <address>`: another computer's Castle app sends what this
    // computer installed and changed to the box that watches it (see watch.rs), then exits.
    if std::env::args().nth(1).as_deref() == Some("watch-report") {
        // Its own thread: the blocking HTTP client may not run inside the async runtime.
        let sent = std::thread::spawn(|| watch::report_command(std::env::args().skip(2))).join();
        if let Err(msg) = sent.unwrap_or_else(|_| Err("the report stopped unexpectedly".into())) {
            eprintln!("castled watch-report: {msg}");
            std::process::exit(1);
        }
        return Ok(());
    }
    // `castled backup-analyze` / `castled backup-send --state <file>`: the Castle desktop app
    // looks at a folder on this device and backs it up to a box (see backup_send.rs), then exits.
    for (word, command) in [("backup-analyze", backup_send::analyze_command as fn(std::iter::Skip<std::env::Args>) -> Result<(), String>), ("backup-send", backup_send::send_command)] {
        if std::env::args().nth(1).as_deref() == Some(word) {
            // Its own thread: the blocking HTTP client may not run inside the async runtime.
            let ran = std::thread::spawn(move || command(std::env::args().skip(2))).join();
            if let Err(msg) = ran.unwrap_or_else(|_| Err("it stopped unexpectedly".into())) {
                eprintln!("castled {word}: {msg}");
                std::process::exit(1);
            }
            return Ok(());
        }
    }
    // `castled layout`: makes the storage layout's folders, or says what is missing (see
    // layout.rs). Nothing else of the daemon starts, and nothing that exists is changed.
    if std::env::args().nth(1).as_deref() == Some("layout") {
        // `castled layout homes`: root makes people's homes and hands them to the daemon (home.rs).
        if std::env::args().nth(2).as_deref() == Some("homes") {
            // The vault the daemon would use: its environment, and the drive chosen for it.
            let mut cfg = config(std::iter::empty());
            let vault = chosen_vault(&mut cfg).ok().map(|_| cfg.data.clone());
            std::process::exit(home::run(std::env::args().skip(3), vault));
        }
        std::process::exit(layout::run(std::env::args().skip(2)));
    }
    // `castled storage migrate-old`: the one-time move of the old vault's files into the
    // storage root (storage.rs). Prints what it would do; does it only with --apply.
    if std::env::args().nth(1).as_deref() == Some("storage") {
        if std::env::args().nth(2).as_deref() != Some("migrate-old") {
            eprintln!("usage: castled storage migrate-old [--data VAULT] [--files ROOT] [--apply]");
            std::process::exit(2);
        }
        let rest: Vec<String> = std::env::args().skip(3).collect();
        // The vault the daemon would use: --data or its environment, and the drive chosen for it.
        // The daemon's own flags are read as the daemon reads them (and its environment).
        let mut own = Vec::new();
        for flag in ["--data", "--bind", "--folder-types"] {
            if let Some(value) = rest.iter().position(|a| a == flag).and_then(|i| rest.get(i + 1)) {
                own.extend([flag.to_string(), value.clone()]);
            }
        }
        let mut cfg = config(own.into_iter());
        if let Err(e) = chosen_vault(&mut cfg) {
            eprintln!("castled storage migrate-old: {e}");
            std::process::exit(1);
        }
        let vault = plain_path(&cfg.data.canonicalize().unwrap_or(cfg.data.clone()));
        let rules = rules::Rules::open(cfg.folder_types.clone(), &vault).with_marks(vault.join(META_DIR).join("folder-marks.json"));
        let running = daemon_answers(&cfg.bind);
        std::process::exit(storage::run_migrate(storage::MigrateRun { vault: &vault, rules: &rules, running }, rest.into_iter()));
    }
    // `castled owner-password`: the Owner's first password, set at the box without the token
    // in hand (see owner.rs). Takes the same --data, --bind, --places and --state as the box.
    if std::env::args().nth(1).as_deref() == Some("owner-password") {
        let mut cfg = config(std::env::args().skip(2));
        let code = match chosen_vault(&mut cfg) {
            Ok(_) => owner::run(&cfg.data, &cfg.bind).await,
            Err(e) => {
                eprintln!("castled owner-password: {e}");
                1
            }
        };
        std::process::exit(code);
    }
    // `castled verify-release SHA256SUMS SHA256SUMS.sig`: whether a release is signed by the
    // Castle releases key built in here (release.rs). The Linux nightly updater asks this.
    if std::env::args().nth(1).as_deref() == Some("verify-release") {
        std::process::exit(release::verify_cli(std::env::args().skip(2)));
    }
    // `castled service install|remove|run`: castled as a Windows service (winservice.rs). Its own
    // thread: the service's supervisor blocks, and its updater uses the blocking HTTP client.
    if std::env::args().nth(1).as_deref() == Some("service") {
        let args: Vec<String> = std::env::args().skip(2).collect();
        std::process::exit(std::thread::spawn(move || winservice::cli(args)).join().unwrap_or(1));
    }
    // `castled pair [--state DIR]`: makes this box a castle at castle.dogs.red, for a box with
    // no screen (door/pair.rs; the installer runs it). Prints a link, waits until it is approved.
    if std::env::args().nth(1).as_deref() == Some("pair") {
        std::process::exit(door::pair::run_cli(std::env::args().skip(2)).await);
    }
    if std::env::args().nth(1).as_deref() == Some("unpair") {
        std::process::exit(door::pair::run_unpair_cli(std::env::args().skip(2)));
    }
    // Whether this box keeps private spaces under the kernel's file encryption (fscrypt.rs).
    // A setting that is not one, or a box set up for it whose memory could still be dumped,
    // stops here rather than run less protected than it was told to.
    let kernel_encryption = match fscrypt::Mode::from_env() {
        Ok(mode) if mode != fscrypt::Mode::Off && core_dumps_off.is_err() => {
            eprintln!("[castled] {} is set, and core dumps could not be turned off: not starting", fscrypt::ENV);
            std::process::exit(1);
        }
        Ok(mode) => mode,
        Err(why) => {
            eprintln!("[castled] {why}: not starting");
            std::process::exit(2);
        }
    };
    // `castled --stable-worker`: the Automation Stable for a castle that runs as the Windows
    // service, as the person signed in (stable_proxy.rs).
    let mut args: Vec<String> = std::env::args().skip(1).collect();
    let worker = match stable_proxy::asked_for(&args) {
        Ok(None) => None,
        Ok(Some((worker, flags))) => {
            args = flags;
            Some(worker)
        }
        Err(why) => {
            eprintln!("castled: {why}");
            std::process::exit(2);
        }
    };
    let mut cfg = config(args.into_iter());
    // The state folder, before choosing the vault takes it: the public door keeps its secret there.
    let state_dir = cfg.state.clone();
    let (places, missing_place) = chosen_vault(&mut cfg)?;
    if let Some(name) = &missing_place {
        eprintln!("[castled] the chosen storage place \"{name}\" is not there (is the drive plugged in?); using {}", cfg.data.display());
    }
    std::fs::create_dir_all(cfg.data.join(META_DIR).join("trash"))?;
    let root = cfg.data.canonicalize()?;
    // One Castle on a vault at a time: another daemon, or the one-time migration moving
    // files (storage.rs), holds it. Held for as long as this one runs.
    let _vault_lock = match storage::vault_lock(&root) {
        Ok(Some(lock)) => lock,
        Ok(None) => {
            eprintln!("[castled] another castled (or `castled storage migrate-old`) is using {}: not starting", root.display());
            std::process::exit(1);
        }
        Err(e) => {
            eprintln!("[castled] the vault's lock could not be taken: {e}: not starting");
            std::process::exit(1);
        }
    };
    let token = load_or_create_token(&root)?;
    for dir in [PEOPLE_DIR, SHARED_DIR, SPACES_DIR] {
        std::fs::create_dir_all(root.join(dir))?;
    }
    // The computer's stars from before each person had their own (stars.rs).
    let files = storage::Files::load(root.join(META_DIR).join(storage::STATE_FILE), cfg.files.clone())?;
    let people = people::People::open_vault(&root, &files)?;
    let spaces = spaces::Spaces::open(root.join(META_DIR).join("spaces.json"))?;
    let old_host_stars: BTreeSet<String> = read_optional_json(&root.join(META_DIR).join("host-stars.json"))?.unwrap_or_default();
    let stars = stars::Stars::open(stars_file(&root), old_host_stars, people::OWNER)?;
    files.recover();

    let addr: SocketAddr = cfg.bind.parse().map_err(|_| format!("bad --bind address: {}", cfg.bind))?;
    // The public door is optional: a setting that is wrong leaves it shut and the box running.
    // Where the door's secret and a pairing are kept: the state folder, or on a desktop with
    // none, the vault's own private folder (door/pair.rs).
    let key_dir = state_dir.clone().unwrap_or_else(|| root.join(META_DIR));
    door::pair::set_key_dir(key_dir.clone());
    // What Castle may touch here (setup.rs); a box set up before there was a choice keeps all.
    let box_setup = setup::Setup::read(&key_dir).unwrap_or_default();
    let door_config = match door::Config::from_env_in(state_dir.as_deref(), Some(&key_dir)) {
        Ok(config) => config,
        Err(why) => {
            eprintln!("[castled] public door shut: {why}");
            None
        }
    };
    let listener = tokio::net::TcpListener::bind(addr).await?;
    let clones = match &cfg.clonewars {
        Some(dir) => {
            let dir = program_folder(dir).map_err(|_| format!("--clonewars folder not found: {}", dir.display()))?;
            if !clones::looks_like_clonewars(&dir) {
                return Err(format!("--clonewars is not a clonewars folder: {}", dir.display()).into());
            }
            // As the Windows service the Stable is the worker's, never this process's.
            match if service_paths::as_service() { Err(service_paths::NOT_HOSTED.to_string()) } else { service_paths::runnable(&dir) } {
                Ok(()) => {
                    let clones = clones::Clones::new(dir, root.join(META_DIR).join("clones"), addr.ip().is_loopback());
                    Some(if worker.is_some() { clones.told_by_the_castle() } else { clones.with_policy(stable_proxy::policy(&box_setup, &root)) })
                }
                Err(why) => {
                    eprintln!("castled: Clones is off: {why}");
                    None
                }
            }
        }
        None => None,
    };
    let arcade = match &cfg.arcade {
        Some(dir) => {
            let dir = program_folder(dir).map_err(|_| format!("--arcade folder not found: {}", dir.display()))?;
            if !arcade::looks_like_arcade(&dir) {
                return Err(format!("--arcade needs a folder with Consoles/ and Roms/ in it: {}", dir.display()).into());
            }
            // As the Windows service the Arcade is off (service_paths::off_as_service).
            match if service_paths::as_service() { Err(service_paths::NOT_HOSTED.to_string()) } else { service_paths::runnable(&dir) } {
                Ok(()) => Some(arcade::Arcade::new(dir, addr.ip().is_loopback()).with_art(arcade_art_dir(&root))),
                Err(why) => {
                    eprintln!("castled: Arcade is off: {why}");
                    None
                }
            }
        }
        None => None,
    };
    let security = security::Security::new(root.join(META_DIR).join("security"))?;
    let access = Arc::new(access::Access::open(root.join(META_DIR).join("security").join("access"))?);
    let global = Arc::new(global::Global::open(root.join(META_DIR).join("security"))?);
    let addons = Arc::new(addons::Addons::new(global.clone()));
    let host_updates = Arc::new(host_updates::HostUpdates::new(global.clone()));
    let transfers = transfers::Transfers::open(root.join(META_DIR).join("security"))?;
    let backups = backups::Backups::open(root.join(META_DIR).join("security"))?;
    let downloader = downloads::Downloads::open(root.join(META_DIR).join("downloads"), global.clone(), transfers.clone(), theater::ffmpeg_paths());
    let torrents = torrents::Torrents::open(root.join(META_DIR).join("torrents"), global.clone());
    security.record("box.start", &format!("castled {} on {addr}", env!("CARGO_PKG_VERSION")));
    let folder_rules = Arc::new(rules::Rules::open(cfg.folder_types.clone(), &root).with_marks(root.join(META_DIR).join("folder-marks.json")));
    let box_layout = cfg.layout.clone().map(|castle| {
        layout::Layout::new(
            castle,
            cfg.var.clone().unwrap_or_else(|| layout::DEFAULT_VAR.into()),
            std::env::var("CASTLE_OPT_DIR").unwrap_or_else(|_| layout::DEFAULT_OPT.into()),
        )
    });
    let state = Arc::new(AppState {
        root: root.clone(),
        files,
        rules: folder_rules.clone(),
        jobs: jobs::Jobs::default(),
        token: RwLock::new(token.clone()),
        security,
        access,
        global,
        downloader,
        torrents,
        transfers,
        addons,
        host_updates,
        sessions: sessions::Sessions::open(root.join(META_DIR).join("sessions.json")),
        people,
        spaces,
        master: master::Master::default(),
        lock: Arc::new(lock::Lock::open(&root, places.as_ref().map(|p| p.places.as_path()), &key_dir)),
        fscrypt: fscrypt::Keeper::new(kernel_encryption, root.join(PEOPLE_DIR)),
        layout: box_layout.clone(),
        home_root: cfg.homes.clone(),
        downloads: download::Downloads::default(),
        changes: changes::Changes::open(root.join(META_DIR).join("changes")),
        stars,
        notices: notices::Notices::open(root.join(META_DIR).join(notices::FILE)),
        docked_tasks: docked::tasks::Store::new(root.join(META_DIR).join("docked-tasks.json")),
        docked_used: docked::used::Used::new(root.join(META_DIR).join("docked-used.json")),
        clones: RwLock::new(clones.map(|c| running_clones(c, addr.port()))),
        arcade: RwLock::new(arcade.map(Arc::new)),
        network: network::Network::new(),
        system: system::System::new(),
        saves: saves::Saves::new(root.join(META_DIR).join("saves")),
        here: arcade_here::Here::new(root.join(META_DIR).join("arcade")),
        stream: arcade_stream::Stream::open(),
        game_notes: wiki::Shelf::open(root.join(META_DIR).join("arcade").join("about.json")),
        host: (addr.ip().is_loopback() || cfg.host_files).then(|| host::Host::new(&root, folder_rules).with_state(&key_dir).with_layout(box_layout.clone()).with_setup(&box_setup)),
        drives: drives::Drives::open(root.join(META_DIR).join("drives.json"), &root),
        theater: theater::Theater::open(root.join(META_DIR).join("theater")),
        contacts: contacts::Contacts::open(root.join(META_DIR).join("contacts")),
        calendar: calendar::Calendar::open(root.join(META_DIR).join("calendar")),
        comms: comms::Comms::open(root.join(META_DIR).join("comms")),
        links: links::Links::open(root.join(META_DIR).join("links")),
        bucket: bucket::Bucket::open(&root.join(META_DIR)),
        presence: presence::Presence::open(root.join(META_DIR).join("presence")),
        steam: Arc::new(steam::SteamCache::open(cfg.steam_cache_dir.clone().unwrap_or_else(|| root.join(META_DIR).join("steam")))),
        sites: Arc::new(sites::Sites::open(root.join(META_DIR).join("sites.json"), &root, addr).with_public(box_layout)),
        watch: Arc::new(watch::Watch::open(root.join(META_DIR).join("watch"))),
        dns: Mutex::new(None),
        ai: ai::Ai::new(addr, &root.join(META_DIR)),
        phoenix: phoenix::Phoenix::new(&root.join(META_DIR)),
        deployments: Arc::new(deployments::Deployments::open(root.join(META_DIR).join("deployments"))),
        policy: content_policy(addr),
        relays: Arc::new(relay::Relays::new(
            std::env::var("CASTLE_CONSOLE_SOCKET").map(PathBuf::from).unwrap_or_else(|_| DEFAULT_CONSOLE_SOCKET.into()),
            std::env::var("CASTLE_SCREEN_SOCKET").map(PathBuf::from).unwrap_or_else(|_| DEFAULT_SCREEN_SOCKET.into()),
            std::env::var("CASTLE_TORRENTS_SCREEN_SOCKET").map(PathBuf::from).unwrap_or_else(|_| DEFAULT_TORRENTS_SCREEN_SOCKET.into()),
        )),
        listen: addr.to_string(),
        loopback: addr.ip().is_loopback(),
        names: cfg.names.clone(),
        settings: Mutex::new(()),
        places,
        missing_place,
        stop: tokio::sync::Notify::new(),
        door: door_config.map(|config| Arc::new(door::Door::open(config, &root.join(META_DIR)))),
        grants: grants::Store::open(root.join(META_DIR).join("grants.json")),
        setup: box_setup.clone(),
        web_dir: cfg.web.clone(),
        parts: parts::Parts::default(),
        backups,
    });
    state.access.spawn_writer();
    if let Some(worker) = worker {
        return worker.run(state, listener).await.map_err(Into::into);
    }
    if service_paths::as_service() {
        tokio::spawn(stable_proxy::watch(state.clone()));
    }
    // Ids of people removed before removed ids were kept (people.rs): never given again.
    retire_leftover_people(&state);

    // Torrents (torrents.rs): a torrent that appears in the qBittorrent window belongs to
    // whoever is watching that window. Looked at only where qBittorrent can be (a Linux box,
    // or one told where its Web UI is).
    {
        let st = state.clone();
        state.torrents.set_watcher(move || {
            let session = st.relays.watching(relay::Kind::Torrents).into_iter().next()?;
            Some(if session.is_empty() { people::OWNER.to_string() } else { st.sessions.get(&session).map(|s| s.person).unwrap_or_else(|| people::OWNER.to_string()) })
        });
        if cfg!(target_os = "linux") || std::env::var("CASTLE_TORRENT_WEBUI").is_ok() {
            state.torrents.start();
        }
    }

    // The storage root (storage.rs): shared/ and every person's folder, made where missing;
    // folder grants that named the vault's Shared now name the root's shared folder.
    sync_host_roots(&state);
    if let Some(files_root) = state.files.root() {
        let people: Vec<(String, String)> = state.people.list().into_iter().map(|p| (p.id, p.name)).collect();
        // Only against a people file that was read whole: one that could not be read lists the
        // Owner alone, and everyone else's folder would be retired (people.rs `read_whole`).
        if state.people.read_whole() {
            let ids: Vec<String> = people.iter().map(|(id, _)| id.clone()).collect();
            if let Err(why) = state.files.retire_others(&ids) {
                eprintln!("[castled] storage: {why}");
            }
        }
        // Whether its drive is there, as `watch_root` asks every half minute. A root that
        // check_root would no longer take (a folder type given to it since) is still served,
        // with that type, and the reason is logged.
        if let Err(why) = storage::check_root(&files_root, &root, &state.rules) {
            eprintln!("[castled] the storage root {}: {why}", files_root.display());
        }
        let checked = if storage::drive_there(&files_root) { Ok(()) } else { Err("its drive is not there".to_string()) };
        if checked.is_err() {
            // Not made on, nor served, until its drive is back: looked for again every half minute.
            state.files.set_ready(false);
        }
        match checked.and_then(|_| state.files.ensure_all(&people)) {
            Ok(()) => {
                let _ = state.grants.move_to_shared();
                eprintln!("[castled] people's files live in {}", files_root.display());
            }
            Err(why) => {
                state.files.set_ready(false);
                eprintln!("[castled] the storage root {} is not ready: {why}", files_root.display());
            }
        }
    }

    if state.files.is_ready() {
        if let Err(why) = finish_storage_move(&state) {
            eprintln!("[castled] storage references will be retried: {why}");
        }
    }

    // The storage root's drive, looked at every half minute: one that goes away is neither
    // served nor made on until it is back; one that comes back gets its folders made.
    {
        let st = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(30)).await;
                let st2 = st.clone();
                let _ = tokio::task::spawn_blocking(move || watch_root(&st2)).await;
            }
        });
    }

    // Everyone's open folders on the chosen drives (homes.rs), made where missing.
    let homes = state.clone();
    tokio::task::spawn_blocking(move || ensure_people_homes(&homes));

    // Private spaces under the kernel's file encryption (fscrypt.rs), on a box set up for it:
    // what an earlier run left open with nobody signed in is closed, and from then on the
    // folders of people whose sessions ran out are closed every few seconds.
    if state.fscrypt.mode() != fscrypt::Mode::Off {
        let st = state.clone();
        tokio::task::spawn_blocking(move || {
            let report = st.fscrypt.start(|| st.sessions.space_holders());
            println!(
                "[castled] kernel encryption: {:?}; {} protected, {} not, {} left open by an earlier run and closed now",
                st.fscrypt.mode(),
                report.protected.len(),
                report.plain.len(),
                report.closed.len()
            );
            if let Some(why) = &report.problem {
                eprintln!("[castled] kernel encryption: nothing can be protected here as things are: {why}");
                st.global.note("fscrypt.problem", &format!("Private spaces cannot be encrypted under the kernel on this box as it is: {why}"));
            }
        });
        let st = state.clone();
        let every = std::env::var("CASTLE_FSCRYPT_SWEEP_SECS").ok().and_then(|v| v.parse().ok()).filter(|secs| *secs > 0).unwrap_or(fscrypt::SWEEP_SECS);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(every)).await;
                let st = st.clone();
                let _ = tokio::task::spawn_blocking(move || st.fscrypt.sweep(|| st.sessions.space_holders())).await;
            }
        });
    }

    // Lock (lock.rs) shuts by itself, on a device that went away as well.
    let st = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(std::time::Duration::from_secs(5));
        loop {
            every.tick().await;
            st.lock.keep_only(|session| st.sessions.alive_id(session));
            st.lock.sweep_expired();
        }
    });

    // People's homes (home.rs): kept up to date every ten minutes as well, for what changes
    // without a call (a drive mounted, a folder made where a pin leads).
    if state.home_root.is_some() {
        let st = state.clone();
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(std::time::Duration::from_secs(600)).await;
                let st = st.clone();
                let _ = tokio::task::spawn_blocking(move || refresh_homes(&st, false)).await;
            }
        });
    }

    // The storage layout's folders (layout.rs), made where missing: every person's vault, the
    // shared and public trees, the box's own. What is there is never touched.
    if state.layout.is_some() {
        let st = state.clone();
        tokio::task::spawn_blocking(move || {
            let Some(layout) = &st.layout else { return };
            let people: Vec<String> = st.people.list().into_iter().map(|p| castle_name(&st, &p.id)).collect();
            let report = layout.provision(&people, false);
            if !report.made.is_empty() {
                println!("[castled] storage layout: made {} folders under {}", report.made.len(), layout.castle.display());
            }
            for (path, why) in &report.problems {
                eprintln!("[castled] storage layout: {} {why}", path.display());
            }
        });
    }

    parts::keep_tidy(state.clone());
    // The global log reads the system journal at start (what happened while Castle was not
    // running, such as a power cut), records that Castle started, then looks every minute.
    let looker = state.clone();
    tokio::spawn(async move {
        let first = looker.clone();
        let _ = tokio::task::spawn_blocking(move || {
            first.global.look();
            first.global.castle_started(env!("CARGO_PKG_VERSION"));
        })
        .await;
        let mut every = tokio::time::interval(global::LOOK_EVERY);
        every.tick().await;
        loop {
            every.tick().await;
            let state = looker.clone();
            let _ = tokio::task::spawn_blocking(move || state.global.look()).await;
        }
    });
    // Hands on the box (touch.rs): what is plugged in, the cable, the router, screens, the
    // clock, every second; what changed while Castle was not running is told at its start.
    let toucher = state.clone();
    tokio::spawn(async move {
        let mut watch = touch::Watch::new(&toucher.global.dir());
        let mut every = tokio::time::interval(touch::LOOK_EVERY);
        every.set_missed_tick_behavior(tokio::time::MissedTickBehavior::Delay);
        loop {
            every.tick().await;
            let state = toucher.clone();
            let Ok(back) = tokio::task::spawn_blocking(move || {
                for (action, detail) in watch.tick(state.global.boot_id()) {
                    state.global.note(action, &detail);
                }
                watch
            })
            .await
            else {
                break;
            };
            watch = back;
        }
    });
    // The kernel's audit records (who changed BIGSHIP or Castle's setup) are read more often,
    // so an alert reaches the apps within seconds.
    let auditor = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(audit::LOOK_EVERY);
        loop {
            every.tick().await;
            let state = auditor.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let apps: Vec<String> = hosted_apps(&state).into_iter().map(|a| a.account).collect();
                state.global.look_at_audit(&apps)
            })
            .await;
        }
    });
    // An Owner with no password can only come in with the box token, which lives on this box.
    if !state.people.get(people::OWNER).is_some_and(|owner| owner.has_password) {
        eprintln!("[castled] the Owner has no password yet, so only the box token signs them in. Set one here, before the box goes headless: castled owner-password (on a Linux box: sudo castle-owner-password)");
    }

    // Windows canonical paths carry a verbatim prefix that only clutters the banner.
    let shown = root.display().to_string();
    println!("castled {} -- vault: {}", env!("CARGO_PKG_VERSION"), shown.trim_start_matches(r"\\?\"));
    println!("listening on http://{addr}");
    if !addr.ip().is_loopback() {
        println!("NOTE: reachable from other machines, over plain HTTP. Use only on a network you trust.");
    }
    // The link holds the box token. A log keeps whatever is printed for anyone who can read
    // it (under systemd, the system journal), so the token is printed only to a person at a
    // terminal, or where the log is the way in (the Docker image sets CASTLE_SHOW_LINK=1).
    let show = {
        use std::io::IsTerminal;
        std::io::stdout().is_terminal() || std::env::var("CASTLE_SHOW_LINK").is_ok_and(|v| v == "1")
    };
    println!("{}", token_line(&addr.to_string(), cfg.web.is_some(), show, &token, &root.join(META_DIR).join("token")));

    // Watches for drives going in and out, so each one's plug-in time is right even when
    // no one has Storage open.
    let watcher = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(DRIVE_WATCH);
        loop {
            every.tick().await;
            let state = watcher.clone();
            let _ = tokio::task::spawn_blocking(move || state.drives.tick()).await;
        }
    });

    // Sites that are on answer again, each on its own port.
    state.sites.start_all().await;

    // The Steam cache and its DNS server, when asked for on the command line or turned on
    // from the app before (remembered in the box settings).
    let saved = read_settings(&root);
    let remembered = |key: &str| saved.get(key).and_then(|v| v.as_str()).map(str::to_string);
    if let Some(addr) = cfg.steam_cache.clone().or_else(|| remembered(STEAM_CACHE_SETTING)) {
        match addr.parse::<SocketAddr>() {
            Ok(addr) => {
                if let Err(msg) = start_steam_cache(&state, addr).await {
                    eprintln!("[castled] {msg}");
                }
            }
            Err(_) => eprintln!("[castled] bad --steam-cache address: {addr}"),
        }
    }
    if let Some(addr) = cfg.dns.clone().or_else(|| remembered(DNS_SETTING)) {
        match addr.parse::<SocketAddr>() {
            Ok(addr) => {
                if let Err(msg) = start_dns(&state, addr).await {
                    eprintln!("[castled] {msg}");
                }
            }
            Err(_) => eprintln!("[castled] bad --dns address: {addr}"),
        }
    }
    let counter = state.clone();
    std::thread::spawn(move || counter.steam.recount());
    let steam_keeper = state.clone();
    tokio::spawn(async move {
        let mut save = tokio::time::interval(std::time::Duration::from_secs(15));
        let mut last_refresh: Option<std::time::Instant> = None;
        loop {
            save.tick().await;
            let state = steam_keeper.clone();
            let refresh = last_refresh.is_none_or(|at| at.elapsed() >= STEAM_REFRESH);
            if refresh {
                last_refresh = Some(std::time::Instant::now());
            }
            let _ = tokio::task::spawn_blocking(move || {
                state.steam.save_if_due();
                if refresh {
                    state.steam.refresh(&steam::local_games());
                }
            })
            .await;
        }
    });

    // DOGS AI starts with the box when a copy of it is there and its app is built. One that is
    // already running (the standalone app's) is used, and given the Ollama address.
    let ai_state = state.clone();
    std::thread::spawn(move || {
        let status = ai_state.ai.status();
        if status.dir.is_some() && status.built && status.node {
            if let Err(msg) = ai_state.ai.start(ollama_setting(&ai_state.root).as_deref()) {
                eprintln!("[castled] {msg}");
            }
        }
    });

    // Machines: the box looks at what was installed and changed on itself a minute after it
    // starts, then every LOOK_EVERY. Each look is a script with no window (see watch.rs).
    if watch::unavailable().is_none() {
        let watcher = state.clone();
        tokio::spawn(async move {
            tokio::time::sleep(std::time::Duration::from_secs(60)).await;
            let mut every = tokio::time::interval(watch::LOOK_EVERY);
            loop {
                every.tick().await;
                let state = watcher.clone();
                let _ = tokio::task::spawn_blocking(move || {
                    if let Err(msg) = state.watch.look_at_box() {
                        eprintln!("[castled] machines: {msg}");
                    }
                })
                .await;
            }
        });
    }

    // What changed in the watched folders: looked at once a night, never during the day.
    let watcher_of_changes = state.clone();
    tokio::spawn(async move {
        loop {
            tokio::time::sleep(until_changes_hour()).await;
            let state = watcher_of_changes.clone();
            let _ = tokio::task::spawn_blocking(move || {
                let folders = watched_folders(&state);
                state.changes.run(&folders, META_DIR);
            })
            .await;
        }
    });

    // Theater walks its libraries once at start, then every hour, to pick up new files.
    let scanner = state.clone();
    tokio::spawn(async move {
        let mut every = tokio::time::interval(THEATER_RESCAN);
        loop {
            every.tick().await;
            let state = scanner.clone();
            let _ = tokio::task::spawn_blocking(move || state.theater.scan(None)).await;
        }
    });

    // The box stops on Ctrl+C, or when asked (POST /box/stop, which the desktop app sends when
    // it closes). Open connections get CONNECTION_GRACE to finish; then everything the box
    // started stops with it.
    // systemd stops the box with SIGTERM (a shutdown, a restart, systemctl stop): that is a
    // stop too, so the access log's last batch is written and watching apps are told.
    let stopping = state.clone();
    let asked = state.clone();
    let (told, mut heard) = tokio::sync::watch::channel(false);
    let signal = async move {
        tokio::select! {
            _ = tokio::signal::ctrl_c() => {}
            _ = terminated() => {}
            _ = asked.stop.notified() => {}
        }
        let going = asked.clone();
        let _ = tokio::task::spawn_blocking(move || going.global.stopping()).await;
        // Long enough for the word to reach the apps that are watching.
        tokio::time::sleep(global::ALERT_GRACE).await;
        let _ = told.send(true);
    };
    // The public door listens beside the box and stops with it; it also asks castle.dogs.red for
    // join requests (door.rs).
    tokio::spawn(door::serve(state.clone(), heard.clone()));
    tokio::spawn(door::watch_requests(state.clone()));
    // A box paired at castle.dogs.red/pair is reached down its own uplink (door/uplink.rs).
    tokio::spawn(door::uplink::run(state.clone(), heard.clone()));
    // Whether a newer promoted, signed build is out, for Settings (release.rs). Never installs.
    tokio::spawn(release::watch());
    door::pair::adopt_owner(&state);
    // On a Linux box the Stable's containers cannot reach the box's 127.0.0.1; this one route
    // listens on Docker's bridge for them (CASTLE_REPORT_BIND), and nothing else does.
    if let Ok(bind) = std::env::var("CASTLE_REPORT_BIND") {
        tokio::spawn(serve_reports(state.clone(), bind));
    }
    // With each connection's address, for the access log.
    let app = router(state, cfg.web).into_make_service_with_connect_info::<SocketAddr>();
    let server = axum::serve(listener, app).with_graceful_shutdown(signal);
    let grace = async move {
        let _ = heard.wait_for(|stopped| *stopped).await;
        tokio::time::sleep(CONNECTION_GRACE).await;
    };
    tokio::select! {
        served = async { server.await } => served?,
        _ = grace => eprintln!("[castled] connections were still open; stopping anyway"),
    }
    let _ = tokio::task::spawn_blocking(move || stop_everything(&stopping)).await;
    // A pairing that just finished opens the door on the next start: systemd and the desktop
    // app start a box that exits with this again.
    if door::pair::restart_wanted() {
        std::process::exit(door::pair::RESTART_CODE);
    }
    Ok(())
}

/// SIGTERM, which is how systemd (and `kill`) asks a program to stop. Never on Windows.
async fn terminated() {
    #[cfg(unix)]
    if let Ok(mut term) = tokio::signal::unix::signal(tokio::signal::unix::SignalKind::terminate()) {
        term.recv().await;
        return;
    }
    std::future::pending::<()>().await
}

/// What the box started stops with it: Clones' machines and bots, then DOGS AI and its ComfyUI.
fn stop_everything(st: &AppState) {
    st.lock.lock_all();
    st.access.flush();
    if let Some(clones) = st.clones.read().ok().and_then(|slot| slot.clone()) {
        for problem in clones.stop_all() {
            eprintln!("[castled] could not stop {problem}");
        }
    }
    st.ai.stop();
}

#[cfg(test)]
mod tests {
    // The startup banner gives the token only to someone watching, never to a log.
    #[test]
    fn the_token_is_printed_only_when_shown() {
        let token = "ab".repeat(32);
        let file = std::path::Path::new("/vault/.castle/token");
        let hidden = super::token_line("0.0.0.0:8787", true, false, &token, file);
        assert!(!hidden.contains(&token), "{hidden}");
        assert!(hidden.contains("/vault/.castle/token"), "{hidden}");
        assert!(!super::token_line("127.0.0.1:8787", false, false, &token, file).contains(&token));
        assert_eq!(super::token_line("0.0.0.0:8787", true, true, &token, file), format!("open:  http://0.0.0.0:8787/#connect={token}"));
        assert!(super::token_line("127.0.0.1:8787", false, true, &token, file).starts_with(&format!("token: {token}")));
    }

    // Security gate 1: castled speaks no HTTP/2 at all (no h2 in its build), so a stream of
    // HTTP/2 openings and resets (rapid reset) is one malformed HTTP/1.1 request, refused once.
    #[tokio::test]
    async fn an_http2_opening_is_refused_as_plain_http1() {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let addr = listener.local_addr().unwrap();
        let app = Router::new().route("/api/v1/hello", axum::routing::get(|| async { "hello" }));
        tokio::spawn(async move { axum::serve(listener, app).await });
        let mut conn = tokio::net::TcpStream::connect(addr).await.unwrap();
        // The HTTP/2 preface, an empty SETTINGS frame, then a HEADERS frame and its RST_STREAM.
        let mut opening = b"PRI * HTTP/2.0\r\n\r\nSM\r\n\r\n".to_vec();
        opening.extend_from_slice(&[0, 0, 0, 4, 0, 0, 0, 0, 0]);
        opening.extend_from_slice(&[0, 0, 1, 1, 5, 0, 0, 0, 1, 0x82]);
        opening.extend_from_slice(&[0, 0, 4, 3, 0, 0, 0, 0, 1, 0, 0, 0, 8]);
        conn.write_all(&opening).await.unwrap();
        let mut answer = Vec::new();
        let read = tokio::time::timeout(std::time::Duration::from_secs(5), conn.read_to_end(&mut answer)).await;
        assert!(read.is_ok(), "the box kept the connection open instead of hanging up");
        let text = String::from_utf8_lossy(&answer);
        // An HTTP/2 server would answer with a binary SETTINGS frame; this one hangs up without a word
        // (hyper sees the preface and closes), or refuses in HTTP/1.1 text.
        assert!(answer.is_empty() || text.starts_with("HTTP/1.1 4"), "answered {text:?}");
        assert!(!text.contains("hello"), "no request inside the frames was served");
    }

    // Security gate 14: the box token check takes as long for a guess that is right up to its
    // last letter as for one wrong from the first. A sanity check on the clock; the proof is
    // that the compare is `subtle`'s constant-time one.
    #[test]
    fn a_nearly_right_token_takes_as_long_to_refuse_as_a_wrong_one() {
        let token = super::random_hex(32);
        let mut first_wrong = token.clone().into_bytes();
        first_wrong[0] = if first_wrong[0] == b'0' { b'1' } else { b'0' };
        let mut last_wrong = token.clone().into_bytes();
        let end = last_wrong.len() - 1;
        last_wrong[end] = if last_wrong[end] == b'0' { b'1' } else { b'0' };
        let (first_wrong, last_wrong) = (String::from_utf8(first_wrong).unwrap(), String::from_utf8(last_wrong).unwrap());
        assert!(super::is_box_token(&token, &token));
        for refused in [first_wrong.as_str(), last_wrong.as_str(), "", &token[..63], &format!("{token}0")] {
            assert!(!super::is_box_token(&token, refused), "{refused:?} is not the token");
        }
        // The fastest of many rounds, to leave out the moments the machine was busy elsewhere.
        let fastest = |guess: &str| {
            (0..15)
                .map(|_| {
                    let started = std::time::Instant::now();
                    for _ in 0..20_000 {
                        std::hint::black_box(super::is_box_token(std::hint::black_box(&token), std::hint::black_box(guess)));
                    }
                    started.elapsed()
                })
                .min()
                .unwrap()
        };
        let (early, late) = (fastest(&first_wrong), fastest(&last_wrong));
        assert!(late < early * 2 && early < late * 2, "wrong at the first letter: {early:?}; at the last: {late:?}");
    }

    // Security gate 10: a box answer is never left for a shared cache to keep.
    #[tokio::test]
    async fn box_answers_are_kept_by_no_cache_unless_they_say_private() {
        use axum::body::Body;
        use tower::ServiceExt;
        let picture = || async {
            let mut res = Response::new(Body::from("jpeg"));
            res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, max-age=3600"));
            res
        };
        let locked = Router::new()
            .route("/locked", axum::routing::get(|| async { "secret" }))
            .route_layer(middleware::from_fn(|_: Request, _: Next| async { StatusCode::UNAUTHORIZED.into_response() }));
        let api = Router::new().route("/list", axum::routing::get(|| async { "[]" })).route("/thumb", axum::routing::get(picture)).merge(locked);
        let app = Router::new().nest("/api/v1", api.layer(middleware::from_fn(super::api_private)));
        let ask = |uri: &str| {
            Request::builder().uri(uri).header("x-forwarded-host", "evil.example").header(header::HOST, "evil.example").body(Body::empty()).unwrap()
        };
        let list = app.clone().oneshot(ask("/api/v1/list")).await.unwrap();
        assert_eq!(list.headers()[header::CACHE_CONTROL], "no-store");
        let thumb = app.clone().oneshot(ask("/api/v1/thumb")).await.unwrap();
        assert_eq!(thumb.headers()[header::CACHE_CONTROL], "private, max-age=3600");
        // A refusal is not kept either (a call without a token is refused by a route layer).
        let refused = app.oneshot(ask("/api/v1/locked")).await.unwrap();
        assert_eq!(refused.status(), StatusCode::UNAUTHORIZED);
        assert_eq!(refused.headers()[header::CACHE_CONTROL], "no-store");
    }

    #[test]
    fn a_local_box_answers_only_to_its_own_names_and_the_ones_it_was_given() {
        let names = super::parse_names("Box.Example.ts.net, other.example:443 ,");
        assert_eq!(names, ["box.example.ts.net", "other.example"]);
        for host in ["127.0.0.1", "127.0.0.1:8787", "localhost:8787", "[::1]:8787", "box.example.ts.net", "BOX.example.ts.net:443"] {
            assert!(super::answers_to(host, &names), "{host} should be answered");
        }
        for host in ["", "evil.example", "box.example.ts.net.evil.example", "127.0.0.1.evil.example:8787"] {
            assert!(!super::answers_to(host, &names), "{host} should be refused");
        }
        assert!(!super::answers_to("box.example.ts.net", &[]));
    }

    use super::*;

    #[tokio::test]
    async fn alerts_answer_once_with_what_came_after_for_an_app_that_may_not_hold_a_line() {
        let root = std::env::temp_dir().join(format!("castled-alerts-{}", random_hex(6)));
        let st = crate::wallet::tests::test_box(&root);
        let owner = who_of(&st, &Caller::Owner, None, false).unwrap();
        st.global.note("download.finished", "first");
        let seq = st.global.entries(1, None)[0].seq;
        st.global.note("download.finished", "second");
        st.global.note("stable.waiting", "third");
        let res = alerts_stream(State(st.clone()), Extension(owner.clone()), Query(AlertsQuery { after: Some(seq) })).await;
        assert_eq!(res.status(), StatusCode::OK);
        assert!(res.headers()[header::CONTENT_TYPE].to_str().unwrap().starts_with("application/json"));
        let said: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap();
        let details: Vec<&str> = said["entries"].as_array().unwrap().iter().map(|e| e["detail"].as_str().unwrap()).collect();
        assert_eq!(details, ["second", "third"], "oldest first, only after the one asked from");
        assert!(said["hello"]["boot"].is_string());
        // Without `after`, the stream as before.
        let live = alerts_stream(State(st.clone()), Extension(owner.clone()), Query(AlertsQuery { after: None })).await;
        assert_eq!(live.headers()[header::CONTENT_TYPE], "text/event-stream");
        let _ = std::fs::remove_dir_all(&root);
    }

    #[tokio::test]
    async fn each_person_sees_their_own_stars_on_every_device_and_they_follow_a_rename() {
        let root = std::env::temp_dir().join(format!("castled-stars-{}", random_hex(6)));
        let st = crate::wallet::tests::test_box(&root);
        std::fs::create_dir_all(st.root.join("Shared/Trip")).unwrap();
        std::fs::write(st.root.join("Shared/Trip/beach.jpg"), b"x").unwrap();
        let owner = Who { person: "owner".into(), admin: true, sealed: false, space: None, first: false, spaces: vec![], master: true, shut: None, grants: None, door: false, mode: grants::Mode::Read, folder: None, on_root: false, removed: Vec::new() };
        let sam = Who { person: "sam".into(), admin: false, sealed: false, space: None, first: false, spaces: vec![], master: false, shut: None, grants: Some(grants::Grants::home_default()), door: false, mode: grants::Mode::Read, folder: None, on_root: false, removed: Vec::new() };
        let listed = |who: &Who| {
            let (st, who) = (st.clone(), who.clone());
            async move { list(State(st), Extension(who), Query(PathQuery { path: "Shared/Trip".into() })).await.unwrap().0 }
        };
        // The owner stars the photo; sam does not see it starred.
        let node = star(State(st.clone()), Extension(owner.clone()), Json(IdBody { id: "Shared/Trip/beach.jpg".into() })).await.unwrap().0;
        assert!(node.starred);
        assert!(listed(&owner).await[0].starred);
        assert!(!listed(&sam).await[0].starred);
        // Sam's own star on the folder is theirs alone.
        let _ = star(State(st.clone()), Extension(sam.clone()), Json(IdBody { id: "Shared/Trip".into() })).await.unwrap();
        let mine = |who: &Who| {
            let (st, who) = (st.clone(), who.clone());
            async move {
                let all = starred(State(st), Extension(who)).await.unwrap().0;
                all["vault"].as_array().unwrap().iter().map(|n| n["id"].as_str().unwrap().to_string()).collect::<Vec<_>>()
            }
        };
        assert_eq!(mine(&owner).await, ["Shared/Trip/beach.jpg"]);
        assert_eq!(mine(&sam).await, ["Shared/Trip"]);
        // Renamed: both stars follow.
        let _ = rename(State(st.clone()), Extension(owner.clone()), Json(RenameBody { id: "Shared/Trip".into(), name: "Trip 2019".into() })).await.unwrap();
        assert_eq!(mine(&owner).await, ["Shared/Trip 2019/beach.jpg"]);
        assert_eq!(mine(&sam).await, ["Shared/Trip 2019"]);
        // Kept on the box: read again after a restart, the same.
        let again = stars::Stars::open(stars_file(&st.root), BTreeSet::new(), people::OWNER).unwrap();
        assert!(again.mine("sam").vault.contains("Shared/Trip 2019"));
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn the_owners_own_folder_is_made_and_never_not_found() {
        let root = std::env::temp_dir().join(format!("castled-owner-folder-{}", random_hex(6)));
        let st = crate::wallet::tests::test_box(&root);
        let _ = std::fs::create_dir_all(st.root.join(PEOPLE_DIR));
        let owner = who_of(&st, &Caller::Owner, None, false).unwrap();
        let own = st.root.join(PEOPLE_DIR).join(people::OWNER);
        let _ = std::fs::remove_dir_all(&own);
        // Not made yet: empty, not an error. Anything else that is missing still is one.
        assert!(list_dir(&st, &owner, "People/owner").unwrap().is_empty());
        assert_eq!(list_dir(&st, &owner, "People/owner/Nope").err().unwrap().0, StatusCode::NOT_FOUND);
        ensure_people_homes(&st);
        assert!(own.is_dir());
        let names: Vec<String> = list_dir(&st, &owner, "People/owner").unwrap().into_iter().map(|n| n.name).collect();
        assert!(names.contains(&"Documents".to_string()), "{names:?}");
        // Run again with a file in it: left exactly as it was.
        std::fs::write(own.join("kept.txt"), b"kept").unwrap();
        ensure_people_homes(&st);
        assert_eq!(std::fs::read(own.join("kept.txt")).unwrap(), b"kept");
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn a_private_space_opens_for_its_person_alone_an_admin_included() {
        // The Owner with Master on: administrative storage opens, people's spaces still do not.
        let owner = Who { person: "owner".into(), admin: true, sealed: false, space: None, first: false, spaces: vec![], master: true, shut: None, grants: None, door: false, mode: grants::Mode::Read, folder: None, on_root: false, removed: Vec::new() };
        let mom = Who { person: "mom".into(), admin: false, sealed: true, space: None, first: false, spaces: vec!["mom-and-me".into()], master: false, shut: None, grants: Some(grants::Grants::home_default()), door: false, mode: grants::Mode::Read, folder: None, on_root: false, removed: Vec::new() };
        // A shared space opens for its members alone; an admin who is not one is refused.
        assert!(may_open(&mom, "Spaces/mom-and-me/beach.jpg"));
        assert!(!may_open(&owner, "Spaces/mom-and-me/beach.jpg"));
        assert!(may_see(&owner, "Spaces") && !may_see(&owner, "Spaces/mom-and-me"));
        // Her sealed space on a device that did not sign in with her password is locked.
        assert!(space_key_for(&mom, "People/mom/a.jpg").is_err());
        assert!(space_key_for(&mom, "Shared/a.jpg").unwrap().is_none());
        let key = space::random_key();
        let mom_signed_in = Who { space: Some(key), ..mom.clone() };
        assert_eq!(space_key_for(&mom_signed_in, "People/mom/a.jpg").unwrap(), Some(key));
        assert_eq!(space_key_for(&owner, "People/owner/a.jpg").unwrap(), None, "a space without keys is kept as it is");
        // Mom's folder: hers, not the admin's.
        assert!(may_open(&mom, "People/mom/photos/a.jpg"));
        assert!(!may_open(&owner, "People/mom"));
        assert!(!may_open(&owner, "People/mom/photos/a.jpg"));
        assert!(may_open(&owner, "People/owner/x"));
        assert!(!may_open(&mom, "People/owner/x"));
        // Shared is everyone's; the rest of the vault is the admins'.
        assert!(may_open(&mom, "Shared/trip/b.jpg") && may_open(&owner, "Shared"));
        assert!(!may_open(&mom, "Projects/plan.txt") && may_open(&owner, "Projects/plan.txt"));
        // Seen, not opened: other people's folders are listed; a member's top shows only People and Shared.
        assert!(may_see(&owner, "People/mom") && !may_open(&owner, "People/mom"));
        assert!(may_see(&mom, "People") && may_see(&mom, "Shared") && !may_see(&mom, "Projects"));
        assert!(!may_see(&owner, "People/mom/photos"));
        // A member reaches only their own things.
        assert!(member_may_call("/list") && member_may_call("/upload") && member_may_call("/people/password") && member_may_call("/calendar/save"));
        for admin_only in ["/host/list", "/host/file", "/security", "/security/access", "/security/access/export", "/security/logins", "/settings", "/people/add", "/people/master", "/sessions", "/theater/scan", "/theater/library/add", "/links", "/bucket/list"] {
            assert!(!member_may_call(admin_only), "{admin_only} is an admin's");
        }
        // Theater to watch, and their own messages and address book, are a member's once the
        // Owner gives them the section (member_tests.rs).
        assert!(member_may_call("/theater/items") && member_may_call("/comms") && member_may_call("/contacts"));
        // With Master off the Owner has what a member has in the vault: their own, Shared, their spaces.
        let owner_off = Who { master: false, ..owner.clone() };
        assert!(!may_open(&owner_off, "Projects/plan.txt") && !may_see(&owner_off, "Projects"));
        assert!(may_open(&owner_off, "People/owner/x") && may_open(&owner_off, "Shared/x") && !may_open(&owner_off, "People/mom"));
        assert!(!may_see(&owner_off, "People/mom") && may_see(&owner_off, "People/owner") && !may_see(&mom, "People/owner"));
        // Only admins can be delegated Master.
        let admin_on = Who { admin: true, master: true, grants: None, ..mom.clone() };
        assert!(may_open(&admin_on, "Projects/plan.txt") && may_see(&admin_on, "Projects") && !may_open(&admin_on, "People/owner/x") && !may_open(&admin_on, "Spaces/other/x"));
        // Every call into the drives, the bucket and the vault's place needs Master.
        for call in ["/host/drives", "/host/list", "/host/file", "/host/upload", "/host/delete", "/bucket", "/bucket/list", "/bucket/upload", "/bucket/write", "/storage/places", "/storage/place", "/storage/layout"] {
            assert!(is_master_call(call), "{call}");
        }
        for call in ["/list", "/file", "/master", "/people/master", "/session", "/host/console", "/host/terminal/open", "/host/inventory", "/bucketx"] {
            assert!(!is_master_call(call), "{call}");
        }
    }

    #[test]
    fn what_is_typed_on_a_docked_phone_never_reaches_the_activity_record() {
        let body = br#"{"serial":"TEST28AB","action":"text","text":"my-pin-1234","name":"also-secret","path":"x"}"#;
        for admin in [true, false] {
            let said = recorded_for("/docked/input", admin, Some("q=1"), body);
            assert_eq!(said, "text, 11 characters on …28AB");
            assert!(!said.contains("my-pin") && !said.contains("secret") && !said.contains("q=1"), "{said}");
        }
        assert!(!member_may_call("/docked/input") && !member_may_call("/docked/screen") && !member_may_call("/docked/dark"), "phones are an admin's");
        for path in ["/docked/tasks", "/docked/tasks/save", "/docked/tasks/start", "/docked/tasks/stop"] {
            assert!(!member_may_call(path), "{path} is an admin's");
        }
        let saved = recorded_for("/docked/tasks/save", true, None, br#"{"serial":"ZY22ABCD","tasks":[{"name":"a","command":"input text secret1"}]}"#);
        assert!(!saved.contains("secret1"), "a task's line never reaches the record");
        // Other calls keep what they acted on, as before.
        assert_eq!(recorded_for("/rename", true, None, br#"{"id":"a.txt","name":"b.txt"}"#), "id=a.txt name=b.txt");
    }

    #[test]
    fn folders_for_programs_lose_the_windows_long_form() {
        assert_eq!(plain_path(Path::new(r"\\?\E:\Games")), PathBuf::from(r"E:\Games"));
        assert_eq!(plain_path(Path::new(r"E:\Games")), PathBuf::from(r"E:\Games"));
        assert_eq!(plain_path(Path::new("/srv/games")), PathBuf::from("/srv/games"));
        // A network path in the long form has no drive letter and is left as it is.
        assert_eq!(plain_path(Path::new(r"\\?\UNC\box\share")), PathBuf::from(r"\\?\UNC\box\share"));
    }

    #[test]
    fn names_that_could_escape_or_hide_are_refused() {
        for bad in ["", ".", "..", ".castle", ".env", "a/b", "a\\b", "c:", "x\0y", "trail ", "dot.", "NUL", "con.txt"] {
            assert!(!valid_name(bad), "{bad:?} should be refused");
        }
        for good in ["a.txt", "New folder", "photo (2).jpg", "résumé.pdf", "console.log"] {
            assert!(valid_name(good), "{good:?} should be accepted");
        }
    }

    #[test]
    fn ids_cannot_climb_out_of_the_vault() {
        for bad in ["..", "../x", "a/../../x", "/etc/passwd", "a//b", "a/", ".castle/token", "C:/Windows"] {
            assert!(split_id(bad).is_err(), "{bad:?} should be refused");
        }
        assert_eq!(split_id("").unwrap().len(), 0);
        assert_eq!(split_id("a/b/c.txt").unwrap(), vec!["a", "b", "c.txt"]);
    }

    #[test]
    fn trash_keys_are_only_our_own_hex() {
        assert!(trash_key("trash:0123456789abcdef0123456789abcdef").is_ok());
    }

    #[test]
    fn settings_are_named_plainly_and_hold_only_simple_values() {
        use serde_json::json;
        assert!(valid_setting("storage.trashDays", &json!(30)));
        assert!(valid_setting("box.name", &json!("Home box")));
        assert!(valid_setting("remote.enabled", &json!(true)));
        for (key, value) in [("", json!(1)), ("../x", json!(1)), ("a b", json!(1)), ("ok", json!({"a": 1})), ("ok", json!([1])), ("ok", json!(null)), ("ok", json!("line
break"))] {
            assert!(!valid_setting(key, &value), "{key:?} = {value} should be refused");
        }
        for bad in ["trash:", "trash:../x", "trash:0123", "0123456789abcdef0123456789abcdef", "trash:0123456789abcdef0123456789abcdeg"] {
            assert!(trash_key(bad).is_err(), "{bad:?} should be refused");
        }
    }

    #[test]
    fn a_taken_name_gets_a_number_not_an_overwrite() {
        let dir = std::env::temp_dir().join(format!("castled-test-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        assert_eq!(free_name(&dir, "a.txt"), "a.txt");
        std::fs::write(dir.join("a.txt"), b"1").unwrap();
        assert_eq!(free_name(&dir, "a.txt"), "a (2).txt");
        std::fs::write(dir.join("a (2).txt"), b"2").unwrap();
        assert_eq!(free_name(&dir, "a.txt"), "a (3).txt");
        std::fs::create_dir(dir.join("New folder")).unwrap();
        assert_eq!(free_name(&dir, "New folder"), "New folder (2)");
        std::fs::remove_dir_all(dir).unwrap();
    }

    /// Waits for every copy of `owner`'s to end, and says whether all of them went through.
    async fn copies_end(st: &Shared, owner: &str) -> bool {
        for _ in 0..200 {
            let jobs = st.jobs.list(owner);
            if jobs.iter().all(|j| j.state != "running") {
                return jobs.iter().all(|j| j.state == "done");
            }
            tokio::time::sleep(std::time::Duration::from_millis(25)).await;
        }
        false
    }

    // A copy out of a person's encrypted space comes out readable, so the box makes it only
    // when they have said yes; into it, and inside it, nothing is asked.
    #[tokio::test(flavor = "multi_thread")]
    async fn a_copy_out_of_a_private_space_is_made_only_when_the_person_says_yes() {
        use crate::wallet::tests::{call, scratch, sign_in, test_box};
        use axum::body::Body;
        use axum::http::{Request, header};
        use serde_json::json;
        use tower::ServiceExt;
        const PLANTED: &str = "planted private letter about the cabin";

        let root = scratch();
        let st = test_box(&root);
        st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
        std::fs::create_dir_all(st.root.join(PEOPLE_DIR).join("mom")).unwrap();
        st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
        let mom = sign_in(&st, "mom", "mom-password-1").await;

        // Mom keeps a letter in her own space: it is sealed on disk.
        let up = Request::builder()
            .method("PUT")
            .uri("/api/v1/upload?parent=People%2Fmom&name=letter.txt")
            .header(header::HOST, "127.0.0.1")
            .header(header::AUTHORIZATION, format!("Bearer {mom}"))
            .body(Body::from(PLANTED))
            .unwrap();
        let res = router(st.clone(), None).oneshot(up).await.unwrap();
        assert_eq!(res.status(), StatusCode::OK);
        let sealed = std::fs::read(st.root.join("People/mom/letter.txt")).unwrap();
        assert!(!sealed.windows(PLANTED.len()).any(|w| w == PLANTED.as_bytes()), "the letter is sealed in her space");

        // Out to Shared, unasked: refused, said why, and nothing is copied.
        let out = json!({ "ids": ["People/mom/letter.txt"], "target": SHARED_DIR });
        let refused = call(&st, "POST", "/copy", &mom, Some(out.clone())).await;
        assert_eq!(refused.status, StatusCode::CONFLICT, "{}", refused.text);
        assert_eq!(refused.body["unseal"], true);
        assert_eq!(refused.body["error"], UNSEAL_ASK);
        assert!(st.jobs.list("mom").is_empty(), "no copy was started");
        assert!(!st.root.join("Shared/letter.txt").exists());
        // Saying no in so many words is the same.
        let mut no = out.clone();
        no["unseal"] = json!(false);
        assert_eq!(call(&st, "POST", "/copy", &mom, Some(no)).await.status, StatusCode::CONFLICT);
        assert!(!st.root.join("Shared/letter.txt").exists());

        // She says yes: the copy in Shared reads as the letter, and her own stays sealed.
        let mut yes = out;
        yes["unseal"] = json!(true);
        let started = call(&st, "POST", "/copy", &mom, Some(yes)).await;
        assert_eq!(started.status, StatusCode::OK, "{}", started.text);
        assert!(copies_end(&st, "mom").await, "the copy went through");
        assert_eq!(std::fs::read_to_string(st.root.join("Shared/letter.txt")).unwrap(), PLANTED);
        assert_eq!(std::fs::read(st.root.join("People/mom/letter.txt")).unwrap(), sealed);

        // Back in, and from one folder of her space to another, nothing is asked: it stays sealed.
        std::fs::create_dir_all(st.root.join("People/mom/Kept")).unwrap();
        let back = call(&st, "POST", "/copy", &mom, Some(json!({ "ids": ["Shared/letter.txt"], "target": "People/mom/Kept" }))).await;
        assert_eq!(back.status, StatusCode::OK, "{}", back.text);
        let inside = call(&st, "POST", "/copy", &mom, Some(json!({ "ids": ["People/mom/letter.txt"], "target": "People/mom/Kept" }))).await;
        assert_eq!(inside.status, StatusCode::OK, "{}", inside.text);
        assert!(copies_end(&st, "mom").await, "both copies went through");
        for name in ["letter.txt", "letter (2).txt"] {
            let kept = std::fs::read(st.root.join("People/mom/Kept").join(name)).unwrap();
            assert!(!kept.windows(PLANTED.len()).any(|w| w == PLANTED.as_bytes()), "{name} is sealed");
        }
        std::fs::remove_dir_all(root).unwrap();
    }

    // A file sent to a folder on the box waits in the holding folder, is checked, is copied
    // and read back, and only then shows up under its name. A damaged one adds nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_upload_to_a_box_folder_is_checked_before_it_is_added() {
        use crate::wallet::tests::{scratch, test_box};
        use axum::body::Body;
        use axum::http::{Request, header};
        use tower::ServiceExt;

        let root = scratch();
        let mut st = test_box(&root);
        let rules = st.rules.clone();
        Arc::get_mut(&mut st).unwrap().host = Some(host::Host::new(&root, rules));
        let photos = plain_path(&scratch().canonicalize().unwrap());
        let parent: String = photos.to_string_lossy().bytes().map(|b| if b.is_ascii_alphanumeric() { (b as char).to_string() } else { format!("%{b:02X}") }).collect();
        let token = "t".repeat(64);
        let bytes = b"beach photo bytes".to_vec();
        let mut counter = landing::Counter::default();
        counter.add(&bytes);
        let good = counter.finish();
        let put = |query: String| {
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/host/upload?parent={parent}&name=beach.jpg{query}"))
                .header(header::HOST, "127.0.0.1")
                .header(header::AUTHORIZATION, format!("Bearer {token}"))
                // A box folder is administrative storage: the box token asks for Master by name.
                .header(master::HEADER, "on")
                .body(Body::from(bytes.clone()))
                .unwrap()
        };
        let holding = || std::fs::read_dir(st.root.join(META_DIR).join("tmp")).map(|d| d.count()).unwrap_or(0);
        let names = || {
            let mut n: Vec<String> = std::fs::read_dir(&photos).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            n.sort();
            n
        };

        let damaged = router(st.clone(), None).oneshot(put(format!("&size={}&sha256={}", good.size, "0".repeat(64)))).await.unwrap();
        let code = damaged.status();
        let why = axum::body::to_bytes(damaged.into_body(), usize::MAX).await.unwrap();
        assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{}", String::from_utf8_lossy(&why));
        let short = router(st.clone(), None).oneshot(put("&size=5".into())).await.unwrap();
        assert_eq!(short.status(), StatusCode::UNPROCESSABLE_ENTITY);
        assert!(names().is_empty(), "nothing was added: {:?}", names());
        assert_eq!(holding(), 0, "the holding folder was cleared");

        let sent = router(st.clone(), None).oneshot(put(format!("&size={}&sha256={}", good.size, good.sha256.to_uppercase()))).await.unwrap();
        assert_eq!(sent.status(), StatusCode::OK);
        let plain = router(st.clone(), None).oneshot(put(String::new())).await.unwrap();
        assert_eq!(plain.status(), StatusCode::OK, "a sender that says nothing is still checked by the read back");
        assert_eq!(names(), ["beach (2).jpg", "beach.jpg"]);
        assert_eq!(std::fs::read(photos.join("beach.jpg")).unwrap(), bytes);
        assert_eq!(holding(), 0, "nothing is left waiting");
        std::fs::remove_dir_all(&photos).unwrap();
        std::fs::remove_dir_all(root).unwrap();
    }

    // Every upload and download is kept in the transfer history: each person sees their own and
    // nobody else's, the owner included, with nothing to turn on first; a member never sees
    // the box's disk paths, and nothing can take a line out.
    #[tokio::test(flavor = "multi_thread")]
    async fn uploads_and_downloads_are_kept_and_shown_to_the_right_people() {
        use crate::wallet::tests::{call, scratch, sign_in, test_box};
        use axum::http::{Request, header};
        use tower::ServiceExt;

        let root = scratch();
        let st = test_box(&root);
        st.people.add("Mom", "correct horse battery", people::MEMBER).unwrap();
        let owner = "t".repeat(64);
        let mom = sign_in(&st, "Mom", "correct horse battery").await;
        let put = |bearer: &str, name: &str, query: &str, bytes: &'static [u8]| {
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/upload?parent=Shared&name={name}{query}"))
                .header(header::HOST, "127.0.0.1")
                .header(header::AUTHORIZATION, format!("Bearer {bearer}"))
                .body(Body::from(bytes))
                .unwrap()
        };
        let sent = router(st.clone(), None).oneshot(put(&owner, "beach.jpg", "&batch=b1&batchName=Trip", b"beach")).await.unwrap();
        assert_eq!(sent.status(), StatusCode::OK);
        let short = router(st.clone(), None).oneshot(put(&owner, "broken.jpg", "&size=99", b"short")).await.unwrap();
        assert_eq!(short.status(), StatusCode::UNPROCESSABLE_ENTITY);
        let hers = router(st.clone(), None).oneshot(put(&mom, "recipe.pdf", "", b"soup")).await.unwrap();
        assert_eq!(hers.status(), StatusCode::OK);
        let again = router(st.clone(), None).oneshot(put(&mom, "recipe.pdf", "", b"soup")).await.unwrap();
        assert_eq!(again.status(), StatusCode::OK);

        // A download link, saved to the end.
        let link = call(&st, "POST", "/download", &mom, Some(serde_json::json!({ "ids": ["Shared/recipe.pdf"] }))).await;
        assert_eq!(link.status, StatusCode::OK, "{}", link.text);
        let url = link.body["url"].as_str().unwrap().to_string();
        let got = router(st.clone(), None).oneshot(Request::builder().uri(url).header(header::HOST, "127.0.0.1").body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(axum::body::to_bytes(got.into_body(), usize::MAX).await.unwrap().as_ref(), b"soup");

        let rows = |a: &crate::wallet::tests::Answer| {
            a.body["history"].as_array().unwrap().iter().map(|r| format!("{} {} {} {}", r["person"].as_str().unwrap(), r["kind"].as_str().unwrap(), r["outcome"].as_str().unwrap(), r["place"].as_str().unwrap())).collect::<Vec<_>>()
        };
        let seen = call(&st, "GET", "/transfers", &owner, None).await;
        assert_eq!(seen.status, StatusCode::OK, "{}", seen.text);
        assert_eq!(
            rows(&seen),
            ["owner upload failed Shared/broken.jpg", "owner upload done Shared/beach.jpg"],
            "none of Mom's, before she ever chose anything"
        );
        assert!(!seen.text.contains("recipe") && rows(&call(&st, "GET", "/transfers?person=mom", &owner, None).await).is_empty());
        let first = &seen.body["history"][1];
        assert_eq!((first["batch"].as_str(), first["batchName"].as_str(), first["bytes"].as_u64()), (Some("b1"), Some("Trip"), Some(5)));
        assert!(first["disk"].as_str().unwrap().ends_with("beach.jpg"), "the owner sees where on the disk");
        assert!(seen.body["running"].as_array().unwrap().is_empty());

        let hers = call(&st, "GET", "/transfers", &mom, None).await;
        assert_eq!(rows(&hers).len(), 3, "Mom sees only her own: {:?}", rows(&hers));
        assert!(hers.body["history"].as_array().unwrap().iter().all(|r| r["disk"] == ""), "a member is not shown the disk paths");

        // Mom keeps hers from the owner; nothing of hers is gone, the owner just does not see it.
        assert_eq!(call(&st, "POST", "/transfers/private", &mom, Some(serde_json::json!({ "private": true }))).await.status, StatusCode::OK);
        assert_eq!(rows(&call(&st, "GET", "/transfers", &owner, None).await).len(), 2);
        assert_eq!(rows(&call(&st, "GET", "/transfers", &mom, None).await).len(), 3);
        // There is no call that removes or changes a line, and the chain holds.
        assert_eq!(call(&st, "POST", "/transfers/delete", &owner, Some(serde_json::json!({}))).await.status, StatusCode::NOT_FOUND);
        let verdict = call(&st, "GET", "/transfers/verify", &owner, None).await;
        assert_eq!((verdict.body["intact"].as_bool(), verdict.body["entries"].as_u64()), (Some(true), Some(5)));
        assert_eq!(call(&st, "GET", "/transfers/verify", &mom, None).await.status, StatusCode::FORBIDDEN);
        std::fs::remove_dir_all(root).unwrap();
    }

    // A file sent to the vault is checked against what the sender said before it is added,
    // into a shared folder and into a person's sealed space alike (there the check is on what
    // was sent, before sealing). A file that is not what was said adds nothing.
    #[tokio::test(flavor = "multi_thread")]
    async fn an_upload_to_the_vault_is_checked_before_it_is_added() {
        use crate::wallet::tests::{scratch, sign_in, test_box};
        use axum::body::Body;
        use axum::http::{Request, header};
        use tower::ServiceExt;

        let root = scratch();
        let st = test_box(&root);
        st.people.add("Mom", "first-password-1", people::MEMBER).unwrap();
        std::fs::create_dir_all(st.root.join(PEOPLE_DIR).join("mom")).unwrap();
        std::fs::create_dir_all(st.root.join(SHARED_DIR)).unwrap();
        st.people.set_password("mom", "first-password-1", "mom-password-1").unwrap();
        let mom = sign_in(&st, "mom", "mom-password-1").await;

        let bytes = b"a letter for the family".to_vec();
        let mut counter = landing::Counter::default();
        counter.add(&bytes);
        let good = counter.finish();
        let put = |parent: &str, query: String| {
            Request::builder()
                .method("PUT")
                .uri(format!("/api/v1/upload?parent={parent}&name=letter.txt{query}"))
                .header(header::HOST, "127.0.0.1")
                .header(header::AUTHORIZATION, format!("Bearer {mom}"))
                .body(Body::from(bytes.clone()))
                .unwrap()
        };
        let holding = || std::fs::read_dir(st.root.join(META_DIR).join("tmp")).map(|d| d.count()).unwrap_or(0);
        let names = |dir: &str| {
            let mut n: Vec<String> = std::fs::read_dir(st.root.join(dir)).unwrap().flatten().map(|e| e.file_name().to_string_lossy().into_owned()).collect();
            n.sort();
            n
        };

        for (parent, dir) in [("Shared", "Shared"), ("People%2Fmom", "People/mom")] {
            let damaged = router(st.clone(), None).oneshot(put(parent, format!("&size={}&sha256={}", good.size, "0".repeat(64)))).await.unwrap();
            assert_eq!(damaged.status(), StatusCode::UNPROCESSABLE_ENTITY, "{dir}");
            let short = router(st.clone(), None).oneshot(put(parent, "&size=5".into())).await.unwrap();
            let code = short.status();
            let why = axum::body::to_bytes(short.into_body(), usize::MAX).await.unwrap();
            assert_eq!(code, StatusCode::UNPROCESSABLE_ENTITY, "{dir}");
            assert!(String::from_utf8_lossy(&why).contains(&format!("{} bytes, not 5", good.size)), "{}", String::from_utf8_lossy(&why));
            assert!(names(dir).is_empty(), "nothing was added to {dir}: {:?}", names(dir));
            assert_eq!(holding(), 0, "the holding folder was cleared");

            let sent = router(st.clone(), None).oneshot(put(parent, format!("&size={}&sha256={}", good.size, good.sha256))).await.unwrap();
            assert_eq!(sent.status(), StatusCode::OK, "{dir}");
            let plain = router(st.clone(), None).oneshot(put(parent, String::new())).await.unwrap();
            assert_eq!(plain.status(), StatusCode::OK, "a sender that says nothing is still let in");
            assert_eq!(names(dir), ["letter (2).txt", "letter.txt"]);
            assert_eq!(holding(), 0, "nothing is left waiting");
        }
        assert_eq!(std::fs::read(st.root.join("Shared/letter.txt")).unwrap(), bytes);
        let sealed = std::fs::read(st.root.join("People/mom/letter.txt")).unwrap();
        assert!(!sealed.windows(bytes.len()).any(|w| w == bytes.as_slice()), "her copy is still sealed");
        std::fs::remove_dir_all(root).unwrap();
    }

    #[test]
    fn a_rename_across_drives_is_told_apart() {
        let other = std::io::Error::from_raw_os_error(if cfg!(windows) { 17 } else { 18 });
        assert!(is_other_drive(&other));
        assert!(!is_other_drive(&std::io::Error::from(std::io::ErrorKind::NotFound)));
    }

    #[test]
    fn every_route_on_both_routers_is_mapped_in_grants() {
        let root = std::env::temp_dir().join(format!("castled-routes-{}", random_hex(6)));
        let st = crate::wallet::tests::test_box(&root);
        for path in calls(&st).paths() {
            assert!(grants::need_of(path).is_some(), "private route {path} has no mapping in grants::need_of");
        }
        for path in door::door_calls().paths() {
            assert!(grants::door_need_of(path).is_some(), "door route {path} has no mapping in grants::door_need_of");
        }
        let _ = std::fs::remove_dir_all(root);
    }

    pub(crate) fn test_box_with_door(root: &Path, cloud: &str, apps_file: Option<PathBuf>) -> (Shared, Vec<u8>) {
        let key = vec![9u8; 32];
        let base = crate::wallet::tests::test_box(root);
        let meta = root.join(META_DIR);
        let cfg = door::Config {
            name: "home".into(),
            url: "https://castle.dogs.red/home".into(),
            origin: "https://castle.dogs.red".into(),
            bind: door::DEFAULT_BIND.parse().unwrap(),
            cloud: cloud.into(),
            keys: vec![key.clone()],
            apps: apps_file,
            uplink: false,
            owner: None,
            title: None,
        };
        let door = Arc::new(door::Door::open(cfg, &meta));
        let mut st = Arc::try_unwrap(base).ok().expect("unique test box");
        st.door = Some(door);
        (Arc::new(st), key)
    }

    pub(crate) fn edge_req(key: &[u8], method: &str, uri: &str) -> axum::http::request::Builder {
        let secs = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let sig = door::sign_edge(key, secs, method, uri);
        Request::builder()
            .method(method)
            .uri(uri)
            .header(header::HOST, "127.0.0.1:8788")
            .header("x-forwarded-host", "castle.dogs.red")
            .header("x-forwarded-proto", "https")
            .header("x-forwarded-for", "203.0.113.42")
            .header("x-castle-edge", sig)
    }

    #[tokio::test]
    async fn public_door_enforces_prefix_edge_auth_sessions_grants_and_upload_limit() {
        use tower::ServiceExt;
        let owner_token = "t".repeat(64);
        let root = std::env::temp_dir().join(format!("castled-door-e2e-{}", random_hex(6)));
        std::fs::create_dir_all(root.join(SHARED_DIR)).unwrap();
        let apps_file = root.join(META_DIR).join("apps.json");
        let (st, key) = test_box_with_door(&root, "https://castle.dogs.red", Some(apps_file.clone()));
        std::fs::write(&apps_file, r#"{"money24":{"title":"Money24","upstream":"http://127.0.0.1:18025","sensitive":true}}"#).unwrap();
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        st.door.as_ref().unwrap().remember("cloud-sam", Some("sam")).unwrap();
        let mut sam_grants = grants::Grants::door_default();
        sam_grants.apps.push("app:money24".into());
        sam_grants.storage.shared = grants::Level::Write; // adding to Shared is given, not the default
        st.grants.set("sam", sam_grants).unwrap();

        // 1. Without X-Castle-Edge, every request gets 401.
        let no_edge = door::router(st.clone())
            .oneshot(Request::builder().uri("/home/").header(header::HOST, "castle.dogs.red").body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(no_edge.status(), StatusCode::UNAUTHORIZED);

        // 2. Outside /<castle>/ gets 404 even with valid X-Castle-Edge.
        for outside in ["/", "/home", "/enter", "/api/v1/me", "/other/"] {
            let res = door::router(st.clone()).oneshot(edge_req(&key, "GET", outside).body(Body::empty()).unwrap()).await.unwrap();
            assert_eq!(res.status(), StatusCode::NOT_FOUND, "{outside}");
        }

        // 3. A ticket alone never starts a browser session.
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let bt = door::mint_test_ticket(&key, "home", "cloud-sam", "browsernonce0001", now + 60, false);
        let enter_uri = format!("/home/enter?t={bt}");
        let client = door::devices::tests::Client::new();
        client.trust(&st, "sam");
        let entered = client.enter(&st, &key, "browser", &bt).await;
        assert_eq!(entered.status(), StatusCode::OK);
        let set_cookie = entered.headers().get(header::SET_COOKIE).unwrap().to_str().unwrap().to_string();
        assert!(set_cookie.starts_with("__Secure-castle="), "{set_cookie}");
        assert!(set_cookie.contains("Path=/home/"), "{set_cookie}");
        assert!(set_cookie.contains("HttpOnly") && set_cookie.contains("Secure") && set_cookie.contains("SameSite=Strict"), "{set_cookie}");
        let cookie_pair = set_cookie.split(';').next().unwrap().to_string();

        let browser = door::devices::tests::body(entered).await;
        assert_eq!(browser["next"], "/home/apps/money24/desk");
        let replay = door::router(st.clone()).oneshot(edge_req(&key, "GET", &enter_uri).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(replay.status(), StatusCode::FORBIDDEN);

        // 4. Only the approved app's proof returns a bearer session.
        let at = door::mint_test_ticket(&key, "home", "cloud-sam", "appticketnonce01", now + 60, true);
        let app_body = door::devices::tests::body(client.enter(&st, &key, "app", &at).await).await;
        let door_bearer = app_body["session"].as_str().unwrap().to_string();
        let sid = app_body["sessionId"].as_str().unwrap();

        // Door session refused on private router.
        let priv_refused = router(st.clone(), None)
            .oneshot(Request::builder().uri("/api/v1/me").header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {door_bearer}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(priv_refused.status(), StatusCode::UNAUTHORIZED);

        // Private session refused on door router.
        let home_sess = st.sessions.start("Laptop", "sam", None).unwrap();
        let door_refused = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/api/v1/me").header(header::AUTHORIZATION, format!("Bearer {}", home_sess.secret)).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(door_refused.status(), StatusCode::UNAUTHORIZED);

        // 5. GET /home/api/v1/me returns { admin, door, grants, apps } with /<castle>/apps/<id>/.
        let me_res = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/api/v1/me").header("castle-proof", client.proof(browser["sessionId"].as_str().unwrap(),"GET","/home/api/v1/me","")).header(header::COOKIE, &cookie_pair).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(me_res.status(), StatusCode::OK);
        let me_json: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(me_res.into_body(), 1024 * 64).await.unwrap()).unwrap();
        assert_eq!(me_json["admin"], false);
        assert_eq!(me_json["door"], true);
        assert_eq!(me_json["apps"][0]["path"], "/home/apps/money24/");

        // 6. Upload past 100 MB through the door returns clear 413.
        let over = door::MAX_DOOR_UPLOAD + 1;
        let big = door::router(st.clone())
            .oneshot(
                edge_req(&key, "PUT", &format!("/home/api/v1/upload?parent=Shared&name=huge.bin&size={over}"))
                    .header(header::AUTHORIZATION, format!("Bearer {door_bearer}"))
                    .header(header::CONTENT_LENGTH, over.to_string())
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(big.status(), StatusCode::PAYLOAD_TOO_LARGE);

        // 6b. A file of any size goes through the door in pieces, each under the limit.
        let started = door::router(st.clone())
            .oneshot(
                edge_req(&key, "POST", "/home/api/v1/upload/parts/start")
                    .header("castle-proof", client.proof(sid,"POST","/home/api/v1/upload/parts/start",&serde_json::json!({ "parent": "Shared", "name": "pieces.bin", "size": 10 }).to_string()))
                    .header(header::AUTHORIZATION, format!("Bearer {door_bearer}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::json!({ "parent": "Shared", "name": "pieces.bin", "size": 10 }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(started.status(), StatusCode::OK);
        let started: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(started.into_body(), 4096).await.unwrap()).unwrap();
        let id = started["id"].as_str().unwrap().to_string();
        for (at, piece) in [(0, "hello"), (5, "world")] {
            let sent = door::router(st.clone())
                .oneshot(
                    edge_req(&key, "PUT", &format!("/home/api/v1/upload/parts/{id}?at={at}"))
                        .header("castle-proof", client.proof(sid,"PUT",&format!("/home/api/v1/upload/parts/{id}?at={at}"),piece))
                        .header(header::AUTHORIZATION, format!("Bearer {door_bearer}"))
                        .header(header::CONTENT_LENGTH, "5")
                        .body(Body::from(piece))
                        .unwrap(),
                )
                .await
                .unwrap();
            assert_eq!(sent.status(), StatusCode::OK);
        }
        assert_eq!(std::fs::read(st.root.join(SHARED_DIR).join("pieces.bin")).unwrap(), b"helloworld");

        // 7. Narrowing grants via PUT /api/v1/people/sam/grants ends Sam's door sessions immediately.
        let narrow = router(st.clone(), None)
            .oneshot(
                Request::builder()
                    .method("PUT")
                    .uri("/api/v1/people/sam/grants")
                    .header(header::HOST, "127.0.0.1")
                    .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::json!({ "storage": { "shared": "read", "home": "none", "folders": [] }, "apps": ["storage"] }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(narrow.status(), StatusCode::OK);

        let after_narrow = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/api/v1/me").header(header::AUTHORIZATION, format!("Bearer {door_bearer}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(after_narrow.status(), StatusCode::UNAUTHORIZED, "narrowing grants ends door sessions immediately");
        assert!(st.sessions.check(&home_sess.secret).is_some(), "home sessions survive");

        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn the_door_serves_the_same_castle_owner_controls_included() {
        use tower::ServiceExt;
        let root = std::env::temp_dir().join(format!("castled-door-same-{}", random_hex(6)));
        std::fs::create_dir_all(root.join(SHARED_DIR)).unwrap();
        let (st, key) = test_box_with_door(&root, "https://castle.dogs.red", None);
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        let door = st.door.as_ref().unwrap();
        door.remember("cloud-owner", Some("owner")).unwrap();
        door.remember("cloud-sam", Some("sam")).unwrap();
        let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs();
        let client = Arc::new(door::devices::tests::Client::new());
        let enter = |cloud: &'static str, nonce: &'static str| {
            let st = st.clone();
            let key = key.clone();
            let client = client.clone();
            async move {
                let t = door::mint_test_ticket(&key, "home", cloud, nonce, now + 60, true);
                client.trust(&st, &st.door.as_ref().unwrap().member(cloud).unwrap());
                let res = client.enter(&st,&key,"app",&t).await;
                assert_eq!(res.status(), StatusCode::OK, "{cloud} enters");
                door::devices::tests::body(res).await["session"].as_str().unwrap().to_string()
            }
        };
        let owner = enter("cloud-owner", "ownerticketnonce").await;
        let sam = enter("cloud-sam", "samticketnonce01").await;
        let owner_id = st.sessions.inspect_door(&owner).unwrap().id;
        let people = |bearer: String| {
            let client = client.clone();
            let id = st.sessions.inspect_door(&bearer).unwrap().id;
            let st = st.clone();
            let key = key.clone();
            async move {
                door::router(st)
                    .oneshot(edge_req(&key, "GET", "/home/api/v1/people/sam/grants").header("castle-proof",client.proof(&id,"GET","/home/api/v1/people/sam/grants","")).header(header::AUTHORIZATION, format!("Bearer {bearer}")).body(Body::empty()).unwrap())
                    .await
                    .unwrap()
                    .status()
            }
        };
        assert_eq!(people(owner.clone()).await, StatusCode::OK, "the owner has owner controls on the web too");
        assert_eq!(people(sam).await, StatusCode::FORBIDDEN, "a member still does not");
        let me = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/api/v1/me").header("castle-proof",client.proof(&owner_id,"GET","/home/api/v1/me","")).header(header::AUTHORIZATION, format!("Bearer {owner}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        let me: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(me.into_body(), 1 << 16).await.unwrap()).unwrap();
        assert_eq!(me["admin"], true);
        // A signed-in person is never rate limited; a stranger is, after 600 calls a minute.
        for i in 0..700 {
            let res = door::router(st.clone())
                .oneshot(edge_req(&key, "GET", "/home/api/v1/me").header("castle-proof",client.proof(&owner_id,"GET","/home/api/v1/me","")).header(header::AUTHORIZATION, format!("Bearer {owner}")).body(Body::empty()).unwrap())
                .await
                .unwrap();
            assert_eq!(res.status(), StatusCode::OK, "signed-in call {i}");
        }
        let mut limited = false;
        for _ in 0..700 {
            let res = door::router(st.clone()).oneshot(edge_req(&key, "GET", "/home/api/v1/me").body(Body::empty()).unwrap()).await.unwrap();
            if res.status() == StatusCode::TOO_MANY_REQUESTS {
                limited = true;
                break;
            }
        }
        assert!(limited, "strangers are still limited");
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn public_door_apps_proxy_checks_headers_cookies_sensitive_device_and_12h_age() {
        use tower::ServiceExt;
        let owner_token = "t".repeat(64);
        let root = std::env::temp_dir().join(format!("castled-door-apps-{}", random_hex(6)));
        std::fs::create_dir_all(root.join(META_DIR)).unwrap();

        // Start a tiny mock upstream app on loopback.
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let up_addr = listener.local_addr().unwrap();
        let up_app = Router::new().fallback(|req: Request| async move {
            let path = req.uri().path_and_query().map(|p| p.as_str()).unwrap_or("").to_string();
            let person = req.headers().get("x-castle-person").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let xfh = req.headers().get("x-forwarded-host").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let xfp = req.headers().get("x-forwarded-proto").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let xff = req.headers().get("x-forwarded-for").and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let cookie = req.headers().get(header::COOKIE).and_then(|v| v.to_str().ok()).unwrap_or("").to_string();
            let has_edge = req.headers().contains_key("x-castle-edge");
            let mut res = Json(serde_json::json!({
                "path": path, "person": person, "xfh": xfh, "xfp": xfp, "xff": xff, "cookie": cookie, "has_edge": has_edge
            }))
            .into_response();
            res.headers_mut().append(header::SET_COOKIE, "ok=1; Path=/home/apps/money24/".parse().unwrap());
            res.headers_mut().append(header::SET_COOKIE, "bad=1; Path=/".parse().unwrap());
            res
        });
        let up_task = tokio::spawn(async move {
            let _ = axum::serve(listener, up_app).await;
        });

        let apps_file = root.join(META_DIR).join("apps.json");
        std::fs::write(&apps_file, serde_json::json!({ "money24": { "title": "Money24", "upstream": format!("http://{up_addr}"), "sensitive": true } }).to_string()).unwrap();

        let (st, key) = test_box_with_door(&root, "https://castle.dogs.red", Some(apps_file));
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        let mut g = grants::Grants::door_default();
        g.apps.push("app:money24".into());
        st.grants.set("sam", g).unwrap();
        let client = door::devices::tests::Client::new();
        let sess = st.sessions.start_door("iPhone Safari", "sam", "", &client.trust(&st,"sam")).unwrap();

        // 1. Before device approval, sensitive app shows waiting page (403).
        let wait = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/apps/money24/desk?a=1").header("castle-proof",client.proof(&sess.view.id,"GET","/home/apps/money24/desk?a=1","")).header(header::COOKIE, format!("__Secure-castle={}; __Host-door=secret; ui=dark", sess.secret)).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(wait.status(), StatusCode::FORBIDDEN);
        let wait_html = String::from_utf8_lossy(&axum::body::to_bytes(wait.into_body(), 1024 * 64).await.unwrap()).to_string();
        assert!(wait_html.contains("/home/door-wait.js") && wait_html.contains("data-base=\"/home\""), "{wait_html}");

        // 2. Admin approves device on private router.
        let approve = router(st.clone(), None)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/door/apps/decide")
                    .header(header::HOST, "127.0.0.1")
                    .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::json!({ "session": sess.view.id, "app": "money24", "approve": true }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(approve.status(), StatusCode::OK);

        // 3. Now request proxies cleanly with path unchanged, stripped cookies/edge header, and filtered Set-Cookie.
        let proxied = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/apps/money24/desk?a=1").header("castle-proof",client.proof(&sess.view.id,"GET","/home/apps/money24/desk?a=1","")).header(header::COOKIE, format!("__Secure-castle={}; __Host-door=secret; ui=dark", sess.secret)).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(proxied.status(), StatusCode::OK);
        let set_cookies: Vec<&str> = proxied.headers().get_all(header::SET_COOKIE).iter().filter_map(|v| v.to_str().ok()).collect();
        assert_eq!(set_cookies, vec!["ok=1; Path=/home/apps/money24/; Secure; HttpOnly"]);
        let echoed: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(proxied.into_body(), 1024 * 64).await.unwrap()).unwrap();
        assert_eq!(echoed["path"], "/home/apps/money24/desk?a=1");
        assert_eq!(echoed["person"], "sam");
        assert_eq!(echoed["xfh"], "castle.dogs.red");
        assert_eq!(echoed["xfp"], "https");
        assert_eq!(echoed["xff"], "203.0.113.42");
        assert_eq!(echoed["cookie"], "ui=dark");
        assert_eq!(echoed["has_edge"], false);

        // 4. Non-GET with cookie requires Origin == https://castle.dogs.red.
        let bad_origin = door::router(st.clone())
            .oneshot(
                edge_req(&key, "POST", "/home/apps/money24/order").header("castle-proof",client.proof(&sess.view.id,"POST","/home/apps/money24/order",""))
                    .header(header::COOKIE, format!("__Secure-castle={}", sess.secret))
                    .header(header::ORIGIN, "https://evil.example")
                    .body(Body::empty())
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(bad_origin.status(), StatusCode::FORBIDDEN);

        // 5. Session older than 12 hours is refused (401) for sensitive app even when approved.
        st.sessions.backdate_created(&sess.view.id, std::time::Duration::from_secs(12 * 60 * 60 + 5));
        let stale = door::router(st.clone())
            .oneshot(edge_req(&key, "GET", "/home/apps/money24/desk").header("castle-proof",client.proof(&sess.view.id,"GET","/home/apps/money24/desk","")).header(header::COOKIE, format!("__Secure-castle={}", sess.secret)).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(stale.status(), StatusCode::UNAUTHORIZED);

        up_task.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn public_door_invites_create_edit_status_and_decide_with_grants_override() {
        use tower::ServiceExt;
        let owner_token = "t".repeat(64);
        let root = std::env::temp_dir().join(format!("castled-door-inv-{}", random_hex(6)));
        std::fs::create_dir_all(root.join(META_DIR)).unwrap();
        std::fs::create_dir_all(root.join(SHARED_DIR)).unwrap();

        let captured: Arc<Mutex<Vec<(String, serde_json::Value)>>> = Arc::new(Mutex::new(Vec::new()));
        let cap = captured.clone();
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cloud_addr = listener.local_addr().unwrap();
        let cloud_app = Router::new().fallback(move |req: Request| {
            let cap = cap.clone();
            async move {
                let path = req.uri().path().to_string();
                let bytes = axum::body::to_bytes(req.into_body(), 1024 * 64).await.unwrap();
                let body: serde_json::Value = if bytes.is_empty() { serde_json::json!({}) } else { serde_json::from_slice(&bytes).unwrap_or_default() };
                cap.lock().unwrap().push((path.clone(), body.clone()));
                match path.as_str() {
                    "/api/door/box/invites" => {
                        if body.is_object() && body.get("expires").is_some() {
                            Json(serde_json::json!({
                                "invite": { "id": "inv-1", "key": "secretkey", "expires": body["expires"], "maxUses": body["maxUses"], "onePerson": body["onePerson"], "uses": 0, "revoked": false },
                                "url": "https://castle.dogs.red/home/invite?k=secretkey"
                            }))
                            .into_response()
                        } else {
                            Json(serde_json::json!({
                                "invites": [
                                    { "id": "inv-1", "expires": 2_000_000_000u64, "maxUses": 3, "uses": 1, "revoked": false },
                                    { "id": "inv-old", "expires": 1_000_000_000u64, "maxUses": 1, "uses": 0, "revoked": false },
                                    { "id": "inv-used", "expires": 2_000_000_000u64, "maxUses": 1, "uses": 1, "revoked": false },
                                    { "id": "inv-rev", "expires": 2_000_000_000u64, "maxUses": 5, "uses": 0, "revoked": true }
                                ]
                            }))
                            .into_response()
                        }
                    }
                    "/api/door/box/invites/edit" => Json(serde_json::json!({ "ok": true, "id": body["id"] })).into_response(),
                    "/api/door/box/requests" => Json(serde_json::json!({
                        "requests": [{ "person": "cloud-mom", "name": "Mom", "status": "pending", "invite": "inv-1", "role": "member" }]
                    }))
                    .into_response(),
                    "/api/door/box/decide" => Json(serde_json::json!({ "ok": true })).into_response(),
                    _ => StatusCode::NOT_FOUND.into_response(),
                }
            }
        });
        let cloud_task = tokio::spawn(async move {
            let _ = axum::serve(listener, cloud_app).await;
        });

        let apps_file = root.join(META_DIR).join("apps.json");
        std::fs::write(&apps_file, r#"{"money24":{"title":"Money24","upstream":"http://127.0.0.1:8025","sensitive":true}}"#).unwrap();
        let (st, key) = test_box_with_door(&root, &format!("http://{cloud_addr}"), Some(apps_file));
        let joining = door::devices::tests::Client::new();
        let join_ticket = door::mint_test_ticket_of(&key, "home", "cloud-mom", &random_hex(16), std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).unwrap().as_secs() + 60, Some("join"));
        assert_eq!(joining.enter(&st, &key, "join", &join_ticket).await.status(), 202);

        // 1. Create invite with grants, note, maxUses, onePerson, label.
        let make = router(st.clone(), None)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/door/invites")
                    .header(header::HOST, "127.0.0.1")
                    .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "label": "For Mom",
                            "expiresIn": 86400,
                            "maxUses": 2,
                            "onePerson": true,
                            "note": "Welcome home!",
                            "grants": { "storage": { "shared": "write", "home": "none", "folders": [] }, "apps": ["storage", "app:money24"] }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(make.status(), StatusCode::OK);
        {
            let log = captured.lock().unwrap();
            let (p, body) = log.last().unwrap();
            assert_eq!(p, "/api/door/box/invites");
            assert_eq!(body["maxUses"], 2);
            assert_eq!(body["onePerson"], true);
            assert_eq!(body["label"], "For Mom");
            assert_eq!(body["note"], "Welcome home!");
            assert_eq!(body["summary"], serde_json::json!(["Shared folder: add files", "Money24 (needs approval of each device)"]));
        }

        // 2. Edit invite via POST /api/v1/door/invites/edit.
        let edit = router(st.clone(), None)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/door/invites/edit")
                    .header(header::HOST, "127.0.0.1")
                    .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(serde_json::json!({ "id": "inv-1", "maxUses": 3, "note": "Updated note" }).to_string()))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(edit.status(), StatusCode::OK);
        {
            let log = captured.lock().unwrap();
            let (p, body) = log.last().unwrap();
            assert_eq!(p, "/api/door/box/invites/edit");
            assert_eq!(body["id"], "inv-1");
            assert_eq!(body["maxUses"], 3);
            assert_eq!(body["note"], "Updated note");
        }

        // 3. GET /api/v1/door returns invites with state, usedBy, boundPerson, label, note, grants.
        let status_res = router(st.clone(), None)
            .oneshot(Request::builder().uri("/api/v1/door").header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {owner_token}")).body(Body::empty()).unwrap())
            .await
            .unwrap();
        assert_eq!(status_res.status(), StatusCode::OK);
        let status_json: serde_json::Value = serde_json::from_slice(&axum::body::to_bytes(status_res.into_body(), 1024 * 64).await.unwrap()).unwrap();
        let invites = status_json["invites"].as_array().unwrap();
        assert_eq!(invites[0]["state"], "live");
        assert_eq!(invites[0]["label"], "For Mom");
        assert_eq!(invites[0]["note"], "Updated note");
        assert_eq!(invites[0]["boundPerson"], "cloud-mom");
        assert_eq!(invites[0]["usedBy"][0]["person"], "cloud-mom");
        assert_eq!(invites[1]["state"], "expired");
        assert_eq!(invites[2]["state"], "used");
        assert_eq!(invites[3]["state"], "revoked");

        // 4. Approve with explicit grants override via POST /api/v1/door/decide.
        let decide_res = router(st.clone(), None)
            .oneshot(
                Request::builder()
                    .method("POST")
                    .uri("/api/v1/door/decide")
                    .header(header::HOST, "127.0.0.1")
                    .header(header::AUTHORIZATION, format!("Bearer {owner_token}"))
                    .header(header::CONTENT_TYPE, "application/json")
                    .body(Body::from(
                        serde_json::json!({
                            "person": "cloud-mom",
                            "device": status_json["requests"][0]["joiningDevice"]["id"],
                            "approve": true,
                            "grants": { "storage": { "shared": "read", "home": "none", "folders": [] }, "apps": ["storage"] }
                        })
                        .to_string(),
                    ))
                    .unwrap(),
            )
            .await
            .unwrap();
        assert_eq!(decide_res.status(), StatusCode::OK);
        let mom_grants = st.grants.kept("mom").unwrap();
        assert_eq!(mom_grants.storage.shared, grants::Level::Read);
        assert_eq!(mom_grants.apps, vec!["storage"]);

        cloud_task.abort();
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn first_time_storage_root_failure_leaves_no_active_root_and_retry_finishes_cleanly() {
        use tower::ServiceExt;
        let dir = std::env::temp_dir().join(format!("castled-first-root-{}", random_hex(6)));
        let vault = dir.join("vault");
        let target = dir.join("Storage");
        std::fs::create_dir_all(&target).unwrap();
        // Put a regular file at `target/shared` so layout creation fails during first-time setup.
        std::fs::write(target.join(storage::SHARED_DIR), b"in the way").unwrap();

        let st = crate::wallet::tests::test_box(&vault);
        let owner_token = st.token.read().unwrap().clone();
        // Give a member a Shared/Photos grant to confirm grant migration runs once retry succeeds.
        let sam = st.people.add("Sam", "strong-pass-1234", "member").unwrap();
        let mut sam_grants = grants::Grants::default();
        sam_grants.storage.folders.push(grants::Folder { path: "Shared/Photos".into(), mode: grants::Level::Read });
        st.grants.set(&sam.id, sam_grants).unwrap();

        let post_root = |path: &Path| {
            let st = st.clone();
            let token = owner_token.clone();
            let path_str = path.to_string_lossy().into_owned();
            async move {
                router(st, None)
                    .oneshot(
                        Request::builder()
                            .method("POST")
                            .uri("/api/v1/storage/root")
                            .header(header::HOST, "127.0.0.1")
                            .header(header::AUTHORIZATION, format!("Bearer {token}"))
                            .header(header::CONTENT_TYPE, "application/json")
                            .body(Body::from(serde_json::json!({ "path": path_str }).to_string()))
                            .unwrap(),
                    )
                    .await
                    .unwrap()
            }
        };

        let failed = post_root(&target).await;
        assert_eq!(failed.status(), StatusCode::CONFLICT, "broken layout must fail");
        assert!(st.files.root().is_none(), "failed first-time setup must NOT leave the broken root active");

        // Fix the blocker and retry with the exact same path.
        std::fs::remove_file(target.join(storage::SHARED_DIR)).unwrap();
        let ok = post_root(&target).await;
        assert_eq!(ok.status(), StatusCode::OK);
        assert!(st.files.root().is_some() && st.files.is_ready());
        assert!(target.join(storage::SHARED_DIR).join("Pictures").is_dir());
        assert_eq!(st.grants.kept(&sam.id).unwrap().storage.folders[0].path, "shared/Photos");

        // Even if a root was previously marked unready with an unmigrated grant, retrying the same
        // path completes setup and grant migration instead of short-circuiting.
        let mut stale = grants::Grants::default();
        stale.storage.folders.push(grants::Folder { path: "Shared/Docs".into(), mode: grants::Level::Read });
        st.grants.set(&sam.id, stale).unwrap();
        st.files.set_ready(false);
        let retry = post_root(&target).await;
        assert_eq!(retry.status(), StatusCode::OK);
        assert!(st.files.is_ready());
        assert_eq!(st.grants.kept(&sam.id).unwrap().storage.folders[0].path, "shared/Docs");

        let _ = std::fs::remove_dir_all(dir);
    }
}

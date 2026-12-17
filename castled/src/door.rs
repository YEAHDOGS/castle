//! The public door: how a member reaches this box from a phone's browser with nothing installed,
//! or from the Castle app away from home, at `https://castle.dogs.red/<castle>/`.
//!
//! The box stays closed to the internet but for this one loopback listener (`127.0.0.1:8788`),
//! reached exclusively through a Cloudflare Tunnel + Workers VPC binding that publishes no
//! hostname of its own. Every request arriving here must carry a valid, fresh (±90 s)
//! `X-Castle-Edge` HMAC signed with the box's door secret; without it the router refuses with
//! 401 before trusting `X-Forwarded-For` or routing anything.
//!
//! The public router gives the same Castle roles and grants as the private router, but for
//! what changes only at the computer itself. A ticket from castle.dogs.red only says which
//! account signed in there: castle.dogs.red holds the door secret, so its word alone opens
//! nothing. The device must be one the Owner (or an admin, for a member) allowed on this box,
//! it signs a challenge to get its session, and it signs every call after that
//! (door/devices.rs, notes/zero-trust.md).
//!
//! The same secret signs the box's own calls to `castle.dogs.red`: join requests and owner
//! links (each new one goes to the Global log, so the Owner's app shows it at once), approving
//! and denying them, the invites the Owner makes and edits in the app, the castle's base page,
//! and the box's own shown name and door address.

use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicBool, AtomicU8, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{any, get, post},
};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use subtle::ConstantTimeEq;

use crate::{ApiError, ApiResult, Caller, Shared, grants, people};

pub mod apps;
pub mod devices;
pub mod page;
pub mod pair;
pub mod seal;
pub mod uplink;

/// Where the door listens unless CASTLE_DOOR_BIND says otherwise. cloudflared forwards to it.
pub const DEFAULT_BIND: &str = "127.0.0.1:8788";
pub const DEFAULT_CLOUD: &str = "https://castle.dogs.red";
pub(crate) const KEY_FILE: &str = "door.key";
const MEMBERS_FILE: &str = "door.json";
const COOKIE: &str = "__Secure-castle";
/// Sent by the member page on every call that changes something. A page on another site
/// cannot send it without asking first, and the door never says yes, so no other site can
/// make a signed-in browser upload.
const CSRF_HEADER: &str = "x-castle-door";
/// Edge authentication header set by castle.dogs.red's edge proxy on every forwarded request.
const EDGE_HEADER: &str = "x-castle-edge";
const TICKET_LABEL: &str = "castle-ticket\n";
const BOX_LABEL: &str = "castle-box\n";
const EDGE_LABEL: &str = "castle-edge\n";
/// Allowed clock skew on `X-Castle-Edge` signatures (±90 s).
const EDGE_MAX_SKEW: u64 = 90;
/// A ticket lives 60 seconds; this much clock difference between Cloudflare and the box is
/// forgiven on top.
const TICKET_MAX_AHEAD: u64 = 120;
/// How long a hand-off from the app to the browser (POST /handoff) stays good, in seconds.
const HANDOFF_SECS: u64 = 60;
const MIN_KEY_BYTES: usize = 32;
const MAX_TICKET_CHARS: usize = 2048;
const MAX_NONCES: usize = 10_000;
/// Calls per address per minute, and for everyone together.
const PER_ADDRESS: u32 = 600;
const ENTER_PER_ADDRESS: u32 = 20;
/// New sealed sessions from one address per minute: an app makes one, and again after a restart.
const HELLO_PER_ADDRESS: u32 = 30;
/// Media and download links (each carries its own permission) from one address per minute.
const TICKET_PER_ADDRESS: u32 = 6000;
/// Everyone not signed in, together.
const OVERALL: u32 = 20_000;
const LIMIT_WINDOW: Duration = Duration::from_secs(60);
/// Small bodies everywhere but uploads.
const MAX_BODY: usize = 64 * 1024;
/// Maximum upload / request body through the public door (Cloudflare's 100 MB request cap).
pub const MAX_DOOR_UPLOAD: u64 = 100 * 1024 * 1024;
/// A call that is not a download or an upload is answered within this, or dropped.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const CLOUD_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the box asks castle.dogs.red for new join requests.
pub const LOOK_EVERY: Duration = Duration::from_secs(20);
/// How often a box with its uplink open looks for join requests without being nudged.
pub const UPLINKED_LOOK_EVERY: Duration = Duration::from_secs(5 * 60);
const MAX_SEEN: usize = 2000;
const GUEST: &str = "Guest";
const MAX_GUESTS: usize = 50;
/// Headers only Tailscale may set on the private door; stripped on the public door.
const TAILNET_HEADERS: [&str; 4] = ["tailscale-user-login", "tailscale-user-name", "tailscale-user-profile-pic", "tailscale-headers-info"];
const CONTENT_POLICY: &str = "default-src 'self'; script-src 'self' 'wasm-unsafe-eval'; style-src 'self' 'unsafe-inline'; font-src 'self' data:; img-src 'self' blob: data:; media-src 'self' blob:; connect-src 'self' https://castle.dogs.red; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const PAGE_HTML: &str = include_str!("door/index.html");
const PAGE_JS: &str = include_str!("door/door.js");
const PAGE_CSS: &str = include_str!("door/door.css");
const WAIT_JS: &str = include_str!("door/wait.js");
/// Pages from other sites that may call the door's API: the Castle app's own webviews, and
/// a Castle app served from a tailnet name. Never with cookies: they send a bearer session.
const APP_ORIGINS: [&str; 3] = ["tauri://localhost", "http://tauri.localhost", "https://tauri.localhost"];
/// Invite bounds.
const MAX_LABEL_CHARS: usize = 60;
const MAX_NOTE_CHARS: usize = 280;
const MAX_INVITE_EXPIRES_SECS: u64 = 90 * 24 * 60 * 60;
const MAX_INVITE_USES: u32 = 50;
const MAX_PRESETS: usize = 500;

/// Castle-name bounds and reserved first path segments on castle.dogs.red.
const MIN_CASTLE_NAME: usize = 4;
const MAX_CASTLE_NAME: usize = 30;
const RESERVED_CASTLE_NAMES: &[&str] = &[
    "u", "account", "link", "claim", "sso-callback", "demo", "api", "assets", "invite", "apps", "static", "_", "admin", "login", "signin", "signup", "join", "auth", "settings", "health", "status",
    "privacy", "docs", "thanks", "derp", "cdn-cgi", "new", "pair", "install",
];

/// Validates and normalizes a castle name:
/// 4 to 30 characters, lowercase ASCII `[a-z0-9-]`, spaces normalized to hyphens,
/// no leading/trailing/double hyphens, and not a reserved path segment.
pub fn clean_castle_name(raw: &str) -> Result<String, String> {
    let name: String = raw.trim().to_ascii_lowercase().replace(' ', "-");
    if name.len() < MIN_CASTLE_NAME || name.len() > MAX_CASTLE_NAME {
        return Err(format!("castle name must be {MIN_CASTLE_NAME} to {MAX_CASTLE_NAME} characters"));
    }
    if !name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-') {
        return Err("castle name may use only lowercase letters, digits and hyphens".into());
    }
    if name.starts_with('-') || name.ends_with('-') || name.contains("--") {
        return Err("castle name may not start, end or repeat hyphens".into());
    }
    if RESERVED_CASTLE_NAMES.contains(&name.as_str()) {
        return Err(format!("castle name {name:?} is reserved"));
    }
    Ok(name)
}

/// Visitor IP extracted only after `X-Castle-Edge` verification succeeded, and where
/// Cloudflare places it ("Dallas, US", from the edge's `X-Castle-Place`; empty if unknown).
#[derive(Clone, Debug)]
pub(crate) struct EdgeVisitor(pub String, pub String);

/// The edge's `X-Castle-Place`, percent-decoded: one short printable line, or empty.
fn edge_place(headers: &HeaderMap) -> String {
    let raw = headers.get("x-castle-place").and_then(|v| v.to_str().ok()).unwrap_or("");
    let bytes = raw.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        let hex = |b: u8| (b as char).to_digit(16);
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let (Some(h), Some(l)) = (hex(bytes[i + 1]), hex(bytes[i + 2])) {
                out.push((h * 16 + l) as u8);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    let text = String::from_utf8_lossy(&out);
    text.chars().filter(|c| !c.is_control()).take(60).collect::<String>().trim().to_string()
}

/// Known sign-in addresses kept, oldest dropped first.
const MAX_NETWORKS: usize = 500;

/// A door device in two or three words for a phone notification: "Android app",
/// "Windows app", "iPhone Safari".
fn short_device(device: &str) -> String {
    let device = device.trim_end_matches(" (public door)");
    match device.strip_prefix("Castle app, ") {
        Some(browser) => format!("{} app", browser.split(' ').next().unwrap_or("Castle")),
        None => device.chars().take(24).collect(),
    }
}

/// "47.223.253.156 Dallas, US", or the IP alone when Cloudflare did not say where.
fn at_place(from: &str, place: &str) -> String {
    if place.is_empty() { from.to_string() } else { format!("{from} {place}") }
}

/// A door sign-in for the Global log and the phone's notification, IP first, in about ten
/// words: "47.223.253.156 Dallas, US · NEW IP · owner, Android app".
fn signin_line(from: &str, place: &str, new: bool, who: &str, device: &str) -> String {
    let at = at_place(from, place);
    let new = if new { " · NEW IP" } else { "" };
    format!("{at}{new} · {who}, {}", short_device(device))
}

/// What a box with a public door was started with.
pub struct Config {
    /// The castle's address name at castle.dogs.red (validated).
    pub name: String,
    /// This door's public base URL (`https://castle.dogs.red/<castle>`).
    pub url: String,
    /// The origin of `url` (`https://castle.dogs.red`), used for Origin / Host checks.
    pub origin: String,
    pub bind: SocketAddr,
    pub cloud: String,
    /// Secrets, newest first.
    pub keys: Vec<Vec<u8>>,
    /// The apps registry (door/apps.rs): CASTLE_APPS, or `apps.json` in the state folder.
    pub apps: Option<PathBuf>,
    /// castle.dogs.red reaches this box down the box's own WebSocket (door/uplink.rs), not
    /// through cloudflared: every box paired at castle.dogs.red/pair.
    pub uplink: bool,
    /// The castle.dogs.red account that made this castle (door-pair.json): the box's Owner.
    pub owner: Option<String>,
    /// The castle's shown name, from CASTLE_DOOR_TITLE or the pairing.
    pub title: Option<String>,
}

/// Extracts `https://<host>[:port]` from an `https://` URL.
fn origin_of(url: &str) -> Option<String> {
    let rest = url.strip_prefix("https://")?;
    let host = rest.split('/').next()?;
    if host.is_empty() {
        return None;
    }
    Some(format!("https://{host}"))
}

impl Config {
    /// The door's settings from the environment: CASTLE_DOOR_NAME turns it on;
    /// CASTLE_DOOR_URL defaults to `https://castle.dogs.red/<castle>`; the secret is
    /// CASTLE_DOOR_KEY, or `door.key` in the state folder. Ok(None): no door.
    ///
    /// A box paired at castle.dogs.red/pair (door/pair.rs) needs none of that: `door-pair.json`
    /// beside its secret (in `key_dir`) names the castle, and the uplink carries the door.
    pub fn from_env_in(state_dir: Option<&Path>, key_dir: Option<&Path>) -> Result<Option<Self>, String> {
        let paired = match std::env::var("CASTLE_DOOR_NAME") {
            Ok(_) => None,
            Err(_) => match key_dir.and_then(pair::read) {
                Some(paired) => Some(paired),
                None => return Ok(None),
            },
        };
        let raw_name = paired.as_ref().map(|p| p.castle.clone()).or_else(|| std::env::var("CASTLE_DOOR_NAME").ok()).unwrap_or_default();
        let name = clean_castle_name(&raw_name)?;
        let cloud = std::env::var("CASTLE_DOOR_CLOUD").unwrap_or_else(|_| DEFAULT_CLOUD.into()).trim_end_matches('/').to_string();
        let url = match std::env::var("CASTLE_DOOR_URL") {
            Ok(v) if !v.trim().is_empty() => v.trim().trim_end_matches('/').to_string(),
            _ => format!("{cloud}/{name}"),
        };
        let origin = origin_of(&url).ok_or_else(|| "CASTLE_DOOR_URL must start with https://".to_string())?;
        let host = &origin["https://".len()..];
        let bare_host = host.split(':').next().unwrap_or("");
        if bare_host.eq_ignore_ascii_case("ts.net") || bare_host.to_ascii_lowercase().ends_with(".ts.net") {
            return Err("Tailscale Funnel (*.ts.net) is retired: the door lives at https://castle.dogs.red/<castle>".into());
        }
        let expected_path = format!("/{name}");
        let rest_path = &url[origin.len()..];
        if rest_path != expected_path {
            return Err(format!("CASTLE_DOOR_URL must end with {expected_path} (e.g. {DEFAULT_CLOUD}/{name})"));
        }
        let bind = std::env::var("CASTLE_DOOR_BIND").unwrap_or_else(|_| DEFAULT_BIND.into());
        let bind: SocketAddr = bind.parse().map_err(|_| format!("bad CASTLE_DOOR_BIND: {bind}"))?;
        if !bind.ip().is_loopback() {
            return Err("the door listens on this computer only (127.0.0.1); cloudflared publishes it".into());
        }
        let key_file = match std::env::var("CASTLE_DOOR_KEY") {
            Ok(path) if paired.is_none() => PathBuf::from(path),
            _ => key_dir.ok_or("the door needs CASTLE_DOOR_KEY or CASTLE_STATE_DIR for its secret")?.join(KEY_FILE),
        };
        let text = std::fs::read_to_string(&key_file).map_err(|e| format!("the door's secret could not be read from {}: {e}", key_file.display()))?;
        let keys = parse_keys(&text);
        if keys.is_empty() {
            return Err(format!("{} holds no secret of 64 hex characters", key_file.display()));
        }
        let apps = std::env::var("CASTLE_APPS").map(PathBuf::from).ok().or_else(|| state_dir.map(|d| d.join(apps::FILE)));
        let uplink = paired.is_some() || std::env::var("CASTLE_DOOR_UPLINK").is_ok_and(|v| v == "1");
        let owner = paired.as_ref().map(|p| p.owner.clone()).filter(|o| !o.is_empty());
        let title = std::env::var("CASTLE_DOOR_TITLE").ok().or_else(|| paired.as_ref().map(|p| p.title.clone())).map(|t| clean_label(&t)).filter(|t| !t.is_empty());
        Ok(Some(Self { name, url, origin, bind, cloud, keys, apps, uplink, owner, title }))
    }

    /// The public Host name browsers send to the door (`castle.dogs.red`).
    pub(crate) fn host(&self) -> &str {
        self.origin.strip_prefix("https://").or_else(|| self.origin.strip_prefix("http://")).unwrap_or(&self.origin)
    }
}

/// One secret per line, hex, at least 256 bits; anything else on a line is ignored.
pub(crate) fn parse_keys(text: &str) -> Vec<Vec<u8>> {
    text.lines().filter_map(|line| from_hex(line.trim())).filter(|key| key.len() >= MIN_KEY_BYTES).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

pub(crate) fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// base64url without padding (RFC 4648 section 5), as castle.dogs.red writes it.
fn from_b64url(text: &str) -> Option<Vec<u8>> {
    let mut out = Vec::with_capacity(text.len() * 3 / 4);
    let mut acc: u32 = 0;
    let mut bits = 0;
    for c in text.bytes() {
        let v = match c {
            b'A'..=b'Z' => c - b'A',
            b'a'..=b'z' => c - b'a' + 26,
            b'0'..=b'9' => c - b'0' + 52,
            b'-' => 62,
            b'_' => 63,
            _ => return None,
        } as u32;
        acc = (acc << 6) | v;
        bits += 6;
        if bits >= 8 {
            bits -= 8;
            out.push((acc >> bits) as u8);
        }
    }
    Some(out)
}

fn now_secs() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0)
}

pub(crate) fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the operating system provides randomness");
    hex(&buf)
}

#[derive(Deserialize)]
struct Ticket {
    v: u32,
    c: String,
    p: String,
    #[serde(default)]
    n: String,
    nonce: String,
    exp: u64,
    /// "app": made for the Castle app. "join": for someone asking to join, to show their
    /// device with the request (never a sign-in). None: for a browser.
    #[serde(default)]
    a: Option<String>,
}

/// What a call counts against at the door: signing in, a media or download link, or
/// anything else.
#[derive(Clone, Copy, Debug, PartialEq)]
enum Limit {
    Enter = 1,
    Ticketed = 2,
    Call = 3,
    /// A new sealed session (seal.rs `hello`): each one holds memory on the box until it ends.
    Hello = 4,
}

/// Which kind of ticket an address takes. A ticket of the other kind is refused there.
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum TicketKind {
    Browser,
    App,
    /// Someone not let in yet, showing the device they ask from (door/devices.rs).
    Join,
}

fn default_one_person() -> bool {
    true
}

/// What the Owner said about an invite when making or editing it: who it is for, the note
/// shown to the invitee, whether it binds to one person, and the grants applied at approval.
#[derive(Clone, Serialize, Deserialize)]
struct Preset {
    #[serde(default)]
    label: String,
    #[serde(default)]
    grants: Option<grants::Grants>,
    #[serde(default)]
    note: String,
    #[serde(default = "default_one_person")]
    one_person: bool,
}

impl Default for Preset {
    fn default() -> Self {
        Self { label: String::new(), grants: None, note: String::new(), one_person: true }
    }
}

/// Who this box let in through the door: castle.dogs.red person id -> person id on this box.
/// And which join requests the Owner was already told about, the presets of the invites made
/// here, and the devices an admin approved for a sensitive app (door/apps.rs).
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    members: BTreeMap<String, String>,
    #[serde(default)]
    devices: Vec<devices::Device>,
    #[serde(default)]
    seen: Vec<String>,
    #[serde(default)]
    invites: BTreeMap<String, Preset>,
    #[serde(default)]
    approved: Vec<apps::Approved>,
    /// Addresses a door sign-in came from before, so a new one is called out.
    #[serde(default)]
    networks: Vec<String>,
}

pub struct Door {
    pub config: Config,
    file: PathBuf,
    pub(crate) devices: devices::Access,
    kept: Mutex<Kept>,
    /// Ticket nonces already used, with when they stop mattering.
    nonces: Mutex<HashMap<String, u64>>,
    /// Calls counted per address (and "" for everyone) in the current minute.
    counts: Mutex<(Instant, HashMap<String, u32>)>,
    http: reqwest::Client,
    /// The apps behind the door (door/apps.rs).
    pub apps: apps::Registry,
    /// Devices waiting for an admin to let them open a sensitive app, and ones refused.
    asks: Mutex<apps::Asks>,
    /// The talk to the apps' upstreams on this computer.
    upstream: reqwest::Client,
    /// Whether castle.dogs.red has the box's door address and shown name since it started.
    told_castle: AtomicBool,
    /// castle.dogs.red said down the uplink that someone asked to join: look now.
    pub nudge: tokio::sync::Notify,
    /// The uplink is open, so nudges come: join requests are looked for far less often.
    pub uplinked: AtomicBool,
    listener: AtomicU8,
    /// The sealed channel (door/seal.rs): the box's identity key and the apps' sessions.
    pub seal: seal::Seal,
}

/// Why a ticket was refused, for the Global log. The visitor only hears that it did not work.
#[derive(Debug, PartialEq)]
pub enum Refused {
    Malformed,
    Signature,
    OtherCastle,
    Expired,
    Used,
    NotMember,
    WrongKind,
}

impl Door {
    pub fn open(config: Config, meta: &Path) -> Self {
        let file = meta.join(MEMBERS_FILE);
        let kept = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let http = reqwest::Client::builder().timeout(CLOUD_TIMEOUT).https_only(!config.cloud.starts_with("http://127.0.0.1")).build().unwrap_or_default();
        let apps = apps::Registry::new(config.apps.clone());
        Self {
            config,
            devices: devices::Access::open(meta),
            file,
            kept: Mutex::new(kept),
            nonces: Mutex::new(HashMap::new()),
            counts: Mutex::new((Instant::now(), HashMap::new())),
            http,
            apps,
            asks: Mutex::new(apps::Asks::default()),
            upstream: apps::client(),
            told_castle: AtomicBool::new(false),
            nudge: tokio::sync::Notify::new(),
            uplinked: AtomicBool::new(false),
            listener: AtomicU8::new(STARTING),
            // Beside the door's secret (the state folder, or the vault's own folder).
            seal: seal::Seal::open(pair::key_dir().unwrap_or(meta)),
        }
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        Self::save_to(&self.file, kept)
    }

    fn save_to(file: &Path, kept: &Kept) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(kept).map_err(|_| "the door's list could not be written".to_string())?;
        let tmp = file.with_extension("json.tmp");
        std::fs::write(&tmp, raw).and_then(|_| std::fs::rename(&tmp, file)).map_err(|_| "the door's list could not be written".to_string())
    }

    /// The person on this box that a castle.dogs.red person is, if this box let them in.
    pub fn member(&self, cloud_person: &str) -> Option<String> {
        self.kept.lock().ok()?.members.get(cloud_person).cloned()
    }

    /// The castle.dogs.red person that a person on this box is, if they came in by the door.
    fn cloud_person(&self, local: &str) -> Option<String> {
        self.kept.lock().ok()?.members.iter().find(|(_, id)| id.as_str() == local).map(|(cloud, _)| cloud.clone())
    }

    /// A browser ticket the box makes itself, for one of its own door sessions to hand to the
    /// browser on the same device: the same one-minute, one-use ticket castle.dogs.red makes
    /// (signed with the newest shared secret), checked the same way by `/<castle>/enter`.
    fn browser_ticket(&self, cloud_person: &str, name: &str) -> Option<String> {
        let key = self.config.keys.first()?;
        let ticket = serde_json::json!({
            "v": 1,
            "c": self.config.name,
            "p": cloud_person,
            "n": name,
            "nonce": random_hex(16),
            "exp": now_secs() + HANDOFF_SECS,
        });
        let payload = b64url_encode(ticket.to_string().as_bytes());
        let sig = b64url_encode(&crate::bucket::hmac(key, format!("{TICKET_LABEL}{payload}").as_bytes()));
        Some(format!("{payload}.{sig}"))
    }

    /// Whether the person on this box came in through the door (some castle.dogs.red person
    /// maps to them).
    pub fn lets_in(&self, local: &str) -> bool {
        self.kept.lock().is_ok_and(|kept| kept.members.values().any(|id| id == local))
    }

    /// Keeps what the Owner said about an invite, by its id.
    fn keep_preset(&self, id: &str, preset: Preset) -> Result<(), String> {
        let mut kept = self.kept.lock().map_err(|_| "the door's list is busy".to_string())?;
        kept.invites.insert(id.to_string(), preset);
        while kept.invites.len() > MAX_PRESETS {
            let Some(first) = kept.invites.keys().next().cloned() else { break };
            kept.invites.remove(&first);
        }
        self.save(&kept)
    }

    fn preset(&self, id: &str) -> Option<Preset> {
        self.kept.lock().ok()?.invites.get(id).cloned()
    }

    fn drop_preset(&self, id: &str) {
        if let Ok(mut kept) = self.kept.lock() {
            if kept.invites.remove(id).is_some() {
                let _ = self.save(&kept);
            }
        }
    }

    /// Every castle.dogs.red person this box let in, and who they are here.
    fn members(&self) -> Vec<(String, String)> {
        self.kept.lock().map(|kept| kept.members.iter().map(|(c, l)| (c.clone(), l.clone())).collect()).unwrap_or_default()
    }

    /// Everyone on this box the door lets in, by their id here.
    pub(crate) fn locals(&self) -> Vec<String> {
        self.kept.lock().map(|kept| kept.members.values().cloned().collect()).unwrap_or_default()
    }

    /// The castle.dogs.red accounts that are the person `local`.
    pub(crate) fn accounts_of(&self, local: &str) -> Vec<String> {
        self.kept.lock().map(|kept| kept.members.iter().filter(|(_, id)| id.as_str() == local).map(|(cloud, _)| cloud.clone()).collect()).unwrap_or_default()
    }

    pub(crate) fn remember(&self, cloud_person: &str, local: Option<&str>) -> Result<(), String> {
        let removed_local = {
            let mut kept = self.kept.lock().map_err(|_| "the door's list is busy".to_string())?;
            let removed = match local {
                Some(id) => {
                    kept.members.insert(cloud_person.to_string(), id.to_string());
                    None
                }
                None => {
                    let removed = kept.members.remove(cloud_person);
                    if let Some(id) = &removed {
                        kept.devices.retain(|d| &d.person != id);
                    }
                    removed
                }
            };
            self.save(&kept)?;
            removed
        };
        if local.is_none() {
            self.devices.clear_waiting(&format!("join:{cloud_person}"));
            if let Some(id) = removed_local {
                self.devices.clear_waiting(&id);
            }
        }
        Ok(())
    }

    /// Forgets every castle.dogs.red account that was the person `local`, when that person is
    /// taken off the box: none of them may come in as whoever is given that name next.
    /// Answers the accounts, for castle.dogs.red to be told, or why that could not be kept: they
    /// are forgotten until the box starts again, and then are no one's (their id is never given
    /// to anyone else, people.rs).
    pub(crate) fn forget_local(&self, local: &str) -> Result<Vec<String>, String> {
        let gone = {
            let mut kept = self.kept.lock().map_err(|_| "the door's list is busy".to_string())?;
            let gone: Vec<String> = kept.members.iter().filter(|(_, id)| id.as_str() == local).map(|(cloud, _)| cloud.clone()).collect();
            let before_devices = kept.devices.len();
            kept.members.retain(|_, id| id.as_str() != local);
            kept.devices.retain(|d| d.person != local);
            if !gone.is_empty() || kept.devices.len() != before_devices {
                self.save(&kept)?;
            }
            gone
        };
        self.devices.clear_waiting(local);
        for cloud in &gone {
            self.devices.clear_waiting(&format!("join:{cloud}"));
        }
        Ok(gone)
    }

    /// Tells castle.dogs.red that an account is no longer let in to this castle, so its page
    /// says so instead of handing over tickets the box will refuse.
    pub(crate) async fn tell_gone(&self, cloud_person: &str) {
        if let Err(why) = self.cloud(Method::POST, "/api/door/box/decide", Some(serde_json::json!({ "person": cloud_person, "approve": false }))).await {
            eprintln!("[castled] public door: {why}");
        }
    }

    /// Whether no door sign-in came from `ip` before; remembers it either way.
    fn first_signin_from(&self, ip: &str) -> bool {
        let Ok(mut kept) = self.kept.lock() else { return false };
        if ip.is_empty() || kept.networks.iter().any(|known| known == ip) {
            return false;
        }
        kept.networks.push(ip.to_string());
        let over = kept.networks.len().saturating_sub(MAX_NETWORKS);
        kept.networks.drain(..over);
        let _ = self.save(&kept);
        true
    }

    /// The join requests not yet told about, marking them told.
    fn first_heard(&self, pending: &[String]) -> Vec<String> {
        let Ok(mut kept) = self.kept.lock() else { return Vec::new() };
        let fresh: Vec<String> = pending.iter().filter(|id| !kept.seen.contains(id)).cloned().collect();
        if fresh.is_empty() {
            return fresh;
        }
        kept.seen.extend(fresh.iter().cloned());
        let over = kept.seen.len().saturating_sub(MAX_SEEN);
        kept.seen.drain(..over);
        let _ = self.save(&kept);
        fresh
    }

    /// Checks `X-Castle-Edge: <unix_secs>.<b64url_hmac_sha256>` over
    /// `"castle-edge\n" + secs + "\n" + METHOD + "\n" + path_and_query`, fresh within ±90 s.
    pub fn check_edge(&self, method: &str, path_and_query: &str, header: &str) -> bool {
        let Some((secs_str, sig_b64)) = header.split_once('.') else { return false };
        if secs_str.is_empty() || !secs_str.bytes().all(|b| b.is_ascii_digit()) {
            return false;
        }
        let Ok(secs) = secs_str.parse::<u64>() else { return false };
        if now_secs().abs_diff(secs) > EDGE_MAX_SKEW {
            return false;
        }
        let Some(given) = from_b64url(sig_b64) else { return false };
        if given.len() != 32 {
            return false;
        }
        let signed = format!("{EDGE_LABEL}{secs_str}\n{method}\n{path_and_query}");
        self.config.keys.iter().any(|key| bool::from(crate::bucket::hmac(key, signed.as_bytes()).ct_eq(&given)))
    }

    /// Checks a ticket from castle.dogs.red, which must be of `kind`. Ok((cloud person, name,
    /// person on this box)). A ticket says who castle.dogs.red signed in and nothing more: no
    /// session comes of one without the device's own proof (door/devices.rs).
    pub fn check_ticket(&self, ticket: &str, kind: TicketKind) -> Result<(String, String, String), Refused> {
        if ticket.len() > MAX_TICKET_CHARS {
            return Err(Refused::Malformed);
        }
        let (payload, sig) = ticket.split_once('.').ok_or(Refused::Malformed)?;
        let given = from_b64url(sig).ok_or(Refused::Malformed)?;
        let signed = format!("{TICKET_LABEL}{payload}");
        let good = self.config.keys.iter().any(|key| bool::from(crate::bucket::hmac(key, signed.as_bytes()).ct_eq(&given)));
        if !good {
            return Err(Refused::Signature);
        }
        let raw = from_b64url(payload).ok_or(Refused::Malformed)?;
        let t: Ticket = serde_json::from_slice(&raw).map_err(|_| Refused::Malformed)?;
        if t.v != 1 || t.nonce.len() < 16 || t.nonce.len() > 64 {
            return Err(Refused::Malformed);
        }
        let is_kind = match kind {
            TicketKind::Browser => t.a.is_none(),
            TicketKind::App => t.a.as_deref() == Some("app"),
            TicketKind::Join => t.a.as_deref() == Some("join"),
        };
        if !is_kind {
            return Err(Refused::WrongKind);
        }
        if t.c != self.config.name {
            return Err(Refused::OtherCastle);
        }
        let now = now_secs();
        if t.exp < now || t.exp > now + TICKET_MAX_AHEAD {
            return Err(Refused::Expired);
        }
        {
            let mut used = self.nonces.lock().map_err(|_| Refused::Used)?;
            used.retain(|_, until| *until >= now);
            if used.contains_key(&t.nonce) || used.len() >= MAX_NONCES {
                return Err(Refused::Used);
            }
            used.insert(t.nonce.clone(), t.exp);
        }
        // A join ticket is for someone the box has not let in: it names nobody here.
        let local = match (kind, self.member(&t.p)) {
            (TicketKind::Join, None) => String::new(),
            (TicketKind::Join, Some(_)) => return Err(Refused::WrongKind),
            (_, local) => local.ok_or(Refused::NotMember)?,
        };
        Ok((t.p, t.n, local))
    }

    /// Counts a call from `address` against one kind of limit (`bucket`); false when that
    /// count is over `limit`, or everyone together is over theirs. Each kind is counted apart:
    /// a burst of ordinary calls (an app waking with a session that has ended) must not use
    /// up the few sign-ins an address gets.
    fn allow(&self, address: &str, bucket: Limit, limit: u32) -> bool {
        let Ok(mut counts) = self.counts.lock() else { return false };
        if counts.0.elapsed() >= LIMIT_WINDOW {
            *counts = (Instant::now(), HashMap::new());
        }
        let all = counts.1.entry(String::new()).or_insert(0);
        *all += 1;
        if *all > OVERALL {
            return false;
        }
        let mine = counts.1.entry(format!("{}
{address}", bucket as u8)).or_insert(0);
        *mine += 1;
        *mine <= limit
    }

    /// A call to castle.dogs.red, signed with the newest secret (accounts/lib/box.js, boxCaller).
    /// The headers that sign one of the box's own calls to castle.dogs.red: X-Castle-Name,
    /// X-Castle-Time and X-Castle-Sig over `"castle-box\n" + castle + time + method + path +
    /// sha256(body)`.
    pub(crate) fn box_signature(&self, method: &str, path: &str, body: &[u8]) -> [(&'static str, String); 3] {
        let time = now_secs().to_string();
        let body_hash = hex(&sha2::Sha256::digest(body));
        let signed = format!("{BOX_LABEL}{}\n{time}\n{method}\n{path}\n{body_hash}", self.config.name);
        let sig = hex(&crate::bucket::hmac(&self.config.keys[0], signed.as_bytes()));
        [("X-Castle-Name", self.config.name.clone()), ("X-Castle-Time", time), ("X-Castle-Sig", sig)]
    }

    async fn cloud(&self, method: Method, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
        let raw = body.map(|b| b.to_string()).unwrap_or_default();
        let mut req = self.http.request(method.clone(), format!("{}{path}", self.config.cloud));
        for (name, value) in self.box_signature(method.as_str(), path, raw.as_bytes()) {
            req = req.header(name, value);
        }
        if method != Method::GET {
            req = req.header(header::CONTENT_TYPE, "application/json").body(raw);
        }
        let res = req.send().await.map_err(|_| "castle.dogs.red could not be reached".to_string())?;
        let status = res.status();
        let answer: serde_json::Value = res.json().await.map_err(|_| "castle.dogs.red gave an answer the box could not read".to_string())?;
        if !status.is_success() {
            return Err(answer
                .get("error")
                .and_then(|e| e.as_str())
                .map(|e| format!("castle.dogs.red said: {e}"))
                .unwrap_or_else(|| format!("castle.dogs.red said {status}")));
        }
        Ok(answer)
    }
}

// ---------------------------------------------------------------------------------------
// The Owner's calls, on the private door (admins only: none of these is a member call)
// ---------------------------------------------------------------------------------------

fn door_of(st: &Shared) -> ApiResult<Arc<Door>> {
    st.door.clone().ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "this box has no public door: set CASTLE_DOOR_NAME".into()))
}

/// Every Owner call checks this itself too, on top of grants.rs mapping it to admins: none of
/// them is ever a member's. An admin may make them from castle.dogs.red too (2026-12-09).
pub(crate) fn owner_only(who: &crate::Who) -> ApiResult<()> {
    if who.admin { Ok(()) } else { Err(ApiError(StatusCode::FORBIDDEN, crate::ADMINS_ONLY.into())) }
}

fn cloud_error(msg: String) -> ApiError {
    ApiError(StatusCode::BAD_GATEWAY, msg)
}

/// The grants that bind a person let in through the door.
fn grants_of(st: &crate::AppState, local: &str) -> grants::Grants {
    st.grants.of(local, true)
}

/// Normalizes an invite's state to `"live" | "used" | "expired" | "revoked"`.
fn invite_state(item: &serde_json::Value, now: u64) -> &'static str {
    if item.get("revoked").and_then(|v| v.as_bool()) == Some(true) || item.get("revoked").and_then(|v| v.as_i64()).is_some_and(|v| v != 0) {
        return "revoked";
    }
    if let Some(s) = item.get("state").and_then(|v| v.as_str()) {
        match s {
            "revoked" => return "revoked",
            "used" | "used up" => return "used",
            "expired" => return "expired",
            "live" => {}
            _ => {}
        }
    }
    let uses = item.get("uses").and_then(|v| v.as_u64()).unwrap_or(0);
    if let Some(max) = item.get("maxUses").or_else(|| item.get("max_uses")).and_then(|v| v.as_u64()) {
        if max > 0 && uses >= max {
            return "used";
        }
    }
    if let Some(exp) = item.get("expires").and_then(|v| v.as_u64()) {
        if exp > 0 && exp <= now {
            return "expired";
        }
    }
    "live"
}

/// `GET /door`: whether the door is on, its addresses, the join requests and owner links
/// (each with the invite used, its label, preset grants, the role asked for, and the grants of
/// whoever it already let in), the invites (with uses, who used them, bound person, state,
/// grants, label, note), and everyone the door lets in with their grants.
pub async fn status(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let Some(door) = st.door.clone() else { return Ok(Json(serde_json::json!({ "on": false }))) };
    let (requests, invites) = tokio::join!(door.cloud(Method::GET, "/api/door/box/requests", None), door.cloud(Method::GET, "/api/door/box/invites", None));
    let mut requests = requests.map_err(cloud_error)?;
    // Track who used each invite id, in case the cloud answer does not already carry `usedBy`.
    let mut used_by_invite: HashMap<String, Vec<serde_json::Value>> = HashMap::new();
    if let Some(list) = requests.get_mut("requests").and_then(|r| r.as_array_mut()) {
        for item in list.iter_mut() {
            let local = item.get("person").and_then(|p| p.as_str()).and_then(|p| door.member(p));
            let invite_id = item.get("invite").and_then(|i| i.as_str()).map(str::to_string);
            let preset = invite_id.as_deref().and_then(|i| door.preset(i));
            let label = preset.as_ref().map(|p| p.label.clone()).filter(|l| !l.is_empty());
            let note = preset.as_ref().map(|p| p.note.clone()).filter(|n| !n.is_empty());
            let preset_grants = preset.as_ref().and_then(|p| p.grants.clone());
            item["grants"] = serde_json::json!(local.as_deref().map(|l| grants_of(&st, l)));
            item["presetGrants"] = serde_json::json!(preset_grants);
            item["local"] = serde_json::json!(local);
            // The device they ask from, as it proved itself to this box (devices.rs): never
            // what castle.dogs.red says of it.
            item["joiningDevice"] = serde_json::json!(item.get("person").and_then(|v| v.as_str()).and_then(|p| door.devices.joiner(p)));
            item["label"] = serde_json::json!(label);
            item["note"] = serde_json::json!(note);
            for (field, empty) in [("invite", serde_json::Value::Null), ("role", serde_json::json!("member")), ("providers", serde_json::json!([]))] {
                if item.get(field).is_none() {
                    item[field] = empty;
                }
            }
            if let Some(inv) = invite_id {
                used_by_invite.entry(inv).or_default().push(serde_json::json!({
                    "person": item.get("person").cloned().unwrap_or(serde_json::Value::Null),
                    "name": item.get("name").cloned().unwrap_or(serde_json::Value::Null),
                    "local": item.get("local").cloned().unwrap_or(serde_json::Value::Null),
                    "status": item.get("status").cloned().unwrap_or(serde_json::Value::Null),
                }));
            }
        }
    }
    let mut invites = invites.map_err(cloud_error)?;
    let app_list = door.apps.list();
    let now = now_secs();
    if let Some(list) = invites.get_mut("invites").and_then(|r| r.as_array_mut()) {
        for item in list.iter_mut() {
            let id = item.get("id").and_then(|i| i.as_str()).map(str::to_string);
            let preset = id.as_deref().and_then(|i| door.preset(i));
            if item.get("label").is_none_or(|l| l.is_null() || l.as_str() == Some("")) {
                item["label"] = serde_json::json!(preset.as_ref().map(|p| p.label.clone()).filter(|l| !l.is_empty()));
            }
            if item.get("note").is_none_or(|n| n.is_null() || n.as_str() == Some("")) {
                item["note"] = serde_json::json!(preset.as_ref().map(|p| p.note.clone()).filter(|n| !n.is_empty()));
            }
            if item.get("onePerson").is_none() {
                let op = item.get("one_person").and_then(|v| v.as_bool()).unwrap_or_else(|| preset.as_ref().is_none_or(|p| p.one_person));
                item["onePerson"] = serde_json::json!(op);
            }
            let grants = preset.as_ref().and_then(|p| p.grants.clone());
            let effective = grants.clone().unwrap_or_else(grants::Grants::door_default);
            item["grants"] = serde_json::json!(grants);
            if item.get("summary").is_none_or(|s| s.is_null()) {
                item["summary"] = serde_json::json!(grants::summarize(&effective, &app_list));
            }
            if item.get("uses").is_none() {
                item["uses"] = serde_json::json!(0);
            }
            if item.get("usedBy").is_none() {
                if let Some(v) = item.get("used_by").cloned() {
                    item["usedBy"] = v;
                } else {
                    let who_used = id.as_deref().and_then(|i| used_by_invite.get(i)).cloned().unwrap_or_default();
                    item["usedBy"] = serde_json::json!(who_used);
                }
            }
            if item.get("boundPerson").is_none() {
                if let Some(v) = item.get("bound_person").cloned() {
                    item["boundPerson"] = v;
                } else {
                    let bound = if item.get("onePerson").and_then(|v| v.as_bool()) == Some(true) {
                        item.get("usedBy").and_then(|u| u.as_array()).and_then(|a| a.first()).and_then(|u| u.get("person")).cloned().unwrap_or(serde_json::Value::Null)
                    } else {
                        serde_json::Value::Null
                    };
                    item["boundPerson"] = bound;
                }
            }
            item["state"] = serde_json::json!(invite_state(item, now));
        }
    }
    let members: Vec<serde_json::Value> = door
        .members()
        .into_iter()
        .map(|(cloud, local)| {
            let person = st.people.get(&local);
            serde_json::json!({
                "cloud": cloud,
                "person": local,
                "name": person.as_ref().map(|p| p.name.clone()),
                "admin": person.as_ref().is_some_and(|p| p.is_admin()),
                "grants": grants_of(&st, &local),
            })
        })
        .collect();
    Ok(Json(serde_json::json!({
        "on": true,
        "name": door.config.name,
        "address": format!("{}/{}", door.config.cloud, door.config.name),
        "door": door.config.url,
        "requests": requests.get("requests").cloned().unwrap_or_default(),
        "invites": invites.get("invites").cloned().unwrap_or_default(),
        "members": members,
    })))
}

#[derive(Deserialize)]
pub struct InviteBody {
    /// Expiry timestamp (unix seconds, unix ms, or RFC3339 date/time). Max 90 days.
    #[serde(default)]
    expires: Option<serde_json::Value>,
    /// Seconds from now until the link expires. Max 90 days.
    #[serde(default, rename = "expiresIn")]
    expires_in: Option<u64>,
    /// How many times the link may be used (1 to 50, default 1).
    #[serde(default, rename = "maxUses")]
    max_uses: Option<u32>,
    /// Whether the first account that opens the link is bound to it (default true).
    #[serde(default, rename = "onePerson")]
    one_person: Option<bool>,
    /// Who it is for, shown to the Owner only (max 60 chars).
    #[serde(default)]
    label: Option<String>,
    /// Plain-text message shown to the invitee on the invite page (max 280 chars).
    #[serde(default)]
    note: Option<String>,
    /// What whoever uses it may reach once approved; none: the door's default.
    #[serde(default)]
    grants: Option<grants::Grants>,
    /// Who to email it to. castle.dogs.red has Clerk send them an invitation to make their
    /// Castle account (sign-up is by invitation only); neither the box nor castle.dogs.red
    /// keeps the address.
    #[serde(default)]
    email: Option<String>,
}

/// An address Clerk can send to: something@somewhere.tld, no spaces, at most 254 characters.
fn check_invite_email(email: &str) -> Result<String, String> {
    let email = email.trim();
    let (local, domain) = email.split_once('@').unwrap_or(("", ""));
    let ok = email.len() <= 254 && !local.is_empty() && domain.contains('.') && !domain.starts_with('.') && !domain.ends_with('.') && !email.chars().any(|c| c.is_whitespace() || c.is_control()) && !domain.contains('@');
    if ok { Ok(email.to_string()) } else { Err("that email address does not look right".into()) }
}

#[derive(Deserialize)]
pub struct InviteEditBody {
    id: String,
    #[serde(default)]
    label: Option<String>,
    #[serde(default)]
    expires: Option<serde_json::Value>,
    #[serde(default, rename = "expiresIn")]
    expires_in: Option<u64>,
    #[serde(default, rename = "maxUses")]
    max_uses: Option<u32>,
    #[serde(default, rename = "onePerson")]
    one_person: Option<bool>,
    #[serde(default)]
    grants: Option<grants::Grants>,
    #[serde(default)]
    note: Option<String>,
}

/// One line, printable, at most MAX_LABEL_CHARS (for display titles like CASTLE_DOOR_TITLE).
fn clean_label(raw: &str) -> String {
    raw.chars().filter(|c| !c.is_control()).take(MAX_LABEL_CHARS).collect::<String>().trim().to_string()
}

/// Validates an invite label: printable, one line, at most 60 characters.
fn check_invite_label(raw: &str) -> Result<String, String> {
    let trimmed = raw.trim();
    if trimmed.chars().any(char::is_control) {
        return Err("label holds a character that cannot be shown".into());
    }
    if trimmed.chars().count() > MAX_LABEL_CHARS {
        return Err(format!("label is longer than {MAX_LABEL_CHARS} characters"));
    }
    Ok(trimmed.to_string())
}

/// Validates an invite note: plain text, at most 280 characters (newlines allowed).
fn check_invite_note(raw: &str) -> Result<String, String> {
    let normalized = raw.replace("\r\n", "\n");
    let trimmed = normalized.trim();
    if trimmed.chars().any(|c| c.is_control() && c != '\n') {
        return Err("note holds a character that cannot be shown".into());
    }
    if trimmed.chars().count() > MAX_NOTE_CHARS {
        return Err(format!("note is longer than {MAX_NOTE_CHARS} characters"));
    }
    Ok(trimmed.to_string())
}

/// Parses and bounds invite expiry (`expires` or `expiresIn`), returning unix seconds.
/// Must be in the future and at most 90 days from `now`.
fn parse_invite_expires(expires: Option<&serde_json::Value>, expires_in: Option<u64>, now: u64, required: bool) -> Result<Option<u64>, String> {
    let exp = if let Some(val) = expires.filter(|v| !v.is_null()) {
        if let Some(n) = val.as_u64() {
            if n > 10_000_000_000 { n / 1000 } else { n }
        } else if let Some(n) = val.as_i64() {
            if n <= 0 {
                return Err("expiry must be in the future".into());
            }
            let u = n as u64;
            if u > 10_000_000_000 { u / 1000 } else { u }
        } else if let Some(s) = val.as_str() {
            let dt = chrono::DateTime::parse_from_rfc3339(s.trim()).map_err(|_| "expiry must be a valid date/time or unix timestamp".to_string())?;
            let ts = dt.timestamp();
            if ts <= 0 {
                return Err("expiry must be in the future".into());
            }
            ts as u64
        } else {
            return Err("expiry must be a date/time or unix timestamp".into());
        }
    } else if let Some(secs) = expires_in {
        if secs == 0 || secs > MAX_INVITE_EXPIRES_SECS {
            return Err("invite expiry must be between 1 second and 90 days".into());
        }
        now.saturating_add(secs)
    } else if required {
        return Err("invite expiry is required (at most 90 days)".into());
    } else {
        return Ok(None);
    };
    if exp <= now {
        return Err("invite expiry must be in the future".into());
    }
    if exp - now > MAX_INVITE_EXPIRES_SECS {
        return Err("invite expiry may be at most 90 days from now".into());
    }
    Ok(Some(exp))
}

fn check_max_uses(raw: u32) -> Result<u32, String> {
    if (1..=MAX_INVITE_USES).contains(&raw) { Ok(raw) } else { Err(format!("maxUses must be between 1 and {MAX_INVITE_USES}")) }
}

/// `POST /door/invites`: a new invite link. Its key is in this answer and nowhere else. The
/// box validates and bounds every field, keeps `{ label, grants, note, onePerson }` by invite
/// id, and sends the cloud `{ expires, maxUses, onePerson, label, note, summary }`.
pub async fn invite(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<InviteBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let now = now_secs();
    let expires = parse_invite_expires(b.expires.as_ref(), b.expires_in, now, true).map_err(|e| ApiError::bad(&e))?.unwrap();
    let max_uses = check_max_uses(b.max_uses.unwrap_or(1)).map_err(|e| ApiError::bad(&e))?;
    let one_person = b.one_person.unwrap_or(true);
    let label = b.label.as_deref().map(check_invite_label).transpose().map_err(|e| ApiError::bad(&e))?.unwrap_or_default();
    let note = b.note.as_deref().map(check_invite_note).transpose().map_err(|e| ApiError::bad(&e))?.unwrap_or_default();
    let grants = b.grants.map(grants::Grants::cleaned).transpose().map_err(|e| ApiError::bad(&e))?;
    let email = b.email.as_deref().filter(|e| !e.trim().is_empty()).map(check_invite_email).transpose().map_err(|e| ApiError::bad(&e))?;
    let effective = grants.clone().unwrap_or_else(grants::Grants::door_default);
    let summary = grants::summarize(&effective, &door.apps.list());
    let cloud_body = serde_json::json!({
        "expires": expires,
        "maxUses": max_uses,
        "onePerson": one_person,
        "label": (!label.is_empty()).then_some(&label),
        "note": (!note.is_empty()).then_some(&note),
        "summary": summary,
        "email": email,
    });
    let made = door.cloud(Method::POST, "/api/door/box/invites", Some(cloud_body)).await.map_err(cloud_error)?;
    let id = made
        .get("invite")
        .and_then(|i| i.get("id"))
        .and_then(|i| i.as_str())
        .ok_or_else(|| cloud_error("castle.dogs.red gave an invite without an id".into()))?;
    door.keep_preset(id, Preset { label, grants, note, one_person }).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    st.global.note("door.invite", &format!("an invite link was made by {}", who.person));
    Ok(Json(made))
}

/// `POST /door/invites/edit`: changes an existing invite's label, expiry, maxUses, onePerson,
/// grants preset, or note (admins only, mirrored to cloud `POST /api/door/box/invites/edit`).
pub async fn invite_edit(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<InviteEditBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let id = b.id.trim();
    if id.is_empty() || id.len() > 128 || id.chars().any(char::is_control) {
        return Err(ApiError::bad("invalid invite id"));
    }
    let now = now_secs();
    let expires = parse_invite_expires(b.expires.as_ref(), b.expires_in, now, false).map_err(|e| ApiError::bad(&e))?;
    let max_uses = b.max_uses.map(check_max_uses).transpose().map_err(|e| ApiError::bad(&e))?;
    let label = b.label.as_deref().map(check_invite_label).transpose().map_err(|e| ApiError::bad(&e))?;
    let note = b.note.as_deref().map(check_invite_note).transpose().map_err(|e| ApiError::bad(&e))?;
    let grants = b.grants.map(grants::Grants::cleaned).transpose().map_err(|e| ApiError::bad(&e))?;

    let mut preset = door.preset(id).unwrap_or_default();
    if let Some(l) = &label {
        preset.label = l.clone();
    }
    if let Some(n) = &note {
        preset.note = n.clone();
    }
    if let Some(op) = b.one_person {
        preset.one_person = op;
    }
    if let Some(g) = &grants {
        preset.grants = Some(g.clone());
    }

    let mut payload = serde_json::Map::new();
    payload.insert("id".into(), serde_json::json!(id));
    if let Some(exp) = expires {
        payload.insert("expires".into(), serde_json::json!(exp));
    }
    if let Some(mu) = max_uses {
        payload.insert("maxUses".into(), serde_json::json!(mu));
    }
    if let Some(op) = b.one_person {
        payload.insert("onePerson".into(), serde_json::json!(op));
    }
    if let Some(l) = &label {
        payload.insert("label".into(), serde_json::json!((!l.is_empty()).then_some(l)));
    }
    if let Some(n) = &note {
        payload.insert("note".into(), serde_json::json!((!n.is_empty()).then_some(n)));
    }
    if grants.is_some() {
        let effective = preset.grants.clone().unwrap_or_else(grants::Grants::door_default);
        let summary = grants::summarize(&effective, &door.apps.list());
        payload.insert("summary".into(), serde_json::json!(summary));
    }

    let answer = door.cloud(Method::POST, "/api/door/box/invites/edit", Some(serde_json::Value::Object(payload))).await.map_err(cloud_error)?;
    door.keep_preset(id, preset).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    st.global.note("door.invite", &format!("an invite link was changed by {}", who.person));
    Ok(Json(answer))
}

#[derive(Deserialize)]
pub struct RevokeBody {
    id: String,
}

/// `POST /door/invites/revoke`: the link stops working at once.
pub async fn revoke(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<RevokeBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    door.cloud(Method::POST, "/api/door/box/invites/revoke", Some(serde_json::json!({ "id": b.id }))).await.map_err(cloud_error)?;
    door.drop_preset(&b.id);
    st.global.note("door.invite", &format!("an invite link was taken back by {}", who.person));
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct DecideBody {
    /// The castle.dogs.red person id from the request.
    person: String,
    approve: bool,
    /// The waiting device the prompt showed (`joiningDevice.id`), for a new member. Without
    /// it nobody new is let in: no key is ever allowed unseen.
    #[serde(default)]
    device: Option<String>,
    /// What the prompt said this was: an owner link, or a member. It must match the request
    /// as it is now, so nothing between can turn one into the other.
    #[serde(default)]
    owner: bool,
    /// Optional grants override at approval; if omitted, applies the invite's preset or door default.
    #[serde(default)]
    grants: Option<grants::Grants>,
}

/// `POST /door/decide`: Approve makes them a member of this box (a person with no password
/// anyone knows, who signs in only through the door), with the optional `grants` override, or
/// the grants of the invite they used (or the door's default), and tells castle.dogs.red. An
/// owner link (`role: "owner"`, made with `POST /door/link`) maps their castle.dogs.red account
/// to the admin approving it instead: their door sessions are still door sessions, bound by
/// grants, never an admin's. Deny refuses the request, or ends a way in: the door sessions are
/// signed out (every session of a member the door made), their files stay.
pub async fn decide(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<DecideBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let override_grants = b.grants.map(grants::Grants::cleaned).transpose().map_err(|e| ApiError::bad(&e))?;
    let listed = door.cloud(Method::GET, "/api/door/box/requests", None).await.map_err(cloud_error)?;
    let request = listed
        .get("requests")
        .and_then(|r| r.as_array())
        .and_then(|list| list.iter().find(|r| r.get("person").and_then(|p| p.as_str()) == Some(b.person.as_str())))
        .cloned()
        .ok_or_else(ApiError::not_found)?;
    let name = request.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
    let owner_link = request.get("role").and_then(|r| r.as_str()) == Some("owner");
    let mut local = door.member(&b.person).filter(|id| st.people.get(id).is_some());
    if b.approve && (owner_link != b.owner || (owner_link && who.person != people::OWNER)) {
        return Err(ApiError::bad("Check the requested role again"));
    }
    // A new member comes in with the device they asked from: the one this prompt showed, by
    // its id. The Owner linking their own account names no device: theirs are added from a
    // private way in (devices.rs `enroll`), or asked about like any other.
    let joining = if local.is_none() && b.approve && !owner_link {
        let id = b.device.as_deref().filter(|id| !id.is_empty()).ok_or_else(|| ApiError(StatusCode::CONFLICT, "Their device has not asked yet. They open the invite again on it; then Approve.".into()))?;
        Some(door.devices.take(id, &format!("join:{}", b.person))?)
    } else {
        None
    };
    if b.approve && owner_link {
        if let Some(g) = override_grants {
            let old = st.grants.of(&who.person, true);
            st.grants.set(&who.person, g.clone()).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
            if grants::narrowed(&old, &g) {
                for session in st.sessions.end_person_door(&who.person).unwrap_or_default() {
                    st.end_links_of(&session);
                }
                door.prune_approved(&st);
            }
        }
        door.remember(&b.person, Some(&who.person)).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        local = Some(who.person.clone());
    } else if b.approve && local.is_none() {
        let st2 = st.clone();
        let made = match tokio::task::spawn_blocking(move || add_member(&st2, &name)).await {
            Ok(Ok(id)) => id,
            Ok(Err(e)) => {
                if let Some(device) = joining {
                    door.devices.put_back(device);
                }
                return Err(ApiError(StatusCode::CONFLICT, e));
            }
            Err(_) => {
                if let Some(device) = joining {
                    door.devices.put_back(device);
                }
                return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()));
            }
        };
        let id = made;
        let preset = request.get("invite").and_then(|i| i.as_str()).and_then(|i| door.preset(i)).and_then(|p| p.grants);
        let chosen = override_grants.or(preset).unwrap_or_else(grants::Grants::door_default);
        let joined = st.grants.set(&id, chosen).and_then(|_| door.remember(&b.person, Some(&id)));
        if let Err(why) = joined {
            if let Some(device) = joining {
                door.devices.put_back(device);
            }
            // Not let in after all: the new member is taken off again, their id never used again.
            if let Err(undo) = crate::remove_person(&st, &id) {
                eprintln!("[castled] door: {id} was made but not let in ({why}), and could not be taken off again: {undo}");
            }
            crate::homes_changed(&st);
            return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, why));
        }
        crate::homes_changed(&st);
        local = Some(id);
    } else if b.approve {
        if let (Some(id), Some(g)) = (&local, override_grants) {
            let old = st.grants.of(id, true);
            st.grants.set(id, g.clone()).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
            if grants::narrowed(&old, &g) {
                crate::end_narrowed(&st, id);
            }
        }
    }
    if let (Some(device), Some(id)) = (joining, &local) {
        if let Err(e) = door.trust(device.clone(), id, &who.person) {
            door.devices.put_back(device);
            return Err(e);
        }
    }
    door.cloud(Method::POST, "/api/door/box/decide", Some(serde_json::json!({ "person": b.person, "approve": b.approve }))).await.map_err(cloud_error)?;
    let shown = local.clone().unwrap_or_else(|| "someone".into());
    if b.approve && owner_link {
        st.global.note("door.owner-linked", &format!("{shown}'s Castle account may now come in through the public door (approved by {})", who.person));
    } else if b.approve {
        st.global.note("door.approved", &format!("{shown} may come in through the public door (approved by {})", who.person));
    } else {
        door.devices.clear_waiting(&format!("join:{}", b.person));
        if let Some(id) = &local {
            let admin = st.people.get(id).is_some_and(|p| p.is_admin());
            let ended = if admin { st.sessions.end_person_door(id) } else { st.sessions.end_person(id) }.unwrap_or_default();
            for session in ended {
                st.end_links_of(&session);
            }
            if !admin {
                let _ = st.spaces.unshare_all_of(id);
            }
            let _ = door.remember(&b.person, None);
            door.devices.clear_waiting(id);
            door.prune_approved(&st);
        }
        st.global.note("door.denied", &format!("a request to join was refused for {shown} (by {})", who.person));
    }
    Ok(Json(serde_json::json!({ "ok": true, "person": local })))
}

/// Whether a folder holds anything but empty folders (the Documents, Music, ... Castle makes).
fn holds_something(dir: &Path) -> bool {
    let Ok(entries) = std::fs::read_dir(dir) else { return false };
    entries.flatten().any(|entry| match entry.file_type() {
        Ok(kind) if kind.is_dir() => std::fs::read_dir(entry.path()).map(|mut inside| inside.next().is_some()).unwrap_or(true),
        _ => true,
    })
}

/// Whether a newcomer may not be given the id `id`: it is the owner's, the owner's own BIGSHIP
/// folder's name, or any folder it would open as its own already holds something.
pub(crate) fn passed_over(st: &crate::AppState, id: &str, owner_folder: Option<&str>) -> bool {
    owner_folder.is_some_and(|f| f.eq_ignore_ascii_case(id))
        || id.eq_ignore_ascii_case(people::OWNER)
        || holds_something(&st.root.join(crate::PEOPLE_DIR).join(id))
        || crate::core_folders::own_folders(st, id).iter().any(|dir| holds_something(dir))
}

/// Makes a member for someone let in through the door: their name if it is free (kept to the
/// letters a name here may have), else Guest, Guest 2, ... They have no password on the box:
/// they sign in by ticket, and nothing asks them to choose one (people.rs, `add_door`).
///
/// A name whose folder in People already holds something is passed over: that folder was
/// someone's who is no longer on the box, and a newcomer who calls themselves the same must
/// not be handed it.
pub(crate) fn add_member(st: &crate::AppState, name: &str) -> Result<String, String> {
    let name = people::People::plain(name);
    let first_word = name.split_whitespace().next().unwrap_or("").to_string();
    let mut tries: Vec<String> = [name.clone(), first_word].into_iter().filter(|n| !n.trim().is_empty()).collect();
    tries.push(GUEST.to_string());
    tries.extend((2..=MAX_GUESTS).map(|n| format!("{GUEST} {n}")));
    // Their folders are made in the root: not while it moves (counted, as a change is).
    let _changing = crate::Changing::start();
    if st.files.is_moving() {
        return Err(crate::MOVING.into());
    }
    for name in &tries {
        match crate::add_door_person(st, name) {
            Ok(person) => return Ok(person.id),
            Err(why) if people::name_refused(&why) => continue,
            Err(why) => return Err(why),
        }
    }
    Err("no free name was left for the new member".into())
}

/// `GET /door/page`: the castle's base page at castle.dogs.red, as the box last set it.
pub async fn page_get(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    Ok(Json(door.cloud(Method::GET, "/api/door/box/page", None).await.map_err(cloud_error)?))
}

/// `PUT /door/page`: checked here first (door/page.rs: known fields only, every one bounded),
/// then sent to castle.dogs.red, which renders it with everything escaped.
pub async fn page_put(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<serde_json::Value>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let checked = page::check(&b).map_err(|e| ApiError::bad(&e))?;
    let answer = door.cloud(Method::PUT, "/api/door/box/page", Some(checked)).await.map_err(cloud_error)?;
    st.global.note("door.page", &format!("the castle's page was changed by {}", who.person));
    Ok(Json(answer))
}

/// `POST /door/link`: a one-use code for the Owner to link this castle to their Castle account
/// (`https://castle.dogs.red/claim?code=...`). The claim comes back as a request with role
/// "owner", which an admin approves here like any other (`decide`).
pub async fn link(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let made = door.cloud(Method::POST, "/api/door/box/link", Some(serde_json::json!({}))).await.map_err(cloud_error)?;
    st.global.note("door.link", &format!("a code to link this castle to a Castle account was made by {}", who.person));
    Ok(Json(made))
}

/// `GET /door/apps`: the apps behind the door, who is granted each, the devices waiting for
/// approval to open a sensitive one, and the devices approved.
pub async fn apps_status(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    Ok(Json(apps::status(&st, &door)))
}

#[derive(Deserialize)]
pub struct AppDecideBody {
    /// The door session (its id, as Security lists devices).
    session: String,
    app: String,
    approve: bool,
}

/// `POST /door/apps/decide`: lets one door session open a sensitive app, or ends that (and
/// refuses it while it waits). An approval lasts as long as the session.
pub async fn apps_decide(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<AppDecideBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    apps::decide(&st, &door, &who.person, &b.session, &b.app, b.approve).map_err(|(status, why)| ApiError(status, why))?;
    Ok(Json(serde_json::json!({ "ok": true })))
}

/// Tells castle.dogs.red the box's door address (`https://castle.dogs.red/<castle>`), and its
/// shown name when CASTLE_DOOR_TITLE gives one, so nobody edits the castle's row by hand after
/// the first set-up.
async fn tell_castle(door: &Door) {
    if door.told_castle.load(Ordering::Relaxed) {
        return;
    }
    let body = serde_json::json!({ "door": door.config.url, "title": door.config.title });
    if door.cloud(Method::POST, "/api/door/box/castle", Some(body)).await.is_ok() {
        door.told_castle.store(true, Ordering::Relaxed);
    }
}

/// Asks castle.dogs.red for join requests every LOOK_EVERY; each new one goes to the Global log
/// (and so to every admin's app watching the box, which offers Approve and Deny).
///
/// With the uplink open, castle.dogs.red says "nudge" the moment someone asks, so the box only
/// looks every UPLINKED_LOOK_EVERY besides: each look is a call against the free plan's daily
/// Workers limit.
pub async fn watch_requests(st: Shared) {
    let Some(door) = st.door.clone() else { return };
    let mut said_down = false;
    let mut first = true;
    loop {
        if !first {
            let wait = if door.uplinked.load(Ordering::Relaxed) { UPLINKED_LOOK_EVERY } else { LOOK_EVERY };
            tokio::select! {
                _ = tokio::time::sleep(wait) => {}
                _ = door.nudge.notified() => {}
            }
        }
        first = false;
        tell_castle(&door).await;
        let listed = match door.cloud(Method::GET, "/api/door/box/requests", None).await {
            Ok(listed) => {
                said_down = false;
                listed
            }
            Err(why) => {
                if !said_down {
                    eprintln!("[castled] public door: {why}");
                    said_down = true;
                }
                continue;
            }
        };
        let pending: Vec<(String, String, bool)> = listed
            .get("requests")
            .and_then(|r| r.as_array())
            .map(|list| {
                list.iter()
                    .filter(|r| r.get("status").and_then(|s| s.as_str()) == Some("pending"))
                    .filter_map(|r| {
                        let owner = r.get("role").and_then(|s| s.as_str()) == Some("owner");
                        Some((r.get("person")?.as_str()?.to_string(), r.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string(), owner))
                    })
                    .collect()
            })
            .unwrap_or_default();
        let ids: Vec<String> = pending.iter().map(|(id, _, _)| id.clone()).collect();
        for fresh in door.first_heard(&ids) {
            let Some((_, name, owner)) = pending.iter().find(|(id, _, _)| *id == fresh) else { continue };
            let name: String = name.chars().filter(|c| !c.is_control()).take(60).collect();
            let name = if name.is_empty() { "Someone".to_string() } else { name };
            let said = if *owner { format!("Link this castle to a Castle account: {name}") } else { format!("New member wishes to join: {name}") };
            st.global.note("door.join-request", &said);
        }
    }
}

// ---------------------------------------------------------------------------------------
// The public listener
// ---------------------------------------------------------------------------------------

/// The visitor's address. `X-Forwarded-For` is trusted ONLY when `edge_verified` is true
/// (after `X-Castle-Edge` HMAC verification succeeded) and any socket peer is loopback.
fn visitor(peer: Option<SocketAddr>, headers: &HeaderMap, edge_verified: bool) -> String {
    if let Some(p) = peer {
        if !p.ip().is_loopback() {
            return p.ip().to_string();
        }
    }
    if edge_verified {
        if let Some(ip) = headers
            .get("x-forwarded-for")
            .and_then(|v| v.to_str().ok())
            .and_then(|v| v.rsplit(',').next())
            .and_then(|v| v.trim().parse::<IpAddr>().ok())
        {
            return ip.to_string();
        }
    }
    peer.map(|p| p.ip().to_string()).unwrap_or_default()
}

fn refuse(status: StatusCode, msg: &str) -> Response {
    ApiError(status, msg.into()).into_response()
}

/// Over the limit: a page that tries again by itself for a browser opening a page, the usual
/// JSON answer for the app's calls.
/// The app gets its CORS header here too (this answer comes before the CORS layer), so it
/// can read "wait a minute" rather than take the refusal for a box that is not answering.
fn busy(headers: &HeaderMap) -> Response {
    let page = headers.get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|v| v.contains("text/html"));
    if !page {
        let mut res = refuse(StatusCode::TOO_MANY_REQUESTS, "too many calls: wait a minute");
        if let Some(origin) = headers.get(header::ORIGIN).filter(|o| o.to_str().is_ok_and(app_origin)) {
            res.headers_mut().insert(header::ACCESS_CONTROL_ALLOW_ORIGIN, origin.clone());
            res.headers_mut().insert(header::VARY, HeaderValue::from_static("origin"));
        }
        return res;
    }
    let html = "<!doctype html><meta charset=utf-8><meta name=viewport content=\"width=device-width\"><meta http-equiv=refresh content=10><title>One moment</title><body style=\"background:#111;color:#eee;font:16px system-ui;display:grid;place-items:center;height:100vh;margin:0\"><p>Busy for a moment. Trying again by itself.</p>";
    let mut res = (StatusCode::TOO_MANY_REQUESTS, html).into_response();
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("text/html; charset=utf-8"));
    res.headers_mut().insert(header::RETRY_AFTER, HeaderValue::from_static("10"));
    res
}

/// Whether a call is under an app's path (`/<castle>/apps/...`): its answers are streamed and
/// keep the app's own content policy.
fn is_app_path(castle: &str, path: &str) -> bool {
    path.starts_with(&format!("/{castle}/apps/"))
}

fn is_allowed_host(door: &Door, headers: &HeaderMap) -> bool {
    let expected = door.config.host();
    let bare = expected.split(':').next().unwrap_or("");
    if let Some(xfh) = headers.get("x-forwarded-host").and_then(|h| h.to_str().ok()) {
        return xfh.eq_ignore_ascii_case(expected) || xfh.eq_ignore_ascii_case(bare);
    }
    let host = headers.get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let host_bare = host.split(':').next().unwrap_or("");
    host.eq_ignore_ascii_case(expected)
        || host.eq_ignore_ascii_case(bare)
        || host.eq_ignore_ascii_case(&door.config.bind.to_string())
        || host_bare.parse::<IpAddr>().is_ok_and(|ip| ip.is_loopback())
        || host_bare.eq_ignore_ascii_case("localhost")
}

/// Every request: verify `X-Castle-Edge` first (401 without it), then trust `X-Forwarded-For`,
/// check Host/X-Forwarded-Host, rate limit, strip Tailscale headers, and apply privacy headers.
async fn guard(State(st): State<Shared>, mut req: Request, next: Next) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    for name in TAILNET_HEADERS {
        req.headers_mut().remove(name);
    }
    let path_and_query = req.uri().path_and_query().map(|pq| pq.as_str()).unwrap_or("/");
    let edge_ok = req.headers().get(EDGE_HEADER).and_then(|h| h.to_str().ok()).is_some_and(|h| door.check_edge(req.method().as_str(), path_and_query, h));
    if !edge_ok {
        return refuse(StatusCode::UNAUTHORIZED, "missing or invalid edge signature");
    }
    req.headers_mut().remove(EDGE_HEADER);
    if !is_allowed_host(&door, req.headers()) {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "wrong address");
    }
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let from = visitor(peer, req.headers(), true);
    let place = edge_place(req.headers());
    if let Some(actor) = req.extensions().get::<devices::Actor>() {
        actor.from(&at_place(&from, &place));
    }
    req.extensions_mut().insert(EdgeVisitor(from.clone(), place));
    // The sealed channel's own call is limited per request inside it (seal.rs `dispatch`).
    let sealed = req.uri().path() == format!("/{}/api/v1/seal", door.config.name) && req.method() == Method::POST;
    let app = is_app_path(&door.config.name, req.uri().path());
    let streamed = if sealed {
        true
    } else {
        match admit(&st, &door, &req, &from) {
            Ok(streamed) => streamed,
            Err(res) => return res,
        }
    };
    let mut res = if streamed {
        next.run(req).await
    } else {
        match tokio::time::timeout(CALL_TIMEOUT, next.run(req)).await {
            Ok(res) => res,
            Err(_) => refuse(StatusCode::GATEWAY_TIMEOUT, "the box took too long"),
        }
    };
    let h = res.headers_mut();
    // An app behind the door keeps its own content policy when it sends one.
    if !(app && h.contains_key(header::CONTENT_SECURITY_POLICY)) {
        h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CONTENT_POLICY));
    }
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(devices::DEVICES_HEADER, HeaderValue::from_static("1"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

/// The limits of one call, at the door or inside the sealed channel: the rate for strangers,
/// and Cloudflare's 100 MB. Ok(true) for a call that streams (no call timeout).
pub(crate) fn admit(st: &crate::AppState, door: &Door, req: &Request, from: &str) -> Result<bool, Response> {
    let path = req.uri().path().to_string();
    let enter_browser = format!("/{}/enter", door.config.name);
    let enter_api = format!("/{}/api/v1/enter", door.config.name);
    // The limit is for strangers. A signed-in person is never counted (video, photos and
    // folders make hundreds of calls a minute), and media and download links carry their own
    // permission, so they only count toward a much higher cap.
    // A browser's CORS check before an app's call (OPTIONS, no sign-in on it by the rules of
    // the web) is an ordinary call, even before /enter: only the sign-in itself counts as one.
    let preflight = req.method() == Method::OPTIONS && req.headers().contains_key(header::ACCESS_CONTROL_REQUEST_METHOD);
    let enter = !preflight && (path == enter_browser || path == enter_api || path == format!("/{}/api/v1/prove", door.config.name));
    let signed_in = !enter && door_secret(req.headers()).is_some_and(|(secret, _)| st.sessions.is_live_door(&secret));
    let ticketed = path.starts_with(&format!("/{}/api/v1/media/", door.config.name)) || path.starts_with(&format!("/{}/api/v1/download/", door.config.name)) || path.starts_with(&format!("/{}/api/v1/lock/open/", door.config.name));
    let hello = path == format!("/{}/api/v1/seal/hello", door.config.name);
    let (bucket, limit) = if hello {
        // Counted even with a session: a hello carries none, so anyone could claim one.
        if !door.allow(from, Limit::Hello, HELLO_PER_ADDRESS) {
            return Err(busy(req.headers()));
        }
        (Limit::Call, PER_ADDRESS)
    } else if enter {
        (Limit::Enter, ENTER_PER_ADDRESS)
    } else if ticketed {
        (Limit::Ticketed, TICKET_PER_ADDRESS)
    } else {
        (Limit::Call, PER_ADDRESS)
    };
    if !signed_in && !door.allow(from, bucket, limit) {
        return Err(busy(req.headers()));
    }
    // Cloudflare takes at most 100 MB in one request: say so plainly before any of it is read.
    let too_big = req.method() == Method::PUT
        && req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()).is_some_and(|n| n > MAX_DOOR_UPLOAD);
    if too_big {
        return Err(refuse(StatusCode::PAYLOAD_TOO_LARGE, "uploads through castle.dogs.red are limited to 100 MB per request"));
    }
    let app = is_app_path(&door.config.name, &path);
    let file_prefix = format!("/{}/api/v1/file", door.config.name);
    let upload_prefix = format!("/{}/api/v1/upload", door.config.name);
    let media_prefix = format!("/{}/api/v1/media/", door.config.name);
    let download_prefix = format!("/{}/api/v1/download/", door.config.name);
    // Uploads and imports (PUT) read their whole body before answering: no call timeout.
    let streamed = app
        || req.method() == Method::PUT
        || path.starts_with(&file_prefix)
        || path.starts_with(&upload_prefix)
        || path.starts_with(&media_prefix)
        || path.starts_with(&download_prefix)
        || path.starts_with(&format!("/{}/api/v1/lock/open/", door.config.name));
    Ok(streamed)
}

fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|part| part.trim().strip_prefix(&format!("{COOKIE}=")).map(str::to_string))
}

/// The session a door call carries: `Authorization: Bearer` (the app), else the cookie (a
/// browser). The bool says it came as the cookie.
fn door_secret(headers: &HeaderMap) -> Option<(String, bool)> {
    let bearer = headers.get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).map(|v| v.trim().to_string());
    match bearer {
        Some(b) if !b.is_empty() => Some((b, false)),
        _ => session_cookie(headers).map(|c| (c, true)),
    }
}

/// Who a door call is from: a door session still good, on a device still allowed (never one
/// started at home, never the box token), and the person behind it. Counts as a use of the
/// session, so it comes after `devices::authenticated` wherever anything private is answered.
pub(crate) fn door_caller(st: &crate::AppState, headers: &HeaderMap) -> Option<(Caller, crate::Who, bool)> {
    let (secret, by_cookie) = door_secret(headers)?;
    let view = st.sessions.inspect_door(&secret)?;
    st.door.as_ref()?.session_key(st, &view)?;
    let (session, _, key) = st.sessions.check(&secret)?;
    // Only a session the door itself started: a home session never opens the door's router.
    if !st.sessions.get(&session).is_some_and(|s| s.door) {
        return None;
    }
    let caller = Caller::Session(session);
    let asked = headers.get(crate::master::HEADER).and_then(|v| v.to_str().ok()).is_some_and(|v| v.eq_ignore_ascii_case("on"));
    let who = crate::who_of(st, &caller, key, asked)?;
    Some((caller, who, by_cookie))
}

/// Whether a page on `origin` may call the door's API: the Castle app's webviews, or the app
/// served from a tailnet name (`https://<name>.ts.net[:port]`).
fn app_origin(origin: &str) -> bool {
    if APP_ORIGINS.contains(&origin) {
        return true;
    }
    let Some(rest) = origin.strip_prefix("https://") else { return false };
    let (host, port) = match rest.rsplit_once(':') {
        Some((h, p)) => (h, Some(p)),
        None => (rest, None),
    };
    let port_ok = port.is_none_or(|p| !p.is_empty() && p.len() <= 5 && p.bytes().all(|b| b.is_ascii_digit()));
    let name = host.strip_suffix(".ts.net").unwrap_or("");
    port_ok
        && !name.is_empty()
        && !name.starts_with('.')
        && !name.ends_with('.')
        && !name.contains("..")
        && name.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-' || b == b'.')
}

/// The door's API calls: a door session, by bearer or by cookie, on an allowed device, every
/// call signed by that device (devices.rs `authenticated`). Then
/// the very same check as at home (main.rs `run_checked`): the web is the same Castle as the
/// apps, limited only by who the person is (admin, or their grants).
async fn member(State(st): State<Shared>, req: Request, next: Next) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let path = req.uri().path().to_string();
    let req = match devices::authenticated(&st, &door, req).await {
        Ok(req) => req,
        Err(refused) => return refused,
    };
    let Some((caller, who, by_cookie)) = door_caller(&st, req.headers()) else { return refuse(StatusCode::UNAUTHORIZED, crate::SIGNED_OUT) };
    if by_cookie && req.method() != Method::GET && req.method() != Method::HEAD {
        // No other site can make this call: it is signed by the device, method, address and
        // body (devices.rs), which only the castle's own page can do. Origin is checked besides.
        if let Some(origin) = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
            if origin != door.config.origin.as_str() {
                return refuse(StatusCode::FORBIDDEN, "refused");
            }
        }
    }
    crate::run_checked(st, caller, who, path, "door", req, next).await
}


/// Where `/<castle>/enter` may send the browser on: `/<castle>/` or a path under
/// `/<castle>/apps/`, with one leading slash, no `//`, no backslash, no `..` segment and no
/// control character. Anything else becomes `/<castle>/`.
fn safe_next(castle: &str, next: &str) -> String {
    let root = format!("/{castle}/");
    let apps = format!("/{castle}/apps/");
    let shaped = next == root || next.starts_with(&apps);
    let path_part = next.split('?').next().unwrap_or(next);
    let has_dotdot = path_part.split('/').any(|seg| seg == "..");
    if shaped && !has_dotdot && !next.contains("//") && !next.contains('\\') && !next.chars().any(char::is_control) {
        next.to_string()
    } else {
        root
    }
}

/// A browser's name, cut short, for a door session's device.
fn browser_device(headers: &HeaderMap) -> String {
    headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(device_name).unwrap_or_else(|| "A browser".into())
}

/// A short name for the browser, from its user agent: "iPhone Safari", "Android Chrome".
fn device_name(agent: &str) -> String {
    let os = ["iPhone", "iPad", "Android", "Mac OS X", "Windows", "Linux"].into_iter().find(|os| agent.contains(os)).unwrap_or("A device");
    let os = if os == "Mac OS X" { "Mac" } else { os };
    let browser = if agent.contains("Edg/") {
        "Edge"
    } else if agent.contains("Firefox/") || agent.contains("FxiOS") {
        "Firefox"
    } else if agent.contains("Chrome/") || agent.contains("CriOS") {
        "Chrome"
    } else if agent.contains("Safari/") {
        "Safari"
    } else {
        "browser"
    };
    format!("{os} {browser}")
}

fn render_index(door: &Door) -> String {
    PAGE_HTML.replace("<!--door-base-->", &format!("/{}", door.config.name))
}

fn escape_attr(text: &str) -> String {
    text.replace('&', "&amp;").replace('"', "&quot;").replace('<', "&lt;").replace('>', "&gt;")
}

fn render_web_index(dir: &Path, door: &Door) -> Option<String> {
    let html = std::fs::read_to_string(dir.join("index.html")).ok()?;
    let title = std::env::var("CASTLE_DOOR_TITLE").ok().map(|t| clean_label(&t)).filter(|t| !t.is_empty()).unwrap_or_else(|| door.config.name.clone());
    let metas = format!(
        "<meta name=\"castle-door\" content=\"/{}\"><meta name=\"castle-door-title\" content=\"{}\">",
        escape_attr(&door.config.name),
        escape_attr(&title),
    );
    if let Some(at) = html.find("</head>") {
        let mut out = String::with_capacity(html.len() + metas.len());
        out.push_str(&html[..at]);
        out.push_str(&metas);
        out.push_str(&html[at..]);
        Some(out)
    } else {
        Some(format!("{metas}{html}"))
    }
}

async fn index_page(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    if let Some(dir) = &st.web_dir {
        if let Some(html) = render_web_index(dir, &door) {
            if !devices::has_session(&st, &door, &headers) {
                let again = format!("{}/{}", door.config.cloud, door.config.name);
                let mut res = StatusCode::FOUND.into_response();
                if let Ok(loc) = HeaderValue::from_str(&again) {
                    res.headers_mut().insert(header::LOCATION, loc);
                }
                return res;
            }
            return ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], html).into_response();
        }
    }
    ([(header::CONTENT_TYPE, "text/html; charset=utf-8"), (header::CACHE_CONTROL, "no-cache")], render_index(&door)).into_response()
}

fn web_mime(name: &str) -> &'static str {
    match Path::new(name).extension().and_then(|e| e.to_str()).unwrap_or("") {
        "js" | "mjs" => "text/javascript; charset=utf-8",
        "css" => "text/css; charset=utf-8",
        "svg" => "image/svg+xml",
        "png" => "image/png",
        "webp" => "image/webp",
        "jpg" | "jpeg" => "image/jpeg",
        "ico" => "image/x-icon",
        "woff2" => "font/woff2",
        "woff" => "font/woff",
        "ttf" => "font/ttf",
        "json" | "webmanifest" => "application/json; charset=utf-8",
        "wasm" => "application/wasm",
        _ => "application/octet-stream",
    }
}

/// Serves static files from `web_dir` (strictly read-only, no traversal, no index.html).
async fn web_static(State(st): State<Shared>, axum::extract::Path(file): axum::extract::Path<String>, assets: bool) -> Response {
    let Some(dir) = &st.web_dir else { return refuse(StatusCode::NOT_FOUND, "not found") };
    if file.is_empty() || file.contains('\0') || file.contains('\\') || file.starts_with('/') {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    let rel = Path::new(&file);
    if rel.components().any(|c| !matches!(c, std::path::Component::Normal(_))) {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    if !assets && file == "index.html" {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    let full = if assets { dir.join("assets").join(rel) } else { dir.join(rel) };
    let Ok(bytes) = tokio::fs::read(&full).await else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let cache = if assets { "public, max-age=31536000, immutable" } else { "public, max-age=3600" };
    ([(header::CONTENT_TYPE, web_mime(&file)), (header::CACHE_CONTROL, cache)], bytes).into_response()
}

async fn web_asset(st: State<Shared>, p: axum::extract::Path<String>) -> Response {
    web_static(st, p, true).await
}

async fn web_root_file(st: State<Shared>, p: axum::extract::Path<String>) -> Response {
    web_static(st, p, false).await
}

/// Ends a door session and what hangs on it, and tells the browser to drop its cookie.
fn end_door_session(st: &crate::AppState, castle: &str, session: Option<&str>) -> Response {
    if let Some(session) = session.filter(|s| !s.is_empty()) {
        let _ = st.sessions.end(session);
        st.end_links_of(session);
        if let Some(door) = &st.door {
            door.prune_approved(st);
        }
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    let clear = format!("{COOKIE}=; Path=/{castle}/; Max-Age=0; HttpOnly; Secure; SameSite=Strict");
    if let Ok(v) = HeaderValue::from_str(&clear) {
        res.headers_mut().insert(header::SET_COOKIE, v);
    }
    res
}

/// `POST /<castle>/signout`: ends this browser's session (the member page).
async fn sign_out(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    if headers.get(CSRF_HEADER).is_none() {
        return refuse(StatusCode::FORBIDDEN, "refused");
    }
    if let Some(origin) = headers.get(header::ORIGIN).and_then(|o| o.to_str().ok()) {
        if origin != door.config.origin.as_str() {
            return refuse(StatusCode::FORBIDDEN, "refused");
        }
    }
    match session_cookie(&headers).and_then(|s| st.sessions.check(&s)) {
        Some((session, _, _)) if st.sessions.get(&session).is_some_and(|s| s.door) => end_door_session(&st, &door.config.name, Some(&session)),
        _ => end_door_session(&st, &door.config.name, None),
    }
}

/// `POST /<castle>/api/v1/signout`: ends the session this call carries (bearer or cookie).
async fn api_sign_out(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    end_door_session(&st, &door.config.name, Some(caller.session()))
}

#[derive(Deserialize)]
struct HandoffBody {
    #[serde(default)]
    next: String,
}

/// `POST /<castle>/api/v1/handoff { next }`: the Castle app, signed in at the door, opens a
/// page of the castle (an app under /<castle>/apps/) in the device's browser, which has a
/// sign-in of its own that may have ended. The answer is `{ url }`: `/<castle>/enter` with a
/// one-minute, one-use ticket for this same person, going on to `next`. The browser then
/// gets its own session, as it would through castle.dogs.red; a sensitive app still asks for
/// that device's approval as before.
async fn handoff(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<HandoffBody>) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let Some(cloud) = door.cloud_person(&who.person) else {
        return refuse(StatusCode::FORBIDDEN, "this person has no Castle account linked to this castle");
    };
    let name = st.people.get(&who.person).map(|p| p.name).unwrap_or_default();
    let Some(ticket) = door.browser_ticket(&cloud, &name) else { return refuse(StatusCode::SERVICE_UNAVAILABLE, "this castle is not linked yet") };
    let next = safe_next(&door.config.name, &b.next);
    let url = format!("{}/{}/enter?t={}&next={}", door.config.cloud.trim_end_matches('/'), door.config.name, ticket, encode_query(&next));
    Json(serde_json::json!({ "url": url })).into_response()
}

/// Percent-encodes a query value (everything but unreserved characters).
fn encode_query(value: &str) -> String {
    value.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect()
}

/// `GET /<castle>/me`: who is signed in on this browser, for the member page's header.
async fn me(State(st): State<Shared>, req: Request) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let again = format!("{}/{}", door.config.cloud, door.config.name);
    let headers = match devices::authenticated(&st, &door, req).await {
        Ok(req) => req.headers().clone(),
        Err(_) => HeaderMap::new(),
    };
    match door_caller(&st, &headers).and_then(|(_, who, _)| st.people.get(&who.person)) {
        Some(p) => Json(serde_json::json!({ "name": p.name, "castle": door.config.name, "again": again })).into_response(),
        None => (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": crate::SIGNED_OUT, "again": again }))).into_response(),
    }
}


fn asset(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

/// The door's own API calls, on top of every call of the private router (main.rs `calls`),
/// each written down for the test that checks grants.rs maps them all.
pub(crate) fn door_calls() -> crate::Calls {
    crate::Calls::new().route("/signout", post(api_sign_out)).route("/handoff", post(handoff)).route("/apps/{app}/approval", get(apps::approval))
}

/// The door's routes, without `guard`: the router below, and what the sealed channel runs a
/// request inside it through (seal.rs `dispatch`), its edge already checked.
pub(crate) fn routes(st: Shared) -> Router {
    let name = st.door.as_ref().map(|d| d.config.name.clone()).unwrap_or_default();
    let calls = crate::calls(&st).merge(door_calls()).router.route_layer(middleware::from_fn_with_state(st.clone(), member));
    let cors = tower_http::cors::CorsLayer::new()
        .allow_origin(tower_http::cors::AllowOrigin::predicate(|origin, _| origin.to_str().is_ok_and(app_origin)))
        .allow_methods([Method::GET, Method::POST, Method::PUT])
        .allow_headers([
            header::AUTHORIZATION,
            header::CONTENT_TYPE,
            header::RANGE,
            axum::http::HeaderName::from_static(devices::PROOF),
            axum::http::HeaderName::from_static("idempotency-key"),
        ])
        .expose_headers([header::CONTENT_RANGE, header::ACCEPT_RANGES, header::CONTENT_LENGTH, axum::http::HeaderName::from_static(devices::TIME_HEADER), axum::http::HeaderName::from_static(devices::DEVICES_HEADER)]);
    // Media and download links carry their own short-lived permission (theater.rs, main.rs),
    // as on the private router.
    // /hello: name and version, to no one in particular, as at home. castle.dogs.red asks it to
    // tell an app whether this box answers (accounts/lib/api.js `reach`).
    let api = Router::new()
        .route("/hello", get(crate::hello))
        // The sealed channel (door/seal.rs): its body is read as a stream, of any size.
        .route("/seal/hello", post(seal::hello))
        .route("/seal", post(seal::exchange).layer(DefaultBodyLimit::disable()))
        .route("/enter", post(devices::challenge))
        .route("/prove", post(devices::prove))
        .route("/download/{ticket}", get(crate::download_get))
        .merge(crate::lock::open_routes(&st.lock))
        .merge(
            Router::new()
                .route("/media/{ticket}", get(crate::media))
                .route("/media/{ticket}/sub/{n}", get(crate::media_subtitle))
                .route("/media/{ticket}/captions", get(crate::media_captions))
                .route_layer(middleware::from_fn_with_state(st.clone(), crate::media_guard)),
        )
        .merge(calls)
        .layer(cors);
    let access = middleware::from_fn_with_state(st.access.clone(), crate::access::watch);
    let mut r = Router::new();
    if !name.is_empty() {
        r = r
            .route(&format!("/{name}/"), get(index_page))
            .route(&format!("/{name}/assets/{{*file}}"), get(web_asset))
            .route(&format!("/{name}/door.js"), get(|| async { asset("text/javascript; charset=utf-8", PAGE_JS) }))
            .route(&format!("/{name}/door.css"), get(|| async { asset("text/css; charset=utf-8", PAGE_CSS) }))
            .route(&format!("/{name}/door-wait.js"), get(|| async { asset("text/javascript; charset=utf-8", WAIT_JS) }))
            // castle.dogs.red serves the page at /<castle>/enter itself (accounts/lib/routes.js):
            // it has the device sign in at /api/v1/enter and /prove. A link alone gives nothing.
            .route(&format!("/{name}/enter"), get(|| async { refuse(StatusCode::FORBIDDEN, "This device signs in with its own key: open the castle again") }))
            .route(&format!("/{name}/me"), get(me))
            .route(&format!("/{name}/signout"), post(sign_out))
            .route(&format!("/{name}/apps/{{app}}"), any(apps::bare))
            .route(&format!("/{name}/apps/{{app}}/"), any(apps::proxy))
            .route(&format!("/{name}/apps/{{app}}/{{*rest}}"), any(apps::proxy))
            .nest(&format!("/{name}/api/v1"), api)
            .route(&format!("/{name}/{{file}}"), get(web_root_file));
    }
    r.fallback(|| async { refuse(StatusCode::NOT_FOUND, "not found") }).layer(DefaultBodyLimit::max(MAX_BODY)).layer(access).with_state(st)
}

/// The door's own router: everything lives under `/<castle>/` (404 outside it), every call
/// checked by `guard` first, and every call recorded (`devices::audit`).
pub fn router(st: Shared) -> Router {
    routes(st.clone()).layer(middleware::from_fn_with_state(st.clone(), guard)).layer(middleware::from_fn_with_state(st, devices::audit))
}

const STARTING: u8 = 0;
const LISTENING: u8 = 1;
const FAILED: u8 = 2;

impl Door {
    fn health(&self) -> (&'static str, bool) {
        match self.listener.load(Ordering::Relaxed) {
            LISTENING => ("listening", self.uplinked.load(Ordering::Relaxed)),
            FAILED => ("failed", false),
            _ => ("starting", false),
        }
    }
}

/// Listens on the door's address until the box stops.
pub async fn serve(st: Shared, stopping: tokio::sync::watch::Receiver<bool>) {
    let Some(door) = st.door.clone() else { return };
    let addr = door.config.bind;
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            door.listener.store(FAILED, Ordering::Relaxed);
            eprintln!("[castled] the public door could not listen on {addr}: {e}");
            return;
        }
    };
    eprintln!("[castled] public door for {} on {addr}, published at {}", door.config.name, door.config.url);
    let app = router(st).into_make_service_with_connect_info::<SocketAddr>();
    let mut stopping = stopping;
    door.listener.store(LISTENING, Ordering::Relaxed);
    let _ = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = stopping.wait_for(|s| *s).await;
        })
        .await;
    door.listener.store(FAILED, Ordering::Relaxed);
}

pub(crate) fn b64url_encode(bytes: &[u8]) -> String {
    const ABC: &[u8] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789-_";
    let mut out = String::new();
    for chunk in bytes.chunks(3) {
        let n = chunk.iter().enumerate().fold(0u32, |acc, (i, b)| acc | (*b as u32) << (16 - 8 * i));
        let chars = chunk.len() + 1;
        for i in 0..chars {
            out.push(ABC[((n >> (18 - 6 * i)) & 63) as usize] as char);
        }
    }
    out
}

#[cfg(test)]
pub(crate) fn sign_edge(key: &[u8], secs: u64, method: &str, path_and_query: &str) -> String {
    let signed = format!("{EDGE_LABEL}{secs}\n{method}\n{path_and_query}");
    let sig = b64url_encode(&crate::bucket::hmac(key, signed.as_bytes()));
    format!("{secs}.{sig}")
}

#[cfg(test)]
pub(crate) fn mint_test_ticket(key: &[u8], castle: &str, person: &str, nonce: &str, exp: u64, app: bool) -> String {
    mint_test_ticket_of(key, castle, person, nonce, exp, app.then_some("app"))
}

#[cfg(test)]
pub(crate) fn mint_test_ticket_of(key: &[u8], castle: &str, person: &str, nonce: &str, exp: u64, kind: Option<&str>) -> String {
    let mut obj = serde_json::json!({ "v": 1, "c": castle, "p": person, "n": "Sam", "nonce": nonce, "exp": exp });
    if let Some(kind) = kind {
        obj["a"] = serde_json::json!(kind);
    }
    let payload = b64url_encode(obj.to_string().as_bytes());
    let sig = b64url_encode(&crate::bucket::hmac(key, format!("{TICKET_LABEL}{payload}").as_bytes()));
    format!("{payload}.{sig}")
}

#[cfg(test)]
mod tests {
    use super::*;

    fn door_with(members: &[(&str, &str)]) -> (Door, PathBuf) {
        let dir = std::env::temp_dir().join(format!("castle-door-{}", random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let config = Config {
            name: "home".into(),
            url: "https://castle.dogs.red/home".into(),
            origin: "https://castle.dogs.red".into(),
            bind: DEFAULT_BIND.parse().unwrap(),
            cloud: DEFAULT_CLOUD.into(),
            keys: vec![vec![7u8; 32]],
            apps: None,
            uplink: false,
            owner: None,
            title: None,
        };
        let door = Door::open(config, &dir);
        for (cloud, local) in members {
            door.remember(cloud, Some(local)).unwrap();
        }
        (door, dir)
    }

    #[tokio::test]
    async fn an_uplink_without_a_listener_is_not_online() {
        let dir = crate::wallet::tests::scratch();
        let (mut st, _) = crate::tests::test_box_with_door(&dir.join("vault"), DEFAULT_CLOUD, None);
        let busy = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let door = std::sync::Arc::get_mut(std::sync::Arc::get_mut(&mut st).unwrap().door.as_mut().unwrap()).unwrap();
        door.config.bind = busy.local_addr().unwrap();
        door.uplinked.store(true, Ordering::Relaxed);
        assert_eq!(door.health(), ("starting", false));
        let (_tx, rx) = tokio::sync::watch::channel(false);
        serve(st.clone(), rx.clone()).await;
        let door = st.door.as_ref().unwrap();
        assert_eq!(door.health(), ("failed", false));
        drop(busy);
        let serving = tokio::spawn(serve(st.clone(), rx));
        tokio::time::timeout(Duration::from_secs(3), async {
            while !door.health().1 {
                tokio::task::yield_now().await;
            }
        }).await.unwrap();
        _tx.send(true).unwrap();
        serving.await.unwrap();
        assert!(!door.health().1);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    // A door member taken off the box: the door no longer leads to them, and someone let in
    // again under the same name is a new member, with a new id and nothing of the old one's.
    #[test]
    fn a_removed_door_member_let_in_again_is_someone_new() {
        let (door, dir) = door_with(&[("cloud-sam", "sam"), ("cloud-pat", "pat")]);
        assert_eq!(door.forget_local("sam").unwrap(), ["cloud-sam"]);
        let exp = now_secs() + 60;
        assert_eq!(door.check_ticket(&mint_test_ticket(&[7u8; 32], "home", "cloud-sam", "aaaaaaaaaaaaaaaa", exp, false), TicketKind::Browser), Err(Refused::NotMember));
        assert_eq!(door.locals(), vec!["pat".to_string()]);
        let _ = std::fs::remove_dir_all(dir);

        let dir = crate::wallet::tests::scratch();
        let st = crate::wallet::tests::test_box(&dir.join("vault"));
        let first = add_member(&st, "Alex Smith").unwrap();
        assert_eq!(first, "alex-smith");
        std::fs::write(st.root.join(crate::PEOPLE_DIR).join(&first).join("note.txt"), b"theirs").unwrap();
        crate::remove_person(&st, &first).unwrap();
        let again = add_member(&st, "Alex Smith").unwrap();
        assert_eq!(again, "alex-smith-2");
        assert!(!st.root.join(crate::PEOPLE_DIR).join(&again).join("note.txt").exists());
        assert_eq!(st.people.get(&again).unwrap().login, "alex-smith");
        // A name someone has now goes on to the next: their first name.
        assert_eq!(st.people.get(&add_member(&st, "Alex Smith").unwrap()).unwrap().name, "Alex");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_burst_of_calls_leaves_the_sign_ins_alone() {
        // 2026-12-10: the app woke with an ended session, made ~20 calls (401) and their CORS
        // checks, and its sign-in then got 429 because every call shared one count.
        let (door, dir) = door_with(&[]);
        for _ in 0..PER_ADDRESS {
            assert!(door.allow("1.2.3.4", Limit::Call, PER_ADDRESS));
        }
        assert!(!door.allow("1.2.3.4", Limit::Call, PER_ADDRESS));
        for _ in 0..ENTER_PER_ADDRESS {
            assert!(door.allow("1.2.3.4", Limit::Enter, ENTER_PER_ADDRESS));
        }
        assert!(!door.allow("1.2.3.4", Limit::Enter, ENTER_PER_ADDRESS));
        assert!(door.allow("5.6.7.8", Limit::Enter, ENTER_PER_ADDRESS));
        // New sealed sessions have a tighter count of their own.
        for _ in 0..HELLO_PER_ADDRESS {
            assert!(door.allow("9.9.9.9", Limit::Hello, HELLO_PER_ADDRESS));
        }
        assert!(!door.allow("9.9.9.9", Limit::Hello, HELLO_PER_ADDRESS));
        assert!(door.allow("9.9.9.9", Limit::Call, PER_ADDRESS));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_box_hands_its_own_door_session_to_the_browser() {
        let (door, dir) = door_with(&[("cloud-sam", "sam")]);
        assert_eq!(door.cloud_person("sam").as_deref(), Some("cloud-sam"));
        assert_eq!(door.cloud_person("nobody"), None);
        let ticket = door.browser_ticket("cloud-sam", "Sam").unwrap();
        // A browser ticket, good once, at /enter; never at the app's enter.
        assert_eq!(door.check_ticket(&ticket, TicketKind::App).unwrap_err(), Refused::WrongKind);
        let other = door.browser_ticket("cloud-sam", "Sam").unwrap();
        assert_eq!(door.check_ticket(&other, TicketKind::Browser).unwrap(), ("cloud-sam".into(), "Sam".into(), "sam".into()));
        assert_eq!(door.check_ticket(&other, TicketKind::Browser).unwrap_err(), Refused::Used);
        assert_eq!(encode_query("/home/apps/money24/"), "%2Fhome%2Fapps%2Fmoney24%2F");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_invite_email_is_checked_before_it_leaves_the_box() {
        assert_eq!(check_invite_email(" mom@example.com ").as_deref(), Ok("mom@example.com"));
        for bad in ["", "mom", "@example.com", "mom@", "mom@example", "mom@.com", "mom@example.", "m o m@example.com", "a@b@c.com"] {
            assert!(check_invite_email(bad).is_err(), "{bad}");
        }
        assert!(check_invite_email(&format!("{}@example.com", "a".repeat(250))).is_err());
    }

    #[test]
    fn castle_name_validation_follows_owner_rule() {
        assert_eq!(clean_castle_name("home").unwrap(), "home");
        assert_eq!(clean_castle_name("  My Castle 1  ").unwrap(), "my-castle-1");
        assert_eq!(clean_castle_name("a".repeat(30).as_str()).unwrap().len(), 30);

        for bad in [
            "", "abc", &"a".repeat(31), "-home", "home-", "my--castle", "my  castle", "my_castle", "my.castle", "u", "account", "link", "claim", "sso-callback", "demo", "api", "assets", "invite",
            "apps", "static", "_", "admin", "login", "signin", "signup", "join", "auth", "settings", "health", "status", "privacy", "docs", "thanks", "derp", "cdn-cgi",
        ] {
            assert!(clean_castle_name(bad).is_err(), "{bad:?} should be rejected");
        }
    }

    #[test]
    fn a_good_ticket_lets_in_the_member_it_names_once_and_respects_kind() {
        let (door, dir) = door_with(&[("cloud-sam", "sam")]);
        let exp = now_secs() + 60;
        let browser = mint_test_ticket(&[7u8; 32], "home", "cloud-sam", "0123456789abcdef", exp, false);
        assert_eq!(door.check_ticket(&browser, TicketKind::App), Err(Refused::WrongKind));
        assert_eq!(door.check_ticket(&browser, TicketKind::Browser).map(|(_, _, local)| local), Ok("sam".to_string()));
        assert_eq!(door.check_ticket(&browser, TicketKind::Browser), Err(Refused::Used));

        let app_t = mint_test_ticket(&[7u8; 32], "home", "cloud-sam", "fedcba9876543210", exp, true);
        assert_eq!(door.check_ticket(&app_t, TicketKind::Browser), Err(Refused::WrongKind));
        assert_eq!(door.check_ticket(&app_t, TicketKind::App).map(|(_, _, local)| local), Ok("sam".to_string()));
        assert_eq!(door.check_ticket(&app_t, TicketKind::App), Err(Refused::Used));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn tickets_that_are_forged_old_or_for_others_are_refused() {
        let (door, dir) = door_with(&[("cloud-sam", "sam")]);
        let exp = now_secs() + 60;
        assert_eq!(door.check_ticket(&mint_test_ticket(&[8u8; 32], "home", "cloud-sam", "aaaaaaaaaaaaaaaa", exp, false), TicketKind::Browser), Err(Refused::Signature));
        assert_eq!(door.check_ticket(&mint_test_ticket(&[7u8; 32], "other", "cloud-sam", "bbbbbbbbbbbbbbbb", exp, false), TicketKind::Browser), Err(Refused::OtherCastle));
        assert_eq!(door.check_ticket(&mint_test_ticket(&[7u8; 32], "home", "cloud-sam", "cccccccccccccccc", now_secs() - 1, false), TicketKind::Browser), Err(Refused::Expired));
        assert_eq!(door.check_ticket(&mint_test_ticket(&[7u8; 32], "home", "cloud-sam", "dddddddddddddddd", now_secs() + 3600, false), TicketKind::Browser), Err(Refused::Expired));
        assert_eq!(door.check_ticket(&mint_test_ticket(&[7u8; 32], "home", "cloud-alex", "eeeeeeeeeeeeeeee", exp, false), TicketKind::Browser), Err(Refused::NotMember));
        assert_eq!(door.check_ticket("no-dot", TicketKind::Browser), Err(Refused::Malformed));
        assert_eq!(door.check_ticket(&format!("{}x", mint_test_ticket(&[7u8; 32], "home", "cloud-sam", "ffffffffffffffff", exp, false)), TicketKind::Browser), Err(Refused::Signature));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn edge_header_verifies_hmac_method_path_and_freshness() {
        let (door, dir) = door_with(&[]);
        let now = now_secs();
        let good = sign_edge(&[7u8; 32], now, "GET", "/home/enter?t=abc");
        assert!(door.check_edge("GET", "/home/enter?t=abc", &good));
        assert!(!door.check_edge("POST", "/home/enter?t=abc", &good));
        assert!(!door.check_edge("GET", "/home/enter?t=abd", &good));
        assert!(!door.check_edge("GET", "/home/enter?t=abc", &sign_edge(&[8u8; 32], now, "GET", "/home/enter?t=abc")));
        assert!(!door.check_edge("GET", "/home/enter?t=abc", &sign_edge(&[7u8; 32], now - 91, "GET", "/home/enter?t=abc")));
        assert!(!door.check_edge("GET", "/home/enter?t=abc", &sign_edge(&[7u8; 32], now + 91, "GET", "/home/enter?t=abc")));
        assert!(door.check_edge("GET", "/home/enter?t=abc", &sign_edge(&[7u8; 32], now - 90, "GET", "/home/enter?t=abc")));
        assert!(!door.check_edge("GET", "/home/enter?t=abc", "not-valid"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn signature_labels_are_distinct_and_prefix_free() {
        let labels = [TICKET_LABEL, BOX_LABEL, EDGE_LABEL];
        for i in 0..labels.len() {
            for j in 0..labels.len() {
                if i != j {
                    assert!(!labels[i].starts_with(labels[j]), "{} vs {}", labels[i], labels[j]);
                }
            }
        }
    }

    #[test]
    fn next_must_stay_under_castle_root_or_apps() {
        assert_eq!(safe_next("home", "/home/"), "/home/");
        assert_eq!(safe_next("home", "/home/apps/money24/desk?tab=1"), "/home/apps/money24/desk?tab=1");
        for bad in ["/", "/apps/money24/", "/other/apps/money24/", "/home/apps/../enter", "/home//apps/x", "/home/apps/x\\y", "/home/apps/x\n", "https://evil.example"] {
            assert_eq!(safe_next("home", bad), "/home/", "{bad:?}");
        }
    }

    #[test]
    fn invite_fields_are_validated_and_bounded() {
        let now = 1_800_000_000u64;
        assert_eq!(parse_invite_expires(None, Some(3600), now, true).unwrap(), Some(now + 3600));
        assert_eq!(parse_invite_expires(Some(&serde_json::json!(now + 86400)), None, now, true).unwrap(), Some(now + 86400));
        assert_eq!(parse_invite_expires(Some(&serde_json::json!((now + 86400) * 1000)), None, now, true).unwrap(), Some(now + 86400));
        assert!(parse_invite_expires(None, None, now, true).is_err());
        assert_eq!(parse_invite_expires(None, None, now, false).unwrap(), None);
        assert!(parse_invite_expires(None, Some(0), now, true).is_err());
        assert!(parse_invite_expires(None, Some(MAX_INVITE_EXPIRES_SECS + 1), now, true).is_err());
        assert!(parse_invite_expires(Some(&serde_json::json!(now - 10)), None, now, true).is_err());
        assert!(check_max_uses(1).is_ok() && check_max_uses(50).is_ok());
        assert!(check_max_uses(0).is_err() && check_max_uses(51).is_err());
        assert!(check_invite_label("Mom's iPhone").is_ok());
        assert!(check_invite_label(&"a".repeat(61)).is_err());
        assert!(check_invite_label("a\nb").is_err());
        assert_eq!(check_invite_note("Welcome!\r\nTap Sign in.").unwrap(), "Welcome!\nTap Sign in.");
        assert!(check_invite_note(&"a".repeat(281)).is_err());
        assert!(check_invite_note("bell\u{7}").is_err());
    }

    #[test]
    fn visitor_trusts_x_forwarded_for_only_when_edge_verified() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "100.100.1.1, 203.0.113.9".parse().unwrap());
        assert_eq!(visitor(Some("127.0.0.1:4000".parse().unwrap()), &headers, true), "203.0.113.9");
        assert_eq!(visitor(Some("127.0.0.1:4000".parse().unwrap()), &headers, false), "127.0.0.1");
        assert_eq!(visitor(Some("192.0.2.4:4000".parse().unwrap()), &headers, true), "192.0.2.4");
        assert_eq!(visitor(None, &headers, true), "203.0.113.9");
        assert_eq!(visitor(None, &headers, false), "");
    }

    #[test]
    fn a_door_sign_in_reads_ip_first_in_about_ten_words() {
        let mut headers = HeaderMap::new();
        headers.insert("x-castle-place", "S%C3%A3o%20Paulo%2C%20BR".parse().unwrap());
        assert_eq!(edge_place(&headers), "São Paulo, BR");
        headers.insert("x-castle-place", "Bad%0A%2".parse().unwrap());
        assert_eq!(edge_place(&headers), "Bad%2");
        assert_eq!(edge_place(&HeaderMap::new()), "");
        assert_eq!(
            signin_line("47.223.253.156", "Dallas, US", true, "owner", "Castle app, Android Chrome (public door)"),
            "47.223.253.156 Dallas, US · NEW IP · owner, Android app"
        );
        assert_eq!(signin_line("203.0.113.9", "", false, "sam", "iPhone Safari (public door)"), "203.0.113.9 · sam, iPhone Safari");
        assert!(signin_line("2607:fb91:2ef2:d1a0:9498:48ff:feb3:91fd", "Fort Worth, US", true, "owner", "Castle app, Windows Edge (public door)").split_whitespace().count() <= 11);
    }

    #[test]
    fn keys_are_read_newest_first_and_short_ones_ignored() {
        let text = format!("{}\nshort\n{}\n", "ab".repeat(32), "cd".repeat(40));
        let keys = parse_keys(&text);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0], vec![0xab; 32]);
    }

    #[test]
    fn base64url_reads_what_castle_writes() {
        for len in 0..10 {
            let bytes: Vec<u8> = (0..len as u8).map(|b| b.wrapping_mul(37)).collect();
            assert_eq!(from_b64url(&b64url_encode(&bytes)), Some(bytes));
        }
        assert_eq!(from_b64url("a+b"), None);
    }

    #[test]
    fn join_requests_are_told_once() {
        let (door, dir) = door_with(&[]);
        assert_eq!(door.first_heard(&["a".into(), "b".into()]), vec!["a".to_string(), "b".to_string()]);
        assert!(door.first_heard(&["a".into()]).is_empty());
        let _ = std::fs::remove_dir_all(dir);
    }
}

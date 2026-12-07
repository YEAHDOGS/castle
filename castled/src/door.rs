//! The public door: how a member reaches this box from a phone's browser with nothing installed.
//!
//! The box stays closed to the internet but for this one listener, published by Tailscale
//! Funnel (`tailscale funnel --bg --https=8443 http://127.0.0.1:8788`). It is a router of its
//! own, built here, not a filter on the full one: it offers a member page and the few calls
//! that page makes (list, look at, download and upload in Shared), and nothing else. The box
//! terminal and screen, updates, people admin, the computer's drives, the box token and every
//! other section do not exist on it. Neither the Owner nor an admin signs in here.
//!
//! Signing in happens at c.dogs.red (accounts/ in this repo). An approved member's browser
//! arrives at `/enter?t=<ticket>`: person, castle, nonce, a 60-second expiry, signed
//! HMAC-SHA256 with this box's secret (the file named by CASTLE_DOOR_KEY, one hex secret per
//! line, newest first, so the secret can rotate). The box checks the signature, refuses a used
//! nonce or an old ticket, and lets in only a person it approved itself (`door.json`), then
//! starts an ordinary session (sessions.rs) as a `__Host-` cookie: HttpOnly, Secure,
//! SameSite=Strict. So a compromised Cloudflare account could mint tickets, but only for
//! people this box already let in, and never for an admin.
//!
//! The same secret signs the box's own calls to c.dogs.red: join requests (each new one goes
//! to the Global log, so the Owner's app shows it at once), approving and denying them, and
//! the invites the Owner makes in the app.

use std::{
    collections::{BTreeMap, HashMap},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{ConnectInfo, DefaultBodyLimit, Query, Request, State},
    http::{HeaderMap, HeaderValue, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post, put},
};
use serde::{Deserialize, Serialize};
use sha2::Digest;
use subtle::ConstantTimeEq;

use crate::{ApiError, ApiResult, Caller, SHARED_DIR, Shared, people};

/// Where the door listens unless CASTLE_DOOR_BIND says otherwise. Funnel forwards to it.
pub const DEFAULT_BIND: &str = "127.0.0.1:8788";
pub const DEFAULT_CLOUD: &str = "https://c.dogs.red";
const KEY_FILE: &str = "door.key";
const MEMBERS_FILE: &str = "door.json";
const COOKIE: &str = "__Host-castle";
/// Sent by the member page on every call that changes something. A page on another site
/// cannot send it without asking first, and the door never says yes, so no other site can
/// make a signed-in browser upload.
const CSRF_HEADER: &str = "x-castle-door";
const TICKET_LABEL: &str = "castle-ticket\n";
const BOX_LABEL: &str = "castle-box\n";
/// A ticket lives 60 seconds; this much clock difference between Cloudflare and the box is
/// forgiven on top.
const TICKET_MAX_AHEAD: u64 = 120;
const MIN_KEY_BYTES: usize = 32;
const MAX_TICKET_CHARS: usize = 2048;
const MAX_NONCES: usize = 10_000;
/// Calls per address per minute, and for everyone together.
const PER_ADDRESS: u32 = 600;
const ENTER_PER_ADDRESS: u32 = 20;
const OVERALL: u32 = 6000;
const LIMIT_WINDOW: Duration = Duration::from_secs(60);
/// Small bodies everywhere but uploads.
const MAX_BODY: usize = 64 * 1024;
/// A call that is not a download or an upload is answered within this, or dropped.
const CALL_TIMEOUT: Duration = Duration::from_secs(60);
const CLOUD_TIMEOUT: Duration = Duration::from_secs(15);
/// How often the box asks c.dogs.red for new join requests.
pub const LOOK_EVERY: Duration = Duration::from_secs(20);
const MAX_SEEN: usize = 2000;
const GUEST: &str = "Guest";
const MAX_GUESTS: usize = 50;
/// Headers only Tailscale may set, and never through Funnel. A visitor who sends them has
/// them removed before anything (the access log included) reads the request.
const TAILNET_HEADERS: [&str; 4] = ["tailscale-user-login", "tailscale-user-name", "tailscale-user-profile-pic", "tailscale-headers-info"];
/// The calls the member page makes, all inside Shared.
const DOOR_CALLS: [&str; 5] = ["/list", "/stat", "/file", "/thumb", "/upload"];
const CONTENT_POLICY: &str = "default-src 'self'; script-src 'self'; style-src 'self'; img-src 'self' blob: data:; media-src 'self' blob:; connect-src 'self'; object-src 'none'; base-uri 'none'; form-action 'none'; frame-ancestors 'none'";

const PAGE_HTML: &str = include_str!("door/index.html");
const PAGE_JS: &str = include_str!("door/door.js");
const PAGE_CSS: &str = include_str!("door/door.css");

/// What a box with a public door was started with.
pub struct Config {
    /// The castle's address name at c.dogs.red.
    pub name: String,
    /// This door's own public address, as browsers see it (https://<box>.ts.net:8443).
    pub origin: String,
    pub bind: SocketAddr,
    pub cloud: String,
    /// Secrets, newest first.
    pub keys: Vec<Vec<u8>>,
}

impl Config {
    /// The door's settings from the environment: CASTLE_DOOR_NAME and CASTLE_DOOR_URL turn it
    /// on; the secret is CASTLE_DOOR_KEY, or `door.key` in the state folder. Ok(None): no door.
    pub fn from_env(state_dir: Option<&Path>) -> Result<Option<Self>, String> {
        let Ok(name) = std::env::var("CASTLE_DOOR_NAME") else { return Ok(None) };
        let origin = std::env::var("CASTLE_DOOR_URL").map_err(|_| "CASTLE_DOOR_NAME is set without CASTLE_DOOR_URL, the door's public address".to_string())?;
        let origin = origin.trim_end_matches('/').to_string();
        if !origin.starts_with("https://") || origin[8..].contains('/') {
            return Err("CASTLE_DOOR_URL must be https://<name>[:port] with nothing after it".into());
        }
        let bind = std::env::var("CASTLE_DOOR_BIND").unwrap_or_else(|_| DEFAULT_BIND.into());
        let bind: SocketAddr = bind.parse().map_err(|_| format!("bad CASTLE_DOOR_BIND: {bind}"))?;
        if !bind.ip().is_loopback() {
            return Err("the door listens on this computer only (127.0.0.1); Funnel publishes it".into());
        }
        let key_file = match std::env::var("CASTLE_DOOR_KEY") {
            Ok(path) => PathBuf::from(path),
            Err(_) => state_dir.ok_or("the door needs CASTLE_DOOR_KEY or CASTLE_STATE_DIR for its secret")?.join(KEY_FILE),
        };
        let text = std::fs::read_to_string(&key_file).map_err(|e| format!("the door's secret could not be read from {}: {e}", key_file.display()))?;
        let keys = parse_keys(&text);
        if keys.is_empty() {
            return Err(format!("{} holds no secret of 64 hex characters", key_file.display()));
        }
        let cloud = std::env::var("CASTLE_DOOR_CLOUD").unwrap_or_else(|_| DEFAULT_CLOUD.into()).trim_end_matches('/').to_string();
        Ok(Some(Self { name: name.trim().to_ascii_lowercase(), origin, bind, cloud, keys }))
    }

    /// The Host header browsers send to the door.
    fn host(&self) -> &str {
        &self.origin["https://".len()..]
    }
}

/// One secret per line, hex, at least 256 bits; anything else on a line is ignored.
fn parse_keys(text: &str) -> Vec<Vec<u8>> {
    text.lines().filter_map(|line| from_hex(line.trim())).filter(|key| key.len() >= MIN_KEY_BYTES).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    if text.is_empty() || text.len() % 2 != 0 {
        return None;
    }
    (0..text.len()).step_by(2).map(|i| u8::from_str_radix(text.get(i..i + 2)?, 16).ok()).collect()
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// base64url without padding (RFC 4648 section 5), as c.dogs.red writes it.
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

fn random_hex(bytes: usize) -> String {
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
}

/// Who this box let in through the door: c.dogs.red person id -> person id on this box. And
/// which join requests the Owner was already told about.
#[derive(Default, Serialize, Deserialize)]
struct Kept {
    #[serde(default)]
    members: BTreeMap<String, String>,
    #[serde(default)]
    seen: Vec<String>,
}

pub struct Door {
    pub config: Config,
    file: PathBuf,
    kept: Mutex<Kept>,
    /// Ticket nonces already used, with when they stop mattering.
    nonces: Mutex<HashMap<String, u64>>,
    /// Calls counted per address (and "" for everyone) in the current minute.
    counts: Mutex<(Instant, HashMap<String, u32>)>,
    http: reqwest::Client,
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
}

impl Door {
    pub fn open(config: Config, meta: &Path) -> Self {
        let file = meta.join(MEMBERS_FILE);
        let kept = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let http = reqwest::Client::builder().timeout(CLOUD_TIMEOUT).https_only(!config.cloud.starts_with("http://127.0.0.1")).build().unwrap_or_default();
        Self { config, file, kept: Mutex::new(kept), nonces: Mutex::new(HashMap::new()), counts: Mutex::new((Instant::now(), HashMap::new())), http }
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(kept).map_err(|_| "the door's list could not be written".to_string())?;
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, raw).and_then(|_| std::fs::rename(&tmp, &self.file)).map_err(|_| "the door's list could not be written".to_string())
    }

    /// The person on this box that a c.dogs.red person is, if this box let them in.
    pub fn member(&self, cloud_person: &str) -> Option<String> {
        self.kept.lock().ok()?.members.get(cloud_person).cloned()
    }

    fn remember(&self, cloud_person: &str, local: Option<&str>) -> Result<(), String> {
        let mut kept = self.kept.lock().map_err(|_| "the door's list is busy".to_string())?;
        match local {
            Some(id) => kept.members.insert(cloud_person.to_string(), id.to_string()),
            None => kept.members.remove(cloud_person),
        };
        self.save(&kept)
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

    /// Checks a ticket from c.dogs.red. Ok((cloud person, name, person on this box)).
    pub fn check_ticket(&self, ticket: &str) -> Result<(String, String, String), Refused> {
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
        let local = self.member(&t.p).ok_or(Refused::NotMember)?;
        Ok((t.p, t.n, local))
    }

    /// Counts a call from `address`; false when it is over the limit, or everyone is.
    fn allow(&self, address: &str, limit: u32) -> bool {
        let Ok(mut counts) = self.counts.lock() else { return false };
        if counts.0.elapsed() >= LIMIT_WINDOW {
            *counts = (Instant::now(), HashMap::new());
        }
        let all = counts.1.entry(String::new()).or_insert(0);
        *all += 1;
        if *all > OVERALL {
            return false;
        }
        let mine = counts.1.entry(address.to_string()).or_insert(0);
        *mine += 1;
        *mine <= limit
    }

    /// A call to c.dogs.red, signed with the newest secret (accounts/lib/box.js, boxCaller).
    async fn cloud(&self, method: Method, path: &str, body: Option<serde_json::Value>) -> Result<serde_json::Value, String> {
        let raw = body.map(|b| b.to_string()).unwrap_or_default();
        let time = now_secs().to_string();
        let body_hash = hex(&sha2::Sha256::digest(raw.as_bytes()));
        let signed = format!("{BOX_LABEL}{}\n{time}\n{method}\n{path}\n{body_hash}", self.config.name);
        let sig = hex(&crate::bucket::hmac(&self.config.keys[0], signed.as_bytes()));
        let mut req = self
            .http
            .request(method.clone(), format!("{}{path}", self.config.cloud))
            .header("X-Castle-Name", &self.config.name)
            .header("X-Castle-Time", time)
            .header("X-Castle-Sig", sig);
        if method != Method::GET {
            req = req.header(header::CONTENT_TYPE, "application/json").body(raw);
        }
        let res = req.send().await.map_err(|_| "c.dogs.red could not be reached".to_string())?;
        let status = res.status();
        let answer: serde_json::Value = res.json().await.map_err(|_| "c.dogs.red gave an answer the box could not read".to_string())?;
        if !status.is_success() {
            return Err(answer.get("error").and_then(|e| e.as_str()).map(|e| format!("c.dogs.red said: {e}")).unwrap_or_else(|| format!("c.dogs.red said {status}")));
        }
        Ok(answer)
    }
}

// ---------------------------------------------------------------------------------------
// The Owner's calls, on the private door (admins only: none of these is a member call)
// ---------------------------------------------------------------------------------------

fn door_of(st: &Shared) -> ApiResult<Arc<Door>> {
    st.door.clone().ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "this box has no public door: set CASTLE_DOOR_NAME and CASTLE_DOOR_URL".into()))
}

fn owner_only(who: &crate::Who) -> ApiResult<()> {
    if who.admin { Ok(()) } else { Err(ApiError(StatusCode::FORBIDDEN, crate::ADMINS_ONLY.into())) }
}

fn cloud_error(msg: String) -> ApiError {
    ApiError(StatusCode::BAD_GATEWAY, msg)
}

/// `GET /door`: whether the door is on, its addresses, the join requests and the invites.
pub async fn status(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let Some(door) = st.door.clone() else { return Ok(Json(serde_json::json!({ "on": false }))) };
    let (requests, invites) = tokio::join!(door.cloud(Method::GET, "/api/door/box/requests", None), door.cloud(Method::GET, "/api/door/box/invites", None));
    let mut requests = requests.map_err(cloud_error)?;
    if let Some(list) = requests.get_mut("requests").and_then(|r| r.as_array_mut()) {
        for item in list.iter_mut() {
            let local = item.get("person").and_then(|p| p.as_str()).and_then(|p| door.member(p));
            item["local"] = serde_json::json!(local);
        }
    }
    let invites = invites.map_err(cloud_error)?;
    Ok(Json(serde_json::json!({
        "on": true,
        "name": door.config.name,
        "address": format!("{}/{}", door.config.cloud, door.config.name),
        "door": door.config.origin,
        "requests": requests.get("requests").cloned().unwrap_or_default(),
        "invites": invites.get("invites").cloned().unwrap_or_default(),
    })))
}

#[derive(Deserialize)]
pub struct InviteBody {
    /// Seconds the link works for; none: it never expires.
    #[serde(default, rename = "expiresIn")]
    expires_in: Option<u64>,
    /// How many people may use it; none: no cap.
    #[serde(default, rename = "maxUses")]
    max_uses: Option<u32>,
}

/// `POST /door/invites`: a new invite link. Its key is in this answer and nowhere else.
pub async fn invite(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<InviteBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let made = door.cloud(Method::POST, "/api/door/box/invites", Some(serde_json::json!({ "expiresIn": b.expires_in, "maxUses": b.max_uses }))).await.map_err(cloud_error)?;
    st.global.note("door.invite", &format!("an invite link was made by {}", who.person));
    Ok(Json(made))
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
    st.global.note("door.invite", &format!("an invite link was taken back by {}", who.person));
    Ok(Json(serde_json::json!({ "ok": true })))
}

#[derive(Deserialize)]
pub struct DecideBody {
    /// The c.dogs.red person id from the request.
    person: String,
    approve: bool,
}

/// `POST /door/decide`: Approve makes them a member of this box (a person with no password
/// anyone knows, who signs in only through the door) and tells c.dogs.red. Deny refuses the
/// request, or ends a member's way in: their devices are signed out, their files stay.
pub async fn decide(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<DecideBody>) -> ApiResult<Json<serde_json::Value>> {
    owner_only(&who)?;
    let door = door_of(&st)?;
    let listed = door.cloud(Method::GET, "/api/door/box/requests", None).await.map_err(cloud_error)?;
    let request = listed
        .get("requests")
        .and_then(|r| r.as_array())
        .and_then(|list| list.iter().find(|r| r.get("person").and_then(|p| p.as_str()) == Some(b.person.as_str())))
        .cloned()
        .ok_or_else(ApiError::not_found)?;
    let name = request.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string();
    let mut local = door.member(&b.person);
    if b.approve && local.is_none() {
        let st2 = st.clone();
        let made = tokio::task::spawn_blocking(move || add_member(&st2, &name)).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
        let id = made.map_err(|e| ApiError(StatusCode::CONFLICT, e))?;
        door.remember(&b.person, Some(&id)).map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
        crate::homes_changed(&st);
        local = Some(id);
    }
    door.cloud(Method::POST, "/api/door/box/decide", Some(serde_json::json!({ "person": b.person, "approve": b.approve }))).await.map_err(cloud_error)?;
    let shown = local.clone().unwrap_or_else(|| "someone".into());
    if b.approve {
        st.global.note("door.approved", &format!("{shown} may come in through the public door (approved by {})", who.person));
    } else {
        if let Some(id) = &local {
            let ended = st.sessions.end_person(id).unwrap_or_default();
            for session in ended {
                st.end_links_of(&session);
            }
            let _ = door.remember(&b.person, None);
        }
        st.global.note("door.denied", &format!("a request to join was refused for {shown} (by {})", who.person));
    }
    Ok(Json(serde_json::json!({ "ok": true, "person": local })))
}

/// Makes a member for someone let in through the door: their name if it is free and plain,
/// else Guest, Guest 2, ... Their password is random and never shown: they sign in by ticket.
fn add_member(st: &crate::AppState, name: &str) -> Result<String, String> {
    let first_word = name.split_whitespace().next().unwrap_or("").to_string();
    let mut tries: Vec<String> = [name.to_string(), first_word].into_iter().filter(|n| !n.trim().is_empty()).collect();
    tries.push(GUEST.to_string());
    tries.extend((2..=MAX_GUESTS).map(|n| format!("{GUEST} {n}")));
    let password = random_hex(32);
    let person = tries.iter().find_map(|n| st.people.add(n, &password, people::MEMBER).ok()).ok_or("no free name was left for the new member")?;
    std::fs::create_dir_all(st.root.join(crate::PEOPLE_DIR).join(&person.id)).map_err(|_| "their folder could not be made".to_string())?;
    crate::homes::ensure(&person.id, &crate::people_drives(st));
    if let Some(layout) = &st.layout {
        for (path, why) in layout.provision_person(&person.id).problems {
            eprintln!("[castled] storage layout: {} {why}", path.display());
        }
    }
    Ok(person.id)
}

/// Asks c.dogs.red for join requests every LOOK_EVERY; each new one goes to the Global log
/// (and so to every admin's app watching the box, which offers Approve and Deny).
pub async fn watch_requests(st: Shared) {
    let Some(door) = st.door.clone() else { return };
    let mut every = tokio::time::interval(LOOK_EVERY);
    let mut said_down = false;
    loop {
        every.tick().await;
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
        let pending: Vec<(String, String)> = listed
            .get("requests")
            .and_then(|r| r.as_array())
            .map(|list| {
                list.iter()
                    .filter(|r| r.get("status").and_then(|s| s.as_str()) == Some("pending"))
                    .filter_map(|r| Some((r.get("person")?.as_str()?.to_string(), r.get("name").and_then(|n| n.as_str()).unwrap_or("").to_string())))
                    .collect()
            })
            .unwrap_or_default();
        let ids: Vec<String> = pending.iter().map(|(id, _)| id.clone()).collect();
        for fresh in door.first_heard(&ids) {
            let name = pending.iter().find(|(id, _)| *id == fresh).map(|(_, n)| n.as_str()).filter(|n| !n.is_empty()).unwrap_or("Someone");
            st.global.note("door.join-request", &format!("New member wishes to join: {}", name.chars().filter(|c| !c.is_control()).take(60).collect::<String>()));
        }
    }
}

// ---------------------------------------------------------------------------------------
// The public listener
// ---------------------------------------------------------------------------------------

/// The visitor's address. Through Funnel the peer is always this computer, and tailscaled
/// adds the visitor's public address as the last X-Forwarded-For hop.
fn visitor(peer: Option<SocketAddr>, headers: &HeaderMap) -> String {
    let Some(peer) = peer else { return String::new() };
    if !peer.ip().is_loopback() {
        return peer.ip().to_string();
    }
    headers
        .get("x-forwarded-for")
        .and_then(|v| v.to_str().ok())
        .and_then(|v| v.rsplit(',').next())
        .and_then(|v| v.trim().parse::<IpAddr>().ok())
        .map(|ip| ip.to_string())
        .unwrap_or_else(|| peer.ip().to_string())
}

fn refuse(status: StatusCode, msg: &str) -> Response {
    ApiError(status, msg.into()).into_response()
}

/// Every request: the right name, the rate limit, Tailscale's own headers removed, and the
/// headers that keep pages and answers private.
async fn guard(State(st): State<Shared>, mut req: Request, next: Next) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    for name in TAILNET_HEADERS {
        req.headers_mut().remove(name);
    }
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("");
    let bare = door.config.host().split(':').next().unwrap_or("");
    if !host.eq_ignore_ascii_case(door.config.host()) && !host.eq_ignore_ascii_case(bare) {
        return refuse(StatusCode::MISDIRECTED_REQUEST, "wrong address");
    }
    let peer = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0);
    let from = visitor(peer, req.headers());
    let limit = if req.uri().path() == "/enter" { ENTER_PER_ADDRESS } else { PER_ADDRESS };
    if !door.allow(&from, limit) {
        return refuse(StatusCode::TOO_MANY_REQUESTS, "too many calls: wait a minute");
    }
    let streamed = req.uri().path().starts_with("/api/v1/file") || req.uri().path().starts_with("/api/v1/upload");
    let mut res = if streamed {
        next.run(req).await
    } else {
        match tokio::time::timeout(CALL_TIMEOUT, next.run(req)).await {
            Ok(res) => res,
            Err(_) => refuse(StatusCode::GATEWAY_TIMEOUT, "the box took too long"),
        }
    };
    let h = res.headers_mut();
    h.insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static(CONTENT_POLICY));
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::X_FRAME_OPTIONS, HeaderValue::from_static("DENY"));
    h.insert("x-robots-tag", HeaderValue::from_static("noindex, nofollow"));
    h.insert(header::STRICT_TRANSPORT_SECURITY, HeaderValue::from_static("max-age=31536000"));
    if !h.contains_key(header::CACHE_CONTROL) {
        h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    }
    res
}

fn session_cookie(headers: &HeaderMap) -> Option<String> {
    headers
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .find_map(|part| part.trim().strip_prefix(&format!("{COOKIE}=")).map(str::to_string))
}

/// Whether a call's path stays inside Shared: the member page asks for nothing else.
fn in_shared(id: &str) -> bool {
    id == SHARED_DIR || id.strip_prefix(SHARED_DIR).is_some_and(|rest| rest.starts_with('/'))
}

#[derive(Deserialize)]
struct Where {
    #[serde(default)]
    path: Option<String>,
    #[serde(default)]
    parent: Option<String>,
}

/// The member calls: a session cookie of a member (never an admin), a call the page makes,
/// inside Shared, and the page's own header on anything that changes something.
async fn member(State(st): State<Shared>, mut req: Request, next: Next) -> Response {
    let path = req.uri().path().trim_start_matches("/api/v1").to_string();
    if !DOOR_CALLS.contains(&path.as_str()) {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    if req.method() != Method::GET && req.headers().get(CSRF_HEADER).is_none() {
        return refuse(StatusCode::FORBIDDEN, "refused");
    }
    let Some(secret) = session_cookie(req.headers()) else { return refuse(StatusCode::UNAUTHORIZED, crate::SIGNED_OUT) };
    let Some((session, _, key)) = st.sessions.check(&secret) else { return refuse(StatusCode::UNAUTHORIZED, crate::SIGNED_OUT) };
    let caller = Caller::Session(session);
    let Some(who) = crate::who_of(&st, &caller, key, false) else { return refuse(StatusCode::UNAUTHORIZED, crate::SIGNED_OUT) };
    if who.admin || who.person == people::OWNER {
        return refuse(StatusCode::FORBIDDEN, "admins use the Castle app, not the public door");
    }
    let wanted: Where = Query::try_from_uri(req.uri()).map(|Query(w)| w).unwrap_or(Where { path: None, parent: None });
    let id = wanted.path.or(wanted.parent).unwrap_or_default();
    if !in_shared(&id) {
        return refuse(StatusCode::FORBIDDEN, "only Shared opens through the public door");
    }
    if let Some(note) = req.extensions().get::<crate::access::Note>() {
        let device = st.sessions.get(caller.session()).map(|s| s.device).unwrap_or_default();
        note.set("door", caller.session(), &device, &who.person, true);
    }
    req.extensions_mut().insert(caller);
    req.extensions_mut().insert(who);
    next.run(req).await
}

#[derive(Deserialize)]
struct EnterQuery {
    #[serde(default)]
    t: String,
}

/// `/enter?t=<ticket>`: the hand-off from c.dogs.red. A good ticket starts a session for
/// this browser and opens the member page.
async fn enter(State(st): State<Shared>, peer: Option<Extension<ConnectInfo<SocketAddr>>>, headers: HeaderMap, Query(q): Query<EnterQuery>) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let from = visitor(peer.map(|Extension(ConnectInfo(p))| p), &headers);
    let checked = door.check_ticket(&q.t);
    let (cloud, local) = match checked {
        Ok((cloud, _, local)) => (cloud, local),
        Err(why) => {
            st.global.note("door.refused", &format!("a ticket was refused ({why:?}) from {from}"));
            return (StatusCode::FORBIDDEN, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], expired_page(&door)).into_response();
        }
    };
    let device = headers.get(header::USER_AGENT).and_then(|v| v.to_str().ok()).map(device_name).unwrap_or_else(|| "A browser".into());
    let Ok(started) = st.sessions.start(&format!("{device} (public door)"), &local, None) else {
        return refuse(StatusCode::INTERNAL_SERVER_ERROR, "storage error");
    };
    st.global.note("door.signin", &format!("{local} came in through the public door on {device} from {from} ({})", &cloud[..cloud.len().min(6)]));
    let max_age = crate::sessions::IDLE.as_secs();
    let cookie = format!("{COOKIE}={}; Path=/; Max-Age={max_age}; HttpOnly; Secure; SameSite=Strict", started.secret);
    let mut res = Response::builder().status(StatusCode::SEE_OTHER).header(header::LOCATION, "/").body(Body::empty()).unwrap_or_default();
    if let Ok(value) = HeaderValue::from_str(&cookie) {
        res.headers_mut().insert(header::SET_COOKIE, value);
    }
    res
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

fn expired_page(door: &Door) -> String {
    let again = format!("{}/{}", door.config.cloud, door.config.name);
    PAGE_HTML.replace("<!--door-message-->", &format!("<section class=\"gone\"><h1>That link has expired</h1><p>Links into Castle last a minute. <a href=\"{again}\">Open Castle again</a>.</p></section>"))
}

/// `POST /signout`: ends this browser's session.
async fn sign_out(State(st): State<Shared>, headers: HeaderMap) -> Response {
    if headers.get(CSRF_HEADER).is_none() {
        return refuse(StatusCode::FORBIDDEN, "refused");
    }
    if let Some((session, _, _)) = session_cookie(&headers).and_then(|s| st.sessions.check(&s)) {
        let _ = st.sessions.end(&session);
        st.end_links_of(&session);
    }
    let mut res = StatusCode::NO_CONTENT.into_response();
    res.headers_mut().insert(header::SET_COOKIE, HeaderValue::from_static("__Host-castle=; Path=/; Max-Age=0; HttpOnly; Secure; SameSite=Strict"));
    res
}

/// `GET /me`: who is signed in on this browser, for the page's header.
async fn me(State(st): State<Shared>, headers: HeaderMap) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let person = session_cookie(&headers).and_then(|s| st.sessions.check(&s)).and_then(|(_, person, _)| st.people.get(&person));
    match person {
        Some(p) if !p.is_admin() => Json(serde_json::json!({ "name": p.name, "castle": door.config.name, "again": format!("{}/{}", door.config.cloud, door.config.name) })).into_response(),
        _ => (StatusCode::UNAUTHORIZED, Json(serde_json::json!({ "error": crate::SIGNED_OUT, "again": format!("{}/{}", door.config.cloud, door.config.name) }))).into_response(),
    }
}

fn asset(kind: &'static str, body: &'static str) -> Response {
    ([(header::CONTENT_TYPE, kind), (header::CACHE_CONTROL, "no-cache")], body).into_response()
}

/// The door's own router: the member page, the hand-off and the member calls, nothing else.
pub fn router(st: Shared) -> Router {
    let calls = Router::new()
        .route("/list", get(crate::list))
        .route("/stat", get(crate::stat))
        .route("/file", get(crate::file))
        .route("/thumb", get(crate::thumb_file))
        .route("/upload", put(crate::upload).layer(DefaultBodyLimit::disable()))
        .route_layer(middleware::from_fn_with_state(st.clone(), member));
    let access = middleware::from_fn_with_state(st.access.clone(), crate::access::watch);
    Router::new()
        .route("/", get(|| async { asset("text/html; charset=utf-8", PAGE_HTML) }))
        .route("/door.js", get(|| async { asset("text/javascript; charset=utf-8", PAGE_JS) }))
        .route("/door.css", get(|| async { asset("text/css; charset=utf-8", PAGE_CSS) }))
        .route("/enter", get(enter))
        .route("/me", get(me))
        .route("/signout", post(sign_out))
        .nest("/api/v1", calls)
        .fallback(|| async { refuse(StatusCode::NOT_FOUND, "not found") })
        .layer(DefaultBodyLimit::max(MAX_BODY))
        .layer(access)
        .layer(middleware::from_fn_with_state(st.clone(), guard))
        .with_state(st)
}

/// Listens on the door's address until the box stops.
pub async fn serve(st: Shared, stopping: tokio::sync::watch::Receiver<bool>) {
    let Some(door) = st.door.clone() else { return };
    let addr = door.config.bind;
    let listener = match tokio::net::TcpListener::bind(addr).await {
        Ok(l) => l,
        Err(e) => {
            eprintln!("[castled] the public door could not listen on {addr}: {e}");
            return;
        }
    };
    eprintln!("[castled] public door for {} on {addr}, published as {}", door.config.name, door.config.origin);
    let app = router(st).into_make_service_with_connect_info::<SocketAddr>();
    let mut stopping = stopping;
    let _ = axum::serve(listener, app)
        .with_graceful_shutdown(async move {
            let _ = stopping.wait_for(|s| *s).await;
        })
        .await;
}

#[cfg(test)]
mod tests {
    use super::*;

    fn b64url(bytes: &[u8]) -> String {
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

    fn door_with(members: &[(&str, &str)]) -> (Door, PathBuf) {
        let dir = std::env::temp_dir().join(format!("castle-door-{}", random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let config = Config { name: "home".into(), origin: "https://box.example.ts.net:8443".into(), bind: DEFAULT_BIND.parse().unwrap(), cloud: DEFAULT_CLOUD.into(), keys: vec![vec![7u8; 32]] };
        let door = Door::open(config, &dir);
        for (cloud, local) in members {
            door.remember(cloud, Some(local)).unwrap();
        }
        (door, dir)
    }

    fn ticket(key: &[u8], castle: &str, person: &str, nonce: &str, exp: u64) -> String {
        let payload = b64url(serde_json::json!({ "v": 1, "c": castle, "p": person, "n": "Sam", "nonce": nonce, "exp": exp }).to_string().as_bytes());
        let sig = b64url(&crate::bucket::hmac(key, format!("{TICKET_LABEL}{payload}").as_bytes()));
        format!("{payload}.{sig}")
    }

    #[test]
    fn a_good_ticket_lets_in_the_member_it_names_once() {
        let (door, _) = door_with(&[("cloud-sam", "sam")]);
        let t = ticket(&[7u8; 32], "home", "cloud-sam", "0123456789abcdef", now_secs() + 60);
        assert_eq!(door.check_ticket(&t).map(|(_, _, local)| local), Ok("sam".to_string()));
        assert_eq!(door.check_ticket(&t), Err(Refused::Used));
    }

    #[test]
    fn tickets_that_are_forged_old_or_for_others_are_refused() {
        let (door, _) = door_with(&[("cloud-sam", "sam")]);
        let exp = now_secs() + 60;
        assert_eq!(door.check_ticket(&ticket(&[8u8; 32], "home", "cloud-sam", "aaaaaaaaaaaaaaaa", exp)), Err(Refused::Signature));
        assert_eq!(door.check_ticket(&ticket(&[7u8; 32], "other", "cloud-sam", "bbbbbbbbbbbbbbbb", exp)), Err(Refused::OtherCastle));
        assert_eq!(door.check_ticket(&ticket(&[7u8; 32], "home", "cloud-sam", "cccccccccccccccc", now_secs() - 1)), Err(Refused::Expired));
        assert_eq!(door.check_ticket(&ticket(&[7u8; 32], "home", "cloud-sam", "dddddddddddddddd", now_secs() + 3600)), Err(Refused::Expired));
        assert_eq!(door.check_ticket(&ticket(&[7u8; 32], "home", "cloud-alex", "eeeeeeeeeeeeeeee", exp)), Err(Refused::NotMember));
        assert_eq!(door.check_ticket("no-dot"), Err(Refused::Malformed));
        assert_eq!(door.check_ticket(&format!("{}x", ticket(&[7u8; 32], "home", "cloud-sam", "ffffffffffffffff", exp))), Err(Refused::Signature));
    }

    #[test]
    fn the_signature_cannot_be_reused_as_a_box_call() {
        // A ticket signs "castle-ticket\n<payload>", a box call "castle-box\n...": the labels differ.
        assert_ne!(TICKET_LABEL, BOX_LABEL);
        assert!(!TICKET_LABEL.starts_with(BOX_LABEL) && !BOX_LABEL.starts_with(TICKET_LABEL));
    }

    #[test]
    fn only_shared_opens_through_the_door() {
        assert!(in_shared("Shared"));
        assert!(in_shared("Shared/Photos/a.jpg"));
        assert!(!in_shared(""));
        assert!(!in_shared("People/sam"));
        assert!(!in_shared("SharedX"));
        assert!(!in_shared("Spaces/x"));
    }

    #[test]
    fn the_visitor_is_the_last_hop_only_behind_this_computer() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "100.100.1.1, 203.0.113.9".parse().unwrap());
        assert_eq!(visitor(Some("127.0.0.1:4000".parse().unwrap()), &headers), "203.0.113.9");
        assert_eq!(visitor(Some("192.0.2.4:4000".parse().unwrap()), &headers), "192.0.2.4");
    }

    #[test]
    fn keys_are_read_newest_first_and_short_ones_ignored() {
        let text = format!("{}\nshort\n{}\n", "ab".repeat(32), "cd".repeat(40));
        let keys = parse_keys(&text);
        assert_eq!(keys.len(), 2);
        assert_eq!(keys[0], vec![0xab; 32]);
    }

    #[test]
    fn base64url_reads_what_c_dogs_red_writes() {
        for len in 0..10 {
            let bytes: Vec<u8> = (0..len as u8).map(|b| b.wrapping_mul(37)).collect();
            assert_eq!(from_b64url(&b64url(&bytes)), Some(bytes));
        }
        assert_eq!(from_b64url("a+b"), None);
    }

    #[test]
    fn join_requests_are_told_once() {
        let (door, _) = door_with(&[]);
        assert_eq!(door.first_heard(&["a".into(), "b".into()]), vec!["a".to_string(), "b".to_string()]);
        assert!(door.first_heard(&["a".into()]).is_empty());
    }
}

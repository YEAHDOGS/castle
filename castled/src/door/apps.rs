//! Apps behind the door: `https://castle.dogs.red/<castle>/apps/<app>/...` reaches a
//! program on this computer (Money24, say, on 127.0.0.1:8025) as the person signed in at the
//! door, and nobody else.
//!
//! The registry is a file an admin of the box writes by hand, never the cloud: CASTLE_APPS, or
//! `apps.json` in the state folder.
//!
//! ```json
//! { "money24": { "title": "Money24", "upstream": "http://127.0.0.1:8025", "sensitive": true, "ownerOnly": true } }
//! ```
//!
//! The Owner opens every app, granted or not. An app marked `ownerOnly` opens for the Owner
//! and nobody else, whatever their grants say (Money24, 2026-12-10).
//!
//! An id is `[a-z0-9-]{1,32}`. Use `"upstream":"static"` for an administrator-installed,
//! read-only site in `/opt/castle/archives/<id>/`. Other upstreams must point to a loopback
//! address and port over HTTP, so the door never forwards off this computer. A bad entry
//! is left out and said in `GET /door/apps`. The file is read again when it changes.
//!
//! What the door does with a call under `/<castle>/apps/<app>/`:
//! - it needs a door session (cookie or bearer) of the Owner, or whose grants hold `app:<id>`:
//!   nobody else has that until an admin gives it, and nobody else ever has an owner-only app;
//! - a cookie session's call that is not GET or HEAD must carry an `Origin` equal to
//!   `https://castle.dogs.red` (an app cannot send the door's CSRF header);
//! - for an app marked `sensitive`, the door session must be younger than 12 hours AND the
//!   device must have been approved by an admin signed in at home (not for the Owner, who
//!   would only be asking themselves): until then the visitor sees
//!   a page that waits, and the admin sees "New device wants to open <app>: <person>, <device>,
//!   <address>" in the Global log and the alert stream. An approval lasts as long as that
//!   session, and an admin can end it any time (`POST /door/apps/decide`). So a ticket, all the
//!   cloud can make, never opens a sensitive app by itself;
//! - it forwards the call to the upstream with the **path unchanged** (`/<castle>/apps/<id>/...`,
//!   the app is built to live under `/<castle>/apps/<id>/`), streaming the body both ways
//!   (server-sent events included), after removing Castle's cookies, `Authorization`, the CSRF
//!   header, hop-by-hop headers and every `X-Forwarded-*`, `Forwarded`, `X-Real-IP`, `CF-*`
//!   and `X-Castle-*` the visitor sent, then adding `X-Castle-Person` (their id on this box),
//!   `X-Castle-Person-Name` (their name, percent-encoded past plain ASCII), `X-Forwarded-Host`
//!   (`castle.dogs.red`), `X-Forwarded-Proto: https` and `X-Forwarded-For` (the visitor);
//! - a `Set-Cookie` from the app passes only with a `Path` under `/<castle>/apps/<id>/` (one
//!   with none is given that), never a `Domain`, and always `Secure` and `HttpOnly`; a cookie
//!   named like Castle's own, or `__Host-`, never passes;
//! - the door's own security headers stay on the answer; the app's
//!   `Content-Security-Policy` is kept when it sends one, else the door's applies.
//!
//! WebSocket upgrades are not carried: answering one needs hyper's upgrade type by name, and
//! hyper is not one of castled's own dependencies (only axum's). An upgrade request is
//! refused with 501 rather than passed on half-done.

use std::collections::HashSet;
use std::net::SocketAddr;
use std::path::PathBuf;
use std::sync::{
    Arc, Mutex,
    atomic::{AtomicBool, Ordering},
};
use std::time::{Duration, SystemTime};

use axum::{
    Extension, Json,
    body::Body,
    extract::{Path as UrlPath, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use serde::{Deserialize, Serialize};

use super::{COOKIE, CSRF_HEADER, Door, EdgeVisitor, MAX_DOOR_UPLOAD, door_caller, refuse};
use crate::{Caller, Shared, Who};

pub const FILE: &str = "apps.json";
const MAX_ID_CHARS: usize = 32;
const MAX_TITLE_CHARS: usize = 60;
/// Most devices waiting at once; the oldest goes first past it.
const MAX_WAITING: usize = 200;
/// The largest request body passed to an app (Cloudflare's 100 MB request cap).
const MAX_APP_BODY: u64 = MAX_DOOR_UPLOAD;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(5);
/// Hop-by-hop headers (RFC 9110 section 7.6.1), never passed either way.
const HOP_BY_HOP: [&str; 9] = ["connection", "keep-alive", "proxy-connection", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade"];

#[derive(Clone, Debug, PartialEq, Serialize)]
pub struct App {
    pub id: String,
    pub title: String,
    /// A loopback HTTP origin, or "static" for a read-only archive.
    pub upstream: String,
    pub sensitive: bool,
    /// Opens for the Owner only.
    pub owner_only: bool,
}

impl App {
    /// Whether `who` may open this app: the Owner always; anyone else only when it is not
    /// owner-only and their grants name it.
    pub(crate) fn opens_for(&self, who: &Who) -> bool {
        if who.person == crate::people::OWNER {
            return true;
        }
        !self.owner_only && who.grants.as_ref().is_some_and(|g| g.has_app(&format!("app:{}", self.id)))
    }

    /// Whether `who` needs this device approved by an admin before the app opens: anyone but
    /// the Owner, for a sensitive app. The Owner is the only one who could approve, so asking
    /// them would only lock them out (2026-12-10); a fresh session is still required.
    pub(crate) fn needs_device_ok(&self, who: &Who) -> bool {
        self.sensitive && who.person != crate::people::OWNER
    }
}

#[derive(Deserialize)]
struct Entry {
    #[serde(default)]
    title: String,
    #[serde(default)]
    upstream: String,
    #[serde(default)]
    sensitive: bool,
    #[serde(default, rename = "ownerOnly")]
    owner_only: bool,
}

/// `[a-z0-9-]{1,32}`.
pub fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID_CHARS && id.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || b == b'-')
}

/// An upstream on this computer: `http://127.0.0.1:8025`, `http://[::1]:8025`. None for
/// anything else: another address, a name, a path, user info, https.
pub fn loopback_upstream(raw: &str) -> Option<String> {
    let rest = raw.trim().strip_prefix("http://")?;
    let rest = rest.strip_suffix('/').unwrap_or(rest);
    let addr: SocketAddr = rest.parse().ok()?;
    (addr.ip().is_loopback() && addr.port() != 0).then(|| format!("http://{addr}"))
}

/// The registry's apps, and what was wrong with the entries left out.
pub fn parse(text: &str) -> (Vec<App>, Vec<String>) {
    let mut problems = Vec::new();
    let entries: serde_json::Map<String, serde_json::Value> = match serde_json::from_str(text) {
        Ok(serde_json::Value::Object(map)) => map,
        _ => return (Vec::new(), vec!["the apps file is not a JSON object of apps".into()]),
    };
    let mut apps = Vec::new();
    for (id, value) in entries {
        if !valid_id(&id) {
            problems.push(format!("{:?} is not an app id (a-z, 0-9 and -, at most 32)", id.chars().take(40).collect::<String>()));
            continue;
        }
        let Ok(entry) = serde_json::from_value::<Entry>(value) else {
            problems.push(format!("{id}: not an app entry"));
            continue;
        };
        let upstream = if entry.upstream == "static" {
            entry.upstream
        } else if let Some(origin) = loopback_upstream(&entry.upstream) {
            origin
        } else {
            problems.push(format!("{id}: its upstream must be static or a loopback address such as http://127.0.0.1:8025"));
            continue;
        };
        let title: String = entry.title.chars().filter(|c| !c.is_control()).take(MAX_TITLE_CHARS).collect();
        let title = if title.trim().is_empty() { id.clone() } else { title.trim().to_string() };
        apps.push(App { id, title, upstream, sensitive: entry.sensitive, owner_only: entry.owner_only });
    }
    (apps, problems)
}

/// The registry file, read again whenever it changes.
pub struct Registry {
    file: Option<PathBuf>,
    cache: Mutex<Cached>,
}

#[derive(Default)]
struct Cached {
    stamp: Option<(SystemTime, u64)>,
    apps: Vec<App>,
    problems: Vec<String>,
}

impl Registry {
    pub fn new(file: Option<PathBuf>) -> Self {
        Self { file, cache: Mutex::new(Cached::default()) }
    }

    /// The apps, and what was wrong with the file.
    pub fn read(&self) -> (Vec<App>, Vec<String>) {
        let Some(file) = &self.file else { return (Vec::new(), Vec::new()) };
        let stamp = std::fs::metadata(file).ok().map(|m| (m.modified().unwrap_or(SystemTime::UNIX_EPOCH), m.len()));
        let Ok(mut cache) = self.cache.lock() else { return (Vec::new(), Vec::new()) };
        if cache.stamp != stamp || stamp.is_none() {
            let (apps, problems) = match std::fs::read_to_string(file) {
                Ok(text) => parse(&text),
                Err(_) => (Vec::new(), Vec::new()),
            };
            *cache = Cached { stamp, apps, problems };
        }
        (cache.apps.clone(), cache.problems.clone())
    }

    pub fn list(&self) -> Vec<App> {
        self.read().0
    }

    pub fn get(&self, id: &str) -> Option<App> {
        self.list().into_iter().find(|a| a.id == id)
    }
}

/// The client that talks to the apps: no proxy from the environment, no redirects followed
/// (the browser gets them), no overall timeout (an app may stream for hours).
pub fn client() -> reqwest::Client {
    reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(CONNECT_TIMEOUT).build().unwrap_or_default()
}

// ---------------------------------------------------------------------------------------
// Devices approved for a sensitive app
// ---------------------------------------------------------------------------------------

/// One door session an admin let open one sensitive app. Kept in door.json until the session
/// ends.
#[derive(Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Approved {
    pub session: String,
    pub app: String,
    pub person: String,
    pub device: String,
    pub by: String,
    pub at: u64,
}

#[derive(Clone, Debug, Serialize)]
pub struct Waiting {
    pub session: String,
    pub app: String,
    pub person: String,
    pub name: String,
    pub device: String,
    pub address: String,
    pub since: u64,
}

/// Devices waiting, and the ones an admin refused (for as long as the box runs).
#[derive(Default)]
pub struct Asks {
    waiting: Vec<Waiting>,
    refused: HashSet<(String, String)>,
}

#[derive(Debug, PartialEq)]
pub enum Device {
    Approved,
    Waiting,
    Refused,
}

impl Door {
    /// Whether the door session `session` may open the sensitive app `app` now.
    pub fn device(&self, st: &crate::AppState, session: &str, app: &str) -> Device {
        let approved = self.kept.lock().is_ok_and(|kept| kept.approved.iter().any(|a| a.session == session && a.app == app));
        if approved && st.sessions.alive_id(session) {
            return Device::Approved;
        }
        let refused = self.asks.lock().is_ok_and(|asks| asks.refused.contains(&(session.to_string(), app.to_string())));
        if refused { Device::Refused } else { Device::Waiting }
    }

    /// Approvals of sessions that have ended are dropped.
    pub fn prune_approved(&self, st: &crate::AppState) {
        let Ok(mut kept) = self.kept.lock() else { return };
        let before = kept.approved.len();
        kept.approved.retain(|a| st.sessions.alive_id(&a.session));
        if kept.approved.len() != before {
            let _ = self.save(&kept);
        }
        if let Ok(mut asks) = self.asks.lock() {
            asks.waiting.retain(|w| st.sessions.alive_id(&w.session));
            asks.refused.retain(|(s, _)| st.sessions.alive_id(s));
        }
    }
}

/// Puts a device on the waiting list once, and tells the admins (the Global log and the
/// alert stream, as for a join request).
fn ask(st: &crate::AppState, door: &Door, session: &str, app: &App, who: &Who, from: &str) {
    let device = st.sessions.get(session).map(|s| s.device).unwrap_or_default();
    let name = st.people.get(&who.person).map(|p| p.name).unwrap_or_else(|| who.person.clone());
    let Ok(mut asks) = door.asks.lock() else { return };
    if asks.waiting.iter().any(|w| w.session == session && w.app == app.id) {
        return;
    }
    if asks.waiting.len() >= MAX_WAITING {
        asks.waiting.remove(0);
    }
    asks.waiting.push(Waiting {
        session: session.to_string(),
        app: app.id.clone(),
        person: who.person.clone(),
        name: name.clone(),
        device: device.clone(),
        address: from.to_string(),
        since: super::now_secs(),
    });
    drop(asks);
    st.global.note("door.app-device", &format!("New device wants to open {}: {name}, {device}, {from}", app.title));
}

/// An admin's answer for one door session and one app.
pub fn decide(st: &crate::AppState, door: &Door, by: &str, session: &str, app: &str, approve: bool) -> Result<(), (StatusCode, String)> {
    let found = door.apps.get(app).ok_or((StatusCode::NOT_FOUND, "no such app behind the door".to_string()))?;
    let view = st.sessions.get(session).filter(|s| s.door).ok_or((StatusCode::NOT_FOUND, "that device is not signed in at the door".to_string()))?;
    let key = (session.to_string(), app.to_string());
    if let Ok(mut asks) = door.asks.lock() {
        asks.waiting.retain(|w| !(w.session == session && w.app == app));
        if approve {
            asks.refused.remove(&key);
        } else {
            asks.refused.insert(key);
        }
    }
    let mut kept = door.kept.lock().map_err(|_| (StatusCode::INTERNAL_SERVER_ERROR, "the door's list is busy".to_string()))?;
    kept.approved.retain(|a| !(a.session == session && a.app == app));
    if approve {
        kept.approved.push(Approved { session: session.into(), app: app.into(), person: view.person.clone(), device: view.device.clone(), by: by.into(), at: super::now_secs() });
    }
    door.save(&kept).map_err(|e| (StatusCode::INTERNAL_SERVER_ERROR, e))?;
    drop(kept);
    if approve {
        st.global.note("door.app-approved", &format!("{} on {} may open {} (approved by {by})", view.person, view.device, found.title));
    } else {
        st.global.note("door.app-refused", &format!("{} on {} may not open {} (by {by})", view.person, view.device, found.title));
    }
    Ok(())
}

/// `GET /door/apps`: the registry, who is granted each app, the devices waiting and the
/// devices approved.
pub fn status(st: &crate::AppState, door: &Door) -> serde_json::Value {
    door.prune_approved(st);
    let (apps, problems) = door.apps.read();
    let people = st.people.list();
    let listed: Vec<serde_json::Value> = apps
        .iter()
        .map(|app| {
            let grant = format!("app:{}", app.id);
            // The Owner has every app; anyone else only by grants an admin set, and never an
            // owner-only one.
            let granted: Vec<&str> = people
                .iter()
                .filter(|p| p.id == crate::people::OWNER || (!app.owner_only && st.grants.kept(&p.id).is_some_and(|g| g.has_app(&grant))))
                .map(|p| p.id.as_str())
                .collect();
            serde_json::json!({ "id": app.id, "title": app.title, "path": format!("/{}/apps/{}/", door.config.name, app.id), "upstream": app.upstream, "sensitive": app.sensitive, "ownerOnly": app.owner_only, "granted": granted })
        })
        .collect();
    let waiting = door.asks.lock().map(|a| a.waiting.clone()).unwrap_or_default();
    let approved = door.kept.lock().map(|k| k.approved.clone()).unwrap_or_default();
    serde_json::json!({ "apps": listed, "waiting": waiting, "approved": approved, "problems": problems })
}

/// The apps `who` is granted, for `/me`: `[{ id, title, path, sensitive, approved, url }]`.
/// `approved` is whether this session may open it now (a sensitive app: only a door session
/// an admin approved). An admin at home sees every app.
pub fn granted(st: &crate::AppState, who: &Who, session: &str) -> Vec<serde_json::Value> {
    let Some(door) = &st.door else { return Vec::new() };
    door.apps
        .list()
        .into_iter()
        .filter(|app| app.opens_for(who) || (who.admin && !who.door && !app.owner_only))
        .map(|app| {
            // A session that came in through the door is held to it; elsewhere (over Tailscale,
            // say) only the Owner opens a sensitive app (tailnet_proxy). `who.door` says only
            // that the door knows this person, not where this session came from.
            let by_door = st.sessions.get(session).is_some_and(|s| s.door);
            let approved = !app.sensitive
                || if by_door { st.sessions.fresh_for_sensitive(session) && (!app.needs_device_ok(who) || door.device(st, session, &app.id) == Device::Approved) } else { !app.needs_device_ok(who) };
            serde_json::json!({
                "id": app.id,
                "title": app.title,
                "path": format!("/{}/apps/{}/", door.config.name, app.id),
                "sensitive": app.sensitive,
                "ownerOnly": app.owner_only,
                "approved": approved,
                "url": format!("{}/{}/apps/{}/", door.config.cloud, door.config.name, app.id),
            })
        })
        .collect()
}

/// `GET /<castle>/api/v1/apps/<app>/approval` (door): whether this device may open the app
/// yet; the waiting page asks this.
pub async fn approval(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, UrlPath(app): UrlPath<String>) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let Some(found) = door.apps.get(&app).filter(|a| a.opens_for(&who)) else { return refuse(StatusCode::NOT_FOUND, "not found") };
    if found.sensitive && !st.sessions.fresh_for_sensitive(caller.session()) {
        return refuse(StatusCode::UNAUTHORIZED, "sign in again to open this app");
    }
    let state = if found.needs_device_ok(&who) { door.device(&st, caller.session(), &app) } else { Device::Approved };
    Json(serde_json::json!({ "app": app, "approved": state == Device::Approved, "refused": state == Device::Refused, "waiting": state == Device::Waiting })).into_response()
}

/// `/<castle>/apps/<app>` without its slash: the same address with it.
pub async fn bare(State(st): State<Shared>, UrlPath(app): UrlPath<String>, req: Request) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    if !valid_id(&app) {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    match HeaderValue::from_str(&format!("/{}/apps/{app}/{query}", door.config.name)) {
        Ok(to) => (StatusCode::PERMANENT_REDIRECT, [(header::LOCATION, to)]).into_response(),
        Err(_) => refuse(StatusCode::NOT_FOUND, "not found"),
    }
}

// ---------------------------------------------------------------------------------------
// Pages the visitor may see instead of the app
// ---------------------------------------------------------------------------------------

fn page(castle: &str, status: StatusCode, title: &str, body: &str, app: Option<&str>) -> Response {
    let base = format!("/{castle}");
    let script = if app.is_some() { format!("<script src=\"{base}/door-wait.js\" defer></script>") } else { String::new() };
    let data = app.map(|a| format!(" data-app=\"{}\"", super::page::escape(a))).unwrap_or_default();
    // Never a dead end: every page but the sign-in one (which has its own button) leads back.
    let back = if status == StatusCode::UNAUTHORIZED { String::new() } else { format!("<p><a class=\"btn\" href=\"{base}\">Back to Castle</a></p>") };
    let body = format!("{body}{back}");
    let html = format!(
        "<!doctype html><html lang=\"en\"><head><meta charset=\"utf-8\"><meta name=\"viewport\" content=\"width=device-width, initial-scale=1\"><meta name=\"robots\" content=\"noindex, nofollow\"><meta name=\"referrer\" content=\"no-referrer\"><title>{} · Castle</title><link rel=\"stylesheet\" href=\"{base}/door.css\">{script}</head><body data-base=\"{base}\"{data}><section class=\"gone\"><h1>{}</h1>{body}</section></body></html>",
        super::page::escape(title),
        super::page::escape(title),
    );
    (status, [(header::CONTENT_TYPE, "text/html; charset=utf-8")], html).into_response()
}

/// Signed out (or session too old for a sensitive app): a link to sign in at castle.dogs.red,
/// which comes back to the same address. A link, not a redirect, so a browser that does not
/// send the cookie can never loop.
fn signed_out(door: &Door, path_and_query: &str, reason: &str) -> Response {
    let again = format!("{}{}", door.config.cloud, path_and_query);
    let body = format!("<p>{}</p><p><a class=\"btn primary\" href=\"{}\">Sign in</a></p>", super::page::escape(reason), super::page::escape(&again));
    page(&door.config.name, StatusCode::UNAUTHORIZED, "Sign in", &body, None)
}

fn wants_page(method: &Method) -> bool {
    method == Method::GET || method == Method::HEAD
}

/// Whether a request asks to switch protocols (a WebSocket).
fn is_upgrade(headers: &HeaderMap) -> bool {
    headers.contains_key(header::UPGRADE)
        || headers.get_all(header::CONNECTION).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).any(|t| t.trim().eq_ignore_ascii_case("upgrade"))
}

/// Every call under `/<castle>/apps/<app>/`, after the door's guard.
pub async fn proxy(State(st): State<Shared>, req: Request) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let prefix = format!("/{}/apps/", door.config.name);
    let id = req.uri().path().strip_prefix(&prefix).and_then(|r| r.split('/').next()).unwrap_or("").to_string();
    let Some(app) = door.apps.get(&id).filter(|_| valid_id(&id)) else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let from = req.extensions().get::<EdgeVisitor>().map(|v| v.0.clone()).unwrap_or_default();
    let get = wants_page(req.method());
    // Signed by the device like any call (devices.rs): a browser's pages are signed for it by
    // the castle's own worker (accounts/lib/device-worker.js). A page asked for without that
    // (the worker is not there yet, or the session ended) gets the way back in, not an error.
    let pq = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
    let req = match super::devices::authenticated(&st, &door, req).await {
        Ok(req) => req,
        Err(refused) if !get || refused.headers().contains_key(super::devices::TIME_HEADER) => return refused,
        Err(_) => return signed_out(&door, &pq, &format!("Sign in to Castle to open {}.", app.title)),
    };
    let Some((caller, who, by_cookie)) = door_caller(&st, req.headers()) else {
        let pq = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
        return if get { signed_out(&door, &pq, &format!("Sign in to Castle to open {}.", app.title)) } else { refuse(StatusCode::UNAUTHORIZED, crate::SIGNED_OUT) };
    };
    if !app.opens_for(&who) {
        let body = if app.owner_only { format!("<p>{} is for the Owner of this castle only.</p>", super::page::escape(&app.title)) } else { format!("<p>The Owner has not opened {} for you.</p>", super::page::escape(&app.title)) };
        return if get { page(&door.config.name, StatusCode::FORBIDDEN, "Not opened for you", &body, None) } else { refuse(StatusCode::FORBIDDEN, crate::NOT_GRANTED) };
    }
    if by_cookie && !get {
        let origin = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok());
        if origin != Some(door.config.origin.as_str()) {
            return refuse(StatusCode::FORBIDDEN, "refused");
        }
    }
    if is_upgrade(req.headers()) {
        return refuse(StatusCode::NOT_IMPLEMENTED, "the door does not carry WebSockets");
    }
    if app.sensitive {
        if !st.sessions.fresh_for_sensitive(caller.session()) {
            let pq = req.uri().path_and_query().map(|p| p.as_str().to_string()).unwrap_or_default();
            return if get {
                signed_out(&door, &pq, &format!("Your session is more than 12 hours old. Sign in again to open {}.", app.title))
            } else {
                refuse(StatusCode::UNAUTHORIZED, "sign in again to open this app: sessions older than 12 hours cannot open sensitive apps")
            };
        }
        match if app.needs_device_ok(&who) { door.device(&st, caller.session(), &app.id) } else { Device::Approved } {
            Device::Approved => {}
            Device::Refused => {
                let body = format!("<p>An admin did not let this device open {}.</p>", super::page::escape(&app.title));
                return if get { page(&door.config.name, StatusCode::FORBIDDEN, "Not approved", &body, None) } else { refuse(StatusCode::FORBIDDEN, "this device was not approved") };
            }
            Device::Waiting => {
                ask(&st, &door, caller.session(), &app, &who, &from);
                let body = format!(
                    "<p id=\"wait-text\">This device needs an admin's approval to open {}. An admin of this castle has been asked; this page opens it as soon as they say yes.</p>",
                    super::page::escape(&app.title)
                );
                return if get { page(&door.config.name, StatusCode::FORBIDDEN, "Waiting for approval", &body, Some(&app.id)) } else { refuse(StatusCode::FORBIDDEN, "this device is waiting for an admin's approval") };
            }
        }
    }
    if let Some(note) = req.extensions().get::<crate::access::Note>() {
        let device = st.sessions.get(caller.session()).map(|s| s.device).unwrap_or_default();
        note.set("door", caller.session(), &device, &who.person, true);
    }
    let name = st.people.get(&who.person).map(|p| p.name).unwrap_or_default();
    forward(&door, &app, &who.person, &name, &from, req).await
}

/// Every call under `/<castle>/apps/<app>/` at the box's own address on Tailscale
/// (`https://<box>.<tailnet>.ts.net`, the private router), for when castle.dogs.red is down.
/// Only a device on the box owner's own Tailscale account comes in, as the Owner, with nothing
/// typed (tailnet::owner_device, the same rule as signing in to Castle that way). A call that
/// names a browser origin must name this same address (a page elsewhere cannot write here),
/// and the app is told the door's origin, so it keeps one list of origins.
pub async fn tailnet_proxy(State(st): State<Shared>, peer: Option<Extension<axum::extract::ConnectInfo<SocketAddr>>>, mut req: Request) -> Response {
    let Some(door) = st.door.clone() else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let prefix = format!("/{}/apps/", door.config.name);
    let id = req.uri().path().strip_prefix(&prefix).and_then(|r| r.split('/').next()).unwrap_or("").to_string();
    let Some(app) = door.apps.get(&id).filter(|_| valid_id(&id)) else { return refuse(StatusCode::NOT_FOUND, "not found") };
    let Some(ip) = peer.and_then(|Extension(axum::extract::ConnectInfo(peer))| crate::tailnet::caller(peer, req.headers()).map(|ip| (peer, ip))) else {
        return refuse(StatusCode::FORBIDDEN, "this works only over Tailscale");
    };
    let (peer, ip) = ip;
    let login = match tokio::task::spawn_blocking(move || crate::tailnet::owner_device_seen(peer, ip)).await {
        Ok(Ok(login)) => login,
        Ok(Err(why)) => {
            st.security.note_denied(req.uri().path());
            return refuse(StatusCode::FORBIDDEN, &why);
        }
        Err(_) => return refuse(StatusCode::INTERNAL_SERVER_ERROR, "Tailscale could not be asked"),
    };
    let host = req.headers().get(header::HOST).and_then(|h| h.to_str().ok()).unwrap_or("").to_string();
    let origin = req.headers().get(header::ORIGIN).and_then(|o| o.to_str().ok()).map(str::to_string);
    match origin {
        Some(o) if !host.is_empty() && o == format!("https://{host}") => {
            if let Ok(v) = HeaderValue::from_str(&door.config.origin) {
                req.headers_mut().insert(header::ORIGIN, v);
            }
        }
        Some(_) => return refuse(StatusCode::FORBIDDEN, "refused"),
        None if !wants_page(req.method()) => return refuse(StatusCode::FORBIDDEN, "refused"),
        None => {}
    }
    if is_upgrade(req.headers()) {
        return refuse(StatusCode::NOT_IMPLEMENTED, "Castle does not carry WebSockets to apps");
    }
    if let Some(note) = req.extensions().get::<crate::access::Note>() {
        note.set("tailnet", "", &login, crate::people::OWNER, true);
    }
    let name = st.people.get(crate::people::OWNER).map(|p| p.name).unwrap_or_default();
    forward(&door, &app, crate::people::OWNER, &name, &ip.to_string(), req).await
}

/// Passes the call on to the app with the path unchanged (`/<castle>/apps/<app>/...`), and
/// its answer back, streamed.
async fn forward(door: &Door, app: &App, person: &str, name: &str, from: &str, req: Request) -> Response {
    // Both routes have already authenticated and authorized this visitor.
    if app.upstream == "static" {
        let prefix = format!("/{}/apps/{}", door.config.name, app.id);
        return archive(std::path::Path::new("/opt/castle/archives").join(&app.id), &prefix, req).await;
    }
    if let Some(len) = req.headers().get(header::CONTENT_LENGTH).and_then(|v| v.to_str().ok()).and_then(|v| v.parse::<u64>().ok()) {
        if len > MAX_APP_BODY {
            return refuse(StatusCode::PAYLOAD_TOO_LARGE, "requests through the public door are limited to 100 MB");
        }
    }
    let (parts, body) = req.into_parts();
    let pq = parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/");
    let url = format!("{}{pq}", app.upstream);
    let has_body = parts.headers.contains_key(header::TRANSFER_ENCODING) || parts.headers.get(header::CONTENT_LENGTH).is_some_and(|v| v.as_bytes() != b"0");
    let mut out = door.upstream.request(parts.method.clone(), url).headers(to_app(&parts.headers, door.config.host(), person, name, from));
    let too_big = Arc::new(AtomicBool::new(false));
    if has_body {
        let mut seen = 0u64;
        let flag = too_big.clone();
        let stream = body.into_data_stream().map(move |chunk| {
            let chunk = chunk.map_err(std::io::Error::other)?;
            seen = seen.saturating_add(chunk.len() as u64);
            if seen > MAX_APP_BODY {
                flag.store(true, Ordering::Relaxed);
                Err(std::io::Error::other("the request is too large for the app"))
            } else {
                Ok(chunk)
            }
        });
        out = out.body(reqwest::Body::wrap_stream(stream));
    }
    let res = match out.send().await {
        Ok(res) => res,
        Err(_) if too_big.load(Ordering::Relaxed) => return refuse(StatusCode::PAYLOAD_TOO_LARGE, "requests through the public door are limited to 100 MB"),
        Err(_) => return refuse(StatusCode::BAD_GATEWAY, &format!("{} is not answering on this box", app.title)),
    };
    let status = res.status();
    let headers = from_app(res.headers(), &door.config.name, &app.id);
    let mut answer = Response::new(Body::from_stream(res.bytes_stream()));
    *answer.status_mut() = status;
    *answer.headers_mut() = headers;
    answer
}

/// Only trusted, administrator-installed files. The registry cannot supply a filesystem path.
async fn archive(root: PathBuf, prefix: &str, req: Request) -> Response {
    use tower::ServiceExt;
    use tower_http::services::ServeFile;
    if !wants_page(req.method()) {
        return refuse(StatusCode::METHOD_NOT_ALLOWED, "read-only archive");
    }
    let Some(path) = req.uri().path().strip_prefix(prefix) else {
        return refuse(StatusCode::NOT_FOUND, "not found");
    };
    let mut file = root.clone();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if part.starts_with('.') || !part.bytes().all(|b| b.is_ascii_alphanumeric() || b"-_.".contains(&b)) {
            return refuse(StatusCode::NOT_FOUND, "not found");
        }
        file.push(part);
    }
    if path.is_empty() || path.ends_with('/') {
        file.push("index.html");
    }
    let Ok(meta) = tokio::fs::symlink_metadata(&file).await else {
        return refuse(StatusCode::NOT_FOUND, "not found");
    };
    if !meta.is_file() || !tokio::fs::canonicalize(&file).await.is_ok_and(|p| p.starts_with(&root)) {
        return refuse(StatusCode::NOT_FOUND, "not found");
    }
    let Ok(res) = ServeFile::new(file).oneshot(req).await;
    let mut res = res.map(Body::new);
    res.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("private, no-store"));
    res.headers_mut().insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    res.headers_mut().insert(header::CONTENT_SECURITY_POLICY, HeaderValue::from_static("default-src 'self'; style-src 'self' 'unsafe-inline'; base-uri 'none'; form-action 'none'"));
    res.headers_mut().insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    res
}

/// Whether `name` is one of Castle's own cookies (never forwarded to or set by an upstream app).
fn is_castle_cookie(name: &str) -> bool {
    let lower = name.to_ascii_lowercase();
    name == COOKIE || lower == "__secure-castle" || lower == "__host-castle" || lower == "__host-door" || lower.starts_with("__host-door_")
}

/// Header names the `Connection` header lists, to be dropped with it.
fn connection_listed(headers: &HeaderMap) -> Vec<String> {
    headers.get_all(header::CONNECTION).iter().filter_map(|v| v.to_str().ok()).flat_map(|v| v.split(',')).map(|t| t.trim().to_ascii_lowercase()).filter(|t| !t.is_empty()).collect()
}

/// The request headers the app gets: the visitor's own minus everything of Castle's, the
/// hop-by-hop ones and every forwarding header they sent; then who they are, from the door.
pub fn to_app(given: &HeaderMap, door_host: &str, person: &str, name: &str, from: &str) -> HeaderMap {
    let listed = connection_listed(given);
    let mut out = HeaderMap::new();
    for (key, value) in given {
        let n = key.as_str();
        let dropped = HOP_BY_HOP.contains(&n)
            || listed.iter().any(|l| l == n)
            || n == "host"
            || n == "authorization"
            || n == "cookie"
            || n == CSRF_HEADER
            || n == "forwarded"
            || n == "x-real-ip"
            || n.starts_with("x-forwarded-")
            || n.starts_with("x-castle-")
            || n.starts_with("cf-");
        if !dropped {
            out.append(key.clone(), value.clone());
        }
    }
    let cookies: Vec<&str> = given
        .get_all(header::COOKIE)
        .iter()
        .filter_map(|v| v.to_str().ok())
        .flat_map(|v| v.split(';'))
        .map(str::trim)
        .filter(|c| !c.is_empty() && c.split('=').next().is_some_and(|n| !is_castle_cookie(n.trim())))
        .collect();
    if let Ok(v) = HeaderValue::from_str(&cookies.join("; ")) {
        if !cookies.is_empty() {
            out.insert(header::COOKIE, v);
        }
    }
    let mut add = |key: &'static str, value: &str| {
        if let Ok(v) = HeaderValue::from_str(value) {
            out.insert(HeaderName::from_static(key), v);
        }
    };
    add("x-castle-person", person);
    add("x-castle-person-name", &header_text(name));
    add("x-forwarded-host", door_host);
    add("x-forwarded-proto", "https");
    if from.parse::<std::net::IpAddr>().is_ok() {
        add("x-forwarded-for", from);
    }
    out
}

/// Text a header can carry: plain printable ASCII as it is, anything else percent-encoded.
fn header_text(text: &str) -> String {
    let mut out = String::new();
    for b in text.bytes() {
        if (0x20..0x7f).contains(&b) && b != b'%' {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

/// The answer headers the visitor gets: the app's, minus hop-by-hop ones, with its cookies
/// kept to its own path (`cookie_for`).
pub fn from_app(given: &HeaderMap, castle: &str, app: &str) -> HeaderMap {
    let listed = connection_listed(given);
    let mut out = HeaderMap::new();
    for (key, value) in given {
        let n = key.as_str();
        if HOP_BY_HOP.contains(&n) || listed.iter().any(|l| l == n) {
            continue;
        }
        if key == header::SET_COOKIE {
            if let Some(v) = value.to_str().ok().and_then(|v| cookie_for(v, castle, app)).and_then(|v| HeaderValue::from_str(&v).ok()) {
                out.append(key.clone(), v);
            }
            continue;
        }
        out.append(key.clone(), value.clone());
    }
    out
}

/// An app's `Set-Cookie`, as the door lets it through: a `Path` under `/<castle>/apps/<app>/`
/// (given that when it has none), no `Domain`, `Secure` and `HttpOnly` always. None: it does
/// not pass (a path elsewhere, a Castle cookie name, a `__Host-` name).
pub fn cookie_for(raw: &str, castle: &str, app: &str) -> Option<String> {
    let mut parts = raw.split(';');
    let pair = parts.next()?.trim();
    let name = pair.split('=').next()?.trim();
    if name.is_empty() || !pair.contains('=') || is_castle_cookie(name) || name.to_ascii_lowercase().starts_with("__host-") {
        return None;
    }
    let base = format!("/{castle}/apps/{app}");
    let mut path = None;
    let mut rest = Vec::new();
    for attr in parts.map(str::trim).filter(|a| !a.is_empty()) {
        let key = attr.split('=').next().unwrap_or("").trim().to_ascii_lowercase();
        match key.as_str() {
            "path" => path = Some(attr.split_once('=').map(|(_, v)| v.trim().to_string()).unwrap_or_default()),
            "domain" | "secure" | "httponly" => {}
            _ => rest.push(attr.to_string()),
        }
    }
    let path = path.filter(|p| !p.is_empty()).unwrap_or_else(|| format!("{base}/"));
    let under = path == base || path.strip_prefix(&base).is_some_and(|r| r.starts_with('/'));
    if !under || path.contains("..") || path.chars().any(|c| c.is_control() || c == ';') {
        return None;
    }
    let mut out = format!("{pair}; Path={path}");
    for attr in rest {
        out.push_str("; ");
        out.push_str(&attr);
    }
    out.push_str("; Secure; HttpOnly");
    Some(out)
}

#[cfg(test)]
mod tests {
    #[tokio::test]
    async fn static_archive_is_read_only_and_supports_media_ranges() {
        let (apps, errors) = super::parse(r#"{"blog":{"upstream":"static","ownerOnly":true}}"#);
        assert!(errors.is_empty() && apps[0].owner_only);
        let root = std::env::temp_dir().canonicalize().unwrap().join(format!("castle-archive-{}", std::process::id()));
        std::fs::create_dir(&root).unwrap();
        std::fs::write(root.join("index.html"), "archive").unwrap();
        let prefix = "/dogs/apps/blog";
        for (method, path, status) in [("GET", "/", 206), ("POST", "/", 405), ("GET", "/../index.html", 404), ("GET", "/%2e%2e/x", 404), ("GET", "/missing", 404)] {
            let req = axum::http::Request::builder().method(method).uri(format!("{prefix}{path}"))
                .header("range", "bytes=0-2").body(axum::body::Body::empty()).unwrap();
            assert_eq!(super::archive(root.clone(), prefix, req).await.status(), status);
        }
        std::fs::remove_file(root.join("index.html")).unwrap();
        std::fs::remove_dir(root).unwrap();
    }

    use super::*;

    fn who(person: &str, apps: &[&str]) -> Who {
        let mut grants = crate::grants::Grants::door_default();
        grants.apps = apps.iter().map(|a| a.to_string()).collect();
        Who { person: person.into(), admin: false, sealed: false, space: None, first: false, spaces: Vec::new(), master: false, shut: None, grants: Some(grants), door: true, mode: crate::grants::Mode::Read, folder: None, on_root: false, removed: Vec::new() }
    }

    #[test]
    fn the_owner_opens_every_app_and_an_owner_only_app_opens_for_nobody_else() {
        let (apps, problems) = parse(
            r#"{
                "money24": { "title": "Money24", "upstream": "http://127.0.0.1:8025", "sensitive": true, "ownerOnly": true },
                "notes": { "upstream": "http://127.0.0.1:8026" }
            }"#,
        );
        assert!(problems.is_empty());
        let (money24, notes) = (&apps[0], &apps[1]);
        assert!(money24.owner_only && !notes.owner_only);
        // The Owner, with no grant naming either.
        let owner = who(crate::people::OWNER, &[]);
        assert!(money24.opens_for(&owner) && notes.opens_for(&owner));
        // Someone granted both still never opens the owner-only one.
        let sam = who("sam", &["app:money24", "app:notes"]);
        assert!(!money24.opens_for(&sam));
        assert!(notes.opens_for(&sam));
        // Not granted: nothing.
        assert!(!notes.opens_for(&who("alex", &[])));
        // An admin who is not the Owner is no exception.
        let admin = Who { admin: true, ..who("alex", &["app:money24"]) };
        assert!(!money24.opens_for(&admin));
    }

    #[test]
    fn only_people_other_than_the_owner_wait_for_a_device_approval() {
        let (apps, _) = parse(r#"{ "money24": { "upstream": "http://127.0.0.1:8025", "sensitive": true }, "notes": { "upstream": "http://127.0.0.1:8026" } }"#);
        let (money24, notes) = (&apps[0], &apps[1]);
        assert!(!money24.needs_device_ok(&who(crate::people::OWNER, &[])));
        assert!(money24.needs_device_ok(&who("sam", &["app:money24"])));
        assert!(money24.needs_device_ok(&Who { admin: true, ..who("alex", &["app:money24"]) }));
        assert!(!notes.needs_device_ok(&who("sam", &["app:notes"])));
    }

    #[test]
    fn registry_accepts_only_loopback_upstreams_and_plain_ids() {
        let (apps, problems) = parse(
            r#"{
                "money24": { "title": "Money24", "upstream": "http://127.0.0.1:8025", "sensitive": true },
                "notes": { "upstream": "http://[::1]:8026/" },
                "bad-host": { "upstream": "http://example.com:8025" },
                "bad-ip": { "upstream": "http://192.168.1.5:8025" },
                "Bad_Id": { "upstream": "http://127.0.0.1:8027" }
            }"#,
        );
        assert_eq!(apps.len(), 2);
        assert_eq!(problems.len(), 3);
        assert_eq!(apps[0].id, "money24");
        assert!(apps[0].sensitive);
        assert_eq!(apps[1].upstream, "http://[::1]:8026");
    }

    #[test]
    fn forwarding_strips_castle_secrets_and_sets_identity() {
        let mut given = HeaderMap::new();
        given.insert(header::COOKIE, "__Secure-castle=doorsec; __Host-door=cloudsec; m24_ui=dark".parse().unwrap());
        given.insert(header::AUTHORIZATION, "Bearer secret".parse().unwrap());
        given.insert(HeaderName::from_static("x-castle-door"), "1".parse().unwrap());
        given.insert(HeaderName::from_static("x-castle-edge"), "123.abc".parse().unwrap());
        given.insert(HeaderName::from_static("x-castle-person"), "fake".parse().unwrap());
        given.insert(HeaderName::from_static("x-forwarded-for"), "1.2.3.4".parse().unwrap());
        given.insert(HeaderName::from_static("x-forwarded-host"), "evil.example".parse().unwrap());
        given.insert(HeaderName::from_static("cf-connecting-ip"), "9.9.9.9".parse().unwrap());
        given.insert(header::ACCEPT, "text/event-stream".parse().unwrap());

        let out = to_app(&given, "castle.dogs.red", "sam", "Sam", "203.0.113.5");
        assert_eq!(out.get(header::COOKIE).unwrap(), "m24_ui=dark");
        assert!(out.get(header::AUTHORIZATION).is_none());
        assert!(out.get("x-castle-door").is_none());
        assert!(out.get("x-castle-edge").is_none());
        assert!(out.get("cf-connecting-ip").is_none());
        assert_eq!(out.get("x-castle-person").unwrap(), "sam");
        assert_eq!(out.get("x-castle-person-name").unwrap(), "Sam");
        assert_eq!(out.get("x-forwarded-host").unwrap(), "castle.dogs.red");
        assert_eq!(out.get("x-forwarded-proto").unwrap(), "https");
        assert_eq!(out.get("x-forwarded-for").unwrap(), "203.0.113.5");
        assert_eq!(out.get(header::ACCEPT).unwrap(), "text/event-stream");
    }

    #[test]
    fn app_set_cookie_is_constrained_to_castle_app_path() {
        assert_eq!(cookie_for("desk=1; Domain=castle.dogs.red; SameSite=Lax", "home", "money24").as_deref(), Some("desk=1; Path=/home/apps/money24/; SameSite=Lax; Secure; HttpOnly"));
        assert_eq!(cookie_for("desk=1; Path=/home/apps/money24/api", "home", "money24").as_deref(), Some("desk=1; Path=/home/apps/money24/api; Secure; HttpOnly"));
        assert_eq!(cookie_for("desk=1; Path=/", "home", "money24"), None);
        assert_eq!(cookie_for("desk=1; Path=/home/", "home", "money24"), None);
        assert_eq!(cookie_for("desk=1; Path=/apps/money24/", "home", "money24"), None);
        assert_eq!(cookie_for("desk=1; Path=/home/apps/other/", "home", "money24"), None);
        assert_eq!(cookie_for("desk=1; Path=/home/apps/money24/../other/", "home", "money24"), None);
        assert_eq!(cookie_for("__Secure-castle=x; Path=/home/apps/money24/", "home", "money24"), None);
        assert_eq!(cookie_for("__Host-door=x; Path=/home/apps/money24/", "home", "money24"), None);
        assert_eq!(cookie_for("__Host-foo=x; Path=/home/apps/money24/", "home", "money24"), None);
    }
}

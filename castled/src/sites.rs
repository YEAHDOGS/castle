//! Sites: websites the box serves from folders in the vault.
//!
//! A site is a folder of plain files (an `index.html` and whatever it links to), or an app
//! already running on this computer (a container, a dev server) that the box passes requests
//! to, listening on 127.0.0.1 where nothing else can reach it. Each site has its own port, on the same address the box listens on, so it reaches exactly as far
//! as the box does (the tailnet, or this computer only) and no further. Going public is a
//! later step, through a Cloudflare Tunnel; nothing here opens anything to the internet.
//!
//! A site is a different origin from the box (another port), sends no token and gets none:
//! a page on a site cannot call the box's API with the owner's sign-in. A folder site only
//! reads: GET and HEAD, nothing is ever written through it. An app site passes every request
//! on as it came (the app decides), with the visitor's address in X-Forwarded-For, and only
//! ever to 127.0.0.1: never to another computer, never to the box's own port.
//!
//! What a site may show: files under its folder, found the same way the vault finds them
//! (`crate::resolve`), so a hidden name (a dot file, the box's own `.castle`), a `..`, or a
//! link planted in the folder is refused, never followed. People's own folders and shared
//! spaces cannot be a site at all: what is in them is meant for chosen people only.
//!
//! On disk: `<vault>/.castle/sites.json`, the list of sites. The last requests of each site
//! are kept in memory only, for the Sites screen, and are gone when the box restarts.

use std::{
    collections::{HashMap, VecDeque},
    net::{IpAddr, SocketAddr},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use axum::{
    Router,
    body::Body,
    extract::{ConnectInfo, Request, State},
    http::{HeaderValue, Method, StatusCode, header},
    response::{IntoResponse, Response},
};
use serde::{Deserialize, Serialize};

pub type SitesResult<T> = Result<T, String>;

const MAX_SITES: usize = 50;
const MAX_NAME: usize = 60;
/// Requests kept per site for the Sites screen.
const MAX_HITS: usize = 100;
const MAX_LOGGED_PATH: usize = 300;
/// Where a new site's port is looked for when none is given.
const FIRST_PORT: u16 = 8400;
/// Folders that can never be a site: each person's own, and shared spaces.
const NEVER: [&str; 2] = [crate::PEOPLE_DIR, crate::SPACES_DIR];
/// How long an app gets to take the connection; its answer may then take as long as it needs.
const APP_CONNECT: std::time::Duration = std::time::Duration::from_secs(5);
/// Headers about one connection, never passed on (RFC 9110 7.6.1), and the Host the app gets
/// from the box instead.
const HOP: [&str; 9] = ["connection", "keep-alive", "proxy-authenticate", "proxy-authorization", "te", "trailer", "transfer-encoding", "upgrade", "host"];

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Site {
    pub id: String,
    pub name: String,
    /// A folder in the vault, as Storage names it ("Sites/recipes"). Empty for an app site.
    #[serde(default)]
    pub folder: String,
    /// An app site: the port on 127.0.0.1 its requests are passed to.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub app: Option<u16>,
    pub port: u16,
    pub on: bool,
    pub created: u64,
    /// Where `folder` is: "" for the vault, "sites" for the box's public sites folder
    /// (layout.rs), where a box that has one keeps every new folder site.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    pub place: String,
}

/// One request a site answered.
#[derive(Serialize, Clone, Debug)]
pub struct Hit {
    pub at: u64,
    pub path: String,
    pub status: u16,
    pub from: String,
}

/// A site as the app shows it.
#[derive(Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SiteView {
    #[serde(flatten)]
    pub site: Site,
    /// Where it answers now, when it does.
    pub address: Option<String>,
    pub running: bool,
    /// Why it is not answering, when it should be.
    pub problem: Option<String>,
    pub requests: usize,
    pub last_request: Option<u64>,
}

#[derive(Deserialize)]
pub struct SaveBody {
    #[serde(default)]
    pub id: Option<String>,
    pub name: String,
    #[serde(default)]
    pub folder: String,
    /// Instead of a folder: an app's port on this computer.
    #[serde(default)]
    pub app: Option<u16>,
    #[serde(default)]
    pub port: Option<u16>,
    #[serde(default = "yes")]
    pub on: bool,
}

fn yes() -> bool {
    true
}

struct Running {
    addr: SocketAddr,
    /// Dropping this tells the site's server to stop.
    _stop: tokio::sync::watch::Sender<bool>,
}

pub struct Sites {
    file: PathBuf,
    root: PathBuf,
    /// The box's public sites folder, when it has the storage layout (layout.rs). With it,
    /// a new folder site is a folder in there and nowhere else: nothing private is near it.
    public: Option<crate::layout::Layout>,
    /// The address the box listens on; every site listens there too.
    ip: IpAddr,
    /// The box's own port, which no site may take.
    box_port: u16,
    list: Mutex<Vec<Site>>,
    running: Mutex<HashMap<String, Running>>,
    problems: Mutex<HashMap<String, String>>,
    hits: Mutex<HashMap<String, VecDeque<Hit>>>,
    /// For app sites. Never follows a redirect: the visitor's browser does that.
    http: reqwest::Client,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

impl Sites {
    pub fn open(file: PathBuf, root: &Path, listen: SocketAddr) -> Self {
        let list: Vec<Site> = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self {
            file,
            root: root.to_path_buf(),
            public: None,
            ip: listen.ip(),
            box_port: listen.port(),
            list: Mutex::new(list),
            running: Mutex::new(HashMap::new()),
            problems: Mutex::new(HashMap::new()),
            hits: Mutex::new(HashMap::new()),
            http: reqwest::Client::builder()
                .redirect(reqwest::redirect::Policy::none())
                .no_proxy()
                .connect_timeout(APP_CONNECT)
                .build()
                .unwrap_or_default(),
        }
    }

    /// Keeps new folder sites in the layout's public sites folder.
    pub fn with_public(mut self, layout: Option<crate::layout::Layout>) -> Self {
        self.public = layout;
        self
    }

    /// Whether folder sites are named inside the public sites folder (true) or the vault.
    pub fn public_only(&self) -> bool {
        self.public.is_some()
    }

    /// The folder on disk a request for `id` (the site's folder plus the request's path)
    /// stands for. None for anything outside where that site may read.
    fn locate(&self, place: &str, id: &str) -> Option<PathBuf> {
        match (place, &self.public) {
            ("", _) => crate::resolve(&self.root, id).ok(),
            (crate::layout::SITES, Some(layout)) => layout.public_folder(crate::layout::SITES, id).ok(),
            _ => None,
        }
    }

    fn write(&self, list: &[Site]) -> SitesResult<()> {
        let bytes = serde_json::to_vec_pretty(list).map_err(|_| "The sites could not be saved.".to_string())?;
        if crate::write_if_changed(&self.file, &bytes) { Ok(()) } else { Err("The sites could not be saved.".into()) }
    }

    pub fn site(&self, id: &str) -> Option<Site> {
        self.list.lock().ok()?.iter().find(|s| s.id == id).cloned()
    }

    pub fn list(&self) -> Vec<SiteView> {
        let list = self.list.lock().map(|l| l.clone()).unwrap_or_default();
        list.into_iter().map(|s| self.view(s)).collect()
    }

    pub fn view(&self, site: Site) -> SiteView {
        let addr = self.running.lock().ok().and_then(|r| r.get(&site.id).map(|r| r.addr));
        let problem = if site.on && addr.is_none() { self.problems.lock().ok().and_then(|p| p.get(&site.id).cloned()) } else { None };
        let (requests, last_request) = self
            .hits
            .lock()
            .ok()
            .and_then(|h| h.get(&site.id).map(|q| (q.len(), q.back().map(|h| h.at))))
            .unwrap_or((0, None));
        SiteView { address: addr.map(|a| format!("http://{a}/")), running: addr.is_some(), problem, requests, last_request, site }
    }

    /// The newest first.
    pub fn requests(&self, id: &str) -> SitesResult<Vec<Hit>> {
        self.site(id).ok_or("There is no such site.")?;
        Ok(self.hits.lock().ok().and_then(|h| h.get(id).map(|q| q.iter().rev().cloned().collect())).unwrap_or_default())
    }

    /// Checks a folder can be a site: a folder in the vault, not a person's own or a shared
    /// space, with no link anywhere along the way. On a box with the storage layout it is a
    /// folder inside the public sites folder instead, and nothing in the vault can be one.
    /// Answers the folder and its place.
    fn check_folder(&self, folder: &str) -> SitesResult<(String, String)> {
        let folder = folder.trim().trim_matches('/').to_string();
        if let Some(layout) = &self.public {
            let path = layout.public_folder(crate::layout::SITES, &folder).map_err(|why| format!("A site is a folder inside the box's sites folder: {why}."))?;
            return match std::fs::symlink_metadata(&path) {
                Ok(meta) if meta.is_dir() => Ok((folder, crate::layout::SITES.to_string())),
                Ok(_) => Err("That is a file; a site is a folder.".into()),
                Err(_) => Err("That folder is not in the box's sites folder.".into()),
            };
        }
        self.check_vault_folder(&folder).map(|folder| (folder, String::new()))
    }

    fn check_vault_folder(&self, folder: &str) -> SitesResult<String> {
        let folder = folder.to_string();
        if folder.is_empty() {
            return Err("Pick a folder in the vault, not the whole vault.".into());
        }
        let parts = crate::split_id(&folder).map_err(|_| "That is not a folder in the vault.".to_string())?;
        // Any case: on Windows "people" is the same folder as "People".
        if parts.first().is_some_and(|top| NEVER.iter().any(|n| n.eq_ignore_ascii_case(top))) {
            return Err("People's own folders and shared spaces cannot be a site.".into());
        }
        let path = crate::resolve(&self.root, &folder).map_err(|_| "That is not a folder in the vault.".to_string())?;
        match std::fs::symlink_metadata(&path) {
            Ok(meta) if meta.is_dir() => Ok(folder),
            Ok(_) => Err("That is a file; a site is a folder.".into()),
            Err(_) => Err("That folder is not in the vault.".into()),
        }
    }

    fn free_port(&self, list: &[Site]) -> u16 {
        (FIRST_PORT..u16::MAX).find(|p| *p != self.box_port && !list.iter().any(|s| s.port == *p)).unwrap_or(FIRST_PORT)
    }

    /// Adds a site, or changes one. The caller then restarts it (`restart`).
    pub fn save(&self, b: SaveBody) -> SitesResult<Site> {
        let name = b.name.trim().to_string();
        if name.is_empty() || name.chars().count() > MAX_NAME || name.chars().any(|c| c.is_control()) {
            return Err(format!("Give the site a name of up to {MAX_NAME} letters."));
        }
        let (folder, place) = match b.app {
            None => self.check_folder(&b.folder)?,
            Some(app) if app == 0 || app == self.box_port => return Err("That is not an app's port.".into()),
            Some(_) => (String::new(), String::new()),
        };
        let mut list = self.list.lock().map_err(|_| "Sites are unavailable.".to_string())?;
        // A site passing requests to itself, or to another site, would go round for ever.
        if b.app.is_some_and(|app| app == b.port.unwrap_or(0) || list.iter().any(|s| s.port == app)) {
            return Err("That port is a site's own; give the port the app listens on.".into());
        }
        let port = match b.port {
            Some(p) if p < 1024 => return Err("Pick a port from 1024 up; lower ones need the administrator.".into()),
            Some(p) if p == self.box_port => return Err("That is the box's own port.".into()),
            Some(p) if list.iter().any(|s| s.port == p && Some(&s.id) != b.id.as_ref()) => return Err("Another site already uses that port.".into()),
            Some(p) => p,
            None => match b.id.as_ref().and_then(|id| list.iter().find(|s| &s.id == id)) {
                Some(s) => s.port,
                None => self.free_port(&list),
            },
        };
        let site = match &b.id {
            Some(id) => {
                let s = list.iter_mut().find(|s| &s.id == id).ok_or("There is no such site.")?;
                s.name = name;
                s.folder = folder;
                s.place = place;
                s.app = b.app;
                s.port = port;
                s.on = b.on;
                s.clone()
            }
            None => {
                if list.len() >= MAX_SITES {
                    return Err(format!("The box keeps at most {MAX_SITES} sites."));
                }
                let s = Site { id: crate::random_hex(8), name, folder, app: b.app, port, on: b.on, created: now(), place };
                list.push(s.clone());
                s
            }
        };
        self.write(&list)?;
        Ok(site)
    }

    pub fn delete(&self, id: &str) -> SitesResult<()> {
        self.stop(id);
        let mut list = self.list.lock().map_err(|_| "Sites are unavailable.".to_string())?;
        let before = list.len();
        list.retain(|s| s.id != id);
        if list.len() == before {
            return Err("There is no such site.".into());
        }
        self.write(&list)?;
        if let Ok(mut h) = self.hits.lock() {
            h.remove(id);
        }
        Ok(())
    }

    pub fn stop(&self, id: &str) {
        if let Ok(mut r) = self.running.lock() {
            r.remove(id);
        }
        if let Ok(mut p) = self.problems.lock() {
            p.remove(id);
        }
    }

    /// Stops the site, then starts it again when it is on. A port that cannot be had is
    /// kept as the site's problem, for the Sites screen.
    pub async fn restart(self: &Arc<Self>, id: &str) {
        self.stop(id);
        let Some(site) = self.site(id) else { return };
        if !site.on {
            return;
        }
        if let Err(e) = self.start(&site).await {
            eprintln!("[castled] site {}: {e}", site.name);
            if let Ok(mut p) = self.problems.lock() {
                p.insert(site.id.clone(), e);
            }
        }
    }

    /// Starts every site that is on; called once when the box starts.
    pub async fn start_all(self: &Arc<Self>) {
        let ids: Vec<String> = self.list.lock().map(|l| l.iter().filter(|s| s.on).map(|s| s.id.clone()).collect()).unwrap_or_default();
        for id in ids {
            self.restart(&id).await;
        }
    }

    async fn start(self: &Arc<Self>, site: &Site) -> SitesResult<()> {
        let addr = SocketAddr::new(self.ip, site.port);
        // A site just stopped lets go of its port a moment later.
        let mut tries = 0;
        let listener = loop {
            match tokio::net::TcpListener::bind(addr).await {
                Ok(l) => break l,
                Err(_) if tries < 20 => {
                    tries += 1;
                    tokio::time::sleep(std::time::Duration::from_millis(50)).await;
                }
                Err(e) => return Err(format!("It could not listen on port {}: {e}. Another program may be using it.", site.port)),
            }
        };
        let addr = listener.local_addr().unwrap_or(addr);
        let (tx, mut rx) = tokio::sync::watch::channel(false);
        let served = Arc::new(Served { sites: self.clone(), id: site.id.clone(), folder: site.folder.clone(), place: site.place.clone(), app: site.app });
        let app = Router::new().fallback(serve).with_state(served).into_make_service_with_connect_info::<SocketAddr>();
        tokio::spawn(async move {
            let _ = axum::serve(listener, app)
                .with_graceful_shutdown(async move {
                    let _ = rx.changed().await;
                })
                .await;
        });
        self.running.lock().map_err(|_| "Sites are unavailable.".to_string())?.insert(site.id.clone(), Running { addr, _stop: tx });
        println!("site {}: listening on http://{addr}/", site.name);
        Ok(())
    }

    fn note(&self, id: &str, hit: Hit) {
        if let Ok(mut h) = self.hits.lock() {
            let q = h.entry(id.to_string()).or_default();
            if q.len() >= MAX_HITS {
                q.pop_front();
            }
            q.push_back(hit);
        }
    }
}

/// What one site's server knows.
struct Served {
    sites: Arc<Sites>,
    id: String,
    folder: String,
    /// "" for a vault folder, "sites" for one in the public sites folder.
    place: String,
    app: Option<u16>,
}

/// "%20" and the like back to what they stand for. None when the result is not text.
fn unescape(path: &str) -> Option<String> {
    let bytes = path.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' {
            let hex = std::str::from_utf8(bytes.get(i + 1..i + 3)?).ok()?;
            out.push(u8::from_str_radix(hex, 16).ok()?);
            i += 3;
        } else {
            out.push(bytes[i]);
            i += 1;
        }
    }
    String::from_utf8(out).ok()
}

/// The vault id a request path stands for, inside the site's folder. None for anything
/// the vault itself would refuse: a hidden name, `..`, a backslash, a control character.
pub fn file_id(folder: &str, path: &str) -> Option<String> {
    let path = unescape(path)?;
    let mut id = folder.to_string();
    for part in path.split('/').filter(|p| !p.is_empty()) {
        if !crate::valid_name(part) {
            return None;
        }
        id.push('/');
        id.push_str(part);
    }
    Some(id)
}

fn plain(status: StatusCode, text: &'static str) -> Response {
    (status, [(header::CONTENT_TYPE, "text/plain; charset=utf-8")], text).into_response()
}

async fn serve(State(s): State<Arc<Served>>, req: Request) -> Response {
    let from = req.extensions().get::<ConnectInfo<SocketAddr>>().map(|c| c.0.ip().to_string()).unwrap_or_default();
    let path = req.uri().path().to_string();
    let head = req.method() == Method::HEAD;
    let mut res = if let Some(app) = s.app {
        pass_on(&s.sites.http, app, &from, req).await
    } else if req.method() != Method::GET && !head {
        let mut r = plain(StatusCode::METHOD_NOT_ALLOWED, "This site only shows pages.\n");
        r.headers_mut().insert(header::ALLOW, HeaderValue::from_static("GET, HEAD"));
        r
    } else {
        answer(&s, &path, head).await
    };
    let h = res.headers_mut();
    h.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    h.insert(header::REFERRER_POLICY, HeaderValue::from_static("no-referrer"));
    h.insert(header::CACHE_CONTROL, HeaderValue::from_static("no-cache"));
    let logged: String = path.chars().take(MAX_LOGGED_PATH).collect();
    s.sites.note(&s.id, Hit { at: now(), path: logged, status: res.status().as_u16(), from });
    res
}

/// Hands a request to the app on 127.0.0.1:`app` and its answer back, both streamed.
async fn pass_on(http: &reqwest::Client, app: u16, from: &str, req: Request) -> Response {
    let (parts, body) = req.into_parts();
    let target = format!("http://127.0.0.1:{app}{}", parts.uri.path_and_query().map(|p| p.as_str()).unwrap_or("/"));
    let mut call = http.request(parts.method.clone(), &target);
    for (name, value) in &parts.headers {
        if !HOP.contains(&name.as_str()) && !name.as_str().starts_with("x-forwarded-") {
            call = call.header(name, value);
        }
    }
    if let Some(host) = parts.headers.get(header::HOST) {
        call = call.header("x-forwarded-host", host);
    }
    call = call.header("x-forwarded-for", from).header("x-forwarded-proto", "http");
    let answer = match call.body(reqwest::Body::wrap_stream(body.into_data_stream())).send().await {
        Ok(a) => a,
        Err(e) if e.is_connect() => return plain(StatusCode::BAD_GATEWAY, "The app behind this site is not running.\n"),
        Err(_) => return plain(StatusCode::BAD_GATEWAY, "The app behind this site did not answer.\n"),
    };
    let status = answer.status();
    let headers = answer.headers().clone();
    let mut res = Response::new(Body::from_stream(answer.bytes_stream()));
    *res.status_mut() = status;
    for (name, value) in &headers {
        if !HOP.contains(&name.as_str()) {
            res.headers_mut().append(name, value.clone());
        }
    }
    res
}

async fn answer(s: &Served, path: &str, head: bool) -> Response {
    let Some(id) = file_id(&s.folder, path) else {
        return plain(StatusCode::NOT_FOUND, "Not found.\n");
    };
    let Some(mut file) = s.sites.locate(&s.place, &id) else {
        return plain(StatusCode::NOT_FOUND, "Not found.\n");
    };
    let Ok(mut meta) = std::fs::symlink_metadata(&file) else {
        return plain(StatusCode::NOT_FOUND, "Not found.\n");
    };
    if meta.is_dir() {
        // A folder's address ends in "/", so the links in its index.html find their files.
        if !path.ends_with('/') {
            let mut r = StatusCode::MOVED_PERMANENTLY.into_response();
            if let Ok(to) = HeaderValue::from_str(&format!("{path}/")) {
                r.headers_mut().insert(header::LOCATION, to);
            }
            return r;
        }
        file.push("index.html");
        meta = match std::fs::symlink_metadata(&file) {
            Ok(m) if m.is_file() => m,
            _ => return plain(StatusCode::NOT_FOUND, "Not found.\n"),
        };
    }
    if !meta.is_file() {
        return plain(StatusCode::NOT_FOUND, "Not found.\n");
    }
    let mime = mime_guess::from_path(&file).first_or_octet_stream();
    let kind = if mime.type_() == "text" || mime.essence_str() == "application/javascript" || mime.essence_str() == "application/json" {
        format!("{}; charset=utf-8", mime.essence_str())
    } else {
        mime.essence_str().to_string()
    };
    let body = if head {
        Body::empty()
    } else {
        match tokio::fs::File::open(&file).await {
            Ok(f) => Body::from_stream(tokio_util::io::ReaderStream::new(f)),
            Err(_) => return plain(StatusCode::NOT_FOUND, "Not found.\n"),
        }
    };
    let mut r = Response::new(body);
    let h = r.headers_mut();
    if let Ok(v) = HeaderValue::from_str(&kind) {
        h.insert(header::CONTENT_TYPE, v);
    }
    h.insert(header::CONTENT_LENGTH, HeaderValue::from(meta.len()));
    r
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_request_path_stays_inside_its_folder() {
        assert_eq!(file_id("Sites/a", "/").as_deref(), Some("Sites/a"));
        assert_eq!(file_id("Sites/a", "/css/main.css").as_deref(), Some("Sites/a/css/main.css"));
        assert_eq!(file_id("Sites/a", "/my%20page.html").as_deref(), Some("Sites/a/my page.html"));
        for bad in ["/../b", "/%2e%2e/b", "/.castle/people.json", "/.env", "/a%2f..%2f..%2fx", "/a\\..\\b", "/%5c", "/%00", "/%zz", "/con.txt"] {
            assert_eq!(file_id("Sites/a", bad), None, "{bad}");
        }
    }

    /// One plain HTTP request to a site: the status, the whole answer as text.
    async fn fetch(port: u16, method: &str, path: &str) -> (u16, String) {
        use tokio::io::{AsyncReadExt, AsyncWriteExt};
        let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
        s.write_all(format!("{method} {path} HTTP/1.1\r\nHost: site\r\nConnection: close\r\nContent-Length: 0\r\n\r\n").as_bytes()).await.unwrap();
        let mut out = Vec::new();
        s.read_to_end(&mut out).await.unwrap();
        let text = String::from_utf8_lossy(&out).to_string();
        let status = text.split(' ').nth(1).and_then(|c| c.parse().ok()).unwrap_or(0);
        (status, text)
    }

    fn free_port() -> u16 {
        std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port()
    }

    #[tokio::test]
    async fn an_app_site_passes_requests_to_the_app_and_only_there() {
        use crate::wallet::tests::{call, scratch, test_box};
        use axum::routing::{get, post};
        use serde_json::json;
        // The app: echoes what it was asked, sets a cookie, redirects one path.
        let app = Router::new()
            .route(
                "/hello",
                get(|req: Request| async move {
                    let h = req.headers();
                    let read = |n: &str| h.get(n).and_then(|v| v.to_str().ok()).unwrap_or("-").to_string();
                    let q = req.uri().query().unwrap_or("").to_string();
                    ([(header::SET_COOKIE, "app=1")], format!("app saw q={q} xff={} conn={} auth={}", read("x-forwarded-for"), read("connection"), read("authorization")))
                }),
            )
            .route("/form", post(|body: String| async move { format!("posted {body}") }))
            .route("/away", get(|| async { (StatusCode::FOUND, [(header::LOCATION, "/hello")]) }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let app_port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, app).await });

        let dir = scratch();
        let st = test_box(&dir);
        let token = "t".repeat(64);
        let port = free_port();

        // Not the box's own port, not 0, not a site's own port.
        for bad in [0u16, port] {
            let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "x", "app": bad, "port": port }))).await;
            assert_eq!(a.status, StatusCode::CONFLICT, "{bad}: {}", a.text);
        }
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "Notes app", "app": app_port, "port": port }))).await;
        assert_eq!(a.status, StatusCode::OK, "{}", a.text);
        assert_eq!(a.body["running"], true, "{}", a.text);
        assert_eq!(a.body["app"], app_port, "{}", a.text);
        let id = a.body["id"].as_str().unwrap().to_string();
        let other = free_port();
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "Loop", "app": port, "port": other }))).await;
        assert_eq!(a.status, StatusCode::CONFLICT, "{}", a.text);

        let (code, text) = fetch(port, "GET", "/hello?x=1").await;
        assert_eq!(code, 200, "{text}");
        assert!(text.contains("app saw q=x=1 xff=127.0.0.1 conn=- auth=-"), "{text}");
        assert!(text.to_lowercase().contains("set-cookie: app=1"), "{text}");
        let (code, text) = fetch(port, "GET", "/away").await;
        assert_eq!(code, 302, "{text}");
        assert!(text.to_lowercase().contains("location: /hello"), "{text}");
        {
            use tokio::io::{AsyncReadExt, AsyncWriteExt};
            let mut s = tokio::net::TcpStream::connect(("127.0.0.1", port)).await.unwrap();
            s.write_all(b"POST /form HTTP/1.1\r\nHost: site\r\nConnection: close\r\nContent-Length: 5\r\n\r\nhello").await.unwrap();
            let mut out = String::new();
            s.read_to_string(&mut out).await.unwrap();
            assert!(out.contains("posted hello"), "{out}");
        }

        // The app stops: the site says so instead of hanging.
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "id": id, "name": "Notes app", "app": free_port(), "port": port }))).await;
        assert_eq!(a.status, StatusCode::OK, "{}", a.text);
        let (code, text) = fetch(port, "GET", "/hello").await;
        assert_eq!(code, 502, "{text}");
        assert!(text.contains("not running"), "{text}");

        let a = call(&st, "GET", &format!("/sites/requests?id={id}"), &token, None).await;
        assert_eq!(a.body["requests"].as_array().unwrap().len(), 4, "{}", a.text);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test]
    async fn a_folder_is_served_as_a_site_and_nothing_else_is() {
        use crate::wallet::tests::{call, scratch, test_box};
        use serde_json::json;
        let dir = scratch();
        let site = dir.join("Sites").join("recipes");
        std::fs::create_dir_all(site.join("css")).unwrap();
        std::fs::write(site.join("index.html"), "<h1>Recipes</h1>").unwrap();
        std::fs::write(site.join("css").join("main.css"), "h1{color:red}").unwrap();
        std::fs::write(site.join("css").join("index.html"), "styles").unwrap();
        std::fs::write(site.join(".env"), "SECRET=planted").unwrap();
        std::fs::create_dir_all(dir.join("Sites").join("empty")).unwrap();
        std::fs::write(dir.join("Sites").join("outside.txt"), "planted outside").unwrap();
        let st = test_box(&dir);
        // Naming a vault folder as a site takes Master, like opening the folder would: the
        // Owner signs in and turns it on for this device.
        st.people.set_password(crate::people::OWNER, "", "owner-password-1").unwrap();
        let token = crate::wallet::tests::sign_in(&st, "owner", "owner-password-1").await;
        let refused = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "x", "folder": "Sites/recipes" }))).await;
        assert_eq!(refused.status, StatusCode::FORBIDDEN, "{}", refused.text);
        let on = call(&st, "POST", "/master", &token, Some(json!({ "on": true, "password": "owner-password-1" }))).await;
        assert_eq!(on.status, StatusCode::OK, "{}", on.text);
        let port = free_port();

        // People's own folders and shared spaces, a file, the whole vault: never a site.
        std::fs::create_dir_all(st.root.join(crate::PEOPLE_DIR).join("p1")).unwrap();
        for folder in ["People/p1", "people/p1", "SPACES", "Spaces", "", "Sites/recipes/index.html", "Sites/nothing", "../x", ".castle"] {
            let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "x", "folder": folder, "port": free_port() }))).await;
            assert_eq!(a.status, StatusCode::CONFLICT, "{folder}: {}", a.text);
        }
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "x", "folder": "Sites/recipes", "port": 80 }))).await;
        assert_eq!(a.status, StatusCode::CONFLICT, "{}", a.text);

        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "Recipes", "folder": "/Sites/recipes/", "port": port }))).await;
        assert_eq!(a.status, StatusCode::OK, "{}", a.text);
        assert_eq!(a.body["running"], true, "{}", a.text);
        assert_eq!(a.body["folder"], "Sites/recipes");
        assert_eq!(a.body["address"], format!("http://127.0.0.1:{port}/"));
        let id = a.body["id"].as_str().unwrap().to_string();

        // A second site cannot take the same port.
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "name": "Two", "folder": "Sites/empty", "port": port }))).await;
        assert_eq!(a.status, StatusCode::CONFLICT, "{}", a.text);

        let (code, text) = fetch(port, "GET", "/").await;
        assert_eq!(code, 200);
        assert!(text.contains("<h1>Recipes</h1>") && text.to_lowercase().contains("content-type: text/html"), "{text}");
        assert!(text.to_lowercase().contains("x-content-type-options: nosniff"), "{text}");
        assert!(!text.to_lowercase().contains("access-control-allow-origin"), "{text}");
        let (code, text) = fetch(port, "GET", "/css/main.css").await;
        assert_eq!(code, 200);
        assert!(text.contains("h1{color:red}") && text.to_lowercase().contains("content-type: text/css"), "{text}");
        let (code, text) = fetch(port, "GET", "/css").await;
        assert_eq!(code, 301);
        assert!(text.to_lowercase().contains("location: /css/"), "{text}");
        let (code, text) = fetch(port, "HEAD", "/").await;
        assert_eq!(code, 200);
        assert!(!text.contains("Recipes"), "{text}");
        for bad in ["/.env", "/%2e%2e/outside.txt", "/..%2foutside.txt", "/../outside.txt", "/nothing.html", "/%2e%63astle/token", "/index.html%00"] {
            let (code, text) = fetch(port, "GET", bad).await;
            assert_eq!(code, 404, "{bad}: {text}");
            assert!(!text.contains("planted"), "{bad}: {text}");
        }
        let (code, _) = fetch(port, "POST", "/").await;
        assert_eq!(code, 405);

        // The site's port does not answer the box's calls, with or without the token.
        let (code, _) = fetch(port, "GET", "/api/v1/people").await;
        assert_eq!(code, 404);

        // The Sites screen sees the requests, newest first.
        let a = call(&st, "GET", "/sites", &token, None).await;
        assert_eq!(a.body["sites"][0]["requests"], 13, "{}", a.text);
        let a = call(&st, "GET", &format!("/sites/requests?id={id}"), &token, None).await;
        assert_eq!(a.body["requests"][0]["path"], "/api/v1/people", "{}", a.text);
        assert_eq!(a.body["requests"][0]["from"], "127.0.0.1", "{}", a.text);

        // Turned off, the port lets go; turned on again, it answers.
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "id": id, "name": "Recipes", "folder": "Sites/recipes", "on": false }))).await;
        assert_eq!(a.body["running"], false, "{}", a.text);
        assert_eq!(a.body["port"], port, "{}", a.text);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err());
        let a = call(&st, "POST", "/sites/save", &token, Some(json!({ "id": id, "name": "Recipes", "folder": "Sites/recipes" }))).await;
        assert_eq!(a.body["running"], true, "{}", a.text);
        assert_eq!(fetch(port, "GET", "/").await.0, 200);

        // Kept on disk, and gone when deleted.
        let kept: Vec<Site> = serde_json::from_slice(&std::fs::read(st.root.join(crate::META_DIR).join("sites.json")).unwrap()).unwrap();
        assert_eq!(kept.len(), 1);
        let a = call(&st, "POST", "/sites/delete", &token, Some(json!({ "id": id }))).await;
        assert_eq!(a.status, StatusCode::NO_CONTENT, "{}", a.text);
        let a = call(&st, "GET", "/sites", &token, None).await;
        assert_eq!(a.body["sites"].as_array().unwrap().len(), 0);
        tokio::time::sleep(std::time::Duration::from_millis(200)).await;
        assert!(tokio::net::TcpStream::connect(("127.0.0.1", port)).await.is_err());

        // Without the token, nothing.
        let a = call(&st, "GET", "/sites", "", None).await;
        assert_eq!(a.status, StatusCode::UNAUTHORIZED);
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }
}

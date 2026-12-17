//! The Automation Stable beside a hosted Windows castle.
//!
//! Castle's Windows service runs as LocalSystem, so it never starts pwsh, docker, qemu or adb
//! (service_paths.rs). What needs them runs in a second castled, the Stable worker, which the
//! desktop app starts as the person signed in to Windows, with that person's own rights:
//!
//!   castled --stable-worker --port 0 --token-file <file> --clonewars <dir> --data <dir>
//!
//! Port 0 is any free port, and the default. A worker is never given 8788: that is the public
//! door's (door.rs), which takes no other, so a worker holding it shuts the castle to
//! castle.dogs.red.
//!
//! The service passes `/clones` and `/docked` calls on to it, after it has checked who asks
//! (an admin, on a device let in) and what Castle setup allows. Nobody signed in to Windows
//! means no worker: those calls answer 503 and everything else the castle does goes on.
//!
//! How the two know each other: at each start the worker writes a new secret to the token file,
//! for its owner and SYSTEM alone, and its port to `stable.json` beside it. It listens on
//! 127.0.0.1 only. Before the service sends the secret anywhere it asks whatever answers on
//! that port to prove it knows it (`proof`), port included, so a program that took the port, or
//! one that passes the question on to the real worker, is given nothing.
//!
//! The folder is in the owner's profile, so the owner can put anything in it. That gives them
//! nothing: a worker does only what its own person could do already, and all the service takes
//! from one is an answer to a call it made itself. The caller's own session or box token is
//! never passed on.
//!
//! What this does not protect against: a program running as the same Windows person can read
//! the secret and use the worker. It could start Docker by itself as well.

use std::{
    collections::VecDeque,
    io::Read,
    path::{Path, PathBuf},
    sync::{Arc, Mutex, OnceLock},
    time::Duration,
};

use axum::{
    Extension, Json, Router,
    body::Body,
    extract::{DefaultBodyLimit, Query, Request, State},
    http::{HeaderMap, HeaderName, Method, StatusCode, header},
    middleware::{self, Next},
    response::{IntoResponse, Response},
    routing::{get, post},
};
use serde::{Deserialize, Serialize};
use serde_json::{Value, json};
use subtle::ConstantTimeEq;

use crate::{ApiError, ApiResult, AppState, Caller, Shared, clones, service_paths, setup::Setup};

/// What the app says when nobody is signed in to Windows.
pub const SIGNED_OUT: &str = "Automation Stable is paused while signed out of Windows. Sign in on this computer to run jobs.";
const NO_ANSWER: &str = "The Automation Stable did not answer in time. It may still be doing it: look again in a moment.";

/// Any free port (see the top of this file).
const DEFAULT_PORT: u16 = 0;
/// The worker's port and process, beside its token file.
const PLACE_FILE: &str = "stable.json";
const TOKEN_FILE: &str = "stable.token";
/// The calls the worker takes for the castle.
const FAMILIES: [&str; 2] = ["/clones", "/docked"];
/// What Castle setup allows, with every call (base64 JSON of clones::Policy).
const POLICY: &str = "castle-stable-policy";
const IDEMPOTENCY: &str = "idempotency-key";
/// The only headers of an answer the castle passes on.
const PASSED_BACK: [HeaderName; 4] = [header::CONTENT_TYPE, header::CONTENT_DISPOSITION, header::CACHE_CONTROL, header::RETRY_AFTER];
const CONNECT: Duration = Duration::from_secs(2);
const GREETING: Duration = Duration::from_secs(5);
/// A start may fetch a project first.
const ANSWER: Duration = Duration::from_secs(600);
/// How often the castle tells the worker what its setup allows, and hears who it waits for.
const LOOK: Duration = Duration::from_secs(15);
/// Most the castle reads of a file or a short answer of the worker's.
const SMALL: usize = 64 * 1024;
const MOST_WAITING: usize = 50;

/// Whether `path` (under /api/v1) is one the worker answers.
pub fn takes(path: &str) -> bool {
    let plain = path.bytes().all(|c| c.is_ascii_alphanumeric() || matches!(c, b'/' | b'-' | b'_'));
    plain && FAMILIES.iter().any(|family| path.strip_prefix(family).is_some_and(|rest| rest.is_empty() || rest.starts_with('/')))
}

/// What this castle's setup lets a Stable do and read.
pub fn policy(setup: &Setup, vault: &Path) -> clones::Policy {
    clones::Policy {
        stable: setup.stable,
        roots: setup.allowed(vault),
        closed: [crate::META_DIR, crate::PEOPLE_DIR].iter().map(|dir| crate::plain_path(&vault.join(dir))).collect(),
    }
}

/// What a worker answers to `nonce` when it knows `token` and listens on `port`.
fn proof(token: &str, port: u16, nonce: &str) -> String {
    crate::sums::hex(&crate::bucket::hmac(token.as_bytes(), format!("castle-stable-worker:{port}:{nonce}").as_bytes()))
}

fn same(a: &str, b: &str) -> bool {
    a.as_bytes().ct_eq(b.as_bytes()).into()
}

fn is_secret(text: &str) -> bool {
    text.len() == 64 && text.bytes().all(|c| c.is_ascii_hexdigit())
}

// ---------------------------------------------------------------------------------------
// The castle's side
// ---------------------------------------------------------------------------------------

/// Where this castle's worker says how to reach it, when its Stable is a worker's: as the
/// Windows service, in its owner's profile. None where the castle runs its own.
pub(crate) fn place(st: &AppState) -> Option<PathBuf> {
    #[cfg(test)]
    if let Some(dir) = tests::PLACES.lock().unwrap().get(&st.root) {
        return Some(dir.clone());
    }
    let _ = st;
    service_paths::as_service().then(|| service_paths::owner_home().map(|home| home.join("AppData").join("Local").join("Castle")).unwrap_or_default())
}

struct Link {
    port: u16,
    token: String,
}

#[derive(Serialize, Deserialize)]
struct Place {
    port: u16,
    pid: u32,
}

/// A small plain file's text. Links are not followed: the folder is another account's.
fn small(path: &Path) -> Option<String> {
    let meta = std::fs::symlink_metadata(path).ok()?;
    if !meta.is_file() || meta.len() > SMALL as u64 {
        return None;
    }
    let mut text = String::new();
    std::fs::File::open(path).ok()?.take(SMALL as u64).read_to_string(&mut text).ok()?;
    Some(text)
}

fn link(dir: &Path) -> Option<Link> {
    if !dir.is_absolute() || !std::fs::symlink_metadata(dir).ok()?.is_dir() {
        return None;
    }
    let token = small(&dir.join(TOKEN_FILE))?.trim().to_string();
    let place: Place = serde_json::from_str(&small(&dir.join(PLACE_FILE))?).ok()?;
    (is_secret(&token) && place.port != 0).then_some(Link { port: place.port, token })
}

fn http() -> &'static reqwest::Client {
    static HTTP: OnceLock<reqwest::Client> = OnceLock::new();
    // Straight to this computer: no proxy, no following elsewhere, and a new connection each
    // time, as the worker may have gone and another program have its port.
    HTTP.get_or_init(|| reqwest::Client::builder().no_proxy().redirect(reqwest::redirect::Policy::none()).connect_timeout(CONNECT).pool_max_idle_per_host(0).build().unwrap_or_default())
}

/// A short answer, read no further than SMALL.
async fn short(mut res: reqwest::Response) -> Option<Value> {
    let mut raw = Vec::new();
    while let Some(piece) = res.chunk().await.ok()? {
        raw.extend_from_slice(&piece);
        if raw.len() > SMALL {
            return None;
        }
    }
    serde_json::from_slice(&raw).ok()
}

/// The worker, once it has proved it is the one that wrote the secret.
async fn reach(dir: PathBuf) -> Option<Link> {
    let link = tokio::task::spawn_blocking(move || link(&dir)).await.ok()??;
    let nonce = crate::random_hex(32);
    let asked = http().get(format!("http://127.0.0.1:{}/stable-worker/hello?nonce={nonce}", link.port)).timeout(GREETING).send().await.ok()?;
    let said = short(asked).await?;
    same(said["proof"].as_str()?, &proof(&link.token, link.port, &nonce)).then_some(link)
}

fn policy_header(st: &AppState) -> String {
    crate::contacts::base64_encode(&serde_json::to_vec(&policy(&st.setup, &st.root)).unwrap_or_default())
}

fn paused() -> ApiError {
    ApiError(StatusCode::SERVICE_UNAVAILABLE, SIGNED_OUT.into())
}

/// Passes a call on to the worker and its answer back. The castle has already checked who
/// asks; the worker hears the call, what setup allows, and nothing about the caller.
pub(crate) async fn forward(st: &AppState, dir: PathBuf, path: &str, req: Request) -> Response {
    let Some(link) = reach(dir).await else { return paused().into_response() };
    let query = req.uri().query().map(|q| format!("?{q}")).unwrap_or_default();
    let (parts, body) = req.into_parts();
    let mut call = http()
        .request(parts.method.clone(), format!("http://127.0.0.1:{}/api/v1{path}{query}", link.port))
        .timeout(ANSWER)
        .bearer_auth(&link.token)
        .header(POLICY, policy_header(st));
    for name in [header::CONTENT_TYPE, HeaderName::from_static(IDEMPOTENCY)] {
        if let Some(value) = parts.headers.get(&name) {
            call = call.header(name, value);
        }
    }
    if parts.method != Method::GET {
        call = call.body(reqwest::Body::wrap_stream(body.into_data_stream()));
    }
    let answer = match call.send().await {
        // A worker that started again since it was greeted has another secret.
        Ok(answer) if answer.status() == StatusCode::UNAUTHORIZED => return paused().into_response(),
        Ok(answer) => answer,
        Err(e) if e.is_connect() => return paused().into_response(),
        Err(_) => return ApiError(StatusCode::GATEWAY_TIMEOUT, NO_ANSWER.into()).into_response(),
    };
    let (status, headers) = (answer.status(), answer.headers().clone());
    let mut res = Response::new(Body::from_stream(answer.bytes_stream()));
    *res.status_mut() = status;
    for name in PASSED_BACK {
        if let Some(value) = headers.get(&name) {
            res.headers_mut().insert(name, value.clone());
        }
    }
    res
}

/// Asks the worker something of the castle's own (`/stable-worker/...`). None: nobody there.
async fn ask(st: &AppState, dir: PathBuf, what: &str) -> Option<Value> {
    let link = reach(dir).await?;
    let res = http()
        .get(format!("http://127.0.0.1:{}/stable-worker/{what}", link.port))
        .timeout(Duration::from_secs(30))
        .bearer_auth(&link.token)
        .header(POLICY, policy_header(st))
        .send()
        .await
        .ok()?;
    if res.status().is_success() { short(res).await } else { None }
}

/// Whether the worker is there and has its machines ready to start.
pub(crate) async fn awake(st: &AppState) -> bool {
    match place(st) {
        Some(dir) => ask(st, dir, "state").await.is_some_and(|said| said["on"] == true),
        None => false,
    }
}

/// What the Stable needs, as the worker finds it. None when this castle runs its own.
pub(crate) async fn tools(st: &AppState) -> Option<Ready> {
    let dir = place(st)?;
    let said = ask(st, dir, "state").await;
    Some(said.and_then(|v| serde_json::from_value(v["tools"].clone()).ok()).unwrap_or_else(|| Ready { docker: false, pwsh: false, problem: SIGNED_OUT.into() }))
}

/// For as long as the castle runs: tells the worker what setup allows (turning the Stable off
/// stops what runs), and rings the owner's phone for a run that waits for a person.
pub(crate) async fn watch(st: Shared) {
    loop {
        tokio::time::sleep(LOOK).await;
        let Some(dir) = place(&st) else { return };
        look(&st, dir).await;
    }
}

async fn look(st: &Shared, dir: PathBuf) {
    let Some(said) = ask(st, dir, "waiting").await else { return };
    let waiting: Vec<String> = said["waiting"].as_array().into_iter().flatten().take(MOST_WAITING).filter_map(Value::as_str).map(|s| s.chars().filter(|c| !c.is_control()).take(500).collect()).collect();
    let st = st.clone();
    let _ = tokio::task::spawn_blocking(move || waiting.iter().for_each(|said| st.global.note("stable.waiting", said))).await;
}

// ---------------------------------------------------------------------------------------
// The worker's side
// ---------------------------------------------------------------------------------------

/// Whether Docker's engine answers and PowerShell 7 is here: what the Stable runs on.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Ready {
    pub docker: bool,
    pub pwsh: bool,
    /// What is missing and what to do about it; empty when nothing is.
    pub problem: String,
}

/// Asks the tools themselves. Blocking, and never as the Windows service.
pub fn ready_here() -> Ready {
    let (docker, pwsh) = (clones::docker_state(), clones::pwsh_state());
    Ready { docker: docker.is_ready(), pwsh: pwsh.is_ready(), problem: clones::stable_problem(&docker, &pwsh) }
}

/// What the command line said about the worker.
pub struct Worker {
    token_file: PathBuf,
    port: u16,
}

/// The worker's flags, and the castled flags they stand for. None for any other start.
pub fn asked_for(args: &[String]) -> Result<Option<(Worker, Vec<String>)>, String> {
    if !args.iter().any(|a| a == "--stable-worker") {
        return Ok(None);
    }
    if service_paths::as_service() {
        return Err("the Stable worker is for the person signed in, never for the Windows service".into());
    }
    let (mut port, mut token_file, mut rest) = (DEFAULT_PORT, None, Vec::new());
    let mut args = args.iter().filter(|a| *a != "--stable-worker");
    while let Some(flag) = args.next() {
        let value = args.next().ok_or_else(|| format!("{flag} needs a value"))?;
        match flag.as_str() {
            "--port" => port = value.parse().map_err(|_| "--port is a number".to_string())?,
            "--token-file" => token_file = Some(PathBuf::from(value)),
            "--clonewars" | "--data" => rest.extend([flag.clone(), value.clone()]),
            _ => return Err(format!("a Stable worker takes no {flag}")),
        }
    }
    for needed in ["--clonewars", "--data"] {
        if !rest.iter().any(|a| a == needed) {
            return Err(format!("a Stable worker needs {needed}"));
        }
    }
    let token_file = token_file.filter(|f| f.is_absolute() && f.parent().is_some()).ok_or("a Stable worker needs --token-file with a whole path")?;
    let port = free_port(port)?;
    rest.extend(["--bind".into(), format!("127.0.0.1:{port}")]);
    Ok(Some((Worker { token_file, port }, rest)))
}

/// The port asked for, or another when something has it already: the castle reads which.
fn free_port(wanted: u16) -> Result<u16, String> {
    let open = |port| std::net::TcpListener::bind((std::net::Ipv4Addr::LOCALHOST, port)).and_then(|l| l.local_addr()).map(|a| a.port());
    open(wanted).or_else(|_| open(0)).map_err(|e| format!("no port to listen on: {e}"))
}

/// Leaves a file to the account that owns it and, on Windows, to SYSTEM to read: the castle's
/// service. Nothing is inherited from the folder.
fn close_to_others(path: &Path) -> Result<(), String> {
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        // By number, as Windows names them in its own language: the owner's rights, and SYSTEM.
        const OWNER: &str = "*S-1-3-4:(F)";
        const SYSTEM: &str = "*S-1-5-18:(R)";
        let icacls = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| r"C:\Windows".into()).join("System32").join("icacls.exe");
        let out = service_paths::command(&icacls).arg(path).args(["/inheritance:r", "/grant:r", OWNER, "/grant:r", SYSTEM]).creation_flags(CREATE_NO_WINDOW).output();
        match out {
            Ok(out) if out.status.success() => Ok(()),
            _ => Err(format!("{} could not be closed to other accounts", path.display())),
        }
    }
    #[cfg(not(windows))]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o600)).map_err(|e| format!("{}: {e}", path.display()))
    }
}

impl Worker {
    fn place_file(&self) -> PathBuf {
        self.token_file.with_file_name(PLACE_FILE)
    }

    /// Writes a new secret, then where the worker listens. The file is closed to other
    /// accounts while it is still empty.
    fn register(&self) -> Result<String, String> {
        let fail = |e: std::io::Error| format!("{}: {e}", self.token_file.display());
        std::fs::create_dir_all(self.token_file.parent().unwrap_or(Path::new("."))).map_err(fail)?;
        self.forget();
        drop(std::fs::OpenOptions::new().write(true).create_new(true).open(&self.token_file).map_err(fail)?);
        close_to_others(&self.token_file)?;
        let token = crate::random_hex(32);
        std::fs::write(&self.token_file, &token).map_err(fail)?;
        let place = serde_json::to_vec(&Place { port: self.port, pid: std::process::id() }).unwrap_or_default();
        std::fs::write(self.place_file(), place).map_err(fail)?;
        Ok(token)
    }

    fn forget(&self) {
        let _ = std::fs::remove_file(self.place_file());
        let _ = std::fs::remove_file(&self.token_file);
    }

    /// Serves the castle until it is told to stop, then stops every machine it started.
    pub(crate) async fn run(self, st: Shared, listener: tokio::net::TcpListener) -> Result<(), String> {
        let token = self.register()?;
        println!("castled {} -- Stable worker on 127.0.0.1:{}", env!("CARGO_PKG_VERSION"), self.port);
        let (asked, stopping) = (st.clone(), st.clone());
        let (told, mut heard) = tokio::sync::watch::channel(false);
        let signal = async move {
            tokio::select! {
                _ = tokio::signal::ctrl_c() => {}
                _ = crate::terminated() => {}
                _ = asked.stop.notified() => {}
            }
            let _ = told.send(true);
        };
        let server = axum::serve(listener, worker_router(st, token, self.port)).with_graceful_shutdown(signal);
        let grace = async move {
            let _ = heard.wait_for(|stopped| *stopped).await;
            tokio::time::sleep(crate::CONNECTION_GRACE).await;
        };
        let served = tokio::select! {
            served = async { server.await } => served.map_err(|e| e.to_string()),
            _ = grace => Ok(()),
        };
        // Gone from the castle's sight first, so nothing new is asked of it.
        self.forget();
        let _ = tokio::task::spawn_blocking(move || crate::stop_everything(&stopping)).await;
        served
    }
}

struct Gate {
    token: String,
    port: u16,
    st: Shared,
}

/// What a run that waits for a person said, until the castle asks.
static WAITING: Mutex<VecDeque<String>> = Mutex::new(VecDeque::new());

/// A run waits for a person (main.rs, clones_report). Kept for the castle, whose phones ring.
pub(crate) fn waits(said: &str) {
    let mut waiting = WAITING.lock().unwrap_or_else(|e| e.into_inner());
    if waiting.len() >= MOST_WAITING {
        waiting.pop_front();
    }
    waiting.push_back(said.to_string());
}

#[derive(Deserialize)]
struct Nonce {
    nonce: String,
}

async fn hello(State(gate): State<Arc<Gate>>, Query(q): Query<Nonce>) -> ApiResult<Json<Value>> {
    if !is_secret(&q.nonce) {
        return Err(ApiError::bad("a nonce is 64 hex characters"));
    }
    Ok(Json(json!({ "proof": proof(&gate.token, gate.port, &q.nonce) })))
}

/// Lets in the castle alone, and takes what its setup allows from every call it makes.
async fn castle_only(State(gate): State<Arc<Gate>>, mut req: Request, next: Next) -> Response {
    let given = req.headers().get(header::AUTHORIZATION).and_then(|v| v.to_str().ok()).and_then(|v| v.strip_prefix("Bearer ")).unwrap_or("");
    if !same(given, &gate.token) {
        return ApiError(StatusCode::UNAUTHORIZED, "only the castle on this computer may ask".into()).into_response();
    }
    let path = req.uri().path().trim_start_matches("/api/v1").to_string();
    if !takes(&path) && !path.starts_with("/stable-worker/") {
        return ApiError::not_found().into_response();
    }
    let said = said_policy(req.headers());
    // The app's own stop has no setup to tell of.
    if path != "/stable-worker/stop" {
        let Some(policy) = said else { return ApiError::bad("what Castle setup allows is missing").into_response() };
        let st = gate.st.clone();
        let _ = tokio::task::spawn_blocking(move || {
            if let Some(clones) = st.clones.read().ok().and_then(|slot| slot.clone()) {
                clones.told(policy);
            }
        })
        .await;
    }
    let Some(who) = crate::who_of(&gate.st, &Caller::Owner, None, false) else { return ApiError::not_found().into_response() };
    req.extensions_mut().insert(Caller::Owner);
    req.extensions_mut().insert(who);
    next.run(req).await
}

fn said_policy(headers: &HeaderMap) -> Option<clones::Policy> {
    let text = headers.get(POLICY)?.to_str().ok()?;
    serde_json::from_slice(&clones::base64_decode(text)?).ok()
}

async fn state(Extension(gate): Extension<Arc<Gate>>) -> ApiResult<Json<Value>> {
    let on = gate.st.clones.read().is_ok_and(|slot| slot.is_some());
    let tools = tokio::task::spawn_blocking(ready_here).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(json!({ "on": on, "tools": tools })))
}

async fn waiting() -> Json<Value> {
    let said: Vec<String> = WAITING.lock().unwrap_or_else(|e| e.into_inner()).drain(..).collect();
    Json(json!({ "waiting": said }))
}

async fn stop(Extension(gate): Extension<Arc<Gate>>) -> Json<Value> {
    gate.st.stop.notify_one();
    Json(json!({ "stopping": true }))
}

/// Everything a worker answers: the castle, behind its secret; a script's reports, behind
/// their run's own; and the greeting.
fn worker_router(st: Shared, token: String, port: u16) -> Router {
    let gate = Arc::new(Gate { token, port, st: st.clone() });
    let own = Router::new().route("/stable-worker/state", get(state)).route("/stable-worker/waiting", get(waiting)).route("/stable-worker/stop", post(stop)).layer(Extension(gate.clone()));
    let families = Router::new().nest("/api/v1", crate::calls(&st).router);
    let private = own.merge(families).route_layer(middleware::from_fn_with_state(gate.clone(), castle_only));
    Router::new()
        .route(crate::CLONES_REPORT_PATH, post(crate::clones_report).layer(DefaultBodyLimit::max(crate::CLONES_REPORT_MAX)))
        .merge(private)
        .with_state(st)
        .merge(Router::new().route("/stable-worker/hello", get(hello)).with_state(gate))
}

#[cfg(test)]
pub(crate) mod tests {

    use super::*;
    use crate::wallet::tests::{call, sign_in, test_box};

    /// Castles whose Stable is a worker's, by their vault: as the Windows service is, without
    /// being it.
    pub(crate) static PLACES: Mutex<std::collections::BTreeMap<PathBuf, PathBuf>> = Mutex::new(std::collections::BTreeMap::new());

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-worker-{name}-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    /// A castle that passes its Stable on, and the folder its worker's files would be in.
    fn castle(dir: &Path) -> (Shared, PathBuf) {
        let st = test_box(&dir.join("vault"));
        let place = dir.join("place");
        std::fs::create_dir_all(&place).unwrap();
        PLACES.lock().unwrap().insert(st.root.clone(), place.clone());
        (st, place)
    }

    /// A worker that answers on a port of its own, with pretend programs.
    async fn worker(dir: &Path, place: &Path) -> (Shared, Arc<clones::Clones>, u16) {
        let st = test_box(&dir.join("worker"));
        let clones = Arc::new(clones::tests::pretend(&dir.join("clonewars")));
        *st.clones.write().unwrap() = Some(clones.clone());
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let worker = Worker { token_file: place.join(TOKEN_FILE), port };
        let token = worker.register().unwrap();
        let app = worker_router(st.clone(), token, port);
        tokio::spawn(async move { axum::serve(listener, app).await });
        (st, clones, port)
    }

    fn token() -> String {
        "t".repeat(64)
    }

    #[test]
    fn only_the_stable_and_the_phones_are_the_workers() {
        for path in ["/clones", "/clones/machine/start", "/docked", "/docked/tasks/save"] {
            assert!(takes(path), "{path}");
        }
        for path in ["/clonesx", "/phoenix", "/arcade/play", "/list", "/clones/../setup", "/clones/%2e%2e/setup", ""] {
            assert!(!takes(path), "{path}");
        }
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn with_nobody_signed_in_to_windows_the_stable_is_paused_and_the_rest_goes_on() {
        let dir = scratch("offline");
        let (st, place) = castle(&dir);
        for (method, path) in [("GET", "/clones"), ("GET", "/clones/host"), ("POST", "/clones/start"), ("GET", "/docked"), ("POST", "/clones/stop-all")] {
            let a = call(&st, method, path, &token(), (method == "POST").then(|| json!({ "id": "penguin" }))).await;
            assert_eq!((a.status, a.body["error"].as_str()), (StatusCode::SERVICE_UNAVAILABLE, Some(SIGNED_OUT)), "{path}");
        }
        assert_eq!(call(&st, "GET", "/list?path=", &token(), None).await.status, StatusCode::OK);
        // A worker that died without tidying up, its port closed or taken by something else.
        let gone = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap().port();
        std::fs::write(place.join(TOKEN_FILE), "a".repeat(64)).unwrap();
        std::fs::write(place.join(PLACE_FILE), json!({ "port": gone, "pid": 1 }).to_string()).unwrap();
        assert_eq!(call(&st, "GET", "/clones", &token(), None).await.status, StatusCode::SERVICE_UNAVAILABLE);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_program_that_took_the_port_is_never_given_the_secret() {
        let dir = scratch("squatter");
        let (st, place) = castle(&dir);
        let heard: Arc<Mutex<Vec<String>>> = Arc::default();
        let log = heard.clone();
        let squatter = Router::new().fallback(move |req: Request| {
            let log = log.clone();
            async move {
                log.lock().unwrap().push(format!("{} {:?}", req.uri(), req.headers()));
                Json(json!({ "proof": "0".repeat(64) }))
            }
        });
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        tokio::spawn(async move { axum::serve(listener, squatter).await });
        std::fs::write(place.join(TOKEN_FILE), "a".repeat(64)).unwrap();
        std::fs::write(place.join(PLACE_FILE), json!({ "port": port, "pid": 1 }).to_string()).unwrap();
        assert_eq!(call(&st, "GET", "/clones", &token(), None).await.status, StatusCode::SERVICE_UNAVAILABLE);
        let heard = heard.lock().unwrap().join("\n");
        assert!(heard.contains("/stable-worker/hello"), "{heard}");
        assert!(!heard.contains(&"a".repeat(64)) && !heard.to_lowercase().contains("authorization") && !heard.contains(&token()), "{heard}");
        // Passing the question on to the real worker does not help: its answer names its own port.
        assert_ne!(proof("secret", 8788, "n"), proof("secret", 8789, "n"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_hosted_castle_passes_calls_to_the_worker_and_starts_nothing_itself() {
        let dir = scratch("online");
        let (st, place) = castle(&dir);
        let (worker_box, clones, _) = worker(&dir, &place).await;
        let list = call(&st, "GET", "/clones", &token(), None).await;
        assert_eq!(list.status, StatusCode::OK, "{}", list.text);
        assert!(list.body.as_array().unwrap().iter().any(|a| a["id"] == "penguin"));
        assert!(st.clones.read().unwrap().is_none(), "the castle itself has no Stable");
        // Started twice with one key, by header and then in the body: one run, one launch.
        let start = json!({ "id": "walmart-motor-oil", "idempotencyKey": "tap-1" });
        let first = call(&st, "POST", "/clones/start", &token(), Some(start.clone())).await;
        assert_eq!(first.status, StatusCode::OK, "{}", first.text);
        let again = call(&st, "POST", "/clones/start", &token(), Some(start)).await;
        assert_eq!((again.status, &again.body["runId"], &again.body["replayed"]), (StatusCode::OK, &first.body["runId"], &json!(true)), "{}", again.text);
        assert_eq!(clones::tests::launches(&dir.join("clonewars")), 1);
        // The castle recorded the calls; what setup allows reached the worker.
        assert_eq!(clones.allowed_now().unwrap(), policy(&st.setup, &st.root));
        let stopped = call(&st, "POST", "/clones/stop-all", &token(), Some(json!({}))).await;
        assert_eq!((stopped.status, &stopped.body["ok"]), (StatusCode::OK, &json!(true)), "{}", stopped.text);
        assert_eq!(call(&st, "POST", "/clones/host/recheck", &token(), Some(json!({}))).await.status, StatusCode::OK);
        // A refusal of the worker's comes back as it was said.
        let refused = call(&st, "POST", "/clones/start", &token(), Some(json!({ "id": "nothing-like-it" }))).await;
        assert_eq!((refused.status, refused.body["error"].as_str()), (StatusCode::CONFLICT, Some("unknown automation")));
        assert!(worker_box.clones.read().unwrap().is_some());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_member_and_a_stable_turned_off_never_reach_the_worker() {
        let dir = scratch("refused");
        let (st, place) = castle(&dir);
        let (_, _, _) = worker(&dir, &place).await;
        let made = call(&st, "POST", "/people/add", &token(), Some(json!({ "name": "Member", "password": "a long enough password", "admin": false }))).await;
        assert_eq!(made.status, StatusCode::OK, "{}", made.text);
        let member = sign_in(&st, "Member", "a long enough password").await;
        for (method, path) in [("GET", "/clones"), ("POST", "/clones/start"), ("POST", "/clones/stop-all"), ("GET", "/docked")] {
            let a = call(&st, method, path, &member, (method == "POST").then(|| json!({ "id": "penguin" }))).await;
            assert_eq!(a.status, StatusCode::FORBIDDEN, "{path}: {}", a.text);
        }
        assert_eq!(call(&st, "GET", "/clones", "", None).await.status, StatusCode::UNAUTHORIZED);
        assert_eq!(clones::tests::launches(&dir.join("clonewars")), 0);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn the_worker_answers_the_castle_alone_and_only_its_two_families() {
        let dir = scratch("gate");
        let (st, place) = castle(&dir);
        let (_, clones, port) = worker(&dir, &place).await;
        let secret = std::fs::read_to_string(place.join(TOKEN_FILE)).unwrap();
        let ask = |path: &'static str, bearer: Option<String>, told: Option<String>| {
            let mut req = http().get(format!("http://127.0.0.1:{port}{path}"));
            if let Some(b) = bearer {
                req = req.bearer_auth(b);
            }
            if let Some(p) = told {
                req = req.header(POLICY, p);
            }
            async move { req.send().await.unwrap().status() }
        };
        let told = policy_header(&st);
        assert_eq!(ask("/api/v1/clones", None, Some(told.clone())).await, StatusCode::UNAUTHORIZED);
        // Not even with the worker's own box token, which everything else of a castle takes.
        assert_eq!(ask("/api/v1/clones", Some(token()), Some(told.clone())).await, StatusCode::UNAUTHORIZED);
        assert_eq!(ask("/api/v1/clones", Some(secret.clone()), None).await, StatusCode::BAD_REQUEST);
        assert_eq!(ask("/api/v1/clones", Some(secret.clone()), Some(told.clone())).await, StatusCode::OK);
        for path in ["/api/v1/list?path=", "/api/v1/setup", "/api/v1/host/drives"] {
            assert_eq!(ask(path, Some(secret.clone()), Some(told.clone())).await, StatusCode::NOT_FOUND, "{path}");
        }
        // The Stable turned off in Castle setup: the worker starts nothing.
        let off = clones::Policy { stable: false, ..policy(&st.setup, &st.root) };
        let off = crate::contacts::base64_encode(&serde_json::to_vec(&off).unwrap());
        ask("/api/v1/clones", Some(secret), Some(off)).await;
        assert!(clones.start("walmart-motor-oil", "", None).unwrap_err().contains("off in Castle setup"));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[tokio::test(flavor = "multi_thread")]
    async fn a_run_that_waits_for_a_person_rings_the_castles_phones() {
        let dir = scratch("waiting");
        let (st, place) = castle(&dir);
        worker(&dir, &place).await;
        let said = format!("Records reader needs you: {}", crate::random_hex(8));
        waits(&said);
        look(&st, place).await;
        let log = std::fs::read_dir(st.root.join(crate::META_DIR).join("security")).unwrap().flatten().filter_map(|f| std::fs::read_to_string(f.path()).ok()).collect::<String>();
        assert!(log.contains(&said), "{log}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn the_workers_flags_become_the_daemons_on_this_computer_alone() {
        let args = |text: &[&str]| text.iter().map(|s| s.to_string()).collect::<Vec<_>>();
        let token = std::env::temp_dir().join("stable.token");
        let token = token.to_str().unwrap();
        assert!(asked_for(&args(&["--data", "x"])).unwrap().is_none());
        let (worker, rest) = asked_for(&args(&["--stable-worker", "--port", "0", "--token-file", token, "--clonewars", "c", "--data", "d"])).unwrap().unwrap();
        assert!(worker.port != 0);
        assert_eq!(rest, args(&["--clonewars", "c", "--data", "d", "--bind", &format!("127.0.0.1:{}", worker.port)]));
        // No port named: any free one, never the public door's.
        let (unnamed, _) = asked_for(&args(&["--stable-worker", "--token-file", token, "--clonewars", "c", "--data", "d"])).unwrap().unwrap();
        let door: std::net::SocketAddr = crate::door::DEFAULT_BIND.parse().unwrap();
        assert!(unnamed.port != 0 && unnamed.port != door.port());
        // Another program has the port: the worker takes one that is free.
        let held = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let taken = held.local_addr().unwrap().port();
        assert_ne!(free_port(taken).unwrap(), taken);
        for bad in [&["--stable-worker"][..], &["--stable-worker", "--token-file", token, "--clonewars", "c", "--data", "d", "--bind", "0.0.0.0:1"], &["--stable-worker", "--token-file", "here", "--clonewars", "c", "--data", "d"], &["--stable-worker", "--clonewars", "c", "--data", "d"]] {
            assert!(asked_for(&args(bad)).is_err(), "{bad:?}");
        }
    }

    #[test]
    fn the_secret_is_new_each_time_and_closed_to_other_accounts() {
        let dir = scratch("token");
        let worker = Worker { token_file: dir.join(TOKEN_FILE), port: 8788 };
        let first = worker.register().unwrap();
        let second = worker.register().unwrap();
        assert!(is_secret(&first) && is_secret(&second) && first != second);
        let found = link(&dir).unwrap();
        assert_eq!((found.port, found.token), (8788, second));
        #[cfg(windows)]
        {
            let out = std::process::Command::new("icacls").arg(dir.join(TOKEN_FILE)).output().unwrap();
            let said = String::from_utf8_lossy(&out.stdout).into_owned();
            assert!(!said.contains("(I)"), "nothing is inherited: {said}");
            assert!(said.contains("OWNER RIGHTS"), "owner rights missing: {said}");
            assert!(said.contains(r"NT AUTHORITY\SYSTEM"), "SYSTEM missing: {said}");
            for bad in ["Everyone", r"BUILTIN\Users", "Authenticated Users"] {
                assert!(!said.contains(bad), "{bad} may not read the secret: {said}");
            }
            let me = std::env::var("USERNAME").unwrap_or_default().to_ascii_lowercase();
            for line in said.lines().filter(|l| l.contains(":(")) {
                let lower = line.to_ascii_lowercase();
                assert!(
                    lower.contains("owner rights:(")
                        || lower.contains(r"nt authority\system:(")
                        || lower.contains(r"builtin\administrators:(")
                        || (!me.is_empty() && (lower.contains(&format!(r"\{me}:(")) || lower.trim_start().starts_with(&format!("{me}:(")))),
                    "unexpected account on secret: {line}\n{said}"
                );
            }
        }
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(std::fs::metadata(dir.join(TOKEN_FILE)).unwrap().permissions().mode() & 0o777, 0o600);
        }
        worker.forget();
        assert!(link(&dir).is_none());
        // What is not a secret, or not a small plain file, is not read as one.
        std::fs::write(dir.join(PLACE_FILE), r#"{"port":8788,"pid":1}"#).unwrap();
        for text in ["", "not a secret", &"g".repeat(64), &"a".repeat(SMALL + 1)] {
            std::fs::write(dir.join(TOKEN_FILE), text).unwrap();
            assert!(link(&dir).is_none());
        }
        let _ = std::fs::remove_dir_all(dir);
    }
}

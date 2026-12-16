//! A box that sets itself up: pairing with castle.dogs.red (notes/self-host.md).
//!
//! The box makes its own 256-bit secret (`door.key`, the same file the public door reads),
//! hands it to castle.dogs.red (`POST /api/door/pair/start`) and gets a short code to show.
//! Whoever approves that code at castle.dogs.red/pair, signed in, names the castle and owns
//! it. The box asks every few seconds how it went (`POST /api/door/pair/poll`); once approved
//! it writes `door-pair.json` beside the key: the castle's name, its shown name, and the
//! owner's Castle account. From the next start the public door is on for that name, reached
//! through the box's own uplink (uplink.rs), and that account is the box's Owner at the door.
//!
//! Two ways in:
//!   * `castled pair` on a server with no screen (the installer runs it): prints the code and
//!     the link, waits, and exits 0 once paired. The service is then restarted.
//!   * `POST /api/v1/door/pair` from the app on this computer ("Use this as a Castle"): starts
//!     the same in the background and answers the code at once; the app approves it with its
//!     own Castle account straight away. When the box hears, it restarts itself (exit code
//!     RESTART_CODE, which both systemd and the desktop app start again).

use std::path::{Path, PathBuf};
use std::sync::{Mutex, OnceLock};
use std::sync::atomic::{AtomicBool, Ordering};
use std::time::Duration;

use axum::{Json, extract::State, http::StatusCode, Extension};
use serde::{Deserialize, Serialize};

use crate::{ApiError, ApiResult, Shared};

pub const PAIR_FILE: &str = "door-pair.json";
/// What castled exits with when it wants to be started again (EX_TEMPFAIL): a pairing that
/// just finished opens the door on the next start.
pub const RESTART_CODE: i32 = 75;
const POLL_FLOOR: Duration = Duration::from_secs(2);
const CALL_TIMEOUT: Duration = Duration::from_secs(15);

static RESTART: AtomicBool = AtomicBool::new(false);
/// Where the box keeps its door secret and the pairing (the state folder, or the vault's
/// private folder on a desktop with none), set once at start.
static KEY_DIR: OnceLock<PathBuf> = OnceLock::new();
static WAITING: Mutex<Option<Waiting>> = Mutex::new(None);

/// The castle this box was paired as, kept in `door-pair.json`.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Paired {
    pub castle: String,
    #[serde(default)]
    pub title: String,
    /// The owner's id at castle.dogs.red.
    pub owner: String,
    #[serde(default)]
    pub owner_name: String,
}

#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
struct Waiting {
    code: String,
    url: String,
    state: &'static str,
    castle: String,
}

pub fn set_key_dir(dir: PathBuf) {
    let _ = KEY_DIR.set(dir);
}

pub fn key_dir() -> Option<&'static Path> {
    KEY_DIR.get().map(PathBuf::as_path)
}

pub fn restart_wanted() -> bool {
    RESTART.load(Ordering::Relaxed)
}

pub fn read(dir: &Path) -> Option<Paired> {
    let raw = std::fs::read(dir.join(PAIR_FILE)).ok()?;
    let paired: Paired = serde_json::from_slice(&raw).ok()?;
    super::clean_castle_name(&paired.castle).ok()?;
    Some(paired)
}

fn write(dir: &Path, paired: &Paired) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(paired).map_err(|e| e.to_string())?;
    let tmp = dir.join(format!("{PAIR_FILE}.tmp"));
    std::fs::write(&tmp, raw).and_then(|_| std::fs::rename(&tmp, dir.join(PAIR_FILE))).map_err(|e| format!("{} could not be written: {e}", dir.join(PAIR_FILE).display()))
}

/// The box's newest door secret as hex, made (and kept, readable by this account only) when
/// there is none yet.
pub fn ensure_key(dir: &Path) -> Result<String, String> {
    let file = dir.join(super::KEY_FILE);
    if let Ok(text) = std::fs::read_to_string(&file) {
        if let Some(first) = super::parse_keys(&text).into_iter().next() {
            return Ok(super::hex(&first));
        }
    }
    std::fs::create_dir_all(dir).map_err(|e| format!("{} could not be made: {e}", dir.display()))?;
    let key = super::random_hex(32);
    write_private(&file, &format!("{key}\n")).map_err(|e| format!("{} could not be written: {e}", file.display()))?;
    Ok(key)
}

#[cfg(unix)]
fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    use std::io::Write;
    use std::os::unix::fs::OpenOptionsExt;
    let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(file)?;
    f.write_all(text.as_bytes())
}

#[cfg(not(unix))]
fn write_private(file: &Path, text: &str) -> std::io::Result<()> {
    std::fs::write(file, text)
}

/// What this computer calls itself, shown beside the code at castle.dogs.red/pair.
pub fn host_name() -> String {
    let named = std::env::var("COMPUTERNAME")
        .ok()
        .or_else(|| std::env::var("HOSTNAME").ok())
        .or_else(|| std::fs::read_to_string("/etc/hostname").ok())
        .unwrap_or_default();
    let clean: String = named.trim().chars().filter(|c| !c.is_control()).take(60).collect();
    if clean.is_empty() { "A computer".into() } else { clean }
}

fn client(cloud: &str) -> reqwest::Client {
    reqwest::Client::builder().timeout(CALL_TIMEOUT).https_only(!cloud.starts_with("http://127.0.0.1")).build().unwrap_or_default()
}

pub struct Started {
    pub pair_code: String,
    pub user_code: String,
    pub url: String,
    pub interval: u64,
    pub expires_in: u64,
}

async fn call(http: &reqwest::Client, url: String, body: serde_json::Value) -> Result<serde_json::Value, String> {
    let res = http.post(url).json(&body).send().await.map_err(|_| "castle.dogs.red could not be reached".to_string())?;
    let status = res.status();
    let answer: serde_json::Value = res.json().await.map_err(|_| "castle.dogs.red gave an answer the box could not read".to_string())?;
    if !status.is_success() {
        return Err(answer.get("error").and_then(|e| e.as_str()).map(|e| format!("castle.dogs.red said: {e}")).unwrap_or_else(|| format!("castle.dogs.red said {status}")));
    }
    Ok(answer)
}

pub async fn start(cloud: &str, key_hex: &str, host: &str) -> Result<Started, String> {
    let said = call(&client(cloud), format!("{cloud}/api/door/pair/start"), serde_json::json!({ "key": key_hex, "host": host })).await?;
    let text = |k: &str| said.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
    let started = Started {
        pair_code: text("pair_code"),
        user_code: text("user_code"),
        url: text("url"),
        interval: said.get("interval").and_then(|v| v.as_u64()).unwrap_or(3),
        expires_in: said.get("expires_in").and_then(|v| v.as_u64()).unwrap_or(1800),
    };
    if started.pair_code.is_empty() || started.user_code.is_empty() {
        return Err("castle.dogs.red gave no code".into());
    }
    Ok(started)
}

#[derive(Debug, PartialEq)]
pub enum Polled {
    Pending,
    Expired,
    Approved(Paired),
}

pub fn read_poll(said: &serde_json::Value) -> Polled {
    match said.get("status").and_then(|s| s.as_str()) {
        Some("approved") => {
            let text = |v: Option<&serde_json::Value>| v.and_then(|v| v.as_str()).unwrap_or("").to_string();
            let paired = Paired {
                castle: text(said.get("castle")),
                title: text(said.get("title")),
                owner: text(said.get("owner").and_then(|o| o.get("id"))),
                owner_name: text(said.get("owner").and_then(|o| o.get("name"))),
            };
            if super::clean_castle_name(&paired.castle).is_err() || paired.owner.is_empty() { Polled::Expired } else { Polled::Approved(paired) }
        }
        Some("pending") => Polled::Pending,
        _ => Polled::Expired,
    }
}

pub async fn poll(cloud: &str, pair_code: &str) -> Result<Polled, String> {
    let said = call(&client(cloud), format!("{cloud}/api/door/pair/poll"), serde_json::json!({ "pair_code": pair_code })).await?;
    Ok(read_poll(&said))
}

/// Asks until the code is approved, runs out, or `limit` passes. Writes `door-pair.json` when approved.
async fn wait(dir: &Path, cloud: &str, started: &Started) -> Result<Option<Paired>, String> {
    let every = Duration::from_secs(started.interval).max(POLL_FLOOR);
    let until = std::time::Instant::now() + Duration::from_secs(started.expires_in);
    let mut misses = 0;
    while std::time::Instant::now() < until {
        tokio::time::sleep(every).await;
        match poll(cloud, &started.pair_code).await {
            Ok(Polled::Pending) => misses = 0,
            Ok(Polled::Expired) => return Ok(None),
            Ok(Polled::Approved(paired)) => {
                write(dir, &paired)?;
                return Ok(Some(paired));
            }
            Err(why) => {
                misses += 1;
                if misses > 20 {
                    return Err(why);
                }
            }
        }
    }
    Ok(None)
}

fn cloud() -> String {
    std::env::var("CASTLE_DOOR_CLOUD").unwrap_or_else(|_| super::DEFAULT_CLOUD.into()).trim_end_matches('/').to_string()
}

/// `castled pair [--state DIR]`: pairs a box with no screen. Exit 0 once paired.
pub async fn run_cli(mut args: impl Iterator<Item = String>) -> i32 {
    let mut dir = std::env::var("CASTLE_STATE_DIR").ok().map(PathBuf::from);
    while let Some(flag) = args.next() {
        match (flag.as_str(), args.next()) {
            ("--state", Some(value)) => dir = Some(value.into()),
            _ => {
                eprintln!("usage: castled pair [--state DIR]");
                return 2;
            }
        }
    }
    let Some(dir) = dir else {
        eprintln!("castled pair: needs --state DIR (or CASTLE_STATE_DIR): where the box keeps its door secret");
        return 2;
    };
    if let Some(paired) = read(&dir) {
        println!("Already a castle: {}/{}", cloud(), paired.castle);
        // What a person checks in the app (Settings, Box key): the sealed channel's key.
        if let Some(code) = super::seal::existing_code(&dir) {
            println!("Box key: {code}");
        }
        return 0;
    }
    let cloud = cloud();
    let key = match ensure_key(&dir) {
        Ok(key) => key,
        Err(why) => {
            eprintln!("castled pair: {why}");
            return 1;
        }
    };
    loop {
        let started = match start(&cloud, &key, &host_name()).await {
            Ok(s) => s,
            Err(why) => {
                eprintln!("castled pair: {why}");
                return 1;
            }
        };
        println!();
        println!("  Open this on your phone or computer, signed in to Castle:");
        println!();
        println!("    {}", started.url);
        println!();
        println!("  Or in the Castle app: Create one > Host my own > code  {}", started.user_code);
        println!();
        println!("  Waiting… (Ctrl+C to stop; run `sudo castle-pair` to start again)");
        match wait(&dir, &cloud, &started).await {
            Ok(Some(paired)) => {
                println!();
                println!("  Done: {}/{} is yours.", cloud, paired.castle);
                return 0;
            }
            Ok(None) => println!("  That code ran out. Here is a new one."),
            Err(why) => {
                eprintln!("castled pair: {why}");
                return 1;
            }
        }
    }
}

// ---- The app on this computer: "Use this as a Castle" ----

/// `GET /api/v1/door/pair`: { state: idle | waiting | paired | expired, code, url, castle }.
pub async fn status(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    super::owner_only(&who)?;
    if let Some(door) = &st.door {
        // `online`: castle.dogs.red reaches the box down its uplink right now (the host's Health line).
        let online = door.uplinked.load(std::sync::atomic::Ordering::Relaxed);
        return Ok(Json(serde_json::json!({ "state": "paired", "castle": door.config.name, "uplink": door.config.uplink, "online": online })));
    }
    if let Some(paired) = key_dir().and_then(read) {
        return Ok(Json(serde_json::json!({ "state": "paired", "castle": paired.castle, "restart": true })));
    }
    let waiting = WAITING.lock().ok().and_then(|w| w.clone());
    Ok(Json(match waiting {
        Some(w) => serde_json::to_value(w).unwrap_or_default(),
        None => serde_json::json!({ "state": "idle" }),
    }))
}

/// `POST /api/v1/door/pair`: starts pairing this box (or answers the code already waiting).
/// When it is approved the box restarts itself with its door open.
pub async fn begin(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(device): Json<super::devices::Enroll>) -> ApiResult<Json<serde_json::Value>> {
    super::owner_only(&who)?;
    if who.person != crate::people::OWNER || !super::devices::valid_key(&device.public_key) {
        return Err(ApiError::bad("Use the Castle app on this computer"));
    }
    if st.door.is_some() {
        return Err(ApiError(StatusCode::CONFLICT, "this box is a castle already".into()));
    }
    let dir = key_dir().ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "this box has nowhere to keep its secret".into()))?.to_path_buf();
    if let Some(w) = WAITING.lock().ok().and_then(|w| w.clone()).filter(|w| w.state == "waiting") {
        return Ok(Json(serde_json::to_value(w).unwrap_or_default()));
    }
    let cloud = cloud();
    let key_dir = dir.clone();
    let key = tokio::task::spawn_blocking(move || ensure_key(&key_dir)).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?.map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    let started = start(&cloud, &key, &host_name()).await.map_err(|e| ApiError(StatusCode::BAD_GATEWAY, e))?;
    let waiting = Waiting { code: started.user_code.clone(), url: started.url.clone(), state: "waiting", castle: String::new() };
    if let Ok(mut slot) = WAITING.lock() {
        *slot = Some(waiting.clone());
    }
    st.global.note("door.pair", &format!("{} started making this computer a castle", who.person));
    let st2 = st.clone();
    tokio::spawn(async move {
        let done = wait(&dir, &cloud, &started).await;
        let state = if matches!(done, Ok(Some(_))) { "paired" } else { "expired" };
        let castle = done.as_ref().ok().and_then(|p| p.as_ref()).map(|p| p.castle.clone()).unwrap_or_default();
        if let Ok(mut slot) = WAITING.lock() {
            *slot = Some(Waiting { state, castle, ..waiting });
        }
        match done {
            Ok(Some(paired)) => {
                if super::devices::pair_here(&st2, device.public_key).is_err() {
                    st2.global.note("door.device-failed", "Approve the device on this computer");
                }
                st2.global.note("door.paired", &format!("this computer is now the castle {} (castle.dogs.red/{}); restarting to open its door", paired.title, paired.castle));
                // A moment for the app to hear "paired" before the box goes.
                tokio::time::sleep(Duration::from_secs(2)).await;
                restart_box(&st2);
            }
            Ok(None) | Err(_) => {}
        }
    });
    Ok(Json(serde_json::to_value(WAITING.lock().ok().and_then(|w| w.clone())).unwrap_or_default()))
}

/// Stops the box asking to be started again (RESTART_CODE): systemd and the desktop app do.
pub fn restart_box(st: &crate::AppState) {
    RESTART.store(true, Ordering::Relaxed);
    st.stop.notify_one();
}

/// At start: the owner named in `door-pair.json` is the box's Owner at the door.
pub fn adopt_owner(st: &crate::AppState) {
    let Some(door) = &st.door else { return };
    let Some(owner) = door.config.owner.as_deref() else { return };
    if door.member(owner).is_some() {
        return;
    }
    match door.remember(owner, Some(crate::people::OWNER)) {
        Ok(()) => st.global.note("door.owner-linked", "the Castle account that made this castle is its Owner at the public door"),
        Err(why) => eprintln!("[castled] public door: {why}"),
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_poll_reads_as_pending_expired_or_a_castle() {
        assert_eq!(read_poll(&serde_json::json!({ "status": "pending" })), Polled::Pending);
        assert_eq!(read_poll(&serde_json::json!({ "status": "expired" })), Polled::Expired);
        assert_eq!(read_poll(&serde_json::json!({ "status": "approved", "castle": "x", "owner": { "id": "p" } })), Polled::Expired, "not a castle name");
        assert_eq!(
            read_poll(&serde_json::json!({ "status": "approved", "castle": "sams-place", "title": "Sam's", "owner": { "id": "p_1", "name": "Sam" } })),
            Polled::Approved(Paired { castle: "sams-place".into(), title: "Sam's".into(), owner: "p_1".into(), owner_name: "Sam".into() })
        );
    }

    #[test]
    fn the_key_is_made_once_and_the_pairing_is_kept() {
        let dir = std::env::temp_dir().join(format!("castle-pair-{}", super::super::random_hex(6)));
        let first = ensure_key(&dir).unwrap();
        assert_eq!(first.len(), 64);
        assert_eq!(ensure_key(&dir).unwrap(), first);
        assert!(read(&dir).is_none());
        let paired = Paired { castle: "alex-home".into(), title: "Alex".into(), owner: "p_2".into(), owner_name: String::new() };
        write(&dir, &paired).unwrap();
        assert_eq!(read(&dir), Some(paired));
        let _ = std::fs::remove_dir_all(&dir);
    }
}

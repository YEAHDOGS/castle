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
//!
//! And one way out: `unpair` forgets the pairing (`castled unpair` on the box, or
//! `POST /api/v1/door/pair/forget` from the app on this computer). Only `door-pair.json` goes: the
//! box's files, its people and its door secret stay as they are, and it can be paired again.
//! The castle's name at castle.dogs.red is its owner's to delete there (accounts/lib/db.js).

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
    #[serde(skip_serializing_if = "str::is_empty")]
    problem: &'static str,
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

/// Forgets the pairing kept in `meta`: `door-pair.json` goes (and one left half written), and
/// nothing else in the folder or anywhere else is touched. True when there was one to forget.
/// From the next start the box is no castle at castle.dogs.red, and can be paired again.
pub fn unpair(meta: &Path) -> Result<bool, String> {
    let file = meta.join(PAIR_FILE);
    let said = |e: std::io::Error| format!("{} could not be removed: {e}", file.display());
    let gone = |e: &std::io::Error| e.kind() == std::io::ErrorKind::NotFound;
    if let Err(e) = std::fs::remove_file(meta.join(format!("{PAIR_FILE}.tmp"))) {
        if !gone(&e) {
            return Err(format!("{}.tmp could not be removed: {e}", file.display()));
        }
    }
    // Looked at without following a link: a link is removed itself, never what it names.
    match std::fs::symlink_metadata(&file) {
        Err(e) if gone(&e) => Ok(false),
        Err(e) => Err(said(e)),
        // Never a folder and what is in it: that is not a pairing this box wrote.
        Ok(found) if found.is_dir() => Err(format!("{} is a folder, so it was left alone", file.display())),
        Ok(_) => match std::fs::remove_file(&file) {
            Ok(()) => Ok(true),
            Err(e) if gone(&e) => Ok(false),
            Err(e) => Err(said(e)),
        },
    }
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

/// Only the app on this computer supplies a device. Save it before publishing the pairing:
/// a restart must never skip the step that lets the Owner in.
fn save_pair(dir: &Path, paired: &Paired, device: Option<(&crate::AppState, &str)>) -> Result<(), &'static str> {
    if let Some((st, key)) = device {
        super::devices::pair_here(st, key.to_string()).map_err(|_| "Castle could not save this device. Check that the vault drive is connected and has free space.")?;
    }
    write(dir, paired).map_err(|_| "Castle could not save the pairing. Check that the drive is connected and has free space.")
}

/// A lost acknowledgement is harmless: the code also expires by itself.
async fn saved(cloud: &str, code: &str) {
    let body = serde_json::json!({ "pair_code": code, "saved": true });
    let _ = tokio::time::timeout(POLL_FLOOR, call(&client(cloud), format!("{cloud}/api/door/pair/poll"), body)).await;
}

async fn wait(dir: &Path, cloud: &str, started: &Started, device: Option<(&crate::AppState, &str)>) -> Result<Option<Paired>, String> {
    let every = Duration::from_secs(started.interval).max(POLL_FLOOR);
    let until = std::time::Instant::now() + Duration::from_secs(started.expires_in);
    let mut misses = 0;
    while std::time::Instant::now() < until {
        tokio::time::sleep(every).await;
        match poll(cloud, &started.pair_code).await {
            Ok(Polled::Pending) => misses = 0,
            Ok(Polled::Expired) => return Ok(None),
            Ok(Polled::Approved(paired)) => {
                if let Err(problem) = save_pair(dir, &paired, device) {
                    if device.is_none() {
                        return Err(problem.into());
                    }
                    if let Ok(mut slot) = WAITING.lock() {
                        if let Some(w) = slot.as_mut() {
                            w.problem = problem;
                        }
                    }
                    // Keep trying while the code is live, even if the wizard was closed.
                    continue;
                }
                saved(cloud, &started.pair_code).await;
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
        match wait(&dir, &cloud, &started, None).await {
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

/// `castled unpair [--state DIR]`: the box forgets its pairing. Exit 0 when it is no castle
/// (it was not one, or is not one any more), 1 when the pairing could not be removed.
pub fn run_unpair_cli(mut args: impl Iterator<Item = String>) -> i32 {
    let mut dir = std::env::var("CASTLE_STATE_DIR").ok().map(PathBuf::from);
    while let Some(flag) = args.next() {
        match (flag.as_str(), args.next()) {
            ("--state", Some(value)) => dir = Some(value.into()),
            _ => {
                eprintln!("usage: castled unpair [--state DIR]");
                return 2;
            }
        }
    }
    let Some(dir) = dir else {
        eprintln!("castled unpair: needs --state DIR (or CASTLE_STATE_DIR): where the box keeps its pairing");
        return 2;
    };
    let was = read(&dir);
    match unpair(&dir) {
        Ok(true) => {
            match was {
                Some(paired) => println!("This box is no longer the castle {}. Its files are as they were.", paired.castle),
                None => println!("The pairing was removed. The box's files are as they were."),
            }
            println!("Start the box again for its door to close. To take the castle's name away too, its owner deletes it at castle.dogs.red.");
            0
        }
        Ok(false) => {
            println!("This box was not paired: nothing to forget.");
            0
        }
        Err(why) => {
            eprintln!("castled unpair: {why}");
            1
        }
    }
}

// ---- The app on this computer: "Use this as a Castle" ----

/// `GET /api/v1/door/pair`: { state: idle | waiting | paired | expired, code, url, castle }.
pub async fn status(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    super::owner_only(&who)?;
    if let Some(door) = &st.door {
        let (listener, online) = door.health();
        return Ok(Json(serde_json::json!({ "state": "paired", "castle": door.config.name, "uplink": door.config.uplink, "listener": listener, "online": online })));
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
    let waiting = Waiting { code: started.user_code.clone(), url: started.url.clone(), state: "waiting", castle: String::new(), problem: "" };
    if let Ok(mut slot) = WAITING.lock() {
        *slot = Some(waiting.clone());
    }
    st.global.note("door.pair", &format!("{} started making this computer a castle", who.person));
    let st2 = st.clone();
    tokio::spawn(async move {
        let done = wait(&dir, &cloud, &started, Some((&st2, &device.public_key))).await;
        let state = if matches!(done, Ok(Some(_))) { "paired" } else { "expired" };
        let castle = done.as_ref().ok().and_then(|p| p.as_ref()).map(|p| p.castle.clone()).unwrap_or_default();
        if let Ok(mut slot) = WAITING.lock() {
            let problem = if state == "paired" { "" } else { slot.as_ref().map(|w| w.problem).unwrap_or("") };
            *slot = Some(Waiting { state, castle, problem, ..waiting });
        }
        match done {
            Ok(Some(paired)) => {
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

/// `POST /api/v1/door/pair/forget`: the Owner, on this computer, has the box forget its pairing
/// (`unpair`). A box that is a castle right now then restarts itself with its door closed.
/// Nobody's files are touched. A castle named in the box's own settings (not paired here) is
/// not this call's to undo.
pub async fn forget(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    super::owner_only(&who)?;
    if who.person != crate::people::OWNER {
        return Err(ApiError(StatusCode::FORBIDDEN, "Only the Owner can make this computer stop being a castle".into()));
    }
    let dir = key_dir().ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "this box has nowhere it keeps a pairing".into()))?.to_path_buf();
    let was = read(&dir);
    if was.is_none() && st.door.is_some() {
        return Err(ApiError(StatusCode::CONFLICT, "this castle was set up in the box's own settings, not paired here".into()));
    }
    let at = dir.clone();
    let removed = tokio::task::spawn_blocking(move || unpair(&at)).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?.map_err(|e| ApiError(StatusCode::INTERNAL_SERVER_ERROR, e))?;
    if let Ok(mut slot) = WAITING.lock() {
        *slot = None;
    }
    let castle = was.map(|p| p.castle).unwrap_or_default();
    // The door stays open until the box starts again: it does so itself.
    let restart = removed && st.door.is_some();
    if removed {
        st.global.note("door.unpaired", &format!("{} made this computer stop being the castle {castle}; its files are as they were", who.person));
    }
    if restart {
        let st2 = st.clone();
        tokio::spawn(async move {
            // A moment for the app to hear the answer before the box goes.
            tokio::time::sleep(Duration::from_secs(2)).await;
            restart_box(&st2);
        });
    }
    Ok(Json(serde_json::json!({ "state": "idle", "removed": removed, "castle": castle, "restart": restart })))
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
    fn an_unsaved_device_leaves_the_pairing_for_retry() {
        let dir = crate::wallet::tests::scratch();
        let st = crate::wallet::tests::test_box(&dir.join("vault"));
        let key = super::super::devices::tests::Client::new().key();
        let paired = Paired { castle: "new-home".into(), title: String::new(), owner: "p_1".into(), owner_name: String::new() };
        let devices = st.root.join(crate::META_DIR).join(super::super::MEMBERS_FILE);
        std::fs::write(&devices, b"{").unwrap();
        assert!(save_pair(&dir, &paired, Some((&st, &key))).is_err());
        assert!(read(&dir).is_none());
        std::fs::remove_file(&devices).unwrap();
        save_pair(&dir, &paired, Some((&st, &key))).unwrap();
        assert_eq!(read(&dir), Some(paired));
        assert!(std::fs::read_to_string(devices).unwrap().contains(&key));
        drop(st);
        let _ = std::fs::remove_dir_all(dir);
    }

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

    /// Every file under `dir`, with what is in it.
    fn everything(dir: &Path) -> Vec<(PathBuf, Vec<u8>)> {
        let mut found = Vec::new();
        let mut todo = vec![dir.to_path_buf()];
        while let Some(folder) = todo.pop() {
            for entry in std::fs::read_dir(&folder).unwrap().flatten() {
                let path = entry.path();
                if path.is_dir() { todo.push(path) } else { found.push((path.clone(), std::fs::read(&path).unwrap())) }
            }
        }
        found.sort();
        found
    }

    #[test]
    fn unpairing_forgets_the_pairing_and_nothing_else() {
        let dir = std::env::temp_dir().join(format!("castle-unpair-{}", super::super::random_hex(6)));
        // Not paired, and no folder at all: nothing to forget, and nothing made.
        assert_eq!(unpair(&dir), Ok(false));
        assert!(!dir.exists());

        let key = ensure_key(&dir).unwrap();
        let paired = Paired { castle: "alex-home".into(), title: "Alex".into(), owner: "p_2".into(), owner_name: "Alex".into() };
        write(&dir, &paired).unwrap();
        // What a box keeps beside its pairing, and people's files (a vault whose private folder
        // is where a desktop keeps its secret).
        std::fs::create_dir_all(dir.join("Photos").join("2026")).unwrap();
        std::fs::write(dir.join("Photos").join("2026").join("beach.jpg"), [0xff, 0xd8, 0xff, 0x00, 0x01]).unwrap();
        std::fs::write(dir.join("notes.txt"), "mine").unwrap();
        std::fs::write(dir.join("door-devices.json"), "{}").unwrap();
        std::fs::write(dir.join("door-pair.json.bak"), "a file of the same sort of name").unwrap();
        std::fs::write(dir.join(format!("{PAIR_FILE}.tmp")), "{").unwrap();
        let before: Vec<_> = everything(&dir).into_iter().filter(|(p, _)| !p.ends_with(PAIR_FILE) && !p.ends_with(format!("{PAIR_FILE}.tmp"))).collect();
        assert_eq!(before.len(), 5);

        assert_eq!(unpair(&dir), Ok(true));
        assert!(read(&dir).is_none());
        assert!(!dir.join(PAIR_FILE).exists() && !dir.join(format!("{PAIR_FILE}.tmp")).exists());
        assert_eq!(everything(&dir), before, "every other file is there, byte for byte");
        assert_eq!(ensure_key(&dir).unwrap(), key, "the box keeps its secret");
        // Again: it is not paired, which is not an error.
        assert_eq!(unpair(&dir), Ok(false));
        assert_eq!(everything(&dir), before);

        // It can be paired again, as another castle.
        let again = Paired { castle: "new-name".into(), title: String::new(), owner: "p_9".into(), owner_name: String::new() };
        write(&dir, &again).unwrap();
        assert_eq!(read(&dir), Some(again));
        assert_eq!(unpair(&dir), Ok(true));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn unpairing_never_removes_a_folder_or_what_a_link_names() {
        let dir = std::env::temp_dir().join(format!("castle-unpair-odd-{}", super::super::random_hex(6)));
        // A folder where the pairing would be, with someone's file in it: refused, left whole.
        std::fs::create_dir_all(dir.join(PAIR_FILE)).unwrap();
        std::fs::write(dir.join(PAIR_FILE).join("keep.txt"), "kept").unwrap();
        assert!(unpair(&dir).unwrap_err().contains("is a folder"));
        assert_eq!(std::fs::read_to_string(dir.join(PAIR_FILE).join("keep.txt")).unwrap(), "kept");
        std::fs::remove_dir_all(dir.join(PAIR_FILE)).unwrap();

        // A pairing that cannot be read (not a castle name) is still forgotten.
        std::fs::write(dir.join(PAIR_FILE), r#"{"castle":"x","owner":"p"}"#).unwrap();
        assert!(read(&dir).is_none());
        assert_eq!(unpair(&dir), Ok(true));
        assert!(!dir.join(PAIR_FILE).exists());

        // A link in its place: the link goes, the file it names stays.
        #[cfg(unix)]
        {
            let real = dir.join("somewhere-else.json");
            std::fs::write(&real, r#"{"castle":"alex-home","owner":"p_2"}"#).unwrap();
            std::os::unix::fs::symlink(&real, dir.join(PAIR_FILE)).unwrap();
            assert_eq!(unpair(&dir), Ok(true));
            assert!(real.is_file() && !dir.join(PAIR_FILE).exists());
        }
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn the_unpair_command_reads_its_flags() {
        let dir = std::env::temp_dir().join(format!("castle-unpair-cli-{}", super::super::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let args = |list: &[&str]| list.iter().map(|s| s.to_string()).collect::<Vec<_>>().into_iter();
        assert_eq!(run_unpair_cli(args(&["--what"])), 2);
        assert_eq!(run_unpair_cli(args(&["--state"])), 2);
        let state = dir.to_string_lossy().into_owned();
        assert_eq!(run_unpair_cli(args(&["--state", &state])), 0, "not paired: nothing to do, and that is fine");
        write(&dir, &Paired { castle: "alex-home".into(), title: "Alex".into(), owner: "p_2".into(), owner_name: String::new() }).unwrap();
        assert_eq!(run_unpair_cli(args(&["--state", &state])), 0);
        assert!(read(&dir).is_none());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

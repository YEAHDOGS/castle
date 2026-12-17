//! Box-approved devices: castle.dogs.red carries people to the door, and decides nothing.
//!
//! castle.dogs.red holds the box's door secret, so it can make any ticket and read every
//! session that passes through it. Neither is enough to come in. What lets a device in is
//! kept here, on the box, and nowhere else (notes/zero-trust.md, "Devices"):
//!
//! - Every device makes its own key (P-256, made in the device and never able to leave it:
//!   app/src/lib/device-key.js). The box keeps the public half of each device an Owner or
//!   admin allowed, in `door.json`.
//! - A sign-in is a ticket AND a signature over a challenge the box made. An unknown key
//!   gets no session: it waits, and the Owner (or an admin, for a member) is asked "New
//!   device wants in" on a device that is already trusted, or on the castle computer itself.
//! - Every call after that carries `Castle-Proof`: a signature over the session, the time, a
//!   number used once, the method, the address and the body's SHA-256. A session that was
//!   read on the way opens nothing, and nothing signed can be changed or sent twice.
//! - A call that arrives inside the end-to-end channel (door/seal.rs) was already proven by
//!   that channel's handshake: it carries the device's key as `Proven`, and needs no
//!   `Castle-Proof` of its own.
//!
//! Trusted without asking: only what never passes castle.dogs.red. The Owner on the private
//! router (the Castle app on the castle computer, the Owner's devices over Tailscale, the
//! home network) adds the device in their hand with `POST /door/devices/enroll`.
//!
//! Also here: the record of every call that came through castle.dogs.red (who, which device,
//! from where, what kind, let through or not), a few thousand lines in a small database of
//! its own, shown in the app with the devices and a Revoke for each.

use super::*;
use crate::{AppState, Who, sessions::SessionView};
use ring::signature::{ECDSA_P256_SHA256_FIXED, UnparsedPublicKey};
use rusqlite::{Connection, params};
use serde_json::{Value, json};

/// A sign-in challenge is answered within this, or made again.
const CHALLENGE_SECS: u64 = 90;
/// How far a device's clock may be from the box's on a signed call. A call outside it is
/// refused with the box's time (`TIME_HEADER`), and the device tries once more with that.
const REQUEST_SKEW: u64 = 300;
/// A device waits this long for Allow or Deny; after it, it asks again by signing in again.
const ASK_SECS: u64 = 30 * 60;
const MAX_WAITING: usize = 256;
/// One person's devices waiting at once: nobody is asked about a crowd.
const MAX_WAITING_EACH: usize = 5;
/// One person's allowed devices. The oldest is never dropped for a new one: Revoke makes room.
const MAX_DEVICES_EACH: usize = 40;
/// Lines of the record kept, and how many a view shows.
const LOG_KEPT: i64 = 4000;
const LOG_SHOWN: i64 = 200;
/// The same device doing the same kind of thing within this is one line with a count.
const LOG_SAME_SECS: u64 = 60;
const LOG_FILE: &str = "door-access.sqlite";
/// The signed-call header: `<unix secs>.<nonce, 32 hex>.<sha256 of the body, hex>.<signature, 128 hex>`.
pub(super) const PROOF: &str = "castle-proof";
/// The box's time in unix seconds, on a call refused for its time alone.
pub(super) const TIME_HEADER: &str = "x-castle-time";
/// On every answer of a box that approves devices. A box from before does not send it, and
/// the apps and castle.dogs.red's entry page then sign in the way that box knows
/// (app/src/lib/device-key.js `LEGACY`), until it is updated.
pub(super) const DEVICES_HEADER: &str = "x-castle-devices";
const SIGN_IN_LABEL: &str = "castle-device-v1";
const REQUEST_LABEL: &str = "castle-request-v1";

fn digest(bytes: &[u8]) -> String {
    hex(&sha2::Sha256::digest(bytes))
}

/// A P-256 public key as the devices send it: 65 bytes, uncompressed (04 || X || Y), in
/// lowercase hex.
pub(super) fn valid_key(key: &str) -> bool {
    key.len() == 130 && key.starts_with("04") && key.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c))
}

/// Whether `signature` (64 bytes, r || s, lowercase hex: what WebCrypto's ECDSA gives) is
/// `public_key`'s signature over `bytes` with SHA-256.
pub(crate) fn verify(public_key: &str, bytes: &[u8], signature: &str) -> bool {
    if !valid_key(public_key) || signature.len() != 128 {
        return false;
    }
    let (Some(key), Some(sig)) = (from_hex(public_key), from_hex(signature)) else { return false };
    UnparsedPublicKey::new(&ECDSA_P256_SHA256_FIXED, key).verify(bytes, &sig).is_ok()
}

/// What a person compares between the device asking and the prompt: 80 bits of
/// SHA-256("castle-device-key\n" || the key in hex), Crockford base32 in four groups of four
/// (app/src/lib/device-key.js `deviceCode`). castle.dogs.red cannot put its own key behind
/// someone else's name without this changing: finding another key with the same code takes
/// about 2^80 tries, not the 2^40 a ten-hex-character code did within a request's wait.
pub(crate) fn code_of(key: &str) -> String {
    super::seal::code80(&super::seal::sha256(&[b"castle-device-key\n", key.as_bytes()]))
}

/// The device key a sealed channel proved for this call (door/seal.rs puts it on every call
/// it opens). With it, the call needs no `Castle-Proof`: the channel's handshake was signed
/// by this key, and nothing outside the channel could have written the call.
#[derive(Clone)]
pub(crate) struct Proven(pub String);

/// The device a call was proven by: the end-to-end channel's `seal::Sealed { device }`
/// (the key that signed its handshake), or a `Proven` key put there directly.
fn proven_device(req: &Request) -> Option<String> {
    req.extensions()
        .get::<super::seal::Sealed>()
        .and_then(|s| s.device.clone())
        .or_else(|| req.extensions().get::<Proven>().map(|p| p.0.clone()))
}

/// One device: allowed (in `door.json`), or waiting to be.
#[derive(Clone, Serialize, Deserialize)]
pub(super) struct Device {
    id: String,
    /// The person on this box it signs in as. While it waits with a join request:
    /// `join:<castle.dogs.red person>`.
    pub(super) person: String,
    key: String,
    /// Its own name for itself ("Castle app on Windows"), or the browser's.
    device: String,
    /// Where it asked from: "47.223.253.156 Dallas, US".
    place: String,
    /// When it asked (waiting) or was allowed, unix seconds.
    at: u64,
    /// Who allowed it, and how: "owner", "this computer", "kept from before".
    #[serde(default, skip_serializing_if = "String::is_empty")]
    by: String,
}

impl Device {
    fn new(person: &str, key: String, device: String, place: String) -> Self {
        Self { id: random_hex(16), person: person.into(), key, device, place, at: now_secs(), by: String::new() }
    }

    fn view(&self) -> Value {
        json!({ "id": self.id, "person": self.person, "device": self.device, "place": self.place, "at": self.at, "by": self.by, "code": code_of(&self.key) })
    }

    fn waits(&self, now: u64) -> bool {
        self.at + ASK_SECS >= now
    }
}

struct Challenge {
    device: Device,
    /// `<mode>\n<sha256 of the ticket>`: what the signature is for, besides the nonce.
    purpose: String,
    /// The castle.dogs.red person the ticket named. Never taken from the proof itself.
    cloud: String,
    next: String,
    /// The session being kept from before the upgrade (mode "migrate").
    legacy: Option<String>,
}

/// The record's database (with the numbers used once), and the last line written, to count repeats.
struct Journal {
    db: Connection,
    purged: u64,
    last: Option<(i64, String, u64)>,
}

/// The record's file: opened at the first call that needs it, or found broken then.
enum Record {
    Closed(PathBuf),
    Open(Journal),
    Broken,
}

pub(crate) struct Access {
    challenges: Mutex<HashMap<String, Challenge>>,
    waiting: Mutex<Vec<Device>>,
    journal: Mutex<Record>,
    /// Numbers used once, when the database could not be opened: the box still answers.
    used: Mutex<HashMap<String, u64>>,
}

fn unavailable() -> ApiError {
    ApiError(StatusCode::SERVICE_UNAVAILABLE, "The device list could not be read. Try again.".into())
}

fn denied() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, "This device needs approval".into())
}

/// Who a call was from, as far as the door could tell, for the record. The handlers that
/// learn it later (a sign-in) fill it in.
#[derive(Clone, Default)]
pub(super) struct Actor(Arc<Mutex<(String, String, String)>>);

impl Actor {
    fn set(&self, person: &str, device: &str) {
        if let Ok(mut actor) = self.0.lock() {
            actor.0 = person.into();
            actor.1 = device.into();
        }
    }

    pub(super) fn from(&self, place: &str) {
        if let Ok(mut actor) = self.0.lock() {
            actor.2 = place.into();
        }
    }
}

impl Access {
    pub(super) fn open(meta: &Path) -> Self {
        Self { challenges: Mutex::default(), waiting: Mutex::default(), journal: Mutex::new(Record::Closed(meta.join(LOG_FILE))), used: Mutex::default() }
    }

    fn open_journal(file: &Path) -> Option<Journal> {
        Connection::open(file)
            .and_then(|db| {
                db.execute_batch(
                    "PRAGMA journal_mode=WAL; PRAGMA synchronous=NORMAL;
                     CREATE TABLE IF NOT EXISTS used (nonce TEXT PRIMARY KEY, expires INTEGER NOT NULL);
                     CREATE INDEX IF NOT EXISTS used_expires ON used(expires);
                     CREATE TABLE IF NOT EXISTS through (id INTEGER PRIMARY KEY, at INTEGER NOT NULL, until INTEGER NOT NULL,
                         n INTEGER NOT NULL DEFAULT 1, person TEXT NOT NULL, device TEXT NOT NULL, place TEXT NOT NULL,
                         category TEXT NOT NULL, allowed INTEGER NOT NULL);",
                )?;
                Ok(Journal { db, purged: 0, last: None })
            })
            .map_err(|e| eprintln!("[castled] public door: the access record could not be opened: {e}"))
            .ok()
    }

    /// Runs `f` on the record, opening its file the first time. None: there is no record.
    fn journal<R>(&self, f: impl FnOnce(&mut Journal) -> R) -> Option<R> {
        let mut lock = self.journal.lock().ok()?;
        if let Record::Closed(file) = &*lock {
            *lock = Self::open_journal(file).map(Record::Open).unwrap_or(Record::Broken);
        }
        match &mut *lock {
            Record::Open(journal) => Some(f(journal)),
            _ => None,
        }
    }

    /// Whether this number was not used before; it is used now. Kept in the database, so a
    /// call cannot be sent again across a restart of the box either.
    fn once(&self, nonce: &str, at: u64) -> bool {
        let now = now_secs();
        let until = at.max(now) + REQUEST_SKEW;
        let written = self.journal(|journal| {
            if journal.purged + 30 < now {
                let _ = journal.db.execute("DELETE FROM used WHERE expires < ?1", [now as i64]);
                journal.purged = now;
            }
            journal.db.execute("INSERT INTO used (nonce, expires) VALUES (?1, ?2)", params![nonce, until as i64]).is_ok()
        });
        match written {
            Some(fresh) => fresh,
            None => {
                let Ok(mut used) = self.used.lock() else { return false };
                used.retain(|_, expires| *expires >= now);
                used.len() < 200_000 && used.insert(nonce.to_string(), until).is_none()
            }
        }
    }

    /// One more call for the record. The same device doing the same kind of thing again
    /// within a minute adds to the line before, so a film is one line and not a thousand.
    fn record(&self, category: &str, person: &str, device: &str, place: &str, allowed: bool) {
        let now = now_secs();
        let same = format!("{person}\n{device}\n{place}\n{category}\n{allowed}");
        self.journal(|journal| {
            if let Some((id, last, since)) = &journal.last {
                if *last == same && since + LOG_SAME_SECS >= now && journal.db.execute("UPDATE through SET n = n + 1, until = ?1 WHERE id = ?2", params![now as i64, id]).is_ok_and(|rows| rows == 1) {
                    return;
                }
            }
            let written = journal
                .db
                .execute("INSERT INTO through (at, until, person, device, place, category, allowed) VALUES (?1, ?1, ?2, ?3, ?4, ?5, ?6)", params![now as i64, person, device, place, category, allowed]);
            match written {
                Ok(_) => {
                    let id = journal.db.last_insert_rowid();
                    let _ = journal.db.execute("DELETE FROM through WHERE id <= ?1", [id - LOG_KEPT]);
                    journal.last = Some((id, same, now));
                }
                Err(e) => eprintln!("[castled] public door: the access record could not be written: {e}"),
            }
        });
    }

    /// The newest lines: everyone's for an admin, their own for anyone else.
    fn recent(&self, who: &Who) -> ApiResult<Vec<Value>> {
        let read = self.journal(|journal| -> rusqlite::Result<Vec<Value>> {
            let mut stmt = journal.db.prepare("SELECT at, until, n, person, device, place, category, allowed FROM through WHERE ?1 OR person = ?2 ORDER BY id DESC LIMIT ?3")?;
            let rows = stmt.query_map(params![who.admin, who.person, LOG_SHOWN], |row| {
                Ok(json!({
                    "at": row.get::<_, i64>(0)?,
                    "until": row.get::<_, i64>(1)?,
                    "count": row.get::<_, i64>(2)?,
                    "person": row.get::<_, String>(3)?,
                    "device": row.get::<_, String>(4)?,
                    "place": row.get::<_, String>(5)?,
                    "category": row.get::<_, String>(6)?,
                    "allowed": row.get::<_, bool>(7)?,
                }))
            })?;
            rows.collect()
        });
        match read {
            Some(lines) => lines.map_err(|_| unavailable()),
            None => Ok(Vec::new()),
        }
    }

    /// The device waiting with a join request from this castle.dogs.red person, for the prompt.
    pub(super) fn joiner(&self, cloud: &str) -> Option<Value> {
        let person = format!("join:{cloud}");
        let now = now_secs();
        self.waiting.lock().ok()?.iter().rev().find(|d| d.person == person && d.waits(now)).map(Device::view)
    }

    /// Takes a waiting device off the list: it is being allowed or refused.
    pub(super) fn take(&self, id: &str, person: &str) -> ApiResult<Device> {
        let mut waiting = self.waiting.lock().map_err(|_| unavailable())?;
        let now = now_secs();
        let at = waiting.iter().position(|d| d.id == id && d.person == person && d.waits(now)).ok_or_else(|| ApiError(StatusCode::GONE, "That device is no longer waiting. It can ask again.".into()))?;
        Ok(waiting.remove(at))
    }

    /// Puts back a device `take` took, when allowing it failed: it waits as it did.
    pub(super) fn put_back(&self, device: Device) {
        if let Ok(mut waiting) = self.waiting.lock() {
            if !waiting.iter().any(|d| d.person == device.person && d.key == device.key) {
                waiting.push(device);
            }
        }
    }

    /// Drops any waiting devices for `person` (e.g. `"mom"` or `"join:<cloud>"`), used when
    /// a request is denied or a person is removed so stale devices never linger.
    pub(super) fn clear_waiting(&self, person: &str) {
        if let Ok(mut waiting) = self.waiting.lock() {
            waiting.retain(|d| d.person != person);
        }
    }

    /// Puts a device on the waiting list. Ok(true): it was not waiting already.
    fn wait(&self, device: Device) -> ApiResult<bool> {
        let mut waiting = self.waiting.lock().map_err(|_| unavailable())?;
        let now = now_secs();
        waiting.retain(|d| d.waits(now));
        if let Some(known) = waiting.iter_mut().find(|d| d.person == device.person && d.key == device.key) {
            known.at = now;
            known.place = device.place;
            return Ok(false);
        }
        if waiting.len() >= MAX_WAITING || waiting.iter().filter(|d| d.person == device.person).count() >= MAX_WAITING_EACH {
            return Err(ApiError(StatusCode::TOO_MANY_REQUESTS, "Too many devices are waiting. Try again later.".into()));
        }
        waiting.push(device);
        Ok(true)
    }
}

impl Door {
    fn registration(&self, person: &str, key: &str) -> Option<Device> {
        self.kept.lock().ok()?.devices.iter().find(|d| d.person == person && d.key == key).cloned()
    }

    /// Allows a device for `local`, allowed `by` someone (or something). Answers its id; a
    /// key the person already has keeps the id it had.
    pub(super) fn trust(&self, mut device: Device, local: &str, by: &str) -> ApiResult<String> {
        let mut kept = self.kept.lock().map_err(|_| unavailable())?;
        if let Some(known) = kept.devices.iter().find(|d| d.person == local && d.key == device.key) {
            return Ok(known.id.clone());
        }
        if kept.devices.iter().filter(|d| d.person == local).count() >= MAX_DEVICES_EACH {
            return Err(ApiError(StatusCode::CONFLICT, "Too many devices. Revoke one first.".into()));
        }
        device.person = local.into();
        device.by = by.chars().filter(|c| !c.is_control()).take(60).collect();
        device.at = now_secs();
        let id = device.id.clone();
        kept.devices.push(device);
        if self.save(&kept).is_err() {
            kept.devices.pop();
            return Err(unavailable());
        }
        Ok(id)
    }

    /// The key a door session is bound to: the device it signed in on, still allowed, still
    /// the same person's. None ends the session's use at once, whatever it still holds.
    pub(crate) fn session_key(&self, st: &AppState, session: &SessionView) -> Option<String> {
        let id = st.sessions.registration(&session.id).filter(|id| !id.is_empty())?;
        self.kept.lock().ok()?.devices.iter().find(|d| d.id == id && d.person == session.person).map(|d| d.key.clone())
    }

    /// Whether the device registered as `id` may still come in as `person`.
    fn allows_device(&self, person: &str, id: &str) -> bool {
        !id.is_empty() && self.kept.lock().is_ok_and(|kept| kept.devices.iter().any(|d| d.id == id && d.person == person))
    }

    /// Takes a device off the list and ends every session that signed in on it.
    fn revoke(&self, st: &AppState, id: &str, person: &str) -> ApiResult<()> {
        {
            let mut kept = self.kept.lock().map_err(|_| unavailable())?;
            let at = kept.devices.iter().position(|d| d.id == id && d.person == person).ok_or_else(ApiError::not_found)?;
            let gone = kept.devices.remove(at);
            if self.save(&kept).is_err() {
                kept.devices.insert(at, gone);
                return Err(unavailable());
            }
        }
        for session in st.sessions.list(None) {
            if session.door && st.sessions.registration(&session.id).as_deref() == Some(id) {
                let _ = st.sessions.end(&session.id);
                st.end_links_of(&session.id);
            }
        }
        self.prune_approved(st);
        Ok(())
    }
}

/// The device the castle was made on (the wizard, on the computer itself) is the Owner's
/// first. Only that loopback call gives this key: nothing castle.dogs.red answers ever does.
pub(super) fn pair_here(st: &AppState, key: String) -> ApiResult<()> {
    if !valid_key(&key) {
        return Err(denied());
    }
    let path = st.root.join(crate::META_DIR).join(MEMBERS_FILE);
    let mut kept: Kept = match std::fs::read(&path) {
        Ok(bytes) => serde_json::from_slice(&bytes).map_err(|_| unavailable())?,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Kept::default(),
        Err(_) => return Err(unavailable()),
    };
    if !kept.devices.iter().any(|d| d.person == people::OWNER && d.key == key) {
        let mut device = Device::new(people::OWNER, key, "Castle app".into(), "The castle computer".into());
        device.by = "this computer".into();
        kept.devices.push(device);
    }
    Door::save_to(&path, &kept).map_err(|_| unavailable())
}

/// Who decides about `target`'s devices: the Owner about anyone's, an admin about a
/// member's. Never an admin about another admin's or the Owner's.
fn may_manage(st: &AppState, who: &Who, target: &str) -> bool {
    who.admin && (who.person == people::OWNER || st.people.get(target).is_some_and(|p| !p.is_admin()))
}

/// `GET /door/devices`: the devices allowed through castle.dogs.red, the ones waiting, and the
/// newest calls that came that way. A member sees their own devices and calls, nobody else's.
pub async fn list(State(st): State<Shared>, Extension(who): Extension<Who>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Value>> {
    let Some(door) = st.door.as_ref() else { return Ok(Json(json!({ "on": false }))) };
    let sessions = st.sessions.list(None);
    let registered: Vec<String> = sessions.iter().filter(|s| s.door).filter_map(|s| st.sessions.registration(&s.id)).collect();
    let current = st.sessions.registration(caller.session());
    let devices = door.kept.lock().map_err(|_| unavailable())?.devices.clone();
    let name = |id: &str| st.people.get(id).map(|p| p.name).unwrap_or_else(|| id.to_string());
    let devices: Vec<Value> = devices
        .iter()
        .filter(|d| d.person == who.person || may_manage(&st, &who, &d.person))
        .map(|d| {
            let mut value = d.view();
            value["name"] = json!(name(&d.person));
            value["current"] = json!(current.as_deref() == Some(d.id.as_str()));
            value["active"] = json!(registered.iter().any(|id| *id == d.id));
            value
        })
        .collect();
    let now = now_secs();
    let waiting = door.devices.waiting.lock().map_err(|_| unavailable())?.clone();
    let pending: Vec<Value> = waiting
        .iter()
        .filter(|d| !d.person.starts_with("join:") && d.waits(now) && may_manage(&st, &who, &d.person))
        .map(|d| {
            let mut value = d.view();
            value["name"] = json!(name(&d.person));
            value
        })
        .collect();
    Ok(Json(json!({ "on": true, "castle": door.config.name, "devices": devices, "pending": pending, "recent": door.devices.recent(&who)? })))
}

#[derive(Deserialize)]
pub struct Decision {
    id: String,
    person: String,
    /// "allow" or "deny" a waiting device; "revoke" an allowed one.
    action: String,
}

/// `POST /door/devices`: Allow or Deny a waiting device, or Revoke an allowed one (its
/// sessions end with it). The Owner for anyone, an admin for members; anyone may revoke a
/// device of their own.
pub async fn decide(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<Decision>) -> ApiResult<Json<Value>> {
    let door = door_of(&st)?;
    let own_revoke = b.action == "revoke" && b.person == who.person;
    if !may_manage(&st, &who, &b.person) && !own_revoke {
        return Err(ApiError(StatusCode::FORBIDDEN, crate::ADMINS_ONLY.into()));
    }
    let said = match b.action.as_str() {
        "allow" => {
            let device = door.devices.take(&b.id, &b.person)?;
            let line = format!("{} · {} · {} · allowed by {}", b.person, device.device, device.place, who.person);
            // Off the waiting list only once it is kept: a full list (or a failed save) leaves it waiting.
            if let Err(e) = door.trust(device.clone(), &b.person, &who.person) {
                door.devices.put_back(device);
                return Err(e);
            }
            line
        }
        "deny" => {
            let device = door.devices.take(&b.id, &b.person)?;
            format!("{} · {} · {} · refused by {}", b.person, device.device, device.place, who.person)
        }
        "revoke" => {
            door.revoke(&st, &b.id, &b.person)?;
            format!("a device of {} was revoked by {}", b.person, who.person)
        }
        _ => return Err(ApiError::bad("Unknown device action")),
    };
    st.global.note("door.device-decided", &said);
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
pub struct Enroll {
    pub public_key: String,
}

/// `POST /door/devices/enroll { publicKey }`: the device in the caller's hand is theirs
/// through castle.dogs.red too, with nobody asked. Only on the private router, which
/// castle.dogs.red never reaches, and only:
///
/// - the Owner (the Castle app on the castle computer, their devices over Tailscale, at home);
/// - a member, once, on a session from before the upgrade (sessions.rs `migrate`): their
///   devices are then the Owner's or an admin's to allow.
///
/// Never a door session, whatever `Who` says of the account.
pub async fn enroll(
    State(st): State<Shared>,
    Extension(who): Extension<Who>,
    Extension(caller): Extension<Caller>,
    peer: Option<Extension<ConnectInfo<SocketAddr>>>,
    headers: HeaderMap,
    Json(b): Json<Enroll>,
) -> ApiResult<Json<Value>> {
    let door = door_of(&st)?;
    let session = st.sessions.get(caller.session());
    if session.as_ref().is_some_and(|s| s.door) || !valid_key(&b.public_key) {
        return Err(denied());
    }
    let peer = peer.map(|Extension(ConnectInfo(peer))| peer);
    let place = match peer {
        Some(peer) if crate::tailnet::caller(peer, &headers).is_some() => "Tailscale",
        Some(peer) if peer.ip().is_loopback() && !headers.contains_key("x-forwarded-for") => "The castle computer",
        _ => "The home network",
    };
    let name = session.as_ref().map(|s| s.device.clone()).filter(|d| !d.is_empty()).unwrap_or_else(|| "Castle app".into());
    let mut by = place.to_string();
    let mut marked = None;
    if who.person != people::OWNER {
        let old = session.filter(|_| !who.admin).ok_or_else(denied)?;
        st.sessions.migrate(&old.id, "").map_err(|_| denied())?;
        marked = Some(old.id);
        by = "kept from before".into();
    }
    let fresh = door.registration(&who.person, &b.public_key).is_none();
    let device = Device::new(&who.person, b.public_key, name.clone(), place.into());
    if let Err(e) = door.trust(device, &who.person, &by) {
        // Not kept (too many devices, or the save failed): the old session may try again.
        if let Some(id) = marked {
            st.sessions.unmigrate(&id, "");
        }
        return Err(e);
    }
    if fresh {
        st.global.note("door.device-enrolled", &format!("{} · {name} · {place}", who.person));
    }
    Ok(Json(json!({ "ok": true })))
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub(super) struct Begin {
    public_key: String,
    /// The ticket from castle.dogs.red (every mode but "migrate").
    t: String,
    /// "app", "browser", "join" or "migrate".
    mode: String,
    next: String,
    /// The app's own name for its device.
    device: String,
}

/// `POST /<castle>/api/v1/enter { mode, t, publicKey }`: the first half of a sign-in. The
/// ticket says who castle.dogs.red signed in; the answer is a number for the device to sign.
/// Nothing is given here, and nothing is remembered but the question.
pub(super) async fn challenge(State(st): State<Shared>, headers: HeaderMap, Extension(actor): Extension<Actor>, Extension(visitor): Extension<EdgeVisitor>, Json(b): Json<Begin>) -> ApiResult<Json<Value>> {
    let door = door_of(&st)?;
    // The visitor only hears that it did not work; the Global log says why, in a word of the
    // box's own (never anything the visitor sent).
    let way = match b.mode.as_str() {
        "browser" => "a browser",
        "app" => "the Castle app",
        "join" => "someone asking to join",
        "migrate" => "a device from before devices were allowed",
        _ => "an unknown kind of device",
    };
    let refused = |why: &str| {
        st.global.note("door.refused", &format!("A sign-in at the public door by {way} was refused before the device was asked to prove itself: {why}."));
        denied()
    };
    if !valid_key(&b.public_key) {
        return Err(refused("the device sent no key of the kind the door takes"));
    }
    let mut legacy = None;
    let (cloud, local, input) = match b.mode.as_str() {
        "browser" | "app" => {
            let kind = if b.mode == "browser" { TicketKind::Browser } else { TicketKind::App };
            let (cloud, _, local) = door.check_ticket(&b.t, kind).map_err(|why| refused(&format!("its ticket from castle.dogs.red was not accepted ({why:?})")))?;
            if st.people.get(&local).is_none() {
                return Err(refused("the person it is for is no longer on this castle"));
            }
            (cloud, local, b.t)
        }
        // Someone asking to join shows their device with the request. It can only wait: no
        // session comes of it, and `/door/decide` must name this very device to allow it.
        "join" => {
            let (cloud, _, _) = door.check_ticket(&b.t, TicketKind::Join).map_err(|why| refused(&format!("its ticket from castle.dogs.red was not accepted ({why:?})")))?;
            let waiting_as = format!("join:{cloud}");
            (cloud, waiting_as, b.t)
        }
        // A member's session from before devices were approved keeps its device, once.
        // An Owner's or admin's does not: those are allowed afresh, from a trusted way in.
        "migrate" => {
            let (secret, _) = door_secret(&headers).ok_or_else(denied)?;
            let session = st.sessions.inspect_door(&secret).ok_or_else(denied)?;
            let member = st.people.get(&session.person).is_some_and(|p| !p.is_admin());
            if st.sessions.registration(&session.id).is_some() || !member {
                return Err(denied());
            }
            let cloud = door.cloud_person(&session.person).ok_or_else(denied)?;
            legacy = Some(session.id);
            (cloud, session.person, String::new())
        }
        _ => return Err(denied()),
    };
    let name = if b.mode == "app" { clean_label(&b.device) } else { String::new() };
    let name = if name.is_empty() { browser_device(&headers) } else { name };
    actor.set(&local, &name);
    let device = Device::new(&local, b.public_key, name, at_place(&visitor.0, &visitor.1));
    let purpose = format!("{}\n{}", b.mode, digest(input.as_bytes()));
    let mut pending = door.devices.challenges.lock().map_err(|_| unavailable())?;
    let now = now_secs();
    pending.retain(|_, c| c.device.at + CHALLENGE_SECS >= now);
    if pending.len() >= MAX_NONCES {
        return Err(unavailable());
    }
    let nonce = random_hex(32);
    pending.insert(nonce.clone(), Challenge { device, purpose, cloud, next: safe_next(&door.config.name, &b.next), legacy });
    Ok(Json(json!({ "nonce": nonce, "now": now })))
}

#[derive(Deserialize)]
pub(super) struct Proof {
    nonce: String,
    signature: String,
}

/// `POST /<castle>/api/v1/prove { nonce, signature }`: the second half. The signature is over
/// `castle-device-v1\n<castle>\n<mode>\n<sha256 of the ticket>\n<public key>\n<nonce>`.
///
/// An allowed device gets its session (a browser as the door's cookie, the app in the
/// answer). Any other gets 202 and waits for Allow, with nothing in hand.
pub(super) async fn prove(State(st): State<Shared>, headers: HeaderMap, Extension(actor): Extension<Actor>, Extension(visitor): Extension<EdgeVisitor>, Json(b): Json<Proof>) -> ApiResult<Response> {
    let door = door_of(&st)?;
    let challenge = door.devices.challenges.lock().map_err(|_| unavailable())?.remove(&b.nonce).ok_or_else(denied)?;
    let device = challenge.device;
    let local = device.person.clone();
    actor.set(&local, &device.device);
    let signed = format!("{SIGN_IN_LABEL}\n{}\n{}\n{}\n{}", door.config.name, challenge.purpose, device.key, b.nonce);
    if device.at + CHALLENGE_SECS < now_secs() || !verify(&device.key, signed.as_bytes(), &b.signature) {
        return Err(denied());
    }
    let join = challenge.purpose.starts_with("join\n");
    if join {
        // Let in while the challenge waited: nothing to ask any more.
        if door.member(&challenge.cloud).is_some() {
            return Err(denied());
        }
        if door.devices.wait(device)? {
            st.global.note("door.device-request", "Someone asking to join showed their device");
        }
        return Ok((StatusCode::ACCEPTED, Json(json!({ "pending": true }))).into_response());
    }
    if door.member(&challenge.cloud).as_ref() != Some(&local) || st.people.get(&local).is_none() {
        return Err(denied());
    }
    if let Some(id) = challenge.legacy {
        let (secret, _) = door_secret(&headers).ok_or_else(denied)?;
        let session = st.sessions.inspect_door(&secret).filter(|s| s.id == id).ok_or_else(denied)?;
        if !st.people.get(&session.person).is_some_and(|p| !p.is_admin()) {
            return Err(denied());
        }
        let line = format!("{local} · {} · {}", device.device, device.place);
        let device = door.registration(&local, &device.key).unwrap_or(device);
        // The session is marked first: of two tries with one old session, one wins.
        st.sessions.migrate(&id, &device.id).map_err(|_| denied())?;
        let marked = device.id.clone();
        let registration = match door.trust(device, &local, "kept from before") {
            Ok(registration) => registration,
            Err(e) => {
                // Not kept (too many devices): the session is as it was, and may try again.
                st.sessions.unmigrate(&id, &marked);
                return Err(e);
            }
        };
        if st.sessions.registration(&id).as_ref() != Some(&registration) {
            return Err(denied());
        }
        st.global.note("door.device-migrated", &line);
        return Ok(Json(json!({ "sessionId": id, "now": now_secs() })).into_response());
    }
    let Some(approved) = door.registration(&local, &device.key) else {
        let line = format!("New device wants in: {local} · {} · {}", device.device, device.place);
        if door.devices.wait(device)? {
            st.global.note("door.device-request", &line);
        }
        return Ok((StatusCode::ACCEPTED, Json(json!({ "pending": true }))).into_response());
    };
    let started = st.sessions.start_door(&device.device, &local, &device.place, &approved.id).map_err(|_| unavailable())?;
    let new = door.first_signin_from(&visitor.0);
    st.global.note("door.signin", &signin_line(&visitor.0, &visitor.1, new, &local, &device.device));
    let mut answer = json!({ "sessionId": started.view.id, "castle": door.config.name, "now": now_secs() });
    if challenge.purpose.starts_with("browser\n") {
        answer["next"] = json!(challenge.next);
        let cookie = format!("{COOKIE}={}; Path=/{}/; Max-Age={}; HttpOnly; Secure; SameSite=Strict", started.secret, door.config.name, crate::sessions::DOOR_LONGEST.as_secs());
        Ok(([(header::SET_COOKIE, cookie)], Json(answer)).into_response())
    } else {
        answer["session"] = json!(started.secret);
        answer["person"] = json!({ "id": local, "name": st.people.get(&local).map(|p| p.name).unwrap_or_default() });
        answer["grants"] = json!(grants_of(&st, &local));
        Ok(Json(answer).into_response())
    }
}

fn signed_out() -> Response {
    refuse(StatusCode::UNAUTHORIZED, crate::SIGNED_OUT)
}

/// The answer to a session that is no longer good. `expired` is added when time alone ended it
/// and its device may still come in: the app then goes back in by itself. Without it (signed
/// out from another device, the device or the way in taken back, or not known) the person signs
/// in again (app store.svelte.js `lostSession`).
fn ended(st: &AppState, door: &Door, secret: &str) -> Response {
    match st.sessions.ran_out_door(secret) {
        Some((person, registration)) if door.allows_device(&person, &registration) => {
            (StatusCode::UNAUTHORIZED, Json(json!({ "error": crate::SIGNED_OUT, "expired": true }))).into_response()
        }
        _ => signed_out(),
    }
}

/// Whether a call carries a door session on an allowed device, without counting as a use of
/// it: for the page itself, which a browser asks for with nothing but its cookie.
pub(super) fn has_session(st: &AppState, door: &Door, headers: &HeaderMap) -> bool {
    door_secret(headers).and_then(|(secret, _)| st.sessions.inspect_door(&secret)).is_some_and(|session| door.session_key(st, &session).is_some())
}

/// Every call with a door session passes here before anything reads it: the session must be
/// on an allowed device, and the call must be that device's own.
///
/// `Castle-Proof` is `<secs>.<nonce>.<sha256(body)>.<signature>` over
/// `castle-request-v1\n<session id>\n<secs>\n<nonce>\n<METHOD>\n<path?query>\n<sha256(body)>`.
/// The body is read and its hash compared before the call goes on, so nothing between the
/// device and the box can change what was asked or send it twice. A call the sealed channel
/// already proved (`Proven`) is taken as it is. (No header is signed: none a door session
/// sends changes what it may do. Master is a switch kept on the box, per session.)
///
/// The session is not counted as used until this passes: a session read on the way and sent
/// without its device does not even stay alive.
pub(super) async fn authenticated(st: &AppState, door: &Door, req: Request) -> Result<Request, Response> {
    let (secret, _) = door_secret(req.headers()).ok_or_else(signed_out)?;
    let session = st.sessions.inspect_door(&secret).ok_or_else(|| ended(st, door, &secret))?;
    let key = door.session_key(st, &session).ok_or_else(signed_out)?;
    if let Some(proven) = proven_device(&req) {
        return if proven == key { Ok(req) } else { Err(signed_out()) };
    }
    let header = req.headers().get(PROOF).and_then(|h| h.to_str().ok()).ok_or_else(signed_out)?;
    let fields: Vec<&str> = header.split('.').collect();
    let [at, nonce, hash, signature] = fields.as_slice() else { return Err(signed_out()) };
    let lower_hex = |text: &str| text.bytes().all(|c| c.is_ascii_digit() || (b'a'..=b'f').contains(&c));
    if nonce.len() != 32 || !lower_hex(nonce) || hash.len() != 64 || !lower_hex(hash) || at.is_empty() || at.len() > 12 || !at.bytes().all(|c| c.is_ascii_digit()) {
        return Err(signed_out());
    }
    let at_secs = at.parse::<u64>().map_err(|_| signed_out())?;
    let uri = req.extensions().get::<axum::extract::OriginalUri>().map(|u| &u.0).unwrap_or(req.uri()).path_and_query().map(|pq| pq.as_str().to_string()).ok_or_else(signed_out)?;
    let message = format!("{REQUEST_LABEL}\n{}\n{at}\n{nonce}\n{}\n{uri}\n{hash}", session.id, req.method());
    if !verify(&key, message.as_bytes(), signature) {
        return Err(signed_out());
    }
    let now = now_secs();
    if now.abs_diff(at_secs) > REQUEST_SKEW {
        // The device's clock is off: it is told the box's time, and signs again with it.
        let mut res = signed_out();
        if let Ok(value) = HeaderValue::from_str(&now.to_string()) {
            res.headers_mut().insert(TIME_HEADER, value);
        }
        return Err(res);
    }
    if !door.devices.once(nonce, at_secs) {
        return Err(signed_out());
    }
    let hash = hash.to_string();
    let (mut parts, body) = req.into_parts();
    parts.headers.remove(PROOF);
    let limit = if parts.method == Method::PUT || is_app_path(&door.config.name, parts.uri.path()) { MAX_DOOR_UPLOAD as usize } else { crate::MAX_RECORDED_BODY.max(MAX_BODY) };
    let bytes = axum::body::to_bytes(body, limit).await.map_err(|_| refuse(StatusCode::PAYLOAD_TOO_LARGE, "request too large"))?;
    if digest(&bytes) != hash {
        return Err(signed_out());
    }
    Ok(Request::from_parts(parts, Body::from(bytes)))
}

/// What kind of thing a call was, for the record. Never the address itself: no file name,
/// no search, no link.
fn category(path: &str) -> &'static str {
    let part = path.strip_prefix("api/v1/").unwrap_or(path).split('/').next().unwrap_or("");
    match part {
        "enter" | "prove" | "me" | "session" | "signout" | "handoff" => "Sign-in",
        "door" | "security" | "people" | "sessions" | "master" | "lock" => "Security",
        "apps" => "Apps",
        "media" | "theater" | "music" => "Media",
        "list" | "file" | "thumb" | "download" | "upload" | "stat" | "folder" | "search" | "trash" | "move" | "rename" | "mkdir" | "star" | "spaces" | "share" => "Files",
        "host" | "setup" | "system" | "box" | "network" | "downloads" | "torrents" => "Box",
        "" | "assets" | "hello" | "door.js" | "door.css" | "door-wait.js" => "Page",
        _ => "Other",
    }
}

/// Around everything else on the door, so a call refused before it reached anything (a bad
/// edge signature, too many calls, no such address) is in the record too.
pub(super) async fn audit(State(st): State<Shared>, mut req: Request, next: Next) -> Response {
    let Some(door) = st.door.clone() else { return next.run(req).await };
    let path = req.uri().path().strip_prefix(&format!("/{}/", door.config.name)).unwrap_or("unknown").to_string();
    // The sealed exchange carries one call inside it: that call is recorded (seal.rs
    // `dispatch` runs it through this same layer), not the envelope.
    if path == "api/v1/seal" && req.method() == Method::POST {
        return next.run(req).await;
    }
    let kind = category(&path);
    let actor = Actor::default();
    // A play or download link is its session's: it dies with the device.
    let link = if let Some(rest) = path.strip_prefix("api/v1/media/") {
        st.theater.ticket_owner(rest.split('/').next().unwrap_or(""))
    } else if let Some(ticket) = path.strip_prefix("api/v1/download/") {
        st.downloads.get(ticket).map(|d| d.owner)
    } else if let Some(ticket) = path.strip_prefix("api/v1/lock/open/") {
        st.lock.ticket_owner(ticket)
    } else {
        None
    };
    let session = match &link {
        Some(id) => st.sessions.get(id).filter(|s| s.door),
        None => door_secret(req.headers()).and_then(|(secret, _)| st.sessions.inspect_door(&secret)),
    };
    if let Some(session) = &session {
        actor.set(&session.person, &session.device);
    }
    // A call inside the sealed channel never passed `guard`: its place came with it.
    if let Some(EdgeVisitor(from, place)) = req.extensions().get::<EdgeVisitor>() {
        actor.from(&at_place(from, place));
    }
    req.extensions_mut().insert(actor.clone());
    let res = if link.is_some() && session.as_ref().and_then(|s| door.session_key(&st, s)).is_none() { refuse(StatusCode::NOT_FOUND, "not found") } else { next.run(req).await };
    let waiting = kind == "Sign-in" && res.status() == StatusCode::ACCEPTED;
    let allowed = (res.status().is_success() || res.status().is_redirection()) && !waiting;
    let (person, device, place) = actor.0.lock().map(|a| a.clone()).unwrap_or_default();
    let recorder = st.clone();
    let _ = tokio::task::spawn_blocking(move || {
        if let Some(door) = &recorder.door {
            door.devices.record(kind, &person, &device, &place, allowed);
        }
    })
    .await;
    res
}

#[cfg(test)]
pub(crate) mod tests {
    use super::*;
    use crate::tests::{edge_req, test_box_with_door};
    use ring::{
        rand::SystemRandom,
        signature::{ECDSA_P256_SHA256_FIXED_SIGNING, EcdsaKeyPair, KeyPair},
    };
    use tower::ServiceExt;

    /// A device with a key of its own, signing as the apps do.
    pub struct Client(EcdsaKeyPair, Vec<u8>);

    impl Client {
        pub fn new() -> Self {
            let rng = SystemRandom::new();
            let alg = &ECDSA_P256_SHA256_FIXED_SIGNING;
            let made = EcdsaKeyPair::generate_pkcs8(alg, &rng).unwrap();
            Self(EcdsaKeyPair::from_pkcs8(alg, made.as_ref(), &rng).unwrap(), made.as_ref().to_vec())
        }

        /// The private key as PKCS#8 (for the app's own client run by a test, door/seal_tests.rs).
        pub fn pkcs8(&self) -> &[u8] {
            &self.1
        }

        /// A signature over raw bytes (the sealed channel's device proof), hex r||s.
        pub fn sign_bytes(&self, bytes: &[u8]) -> String {
            hex(self.0.sign(&SystemRandom::new(), bytes).unwrap().as_ref())
        }

        /// The signature /prove wants for `nonce`.
        pub fn sign_in(&self, castle: &str, mode: &str, ticket: &str, nonce: &str) -> String {
            self.sign(&format!("{SIGN_IN_LABEL}\n{castle}\n{mode}\n{}\n{}\n{nonce}", digest(ticket.as_bytes()), self.key()))
        }

        pub fn key(&self) -> String {
            hex(self.0.public_key().as_ref())
        }

        fn sign(&self, text: &str) -> String {
            hex(self.0.sign(&SystemRandom::new(), text.as_bytes()).unwrap().as_ref())
        }

        /// Allows this device for `person` straight away, as an Owner's Allow would.
        pub fn trust(&self, st: &Shared, person: &str) -> String {
            st.door.as_ref().unwrap().trust(Device::new(person, self.key(), "Phone".into(), String::new()), person, "test").unwrap()
        }

        pub fn proof(&self, session: &str, method: &str, path: &str, body: &str) -> String {
            self.proof_at(session, method, path, body, now_secs())
        }

        pub fn proof_at(&self, session: &str, method: &str, path: &str, body: &str, at: u64) -> String {
            let nonce = random_hex(16);
            let hash = digest(body.as_bytes());
            let signature = self.sign(&format!("{REQUEST_LABEL}\n{session}\n{at}\n{nonce}\n{method}\n{path}\n{hash}"));
            format!("{at}.{nonce}.{hash}.{signature}")
        }

        /// The first half of a sign-in, answered: what to send to /prove.
        pub async fn begin(&self, st: &Shared, key: &[u8], mode: &str, ticket: &str, auth: &str) -> Value {
            let res = post(st, key, "enter", json!({ "mode": mode, "t": ticket, "publicKey": self.key(), "next": "/home/apps/money24/desk" }), auth).await;
            assert_eq!(res.status(), StatusCode::OK, "{mode} challenge");
            let nonce = body(res).await["nonce"].as_str().unwrap().to_string();
            let signature = self.sign(&format!("{SIGN_IN_LABEL}\nhome\n{mode}\n{}\n{}\n{nonce}", digest(ticket.as_bytes()), self.key()));
            json!({ "nonce": nonce, "signature": signature })
        }

        pub async fn enter(&self, st: &Shared, key: &[u8], mode: &str, ticket: &str) -> Response {
            let proof = self.begin(st, key, mode, ticket, "").await;
            post(st, key, "prove", proof, "").await
        }
    }

    pub async fn body(res: Response) -> Value {
        serde_json::from_slice(&axum::body::to_bytes(res.into_body(), 1 << 20).await.unwrap()).unwrap()
    }

    async fn post(st: &Shared, key: &[u8], path: &str, data: Value, auth: &str) -> Response {
        let mut req = edge_req(key, "POST", &format!("/home/api/v1/{path}")).header(header::CONTENT_TYPE, "application/json");
        if !auth.is_empty() {
            req = req.header(header::AUTHORIZATION, format!("Bearer {auth}"));
        }
        router(st.clone()).oneshot(req.body(Body::from(data.to_string())).unwrap()).await.unwrap()
    }

    /// A call on the private router, from the computer itself.
    async fn private(st: &Shared, token: &str, method: &str, path: &str, data: Option<Value>) -> Response {
        let req = Request::builder().method(method).uri(format!("/api/v1{path}")).header(header::HOST, "127.0.0.1").header(header::AUTHORIZATION, format!("Bearer {token}")).header(header::CONTENT_TYPE, "application/json");
        let body = data.map(|d| Body::from(d.to_string())).unwrap_or_else(Body::empty);
        crate::router(st.clone(), None).oneshot(req.body(body).unwrap()).await.unwrap()
    }

    /// A signed call through the door, as the app makes it.
    async fn call(st: &Shared, key: &[u8], client: &Client, token: &str, session: &str, method: &str, path: &str, data: &str) -> Response {
        let uri = format!("/home/api/v1{path}");
        let req = edge_req(key, method, &uri).header(header::AUTHORIZATION, format!("Bearer {token}")).header(header::CONTENT_TYPE, "application/json").header(PROOF, client.proof(session, method, &uri, data));
        router(st.clone()).oneshot(req.body(Body::from(data.to_string())).unwrap()).await.unwrap()
    }

    async fn get_me(st: &Shared, key: &[u8], token: &str, proof: &str) -> Response {
        let mut req = edge_req(key, "GET", "/home/api/v1/me").header(header::AUTHORIZATION, format!("Bearer {token}"));
        if !proof.is_empty() {
            req = req.header(PROOF, proof);
        }
        router(st.clone()).oneshot(req.body(Body::empty()).unwrap()).await.unwrap()
    }

    fn scratch(name: &str) -> PathBuf {
        std::env::temp_dir().join(format!("castle-{name}-{}", random_hex(8)))
    }

    fn ticket(key: &[u8], cloud: &str) -> String {
        mint_test_ticket(key, "home", cloud, &random_hex(16), now_secs() + 60, true)
    }

    /// An allowed device signed in through the door: (bearer, session id).
    async fn signed_in(st: &Shared, key: &[u8], client: &Client, cloud: &str) -> (String, String) {
        let res = client.enter(st, key, "app", &ticket(key, cloud)).await;
        assert_eq!(res.status(), StatusCode::OK);
        let answer = body(res).await;
        (answer["session"].as_str().unwrap().to_string(), answer["sessionId"].as_str().unwrap().to_string())
    }

    #[test]
    fn code_of_matches_the_apps() {
        // app/src/lib/device-key.test.js computes the same code for the same key.
        let key = format!("04{}{}", "11".repeat(32), "22".repeat(32));
        assert_eq!(code_of(&key), "TTB2-Y6AE-YD1E-16NJ");
        assert_ne!(code_of(&key), code_of(&format!("04{}{}", "11".repeat(32), "23".repeat(32))));
    }

    #[test]
    fn a_signature_is_checked_as_webcrypto_writes_it() {
        let client = Client::new();
        let key = client.key();
        assert!(valid_key(&key));
        let signature = client.sign("hello");
        assert!(verify(&key, b"hello", &signature));
        assert!(!verify(&key, b"hellp", &signature));
        assert!(!verify(&Client::new().key(), b"hello", &signature));
        assert!(!verify(&key, b"hello", &signature[..126]));
        assert!(!verify(&key.to_uppercase(), b"hello", &signature));
        assert!(!verify(&format!("02{}", &key[2..66]), b"hello", &signature), "compressed keys are not taken");
        assert_eq!(code_of(&key).len(), 19);
        // One made by WebCrypto itself (Node's, as app/src/lib/device-key.js signs): the raw
        // 65-byte key and the 64-byte r || s signature are taken as they come.
        let web_key = "04390b59690ccfb8f3114627317857c005142faeb9662ac0aff34175665711a0efd414b848244063dd0fc8e804e67c635981e9691f73f1ce5d19166753de707146";
        let web_signature = "b9b31685ecfba97f451462cca0976cc5b0e7cf1eddaa4e45ba8f3c9c81684f974290f52a34e3cabeedf51d1dc6939cd2a8b2372608ddb7883b4eab27fde78cbc";
        assert!(verify(web_key, b"castle-device-v1\nhome", web_signature));
        assert!(!verify(web_key, b"castle-device-v1\nhomf", web_signature));
    }

    #[tokio::test]
    async fn relay_cannot_admit_a_device_or_reuse_its_proofs() {
        let root = scratch("device");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        door.remember("cloud-owner", Some(people::OWNER)).unwrap();
        let client = Client::new();
        // A ticket with no key is nothing; a good ticket with the wrong signature is nothing.
        assert_eq!(post(&st, &key, "enter", json!({ "t": ticket(&key, "cloud-owner") }), "").await.status(), 403);
        let proof = client.begin(&st, &key, "app", &ticket(&key, "cloud-owner"), "").await;
        let mut forged = proof.clone();
        forged["signature"] = json!(Client::new().sign("not this challenge"));
        assert_eq!(post(&st, &key, "prove", forged, "").await.status(), 403);
        assert_eq!(post(&st, &key, "prove", proof, "").await.status(), 403, "a challenge is asked once");
        // A valid ticket and a valid signature from a device nobody allowed: it waits, with nothing.
        let res = client.enter(&st, &key, "app", &ticket(&key, "cloud-owner")).await;
        assert_eq!(res.status(), 202);
        assert_eq!(res.headers().get(DEVICES_HEADER).unwrap(), "1", "the apps can tell this box from one that knows no devices");
        assert!(body(res).await.get("session").is_none());
        assert!(st.sessions.list(None).is_empty());
        // The Owner, on the castle computer, sees it and allows it.
        let owner = st.sessions.start("Local", people::OWNER, None).unwrap();
        let listed = body(private(&st, &owner.secret, "GET", "/door/devices", None).await).await;
        assert_eq!(listed["pending"].as_array().unwrap().len(), 1);
        assert_eq!(listed["pending"][0]["code"], code_of(&client.key()));
        assert_eq!(listed["pending"][0]["place"], "203.0.113.42");
        let id = listed["pending"][0]["id"].as_str().unwrap().to_string();
        let action = |action: &str| json!({ "action": action, "id": id, "person": "owner" });
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(action("allow"))).await.status(), 200);
        let proof = client.begin(&st, &key, "app", &ticket(&key, "cloud-owner"), "").await;
        let res = post(&st, &key, "prove", proof.clone(), "").await;
        assert_eq!(res.status(), 200);
        let result = body(res).await;
        assert_eq!(post(&st, &key, "prove", proof, "").await.status(), 403);
        let token = result["session"].as_str().unwrap();
        let sid = result["sessionId"].as_str().unwrap();
        // The session alone opens nothing; a proof for another address opens nothing; a proof works once.
        assert_eq!(get_me(&st, &key, token, "").await.status(), 401);
        assert_eq!(get_me(&st, &key, token, &client.proof(sid, "GET", "/home/api/v1/list", "")).await.status(), 401);
        assert_eq!(get_me(&st, &key, token, &Client::new().proof(sid, "GET", "/home/api/v1/me", "")).await.status(), 401, "another device's key");
        let signed = client.proof(sid, "GET", "/home/api/v1/me", "");
        assert_eq!(get_me(&st, &key, token, &signed).await.status(), 200);
        assert_eq!(get_me(&st, &key, token, &signed).await.status(), 401, "sent twice");
        // What was signed cannot be swapped for something else on the way.
        let approval = action("allow").to_string();
        let swapped = action("revoke");
        let req = edge_req(&key, "POST", "/home/api/v1/door/devices")
            .header(header::AUTHORIZATION, format!("Bearer {token}"))
            .header(header::CONTENT_TYPE, "application/json")
            .header(PROOF, client.proof(sid, "POST", "/home/api/v1/door/devices", &approval));
        assert_eq!(router(st.clone()).oneshot(req.body(Body::from(swapped.to_string())).unwrap()).await.unwrap().status(), 401);
        // Revoked: the session is over at once, and the device waits again.
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(action("revoke"))).await.status(), 200);
        assert!(!st.sessions.alive_id(sid));
        assert_eq!(get_me(&st, &key, token, &client.proof(sid, "GET", "/home/api/v1/me", "")).await.status(), 401);
        assert_eq!(client.enter(&st, &key, "app", &ticket(&key, "cloud-owner")).await.status(), 202);
        // All of it is in the record, the refusals as refusals.
        let listed = body(private(&st, &owner.secret, "GET", "/door/devices", None).await).await;
        let refused: i64 = listed["recent"].as_array().unwrap().iter().filter(|line| line["allowed"] == false && line["person"] == "owner").map(|line| line["count"].as_i64().unwrap()).sum();
        assert!(refused >= 5, "{listed}");
        assert!(listed["recent"].as_array().unwrap().iter().any(|line| line["allowed"] == true && line["category"] == "Sign-in"));
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn the_owner_adds_their_own_device_only_from_a_private_way_in() {
        let root = scratch("enroll");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        door.remember("cloud-owner", Some(people::OWNER)).unwrap();
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        door.remember("cloud-sam", Some("sam")).unwrap();
        let phone = Client::new();
        // On the private router the Owner's device is theirs at once, with nobody asked.
        let owner = st.sessions.start("Castle app on Windows", people::OWNER, None).unwrap();
        let enroll = |client: &Client| json!({ "publicKey": client.key() });
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices/enroll", Some(enroll(&phone))).await.status(), 200);
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices/enroll", Some(enroll(&phone))).await.status(), 200, "again changes nothing");
        assert_eq!(door.kept.lock().unwrap().devices.len(), 1);
        let (token, sid) = signed_in(&st, &key, &phone, "cloud-owner").await;
        assert_eq!(call(&st, &key, &phone, &token, &sid, "GET", "/me", "").await.status(), 200);
        // Through the door nobody adds a device this way: not even the Owner's own session.
        let other = Client::new();
        assert_eq!(call(&st, &key, &phone, &token, &sid, "POST", "/door/devices/enroll", &enroll(&other).to_string()).await.status(), 403);
        // A member signing in at home after the upgrade does not add their own either.
        let sam = st.sessions.start("Laptop", "sam", None).unwrap();
        assert_eq!(private(&st, &sam.secret, "POST", "/door/devices/enroll", Some(enroll(&other))).await.status(), 403);
        assert_eq!(other.enter(&st, &key, "app", &ticket(&key, "cloud-sam")).await.status(), 202);
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn admins_allow_members_and_members_see_only_their_own() {
        let root = scratch("roles");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        st.people.add("Ann", "ann-password-1", people::ADMIN).unwrap();
        st.people.add("Bo", "bo-password-12", people::MEMBER).unwrap();
        for (cloud, local) in [("cloud-owner", people::OWNER), ("cloud-sam", "sam"), ("cloud-ann", "ann"), ("cloud-bo", "bo")] {
            door.remember(cloud, Some(local)).unwrap();
        }
        // Ann, an admin on an allowed device, comes in through the door.
        let ann = Client::new();
        ann.trust(&st, "ann");
        let (ann_token, ann_sid) = signed_in(&st, &key, &ann, "cloud-ann").await;
        // Sam's new phone, the Owner's new laptop and another admin's device all wait.
        let (sam, owner_laptop) = (Client::new(), Client::new());
        assert_eq!(sam.enter(&st, &key, "app", &ticket(&key, "cloud-sam")).await.status(), 202);
        assert_eq!(owner_laptop.enter(&st, &key, "app", &ticket(&key, "cloud-owner")).await.status(), 202);
        let listed = body(call(&st, &key, &ann, &ann_token, &ann_sid, "GET", "/door/devices", "").await).await;
        let pending = listed["pending"].as_array().unwrap();
        assert_eq!(pending.len(), 1, "an admin is asked about members only: {listed}");
        assert_eq!(pending[0]["person"], "sam");
        let waiting = door.devices.waiting.lock().unwrap().clone();
        let id_of = |person: &str| waiting.iter().find(|d| d.person == person).unwrap().id.clone();
        // An admin may not allow the Owner's device, even knowing its id.
        let allow = |person: &str| json!({ "action": "allow", "id": id_of(person), "person": person }).to_string();
        assert_eq!(call(&st, &key, &ann, &ann_token, &ann_sid, "POST", "/door/devices", &allow("owner")).await.status(), 403);
        assert_eq!(call(&st, &key, &ann, &ann_token, &ann_sid, "POST", "/door/devices", &allow("sam")).await.status(), 200);
        assert_eq!(call(&st, &key, &ann, &ann_token, &ann_sid, "POST", "/door/devices", &allow("sam")).await.status(), 410, "it waits no more");
        let (sam_token, sam_sid) = signed_in(&st, &key, &sam, "cloud-sam").await;
        // Sam sees his own device and his own calls: nobody else's, and nobody waiting.
        let bo = Client::new();
        let bo_device = bo.trust(&st, "bo");
        let mine = body(call(&st, &key, &sam, &sam_token, &sam_sid, "GET", "/door/devices", "").await).await;
        let devices = mine["devices"].as_array().unwrap();
        assert_eq!(devices.len(), 1);
        assert_eq!((devices[0]["person"].as_str(), devices[0]["current"].as_bool(), devices[0]["by"].as_str()), (Some("sam"), Some(true), Some("ann")));
        assert!(mine["pending"].as_array().unwrap().is_empty());
        assert!(mine["recent"].as_array().unwrap().iter().all(|line| line["person"] == "sam"), "{mine}");
        // He cannot allow, nor revoke someone else's; he can revoke his own, which signs it out.
        assert_eq!(call(&st, &key, &sam, &sam_token, &sam_sid, "POST", "/door/devices", &allow("owner")).await.status(), 403);
        let revoke = |id: &str, person: &str| json!({ "action": "revoke", "id": id, "person": person }).to_string();
        assert_eq!(call(&st, &key, &sam, &sam_token, &sam_sid, "POST", "/door/devices", &revoke(&bo_device, "bo")).await.status(), 403);
        let own = devices[0]["id"].as_str().unwrap();
        assert_eq!(call(&st, &key, &sam, &sam_token, &sam_sid, "POST", "/door/devices", &revoke(own, "sam")).await.status(), 200);
        assert_eq!(call(&st, &key, &sam, &sam_token, &sam_sid, "GET", "/me", "").await.status(), 401);
        assert_eq!(door.kept.lock().unwrap().devices.iter().filter(|d| d.person == "sam").count(), 0);
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn sessions_from_before_the_upgrade_a_member_keeps_and_an_owner_does_not() {
        let root = scratch("migrate");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        door.remember("cloud-owner", Some(people::OWNER)).unwrap();
        door.remember("cloud-sam", Some("sam")).unwrap();
        // Two door sessions as a box from before kept them: no device with either.
        let old_sam = st.sessions.start_door("iPhone Safari", "sam", "", "").unwrap();
        let old_owner = st.sessions.start_door("Castle app, Windows", people::OWNER, "", "").unwrap();
        st.sessions.forget_registration(&old_sam.view.id);
        st.sessions.forget_registration(&old_owner.view.id);
        // Neither opens anything as it is.
        let device = Client::new();
        assert_eq!(get_me(&st, &key, &old_sam.secret, "").await.status(), 401);
        assert_eq!(get_me(&st, &key, &old_sam.secret, &device.proof(&old_sam.view.id, "GET", "/home/api/v1/me", "")).await.status(), 401);
        // The member's device registers its key with the live session, once.
        let proof = device.begin(&st, &key, "migrate", "", &old_sam.secret).await;
        let res = post(&st, &key, "prove", proof, &old_sam.secret).await;
        assert_eq!(res.status(), 200);
        assert_eq!(body(res).await["sessionId"], old_sam.view.id);
        assert_eq!(call(&st, &key, &device, &old_sam.secret, &old_sam.view.id, "GET", "/me", "").await.status(), 200);
        let kept = door.kept.lock().unwrap().devices.clone();
        assert_eq!((kept.len(), kept[0].person.as_str(), kept[0].by.as_str()), (1, "sam", "kept from before"));
        // A second key for the same old session is refused: whoever read the session on its
        // way cannot add a device of their own after the person's.
        let thief = Client::new();
        let res = post(&st, &key, "enter", json!({ "mode": "migrate", "publicKey": thief.key() }), &old_sam.secret).await;
        assert_eq!(res.status(), 403);
        // The Owner's old session keeps nothing: it is allowed afresh, from a trusted way in.
        let res = post(&st, &key, "enter", json!({ "mode": "migrate", "publicKey": device.key() }), &old_owner.secret).await;
        assert_eq!(res.status(), 403);
        assert_eq!(get_me(&st, &key, &old_owner.secret, &device.proof(&old_owner.view.id, "GET", "/home/api/v1/me", "")).await.status(), 401);
        let laptop = Client::new();
        assert_eq!(laptop.enter(&st, &key, "app", &ticket(&key, "cloud-owner")).await.status(), 202);
        // A session made after the upgrade never migrates, member or not.
        let fresh = Client::new();
        fresh.trust(&st, "sam");
        let (token, _) = signed_in(&st, &key, &fresh, "cloud-sam").await;
        assert_eq!(post(&st, &key, "enter", json!({ "mode": "migrate", "publicKey": thief.key() }), &token).await.status(), 403);
        // At home, a member's session from before adds the device in their hand, once.
        let home = st.sessions.start("Laptop", "sam", None).unwrap();
        st.sessions.forget_registration(&home.view.id);
        let (first, second) = (Client::new(), Client::new());
        assert_eq!(private(&st, &home.secret, "POST", "/door/devices/enroll", Some(json!({ "publicKey": first.key() }))).await.status(), 200);
        assert_eq!(private(&st, &home.secret, "POST", "/door/devices/enroll", Some(json!({ "publicKey": second.key() }))).await.status(), 403);
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_full_device_list_bricks_no_session_and_loses_no_waiting_device() {
        let root = scratch("full");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        st.people.add("Sam", "sam-password-1", people::MEMBER).unwrap();
        door.remember("cloud-sam", Some("sam")).unwrap();
        door.remember("cloud-owner", Some(people::OWNER)).unwrap();
        for _ in 0..MAX_DEVICES_EACH {
            Client::new().trust(&st, "sam");
            Client::new().trust(&st, people::OWNER);
        }
        // A session from before: its device cannot be kept now, and the session stays as it was.
        let old_sam = st.sessions.start_door("iPhone Safari", "sam", "", "").unwrap();
        st.sessions.forget_registration(&old_sam.view.id);
        let device = Client::new();
        let proof = device.begin(&st, &key, "migrate", "", &old_sam.secret).await;
        assert_eq!(post(&st, &key, "prove", proof, &old_sam.secret).await.status(), 409);
        // At home too.
        let home = st.sessions.start("Laptop", "sam", None).unwrap();
        st.sessions.forget_registration(&home.view.id);
        assert_eq!(private(&st, &home.secret, "POST", "/door/devices/enroll", Some(json!({ "publicKey": Client::new().key() }))).await.status(), 409);
        // One revoked: both sessions keep their device after all.
        let first = door.kept.lock().unwrap().devices.iter().find(|d| d.person == "sam").unwrap().id.clone();
        let owner = st.sessions.start("Local", people::OWNER, None).unwrap();
        let revoke = json!({ "action": "revoke", "id": first, "person": "sam" });
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(revoke)).await.status(), 200);
        let proof = device.begin(&st, &key, "migrate", "", &old_sam.secret).await;
        assert_eq!(post(&st, &key, "prove", proof, &old_sam.secret).await.status(), 200, "the session was not used up");
        let second = door.kept.lock().unwrap().devices.iter().find(|d| d.person == "sam" && d.key != device.key()).unwrap().id.clone();
        let revoke = json!({ "action": "revoke", "id": second, "person": "sam" });
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(revoke)).await.status(), 200);
        assert_eq!(private(&st, &home.secret, "POST", "/door/devices/enroll", Some(json!({ "publicKey": Client::new().key() }))).await.status(), 200);
        // A waiting device the Owner cannot allow yet (their list is full) keeps waiting.
        let laptop = Client::new();
        assert_eq!(laptop.enter(&st, &key, "app", &ticket(&key, "cloud-owner")).await.status(), 202);
        let listed = body(private(&st, &owner.secret, "GET", "/door/devices", None).await).await;
        let id = listed["pending"][0]["id"].as_str().unwrap().to_string();
        let allow = json!({ "action": "allow", "id": id, "person": "owner" });
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(allow.clone())).await.status(), 409);
        let listed = body(private(&st, &owner.secret, "GET", "/door/devices", None).await).await;
        assert_eq!(listed["pending"][0]["id"], id, "still waiting");
        let one = door.kept.lock().unwrap().devices.iter().find(|d| d.person == people::OWNER).unwrap().id.clone();
        let revoke = json!({ "action": "revoke", "id": one, "person": "owner" });
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(revoke)).await.status(), 200);
        assert_eq!(private(&st, &owner.secret, "POST", "/door/devices", Some(allow)).await.status(), 200);
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_wrong_clock_is_told_the_time_and_a_sealed_call_needs_no_proof() {
        let root = scratch("clock");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        door.remember("cloud-owner", Some(people::OWNER)).unwrap();
        let client = Client::new();
        client.trust(&st, people::OWNER);
        let (token, sid) = signed_in(&st, &key, &client, "cloud-owner").await;
        let me = |proof: String| {
            let (st, key, token) = (st.clone(), key.clone(), token.clone());
            async move { get_me(&st, &key, &token, &proof).await }
        };
        // Ten minutes slow: refused, with the box's time for the device to sign again with.
        let slow = me(client.proof_at(&sid, "GET", "/home/api/v1/me", "", now_secs() - 600)).await;
        assert_eq!(slow.status(), 401);
        let told: u64 = slow.headers().get(TIME_HEADER).unwrap().to_str().unwrap().parse().unwrap();
        assert!(told.abs_diff(now_secs()) <= 2);
        assert_eq!(me(client.proof_at(&sid, "GET", "/home/api/v1/me", "", told)).await.status(), 200);
        // Someone without the key learns nothing about the time.
        let stranger = me(Client::new().proof_at(&sid, "GET", "/home/api/v1/me", "", now_secs() - 600)).await;
        assert!(stranger.headers().get(TIME_HEADER).is_none());
        // A little off is fine.
        assert_eq!(me(client.proof_at(&sid, "GET", "/home/api/v1/me", "", now_secs() - 200)).await.status(), 200);
        // The sealed channel's proof of the device stands in for Castle-Proof; another
        // device's channel does not carry this session.
        let sealed = |device: String| {
            let mut req = edge_req(&key, "GET", "/home/api/v1/me").header(header::AUTHORIZATION, format!("Bearer {token}")).body(Body::empty()).unwrap();
            req.extensions_mut().insert(Proven(device));
            req
        };
        assert!(authenticated(&st, door, sealed(client.key())).await.is_ok());
        assert!(authenticated(&st, door, sealed(Client::new().key())).await.is_err());
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[tokio::test]
    async fn a_device_shown_with_a_join_request_only_waits() {
        let root = scratch("join");
        let (st, key) = test_box_with_door(&root, DEFAULT_CLOUD, None);
        let door = st.door.as_ref().unwrap();
        door.remember("cloud-owner", Some(people::OWNER)).unwrap();
        let joining = Client::new();
        let join_ticket = |cloud: &str| mint_test_ticket_of(&key, "home", cloud, &random_hex(16), now_secs() + 60, Some("join"));
        // A join ticket never signs anyone in, and a sign-in ticket never joins.
        assert_eq!(post(&st, &key, "enter", json!({ "mode": "app", "t": join_ticket("cloud-mom"), "publicKey": joining.key() }), "").await.status(), 403);
        assert_eq!(post(&st, &key, "enter", json!({ "mode": "join", "t": ticket(&key, "cloud-owner"), "publicKey": joining.key() }), "").await.status(), 403);
        let res = joining.enter(&st, &key, "join", &join_ticket("cloud-mom")).await;
        assert_eq!(res.status(), 202);
        assert!(st.sessions.list(None).is_empty());
        let shown = door.devices.joiner("cloud-mom").unwrap();
        assert_eq!(shown["code"], code_of(&joining.key()));
        assert!(door.devices.joiner("cloud-dad").is_none());
        // It is not offered as a device of anyone on the box.
        let owner = st.sessions.start("Local", people::OWNER, None).unwrap();
        let listed = body(private(&st, &owner.secret, "GET", "/door/devices", None).await).await;
        assert!(listed["pending"].as_array().unwrap().is_empty());
        // Someone already let in does not join again.
        assert_eq!(post(&st, &key, "enter", json!({ "mode": "join", "t": join_ticket("cloud-owner"), "publicKey": joining.key() }), "").await.status(), 403);
        drop(st);
        let _ = std::fs::remove_dir_all(root);
    }

    #[test]
    fn the_record_counts_repeats_and_keeps_no_address() {
        let root = scratch("record");
        std::fs::create_dir_all(&root).unwrap();
        let access = Access::open(&root);
        for _ in 0..50 {
            access.record("Media", "sam", "iPhone Safari", "203.0.113.9 Dallas, US", true);
        }
        access.record("Files", "sam", "iPhone Safari", "203.0.113.9 Dallas, US", true);
        access.record("Files", "sam", "iPhone Safari", "203.0.113.9 Dallas, US", false);
        access.record("Sign-in", "owner", "Castle app", "198.51.100.7", true);
        let admin = Who { person: "owner".into(), admin: true, sealed: false, space: None, first: false, spaces: Vec::new(), master: false, shut: None, grants: None, door: false, mode: grants::Mode::Read, folder: None, on_root: false, removed: Vec::new() };
        let all = access.recent(&admin).unwrap();
        assert_eq!(all.len(), 4);
        assert_eq!((all[3]["category"].as_str(), all[3]["count"].as_i64()), (Some("Media"), Some(50)));
        let sam = Who { person: "sam".into(), admin: false, ..admin.clone() };
        assert_eq!(access.recent(&sam).unwrap().len(), 3);
        for (path, kind) in [("api/v1/file", "Files"), ("api/v1/media/abc123/sub/1", "Media"), ("api/v1/door/devices", "Security"), ("api/v1/lock/open/tkt1", "Security"), ("api/v1/enter", "Sign-in"), ("apps/money24/desk", "Apps"), ("", "Page"), ("unknown", "Other")] {
            assert_eq!(category(path), kind, "{path}");
        }
        // A number is good once, and still used after the box starts again.
        let nonce = random_hex(16);
        assert!(access.once(&nonce, now_secs()));
        assert!(!access.once(&nonce, now_secs()));
        drop(access);
        assert!(!Access::open(&root).once(&nonce, now_secs()));
        let _ = std::fs::remove_dir_all(root);
    }
}

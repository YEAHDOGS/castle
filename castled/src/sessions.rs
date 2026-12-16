//! Sessions: one per signed-in device, kept on the box.
//!
//! The box token is the key to the whole box. A device shows it once, when it connects (the
//! connect link, the Connect screen, or the desktop app asking its own box), and gets back a
//! session of its own. From then on the device sends only the session, and never keeps the
//! token.
//!
//! The box decides, on every request, whether a session is still good. A device cannot keep
//! itself signed in: signing out ends the session here, so a copy of it left in the page, in
//! the browser's history or on a stolen phone opens nothing afterwards. Security lists the
//! devices and can sign any of them out, or all of them at once. Replacing the box token
//! signs out every other device too.
//!
//! What is kept, in `.castle/sessions.json`: an id, the device's own name for itself, and
//! when the session began, was last used and will end. Never the session itself: only its
//! SHA-256, so the file is no use to someone who reads it.
//!
//! A session ends when it is signed out, after IDLE without use, and after LONGEST however
//! much it is used, whichever comes first.
//!
//! A session started through the public door (door.rs) is marked a door session when it is
//! made, and stays one: it opens the door's router only, never the private one, and the
//! private router's sessions never open the door. The mark is the box's own, kept with the
//! session; nothing a device sends can set or clear it.

use serde::{Deserialize, Serialize};
use std::collections::HashMap;
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// A device not used for this long is signed out.
pub const IDLE: Duration = Duration::from_secs(30 * 24 * 60 * 60);
/// A device is signed out this long after it signed in, however much it is used.
pub const LONGEST: Duration = Duration::from_secs(180 * 24 * 60 * 60);
/// A public-door session not used for this long is signed out.
pub const DOOR_IDLE: Duration = Duration::from_secs(2 * 60 * 60);
/// A public-door session ends this long after it started, however much it is used.
pub const DOOR_LONGEST: Duration = Duration::from_secs(24 * 60 * 60);
/// A sensitive app behind the door needs a door session younger than this.
pub const DOOR_SENSITIVE_MAX_AGE: Duration = Duration::from_secs(12 * 60 * 60);
/// The most devices signed in at once; the one used longest ago makes room for a new one.
const MAX_SESSIONS: usize = 64;
/// How stale "last used" may be in the file. It is exact in memory; the file is written
/// only this often for it, so a device in use does not write to the disk on every call.
const SEEN_WRITE_EVERY: Duration = Duration::from_secs(5 * 60);
/// Bytes of randomness in a session. Sixty-four hex characters.
const SECRET_BYTES: usize = 32;
/// A device's name is cut to this many characters.
const MAX_DEVICE_CHARS: usize = 80;
const UNNAMED: &str = "A device";
/// How many sessions that ran out are remembered, so their device can be told that is all it was.
const MAX_RAN_OUT: usize = 256;

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    /// SHA-256 of the session, in hex.
    hash: String,
    /// Who signed in on it (people.rs). Sessions from before accounts are the owner's.
    #[serde(default = "owner")]
    person: String,
    /// The person's space key, sealed under a key made from this session (space.rs), hex.
    /// Only the device holding the session can have it opened.
    #[serde(default)]
    space: String,
    device: String,
    created: u64,
    last_seen: u64,
    /// Started through the public door: valid on the door's router alone (door.rs).
    #[serde(default)]
    door: bool,
    /// The device this session signed in on, as the door knows it (door/devices.rs): its
    /// registration id. "" for a private session (never through castle.dogs.red). None only
    /// for a session a box from before device approval wrote.
    #[serde(default)]
    registration: Option<String>,
    /// Where it signed in from: "47.223.253.156 Dallas, US" (door sessions; empty before).
    #[serde(default, skip_serializing_if = "String::is_empty")]
    from: String,
}

/// What the door named its sessions before they carried the mark. Read once, when the file
/// is loaded, so sessions the door started before the mark existed stay door-scoped.
const DOOR_DEVICE_SUFFIX: &str = " (public door)";

/// A session as Security shows it. The session itself is never in it.
#[derive(Clone, Serialize, PartialEq, Debug)]
#[serde(rename_all = "camelCase")]
pub struct SessionView {
    pub id: String,
    pub person: String,
    pub device: String,
    pub created: u64,
    pub last_seen: u64,
    /// When it ends if nothing else ends it first.
    pub ends: u64,
    /// The session the asking device is using.
    pub current: bool,
    /// Started through the public door: it opens the door's router only.
    pub door: bool,
    /// The IP and place it signed in from, when known.
    pub from: String,
}

/// A new session: the secret goes to the device once, here, and is not kept.
pub struct Started {
    pub secret: String,
    pub view: SessionView,
}

pub struct Sessions {
    file: PathBuf,
    inner: Mutex<Inner>,
}

#[derive(Default)]
struct Inner {
    /// hash -> session
    by_hash: HashMap<String, Stored>,
    /// When the file was last written, in ms.
    written: u64,
    /// Sessions time alone ended, the newest last. In memory only. One that someone ended
    /// (signed out, taken back, the person removed) is never here, and leaves when that happens.
    ran_out: Vec<Stored>,
}

impl Inner {
    /// Takes out every session time has ended, and remembers the last of them.
    fn retire(&mut self, now: u64) {
        let dead: Vec<String> = self.by_hash.values().filter(|s| !alive(s, now)).map(|s| s.hash.clone()).collect();
        for hash in dead {
            self.ran_out.extend(self.by_hash.remove(&hash));
        }
        let over = self.ran_out.len().saturating_sub(MAX_RAN_OUT);
        self.ran_out.drain(..over);
    }

    /// Ends every session `gone` picks, the ones that had already run out included: nothing
    /// may come back by itself after someone ended it. Answers the ids of the live ones.
    fn end_where(&mut self, gone: impl Fn(&Stored) -> bool) -> Vec<String> {
        let ids = self.by_hash.values().filter(|s| gone(s)).map(|s| s.id.clone()).collect();
        self.by_hash.retain(|_, s| !gone(s));
        self.ran_out.retain(|s| !gone(s));
        ids
    }
}

fn owner() -> String {
    crate::people::OWNER.to_string()
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn ms(d: Duration) -> u64 {
    d.as_millis() as u64
}

fn sha256_hex(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

fn random_hex(bytes: usize) -> String {
    let mut buf = vec![0u8; bytes];
    getrandom::fill(&mut buf).expect("the operating system provides randomness");
    buf.iter().map(|b| format!("{b:02x}")).collect()
}

/// A device's name, as it gave it: one line, printable, not too long.
fn clean_device(raw: &str) -> String {
    let name: String = raw.chars().filter(|c| !c.is_control()).take(MAX_DEVICE_CHARS).collect();
    let name = name.trim();
    if name.is_empty() { UNNAMED.to_string() } else { name.to_string() }
}

fn ends_at(s: &Stored) -> u64 {
    let (idle, longest) = if s.door { (DOOR_IDLE, DOOR_LONGEST) } else { (IDLE, LONGEST) };
    (s.last_seen + ms(idle)).min(s.created + ms(longest))
}

fn alive(s: &Stored, now: u64) -> bool {
    now < ends_at(s)
}

fn view(s: &Stored, current: Option<&str>) -> SessionView {
    SessionView {
        id: s.id.clone(),
        person: s.person.clone(),
        device: s.device.clone(),
        created: s.created,
        last_seen: s.last_seen,
        ends: ends_at(s),
        current: current == Some(s.id.as_str()),
        door: s.door,
        from: s.from.clone(),
    }
}

impl Sessions {
    /// Reads the sessions kept at `file`. A file that is missing or cannot be read means
    /// nobody is signed in: every device connects again with the box token.
    pub fn open(file: PathBuf) -> Self {
        let now = now_ms();
        let list: Vec<Stored> = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let by_hash = list
            .into_iter()
            .map(|mut s| {
                s.door |= s.device.ends_with(DOOR_DEVICE_SUFFIX);
                (s.hash.clone(), s)
            })
            .collect();
        let mut inner = Inner { by_hash, written: now, ran_out: Vec::new() };
        inner.retire(now);
        Self { file, inner: Mutex::new(inner) }
    }

    /// Signs a device in as `person`: with the box token (the owner) or a person's own
    /// password (see main.rs).
    pub fn start(&self, device: &str, person: &str, space_key: Option<&crate::space::Key>) -> Result<Started, String> {
        self.begin(device, person, space_key, false, "", "")
    }

    /// Starts a door session (door.rs): valid on the public door's router only, never on the
    /// private one. It never carries a space key: a private space opens only on a device
    /// signed in with the person's password, at home.
    /// `from`: the IP and place it came from, kept for Security's device list.
    pub fn start_door(&self, device: &str, person: &str, from: &str, registration: &str) -> Result<Started, String> {
        let name: String = clean_device(device).chars().take(MAX_DEVICE_CHARS - DOOR_DEVICE_SUFFIX.len()).collect();
        let device = format!("{}{DOOR_DEVICE_SUFFIX}", name.trim_end());
        self.begin(&device, person, None, true, from, registration)
    }

    fn begin(&self, device: &str, person: &str, space_key: Option<&crate::space::Key>, door: bool, from: &str, registration: &str) -> Result<Started, String> {
        let now = now_ms();
        let secret = random_hex(SECRET_BYTES);
        let space = space_key.map(|key| crate::space::seal(&crate::space::key_from_session(&secret), key).iter().map(|b| format!("{b:02x}")).collect()).unwrap_or_default();
        let stored = Stored { id: random_hex(8), hash: sha256_hex(&secret), person: person.to_string(), space, device: clean_device(device), created: now, last_seen: now, door, registration: Some(registration.into()), from: from.chars().filter(|c| !c.is_control()).take(100).collect() };
        let shown = view(&stored, Some(&stored.id));
        let mut inner = self.lock()?;
        inner.retire(now);
        while inner.by_hash.len() >= MAX_SESSIONS {
            let Some(oldest) = inner.by_hash.values().min_by_key(|s| s.last_seen).map(|s| s.hash.clone()) else { break };
            inner.by_hash.remove(&oldest);
        }
        inner.by_hash.insert(stored.hash.clone(), stored);
        self.write(&mut inner, now)?;
        Ok(Started { secret, view: shown })
    }

    /// The id of the session `secret` names, who it belongs to, and their space key when the
    /// session carries one, if it is still good. Counts as a use.
    pub fn check(&self, secret: &str) -> Option<(String, String, Option<crate::space::Key>)> {
        if secret.len() != SECRET_BYTES * 2 {
            return None;
        }
        let hash = sha256_hex(secret);
        let now = now_ms();
        let mut inner = self.inner.lock().ok()?;
        let session = inner.by_hash.get_mut(&hash)?;
        if !alive(session, now) {
            inner.retire(now);
            let _ = self.write(&mut inner, now);
            return None;
        }
        session.last_seen = now;
        let space = (!session.space.is_empty())
            .then(|| (0..session.space.len()).step_by(2).map(|i| u8::from_str_radix(&session.space[i..i + 2], 16).ok()).collect::<Option<Vec<u8>>>())
            .flatten()
            .and_then(|sealed| crate::space::open(&crate::space::key_from_session(secret), &sealed))
            .and_then(|key| key.try_into().ok());
        let id = (session.id.clone(), session.person.clone(), space);
        if now.saturating_sub(inner.written) >= ms(SEEN_WRITE_EVERY) {
            let _ = self.write(&mut inner, now);
        }
        Some(id)
    }

    /// The door session `secret` names, if it is still good. Does not count as a use: a
    /// session read on its way and sent without its device's proof must not even stay alive
    /// (door/devices.rs checks the proof first, then `check` counts the use).
    pub fn inspect_door(&self, secret: &str) -> Option<SessionView> {
        if secret.len() != SECRET_BYTES * 2 {
            return None;
        }
        let inner = self.inner.lock().ok()?;
        inner.by_hash.get(&sha256_hex(secret)).filter(|s| s.door && alive(s, now_ms())).map(|s| view(s, None))
    }

    /// When `secret` names a door session that time alone ended (unused too long, or its day was
    /// over): whose it was, and the device registration it was bound to. None for one that was
    /// signed out or taken back, and for anything the box does not know. Opens nothing: it only
    /// lets the door say which of the two it was (door/devices.rs `ended`).
    pub fn ran_out_door(&self, secret: &str) -> Option<(String, String)> {
        if secret.len() != SECRET_BYTES * 2 {
            return None;
        }
        let hash = sha256_hex(secret);
        let now = now_ms();
        let inner = self.inner.lock().ok()?;
        let old = inner.by_hash.get(&hash).filter(|s| !alive(s, now)).or_else(|| inner.ran_out.iter().find(|s| s.hash == hash))?;
        old.door.then(|| (old.person.clone(), old.registration.clone().unwrap_or_default()))
    }

    /// The device registration a session is bound to: None for one from before device
    /// approval, "" for a private session, else the door's id for the device.
    pub fn registration(&self, id: &str) -> Option<String> {
        let inner = self.inner.lock().ok()?;
        inner.by_hash.values().find(|s| s.id == id && alive(s, now_ms()))?.registration.clone()
    }

    /// Binds a session from before device approval to a registration, once: it is refused for
    /// a session that has one. Checked and written under the one lock, so of two tries at the
    /// same moment one wins; if the write fails the session stays as it was.
    pub fn migrate(&self, id: &str, registration: &str) -> Result<(), String> {
        let mut inner = self.lock()?;
        let now = now_ms();
        let old = inner.by_hash.values_mut().find(|s| s.id == id && alive(s, now) && s.registration.is_none()).ok_or_else(|| "this session cannot keep its device".to_string())?;
        old.registration = Some(registration.into());
        let hash = old.hash.clone();
        let written = self.write(&mut inner, now);
        if written.is_err() {
            if let Some(stored) = inner.by_hash.get_mut(&hash) {
                stored.registration = None;
            }
        }
        written
    }

    /// Undoes `migrate` when what was to follow it failed (the device could not be kept): the
    /// session can keep its device again. Only a session still marked with `registration`.
    pub fn unmigrate(&self, id: &str, registration: &str) {
        let Ok(mut inner) = self.lock() else { return };
        let now = now_ms();
        let Some(marked) = inner.by_hash.values_mut().find(|s| s.id == id && s.registration.as_deref() == Some(registration)) else { return };
        marked.registration = None;
        let _ = self.write(&mut inner, now);
    }

    /// Makes a session look as a box from before device approval kept it.
    #[cfg(test)]
    pub fn forget_registration(&self, id: &str) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(stored) = inner.by_hash.values_mut().find(|s| s.id == id) {
                stored.registration = None;
            }
        }
    }

    /// Whether `secret` names a door session that is still good. Does not count as a use (the
    /// door's rate limit asks before every call; the call itself is checked after).
    pub fn is_live_door(&self, secret: &str) -> bool {
        if secret.len() != SECRET_BYTES * 2 {
            return false;
        }
        let hash = sha256_hex(secret);
        let Ok(inner) = self.inner.lock() else { return false };
        inner.by_hash.get(&hash).is_some_and(|s| s.door && alive(s, now_ms()))
    }

    /// One session, as Security shows it.
    pub fn get(&self, id: &str) -> Option<SessionView> {
        let now = now_ms();
        let inner = self.inner.lock().ok()?;
        inner.by_hash.values().find(|s| s.id == id && alive(s, now)).map(|s| view(s, Some(id)))
    }

    /// Whether the session with this id is still good. Not a use.
    pub fn alive_id(&self, id: &str) -> bool {
        let now = now_ms();
        self.inner.lock().is_ok_and(|inner| inner.by_hash.values().any(|s| s.id == id && alive(s, now)))
    }

    /// Whether the door session `id` is alive and young enough for a sensitive app (< 12 h old).
    pub fn fresh_for_sensitive(&self, id: &str) -> bool {
        let now = now_ms();
        self.inner
            .lock()
            .is_ok_and(|inner| inner.by_hash.values().any(|s| s.id == id && s.door && alive(s, now) && now.saturating_sub(s.created) < ms(DOOR_SENSITIVE_MAX_AGE)))
    }

    #[cfg(test)]
    pub(crate) fn backdate_created(&self, id: &str, age: Duration) {
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(s) = inner.by_hash.values_mut().find(|s| s.id == id) {
                s.created = now_ms().saturating_sub(ms(age));
            }
        }
    }

    /// The people who have a device signed in with what opens their private space. While
    /// someone is in here, their folder's key stays in the kernel (fscrypt.rs).
    pub fn space_holders(&self) -> std::collections::HashSet<String> {
        let now = now_ms();
        self.inner.lock().map(|inner| inner.by_hash.values().filter(|s| alive(s, now) && !s.space.is_empty()).map(|s| s.person.clone()).collect()).unwrap_or_default()
    }

    /// Every device signed in, the one used most recently first.
    pub fn list(&self, current: Option<&str>) -> Vec<SessionView> {
        let now = now_ms();
        let Ok(inner) = self.inner.lock() else { return Vec::new() };
        let mut all: Vec<SessionView> = inner.by_hash.values().filter(|s| alive(s, now)).map(|s| view(s, current)).collect();
        all.sort_by(|a, b| b.last_seen.cmp(&a.last_seen));
        all
    }

    /// Signs one device out. True when it was signed in.
    pub fn end(&self, id: &str) -> Result<bool, String> {
        let mut inner = self.lock()?;
        let ended = !inner.end_where(|s| s.id == id).is_empty();
        if ended {
            self.write(&mut inner, now_ms())?;
        }
        Ok(ended)
    }

    /// Signs out every device of one person (their account was removed). Returns the ids.
    pub fn end_person(&self, person: &str) -> Result<Vec<String>, String> {
        let mut inner = self.lock()?;
        let gone = inner.end_where(|s| s.person == person);
        self.write(&mut inner, now_ms())?;
        Ok(gone)
    }

    /// The ids of every session one person has, at home and at the door.
    pub fn ids_of(&self, person: &str) -> Vec<String> {
        self.inner.lock().map(|inner| inner.by_hash.values().filter(|s| s.person == person).map(|s| s.id.clone()).collect()).unwrap_or_default()
    }

    /// Signs out every door session of one person (their way in through the door was taken
    /// back). Their sessions at home stay. Returns the ids.
    pub fn end_person_door(&self, person: &str) -> Result<Vec<String>, String> {
        let mut inner = self.lock()?;
        let gone = inner.end_where(|s| s.person == person && s.door);
        self.write(&mut inner, now_ms())?;
        Ok(gone)
    }

    /// Signs out every device but `keep` (none, when it is None). Returns the ids signed out.
    pub fn end_all_but(&self, keep: Option<&str>) -> Result<Vec<String>, String> {
        let mut inner = self.lock()?;
        let gone = inner.end_where(|s| Some(s.id.as_str()) != keep);
        self.write(&mut inner, now_ms())?;
        Ok(gone)
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Inner>, String> {
        self.inner.lock().map_err(|_| "sessions are unavailable".to_string())
    }

    /// Writes the file whole, through a temporary file, readable by this user only.
    fn write(&self, inner: &mut Inner, now: u64) -> Result<(), String> {
        let list: Vec<&Stored> = inner.by_hash.values().collect();
        let raw = serde_json::to_vec_pretty(&list).map_err(|_| "sessions could not be saved".to_string())?;
        let dir = self.file.parent().ok_or_else(|| "sessions could not be saved".to_string())?;
        std::fs::create_dir_all(dir).map_err(|_| "sessions could not be saved".to_string())?;
        let tmp = dir.join(format!(".sessions-{}.tmp", random_hex(6)));
        std::fs::write(&tmp, raw).map_err(|_| "sessions could not be saved".to_string())?;
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            let _ = std::fs::set_permissions(&tmp, std::fs::Permissions::from_mode(0o600));
        }
        std::fs::rename(&tmp, &self.file).map_err(|_| {
            let _ = std::fs::remove_file(&tmp);
            "sessions could not be saved".to_string()
        })?;
        inner.written = now;
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("castled-sessions-{}", random_hex(8))).join("sessions.json")
    }

    #[test]
    fn a_session_works_until_it_is_signed_out_and_never_again() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let started = sessions.start("Pixel 8", "mom", None).unwrap();
        assert_eq!(started.secret.len(), 64);
        assert_eq!(sessions.check(&started.secret), Some((started.view.id.clone(), "mom".to_string(), None)));
        assert!(sessions.end(&started.view.id).unwrap());
        assert_eq!(sessions.check(&started.secret), None);
        // Still ended after the box restarts.
        assert_eq!(Sessions::open(file.clone()).check(&started.secret), None);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn the_file_keeps_only_a_hash_and_survives_a_restart() {
        let file = scratch();
        let started = Sessions::open(file.clone()).start("Laptop", "owner", None).unwrap();
        let raw = std::fs::read_to_string(&file).unwrap();
        assert!(!raw.contains(&started.secret), "the session itself must not be written down");
        assert!(raw.contains(&sha256_hex(&started.secret)));
        assert_eq!(Sessions::open(file.clone()).check(&started.secret), Some((started.view.id, "owner".to_string(), None)));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn guesses_and_the_wrong_shape_open_nothing() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let started = sessions.start("Phone", "owner", None).unwrap();
        let mut wrong = started.secret.clone();
        wrong.replace_range(0..1, if wrong.starts_with('0') { "1" } else { "0" });
        for bad in ["", "short", wrong.as_str(), &started.secret[..63], &format!("{}0", started.secret)] {
            assert_eq!(sessions.check(bad), None, "{bad:?} must not open a session");
        }
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn signing_out_everywhere_keeps_only_the_device_asking() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let me = sessions.start("This phone", "owner", None).unwrap();
        let other = sessions.start("Old laptop", "owner", None).unwrap();
        let third = sessions.start("Tablet", "mom", None).unwrap();
        assert_eq!(sessions.end_person("mom").unwrap(), vec![third.view.id.clone()]);
        assert!(sessions.check(&third.secret).is_none());
        let third = sessions.start("Tablet", "mom", None).unwrap();
        let gone = sessions.end_all_but(Some(&me.view.id)).unwrap();
        assert_eq!(gone.len(), 2);
        assert!(sessions.check(&me.secret).is_some());
        assert!(sessions.check(&other.secret).is_none());
        assert!(sessions.check(&third.secret).is_none());
        sessions.end_all_but(None).unwrap();
        assert!(sessions.check(&me.secret).is_none());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn an_idle_or_old_session_has_ended() {
        let now = now_ms();
        let fresh = Stored { id: "a".into(), hash: "h".into(), person: "owner".into(), space: String::new(), device: "d".into(), created: now, last_seen: now, door: false, from: String::new(), registration: None };
        assert!(alive(&fresh, now));
        let idle = Stored { last_seen: now - ms(IDLE) - 1, created: now - ms(IDLE) - 1, ..fresh.clone() };
        assert!(!alive(&idle, now));
        let old = Stored { created: now - ms(LONGEST) - 1, last_seen: now, ..fresh.clone() };
        assert!(!alive(&old, now), "using a session does not keep it past its longest life");
        // A session that ended while the box was off is not loaded back.
        let file = scratch();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(&file, serde_json::to_vec(&vec![Stored { hash: sha256_hex(&"0".repeat(64)), ..idle }]).unwrap()).unwrap();
        assert!(Sessions::open(file.clone()).check(&"0".repeat(64)).is_none());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_session_carries_its_persons_space_key_and_only_it_opens_it() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let key = crate::space::random_key();
        let started = sessions.start("Mom's iPhone", "mom", Some(&key)).unwrap();
        assert_eq!(sessions.check(&started.secret).unwrap().2, Some(key));
        let raw = std::fs::read(&file).unwrap();
        assert!(!raw.windows(32).any(|w| w == key), "the space key is never written down as it is");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_door_session_is_marked_and_stays_marked() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let door = sessions.start_door("iPhone Safari", "sam", "", "test").unwrap();
        let home = sessions.start("Laptop", "sam", None).unwrap();
        assert!(door.view.door && !home.view.door);
        assert_eq!(door.view.device, "iPhone Safari (public door)");
        // Still a door session after the box restarts; one the door made before the mark
        // existed (only its name says so) is read back as a door session too.
        let reopened = Sessions::open(file.clone());
        let (id, _, _) = reopened.check(&door.secret).unwrap();
        assert!(reopened.get(&id).unwrap().door);
        let (id, _, _) = reopened.check(&home.secret).unwrap();
        assert!(!reopened.get(&id).unwrap().door);
        let now = now_ms();
        let old = Stored { id: "old".into(), hash: sha256_hex(&"1".repeat(64)), person: "sam".into(), space: String::new(), device: "Android Chrome (public door)".into(), created: now, last_seen: now, door: false, from: String::new(), registration: None };
        std::fs::write(&file, serde_json::to_vec(&vec![old]).unwrap()).unwrap();
        let reopened = Sessions::open(file.clone());
        assert!(reopened.check(&"1".repeat(64)).is_some() && reopened.get("old").unwrap().door);
        // Taking back the door ends the door sessions only.
        let sessions = Sessions::open(file.clone());
        let door = sessions.start_door("Phone", "sam", "", "test").unwrap();
        let home = sessions.start("Laptop", "sam", None).unwrap();
        let gone = sessions.end_person_door("sam").unwrap();
        assert!(gone.contains(&door.view.id) && !gone.contains(&home.view.id));
        assert!(sessions.check(&door.secret).is_none() && sessions.check(&home.secret).is_some());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn door_sessions_have_tight_lifetimes_and_sensitive_age_limit() {
        let now = now_ms();
        let door = Stored { id: "d".into(), hash: "h".into(), person: "sam".into(), space: String::new(), device: "Phone (public door)".into(), created: now, last_seen: now, door: true, from: String::new(), registration: None };
        assert!(alive(&door, now));
        let idle = Stored { last_seen: now - ms(DOOR_IDLE) - 1, created: now - ms(DOOR_IDLE) - 1, ..door.clone() };
        assert!(!alive(&idle, now), "door session expires after 2h idle");
        let old = Stored { created: now - ms(DOOR_LONGEST) - 1, last_seen: now, ..door.clone() };
        assert!(!alive(&old, now), "door session expires after 24h absolute even when active");
        // Home sessions keep their own lifetimes.
        let home_idle = Stored { door: false, ..idle };
        assert!(alive(&home_idle, now));

        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let s = sessions.start_door("Phone", "sam", "", "test").unwrap();
        assert!(sessions.fresh_for_sensitive(&s.view.id));
        sessions.backdate_created(&s.view.id, Duration::from_secs(12 * 60 * 60 + 1));
        assert!(sessions.alive_id(&s.view.id), "still alive under 24h");
        assert!(!sessions.fresh_for_sensitive(&s.view.id), "too old for sensitive app past 12h");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_session_that_ran_out_is_told_apart_from_one_that_was_ended() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let day = DOOR_LONGEST + Duration::from_secs(1);
        let old = sessions.start_door("Phone", "sam", "", "reg-1").unwrap();
        assert_eq!(sessions.ran_out_door(&old.secret), None, "still good");
        sessions.backdate_created(&old.view.id, day);
        let was = Some(("sam".to_string(), "reg-1".to_string()));
        assert_eq!(sessions.ran_out_door(&old.secret), was);
        assert!(sessions.check(&old.secret).is_none(), "and it opens nothing");
        let _ = sessions.start_door("Another", "sam", "", "reg-1").unwrap();
        assert_eq!(sessions.ran_out_door(&old.secret), was, "still known once it is off the list");
        // Ended by someone: never said to have run out, even when it had before.
        assert!(sessions.end_person_door("sam").unwrap().len() == 1);
        assert_eq!(sessions.ran_out_door(&old.secret), None);
        let ended = sessions.start_door("Phone", "sam", "", "reg-1").unwrap();
        sessions.end(&ended.view.id).unwrap();
        assert_eq!(sessions.ran_out_door(&ended.secret), None);
        // A home session, a guess: nothing is said.
        let home = sessions.start("Laptop", "sam", None).unwrap();
        sessions.backdate_created(&home.view.id, LONGEST + Duration::from_secs(1));
        assert_eq!(sessions.ran_out_door(&home.secret), None);
        assert_eq!(sessions.ran_out_door(&"0".repeat(64)), None);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_device_name_is_one_short_line() {
        assert_eq!(clean_device("  Pixel\n8\u{7}  "), "Pixel8");
        assert_eq!(clean_device(""), UNNAMED);
        assert_eq!(clean_device(&"x".repeat(500)).chars().count(), MAX_DEVICE_CHARS);
    }

    #[test]
    fn the_list_never_shows_a_session_and_marks_the_one_asking() {
        let file = scratch();
        let sessions = Sessions::open(file.clone());
        let a = sessions.start("A", "owner", None).unwrap();
        let _b = sessions.start("B", "mom", None).unwrap();
        let list = sessions.list(Some(&a.view.id));
        assert_eq!(list.len(), 2);
        assert_eq!(list.iter().filter(|s| s.current).count(), 1);
        let shown = serde_json::to_string(&list).unwrap();
        assert!(!shown.contains(&a.secret) && !shown.contains("hash"));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}

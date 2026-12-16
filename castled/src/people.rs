//! People: the accounts on a box, and how each signs in.
//!
//! The owner is the person the box token belongs to: an admin, there from the start, who
//! signs in with the token (the connect link, the desktop app) and can also set a password.
//! Everyone else is added by an admin with a first password, and signs in with their name
//! and password. Each person gets a session of their own (sessions.rs), and the box decides
//! what each may reach on every request (main.rs, `may_open`).
//!
//! Each person also has a private-space key (space.rs), kept here only sealed: under a key
//! made from their password, and under a recovery key they are shown once. Signing in opens
//! it; nobody else, an admin included, has what opens it.
//!
//! Passwords are kept only as Argon2id hashes, in `.castle/people.json`. A wrong password
//! slows the next try down: after a few in a row the account waits before it answers again,
//! longer each time, so a password cannot be guessed by trying many.
//!
//! **Ids are never used twice.** Everything a person has on the box is kept by their id:
//! their private folder (`People/<id>`), their folder under the storage root, sessions,
//! stars, the bin, pins, grants, shares. So an id, once given, is never given to anyone else:
//! a removed person's id is kept in `.castle/people-removed.json`, and a newcomer with the
//! same name gets a new id ("mom-2"). What they type to sign in (their login, made from
//! their name as an id was) stays the same: "Mom" signs the new Mom in, and her recovery
//! key works the same way.

use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

/// The owner's id: the person the box token signs in as.
pub const OWNER: &str = "owner";
pub const ADMIN: &str = "admin";
/// How `add` begins its answer when the name's login is someone's now.
pub const TAKEN: &str = "there is already someone called";
pub const MEMBER: &str = "member";
const MIN_PASSWORD: usize = 8;
/// Longer than any password a person types or a manager makes: anything past it is refused
/// before it is hashed (security gate 2).
const MAX_PASSWORD: usize = 256;
const MAX_NAME: usize = 40;
const NAME_LETTERS: &str = "a name can have letters, digits, spaces, dots, dashes and apostrophes";
/// Wrong passwords in a row before the account starts waiting.
const FREE_TRIES: u32 = 5;
const FIRST_WAIT: Duration = Duration::from_secs(60);
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);
/// A name with no wrong try for this long is forgotten, and its tries start again from none.
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);
/// The most names remembered at once. Past it, the oldest name nobody on the box has goes first,
/// so a flood of made-up names cannot grow the list, nor push a real person's tries out of it.
const MOST_REMEMBERED: usize = 10_000;

/// Wrong tries in a row for one name.
struct Miss {
    tries: u32,
    /// When the name may answer again.
    until: Instant,
    last: Instant,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct Stored {
    id: String,
    /// What they type to sign in, made from their name when they were added. Empty for
    /// someone added before ids could differ from it: their id is their login.
    #[serde(default, skip_serializing_if = "String::is_empty")]
    login: String,
    name: String,
    role: String,
    /// Argon2id PHC string; empty when no password has been set (the owner, at first).
    #[serde(default)]
    hash: String,
    created: u64,
    /// The private-space key, sealed (space.rs). None until the person has chosen their own
    /// password: the one an admin gives them is only for signing in the first time.
    #[serde(default)]
    space: Option<SpaceKeys>,
    /// Signed in only with the password an admin gave them so far: they choose their own next.
    #[serde(default)]
    first: bool,
    /// The Owner let them use Master (main.rs, master.rs): the box's administrative storage.
    /// False for everyone unless the Owner says so, whatever their role. Not read for the
    /// Owner, who always may.
    #[serde(default)]
    master: bool,
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct SpaceKeys {
    /// Salt for the key made from the password, hex.
    salt: String,
    /// The space key sealed under the password's key, hex.
    by_password: String,
    /// The space key sealed under the recovery key, hex.
    by_recovery: String,
}

/// What a recovery key looks like when shown: 64 hex digits in groups of four.
pub fn show_recovery(key: &crate::space::Key) -> String {
    to_hex(key).as_bytes().chunks(4).map(|c| String::from_utf8_lossy(c).to_uppercase()).collect::<Vec<_>>().join("-")
}

/// A new space key, sealed under `password` and a new recovery key. Returns the keys kept
/// and the recovery key to show once.
fn new_space(password: &str) -> Result<(SpaceKeys, crate::space::Key, String), String> {
    use crate::space;
    let key = space::random_key();
    let recovery = space::random_key();
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| "no randomness".to_string())?;
    let by_password = space::seal(&space::key_from_password(password, &salt).ok_or("the password could not be used")?, &key);
    let by_recovery = space::seal(&recovery, &key);
    Ok((SpaceKeys { salt: to_hex(&salt), by_password: to_hex(&by_password), by_recovery: to_hex(&by_recovery) }, key, show_recovery(&recovery)))
}

fn open_space(keys: &SpaceKeys, password: &str) -> Option<crate::space::Key> {
    use crate::space;
    let pass_key = space::key_from_password(password, &from_hex(&keys.salt)?)?;
    space::open(&pass_key, &from_hex(&keys.by_password)?)?.try_into().ok()
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn from_hex(text: &str) -> Option<Vec<u8>> {
    let clean: String = text.chars().filter(|c| c.is_ascii_hexdigit()).collect();
    if clean.len() % 2 != 0 {
        return None;
    }
    (0..clean.len()).step_by(2).map(|i| u8::from_str_radix(&clean[i..i + 2], 16).ok()).collect()
}


/// A person as anyone signed in may see them. Never the hash.
#[derive(Clone, Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Person {
    pub id: String,
    /// What they type to sign in. Their id, unless an id like it was someone else's before.
    pub login: String,
    pub name: String,
    pub role: String,
    pub has_password: bool,
    pub created: u64,
    /// Their private space is encrypted: it opens only on a device signed in with their password.
    pub sealed: bool,
    /// They still have the password an admin gave them, and choose their own on signing in.
    pub first_password: bool,
    /// They may turn Master on (master.rs): always the Owner, anyone else only while the
    /// Owner's grant stands.
    pub master: bool,
}

impl Person {
    pub fn is_admin(&self) -> bool {
        self.role == ADMIN
    }
}

#[derive(Debug, PartialEq)]
pub enum SignInError {
    /// No such person, or the wrong password: the same answer for both.
    Wrong,
    /// Too many wrong passwords: try again after this long.
    Wait(Duration),
}

pub struct People {
    file: PathBuf,
    /// The people file was read (or there was none yet): see `read_whole`.
    whole: bool,
    missing_on_open: bool,
    list: Mutex<Vec<Stored>>,
    /// The ids of everyone removed: never given again. Locked only while `list` is.
    removed: Mutex<Removed>,
    /// login (or a name nobody has) -> its wrong tries in a row
    misses: Mutex<HashMap<String, Miss>>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The ids of people who were removed (`people-removed.json`, beside `people.json`).
struct Removed {
    file: PathBuf,
    ids: BTreeSet<String>,
    /// The file is there but could not be read: no one is added until it can be, since an
    /// id in it could be given again.
    unreadable: bool,
}

impl Removed {
    fn open(file: PathBuf) -> Self {
        match std::fs::read(&file) {
            Ok(raw) => match serde_json::from_slice::<BTreeSet<String>>(&raw) {
                Ok(ids) => Self { file, ids, unreadable: false },
                Err(_) => Self { file, ids: BTreeSet::new(), unreadable: true },
            },
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => Self { file, ids: BTreeSet::new(), unreadable: false },
            Err(_) => Self { file, ids: BTreeSet::new(), unreadable: true },
        }
    }

    /// Keeps `ids` (the old ones and new) before they count as kept.
    fn save(&mut self, ids: BTreeSet<String>) -> Result<(), String> {
        if self.unreadable {
            return Err(UNREADABLE.into());
        }
        let raw = serde_json::to_vec_pretty(&ids).map_err(|_| "people could not be saved".to_string())?;
        if !crate::write_if_changed(&self.file, &raw) {
            return Err("people could not be saved".into());
        }
        self.ids = ids;
        Ok(())
    }
}

const PEOPLE_UNREADABLE: &str = "the list of people could not be read: nobody is added, removed or changed until it can be";
const UNREADABLE: &str = "the list of people who were removed could not be read: nobody is added or removed until it can be";
/// The highest number put after an id that was someone's ("mom-2", ... ).
const MOST_SAME_NAMES: u32 = 10_000;

const NO_NAME: &str = "a person needs a name of up to 40 letters";
const CASTLES_OWN: &str = "is the name of one of Castle's own folders: choose another";
const NO_FREE_ID: &str = "no free id was left for that name: choose another";

/// Whether `add` refused the name itself (someone has it, or it cannot be a name), not
/// something on the box: another name may still work (door.rs tries a few).
pub fn name_refused(why: &str) -> bool {
    why.starts_with(TAKEN) || why == NO_NAME || why == NAME_LETTERS || why.ends_with(CASTLES_OWN) || why == NO_FREE_ID
}

/// A person's login: what they type to sign in.
fn login_of(s: &Stored) -> &str {
    if s.login.is_empty() { &s.id } else { &s.login }
}

/// `login` itself when it is no one's id and never was, else `login-2`, `login-3`, ...: still
/// an id (people.rs `slug`, layout.rs `valid_person`), at most MAX_NAME letters.
fn fresh_id(login: &str, taken: &dyn Fn(&str) -> bool) -> Result<String, String> {
    let usable = |id: &str| slug(id) == id && !crate::layout::RESERVED.contains(&id) && !taken(id);
    if usable(login) {
        return Ok(login.to_string());
    }
    for n in 2..=MOST_SAME_NAMES {
        let suffix = format!("-{n}");
        let base: String = login.chars().take(MAX_NAME - suffix.len()).collect();
        let id = format!("{}{suffix}", base.trim_end_matches('-'));
        if usable(&id) {
            return Ok(id);
        }
    }
    Err(NO_FREE_ID.into())
}

fn view(s: &Stored) -> Person {
    Person { id: s.id.clone(), login: login_of(s).to_string(), name: s.name.clone(), role: s.role.clone(), has_password: !s.hash.is_empty(), created: s.created, sealed: s.space.is_some(), first_password: s.first, master: s.id == OWNER || (s.role == ADMIN && s.master) }
}

/// "Mom", "Ana María" -> "mom", "ana-maria": a person's id, also their folder's name.
pub fn slug(name: &str) -> String {
    let mut out = String::new();
    for c in name.trim().to_lowercase().chars() {
        let c = match c {
            'á' | 'à' | 'â' | 'ä' | 'ã' => 'a',
            'é' | 'è' | 'ê' | 'ë' => 'e',
            'í' | 'ì' | 'î' | 'ï' => 'i',
            'ó' | 'ò' | 'ô' | 'ö' | 'õ' => 'o',
            'ú' | 'ù' | 'û' | 'ü' => 'u',
            'ñ' => 'n',
            'ç' => 'c',
            other => other,
        };
        if c.is_ascii_alphanumeric() {
            out.push(c);
        } else if !out.ends_with('-') && !out.is_empty() {
            out.push('-');
        }
    }
    out.trim_end_matches('-').chars().take(MAX_NAME).collect()
}

fn hash(password: &str) -> Result<String, String> {
    use argon2::PasswordHasher;
    let mut salt = [0u8; 16];
    getrandom::fill(&mut salt).map_err(|_| "the password could not be kept".to_string())?;
    argon2::Argon2::default().hash_password_with_salt(password.as_bytes(), &salt).map(|h| h.to_string()).map_err(|_| "the password could not be kept".to_string())
}

fn matches(password: &str, stored: &str) -> bool {
    use argon2::PasswordVerifier;
    argon2::Argon2::default().verify_password(password.as_bytes(), stored).is_ok()
}

fn check_password(password: &str) -> Result<(), String> {
    if password.chars().count() < MIN_PASSWORD {
        return Err(format!("a password needs at least {MIN_PASSWORD} characters"));
    }
    if too_long(password) {
        return Err(format!("a password can have at most {MAX_PASSWORD} characters"));
    }
    Ok(())
}

/// Too long to be a password or a name anyone typed: refused before any hashing.
fn too_long(text: &str) -> bool {
    text.chars().count() > MAX_PASSWORD
}

/// Whether a name is written only in the letters its id is made from: plain letters and
/// digits, the accented ones `slug` knows, spaces, dots, dashes and apostrophes. A Cyrillic
/// "о" in "Mоm", a zero-width space or a right-to-left mark could make a name look like
/// someone else's in a list while its id is different (security gate 20).
fn plain_name(name: &str) -> bool {
    name.chars().all(|c| {
        c.is_ascii_alphanumeric() || matches!(c, ' ' | '.' | '-' | '\'') || c.to_lowercase().all(|l| "áàâäãéèêëíìîïóòôöõúùûüñç".contains(l))
    })
}

impl People {
    /// Reads the people kept at `file`. The owner is always there.
    pub fn open(file: PathBuf) -> Self {
        // No file is a new box: the Owner alone. A file that cannot be read is not: who is on
        // the box is not known, and nothing is taken as "everyone else" (`whole`).
        let (read, missing_on_open): (Option<Vec<Stored>>, bool) = match std::fs::read(&file) {
            Ok(raw) => (serde_json::from_slice(&raw).ok(), false),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => (Some(Vec::new()), true),
            Err(_) => (None, false),
        };
        let whole = read.is_some();
        if !whole {
            eprintln!("[castled] people: {} could not be read: nobody is added, removed or changed until it can be", file.display());
        }
        let mut list = read.unwrap_or_default();
        if !list.iter().any(|p| p.id == OWNER) {
            list.insert(0, Stored { id: OWNER.into(), login: String::new(), name: "Owner".into(), role: ADMIN.into(), hash: String::new(), created: now_ms(), space: None, first: false, master: false });
        }
        let removed = Removed::open(file.with_file_name("people-removed.json"));
        Self { file, whole, missing_on_open, list: Mutex::new(list), removed: Mutex::new(removed), misses: Mutex::new(HashMap::new()) }
    }

    /// A missing roster is valid on a new box. Existing personal folders require the
    /// original roster before startup or migration can reconcile memberships and homes.
    pub fn open_vault(vault: &std::path::Path, files: &crate::storage::Files) -> Result<Self, String> {
        let file = vault.join(crate::META_DIR).join("people.json");
        let book = Self::open(file.clone());
        if !book.read_whole() {
            return Err(format!("Restore {} before opening the vault", file.display()));
        }
        if book.missing_on_open {
            let private = vault.join(crate::PEOPLE_DIR);
            let mut has_members = files.assigned_people().iter().any(|id| id != OWNER);
            match std::fs::read_dir(&private) {
                Ok(entries) => for entry in entries {
                    let entry = entry.map_err(|e| format!("{}: {e}", private.display()))?;
                    if entry.file_name() != OWNER && entry.file_type().map_err(|e| e.to_string())?.is_dir() {
                        has_members = true;
                        break;
                    }
                },
                Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
                Err(e) => return Err(format!("{}: {e}", private.display())),
            }
            if has_members {
                return Err(format!("Member folders exist but {} is missing. Restore the roster before opening the vault", file.display()));
            }
        }
        Ok(book)
    }

    /// Whether everyone on the box was read: false when the people file is there but could not
    /// be read (only the Owner is listed then). Nothing may treat someone missing from `list`
    /// as removed unless this is true: their folders would be handed on (main.rs at start).
    pub fn read_whole(&self) -> bool {
        self.whole
    }

    pub fn list(&self) -> Vec<Person> {
        self.list.lock().map(|l| l.iter().map(view).collect()).unwrap_or_default()
    }

    pub fn get(&self, id: &str) -> Option<Person> {
        self.list.lock().ok()?.iter().find(|p| p.id == id).map(view)
    }

    /// Adds a person with a first password, for signing in the first time only. Their login
    /// comes from their name, and so does their id, unless that id is or was someone else's
    /// (see the top of this file). Their encrypted space is made when they choose their own
    /// password, so the admin who added them never holds what opens it.
    pub fn add(&self, name: &str, password: &str, role: &str) -> Result<Person, String> {
        self.add_with(name, password, role, &|_| false)
    }

    /// `add`, where `in_use` says an id still has something of someone's on the box (their
    /// folder, a grant: main.rs `person_id_in_use`), so it is not given out either. It is
    /// asked while no one else is being added or removed.
    pub fn add_with(&self, name: &str, password: &str, role: &str, in_use: &dyn Fn(&str) -> bool) -> Result<Person, String> {
        let name = name.trim();
        let login = slug(name);
        if login.is_empty() || name.chars().count() > MAX_NAME {
            return Err(NO_NAME.into());
        }
        if !plain_name(name) {
            return Err(NAME_LETTERS.into());
        }
        // A person's folder sits beside the box's own at the top of /castle (layout.rs).
        if crate::layout::RESERVED.contains(&login.as_str()) {
            return Err(format!("{name} {CASTLES_OWN}"));
        }
        if role != ADMIN && role != MEMBER {
            return Err("a person is an admin or a member".into());
        }
        check_password(password)?;
        self.add_new(name, login, role, hash(password)?, true, in_use)
    }

    /// A member the public door let in: no password here, and nothing asks them to choose one.
    pub fn add_door_with(&self, name: &str, in_use: &dyn Fn(&str) -> bool) -> Result<Person, String> {
        let name = name.trim();
        let login = slug(name);
        if login.is_empty() || name.chars().count() > MAX_NAME {
            return Err(NO_NAME.into());
        }
        if !plain_name(name) {
            return Err(NAME_LETTERS.into());
        }
        if crate::layout::RESERVED.contains(&login.as_str()) {
            return Err(format!("{name} {CASTLES_OWN}"));
        }
        self.add_new(name, login, MEMBER, String::new(), false, in_use)
    }

    fn add_new(&self, name: &str, login: String, role: &str, hashed: String, first: bool, in_use: &dyn Fn(&str) -> bool) -> Result<Person, String> {
        if !self.whole {
            return Err(PEOPLE_UNREADABLE.into());
        }
        let mut list = self.lock()?;
        if list.iter().any(|p| login_of(p) == login) {
            return Err(format!("{TAKEN} {name}"));
        }
        let removed = self.removed.lock().map_err(|_| "people are unavailable".to_string())?;
        if removed.unreadable {
            return Err(UNREADABLE.into());
        }
        let id = fresh_id(&login, &|id| list.iter().any(|p| p.id == id) || removed.ids.contains(id) || in_use(id))?;
        drop(removed);
        let stored = Stored { id, login: login.clone(), name: name.to_string(), role: role.to_string(), hash: hashed, created: now_ms(), space: None, first, master: false };
        list.push(stored.clone());
        if let Err(why) = self.save(&list) {
            list.pop();
            return Err(why);
        }
        drop(list);
        // Wrong tries at this login were at someone else, or at no one.
        if let Ok(mut misses) = self.misses.lock() {
            misses.remove(&login);
        }
        Ok(view(&stored))
    }

    /// A name as a person typed it at castle.dogs.red, kept to the letters a name here may
    /// have ("Sam ❤" is "Sam"), so the door can make them a person called what they chose.
    pub fn plain(name: &str) -> String {
        let kept: String = name.chars().filter(|c| plain_name(&c.to_string())).collect();
        kept.split_whitespace().collect::<Vec<_>>().join(" ").chars().take(MAX_NAME).collect::<String>().trim().to_string()
    }

    /// Checks a name (or id) and password, and opens their space key with it. A wrong one
    /// counts against the account.
    pub fn sign_in(&self, who: &str, password: &str) -> Result<(Person, Option<crate::space::Key>), SignInError> {
        if too_long(who) || too_long(password) {
            return Err(SignInError::Wrong);
        }
        let login = slug(who);
        self.check(&login, |p| login_of(p) == login, password)
    }

    /// Checks the password of the person with this id (one already signed in, asked again
    /// for it): never anyone whose login happens to read like it.
    pub fn sign_in_as(&self, id: &str, password: &str) -> Result<(Person, Option<crate::space::Key>), SignInError> {
        if too_long(password) {
            return Err(SignInError::Wrong);
        }
        let login = self.list.lock().ok().and_then(|l| l.iter().find(|p| p.id == id).map(|p| login_of(p).to_string()));
        let Some(login) = login else {
            let _ = hash(password);
            return Err(SignInError::Wrong);
        };
        self.check(&login, |p| p.id == id, password)
    }

    fn check(&self, login: &str, is: impl Fn(&Stored) -> bool, password: &str) -> Result<(Person, Option<crate::space::Key>), SignInError> {
        // Wrong tries are counted by login: what is typed, and the same for whoever has it.
        let key = login.to_string();
        if let Some(wait) = self.waiting(&key) {
            return Err(SignInError::Wait(wait));
        }
        let found = self.list.lock().ok().and_then(|l| l.iter().find(|p| is(p)).cloned());
        match found {
            Some(p) if !p.hash.is_empty() && matches(password, &p.hash) => {
                if let Ok(mut misses) = self.misses.lock() {
                    misses.remove(&key);
                }
                let key = p.space.as_ref().and_then(|keys| open_space(keys, password));
                Ok((view(&p), key))
            }
            _ => {
                // Hashing anyway for an unknown name, or a person with no password yet, keeps
                // the answer as slow as a wrong password: its time says nothing about who exists.
                if found.as_ref().is_none_or(|p| p.hash.is_empty()) {
                    let _ = hash(password);
                }
                self.missed(&key);
                Err(SignInError::Wrong)
            }
        }
    }

    fn waiting(&self, id: &str) -> Option<Duration> {
        let misses = self.misses.lock().ok()?;
        misses.get(id)?.until.checked_duration_since(Instant::now())
    }

    fn missed(&self, id: &str) {
        let people: Vec<String> = self.list.lock().map(|l| l.iter().map(|p| login_of(p).to_string()).collect()).unwrap_or_default();
        let Ok(mut misses) = self.misses.lock() else { return };
        let now = Instant::now();
        misses.retain(|_, m| now.duration_since(m.last) < FORGET_AFTER);
        if misses.len() >= MOST_REMEMBERED && !misses.contains_key(id) {
            let oldest = misses.iter().filter(|(name, _)| !people.contains(name)).min_by_key(|(_, m)| m.last).map(|(name, _)| name.clone());
            if let Some(oldest) = oldest {
                misses.remove(&oldest);
            }
        }
        let entry = misses.entry(id.to_string()).or_insert(Miss { tries: 0, until: now, last: now });
        entry.tries += 1;
        entry.last = now;
        if entry.tries >= FREE_TRIES {
            let doublings = (entry.tries - FREE_TRIES).min(6);
            let wait = (FIRST_WAIT * 2u32.pow(doublings)).min(LONGEST_WAIT);
            entry.until = now + wait;
        }
    }

    /// A person changes their own password. The old one is needed once there is one; their
    /// space key is sealed again under the new one. A first password (the owner's) makes their
    /// encrypted space: the recovery key comes back, to show once.
    pub fn set_password(&self, id: &str, old: &str, new: &str) -> Result<Option<String>, String> {
        self.set_password_with(id, old, new, &mut |_| Ok(()))
    }

    /// `set_password`, for a box that keeps private spaces under the kernel's file encryption
    /// as well (fscrypt.rs). When this makes the person's space, `made` is given its key
    /// before anything is kept; if it refuses, the password is not changed and no space is made.
    pub fn set_password_with(&self, id: &str, old: &str, new: &str, made: &mut dyn FnMut(&crate::space::Key) -> Result<(), String>) -> Result<Option<String>, String> {
        check_password(new)?;
        if too_long(old) {
            return Err("the current password is not right".into());
        }
        let mut list = self.lock()?;
        let person = list.iter_mut().find(|p| p.id == id).ok_or("no such person")?;
        if !person.hash.is_empty() && !matches(old, &person.hash) {
            return Err("the current password is not right".into());
        }
        let mut shown = None;
        match &person.space {
            Some(keys) => {
                let key = open_space(keys, old).ok_or("the current password is not right")?;
                let mut salt = [0u8; 16];
                getrandom::fill(&mut salt).map_err(|_| "no randomness".to_string())?;
                let pass_key = crate::space::key_from_password(new, &salt).ok_or("the password could not be used")?;
                person.space = Some(SpaceKeys { salt: to_hex(&salt), by_password: to_hex(&crate::space::seal(&pass_key, &key)), by_recovery: keys.by_recovery.clone() });
            }
            None => {
                let (keys, key, recovery) = new_space(new)?;
                made(&key)?;
                person.space = Some(keys);
                shown = Some(recovery);
            }
        }
        person.hash = hash(new)?;
        person.first = false;
        self.save(&list)?;
        Ok(shown)
    }

    /// A forgotten password: the recovery key sets a new one and opens the same space.
    /// A wrong recovery key counts against the account like a wrong password.
    pub fn recover(&self, who: &str, recovery: &str, new: &str) -> Result<Person, SignInError> {
        if too_long(who) || too_long(recovery) {
            return Err(SignInError::Wrong);
        }
        let login = slug(who);
        let key = login.clone();
        if let Some(wait) = self.waiting(&key) {
            return Err(SignInError::Wait(wait));
        }
        if check_password(new).is_err() {
            return Err(SignInError::Wrong);
        }
        let Ok(mut list) = self.list.lock() else { return Err(SignInError::Wrong) };
        let opened = list.iter_mut().find(|p| login_of(p) == login).and_then(|person| {
            let keys = person.space.as_ref()?;
            let recovery_key: crate::space::Key = from_hex(recovery)?.try_into().ok()?;
            let key: crate::space::Key = crate::space::open(&recovery_key, &from_hex(&keys.by_recovery)?)?.try_into().ok()?;
            let mut salt = [0u8; 16];
            getrandom::fill(&mut salt).ok()?;
            let pass_key = crate::space::key_from_password(new, &salt)?;
            let by_recovery = keys.by_recovery.clone();
            person.space = Some(SpaceKeys { salt: to_hex(&salt), by_password: to_hex(&crate::space::seal(&pass_key, &key)), by_recovery });
            person.hash = hash(new).ok()?;
            person.first = false;
            Some(view(person))
        });
        match opened {
            Some(person) => {
                let _ = self.save(&list);
                drop(list);
                if let Ok(mut misses) = self.misses.lock() {
                    misses.remove(&key);
                }
                Ok(person)
            }
            None => {
                drop(list);
                self.missed(&key);
                Err(SignInError::Wrong)
            }
        }
    }

    /// Renames a person; their id, login and folder stay.
    pub fn rename(&self, id: &str, name: &str) -> Result<Person, String> {
        let name = name.trim();
        if slug(name).is_empty() || name.chars().count() > MAX_NAME {
            return Err("a person needs a name of up to 40 letters".into());
        }
        if !plain_name(name) {
            return Err(NAME_LETTERS.into());
        }
        let mut list = self.lock()?;
        let person = list.iter_mut().find(|p| p.id == id).ok_or("no such person")?;
        person.name = name.to_string();
        let shown = view(person);
        self.save(&list)?;
        Ok(shown)
    }

    /// The Owner's grant of Master to one person, given or taken back. The Owner's own is not
    /// a grant: it cannot be taken away, by anyone, the Owner included.
    pub fn set_master(&self, id: &str, on: bool) -> Result<Person, String> {
        if id == OWNER {
            return if on { self.get(OWNER).ok_or_else(|| "no such person".to_string()) } else { Err("the Owner always has Master: it cannot be taken away".into()) };
        }
        let mut list = self.lock()?;
        let person = list.iter_mut().find(|p| p.id == id).ok_or("no such person")?;
        if on && person.role != ADMIN {
            return Err("members cannot have Master".into());
        }
        person.master = on;
        let shown = view(person);
        self.save(&list)?;
        Ok(shown)
    }

    /// Takes a person off the box. Their folder stays, and nobody can open it: their id is
    /// kept as removed first, so it is never given to anyone again, a newcomer of the same
    /// name included. The owner cannot be removed.
    pub fn remove(&self, id: &str) -> Result<(), String> {
        if id == OWNER {
            return Err("the owner cannot be removed".into());
        }
        if !self.whole {
            return Err(PEOPLE_UNREADABLE.into());
        }
        let mut list = self.lock()?;
        let Some(at) = list.iter().position(|p| p.id == id) else { return Err("no such person".into()) };
        {
            let mut removed = self.removed.lock().map_err(|_| "people are unavailable".to_string())?;
            let mut ids = removed.ids.clone();
            ids.insert(id.to_string());
            removed.save(ids)?;
        }
        let gone = list.remove(at);
        if let Err(why) = self.save(&list) {
            // Still on the box; their id stays kept as removed, which is never wrong.
            list.insert(at, gone);
            return Err(why);
        }
        Ok(())
    }

    /// Keeps as removed every id in `ids` that is nobody's now: what a box that removed people
    /// before ids were kept left behind (a `People/<id>` folder, a door member, a folder under
    /// the storage root). Answers the ids newly kept.
    pub fn retire_leftovers(&self, ids: impl IntoIterator<Item = String>) -> Result<Vec<String>, String> {
        if !self.whole {
            return Err(PEOPLE_UNREADABLE.into());
        }
        let list = self.lock()?;
        let mut removed = self.removed.lock().map_err(|_| "people are unavailable".to_string())?;
        let fresh: BTreeSet<String> = ids.into_iter().filter(|id| !id.is_empty() && slug(id) == *id && !list.iter().any(|p| p.id == *id) && !removed.ids.contains(id)).collect();
        if fresh.is_empty() {
            return Ok(Vec::new());
        }
        let mut all = removed.ids.clone();
        all.extend(fresh.iter().cloned());
        removed.save(all)?;
        Ok(fresh.into_iter().collect())
    }

    /// Whether `id` was someone's who was removed.
    pub fn was_removed(&self, id: &str) -> bool {
        self.removed.lock().is_ok_and(|r| r.ids.contains(id))
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Vec<Stored>>, String> {
        self.list.lock().map_err(|_| "people are unavailable".to_string())
    }

    fn save(&self, list: &[Stored]) -> Result<(), String> {
        // Saving what was listed from an unreadable file would write everyone else off it.
        if !self.whole {
            return Err(PEOPLE_UNREADABLE.into());
        }
        let raw = serde_json::to_vec_pretty(list).map_err(|_| "people could not be saved".to_string())?;
        if crate::write_if_changed(&self.file, &raw) { Ok(()) } else { Err("people could not be saved".into()) }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("castled-people-{}", crate::random_hex(6))).join("people.json")
    }

    // Security gate 2: over-long names and secrets are refused before anything is hashed.
    #[test]
    fn over_long_names_and_passwords_are_refused_before_hashing() {
        let people = People::open(scratch());
        assert!(people.add("Mom", &"x".repeat(MAX_PASSWORD + 1), MEMBER).is_err());
        assert!(people.add(&"a".repeat(MAX_NAME + 1), "correct horse", MEMBER).is_err());
        people.add("Mom", &"y".repeat(MAX_PASSWORD), MEMBER).unwrap();
        // A megabyte of password answers at once, as a wrong one, without an Argon2 run.
        let huge = "z".repeat(1 << 20);
        let started = Instant::now();
        assert_eq!(people.sign_in("mom", &huge).unwrap_err(), SignInError::Wrong);
        assert_eq!(people.sign_in(&huge, "correct horse").unwrap_err(), SignInError::Wrong);
        assert!(people.set_password("mom", &huge, "a new password").is_err());
        assert_eq!(people.recover("mom", &huge, "a new password").unwrap_err(), SignInError::Wrong);
        assert!(started.elapsed() < Duration::from_millis(200), "nothing was hashed");
    }

    // Security gate 14: a wrong sign-in takes as long whether the name is a person with a
    // password, a person without one yet (the owner at first) or nobody at all, so the time of
    // the answer does not say who is on the box.
    #[test]
    fn a_wrong_sign_in_takes_as_long_whoever_the_name_is() {
        let file = scratch();
        let people = People::open(file.clone());
        people.add("Mom", "correct horse", MEMBER).unwrap();
        let fastest = |who: &dyn Fn(usize) -> String| {
            (0..3)
                .map(|i| {
                    let started = Instant::now();
                    assert_eq!(people.sign_in(&who(i), "not the password").unwrap_err(), SignInError::Wrong);
                    started.elapsed()
                })
                .min()
                .unwrap()
        };
        // Three tries each stays under FREE_TRIES, so no try is turned away by the wait.
        let known = fastest(&|_| "mom".to_string());
        let no_password = fastest(&|_| OWNER.to_string());
        let nobody = fastest(&|i| format!("nobody-{i}"));
        // An answer without an Argon2 run is thousands of times faster; a third is room for noise.
        for (what, took) in [("a person with no password", no_password), ("an unknown name", nobody)] {
            assert!(took * 3 >= known, "{what} answered in {took:?}, a person with a password in {known:?}");
        }
        std::fs::remove_dir_all(file.parent().unwrap()).ok();
    }

    // Security gate 20: a name cannot hide a look-alike letter or an invisible one.
    #[test]
    fn look_alike_and_invisible_letters_are_refused_in_names() {
        let people = People::open(scratch());
        people.add("Mom", "correct horse", MEMBER).unwrap();
        for fake in ["M\u{043e}m", "\u{041c}om", "Mom\u{200b}", "\u{202e}moM", "Mo\u{0301}m", "\u{ff2d}om", "Mom\u{2024}"] {
            assert!(people.add(fake, "correct horse", MEMBER).is_err(), "{fake:?} should be refused");
            assert!(people.rename("mom", fake).is_err(), "{fake:?} should be refused as a new name");
        }
        // Real names with the accents the id folds still work, in either case.
        assert_eq!(people.add("Ana María", "correct horse", MEMBER).unwrap().id, "ana-maria");
        assert_eq!(people.add("JOSÉ O'Neil", "correct horse", MEMBER).unwrap().id, "jose-o-neil");
        assert_eq!(people.rename("mom", "Mamá").unwrap().name, "Mamá");
    }

    #[test]
    fn the_owner_is_there_from_the_start_and_cannot_go() {
        let people = People::open(scratch());
        let owner = people.get(OWNER).unwrap();
        assert!(owner.is_admin() && !owner.has_password);
        assert!(people.remove(OWNER).is_err());
    }

    #[test]
    fn a_person_signs_in_with_their_name_and_password_and_nothing_else() {
        let file = scratch();
        let people = People::open(file.clone());
        let mom = people.add("Mom", "correct horse", MEMBER).unwrap();
        assert!(mom.first_password && !mom.sealed, "her space is made when she chooses her own password");
        assert_eq!((mom.id.as_str(), mom.role.as_str()), ("mom", MEMBER));
        assert_eq!(people.sign_in("mom", "correct horse").unwrap().0.id, "mom");
        assert_eq!(people.sign_in("Mom", "correct horse").unwrap().0.id, "mom", "the name works as well as the id");
        assert_eq!(people.sign_in("mom", "wrong one!").unwrap_err(), SignInError::Wrong);
        assert_eq!(people.sign_in("nobody", "correct horse").unwrap_err(), SignInError::Wrong);
        // The owner has no password yet: nothing signs in as them by password.
        assert_eq!(people.sign_in(OWNER, "").unwrap_err(), SignInError::Wrong);
        // Kept across a restart, as a hash only.
        let raw = std::fs::read_to_string(&file).unwrap();
        assert!(!raw.contains("correct horse") && raw.contains("$argon2"));
        assert_eq!(People::open(file.clone()).sign_in("mom", "correct horse").unwrap().0.id, "mom");
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    /// A password kept by Castle 0.1.0 (argon2 0.5) must still sign its person in: the
    /// people file outlives every release. The hash below came from that version.
    #[test]
    fn a_password_kept_by_an_older_castle_still_matches() {
        let kept = "$argon2id$v=19$m=19456,t=2,p=1$AQIDBAUGBwgJCgsMDQ4PEA$qQMgn9BBXGm1FG5hbgVLTB/c49pso4YEKQMbq6g2F5M";
        assert!(matches("correct horse battery", kept));
        assert!(!matches("correct horse batterz", kept));
        // And what is kept now is written the same way: same kind, same cost, same lengths.
        let now = hash("correct horse battery").unwrap();
        assert!(now.starts_with("$argon2id$v=19$m=19456,t=2,p=1$"), "{now}");
        assert_eq!(now.len(), kept.len());
        assert!(matches("correct horse battery", &now));
    }

    #[test]
    fn guessing_makes_the_account_wait() {
        let people = People::open(scratch());
        people.add("Mom", "correct horse", MEMBER).unwrap();
        for _ in 0..FREE_TRIES {
            assert_eq!(people.sign_in("mom", "guess guess").unwrap_err(), SignInError::Wrong);
        }
        assert!(matches!(people.sign_in("mom", "correct horse"), Err(SignInError::Wait(_))), "even the right password waits");
    }

    // Made-up names are not remembered without end: a quiet day forgets a name, and past
    // MOST_REMEMBERED the oldest made-up name goes, never a real person's count.
    #[test]
    fn wrong_names_are_forgotten_but_a_real_persons_tries_are_kept() {
        let people = People::open(scratch());
        people.add("Mom", "correct horse", MEMBER).unwrap();
        for _ in 0..FREE_TRIES {
            people.missed("mom");
        }
        let long_ago = Instant::now().checked_sub(Duration::from_secs(60)).unwrap();
        {
            let mut misses = people.misses.lock().unwrap();
            misses.get_mut("mom").unwrap().last = long_ago;
            for i in 0..MOST_REMEMBERED - 1 {
                misses.insert(format!("made-up-{i}"), Miss { tries: 1, until: long_ago, last: long_ago });
            }
        }
        people.missed("one-more");
        let misses = people.misses.lock().unwrap();
        assert!(misses.len() <= MOST_REMEMBERED, "the list stays capped: {}", misses.len());
        assert!(misses.contains_key("one-more"));
        assert_eq!(misses["mom"].tries, FREE_TRIES, "her count is kept though it is among the oldest");
        drop(misses);
        assert!(matches!(people.sign_in("mom", "correct horse"), Err(SignInError::Wait(_))), "she still waits");
        // A day without a wrong try forgets a name.
        if let Some(a_day_ago) = Instant::now().checked_sub(FORGET_AFTER) {
            people.misses.lock().unwrap().get_mut("one-more").unwrap().last = a_day_ago;
            people.missed("another");
            assert!(!people.misses.lock().unwrap().contains_key("one-more"));
        }
    }

    #[test]
    fn names_become_folder_safe_ids_and_passwords_have_a_floor() {
        assert_eq!(slug("Ana María"), "ana-maria");
        assert_eq!(slug("  ../Mom!! "), "mom");
        let people = People::open(scratch());
        assert!(people.add("Mom", "short", MEMBER).is_err());
        assert!(people.add("", "long enough", MEMBER).is_err());
        people.add("Mom", "long enough", MEMBER).unwrap();
        assert!(people.add("mom", "long enough", MEMBER).is_err(), "one id, one person");
    }

    // A removed person's id is never given again: everything kept by it (their private folder,
    // sessions, stars, the bin, pins, grants) stays theirs. A newcomer of the same name gets a
    // new id, and signs in and recovers with the same name as before.
    #[test]
    fn a_removed_persons_id_is_never_given_again_but_their_name_still_signs_in() {
        let file = scratch();
        let people = People::open(file.clone());
        people.add("Mom", "first password", MEMBER).unwrap();
        people.set_password("mom", "first password", "old moms password").unwrap();
        people.remove("mom").unwrap();
        assert!(people.was_removed("mom") && people.get("mom").is_none());
        assert_eq!(people.sign_in("Mom", "old moms password").unwrap_err(), SignInError::Wrong);
        let mom = people.add("Mom", "first password", MEMBER).unwrap();
        assert_eq!((mom.id.as_str(), mom.login.as_str(), mom.name.as_str()), ("mom-2", "mom", "Mom"));
        assert!(people.add("mom", "first password", MEMBER).unwrap_err().starts_with(TAKEN), "one login, one person");
        let recovery = people.set_password("mom-2", "first password", "new moms password").unwrap().unwrap();
        assert_eq!(people.sign_in("Mom", "new moms password").unwrap().0.id, "mom-2");
        assert_eq!(people.recover("mom", &recovery, "newer moms password").unwrap().id, "mom-2");
        assert_eq!(people.sign_in("mom", "newer moms password").unwrap().0.id, "mom-2");
        // Kept across a restart: removed again, the next Mom is mom-3.
        let again = People::open(file.clone());
        assert_eq!(again.sign_in("mom", "newer moms password").unwrap().0.id, "mom-2");
        again.remove("mom-2").unwrap();
        assert_eq!(again.add("Mom", "first password", MEMBER).unwrap().id, "mom-3");
        assert!(People::open(file.clone()).was_removed("mom-2"));
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    // Asked again for the password of someone signed in (Master): only their own counts, never
    // that of someone whose login reads like their id.
    #[test]
    fn a_password_asked_again_is_checked_against_the_id_not_a_login() {
        let people = People::open(scratch());
        people.add("Mom", "first password", MEMBER).unwrap();
        people.remove("mom").unwrap();
        assert_eq!(people.add("Mom", "moms password", MEMBER).unwrap().id, "mom-2");
        let other = people.add("Mom 2", "others password", MEMBER).unwrap();
        assert_eq!((other.id.as_str(), other.login.as_str()), ("mom-2-2", "mom-2"));
        assert_eq!(people.sign_in("Mom 2", "others password").unwrap().0.id, "mom-2-2");
        assert_eq!(people.sign_in_as("mom-2", "others password").unwrap_err(), SignInError::Wrong);
        assert_eq!(people.sign_in_as("mom-2", "moms password").unwrap().0.id, "mom-2");
        assert_eq!(people.sign_in_as("nobody", "moms password").unwrap_err(), SignInError::Wrong);
    }

    #[test]
    fn a_numbered_id_is_still_an_id_and_skips_what_the_box_still_holds() {
        let people = People::open(scratch());
        let long = "A".repeat(MAX_NAME);
        people.add(&long, "first password", MEMBER).unwrap();
        people.remove(&long.to_lowercase()).unwrap();
        let again = people.add(&long, "first password", MEMBER).unwrap();
        assert!(again.id.chars().count() <= MAX_NAME && crate::layout::valid_person(&again.id) && again.id.ends_with("-2"), "{}", again.id);
        assert_eq!(again.login, long.to_lowercase());
        // An id something on the box still holds is passed over.
        let sam = people.add_with("Sam", "first password", MEMBER, &|id| id == "sam" || id == "sam-2").unwrap();
        assert_eq!((sam.id.as_str(), sam.login.as_str()), ("sam-3", "sam"));
        assert_eq!(fresh_id("x", &|_| true).unwrap_err(), NO_FREE_ID);
    }

    #[test]
    fn leftovers_of_people_removed_before_are_kept_as_removed() {
        let people = People::open(scratch());
        people.add("Sam", "first password", MEMBER).unwrap();
        let kept = people.retire_leftovers(["sam", "alex", "owner", "../etc", "Bad Id", ""].map(String::from)).unwrap();
        assert_eq!(kept, vec!["alex".to_string()], "only ids nobody has now");
        assert!(people.retire_leftovers(["alex".to_string()]).unwrap().is_empty(), "once");
        assert_eq!(people.add("Alex", "first password", MEMBER).unwrap().id, "alex-2");
    }

    // Adds and removals at once never give one id twice.
    #[test]
    fn adding_and_removing_at_once_never_gives_an_id_twice() {
        let people = std::sync::Arc::new(People::open(scratch()));
        let threads: Vec<_> = (0..4)
            .map(|_| {
                let people = people.clone();
                std::thread::spawn(move || {
                    let mut given = Vec::new();
                    for _ in 0..3 {
                        if let Ok(p) = people.add("Pat", "first password", MEMBER) {
                            given.push(p.id.clone());
                            people.remove(&p.id).unwrap();
                        }
                    }
                    given
                })
            })
            .collect();
        let mut all: Vec<String> = threads.into_iter().flat_map(|t| t.join().unwrap()).collect();
        let count = all.len();
        all.sort();
        all.dedup();
        assert!(count > 0 && all.len() == count, "{all:?}");
    }

    // A people file that is there but cannot be read lists the Owner alone: nobody may then be
    // taken as removed, and nothing is written over it.
    #[test]
    fn an_unreadable_people_file_is_never_taken_as_everyone() {
        let file = scratch();
        let people = People::open(file.clone());
        people.add("Mom", "first password", MEMBER).unwrap();
        assert!(people.read_whole());
        let good = std::fs::read(&file).unwrap();
        std::fs::write(&file, &good[..good.len() / 2]).unwrap();
        let broken = People::open(file.clone());
        assert!(!broken.read_whole());
        assert_eq!(broken.list().len(), 1, "the Owner alone is listed");
        assert!(broken.retire_leftovers(["mom".to_string()]).is_err());
        assert!(broken.add("Dad", "first password", MEMBER).is_err());
        assert!(broken.set_password(OWNER, "", "owner password").is_err());
        assert!(!broken.was_removed("mom"));
        assert_eq!(std::fs::read(&file).unwrap(), &good[..good.len() / 2], "left as it was");
        std::fs::write(&file, &good).unwrap();
        assert!(People::open(file.clone()).read_whole());
        // A list of removed ids that cannot be read: nobody is added, since one could be given again.
        std::fs::write(file.with_file_name("people-removed.json"), b"[\"mo").unwrap();
        assert_eq!(People::open(file.clone()).add("Dad", "first password", MEMBER).unwrap_err(), UNREADABLE);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn changing_a_password_needs_the_old_one() {
        let people = People::open(scratch());
        people.add("Mom", "first password", MEMBER).unwrap();
        assert!(people.set_password("mom", "not it at all", "second password").is_err());
        people.set_password("mom", "first password", "second password").unwrap();
        assert!(people.sign_in("mom", "second password").is_ok());
        // The owner sets a first password without an old one.
        people.set_password(OWNER, "", "owner password").unwrap();
        assert!(people.sign_in(OWNER, "owner password").is_ok());
    }
}

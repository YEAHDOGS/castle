//! The kernel's own file encryption (fscrypt, version 2 policies) under each person's space.
//!
//! space.rs seals what is inside every file of `People/<id>/`. This is the layer under it,
//! done by the Linux kernel: file names, folder names, link targets and the contents once
//! more. The key the kernel gets is made from the person's space key, so their password and
//! their recovery key open both layers and nothing new has to be kept. It is the same
//! arithmetic and the same kernel calls as `os/tools/castle/box/fscrypt/castle-fscrypt`
//! (which stays the tool for looking at a box and for moving a folder that has files), so a
//! folder protected by either opens with the other.
//!
//! **Only where the box was set up for it.** `CASTLE_FSCRYPT` says so, read once at start:
//!
//! - unset or `off`: nothing here runs. No kernel call is made and every folder is used as it
//!   always was. This is every box until someone sets it.
//! - `on`: a new private space is made protected or not made at all; a protected folder is
//!   opened when its person's device asks and closed when their last device is gone. A folder
//!   that already held files when its space was made stays as it is and keeps working.
//! - `required`: as `on`, and nothing in a private space opens unless the kernel layer is
//!   under it. A folder that is not protected stays shut to its own person until it is.
//!
//! Any other value stops the daemon at start, rather than guess.
//!
//! **Open and closed.** A folder is open while its key is in the kernel. That is per person,
//! not per device: the first signed-in device of theirs that asks puts the key in (`hold`),
//! and it comes out when no device of theirs is signed in with what opens the space any more
//! (`settle`, called whenever a session ends and every few seconds for the ones that ran
//! out). Both decide under one lock, with the sessions read inside it, so a sign-in and a
//! sign-out at the same moment cannot leave a signed-in person shut or a signed-out one open.
//!
//! A file still open in some program (a film still streaming) keeps the kernel from letting
//! go of that file: the key is out, new opens are refused, and the folder finishes closing
//! once the file is closed. `settle` asks again until it has.
//!
//! The kernel keeps a key across a restart of the daemon alone, so `start` closes every
//! protected folder whose person has no device signed in. A restart of the computer empties
//! the kernel, and a device still signed in opens its person's folder again on its next call.
//!
//! **What this file does not do.** It never protects a folder that has files in it (the
//! kernel cannot; that is `castle-fscrypt migrate`), never removes a file, and never touches
//! anything outside `People/`.

// The kernel calls are only made on Linux; elsewhere their numbers are still checked by the tests.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::collections::{HashMap, HashSet};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, RwLock};

use crate::space::Key;

/// The setting: `off` (or unset), `on`, `required`.
pub const ENV: &str = "CASTLE_FSCRYPT";
/// How often the folders of people whose sessions ran out are closed, and a folder that was
/// busy is asked again. `CASTLE_FSCRYPT_SWEEP_SECS` changes it (the tests use 1).
pub const SWEEP_SECS: u64 = 20;

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Mode {
    Off,
    On,
    Required,
}

impl Mode {
    pub fn parse(text: &str) -> Result<Self, String> {
        match text.trim().to_ascii_lowercase().as_str() {
            "" | "off" => Ok(Mode::Off),
            "on" => Ok(Mode::On),
            "required" => Ok(Mode::Required),
            other => Err(format!("{ENV}={other} is not a setting: use off, on or required")),
        }
    }

    pub fn from_env() -> Result<Self, String> {
        Self::parse(&std::env::var(ENV).unwrap_or_default())
    }
}

// ---- keys ----

pub const MASTER_BYTES: usize = 64;
pub const ID_BYTES: usize = 16;
/// The name the kernel gives a key. Not a secret: it is written in every protected folder.
pub type KeyId = [u8; ID_BYTES];

/// Castle's own labels, as in castle-fscrypt. The space key is never handed to the kernel as
/// it is, so the two layers never run one key through two ciphers.
const MASTER_SALT: &[u8] = b"castle-fscrypt-v1";
const MASTER_INFO: &[u8] = b"person-space master key";

/// Overwrites `bytes` with zeros in a way the compiler may not drop.
pub fn wipe(bytes: &mut [u8]) {
    for b in bytes.iter_mut() {
        // SAFETY: `b` is a valid, exclusive reference to one byte.
        unsafe { std::ptr::write_volatile(b, 0) };
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
}

/// The 64-byte key the kernel is given. Zeroed when dropped.
pub struct MasterKey([u8; MASTER_BYTES]);

impl MasterKey {
    pub fn bytes(&self) -> &[u8; MASTER_BYTES] {
        &self.0
    }
}

impl Drop for MasterKey {
    fn drop(&mut self) {
        wipe(&mut self.0);
    }
}

const BLOCK: usize = 128;

fn hmac_sha512(key: &[u8], parts: &[&[u8]]) -> [u8; 64] {
    use sha2::{Digest, Sha512};
    let mut block = [0u8; BLOCK];
    if key.len() > BLOCK {
        let short: [u8; 64] = Sha512::digest(key).into();
        block[..64].copy_from_slice(&short);
    } else {
        block[..key.len()].copy_from_slice(key);
    }
    let mut pad = [0u8; BLOCK];
    for (p, b) in pad.iter_mut().zip(block.iter()) {
        *p = b ^ 0x36;
    }
    let mut inner = Sha512::new();
    inner.update(pad);
    for part in parts {
        inner.update(part);
    }
    let mut first: [u8; 64] = inner.finalize().into();
    for (p, b) in pad.iter_mut().zip(block.iter()) {
        *p = b ^ 0x5c;
    }
    let mut outer = Sha512::new();
    outer.update(pad);
    outer.update(first);
    let out = outer.finalize().into();
    wipe(&mut block);
    wipe(&mut pad);
    wipe(&mut first);
    out
}

/// HKDF (RFC 5869) with SHA-512.
fn hkdf_sha512(key: &[u8], salt: &[u8], info: &[u8], out: &mut [u8]) {
    let zeros = [0u8; 64];
    let mut prk = hmac_sha512(if salt.is_empty() { &zeros } else { salt }, &[key]);
    let mut last = [0u8; 64];
    let mut filled = 0;
    let mut counter = 1u8;
    while filled < out.len() {
        let before: &[u8] = if counter == 1 { &[] } else { &last };
        let mut next = hmac_sha512(&prk, &[before, info, &[counter]]);
        let take = (out.len() - filled).min(64);
        out[filled..filled + take].copy_from_slice(&next[..take]);
        last.copy_from_slice(&next);
        wipe(&mut next);
        filled += take;
        counter += 1;
    }
    wipe(&mut prk);
    wipe(&mut last);
}

/// The key the kernel is given, made from a person's 32-byte space key.
pub fn master_key(space: &Key) -> MasterKey {
    let mut master = MasterKey([0u8; MASTER_BYTES]);
    hkdf_sha512(space, MASTER_SALT, MASTER_INFO, &mut master.0);
    master
}

/// The name the kernel will give `master` (fs/crypto: HKDF-SHA512, no salt, info "fscrypt\0"
/// and the byte 1). Working it out here lets a wrong key be refused before the kernel is
/// given it.
pub fn key_identifier(master: &MasterKey) -> KeyId {
    let mut id = [0u8; ID_BYTES];
    hkdf_sha512(&master.0, b"", b"fscrypt\x00\x01", &mut id);
    id
}

// ---- what the kernel calls things (include/uapi/linux/fscrypt.h) ----

const fn ioc(direction: u32, number: u32, size: u32) -> u32 {
    (direction << 30) | (size << 16) | ((b'f' as u32) << 8) | number
}

const IOC_WRITE: u32 = 1;
const IOC_READ: u32 = 2;
pub const IOC_SET_POLICY: u32 = ioc(IOC_READ, 19, 12);
pub const IOC_GET_POLICY_EX: u32 = ioc(IOC_READ | IOC_WRITE, 22, 9);
pub const IOC_ADD_KEY: u32 = ioc(IOC_READ | IOC_WRITE, 23, 80);
pub const IOC_REMOVE_KEY: u32 = ioc(IOC_READ | IOC_WRITE, 24, 64);
pub const IOC_KEY_STATUS: u32 = ioc(IOC_READ | IOC_WRITE, 26, 128);

/// How a folder is protected.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Policy {
    /// Not at all.
    Plain,
    /// The way this file does it, under the key with this name.
    V2(KeyId),
    /// Some other way (version 1), which is neither opened nor changed here.
    Other,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum KeyState {
    Absent,
    Present,
    /// Taken out, but a file under it is still open in some program.
    HalfRemoved,
}

#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Removed {
    NotThere,
    Gone,
    /// The key is out; files that were open stay readable until they are closed.
    FilesBusy,
    /// Another account on the computer put the same key in and still holds it.
    OtherAccounts,
}

#[derive(Clone, PartialEq, Debug)]
pub enum Fault {
    /// This computer, kernel or file system cannot protect that folder.
    Unsupported(String),
    Failed(String),
}

impl Fault {
    fn text(&self) -> &str {
        match self {
            Fault::Unsupported(why) | Fault::Failed(why) => why,
        }
    }
}

/// The kernel calls. Behind a trait so everything that decides when to make them can be
/// tested on any computer; `linux::Calls` is the real one.
pub trait Kernel: Send + Sync {
    fn policy(&self, dir: &Path) -> Result<Policy, Fault>;
    /// `outside` is a folder on the same file system that the key does not protect.
    fn key_state(&self, outside: &Path, id: &KeyId) -> Result<KeyState, Fault>;
    fn add_key(&self, outside: &Path, key: &MasterKey) -> Result<KeyId, Fault>;
    fn remove_key(&self, outside: &Path, id: &KeyId) -> Result<Removed, Fault>;
    /// Protects an empty folder under a key that is in the kernel.
    fn set_policy(&self, dir: &Path, id: &KeyId) -> Result<(), Fault>;
}

/// For a computer that has no fscrypt at all.
struct NoKernel;

const NOT_LINUX: &str = "the kernel's file encryption is only on Linux (x86-64, arm64, riscv64)";

impl Kernel for NoKernel {
    fn policy(&self, _: &Path) -> Result<Policy, Fault> {
        Err(Fault::Unsupported(NOT_LINUX.into()))
    }
    fn key_state(&self, _: &Path, _: &KeyId) -> Result<KeyState, Fault> {
        Err(Fault::Unsupported(NOT_LINUX.into()))
    }
    fn add_key(&self, _: &Path, _: &MasterKey) -> Result<KeyId, Fault> {
        Err(Fault::Unsupported(NOT_LINUX.into()))
    }
    fn remove_key(&self, _: &Path, _: &KeyId) -> Result<Removed, Fault> {
        Err(Fault::Unsupported(NOT_LINUX.into()))
    }
    fn set_policy(&self, _: &Path, _: &KeyId) -> Result<(), Fault> {
        Err(Fault::Unsupported(NOT_LINUX.into()))
    }
}

#[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64")))]
mod linux {
    use super::{Fault, Kernel, KeyId, KeyState, MasterKey, Policy, Removed, ID_BYTES, MASTER_BYTES};
    use std::ffi::{c_int, c_ulong};
    use std::fs::File;
    use std::os::fd::AsRawFd;
    use std::path::Path;

    unsafe extern "C" {
        fn ioctl(fd: c_int, request: c_ulong, ...) -> c_int;
        fn prctl(option: c_int, ...) -> c_int;
    }

    const ENOTTY: i32 = 25;
    const EINVAL: i32 = 22;
    const ENOSYS: i32 = 38;
    const ENODATA: i32 = 61;
    const EOPNOTSUPP: i32 = 95;
    const EDQUOT: i32 = 122;
    const ENOKEY: i32 = 126;

    const POLICY_V2: u8 = 2;
    const MODE_AES_256_XTS: u8 = 1;
    const MODE_AES_256_CTS: u8 = 4;
    /// Names padded to 32 bytes, so their length says little.
    const FLAG_PAD_32: u8 = 0x03;
    const KEY_SPEC_IDENTIFIER: u32 = 2;
    const STATUS_PRESENT: u32 = 2;
    const STATUS_HALF_REMOVED: u32 = 3;
    const REMOVAL_FILES_BUSY: u32 = 1;
    const REMOVAL_OTHER_USERS: u32 = 2;

    const PR_GET_DUMPABLE: c_int = 3;
    const PR_SET_DUMPABLE: c_int = 4;

    pub struct Calls;

    /// A folder itself, never what a link points to.
    fn open(dir: &Path) -> Result<File, Fault> {
        match std::fs::symlink_metadata(dir) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => return Err(Fault::Failed(format!("{} is not a folder (a link is not followed)", dir.display()))),
            Err(e) => return Err(Fault::Failed(format!("{}: {e}", dir.display()))),
        }
        File::open(dir).map_err(|e| Fault::Failed(format!("{}: {e}", dir.display())))
    }

    fn call(file: &File, request: u32, arg: &mut [u8]) -> Result<(), i32> {
        // SAFETY: `arg` is at least as long as the structure `request` names (the callers
        // build each one to its size), and the kernel writes only inside that structure.
        let done = unsafe { ioctl(file.as_raw_fd(), request as c_ulong, arg.as_mut_ptr()) };
        if done == 0 { Ok(()) } else { Err(std::io::Error::last_os_error().raw_os_error().unwrap_or(0)) }
    }

    fn why(errno: i32) -> String {
        std::io::Error::from_raw_os_error(errno).to_string()
    }

    /// type, reserved, identifier (16 of 32): 40 bytes.
    fn key_spec(arg: &mut [u8], id: &KeyId) {
        arg[..4].copy_from_slice(&KEY_SPEC_IDENTIFIER.to_ne_bytes());
        arg[8..8 + ID_BYTES].copy_from_slice(id);
    }

    fn word(arg: &[u8], at: usize) -> u32 {
        u32::from_ne_bytes([arg[at], arg[at + 1], arg[at + 2], arg[at + 3]])
    }

    impl Kernel for Calls {
        fn policy(&self, dir: &Path) -> Result<Policy, Fault> {
            let file = open(dir)?;
            let mut arg = [0u8; 32];
            arg[..8].copy_from_slice(&24u64.to_ne_bytes());
            match call(&file, super::IOC_GET_POLICY_EX, &mut arg) {
                Ok(()) => {}
                Err(ENODATA) => return Ok(Policy::Plain),
                Err(EOPNOTSUPP) => {
                    return Err(Fault::Unsupported(format!(
                        "the file system under {} has file encryption switched off, or this kernel was built without it (see castle-fscrypt check)",
                        dir.display()
                    )));
                }
                Err(ENOTTY | EINVAL | ENOSYS) => return Err(Fault::Unsupported(format!("the file system under {} cannot be protected by this kernel", dir.display()))),
                Err(e) => return Err(Fault::Failed(format!("{}: {}", dir.display(), why(e)))),
            }
            if arg[8] != POLICY_V2 {
                return Ok(Policy::Other);
            }
            let mut id = [0u8; ID_BYTES];
            id.copy_from_slice(&arg[16..16 + ID_BYTES]);
            Ok(Policy::V2(id))
        }

        fn key_state(&self, outside: &Path, id: &KeyId) -> Result<KeyState, Fault> {
            let file = open(outside)?;
            let mut arg = [0u8; 128];
            key_spec(&mut arg, id);
            call(&file, super::IOC_KEY_STATUS, &mut arg).map_err(|e| Fault::Failed(format!("the kernel would not say whether a key is in: {}", why(e))))?;
            Ok(match word(&arg, 64) {
                STATUS_PRESENT => KeyState::Present,
                STATUS_HALF_REMOVED => KeyState::HalfRemoved,
                _ => KeyState::Absent,
            })
        }

        fn add_key(&self, outside: &Path, key: &MasterKey) -> Result<KeyId, Fault> {
            let file = open(outside)?;
            let mut arg = [0u8; 80 + MASTER_BYTES];
            arg[..4].copy_from_slice(&KEY_SPEC_IDENTIFIER.to_ne_bytes());
            arg[40..44].copy_from_slice(&(MASTER_BYTES as u32).to_ne_bytes());
            arg[80..].copy_from_slice(key.bytes());
            let done = call(&file, super::IOC_ADD_KEY, &mut arg);
            let mut id = [0u8; ID_BYTES];
            id.copy_from_slice(&arg[8..8 + ID_BYTES]);
            super::wipe(&mut arg);
            match done {
                Ok(()) => Ok(id),
                Err(EDQUOT) => Err(Fault::Failed("this account holds as many keys as the kernel allows (/proc/sys/kernel/keys/maxkeys)".into())),
                Err(EOPNOTSUPP | ENOTTY) => Err(Fault::Unsupported(format!("the file system under {} takes no keys", outside.display()))),
                Err(e) => Err(Fault::Failed(format!("the kernel refused the key: {}", why(e)))),
            }
        }

        fn remove_key(&self, outside: &Path, id: &KeyId) -> Result<Removed, Fault> {
            let file = open(outside)?;
            let mut arg = [0u8; 64];
            key_spec(&mut arg, id);
            match call(&file, super::IOC_REMOVE_KEY, &mut arg) {
                Ok(()) => {}
                Err(ENOKEY) => return Ok(Removed::NotThere),
                Err(e) => return Err(Fault::Failed(format!("the kernel would not take the key out: {}", why(e)))),
            }
            let left = word(&arg, 40);
            Ok(if left & REMOVAL_OTHER_USERS != 0 {
                Removed::OtherAccounts
            } else if left & REMOVAL_FILES_BUSY != 0 {
                Removed::FilesBusy
            } else {
                Removed::Gone
            })
        }

        fn set_policy(&self, dir: &Path, id: &KeyId) -> Result<(), Fault> {
            let file = open(dir)?;
            let mut arg = [0u8; 24];
            arg[..4].copy_from_slice(&[POLICY_V2, MODE_AES_256_XTS, MODE_AES_256_CTS, FLAG_PAD_32]);
            arg[8..].copy_from_slice(id);
            match call(&file, super::IOC_SET_POLICY, &mut arg) {
                Ok(()) => {}
                Err(EOPNOTSUPP | ENOTTY) => return Err(Fault::Unsupported(format!("the file system under {} cannot be protected as it is", dir.display()))),
                Err(e) => return Err(Fault::Failed(format!("the kernel would not protect {}: {}", dir.display(), why(e)))),
            }
            file.sync_all().map_err(|e| Fault::Failed(format!("{}: {e}", dir.display())))
        }
    }

    /// See `super::no_core_dumps`.
    pub fn no_core_dumps() -> Result<(), String> {
        // SAFETY: plain prctl calls with integer arguments.
        let set = unsafe { prctl(PR_SET_DUMPABLE, 0 as c_ulong, 0 as c_ulong, 0 as c_ulong, 0 as c_ulong) };
        let now = unsafe { prctl(PR_GET_DUMPABLE, 0 as c_ulong, 0 as c_ulong, 0 as c_ulong, 0 as c_ulong) };
        if set == 0 && now == 0 { Ok(()) } else { Err(format!("the kernel would not turn core dumps off for this process ({})", std::io::Error::last_os_error())) }
    }
}

/// Tells the kernel never to write this process's memory out: no core dump when it crashes,
/// and no other program of the same account may read its memory or attach to it.
///
/// While someone is signed in, the daemon's memory holds what opens their space. A core
/// limit of 0 (`LimitCORE=0`) is not enough by itself: where crashes go to a program
/// (`core_pattern` starting with `|`, as with systemd-coredump) the kernel does not look at
/// the limit and hands that program the whole memory; whether it is then kept is that
/// program's choice. This is asked of the kernel itself, before it starts any dump. It is
/// per process and does not pass to programs the daemon starts (those hold no keys).
/// On anything but Linux it does nothing.
pub fn no_core_dumps() -> Result<(), String> {
    #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64")))]
    {
        linux::no_core_dumps()
    }
    #[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64"))))]
    {
        Ok(())
    }
}

// ---- when to make the calls ----

const UNAVAILABLE: &str = "your private space could not be opened: the box's encryption is busy, try again";
const GONE: &str = "signed out: connect to this box again";

/// What `start` found.
#[derive(Default, Debug, PartialEq)]
pub struct Report {
    /// People whose folder is protected.
    pub protected: Vec<String>,
    /// People whose folder is not (it had files before, or its space is not made yet).
    pub plain: Vec<String>,
    /// Protected folders left open by an earlier run with nobody signed in, closed now.
    pub closed: Vec<String>,
    /// What stands in the way of protecting anything here, if something does.
    pub problem: Option<String>,
}

pub struct Keeper {
    mode: Mode,
    /// `<vault>/People`: every person's folder is in it, and it is never protected itself.
    people: PathBuf,
    kernel: Box<dyn Kernel>,
    /// Whose folder this daemon has open, and under which key. Read on every call a signed-in
    /// device makes; written only while `work` is held.
    open: RwLock<HashMap<String, KeyId>>,
    /// (`on` only) Folders seen unprotected with files in them: used as they are, and not
    /// asked about again until the next sweep. Read and written like `open`.
    plain: RwLock<HashSet<String>>,
    work: Mutex<Work>,
}

#[derive(Default)]
struct Work {
    /// The key is out, but a file was still open: asked again until the folder is closed.
    closing: HashMap<String, KeyId>,
    /// What has been said in the log already, so a thing is said once.
    said: HashSet<String>,
}

impl Keeper {
    /// A box that was not set up for this: nothing is ever called.
    pub fn off() -> Self {
        Self::with(Mode::Off, PathBuf::new(), Box::new(NoKernel))
    }

    /// `people` is the vault's `People` folder.
    pub fn new(mode: Mode, people: PathBuf) -> Self {
        #[cfg(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64")))]
        let kernel: Box<dyn Kernel> = Box::new(linux::Calls);
        #[cfg(not(all(target_os = "linux", any(target_arch = "x86_64", target_arch = "aarch64", target_arch = "riscv64"))))]
        let kernel: Box<dyn Kernel> = Box::new(NoKernel);
        Self::with(mode, people, kernel)
    }

    pub fn with(mode: Mode, people: PathBuf, kernel: Box<dyn Kernel>) -> Self {
        Self { mode, people, kernel, open: RwLock::default(), plain: RwLock::default(), work: Mutex::default() }
    }

    pub fn mode(&self) -> Mode {
        self.mode
    }

    /// A person's folder, for an id that names one and nothing else.
    fn folder(&self, person: &str) -> Result<PathBuf, String> {
        if person.is_empty() || crate::people::slug(person) != person {
            return Err("that is not a person's folder".into());
        }
        Ok(self.people.join(person))
    }

    fn is_open(&self, person: &str) -> bool {
        self.open.read().is_ok_and(|open| open.contains_key(person))
    }

    /// Nothing to do for this person's call: their folder is open, or is one that is used
    /// as it is.
    fn settled(&self, person: &str) -> bool {
        self.is_open(person) || self.plain.read().is_ok_and(|plain| plain.contains(person))
    }

    fn set_plain(&self, person: &str, plain: bool) {
        if let Ok(mut set) = self.plain.write() {
            if plain { set.insert(person.to_string()) } else { set.remove(person) };
        }
    }

    fn say_once(&self, work: &mut Work, text: String) {
        if work.said.insert(text.clone()) {
            eprintln!("[castled] kernel encryption: {text}");
        }
    }

    /// Makes sure `person`'s folder is open for a device of theirs that carries `key`.
    /// `alive` says whether that device is still signed in, asked under the same lock that
    /// closing takes, so a device that was just signed out cannot open the folder again.
    ///
    /// Err is why their private space stays shut for this call. Nothing else of theirs is
    /// affected by it.
    pub fn hold(&self, person: &str, key: &Key, alive: impl FnOnce() -> bool) -> Result<(), String> {
        if self.mode == Mode::Off || self.settled(person) {
            return Ok(());
        }
        let mut work = self.work.lock().map_err(|_| UNAVAILABLE.to_string())?;
        if self.settled(person) {
            return Ok(());
        }
        if !alive() {
            return Err(GONE.into());
        }
        let dir = self.folder(person)?;
        if std::fs::symlink_metadata(&dir).is_err() {
            // Not there yet. Made here, empty, so it is protected before anything is in it.
            std::fs::create_dir(&dir).map_err(|_| "your private folder could not be made".to_string())?;
        }
        let master = master_key(key);
        let expected = key_identifier(&master);
        match self.kernel.policy(&dir) {
            Ok(Policy::V2(id)) if id == expected => {
                self.put_in(&master, &expected)?;
                work.closing.remove(person);
                self.open.write().map_err(|_| UNAVAILABLE.to_string())?.insert(person.to_string(), expected);
                Ok(())
            }
            Ok(Policy::V2(_)) => Err("your private folder on this box is locked under another key (an earlier account with this name?): ask the Owner".into()),
            Ok(Policy::Other) => Err("your private folder is protected in a way Castle does not open: ask the Owner".into()),
            // A space made before the box was set up for this (or by `castled owner-password`),
            // with nothing in it yet: protected now, and open for the device that asked.
            Ok(Policy::Plain) if is_empty(&dir) => match self.protect(&dir, &master, &expected) {
                Ok(()) => {
                    self.open.write().map_err(|_| UNAVAILABLE.to_string())?.insert(person.to_string(), expected);
                    self.say_once(&mut work, format!("People/{person} was empty and is protected now"));
                    Ok(())
                }
                Err(Fault::Unsupported(why)) => self.left_plain(&mut work, person, &why),
                Err(Fault::Failed(why)) => Err(format!("your private space could not be encrypted on this box: {why}")),
            },
            Ok(Policy::Plain) => self.left_plain(&mut work, person, "it had files in it before it could be protected (see castle-fscrypt migrate)"),
            Err(Fault::Unsupported(why)) => self.left_plain(&mut work, person, &why),
            Err(Fault::Failed(why)) => Err(format!("your private space could not be opened: {why}")),
        }
    }

    /// A folder that is not protected and cannot be now: used as it is on an `on` box,
    /// shut on a `required` one.
    fn left_plain(&self, work: &mut Work, person: &str, why: &str) -> Result<(), String> {
        self.say_once(work, format!("People/{person} is not protected: {why}"));
        if self.mode == Mode::Required {
            return Err("your private space is shut: this box only opens private spaces that are encrypted under the kernel, and yours is not yet. Ask the Owner".into());
        }
        self.set_plain(person, true);
        Ok(())
    }

    /// Gives the kernel `master` and makes sure it named it as expected.
    fn put_in(&self, master: &MasterKey, expected: &KeyId) -> Result<(), String> {
        let got = self.kernel.add_key(&self.people, master).map_err(|fault| format!("your private space could not be opened: {}", fault.text()))?;
        if got != *expected {
            let _ = self.kernel.remove_key(&self.people, &got);
            return Err("your private space could not be opened: this kernel names keys in a way Castle does not know".into());
        }
        Ok(())
    }

    /// Protects the empty folder `dir` and leaves it open. Nothing is left behind when it
    /// cannot: a key this call put in is taken out again.
    fn protect(&self, dir: &Path, master: &MasterKey, expected: &KeyId) -> Result<(), Fault> {
        let was_in = self.kernel.key_state(&self.people, expected).is_ok_and(|state| state != KeyState::Absent);
        let got = self.kernel.add_key(&self.people, master)?;
        let done = if got == *expected { self.kernel.set_policy(dir, &got) } else { Err(Fault::Failed("this kernel names keys in a way Castle does not know".into())) };
        if done.is_err() && !was_in {
            let _ = self.kernel.remove_key(&self.people, &got);
        }
        done
    }

    /// A new private space: protects `person`'s folder under the key just made for it, and
    /// leaves it closed (the device that chose the password signs in again to open it).
    /// Ok(true) when it is protected now, Ok(false) when it is left as it was (an `off` box,
    /// or an `on` box and a folder that already has files). Err means the space must not be
    /// made: the caller gives up before anything is kept.
    pub fn protect_new(&self, person: &str, key: &Key) -> Result<bool, String> {
        if self.mode == Mode::Off {
            return Ok(false);
        }
        let mut work = self.work.lock().map_err(|_| UNAVAILABLE.to_string())?;
        let dir = self.folder(person)?;
        if std::fs::symlink_metadata(&dir).is_err() {
            std::fs::create_dir(&dir).map_err(|_| "your private folder could not be made".to_string())?;
        }
        match self.kernel.policy(&dir) {
            Ok(Policy::Plain) if is_empty(&dir) => {
                let master = master_key(key);
                let expected = key_identifier(&master);
                self.protect(&dir, &master, &expected).map_err(|fault| format!("your private space could not be encrypted on this box, so it was not made: {}", fault.text()))?;
                // Nobody holds it yet: out it comes.
                if let Ok(Removed::FilesBusy) | Err(_) = self.kernel.remove_key(&self.people, &expected) {
                    work.closing.insert(person.to_string(), expected);
                }
                self.set_plain(person, false);
                Ok(true)
            }
            Ok(Policy::Plain) if self.mode == Mode::Required => {
                Err("your private folder has files in it, and this box only keeps private spaces encrypted under the kernel, which starts from an empty folder. Move what is in it somewhere else first, choose your password, then move it back".into())
            }
            Ok(Policy::Plain) => {
                self.say_once(&mut work, format!("People/{person} had files before its space was made: it stays unprotected (see castle-fscrypt migrate)"));
                Ok(false)
            }
            Ok(Policy::V2(_) | Policy::Other) => Err("a locked folder from an earlier account with this name is in the way: the Owner removes it at the box first".into()),
            Err(fault) => Err(format!("this box is set to encrypt private spaces under the kernel and cannot, so yours was not made: {}", fault.text())),
        }
    }

    /// Takes back what `protect_new` did, when the space could not be kept after all: the
    /// folder is empty and under a key nobody has, so it is made again, plain.
    pub fn undo_new(&self, person: &str) {
        let Ok(_work) = self.work.lock() else { return };
        let Ok(dir) = self.folder(person) else { return };
        if matches!(self.kernel.policy(&dir), Ok(Policy::V2(_))) {
            let fresh = dir.with_extension(format!("plain-{}", crate::random_hex(4)));
            if std::fs::create_dir(&fresh).is_ok() {
                if std::fs::remove_dir(&dir).is_ok() {
                    if std::fs::rename(&fresh, &dir).is_err() {
                        let _ = std::fs::remove_dir(&fresh);
                        let _ = std::fs::create_dir(&dir);
                    }
                } else {
                    let _ = std::fs::remove_dir(&fresh);
                }
            } else if std::fs::remove_dir(&dir).is_ok() {
                let _ = std::fs::create_dir(&dir);
            }
        }
    }

    /// Takes one person's key out. The folder is no longer counted open from the first line
    /// on, so a device of theirs that asks meanwhile waits for this and then opens it again.
    fn close(&self, work: &mut Work, person: &str, id: KeyId) {
        if let Ok(mut open) = self.open.write() {
            open.remove(person);
        }
        match self.kernel.remove_key(&self.people, &id) {
            Ok(Removed::Gone | Removed::NotThere) => {
                work.closing.remove(person);
            }
            Ok(Removed::FilesBusy) => {
                work.closing.insert(person.to_string(), id);
            }
            Ok(Removed::OtherAccounts) => {
                work.closing.remove(person);
                self.say_once(work, format!("People/{person} stays open: another account on this computer put the same key in"));
            }
            Err(fault) => {
                work.closing.insert(person.to_string(), id);
                self.say_once(work, format!("People/{person} could not be closed: {}", fault.text()));
            }
        }
    }

    /// Closes the folder of everyone who has no device signed in any more, and finishes
    /// closing the ones that were busy. `live` answers the people who still have a device
    /// signed in with what opens their space (sessions.rs, `space_holders`); it is asked
    /// under the lock, so the answer cannot go stale before it is used.
    pub fn settle(&self, live: impl FnOnce() -> HashSet<String>) {
        if self.mode == Mode::Off {
            return;
        }
        let Ok(mut work) = self.work.lock() else { return };
        let live = live();
        self.settle_under(&mut work, &live);
    }

    fn settle_under(&self, work: &mut Work, live: &HashSet<String>) {
        let leaving: Vec<(String, KeyId)> = self.open.read().map(|open| open.iter().filter(|(person, _)| !live.contains(*person)).map(|(p, id)| (p.clone(), *id)).collect()).unwrap_or_default();
        for (person, id) in leaving {
            self.close(work, &person, id);
        }
        // A person in here is not open (opening takes them out), so asking again is safe.
        for (person, id) in work.closing.clone() {
            if !self.is_open(&person) {
                self.close(work, &person, id);
            }
        }
    }

    /// `settle`, and a look at what this daemon believes: a folder it counts as open whose
    /// key is no longer in the kernel (taken out at the box by hand) is forgotten, so the
    /// next call opens it again; folders seen unprotected are looked at afresh.
    pub fn sweep(&self, live: impl FnOnce() -> HashSet<String>) {
        if self.mode == Mode::Off {
            return;
        }
        let Ok(mut work) = self.work.lock() else { return };
        let live = live();
        self.settle_under(&mut work, &live);
        let believed: Vec<(String, KeyId)> = self.open.read().map(|open| open.iter().map(|(p, id)| (p.clone(), *id)).collect()).unwrap_or_default();
        for (person, id) in believed {
            if self.kernel.key_state(&self.people, &id) != Ok(KeyState::Present) {
                if let Ok(mut open) = self.open.write() {
                    open.remove(&person);
                }
            }
        }
        if let Ok(mut plain) = self.plain.write() {
            plain.clear();
        }
    }

    /// At start: says what is here, and closes every protected folder that an earlier run of
    /// the daemon left open and that nobody is signed in for.
    pub fn start(&self, live: impl FnOnce() -> HashSet<String>) -> Report {
        let mut report = Report::default();
        if self.mode == Mode::Off {
            return report;
        }
        let Ok(mut work) = self.work.lock() else { return report };
        let live = live();
        match self.kernel.policy(&self.people) {
            Ok(Policy::Plain) => {}
            Ok(_) => report.problem = Some(format!("{} is itself protected: the kernel allows no folder under one key inside a folder under another", self.people.display())),
            Err(fault) => report.problem = Some(fault.text().to_string()),
        }
        let mut names: Vec<String> = std::fs::read_dir(&self.people)
            .map(|entries| entries.flatten().filter(|e| e.file_type().is_ok_and(|t| t.is_dir())).filter_map(|e| e.file_name().into_string().ok()).collect())
            .unwrap_or_default();
        names.sort();
        for person in names {
            let Ok(dir) = self.folder(&person) else { continue };
            match self.kernel.policy(&dir) {
                Ok(Policy::V2(id)) => {
                    if !live.contains(&person) && self.kernel.key_state(&self.people, &id).is_ok_and(|state| state != KeyState::Absent) {
                        self.close(&mut work, &person, id);
                        report.closed.push(person.clone());
                    }
                    report.protected.push(person);
                }
                Ok(Policy::Plain) => report.plain.push(person),
                Ok(Policy::Other) | Err(_) => {}
            }
        }
        report
    }

    /// Whether a folder this daemon closed is still waiting for a program to let go of a file.
    #[cfg(test)]
    pub fn closing(&self, person: &str) -> bool {
        self.work.lock().is_ok_and(|work| work.closing.contains_key(person))
    }

    #[cfg(test)]
    pub fn counts_open(&self, person: &str) -> bool {
        self.is_open(person)
    }
}

fn is_empty(dir: &Path) -> bool {
    std::fs::read_dir(dir).is_ok_and(|mut entries| entries.next().is_none())
}

/// A person changes their own password (people.rs, `set_password`). When that makes their
/// private space, its folder is protected first, and the space is kept only if that worked:
/// on a box set up for this, no new space exists without the kernel layer under it.
pub fn set_password(keeper: &Keeper, people: &crate::people::People, id: &str, old: &str, new: &str) -> Result<Option<String>, String> {
    let mut protected = false;
    let done = people.set_password_with(id, old, new, &mut |key| {
        protected = keeper.protect_new(id, key)?;
        Ok(())
    });
    match &done {
        Ok(_) if protected => println!("[castled] kernel encryption: People/{id} is protected"),
        Err(_) if protected => keeper.undo_new(id),
        _ => {}
    }
    done
}

#[cfg(test)]
#[path = "fscrypt_tests.rs"]
mod tests;

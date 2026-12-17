//! Lock: the Owner's own encrypted folder, shut again by itself.
//!
//! Where it lives. On the box's big drive when it has one (`LOCK_PLACE` among its storage
//! places), in `<drive>/.castle/lock/`; anywhere else in `<vault>/.castle/lock/`. Both are
//! hidden folders that no vault route, search, library, tool, share or pin reaches, and the
//! host browser neither (host.rs). Once set up on the big drive, `lock-home.json` in the
//! castle's own state folder says so: with that drive unplugged Lock says it is missing, and
//! is never taken for one that was not set up.
//!
//! ```text
//! header.json          what opens it, sealed twice; what Argon2id costs; wrong tries
//! manifest.cstl        every name, folder, type, size and time, encrypted, padded to 4 KiB
//! blobs/<32 hex>.blob  one file's contents each, encrypted, under a random name
//! ```
//!
//! Nothing on disk says what is in it: not a name, an ending, a folder or a type. What the
//! disk does show is how many files there are, how long each one is, when each was written,
//! and the manifest's size to the nearest 4 KiB.
//!
//! The keys. A random 32-byte master key is made at set-up and kept only sealed
//! (XChaCha20-Poly1305): once under a key made from the PIN or passphrase and the castle
//! computer's own secret (Argon2id, with `lock.key` from the state folder as its secret input),
//! once under one made from a recovery key shown once. Every other key is made from the master key with
//! HKDF-SHA256: one for the manifest, one per file. A file is a random 16-byte nonce, then
//! 64 KiB chunks, each sealed under the file's nonce and the chunk's number, with the file's
//! own random id and whether the chunk is the last one as associated data. So a chunk that was
//! changed, moved, cut off, or put in another file's place does not open. All of it is
//! RustCrypto and ring; nothing here is a cipher of our own.
//!
//! Who opens it. The Owner alone, whatever else anyone was granted, and only on the signed-in
//! device (session) that gave the passphrase: the Owner's other devices each open it for
//! themselves. The box token names no device, so it opens nothing here. The master key is in
//! memory only while a session has Lock open and is overwritten with zeros when that ends:
//! after ten minutes without use, an hour at most however much it is used, on lock, on sign
//! out, and when the box stops. Uploads, downloads and links in progress stop there too.
//!
//! Crashes. Every file is written beside its place, synced, and then renamed over the old one.
//! A file's contents are in place before the manifest names them, and the manifest stops naming
//! a file before its contents are removed, so a crash leaves at worst a blob nothing names
//! (`verify_all` counts those), never a name without its contents.
//!
//! The PIN. Four to eight digits are few enough to try them all, so a PIN is worth something
//! only together with `lock.key`: 32 random bytes in the state folder. With that folder on the
//! computer's own disk and Lock on another drive, whoever has that drive alone has nothing to
//! guess at. With Lock in the vault, both may be on one disk, and without `--state` they are in
//! the same `.castle`: then whoever has that disk can try every PIN, and only a long passphrase
//! holds. On the box, ten wrong PINs in a row turn the PIN off until the recovery key sets a new one.
//!
//! What "the Owner alone" means. Castle can promise that no call opens Lock for anyone else:
//! not a member, an admin, Master, a share or a grant; and that being the Owner is not enough,
//! since each signed-in device has to give the PIN or passphrase itself. It can promise that a
//! device that was shut or signed out gets no more names, no more chunks and no working link
//! (a session ended some way that does not tell Lock is found within seconds), and that a
//! set-up, an opening or a new PIN such a device had begun is dropped, up to the moment the new
//! header is written. It cannot promise:
//!
//! - who is holding the device. Whatever acts as a session that has Lock open (a borrowed
//!   phone, a script in that browser, whoever took its sign-in) is the Owner here until it
//!   shuts. Whoever can sign a device in as the Owner (the box token does) still needs the PIN,
//!   but can use up its ten tries, and then only the recovery key helps;
//! - anything against whoever runs the computer: root, or Castle's own account, can read the
//!   key from memory while Lock is open, and take `lock.key`, the PIN as it is typed, or
//!   Castle itself and change it;
//! - that `lock.key` is the Owner's alone. The host browser closes `.castle`, not a state folder
//!   elsewhere, so there an admin with Master on can reach it. That opens nothing by itself
//!   (`header.json` stays closed), but then a PIN is all that guards a drive they also hold;
//! - anything about what already left: a file saved, a page still showing one, a picture of
//!   the screen, the few chunks already on their way when it was shut;
//! - that nobody knows it is there. The drive shows how many files, how long and when; a
//!   shut Lock tells the Owner's other devices only that it is set up (nothing about any
//!   queued or active import, and any waiting queue on disk is sealed under the Lock key);
//! - that a new PIN undoes an old leak. `change` and `recover` seal the same master key again,
//!   and the recovery key stays the one shown at set-up. Whoever has an older `header.json`
//!   with `lock.key` and the older PIN, or the recovery key and any `header.json`, still opens
//!   what is there. Only a new Lock, with the files put in again, has new keys.
//!
//! What this does not protect against, honestly: root on the box while Lock is open can read
//! the key from memory, and names and contents that passed through memory are not all wiped
//! (keys, chunk buffers and the manifest's plain bytes are). Someone holding the whole
//! computer, `lock.key` and the drive both, can try every PIN, and guess at a passphrase as fast
//! as Argon2id lets them, whatever `failed_tries` says; someone holding the drive could put
//! back an older copy of this folder, which would open as it was then. A deleted blob is an
//! ordinary delete. Losing both the PIN and the recovery key, or `header.json`, loses
//! everything in it: there is no other way in.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::fs::File;
use std::io::{self, BufRead, Read, Seek, SeekFrom, Write};
use std::mem::ManuallyDrop;
use std::path::{Path, PathBuf};
use std::sync::{Arc, Mutex, MutexGuard, RwLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use axum::{
    Json, Router,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Extension, Path as UrlPath, Query, State},
    http::{HeaderMap, HeaderValue, StatusCode, header},
    response::{IntoResponse, Response},
    routing::{MethodRouter, get, post, put},
};
use chacha20poly1305::aead::{AeadInOut, KeyInit};
use chacha20poly1305::{XChaCha20Poly1305, XNonce};
use futures_util::StreamExt;
use ring::hkdf;
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};
use subtle::ConstantTimeEq;

use crate::fscrypt::wipe;
use crate::people::OWNER;
use crate::{ApiError, ApiResult, Caller, META_DIR, Shared, Who, random_hex};

#[path = "lock_move.rs"]
mod moving;
pub(crate) use moving::GOING;
use moving::{Asked, MovingNow, Mover, WaitingNow};

const DIR: &str = "lock";
const HEADER_FILE: &str = "header.json";
const MANIFEST_FILE: &str = "manifest.cstl";
const BLOBS: &str = "blobs";
const BLOB_SUFFIX: &str = ".blob";
/// Half-written files are called this and some random letters, until they are renamed.
const TMP_PREFIX: &str = ".tmp-";
const VERSION: u32 = 1;
/// The header's own: 2 has the PIN and the computer's secret. A Castle that knows only 1 says
/// it cannot read it, rather than open it wrongly.
const HEADER_VERSION: u32 = 2;
/// The storage place (`<places>/<name>`) Lock is kept on, when the box has it.
const LOCK_PLACE: &str = "bigship";
/// In the castle's state folder: the computer's secret, and where Lock was set up.
const DEVICE_FILE: &str = "lock.key";
const HOME_FILE: &str = "lock-home.json";

const AAD_PASS: &[u8] = b"castle-lock-v1:wrap:pass";
const AAD_RECOVERY: &[u8] = b"castle-lock-v1:wrap:recovery";
const INFO_RECOVERY: &[u8] = b"castle-lock-v1:kek:recovery";
/// The manifest key's label, and the manifest's associated data.
const MANIFEST: &[u8] = b"castle-lock-v1:manifest";
/// The move-in queue key's label, and its associated data.
const WAITING: &[u8] = b"castle-lock-v1:waiting";
const INFO_FILE: &[u8] = b"castle-lock-v1:file:";
const AAD_CHUNK: &[u8] = b"castle-lock-v1:chunk:";
const FINGERPRINT: &[u8] = b"castle-lock-v1:recovery-fingerprint:";
const DEVICE_PRINT: &[u8] = b"castle-lock-v2:device-fingerprint:";

const KEY: usize = 32;
const TAG: usize = 16;
const NONCE: usize = 24;
const FILE_NONCE: usize = 16;
const SALT: usize = 16;
pub const CHUNK: usize = 64 * 1024;
const PAD: usize = 4096;

/// The header is a few hundred bytes; anything past this is not one.
const MAX_HEADER: u64 = 64 * 1024;
/// The manifest, padded (some 400,000 files). Never saved larger, so it always opens again.
const MAX_MANIFEST: usize = 128 * 1024 * 1024;
/// The most `read_file_range` answers in one piece. `read_file_to` has no limit.
#[allow(dead_code)] // only `read_file_range` asks, see there
pub const MAX_READ: u64 = 64 * 1024 * 1024;
const MAX_NAME: usize = 255;
/// Names in one path, the file's own included.
const MAX_DEPTH: usize = 32;
const MAX_MIME: usize = 200;
const ANY_MIME: &str = "application/octet-stream";
const MIN_PASSPHRASE: usize = 8;
/// Longer than anything typed: refused before it is hashed.
const MAX_PASSPHRASE: usize = 256;
const MAX_TICKETS: usize = 10_000;
const PIN: std::ops::RangeInclusive<usize> = 4..=8;
/// Wrong PINs in a row before it is turned off.
const PIN_TRIES: u32 = 10;

/// Wrong passphrases in a row before waiting starts, as for an account (people.rs).
const FREE_TRIES: u32 = 5;
const LONGEST_WAIT: Duration = Duration::from_secs(60 * 60);
/// Tries are forgotten this long after the last wait ended.
const FORGET_AFTER: Duration = Duration::from_secs(24 * 60 * 60);

// ---------------------------------------------------------------------------------------
// Errors
// ---------------------------------------------------------------------------------------

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum LockError {
    /// Not the Owner, or not on a signed-in device.
    Forbidden,
    /// This session has not opened Lock, or it shut again.
    Locked,
    NotSetUp,
    AlreadySetUp,
    WrongPassphrase,
    WrongRecoveryKey,
    /// Too many wrong PINs: only the recovery key helps now.
    PinOff,
    /// Too many wrong passphrases: try again after this long.
    Wait(Duration),
    /// The set-up was not confirmed in time, or another one was started.
    SetupExpired,
    BadInput(&'static str),
    NotFound,
    Exists,
    /// The part of the file asked for is not in it.
    Range,
    /// Something on disk is missing, or does not open: changed, cut short or swapped.
    Damaged(&'static str),
    /// It could not be written or read. Nothing changed.
    Storage,
    /// The change is in place, but the drive did not confirm that it will survive a power cut.
    Unsure,
}

pub type Result<T> = std::result::Result<T, LockError>;

impl std::fmt::Display for LockError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        let text = match self {
            Self::Forbidden => "Locked is the Owner's alone, on a device signed in to this castle",
            Self::Locked => "Locked is shut: open it with your PIN",
            Self::NotSetUp => "Locked is not set up yet",
            Self::AlreadySetUp => "Locked is already set up",
            Self::WrongPassphrase => "wrong PIN or passphrase",
            Self::WrongRecoveryKey => "that is not the recovery key",
            Self::PinOff => "that PIN is turned off after too many wrong tries: use your recovery key to set a new one",
            Self::Wait(wait) => return write!(f, "too many wrong tries: try again in {} min", wait.as_secs().div_ceil(60).max(1)),
            Self::SetupExpired => "that set-up ran out: start again, and write down the new recovery key",
            Self::BadInput(why) | Self::Damaged(why) => why,
            Self::NotFound => "not found",
            Self::Exists => "that name is already taken",
            Self::Range => "that part is not in the file",
            Self::Storage => "storage error: nothing was changed",
            Self::Unsure => "saved, but the drive did not confirm it: check the drive",
        };
        f.write_str(text)
    }
}

impl std::error::Error for LockError {}

/// Keeps the kind of an I/O error for the box's own log; its text could name a place.
fn storage(e: io::Error) -> LockError {
    eprintln!("[castled] lock: io error: {:?}", e.kind());
    LockError::Storage
}

// ---------------------------------------------------------------------------------------
// Keys
// ---------------------------------------------------------------------------------------

/// A 32-byte key, kept in one place on the heap (so moving it leaves no copy behind) and
/// overwritten with zeros when dropped.
pub struct ZeroizingKey(Box<[u8; KEY]>);

impl ZeroizingKey {
    fn zero() -> Self {
        Self(Box::new([0u8; KEY]))
    }

    fn random() -> Result<Self> {
        let mut key = Self::zero();
        fill_random(&mut key.0[..])?;
        Ok(key)
    }

    fn from_slice(bytes: &[u8]) -> Option<Self> {
        let mut key = Self::zero();
        if bytes.len() != KEY {
            return None;
        }
        key.0.copy_from_slice(bytes);
        Some(key)
    }

    fn bytes(&self) -> &[u8; KEY] {
        &self.0
    }

    fn same(&self, other: &Self) -> bool {
        self.0[..].ct_eq(&other.0[..]).into()
    }
}

impl Drop for ZeroizingKey {
    fn drop(&mut self) {
        // std::ptr::write_volatile and a compiler fence (fscrypt.rs).
        wipe(&mut self.0[..]);
        #[cfg(test)]
        tests::key_wiped(&self.0[..]);
    }
}

impl std::fmt::Debug for ZeroizingKey {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.write_str("ZeroizingKey(..)")
    }
}

/// Plain bytes that are overwritten with zeros when dropped.
struct Plain(Vec<u8>);

impl Drop for Plain {
    fn drop(&mut self) {
        // The whole allocation: a buffer used again may hold more than its length says.
        let room = self.0.capacity();
        self.0.clear();
        self.0.resize(room, 0);
        wipe(&mut self.0);
    }
}

/// A secret that came in a request body.
#[derive(Deserialize)]
#[serde(transparent)]
struct Secret(String);

impl Drop for Secret {
    fn drop(&mut self) {
        wipe(&mut std::mem::take(&mut self.0).into_bytes());
    }
}

fn fill_random(out: &mut [u8]) -> Result<()> {
    getrandom::fill(out).map_err(|_| LockError::Storage)
}

/// The cipher, with the copy of the key it holds overwritten when dropped (the crate does so
/// itself only with a feature this box does not build).
struct Cipher(Box<ManuallyDrop<XChaCha20Poly1305>>);

impl Cipher {
    fn new(key: &ZeroizingKey) -> Self {
        Self(Box::new(ManuallyDrop::new(XChaCha20Poly1305::new(key.bytes().into()))))
    }
}

impl Drop for Cipher {
    fn drop(&mut self) {
        let held: &mut ManuallyDrop<XChaCha20Poly1305> = &mut self.0;
        // SAFETY: dropped once, here, and never used again. What is left is memory this box
        // owns, exactly as long as the value was, which holds nothing but the key's bytes.
        unsafe {
            ManuallyDrop::drop(held);
            wipe(std::slice::from_raw_parts_mut(std::ptr::from_mut(held).cast::<u8>(), size_of::<XChaCha20Poly1305>()));
        }
    }
}

/// HKDF-SHA256 (RFC 5869) of `key`, for one purpose.
fn derive(key: &ZeroizingKey, info: &[&[u8]]) -> ZeroizingKey {
    let mut out = ZeroizingKey::zero();
    hkdf::Salt::new(hkdf::HKDF_SHA256, &[])
        .extract(key.bytes())
        .expand(info, hkdf::HKDF_SHA256)
        .and_then(|okm| okm.fill(&mut out.0[..]))
        .expect("32 bytes is a length HKDF gives");
    out
}

fn manifest_key(master: &ZeroizingKey) -> ZeroizingKey {
    derive(master, &[MANIFEST])
}

fn waiting_key(master: &ZeroizingKey) -> ZeroizingKey {
    derive(master, &[WAITING])
}

fn file_key(master: &ZeroizingKey, blob_id: &str) -> ZeroizingKey {
    derive(master, &[INFO_FILE, blob_id.as_bytes()])
}

/// Seals a small value whole: a random nonce, then the ciphertext and its tag.
fn seal(key: &ZeroizingKey, aad: &[u8], plain: &[u8]) -> Result<Vec<u8>> {
    let mut nonce = [0u8; NONCE];
    fill_random(&mut nonce)?;
    let mut body = Vec::with_capacity(plain.len() + TAG);
    body.extend_from_slice(plain);
    Cipher::new(key).0.encrypt_in_place(&XNonce::from(nonce), aad, &mut body).map_err(|_| LockError::Storage)?;
    let mut out = nonce.to_vec();
    out.append(&mut body);
    Ok(out)
}

fn open(key: &ZeroizingKey, aad: &[u8], sealed: &[u8]) -> Option<Plain> {
    let (nonce, body) = sealed.split_at_checked(NONCE)?;
    let mut plain = Plain(body.to_vec());
    Cipher::new(key).0.decrypt_in_place(&XNonce::try_from(nonce).ok()?, aad, &mut plain.0).ok()?;
    Some(plain)
}

fn chunk_nonce(file_nonce: &[u8; FILE_NONCE], index: u64) -> XNonce {
    let mut nonce = [0u8; NONCE];
    nonce[..FILE_NONCE].copy_from_slice(file_nonce);
    nonce[FILE_NONCE..].copy_from_slice(&index.to_le_bytes());
    nonce.into()
}

fn chunk_aad(blob_id: &str, last: bool) -> Vec<u8> {
    [AAD_CHUNK, blob_id.as_bytes(), &[u8::from(last)]].concat()
}

/// How many chunks hold `size` plain bytes: an empty file still has one.
fn chunks_of(size: u64) -> u64 {
    size.div_ceil(CHUNK as u64).max(1)
}

/// How long the blob of `size` plain bytes is.
fn sealed_len(size: u64) -> Option<u64> {
    size.checked_add(FILE_NONCE as u64)?.checked_add(chunks_of(size) * TAG as u64)
}

fn to_hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

/// Strict: an even number of hex digits and nothing else.
fn from_hex(text: &str) -> Option<Plain> {
    if !text.len().is_multiple_of(2) {
        return None;
    }
    let digit = |b: u8| (b as char).to_digit(16).map(|d| d as u8);
    let mut out = Plain(Vec::with_capacity(text.len() / 2));
    for [high, low] in text.as_bytes().as_chunks::<2>().0 {
        out.0.push((digit(*high)? << 4) | digit(*low)?);
    }
    Some(out)
}

/// A recovery key as it is shown: 64 hex digits in groups of four.
fn show_recovery(key: &ZeroizingKey) -> String {
    let mut out = String::with_capacity(79);
    for (i, b) in key.bytes().iter().enumerate() {
        if i > 0 && i % 2 == 0 {
            out.push('-');
        }
        for half in [b >> 4, b & 15] {
            out.push(char::from(b"0123456789ABCDEF"[half as usize]));
        }
    }
    out
}

/// A recovery key as someone typed it: dashes, spaces and small letters do not matter.
fn read_recovery(text: &str) -> Option<ZeroizingKey> {
    if text.len() > 256 {
        return None;
    }
    let mut digits = Secret(String::with_capacity(text.len()));
    digits.0.extend(text.chars().filter(|c| *c != '-' && !c.is_whitespace()));
    ZeroizingKey::from_slice(&from_hex(&digits.0)?.0)
}

/// A few letters that say which recovery key this is, without saying anything of the key
/// (which is 256 random bits, so a hash of it cannot be searched).
fn fingerprint(recovery: &ZeroizingKey) -> String {
    let hash = Sha256::new().chain_update(FINGERPRINT).chain_update(recovery.bytes()).finalize();
    to_hex(&hash[..8])
}

// ---------------------------------------------------------------------------------------
// The header
// ---------------------------------------------------------------------------------------

/// Which computer's secret this is, without saying anything of it (256 random bits again).
fn device_print(device: &ZeroizingKey) -> String {
    let hash = Sha256::new().chain_update(DEVICE_PRINT).chain_update(device.bytes()).finalize();
    to_hex(&hash[..8])
}

/// What Argon2id costs, kept in the header so a later Castle may ask for more.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
struct Cost {
    /// KiB of memory.
    m_cost: u32,
    t_cost: u32,
    p_cost: u32,
}

const COST: Cost = Cost { m_cost: 65536, t_cost: 3, p_cost: 1 };

impl Cost {
    /// A changed header must not be able to ask for all the memory there is.
    fn is_sane(&self) -> bool {
        (1..=16).contains(&self.p_cost) && (1..=64).contains(&self.t_cost) && (8 * self.p_cost..=1024 * 1024).contains(&self.m_cost)
    }
}

#[derive(Clone, Serialize, Deserialize)]
struct Header {
    version: u32,
    kdf: String,
    #[serde(flatten)]
    cost: Cost,
    /// Hex, like every value below that is bytes.
    salt: String,
    master_by_passphrase: String,
    master_by_recovery: String,
    recovery_fingerprint: String,
    failed_tries: u32,
    locked_until_unix: u64,
    /// How many digits the PIN has; 0 for a passphrase.
    #[serde(default)]
    pin_digits: u32,
    /// Which computer's secret (`device_print`) the PIN or passphrase needs; empty for none.
    #[serde(default)]
    device: String,
}

const KDF: &str = "argon2id";
const HEADER_DAMAGED: &str = "Locked's header could not be read: restore header.json";
const HEADER_MISSING: &str = "Locked's header.json is missing, and there are encrypted files: restore it";
const MANIFEST_DAMAGED: &str = "Locked's list of files does not open: restore manifest.cstl";
const FILE_DAMAGED: &str = "that file is damaged and does not open";
const BROKE_OFF: &str = "the upload broke off";
const UNPLUGGED: &str = "the drive Locked is on is not there: plug it in, then look again";
const DEVICE_GONE: &str = "this computer no longer has its part of the key: use your recovery key to set a new PIN";

/// The key made from a PIN or passphrase: Argon2id, version 0x13, with the computer's secret
/// when it needs one. Its working memory is wiped, since
/// the key can be worked out from it.
fn passphrase_key(passphrase: &str, salt: &[u8], cost: &Cost, device: Option<&ZeroizingKey>) -> Result<ZeroizingKey> {
    let params = argon2::Params::new(cost.m_cost, cost.t_cost, cost.p_cost, Some(KEY)).map_err(|_| LockError::Damaged(HEADER_DAMAGED))?;
    let blocks = params.block_count();
    let mut memory: Vec<argon2::Block> = Vec::new();
    memory.try_reserve_exact(blocks).map_err(|_| LockError::Storage)?;
    memory.resize(blocks, argon2::Block::new());
    let mut key = ZeroizingKey::zero();
    let (id, version) = (argon2::Algorithm::Argon2id, argon2::Version::V0x13);
    let argon = match device {
        Some(device) => argon2::Argon2::new_with_secret(device.bytes(), id, version, params).map_err(|_| LockError::Storage)?,
        None => argon2::Argon2::new(id, version, params),
    };
    let made = argon.hash_password_into_with_memory(passphrase.as_bytes(), salt, &mut key.0[..], &mut memory[..]);
    for block in &mut memory {
        for word in AsMut::<[u64]>::as_mut(block) {
            // SAFETY: `word` is a valid, exclusive reference.
            unsafe { std::ptr::write_volatile(word, 0) };
        }
    }
    std::sync::atomic::compiler_fence(std::sync::atomic::Ordering::SeqCst);
    made.map_err(|_| LockError::Storage)?;
    Ok(key)
}

/// How many digits a PIN has; 0 for anything that is not one.
fn pin_digits(passphrase: &str) -> u32 {
    if PIN.contains(&passphrase.len()) && passphrase.bytes().all(|b| b.is_ascii_digit()) { passphrase.len() as u32 } else { 0 }
}

fn check_passphrase(passphrase: &str) -> Result<()> {
    let long = passphrase.chars().count();
    if pin_digits(passphrase) == 0 && long < MIN_PASSPHRASE {
        return Err(LockError::BadInput("use a PIN of 4 to 8 digits, or a passphrase of at least 8 characters"));
    }
    if long > MAX_PASSPHRASE {
        return Err(LockError::BadInput("a passphrase can have at most 256 characters"));
    }
    Ok(())
}

impl Header {
    /// `master` sealed under `passphrase` and the computer's secret, with a new salt. Opened
    /// again before it is kept, so a header that cannot open is never written.
    fn wrap(&mut self, passphrase: &str, master: &ZeroizingKey, cost: Cost, device: &ZeroizingKey) -> Result<()> {
        let mut salt = [0u8; SALT];
        fill_random(&mut salt)?;
        let key = passphrase_key(passphrase, &salt, &cost, Some(device))?;
        let sealed = seal(&key, AAD_PASS, master.bytes())?;
        if !open(&key, AAD_PASS, &sealed).is_some_and(|back| bool::from(back.0.ct_eq(&master.bytes()[..]))) {
            return Err(LockError::Storage);
        }
        self.version = HEADER_VERSION;
        self.cost = cost;
        self.salt = to_hex(&salt);
        self.master_by_passphrase = to_hex(&sealed);
        self.pin_digits = pin_digits(passphrase);
        self.device = device_print(device);
        self.failed_tries = 0;
        self.locked_until_unix = 0;
        Ok(())
    }

    fn new(passphrase: &str, master: &ZeroizingKey, recovery: &ZeroizingKey, cost: Cost, device: &ZeroizingKey) -> Result<Self> {
        let mut header = Self {
            version: HEADER_VERSION,
            kdf: KDF.into(),
            cost,
            salt: String::new(),
            master_by_passphrase: String::new(),
            master_by_recovery: to_hex(&seal(&derive(recovery, &[INFO_RECOVERY]), AAD_RECOVERY, master.bytes())?),
            recovery_fingerprint: fingerprint(recovery),
            failed_tries: 0,
            locked_until_unix: 0,
            pin_digits: 0,
            device: String::new(),
        };
        header.wrap(passphrase, master, cost, device)?;
        if !header.by_recovery(recovery)?.is_some_and(|back| back.same(master)) {
            return Err(LockError::Storage);
        }
        Ok(header)
    }

    fn by_passphrase(&self, passphrase: &str, device: Option<&ZeroizingKey>) -> Result<Option<ZeroizingKey>> {
        let key = passphrase_key(passphrase, &Self::bytes(&self.salt)?.0, &self.cost, device)?;
        Ok(open(&key, AAD_PASS, &Self::bytes(&self.master_by_passphrase)?.0).and_then(|p| ZeroizingKey::from_slice(&p.0)))
    }

    fn by_recovery(&self, recovery: &ZeroizingKey) -> Result<Option<ZeroizingKey>> {
        let key = derive(recovery, &[INFO_RECOVERY]);
        Ok(open(&key, AAD_RECOVERY, &Self::bytes(&self.master_by_recovery)?.0).and_then(|p| ZeroizingKey::from_slice(&p.0)))
    }

    fn bytes(hex: &str) -> Result<Plain> {
        from_hex(hex).ok_or(LockError::Damaged(HEADER_DAMAGED))
    }
}

// ---------------------------------------------------------------------------------------
// The manifest: what is in Lock
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize)]
struct Manifest {
    version: u32,
    root: Folder,
}

#[derive(Default, Serialize, Deserialize)]
struct Folder {
    /// Milliseconds since 1970, like every time here.
    created: u64,
    modified: u64,
    folders: BTreeMap<String, Folder>,
    files: BTreeMap<String, Entry>,
}

#[derive(Clone, Serialize, Deserialize)]
struct Entry {
    blob_id: String,
    mime: String,
    size: u64,
    /// SHA-256 of the plain contents, hex, worked out as they came in.
    sha256: String,
    created: u64,
    modified: u64,
}

impl Folder {
    fn new() -> Self {
        let now = now_ms();
        Self { created: now, modified: now, ..Self::default() }
    }

    fn folder(&self, parts: &[&str]) -> Option<&Folder> {
        parts.iter().try_fold(self, |at, name| at.folders.get(*name))
    }

    fn folder_mut(&mut self, parts: &[&str]) -> Option<&mut Folder> {
        parts.iter().try_fold(self, |at, name| at.folders.get_mut(*name))
    }

    /// The folder at `parts`, when nothing in it is called `name` yet.
    fn free_slot(&mut self, parts: &[&str], name: &str) -> Result<&mut Folder> {
        let folder = self.folder_mut(parts).ok_or(LockError::NotFound)?;
        if folder.folders.contains_key(name) || folder.files.contains_key(name) { Err(LockError::Exists) } else { Ok(folder) }
    }

    /// The most names a path going on from here has.
    fn depth(&self) -> usize {
        let own = usize::from(!self.files.is_empty());
        self.folders.values().map(|f| 1 + f.depth()).max().unwrap_or(0).max(own)
    }

    /// Every file from here down, with its path.
    fn every_file(&self) -> Vec<(String, &Entry)> {
        fn walk<'a>(folder: &'a Folder, at: &str, out: &mut Vec<(String, &'a Entry)>) {
            out.extend(folder.files.iter().map(|(name, entry)| (join(at, name), entry)));
            for (name, inner) in &folder.folders {
                walk(inner, &join(at, name), out);
            }
        }
        let mut out = Vec::new();
        walk(self, "", &mut out);
        out
    }

    fn count_folders(&self) -> u64 {
        self.folders.values().map(|f| 1 + f.count_folders()).sum()
    }
}

fn join(at: &str, name: &str) -> String {
    if at.is_empty() { name.to_string() } else { format!("{at}/{name}") }
}

/// A path inside Lock, in parts. These names are never names on disk, so they may be anything
/// that can be shown on one line; the top is no parts at all.
fn split(path: &str) -> Result<Vec<&str>> {
    let path = path.strip_prefix('/').unwrap_or(path);
    let path = path.strip_suffix('/').unwrap_or(path);
    if path.is_empty() {
        return Ok(Vec::new());
    }
    let parts: Vec<&str> = path.split('/').collect();
    let ok = |name: &&str| !name.is_empty() && *name != "." && *name != ".." && name.len() <= MAX_NAME && !name.chars().any(|c| c.is_control() || c == '\\');
    if parts.len() > MAX_DEPTH || !parts.iter().all(ok) {
        return Err(LockError::BadInput("that is not a name Locked can keep"));
    }
    Ok(parts)
}

/// (the folder it is in, its name). The top has neither.
fn split_last(path: &str) -> Result<(Vec<&str>, &str)> {
    let mut parts = split(path)?;
    let name = parts.pop().ok_or(LockError::BadInput("the top of Locked stays as it is"))?;
    Ok((parts, name))
}

fn plain_mime(mime: &str) -> String {
    let mime = mime.trim();
    if mime.is_empty() || mime.len() > MAX_MIME || !mime.bytes().all(|b| (b' '..=b'~').contains(&b)) { ANY_MIME.into() } else { mime.to_string() }
}

/// The manifest as it is written: its length, the JSON, and zeros to a multiple of 4 KiB, all
/// sealed together, so its size on disk says little about what is in it.
fn seal_manifest(manifest: &Manifest, key: &ZeroizingKey) -> Result<Vec<u8>> {
    let mut plain = Plain(vec![0u8; 8]);
    serde_json::to_writer(&mut plain.0, manifest).map_err(|_| LockError::Storage)?;
    let json = (plain.0.len() - 8) as u64;
    plain.0[..8].copy_from_slice(&json.to_le_bytes());
    let padded = plain.0.len().next_multiple_of(PAD);
    if padded > MAX_MANIFEST {
        return Err(LockError::BadInput("Locked is full: it cannot keep more names"));
    }
    plain.0.resize(padded, 0);
    seal(key, MANIFEST, &plain.0)
}

fn open_manifest(sealed: &[u8], key: &ZeroizingKey) -> Result<Manifest> {
    let damaged = || LockError::Damaged(MANIFEST_DAMAGED);
    let plain = open(key, MANIFEST, sealed).ok_or_else(damaged)?;
    let (len, rest) = plain.0.split_first_chunk::<8>().ok_or_else(damaged)?;
    let json = usize::try_from(u64::from_le_bytes(*len)).ok().and_then(|len| rest.get(..len)).ok_or_else(damaged)?;
    let manifest: Manifest = serde_json::from_slice(json).map_err(|_| damaged())?;
    if manifest.version == VERSION { Ok(manifest) } else { Err(damaged()) }
}

// ---------------------------------------------------------------------------------------
// The disk
// ---------------------------------------------------------------------------------------

/// Tries again for a moment when another program (a virus scanner, an indexer) has the file
/// open on Windows, which refuses a rename or an open meanwhile.
fn patiently<T>(mut act: impl FnMut() -> io::Result<T>) -> io::Result<T> {
    let mut pause = Duration::from_millis(2);
    loop {
        match act() {
            // Access denied, sharing violation, lock violation.
            Err(e) if cfg!(windows) && matches!(e.raw_os_error(), Some(5 | 32 | 33)) && pause < Duration::from_millis(600) => {
                std::thread::sleep(pause);
                pause *= 2;
            }
            done => return done,
        }
    }
}

/// A new file, readable by the daemon's own account only.
fn create(path: &Path) -> io::Result<File> {
    let mut options = std::fs::OpenOptions::new();
    options.write(true).create_new(true);
    #[cfg(unix)]
    std::os::unix::fs::OpenOptionsExt::mode(&mut options, 0o600);
    options.open(path)
}

fn make_dir(path: &Path) -> io::Result<()> {
    let mut builder = std::fs::DirBuilder::new();
    builder.recursive(true);
    #[cfg(unix)]
    std::os::unix::fs::DirBuilderExt::mode(&mut builder, 0o700);
    builder.create(path)?;
    path.parent().map_or(Ok(()), sync_dir)
}

/// Makes the names in a folder survive a power cut. Windows has no such call for a folder;
/// there, `place` syncs the renamed file itself, which writes out the drive's journal up to
/// and including the rename.
fn sync_dir(dir: &Path) -> io::Result<()> {
    if cfg!(unix) { File::open(dir)?.sync_all() } else { Ok(()) }
}

/// Whether a drive is mounted at `path`: an empty folder waiting for one is not it.
fn is_mounted(path: &Path) -> bool {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        let dev = |path: &Path| std::fs::metadata(path).map(|m| m.dev()).ok();
        dev(path).is_some() && dev(path) != path.parent().and_then(dev)
    }
    #[cfg(not(unix))]
    path.is_dir()
}

/// Renames the synced `tmp` to `path`, over whatever is there, and has the drive keep it.
/// `Storage`: nothing changed (and `tmp` is gone). `Unsure`: it is in place.
fn place(tmp: &Path, path: &Path) -> Result<()> {
    if let Err(e) = patiently(|| std::fs::rename(tmp, path)) {
        let _ = std::fs::remove_file(tmp);
        return Err(storage(e));
    }
    let synced = if cfg!(windows) {
        patiently(|| std::fs::OpenOptions::new().write(true).open(path)).and_then(|f| f.sync_all())
    } else {
        path.parent().map_or(Ok(()), sync_dir)
    };
    synced.map_err(|e| {
        storage(e);
        LockError::Unsure
    })
}

/// Writes a whole file so that a crash at any moment leaves the old one or the new one.
fn write_atomic(path: &Path, bytes: &[u8]) -> Result<()> {
    let tmp = path.with_file_name(format!("{TMP_PREFIX}{}", random_hex(8)));
    let written = create(&tmp).and_then(|mut f| {
        f.write_all(bytes)?;
        f.sync_all()
    });
    if let Err(e) = written {
        let _ = std::fs::remove_file(&tmp);
        return Err(storage(e));
    }
    place(&tmp, path)
}

/// Reads a whole file, refusing one longer than `max`. None when there is none.
fn read_whole(path: &Path, max: u64) -> Result<Option<Vec<u8>>> {
    let file = match patiently(|| File::open(path)) {
        Ok(file) => file,
        Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(storage(e)),
    };
    let mut out = Vec::new();
    file.take(max + 1).read_to_end(&mut out).map_err(storage)?;
    if out.len() as u64 > max { Err(LockError::Damaged("a file of Locked's own is larger than it can be")) } else { Ok(Some(out)) }
}

/// Removes what a crash left half-written. Nothing under such a name is ever read.
fn sweep_tmp(dir: &Path) {
    for entry in std::fs::read_dir(dir).into_iter().flatten().flatten() {
        if entry.file_name().to_string_lossy().starts_with(TMP_PREFIX) && entry.file_type().is_ok_and(|t| t.is_file()) {
            let _ = std::fs::remove_file(entry.path());
        }
    }
}

// ---------------------------------------------------------------------------------------
// What is kept in memory
// ---------------------------------------------------------------------------------------

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// A moment on both clocks. On Linux the steady one stops while the computer sleeps, so a
/// laptop shut for the night would otherwise wake with Lock still open.
#[derive(Clone, Copy)]
struct Moment {
    steady: Instant,
    wall: SystemTime,
}

impl Moment {
    fn now() -> Self {
        Self { steady: Instant::now(), wall: SystemTime::now() }
    }

    fn age(&self) -> Duration {
        self.steady.elapsed().max(self.wall.elapsed().unwrap_or_default())
    }
}

struct Open {
    master: ZeroizingKey,
    /// Tells this opening from an earlier one of the same session: what began under that one
    /// does not go on under this.
    nth: u64,
    since: Moment,
    used: Moment,
}

struct Ticket {
    opened: Opened,
    made: Moment,
}

struct Pending {
    id: String,
    session: String,
    recovery: ZeroizingKey,
    header: Header,
    /// The computer's secret the header needs, not yet on its disk the first time.
    device: ZeroizingKey,
    /// The first manifest, already sealed, so the master key need not be kept meanwhile.
    manifest: Vec<u8>,
    made: Moment,
}

#[derive(Clone, Copy, Default)]
struct Tries {
    failed: u32,
    until_unix: u64,
}

#[derive(Default)]
struct Memory {
    /// By session id.
    open: HashMap<String, Open>,
    tickets: HashMap<String, Ticket>,
    pending: Option<Pending>,
    /// Wrong tries, also when the header could not be written.
    tries: Tries,
    /// Unlocks, set-ups and new PINs that are still being worked out, and their sessions.
    /// Locking or signing out meanwhile takes them out, and then they open and keep nothing.
    unlocking: HashMap<u64, String>,
    nth: u64,
}

impl Memory {
    /// Notes that `session` began something that `shut_now` calls off.
    fn begin(&mut self, session: &str) -> u64 {
        self.nth += 1;
        self.unlocking.insert(self.nth, session.to_string());
        self.nth
    }

    /// Takes the sessions `goes` says out, with their links. Their keys are wiped here.
    fn shut(&mut self, goes: impl Fn(&str, &Open) -> bool) -> usize {
        let before = self.open.len();
        self.open.retain(|session, open| !goes(session, open));
        let open = &self.open;
        self.tickets.retain(|_, t| open.get(&t.opened.pass.session).is_some_and(|o| o.nth == t.opened.pass.nth));
        before - self.open.len()
    }

    /// The same, on purpose: what those sessions had begun goes too.
    fn shut_now(&mut self, goes: impl Fn(&str) -> bool) -> usize {
        self.unlocking.retain(|_, session| !goes(session));
        if self.pending.as_ref().is_some_and(|p| goes(&p.session)) {
            self.pending = None;
        }
        self.shut(|session, _| goes(session))
    }
}

/// Times, and what Argon2id costs. Only tests have others than `Settings::default()`.
#[derive(Clone)]
struct Settings {
    cost: Cost,
    idle: Duration,
    longest: Duration,
    ticket: Duration,
    pending: Duration,
    first_wait: Duration,
    /// The big drive must be a mounted one (off in tests, where it is a folder).
    mounted: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            cost: COST,
            idle: Duration::from_secs(10 * 60),
            longest: Duration::from_secs(60 * 60),
            ticket: Duration::from_secs(5 * 60),
            pending: Duration::from_secs(10 * 60),
            first_wait: Duration::from_secs(60),
            mounted: true,
        }
    }
}

/// Something a session began (`Memory::begin`), noted until it is done, however it ends. Not to
/// be dropped with `memory` held.
struct Begun<'a> {
    lock: &'a Lock,
    nth: u64,
}

impl Begun<'_> {
    /// Not called off: its session was neither shut nor signed out since.
    fn goes_on(&self, memory: &Memory) -> bool {
        memory.unlocking.contains_key(&self.nth)
    }
}

impl Drop for Begun<'_> {
    fn drop(&mut self) {
        self.lock.memory().unlocking.remove(&self.nth);
    }
}

/// One session's leave to go on with something: checked again at every step, and good only
/// until that session locks.
#[derive(Clone)]
struct Pass {
    session: String,
    nth: u64,
}

// ---------------------------------------------------------------------------------------
// What callers get
// ---------------------------------------------------------------------------------------

/// A set-up waiting to be confirmed. The recovery key is in it: shown once, kept nowhere.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct PendingSetup {
    pub pending_id: String,
    pub recovery_key: String,
    pub recovery_fingerprint: String,
    pub expires_in_secs: u64,
}

impl Drop for PendingSetup {
    fn drop(&mut self) {
        wipe(&mut std::mem::take(&mut self.recovery_key).into_bytes());
    }
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Status {
    pub set_up: bool,
    /// Open on the asking device. Another device's is not said.
    pub unlocked: bool,
    /// How long until a PIN or passphrase is looked at again; 0 when one is.
    pub retry_after_secs: u64,
    /// How many digits the PIN has; 0 for a passphrase, or before it is set up. The app knows
    /// a box with PINs by this being here at all.
    pub pin_digits: u32,
    /// Only the recovery key opens it now: too many wrong PINs, or this computer lost its secret.
    pub recovery_only: bool,
    /// It is kept on the big drive.
    pub on_big_drive: bool,
    pub recovery_fingerprint: Option<String>,
    /// When it shuts by itself: without use, and whatever happens.
    pub idle_left_secs: Option<u64>,
    pub longest_left_secs: Option<u64>,
    /// Only while open here.
    pub holds: Option<Holds>,
    /// What is to be moved in from the box's drives (lock_move.rs), and how that is going.
    /// Only while open here.
    #[serde(skip_serializing_if = "Option::is_none")]
    pub waiting: Option<WaitingNow>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub moving: Option<MovingNow>,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
pub struct Holds {
    pub files: u64,
    pub folders: u64,
    pub bytes: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub name: String,
    pub path: String,
    /// "folder" or "file".
    pub kind: &'static str,
    /// Empty for a folder.
    pub entry_id: String,
    pub mime: String,
    pub size: u64,
    pub created: u64,
    pub modified: u64,
}

/// A file just put in: what to check the original against before it is removed.
#[derive(Debug, Clone, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Stored {
    pub entry_id: String,
    pub size: u64,
    /// SHA-256 of the plain contents, hex.
    pub sha256: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Verified {
    /// Files that opened whole, and their plain bytes.
    pub files: u64,
    pub bytes: u64,
    /// Paths of files that are missing or do not open whole.
    pub damaged: Vec<String>,
    /// Blobs no name leads to: what a crash left, or an upload still on its way.
    pub strays: u64,
}

#[derive(Debug, Clone, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct IssuedTicket {
    pub ticket: String,
    pub expires_in_secs: u64,
}

/// A file a ticket opened.
#[derive(Clone)]
pub struct Opened {
    pass: Pass,
    blob_id: String,
    pub size: u64,
    pub name: String,
    pub mime: String,
}

impl Opened {
    /// The session that asked for the ticket: it must still be signed in.
    pub fn session(&self) -> &str {
        &self.pass.session
    }
}

// ---------------------------------------------------------------------------------------
// The engine
// ---------------------------------------------------------------------------------------

/// Lock, on one box. Its locks are always taken in the order `gate`, `tree`, `memory`.
pub struct Lock {
    vault: PathBuf,
    /// The big drive, when the box has storage places.
    big: Option<PathBuf>,
    /// The castle's state folder, on the computer's own disk: `lock.key`, `lock-home.json` and
    /// the list of what waits to be moved in.
    keys: PathBuf,
    mover: Mover,
    set: Settings,
    memory: Mutex<Memory>,
    /// Held over the whole of every change to `header.json`, Argon2 included: one passphrase is
    /// tried at a time, and one lot of its memory is used at a time.
    gate: Mutex<()>,
    /// Held for writing over a change to the manifest, for reading while it is read.
    tree: RwLock<()>,
}

impl Drop for Lock {
    fn drop(&mut self) {
        self.lock_all();
    }
}

impl Lock {
    /// Lock for this castle. Nothing is made until someone sets it up. `places`: the folder its
    /// drives are in, when it has one. `keys`: its state folder.
    pub fn open(vault: &Path, places: Option<&Path>, keys: &Path) -> Self {
        Self::open_at(vault, places, keys, Settings::default())
    }

    #[cfg(test)]
    fn open_with(vault: &Path, set: Settings) -> Self {
        Self::open_at(vault, None, &vault.join(META_DIR), set)
    }

    fn open_at(vault: &Path, places: Option<&Path>, keys: &Path, set: Settings) -> Self {
        let lock = Self {
            vault: vault.to_path_buf(),
            big: places.map(|places| places.join(LOCK_PLACE)),
            keys: keys.to_path_buf(),
            mover: Mover::open(keys),
            set,
            memory: Mutex::default(),
            gate: Mutex::default(),
            tree: RwLock::default(),
        };
        if let Ok(dir) = lock.dir() {
            sweep_tmp(&dir);
            sweep_tmp(&dir.join(BLOBS));
            // Set up, and the note of it was not kept.
            if matches!(lock.header(), Ok(Some(_))) {
                let _ = lock.keep_home(&dir);
            }
        }
        sweep_tmp(keys);
        lock
    }

    // ---- where it is ----

    /// The folder Lock was set up in, when that is on the big drive.
    fn home(&self) -> Result<Option<PathBuf>> {
        let Some(raw) = read_whole(&self.keys.join(HOME_FILE), MAX_HEADER)? else { return Ok(None) };
        serde_json::from_slice(&raw).map(Some).map_err(|_| LockError::Damaged("Castle's note of which drive Locked is on could not be read"))
    }

    /// Where Lock is, or would be set up. Asked each time: a drive comes and goes.
    fn dir(&self) -> Result<PathBuf> {
        if let Some(home) = self.home()? {
            return Ok(home);
        }
        let here = self.vault.join(META_DIR).join(DIR);
        match &self.big {
            // One set up in the vault, by an earlier Castle, stays there.
            Some(big) if big.is_dir() && !here.is_dir() => {
                // Set up in the empty folder the drive is mounted on, it would be on the wrong disk.
                if self.set.mounted && !is_mounted(big) { Err(LockError::Damaged(UNPLUGGED)) } else { Ok(big.join(META_DIR).join(DIR)) }
            }
            _ => Ok(here),
        }
    }

    fn on_big_drive(&self, dir: &Path) -> bool {
        self.big.as_ref().is_some_and(|big| dir.starts_with(big))
    }

    // ---- the computer's secret ----

    fn device(&self) -> Result<Option<ZeroizingKey>> {
        let Some(raw) = read_whole(&self.keys.join(DEVICE_FILE), MAX_HEADER)? else { return Ok(None) };
        let raw = Plain(raw);
        Ok(std::str::from_utf8(&raw.0).ok().and_then(|text| from_hex(text.trim())).and_then(|key| ZeroizingKey::from_slice(&key.0)))
    }

    /// The one this header needs. None when it needs none.
    fn device_of(&self, header: &Header) -> Result<Option<ZeroizingKey>> {
        if header.device.is_empty() {
            return Ok(None);
        }
        match self.device()? {
            Some(device) if device_print(&device) == header.device => Ok(Some(device)),
            _ => Err(LockError::Damaged(DEVICE_GONE)),
        }
    }

    fn device_or_new(&self) -> Result<ZeroizingKey> {
        self.device()?.map_or_else(ZeroizingKey::random, Ok)
    }

    /// Puts it on the computer's own disk, and reads it back: without it no PIN opens anything.
    fn keep_device(&self, device: &ZeroizingKey) -> Result<()> {
        if self.device()?.is_some_and(|kept| kept.same(device)) {
            return Ok(());
        }
        let text = Plain(to_hex(device.bytes()).into_bytes());
        make_dir(&self.keys).map_err(storage)?;
        write_atomic(&self.keys.join(DEVICE_FILE), &text.0)?;
        if self.device()?.is_some_and(|kept| kept.same(device)) { Ok(()) } else { Err(LockError::Storage) }
    }

    fn memory(&self) -> MutexGuard<'_, Memory> {
        // Every change to it is whole before anything can panic, so it is good even then.
        self.memory.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    fn begin(&self, session_id: &str) -> Begun<'_> {
        let nth = self.memory().begin(session_id);
        Begun { lock: self, nth }
    }

    fn gate(&self) -> MutexGuard<'_, ()> {
        self.gate.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    // ---- who, and whether it is open ----

    /// The Owner, on a signed-in device. Every call starts with this, or with `enter`.
    fn owner(person_id: &str, session_id: &str) -> Result<()> {
        if is_owner(person_id) && !session_id.is_empty() { Ok(()) } else { Err(LockError::Forbidden) }
    }

    /// The Owner, on a device that has Lock open now. Counts as a use.
    fn enter(&self, person_id: &str, session_id: &str) -> Result<Pass> {
        Self::owner(person_id, session_id)?;
        let mut memory = self.live();
        let open = memory.open.get_mut(session_id).ok_or(LockError::Locked)?;
        open.used = Moment::now();
        Ok(Pass { session: session_id.to_string(), nth: open.nth })
    }

    /// The memory, with everything that ran out taken out of it first.
    fn live(&self) -> MutexGuard<'_, Memory> {
        let mut memory = self.memory();
        memory.shut(|_, open| open.used.age() >= self.set.idle || open.since.age() >= self.set.longest);
        memory.tickets.retain(|_, t| t.made.age() < self.set.ticket);
        if memory.pending.as_ref().is_some_and(|p| p.made.age() >= self.set.pending) {
            memory.pending = None;
        }
        memory
    }

    /// What `make` makes of the master key, which itself never leaves the memory it is wiped
    /// in. Counts as a use, and is refused once what `pass` allowed has ended.
    fn with_master<T>(&self, pass: &Pass, make: impl FnOnce(&ZeroizingKey) -> T) -> Result<T> {
        let mut memory = self.live();
        let open = memory.open.get_mut(&pass.session).filter(|open| open.nth == pass.nth).ok_or(LockError::Locked)?;
        open.used = Moment::now();
        Ok(make(&open.master))
    }

    /// Whether what `pass` allowed may go on.
    fn still_open(&self, pass: &Pass) -> Result<()> {
        self.with_master(pass, |_| ())
    }

    // ---- the files ----

    fn header(&self) -> Result<Option<Header>> {
        let Some(raw) = read_whole(&self.dir()?.join(HEADER_FILE), MAX_HEADER)? else {
            // Without its header nothing in here opens. That is never taken for a Lock that
            // was not set up: a new one would write over the list of what is there.
            if !self.blobs()?.is_empty() {
                return Err(LockError::Damaged(HEADER_MISSING));
            }
            // Set up, and not there: the drive is out.
            return if self.home()?.is_some() { Err(LockError::Damaged(UNPLUGGED)) } else { Ok(None) };
        };
        let header: Header = serde_json::from_slice(&raw).map_err(|_| LockError::Damaged(HEADER_DAMAGED))?;
        if !(1..=HEADER_VERSION).contains(&header.version) || header.kdf != KDF || !header.cost.is_sane() {
            return Err(LockError::Damaged(HEADER_DAMAGED));
        }
        Ok(Some(header))
    }

    fn save_header(&self, header: &Header) -> Result<()> {
        write_atomic(&self.dir()?.join(HEADER_FILE), &serde_json::to_vec_pretty(header).map_err(|_| LockError::Storage)?)
    }

    /// The ids of the blobs on disk.
    fn blobs(&self) -> Result<Vec<String>> {
        let entries = match std::fs::read_dir(self.dir()?.join(BLOBS)) {
            Ok(entries) => entries,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Ok(Vec::new()),
            Err(e) => return Err(storage(e)),
        };
        let mut out = Vec::new();
        for entry in entries {
            let name = entry.map_err(storage)?.file_name();
            out.extend(name.to_string_lossy().strip_suffix(BLOB_SUFFIX).map(str::to_string));
        }
        Ok(out)
    }

    fn blob(&self, id: &str) -> Result<PathBuf> {
        Ok(self.dir()?.join(BLOBS).join(format!("{id}{BLOB_SUFFIX}")))
    }

    // ---- set-up and recovery ----

    /// Makes the keys, and the recovery key to write down. Nothing is on disk until
    /// `confirm_setup` is given that recovery key back.
    pub fn begin_setup(&self, person_id: &str, session_id: &str, passphrase: &str) -> Result<PendingSetup> {
        Self::owner(person_id, session_id)?;
        check_passphrase(passphrase)?;
        let begun = self.begin(session_id);
        let _gate = self.gate();
        if self.header()?.is_some() {
            return Err(LockError::AlreadySetUp);
        }
        let master = ZeroizingKey::random()?;
        let recovery = ZeroizingKey::random()?;
        let device = self.device_or_new()?;
        let header = Header::new(passphrase, &master, &recovery, self.set.cost, &device)?;
        let manifest = seal_manifest(&Manifest { version: VERSION, root: Folder::new() }, &manifest_key(&master))?;
        let shown = PendingSetup {
            pending_id: random_hex(16),
            recovery_key: show_recovery(&recovery),
            recovery_fingerprint: header.recovery_fingerprint.clone(),
            expires_in_secs: self.set.pending.as_secs(),
        };
        // One at a time: a set-up begun again makes the recovery key shown before worthless.
        let mut memory = self.memory();
        if !begun.goes_on(&memory) {
            // Shut or signed out meanwhile: nobody is there to write the key down.
            return Err(LockError::SetupExpired);
        }
        memory.pending = Some(Pending { id: shown.pending_id.clone(), session: session_id.to_string(), recovery, header, device, manifest, made: Moment::now() });
        Ok(shown)
    }

    /// Sets Lock up, once the recovery key was given back as it was shown. A wrong one may be
    /// tried again until the set-up runs out. Lock is then shut: it opens with `unlock`.
    pub fn confirm_setup(&self, person_id: &str, session_id: &str, pending_id: &str, recovery_key: &str) -> Result<()> {
        Self::owner(person_id, session_id)?;
        let _gate = self.gate();
        let (nth, pending) = {
            let mut memory = self.live();
            let Some(pending) = memory.pending.take_if(|p| p.session == session_id && bool::from(p.id.as_bytes().ct_eq(pending_id.as_bytes()))) else {
                return Err(LockError::SetupExpired);
            };
            if !read_recovery(recovery_key).is_some_and(|given| given.same(&pending.recovery)) {
                memory.pending = Some(pending);
                return Err(LockError::WrongRecoveryKey);
            }
            (memory.begin(session_id), pending)
        };
        let begun = Begun { lock: self, nth };
        let done = self.write_setup(&pending);
        if done == Err(LockError::Storage) {
            // The recovery key was written down already: let them try again with it.
            self.put_back(&begun, pending);
        }
        done
    }

    /// Keeps a set-up that could not be written, unless its session ended meanwhile.
    fn put_back(&self, begun: &Begun, pending: Pending) {
        let mut memory = self.memory();
        if begun.goes_on(&memory) {
            memory.pending.get_or_insert(pending);
        }
    }

    fn write_setup(&self, pending: &Pending) -> Result<()> {
        if self.header()?.is_some() {
            return Err(LockError::AlreadySetUp);
        }
        let dir = self.dir()?;
        self.keep_device(&pending.device).map_err(|_| LockError::Storage)?;
        make_dir(&dir).and_then(|()| make_dir(&dir.join(BLOBS))).map_err(storage)?;
        // The header last: without one, Lock is not set up, whatever else is there.
        write_atomic(&dir.join(MANIFEST_FILE), &pending.manifest).map_err(|_| LockError::Storage)?;
        self.save_header(&pending.header)?;
        self.keep_home(&dir)
    }

    /// Notes which drive Lock is on, when it is on the big one. Until that is kept, the header
    /// on the drive says the same for as long as the drive is in.
    fn keep_home(&self, dir: &Path) -> Result<()> {
        if !self.on_big_drive(dir) || self.home()?.is_some() {
            return Ok(());
        }
        write_atomic(&self.keys.join(HOME_FILE), &serde_json::to_vec(dir).map_err(|_| LockError::Unsure)?).map_err(|_| LockError::Unsure)
    }

    /// A forgotten passphrase: the recovery key sets a new one. Every device is locked, and the
    /// old passphrase opens nothing any more. A wrong recovery key changes nothing on disk. It
    /// is not made to wait, nor is a right one because of wrong passphrases: it is 256 random
    /// bits, which nobody guesses. The master key and the recovery key stay as they are.
    pub fn recover(&self, person_id: &str, session_id: &str, recovery_key: &str, new_passphrase: &str) -> Result<()> {
        Self::owner(person_id, session_id)?;
        check_passphrase(new_passphrase)?;
        let begun = self.begin(session_id);
        let _gate = self.gate();
        let mut header = self.header()?.ok_or(LockError::NotSetUp)?;
        let recovery = read_recovery(recovery_key).ok_or(LockError::WrongRecoveryKey)?;
        let master = header.by_recovery(&recovery)?.ok_or(LockError::WrongRecoveryKey)?;
        let saved = self.rewrap(&begun, &mut header, new_passphrase, &master);
        if matches!(saved, Ok(()) | Err(LockError::Unsure)) {
            self.memory().tries = Tries::default();
            self.lock_all();
        }
        saved
    }

    /// A new PIN or passphrase over the same keys. With `gate` held. `Ok` and `Unsure`: it is
    /// the one there is now; anything else: the one before still is.
    fn rewrap(&self, begun: &Begun, header: &mut Header, passphrase: &str, master: &ZeroizingKey) -> Result<()> {
        let device = self.device_or_new()?;
        // On the disk before any header needs it.
        self.keep_device(&device).map_err(|_| LockError::Storage)?;
        header.wrap(passphrase, master, self.set.cost, &device)?;
        if !begun.goes_on(&self.memory()) {
            // A device signed out because it was lost sets no new PIN on its way out.
            return Err(LockError::Locked);
        }
        self.save_header(header)
    }

    /// Another PIN or passphrase, for someone who knows the one there is. A wrong one counts as
    /// it does for opening. Every other device is shut; this one stays as it is.
    pub fn change(&self, person_id: &str, session_id: &str, passphrase: &str, next: &str) -> Result<()> {
        Self::owner(person_id, session_id)?;
        check_passphrase(next)?;
        let begun = self.begin(session_id);
        let _gate = self.gate();
        let master = self.try_held(passphrase)?;
        let mut header = self.header()?.ok_or(LockError::NotSetUp)?;
        let saved = self.rewrap(&begun, &mut header, next, &master);
        if matches!(saved, Ok(()) | Err(LockError::Unsure)) {
            self.memory().tries = Tries::default();
            self.memory().shut_now(|session| session != session_id);
        }
        saved
    }

    // ---- opening and shutting ----

    /// The wrong tries that count now: what the header says or what is remembered, whichever
    /// is more.
    fn tries(&self, header: &Header) -> Tries {
        let kept = self.memory().tries;
        let tries = Tries { failed: header.failed_tries.max(kept.failed), until_unix: header.locked_until_unix.max(kept.until_unix) };
        // Never for a PIN: a few tries a day, forgotten each night, would get through them all.
        let old = header.pin_digits == 0 && tries.until_unix > 0 && now_ms() / 1000 > tries.until_unix.saturating_add(FORGET_AFTER.as_secs());
        if old { Tries::default() } else { tries }
    }

    fn pin_off(header: &Header, tries: Tries) -> bool {
        header.pin_digits > 0 && tries.failed >= PIN_TRIES
    }

    fn waiting(tries: Tries) -> Option<Duration> {
        let left = Duration::from_secs(tries.until_unix).saturating_sub(Duration::from_millis(now_ms()));
        (!left.is_zero()).then_some(left.min(LONGEST_WAIT))
    }

    /// Opens Lock for this session. A wrong passphrase counts, across restarts too.
    pub fn unlock(&self, person_id: &str, session_id: &str, passphrase: &str) -> Result<()> {
        Self::owner(person_id, session_id)?;
        let nth = self.memory().begin(session_id);
        let master = self.try_passphrase(passphrase);
        let mut memory = self.live();
        let wanted = memory.unlocking.remove(&nth).is_some();
        let master = master?;
        if !wanted {
            // Locked or signed out while the passphrase was being worked out.
            return Err(LockError::Locked);
        }
        let wkey = waiting_key(&master);
        // Given again while open, it starts the hour again and what is under way goes on.
        let nth = memory.open.get(session_id).map_or(nth, |open| open.nth);
        memory.open.insert(session_id.to_string(), Open { master, nth, since: Moment::now(), used: Moment::now() });
        drop(memory);
        let _ = self.mover.ensure_loaded(&wkey);
        Ok(())
    }

    fn try_passphrase(&self, passphrase: &str) -> Result<ZeroizingKey> {
        let _gate = self.gate();
        self.try_held(passphrase)
    }

    /// With `gate` held.
    fn try_held(&self, passphrase: &str) -> Result<ZeroizingKey> {
        let mut header = self.header()?.ok_or(LockError::NotSetUp)?;
        let mut tries = self.tries(&header);
        if Self::pin_off(&header, tries) {
            return Err(LockError::PinOff);
        }
        if let Some(wait) = Self::waiting(tries) {
            return Err(LockError::Wait(wait));
        }
        let device = self.device_of(&header)?;
        // One too long to be it is a wrong one, without the work.
        let master = if passphrase.chars().count() > MAX_PASSPHRASE { None } else { header.by_passphrase(passphrase, device.as_ref())? };
        if master.is_some() {
            tries = Tries::default();
        } else {
            tries.failed = tries.failed.saturating_add(1);
            if tries.failed >= FREE_TRIES {
                let wait = (self.set.first_wait * 2u32.pow((tries.failed - FREE_TRIES).min(6))).min(LONGEST_WAIT);
                tries.until_unix = (now_ms() + wait.as_millis() as u64).div_ceil(1000);
            }
        }
        // Remembered first: a wrong try counts even if the header cannot be written.
        self.memory().tries = tries;
        if (header.failed_tries, header.locked_until_unix) != (tries.failed, tries.until_unix) {
            (header.failed_tries, header.locked_until_unix) = (tries.failed, tries.until_unix);
            let _ = self.save_header(&header);
        }
        match master {
            Some(master) => Ok(master),
            None if Self::pin_off(&header, tries) => Err(LockError::PinOff),
            None => Err(LockError::WrongPassphrase),
        }
    }

    /// Shuts Lock on one device, now: its key is wiped and its links open nothing. True when
    /// it was open there. Shutting needs no leave.
    pub fn lock_session(&self, session_id: &str) -> bool {
        self.memory().shut_now(|session| session == session_id) > 0
    }

    /// The device signed out, or was signed out.
    pub fn end_session(&self, session_id: &str) {
        self.lock_session(session_id);
    }

    /// Shuts Lock on every device. Answers how many had it open.
    pub fn lock_all(&self) -> usize {
        self.memory().shut_now(|_| true)
    }

    /// Shuts Lock on every device `signed_in` says no to, for a timer: whatever way a session
    /// ended, its key goes with it.
    pub fn keep_only(&self, signed_in: impl Fn(&str) -> bool) -> usize {
        self.memory().shut_now(|session| !signed_in(session))
    }

    /// Wipes what ran out, for the same timer: every call does so first, but a device that went
    /// away makes none. Answers how many sessions are still open.
    pub fn sweep_expired(&self) -> usize {
        self.live().open.len()
    }

    /// What may be said without opening it. Not a use: a page asking again and again does not
    /// keep Lock open.
    pub fn status(&self, person_id: &str, session_id: &str) -> Result<Status> {
        Self::owner(person_id, session_id)?;
        let header = self.header()?;
        let tries = header.as_ref().map(|h| self.tries(h)).unwrap_or_default();
        let recovery_only = header.as_ref().is_some_and(|h| Self::pin_off(h, tries) || matches!(self.device_of(h), Err(LockError::Damaged(_))));
        let (left, key, wkey) = {
            let memory = self.live();
            let open = memory.open.get(session_id);
            let left = open.map(|o| (self.set.idle.saturating_sub(o.used.age()), self.set.longest.saturating_sub(o.since.age())));
            (left, open.map(|o| manifest_key(&o.master)), open.map(|o| waiting_key(&o.master)))
        };
        // None as well when the manifest does not open: `list` is what says so.
        let holds = key.and_then(|key| self.read_manifest(&key).ok()).map(|manifest| {
            let files = manifest.root.every_file();
            Holds { files: files.len() as u64, folders: manifest.root.count_folders(), bytes: files.iter().map(|(_, e)| e.size).sum() }
        });
        let open = left.is_some();
        if let Some(wkey) = wkey.as_ref() {
            let _ = self.mover.ensure_loaded(wkey);
        }
        Ok(Status {
            set_up: header.is_some(),
            unlocked: open,
            retry_after_secs: Self::waiting(tries).map_or(0, |w| w.as_millis().div_ceil(1000) as u64),
            pin_digits: header.as_ref().map_or(0, |h| h.pin_digits),
            recovery_only,
            on_big_drive: self.on_big_drive(&self.dir()?),
            recovery_fingerprint: header.map(|h| h.recovery_fingerprint),
            idle_left_secs: left.map(|(idle, _)| idle.as_secs()),
            longest_left_secs: left.map(|(_, longest)| longest.as_secs()),
            holds,
            waiting: if open { self.mover.waiting(true) } else { None },
            moving: if open { self.mover.moving(true) } else { None },
        })
    }

    // ---- names ----

    fn load(&self, key: &ZeroizingKey) -> Result<Manifest> {
        let max = (MAX_MANIFEST + NONCE + TAG) as u64;
        // Missing is never empty: the next change would write over what could be restored.
        let sealed = read_whole(&self.dir()?.join(MANIFEST_FILE), max)?.ok_or(LockError::Damaged(MANIFEST_DAMAGED))?;
        open_manifest(&sealed, key)
    }

    fn read_manifest(&self, key: &ZeroizingKey) -> Result<Manifest> {
        let _reading = self.tree.read().unwrap_or_else(|broken| broken.into_inner());
        self.load(key)
    }

    fn manifest(&self, pass: &Pass) -> Result<Manifest> {
        let manifest = self.read_manifest(&self.with_master(pass, manifest_key)?)?;
        // A long list takes a while to read: no name is handed on if it was shut meanwhile.
        self.still_open(pass)?;
        Ok(manifest)
    }

    /// Changes the manifest: all of `edit` is kept, or, on any error but `Unsure`, none of it.
    fn edit<T>(&self, pass: &Pass, edit: impl FnOnce(&mut Folder) -> Result<T>) -> Result<T> {
        let _writing = self.tree.write().unwrap_or_else(|broken| broken.into_inner());
        let key = self.with_master(pass, manifest_key)?;
        let mut manifest = self.load(&key)?;
        let out = edit(&mut manifest.root)?;
        write_atomic(&self.dir()?.join(MANIFEST_FILE), &seal_manifest(&manifest, &key)?)?;
        Ok(out)
    }

    /// What is in a folder: folders first, each by name.
    pub fn list(&self, person_id: &str, session_id: &str, dir_path: &str) -> Result<Vec<Item>> {
        let pass = self.enter(person_id, session_id)?;
        let parts = split(dir_path)?;
        let manifest = self.manifest(&pass)?;
        let folder = manifest.root.folder(&parts).ok_or(LockError::NotFound)?;
        let at = parts.join("/");
        let item = |name: &String, kind, created, modified| Item { name: name.clone(), path: join(&at, name), kind, entry_id: String::new(), mime: String::new(), size: 0, created, modified };
        let folders = folder.folders.iter().map(|(name, f)| item(name, "folder", f.created, f.modified));
        let files = folder.files.iter().map(|(name, e)| Item { entry_id: e.blob_id.clone(), mime: e.mime.clone(), size: e.size, ..item(name, "file", e.created, e.modified) });
        Ok(folders.chain(files).collect())
    }

    /// Makes a folder, and the ones on the way to it that are missing.
    pub fn mkdir(&self, person_id: &str, session_id: &str, dir_path: &str) -> Result<()> {
        let pass = self.enter(person_id, session_id)?;
        let (parents, name) = split_last(dir_path)?;
        self.edit(&pass, |root| {
            let mut at = root;
            for parent in parents {
                if at.files.contains_key(parent) {
                    return Err(LockError::Exists);
                }
                at = at.folders.entry(parent.to_string()).or_insert_with(Folder::new);
            }
            let folder = at.free_slot(&[], name)?;
            folder.folders.insert(name.to_string(), Folder::new());
            folder.modified = now_ms();
            Ok(())
        })
    }

    /// Renames or moves a file or a folder. Never over something that is there.
    pub fn rename(&self, person_id: &str, session_id: &str, from: &str, to: &str) -> Result<()> {
        let pass = self.enter(person_id, session_id)?;
        let (from_dir, from_name) = split_last(from)?;
        let (to_dir, to_name) = split_last(to)?;
        if to_dir.starts_with(&split(from)?) {
            return Err(LockError::BadInput("a folder cannot go into itself"));
        }
        self.edit(&pass, |root| {
            root.free_slot(&to_dir, to_name)?;
            let source = root.folder_mut(&from_dir).ok_or(LockError::NotFound)?;
            let (folder, file) = (source.folders.remove(from_name), source.files.remove(from_name));
            if folder.is_none() && file.is_none() {
                return Err(LockError::NotFound);
            }
            if folder.as_ref().is_some_and(|f| to_dir.len() + 1 + f.depth() > MAX_DEPTH) {
                return Err(LockError::BadInput("that would be too many folders inside each other"));
            }
            source.modified = now_ms();
            let target = root.folder_mut(&to_dir).ok_or(LockError::NotFound)?;
            target.folders.extend(folder.map(|f| (to_name.to_string(), f)));
            target.files.extend(file.map(|f| (to_name.to_string(), f)));
            target.modified = now_ms();
            Ok(())
        })
    }

    /// Deletes a file, or a folder and everything in it, for good: there is no bin. Answers how
    /// many files went. A blob that could not be removed is left as a stray.
    pub fn delete(&self, person_id: &str, session_id: &str, virtual_path: &str) -> Result<u64> {
        let pass = self.enter(person_id, session_id)?;
        let (parents, name) = split_last(virtual_path)?;
        let gone: HashSet<String> = self.edit(&pass, |root| {
            let folder = root.folder_mut(&parents).ok_or(LockError::NotFound)?;
            folder.modified = now_ms();
            if let Some(file) = folder.files.remove(name) {
                return Ok(HashSet::from([file.blob_id]));
            }
            let taken = folder.folders.remove(name).ok_or(LockError::NotFound)?;
            Ok(taken.every_file().into_iter().map(|(_, e)| e.blob_id.clone()).collect())
        })?;
        self.memory().tickets.retain(|_, t| !gone.contains(&t.opened.blob_id));
        for id in &gone {
            if let Ok(blob) = self.blob(id)
                && let Err(e) = patiently(|| std::fs::remove_file(&blob))
            {
                storage(e);
            }
        }
        Ok(gone.len() as u64)
    }

    // ---- contents ----

    /// Puts a file in, from anything that can be read (a `&[u8]` too), a chunk at a time. Its
    /// folder must be there and its name free. When this answers, the contents and the name are
    /// both on the drive, so an original whose SHA-256 is the one answered may go.
    pub fn put_file(&self, person_id: &str, session_id: &str, virtual_path: &str, reader: impl Read, mime: &str) -> Result<Stored> {
        let pass = self.enter(person_id, session_id)?;
        self.put(&pass, virtual_path, reader, mime, now_ms())
    }

    /// The same, for a file last changed at `modified`.
    fn put(&self, pass: &Pass, virtual_path: &str, reader: impl Read, mime: &str, modified: u64) -> Result<Stored> {
        let (parents, name) = split_last(virtual_path)?;
        // Looked at now so a name that is taken is said before the upload, and again at the end.
        self.manifest(pass)?.root.free_slot(&parents, name)?;
        let blob_id = random_hex(16);
        let blob = self.blob(&blob_id)?;
        let tmp = blob.with_file_name(format!("{TMP_PREFIX}{}", random_hex(8)));
        let (size, sha256) = self.write_blob(pass, &tmp, &blob_id, reader).inspect_err(|_| {
            let _ = std::fs::remove_file(&tmp);
        })?;
        let now = now_ms();
        let entry = Entry { blob_id: blob_id.clone(), mime: plain_mime(mime), size, sha256: sha256.clone(), created: now, modified };
        let kept = place(&tmp, &blob).map_err(|_| LockError::Storage).and_then(|()| {
            self.edit(pass, |root| {
                let folder = root.free_slot(&parents, name)?;
                folder.files.insert(name.to_string(), entry);
                folder.modified = now;
                Ok(())
            })
        });
        // On `Unsure` the manifest may name it, so it must stay; on anything else it does not.
        if kept.as_ref().is_err_and(|e| *e != LockError::Unsure) {
            let _ = std::fs::remove_file(&blob);
        }
        kept.map(|()| Stored { entry_id: blob_id, size, sha256 })
    }

    /// Writes the sealed contents to `tmp`, synced. Answers the plain size and SHA-256.
    fn write_blob(&self, pass: &Pass, tmp: &Path, blob_id: &str, mut reader: impl Read) -> Result<(u64, String)> {
        let mut fill = |buf: &mut Vec<u8>| {
            buf.clear();
            (&mut reader).take(CHUNK as u64).read_to_end(buf).map_err(|_| LockError::BadInput(BROKE_OFF))
        };
        let cipher = Cipher::new(&self.with_master(pass, |master| file_key(master, blob_id))?);
        let mut file_nonce = [0u8; FILE_NONCE];
        fill_random(&mut file_nonce)?;
        let mut out = create(tmp).map_err(storage)?;
        out.write_all(&file_nonce).map_err(storage)?;
        let mut hasher = Sha256::new();
        // Room for the tag, and for `read_to_end` to see the end, so neither ever moves.
        let (mut now, mut next) = (Plain(Vec::with_capacity(CHUNK + 64)), Plain(Vec::with_capacity(CHUNK + 64)));
        let (mut size, mut index) = (0u64, 0u64);
        fill(&mut now.0)?;
        loop {
            // A chunk is the last one only when nothing follows it.
            let last = now.0.len() < CHUNK || fill(&mut next.0)? == 0;
            self.still_open(pass)?;
            hasher.update(&now.0);
            size += now.0.len() as u64;
            cipher.0.encrypt_in_place(&chunk_nonce(&file_nonce, index), &chunk_aad(blob_id, last), &mut now.0).map_err(|_| LockError::Storage)?;
            out.write_all(&now.0).map_err(storage)?;
            if last {
                break;
            }
            index += 1;
            std::mem::swap(&mut now, &mut next);
        }
        out.sync_all().map_err(storage)?;
        Ok((size, to_hex(&hasher.finalize())))
    }

    /// Opens the chunks that cover bytes `start..end` and hands them on one at a time. Nothing
    /// that did not check out is ever handed on.
    fn read_blob(&self, pass: &Pass, blob_id: &str, size: u64, start: u64, end: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let end = end.min(size);
        if start > end {
            return Err(LockError::Range);
        }
        let damaged = || LockError::Damaged(FILE_DAMAGED);
        let cipher = Cipher::new(&self.with_master(pass, |master| file_key(master, blob_id))?);
        let blob = self.blob(blob_id)?;
        let mut file = match patiently(|| File::open(&blob)) {
            Ok(file) => file,
            Err(e) if e.kind() == io::ErrorKind::NotFound => return Err(damaged()),
            Err(e) => return Err(storage(e)),
        };
        // The manifest says how long it is, so a blob cut short is known before any of it is read.
        if Some(file.metadata().map_err(storage)?.len()) != sealed_len(size) {
            return Err(damaged());
        }
        if start == end && size > 0 {
            return Ok(());
        }
        let mut file_nonce = [0u8; FILE_NONCE];
        file.read_exact(&mut file_nonce).map_err(storage)?;
        let (chunk, chunks) = (CHUNK as u64, chunks_of(size));
        file.seek(SeekFrom::Start(FILE_NONCE as u64 + start / chunk * (chunk + TAG as u64))).map_err(storage)?;
        let mut buf = Plain(Vec::with_capacity(CHUNK + 64));
        for index in start / chunk..=end.saturating_sub(1) / chunk {
            self.still_open(pass)?;
            let at = index * chunk;
            let plain = (size - at).min(chunk);
            buf.0.clear();
            buf.0.resize(plain as usize + TAG, 0);
            file.read_exact(&mut buf.0).map_err(storage)?;
            cipher.0.decrypt_in_place(&chunk_nonce(&file_nonce, index), &chunk_aad(blob_id, index + 1 == chunks), &mut buf.0).map_err(|_| damaged())?;
            let part = &buf.0[start.saturating_sub(at) as usize..(end - at).min(plain) as usize];
            if !part.is_empty() {
                sink(part)?;
            }
        }
        Ok(())
    }

    fn find(&self, pass: &Pass, virtual_path: &str) -> Result<Entry> {
        let (parents, name) = split_last(virtual_path)?;
        self.manifest(pass)?.root.folder(&parents).and_then(|f| f.files.get(name)).cloned().ok_or(LockError::NotFound)
    }

    /// Bytes `start..end` of a file (`end` not included, and cut to the file's size), at most
    /// `MAX_READ` of them.
    #[allow(dead_code)] // the calls read through tickets; this is for callers inside Castle
    pub fn read_file_range(&self, person_id: &str, session_id: &str, virtual_path: &str, start: u64, end: u64) -> Result<Vec<u8>> {
        let pass = self.enter(person_id, session_id)?;
        let entry = self.find(&pass, virtual_path)?;
        let long = end.min(entry.size).checked_sub(start).filter(|long| *long <= MAX_READ).ok_or(LockError::Range)?;
        let mut out = Vec::with_capacity(long as usize);
        self.read_blob(&pass, &entry.blob_id, entry.size, start, end, &mut |part| {
            out.extend_from_slice(part);
            Ok(())
        })?;
        Ok(out)
    }

    /// The same for any length, a chunk at a time.
    #[allow(dead_code)] // as above
    pub fn read_file_to(&self, person_id: &str, session_id: &str, virtual_path: &str, start: u64, end: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        let pass = self.enter(person_id, session_id)?;
        let entry = self.find(&pass, virtual_path)?;
        self.read_blob(&pass, &entry.blob_id, entry.size, start, end, sink)
    }

    /// Reads every file back from the drive, whole: each chunk's tag, each length, and each
    /// SHA-256 against the one worked out as it came in. Stops when Lock is shut.
    pub fn verify_all(&self, person_id: &str, session_id: &str) -> Result<Verified> {
        let pass = self.enter(person_id, session_id)?;
        let named = |id: &str| -> Result<bool> { Ok(self.manifest(&pass)?.root.every_file().iter().any(|(_, e)| e.blob_id == id)) };
        let mut report = Verified::default();
        for (path, entry) in self.manifest(&pass)?.root.every_file() {
            let mut hasher = Sha256::new();
            let read = self.read_blob(&pass, &entry.blob_id, entry.size, 0, entry.size, &mut |part| {
                hasher.update(part);
                Ok(())
            });
            let whole = to_hex(&hasher.finalize()) == entry.sha256;
            match read {
                Ok(()) if whole => {
                    report.files += 1;
                    report.bytes += entry.size;
                }
                // Deleted while this went on is not damaged.
                Ok(()) | Err(LockError::Damaged(_) | LockError::Storage) => {
                    if named(&entry.blob_id)? {
                        report.damaged.push(path);
                    }
                }
                Err(e) => return Err(e),
            }
        }
        // Blobs first, then the names: one added in between is not a stray.
        let on_disk = self.blobs()?;
        let manifest = self.manifest(&pass)?;
        let names: HashSet<&str> = manifest.root.every_file().into_iter().map(|(_, e)| e.blob_id.as_str()).collect();
        report.strays = on_disk.iter().filter(|id| !names.contains(id.as_str())).count() as u64;
        Ok(report)
    }

    // ---- links for a player or a download ----

    /// A link's secret for one file, for a player that cannot sign in. Good for a few minutes,
    /// any number of times, and only while this session has Lock open.
    pub fn issue_ticket(&self, person_id: &str, session_id: &str, virtual_path: &str) -> Result<IssuedTicket> {
        let pass = self.enter(person_id, session_id)?;
        let entry = self.find(&pass, virtual_path)?;
        let (_, name) = split_last(virtual_path)?;
        let opened = Opened { pass, blob_id: entry.blob_id, size: entry.size, name: name.to_string(), mime: entry.mime };
        let ticket = random_hex(16);
        let mut memory = self.memory();
        if memory.tickets.len() >= MAX_TICKETS {
            let oldest = memory.tickets.iter().max_by_key(|(_, t)| t.made.age()).map(|(id, _)| id.clone());
            oldest.and_then(|id| memory.tickets.remove(&id));
        }
        memory.tickets.insert(ticket.clone(), Ticket { opened, made: Moment::now() });
        // If Lock was shut since `enter`, the ticket goes again here.
        memory.shut(|_, _| false);
        if memory.tickets.contains_key(&ticket) { Ok(IssuedTicket { ticket, expires_in_secs: self.set.ticket.as_secs() }) } else { Err(LockError::Locked) }
    }

    /// The file a ticket opens. Not found for one that is made up, ran out or was revoked.
    pub fn redeem_ticket(&self, ticket: &str) -> Result<Opened> {
        self.live().tickets.get(ticket).map(|t| t.opened.clone()).ok_or(LockError::NotFound)
    }

    /// The session that asked for this ticket, so the door can check its device is still allowed.
    pub fn ticket_owner(&self, ticket: &str) -> Option<String> {
        self.live().tickets.get(ticket).map(|t| t.opened.session().to_string())
    }

    /// Bytes `start..end` of it, a chunk at a time, for as long as Lock stays open.
    pub fn read_opened(&self, opened: &Opened, start: u64, end: u64, sink: &mut dyn FnMut(&[u8]) -> Result<()>) -> Result<()> {
        self.read_blob(&opened.pass, &opened.blob_id, opened.size, start, end, sink)
    }
}

pub fn is_owner(person_id: &str) -> bool {
    person_id == OWNER
}

/// Whether a call's path (with or without `/api/v1`, or the door's `/<castle>/api/v1`) or a
/// place on disk is Lock's: what it carries is kept out of the access log and the activity
/// record.
pub fn is_lock_path(path: &str) -> bool {
    let path = path.split(['?', '#']).next().unwrap_or("").replace('\\', "/").to_lowercase();
    let parts: Vec<&str> = path.split('/').filter(|p| !p.is_empty() && *p != ".").collect();
    parts.windows(2).any(|at| at == [META_DIR, DIR]) || parts.windows(3).any(|at| at == ["api", "v1", DIR]) || (path.starts_with('/') && parts.first() == Some(&DIR))
}

// ---------------------------------------------------------------------------------------
// Calls
// ---------------------------------------------------------------------------------------

/// The first line of an upload (its path and type) is at most this long.
const MAX_UPLOAD_LINE: u64 = 64 * 1024;

impl From<LockError> for ApiError {
    fn from(e: LockError) -> Self {
        let status = match &e {
            // Never 401, which the app takes for being signed out.
            LockError::Forbidden | LockError::WrongPassphrase | LockError::WrongRecoveryKey | LockError::PinOff => StatusCode::FORBIDDEN,
            LockError::Locked => StatusCode::LOCKED,
            LockError::NotSetUp | LockError::AlreadySetUp | LockError::Exists | LockError::Damaged(_) => StatusCode::CONFLICT,
            LockError::Wait(_) => StatusCode::TOO_MANY_REQUESTS,
            LockError::SetupExpired => StatusCode::GONE,
            LockError::BadInput(_) => StatusCode::BAD_REQUEST,
            LockError::NotFound => StatusCode::NOT_FOUND,
            LockError::Range => StatusCode::RANGE_NOT_SATISFIABLE,
            LockError::Storage | LockError::Unsure => StatusCode::INTERNAL_SERVER_ERROR,
        };
        ApiError(status, e.to_string())
    }
}

/// Lock's calls, for `calls` in main.rs. No name in Lock is ever in an address: what a call is
/// about is in its body, which main.rs must not record (`is_lock_path`).
pub fn routes(lock: &Arc<Lock>) -> crate::Calls {
    let with = |method: MethodRouter<Shared>| method.layer(Extension(lock.clone()));
    crate::Calls::new()
        .route("/lock", with(get(status)))
        .route("/lock/setup/begin", with(post(setup_begin)))
        .route("/lock/setup/confirm", with(post(setup_confirm)))
        .route("/lock/unlock", with(post(unlock)))
        .route("/lock/recover", with(post(recover)))
        .route("/lock/change", with(post(change)))
        .route("/lock/waiting", with(post(waiting)))
        .route("/lock/move-in", with(post(move_in)))
        .route("/lock/close", with(post(close)))
        .route("/lock/list", with(post(list)))
        .route("/lock/mkdir", with(post(mkdir)))
        .route("/lock/rename", with(post(rename)))
        .route("/lock/delete", with(post(delete)))
        .route("/lock/verify", with(post(verify)))
        .route("/lock/ticket", with(post(ticket)))
        .route("/lock/upload", with(put(upload).layer(DefaultBodyLimit::disable())))
}

/// What a ticket opens, for `router` in main.rs, beside `/download/{ticket}`: the ticket is the
/// permission, so it is outside the sign-in check.
pub fn open_routes(lock: &Arc<Lock>) -> Router<Shared> {
    Router::new().route("/lock/open/{ticket}", get(open_ticket).layer(Extension(lock.clone())))
}

type Engine = Extension<Arc<Lock>>;
type Person = Extension<Who>;
type Device = Extension<Caller>;

/// Every call to the engine, off the async threads: they read the disk, and Argon2 takes a while.
async fn run<T: Send + 'static>(Extension(lock): Engine, Extension(who): Person, Extension(caller): Device, act: impl FnOnce(&Lock, &str, &str) -> Result<T> + Send + 'static) -> ApiResult<T> {
    let done = tokio::task::spawn_blocking(move || act(&lock, &who.person, caller.session())).await;
    Ok(done.map_err(|_| LockError::Storage)??)
}

const DONE: StatusCode = StatusCode::NO_CONTENT;

#[derive(Deserialize)]
struct PassphraseBody {
    passphrase: Secret,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct ConfirmBody {
    pending_id: String,
    recovery_key: Secret,
}

#[derive(Deserialize)]
#[serde(rename_all = "camelCase")]
struct RecoverBody {
    recovery_key: Secret,
    passphrase: Secret,
}

#[derive(Deserialize)]
struct ChangeBody {
    passphrase: Secret,
    next: Secret,
}

#[derive(Deserialize)]
struct WaitingItem {
    path: String,
    /// What it is called in Lock; its own name when this is empty.
    #[serde(default)]
    to: String,
}

#[derive(Deserialize)]
struct WaitingBody {
    items: Vec<WaitingItem>,
}

#[derive(Deserialize)]
struct CloseBody {
    /// Every device, not only the one asking.
    #[serde(default)]
    all: bool,
}

#[derive(Deserialize)]
struct PathBody {
    path: String,
}

#[derive(Deserialize)]
struct RenameBody {
    from: String,
    to: String,
}

async fn status(lock: Engine, who: Person, device: Device) -> ApiResult<Json<Status>> {
    run(lock, who, device, |lock, person, session| lock.status(person, session)).await.map(Json)
}

async fn setup_begin(lock: Engine, who: Person, device: Device, Json(b): Json<PassphraseBody>) -> ApiResult<Json<PendingSetup>> {
    run(lock, who, device, move |lock, person, session| lock.begin_setup(person, session, &b.passphrase.0)).await.map(Json)
}

async fn setup_confirm(lock: Engine, who: Person, device: Device, Json(b): Json<ConfirmBody>) -> ApiResult<StatusCode> {
    run(lock, who, device, move |lock, person, session| lock.confirm_setup(person, session, &b.pending_id, &b.recovery_key.0)).await.map(|()| DONE)
}

async fn unlock(lock: Engine, who: Person, device: Device, Json(b): Json<PassphraseBody>) -> ApiResult<Json<Status>> {
    run(lock, who, device, move |lock, person, session| {
        lock.unlock(person, session, &b.passphrase.0)?;
        lock.status(person, session)
    })
    .await
    .map(Json)
}

async fn recover(lock: Engine, who: Person, device: Device, Json(b): Json<RecoverBody>) -> ApiResult<StatusCode> {
    run(lock, who, device, move |lock, person, session| lock.recover(person, session, &b.recovery_key.0, &b.passphrase.0)).await.map(|()| DONE)
}

async fn change(lock: Engine, who: Person, device: Device, Json(b): Json<ChangeBody>) -> ApiResult<StatusCode> {
    run(lock, who, device, move |lock, person, session| lock.change(person, session, &b.passphrase.0, &b.next.0)).await.map(|()| DONE)
}

/// Says what is to be moved in from the box's drives, in place of what was said before: only
/// what the host browser would let the Owner delete. Nothing moves until `move_in`.
async fn waiting(State(st): State<Shared>, lock: Engine, who: Person, device: Device, Json(b): Json<WaitingBody>) -> ApiResult<Json<Status>> {
    Lock::owner(&who.0.person, device.0.session())?;
    let asked = tokio::task::spawn_blocking(move || -> ApiResult<Vec<Asked>> {
        let host = st.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, "this castle does not show the files of the computer it is on".into()))?;
        b.items.into_iter().map(|item| Ok(Asked { from: host.may_leave(&crate::host::parse(&item.path)?)?, to: item.to })).collect()
    })
    .await
    .map_err(|_| LockError::Storage)??;
    run(lock, who, device, move |lock, person, session| {
        lock.set_waiting(person, session, asked)?;
        lock.status(person, session)
    })
    .await
    .map(Json)
}

/// Starts moving it in. Answers at once; `/lock` says how it goes.
async fn move_in(State(st): State<Shared>, lock: Engine, who: Person, device: Device) -> ApiResult<Json<Status>> {
    let engine = lock.0.clone();
    run(lock, who, device, move |lock, person, session| {
        engine.move_in(person, session, move |gone| st.theater.forget(gone))?;
        lock.status(person, session)
    })
    .await
    .map(Json)
}

async fn close(lock: Engine, who: Person, device: Device, Json(b): Json<CloseBody>) -> ApiResult<StatusCode> {
    run(lock, who, device, move |lock, person, session| {
        Lock::owner(person, session)?;
        if b.all {
            lock.lock_all();
        } else {
            lock.lock_session(session);
        }
        Ok(DONE)
    })
    .await
}

async fn list(lock: Engine, who: Person, device: Device, Json(b): Json<PathBody>) -> ApiResult<Json<Vec<Item>>> {
    run(lock, who, device, move |lock, person, session| lock.list(person, session, &b.path)).await.map(Json)
}

async fn mkdir(lock: Engine, who: Person, device: Device, Json(b): Json<PathBody>) -> ApiResult<StatusCode> {
    run(lock, who, device, move |lock, person, session| lock.mkdir(person, session, &b.path)).await.map(|()| DONE)
}

async fn rename(lock: Engine, who: Person, device: Device, Json(b): Json<RenameBody>) -> ApiResult<StatusCode> {
    run(lock, who, device, move |lock, person, session| lock.rename(person, session, &b.from, &b.to)).await.map(|()| DONE)
}

async fn delete(lock: Engine, who: Person, device: Device, Json(b): Json<PathBody>) -> ApiResult<Json<serde_json::Value>> {
    let files = run(lock, who, device, move |lock, person, session| lock.delete(person, session, &b.path)).await?;
    Ok(Json(serde_json::json!({ "files": files })))
}

async fn verify(lock: Engine, who: Person, device: Device) -> ApiResult<Json<Verified>> {
    run(lock, who, device, |lock, person, session| lock.verify_all(person, session)).await.map(Json)
}

async fn ticket(lock: Engine, who: Person, device: Device, Json(b): Json<PathBody>) -> ApiResult<Json<IssuedTicket>> {
    run(lock, who, device, move |lock, person, session| lock.issue_ticket(person, session, &b.path)).await.map(Json)
}

/// An upload's body as a reader. It ends only where the sender said it does: one that broke off
/// is an error, so half a file is never kept as a whole one.
struct Incoming {
    parts: tokio::sync::mpsc::Receiver<Option<Bytes>>,
    now: Bytes,
    ended: bool,
}

impl Read for Incoming {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        while self.now.is_empty() && !self.ended {
            match self.parts.blocking_recv() {
                Some(Some(bytes)) => self.now = bytes,
                Some(None) => self.ended = true,
                None => return Err(io::ErrorKind::ConnectionAborted.into()),
            }
        }
        let take = self.now.len().min(out.len());
        out[..take].copy_from_slice(&self.now.split_to(take));
        Ok(take)
    }
}

#[derive(Deserialize)]
struct UploadLine {
    path: String,
    #[serde(default)]
    mime: String,
}

/// Puts a file in. The body is one line of JSON (`{"path":"Papers/will.pdf","mime":"..."}`),
/// a newline, and then the file itself: so its name is in no address and no header.
async fn upload(lock: Engine, who: Person, device: Device, body: Body) -> ApiResult<Json<Stored>> {
    let (tx, parts) = tokio::sync::mpsc::channel::<Option<Bytes>>(8);
    let kept = tokio::spawn(run(lock, who, device, move |lock, person, session| {
        // Before any of the body is looked at.
        lock.enter(person, session)?;
        let mut reader = io::BufReader::with_capacity(CHUNK, Incoming { parts, now: Bytes::new(), ended: false });
        let mut line = Vec::new();
        (&mut reader).take(MAX_UPLOAD_LINE).read_until(b'\n', &mut line).map_err(|_| LockError::BadInput(BROKE_OFF))?;
        let about: UploadLine = line.strip_suffix(b"\n").and_then(|l| serde_json::from_slice(l).ok()).ok_or(LockError::BadInput("an upload starts with a line saying what it is"))?;
        lock.put_file(person, session, &about.path, reader, &about.mime)
    }));
    let mut stream = body.into_data_stream();
    loop {
        let part = match stream.next().await {
            Some(Ok(bytes)) => Some(bytes),
            Some(Err(_)) => break, // `tx` dropped without an end is what says it broke off
            None => None,
        };
        let end = part.is_none();
        // Refused already (a name that is taken, Lock shut): the answer says why.
        if tx.send(part).await.is_err() || end {
            break;
        }
    }
    drop(tx);
    kept.await.map_err(|_| LockError::Storage)?.map(Json)
}

#[derive(Deserialize)]
struct OpenQuery {
    /// `?download=true`: save it, rather than show it.
    #[serde(default)]
    download: bool,
}

/// `bytes=a-b` as (start, end not included). None: the whole file. Err: not in the file.
fn wanted(range: Option<&str>, size: u64) -> std::result::Result<Option<(u64, u64)>, ()> {
    let Some((first, last)) = range.and_then(|r| r.trim().strip_prefix("bytes=")).filter(|r| !r.contains(',')).and_then(|r| r.split_once('-')) else { return Ok(None) };
    let number = |text: &str| text.trim().parse::<u64>().map_err(|_| ());
    let (start, end) = match (first.trim().is_empty(), last.trim().is_empty()) {
        (true, true) => return Ok(None),
        (true, false) => (size.saturating_sub(number(last)?), size),
        (false, true) => (number(first)?, size),
        (false, false) => (number(first)?, number(last)?.saturating_add(1).min(size)),
    };
    if start < end { Ok(Some((start, end))) } else { Err(()) }
}

/// Whether a browser may show this type in place. Anything that could run as a page of the
/// box's own (HTML, SVG, XML) is only ever saved.
fn shows(mime: &str) -> bool {
    let kind = mime.split(';').next().unwrap_or("").trim().to_ascii_lowercase();
    let media = ["image/", "video/", "audio/"].iter().any(|k| kind.starts_with(k)) && !kind.contains("xml");
    media || kind == "application/pdf" || kind == "text/plain"
}

async fn open_ticket(State(st): State<Shared>, Extension(lock): Engine, UrlPath(ticket): UrlPath<String>, Query(q): Query<OpenQuery>, headers: HeaderMap) -> ApiResult<Response> {
    let opened = lock.redeem_ticket(&ticket)?;
    if !st.sessions.alive_id(opened.session()) {
        lock.end_session(opened.session());
        return Err(LockError::NotFound.into());
    }
    let size = opened.size;
    let Ok(range) = wanted(headers.get(header::RANGE).and_then(|v| v.to_str().ok()), size) else {
        return Ok((StatusCode::RANGE_NOT_SATISFIABLE, [(header::CONTENT_RANGE, format!("bytes */{size}"))]).into_response());
    };
    let (start, end) = range.unwrap_or((0, size));
    let inline = shows(&opened.mime) && !q.download;
    let mime = if inline { opened.mime.clone() } else { ANY_MIME.to_string() };
    // RFC 5987: every byte that is not plainly safe is written as %XX.
    let name: String = opened.name.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { char::from(b).to_string() } else { format!("%{b:02X}") }).collect();
    let (tx, mut rx) = tokio::sync::mpsc::channel::<io::Result<Bytes>>(4);
    tokio::task::spawn_blocking(move || {
        let sent = lock.read_opened(&opened, start, end, &mut |part| tx.blocking_send(Ok(Bytes::copy_from_slice(part))).map_err(|_| LockError::Storage));
        if sent.is_err() {
            // Cut the answer off, rather than let a part of the file pass for the whole.
            let _ = tx.blocking_send(Err(io::ErrorKind::ConnectionAborted.into()));
        }
    });
    let mut res = Response::new(Body::from_stream(futures_util::stream::poll_fn(move |cx| rx.poll_recv(cx))));
    let mut say = |header, value: String| {
        if let Ok(value) = HeaderValue::from_str(&value) {
            res.headers_mut().insert(header, value);
        }
    };
    say(header::CONTENT_LENGTH, (end - start).to_string());
    say(header::CONTENT_TYPE, mime);
    say(header::CONTENT_DISPOSITION, format!("{}; filename*=UTF-8''{name}", if inline { "inline" } else { "attachment" }));
    say(header::ACCEPT_RANGES, "bytes".into());
    say(header::CACHE_CONTROL, "no-store".into());
    say(header::X_CONTENT_TYPE_OPTIONS, "nosniff".into());
    if range.is_some() {
        say(header::CONTENT_RANGE, format!("bytes {start}-{}/{size}", end - 1));
        *res.status_mut() = StatusCode::PARTIAL_CONTENT;
    }
    Ok(res)
}

#[cfg(test)]
#[path = "lock_tests.rs"]
mod tests;
#[cfg(test)]
mod privacy_tests;

//! The sealed channel: end-to-end encryption between the Castle apps and this box, so that
//! castle.dogs.red (its Worker, its Durable Object, Cloudflare, whoever runs them) carries only
//! ciphertext. The spec and threat model are in notes/zero-trust.md ("The channel"); the
//! client is app/src/lib/seal.js. Both follow the same test vectors (door/seal-vectors.json).
//!
//! In short:
//! - The box has one long-term identity key: ECDSA P-256 (`seal.key`, PKCS#8, beside
//!   `door.key`, never leaves the box). Apps pin its public key at a trusted first contact.
//! - Handshake (`POST /<castle>/api/v1/seal/hello`, one round trip, SIGMA / TLS 1.3 style):
//!   the app sends an ephemeral P-256 key and a nonce; the box answers its own ephemeral key,
//!   a session id, and an ECDSA signature over the transcript hash `th`. Keys come from
//!   HKDF-SHA256 over the ECDH secret, salted with `th`.
//! - Each request (`POST /<castle>/api/v1/seal`) is one exchange `n` of a session: its own
//!   AES-256-GCM keys per direction, records of at most 64 KiB with a sequence-number nonce and
//!   a last-record flag (no truncation, reordering or splicing), `n` accepted once (a sliding
//!   window: no replay). The method, path, headers (the app's bearer session included) and body
//!   are inside; so is the answer's status, headers and body.
//! - The app's device key (notes/zero-trust.md) signs `th` in the first request's head; the
//!   session is then bound to that device, and every request inside it carries `Sealed`.

use std::collections::HashMap;
use std::path::Path;
use std::sync::{Arc, Mutex, OnceLock};
use std::time::{Duration, Instant};

use axum::{
    Router,
    body::{Body, Bytes},
    extract::{ConnectInfo, Request, State},
    http::{HeaderMap, HeaderName, HeaderValue, Method, StatusCode, Uri, header},
    response::{IntoResponse, Response},
};
use futures_util::StreamExt;
use ring::{
    aead, agreement, digest, hkdf,
    rand::{SecureRandom, SystemRandom},
    signature::{self, EcdsaKeyPair, KeyPair},
};
use tower::ServiceExt;

use super::{EdgeVisitor, hex};
use crate::Shared;

pub const VERSION: u8 = 1;
const LABEL: &[u8] = b"castle-seal-v1";
/// The identity key's file, beside the door's secret.
pub const KEY_FILE: &str = "seal.key";
pub const PUBLIC_LEN: usize = 65;
pub const NONCE_LEN: usize = 32;
pub const SID_LEN: usize = 16;
pub const SIG_LEN: usize = 64;
/// `[VERSION][client ephemeral 65][client nonce 32]`
pub const HELLO_LEN: usize = 1 + PUBLIC_LEN + NONCE_LEN;
/// `[VERSION][box identity 65][box ephemeral 65][sid 16][signature 64]`
pub const REPLY_LEN: usize = 1 + PUBLIC_LEN + PUBLIC_LEN + SID_LEN + SIG_LEN;
/// `[VERSION][sid 16][n u64 BE]` before a request's records.
pub const PREFIX_LEN: usize = 1 + SID_LEN + 8;
/// Plain bytes in one record, before its flag byte and tag.
pub const MAX_RECORD: usize = 64 * 1024;
const TAG_LEN: usize = 16;
const MAX_CIPHER: usize = MAX_RECORD + 1 + TAG_LEN;
const FLAG_MORE: u8 = 0;
const FLAG_LAST: u8 = 1;
/// Exchanges a session takes out of order before an old one is refused.
pub const WINDOW: u64 = 1024;
const IDLE: Duration = Duration::from_secs(2 * 3600);
const LIFETIME: Duration = Duration::from_secs(24 * 3600);
const MAX_SESSIONS: usize = 4096;
/// What a sealed request may name: paths of this castle only, never the channel itself.
const SEAL_PATH: &str = "/api/v1/seal";
/// Headers the app may not set inside: the box sets them from what the edge proved, or they
/// belong to the transport. With them, every `cf-*` (Cloudflare's) and every `x-castle-*`
/// but the few the app itself sends (`APP_CASTLE_HEADERS`): `strip_inner`.
const FROM_TRANSPORT: [&str; 15] = [
    "forwarded",
    "x-real-ip",
    "true-client-ip",
    "host",
    "x-forwarded-for",
    "x-forwarded-host",
    "x-forwarded-proto",
    "x-castle-edge",
    "x-castle-place",
    "x-castle-device",
    "cookie",
    "connection",
    "transfer-encoding",
    "upgrade",
    "te",
];
/// The `x-castle-*` headers an app sends on its own calls: the cookie door's CSRF mark, the
/// time a `Castle-Proof` signs, and Master's switch.
const APP_CASTLE_HEADERS: [&str; 3] = ["x-castle-door", "x-castle-time", "x-castle-master"];

/// Whether a header the app put inside is dropped before the transport's own go in.
fn strip_inner(lower: &str) -> bool {
    FROM_TRANSPORT.contains(&lower)
        || lower.starts_with("tailscale-")
        || lower.starts_with("cf-")
        || (lower.starts_with("x-castle-") && !APP_CASTLE_HEADERS.contains(&lower))
}

const HOP: [&str; 7] = ["connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade", "te", "trailer"];

// ---- Primitives (the vectors in seal-vectors.json pin each one) ----

struct Len(usize);
impl hkdf::KeyType for Len {
    fn len(&self) -> usize {
        self.0
    }
}

/// HKDF-SHA256 (RFC 5869), extract then expand, as WebCrypto's HKDF does it.
pub fn hkdf_sha256(salt: &[u8], ikm: &[u8], info: &[&[u8]], out: &mut [u8]) {
    let prk = hkdf::Salt::new(hkdf::HKDF_SHA256, salt).extract(ikm);
    prk.expand(info, Len(out.len())).and_then(|okm| okm.fill(out)).expect("HKDF output length");
}

pub fn sha256(parts: &[&[u8]]) -> [u8; 32] {
    let mut ctx = digest::Context::new(&digest::SHA256);
    for p in parts {
        ctx.update(p);
    }
    let mut out = [0u8; 32];
    out.copy_from_slice(ctx.finish().as_ref());
    out
}

/// The transcript hash both ends sign or check:
/// SHA-256("castle-seal-v1\n" || len(castle) u8 || castle || box identity || client ephemeral
/// || client nonce || box ephemeral || sid).
pub fn transcript(castle: &str, identity: &[u8], ce: &[u8], cn: &[u8], be: &[u8], sid: &[u8]) -> [u8; 32] {
    let name = castle.as_bytes();
    sha256(&[LABEL, b"\n", &[name.len().min(255) as u8], &name[..name.len().min(255)], identity, ce, cn, be, sid])
}

/// The session's two secrets, from the ECDH secret and the transcript: (app to box, box to app).
pub fn session_secrets(shared: &[u8], th: &[u8; 32]) -> ([u8; 32], [u8; 32]) {
    let mut c2s = [0u8; 32];
    let mut s2c = [0u8; 32];
    hkdf_sha256(th, shared, &[LABEL, b" c2s"], &mut c2s);
    hkdf_sha256(th, shared, &[LABEL, b" s2c"], &mut s2c);
    (c2s, s2c)
}

/// One direction of one exchange: AES-256-GCM key and base nonce.
/// `dir` is b"req" (app to box, from c2s) or b"res" (box to app, from s2c).
pub fn exchange_key(secret: &[u8; 32], th: &[u8; 32], dir: &[u8], n: u64) -> ([u8; 32], [u8; 12]) {
    let mut okm = [0u8; 44];
    hkdf_sha256(th, secret, &[LABEL, b" ", dir, &n.to_be_bytes()], &mut okm);
    let mut key = [0u8; 32];
    let mut iv = [0u8; 12];
    key.copy_from_slice(&okm[..32]);
    iv.copy_from_slice(&okm[32..]);
    (key, iv)
}

/// What a device signs to prove itself inside a session (its key signs these bytes with
/// ECDSA P-256 / SHA-256): SHA-256("castle-seal-v1 device\n" || th).
pub fn device_message(th: &[u8; 32]) -> [u8; 32] {
    sha256(&[LABEL, b" device\n", th])
}

fn nonce_of(iv: &[u8; 12], seq: u64) -> aead::Nonce {
    let mut n = *iv;
    for (i, b) in seq.to_be_bytes().iter().enumerate() {
        n[4 + i] ^= b;
    }
    aead::Nonce::assume_unique_for_key(n)
}

fn aes(key: &[u8; 32]) -> aead::LessSafeKey {
    aead::LessSafeKey::new(aead::UnboundKey::new(&aead::AES_256_GCM, key).expect("AES-256 key"))
}

/// Seals records in order: `[length u32 BE][AES-256-GCM(data || flag)]`.
pub struct Sealer {
    key: aead::LessSafeKey,
    iv: [u8; 12],
    seq: u64,
    done: bool,
}

impl Sealer {
    pub fn new(key: &[u8; 32], iv: &[u8; 12]) -> Self {
        Self { key: aes(key), iv: *iv, seq: 0, done: false }
    }

    /// One record; `data` at most MAX_RECORD. Nothing may follow a last record.
    pub fn record(&mut self, data: &[u8], last: bool) -> Vec<u8> {
        assert!(data.len() <= MAX_RECORD && !self.done, "record too large, or after the last");
        let mut buf = Vec::with_capacity(4 + data.len() + 1 + TAG_LEN);
        buf.extend_from_slice(&[0u8; 4]);
        buf.extend_from_slice(data);
        buf.push(if last { FLAG_LAST } else { FLAG_MORE });
        let mut body = buf.split_off(4);
        self.key.seal_in_place_append_tag(nonce_of(&self.iv, self.seq), aead::Aad::empty(), &mut body).expect("seal");
        self.seq += 1;
        self.done = last;
        buf.copy_from_slice(&(body.len() as u32).to_be_bytes());
        buf.extend_from_slice(&body);
        buf
    }

    /// Any length of data, cut into records; `last` marks the final one.
    pub fn records(&mut self, data: &[u8], last: bool) -> Vec<u8> {
        let mut out = Vec::with_capacity(data.len() + (data.len() / MAX_RECORD + 1) * 21);
        let mut pieces = data.chunks(MAX_RECORD).peekable();
        if pieces.peek().is_none() {
            return if last { self.record(&[], true) } else { out };
        }
        while let Some(piece) = pieces.next() {
            out.extend(self.record(piece, last && pieces.peek().is_none()));
        }
        out
    }
}

#[derive(Debug, PartialEq, Eq)]
pub enum OpenError {
    /// A record does not decrypt: altered, reordered, or from another exchange.
    Forged,
    /// A length no record can have.
    Malformed,
    /// Something came after the last record.
    AfterLast,
}

/// Opens records in order from bytes as they arrive.
pub struct Opener {
    key: aead::LessSafeKey,
    iv: [u8; 12],
    seq: u64,
    buf: Vec<u8>,
    at: usize,
    pub done: bool,
}

impl Opener {
    pub fn new(key: &[u8; 32], iv: &[u8; 12]) -> Self {
        Self { key: aes(key), iv: *iv, seq: 0, buf: Vec::new(), at: 0, done: false }
    }

    pub fn push(&mut self, bytes: &[u8]) {
        if self.at > 0 && self.at == self.buf.len() {
            self.buf.clear();
            self.at = 0;
        } else if self.at > MAX_CIPHER {
            self.buf.drain(..self.at);
            self.at = 0;
        }
        self.buf.extend_from_slice(bytes);
    }

    /// Bytes waiting that are not yet a whole record.
    pub fn pending(&self) -> usize {
        self.buf.len() - self.at
    }

    /// The next whole record: (data, last), or None until more bytes come.
    pub fn next(&mut self) -> Result<Option<(Vec<u8>, bool)>, OpenError> {
        let rest = &self.buf[self.at..];
        if rest.is_empty() {
            return Ok(None);
        }
        if self.done {
            return Err(OpenError::AfterLast);
        }
        if rest.len() < 4 {
            return Ok(None);
        }
        let len = u32::from_be_bytes([rest[0], rest[1], rest[2], rest[3]]) as usize;
        if !(1 + TAG_LEN..=MAX_CIPHER).contains(&len) {
            return Err(OpenError::Malformed);
        }
        if rest.len() < 4 + len {
            return Ok(None);
        }
        let mut body = rest[4..4 + len].to_vec();
        self.at += 4 + len;
        let plain = self.key.open_in_place(nonce_of(&self.iv, self.seq), aead::Aad::empty(), &mut body).map_err(|_| OpenError::Forged)?;
        self.seq += 1;
        let flag = plain[plain.len() - 1];
        let n = plain.len() - 1;
        let last = match flag {
            FLAG_LAST => true,
            FLAG_MORE => false,
            _ => return Err(OpenError::Forged),
        };
        body.truncate(n);
        self.done = last;
        Ok(Some((body, last)))
    }
}

// ---- The box's identity ----

pub struct Identity {
    pair: EcdsaKeyPair,
    public: [u8; PUBLIC_LEN],
}

impl Identity {
    pub fn from_pkcs8(der: &[u8]) -> Result<Self, String> {
        let rng = SystemRandom::new();
        let pair = EcdsaKeyPair::from_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, der, &rng).map_err(|_| "the channel key is not a P-256 key".to_string())?;
        let mut public = [0u8; PUBLIC_LEN];
        public.copy_from_slice(pair.public_key().as_ref());
        Ok(Self { pair, public })
    }

    pub fn generate() -> Result<(Self, Vec<u8>), String> {
        let rng = SystemRandom::new();
        let der = EcdsaKeyPair::generate_pkcs8(&signature::ECDSA_P256_SHA256_FIXED_SIGNING, &rng).map_err(|_| "no channel key could be made".to_string())?;
        let der = der.as_ref().to_vec();
        Ok((Self::from_pkcs8(&der)?, der))
    }

    /// `seal.key` in `dir`, made (0600) the first time.
    pub fn load_or_make(dir: &Path) -> Result<Self, String> {
        let file = dir.join(KEY_FILE);
        if let Ok(der) = std::fs::read(&file) {
            return Self::from_pkcs8(&der);
        }
        let (me, der) = Self::generate()?;
        std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let tmp = file.with_extension("key.tmp");
        write_private(&tmp, &der).and_then(|_| std::fs::rename(&tmp, &file)).map_err(|e| format!("{}: {e}", file.display()))?;
        Ok(me)
    }

    pub fn public(&self) -> &[u8; PUBLIC_LEN] {
        &self.public
    }

    pub fn sign(&self, msg: &[u8]) -> [u8; SIG_LEN] {
        let sig = self.pair.sign(&SystemRandom::new(), msg).expect("ECDSA signature");
        let mut out = [0u8; SIG_LEN];
        out.copy_from_slice(sig.as_ref());
        out
    }

    /// The code a person compares (or types) to check the key: see `code_of`.
    pub fn code(&self) -> String {
        code_of(&self.public)
    }
}

/// The code of the key already in `dir`, made by the box when it ran; never makes one (the
/// pairing command runs as another account than the box).
pub fn existing_code(dir: &Path) -> Option<String> {
    let der = std::fs::read(dir.join(KEY_FILE)).ok()?;
    Identity::from_pkcs8(&der).ok().map(|id| id.code())
}

fn write_private(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
    #[cfg(unix)]
    {
        use std::io::Write;
        use std::os::unix::fs::OpenOptionsExt;
        let mut f = std::fs::OpenOptions::new().write(true).create(true).truncate(true).mode(0o600).open(path)?;
        f.write_all(bytes)
    }
    #[cfg(not(unix))]
    {
        std::fs::write(path, bytes)
    }
}

/// 80 bits of SHA-256("castle-seal-key\n" || key), Crockford base32, in four groups of four:
/// what the box shows and the app shows, to be compared.
pub fn code_of(public: &[u8]) -> String {
    code80(&sha256(&[b"castle-seal-key\n", public]))
}

/// The first 80 bits of a hash, Crockford base32, in four groups of four ("ABCD-EFGH-...").
/// The seal key's code and a device's code (door/devices.rs) are both written this way.
pub fn code80(h: &[u8; 32]) -> String {
    const ABC: &[u8; 32] = b"0123456789ABCDEFGHJKMNPQRSTVWXYZ";
    let mut bits: u128 = 0;
    for b in &h[..10] {
        bits = bits << 8 | *b as u128;
    }
    let mut out = String::with_capacity(19);
    for i in 0..16 {
        if i > 0 && i % 4 == 0 {
            out.push('-');
        }
        out.push(ABC[((bits >> (75 - 5 * i)) & 31) as usize] as char);
    }
    out
}

/// A device's ECDSA P-256 signature (raw 64-byte r||s, hex) over `bytes` by `public_key`
/// (65-byte uncompressed, hex). Same contract as door/devices.rs `verify`.
pub fn verify_device(public_key: &str, bytes: &[u8], sig: &str) -> bool {
    let (Some(key), Some(sig)) = (unhex(public_key), unhex(sig)) else { return false };
    key.len() == PUBLIC_LEN && sig.len() == SIG_LEN && signature::UnparsedPublicKey::new(&signature::ECDSA_P256_SHA256_FIXED, &key).verify(bytes, &sig).is_ok()
}

pub fn unhex(s: &str) -> Option<Vec<u8>> {
    if s.len() % 2 != 0 || s.len() > 512 {
        return None;
    }
    (0..s.len()).step_by(2).map(|i| u8::from_str_radix(s.get(i..i + 2)?, 16).ok()).collect()
}

// ---- Sessions ----

struct Session {
    th: [u8; 32],
    c2s: [u8; 32],
    s2c: [u8; 32],
    device: Option<String>,
    made: Instant,
    used: Instant,
    top: u64,
    seen: [u64; (WINDOW / 64) as usize],
}

impl Session {
    /// Takes exchange `n` once: false for one already taken, or too far behind.
    fn take(&mut self, n: u64) -> bool {
        if n == 0 {
            return false;
        }
        if n > self.top {
            let shift = n - self.top;
            if shift >= WINDOW {
                self.seen = [0; (WINDOW / 64) as usize];
            } else {
                for _ in 0..shift {
                    // Slide by one: bit i is exchange top - i.
                    let mut carry = 0u64;
                    for w in self.seen.iter_mut() {
                        let next = *w >> 63;
                        *w = *w << 1 | carry;
                        carry = next;
                    }
                }
            }
            self.top = n;
            self.seen[0] |= 1;
            return true;
        }
        let back = self.top - n;
        if back >= WINDOW {
            return false;
        }
        let (word, bit) = ((back / 64) as usize, back % 64);
        if self.seen[word] >> bit & 1 == 1 {
            return false;
        }
        self.seen[word] |= 1 << bit;
        true
    }
}

/// What the channel keeps in memory: the identity and the live sessions. A box that restarts
/// forgets its sessions; apps make a new one (`again`).
pub struct Seal {
    identity: Option<Identity>,
    sessions: Mutex<HashMap<[u8; SID_LEN], Session>>,
    inner: OnceLock<Router>,
}

impl Seal {
    pub fn open(dir: &Path) -> Self {
        let identity = match Identity::load_or_make(dir) {
            Ok(id) => Some(id),
            Err(why) => {
                eprintln!("[castled] the sealed channel is off: {why}");
                None
            }
        };
        Self::with(identity)
    }

    pub fn with(identity: Option<Identity>) -> Self {
        Self { identity, sessions: Mutex::new(HashMap::new()), inner: OnceLock::new() }
    }

    #[cfg(test)]
    pub fn identity(&self) -> Option<&Identity> {
        self.identity.as_ref()
    }

    /// `{ v, castle, key, code }` for /hello, or null with no identity.
    pub fn about(&self, castle: &str) -> serde_json::Value {
        match &self.identity {
            Some(id) => serde_json::json!({ "v": VERSION, "castle": castle, "key": hex(id.public()), "code": id.code() }),
            None => serde_json::Value::Null,
        }
    }

    /// Answers a hello: the reply bytes. The session is kept.
    pub fn respond(&self, castle: &str, hello: &[u8]) -> Result<Vec<u8>, &'static str> {
        let id = self.identity.as_ref().ok_or("the sealed channel is off on this box")?;
        if hello.len() != HELLO_LEN || hello[0] != VERSION {
            return Err("not a hello this box knows");
        }
        let (ce, cn) = (&hello[1..1 + PUBLIC_LEN], &hello[1 + PUBLIC_LEN..]);
        let rng = SystemRandom::new();
        let eph = agreement::EphemeralPrivateKey::generate(&agreement::ECDH_P256, &rng).map_err(|_| "no key")?;
        let be = eph.compute_public_key().map_err(|_| "no key")?;
        let mut sid = [0u8; SID_LEN];
        rng.fill(&mut sid).map_err(|_| "no randomness")?;
        let th = transcript(castle, id.public(), ce, cn, be.as_ref(), &sid);
        let shared = agreement::agree_ephemeral(eph, &agreement::UnparsedPublicKey::new(&agreement::ECDH_P256, ce), |k| k.to_vec()).map_err(|_| "not a P-256 key")?;
        let (c2s, s2c) = session_secrets(&shared, &th);
        let sig = id.sign(&th);
        let now = Instant::now();
        {
            let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
            map.retain(|_, s| now.duration_since(s.used) < IDLE && now.duration_since(s.made) < LIFETIME);
            if map.len() >= MAX_SESSIONS {
                if let Some(victim) = evictee(&map) {
                    map.remove(&victim);
                }
            }
            map.insert(sid, Session { th, c2s, s2c, device: None, made: now, used: now, top: 0, seen: [0; (WINDOW / 64) as usize] });
        }
        let mut out = Vec::with_capacity(REPLY_LEN);
        out.push(VERSION);
        out.extend_from_slice(id.public());
        out.extend_from_slice(be.as_ref());
        out.extend_from_slice(&sid);
        out.extend_from_slice(&sig);
        Ok(out)
    }

    /// The keys of exchange `n` (request, response), if the session is live. Not yet taken.
    fn keys(&self, sid: &[u8; SID_LEN], n: u64) -> Option<(([u8; 32], [u8; 12]), ([u8; 32], [u8; 12]))> {
        let map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let s = map.get(sid)?;
        let now = Instant::now();
        if now.duration_since(s.used) >= IDLE || now.duration_since(s.made) >= LIFETIME {
            return None;
        }
        Some((exchange_key(&s.c2s, &s.th, b"req", n), exchange_key(&s.s2c, &s.th, b"res", n)))
    }

    /// After the head opened: takes `n` (once), and binds the device the head names, if any.
    /// The device bound to the session, or why not.
    fn admit(&self, sid: &[u8; SID_LEN], n: u64, device: Option<&DeviceProof>) -> Result<Option<String>, &'static str> {
        let mut map = self.sessions.lock().unwrap_or_else(|e| e.into_inner());
        let s = map.get_mut(sid).ok_or("again")?;
        if let Some(proof) = device {
            let key = proof.k.to_ascii_lowercase();
            match &s.device {
                Some(bound) if *bound != key => return Err("this channel belongs to another device"),
                Some(_) => {}
                None => {
                    if !verify_device(&key, &device_message(&s.th), &proof.s) {
                        return Err("the device's signature does not check");
                    }
                }
            }
            if s.device.is_none() {
                s.device = Some(key);
            }
        }
        if !s.take(n) {
            return Err("this request was already seen");
        }
        s.used = Instant::now();
        Ok(s.device.clone())
    }
}

/// The session to drop for a new one when the box holds all it keeps: the oldest of those never
/// used (a flood of hellos makes only these); then the least recently used of those no device
/// is bound to (anyone can make and use those); only when there are none, the least recently
/// used of all. A session a device proved itself on is never pushed out by strangers alone.
fn evictee(map: &HashMap<[u8; SID_LEN], Session>) -> Option<[u8; SID_LEN]> {
    map.iter()
        .filter(|(_, s)| s.top == 0)
        .min_by_key(|(_, s)| s.made)
        .or_else(|| map.iter().filter(|(_, s)| s.device.is_none()).min_by_key(|(_, s)| s.used))
        .or_else(|| map.iter().min_by_key(|(_, s)| s.used))
        .map(|(k, _)| *k)
}

/// Every request that came through the channel carries this: the device key the session is
/// bound to (hex, 65-byte uncompressed P-256), once the app proved it.
#[derive(Clone, Debug, Default)]
pub struct Sealed {
    /// Read by the device-key code (door/devices.rs `proven_device`, notes/zero-trust.md).
    pub device: Option<String>,
}

#[derive(serde::Deserialize)]
struct DeviceProof {
    k: String,
    s: String,
}

#[derive(serde::Deserialize)]
struct Head {
    m: String,
    p: String,
    #[serde(default)]
    h: Vec<(String, String)>,
    #[serde(default)]
    d: Option<DeviceProof>,
}

// ---- The door's two calls ----

fn plain(status: StatusCode, msg: &str, again: bool) -> Response {
    let mut res = (status, axum::Json(serde_json::json!({ "error": msg, "seal": if again { "again" } else { "refused" } }))).into_response();
    if again {
        res.headers_mut().insert("x-castle-seal", HeaderValue::from_static("again"));
    }
    res
}

/// `POST /<castle>/api/v1/seal/hello`: a new session.
pub async fn hello(State(st): State<Shared>, body: Bytes) -> Response {
    let Some(door) = st.door.clone() else { return plain(StatusCode::NOT_FOUND, "not found", false) };
    match door.seal.respond(&door.config.name, &body) {
        Ok(reply) => ([(header::CONTENT_TYPE, "application/octet-stream"), (header::CACHE_CONTROL, "no-store")], reply).into_response(),
        Err(why) => plain(StatusCode::BAD_REQUEST, why, false),
    }
}

type Outer = axum::body::BodyDataStream;

/// Reads from the outer body until the opener has a whole record (or the body ends).
async fn next_record(outer: &mut Outer, opener: &mut Opener) -> Result<Option<(Vec<u8>, bool)>, String> {
    loop {
        match opener.next() {
            Ok(Some(rec)) => return Ok(Some(rec)),
            Ok(None) => {}
            Err(e) => return Err(format!("{e:?}")),
        }
        match outer.next().await {
            Some(Ok(bytes)) => opener.push(&bytes),
            Some(Err(e)) => return Err(e.to_string()),
            None => return if opener.pending() == 0 { Ok(None) } else { Err("cut short".into()) },
        }
    }
}

/// `POST /<castle>/api/v1/seal`: one sealed request, answered sealed.
pub async fn exchange(State(st): State<Shared>, req: Request) -> Response {
    let Some(door) = st.door.clone() else { return plain(StatusCode::NOT_FOUND, "not found", false) };
    let (parts, body) = req.into_parts();
    let mut outer = body.into_data_stream();
    // The prefix: version, session, exchange number.
    let mut prefix = Vec::with_capacity(PREFIX_LEN);
    let mut extra = Vec::new();
    while prefix.len() < PREFIX_LEN {
        match outer.next().await {
            Some(Ok(bytes)) => {
                let want = PREFIX_LEN - prefix.len();
                prefix.extend_from_slice(&bytes[..want.min(bytes.len())]);
                if bytes.len() > want {
                    extra.extend_from_slice(&bytes[want..]);
                }
            }
            _ => return plain(StatusCode::BAD_REQUEST, "not a sealed request", false),
        }
    }
    if prefix[0] != VERSION {
        return plain(StatusCode::BAD_REQUEST, "not a sealed request this box knows", false);
    }
    let mut sid = [0u8; SID_LEN];
    sid.copy_from_slice(&prefix[1..1 + SID_LEN]);
    let n = u64::from_be_bytes(prefix[1 + SID_LEN..].try_into().unwrap_or([0; 8]));
    let Some(((req_key, req_iv), (res_key, res_iv))) = door.seal.keys(&sid, n) else {
        return plain(StatusCode::CONFLICT, "start the channel again", true);
    };
    let mut opener = Opener::new(&req_key, &req_iv);
    opener.push(&extra);
    let (head, last) = match next_record(&mut outer, &mut opener).await {
        Ok(Some(rec)) => rec,
        _ => return plain(StatusCode::BAD_REQUEST, "the request does not open", false),
    };
    let Ok(head) = serde_json::from_slice::<Head>(&head) else { return plain(StatusCode::BAD_REQUEST, "the request does not open", false) };
    let device = match door.seal.admit(&sid, n, head.d.as_ref()) {
        Ok(device) => device,
        Err("again") => return plain(StatusCode::CONFLICT, "start the channel again", true),
        Err(why) => return plain(StatusCode::FORBIDDEN, why, false),
    };
    let sealer = Sealer::new(&res_key, &res_iv);
    let res = match inner_request(&door.config.name, &parts, head, last, outer, opener, device) {
        Ok(inner) => dispatch(&st, &door, inner).await,
        Err(res) => res,
    };
    sealed_response(sealer, res)
}

/// The request inside, with what the edge proved (visitor, address) and nothing the app made up.
fn inner_request(castle: &str, outer: &axum::http::request::Parts, head: Head, last: bool, rest: Outer, opener: Opener, device: Option<String>) -> Result<Request, Response> {
    let refuse = |status: StatusCode, msg: &str| super::refuse(status, msg);
    let method = Method::from_bytes(head.m.as_bytes()).map_err(|_| refuse(StatusCode::BAD_REQUEST, "bad method"))?;
    let base = format!("/{castle}/");
    if !head.p.starts_with(&base) || head.p.starts_with(&format!("/{castle}{SEAL_PATH}")) || head.p.contains('#') {
        return Err(refuse(StatusCode::NOT_FOUND, "not found"));
    }
    let uri: Uri = head.p.parse().map_err(|_| refuse(StatusCode::BAD_REQUEST, "bad path"))?;
    let mut headers = HeaderMap::new();
    for (name, value) in head.h {
        let lower = name.to_ascii_lowercase();
        if strip_inner(&lower) {
            continue;
        }
        if let (Ok(n), Ok(v)) = (HeaderName::from_bytes(lower.as_bytes()), HeaderValue::from_str(&value)) {
            headers.append(n, v);
        }
    }
    for name in ["host", "x-forwarded-for", "x-forwarded-host", "x-forwarded-proto", "x-castle-place"] {
        if let Some(v) = outer.headers.get(name) {
            headers.insert(HeaderName::from_static(name), v.clone());
        }
    }
    // A browser's door cookie rides outside (the web app cannot read it): only that one.
    if let Some(own) = super::session_cookie(&outer.headers) {
        if let Ok(v) = HeaderValue::from_str(&format!("{}={own}", super::COOKIE)) {
            headers.insert(header::COOKIE, v);
        }
    }
    let body = if last {
        Body::empty()
    } else {
        let stream = futures_util::stream::unfold(Some((rest, opener)), |state| async move {
            let (mut rest, mut opener) = state?;
            match next_record(&mut rest, &mut opener).await {
                Ok(Some((data, true))) => Some((Ok::<_, std::io::Error>(Bytes::from(data)), None)),
                Ok(Some((data, false))) => Some((Ok(Bytes::from(data)), Some((rest, opener)))),
                // Ended with no last record: cut short, never taken as whole.
                Ok(None) => Some((Err(std::io::Error::new(std::io::ErrorKind::UnexpectedEof, "the sealed body was cut short")), None)),
                Err(why) => Some((Err(std::io::Error::new(std::io::ErrorKind::InvalidData, why)), None)),
            }
        });
        Body::from_stream(stream)
    };
    let mut req = Request::builder().method(method).uri(uri).body(body).map_err(|_| refuse(StatusCode::BAD_REQUEST, "bad request"))?;
    *req.headers_mut() = headers;
    if let Some(v) = outer.extensions.get::<EdgeVisitor>() {
        req.extensions_mut().insert(v.clone());
    }
    if let Some(c) = outer.extensions.get::<ConnectInfo<std::net::SocketAddr>>() {
        req.extensions_mut().insert(*c);
    }
    req.extensions_mut().insert(Sealed { device });
    Ok(req)
}

/// Runs the request inside through the door's own routes, with the door's limits.
async fn dispatch(st: &Shared, door: &Arc<super::Door>, req: Request) -> Response {
    let wants_live = req.headers().get(header::ACCEPT).and_then(|v| v.to_str().ok()).is_some_and(|v| v.to_ascii_lowercase().contains("text/event-stream"));
    if door.config.uplink && wants_live {
        // As castle.dogs.red says it for self-hosted castles: a held-open answer would keep the
        // castle's Durable Object awake (notes/self-host.md, "Live updates").
        let mut res = (StatusCode::CONFLICT, axum::Json(serde_json::json!({ "error": "Live updates are off on self-hosted castles: ask again in a while.", "live": false }))).into_response();
        res.headers_mut().insert("x-castle-live", HeaderValue::from_static("off"));
        return res;
    }
    let from = req.extensions().get::<EdgeVisitor>().map(|v| v.0.clone()).unwrap_or_default();
    let streamed = match super::admit(st, door, &req, &from) {
        Ok(streamed) => streamed,
        Err(res) => return res,
    };
    // Recorded in the access log as a plain door call is (devices::audit).
    let router = door.seal.inner.get_or_init(|| super::routes(st.clone()).layer(axum::middleware::from_fn_with_state(st.clone(), super::devices::audit))).clone();
    let call = router.oneshot(req);
    let mut res = if streamed {
        call.await.unwrap_or_else(|e| match e {})
    } else {
        match tokio::time::timeout(super::CALL_TIMEOUT, call).await {
            Ok(res) => res.unwrap_or_else(|e| match e {}),
            Err(_) => super::refuse(StatusCode::GATEWAY_TIMEOUT, "the box took too long"),
        }
    };
    // This box asks devices for their own proof (device-key.js reads it on a 401).
    res.headers_mut().insert(super::devices::DEVICES_HEADER, HeaderValue::from_static("1"));
    res
}

/// The answer inside: `[VERSION]`, the head record `{ s, h }`, the body in records, a last one.
fn sealed_response(mut sealer: Sealer, res: Response) -> Response {
    let (parts, body) = res.into_parts();
    let h: Vec<(String, String)> = parts
        .headers
        .iter()
        .filter(|(n, _)| !HOP.contains(&n.as_str()))
        .filter_map(|(n, v)| Some((n.as_str().to_string(), v.to_str().ok()?.to_string())))
        .collect();
    let head = serde_json::to_vec(&serde_json::json!({ "s": parts.status.as_u16(), "h": h })).unwrap_or_default();
    let mut first = vec![VERSION];
    let no_body = parts.status == StatusCode::NO_CONTENT || parts.status == StatusCode::NOT_MODIFIED;
    first.extend(sealer.records(&head, no_body));
    let stream = if no_body {
        futures_util::stream::once(async move { Ok::<_, std::io::Error>(Bytes::from(first)) }).boxed()
    } else {
        let data = body.into_data_stream();
        let rest = futures_util::stream::unfold(Some((data, sealer)), |state| async move {
            let (mut data, mut sealer) = state?;
            match data.next().await {
                Some(Ok(bytes)) if bytes.is_empty() => Some((Ok(Bytes::new()), Some((data, sealer)))),
                Some(Ok(bytes)) => {
                    let out = sealer.records(&bytes, false);
                    Some((Ok(Bytes::from(out)), Some((data, sealer))))
                }
                Some(Err(e)) => Some((Err(std::io::Error::other(e.to_string())), None)),
                None => Some((Ok(Bytes::from(sealer.record(&[], true))), None)),
            }
        });
        futures_util::stream::once(async move { Ok::<_, std::io::Error>(Bytes::from(first)) }).chain(rest).boxed()
    };
    let mut out = Response::new(Body::from_stream(stream));
    out.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    out.headers_mut().insert(header::CACHE_CONTROL, HeaderValue::from_static("no-store"));
    out
}

#[cfg(test)]
#[path = "seal_tests.rs"]
mod tests;

//! Lock's four gates (lock.rs): the crypto and its edges, nothing readable on disk, who and
//! for how long, and coming back with the recovery key alone. Everything here is made up, in
//! a scratch folder that is removed afterwards.

use std::cell::Cell;

use super::*;

const PASS: &str = "a synthetic passphrase, 7 words";
const PASS_2: &str = "another synthetic passphrase";
const A: &str = "session-a";
const B: &str = "session-b";

thread_local!(static WIPED: Cell<usize> = const { Cell::new(0) });

/// Called by every key as it is dropped, after it was wiped.
pub(super) fn key_wiped(left: &[u8]) {
    assert!(left.iter().all(|b| *b == 0), "a key was dropped with something left of it");
    let _ = WIPED.try_with(|n| n.set(n.get() + 1));
}

/// A vault in the system's temporary folder, removed when the test is done.
struct Vault(PathBuf);

impl Vault {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("castled-lock-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn dir(&self) -> PathBuf {
        self.0.join(".castle").join("lock")
    }

    fn file(&self, name: &str) -> PathBuf {
        self.dir().join(name)
    }

    fn blob(&self, id: &str) -> PathBuf {
        self.dir().join("blobs").join(format!("{id}.blob"))
    }

    /// Everything under Lock's folder: each path as text, and its bytes (none for a folder).
    fn everything(&self) -> Vec<(String, Vec<u8>)> {
        fn walk(dir: &Path, out: &mut Vec<(String, Vec<u8>)>) {
            for entry in std::fs::read_dir(dir).unwrap() {
                let path = entry.unwrap().path();
                let text = path.to_string_lossy().into_owned();
                if path.is_dir() {
                    out.push((text, Vec::new()));
                    walk(&path, out);
                } else {
                    out.push((text, std::fs::read(&path).unwrap()));
                }
            }
        }
        let mut out = Vec::new();
        walk(&self.dir(), &mut out);
        out
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

/// The real settings with an Argon2id that takes no time.
fn quick() -> Settings {
    Settings { cost: Cost { m_cost: 64, t_cost: 1, p_cost: 1 }, ..Settings::default() }
}

/// Set up and shut, with the recovery key as it was shown.
fn set_up(vault: &Vault, set: Settings) -> (Lock, String) {
    let lock = Lock::open_with(&vault.0, set);
    let pending = lock.begin_setup(OWNER, A, PASS).unwrap();
    let recovery = pending.recovery_key.clone();
    lock.confirm_setup(OWNER, A, &pending.pending_id, &recovery).unwrap();
    (lock, recovery)
}

/// Set up, and open for session A.
fn opened(vault: &Vault) -> Lock {
    let (lock, _) = set_up(vault, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    lock
}

/// Bytes with no pattern to them, the same every time.
fn synthetic(size: usize, seed: u64) -> Vec<u8> {
    let mut state = seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1;
    (0..size)
        .map(|_| {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 24) as u8
        })
        .collect()
}

fn sha(bytes: &[u8]) -> String {
    to_hex(&Sha256::digest(bytes))
}

fn flip(path: &Path, at: usize) {
    let mut bytes = std::fs::read(path).unwrap();
    bytes[at] ^= 1;
    std::fs::write(path, bytes).unwrap();
}

fn read(lock: &Lock, path: &str) -> Result<Vec<u8>> {
    lock.read_file_range(OWNER, A, path, 0, u64::MAX)
}

const BROKEN: Result<Vec<u8>> = Err(LockError::Damaged(FILE_DAMAGED));

// ---------------------------------------------------------------------------------------
// Gate 1: the crypto, the edges of its chunks, and what happens to anything changed
// ---------------------------------------------------------------------------------------

const SIZES: [usize; 6] = [0, 1, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 777];

#[test]
fn gate1_every_size_comes_back_whole_and_from_any_range() {
    let vault = Vault::new();
    let lock = opened(&vault);
    for size in SIZES {
        let (name, plain) = (format!("f{size}"), synthetic(size, size as u64 + 1));
        let kept = lock.put_file(OWNER, A, &name, &plain[..], "application/pdf").unwrap();
        assert_eq!((kept.size, &kept.sha256), (size as u64, &sha(&plain)), "size {size}");
        assert_eq!(std::fs::metadata(vault.blob(&kept.entry_id)).unwrap().len(), (16 + size + 16 * size.div_ceil(CHUNK).max(1)) as u64);
        assert_eq!(read(&lock, &name).unwrap(), plain, "size {size}");

        // Inside a chunk, across one edge and across several, at the ends, and past the end.
        let edges = [0, 1, 500, CHUNK - 1, CHUNK, CHUNK + 1, 2 * CHUNK - 3, 2 * CHUNK + 9, 3 * CHUNK, size / 2, size.saturating_sub(1), size];
        for start in edges.into_iter().filter(|s| *s <= size) {
            for end in edges.into_iter().filter(|e| *e >= start) {
                let part = lock.read_file_range(OWNER, A, &name, start as u64, end as u64).unwrap();
                assert_eq!(part, plain[start..end.min(size)], "size {size}, {start}..{end}");
            }
        }
        assert_eq!(lock.read_file_range(OWNER, A, &name, size as u64, size as u64 + 10).unwrap(), b"");
        assert_eq!(lock.read_file_range(OWNER, A, &name, size as u64 + 1, size as u64 + 10), Err(LockError::Range));
        assert_eq!(lock.read_file_range(OWNER, A, &name, 1, 0), Err(LockError::Range));
        // Handed on a chunk at a time, never the whole file at once.
        let (mut all, mut longest) = (Vec::new(), 0);
        lock.read_file_to(OWNER, A, &name, 0, u64::MAX, &mut |part| {
            longest = longest.max(part.len());
            all.extend_from_slice(part);
            Ok(())
        })
        .unwrap();
        assert!(all == plain && longest <= CHUNK);
    }
    let report = lock.verify_all(OWNER, A).unwrap();
    assert_eq!(report, Verified { files: 6, bytes: SIZES.iter().sum::<usize>() as u64, damaged: vec![], strays: 0 });
}

/// A range opens only the chunks it covers: damage elsewhere in the file is not met.
#[test]
fn gate1_a_range_reads_only_its_own_chunks() {
    let vault = Vault::new();
    let lock = opened(&vault);
    let plain = synthetic(3 * CHUNK + 777, 5);
    let id = lock.put_file(OWNER, A, "film", &plain[..], "video/mp4").unwrap().entry_id;
    flip(&vault.blob(&id), 16 + 2 * (CHUNK + 16) + 100); // in the third chunk
    let (c, end) = (CHUNK as u64, plain.len() as u64);
    assert_eq!(lock.read_file_range(OWNER, A, "film", 10, 2 * c).unwrap(), plain[10..2 * CHUNK]);
    assert_eq!(lock.read_file_range(OWNER, A, "film", 3 * c, end).unwrap(), plain[3 * CHUNK..]);
    assert_eq!(lock.read_file_range(OWNER, A, "film", 2 * c - 1, 2 * c + 1), BROKEN);
    assert_eq!(read(&lock, "film"), BROKEN);
}

#[test]
fn gate1_one_changed_bit_in_the_manifest_opens_nothing() {
    let vault = Vault::new();
    let lock = opened(&vault);
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();
    let path = vault.file("manifest.cstl");
    let good = std::fs::read(&path).unwrap();
    assert_eq!((good.len() - 24 - 16) % 4096, 0, "padded to 4 KiB");
    // In the nonce, the length, the names, the padding and the tag.
    for at in [0, 24, 60, good.len() - 200, good.len() - 1] {
        flip(&path, at);
        assert_eq!(lock.list(OWNER, A, ""), Err(LockError::Damaged(MANIFEST_DAMAGED)), "byte {at}");
        assert!(lock.mkdir(OWNER, A, "new").is_err(), "and nothing is written over it");
        std::fs::write(&path, &good).unwrap();
    }
    std::fs::write(&path, &good[..good.len() - 4096]).unwrap();
    assert!(lock.list(OWNER, A, "").is_err(), "cut short");
    // One that is gone is not an empty one.
    std::fs::remove_file(&path).unwrap();
    assert!(lock.list(OWNER, A, "").is_err() && lock.mkdir(OWNER, A, "new").is_err() && !path.exists());
    std::fs::write(&path, &good).unwrap();
    assert_eq!(lock.list(OWNER, A, "").unwrap().len(), 1);
}

#[test]
fn gate1_a_changed_a_cut_and_a_moved_chunk_do_not_open() {
    let vault = Vault::new();
    let lock = opened(&vault);
    let plain = synthetic(2 * CHUNK + 50, 9);
    let id = lock.put_file(OWNER, A, "a", &plain[..], "").unwrap().entry_id;
    let path = vault.blob(&id);
    let good = std::fs::read(&path).unwrap();
    let sealed = CHUNK + 16;
    let refused = |bytes: &[u8], what: &str| {
        std::fs::write(&path, bytes).unwrap();
        assert_eq!(read(&lock, "a"), BROKEN, "{what}");
        let report = lock.verify_all(OWNER, A).unwrap();
        assert_eq!((report.files, report.damaged), (0, vec!["a".to_string()]), "{what}");
    };

    // One bit: in the nonce, in a chunk, in a tag, in the last chunk, in the last tag.
    for at in [3, 16, 16 + CHUNK + 2, 16 + 2 * sealed + 7, good.len() - 1] {
        let mut changed = good.clone();
        changed[at] ^= 1;
        refused(&changed, &format!("bit at {at}"));
    }
    refused(&good[..good.len() - 1], "a byte off the end");
    refused(&good[..16 + 2 * sealed], "the last chunk gone");
    refused(&[&good[..], b"x"].concat(), "a byte more");
    refused(b"", "emptied");
    let moved = [&good[..16], &good[16 + sealed..16 + 2 * sealed], &good[16..16 + sealed], &good[16 + 2 * sealed..]].concat();
    refused(&moved, "two chunks in each other's place");

    // The tags catch a cut by themselves, not only the length in the manifest: asked for as
    // the two-chunk file it was cut to, the chunk at the end is not marked the last.
    std::fs::write(&path, &good[..16 + 2 * sealed]).unwrap();
    let pass = lock.enter(OWNER, A).unwrap();
    let whole = 2 * CHUNK as u64;
    assert_eq!(lock.read_blob(&pass, &id, whole, 0, whole, &mut |_| Ok(())), Err(LockError::Damaged(FILE_DAMAGED)));

    std::fs::remove_file(&path).unwrap();
    assert_eq!(read(&lock, "a"), BROKEN, "gone");
    std::fs::write(&path, &good).unwrap();
    assert_eq!(read(&lock, "a").unwrap(), plain, "and back as it was");
}

#[test]
fn gate1_two_blobs_swapped_do_not_open_in_each_others_place() {
    let vault = Vault::new();
    let lock = opened(&vault);
    let one = lock.put_file(OWNER, A, "one", &synthetic(5000, 1)[..], "").unwrap().entry_id;
    let two = lock.put_file(OWNER, A, "two", &synthetic(5000, 2)[..], "").unwrap().entry_id;
    let (a, b) = (std::fs::read(vault.blob(&one)).unwrap(), std::fs::read(vault.blob(&two)).unwrap());
    std::fs::write(vault.blob(&one), &b).unwrap();
    std::fs::write(vault.blob(&two), &a).unwrap();
    assert_eq!((read(&lock, "one"), read(&lock, "two")), (BROKEN, BROKEN));
    assert_eq!(lock.verify_all(OWNER, A).unwrap().damaged, ["one", "two"]);

    // The id in the associated data says so by itself, even under the right key.
    let key = lock.with_master(&lock.enter(OWNER, A).unwrap(), |m| file_key(m, &one)).unwrap();
    let nonce = chunk_nonce(a[..16].try_into().unwrap(), 0);
    let mut chunk = a[16..].to_vec();
    assert!(Cipher::new(&key).0.decrypt_in_place(&nonce, &chunk_aad(&two, true), &mut chunk).is_err());
    let mut chunk = a[16..].to_vec();
    assert!(Cipher::new(&key).0.decrypt_in_place(&nonce, &chunk_aad(&one, true), &mut chunk).is_ok());
}

/// The format, worked out again here from its description alone: a change to lock.rs that
/// would leave files already on someone's drive unreadable fails this.
#[test]
fn gate1_the_format_is_the_one_written_down() {
    fn hkdf_of(key: &[u8], info: &[u8]) -> [u8; 32] {
        let mut out = [0u8; 32];
        hkdf::Salt::new(hkdf::HKDF_SHA256, b"").extract(key).expand(&[info], hkdf::HKDF_SHA256).unwrap().fill(&mut out).unwrap();
        out
    }
    fn open_with(key: &[u8; 32], nonce: [u8; 24], aad: &[u8], sealed: &[u8]) -> Vec<u8> {
        let mut out = sealed.to_vec();
        XChaCha20Poly1305::new(key.into()).decrypt_in_place(&nonce.into(), aad, &mut out).unwrap();
        out
    }
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    let plain = synthetic(CHUNK + 5, 3);
    let id = lock.put_file(OWNER, A, "a", &plain[..], "image/png").unwrap().entry_id;
    let hex = |text: &str| from_hex(text).unwrap().0.clone();

    let header: serde_json::Value = serde_json::from_slice(&std::fs::read(vault.file("header.json")).unwrap()).unwrap();
    let field = |name: &str| hex(header[name].as_str().unwrap());
    let cost = |name: &str| header[name].as_u64().unwrap() as u32;
    assert_eq!((header["version"].as_u64(), header["kdf"].as_str(), field("salt").len()), (Some(2), Some("argon2id"), 16));
    let device = hex(std::fs::read_to_string(vault.0.join(".castle/lock.key")).unwrap().trim());
    assert_eq!(device.len(), 32);

    let mut by_pass = [0u8; 32];
    let params = argon2::Params::new(cost("m_cost"), cost("t_cost"), cost("p_cost"), Some(32)).unwrap();
    argon2::Argon2::new_with_secret(&device, argon2::Algorithm::Argon2id, argon2::Version::V0x13, params).unwrap().hash_password_into(PASS.as_bytes(), &field("salt"), &mut by_pass).unwrap();
    let sealed = field("master_by_passphrase");
    let master = open_with(&by_pass, sealed[..24].try_into().unwrap(), b"castle-lock-v1:wrap:pass", &sealed[24..]);

    let sealed = field("master_by_recovery");
    let by_recovery = hkdf_of(&hex(&recovery.replace('-', "")), b"castle-lock-v1:kek:recovery");
    assert_eq!(open_with(&by_recovery, sealed[..24].try_into().unwrap(), b"castle-lock-v1:wrap:recovery", &sealed[24..]), master);

    let sealed = std::fs::read(vault.file("manifest.cstl")).unwrap();
    let list = open_with(&hkdf_of(&master, b"castle-lock-v1:manifest"), sealed[..24].try_into().unwrap(), b"castle-lock-v1:manifest", &sealed[24..]);
    let long = u64::from_le_bytes(list[..8].try_into().unwrap()) as usize;
    assert!(list.len() == 4096 && list[8 + long..].iter().all(|b| *b == 0));
    let list: serde_json::Value = serde_json::from_slice(&list[8..8 + long]).unwrap();
    let entry = &list["root"]["files"]["a"];
    assert_eq!((entry["blob_id"].as_str(), entry["size"].as_u64(), entry["mime"].as_str()), (Some(id.as_str()), Some(plain.len() as u64), Some("image/png")));

    let blob = std::fs::read(vault.blob(&id)).unwrap();
    let key = hkdf_of(&master, format!("castle-lock-v1:file:{id}").as_bytes());
    let mut back = Vec::new();
    for (n, chunk) in blob[16..].chunks(64 * 1024 + 16).enumerate() {
        let nonce: [u8; 24] = [&blob[..16], &(n as u64).to_le_bytes()].concat().try_into().unwrap();
        let aad = [format!("castle-lock-v1:chunk:{id}").as_bytes(), &[u8::from(n == 1)]].concat();
        back.extend(open_with(&key, nonce, &aad, chunk));
    }
    assert_eq!(back, plain);
}

/// What every real box uses: 64 MiB, three passes, one lane.
#[test]
fn gate1_a_real_set_up_costs_what_it_should() {
    let vault = Vault::new();
    let lock = Lock::open(&vault.0, None, &vault.0.join(".castle"));
    let pending = lock.begin_setup(OWNER, A, PASS).unwrap();
    lock.confirm_setup(OWNER, A, &pending.pending_id, &pending.recovery_key).unwrap();
    let header = lock.header().unwrap().unwrap();
    assert_eq!(header.cost, Cost { m_cost: 65536, t_cost: 3, p_cost: 1 });
    lock.unlock(OWNER, A, PASS).unwrap();
    // A header changed to ask for more than a computer has is refused before it is tried.
    let huge = Header { cost: Cost { m_cost: u32::MAX, t_cost: 3, p_cost: 1 }, ..header };
    lock.save_header(&huge).unwrap();
    assert_eq!(lock.unlock(OWNER, B, PASS), Err(LockError::Damaged(HEADER_DAMAGED)));
}

// ---------------------------------------------------------------------------------------
// Gate 2: nothing readable on the drive
// ---------------------------------------------------------------------------------------

/// A reader that does something once, part of the way through.
struct Midway<'a, F: FnMut()>(&'a [u8], usize, Option<F>);

impl<F: FnMut()> Read for Midway<'_, F> {
    fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
        if self.0.len() <= self.1
            && let Some(mut act) = self.2.take()
        {
            act();
        }
        self.0.read(out)
    }
}

#[test]
fn gate2_nothing_on_disk_can_be_read_while_open_or_shut_or_halfway_through() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    let master = lock.with_master(&lock.enter(OWNER, A).unwrap(), |m| m.bytes().to_vec()).unwrap();

    let text = "Dear synthetic notary, this will and testament is entirely made up. ".repeat(40).into_bytes();
    let picture = synthetic(CHUNK + 3000, 77);
    let film = synthetic(4 * CHUNK, 78);
    let names = ["Family papers", "Passports 2031", "grandma-passport.jpeg", "last-will.docx", "Holiday film.mkv", "renamed-film.matroska"];
    let types = ["image/jpeg", "application/vnd.synthetic-document", "video/x-matroska"];

    // As bytes: what must be nowhere in any file, whatever its case.
    let secret = from_hex(&recovery.replace('-', "")).unwrap().0.clone();
    let mut needles: Vec<Vec<u8>> = names.iter().chain(&types).chain(&[PASS]).map(|t| t.as_bytes().to_vec()).collect();
    for key in [&master, &secret] {
        needles.extend([key.clone(), key[..16].to_vec(), to_hex(key).into_bytes(), to_hex(&key[..8]).into_bytes()]);
    }
    needles.push(recovery.clone().into_bytes());
    needles.push(recovery.as_bytes()[..19].to_vec());
    let needles: Vec<Vec<u8>> = needles.into_iter().map(|n| n.to_ascii_lowercase()).collect();
    // Every run of 16 bytes there is in any of the files.
    let runs: HashSet<[u8; 16]> = [&text, &picture, &film].iter().flat_map(|c| c.windows(16).map(|w| w.try_into().unwrap())).collect();

    let check = |when: &str| {
        let all = vault.everything();
        assert!(all.len() >= 3, "{when}: there is something to look at");
        for (path, bytes) in &all {
            let inside = path.strip_prefix(&*vault.dir().to_string_lossy()).unwrap().replace('\\', "/");
            let file = inside.rsplit('/').next().unwrap();
            let is_blob = file.strip_suffix(".blob").is_some_and(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
            let is_tmp = file.strip_prefix(".tmp-").is_some_and(|id| id.len() == 16 && id.bytes().all(|b| b.is_ascii_hexdigit()));
            assert!(["/header.json", "/manifest.cstl", "/blobs"].contains(&&*inside) || (inside == format!("/blobs/{file}") && (is_blob || is_tmp)) || is_tmp, "{when}: {inside}");

            let lower = bytes.to_ascii_lowercase();
            for needle in &needles {
                // Lowering a random key could hide it, so keys are looked for as they are too.
                let there = lower.windows(needle.len()).any(|w| w == needle);
                assert!(!there, "{when}: {inside} holds {:?}", String::from_utf8_lossy(needle));
            }
            for key in [&master, &secret] {
                assert!(!bytes.windows(8).any(|w| key.windows(8).any(|k| k == w)), "{when}: {inside} holds part of a key");
            }
            assert!(!bytes.windows(16).any(|w| runs.contains(w)), "{when}: {inside} holds 16 bytes of a file");
        }
        let header = std::fs::read_to_string(vault.file("header.json")).unwrap().to_lowercase();
        for ending in [".jpeg", ".docx", ".mkv", "jpeg", "matroska", "folder"] {
            assert!(!header.contains(ending), "{when}: the header says {ending}");
        }
    };

    lock.mkdir(OWNER, A, "Family papers/Passports 2031").unwrap();
    lock.put_file(OWNER, A, "Family papers/Passports 2031/grandma-passport.jpeg", &picture[..], types[0]).unwrap();
    lock.put_file(OWNER, A, "Family papers/last-will.docx", &text[..], types[1]).unwrap();
    check("open");
    // With half of an upload on the drive, under its temporary name.
    let mut halfway = false;
    let reader = Midway(&film, CHUNK, Some(|| {
        assert!(vault.everything().iter().any(|(p, b)| p.contains(".tmp-") && b.len() > CHUNK));
        check("halfway through an upload");
        halfway = true;
    }));
    lock.put_file(OWNER, A, "Holiday film.mkv", reader, types[2]).unwrap();
    assert!(halfway);
    lock.rename(OWNER, A, "Holiday film.mkv", "Family papers/renamed-film.matroska").unwrap();
    assert_eq!(read(&lock, "Family papers/renamed-film.matroska").unwrap(), film);
    let _ = lock.unlock(OWNER, B, "a wrong synthetic passphrase");
    check("after a rename and a wrong passphrase");
    lock.lock_all();
    check("shut");
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(lock.delete(OWNER, A, "Family papers").unwrap(), 3);
    check("after deleting");
    assert!(!vault.everything().iter().any(|(p, _)| p.ends_with(".blob")), "and the contents went with the names");
    // The manifest's size says nothing about how long the names are.
    assert_eq!(std::fs::metadata(vault.file("manifest.cstl")).unwrap().len(), 4096 + 40);
}

// ---------------------------------------------------------------------------------------
// Gate 3: who, on which device, for how long
// ---------------------------------------------------------------------------------------

/// Every call there is, as `person` on `session`, with what each answered.
fn every_call(lock: &Lock, person: &str, session: &str) -> Vec<(&'static str, LockError)> {
    let mut out = Vec::new();
    let mut tried = |name, answer: Result<()>| out.push((name, answer.expect_err(name)));
    tried("list", lock.list(person, session, "").map(drop));
    tried("mkdir", lock.mkdir(person, session, "x"));
    tried("put_file", lock.put_file(person, session, "x", &b"x"[..], "").map(drop));
    tried("read_file_range", lock.read_file_range(person, session, "a", 0, 1).map(drop));
    tried("read_file_to", lock.read_file_to(person, session, "a", 0, 1, &mut |_| Ok(())));
    tried("rename", lock.rename(person, session, "a", "b"));
    tried("delete", lock.delete(person, session, "a").map(drop));
    tried("verify_all", lock.verify_all(person, session).map(drop));
    tried("issue_ticket", lock.issue_ticket(person, session, "a").map(drop));
    out
}

#[test]
fn gate3_nobody_but_the_owner_even_while_it_is_open() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();
    let before = vault.everything();
    // A member, an admin who is not the Owner, near misses, and the box token (no session);
    // on the very session that has Lock open too.
    for (person, session) in [("mom", A), ("mom", "session-m"), ("alex-admin", A), ("Owner", A), ("owner ", A), ("", A), (OWNER, "")] {
        for (call, answer) in every_call(&lock, person, session) {
            assert_eq!(answer, LockError::Forbidden, "{call} as {person:?} on {session:?}");
        }
        assert_eq!(lock.status(person, session), Err(LockError::Forbidden));
        assert_eq!(lock.unlock(person, session, PASS), Err(LockError::Forbidden));
        assert_eq!(lock.recover(person, session, &recovery, PASS_2), Err(LockError::Forbidden));
        assert!(matches!(lock.begin_setup(person, session, PASS), Err(LockError::Forbidden)));
        assert_eq!(lock.confirm_setup(person, session, "x", &recovery), Err(LockError::Forbidden));
    }
    assert!(vault.everything() == before, "and nothing on the drive changed");
    assert_eq!(read(&lock, "a").unwrap(), b"synthetic");
    assert!(is_owner("owner") && !is_owner("mom"));
}

#[test]
fn gate3_each_device_opens_it_for_itself() {
    let vault = Vault::new();
    let lock = opened(&vault);
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();
    for (call, answer) in every_call(&lock, OWNER, B) {
        assert_eq!(answer, LockError::Locked, "{call}");
    }
    let (a, b) = (lock.status(OWNER, A).unwrap(), lock.status(OWNER, B).unwrap());
    assert!(a.unlocked && a.holds == Some(Holds { files: 1, folders: 0, bytes: 9 }));
    // Shut, it says it is there and which recovery key is its own, and nothing of what is in it.
    assert_eq!(b, Status { set_up: true, unlocked: false, retry_after_secs: 0, pin_digits: 0, recovery_only: false, on_big_drive: false, recovery_fingerprint: a.recovery_fingerprint, idle_left_secs: None, longest_left_secs: None, holds: None, waiting: None, moving: None });

    lock.unlock(OWNER, B, PASS).unwrap();
    assert!(lock.lock_session(A) && !lock.lock_session(A));
    assert_eq!(read(&lock, "a"), Err(LockError::Locked));
    assert_eq!(lock.read_file_range(OWNER, B, "a", 0, 9).unwrap(), b"synthetic", "B's own stays open");
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(lock.keep_only(|session| session == B), 1, "A signed out some other way");
    assert_eq!((read(&lock, "a"), lock.lock_all()), (Err(LockError::Locked), 1));
    assert_eq!(lock.list(OWNER, B, ""), Err(LockError::Locked));
}

#[test]
fn gate3_wrong_passphrases_have_to_wait_and_a_restart_does_not_help() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault, quick());
    for n in 1..=4 {
        assert_eq!(lock.unlock(OWNER, A, "not the passphrase"), Err(LockError::WrongPassphrase));
        assert_eq!(lock.header().unwrap().unwrap().failed_tries, n);
    }
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(lock.header().unwrap().unwrap().failed_tries, 0, "the right one starts the count again");
    lock.lock_all();
    for _ in 0..5 {
        assert_eq!(lock.unlock(OWNER, A, "not the passphrase"), Err(LockError::WrongPassphrase));
    }
    let wait = |lock: &Lock, session| match lock.unlock(OWNER, session, PASS) {
        Err(LockError::Wait(left)) => left.as_secs_f64(),
        other => panic!("{other:?}"),
    };
    assert!((50.0..=61.0).contains(&wait(&lock, A)), "the right one waits too, a minute");
    assert!((50.0..=61.0).contains(&wait(&lock, B)), "on every device");
    assert!((50..=61).contains(&lock.status(OWNER, A).unwrap().retry_after_secs));
    drop(lock);
    let lock = Lock::open_with(&vault.0, quick());
    assert!(wait(&lock, A) > 50.0, "after a restart too");

    // Each wrong one after the wait doubles it, up to an hour.
    let wait_over = |lock: &Lock| {
        let mut header = lock.header().unwrap().unwrap();
        header.locked_until_unix = now_ms() / 1000 - 1;
        lock.memory().tries = Tries::default();
        lock.save_header(&header).unwrap();
    };
    for longest in [120.0, 240.0, 480.0, 960.0, 1920.0, 3600.0, 3600.0] {
        wait_over(&lock);
        assert_eq!(lock.unlock(OWNER, A, "not the passphrase"), Err(LockError::WrongPassphrase));
        let left = wait(&lock, A);
        assert!(left > longest - 20.0 && left <= longest + 1.0, "{left} of {longest}");
    }
    // The recovery key is not held up by them, and clears them.
    lock.recover(OWNER, A, &recovery, PASS_2).unwrap();
    lock.unlock(OWNER, A, PASS_2).unwrap();

    // A header put back to no tries does not clear what this run remembers.
    lock.lock_all();
    let clean = std::fs::read(vault.file("header.json")).unwrap();
    for _ in 0..5 {
        let _ = lock.unlock(OWNER, A, "not the passphrase");
    }
    std::fs::write(vault.file("header.json"), clean).unwrap();
    assert!(matches!(lock.unlock(OWNER, A, PASS_2), Err(LockError::Wait(_))));
}

#[test]
fn gate3_it_shuts_by_itself_wipes_the_key_and_ends_its_links() {
    let vault = Vault::new();
    let (lock, _) = set_up(&vault, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();
    drop(lock);

    let lock = Lock::open_with(&vault.0, Settings { idle: Duration::from_millis(50), ..quick() });
    lock.unlock(OWNER, A, PASS).unwrap();
    std::thread::sleep(Duration::from_millis(80));
    let before = WIPED.get();
    assert_eq!(lock.sweep_expired(), 0, "the timer alone shuts it");
    assert_eq!(WIPED.get(), before + 1, "and wipes the key");
    assert!(lock.memory().open.is_empty());
    for (call, answer) in every_call(&lock, OWNER, A) {
        assert_eq!(answer, LockError::Locked, "{call}");
    }
    drop(lock);

    // The real times, with the clock moved rather than waited for.
    let lock = Lock::open_with(&vault.0, quick());
    let ago = |secs| Moment { wall: SystemTime::now() - Duration::from_secs(secs), ..Moment::now() };
    let age = |used: u64, since: u64| {
        let mut memory = lock.memory();
        let open = memory.open.get_mut(A).unwrap();
        (open.used, open.since) = (ago(used), ago(since));
    };
    lock.unlock(OWNER, A, PASS).unwrap();
    age(9 * 60, 9 * 60);
    lock.status(OWNER, A).unwrap();
    assert!(lock.memory().open[A].used.age() > Duration::from_secs(8 * 60), "asking how it is does not keep it open");
    read(&lock, "a").unwrap();
    assert!(lock.memory().open[A].used.age() < Duration::from_secs(60), "using it does");
    age(10 * 60, 10 * 60);
    assert_eq!(read(&lock, "a"), Err(LockError::Locked), "ten minutes without use");
    lock.unlock(OWNER, A, PASS).unwrap();
    age(0, 59 * 60);
    read(&lock, "a").unwrap();
    age(0, 60 * 60);
    assert_eq!(read(&lock, "a"), Err(LockError::Locked), "an hour, however much it is used");

    // Links end with it, however it is shut.
    let locks: [(&str, &dyn Fn()); 5] = [
        ("lock_session", &|| assert!(lock.lock_session(A))),
        ("lock_all", &|| assert_eq!(lock.lock_all(), 1)),
        ("end_session", &|| lock.end_session(A)),
        ("signed out elsewhere", &|| assert_eq!(lock.keep_only(|_| false), 1)),
        ("time", &|| age(10 * 60, 10 * 60)),
    ];
    for (how, shut) in locks {
        lock.unlock(OWNER, A, PASS).unwrap();
        let ticket = lock.issue_ticket(OWNER, A, "a").unwrap();
        assert_eq!(ticket.expires_in_secs, 300);
        let link = lock.redeem_ticket(&ticket.ticket).unwrap();
        let mut got = Vec::new();
        let mut take = |part: &[u8]| {
            got.extend_from_slice(part);
            Ok(())
        };
        lock.read_opened(&link, 4, 9, &mut take).unwrap();
        assert_eq!(got, b"hetic");
        assert!((&*link.name, link.size, link.session()) == ("a", 9, A));

        let before = WIPED.get();
        shut();
        assert_eq!(read(&lock, "a"), Err(LockError::Locked), "{how}");
        assert!(WIPED.get() > before, "{how}: the key is wiped");
        assert!(lock.redeem_ticket(&ticket.ticket).is_err(), "{how}: the link is gone");
        assert_eq!(lock.read_opened(&link, 0, 9, &mut |_| Ok(())), Err(LockError::Locked), "{how}: one in use stops");
        assert!(lock.memory().open.is_empty() && lock.memory().tickets.is_empty(), "{how}");
        // Opening it again does not bring either back.
        lock.unlock(OWNER, A, PASS).unwrap();
        assert!(lock.redeem_ticket(&ticket.ticket).is_err() && lock.read_opened(&link, 0, 9, &mut |_| Ok(())).is_err(), "{how}");
    }

    // A link lasts five minutes, and not past its file.
    let ticket = lock.issue_ticket(OWNER, A, "a").unwrap().ticket;
    lock.memory().tickets.get_mut(&ticket).unwrap().made = ago(299);
    assert!(lock.redeem_ticket(&ticket).is_ok());
    lock.memory().tickets.get_mut(&ticket).unwrap().made = ago(300);
    assert!(lock.redeem_ticket(&ticket).is_err() && lock.redeem_ticket("").is_err());
    let ticket = lock.issue_ticket(OWNER, A, "a").unwrap().ticket;
    lock.delete(OWNER, A, "a").unwrap();
    assert!(lock.redeem_ticket(&ticket).is_err());

    // Stopping the box wipes it as well.
    let before = WIPED.get();
    drop(lock);
    assert_eq!(WIPED.get(), before + 1);
}

#[test]
fn gate3_shutting_it_stops_what_is_under_way() {
    let vault = Vault::new();
    let lock = opened(&vault);
    let film = synthetic(4 * CHUNK, 4);
    lock.put_file(OWNER, A, "film", &film[..], "").unwrap();

    // An upload: nothing of it stays.
    let before = vault.everything().len();
    let reader = Midway(&film, CHUNK, Some(|| assert!(lock.lock_session(A))));
    let on_after = Cell::new(false);
    let reader = reader.chain(Midway(b"more", 0, Some(|| on_after.set(true))));
    assert_eq!(lock.put_file(OWNER, A, "half", reader, ""), Err(LockError::Locked));
    assert!(!on_after.get(), "it stopped there, not once everything had been sent");
    assert_eq!(vault.everything().len(), before);

    // One that takes longer than the idle limit counts as use all the way through.
    lock.unlock(OWNER, A, PASS).unwrap();
    let nearly = || Moment { wall: SystemTime::now() - Duration::from_secs(9 * 60), ..Moment::now() };
    let since_use = || lock.memory().open[A].used.age();
    let early = Midway(&film, CHUNK, Some(|| lock.memory().open.get_mut(A).unwrap().used = nearly()));
    let late = Midway(b"more", 0, Some(|| assert!(since_use() < Duration::from_secs(60))));
    lock.put_file(OWNER, A, "long", early.chain(late), "").unwrap();

    // A download: no chunk after that.
    lock.unlock(OWNER, A, PASS).unwrap();
    let mut chunks = 0;
    let stopped = lock.read_file_to(OWNER, A, "film", 0, u64::MAX, &mut |_| {
        chunks += 1;
        lock.lock_session(A);
        Ok(())
    });
    assert_eq!((stopped, chunks), (Err(LockError::Locked), 1));

    // An unlock whose passphrase is still being worked out when the device signs out.
    let gate = lock.gate();
    std::thread::scope(|threads| {
        let unlock = threads.spawn(|| lock.unlock(OWNER, A, PASS));
        while lock.memory().unlocking.is_empty() {
            std::thread::yield_now();
        }
        lock.end_session(B); // another device's sign-out is not this one's
        assert_eq!(lock.memory().unlocking.len(), 1);
        lock.end_session(A);
        drop(gate);
        assert_eq!(unlock.join().unwrap(), Err(LockError::Locked));
    });
    assert!(lock.memory().open.is_empty() && lock.memory().unlocking.is_empty());
}

// ---------------------------------------------------------------------------------------
// Gate 4: the recovery key alone, and crashes
// ---------------------------------------------------------------------------------------

#[test]
fn gate4_set_up_needs_the_recovery_key_back_first() {
    let vault = Vault::new();
    let lock = Lock::open_with(&vault.0, quick());
    assert_eq!(lock.unlock(OWNER, A, PASS), Err(LockError::NotSetUp));
    assert!(!lock.status(OWNER, A).unwrap().set_up);
    assert!(matches!(lock.begin_setup(OWNER, A, "short"), Err(LockError::BadInput(_))));
    let first = lock.begin_setup(OWNER, A, PASS).unwrap();
    assert!(!vault.0.join(".castle").exists(), "nothing is on the drive yet");
    let groups: Vec<&str> = first.recovery_key.split('-').collect();
    assert!(groups.len() == 16 && groups.iter().all(|g| g.len() == 4 && g.bytes().all(|b| b"0123456789ABCDEF".contains(&b))));

    // Begun again: the first one's key is worth nothing.
    let second = lock.begin_setup(OWNER, A, PASS).unwrap();
    assert_ne!(first.recovery_key, second.recovery_key);
    let confirm = |id: &str, key: &str| lock.confirm_setup(OWNER, A, id, key);
    assert_eq!(confirm(&first.pending_id, &first.recovery_key), Err(LockError::SetupExpired));
    for wrong in [first.recovery_key.as_str(), "", "no", &second.recovery_key[1..], &format!("{}0", second.recovery_key)] {
        assert_eq!(confirm(&second.pending_id, wrong), Err(LockError::WrongRecoveryKey));
    }
    assert_eq!(lock.confirm_setup(OWNER, B, &second.pending_id, &second.recovery_key), Err(LockError::SetupExpired), "another device's");
    assert!(!vault.0.join(".castle").exists());

    let wiped = WIPED.get();
    let typed = format!(" {} ", second.recovery_key.to_lowercase().replace('-', " "));
    confirm(&second.pending_id, &typed).unwrap();
    assert!(WIPED.get() >= wiped + 2, "the copy kept and the one typed");
    assert!(lock.memory().pending.is_none());
    assert_eq!(confirm(&second.pending_id, &second.recovery_key), Err(LockError::SetupExpired), "once");
    assert!(matches!(lock.begin_setup(OWNER, A, PASS), Err(LockError::AlreadySetUp)));
    let status = lock.status(OWNER, A).unwrap();
    assert!(status.set_up && !status.unlocked && status.recovery_fingerprint.as_deref() == Some(&second.recovery_fingerprint));
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(lock.list(OWNER, A, "/").unwrap(), []);

    // One left too long is gone.
    let vault = Vault::new();
    let lock = Lock::open_with(&vault.0, Settings { pending: Duration::from_millis(20), ..quick() });
    let late = lock.begin_setup(OWNER, A, PASS).unwrap();
    std::thread::sleep(Duration::from_millis(40));
    assert_eq!(lock.confirm_setup(OWNER, A, &late.pending_id, &late.recovery_key), Err(LockError::SetupExpired));
}

#[test]
fn gate4_the_drill_everything_comes_back_with_the_recovery_key() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    lock.mkdir(OWNER, A, "Papers/House/2031").unwrap();
    let sizes = [0, 1, 900, CHUNK - 1, CHUNK, CHUNK + 1, 3 * CHUNK + 777, 12_345, 70_000, 2 * CHUNK];
    let places = ["Papers", "Papers/House", "Papers/House/2031"];
    let files: Vec<(String, String)> = sizes
        .iter()
        .enumerate()
        .map(|(n, size)| {
            let (path, plain) = (format!("{}/Synthetic nº {n}.pdf", places[n % 3]), synthetic(*size, 100 + n as u64));
            assert_eq!(lock.put_file(OWNER, A, &path, &plain[..], "application/pdf").unwrap().sha256, sha(&plain));
            (path, sha(&plain))
        })
        .collect();

    // The box is started again, and the passphrase is forgotten.
    drop(lock);
    let lock = Lock::open_with(&vault.0, quick());
    for _ in 0..6 {
        assert!(lock.unlock(OWNER, A, "was it this one?").is_err());
    }
    let header = std::fs::read(vault.file("header.json")).unwrap();
    let mut close = recovery.clone().into_bytes();
    close[0] = if close[0] == b'0' { b'1' } else { b'0' };
    let close = String::from_utf8(close).unwrap();
    let other = show_recovery(&ZeroizingKey::random().unwrap());
    for wrong in [close.as_str(), &other, "", "0000", PASS] {
        assert_eq!(lock.recover(OWNER, A, wrong, PASS_2), Err(LockError::WrongRecoveryKey));
        assert!(std::fs::read(vault.file("header.json")).unwrap() == header, "a wrong key changes nothing at all");
    }
    assert!(matches!(lock.recover(OWNER, A, &recovery, "short"), Err(LockError::BadInput(_))));
    assert!(std::fs::read(vault.file("header.json")).unwrap() == header);

    lock.recover(OWNER, A, &recovery, PASS_2).unwrap();
    let new: Header = serde_json::from_slice(&std::fs::read(vault.file("header.json")).unwrap()).unwrap();
    let old: Header = serde_json::from_slice(&header).unwrap();
    assert!(new.salt != old.salt && new.master_by_passphrase != old.master_by_passphrase && new.master_by_recovery == old.master_by_recovery);
    assert_eq!((old.failed_tries, new.failed_tries, new.locked_until_unix), (5, 0, 0), "the sixth try was not looked at");
    assert_eq!(read(&lock, &files[0].0), Err(LockError::Locked), "it opens with the new passphrase, not by itself");
    assert_eq!(lock.unlock(OWNER, A, PASS), Err(LockError::WrongPassphrase), "the old one is nothing now");
    lock.unlock(OWNER, A, PASS_2).unwrap();
    for (path, digest) in &files {
        assert_eq!(&sha(&read(&lock, path).unwrap()), digest, "{path}");
    }
    let holds = Holds { files: 10, folders: 3, bytes: sizes.iter().sum::<usize>() as u64 };
    assert_eq!(lock.status(OWNER, A).unwrap().holds, Some(holds));
    let report = lock.verify_all(OWNER, A).unwrap();
    assert!(report.files == 10 && report.damaged.is_empty() && report.strays == 0);

    // Recovering shuts every device that was open.
    lock.unlock(OWNER, B, PASS_2).unwrap();
    lock.recover(OWNER, B, &recovery, PASS).unwrap();
    assert!(lock.list(OWNER, A, "") == Err(LockError::Locked) && lock.list(OWNER, B, "") == Err(LockError::Locked));
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(&sha(&read(&lock, &files[6].0).unwrap()), &files[6].1);
}

#[test]
fn gate4_what_a_crash_leaves_is_harmless() {
    let vault = Vault::new();
    let lock = opened(&vault);
    lock.mkdir(OWNER, A, "Papers").unwrap();
    lock.put_file(OWNER, A, "Papers/a", &b"synthetic"[..], "").unwrap();
    let good = std::fs::read(vault.file("manifest.cstl")).unwrap();
    // Stopped while writing a manifest, a header and a blob, and after a blob was in place
    // but before the manifest named it.
    for (name, bytes) in [(".tmp-0011223344556677", &good[..100]), (".tmp-8899aabbccddeeff", &b"{\"version\""[..]), ("blobs/.tmp-0123456789abcdef", &b"half"[..])] {
        std::fs::write(vault.file(name), bytes).unwrap();
    }
    std::fs::write(vault.blob(&"ab".repeat(16)), b"no name leads here").unwrap();
    // This run goes on as if they were not there.
    assert_eq!(read(&lock, "Papers/a").unwrap(), b"synthetic");
    drop(lock);

    let lock = Lock::open_with(&vault.0, quick());
    assert!(std::fs::read(vault.file("manifest.cstl")).unwrap() == good, "the manifest is as it was");
    assert!(!vault.everything().iter().any(|(p, _)| p.contains(".tmp-")), "the halves are cleared away");
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(read(&lock, "Papers/a").unwrap(), b"synthetic");
    let report = lock.verify_all(OWNER, A).unwrap();
    assert_eq!((report.files, report.damaged.len(), report.strays), (1, 0, 1), "the stray is counted, never removed");

    // An upload that breaks off keeps nothing.
    struct Breaks(usize);
    impl Read for Breaks {
        fn read(&mut self, out: &mut [u8]) -> io::Result<usize> {
            if self.0 == 0 {
                return Err(io::ErrorKind::ConnectionReset.into());
            }
            self.0 -= 1;
            out.fill(7);
            Ok(out.len())
        }
    }
    let before = vault.everything().len();
    assert_eq!(lock.put_file(OWNER, A, "b", Breaks(3), ""), Err(LockError::BadInput(BROKE_OFF)));
    assert_eq!((vault.everything().len(), lock.list(OWNER, A, "").unwrap().len()), (before, 1));

    // A change that cannot be written leaves the old list, and the upload's blob goes.
    let path = vault.file("manifest.cstl");
    let aside = vault.file("aside");
    let reader = Midway(b"synthetic", 9, Some(|| {
        std::fs::rename(&path, &aside).unwrap();
        std::fs::create_dir(&path).unwrap(); // a folder in its place: no file can be put there
        std::fs::write(path.join("x"), b"").unwrap();
    }));
    assert!(lock.put_file(OWNER, A, "c", reader, "").is_err());
    std::fs::remove_dir_all(&path).unwrap();
    std::fs::rename(&aside, &path).unwrap();
    assert_eq!((vault.everything().len(), lock.list(OWNER, A, "").unwrap().len()), (before, 1));

    // Without its header, what is there is not taken for a Lock never set up.
    drop(lock);
    let header = std::fs::read(vault.file("header.json")).unwrap();
    std::fs::remove_file(vault.file("header.json")).unwrap();
    let lock = Lock::open_with(&vault.0, quick());
    assert!(matches!(lock.begin_setup(OWNER, A, PASS), Err(LockError::Damaged(_))));
    assert_eq!(lock.unlock(OWNER, A, PASS), Err(LockError::Damaged(HEADER_MISSING)));
    std::fs::write(vault.file("header.json"), header).unwrap();
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(read(&lock, "Papers/a").unwrap(), b"synthetic");
}

/// The replace itself, over and over with readers looking: each sees a whole file.
#[test]
fn gate4_a_file_is_replaced_whole_or_not_at_all() {
    let vault = Vault::new();
    let path = vault.0.join("kept");
    write_atomic(&path, &[0u8; 9000]).unwrap();
    let done = std::sync::atomic::AtomicBool::new(false);
    std::thread::scope(|threads| {
        for _ in 0..2 {
            threads.spawn(|| {
                while !done.load(std::sync::atomic::Ordering::Relaxed) {
                    let seen = read_whole(&path, 10_000).unwrap().expect("there is always one");
                    assert!(seen.len() == 9000 && seen.iter().all(|b| *b == seen[0]));
                }
            });
        }
        let written: Vec<Result<()>> = (1..=60u8).map(|n| write_atomic(&path, &[n; 9000])).collect();
        done.store(true, std::sync::atomic::Ordering::Relaxed);
        assert!(written.iter().all(|w| w.is_ok()), "{written:?}");
    });
    assert_eq!(std::fs::read(&path).unwrap(), [60u8; 9000]);
    assert_eq!(std::fs::read_dir(&vault.0).unwrap().count(), 1, "nothing is left beside it");
}

// ---------------------------------------------------------------------------------------
// Folders, names and calls
// ---------------------------------------------------------------------------------------

#[test]
fn folders_and_names_work_as_they_should() {
    let vault = Vault::new();
    let lock = opened(&vault);
    lock.mkdir(OWNER, A, "a/b/c").unwrap();
    lock.put_file(OWNER, A, "/a/b/One", &b"1"[..], "text/plain").unwrap();
    lock.put_file(OWNER, A, "a/b/one", &b"2"[..], "bad\ntype").unwrap();
    let names = |path: &str| lock.list(OWNER, A, path).map(|items| items.iter().map(|i| format!("{} {}", i.kind, i.path)).collect::<Vec<_>>());
    assert_eq!(names("a/b").unwrap(), ["folder a/b/c", "file a/b/One", "file a/b/one"]);
    let items = lock.list(OWNER, A, "a/b/").unwrap();
    assert_eq!((&*items[1].mime, items[1].size, &*items[2].mime), ("text/plain", 1, ANY_MIME));

    // Nothing is ever written over.
    assert_eq!(lock.mkdir(OWNER, A, "a/b"), Err(LockError::Exists));
    assert_eq!(lock.mkdir(OWNER, A, "a/b/one/deeper"), Err(LockError::Exists));
    assert_eq!(lock.put_file(OWNER, A, "a/b/one", &b"3"[..], ""), Err(LockError::Exists));
    assert_eq!(lock.put_file(OWNER, A, "a/b/c", &b"3"[..], ""), Err(LockError::Exists));
    assert_eq!(lock.rename(OWNER, A, "a/b/One", "a/b/one"), Err(LockError::Exists));
    assert_eq!(read(&lock, "a/b/one").unwrap(), b"2");

    assert_eq!(lock.put_file(OWNER, A, "nowhere/x", &b"3"[..], ""), Err(LockError::NotFound));
    assert_eq!(lock.rename(OWNER, A, "gone", "x"), Err(LockError::NotFound));
    assert_eq!(lock.rename(OWNER, A, "a/b/one", "nowhere/x"), Err(LockError::NotFound));
    assert_eq!(lock.delete(OWNER, A, "gone"), Err(LockError::NotFound));
    assert_eq!((names("a/b/one"), read(&lock, "a/b")), (Err(LockError::NotFound), Err(LockError::NotFound)));
    assert!(matches!(lock.rename(OWNER, A, "a", "a/b/a"), Err(LockError::BadInput(_))));
    let deep = vec!["d"; MAX_DEPTH + 1].join("/");
    let long = "n".repeat(256);
    for bad in ["", "/", "a//b", "../x", "a/..", "./a", "a\\b", "a\0b", "a\nb", &deep, &long] {
        assert!(matches!(lock.mkdir(OWNER, A, bad), Err(LockError::BadInput(_))), "{bad:?}");
        assert!(matches!(lock.delete(OWNER, A, bad), Err(LockError::BadInput(_))), "{bad:?}");
    }

    lock.rename(OWNER, A, "a/b", "Moved").unwrap();
    assert_eq!(names("").unwrap(), ["folder Moved", "folder a"]);
    assert_eq!((names("a").unwrap().len(), read(&lock, "Moved/One").unwrap()), (0, b"1".to_vec()));
    // As deep as it goes, with a file at the bottom, it still opens, and goes no deeper.
    let deep = vec!["d"; MAX_DEPTH - 1].join("/");
    lock.mkdir(OWNER, A, &deep).unwrap();
    lock.put_file(OWNER, A, &format!("{deep}/x"), &b"deep"[..], "").unwrap();
    assert_eq!(read(&lock, &format!("{deep}/x")).unwrap(), b"deep");
    assert!(matches!(lock.rename(OWNER, A, "d", "a/d"), Err(LockError::BadInput(_))));
    assert_eq!((lock.delete(OWNER, A, "d").unwrap(), lock.delete(OWNER, A, "Moved/one").unwrap()), (1, 1));
    assert_eq!(vault.everything().iter().filter(|(p, _)| p.ends_with(".blob")).count(), 1);
}

#[test]
fn many_at_once_lose_nothing() {
    let vault = Vault::new();
    let lock = opened(&vault);
    std::thread::scope(|threads| {
        for n in 0..6u64 {
            let lock = &lock;
            threads.spawn(move || {
                for m in 0..4u64 {
                    let (path, plain) = (format!("{n}-{m}"), synthetic(3000 + m as usize, n * 10 + m));
                    lock.put_file(OWNER, A, &path, &plain[..], "").unwrap();
                    assert_eq!(read(lock, &path).unwrap(), plain);
                    if m == 3 {
                        lock.delete(OWNER, A, &format!("{n}-0")).unwrap();
                    }
                }
            });
        }
    });
    let report = lock.verify_all(OWNER, A).unwrap();
    assert!(report.files == 18 && report.damaged.is_empty() && report.strays == 0, "{report:?}");
}

#[test]
fn lock_paths_are_known_wherever_they_are_written() {
    for yes in ["/lock", "/lock/", "/lock/list", "/lock/open/0123", "/lock?x=1", "/api/v1/lock", "/api/v1/lock/unlock", "/dogs/api/v1/lock/open/0123", "/srv/vault/.castle/lock", "/srv/vault/.castle/lock/blobs/x.blob", r"C:\vault\.castle\lock\header.json", ".castle/lock", "/LOCK/list"] {
        assert!(is_lock_path(yes), "{yes}");
    }
    for no in ["", "/", "lock", "/locked", "/locks/x", "/list", "/wallet/lock", "/.castle", "/.castle/locks", "Shared/lock/notes.txt", "/api/v1/list", "/list?path=/lock"] {
        assert!(!is_lock_path(no), "{no}");
    }
}

#[test]
fn ranges_and_types_are_read_the_way_players_send_them() {
    assert_eq!(wanted(None, 10), Ok(None));
    assert_eq!(wanted(Some("bytes=0-0"), 10), Ok(Some((0, 1))));
    assert_eq!(wanted(Some("bytes=4-"), 10), Ok(Some((4, 10))));
    assert_eq!(wanted(Some("bytes=-3"), 10), Ok(Some((7, 10))));
    assert_eq!(wanted(Some("bytes=2-99"), 10), Ok(Some((2, 10))));
    assert_eq!(wanted(Some("bytes=0-1,4-5"), 10), Ok(None));
    for bad in ["bytes=10-", "bytes=5-2", "bytes=-0", "bytes=x-", "bytes=0-18446744073709551616"] {
        assert_eq!(wanted(Some(bad), 10), Err(()), "{bad}");
    }
    assert!(shows("image/png") && shows("Video/MP4") && shows("text/plain; charset=utf-8") && shows("application/pdf"));
    assert!(!shows("text/html") && !shows("image/svg+xml; x") && !shows("IMAGE/SVG+XML") && !shows("application/octet-stream") && !shows(""));
}

/// The calls, behind the box's own sign-in check.
#[tokio::test(flavor = "multi_thread")]
async fn the_calls_answer_the_owner_alone() {
    use axum::http::Request;
    use serde_json::{Value, json};
    use tower::ServiceExt;

    let vault = Vault::new();
    let st = crate::wallet::tests::test_box(&vault.0);
    let lock = Arc::new(Lock::open_with(&st.root, quick()));
    let app = routes(&lock).router.route_layer(axum::middleware::from_fn_with_state(st.clone(), crate::require_token)).merge(open_routes(&lock)).with_state(st.clone());
    st.people.add("Mom", "a synthetic password", "member").unwrap();
    st.people.add("Alex", "a synthetic password", "admin").unwrap();
    let start = |person: &str| st.sessions.start("test", person, None).unwrap();
    let (owner, other, mom, alex) = (start(OWNER), start(OWNER), start("mom"), start("alex"));

    let ask = |method: &str, path: &str, who: &str, body: Vec<u8>| {
        let req = Request::builder().method(method).uri(path).header("authorization", format!("Bearer {who}")).header("content-type", "application/json").body(Body::from(body)).unwrap();
        let app = app.clone();
        async move {
            let res = app.oneshot(req).await.unwrap();
            let status = res.status().as_u16();
            (status, axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap())
        }
    };
    let call = |path: &str, who: &str, body: Value| {
        let answer = ask("POST", path, who, body.to_string().into_bytes());
        async move {
            let (status, body) = answer.await;
            (status, serde_json::from_slice::<Value>(&body).unwrap_or(Value::Null))
        }
    };
    let me = owner.secret.as_str();

    let (status, begun) = call("/lock/setup/begin", me, json!({ "passphrase": PASS })).await;
    assert_eq!(status, 200, "{begun}");
    assert_eq!(call("/lock/setup/confirm", me, json!({ "pendingId": begun["pendingId"], "recoveryKey": begun["recoveryKey"] })).await.0, 204);
    assert_eq!(call("/lock/list", me, json!({ "path": "" })).await.0, 423);
    assert_eq!(call("/lock/unlock", me, json!({ "passphrase": "not the passphrase" })).await.0, 403);
    let (status, open) = call("/lock/unlock", me, json!({ "passphrase": PASS })).await;
    assert_eq!((status, &open["unlocked"]), (200, &json!(true)));

    let plain = synthetic(2 * CHUNK + 10, 6);
    let framed = |path: &str| [json!({ "path": path, "mime": "video/mp4" }).to_string().as_bytes(), b"\n", &plain].concat();
    let (status, kept) = ask("PUT", "/lock/upload", me, framed("Ñandú \"film\".mp4")).await;
    let kept: Value = serde_json::from_slice(&kept).unwrap();
    assert_eq!((status, kept["sha256"].as_str()), (200, Some(&*sha(&plain))), "{kept}");
    assert_eq!(ask("PUT", "/lock/upload", me, framed("Ñandú \"film\".mp4")).await.0, 409);
    assert_eq!(ask("PUT", "/lock/upload", me, plain.clone()).await.0, 400);

    // A link works for a player that sends nothing but it, and a range of it too.
    let (_, link) = call("/lock/ticket", me, json!({ "path": "Ñandú \"film\".mp4" })).await;
    let link = format!("/lock/open/{}", link["ticket"].as_str().unwrap());
    let get = |range: &'static str, link: String| {
        let req = Request::builder().uri(link).header("range", range).body(Body::empty()).unwrap();
        app.clone().oneshot(req)
    };
    let res = get("bytes=65530-65545", link.clone()).await.unwrap();
    let head = |name: &str| res.headers()[name].to_str().unwrap().to_string();
    assert_eq!((res.status().as_u16(), head("content-range"), head("content-type")), (206, format!("bytes 65530-65545/{}", plain.len()), "video/mp4".into()));
    assert_eq!(head("content-disposition"), "inline; filename*=UTF-8''%C3%91and%C3%BA%20%22film%22.mp4");
    assert_eq!(axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap(), plain[65530..65546]);
    let whole = get("", link.clone()).await.unwrap();
    assert_eq!(whole.status().as_u16(), 200);
    assert!(axum::body::to_bytes(whole.into_body(), usize::MAX).await.unwrap() == plain);
    assert_eq!(get("bytes=999999999-", link.clone()).await.unwrap().status().as_u16(), 416);

    // Nobody else, whatever they are; not the box token; not the Owner's other device.
    for (who, status) in [(&*mom.secret, 403), (&*alex.secret, 403), (&*"t".repeat(64), 403), (&*other.secret, 423), ("nobody", 401)] {
        assert_eq!(call("/lock/list", who, json!({ "path": "" })).await.0, status);
        assert_eq!(ask("PUT", "/lock/upload", who, framed("x")).await.0, status);
        assert_eq!(call("/lock/close", who, json!({ "all": true })).await.0, if status == 423 { 204 } else { status });
        lock.unlock(OWNER, &owner.view.id, PASS).unwrap();
    }

    // Signing out ends the link, even if nothing told Lock.
    let (_, fresh) = call("/lock/ticket", me, json!({ "path": "Ñandú \"film\".mp4" })).await;
    let fresh = format!("/lock/open/{}", fresh["ticket"].as_str().unwrap());
    assert_eq!(get("", fresh.clone()).await.unwrap().status().as_u16(), 200);
    st.sessions.end(&owner.view.id).unwrap();
    assert_eq!(get("", fresh).await.unwrap().status().as_u16(), 404);
    assert!(lock.memory().open.is_empty(), "and wipes the key");
}

/// An upload's reader ends only where the sender said so.
#[test]
fn an_upload_that_broke_off_is_not_a_short_file() {
    let body = |sent: Vec<Option<Bytes>>| {
        let (tx, parts) = tokio::sync::mpsc::channel(8);
        sent.into_iter().for_each(|part| tx.try_send(part).unwrap());
        drop(tx);
        let mut out = Vec::new();
        Incoming { parts, now: Bytes::new(), ended: false }.read_to_end(&mut out).map(|_| out)
    };
    let part = |text: &'static str| Some(Bytes::from_static(text.as_bytes()));
    assert_eq!(body(vec![part("ab"), part(""), part("c"), None]).unwrap(), b"abc");
    assert_eq!(body(vec![part("ab"), part("c")]).unwrap_err().kind(), io::ErrorKind::ConnectionAborted);
}

/// Through the box's whole router, as it is wired: sign-in, grants, activity record, links.
#[tokio::test(flavor = "multi_thread")]
async fn wired_end_to_end() {
    use axum::http::Request;
    use serde_json::json;
    use tower::ServiceExt;
    let vault = Vault::new();
    let st = crate::wallet::tests::test_box(&vault.0);
    st.people.add("Mom", "a synthetic password", "member").unwrap();
    st.people.add("Alex", "a synthetic password", "admin").unwrap();
    let start = |person: &str| st.sessions.start("test", person, None).unwrap();
    let (me, mom, alex) = (start(OWNER), start("mom"), start("alex"));
    let call = |path: &'static str, who: &str, body: serde_json::Value| {
        let (st, who) = (st.clone(), who.to_string());
        async move { crate::wallet::tests::call(&st, "POST", path, &who, Some(body)).await }
    };
    let begun = call("/lock/setup/begin", &me.secret, json!({ "passphrase": PASS })).await;
    assert_eq!(begun.status.as_u16(), 200, "{}", begun.text);
    let recovery = begun.body["recoveryKey"].as_str().unwrap().to_string();
    assert_eq!(call("/lock/setup/confirm", &me.secret, json!({ "pendingId": begun.body["pendingId"], "recoveryKey": recovery })).await.status.as_u16(), 204);
    for who in [&mom, &alex] {
        assert_eq!(call("/lock/unlock", &who.secret, json!({ "passphrase": PASS })).await.status.as_u16(), 403);
    }
    assert_eq!(call("/lock/unlock", "", json!({ "passphrase": PASS })).await.status.as_u16(), 401);
    assert_eq!(call("/lock/unlock", &me.secret, json!({ "passphrase": PASS })).await.status.as_u16(), 200);
    // Bigger than the activity record and the usual body limit take.
    let plain = synthetic(5 << 20, 9);
    let body = [json!({ "path": "Zebrafish-secret.mp4", "mime": "video/mp4" }).to_string().as_bytes(), b"\n", &plain].concat();
    let put = Request::builder().method("PUT").uri("/api/v1/lock/upload").header("host", "127.0.0.1").header("authorization", format!("Bearer {}", me.secret)).body(Body::from(body)).unwrap();
    assert_eq!(crate::router(st.clone(), None).oneshot(put).await.unwrap().status().as_u16(), 200);
    let ticket = call("/lock/ticket", &me.secret, json!({ "path": "Zebrafish-secret.mp4" })).await.body["ticket"].as_str().unwrap().to_string();
    let open = || {
        let req = Request::builder().uri(format!("/api/v1/lock/open/{ticket}")).header("host", "127.0.0.1").body(Body::empty()).unwrap();
        crate::router(st.clone(), None).oneshot(req)
    };
    let res = open().await.unwrap();
    assert_eq!(res.status().as_u16(), 200);
    assert!(axum::body::to_bytes(res.into_body(), usize::MAX).await.unwrap() == plain);
    // Signing out ends it all.
    st.end_links_of(&me.view.id);
    assert_eq!(open().await.unwrap().status().as_u16(), 404);
    assert_eq!(call("/lock/list", &me.secret, json!({ "path": "" })).await.status.as_u16(), 423);
    st.access.flush();
    fn walk(dir: &Path, seen: &mut dyn FnMut(&Path, &[u8])) {
        for e in std::fs::read_dir(dir).unwrap().flatten() {
            if e.path().is_dir() { walk(&e.path(), seen) } else if let Ok(b) = std::fs::read(e.path()) { seen(&e.path(), &b) }
        }
    }
    let mut files = 0;
    walk(&vault.0, &mut |path, bytes| {
        files += 1;
        for secret in [PASS.as_bytes(), recovery.as_bytes(), b"Zebrafish", ticket.as_bytes(), &plain[..64]] {
            assert!(!bytes.windows(secret.len()).any(|w| w == secret), "{path:?}");
        }
    });
    assert!(files > 3, "{files}");
}

// ---------------------------------------------------------------------------------------
// The PIN, and the computer's part of the key
// ---------------------------------------------------------------------------------------

fn set_up_with(lock: &Lock, pass: &str) -> String {
    let pending = lock.begin_setup(OWNER, A, pass).unwrap();
    let recovery = pending.recovery_key.clone();
    lock.confirm_setup(OWNER, A, &pending.pending_id, &recovery).unwrap();
    recovery
}

#[test]
fn a_pin_is_four_to_eight_digits() {
    for (pass, digits) in [("0042", 4), ("12345678", 8), ("123", 0), ("123456789", 0), ("12a4", 0), ("\u{0661}\u{0662}\u{0663}\u{0664}", 0), ("", 0)] {
        assert_eq!(pin_digits(pass), digits, "{pass}");
    }
    for (pass, good) in [("0042", true), ("123", false), ("12a4", false), ("seven77", false), ("eight888", true), ("", false)] {
        assert_eq!(check_passphrase(pass).is_ok(), good, "{pass}");
    }
}

#[test]
fn a_pin_opens_it_and_is_changed_in_the_app() {
    let vault = Vault::new();
    let lock = Lock::open_with(&vault.0, quick());
    set_up_with(&lock, "4821");
    let status = lock.status(OWNER, A).unwrap();
    assert!(status.set_up && status.pin_digits == 4 && !status.recovery_only);
    lock.unlock(OWNER, A, "4821").unwrap();
    lock.unlock(OWNER, B, "4821").unwrap();
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();

    assert_eq!(lock.change("mom", A, "4821", "7777"), Err(LockError::Forbidden));
    assert_eq!(lock.change(OWNER, A, "0000", "7777"), Err(LockError::WrongPassphrase));
    assert_eq!(lock.header().unwrap().unwrap().failed_tries, 1, "a wrong one counts here too");
    assert!(matches!(lock.change(OWNER, A, "4821", "77"), Err(LockError::BadInput(_))));
    lock.change(OWNER, A, "4821", "7777").unwrap();
    assert_eq!(read(&lock, "a").unwrap(), b"synthetic", "this device stays open");
    assert_eq!(lock.list(OWNER, B, ""), Err(LockError::Locked), "every other one is shut");
    assert_eq!(lock.unlock(OWNER, B, "4821"), Err(LockError::WrongPassphrase));
    lock.unlock(OWNER, B, "7777").unwrap();
    lock.change(OWNER, B, "7777", PASS).unwrap();
    assert_eq!(lock.status(OWNER, B).unwrap().pin_digits, 0, "a passphrase will do as well");
    drop(lock);
    let lock = Lock::open_with(&vault.0, quick());
    lock.unlock(OWNER, A, PASS).unwrap();
    assert_eq!(read(&lock, "a").unwrap(), b"synthetic");
}

#[test]
fn ten_wrong_pins_turn_it_off_until_the_recovery_key() {
    let vault = Vault::new();
    let lock = Lock::open_with(&vault.0, quick());
    let recovery = set_up_with(&lock, "4821");
    let wait_over = |lock: &Lock, ago: u64| {
        let mut header = lock.header().unwrap().unwrap();
        if header.locked_until_unix > 0 {
            header.locked_until_unix = now_ms() / 1000 - ago;
        }
        lock.memory().tries = Tries::default();
        lock.save_header(&header).unwrap();
    };
    for n in 1..=10 {
        // Days pass between them: a PIN's wrong tries are never forgotten.
        wait_over(&lock, 3 * 24 * 60 * 60);
        let said = lock.unlock(OWNER, A, &format!("{n:04}")).unwrap_err();
        assert_eq!(said, if n < 10 { LockError::WrongPassphrase } else { LockError::PinOff }, "{n}");
    }
    wait_over(&lock, 3 * 24 * 60 * 60);
    assert_eq!(lock.unlock(OWNER, A, "4821"), Err(LockError::PinOff), "the right one too");
    assert_eq!(lock.change(OWNER, A, "4821", "1111"), Err(LockError::PinOff));
    assert!(lock.status(OWNER, A).unwrap().recovery_only);
    drop(lock);
    let lock = Lock::open_with(&vault.0, quick());
    assert_eq!(lock.unlock(OWNER, A, "4821"), Err(LockError::PinOff), "after a restart too");
    lock.recover(OWNER, A, &recovery, "9035").unwrap();
    assert!(!lock.status(OWNER, A).unwrap().recovery_only);
    lock.unlock(OWNER, A, "9035").unwrap();
}

#[test]
fn the_pin_is_nothing_without_the_computers_own_secret() {
    let vault = Vault::new();
    let keys = Vault::new();
    let lock = Lock::open_at(&vault.0, None, &keys.0, quick());
    let recovery = set_up_with(&lock, "4821");
    lock.unlock(OWNER, A, "4821").unwrap();
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();
    let secret = std::fs::read_to_string(keys.0.join(DEVICE_FILE)).unwrap();
    assert!(!vault.everything().iter().any(|(_, bytes)| bytes.windows(64).any(|w| w == secret.as_bytes())), "it is never on Lock's drive");
    drop(lock);

    // The drive in another computer: every PIN there is says nothing, and is not even a try.
    let other = Vault::new();
    let thief = Lock::open_at(&vault.0, None, &other.0, quick());
    assert_eq!(thief.unlock(OWNER, A, "4821"), Err(LockError::Damaged(DEVICE_GONE)));
    assert!(thief.status(OWNER, A).unwrap().recovery_only);
    let mut header = thief.header().unwrap().unwrap();
    assert_eq!(header.failed_tries, 0);
    header.device.clear();
    for pin in 4815..4825 {
        assert!(header.by_passphrase(&pin.to_string(), None).unwrap().is_none());
    }
    // The recovery key alone is enough, and gives the new computer a secret of its own.
    thief.recover(OWNER, A, &recovery, "9035").unwrap();
    thief.unlock(OWNER, A, "9035").unwrap();
    assert_eq!(read(&thief, "a").unwrap(), b"synthetic");
    assert_ne!(std::fs::read_to_string(other.0.join(DEVICE_FILE)).unwrap(), secret);
}

/// One set up by a Castle from before the PIN opens with its passphrase as before, and gets
/// the computer's secret when that is changed.
#[test]
fn an_older_header_still_opens() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault, quick());
    let mut header = lock.header().unwrap().unwrap();
    let master = header.by_recovery(&read_recovery(&recovery).unwrap()).unwrap().unwrap();
    let key = passphrase_key(PASS, &Header::bytes(&header.salt).unwrap().0, &header.cost, None).unwrap();
    header.master_by_passphrase = to_hex(&seal(&key, AAD_PASS, master.bytes()).unwrap());
    let mut old = serde_json::to_value(&header).unwrap();
    old["version"] = 1.into();
    for new in ["pin_digits", "device"] {
        old.as_object_mut().unwrap().remove(new);
    }
    std::fs::write(vault.file("header.json"), old.to_string()).unwrap();
    std::fs::remove_file(vault.0.join(".castle").join(DEVICE_FILE)).unwrap();
    let lock = Lock::open_with(&vault.0, quick());
    assert!(!lock.status(OWNER, A).unwrap().recovery_only);
    lock.unlock(OWNER, A, PASS).unwrap();
    lock.change(OWNER, A, PASS, "4821").unwrap();
    let header = lock.header().unwrap().unwrap();
    assert!(header.version == 2 && !header.device.is_empty() && header.pin_digits == 4);
    lock.unlock(OWNER, B, "4821").unwrap();
}

// ---------------------------------------------------------------------------------------
// On the big drive
// ---------------------------------------------------------------------------------------

/// A vault, a state folder and a drive called bigship.
struct Box3 {
    vault: Vault,
    keys: Vault,
    places: Vault,
}

impl Box3 {
    fn new() -> Self {
        let it = Self { vault: Vault::new(), keys: Vault::new(), places: Vault::new() };
        std::fs::create_dir(it.big()).unwrap();
        it
    }

    fn big(&self) -> PathBuf {
        self.places.0.join(LOCK_PLACE)
    }

    fn lock(&self) -> Arc<Lock> {
        Arc::new(Lock::open_at(&self.vault.0, Some(&self.places.0), &self.keys.0, Settings { mounted: false, ..quick() }))
    }
}

#[test]
fn it_lives_on_the_big_drive_and_waits_for_it() {
    let it = Box3::new();
    let lock = it.lock();
    set_up_with(&lock, "4821");
    let dir = it.big().join(".castle").join("lock");
    assert!(dir.join(HEADER_FILE).is_file() && !it.vault.0.join(".castle").exists() && lock.status(OWNER, A).unwrap().on_big_drive);
    lock.unlock(OWNER, A, "4821").unwrap();
    lock.put_file(OWNER, A, "a", &b"synthetic"[..], "").unwrap();
    drop(lock);

    // Unplugged, with or without the empty folder it is mounted on: missing, never new.
    let away = it.places.0.join("away");
    std::fs::rename(it.big(), &away).unwrap();
    for empty in [false, true] {
        if empty {
            std::fs::create_dir(it.big()).unwrap();
        }
        let lock = it.lock();
        assert_eq!(lock.status(OWNER, A), Err(LockError::Damaged(UNPLUGGED)));
        assert!(matches!(lock.begin_setup(OWNER, A, "1111"), Err(LockError::Damaged(UNPLUGGED))));
        assert_eq!(lock.unlock(OWNER, A, "4821"), Err(LockError::Damaged(UNPLUGGED)));
    }
    std::fs::remove_dir(it.big()).unwrap();
    std::fs::rename(&away, it.big()).unwrap();
    // The note of it lost: the drive itself says so, and the note is made again.
    std::fs::remove_file(it.keys.0.join(HOME_FILE)).unwrap();
    let lock = it.lock();
    assert!(it.keys.0.join(HOME_FILE).is_file());
    lock.unlock(OWNER, A, "4821").unwrap();
    assert_eq!(read(&lock, "a").unwrap(), b"synthetic");
}

#[cfg(unix)]
#[test]
fn an_unmounted_drive_is_not_set_up_on() {
    let it = Box3::new();
    let lock = Lock::open_at(&it.vault.0, Some(&it.places.0), &it.keys.0, quick());
    assert!(matches!(lock.begin_setup(OWNER, A, "1111"), Err(LockError::Damaged(UNPLUGGED))));
    // No such drive at all: the vault.
    std::fs::remove_dir(it.big()).unwrap();
    set_up_with(&lock, "1111");
    assert!(it.vault.file("header.json").is_file());
}

// ---------------------------------------------------------------------------------------
// Moving in
// ---------------------------------------------------------------------------------------

fn write(path: &Path, bytes: &[u8]) {
    std::fs::create_dir_all(path.parent().unwrap()).unwrap();
    std::fs::write(path, bytes).unwrap();
}

fn asked(from: &Path, to: &str) -> Asked {
    Asked { from: from.to_path_buf(), to: to.into() }
}

fn moved(lock: &Arc<Lock>) -> MovingNow {
    for _ in 0..2000 {
        let now = lock.status(OWNER, A).unwrap().moving.unwrap();
        if !now.running {
            return now;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    panic!("it never ended")
}

/// Every name and every byte under a folder.
fn holds_text(dir: &Path, text: &str) -> bool {
    std::fs::read_dir(dir).unwrap().flatten().any(|e| {
        let path = e.path();
        e.file_name().to_string_lossy().contains(text) || if path.is_dir() { holds_text(&path, text) } else { std::fs::read(&path).unwrap().windows(text.len()).any(|w| w == text.as_bytes()) }
    })
}

#[test]
fn folders_move_in_whole_and_nothing_stays_behind() {
    let it = Box3::new();
    let lock = it.lock();
    let (one, two) = (it.big().join("Stuff/2024/zq"), it.big().join("Old/Snaps"));
    let big = synthetic(3 * CHUNK + 777, 5);
    write(&one.join("zebra one.jpg"), b"zebra contents");
    write(&one.join("deep/er/film.mp4"), &big);
    write(&one.join("deep/none.txt"), b"");
    std::fs::create_dir_all(one.join("deep/empty")).unwrap();
    write(&two.join("zebra one.jpg"), b"other zebra");
    write(&it.big().join("Old/stays.txt"), b"not asked for");
    let long_ago = SystemTime::UNIX_EPOCH + Duration::from_secs(1_500_000_000);
    File::options().write(true).open(one.join("zebra one.jpg")).unwrap().set_modified(long_ago).unwrap();

    // Nobody else may queue, and Lock must be open so the queue is sealed on disk.
    let all = || vec![asked(&one, ""), asked(&two, "Holiday/Snaps")];
    assert_eq!(lock.set_waiting("mom", A, all()), Err(LockError::Forbidden));
    assert_eq!(lock.set_waiting(OWNER, B, all()), Err(LockError::Locked));
    set_up_with(&lock, "4821");
    lock.unlock(OWNER, B, "4821").unwrap();
    lock.set_waiting(OWNER, B, all()).unwrap();
    // Shut on session A: status leaks nothing (neither waiting nor moving).
    let shut_status = lock.status(OWNER, A).unwrap();
    assert!(shut_status.waiting.is_none() && shut_status.moving.is_none(), "shut, it reveals nothing");
    let open_waiting = lock.status(OWNER, B).unwrap().waiting.unwrap();
    assert_eq!((open_waiting.things, open_waiting.files, open_waiting.bytes), (2, 4, (14 + 11 + big.len()) as u64));
    assert_eq!(lock.move_in(OWNER, A, |_| ()), Err(LockError::Locked));
    assert!(!holds_text(&it.keys.0, "Snaps"), "persisted queue must be sealed, never plaintext");
    drop(lock);
    let lock = it.lock();
    assert!(lock.status(OWNER, A).unwrap().waiting.is_none(), "after restart while shut, reveals nothing");
    lock.unlock(OWNER, A, "4821").unwrap();
    assert_eq!(lock.status(OWNER, A).unwrap().waiting.unwrap().names, ["zq", "Holiday/Snaps"], "kept sealed over a restart");

    let gone = Arc::new(Mutex::new(Vec::new()));
    let told = gone.clone();
    lock.move_in(OWNER, A, move |paths| told.lock().unwrap().extend_from_slice(paths)).unwrap();
    let now = moved(&lock);
    assert_eq!((now.files, now.files_done, now.bytes_done, now.left_count, now.stopped.as_str()), (4, 4, (25 + big.len()) as u64, 0, ""), "{now:?}");
    assert_eq!(gone.lock().unwrap().len(), 4);

    assert!(!one.exists() && !two.exists() && it.big().join("Stuff/2024").is_dir(), "the folders themselves went, what they were in stayed");
    assert_eq!(std::fs::read(it.big().join("Old/stays.txt")).unwrap(), b"not asked for");
    for trace in ["zebra", "film", "Snaps", GOING] {
        assert!(!holds_text(&it.big(), trace), "{trace}");
    }
    assert_eq!(read(&lock, "zq/zebra one.jpg").unwrap(), b"zebra contents");
    assert_eq!(read(&lock, "Holiday/Snaps/zebra one.jpg").unwrap(), b"other zebra");
    assert_eq!(read(&lock, "zq/deep/er/film.mp4").unwrap(), big);
    assert_eq!(read(&lock, "zq/deep/none.txt").unwrap(), b"");
    assert_eq!(lock.list(OWNER, A, "zq/deep/empty").unwrap(), []);
    let item = lock.list(OWNER, A, "zq").unwrap().into_iter().find(|i| i.kind == "file").unwrap();
    assert_eq!((item.modified, item.mime.as_str()), (1_500_000_000_000, "image/jpeg"));
    assert!(lock.status(OWNER, A).unwrap().waiting.is_none());
    assert!(matches!(lock.move_in(OWNER, A, |_| ()), Err(LockError::BadInput(_))));
    for _ in 0..200 {
        if !it.keys.0.join("lock-waiting.cstl").exists() && !it.keys.0.join("lock-waiting.json").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!it.keys.0.join("lock-waiting.cstl").exists() && !it.keys.0.join("lock-waiting.json").exists());
    assert!(!holds_text(&it.keys.0, "Snaps"), "and the list of them is gone");
}

#[test]
fn a_move_that_stopped_goes_on_where_it_was() {
    let it = Box3::new();
    let lock = it.lock();
    set_up_with(&lock, "4821");
    lock.unlock(OWNER, A, "4821").unwrap();
    let from = it.big().join("things");
    write(&from.join("a.jpg"), b"in already");
    write(&from.join("b.jpg"), b"a different one");
    write(&from.join("c.jpg"), b"not yet");
    // It stopped after a's copy was in and before its original went; b is someone else's name.
    lock.mkdir(OWNER, A, "things").unwrap();
    lock.put_file(OWNER, A, "things/a.jpg", &b"in already"[..], "").unwrap();
    lock.put_file(OWNER, A, "things/b.jpg", &b"the first b"[..], "").unwrap();
    lock.set_waiting(OWNER, A, vec![asked(&from, "")]).unwrap();
    assert!(!it.keys.0.join("lock-waiting.json").exists(), "legacy plaintext file is never written");
    assert!(!holds_text(&it.keys.0, "things"), "sealed queue leaks no folder names");
    let tag = lock.mover.tag_of(&from).unwrap();
    write(&from.join(format!("{GOING}{tag}-00ff")), b"half wiped");
    // Someone else's file that only looks like one of those is a file like any other.
    write(&from.join(format!("{GOING}notes")), b"mine");

    // Shut before it begins on anything: nothing is lost.
    let pass = lock.enter(OWNER, A).unwrap();
    lock.lock_all();
    let list = vec![];
    assert_eq!(lock.move_all(&pass, &list, &|_| ()), Ok(()));
    assert!(matches!(lock.move_one(&pass, &from.join("c.jpg"), "things/c.jpg", GOING), Err(moving::Stays::End(LockError::Locked))));
    assert_eq!(std::fs::read(from.join("c.jpg")).unwrap(), b"not yet");

    lock.unlock(OWNER, A, "4821").unwrap();
    lock.move_in(OWNER, A, |_| ()).unwrap();
    let now = moved(&lock);
    assert!(now.files_done == 4 && now.left.is_empty(), "{now:?}");
    assert!(!from.exists());
    let names: Vec<String> = lock.list(OWNER, A, "things").unwrap().into_iter().map(|i| i.name).collect();
    assert_eq!(names, [&*format!("{GOING}notes"), "a.jpg", "b (2).jpg", "b.jpg", "c.jpg"]);
    assert_eq!(read(&lock, "things/b.jpg").unwrap(), b"the first b");
    assert_eq!(read(&lock, "things/b (2).jpg").unwrap(), b"a different one");
    assert_eq!(lock.verify_all(OWNER, A).unwrap().files, 5);
}

/// Whatever happens to the copy or the original meanwhile, the original goes only while a whole
/// copy of it is in Lock.
#[test]
fn an_original_never_goes_before_its_copy_is_safe() {
    let it = Box3::new();
    let lock = it.lock();
    set_up_with(&lock, "4821");
    lock.unlock(OWNER, A, "4821").unwrap();
    let pass = lock.enter(OWNER, A).unwrap();
    let file = it.big().join("a.jpg");
    let going = format!("{GOING}tag-");
    let stays = |done: std::result::Result<(), moving::Stays>| matches!(done, Err(moving::Stays::Left(_)));

    // The copy there is damaged: it is not taken for the file, and it is left as it is.
    write(&file, b"synthetic");
    let old = lock.put_file(OWNER, A, "a.jpg", &b"synthetic"[..], "").unwrap();
    let blob = lock.blob(&old.entry_id).unwrap();
    flip(&blob, 20);
    assert!(lock.move_one(&pass, &file, "a.jpg", &going).is_ok());
    assert!(!file.exists() && blob.exists());
    assert_eq!(read(&lock, "a (2).jpg").unwrap(), b"synthetic");

    // Changed since it was read, to the same length: it stays, with its new contents.
    write(&file, b"before 1!");
    let seen = moving::Seen::of_path(&file).unwrap();
    std::thread::sleep(Duration::from_millis(30));
    write(&file, b"after 22!");
    assert!(moving::take_name(&file, &seen, &going).is_err());
    assert_eq!(std::fs::read(&file).unwrap(), b"after 22!");

    // Deleted in Locked over and over while it goes in: each time either the original or a
    // copy that was named is there when its name is taken.
    for n in 0..40u32 {
        let name = format!("r{n}.bin");
        let from = it.big().join(&name);
        let plain = synthetic(3 * CHUNK, u64::from(n) + 1);
        write(&from, &plain);
        let deleted = std::thread::scope(|all| {
            let other = all.spawn(|| {
                for _ in 0..400 {
                    if lock.delete(OWNER, A, &name).is_ok() {
                        return from.exists();
                    }
                }
                false
            });
            let done = lock.move_one(&pass, &from, &name, &going);
            assert!(done.is_ok() || stays(done));
            other.join().unwrap()
        });
        // Deleted while the original was there: it must be there still.
        assert!(!deleted || from.exists() || lock.find(&pass, &name).is_ok(), "{n}");
        if from.exists() {
            assert_eq!(std::fs::read(&from).unwrap(), plain);
        }
    }
}

#[test]
fn what_cannot_be_moved_stays_and_is_named() {
    let it = Box3::new();
    let lock = it.lock();
    set_up_with(&lock, "4821");
    lock.unlock(OWNER, A, "4821").unwrap();
    let from = it.big().join("things");
    write(&from.join("fine.txt"), b"fine");
    write(&it.big().join("elsewhere.txt"), b"two names");
    std::fs::hard_link(it.big().join("elsewhere.txt"), from.join("second.txt")).unwrap();
    #[cfg(unix)]
    std::os::unix::fs::symlink("/etc/hostname", from.join("link")).unwrap();
    for wrong in [it.big(), it.big().join(".castle"), it.big().join("no such"), PathBuf::from("things")] {
        assert!(matches!(lock.set_waiting(OWNER, A, vec![asked(&wrong, "")]), Err(LockError::BadInput(_))), "{wrong:?}");
    }
    assert!(matches!(lock.set_waiting(OWNER, A, vec![asked(&from, ""), asked(&from.join("fine.txt"), "")]), Err(LockError::BadInput(_))));
    lock.set_waiting(OWNER, A, vec![asked(&from, "")]).unwrap();
    lock.move_in(OWNER, A, |_| ()).unwrap();
    let now = moved(&lock);
    assert_eq!((now.files_done, now.stopped.as_str()), (1, ""));
    assert!(std::fs::read(it.big().join("elsewhere.txt")).unwrap() == b"two names" && from.join("second.txt").exists());
    #[cfg(unix)]
    assert_eq!(now.left.iter().map(|l| l.path.as_str()).collect::<Vec<_>>(), ["things/link", "things/second.txt"]);
    #[cfg(not(unix))]
    assert_eq!(now.left.iter().map(|l| l.path.as_str()).collect::<Vec<_>>(), ["things/second.txt"]);
    lock.lock_all();
    let shut = lock.status(OWNER, A).unwrap();
    assert!(shut.waiting.is_none() && shut.moving.is_none(), "shut, it reveals neither waiting nor moving");
}

#[test]
fn shutting_lock_during_import_hides_all_move_status_and_totals() {
    let it = Box3::new();
    let lock = it.lock();
    set_up_with(&lock, "4821");
    lock.unlock(OWNER, A, "4821").unwrap();
    let from = it.big().join("PrivateBatch");
    for i in 0..8 {
        write(&from.join(format!("item-{i}.bin")), &synthetic(2 * CHUNK, i + 1));
    }
    lock.set_waiting(OWNER, A, vec![asked(&from, "SecretFolder")]).unwrap();
    lock.move_in(OWNER, A, |_| ()).unwrap();
    // Shut immediately during the import.
    lock.lock_all();
    let shut = lock.status(OWNER, A).unwrap();
    assert!(!shut.unlocked);
    assert!(shut.waiting.is_none(), "shut Lock must omit waiting status/totals");
    assert!(shut.moving.is_none(), "shut Lock must omit moving status/totals");
    let json = serde_json::to_value(&shut).unwrap();
    assert!(json.get("waiting").is_none() && json.get("moving").is_none(), "JSON must omit both move-status fields while shut: {json}");
    // Wait for background worker to settle, then verify shut still hides everything.
    for _ in 0..200 {
        if !lock.mover.is_running() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    let shut_after = lock.status(OWNER, A).unwrap();
    assert!(shut_after.waiting.is_none() && shut_after.moving.is_none());
}

#[test]
fn restarting_with_unfinished_import_hides_status_seals_queue_and_resumes_on_unlock() {
    let it = Box3::new();
    let from = it.big().join("ConfidentialTaxes");
    write(&from.join("return-2026.pdf"), b"tax payload");
    write(&from.join("receipt.txt"), b"receipt payload");

    {
        let lock = it.lock();
        set_up_with(&lock, "4821");
        lock.unlock(OWNER, A, "4821").unwrap();
        lock.set_waiting(OWNER, A, vec![asked(&from, "Taxes2026")]).unwrap();
        // Verify on-disk queue is encrypted and contains no plaintext paths, names, or totals.
        let sealed_path = it.keys.0.join("lock-waiting.cstl");
        assert!(sealed_path.exists(), "sealed queue file must exist");
        assert!(!it.keys.0.join("lock-waiting.json").exists(), "no plaintext queue file");
        assert!(!holds_text(&it.keys.0, "ConfidentialTaxes"));
        assert!(!holds_text(&it.keys.0, "Taxes2026"));
        assert!(!holds_text(&it.keys.0, "\"files\":2"));
    }

    // Restart with the unfinished import still on disk.
    let lock = it.lock();
    let shut = lock.status(OWNER, A).unwrap();
    assert!(!shut.unlocked);
    assert!(shut.waiting.is_none(), "shut status after restart must reveal no waiting queue");
    assert!(shut.moving.is_none(), "shut status after restart must reveal no moving status");
    assert!(!holds_text(&it.keys.0, "ConfidentialTaxes"));

    // Unlocking decrypts the sealed queue and resumes cleanly.
    lock.unlock(OWNER, A, "4821").unwrap();
    let waiting = lock.status(OWNER, A).unwrap().waiting.expect("waiting queue restored on unlock");
    assert_eq!(waiting.names, ["Taxes2026"]);
    assert_eq!(waiting.files, 2);

    lock.move_in(OWNER, A, |_| ()).unwrap();
    let now = moved(&lock);
    assert_eq!((now.files_done, now.left_count, now.stopped.as_str()), (2, 0, ""));
    assert!(!from.exists());
    assert_eq!(read(&lock, "Taxes2026/return-2026.pdf").unwrap(), b"tax payload");
    assert_eq!(read(&lock, "Taxes2026/receipt.txt").unwrap(), b"receipt payload");
    for _ in 0..200 {
        if !it.keys.0.join("lock-waiting.cstl").exists() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
    }
    assert!(!it.keys.0.join("lock-waiting.cstl").exists(), "sealed queue removed once done");

    // A legacy plaintext `lock-waiting.json` left by an older version is migrated and removed on unlock.
    let legacy_dir = it.big().join("LegacyFolder");
    write(&legacy_dir.join("note.txt"), b"legacy data");
    let legacy_json = serde_json::json!([{
        "from": legacy_dir,
        "to": "LegacyFolder",
        "files": 1,
        "bytes": 11,
        "tag": "legacy01"
    }]);
    std::fs::write(it.keys.0.join("lock-waiting.json"), serde_json::to_vec(&legacy_json).unwrap()).unwrap();
    drop(lock);
    let lock = it.lock();
    assert!(lock.status(OWNER, A).unwrap().waiting.is_none(), "legacy queue also stays hidden while shut");
    lock.unlock(OWNER, A, "4821").unwrap();
    assert!(!it.keys.0.join("lock-waiting.json").exists(), "legacy plaintext queue file deleted after migration");
    assert!(it.keys.0.join("lock-waiting.cstl").exists(), "migrated into sealed queue file");
    assert!(!holds_text(&it.keys.0, "LegacyFolder"), "no plaintext left after migration");
    assert_eq!(lock.status(OWNER, A).unwrap().waiting.unwrap().names, ["LegacyFolder"]);
}

#[cfg(windows)]
#[test]
fn windows_move_in_refuses_hard_linked_file_and_preserves_both_links() {
    let it = Box3::new();
    let lock = it.lock();
    set_up_with(&lock, "4821");
    lock.unlock(OWNER, A, "4821").unwrap();

    let from = it.big().join("Folder");
    let link_a = from.join("shared.bin");
    let link_b = it.big().join("other-hardlink.bin");
    write(&link_b, b"precious shared contents");
    std::fs::create_dir_all(&from).unwrap();
    std::fs::hard_link(&link_b, &link_a).unwrap();

    // 1. Full move_in refuses the hard-linked file at walk time and keeps both links intact.
    lock.set_waiting(OWNER, A, vec![asked(&from, "")]).unwrap();
    lock.move_in(OWNER, A, |_| ()).unwrap();
    let now = moved(&lock);
    assert_eq!(now.files_done, 0);
    assert_eq!(now.left.len(), 1);
    assert!(now.left[0].why.contains("second name"), "{:?}", now.left);
    assert_eq!(std::fs::read(&link_a).unwrap(), b"precious shared contents");
    assert_eq!(std::fs::read(&link_b).unwrap(), b"precious shared contents");

    // 2. Direct move_one also refuses a hard-linked file (e.g. if a link was created after walk).
    let pass = lock.enter(OWNER, A).unwrap();
    let going = format!("{GOING}tag-");
    assert!(matches!(lock.move_one(&pass, &link_a, "Folder/shared.bin", &going), Err(moving::Stays::Left(_))));
    assert_eq!(std::fs::read(&link_a).unwrap(), b"precious shared contents");
    assert_eq!(std::fs::read(&link_b).unwrap(), b"precious shared contents");

    // 3. Direct take_name refuses if a hard link is created between read (`Seen`) and wipe.
    let single = it.big().join("single.bin");
    write(&single, b"initially one link");
    let seen = moving::Seen::of_path(&single).unwrap();
    let late_link = it.big().join("late-link.bin");
    std::fs::hard_link(&single, &late_link).unwrap();
    assert!(moving::take_name(&single, &seen, &going).is_err());
    assert_eq!(std::fs::read(&single).unwrap(), b"initially one link");
    assert_eq!(std::fs::read(&late_link).unwrap(), b"initially one link");
}

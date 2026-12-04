//! Tests for fscrypt.rs that run on any computer: the arithmetic against known answers, and
//! everything that decides when the kernel is called against a stand-in for the kernel. The
//! real kernel calls are tried in a virtual machine (os/tools/castle/box/fscrypt).

use super::*;
use std::sync::Arc;

const KEY_A: Key = [1, 2, 3, 4, 5, 6, 7, 8, 9, 10, 11, 12, 13, 14, 15, 16, 17, 18, 19, 20, 21, 22, 23, 24, 25, 26, 27, 28, 29, 30, 31, 32];
const KEY_B: Key = [101; 32];

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn id_of(key: &Key) -> KeyId {
    key_identifier(&master_key(key))
}

// ---- the arithmetic ----

#[test]
fn hkdf_matches_openssl() {
    // openssl kdf -keylen 42 -kdfopt digest:SHA512 -kdfopt hexkey:0b*22
    //   -kdfopt hexsalt:000102030405060708090a0b0c -kdfopt hexinfo:f0f1f2f3f4f5f6f7f8f9 HKDF
    let salt: Vec<u8> = (0..13).collect();
    let info: Vec<u8> = (0xF0..0xFA).collect();
    let mut out = [0u8; 42];
    hkdf_sha512(&[0x0B; 22], &salt, &info, &mut out);
    assert_eq!(hex(&out), "832390086cda71fb47625bb5ceb168e4c8e26a1a16ed34d9fc7fe92c1481579338da362cb8d9f925d7cb");
    // More than one block of output, and a key longer than a block.
    let mut long = [0u8; 100];
    hkdf_sha512(&[7u8; 200], b"salt", b"info", &mut long);
    let mut again = [0u8; 64];
    hkdf_sha512(&[7u8; 200], b"salt", b"info", &mut again);
    assert_eq!(long[..64], again[..]);
    assert_ne!(long[..36], long[64..]);
}

#[test]
fn the_key_and_its_name_are_the_ones_castle_fscrypt_makes() {
    // The check in os/tools/castle/box/fscrypt/README.md, which the kernel itself agreed with
    // in that tool's tests: a folder protected by either opens with the other.
    assert_eq!(hex(&id_of(&KEY_A)), "076431f6972f212f570672df8c3c330a");
    let master = master_key(&KEY_A);
    assert!(!master.bytes().windows(32).any(|w| w == KEY_A), "the kernel never gets the space key itself");
    assert_eq!(master.bytes(), master_key(&KEY_A).bytes());
    assert_ne!(master.bytes(), master_key(&KEY_B).bytes());
}

#[test]
fn the_kernel_calls_have_the_numbers_the_kernel_expects() {
    assert_eq!(IOC_SET_POLICY, 0x800C_6613);
    assert_eq!(IOC_GET_POLICY_EX, 0xC009_6616);
    assert_eq!(IOC_ADD_KEY, 0xC050_6617);
    assert_eq!(IOC_REMOVE_KEY, 0xC040_6618);
    assert_eq!(IOC_KEY_STATUS, 0xC080_661A);
}

#[test]
fn wiping_clears_the_bytes() {
    let mut secret = KEY_A;
    wipe(&mut secret);
    assert_eq!(secret, [0u8; 32]);
}

#[test]
fn the_setting_is_off_on_or_required_and_nothing_else() {
    assert_eq!(Mode::parse(""), Ok(Mode::Off));
    assert_eq!(Mode::parse("off"), Ok(Mode::Off));
    assert_eq!(Mode::parse(" On\n"), Ok(Mode::On));
    assert_eq!(Mode::parse("required"), Ok(Mode::Required));
    for typo in ["requried", "1", "true", "yes", "enforce"] {
        assert!(Mode::parse(typo).is_err(), "{typo:?} must stop the daemon, not be guessed at");
    }
}

// ---- a stand-in for the kernel ----

#[derive(Default)]
struct Inner {
    /// folder -> (what it is on disk, how it is protected)
    policies: HashMap<PathBuf, (u64, KeyId)>,
    keys: HashMap<KeyId, KeyState>,
    /// Keys under which some program still has a file open.
    busy: HashSet<KeyId>,
    unsupported: bool,
    refuse_policy: bool,
    adds: usize,
    removes: usize,
}

#[derive(Default)]
struct Fake(Mutex<Inner>);

/// Which folder this is on the disk: a folder removed and made again is another one.
fn identity(dir: &Path) -> u64 {
    #[cfg(unix)]
    {
        use std::os::unix::fs::MetadataExt;
        std::fs::metadata(dir).map(|m| m.ino()).unwrap_or(0)
    }
    #[cfg(not(unix))]
    {
        let _ = dir;
        0
    }
}

const NO_FSCRYPT: &str = "no file encryption here";

impl Kernel for Arc<Fake> {
    fn policy(&self, dir: &Path) -> Result<Policy, Fault> {
        let inner = self.0.lock().unwrap();
        if !dir.is_dir() {
            return Err(Fault::Failed("no such folder".into()));
        }
        if inner.unsupported {
            return Err(Fault::Unsupported(NO_FSCRYPT.into()));
        }
        Ok(match inner.policies.get(dir) {
            Some((which, id)) if *which == identity(dir) => Policy::V2(*id),
            _ => Policy::Plain,
        })
    }

    fn key_state(&self, _: &Path, id: &KeyId) -> Result<KeyState, Fault> {
        Ok(self.0.lock().unwrap().keys.get(id).copied().unwrap_or(KeyState::Absent))
    }

    fn add_key(&self, _: &Path, key: &MasterKey) -> Result<KeyId, Fault> {
        let mut inner = self.0.lock().unwrap();
        if inner.unsupported {
            return Err(Fault::Unsupported(NO_FSCRYPT.into()));
        }
        let id = key_identifier(key);
        inner.keys.insert(id, KeyState::Present);
        inner.adds += 1;
        Ok(id)
    }

    fn remove_key(&self, _: &Path, id: &KeyId) -> Result<Removed, Fault> {
        let mut inner = self.0.lock().unwrap();
        inner.removes += 1;
        if inner.keys.get(id).copied().unwrap_or(KeyState::Absent) == KeyState::Absent {
            return Ok(Removed::NotThere);
        }
        if inner.busy.contains(id) {
            inner.keys.insert(*id, KeyState::HalfRemoved);
            return Ok(Removed::FilesBusy);
        }
        inner.keys.remove(id);
        Ok(Removed::Gone)
    }

    fn set_policy(&self, dir: &Path, id: &KeyId) -> Result<(), Fault> {
        let mut inner = self.0.lock().unwrap();
        if inner.unsupported {
            return Err(Fault::Unsupported(NO_FSCRYPT.into()));
        }
        if inner.refuse_policy {
            return Err(Fault::Failed("the kernel said no".into()));
        }
        assert!(is_empty(dir), "the kernel only protects an empty folder");
        assert_eq!(inner.keys.get(id), Some(&KeyState::Present), "the key must be in the kernel first");
        inner.policies.insert(dir.to_path_buf(), (identity(dir), *id));
        Ok(())
    }
}

impl Fake {
    fn state(&self, key: &Key) -> KeyState {
        self.0.lock().unwrap().keys.get(&id_of(key)).copied().unwrap_or(KeyState::Absent)
    }
    fn adds(&self) -> usize {
        self.0.lock().unwrap().adds
    }
    fn busy(&self, key: &Key, on: bool) {
        let mut inner = self.0.lock().unwrap();
        if on { inner.busy.insert(id_of(key)) } else { inner.busy.remove(&id_of(key)) };
    }
}

struct Box_ {
    top: PathBuf,
    people: PathBuf,
    kernel: Arc<Fake>,
}

impl Box_ {
    fn new(name: &str) -> Self {
        let top = std::env::temp_dir().join(format!("castle-fscrypt-{name}-{}", crate::random_hex(6)));
        let people = top.join("People");
        std::fs::create_dir_all(&people).unwrap();
        Self { top, people, kernel: Arc::default() }
    }
    /// A daemon on this box. A second one is the daemon after a restart: it remembers
    /// nothing, and the kernel still holds whatever it held.
    fn daemon(&self, mode: Mode) -> Keeper {
        Keeper::with(mode, self.people.clone(), Box::new(self.kernel.clone()))
    }
    fn folder(&self, person: &str) -> PathBuf {
        let dir = self.people.join(person);
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }
}

impl Drop for Box_ {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.top);
    }
}

fn nobody() -> HashSet<String> {
    HashSet::new()
}

fn only(person: &str) -> HashSet<String> {
    HashSet::from([person.to_string()])
}

// ---- when the calls are made ----

#[test]
fn a_box_not_set_up_for_it_makes_no_call_at_all() {
    let b = Box_::new("off");
    b.folder("mom");
    for keeper in [b.daemon(Mode::Off), Keeper::off()] {
        assert_eq!(keeper.protect_new("mom", &KEY_A), Ok(false));
        assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
        keeper.settle(|| panic!("the sessions are not even asked"));
        keeper.sweep(|| panic!("the sessions are not even asked"));
        assert_eq!(keeper.start(|| panic!("the sessions are not even asked")), Report::default());
    }
    let inner = b.kernel.0.lock().unwrap();
    assert_eq!((inner.adds, inner.removes, inner.policies.len()), (0, 0, 0));
}

#[test]
fn a_new_space_is_protected_closed_then_opened_by_its_person_and_closed_after_them() {
    let b = Box_::new("new");
    let dir = b.folder("mom");
    let keeper = b.daemon(Mode::On);
    assert_eq!(keeper.protect_new("mom", &KEY_A), Ok(true));
    assert_eq!(b.kernel.policy(&dir), Ok(Policy::V2(id_of(&KEY_A))));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent, "nobody is signed in with it yet");
    assert!(!keeper.counts_open("mom"));
    // Her device signs in and asks.
    assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
    // While she is signed in, a sign-out of someone else changes nothing for her.
    keeper.settle(|| only("mom"));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
    // Her last device is gone.
    keeper.settle(nobody);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent);
    assert!(!keeper.counts_open("mom") && !keeper.closing("mom"));
}

#[test]
fn two_devices_of_one_person_share_one_key_and_the_last_to_leave_closes() {
    let b = Box_::new("two");
    b.folder("mom");
    let keeper = b.daemon(Mode::Required);
    keeper.protect_new("mom", &KEY_A).unwrap();
    // The phone and the laptop, call after call: the kernel is given the key once.
    for _ in 0..50 {
        assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
    }
    assert_eq!(b.kernel.adds(), 2, "once to protect, once to open");
    // The phone signs out: the laptop is still there.
    keeper.settle(|| only("mom"));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
    assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
    // The laptop too.
    keeper.settle(nobody);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent);
}

#[test]
fn a_device_that_was_just_signed_out_does_not_open_the_folder_again() {
    let b = Box_::new("gone");
    b.folder("mom");
    let keeper = b.daemon(Mode::On);
    keeper.protect_new("mom", &KEY_A).unwrap();
    keeper.hold("mom", &KEY_A, || true).unwrap();
    keeper.settle(nobody);
    // A call of hers that was already on its way when she was signed out.
    let before = b.kernel.adds();
    assert!(keeper.hold("mom", &KEY_A, || false).is_err());
    assert_eq!(b.kernel.adds(), before, "the kernel was not given the key");
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent);
}

#[test]
fn a_key_that_is_not_the_folders_is_refused_before_the_kernel_sees_it() {
    let b = Box_::new("wrong");
    b.folder("mom");
    b.folder("dad");
    let keeper = b.daemon(Mode::On);
    keeper.protect_new("mom", &KEY_A).unwrap();
    keeper.protect_new("dad", &KEY_B).unwrap();
    let before = b.kernel.adds();
    assert!(keeper.hold("mom", &KEY_B, || true).is_err(), "dad's key does not open mom's folder");
    assert_eq!(b.kernel.adds(), before);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent);
    assert_eq!(b.kernel.state(&KEY_B), KeyState::Absent);
    // And a name that is not a person's folder names nothing.
    for bad in ["", "..", "../Shared", "a/b", "Mom", ".castle"] {
        assert!(keeper.hold(bad, &KEY_A, || true).is_err(), "{bad:?}");
        assert!(keeper.protect_new(bad, &KEY_A).is_err(), "{bad:?}");
    }
}

#[test]
fn a_file_still_open_keeps_the_folder_closing_until_it_is_let_go() {
    let b = Box_::new("busy");
    b.folder("mom");
    let keeper = b.daemon(Mode::On);
    keeper.protect_new("mom", &KEY_A).unwrap();
    keeper.hold("mom", &KEY_A, || true).unwrap();
    // A film is still streaming when she signs out.
    b.kernel.busy(&KEY_A, true);
    keeper.settle(nobody);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::HalfRemoved, "the key is out; only the open file stays readable");
    assert!(keeper.closing("mom") && !keeper.counts_open("mom"));
    // Asked again while it still plays: still closing.
    keeper.sweep(nobody);
    assert!(keeper.closing("mom"));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::HalfRemoved);
    // The stream ends; the next sweep finishes it.
    b.kernel.busy(&KEY_A, false);
    keeper.sweep(nobody);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent);
    assert!(!keeper.closing("mom"));
}

#[test]
fn signing_in_again_while_a_folder_is_still_closing_opens_it_whole() {
    let b = Box_::new("back");
    b.folder("mom");
    let keeper = b.daemon(Mode::On);
    keeper.protect_new("mom", &KEY_A).unwrap();
    keeper.hold("mom", &KEY_A, || true).unwrap();
    b.kernel.busy(&KEY_A, true);
    keeper.settle(nobody);
    assert!(keeper.closing("mom"));
    assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
    assert!(!keeper.closing("mom"));
    // The sweep that follows must not take it out from under her.
    b.kernel.busy(&KEY_A, false);
    keeper.sweep(|| only("mom"));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
}

#[test]
fn after_a_restart_of_the_daemon_what_nobody_is_signed_in_for_is_closed() {
    let b = Box_::new("restart");
    b.folder("mom");
    b.folder("dad");
    std::fs::write(b.folder("owner").join("old.txt"), "from before").unwrap();
    let first = b.daemon(Mode::On);
    first.protect_new("mom", &KEY_A).unwrap();
    first.protect_new("dad", &KEY_B).unwrap();
    first.hold("mom", &KEY_A, || true).unwrap();
    first.hold("dad", &KEY_B, || true).unwrap();
    drop(first);
    // The daemon alone restarted: both keys are still in the kernel. Mom's device is still
    // signed in (sessions are kept on disk); dad's session ran out meanwhile.
    let second = b.daemon(Mode::On);
    let report = second.start(|| only("mom"));
    assert_eq!(report.protected, ["dad", "mom"]);
    assert_eq!(report.plain, ["owner"]);
    assert_eq!(report.closed, ["dad"]);
    assert_eq!(report.problem, None);
    assert_eq!(b.kernel.state(&KEY_B), KeyState::Absent);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
    // Mom's next call finds it open, and her sign-out closes it though this daemon never opened it.
    assert_eq!(second.hold("mom", &KEY_A, || true), Ok(()));
    second.settle(nobody);
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Absent);
}

#[test]
fn after_a_restart_of_the_computer_a_device_still_signed_in_opens_its_folder_again() {
    let b = Box_::new("reboot");
    b.folder("mom");
    let first = b.daemon(Mode::Required);
    first.protect_new("mom", &KEY_A).unwrap();
    first.hold("mom", &KEY_A, || true).unwrap();
    drop(first);
    b.kernel.0.lock().unwrap().keys.clear(); // the kernel starts empty
    let second = b.daemon(Mode::Required);
    assert!(second.start(|| only("mom")).closed.is_empty());
    assert_eq!(second.hold("mom", &KEY_A, || true), Ok(()));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
}

#[test]
fn a_key_taken_out_by_hand_at_the_box_is_put_back_on_the_next_call_after_a_sweep() {
    let b = Box_::new("by-hand");
    b.folder("mom");
    let keeper = b.daemon(Mode::On);
    keeper.protect_new("mom", &KEY_A).unwrap();
    keeper.hold("mom", &KEY_A, || true).unwrap();
    b.kernel.0.lock().unwrap().keys.clear(); // castle-fscrypt lock, or the drive was taken out and put back
    keeper.sweep(|| only("mom"));
    assert!(!keeper.counts_open("mom"));
    assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
}

#[test]
fn a_folder_that_had_files_is_left_as_it_is_when_on_and_shut_when_required() {
    let b = Box_::new("legacy");
    std::fs::write(b.folder("owner").join("old.txt"), "from before").unwrap();
    // On: the box keeps working for the people who were there before.
    let on = b.daemon(Mode::On);
    assert_eq!(on.protect_new("owner", &KEY_A), Ok(false));
    assert_eq!(on.hold("owner", &KEY_A, || true), Ok(()));
    assert_eq!(on.hold("owner", &KEY_A, || true), Ok(()));
    // Required: nothing unprotected opens, and no space is made over files.
    let required = b.daemon(Mode::Required);
    assert!(required.protect_new("owner", &KEY_A).unwrap_err().contains("Move what is in it"));
    assert!(required.hold("owner", &KEY_A, || true).unwrap_err().contains("shut"));
    assert_eq!(b.kernel.adds(), 0, "the kernel was never given a key for it");
    assert_eq!(std::fs::read_to_string(b.people.join("owner/old.txt")).unwrap(), "from before");
    // Emptied by its person, the folder is protected the next time their device asks.
    std::fs::remove_file(b.people.join("owner/old.txt")).unwrap();
    assert_eq!(required.hold("owner", &KEY_A, || true), Ok(()));
    assert_eq!(b.kernel.policy(&b.people.join("owner")), Ok(Policy::V2(id_of(&KEY_A))));
    assert_eq!(b.kernel.state(&KEY_A), KeyState::Present);
}

#[test]
fn a_space_made_before_the_box_was_set_up_is_protected_on_first_use_while_still_empty() {
    let b = Box_::new("late");
    let dir = b.folder("mom");
    let keeper = b.daemon(Mode::On);
    assert_eq!(keeper.hold("mom", &KEY_A, || true), Ok(()));
    assert_eq!(b.kernel.policy(&dir), Ok(Policy::V2(id_of(&KEY_A))));
    assert!(keeper.counts_open("mom"));
    // And a folder that was never made is made here, empty, and protected before anything is in it.
    assert_eq!(keeper.hold("dad", &KEY_B, || true), Ok(()));
    assert_eq!(b.kernel.policy(&b.people.join("dad")), Ok(Policy::V2(id_of(&KEY_B))));
}

#[test]
fn a_box_that_cannot_protect_makes_no_new_space_and_shuts_what_is_required() {
    let b = Box_::new("cannot");
    b.folder("mom");
    b.kernel.0.lock().unwrap().unsupported = true;
    // On: no new space without the layer; a space that is already there keeps working.
    let on = b.daemon(Mode::On);
    assert!(on.protect_new("mom", &KEY_A).unwrap_err().contains("was not made"));
    assert_eq!(on.hold("mom", &KEY_A, || true), Ok(()));
    assert!(on.start(nobody).problem.is_some());
    // Required: shut.
    let required = b.daemon(Mode::Required);
    assert!(required.protect_new("mom", &KEY_A).is_err());
    assert!(required.hold("mom", &KEY_A, || true).is_err());
    assert_eq!(b.kernel.adds(), 0);
}

#[test]
fn an_earlier_accounts_locked_folder_is_not_taken_over() {
    let b = Box_::new("earlier");
    let dir = b.folder("mom");
    let keeper = b.daemon(Mode::On);
    keeper.protect_new("mom", &KEY_A).unwrap();
    // Mom was removed and someone with the same name is added: another space key.
    assert!(keeper.protect_new("mom", &KEY_B).unwrap_err().contains("earlier account"));
    assert_eq!(b.kernel.policy(&dir), Ok(Policy::V2(id_of(&KEY_A))));
    assert_eq!(b.kernel.state(&KEY_B), KeyState::Absent);
}

#[test]
fn many_devices_signing_in_and_out_at_once_end_with_exactly_the_signed_in_open() {
    let b = Box_::new("race");
    let people = ["mom", "dad", "ana", "leo"];
    let keys: Vec<Key> = (0..people.len()).map(|i| [10 + i as u8; 32]).collect();
    let keeper = Arc::new(b.daemon(Mode::Required));
    for (person, key) in people.iter().zip(&keys) {
        b.folder(person);
        keeper.protect_new(person, key).unwrap();
    }
    // Who is signed in, as sessions.rs would answer.
    let live: Arc<Mutex<HashSet<String>>> = Arc::default();
    let threads: Vec<_> = (0..8)
        .map(|t| {
            let (keeper, live, keys) = (keeper.clone(), live.clone(), keys.clone());
            std::thread::spawn(move || {
                for round in 0..400usize {
                    let i = (t * 7 + round * 13) % people.len();
                    let person = people[i];
                    match (t + round) % 3 {
                        // A device signs in, then makes a call.
                        0 => {
                            live.lock().unwrap().insert(person.to_string());
                            let _ = keeper.hold(person, &keys[i], || live.lock().unwrap().contains(person));
                        }
                        // A device makes a call; it may have been signed out a moment ago.
                        1 => {
                            let opened = keeper.hold(person, &keys[i], || live.lock().unwrap().contains(person));
                            if opened.is_err() {
                                assert!(!keeper.counts_open(person) || live.lock().unwrap().contains(person));
                            }
                        }
                        // A device signs out.
                        _ => {
                            live.lock().unwrap().remove(person);
                            keeper.settle(|| live.lock().unwrap().clone());
                        }
                    }
                }
            })
        })
        .collect();
    for thread in threads {
        thread.join().unwrap();
    }
    // Everything has stopped. One last look, as the sweep would take.
    keeper.settle(|| live.lock().unwrap().clone());
    let live = live.lock().unwrap().clone();
    for (person, key) in people.iter().zip(&keys) {
        if live.contains(*person) {
            // Signed in: open, or opened by their next call; never shut against them.
            assert_eq!(keeper.hold(person, key, || true), Ok(()));
            assert_eq!(b.kernel.state(key), KeyState::Present, "{person}");
        } else {
            assert_eq!(b.kernel.state(key), KeyState::Absent, "{person} has no device signed in and must be closed");
            assert!(!keeper.counts_open(person));
        }
    }
}

// ---- with the accounts (people.rs) ----

fn people_at(b: &Box_) -> crate::people::People {
    let people = crate::people::People::open(b.top.join("people.json"));
    people.add("Mom", "first-password-1", crate::people::MEMBER).unwrap();
    b.folder("mom");
    people
}

#[test]
fn choosing_a_password_makes_the_space_protected_and_the_recovery_key_opens_it_too() {
    let b = Box_::new("accounts");
    let people = people_at(&b);
    let keeper = b.daemon(Mode::Required);
    let recovery = set_password(&keeper, &people, "mom", "first-password-1", "mom-password-1").unwrap().expect("a new space shows its recovery key");
    let Ok(Policy::V2(on_disk)) = b.kernel.policy(&b.people.join("mom")) else { panic!("her folder was not protected") };
    // Signing in with the password gives the key that opens it.
    let (person, key) = people.sign_in("mom", "mom-password-1").unwrap();
    let key = key.unwrap();
    assert!(person.sealed);
    assert_eq!(id_of(&key), on_disk);
    assert_eq!(keeper.hold("mom", &key, || true), Ok(()));
    keeper.settle(nobody);
    // Changing the password changes nothing in the kernel or on disk.
    assert_eq!(set_password(&keeper, &people, "mom", "mom-password-1", "mom-password-2"), Ok(None));
    assert_eq!(b.kernel.policy(&b.people.join("mom")), Ok(Policy::V2(on_disk)));
    // The password is forgotten: the recovery key sets a new one, and the same space opens.
    people.recover("mom", &recovery, "mom-password-3").unwrap();
    let (_, recovered) = people.sign_in("mom", "mom-password-3").unwrap();
    assert_eq!(recovered, Some(key));
    assert_eq!(keeper.hold("mom", &recovered.unwrap(), || true), Ok(()));
    assert_eq!(b.kernel.state(&key), KeyState::Present);
}

#[test]
fn a_space_that_cannot_be_protected_is_not_made_and_the_password_stays() {
    let b = Box_::new("refused");
    let people = people_at(&b);
    let keeper = b.daemon(Mode::On);
    b.kernel.0.lock().unwrap().refuse_policy = true;
    let refused = set_password(&keeper, &people, "mom", "first-password-1", "mom-password-1").unwrap_err();
    assert!(refused.contains("was not made"), "{refused}");
    let mom = people.get("mom").unwrap();
    assert!(!mom.sealed && mom.first_password, "no space, and still on her first password");
    assert!(people.sign_in("mom", "first-password-1").is_ok());
    assert!(people.sign_in("mom", "mom-password-1").is_err());
    let inner = b.kernel.0.lock().unwrap();
    assert!(inner.keys.is_empty(), "no key was left in the kernel");
    assert!(inner.policies.is_empty());
}

#[test]
fn a_space_that_could_not_be_kept_leaves_no_folder_locked_under_a_lost_key() {
    let b = Box_::new("unsaved");
    // The people file cannot be written: its folder is a file.
    std::fs::write(b.top.join("in-the-way"), "").unwrap();
    let people = crate::people::People::open(b.top.join("in-the-way").join("people.json"));
    let dir = b.folder("owner");
    let keeper = b.daemon(Mode::On);
    assert!(set_password(&keeper, &people, crate::people::OWNER, "", "owner-password-1").is_err());
    assert!(dir.is_dir() && is_empty(&dir));
    assert!(b.kernel.0.lock().unwrap().keys.is_empty());
    // Where a folder made again is told from the one before (the fake cannot, on Windows).
    #[cfg(unix)]
    assert_eq!(b.kernel.policy(&dir), Ok(Policy::Plain), "the folder was made again, plain");
}

// ---- with the box itself (main.rs): the calls a signed-in device makes ----

#[tokio::test]
async fn a_signed_in_devices_calls_open_the_folder_and_its_sign_out_closes_it() {
    let b = Box_::new("box");
    let mut st = crate::wallet::tests::test_box(&b.top);
    let people_dir = st.root.join(crate::PEOPLE_DIR);
    std::fs::create_dir_all(people_dir.join("mom")).unwrap();
    Arc::get_mut(&mut st).expect("the test box is not shared yet").fscrypt = Keeper::with(Mode::Required, people_dir.clone(), Box::new(b.kernel.clone()));
    st.people.add("Mom", "first-password-1", crate::people::MEMBER).unwrap();
    set_password(&st.fscrypt, &st.people, "mom", "first-password-1", "mom-password-1").unwrap();
    let (_, key) = st.people.sign_in("mom", "mom-password-1").unwrap();
    let key = key.unwrap();
    assert_eq!(b.kernel.state(&key), KeyState::Absent, "signing in is not yet a call of the device");

    // Two devices of hers.
    let phone = st.sessions.start("phone", "mom", Some(&key)).unwrap();
    let laptop = st.sessions.start("laptop", "mom", Some(&key)).unwrap();
    let call = |secret: &str| {
        let (caller, space) = crate::caller_of(&st, secret)?;
        crate::who_of(&st, &caller, space, false)
    };
    let who = call(&phone.secret).unwrap();
    assert!(who.shut.is_none());
    assert_eq!(crate::space_key_for(&who, "People/mom/a.jpg").unwrap(), Some(key));
    assert_eq!(b.kernel.state(&key), KeyState::Present);
    assert!(call(&laptop.secret).unwrap().shut.is_none());

    // The phone signs out, as the box does it: the laptop keeps the folder open.
    st.sessions.end(&phone.view.id).unwrap();
    st.end_links_of(&phone.view.id);
    assert_eq!(b.kernel.state(&key), KeyState::Present);
    assert!(call(&phone.secret).is_none(), "the phone's session opens nothing now");
    // The laptop too: closed.
    st.sessions.end(&laptop.view.id).unwrap();
    st.end_links_of(&laptop.view.id);
    assert_eq!(b.kernel.state(&key), KeyState::Absent);

    // The Owner with the box token carries no space key: nothing is opened for it.
    let token = st.token.read().unwrap().clone();
    let (caller, space) = crate::caller_of(&st, &token).unwrap();
    assert!(crate::who_of(&st, &caller, space, false).unwrap().shut.is_none());
    assert_eq!(b.kernel.adds(), 2, "once to protect, once for her two devices together");

    // A folder that could not be opened shuts her private space for that call, with the
    // reason, and nothing else of hers.
    let again = st.sessions.start("phone", "mom", Some(&key)).unwrap();
    b.kernel.0.lock().unwrap().unsupported = true;
    let who = call(&again.secret).unwrap();
    assert!(who.shut.is_some());
    let refused = crate::space_key_for(&who, "People/mom/a.jpg").unwrap_err();
    assert_eq!(refused.0, axum::http::StatusCode::FORBIDDEN);
    assert_eq!(crate::space_key_for(&who, "Shared/a.jpg").unwrap(), None);
    assert_eq!(b.kernel.state(&key), KeyState::Absent);
}

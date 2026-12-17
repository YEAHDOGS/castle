//! What a session that ended, or was shut, may still do: nothing. And what the recovery key is
//! asked for: only when it is needed. Everything here is made up, in a scratch folder that is
//! removed afterwards.

use super::*;

const PIN_1: &str = "48213";
const PIN_2: &str = "70356";
const A: &str = "session-a";
const B: &str = "session-b";

struct Vault(PathBuf);

impl Vault {
    fn new() -> Self {
        let dir = std::env::temp_dir().join(format!("castled-lock-privacy-{}", random_hex(8)));
        std::fs::create_dir_all(&dir).unwrap();
        Self(dir)
    }

    fn file(&self, name: &str) -> PathBuf {
        self.0.join(META_DIR).join(DIR).join(name)
    }
}

impl Drop for Vault {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.0);
    }
}

fn new_lock(vault: &Vault) -> Lock {
    Lock::open_with(&vault.0, Settings { cost: Cost { m_cost: 64, t_cost: 1, p_cost: 1 }, ..Settings::default() })
}

/// Set up with PIN_1 and shut, with its recovery key.
fn set_up(vault: &Vault) -> (Lock, String) {
    let lock = new_lock(vault);
    let begun = lock.begin_setup(OWNER, A, PIN_1).unwrap();
    let recovery = begun.recovery_key.clone();
    lock.confirm_setup(OWNER, A, &begun.pending_id, &recovery).unwrap();
    (lock, recovery)
}

/// Runs `call` up to where it waits for its turn, then `meanwhile`, then lets it go on.
fn during<T: Send>(lock: &Lock, call: impl FnOnce() -> T + Send, meanwhile: impl FnOnce()) -> T {
    let gate = lock.gate();
    std::thread::scope(|threads| {
        let running = threads.spawn(call);
        let late = Instant::now() + Duration::from_secs(2);
        while lock.memory().unlocking.is_empty() && Instant::now() < late {
            std::thread::sleep(Duration::from_millis(1));
        }
        meanwhile();
        drop(gate);
        running.join().unwrap()
    })
}

type Shut = (&'static str, fn(&Lock));

/// Every way a session is shut from outside.
fn shuts() -> [Shut; 4] {
    [
        ("shut here", |lock| {
            lock.lock_session(A);
        }),
        ("signed out", |lock| lock.end_session(A)),
        ("shut everywhere", |lock| {
            lock.lock_all();
        }),
        ("found signed out", |lock| {
            lock.keep_only(|session| session != A);
        }),
    ]
}

#[test]
fn a_set_up_does_not_outlive_the_session_that_began_it() {
    for (how, shut) in shuts() {
        let vault = Vault::new();
        let lock = new_lock(&vault);
        let begun = during(&lock, || lock.begin_setup(OWNER, A, PIN_1).map(drop), || shut(&lock));
        assert_eq!(begun, Err(LockError::SetupExpired), "{how}");
        assert!(lock.memory().pending.is_none(), "{how}: no recovery key is left in memory");
        assert!(lock.memory().unlocking.is_empty(), "{how}");
    }
    // Another device's end is not this one's.
    let vault = Vault::new();
    let lock = new_lock(&vault);
    during(&lock, || lock.begin_setup(OWNER, A, PIN_1).map(drop), || lock.end_session(B)).unwrap();
    assert!(lock.memory().pending.is_some() && lock.memory().unlocking.is_empty());
}

/// A set-up that could not be written is kept to try again, but not once its session ended.
#[test]
fn a_set_up_that_failed_comes_back_only_to_a_session_still_there() {
    for ended in [false, true] {
        let vault = Vault::new();
        let lock = new_lock(&vault);
        let begun = lock.begin_setup(OWNER, A, PIN_1).unwrap();
        // A file where Lock's folder goes: nothing can be written there.
        std::fs::create_dir_all(vault.0.join(META_DIR)).unwrap();
        std::fs::write(vault.0.join(META_DIR).join(DIR), b"in the way").unwrap();
        let confirm = || lock.confirm_setup(OWNER, A, &begun.pending_id, &begun.recovery_key);
        if ended {
            // As `confirm_setup` does it, with the session ending in the middle.
            let writing = lock.begin(A);
            let pending = lock.memory().pending.take().unwrap();
            lock.end_session(A);
            lock.put_back(&writing, pending);
            drop(writing);
            assert!(lock.memory().pending.is_none(), "its recovery key went with the session");
            assert_eq!(confirm(), Err(LockError::SetupExpired));
        } else {
            assert_eq!(confirm(), Err(LockError::Storage));
            std::fs::remove_file(vault.0.join(META_DIR).join(DIR)).unwrap();
            confirm().unwrap();
            lock.unlock(OWNER, A, PIN_1).unwrap();
        }
        assert!(lock.memory().unlocking.is_empty());
    }
}

#[test]
fn a_session_that_ended_sets_no_new_pin() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault);
    for (how, shut) in shuts() {
        for by_recovery in [false, true] {
            let before = std::fs::read(vault.file(HEADER_FILE)).unwrap();
            let set = || if by_recovery { lock.recover(OWNER, A, &recovery, PIN_2) } else { lock.change(OWNER, A, PIN_1, PIN_2) };
            assert_eq!(during(&lock, set, || shut(&lock)), Err(LockError::Locked), "{how}, by the recovery key: {by_recovery}");
            assert!(std::fs::read(vault.file(HEADER_FILE)).unwrap() == before, "{how}: the header is as it was");
            assert!(lock.memory().unlocking.is_empty());
        }
    }
    assert_eq!(lock.unlock(OWNER, B, PIN_2), Err(LockError::WrongPassphrase));
    lock.unlock(OWNER, B, PIN_1).unwrap();

    // One that did not end still sets it, while another device does.
    during(&lock, || lock.change(OWNER, A, PIN_1, PIN_2), || lock.end_session(B)).unwrap();
    lock.unlock(OWNER, A, PIN_2).unwrap();
    during(&lock, || lock.recover(OWNER, A, &recovery, PIN_1), || lock.end_session(B)).unwrap();
    assert_eq!(lock.list(OWNER, A, ""), Err(LockError::Locked));
    lock.unlock(OWNER, A, PIN_1).unwrap();
    assert!(lock.memory().unlocking.is_empty());
}

/// A refused change shuts nobody else out, and forgets no wrong tries.
#[test]
fn a_new_pin_that_was_not_kept_changes_nothing_else() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault);
    lock.unlock(OWNER, B, PIN_1).unwrap();
    lock.memory().tries = Tries { failed: 3, until_unix: 0 };
    let recovered = during(&lock, || lock.recover(OWNER, A, &recovery, PIN_2), || lock.end_session(A));
    assert_eq!(recovered, Err(LockError::Locked));
    assert_eq!(lock.memory().tries.failed, 3);
    assert_eq!(lock.list(OWNER, B, ""), Ok(vec![]), "B's stays open");
}

/// Names read for a session are not handed on once it was shut meanwhile.
#[test]
fn names_read_while_it_was_shut_are_not_answered() {
    let vault = Vault::new();
    let (lock, _) = set_up(&vault);
    for (how, shut) in shuts() {
        lock.unlock(OWNER, A, PIN_1).unwrap();
        // Past `enter`, and waiting for the list of files.
        let writing = lock.tree.write().unwrap();
        let answer = std::thread::scope(|threads| {
            let pass = lock.enter(OWNER, A).unwrap();
            let (key_made, made) = std::sync::mpsc::channel();
            let lock = &lock;
            let reading = threads.spawn(move || {
                let before = lock.memory().open[A].used.steady;
                key_made.send(before).unwrap();
                lock.manifest(&pass).map(drop)
            });
            let before = made.recv().unwrap();
            let late = Instant::now() + Duration::from_secs(2);
            // `manifest` has its key once this counted as a use.
            while lock.memory().open[A].used.steady == before && Instant::now() < late {
                std::thread::sleep(Duration::from_millis(1));
            }
            shut(lock);
            drop(writing);
            reading.join().unwrap()
        });
        assert_eq!(answer, Err(LockError::Locked), "{how}");
    }
}

/// A moment's trouble reading the computer's secret is not the loss of it: nobody is sent for
/// their recovery key by it.
#[test]
fn only_a_lost_secret_asks_for_the_recovery_key() {
    let vault = Vault::new();
    let (lock, _) = set_up(&vault);
    let path = vault.0.join(META_DIR).join(DEVICE_FILE);
    let kept = std::fs::read(&path).unwrap();
    assert!(!lock.status(OWNER, A).unwrap().recovery_only);

    std::fs::remove_file(&path).unwrap();
    assert!(lock.status(OWNER, A).unwrap().recovery_only, "gone");
    std::fs::write(&path, to_hex(&[7u8; KEY])).unwrap();
    assert!(lock.status(OWNER, A).unwrap().recovery_only, "another computer's");

    // There, and it cannot be read just now.
    std::fs::remove_file(&path).unwrap();
    std::fs::create_dir(&path).unwrap();
    assert!(!lock.status(OWNER, A).unwrap().recovery_only);
    assert_eq!(lock.unlock(OWNER, A, PIN_1), Err(LockError::Storage));
    assert_eq!(lock.memory().tries.failed, 0, "and it is not a wrong try");

    std::fs::remove_dir(&path).unwrap();
    std::fs::write(&path, kept).unwrap();
    lock.unlock(OWNER, A, PIN_1).unwrap();
}

/// What the module's own words say of a new PIN: the keys under it stay the same. An older
/// header put back opens with the older PIN. This pins down a known limit, not a promise.
#[test]
fn an_older_header_put_back_opens_with_the_older_pin() {
    let vault = Vault::new();
    let (lock, recovery) = set_up(&vault);
    let older = std::fs::read(vault.file(HEADER_FILE)).unwrap();
    lock.change(OWNER, A, PIN_1, PIN_2).unwrap();
    assert_eq!(lock.unlock(OWNER, A, PIN_1), Err(LockError::WrongPassphrase));
    std::fs::write(vault.file(HEADER_FILE), older).unwrap();
    lock.unlock(OWNER, A, PIN_1).unwrap();
    // And the recovery key is the same one, before and after.
    lock.recover(OWNER, A, &recovery, PIN_2).unwrap();
    lock.recover(OWNER, A, &recovery, PIN_1).unwrap();
}

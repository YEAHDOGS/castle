//! Master: the switch that shows the box's administrative storage.
//!
//! The Owner always has it, on every device, with no switch (owner's decision, 2026-12-09:
//! "the owner needs full access to everything on the castle unit by default").
//!
//! By default everyone else sees only their own files and what was shared
//! with them: their own space, Shared, the shared spaces they are in. The rest of the vault,
//! the computer's drives, the cloud bucket and where the vault lives are administrative
//! storage, and stay closed until Master is on.
//!
//! Two things must both be true, on the box, on every request:
//!
//! 1. **The person may.** The Owner always may. Anyone else only while the Owner's grant
//!    stands (people.rs, `master`); a role gives nothing, an admin's included. Only the Owner
//!    grants and takes back, and a grant cannot be passed on.
//! 2. **This device turned it on.** Master is switched on for one session (one signed-in
//!    device) with the person's password, lasts LASTS at most, and is kept here in memory
//!    only: a restart of the box turns it off everywhere.
//!
//! A session belongs to one person for good (sessions.rs), so signing in as someone else is
//! another session, with Master off. Taking a grant back also forgets every switch that
//! person had on, so giving it again later does not quietly bring one back.
//!
//! Master never opens another person's own space or a shared space the asker is not in:
//! those belong to their people, whoever asks (main.rs, `may_open`).

use std::collections::HashMap;
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

/// Master turns itself off this long after it was turned on.
pub const LASTS: Duration = Duration::from_secs(12 * 60 * 60);
/// Whoever holds the box token (the box's own key, never a device's) says so on each call
/// that needs Master: `X-Castle-Master: on`. There is no session to keep a switch for.
pub const HEADER: &str = "x-castle-master";

struct On {
    person: String,
    /// When it turns itself off, in ms.
    until: u64,
}

#[derive(Default)]
pub struct Master {
    /// session id -> the switch that session turned on
    on: Mutex<HashMap<String, On>>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

impl Master {
    /// Turns Master on for one session of one person. Answers when it turns itself off.
    pub fn enable(&self, session: &str, person: &str) -> u64 {
        self.enable_until(session, person, now_ms() + LASTS.as_millis() as u64)
    }

    fn enable_until(&self, session: &str, person: &str, until: u64) -> u64 {
        if session.is_empty() {
            return 0;
        }
        if let Ok(mut on) = self.on.lock() {
            let now = now_ms();
            on.retain(|_, o| o.until > now);
            on.insert(session.to_string(), On { person: person.to_string(), until });
        }
        until
    }

    /// When this session's switch turns itself off, if it is on now and was turned on by
    /// `person`. The caller still checks that the person may (people.rs) on every request.
    pub fn until(&self, session: &str, person: &str) -> Option<u64> {
        let on = self.on.lock().ok()?;
        let found = on.get(session)?;
        (found.person == person && found.until > now_ms()).then_some(found.until)
    }

    /// Turns it off for one session. True when it was on.
    pub fn disable(&self, session: &str) -> bool {
        self.on.lock().is_ok_and(|mut on| on.remove(session).is_some())
    }

    /// Turns it off on every device of one person: their grant was taken back, their password
    /// changed, or they were removed. Answers the sessions that had it on.
    pub fn disable_person(&self, person: &str) -> Vec<String> {
        let Ok(mut on) = self.on.lock() else { return Vec::new() };
        let gone: Vec<String> = on.iter().filter(|(_, o)| o.person == person).map(|(s, _)| s.clone()).collect();
        for session in &gone {
            on.remove(session);
        }
        gone
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_switch_belongs_to_one_session_of_one_person() {
        let m = Master::default();
        assert!(m.until("s1", "owner").is_none());
        assert!(m.enable("s1", "owner") > now_ms());
        assert!(m.until("s1", "owner").is_some());
        // Another device of the same person, and the same session read as someone else.
        assert!(m.until("s2", "owner").is_none());
        assert!(m.until("s1", "mom").is_none());
        assert!(m.disable("s1") && !m.disable("s1"));
        assert!(m.until("s1", "owner").is_none());
        // The box token has no session: nothing is kept for it.
        assert_eq!(m.enable("", "owner"), 0);
        assert!(m.until("", "owner").is_none());
    }

    #[test]
    fn it_turns_itself_off_and_goes_with_the_person() {
        let m = Master::default();
        m.enable_until("old", "mom", now_ms() - 1);
        assert!(m.until("old", "mom").is_none());
        m.enable("a", "mom");
        m.enable("b", "mom");
        m.enable("c", "owner");
        let mut gone = m.disable_person("mom");
        gone.sort();
        assert_eq!(gone, ["a", "b"]);
        assert!(m.until("a", "mom").is_none() && m.until("b", "mom").is_none());
        assert!(m.until("c", "owner").is_some());
    }
}

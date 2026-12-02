//! When Castle last used each docked phone from afar: a tap, swipe, key or typing sent from
//! Docked phones > Screen, or its tasks started or stopped. Android's own "last touched"
//! (`touched_ago`) cannot tell a finger on the glass from a tap Castle sent over the cable;
//! this record can, so the app says which it was.
//!
//! Kept in the box's own folder (`docked-used.json`), so it outlives a restart. It holds the
//! moment and the kind of thing done, never what was typed or where it was tapped.

use std::{
    collections::BTreeMap,
    path::PathBuf,
    sync::Mutex,
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use super::{Action, Phone};

/// The most phones remembered; the longest unused are dropped first.
const MAX_PHONES: usize = 64;
/// A person's touch Android reports this close to a use from Castle was that use. Android
/// says how long ago in whole seconds, and the record is written after adb returns.
const SAME_TOUCH_MS: u64 = 3000;

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct Mark {
    /// Milliseconds since 1970.
    pub at: u64,
    /// "tap", "typing", "tasks started", ...
    pub how: String,
}

pub struct Used {
    file: PathBuf,
    lock: Mutex<()>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The kind of thing an input was, in words for the app.
pub fn how(action: &Action) -> &'static str {
    match action {
        Action::Tap { .. } => "tap",
        Action::LongPress { .. } => "long press",
        Action::Swipe { .. } => "swipe",
        Action::Key { .. } => "key",
        Action::Text { .. } => "typing",
    }
}

impl Used {
    pub fn new(file: PathBuf) -> Self {
        Self { file, lock: Mutex::new(()) }
    }

    fn all(&self) -> BTreeMap<String, Mark> {
        std::fs::read(&self.file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    /// Notes that Castle just used this phone. A record that cannot be written is let go:
    /// the use itself already happened.
    pub fn mark(&self, serial: &str, how: &str) {
        self.mark_at(serial, how, now_ms());
    }

    fn mark_at(&self, serial: &str, how: &str, at: u64) {
        let _one_writer = self.lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut all = self.all();
        all.insert(serial.to_string(), Mark { at, how: how.to_string() });
        while all.len() > MAX_PHONES {
            let Some(oldest) = all.iter().min_by_key(|(_, m)| m.at).map(|(s, _)| s.clone()) else { break };
            all.remove(&oldest);
        }
        if let Some(dir) = self.file.parent() {
            let _ = std::fs::create_dir_all(dir);
        }
        let tmp = self.file.with_extension("json.tmp");
        if std::fs::write(&tmp, serde_json::to_vec_pretty(&all).unwrap_or_default()).is_ok() {
            let _ = std::fs::rename(&tmp, &self.file);
        }
    }

    /// Adds Castle's last use to each phone, and whether Android's last touch was that use.
    pub fn fill(&self, phones: &mut [Phone]) {
        fill_at(&self.all(), phones, now_ms());
    }
}

fn fill_at(all: &BTreeMap<String, Mark>, phones: &mut [Phone], now: u64) {
    for phone in phones {
        let Some(mark) = all.get(&phone.id) else { continue };
        phone.used_at = Some(mark.at);
        phone.used_how = Some(mark.how.clone());
        phone.touched_by_castle = phone.touched_ago.map(|ago| {
            let touched = now.saturating_sub(ago * 1000);
            touched.abs_diff(mark.at) <= SAME_TOUCH_MS
        });
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn phone(id: &str, touched_ago: Option<u64>) -> Phone {
        Phone { id: id.into(), touched_ago, ..Phone::default() }
    }

    #[test]
    fn a_touch_at_the_moment_castle_used_the_phone_was_castle() {
        let now = 1_800_000_000_000;
        let all = BTreeMap::from([("A1".to_string(), Mark { at: now - 61_500, how: "tap".into() })]);
        let mut phones = [phone("A1", Some(61)), phone("B2", Some(5))];
        fill_at(&all, &mut phones, now);
        assert_eq!((phones[0].used_at, phones[0].used_how.as_deref(), phones[0].touched_by_castle), (Some(now - 61_500), Some("tap"), Some(true)));
        // A phone Castle never used gets nothing.
        assert_eq!((phones[1].used_at, phones[1].touched_by_castle), (None, None));
    }

    #[test]
    fn a_later_touch_was_a_person() {
        let now = 1_800_000_000_000;
        let all = BTreeMap::from([("A1".to_string(), Mark { at: now - 600_000, how: "typing".into() })]);
        let mut phones = [phone("A1", Some(20)), phone("A1", None)];
        fill_at(&all, &mut phones, now);
        assert_eq!(phones[0].touched_by_castle, Some(false));
        // Android did not say when it was touched: unknown, not "a person".
        assert_eq!((phones[1].used_how.as_deref(), phones[1].touched_by_castle), (Some("typing"), None));
    }

    #[test]
    fn the_record_outlives_a_restart_and_keeps_the_newest_phones() {
        let dir = std::env::temp_dir().join(format!("castle-docked-used-{}", std::process::id()));
        let file = dir.join("docked-used.json");
        let used = Used::new(file.clone());
        for i in 0..(MAX_PHONES as u64 + 3) {
            used.mark_at(&format!("P{i:03}"), "tap", 1_000 + i);
        }
        used.mark_at("P001", "tasks started", 5_000);
        let again = Used::new(file);
        let all = again.all();
        assert_eq!(all.len(), MAX_PHONES);
        assert!(!all.contains_key("P000") && !all.contains_key("P002"), "the longest unused went first");
        assert_eq!(all["P001"], Mark { at: 5_000, how: "tasks started".into() }, "a phone used again is kept");
        let _ = std::fs::remove_dir_all(dir);
    }
}

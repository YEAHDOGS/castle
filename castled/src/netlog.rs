//! The network test log: every measurement taken in Network > Network test, kept on the host
//! so the tests from a phone on a ship, a laptop in a hotel and a computer at home are one
//! history, read from any of them.
//!
//! Two words are used the same way everywhere here. A Castle **client** is the app on a device
//! (phone, laptop, browser). The Castle **host** is the computer that keeps the data and runs
//! this program. There are three tests (app/src/lib/network-test.js), and `test.kind` says
//! which: `client` measures a client's connection to the host; `internet` measures only the
//! network a client is on; `host` measures the host's own line to the internet.
//!
//! One file in the vault's own folder, `network-tests.jsonl`, one test per line, oldest first:
//!
//! ```json
//! {"savedAt":1798300000000,"person":"owner","test":{"kind":"client","at":1798299990000,"note":"deck 11"},"path":{"kind":"relay","relay":"dfw"}}
//! ```
//!
//! * `test` is what the client sent: which kind, when and where it was, the network it was on,
//!   and each leg's speeds. The host keeps it whole and reads nothing in it, so a newer client
//!   can measure more without the host changing. It must be a JSON object, and the whole line
//!   at most `MAX_TEST_BYTES`.
//! * `savedAt` is the host's clock when the test arrived. A test taken while the host could not
//!   be reached is sent later, so `test.at` (the client's clock) is when it was measured.
//! * `path` is how Tailscale carried that client to the host at that moment (tailnet.rs,
//!   `path_of`): straight, or through a relay and which one. When straight, its `endpoint` is
//!   the public address of the network the client was on. Absent for any other way in.
//!
//! The log is lines, never rewritten, except when it passes `MAX_KEPT` tests: then the oldest
//! quarter is dropped in one go. A line a power cut left half written is skipped when read, and
//! the next test starts a line of its own. The file is read as bytes: one bad byte spoils one
//! line, never the log.

use std::io::{Read, Seek, SeekFrom, Write};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

use serde_json::{Value, json};

/// The file, in the vault's own folder.
pub const FILE: &str = "network-tests.jsonl";
/// The largest test a client may send.
pub const MAX_TEST_BYTES: usize = 32 * 1024;
/// The most tests kept: five a day for ten years.
const MAX_KEPT: usize = 20_000;
/// How many one reading answers with unless asked for fewer.
pub const NEWEST_DEFAULT: usize = 200;
const NEWEST_MOST: usize = 5000;

pub struct Log {
    file: PathBuf,
    /// How many lines are in the file. Held for the length of every write.
    kept: Mutex<usize>,
}

/// The lines of a log, as bytes, without the empty ones.
fn lines(raw: &[u8]) -> impl DoubleEndedIterator<Item = &[u8]> {
    raw.split(|b| *b == b'\n').filter(|line| !line.iter().all(u8::is_ascii_whitespace))
}

impl Log {
    pub fn open(file: PathBuf) -> Self {
        let kept = std::fs::read(&file).map(|raw| lines(&raw).count()).unwrap_or(0);
        Self { file, kept: Mutex::new(kept) }
    }

    /// Keeps `test` as `person`'s, and answers the line as it was written.
    pub fn add(&self, person: &str, path: Option<Value>, test: Value) -> Result<Value, String> {
        if !test.is_object() {
            return Err("a network test is a JSON object".into());
        }
        let mut entry = json!({ "savedAt": now_ms(), "person": person, "test": test });
        if let Some(path) = path {
            entry["path"] = path;
        }
        let line = entry.to_string();
        if line.len() > MAX_TEST_BYTES {
            return Err("that network test is too large to keep".into());
        }
        // Nothing under the lock panics; a lock another thread died holding is still good.
        let mut kept = self.kept.lock().unwrap_or_else(|dead| dead.into_inner());
        let unwritten = |e: std::io::Error| format!("the network test could not be kept: {e}");
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(unwritten)?;
        }
        if *kept >= MAX_KEPT {
            let raw = std::fs::read(&self.file).map_err(unwritten)?;
            let all: Vec<&[u8]> = lines(&raw).collect();
            let newest = &all[all.len().saturating_sub(MAX_KEPT * 3 / 4)..];
            let scratch = self.file.with_extension("jsonl.new");
            let mut fresh = std::fs::File::create(&scratch).map_err(unwritten)?;
            for line in newest {
                fresh.write_all(line).and_then(|()| fresh.write_all(b"\n")).map_err(unwritten)?;
            }
            // On the disk before it takes the log's place: a power cut must not leave an empty log.
            fresh.sync_all().map_err(unwritten)?;
            std::fs::rename(&scratch, &self.file).map_err(unwritten)?;
            *kept = newest.len();
        }
        let mut file = std::fs::OpenOptions::new().create(true).read(true).append(true).open(&self.file).map_err(unwritten)?;
        // A line a power cut left half written is ended first, so this test is a line of its own.
        let mut last = [b'\n'];
        if file.seek(SeekFrom::End(-1)).is_ok() {
            file.read_exact(&mut last).map_err(unwritten)?;
        }
        let start = if last[0] == b'\n' { "" } else { "\n" };
        file.write_all(format!("{start}{line}\n").as_bytes()).map_err(unwritten)?;
        *kept += 1;
        Ok(entry)
    }

    /// The newest tests, newest first. A line that is not JSON (a write cut short) is skipped.
    /// Read without the lock: the log only grows by whole lines or is replaced whole.
    pub fn newest(&self, limit: usize) -> Vec<Value> {
        let raw = std::fs::read(&self.file).unwrap_or_default();
        lines(&raw).rev().filter_map(|line| serde_json::from_slice(line).ok()).take(limit.clamp(1, NEWEST_MOST)).collect()
    }
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-netlog-{name}-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        dir.join(FILE)
    }

    #[test]
    fn tests_are_kept_in_order_and_read_newest_first_after_a_restart() {
        let file = scratch("order");
        let log = Log::open(file.clone());
        log.add("owner", None, json!({ "at": 1, "note": "home" })).unwrap();
        let second = log.add("owner", Some(json!({ "kind": "relay", "relay": "dfw" })), json!({ "at": 2, "note": "deck 11" })).unwrap();
        assert_eq!(second["person"], "owner");
        assert_eq!(second["path"]["relay"], "dfw");
        assert!(second["savedAt"].as_u64().unwrap() > 0);

        let reopened = Log::open(file);
        let newest = reopened.newest(NEWEST_DEFAULT);
        assert_eq!(newest.iter().map(|e| e["test"]["at"].as_u64().unwrap()).collect::<Vec<_>>(), [2, 1]);
        assert!(newest[1].get("path").is_none(), "no path is written for a way in that is not Tailscale");
        assert_eq!(reopened.newest(1).len(), 1);
        reopened.add("owner", None, json!({ "at": 3 })).unwrap();
        assert_eq!(reopened.newest(NEWEST_DEFAULT).len(), 3);
    }

    #[test]
    fn only_an_object_of_a_sensible_size_is_kept() {
        let log = Log::open(scratch("size"));
        assert!(log.add("owner", None, json!("fast")).is_err());
        assert!(log.add("owner", None, json!([1, 2])).is_err());
        assert!(log.add("owner", None, json!({ "note": "x".repeat(MAX_TEST_BYTES) })).is_err());
        assert!(log.newest(NEWEST_DEFAULT).is_empty());
    }

    #[test]
    fn a_broken_line_is_skipped_and_a_full_log_drops_its_oldest_quarter() {
        let file = scratch("full");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        let mut text: String = (0..MAX_KEPT).map(|i| format!("{{\"test\":{{\"at\":{i}}}}}\n")).collect();
        text.push_str("{\"test\":{\"at\":\n");
        std::fs::write(&file, text).unwrap();
        let log = Log::open(file);
        log.add("owner", None, json!({ "at": MAX_KEPT })).unwrap();
        let newest = log.newest(NEWEST_MOST);
        assert_eq!(newest[0]["test"]["at"], MAX_KEPT);
        assert_eq!(*log.kept.lock().unwrap(), MAX_KEPT * 3 / 4 + 1);
        assert_eq!(log.newest(usize::MAX).len(), NEWEST_MOST);
    }

    #[test]
    fn a_line_cut_short_or_with_a_bad_byte_costs_only_itself() {
        let file = scratch("torn");
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        // A good line, a line with a byte that is not UTF-8, and a last line a power cut ended early.
        let mut raw = b"{\"test\":{\"at\":1}}\n{\"test\":{\"note\":\"".to_vec();
        raw.extend_from_slice(&[0xff, 0xfe]);
        raw.extend_from_slice(b"\"}}\n{\"test\":{\"at\":");
        std::fs::write(&file, raw).unwrap();
        let log = Log::open(file);
        assert_eq!(log.newest(NEWEST_DEFAULT).len(), 1, "the good line is still read");
        log.add("owner", None, json!({ "at": 2 })).unwrap();
        log.add("owner", None, json!({ "at": 3 })).unwrap();
        let ats: Vec<u64> = log.newest(NEWEST_DEFAULT).iter().map(|e| e["test"]["at"].as_u64().unwrap()).collect();
        assert_eq!(ats, [3, 2, 1], "the test after the torn line starts a line of its own");
    }
}

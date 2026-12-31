//! Home > Specs > Updates: explicit OS update overview, pending package list, changelogs,
//! and explicit apply. Runs read-only cached status directly from `/var/lib/castle-update`
//! (zero network or disk writes on page load), and sends explicit user-triggered commands
//! (`check`, `changelog <pkg>`, `apply`, `auto on|off`) to the box's root helper
//! (`os/tools/castle/box/castle-updates`, on `/run/castle/updates.sock`).

use std::{
    path::Path,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

use crate::{access, global::Global};

const DEFAULT_SOCKET: &str = "/run/castle/updates.sock";
const STATE_DIR: &str = "/var/lib/castle-update";
const PENDING_FILE: &str = "/var/lib/castle-update/pending.json";
const HISTORY_FILE: &str = "/var/lib/castle-update/history.tsv";
const KEEP_LINES: usize = 400;
const MAX_PKG_LEN: usize = 128;
const CHANGELOG_TIMEOUT: Duration = Duration::from_secs(20);
const JOB_TIMEOUT: Duration = Duration::from_secs(1800);

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct PendingPackage {
    pub name: String,
    #[serde(default)]
    pub pkgbase: String,
    #[serde(default)]
    pub current_version: String,
    #[serde(default)]
    pub new_version: String,
    #[serde(default)]
    pub repo: String,
    #[serde(default)]
    pub description: String,
    #[serde(default)]
    pub url: String,
    #[serde(default)]
    pub arch_url: String,
    #[serde(default)]
    pub gitlab_url: String,
    #[serde(default)]
    pub download_bytes: u64,
    #[serde(default)]
    pub installed_bytes: u64,
    #[serde(default)]
    pub build_date: String,
    #[serde(default)]
    pub reason: String,
    #[serde(default)]
    pub category: String,
    #[serde(default)]
    pub reboot: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct HistoryRow {
    pub at: String,
    pub status: String,
    pub summary: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
struct CachedPending {
    #[serde(default)]
    checked_at: u64,
    #[serde(default)]
    packages: Vec<PendingPackage>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    /// "check" or "apply"
    pub kind: String,
    pub by: String,
    /// "running", "ok", "failed"
    pub state: String,
    pub summary: String,
    pub lines: Vec<String>,
    pub started: u64,
    pub ended: u64,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub available: bool,
    pub reason: String,
    pub auto_enabled: bool,
    pub kernel_running: String,
    pub kernels_installed: Vec<String>,
    pub reboot_now: bool,
    pub checked_at: u64,
    pub packages: Vec<PendingPackage>,
    pub history: Vec<HistoryRow>,
    pub job: Option<Job>,
}

pub struct HostUpdates {
    job: Mutex<Option<Job>>,
    global: Arc<Global>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn socket_path() -> String {
    std::env::var("CASTLE_UPDATES_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into())
}

fn run_cmd(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = access::quiet(program);
    cmd.args(args);
    access::run_bounded(cmd).ok().map(|(out, _)| out)
}

pub fn valid_package_name(pkg: &str) -> bool {
    !pkg.is_empty()
        && pkg.len() <= MAX_PKG_LEN
        && !pkg.starts_with('-')
        && pkg.bytes().all(|b| b.is_ascii_lowercase() || b.is_ascii_digit() || matches!(b, b'@' | b'.' | b'_' | b'+' | b'-'))
}

fn read_history(path: &Path) -> Vec<HistoryRow> {
    let Ok(text) = std::fs::read_to_string(path) else { return Vec::new() };
    let mut rows: Vec<HistoryRow> = text
        .lines()
        .filter_map(|line| {
            let mut cols = line.splitn(3, '\t');
            let at = cols.next()?.trim();
            let status = cols.next()?.trim();
            let summary = cols.next()?.trim();
            (!at.is_empty()).then(|| HistoryRow { at: at.into(), status: status.into(), summary: summary.into() })
        })
        .collect();
    if rows.len() > 20 {
        rows.drain(..rows.len() - 20);
    }
    rows.reverse();
    rows
}

impl HostUpdates {
    pub fn new(global: Arc<Global>) -> Self {
        Self { job: Mutex::new(None), global }
    }

    pub fn job(&self) -> Option<Job> {
        self.job.lock().ok().and_then(|slot| slot.clone())
    }

    /// Current system update overview: reads cached pending snapshot and live kernel/timer state.
    pub fn overview(&self) -> Overview {
        if !cfg!(target_os = "linux") {
            return Overview {
                available: false,
                reason: "Host OS updates are only managed on a Linux Castle box.".into(),
                ..Overview::default()
            };
        }
        let sock = socket_path();
        let available = Path::new(&sock).exists();
        let reason = if available {
            String::new()
        } else {
            "The update helper is not set up on this box (castle-updates.socket).".into()
        };

        let kernel_running = run_cmd("uname", &["-r"]).map(|s| s.trim().to_string()).unwrap_or_default();
        let mut kernels_installed = Vec::new();
        for name in ["linux-lts", "linux", "linux-zen", "linux-hardened"] {
            if let Some(out) = run_cmd("pacman", &["-Q", name]) {
                let trimmed = out.trim();
                if !trimmed.is_empty() {
                    kernels_installed.push(trimmed.to_string());
                }
            }
        }
        let auto_enabled = run_cmd("systemctl", &["is-enabled", "castle-update.timer"])
            .map(|s| s.trim() == "enabled")
            .unwrap_or(false);
        let reboot_now = !kernel_running.is_empty() && !Path::new(&format!("/usr/lib/modules/{kernel_running}")).is_dir();

        let cached: CachedPending = std::fs::read_to_string(PENDING_FILE)
            .ok()
            .and_then(|raw| serde_json::from_str(&raw).ok())
            .unwrap_or_default();
        let history = read_history(Path::new(HISTORY_FILE));

        Overview {
            available,
            reason,
            auto_enabled,
            kernel_running,
            kernels_installed,
            reboot_now,
            checked_at: cached.checked_at,
            packages: cached.packages,
            history,
            job: self.job(),
        }
    }

    /// Starts an explicit check or apply job on the root helper socket. One job at a time.
    pub fn start(self: &Arc<Self>, kind: &str, by: &str) -> Result<Job, String> {
        if !cfg!(target_os = "linux") {
            return Err("Host OS updates are only available on a Linux Castle box.".into());
        }
        if !matches!(kind, "check" | "apply") {
            return Err("Unknown update action.".into());
        }
        let mut slot = self.job.lock().map_err(|_| "busy")?;
        if slot.as_ref().is_some_and(|j| j.state == "running") {
            return Err("An update check or install is already running.".into());
        }
        let job = Job {
            kind: kind.into(),
            by: by.into(),
            state: "running".into(),
            summary: String::new(),
            lines: Vec::new(),
            started: now_ms(),
            ended: 0,
        };
        *slot = Some(job.clone());
        drop(slot);
        let verb = if kind == "apply" { "started an explicit system update" } else { "checked for system updates" };
        self.global.note(&format!("updates.{kind}"), &format!("{by} {verb}."));

        let me = self.clone();
        let kind_owned = kind.to_string();
        std::thread::Builder::new()
            .name(format!("host-updates-{kind}"))
            .spawn(move || me.work(&kind_owned))
            .map_err(|e| e.to_string())?;
        Ok(job)
    }

    /// Sets explicit-only (`auto = false`) or scheduled (`auto = true`) timer state.
    pub fn set_auto(&self, auto: bool, by: &str) -> Result<bool, String> {
        if !cfg!(target_os = "linux") {
            return Err("Host OS updates are only available on a Linux Castle box.".into());
        }
        let cmd = if auto { "auto on\n" } else { "auto off\n" };
        let last = self.talk_lines(cmd, Duration::from_secs(30), false)?;
        if !last.starts_with("result: ok ") {
            return Err(last.trim_start_matches("result: failed ").trim().to_string());
        }
        let mode = if auto { "daily automatic updates (06:20)" } else { "explicit updates only" };
        self.global.note("updates.policy", &format!("{by} switched the box to {mode}."));
        Ok(auto)
    }

    /// Fetches metadata and Arch packaging changelog for one package via the root helper.
    pub fn changelog(&self, pkg: &str) -> Result<serde_json::Value, String> {
        if !cfg!(target_os = "linux") {
            return Err("Host OS updates are only available on a Linux Castle box.".into());
        }
        if !valid_package_name(pkg) {
            return Err("Invalid package name.".into());
        }
        let raw = self.talk_json(&format!("changelog {pkg}\n"), CHANGELOG_TIMEOUT)?;
        let val: serde_json::Value = serde_json::from_str(&raw).map_err(|e| format!("Unreadable changelog response: {e}"))?;
        if let Some(err) = val.get("error").and_then(|v| v.as_str()) {
            return Err(err.to_string());
        }
        Ok(val)
    }

    fn push_line(&self, line: &str) {
        if let Ok(mut slot) = self.job.lock() {
            if let Some(job) = slot.as_mut() {
                job.lines.push(line.chars().take(320).collect());
                let extra = job.lines.len().saturating_sub(KEEP_LINES);
                job.lines.drain(..extra);
            }
        }
    }

    fn work(&self, kind: &str) {
        let outcome = self.talk_lines(&format!("{kind}\n"), JOB_TIMEOUT, true);
        let (state, summary) = match outcome {
            Ok(last) if last.starts_with("result: ok") => {
                let detail = last.trim_start_matches("result: ok").trim();
                let summary = if kind == "check" {
                    format!("{detail} pending update(s).")
                } else {
                    if detail.is_empty() { "System updated.".into() } else { detail.into() }
                };
                ("ok", summary)
            }
            Ok(last) => ("failed", last.trim_start_matches("result: failed").trim().to_string()),
            Err(why) => ("failed", why),
        };
        if let Ok(mut slot) = self.job.lock() {
            if let Some(job) = slot.as_mut() {
                job.state = state.into();
                job.summary = summary.clone();
                job.ended = now_ms();
            }
        }
        if kind == "apply" || state == "failed" {
            self.global.note(&format!("updates.{kind}.{state}"), &summary);
        }
    }

    #[cfg(unix)]
    fn talk_lines(&self, command: &str, timeout: Duration, record: bool) -> Result<String, String> {
        use std::io::{BufRead, BufReader, Write};
        use std::os::unix::net::UnixStream;
        let path = socket_path();
        let mut stream = UnixStream::connect(&path).map_err(|_| "The update helper is not set up (castle-updates.socket).".to_string())?;
        stream.set_read_timeout(Some(timeout)).ok();
        stream.write_all(command.as_bytes()).map_err(|_| "The update helper did not answer.".to_string())?;
        let mut last = String::new();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            if record {
                self.push_line(&line);
            }
            if line.starts_with("result: ") {
                last = line;
            }
        }
        if last.is_empty() {
            return Err("The update helper ended without a result (the box may be restarting).".into());
        }
        Ok(last)
    }

    #[cfg(not(unix))]
    fn talk_lines(&self, _command: &str, _timeout: Duration, _record: bool) -> Result<String, String> {
        Err("Only a Linux box has castle-updates.".into())
    }

    #[cfg(unix)]
    fn talk_json(&self, command: &str, timeout: Duration) -> Result<String, String> {
        use std::io::{Read, Write};
        use std::os::unix::net::UnixStream;
        let path = socket_path();
        let mut stream = UnixStream::connect(&path).map_err(|_| "The update helper is not set up (castle-updates.socket).".to_string())?;
        stream.set_read_timeout(Some(timeout)).ok();
        stream.write_all(command.as_bytes()).map_err(|_| "The update helper did not answer.".to_string())?;
        let mut buf = String::new();
        stream.take(512 * 1024).read_to_string(&mut buf).map_err(|e| format!("Failed reading changelog: {e}"))?;
        Ok(buf)
    }

    #[cfg(not(unix))]
    fn talk_json(&self, _command: &str, _timeout: Duration) -> Result<String, String> {
        Err("Only a Linux box has castle-updates.".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn validates_package_names_strictly() {
        assert!(valid_package_name("linux-lts"));
        assert!(valid_package_name("lib32-glibc"));
        assert!(valid_package_name("g++"));
        assert!(valid_package_name("python3.12"));
        assert!(!valid_package_name(""));
        assert!(!valid_package_name("-rf"));
        assert!(!valid_package_name("linux;rm"));
        assert!(!valid_package_name("Linux"));
        assert!(!valid_package_name("a/b"));
        assert!(!valid_package_name("a b"));
    }

    #[test]
    fn parses_history_tsv_newest_first() {
        let dir = std::env::temp_dir().join(format!("castle-updates-test-{}", now_ms()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("history.tsv");
        std::fs::write(&path, "2026-12-30 06:20\tok\tupdated\n2026-12-31 06:20\tok\tupdated and restarted\n").unwrap();
        let rows = read_history(&path);
        assert_eq!(rows.len(), 2);
        assert_eq!(rows[0].at, "2026-12-31 06:20");
        assert_eq!(rows[0].summary, "updated and restarted");
        assert_eq!(rows[1].at, "2026-12-30 06:20");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn state_dir_constant_is_expected() {
        assert!(PENDING_FILE.starts_with(STATE_DIR));
    }
}

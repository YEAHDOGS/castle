//! What the box is doing right now, in one small answer cheap enough to ask every two seconds
//! (`GET /host/activity`), and which programs are reading and writing its disks
//! (`GET /host/activity/writers`). It is for "the disk light is flashing: what is it?".
//!
//! The snapshot, read as the unprivileged `castle` account:
//!   * processor, load and memory, and the five busiest processes by processor and by memory
//!     (sysinfo);
//!   * each whole disk (not partitions, loop devices or mapped volumes) with its reads and
//!     writes per second, worked out from /proc/diskstats between this call and the one
//!     before. The previous counters are kept here; the first call, and a disk seen for the
//!     first time, report zeros;
//!   * bytes in and out per second across the physical network adapters;
//!   * failed systemd units and how many accounts are signed in to the machine, each asked
//!     of systemd at most every 30 seconds.
//! Calls closer together than a second get the previous answer again, so two devices
//! watching at once do not make each other's numbers jumpy.
//!
//! Who is writing needs root (/proc/<pid>/io of other accounts is closed to `castle`), so the
//! daemon asks `castled activity` (writers.rs) on its socket, at most every few seconds,
//! and passes the report on. When that socket is not there the answer says so.
//!
//! What it does not do: it keeps no history (the app draws what it saw while it watched),
//! and per-process numbers are not split by disk, because Linux does not keep them that
//! way. On Windows the snapshot holds what sysinfo knows and the Linux-only lists are empty.
#![cfg_attr(not(target_os = "linux"), allow(dead_code))]

use std::{
    collections::HashMap,
    path::PathBuf,
    process::Stdio,
    sync::{LazyLock, Mutex},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::Json;
use serde::Serialize;

/// Where `castled activity` listens (os/tools/castle/box/castle-activity.socket);
/// CASTLE_ACTIVITY_SOCKET changes it.
const DEFAULT_SOCKET: &str = "/run/castle/activity.sock";
/// Calls closer together than this get the previous snapshot.
const MIN_GAP: Duration = Duration::from_millis(1000);
/// How long systemd's answers (failed units, signed-in accounts) are kept.
const SYSTEMD_EVERY: Duration = Duration::from_secs(30);
const COMMAND_TIMEOUT: Duration = Duration::from_secs(5);
const COMMAND_POLL: Duration = Duration::from_millis(25);
/// The account names list is read again after this long.
const ACCOUNTS_EVERY: Duration = Duration::from_secs(300);
const BUSIEST: usize = 5;
/// A writers report is reused for this long, so several devices share one run of the helper.
const WRITERS_EVERY: Duration = Duration::from_secs(4);
/// The helper samples for about a second; this is how long it may take altogether.
const WRITERS_TIMEOUT: Duration = Duration::from_secs(8);
const WRITERS_MAX_BYTES: u64 = 256 * 1024;
const SECTOR: u64 = 512; // /proc/diskstats counts 512-byte sectors on every disk
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// ---------------------------------------------------------------------------------------
// The disks: /proc/diskstats and the change between two readings
// ---------------------------------------------------------------------------------------

/// One disk's counters since the machine started.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct DiskCounters {
    pub reads: u64,
    pub writes: u64,
    pub sectors_read: u64,
    pub sectors_written: u64,
    /// Milliseconds the disk spent with something to do.
    pub busy_ms: u64,
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Serialize)]
#[serde(rename_all = "camelCase")]
pub struct DiskRates {
    pub reads_per_sec: f64,
    pub writes_per_sec: f64,
    pub read_bytes_per_sec: f64,
    pub written_bytes_per_sec: f64,
    /// How much of the time the disk was busy, 0 to 100.
    pub busy_percent: f64,
}

/// Every line of /proc/diskstats: "major minor name reads merged sectors ms writes merged
/// sectors ms in-flight busy-ms ...". Lines too short to hold these are skipped.
pub fn parse_diskstats(text: &str) -> Vec<(String, DiskCounters)> {
    text.lines()
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            if fields.len() < 13 {
                return None;
            }
            let n = |i: usize| fields[i].parse::<u64>().ok();
            Some((fields[2].to_string(), DiskCounters { reads: n(3)?, sectors_read: n(5)?, writes: n(7)?, sectors_written: n(9)?, busy_ms: n(12)? }))
        })
        .collect()
}

/// The rates between two readings `seconds` apart. A counter that went backwards (the disk
/// was unplugged and came back, or the counter wrapped) reads as nothing for this interval.
pub fn disk_rates(before: &DiskCounters, after: &DiskCounters, seconds: f64) -> DiskRates {
    if seconds <= 0.0 {
        return DiskRates::default();
    }
    let per_sec = |then: u64, now: u64| now.checked_sub(then).map(|d| d as f64 / seconds).unwrap_or(0.0);
    DiskRates {
        reads_per_sec: per_sec(before.reads, after.reads),
        writes_per_sec: per_sec(before.writes, after.writes),
        read_bytes_per_sec: per_sec(before.sectors_read, after.sectors_read) * SECTOR as f64,
        written_bytes_per_sec: per_sec(before.sectors_written, after.sectors_written) * SECTOR as f64,
        busy_percent: (per_sec(before.busy_ms, after.busy_ms) / 10.0).clamp(0.0, 100.0),
    }
}

/// What a disk is, read once: its model, how it is connected, and what kind it is.
#[derive(Clone, Debug, Default)]
struct DiskInfo {
    model: String,
    connection: String,
    kind: String,
    size: u64,
}

#[cfg(target_os = "linux")]
fn whole_disks() -> Vec<String> {
    // A whole disk has a device behind it; partitions, loop devices, RAM disks and mapped
    // volumes (LVM, encryption) do not.
    let Ok(entries) = std::fs::read_dir("/sys/block") else { return Vec::new() };
    let mut names: Vec<String> = entries.flatten().filter(|e| e.path().join("device").exists()).filter_map(|e| e.file_name().into_string().ok()).collect();
    names.sort();
    names
}

#[cfg(target_os = "linux")]
fn disk_info(name: &str) -> DiskInfo {
    let base = PathBuf::from("/sys/block").join(name);
    let read = |rel: &str| std::fs::read_to_string(base.join(rel)).map(|s| s.trim().to_string()).unwrap_or_default();
    let path = std::fs::canonicalize(&base).map(|p| p.to_string_lossy().into_owned()).unwrap_or_default();
    let connection = if path.contains("/usb") {
        "USB"
    } else if name.starts_with("nvme") {
        "NVMe"
    } else if name.starts_with("mmcblk") {
        "SD card"
    } else if path.contains("/virtio") || name.starts_with("vd") {
        "Virtual"
    } else if path.contains("/ata") {
        "SATA"
    } else {
        ""
    };
    let kind = if read("queue/rotational") == "1" { "HDD" } else { "SSD" };
    DiskInfo { model: read("device/model"), connection: connection.into(), kind: kind.into(), size: read("size").parse::<u64>().unwrap_or(0) * SECTOR }
}

// ---------------------------------------------------------------------------------------
// Asking the system: quiet commands with a time limit
// ---------------------------------------------------------------------------------------

/// Runs a command with no window and no input, and answers what it printed, or None when it
/// failed or ran past the time limit (it is stopped then).
fn run_quiet(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = crate::service_paths::command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    let mut child = cmd.spawn().ok()?;
    let mut stdout = child.stdout.take()?;
    let reader = std::thread::spawn(move || {
        let mut text = String::new();
        let _ = std::io::Read::read_to_string(&mut std::io::Read::take(&mut stdout, 1024 * 1024), &mut text);
        text
    });
    let deadline = Instant::now() + COMMAND_TIMEOUT;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if Instant::now() > deadline => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
            Ok(None) => std::thread::sleep(COMMAND_POLL),
            Err(_) => return None,
        }
    };
    let text = reader.join().ok()?;
    status.success().then_some(text)
}

/// Unit names out of `systemctl --failed --no-legend --plain`.
pub fn parse_failed_units(text: &str) -> Vec<String> {
    text.lines().filter_map(|line| line.split_whitespace().find(|w| *w != "●" && *w != "*")).map(str::to_string).collect()
}

/// How many accounts have a sign-in session, out of `loginctl list-sessions -o json`.
/// systemd's own per-account managers and background sessions are not sign-ins.
pub fn parse_signed_in(json: &str) -> Option<u32> {
    let sessions: Vec<serde_json::Value> = serde_json::from_str(json).ok()?;
    let mut users: Vec<&str> = sessions
        .iter()
        .filter(|s| s["class"].as_str().is_none_or(|class| class.starts_with("user")))
        .filter_map(|s| s["user"].as_str())
        .collect();
    users.sort_unstable();
    users.dedup();
    Some(users.len() as u32)
}

// ---------------------------------------------------------------------------------------
// The snapshot
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Disk {
    name: String,
    model: String,
    /// USB, SATA, NVMe, SD card, Virtual, or empty when it is not known.
    connection: String,
    /// SSD or HDD.
    kind: String,
    size: u64,
    read_bytes: u64,
    written_bytes: u64,
    #[serde(flatten)]
    rates: DiskRates,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Process {
    pid: u32,
    name: String,
    account: String,
    /// Share of the whole processor (all cores), 0 to 100.
    cpu_percent: f32,
    memory: u64,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Busiest {
    cpu: Vec<Process>,
    memory: Vec<Process>,
}

#[derive(Serialize, Clone, Default)]
#[serde(rename_all = "camelCase")]
pub struct Snapshot {
    /// Milliseconds since 1970, by the box's clock.
    at: u64,
    host: String,
    /// How far apart this reading and the one it was compared with were (0 on the first).
    interval_ms: u64,
    cores: usize,
    cpu_percent: f32,
    /// One, five and fifteen minutes; None where the system has no such thing (Windows).
    load: Option<[f64; 3]>,
    memory_used: u64,
    memory_total: u64,
    uptime_seconds: u64,
    disks: Vec<Disk>,
    net_in_per_sec: f64,
    net_out_per_sec: f64,
    busiest: Busiest,
    failed_units: Vec<String>,
    /// None when systemd could not be asked.
    signed_in: Option<u32>,
}

struct Readings {
    sys: Option<sysinfo::System>,
    accounts: Option<(Instant, sysinfo::Users)>,
    at: Option<Instant>,
    disks: HashMap<String, DiskCounters>,
    disk_info: HashMap<String, DiskInfo>,
    net: HashMap<String, (u64, u64)>,
    /// The last snapshot, and when it was finished: a reading can take over a second (the
    /// first one, or on a busy machine), and the next ask within MIN_GAP of its end gets it.
    last: Option<(Instant, Snapshot)>,
}

struct Activity {
    readings: Mutex<Readings>,
    systemd: Mutex<Option<(Instant, Vec<String>, Option<u32>)>>,
    socket: PathBuf,
    writers: tokio::sync::Mutex<Option<(Instant, serde_json::Value)>>,
}

/// Kept for the life of the daemon, here rather than in the daemon's state, because nothing
/// else needs it.
static ACTIVITY: LazyLock<Activity> = LazyLock::new(|| Activity {
    readings: Mutex::new(Readings {
        sys: sysinfo::System::new().ok(),
        accounts: None,
        at: None,
        disks: HashMap::new(),
        disk_info: HashMap::new(),
        net: HashMap::new(),
        last: None,
    }),
    systemd: Mutex::new(None),
    socket: std::env::var("CASTLE_ACTIVITY_SOCKET").map(PathBuf::from).unwrap_or_else(|_| DEFAULT_SOCKET.into()),
    writers: tokio::sync::Mutex::new(None),
});

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// Bytes received and sent so far by each adapter that counts: the physical ones on Linux
/// (Tailscale, Docker and loopback traffic would count the same bytes twice), every one but
/// loopback elsewhere.
fn network_totals() -> HashMap<String, (u64, u64)> {
    let Ok(networks) = sysinfo::Networks::new_with_refreshed_list() else { return HashMap::new() };
    networks
        .iter()
        .map(|(name, data)| (name.to_string_lossy().into_owned(), (data.total_received(), data.total_transmitted())))
        .filter(|(name, _)| {
            if cfg!(target_os = "linux") {
                std::path::Path::new("/sys/class/net").join(name).join("device").exists()
            } else {
                !name.to_ascii_lowercase().contains("loopback")
            }
        })
        .collect()
}

/// Failed units and signed-in accounts, from systemd at most every 30 seconds.
fn from_systemd() -> (Vec<String>, Option<u32>) {
    if !cfg!(target_os = "linux") {
        return (Vec::new(), None);
    }
    let Ok(mut cached) = ACTIVITY.systemd.lock() else { return (Vec::new(), None) };
    if let Some((at, failed, signed_in)) = cached.as_ref() {
        if at.elapsed() < SYSTEMD_EVERY {
            return (failed.clone(), *signed_in);
        }
    }
    let failed = run_quiet("systemctl", &["--failed", "--no-legend", "--plain", "--no-pager"]).map(|t| parse_failed_units(&t)).unwrap_or_default();
    let signed_in = run_quiet("loginctl", &["list-sessions", "--no-pager", "-o", "json"]).and_then(|t| parse_signed_in(&t));
    *cached = Some((Instant::now(), failed.clone(), signed_in));
    (failed, signed_in)
}

fn account_name(readings: &mut Readings, uid: Option<&sysinfo::Uid>) -> String {
    let Some(uid) = uid else { return String::new() };
    if readings.accounts.as_ref().is_none_or(|(at, _)| at.elapsed() > ACCOUNTS_EVERY) {
        readings.accounts = sysinfo::Users::new_with_refreshed_list().ok().map(|users| (Instant::now(), users));
    }
    readings.accounts.as_ref().and_then(|(_, users)| users.get_user_by_id(uid)).map(|u| u.name().to_string()).unwrap_or_default()
}

fn take_snapshot() -> Snapshot {
    let Ok(mut guard) = ACTIVITY.readings.lock() else { return Snapshot::default() };
    let readings = &mut *guard;
    if let Some((done, last)) = readings.last.as_ref() {
        if done.elapsed() < MIN_GAP {
            return last.clone();
        }
    }
    let now = Instant::now();
    let seconds = readings.at.map(|at| now.duration_since(at).as_secs_f64()).unwrap_or(0.0);
    let mut snap = Snapshot {
        at: now_ms(),
        host: sysinfo::System::host_name().unwrap_or_default(),
        interval_ms: (seconds * 1000.0) as u64,
        uptime_seconds: sysinfo::System::uptime().unwrap_or(0),
        load: if cfg!(windows) { None } else { sysinfo::System::load_average().ok().map(|l| [l.one, l.five, l.fifteen]) },
        ..Snapshot::default()
    };

    // Processor, memory and the busiest processes.
    let mut procs: Vec<(Process, Option<sysinfo::Uid>)> = Vec::new();
    if let Some(sys) = readings.sys.as_mut() {
        sys.refresh_cpu_usage();
        sys.refresh_memory();
        sys.refresh_processes_specifics(
            sysinfo::ProcessesToUpdate::All,
            true,
            sysinfo::ProcessRefreshKind::nothing().with_cpu().with_memory().with_user(sysinfo::UpdateKind::OnlyIfNotSet),
        );
        snap.cores = sys.cpus().len();
        snap.cpu_percent = sys.global_cpu_usage().clamp(0.0, 100.0);
        snap.memory_used = sys.used_memory();
        snap.memory_total = sys.total_memory();
        let cores = snap.cores.max(1) as f32;
        procs = sys
            .processes()
            .values()
            // A program's threads are listed beside it on Linux: the program counts once.
            .filter(|p| p.thread_kind() != Some(sysinfo::ThreadKind::Userland))
            .map(|p| {
                let process = Process { pid: p.pid().as_u32(), name: p.name().to_string_lossy().into_owned(), account: String::new(), cpu_percent: (p.cpu_usage() / cores).clamp(0.0, 100.0), memory: p.memory() };
                (process, p.user_id().cloned())
            })
            .collect();
    }
    procs.sort_by(|a, b| b.0.cpu_percent.total_cmp(&a.0.cpu_percent));
    let by_cpu: Vec<_> = procs.iter().take(BUSIEST).cloned().collect();
    procs.sort_by(|a, b| b.0.memory.cmp(&a.0.memory));
    let by_memory: Vec<_> = procs.iter().take(BUSIEST).cloned().collect();
    let mut named = |list: Vec<(Process, Option<sysinfo::Uid>)>| -> Vec<Process> {
        list.into_iter()
            .map(|(mut p, uid)| {
                p.account = account_name(readings, uid.as_ref());
                p
            })
            .collect()
    };
    snap.busiest = Busiest { cpu: named(by_cpu), memory: named(by_memory) };

    // The disks.
    #[cfg(target_os = "linux")]
    {
        let counters: HashMap<String, DiskCounters> = std::fs::read_to_string("/proc/diskstats").map(|t| parse_diskstats(&t).into_iter().collect()).unwrap_or_default();
        for name in whole_disks() {
            let Some(now_counts) = counters.get(&name) else { continue };
            let info = readings.disk_info.entry(name.clone()).or_insert_with(|| disk_info(&name)).clone();
            let rates = readings.disks.get(&name).map(|then| disk_rates(then, now_counts, seconds)).unwrap_or_default();
            snap.disks.push(Disk { name: name.clone(), model: info.model, connection: info.connection, kind: info.kind, size: info.size,
                read_bytes: now_counts.sectors_read.saturating_mul(SECTOR),
                written_bytes: now_counts.sectors_written.saturating_mul(SECTOR), rates });
        }
        readings.disk_info.retain(|name, _| counters.contains_key(name));
        readings.disks = counters;
    }

    // The network.
    let totals = network_totals();
    if seconds > 0.0 {
        for (name, (rx, tx)) in &totals {
            if let Some((then_rx, then_tx)) = readings.net.get(name) {
                snap.net_in_per_sec += rx.checked_sub(*then_rx).unwrap_or(0) as f64 / seconds;
                snap.net_out_per_sec += tx.checked_sub(*then_tx).unwrap_or(0) as f64 / seconds;
            }
        }
    }
    readings.net = totals;
    readings.at = Some(now);
    drop(guard);

    (snap.failed_units, snap.signed_in) = from_systemd();
    if let Ok(mut readings) = ACTIVITY.readings.lock() {
        readings.last = Some((Instant::now(), snap.clone()));
    }
    snap
}

/// `GET /host/activity`: the snapshot. It never fails; what cannot be read is left empty.
pub async fn snapshot() -> Json<Snapshot> {
    Json(tokio::task::spawn_blocking(take_snapshot).await.unwrap_or_default())
}

// ---------------------------------------------------------------------------------------
// Who is writing: asking `castled activity`
// ---------------------------------------------------------------------------------------

fn unavailable(reason: &str) -> serde_json::Value {
    serde_json::json!({ "available": false, "reason": reason, "writers": [] })
}

#[cfg(unix)]
async fn ask_helper(socket: &std::path::Path) -> serde_json::Value {
    use tokio::io::AsyncReadExt;
    if !socket.exists() {
        return unavailable("Who is writing to the disks needs the castle-activity socket, which is not set up on this box yet.");
    }
    let work = async {
        let stream = tokio::net::UnixStream::connect(socket).await.map_err(|_| "The castle-activity helper is not running.")?;
        let mut raw = Vec::new();
        stream.take(WRITERS_MAX_BYTES).read_to_end(&mut raw).await.map_err(|_| "The castle-activity helper stopped answering.")?;
        serde_json::from_slice::<serde_json::Value>(&raw).ok().filter(|v| v.is_object()).ok_or("The castle-activity helper gave an answer Castle cannot read.")
    };
    match tokio::time::timeout(WRITERS_TIMEOUT, work).await {
        Ok(Ok(report)) => report,
        Ok(Err(reason)) => unavailable(reason),
        Err(_) => unavailable("The castle-activity helper took too long."),
    }
}

#[cfg(not(unix))]
async fn ask_helper(_socket: &std::path::Path) -> serde_json::Value {
    unavailable("Who is writing to the disks is shown for a Linux box. This box is not running Linux.")
}

/// `GET /host/activity/writers`: the busiest programs on the disks, from the root helper.
pub async fn writers() -> Json<serde_json::Value> {
    let mut cached = ACTIVITY.writers.lock().await;
    if let Some((at, report)) = cached.as_ref() {
        if at.elapsed() < WRITERS_EVERY {
            return Json(report.clone());
        }
    }
    let report = ask_helper(&ACTIVITY.socket).await;
    *cached = Some((Instant::now(), report.clone()));
    Json(report)
}

#[cfg(test)]
mod tests {
    use super::*;

    const DISKSTATS: &str = "   8       0 sda 1000 10 80000 500 2000 20 160000 900 0 1200 1400 0 0 0 0\n\
       8       1 sda1 900 10 70000 400 1900 20 150000 800 0 1100 1200\n\
     259       0 nvme0n1 50 0 400 10 7 0 56 3 0 20 13 0 0 0 0 0 0\n\
       7       0 loop0 1 2 3\n";

    #[test]
    fn diskstats_are_read() {
        let disks = parse_diskstats(DISKSTATS);
        assert_eq!(disks.len(), 3, "the short loop0 line is skipped");
        assert_eq!(disks[0], ("sda".to_string(), DiskCounters { reads: 1000, sectors_read: 80000, writes: 2000, sectors_written: 160000, busy_ms: 1200 }));
        assert_eq!(disks[2].0, "nvme0n1");
        assert_eq!(disks[2].1.writes, 7);
    }

    #[test]
    fn rates_are_the_change_per_second() {
        let before = DiskCounters { reads: 1000, writes: 2000, sectors_read: 80000, sectors_written: 160000, busy_ms: 1200 };
        // Two seconds later: 10 reads, 4 writes of 40 sectors (20 KB), busy for 300 ms.
        let after = DiskCounters { reads: 1010, writes: 2004, sectors_read: 80080, sectors_written: 160040, busy_ms: 1500 };
        let r = disk_rates(&before, &after, 2.0);
        assert_eq!(r.reads_per_sec, 5.0);
        assert_eq!(r.writes_per_sec, 2.0);
        assert_eq!(r.read_bytes_per_sec, 80.0 * 512.0 / 2.0);
        assert_eq!(r.written_bytes_per_sec, 40.0 * 512.0 / 2.0);
        assert_eq!(r.busy_percent, 15.0);
        // Nothing happened, or no time passed: zeros, never a division by zero.
        assert_eq!(disk_rates(&before, &before, 2.0), DiskRates::default());
        assert_eq!(disk_rates(&before, &after, 0.0), DiskRates::default());
    }

    #[test]
    fn a_counter_that_went_backwards_reads_as_nothing() {
        // The disk was unplugged and plugged back in: its counters started again from zero.
        let before = DiskCounters { reads: 1000, writes: 2000, sectors_read: 80000, sectors_written: 160000, busy_ms: 1200 };
        let after = DiskCounters { reads: 3, writes: 2001, sectors_read: 24, sectors_written: 160008, busy_ms: 5 };
        let r = disk_rates(&before, &after, 1.0);
        assert_eq!(r.reads_per_sec, 0.0);
        assert_eq!(r.read_bytes_per_sec, 0.0);
        assert_eq!(r.busy_percent, 0.0);
        // The counters that kept going still count.
        assert_eq!(r.writes_per_sec, 1.0);
        assert_eq!(r.written_bytes_per_sec, 8.0 * 512.0);
        // Busy for longer than the interval (rounding in the kernel) is still at most 100%.
        let busy = disk_rates(&DiskCounters::default(), &DiskCounters { busy_ms: 1300, ..DiskCounters::default() }, 1.0);
        assert_eq!(busy.busy_percent, 100.0);
    }

    #[test]
    fn systemd_answers_are_read() {
        let failed = "● backup-check.service loaded failed failed The thing\nbackup.timer loaded failed failed Nightly\n\n";
        assert_eq!(parse_failed_units(failed), vec!["backup-check.service", "backup.timer"]);
        assert!(parse_failed_units("").is_empty());
        let sessions = r#"[{"session":"3","uid":1000,"user":"admin","seat":"seat0","tty":"tty1","class":"user"},
            {"session":"4","uid":1000,"user":"admin","tty":"pts/0","class":"user"},
            {"session":"5","uid":1000,"user":"admin","class":"manager"},
            {"session":"9","uid":1002,"user":"guest"}]"#;
        assert_eq!(parse_signed_in(sessions), Some(2));
        assert_eq!(parse_signed_in("[]"), Some(0));
        assert_eq!(parse_signed_in("not json"), None);
    }

    #[test]
    fn a_snapshot_is_plausible_and_the_first_compares_with_nothing() {
        let first = take_snapshot();
        assert!(first.cores >= 1);
        assert!(first.memory_total >= first.memory_used);
        assert!(first.busiest.cpu.len() <= BUSIEST && first.busiest.memory.len() <= BUSIEST);
        assert!(first.disks.iter().all(|d| d.rates.busy_percent <= 100.0));
        // Asked again at once: the same answer, not a reading over a few microseconds.
        assert_eq!(take_snapshot().at, first.at);
    }
}

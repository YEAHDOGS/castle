//! castled as a Windows service (notes/self-host.md, "Windows host"): a castle on a Windows
//! computer runs day and night, before anyone signs in and after every Windows Update restart.
//!
//! The desktop app's "Use this as a Castle" runs `castled service install ...` once through
//! Windows' own permission prompt (UAC). That:
//!   - copies this castled to `%ProgramFiles%\Castle Box\castled.exe` (only administrators can
//!     change it there: a program the service runs as LocalSystem must not be one a person can
//!     swap), with `service.json` beside it (the vault, the port, the owner's profile folder).
//!     `service.json` `build` always says which windows-N that castled.exe is: an install writes
//!     the number of the castled it copies, and a castled already there that is newer (the
//!     service updated itself overnight) is kept rather than put back to the app's older one;
//!   - copies the built web app that ships beside this castled (`web\`) there too, and the box is
//!     then run with `--web`: a browser on the tailnet gets the app from the box itself;
//!   - registers the `CastleBox` service with sc.exe: start automatically, restart after 5 s,
//!     30 s, then every minute when it fails, and lets signed-in people start it (never stop it);
//!   - starts it. `castled service remove` undoes all of it and leaves the vault alone: a folder
//!     of the service's that holds the vault (or is in it) loses only the service's own files.
//!
//! The service (`castled service run`, started by Windows) is a small supervisor: it runs the
//! box as a child (`castled --data ... --bind 127.0.0.1:<port>`), starts it again at once when
//! it asks to (exit 75: a pairing, a setup change), and after a crash with a growing wait (5 s
//! up to 5 minutes, never giving up). It holds the computer awake (SetThreadExecutionState),
//! writes what the box says to `%ProgramData%\Castle\box.log`, and once a night (04:00-06:00)
//! installs a newer server build, only one the owner promoted and only when its SHA256SUMS is
//! signed by the Castle releases key (release.rs), unless Castle setup turned updates off. A new
//! build that does not answer /api/v1/hello within two minutes is put back and never tried again.
//!
//! LocalSystem, not an account of its own: the box must read and write the vault wherever the
//! owner put it (their own profile, another drive), see every drive, reach Docker and Tailscale's
//! local API, and keep files the owner can open (files it makes take the folder's permissions,
//! so the owner keeps full control of their vault). The child keeps the service's own profile
//! (SYSTEM's) and learns the owner's folder only as CASTLE_OWNER_PROFILE; its PATH holds only
//! folders administrators alone can change (service_paths.rs), and nothing it starts is handed
//! the owner's settings.
//!
//! Nothing here uses a crate: sc.exe for the setup, advapi32 directly for the service itself.

// Most of this runs only on Windows; elsewhere only the plans and their tests are used.
#![cfg_attr(not(windows), allow(dead_code))]

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::time::Duration;

use serde::{Deserialize, Serialize};

pub const NAME: &str = "CastleBox";
pub const DISPLAY: &str = "Castle";
const DESCRIPTION: &str = "Runs this computer's castle day and night, signed in or not.";
const INSTALL_FOLDER: &str = "Castle Box";
const EXE: &str = "castled.exe";
const PREV: &str = "castled.prev.exe";
const NEW: &str = "castled.new.exe";
pub const CONFIG: &str = "service.json";
/// The built web app beside the service's castled, when the app that installed it shipped one.
const WEB: &str = "web";
const WEB_INDEX: &str = "index.html";
/// The box's own folder in a vault (the app's TOKEN_PATH): a folder holding one holds a vault.
const VAULT_MARK: &str = ".castle";
const LOG_FOLDER: &str = "Castle";
const LOG: &str = "box.log";
/// The log before this one (kept once when box.log grows past LOG_MAX).
const LOG_BEFORE: &str = "box.log.1";
const LOG_MAX: u64 = 10 * 1024 * 1024;
/// The service's child has this set: the box knows a service runs it (release.rs `installs`).
pub const CHILD_ENV: &str = "CASTLE_SERVICE";
/// The server build's file in a windows-N release (.github/workflows/windows-app.yml).
pub const RELEASE_FILE: &str = "castled-windows.exe";
/// What castled exits with to be started again (door/pair.rs RESTART_CODE).
const RESTART_CODE: i32 = 75;
const STOP_GRACE: Duration = Duration::from_secs(45);
const HELLO_WITHIN: Duration = Duration::from_secs(120);
const BACKOFF_FIRST: Duration = Duration::from_secs(5);
const BACKOFF_MOST: Duration = Duration::from_secs(300);
/// A box that ran this long before it stopped is counted as healthy: the wait starts over.
const HEALTHY_AFTER: Duration = Duration::from_secs(600);

/// `service.json`, beside the service's castled.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ServiceConfig {
    pub data: PathBuf,
    pub port: u16,
    #[serde(default)]
    pub arcade: Option<PathBuf>,
    #[serde(default)]
    pub clonewars: Option<PathBuf>,
    /// The owner's own profile folder (C:\Users\<name>).
    #[serde(default)]
    pub profile: Option<PathBuf>,
    /// The windows-N the castled.exe beside this file is (0: a build made by hand, not known).
    #[serde(default)]
    pub build: u64,
    /// `build` was written by an install or an update that says which castled.exe is there
    /// (`stamp`). A service.json from before that could keep a newer number over an older
    /// program, so its `build` is not taken as a reason to keep the program.
    #[serde(default)]
    pub stamped: bool,
    /// Builds that were installed and did not answer: never tried again.
    #[serde(default)]
    pub refused: Vec<u64>,
    /// Programs the box runs as SYSTEM are never found by looking around (service_paths.rs):
    /// these name them, each in a folder only administrators can change.
    /// Phoenix's folder (CASTLE_PHOENIX_DIR) and its answer-file maker (PHOENIX_UNATTEND_EXE).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phoenix: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub phoenix_unattend: Option<PathBuf>,
    /// DOGS AI's folder (CASTLE_AI_DIR) and Node.js (CASTLE_NODE).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ai: Option<PathBuf>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub node: Option<PathBuf>,
    /// Whole paths of other programs the box runs ("adb", "ffmpeg", "ffprobe", "python3", or one
    /// installed somewhere other than its usual place), each in a folder only administrators can
    /// change (service_paths::tool). Handed to the box as CASTLE_TOOL_<NAME>.
    #[serde(default, skip_serializing_if = "std::collections::BTreeMap::is_empty")]
    pub tools: std::collections::BTreeMap<String, PathBuf>,
}

pub fn install_dir() -> PathBuf {
    std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files")).join(INSTALL_FOLDER)
}

pub fn log_dir() -> PathBuf {
    std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")).join(LOG_FOLDER)
}

/// What the service's binPath runs.
pub fn bin_path(dir: &Path) -> String {
    format!("\"{}\" service run", dir.join(EXE).display())
}

/// The built web app beside the service's castled in `dir`, when there is one. Never a folder
/// service.json names: only administrators can change what is in the service's own folder.
pub fn web_dir(dir: &Path) -> Option<PathBuf> {
    let web = dir.join(WEB);
    web.join(WEB_INDEX).is_file().then_some(web)
}

/// The box's own command line. `web` is the built web app to serve at / (`web_dir`): with it a
/// browser that reaches the box (over the tailnet) is given the app by the box itself.
pub fn child_args(cfg: &ServiceConfig, web: Option<&Path>) -> Vec<OsString> {
    let mut args: Vec<OsString> = vec!["--data".into(), cfg.data.clone().into(), "--bind".into(), format!("127.0.0.1:{}", cfg.port).into()];
    if let Some(web) = web {
        args.extend(["--web".into(), web.to_path_buf().into()]);
    }
    if let Some(dir) = cfg.arcade.as_ref().filter(|d| d.is_dir()) {
        args.extend(["--arcade".into(), dir.clone().into()]);
    }
    if let Some(dir) = cfg.clonewars.as_ref().filter(|d| d.is_dir()) {
        args.extend(["--clonewars".into(), dir.clone().into()]);
    }
    args
}

/// What the box is told besides the service's own settings: that a service runs it, the owner's
/// profile folder (for the box alone: service_paths::owner_home), and the programs service.json
/// names. Never the owner's USERPROFILE, APPDATA or LOCALAPPDATA: those would reach every
/// program the box starts as SYSTEM.
pub fn child_env(cfg: &ServiceConfig) -> Vec<(String, OsString)> {
    let mut env = vec![(CHILD_ENV.to_string(), OsString::from("1"))];
    if let Some(home) = &cfg.profile {
        env.push((crate::service_paths::OWNER_PROFILE_ENV.to_string(), home.clone().into()));
    }
    for (name, path) in [("CASTLE_PHOENIX_DIR", &cfg.phoenix), ("PHOENIX_UNATTEND_EXE", &cfg.phoenix_unattend), ("CASTLE_AI_DIR", &cfg.ai), ("CASTLE_NODE", &cfg.node)] {
        if let Some(path) = path {
            env.push((name.to_string(), path.clone().into()));
        }
    }
    for (name, path) in &cfg.tools {
        env.push((crate::service_paths::tool_var(&name.to_ascii_lowercase()), path.clone().into()));
    }
    env
}

/// The box's PATH: System32 first, then only the service's PATH folders administrators alone can
/// change. The rest are named to the box (CASTLE_PATH_DROPPED) for Health.
pub fn child_path(path: Option<OsString>, system32: &Path, checked: impl FnOnce(&[PathBuf]) -> Vec<Result<(), String>>) -> Vec<(String, OsString)> {
    let entries: Vec<PathBuf> = path.map(|p| std::env::split_paths(&p).collect()).unwrap_or_default();
    let (kept, dropped) = crate::service_paths::clean_path(&entries, system32, checked);
    let mut env = vec![("PATH".to_string(), std::env::join_paths(&kept).unwrap_or_default())];
    if !dropped.is_empty() {
        env.push((crate::service_paths::DROPPED_PATH_ENV.to_string(), std::env::join_paths(&dropped).unwrap_or_default()));
    }
    env
}

/// How long to wait before starting a box that stopped. `quick` is how many stops in a row came
/// soon after a start.
pub fn backoff(quick: u32) -> Duration {
    BACKOFF_FIRST.saturating_mul(1u32 << quick.min(10)).min(BACKOFF_MOST)
}

/// Whether tonight's update look is due: between 04:00 and 05:59, once a day.
pub fn update_due(hour: u32, today: i64, last_day: Option<i64>) -> bool {
    (4..6).contains(&hour) && last_day != Some(today)
}

/// The number in `sc query` output's STATE line (1 stopped, 2 starting, 3 stopping, 4 running).
pub fn sc_state(out: &str) -> Option<u32> {
    out.lines().find(|l| l.trim_start().starts_with("STATE")).and_then(|l| l.split_once(':')).and_then(|(_, v)| v.split_whitespace().next()).and_then(|n| n.parse().ok())
}

/// The service's permissions with signed-in people (IU) allowed to start it (RP), nothing more.
pub fn sddl_with_start(sddl: &str) -> String {
    let sddl = sddl.trim();
    if let Some(at) = sddl.find(";;;IU)") {
        let open = sddl[..at].rfind('(').unwrap_or(0);
        let ace = &sddl[open..at];
        let fields: Vec<&str> = ace.trim_start_matches('(').split(';').collect();
        if fields.first() == Some(&"A") && fields.len() == 3 {
            let rights = fields[2];
            if rights.as_bytes().chunks(2).any(|c| c == b"RP") {
                return sddl.to_string();
            }
            return format!("{}(A;;{rights}RP{}", &sddl[..open], &sddl[at..]);
        }
    }
    match sddl.find("D:") {
        Some(d) => format!("{}D:(A;;CCLCSWRPLOCRRC;;;IU){}", &sddl[..d], &sddl[d + 2..]),
        None => sddl.to_string(),
    }
}

/// One thing `install` or `remove` does, in order. `--dry-run` prints them instead.
#[derive(Debug, PartialEq)]
pub enum Step {
    MakeDir(PathBuf),
    StopService,
    Copy(PathBuf, PathBuf),
    /// A whole folder put in place of the one there (links in it are left out).
    CopyDir(PathBuf, PathBuf),
    WriteConfig(PathBuf),
    Sc(Vec<String>),
    AllowStart,
    StartService,
    Remove(PathBuf),
}

/// What an install does with the castled.exe already there, and the windows-N service.json then
/// says: (copy this castled over it, build). `incoming` is the build of the castled being
/// installed (0: made by hand), `old` the service.json there, `there` whether its castled.exe is.
///
/// The number always describes the program that ends up there. This castled is copied and its
/// own number written, unless the one there is known to be newer (the service updated itself
/// overnight; the app reinstalling to move the vault still carries the castled it shipped with):
/// then that one stays, with its number. Never the old number over a different program.
pub fn stamp(incoming: u64, old: Option<&ServiceConfig>, there: bool) -> (bool, u64) {
    match old {
        Some(old) if there && old.stamped && incoming != 0 && old.build > incoming => (false, old.build),
        _ => (true, incoming),
    }
}

/// `from`: this castled, unless the one there stays (`stamp`). `web`: the built web app that
/// ships beside this castled, when one does.
pub fn plan_install(exists: bool, from: Option<&Path>, web: Option<&Path>, dir: &Path, logs: &Path) -> Vec<Step> {
    let mut steps = vec![Step::MakeDir(dir.to_path_buf()), Step::MakeDir(logs.to_path_buf())];
    if exists {
        steps.push(Step::StopService);
    }
    if let Some(from) = from {
        steps.push(Step::Copy(from.to_path_buf(), dir.join(EXE)));
    }
    if let Some(web) = web {
        steps.push(Step::CopyDir(web.to_path_buf(), dir.join(WEB)));
    }
    steps.push(Step::WriteConfig(dir.join(CONFIG)));
    let verb = if exists { "config" } else { "create" };
    steps.push(Step::Sc(vec![verb.into(), NAME.into(), "binPath=".into(), bin_path(dir), "start=".into(), "auto".into(), "DisplayName=".into(), DISPLAY.into()]));
    steps.push(Step::Sc(vec!["description".into(), NAME.into(), DESCRIPTION.into()]));
    steps.push(Step::Sc(vec!["failure".into(), NAME.into(), "reset=".into(), "86400".into(), "actions=".into(), "restart/5000/restart/30000/restart/60000".into()]));
    // A stop with an error code counts as a failure too: the supervisor ends that way after an update.
    steps.push(Step::Sc(vec!["failureflag".into(), NAME.into(), "1".into()]));
    steps.push(Step::AllowStart);
    steps.push(Step::StartService);
    steps
}

/// Whether one folder is the other, or inside it. Windows does not mind case in names.
fn within(a: &Path, b: &Path) -> bool {
    let (a, b) = (a.to_string_lossy().to_lowercase(), b.to_string_lossy().to_lowercase());
    let (a, b) = (PathBuf::from(a), PathBuf::from(b));
    a.starts_with(&b) || b.starts_with(&a)
}

/// `vaults`: every folder known to hold someone's files (service.json `data`, and a folder of
/// the service's with a vault's own `.castle` in it). The service's folders are removed whole,
/// except one that holds a vault or is in one: that loses only the files the service put there.
pub fn plan_remove(exists: bool, dir: &Path, logs: &Path, vaults: &[PathBuf]) -> Vec<Step> {
    let mut steps = Vec::new();
    if exists {
        steps.push(Step::StopService);
        steps.push(Step::Sc(vec!["delete".into(), NAME.into()]));
    }
    for file in [EXE, PREV, NEW, CONFIG] {
        steps.push(Step::Remove(dir.join(file)));
    }
    let kept = |folder: &Path| vaults.iter().any(|vault| within(vault, folder));
    if !kept(dir) {
        steps.push(Step::Remove(dir.to_path_buf()));
    }
    if kept(logs) {
        steps.extend([LOG, LOG_BEFORE].map(|file| Step::Remove(logs.join(file))));
    } else {
        steps.push(Step::Remove(logs.to_path_buf()));
    }
    steps
}

/// The flags `castled service install` takes.
pub fn parse_install(args: &[String]) -> Result<(ServiceConfig, Option<PathBuf>, bool), String> {
    let mut cfg = ServiceConfig { port: 8787, ..Default::default() };
    let (mut report, mut dry) = (None, false);
    let mut it = args.iter();
    while let Some(flag) = it.next() {
        let mut value = || it.next().cloned().ok_or(format!("{flag} needs a value"));
        match flag.as_str() {
            "--data" => cfg.data = PathBuf::from(value()?),
            "--port" => cfg.port = value()?.parse().map_err(|_| "--port is a number".to_string())?,
            "--arcade" => cfg.arcade = Some(PathBuf::from(value()?)),
            "--clonewars" => cfg.clonewars = Some(PathBuf::from(value()?)),
            "--profile" => cfg.profile = Some(PathBuf::from(value()?)),
            "--build" => cfg.build = value()?.parse().unwrap_or(0),
            "--report" => report = Some(PathBuf::from(value()?)),
            "--dry-run" => dry = true,
            other => return Err(format!("unknown flag {other}")),
        }
    }
    if !cfg.data.is_absolute() {
        return Err("--data must be a whole folder".into());
    }
    Ok((cfg, report, dry))
}

/// `castled service install|remove|run`. Exit codes: 0 done, 1 failed, 2 not on Windows.
pub fn cli(args: Vec<String>) -> i32 {
    let verb = args.first().cloned().unwrap_or_default();
    let rest = &args[args.len().min(1)..];
    let dry = rest.iter().any(|a| a == "--dry-run") || std::env::var_os("CASTLE_SERVICE_DRY_RUN").is_some();
    let (result, report) = match verb.as_str() {
        "install" => match parse_install(rest) {
            Ok((cfg, report, _)) => (install(&cfg, dry), report),
            Err(e) => (Err(e), None),
        },
        "remove" => {
            let report = rest.windows(2).find(|w| w[0] == "--report").map(|w| PathBuf::from(&w[1]));
            (remove(dry), report)
        }
        "run" => return run(),
        _ => (Err("usage: castled service install --data DIR [--port N] [--profile DIR] [--build N] [--report FILE] [--dry-run] | remove | run".into()), None),
    };
    let said = match &result {
        Ok(()) => "ok".to_string(),
        Err(e) => e.clone(),
    };
    if let Some(file) = report {
        let _ = std::fs::write(file, &said);
    }
    match result {
        Ok(()) => 0,
        Err(e) => {
            eprintln!("castled service: {e}");
            1
        }
    }
}

fn install(cfg: &ServiceConfig, dry: bool) -> Result<(), String> {
    let from = std::env::current_exe().map_err(|e| e.to_string())?;
    let dir = install_dir();
    let old = read_config(&dir);
    // This castled knows which windows-N it is; `--build` says it for one made by hand.
    let incoming = match crate::release::built() {
        0 => cfg.build,
        n => n,
    };
    let (copy, build) = stamp(incoming, old.as_ref(), dir.join(EXE).is_file());
    // The built web app the desktop app ships beside its castled (tauri.windows.conf.json).
    let web = from.parent().and_then(web_dir).filter(|web| *web != dir.join(WEB));
    let steps = plan_install(service_exists(), copy.then_some(from.as_path()), web.as_deref(), &dir, &log_dir());
    let mut cfg = cfg.clone();
    cfg.build = build;
    cfg.stamped = true;
    // What the box already is, when the service was installed before: kept.
    if let Some(old) = old {
        cfg.refused = old.refused;
        // What an administrator named in service.json stays named.
        cfg.phoenix = cfg.phoenix.or(old.phoenix);
        cfg.phoenix_unattend = cfg.phoenix_unattend.or(old.phoenix_unattend);
        cfg.ai = cfg.ai.or(old.ai);
        cfg.node = cfg.node.or(old.node);
        if cfg.tools.is_empty() {
            cfg.tools = old.tools;
        }
    }
    carry_out(&steps, &cfg, dry)
}

fn remove(dry: bool) -> Result<(), String> {
    let (dir, logs) = (install_dir(), log_dir());
    // The vault is never the service's to remove: not where service.json says it is, and not a
    // folder with a vault's own `.castle` in it, whatever service.json says (or if it is gone).
    let mut vaults: Vec<PathBuf> = read_config(&dir).map(|cfg| cfg.data).filter(|data| !data.as_os_str().is_empty()).into_iter().collect();
    vaults.extend([&dir, &logs].into_iter().filter(|folder| folder.join(VAULT_MARK).exists()).cloned());
    carry_out(&plan_remove(service_exists(), &dir, &logs, &vaults), &ServiceConfig::default(), dry)
}

pub fn read_config(dir: &Path) -> Option<ServiceConfig> {
    serde_json::from_slice(&std::fs::read(dir.join(CONFIG)).ok()?).ok()
}

fn write_config(file: &Path, cfg: &ServiceConfig) -> Result<(), String> {
    let raw = serde_json::to_vec_pretty(cfg).map_err(|e| e.to_string())?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, raw).and_then(|_| std::fs::rename(&tmp, file)).map_err(|e| format!("{} could not be written: {e}", file.display()))
}

fn carry_out(steps: &[Step], cfg: &ServiceConfig, dry: bool) -> Result<(), String> {
    for step in steps {
        if dry {
            println!("{step:?}");
            continue;
        }
        match step {
            Step::MakeDir(dir) => std::fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?,
            Step::StopService => stop_service()?,
            Step::Copy(from, to) => copy_exe(from, to)?,
            // The box runs without the web app (the desktop app has its own): a copy that fails
            // leaves the one that was there, and the install carries on.
            Step::CopyDir(from, to) => {
                if let Err(why) = replace_dir(from, to) {
                    eprintln!("castled service: {why}");
                }
            }
            Step::WriteConfig(file) => write_config(file, cfg)?,
            Step::Sc(args) => {
                sc(args)?;
            }
            Step::AllowStart => {
                let shown = sc(&["sdshow".to_string(), NAME.to_string()])?;
                let sddl = shown.lines().map(str::trim).find(|l| l.starts_with("D:")).ok_or("Windows did not show the service's permissions")?;
                sc(&["sdset".to_string(), NAME.to_string(), sddl_with_start(sddl)])?;
            }
            Step::StartService => {
                sc(&["start".to_string(), NAME.to_string()])?;
            }
            Step::Remove(path) => {
                let _ = if path.is_dir() { std::fs::remove_dir_all(path) } else { std::fs::remove_file(path) };
            }
        }
    }
    Ok(())
}

/// The copy the service runs: the old one moved aside first if Windows still holds it.
fn copy_exe(from: &Path, to: &Path) -> Result<(), String> {
    if from == to {
        return Ok(());
    }
    if std::fs::copy(from, to).is_ok() {
        return Ok(());
    }
    let aside = to.with_extension(format!("old-{}.exe", std::process::id()));
    let _ = std::fs::rename(to, &aside);
    std::fs::copy(from, to).map(|_| ()).map_err(|e| format!("Castle could not be copied to {}: {e}", to.display()))
}

/// Puts a copy of `from` in place of `to`: made beside it first, so a copy that fails half way
/// leaves what was there.
fn replace_dir(from: &Path, to: &Path) -> Result<(), String> {
    let fresh = to.with_extension("new");
    let _ = std::fs::remove_dir_all(&fresh);
    let said = |e: std::io::Error| format!("{} could not be copied to {}: {e}", from.display(), to.display());
    if let Err(e) = copy_tree(from, &fresh) {
        let _ = std::fs::remove_dir_all(&fresh);
        return Err(said(e));
    }
    if to.exists() {
        std::fs::remove_dir_all(to).map_err(said)?;
    }
    std::fs::rename(&fresh, to).map_err(said)
}

/// A folder's own files and folders. Links are left out (a link or a junction is neither a file
/// nor a folder here): nothing outside `from` is read into a folder the box serves.
fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
    std::fs::create_dir_all(to)?;
    for entry in std::fs::read_dir(from)? {
        let entry = entry?;
        let kind = entry.file_type()?;
        let target = to.join(entry.file_name());
        if kind.is_dir() {
            copy_tree(&entry.path(), &target)?;
        } else if kind.is_file() {
            std::fs::copy(entry.path(), &target)?;
        }
    }
    Ok(())
}

fn quiet(program: &str) -> std::process::Command {
    let mut cmd = std::process::Command::new(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(0x0800_0000); // CREATE_NO_WINDOW
    }
    cmd.stdin(std::process::Stdio::null());
    cmd
}

fn sc_exe() -> String {
    std::env::var_os("SystemRoot").map(|r| PathBuf::from(r).join("System32").join("sc.exe").to_string_lossy().into_owned()).unwrap_or_else(|| "sc.exe".into())
}

fn sc(args: &[String]) -> Result<String, String> {
    let out = quiet(&sc_exe()).args(args).output().map_err(|e| format!("sc.exe could not run: {e}"))?;
    let text = String::from_utf8_lossy(&out.stdout).into_owned();
    if out.status.success() {
        Ok(text)
    } else {
        let said = text.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("").to_string();
        Err(format!("Windows refused \"sc {}\": {said}", args.first().map(String::as_str).unwrap_or("")))
    }
}

pub fn service_exists() -> bool {
    cfg!(windows) && quiet(&sc_exe()).args(["query", NAME]).output().is_ok_and(|o| o.status.success())
}

fn stop_service() -> Result<(), String> {
    let _ = sc(&["stop".to_string(), NAME.to_string()]);
    let until = std::time::Instant::now() + STOP_GRACE + Duration::from_secs(15);
    while std::time::Instant::now() < until {
        match sc(&["query".to_string(), NAME.to_string()]).ok().as_deref().and_then(sc_state) {
            Some(1) | None => return Ok(()),
            _ => std::thread::sleep(Duration::from_millis(500)),
        }
    }
    Err("the Castle service did not stop".into())
}

// ---- the service itself -------------------------------------------------------------------

#[cfg(not(windows))]
fn run() -> i32 {
    eprintln!("castled service run: Windows only");
    2
}

#[cfg(windows)]
fn run() -> i32 {
    windows::dispatch()
}

/// Asks the box on `port` to stop, as the desktop app does (POST /api/v1/box/stop).
fn ask_box_to_stop(port: u16, token: &str) -> bool {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    let request = format!("POST /api/v1/box/stop HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n");
    if stream.write_all(request.as_bytes()).is_err() {
        return false;
    }
    let mut answer = Vec::new();
    let _ = stream.take(4096).read_to_end(&mut answer);
    answer.starts_with(b"HTTP/1.1 200")
}

/// Whether the box on `port` answers /api/v1/hello.
fn answers(port: u16) -> bool {
    use std::io::{Read, Write};
    let addr = std::net::SocketAddr::from(([127, 0, 0, 1], port));
    let Ok(mut stream) = std::net::TcpStream::connect_timeout(&addr, Duration::from_millis(500)) else { return false };
    let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
    if stream.write_all(format!("GET /api/v1/hello HTTP/1.1\r\nHost: {addr}\r\nConnection: close\r\n\r\n").as_bytes()).is_err() {
        return false;
    }
    let mut answer = Vec::new();
    let _ = stream.take(4096).read_to_end(&mut answer);
    answer.starts_with(b"HTTP/1.1 200")
}

#[cfg(windows)]
mod windows {
    //! The Service Control Manager's side, in advapi32 directly.
    use super::*;
    use std::ffi::c_void;
    use std::process::{Child, Command, Stdio};
    use std::sync::atomic::{AtomicBool, AtomicIsize, AtomicU32, Ordering};
    use std::time::Instant;

    use chrono::{Datelike, Timelike};

    type Handler = unsafe extern "system" fn(u32, u32, *mut c_void, *mut c_void) -> u32;
    type Main = unsafe extern "system" fn(u32, *mut *mut u16);

    #[repr(C)]
    struct TableEntry {
        name: *mut u16,
        main: Option<Main>,
    }

    #[repr(C)]
    #[derive(Clone, Copy)]
    struct Status {
        kind: u32,
        state: u32,
        accepts: u32,
        exit: u32,
        specific: u32,
        checkpoint: u32,
        wait_hint: u32,
    }

    #[link(name = "advapi32")]
    unsafe extern "system" {
        fn StartServiceCtrlDispatcherW(table: *const TableEntry) -> i32;
        fn RegisterServiceCtrlHandlerExW(name: *const u16, handler: Handler, context: *mut c_void) -> isize;
        fn SetServiceStatus(handle: isize, status: *const Status) -> i32;
    }

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn SetThreadExecutionState(flags: u32) -> u32;
    }

    const OWN_PROCESS: u32 = 0x10;
    const STOPPED: u32 = 1;
    const START_PENDING: u32 = 2;
    const STOP_PENDING: u32 = 3;
    const RUNNING: u32 = 4;
    const ACCEPT_STOP: u32 = 0x1;
    const ACCEPT_SHUTDOWN: u32 = 0x4;
    const ACCEPT_PRESHUTDOWN: u32 = 0x100;
    const CONTROL_STOP: u32 = 1;
    const CONTROL_INTERROGATE: u32 = 4;
    const CONTROL_SHUTDOWN: u32 = 5;
    const CONTROL_PRESHUTDOWN: u32 = 0xF;
    const NO_ERROR: u32 = 0;
    const NOT_IMPLEMENTED: u32 = 120;
    const SPECIFIC_ERROR: u32 = 1066;
    const ES_CONTINUOUS: u32 = 0x8000_0000;
    const ES_SYSTEM_REQUIRED: u32 = 0x1;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;

    static HANDLE: AtomicIsize = AtomicIsize::new(0);
    static STOP: AtomicBool = AtomicBool::new(false);
    static CHECKPOINT: AtomicU32 = AtomicU32::new(0);

    fn wide(s: &str) -> Vec<u16> {
        s.encode_utf16().chain(std::iter::once(0)).collect()
    }

    fn report(state: u32, exit: u32, specific: u32) {
        let accepts = if state == RUNNING { ACCEPT_STOP | ACCEPT_SHUTDOWN | ACCEPT_PRESHUTDOWN } else { 0 };
        let pending = state == START_PENDING || state == STOP_PENDING;
        let status = Status {
            kind: OWN_PROCESS,
            state,
            accepts,
            exit,
            specific,
            checkpoint: if pending { CHECKPOINT.fetch_add(1, Ordering::SeqCst) + 1 } else { 0 },
            wait_hint: if pending { 60_000 } else { 0 },
        };
        let handle = HANDLE.load(Ordering::SeqCst);
        if handle != 0 {
            unsafe { SetServiceStatus(handle, &status) };
        }
    }

    unsafe extern "system" fn handler(control: u32, _kind: u32, _data: *mut c_void, _context: *mut c_void) -> u32 {
        match control {
            CONTROL_STOP | CONTROL_SHUTDOWN | CONTROL_PRESHUTDOWN => {
                STOP.store(true, Ordering::SeqCst);
                report(STOP_PENDING, NO_ERROR, 0);
                NO_ERROR
            }
            CONTROL_INTERROGATE => NO_ERROR,
            _ => NOT_IMPLEMENTED,
        }
    }

    unsafe extern "system" fn service_main(_argc: u32, _argv: *mut *mut u16) {
        let name = wide(NAME);
        let handle = unsafe { RegisterServiceCtrlHandlerExW(name.as_ptr(), handler, std::ptr::null_mut()) };
        if handle == 0 {
            return;
        }
        HANDLE.store(handle, Ordering::SeqCst);
        report(START_PENDING, NO_ERROR, 0);
        report(RUNNING, NO_ERROR, 0);
        let renewed = supervise();
        // After an update the supervisor ends "with an error" so Windows starts the new one.
        if renewed { report(STOPPED, SPECIFIC_ERROR, RESTART_CODE as u32) } else { report(STOPPED, NO_ERROR, 0) }
    }

    pub fn dispatch() -> i32 {
        let mut name = wide(NAME);
        let table = [TableEntry { name: name.as_mut_ptr(), main: Some(service_main) }, TableEntry { name: std::ptr::null_mut(), main: None }];
        if unsafe { StartServiceCtrlDispatcherW(table.as_ptr()) } == 0 {
            eprintln!("castled service run: only Windows starts this (it is the Castle service)");
            return 1;
        }
        0
    }

    fn log(line: &str) {
        let dir = log_dir();
        let _ = std::fs::create_dir_all(&dir);
        let file = dir.join(LOG);
        if std::fs::metadata(&file).is_ok_and(|m| m.len() > LOG_MAX) {
            let _ = std::fs::rename(&file, dir.join(LOG_BEFORE));
        }
        if let Ok(mut f) = std::fs::OpenOptions::new().create(true).append(true).open(&file) {
            use std::io::Write;
            let _ = writeln!(f, "[castle service {}] {line}", chrono::Local::now().format("%F %T"));
        }
    }

    fn spawn(dir: &Path, cfg: &ServiceConfig) -> Result<Child, String> {
        use std::os::windows::process::CommandExt;
        let logs = log_dir();
        let _ = std::fs::create_dir_all(&logs);
        let file = std::fs::OpenOptions::new().create(true).append(true).open(logs.join(LOG)).map_err(|e| e.to_string())?;
        let mut cmd = Command::new(dir.join(EXE));
        cmd.args(child_args(cfg, web_dir(dir).as_deref())).stdin(Stdio::null()).stdout(file.try_clone().map_err(|e| e.to_string())?).stderr(file).creation_flags(CREATE_NO_WINDOW);
        let system32 = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32");
        let path = child_path(std::env::var_os("PATH"), &system32, crate::service_paths::admin_only_folders);
        for (key, value) in child_env(cfg).into_iter().chain(path) {
            cmd.env(key, value);
        }
        cmd.spawn().map_err(|e| format!("the box could not start: {e}"))
    }

    fn token(cfg: &ServiceConfig) -> String {
        std::fs::read_to_string(cfg.data.join(".castle").join("token")).map(|t| t.trim().to_string()).unwrap_or_default()
    }

    /// Stops the box: asked first, ended after STOP_GRACE.
    fn stop_child(child: &mut Child, cfg: &ServiceConfig) {
        let asked = ask_box_to_stop(cfg.port, &token(cfg));
        let until = Instant::now() + STOP_GRACE;
        while asked && matches!(child.try_wait(), Ok(None)) && Instant::now() < until {
            report(STOP_PENDING, NO_ERROR, 0);
            std::thread::sleep(Duration::from_millis(500));
        }
        let _ = child.kill();
        let _ = child.wait();
    }

    /// Sleeps `wait`, a second at a time, unless the service is told to stop. True when told.
    fn rest(wait: Duration) -> bool {
        let until = Instant::now() + wait;
        while Instant::now() < until {
            if STOP.load(Ordering::SeqCst) {
                return true;
            }
            std::thread::sleep(Duration::from_secs(1));
        }
        STOP.load(Ordering::SeqCst)
    }

    /// Runs the box until the service is stopped. True when it ends to run a newer build.
    fn supervise() -> bool {
        // The computer stays awake while the service runs, signed in or not (the lid is the power
        // plan's, which the app set).
        unsafe { SetThreadExecutionState(ES_CONTINUOUS | ES_SYSTEM_REQUIRED) };
        let dir = install_dir();
        let mut quick = 0u32;
        let mut last_look: Option<i64> = None;
        loop {
            let Some(cfg) = read_config(&dir) else {
                log("service.json is missing or broken; waiting");
                if rest(Duration::from_secs(60)) {
                    return false;
                }
                continue;
            };
            let started = Instant::now();
            let mut child = match spawn(&dir, &cfg) {
                Ok(c) => c,
                Err(e) => {
                    log(&e);
                    if rest(backoff(quick)) {
                        return false;
                    }
                    quick += 1;
                    continue;
                }
            };
            log(&format!("box started (windows-{}), {}", cfg.build, cfg.data.display()));
            let status = loop {
                if STOP.load(Ordering::SeqCst) {
                    stop_child(&mut child, &cfg);
                    log("stopped");
                    return false;
                }
                if let Ok(Some(status)) = child.try_wait() {
                    break Some(status);
                }
                let now = chrono::Local::now();
                let today = now.date_naive().num_days_from_ce() as i64;
                if update_due(now.hour(), today, last_look) {
                    last_look = Some(today);
                    match update(&dir, &cfg, &mut child) {
                        Updated::Renewed => return true,
                        Updated::Not(why) => {
                            if !why.is_empty() {
                                log(&why)
                            }
                        }
                    }
                    if let Ok(Some(status)) = child.try_wait() {
                        break Some(status);
                    }
                }
                std::thread::sleep(Duration::from_secs(1));
            };
            let code = status.and_then(|s| s.code());
            if code == Some(RESTART_CODE) {
                log("the box asked to start again");
                quick = 0;
                continue;
            }
            quick = if started.elapsed() >= HEALTHY_AFTER { 0 } else { quick + 1 };
            let wait = backoff(quick.saturating_sub(1));
            log(&format!("the box stopped ({code:?}); starting it again in {} s", wait.as_secs()));
            if rest(wait) {
                return false;
            }
        }
    }

    enum Updated {
        Renewed,
        Not(String),
    }

    /// Tonight's look for a newer promoted, signed build; put in place and checked when there is
    /// one. On success the supervisor ends so Windows starts the new one.
    fn update(dir: &Path, cfg: &ServiceConfig, child: &mut Child) -> Updated {
        let setup = crate::setup::Setup::read(&cfg.data.join(".castle")).unwrap_or_default();
        if !setup.updates {
            return Updated::Not("updates are off in Castle setup".into());
        }
        let found = match fetch_ready(cfg) {
            Ok(Some(found)) => found,
            Ok(None) => return Updated::Not(String::new()),
            Err(why) => return Updated::Not(format!("update: {why}")),
        };
        let (n, bytes) = found;
        let new = dir.join(NEW);
        if std::fs::write(&new, &bytes).is_err() {
            return Updated::Not("update: no room to put the new build".into());
        }
        log(&format!("installing windows-{n}, signed by {}", crate::release::SIGNER));
        stop_child(child, cfg);
        let (exe, prev) = (dir.join(EXE), dir.join(PREV));
        let _ = std::fs::remove_file(&prev);
        if std::fs::rename(&exe, &prev).is_err() || std::fs::rename(&new, &exe).is_err() {
            let _ = std::fs::rename(&prev, &exe);
            if let Ok(c) = spawn(dir, cfg) {
                *child = c;
            }
            return Updated::Not("update: the old build could not be moved aside".into());
        }
        let mut next = cfg.clone();
        match spawn(dir, cfg) {
            Ok(mut c) => {
                let until = Instant::now() + HELLO_WITHIN;
                while Instant::now() < until && !answers(cfg.port) && matches!(c.try_wait(), Ok(None)) {
                    std::thread::sleep(Duration::from_secs(2));
                }
                if answers(cfg.port) {
                    next.build = n;
                    next.stamped = true;
                    let _ = write_config(&dir.join(CONFIG), &next);
                    log(&format!("windows-{n} answers; the service starts again on it"));
                    stop_child(&mut c, cfg);
                    return Updated::Renewed;
                }
                stop_child(&mut c, cfg);
            }
            Err(e) => log(&e),
        }
        // Put back, and never try this build again.
        let _ = std::fs::remove_file(&exe);
        let _ = std::fs::rename(&prev, &exe);
        next.refused.push(n);
        let _ = write_config(&dir.join(CONFIG), &next);
        if let Ok(c) = spawn(dir, cfg) {
            *child = c;
        }
        Updated::Not(format!("windows-{n} did not answer within two minutes: put back, not tried again"))
    }

    /// The newest promoted, signed windows-N newer than this one: its number and its castled.
    fn fetch_ready(cfg: &ServiceConfig) -> Result<Option<(u64, Vec<u8>)>, String> {
        use sha2::Digest;
        let client = reqwest::blocking::Client::builder().user_agent("castle-box").timeout(Duration::from_secs(600)).build().map_err(|e| e.to_string())?;
        let get = |url: &str| -> Result<Vec<u8>, String> {
            let r = client.get(url).header("Accept", "application/vnd.github+json").send().map_err(|_| "GitHub could not be reached".to_string())?;
            if !r.status().is_success() {
                return Err(format!("GitHub said {}", r.status()));
            }
            r.bytes().map(|b| b.to_vec()).map_err(|e| e.to_string())
        };
        let list: serde_json::Value = serde_json::from_slice(&get("https://api.github.com/repos/YEAHDOGS/castle/releases?per_page=50")?).map_err(|e| e.to_string())?;
        let after = cfg.build.max(crate::release::built());
        let Some(found) = crate::release::newest_promoted(&list, "windows", after, &cfg.refused, &[RELEASE_FILE]) else { return Ok(None) };
        let sums = get(found.url(crate::release::SUMS).unwrap_or_default())?;
        let sig = get(found.url(crate::release::SIG).unwrap_or_default())?;
        crate::release::verify_for(&sums, &sig, &found.tag).map_err(|why| format!("{}: {why}; not installed", found.tag))?;
        let want = crate::release::sums_entry(&String::from_utf8_lossy(&sums), RELEASE_FILE).ok_or(format!("{} lists no {RELEASE_FILE}", found.tag))?;
        let exe = get(found.url(RELEASE_FILE).unwrap_or_default())?;
        let got: String = sha2::Sha256::digest(&exe).iter().map(|b| format!("{b:02x}")).collect();
        if got != want {
            return Err(format!("{}: the download does not match its signed SHA256SUMS", found.tag));
        }
        Ok(Some((found.n, exe)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_box_runs_with_the_owners_folder_named_never_handed_on() {
        let cfg = ServiceConfig { data: PathBuf::from(r"D:\Castle"), port: 8787, profile: Some(PathBuf::from(r"C:\Users\owner")), ..Default::default() };
        let args: Vec<String> = child_args(&cfg, None).iter().map(|a| a.to_string_lossy().into_owned()).collect();
        assert_eq!(args, ["--data", r"D:\Castle", "--bind", "127.0.0.1:8787"]);
        let env = child_env(&cfg);
        assert!(env.contains(&(CHILD_ENV.to_string(), "1".into())));
        assert!(env.contains(&(crate::service_paths::OWNER_PROFILE_ENV.to_string(), r"C:\Users\owner".into())));
        // The owner's own settings folders would reach every program the box starts as SYSTEM.
        for name in ["USERPROFILE", "HOME", "APPDATA", "LOCALAPPDATA", "PATH"] {
            assert!(!env.iter().any(|(k, _)| k == name), "{name}");
        }
        assert_eq!(child_env(&ServiceConfig::default()).len(), 1, "no profile: only the marker");
        // What the box may run as SYSTEM comes from service.json, never from looking around.
        let mut named = ServiceConfig { phoenix: Some(PathBuf::from(r"C:\Program Files\Phoenix")), node: Some(PathBuf::from(r"C:\Program Files\nodejs\node.exe")), ..Default::default() };
        named.tools.insert("ffmpeg".into(), PathBuf::from(r"C:\Program Files\ffmpeg\bin\ffmpeg.exe"));
        let env = child_env(&named);
        assert!(env.contains(&("CASTLE_PHOENIX_DIR".to_string(), r"C:\Program Files\Phoenix".into())));
        assert!(env.contains(&("CASTLE_NODE".to_string(), r"C:\Program Files\nodejs\node.exe".into())));
        assert!(env.contains(&("CASTLE_TOOL_FFMPEG".to_string(), r"C:\Program Files\ffmpeg\bin\ffmpeg.exe".into())));
        assert!(!env.iter().any(|(k, _)| k == "CASTLE_AI_DIR"));
    }

    #[cfg(windows)]
    #[test]
    fn the_box_path_leaves_out_folders_others_can_change() {
        let path = std::env::join_paths([r"C:\Users\owner\bin", r"C:\Program Files\Git\cmd", r"C:\Windows\System32"]).unwrap();
        let env = child_path(Some(path), Path::new(r"C:\Windows\System32"), |asked| asked.iter().map(|p| if p.starts_with(r"C:\Program Files") { Ok(()) } else { Err("no".into()) }).collect());
        assert_eq!(env[0], ("PATH".to_string(), OsString::from(r"C:\Windows\System32;C:\Program Files\Git\cmd")));
        assert_eq!(env[1], (crate::service_paths::DROPPED_PATH_ENV.to_string(), OsString::from(r"C:\Users\owner\bin")));
    }

    #[test]
    fn crashes_wait_longer_and_longer_up_to_five_minutes() {
        assert_eq!(backoff(0), Duration::from_secs(5));
        assert_eq!(backoff(1), Duration::from_secs(10));
        assert_eq!(backoff(3), Duration::from_secs(40));
        assert_eq!(backoff(7), Duration::from_secs(300));
        assert_eq!(backoff(40), Duration::from_secs(300));
    }

    #[test]
    fn updates_are_looked_for_once_a_night() {
        assert!(update_due(4, 100, None));
        assert!(update_due(5, 100, Some(99)));
        assert!(!update_due(5, 100, Some(100)), "once a day");
        assert!(!update_due(3, 100, None) && !update_due(6, 100, None) && !update_due(14, 100, None));
    }

    #[test]
    fn sc_query_state_is_read() {
        let running = "\r\nSERVICE_NAME: CastleBox \r\n        TYPE               : 10  WIN32_OWN_PROCESS  \r\n        STATE              : 4  RUNNING \r\n                                (STOPPABLE, NOT_PAUSABLE, ACCEPTS_PRESHUTDOWN)\r\n";
        assert_eq!(sc_state(running), Some(4));
        assert_eq!(sc_state("        STATE              : 1  STOPPED"), Some(1));
        assert_eq!(sc_state("[SC] EnumQueryServicesStatus:OpenService FAILED 1060"), None);
    }

    #[test]
    fn signed_in_people_may_start_the_service_and_nothing_more() {
        let default = "D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)(A;;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;BA)(A;;CCLCSWLOCRRC;;;IU)(A;;CCLCSWLOCRRC;;;SU)S:(AU;FA;CCDCLCSWRPWPDTLOCRSDRCWDWO;;;WD)";
        let set = sddl_with_start(default);
        assert!(set.contains("(A;;CCLCSWLOCRRCRP;;;IU)"), "{set}");
        assert!(set.contains("(A;;CCLCSWLOCRRC;;;SU)"), "services untouched");
        assert!(!set.contains(";;;IU)(A;;CCLCSWLOCRRC;;;IU)"));
        assert_eq!(sddl_with_start(&set), set, "twice is the same");
        let none = sddl_with_start("D:(A;;CCLCSWRPWPDTLOCRRC;;;SY)");
        assert_eq!(none, "D:(A;;CCLCSWRPLOCRRC;;;IU)(A;;CCLCSWRPWPDTLOCRRC;;;SY)");
    }

    #[test]
    fn install_and_remove_plans() {
        let (from, dir, logs) = (Path::new(r"C:\Users\o\AppData\Local\Castle\castled.exe"), Path::new(r"C:\Program Files\Castle Box"), Path::new(r"C:\ProgramData\Castle"));
        let fresh = plan_install(false, Some(from), None, dir, logs);
        assert!(!fresh.contains(&Step::StopService), "nothing to stop the first time");
        assert!(fresh.contains(&Step::Copy(from.to_path_buf(), dir.join(EXE))));
        assert!(!fresh.iter().any(|s| matches!(s, Step::CopyDir(..))), "no web app beside this castled: none copied");
        assert!(fresh.iter().any(|s| matches!(s, Step::Sc(a) if a[0] == "create" && a.contains(&"auto".to_string()) && a.contains(&bin_path(dir)))));
        assert!(fresh.iter().any(|s| matches!(s, Step::Sc(a) if a[0] == "failure" && a.iter().any(|x| x.starts_with("restart/")))));
        assert_eq!(fresh.last(), Some(&Step::StartService));
        let again = plan_install(true, Some(from), None, dir, logs);
        assert_eq!(again[2], Step::StopService, "stopped before its program is replaced");
        assert!(again.iter().any(|s| matches!(s, Step::Sc(a) if a[0] == "config")));
        let gone = plan_remove(true, dir, logs, &[]);
        assert_eq!(gone[0], Step::StopService);
        assert_eq!(gone[1], Step::Sc(vec!["delete".into(), NAME.into()]));
        assert!(gone.contains(&Step::Remove(dir.to_path_buf())));
        assert!(gone.contains(&Step::Remove(logs.to_path_buf())));
        assert_eq!(bin_path(dir), format!("\"{}\" service run", dir.join(EXE).display()));
    }

    #[test]
    fn install_flags() {
        let args: Vec<String> = ["--data", r"D:\Castle", "--port", "8790", "--profile", r"C:\Users\o", "--build", "41", "--report", r"C:\t\r.txt"].iter().map(|s| s.to_string()).collect();
        let (cfg, report, dry) = parse_install(&args).unwrap();
        assert_eq!((cfg.port, cfg.build, dry), (8790, 41, false));
        assert_eq!(report.as_deref(), Some(Path::new(r"C:\t\r.txt")));
        assert!(parse_install(&["--data".into(), "relative".into()]).is_err());
        assert!(parse_install(&["--what".into()]).is_err());
    }

    #[test]
    fn service_json_keeps_what_it_does_not_know() {
        let cfg: ServiceConfig = serde_json::from_str(r#"{"data":"D:\\Castle","port":8787}"#).unwrap();
        assert_eq!((cfg.build, cfg.refused.len()), (0, 0));
        assert!(!cfg.stamped, "a service.json from before: its build is not known to be the program there");
    }

    #[test]
    fn the_build_number_is_always_the_program_that_is_there() {
        let was = |build, stamped| ServiceConfig { build, stamped, ..Default::default() };
        // The first install: this castled, with its own number.
        assert_eq!(stamp(48, None, false), (true, 48));
        // Reinstalled (the vault moved) after the service updated itself to windows-50 overnight:
        // the newer one stays, and so does its number.
        assert_eq!(stamp(48, Some(&was(50, true)), true), (false, 50));
        // The app brings a newer or the same build: copied, with the number of what was copied.
        assert_eq!(stamp(51, Some(&was(50, true)), true), (true, 51));
        assert_eq!(stamp(50, Some(&was(50, true)), true), (true, 50));
        // Never the old number over a different program: a service.json from before said 50 over
        // whatever was last copied, so nothing is kept on its word.
        assert_eq!(stamp(48, Some(&was(50, false)), true), (true, 48));
        // The newer program is gone (only service.json is left): this one, with its own number.
        assert_eq!(stamp(48, Some(&was(50, true)), false), (true, 48));
        // A castled made by hand does not know its number: installed as asked, said to be 0, so
        // the service's updater takes the newest promoted build over it.
        assert_eq!(stamp(0, Some(&was(50, true)), true), (true, 0));
        assert_eq!(stamp(0, None, false), (true, 0));
    }

    #[test]
    fn the_newer_castled_stays_and_the_web_app_is_still_brought() {
        let (from, dir, logs) = (Path::new("app").join("castled.exe"), Path::new("srv").join("Castle Box"), Path::new("data").join("Castle"));
        let web = Path::new("app").join(WEB);
        let kept = plan_install(true, None, Some(&web), &dir, &logs);
        assert!(!kept.iter().any(|s| matches!(s, Step::Copy(..))), "the castled there is newer: not put back");
        assert!(kept.contains(&Step::CopyDir(web.clone(), dir.join(WEB))));
        assert!(kept.contains(&Step::WriteConfig(dir.join(CONFIG))), "service.json is still written (a new vault)");
        assert_eq!(kept.last(), Some(&Step::StartService));
        let both = plan_install(true, Some(&from), Some(&web), &dir, &logs);
        let at = |want: &Step| both.iter().position(|s| s == want).unwrap();
        assert!(at(&Step::StopService) < at(&Step::Copy(from.clone(), dir.join(EXE))));
        assert!(at(&Step::CopyDir(web.clone(), dir.join(WEB))) < at(&Step::StartService), "there before the box starts");
    }

    #[test]
    fn the_box_serves_the_web_app_beside_it() {
        let cfg = ServiceConfig { data: PathBuf::from("vault"), port: 8787, ..Default::default() };
        let dir = std::env::temp_dir().join(format!("castle-winservice-web-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(dir.join(WEB)).unwrap();
        assert_eq!(web_dir(&dir), None, "a folder with no app in it is not served");
        std::fs::write(dir.join(WEB).join(WEB_INDEX), "<!doctype html>").unwrap();
        assert_eq!(web_dir(&dir), Some(dir.join(WEB)));
        let args = child_args(&cfg, web_dir(&dir).as_deref());
        let at = args.iter().position(|a| a == "--web").expect("--web is passed");
        assert_eq!(args[at + 1], dir.join(WEB).into_os_string());
        assert_eq!(&args[..4], ["--data", "vault", "--bind", "127.0.0.1:8787"].map(OsString::from));
        // Put in place whole, links left out, and what was there before replaced.
        let (from, to) = (dir.join(WEB), dir.join("installed").join(WEB));
        std::fs::create_dir_all(from.join("assets")).unwrap();
        std::fs::write(from.join("assets").join("app.js"), "1").unwrap();
        std::fs::create_dir_all(&to).unwrap();
        std::fs::write(to.join("old.js"), "0").unwrap();
        replace_dir(&from, &to).unwrap();
        assert!(to.join(WEB_INDEX).is_file() && to.join("assets").join("app.js").is_file());
        assert!(!to.join("old.js").exists(), "the build before is gone");
        assert!(!to.with_extension("new").exists());
        // A copy that cannot be made leaves the one that was there.
        assert!(replace_dir(&dir.join("not-there"), &to).is_err());
        assert!(to.join(WEB_INDEX).is_file());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn removing_the_service_never_removes_a_vault() {
        let (dir, logs) = (Path::new("srv").join("Castle Box"), Path::new("data").join("Castle"));
        let whole = |steps: &[Step], folder: &Path| steps.contains(&Step::Remove(folder.to_path_buf()));
        // The vault somewhere else (as it always should be): both folders go.
        let plain = plan_remove(true, &dir, &logs, &[Path::new("home").join("Castle")]);
        assert!(whole(&plain, &dir) && whole(&plain, &logs));
        // The vault is the log folder, in it, or around it: only the log files go.
        for vault in [logs.clone(), logs.join("Vault"), Path::new("data").to_path_buf(), Path::new("DATA").join("castle")] {
            let steps = plan_remove(true, &dir, &logs, std::slice::from_ref(&vault));
            assert!(!whole(&steps, &logs), "{}", vault.display());
            assert!(steps.contains(&Step::Remove(logs.join(LOG))) && steps.contains(&Step::Remove(logs.join(LOG_BEFORE))));
            assert!(whole(&steps, &dir), "the service's own folder still goes");
            assert!(!steps.iter().any(|s| matches!(s, Step::Remove(p) if *p == vault)), "{}", vault.display());
        }
        // The vault in the service's own folder: the service's files go, the folder stays.
        let inside = plan_remove(false, &dir, &logs, &[dir.join("Vault")]);
        assert!(!whole(&inside, &dir));
        for file in [EXE, PREV, NEW, CONFIG] {
            assert!(inside.contains(&Step::Remove(dir.join(file))), "{file}");
        }
        assert!(whole(&inside, &logs));
        // A folder that only starts with the same letters is another folder.
        let beside = plan_remove(true, &dir, &logs, &[Path::new("data").join("Castle Vault")]);
        assert!(whole(&beside, &logs));
    }
}

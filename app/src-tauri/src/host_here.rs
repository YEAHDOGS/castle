//! "Use this as a Castle" (notes/self-host.md): the pieces of the setup wizard only the desktop
//! app can do, because they are about this computer rather than the box.
//!
//! - `host_state`: whether Castle starts at sign-in, keeps running with its window closed, and
//!   keeps the computer awake; where the vault is; whether Docker is installed.
//! - `host_here`: all three on (or off) at once: a castle must run day and night.
//! - `set_vault`: where the box keeps its files (`box.json` `data`). The box is restarted there.
//! - `host_health`: one line of what works, for the wizard and Settings.
//!
//! On Windows "on" also installs the Castle service (host_service.rs, castled winservice.rs),
//! through one Windows permission prompt: the box then runs before anyone signs in and after
//! every restart, and the app at sign-in is only the tray icon and the window. "Off" removes it.
//! "On" with the service there but stopped (Health says "Stopped", and its FIX is this) starts
//! it, with no prompt; only if Windows will not is it set up again through the prompt.
//!
//! Keeping awake: on Windows the power plan's "sleep after", "hibernate after" and "when I close
//! the lid" while on power are set to never (powercfg, no administrator needed, no window). What
//! they were is kept first (`power-before.json` in the app's settings folder), and off puts those
//! back (Windows' defaults only if nothing was kept). On Linux a `systemd-inhibit` child blocks sleep and the lid switch while
//! the app runs; on macOS `caffeinate`. Both end with the app.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;

use serde::Serialize;
use tauri::Manager;

/// The child keeping a Linux or macOS computer awake, while the app runs.
#[derive(Default)]
pub struct Awake {
  child: Mutex<Option<Child>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct HostState {
  /// The desktop app can host here at all (not on phones).
  pub possible: bool,
  pub start_at_sign_in: bool,
  pub keep_running: bool,
  pub keep_awake: bool,
  pub vault: String,
  pub docker: bool,
  pub os: &'static str,
  /// Windows: the Castle service is installed (runs with nobody signed in).
  pub service: bool,
  /// Windows: it is running now.
  pub service_running: bool,
}

fn docker_installed() -> bool {
  let exe = if cfg!(windows) { "docker.exe" } else { "docker" };
  std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(exe).is_file()))
}

#[tauri::command(async)]
pub(crate) fn host_state(app: tauri::AppHandle) -> Result<HostState, String> {
  let (_, config) = crate::read_config(&app)?;
  let vault = crate::vault_folder(&app, &config)?;
  let settings = app.state::<crate::ServerState>().settings.lock().map(|s| *s).unwrap_or_default();
  let service = crate::host_service::state();
  Ok(HostState {
    possible: cfg!(desktop),
    start_at_sign_in: crate::server::sign_in_entry(crate::server::SIGN_IN_NAME).is_some(),
    keep_running: settings.keep_running,
    keep_awake: settings.keep_awake,
    vault: vault.to_string_lossy().to_string(),
    docker: docker_installed(),
    os: std::env::consts::OS,
    service: service != crate::host_service::Service::Missing,
    service_running: service == crate::host_service::Service::Running,
  })
}

/// Start at sign-in, keep running, keep awake: all on, or all off.
#[tauri::command(async)]
pub(crate) fn host_here(app: tauri::AppHandle, on: bool) -> Result<HostState, String> {
  #[cfg(desktop)]
  {
    // Windows: the service first; if the person says no at the prompt, nothing else changes.
    if cfg!(windows) {
      set_service(&app, on)?;
    }
    crate::set_start_at_sign_in(&app, on);
    crate::set_keep_running(&app, on);
    keep_awake(&app, on)?;
    set_awake_setting(&app, on);
    hold_awake(&app, on);
  }
  host_state(app)
}

/// The Castle service on (installed with this vault and port, or started when it is there but
/// stopped) or off (removed). On, the box the app was running stops first, so the service can
/// take its port.
fn set_service(app: &tauri::AppHandle, on: bool) -> Result<(), String> {
  use crate::host_service::Change;
  let change = crate::host_service::change(on, crate::host_service::state());
  if change == Change::Nothing {
    return Ok(());
  }
  let castled = crate::daemon_path().ok_or("This build of Castle has no box inside it")?;
  let (dir, config) = crate::read_config(app)?;
  if change == Change::Remove {
    crate::host_service::remove(&castled, &dir)?;
    let again = app.clone();
    std::thread::spawn(move || crate::start_box(&again));
    return Ok(());
  }
  if config.tunnel.is_some() {
    return Err("This Castle connects to a box elsewhere".into());
  }
  // Health's "Stopped" FIX: the service is there but not running. Windows starts it with no
  // permission prompt, and the app connects once its box answers. If Windows will not (the
  // service was set up before signed-in people were let start it, or is turned off), it is
  // set up again through the prompt, which also starts it.
  if change == Change::Start && crate::host_service::start().is_ok() {
    return crate::start_box(app).map(|_| ());
  }
  let installed = install_service(app, &castled, &dir, &config);
  let started = crate::start_box(app);
  installed.and(started.map(|_| ()))
}

fn install_service(app: &tauri::AppHandle, castled: &std::path::Path, dir: &std::path::Path, config: &crate::BoxConfig) -> Result<(), String> {
  let data = crate::vault_folder(app, config)?;
  std::fs::create_dir_all(&data).map_err(|e| format!("Can't create {}: {e}", data.display()))?;
  let port = config.port.unwrap_or(crate::DEFAULT_PORT);
  let profile = app.path().home_dir().ok();
  let clonewars = crate::clonewars_folder(app, config);
  crate::stop_box(app);
  crate::host_service::install(castled, dir, &data, port, profile.as_deref(), config.arcade.as_deref(), clonewars.as_deref())
}

/// What works on this host, for the Health line (the page adds castle.dogs.red and updates).
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Health {
  /// running | stopped | starting | missing (Windows), or none (elsewhere).
  service: &'static str,
  /// Never sleeps on power, lid closed too (Windows reads the power plan now). None: unknown.
  awake: Option<bool>,
  way_in: crate::way_in::WayIn,
}

#[tauri::command(async)]
pub(crate) fn host_health(app: tauri::AppHandle) -> Health {
  use crate::host_service::Service;
  let service = if !cfg!(windows) {
    "none"
  } else {
    match crate::host_service::state() {
      Service::Running => "running",
      Service::Stopped => "stopped",
      Service::Changing => "starting",
      Service::Missing => "missing",
    }
  };
  let awake = if cfg!(windows) { never_sleeps() } else { app.state::<crate::ServerState>().settings.lock().ok().map(|s| s.keep_awake) };
  Health { service, awake, way_in: crate::way_in::read(&app) }
}

/// Whether the power plan in use never sleeps on power, lid closed included.
#[cfg(windows)]
fn never_sleeps() -> Option<bool> {
  let values: Option<Vec<u32>> = POWER.iter().map(|(sub, setting, _)| powercfg(&["/query", "SCHEME_CURRENT", sub, setting]).as_deref().and_then(ac_value)).collect();
  values.map(|v| v.iter().all(|&x| x == 0))
}

#[cfg(not(windows))]
fn never_sleeps() -> Option<bool> {
  None
}

fn set_awake_setting(app: &tauri::AppHandle, on: bool) {
  let state = app.state::<crate::ServerState>();
  let saved = match state.settings.lock() {
    Ok(mut settings) => {
      settings.keep_awake = on;
      Some(*settings)
    }
    Err(_) => None,
  };
  if let (Some(settings), Ok(dir)) = (saved, app.path().app_config_dir()) {
    let _ = crate::server::save_settings(&dir, settings);
  }
}

/// A fresh box already has empty folders, a token and logs. Never follow a link
/// out of the vault, or leave behind a paired castle, a storage root or trash.
fn empty_vault(root: &Path) -> std::io::Result<bool> {
  let meta = root.join(".castle");
  let mut todo = vec![root.to_path_buf()];
  while let Some(dir) = todo.pop() {
    for entry in std::fs::read_dir(&dir)? {
      let entry = entry?;
      let path = entry.path();
      if dir == meta && !matches!(entry.file_name().to_str(), Some("door-pair.json" | "storage.json" | "trash" | "tmp")) {
        continue;
      }
      let info = entry.metadata()?;
      #[cfg(windows)]
      {
        use std::os::windows::fs::MetadataExt;
        if info.file_attributes() & 0x400 != 0 { // reparse point, including junctions
          return Ok(false);
        }
      }
      if !info.is_dir() {
        return Ok(false);
      }
      todo.push(path);
    }
  }
  Ok(true)
}

/// Keep the exact old settings (including an absent box.json) until Windows accepts the change.
fn change_vault(file: &Path, folder: &Path, install: impl FnOnce() -> Result<(), String>) -> Result<(), String> {
  let before = match std::fs::read(file) {
    Ok(bytes) => Some(bytes),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => None,
    Err(e) => return Err(format!("Can't read {}: {e}", file.display())),
  };
  let mut raw: serde_json::Value = serde_json::from_slice(before.as_deref().unwrap_or(b"{}")).map_err(|e| e.to_string())?;
  raw["data"] = serde_json::Value::String(folder.to_string_lossy().to_string());
  let bytes = serde_json::to_vec_pretty(&raw).map_err(|e| e.to_string())?;
  std::fs::write(file, bytes).map_err(|e| format!("Can't save {}: {e}", file.display()))?;
  if let Err(why) = install() {
    match before {
      Some(bytes) => std::fs::write(file, bytes),
      None => std::fs::remove_file(file),
    }.map_err(|e| format!("{why} Could not restore {}: {e}", file.display()))?;
    return Err(why);
  }
  Ok(())
}

#[tauri::command(async)]
pub(crate) fn set_vault(app: tauri::AppHandle, path: String, install: Option<bool>) -> Result<crate::LocalBox, String> {
  let folder = PathBuf::from(path.trim());
  if !folder.is_absolute() {
    return Err("Pick a whole folder".into());
  }
  let (dir, mut config) = crate::read_config(&app)?;
  if config.tunnel.is_some() {
    return Err("This Castle connects to a box elsewhere".into());
  }
  let old = crate::vault_folder(&app, &config)?;
  if old != folder {
    match empty_vault(&old) {
      Ok(true) => {}
      Ok(false) => return Err(format!("Castle already uses {}. Your files stay there. Keep that drive as Main.", old.display())),
      Err(e) => return Err(format!("Can't check {}. Connect that drive and try again. {e}", old.display())),
    }
    std::fs::create_dir_all(&folder).map_err(|e| format!("Can't use {}: {e}", folder.display()))?;
    config.data = Some(folder.clone());
    // Include the wizard's first service install in the same rollback as a reinstall.
    let service = cfg!(windows) && (install.unwrap_or(false) || crate::host_service::installed());
    let changed = change_vault(&dir.join(crate::CONFIG_FILE), &folder, || {
      if service {
        let castled = crate::daemon_path().ok_or("This build of Castle has no box inside it")?;
        install_service(&app, &castled, &dir, &config)
      } else {
        crate::stop_box(&app);
        Ok(())
      }
    });
    // On failure, restart only after the old settings are back.
    let started = crate::start_box(&app);
    changed?;
    return started;
  }
  crate::start_box(&app)
}

/// The power settings keeping awake changes, on power (AC): (subgroup, setting, Windows' default).
/// Sleep and hibernate are in seconds; the lid's 1 is "sleep".
#[cfg_attr(not(windows), allow(dead_code))]
const POWER: [(&str, &str, u32); 3] = [("SUB_SLEEP", "STANDBYIDLE", 1800), ("SUB_SLEEP", "HIBERNATEIDLE", 10800), ("SUB_BUTTONS", "LIDACTION", 1)];
#[cfg_attr(not(windows), allow(dead_code))]
const POWER_BEFORE: &str = "power-before.json";

/// The "on power" value in `powercfg /query` output. The labels are in Windows' own language,
/// so it is read by shape: the last two hex values are the AC and then the DC setting.
#[cfg_attr(not(windows), allow(dead_code))]
fn ac_value(query: &str) -> Option<u32> {
  let hex: Vec<u32> = query.lines().filter_map(|line| line.rsplit_once(": 0x").and_then(|(_, v)| u32::from_str_radix(v.trim(), 16).ok())).collect();
  (hex.len() >= 2).then(|| hex[hex.len() - 2])
}

#[cfg(windows)]
fn powercfg(args: &[&str]) -> Option<String> {
  use std::os::windows::process::CommandExt;
  let out = Command::new("powercfg.exe").args(args).stdin(Stdio::null()).stderr(Stdio::null()).creation_flags(crate::CREATE_NO_WINDOW).output().ok()?;
  out.status.success().then(|| String::from_utf8_lossy(&out.stdout).into_owned())
}

/// Sets the power plan (Windows) so a computer on power never sleeps, lid closed included, and
/// puts back what it was when turned off.
#[cfg(windows)]
fn keep_awake(app: &tauri::AppHandle, on: bool) -> Result<(), String> {
  let kept = app.path().app_config_dir().map_err(|e| e.to_string())?.join(POWER_BEFORE);
  let before: Option<Vec<u32>> = std::fs::read(&kept).ok().and_then(|b| serde_json::from_slice(&b).ok()).filter(|v: &Vec<u32>| v.len() == POWER.len());
  let values: Vec<u32> = if on {
    // Kept only the first time: turning it on again must not keep the "never" it set.
    if before.is_none() {
      let now: Option<Vec<u32>> = POWER.iter().map(|(sub, setting, _)| powercfg(&["/query", "SCHEME_CURRENT", sub, setting]).as_deref().and_then(ac_value)).collect();
      if let Some(now) = now {
        if let Some(dir) = kept.parent() {
          let _ = std::fs::create_dir_all(dir);
        }
        let _ = std::fs::write(&kept, serde_json::to_vec(&now).unwrap_or_default());
      }
    }
    vec![0; POWER.len()]
  } else {
    before.unwrap_or_else(|| POWER.iter().map(|(_, _, default)| *default).collect())
  };
  for ((sub, setting, _), value) in POWER.iter().zip(&values) {
    powercfg(&["/setacvalueindex", "SCHEME_CURRENT", sub, setting, &value.to_string()])
      .ok_or("Windows would not change its power settings. Settings > System > Power: never sleep on power.")?;
  }
  powercfg(&["/setactive", "SCHEME_CURRENT"]).ok_or("Windows would not change its power settings.")?;
  if !on {
    let _ = std::fs::remove_file(&kept);
  }
  Ok(())
}

#[cfg(not(windows))]
fn keep_awake(_app: &tauri::AppHandle, _on: bool) -> Result<(), String> {
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::{ac_value, change_vault, empty_vault};

  #[test]
  fn only_a_fresh_vault_can_change_drives_and_a_failed_install_restores_settings() {
    let root = std::env::temp_dir().join(format!("castle-vault-{}", std::process::id()));
    std::fs::create_dir(&root).unwrap();
    let old = root.join("old");
    let file = root.join("box.json");
    std::fs::create_dir_all(old.join(".castle/trash")).unwrap();
    std::fs::write(old.join(".castle/token"), "token").unwrap();
    std::fs::create_dir_all(old.join("People/owner/Documents")).unwrap();
    assert!(empty_vault(&old).unwrap());
    for name in ["People/owner/Documents/note", ".hidden", ".castle/trash/photo", ".castle/storage.json", ".castle/door-pair.json"] {
      std::fs::write(old.join(name), "mine").unwrap();
      assert!(!empty_vault(&old).unwrap());
      std::fs::remove_file(old.join(name)).unwrap();
    }
    let fail = || change_vault(&file, &root.join("new"), || Err("cancelled".into()));
    assert!(fail().is_err());
    assert!(!file.exists());
    let original = br#"{ "port": 1234, "data": "old" }"#;
    std::fs::write(&file, original).unwrap();
    assert!(fail().is_err());
    assert_eq!(std::fs::read(&file).unwrap(), original);
    std::fs::remove_dir_all(root).unwrap();
  }

  #[test]
  fn the_on_power_value_is_read_whatever_the_language() {
    let english = "Power Setting GUID: 29f6c1db-86da-48c5-9fdb-f2b67b1f44da  (Sleep after)\n    Minimum Possible Setting: 0x00000000\n    Maximum Possible Setting: 0xffffffff\n    Possible Settings increment: 0x00000001\n    Possible Settings units: Seconds\n  Current AC Power Setting Index: 0x00000708\n  Current DC Power Setting Index: 0x00000384\n";
    assert_eq!(ac_value(english), Some(1800));
    let german = "  Index der aktuellen Wechselstromeinstellung: 0x00000001\n  Index der aktuellen Gleichstromeinstellung: 0x00000000\n";
    assert_eq!(ac_value(german), Some(1));
    assert_eq!(ac_value("nothing here"), None);
  }
}

/// The child that keeps Linux or macOS awake while Castle runs.
pub fn hold_awake(app: &tauri::AppHandle, on: bool) {
  let awake = app.state::<Awake>();
  let Ok(mut child) = awake.child.lock() else { return };
  if let Some(mut old) = child.take() {
    let _ = old.kill();
    let _ = old.wait();
  }
  if !on {
    return;
  }
  let command = if cfg!(target_os = "macos") {
    Some(("caffeinate", vec!["-s", "-i"]))
  } else if cfg!(all(unix, not(target_os = "android"))) {
    Some(("systemd-inhibit", vec!["--what=sleep:idle:handle-lid-switch", "--who=Castle", "--why=This computer is a castle", "--mode=block", "sleep", "infinity"]))
  } else {
    None
  };
  if let Some((program, args)) = command {
    *child = Command::new(program).args(args).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null()).spawn().ok();
  }
}

/// Ends the awake child as the app quits.
pub fn release(app: &tauri::AppHandle) {
  hold_awake(app, false);
}

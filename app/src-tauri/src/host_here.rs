//! "Use this as a Castle" (notes/self-host.md): the pieces of the setup wizard only the desktop
//! app can do, because they are about this computer rather than the box.
//!
//! - `host_state`: whether Castle starts at sign-in, keeps running with its window closed, and
//!   keeps the computer awake; where the vault is; whether Docker is installed.
//! - `host_here`: all three on (or off) at once: a castle must run day and night.
//! - `set_vault`: where the box keeps its files (`box.json` `data`). The box is restarted there.
//!
//! Keeping awake: on Windows the power plan's "sleep after", "hibernate after" and "when I close
//! the lid" while on power are set to never (powercfg, no administrator needed, no window). What
//! they were is kept first (`power-before.json` in the app's settings folder), and off puts those
//! back (Windows' defaults only if nothing was kept). On Linux a `systemd-inhibit` child blocks sleep and the lid switch while
//! the app runs; on macOS `caffeinate`. Both end with the app.

use std::path::PathBuf;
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
  Ok(HostState {
    possible: cfg!(desktop),
    start_at_sign_in: crate::server::sign_in_entry(crate::server::SIGN_IN_NAME).is_some(),
    keep_running: settings.keep_running,
    keep_awake: settings.keep_awake,
    vault: vault.to_string_lossy().to_string(),
    docker: docker_installed(),
    os: std::env::consts::OS,
  })
}

/// Start at sign-in, keep running, keep awake: all on, or all off.
#[tauri::command(async)]
pub(crate) fn host_here(app: tauri::AppHandle, on: bool) -> Result<HostState, String> {
  #[cfg(desktop)]
  {
    crate::set_start_at_sign_in(&app, on);
    crate::set_keep_running(&app, on);
    keep_awake(&app, on)?;
    set_awake_setting(&app, on);
    hold_awake(&app, on);
  }
  host_state(app)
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

/// Where the box keeps its files: written to `box.json` (its other settings kept), then the box
/// is started again there. A folder with a box already in it is used as it is.
#[tauri::command(async)]
pub(crate) fn set_vault(app: tauri::AppHandle, path: String) -> Result<crate::LocalBox, String> {
  let folder = PathBuf::from(path.trim());
  if !folder.is_absolute() {
    return Err("Pick a whole folder".into());
  }
  std::fs::create_dir_all(&folder).map_err(|e| format!("Can't use {}: {e}", folder.display()))?;
  let (dir, config) = crate::read_config(&app)?;
  if config.tunnel.is_some() {
    return Err("This Castle connects to a box elsewhere".into());
  }
  if crate::vault_folder(&app, &config)? != folder {
    let file = dir.join(crate::CONFIG_FILE);
    let mut raw: serde_json::Value = std::fs::read(&file).ok().and_then(|b| serde_json::from_slice(&b).ok()).unwrap_or_else(|| serde_json::json!({}));
    if !raw.is_object() {
      raw = serde_json::json!({});
    }
    raw["data"] = serde_json::Value::String(folder.to_string_lossy().to_string());
    let bytes = serde_json::to_vec_pretty(&raw).map_err(|e| e.to_string())?;
    std::fs::write(&file, bytes).map_err(|e| format!("Can't save {}: {e}", file.display()))?;
    crate::stop_box(&app);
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
  use super::ac_value;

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

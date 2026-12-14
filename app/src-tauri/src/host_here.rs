//! "Use this as a Castle" (notes/self-host.md): the pieces of the setup wizard only the desktop
//! app can do, because they are about this computer rather than the box.
//!
//! - `host_state`: whether Castle starts at sign-in, keeps running with its window closed, and
//!   keeps the computer awake; where the vault is; whether Docker is installed.
//! - `host_here`: all three on (or off) at once: a castle must run day and night.
//! - `set_vault`: where the box keeps its files (`box.json` `data`). The box is restarted there.
//!
//! Keeping awake: on Windows the power plan's "sleep after" and "when I close the lid" while on
//! power are set to never (powercfg, no administrator needed, no window); off sets them back to
//! Windows' defaults. On Linux a `systemd-inhibit` child blocks sleep and the lid switch while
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
    keep_awake(on)?;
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

/// Sets the power plan (Windows) so a computer on power never sleeps, lid closed included.
#[cfg(windows)]
fn keep_awake(on: bool) -> Result<(), String> {
  use std::os::windows::process::CommandExt;
  let (standby, lid) = if on { ("0", "0") } else { ("30", "1") };
  let steps: [&[&str]; 4] = [
    &["/change", "standby-timeout-ac", standby],
    &["/change", "hibernate-timeout-ac", if on { "0" } else { "180" }],
    &["/setacvalueindex", "SCHEME_CURRENT", "SUB_BUTTONS", "LIDACTION", lid],
    &["/setactive", "SCHEME_CURRENT"],
  ];
  for args in steps {
    let ok = Command::new("powercfg.exe")
      .args(args)
      .stdin(Stdio::null())
      .stdout(Stdio::null())
      .stderr(Stdio::null())
      .creation_flags(crate::CREATE_NO_WINDOW)
      .status()
      .is_ok_and(|s| s.success());
    if !ok {
      return Err("Windows would not change its power settings. Settings > System > Power: never sleep on power.".into());
    }
  }
  Ok(())
}

#[cfg(not(windows))]
fn keep_awake(_on: bool) -> Result<(), String> {
  Ok(())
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

//! This computer reporting to a box: what it installed, updated, removed or set to run, for
//! the box's Security > Machines (castled/src/watch.rs).
//!
//! Set up from that screen: the box makes a machine key and the window hands it here with
//! the box's address (`watch_enable`). Both are kept in `watch.json` in the app's config
//! folder, readable only through this account. While Castle is open, and so while its tray
//! icon is there, the bundled `castled watch-report` runs every REPORT_EVERY with no window,
//! the key passed in its environment rather than on its command line. The tray's tooltip
//! says when it last reported, or why it could not. Quitting Castle stops the reporting;
//! nothing is left running behind it.

use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use tauri::Manager;

const WATCH_FILE: &str = "watch.json";
const REPORT_EVERY: Duration = Duration::from_secs(15 * 60);
const FIRST_WAIT: Duration = Duration::from_secs(90);
const TICK: Duration = Duration::from_secs(30);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// One report at a time, whether from the timer or from `watch_enable`.
static REPORTING: Mutex<()> = Mutex::new(());

#[derive(Serialize, Deserialize, Default, Clone)]
#[serde(rename_all = "camelCase")]
struct Kept {
  #[serde(rename = "box")]
  box_url: String,
  key: String,
  /// What the box said to send as the start of the next look.
  #[serde(default)]
  next: u64,
  #[serde(default)]
  last_report: u64,
  #[serde(default)]
  last_problem: String,
  #[serde(default)]
  added: u64,
}

/// What the window is told. The key is never sent back.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct State {
  on: bool,
  #[serde(rename = "box")]
  box_url: String,
  last_report: u64,
  last_problem: String,
  added: u64,
}

#[derive(Deserialize)]
struct Answer {
  added: u64,
  next: u64,
}

fn now_ms() -> u64 {
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn file(app: &tauri::AppHandle) -> Option<PathBuf> {
  app.path().app_config_dir().ok().map(|dir| dir.join(WATCH_FILE))
}

fn read(app: &tauri::AppHandle) -> Option<Kept> {
  std::fs::read(file(app)?).ok().and_then(|raw| serde_json::from_slice(&raw).ok())
}

fn write(app: &tauri::AppHandle, kept: &Kept) -> Result<(), String> {
  let path = file(app).ok_or("Castle has no config folder")?;
  if let Some(dir) = path.parent() {
    std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
  }
  let tmp = path.with_extension("tmp");
  std::fs::write(&tmp, serde_json::to_vec_pretty(kept).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
  std::fs::rename(&tmp, &path).map_err(|e| e.to_string())
}

fn state_of(kept: Option<Kept>) -> State {
  match kept {
    Some(k) => State { on: true, box_url: k.box_url, last_report: k.last_report, last_problem: k.last_problem, added: k.added },
    None => State { on: false, box_url: String::new(), last_report: 0, last_problem: String::new(), added: 0 },
  }
}

/// Runs one report now and keeps what came of it.
fn report(app: &tauri::AppHandle) -> Result<(), String> {
  let _one = REPORTING.lock().map_err(|_| "reporting is unavailable".to_string())?;
  let Some(mut kept) = read(app) else { return Ok(()) };
  let exe = crate::daemon_path().ok_or("This build of Castle has no castled inside it")?;
  let mut command = Command::new(exe);
  command
    .args(["watch-report", "--box", &kept.box_url, "--since", &kept.next.to_string()])
    .env("CASTLE_WATCH_KEY", &kept.key)
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::piped());
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
  }
  let output = command.output().map_err(|e| format!("castled did not start: {e}"))?;
  let said = String::from_utf8_lossy(&output.stdout);
  let answer = said.lines().rev().find_map(|line| serde_json::from_str::<Answer>(line).ok());
  match (output.status.success(), answer) {
    (true, Some(answer)) => {
      kept.next = answer.next;
      kept.last_report = now_ms();
      kept.added = answer.added;
      kept.last_problem.clear();
      write(app, &kept)?;
      Ok(())
    }
    _ => {
      let problem = String::from_utf8_lossy(&output.stderr).trim().trim_start_matches("castled watch-report: ").to_string();
      kept.last_problem = if problem.is_empty() { "the report did not finish".into() } else { problem };
      let words = kept.last_problem.clone();
      write(app, &kept)?;
      Err(words)
    }
  }
}

fn report_and_say(app: &tauri::AppHandle) {
  match report(app) {
    Ok(()) => {
      let added = read(app).map_or(0, |k| k.added);
      crate::tray_says(app, &format!("Castle: reported this computer to the box ({added} new events). It reports every 15 minutes while Castle is open."));
    }
    Err(e) => crate::tray_says(app, &format!("Castle: could not report this computer to the box: {e}")),
  }
}

/// Reports every REPORT_EVERY while the app runs, when this computer was set up to.
pub fn keep_reporting(app: tauri::AppHandle) {
  std::thread::sleep(FIRST_WAIT);
  loop {
    if let Some(kept) = read(&app) {
      if now_ms().saturating_sub(kept.last_report) >= REPORT_EVERY.as_millis() as u64 {
        report_and_say(&app);
      }
    }
    std::thread::sleep(TICK);
  }
}

/// This computer reports to the box at `box_url` with `key` from now on; the first report
/// starts at once.
#[tauri::command(async)]
pub fn watch_enable(app: tauri::AppHandle, box_url: String, key: String) -> Result<State, String> {
  let box_url = box_url.trim().trim_end_matches('/').to_string();
  if !(box_url.starts_with("http://") || box_url.starts_with("https://")) {
    return Err("the box's address must start with http:// or https://".into());
  }
  let key = key.trim().to_string();
  if key.is_empty() || !key.contains('.') || key.chars().any(|c| !c.is_ascii_alphanumeric() && c != '.') {
    return Err("that is not a machine key".into());
  }
  write(&app, &Kept { box_url, key, ..Kept::default() })?;
  let handle = app.clone();
  std::thread::spawn(move || report_and_say(&handle));
  Ok(state_of(read(&app)))
}

#[tauri::command]
pub fn watch_status(app: tauri::AppHandle) -> State {
  state_of(read(&app))
}

/// This computer stops reporting; its key is forgotten here (the box keeps what it sent).
#[tauri::command]
pub fn watch_disable(app: tauri::AppHandle) -> Result<(), String> {
  match file(&app) {
    Some(path) if path.exists() => std::fs::remove_file(path).map_err(|e| e.to_string()),
    _ => Ok(()),
  }
}

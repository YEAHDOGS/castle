//! Backups sent from this computer: the tray's Uploads & Downloads place (a window, label
//! `uploads`, the app's own page with `?uploads=1`), and the sender behind it.
//!
//! A folder dropped on that window (Tauri hands over its real path, which a web page never
//! sees) is looked at and sampled by the bundled `castled backup-analyze`; the person
//! chooses Back up or Copy, where and how, and `castled backup-send` runs the job with no
//! window, reading the folder from the disk (castled/src/backup_send.rs). Each job has a
//! state file in the app's local data folder (`backups/<id>.json`), which the sender keeps
//! up to date, so a job carries on after the window closes, Castle restarts or the computer
//! reboots: every unfinished job is started again when Castle starts, and every few minutes
//! while the box cannot be reached. The person's session for the box is kept beside it
//! (`<id>.key`), readable only through this account, and removed when the job ends.
//!
//! What a sender says (one JSON line per event) is kept for the window, passed to every
//! window as the `castle-backup` event, and shown in the tray icon's tooltip while a job
//! runs. When a job is verified or fails, the tooltip says so and the Uploads & Downloads
//! window comes up, so it is seen without a notification service.
//!
//! Quitting Castle stops the senders; their jobs carry on next time.

use std::collections::HashMap;
use std::io::{BufRead, BufReader};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::Mutex;
use std::time::{Duration, SystemTime, UNIX_EPOCH};

use serde::Serialize;
use serde_json::{json, Value};
use tauri::{Emitter, Manager};

pub const UPLOADS_LABEL: &str = "uploads";
const FOLDER: &str = "backups";
const EVENT: &str = "castle-backup";
/// How often jobs waiting for the box are tried again.
const RETRY_EVERY: Duration = Duration::from_secs(120);
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

/// The senders running now, and the last thing each said.
#[derive(Default)]
pub struct Senders {
  running: Mutex<HashMap<String, Child>>,
  last: Mutex<HashMap<String, Value>>,
}

/// One job on this computer, as the window shows it.
#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct LocalJob {
  local: String,
  job: String,
  source: String,
  folder: String,
  place: String,
  /// running, paused, waiting (for the box), verified, failed, or "" before it starts.
  outcome: String,
  error: String,
  report: String,
  sending: bool,
  last: Value,
}

fn now_ms() -> u64 {
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn folder(app: &tauri::AppHandle) -> Result<PathBuf, String> {
  let dir = app.path().app_local_data_dir().map_err(|e| e.to_string())?.join(FOLDER);
  std::fs::create_dir_all(&dir).map_err(|e| e.to_string())?;
  Ok(dir)
}

/// A job id is made here, of hex digits only: nothing in it reaches outside the folder.
fn valid_local(id: &str) -> bool {
  !id.is_empty() && id.len() <= 32 && id.bytes().all(|b| b.is_ascii_hexdigit())
}

fn state_path(app: &tauri::AppHandle, local: &str) -> Result<PathBuf, String> {
  if !valid_local(local) {
    return Err("that is not a backup on this computer".into());
  }
  Ok(folder(app)?.join(format!("{local}.json")))
}

fn read_state(path: &Path) -> Option<Value> {
  std::fs::read(path).ok().and_then(|raw| serde_json::from_slice(&raw).ok())
}

fn write_state(path: &Path, state: &Value) -> Result<(), String> {
  let tmp = path.with_extension("tmp");
  std::fs::write(&tmp, serde_json::to_vec_pretty(state).map_err(|e| e.to_string())?).map_err(|e| e.to_string())?;
  std::fs::rename(&tmp, path).map_err(|e| e.to_string())
}

fn castled() -> Result<PathBuf, String> {
  crate::daemon_path().ok_or_else(|| "This build of Castle has no castled inside it".to_string())
}

fn quiet(command: &mut Command) {
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
  }
  #[cfg(not(windows))]
  let _ = command;
}

/// Shows the Uploads & Downloads window, making it the first time.
#[cfg(desktop)]
pub fn show(app: &tauri::AppHandle) -> tauri::Result<()> {
  use tauri::{WebviewUrl, WebviewWindowBuilder};
  if let Some(window) = app.get_webview_window(UPLOADS_LABEL) {
    let _ = window.unminimize();
    window.show()?;
    return window.set_focus();
  }
  // Drag and drop is Tauri's here (the main window leaves it to the page): a dropped folder
  // arrives with its path on this computer.
  WebviewWindowBuilder::new(app, UPLOADS_LABEL, WebviewUrl::App("index.html?uploads=1".into()))
    .title("Castle: Uploads & Downloads")
    .inner_size(560.0, 720.0)
    .min_inner_size(400.0, 480.0)
    .build()?;
  Ok(())
}

#[tauri::command]
pub fn uploads_show(app: tauri::AppHandle) -> Result<(), String> {
  #[cfg(desktop)]
  return show(&app).map_err(|e| e.to_string());
  #[cfg(not(desktop))]
  {
    let _ = app;
    Err("Uploads & Downloads is in the desktop app".into())
  }
}

/// Looks at a folder on this computer and samples it: answers `{ local, summary }`.
#[tauri::command(async)]
pub fn backup_analyze(app: tauri::AppHandle, path: String) -> Result<Value, String> {
  let source = PathBuf::from(path.trim());
  if !source.is_absolute() || !source.is_dir() {
    return Err("that is not a folder on this computer".into());
  }
  // Newest sort last by name; the process id keeps two in the same millisecond apart.
  let local = format!("{:016x}{:08x}", now_ms(), std::process::id());
  let file = state_path(&app, &local)?;
  write_state(&file, &json!({ "source": source.to_string_lossy() }))?;
  let mut command = Command::new(castled()?);
  command.args(["backup-analyze", "--state"]).arg(&file).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
  quiet(&mut command);
  let output = command.output().map_err(|e| format!("castled did not start: {e}"))?;
  let said = String::from_utf8_lossy(&output.stdout);
  let line = said.lines().rev().find_map(|l| serde_json::from_str::<Value>(l).ok());
  match (output.status.success(), line) {
    (true, Some(line)) => Ok(json!({ "local": local, "summary": line["summary"] })),
    _ => {
      let _ = std::fs::remove_file(&file);
      let why = String::from_utf8_lossy(&output.stderr).trim().trim_start_matches("castled backup-analyze: ").to_string();
      Err(if why.is_empty() { "the folder could not be looked at".into() } else { why })
    }
  }
}

/// Starts the job the window set up: where, how, and the session to send with.
#[allow(clippy::too_many_arguments)]
#[tauri::command]
pub fn backup_start(app: tauri::AppHandle, local: String, box_url: String, bearer: String, mode: String, route: String, parent: String, folder: String, compression: String) -> Result<(), String> {
  let file = state_path(&app, &local)?;
  let mut state = read_state(&file).ok_or("that backup is not on this computer any more")?;
  let box_url = box_url.trim().trim_end_matches('/').to_string();
  if !(box_url.starts_with("http://") || box_url.starts_with("https://")) {
    return Err("the box's address must start with http:// or https://".into());
  }
  if bearer.trim().is_empty() {
    return Err("sign in to the box first".into());
  }
  state["box"] = json!(box_url);
  state["mode"] = json!(if mode == "copy" { "copy" } else { "backup" });
  state["route"] = json!(if route == "host" { "host" } else { "vault" });
  state["parent"] = json!(parent);
  state["folder"] = json!(folder);
  state["compression"] = json!(compression);
  write_state(&file, &state)?;
  keep_key(&file, bearer.trim())?;
  launch(&app, &local)
}

fn key_path(state: &Path) -> PathBuf {
  state.with_extension("key")
}

fn keep_key(state: &Path, bearer: &str) -> Result<(), String> {
  let path = key_path(state);
  std::fs::write(&path, bearer).map_err(|e| e.to_string())?;
  #[cfg(unix)]
  {
    use std::os::unix::fs::PermissionsExt;
    let _ = std::fs::set_permissions(&path, std::fs::Permissions::from_mode(0o600));
  }
  Ok(())
}

/// Runs the sender for a job, unless one runs already.
fn launch(app: &tauri::AppHandle, local: &str) -> Result<(), String> {
  let file = state_path(app, local)?;
  let senders = app.state::<Senders>();
  let mut running = senders.running.lock().map_err(|_| "busy")?;
  if let Some(child) = running.get_mut(local) {
    if matches!(child.try_wait(), Ok(None)) {
      return Ok(());
    }
  }
  let bearer = std::fs::read_to_string(key_path(&file)).map_err(|_| "sign in again to carry on with this backup".to_string())?;
  let mut command = Command::new(castled()?);
  command
    .args(["backup-send", "--state"])
    .arg(&file)
    .env("CASTLE_BACKUP_BEARER", bearer.trim())
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(Stdio::null());
  quiet(&mut command);
  let mut child = command.spawn().map_err(|e| format!("castled did not start: {e}"))?;
  let stdout = child.stdout.take();
  running.insert(local.to_string(), child);
  drop(running);
  let handle = app.clone();
  let id = local.to_string();
  std::thread::spawn(move || {
    if let Some(out) = stdout {
      for line in BufReader::new(out).lines().map_while(Result::ok) {
        if let Ok(event) = serde_json::from_str::<Value>(&line) {
          heard(&handle, &id, event);
        }
      }
    }
    ended(&handle, &id);
  });
  Ok(())
}

/// One line from a sender: kept, passed on, and shown in the tray.
fn heard(app: &tauri::AppHandle, local: &str, event: Value) {
  let senders = app.state::<Senders>();
  if let Ok(mut last) = senders.last.lock() {
    last.insert(local.to_string(), event.clone());
  }
  let _ = app.emit(EVENT, json!({ "local": local, "event": event }));
  let name = read_state(&state_path(app, local).unwrap_or_default()).and_then(|s| s["folder"].as_str().map(str::to_string)).unwrap_or_else(|| "a folder".into());
  match event["event"].as_str() {
    Some("progress") => {
      let (bytes, total) = (event["bytes"].as_u64().unwrap_or(0), event["total"].as_u64().unwrap_or(0));
      let pct = if total > 0 { bytes * 100 / total } else { 0 };
      let words = match event["step"].as_str() {
        Some("verify") if event["waiting"].as_str().is_some_and(|w| !w.is_empty()) => format!("Castle: {name}: {}", event["waiting"].as_str().unwrap_or_default()),
        Some("verify") => format!("Castle: the box is reading {name} back: {pct}%"),
        Some("source-check") => format!("Castle: checking {name} against its checksum lists: {pct}%"),
        _ => format!("Castle: backing up {name}: {pct}%, {}/s", size_words(event["rate"].as_u64().unwrap_or(0))),
      };
      crate::tray_says(app, &words);
    }
    Some("done") => {
      crate::tray_says(app, &format!("Castle: {name} is verified. {}", event["report"].as_str().unwrap_or_default()));
      #[cfg(desktop)]
      let _ = show(app);
    }
    Some("waiting") => {
      crate::tray_says(app, &format!("Castle: {name} waits for the box and carries on by itself: {}", event["error"].as_str().unwrap_or_default()));
    }
    Some("failed") => {
      crate::tray_says(app, &format!("Castle: the backup of {name} failed: {}", event["error"].as_str().unwrap_or_default()));
      #[cfg(desktop)]
      let _ = show(app);
    }
    _ => {}
  }
}

/// A sender ended: its session is forgotten when the job is over for good.
fn ended(app: &tauri::AppHandle, local: &str) {
  if let Ok(mut running) = app.state::<Senders>().running.lock() {
    if let Some(mut child) = running.remove(local) {
      let _ = child.wait();
    }
  }
  if let Ok(file) = state_path(app, local) {
    let outcome = read_state(&file).and_then(|s| s["outcome"].as_str().map(str::to_string)).unwrap_or_default();
    if outcome == "verified" || outcome == "failed" {
      let _ = std::fs::remove_file(key_path(&file));
    }
  }
  let _ = app.emit(EVENT, json!({ "local": local, "event": { "event": "ended" } }));
}

fn size_words(n: u64) -> String {
  const UNITS: [&str; 5] = ["B", "KB", "MB", "GB", "TB"];
  let mut v = n as f64;
  let mut i = 0;
  while v >= 1024.0 && i + 1 < UNITS.len() {
    v /= 1024.0;
    i += 1;
  }
  if i == 0 {
    format!("{n} B")
  } else {
    format!("{v:.1} {}", UNITS[i])
  }
}

/// Every job on this computer, newest first.
#[tauri::command]
pub fn backup_local(app: tauri::AppHandle) -> Result<Vec<LocalJob>, String> {
  let dir = folder(&app)?;
  let senders = app.state::<Senders>();
  let running: Vec<String> = senders.running.lock().map(|r| r.keys().cloned().collect()).unwrap_or_default();
  let last = senders.last.lock().map(|l| l.clone()).unwrap_or_default();
  let mut out = Vec::new();
  let mut entries: Vec<_> = std::fs::read_dir(&dir).map_err(|e| e.to_string())?.flatten().map(|e| e.path()).filter(|p| p.extension().is_some_and(|x| x == "json")).collect();
  entries.sort();
  entries.reverse();
  for path in entries {
    let Some(local) = path.file_stem().map(|s| s.to_string_lossy().into_owned()).filter(|s| valid_local(s)) else { continue };
    let Some(s) = read_state(&path) else { continue };
    // Looked at but never started (the dialog was closed): not a job. Kept a day in case the
    // dialog is still open, then removed.
    if s["box"].as_str().unwrap_or_default().is_empty() {
      let old = std::fs::metadata(&path).and_then(|m| m.modified()).ok().and_then(|t| t.elapsed().ok()).is_some_and(|age| age > Duration::from_secs(24 * 60 * 60));
      if old {
        let _ = std::fs::remove_file(&path);
      }
      continue;
    }
    let text = |k: &str| s[k].as_str().unwrap_or_default().to_string();
    out.push(LocalJob {
      sending: running.contains(&local),
      last: last.get(&local).cloned().unwrap_or(Value::Null),
      job: text("job"),
      source: text("source"),
      folder: text("folder"),
      place: text("place"),
      outcome: text("outcome"),
      error: text("error"),
      report: text("report"),
      local,
    });
  }
  Ok(out)
}

/// Stops a job's sender where it is; it carries on with `backup_resume`.
#[tauri::command]
pub fn backup_pause(app: tauri::AppHandle, local: String) -> Result<(), String> {
  let file = state_path(&app, &local)?;
  if let Ok(mut running) = app.state::<Senders>().running.lock() {
    if let Some(child) = running.get_mut(&local) {
      let _ = child.kill();
    }
  }
  if let Some(mut state) = read_state(&file) {
    state["outcome"] = json!("paused");
    write_state(&file, &state)?;
  }
  Ok(())
}

/// Carries on with a paused job, or one waiting for the box. A fresh session may be given
/// (the old one ended).
#[tauri::command]
pub fn backup_resume(app: tauri::AppHandle, local: String, bearer: Option<String>) -> Result<(), String> {
  let file = state_path(&app, &local)?;
  if let Some(bearer) = bearer.filter(|b| !b.trim().is_empty()) {
    keep_key(&file, bearer.trim())?;
  }
  if let Some(mut state) = read_state(&file) {
    if state["outcome"] == "failed" || state["outcome"] == "verified" {
      return Err("that backup is over".into());
    }
    state["outcome"] = json!("running");
    write_state(&file, &state)?;
  }
  launch(&app, &local)
}

/// Forgets a job on this computer (the box keeps its history). One still sending is stopped first.
#[tauri::command]
pub fn backup_forget(app: tauri::AppHandle, local: String) -> Result<(), String> {
  let file = state_path(&app, &local)?;
  if let Ok(mut running) = app.state::<Senders>().running.lock() {
    if let Some(mut child) = running.remove(&local) {
      let _ = child.kill();
      let _ = child.wait();
    }
  }
  let _ = std::fs::remove_file(key_path(&file));
  let _ = std::fs::remove_file(&file);
  Ok(())
}

/// Starts every job that was not finished, and keeps trying the ones waiting for the box.
pub fn keep_going(app: tauri::AppHandle) {
  loop {
    if let Ok(jobs) = backup_local(app.clone()) {
      for job in jobs {
        // A job waiting for the box may not have reached it yet at all (no job id): it is
        // carried on the same way, and starts on the box when the box answers.
        let unfinished = matches!(job.outcome.as_str(), "running" | "waiting" | "stopped");
        if unfinished && !job.sending {
          let _ = launch(&app, &job.local);
        }
      }
    }
    std::thread::sleep(RETRY_EVERY);
  }
}

/// Stops every sender (Castle is quitting); their jobs carry on next time.
pub fn stop_all(app: &tauri::AppHandle) {
  if let Ok(mut running) = app.state::<Senders>().running.lock() {
    for (_, mut child) in running.drain() {
      let _ = child.kill();
      let _ = child.wait();
    }
  }
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_hex_ids_name_a_job_file() {
    assert!(valid_local("0000018f2a3b4c5d00001234"));
    for bad in ["", "../x", "a/b", "C:\\x", "zz", &"a".repeat(33)] {
      assert!(!valid_local(bad), "{bad}");
    }
    assert_eq!(size_words(0), "0 B");
    assert_eq!(size_words(23 * 1024 * 1024), "23.0 MB");
  }
}

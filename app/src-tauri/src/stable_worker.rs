//! Automation Stable on a computer that hosts a castle the Windows way.
//!
//! There the Castle service runs the box, day and night, as LocalSystem, and the service never
//! starts Docker, PowerShell or QEMU: those run with the rights of the person signed in, or not
//! at all. So while that service is installed, the app keeps a second `castled` beside it, the
//! Stable worker, as the person signed in. The service hands it what the Stable is asked
//! (castled stable_proxy.rs); without it the castle answers that automation is paused, and
//! everything else goes on.
//!
//! The worker writes its secret and its port in `AppData\Local\Castle` of the owner's profile,
//! where the service reads them. This module starts it, starts it again when it stops (waiting
//! longer each time it fails), and asks it to stop when Castle quits, which ends its machines.

use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::Deserialize;
use tauri::Manager;

use crate::{ask_to_stop, clonewars_folder, daemon_path, host_service, is_listening, read_config, PROBE_PAUSE, STOP_TIMEOUT};

/// Any port that is free: the worker writes down which (`stable.json`), and the service reads it
/// there before every call. Never a number of Castle's own. 8788 is the public door's (castled
/// door.rs, which takes no other), the tunnel's, and DOGS AI's first choice: a worker that held
/// it when a new castle was paired left that castle shut to castle.dogs.red until the computer
/// was started again.
const PORT: u16 = 0;
const STOP_PATH: &str = "/stable-worker/stop";
const TOKEN_FILE: &str = "stable.token";
const PLACE_FILE: &str = "stable.json";
const DATA_FOLDER: &str = "stable";
const LOG_FILE: &str = "stable.log";
/// How often the worker is looked at, and how often Windows is asked whether the service is there.
const LOOK_EVERY: Duration = Duration::from_secs(1);
const ASK_WINDOWS_EVERY: Duration = Duration::from_secs(30);
/// A worker that stopped is started again after this long, then twice as long each time, up to
/// the longest. One that ran this well starts over from the shortest.
const FIRST_PAUSE: Duration = Duration::from_secs(2);
const LONGEST_PAUSE: Duration = Duration::from_secs(300);
const RAN_WELL: Duration = Duration::from_secs(600);

/// The worker this app started.
#[derive(Default)]
pub struct Worker {
  child: Mutex<Option<Child>>,
  /// Castle is quitting: nothing is started any more.
  over: AtomicBool,
  /// The service may have come or gone: ask Windows now.
  ask: AtomicBool,
}

/// What the worker wrote about where it listens.
#[derive(Deserialize)]
struct Place {
  port: u16,
}

/// Where the worker and the service meet. The service knows the owner's profile and not their
/// environment, so this is worked out the same way there.
fn meeting_folder(home: &Path) -> PathBuf {
  home.join("AppData").join("Local").join("Castle")
}

fn arguments(folder: &Path, clonewars: &Path, port: u16) -> Vec<std::ffi::OsString> {
  vec![
    "--stable-worker".into(),
    "--port".into(),
    port.to_string().into(),
    "--token-file".into(),
    folder.join(TOKEN_FILE).into(),
    "--clonewars".into(),
    clonewars.into(),
    "--data".into(),
    folder.join(DATA_FOLDER).into(),
  ]
}

/// How long to wait before the next start, after this many that did not last.
fn pause_after(failures: u32) -> Duration {
  FIRST_PAUSE.saturating_mul(1 << failures.saturating_sub(1).min(16)).min(LONGEST_PAUSE)
}

/// The port and the secret of a worker that is registered.
fn registered(folder: &Path) -> Option<(u16, String)> {
  let place: Place = serde_json::from_slice(&std::fs::read(folder.join(PLACE_FILE)).ok()?).ok()?;
  let token = std::fs::read_to_string(folder.join(TOKEN_FILE)).ok()?.trim().to_string();
  (place.port != 0 && token.len() == 64 && token.bytes().all(|c| c.is_ascii_hexdigit())).then_some((place.port, token))
}

/// Asks the registered worker to stop and waits for it. False when it was asked and is still
/// there at the end.
fn ask_registered(folder: &Path, wait: Duration) -> bool {
  let Some((port, token)) = registered(folder) else { return true };
  if !ask_to_stop(port, &token, STOP_PATH) {
    // Nobody there, or something else has that port by now.
    return true;
  }
  let deadline = Instant::now() + wait;
  while is_listening(port) {
    if Instant::now() > deadline {
      return false;
    }
    std::thread::sleep(PROBE_PAUSE);
  }
  true
}

/// The worker's command. `castled` takes its settings from CASTLE_ variables too, one of which
/// says it is the service: none of this app's own reach it.
fn command(exe: &Path, folder: &Path, clonewars: &Path, port: u16) -> Command {
  let mut command = Command::new(exe);
  command.args(arguments(folder, clonewars, port)).stdin(Stdio::null());
  for (name, _) in std::env::vars_os() {
    if name.to_string_lossy().to_ascii_uppercase().starts_with("CASTLE_") {
      command.env_remove(name);
    }
  }
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(crate::CREATE_NO_WINDOW);
  }
  command
}

fn start(app: &tauri::AppHandle, fresh: bool) -> Result<Child, String> {
  let (config_dir, config) = read_config(app)?;
  let exe = daemon_path().ok_or("This build of Castle has no box inside it")?;
  let clonewars = clonewars_folder(app, &config).ok_or("This build of Castle has no clonewars folder")?;
  let folder = meeting_folder(&app.path().home_dir().map_err(|e| e.to_string())?);
  std::fs::create_dir_all(folder.join(DATA_FOLDER)).map_err(|e| format!("Can't create {}: {e}", folder.display()))?;
  // One left by a Castle that did not quit properly has this folder open.
  if !ask_registered(&folder, STOP_TIMEOUT) {
    return Err("the Stable worker from before is still stopping".into());
  }
  let log = std::fs::OpenOptions::new()
    .create(true)
    .write(true)
    .truncate(fresh)
    .append(!fresh)
    .open(config_dir.join(LOG_FILE))
    .map_err(|e| e.to_string())?;
  command(&exe, &folder, &clonewars, PORT)
    .stdout(log.try_clone().map_err(|e| e.to_string())?)
    .stderr(log)
    .spawn()
    .map_err(|e| format!("Can't start the Stable worker: {e}"))
}

/// Keeps the worker running while the Castle service is installed. Runs until Castle quits.
pub fn keep_running(app: tauri::AppHandle) {
  let state = app.state::<Worker>();
  let (mut hosted, mut doubted, mut asked) = (false, false, None::<Instant>);
  let (mut failures, mut started, mut not_before, mut fresh) = (0u32, Instant::now(), Instant::now(), true);
  while !state.over.load(Ordering::SeqCst) {
    if state.ask.swap(false, Ordering::SeqCst) || asked.is_none_or(|at| at.elapsed() >= ASK_WINDOWS_EVERY) {
      let there = host_service::installed();
      // "Not there" also comes from a question that failed, and stopping the worker ends its
      // jobs: it has to be said twice in a row.
      let sure = there || !hosted || doubted;
      doubted = !sure;
      if sure {
        hosted = there;
      }
      asked = sure.then(Instant::now);
    }
    if !hosted {
      halt(&app);
      (failures, not_before) = (0, Instant::now());
    } else if let Ok(mut child) = state.child.lock() {
      if child.as_mut().is_some_and(|c| !matches!(c.try_wait(), Ok(None))) {
        *child = None;
        failures = if started.elapsed() >= RAN_WELL { 1 } else { failures.saturating_add(1) };
        not_before = Instant::now() + pause_after(failures);
      }
      // Asked again with the lock held: quitting takes the child away under the same lock.
      if child.is_none() && Instant::now() >= not_before && !state.over.load(Ordering::SeqCst) {
        match start(&app, fresh) {
          Ok(new) => {
            (*child, started, fresh) = (Some(new), Instant::now(), false);
          }
          Err(e) => {
            failures = failures.saturating_add(1);
            not_before = Instant::now() + pause_after(failures);
            log::warn!("{e}");
          }
        }
      }
    }
    std::thread::sleep(LOOK_EVERY);
  }
}

/// The service was just installed, started or removed: look now, not in half a minute.
pub fn look_again(app: &tauri::AppHandle) {
  app.state::<Worker>().ask.store(true, Ordering::SeqCst);
}

/// Stops the worker this app started, and waits until it has stopped its machines.
fn halt(app: &tauri::AppHandle) {
  let Some(mut child) = app.state::<Worker>().child.lock().ok().and_then(|mut c| c.take()) else { return };
  let deadline = Instant::now() + STOP_TIMEOUT;
  let asked = app
    .path()
    .home_dir()
    .ok()
    .and_then(|home| registered(&meeting_folder(&home)))
    .is_some_and(|(port, token)| ask_to_stop(port, &token, STOP_PATH));
  while asked && matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
    std::thread::sleep(PROBE_PAUSE);
  }
  let _ = child.kill();
  let _ = child.wait();
}

/// Castle quits, or an update replaces its files: the worker stops and stays stopped.
pub fn stop(app: &tauri::AppHandle) {
  app.state::<Worker>().over.store(true, Ordering::SeqCst);
  halt(app);
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::io::{Read, Write};

  const SECRET: &str = "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef";

  fn scratch(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("castle-stable-worker-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    dir
  }

  fn register(dir: &Path, port: u16) {
    std::fs::write(dir.join(PLACE_FILE), format!("{{\"port\":{port},\"pid\":1}}")).unwrap();
    std::fs::write(dir.join(TOKEN_FILE), format!("{SECRET}\n")).unwrap();
  }

  #[test]
  fn the_worker_gets_its_own_folder_and_no_vault() {
    let home = Path::new("home");
    let folder = meeting_folder(home);
    assert_eq!(folder, home.join("AppData").join("Local").join("Castle"));
    let args: Vec<String> = arguments(&folder, Path::new("cw"), PORT).iter().map(|a| a.to_string_lossy().into_owned()).collect();
    let (token, data) = (folder.join("stable.token"), folder.join("stable"));
    assert_eq!(args, ["--stable-worker", "--port", "0", "--token-file", &token.to_string_lossy(), "--clonewars", "cw", "--data", &data.to_string_lossy()]);
  }

  #[test]
  fn the_worker_never_asks_for_a_port_of_castles_own() {
    // The box, the public door (and the tunnel's door, and DOGS AI), a second copy's door.
    for taken in [crate::DEFAULT_PORT, crate::TUNNEL_PORT, crate::server::DOOR_PORT] {
      assert_ne!(PORT, taken);
    }
    assert_eq!(PORT, 0, "any free port, which the worker writes down");
  }

  #[test]
  fn the_worker_is_never_told_it_is_the_service() {
    std::env::set_var("CASTLE_SERVICE", "1");
    let command = command(Path::new("castled"), Path::new("f"), Path::new("cw"), PORT);
    let gone = command.get_envs().any(|(name, value)| name == "CASTLE_SERVICE" && value.is_none());
    std::env::remove_var("CASTLE_SERVICE");
    assert!(gone);
  }

  #[test]
  fn a_worker_that_keeps_stopping_is_started_less_and_less_often() {
    let pauses: Vec<u64> = (1..=10).map(|n| pause_after(n).as_secs()).collect();
    assert_eq!(pauses, [2, 4, 8, 16, 32, 64, 128, 256, 300, 300]);
    assert_eq!(pause_after(u32::MAX), LONGEST_PAUSE);
  }

  #[test]
  fn only_a_whole_registration_is_used() {
    let dir = scratch("place");
    assert!(registered(&dir).is_none(), "no worker was ever here");
    register(&dir, 8788);
    assert_eq!(registered(&dir), Some((8788, SECRET.to_string())));
    std::fs::write(dir.join(TOKEN_FILE), "short").unwrap();
    assert!(registered(&dir).is_none());
    register(&dir, 8788);
    std::fs::write(dir.join(PLACE_FILE), "{").unwrap();
    assert!(registered(&dir).is_none());
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn a_worker_left_from_before_is_asked_to_stop() {
    let dir = scratch("old");
    let door = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
    register(&dir, door.local_addr().unwrap().port());
    let old = std::thread::spawn(move || {
      let (mut to, _) = door.accept().unwrap();
      let (mut heard, mut part) = (Vec::new(), [0; 1024]);
      while !heard.ends_with(b"\r\n\r\n") {
        let n = to.read(&mut part).unwrap();
        heard.extend_from_slice(&part[..n]);
      }
      to.write_all(b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\nConnection: close\r\n\r\n").unwrap();
      String::from_utf8(heard).unwrap()
    });
    assert!(ask_registered(&dir, Duration::from_secs(10)));
    let heard = old.join().unwrap();
    assert!(heard.starts_with("POST /stable-worker/stop HTTP/1.1\r\n") && heard.contains(&format!("Authorization: Bearer {SECRET}\r\n")), "{heard}");
    // Gone now, with its registration still there: nothing to wait for.
    assert!(ask_registered(&dir, Duration::from_secs(10)));
    let _ = std::fs::remove_dir_all(&dir);
  }
}

//! Castle as this home's server: the pieces that let the desktop app run the box for good.
//!
//! - Start at sign-in. On Windows a value named `Castle` under the person's own
//!   `HKCU\Software\Microsoft\Windows\CurrentVersion\Run` key (no administrator needed, and
//!   it shows in Task Manager's Startup apps where it can be switched off too). On Linux a
//!   `castle.desktop` file in `~/.config/autostart`. Either one starts the app with
//!   `--background`: no window, only the tray icon, and the box running.
//! - Keep running when the window closes (`desktop.json` in the app's config folder): the
//!   window hides, the tray icon stays, and Quit in the tray menu is what stops the box.
//! - Restarts: a box this app started that stops with an error is started again, at most
//!   `RESTART_LIMIT` times in `RESTART_WINDOW`. A box that stopped because it was asked to
//!   (it exits cleanly) stays stopped.
//! - One copy at a time: the first copy listens on 127.0.0.1:`DOOR_PORT`; a second copy
//!   that finds it asks it to show its window and closes, so a hidden Castle and a new
//!   double click do not end up as two tray icons. The port is claimed before anything else
//!   starts (claim_door), and a copy that finds it taken keeps asking for a while, so two
//!   copies started together (sign-in and a double click) still end up as one: two copies
//!   were two Homes asking the box everything twice (2026-12-14).

use std::collections::VecDeque;
use std::io::{BufRead, BufReader, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::Path;
#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
use std::path::PathBuf;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};

pub const SETTINGS_FILE: &str = "desktop.json";
/// What the sign-in start passes, so the app opens to the tray only.
pub const BACKGROUND_ARG: &str = "--background";
/// The name of the sign-in start entry.
pub const SIGN_IN_NAME: &str = "Castle";
/// How often the app looks at the box it started.
pub const WATCH_EVERY: Duration = Duration::from_secs(3);
pub const RESTART_LIMIT: usize = 5;
pub const RESTART_WINDOW: Duration = Duration::from_secs(600);
/// Where the first copy of the app listens for a second one. On this computer only.
pub const DOOR_PORT: u16 = 8789;
const DOOR_ASK: &str = "castle show";
const DOOR_ANSWER: &str = "castle shown";
const DOOR_TIMEOUT: Duration = Duration::from_millis(500);

/// `desktop.json`. Every field is optional.
#[derive(Serialize, Deserialize, Default, Clone, Copy, PartialEq, Debug)]
pub struct Settings {
  /// Closing the window hides it; the box keeps running until Quit.
  #[serde(default)]
  pub keep_running: bool,
  /// This computer is a castle: it does not sleep while Castle runs (host_here.rs).
  #[serde(default)]
  pub keep_awake: bool,
}

pub fn load_settings(config_dir: &Path) -> Settings {
  std::fs::read(config_dir.join(SETTINGS_FILE))
    .ok()
    .and_then(|bytes| serde_json::from_slice(&bytes).ok())
    .unwrap_or_default()
}

pub fn save_settings(config_dir: &Path, settings: Settings) -> Result<(), String> {
  std::fs::create_dir_all(config_dir).map_err(|e| e.to_string())?;
  let bytes = serde_json::to_vec_pretty(&settings).map_err(|e| e.to_string())?;
  std::fs::write(config_dir.join(SETTINGS_FILE), bytes).map_err(|e| e.to_string())
}

/// The command the sign-in start runs: this program, quoted, then `--background`.
pub fn sign_in_command(exe: &Path) -> String {
  format!("\"{}\" {BACKGROUND_ARG}", exe.display())
}

/// The program a sign-in start entry runs: the quoted path at its start, or its first word.
pub fn entry_program(entry: &str) -> Option<std::path::PathBuf> {
  let entry = entry.trim();
  let path = match entry.strip_prefix('"') {
    Some(rest) => rest.split('"').next()?,
    None => entry.split_whitespace().next()?,
  };
  (!path.is_empty()).then(|| std::path::PathBuf::from(path))
}

#[cfg(windows)]
const RUN_KEY: &str = r"HKCU\Software\Microsoft\Windows\CurrentVersion\Run";

/// `reg.exe` with no console window. It answers with its exit status.
#[cfg(windows)]
fn reg(args: &[&str]) -> Result<std::process::Output, String> {
  use std::os::windows::process::CommandExt;
  const CREATE_NO_WINDOW: u32 = 0x0800_0000;
  std::process::Command::new("reg.exe")
    .args(args)
    .stdin(std::process::Stdio::null())
    .creation_flags(CREATE_NO_WINDOW)
    .output()
    .map_err(|e| format!("Can't reach the Windows registry: {e}"))
}

/// The command a sign-in start entry named `name` runs, if there is one.
#[cfg(windows)]
pub fn sign_in_entry(name: &str) -> Option<String> {
  let out = reg(&["query", RUN_KEY, "/v", name]).ok()?;
  if !out.status.success() {
    return None;
  }
  // "    Castle    REG_SZ    "C:\...\Castle.exe" --background"
  String::from_utf8_lossy(&out.stdout)
    .lines()
    .find_map(|line| line.split_once("REG_SZ").map(|(_, value)| value.trim().to_string()))
}

#[cfg(windows)]
pub fn set_sign_in_entry(name: &str, command: Option<&str>) -> Result<(), String> {
  let out = match command {
    Some(command) => reg(&["add", RUN_KEY, "/v", name, "/t", "REG_SZ", "/d", command, "/f"])?,
    None => {
      if sign_in_entry(name).is_none() {
        return Ok(());
      }
      reg(&["delete", RUN_KEY, "/v", name, "/f"])?
    }
  };
  if out.status.success() {
    Ok(())
  } else {
    Err(format!("Windows refused the change: {}", String::from_utf8_lossy(&out.stderr).trim()))
  }
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
fn autostart_file(name: &str) -> Option<PathBuf> {
  let config = std::env::var_os("XDG_CONFIG_HOME")
    .map(PathBuf::from)
    .filter(|p| p.is_absolute())
    .or_else(|| std::env::var_os("HOME").map(|home| PathBuf::from(home).join(".config")))?;
  Some(config.join("autostart").join(format!("{}.desktop", name.to_lowercase())))
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
pub fn sign_in_entry(name: &str) -> Option<String> {
  let text = std::fs::read_to_string(autostart_file(name)?).ok()?;
  text.lines().find_map(|line| line.strip_prefix("Exec=").map(str::to_string))
}

#[cfg(all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))]
pub fn set_sign_in_entry(name: &str, command: Option<&str>) -> Result<(), String> {
  let file = autostart_file(name).ok_or("No home folder to keep the sign-in start in")?;
  match command {
    Some(command) => {
      if let Some(dir) = file.parent() {
        std::fs::create_dir_all(dir).map_err(|e| e.to_string())?;
      }
      let entry = format!("[Desktop Entry]\nType=Application\nName={name}\nComment=Castle in the tray, with the box running\nExec={command}\nTerminal=false\n");
      std::fs::write(&file, entry).map_err(|e| e.to_string())
    }
    None => match std::fs::remove_file(&file) {
      Err(e) if e.kind() != std::io::ErrorKind::NotFound => Err(e.to_string()),
      _ => Ok(()),
    },
  }
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))))]
pub fn sign_in_entry(_name: &str) -> Option<String> {
  None
}

#[cfg(not(any(windows, all(unix, not(target_os = "macos"), not(target_os = "android"), not(target_os = "ios")))))]
pub fn set_sign_in_entry(_name: &str, _command: Option<&str>) -> Result<(), String> {
  Err("Starting at sign-in is not built for this system yet".into())
}

/// When the box this app started stopped with an error: whether to start it again. Keeps
/// the times of recent restarts and says no once there were `limit` in `window`.
pub struct Restarts {
  times: VecDeque<Instant>,
  limit: usize,
  window: Duration,
}

impl Restarts {
  pub fn new(limit: usize, window: Duration) -> Self {
    Restarts { times: VecDeque::new(), limit, window }
  }

  pub fn allow(&mut self, now: Instant) -> bool {
    while self.times.front().is_some_and(|t| now.duration_since(*t) >= self.window) {
      self.times.pop_front();
    }
    if self.times.len() >= self.limit {
      return false;
    }
    self.times.push_back(now);
    true
  }
}

/// Whether a copy of Castle already runs here: it was found at the door and asked to show
/// its window, so this copy should close. Something else on the port (not Castle) is not
/// mistaken for it.
#[cfg(test)]
pub fn another_copy_shown(port: u16) -> bool {
  ask_to_show(SocketAddr::from(([127, 0, 0, 1], port)))
}

/// How long a starting copy keeps asking at a taken door: the copy holding it may be starting
/// too, and answers only once its window is set up.
const CLAIM_FOR: Duration = Duration::from_secs(12);
const CLAIM_RETRY: Duration = Duration::from_millis(250);

/// What claim_door found.
pub enum Claim {
  /// The door is this copy's: serve it (serve_door) once the window can be shown.
  Mine(TcpListener),
  /// Another copy of Castle answered and shows its window: this copy closes.
  Shown,
  /// Something that is not Castle holds the port: Castle carries on without a door.
  Elsewhere,
}

/// Claims the door first thing, before the window or the box start. A taken door is asked
/// again until CLAIM_FOR has passed, since the copy holding it answers only once it is set up.
pub fn claim_door(port: u16) -> Claim {
  claim_door_within(port, CLAIM_FOR)
}

fn claim_door_within(port: u16, within: Duration) -> Claim {
  let addr = SocketAddr::from(([127, 0, 0, 1], port));
  let until = Instant::now() + within;
  loop {
    if let Ok(listener) = TcpListener::bind(addr) {
      return Claim::Mine(listener);
    }
    if ask_to_show(addr) {
      return Claim::Shown;
    }
    if Instant::now() >= until {
      return Claim::Elsewhere;
    }
    std::thread::sleep(CLAIM_RETRY);
  }
}

/// Opens the door for later copies: each one that knocks makes this copy run `show`. None
/// when the port is taken (by something that is not Castle): Castle carries on without it.
#[cfg(test)]
pub fn open_door(port: u16, show: impl Fn() + Send + 'static) -> Option<std::thread::JoinHandle<()>> {
  let listener = TcpListener::bind(SocketAddr::from(([127, 0, 0, 1], port))).ok()?;
  Some(serve_door(listener, show))
}

/// Answers every copy that knocks at a claimed door, making this copy run `show`.
pub fn serve_door(listener: TcpListener, show: impl Fn() + Send + 'static) -> std::thread::JoinHandle<()> {
  std::thread::spawn(move || {
    for stream in listener.incoming().flatten() {
      let _ = stream.set_read_timeout(Some(DOOR_TIMEOUT));
      let mut line = String::new();
      if BufReader::new(&stream).read_line(&mut line).is_ok() && line.trim() == DOOR_ASK {
        let mut stream = &stream;
        let _ = writeln!(stream, "{DOOR_ANSWER}");
        show();
      }
    }
  })
}

fn ask_to_show(addr: SocketAddr) -> bool {
  let Ok(mut stream) = TcpStream::connect_timeout(&addr, DOOR_TIMEOUT) else { return false };
  let _ = stream.set_read_timeout(Some(DOOR_TIMEOUT));
  if writeln!(stream, "{DOOR_ASK}").is_err() {
    return false;
  }
  let mut answer = String::new();
  BufReader::new(&stream).read_line(&mut answer).is_ok() && answer.trim() == DOOR_ANSWER
}

#[cfg(test)]
mod tests {
  use super::*;
  use std::sync::atomic::{AtomicUsize, Ordering};
  use std::sync::Arc;

  #[test]
  fn restarts_stop_after_the_limit_and_come_back_later() {
    let start = Instant::now();
    let mut restarts = Restarts::new(3, Duration::from_secs(60));
    assert!(restarts.allow(start));
    assert!(restarts.allow(start + Duration::from_secs(1)));
    assert!(restarts.allow(start + Duration::from_secs(2)));
    assert!(!restarts.allow(start + Duration::from_secs(3)), "a fourth in a minute is refused");
    assert!(!restarts.allow(start + Duration::from_secs(59)));
    assert!(restarts.allow(start + Duration::from_secs(60)), "the first one has aged out");
  }

  #[test]
  fn settings_default_off_and_survive_a_bad_file() {
    let dir = std::env::temp_dir().join(format!("castle-settings-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    assert_eq!(load_settings(&dir), Settings::default());
    save_settings(&dir, Settings { keep_running: true, keep_awake: false }).unwrap();
    assert!(load_settings(&dir).keep_running);
    std::fs::write(dir.join(SETTINGS_FILE), b"not json").unwrap();
    assert!(!load_settings(&dir).keep_running, "a broken file means the plain behaviour");
    std::fs::write(dir.join(SETTINGS_FILE), b"{}").unwrap();
    assert!(!load_settings(&dir).keep_running);
    let _ = std::fs::remove_dir_all(&dir);
  }

  #[test]
  fn the_sign_in_command_quotes_a_path_with_spaces() {
    let exe = Path::new(r"C:\Program Files\Castle\Castle.exe");
    assert_eq!(sign_in_command(exe), "\"C:\\Program Files\\Castle\\Castle.exe\" --background");
  }

  #[test]
  fn the_program_is_read_back_out_of_an_entry() {
    let exe = Path::new(r"C:\Program Files\Castle\Castle.exe");
    assert_eq!(entry_program(&sign_in_command(exe)).as_deref(), Some(exe));
    assert_eq!(entry_program("/usr/bin/castle --background").as_deref(), Some(Path::new("/usr/bin/castle")));
    assert_eq!(entry_program(""), None);
    assert_eq!(entry_program("\"\" --background"), None);
  }

  #[test]
  fn a_second_copy_asks_the_first_to_show_and_closes() {
    let port = 47000 + (std::process::id() % 1000) as u16;
    let shown = Arc::new(AtomicUsize::new(0));
    let seen = shown.clone();
    assert!(!another_copy_shown(port), "nobody is there yet");
    let first = open_door(port, move || {
      seen.fetch_add(1, Ordering::SeqCst);
    });
    assert!(first.is_some(), "the first copy opens the door");
    assert!(another_copy_shown(port), "the second copy is told to close");
    assert_eq!(shown.load(Ordering::SeqCst), 1);
  }

  #[test]
  fn a_copy_started_together_with_another_waits_for_it_and_closes() {
    let port = 48000 + (std::process::id() % 1000) as u16;
    let Claim::Mine(listener) = claim_door(port) else { panic!("the first copy claims the door") };
    // The first copy is still setting up its window: it serves the door a second later.
    std::thread::spawn(move || {
      std::thread::sleep(Duration::from_secs(1));
      let _ = serve_door(listener, || {});
    });
    assert!(matches!(claim_door(port), Claim::Shown), "the second copy waits for the first and closes");
  }

  #[test]
  fn a_door_held_by_something_else_is_given_up_on() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    assert!(matches!(claim_door_within(port, Duration::from_secs(1)), Claim::Elsewhere));
    drop(other);
  }

  #[test]
  fn something_else_on_the_port_is_not_mistaken_for_castle() {
    let other = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = other.local_addr().unwrap().port();
    std::thread::spawn(move || {
      for stream in other.incoming().flatten() {
        let mut stream = stream;
        let _ = writeln!(stream, "HTTP/1.1 400 Bad Request");
      }
    });
    assert!(!another_copy_shown(port), "a stranger is not Castle");
    assert!(open_door(port, || {}).is_none(), "Castle carries on without a door");
  }

  /// Writes and removes a test entry in the real sign-in place (the person's own Run key on
  /// Windows), never the `Castle` one. Run with `cargo test sign_in_entry -- --ignored`.
  #[test]
  #[ignore]
  fn sign_in_entry_round_trip() {
    let name = "CastleTestEntry";
    let command = sign_in_command(Path::new(r"C:\Program Files\Castle Test\Castle.exe"));
    set_sign_in_entry(name, Some(&command)).unwrap();
    assert_eq!(sign_in_entry(name).as_deref(), Some(command.as_str()));
    set_sign_in_entry(name, None).unwrap();
    assert_eq!(sign_in_entry(name), None);
    set_sign_in_entry(name, None).unwrap(); // removing what is not there is fine
  }
}

//! The Castle desktop app. Besides showing the interface, it runs a box on this computer:
//! the `castled` daemon that ships next to the app. The window asks for `local_box` on
//! start and connects to it, so there is no address or token to type.
//!
//! While it runs it has an icon in the tray (Open, Monitor, Start at sign-in, Keep running
//! when the window closes, Quit). Quitting stops everything: the box it is connected to is
//! asked to stop, and the box stops what it started (Clones' machines, DOGS AI, ComfyUI)
//! before it goes. The app waits for that. Closing the window does the same, unless "Keep
//! running" is on: then the window hides and the box carries on (see server.rs, which also
//! has the sign-in start, the restarts of a box that stopped with an error, and the door
//! that keeps a second copy from opening).
//!
//! When Security > Machines set it up, this computer also reports what it installs and
//! changes to the box every 15 minutes while the app is open (see watch.rs).
//!
//! A box elsewhere (the one at home) is reached through the tunnel inside Castle instead:
//! `box.json` names it under `tunnel`, the app starts `castle-tunnel` next to it, opens the
//! one time Tailscale sign-in page for a new device, and the window talks to a door on
//! 127.0.0.1 that carries everything to that box. No Tailscale app is needed.
//!
//! The monitor is a second, small window (label `widget`) with the box's numbers: the app's
//! own page opened with `?widget=1` (app/src/lib/monitor.js), kept above other windows,
//! without a frame or a taskbar button. The tray's Monitor entry and the app's Monitor
//! button show and hide it. Hidden means closed, so it asks the box for nothing while it is
//! away. Where it was, its size and whether it was open are kept in `monitor.json` in the
//! app's config folder. Closing the main window quits Castle, monitor and all, unless Keep
//! running is on (the monitor then stays where it is).

mod host_here;
mod host_service;
mod server;
mod tailnet;
mod update;
mod watch;
mod way_in;

use std::io::{BufRead, BufReader, Read, Write};
use std::net::{SocketAddr, TcpStream};
use std::path::{Path, PathBuf};
use std::process::{Child, Command, Stdio};
use std::sync::mpsc::{self, RecvTimeoutError};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Mutex;
use std::time::{Duration, Instant};

use serde::{Deserialize, Serialize};
use tauri::{Emitter, Manager, RunEvent};

const DEFAULT_PORT: u16 = 8787;
const DEFAULT_VAULT_FOLDER: &str = "Castle"; // inside the home folder
const CONFIG_FILE: &str = "box.json";
const LOG_FILE: &str = "box.log";
const TOKEN_PATH: [&str; 2] = [".castle", "token"];
const START_TIMEOUT: Duration = Duration::from_secs(15);
/// The Castle service (Windows host) starts the box itself; Windows may take a while after a restart.
const SERVICE_START_TIMEOUT: Duration = Duration::from_secs(45);
const PROBE_TIMEOUT: Duration = Duration::from_millis(300);
const PROBE_PAUSE: Duration = Duration::from_millis(150);
/// How long the box gets to stop itself and what it started when the app closes. VMs get
/// 20 s to shut down and containers 20 s to stop, so this leaves room for both.
const STOP_TIMEOUT: Duration = Duration::from_secs(60);
const TRAY_ID: &str = "castle";
/// The door on this computer that the tunnel opens. Fixed, so the window keeps its session
/// for the box between starts (sessions are remembered by address).
const TUNNEL_PORT: u16 = 8788;
const TUNNEL_LOG: &str = "tunnel.log";
const TUNNEL_STATE_FOLDER: &str = "tunnel"; // inside the app's config folder: this device's identity
/// How long a new device has to finish the Tailscale sign-in before the app gives up.
const TUNNEL_JOIN_TIMEOUT: Duration = Duration::from_secs(600);
/// What castled exits with when it wants to be started again (castled door/pair.rs).
const BOX_RESTART_CODE: i32 = 75;
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000; // no console window flashes up
const MONITOR_LABEL: &str = "widget";
const MONITOR_FILE: &str = "monitor.json";
/// The monitor's first size, its smallest, and its distance from the screen's corner, in
/// the screen's own points (scaled for a high-resolution screen).
const MONITOR_SIZE: f64 = 320.0;
const MONITOR_MIN: f64 = 240.0;
const MONITOR_MARGIN: f64 = 16.0;
/// Moving the monitor writes where it is at most this often (and once more when it closes).
const MONITOR_SAVE_EVERY: Duration = Duration::from_millis(500);
/// The views of Home > Specs (once the Box section) the monitor may send the main window to.
const MONITOR_VIEWS: [&str; 3] = ["screen", "terminal", "activity"];

/// What `box.json` in the app's config folder may set. Every field is optional.
#[derive(Deserialize, Default)]
struct BoxConfig {
  /// The vault folder. Default: `Castle` in the home folder.
  data: Option<PathBuf>,
  /// A games folder (Consoles/ + Roms/) for Arcade.
  arcade: Option<PathBuf>,
  /// Castle's clonewars folder, for Clones.
  clonewars: Option<PathBuf>,
  port: Option<u16>,
  /// A box elsewhere, reached through the tunnel inside Castle. When set, no box is started
  /// on this computer.
  tunnel: Option<TunnelConfig>,
}

/// `"tunnel": { "box": "https://box.example.ts.net", "name": "castle-laptop", "port": 8788 }`
#[derive(Deserialize)]
struct TunnelConfig {
  /// The box's address on the tailnet.
  #[serde(rename = "box")]
  box_url: String,
  /// How this device is named on the tailnet. Default: castle-desktop.
  name: Option<String>,
  /// The door on this computer. Default: 8788.
  port: Option<u16>,
}

#[derive(Serialize)]
struct LocalBox {
  url: String,
  /// Empty for a box through the tunnel: the device signs in with a session of its own.
  token: String,
  tunnel: bool,
}

/// One line the tunnel helper prints (see tunnel/main.go).
#[derive(Deserialize)]
struct TunnelLine {
  event: String,
  url: Option<String>,
  message: Option<String>,
}

/// Told to the window while the tunnel joins: `login` with the sign-in page's address.
#[derive(Clone, Serialize)]
struct TunnelNotice {
  event: &'static str,
  url: String,
}

/// The tunnel helper this app started, if any.
#[derive(Default)]
struct Tunnel {
  child: Mutex<Option<Child>>,
}

/// The daemon this app started, if it started one, and the box the window connected to
/// (its port and token), which is asked to stop when the app exits.
#[derive(Default)]
struct Daemon {
  child: Mutex<Option<Child>>,
  connected: Mutex<Option<(u16, String)>>,
}

/// Where the monitor was and whether it was open, in the screen's pixels (monitor.json).
#[derive(Serialize, Deserialize, Default, Clone, Copy)]
struct MonitorPlace {
  x: Option<i32>,
  y: Option<i32>,
  width: Option<u32>,
  height: Option<u32>,
  open: bool,
}

#[derive(Default)]
struct MonitorState {
  place: Mutex<Option<MonitorPlace>>,
  saved_at: Mutex<Option<Instant>>,
  /// Set while Castle quits: the monitor goes with it but stays "open" for next time.
  quitting: AtomicBool,
}

fn is_listening(port: u16) -> bool {
  TcpStream::connect_timeout(&SocketAddr::from(([127, 0, 0, 1], port)), PROBE_TIMEOUT).is_ok()
}

/// A program that ships next to the app (Tauri's externalBin drops the target triple).
fn bundled(name: &str) -> Option<PathBuf> {
  let file = if cfg!(windows) { format!("{name}.exe") } else { name.to_string() };
  let path = std::env::current_exe().ok()?.parent()?.join(file);
  path.is_file().then_some(path)
}

fn daemon_path() -> Option<PathBuf> {
  bundled("castled")
}

/// The clonewars folder in the app's resources, and the copy of it the box runs from.
const CLONEWARS_DIR: &str = "clonewars";
/// In the copy: the app version it was copied from, so an update copies it again.
const CLONEWARS_STAMP: &str = ".castle-version";

/// Castle's clonewars folder, for Automation Stable on this computer: the one `box.json` names,
/// or the one the app ships, copied into the app's own data folder. The copy is writable (the
/// install folder is not), and what machines download goes beside it, in `data/clonewars`,
/// so it stays on this computer and survives updates. None when there is neither.
fn clonewars_folder(app: &tauri::AppHandle, config: &BoxConfig) -> Option<PathBuf> {
  if let Some(dir) = config.clonewars.as_ref().filter(|d| d.is_dir()) {
    return Some(dir.clone());
  }
  let shipped = app.path().resource_dir().ok()?.join(CLONEWARS_DIR);
  if !shipped.join("start.ps1").is_file() {
    return None;
  }
  let copy = app.path().app_local_data_dir().ok()?.join(CLONEWARS_DIR);
  let version = app.package_info().version.to_string();
  let stamp = copy.join(CLONEWARS_STAMP);
  if std::fs::read_to_string(&stamp).ok().as_deref() != Some(version.as_str()) {
    // Copied over what is there: a profile someone added to the copy stays.
    copy_tree(&shipped, &copy).ok()?;
    // The launcher shares this folder with every VM; it ships empty, so it is not in the bundle.
    let _ = std::fs::create_dir_all(copy.join("scripts").join("wine-apps"));
    std::fs::write(&stamp, &version).ok()?;
  }
  Some(copy)
}

fn copy_tree(from: &Path, to: &Path) -> std::io::Result<()> {
  std::fs::create_dir_all(to)?;
  for entry in std::fs::read_dir(from)? {
    let entry = entry?;
    let target = to.join(entry.file_name());
    if entry.file_type()?.is_dir() {
      copy_tree(&entry.path(), &target)?;
    } else {
      std::fs::copy(entry.path(), &target)?;
    }
  }
  Ok(())
}

/// Opens a web page in the person's own browser, with no console window.
fn open_in_browser(url: &str) {
  // Not explorer.exe on Windows: given a long address, or one with & or ? in it (the Castle
  // sign-in page), it opens a File Explorer window instead of the browser. The URL protocol
  // handler hands the address to the default browser whatever it holds.
  let mut command = if cfg!(windows) {
    let mut c = Command::new("rundll32.exe");
    c.arg("url.dll,FileProtocolHandler");
    c
  } else if cfg!(target_os = "macos") {
    Command::new("open")
  } else {
    Command::new("xdg-open")
  };
  command.arg(url).stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
  }
  let _ = command.spawn();
}

/// Where Castle accounts live. The app may send the person's browser there and nowhere else.
const CASTLE_PAGES: [&str; 2] = ["https://c.dogs.red/", "https://castle.dogs.red/"];
const CASTLE_PAGE_MAX: usize = 2048;

/// True for an address on Castle's own sites, made only of characters an address is made of.
fn is_castle_page(url: &str) -> bool {
  url.len() <= CASTLE_PAGE_MAX
    && CASTLE_PAGES.iter().any(|site| url.starts_with(site))
    && url.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b))
}

/// Opens a Castle accounts page in the person's own browser: where signing in happens
/// (app/src/lib/signin.js), so the app itself never shows a password. Any other address is refused.
#[tauri::command]
fn open_castle_page(url: String) -> Result<(), String> {
  if !is_castle_page(&url) {
    return Err("That is not a Castle page.".to_string());
  }
  // A phone's shell opens pages its own way (scripts/android-shell.mjs); there is no command to run there.
  if cfg!(mobile) {
    return Err("This device opens pages another way.".to_string());
  }
  open_in_browser(&url);
  Ok(())
}

/// True for an https address of any site, made only of characters an address is made of.
fn is_web_page(url: &str) -> bool {
  url.len() <= CASTLE_PAGE_MAX
    && url.starts_with("https://")
    && url.len() > "https://".len()
    && url.bytes().all(|b| b.is_ascii_alphanumeric() || b"-._~:/?#[]@!$&'()*+,;=%".contains(&b))
}

/// Opens another site's page in the person's own browser, never in the app's window: a
/// link in an automation's results (app/src/lib/outside.js, openLink). https only.
#[tauri::command]
fn open_web_page(url: String) -> Result<(), String> {
  if !is_web_page(&url) {
    return Err("Only https pages open in the browser.".to_string());
  }
  if cfg!(mobile) {
    return Err("This device opens pages another way.".to_string());
  }
  open_in_browser(&url);
  Ok(())
}

/// Opens Tailscale so the person can switch it on or sign in: its own app where this computer
/// has it, else its download page. True when the app itself opened. The phone does this in
/// its own shell (scripts/android-watch.mjs, CastleFind.openTailscale).
#[tauri::command]
fn tailscale_open() -> Result<bool, String> {
  if cfg!(mobile) {
    return Err("This device opens Tailscale another way.".to_string());
  }
  let app = if cfg!(windows) { r"C:\Program Files\Tailscale\tailscale-ipn.exe" } else if cfg!(target_os = "macos") { "/Applications/Tailscale.app" } else { "" };
  if !app.is_empty() && std::path::Path::new(app).exists() {
    let mut command = if cfg!(target_os = "macos") {
      let mut c = Command::new("open");
      c.arg(app);
      c
    } else {
      Command::new(app)
    };
    command.stdin(Stdio::null()).stdout(Stdio::null()).stderr(Stdio::null());
    #[cfg(windows)]
    {
      use std::os::windows::process::CommandExt;
      command.creation_flags(CREATE_NO_WINDOW);
    }
    if command.spawn().is_ok() {
      return Ok(true);
    }
  }
  open_in_browser("https://tailscale.com/download");
  Ok(false)
}

fn stop_child(child: &mut Option<Child>) {
  if let Some(mut c) = child.take() {
    let _ = c.kill();
    let _ = c.wait();
  }
}

/// The box elsewhere, through the tunnel: starts `castle-tunnel` unless it already runs,
/// and waits until this device is on the tailnet. A new device gets the Tailscale sign-in
/// page opened in the browser (and the window is told), once; its identity is kept in the
/// app's config folder after that.
fn tunnel_box(app: &tauri::AppHandle, config_dir: &Path, config: &TunnelConfig, tunnel: &Tunnel) -> Result<LocalBox, String> {
  let port = config.port.unwrap_or(TUNNEL_PORT);
  let url = format!("http://127.0.0.1:{port}");
  let ready = || Ok(LocalBox { url: url.clone(), token: String::new(), tunnel: true });

  let mut child = tunnel.child.lock().map_err(|_| "The tunnel state is unavailable".to_string())?;
  if child.as_mut().is_some_and(|c| matches!(c.try_wait(), Ok(None))) && is_listening(port) {
    return ready();
  }
  stop_child(&mut child);
  if is_listening(port) {
    return Err(format!("Something else uses port {port}, which the tunnel needs. Set another under tunnel.port in {CONFIG_FILE}."));
  }
  let exe = bundled("castle-tunnel").ok_or("This build of Castle has no tunnel inside it")?;
  let log_path = config_dir.join(TUNNEL_LOG);
  let log = std::fs::File::create(&log_path).map_err(|e| e.to_string())?;
  let mut command = Command::new(exe);
  command
    .arg("-state")
    .arg(config_dir.join(TUNNEL_STATE_FOLDER))
    .arg("-box")
    .arg(&config.box_url)
    .arg("-name")
    .arg(config.name.as_deref().unwrap_or("castle-desktop"))
    .arg("-listen")
    .arg(format!("127.0.0.1:{port}"))
    .stdin(Stdio::null())
    .stdout(Stdio::piped())
    .stderr(log);
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
  }
  let mut spawned = command.spawn().map_err(|e| format!("Can't start the tunnel: {e}"))?;
  let stdout = spawned.stdout.take().ok_or("Can't read the tunnel")?;
  *child = Some(spawned);

  // Read on a thread so the wait can end; it keeps draining the pipe after `ready`.
  let (lines, heard) = mpsc::channel();
  std::thread::spawn(move || {
    for line in BufReader::new(stdout).lines().map_while(Result::ok) {
      let _ = lines.send(line);
    }
  });
  let deadline = Instant::now() + TUNNEL_JOIN_TIMEOUT;
  loop {
    let line = match heard.recv_timeout(deadline.saturating_duration_since(Instant::now())) {
      Ok(line) => line,
      Err(RecvTimeoutError::Timeout) => {
        stop_child(&mut child);
        return Err("The tunnel did not finish joining in 10 minutes. Open Castle again for a new sign-in link.".into());
      }
      Err(RecvTimeoutError::Disconnected) => {
        stop_child(&mut child);
        return Err(format!("The tunnel stopped. See {}", log_path.display()));
      }
    };
    let Ok(said) = serde_json::from_str::<TunnelLine>(&line) else { continue };
    match said.event.as_str() {
      "login" => {
        // Only a web page is opened, never anything else the line might hold.
        if let Some(link) = said.url.filter(|u| u.starts_with("https://")) {
          open_in_browser(&link);
          let _ = app.emit("castle-tunnel", TunnelNotice { event: "login", url: link });
        }
      }
      "ready" => return ready(),
      "error" => {
        stop_child(&mut child);
        return Err(said.message.unwrap_or_else(|| "The tunnel stopped".into()));
      }
      _ => {}
    }
  }
}

fn read_config(app: &tauri::AppHandle) -> Result<(PathBuf, BoxConfig), String> {
  let dir = app.path().app_config_dir().map_err(|e| e.to_string())?;
  std::fs::create_dir_all(&dir).map_err(|e| format!("Can't create {}: {e}", dir.display()))?;
  let config = match std::fs::read(dir.join(CONFIG_FILE)) {
    Ok(bytes) => serde_json::from_slice(&bytes).map_err(|e| format!("{CONFIG_FILE} is not valid: {e}"))?,
    Err(_) => BoxConfig::default(),
  };
  Ok((dir, config))
}

/// Starts the bundled daemon. `fresh` starts a new box.log; a restart adds to it, so what
/// the box said before it stopped is still there to read.
fn spawn_daemon(exe: &Path, config_dir: &Path, config: &BoxConfig, clonewars: Option<&Path>, data: &Path, port: u16, fresh: bool) -> Result<Child, String> {
  let log = std::fs::OpenOptions::new()
    .create(true)
    .write(true)
    .truncate(fresh)
    .append(!fresh)
    .open(config_dir.join(LOG_FILE))
    .map_err(|e| e.to_string())?;
  let mut command = Command::new(exe);
  command.arg("--data").arg(data).arg("--bind").arg(format!("127.0.0.1:{port}"));
  // A folder that is not there right now (an unplugged drive) is left out, so the box still starts.
  if let Some(dir) = config.arcade.as_ref().filter(|d| d.is_dir()) {
    command.arg("--arcade").arg(dir);
  }
  if let Some(dir) = clonewars {
    command.arg("--clonewars").arg(dir);
  }
  command.stdin(Stdio::null()).stdout(log.try_clone().map_err(|e| e.to_string())?).stderr(log);
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(CREATE_NO_WINDOW);
  }
  command.spawn().map_err(|e| format!("Can't start the box: {e}"))
}

/// The box on this computer: starts the bundled daemon unless one is already listening,
/// then hands the window its address and token.
#[tauri::command(async)]
fn local_box(app: tauri::AppHandle) -> Result<LocalBox, String> {
  start_box(&app)
}

/// The vault folder `box.json` names, or `Castle` in the home folder.
fn vault_folder(app: &tauri::AppHandle, config: &BoxConfig) -> Result<PathBuf, String> {
  match &config.data {
    Some(dir) => Ok(dir.clone()),
    None => Ok(app.path().home_dir().map_err(|e| e.to_string())?.join(DEFAULT_VAULT_FOLDER)),
  }
}

/// What `local_box` does; also run at once when the app starts to the tray at sign-in.
fn start_box(app: &tauri::AppHandle) -> Result<LocalBox, String> {
  let (config_dir, config) = read_config(app)?;
  if let Some(through) = &config.tunnel {
    return tunnel_box(app, &config_dir, through, &app.state::<Tunnel>());
  }
  let daemon = app.state::<Daemon>();
  let port = config.port.unwrap_or(DEFAULT_PORT);
  let data = vault_folder(app, &config)?;

  let mut running = daemon.child.lock().map_err(|_| "The box state is unavailable".to_string())?;
  // A Windows host: the Castle service runs the box, day and night (host_service.rs). The app
  // never starts one of its own then; it only asks Windows to start the service if it stopped.
  if !is_listening(port) && host_service::installed() {
    host_service::start()?;
    let deadline = Instant::now() + SERVICE_START_TIMEOUT;
    while !is_listening(port) {
      if Instant::now() > deadline {
        return Err(r"The Castle service did not start. See C:\ProgramData\Castle\box.log".into());
      }
      std::thread::sleep(PROBE_PAUSE);
    }
  }
  if !is_listening(port) {
    let exe = daemon_path().ok_or("This build of Castle has no box inside it")?;
    std::fs::create_dir_all(&data).map_err(|e| format!("Can't create {}: {e}", data.display()))?;
    let clonewars = clonewars_folder(app, &config);
    *running = Some(spawn_daemon(&exe, &config_dir, &config, clonewars.as_deref(), &data, port, true)?);
    let deadline = Instant::now() + START_TIMEOUT;
    while !is_listening(port) {
      if Instant::now() > deadline {
        return Err(format!("The box did not start. See {}", config_dir.join(LOG_FILE).display()));
      }
      std::thread::sleep(PROBE_PAUSE);
    }
  }

  let token_file = TOKEN_PATH.iter().fold(data.clone(), |path, part| path.join(part));
  let token = std::fs::read_to_string(&token_file)
    .map_err(|_| format!("A box is running on port {port}, but its token is not in {}", data.display()))?;
  let token = token.trim().to_string();
  if let Ok(mut connected) = daemon.connected.lock() {
    *connected = Some((port, token.clone()));
  }
  Ok(LocalBox { url: format!("http://127.0.0.1:{port}"), token, tunnel: false })
}

/// Looks at the box this app started every few seconds. One that stopped with an error is
/// started again (box.log keeps what it said), at most RESTART_LIMIT times in
/// RESTART_WINDOW. One that stopped because it was asked to (a clean exit) stays stopped. A
/// box the app did not start, or one Quit is stopping, is not looked at: `stop_box` takes
/// the child away first.
fn watch_box(app: tauri::AppHandle) {
  let mut restarts = server::Restarts::new(server::RESTART_LIMIT, server::RESTART_WINDOW);
  loop {
    std::thread::sleep(server::WATCH_EVERY);
    let daemon = app.state::<Daemon>();
    let Ok(mut running) = daemon.child.lock() else { return };
    let Some(child) = running.as_mut() else { continue };
    let Ok(Some(status)) = child.try_wait() else { continue };
    *running = None;
    // The box asked to be started again (castled `RESTART_CODE`: a pairing or a Castle setup
    // change takes effect on the next start). Not an error, and not counted as one.
    if status.code() == Some(BOX_RESTART_CODE) {
      match restart_box(&app) {
        Ok(Some(child)) => *running = Some(child),
        Ok(None) => {}
        Err(e) => tray_says(&app, &format!("Castle: the box could not start again: {e}")),
      }
      continue;
    }
    if status.success() {
      tray_says(&app, "Castle: the box was stopped. Open Castle to start it again.");
      continue;
    }
    if !restarts.allow(Instant::now()) {
      tray_says(&app, "Castle: the box keeps stopping, so it was left off. See box.log.");
      continue;
    }
    match restart_box(&app) {
      Ok(Some(child)) => {
        *running = Some(child);
        tray_says(&app, "Castle: the box stopped with an error and was started again.");
      }
      Ok(None) => tray_says(&app, "Castle: the box stopped, and something else now answers on its port."),
      Err(e) => tray_says(&app, &format!("Castle: the box stopped and could not start again: {e}")),
    }
  }
}

/// Starts the box again after it stopped with an error, without waiting for it.
fn restart_box(app: &tauri::AppHandle) -> Result<Option<Child>, String> {
  let (config_dir, config) = read_config(app)?;
  let port = config.port.unwrap_or(DEFAULT_PORT);
  if config.tunnel.is_some() || is_listening(port) || host_service::installed() {
    return Ok(None);
  }
  let exe = daemon_path().ok_or("This build of Castle has no box inside it")?;
  let data = vault_folder(app, &config)?;
  let clonewars = clonewars_folder(app, &config);
  spawn_daemon(&exe, &config_dir, &config, clonewars.as_deref(), &data, port, false).map(Some)
}

/// What the tray icon says when the pointer rests on it.
fn tray_says(app: &tauri::AppHandle, text: &str) {
  #[cfg(desktop)]
  if let Some(tray) = app.tray_by_id(TRAY_ID) {
    let _ = tray.set_tooltip(Some(text));
  }
  #[cfg(not(desktop))]
  let _ = (app, text);
}

/// The desktop settings (desktop.json) and the tray's two check marks, kept in step.
#[derive(Default)]
struct ServerState {
  settings: Mutex<server::Settings>,
  #[cfg(desktop)]
  checks: Mutex<Option<(tauri::menu::CheckMenuItem<tauri::Wry>, tauri::menu::CheckMenuItem<tauri::Wry>)>>,
}

#[cfg_attr(mobile, allow(dead_code))]
fn keep_running(app: &tauri::AppHandle) -> bool {
  app.state::<ServerState>().settings.lock().map(|s| s.keep_running).unwrap_or(false)
}

#[cfg_attr(mobile, allow(dead_code))]
fn set_keep_running(app: &tauri::AppHandle, on: bool) {
  let state = app.state::<ServerState>();
  if let Ok(mut settings) = state.settings.lock() {
    settings.keep_running = on;
    if let Ok(dir) = app.path().app_config_dir() {
      if let Err(e) = server::save_settings(&dir, *settings) {
        tray_says(app, &format!("Castle: could not keep that setting: {e}"));
      }
    }
  }
  sync_checks(app);
}

/// The sign-in start entry this copy of Castle should have: itself, with --background.
#[cfg_attr(mobile, allow(dead_code))]
fn own_sign_in_command() -> Option<String> {
  std::env::current_exe().ok().map(|exe| server::sign_in_command(&exe))
}

/// Turns the sign-in start on or off. On also turns Keep running on: a Castle that started
/// hidden at sign-in should not stop the box the first time its window is closed.
#[cfg_attr(mobile, allow(dead_code))]
fn set_start_at_sign_in(app: &tauri::AppHandle, on: bool) {
  let command = own_sign_in_command();
  let result = match (on, command.as_deref()) {
    (true, None) => Err("Castle could not find where it is installed".to_string()),
    (true, Some(command)) => server::set_sign_in_entry(server::SIGN_IN_NAME, Some(command)),
    (false, _) => server::set_sign_in_entry(server::SIGN_IN_NAME, None),
  };
  match result {
    Ok(()) if on => set_keep_running(app, true),
    Ok(()) => sync_checks(app),
    Err(e) => {
      tray_says(app, &format!("Castle: {e}"));
      sync_checks(app);
    }
  }
}

/// An entry whose program is gone (an older install in another folder) is pointed at this
/// copy. One whose program is still there is left alone: another copy (a test build, one in
/// Downloads) must not take the sign-in start over just by being opened.
#[cfg_attr(mobile, allow(dead_code))]
fn refresh_sign_in_entry() {
  if let (Some(entry), Some(own)) = (server::sign_in_entry(server::SIGN_IN_NAME), own_sign_in_command()) {
    let gone = server::entry_program(&entry).map_or(true, |exe| !exe.is_file());
    if entry != own && gone {
      let _ = server::set_sign_in_entry(server::SIGN_IN_NAME, Some(&own));
    }
  }
}

/// Puts the tray's check marks where the settings really are.
fn sync_checks(app: &tauri::AppHandle) {
  #[cfg(desktop)]
  if let Ok(checks) = app.state::<ServerState>().checks.lock() {
    if let Some((sign_in, keep)) = checks.as_ref() {
      let _ = sign_in.set_checked(server::sign_in_entry(server::SIGN_IN_NAME).is_some());
      let _ = keep.set_checked(keep_running(app));
    }
  }
  #[cfg(not(desktop))]
  let _ = app;
}

/// Asks the box on `port` to stop (POST /api/v1/box/stop). It answers at once and then stops
/// what it started; `stop_box` waits for that.
fn ask_box_to_stop(port: u16, token: &str) -> bool {
  let addr = SocketAddr::from(([127, 0, 0, 1], port));
  let Ok(mut stream) = TcpStream::connect_timeout(&addr, PROBE_TIMEOUT) else { return false };
  let _ = stream.set_read_timeout(Some(Duration::from_secs(5)));
  let request = format!(
    "POST /api/v1/box/stop HTTP/1.1\r\nHost: {addr}\r\nAuthorization: Bearer {token}\r\nContent-Length: 0\r\nConnection: close\r\n\r\n"
  );
  if stream.write_all(request.as_bytes()).is_err() {
    return false;
  }
  let mut answer = Vec::new();
  let _ = stream.take(4096).read_to_end(&mut answer);
  answer.starts_with(b"HTTP/1.1 200")
}

/// Stops the box this app started, and waits until it has stopped everything it started. A
/// box that was already answering when the app opened is not this app's to stop: another
/// copy of Castle runs it, or it is a box elsewhere reached through a tunnel on the same
/// port (quitting the laptop's app used to stop the box at home). It is left running.
fn stop_box(app: &tauri::AppHandle) {
  let daemon = app.state::<Daemon>();
  let ours = daemon.child.lock().ok().and_then(|mut c| c.take());
  if ours.is_none() {
    return;
  }
  let connected = daemon.connected.lock().ok().and_then(|c| c.clone());
  let deadline = Instant::now() + STOP_TIMEOUT;
  let asked = connected.is_some_and(|(port, token)| {
    let asked = ask_box_to_stop(port, &token);
    while asked && is_listening(port) && Instant::now() < deadline {
      std::thread::sleep(PROBE_PAUSE);
    }
    asked
  });
  if let Some(mut child) = ours {
    // It stops by itself once asked; ended at once if it could not be asked, or at the deadline.
    while asked && matches!(child.try_wait(), Ok(None)) && Instant::now() < deadline {
      std::thread::sleep(PROBE_PAUSE);
    }
    let _ = child.kill();
    let _ = child.wait();
  }
}

/// Stops the box and the tunnel this app started, as quitting does (an update's installer
/// needs their files free). Run again at exit it finds nothing left to stop.
fn stop_everything(app: &tauri::AppHandle) {
  stop_box(app);
  host_here::release(app);
  if let Ok(mut child) = app.state::<Tunnel>().child.lock() {
    stop_child(&mut child);
  }
}

#[cfg(desktop)]
fn show_window(app: &tauri::AppHandle) {
  if let Some(window) = app.get_webview_window("main") {
    let _ = window.unminimize();
    let _ = window.show();
    let _ = window.set_focus();
  }
}

fn monitor_file(app: &tauri::AppHandle) -> Option<PathBuf> {
  app.path().app_config_dir().ok().map(|dir| dir.join(MONITOR_FILE))
}

/// The monitor's place as last kept: in memory, else from monitor.json.
fn monitor_place(app: &tauri::AppHandle) -> MonitorPlace {
  let state = app.state::<MonitorState>();
  let mut place = state.place.lock().unwrap_or_else(|e| e.into_inner());
  *place.get_or_insert_with(|| {
    monitor_file(app)
      .and_then(|file| std::fs::read(file).ok())
      .and_then(|bytes| serde_json::from_slice(&bytes).ok())
      .unwrap_or_default()
  })
}

/// Keeps the monitor's place; `now` writes it at once, otherwise at most every half second.
fn keep_monitor_place(app: &tauri::AppHandle, place: MonitorPlace, now: bool) {
  let state = app.state::<MonitorState>();
  *state.place.lock().unwrap_or_else(|e| e.into_inner()) = Some(place);
  let mut saved_at = state.saved_at.lock().unwrap_or_else(|e| e.into_inner());
  if !now && saved_at.is_some_and(|at| at.elapsed() < MONITOR_SAVE_EVERY) {
    return;
  }
  *saved_at = Some(Instant::now());
  if let (Some(file), Ok(bytes)) = (monitor_file(app), serde_json::to_vec_pretty(&place)) {
    if let Some(dir) = file.parent() {
      let _ = std::fs::create_dir_all(dir);
    }
    let _ = std::fs::write(file, bytes);
  }
}

/// Where a monitor window is now, with `open` as given.
#[cfg(desktop)]
fn monitor_place_of(window: &tauri::Window, open: bool) -> Option<MonitorPlace> {
  let at = window.outer_position().ok()?;
  let size = window.inner_size().ok()?;
  Some(MonitorPlace { x: Some(at.x), y: Some(at.y), width: Some(size.width), height: Some(size.height), open })
}

/// Whether a saved place is still on one of the screens (a screen may have been unplugged).
#[cfg(desktop)]
fn on_a_screen(app: &tauri::AppHandle, x: i32, y: i32) -> bool {
  let (px, py) = (x + 40, y + 10); // a little way into the window, so its edge is not enough
  app.available_monitors().unwrap_or_default().iter().any(|m| {
    let (mx, my) = (m.position().x, m.position().y);
    px >= mx && py >= my && px < mx + m.size().width as i32 && py < my + m.size().height as i32
  })
}

/// Shows the monitor where it was, or in the top-right corner of the main screen.
#[cfg(desktop)]
fn monitor_show(app: &tauri::AppHandle) -> tauri::Result<()> {
  use tauri::{PhysicalPosition, PhysicalSize, WebviewUrl, WebviewWindowBuilder};
  if let Some(window) = app.get_webview_window(MONITOR_LABEL) {
    window.show()?;
    return window.set_focus();
  }
  let window = WebviewWindowBuilder::new(app, MONITOR_LABEL, WebviewUrl::App("index.html?widget=1".into()))
    .title("Castle monitor")
    .decorations(false)
    .always_on_top(true)
    .skip_taskbar(true)
    .resizable(true)
    .maximizable(false)
    .minimizable(false)
    .inner_size(MONITOR_SIZE, MONITOR_SIZE)
    .min_inner_size(MONITOR_MIN, MONITOR_MIN)
    .visible(false)
    .build()?;
  let place = monitor_place(app);
  match (place.x, place.y, place.width, place.height) {
    (Some(x), Some(y), Some(width), Some(height)) if on_a_screen(app, x, y) => {
      window.set_size(PhysicalSize::new(width, height))?;
      window.set_position(PhysicalPosition::new(x, y))?;
    }
    _ => {
      if let Some(screen) = app.primary_monitor()?.or(window.current_monitor()?) {
        let scale = screen.scale_factor();
        let area = screen.work_area();
        let width = (MONITOR_SIZE * scale).round() as i32;
        let margin = (MONITOR_MARGIN * scale).round() as i32;
        window.set_position(PhysicalPosition::new(area.position.x + area.size.width as i32 - width - margin, area.position.y + margin))?;
      }
    }
  }
  window.show()?;
  keep_monitor_place(app, MonitorPlace { open: true, ..place }, true);
  Ok(())
}

/// Closes the monitor, keeping where it was. Closed rather than hidden, so it stops asking
/// the box. `open` is what is kept for next time: false when someone closed it, true when
/// it only goes because Castle is quitting.
#[cfg(desktop)]
fn monitor_close(app: &tauri::AppHandle, open: bool) {
  if let Some(window) = app.get_webview_window(MONITOR_LABEL) {
    if open {
      app.state::<MonitorState>().quitting.store(true, Ordering::SeqCst);
    }
    let kept = window.as_ref().window();
    let place = monitor_place_of(&kept, open).unwrap_or(MonitorPlace { open, ..monitor_place(app) });
    keep_monitor_place(app, place, true);
    let _ = window.destroy();
  }
}

/// Shows the monitor if it is closed, closes it if it is open. Answers whether it is open now.
#[cfg(desktop)]
fn monitor_flip(app: &tauri::AppHandle) -> Result<bool, String> {
  if app.get_webview_window(MONITOR_LABEL).is_some() {
    monitor_close(app, false);
    Ok(false)
  } else {
    monitor_show(app).map_err(|e| format!("The monitor could not open: {e}"))?;
    Ok(true)
  }
}

/// The app's Monitor button and the monitor's own close button.
#[tauri::command(async)]
fn monitor_toggle(app: tauri::AppHandle) -> Result<bool, String> {
  #[cfg(desktop)]
  {
    monitor_flip(&app)
  }
  #[cfg(not(desktop))]
  {
    let _ = app;
    Err("The monitor is for the desktop app".into())
  }
}

/// The monitor's Screen and Terminal buttons: the main window comes to the front at Box >
/// that view (the window is told with the `castle-open` event). No view just brings it forward.
#[tauri::command(async)]
fn monitor_open_main(app: tauri::AppHandle, view: Option<String>) -> Result<(), String> {
  let view = view.filter(|v| MONITOR_VIEWS.contains(&v.as_str()));
  #[cfg(desktop)]
  show_window(&app);
  app.emit_to("main", "castle-open", serde_json::json!({ "view": view })).map_err(|e| e.to_string())
}

/// Keeps the monitor's place as it moves, and lets it go with the main window.
#[cfg(desktop)]
fn on_window_event(window: &tauri::Window, event: &tauri::WindowEvent) {
  use tauri::WindowEvent;
  let app = window.app_handle();
  match (window.label(), event) {
    (MONITOR_LABEL, WindowEvent::Moved(_) | WindowEvent::Resized(_)) => {
      if app.state::<MonitorState>().quitting.load(Ordering::SeqCst) {
        return;
      }
      if let Some(place) = monitor_place_of(window, true) {
        keep_monitor_place(app, place, false);
      }
    }
    // Closed some other way (Alt+F4): closed next time too.
    (MONITOR_LABEL, WindowEvent::CloseRequested { .. }) => {
      if !app.state::<MonitorState>().quitting.load(Ordering::SeqCst) {
        let place = monitor_place_of(window, false).unwrap_or(MonitorPlace { open: false, ..monitor_place(app) });
        keep_monitor_place(app, place, true);
      }
    }
    // With Keep running on, the main window only hides: the box, the tray icon and the
    // monitor stay, and Quit in the tray is what stops them.
    ("main", WindowEvent::CloseRequested { api, .. }) if keep_running(app) => {
      api.prevent_close();
      let _ = window.hide();
      tray_says(app, "Castle: the box is running. Quit from this menu to stop it.");
    }
    // Otherwise the main window closing quits Castle, as it always has: the monitor goes too,
    // and opens again next time if it was open.
    ("main", WindowEvent::CloseRequested { .. }) => monitor_close(app, true),
    _ => {}
  }
}

/// The tray icon: a click opens the window; its menu opens it or quits Castle.
#[cfg(desktop)]
fn tray(app: &tauri::App) -> tauri::Result<()> {
  use tauri::menu::{CheckMenuItem, Menu, MenuItem, PredefinedMenuItem};
  use tauri::tray::{MouseButton, MouseButtonState, TrayIconBuilder, TrayIconEvent};

  let open = MenuItem::with_id(app, "open", "Open Castle", true, None::<&str>)?;
  let monitor = MenuItem::with_id(app, "monitor", "Monitor", true, None::<&str>)?;
  let starts = server::sign_in_entry(server::SIGN_IN_NAME).is_some();
  let sign_in = CheckMenuItem::with_id(app, "sign-in", "Start at sign-in", true, starts, None::<&str>)?;
  let keep = CheckMenuItem::with_id(app, "keep", "Keep running when the window closes", true, keep_running(app.handle()), None::<&str>)?;
  // On a Windows host the service keeps the box running after Castle quits.
  let quit_label = if host_service::installed() { "Quit Castle (the castle keeps running)" } else { "Quit Castle (stops the box)" };
  let quit = MenuItem::with_id(app, "quit", quit_label, true, None::<&str>)?;
  let separator = PredefinedMenuItem::separator(app)?;
  let menu = Menu::with_items(app, &[&open, &monitor, &separator, &sign_in, &keep, &PredefinedMenuItem::separator(app)?, &quit])?;
  if let Ok(mut checks) = app.state::<ServerState>().checks.lock() {
    *checks = Some((sign_in, keep));
  }
  let mut builder = TrayIconBuilder::with_id(TRAY_ID)
    .tooltip("Castle")
    .menu(&menu)
    .show_menu_on_left_click(false)
    .on_menu_event(|app, event| match event.id.as_ref() {
      "open" => show_window(app),
      "monitor" => {
        let _ = monitor_flip(app);
      }
      // A check mark flips itself when clicked; the setting is changed and the mark put back
      // where the setting really is.
      "sign-in" => set_start_at_sign_in(app, server::sign_in_entry(server::SIGN_IN_NAME).is_none()),
      "keep" => set_keep_running(app, !keep_running(app)),
      "quit" => {
        monitor_close(app, true); // it opens again next time
        app.exit(0)
      }
      _ => {}
    })
    .on_tray_icon_event(|tray, event| {
      if let TrayIconEvent::Click { button: MouseButton::Left, button_state: MouseButtonState::Up, .. } = event {
        show_window(tray.app_handle());
      }
    });
  if let Some(icon) = app.default_window_icon() {
    builder = builder.icon(icon.clone());
  }
  builder.build(app)?;
  Ok(())
}

#[cfg_attr(mobile, tauri::mobile_entry_point)]
pub fn run() {
  // One copy at a time: the door is claimed before anything starts. A copy already running
  // (perhaps hidden in the tray, or starting at this moment) shows its window instead.
  #[cfg(desktop)]
  let door = match server::claim_door(server::DOOR_PORT) {
    server::Claim::Shown => return,
    server::Claim::Mine(listener) => Some(listener),
    server::Claim::Elsewhere => None,
  };
  let background = std::env::args().any(|arg| arg == server::BACKGROUND_ARG);
  tauri::Builder::default()
    .manage(Daemon::default())
    .manage(Tunnel::default())
    .manage(MonitorState::default())
    .manage(ServerState::default())
    .manage(host_here::Awake::default())
    .manage(way_in::Job::default())
    .invoke_handler(tauri::generate_handler![local_box, open_castle_page, open_web_page, monitor_toggle, monitor_open_main, update::install_update, update::open_update_page, watch::watch_enable, watch::watch_status, watch::watch_disable, tailnet::tailnet_find, tailscale_open, host_here::host_state, host_here::host_here, host_here::set_vault, host_here::host_health, way_in::way_in_state, way_in::way_in_start, way_in::way_in_install])
    .on_window_event(|_window, _event| {
      #[cfg(desktop)]
      on_window_event(_window, _event);
    })
    .setup(move |app| {
      if let Ok(dir) = app.path().app_config_dir() {
        if let Ok(mut settings) = app.state::<ServerState>().settings.lock() {
          *settings = server::load_settings(&dir);
        }
      }
      // A computer that is a castle stays awake while Castle runs (host_here.rs).
      #[cfg(desktop)]
      if app.state::<ServerState>().settings.lock().is_ok_and(|s| s.keep_awake) {
        host_here::hold_awake(app.handle(), true);
      }
      #[cfg(desktop)]
      {
        refresh_sign_in_entry();
        tray(app)?;
        let handle = app.handle().clone();
        if let Some(listener) = door {
          server::serve_door(listener, move || show_window(&handle));
        }
        // The window starts hidden (tauri.windows.conf.json, tauri.linux.conf.json) so that a
        // start at sign-in shows nothing but the tray icon.
        if background {
          let handle = app.handle().clone();
          std::thread::spawn(move || {
            if let Err(e) = start_box(&handle) {
              tray_says(&handle, &format!("Castle: the box did not start: {e}"));
            }
          });
          tray_says(app.handle(), "Castle: the box is running. Click to open.");
        } else {
          show_window(app.handle());
        }
      }
      #[cfg(not(desktop))]
      let _ = background;
      let watcher = app.handle().clone();
      std::thread::spawn(move || watch_box(watcher));
      // This computer reports its installs and changes to a box, when it was set up to (watch.rs).
      let reporter = app.handle().clone();
      std::thread::spawn(move || watch::keep_reporting(reporter));
      // The monitor opens again if it was open when Castle last closed.
      #[cfg(desktop)]
      if monitor_place(app.handle()).open {
        let _ = monitor_show(app.handle());
      }
      if cfg!(debug_assertions) {
        app.handle().plugin(
          tauri_plugin_log::Builder::default()
            .level(log::LevelFilter::Info)
            .build(),
        )?;
      }
      Ok(())
    })
    .build(tauri::generate_context!())
    .expect("error while building tauri application")
    .run(|app, event| {
      if let RunEvent::Exit = event {
        // The box this app started stops with it, and all it runs; a box it found running stays.
        #[cfg(desktop)]
        if let Some(tray) = app.tray_by_id(TRAY_ID) {
          let _ = tray.set_tooltip(Some("Castle: stopping the box"));
        }
        // The tunnel this app started goes with it; the box at home keeps running.
        stop_everything(app);
      }
    });
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_castle_pages_open_in_the_browser() {
    assert!(is_castle_page("https://c.dogs.red/link?code=BCDF-GHJK&provider=google"));
    assert!(is_castle_page("https://c.dogs.red/home/apps/money24"));
    assert!(is_castle_page("https://castle.dogs.red/demo/"));
    for bad in [
      "http://c.dogs.red/link",
      "https://c.dogs.red.evil.example/link",
      "https://c.dogs.red",
      "https://evil.example/https://c.dogs.red/",
      "https://c.dogs.red/link?code=a b",
      "https://c.dogs.red/link\" & calc",
      "https://c.dogs.red/
",
      "file:///C:/Windows/System32/calc.exe",
      "",
    ] {
      assert!(!is_castle_page(bad), "{bad}");
    }
    assert!(!is_castle_page(&format!("https://c.dogs.red/{}", "a".repeat(CASTLE_PAGE_MAX))));
  }

  #[test]
  fn other_sites_open_in_the_browser_only_over_https() {
    assert!(is_web_page("https://portal-txcollin.tylertech.cloud/PublicAccess/CaseDetail.aspx?CaseID=2638471"));
    for bad in ["http://example.com/", "https://", "file:///C:/Windows/System32/calc.exe", "https://a.example/x y", "https://a.example/\" & calc", "javascript:alert(1)", ""] {
      assert!(!is_web_page(bad), "{bad}");
    }
    assert!(!is_web_page(&format!("https://a.example/{}", "a".repeat(CASTLE_PAGE_MAX))));
  }
}

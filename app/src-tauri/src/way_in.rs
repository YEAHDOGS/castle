//! The backup way in (notes/self-host.md, "Backup way in"): when castle.dogs.red or Cloudflare is
//! down, the owner still reaches their castle over Tailscale, exactly as on the owner's own box:
//! the host is named `castle` on their tailnet and `tailscale serve` hands
//! https://castle.<tailnet>.ts.net to the box on 127.0.0.1 (tailnet.rs finds it from the phone or
//! laptop; castled's tailnet.rs signs the owner in with nothing typed).
//!
//! What the wizard's "Backup way in" step and Settings do, all with buttons:
//! - `way_in_state`: installed? signed in as whom? reachable as which name? served? A link the
//!   person must open (Tailscale's sign-in, or its one-time "allow HTTPS" page) while one waits.
//! - `way_in_install` (Windows): downloads Tailscale's official installer from pkgs.tailscale.com,
//!   checks Windows says it is signed by Tailscale Inc., and runs it through one permission
//!   prompt. Elsewhere it opens Tailscale's download page.
//! - `way_in_start`: signs in (`tailscale login`, the page opens in the browser), names the
//!   machine `castle`, keeps Tailscale on with nobody signed in to Windows (`--unattended`), and
//!   turns on `tailscale serve` to the box's port. Every step runs with no window.

use std::io::{BufRead, BufReader};
use std::path::PathBuf;
use std::process::{Command, Stdio};
use std::sync::Mutex;

use serde::Serialize;
use tauri::Manager;

const HOST_NAME: &str = "castle";
const LOGIN_SITE: &str = "https://login.tailscale.com/";

/// What is going on right now, kept between calls.
#[derive(Default)]
pub struct Job {
  inner: Mutex<JobState>,
}

#[derive(Default, Clone)]
struct JobState {
  busy: Option<&'static str>,
  open: Option<String>,
  error: Option<String>,
}

#[derive(Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct WayIn {
  pub installed: bool,
  /// Signed in and connected.
  pub on: bool,
  /// The Tailscale account (name@example.com).
  pub login: String,
  /// The full name on the tailnet: castle.<tailnet>.ts.net.
  pub name: String,
  /// The short name (castle, or castle-1 when the tailnet has one already).
  pub host: String,
  /// `tailscale serve` hands the box's port on.
  pub serving: bool,
  /// Keeps running with nobody signed in to Windows. None when it cannot be told.
  pub unattended: Option<bool>,
  /// installing | signing-in | serving, while one runs.
  pub busy: Option<&'static str>,
  /// A Tailscale page the person must open now.
  pub open: Option<String>,
  pub error: Option<String>,
}

/// Reads `tailscale status --json`: (on, login, full name, short name).
pub fn read_status(json: &serde_json::Value) -> (bool, String, String, String) {
  let on = json.get("BackendState").and_then(|v| v.as_str()) == Some("Running");
  let me = json.get("Self");
  let name = me.and_then(|s| s.get("DNSName")).and_then(|v| v.as_str()).unwrap_or("").trim_end_matches('.').to_string();
  let host = me.and_then(|s| s.get("HostName")).and_then(|v| v.as_str()).unwrap_or("").to_string();
  let user = me.and_then(|s| s.get("UserID")).map(|v| v.to_string()).unwrap_or_default();
  let login = json.get("User").and_then(|u| u.get(user.as_str())).and_then(|u| u.get("LoginName")).and_then(|v| v.as_str()).unwrap_or("").to_string();
  (on, login, name, host)
}

/// Whether `tailscale serve status --json` hands anything on to the box's `port`.
pub fn serves_port(json: &serde_json::Value, port: u16) -> bool {
  let want = [format!("127.0.0.1:{port}"), format!("localhost:{port}")];
  json.get("Web").and_then(|w| w.as_object()).is_some_and(|sites| {
    sites.values().any(|site| {
      site.get("Handlers").and_then(|h| h.as_object()).is_some_and(|handlers| {
        handlers.values().any(|h| h.get("Proxy").and_then(|p| p.as_str()).is_some_and(|p| want.iter().any(|w| p.ends_with(w.as_str()))))
      })
    })
  })
}

/// The first Tailscale page in what the command line printed.
pub fn page_in(text: &str) -> Option<String> {
  text.split_whitespace().find(|w| w.starts_with(LOGIN_SITE) && w.len() < 512 && w.bytes().all(|b| b.is_ascii_graphic())).map(|w| w.trim_end_matches(['.', ',']).to_string())
}

/// Windows says the installer is signed, by Tailscale: what `Get-AuthenticodeSignature` printed.
pub fn signed_by_tailscale(said: &str) -> bool {
  let mut lines = said.lines().map(str::trim);
  lines.next() == Some("Valid") && lines.next().is_some_and(|subject| subject.contains("O=Tailscale Inc."))
}

/// The installer for this computer.
pub fn installer_url() -> &'static str {
  if cfg!(target_arch = "aarch64") {
    "https://pkgs.tailscale.com/stable/tailscale-setup-latest-arm64.msi"
  } else {
    "https://pkgs.tailscale.com/stable/tailscale-setup-latest-amd64.msi"
  }
}

fn program() -> Option<PathBuf> {
  if cfg!(windows) {
    let base = std::env::var_os("ProgramFiles").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Program Files"));
    let exe = base.join("Tailscale").join("tailscale.exe");
    return exe.is_file().then_some(exe);
  }
  let paths = std::env::var_os("PATH")?;
  std::env::split_paths(&paths).map(|d| d.join("tailscale")).find(|p| p.is_file())
}

fn quiet(program: impl AsRef<std::ffi::OsStr>) -> Command {
  let mut cmd = Command::new(program);
  cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    cmd.creation_flags(crate::CREATE_NO_WINDOW);
  }
  cmd
}

fn json_of(args: &[&str]) -> Option<serde_json::Value> {
  let out = quiet(program()?).args(args).output().ok()?;
  serde_json::from_slice(&out.stdout).ok()
}

fn port(app: &tauri::AppHandle) -> u16 {
  crate::read_config(app).ok().and_then(|(_, c)| c.port).unwrap_or(crate::DEFAULT_PORT)
}

fn job(app: &tauri::AppHandle) -> JobState {
  app.state::<Job>().inner.lock().map(|j| j.clone()).unwrap_or_default()
}

fn set_job(app: &tauri::AppHandle, change: impl FnOnce(&mut JobState)) {
  if let Ok(mut j) = app.state::<Job>().inner.lock() {
    change(&mut j);
  }
}

pub fn read(app: &tauri::AppHandle) -> WayIn {
  let job = job(app);
  let mut state = WayIn { installed: program().is_some(), busy: job.busy, open: job.open, error: job.error, ..Default::default() };
  if !state.installed {
    return state;
  }
  if let Some(status) = json_of(&["status", "--json"]) {
    (state.on, state.login, state.name, state.host) = read_status(&status);
  }
  if state.on {
    state.serving = json_of(&["serve", "status", "--json"]).is_some_and(|s| serves_port(&s, port(app)));
    if cfg!(windows) {
      state.unattended = json_of(&["debug", "prefs"]).and_then(|p| p.get("ForceDaemon").and_then(|v| v.as_bool()));
    }
  }
  state
}

#[tauri::command(async)]
pub fn way_in_state(app: tauri::AppHandle) -> WayIn {
  read(&app)
}

/// Runs a tailscale command that may wait for the person (a sign-in, the HTTPS consent): the page
/// it prints is opened in the browser and kept for the window to show. Ok when it finished well.
fn run_waiting(app: &tauri::AppHandle, args: &[&str]) -> Result<(), String> {
  let exe = program().ok_or("Tailscale is not installed")?;
  let mut child = quiet(exe).args(args).spawn().map_err(|e| format!("Tailscale did not start: {e}"))?;
  let (tx, rx) = std::sync::mpsc::channel::<String>();
  for pipe in [child.stdout.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>), child.stderr.take().map(|p| Box::new(p) as Box<dyn std::io::Read + Send>)].into_iter().flatten() {
    let tx = tx.clone();
    std::thread::spawn(move || {
      for line in BufReader::new(pipe).lines().map_while(Result::ok) {
        let _ = tx.send(line);
      }
    });
  }
  drop(tx);
  let mut said = String::new();
  for line in rx {
    if let Some(page) = page_in(&line) {
      if job(app).open.as_deref() != Some(page.as_str()) {
        crate::open_in_browser(&page);
        set_job(app, |j| j.open = Some(page));
      }
    }
    said.push_str(&line);
    said.push('\n');
  }
  let status = child.wait().map_err(|e| e.to_string())?;
  set_job(app, |j| j.open = None);
  if status.success() {
    Ok(())
  } else {
    let last = said.lines().map(str::trim).filter(|l| !l.is_empty()).last().unwrap_or("it stopped").to_string();
    Err(format!("Tailscale said: {last}"))
  }
}

fn quiet_ok(args: &[&str]) -> bool {
  program().and_then(|exe| quiet(exe).args(args).output().ok()).is_some_and(|o| o.status.success())
}

/// Sign in (when needed), name it `castle`, keep it on with nobody signed in, serve the box.
fn start(app: &tauri::AppHandle) -> Result<(), String> {
  let now = read(app);
  let host = format!("--hostname={HOST_NAME}");
  // Switched off but still signed in: turned on again, no new sign-in needed.
  let stopped = json_of(&["status", "--json"]).and_then(|s| s.get("BackendState").and_then(|v| v.as_str()).map(str::to_string)).as_deref() == Some("Stopped");
  if !now.on && !(stopped && quiet_ok(&["up"])) {
    set_job(app, |j| j.busy = Some("signing-in"));
    let mut args = vec!["login", host.as_str()];
    if cfg!(windows) {
      args.push("--unattended");
    }
    run_waiting(app, &args)?;
  } else if now.host != HOST_NAME && !now.host.starts_with("castle-") {
    quiet_ok(&["set", &host]);
  }
  if cfg!(windows) && now.unattended != Some(true) {
    // Older Tailscale has no `set --unattended`: then the sign-in above already set it.
    quiet_ok(&["set", "--unattended=true"]);
  }
  set_job(app, |j| j.busy = Some("serving"));
  let target = format!("http://127.0.0.1:{}", port(app));
  run_waiting(app, &["serve", "--bg", &target])
}

#[tauri::command(async)]
pub fn way_in_start(app: tauri::AppHandle) -> WayIn {
  if job(&app).busy.is_none() {
    set_job(&app, |j| {
      j.busy = Some("signing-in");
      j.error = None;
    });
    let worker = app.clone();
    std::thread::spawn(move || {
      let result = start(&worker);
      set_job(&worker, |j| {
        j.busy = None;
        j.open = None;
        j.error = result.err();
      });
    });
  }
  read(&app)
}

#[cfg(windows)]
fn install(app: &tauri::AppHandle) -> Result<(), String> {
  let folder = std::env::temp_dir().join("castle-tailscale");
  std::fs::create_dir_all(&folder).map_err(|e| e.to_string())?;
  let file = folder.join("tailscale-setup.msi");
  let _ = std::fs::remove_file(&file);
  let system = |name: &str| std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32").join(name);
  let got = quiet(system("curl.exe")).args(["--fail", "--location", "--silent", "--show-error", "--proto", "=https", "--max-time", "900", "--output"]).arg(&file).arg(installer_url()).output().map_err(|e| e.to_string())?;
  if !got.status.success() {
    return Err("Tailscale could not be downloaded. Check the internet and try again.".into());
  }
  // Windows' own check of who signed it, before anything runs.
  let script = "$s = Get-AuthenticodeSignature -LiteralPath $args[0]; $s.Status.ToString(); $s.SignerCertificate.Subject";
  let checked = quiet(system(r"WindowsPowerShell\v1.0\powershell.exe")).args(["-NoProfile", "-NonInteractive", "-Command", script]).arg(&file).output().map_err(|e| e.to_string())?;
  if !signed_by_tailscale(&String::from_utf8_lossy(&checked.stdout)) {
    let _ = std::fs::remove_file(&file);
    return Err("The download is not signed by Tailscale. Nothing was installed.".into());
  }
  let params = format!("/i {} /passive /norestart", crate::host_service::quote_arg(&file.to_string_lossy()));
  let code = crate::host_service::run_as_admin(&system("msiexec.exe"), &params, std::time::Duration::from_secs(900))?;
  let _ = std::fs::remove_file(&file);
  // 3010: installed, a restart finishes it.
  if code != 0 && code != 3010 {
    return Err(format!("Tailscale's installer stopped (code {code})."));
  }
  let _ = app;
  Ok(())
}

#[tauri::command(async)]
pub fn way_in_install(app: tauri::AppHandle) -> WayIn {
  #[cfg(windows)]
  {
    if job(&app).busy.is_none() {
      set_job(&app, |j| {
        j.busy = Some("installing");
        j.error = None;
      });
      let worker = app.clone();
      std::thread::spawn(move || {
        let result = install(&worker);
        set_job(&worker, |j| {
          j.busy = None;
          j.error = result.err();
        });
      });
    }
  }
  #[cfg(not(windows))]
  crate::open_in_browser("https://tailscale.com/download");
  read(&app)
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn status_names_the_account_and_the_machine() {
    let status = serde_json::json!({
      "BackendState": "Running",
      "Self": { "DNSName": "castle.tail1234.ts.net.", "HostName": "castle", "UserID": 123 },
      "User": { "123": { "LoginName": "owner@example.com" } }
    });
    assert_eq!(read_status(&status), (true, "owner@example.com".into(), "castle.tail1234.ts.net".into(), "castle".into()));
    let (on, login, _, _) = read_status(&serde_json::json!({ "BackendState": "NeedsLogin" }));
    assert!(!on && login.is_empty());
  }

  #[test]
  fn serve_is_seen_only_for_the_box_port() {
    let serve = serde_json::json!({ "TCP": { "443": { "HTTPS": true } }, "Web": { "castle.tail1234.ts.net:443": { "Handlers": { "/": { "Proxy": "http://127.0.0.1:8787" } } } } });
    assert!(serves_port(&serve, 8787));
    assert!(!serves_port(&serve, 8790));
    assert!(!serves_port(&serde_json::json!({}), 8787));
  }

  #[test]
  fn the_page_to_open_is_found_in_what_tailscale_prints() {
    assert_eq!(page_in("\nTo authenticate, visit:\n\n\thttps://login.tailscale.com/a/1a2b3c4d\n").as_deref(), Some("https://login.tailscale.com/a/1a2b3c4d"));
    assert_eq!(page_in("Serve is not enabled on your tailnet. To enable, visit: https://login.tailscale.com/f/serve?node=n1.").as_deref(), Some("https://login.tailscale.com/f/serve?node=n1"));
    assert_eq!(page_in("visit https://evil.example/login.tailscale.com/"), None);
    assert_eq!(page_in("Success."), None);
  }

  #[test]
  fn only_tailscale_signed_installers_run() {
    assert!(signed_by_tailscale("Valid\r\nCN=Tailscale Inc., O=Tailscale Inc., L=Toronto, S=Ontario, C=CA\r\n"));
    assert!(!signed_by_tailscale("NotSigned\r\n\r\n"));
    assert!(!signed_by_tailscale("Valid\r\nCN=Someone, O=Someone Else\r\n"));
    assert!(installer_url().starts_with("https://pkgs.tailscale.com/stable/"));
  }
}

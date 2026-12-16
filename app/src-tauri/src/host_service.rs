//! The Castle service on a Windows host (castled winservice.rs, notes/self-host.md "Windows host").
//!
//! The app never runs the box itself once the service is there: it asks Windows whether the
//! service runs (`sc query`, no permission needed), starts it when it is stopped (`sc start`:
//! the service lets signed-in people start it, nothing more), and connects to it as before.
//! Installing and removing go through Windows' own permission prompt, once: the app's bundled
//! castled is run elevated (`castled service install|remove`), with no window, and says how it
//! went in a small report file.

use std::path::{Path, PathBuf};
use std::time::Duration;

pub const NAME: &str = "CastleBox";
const REPORT: &str = "service-report.txt";
const ELEVATED_WAIT: Duration = Duration::from_secs(300);

/// What `sc query` said of the service.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Service {
  /// Not on this computer (or not Windows).
  Missing,
  Running,
  Stopped,
  /// Starting or stopping.
  Changing,
}

/// The number in `sc query` output's STATE line.
pub fn sc_state(out: &str) -> Option<u32> {
  out
    .lines()
    .find(|l| l.trim_start().starts_with("STATE"))
    .and_then(|l| l.split_once(':'))
    .and_then(|(_, v)| v.split_whitespace().next())
    .and_then(|n| n.parse().ok())
}

pub fn service_from(installed: bool, out: &str) -> Service {
  if !installed {
    return Service::Missing;
  }
  match sc_state(out) {
    Some(4) => Service::Running,
    Some(1) => Service::Stopped,
    _ => Service::Changing,
  }
}

/// What hosting turned on or off does to the service, from how it is now.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub enum Change {
  /// It is already as asked (or on its way there).
  Nothing,
  /// Installed but stopped: started, which signed-in people may do with no permission prompt.
  Start,
  /// Through Windows' permission prompt.
  Install,
  Remove,
}

/// Hosting on with the service there but stopped starts it (Health's "Stopped" FIX): being
/// installed is not the same as running.
pub fn change(on: bool, now: Service) -> Change {
  match (on, now) {
    (true, Service::Missing) => Change::Install,
    (true, Service::Stopped) => Change::Start,
    (true, Service::Running | Service::Changing) => Change::Nothing,
    (false, Service::Missing) => Change::Nothing,
    (false, _) => Change::Remove,
  }
}

/// Whether `sc start` did what was asked: 0, or 1056 (Windows' "already running": something
/// else started it between the look and the start).
#[cfg_attr(not(windows), allow(dead_code))]
pub fn started(code: Option<i32>) -> bool {
  matches!(code, Some(0 | 1056))
}

/// One argument on a Windows command line, quoted the way programs read them back.
pub fn quote_arg(arg: &str) -> String {
  if !arg.is_empty() && !arg.contains([' ', '\t', '"']) {
    return arg.to_string();
  }
  let mut out = String::from("\"");
  let mut slashes = 0;
  for c in arg.chars() {
    match c {
      '\\' => slashes += 1,
      '"' => {
        out.push_str(&"\\".repeat(slashes * 2 + 1));
        out.push('"');
        slashes = 0;
      }
      _ => {
        out.push_str(&"\\".repeat(slashes));
        out.push(c);
        slashes = 0;
      }
    }
  }
  out.push_str(&"\\".repeat(slashes * 2));
  out.push('"');
  out
}

/// What the service is told: the vault, the port, the owner's profile folder, and the optional
/// folders, as `castled service install` takes them.
pub fn install_args(data: &Path, port: u16, profile: Option<&Path>, arcade: Option<&Path>, clonewars: Option<&Path>, report: &Path) -> Vec<String> {
  let mut args = vec!["service".to_string(), "install".into(), "--data".into(), data.display().to_string(), "--port".into(), port.to_string()];
  for (flag, dir) in [("--profile", profile), ("--arcade", arcade), ("--clonewars", clonewars)] {
    if let Some(dir) = dir {
      args.push(flag.into());
      args.push(dir.display().to_string());
    }
  }
  args.push("--report".into());
  args.push(report.display().to_string());
  args
}

#[cfg(windows)]
fn sc(args: &[&str]) -> Option<std::process::Output> {
  use std::os::windows::process::CommandExt;
  let exe = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows")).join("System32").join("sc.exe");
  std::process::Command::new(exe).args(args).stdin(std::process::Stdio::null()).creation_flags(crate::CREATE_NO_WINDOW).output().ok()
}

#[cfg(windows)]
pub fn state() -> Service {
  match sc(&["query", NAME]) {
    Some(out) => service_from(out.status.success(), &String::from_utf8_lossy(&out.stdout)),
    None => Service::Missing,
  }
}

#[cfg(not(windows))]
pub fn state() -> Service {
  Service::Missing
}

pub fn installed() -> bool {
  state() != Service::Missing
}

/// Starts the service when it is stopped. Signed-in people may (castled sets it so).
#[cfg(windows)]
pub fn start() -> Result<(), String> {
  if state() == Service::Stopped {
    let out = sc(&["start", NAME]).ok_or("Windows would not start Castle")?;
    if !started(out.status.code()) {
      return Err("Windows would not start the Castle service".into());
    }
  }
  Ok(())
}

#[cfg(not(windows))]
pub fn start() -> Result<(), String> {
  Err("The Castle service is for Windows".into())
}

/// Runs the bundled castled with `args` through Windows' permission prompt and waits for it.
/// The report file says why when it fails.
fn elevated(castled: &Path, args: &[String], report: &Path) -> Result<(), String> {
  let _ = std::fs::remove_file(report);
  let params = args.iter().map(|a| quote_arg(a)).collect::<Vec<_>>().join(" ");
  let code = run_as_admin(castled, &params, ELEVATED_WAIT)?;
  if code == 0 {
    return Ok(());
  }
  let said = std::fs::read_to_string(report).unwrap_or_default();
  let said = said.trim();
  Err(if said.is_empty() { format!("Castle could not set up the service (code {code}).") } else { format!("Castle could not set up the service: {said}") })
}

pub fn install(castled: &Path, config_dir: &Path, data: &Path, port: u16, profile: Option<&Path>, arcade: Option<&Path>, clonewars: Option<&Path>) -> Result<(), String> {
  let report = config_dir.join(REPORT);
  elevated(castled, &install_args(data, port, profile, arcade, clonewars, &report), &report)
}

pub fn remove(castled: &Path, config_dir: &Path) -> Result<(), String> {
  let report = config_dir.join(REPORT);
  elevated(castled, &["service".into(), "remove".into(), "--report".into(), report.display().to_string()], &report)
}

#[cfg(windows)]
mod shell {
  use std::ffi::c_void;

  /// SHELLEXECUTEINFOW (shellapi.h; natural alignment on 64-bit Windows).
  #[repr(C)]
  pub struct ShellExecuteInfo {
    pub size: u32,
    pub mask: u32,
    pub hwnd: isize,
    pub verb: *const u16,
    pub file: *const u16,
    pub parameters: *const u16,
    pub directory: *const u16,
    pub show: i32,
    pub inst_app: isize,
    pub id_list: *mut c_void,
    pub class: *const u16,
    pub hkey_class: isize,
    pub hot_key: u32,
    pub icon_or_monitor: isize,
    pub process: isize,
  }

  #[link(name = "shell32")]
  extern "system" {
    pub fn ShellExecuteExW(info: *mut ShellExecuteInfo) -> i32;
  }

  #[link(name = "kernel32")]
  extern "system" {
    pub fn WaitForSingleObject(handle: isize, ms: u32) -> u32;
    pub fn GetExitCodeProcess(handle: isize, code: *mut u32) -> i32;
    pub fn CloseHandle(handle: isize) -> i32;
  }
}

/// Runs `file` as administrator (Windows asks the person first), hidden, and waits for it.
/// Its exit code; an error when the person said no or it did not finish in `wait`.
#[cfg(windows)]
pub fn run_as_admin(file: &Path, params: &str, wait: Duration) -> Result<u32, String> {
  use std::os::windows::ffi::OsStrExt;
  let wide = |s: &std::ffi::OsStr| s.encode_wide().chain(std::iter::once(0)).collect::<Vec<u16>>();
  let verb = wide("runas".as_ref());
  let file_w = wide(file.as_os_str());
  let params_w = wide(params.as_ref());
  const SEE_MASK_NOCLOSEPROCESS: u32 = 0x40;
  const SEE_MASK_NOASYNC: u32 = 0x100;
  const SEE_MASK_FLAG_NO_UI: u32 = 0x400;
  const SW_HIDE: i32 = 0;
  let mut info = shell::ShellExecuteInfo {
    size: std::mem::size_of::<shell::ShellExecuteInfo>() as u32,
    mask: SEE_MASK_NOCLOSEPROCESS | SEE_MASK_NOASYNC | SEE_MASK_FLAG_NO_UI,
    hwnd: 0,
    verb: verb.as_ptr(),
    file: file_w.as_ptr(),
    parameters: params_w.as_ptr(),
    directory: std::ptr::null(),
    show: SW_HIDE,
    inst_app: 0,
    id_list: std::ptr::null_mut(),
    class: std::ptr::null(),
    hkey_class: 0,
    hot_key: 0,
    icon_or_monitor: 0,
    process: 0,
  };
  if unsafe { shell::ShellExecuteExW(&mut info) } == 0 {
    let err = std::io::Error::last_os_error();
    return Err(if err.raw_os_error() == Some(1223) { "Windows asked for permission, and it was not given.".into() } else { format!("Windows would not run it: {err}") });
  }
  if info.process == 0 {
    return Err("Windows did not say how it went.".into());
  }
  let waited = unsafe { shell::WaitForSingleObject(info.process, wait.as_millis().min(u32::MAX as u128) as u32) };
  let mut code = 1u32;
  let got = unsafe { shell::GetExitCodeProcess(info.process, &mut code) };
  unsafe { shell::CloseHandle(info.process) };
  if waited != 0 || got == 0 {
    return Err("It took too long. Open Castle again.".into());
  }
  Ok(code)
}

#[cfg(not(windows))]
pub fn run_as_admin(_file: &Path, _params: &str, _wait: Duration) -> Result<u32, String> {
  Err("Only Windows asks this way.".into())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn the_service_state_is_read() {
    assert_eq!(service_from(false, ""), Service::Missing);
    assert_eq!(service_from(true, "        STATE              : 4  RUNNING \r\n"), Service::Running);
    assert_eq!(service_from(true, "        STATE              : 1  STOPPED \r\n"), Service::Stopped);
    assert_eq!(service_from(true, "        STATE              : 2  START_PENDING \r\n"), Service::Changing);
  }

  #[test]
  fn hosting_on_starts_a_service_that_is_there_but_stopped() {
    // Health says "Stopped" and its FIX turns hosting on: the service is started, not left.
    assert_eq!(change(true, Service::Stopped), Change::Start);
    assert_eq!(change(true, Service::Missing), Change::Install);
    assert_eq!(change(true, Service::Running), Change::Nothing);
    assert_eq!(change(true, Service::Changing), Change::Nothing, "already starting");
    // Off removes it however it is; nothing to remove is nothing to ask Windows for.
    for now in [Service::Running, Service::Stopped, Service::Changing] {
      assert_eq!(change(false, now), Change::Remove);
    }
    assert_eq!(change(false, Service::Missing), Change::Nothing);
    assert!(started(Some(0)) && started(Some(1056)), "already running is started");
    assert!(!started(Some(5)) && !started(Some(1058)) && !started(None), "refused, turned off, or ended some other way");
  }

  #[test]
  fn arguments_survive_the_command_line() {
    assert_eq!(quote_arg("install"), "install");
    assert_eq!(quote_arg(r"C:\Users\Sam Smith\Castle"), r#""C:\Users\Sam Smith\Castle""#);
    assert_eq!(quote_arg(r"D:\"), r"D:\");
    assert_eq!(quote_arg(r"D:\My Drive\"), r#""D:\My Drive\\""#, "a last backslash is doubled before the closing quote");
    assert_eq!(quote_arg(r#"a"b"#), r#""a\"b""#);
    assert_eq!(quote_arg(""), r#""""#);
  }

  #[test]
  fn install_names_everything_the_service_needs() {
    let args = install_args(Path::new("D:/Castle"), 8787, Some(Path::new("C:/Users/o")), None, Some(Path::new("C:/cw")), Path::new("C:/r.txt"));
    assert_eq!(&args[..6], ["service", "install", "--data", "D:/Castle", "--port", "8787"]);
    assert!(args.windows(2).any(|w| w[0] == "--profile" && w[1] == "C:/Users/o"));
    assert!(args.windows(2).any(|w| w[0] == "--clonewars"));
    assert!(!args.contains(&"--arcade".to_string()));
    assert_eq!(args[args.len() - 2], "--report");
  }

  #[cfg(all(windows, target_pointer_width = "64"))]
  #[test]
  fn shell_execute_info_has_windows_size() {
    assert_eq!(std::mem::size_of::<shell::ShellExecuteInfo>(), 112);
  }
}

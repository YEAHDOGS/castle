//! The Windows app updates itself from a windows-N GitHub release (app/src/lib/release.js
//! picks it). `install_update` downloads the installer into a temp folder with Windows' own
//! curl.exe, checks its SHA-256 against the digest GitHub gave for the upload (Windows' own
//! certutil), stops the box and the tunnel this app runs, starts the installer in its passive
//! mode with /UPDATE and /R (it shows a progress bar, replaces the app and castled next to it,
//! then opens Castle again), and quits. The page hears how far it is as `castle-update`
//! events: { state: downloading | checking | restarting | failed, got, total, why }.
//!
//! No updater library and no signing key: the trust is GitHub's HTTPS, an address that must be
//! this repo's windows-N release, and the digest. Nothing runs that does not match it.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Serialize;
use tauri::Emitter;

const REPO_DOWNLOADS: &str = "https://github.com/YEAHDOGS/castle/releases/download/";
const FILE: &str = "castle-windows-latest.exe";

#[derive(Clone, Serialize)]
struct Said {
  state: &'static str,
  got: u64,
  total: u64,
  why: String,
}

fn say(app: &tauri::AppHandle, state: &'static str, got: u64, total: u64, why: &str) {
  let _ = app.emit("castle-update", Said { state, got, total, why: why.to_string() });
}

/// Only this repo's windows-N release file is ever fetched.
pub fn allowed(url: &str) -> bool {
  let Some(rest) = url.strip_prefix(REPO_DOWNLOADS) else { return false };
  let Some((tag, file)) = rest.split_once('/') else { return false };
  let Some(n) = tag.strip_prefix("windows-") else { return false };
  file == FILE && !n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit())
}

/// A SHA-256 written as 64 hex characters, lower case.
pub fn sha256_hex(text: &str) -> Option<String> {
  let t = text.trim().to_ascii_lowercase();
  (t.len() == 64 && t.bytes().all(|b| b.is_ascii_hexdigit())).then_some(t)
}

/// The hash in what `certutil -hashfile <file> SHA256` prints: the line after the first,
/// written in pairs separated by spaces on older Windows.
pub fn certutil_hash(out: &str) -> Option<String> {
  out.lines().filter_map(|l| sha256_hex(&l.replace(' ', ""))).next()
}

fn hidden(program: &str) -> Command {
  let mut command = Command::new(program);
  command.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
  #[cfg(windows)]
  {
    use std::os::windows::process::CommandExt;
    command.creation_flags(super::CREATE_NO_WINDOW);
  }
  command
}

fn system_tool(name: &str) -> PathBuf {
  let root = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
  root.join("System32").join(name)
}

fn download(app: &tauri::AppHandle, url: &str, to: &Path, total: u64) -> Result<(), String> {
  let _ = std::fs::remove_file(to);
  let mut child = hidden(&system_tool("curl.exe").to_string_lossy())
    .args(["--fail", "--location", "--silent", "--show-error", "--proto", "=https", "--max-time", "1800", "--output"])
    .arg(to)
    .arg(url)
    .spawn()
    .map_err(|e| format!("Could not start the download: {e}"))?;
  loop {
    match child.try_wait() {
      Ok(Some(status)) => {
        let out = child.wait_with_output().map(|o| String::from_utf8_lossy(&o.stderr).trim().to_string()).unwrap_or_default();
        if !status.success() {
          return Err(if out.is_empty() { "The download stopped.".to_string() } else { format!("The download stopped: {out}") });
        }
        return Ok(());
      }
      Ok(None) => {
        let got = std::fs::metadata(to).map(|m| m.len()).unwrap_or(0);
        say(app, "downloading", got, total, "");
        std::thread::sleep(Duration::from_millis(400));
      }
      Err(e) => return Err(format!("The download stopped: {e}")),
    }
  }
}

fn file_sha256(file: &Path) -> Result<String, String> {
  let out = hidden(&system_tool("certutil.exe").to_string_lossy())
    .arg("-hashfile")
    .arg(file)
    .arg("SHA256")
    .output()
    .map_err(|e| format!("Could not check the download: {e}"))?;
  certutil_hash(&String::from_utf8_lossy(&out.stdout)).ok_or_else(|| "Could not check the download.".to_string())
}

fn fetch_and_check(app: &tauri::AppHandle, url: &str, size: u64, sha256: &str) -> Result<PathBuf, String> {
  let folder = std::env::temp_dir().join("castle-update");
  std::fs::create_dir_all(&folder).map_err(|e| format!("No room for the download: {e}"))?;
  let file = folder.join("castle-setup.exe");
  download(app, url, &file, size)?;
  let got = std::fs::metadata(&file).map(|m| m.len()).unwrap_or(0);
  if got != size {
    let _ = std::fs::remove_file(&file);
    return Err(format!("The download is {got} bytes, GitHub said {size}. Nothing was installed."));
  }
  say(app, "checking", got, size, "");
  if file_sha256(&file)? != sha256 {
    let _ = std::fs::remove_file(&file);
    return Err("The download does not match what GitHub published. Nothing was installed.".to_string());
  }
  Ok(file)
}

/// Downloads, checks and installs a newer Windows build, then quits; the installer opens Castle
/// again. Returns an error (and changes nothing) when any step before the installer fails.
#[tauri::command]
pub async fn install_update(app: tauri::AppHandle, url: String, size: u64, sha256: String) -> Result<(), String> {
  if !cfg!(windows) {
    return Err("Only the Windows app installs its updates this way.".to_string());
  }
  if !allowed(&url) {
    return Err("That is not a Castle Windows release.".to_string());
  }
  let sha256 = sha256_hex(&sha256).ok_or("The release has no SHA-256 to check the download against.")?;
  if size == 0 {
    return Err("The release does not say how big the installer is.".to_string());
  }
  let worker = app.clone();
  let file = tauri::async_runtime::spawn_blocking(move || fetch_and_check(&worker, &url, size, &sha256))
    .await
    .map_err(|e| e.to_string())?
    .inspect_err(|why| say(&app, "failed", 0, 0, why))?;
  say(&app, "restarting", size, size, "");
  // Stop what this app runs first, so the installer can replace castled and the tunnel.
  let stopper = app.clone();
  let _ = tauri::async_runtime::spawn_blocking(move || super::stop_everything(&stopper)).await;
  let started = hidden(&file.to_string_lossy())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .args(["/P", "/R", "/UPDATE"])
    .spawn();
  if let Err(e) = started {
    let why = format!("The installer did not start: {e}. Castle's box was stopped; open Castle again.");
    say(&app, "failed", 0, 0, &why);
    return Err(why);
  }
  app.exit(0);
  Ok(())
}

/// The browser way, for when the install inside the app fails: opens the release file's page.
#[tauri::command]
pub fn open_update_page(url: String) -> Result<(), String> {
  if !allowed(&url) {
    return Err("That is not a Castle Windows release.".to_string());
  }
  let page = url.trim_end_matches(&format!("/{FILE}")).replace("/releases/download/", "/releases/tag/");
  super::open_in_browser(&page);
  Ok(())
}

#[cfg(test)]
mod tests {
  use super::*;

  #[test]
  fn only_this_repos_windows_release_file() {
    assert!(allowed("https://github.com/YEAHDOGS/castle/releases/download/windows-12/castle-windows-latest.exe"));
    for bad in [
      "http://github.com/YEAHDOGS/castle/releases/download/windows-12/castle-windows-latest.exe",
      "https://github.com/YEAHDOGS/castle/releases/download/android-12/castle-windows-latest.exe",
      "https://github.com/YEAHDOGS/castle/releases/download/windows-12/castle-android-latest.apk",
      "https://github.com/YEAHDOGS/castle/releases/download/windows-/castle-windows-latest.exe",
      "https://github.com/YEAHDOGS/castle/releases/download/windows-1x/castle-windows-latest.exe",
      "https://github.com/YEAHDOGS/castle/releases/download/windows-12/../castle-windows-latest.exe",
      "https://github.com/someone/castle/releases/download/windows-12/castle-windows-latest.exe",
      "https://github.com/YEAHDOGS/castle/releases/download/windows-12/castle-windows-latest.exe?x=1",
    ] {
      assert!(!allowed(bad), "{bad}");
    }
  }

  #[test]
  fn reads_certutil_in_both_layouts() {
    let hex = "ab".repeat(32);
    let new = format!("SHA256 hash of C:\\t\\castle-setup.exe:\r\n{hex}\r\nCertUtil: -hashfile command completed successfully.\r\n");
    assert_eq!(certutil_hash(&new).as_deref(), Some(hex.as_str()));
    let spaced = hex.as_bytes().chunks(2).map(|c| std::str::from_utf8(c).unwrap()).collect::<Vec<_>>().join(" ").to_uppercase();
    let old = format!("SHA256 hash of file C:\\t\\castle-setup.exe:\r\n{spaced}\r\nCertUtil: -hashfile command completed successfully.\r\n");
    assert_eq!(certutil_hash(&old).as_deref(), Some(hex.as_str()));
    assert_eq!(certutil_hash("CertUtil: -hashfile command FAILED: 0x80070002"), None);
    assert_eq!(sha256_hex("abc"), None);
  }
}

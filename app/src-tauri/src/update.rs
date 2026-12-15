//! The Windows app updates itself from a windows-N GitHub release (app/src/lib/release.js
//! picks it). `install_update` downloads the installer into a temp folder with Windows' own
//! curl.exe, checks its SHA-256 against the digest GitHub gave for the upload (Windows' own
//! certutil), stops the box and the tunnel this app runs, starts the installer in its passive
//! mode with /UPDATE and /R (it shows a progress bar, replaces the app and castled next to it,
//! then opens Castle again), and quits. The page hears how far it is as `castle-update`
//! events: { state: downloading | checking | restarting | failed, got, total, why }.
//!
//! No updater library. For a computer that only uses Castle the trust is GitHub's HTTPS, an
//! address that must be this repo's windows-N release, and the digest. A computer that hosts a
//! castle (the Castle service is installed) also needs the release's SHA256SUMS signed by the
//! Castle releases key built into this app (castled/src/release-key.pub, Ed25519 checked with
//! ring), listing this installer with that very hash, and the release must be one the owner
//! promoted (a full release: GitHub's releases/tags/<tag> says not a draft, not a pre-release),
//! asked here as well as by the page (release.js). Nothing runs that does not match.

use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::time::Duration;

use serde::Serialize;
use tauri::Emitter;

const REPO_DOWNLOADS: &str = "https://github.com/YEAHDOGS/castle/releases/download/";
const FILE: &str = "castle-windows-latest.exe";
const SUMS: &str = "SHA256SUMS";
const SIG: &str = "SHA256SUMS.sig";
const RELEASE_KEY: &str = include_str!("../../../castled/src/release-key.pub");
const RELEASE_API: &str = "https://api.github.com/repos/YEAHDOGS/castle/releases/tags/";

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
  release_file(url).is_some_and(|(_, file)| file == FILE)
}

/// (tag, file) of an address of this repo's windows-N release.
fn release_file(url: &str) -> Option<(&str, &str)> {
  let rest = url.strip_prefix(REPO_DOWNLOADS)?;
  let (tag, file) = rest.split_once('/')?;
  let n = tag.strip_prefix("windows-")?;
  (!n.is_empty() && n.len() <= 9 && n.bytes().all(|b| b.is_ascii_digit()) && [FILE, SUMS, SIG].contains(&file)).then_some((tag, file))
}

/// The SHA256SUMS and its signature of the same release as `installer`.
pub fn same_release(installer: &str, sums: &str, sig: &str) -> bool {
  matches!((release_file(installer), release_file(sums), release_file(sig)), (Some((a, FILE)), Some((b, SUMS)), Some((c, SIG))) if a == b && b == c)
}

fn hex(text: &str) -> Option<Vec<u8>> {
  let t = text.trim();
  if t.len() % 2 != 0 || !t.bytes().all(|b| b.is_ascii_hexdigit()) {
    return None;
  }
  (0..t.len()).step_by(2).map(|i| u8::from_str_radix(&t[i..i + 2], 16).ok()).collect()
}

/// The Castle releases key built into this app: 64 hex characters; lines starting with # are notes.
fn release_key(text: &str) -> Option<Vec<u8>> {
  hex(text.lines().map(str::trim).find(|l| !l.is_empty() && !l.starts_with('#'))?).filter(|k| k.len() == 32)
}

/// Whether `sums` is signed by `key` (`signature`: 64 bytes, or 128 hex characters) and lists
/// `file` with `sha256`.
/// Signed, listing `file` with `sha256`, and naming `tag` as its release on its one
/// `tag: <kind>-<N>` line (castled/src/release.rs `sums_tag`): an old signed build published
/// again under a newer tag is refused.
pub fn signed_for(key: &[u8], sums: &[u8], signature: &[u8], file: &str, sha256: &str, tag: &str) -> bool {
  let sig = if signature.len() == 64 { Some(signature.to_vec()) } else { std::str::from_utf8(signature).ok().and_then(hex) };
  let Some(sig) = sig.filter(|s| s.len() == 64) else { return false };
  if ring::signature::UnparsedPublicKey::new(&ring::signature::ED25519, key).verify(sums, &sig).is_err() {
    return false;
  }
  let text = String::from_utf8_lossy(sums);
  let tags: Vec<&str> = text.lines().filter_map(|l| l.trim().strip_prefix("tag:")).map(str::trim).collect();
  if tags != [tag] {
    return false;
  }
  text.lines().any(|line| {
    line.trim().split_once(char::is_whitespace).is_some_and(|(hash, name)| hash.eq_ignore_ascii_case(sha256) && name.trim_start().trim_start_matches('*') == file)
  })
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
pub async fn install_update(app: tauri::AppHandle, url: String, size: u64, sha256: String, sums: Option<String>, sig: Option<String>) -> Result<(), String> {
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
  // A computer that hosts a castle installs only builds signed by Castle releases.
  let hosting = tauri::async_runtime::spawn_blocking(super::host_service::installed).await.unwrap_or(true);
  let signed = match (sums, sig) {
    (Some(sums), Some(sig)) if same_release(&url, &sums, &sig) => Some((sums, sig)),
    _ => None,
  };
  if hosting && signed.is_none() {
    return Err("This computer hosts a castle: it installs only builds signed by Castle releases, and this one is not.".to_string());
  }
  if let Some((sums_url, sig_url)) = signed {
    let checking = sha256.clone();
    let worker = app.clone();
    tauri::async_runtime::spawn_blocking(move || check_signature(&worker, &sums_url, &sig_url, &checking, hosting))
      .await
      .map_err(|e| e.to_string())?
      .inspect_err(|why| say(&app, "failed", 0, 0, why))?;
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

/// Fetches the release's SHA256SUMS and its signature and checks both against the key built in.
/// A computer that only uses Castle and has no key yet goes on with the digest alone.
fn check_signature(app: &tauri::AppHandle, sums_url: &str, sig_url: &str, sha256: &str, hosting: bool) -> Result<(), String> {
  let Some(key) = release_key(RELEASE_KEY) else {
    return if hosting { Err("This Castle has no release key, so a castle here installs no updates.".to_string()) } else { Ok(()) };
  };
  let folder = std::env::temp_dir().join("castle-update");
  std::fs::create_dir_all(&folder).map_err(|e| format!("No room for the download: {e}"))?;
  let (sums_file, sig_file) = (folder.join(SUMS), folder.join(SIG));
  download(app, sums_url, &sums_file, 0)?;
  download(app, sig_url, &sig_file, 0)?;
  let (sums, sig) = (std::fs::read(&sums_file).unwrap_or_default(), std::fs::read(&sig_file).unwrap_or_default());
  let tag = release_file(sums_url).map(|(tag, _)| tag).unwrap_or_default();
  if !signed_for(&key, &sums, &sig, FILE, sha256, tag) {
    return Err("This build is not signed by Castle releases. Nothing was installed.".to_string());
  }
  if hosting && !full_release(tag) {
    return Err("This computer hosts a castle: it installs only builds the owner promoted, and this one is not. Nothing was installed.".to_string());
  }
  Ok(())
}

/// Whether GitHub says `tag` is a full release (the owner promoted it), asked now.
fn full_release(tag: &str) -> bool {
  let out = hidden(&system_tool("curl.exe").to_string_lossy())
    .args(["--fail", "--silent", "--show-error", "--proto", "=https", "--max-time", "60", "--header", "Accept: application/vnd.github+json"])
    .arg(format!("{RELEASE_API}{tag}"))
    .output();
  out.is_ok_and(|o| o.status.success() && promoted(&String::from_utf8_lossy(&o.stdout), tag))
}

/// Whether GitHub's answer for releases/tags/`tag` is that very release, promoted: not a draft,
/// not a pre-release. Anything else, or an answer that is not that, is no.
pub fn promoted(answer: &str, tag: &str) -> bool {
  let Ok(release) = serde_json::from_str::<serde_json::Value>(answer) else { return false };
  let no = |field: &str| release.get(field).and_then(|v| v.as_bool()) == Some(false);
  !tag.is_empty() && release.get("tag_name").and_then(|v| v.as_str()) == Some(tag) && no("draft") && no("prerelease")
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
  fn a_host_installs_only_a_promoted_release() {
    assert!(promoted(r#"{"tag_name":"windows-12","draft":false,"prerelease":false}"#, "windows-12"));
    assert!(!promoted(r#"{"tag_name":"windows-12","draft":false,"prerelease":true}"#, "windows-12"), "a pre-release");
    assert!(!promoted(r#"{"tag_name":"windows-12","draft":true,"prerelease":false}"#, "windows-12"), "a draft");
    assert!(!promoted(r#"{"tag_name":"windows-11","draft":false,"prerelease":false}"#, "windows-12"), "another release");
    assert!(!promoted(r#"{"tag_name":"windows-12","draft":false}"#, "windows-12"), "no prerelease field");
    assert!(!promoted(r#"{"tag_name":"windows-12","draft":false,"prerelease":"false"}"#, "windows-12"));
    assert!(!promoted(r#"{"message":"Not Found"}"#, "windows-12"));
    assert!(!promoted("", "windows-12"));
    assert!(!promoted(r#"{"tag_name":"","draft":false,"prerelease":false}"#, ""));
  }

  #[test]
  fn sums_and_signature_must_be_the_same_releases() {
    let base = "https://github.com/YEAHDOGS/castle/releases/download/";
    let (exe, sums, sig) = (format!("{base}windows-12/{FILE}"), format!("{base}windows-12/{SUMS}"), format!("{base}windows-12/{SIG}"));
    assert!(same_release(&exe, &sums, &sig));
    assert!(!same_release(&exe, &format!("{base}windows-11/{SUMS}"), &sig), "another build's list");
    assert!(!same_release(&exe, &sig, &sums));
    assert!(!allowed(&sums), "only the installer is installed");
  }

  #[test]
  fn only_the_release_key_signs_an_installer() {
    use ring::signature::{Ed25519KeyPair, KeyPair};
    let keys = Ed25519KeyPair::from_seed_unchecked(&[3u8; 32]).unwrap();
    let hash = "ab".repeat(32);
    let sums = format!("{hash}  {FILE}\n{}  castled-windows.exe\ntag: windows-12\n", "cd".repeat(32));
    let sig = keys.sign(sums.as_bytes());
    let key = keys.public_key().as_ref().to_vec();
    assert!(signed_for(&key, sums.as_bytes(), sig.as_ref(), FILE, &hash, "windows-12"));
    assert!(!signed_for(&key, sums.as_bytes(), sig.as_ref(), FILE, &hash, "windows-40"), "an old build under a newer tag");
    assert!(!signed_for(&key, sums.as_bytes(), sig.as_ref(), FILE, &"ef".repeat(32), "windows-12"), "another installer");
    assert!(!signed_for(&key, b"something else", sig.as_ref(), FILE, &hash, "windows-12"));
    let other = Ed25519KeyPair::from_seed_unchecked(&[4u8; 32]).unwrap();
    assert!(!signed_for(&key, sums.as_bytes(), other.sign(sums.as_bytes()).as_ref(), FILE, &hash, "windows-12"));
    let untagged = format!("{hash}  {FILE}\n");
    assert!(!signed_for(&key, untagged.as_bytes(), keys.sign(untagged.as_bytes()).as_ref(), FILE, &hash, "windows-12"), "names no release");
    assert_eq!(release_key(&format!("# note\n{}\n", "0a".repeat(32))).map(|k| k.len()), Some(32));
    assert_eq!(release_key("# none yet\n"), None);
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

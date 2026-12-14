//! What the Windows service may run. As the `CastleBox` service (winservice.rs) the box is
//! LocalSystem: a program or script it starts from a folder an ordinary person can change is a
//! way for anything running as that person to run as SYSTEM. So, as the service:
//! - folders are never found by looking around (beside or above the daemon, the drive root,
//!   the profile): only what `service.json` names (an administrator wrote it, and it lives
//!   beside castled in Program Files);
//! - a named folder or program is used only when nobody but administrators, SYSTEM and
//!   Windows' own services can change it, its contents, or the folders above it.
//!
//! Elsewhere (the desktop app, a box on Linux) the box runs as the person, and none of this
//! applies.

use std::collections::HashMap;
use std::path::{Path, PathBuf};
use std::sync::Mutex;
use std::time::{Duration, Instant};

/// Whether this castled is the Windows service's child.
pub fn as_service() -> bool {
    cfg!(windows) && std::env::var_os(crate::winservice::CHILD_ENV).is_some()
}

/// The folders to look in: `named` (from the environment, which the service sets from
/// service.json) first, then `around` (found by looking around) unless this is the service.
pub fn places(named: Option<PathBuf>, around: impl FnOnce() -> Vec<PathBuf>, service: bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = named.into_iter().collect();
    if !service {
        found.extend(around());
    }
    found
}

const CHECKED_FOR: Duration = Duration::from_secs(600);
static CHECKED: Mutex<Option<HashMap<PathBuf, Instant>>> = Mutex::new(None);

/// As the service: Ok only when `path` (a folder and everything in it, or one file) and the
/// folders above it can be changed by administrators, SYSTEM and Windows' services alone.
/// Not the service: always Ok.
pub fn runnable(path: &Path) -> Result<(), String> {
    if !as_service() {
        return Ok(());
    }
    {
        let held = CHECKED.lock().unwrap_or_else(|e| e.into_inner());
        if held.as_ref().and_then(|m| m.get(path)).is_some_and(|at| at.elapsed() < CHECKED_FOR) {
            return Ok(());
        }
    }
    admin_only(path)?;
    CHECKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), Instant::now());
    Ok(())
}

/// The check itself, with Windows PowerShell's Get-Acl (by SID, so it reads the same in every
/// language). Answers the first thing someone else could change.
#[cfg(windows)]
pub fn admin_only(path: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    // Rights that change what runs: on the thing itself, any write; on a folder above it,
    // only what removes or renames what is inside (making new things beside it does not).
    // SYSTEM, Administrators, CREATOR OWNER (it lands as the creator's own SID), and service
    // SIDs (TrustedInstaller) are the only ones that may hold them.
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$target = $env:CASTLE_CHECK_PATH
$own = 0x2 -bor 0x4 -bor 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000 -bor 0x40000000
$above = 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000
function Trusted($sid) { $sid -eq 'S-1-5-18' -or $sid -eq 'S-1-5-32-544' -or $sid -eq 'S-1-3-0' -or $sid.StartsWith('S-1-5-80-') }
function Check($item, $mask) {
  $acl = Get-Acl -LiteralPath $item
  $owner = $acl.GetOwner([System.Security.Principal.SecurityIdentifier]).Value
  if (-not (Trusted $owner)) { return "$item belongs to $owner" }
  foreach ($r in $acl.GetAccessRules($true, $true, [System.Security.Principal.SecurityIdentifier])) {
    if ($r.AccessControlType -ne 'Allow') { continue }
    if (($r.PropagationFlags -band [System.Security.AccessControl.PropagationFlags]::InheritOnly) -ne 0) { continue }
    if ((([int64]$r.FileSystemRights) -band $mask) -eq 0) { continue }
    if (-not (Trusted $r.IdentityReference.Value)) { return "$item can be changed by $($r.IdentityReference.Value)" }
  }
  return $null
}
try {
  $item = Get-Item -LiteralPath $target -Force
  $why = Check $item.FullName $own
  if (-not $why -and $item.PSIsContainer) {
    foreach ($inside in Get-ChildItem -LiteralPath $item.FullName -Recurse -Force | Where-Object { $_.FullName -notmatch '\\\.git(\\|$)' }) {
      $why = Check $inside.FullName $own
      if ($why) { break }
    }
  }
  $up = [System.IO.Path]::GetDirectoryName($item.FullName)
  while (-not $why -and $up) {
    $why = Check $up $above
    $up = [System.IO.Path]::GetDirectoryName($up)
  }
  if ($why) { Write-Output "no: $why" } else { Write-Output 'ok' }
} catch { Write-Output "no: $($_.Exception.Message)" }
"#;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let ps = system.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let out = std::process::Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
        .env("CASTLE_CHECK_PATH", path)
        .stdin(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW)
        .output()
        .map_err(|e| format!("Castle could not check who can change {}: {e}", path.display()))?;
    let said = String::from_utf8_lossy(&out.stdout);
    let said = said.trim();
    if said == "ok" {
        Ok(())
    } else {
        Err(format!(
            "The Castle service runs programs only from folders only administrators can change. {}",
            said.strip_prefix("no: ").unwrap_or("Castle could not check this folder.")
        ))
    }
}

#[cfg(not(windows))]
pub fn admin_only(_path: &Path) -> Result<(), String> {
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_service_never_looks_around() {
        let around = || vec![PathBuf::from("/x/app/phoenix"), PathBuf::from("/phoenix")];
        assert_eq!(places(Some(PathBuf::from("/named")), around, true), vec![PathBuf::from("/named")]);
        assert!(places(None, around, true).is_empty());
        assert_eq!(places(Some(PathBuf::from("/named")), around, false).len(), 3);
    }

    #[cfg(windows)]
    #[test]
    fn a_folder_the_person_can_change_is_refused() {
        // The temp folder is the person's own: anything running as them could swap a script.
        let dir = std::env::temp_dir().join(format!("castle-svc-{}", crate::random_hex(4)));
        std::fs::create_dir_all(dir.join("scripts")).unwrap();
        std::fs::write(dir.join("scripts").join("x.ps1"), "1").unwrap();
        let why = admin_only(&dir).unwrap_err();
        assert!(why.contains("can be changed by") || why.contains("belongs to"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
        // Windows' own folder, which only administrators and TrustedInstaller change.
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap();
        admin_only(&system.join("System32").join("drivers").join("etc")).unwrap();
    }
}

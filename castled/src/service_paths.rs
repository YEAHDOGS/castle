//! What the Windows service may run. As the `CastleBox` service (winservice.rs) the box is
//! LocalSystem: a program or script it starts from a folder an ordinary person can change is a
//! way for anything running as that person to run as SYSTEM. So, as the service:
//! - folders are never found by looking around (beside or above the daemon, the drive root,
//!   the profile): only what `service.json` names (an administrator wrote it, and it lives
//!   beside castled in Program Files);
//! - a named folder or program is used only when nobody but administrators, SYSTEM and
//!   Windows' own services can change it, its contents, or the folders above it;
//! - every program the box starts goes through `command`: found once by a whole path (where it
//!   installs itself, or `tools` in service.json), never by name on the PATH, and started with
//!   none of the owner's settings (env_clear and a short list; git without any config or hooks,
//!   docker with a config folder of the service's own);
//! - the box's PATH holds only folders that passed the same check (the supervisor cleans it,
//!   and Health names what it left out), and the owner's profile folder reaches the box only as
//!   CASTLE_OWNER_PROFILE, which no program it starts is handed.
//!
//! - what runs scripts, phones or emulators is off altogether in this process: each turned up
//!   another way for a person to plant something SYSTEM runs. Phoenix, the Arcade and a
//!   deployment's adb and fastboot are refused (`off_as_service`, `NOT_HOSTED`). The Automation
//!   Stable and the docked phones run as the signed-in person instead, in a process of theirs
//!   that this one only talks to (stable_proxy.rs);
//! - docker runs only while %ProgramData%\Docker (where it looks for plugins) is the
//!   administrators' alone (`docker_folder`).
//!
//! Elsewhere (the desktop app, a box on Linux) the box runs as the person, and none of this
//! applies.

use std::collections::{HashMap, HashSet};
use std::ffi::{OsStr, OsString};
use std::path::{Path, PathBuf};
use std::process::Command;
use std::sync::Mutex;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

/// The owner's profile folder (service.json `profile`), for the box only: never for a program.
pub const OWNER_PROFILE_ENV: &str = "CASTLE_OWNER_PROFILE";
/// The PATH folders the supervisor left out of the box's PATH, joined like PATH.
pub const DROPPED_PATH_ENV: &str = "CASTLE_PATH_DROPPED";
/// `CASTLE_TOOL_<NAME>`: service.json `tools.<name>`, the whole path of a program the box runs.
pub const TOOL_ENV_PREFIX: &str = "CASTLE_TOOL_";

/// Whether this castled is the Windows service's child.
pub fn as_service() -> bool {
    cfg!(windows) && std::env::var_os(crate::winservice::CHILD_ENV).is_some()
}

/// What the app says where a feature that is off as the service would be.
pub const NOT_HOSTED: &str = "Not on a hosted Windows castle yet.";

/// The calls that run scripts or emulators and have nobody else to run them: Phoenix, the
/// Arcade (its emulators come from a games folder, often a USB drive, and as SYSTEM in session
/// 0 they would show nobody a window anyway). The Automation Stable and docked phones are the
/// signed-in person's worker's to answer (stable_proxy.rs), never this process's.
const OFF_AS_SERVICE: [&str; 2] = ["/phoenix", "/arcade"];

/// Why a call (its path under /api/v1) is refused as the service, if it is.
pub fn off_as_service(path: &str, service: bool) -> Option<&'static str> {
    let under = |family: &str| path == family || path.strip_prefix(family).is_some_and(|rest| rest.starts_with('/'));
    (service && OFF_AS_SERVICE.iter().any(|family| under(family))).then_some(NOT_HOSTED)
}

/// Programs the service never starts, whatever folder they are in: they reach phones.
const NEVER_AS_SERVICE: [&str; 3] = ["adb", "fastboot", "emulator"];

/// The folders to look in: `named` (from the environment, which the service sets from
/// service.json) first, then `around` (found by looking around) unless this is the service.
pub fn places(named: Option<PathBuf>, around: impl FnOnce() -> Vec<PathBuf>, service: bool) -> Vec<PathBuf> {
    let mut found: Vec<PathBuf> = named.into_iter().collect();
    if !service {
        found.extend(around());
    }
    found
}

/// The owner's own profile folder (C:\Users\<name>, ~): as the service, the one service.json
/// names; otherwise this person's.
pub fn owner_home() -> Option<PathBuf> {
    let var = |name: &str| std::env::var_os(name).filter(|v| !v.is_empty()).map(PathBuf::from);
    if as_service() {
        return var(OWNER_PROFILE_ENV);
    }
    var(if cfg!(windows) { "USERPROFILE" } else { "HOME" })
}

/// The PATH folders the service left out of the box's PATH (others can change them).
pub fn dropped_path() -> Vec<String> {
    std::env::var_os(DROPPED_PATH_ENV).map(|v| std::env::split_paths(&v).map(|p| p.display().to_string()).collect()).unwrap_or_default()
}

/// Paths that passed the check, and when. Once only administrators can change a folder,
/// nobody else can make it otherwise, so on a fixed drive a pass holds for the life of the
/// service process (`None`); anywhere else (a USB drive, a network share) another drive can
/// take its place, so it holds for `PASS_HOLDS`.
static CHECKED: Mutex<Option<HashMap<PathBuf, Option<Instant>>>> = Mutex::new(None);

/// How long a pass holds for a path that is not on a fixed drive.
const PASS_HOLDS: Duration = Duration::from_secs(10 * 60);

/// As the service: Ok only when `path` (a folder and everything in it, or one file and its
/// own folder) and the folders above it can be changed by administrators, SYSTEM and Windows'
/// services alone. Not the service: always Ok.
pub fn runnable(path: &Path) -> Result<(), String> {
    if !as_service() {
        return Ok(());
    }
    remembered(path, admin_only, on_fixed_drive, Instant::now())
}

/// `check(path)`, asked again until it passes; then not again while the pass holds: for good
/// when `fixed(path)`, otherwise for `PASS_HOLDS` from `now`.
fn remembered(path: &Path, check: impl FnOnce(&Path) -> Result<(), String>, fixed: impl FnOnce(&Path) -> bool, now: Instant) -> Result<(), String> {
    let held = CHECKED.lock().unwrap_or_else(|e| e.into_inner()).as_ref().and_then(|held| held.get(path).copied());
    match held {
        Some(None) => return Ok(()),
        Some(Some(at)) if now.saturating_duration_since(at) < PASS_HOLDS => return Ok(()),
        _ => {}
    }
    check(path)?;
    let until = (!fixed(path)).then_some(now);
    CHECKED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashMap::new).insert(path.to_path_buf(), until);
    Ok(())
}

/// Whether `path` is on a fixed drive (a drive letter Windows calls DRIVE_FIXED): not a USB
/// stick, a CD, a network share or a RAM disk.
#[cfg(windows)]
fn on_fixed_drive(path: &Path) -> bool {
    use std::path::{Component, Prefix};
    const DRIVE_FIXED: u32 = 3;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn GetDriveTypeW(root: *const u16) -> u32;
    }
    let letter = match path.components().next() {
        Some(Component::Prefix(p)) => match p.kind() {
            Prefix::Disk(l) | Prefix::VerbatimDisk(l) => l,
            _ => return false,
        },
        _ => return false,
    };
    let root: Vec<u16> = format!("{}:\\", letter as char).encode_utf16().chain(Some(0)).collect();
    // SAFETY: `root` is a terminated wide string.
    unsafe { GetDriveTypeW(root.as_ptr()) == DRIVE_FIXED }
}

#[cfg(not(windows))]
fn on_fixed_drive(_path: &Path) -> bool {
    false
}

// ---------------------------------------------------------------------------------------
// Docker's own folder
// ---------------------------------------------------------------------------------------

/// %ProgramData%\Docker: the docker program looks in it for plugins (cli-plugins), and any
/// signed-in person may make a new folder in ProgramData.
fn docker_dir() -> PathBuf {
    std::env::var_os("ProgramData").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\ProgramData")).join("Docker")
}

/// Before the service runs docker: `dir` is made now, with only SYSTEM and administrators
/// allowed and nothing taken from the folder above (`lock`), or it is there already; either
/// way `check` must find that only administrators can change it.
fn docker_folder_ready(dir: &Path, lock: impl FnOnce(&Path) -> Result<(), String>, check: impl FnOnce(&Path) -> Result<(), String>) -> Result<(), String> {
    match std::fs::create_dir(dir) {
        Ok(()) => lock(dir)?,
        Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => {}
        Err(e) => return Err(format!("Castle could not make {}: {e}", dir.display())),
    }
    check(dir).map_err(|why| format!("{} is not the administrators' alone, so the Castle service does not run docker. {why}", dir.display()))
}

/// Gives a folder a new list of who may do what: SYSTEM and administrators, everything, for it
/// and all it will hold; nobody else, and nothing inherited from the folder above. The whole
/// list is replaced, so a right someone else was given before is gone too.
#[cfg(windows)]
fn lock_admin_only(dir: &Path) -> Result<(), String> {
    use std::os::windows::process::CommandExt;
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$acl = New-Object System.Security.AccessControl.DirectorySecurity
$acl.SetAccessRuleProtection($true, $false)
foreach ($sid in 'S-1-5-18', 'S-1-5-32-544') {
  $who = New-Object System.Security.Principal.SecurityIdentifier $sid
  $acl.AddAccessRule((New-Object System.Security.AccessControl.FileSystemAccessRule($who, 'FullControl', 'ContainerInherit,ObjectInherit', 'None', 'Allow')))
}
(Get-Item -LiteralPath $env:CASTLE_LOCK_PATH -Force).SetAccessControl($acl)
Write-Output 'ok'
"#;
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let ps = system.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let out = Command::new(ps)
        .args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
        .env("CASTLE_LOCK_PATH", dir)
        .env_remove("PSModulePath")
        .stdin(std::process::Stdio::null())
        .creation_flags(0x0800_0000)
        .output()
        .map_err(|e| format!("Castle could not lock {}: {e}", dir.display()))?;
    if !String::from_utf8_lossy(&out.stdout).lines().any(|l| l.trim() == "ok") {
        return Err(format!("Castle could not lock {}: {}", dir.display(), String::from_utf8_lossy(&out.stderr).trim()));
    }
    Ok(())
}

#[cfg(not(windows))]
fn lock_admin_only(_dir: &Path) -> Result<(), String> {
    Ok(())
}

/// As the service: whether docker may run (`docker_folder_ready` for %ProgramData%\Docker,
/// once for the life of the process when it passes).
fn docker_folder() -> Result<(), String> {
    static READY: OnceLock<()> = OnceLock::new();
    if READY.get().is_some() {
        return Ok(());
    }
    docker_folder_ready(&docker_dir(), lock_admin_only, admin_only)?;
    let _ = READY.set(());
    Ok(())
}

// ---------------------------------------------------------------------------------------
// Programs the box starts
// ---------------------------------------------------------------------------------------

/// What a program is called, for finding it: its file name without .exe, in lower case.
fn stem(name: &OsStr) -> String {
    let raw = name.to_string_lossy();
    let tail = raw.rsplit(['/', '\\']).next().unwrap_or(&raw).to_ascii_lowercase();
    tail.strip_suffix(".exe").unwrap_or(&tail).to_string()
}

/// `CASTLE_TOOL_<NAME>` for a program called `stem`.
pub fn tool_var(stem: &str) -> String {
    let upper: String = stem.chars().map(|c| if c.is_ascii_alphanumeric() { c.to_ascii_uppercase() } else { '_' }).collect();
    format!("{TOOL_ENV_PREFIX}{upper}")
}

/// Where a program installs itself on Windows. Anything else is Windows' own (System32).
fn installed_at(stem: &str) -> Vec<PathBuf> {
    let var = |name: &str, or: &str| std::env::var_os(name).map(PathBuf::from).unwrap_or_else(|| PathBuf::from(or));
    let system = var("SystemRoot", r"C:\Windows").join("System32");
    let programs = var("ProgramFiles", r"C:\Program Files");
    match stem {
        "powershell" => vec![system.join("WindowsPowerShell").join("v1.0").join("powershell.exe")],
        "pwsh" => vec![programs.join("PowerShell").join("7").join("pwsh.exe")],
        "git" => vec![programs.join("Git").join("cmd").join("git.exe")],
        "docker" => vec![programs.join("Docker").join("Docker").join("resources").join("bin").join("docker.exe")],
        "tailscale" => vec![programs.join("Tailscale").join("tailscale.exe")],
        "smartctl" => vec![programs.join("smartmontools").join("bin").join("smartctl.exe")],
        _ => {
            let exe = format!("{stem}.exe");
            vec![system.join(&exe), system.join("Wbem").join(&exe), system.join("OpenSSH").join(&exe)]
        }
    }
}

/// Which program to start for `name`. Not the service: `name` as it is. As the service: a whole
/// path given is used when `allowed`; a bare name is `named` (service.json `tools`) or where it
/// installs itself, the first that is a file and `allowed`; never the PATH.
fn resolve(name: &OsStr, service: bool, named: Option<PathBuf>, installed: Vec<PathBuf>, allowed: impl Fn(&Path) -> Result<(), String>) -> Result<PathBuf, String> {
    let path = Path::new(name);
    if !service {
        return Ok(path.to_path_buf());
    }
    if path.is_absolute() {
        allowed(path)?;
        return Ok(path.to_path_buf());
    }
    let stem = stem(name);
    if path.components().count() != 1 || stem.is_empty() {
        return Err(format!("The Castle service does not run {} (not a whole path).", path.display()));
    }
    let mut why = None;
    for found in named.into_iter().chain(installed).filter(|p| p.is_absolute() && p.is_file()) {
        match allowed(&found) {
            Ok(()) => return Ok(found),
            Err(e) => why = why.or(Some(e)),
        }
    }
    Err(why.unwrap_or_else(|| {
        format!("The Castle service runs {stem} only from where it installs itself, or from tools.{stem} in service.json (a folder only administrators can change).")
    }))
}

/// The program to start for `name` (see `resolve`).
pub fn tool(name: impl AsRef<OsStr>) -> Result<PathBuf, String> {
    let name = name.as_ref();
    let stem = stem(name);
    let named = std::env::var_os(tool_var(&stem)).filter(|v| !v.is_empty()).map(PathBuf::from);
    resolve(name, as_service(), named, if cfg!(windows) { installed_at(&stem) } else { Vec::new() }, runnable)
}

/// The settings a program the service starts keeps: Windows' own and the service's own
/// folders, the cleaned PATH, and Castle's own settings for it. Nothing that names the owner's
/// profile, a module path or a config folder of someone else's.
const KEPT: [&str; 26] = [
    "SystemRoot", "windir", "SystemDrive", "ComSpec", "PATHEXT", "PATH", "TEMP", "TMP", "USERPROFILE", "APPDATA", "LOCALAPPDATA", "ProgramData",
    "ALLUSERSPROFILE", "PUBLIC", "ProgramFiles", "ProgramFiles(x86)", "ProgramW6432", "CommonProgramFiles", "CommonProgramFiles(x86)",
    "CommonProgramW6432", "NUMBER_OF_PROCESSORS", "PROCESSOR_ARCHITECTURE", "OS", "COMPUTERNAME", "USERNAME", "USERDOMAIN",
];

/// Which of the box's own settings a program the service starts is handed.
pub fn tool_env(from: impl IntoIterator<Item = (OsString, OsString)>) -> Vec<(OsString, OsString)> {
    from.into_iter()
        .filter(|(key, _)| {
            let key = key.to_string_lossy();
            if key.eq_ignore_ascii_case(OWNER_PROFILE_ENV) {
                return false;
            }
            KEPT.iter().any(|k| k.eq_ignore_ascii_case(&key)) || key.to_ascii_uppercase().starts_with("CASTLE_")
        })
        .collect()
}

static REFUSED: Mutex<Option<HashSet<String>>> = Mutex::new(None);

/// Why the service may not start a program called `stem` at all (whatever folder it is in).
fn refused_as_service(stem: &str) -> Result<(), String> {
    if NEVER_AS_SERVICE.contains(&stem) {
        return Err(format!("The Castle service does not run {stem}: {NOT_HOSTED}"));
    }
    if stem == "docker" {
        return docker_folder();
    }
    Ok(())
}

/// A program to start, by name or whole path. Not the service: `Command::new(name)`, as ever.
/// As the service: the program `tool` finds, with only `tool_env`; git with no config and no
/// hooks, docker with the service's own config folder (and only while `docker_folder` holds);
/// never adb, fastboot or an emulator. A program the service may not run becomes one that is
/// not there, so it fails to start as a missing one does (said once in the box's log).
pub fn command(name: impl AsRef<OsStr>) -> Command {
    let name = name.as_ref();
    if !as_service() {
        return Command::new(name);
    }
    let stem = stem(name);
    let program = refused_as_service(&stem).and_then(|()| tool(name)).unwrap_or_else(|why| {
        let first = REFUSED.lock().unwrap_or_else(|e| e.into_inner()).get_or_insert_with(HashSet::new).insert(stem.clone());
        if first {
            eprintln!("castled: {why}");
        }
        crate::winservice::install_dir().join("not-allowed").join(format!("{stem}.exe"))
    });
    let mut cmd = Command::new(&program);
    cmd.env_clear().envs(tool_env(std::env::vars_os()));
    match stem.as_str() {
        "git" => {
            cmd.env("GIT_CONFIG_GLOBAL", "NUL").env("GIT_CONFIG_NOSYSTEM", "1").args(["-c", "core.hooksPath=NUL", "-c", "core.fsmonitor=false"]);
        }
        "docker" => {
            let config = crate::winservice::install_dir().join("docker");
            let _ = std::fs::create_dir_all(&config);
            cmd.env("DOCKER_CONFIG", config);
        }
        _ => {}
    }
    cmd
}

// ---------------------------------------------------------------------------------------
// The box's PATH
// ---------------------------------------------------------------------------------------

/// The PATH the service's box gets: System32 first, then each whole, distinct folder of
/// `entries` that `checked` (one answer per folder, in order) passes. Also what was left out.
pub fn clean_path(entries: &[PathBuf], system32: &Path, checked: impl FnOnce(&[PathBuf]) -> Vec<Result<(), String>>) -> (Vec<PathBuf>, Vec<PathBuf>) {
    let key = |p: &Path| p.to_string_lossy().trim_end_matches(['\\', '/']).to_ascii_lowercase();
    let mut seen: HashSet<String> = HashSet::from([key(system32)]);
    let (mut asked, mut dropped) = (Vec::new(), Vec::new());
    for entry in entries {
        if entry.as_os_str().is_empty() || !seen.insert(key(entry)) {
            continue;
        }
        if entry.is_absolute() {
            asked.push(entry.clone());
        } else {
            dropped.push(entry.clone());
        }
    }
    let answers = checked(&asked);
    let mut kept = vec![system32.to_path_buf()];
    for (i, entry) in asked.into_iter().enumerate() {
        if matches!(answers.get(i), Some(Ok(()))) {
            kept.push(entry);
        } else {
            dropped.push(entry);
        }
    }
    (kept, dropped)
}

// ---------------------------------------------------------------------------------------
// Who can change a folder or a program
// ---------------------------------------------------------------------------------------

/// The check itself (`runnable` without the memory): a folder with everything in it, or a file
/// and the folder it is in.
pub fn admin_only(path: &Path) -> Result<(), String> {
    check(&[path.to_path_buf()], false, None).pop().unwrap_or_else(|| Err("Castle could not check this folder.".into()))
}

/// For PATH folders: each folder itself and the folders above it, not what is inside (a PATH
/// folder such as System32 holds thousands of files; making a new one in it is what counts).
#[cfg(windows)]
pub fn admin_only_folders(paths: &[PathBuf]) -> Vec<Result<(), String>> {
    check(paths, true, None)
}

/// With Windows PowerShell's Get-Acl (by SID, so it reads the same in every language), one
/// answer per path: the first thing someone else could change. `suspect` (tests only): count
/// only this SID as someone else, so a test can check which rights count where in folders of
/// its own, whatever else this computer's temp folder allows.
#[cfg(windows)]
fn check(paths: &[PathBuf], shallow: bool, suspect: Option<&str>) -> Vec<Result<(), String>> {
    use std::os::windows::process::CommandExt;
    const CREATE_NO_WINDOW: u32 = 0x0800_0000;
    if paths.is_empty() {
        return Vec::new();
    }
    // Rights that change what runs: on the thing itself and the folder a program is in, any
    // write, making new files and folders included (Windows loads a program's DLLs from its
    // own folder); on the folders above that, only what removes or renames what is inside.
    // SYSTEM, Administrators, CREATOR OWNER (it lands as the creator's own SID), and service
    // SIDs (TrustedInstaller) are the only ones that may hold them.
    const SCRIPT: &str = r#"
$ErrorActionPreference = 'Stop'
$own = 0x2 -bor 0x4 -bor 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000 -bor 0x40000000
$above = 0x40 -bor 0x10000 -bor 0x40000 -bor 0x80000 -bor 0x10000000
$shallow = $env:CASTLE_CHECK_SHALLOW -eq '1'
$suspect = $env:CASTLE_CHECK_SUSPECT
function Trusted($sid) {
  if ($suspect) { return $sid -ne $suspect }
  $sid -eq 'S-1-5-18' -or $sid -eq 'S-1-5-32-544' -or $sid -eq 'S-1-3-0' -or $sid.StartsWith('S-1-5-80-')
}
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
foreach ($target in ($env:CASTLE_CHECK_PATHS -split "`n")) {
  if (-not $target) { continue }
  try {
    $item = Get-Item -LiteralPath $target -Force
    $why = Check $item.FullName $own
    if (-not $why -and $item.PSIsContainer -and -not $shallow) {
      foreach ($inside in Get-ChildItem -LiteralPath $item.FullName -Recurse -Force | Where-Object { $_.FullName -notmatch '\\\.git(\\|$)' }) {
        $why = Check $inside.FullName $own
        if ($why) { break }
      }
    }
    $up = [System.IO.Path]::GetDirectoryName($item.FullName)
    if (-not $why -and $up -and -not $item.PSIsContainer) {
      $why = Check $up $own
      $up = [System.IO.Path]::GetDirectoryName($up)
    }
    while (-not $why -and $up) {
      $why = Check $up $above
      $up = [System.IO.Path]::GetDirectoryName($up)
    }
    if ($why) { Write-Output "no: $why" } else { Write-Output 'ok' }
  } catch { Write-Output "no: $($_.Exception.Message -replace '\r?\n', ' ')" }
}
"#;
    let joined = paths.iter().map(|p| p.to_string_lossy().replace(['\r', '\n'], "")).collect::<Vec<_>>().join("\n");
    let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
    let ps = system.join("System32").join("WindowsPowerShell").join("v1.0").join("powershell.exe");
    let mut cmd = Command::new(ps);
    cmd.args(["-NoProfile", "-NonInteractive", "-ExecutionPolicy", "Bypass", "-Command", SCRIPT])
        .env("CASTLE_CHECK_PATHS", joined)
        .env("CASTLE_CHECK_SHALLOW", if shallow { "1" } else { "0" })
        .env_remove("CASTLE_CHECK_SUSPECT")
        .env_remove("PSModulePath")
        .stdin(std::process::Stdio::null())
        .creation_flags(CREATE_NO_WINDOW);
    if let Some(sid) = suspect {
        cmd.env("CASTLE_CHECK_SUSPECT", sid);
    }
    let said = match cmd.output() {
        Ok(out) => String::from_utf8_lossy(&out.stdout).into_owned(),
        Err(e) => return paths.iter().map(|p| Err(format!("Castle could not check who can change {}: {e}", p.display()))).collect(),
    };
    let mut lines = said.lines().map(str::trim).filter(|l| *l == "ok" || l.starts_with("no: "));
    paths
        .iter()
        .map(|_| match lines.next() {
            Some("ok") => Ok(()),
            other => Err(format!(
                "The Castle service runs programs only from folders only administrators can change. {}",
                other.and_then(|l| l.strip_prefix("no: ")).unwrap_or("Castle could not check this folder.")
            )),
        })
        .collect()
}

#[cfg(not(windows))]
fn check(paths: &[PathBuf], _shallow: bool, _suspect: Option<&str>) -> Vec<Result<(), String>> {
    paths.iter().map(|_| Ok(())).collect()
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

    #[test]
    fn the_service_starts_programs_only_by_a_whole_checked_path() {
        let dir = std::env::temp_dir().join(format!("castle-tool-{}", crate::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, bad) = (dir.join("good").join("git.exe"), dir.join("bad").join("git.exe"));
        for exe in [&good, &bad] {
            std::fs::create_dir_all(exe.parent().unwrap()).unwrap();
            std::fs::write(exe, "").unwrap();
        }
        let allowed = |p: &Path| if p.starts_with(dir.join("good")) { Ok(()) } else { Err(format!("{} can be changed by someone", p.display())) };
        let name = OsStr::new("git");
        // Not the service: the name as it is, found on the PATH as ever.
        assert_eq!(resolve(name, false, None, vec![], allowed).unwrap(), PathBuf::from("git"));
        // The service: never the PATH. A bare name is only where it installs itself or tools.git.
        assert!(resolve(name, true, None, vec![], allowed).is_err());
        assert_eq!(resolve(name, true, None, vec![dir.join("missing.exe"), good.clone()], allowed).unwrap(), good);
        assert_eq!(resolve(name, true, Some(good.clone()), vec![bad.clone()], allowed).unwrap(), good);
        let why = resolve(name, true, Some(bad.clone()), vec![], allowed).unwrap_err();
        assert!(why.contains("can be changed by"), "{why}");
        // A whole path is checked like any other; a relative one is refused.
        assert!(resolve(bad.as_os_str(), true, None, vec![], allowed).is_err());
        assert_eq!(resolve(good.as_os_str(), true, None, vec![], allowed).unwrap(), good);
        assert!(resolve(OsStr::new("tools/git.exe"), true, None, vec![good.clone()], allowed).is_err());
        let _ = std::fs::remove_dir_all(&dir);
        assert_eq!(tool_var("python3"), "CASTLE_TOOL_PYTHON3");
        assert_eq!(stem(OsStr::new(r"C:\x\FFprobe.exe")), "ffprobe");
    }

    #[test]
    fn scripts_and_phones_are_off_as_the_service() {
        // Every call that needs pwsh, docker, qemu or adb is either refused or the worker's.
        for path in ["/clones", "/clones/enable", "/clones/machine/start", "/clones/stop-all", "/docked", "/docked/tasks/start"] {
            assert!(crate::stable_proxy::takes(path), "{path}");
        }
        for path in ["/phoenix", "/phoenix/clean", "/arcade", "/arcade/enable", "/arcade/play", "/arcade/saves/restore"] {
            assert!(!crate::stable_proxy::takes(path), "{path}");
            assert_eq!(off_as_service(path, true), Some(NOT_HOSTED), "{path}");
            assert_eq!(off_as_service(path, false), None, "{path}: the desktop app and a Linux box as before");
        }
        for path in ["/ai", "/ai/start", "/phoenixes", "/clonesx", "/dockedx", "/arcadex", "/steam", "/deployments", "/list"] {
            assert_eq!(off_as_service(path, true), None, "{path}");
        }
        for stem in ["adb", "fastboot", "emulator"] {
            let why = refused_as_service(stem).unwrap_err();
            assert!(why.contains(NOT_HOSTED), "{why}");
        }
        assert!(refused_as_service("git").is_ok() && refused_as_service("ffmpeg").is_ok());
    }

    #[test]
    fn docker_waits_for_its_folder_to_be_the_administrators_alone() {
        use std::cell::Cell;
        let dir = std::env::temp_dir().join(format!("castle-docker-{}", crate::random_hex(4)));
        let _ = std::fs::remove_dir_all(&dir);
        // Not there: made now and locked, then checked.
        let (locked, checked) = (Cell::new(false), Cell::new(false));
        docker_folder_ready(&dir, |_| Ok(locked.set(true)), |_| Ok(checked.set(true))).unwrap();
        assert!(dir.is_dir() && locked.get() && checked.get());
        // There already (someone may have made it first): never locked, only checked.
        let (locked, checked) = (Cell::new(false), Cell::new(false));
        docker_folder_ready(&dir, |_| Ok(locked.set(true)), |_| Ok(checked.set(true))).unwrap();
        assert!(!locked.get() && checked.get());
        let why = docker_folder_ready(&dir, |_| Ok(()), |_| Err("it can be changed by S-1-5-32-545".into())).unwrap_err();
        assert!(why.contains("does not run docker") && why.contains("S-1-5-32-545"), "{why}");
        // A lock that fails is a refusal, and so is a folder that cannot be made.
        let fresh = dir.join("inner");
        assert!(docker_folder_ready(&fresh, |_| Err("no".into()), |_| Ok(())).is_err());
        assert!(docker_folder_ready(&dir.join("a").join("b"), |_| Ok(()), |_| Ok(())).is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_passed_check_is_not_asked_again() {
        let path = std::env::temp_dir().join(format!("castle-once-{}", crate::random_hex(4)));
        let asked = std::cell::Cell::new(0);
        let t0 = Instant::now();
        assert!(remembered(&path, |_| { asked.set(asked.get() + 1); Err("no".into()) }, |_| true, t0).is_err());
        remembered(&path, |_| { asked.set(asked.get() + 1); Ok(()) }, |_| true, t0).unwrap();
        let day = t0 + Duration::from_secs(24 * 3600);
        remembered(&path, |_| { asked.set(asked.get() + 1); Err("asked again".into()) }, |_| true, day).unwrap();
        assert_eq!(asked.get(), 2, "a refusal is asked again; a pass on a fixed drive holds");
    }

    #[test]
    fn a_pass_off_a_fixed_drive_holds_ten_minutes() {
        let path = PathBuf::from(format!(r"E:\castle-usb-{}", crate::random_hex(4)));
        let asked = std::cell::Cell::new(0);
        let t0 = Instant::now();
        remembered(&path, |_| { asked.set(asked.get() + 1); Ok(()) }, |_| false, t0).unwrap();
        remembered(&path, |_| { asked.set(asked.get() + 1); Err("asked too soon".into()) }, |_| false, t0 + Duration::from_secs(9 * 60)).unwrap();
        assert_eq!(asked.get(), 1);
        let later = t0 + PASS_HOLDS;
        assert!(remembered(&path, |_| { asked.set(asked.get() + 1); Err("the drive changed".into()) }, |_| false, later).is_err());
        assert_eq!(asked.get(), 2, "asked again once ten minutes are up");
    }

    #[cfg(windows)]
    #[test]
    fn the_system_drive_is_fixed_and_a_share_is_not() {
        let system = std::env::var_os("SystemRoot").map(PathBuf::from).unwrap_or_else(|| PathBuf::from(r"C:\Windows"));
        assert!(on_fixed_drive(&system), "{}", system.display());
        assert!(!on_fixed_drive(Path::new(r"\\server\share\games")));
        assert!(!on_fixed_drive(Path::new("relative")));
    }

    #[test]
    fn programs_get_none_of_the_owners_settings() {
        let env: Vec<(OsString, OsString)> = [
            ("Path", r"C:\Windows\system32"),
            ("SystemRoot", r"C:\Windows"),
            ("USERPROFILE", r"C:\Windows\system32\config\systemprofile"),
            ("CASTLE_OWNER_PROFILE", r"C:\Users\owner"),
            ("CASTLE_VM_CORES", "4"),
            ("PSModulePath", r"C:\Users\owner\Documents\PowerShell\Modules"),
            ("GIT_CONFIG_GLOBAL", r"C:\Users\owner\.gitconfig"),
            ("DOCKER_CONFIG", r"C:\Users\owner\.docker"),
            ("JAVA_HOME", r"C:\jdk"),
        ]
        .into_iter()
        .map(|(k, v)| (k.into(), v.into()))
        .collect();
        let kept: Vec<String> = tool_env(env).into_iter().map(|(k, _)| k.to_string_lossy().into_owned()).collect();
        assert_eq!(kept, ["Path", "SystemRoot", "USERPROFILE", "CASTLE_VM_CORES"]);
    }

    #[test]
    fn the_box_path_keeps_only_checked_folders_system32_first() {
        let system32 = PathBuf::from(r"C:\Windows\System32");
        let entries: Vec<PathBuf> = [r"C:\Windows\system32\", r"C:\Program Files\Git\cmd", "", r"relative\bin", r"C:\Python312", r"C:\Program Files\Git\cmd"].into_iter().map(PathBuf::from).collect();
        let (kept, dropped) = clean_path(&entries, &system32, |asked| asked.iter().map(|p| if p.starts_with(r"C:\Program Files") { Ok(()) } else { Err("no".into()) }).collect());
        if cfg!(windows) {
            assert_eq!(kept, [system32.clone(), PathBuf::from(r"C:\Program Files\Git\cmd")]);
            assert_eq!(dropped, [PathBuf::from(r"relative\bin"), PathBuf::from(r"C:\Python312")]);
        }
        assert_eq!(kept[0], system32);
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
        let both = admin_only_folders(&[system.join("System32"), dir.clone()]);
        assert!(both[0].is_ok(), "{:?}", both[0]);
        assert!(both[1].is_err());
    }

    /// The lock leaves nobody but SYSTEM and administrators: Users' write right, given first,
    /// is gone, and nothing is inherited from the folder above.
    #[cfg(windows)]
    #[test]
    fn the_docker_folder_lock_leaves_only_administrators() {
        use std::os::windows::process::CommandExt;
        const USERS: &str = "S-1-5-32-545";
        let dir = std::env::temp_dir().join(format!("castle-lock-{}", crate::random_hex(4)));
        std::fs::create_dir_all(&dir).unwrap();
        let out = Command::new("icacls").arg(&dir).arg("/grant").arg(format!("*{USERS}:(OI)(CI)M")).creation_flags(0x0800_0000).output().unwrap();
        assert!(out.status.success());
        assert!(check(&[dir.clone()], true, Some(USERS)).pop().unwrap().is_err(), "Users can change it before");
        lock_admin_only(&dir).unwrap();
        let after = check(&[dir.clone()], true, Some(USERS)).pop().unwrap();
        // Our own way back in, to remove it: the owner may always change who may.
        let me = std::env::var("USERNAME").unwrap();
        let _ = Command::new("icacls").arg(&dir).arg("/grant").arg(format!("{me}:(OI)(CI)F")).creation_flags(0x0800_0000).output();
        let _ = std::fs::remove_dir_all(&dir);
        after.unwrap();
    }

    /// A program's own folder where others may only add files is still refused: Windows loads
    /// a program's DLLs from its folder. Two levels up, only removing or renaming counts.
    #[cfg(windows)]
    #[test]
    fn a_program_whose_folder_takes_new_files_is_refused() {
        use std::os::windows::process::CommandExt;
        let me = {
            let out = Command::new("whoami").arg("/user").arg("/fo").arg("csv").arg("/nh").creation_flags(0x0800_0000).output().unwrap();
            let text = String::from_utf8_lossy(&out.stdout).to_string();
            text.trim().rsplit(',').next().unwrap().trim_matches('"').to_string()
        };
        assert!(me.starts_with("S-1-5-"), "{me}");
        const USERS: &str = "S-1-5-32-545";
        let icacls = |dir: &Path, grants: &[&str]| {
            let mut cmd = Command::new("icacls");
            cmd.arg(dir).arg("/inheritance:r").arg("/grant:r").arg(format!("*{me}:(OI)(CI)F"));
            for g in grants {
                cmd.arg("/grant:r").arg(g);
            }
            let out = cmd.creation_flags(0x0800_0000).output().unwrap();
            assert!(out.status.success(), "{}", String::from_utf8_lossy(&out.stdout));
        };
        let root = std::env::temp_dir().join(format!("castle-dll-{}", crate::random_hex(4)));
        // Users (S-1-5-32-545) may add files to the program's own folder, nothing else.
        let near = root.join("near");
        std::fs::create_dir_all(&near).unwrap();
        icacls(&near, &["*S-1-5-32-545:(WD)"]);
        std::fs::write(near.join("tool.exe"), "").unwrap();
        let why = check(&[near.join("tool.exe")], false, Some(USERS)).pop().unwrap().unwrap_err();
        assert!(why.contains("near can be changed by S-1-5-32-545"), "{why}");
        // The same right two folders up: fine.
        let far = root.join("far");
        std::fs::create_dir_all(far.join("bin")).unwrap();
        icacls(&far, &["*S-1-5-32-545:(WD)"]);
        icacls(&far.join("bin"), &[]);
        std::fs::write(far.join("bin").join("tool.exe"), "").unwrap();
        let said = check(&[far.join("bin").join("tool.exe")], false, Some(USERS)).pop().unwrap();
        let _ = std::fs::remove_dir_all(&root);
        said.unwrap();
    }
}

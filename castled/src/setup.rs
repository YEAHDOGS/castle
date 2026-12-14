//! Castle setup: what Castle may touch on the computer it runs on (notes/self-host.md).
//!
//! Chosen in the app's "Use this as a Castle" and changed later in Settings > Castle setup, kept
//! in `setup.json` beside the door's secret (the state folder, or the vault's private folder).
//! It is read once when the box starts and enforced here, not only shown in the app:
//!   * `computer: false`: Storage's "This computer" reaches only the vault and the folders named
//!     in `places` (host.rs `guard` refuses everything else, by path and by where links lead),
//!     and lists those folders as its drives.
//!   * `usb: off`: USB drives are not listed, and nothing on one is opened.
//!   * `phones: false`, `stable: false`: the docked phones and the Automation Stable calls are
//!     refused (`refuses`).
//!   * `remote: false`: the box does not open its uplink, so castle.dogs.red cannot reach it.
//! A box with no `setup.json` keeps its old behaviour: everything as before.
//! A change is saved, then the box restarts to take it (door/pair.rs `RESTART_CODE`).

use std::path::{Path, PathBuf};

use axum::{Extension, Json, extract::State, http::StatusCode};
use serde::{Deserialize, Serialize};

use crate::{ApiError, ApiResult, Shared};

pub const FILE: &str = "setup.json";
const MAX_PLACES: usize = 20;
const MAX_NAME: usize = 40;

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Usb {
    /// Listed when plugged in; opened when someone opens it.
    #[default]
    Ask,
    /// Never listed, never opened.
    Off,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Place {
    pub name: String,
    pub path: String,
    /// New files go here first.
    #[serde(default)]
    pub default: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Setup {
    /// Folders Castle keeps things in besides its vault.
    pub places: Vec<Place>,
    /// The rest of this computer.
    pub computer: bool,
    pub usb: Usb,
    /// Reached from anywhere through castle.dogs.red.
    pub remote: bool,
    /// Phones plugged in over USB (the docked phones).
    pub phones: bool,
    /// The Automation Stable (needs Docker or virtualization).
    pub stable: bool,
    /// New versions install themselves.
    pub updates: bool,
    /// Folders Theater shows films and shows from.
    pub theater: Vec<String>,
}

impl Default for Setup {
    /// What a box without `setup.json` does: everything, as before setup existed.
    fn default() -> Self {
        Self { places: Vec::new(), computer: true, usb: Usb::Ask, remote: true, phones: true, stable: true, updates: true, theater: Vec::new() }
    }
}

impl Setup {
    /// What the app offers first: chosen storage only, USB drives when asked, reachable from
    /// anywhere, no phones, Stable only when this computer can run it, updates on.
    pub fn recommended(stable_possible: bool) -> Self {
        Self { computer: false, phones: false, stable: stable_possible, ..Self::default() }
    }

    pub fn read(dir: &Path) -> Option<Self> {
        serde_json::from_slice(&std::fs::read(dir.join(FILE)).ok()?).ok()
    }

    fn write(&self, dir: &Path) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(self).map_err(|e| e.to_string())?;
        let tmp = dir.join(format!("{FILE}.tmp"));
        std::fs::create_dir_all(dir).and_then(|_| std::fs::write(&tmp, raw)).and_then(|_| std::fs::rename(&tmp, dir.join(FILE))).map_err(|e| format!("{FILE} could not be written: {e}"))
    }

    /// Checks names and folders: absolute, existing (or made now), at most MAX_PLACES, one default.
    pub fn checked(mut self) -> Result<Self, String> {
        if self.places.len() > MAX_PLACES {
            return Err(format!("at most {MAX_PLACES} places"));
        }
        for place in &mut self.places {
            place.name = place.name.chars().filter(|c| !c.is_control()).take(MAX_NAME).collect::<String>().trim().to_string();
            if place.name.is_empty() {
                return Err("every place needs a name".into());
            }
            let path = PathBuf::from(place.path.trim());
            if !path.is_absolute() {
                return Err(format!("{} is not a whole path", place.path));
            }
            std::fs::create_dir_all(&path).map_err(|e| format!("{} could not be made: {e}", path.display()))?;
            place.path = crate::plain_path(&path.canonicalize().unwrap_or(path)).to_string_lossy().to_string();
        }
        if self.places.iter().filter(|p| p.default).count() > 1 {
            return Err("only one place is where new files go".into());
        }
        for folder in &mut self.theater {
            let path = PathBuf::from(folder.trim());
            if !path.is_absolute() {
                return Err(format!("{folder} is not a whole path"));
            }
            *folder = path.to_string_lossy().to_string();
        }
        Ok(self)
    }

    /// The folders Storage's "This computer" may reach, when the rest of the computer is off.
    pub fn allowed(&self, vault: &Path) -> Option<Vec<PathBuf>> {
        if self.computer {
            return None;
        }
        let mut roots = vec![crate::plain_path(vault)];
        roots.extend(self.places.iter().map(|p| PathBuf::from(&p.path)));
        roots.extend(self.theater.iter().map(PathBuf::from));
        Some(roots)
    }

    /// Why a call is refused by this setup, if it is.
    pub fn refuses(&self, path: &str) -> Option<&'static str> {
        let under = |family: &str| path == family || path.strip_prefix(family).is_some_and(|rest| rest.starts_with('/'));
        if !self.phones && under("/docked") {
            return Some("Phones are off in Castle setup.");
        }
        if !self.stable && under("/clones") {
            return Some("The Automation Stable is off in Castle setup.");
        }
        None
    }
}

/// Whether this computer could run the Automation Stable: Docker is installed.
pub fn stable_possible() -> bool {
    let exe = if cfg!(windows) { "docker.exe" } else { "docker" };
    std::env::var_os("PATH").is_some_and(|paths| std::env::split_paths(&paths).any(|dir| dir.join(exe).is_file()))
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Checks {
    /// Docker is installed (the Stable needs it).
    pub docker: bool,
    /// The box runs as a system service (on a server) rather than in the app.
    pub service: bool,
    pub os: &'static str,
}

fn checks() -> Checks {
    Checks { docker: stable_possible(), service: std::env::var_os("INVOCATION_ID").is_some(), os: std::env::consts::OS }
}

/// `GET /api/v1/setup`: { setup, saved, running, recommended, checks }. `running` is what the
/// box enforces now; `setup` what is saved (the same, unless a change waits for a restart).
pub async fn get(State(st): State<Shared>, Extension(who): Extension<crate::Who>) -> ApiResult<Json<serde_json::Value>> {
    crate::door::owner_only(&who)?;
    let saved = crate::door::pair::key_dir().and_then(Setup::read);
    let checks = tokio::task::spawn_blocking(checks).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(serde_json::json!({
        "saved": saved.is_some(),
        "setup": saved.clone().unwrap_or_else(|| st.setup.clone()),
        "running": st.setup,
        "recommended": Setup::recommended(checks.docker),
        "vault": st.root.to_string_lossy(),
        "checks": checks,
    })))
}

#[derive(Deserialize)]
pub struct PutBody {
    setup: Setup,
    /// Restart now to take it (Settings); the first setup restarts when pairing finishes.
    #[serde(default)]
    restart: bool,
}

/// `PUT /api/v1/setup`: saves what Castle may touch. Owner only.
pub async fn put(State(st): State<Shared>, Extension(who): Extension<crate::Who>, Json(b): Json<PutBody>) -> ApiResult<Json<serde_json::Value>> {
    crate::door::owner_only(&who)?;
    let dir = crate::door::pair::key_dir().ok_or_else(|| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "this box has nowhere to keep its setup".into()))?.to_path_buf();
    let setup = tokio::task::spawn_blocking(move || {
        let setup = b.setup.checked()?;
        setup.write(&dir)?;
        Ok::<_, String>(setup)
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
    .map_err(|e| ApiError(StatusCode::BAD_REQUEST, e))?;
    let changed = setup != st.setup;
    st.global.note("box.setup", &format!("{} changed what Castle may touch on this computer", who.person));
    if changed && b.restart {
        crate::door::pair::restart_box(&st);
    }
    Ok(Json(serde_json::json!({ "ok": true, "setup": setup, "restart": changed })))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn no_file_means_everything_as_before() {
        let dir = std::env::temp_dir().join(format!("castle-setup-{}", crate::random_hex(6)));
        assert!(Setup::read(&dir).is_none());
        let old = Setup::default();
        assert!(old.allowed(Path::new("/v")).is_none());
        assert!(old.refuses("/docked").is_none() && old.refuses("/clones/list").is_none());
    }

    #[test]
    fn chosen_storage_only_and_calls_refused_when_off() {
        let dir = std::env::temp_dir().join(format!("castle-setup-{}", crate::random_hex(6)));
        let media = dir.join("Media");
        let setup = Setup { places: vec![Place { name: " Films ".into(), path: media.to_string_lossy().into(), default: true }], ..Setup::recommended(false) }.checked().unwrap();
        assert_eq!(setup.places[0].name, "Films");
        assert!(media.is_dir(), "a chosen folder is made");
        let allowed = setup.allowed(Path::new("/vault")).unwrap();
        assert_eq!(allowed.len(), 2);
        assert_eq!(setup.refuses("/docked/screen"), Some("Phones are off in Castle setup."));
        assert!(setup.refuses("/clones").is_some());
        assert!(setup.refuses("/dockedx").is_none());
        setup.write(&dir).unwrap();
        assert_eq!(Setup::read(&dir), Some(setup));
        let two = Setup { places: vec![Place { name: "a".into(), path: dir.to_string_lossy().into(), default: true }, Place { name: "b".into(), path: dir.to_string_lossy().into(), default: true }], ..Setup::default() };
        assert!(two.checked().is_err());
        assert!(Setup { places: vec![Place { name: "a".into(), path: "relative".into(), default: false }], ..Setup::default() }.checked().is_err());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! Each person's open folder on the box's drives: where their downloads land by default.
//!
//! The owner chooses which drives hold people's folders (settings `storage.peopleDrive`,
//! the fast one, and `storage.peopleDrive2`, the next; each a place under --places, such as
//! /srv/castle/drives/ssd). On each, every person has `People/<id>/Downloads`. They are made
//! when Castle starts, when someone is added, and when the owner picks another drive, so a
//! new person has a place to download to before they first sign in.
//!
//! These folders are not sealed: the folder rules (/etc/castle/folders.json, root's) mark
//! each drive's People folder open, once, at the box. Castle cannot change a folder's type
//! itself, so a drive the rules still seal gets the folders but nothing can be added there
//! until root opens it; the app says so.
//!
//! Without a choice, the first place that exists among `ssd` and `data` is used, so a box set
//! up the usual way works with no setting at all.

use std::path::{Path, PathBuf};

pub const PEOPLE: &str = "People";
pub const DOWNLOADS: &str = "Downloads";
pub const FIRST_SETTING: &str = "storage.peopleDrive";
pub const SECOND_SETTING: &str = "storage.peopleDrive2";
/// Tried in this order when the owner has not chosen.
const USUAL: [&str; 2] = ["ssd", "data"];

/// The drives that hold people's folders, the default first. Only folders directly under
/// `places` count, so a setting can never point Castle at the rest of the computer.
pub fn drives(settings: &serde_json::Map<String, serde_json::Value>, places: Option<&Path>) -> Vec<PathBuf> {
    let Some(places) = places else { return Vec::new() };
    let chosen: Vec<PathBuf> = [FIRST_SETTING, SECOND_SETTING]
        .iter()
        .filter_map(|key| settings.get(*key).and_then(|v| v.as_str()))
        .filter_map(|text| place_of(places, text))
        .collect();
    let mut out: Vec<PathBuf> = Vec::new();
    for dir in chosen.into_iter().chain(USUAL.iter().map(|name| places.join(name))) {
        if dir.is_dir() && !out.contains(&dir) {
            out.push(dir);
        }
        if out.len() == 2 {
            break;
        }
    }
    out
}

/// A setting's text as a place: its name ("ssd") or its full path, under `places` only.
fn place_of(places: &Path, text: &str) -> Option<PathBuf> {
    let text = text.trim();
    let name = Path::new(text).file_name()?.to_str()?;
    let candidate = places.join(name);
    let given = Path::new(text);
    let fits = !given.is_absolute() || given == candidate;
    (fits && !name.starts_with('.') && candidate.is_dir()).then_some(candidate)
}

/// Makes `People/<id>/Downloads` on every chosen drive. Returns the person's folders.
pub fn ensure(person: &str, drives: &[PathBuf]) -> Vec<PathBuf> {
    if person.is_empty() || person.contains(['/', '\\']) || person.starts_with('.') {
        return Vec::new();
    }
    drives
        .iter()
        .filter_map(|drive| {
            let home = drive.join(PEOPLE).join(person);
            match std::fs::create_dir_all(home.join(DOWNLOADS)) {
                Ok(()) => Some(home),
                Err(e) => {
                    eprintln!("[castled] could not make {}: {e}", home.display());
                    None
                }
            }
        })
        .collect()
}

/// Where a person's downloads go by default: Downloads in their folder on the first drive.
pub fn downloads(person: &str, drives: &[PathBuf]) -> Option<PathBuf> {
    ensure(person, &drives[..drives.len().min(1)]).into_iter().next().map(|home| home.join(DOWNLOADS))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn people_get_a_downloads_folder_on_the_chosen_drives() {
        let places = std::env::temp_dir().join(format!("castle-homes-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&places);
        for d in ["ssd", "data", "bigship"] {
            std::fs::create_dir_all(places.join(d)).unwrap();
        }
        let mut settings = serde_json::Map::new();
        // Nothing chosen: the usual two, fast first.
        assert_eq!(drives(&settings, Some(&places)), [places.join("ssd"), places.join("data")]);
        // Chosen by name or full path; anything outside the places is ignored.
        settings.insert(FIRST_SETTING.into(), "data".into());
        settings.insert(SECOND_SETTING.into(), serde_json::Value::String(places.join("bigship").to_string_lossy().into()));
        assert_eq!(drives(&settings, Some(&places)), [places.join("data"), places.join("bigship")]);
        settings.insert(FIRST_SETTING.into(), "/etc".into());
        settings.insert(SECOND_SETTING.into(), "../../etc".into());
        assert_eq!(drives(&settings, Some(&places))[0], places.join("ssd"));
        let chosen = drives(&serde_json::Map::new(), Some(&places));
        let made = ensure("mom", &chosen);
        assert_eq!(made, [places.join("ssd/People/mom"), places.join("data/People/mom")]);
        assert!(places.join("data/People/mom/Downloads").is_dir());
        assert_eq!(downloads("owner", &chosen), Some(places.join("ssd/People/owner/Downloads")));
        assert!(ensure("../x", &chosen).is_empty());
        assert!(drives(&settings, None).is_empty());
        let _ = std::fs::remove_dir_all(&places);
    }
}

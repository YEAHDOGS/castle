//! Stars: each person's own favourites, kept on the box, so every device they sign in on
//! (the apps, the web at castle.dogs.red, a phone) shows the same ones, and nobody else
//! sees them.
//!
//! One file in the vault's own folder, `stars.json`:
//!
//! ```json
//! { "people": { "owner": { "vault": ["Shared/Photos"], "host": ["/srv/castle/drives/bigship/Films"] } } }
//! ```
//!
//! `vault` holds vault ids (`Shared/Photos/beach.jpg`), `host` full paths on the computer's
//! drives (This computer, BIGSHIP). A star follows its item when it, or a folder above it, is
//! renamed or moved, for everyone who starred it.
//!
//! Before 2026-12-10 there was one list for the whole box: `stars.json` was a plain list of
//! vault ids and the computer's stars were in `host-stars.json`. Both become the Owner's, the
//! only person who used them, the first time this file is read.

use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};
use std::sync::Mutex;

use serde::{Deserialize, Serialize};

/// The most stars one person keeps in each place.
pub const MAX_PER_PLACE: usize = 5000;

/// One person's stars.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Mine {
    #[serde(default)]
    pub vault: BTreeSet<String>,
    #[serde(default)]
    pub host: BTreeSet<String>,
}

#[derive(Serialize, Deserialize, Default)]
struct Kept {
    #[serde(default)]
    people: BTreeMap<String, Mine>,
}

/// Which list a star is in.
#[derive(Clone, Copy)]
pub enum Place {
    Vault,
    Host,
}

pub struct Stars {
    file: PathBuf,
    people: Mutex<BTreeMap<String, Mine>>,
}

/// Whether `id` is `from` or inside it, on either kind of slash (a computer path on Windows
/// uses `\`).
fn is_under(id: &str, from: &str) -> bool {
    id == from || id.strip_prefix(from).is_some_and(|rest| rest.starts_with('/') || rest.starts_with('\\'))
}

impl Stars {
    /// Reads `file`. `old_host` is the computer's stars from before they were each person's
    /// own (host-stars.json): they go to `owner` if `file` is still the old plain list or is
    /// not there yet.
    pub fn open(file: PathBuf, old_host: BTreeSet<String>, owner: &str) -> Self {
        let raw = std::fs::read(&file).ok();
        let people = match raw.as_deref().map(serde_json::from_slice::<serde_json::Value>) {
            Some(Ok(serde_json::Value::Object(map))) => serde_json::from_value::<Kept>(serde_json::Value::Object(map)).map(|k| k.people).unwrap_or_default(),
            other => {
                // The old plain list, or no file yet: everything was the Owner's.
                let vault: BTreeSet<String> = match other {
                    Some(Ok(value @ serde_json::Value::Array(_))) => serde_json::from_value(value).unwrap_or_default(),
                    _ => BTreeSet::new(),
                };
                let mut people = BTreeMap::new();
                if !vault.is_empty() || !old_host.is_empty() {
                    people.insert(owner.to_string(), Mine { vault, host: old_host });
                }
                let stars = Stars { file: file.clone(), people: Mutex::new(people.clone()) };
                if raw.is_some() || !people.is_empty() {
                    let _ = stars.save(&people);
                }
                people
            }
        };
        Stars { file, people: Mutex::new(people) }
    }

    fn save(&self, people: &BTreeMap<String, Mine>) -> std::io::Result<()> {
        let kept = Kept { people: people.iter().filter(|(_, m)| !m.vault.is_empty() || !m.host.is_empty()).map(|(k, v)| (k.clone(), v.clone())).collect() };
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec(&kept).unwrap_or_default())?;
        std::fs::rename(tmp, &self.file)
    }

    /// `person`'s stars.
    pub fn mine(&self, person: &str) -> Mine {
        self.people.lock().ok().and_then(|p| p.get(person).cloned()).unwrap_or_default()
    }

    /// Stars `id` for `person`, or takes the star off. Answers whether it is starred now.
    pub fn toggle(&self, person: &str, place: Place, id: &str) -> std::io::Result<bool> {
        let mut people = self.people.lock().map_err(|_| std::io::Error::other("stars are unavailable"))?;
        let mine = people.entry(person.to_string()).or_default();
        let list = match place {
            Place::Vault => &mut mine.vault,
            Place::Host => &mut mine.host,
        };
        let on = if list.remove(id) {
            false
        } else {
            if list.len() >= MAX_PER_PLACE {
                return Err(std::io::Error::other(format!("at most {MAX_PER_PLACE} stars")));
            }
            list.insert(id.to_string());
            true
        };
        self.save(&people)?;
        Ok(on)
    }

    /// `from` (and everything in it) is now at `to`, for everyone who starred it; gone when
    /// `to` is None.
    pub fn moved(&self, place: Place, from: &str, to: Option<&str>) -> std::io::Result<()> {
        self.moved_if(place, from, to, &|_| true)
    }

    /// `moved`, for the stars `carry` picks by what follows `from` in them ("" for `from`
    /// itself, "/a.jpg" for one in it): the others stay as they are.
    pub fn moved_if(&self, place: Place, from: &str, to: Option<&str>, carry: &dyn Fn(&str) -> bool) -> std::io::Result<()> {
        let mut people = self.people.lock().map_err(|_| std::io::Error::other("stars are unavailable"))?;
        let mut next = people.clone();
        let mut changed = false;
        for mine in next.values_mut() {
            let list = match place {
                Place::Vault => &mut mine.vault,
                Place::Host => &mut mine.host,
            };
            let hit: Vec<String> = list.iter().filter(|s| is_under(s, from) && carry(&s[from.len()..])).cloned().collect();
            for old in hit {
                list.remove(&old);
                if let Some(to) = to {
                    list.insert(format!("{to}{}", &old[from.len()..]));
                }
                changed = true;
            }
        }
        if changed {
            self.save(&next)?;
            *people = next;
        }
        Ok(())
    }

    /// The file, for a test or a report.
    pub fn file(&self) -> &Path {
        &self.file
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-stars-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    #[test]
    fn each_person_has_their_own_stars_kept_on_the_box() {
        let dir = scratch();
        let stars = Stars::open(dir.join("stars.json"), BTreeSet::new(), "owner");
        assert!(stars.toggle("sam", Place::Vault, "Shared/Trip").unwrap());
        assert!(stars.toggle("alex", Place::Host, "/srv/drives/big/Films").unwrap());
        assert_eq!(stars.mine("sam").vault.len(), 1);
        assert!(stars.mine("alex").vault.is_empty());
        // Read again, as after a restart: the same.
        let again = Stars::open(dir.join("stars.json"), BTreeSet::new(), "owner");
        assert_eq!(again.mine("sam"), stars.mine("sam"));
        assert_eq!(again.mine("alex").host.iter().next().map(String::as_str), Some("/srv/drives/big/Films"));
        // A second toggle takes it off.
        assert!(!again.toggle("sam", Place::Vault, "Shared/Trip").unwrap());
        assert!(again.mine("sam").vault.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_old_shared_lists_become_the_owners() {
        let dir = scratch();
        std::fs::write(dir.join("stars.json"), r#"["Shared/Photos","notes.txt"]"#).unwrap();
        let old_host: BTreeSet<String> = ["/mnt/big/Films".to_string()].into();
        let stars = Stars::open(dir.join("stars.json"), old_host.clone(), "owner");
        let mine = stars.mine("owner");
        assert_eq!(mine.vault.len(), 2);
        assert_eq!(mine.host, old_host);
        // Written in the new form at once, so the old host list is never taken twice.
        let again = Stars::open(dir.join("stars.json"), ["/mnt/other".to_string()].into(), "owner");
        assert_eq!(again.mine("owner"), mine);
        std::fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_star_follows_its_item_and_what_is_in_a_moved_folder() {
        let dir = scratch();
        let stars = Stars::open(dir.join("stars.json"), BTreeSet::new(), "owner");
        stars.toggle("owner", Place::Vault, "Trip").unwrap();
        stars.toggle("owner", Place::Vault, "Trip/day 1/a.jpg").unwrap();
        stars.toggle("sam", Place::Vault, "Trip/b.jpg").unwrap();
        stars.toggle("sam", Place::Vault, "Trips old").unwrap();
        stars.moved(Place::Vault, "Trip", Some("Shared/Trip 2019")).unwrap();
        assert_eq!(stars.mine("owner").vault.into_iter().collect::<Vec<_>>(), ["Shared/Trip 2019", "Shared/Trip 2019/day 1/a.jpg"]);
        assert_eq!(stars.mine("sam").vault.into_iter().collect::<Vec<_>>(), ["Shared/Trip 2019/b.jpg", "Trips old"]);
        // Windows paths on the computer.
        stars.toggle("owner", Place::Host, r"D:\Films\Dune.mkv").unwrap();
        stars.moved(Place::Host, r"D:\Films", Some(r"D:\Movies")).unwrap();
        assert!(stars.mine("owner").host.contains(r"D:\Movies\Dune.mkv"));
        // Gone: the star goes too.
        stars.moved(Place::Vault, "Shared/Trip 2019", None).unwrap();
        assert!(stars.mine("owner").vault.is_empty());
        std::fs::remove_dir_all(dir).unwrap();
    }
}

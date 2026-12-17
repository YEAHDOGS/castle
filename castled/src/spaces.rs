//! Shared spaces and share links.
//!
//! A shared space is a folder, `Spaces/<id>/`, that opens for its members and nobody else:
//! the person who makes it picks who is in it (you and Mom, and not someone else), and an
//! admin who is not a member is refused like anyone (main.rs, `may_open`). Only a space's
//! managers may add or remove members; whoever made it may delete it once it is empty.
//!
//! A share link opens one file for anyone who has the link and can reach the box, without
//! signing in. It names a random token; the box keeps only the token's SHA-256, what it
//! opens and who made it. Links end when their maker ends them, when they run out (if they
//! were given an end), or when the file is moved or gone. A file in an encrypted private
//! space or a Tier 3 Shared Space (`Spaces/<id>`) cannot be shared by external link.

use serde::{Deserialize, Serialize};
use std::path::PathBuf;
use std::sync::Mutex;
use std::time::{SystemTime, UNIX_EPOCH};

const MAX_NAME: usize = 60;
const MAX_LINKS: usize = 2000;
const TOKEN_BYTES: usize = 24;

#[derive(Clone, Serialize, Deserialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Space {
    pub id: String,
    pub name: String,
    pub members: Vec<String>,
    #[serde(default)]
    pub managers: Vec<String>,
    pub made_by: String,
    pub created: u64,
}

impl Space {
    /// Whether `person` manages this space. For legacy `spaces.json` entries without an
    /// explicit `managers` list, the creator (`made_by`) is the manager while still a member.
    pub fn is_manager(&self, person: &str) -> bool {
        if !self.members.iter().any(|m| m == person) {
            return false;
        }
        if self.managers.is_empty() {
            self.made_by == person
        } else {
            self.managers.iter().any(|m| m == person)
        }
    }

    fn normalize_managers(&mut self) {
        if self.managers.is_empty() && !self.made_by.is_empty() && self.members.iter().any(|m| m == &self.made_by) {
            self.managers.push(self.made_by.clone());
        }
    }
}

/// Whether `path` points to or inside a Tier 3 Shared Space (`Spaces/<id>` / `spaces/<id>`).
/// Used to hard-block external share links on Shared Spaces.
pub fn is_space_path(path: &str) -> bool {
    let normalized = path.replace('\\', "/");
    let trimmed = normalized.trim_start_matches('/');
    let mut parts = trimmed.split('/');
    matches!(
        (parts.next(), parts.next()),
        (Some(top), Some(id)) if top.eq_ignore_ascii_case("Spaces") && !id.is_empty()
    )
}

#[derive(Clone, Serialize, Deserialize)]
#[serde(rename_all = "camelCase")]
struct StoredLink {
    /// SHA-256 of the token, hex.
    hash: String,
    /// Shown in the list, so a link can be ended without its token: its first characters.
    hint: String,
    /// The vault id it opens.
    id: String,
    made_by: String,
    created: u64,
    /// 0: until it is ended.
    ends: u64,
}

/// A share link as its maker sees it in their list. Never the token.
#[derive(Clone, Serialize, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LinkView {
    pub hint: String,
    pub id: String,
    pub created: u64,
    pub ends: u64,
}

#[derive(Default, Serialize, Deserialize)]
struct Kept {
    spaces: Vec<Space>,
    links: Vec<StoredLink>,
}

pub struct Spaces {
    file: PathBuf,
    kept: Mutex<Kept>,
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn sha256_hex(text: &str) -> String {
    use sha2::Digest;
    sha2::Sha256::digest(text.as_bytes()).iter().map(|b| format!("{b:02x}")).collect()
}

impl Spaces {
    pub fn open(file: PathBuf) -> Result<Self, String> {
        let mut kept: Kept = crate::read_optional_json(&file)?.unwrap_or_default();
        for space in &mut kept.spaces {
            space.normalize_managers();
        }
        Ok(Self { file, kept: Mutex::new(kept) })
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(kept).map_err(|_| "spaces could not be saved".to_string())?;
        if crate::write_if_changed(&self.file, &raw) { Ok(()) } else { Err("spaces could not be saved".into()) }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Kept>, String> {
        self.kept.lock().map_err(|_| "spaces are unavailable".to_string())
    }

    /// The space `id`, if there is one.
    pub fn get(&self, id: &str) -> Option<Space> {
        self.kept.lock().ok()?.spaces.iter().find(|s| s.id.eq_ignore_ascii_case(id)).cloned()
    }

    /// Whether `person` is in the space `id`.
    #[cfg(test)]
    pub fn is_member(&self, id: &str, person: &str) -> bool {
        self.get(id).is_some_and(|s| s.members.iter().any(|m| m == person))
    }

    /// Whether `person` manages the space `id` (may add or remove members).
    pub fn is_manager(&self, space_id: &str, person: &str) -> bool {
        self.get(space_id).is_some_and(|s| s.is_manager(person))
    }

    /// The spaces `person` is in.
    pub fn of(&self, person: &str) -> Vec<Space> {
        self.kept.lock().map(|k| k.spaces.iter().filter(|s| s.members.iter().any(|m| m == person)).cloned().collect()).unwrap_or_default()
    }

    /// Makes a space; its maker is always a member and its initial manager. `known` says whether a person exists.
    pub fn add(&self, name: &str, maker: &str, members: &[String], known: &dyn Fn(&str) -> bool) -> Result<Space, String> {
        let name = name.trim();
        let id = crate::people::slug(name);
        if id.is_empty() || name.chars().count() > MAX_NAME {
            return Err("a shared space needs a name of up to 60 letters".into());
        }
        let mut kept = self.lock()?;
        if kept.spaces.iter().any(|s| s.id == id) {
            return Err(format!("there is already a space called {name}"));
        }
        let mut all: Vec<String> = vec![maker.to_string()];
        for m in members {
            if !known(m) {
                return Err(format!("there is nobody called {m} on this box"));
            }
            if !all.contains(m) {
                all.push(m.clone());
            }
        }
        let space = Space {
            id,
            name: name.to_string(),
            members: all,
            managers: vec![maker.to_string()],
            made_by: maker.to_string(),
            created: now_ms(),
        };
        kept.spaces.push(space.clone());
        self.save(&kept)?;
        Ok(space)
    }

    /// A manager changes who is in the space. Managers stay in it; ordinary members cannot
    /// add or remove anyone.
    pub fn set_members(&self, id: &str, asker: &str, members: &[String], known: &dyn Fn(&str) -> bool) -> Result<Space, String> {
        let mut kept = self.lock()?;
        let space = kept.spaces.iter_mut().find(|s| s.id.eq_ignore_ascii_case(id)).ok_or("no such space")?;
        space.normalize_managers();
        if !space.is_manager(asker) {
            return Err("only a space manager can change its members".into());
        }
        let mut all = Vec::new();
        for m in &space.managers {
            if !all.contains(m) {
                all.push(m.clone());
            }
        }
        if !all.iter().any(|m| m == asker) {
            all.push(asker.to_string());
        }
        for m in members {
            if !known(m) {
                return Err(format!("there is nobody called {m} on this box"));
            }
            if !all.contains(m) {
                all.push(m.clone());
            }
        }
        space.members = all;
        let shown = space.clone();
        self.save(&kept)?;
        Ok(shown)
    }

    /// Purges a removed person from every space's `members` and `managers` lists.
    /// Returns `Ok(true)` if any space was updated.
    pub fn remove_member_everywhere(&self, person_id: &str) -> Result<bool, String> {
        let mut kept = self.lock()?;
        let mut changed = false;
        for space in &mut kept.spaces {
            space.normalize_managers();
            let before_members = space.members.len();
            space.members.retain(|m| m != person_id);
            let before_managers = space.managers.len();
            space.managers.retain(|m| m != person_id);
            if space.members.len() != before_members || space.managers.len() != before_managers {
                changed = true;
            }
        }
        if changed {
            self.save(&kept)?;
        }
        Ok(changed)
    }

    /// Takes a space off the list, when its folder is empty (checked by the caller).
    pub fn remove(&self, id: &str, asker: &str) -> Result<(), String> {
        let mut kept = self.lock()?;
        let space = kept.spaces.iter().find(|s| s.id.eq_ignore_ascii_case(id)).ok_or("no such space")?;
        if space.made_by != asker {
            return Err("only the person who made a space can delete it".into());
        }
        kept.spaces.retain(|s| !s.id.eq_ignore_ascii_case(id));
        self.save(&kept)
    }

    /// A new share link for the vault item `id`. Returns the token, shown once.
    /// Files inside Tier 3 Shared Spaces (`Spaces/<id>`) cannot be shared externally.
    pub fn share(&self, id: &str, maker: &str, days: u64) -> Result<String, String> {
        if is_space_path(id) {
            return Err("files in a shared space cannot be shared by external link".into());
        }
        let mut bytes = [0u8; TOKEN_BYTES];
        getrandom::fill(&mut bytes).map_err(|_| "no randomness".to_string())?;
        let token: String = bytes.iter().map(|b| format!("{b:02x}")).collect();
        let now = now_ms();
        let link = StoredLink { hash: sha256_hex(&token), hint: token[..6].to_string(), id: id.to_string(), made_by: maker.to_string(), created: now, ends: if days == 0 { 0 } else { now + days * 24 * 60 * 60 * 1000 } };
        let mut kept = self.lock()?;
        kept.links.retain(|l| l.ends == 0 || l.ends > now);
        if kept.links.len() >= MAX_LINKS {
            return Err("there are too many share links: end some first".into());
        }
        kept.links.push(link);
        self.save(&kept)?;
        Ok(token)
    }

    /// What a token opens, if it is a good link: (vault id, who made it).
    /// Any legacy link pointing inside a Tier 3 Shared Space is refused.
    pub fn opens(&self, token: &str) -> Option<(String, String)> {
        if token.len() != TOKEN_BYTES * 2 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let hash = sha256_hex(token);
        let now = now_ms();
        let kept = self.kept.lock().ok()?;
        kept.links
            .iter()
            .find(|l| l.hash == hash && (l.ends == 0 || l.ends > now) && !is_space_path(&l.id))
            .map(|l| (l.id.clone(), l.made_by.clone()))
    }

    /// The links `person` made, newest first.
    pub fn links_of(&self, person: &str) -> Vec<LinkView> {
        let now = now_ms();
        let mut out: Vec<LinkView> = self
            .kept
            .lock()
            .map(|k| k.links.iter().filter(|l| l.made_by == person && (l.ends == 0 || l.ends > now)).map(|l| LinkView { hint: l.hint.clone(), id: l.id.clone(), created: l.created, ends: l.ends }).collect())
            .unwrap_or_default();
        out.sort_by(|a, b| b.created.cmp(&a.created));
        out
    }

    /// Ends `person`'s links that start with `hint`. Returns how many ended.
    pub fn unshare(&self, hint: &str, person: &str) -> Result<usize, String> {
        let mut kept = self.lock()?;
        let before = kept.links.len();
        kept.links.retain(|l| !(l.made_by == person && l.hint == hint));
        let ended = before - kept.links.len();
        self.save(&kept)?;
        Ok(ended)
    }

    /// Links to `from` (or to a file in it) open the same file at `to` now, or end when `to`
    /// is None. Only those `carry` picks, by what follows `from` in their id ("" for `from`
    /// itself, "/a.jpg" for one in it). Who made each, and so who it opens for, is kept.
    pub fn moved_if(&self, from: &str, to: Option<&str>, carry: &dyn Fn(&str) -> bool) -> Result<(), String> {
        let under = |id: &str| id == from || id.strip_prefix(from).is_some_and(|rest| rest.starts_with('/'));
        let mut kept = self.lock()?;
        let mut links = Vec::with_capacity(kept.links.len());
        let mut changed = false;
        for mut link in kept.links.iter().cloned() {
            if under(&link.id) && carry(&link.id[from.len()..]) {
                changed = true;
                match to {
                    Some(to) => link.id = format!("{to}{}", &link.id[from.len()..]),
                    None => continue,
                }
            }
            links.push(link);
        }
        if changed {
            let next = Kept { spaces: kept.spaces.clone(), links };
            self.save(&next)?;
            *kept = next;
        }
        Ok(())
    }

    /// Ends every link someone made (their account was removed).
    pub fn unshare_all_of(&self, person: &str) -> Result<(), String> {
        let mut kept = self.lock()?;
        kept.links.retain(|l| l.made_by != person);
        self.save(&kept)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("castled-spaces-{}", crate::random_hex(6))).join("spaces.json")
    }

    #[test]
    fn a_space_is_its_members_and_only_managers_change_membership() {
        let file = scratch();
        let spaces = Spaces::open(file.clone()).unwrap();
        let known = |p: &str| ["owner", "mom", "wife", "guest"].contains(&p);
        let space = spaces.add("Family", "owner", &["mom".to_string()], &known).unwrap();
        assert_eq!(space.id, "family");
        assert_eq!(space.managers, vec!["owner".to_string()]);
        assert!(spaces.is_member("family", "owner") && spaces.is_member("family", "mom"));
        assert!(!spaces.is_member("family", "wife"));
        assert!(spaces.is_manager("family", "owner"));
        assert!(!spaces.is_manager("family", "mom"));
        assert!(!spaces.is_manager("family", "wife"));
        assert!(spaces.add("Bad", "owner", &["stranger".to_string()], &known).is_err());

        // Non-member (wife) and ordinary member (mom) CANNOT add a third member or remove the manager.
        assert!(spaces.set_members("family", "wife", &["wife".to_string()], &known).is_err());
        assert!(spaces.set_members("family", "mom", &["mom".to_string(), "guest".to_string()], &known).is_err());
        assert!(spaces.set_members("family", "mom", &["mom".to_string()], &known).is_err());
        assert_eq!(spaces.get("family").unwrap().members, vec!["owner".to_string(), "mom".to_string()]);

        // The manager (owner) can update members, and managers always stay in the space.
        let changed = spaces.set_members("family", "owner", &["mom".to_string(), "wife".to_string()], &known).unwrap();
        assert_eq!(changed.members, vec!["owner".to_string(), "mom".to_string(), "wife".to_string()]);
        assert_eq!(spaces.of("mom").len(), 1);
        assert_eq!(spaces.of("wife").len(), 1);

        // Kept across a restart; only the maker deletes it.
        let reopened = Spaces::open(file.clone()).unwrap();
        assert!(reopened.is_member("family", "mom"));
        assert!(reopened.is_manager("family", "owner"));
        assert!(!reopened.is_manager("family", "mom"));
        assert!(spaces.remove("family", "mom").is_err());
        spaces.remove("family", "owner").unwrap();
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn legacy_spaces_json_without_managers_defaults_to_made_by() {
        let file = scratch();
        std::fs::create_dir_all(file.parent().unwrap()).unwrap();
        std::fs::write(
            &file,
            r#"{"spaces":[{"id":"family","name":"Family","members":["owner","mom"],"madeBy":"owner","created":1}],"links":[]}"#,
        )
        .unwrap();
        let spaces = Spaces::open(file.clone()).unwrap();
        let known = |p: &str| ["owner", "mom", "third"].contains(&p);
        assert!(spaces.is_manager("family", "owner"));
        assert!(!spaces.is_manager("family", "mom"));
        assert_eq!(spaces.get("family").unwrap().managers, vec!["owner".to_string()]);
        // Mom still cannot add a third member on a legacy entry.
        assert!(spaces.set_members("family", "mom", &["mom".to_string(), "third".to_string()], &known).is_err());
        // Owner can manage it.
        let updated = spaces.set_members("family", "owner", &["mom".to_string(), "third".to_string()], &known).unwrap();
        assert_eq!(updated.members, vec!["owner".to_string(), "mom".to_string(), "third".to_string()]);
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn remove_member_everywhere_purges_members_and_managers() {
        let file = scratch();
        let spaces = Spaces::open(file.clone()).unwrap();
        let known = |p: &str| ["owner", "mom", "dad"].contains(&p);
        spaces.add("Family", "owner", &["mom".to_string(), "dad".to_string()], &known).unwrap();
        spaces.add("Mom Recipes", "mom", &["dad".to_string()], &known).unwrap();

        assert!(!spaces.remove_member_everywhere("nobody").unwrap());
        assert!(spaces.remove_member_everywhere("mom").unwrap());

        assert!(!spaces.is_member("family", "mom"));
        assert!(spaces.is_member("family", "dad"));
        assert!(!spaces.is_member("mom-recipes", "mom"));
        assert!(!spaces.is_manager("mom-recipes", "mom"));
        assert!(spaces.of("mom").is_empty());

        // Persisted across restart.
        let reopened = Spaces::open(file.clone()).unwrap();
        assert!(!reopened.is_member("family", "mom"));
        assert!(!reopened.is_manager("mom-recipes", "mom"));
        assert!(reopened.get("mom-recipes").unwrap().managers.is_empty());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn is_space_path_detects_tier3_spaces_and_blocks_external_share_links() {
        assert!(is_space_path("Spaces/family/photo.jpg"));
        assert!(is_space_path("spaces/family/photo.jpg"));
        assert!(is_space_path("SPACES/family"));
        assert!(is_space_path("/Spaces/family/nested/doc.pdf"));
        assert!(is_space_path("Spaces\\family\\doc.pdf"));
        assert!(!is_space_path("Spaces"));
        assert!(!is_space_path("Spaces/"));
        assert!(!is_space_path("Shared/trip/beach.jpg"));
        assert!(!is_space_path("shared/trip/beach.jpg"));
        assert!(!is_space_path("People/mom/Spaces/photo.jpg"));
        assert!(!is_space_path("Spaceship/photo.jpg"));

        let file = scratch();
        let spaces = Spaces::open(file.clone()).unwrap();
        assert!(spaces.share("Spaces/family/secret.jpg", "mom", 0).is_err());
        assert!(spaces.share("spaces/family/secret.jpg", "owner", 7).is_err());

        // Even a legacy stored link pointing into Spaces/<id> is refused by opens().
        let token = "a".repeat(TOKEN_BYTES * 2);
        {
            let mut kept = spaces.lock().unwrap();
            kept.links.push(StoredLink {
                hash: sha256_hex(&token),
                hint: token[..6].to_string(),
                id: "Spaces/family/legacy.jpg".to_string(),
                made_by: "owner".to_string(),
                created: now_ms(),
                ends: 0,
            });
        }
        assert!(spaces.opens(&token).is_none());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }

    #[test]
    fn a_share_link_opens_one_thing_until_it_is_ended_and_its_token_is_not_kept() {
        let file = scratch();
        let spaces = Spaces::open(file.clone()).unwrap();
        let token = spaces.share("Shared/trip/beach.jpg", "mom", 0).unwrap();
        assert_eq!(spaces.opens(&token), Some(("Shared/trip/beach.jpg".to_string(), "mom".to_string())));
        assert!(spaces.opens("00").is_none() && spaces.opens(&"0".repeat(48)).is_none());
        assert!(!std::fs::read_to_string(&file).unwrap().contains(&token));
        let mine = spaces.links_of("mom");
        assert_eq!(mine.len(), 1);
        assert!(spaces.links_of("owner").is_empty());
        assert_eq!(spaces.unshare(&mine[0].hint, "owner").unwrap(), 0, "only its maker ends it");
        assert_eq!(spaces.unshare(&mine[0].hint, "mom").unwrap(), 1);
        assert!(spaces.opens(&token).is_none());
        let _ = std::fs::remove_dir_all(file.parent().unwrap());
    }
}

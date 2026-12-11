//! Shared spaces and share links.
//!
//! A shared space is a folder, `Spaces/<id>/`, that opens for its members and nobody else:
//! the person who makes it picks who is in it (you and Mom, and not someone else), and an
//! admin who is not a member is refused like anyone (main.rs, `may_open`). Members may add
//! and remove members; whoever made it may delete it once it is empty.
//!
//! A share link opens one file for anyone who has the link and can reach the box, without
//! signing in. It names a random token; the box keeps only the token's SHA-256, what it
//! opens and who made it. Links end when their maker ends them, when they run out (if they
//! were given an end), or when the file is moved or gone. A file in an encrypted private
//! space cannot be shared: the link would have to carry the key.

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
    pub made_by: String,
    pub created: u64,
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
    pub fn open(file: PathBuf) -> Self {
        let kept = std::fs::read(&file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        Self { file, kept: Mutex::new(kept) }
    }

    fn save(&self, kept: &Kept) -> Result<(), String> {
        let raw = serde_json::to_vec_pretty(kept).map_err(|_| "spaces could not be saved".to_string())?;
        if crate::write_if_changed(&self.file, &raw) { Ok(()) } else { Err("spaces could not be saved".into()) }
    }

    fn lock(&self) -> Result<std::sync::MutexGuard<'_, Kept>, String> {
        self.kept.lock().map_err(|_| "spaces are unavailable".to_string())
    }

    /// The space `id`, if there is one.
    #[cfg(test)]
    pub fn get(&self, id: &str) -> Option<Space> {
        self.kept.lock().ok()?.spaces.iter().find(|s| s.id.eq_ignore_ascii_case(id)).cloned()
    }

    /// Whether `person` is in the space `id`.
    #[cfg(test)]
    pub fn is_member(&self, id: &str, person: &str) -> bool {
        self.get(id).is_some_and(|s| s.members.iter().any(|m| m == person))
    }

    /// The spaces `person` is in.
    pub fn of(&self, person: &str) -> Vec<Space> {
        self.kept.lock().map(|k| k.spaces.iter().filter(|s| s.members.iter().any(|m| m == person)).cloned().collect()).unwrap_or_default()
    }

    /// Makes a space; its maker is always a member. `known` says whether a person exists.
    pub fn add(&self, name: &str, maker: &str, members: &[String], known: &dyn Fn(&str) -> bool) -> Result<Space, String> {
        let name = name.trim();
        let id = crate::people::slug(name);
        if id.is_empty() || name.chars().count() > MAX_NAME {
            return Err("a shared space needs a name of up to 60 letters".into());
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
        let mut kept = self.lock()?;
        if kept.spaces.iter().any(|s| s.id == id) {
            return Err(format!("there is already a space called {name}"));
        }
        let space = Space { id, name: name.to_string(), members: all, made_by: maker.to_string(), created: now_ms() };
        kept.spaces.push(space.clone());
        self.save(&kept)?;
        Ok(space)
    }

    /// A member changes who is in the space. Its maker stays in it.
    pub fn set_members(&self, id: &str, asker: &str, members: &[String], known: &dyn Fn(&str) -> bool) -> Result<Space, String> {
        let mut kept = self.lock()?;
        let space = kept.spaces.iter_mut().find(|s| s.id == id).ok_or("no such space")?;
        if !space.members.iter().any(|m| m == asker) {
            return Err("only its members change a space".into());
        }
        let mut all = vec![space.made_by.clone()];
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

    /// Takes a space off the list, when its folder is empty (checked by the caller).
    pub fn remove(&self, id: &str, asker: &str) -> Result<(), String> {
        let mut kept = self.lock()?;
        let space = kept.spaces.iter().find(|s| s.id == id).ok_or("no such space")?;
        if space.made_by != asker {
            return Err("only the person who made a space can delete it".into());
        }
        kept.spaces.retain(|s| s.id != id);
        self.save(&kept)
    }

    /// A new share link for the vault item `id`. Returns the token, shown once.
    pub fn share(&self, id: &str, maker: &str, days: u64) -> Result<String, String> {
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
    pub fn opens(&self, token: &str) -> Option<(String, String)> {
        if token.len() != TOKEN_BYTES * 2 || !token.chars().all(|c| c.is_ascii_hexdigit()) {
            return None;
        }
        let hash = sha256_hex(token);
        let now = now_ms();
        let kept = self.kept.lock().ok()?;
        kept.links.iter().find(|l| l.hash == hash && (l.ends == 0 || l.ends > now)).map(|l| (l.id.clone(), l.made_by.clone()))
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
    pub fn unshare_all_of(&self, person: &str) {
        if let Ok(mut kept) = self.lock() {
            kept.links.retain(|l| l.made_by != person);
            let _ = self.save(&kept);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        std::env::temp_dir().join(format!("castled-spaces-{}", crate::random_hex(6))).join("spaces.json")
    }

    #[test]
    fn a_space_is_its_members_and_nobody_else() {
        let file = scratch();
        let spaces = Spaces::open(file.clone());
        let known = |p: &str| ["owner", "mom", "wife"].contains(&p);
        let space = spaces.add("Mom and me", "owner", &["mom".to_string()], &known).unwrap();
        assert_eq!(space.id, "mom-and-me");
        assert!(spaces.is_member("mom-and-me", "owner") && spaces.is_member("mom-and-me", "mom"));
        assert!(!spaces.is_member("mom-and-me", "wife"));
        assert!(spaces.add("Bad", "owner", &["stranger".to_string()], &known).is_err());
        // The wife cannot change it; a member can; the maker stays in it.
        assert!(spaces.set_members("mom-and-me", "wife", &["wife".to_string()], &known).is_err());
        let changed = spaces.set_members("mom-and-me", "mom", &["mom".to_string()], &known).unwrap();
        assert_eq!(changed.members, vec!["owner".to_string(), "mom".to_string()]);
        assert_eq!(spaces.of("mom").len(), 1);
        assert!(spaces.of("wife").is_empty());
        // Kept across a restart; only the maker deletes it.
        assert!(Spaces::open(file.clone()).is_member("mom-and-me", "mom"));
        assert!(spaces.remove("mom-and-me", "mom").is_err());
        spaces.remove("mom-and-me", "owner").unwrap();
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }

    #[test]
    fn a_share_link_opens_one_thing_until_it_is_ended_and_its_token_is_not_kept() {
        let file = scratch();
        let spaces = Spaces::open(file.clone());
        let token = spaces.share("Spaces/trip/beach.jpg", "mom", 0).unwrap();
        assert_eq!(spaces.opens(&token), Some(("Spaces/trip/beach.jpg".to_string(), "mom".to_string())));
        assert!(spaces.opens("00").is_none() && spaces.opens(&"0".repeat(48)).is_none());
        assert!(!std::fs::read_to_string(&file).unwrap().contains(&token));
        let mine = spaces.links_of("mom");
        assert_eq!(mine.len(), 1);
        assert!(spaces.links_of("owner").is_empty());
        assert_eq!(spaces.unshare(&mine[0].hint, "owner").unwrap(), 0, "only its maker ends it");
        assert_eq!(spaces.unshare(&mine[0].hint, "mom").unwrap(), 1);
        assert!(spaces.opens(&token).is_none());
        std::fs::remove_dir_all(file.parent().unwrap()).unwrap();
    }
}

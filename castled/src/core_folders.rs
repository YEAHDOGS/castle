//! A category is a merged listing. A child always names ONE source, even when two
//! sources contain the same name. No user id, mount path or home link comes from the client.
use super::*;
use std::fs;

#[cfg(test)]
mod tests;

pub const PREFIX: &str = "core:";
/// The 9 canonical personal roots shown in Storage.
/// `Photos` aliases physical `Pictures` on disk so existing files, stars, and trash never
/// break or duplicate. `App Data` is personal-only (never merged with Shared).
pub const KINDS: [&str; 9] = ["Documents", "Music", "Photos", "Videos", "Projects", "Games", "Devices", "Downloads", "App Data"];

fn is_valid_kind(kind: &str) -> bool {
    KINDS.contains(&kind) || kind == "Pictures"
}

fn physical_kind(kind: &str) -> &str {
    if kind == "Photos" { "Pictures" } else { kind }
}

fn is_personal_only(kind: &str) -> bool {
    kind == "App Data"
}

struct Source {
    tag: String,
    base: PathBuf,
    relative: String,
    shared: bool,
    private_vault: bool,
    storage_root: bool,
}

// Default destination first. When PR #13's storage root (`st.files.root()`) is active,
// Storage tiles resolve directly into `<root>/user/<folder>` and `<root>/shared` with no
// hardcoded drive/mount assumptions. When no storage root is set, legacy places + vault
// sources are used as a graceful fallback.
fn sources(st: &AppState, who: &Who) -> Vec<Source> {
    if let Some(storage_root) = st.files.root() {
        let mut out = Vec::new();
        if let Some(folder) = who.folder.clone().or_else(|| st.files.folder_of(&who.person)).filter(|f| valid_name(f)) {
            out.push(Source {
                tag: "mine".into(),
                base: storage_root.clone(),
                relative: format!("{}/{folder}", storage::USER_DIR),
                shared: false,
                private_vault: false,
                storage_root: true,
            });
        }
        out.push(Source {
            tag: "shared".into(),
            base: storage_root,
            relative: storage::SHARED_DIR.into(),
            shared: true,
            private_vault: false,
            storage_root: true,
        });
        return out;
    }
    sources_for(st, &who.person)
}

/// Every folder of its own a person called `id` would open as theirs: under the storage root
/// (when active), in the vault, on each drive, and on legacy places. A newcomer at the door
/// must not be given an id any of these already belongs to (door.rs `add_member`).
pub(crate) fn own_folders(st: &AppState, id: &str) -> Vec<PathBuf> {
    if let Some(storage_root) = st.files.root() {
        let mut out = Vec::new();
        let folder = st.files.folder_of(id).or_else(|| valid_name(id).then(|| id.to_string()));
        if let Some(folder) = folder {
            out.push(storage_root.join(storage::USER_DIR).join(folder));
        }
        out.push(st.root.join(PEOPLE_DIR).join(id));
        return out;
    }
    sources_for(st, id).into_iter().filter(|s| !s.shared).map(|s| s.base.join(s.relative)).collect()
}

/// The owner's own BIGSHIP folder's name (CASTLE_OWNER_FOLDER), when it is set.
pub(crate) fn owner_folder() -> Option<String> {
    std::env::var("CASTLE_OWNER_FOLDER").ok().filter(|f| !f.trim().is_empty())
}

fn sources_for(st: &AppState, person: &str) -> Vec<Source> {
    let mut out = Vec::new();
    let person = &person.to_string();
    if let Some(places) = &st.places {
        let root = &places.places;
        let owner = std::env::var("CASTLE_OWNER_FOLDER").unwrap_or_else(|_| people::OWNER.into());
        let mine = if person == people::OWNER { &owner } else { person };
        let mut drives = people_drives(st);
        for name in ["bigship", "ssd"] {
            let drive = root.join(name);
            if drive.is_dir() && !drives.contains(&drive) {
                drives.push(drive);
            }
        }
        for drive in drives {
            let Some(name) = drive.file_name().and_then(|s| s.to_str()) else { continue };
            let (tag, relative) = match name {
                "bigship" => {
                    if !valid_name(mine) || (person != people::OWNER && person.eq_ignore_ascii_case(&owner)) {
                        continue;
                    }
                    ("mine".to_string(), format!("bigship/Castle/user/{mine}"))
                }
                _ => {
                    let tag = if name == "ssd" { "fast".into() } else { format!("p{}", access::fingerprint(name)) };
                    (tag, format!("{name}/People/{person}"))
                }
            };
            out.push(Source { tag, base: root.clone(), relative, shared: false, private_vault: false, storage_root: false });
        }
        if root.join("bigship").is_dir() {
            out.push(Source { tag: "shared".into(), base: root.clone(), relative: "bigship/Castle/shared".into(), shared: true, private_vault: false, storage_root: false });
        }
    }
    out.push(Source { tag: "private".into(), base: st.root.clone(), relative: format!("People/{person}"), shared: false, private_vault: true, storage_root: false });
    out.push(Source { tag: "common".into(), base: st.root.clone(), relative: "Shared".into(), shared: true, private_vault: false, storage_root: false });
    out
}

fn parse(id: &str) -> ApiResult<(&str, Option<&str>, &str)> {
    let raw = id.strip_prefix(PREFIX).ok_or_else(|| ApiError::bad("invalid folder"))?;
    split_id(raw)?;
    let mut parts = raw.splitn(3, '/');
    let kind = parts.next().unwrap_or("");
    if !is_valid_kind(kind) {
        return Err(ApiError::bad("invalid folder"));
    }
    Ok((kind, parts.next(), parts.next().unwrap_or("")))
}

pub struct Location {
    pub id: String,
    pub path: PathBuf,
    pub key: Option<space::Key>,
    shared: bool,
    writable: bool,
}

fn refused() -> ApiError {
    ApiError(StatusCode::FORBIDDEN, NOT_GRANTED.into())
}

impl Source {
    fn locate(&self, st: &AppState, who: &Who, kind: &str, tail: &str) -> ApiResult<Location> {
        if self.shared && is_personal_only(kind) {
            return Err(refused());
        }
        if self.storage_root {
            root_ready(st)?;
        }
        // A grant for one *vault* subfolder never opens an identically named drive folder.
        let level = who.grants.as_ref().map_or(grants::Level::Write, |g| if self.shared { g.storage.shared } else { g.storage.home });
        let writable = level == grants::Level::Write;
        if level == grants::Level::None || (who.mode != grants::Mode::Read && !writable) {
            return Err(refused());
        }
        let key = if self.private_vault { space_key_for(who, &self.relative)? } else { None };
        let mut id = format!("{PREFIX}{kind}/{}", self.tag);
        let mut relative = join_id(&self.relative, physical_kind(kind));
        if !tail.is_empty() {
            id = join_id(&id, tail);
            relative = join_id(&relative, tail);
        }
        // Start above the mount, so even a link at Castle, user, shared or the category
        // itself fails the same check as a link inside a subfolder.
        let path = resolve(&self.base, &relative)?;
        if st.rules.kind_of(&path) == rules::Kind::System {
            return Err(refused());
        }
        Ok(Location { id, path, key, shared: self.shared, writable })
    }
}

pub fn locate(st: &AppState, who: &Who, id: &str) -> ApiResult<Location> {
    let (kind, tag, tail) = parse(id)?;
    sources(st, who).into_iter()
        .find(|s| tag.map_or(!s.shared, |t| t == s.tag))
        .ok_or_else(refused)?
        .locate(st, who, kind, tail)
}

impl Location {
    pub fn destination(&self, st: &AppState) -> ApiResult<()> {
        st.rules.may_add(&self.path)?;
        if parse(&self.id)?.2.is_empty() {
            fs::create_dir_all(&self.path)?;
        }
        if !self.path.is_dir() {
            return Err(ApiError::not_found());
        }
        Ok(())
    }

    pub fn node(&self, st: &AppState) -> ApiResult<Node> {
        let meta = fs::symlink_metadata(&self.path)?;
        self.describe(st, &self.id, &self.path, &meta)
    }

    fn describe(&self, st: &AppState, id: &str, path: &Path, meta: &fs::Metadata) -> ApiResult<Node> {
        if storage_link(meta) || (!meta.is_file() && !meta.is_dir()) {
            return Err(refused());
        }
        let rule = st.rules.kind_of(if meta.is_dir() { path } else { path.parent().unwrap() });
        if rule == rules::Kind::System {
            return Err(refused());
        }
        let mut node = describe_node(id, meta, rule);
        node.shared = self.shared;
        if !self.writable { node.rule = "sealed"; }
        if meta.is_file() && self.key.is_some() && space::is_sealed_file(path) {
            node.size = space::plain_len(node.size);
        }
        Ok(node)
    }
}

pub fn list(st: &AppState, who: &Who, id: &str) -> ApiResult<Vec<Node>> {
    let (kind, tag, tail) = parse(id)?;
    if st.files.root().is_some() {
        root_ready(st)?;
    }
    let mut nodes = Vec::new();
    let mut found = false;
    for source in sources(st, who) {
        if tag.is_some_and(|t| t != source.tag) {
            continue;
        }
        if tag.is_none() && source.shared && is_personal_only(kind) {
            continue;
        }
        let dir = match source.locate(st, who, kind, tail) {
            Ok(dir) => dir,
            Err(_) if tag.is_none() => continue,
            Err(e) => return Err(e),
        };
        found = true;
        let entries = match fs::read_dir(&dir.path) {
            Ok(entries) => entries,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound && tail.is_empty() => continue,
            Err(e) => return Err(e.into()),
        };
        for entry in entries {
            let entry = entry?;
            let Ok(name) = entry.file_name().into_string() else { continue };
            if !valid_name(&name) { continue; }
            let meta = entry.metadata()?;
            if let Ok(mut node) = dir.describe(st, &join_id(&dir.id, &name), &entry.path(), &meta) {
                node.parent_id = id.to_string();
                nodes.push(node);
            }
        }
    }
    if tag.is_some() && !found { return Err(refused()); }
    Ok(nodes)
}

pub fn rule(st: &AppState, who: &Who, id: &str) -> ApiResult<Json<serde_json::Value>> {
    let (_, tag, _) = parse(id)?;
    if tag.is_some() {
        let dir = locate(st, who, id)?;
        return Ok(rule_answer(if dir.writable { st.rules.kind_of(&dir.path) } else { rules::Kind::Sealed }));
    }
    // An aggregate has a personal upload destination and independent per-item change rules.
    let add = locate(st, who, id).is_ok_and(|d| d.writable && st.rules.kind_of(&d.path).adds());
    Ok(Json(serde_json::json!({ "rule": "open", "add": add, "change": true })))
}

pub fn mkdir(st: &AppState, who: &Who, parent: &str, name: &str) -> ApiResult<Node> {
    let dir = locate(st, who, parent)?;
    dir.destination(st)?;
    let id = join_id(&dir.id, &free_name(&dir.path, name));
    let child = locate(st, who, &id)?;
    fs::create_dir(&child.path)?;
    child.node(st)
}

// Moves between categories keep the original source (including Shared and encryption).
// A concrete destination must belong to that source too.
pub fn relocate(st: &AppState, who: &Who, id: &str, target: &str, name: &str) -> ApiResult<Node> {
    let (_, tag, tail) = parse(id)?;
    if tail.is_empty() || !valid_name(name) { return Err(refused()); }
    let src = item(st, who, id)?;
    let (kind, to, _) = parse(target)?;
    if to.is_some() && to != tag {
        return Err(ApiError::conflict("choose a folder in the same location"));
    }
    let target = if to.is_none() { format!("{PREFIX}{kind}/{}", tag.unwrap()) } else { target.to_string() };
    let dir = locate(st, who, &target)?;
    let dst = locate(st, who, &join_id(&dir.id, name))?;
    st.rules.may_change(&src.path)?;
    if dst.path.starts_with(&src.path) || dst.path.exists() {
        return Err(ApiError::conflict("choose another name or folder"));
    }
    dir.destination(st)?;
    fs::rename(&src.path, &dst.path)?;
    dst.node(st)
}

pub fn item(st: &AppState, who: &Who, id: &str) -> ApiResult<Location> {
    if parse(id)?.2.is_empty() { return Err(refused()); }
    let item = locate(st, who, id)?;
    let meta = fs::symlink_metadata(&item.path)?;
    if storage_link(&meta) || (!meta.is_file() && !meta.is_dir()) { return Err(refused()); }
    Ok(item)
}

/// Only the read handlers accepting virtual ids call this. Other vault operations (copy,
/// share, etc.) continue to reject ':' via split_id.
pub fn readable(st: &AppState, who: &Who, id: &str) -> ApiResult<(PathBuf, Option<space::Key>)> {
    if id.starts_with(PREFIX) {
        let loc = item(st, who, id)?;
        Ok((loc.path, loc.key))
    } else {
        Ok((resolve_for(st, who, id)?, space_key_for(who, id)?))
    }
}

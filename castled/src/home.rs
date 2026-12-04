//! Each person's home on the box: `/home/<name>`, the one place that gathers what is theirs,
//! wherever it physically lives. (homes.rs is something else: each person's open folder on
//! each drive, where their downloads land.)
//!
//! ```text
//! /home/sam/
//!   Documents/ Music/ Pictures/ Videos/ Games/ Projects/
//!       private -> that folder in their private Drive
//!       movies  -> /mount/bigship/Videos/Movies      a pin they added (Settings > Home)
//!   Devices/
//!       data -> /mount/data/People/sam              their folder on each drive; with
//!       bigship -> /mount/bigship                    Master allowed, the whole drive
//!   Downloads -> their Downloads on the fast drive
//!   Shared    -> what everyone on the box shares
//!   Spaces/<space> -> each shared space they are in
//!   Public, Inboxes -> the public trees (sites, drop folders): people who may have Master
//! ```
//!
//! **Only links.** A home holds links and the folders that group them. Castle never copies,
//! moves or deletes a file here: it adds its links, points a link of its own somewhere else
//! when it should lead elsewhere, and takes away a link of its own that is no longer theirs
//! (a space they left, a pin they removed). Anything else found in a home (a file, a folder,
//! a link someone else made) is left exactly as it is and reported.
//!
//! **A home Castle made, or none.** `.castle-home` in the folder says whose home it is and
//! which links and folders are Castle's. A folder that exists without it is taken only while
//! it is empty; one with anything in it (a Linux account's own home) is never touched.
//!
//! **A link opens nothing by itself.** What can be read through a link is what the folder it
//! leads to allows. The private links lead into an encrypted space: through the box's own
//! desktop they show sealed files (or nothing, while the kernel's encryption has it closed),
//! and only Castle opens them, for their person.
//!
//! `/home` is root's, so root makes the homes: `castled layout homes`, run as root before the
//! daemon starts (castle.service, ExecStartPre), makes each missing one and hands it to the
//! daemon's account. The daemon keeps the links in them (`reconcile`).

use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, BTreeSet};
use std::path::{Path, PathBuf};

/// In each home: whose it is, and which of the links and folders in it are Castle's.
pub const MARKER: &str = ".castle-home";
/// In the vault's own folder: each person's home name and pins.
pub const PINS_FILE: &str = "homes.json";
/// The folders every home has, and every private Drive gets, in this order.
pub const CATEGORIES: [&str; 6] = ["Documents", "Music", "Pictures", "Videos", "Games", "Projects"];
pub const DEVICES: &str = "Devices";
pub const SPACES: &str = "Spaces";
pub const DOWNLOADS: &str = "Downloads";
pub const SHARED: &str = "Shared";
pub const PUBLIC: &str = "Public";
pub const INBOXES: &str = "Inboxes";
/// Inside each category: the same folder in their private Drive.
pub const PRIVATE: &str = "private";

/// One link in a home: its name there ("Videos/private", "Shared") and where it leads.
#[derive(Clone, Debug, PartialEq)]
pub struct Link {
    pub name: String,
    pub target: PathBuf,
}

#[derive(Default, Serialize, Deserialize)]
struct Marker {
    person: String,
    #[serde(default)]
    links: Vec<String>,
    #[serde(default)]
    folders: Vec<String>,
}

/// What `reconcile` or `prepare` did, by name inside the home (or by home, for `prepare`).
#[derive(Default, Debug)]
pub struct Report {
    pub made: Vec<String>,
    pub kept: Vec<String>,
    pub removed: Vec<String>,
    /// Left as it was, with the reason.
    pub problems: Vec<(String, String)>,
}

/// One person's choices: the name of their home (the Owner's id is "owner"; their home can be
/// "sam") and the links they added, by name, to a full path on the box.
#[derive(Default, Clone, Debug, Serialize, Deserialize, PartialEq)]
pub struct Pins {
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub name: Option<String>,
    #[serde(default)]
    pub links: BTreeMap<String, String>,
}

pub fn read_pins(file: &Path) -> BTreeMap<String, Pins> {
    std::fs::read(file).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
}

/// Written whole, then put in place, so a crash leaves the old file or the new one.
pub fn write_pins(file: &Path, pins: &BTreeMap<String, Pins>) -> std::io::Result<()> {
    let raw = serde_json::to_vec_pretty(pins).map_err(std::io::Error::other)?;
    let tmp = file.with_extension("json.tmp");
    std::fs::write(&tmp, raw)?;
    std::fs::rename(&tmp, file)
}

/// One name in a home: letters, digits, `-`, `_` and `.` (not first), at most 40.
pub fn valid_part(part: &str) -> bool {
    !part.is_empty()
        && part.len() <= 40
        && !part.starts_with(['.', '-'])
        && part.chars().all(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.'))
        && part != ".."
}

/// A link's name: one name, or a folder and a name ("Videos/movies").
pub fn valid_link_name(name: &str) -> bool {
    let parts: Vec<&str> = name.split('/').collect();
    (1..=2).contains(&parts.len()) && parts.iter().all(|p| valid_part(p))
}

/// The folder a person's home is called: the name they chose when it is a plain lower-case
/// one, else their id.
pub fn folder_name(person: &str, pins: Option<&Pins>) -> String {
    pins.and_then(|p| p.name.as_deref())
        .filter(|n| crate::layout::valid_person(n) && valid_part(n))
        .unwrap_or(person)
        .to_string()
}

/// Everything a home should hold, before it is turned into links (`links`).
#[derive(Default, Debug, Clone)]
pub struct Plan {
    /// Their private Drive (the vault's `People/<id>`).
    pub private: Option<PathBuf>,
    pub shared: Option<PathBuf>,
    /// (space id, its folder) for each shared space they are in.
    pub spaces: Vec<(String, PathBuf)>,
    pub downloads: Option<PathBuf>,
    /// (drive name, what of it is theirs) for each drive.
    pub drives: Vec<(String, PathBuf)>,
    pub public: Option<PathBuf>,
    pub inboxes: Option<PathBuf>,
    /// Their own links, already checked to be theirs to make (main.rs, `pin_allowed`).
    pub pins: Vec<Link>,
}

/// The folders every home has, whatever is in them.
fn base_folders() -> impl Iterator<Item = &'static str> {
    CATEGORIES.iter().copied().chain([DEVICES, SPACES])
}

/// The links a plan makes, and the pins that cannot be made, with why. A pin may not take a
/// name Castle uses, nor sit inside one of Castle's links.
pub fn links(plan: &Plan) -> (Vec<Link>, Vec<(String, String)>) {
    let mut out: Vec<Link> = Vec::new();
    let mut add = |name: String, target: PathBuf| out.push(Link { name, target });
    if let Some(private) = &plan.private {
        for category in CATEGORIES {
            add(format!("{category}/{PRIVATE}"), private.join(category));
        }
    }
    for (name, path) in &plan.drives {
        if valid_part(name) {
            add(format!("{DEVICES}/{name}"), path.clone());
        }
    }
    if let Some(path) = &plan.downloads {
        add(DOWNLOADS.into(), path.clone());
    }
    if let Some(path) = &plan.shared {
        add(SHARED.into(), path.clone());
    }
    for (id, path) in &plan.spaces {
        if valid_part(id) {
            add(format!("{SPACES}/{id}"), path.clone());
        }
    }
    if let Some(path) = &plan.public {
        add(PUBLIC.into(), path.clone());
    }
    if let Some(path) = &plan.inboxes {
        add(INBOXES.into(), path.clone());
    }
    let taken: BTreeSet<String> = out.iter().map(|l| l.name.clone()).chain(base_folders().map(String::from)).collect();
    let reserved_tops: BTreeSet<&str> = [DOWNLOADS, SHARED, PUBLIC, INBOXES, SPACES, DEVICES].into_iter().collect();
    let mut refused = Vec::new();
    for pin in &plan.pins {
        let top = pin.name.split('/').next().unwrap_or("");
        let why = if !valid_link_name(&pin.name) {
            Some("is not a name a home takes (letters, digits, - _ . ; at most one folder)")
        } else if pin.name == MARKER {
            Some("is Castle's own")
        } else if taken.contains(&pin.name) || (pin.name.contains('/') && reserved_tops.contains(top)) || pin.name.ends_with(&format!("/{PRIVATE}")) {
            Some("is a name Castle uses in every home")
        } else if !pin.target.is_absolute() {
            Some("must lead to a full path")
        } else {
            None
        };
        match why {
            Some(why) => refused.push((pin.name.clone(), why.to_string())),
            None => {
                out.push(pin.clone());
            }
        }
    }
    (out, refused)
}

/// Whose home a folder is, by its marker: None for a folder Castle did not make.
pub fn home_person(home: &Path) -> Option<String> {
    read_marker(home).map(|m| m.person)
}

fn read_marker(home: &Path) -> Option<Marker> {
    std::fs::read(home.join(MARKER)).ok().and_then(|raw| serde_json::from_slice(&raw).ok())
}

fn write_marker(home: &Path, marker: &Marker) -> std::io::Result<()> {
    let raw = serde_json::to_vec_pretty(marker).map_err(std::io::Error::other)?;
    let tmp = home.join(format!("{MARKER}.tmp"));
    std::fs::write(&tmp, raw)?;
    std::fs::rename(&tmp, home.join(MARKER))
}

/// A folder of a home: only the daemon's account and its group may look in.
fn make_folder(path: &Path) -> std::io::Result<()> {
    std::fs::create_dir(path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(path, std::fs::Permissions::from_mode(0o750))?;
    }
    Ok(())
}

#[cfg(unix)]
fn make_link(target: &Path, at: &Path) -> std::io::Result<()> {
    std::os::unix::fs::symlink(target, at)
}

#[cfg(not(unix))]
fn make_link(_target: &Path, _at: &Path) -> std::io::Result<()> {
    Err(std::io::Error::new(std::io::ErrorKind::Unsupported, "homes are kept on a Linux box"))
}

/// Makes `home` hold exactly Castle's links for `person`, as `links` says, and leaves
/// everything else in it as it is. See the top of this file for what is touched and what not.
pub fn reconcile(home: &Path, person: &str, links: &[Link]) -> Report {
    let mut r = Report::default();
    let at = |name: &str| home.join(name);
    if cfg!(not(unix)) {
        r.problems.push((String::new(), "homes are kept on a Linux box".into()));
        return r;
    }
    match std::fs::symlink_metadata(home) {
        Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
        Ok(_) => {
            r.problems.push((String::new(), "is not a folder: left alone".into()));
            return r;
        }
        Err(_) => {
            if let Err(e) = make_folder(home) {
                r.problems.push((String::new(), format!("is not there and could not be made ({e}): root makes homes with castled layout homes")));
                return r;
            }
            r.made.push(String::new());
        }
    }
    let mut marker = match read_marker(home) {
        Some(m) if m.person == person => m,
        Some(m) => {
            r.problems.push((String::new(), format!("is {}'s home: left alone", m.person)));
            return r;
        }
        None => {
            let empty = std::fs::read_dir(home).map(|mut d| d.next().is_none()).unwrap_or(false);
            if !empty {
                r.problems.push((String::new(), "has things in it and Castle did not make it: left alone".into()));
                return r;
            }
            Marker { person: person.to_string(), ..Marker::default() }
        }
    };

    // The folders: every home's, then those the links sit in.
    let mut folders: Vec<String> = base_folders().map(String::from).collect();
    for link in links {
        if let Some((folder, _)) = link.name.split_once('/') {
            if !folders.iter().any(|f| f == folder) {
                folders.push(folder.to_string());
            }
        }
    }
    let mut blocked: BTreeSet<String> = BTreeSet::new();
    for folder in &folders {
        match std::fs::symlink_metadata(at(folder)) {
            Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => {}
            Ok(_) => {
                blocked.insert(folder.clone());
                r.problems.push((folder.clone(), "is not a folder: left alone, with what would go in it".into()));
            }
            Err(_) => match make_folder(&at(folder)) {
                Ok(()) => {
                    if !marker.folders.contains(folder) {
                        marker.folders.push(folder.clone());
                    }
                    r.made.push(folder.clone());
                }
                Err(e) => {
                    blocked.insert(folder.clone());
                    r.problems.push((folder.clone(), e.to_string()));
                }
            },
        }
    }

    // The links.
    let ours: BTreeSet<String> = marker.links.iter().cloned().collect();
    let mut now: Vec<String> = Vec::new();
    for link in links {
        if link.name.split_once('/').is_some_and(|(folder, _)| blocked.contains(folder)) {
            continue;
        }
        let path = at(&link.name);
        match std::fs::symlink_metadata(&path) {
            Err(_) => match make_link(&link.target, &path) {
                Ok(()) => {
                    r.made.push(link.name.clone());
                    now.push(link.name.clone());
                }
                Err(e) => r.problems.push((link.name.clone(), e.to_string())),
            },
            Ok(meta) if meta.file_type().is_symlink() => {
                if std::fs::read_link(&path).is_ok_and(|t| t == link.target) {
                    r.kept.push(link.name.clone());
                    now.push(link.name.clone());
                } else if ours.contains(&link.name) {
                    match std::fs::remove_file(&path).and_then(|()| make_link(&link.target, &path)) {
                        Ok(()) => {
                            r.made.push(link.name.clone());
                            now.push(link.name.clone());
                        }
                        Err(e) => r.problems.push((link.name.clone(), e.to_string())),
                    }
                } else {
                    r.problems.push((link.name.clone(), "a link Castle did not make is there: left alone".into()));
                }
            }
            Ok(_) => r.problems.push((link.name.clone(), "a file or folder is there: left alone".into())),
        }
    }

    // Castle's links that are no longer theirs, and Castle's folders left empty by them.
    let wanted: BTreeSet<&str> = links.iter().map(|l| l.name.as_str()).collect();
    for name in ours.iter().filter(|n| !wanted.contains(n.as_str())) {
        let path = at(name);
        if std::fs::symlink_metadata(&path).is_ok_and(|m| m.file_type().is_symlink()) {
            match std::fs::remove_file(&path) {
                Ok(()) => r.removed.push(name.clone()),
                Err(e) => {
                    r.problems.push((name.clone(), e.to_string()));
                    now.push(name.clone());
                }
            }
        }
    }
    marker.folders.retain(|folder| {
        if folders.contains(folder) {
            return true;
        }
        // Only an empty folder goes: anything put in it keeps it.
        let gone = std::fs::remove_dir(at(folder)).is_ok();
        if gone {
            r.removed.push(folder.clone());
        }
        !gone && at(folder).exists()
    });
    marker.links = now;
    if let Err(e) = write_marker(home, &marker) {
        r.problems.push((MARKER.into(), e.to_string()));
    }
    r
}

/// For root: makes each missing home in `homes` as (folder name, person), with its marker,
/// and gives both to `account` (uid, gid). A home that is there is left as it is.
pub fn prepare(homes: &Path, wanted: &[(String, String)], account: Option<(u32, u32)>) -> Report {
    let mut r = Report::default();
    for (folder, person) in wanted {
        if !valid_part(folder) || !crate::layout::valid_person(folder) {
            r.problems.push((folder.clone(), "is not a home's name".into()));
            continue;
        }
        let home = homes.join(folder);
        if std::fs::symlink_metadata(&home).is_ok() {
            r.kept.push(folder.clone());
            continue;
        }
        let made = make_folder(&home).and_then(|()| write_marker(&home, &Marker { person: person.clone(), ..Marker::default() }));
        let handed = made.and_then(|()| match account {
            #[cfg(unix)]
            Some((uid, gid)) => std::os::unix::fs::chown(&home, Some(uid), Some(gid)).and_then(|()| std::os::unix::fs::chown(home.join(MARKER), Some(uid), Some(gid))),
            _ => Ok(()),
        });
        match handed {
            Ok(()) => r.made.push(folder.clone()),
            Err(e) => r.problems.push((folder.clone(), e.to_string())),
        }
    }
    r
}

/// An account's uid and gid from /etc/passwd, for `prepare`.
pub fn account_ids(passwd: &str, name: &str) -> Option<(u32, u32)> {
    passwd.lines().find_map(|line| {
        let mut f = line.split(':');
        (f.next()? == name).then_some(())?;
        let _password = f.next()?;
        Some((f.next()?.parse().ok()?, f.next()?.parse().ok()?))
    })
}

/// `castled layout homes [--homes DIR] [--data VAULT] [--account NAME]`, run as root: makes
/// each person's missing home under DIR (default CASTLE_HOMES, else /home) and hands it to the
/// daemon's account (default castle). People and their home names are read from the vault the
/// daemon would use (its environment, the drive chosen for it), never written.
pub fn run(args: impl Iterator<Item = String>, vault_in_use: Option<PathBuf>) -> i32 {
    let mut homes = PathBuf::from(std::env::var("CASTLE_HOMES").unwrap_or_else(|_| "/home".into()));
    let mut data: Option<PathBuf> = vault_in_use;
    let mut account = "castle".to_string();
    let mut args = args;
    while let Some(flag) = args.next() {
        let Some(value) = args.next() else {
            eprintln!("castled layout homes: {flag} needs a value");
            return 2;
        };
        match flag.as_str() {
            "--homes" => homes = value.into(),
            "--data" => data = Some(value.into()),
            "--account" => account = value,
            _ => {
                eprintln!("castled layout homes [--homes DIR] --data VAULT [--account NAME]");
                return 2;
            }
        }
    }
    let Some(vault) = data else {
        eprintln!("castled layout homes: --data (the vault) is needed, to know who lives here");
        return 2;
    };
    let meta = vault.join(crate::META_DIR);
    let pins = read_pins(&meta.join(PINS_FILE));
    let people = crate::people::People::open(meta.join("people.json"));
    let wanted: Vec<(String, String)> = people.list().into_iter().map(|p| (folder_name(&p.id, pins.get(&p.id)), p.id)).collect();
    let ids = std::fs::read_to_string("/etc/passwd").ok().and_then(|p| account_ids(&p, &account));
    if ids.is_none() && cfg!(unix) {
        eprintln!("castled layout homes: no account called {account}");
        return 1;
    }
    let report = prepare(&homes, &wanted, ids);
    for name in &report.made {
        println!("made    {}", homes.join(name).display());
    }
    for (name, why) in &report.problems {
        println!("problem {}: {why}", homes.join(name).display());
    }
    i32::from(!report.problems.is_empty())
}

/// Makes the category folders in a private Drive where they are missing. Nothing else is
/// touched, and a space that is shut (the kernel's encryption closed) is simply skipped.
pub fn ensure_categories(private: &Path) {
    if !private.is_dir() {
        return;
    }
    for category in CATEGORIES {
        let _ = std::fs::create_dir(private.join(category));
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-home-{name}-{}", crate::random_hex(6)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().map(|p| crate::plain_path(&p)).unwrap()
    }

    #[test]
    fn names_and_plans() {
        for good in ["Videos", "movies", "Videos/movies", "tv-2026", "a.b_c"] {
            assert!(valid_link_name(good), "{good}");
        }
        for bad in ["", "..", ".castle-home", "a/b/c", "/abs", "a//b", "-x", "a b", "a\\b", "Videos/..", &"x".repeat(41)] {
            assert!(!valid_link_name(bad), "{bad:?}");
        }
        let pins = Pins { name: Some("sam".into()), links: BTreeMap::new() };
        assert_eq!(folder_name("owner", Some(&pins)), "sam");
        assert_eq!(folder_name("owner", None), "owner");
        for bad in ["Sam", "../x", "", "a/b"] {
            assert_eq!(folder_name("owner", Some(&Pins { name: Some(bad.into()), links: BTreeMap::new() })), "owner", "{bad:?}");
        }
        let plan = Plan {
            private: Some("/v/People/mom".into()),
            shared: Some("/v/Shared".into()),
            spaces: vec![("trip".into(), "/v/Spaces/trip".into()), ("../x".into(), "/etc".into())],
            downloads: Some("/mnt/ssd/People/mom/Downloads".into()),
            drives: vec![("ssd".into(), "/mnt/ssd/People/mom".into())],
            public: None,
            inboxes: None,
            pins: vec![
                Link { name: "Videos/movies".into(), target: std::env::temp_dir().join("bigship/Videos/Movies") },
                Link { name: "Shared".into(), target: "/etc".into() },
                Link { name: "Videos/private".into(), target: "/etc".into() },
                Link { name: "Spaces/x".into(), target: "/etc".into() },
                Link { name: "Devices/hdd".into(), target: "/etc".into() },
                Link { name: "Videos".into(), target: "/etc".into() },
                Link { name: "relative".into(), target: "etc".into() },
                Link { name: "../up".into(), target: "/etc".into() },
            ],
        };
        let (links, refused) = links(&plan);
        let names: Vec<&str> = links.iter().map(|l| l.name.as_str()).collect();
        assert!(names.contains(&"Documents/private") && names.contains(&"Projects/private") && names.contains(&"Devices/ssd"));
        assert!(names.contains(&"Spaces/trip") && !names.iter().any(|n| n.contains("..")));
        assert!(names.contains(&"Videos/movies") && names.contains(&"Downloads") && !names.contains(&"Public"));
        assert_eq!(refused.len(), 7, "{refused:?}");
        assert_eq!(links.iter().find(|l| l.name == "Videos/private").unwrap().target, PathBuf::from("/v/People/mom/Videos"));
        assert_eq!(account_ids("root:x:0:0::/root:/bin/bash\ncastle:x:968:968::/var/lib/castle:/usr/bin/nologin\n", "castle"), Some((968, 968)));
        assert_eq!(account_ids("castler:x:1:1::/:/bin/sh\n", "castle"), None);
    }

    #[cfg(unix)]
    #[test]
    fn a_home_holds_castles_links_and_leaves_everything_else_alone() {
        let top = scratch("links");
        let homes = top.join("home");
        std::fs::create_dir_all(&homes).unwrap();
        let private = top.join("vault/People/mom");
        std::fs::create_dir_all(&private).unwrap();
        ensure_categories(&private);
        assert!(private.join("Videos").is_dir() && private.join("Projects").is_dir());
        let bigship = top.join("mnt/bigship/Videos/Movies");
        std::fs::create_dir_all(&bigship).unwrap();
        let mut plan = Plan {
            private: Some(private.clone()),
            shared: Some(top.join("vault/Shared")),
            spaces: vec![("trip".into(), top.join("vault/Spaces/trip"))],
            pins: vec![Link { name: "Videos/movies".into(), target: bigship.clone() }],
            ..Plan::default()
        };
        // root made the home: it has only the marker.
        let made = prepare(&homes, &[("mom".into(), "mom".into())], None);
        assert_eq!(made.made, ["mom"]);
        let home = homes.join("mom");
        let first = reconcile(&home, "mom", &links(&plan).0);
        assert!(first.problems.is_empty(), "{:?}", first.problems);
        assert_eq!(std::fs::read_link(home.join("Videos/private")).unwrap(), private.join("Videos"));
        assert_eq!(std::fs::read_link(home.join("Videos/movies")).unwrap(), bigship);
        assert!(home.join("Devices").is_dir() && home.join("Spaces/trip").is_symlink());
        // Again: nothing changes.
        let again = reconcile(&home, "mom", &links(&plan).0);
        assert!(again.made.is_empty() && again.removed.is_empty() && again.problems.is_empty());
        // Something of hers in the home stays, whatever Castle does.
        std::fs::write(home.join("Videos/notes.txt"), "mine").unwrap();
        std::fs::create_dir(home.join("Stuff")).unwrap();
        // She left the space and dropped the pin: those links go, nothing else.
        plan.spaces.clear();
        plan.pins.clear();
        let after = reconcile(&home, "mom", &links(&plan).0);
        assert!(after.removed.contains(&"Spaces/trip".to_string()) && after.removed.contains(&"Videos/movies".to_string()));
        assert!(!home.join("Spaces/trip").exists() && home.join("Spaces").is_dir(), "every home keeps its Spaces folder");
        assert_eq!(std::fs::read_to_string(home.join("Videos/notes.txt")).unwrap(), "mine");
        assert!(home.join("Stuff").is_dir() && bigship.is_dir(), "a link's removal never touches what it led to");
        // A link someone else put where a new one of Castle's goes is left alone, and reported.
        std::os::unix::fs::symlink("/etc", home.join("Downloads")).unwrap();
        plan.downloads = Some(top.join("mnt/ssd/People/mom/Downloads"));
        let theirs = reconcile(&home, "mom", &links(&plan).0);
        assert!(theirs.problems.iter().any(|(n, _)| n == "Downloads"));
        assert_eq!(std::fs::read_link(home.join("Downloads")).unwrap(), PathBuf::from("/etc"));
        // One of Castle's own that someone pointed elsewhere is Castle's again.
        std::fs::remove_file(home.join("Shared")).unwrap();
        std::os::unix::fs::symlink("/etc", home.join("Shared")).unwrap();
        reconcile(&home, "mom", &links(&plan).0);
        assert_eq!(std::fs::read_link(home.join("Shared")).unwrap(), top.join("vault/Shared"));
        // Castle's own link that should lead elsewhere is pointed there.
        plan.private = Some(top.join("vault/People/mom2"));
        let moved = reconcile(&home, "mom", &links(&plan).0);
        assert!(moved.made.contains(&"Documents/private".to_string()));
        assert_eq!(std::fs::read_link(home.join("Documents/private")).unwrap(), top.join("vault/People/mom2/Documents"));
        let _ = std::fs::remove_dir_all(&top);
    }

    #[cfg(unix)]
    #[test]
    fn a_home_castle_did_not_make_is_never_touched() {
        let top = scratch("foreign");
        // A Linux account's own home, with its files.
        let theirs = top.join("alex");
        std::fs::create_dir_all(theirs.join(".config")).unwrap();
        let plan = Plan { shared: Some(top.join("Shared")), ..Plan::default() };
        let r = reconcile(&theirs, "owner", &links(&plan).0);
        assert!(!r.problems.is_empty() && !theirs.join(MARKER).exists() && !theirs.join("Shared").exists());
        // Someone else's home.
        let mom = top.join("mom");
        prepare(&top, &[("mom".into(), "mom".into())], None);
        let r = reconcile(&mom, "dad", &links(&plan).0);
        assert!(r.problems[0].1.contains("mom's home") && !mom.join("Shared").exists());
        // root never makes a home over anything, nor under a bad name.
        let r = prepare(&top, &[("alex".into(), "owner".into()), ("../etc".into(), "x".into()), ("Sam".into(), "owner".into())], None);
        assert!(r.made.is_empty() && r.kept == ["alex"] && r.problems.len() == 2);
        assert!(!theirs.join(MARKER).exists());
        // An empty folder that is there is taken.
        let empty = top.join("ana");
        std::fs::create_dir(&empty).unwrap();
        assert!(reconcile(&empty, "ana", &links(&plan).0).problems.is_empty() && empty.join("Shared").is_symlink());
        let _ = std::fs::remove_dir_all(&top);
    }
}

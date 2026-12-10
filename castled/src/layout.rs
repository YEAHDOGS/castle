//! Where a Castle box keeps things on its disks, and how those folders are made.
//!
//! ```text
//! /mount/<drive>/                 where the drives really are (--places): data, bigship, ...
//! /castle/                        on the data drive (a bind mount of /mount/data/castle)
//!   <person>/                     one per person, theirs alone, named as their home is
//!     files/                      their Drive: Documents Music Pictures Videos Games
//!                                 Projects Devices
//!     mail/                       their mail
//!     backups/gmail/<account>/    copies taken from their Gmail
//!     backups/devices/<device>/   their phones' and PCs' backups (Phoenix)
//!     wallet/                     ledger/ receipts/ insights/ exports/ (see wallet/mod.rs)
//!   shared/                       what people share with each other
//!   sites/                        websites the box serves: public, nothing private in it
//!   inboxes/                      where files sent in from outside land: public to write to
//! /opt/castle/                    the programs (bin/, web/); root's, read-only to the daemon
//! /var/lib/castle/                what the box keeps for itself
//!   config/ identity/ db/ mail/ sync/ secrets/ notify/ clones/ apps/ cache/
//! ```
//!
//! **People sit at the top of /castle**, beside the box's own trees. So the box's names
//! (`RESERVED`) are never a person's, and the rule for what is private is the other way
//! round: everything at the top of /castle is someone's own and closed, except the trees
//! named public or shared (`OPEN_TREES`). A person added a minute ago is closed before
//! anyone has listed them.
//!
//! `castled layout` makes the folders (see `run`), and a box started with `--layout` makes
//! them at start and for each person who is added. Making is all it does: it never moves,
//! renames, deletes or changes the permissions of anything that is already there, so it is
//! safe to run on a box that has data, and to run again.
//!
//! **What still lives where it did.** The vault the daemon serves (`--data`) is unchanged:
//! `People/<id>/` is a person's Drive today, `Shared/` is everyone's, and `.castle/` holds
//! the box's own files, encrypted spaces included. This layout is made beside it. `new_home`
//! says where each vault folder belongs in the layout, for the move that is still to be done
//! (by hand or by a later Castle, with the box stopped); nothing here does it.
//!
//! **Public and private stay apart.** `sites/` and `inboxes/` are the only public trees, and
//! `public_folder` gives out a folder in them only when it really is inside one: no link out,
//! no hidden name, no `..`. `is_private` says what the rest of the computer's view (host.rs)
//! must keep closed: every person's folder, and the box's secrets, identity and mail.

use std::path::{Path, PathBuf};

pub const DEFAULT_CASTLE: &str = "/castle";
pub const DEFAULT_VAR: &str = "/var/lib/castle";
pub const DEFAULT_OPT: &str = "/opt/castle";

pub const SHARED: &str = "shared";
pub const SITES: &str = "sites";
pub const INBOXES: &str = "inboxes";
/// A person's Drive, inside their folder.
pub const FILES: &str = "files";
/// The trees at the top of /castle that are not someone's own: everything else there is.
const OPEN_TREES: [&str; 3] = [SHARED, SITES, INBOXES];
/// Names at the top of /castle that are the box's, now or later, and never a person's.
pub const RESERVED: [&str; 8] = [SHARED, SITES, INBOXES, "spaces", "archive", "vaults", "lost+found", "public"];
/// Inside each person's folder. Each line is one folder to make, parents first.
const PERSON_DIRS: [&str; 17] = [
    FILES,
    "files/Documents",
    "files/Music",
    "files/Pictures",
    "files/Videos",
    "files/Games",
    "files/Projects",
    "files/Devices",
    "mail",
    "backups",
    "backups/gmail",
    "backups/devices",
    "wallet",
    "wallet/ledger",
    "wallet/receipts",
    "wallet/insights",
    "wallet/exports",
];
/// Under /var/lib/castle. The second is whether only the daemon's own account may look in.
const VAR_DIRS: [(&str, bool); 10] = [
    ("config", false),
    ("identity", true),
    ("db", false),
    ("mail", true),
    ("sync", false),
    ("secrets", true),
    ("notify", false),
    ("clones", false),
    ("apps", false),
    ("cache", false),
];
/// Under /opt/castle: the daemon and the app it serves, as the box's install already has them.
const OPT_DIRS: [&str; 2] = ["bin", "web"];

/// Who may look into a folder, as permission bits on a Unix box. Windows keeps its own.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Reach {
    /// The daemon's account only (0700): a person's vault, secrets, the box's identity.
    Own,
    /// The daemon's account and its group (2770): what people share.
    Group,
    /// The daemon's account writes, its group reads (0750): the box's own state.
    State,
    /// Anyone on the box may read (0755): programs, and the public trees.
    Open,
    /// Anyone may pass through to a folder they were given, nobody may list (0711): the top
    /// of the data drive, so `sites/` is reachable and nobody can list who has a folder.
    Pass,
}

impl Reach {
    // Windows keeps its own permissions: only a Unix box sets these.
    #[cfg_attr(not(unix), allow(dead_code))]
    pub fn mode(self) -> u32 {
        match self {
            Reach::Own => 0o700,
            Reach::Group => 0o2770,
            Reach::State => 0o750,
            Reach::Open => 0o755,
            Reach::Pass => 0o711,
        }
    }
}

/// One folder of the layout.
#[derive(Clone, PartialEq, Debug)]
pub struct Dir {
    pub path: PathBuf,
    pub reach: Reach,
}

#[derive(Clone, PartialEq, Debug)]
pub struct Layout {
    pub castle: PathBuf,
    pub var: PathBuf,
    pub opt: PathBuf,
}

/// What `provision` did, folder by folder.
#[derive(Default, Debug, PartialEq)]
pub struct Report {
    pub made: Vec<PathBuf>,
    pub there: Vec<PathBuf>,
    /// A folder that could not be made, or a path that is something else (a file, a link),
    /// with the reason. Nothing was changed there.
    pub problems: Vec<(PathBuf, String)>,
}

/// A person's folder name: an id as people.rs makes them ("mom", "ana-maria") or the name
/// they chose for their home, never one of the box's own (`RESERVED`), nor anything that
/// could name another folder.
pub fn valid_person(id: &str) -> bool {
    !id.is_empty() && crate::people::slug(id) == id && !RESERVED.contains(&id)
}

/// Whether `path` is `dir` or inside it, comparing whole names (so "vaults2" is not in "vaults").
fn within(path: &Path, dir: &Path) -> bool {
    path.starts_with(dir)
}

/// Where a path really leads once links are followed; the path itself where nothing exists yet.
fn real(path: &Path) -> PathBuf {
    crate::host::Host::real(path)
}

impl Layout {
    pub fn new(castle: impl Into<PathBuf>, var: impl Into<PathBuf>, opt: impl Into<PathBuf>) -> Self {
        Self { castle: castle.into(), var: var.into(), opt: opt.into() }
    }

    /// A person's folder (by its name: their home's), or None for a name that is not one.
    pub fn vault(&self, person: &str) -> Option<PathBuf> {
        valid_person(person).then(|| self.castle.join(person))
    }

    pub fn shared(&self) -> PathBuf {
        self.castle.join(SHARED)
    }

    pub fn sites(&self) -> PathBuf {
        self.castle.join(SITES)
    }

    pub fn inboxes(&self) -> PathBuf {
        self.castle.join(INBOXES)
    }

    /// Every folder of the layout, parents before children, with the people given.
    pub fn plan(&self, people: &[String]) -> Vec<Dir> {
        let dir = |path: PathBuf, reach: Reach| Dir { path, reach };
        let mut out = vec![
            dir(self.castle.clone(), Reach::Pass),
            dir(self.shared(), Reach::Group),
            dir(self.sites(), Reach::Open),
            dir(self.inboxes(), Reach::Open),
        ];
        for person in people.iter().filter(|p| valid_person(p)) {
            let vault = self.castle.join(person);
            out.push(dir(vault.clone(), Reach::Own));
            out.extend(PERSON_DIRS.iter().map(|d| dir(vault.join(d), Reach::Own)));
        }
        out.push(dir(self.var.clone(), Reach::State));
        out.extend(VAR_DIRS.iter().map(|(d, own)| dir(self.var.join(d), if *own { Reach::Own } else { Reach::State })));
        out.push(dir(self.opt.clone(), Reach::Open));
        out.extend(OPT_DIRS.iter().map(|d| dir(self.opt.join(d), Reach::Open)));
        out
    }

    /// Makes the folders that are missing; with `dry` only says what it would do. A folder
    /// that is there is left exactly as it is, permissions included. A path that is a file or
    /// a link is reported and left alone, with everything under it.
    pub fn provision(&self, people: &[String], dry: bool) -> Report {
        let mut report = Report::default();
        for person in people.iter().filter(|p| !valid_person(p)) {
            report.problems.push((self.castle.join(person), "not a person's name, or one of the box's own: no folder was made".into()));
        }
        // Folders that could not be made or are something else: nothing is made under them.
        let mut blocked: Vec<PathBuf> = Vec::new();
        for dir in self.plan(people) {
            if blocked.iter().any(|bad| within(&dir.path, bad)) {
                continue;
            }
            let problem = match std::fs::symlink_metadata(&dir.path) {
                Ok(meta) if meta.file_type().is_symlink() => Some("is a link: Castle makes no folders through a link".to_string()),
                Ok(meta) if meta.is_dir() => {
                    report.there.push(dir.path.clone());
                    None
                }
                Ok(_) => Some("is a file, not a folder".to_string()),
                Err(_) if dry => {
                    report.made.push(dir.path.clone());
                    None
                }
                Err(_) => match make(&dir) {
                    Ok(()) => {
                        report.made.push(dir.path.clone());
                        None
                    }
                    Err(e) => Some(e.to_string()),
                },
            };
            if let Some(why) = problem {
                blocked.push(dir.path.clone());
                report.problems.push((dir.path, why));
            }
        }
        report
    }

    /// Makes one person's vault folders (and nothing else). For when someone is added.
    pub fn provision_person(&self, person: &str) -> Report {
        let mut report = Report::default();
        let Some(vault) = self.vault(person) else {
            report.problems.push((self.castle.join(person), "not a person's name, or one of the box's own: no folder was made".into()));
            return report;
        };
        // Only where the layout itself is there: a box whose data drive is not mounted (an
        // empty /castle mount point) gets no one's folder made on the disk underneath.
        if !self.shared().is_dir() {
            report.problems.push((self.shared(), "is not there (is the drive mounted? run: castled layout)".into()));
            return report;
        }
        for path in std::iter::once(vault.clone()).chain(PERSON_DIRS.iter().map(|d| vault.join(d))) {
            let dir = Dir { path, reach: Reach::Own };
            match std::fs::symlink_metadata(&dir.path) {
                Ok(meta) if meta.is_dir() && !meta.file_type().is_symlink() => report.there.push(dir.path),
                Ok(_) => {
                    report.problems.push((dir.path, "is a file or a link, not a folder".into()));
                    break;
                }
                Err(_) => match make(&dir) {
                    Ok(()) => report.made.push(dir.path),
                    Err(e) => {
                        report.problems.push((dir.path, e.to_string()));
                        break;
                    }
                },
            }
        }
        report
    }

    /// Whether `path` is somewhere only its owner or the box itself may read: anything at the
    /// top of /castle but the open trees (so every person's folder, listed or not), and the
    /// box's secrets, identity and mail. By the path as written and by where links lead (a
    /// data drive is often reached through a link or a mount with another name).
    pub fn is_private(&self, path: &Path) -> bool {
        let led = real(path);
        let tops = [self.castle.clone(), real(&self.castle)];
        for p in [path, led.as_path()] {
            for top in &tops {
                if let Ok(rest) = p.strip_prefix(top) {
                    if let Some(first) = rest.components().next() {
                        let name = first.as_os_str().to_string_lossy();
                        if !OPEN_TREES.iter().any(|t| name.eq_ignore_ascii_case(t)) {
                            return true;
                        }
                    }
                }
            }
        }
        VAR_DIRS.iter().filter(|(_, own)| *own).map(|(d, _)| self.var.join(d)).any(|dir| within(path, &dir) || within(&led, &dir) || within(&led, &real(&dir)))
    }

    /// Whether `path` holds something `is_private` answers for: the top of /castle (or what
    /// holds it), or what holds one of the box's own folders. Copied whole, it would carry
    /// them along.
    pub fn holds_private(&self, path: &Path) -> bool {
        let led = real(path);
        let mut inside = vec![self.castle.clone(), real(&self.castle)];
        for dir in VAR_DIRS.iter().filter(|(_, own)| *own).map(|(d, _)| self.var.join(d)) {
            inside.push(real(&dir));
            inside.push(dir);
        }
        inside.iter().any(|p| within(p, path) || within(p, &led))
    }

    /// A folder inside one of the public trees (`sites` or `inboxes`), named as the vault names
    /// things ("recipes", "blog/2026"). Refused unless it is really in there: every name must
    /// be a plain one (no dot names, no `..`), no link may be on the way, and where it leads
    /// must still be inside the tree and outside everything private.
    pub fn public_folder(&self, tree: &str, id: &str) -> Result<PathBuf, String> {
        let root = match tree {
            SITES => self.sites(),
            INBOXES => self.inboxes(),
            _ => return Err("that is not a public folder".into()),
        };
        if id.is_empty() {
            return Err("name a folder inside it, not the whole of it".into());
        }
        let path = crate::resolve(&root, id).map_err(|_| "that is not a folder there".to_string())?;
        let led = real(&path);
        if !within(&led, &real(&root)) || self.is_private(&path) {
            return Err("that leads outside the public folder".into());
        }
        Ok(path)
    }

    /// Where a folder of today's vault belongs in this layout: `People/<id>/...` is that
    /// person's `files` (under their folder name, which the caller gives for the id),
    /// `Shared/...` is `shared`. None for everything else (a shared space with chosen members
    /// and administrative folders have no place in it yet).
    pub fn new_home(&self, vault_id: &str) -> Option<PathBuf> {
        let mut parts = vault_id.split('/');
        let top = parts.next()?;
        let mut path = if top == crate::PEOPLE_DIR {
            self.vault(parts.next()?)?.join(FILES)
        } else if top == crate::SHARED_DIR {
            self.shared()
        } else {
            return None;
        };
        for part in parts {
            if !crate::valid_name(part) {
                return None;
            }
            path.push(part);
        }
        Some(path)
    }
}

/// Makes one folder with its permissions. Its parent must be there: the plan lists parents
/// first, and a parent that could not be made stops its children.
fn make(dir: &Dir) -> std::io::Result<()> {
    std::fs::create_dir(&dir.path)?;
    #[cfg(unix)]
    {
        use std::os::unix::fs::PermissionsExt;
        std::fs::set_permissions(&dir.path, std::fs::Permissions::from_mode(dir.reach.mode()))?;
    }
    Ok(())
}

/// `castled layout [--castle DIR] [--var DIR] [--opt DIR] [--data VAULT] [--person ID]... [--check]`
///
/// Makes the layout's folders. People are the ones in the vault named by `--data` (read,
/// never written) plus each `--person`. `--check` changes nothing and says what is missing.
/// Run it as the account the daemon runs as, after root has made and handed over the three
/// tops (see os/tools/castle/box/README.md). Exit code: 0 when everything is there, 1 when
/// something could not be made or is in the way, 2 for a bad command line.
pub fn run(args: impl Iterator<Item = String>) -> i32 {
    let mut layout = Layout::new(
        std::env::var("CASTLE_LAYOUT_ROOT").unwrap_or_else(|_| DEFAULT_CASTLE.into()),
        std::env::var("CASTLE_VAR_DIR").unwrap_or_else(|_| DEFAULT_VAR.into()),
        std::env::var("CASTLE_OPT_DIR").unwrap_or_else(|_| DEFAULT_OPT.into()),
    );
    let mut people: Vec<String> = Vec::new();
    let mut data: Option<PathBuf> = None;
    let mut check = false;
    let mut args = args;
    while let Some(flag) = args.next() {
        if flag == "--check" {
            check = true;
            continue;
        }
        let Some(value) = args.next() else {
            eprintln!("castled layout: {flag} needs a value");
            return 2;
        };
        match flag.as_str() {
            "--castle" => layout.castle = value.into(),
            "--var" => layout.var = value.into(),
            "--opt" => layout.opt = value.into(),
            "--data" => data = Some(value.into()),
            "--person" => people.push(value),
            _ => {
                eprintln!("castled layout [--castle DIR] [--var DIR] [--opt DIR] [--data VAULT] [--person ID]... [--check]");
                return 2;
            }
        }
    }
    if let Some(vault) = &data {
        let file = vault.join(crate::META_DIR).join("people.json");
        if !file.is_file() {
            eprintln!("castled layout: no people file at {}", file.display());
            return 1;
        }
        // Each person's folder is named as their home is (home.rs): the Owner's "owner" can be "sam".
        let pins = crate::home::read_pins(&vault.join(crate::META_DIR).join(crate::home::PINS_FILE));
        for person in crate::people::People::open(file).list() {
            let name = crate::home::folder_name(&person.id, pins.get(&person.id));
            if !people.contains(&name) {
                people.push(name);
            }
        }
    }
    let report = layout.provision(&people, check);
    for path in &report.made {
        println!("{} {}", if check { "missing" } else { "made   " }, path.display());
    }
    for (path, why) in &report.problems {
        println!("problem {}: {why}", path.display());
    }
    println!(
        "{} there, {} {}, {} in the way or refused",
        report.there.len(),
        report.made.len(),
        if check { "missing" } else { "made" },
        report.problems.len()
    );
    if data.is_some() {
        // Where today's vault folders belong, for the move that is still to be done by hand.
        println!("The vault's own folders were not touched. They stay where they are until they are moved:");
        let places = people.iter().map(|p| format!("{}/{p}", crate::PEOPLE_DIR)).chain(std::iter::once(crate::SHARED_DIR.to_string()));
        for id in places {
            if let Some(home) = layout.new_home(&id) {
                println!("  {id} belongs at {}", home.display());
            }
        }
    }
    i32::from(!report.problems.is_empty() || (check && !report.made.is_empty()))
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castle-layout-{name}-{}", crate::random_hex(6)));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        dir.canonicalize().map(|p| crate::plain_path(&p)).unwrap()
    }

    fn layout(top: &Path) -> Layout {
        Layout::new(top.join("castle"), top.join("var/lib/castle"), top.join("opt/castle"))
    }

    #[test]
    fn the_whole_layout_is_made_once_and_left_alone_after() {
        let top = scratch("whole");
        std::fs::create_dir_all(top.join("var/lib")).unwrap();
        std::fs::create_dir_all(top.join("opt")).unwrap();
        let l = layout(&top);
        let people = vec!["owner".to_string(), "mom".to_string()];
        // Looking first changes nothing.
        let looked = l.provision(&people, true);
        assert!(looked.there.is_empty() && looked.problems.is_empty() && !l.castle.exists());
        let made = l.provision(&people, false);
        assert!(made.problems.is_empty(), "{:?}", made.problems);
        for dir in [
            "castle/owner/files/Documents",
            "castle/owner/files/Devices",
            "castle/owner/mail",
            "castle/owner/backups/gmail",
            "castle/owner/backups/devices",
            "castle/owner/wallet/ledger",
            "castle/owner/wallet/exports",
            "castle/mom/files/Videos",
            "castle/mom/backups/gmail",
            "castle/shared",
            "castle/sites",
            "castle/inboxes",
            "opt/castle/bin",
            "opt/castle/web",
        ] {
            assert!(top.join(dir).is_dir(), "{dir} was not made");
        }
        for dir in ["config", "identity", "db", "mail", "sync", "secrets", "notify", "clones", "apps", "cache"] {
            assert!(l.var.join(dir).is_dir(), "{dir} was not made");
        }
        // What is in it stays, and a second run makes nothing.
        std::fs::write(top.join("castle/mom/files/letter.txt"), "hers").unwrap();
        let again = l.provision(&people, false);
        assert!(again.made.is_empty() && again.problems.is_empty());
        assert_eq!(again.there.len(), made.made.len());
        assert_eq!(std::fs::read_to_string(top.join("castle/mom/files/letter.txt")).unwrap(), "hers");
        // A person added later gets their vault, and only that.
        let dad = l.provision_person("dad");
        assert_eq!(dad.made.len(), 1 + PERSON_DIRS.len());
        assert!(top.join("castle/dad/backups/gmail").is_dir() && top.join("castle/dad/files/Projects").is_dir());
        assert!(l.provision_person("dad").made.is_empty());
        let _ = std::fs::remove_dir_all(&top);
    }

    #[cfg(unix)]
    #[test]
    fn vaults_and_secrets_are_closed_to_everyone_else_and_sites_are_open() {
        use std::os::unix::fs::PermissionsExt;
        let top = scratch("modes");
        std::fs::create_dir_all(top.join("var/lib")).unwrap();
        std::fs::create_dir_all(top.join("opt")).unwrap();
        let l = layout(&top);
        assert!(l.provision(&["mom".to_string()], false).problems.is_empty());
        let mode = |p: PathBuf| std::fs::metadata(p).unwrap().permissions().mode() & 0o7777;
        assert_eq!(mode(l.castle.join("mom")), 0o700);
        assert_eq!(mode(l.castle.join("mom/files/Documents")), 0o700);
        assert_eq!(mode(l.var.join("secrets")), 0o700);
        assert_eq!(mode(l.var.join("identity")), 0o700);
        assert_eq!(mode(l.sites()), 0o755);
        assert_eq!(mode(l.shared()), 0o2770);
        assert_eq!(mode(l.castle.clone()), 0o711);
        // A folder that was there keeps the permissions it had.
        std::fs::set_permissions(l.var.join("cache"), std::fs::Permissions::from_mode(0o700)).unwrap();
        l.provision(&["mom".to_string()], false);
        assert_eq!(mode(l.var.join("cache")), 0o700);
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn nothing_is_made_for_a_bad_name_or_through_something_in_the_way() {
        let top = scratch("refused");
        std::fs::create_dir_all(top.join("var/lib")).unwrap();
        std::fs::create_dir_all(top.join("opt")).unwrap();
        let l = layout(&top);
        for bad in ["", "..", "../x", "a/b", ".hidden", "Mom", "mom ", "shared", "sites", "inboxes", "spaces", "archive"] {
            assert!(l.vault(bad).is_none(), "{bad:?} must not name a vault");
            assert!(!l.provision_person(bad).problems.is_empty());
        }
        let report = l.provision(&["../escape".to_string(), "mom".to_string()], false);
        assert_eq!(report.problems.len(), 1);
        assert!(!top.join("castle/escape").exists() && !top.join("escape").exists());
        assert!(l.castle.join("mom/files").is_dir());
        // A file where a folder belongs: reported, left as it is, and nothing made under it.
        let top2 = scratch("in-the-way");
        std::fs::create_dir_all(top2.join("var/lib")).unwrap();
        std::fs::create_dir_all(top2.join("opt")).unwrap();
        let l2 = layout(&top2);
        std::fs::create_dir_all(&l2.castle).unwrap();
        std::fs::write(l2.castle.join("mom"), "not a folder").unwrap();
        let report = l2.provision(&["mom".to_string()], false);
        assert!(report.problems.iter().any(|(p, _)| *p == l2.castle.join("mom")));
        assert_eq!(std::fs::read_to_string(l2.castle.join("mom")).unwrap(), "not a folder");
        assert!(l2.shared().is_dir(), "the rest is still made");
        // With no data drive there, a new person's vault is not made on the disk underneath.
        let l3 = layout(&scratch("unmounted"));
        assert!(!l3.provision_person("mom").problems.is_empty() && !l3.castle.exists());
        let _ = std::fs::remove_dir_all(&top);
        let _ = std::fs::remove_dir_all(&top2);
    }

    #[test]
    fn public_folders_never_reach_private_ones() {
        let top = scratch("public");
        std::fs::create_dir_all(top.join("var/lib")).unwrap();
        std::fs::create_dir_all(top.join("opt")).unwrap();
        let l = layout(&top);
        l.provision(&["mom".to_string()], false);
        std::fs::create_dir_all(l.sites().join("recipes")).unwrap();
        assert_eq!(l.public_folder(SITES, "recipes").unwrap(), l.sites().join("recipes"));
        assert!(l.public_folder(INBOXES, "drop").is_ok(), "a folder not made yet is still inside");
        for bad in ["", "..", "../mom/files", "recipes/../../mom", ".castle", "a\\b"] {
            assert!(l.public_folder(SITES, bad).is_err(), "{bad:?} must be refused");
        }
        assert!(l.public_folder("mom", "files").is_err());
        assert!(l.public_folder("shared", "x").is_err());
        // What is private, by any spelling that leads there.
        assert!(l.is_private(&l.castle.join("mom")));
        assert!(l.is_private(&l.castle.join("mom/files/letter.txt")));
        // Someone added a minute ago, never listed anywhere: closed all the same.
        assert!(l.is_private(&l.castle.join("newcomer/files")));
        assert!(!l.is_private(&l.castle), "the top itself is only passed through");
        assert!(l.is_private(&l.var.join("secrets/key")));
        assert!(l.is_private(&l.var.join("identity")));
        assert!(!l.is_private(&l.sites().join("recipes")));
        assert!(!l.is_private(&l.shared()));
        assert!(!l.is_private(&l.inboxes().join("wedding")));
        assert!(!l.is_private(&l.var.join("cache")));
        #[cfg(unix)]
        {
            // A link planted in a site that points into someone's vault is refused, never followed.
            std::os::unix::fs::symlink(l.castle.join("mom/files"), l.sites().join("leak")).unwrap();
            assert!(l.public_folder(SITES, "leak").is_err());
            assert!(l.public_folder(SITES, "leak/letter.txt").is_err());
            assert!(l.is_private(&l.sites().join("leak")));
        }
        let _ = std::fs::remove_dir_all(&top);
    }

    #[test]
    fn todays_vault_folders_have_a_place_in_the_layout() {
        let l = Layout::new("/castle", "/var/lib/castle", "/opt/castle");
        assert_eq!(l.new_home("People/mom"), Some(PathBuf::from("/castle/mom/files")));
        assert_eq!(l.new_home("People/mom/Photos/a.jpg"), Some(PathBuf::from("/castle/mom/files/Photos/a.jpg")));
        assert_eq!(l.new_home("Shared/trip"), Some(PathBuf::from("/castle/shared/trip")));
        for none in ["", "People", "People/../x", "People/mom/../../x", "Spaces/us", "Projects/x", "People/Mom/x"] {
            assert_eq!(l.new_home(none), None, "{none:?}");
        }
    }
}

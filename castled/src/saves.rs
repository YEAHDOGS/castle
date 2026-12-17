//! Save data for the Arcade: finds every save file the emulators have written, ties each to
//! its game, and keeps every version it has ever seen so any of them can be put back.
//!
//! Finding and recording only read the games folder. Versions are kept in the vault, not on
//! the games drive: `objects/<sha256>` holds each distinct file once, and `journal.jsonl`
//! lists every version in order. A version's name is its fingerprint, so a stored version
//! that was altered no longer matches its name.
//!
//! Putting a version back, and taking in a save made on another computer (`receive`, for
//! arcade_here.rs), are the only things here that write to the games folder. Each replaces
//! that single save file, and records what was there first.
//!
//! RetroArch is set to sort saves by core, so the layout read is
//! `<saves or states>/<core>/<game file name>.<ext>`: the same game has separate saves per
//! core. A save belongs to a game when its name, without the extension, is the game file's.
//!
//! PCSX2 keeps memory cards every game shares (`memcards/*.ps2`) and save states named by the
//! disc's serial (`sstates/*.p2s`), in its own folder or under `Saves/PCSX2`.

use std::{
    collections::HashMap,
    io::Write,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::{SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

/// Folders, under the games folder, that hold one sub-folder of saves per core.
pub(crate) const SAVE_ROOTS: [&str; 7] =
    ["Consoles/RetroArch-Win64/saves", "Consoles/RetroArch-Win64/states", "Apps/RetroArch/saves", "Apps/RetroArch/states", "Saves/RetroArch", "Saves/RetroArch/saves", "Saves/RetroArch/states"];
/// Folders, under the games folder, where PCSX2 may keep its cards and states.
pub(crate) const PCSX2_ROOTS: [&str; 5] = ["Saves/PCSX2", "Apps/PCSX2/memcards", "Apps/PCSX2/sstates", "Consoles/PCSX2/memcards", "Consoles/PCSX2/sstates"];
pub(crate) const PCSX2: &str = "PCSX2";
/// Folder names that hold cores rather than being one; they are read as roots of their own.
const NOT_A_CORE: [&str; 2] = ["saves", "states"];
/// In-game saves: what the game itself wrote to its cartridge or memory card.
const BATTERY_EXTENSIONS: [&str; 12] = ["srm", "sav", "mcr", "mcd", "ps2", "gci", "dsv", "sra", "eep", "fla", "mpk", "nv"];
/// Save states: the emulator's snapshot of a moment.
const STATE_EXTENSIONS: [&str; 2] = ["p2s", "ppst"];
const STATE_MARKER: &str = ".state"; // RetroArch: name.state, name.state1, name.state.auto
const MAX_DEPTH: usize = 6;
const MAX_SAVES: usize = 5000;
/// Larger files are listed but not recorded: no save is this big, and it bounds memory.
pub(crate) const MAX_RECORDED_BYTES: u64 = 64 * 1024 * 1024;
const JOURNAL: &str = "journal.jsonl";
const OBJECTS: &str = "objects";

pub type SavesResult<T> = Result<T, String>;

#[derive(Serialize, Clone)]
pub struct GameRef {
    pub system: String,
    pub id: usize,
    pub title: String,
}

/// A game file's name without its extension, and the game it is. GameCube games are also
/// listed under `gamecube_key(code)`, because their memory-card saves are named by code.
pub type RomIndex = HashMap<String, GameRef>;

/// The index key for a GameCube game code. It starts with a character no file name can
/// contain, so it can never be mistaken for a game file's name.
pub fn gamecube_key(code: &str) -> String {
    format!("/gamecube/{}", code.to_ascii_uppercase())
}

/// The game code in a GameCube memory-card file name: "7D-GZQE-GZQE.gci" -> "GZQE".
pub(crate) fn gci_code(name: &str) -> Option<&str> {
    const CODE_LEN: usize = 4;
    if !name.to_ascii_lowercase().ends_with(".gci") {
        return None;
    }
    let code = name.split('-').nth(1)?;
    (code.len() == CODE_LEN && code.bytes().all(|b| b.is_ascii_alphanumeric())).then_some(code)
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct SaveFile {
    /// Its path under the games folder, with forward slashes. This is how the app names it.
    id: String,
    name: String,
    core: String,
    /// `battery` (the game's own save) or `state` (an emulator save state).
    kind: &'static str,
    game: Option<GameRef>,
    size: u64,
    modified: u64,
    versions: usize,
    /// The file as it is now is already the newest recorded version.
    recorded: bool,
}

#[derive(Serialize, Deserialize, Clone)]
pub struct Version {
    seq: u64,
    /// When Castle recorded it, milliseconds since 1970.
    at: u64,
    save: String,
    hash: String,
    size: u64,
    /// The file's own modified time when it was recorded.
    modified: u64,
}

/// How a save made on another computer was taken in (`Saves::receive`).
#[derive(Serialize, Clone, Copy, Debug, PartialEq)]
#[serde(rename_all = "lowercase")]
pub enum Received {
    /// It is the save on the games drive now; the one before it is an older version.
    Current,
    /// The very same save was there already.
    Same,
    /// The save on the drive had changed meanwhile, or could not be written: this one is kept
    /// as a version, and the file on the drive was left as it is.
    Aside,
    /// Kept as a version while the emulator owns the file. Compare again after it closes.
    Playing,
}

#[derive(Serialize)]
pub struct Recorded {
    checked: usize,
    added: usize,
}

pub(crate) struct Found {
    pub(crate) id: String,
    path: PathBuf,
    pub(crate) name: String,
    pub(crate) core: String,
    pub(crate) kind: &'static str,
    pub(crate) stem: String,
    pub(crate) size: u64,
    pub(crate) modified: u64,
}

pub struct Saves {
    store: PathBuf,
    /// Held while the journal is read or written, so two recordings cannot interleave.
    lock: Arc<Mutex<Vec<String>>>,
}

/// The folders this game can write, including shared cards and saves it has yet to make.
/// Taking and releasing them use the journal lock, just like a replacement or restore.
pub(crate) struct Playing(Arc<Mutex<Vec<String>>>);

impl Drop for Playing {
    fn drop(&mut self) {
        self.0.lock().unwrap_or_else(|e| e.into_inner()).clear();
    }
}

fn held(folders: &[String], save: &str) -> bool {
    folders.iter().any(|dir| save.get(..dir.len()).is_some_and(|prefix| prefix.eq_ignore_ascii_case(dir)))
}

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn millis(time: SystemTime) -> u64 {
    time.duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What kind of save a file name is, and the game file name it belongs to. None for
/// anything that is not a save (shader caches, thumbnails, emulator settings).
pub(crate) fn classify(name: &str) -> Option<(&'static str, String)> {
    let lower = name.to_ascii_lowercase();
    if lower.ends_with(".png") || lower.ends_with(".backup") {
        return None;
    }
    if let Some(at) = lower.find(STATE_MARKER) {
        return Some(("state", name[..at].to_string()));
    }
    let (stem, extension) = name.rsplit_once('.')?;
    let extension = extension.to_ascii_lowercase();
    if BATTERY_EXTENSIONS.contains(&extension.as_str()) {
        Some(("battery", stem.to_string()))
    } else if STATE_EXTENSIONS.contains(&extension.as_str()) {
        Some(("state", stem.to_string()))
    } else {
        None
    }
}

fn walk(dir: &Path, depth: usize, out: &mut Vec<PathBuf>) {
    if depth > MAX_DEPTH || out.len() >= MAX_SAVES {
        return;
    }
    let Ok(entries) = std::fs::read_dir(dir) else { return };
    for entry in entries.flatten() {
        let Ok(kind) = entry.file_type() else { continue };
        // Links are never followed: a save folder must not lead out of the games folder.
        if kind.is_dir() {
            walk(&entry.path(), depth + 1, out);
        } else if kind.is_file() {
            out.push(entry.path());
        }
    }
}

fn found_file(games_root: &Path, path: PathBuf, core: &str) -> Option<Found> {
    let name = path.file_name()?.to_string_lossy().into_owned();
    let (kind, stem) = classify(&name)?;
    let meta = std::fs::metadata(&path).ok()?;
    let id = path.strip_prefix(games_root).ok()?.components().map(|c| c.as_os_str().to_string_lossy()).collect::<Vec<_>>().join("/");
    Some(Found { id, path, name, core: core.to_string(), kind, stem, size: meta.len(), modified: meta.modified().map(millis).unwrap_or(0) })
}

pub(crate) fn discover(games_root: &Path) -> Vec<Found> {
    let mut found = Vec::new();
    for root in PCSX2_ROOTS {
        let mut files = Vec::new();
        walk(&games_root.join(root), 1, &mut files);
        found.extend(files.into_iter().filter_map(|path| found_file(games_root, path, PCSX2)));
    }
    for root in SAVE_ROOTS {
        let base = games_root.join(root);
        let Ok(cores) = std::fs::read_dir(&base) else { continue };
        for core in cores.flatten().filter(|c| c.file_type().is_ok_and(|t| t.is_dir())) {
            let core_name = core.file_name().to_string_lossy().into_owned();
            if NOT_A_CORE.contains(&core_name.to_ascii_lowercase().as_str()) {
                continue;
            }
            let mut files = Vec::new();
            walk(&core.path(), 1, &mut files);
            found.extend(files.into_iter().filter_map(|path| found_file(games_root, path, &core_name)));
        }
    }
    found.sort_by(|a, b| b.modified.cmp(&a.modified));
    found
}

pub(crate) fn fingerprint(bytes: &[u8]) -> String {
    Sha256::digest(bytes).iter().map(|byte| format!("{byte:02x}")).collect()
}

impl Saves {
    /// `store` is a folder in the vault's private area; it is created when first written to.
    pub fn new(store: PathBuf) -> Self {
        Self { store, lock: Arc::default() }
    }

    pub(crate) fn hold(&self, folders: &[&str]) -> SavesResult<Playing> {
        let mut held = self.lock.lock().map_err(|_| "could not check the saves")?;
        if !held.is_empty() {
            return Err("The last game is still closing.".into());
        }
        held.extend(folders.iter().map(|dir| format!("{dir}/")));
        Ok(Playing(self.lock.clone()))
    }

    fn journal(&self) -> Vec<Version> {
        let Ok(text) = std::fs::read_to_string(self.store.join(JOURNAL)) else { return Vec::new() };
        text.lines().filter_map(|line| serde_json::from_str(line).ok()).collect()
    }

    /// Every save file on the games drive, newest first, with its game and version count.
    pub fn list(&self, games_root: &Path, roms: &RomIndex) -> Vec<SaveFile> {
        let _guard = self.lock.lock();
        let mut latest: HashMap<String, (usize, Version)> = HashMap::new();
        for version in self.journal() {
            let slot = latest.entry(version.save.clone()).or_insert((0, version.clone()));
            slot.0 += 1;
            slot.1 = version;
        }
        discover(games_root)
            .into_iter()
            .map(|f| {
                let known = latest.get(&f.id);
                SaveFile {
                    recorded: known.is_some_and(|(_, v)| v.size == f.size && f.size <= MAX_RECORDED_BYTES && std::fs::read(&f.path).is_ok_and(|bytes| fingerprint(&bytes) == v.hash)),
                    versions: known.map_or(0, |(count, _)| *count),
                    game: roms.get(&f.stem).or_else(|| gci_code(&f.name).and_then(|code| roms.get(&gamecube_key(code)))).cloned(),
                    id: f.id,
                    name: f.name,
                    core: f.core,
                    kind: f.kind,
                    size: f.size,
                    modified: f.modified,
                }
            })
            .collect()
    }

    /// Records one file if it differs from its newest recorded version. Returns whether a
    /// version was added. `journal` is the in-memory copy, kept in step.
    fn record_one(&self, found: &Found, journal: &mut Vec<Version>) -> SavesResult<bool> {
        let newest = journal.iter().rev().find(|v| v.save == found.id);
        if found.size > MAX_RECORDED_BYTES {
            return Err("the save on the castle is too large to record, so it was not replaced".into());
        }
        let bytes = std::fs::read(&found.path).map_err(|_| format!("could not read {}", found.name))?;
        let hash = fingerprint(&bytes);
        if newest.is_some_and(|v| v.hash == hash) {
            self.keep_object(&hash, &bytes)?;
            return Ok(false);
        }
        self.add_version(&found.id, &bytes, hash, found.modified, journal)?;
        Ok(true)
    }

    /// Keeps `bytes` (whose fingerprint is `hash`) as the newest version of `save`.
    fn add_version(&self, save: &str, bytes: &[u8], hash: String, modified: u64, journal: &mut Vec<Version>) -> SavesResult<()> {
        self.keep_object(&hash, bytes)?;
        let version = Version { seq: journal.len() as u64 + 1, at: now_ms(), save: save.to_string(), hash, size: bytes.len() as u64, modified };
        let line = serde_json::to_string(&version).map_err(|_| "could not write the save journal".to_string())?;
        std::fs::OpenOptions::new()
            .create(true)
            .append(true)
            .open(self.store.join(JOURNAL))
            .and_then(|mut file| writeln!(file, "{line}"))
            .map_err(|_| "could not write the save journal".to_string())?;
        journal.push(version);
        Ok(())
    }

    fn keep_object(&self, hash: &str, bytes: &[u8]) -> SavesResult<()> {
        let objects = self.store.join(OBJECTS);
        std::fs::create_dir_all(&objects).map_err(|_| "could not create the save store".to_string())?;
        let object = objects.join(hash);
        if !std::fs::read(&object).is_ok_and(|stored| stored == bytes) {
            let tmp = objects.join(format!("{hash}.tmp"));
            std::fs::write(&tmp, bytes).and_then(|()| std::fs::rename(&tmp, &object)).map_err(|_| "could not store the save".to_string())?;
        }
        Ok(())
    }

    /// Records every save file that changed since it was last recorded.
    pub fn record(&self, games_root: &Path) -> SavesResult<Recorded> {
        self.record_files(games_root, false)
    }

    /// Just before and after play, record the files the game owns. Other scans leave
    /// them alone while the emulator might be writing them.
    pub(crate) fn record_game(&self, games_root: &Path) -> SavesResult<Recorded> {
        self.record_files(games_root, true)
    }

    fn record_files(&self, games_root: &Path, playing: bool) -> SavesResult<Recorded> {
        let folders = self.lock.lock().map_err(|_| "could not check the saves")?;
        let mut journal = self.journal();
        let found = discover(games_root);
        let mut added = 0;
        for file in found.iter().filter(|f| held(&folders, &f.id) == playing && f.size <= MAX_RECORDED_BYTES) {
            if self.record_one(file, &mut journal)? {
                added += 1;
            }
        }
        Ok(Recorded { checked: found.len(), added })
    }

    /// The fingerprint of each of the saves `ids` as it is on the drive now, after recording
    /// it. A save too large to record is left out.
    pub(crate) fn fingerprints(&self, games_root: &Path, ids: &[String]) -> SavesResult<HashMap<String, String>> {
        let folders = self.lock.lock().map_err(|_| "could not check the saves")?;
        if ids.iter().any(|id| held(&folders, id)) {
            return Err("Close the game on the castle before taking its saves.".into());
        }
        let mut journal = self.journal();
        let mut out = HashMap::new();
        for found in discover(games_root).iter().filter(|f| f.size <= MAX_RECORDED_BYTES && ids.contains(&f.id)) {
            self.record_one(found, &mut journal)?;
            if let Some(newest) = journal.iter().rev().find(|v| v.save == found.id) {
                out.insert(found.id.clone(), newest.hash.clone());
            }
        }
        Ok(out)
    }

    /// The bytes of one recorded version, by its fingerprint.
    pub(crate) fn version(&self, hash: &str) -> SavesResult<Vec<u8>> {
        let _guard = self.lock.lock();
        if !self.journal().iter().any(|v| v.hash == hash) {
            return Err("that version was never recorded".into());
        }
        let bytes = std::fs::read(self.store.join(OBJECTS).join(hash)).map_err(|_| "that version is missing from the store".to_string())?;
        if fingerprint(&bytes) != hash {
            return Err("that version is damaged in the store".into());
        }
        Ok(bytes)
    }

    /// Takes in a save made on another computer as the newest version of `save`, a path under
    /// the games folder that the caller worked out itself (never one it was sent). `base` is
    /// the version it was played from. When the save on the drive is still that one, or
    /// `replace` is set, the new one takes its place; when it changed meanwhile, the new one is
    /// kept as a version beside it and the drive is left alone. Either way what was on the
    /// drive is recorded first, so no save is ever lost.
    pub(crate) fn receive(&self, games_root: &Path, save: &str, bytes: &[u8], base: &str, replace: bool) -> SavesResult<Received> {
        let folders = self.lock.lock().map_err(|_| "could not check the saves")?;
        if bytes.len() as u64 > MAX_RECORDED_BYTES {
            return Err("that save is too large to keep".into());
        }
        let hash = fingerprint(bytes);
        let mut journal = self.journal();
        if held(&folders, save) {
            if !journal.iter().any(|v| v.save == save && v.hash == hash) {
                self.add_version(save, bytes, hash, now_ms(), &mut journal)?;
            } else {
                self.keep_object(&hash, bytes)?;
            }
            return Ok(Received::Playing);
        }
        let there = discover(games_root).into_iter().find(|f| f.id == save);
        let target = games_root.join(save);
        let mut now = None;
        if let Some(there) = &there {
            self.record_one(there, &mut journal)?;
            let newest = journal.iter().rev().find(|v| v.save == save).cloned().ok_or("the save on the castle could not be recorded")?;
            if newest.hash == hash {
                return Ok(Received::Same);
            }
            now = Some(newest);
        } else if !matches!(std::fs::symlink_metadata(&target), Err(e) if e.kind() == std::io::ErrorKind::NotFound) {
            return Err("something that is not a save is in that place".into());
        }
        // Kept as a version without touching the drive. What is on the drive stays the newest.
        let aside = |journal: &mut Vec<Version>, now: &Option<Version>| -> SavesResult<Received> {
            if !journal.iter().any(|v| v.save == save && v.hash == hash) {
                self.add_version(save, bytes, hash.clone(), now_ms(), journal)?;
                if let Some(now) = now {
                    let again = std::fs::read(self.store.join(OBJECTS).join(&now.hash)).map_err(|_| "could not read the save store".to_string())?;
                    self.add_version(save, &again, now.hash.clone(), now.modified, journal)?;
                }
            }
            Ok(Received::Aside)
        };
        if now.as_ref().is_some_and(|now| now.hash != base) && !replace {
            return aside(&mut journal, &now);
        }
        let name = target.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
        let tmp = target.with_file_name(format!("{name}.castle-tmp"));
        let written = || -> std::io::Result<u64> {
            if let Some(dir) = target.parent() {
                std::fs::create_dir_all(dir)?;
                // The folder must really be in the games folder, whatever links are on the way.
                if !dir.canonicalize()?.starts_with(games_root.canonicalize()?) {
                    return Err(std::io::ErrorKind::PermissionDenied.into());
                }
            }
            let mut file = std::fs::File::create(&tmp)?;
            file.write_all(bytes)?;
            file.sync_all()?;
            Ok(file.metadata()?.modified().map(millis).unwrap_or(0))
        };
        let Ok(modified) = written() else {
            let _ = std::fs::remove_file(&tmp);
            return aside(&mut journal, &now);
        };
        // In the vault before it takes the old one's place on the drive.
        self.add_version(save, bytes, hash.clone(), modified, &mut journal)?;
        if std::fs::rename(&tmp, &target).is_err() {
            let _ = std::fs::remove_file(&tmp);
            if let Some(now) = &now {
                let again = std::fs::read(self.store.join(OBJECTS).join(&now.hash)).map_err(|_| "could not read the save store".to_string())?;
                self.add_version(save, &again, now.hash.clone(), now.modified, &mut journal)?;
            }
            return Ok(Received::Aside);
        }
        Ok(Received::Current)
    }

    /// Every recorded version of one save, newest first.
    pub fn history(&self, save: &str) -> Vec<Version> {
        let _guard = self.lock.lock();
        self.journal().into_iter().rev().filter(|v| v.save == save).collect()
    }

    /// Puts a recorded version back in place of the save file. The file as it is now is
    /// recorded first, so putting a version back can itself be undone.
    pub fn restore(&self, games_root: &Path, save: &str, hash: &str) -> SavesResult<()> {
        let folders = self.lock.lock().map_err(|_| "could not check the saves")?;
        if held(&folders, save) {
            return Err("That version is still kept. Close the game on the castle, then choose it again.".into());
        }
        // The save must be one found on the drive right now and the version one recorded for
        // it, so this can never write anywhere but over an existing save file.
        let found = discover(games_root).into_iter().find(|f| f.id == save).ok_or("that save is not on the drive")?;
        let mut journal = self.journal();
        if !journal.iter().any(|v| v.save == save && v.hash == hash) {
            return Err("that version was never recorded for this save".into());
        }
        let bytes = std::fs::read(self.store.join(OBJECTS).join(hash)).map_err(|_| "that version is missing from the store".to_string())?;
        if fingerprint(&bytes) != hash {
            return Err("that version is damaged in the store and was not put back".into());
        }
        self.record_one(&found, &mut journal)?;
        let tmp = found.path.with_file_name(format!("{}.castle-tmp", found.name));
        std::fs::write(&tmp, &bytes).and_then(|()| std::fs::rename(&tmp, &found.path)).map_err(|_| {
            let _ = std::fs::remove_file(&tmp);
            "could not write the save file".to_string()
        })?;
        // The file put back is the newest version from now on.
        let again = discover(games_root).into_iter().find(|f| f.id == save).ok_or("the save went missing")?;
        self.record_one(&again, &mut journal).map(|_| ())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn fixture(name: &str) -> (PathBuf, PathBuf, PathBuf) {
        let base = std::env::temp_dir().join(format!("castled-saves-{name}-{}", now_ms()));
        let _ = std::fs::remove_dir_all(&base);
        let games = base.join("games");
        let core = games.join("Consoles/RetroArch-Win64/saves/mGBA");
        std::fs::create_dir_all(&core).unwrap();
        std::fs::create_dir_all(games.join("Consoles/RetroArch-Win64/states/mGBA")).unwrap();
        (base.clone(), games, base.join("store"))
    }

    #[test]
    fn gamecube_saves_are_tied_to_games_by_code() {
        assert_eq!(gci_code("7D-GZQE-GZQE.gci"), Some("GZQE"));
        assert_eq!(gci_code("78-GJUE-Bigjuju_2003a.sav.gci"), Some("GJUE"));
        assert_eq!(gci_code("Zelda (USA).srm"), None);
        assert_eq!(gci_code("no-code.gci"), None);

        let (base, games, store) = fixture("gci");
        let card = games.join("Consoles/RetroArch-Win64/saves/dolphin-emu/User/GC/USA/Card A");
        std::fs::create_dir_all(&card).unwrap();
        std::fs::write(card.join("7D-GZQE-GZQE.gci"), b"save").unwrap();
        let roms: RomIndex = [(gamecube_key("GZQE"), GameRef { system: "gc".into(), id: 3, title: "Robots (USA)".into() })].into();
        let listed = Saves::new(store).list(&games, &roms);
        assert_eq!(listed.len(), 1);
        assert_eq!(listed[0].game.as_ref().map(|g| g.title.as_str()), Some("Robots (USA)"));
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn names_are_sorted_into_saves_states_and_neither() {
        assert_eq!(classify("Zelda (USA).srm"), Some(("battery", "Zelda (USA)".into())));
        assert_eq!(classify("Zelda (USA).state"), Some(("state", "Zelda (USA)".into())));
        assert_eq!(classify("Zelda (USA).state3"), Some(("state", "Zelda (USA)".into())));
        assert_eq!(classify("Zelda (USA).state.auto"), Some(("state", "Zelda (USA)".into())));
        assert_eq!(classify("Zelda (USA).state.png"), None);
        assert_eq!(classify("D3D-uber-vs.cache"), None);
        assert_eq!(classify("game.p2s.backup"), None);
    }

    #[test]
    fn saves_are_found_tied_to_games_and_recorded_once() {
        let (base, games, store) = fixture("record");
        let save = games.join("Consoles/RetroArch-Win64/saves/mGBA/Emerald (USA).srm");
        std::fs::write(&save, b"first").unwrap();
        std::fs::write(games.join("Consoles/RetroArch-Win64/saves/mGBA/shader.cache"), b"x").unwrap();
        let roms: RomIndex = [("Emerald (USA)".to_string(), GameRef { system: "gba".into(), id: 7, title: "Emerald".into() })].into();
        let saves = Saves::new(store);

        let listed = saves.list(&games, &roms);
        assert_eq!(listed.len(), 1, "only the save is listed, not the cache");
        assert_eq!(listed[0].core, "mGBA");
        assert_eq!(listed[0].game.as_ref().map(|g| g.id), Some(7));
        assert!(!listed[0].recorded);

        assert_eq!(saves.record(&games).unwrap().added, 1);
        assert_eq!(saves.record(&games).unwrap().added, 0, "an unchanged save is not recorded twice");
        assert!(saves.list(&games, &roms)[0].recorded);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn pcsx2_cards_and_states_are_saves_too() {
        let (base, games, store) = fixture("pcsx2");
        for (dir, name) in [("Saves/PCSX2/memcards", "Mcd001.ps2"), ("Apps/PCSX2/sstates", "SLUS-00001 (0A1B2C3D).00.p2s"), ("Apps/PCSX2/resources", "not-a-save.sav")] {
            std::fs::create_dir_all(games.join(dir)).unwrap();
            std::fs::write(games.join(dir).join(name), name).unwrap();
        }
        let mut listed: Vec<(String, &str)> = Saves::new(store).list(&games, &RomIndex::new()).into_iter().map(|s| (s.id, s.kind)).collect();
        listed.sort();
        assert_eq!(listed, [("Apps/PCSX2/sstates/SLUS-00001 (0A1B2C3D).00.p2s".to_string(), "state"), ("Saves/PCSX2/memcards/Mcd001.ps2".to_string(), "battery")]);
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_save_made_elsewhere_becomes_the_newest_and_loses_nothing() {
        let (base, games, store) = fixture("receive");
        let id = "Consoles/RetroArch-Win64/saves/mGBA/Emerald (USA).srm";
        let saves = Saves::new(store);
        // A game never saved at home: its file is made.
        assert_eq!(saves.receive(&games, id, b"one", "", false).unwrap(), Received::Current);
        assert_eq!(std::fs::read(games.join(id)).unwrap(), b"one");
        assert!(saves.list(&games, &RomIndex::new())[0].recorded, "what was taken in is the newest version, as it is on the drive");
        // Played on from that one: it takes its place, and the old one is still a version.
        let one = fingerprint(b"one");
        assert_eq!(saves.receive(&games, id, b"two", &one, false).unwrap(), Received::Current);
        assert_eq!(saves.receive(&games, id, b"two", &one, false).unwrap(), Received::Same, "sent twice, kept once");
        assert_eq!(saves.history(id).iter().map(|v| v.hash.clone()).collect::<Vec<_>>(), [fingerprint(b"two"), one.clone()]);
        // Meanwhile somebody played at home, and nothing recorded it yet.
        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(games.join(id), b"home").unwrap();
        assert_eq!(saves.receive(&games, id, b"away", &fingerprint(b"two"), false).unwrap(), Received::Aside);
        assert_eq!(saves.receive(&games, id, b"away", &fingerprint(b"two"), false).unwrap(), Received::Aside);
        assert_eq!(std::fs::read(games.join(id)).unwrap(), b"home", "the drive is left as it is");
        let history = saves.history(id);
        assert_eq!(history[0].hash, fingerprint(b"home"), "what is on the drive stays the newest");
        assert!(saves.list(&games, &RomIndex::new())[0].recorded);
        assert_eq!(history.iter().filter(|v| v.hash == fingerprint(b"away")).count(), 1);
        assert_eq!(saves.version(&fingerprint(b"away")).unwrap(), b"away");
        assert!(saves.version("../journal.jsonl").is_err());
        // Chosen on purpose, it takes the place; what was there can still be put back.
        assert_eq!(saves.receive(&games, id, b"away", &fingerprint(b"two"), true).unwrap(), Received::Current);
        saves.restore(&games, id, &fingerprint(b"home")).unwrap();
        assert_eq!(std::fs::read(games.join(id)).unwrap(), b"home");
        let _ = std::fs::remove_dir_all(base);
    }

    #[test]
    fn a_stream_owns_its_cards_until_the_final_recording() {
        let (base, games, store) = fixture("playing");
        let saves = Saves::new(store);
        let id = "Saves/PCSX2/memcards/Card.ps2";
        saves.receive(&games, id, b"one", "", false).unwrap();
        let old = fingerprint(b"one");
        let playing = saves.hold(&["Saves/PCSX2/memcards"]).unwrap();
        saves.record_game(&games).unwrap();
        for force in [false, true] {
            assert_eq!(saves.receive(&games, id, b"away", &old, force).unwrap(), Received::Playing);
        }
        assert_eq!(saves.version(&fingerprint(b"away")).unwrap(), b"away");
        assert_eq!(std::fs::read(games.join(id)).unwrap(), b"one");
        assert!(saves.restore(&games, id, &fingerprint(b"away")).is_err());
        assert!(saves.fingerprints(&games, &[id.into()]).is_err());
        std::fs::write(games.join(id), b"home").unwrap();
        saves.record_game(&games).unwrap();
        drop(playing);
        assert_eq!(saves.history(id)[0].hash, fingerprint(b"home"));
        assert_eq!(saves.receive(&games, id, b"away", &old, false).unwrap(), Received::Aside);
        assert_eq!(std::fs::read(games.join(id)).unwrap(), b"home");
        std::fs::remove_dir_all(base).unwrap();
    }

    #[test]
    fn a_card_can_change_without_its_size_or_time_changing() {
        let (base, games, store) = fixture("clock");
        let id = "Consoles/RetroArch-Win64/saves/mGBA/Game.srm";
        let path = games.join(id);
        let saves = Saves::new(store);
        saves.receive(&games, id, b"one", "", false).unwrap();
        let stamp = std::fs::metadata(&path).unwrap().modified().unwrap();
        let change = |bytes: &[u8]| {
            std::fs::write(&path, bytes).unwrap();
            std::fs::File::options().write(true).open(&path).unwrap().set_modified(stamp).unwrap();
        };
        change(b"two");
        let result = saves.receive(&games, id, b"new", &fingerprint(b"one"), false).unwrap();
        change(b"six");
        saves.restore(&games, id, &fingerprint(b"one")).unwrap();
        let history = saves.history(id);
        std::fs::remove_dir_all(base).unwrap();
        assert_eq!(result, Received::Aside);
        for bytes in [b"two", b"six"] {
            assert!(history.iter().any(|v| v.hash == fingerprint(bytes)));
        }
    }

    #[test]
    fn a_restore_leaves_an_oversized_card_alone() {
        let (base, games, store) = fixture("large");
        let id = "Consoles/RetroArch-Win64/saves/mGBA/Game.srm";
        let saves = Saves::new(store);
        saves.receive(&games, id, b"one", "", false).unwrap();
        std::fs::File::create(games.join(id)).unwrap().set_len(MAX_RECORDED_BYTES + 1).unwrap();
        let result = saves.restore(&games, id, &fingerprint(b"one"));
        let size = std::fs::metadata(games.join(id)).unwrap().len();
        std::fs::remove_dir_all(base).unwrap();
        assert!(result.is_err());
        assert_eq!(size, MAX_RECORDED_BYTES + 1);
    }

    #[test]
    fn a_version_can_be_put_back_and_that_can_be_undone() {
        let (base, games, store) = fixture("restore");
        let save = games.join("Consoles/RetroArch-Win64/saves/mGBA/Emerald (USA).srm");
        let id = "Consoles/RetroArch-Win64/saves/mGBA/Emerald (USA).srm";
        let saves = Saves::new(store);
        std::fs::write(&save, b"first").unwrap();
        saves.record(&games).unwrap();
        let first = saves.history(id)[0].hash.clone();

        std::thread::sleep(std::time::Duration::from_millis(20));
        std::fs::write(&save, b"second, never recorded").unwrap();
        saves.restore(&games, id, &first).unwrap();
        assert_eq!(std::fs::read(&save).unwrap(), b"first");

        let history = saves.history(id);
        assert_eq!(history.len(), 3, "first, the unrecorded second, and first again");
        assert_eq!(history[0].hash, first);
        saves.restore(&games, id, &history[1].hash).unwrap();
        assert_eq!(std::fs::read(&save).unwrap(), b"second, never recorded");

        assert!(saves.restore(&games, id, "0000").is_err(), "an unknown version is refused");
        assert!(saves.restore(&games, "../outside.srm", &first).is_err(), "a save not on the drive is refused");
        let _ = std::fs::remove_dir_all(base);
    }
}

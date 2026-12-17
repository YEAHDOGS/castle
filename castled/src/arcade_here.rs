//! Play on this computer: a game from the Arcade, its emulator and its saves lent to another
//! computer, and the saves made there taken back.
//!
//! The Castle desktop app asks for a game by its system, its place in the list and its disc,
//! the way Play does (arcade.rs). `plan` answers what that computer needs: sets of files (the
//! emulator, the core, a BIOS, the game) and the game's newest saves. The app fetches each set
//! once, keeps it, starts the emulator from its own copy, and sends back every save that
//! changed (app/src-tauri/src/arcade_here.rs does the laptop's half).
//!
//! A set is served as one long run of bytes, its files one after the other in the order
//! `files` lists them. The app asks for a piece of that run (`piece`), so ten thousand small
//! files take no more calls than one large one, and a fetch that broke off carries on from the
//! byte it got to. Each piece comes whole, with its SHA-256 in a header, and is never larger
//! than `MAX_PIECE`: through castle.dogs.red it crosses in one answer.
//!
//! What can be asked for is what this module found itself: a set by the id it gave, a file by
//! its place in a set, a save by its fingerprint. A set carries a stamp of its files' names,
//! sizes and times; a piece is refused when the files are no longer the ones that were listed.
//!
//! Nothing here writes to the games folder but a save coming back, through `Saves::receive`,
//! to a place this module works out: where that save already is, or where that emulator's
//! saves are kept.
//!
//! Only emulators whose saves Castle keeps are lent: RetroArch and PCSX2. The programs are the
//! ones on the drive, which are Windows builds.

use std::{
    collections::{HashMap, HashSet},
    io::{Read, Seek, SeekFrom},
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::UNIX_EPOCH,
};

use axum::{
    Json,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::Response,
    routing::get,
};
use serde::{Deserialize, Serialize};
use sha2::{Digest, Sha256};

use crate::arcade::{Arcade, ArcadeResult, cue_track};
use crate::saves::{self, Found, Received, Saves};
use crate::{ApiError, ApiResult, AppState, Shared};

/// The most one call sends.
pub const MAX_PIECE: u64 = 16 * 1024 * 1024;
/// The SHA-256 of a piece, in hex.
pub const PIECE_HASH: &str = "x-castle-sha256";
/// The most bytes a save sent back may have, with a little over for the request itself.
pub const MAX_SAVE: usize = saves::MAX_RECORDED_BYTES as usize + 1024;
const MAX_FILES: usize = 60_000;
const MAX_DEPTH: usize = 12;
/// Sets listed lately, so a piece does not list ten thousand files again.
const SETS_KEPT: usize = 24;
/// Castle's own name for this castle, so a computer keeps what it fetched from each apart.
const ID_FILE: &str = "here-id";

const RETROARCH: &str = "retroarch";
const PCSX2: &str = "pcsx2";
const RETROARCH_EXE: &str = "retroarch.exe";
/// PCSX2's folder and what its program has been called.
const PCSX2_DIRS: [&str; 2] = ["Consoles/PCSX2", "Apps/PCSX2"];
const PCSX2_EXES: [&str; 3] = ["pcsx2-qt.exe", "pcsx2-qtx64-avx2.exe", "pcsx2-qtx64.exe"];
/// Where a drive keeps BIOS files that are not inside an emulator.
const BIOS_DIRS: [&str; 3] = ["Apps/Bios", "Consoles/Bios", "Bios"];
const MAX_BIOS_BYTES: u64 = 16 * 1024 * 1024;
const MAX_BIOS_FILES: usize = 200;

/// Top folders of RetroArch that are not needed to play, or that hold saves (which go their
/// own way). `cores` is here too: the one core a game needs is a set of its own.
const RETROARCH_LEAVE: [&str; 13] = ["cores", "saves", "states", "thumbnails", "playlists", "screenshots", "logs", "downloads", "records", "recordings", "records_config", "database", "cheats"];
const PCSX2_LEAVE: [&str; 8] = ["memcards", "sstates", "logs", "cache", "snaps", "covers", "videos", "dumps"];
/// Files never worth sending: an emulator's own notes, and lists of where games are at home.
const LEAVE_ENDINGS: [&str; 6] = [".log", ".dmp", ".pdb", ".tmp", ".castle-tmp", ".lpl"];

/// The cores that play one system, best first: the file's name without `_libretro.dll`, and
/// the name RetroArch files that core's saves under.
struct Cores {
    system: &'static str,
    cores: &'static [(&'static str, &'static str)],
    /// What the game itself saves is not a file Castle knows as a save: only save states travel.
    states_only: bool,
}

const CORES: [Cores; 13] = [
    Cores { system: "Nintendo - Nintendo Entertainment System", cores: &[("mesen", "Mesen"), ("nestopia", "Nestopia"), ("fceumm", "FCEUmm"), ("quicknes", "QuickNES")], states_only: false },
    Cores { system: "Nintendo - Super Nintendo Entertainment System", cores: &[("snes9x", "Snes9x"), ("bsnes", "bsnes"), ("bsnes_hd_beta", "bsnes-hd beta"), ("bsnes2014_accuracy", "bsnes2014"), ("bsnes2014_balanced", "bsnes2014"), ("bsnes2014_performance", "bsnes2014"), ("mesen-s", "Mesen-S"), ("snes9x2010", "Snes9x 2010")], states_only: false },
    Cores { system: "Nintendo - Nintendo 64", cores: &[("mupen64plus_next", "Mupen64Plus-Next"), ("parallel_n64", "ParaLLEl N64")], states_only: false },
    Cores { system: "Nintendo - GameCube", cores: &[("dolphin", "dolphin-emu")], states_only: false },
    Cores { system: "Nintendo - Wii", cores: &[("dolphin", "dolphin-emu")], states_only: true },
    Cores { system: "Nintendo - Game Boy Color", cores: &[("mgba", "mGBA"), ("gambatte", "Gambatte"), ("sameboy", "SameBoy")], states_only: false },
    Cores { system: "Nintendo - Game Boy Advance", cores: &[("mgba", "mGBA"), ("vbam", "VBA-M"), ("vba_next", "VBA Next"), ("gpsp", "gpSP")], states_only: false },
    Cores { system: "Nintendo - Nintendo DS", cores: &[("desmume", "DeSmuME"), ("melondsds", "melonDS DS"), ("melonds", "melonDS")], states_only: false },
    Cores { system: "Sony - PlayStation", cores: &[("swanstation", "SwanStation"), ("mednafen_psx_hw", "Beetle PSX HW"), ("mednafen_psx", "Beetle PSX"), ("pcsx_rearmed", "PCSX-ReARMed")], states_only: false },
    Cores { system: "Sega - Dreamcast", cores: &[("flycast", "Flycast")], states_only: true },
    Cores { system: "Sega - Mega Drive - Genesis", cores: &[("genesis_plus_gx", "Genesis Plus GX"), ("picodrive", "PicoDrive"), ("blastem", "BlastEm")], states_only: false },
    Cores { system: "Atari - 7800", cores: &[("prosystem", "ProSystem")], states_only: false },
    Cores { system: "Atari - Jaguar", cores: &[("virtualjaguar", "Virtual Jaguar")], states_only: false },
];
const PCSX2_SYSTEM: &str = "Sony - PlayStation 2";

/// Battery saves in a core's folder that belong to no game in the library (a memory card
/// shared by every game) travel with each of them, this many at most.
const MAX_SHARED_SAVES: usize = 40;
/// Save states sent along with a game: the newest ones.
const MAX_STATES: usize = 12;

#[derive(Clone)]
struct SetFile {
    /// Its name in the set, with forward slashes.
    path: String,
    size: u64,
    modified: u64,
    from: PathBuf,
}

pub struct Set {
    stamp: String,
    bytes: u64,
    files: Vec<SetFile>,
}

/// One set as `plan` names it.
#[derive(Serialize, Clone, Debug)]
pub struct SetRef {
    /// What the app asks for it by.
    id: String,
    /// emulator, core, bios or game.
    kind: &'static str,
    name: String,
    stamp: String,
    files: usize,
    bytes: u64,
}

#[derive(Serialize, Clone, Debug)]
pub struct HeldSave {
    /// Its place in the emulator's own folder: "saves/mGBA/Game (USA).srm".
    place: String,
    kind: &'static str,
    hash: String,
    size: u64,
    modified: u64,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Plan {
    castle: String,
    system: String,
    title: String,
    label: String,
    emulator: &'static str,
    /// The core's file name without `_libretro.dll`; "" for an emulator that needs none.
    core: String,
    /// Names this game on the computer that keeps it: its system and file, never its place in
    /// the list, which moves when a game is added.
    key: String,
    /// The file in the game's set the emulator opens.
    rom: String,
    states_only: bool,
    sets: Vec<SetRef>,
    saves: Vec<HeldSave>,
}

#[derive(Serialize)]
pub struct ListedFile {
    path: String,
    size: u64,
    /// When it last changed, so a fetch begun from an older list keeps what is still the same.
    modified: u64,
}

#[derive(Serialize)]
pub struct Listing {
    stamp: String,
    /// The whole game in listing order, including files a resumed download skips.
    hash: Option<String>,
    bytes: u64,
    files: Vec<ListedFile>,
}

/// One system that can be played on another computer.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Playable {
    emulator: &'static str,
    states_only: bool,
}

#[derive(Serialize)]
pub struct Overview {
    castle: String,
    systems: HashMap<String, Playable>,
}

/// Why a set or a piece was refused.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// The files are no longer the ones that were listed: ask for the list again.
    Changed,
    Other(String),
}

impl From<String> for Refused {
    fn from(words: String) -> Self {
        Refused::Other(words)
    }
}

impl From<&str> for Refused {
    fn from(words: &str) -> Self {
        Refused::Other(words.to_string())
    }
}

pub struct Here {
    /// A folder in the vault's private area.
    store: PathBuf,
    /// Sets listed lately, the newest last.
    sets: Mutex<Vec<(String, Arc<Set>)>>,
}

fn hex(bytes: &[u8]) -> String {
    bytes.iter().map(|b| format!("{b:02x}")).collect()
}

fn millis(meta: &std::fs::Metadata) -> u64 {
    meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

/// A name every computer can hold: no path in it, nothing Windows keeps for itself, no space
/// or dot at its end.
fn plain_name(name: &str) -> bool {
    const KEPT: [&str; 4] = ["con", "prn", "aux", "nul"];
    let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
    let port = base.len() == 4 && (base.starts_with("com") || base.starts_with("lpt")) && base.ends_with(|c: char| c.is_ascii_digit());
    !name.is_empty() && name.len() <= 240 && !name.ends_with([' ', '.']) && !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c)) && !KEPT.contains(&base.as_str()) && !port
}

/// The files under `dir`, named from `dir`, leaving out the top folders in `leave`, links, and
/// names another computer could not hold.
fn tree(dir: &Path, leave: &[&str], prefix: &str) -> ArcadeResult<Vec<SetFile>> {
    fn walk(dir: &Path, prefix: &str, leave: &[&str], depth: usize, out: &mut Vec<SetFile>) -> ArcadeResult<()> {
        let entries = std::fs::read_dir(dir).map_err(|_| "the games drive could not be read".to_string())?;
        for entry in entries.flatten() {
            let name = entry.file_name().to_string_lossy().into_owned();
            let lower = name.to_ascii_lowercase();
            let Ok(kind) = entry.file_type() else { continue };
            if !plain_name(&name) {
                continue;
            }
            if kind.is_dir() {
                if depth < MAX_DEPTH && !leave.contains(&lower.as_str()) {
                    walk(&entry.path(), &format!("{prefix}{name}/"), &[], depth + 1, out)?;
                }
            } else if kind.is_file() && !LEAVE_ENDINGS.iter().any(|end| lower.ends_with(end)) {
                let Ok(meta) = entry.metadata() else { continue };
                out.push(SetFile { path: format!("{prefix}{name}"), size: meta.len(), modified: millis(&meta), from: entry.path() });
                if out.len() > MAX_FILES {
                    return Err("that emulator's folder has too many files".into());
                }
            }
        }
        Ok(())
    }
    let mut out = Vec::new();
    walk(dir, prefix, leave, 0, &mut out)?;
    Ok(out)
}

fn one_file(from: &Path, path: &str) -> Option<SetFile> {
    let meta = std::fs::symlink_metadata(from).ok().filter(|m| m.is_file())?;
    Some(SetFile { path: path.to_string(), size: meta.len(), modified: millis(&meta), from: from.to_path_buf() })
}

impl Set {
    fn of(mut files: Vec<SetFile>) -> Self {
        files.sort_by(|a, b| a.path.cmp(&b.path));
        // Two names that differ only in case are one file on the computer they go to.
        let mut seen = HashSet::new();
        files.retain(|f| seen.insert(f.path.to_lowercase()));
        let mut sum = Sha256::new();
        for f in &files {
            sum.update(format!("{}\t{}\t{}\n", f.path, f.size, f.modified).as_bytes());
        }
        Set { stamp: hex(&sum.finalize()), bytes: files.iter().map(|f| f.size).sum(), files }
    }

    fn game_hash(&self) -> Result<String, Refused> {
        let mut sum = Sha256::new();
        let mut at = 0;
        while at < self.bytes {
            let piece = self.read(at, MAX_PIECE)?;
            at += piece.len() as u64;
            sum.update(piece);
        }
        Ok(hex(&sum.finalize()))
    }

    /// `size` bytes of the set from `at` on. Every file they come from must still be the one listed.
    fn read(&self, at: u64, size: u64) -> Result<Vec<u8>, Refused> {
        let size = size.min(MAX_PIECE).min(self.bytes.saturating_sub(at));
        if size == 0 {
            return Err("there is nothing there".into());
        }
        let mut out = Vec::with_capacity(size as usize);
        let mut begins = 0;
        for file in &self.files {
            let ends = begins + file.size;
            let from = at + out.len() as u64;
            if ends > from && file.size > 0 {
                let mut source = std::fs::File::open(&file.from).map_err(|_| Refused::Changed)?;
                let meta = source.metadata().map_err(|_| Refused::Changed)?;
                if meta.len() != file.size || millis(&meta) != file.modified {
                    return Err(Refused::Changed);
                }
                let take = (ends - from).min(size - out.len() as u64);
                source.seek(SeekFrom::Start(from - begins)).map_err(|_| "the games drive could not be read")?;
                let before = out.len() as u64;
                source.take(take).read_to_end(&mut out).map_err(|_| "the games drive could not be read")?;
                if out.len() as u64 - before != take {
                    return Err(Refused::Changed);
                }
                if out.len() as u64 == size {
                    break;
                }
            }
            begins = ends;
        }
        Ok(out)
    }
}

/// The serial of a PlayStation 2 disc image ("SLUS-00001"), from the line of its SYSTEM.CNF
/// that names the program it starts ("BOOT2 = cdrom0:\SLUS_000.01;1"). PCSX2 names save states
/// by it. None for anything that is not a plain ISO 9660 image.
fn ps2_serial(iso: &Path) -> Option<String> {
    const SECTOR: u64 = 2048;
    let mut file = std::fs::File::open(iso).ok()?;
    let mut read = |sector: u64, bytes: usize| -> Option<Vec<u8>> {
        let mut buf = vec![0u8; bytes];
        file.seek(SeekFrom::Start(sector * SECTOR)).ok()?;
        file.read_exact(&mut buf).ok()?;
        Some(buf)
    };
    // A directory record: where its file begins (sector) and how long it is.
    let extent = |record: &[u8]| -> Option<(u64, usize)> {
        Some((u32::from_le_bytes(record.get(2..6)?.try_into().ok()?) as u64, u32::from_le_bytes(record.get(10..14)?.try_into().ok()?) as usize))
    };
    let volume = read(16, SECTOR as usize)?;
    if &volume[1..6] != b"CD001" {
        return None;
    }
    let (root, length) = extent(&volume[156..190])?;
    let listing = read(root, length.min(64 * 1024))?;
    let mut at = 0;
    let (begins, length) = loop {
        let len = *listing.get(at)? as usize;
        if len == 0 {
            // The rest of this sector is empty; a directory goes on in the next.
            at = (at / SECTOR as usize + 1) * SECTOR as usize;
            continue;
        }
        let record = listing.get(at..at + len)?;
        let name = record.get(33..33 + *record.get(32)? as usize)?;
        if name.split(|b| *b == b';').next()?.eq_ignore_ascii_case(b"SYSTEM.CNF") {
            break extent(record)?;
        }
        at += len;
    };
    let text = String::from_utf8_lossy(&read(begins, length.min(2048))?).into_owned();
    let boot = text.lines().find(|line| line.trim_start().to_ascii_uppercase().starts_with("BOOT2"))?;
    let program = boot.split(['\\', '/', ':']).next_back()?.split(';').next()?.trim();
    let (letters, digits) = program.split_once('_')?;
    let digits: String = digits.chars().filter(char::is_ascii_digit).collect();
    (letters.len() == 4 && letters.bytes().all(|b| b.is_ascii_alphanumeric()) && digits.len() == 5).then(|| format!("{}-{digits}", letters.to_ascii_uppercase()))
}

/// Whether a file is a PlayStation 2 BIOS, by the table of contents every one has near its start.
fn is_ps2_bios(path: &Path) -> bool {
    const LEAST: u64 = 2 * 1024 * 1024;
    const MARK: &[u8] = b"ROMDIR";
    let Ok(file) = std::fs::File::open(path) else { return false };
    if file.metadata().map_or(true, |m| m.len() < LEAST || m.len() > MAX_BIOS_BYTES) {
        return false;
    }
    let mut head = Vec::new();
    file.take(512 * 1024).read_to_end(&mut head).is_ok() && head.windows(MARK.len()).any(|w| w == MARK)
}

/// Small files in the drive's BIOS folders, wherever under them they are, by name alone.
fn bios_files(root: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = Vec::new();
    for dir in BIOS_DIRS.iter().map(|d| root.join(d)).filter(|d| d.is_dir()) {
        for file in tree(&dir, &[], "").unwrap_or_default() {
            let name = file.path.rsplit('/').next().unwrap_or_default().to_string();
            if file.size <= MAX_BIOS_BYTES && out.len() < MAX_BIOS_FILES && !out.iter().any(|(n, _)| n.eq_ignore_ascii_case(&name)) {
                out.push((name, file.from));
            }
        }
    }
    out
}

fn pcsx2(root: &Path) -> Option<PathBuf> {
    PCSX2_DIRS.iter().map(|dir| root.join(dir)).find(|dir| PCSX2_EXES.iter().any(|exe| dir.join(exe).is_file()))
}

fn core_file(retroarch: &Path, core: &str) -> PathBuf {
    retroarch.join("cores").join(format!("{core}_libretro.dll"))
}

/// The cores of `system` that are on the drive, best first.
fn cores_there(retroarch: &Path, system: &str) -> Vec<(&'static str, &'static str)> {
    if !retroarch.join(RETROARCH_EXE).is_file() {
        return Vec::new();
    }
    let known = CORES.iter().find(|c| c.system == system).map_or(&[][..], |c| c.cores);
    known.iter().copied().filter(|(core, _)| core_file(retroarch, core).is_file()).collect()
}

/// Whether a save called `stem` is one of a game's, whose files are called `names`: by that
/// very name, or with the number of a memory card after it ("Game (USA)_1").
fn is_save_of(stem: &str, names: &[String]) -> bool {
    names.iter().any(|name| match stem.strip_prefix(name.as_str()) {
        Some("") => true,
        Some(rest) => rest.strip_prefix(['_', '.']).is_some_and(|n| n.len() <= 2 && n.bytes().all(|b| b.is_ascii_alphanumeric())),
        None => false,
    })
}

/// A save's place in the emulator's own folder, from its id under the games folder.
fn place_of(found: &Found) -> Option<String> {
    if found.core == saves::PCSX2 {
        return Some(format!("{}/{}", if found.kind == "state" { "sstates" } else { "memcards" }, found.name));
    }
    let (_, tail) = split_root(&found.id)?;
    Some(format!("{}/{tail}", if found.kind == "state" { "states" } else { "saves" }))
}

/// A RetroArch save's id cut into the folder its core's folder is in, and the rest.
fn split_root(id: &str) -> Option<(&'static str, &str)> {
    // The longest first: "Saves/RetroArch" is above "Saves/RetroArch/saves".
    let mut roots = saves::SAVE_ROOTS;
    roots.sort_by_key(|root| std::cmp::Reverse(root.len()));
    roots.iter().find_map(|root| Some((*root, id.strip_prefix(root)?.strip_prefix('/')?)))
}

/// Where under the games folder a save made on another computer belongs: where that very save
/// is already, or beside the emulator's newest save of that kind, or in its usual folder.
/// None when `place` is not the place of a save of that emulator.
fn home_of(arcade: &Arcade, found: &[Found], emulator: &str, place: &str) -> Option<String> {
    let parts: Vec<&str> = place.split('/').collect();
    if parts.len() < 2 || parts.len() > MAX_DEPTH || !parts.iter().all(|part| plain_name(part)) {
        return None;
    }
    let (kind, _) = saves::classify(parts[parts.len() - 1])?;
    let right = match (emulator, parts[0]) {
        (RETROARCH, "saves") => kind == "battery" && parts.len() >= 3,
        (RETROARCH, "states") => kind == "state" && parts.len() >= 3,
        (PCSX2, "memcards") => kind == "battery" && parts.len() == 2,
        (PCSX2, "sstates") => kind == "state" && parts.len() == 2,
        _ => false,
    };
    if !right {
        return None;
    }
    let ours = |f: &&Found| (f.core == saves::PCSX2) == (emulator == PCSX2);
    if let Some(there) = found.iter().filter(ours).find(|f| place_of(f).is_some_and(|p| p.eq_ignore_ascii_case(place))) {
        return Some(there.id.clone());
    }
    let beside = found.iter().filter(ours).find(|f| f.kind == kind);
    let tail = parts[1..].join("/");
    let on_the_drive = |dir: &Path| dir.strip_prefix(arcade.root()).ok().map(|d| d.to_string_lossy().replace('\\', "/"));
    let dir = match emulator {
        RETROARCH => match beside.and_then(|f| split_root(&f.id)) {
            Some((root, _)) => root.to_string(),
            // RetroArch's own folder when saves.rs reads it there, else the drive's Saves.
            None => on_the_drive(&arcade.retroarch().join(parts[0])).filter(|dir| saves::SAVE_ROOTS.contains(&dir.as_str())).unwrap_or_else(|| format!("Saves/RetroArch/{}", parts[0])),
        },
        _ => match beside {
            Some(f) => f.id.rsplit_once('/')?.0.to_string(),
            None if arcade.root().join("Saves").is_dir() => format!("Saves/PCSX2/{}", parts[0]),
            None => format!("{}/{}", on_the_drive(&pcsx2(arcade.root())?)?, parts[0]),
        },
    };
    Some(format!("{dir}/{tail}"))
}

impl Here {
    pub fn new(store: PathBuf) -> Self {
        Self { store, sets: Mutex::new(Vec::new()) }
    }

    /// This castle's own name, made the first time it is asked for.
    fn castle(&self) -> ArcadeResult<String> {
        let file = self.store.join(ID_FILE);
        let kept = || std::fs::read_to_string(&file).ok().map(|id| id.trim().to_string()).filter(|id| id.len() == 32 && id.bytes().all(|b| b.is_ascii_hexdigit()));
        if let Some(id) = kept() {
            return Ok(id);
        }
        let _guard = self.sets.lock();
        if let Some(id) = kept() {
            return Ok(id);
        }
        let id = crate::random_hex(16);
        std::fs::create_dir_all(&self.store).and_then(|()| std::fs::write(&file, &id)).map_err(|_| "storage error".to_string())?;
        Ok(id)
    }

    /// Which systems can be played on another computer, with what.
    pub fn overview(&self, arcade: &Arcade) -> ArcadeResult<Overview> {
        let retroarch = arcade.retroarch();
        let mut systems: HashMap<String, Playable> =
            CORES.iter().filter(|c| !cores_there(&retroarch, c.system).is_empty()).map(|c| (c.system.to_string(), Playable { emulator: RETROARCH, states_only: c.states_only })).collect();
        if pcsx2(arcade.root()).is_some() {
            systems.insert(PCSX2_SYSTEM.into(), Playable { emulator: PCSX2, states_only: false });
        }
        Ok(Overview { castle: self.castle()?, systems })
    }

    /// Lists the files of a set, by an id `plan` gave.
    fn list(&self, arcade: &Arcade, id: &str) -> ArcadeResult<Set> {
        let root = arcade.root();
        let unknown = || "there is no such set".to_string();
        let (kind, rest) = id.split_once(':').ok_or_else(unknown)?;
        let files = match (kind, rest) {
            ("emulator", RETROARCH) => {
                let dir = arcade.retroarch();
                if !dir.join(RETROARCH_EXE).is_file() {
                    return Err("RetroArch is not on the drive".into());
                }
                let mut files = tree(&dir, &RETROARCH_LEAVE, "")?;
                // A BIOS the drive keeps outside RetroArch is put where its cores look for one.
                for (name, from) in bios_files(root) {
                    let path = format!("system/{name}");
                    if !files.iter().any(|f| f.path.eq_ignore_ascii_case(&path)) {
                        files.extend(one_file(&from, &path));
                    }
                }
                files
            }
            ("core", core) => {
                let known = CORES.iter().any(|c| c.cores.iter().any(|(name, _)| *name == core));
                let file = known.then(|| one_file(&core_file(&arcade.retroarch(), core), &format!("cores/{core}_libretro.dll"))).flatten();
                vec![file.ok_or("that core is not on the drive")?]
            }
            ("emulator", PCSX2) => tree(&pcsx2(root).ok_or("PCSX2 is not on the drive")?, &PCSX2_LEAVE, "")?,
            ("bios", PCSX2) => {
                let found = bios_files(root);
                let stem = |name: &str| name.split('.').next().unwrap_or_default().to_ascii_lowercase();
                let bioses: Vec<String> = found.iter().filter(|(_, from)| is_ps2_bios(from)).map(|(name, _)| stem(name)).collect();
                found.iter().filter(|(name, _)| bioses.contains(&stem(name))).filter_map(|(name, from)| one_file(from, &format!("bios/{name}"))).collect()
            }
            ("game", rest) => {
                let mut parts = rest.rsplitn(3, ':');
                let mut number = || parts.next().and_then(|n| n.parse::<usize>().ok()).ok_or_else(unknown);
                let (disc, game) = (number()?, number()?);
                let system = parts.next().ok_or_else(unknown)?;
                let (_, _, rom, _) = arcade.files_of(system, game, disc)?;
                game_files(&rom)?
            }
            _ => return Err(unknown()),
        };
        Ok(Set::of(files))
    }

    /// A set by its id, listed afresh unless `stamp` names the one listed lately.
    fn set(&self, arcade: &Arcade, id: &str, stamp: Option<&str>) -> Result<Arc<Set>, Refused> {
        let mut kept = self.sets.lock().map_err(|_| "storage error")?;
        if let Some(stamp) = stamp {
            if let Some((_, set)) = kept.iter().find(|(name, set)| name == id && set.stamp == stamp) {
                return Ok(set.clone());
            }
        }
        let set = Arc::new(self.list(arcade, id)?);
        kept.retain(|(name, _)| name != id);
        kept.push((id.to_string(), set.clone()));
        if kept.len() > SETS_KEPT {
            kept.remove(0);
        }
        match stamp {
            Some(stamp) if set.stamp != stamp => Err(Refused::Changed),
            _ => Ok(set),
        }
    }

    fn set_ref(&self, arcade: &Arcade, id: String, kind: &'static str, name: String) -> ArcadeResult<SetRef> {
        let set = self.set(arcade, &id, None).map_err(|why| match why {
            Refused::Changed => "the files changed just now: try again".to_string(),
            Refused::Other(words) => words,
        })?;
        Ok(SetRef { id, kind, name, stamp: set.stamp.clone(), files: set.files.len(), bytes: set.bytes })
    }

    /// Everything another computer needs to play one disc of a game, and the game's newest saves.
    pub fn plan(&self, arcade: &Arcade, store: &Saves, system: &str, game: usize, disc: usize) -> ArcadeResult<Plan> {
        let (title, label, rom, all) = arcade.files_of(system, game, disc)?;
        let found = saves::discover(arcade.root());
        let names: Vec<String> = all.iter().filter_map(|f| f.file_stem()).map(|s| s.to_string_lossy().into_owned()).chain((all.len() > 1).then(|| title.clone())).collect();
        let mut sets = Vec::new();
        let (emulator, core, states_only, wanted): (&'static str, &str, bool, Vec<&Found>) = if system == PCSX2_SYSTEM {
            if pcsx2(arcade.root()).is_none() {
                return Err("PCSX2 is not on the drive".into());
            }
            sets.push(self.set_ref(arcade, format!("emulator:{PCSX2}"), "emulator", "PCSX2".into())?);
            let bios = self.set_ref(arcade, format!("bios:{PCSX2}"), "bios", "PlayStation 2 BIOS".into())?;
            if bios.files > 0 {
                sets.push(bios);
            }
            // Every game shares the memory cards; a state is named by the disc's serial.
            let serial = ps2_serial(&rom);
            let own = |f: &Found| f.kind == "battery" || serial.as_ref().is_some_and(|s| f.name.starts_with(s.as_str()));
            (PCSX2, "", false, found.iter().filter(|f| f.core == saves::PCSX2 && own(f)).collect())
        } else {
            let spec = CORES.iter().find(|c| c.system == system).ok_or("games of this system cannot be played on another computer yet")?;
            let there = cores_there(&arcade.retroarch(), system);
            let gamecube = arcade.gamecube_codes(&all);
            let belongs = |f: &Found| is_save_of(&f.stem, &names) || saves::gci_code(&f.name).is_some_and(|code| gamecube.iter().any(|c| c.eq_ignore_ascii_case(code)));
            // The core this game was last played with, when it is one on the drive: a save made
            // with one core is not seen by another.
            let last = found.iter().filter(|f| belongs(f)).find_map(|f| there.iter().find(|(_, folder)| folder.eq_ignore_ascii_case(&f.core)));
            let (core, folder) = *last.or(there.first()).ok_or("RetroArch, or a core for this system, is not on the drive")?;
            sets.push(self.set_ref(arcade, format!("emulator:{RETROARCH}"), "emulator", "RetroArch".into())?);
            sets.push(self.set_ref(arcade, format!("core:{core}"), "core", folder.to_string())?);
            let library = arcade.rom_index();
            let of_core: Vec<&Found> = found.iter().filter(|f| f.core.eq_ignore_ascii_case(folder)).collect();
            let shared = of_core.iter().filter(|f| f.kind == "battery" && !belongs(f) && !library.keys().any(|name| is_save_of(&f.stem, std::slice::from_ref(name))) && saves::gci_code(&f.name).is_none());
            let wanted = of_core.iter().filter(|f| belongs(f)).chain(shared.take(MAX_SHARED_SAVES)).copied().collect();
            (RETROARCH, core, spec.states_only, wanted)
        };
        let name = if label.is_empty() { title.clone() } else { format!("{title} ({label})") };
        sets.push(self.set_ref(arcade, format!("game:{system}:{game}:{disc}"), "game", name)?);

        // The newest first (`discover` lists them so): of two copies of one save, the newer.
        let mut places: Vec<(String, &Found)> = Vec::new();
        let mut states = 0;
        for f in wanted {
            let Some(place) = place_of(f).filter(|p| p.split('/').all(plain_name)) else { continue };
            if places.iter().any(|(p, _)| p.eq_ignore_ascii_case(&place)) {
                continue;
            }
            if f.kind == "state" {
                states += 1;
                if states > MAX_STATES {
                    continue;
                }
            }
            places.push((place, f));
        }
        let ids: Vec<String> = places.iter().map(|(_, f)| f.id.clone()).collect();
        let hashes = store.fingerprints(arcade.root(), &ids)?;
        let held = places.into_iter().filter_map(|(place, f)| Some(HeldSave { place, kind: f.kind, hash: hashes.get(&f.id)?.clone(), size: f.size, modified: f.modified })).collect();

        let on_drive = rom.strip_prefix(arcade.root()).map(|p| p.to_string_lossy().replace('\\', "/")).unwrap_or_default();
        Ok(Plan {
            castle: self.castle()?,
            system: system.to_string(),
            title,
            label,
            emulator,
            core: core.to_string(),
            key: hex(&Sha256::digest(format!("{system}\n{on_drive}").as_bytes())[..16]),
            rom: rom.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default(),
            states_only,
            sets,
            saves: held,
        })
    }

    /// The files of a set, in the order its bytes come.
    pub fn files(&self, arcade: &Arcade, id: &str, stamp: &str) -> Result<Listing, Refused> {
        let set = self.set(arcade, id, Some(stamp))?;
        let hash = if id.starts_with("game:") { Some(set.game_hash()?) } else { None };
        Ok(Listing { stamp: set.stamp.clone(), hash, bytes: set.bytes, files: set.files.iter().map(|f| ListedFile { path: f.path.clone(), size: f.size, modified: f.modified }).collect() })
    }

    /// A piece of a set and its SHA-256.
    pub fn piece(&self, arcade: &Arcade, id: &str, stamp: &str, at: u64, size: u64) -> Result<(Vec<u8>, String), Refused> {
        let bytes = self.set(arcade, id, Some(stamp))?.read(at, size)?;
        let hash = hex(&Sha256::digest(&bytes));
        Ok((bytes, hash))
    }

    /// Takes back a save made on another computer (see `Saves::receive`).
    pub fn take_back(&self, arcade: &Arcade, store: &Saves, emulator: &str, place: &str, sent: &SentSave, bytes: &[u8]) -> ArcadeResult<Received> {
        if saves::fingerprint(bytes) != sent.hash {
            return Err("the save did not arrive whole: send it again".into());
        }
        let home = home_of(arcade, &saves::discover(arcade.root()), emulator, place).ok_or("that is not a save this castle keeps")?;
        store.receive(arcade.root(), &home, bytes, &sent.base, sent.replace)
    }
}

/// What comes with a save sent back.
pub struct SentSave {
    /// The fingerprint of the bytes themselves.
    pub hash: String,
    /// The fingerprint of the castle's save it was played from; "" for none.
    pub base: String,
    /// Put it in place even though the castle's save changed meanwhile.
    pub replace: bool,
}

// ---- the calls ----
//
// Granted as the rest of the Arcade is (grants.rs): an admin's.

/// Where a save comes back. Its body is the save, which the activity record does not read.
pub const SAVE_CALL: &str = "/arcade/here/save";

fn refused(why: Refused) -> ApiError {
    match why {
        Refused::Changed => ApiError(StatusCode::PRECONDITION_FAILED, "those files changed on the castle: start again".into()),
        Refused::Other(words) => ApiError(StatusCode::CONFLICT, words),
    }
}

/// Runs one action off the async threads: these read the games drive.
async fn here_call<T, F>(st: Shared, action: F) -> ApiResult<T>
where
    T: Send + 'static,
    F: FnOnce(&AppState, &Arcade) -> Result<T, Refused> + Send + 'static,
{
    tokio::task::spawn_blocking(move || match st.arcade.read().ok().and_then(|slot| slot.clone()) {
        Some(arcade) => action(&st, &arcade).map_err(refused),
        None => Err(ApiError(StatusCode::NOT_FOUND, "this box was not started with --arcade".into())),
    })
    .await
    .map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

async fn overview(State(st): State<Shared>) -> ApiResult<Json<Overview>> {
    here_call(st, |st, arcade| Ok(st.here.overview(arcade)?)).await.map(Json)
}

#[derive(Deserialize)]
struct PlanQuery {
    system: String,
    game: usize,
    #[serde(default)]
    disc: usize,
}

async fn plan(State(st): State<Shared>, Query(q): Query<PlanQuery>) -> ApiResult<Json<Plan>> {
    here_call(st, move |st, arcade| Ok(st.here.plan(arcade, &st.saves, &q.system, q.game, q.disc)?)).await.map(Json)
}

#[derive(Deserialize)]
struct SetQuery {
    set: String,
    stamp: String,
}

async fn files(State(st): State<Shared>, Query(q): Query<SetQuery>) -> ApiResult<Json<Listing>> {
    here_call(st, move |st, arcade| st.here.files(arcade, &q.set, &q.stamp)).await.map(Json)
}

#[derive(Deserialize)]
struct PieceQuery {
    set: String,
    stamp: String,
    at: u64,
    size: u64,
}

/// Bytes with their SHA-256, which the app checks before it keeps them.
fn hashed(bytes: Vec<u8>, hash: &str) -> Response {
    let mut res = Response::new(Body::from(bytes));
    let headers = res.headers_mut();
    headers.insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    headers.insert(header::X_CONTENT_TYPE_OPTIONS, HeaderValue::from_static("nosniff"));
    headers.insert(header::CONTENT_DISPOSITION, HeaderValue::from_static("attachment"));
    if let Ok(v) = HeaderValue::from_str(hash) {
        headers.insert(HeaderName::from_static(PIECE_HASH), v);
    }
    res
}

async fn piece(State(st): State<Shared>, Query(q): Query<PieceQuery>) -> ApiResult<Response> {
    let (bytes, hash) = here_call(st, move |st, arcade| st.here.piece(arcade, &q.set, &q.stamp, q.at, q.size)).await?;
    Ok(hashed(bytes, &hash))
}

#[derive(Deserialize)]
struct VersionQuery {
    hash: String,
}

/// One save `plan` named, by its fingerprint.
async fn save_get(State(st): State<Shared>, Query(q): Query<VersionQuery>) -> ApiResult<Response> {
    let hash = q.hash.clone();
    let bytes = here_call(st, move |st, _| Ok(st.saves.version(&q.hash)?)).await?;
    Ok(hashed(bytes, &hash))
}

#[derive(Deserialize)]
struct TakeBackQuery {
    emulator: String,
    place: String,
    hash: String,
    #[serde(default)]
    base: String,
    #[serde(default)]
    replace: bool,
}

async fn save_put(State(st): State<Shared>, Query(q): Query<TakeBackQuery>, body: Bytes) -> ApiResult<Json<serde_json::Value>> {
    let sent = SentSave { hash: q.hash, base: q.base, replace: q.replace };
    let kept = here_call(st, move |st, arcade| Ok(st.here.take_back(arcade, &st.saves, &q.emulator, &q.place, &sent, &body)?)).await?;
    if kept == Received::Playing {
        return Ok(Json(serde_json::json!({ "kept": "aside", "playing": true })));
    }
    Ok(Json(serde_json::json!({ "kept": kept })))
}

pub fn routes() -> crate::Calls {
    crate::Calls::new()
        .route("/arcade/here", get(overview))
        .route("/arcade/here/plan", get(plan))
        .route("/arcade/here/files", get(files))
        .route("/arcade/here/piece", get(piece))
        .route(SAVE_CALL, get(save_get).put(save_put).layer(DefaultBodyLimit::max(MAX_SAVE)))
}

/// The files that make up a game: the file itself, and the track files a sheet names, which
/// sit beside it. A track that is not there makes the game unplayable anywhere.
fn game_files(rom: &Path) -> ArcadeResult<Vec<SetFile>> {
    const MAX_SHEET_BYTES: u64 = 64 * 1024;
    let name = rom.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default();
    if !plain_name(&name) {
        return Err("this game's file has a name another computer cannot keep".into());
    }
    let own = one_file(rom, &name).ok_or("that game file is not on the drive")?;
    let extension = rom.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    let mut files = vec![];
    if own.size <= MAX_SHEET_BYTES && (extension == "cue" || extension == "gdi") {
        let text = std::fs::read(rom).map_err(|_| "the games drive could not be read".to_string())?;
        let text = String::from_utf8_lossy(&text);
        let tracks: Vec<String> = if extension == "cue" { text.lines().filter_map(cue_track).map(str::to_string).collect() } else { text.lines().filter_map(gdi_track).collect() };
        for track in tracks {
            if !plain_name(&track) {
                return Err("this game's sheet names a file that is not beside it".into());
            }
            let from = rom.with_file_name(&track);
            files.push(one_file(&from, &track).ok_or_else(|| format!("part of this game is not on the drive: {track}"))?);
        }
    }
    files.push(own);
    Ok(files)
}

/// The file a line of a .gdi sheet names: `1 0 4 2352 "track01.bin" 0` or without the quotes.
fn gdi_track(line: &str) -> Option<String> {
    let mut rest = line.trim();
    for _ in 0..4 {
        let (number, after) = rest.split_once(char::is_whitespace)?;
        number.parse::<u64>().ok()?;
        rest = after.trim_start();
    }
    match rest.strip_prefix('"') {
        Some(quoted) => quoted.split('"').next().map(str::to_string),
        None => rest.split_whitespace().next().map(str::to_string),
    }
}

#[cfg(test)]
#[path = "arcade_here_tests.rs"]
mod tests;

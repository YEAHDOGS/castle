//! Play on this computer: the laptop's half (castled/src/arcade_here.rs is the castle's).
//!
//! The window fetches (it is what speaks to a castle, through its sealed channel when the
//! castle is reached at castle.dogs.red; app/src/lib/arcade-here.js) and hands every piece to
//! this module, which checks it, writes it, starts the emulator and watches the saves.
//!
//! Everything is kept in the app's local data folder, one folder for each castle:
//!
//! ```text
//! arcade/<castle>/
//!   emulators/retroarch/   the castle's copy, with cores/, and saves/ and states/ of this computer
//!   emulators/pcsx2/       the same, with bios/, memcards/ and sstates/
//!   games/<key>/           a game's files
//!   kept/<slot>.json       what a set is and which files it has; <slot>.at how far it got
//!   saves-<emulator>.json  for each save here, the castle's version it goes back to
//! ```
//!
//! What arrives. A set is one long run of bytes, its files one after the other. A piece is
//! written only when it begins exactly where the last one ended and its SHA-256 is the one the
//! castle gave; how far the run got is written down after the bytes are, so a fetch cut short
//! at any moment carries on from there. A file has its real name only once it is whole.
//!
//! What runs. The castle names a system, a game and a disc, never a program: the program is
//! one of the names in `EMULATORS`, in this module's own folder, and the command is put
//! together here. Every path that arrives is checked to stay inside the folder it is for.
//!
//! Saves. A save here that differs from the castle's version it came from has not been sent.
//! It is never written over by a fetch, and its emulator cannot be removed until it is sent.
//! That is worked out from the files themselves, so a save made while Castle was closed, or
//! before the computer lost its power, is found the next time.

use std::collections::{BTreeMap, HashMap, HashSet};
use std::io::{Read, Seek, SeekFrom, Write};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};
use std::sync::Mutex;
use std::time::{Instant, SystemTime, UNIX_EPOCH};

use serde::{Deserialize, Serialize};
use serde_json::json;
use tauri::ipc::{InvokeBody, Request, Response};
use tauri::{Emitter, Manager};

const FOLDER: &str = "arcade";
/// Told to the window when the emulator has closed.
const EVENT: &str = "castle-here";
const PART: &str = ".castle-part";
const MAX_FILES: usize = 60_000;
/// Left free on the drive whatever is fetched.
const KEEP_FREE: u64 = 1024 * 1024 * 1024;
/// Files this large are flushed to the disk before how far the fetch got is written down.
const FLUSH_FROM: u64 = 1024 * 1024;
const RETROARCH: &str = "retroarch";
const PCSX2: &str = "pcsx2";
/// The settings RetroArch is started with on top of its own.
const RETROARCH_SETTINGS: &str = "castle-here.cfg";

/// An emulator this computer may start: the names its program goes by, and its folders of
/// in-game saves and of save states.
struct Emulator {
  id: &'static str,
  programs: &'static [&'static str],
  saves: &'static str,
  states: &'static str,
}

static EMULATORS: [Emulator; 2] = [
  Emulator { id: RETROARCH, programs: &["retroarch.exe"], saves: "saves", states: "states" },
  Emulator { id: PCSX2, programs: &["pcsx2-qt.exe", "pcsx2-qtx64-avx2.exe", "pcsx2-qtx64.exe"], saves: "memcards", states: "sstates" },
];

// The same names as castled/src/saves.rs (`classify`): what it would not take is not sent.
const BATTERY: [&str; 12] = ["srm", "sav", "mcr", "mcd", "ps2", "gci", "dsv", "sra", "eep", "fla", "mpk", "nv"];
const STATES: [&str; 2] = ["p2s", "ppst"];
const MAX_SAVE: u64 = 64 * 1024 * 1024;

type Here<T> = Result<T, String>;

fn emulator(id: &str) -> Here<&'static Emulator> {
  EMULATORS.iter().find(|e| e.id == id).ok_or_else(|| "this computer does not know that emulator".to_string())
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
pub struct FileLine {
  path: String,
  size: u64,
  modified: u64,
}

/// What the window says a set is, from the castle's plan (castled `SetRef`, `Plan`).
#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(rename_all = "camelCase", default)]
pub struct About {
  /// emulator, core, bios or game.
  kind: String,
  emulator: String,
  core: String,
  /// What the castle calls the set. Only ever handed back to the window.
  id: String,
  key: String,
  system: String,
  title: String,
  label: String,
  rom: String,
  stamp: String,
  hash: String,
  bytes: u64,
}

/// A set as it is written down.
#[derive(Serialize, Deserialize, Clone)]
struct Record {
  about: About,
  files: Vec<FileLine>,
  /// Files that were here already, from a fetch of an older list: not asked for again.
  skip: Vec<usize>,
  whole: bool,
  /// When it was last fetched or played, milliseconds since 1970.
  at: u64,
}

/// One set on this computer, as the window shows it.
#[derive(Serialize, Debug)]
pub struct Kept {
  slot: String,
  #[serde(flatten)]
  about: About,
  have: u64,
  whole: bool,
  at: u64,
}

/// What is still to come of a set: `[from, to)` runs of it, in order.
#[derive(Serialize, Debug, PartialEq)]
pub struct Needed {
  slot: String,
  have: u64,
  bytes: u64,
  runs: Vec<(u64, u64)>,
}

#[derive(Serialize, Deserialize, Clone, Default, Debug)]
#[serde(default)]
struct SaveNote {
  /// The castle's version this save goes back to; "" when the castle has none.
  base: String,
  /// The file as it was last read. A memory card can change without its size or time changing.
  hash: String,
  size: u64,
  modified: u64,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct LocalSave {
  emulator: &'static str,
  place: String,
  hash: String,
  base: String,
  size: u64,
  /// It is not what the castle has: to be sent.
  changed: bool,
}

#[derive(Serialize, Clone)]
pub struct Playing {
  castle: String,
  key: String,
  title: String,
  emulator: String,
  since: u64,
}

struct Fetch {
  record: Record,
  position: u64,
}

#[derive(Default)]
pub struct State {
  /// Sets being fetched, by castle and slot.
  fetching: Mutex<HashMap<(String, String), Fetch>>,
  playing: Mutex<Option<Playing>>,
  /// Held while saves are read, written or noted.
  saves: Mutex<()>,
}

fn now_ms() -> u64 {
  SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

fn millis(meta: &std::fs::Metadata) -> u64 {
  meta.modified().ok().and_then(|t| t.duration_since(UNIX_EPOCH).ok()).map_or(0, |d| d.as_millis() as u64)
}

fn fingerprint(bytes: &[u8]) -> String {
  ring::digest::digest(&ring::digest::SHA256, bytes).as_ref().iter().map(|b| format!("{b:02x}")).collect()
}

fn is_hex(s: &str, len: usize) -> bool {
  s.len() == len && s.bytes().all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
}

/// A file or folder name with no path in it that Windows can hold.
fn plain_name(name: &str) -> bool {
  const KEPT: [&str; 4] = ["con", "prn", "aux", "nul"];
  let base = name.split('.').next().unwrap_or("").trim_end().to_ascii_lowercase();
  let port = base.len() == 4 && (base.starts_with("com") || base.starts_with("lpt")) && base.ends_with(|c: char| c.is_ascii_digit());
  !name.is_empty()
    && name.len() <= 240
    && !name.ends_with([' ', '.'])
    && !name.chars().any(|c| c.is_control() || "<>:\"/\\|?*".contains(c))
    && !KEPT.contains(&base.as_str())
    && !port
}

fn safe_path(path: &str) -> bool {
  path.split('/').count() <= 16 && path.split('/').all(plain_name)
}

/// Joined part by part, so it is written the way this computer writes a path.
fn under(dir: &Path, path: &str) -> PathBuf {
  path.split('/').fold(dir.to_path_buf(), |at, part| at.join(part))
}

fn write_whole(path: &Path, bytes: &[u8]) -> std::io::Result<()> {
  if let Some(dir) = path.parent() {
    std::fs::create_dir_all(dir)?;
  }
  let tmp = path.with_file_name(format!("{}.castle-tmp", path.file_name().unwrap_or_default().to_string_lossy()));
  let mut file = std::fs::File::create(&tmp)?;
  file.write_all(bytes)?;
  file.sync_data()?;
  drop(file);
  std::fs::rename(&tmp, path)
}

fn disk_words(e: std::io::Error) -> String {
  // ERROR_HANDLE_DISK_FULL and ERROR_DISK_FULL; ENOSPC elsewhere.
  let full: &[i32] = if cfg!(windows) { &[39, 112] } else { &[28] };
  if e.raw_os_error().is_some_and(|code| full.contains(&code)) {
    "This computer's drive is full.".into()
  } else {
    format!("This computer could not write the file: {e}")
  }
}

/// Bytes free on the drive `dir` is on, when this computer says.
#[cfg(windows)]
fn free_space(dir: &Path) -> Option<u64> {
  use std::os::windows::ffi::OsStrExt;
  #[link(name = "kernel32")]
  extern "system" {
    fn GetDiskFreeSpaceExW(dir: *const u16, for_me: *mut u64, total: *mut u64, free: *mut u64) -> i32;
  }
  let there = dir.ancestors().find(|d| d.is_dir())?;
  let wide: Vec<u16> = there.as_os_str().encode_wide().chain(Some(0)).collect();
  let mut free = 0u64;
  // SAFETY: `wide` is a terminated wide string; the two unused answers may be null.
  let ok = unsafe { GetDiskFreeSpaceExW(wide.as_ptr(), &mut free, std::ptr::null_mut(), std::ptr::null_mut()) };
  (ok != 0).then_some(free)
}

#[cfg(not(windows))]
fn free_space(_dir: &Path) -> Option<u64> {
  None
}

/// Whether a program is running: Windows lets nobody open one for writing while it is.
fn in_use(program: &Path) -> bool {
  cfg!(windows) && program.is_file() && std::fs::OpenOptions::new().write(true).open(program).is_err()
}

// ---- one castle's folder ----

/// The folder of one castle. Every method works on files alone, so the tests run it as it is.
#[derive(Clone)]
struct Shelf {
  dir: PathBuf,
}

impl Shelf {
  fn of(base: &Path, castle: &str) -> Here<Self> {
    if !is_hex(castle, 32) {
      return Err("that is not a castle's name".into());
    }
    // Short, so the emulators' own deep folders stay within what Windows programs can open.
    Ok(Self { dir: base.join(&castle[..12]) })
  }

  fn emulator_dir(&self, id: &str) -> PathBuf {
    self.dir.join("emulators").join(id)
  }

  fn game_dir(&self, key: &str) -> PathBuf {
    self.dir.join("games").join(key)
  }

  fn is_open(&self, emulator: &Emulator) -> bool {
    emulator.programs.iter().any(|p| in_use(&self.emulator_dir(emulator.id).join(p)))
  }

  /// What a set is called here, and the folder its files go in.
  fn slot(&self, about: &About) -> Here<(String, PathBuf)> {
    let core = |c: &str| !c.is_empty() && c.len() <= 60 && c.bytes().all(|b| b.is_ascii_alphanumeric() || b == b'_' || b == b'-');
    match about.kind.as_str() {
      "emulator" => Ok((format!("emulator-{}", emulator(&about.emulator)?.id), self.emulator_dir(&about.emulator))),
      "bios" if about.emulator == PCSX2 => Ok(("bios-pcsx2".into(), self.emulator_dir(PCSX2))),
      "core" if about.emulator == RETROARCH && core(&about.core) => Ok((format!("core-{}", about.core), self.emulator_dir(RETROARCH))),
      "game" if is_hex(&about.key, 32) => Ok((format!("game-{}", about.key), self.game_dir(&about.key))),
      _ => Err("that is not something this computer keeps".into()),
    }
  }

  fn record_file(&self, slot: &str) -> PathBuf {
    self.dir.join("kept").join(format!("{slot}.json"))
  }

  fn at_file(&self, slot: &str) -> PathBuf {
    self.dir.join("kept").join(format!("{slot}.at"))
  }

  fn record(&self, slot: &str) -> Option<Record> {
    serde_json::from_slice(&std::fs::read(self.record_file(slot)).ok()?).ok()
  }

  fn position(&self, slot: &str) -> u64 {
    std::fs::read_to_string(self.at_file(slot)).ok().and_then(|text| text.trim().parse().ok()).unwrap_or(0)
  }

  fn write_position(&self, slot: &str, position: u64) -> Here<()> {
    write_whole(&self.at_file(slot), position.to_string().as_bytes()).map_err(disk_words)
  }

  fn write_record(&self, slot: &str, record: &Record) -> Here<()> {
    write_whole(&self.record_file(slot), &serde_json::to_vec(record).map_err(|e| e.to_string())?).map_err(disk_words)
  }

  fn forget(&self, slot: &str) {
    let _ = std::fs::remove_file(self.record_file(slot));
    let _ = std::fs::remove_file(self.at_file(slot));
  }

  fn is_whole(&self, slot: &str) -> bool {
    self.record(slot).is_some_and(|r| r.whole)
  }

  /// Everything fetched for this castle, the last used first.
  fn kept(&self) -> Vec<Kept> {
    let Ok(entries) = std::fs::read_dir(self.dir.join("kept")) else { return Vec::new() };
    let mut out: Vec<Kept> = entries
      .flatten()
      .filter_map(|e| e.file_name().to_string_lossy().strip_suffix(".json").map(str::to_string))
      .filter_map(|slot| {
        let record = self.record(&slot)?;
        let have = if record.whole { record.about.bytes } else { record.held(self.position(&slot)) };
        Some(Kept { slot, about: record.about, have, whole: record.whole, at: record.at })
      })
      .collect();
    out.sort_by(|a, b| b.at.cmp(&a.at));
    out
  }

  /// Begins a set, or carries on with one: checks the list and makes room for it.
  fn begin(&self, about: About, files: Vec<FileLine>) -> Here<Fetch> {
    let (slot, dir) = self.slot(&about)?;
    // An emulator's own saves are this computer's: no list may reach into them.
    let keeps_saves = |path: &str| {
      let top = path.split('/').next().unwrap_or_default().to_ascii_lowercase();
      EMULATORS.iter().any(|e| top == e.saves || top == e.states)
    };
    let fits = |path: &str| match about.kind.as_str() {
      "emulator" => !keeps_saves(path),
      "bios" => path.starts_with("bios/"),
      "core" => path == format!("cores/{}_libretro.dll", about.core),
      _ => !path.contains('/'),
    };
    let mut seen = HashSet::new();
    let sound = !files.is_empty()
      && files.len() <= MAX_FILES
      && files.iter().all(|f| safe_path(&f.path) && fits(&f.path) && !f.path.ends_with(PART) && seen.insert(f.path.to_lowercase()))
      && files.iter().try_fold(0u64, |sum, f| sum.checked_add(f.size)) == Some(about.bytes)
      && (about.kind != "game" || files.iter().any(|f| f.path == about.rom));
    if !sound {
      return Err("the castle's list of files is not one this computer can keep".into());
    }

    let before = self.record(&slot);
    let mut record = Record { about, files, skip: Vec::new(), whole: false, at: now_ms() };
    let mut position = 0;
    match before {
      // The same list: carry on where it stopped.
      Some(old) if old.about.stamp == record.about.stamp && old.files == record.files => {
        record.skip = old.skip;
        record.whole = old.whole;
        position = if old.whole { record.about.bytes } else { self.position(&slot).min(record.about.bytes) };
      }
      // Another list: what was whole and is still the same file stays.
      Some(old) => {
        let reached = if old.whole { old.about.bytes } else { self.position(&slot) };
        let mut ends = 0;
        let mut done = HashSet::new();
        for (i, f) in old.files.iter().enumerate() {
          ends += f.size;
          if ends <= reached || old.skip.contains(&i) {
            done.insert((f.path.clone(), f.size, f.modified));
          }
        }
        for (i, f) in record.files.iter().enumerate() {
          let here = || std::fs::metadata(under(&dir, &f.path)).is_ok_and(|m| m.is_file() && m.len() == f.size);
          if done.contains(&(f.path.clone(), f.size, f.modified)) && here() {
            record.skip.push(i);
          }
        }
      }
      None => {}
    }
    let left = record.about.bytes - record.held(position);
    if let Some(free) = free_space(&self.dir).filter(|free| left > 0 && *free < left + KEEP_FREE) {
      return Err(format!("There is not enough room on this computer. Free up {} and try again.", size_words(left + KEEP_FREE - free)));
    }
    std::fs::create_dir_all(&dir).map_err(disk_words)?;
    // The position goes first: the new list with the old one's position would skip bytes.
    self.write_position(&slot, position)?;
    self.write_record(&slot, &record)?;
    if !record.whole {
      for f in record.files.iter().filter(|f| f.size == 0) {
        write_whole(&under(&dir, &f.path), b"").map_err(disk_words)?;
      }
    }
    Ok(Fetch { record, position })
  }

  fn needed(&self, fetch: &Fetch) -> Here<Needed> {
    let (slot, _) = self.slot(&fetch.record.about)?;
    Ok(Needed { slot, have: fetch.record.held(fetch.position), bytes: fetch.record.about.bytes, runs: fetch.record.runs(fetch.position) })
  }

  /// Writes the next piece of a set: the one that begins where the last one ended.
  fn piece(&self, fetch: &mut Fetch, at: u64, hash: &str, bytes: &[u8]) -> Here<u64> {
    let (slot, dir) = self.slot(&fetch.record.about)?;
    let Some(&(from, to)) = fetch.record.runs(fetch.position).first() else { return Err("that set is whole already".into()) };
    if at != from || bytes.is_empty() || bytes.len() as u64 > to - from {
      return Err("that is not the next piece".into());
    }
    if fingerprint(bytes) != hash {
      return Err("a piece did not arrive as the castle sent it".into());
    }
    let mut left = bytes;
    let mut here = at;
    let mut begins = 0;
    for f in &fetch.record.files {
      let ends = begins + f.size;
      if ends > here && !left.is_empty() {
        let into = here - begins;
        let take = (f.size - into).min(left.len() as u64) as usize;
        put_part(&under(&dir, &f.path), into, &left[..take], f.size).map_err(disk_words)?;
        left = &left[take..];
        here += take as u64;
      }
      begins = ends;
    }
    fetch.position = here;
    self.write_position(&slot, here)?;
    Ok(fetch.record.held(here))
  }

  /// Ends a fetch: every file must be there, as large as the castle said.
  fn finish(&self, fetch: &mut Fetch) -> Here<()> {
    let (slot, dir) = self.slot(&fetch.record.about)?;
    if !fetch.record.runs(fetch.position).is_empty() {
      return Err("that set is not whole yet".into());
    }
    if let Some(short) = fetch.record.files.iter().find(|f| !std::fs::metadata(under(&dir, &f.path)).is_ok_and(|m| m.len() == f.size)) {
      self.forget(&slot);
      return Err(format!("{} is not as large as it should be. Try again: it is fetched from the start.", short.path));
    }
    let about = &fetch.record.about;
    if about.kind == "game" && !about.hash.is_empty() {
      let mut sum = ring::digest::Context::new(&ring::digest::SHA256);
      let mut buffer = vec![0; 1024 * 1024];
      for line in &fetch.record.files {
        let mut file = std::fs::File::open(under(&dir, &line.path)).map_err(|_| "Could not check the game.")?;
        loop {
          let n = file.read(&mut buffer).map_err(|_| "Could not check the game.")?;
          if n == 0 {
            break;
          }
          sum.update(&buffer[..n]);
        }
      }
      let hash: String = sum.finish().as_ref().iter().map(|b| format!("{b:02x}")).collect();
      if hash != about.hash {
        self.forget(&slot);
        return Err("The game did not arrive whole. Try again to fetch it from the start.".into());
      }
    }
    fetch.record.whole = true;
    fetch.record.at = now_ms();
    self.write_record(&slot, &fetch.record)
  }

  /// Takes a game, or an emulator with its cores and BIOS, off this computer.
  fn remove(&self, slot: &str) -> Here<()> {
    if let Some(key) = slot.strip_prefix("game-").filter(|key| is_hex(key, 32)) {
      // What is written down goes first: a removal cut short leaves nothing that looks whole.
      self.forget(slot);
      return remove_tree(&self.game_dir(key));
    }
    let emulator = emulator(slot.strip_prefix("emulator-").unwrap_or_default())?;
    if self.is_open(emulator) {
      return Err("Close the emulator first.".into());
    }
    if self.saves(emulator)?.iter().any(|s| s.changed) {
      return Err("It has saves your castle does not have yet. Send them first.".into());
    }
    for kept in self.kept() {
      if kept.about.kind != "game" && kept.about.emulator == emulator.id {
        self.forget(&kept.slot);
      }
    }
    self.forget(slot);
    // Even a save we cannot list or send must survive removal. Keep its notes too.
    let dir = self.emulator_dir(emulator.id);
    if !dir.try_exists().map_err(disk_words)? {
      return Ok(());
    }
    for entry in std::fs::read_dir(&dir).map_err(disk_words)? {
      let entry = entry.map_err(disk_words)?;
      let name = entry.file_name();
      if name.eq_ignore_ascii_case(emulator.saves) || name.eq_ignore_ascii_case(emulator.states) {
        continue;
      }
      if entry.file_type().map_err(disk_words)?.is_dir() {
        remove_tree(&entry.path())?;
      } else {
        std::fs::remove_file(entry.path()).map_err(disk_words)?;
      }
    }
    // Only succeeds when there are no save folders.
    let _ = std::fs::remove_dir(dir);
    Ok(())
  }

  // ---- saves ----

  fn notes_file(&self, emulator: &Emulator) -> PathBuf {
    self.dir.join(format!("saves-{}.json", emulator.id))
  }

  fn notes(&self, emulator: &Emulator) -> BTreeMap<String, SaveNote> {
    std::fs::read(self.notes_file(emulator)).ok().and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default()
  }

  fn write_notes(&self, emulator: &Emulator, notes: &BTreeMap<String, SaveNote>) -> Here<()> {
    write_whole(&self.notes_file(emulator), &serde_json::to_vec_pretty(notes).map_err(|e| e.to_string())?).map_err(disk_words)
  }

  fn save_file(&self, emulator: &Emulator, place: &str) -> Here<PathBuf> {
    if !is_save_place(emulator, place) {
      return Err("that is not a save's place".into());
    }
    Ok(under(&self.emulator_dir(emulator.id), place))
  }

  /// Every save of one emulator on this computer, and whether the castle has it.
  fn saves(&self, emulator: &'static Emulator) -> Here<Vec<LocalSave>> {
    let dir = self.emulator_dir(emulator.id);
    let mut found = Vec::new();
    for top in [emulator.saves, emulator.states] {
      walk(&dir.join(top), top, 0, &mut found);
    }
    let mut notes = self.notes(emulator);
    let mut noted = false;
    let mut out = Vec::new();
    for place in found.into_iter().filter(|place| is_save_place(emulator, place)) {
      let file = under(&dir, &place);
      let Ok(meta) = std::fs::metadata(&file) else { continue };
      if meta.len() == 0 || meta.len() > MAX_SAVE {
        continue;
      }
      let note = notes.entry(place.clone()).or_default();
      let bytes = std::fs::read(&file).map_err(|_| format!("{place} could not be read. Is the emulator still open?"))?;
      let hash = fingerprint(&bytes);
      if note.hash != hash {
        *note = SaveNote { base: std::mem::take(&mut note.base), hash, size: bytes.len() as u64, modified: millis(&meta) };
        noted = true;
      }
      out.push(LocalSave { emulator: emulator.id, changed: note.hash != note.base, hash: note.hash.clone(), base: note.base.clone(), size: note.size, place });
    }
    if noted {
      self.write_notes(emulator, &notes)?;
    }
    Ok(out)
  }

  /// Puts the castle's version of a save in place. One here that was never sent stays, unless
  /// the person chose the castle's (`over`).
  fn put_save(&self, emulator: &'static Emulator, place: &str, hash: &str, bytes: &[u8], over: bool) -> Here<()> {
    let file = self.save_file(emulator, place)?;
    if fingerprint(bytes) != hash {
      return Err("the save did not arrive as the castle sent it".into());
    }
    // Check this exact file even if it was too large or too deep for the inventory.
    if !over && file.try_exists().map_err(|_| "Could not check the save on this computer.")? {
      let notes = self.notes(emulator);
      let base = notes.iter().find(|(name, _)| name.eq_ignore_ascii_case(place)).map(|(_, note)| &note.base);
      let meta = std::fs::metadata(&file).map_err(|_| "Could not check the save on this computer.")?;
      if meta.len() > MAX_SAVE || base != Some(&fingerprint(&self.read_save(emulator, place)?)) {
        return Err("this computer has a save of its own there that was not sent yet".into());
      }
    }
    write_whole(&file, bytes).map_err(disk_words)?;
    let modified = std::fs::metadata(&file).map(|m| millis(&m)).unwrap_or(0);
    let mut notes = self.notes(emulator);
    notes.insert(place.to_string(), SaveNote { base: hash.to_string(), hash: hash.to_string(), size: bytes.len() as u64, modified });
    self.write_notes(emulator, &notes)
  }

  fn read_save(&self, emulator: &Emulator, place: &str) -> Here<Vec<u8>> {
    std::fs::read(self.save_file(emulator, place)?).map_err(|_| format!("{place} could not be read"))
  }

  /// The castle has this version now: what the save here is measured against from here on.
  fn sent(&self, emulator: &Emulator, place: &str, hash: &str) -> Here<()> {
    self.save_file(emulator, place)?;
    if !is_hex(hash, 64) {
      return Err("that is not a version".into());
    }
    let mut notes = self.notes(emulator);
    notes.entry(place.to_string()).or_default().base = hash.to_string();
    self.write_notes(emulator, &notes)
  }

  // ---- playing ----

  /// The whole command that plays a kept game: program and arguments. Every part of it is a
  /// name this module knows or a file in this module's own folder.
  fn command(&self, emulator: &Emulator, core: &str, key: &str) -> Here<(PathBuf, Vec<PathBuf>)> {
    let (slot, dir) = self.slot(&About { kind: "game".into(), key: key.into(), ..About::default() })?;
    let game = self.record(&slot).filter(|r| r.whole).ok_or("This game is not on this computer yet.")?;
    if !self.is_whole(&format!("emulator-{}", emulator.id)) {
      return Err("The emulator is not on this computer yet.".into());
    }
    let home = self.emulator_dir(emulator.id);
    let program = emulator.programs.iter().map(|p| home.join(p)).find(|p| p.is_file()).ok_or("The emulator's program is missing. Remove the emulator and fetch it again.")?;
    if !plain_name(&game.about.rom) || !game.files.iter().any(|f| f.path == game.about.rom) {
      return Err("that game cannot be started".into());
    }
    let rom = dir.join(&game.about.rom);
    if !rom.is_file() {
      return Err("The game's file is missing. Remove the game and fetch it again.".into());
    }
    let args = if emulator.id == RETROARCH {
      let (core_slot, _) = self.slot(&About { kind: "core".into(), emulator: RETROARCH.into(), core: core.into(), ..About::default() })?;
      if !self.is_whole(&core_slot) {
        return Err("The core this game needs is not on this computer yet.".into());
      }
      vec!["-L".into(), home.join("cores").join(format!("{core}_libretro.dll")), "--appendconfig".into(), home.join(RETROARCH_SETTINGS), rom]
    } else {
      // Batch: the program closes when the game does.
      vec!["-batch".into(), "--".into(), rom]
    };
    Ok((program, args))
  }

  /// Writes the settings this copy needs: everything in its own folder, saves where `saves`
  /// looks for them. The castle's copy is never touched.
  fn settle(&self, emulator: &Emulator) -> Here<()> {
    let home = self.emulator_dir(emulator.id);
    if emulator.id == RETROARCH {
      return write_whole(&home.join(RETROARCH_SETTINGS), retroarch_settings().as_bytes()).map_err(disk_words);
    }
    // PCSX2 keeps everything beside its program when this file is there.
    if !home.join("portable.ini").is_file() && !home.join("portable.txt").is_file() {
      write_whole(&home.join("portable.ini"), b"").map_err(disk_words)?;
    }
    for folder in [emulator.saves, emulator.states, "bios"] {
      std::fs::create_dir_all(home.join(folder)).map_err(disk_words)?;
    }
    // With no settings of its own it asks about controls the first time, and makes them itself.
    let file = home.join("inis").join("PCSX2.ini");
    let Ok(text) = std::fs::read_to_string(&file) else { return Ok(()) };
    write_whole(&file, pcsx2_settings(&text, &bioses(&home.join("bios"))).as_bytes()).map_err(disk_words)
  }
}

impl Record {
  /// `[from, to)` for each stretch of the run that is not here yet, from `position` on.
  fn runs(&self, position: u64) -> Vec<(u64, u64)> {
    let mut out: Vec<(u64, u64)> = Vec::new();
    if self.whole {
      return out;
    }
    let skip: HashSet<usize> = self.skip.iter().copied().collect();
    let mut begins = 0;
    for (i, f) in self.files.iter().enumerate() {
      let ends = begins + f.size;
      if f.size > 0 && ends > position && !skip.contains(&i) {
        let from = begins.max(position);
        match out.last_mut() {
          Some(last) if last.1 == from => last.1 = ends,
          _ => out.push((from, ends)),
        }
      }
      begins = ends;
    }
    out
  }

  fn held(&self, position: u64) -> u64 {
    self.about.bytes - self.runs(position).iter().map(|(from, to)| to - from).sum::<u64>()
  }
}

/// Writes `bytes` at `into` of a file's unfinished copy, dropping anything a cut-short write
/// left after it. Whole, the file takes its real name.
fn put_part(file: &Path, into: u64, bytes: &[u8], size: u64) -> std::io::Result<()> {
  if let Some(dir) = file.parent() {
    std::fs::create_dir_all(dir)?;
  }
  let whole = into + bytes.len() as u64 == size;
  let part = file.with_file_name(format!("{}{PART}", file.file_name().unwrap_or_default().to_string_lossy()));
  // The power went between the last bytes and writing down how far it got.
  if into > 0 && !part.exists() && std::fs::metadata(file).is_ok_and(|m| m.len() == size) {
    std::fs::rename(file, &part)?;
  }
  let mut out = std::fs::OpenOptions::new().create(true).truncate(false).write(true).open(&part)?;
  if out.metadata()?.len() < into {
    return Err(std::io::Error::other("the unfinished file is shorter than it was. Remove it and fetch it again"));
  }
  out.set_len(into)?;
  out.seek(SeekFrom::Start(into))?;
  out.write_all(bytes)?;
  if size >= FLUSH_FROM || !whole {
    out.sync_data()?;
  }
  drop(out);
  if whole {
    std::fs::rename(&part, file)?;
  }
  Ok(())
}

fn remove_tree(dir: &Path) -> Here<()> {
  match std::fs::remove_dir_all(dir) {
    Ok(()) => Ok(()),
    Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
    Err(e) => Err(format!("Not all of it could be removed: {e}")),
  }
}

/// The files under `dir`, named from the emulator's folder, with forward slashes.
fn walk(dir: &Path, name: &str, depth: usize, out: &mut Vec<String>) {
  let Ok(entries) = std::fs::read_dir(dir) else { return };
  for entry in entries.flatten() {
    let Ok(kind) = entry.file_type() else { continue };
    let path = format!("{name}/{}", entry.file_name().to_string_lossy());
    if kind.is_dir() && depth < 8 {
      walk(&entry.path(), &path, depth + 1, out);
    } else if kind.is_file() && out.len() < 20_000 {
      out.push(path);
    }
  }
}

/// Whether `place` is where this emulator keeps a save: "saves/mGBA/Game (USA).srm".
fn is_save_place(emulator: &Emulator, place: &str) -> bool {
  let parts: Vec<&str> = place.split('/').collect();
  let deep = if emulator.id == RETROARCH { parts.len() >= 3 } else { parts.len() == 2 };
  if !deep || !safe_path(place) {
    return false;
  }
  let name = parts[parts.len() - 1].to_ascii_lowercase();
  let ending = name.rsplit_once('.').map(|(_, e)| e).unwrap_or_default();
  if ["png", "backup", "castle-tmp"].contains(&ending) {
    return false;
  }
  let state = name.contains(".state") || STATES.contains(&ending);
  if parts[0] == emulator.states {
    state
  } else {
    parts[0] == emulator.saves && !state && BATTERY.contains(&ending)
  }
}

/// What RetroArch is told on top of the settings it came with. ":\" is its own folder. The
/// castle's copy may name folders of the castle's drive, so each one it may use is named here.
fn retroarch_settings() -> String {
  const FOLDERS: [(&str, &str); 20] = [
    ("savefile_directory", "saves"),
    ("savestate_directory", "states"),
    ("system_directory", "system"),
    ("libretro_directory", "cores"),
    ("libretro_info_path", "info"),
    ("assets_directory", "assets"),
    ("joypad_autoconfig_dir", "autoconfig"),
    ("rgui_config_directory", "config"),
    ("input_remapping_directory", r"config\remaps"),
    ("overlay_directory", "overlays"),
    ("osk_overlay_directory", r"overlays\keyboards"),
    ("video_shader_dir", "shaders"),
    ("video_filter_dir", r"filters\video"),
    ("audio_filter_dir", r"filters\audio"),
    ("playlist_directory", "playlists"),
    ("thumbnails_directory", "thumbnails"),
    ("screenshot_directory", "screenshots"),
    ("cheat_database_path", "cheats"),
    ("content_database_path", r"database\rdb"),
    ("log_dir", "logs"),
  ];
  let mut out = String::from("# Written by Castle each time a game is played on this computer.\n");
  for (key, folder) in FOLDERS {
    out.push_str(&format!("{key} = \":\\{folder}\"\n"));
  }
  // Saves in a folder for each core, as the castle keeps them, and written while the game
  // runs, so a computer that goes out loses seconds and not the evening.
  for key in ["sort_savefiles_enable", "sort_savestates_enable"] {
    out.push_str(&format!("{key} = \"true\"\n"));
  }
  for key in [
    "sort_savefiles_by_content_enable",
    "sort_savestates_by_content_enable",
    "savefiles_in_content_dir",
    "savestates_in_content_dir",
    "systemfiles_in_content_dir",
    "screenshots_in_content_dir",
  ] {
    out.push_str(&format!("{key} = \"false\"\n"));
  }
  out.push_str("autosave_interval = \"10\"\n");
  out
}

/// The PlayStation 2 BIOS images in a folder, told by size: the files beside one are small.
fn bioses(dir: &Path) -> Vec<String> {
  let Ok(entries) = std::fs::read_dir(dir) else { return Vec::new() };
  let image = |e: &std::fs::DirEntry| e.metadata().is_ok_and(|m| m.is_file() && m.len() >= 2 * 1024 * 1024);
  let mut out: Vec<String> = entries.flatten().filter(image).map(|e| e.file_name().to_string_lossy().into_owned()).collect();
  out.sort();
  out
}

/// PCSX2's settings with every folder in its own, and a BIOS that is here.
fn pcsx2_settings(text: &str, bioses: &[String]) -> String {
  const FOLDERS: [(&str, &str); 13] = [
    ("Bios", "bios"),
    ("MemoryCards", "memcards"),
    ("Savestates", "sstates"),
    ("Snapshots", "snaps"),
    ("Logs", "logs"),
    ("Cheats", "cheats"),
    ("Patches", "patches"),
    ("Covers", "covers"),
    ("GameSettings", "gamesettings"),
    ("Cache", "cache"),
    ("Textures", "textures"),
    ("InputProfiles", "inputprofiles"),
    ("Videos", "videos"),
  ];
  let mut out = text.to_string();
  for (key, folder) in FOLDERS {
    out = ini_set(&out, "Folders", key, folder);
  }
  let chosen = ini_get(&out, "Filenames", "BIOS").unwrap_or_default();
  if let Some(first) = bioses.first().filter(|_| !bioses.iter().any(|b| b.eq_ignore_ascii_case(&chosen))) {
    out = ini_set(&out, "Filenames", "BIOS", first);
  }
  out = ini_set(&out, "UI", "SetupWizardIncomplete", "false");
  ini_set(&out, "AutoUpdater", "CheckAtStartup", "false")
}

/// The lines of `[section]` in an .ini file: where they begin, and where the next one does.
fn ini_section(lines: &[&str], section: &str) -> Option<(usize, usize)> {
  let named = |line: &&str| line.trim().strip_prefix('[').and_then(|l| l.strip_suffix(']')).is_some_and(|name| name.eq_ignore_ascii_case(section));
  let begins = lines.iter().position(|line| named(line))? + 1;
  let ends = lines[begins..].iter().position(|line| line.trim_start().starts_with('[')).map_or(lines.len(), |n| begins + n);
  Some((begins, ends))
}

fn ini_key(line: &str) -> Option<(&str, &str)> {
  line.split_once('=').map(|(key, value)| (key.trim(), value.trim()))
}

fn ini_get(text: &str, section: &str, key: &str) -> Option<String> {
  let lines: Vec<&str> = text.lines().collect();
  let (begins, ends) = ini_section(&lines, section)?;
  lines[begins..ends].iter().filter_map(|line| ini_key(line)).find(|(k, _)| k.eq_ignore_ascii_case(key)).map(|(_, v)| v.to_string())
}

/// Sets one value and leaves every other line as it is.
fn ini_set(text: &str, section: &str, key: &str, value: &str) -> String {
  let mut lines: Vec<&str> = text.lines().collect();
  let line = format!("{key} = {value}");
  let header = format!("[{section}]");
  match ini_section(&lines, section) {
    Some((begins, ends)) => match lines[begins..ends].iter().position(|l| ini_key(l).is_some_and(|(k, _)| k.eq_ignore_ascii_case(key))) {
      Some(at) => lines[begins + at] = &line,
      None => lines.insert(begins, &line),
    },
    None => lines.extend([header.as_str(), line.as_str()]),
  }
  lines.join("\n") + "\n"
}

fn size_words(n: u64) -> String {
  const GB: u64 = 1024 * 1024 * 1024;
  if n >= GB { format!("{:.1} GB", n as f64 / GB as f64) } else { format!("{} MB", n.div_ceil(1024 * 1024)) }
}

// ---- what the window calls ----

fn shelf(app: &tauri::AppHandle, castle: &str) -> Here<Shelf> {
  Shelf::of(&app.path().app_local_data_dir().map_err(|e| e.to_string())?.join(FOLDER), castle)
}

fn unescape(raw: &str) -> Option<String> {
  let mut bytes = Vec::with_capacity(raw.len());
  let mut rest = raw.as_bytes();
  while let Some((&b, after)) = rest.split_first() {
    if b == b'%' {
      let hex = std::str::from_utf8(after.get(..2)?).ok()?;
      bytes.push(u8::from_str_radix(hex, 16).ok()?);
      rest = &after[2..];
    } else {
      bytes.push(b);
      rest = after;
    }
  }
  String::from_utf8(bytes).ok()
}

/// One header of a call whose body is bytes. The window percent-encodes what it says there.
fn said(request: &Request<'_>, name: &str) -> Here<String> {
  request.headers().get(name).and_then(|v| v.to_str().ok()).and_then(unescape).ok_or_else(|| format!("{name} is missing"))
}

fn raw<'a>(request: &'a Request<'_>) -> Here<&'a [u8]> {
  match request.body() {
    InvokeBody::Raw(bytes) => Ok(bytes),
    _ => Err("bytes were expected".into()),
  }
}

fn busy<T>(_: T) -> String {
  "Castle is busy on this computer. Restart it and try again.".into()
}

/// Whether this computer can play here, and what it keeps of one castle.
#[tauri::command(async)]
pub fn here_state(app: tauri::AppHandle, castle: String) -> Here<serde_json::Value> {
  let shelf = shelf(&app, &castle)?;
  let state = app.state::<State>();
  let playing = state.playing.lock().map_err(busy)?.clone();
  let mut unsent = Vec::new();
  {
    let _guard = state.saves.lock().map_err(busy)?;
    for emulator in &EMULATORS {
      // One being written this moment is looked at again when the emulator closes.
      unsent.extend(shelf.saves(emulator).unwrap_or_default().into_iter().filter(|s| s.changed));
    }
  }
  let open: Vec<&str> = EMULATORS.iter().filter(|e| shelf.is_open(e)).map(|e| e.id).collect();
  Ok(json!({ "can": cfg!(windows), "kept": shelf.kept(), "playing": playing, "open": open, "unsent": unsent, "free": free_space(&shelf.dir) }))
}

/// Begins fetching a set, or carries on with it. Answers what is still to come.
#[tauri::command(async)]
pub fn here_begin(app: tauri::AppHandle, castle: String, about: About, files: Vec<FileLine>) -> Here<Needed> {
  let shelf = shelf(&app, &castle)?;
  let state = app.state::<State>();
  let mut fetching = state.fetching.lock().map_err(busy)?;
  let fetch = shelf.begin(about, files)?;
  let needed = shelf.needed(&fetch)?;
  fetching.insert((castle, needed.slot.clone()), fetch);
  Ok(needed)
}

/// One piece of a set (the body), its place in the set and the SHA-256 the castle gave it.
#[tauri::command(async)]
pub fn here_piece(app: tauri::AppHandle, request: Request<'_>) -> Here<u64> {
  let castle = said(&request, "x-castle")?;
  let shelf = shelf(&app, &castle)?;
  let at = said(&request, "x-at")?.parse().map_err(|_| "x-at is not a number")?;
  let state = app.state::<State>();
  let mut fetching = state.fetching.lock().map_err(busy)?;
  let fetch = fetching.get_mut(&(castle, said(&request, "x-slot")?)).ok_or("that set is not being fetched")?;
  shelf.piece(fetch, at, &said(&request, "x-hash")?, raw(&request)?)
}

/// Ends a set's fetch once every piece is in.
#[tauri::command(async)]
pub fn here_finish(app: tauri::AppHandle, castle: String, slot: String) -> Here<()> {
  let shelf = shelf(&app, &castle)?;
  let state = app.state::<State>();
  let mut fetch = state.fetching.lock().map_err(busy)?.remove(&(castle, slot)).ok_or("that set is not being fetched")?;
  shelf.finish(&mut fetch)
}

/// Takes a game or an emulator off this computer.
#[tauri::command(async)]
pub fn here_remove(app: tauri::AppHandle, castle: String, slot: String) -> Here<()> {
  let shelf = shelf(&app, &castle)?;
  let state = app.state::<State>();
  let playing = state.playing.lock().map_err(busy)?;
  if playing.as_ref().is_some_and(|p| p.castle == castle && (slot == format!("game-{}", p.key) || slot == format!("emulator-{}", p.emulator))) {
    return Err("It is being played. Close the emulator first.".into());
  }
  // A fetch still under way finds its set gone and stops.
  state.fetching.lock().map_err(busy)?.retain(|(c, s), _| *c != castle || (*s != slot && (slot.starts_with("game-") || s.starts_with("game-"))));
  let _guard = state.saves.lock().map_err(busy)?;
  shelf.remove(&slot)
}

/// Every save of one emulator on this computer.
#[tauri::command(async)]
pub fn here_saves(app: tauri::AppHandle, castle: String, emulator: String) -> Here<Vec<LocalSave>> {
  let state = app.state::<State>();
  let _guard = state.saves.lock().map_err(busy)?;
  shelf(&app, &castle)?.saves(self::emulator(&emulator)?)
}

/// The castle's version of a save (the body), put in place here.
#[tauri::command(async)]
pub fn here_save_put(app: tauri::AppHandle, request: Request<'_>) -> Here<()> {
  let shelf = shelf(&app, &said(&request, "x-castle")?)?;
  let emulator = emulator(&said(&request, "x-emulator")?)?;
  if shelf.is_open(emulator) {
    return Err("The emulator is still open on this computer. Close it first.".into());
  }
  let state = app.state::<State>();
  let _guard = state.saves.lock().map_err(busy)?;
  shelf.put_save(emulator, &said(&request, "x-place")?, &said(&request, "x-hash")?, raw(&request)?, said(&request, "x-over")? == "1")
}

/// A save's bytes, to be sent.
#[tauri::command(async)]
pub fn here_save_read(app: tauri::AppHandle, castle: String, emulator: String, place: String) -> Here<Response> {
  let state = app.state::<State>();
  let _guard = state.saves.lock().map_err(busy)?;
  Ok(Response::new(shelf(&app, &castle)?.read_save(self::emulator(&emulator)?, &place)?))
}

/// The castle has this version of a save now.
#[tauri::command(async)]
pub fn here_save_sent(app: tauri::AppHandle, castle: String, emulator: String, place: String, hash: String) -> Here<()> {
  let state = app.state::<State>();
  let _guard = state.saves.lock().map_err(busy)?;
  shelf(&app, &castle)?.sent(self::emulator(&emulator)?, &place, &hash)
}

/// Starts the emulator with a kept game. Answers at once; `castle-here` says when it closed.
#[tauri::command(async)]
pub fn here_play(app: tauri::AppHandle, castle: String, emulator: String, core: String, key: String) -> Here<()> {
  if !cfg!(windows) {
    return Err("The castle's emulators are Windows programs, so games play here only on a Windows computer.".into());
  }
  let shelf = shelf(&app, &castle)?;
  let known = self::emulator(&emulator)?;
  let state = app.state::<State>();
  let mut playing = state.playing.lock().map_err(busy)?;
  let (program, args) = shelf.command(known, &core, &key)?;
  if playing.is_some() || shelf.is_open(known) {
    return Err("The emulator is already open on this computer. Close it first.".into());
  }
  shelf.settle(known)?;
  let mut child = Command::new(&program)
    .args(&args)
    .current_dir(shelf.emulator_dir(known.id))
    .stdin(Stdio::null())
    .stdout(Stdio::null())
    .stderr(Stdio::null())
    .spawn()
    .map_err(|e| format!("The emulator did not start: {e}"))?;
  let slot = format!("game-{key}");
  let mut title = String::new();
  if let Some(mut record) = shelf.record(&slot) {
    record.at = now_ms();
    title = record.about.title.clone();
    let _ = shelf.write_record(&slot, &record);
  }
  *playing = Some(Playing { castle: castle.clone(), key: key.clone(), title, emulator: emulator.clone(), since: now_ms() });
  drop(playing);
  let app = app.clone();
  std::thread::spawn(move || {
    let began = Instant::now();
    let code = child.wait().ok().and_then(|status| status.code());
    if let Ok(mut playing) = app.state::<State>().playing.lock() {
      *playing = None;
    }
    let _ = app.emit(EVENT, json!({ "event": "closed", "castle": castle, "emulator": emulator, "key": key, "code": code, "seconds": began.elapsed().as_secs() }));
  });
  Ok(())
}

#[cfg(test)]
#[path = "arcade_here_tests.rs"]
mod tests;

#[test]
fn removing_a_program_keeps_even_saves_the_inventory_cannot_send() {
  let dir = std::env::temp_dir().join(format!("castle-keep-saves-{}", std::process::id()));
  let shelf = Shelf { dir: dir.clone() };
  let home = shelf.emulator_dir(PCSX2);
  let card = home.join("memcards/Big.ps2");
  let other = home.join("sstates/other/layout");
  write_whole(&other, b"progress").unwrap();
  write_whole(&card, b"x").unwrap();
  std::fs::File::options().write(true).open(&card).unwrap().set_len(MAX_SAVE + 1).unwrap();
  write_whole(&home.join("pcsx2-qt.exe"), b"program").unwrap();
  shelf.remove("emulator-pcsx2").unwrap();
  let kept = card.exists() && other.exists() && !home.join("pcsx2-qt.exe").exists();
  std::fs::remove_dir_all(dir).unwrap();
  assert!(kept);
}

#[test]
fn a_damaged_game_of_the_right_length_is_not_playable() {
  let dir = std::env::temp_dir().join(format!("castle-check-game-{}", std::process::id()));
  let shelf = Shelf { dir: dir.clone() };
  let about = About { kind: "game".into(), key: "a".repeat(32), rom: "Game.bin".into(), bytes: 4, hash: fingerprint(b"game"), ..About::default() };
  let file = shelf.game_dir(&about.key).join(&about.rom);
  let line = FileLine { path: about.rom.clone(), size: 4, modified: 1 };
  let mut fetch = shelf.begin(about, vec![line]).unwrap();
  shelf.piece(&mut fetch, 0, &fingerprint(b"game"), b"game").unwrap();
  std::fs::write(file, b"oops").unwrap();
  let result = shelf.finish(&mut fetch);
  let kept = shelf.kept();
  std::fs::remove_dir_all(dir).unwrap();
  assert!(result.is_err() && kept.is_empty());
}

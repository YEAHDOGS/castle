use super::*;

const CASTLE: &str = "0123456789abcdef0123456789abcdef";
const KEY: &str = "00112233445566778899aabbccddeeff";

/// A folder of its own for one test, gone when the test ends.
struct Temp(PathBuf);

impl Temp {
  fn new(name: &str) -> Self {
    let dir = std::env::temp_dir().join(format!("castle-here-{name}-{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    std::fs::create_dir_all(&dir).unwrap();
    Self(dir)
  }

  fn shelf(&self) -> Shelf {
    Shelf::of(&self.0, CASTLE).unwrap()
  }
}

impl Drop for Temp {
  fn drop(&mut self) {
    let _ = std::fs::remove_dir_all(&self.0);
  }
}

/// A set as a castle would give it: its list, and its run of bytes.
fn set(files: &[(&str, &[u8])]) -> (Vec<FileLine>, Vec<u8>) {
  let lines = files.iter().map(|(path, bytes)| FileLine { path: path.to_string(), size: bytes.len() as u64, modified: 7 }).collect();
  (lines, files.iter().flat_map(|(_, bytes)| bytes.to_vec()).collect())
}

fn about(kind: &str, emulator: &str, run: &[u8]) -> About {
  About { kind: kind.into(), emulator: emulator.into(), stamp: "one".into(), bytes: run.len() as u64, ..About::default() }
}

fn game(run: &[u8], rom: &str) -> About {
  About { key: KEY.into(), rom: rom.into(), title: "Small Game".into(), ..about("game", RETROARCH, run) }
}

/// Fetches what is left of a set in pieces of `size`, at most `most` of them.
fn fetch(shelf: &Shelf, fetch: &mut Fetch, run: &[u8], size: u64, most: usize) -> usize {
  let mut pieces = 0;
  while let Some((from, to)) = fetch.record.runs(fetch.position).first().copied().filter(|_| pieces < most) {
    let bytes = &run[from as usize..to.min(from + size) as usize];
    shelf.piece(fetch, from, &fingerprint(bytes), bytes).unwrap();
    pieces += 1;
  }
  pieces
}

fn keep(shelf: &Shelf, about: About, files: &[(&str, &[u8])]) {
  let (lines, run) = set(files);
  let mut going = shelf.begin(about, lines).unwrap();
  fetch(shelf, &mut going, &run, 5, usize::MAX);
  shelf.finish(&mut going).unwrap();
}

fn keep_retroarch(shelf: &Shelf) {
  let files: &[(&str, &[u8])] = &[("retroarch.exe", b"program"), ("info/a.info", b"info")];
  keep(shelf, about("emulator", RETROARCH, &set(files).1), files);
  let core: &[(&str, &[u8])] = &[("cores/mgba_libretro.dll", b"core")];
  keep(shelf, About { core: "mgba".into(), ..about("core", RETROARCH, b"core") }, core);
}

#[test]
fn a_fetch_cut_short_carries_on_from_where_it_stopped() {
  let temp = Temp::new("resume");
  let files: &[(&str, &[u8])] = &[("Small Game.cue", b"cue sheet"), ("empty.sub", b""), ("Small Game.bin", b"0123456789abcdefghijklmnopqrstuvwxyz")];
  let (lines, run) = set(files);
  let about = game(&run, "Small Game.cue");
  {
    let shelf = temp.shelf();
    let mut going = shelf.begin(about.clone(), lines.clone()).unwrap();
    assert_eq!(shelf.needed(&going).unwrap().runs, [(0, run.len() as u64)]);
    assert_eq!(fetch(&shelf, &mut going, &run, 4, 5), 5);
  }
  let shelf = temp.shelf();
  let part = shelf.game_dir(KEY).join("Small Game.bin.castle-part");
  // A write that was cut short left more behind than was written down.
  let mut longer = std::fs::read(&part).unwrap();
  assert_eq!(longer, b"0123456789a");
  longer.extend(b"rubbish");
  std::fs::write(&part, &longer).unwrap();
  assert!(!shelf.kept()[0].whole);
  assert_eq!(shelf.kept()[0].have, 20);

  let mut going = shelf.begin(about.clone(), lines.clone()).unwrap();
  assert_eq!(shelf.needed(&going).unwrap().runs, [(20, run.len() as u64)]);
  assert!(shelf.finish(&mut going).is_err(), "not whole yet");
  fetch(&shelf, &mut going, &run, 4, usize::MAX);
  shelf.finish(&mut going).unwrap();
  for (name, bytes) in files {
    assert_eq!(std::fs::read(shelf.game_dir(KEY).join(name)).unwrap(), *bytes, "{name}");
  }
  assert!(!part.exists());
  assert!(shelf.kept()[0].whole);
  assert_eq!(shelf.needed(&shelf.begin(about, lines).unwrap()).unwrap().runs, []);
}

#[test]
fn a_file_finished_just_before_the_power_went_is_not_lost() {
  let temp = Temp::new("power");
  let shelf = temp.shelf();
  let files: &[(&str, &[u8])] = &[("a.iso", b"0123456789")];
  let (lines, run) = set(files);
  let mut going = shelf.begin(game(&run, "a.iso"), lines.clone()).unwrap();
  fetch(&shelf, &mut going, &run, 6, 2);
  // The last piece is in its file, but how far it got was never written down.
  shelf.write_position(&format!("game-{KEY}"), 6).unwrap();
  let mut again = shelf.begin(game(&run, "a.iso"), lines).unwrap();
  fetch(&shelf, &mut again, &run, 6, usize::MAX);
  shelf.finish(&mut again).unwrap();
  assert_eq!(std::fs::read(shelf.game_dir(KEY).join("a.iso")).unwrap(), run);
}

#[test]
fn a_piece_that_is_wrong_or_out_of_turn_is_not_written() {
  let temp = Temp::new("wrong");
  let shelf = temp.shelf();
  let (lines, run) = set(&[("a.gba", b"0123456789")]);
  let mut going = shelf.begin(game(&run, "a.gba"), lines).unwrap();
  assert!(shelf.piece(&mut going, 0, &fingerprint(b"01234"), b"01235").is_err());
  assert!(shelf.piece(&mut going, 5, &fingerprint(b"56789"), b"56789").is_err());
  assert!(shelf.piece(&mut going, 0, &fingerprint(b"0123456789x"), b"0123456789x").is_err());
  assert_eq!(going.position, 0);
  assert!(!shelf.game_dir(KEY).join("a.gba.castle-part").exists());
}

#[test]
fn a_list_changed_midway_keeps_the_files_that_did_not() {
  let temp = Temp::new("changed");
  let shelf = temp.shelf();
  let (lines, run) = set(&[("a.bin", b"aaaa"), ("b.bin", b"bbbb"), ("c.bin", b"cccc")]);
  let mut going = shelf.begin(game(&run, "a.bin"), lines).unwrap();
  fetch(&shelf, &mut going, &run, 4, 2);
  let (mut lines, run) = set(&[("a.bin", b"AAAA"), ("b.bin", b"bbbb"), ("c.bin", b"cccc")]);
  lines[0].modified = 8;
  let newer = About { stamp: "two".into(), ..game(&run, "a.bin") };
  let mut going = shelf.begin(newer, lines).unwrap();
  let needed = shelf.needed(&going).unwrap();
  assert_eq!((needed.have, needed.runs), (4, vec![(0, 4), (8, 12)]));
  fetch(&shelf, &mut going, &run, 100, usize::MAX);
  shelf.finish(&mut going).unwrap();
  assert_eq!(std::fs::read(shelf.game_dir(KEY).join("a.bin")).unwrap(), b"AAAA");
  assert_eq!(std::fs::read(shelf.game_dir(KEY).join("b.bin")).unwrap(), b"bbbb");
}

#[test]
fn nothing_that_arrives_reaches_outside_its_folder() {
  let temp = Temp::new("outside");
  let shelf = temp.shelf();
  for path in ["../a", "..", "a/../../b", "/a", "C:/a", "C:a", "a\\b", "a/", "a//b", "nul", "con.txt", "com1.bin", "a.", "a ", "a:b", "", "a\u{1}"] {
    let (lines, run) = set(&[(path, b"x")]);
    assert!(shelf.begin(about("emulator", RETROARCH, &run), lines.clone()).is_err(), "{path:?}");
    assert!(shelf.begin(game(&run, path), lines).is_err(), "{path:?}");
  }
  // Each kind only where it belongs: no list writes saves, and a core is one named file.
  for (about, path) in [
    (about("emulator", RETROARCH, b"x"), "Saves/mGBA/a.srm"),
    (about("emulator", PCSX2, b"x"), "memcards/a.ps2"),
    (about("bios", PCSX2, b"x"), "pcsx2-qt.exe"),
    (about("bios", RETROARCH, b"x"), "bios/a.bin"),
    (about("emulator", "another", b"x"), "a.exe"),
    (About { core: "mgba".into(), ..about("core", RETROARCH, b"x") }, "cores/other_libretro.dll"),
    (About { core: "../mgba".into(), ..about("core", RETROARCH, b"x") }, "cores/../mgba_libretro.dll"),
    (game(b"x", "sub/a.gba"), "sub/a.gba"),
    (game(b"x", "b.gba"), "a.gba"),
    (About { key: "../up".into(), ..game(b"x", "a.gba") }, "a.gba"),
  ] {
    assert!(shelf.begin(about, set(&[(path, b"x")]).0).is_err(), "{path}");
  }
  // Two names that are one file here, and a size that does not add up.
  let (lines, run) = set(&[("a.gba", b"x"), ("A.gba", b"y")]);
  assert!(shelf.begin(game(&run, "a.gba"), lines).is_err());
  assert!(shelf.begin(game(b"xx", "a.gba"), set(&[("a.gba", b"x")]).0).is_err());
  assert!(Shelf::of(&temp.0, "../0123456789abcdef0123456789abcde").is_err());
  assert!(shelf.kept().is_empty());
}

#[test]
fn saves_are_told_apart_by_what_the_castle_has() {
  let temp = Temp::new("saves");
  let shelf = temp.shelf();
  keep_retroarch(&shelf);
  let emulator = emulator(RETROARCH).unwrap();
  let place = "saves/mGBA/Small Game.srm";
  let file = shelf.emulator_dir(RETROARCH).join("saves").join("mGBA").join("Small Game.srm");
  shelf.put_save(emulator, place, &fingerprint(b"old"), b"old", false).unwrap();
  assert!(shelf.put_save(emulator, place, &fingerprint(b"old"), b"new", false).is_err(), "not what the castle sent");
  assert!(!shelf.saves(emulator).unwrap()[0].changed);

  // Played: the save is a new one, and it stays until it is sent.
  std::fs::write(&file, b"played here").unwrap();
  let saves = shelf.saves(emulator).unwrap();
  assert_eq!((saves[0].changed, &saves[0].base, &saves[0].hash), (true, &fingerprint(b"old"), &fingerprint(b"played here")));
  assert!(shelf.put_save(emulator, place, &fingerprint(b"theirs"), b"theirs", false).is_err());
  assert_eq!(std::fs::read(&file).unwrap(), b"played here");
  assert!(shelf.remove("emulator-retroarch").is_err());

  // Sent, then played again while it was on its way: still to be sent.
  shelf.sent(emulator, place, &fingerprint(b"played here")).unwrap();
  assert!(!shelf.saves(emulator).unwrap()[0].changed);
  std::fs::write(&file, b"played here twice").unwrap();
  assert!(shelf.saves(emulator).unwrap()[0].changed);
  // The person chose the castle's.
  shelf.put_save(emulator, place, &fingerprint(b"theirs"), b"theirs", true).unwrap();
  assert_eq!(shelf.read_save(emulator, place).unwrap(), b"theirs");
  assert!(!shelf.saves(emulator).unwrap()[0].changed);

  // A save state, its picture, and a file that is not a save.
  let states = shelf.emulator_dir(RETROARCH).join("states").join("mGBA");
  std::fs::create_dir_all(&states).unwrap();
  for name in ["Small Game.state1", "Small Game.state1.png", "notes.txt"] {
    std::fs::write(states.join(name), b"x").unwrap();
  }
  let places: Vec<String> = shelf.saves(emulator).unwrap().into_iter().filter(|s| s.changed).map(|s| s.place).collect();
  assert_eq!(places, ["states/mGBA/Small Game.state1"]);
  for bad in ["saves/a.srm", "saves/../../x/a.srm", "retroarch.exe", "saves/mGBA/a.exe", "states/mGBA/a.srm", "system/mGBA/a.srm"] {
    assert!(shelf.read_save(emulator, bad).is_err(), "{bad}");
    assert!(shelf.put_save(emulator, bad, &fingerprint(b"x"), b"x", true).is_err(), "{bad}");
  }
}

#[test]
fn the_command_is_made_of_this_computers_own_files() {
  let temp = Temp::new("command");
  let shelf = temp.shelf();
  let retroarch = emulator(RETROARCH).unwrap();
  keep(&shelf, game(b"rom", "Small Game (USA).gba"), &[("Small Game (USA).gba", b"rom")]);
  assert!(shelf.command(retroarch, "mgba", KEY).is_err(), "no emulator yet");
  keep_retroarch(&shelf);
  let home = shelf.emulator_dir(RETROARCH);
  let (program, args) = shelf.command(retroarch, "mgba", KEY).unwrap();
  assert_eq!(program, home.join("retroarch.exe"));
  assert_eq!(
    args,
    [PathBuf::from("-L"), home.join("cores").join("mgba_libretro.dll"), "--appendconfig".into(), home.join("castle-here.cfg"), shelf.game_dir(KEY).join("Small Game (USA).gba")]
  );
  for core in ["", "snes9x", "../mgba", "mgba -x"] {
    assert!(shelf.command(retroarch, core, KEY).is_err(), "{core:?}");
  }
  assert!(shelf.command(retroarch, "mgba", "../../up").is_err());
  shelf.settle(retroarch).unwrap();
  let text = std::fs::read_to_string(home.join("castle-here.cfg")).unwrap();
  assert!(text.contains("savefile_directory = \":\\saves\"\n") && text.contains("sort_savefiles_enable = \"true\"\n"));
}

#[test]
fn pcsx2_is_made_to_stay_in_its_own_folder() {
  let temp = Temp::new("pcsx2");
  let shelf = temp.shelf();
  let pcsx2 = emulator(PCSX2).unwrap();
  let files: &[(&str, &[u8])] = &[("pcsx2-qt.exe", b"program"), ("inis/PCSX2.ini", b"[UI]\r\nTheme = dark\r\nSetupWizardIncomplete = true\r\n\r\n[Folders]\r\nMemoryCards = D:\\Somewhere\\memcards\r\n[Filenames]\r\nBIOS = gone.bin\r\n")];
  keep(&shelf, about("emulator", PCSX2, &set(files).1), files);
  keep(&shelf, game(b"disc", "Big Game.iso"), &[("Big Game.iso", b"disc")]);
  let home = shelf.emulator_dir(PCSX2);
  std::fs::create_dir_all(home.join("bios")).unwrap();
  std::fs::write(home.join("bios").join("made-up.bin"), vec![0; 4 * 1024 * 1024]).unwrap();
  std::fs::write(home.join("bios").join("made-up.nvm"), b"x").unwrap();
  shelf.settle(pcsx2).unwrap();
  let (program, args) = shelf.command(pcsx2, "", KEY).unwrap();
  assert_eq!(program, home.join("pcsx2-qt.exe"));
  assert_eq!(args, [PathBuf::from("-batch"), "--".into(), shelf.game_dir(KEY).join("Big Game.iso")]);
  assert!(home.join("portable.ini").is_file());
  let text = std::fs::read_to_string(home.join("inis").join("PCSX2.ini")).unwrap();
  assert_eq!(ini_get(&text, "Folders", "MemoryCards").as_deref(), Some("memcards"));
  assert_eq!(ini_get(&text, "Folders", "Savestates").as_deref(), Some("sstates"));
  assert_eq!(ini_get(&text, "Filenames", "BIOS").as_deref(), Some("made-up.bin"));
  assert_eq!(ini_get(&text, "UI", "SetupWizardIncomplete").as_deref(), Some("false"));
  assert_eq!(ini_get(&text, "UI", "Theme").as_deref(), Some("dark"));
  assert!(!text.contains("Somewhere"));
  // Again changes nothing, and a BIOS that is there is left as chosen.
  shelf.settle(pcsx2).unwrap();
  assert_eq!(std::fs::read_to_string(home.join("inis").join("PCSX2.ini")).unwrap(), text);
}

#[test]
fn what_is_kept_can_be_removed() {
  let temp = Temp::new("remove");
  let shelf = temp.shelf();
  keep_retroarch(&shelf);
  keep(&shelf, game(b"rom", "a.gba"), &[("a.gba", b"rom")]);
  assert_eq!(shelf.kept().len(), 3);
  shelf.remove(&format!("game-{KEY}")).unwrap();
  assert!(!shelf.game_dir(KEY).exists());
  for slot in ["game-../..", "emulator-..", "core-mgba", ""] {
    assert!(shelf.remove(slot).is_err(), "{slot:?}");
  }
  shelf.remove("emulator-retroarch").unwrap();
  assert!(shelf.kept().is_empty());
  assert!(!shelf.emulator_dir(RETROARCH).exists());
}

#[test]
fn words_in_a_header_come_back_as_they_were() {
  assert_eq!(unescape("saves%2FmGBA%2FPok%C3%A9.srm").as_deref(), Some("saves/mGBA/Pok\u{e9}.srm"));
  assert_eq!(unescape("%"), None);
  assert_eq!(unescape("%ff"), None);
}

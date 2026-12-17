//! Games lent to another computer, on a made-up games folder.

use super::*;

const GBA: &str = "Nintendo - Game Boy Advance";

struct Games {
    base: PathBuf,
    root: PathBuf,
    here: Here,
    saves: Saves,
}

impl Drop for Games {
    fn drop(&mut self) {
        let _ = std::fs::remove_dir_all(&self.base);
    }
}

fn put(root: &Path, path: &str, bytes: &[u8]) {
    let file = root.join(path);
    std::fs::create_dir_all(file.parent().unwrap()).unwrap();
    std::fs::write(file, bytes).unwrap();
}

/// An ISO 9660 image with nothing in it but a SYSTEM.CNF that starts `program`.
fn ps2_disc(program: &str) -> Vec<u8> {
    let record = |sector: u32, size: u32, name: &[u8]| {
        let mut r = vec![0u8; 33 + name.len() + (name.len() + 1) % 2];
        r[0] = r.len() as u8;
        r[2..6].copy_from_slice(&sector.to_le_bytes());
        r[10..14].copy_from_slice(&size.to_le_bytes());
        r[32] = name.len() as u8;
        r[33..33 + name.len()].copy_from_slice(name);
        r
    };
    let text = format!("BOOT2 = cdrom0:\\{program};1\r\nVER = 1.00\r\n");
    let mut disc = vec![0u8; 20 * 2048];
    let at = 16 * 2048;
    disc[at] = 1;
    disc[at + 1..at + 6].copy_from_slice(b"CD001");
    let root = record(18, 2048, &[0]);
    disc[at + 156..at + 156 + root.len()].copy_from_slice(&root);
    let mut listing = record(18, 2048, &[0]);
    listing.extend(record(18, 2048, &[1]));
    listing.extend(record(19, text.len() as u32, b"SYSTEM.CNF;1"));
    disc[18 * 2048..18 * 2048 + listing.len()].copy_from_slice(&listing);
    disc[19 * 2048..19 * 2048 + text.len()].copy_from_slice(text.as_bytes());
    disc
}

fn games() -> Games {
    let base = std::env::temp_dir().join(format!("castled-here-{}", crate::random_hex(6)));
    let root = base.join("games");
    for (path, bytes) in [
        ("Apps/RetroArch/retroarch.exe", &b"a program"[..]),
        ("Apps/RetroArch/retroarch.cfg", b"savefile_directory = \"E:\\x\""),
        ("Apps/RetroArch/cores/mgba_libretro.dll", b"the mgba core"),
        ("Apps/RetroArch/cores/vbam_libretro.dll", b"the vbam core"),
        ("Apps/RetroArch/cores/other_libretro.dll", b"a core nobody asked for"),
        ("Apps/RetroArch/system/one.bin", b"in system already"),
        ("Apps/RetroArch/assets/deep/er/icon.png", b"icon"),
        ("Apps/RetroArch/assets/empty", b""),
        ("Apps/RetroArch/thumbnails/x/y.png", b"art stays"),
        ("Apps/RetroArch/playlists/a.lpl", b"lists stay"),
        ("Apps/RetroArch/retroarch.log", b"logs stay"),
        ("Apps/RetroArch/saves/mGBA/Sky Runner (USA).srm", b"level three"),
        ("Apps/RetroArch/saves/mGBA/Other Game (USA).srm", b"not this game's"),
        ("Apps/RetroArch/saves/mGBA/shared_card.mcd", b"every game's"),
        ("Apps/RetroArch/states/mGBA/Sky Runner (USA).state1", b"a moment"),
        ("Apps/PCSX2/pcsx2-qt.exe", b"another program"),
        ("Apps/PCSX2/inis/PCSX2.ini", b"[UI]\n"),
        ("Apps/PCSX2/sstates/SLUS-00001 (0A1B2C3D).00.p2s", b"this disc's state"),
        ("Apps/PCSX2/sstates/SLUS-00002 (0A1B2C3D).00.p2s", b"another disc's"),
        ("Saves/PCSX2/memcards/Mcd001.ps2", b"a memory card"),
        ("Apps/Bios/one.bin", b"also in the bios folder"),
        ("Apps/Bios/nested/two.bin", b"only in the bios folder"),
        ("Roms/Nintendo/Game Boy Advance/Other Game (USA).gba", b"other"),
        ("Roms/Nintendo/Game Boy Advance/Sky Runner (USA).gba", b"the game itself"),
        ("Roms/Microsoft/Xbox 360/Nope.iso", b"no emulator for it"),
    ] {
        put(&root, path, bytes);
    }
    let mut bios = vec![0u8; 4 * 1024 * 1024];
    bios[0x2700..0x2706].copy_from_slice(b"ROMDIR");
    put(&root, "Apps/Bios/ps2-test.bin", &bios);
    put(&root, "Apps/Bios/ps2-test.nvm", b"its settings");
    put(&root, "Roms/Sony/PlayStation 2/Made Up (USA).iso", &ps2_disc("SLUS_000.01"));
    std::fs::create_dir_all(root.join("Consoles")).unwrap();
    Games { here: Here::new(base.join("vault")), saves: Saves::new(base.join("vault/saves")), base, root }
}

/// Every file of a set, put together from pieces of `piece` bytes.
fn fetch(g: &Games, arcade: &Arcade, set: &SetRef, piece: u64) -> HashMap<String, Vec<u8>> {
    let listing = g.here.files(arcade, &set.id, &set.stamp).unwrap();
    let mut run = Vec::new();
    while (run.len() as u64) < listing.bytes {
        let (bytes, hash) = g.here.piece(arcade, &set.id, &set.stamp, run.len() as u64, piece).unwrap();
        assert_eq!(hash, saves::fingerprint(&bytes));
        assert!(!bytes.is_empty() && bytes.len() as u64 <= piece);
        run.extend(bytes);
    }
    let mut at = 0;
    listing.files.into_iter().map(|f| {
        let part = run[at..at + f.size as usize].to_vec();
        at += f.size as usize;
        (f.path, part)
    }).collect()
}

fn game_called(arcade: &Arcade, system: &str, title: &str) -> usize {
    let listed = serde_json::to_value(arcade.games(system).unwrap()).unwrap();
    listed.as_array().unwrap().iter().position(|g| g["title"] == title).unwrap()
}

#[test]
fn a_game_its_core_and_its_saves_are_planned_and_fetched() {
    let g = games();
    let arcade = Arcade::new(g.root.clone(), false);
    let over = g.here.overview(&arcade).unwrap();
    assert_eq!(over.castle.len(), 32);
    assert_eq!(over.castle, g.here.overview(&arcade).unwrap().castle, "its name stays");
    assert_eq!(over.systems.get(GBA), Some(&Playable { emulator: RETROARCH, states_only: false }));
    assert_eq!(over.systems.get(PCSX2_SYSTEM), Some(&Playable { emulator: PCSX2, states_only: false }));
    assert!(!over.systems.contains_key("Nintendo - Wii"), "no core for it on the drive");

    let game = game_called(&arcade, GBA, "Sky Runner (USA)");
    let plan = g.here.plan(&arcade, &g.saves, GBA, game, 0).unwrap();
    assert_eq!((plan.emulator, plan.core.as_str(), plan.rom.as_str()), (RETROARCH, "mgba", "Sky Runner (USA).gba"));
    let mut places: Vec<(&str, &str)> = plan.saves.iter().map(|s| (s.place.as_str(), s.hash.as_str())).collect();
    places.sort();
    let hash = saves::fingerprint;
    assert_eq!(
        places,
        [
            ("saves/mGBA/Sky Runner (USA).srm", hash(b"level three").as_str()),
            ("saves/mGBA/shared_card.mcd", &hash(b"every game's")),
            ("states/mGBA/Sky Runner (USA).state1", &hash(b"a moment")),
        ],
        "this game's, and what belongs to no one game; not another game's"
    );
    assert_eq!(g.saves.version(places[0].1).unwrap(), b"level three");

    let by_kind = |kind: &str| plan.sets.iter().find(|s| s.kind == kind).unwrap();
    for piece in [3, 1000] {
        let emulator = fetch(&g, &arcade, by_kind("emulator"), piece.max(100_000));
        let mut names: Vec<&str> = emulator.keys().map(String::as_str).collect();
        names.sort();
        assert_eq!(names, ["assets/deep/er/icon.png", "assets/empty", "retroarch.cfg", "retroarch.exe", "system/one.bin", "system/ps2-test.bin", "system/ps2-test.nvm", "system/two.bin"]);
        assert_eq!(emulator["system/one.bin"], b"in system already");
        let core = fetch(&g, &arcade, by_kind("core"), piece);
        assert_eq!(core.into_iter().collect::<Vec<_>>(), [("cores/mgba_libretro.dll".to_string(), b"the mgba core".to_vec())]);
        let game = fetch(&g, &arcade, by_kind("game"), piece);
        assert_eq!(game.into_iter().collect::<Vec<_>>(), [("Sky Runner (USA).gba".to_string(), b"the game itself".to_vec())]);
    }

    // Last played with another core that is on the drive: that one, for its saves.
    std::thread::sleep(std::time::Duration::from_millis(20));
    put(&g.root, "Apps/RetroArch/saves/VBA-M/Sky Runner (USA).srm", b"level nine");
    let plan = g.here.plan(&arcade, &g.saves, GBA, game, 0).unwrap();
    assert_eq!(plan.core, "vbam");
    assert_eq!(plan.saves.iter().map(|s| s.place.as_str()).collect::<Vec<_>>(), ["saves/VBA-M/Sky Runner (USA).srm"]);
    assert!(g.here.plan(&arcade, &g.saves, "Microsoft - Xbox 360", 0, 0).is_err());
}

#[test]
fn a_playstation_2_game_takes_its_cards_its_states_and_a_bios() {
    let g = games();
    let arcade = Arcade::new(g.root.clone(), false);
    assert!(arcade.systems().iter().any(|s| serde_json::to_value(s).unwrap()["id"] == PCSX2_SYSTEM));
    let plan = g.here.plan(&arcade, &g.saves, PCSX2_SYSTEM, 0, 0).unwrap();
    assert_eq!((plan.emulator, plan.core.as_str(), plan.title.as_str()), (PCSX2, "", "Made Up (USA)"));
    let mut places: Vec<&str> = plan.saves.iter().map(|s| s.place.as_str()).collect();
    places.sort();
    assert_eq!(places, ["memcards/Mcd001.ps2", "sstates/SLUS-00001 (0A1B2C3D).00.p2s"]);
    let names = |kind: &str| {
        let set = plan.sets.iter().find(|s| s.kind == kind).unwrap();
        let mut names: Vec<String> = fetch(&g, &arcade, set, MAX_PIECE).into_keys().collect();
        names.sort();
        names
    };
    assert_eq!(names("emulator"), ["inis/PCSX2.ini", "pcsx2-qt.exe"]);
    assert_eq!(names("bios"), ["bios/ps2-test.bin", "bios/ps2-test.nvm"]);
    assert_eq!(names("game"), ["Made Up (USA).iso"]);
    assert_eq!(ps2_serial(&g.root.join("Apps/Bios/ps2-test.bin")), None);
}

#[test]
fn only_what_was_listed_is_served() {
    let g = games();
    let arcade = Arcade::new(g.root.clone(), false);
    let game = game_called(&arcade, GBA, "Sky Runner (USA)");
    let plan = g.here.plan(&arcade, &g.saves, GBA, game, 0).unwrap();
    for id in ["", "game", "core:other", "core:../../x", "core:mgba_libretro.dll", "emulator:../Roms", "bios:x", "game:Nintendo - Game Boy Advance:99:0", "game:Nintendo - Game Boy Advance:0:7", "game:x:0:0"] {
        assert!(matches!(g.here.piece(&arcade, id, "x", 0, 10), Err(Refused::Other(_))), "{id:?}");
    }
    let set = plan.sets.iter().find(|s| s.kind == "game").unwrap();
    assert_eq!(g.here.piece(&arcade, &set.id, "another stamp", 0, 10), Err(Refused::Changed));
    assert!(g.here.piece(&arcade, &set.id, &set.stamp, set.bytes, 10).is_err(), "nothing past its end");
    // The file is changed between two pieces: the next is refused, never mixed with the first.
    assert_eq!(g.here.piece(&arcade, &set.id, &set.stamp, 0, 4).unwrap().0, b"the ");
    put(&g.root, "Roms/Nintendo/Game Boy Advance/Sky Runner (USA).gba", b"a different game, longer");
    assert_eq!(g.here.piece(&arcade, &set.id, &set.stamp, 4, 4), Err(Refused::Changed));
}

#[test]
fn a_save_comes_back_to_where_it_belongs() {
    let g = games();
    let arcade = Arcade::new(g.root.clone(), false);
    let send = |emulator: &str, place: &str, bytes: &[u8], base: &[u8]| {
        let sent = SentSave { hash: saves::fingerprint(bytes), base: if base.is_empty() { String::new() } else { saves::fingerprint(base) }, replace: false };
        g.here.take_back(&arcade, &g.saves, emulator, place, &sent, bytes)
    };
    let read = |path: &str| std::fs::read(g.root.join(path)).unwrap();
    // Over the save it was played from; a new one beside the others of its kind.
    assert_eq!(send(RETROARCH, "saves/mGBA/Sky Runner (USA).srm", b"level four", b"level three"), Ok(Received::Current));
    assert_eq!(read("Apps/RetroArch/saves/mGBA/Sky Runner (USA).srm"), b"level four");
    assert_eq!(g.saves.history("Apps/RetroArch/saves/mGBA/Sky Runner (USA).srm").len(), 2, "and the one before it is kept");
    assert_eq!(send(RETROARCH, "saves/Snes9x/New Game (USA).srm", b"first", b""), Ok(Received::Current));
    assert_eq!(read("Apps/RetroArch/saves/Snes9x/New Game (USA).srm"), b"first");
    assert_eq!(send(PCSX2, "memcards/Mcd001.ps2", b"the card, later", b"a memory card"), Ok(Received::Current));
    assert_eq!(read("Saves/PCSX2/memcards/Mcd001.ps2"), b"the card, later");
    assert_eq!(send(PCSX2, "memcards/Mcd002.ps2", b"a second card", b""), Ok(Received::Current));
    assert_eq!(read("Saves/PCSX2/memcards/Mcd002.ps2"), b"a second card");
    assert_eq!(send(RETROARCH, "states/mGBA/Sky Runner (USA).state2", b"another moment", b""), Ok(Received::Current));
    // Anything that is not a save, or not in a save's place, is refused.
    for (emulator, place) in [
        (RETROARCH, "saves/mGBA/../../../../Roms/x.srm"),
        (RETROARCH, "saves/mGBA/run.exe"),
        (RETROARCH, "saves/x.srm"),
        (RETROARCH, "states/mGBA/x.srm"),
        (RETROARCH, "cores/mGBA/x.srm"),
        (RETROARCH, "saves\\mGBA\\x.srm"),
        (RETROARCH, "saves/C:/x.srm"),
        (RETROARCH, "/saves/mGBA/x.srm"),
        (RETROARCH, "memcards/Mcd001.ps2"),
        (PCSX2, "memcards/deep/Mcd001.ps2"),
        (PCSX2, "inis/Mcd001.ps2"),
        ("other", "saves/mGBA/x.srm"),
    ] {
        assert!(send(emulator, place, b"x", b"").is_err(), "{place}");
    }
    let cut_short = SentSave { hash: saves::fingerprint(b"whole"), base: String::new(), replace: true };
    assert!(g.here.take_back(&arcade, &g.saves, RETROARCH, "saves/mGBA/Sky Runner (USA).srm", &cut_short, b"who").is_err());
}

#[test]
fn a_sheet_brings_its_tracks() {
    let g = games();
    let dir = g.root.join("discs");
    put(&dir, "a.cue", b"FILE \"a (Track 1).bin\" BINARY\n  TRACK 01 MODE2/2352\nFILE \"a (Track 2).bin\" BINARY\n");
    put(&dir, "a (Track 1).bin", b"one");
    assert!(game_files(&dir.join("a.cue")).err().unwrap().contains("a (Track 2).bin"));
    put(&dir, "a (Track 2).bin", b"two");
    let names = |files: Vec<SetFile>| files.into_iter().map(|f| f.path).collect::<Vec<_>>();
    assert_eq!(names(game_files(&dir.join("a.cue")).unwrap()), ["a (Track 1).bin", "a (Track 2).bin", "a.cue"]);
    put(&dir, "b.gdi", b"2\n1 0 4 2352 \"a (Track 1).bin\" 0\n2 600 0 2352 track02.raw 0\n");
    put(&dir, "track02.raw", b"two");
    assert_eq!(names(game_files(&dir.join("b.gdi")).unwrap()), ["a (Track 1).bin", "track02.raw", "b.gdi"]);
    put(&dir, "c.gdi", b"1\n1 0 4 2352 ../secret.bin 0\n");
    assert!(game_files(&dir.join("c.gdi")).is_err());
}

#[test]
fn names_no_computer_could_hold_are_not_sent() {
    for good in ["Game (USA) [!].iso", "a", ".gitkeep", "company.bin", "com.bin"] {
        assert!(plain_name(good), "{good}");
    }
    for bad in ["", ".", "..", "a/b", "a\\b", "C:", "a:stream", "nul", "CON.txt", "com1.bin", "a.", "a ", "what?", "line\nbreak"] {
        assert!(!plain_name(bad), "{bad:?}");
    }
    assert!(is_save_of("Game (USA)_1", &["Game (USA)".into()]));
    assert!(is_save_of("Game (USA)", &["Game (USA)".into()]));
    assert!(!is_save_of("Game (USA) 2", &["Game (USA)".into()]));
    assert!(!is_save_of("Game", &["Game (USA)".into()]));
}

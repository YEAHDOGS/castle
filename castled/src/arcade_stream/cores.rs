//! Which core plays which system on the castle computer, how large its picture is, and where
//! its saves are.
//!
//! The castle computer runs Linux, so it cannot use the cores on the games drive (they are
//! Windows files). It uses RetroArch's Linux cores: the distribution's packages put them in
//! `/usr/lib/libretro`; one with no package (PlayStation 2's) is a file put by hand in
//! `/opt/castle/arcade/cores`, which is looked in first.
//!
//! Saves stay on the games drive, where RetroArch on Windows keeps them: a game goes on from
//! the same save however it was played last. Cores that write the same save file are listed
//! together, so a game saved with one is gone on with from the folder of that one.

use std::path::{Path, PathBuf};

/// Where the castle's own cores are looked for, in order. CASTLE_CORES_DIR (folders parted by
/// `:`) says otherwise.
const CORE_DIRS: [&str; 2] = ["/opt/castle/arcade/cores", "/usr/lib/libretro"];

pub struct Core {
    /// Its file's name without `_libretro.so`.
    pub file: &'static str,
    /// The name RetroArch files its saves under.
    pub folder: &'static str,
    /// The package that brings it; "" when none does.
    pub package: &'static str,
    /// Other cores' folders whose in-game saves this one reads as they are.
    same: &'static [&'static str],
}

pub struct Playing {
    pub system: &'static str,
    /// What to call it when something is missing.
    name: &'static str,
    /// The picture's size: the shape of that console's screen.
    pub size: (u32, u32),
    /// The first that is installed plays.
    cores: &'static [Core],
}

const TV: (u32, u32) = (960, 720);
const WIDE: (u32, u32) = (1280, 720);

const PS1_SAVES: &[&str] = &["SwanStation", "Beetle PSX HW", "Beetle PSX", "PCSX-ReARMed"];
const SNES_SAVES: &[&str] = &["Snes9x", "bsnes", "bsnes2014", "bsnes-hd beta", "Mesen-S", "Snes9x 2010"];
const NES_SAVES: &[&str] = &["Mesen", "Nestopia", "FCEUmm", "QuickNES"];
const N64_SAVES: &[&str] = &["Mupen64Plus-Next", "ParaLLEl N64"];

pub const SYSTEMS: [Playing; 15] = [
    Playing {
        system: "Nintendo - Nintendo Entertainment System",
        name: "NES",
        size: TV,
        cores: &[
            Core { file: "mesen", folder: "Mesen", package: "libretro-mesen", same: NES_SAVES },
            Core { file: "nestopia", folder: "Nestopia", package: "libretro-nestopia", same: NES_SAVES },
        ],
    },
    Playing {
        system: "Nintendo - Super Nintendo Entertainment System",
        name: "Super Nintendo",
        size: TV,
        cores: &[
            Core { file: "snes9x", folder: "Snes9x", package: "libretro-snes9x", same: SNES_SAVES },
            Core { file: "bsnes", folder: "bsnes", package: "libretro-bsnes", same: SNES_SAVES },
        ],
    },
    Playing {
        system: "Nintendo - Nintendo 64",
        name: "Nintendo 64",
        size: TV,
        cores: &[
            Core { file: "mupen64plus_next", folder: "Mupen64Plus-Next", package: "libretro-mupen64plus-next", same: N64_SAVES },
            Core { file: "parallel_n64", folder: "ParaLLEl N64", package: "libretro-parallel-n64", same: N64_SAVES },
        ],
    },
    Playing { system: "Nintendo - GameCube", name: "GameCube", size: TV, cores: &[Core { file: "dolphin", folder: "dolphin-emu", package: "libretro-dolphin", same: &[] }] },
    Playing { system: "Nintendo - Wii", name: "Wii", size: WIDE, cores: &[Core { file: "dolphin", folder: "dolphin-emu", package: "libretro-dolphin", same: &[] }] },
    Playing {
        system: "Nintendo - Game Boy Color",
        name: "Game Boy",
        size: (800, 720),
        cores: &[
            Core { file: "mgba", folder: "mGBA", package: "libretro-mgba", same: &["Gambatte", "SameBoy"] },
            Core { file: "gambatte", folder: "Gambatte", package: "libretro-gambatte", same: &["mGBA", "SameBoy"] },
        ],
    },
    Playing { system: "Nintendo - Game Boy Advance", name: "Game Boy Advance", size: (1088, 720), cores: &[Core { file: "mgba", folder: "mGBA", package: "libretro-mgba", same: &[] }] },
    Playing {
        system: "Nintendo - Nintendo DS",
        name: "Nintendo DS",
        size: (480, 720),
        cores: &[
            Core { file: "desmume", folder: "DeSmuME", package: "libretro-desmume", same: &["DeSmuME 2015"] },
            Core { file: "melonds", folder: "melonDS", package: "libretro-melonds", same: &[] },
        ],
    },
    Playing {
        system: "Sony - PlayStation",
        name: "PlayStation",
        size: TV,
        cores: &[
            Core { file: "swanstation", folder: "SwanStation", package: "", same: PS1_SAVES },
            Core { file: "mednafen_psx_hw", folder: "Beetle PSX HW", package: "libretro-beetle-psx-hw", same: PS1_SAVES },
            Core { file: "mednafen_psx", folder: "Beetle PSX", package: "libretro-beetle-psx", same: PS1_SAVES },
        ],
    },
    Playing {
        system: PS2,
        name: "PlayStation 2",
        size: TV,
        cores: &[
            Core { file: "pcsx2", folder: "LRPS2", package: "", same: &["ParaLLEl PS2"] },
            Core { file: "play", folder: "Play!", package: "libretro-play", same: &[] },
        ],
    },
    Playing { system: "Sony - PlayStation Portable", name: "PlayStation Portable", size: WIDE, cores: &[Core { file: "ppsspp", folder: "PPSSPP", package: "libretro-ppsspp", same: &[] }] },
    Playing { system: "Sega - Dreamcast", name: "Dreamcast", size: TV, cores: &[Core { file: "flycast", folder: "Flycast", package: "libretro-flycast", same: &[] }] },
    Playing {
        system: "Sega - Mega Drive - Genesis",
        name: "Genesis",
        size: TV,
        cores: &[
            Core { file: "genesis_plus_gx", folder: "Genesis Plus GX", package: "libretro-genesis-plus-gx", same: &["Genesis Plus GX Wide"] },
            Core { file: "picodrive", folder: "PicoDrive", package: "libretro-picodrive", same: &[] },
        ],
    },
    Playing { system: "Atari - 7800", name: "Atari 7800", size: TV, cores: &[Core { file: "prosystem", folder: "ProSystem", package: "", same: &[] }] },
    Playing { system: "Atari - Jaguar", name: "Atari Jaguar", size: TV, cores: &[Core { file: "virtualjaguar", folder: "Virtual Jaguar", package: "", same: &[] }] },
];
pub const PS2: &str = "Sony - PlayStation 2";

pub fn core_dirs() -> Vec<PathBuf> {
    match std::env::var("CASTLE_CORES_DIR") {
        Ok(dirs) if !dirs.is_empty() => dirs.split(':').map(PathBuf::from).collect(),
        _ => CORE_DIRS.iter().map(PathBuf::from).collect(),
    }
}

pub fn playing(system: &str) -> Option<&'static Playing> {
    SYSTEMS.iter().find(|s| s.system == system)
}

impl Playing {
    /// The core that plays this system here, and its file.
    pub fn core(&self, dirs: &[PathBuf]) -> Option<(&'static Core, PathBuf)> {
        self.cores.iter().find_map(|core| Some((core, dirs.iter().map(|dir| dir.join(format!("{}_libretro.so", core.file))).find(|file| file.is_file())?)))
    }

    /// What to do about a core that is not there, in words for the app.
    pub fn missing(&self) -> String {
        let by_hand = self.cores.first().filter(|core| core.package.is_empty()).map(|core| format!("{}_libretro.so in {}", core.file, CORE_DIRS[0]));
        let package = self.cores.iter().map(|core| core.package).find(|p| !p.is_empty()).map(|p| format!("the package {p}"));
        let what = match (by_hand, package) {
            (Some(file), Some(package)) => format!("{file}, or {package}"),
            (Some(one), None) | (None, Some(one)) => one,
            (None, None) => "a core for it".into(),
        };
        format!("The castle computer has nothing that plays {} games yet. It needs {what}.", self.name)
    }
}

/// One save on the games drive, as saves.rs lists them.
pub struct Kept<'a> {
    /// Its path under the games folder.
    pub id: &'a str,
    pub core: &'a str,
    pub state: bool,
    /// The game file's name it was saved under.
    pub stem: &'a str,
    pub modified: u64,
}

/// The folders, under the games folder, a game's in-game saves and its saved states go to:
/// where that game's newest save already is when this core can read it; else beside the saves
/// there are; else `home`, RetroArch's own folder.
pub fn save_folders(core: &Core, stem: &str, kept: &[Kept], home: &str) -> (String, String) {
    let reads = |name: &str| name == core.folder || core.same.contains(&name);
    // The folder that holds the cores' folders: "Saves/RetroArch" of "Saves/RetroArch/mGBA/Game.srm".
    let above = |kept: &Kept| kept.id.find(&format!("/{}/", kept.core)).map(|at| kept.id[..at].to_string());
    let newest = |state: bool, this_game: bool| {
        kept.iter()
            .filter(|k| k.state == state && above(k).is_some() && (!this_game || (k.stem == stem && if state { k.core == core.folder } else { reads(k.core) })))
            .max_by_key(|k| k.modified)
    };
    let folder = |state: bool| match newest(state, true) {
        Some(own) => format!("{}/{}", above(own).unwrap_or_default(), own.core),
        None => {
            let top = newest(state, false).and_then(above).unwrap_or_else(|| format!("{home}/{}", if state { "states" } else { "saves" }));
            format!("{top}/{}", core.folder)
        }
    };
    (folder(false), folder(true))
}

/// What RetroArch is told for one game. Every path is one castled or the stage made.
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
pub struct Settings<'a> {
    pub core: &'a str,
    pub saves: &'a Path,
    pub states: &'a Path,
    /// Where consoles' own start-up files (BIOS) and memory cards are.
    pub system: &'a Path,
    /// The stage's own folder, kept between games: shaders made ready, the cores' options.
    pub keep: &'a Path,
}

/// What the cores are set to, under the stage's own folder: RetroArch adds the rest to it.
#[cfg(any(target_os = "linux", test))]
pub const OPTIONS_FILE: &str = "core-options.cfg";
/// What that file begins with. A DS's lower screen is touched with the right stick.
#[cfg(any(target_os = "linux", test))]
pub const FIRST_OPTIONS: &str = "desmume_pointer_device_r = \"emulated\"\n";

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
const ALWAYS: &[(&str, &str)] = &[
    // The picture: the whole of the stage's desktop, as fast as the console made it and no
    // faster, with nothing of RetroArch's own over it.
    ("video_driver", "glcore"),
    ("video_fullscreen", "true"),
    ("video_windowed_fullscreen", "true"),
    ("video_vsync", "false"),
    ("vrr_runloop_enable", "true"),
    ("video_threaded", "false"),
    ("aspect_ratio_index", "22"),
    ("video_font_enable", "false"),
    ("menu_enable_widgets", "false"),
    // The sound: into the pipe the stage reads, at the game's own pace.
    ("audio_driver", "alsa"),
    ("audio_sync", "false"),
    ("audio_rate_control", "false"),
    ("audio_out_rate", "48000"),
    ("audio_latency", "16"),
    // The pad: only what feeder.rs sends.
    ("input_driver", "wayland"),
    ("input_joypad_driver", "null"),
    ("input_autodetect_enable", "false"),
    ("network_remote_enable", "true"),
    ("network_remote_enable_user_p1", "true"),
    // One file for what the cores themselves can be set to, begun with FIRST_OPTIONS.
    ("global_core_options", "true"),
    // Saving, loading and leaving are asked for on its standard input.
    ("stdin_cmd_enable", "true"),
    ("network_cmd_enable", "false"),
    ("quit_press_twice", "false"),
    ("pause_nonactive", "false"),
    // Saves go to the folders given, named after the game, and are written while the game
    // runs, not only when it ends.
    ("sort_savefiles_enable", "false"),
    ("sort_savestates_enable", "false"),
    ("sort_savefiles_by_content_enable", "false"),
    ("sort_savestates_by_content_enable", "false"),
    ("savefiles_in_content_dir", "false"),
    ("savestates_in_content_dir", "false"),
    ("systemfiles_in_content_dir", "false"),
    ("savestate_auto_index", "false"),
    ("savestate_auto_save", "false"),
    ("savestate_auto_load", "false"),
    ("savestate_thumbnail_enable", "false"),
    ("autosave_interval", "10"),
    ("config_save_on_exit", "false"),
    ("history_list_enable", "false"),
    ("content_runtime_log", "false"),
    ("cheevos_enable", "false"),
];

#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
impl Settings<'_> {
    pub fn text(&self) -> String {
        let mut text: String = ALWAYS.iter().map(|(key, value)| format!("{key} = \"{value}\"\n")).collect();
        let mut say = |key: &str, value: &dyn std::fmt::Display| text.push_str(&format!("{key} = \"{value}\"\n"));
        say("network_remote_base_port", &super::feeder::PORT);
        say("savefile_directory", &self.saves.display());
        say("savestate_directory", &self.states.display());
        say("system_directory", &self.system.display());
        say("core_options_path", &self.keep.join(OPTIONS_FILE).display());
        say("cache_directory", &self.keep.join("cache").display());
        // A PlayStation pad with sticks, the later one: games that know no sticks see a plain
        // pad until they ask for them.
        match self.core {
            "swanstation" => say("input_libretro_device_p1", &261),
            "mednafen_psx_hw" | "mednafen_psx" => say("input_libretro_device_p1", &517),
            _ => {}
        }
        text
    }
}

/// A path under the games folder made of plain names only: nothing that climbs out of it.
pub fn under(root: &Path, relative: &str) -> Option<PathBuf> {
    let mut path = root.to_path_buf();
    for part in relative.split('/') {
        // RetroArch's settings are lines of quoted text: a name with a quote or a line end in
        // it could write a setting of its own.
        if part.is_empty() || part == "." || part == ".." || part.contains(['\\', '"']) || part.chars().any(char::is_control) {
            return None;
        }
        path.push(part);
    }
    Some(path)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn kept(id: &'static str, core: &'static str, state: bool, modified: u64) -> Kept<'static> {
        let name = id.rsplit('/').next().unwrap();
        Kept { id, core, state, stem: &name[..name.find('.').unwrap()], modified }
    }

    #[test]
    fn every_system_the_library_knows_by_playlist_has_a_core() {
        for system in SYSTEMS.iter() {
            assert!(!system.cores.is_empty());
            assert!(system.size.0 % 16 == 0 && system.size.1 % 16 == 0, "{}", system.system);
        }
        assert!(playing("Nintendo - Wii").is_some());
        assert!(playing("Sony - PlayStation 3").is_none());
    }

    #[test]
    fn the_first_installed_core_plays_and_a_missing_one_is_named() {
        let dir = std::env::temp_dir().join(format!("castled-cores-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let dirs = [dir.join("by-hand"), dir.clone()];
        let ps2 = playing(PS2).unwrap();
        assert!(ps2.core(&dirs).is_none());
        assert!(ps2.missing().contains("pcsx2_libretro.so in /opt/castle/arcade/cores"), "{}", ps2.missing());
        assert!(ps2.missing().contains("libretro-play"));
        std::fs::write(dir.join("play_libretro.so"), b"").unwrap();
        assert_eq!(ps2.core(&dirs).unwrap().0.file, "play");
        std::fs::create_dir_all(&dirs[0]).unwrap();
        std::fs::write(dirs[0].join("pcsx2_libretro.so"), b"").unwrap();
        assert_eq!(ps2.core(&dirs).unwrap().0.file, "pcsx2", "the one put there by hand is the better one");
        assert!(playing("Nintendo - Nintendo 64").unwrap().missing().contains("libretro-mupen64plus-next"));
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_game_goes_on_from_the_save_it_has() {
        let snes = &playing("Nintendo - Super Nintendo Entertainment System").unwrap().cores[0];
        let drive = [
            kept("Saves/RetroArch/bsnes2014/Sky Runner.srm", "bsnes2014", false, 50),
            kept("Saves/RetroArch/Snes9x/Sky Runner.srm", "Snes9x", false, 20),
            kept("Saves/RetroArch/mGBA/Other.srm", "mGBA", false, 90),
            kept("Saves/RetroArch/states/bsnes2014/Sky Runner.state", "bsnes2014", true, 60),
        ];
        let (saves, states) = save_folders(snes, "Sky Runner", &drive, "Apps/RetroArch");
        assert_eq!(saves, "Saves/RetroArch/bsnes2014", "the newest save any of these cores reads");
        assert_eq!(states, "Saves/RetroArch/states/Snes9x", "a state is only its own core's");

        let (saves, _) = save_folders(snes, "Never Played", &drive, "Apps/RetroArch");
        assert_eq!(saves, "Saves/RetroArch/Snes9x", "beside the saves there are");
        let (saves, states) = save_folders(snes, "Sky Runner", &[], "Apps/RetroArch");
        assert_eq!((saves.as_str(), states.as_str()), ("Apps/RetroArch/saves/Snes9x", "Apps/RetroArch/states/Snes9x"));
    }

    #[test]
    fn the_settings_name_the_games_own_save_folders() {
        let at = |p: &'static str| Path::new(p);
        let text = Settings { core: "swanstation", saves: at("/games/Saves/SwanStation"), states: at("/games/states"), system: at("/games/system"), keep: at("/keep") }.text();
        assert!(text.contains("savefile_directory = \"/games/Saves/SwanStation\"\n"));
        assert!(text.contains("input_libretro_device_p1 = \"261\"\n"));
        assert!(text.lines().all(|line| line.ends_with('"') && line.matches('"').count() == 2));
    }

    #[test]
    fn a_path_stays_under_the_games_folder() {
        let root = Path::new("/games");
        assert_eq!(under(root, "Roms/Sega Genesis/It's (USA) [!].md"), Some(root.join("Roms").join("Sega Genesis").join("It's (USA) [!].md")));
        for bad in ["", "/etc/passwd", "../x", "Roms/../../x", "Roms//x", "a\\b", "a\"\nvideo_driver = \"x", "Roms/\u{7}"] {
            assert_eq!(under(root, bad), None, "{bad}");
        }
    }
}

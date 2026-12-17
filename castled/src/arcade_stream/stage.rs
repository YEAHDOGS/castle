//! The stage: one game, running on the castle computer with nobody at its screen.
//!
//! The daemon's account may not touch the graphics card and should not run games. So this is
//! another small job of the same binary, `castled arcade`, started by systemd once per
//! connection on a socket only the daemon may open (os/tools/castle/box/arcade/), like the
//! terminal's (console.rs). It runs as an account of its own, with no network but its own
//! empty one, and sees only the games folder. The connection is its standard input and output:
//!   * The first frame is the order: which system, which game, where the saves go. Nothing of
//!     it is a command. The core comes from the table in cores.rs, and every path must be one
//!     under the games folder.
//!   * Then pad states, the four acts and the picture's level come in; the picture, the sound
//!     and what happens go out (wire.rs).
//!   * When the connection closes, however it does, the game is told to quit (so it writes its
//!     save), and everything the stage started ends with it.
//!
//! The parts: a desktop with no screen (labwc, drawn by the graphics card), RetroArch full
//! screen on it, this process watching that desktop (wayland.rs), ffmpeg making H.264 of what
//! it sees (picture.rs), RetroArch's sound read from a pipe (sound.rs), and its "remote pad"
//! for the buttons (feeder.rs).

use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use super::{
    cores::{self, FIRST_OPTIONS, OPTIONS_FILE, Settings},
    feeder::{self, Feeder, Next},
    picture::{Encoder, Tag, nv12},
    sound::{self, Opus},
    wayland::Screen,
    wire::{self, Act, LEVELS},
};

/// How often the stage's desktop may draw, in pictures a second: far more than a game makes,
/// so a new one is seen within a few milliseconds.
const REFRESH: u32 = 240;
/// No new picture for this long (a paused game): the encoder is closed until there is one. Some
/// graphics cards go to sleep after five idle seconds, and an AMD card that has to with an
/// encoder still open fails at it and answers nobody again until the computer is restarted.
const RESTS_AFTER: Duration = Duration::from_secs(2);
const QUIT_WITHIN: Duration = Duration::from_secs(10);
const SAVED_WITHIN: Duration = Duration::from_secs(8);

const SIGKILL: i32 = 9;
const SIGTERM: i32 = 15;
const SIGCONT: i32 = 18;
const SIGSTOP: i32 = 19;

unsafe extern "C" {
    fn kill(pid: i32, sig: i32) -> i32;
    fn mkfifo(path: *const std::ffi::c_char, mode: u32) -> i32;
}

fn signal(pid: u32, sig: i32) {
    // SAFETY: a plain call. The process is this one's own child.
    unsafe { kill(pid as i32, sig) };
}

/// What goes back to the daemon. Every thread writes whole frames.
struct Out {
    to: Mutex<File>,
    began: Instant,
}

impl Out {
    fn now(&self) -> u32 {
        self.began.elapsed().as_millis() as u32
    }

    fn send(&self, kind: u8, flags: u8, stamp: u32, payload: &[u8]) {
        if let Ok(mut to) = self.to.lock() {
            // A closed connection is noticed where it is read.
            let _ = to.write_all(&wire::frame(kind, flags, stamp, payload));
        }
    }

    fn json(&self, kind: u8, value: serde_json::Value) {
        self.send(kind, 0, self.now(), value.to_string().as_bytes());
    }

    fn state(&self, state: &str, words: &str) {
        self.json(wire::STATE, serde_json::json!({ "state": state, "words": words }));
    }
}

/// The encoder at work, and the one about to take its place when the level changes: the old
/// one goes on until the new one has made a picture to start from.
struct Pictures {
    out: Arc<Out>,
    card: Option<String>,
    size: (u32, u32),
    encoders: Mutex<Vec<(u64, Encoder)>>,
    made: AtomicU64,
    /// The encoder whose pictures are sent.
    current: Arc<AtomicU64>,
    /// The graphics card's encoder did not work: the processor's is used.
    by_processor: AtomicBool,
    failed: Arc<AtomicBool>,
    level: AtomicU64,
    /// When the last picture came; None once the encoders were closed for want of one.
    last: Mutex<Option<Instant>>,
}

impl Pictures {
    fn new(out: Arc<Out>, card: Option<String>, size: (u32, u32)) -> Self {
        let by_processor = AtomicBool::new(card.is_none());
        Self { out, card, size, encoders: Mutex::default(), made: AtomicU64::new(0), current: Arc::default(), by_processor, failed: Arc::default(), level: AtomicU64::new(0), last: Mutex::new(Some(Instant::now())) }
    }

    fn set_level(&self, level: usize) {
        let level = level.min(LEVELS.len() - 1);
        self.level.store(level as u64, Ordering::SeqCst);
        // Closed: the next picture opens one, with this level.
        if self.last.lock().is_ok_and(|last| last.is_some()) {
            self.open(level);
        }
    }

    /// Closes the encoders when no picture has come for a while (RESTS_AFTER).
    fn rest(&self) {
        let Ok(mut last) = self.last.lock() else { return };
        if last.is_some_and(|last| last.elapsed() > RESTS_AFTER) {
            *last = None;
            // None of them is the current one any more, so their end is no failure.
            self.current.store(self.made.load(Ordering::SeqCst), Ordering::SeqCst);
            if let Ok(mut encoders) = self.encoders.lock() {
                encoders.clear();
            }
        }
    }

    fn open(&self, level: usize) {
        let (kbps, half) = LEVELS[level];
        let mine = self.made.fetch_add(1, Ordering::SeqCst) + 1;
        let card = self.card.as_deref().filter(|_| !self.by_processor.load(Ordering::SeqCst));
        let (out, current, failed) = (self.out.clone(), self.current.clone(), self.failed.clone());
        let mut config = Vec::new();
        let mut worked = false;
        let started = Encoder::start(card, self.size, kbps, half, move |made| match made {
            Some((Tag::Config(bytes), _)) => config = bytes,
            Some((Tag::Picture { key, bytes }, stamp)) => {
                worked = true;
                if key && current.fetch_max(mine, Ordering::SeqCst) < mine {
                    out.send(wire::CONFIG, 0, stamp, &config);
                }
                if current.load(Ordering::SeqCst) == mine {
                    out.send(wire::PICTURE, if key { wire::KEY } else { 0 }, stamp, &bytes);
                }
            }
            // One that is taken down before its first picture was replaced, not broken.
            None => {
                if !worked && current.load(Ordering::SeqCst) < mine {
                    failed.store(true, Ordering::SeqCst);
                }
            }
        });
        match started {
            Ok(encoder) => {
                if let Ok(mut encoders) = self.encoders.lock() {
                    encoders.push((mine, encoder));
                }
            }
            Err(err) => {
                eprintln!("[castle-arcade] ffmpeg: {err}");
                self.failed.store(true, Ordering::SeqCst);
            }
        }
    }

    /// One picture of the desktop, to whoever encodes. False: no video can be made here.
    fn show(&self, shot: &super::wayland::Shot) -> bool {
        let rested = self.last.lock().is_ok_and(|mut last| last.replace(Instant::now()).is_none());
        if rested {
            self.open(self.level.load(Ordering::SeqCst) as usize);
        }
        if self.failed.swap(false, Ordering::SeqCst) {
            if self.by_processor.swap(true, Ordering::SeqCst) {
                return false;
            }
            eprintln!("[castle-arcade] the graphics card made no video; the processor does it");
            self.set_level(self.level.load(Ordering::SeqCst) as usize);
        }
        let stamp = self.out.now();
        let current = self.current.load(Ordering::SeqCst);
        let Ok(mut encoders) = self.encoders.lock() else { return false };
        encoders.retain(|(made, _)| *made >= current);
        for (_, encoder) in encoders.iter() {
            encoder.offer(stamp, |to| nv12(shot.bytes, (shot.width, shot.height), shot.stride, shot.red_first, encoder.half, to));
        }
        true
    }
}

struct Stage {
    out: Arc<Out>,
    pictures: Pictures,
    feeder: (Mutex<Feeder>, Condvar),
    desktop: Mutex<Child>,
    game: Mutex<Child>,
    game_pid: AtomicU32,
    /// How RetroArch was started.
    retroarch: Mutex<Command>,
    asks: Mutex<ChildStdin>,
    paused: AtomicBool,
    ended: AtomicBool,
    /// Where this game's saved state is.
    state_file: PathBuf,
    /// This run's own folder, taken away at the end.
    run: PathBuf,
}

impl Stage {
    fn tell_game(&self, sig: i32) {
        signal(self.game_pid.load(Ordering::SeqCst), sig);
    }

    /// Starts RetroArch again when it crashed before the game was open: that happens now and
    /// then and the next start works. Not when it ended by itself: it cannot open this game.
    fn again_from_the_start(&self) -> bool {
        let crashed = self.game.lock().is_ok_and(|mut game| game.try_wait().is_ok_and(|end| end.is_some_and(|end| end.signal().is_some())));
        if !crashed || self.ended.load(Ordering::SeqCst) {
            return false;
        }
        let Some(mut child) = self.retroarch.lock().ok().and_then(|mut retroarch| retroarch.spawn().ok()) else { return false };
        let (Some(to), Ok(mut asks), Ok(mut game)) = (child.stdin.take(), self.asks.lock(), self.game.lock()) else { return false };
        eprintln!("[castle-arcade] RetroArch crashed while starting; trying once more");
        self.game_pid.store(child.id(), Ordering::SeqCst);
        *asks = to;
        *game = child;
        true
    }

    fn ask(&self, command: &str) {
        if let Ok(mut to) = self.asks.lock() {
            let _ = writeln!(to, "{command}").and_then(|_| to.flush());
        }
    }

    fn act(&self, act: Act) {
        match act {
            Act::Pause => {
                self.paused.store(true, Ordering::SeqCst);
                self.tell_game(SIGSTOP);
                self.out.state("paused", "");
            }
            Act::Resume => {
                self.paused.store(false, Ordering::SeqCst);
                self.tell_game(SIGCONT);
                self.out.state("playing", "");
            }
            // A paused game must run for a moment to save or load.
            Act::Save => {
                self.tell_game(SIGCONT);
                let before = written(&self.state_file);
                self.ask("SAVE_STATE");
                let mut last = before;
                // Saved when the file is another one and no longer growing.
                let saved = until(SAVED_WITHIN, Duration::from_millis(100), || {
                    let now = written(&self.state_file);
                    let whole = now.is_some() && now != before && now == last;
                    last = now;
                    whole
                });
                self.again();
                self.out.state("said", if saved { "Saved." } else { "The castle could not save here. This game may only save in its own menus." });
            }
            Act::Load if written(&self.state_file).is_none() => self.out.state("said", "There is no saved state of this game yet."),
            Act::Load => {
                self.tell_game(SIGCONT);
                self.ask("LOAD_STATE");
                std::thread::sleep(Duration::from_millis(400));
                self.again();
                self.out.state("said", "Went back to the saved state.");
            }
        }
    }

    /// Stops the game again after an act, when it was paused.
    fn again(&self) {
        if self.paused.load(Ordering::SeqCst) {
            self.tell_game(SIGSTOP);
        }
    }

    fn gone(&self) -> bool {
        self.game.lock().map(|mut game| !matches!(game.try_wait(), Ok(None))).unwrap_or(true)
    }

    /// Ends the game, letting it write its save, then everything else, and this process.
    fn end(&self, words: &str) {
        if self.ended.swap(true, Ordering::SeqCst) {
            // Another thread is ending it: this one only waits for the process to go.
            loop {
                std::thread::sleep(Duration::from_secs(1));
            }
        }
        let often = Duration::from_millis(30);
        if !self.gone() {
            self.tell_game(SIGCONT);
            // Asked again and again: RetroArch does not hear it while it is still starting.
            let quit = || {
                self.ask("QUIT");
                until(Duration::from_millis(500), often, || self.gone())
            };
            if !until(QUIT_WITHIN, often, quit) {
                self.tell_game(SIGTERM);
                if !until(Duration::from_secs(2), often, || self.gone()) {
                    self.tell_game(SIGKILL);
                }
            }
        }
        self.out.json(wire::END, serde_json::json!({ "words": words }));
        if let Ok(mut encoders) = self.pictures.encoders.lock() {
            encoders.clear();
        }
        if let Ok(mut desktop) = self.desktop.lock() {
            signal(desktop.id(), SIGTERM);
            if !until(Duration::from_secs(2), often, || !matches!(desktop.try_wait(), Ok(None))) {
                let _ = desktop.kill();
                let _ = desktop.wait();
            }
        }
        let _ = fs::remove_dir_all(&self.run);
        std::process::exit(0);
    }

    /// Gives the game what the player holds, as it reads it.
    fn feed(&self) {
        let Ok(socket) = std::net::UdpSocket::bind(("127.0.0.1", 0)) else { return };
        let mut seen = 0;
        loop {
            let next = {
                let (lock, more) = &self.feeder;
                let Ok(mut feeder) = lock.lock() else { return };
                loop {
                    match feeder.next(self.out.began.elapsed().as_millis() as u64) {
                        Next::Nothing => {
                            if feeder.seen() != seen {
                                seen = feeder.seen();
                                self.out.send(wire::ECHO, 0, self.out.now(), &seen.to_be_bytes());
                            }
                            let Ok(woken) = more.wait(feeder) else { return };
                            feeder = woken;
                        }
                        next => break next,
                    }
                }
            };
            match next {
                Next::Send(message) => {
                    let _ = socket.send_to(&message, ("127.0.0.1", feeder::PORT));
                    // RetroArch reads one a frame. A paused game reads none: what comes
                    // meanwhile waits in the feeder, which keeps only the newest.
                    let sent = Instant::now();
                    while fs::read_to_string("/proc/net/udp").ok().and_then(|table| feeder::all_read(&table)) == Some(false) {
                        std::thread::sleep(Duration::from_millis(if sent.elapsed() < Duration::from_secs(1) { 1 } else { 20 }));
                    }
                }
                _ => std::thread::sleep(Duration::from_millis(4)),
            }
        }
    }

    /// Reads RetroArch's sound and sends it, ten milliseconds at a time.
    fn listen(&self, mut pipe: File, mut opus: Opus) {
        let mut raw = vec![0u8; sound::SAMPLES * 4];
        let mut samples = [0f32; sound::SAMPLES];
        while pipe.read_exact(&mut raw).is_ok() {
            for (sample, bytes) in samples.iter_mut().zip(raw.chunks_exact(4)) {
                *sample = f32::from_le_bytes([bytes[0], bytes[1], bytes[2], bytes[3]]);
            }
            if let Some(packet) = opus.packet(&samples) {
                self.out.send(wire::SOUND, 0, self.out.now(), &packet);
            }
        }
    }
}

fn until(within: Duration, every: Duration, mut done: impl FnMut() -> bool) -> bool {
    let by = Instant::now() + within;
    loop {
        if done() {
            return true;
        }
        if Instant::now() > by {
            return false;
        }
        std::thread::sleep(every);
    }
}

fn written(file: &Path) -> Option<(SystemTime, u64)> {
    let meta = fs::metadata(file).ok()?;
    Some((meta.modified().ok()?, meta.len()))
}

/// What the daemon asks for. Paths are under the games folder.
#[derive(serde::Deserialize)]
struct Order {
    system: String,
    game: String,
    saves: String,
    states: String,
    /// RetroArch's own system folder on the games drive, when it has one.
    firmware: Option<String>,
    /// For PlayStation 2: where its BIOS and its memory cards are.
    #[serde(default)]
    bios: Option<String>,
    #[serde(default)]
    cards: Option<String>,
    level: u8,
}

/// A folder under the games folder that is there (made when asked) and really under it.
fn folder(root: &Path, relative: &str, make: bool) -> Option<PathBuf> {
    let path = cores::under(root, relative)?;
    if make {
        fs::create_dir_all(&path).ok()?;
    }
    fs::canonicalize(&path).ok().filter(|real| real.starts_with(root) && real.is_dir())
}

/// The first graphics card, unless CASTLE_ARCADE_CARD names one ("none" for no card).
fn card() -> Option<String> {
    if let Ok(named) = std::env::var("CASTLE_ARCADE_CARD") {
        return Some(named).filter(|n| n != "none");
    }
    let is_card = |p: &PathBuf| p.file_name().is_some_and(|n| n.to_string_lossy().starts_with("renderD"));
    fs::read_dir("/dev/dri").ok()?.flatten().map(|e| e.path()).filter(is_card).min().map(|p| p.display().to_string())
}

const NOT_STARTED: &str = "The castle could not start its game screen.";

fn failed(what: &str, err: impl std::fmt::Display) -> String {
    eprintln!("[castle-arcade] {what}: {err}");
    NOT_STARTED.into()
}

/// This run's folders: its own, and the one kept between games.
struct Places {
    run: PathBuf,
    keep: PathBuf,
    session: PathBuf,
}

impl Places {
    fn make() -> std::io::Result<Self> {
        let run = std::env::var_os("RUNTIME_DIRECTORY").map(PathBuf::from).unwrap_or_else(std::env::temp_dir).join(format!("game-{}", std::process::id()));
        let keep = std::env::var_os("STATE_DIRECTORY").map(PathBuf::from).unwrap_or_else(|| run.join("keep"));
        let session = run.join("session");
        for dir in [&session, &run.join("labwc"), &keep.join("cache"), &keep.join("system")] {
            fs::create_dir_all(dir)?;
        }
        fs::set_permissions(&session, fs::Permissions::from_mode(0o700))?;
        Ok(Self { run, keep, session })
    }

    fn ps2(&self, bios: &Path, cards: &Path) -> std::io::Result<PathBuf> {
        let system = self.keep.join("ps2");
        fs::create_dir_all(system.join("pcsx2"))?;
        for (name, to) in [("bios", bios), ("memcards", cards)] {
            let link = system.join("pcsx2").join(name);
            let _ = fs::remove_file(&link);
            std::os::unix::fs::symlink(to, &link)?;
        }
        Ok(system)
    }
}

/// The desktop nobody sits at, and this process's view of it. Also the name of its socket.
fn start_desktop(places: &Places, card: Option<&str>, size: (u32, u32)) -> Result<(Child, String, Screen), String> {
    let labwc = places.run.join("labwc");
    fs::write(labwc.join("rc.xml"), "<labwc_config><core><decoration>client</decoration></core></labwc_config>\n").map_err(|e| failed("its settings", e))?;
    let mut desktop = Command::new("labwc");
    desktop.arg("-C").arg(&labwc).env("HOME", &places.keep).env("XDG_CACHE_HOME", places.keep.join("cache")).env("XDG_RUNTIME_DIR", &places.session).env("WLR_BACKENDS", "headless").env("WLR_LIBINPUT_NO_DEVICES", "1");
    desktop.env_remove("WAYLAND_DISPLAY").env_remove("DISPLAY").stdin(Stdio::null()).stdout(Stdio::null());
    match card {
        Some(node) => desktop.env("WLR_RENDERER", "gles2").env("WLR_RENDER_DRM_DEVICE", node),
        None => desktop.env("WLR_RENDERER", "pixman"),
    };
    let mut desktop = desktop.spawn().map_err(|e| failed("labwc", e))?;
    let socket = || fs::read_dir(&places.session).ok()?.flatten().map(|e| e.file_name().to_string_lossy().into_owned()).find(|n| n.starts_with("wayland-") && !n.ends_with(".lock"));
    let by = Instant::now() + Duration::from_secs(10);
    let mut why = String::from("no socket");
    while Instant::now() < by && matches!(desktop.try_wait(), Ok(None)) {
        if let Some(socket) = socket() {
            match Screen::open(&places.session.join(&socket), size.0, size.1, REFRESH) {
                Ok(screen) => return Ok((desktop, socket, screen)),
                Err(err) => why = err.to_string(),
            }
        }
        std::thread::sleep(Duration::from_millis(50));
    }
    let _ = desktop.kill();
    let _ = desktop.wait();
    Err(failed("the desktop did not come up", why))
}

/// Sets everything up. An error is words for the app.
fn start(out: &Arc<Out>, order: &Order) -> Result<Arc<Stage>, String> {
    let root = std::env::var("CASTLE_ARCADE_DIR").ok().and_then(|dir| fs::canonicalize(dir).ok()).ok_or("The castle computer's game job does not know where the games are.")?;
    let playing = cores::playing(&order.system).ok_or("The castle cannot play games of this system.")?;
    let (core, core_file) = playing.core(&cores::core_dirs()).ok_or_else(|| playing.missing())?;
    let game = cores::under(&root, &order.game).and_then(|p| fs::canonicalize(p).ok()).filter(|p| p.starts_with(&root)).ok_or("That game's file is not on the drive right now.")?;
    let saves = folder(&root, &order.saves, true).ok_or("The castle cannot write to this game's saves folder.")?;
    let states = folder(&root, &order.states, true).ok_or("The castle cannot write to this game's saves folder.")?;

    let places = Places::make().map_err(|e| failed("its folders", e))?;
    let given = |name: &Option<String>| name.as_deref().and_then(|name| folder(&root, name, false));
    let firmware = match (given(&order.bios), given(&order.cards)) {
        // PCSX2 looks for both under one folder of its own: that one leads to where they are.
        (Some(bios), Some(cards)) => places.ps2(&bios, &cards).map_err(|e| failed("its memory cards", e))?,
        _ => given(&order.firmware).unwrap_or_else(|| places.keep.join("system")),
    };
    let (pipe_path, asound, config) = (places.run.join("sound"), places.run.join("asound.conf"), places.run.join("retroarch.cfg"));
    let pipe_name = pipe_path.display();
    let asound_text = format!("pcm.nul {{ type null }}\npcm.!default {{ type file slave {{ pcm \"nul\" }} file \"{pipe_name}\" format \"raw\" }}\n");
    fs::write(&asound, asound_text).map_err(|e| failed("its settings", e))?;
    let options = places.keep.join(OPTIONS_FILE);
    if !options.exists() {
        fs::write(&options, FIRST_OPTIONS).map_err(|e| failed("its settings", e))?;
    }
    fs::write(&config, Settings { core: core.file, saves: &saves, states: &states, system: &firmware, keep: &places.keep }.text()).map_err(|e| failed("its settings", e))?;
    let fifo = std::ffi::CString::new(pipe_name.to_string()).map_err(|e| failed("its sound", e))?;
    // SAFETY: a path that ends in a zero, and a plain number.
    if unsafe { mkfifo(fifo.as_ptr(), 0o600) } != 0 {
        return Err(failed("its sound", std::io::Error::last_os_error()));
    }
    // Open for both, so it neither waits for RetroArch nor ends when RetroArch closes it.
    let pipe = File::options().read(true).write(true).open(&pipe_path).map_err(|e| failed("its sound", e))?;

    let card = card();
    let (mut desktop, socket, mut screen) = start_desktop(&places, card.as_deref(), playing.size)?;
    let mut retroarch = Command::new("retroarch");
    retroarch.arg("--config").arg(&config).arg("-L").arg(&core_file).arg(&game);
    retroarch.env("XDG_RUNTIME_DIR", &places.session).env("WAYLAND_DISPLAY", &socket).env_remove("DISPLAY").env("ALSA_CONFIG_PATH", &asound);
    retroarch.env("HOME", &places.keep).env("XDG_CONFIG_HOME", places.keep.join("config")).env("XDG_CACHE_HOME", places.keep.join("cache"));
    let spawned = retroarch.stdin(Stdio::piped()).stdout(Stdio::null()).spawn().map_err(|err| {
        let _ = desktop.kill();
        let _ = desktop.wait();
        eprintln!("[castle-arcade] retroarch: {err}");
        "RetroArch is not installed on the castle computer."
    });
    let mut game_process = spawned?;
    let asks = game_process.stdin.take().ok_or(NOT_STARTED)?;
    let opus = Opus::open();
    out.json(wire::HELLO, serde_json::json!({ "width": playing.size.0, "height": playing.size.1, "rate": sound::RATE, "sound": opus.is_some() }));
    let stem = game.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
    let stage = Arc::new(Stage {
        out: out.clone(),
        pictures: Pictures::new(out.clone(), card, playing.size),
        feeder: Default::default(),
        desktop: Mutex::new(desktop),
        game_pid: AtomicU32::new(game_process.id()),
        retroarch: Mutex::new(retroarch),
        game: Mutex::new(game_process),
        asks: Mutex::new(asks),
        paused: AtomicBool::new(false),
        ended: AtomicBool::new(false),
        state_file: states.join(format!("{stem}.state")),
        run: places.run,
    });
    stage.pictures.set_level(order.level as usize);

    let watching = stage.clone();
    std::thread::spawn(move || {
        let mut could = true;
        let end = screen.watch(|shot| {
            could = watching.pictures.show(&shot);
            could
        });
        if let Err(err) = &end
            && !watching.ended.load(Ordering::SeqCst)
        {
            eprintln!("[castle-arcade] the desktop: {err}");
        }
        watching.end(if could { "The game's screen on the castle closed." } else { "The castle computer could not make a video of the game." });
    });
    let feeding = stage.clone();
    std::thread::spawn(move || feeding.feed());
    let listening = stage.clone();
    std::thread::spawn(move || match opus {
        Some(opus) => listening.listen(pipe, opus),
        // Read all the same: RetroArch waits when its pipe is full.
        None => {
            let mut pipe = pipe;
            let mut nothing = [0u8; 16 * 1024];
            while pipe.read(&mut nothing).is_ok() {}
        }
    });
    let waiting = stage.clone();
    std::thread::spawn(move || {
        let mut since: Option<Instant> = None;
        let mut tried = false;
        loop {
            if waiting.gone() && since.is_none() && !std::mem::replace(&mut tried, true) && waiting.again_from_the_start() {
                continue;
            }
            if waiting.gone() {
                let played = since.is_some_and(|since| since.elapsed() > Duration::from_secs(3));
                waiting.end(if played { "The game ended." } else { "The castle could not open this game." });
            }
            // RetroArch listens for its pad once the game is open.
            if since.is_none() && fs::read_to_string("/proc/net/udp").ok().and_then(|t| feeder::all_read(&t)).is_some() {
                since = Some(Instant::now());
                waiting.out.state("playing", "");
            }
            waiting.pictures.rest();
            std::thread::sleep(Duration::from_millis(100));
        }
    });
    Ok(stage)
}

/// The whole job, on standard input and output.
pub fn serve() -> i32 {
    let mut from = std::io::stdin().lock();
    let Ok(to) = std::os::fd::AsFd::as_fd(&std::io::stdout()).try_clone_to_owned() else { return 1 };
    let out = Arc::new(Out { to: Mutex::new(File::from(to)), began: Instant::now() });
    let order = match wire::read_frame(&mut from) {
        Ok(frame) if frame.kind == wire::START => serde_json::from_slice::<Order>(&frame.payload).ok(),
        _ => None,
    };
    let Some(order) = order else { return 1 };
    let stage = match start(&out, &order) {
        Ok(stage) => stage,
        Err(words) => {
            out.json(wire::END, serde_json::json!({ "words": words }));
            return 1;
        }
    };
    // Acts take a moment (a save is waited for), and pad states must not wait for them.
    let (acts, todo) = std::sync::mpsc::sync_channel::<Act>(4);
    let acting = stage.clone();
    std::thread::spawn(move || todo.iter().for_each(|act| acting.act(act)));
    while let Ok(frame) = wire::read_frame(&mut from) {
        match frame.kind {
            wire::PAD => {
                if let Some(pads) = wire::read_pads(&frame.payload)
                    && let Ok(mut feeder) = stage.feeder.0.lock()
                {
                    // No state at all: nobody holds the pad any more.
                    if pads.is_empty() { feeder.release() } else { feeder.take(&pads) }
                    stage.feeder.1.notify_one();
                }
            }
            wire::DO => {
                if let Some(act) = frame.payload.first().and_then(|b| Act::of(*b)) {
                    let _ = acts.try_send(act);
                }
            }
            wire::LEVEL => {
                if let Some(&level) = frame.payload.first() {
                    stage.pictures.set_level(level as usize);
                }
            }
            _ => break,
        }
    }
    stage.end("The game was stopped.");
    0
}

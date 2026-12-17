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

use std::time::{Duration, Instant};

/// No new picture for this long (a paused game): the encoder is closed until there is one. Some
/// graphics cards go to sleep after five idle seconds, and an AMD card that has to with an
/// encoder still open fails at it and answers nobody again until the computer is restarted.
const RESTS_AFTER: Duration = Duration::from_secs(2);
/// How long a restarted encoder has to produce a picture once frames are offered to it.
const RECOVER_WITHIN: Duration = Duration::from_secs(5);

const NO_VIDEO: &str = "The castle computer could not make a video of the game.";
const PICTURE_STOPPED: &str = "The game's picture stopped on the castle. What the game saved is kept.";
const PICTURE_RETRY_SAID: &str = "The picture stopped. Trying to bring it back.";
const PICTURE_STOPPING_SAID: &str = "The picture stopped. Closing the game so its save is kept.";

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Failure {
    /// Encoder exited before any picture had ever been produced.
    NeverStarted,
    /// Encoder exited after the game was already showing pictures.
    MidSession,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Outcome {
    Ok,
    /// Open a fresh encoder at the current level. `say`: tell the player video is restarting.
    Restart { say: bool },
    /// Video cannot start or could not resume: end the game cleanly with these words.
    Stop(&'static str),
}

/// Lifecycle of the video encoder(s), separate from process I/O so every transition is tested.
struct PictureState {
    level: usize,
    made: u64,
    /// The encoder whose pictures are currently sent (0 until the first keyframe arrives).
    current: u64,
    /// True once at least one picture has been sent during this game.
    ever_worked: bool,
    /// The graphics card's encoder did not work (or there is no card): the processor does it.
    by_processor: bool,
    /// True once our single mid-session restart has been attempted.
    restarted: bool,
    /// Waiting for restarted encoder `id` to produce a picture. `since` starts once a frame is
    /// offered to it, so a paused/static screen never times out recovery.
    recovering: Option<(u64, Option<Instant>)>,
    /// Unexpected exit noticed from an encoder callback or failed spawn.
    failed: Option<Failure>,
    /// When the last desktop frame came; None while encoders are resting.
    last_shot: Option<Instant>,
    closed: bool,
}

impl PictureState {
    fn new(has_card: bool, now: Instant) -> Self {
        Self {
            level: 0,
            made: 0,
            current: 0,
            ever_worked: false,
            by_processor: !has_card,
            restarted: false,
            recovering: None,
            failed: None,
            last_shot: Some(now),
            closed: false,
        }
    }

    fn set_level(&mut self, level: usize) -> bool {
        self.level = level;
        !self.closed && self.last_shot.is_some()
    }

    fn begin_open(&mut self, recovering_since: Option<Option<Instant>>) -> (u64, usize, bool) {
        self.made += 1;
        let mine = self.made;
        if let Some(since) = recovering_since {
            self.recovering = Some((mine, since));
        }
        (mine, self.level, !self.by_processor)
    }

    /// Returns `(send_config, send_picture)`.
    fn on_picture(&mut self, mine: u64, key: bool) -> (bool, bool) {
        if self.closed {
            return (false, false);
        }
        let send_config = key && mine > self.current;
        if send_config {
            self.current = mine;
        }
        let send_picture = self.current == mine;
        if send_picture {
            self.ever_worked = true;
            if self.recovering.is_some_and(|(id, _)| id <= mine) {
                self.recovering = None;
            }
        }
        (send_config, send_picture)
    }

    /// Called when an encoder exits or fails to spawn. `retired` is true for encoders closed on
    /// purpose (resting, replaced by a newer encoder, or stage shutdown).
    fn on_exit(&mut self, mine: u64, retired: bool) {
        if self.closed || retired || self.current > mine || self.last_shot.is_none() {
            return;
        }
        self.failed = Some(if self.ever_worked { Failure::MidSession } else { Failure::NeverStarted });
    }

    fn decide(&mut self, now: Instant) -> Outcome {
        if self.closed {
            return Outcome::Ok;
        }
        if let Some(failure) = self.failed.take() {
            return match failure {
                Failure::NeverStarted => {
                    if !self.by_processor {
                        self.by_processor = true;
                        Outcome::Restart { say: false }
                    } else {
                        Outcome::Stop(NO_VIDEO)
                    }
                }
                Failure::MidSession => {
                    if !self.restarted {
                        self.restarted = true;
                        self.by_processor = true;
                        Outcome::Restart { say: true }
                    } else {
                        self.recovering = None;
                        Outcome::Stop(PICTURE_STOPPED)
                    }
                }
            };
        }
        if let Some((_, Some(since))) = self.recovering
            && now.saturating_duration_since(since) > RECOVER_WITHIN
        {
            self.recovering = None;
            return Outcome::Stop(PICTURE_STOPPED);
        }
        Outcome::Ok
    }

    /// Called when a desktop frame arrives. Returns `(woke_from_rest, outcome)`.
    fn on_shot(&mut self, now: Instant) -> (bool, Outcome) {
        if self.closed {
            return (false, Outcome::Ok);
        }
        let rested = self.last_shot.replace(now).is_none();
        if rested {
            self.failed = None;
            return (true, Outcome::Ok);
        }
        if let Some((_, since @ None)) = &mut self.recovering {
            *since = Some(now);
        }
        (false, self.decide(now))
    }

    /// Called periodically while the game runs. Returns `(should_rest, outcome)`.
    fn poll(&mut self, now: Instant) -> (bool, Outcome) {
        if self.closed {
            return (false, Outcome::Ok);
        }
        // Check encoder failure / recovery timeout before resting so a crash is never masked.
        let outcome = self.decide(now);
        if outcome != Outcome::Ok {
            return (false, outcome);
        }
        if self.last_shot.is_some_and(|last| now.saturating_duration_since(last) > RESTS_AFTER) {
            self.last_shot = None;
            self.recovering = None;
            return (true, Outcome::Ok);
        }
        (false, Outcome::Ok)
    }

    fn close(&mut self) {
        self.closed = true;
        self.recovering = None;
        self.failed = None;
    }
}

#[cfg(target_os = "linux")]
pub use linux::serve;

#[cfg(target_os = "linux")]
mod linux {
use std::{
    fs::{self, File},
    io::{Read, Write},
    os::unix::{fs::PermissionsExt, process::ExitStatusExt},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, Command, Stdio},
    sync::{
        Arc, Condvar, Mutex,
        atomic::{AtomicBool, AtomicU32, Ordering},
    },
    time::{Duration, Instant, SystemTime},
};

use super::{
    NO_VIDEO, Outcome, PICTURE_RETRY_SAID, PICTURE_STOPPED, PICTURE_STOPPING_SAID, PictureState,
};
use super::super::{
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

struct LiveEncoder {
    id: u64,
    retired: Arc<AtomicBool>,
    encoder: Encoder,
}

/// The encoder at work, and the one about to take its place when the level changes: the old
/// one goes on until the new one has made a picture to start from.
struct Pictures {
    out: Arc<Out>,
    card: Option<String>,
    size: (u32, u32),
    encoders: Mutex<Vec<LiveEncoder>>,
    state: Arc<Mutex<PictureState>>,
}

impl Pictures {
    fn new(out: Arc<Out>, card: Option<String>, size: (u32, u32)) -> Self {
        let state = Arc::new(Mutex::new(PictureState::new(card.is_some(), Instant::now())));
        Self { out, card, size, encoders: Mutex::default(), state }
    }

    fn set_level(&self, level: usize) {
        let level = level.min(LEVELS.len() - 1);
        let active = self.state.lock().is_ok_and(|mut st| st.set_level(level));
        // Closed or resting: the next picture opens one, with this level.
        if active {
            self.open(None);
        }
    }

    fn retire_all(&self) {
        let dropped: Vec<LiveEncoder> = match self.encoders.lock() {
            Ok(mut encoders) => {
                for live in encoders.iter() {
                    live.retired.store(true, Ordering::SeqCst);
                }
                std::mem::take(&mut *encoders)
            }
            Err(_) => return,
        };
        drop(dropped);
    }

    fn close(&self) {
        if let Ok(mut st) = self.state.lock() {
            st.close();
        }
        self.retire_all();
    }

    fn open(&self, recovering_since: Option<Option<Instant>>) {
        let (mine, level, use_card) = {
            let Ok(mut st) = self.state.lock() else { return };
            if st.closed {
                return;
            }
            st.begin_open(recovering_since)
        };
        let (kbps, half) = LEVELS[level];
        let card = self.card.as_deref().filter(|_| use_card);
        let (out, state) = (self.out.clone(), self.state.clone());
        let retired = Arc::new(AtomicBool::new(false));
        let seen_retired = retired.clone();
        let mut config = Vec::new();
        let started = Encoder::start(card, self.size, kbps, half, move |made| match made {
            Some((Tag::Config(bytes), _)) => config = bytes,
            Some((Tag::Picture { key, bytes }, stamp)) => {
                let (send_config, send_picture) = match state.lock() {
                    Ok(mut st) => st.on_picture(mine, key),
                    Err(_) => return,
                };
                if send_config {
                    out.send(wire::CONFIG, 0, stamp, &config);
                }
                if send_picture {
                    out.send(wire::PICTURE, if key { wire::KEY } else { 0 }, stamp, &bytes);
                }
            }
            None => {
                if let Ok(mut st) = state.lock() {
                    st.on_exit(mine, seen_retired.load(Ordering::SeqCst));
                }
            }
        });
        match started {
            Ok(encoder) => {
                let keep = self.state.lock().is_ok_and(|st| !st.closed && st.last_shot.is_some());
                if keep && let Ok(mut encoders) = self.encoders.lock() {
                    encoders.push(LiveEncoder { id: mine, retired, encoder });
                } else {
                    retired.store(true, Ordering::SeqCst);
                    drop(encoder);
                }
            }
            Err(err) => {
                eprintln!("[castle-arcade] ffmpeg: {err}");
                if let Ok(mut st) = self.state.lock() {
                    st.on_exit(mine, false);
                }
            }
        }
    }

    fn apply(&self, outcome: Outcome, offered_at: Option<Instant>) -> Result<(), &'static str> {
        match outcome {
            Outcome::Ok => Ok(()),
            Outcome::Restart { say } => {
                self.retire_all();
                if say {
                    eprintln!("[castle-arcade] the picture encoder stopped; trying to restart it");
                    self.out.state("said", PICTURE_RETRY_SAID);
                    self.open(Some(offered_at));
                } else {
                    eprintln!("[castle-arcade] the graphics card made no video; the processor does it");
                    self.open(None);
                }
                Ok(())
            }
            Outcome::Stop(words) => Err(words),
        }
    }

    /// Checks encoder health and closes encoders when no picture has come for RESTS_AFTER.
    fn poll(&self) -> Result<(), &'static str> {
        let now = Instant::now();
        let (should_rest, outcome) = {
            let Ok(mut st) = self.state.lock() else { return Ok(()) };
            st.poll(now)
        };
        if should_rest {
            self.retire_all();
        }
        self.apply(outcome, None)
    }

    /// One picture of the desktop, to whoever encodes. Err: video cannot start or stopped.
    fn show(&self, shot: &super::super::wayland::Shot) -> Result<(), &'static str> {
        let now = Instant::now();
        let (rested, outcome) = {
            let Ok(mut st) = self.state.lock() else { return Err(NO_VIDEO) };
            st.on_shot(now)
        };
        if rested {
            self.open(None);
        }
        self.apply(outcome, Some(now))?;
        let stamp = self.out.now();
        let current = self.state.lock().map(|st| st.current).unwrap_or(0);
        let mut stale = Vec::new();
        {
            let Ok(mut encoders) = self.encoders.lock() else { return Err(NO_VIDEO) };
            let mut i = 0;
            while i < encoders.len() {
                if encoders[i].id < current {
                    let old = encoders.swap_remove(i);
                    old.retired.store(true, Ordering::SeqCst);
                    stale.push(old);
                } else {
                    i += 1;
                }
            }
            for live in encoders.iter() {
                live.encoder.offer(stamp, |to| nv12(shot.bytes, (shot.width, shot.height), shot.stride, shot.red_first, live.encoder.half, to));
            }
        }
        drop(stale);
        Ok(())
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
        if words == PICTURE_STOPPED {
            self.out.state("said", PICTURE_STOPPING_SAID);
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
        self.pictures.close();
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
        let mut stop_words: Option<&'static str> = None;
        let end = screen.watch(|shot| match watching.pictures.show(&shot) {
            Ok(()) => true,
            Err(words) => {
                stop_words = Some(words);
                false
            }
        });
        if let Err(err) = &end
            && !watching.ended.load(Ordering::SeqCst)
        {
            eprintln!("[castle-arcade] the desktop: {err}");
        }
        watching.end(stop_words.unwrap_or("The game's screen on the castle closed."));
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
            if let Err(words) = waiting.pictures.poll() {
                waiting.end(words);
            }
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
} // mod linux

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn gpu_failure_before_first_picture_falls_back_to_processor_then_stops() {
        let t0 = Instant::now();
        let mut state = PictureState::new(true, t0);
        let (first, _, use_card) = state.begin_open(None);
        assert!(use_card);

        state.on_exit(first, false);
        assert_eq!(state.on_shot(t0 + Duration::from_millis(16)), (false, Outcome::Restart { say: false }));

        let (second, _, use_card) = state.begin_open(None);
        assert!(!use_card, "falls back to the processor");
        state.on_exit(second, false);
        assert_eq!(state.on_shot(t0 + Duration::from_millis(32)), (false, Outcome::Stop(NO_VIDEO)));
    }

    #[test]
    fn encoder_exit_after_first_picture_restarts_once_then_ends_cleanly() {
        let t0 = Instant::now();
        let mut state = PictureState::new(true, t0);
        let (first, _, use_card) = state.begin_open(None);
        assert!(use_card);
        assert_eq!(state.on_picture(first, true), (true, true));
        assert_eq!(state.on_picture(first, false), (false, true));

        // Encoder dies mid-session after already producing pictures.
        state.on_exit(first, false);
        let t1 = t0 + Duration::from_secs(10);
        assert_eq!(state.on_shot(t1), (false, Outcome::Restart { say: true }));

        // Restart opens a fresh encoder on the processor and expects video to resume.
        let (second, _, use_card) = state.begin_open(Some(Some(t1)));
        assert!(!use_card);
        assert_eq!(state.on_picture(second, true), (true, true));
        assert_eq!(state.on_shot(t1 + RECOVER_WITHIN + Duration::from_secs(1)), (false, Outcome::Ok), "resumed video clears recovery deadline");

        // A second mid-session exit ends the game cleanly instead of looping forever.
        state.on_exit(second, false);
        let t2 = t1 + RECOVER_WITHIN + Duration::from_secs(2);
        assert_eq!(state.on_shot(t2), (false, Outcome::Stop(PICTURE_STOPPED)));
    }

    #[test]
    fn encoder_exit_mid_session_is_also_caught_by_poll_without_new_shots() {
        let t0 = Instant::now();
        let mut state = PictureState::new(false, t0);
        let (first, _, _) = state.begin_open(None);
        assert_eq!(state.on_picture(first, true), (true, true));

        state.on_exit(first, false);
        let t1 = t0 + Duration::from_millis(100);
        assert_eq!(state.poll(t1), (false, Outcome::Restart { say: true }));

        // Restarted encoder exits before producing a picture: ends immediately on poll.
        let (second, _, _) = state.begin_open(Some(None));
        state.on_exit(second, false);
        assert_eq!(state.poll(t1 + Duration::from_millis(100)), (false, Outcome::Stop(PICTURE_STOPPED)));
    }

    #[test]
    fn restarted_encoder_that_hangs_after_frames_are_offered_ends_the_game() {
        let t0 = Instant::now();
        let mut state = PictureState::new(false, t0);
        let (first, _, _) = state.begin_open(None);
        assert_eq!(state.on_picture(first, true), (true, true));

        state.on_exit(first, false);
        let t1 = t0 + Duration::from_secs(1);
        assert_eq!(state.poll(t1), (false, Outcome::Restart { say: true }));
        let (_second, _, _) = state.begin_open(Some(None));

        // While no frame has been offered yet, recovery has not started timing out.
        assert_eq!(state.poll(t1 + Duration::from_millis(500)), (false, Outcome::Ok));

        // Once frames are offered, if no picture comes back within RECOVER_WITHIN, stop cleanly.
        let t2 = t1 + Duration::from_millis(600);
        assert_eq!(state.on_shot(t2), (false, Outcome::Ok));
        assert_eq!(state.on_shot(t2 + RECOVER_WITHIN), (false, Outcome::Ok));
        assert_eq!(state.on_shot(t2 + RECOVER_WITHIN + Duration::from_millis(1)), (false, Outcome::Stop(PICTURE_STOPPED)));
    }

    #[test]
    fn resting_and_level_replacement_never_count_as_failures() {
        let t0 = Instant::now();
        let mut state = PictureState::new(true, t0);
        let (first, _, _) = state.begin_open(None);
        assert_eq!(state.on_picture(first, true), (true, true));

        // Level change: second encoder takes over, first is retired and exits.
        assert!(state.set_level(2));
        let (second, level, _) = state.begin_open(None);
        assert_eq!(level, 2);
        assert_eq!(state.on_picture(second, true), (true, true));
        state.on_exit(first, false); // even before retired flag, current > first ignores it
        assert_eq!(state.poll(t0 + Duration::from_millis(500)), (false, Outcome::Ok));

        // Resting after RESTS_AFTER (paused game): retires second encoder cleanly.
        let t_rest = t0 + RESTS_AFTER + Duration::from_millis(100);
        assert_eq!(state.poll(t_rest), (true, Outcome::Ok));
        state.on_exit(second, true);
        assert_eq!(state.poll(t_rest + Duration::from_secs(5)), (false, Outcome::Ok));

        // Waking from rest opens a fresh encoder; if it crashes, mid-session recovery kicks in.
        let t_wake = t_rest + Duration::from_secs(6);
        assert_eq!(state.on_shot(t_wake), (true, Outcome::Ok));
        let (third, _, _) = state.begin_open(None);
        state.on_exit(third, false);
        assert_eq!(state.on_shot(t_wake + Duration::from_millis(16)), (false, Outcome::Restart { say: true }));
    }
}

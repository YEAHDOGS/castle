//! Play on the castle: the game runs on the castle computer, and its picture and sound go to
//! whatever the player holds (a phone, a laptop, a browser), their buttons coming back.
//!
//! The game itself is run by a small job of its own (the stage, arcade_stream/stage.rs) that
//! systemd starts when this connects to its socket. This half decides who may play, says what
//! the stage is to run, and carries the rest the way the box's screen is carried (relay.rs):
//! one long answer the app keeps reading, and short posts back. So it works through everything
//! plain HTTP works through, castle.dogs.red included.
//!
//! What it keeps to:
//!   * One game at a time. It belongs to the device session that started it: only that one
//!     watches it and presses its buttons. Anyone else allowed here may only stop it.
//!   * What the app sends is the place of a game in the library, pad states of a fixed size,
//!     and one of four acts (wire.rs). No path, no name and no command of it goes further.
//!   * The buttons are not written in the activity record, as keys typed are not. That a game
//!     was started, saved or stopped is.
//!   * A game ends when it is stopped, when its device signs out, when nobody has watched it
//!     for a minute, and when nobody has played it for an hour.
//!   * Saves are the games drive's own (cores.rs says where), recorded like any other
//!     (saves.rs) before a game starts and when it has ended.

#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod cores;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod feeder;
mod pace;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod picture;
mod session;
#[cfg(target_os = "linux")]
mod sound;
#[cfg(any(target_os = "linux", test))]
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod stage;
#[cfg(target_os = "linux")]
mod wayland;
#[cfg_attr(not(target_os = "linux"), allow(dead_code))]
mod wire;

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::{Arc, Mutex},
    time::Duration,
};

use axum::{
    Extension, Json,
    body::{Body, Bytes},
    extract::{DefaultBodyLimit, Query, State},
    http::{HeaderName, HeaderValue, StatusCode, header},
    response::Response,
    routing::{get, post},
};
use serde::{Deserialize, Serialize};

use self::{
    cores::{Kept, PS2},
    session::{Session, Started},
    wire::Act,
};
use crate::arcade::{Arcade, ArcadeResult};
use crate::saves::{self, Found};
use crate::{ApiError, ApiResult, AppState, Caller, Shared, Who};

/// Where the stage listens (os/tools/castle/box/arcade/castle-arcade.socket), unless
/// CASTLE_ARCADE_SOCKET says otherwise.
const DEFAULT_SOCKET: &str = "/run/castle/arcade.sock";
/// The posts that carry the buttons: not recorded (main.rs), folded in the access log.
pub const INPUT: &str = "/arcade/stream/in";
/// The picture a game starts with (wire::LEVELS): near, and from away.
const LEVEL_NEAR: usize = 1;
const LEVEL_AWAY: usize = 2;
/// How long the next game waits for the last one to write its save and go.
const LEAVES_WITHIN: Duration = Duration::from_secs(20);

/// The programs the stage needs, and what to call them when they are not there.
const PROGRAMS: [(&str, &str); 3] = [("retroarch", "RetroArch"), ("labwc", "labwc"), ("ffmpeg", "ffmpeg")];
const PROGRAM_DIRS: [&str; 2] = ["/usr/bin", "/usr/local/bin"];

pub struct Stream {
    socket: PathBuf,
    cores: Vec<PathBuf>,
    /// Held while a game is being started, so two presses do not start two.
    starting: tokio::sync::Mutex<()>,
    now: Mutex<Option<Arc<Session>>>,
}

/// The job that runs a game, as `castled arcade` (see stage.rs).
pub fn stage() -> i32 {
    #[cfg(target_os = "linux")]
    return stage::serve();
    #[cfg(not(target_os = "linux"))]
    {
        eprintln!("[castle-arcade] games are played on a Linux castle computer only");
        1
    }
}

/// What the stage is asked to run (stage::Order reads it). Paths are under the games folder.
#[derive(Serialize, Debug, PartialEq)]
struct Order {
    system: String,
    game: String,
    saves: String,
    states: String,
    firmware: Option<String>,
    bios: Option<String>,
    cards: Option<String>,
    level: usize,
}

const BIOS_DIRS: [&str; 5] = ["Apps/PCSX2/bios", "Consoles/PCSX2/bios", "Apps/Bios", "Consoles/Bios", "Bios"];
const CARD_DIRS: [&str; 2] = ["Apps/PCSX2/memcards", "Consoles/PCSX2/memcards"];
/// No PlayStation 2 BIOS is smaller.
const BIOS_BYTES: u64 = 1024 * 1024;
const NO_BIOS: &str = "PlayStation 2 games need the console's own BIOS file in Apps/PCSX2/bios on the games drive.";

/// A graphics card that failed to wake or to sleep answers nobody until the computer is
/// restarted (stage.rs, RESTS_AFTER). `drm`: /sys/class/drm.
fn card_is_stuck(drm: &Path) -> bool {
    let cards = std::fs::read_dir(drm).into_iter().flatten().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("renderD"));
    let states: Vec<_> = cards.filter_map(|card| std::fs::read_to_string(card.path().join("device/power/runtime_status")).ok()).collect();
    !states.is_empty() && states.iter().all(|state| state.trim() == "error")
}

fn on_the_drive(arcade: &Arcade, dir: &Path) -> Option<String> {
    let parts: Vec<_> = dir.strip_prefix(arcade.root()).ok()?.components().map(|c| c.as_os_str().to_string_lossy()).collect();
    (!parts.is_empty()).then(|| parts.join("/"))
}

/// The folder on the games drive that holds a PlayStation 2 BIOS.
fn ps2_bios(arcade: &Arcade) -> Option<String> {
    let own = on_the_drive(arcade, &arcade.retroarch().join("system/pcsx2/bios"));
    let holds = |dir: &String| std::fs::read_dir(arcade.root().join(dir)).is_ok_and(|files| files.flatten().any(|f| f.metadata().is_ok_and(|m| m.is_file() && m.len() >= BIOS_BYTES)));
    BIOS_DIRS.iter().map(|dir| dir.to_string()).chain(own).find(holds)
}

/// Where the memory cards are that PCSX2 plays with: the folder of the one written last.
fn ps2_cards(arcade: &Arcade, found: &[Found]) -> String {
    let newest = found.iter().filter(|f| f.core == saves::PCSX2 && f.name.to_ascii_lowercase().ends_with(".ps2")).max_by_key(|f| f.modified);
    newest
        .and_then(|card| card.id.rsplit_once('/').map(|(dir, _)| dir.to_string()))
        .or_else(|| CARD_DIRS.iter().find(|dir| arcade.root().join(dir).is_dir()).map(|dir| dir.to_string()))
        .unwrap_or_else(|| "Saves/PCSX2/memcards".into())
}

impl Stream {
    pub fn open() -> Self {
        Self { socket: std::env::var_os("CASTLE_ARCADE_SOCKET").map(PathBuf::from).unwrap_or_else(|| DEFAULT_SOCKET.into()), cores: cores::core_dirs(), starting: Default::default(), now: Mutex::default() }
    }

    /// Why no game at all can be played on this castle, in words for the app; "" when some can.
    fn not_ready(&self) -> String {
        if !cfg!(target_os = "linux") {
            return "Games are played on a castle that runs Linux. This one does not.".into();
        }
        let missing: Vec<_> = PROGRAMS.iter().filter(|(file, _)| !PROGRAM_DIRS.iter().any(|dir| Path::new(dir).join(file).is_file())).map(|(_, name)| *name).collect();
        if !missing.is_empty() {
            return format!("The castle computer still needs {} to play games itself.", missing.join(" and "));
        }
        if !self.socket.exists() {
            return "Playing on the castle is not set up on the castle computer yet (castle-arcade-install).".into();
        }
        if card_is_stuck(Path::new("/sys/class/drm")) {
            return "The castle computer's graphics card has stopped answering. Restart the castle computer to play on it.".into();
        }
        String::new()
    }

    /// What keeps one system's games from being played here; "" for nothing.
    fn lacks(&self, system: &cores::Playing, arcade: &Arcade) -> String {
        match system.core(&self.cores) {
            None => system.missing(),
            Some((core, _)) if core.file == "pcsx2" && ps2_bios(arcade).is_none() => NO_BIOS.into(),
            Some(_) => String::new(),
        }
    }

    /// What the stage is to run for one disc of a game, and the game's title.
    fn order(&self, arcade: &Arcade, system: &str, game: usize, disc: usize, level: usize) -> ArcadeResult<(Order, String)> {
        let (title, label, rom, _) = arcade.files_of(system, game, disc)?;
        let playing = cores::playing(system).ok_or("The castle cannot play games of this system yet.")?;
        let lacks = self.lacks(playing, arcade);
        if !lacks.is_empty() {
            return Err(lacks);
        }
        let (core, _) = playing.core(&self.cores).ok_or_else(|| playing.missing())?;
        let file = on_the_drive(arcade, &rom).filter(|file| cores::under(arcade.root(), file).is_some()).ok_or("The castle cannot open a file with that name.")?;
        let found = saves::discover(arcade.root());
        let kept: Vec<_> = found
            .iter()
            .filter(|f| f.core != saves::PCSX2)
            .map(|f| Kept { id: &f.id, core: &f.core, state: f.kind == "state", stem: &f.stem, modified: f.modified })
            .collect();
        // RetroArch's own folder when saves.rs reads it there, else the drive's Saves.
        let retroarch = on_the_drive(arcade, &arcade.retroarch());
        let home = retroarch.clone().filter(|dir| saves::SAVE_ROOTS.contains(&format!("{dir}/saves").as_str())).unwrap_or_else(|| "Saves/RetroArch".into());
        let stem = rom.file_stem().map(|s| s.to_string_lossy().into_owned()).unwrap_or_default();
        let (saves, states) = cores::save_folders(core, &stem, &kept, &home);
        let (bios, cards) = if system == PS2 && core.file == "pcsx2" { (ps2_bios(arcade), Some(ps2_cards(arcade, &found))) } else { (None, None) };
        // Made here: the stage sees only folders that are there when it starts.
        for dir in [Some(&saves), Some(&states), cards.as_ref()].into_iter().flatten() {
            std::fs::create_dir_all(arcade.root().join(dir)).map_err(|_| "The castle cannot write saves to the games drive.")?;
        }
        let firmware = retroarch.map(|dir| format!("{dir}/system")).filter(|dir| arcade.root().join(dir).is_dir());
        let title = if label.is_empty() { title } else { format!("{title} ({label})") };
        Ok((Order { system: system.into(), game: file, saves, states, firmware, bios, cards, level }, title))
    }

    fn now(&self) -> Option<Arc<Session>> {
        self.now.lock().ok()?.clone().filter(|session| !session.over())
    }

    /// The game with this id, while it is on.
    fn playing(&self, id: &str) -> ApiResult<Arc<Session>> {
        self.now().filter(|session| session.started.id == id).ok_or_else(|| ApiError::conflict("That game is over."))
    }

    /// Ends the game a device session started (it signed out or was ended).
    pub fn close_owner(&self, session: &str) {
        if let Some(now) = self.now().filter(|now| now.started.session == session) {
            now.stop();
        }
    }
}

#[cfg(unix)]
async fn connect(socket: &Path) -> Result<(tokio::net::unix::OwnedReadHalf, tokio::net::unix::OwnedWriteHalf), String> {
    let stream = tokio::time::timeout(Duration::from_secs(10), tokio::net::UnixStream::connect(socket)).await;
    stream.ok().and_then(|stream| stream.ok()).map(|stream| stream.into_split()).ok_or_else(|| "The castle computer's game job did not answer.".into())
}

#[cfg(not(unix))]
async fn connect(_socket: &Path) -> Result<(tokio::io::Empty, tokio::io::Sink), String> {
    Err("Games are played on a castle that runs Linux.".into())
}

// ---- the calls ----
//
// Granted as the rest of the Arcade is (grants.rs): an admin's.

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Playing {
    /// Only for the device that started it.
    id: Option<String>,
    /// Other devices can name this run when stopping it.
    stop_id: String,
    system: String,
    game: usize,
    disc: usize,
    title: String,
    minutes: u64,
    mine: bool,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
struct Overview {
    /// Why nothing can be played here; "" when something can.
    reason: String,
    /// For each system a castle can play: what it still needs, "" for nothing.
    systems: BTreeMap<&'static str, String>,
    playing: Option<Playing>,
}

fn library(st: &AppState) -> ApiResult<Arc<Arcade>> {
    st.arcade.read().ok().and_then(|slot| slot.clone()).ok_or_else(|| ApiError(StatusCode::NOT_FOUND, "this box was not started with --arcade".into()))
}

fn shown(session: &Session, caller: &Caller) -> Playing {
    let mine = session.started.session == caller.session();
    let Started { id, system, game, disc, title, .. } = session.started.clone();
    Playing { stop_id: saves::fingerprint(id.as_bytes()), id: mine.then_some(id), system, game, disc, title, minutes: session.minutes(), mine }
}

async fn overview(State(st): State<Shared>, Extension(caller): Extension<Caller>) -> ApiResult<Json<Overview>> {
    let arcade = library(&st)?;
    let playing = st.stream.now().filter(|now| !now.stopping()).map(|now| shown(&now, &caller));
    let looked = tokio::task::spawn_blocking(move || {
        let reason = st.stream.not_ready();
        // None at all on a castle that never will: its app then says nothing of this.
        let able = cores::SYSTEMS.iter().filter(|_| cfg!(target_os = "linux"));
        let systems = able.map(|system| (system.system, st.stream.lacks(system, &arcade))).collect();
        (reason, systems)
    });
    let (reason, systems) = looked.await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    Ok(Json(Overview { reason, systems, playing }))
}

#[derive(Deserialize)]
struct StartBody {
    system: String,
    game: usize,
    #[serde(default)]
    disc: usize,
    /// The app reaches the castle from outside its home: the picture starts smaller.
    #[serde(default)]
    away: bool,
}

async fn start(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<StartBody>) -> ApiResult<Json<Playing>> {
    let arcade = library(&st)?;
    let _one = st.stream.starting.lock().await;
    if let Some(now) = st.stream.now() {
        if !now.stopping() {
            return Err(ApiError(StatusCode::CONFLICT, format!("The castle is already playing {}. Stop that first.", now.started.title)));
        }
        if tokio::time::timeout(LEAVES_WITHIN, now.gone()).await.is_err() {
            return Err(ApiError::conflict("The last game is still closing. Try again in a moment."));
        }
    }
    let not_ready = st.stream.not_ready();
    if !not_ready.is_empty() {
        return Err(ApiError(StatusCode::CONFLICT, not_ready));
    }
    let level = if b.away { LEVEL_AWAY } else { LEVEL_NEAR };
    let (preparing, games) = (st.clone(), arcade.clone());
    let (system, game, disc) = (b.system.clone(), b.game, b.disc);
    let prepared = tokio::task::spawn_blocking(move || {
        let (order, title) = preparing.stream.order(&games, &system, game, disc, level)?;
        let mut folders = vec![order.saves.as_str(), order.states.as_str()];
        folders.extend(order.cards.as_deref());
        let held = preparing.saves.hold(&folders)?;
        preparing.saves.record_game(games.root())?;
        Ok::<_, String>((order, title, held))
    });
    let (order, title, held) = prepared.await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?.map_err(|msg| ApiError(StatusCode::CONFLICT, msg))?;
    let order = serde_json::to_vec(&order).map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?;
    let (from, to) = connect(&st.stream.socket).await.map_err(|msg| ApiError(StatusCode::CONFLICT, msg))?;
    let started = Started { id: crate::random_hex(24), session: caller.session().to_string(), person: who.person, system: b.system, game: b.game, disc: b.disc, title };
    let ended = st.clone();
    let session = Session::begin(started, order, level, from, to, move || {
        let _held = held;
        if let Err(why) = ended.saves.record_game(arcade.root()) {
            eprintln!("[castled] the saves of a game played here were not recorded: {why}");
        }
    });
    let answer = shown(&session, &caller);
    *st.stream.now.lock().map_err(|_| ApiError::conflict("busy"))? = Some(session);
    Ok(Json(answer))
}

#[derive(Deserialize)]
struct IdQuery {
    id: String,
}

/// The picture and the sound, as one long answer the app keeps reading.
async fn out(State(st): State<Shared>, Extension(caller): Extension<Caller>, Query(q): Query<IdQuery>) -> ApiResult<Response> {
    let watching = st.stream.playing(&q.id)?.watch(caller.session()).map_err(ApiError::conflict)?;
    let frames = futures_util::stream::unfold(watching, |mut watching| async move { watching.next().await.map(|bytes| (Ok::<_, std::convert::Infallible>(bytes), watching)) });
    let mut res = Response::new(Body::from_stream(frames));
    res.headers_mut().insert(header::CONTENT_TYPE, HeaderValue::from_static("application/octet-stream"));
    res.headers_mut().insert(HeaderName::from_static("x-accel-buffering"), HeaderValue::from_static("no"));
    Ok(res)
}

/// What the player holds. Never recorded (see checked_call).
async fn input(State(st): State<Shared>, Extension(caller): Extension<Caller>, Query(q): Query<IdQuery>, body: Bytes) -> ApiResult<StatusCode> {
    st.stream.playing(&q.id)?.input(caller.session(), &body).map_err(ApiError::conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

#[derive(Deserialize)]
struct ActBody {
    id: String,
    act: String,
}

async fn act(State(st): State<Shared>, Extension(caller): Extension<Caller>, Json(b): Json<ActBody>) -> ApiResult<StatusCode> {
    let act = Act::named(&b.act).ok_or_else(|| ApiError(StatusCode::BAD_REQUEST, "unknown act".into()))?;
    st.stream.playing(&b.id)?.act(caller.session(), act).map_err(ApiError::conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

/// Stops just the run the player saw, even if another run of the same game has started.
async fn stop(State(st): State<Shared>, Extension(caller): Extension<Caller>, Extension(who): Extension<Who>, Json(b): Json<IdQuery>) -> ApiResult<StatusCode> {
    let now = st.stream.now().ok_or_else(|| ApiError::conflict("That game is over."))?;
    if now.started.session != caller.session() && now.started.person != who.person && !who.admin {
        return Err(ApiError(StatusCode::FORBIDDEN, "Someone else is playing that.".into()));
    }
    now.stop_if(&b.id).map_err(ApiError::conflict)?;
    Ok(StatusCode::NO_CONTENT)
}

pub fn routes() -> crate::Calls {
    crate::Calls::new()
        .route("/arcade/stream", get(overview))
        .route("/arcade/stream/start", post(start))
        .route("/arcade/stream/out", get(out))
        .route(INPUT, post(input).layer(DefaultBodyLimit::max(wire::MAX_POST)))
        .route("/arcade/stream/do", post(act))
        .route("/arcade/stream/stop", post(stop))
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Drive {
        dir: PathBuf,
        stream: Stream,
        arcade: Arcade,
    }

    impl Drop for Drive {
        fn drop(&mut self) {
            let _ = std::fs::remove_dir_all(&self.dir);
        }
    }

    impl Drive {
        /// A games drive with these files, and a castle with these cores.
        fn with(files: &[&str], cores: &[&str]) -> Self {
            let dir = std::env::temp_dir().join(format!("castled-stream-{}", crate::random_hex(6)));
            for file in files.iter().map(|f| format!("games/{f}")).chain(cores.iter().map(|c| format!("cores/{c}_libretro.so"))) {
                let path = dir.join(file);
                std::fs::create_dir_all(path.parent().unwrap()).unwrap();
                std::fs::write(&path, if path.extension().is_some_and(|e| e == "bin") { vec![0; BIOS_BYTES as usize] } else { vec![1] }).unwrap();
            }
            let stream = Stream { socket: dir.join("none.sock"), cores: vec![dir.join("cores")], starting: Default::default(), now: Mutex::default() };
            let arcade = Arcade::new(dir.join("games"), true);
            Self { dir, stream, arcade }
        }
    }

    #[test]
    fn a_card_that_stopped_answering_is_seen() {
        let dir = std::env::temp_dir().join(format!("castled-cards-{}", crate::random_hex(6)));
        assert!(!card_is_stuck(&dir), "no card at all is slow, not stuck");
        let set = |card: &str, state: &str| {
            std::fs::create_dir_all(dir.join(card).join("device/power")).unwrap();
            std::fs::write(dir.join(card).join("device/power/runtime_status"), state).unwrap();
        };
        set("card0", "error\n");
        set("renderD128", "suspended\n");
        assert!(!card_is_stuck(&dir), "asleep is well");
        set("renderD128", "error\n");
        assert!(card_is_stuck(&dir));
        set("renderD129", "active\n");
        assert!(!card_is_stuck(&dir), "the other card draws");
        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn a_game_goes_on_from_the_drives_own_save() {
        let drive = Drive::with(&["Roms/Nintendo/Nintendo 64/Star Garden (USA).z64", "Apps/RetroArch/system/x", "Saves/RetroArch/Mupen64Plus-Next/Star Garden (USA).srm"], &["mupen64plus_next"]);
        let (order, title) = drive.stream.order(&drive.arcade, "Nintendo - Nintendo 64", 0, 0, 1).unwrap();
        assert!(title.starts_with("Star Garden"));
        assert_eq!(order.game, "Roms/Nintendo/Nintendo 64/Star Garden (USA).z64");
        assert_eq!(order.saves, "Saves/RetroArch/Mupen64Plus-Next");
        assert_eq!(order.states, "Apps/RetroArch/states/Mupen64Plus-Next", "RetroArch's own folder, with no saved state yet");
        assert_eq!(order.firmware.as_deref(), Some("Apps/RetroArch/system"));
        assert!(drive.dir.join("games").join(&order.states).is_dir(), "there before the stage looks for it");
    }

    #[test]
    fn a_playstation_2_game_uses_pcsx2s_own_cards() {
        const GAME: &str = "Roms/Sony/PlayStation 2/River Run (USA).iso";
        let drive = Drive::with(&[GAME, "Apps/PCSX2/memcards/Mcd001.ps2"], &["pcsx2"]);
        assert_eq!(drive.stream.order(&drive.arcade, PS2, 0, 0, 1).unwrap_err(), NO_BIOS);
        let drive = Drive::with(&[GAME, "Apps/PCSX2/memcards/Mcd001.ps2", "Apps/PCSX2/bios/console.bin"], &["pcsx2"]);
        let (order, _) = drive.stream.order(&drive.arcade, PS2, 0, 0, 1).unwrap();
        assert_eq!((order.bios.as_deref(), order.cards.as_deref()), (Some("Apps/PCSX2/bios"), Some("Apps/PCSX2/memcards")));
        assert!(order.saves.ends_with("/LRPS2") && !order.saves.contains("PCSX2/"), "{}", order.saves);
    }

    #[test]
    fn what_is_missing_is_said_not_failed_on() {
        let drive = Drive::with(&["Roms/Sony/PlayStation 2/River Run (USA).iso", "Roms/Sony/PlayStation 3/Other.iso"], &[]);
        let words = drive.stream.order(&drive.arcade, PS2, 0, 0, 1).unwrap_err();
        assert!(words.contains("pcsx2_libretro.so in /opt/castle/arcade/cores"), "{words}");
        assert!(drive.stream.order(&drive.arcade, "Sony - PlayStation 3", 0, 0, 1).unwrap_err().contains("cannot play"));
        assert!(drive.stream.order(&drive.arcade, "../../etc", 0, 0, 1).is_err());
        assert!(!drive.stream.not_ready().is_empty());
    }
}

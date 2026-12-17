//! Convert, from a file's menu in Storage: the castle's half. The app turns a picture, a short
//! sound or a document into another format by itself (app/src/lib/convert); what it cannot or
//! should not do (video, long sound, formats no browser writes) is done here, with ffmpeg, as
//! a job (jobs.rs) that is followed and stopped like a copy.
//!
//! - `look` says what can be done with one file: which formats ffmpeg on this box can make of
//!   it, whether something new may go beside it, and whether it may be replaced.
//! - `start` converts it here.
//! - `replace` puts the original in the bin after the app uploaded its own new file beside it.
//!
//! Nothing is ever written over, and an original is never deleted. The new file is made under
//! a hidden name in the same folder, read back and checked, and only then given its name (a
//! taken one becomes "name (2)"). Only after that does a replaced original go to Castle's
//! Trash, or for a file elsewhere on the computer to the system's bin. Whatever goes wrong
//! before that leaves the original where it was.

use std::collections::{HashMap, HashSet};
use std::ffi::OsString;
use std::process::{Command, Stdio};
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant};

use super::*;

#[cfg(test)]
mod tests;

/// How often a conversion looks whether it was asked to stop, and says how far it is.
const POLL: Duration = Duration::from_millis(150);
/// How long ffmpeg has to end by itself when it is stopped.
const QUIT_WITHIN: Duration = Duration::from_secs(5);
/// Wall-clock timeout and stdout byte cap for `ffprobe` and capability checks.
const PROBE_TIMEOUT: Duration = Duration::from_secs(15);
const MAX_PROBE_BYTES: usize = 2 * 1024 * 1024;
/// Kill a stalled conversion if neither output time nor output size advances for this long.
const STALL_TIMEOUT: Duration = Duration::from_secs(5 * 60);
/// A moving picture (GIF) made of a video longer than this is enormous: not offered.
const GIF_MAX_MS: u64 = 60_000;
/// A replacement may run this much shorter than the original, and no more: the larger of two
/// seconds and one part in thirty.
const SHORTER_MS: u64 = 2_000;
const SHORTER_PART: u64 = 30;
const WHY_CHARS: usize = 4_000;

/// Everything but a full video conversion takes its turn here, so a song does not wait behind
/// a film (which takes its turn with the other video conversions, jobs.rs).
static QUICK: Mutex<()> = Mutex::new(());

const PICTURES: [&str; 10] = ["jpg", "jpeg", "jfif", "png", "webp", "bmp", "tif", "tiff", "gif", "avif"];
const SOUNDS: [&str; 19] = ["mp3", "wav", "m4a", "m4b", "aac", "flac", "ogg", "oga", "opus", "wma", "amr", "awb", "3ga", "aif", "aiff", "weba", "mka", "ac3", "caf"];
const VIDEOS: [&str; 19] = ["mp4", "m4v", "mov", "mkv", "avi", "wmv", "asf", "flv", "mpg", "mpeg", "ts", "m2ts", "mts", "webm", "vob", "divx", "3gp", "3g2", "ogv"];

/// The only kinds of file ffmpeg may read as. Left out on purpose are the ones that name other
/// files (playlists: hls, concat, dash): a file of one person's must not pull in another's.
const READS: &str = "mov,mp4,m4a,3gp,3g2,mj2,matroska,webm,avi,asf,flv,live_flv,mpeg,mpegts,mpegvideo,h264,hevc,m4v,ogg,mp3,aac,ac3,eac3,dts,wav,w64,caf,flac,aiff,amr,amrnb,amrwb,gif,png_pipe,jpeg_pipe,webp_pipe,bmp_pipe,tiff_pipe";

#[derive(Deserialize)]
pub struct Target {
    /// A vault, storage root or tile id, or (with `host`) a path on the computer.
    #[serde(default)]
    id: String,
    #[serde(default)]
    host: String,
}

#[derive(Deserialize)]
pub struct StartBody {
    #[serde(flatten)]
    target: Target,
    /// The ending of the new file: "mp3", "mp4", ...
    to: String,
    /// How many lines a video is made at (its shorter side); none keeps its own size.
    #[serde(default)]
    lines: Option<u32>,
    #[serde(default)]
    replace: bool,
    /// The original's date as the app was told it: a file changed since is left alone.
    #[serde(default)]
    modified: Option<u64>,
}

#[derive(Deserialize)]
pub struct ReplaceBody {
    #[serde(flatten)]
    target: Target,
    /// The new file's name, in the same folder, and its size as the app sent it.
    made: String,
    size: u64,
    #[serde(default)]
    modified: Option<u64>,
}

/// One file on the disk, and what the asker may do with it.
struct Spot {
    path: PathBuf,
    dir: PathBuf,
    /// The id Castle's Trash knows it by; none for a file it cannot hold.
    vault_id: Option<String>,
    host: bool,
    sealed: bool,
    add: bool,
    change: bool,
}

impl Spot {
    fn name(&self) -> String {
        self.path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_default()
    }

    fn bin(&self) -> &'static str {
        if self.host { "the bin" } else { "Trash" }
    }
}

fn find(st: &AppState, who: &Who, target: &Target) -> ApiResult<Spot> {
    let as_mode = |mode| Who { mode, ..who.clone() };
    if !target.host.is_empty() {
        if !who.master {
            return Err(ApiError(StatusCode::FORBIDDEN, MASTER_OFF.into()));
        }
        let host = st.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, HOST_OFF.into()))?;
        let path = host.readable_file(&host::parse(&target.host)?)?;
        let dir = path.parent().ok_or_else(ApiError::not_found)?.to_path_buf();
        let add = host.folder_for_new(&dir, "a.b").is_ok();
        // A link is not the file: what it leads to would stay, and the link would go.
        let change = st.rules.may_change(&path).is_ok() && !storage_link(&std::fs::symlink_metadata(&path)?);
        return Ok(Spot { path, dir, vault_id: None, host: true, sealed: false, add, change });
    }
    let id = target.id.as_str();
    if id.is_empty() {
        return Err(ApiError::bad("invalid path"));
    }
    let reading = as_mode(grants::Mode::Read);
    let adding = as_mode(grants::Mode::Add);
    let changing = as_mode(grants::Mode::Change);
    let core = id.starts_with(core_folders::PREFIX);
    let (path, key) = core_folders::readable(st, &reading, id)?;
    if !std::fs::symlink_metadata(&path)?.is_file() {
        return Err(ApiError::not_found());
    }
    let dir = path.parent().ok_or_else(ApiError::not_found)?.to_path_buf();
    let vault_id = if core { id_of_path(st, &path) } else { Some(id.to_string()) };
    let parent = parent_of(id);
    let goes_in = if core {
        core_folders::locate(st, &adding, parent).is_ok()
    } else {
        closed_parent(st, &adding, parent).is_ok() && resolve_for(st, &adding, parent).is_ok()
    };
    let add = goes_in && st.rules.may_add(&dir).is_ok();
    let change = st.rules.may_change(&path).is_ok() && vault_id.as_deref().is_some_and(|v| !stays_put(st, v) && resolve_for(st, &changing, v).is_ok_and(|p| p == path));
    let sealed = key.is_some() || vault_id.as_deref().is_some_and(|v| in_sealed_space(who, v));
    Ok(Spot { path, dir, vault_id, host: false, sealed, add, change })
}

// ---------------------------------------------------------------------------------------
// What a file is, as ffprobe reads it
// ---------------------------------------------------------------------------------------

#[derive(Clone, Copy, PartialEq, Eq, Debug)]
enum Kind {
    Picture,
    Sound,
    Video,
}

#[derive(Deserialize, Default, Clone, Debug)]
#[serde(default)]
struct Stream {
    index: u32,
    codec_type: String,
    codec_name: String,
    width: u32,
    height: u32,
    pix_fmt: String,
    sample_fmt: String,
    color_transfer: String,
    bits_per_raw_sample: String,
    bits_per_sample: u32,
    disposition: HashMap<String, i32>,
}

impl Stream {
    /// A cover kept in a song, not a moving picture.
    fn is_cover(&self) -> bool {
        self.codec_type == "video" && self.disposition.get("attached_pic") == Some(&1)
    }
}

#[derive(Default, Clone, Debug)]
struct Probe {
    streams: Vec<Stream>,
    duration_ms: u64,
}

impl Probe {
    fn video(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.codec_type == "video" && !s.is_cover())
    }

    fn sound(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.codec_type == "audio")
    }

    fn cover(&self) -> Option<&Stream> {
        self.streams.iter().find(|s| s.is_cover() && ["mjpeg", "png"].contains(&s.codec_name.as_str()))
    }

    fn subtitles(&self) -> impl Iterator<Item = &Stream> {
        self.streams.iter().filter(|s| s.codec_type == "subtitle")
    }

    /// The shorter side: what people call 720p, whichever way a phone was held.
    fn lines(&self) -> u32 {
        self.video().map_or(0, |v| v.width.min(v.height))
    }
}

/// Subtitles that are words (and can be kept in another container), not drawn pictures.
fn is_text_subtitle(codec: &str) -> bool {
    ["subrip", "srt", "ass", "ssa", "mov_text", "webvtt", "text"].contains(&codec)
}

fn ending(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

/// How ffmpeg is told to read `source`. A still picture is read as that one file: its name is
/// never taken for a pattern ("%03d") that names others.
fn reading(source: &Path) -> Vec<OsString> {
    let ext = ending(source);
    let still = PICTURES.contains(&ext.as_str()) && ext != "gif" && ext != "avif";
    if still { os(&["-f", "image2", "-pattern_type", "none", "-protocol_whitelist", "file"]) } else { any_kind() }
}

fn any_kind() -> Vec<OsString> {
    os(&["-format_whitelist", READS, "-protocol_whitelist", "file"])
}

fn os(list: &[&str]) -> Vec<OsString> {
    list.iter().map(Into::into).collect()
}

fn tool(program: &Path) -> Command {
    let mut cmd = service_paths::command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        const CREATE_NO_WINDOW: u32 = 0x0800_0000;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null());
    cmd
}

/// Runs `cmd` and captures up to `max_bytes` of stdout within `timeout`, discarding stderr.
/// Kills the process and returns `None` if it times out, exceeds `max_bytes`, or exits non-zero.
fn run_capture(cmd: &mut Command, timeout: Duration, max_bytes: usize) -> Option<Vec<u8>> {
    use std::io::Read;
    let mut child = cmd.stdout(Stdio::piped()).stderr(Stdio::null()).spawn().ok()?;
    let stdout = child.stdout.take()?;
    let overflowed = Arc::new(AtomicBool::new(false));
    let over = overflowed.clone();
    let reader = std::thread::spawn(move || {
        let mut out = Vec::new();
        let mut buf = [0u8; 8192];
        let mut reader = stdout;
        loop {
            match reader.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => {
                    if out.len().saturating_add(n) > max_bytes {
                        over.store(true, Ordering::Relaxed);
                        break;
                    }
                    out.extend_from_slice(&buf[..n]);
                }
                Err(_) => break,
            }
        }
        out
    });
    let started = Instant::now();
    let status = loop {
        if overflowed.load(Ordering::Relaxed) || started.elapsed() >= timeout {
            end_child(&mut child, false);
            break None;
        }
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) => std::thread::sleep(Duration::from_millis(20)),
            Err(_) => {
                end_child(&mut child, false);
                break None;
            }
        }
    };
    let status = match status {
        Some(s) if s.success() && !overflowed.load(Ordering::Relaxed) => s,
        _ => return None,
    };
    let out = reader.join().ok()?;
    if overflowed.load(Ordering::Relaxed) {
        return None;
    }
    let _ = status;
    Some(out)
}

fn probe(ffprobe: &Path, file: &Path, how: Vec<OsString>) -> Option<Probe> {
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Format {
        duration: String,
    }
    #[derive(Deserialize, Default)]
    #[serde(default)]
    struct Said {
        streams: Vec<Stream>,
        format: Format,
    }
    let mut cmd = tool(ffprobe);
    cmd.args(["-v", "error", "-show_streams", "-show_format", "-of", "json"]).args(how).arg(file);
    let out = run_capture(&mut cmd, PROBE_TIMEOUT, MAX_PROBE_BYTES)?;
    let said: Said = serde_json::from_slice(&out).ok()?;
    let duration_ms = said.format.duration.parse::<f64>().map_or(0, |s| (s * 1000.0) as u64);
    (!said.streams.is_empty()).then_some(Probe { streams: said.streams, duration_ms })
}

/// What this box's ffmpeg can write: its encoders and file formats, asked once.
fn abilities(ffmpeg: &Path) -> Arc<HashSet<String>> {
    static KNOWN: OnceLock<Mutex<HashMap<PathBuf, Arc<HashSet<String>>>>> = OnceLock::new();
    let known = KNOWN.get_or_init(Mutex::default);
    if let Some(found) = known.lock().unwrap_or_else(|e| e.into_inner()).get(ffmpeg) {
        return found.clone();
    }
    let mut found = HashSet::new();
    for (ask, kind) in [("-encoders", ""), ("-muxers", "muxer:")] {
        let mut cmd = tool(ffmpeg);
        cmd.args(["-hide_banner", ask]);
        let Some(out) = run_capture(&mut cmd, PROBE_TIMEOUT, MAX_PROBE_BYTES) else { continue };
        // " V....D libx264   H.264 ...": the flags, then the name.
        for line in String::from_utf8_lossy(&out).lines() {
            if let Some(names) = line.split_whitespace().nth(1) {
                found.extend(names.split(',').map(|n| format!("{kind}{n}")));
            }
        }
    }
    let found = Arc::new(found);
    if !found.is_empty() {
        known.lock().unwrap_or_else(|e| e.into_inner()).insert(ffmpeg.to_path_buf(), found.clone());
    }
    found
}

fn kind_of(source: &Path, probe: &Probe) -> Option<Kind> {
    let ext = ending(source);
    if PICTURES.contains(&ext.as_str()) {
        return probe.video().map(|_| Kind::Picture);
    }
    if !SOUNDS.contains(&ext.as_str()) && !VIDEOS.contains(&ext.as_str()) {
        return None;
    }
    // What is inside decides, not the name: a call recording is often an .mp4 or .3gp.
    if probe.video().is_some() { Some(Kind::Video) } else { probe.sound().map(|_| Kind::Sound) }
}

/// The encoders each format needs (all of them), and the name ffmpeg writes it by.
fn needs(to: &str) -> Option<(&'static [&'static str], &'static str)> {
    Some(match to {
        "mp4" => (&["libx264", "aac"], "mp4"),
        "mov" => (&["libx264", "aac"], "mov"),
        "mkv" => (&["libx264", "aac"], "matroska"),
        "webm" => (&["libvpx-vp9", "libopus"], "webm"),
        "gif" => (&["gif"], "gif"),
        "mp3" => (&["libmp3lame"], "mp3"),
        "m4a" => (&["aac"], "ipod"),
        "wav" => (&["pcm_s16le"], "wav"),
        "flac" => (&["flac"], "flac"),
        "ogg" => (&["libvorbis"], "ogg"),
        "opus" => (&["libopus"], "opus"),
        "amr" => (&["libopencore_amrnb"], "amr"),
        "jpg" => (&["mjpeg"], "image2"),
        "png" => (&["png"], "image2"),
        "webp" => (&["libwebp"], "webp"),
        "bmp" => (&["bmp"], "image2"),
        "tiff" => (&["tiff"], "image2"),
        "avif" => (&["libaom-av1"], "avif"),
        _ => return None,
    })
}

fn muxer(to: &str) -> String {
    needs(to).map(|n| n.1.to_string()).unwrap_or_default()
}

const SOUND_OUT: [&str; 7] = ["mp3", "m4a", "wav", "flac", "ogg", "opus", "amr"];

/// The formats this box can make of a file, its own format left out (but for a video, which
/// may be made smaller).
fn outputs(source: &Path, probe: &Probe, can: &HashSet<String>) -> Vec<&'static str> {
    let ext = ending(source);
    let kind = kind_of(source, probe);
    let mut out: Vec<&'static str> = match kind {
        None => return Vec::new(),
        Some(Kind::Picture) => {
            let mut v = vec!["jpg", "png", "webp", "gif", "bmp", "tiff"];
            if ["jpg", "jpeg", "jfif"].contains(&ext.as_str()) {
                v.push("avif"); // a photo: ffmpeg's AVIF has no see-through parts
            }
            if ext == "gif" {
                v.extend(["mp4", "webm"]);
            }
            v
        }
        Some(Kind::Sound) => SOUND_OUT.to_vec(),
        Some(Kind::Video) => {
            let mut v = vec!["mp4", "mov", "mkv", "webm"];
            if probe.duration_ms > 0 && probe.duration_ms <= GIF_MAX_MS {
                v.push("gif");
            }
            if probe.sound().is_some() {
                v.extend(SOUND_OUT);
            }
            v
        }
    };
    let same = match ext.as_str() {
        "jpeg" | "jfif" => "jpg",
        "tif" => "tiff",
        "oga" => "ogg",
        other => other,
    };
    out.retain(|to| {
        let able = needs(to).is_some_and(|(encoders, muxer)| encoders.iter().all(|e| can.contains(*e)) && can.contains(&format!("muxer:{muxer}")));
        able && (kind == Some(Kind::Video) || *to != same)
    });
    out
}

// ---------------------------------------------------------------------------------------
// How ffmpeg is asked
// ---------------------------------------------------------------------------------------

fn words(list: &[&str]) -> Vec<String> {
    list.iter().map(|s| s.to_string()).collect()
}

/// The ways to make `to`, the best first: each is tried only when the one before it failed.
/// Sound and pictures already in a form the new file can hold go across as they are, which
/// is quick and loses nothing.
fn ways(source: &Path, probe: &Probe, to: &str, lines: Option<u32>) -> Vec<Vec<String>> {
    match kind_of(source, probe) {
        Some(Kind::Picture) if ["mp4", "webm"].contains(&to) => vec![moving_picture(to)],
        Some(Kind::Picture) => vec![picture(to)],
        Some(Kind::Sound) => sound_ways(source, probe, to),
        Some(Kind::Video) if SOUND_OUT.contains(&to) => sound_ways(source, probe, to),
        Some(Kind::Video) if to == "gif" => vec![gif(probe)],
        Some(Kind::Video) => {
            let full = video(probe, to, lines, false);
            let as_it_is = video(probe, to, lines, true);
            if as_it_is == full { vec![full] } else { vec![as_it_is, full] }
        }
        None => Vec::new(),
    }
}

/// Whether the picture of a video can go across as it is.
fn keeps_video(probe: &Probe, to: &str, lines: Option<u32>) -> bool {
    let Some(v) = probe.video() else { return false };
    if lines.is_some_and(|l| l < probe.lines()) {
        return false;
    }
    let plain = ["yuv420p", "yuvj420p"].contains(&v.pix_fmt.as_str());
    match to {
        "mkv" => true,
        // An MP4 is made to play everywhere, which is H.264; a MOV is an Apple file.
        "mp4" => v.codec_name == "h264" && plain,
        "mov" => (v.codec_name == "h264" && plain) || v.codec_name == "hevc",
        "webm" => ["vp8", "vp9", "av1"].contains(&v.codec_name.as_str()),
        _ => false,
    }
}

const EVEN: &str = "scale=trunc(iw/2)*2:trunc(ih/2)*2";

fn video(probe: &Probe, to: &str, lines: Option<u32>, as_it_is: bool) -> Vec<String> {
    let picture = probe.video().cloned().unwrap_or_default();
    let mut args = vec!["-map".to_string(), format!("0:{}", picture.index), "-map".into(), "0:a?".into()];
    // An MKV holds any subtitles; the others only those that are words.
    let subtitles: Vec<&Stream> = probe.subtitles().filter(|s| to == "mkv" || is_text_subtitle(&s.codec_name)).collect();
    for s in &subtitles {
        args.extend(["-map".into(), format!("0:{}", s.index)]);
    }
    if as_it_is && keeps_video(probe, to, lines) {
        args.extend(words(&["-c:v", "copy"]));
        if to == "mov" && picture.codec_name == "hevc" {
            args.extend(words(&["-tag:v", "hvc1"])); // the name Apple's players look for
        }
    } else {
        let size = match lines {
            Some(l) => format!("scale='if(gt(iw,ih),-2,min({l},trunc(iw/2)*2))':'if(gt(iw,ih),min({l},trunc(ih/2)*2),-2)'"),
            None => EVEN.to_string(),
        };
        args.extend(["-vf".into(), size]);
        args.extend(if to == "webm" {
            words(&["-c:v", "libvpx-vp9", "-crf", "32", "-b:v", "0", "-deadline", "realtime", "-cpu-used", "5", "-row-mt", "1"])
        } else {
            words(&["-c:v", "libx264", "-preset", "veryfast", "-crf", "21"])
        });
        args.extend(words(&["-pix_fmt", "yuv420p", "-threads", "3"]));
    }
    let holds: &[&str] = match to {
        "mp4" => &["aac", "mp3"],
        "mov" => &["aac", "mp3", "alac", "pcm_s16le", "pcm_s24le"],
        "webm" => &["opus", "vorbis"],
        _ => &[],
    };
    let sounds_fit = probe.streams.iter().filter(|s| s.codec_type == "audio").all(|s| to == "mkv" || holds.contains(&s.codec_name.as_str()));
    args.extend(match (as_it_is && sounds_fit, to) {
        (true, _) => words(&["-c:a", "copy"]),
        (false, "webm") => words(&["-c:a", "libopus", "-b:a", "128k", "-ac", "2"]),
        (false, _) => words(&["-c:a", "aac", "-b:a", "192k", "-ac", "2"]),
    });
    if !subtitles.is_empty() {
        let from_mp4 = subtitles.iter().any(|s| s.codec_name == "mov_text");
        let as_what = match to {
            "mkv" if from_mp4 => "srt",
            "mkv" => "copy",
            "webm" => "webvtt",
            _ => "mov_text",
        };
        args.extend(words(&["-c:s", as_what]));
    }
    if to == "mp4" || to == "mov" {
        args.extend(words(&["-movflags", "+faststart"]));
    }
    args.extend(["-f".into(), muxer(to)]);
    args
}

fn gif(probe: &Probe) -> Vec<String> {
    let index = probe.video().map_or(0, |v| v.index);
    let graph = format!("[0:{index}]fps=12,scale='min(480,iw)':-2:flags=lanczos,split[a][b];[a]palettegen[p];[b][p]paletteuse[o]");
    let mut args = vec!["-filter_complex".to_string(), graph];
    args.extend(words(&["-map", "[o]", "-loop", "0", "-f", "gif"]));
    args
}

/// A GIF as a short silent video.
fn moving_picture(to: &str) -> Vec<String> {
    let mut args = words(&["-map", "0:v:0", "-vf", EVEN, "-pix_fmt", "yuv420p", "-threads", "3"]);
    args.extend(if to == "webm" {
        words(&["-c:v", "libvpx-vp9", "-crf", "30", "-b:v", "0", "-deadline", "realtime", "-cpu-used", "5", "-f", "webm"])
    } else {
        words(&["-c:v", "libx264", "-preset", "veryfast", "-crf", "20", "-movflags", "+faststart", "-f", "mp4"])
    });
    args
}

fn picture(to: &str) -> Vec<String> {
    const FIRST: [&str; 4] = ["-map", "0:v:0", "-frames:v", "1"];
    const ONE_FILE: [&str; 4] = ["-f", "image2", "-update", "1"];
    // What was see-through turns white, as it does in the app.
    const ON_WHITE: &str = "[0:v:0]format=rgba,split[a][b];[a]drawbox=w=iw:h=ih:c=white:t=fill:replace=1[w];[w][b]overlay=format=rgb,format=yuvj420p[o]";
    let parts: [&[&str]; 3] = match to {
        "jpg" => [&["-filter_complex", ON_WHITE, "-map", "[o]", "-frames:v", "1"], &["-c:v", "mjpeg", "-q:v", "2"], &ONE_FILE],
        "webp" => [&FIRST, &["-c:v", "libwebp", "-quality", "90"], &["-f", "webp"]],
        "avif" => [&FIRST, &["-c:v", "libaom-av1", "-still-picture", "1", "-crf", "24", "-cpu-used", "6", "-pix_fmt", "yuv420p"], &["-f", "avif"]],
        "gif" => [&["-filter_complex", "[0:v:0]split[a][b];[a]palettegen[p];[b][p]paletteuse[o]", "-map", "[o]", "-frames:v", "1"], &[], &["-f", "gif"]],
        other => [&FIRST, &["-c:v", other], &ONE_FILE],
    };
    words(&parts.concat())
}

fn sound_ways(source: &Path, probe: &Probe, to: &str) -> Vec<Vec<String>> {
    let Some(track) = probe.sound() else { return Vec::new() };
    let codec = track.codec_name.as_str();
    let same: &[&str] = match to {
        "mp3" => &["mp3"],
        "m4a" => &["aac", "alac"],
        "flac" => &["flac"],
        "ogg" => &["vorbis"],
        "opus" => &["opus"],
        _ => &[],
    };
    // Sound kept without loss, with more than 16 bits to a sample, stays that way.
    let lossless = ["flac", "alac"].contains(&codec) || codec.starts_with("pcm_");
    let bits = track.bits_per_raw_sample.parse::<u32>().unwrap_or(0).max(track.bits_per_sample);
    let deep = lossless && bits > 16;
    let encode = words(match to {
        "mp3" => &["-c:a", "libmp3lame", "-q:a", "0"],
        "m4a" => &["-c:a", "aac", "-b:a", "256k"],
        "ogg" => &["-c:a", "libvorbis", "-q:a", "6"],
        "opus" => &["-c:a", "libopus", "-b:a", "160k"],
        "wav" if deep => &["-c:a", "pcm_s24le"],
        "wav" => &["-c:a", "pcm_s16le"],
        "flac" if deep => &["-c:a", "flac"],
        "flac" => &["-c:a", "flac", "-sample_fmt", "s16"],
        _ => &["-c:a", "libopencore_amrnb", "-ar", "8000", "-ac", "1", "-b:a", "12.2k"],
    });
    let cover = probe.cover().filter(|_| ["mp3", "m4a", "flac"].contains(&to)).map(|c| c.index);
    // Ogg keeps a song's title and artist with its sound, not with the file.
    let tags_in_track = ["ogg", "oga", "opus"].contains(&ending(source).as_str());
    let way = |codec: &[String], cover: Option<u32>| {
        let mut args = vec!["-map".to_string(), format!("0:{}", track.index)];
        if let Some(index) = cover {
            args.extend(["-map".into(), format!("0:{index}")]);
            args.extend(words(&["-c:v", "copy", "-disposition:v:0", "attached_pic"]));
        }
        if tags_in_track {
            args.extend(words(&["-map_metadata", "0:s:a:0"]));
        }
        args.extend_from_slice(codec);
        args.extend(words(match to {
            "mp3" => &["-id3v2_version", "3"],
            "m4a" => &["-movflags", "+faststart"],
            "wav" => &["-rf64", "auto"],
            _ => &[],
        }));
        args.extend(["-f".into(), muxer(to)]);
        args
    };
    let mut codecs = vec![encode];
    if same.contains(&codec) {
        codecs.insert(0, words(&["-c:a", "copy"]));
    }
    let mut out = Vec::new();
    for codec in &codecs {
        if cover.is_some() {
            out.push(way(codec, cover));
        }
        out.push(way(codec, None));
    }
    out
}

// ---------------------------------------------------------------------------------------
// Doing it
// ---------------------------------------------------------------------------------------

/// Why a conversion ended without a new file. `None`: it was asked to stop.
type Halt = Option<String>;

fn halt(why: impl Into<String>) -> Halt {
    Some(why.into())
}

/// ffmpeg's own complaint, in words a person can use.
fn plain_why(said: &str) -> &'static str {
    let has = |s: &str| said.contains(s);
    if has("No space left") || has("not enough space") {
        "the drive is full"
    } else if has("Permission denied") {
        "that folder cannot be written to"
    } else if has("Invalid data found") || has("moov atom not found") || has("ould not find codec parameters") {
        "the file is damaged, or not what its name says"
    } else {
        "ffmpeg could not convert this file"
    }
}

/// Waits for `lane`, giving up when the job is asked to stop.
fn turn<'a>(lane: &'a Mutex<()>, job: &jobs::Working) -> Result<std::sync::MutexGuard<'a, ()>, Halt> {
    loop {
        if job.stopped() {
            return Err(None);
        }
        match lane.try_lock() {
            Ok(guard) => return Ok(guard),
            Err(std::sync::TryLockError::Poisoned(e)) => return Ok(e.into_inner()),
            Err(std::sync::TryLockError::WouldBlock) => std::thread::sleep(POLL),
        }
    }
}

/// Ends ffmpeg and what it started. The `ffmpeg` on the path may be a small program that
/// starts the real one (Chocolatey and Scoop put such there): killed, it leaves the real one
/// working to the end of the film. Asked with a `q`, ffmpeg itself stops; if it does not,
/// all of it is killed.
fn end_child(child: &mut std::process::Child, graceful: bool) {
    use std::io::Write;
    if graceful && let Some(mut stdin) = child.stdin.take() {
        let _ = stdin.write_all(b"q\n");
        let asked = Instant::now();
        while asked.elapsed() < QUIT_WITHIN {
            if !matches!(child.try_wait(), Ok(None)) {
                return;
            }
            std::thread::sleep(POLL);
        }
    }
    #[cfg(windows)]
    if let Some(root) = std::env::var_os("SystemRoot") {
        let _ = tool(&Path::new(&root).join("System32/taskkill.exe")).args(["/T", "/F", "/PID", &child.id().to_string()]).stdout(Stdio::null()).stderr(Stdio::null()).status();
    }
    let _ = child.kill();
    let _ = child.wait();
}

fn run_ffmpeg(ffmpeg: &Path, source: &Path, way: &[String], tmp: &Path, job: &jobs::Working) -> Result<(), Halt> {
    let mut cmd = tool(ffmpeg);
    cmd.args(["-hide_banner", "-nostats", "-v", "error", "-y"])
        .args(reading(source))
        .arg("-i")
        .arg(source)
        .args(way)
        .args(["-progress", "pipe:1"])
        .arg(tmp);
    run_monitored(&mut cmd, tmp, job, STALL_TIMEOUT, POLL)
}

fn run_monitored(cmd: &mut Command, tmp: &Path, job: &jobs::Working, stall: Duration, poll: Duration) -> Result<(), Halt> {
    use std::io::{BufRead, BufReader, Read};
    let mut child = cmd.stdin(Stdio::piped()).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn().map_err(|_| halt("ffmpeg could not be started"))?;
    // ffmpeg says how far it is on its standard output, and what is wrong on the other.
    let done = Arc::new(AtomicU64::new(0));
    let out_bytes = Arc::new(AtomicU64::new(0));
    let counter = done.clone();
    let bytes_counter = out_bytes.clone();
    let stdout = child.stdout.take();
    let progress = std::thread::spawn(move || {
        for line in stdout.into_iter().flat_map(|o| BufReader::new(o).lines().map_while(Result::ok)) {
            if let Some(us) = line.strip_prefix("out_time_us=").and_then(|v| v.trim().parse::<u64>().ok()) {
                counter.store(us / 1000, Ordering::Relaxed);
            } else if let Some(sz) = line.strip_prefix("total_size=").and_then(|v| v.trim().parse::<u64>().ok()) {
                bytes_counter.store(sz, Ordering::Relaxed);
            }
        }
    });
    let stderr = child.stderr.take();
    let complaint = std::thread::spawn(move || {
        let mut said = Vec::new();
        let mut buf = [0u8; 4096];
        if let Some(mut e) = stderr {
            while let Ok(n @ 1..) = e.read(&mut buf) {
                said.extend_from_slice(&buf[..n]);
                let extra = said.len().saturating_sub(WHY_CHARS);
                said.drain(..extra); // the end says why; a damaged film complains for pages
            }
        }
        String::from_utf8_lossy(&said).into_owned()
    });
    let mut last_progress = Instant::now();
    let mut prev = (0u64, 0u64, 0u64);
    let mut stalled = false;
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break Some(status),
            Ok(None) if !job.stopped() => {}
            _ => {
                end_child(&mut child, job.stopped());
                break None;
            }
        }
        let d = done.load(Ordering::Relaxed);
        let b = out_bytes.load(Ordering::Relaxed);
        let file_len = std::fs::metadata(tmp).map(|m| m.len()).unwrap_or(0);
        if (d, b, file_len) != prev {
            prev = (d, b, file_len);
            last_progress = Instant::now();
        } else if last_progress.elapsed() >= stall {
            stalled = true;
            end_child(&mut child, false);
            break None;
        }
        job.progress(d);
        std::thread::sleep(poll);
    };
    match status {
        None if stalled => Err(halt("the conversion stalled and was stopped")),
        None if job.stopped() => Err(None),
        Some(s) if s.success() => {
            let _ = progress.join();
            let _ = complaint.join();
            Ok(())
        }
        _ => {
            let _ = progress.join();
            let said = complaint.join().unwrap_or_default();
            Err(halt(plain_why(&said)))
        }
    }
}

/// Whether the new file is whole: something is in it, ffprobe reads it, what should be there
/// is, and (`strict`, before an original goes) it is not shorter than what it was made from.
fn check(ffprobe: &Path, source: &Probe, tmp: &Path, kind: Kind, to: &str, strict: bool) -> Result<(), String> {
    const NOT_WHOLE: &str = "the new file did not come out whole";
    if std::fs::metadata(tmp).map_or(0, |m| m.len()) == 0 {
        return Err(NOT_WHOLE.into());
    }
    let made = probe(ffprobe, tmp, any_kind()).ok_or(NOT_WHOLE)?;
    let only_sound = SOUND_OUT.contains(&to);
    if (only_sound && made.sound().is_none()) || (!only_sound && made.video().is_none()) {
        return Err(NOT_WHOLE.into());
    }
    if kind == Kind::Picture {
        let sides = |p: &Probe| p.video().map(|v| (v.width.min(v.height), v.width.max(v.height)));
        let moving = ["mp4", "webm"].contains(&to);
        return if moving || sides(&made) == sides(source) { Ok(()) } else { Err(NOT_WHOLE.into()) };
    }
    if !strict {
        return Ok(());
    }
    if !only_sound && to != "gif" && source.sound().is_some() && made.sound().is_none() {
        return Err("the new file has no sound".into());
    }
    // The sound of a video may end before its picture does, so only like is held against like.
    let like = only_sound == (kind == Kind::Sound);
    let (was, is) = (source.duration_ms, made.duration_ms);
    if like && was > 0 && is > 0 && is + SHORTER_MS.max(was / SHORTER_PART) < was {
        return Err("the new file came out shorter than the original, which may be damaged".into());
    }
    Ok(())
}

/// Gives a finished file its name in `dir`: `name`, or "name (2)" when that is taken,
/// atomically without ever replacing an existing file.
fn publish(tmp: &Path, dir: &Path, name: &str) -> std::io::Result<String> {
    let path = crate::landing::publish(tmp, dir, name)?;
    Ok(path.file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| name.to_string()))
}

/// "holiday.mov" as an mp3: "holiday.mp3".
fn named(name: &str, to: &str) -> String {
    let stem = name.rsplit_once('.').map(|(s, _)| s).filter(|s| !s.is_empty()).unwrap_or(name);
    format!("{stem}.{to}")
}

/// The size and date a file had when its conversion began.
type Seen = (u64, u64);

fn seen(path: &Path) -> std::io::Result<Seen> {
    let meta = std::fs::symlink_metadata(path)?;
    Ok((meta.len(), meta.modified().map(millis).unwrap_or(0)))
}

const CHANGED: &str = "the original changed while it was being converted";

/// The last step of Replace: the new file `made` is beside the original, whole. The original
/// goes to the bin, the new file takes its date and its star, and its plain name if that was
/// the original's. Answers the new file's name; an error means the original is still there.
fn put_away(st: &AppState, who: &Who, spot: &Spot, made: &str, was: Seen) -> Result<String, String> {
    if seen(&spot.path).ok() != Some(was) {
        return Err(CHANGED.into());
    }
    let new_path = spot.dir.join(made);
    let there = std::fs::symlink_metadata(&new_path).is_ok_and(|m| m.is_file() && m.len() > 0);
    if !there || new_path == spot.path {
        return Err("the new file is not there".into());
    }
    if let (Ok(date), Ok(file)) = (std::fs::metadata(&spot.path).and_then(|m| m.modified()), std::fs::OpenOptions::new().write(true).open(&new_path)) {
        let _ = file.set_modified(date);
    }
    // What stars know a file of this folder by.
    let star_id = |name: &str| match &spot.vault_id {
        Some(id) => join_id(parent_of(id), name),
        None => host::text_of(&spot.dir.join(name)),
    };
    let star_moves = |from: &str, to: &str| {
        let place = if spot.host { stars::Place::Host } else { stars::Place::Vault };
        let _ = st.stars.moved(place, &star_id(from), Some(&star_id(to)));
    };
    let plain = spot.name();
    star_moves(&plain, made);
    let gone = match &spot.vault_id {
        Some(id) => trash_now(st, &Who { mode: grants::Mode::Change, ..who.clone() }, id),
        None => st.host.as_ref().ok_or_else(|| ApiError(StatusCode::FORBIDDEN, HOST_OFF.into())).and_then(|h| h.recycle(&spot.path)),
    };
    if let Err(e) = gone {
        star_moves(made, &plain);
        return Err(e.1);
    }
    // A film made smaller keeps its name: "film (2).mp4" becomes "film.mp4" once that is free.
    if ending(&new_path) == ending(&spot.path) {
        if let Ok(name) = publish(&new_path, &spot.dir, &plain) {
            star_moves(made, &name);
            return Ok(name);
        }
    }
    Ok(made.to_string())
}

fn kept_both(spot: &Spot, made: &str, why: &str) -> String {
    format!("{made} is ready, but the original did not go to {}: {why}. Both are there.", spot.bin())
}

struct Plan {
    ffmpeg: PathBuf,
    ffprobe: PathBuf,
    probe: Probe,
    to: String,
    lines: Option<u32>,
    replace: bool,
    was: Seen,
}

fn finish_replace(st: &AppState, who: &Who, spot: &Spot, made: &str, was: Seen, job: &jobs::Working) -> Result<String, Halt> {
    if job.stopped() {
        return Err(None);
    }
    put_away(st, who, spot, made, was).map_err(|why| halt(kept_both(spot, made, &why)))
}

fn work(st: &AppState, who: &Who, spot: &Spot, plan: &Plan, job: &jobs::Working) -> Result<String, Halt> {
    if job.stopped() {
        return Err(None);
    }
    let tmp = spot.dir.join(format!(".castle-convert-{}.part", random_hex(8)));
    let made = make(spot, plan, &tmp, job).inspect_err(|_| {
        let _ = std::fs::remove_file(&tmp);
    })?;
    if !plan.replace {
        return Ok(made);
    }
    finish_replace(st, who, spot, &made, plan.was, job)
}

/// Makes the new file at `tmp`, checks it, and gives it its name, which is answered.
fn make(spot: &Spot, plan: &Plan, tmp: &Path, job: &jobs::Working) -> Result<String, Halt> {
    let Plan { ffmpeg, ffprobe, probe, to, lines, .. } = plan;
    let kind = kind_of(&spot.path, probe).ok_or_else(|| halt("ffmpeg cannot read this file"))?;
    // A film made anew holds the long lane; a song, a picture, or a film that only changes its
    // wrapping is over in moments.
    let slow = kind == Kind::Video && !SOUND_OUT.contains(&to.as_str()) && !keeps_video(probe, to, *lines);
    let _turn = turn(if slow { &jobs::CONVERTING } else { &QUICK }, job)?;
    let unsaved = |e: std::io::Error| halt(format!("the new file could not be saved: {}", ApiError::from(e).1));
    let mut last = halt("ffmpeg could not convert this file");
    for way in ways(&spot.path, probe, to, *lines) {
        if job.stopped() {
            return Err(None);
        }
        let tried = run_ffmpeg(ffmpeg, &spot.path, &way, tmp, job).and_then(|()| {
            if job.stopped() {
                return Err(None);
            }
            check(ffprobe, probe, tmp, kind, to, plan.replace).map_err(halt)
        });
        match tried {
            Ok(()) => {
                // On the drive, not only on its way there, before an original goes.
                std::fs::OpenOptions::new().write(true).open(tmp).and_then(|f| f.sync_all()).map_err(unsaved)?;
                if job.stopped() {
                    return Err(None);
                }
                return publish(tmp, &spot.dir, &named(&spot.name(), to)).map_err(unsaved);
            }
            Err(None) => return Err(None),
            Err(why) => last = why,
        }
    }
    Err(last)
}

// ---------------------------------------------------------------------------------------
// The calls
// ---------------------------------------------------------------------------------------

async fn blocking<T: Send + 'static>(work: impl FnOnce() -> ApiResult<T> + Send + 'static) -> ApiResult<Json<T>> {
    tokio::task::spawn_blocking(work).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?.map(Json)
}

/// What can be done with one file.
pub async fn look(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<Target>) -> ApiResult<Json<serde_json::Value>> {
    blocking(move || {
        let spot = find(&st, &who, &b)?;
        let (size, modified) = seen(&spot.path)?;
        // ffmpeg reads the disk, where a private space is encrypted: there the app does it all.
        let tools = if spot.sealed { None } else { theater::ffmpeg_paths() };
        let found = tools.as_ref().and_then(|(_, ffprobe)| probe(ffprobe, &spot.path, reading(&spot.path)));
        let castle = match (&tools, &found) {
            (Some((ffmpeg, _)), Some(p)) => outputs(&spot.path, p, &abilities(ffmpeg)),
            _ => Vec::new(),
        };
        let p = found.unwrap_or_default();
        let kind = kind_of(&spot.path, &p).map(|k| match k {
            Kind::Picture => "picture",
            Kind::Sound => "sound",
            Kind::Video => "video",
        });
        Ok(serde_json::json!({
            "castle": castle,
            "ffmpeg": tools.is_some(),
            "private": spot.sealed,
            "kind": kind,
            "lines": p.lines(),
            "seconds": p.duration_ms / 1000,
            "codec": p.video().map(|v| v.codec_name.clone()).unwrap_or_default(),
            "hdr": p.video().is_some_and(|v| ["smpte2084", "arib-std-b67"].contains(&v.color_transfer.as_str())),
            "drawnSubtitles": p.subtitles().any(|s| !is_text_subtitle(&s.codec_name)),
            "add": spot.add,
            "replace": spot.add && spot.change,
            "size": if spot.sealed && space::is_sealed_file(&spot.path) { space::plain_len(size) } else { size },
            "modified": modified,
        }))
    })
    .await
}

fn may_start(spot: &Spot, replace: bool) -> ApiResult<()> {
    if !spot.add {
        return Err(ApiError(StatusCode::FORBIDDEN, "nothing new can be put in that folder".into()));
    }
    if replace && !spot.change {
        return Err(ApiError(StatusCode::FORBIDDEN, "the original cannot be moved to Trash there: make a copy instead".into()));
    }
    Ok(())
}

/// Converts a file here, beside itself, as a job.
pub async fn start(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<StartBody>) -> ApiResult<Json<jobs::JobView>> {
    blocking(move || {
        let spot = find(&st, &who, &b.target)?;
        may_start(&spot, b.replace)?;
        if spot.sealed {
            return Err(ApiError::conflict("the castle cannot read your private space to convert this: copy the file out of it first"));
        }
        if b.lines.is_some_and(|l| ![480, 720, 1080, 1440, 2160].contains(&l)) {
            return Err(ApiError::bad("pick 480, 720, 1080 or the original size"));
        }
        let was = seen(&spot.path)?;
        if b.modified.is_some_and(|m| m != was.1) {
            return Err(ApiError::conflict("that file has changed: look at it again first"));
        }
        let (ffmpeg, ffprobe) = theater::ffmpeg_paths().ok_or_else(|| ApiError::conflict("this needs ffmpeg on the castle computer"))?;
        let probe = probe(&ffprobe, &spot.path, reading(&spot.path)).ok_or_else(|| ApiError::conflict("the file is damaged, or not what its name says"))?;
        if !outputs(&spot.path, &probe, &abilities(&ffmpeg)).contains(&b.to.as_str()) {
            return Err(ApiError::bad("this file cannot become that"));
        }
        let wanted = named(&spot.name(), &b.to);
        if !valid_name(&wanted) {
            return Err(ApiError::bad("that name does not work for the new file: rename it first"));
        }
        let becomes = free_name(&spot.dir, &wanted);
        let plan = Plan { ffmpeg, ffprobe, to: b.to, lines: b.lines, replace: b.replace, was, probe };
        let (st2, owner) = (st.clone(), who.person.clone());
        st.jobs
            .run_work(spot.name(), becomes, plan.probe.duration_ms, plan.replace, &owner, Box::new(move |job| work(&st2, &who, &spot, &plan, job)))
            .map_err(|msg| ApiError(StatusCode::TOO_MANY_REQUESTS, msg.into()))
    })
    .await
}

/// The app converted the file itself and uploaded the new one beside it: now the original may
/// go to the bin, once the new file is seen to be there, whole.
pub async fn replace(State(st): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<ReplaceBody>) -> ApiResult<Json<serde_json::Value>> {
    blocking(move || {
        let spot = find(&st, &who, &b.target)?;
        may_start(&spot, true)?;
        if !valid_name(&b.made) {
            return Err(ApiError::bad("invalid name"));
        }
        let new_path = spot.dir.join(&b.made);
        let meta = std::fs::symlink_metadata(&new_path)?;
        let size = if spot.sealed && space::is_sealed_file(&new_path) { space::plain_len(meta.len()) } else { meta.len() };
        if storage_link(&meta) || !meta.is_file() || size == 0 || size != b.size {
            return Err(ApiError::conflict("the new file did not arrive whole, so the original was kept"));
        }
        let was = seen(&spot.path)?;
        if b.modified.is_some_and(|m| m != was.1) {
            return Err(ApiError::conflict(&kept_both(&spot, &b.made, CHANGED)));
        }
        let name = put_away(&st, &who, &spot, &b.made, was).map_err(|why| ApiError::conflict(&kept_both(&spot, &b.made, &why)))?;
        Ok(serde_json::json!({ "name": name }))
    })
    .await
}

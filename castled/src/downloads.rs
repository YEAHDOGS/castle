//! Links and Downloads: the box downloads files for people, over its own fast connection.
//!
//! A person pastes one address or many (or shares them from a phone). What happens, in order,
//! and what touches the network at each step:
//!
//! 1. `look`: read from the address alone, with nothing sent anywhere. Where it is from, the
//!    file's name and kind, a size when the name says one ("1GB.zip"), what a site's own
//!    naming means (archive.org's "_archive.torrent" is the whole item, ".ia.mp4" its own
//!    smaller copy), a magnet link's name and size, and how long it would take at the speeds
//!    this box measured before. The Later list only ever does this.
//! 2. `check`, only when asked: the server is asked about the file without it being
//!    downloaded (HEAD, or the first byte), for its real size, kind, name and whether a
//!    download can be resumed; archive.org is asked which other formats the item has; a
//!    .torrent file (small) is read for what it holds.
//! 3. `start`: the download, into a folder the person chose (it must take new files).
//!
//! Two ways out, chosen per download. `home`: the box's own connection. `mullvad`: the
//! owner's own Mullvad account, through castle-net (tunnel/, `castle-tunnel mullvad`): a
//! quantum-resistant WireGuard tunnel on a network stack of its own, which this process asks
//! for each address over a local socket, so nothing sent that way can leave any other way.
//! Castle works with no Mullvad at all; a download that asked for it, while the tunnel is
//! down, waits or goes over the home connection, as its person chose.
//!
//! Several files download at once (MAX_PARALLEL), each resumable where the server allows
//! (a dropped line picks up where it stopped). A file lands as a hidden `.part` beside where
//! it goes and takes its name only when complete. Afterwards, as chosen at the start or at
//! any time later: everything zipped into one file, a file zipped (stored) or compressed
//! (deflated), or a song or video converted with the box's ffmpeg.
//!
//! Every start, finish and failure goes into the global log with who asked (global.rs).
//!
//! Only public internet addresses are downloaded: a name that leads to this computer or the
//! home network is refused at every redirect, as Links does.
//!
//! On disk: `<vault>/.castle/downloads/jobs.json` (every download and its state),
//! `speeds.json` (what each way out managed lately), and `later/<person>.json`.

use std::{
    collections::{HashMap, VecDeque},
    io::{BufRead, Read, Write},
    path::{Path, PathBuf},
    sync::{
        Arc, Mutex,
        atomic::{AtomicU8, Ordering},
    },
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use reqwest::{Url, blocking::Client, header, redirect::Policy};
use serde::{Deserialize, Serialize};

use crate::global::Global;
use crate::transfers::{self, LiveRow, Transfers};
use crate::links;

pub type DlResult<T> = Result<T, String>;

const USER_AGENT: &str = concat!("Mozilla/5.0 (compatible; Castle/", env!("CARGO_PKG_VERSION"), "; +https://castle.dogs.red)");
const MAX_PARALLEL: usize = 4;
const MAX_URLS: usize = 100;
const MAX_JOBS_KEPT: usize = 500;
const MAX_LATER: usize = 5000;
const MAX_NOTE: usize = 4000;
const MAX_REDIRECTS: usize = 8;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// A read that waits longer than this is a dead line; the download picks up again.
const READ_TIMEOUT: Duration = Duration::from_secs(60);
const RETRIES: u32 = 6;
const BUFFER: usize = 256 * 1024;
const TICK: Duration = Duration::from_millis(500);
const SAVE_EVERY: Duration = Duration::from_secs(5);
/// How long the tunnel may be down before a download that waits for it says so.
const TUNNEL_RECHECK: Duration = Duration::from_secs(10);
const MAX_TORRENT: u64 = 4 * 1024 * 1024;
const MAX_METADATA: u64 = 8 * 1024 * 1024;
const SPEED_TEST_BYTES: u64 = 10 * 1024 * 1024;
const SPEED_TEST_URL: &str = "http://ipv4.download.thinkbroadband.com/10MB.zip";
/// A download stops before it leaves less than this free on its drive: the fast drive is
/// often the one the system runs from, and a full system disk stops everything.
const KEEP_FREE: u64 = 20 * 1024 * 1024 * 1024;
const FREE_CHECK_EVERY: u64 = 64 * 1024 * 1024;
const DEFAULT_FETCH_SOCKET: &str = "/run/castle-net/fetch.sock";
const DEFAULT_MULLVAD_STATUS: &str = "/run/castle-net/mullvad.json";
const DEFAULT_NET_CONTROL: &str = "/run/castle-net/control.sock";
pub const CONVERT_TO: [&str; 4] = ["mp3", "m4a", "wav", "mp4"];

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn random_id() -> String {
    crate::random_hex(8)
}

// ---------------------------------------------------------------------------------------
// Reading an address with nothing sent: `look`
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Choice {
    pub name: String,
    pub url: String,
    pub size: Option<u64>,
    pub format: String,
}

/// What is known about one address. `checked` once the server was asked.
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Look {
    pub url: String,
    /// Empty when the address can be downloaded; otherwise why not.
    pub problem: String,
    pub host: String,
    /// The site by its own name ("Internet Archive"), when the box knows it.
    pub site: String,
    pub name: String,
    pub ext: String,
    /// video, audio, picture, archive, torrent, magnet, disk image, document, program, page, file
    pub kind: String,
    pub size: Option<u64>,
    /// Where the size came from: name, magnet, server, torrent, archive.org.
    pub size_from: String,
    /// Seconds at the speed the box managed lately, by way out.
    pub eta_home: Option<u64>,
    pub eta_mullvad: Option<u64>,
    pub notes: Vec<String>,
    pub checked: bool,
    pub mime: String,
    pub resumable: Option<bool>,
    pub modified: String,
    pub final_url: String,
    /// Other formats of the same thing (archive.org).
    pub options: Vec<Choice>,
    /// What a torrent holds.
    pub files: Vec<Choice>,
    pub files_total: usize,
}

const VIDEO: [&str; 10] = ["mp4", "mkv", "webm", "mov", "avi", "m4v", "mpg", "mpeg", "wmv", "ts"];
const AUDIO: [&str; 9] = ["mp3", "m4a", "flac", "wav", "ogg", "opus", "aac", "wma", "aiff"];
const PICTURE: [&str; 8] = ["jpg", "jpeg", "png", "gif", "webp", "heic", "avif", "bmp"];
const ARCHIVE: [&str; 9] = ["zip", "7z", "rar", "tar", "gz", "tgz", "bz2", "xz", "zst"];
const DISK: [&str; 4] = ["iso", "img", "dmg", "vhd"];
const DOCUMENT: [&str; 9] = ["pdf", "epub", "doc", "docx", "xls", "xlsx", "csv", "txt", "json"];
const PROGRAM: [&str; 6] = ["exe", "msi", "apk", "deb", "rpm", "appimage"];

pub fn kind_of(ext: &str) -> &'static str {
    let e = ext.to_ascii_lowercase();
    let e = e.as_str();
    if e == "torrent" {
        "torrent"
    } else if VIDEO.contains(&e) {
        "video"
    } else if AUDIO.contains(&e) {
        "audio"
    } else if PICTURE.contains(&e) {
        "picture"
    } else if ARCHIVE.contains(&e) {
        "archive"
    } else if DISK.contains(&e) {
        "disk image"
    } else if DOCUMENT.contains(&e) {
        "document"
    } else if PROGRAM.contains(&e) {
        "program"
    } else if matches!(e, "html" | "htm" | "php" | "asp" | "aspx" | "") {
        "page"
    } else {
        "file"
    }
}

/// Percent-decoding of a path piece ("Danny%20Phantom" -> "Danny Phantom").
pub fn decode(text: &str) -> String {
    let bytes = text.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        if bytes[i] == b'%' && i + 2 < bytes.len() {
            if let Some(byte) = std::str::from_utf8(&bytes[i + 1..i + 3]).ok().and_then(|hex| u8::from_str_radix(hex, 16).ok()) {
                out.push(byte);
                i += 3;
                continue;
            }
        }
        out.push(bytes[i]);
        i += 1;
    }
    String::from_utf8_lossy(&out).into_owned()
}

/// A name that is safe as one file name on any disk.
pub fn safe_name(name: &str) -> String {
    let cleaned: String = name
        .chars()
        .map(|c| if c.is_control() || matches!(c, '/' | '\\' | ':' | '*' | '?' | '"' | '<' | '>' | '|') { '_' } else { c })
        .collect();
    let trimmed = cleaned.trim().trim_matches('.').trim();
    let cut: String = trimmed.chars().take(180).collect();
    if cut.is_empty() { "download".into() } else { cut }
}

/// A size a name states, such as "1GB.zip", "512MB", "Linux 4.7 GiB DVD": the last one wins.
pub fn size_in_name(name: &str) -> Option<u64> {
    let lower = name.to_ascii_lowercase();
    let chars: Vec<char> = lower.chars().collect();
    let mut found = None;
    let mut i = 0;
    while i < chars.len() {
        if chars[i].is_ascii_digit() && (i == 0 || !chars[i - 1].is_ascii_alphanumeric()) {
            let start = i;
            while i < chars.len() && (chars[i].is_ascii_digit() || chars[i] == '.') {
                i += 1;
            }
            let number: String = chars[start..i].iter().collect();
            let mut j = i;
            while j < chars.len() && chars[j] == ' ' {
                j += 1;
            }
            let unit: String = chars[j..chars.len().min(j + 3)].iter().collect();
            let (mult, len) = if unit.starts_with("tib") {
                (1u64 << 40, 3)
            } else if unit.starts_with("gib") {
                (1 << 30, 3)
            } else if unit.starts_with("mib") {
                (1 << 20, 3)
            } else if unit.starts_with("kib") {
                (1 << 10, 3)
            } else if unit.starts_with("tb") {
                (1 << 40, 2)
            } else if unit.starts_with("gb") {
                (1 << 30, 2)
            } else if unit.starts_with("mb") {
                (1 << 20, 2)
            } else if unit.starts_with("kb") {
                (1 << 10, 2)
            } else {
                (0, 0)
            };
            let after = chars.get(j + len).copied().unwrap_or(' ');
            if mult > 0 && !after.is_ascii_alphabetic() {
                if let Ok(value) = number.parse::<f64>() {
                    if value > 0.0 {
                        found = Some((value * mult as f64) as u64);
                    }
                }
            }
            continue;
        }
        i += 1;
    }
    found
}

fn query_value(url: &str, key: &str) -> Option<String> {
    let query = url.split_once('?')?.1;
    query.split('&').find_map(|pair| {
        let (k, v) = pair.split_once('=')?;
        (k == key).then(|| decode(&v.replace('+', " ")))
    })
}

/// What a magnet link says about itself: (name, size, info hash).
pub fn magnet(url: &str) -> Option<(String, Option<u64>, String)> {
    if !url.starts_with("magnet:?") {
        return None;
    }
    let name = query_value(url, "dn").unwrap_or_default();
    let size = query_value(url, "xl").and_then(|v| v.parse().ok());
    let hash = query_value(url, "xt").map(|v| v.rsplit(':').next().unwrap_or("").to_string()).unwrap_or_default();
    Some((name, size, hash))
}

/// Reads an address with nothing sent anywhere.
pub fn look(text: &str, speeds: &Speeds) -> Look {
    let text = text.trim();
    let mut l = Look { url: text.to_string(), ..Look::default() };
    if let Some((name, size, hash)) = magnet(text) {
        l.kind = "magnet".into();
        l.name = if name.is_empty() { format!("torrent {}", &hash.chars().take(12).collect::<String>()) } else { name };
        l.size = size;
        if size.is_some() {
            l.size_from = "magnet".into();
        }
        l.problem = "Torrents come with qBittorrent, which is not on the box yet. The link is kept as it is.".into();
        l.notes.push(format!("A magnet link: the torrent's id is {hash}. Who has it is found only once a torrent program asks."));
        speeds.fill(&mut l);
        return l;
    }
    let Ok(url) = Url::parse(text) else {
        l.problem = "That is not a web address.".into();
        return l;
    };
    if !matches!(url.scheme(), "http" | "https") {
        l.problem = "Only http and https addresses can be downloaded.".into();
        return l;
    }
    l.host = url.host_str().unwrap_or("").trim_start_matches("www.").to_string();
    let last = url.path_segments().and_then(|mut s| s.next_back()).unwrap_or("").to_string();
    l.name = safe_name(&decode(&last));
    if last.is_empty() {
        l.name = safe_name(&l.host);
    }
    l.ext = Path::new(&l.name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
    l.kind = kind_of(&l.ext).into();
    if url.scheme() == "http" {
        l.notes.push("Plain http: anyone between the box and the server can see and change what comes. Mullvad hides it from your home connection, not from the server's side.".into());
    }
    if let Some(size) = size_in_name(&l.name) {
        l.size = Some(size);
        l.size_from = "name".into();
    }
    site_notes(&url, &mut l);
    if l.kind == "torrent" {
        l.notes.push("A .torrent file: downloading it gets the small torrent file itself. Downloading what it holds comes with qBittorrent.".into());
    }
    if l.kind == "page" {
        l.notes.push("This looks like a page, not a file: Save page in Links keeps it readable. Downloading it gets the page's HTML.".into());
    }
    speeds.fill(&mut l);
    l
}

/// What the box knows about some sites' addresses without asking them.
fn site_notes(url: &Url, l: &mut Look) {
    let host = l.host.as_str();
    if host == "archive.org" || host.ends_with(".archive.org") {
        l.site = "Internet Archive".into();
        let parts: Vec<String> = url.path_segments().map(|s| s.map(decode).collect()).unwrap_or_default();
        if parts.first().map(String::as_str) == Some("download") && parts.len() >= 2 {
            l.notes.push(format!("Item \u{201c}{}\u{201d} on the Internet Archive.", parts[1]));
            if l.name.ends_with("_archive.torrent") {
                l.notes.push("\u{201c}_archive.torrent\u{201d} is the Archive's torrent of the whole item: every file in it, original and derived.".into());
            } else if l.name.to_ascii_lowercase().contains(".ia.") {
                l.notes.push("\u{201c}.ia.\u{201d} marks the Archive's own copy made from the upload (usually smaller, web-friendly encoding), not the original file.".into());
            } else if parts.len() == 2 {
                l.notes.push("This is the item's folder, not one file: Ask the server lists its files.".into());
                l.kind = "page".into();
            } else {
                l.notes.push("The file as it was uploaded to the Archive.".into());
            }
        }
    } else if host == "thinkbroadband.com" || host.ends_with(".thinkbroadband.com") {
        l.site = "thinkbroadband (test files)".into();
        l.notes.push("A test file of random data, made for measuring download speed.".into());
    } else if host.ends_with("github.com") || host.ends_with("githubusercontent.com") {
        l.site = "GitHub".into();
    } else if host.ends_with("instagram.com") || host.ends_with("tiktok.com") || host.ends_with("youtube.com") || host == "youtu.be" {
        l.site = match host {
            h if h.ends_with("instagram.com") => "Instagram",
            h if h.ends_with("tiktok.com") => "TikTok",
            _ => "YouTube",
        }
        .into();
        l.kind = "page".into();
        l.notes.push("A post's page, not a file: the video inside is not handed out at this address. Keep it in Later or Links.".into());
    }
}

// ---------------------------------------------------------------------------------------
// Speeds, for times
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Speeds {
    /// Bytes per second, lately, over the home connection and through Mullvad.
    pub home: Option<f64>,
    pub mullvad: Option<f64>,
}

impl Speeds {
    fn fill(&self, l: &mut Look) {
        if let Some(size) = l.size {
            l.eta_home = self.home.filter(|s| *s > 0.0).map(|s| (size as f64 / s).ceil() as u64);
            l.eta_mullvad = self.mullvad.filter(|s| *s > 0.0).map(|s| (size as f64 / s).ceil() as u64);
        }
    }

    fn learn(&mut self, route: Route, bytes_per_s: f64) {
        if bytes_per_s <= 0.0 {
            return;
        }
        let slot = match route {
            Route::Home => &mut self.home,
            Route::Mullvad => &mut self.mullvad,
        };
        *slot = Some(slot.map_or(bytes_per_s, |old| old * 0.6 + bytes_per_s * 0.4));
    }
}

// ---------------------------------------------------------------------------------------
// Ways out
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum Route {
    #[default]
    Home,
    Mullvad,
}

/// When a Mullvad download finds the tunnel down.
#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum IfDown {
    #[default]
    Wait,
    Home,
}

/// What castle-net says about the Mullvad tunnel (its mullvad.json, read here).
#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Tunnel {
    /// This box is signed in to a Mullvad account (a device of it).
    pub set_up: bool,
    pub up: bool,
    pub connecting: bool,
    pub relay: String,
    pub location: String,
    pub quantum: bool,
    pub since: u64,
    pub exit_ip: String,
    pub problem: String,
    pub device_name: String,
    /// Where it comes out when it can choose: a country, a city or a relay.
    pub place: String,
    /// When the Mullvad subscription runs out, as Mullvad said at sign-in.
    pub expiry: String,
    pub enabled: bool,
    /// castle-net is running on this box at all.
    pub available: bool,
}

pub fn tunnel() -> Tunnel {
    let status = std::env::var("CASTLE_MULLVAD_STATUS").unwrap_or_else(|_| DEFAULT_MULLVAD_STATUS.into());
    let socket = fetch_socket();
    let mut t: Tunnel = std::fs::read_to_string(&status).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
    // The tunnel is usable only when castle-net's door for downloads is there too.
    t.available = Path::new(&socket).exists();
    t.up = t.up && t.available;
    t
}

/// Asks castle-net's Mullvad side one thing (status, relays, login, logout, connect,
/// disconnect) and returns its answer. A login carries the account number: it passes through
/// here to castle-net and is not kept or logged by Castle.
pub fn mullvad_control(ask: &serde_json::Value) -> DlResult<serde_json::Value> {
    #[cfg(unix)]
    {
        use std::os::unix::net::UnixStream;
        let path = std::env::var("CASTLE_NET_CONTROL").unwrap_or_else(|_| DEFAULT_NET_CONTROL.into());
        let mut stream = UnixStream::connect(path).map_err(|_| "castle-net is not running on this box".to_string())?;
        stream.set_read_timeout(Some(Duration::from_secs(120))).ok();
        stream.write_all(format!("{ask}\n").as_bytes()).map_err(|_| "castle-net did not answer".to_string())?;
        let mut line = String::new();
        std::io::BufReader::new(stream).read_line(&mut line).map_err(|_| "castle-net did not answer".to_string())?;
        serde_json::from_str(line.trim()).map_err(|_| "castle-net answered oddly".to_string())
    }
    #[cfg(not(unix))]
    {
        let _ = ask;
        Err("Mullvad in Castle runs on a Linux box for now".into())
    }
}

fn fetch_socket() -> String {
    std::env::var("CASTLE_FETCH_SOCKET").unwrap_or_else(|_| DEFAULT_FETCH_SOCKET.into())
}

/// One answer from a server: its status and headers, and the body still to be read.
pub struct Opened {
    pub status: u16,
    pub final_url: String,
    pub headers: Vec<(String, String)>,
    pub body: Box<dyn Read + Send>,
}

impl Opened {
    pub fn header(&self, name: &str) -> Option<&str> {
        self.headers.iter().find(|(k, _)| k.eq_ignore_ascii_case(name)).map(|(_, v)| v.as_str())
    }
}

/// What castle-net's download door is asked: one line of JSON. It answers with one line
/// (FetchHead), then the body.
#[derive(Serialize, Deserialize, Debug, Clone)]
pub struct FetchAsk {
    pub method: String,
    pub url: String,
    #[serde(default)]
    pub from: u64,
}

#[derive(Serialize, Deserialize, Debug, Clone, Default)]
struct FetchHead {
    #[serde(default)]
    status: u16,
    #[serde(default)]
    final_url: String,
    /// Null when castle-net had no answer to give (the tunnel was down).
    #[serde(default)]
    headers: Option<Vec<(String, String)>>,
    #[serde(default)]
    problem: String,
}

/// Opens an address over a way out. `from` > 0 asks for the rest of a file from that byte.
pub fn open(route: Route, method: &str, url: &str, from: u64) -> DlResult<Opened> {
    match route {
        Route::Home => open_direct(method, url, from),
        Route::Mullvad => open_tunnel(method, url, from),
    }
}

/// Straight from this process: the home connection.
pub fn open_direct(method: &str, url: &str, from: u64) -> DlResult<Opened> {
    let mut url = Url::parse(url).map_err(|_| "that is not a web address".to_string())?;
    for _ in 0..=MAX_REDIRECTS {
        if !matches!(url.scheme(), "http" | "https") {
            return Err("only http and https addresses can be downloaded".into());
        }
        let site = url.host_str().unwrap_or("the server").to_string();
        let addrs = links::public_addresses(&url)?;
        let client = Client::builder()
            .connect_timeout(CONNECT_TIMEOUT)
            .timeout(READ_TIMEOUT)
            .user_agent(USER_AGENT)
            .redirect(Policy::none())
            .resolve_to_addrs(url.host_str().unwrap_or(""), &addrs)
            .build()
            .map_err(|_| "could not start a web request".to_string())?;
        let mut request = match method {
            "HEAD" => client.head(url.clone()),
            _ => client.get(url.clone()),
        };
        if method == "PROBE" {
            // The first byte only: it tells the size (Content-Range) and that ranges work.
            request = request.header(header::RANGE, "bytes=0-0");
        } else if from > 0 {
            request = request.header(header::RANGE, format!("bytes={from}-"));
        }
        let res = request.header(header::ACCEPT, "*/*").send().map_err(|err| {
            if err.is_timeout() {
                format!("{site} took too long to answer")
            } else if err.is_connect() {
                format!("{site} could not be reached")
            } else {
                format!("{site} did not answer")
            }
        })?;
        let status = res.status();
        if status.is_redirection() {
            let next = res.headers().get(header::LOCATION).and_then(|v| v.to_str().ok()).and_then(|to| url.join(to).ok());
            url = next.ok_or_else(|| format!("{site} sent the download nowhere"))?;
            continue;
        }
        let headers = res.headers().iter().filter_map(|(k, v)| v.to_str().ok().map(|v| (k.as_str().to_string(), v.to_string()))).collect();
        return Ok(Opened { status: status.as_u16(), final_url: url.to_string(), headers, body: Box::new(res) });
    }
    Err("the address kept sending the download somewhere else".into())
}

#[cfg(unix)]
fn open_tunnel(method: &str, url: &str, from: u64) -> DlResult<Opened> {
    use std::os::unix::net::UnixStream;
    let mut stream = UnixStream::connect(fetch_socket()).map_err(|_| "the Mullvad tunnel is not running on the box".to_string())?;
    let ask = serde_json::to_string(&FetchAsk { method: method.into(), url: url.into(), from }).map_err(|e| e.to_string())?;
    stream.write_all(format!("{ask}\n").as_bytes()).map_err(|_| "the Mullvad tunnel did not answer".to_string())?;
    stream.set_read_timeout(Some(READ_TIMEOUT + CONNECT_TIMEOUT)).ok();
    let mut reader = std::io::BufReader::with_capacity(BUFFER, stream);
    let mut line = String::new();
    reader.read_line(&mut line).map_err(|_| "the Mullvad tunnel did not answer".to_string())?;
    let head: FetchHead = serde_json::from_str(line.trim()).map_err(|_| "the Mullvad tunnel answered oddly".to_string())?;
    if !head.problem.is_empty() {
        return Err(head.problem);
    }
    Ok(Opened { status: head.status, final_url: head.final_url, headers: head.headers.unwrap_or_default(), body: Box::new(reader) })
}

#[cfg(not(unix))]
fn open_tunnel(_method: &str, _url: &str, _from: u64) -> DlResult<Opened> {
    Err("the Mullvad tunnel runs only on a Linux box".into())
}

fn read_capped(mut body: Box<dyn Read + Send>, max: u64) -> DlResult<Vec<u8>> {
    let mut bytes = Vec::new();
    body.as_mut().take(max + 1).read_to_end(&mut bytes).map_err(|_| "the server stopped part way".to_string())?;
    if bytes.len() as u64 > max {
        return Err("bigger than expected".into());
    }
    Ok(bytes)
}

/// "attachment; filename=\"a b.mp4\"; filename*=UTF-8''a%20b.mp4" -> "a b.mp4"
pub fn disposition_name(value: &str) -> Option<String> {
    let starred = value.split(';').map(str::trim).find_map(|p| p.strip_prefix("filename*=")).map(|v| decode(v.rsplit("''").next().unwrap_or(v).trim_matches('"')));
    let plain = value.split(';').map(str::trim).find_map(|p| p.strip_prefix("filename=")).map(|v| v.trim_matches('"').to_string());
    starred.or(plain).filter(|n| !n.is_empty()).map(|n| safe_name(&n))
}

/// The whole size of a file from a 206's Content-Range ("bytes 0-0/1048576").
fn range_total(value: &str) -> Option<u64> {
    value.rsplit('/').next()?.trim().parse().ok()
}

// ---------------------------------------------------------------------------------------
// Asking the server: `check`
// ---------------------------------------------------------------------------------------

/// Asks the server about an address without downloading the file.
pub fn check(text: &str, route: Route, speeds: &Speeds) -> Look {
    let mut l = look(text, speeds);
    if !l.problem.is_empty() {
        return l;
    }
    l.checked = true;
    // HEAD first; servers that refuse it are asked for the first byte instead.
    let head = open(route, "HEAD", text, 0).ok().filter(|o| (200..300).contains(&o.status));
    let answer = match head {
        Some(answer) => Ok(answer),
        None => open(route, "PROBE", text, 0).map(|mut o| {
            // One byte is asked for; at most one is read, and the rest of the line is dropped.
            let _ = (&mut o.body).take(1).read(&mut [0u8; 1]);
            o
        }),
    };
    match answer {
        Ok(o) => {
            if !(200..300).contains(&o.status) {
                l.problem = match o.status {
                    401 | 403 => format!("The server will not hand this file to the box ({}).", o.status),
                    404 | 410 => format!("The server says the file is not there ({}).", o.status),
                    429 => "The server says the box asked too often (429). Try again later.".into(),
                    code => format!("The server answered with an error ({code})."),
                };
            }
            l.final_url = o.final_url.clone();
            l.mime = o.header("content-type").unwrap_or("").split(';').next().unwrap_or("").trim().to_string();
            l.modified = o.header("last-modified").unwrap_or("").to_string();
            let ranged = o.status == 206;
            l.resumable = Some(ranged || o.header("accept-ranges").is_some_and(|v| v.contains("bytes")));
            let size = if ranged { o.header("content-range").and_then(range_total) } else { o.header("content-length").and_then(|v| v.parse().ok()) };
            if let Some(size) = size.filter(|s| *s > 0) {
                l.size = Some(size);
                l.size_from = "server".into();
            }
            if let Some(name) = o.header("content-disposition").and_then(disposition_name) {
                l.name = name;
                l.ext = Path::new(&l.name).extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default();
                l.kind = kind_of(&l.ext).into();
            }
            if l.mime.contains("text/html") && l.kind != "page" {
                l.notes.push("The server answers with a web page, not the file: it may want a browser or a sign-in.".into());
            }
            if let Ok(final_url) = Url::parse(&l.final_url) {
                let final_host = final_url.host_str().unwrap_or("").trim_start_matches("www.");
                if !final_host.is_empty() && final_host != l.host {
                    l.notes.push(format!("The file is served from {final_host}."));
                }
            }
        }
        Err(problem) => l.problem = format!("The server could not be asked: {problem}."),
    }
    if l.kind == "torrent" && l.problem.is_empty() {
        if let Ok(o) = open(route, "GET", text, 0) {
            if let Ok(bytes) = read_capped(o.body, MAX_TORRENT) {
                torrent_files(&bytes, &mut l);
            }
        }
    }
    archive_options(route, &mut l);
    speeds.fill(&mut l);
    l
}

/// The Internet Archive's own list of an item's files, as the formats to choose from.
fn archive_options(route: Route, l: &mut Look) {
    if l.site != "Internet Archive" {
        return;
    }
    let Ok(url) = Url::parse(&l.url) else { return };
    let parts: Vec<String> = url.path_segments().map(|s| s.map(decode).collect()).unwrap_or_default();
    if parts.first().map(String::as_str) != Some("download") || parts.len() < 2 {
        return;
    }
    let item = &parts[1];
    let Ok(o) = open(route, "GET", &format!("https://archive.org/metadata/{item}"), 0) else { return };
    let Ok(bytes) = read_capped(o.body, MAX_METADATA) else { return };
    let Ok(meta) = serde_json::from_slice::<serde_json::Value>(&bytes) else { return };
    let files = meta.get("files").and_then(|f| f.as_array()).cloned().unwrap_or_default();
    let mut options: Vec<Choice> = files
        .iter()
        .filter_map(|f| {
            let name = f.get("name")?.as_str()?.to_string();
            let format = f.get("format").and_then(|v| v.as_str()).unwrap_or("").to_string();
            let size = f.get("size").and_then(|v| v.as_str().and_then(|s| s.parse().ok()).or_else(|| v.as_u64()));
            let skip = name.ends_with("_meta.xml") || name.ends_with("_files.xml") || name.ends_with("_meta.sqlite") || name.ends_with(".sqlite") || format == "Metadata";
            (!skip).then(|| Choice { url: format!("https://archive.org/download/{item}/{}", encode_path(&name)), name, size, format })
        })
        .collect();
    options.sort_by(|a, b| b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0)));
    if parts.len() > 2 {
        let mine = parts[2..].join("/");
        if let Some(found) = options.iter().find(|c| c.name == mine) {
            if l.size.is_none() {
                l.size = found.size;
                l.size_from = "archive.org".into();
            }
            if !found.format.is_empty() {
                l.notes.push(format!("The Archive calls this format \u{201c}{}\u{201d}.", found.format));
            }
        }
    }
    l.files_total = options.len();
    options.truncate(60);
    l.options = options;
}

fn encode_path(name: &str) -> String {
    name.split('/').map(|part| part.bytes().map(|b| if b.is_ascii_alphanumeric() || b"-._~".contains(&b) { (b as char).to_string() } else { format!("%{b:02X}") }).collect::<String>()).collect::<Vec<_>>().join("/")
}

// ---- A tiny bencode reader: only what a .torrent's "info" needs ----

enum Ben {
    Int(i64),
    Bytes(Vec<u8>),
    List(Vec<Ben>),
    Dict(Vec<(Vec<u8>, Ben)>),
}

fn ben(bytes: &[u8], at: &mut usize, depth: u32) -> Option<Ben> {
    if depth > 64 {
        return None;
    }
    match *bytes.get(*at)? {
        b'i' => {
            let end = bytes[*at..].iter().position(|&b| b == b'e')? + *at;
            let value = std::str::from_utf8(&bytes[*at + 1..end]).ok()?.parse().ok()?;
            *at = end + 1;
            Some(Ben::Int(value))
        }
        b'l' => {
            *at += 1;
            let mut list = Vec::new();
            while *bytes.get(*at)? != b'e' {
                list.push(ben(bytes, at, depth + 1)?);
            }
            *at += 1;
            Some(Ben::List(list))
        }
        b'd' => {
            *at += 1;
            let mut dict = Vec::new();
            while *bytes.get(*at)? != b'e' {
                let Ben::Bytes(key) = ben(bytes, at, depth + 1)? else { return None };
                dict.push((key, ben(bytes, at, depth + 1)?));
            }
            *at += 1;
            Some(Ben::Dict(dict))
        }
        b'0'..=b'9' => {
            let colon = bytes[*at..].iter().position(|&b| b == b':')? + *at;
            let len: usize = std::str::from_utf8(&bytes[*at..colon]).ok()?.parse().ok()?;
            let start = colon + 1;
            let end = start.checked_add(len)?;
            let value = bytes.get(start..end)?.to_vec();
            *at = end;
            Some(Ben::Bytes(value))
        }
        _ => None,
    }
}

fn get<'a>(dict: &'a Ben, key: &str) -> Option<&'a Ben> {
    let Ben::Dict(entries) = dict else { return None };
    entries.iter().find(|(k, _)| k == key.as_bytes()).map(|(_, v)| v)
}

fn text_of(value: Option<&Ben>) -> String {
    match value {
        Some(Ben::Bytes(b)) => String::from_utf8_lossy(b).into_owned(),
        _ => String::new(),
    }
}

/// What a .torrent holds: its name, its files and their sizes.
pub fn torrent_files(bytes: &[u8], l: &mut Look) {
    let mut at = 0;
    let Some(root) = ben(bytes, &mut at, 0) else {
        l.notes.push("The torrent file could not be read.".into());
        return;
    };
    let Some(info) = get(&root, "info") else { return };
    let name = text_of(get(info, "name"));
    let mut files = Vec::new();
    match get(info, "files") {
        Some(Ben::List(list)) => {
            for f in list {
                let size = match get(f, "length") {
                    Some(Ben::Int(n)) => Some(*n as u64),
                    _ => None,
                };
                let path = match get(f, "path") {
                    Some(Ben::List(parts)) => parts.iter().map(|p| text_of(Some(p))).collect::<Vec<_>>().join("/"),
                    _ => String::new(),
                };
                files.push(Choice { name: path, url: String::new(), size, format: String::new() });
            }
        }
        _ => {
            let size = match get(info, "length") {
                Some(Ben::Int(n)) => Some(*n as u64),
                _ => None,
            };
            files.push(Choice { name: name.clone(), url: String::new(), size, format: String::new() });
        }
    }
    let total: u64 = files.iter().filter_map(|f| f.size).sum();
    l.notes.push(format!("The torrent holds \u{201c}{name}\u{201d}: {} file{}.", files.len(), if files.len() == 1 { "" } else { "s" }));
    if total > 0 {
        l.notes.push(format!("What the torrent holds comes to {} in all; the .torrent itself is small.", human(total)));
    }
    l.files_total = files.len();
    files.sort_by(|a, b| b.size.unwrap_or(0).cmp(&a.size.unwrap_or(0)));
    files.truncate(60);
    l.files = files;
}

pub fn human(bytes: u64) -> String {
    let units = ["bytes", "KB", "MB", "GB", "TB"];
    let mut value = bytes as f64;
    let mut unit = 0;
    while value >= 1024.0 && unit < units.len() - 1 {
        value /= 1024.0;
        unit += 1;
    }
    if unit == 0 { format!("{bytes} bytes") } else { format!("{value:.1} {}", units[unit]) }
}

// ---------------------------------------------------------------------------------------
// Downloads
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct After {
    /// Zip (stored, as it is) each file when it is done.
    #[serde(default)]
    pub archive: bool,
    /// Zip (deflated, smaller) each file when it is done.
    #[serde(default)]
    pub compress: bool,
    /// Convert each song or video to this (mp3, m4a, wav, mp4), beside the original.
    #[serde(default)]
    pub convert: String,
}

#[derive(Serialize, Deserialize, Clone, Copy, Debug, PartialEq, Eq, Default)]
#[serde(rename_all = "lowercase")]
pub enum State {
    #[default]
    Queued,
    Waiting,
    Running,
    Paused,
    Finishing,
    Done,
    Failed,
    Canceled,
}

impl State {
    fn settled(self) -> bool {
        matches!(self, State::Done | State::Failed | State::Canceled)
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Item {
    pub id: String,
    pub url: String,
    pub name: String,
    pub size: Option<u64>,
    pub got: u64,
    pub state: State,
    #[serde(default)]
    pub note: String,
    /// Where it ended up, once it did (a path on the box).
    #[serde(default)]
    pub path: String,
    #[serde(default)]
    pub made: Vec<String>,
    #[serde(default)]
    pub started: u64,
    #[serde(default)]
    pub finished: u64,
    /// Bytes per second just now.
    #[serde(default)]
    pub speed: f64,
    #[serde(default)]
    pub resumable: bool,
    /// The way out actually used (a Mullvad download that fell back says home).
    #[serde(default)]
    pub via: Route,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub created: u64,
    pub person: String,
    pub device: String,
    pub route: Route,
    pub if_down: IfDown,
    /// The folder on the box the files go to.
    pub dest: String,
    /// Zip everything into one file of this name when all are done.
    #[serde(default)]
    pub bundle: String,
    #[serde(default)]
    pub after: After,
    pub items: Vec<Item>,
    #[serde(default)]
    pub state: State,
    #[serde(default)]
    pub note: String,
    #[serde(default)]
    pub finished: u64,
    /// The zip, when everything went into one.
    #[serde(default)]
    pub result: String,
}

impl Job {
    fn work_dir(&self) -> PathBuf {
        let dest = PathBuf::from(&self.dest);
        if self.bundle.is_empty() { dest } else { dest.join(format!(".castle-download-{}", self.id)) }
    }
}

/// What a person asks for when they press Download.
#[derive(Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Ask {
    pub urls: Vec<String>,
    /// The folder, already checked to take new files (main.rs does that with the folder rules).
    #[serde(default)]
    pub dest: String,
    #[serde(default)]
    pub route: Route,
    #[serde(default)]
    pub if_down: IfDown,
    #[serde(default)]
    pub bundle: String,
    #[serde(default)]
    pub after: After,
    /// Names chosen in the app, by address, where the box's guess is not wanted.
    #[serde(default)]
    pub names: HashMap<String, String>,
}

/// What the app shows: every download, the tunnel, and the speeds that make the times.
#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub jobs: Vec<Job>,
    pub tunnel: Tunnel,
    pub speeds: Speeds,
    pub convert: bool,
    pub version: u64,
    /// Where the caller's downloads go unless they choose (their open Downloads folder).
    pub default_dest: String,
}

/// A running item's controls: 0 go on, 1 pause, 2 cancel.
type Control = Arc<AtomicU8>;
const GO: u8 = 0;
const PAUSE: u8 = 1;
const CANCEL: u8 = 2;

pub struct Downloads {
    dir: PathBuf,
    jobs: Mutex<Vec<Job>>,
    speeds: Mutex<Speeds>,
    controls: Mutex<HashMap<String, Control>>,
    changed: tokio::sync::watch::Sender<u64>,
    global: Arc<Global>,
    /// Every file that came in, or did not, goes into the transfer history (transfers.rs).
    transfers: Arc<Transfers>,
    ffmpeg: Option<(PathBuf, PathBuf)>,
}

#[derive(Serialize, Deserialize, Default)]
struct Saved {
    jobs: Vec<Job>,
}

impl Downloads {
    pub fn open(dir: PathBuf, global: Arc<Global>, transfers: Arc<Transfers>, ffmpeg: Option<(PathBuf, PathBuf)>) -> Arc<Self> {
        let _ = std::fs::create_dir_all(dir.join("later"));
        let mut saved: Saved = std::fs::read_to_string(dir.join("jobs.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        // Anything that was moving when Castle stopped picks up where it was.
        for job in &mut saved.jobs {
            for item in &mut job.items {
                if matches!(item.state, State::Running | State::Waiting) {
                    item.state = State::Queued;
                    item.speed = 0.0;
                }
            }
            if job.state == State::Running || job.state == State::Finishing {
                job.state = State::Queued;
            }
        }
        let speeds = std::fs::read_to_string(dir.join("speeds.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let (changed, _) = tokio::sync::watch::channel(0);
        let me = Arc::new(Self { dir, jobs: Mutex::new(saved.jobs), speeds: Mutex::new(speeds), controls: Mutex::default(), changed, global, transfers, ffmpeg });
        let runner = me.clone();
        std::thread::Builder::new().name("downloads".into()).spawn(move || runner.run()).ok();
        me
    }

    pub fn speeds(&self) -> Speeds {
        self.speeds.lock().map(|s| s.clone()).unwrap_or_default()
    }

    pub fn subscribe(&self) -> tokio::sync::watch::Receiver<u64> {
        self.changed.subscribe()
    }

    fn bump(&self) {
        self.changed.send_modify(|v| *v += 1);
    }

    fn save(&self) {
        let Ok(jobs) = self.jobs.lock() else { return };
        let text = serde_json::to_string(&Saved { jobs: jobs.clone() }).unwrap_or_default();
        write_atomic(&self.dir.join("jobs.json"), text.as_bytes());
        drop(jobs);
        if let Ok(speeds) = self.speeds.lock() {
            write_atomic(&self.dir.join("speeds.json"), serde_json::to_string(&*speeds).unwrap_or_default().as_bytes());
        }
    }

    /// Whether a download not yet settled (queued, running, paused, finishing) writes under
    /// `dir`: a move of the storage root waits for it.
    pub fn unsettled_into(&self, dir: &Path) -> bool {
        let jobs = self.jobs.lock().map(|j| j.clone()).unwrap_or_default();
        let real_dir = crate::host::Host::real(dir);
        jobs.iter().any(|j| {
            let dest = Path::new(&j.dest);
            // As named, and where it really leads (a /home link into the root).
            !j.state.settled() && [dest.to_path_buf(), crate::host::Host::real(dest)].iter().any(|d| crate::drives::is_within(d, dir) || crate::drives::is_within(d, &real_dir))
        })
    }

    /// The storage root moved: every download's folder and files under the old root are named
    /// under the new one (`moved` answers a path's new place, None when it did not move), so
    /// a retry, a resume or what is done after lands in the root in use.
    pub fn moved(&self, moved: &dyn Fn(&Path) -> Option<PathBuf>) -> Result<(), String> {
        let swap = |text: &mut String| {
            if let Some(new) = moved(Path::new(text.as_str())) {
                *text = new.to_string_lossy().into_owned();
            }
        };
        let mut jobs = self.jobs.lock().map_err(|_| "downloads are unavailable".to_string())?;
        let mut next = jobs.clone();
        for job in &mut next {
            swap(&mut job.dest);
            for item in &mut job.items {
                swap(&mut item.path);
                item.made.iter_mut().for_each(swap);
            }
        }
        let saved = Saved { jobs: next };
        let raw = serde_json::to_vec(&saved).map_err(|e| e.to_string())?;
        if !crate::write_if_changed(&self.dir.join("jobs.json"), &raw) {
            return Err("the moved download paths could not be saved".into());
        }
        *jobs = saved.jobs;
        self.bump();
        Ok(())
    }

    /// A download as it was kept, for a test.
    #[cfg(test)]
    pub fn keep_for_test(&self, job: Job) {
        self.jobs.lock().unwrap().push(job);
    }

    pub fn overview(&self, person: &str) -> Overview {
        let mut jobs = self.jobs.lock().map(|j| j.clone()).unwrap_or_default();
        jobs.retain(|job| job.person == person);
        jobs.reverse();
        Overview { jobs, tunnel: tunnel(), speeds: self.speeds(), convert: self.ffmpeg.is_some(), version: *self.changed.borrow(), default_dest: String::new() }
    }

    /// Every file still to come in, as the transfer view shows what is moving.
    pub fn moving(&self) -> Vec<LiveRow> {
        let jobs = self.jobs.lock().map(|j| j.clone()).unwrap_or_default();
        jobs.iter()
            .flat_map(|job| {
                job.items.iter().filter(|i| !i.state.settled()).map(move |item| {
                    let place = Path::new(&job.dest).join(&item.name).to_string_lossy().into_owned();
                    LiveRow {
                        id: item.id.clone(),
                        kind: transfers::Kind::Fetch,
                        person: job.person.clone(),
                        device: job.device.clone(),
                        name: item.name.clone(),
                        place: place.clone(),
                        disk: place,
                        from: item.url.clone(),
                        bytes: item.got,
                        size: item.size,
                        batch: if job.items.len() > 1 { job.id.clone() } else { String::new() },
                        batch_name: job.bundle.clone(),
                        started: if item.started > 0 { item.started } else { job.created },
                        mine_only: false,
                    }
                })
            })
            .collect()
    }

    /// Writes one file of a download into the transfer history as it ends.
    fn remember(&self, job: &Job, item: &Item, path: &str, got: u64, outcome: &str, why: &str) {
        let place = if path.is_empty() { Path::new(&job.dest).join(&item.name).to_string_lossy().into_owned() } else { path.to_string() };
        let name = Path::new(&place).file_name().map(|n| n.to_string_lossy().into_owned()).unwrap_or_else(|| item.name.clone());
        let start = transfers::Start {
            person: job.person.clone(),
            device: job.device.clone(),
            name,
            place: place.clone(),
            disk: place,
            from: item.url.clone(),
            size: item.size,
            batch: if job.items.len() > 1 { job.id.clone() } else { String::new() },
            batch_name: job.bundle.clone(),
            mine_only: false,
        };
        self.transfers.record(transfers::Kind::Fetch, start, if item.started > 0 { item.started } else { job.created }, got, outcome, why);
    }

    pub fn look_all(&self, text: &str) -> Vec<Look> {
        let speeds = self.speeds();
        urls_in(text).iter().map(|u| look(u, &speeds)).collect()
    }

    pub fn check(&self, url: &str, route: Route) -> Look {
        check(url, route, &self.speeds())
    }

    /// Measures a way out with a 10 MB test file, which is thrown away. Bytes per second.
    pub fn speed_test(&self, route: Route) -> DlResult<f64> {
        let started = Instant::now();
        let o = open(route, "GET", SPEED_TEST_URL, 0)?;
        if o.status != 200 {
            return Err(format!("the test server answered {}", o.status));
        }
        let read = std::io::copy(&mut o.body.take(SPEED_TEST_BYTES), &mut std::io::sink()).map_err(|_| "the test stopped part way".to_string())?;
        let speed = read as f64 / started.elapsed().as_secs_f64().max(0.001);
        if let Ok(mut s) = self.speeds.lock() {
            s.learn(route, speed);
        }
        self.save();
        self.bump();
        Ok(speed)
    }

    /// Starts a download of one address or many. `dest` must already be checked.
    pub fn start(&self, ask: Ask, person: &str, device: &str) -> DlResult<Job> {
        let urls: Vec<String> = ask.urls.iter().flat_map(|u| urls_in(u)).collect();
        if urls.is_empty() {
            return Err("there is no address to download".into());
        }
        if urls.len() > MAX_URLS {
            return Err(format!("at most {MAX_URLS} addresses at once"));
        }
        if ask.dest.is_empty() {
            return Err("choose where on the box the files go".into());
        }
        if !ask.after.convert.is_empty() && !CONVERT_TO.contains(&ask.after.convert.as_str()) {
            return Err("that conversion is not one the box makes".into());
        }
        let speeds = self.speeds();
        let mut taken = std::collections::HashSet::new();
        let mut items = Vec::new();
        for url in &urls {
            let l = look(url, &speeds);
            if !l.problem.is_empty() {
                return Err(format!("{url}: {}", l.problem));
            }
            let mut name = ask.names.get(url).map(|n| safe_name(n)).unwrap_or(l.name);
            // Two files of one name in one download each keep theirs.
            let mut n = 2;
            let stem = name.clone();
            while !taken.insert(name.to_ascii_lowercase()) {
                let path = Path::new(&stem);
                let base = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
                name = match path.extension() {
                    Some(ext) => format!("{base} ({n}).{}", ext.to_string_lossy()),
                    None => format!("{base} ({n})"),
                };
                n += 1;
            }
            items.push(Item { id: random_id(), url: url.clone(), name, size: l.size.filter(|_| l.size_from != "name"), via: ask.route, ..Item::default() });
        }
        let bundle = if ask.bundle.trim().is_empty() {
            String::new()
        } else {
            let name = safe_name(ask.bundle.trim());
            if name.to_ascii_lowercase().ends_with(".zip") { name } else { format!("{name}.zip") }
        };
        let job = Job {
            id: random_id(),
            created: now_ms(),
            person: person.into(),
            device: device.into(),
            route: ask.route,
            if_down: ask.if_down,
            dest: ask.dest.clone(),
            bundle,
            after: ask.after.clone(),
            items,
            ..Job::default()
        };
        std::fs::create_dir_all(job.work_dir()).map_err(|e| format!("the folder could not be used: {e}"))?;
        let way = match job.route {
            Route::Home => "over the home connection".to_string(),
            Route::Mullvad if job.if_down == IfDown::Home => "through Mullvad (home connection if Mullvad is down)".to_string(),
            Route::Mullvad => "through Mullvad only".to_string(),
        };
        let names: Vec<&str> = job.items.iter().map(|i| i.name.as_str()).take(5).collect();
        let more = if job.items.len() > 5 { format!(" and {} more", job.items.len() - 5) } else { String::new() };
        self.global.note(
            "download.started",
            &format!("{} started {} into {}, {way}: {}{more}.", who(&job), count(job.items.len()), job.dest, names.join(", ")),
        );
        if let Ok(mut jobs) = self.jobs.lock() {
            jobs.push(job.clone());
            let len = jobs.len();
            if len > MAX_JOBS_KEPT {
                // The oldest settled downloads are forgotten first; their files stay.
                let mut drop_n = len - MAX_JOBS_KEPT;
                jobs.retain(|j| {
                    if drop_n > 0 && j.state.settled() {
                        drop_n -= 1;
                        false
                    } else {
                        true
                    }
                });
            }
        }
        self.save();
        self.bump();
        Ok(job)
    }

    /// pause, resume, cancel, retry, remove (forget a settled download), or after-actions on
    /// a finished item: archive, compress, convert.
    pub fn act(&self, job_id: &str, item_id: &str, action: &str, to: &str) -> DlResult<()> {
        let targets: Vec<String> = {
            let jobs = self.jobs.lock().map_err(|_| "busy")?;
            let job = jobs.iter().find(|j| j.id == job_id).ok_or("that download is not here")?;
            job.items.iter().filter(|i| item_id.is_empty() || i.id == item_id).map(|i| i.id.clone()).collect()
        };
        match action {
            "pause" | "cancel" => {
                let signal = if action == "pause" { PAUSE } else { CANCEL };
                if let Ok(controls) = self.controls.lock() {
                    for id in &targets {
                        if let Some(c) = controls.get(id) {
                            c.store(signal, Ordering::SeqCst);
                        }
                    }
                }
                self.edit(job_id, |job| {
                    for item in job.items.iter_mut().filter(|i| targets.contains(&i.id) && !i.state.settled()) {
                        if item.state != State::Running {
                            item.state = if signal == PAUSE { State::Paused } else { State::Canceled };
                        }
                    }
                });
                if action == "cancel" {
                    self.global.note("download.canceled", &format!("Canceled: {}.", self.names(job_id, &targets)));
                }
            }
            "resume" | "retry" => self.edit(job_id, |job| {
                for item in job.items.iter_mut().filter(|i| targets.contains(&i.id)) {
                    if matches!(item.state, State::Paused | State::Failed | State::Canceled) {
                        item.state = State::Queued;
                        item.note.clear();
                    }
                }
                if job.state.settled() || job.state == State::Paused {
                    job.state = State::Queued;
                    job.note.clear();
                }
            }),
            "remove" => {
                let mut jobs = self.jobs.lock().map_err(|_| "busy")?;
                let job = jobs.iter().find(|j| j.id == job_id).ok_or("that download is not here")?;
                if !job.items.iter().all(|i| i.state.settled() || i.state == State::Paused) {
                    return Err("pause or cancel it first".into());
                }
                // A canceled or paused download's unfinished parts go; finished files stay.
                for item in &job.items {
                    if item.state != State::Done {
                        let _ = std::fs::remove_file(part_path(&job.work_dir(), &item.id));
                    }
                }
                if !job.bundle.is_empty() {
                    let _ = std::fs::remove_dir_all(job.work_dir());
                }
                jobs.retain(|j| j.id != job_id);
            }
            "archive" | "compress" | "convert" => {
                let item_id = targets.first().cloned().ok_or("which file?")?;
                let path = {
                    let jobs = self.jobs.lock().map_err(|_| "busy")?;
                    let item = jobs.iter().find(|j| j.id == job_id).and_then(|j| j.items.iter().find(|i| i.id == item_id)).ok_or("that file is not here")?;
                    if item.state != State::Done || item.path.is_empty() {
                        return Err("that file is not downloaded yet".into());
                    }
                    PathBuf::from(&item.path)
                };
                let made = match action {
                    "convert" => self.convert(&path, to)?,
                    _ => zip_one(&path, action == "compress")?,
                };
                self.edit(job_id, |job| {
                    if let Some(item) = job.items.iter_mut().find(|i| i.id == item_id) {
                        if action != "convert" {
                            item.path = made.to_string_lossy().into();
                        }
                        item.made.push(made.to_string_lossy().into());
                    }
                });
            }
            _ => return Err("the box does not know that".into()),
        }
        self.save();
        self.bump();
        Ok(())
    }

    fn names(&self, job_id: &str, ids: &[String]) -> String {
        let jobs = self.jobs.lock().map(|j| j.clone()).unwrap_or_default();
        jobs.iter().find(|j| j.id == job_id).map(|j| j.items.iter().filter(|i| ids.contains(&i.id)).map(|i| i.name.clone()).collect::<Vec<_>>().join(", ")).unwrap_or_default()
    }

    fn edit(&self, job_id: &str, change: impl FnOnce(&mut Job)) {
        if let Ok(mut jobs) = self.jobs.lock() {
            if let Some(job) = jobs.iter_mut().find(|j| j.id == job_id) {
                change(job);
            }
        }
    }

    fn edit_item(&self, job_id: &str, item_id: &str, change: impl FnOnce(&mut Item)) {
        self.edit(job_id, |job| {
            if let Some(item) = job.items.iter_mut().find(|i| i.id == item_id) {
                change(item);
            }
        });
    }

    /// The box's download loop: starts what waits, as long as fewer than MAX_PARALLEL run,
    /// and finishes downloads whose files are all in.
    fn run(self: Arc<Self>) {
        let mut last_save = Instant::now();
        loop {
            std::thread::sleep(TICK);
            let (to_start, to_finish) = {
                let Ok(mut jobs) = self.jobs.lock() else { continue };
                let running = jobs.iter().flat_map(|j| &j.items).filter(|i| i.state == State::Running).count();
                let mut start = Vec::new();
                let mut room = MAX_PARALLEL.saturating_sub(running);
                for job in jobs.iter_mut() {
                    for item in job.items.iter_mut() {
                        if room > 0 && item.state == State::Queued {
                            item.state = State::Running;
                            item.note.clear();
                            start.push((job.id.clone(), item.id.clone()));
                            room -= 1;
                        }
                    }
                }
                let mut finish = Vec::new();
                for job in jobs.iter_mut() {
                    if !job.state.settled() && job.state != State::Finishing && !job.items.is_empty() && job.items.iter().all(|i| i.state.settled()) {
                        job.state = State::Finishing;
                        finish.push(job.id.clone());
                    } else if !job.state.settled() && job.state != State::Finishing {
                        let any_running = job.items.iter().any(|i| matches!(i.state, State::Running | State::Waiting));
                        let all_paused = job.items.iter().all(|i| i.state == State::Paused || i.state.settled());
                        job.state = if any_running { State::Running } else if all_paused { State::Paused } else { State::Queued };
                    }
                }
                (start, finish)
            };
            for (job_id, item_id) in to_start {
                let me = self.clone();
                let control: Control = Arc::new(AtomicU8::new(GO));
                if let Ok(mut c) = self.controls.lock() {
                    c.insert(item_id.clone(), control.clone());
                }
                std::thread::Builder::new()
                    .name("download".into())
                    .spawn(move || {
                        me.download(&job_id, &item_id, &control);
                        if let Ok(mut c) = me.controls.lock() {
                            c.remove(&item_id);
                        }
                        me.save();
                        me.bump();
                    })
                    .ok();
            }
            for job_id in to_finish {
                let me = self.clone();
                std::thread::Builder::new().name("download-finish".into()).spawn(move || me.finish(&job_id)).ok();
            }
            let moving = self.jobs.lock().map(|j| j.iter().flat_map(|j| &j.items).any(|i| i.state == State::Running)).unwrap_or(false);
            if moving {
                self.bump();
                if last_save.elapsed() >= SAVE_EVERY {
                    self.save();
                    last_save = Instant::now();
                }
            }
        }
    }

    fn download(&self, job_id: &str, item_id: &str, control: &Control) {
        let Some((job, item)) = self.jobs.lock().ok().and_then(|jobs| {
            let job = jobs.iter().find(|j| j.id == job_id)?.clone();
            let item = job.items.iter().find(|i| i.id == item_id)?.clone();
            Some((job, item))
        }) else {
            return;
        };
        let dir = job.work_dir();
        let part = part_path(&dir, &item.id);
        let mut attempt = 0;
        // Time spent moving bytes only: waiting for Mullvad or between tries does not count.
        let mut moving = Duration::ZERO;
        let mut first_got = None;
        self.edit_item(job_id, item_id, |i| {
            if i.started == 0 {
                i.started = now_ms();
            }
        });
        let outcome: Result<(), (State, String)> = loop {
            // Which way out, now.
            let via = match job.route {
                Route::Home => Route::Home,
                Route::Mullvad if tunnel().up => Route::Mullvad,
                Route::Mullvad if job.if_down == IfDown::Home => Route::Home,
                Route::Mullvad => {
                    self.edit_item(job_id, item_id, |i| {
                        i.state = State::Waiting;
                        i.note = "Waiting for the Mullvad tunnel to be up. Nothing goes out over the home connection.".into();
                        i.speed = 0.0;
                    });
                    self.bump();
                    if !sleep_watching(control, TUNNEL_RECHECK) {
                        break Err(stopped(control));
                    }
                    self.edit_item(job_id, item_id, |i| {
                        i.state = State::Running;
                        i.note.clear();
                    });
                    continue;
                }
            };
            let have = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
            first_got.get_or_insert(have);
            self.edit_item(job_id, item_id, |i| {
                i.via = via;
                i.got = have;
                if via != job.route {
                    i.note = "Mullvad is down: going over the home connection, as chosen.".into();
                }
            });
            let began = Instant::now();
            let went = self.transfer(job_id, item_id, via, &item.url, &part, have, control);
            moving += began.elapsed();
            match went {
                Ok(()) => break Ok(()),
                Err(Stop::Control) => break Err(stopped(control)),
                Err(Stop::Fatal(why)) => break Err((State::Failed, why)),
                Err(Stop::Again(why)) => {
                    attempt += 1;
                    if attempt > RETRIES {
                        break Err((State::Failed, format!("{why} (tried {} times)", attempt)));
                    }
                    self.edit_item(job_id, item_id, |i| {
                        i.note = format!("{why}: trying again ({attempt} of {RETRIES})");
                        i.speed = 0.0;
                    });
                    self.bump();
                    if !sleep_watching(control, Duration::from_secs(2u64.pow(attempt.min(5)))) {
                        break Err(stopped(control));
                    }
                }
            }
        };
        match outcome {
            Ok(()) => {
                let final_name = crate::free_name(&dir, &item.name);
                let target = dir.join(&final_name);
                let moved = std::fs::rename(&part, &target);
                let got = std::fs::metadata(&target).map(|m| m.len()).unwrap_or(0);
                let secs = moving.as_secs_f64().max(0.001);
                let fresh = got.saturating_sub(first_got.unwrap_or(0));
                let via = self.jobs.lock().ok().and_then(|j| j.iter().find(|j| j.id == job_id).and_then(|j| j.items.iter().find(|i| i.id == item_id)).map(|i| i.via)).unwrap_or(job.route);
                if fresh > 1024 * 1024 {
                    if let Ok(mut s) = self.speeds.lock() {
                        s.learn(via, fresh as f64 / secs);
                    }
                }
                match moved {
                    Ok(()) => {
                        self.edit_item(job_id, item_id, |i| {
                            i.state = State::Done;
                            i.got = got;
                            i.size = Some(got);
                            i.finished = now_ms();
                            i.speed = 0.0;
                            i.path = target.to_string_lossy().into();
                            i.note.clear();
                        });
                        self.remember(&job, &item, &target.to_string_lossy(), got, "done", "");
                        if job.bundle.is_empty() {
                            let way = if via == Route::Mullvad { "through Mullvad" } else { "over the home connection" };
                            self.global.note(
                                "download.finished",
                                &format!("{} downloaded {} ({} in {}, {way}) into {}.", who(&job), final_name, human(got), duration(secs), job.dest),
                            );
                        }
                    }
                    Err(e) => self.fail(job_id, item_id, &job, &item.name, &format!("the finished file could not take its name: {e}")),
                }
            }
            Err((State::Failed, why)) => self.fail(job_id, item_id, &job, &item.name, &why),
            Err((state, _)) => {
                if state == State::Canceled {
                    let got = std::fs::metadata(&part).map(|m| m.len()).unwrap_or(0);
                    self.remember(&job, &item, "", got, "stopped", "canceled");
                }
                self.edit_item(job_id, item_id, |i| {
                    i.state = state;
                    i.speed = 0.0;
                    if state == State::Canceled {
                        let _ = std::fs::remove_file(&part);
                        i.got = 0;
                    }
                })
            }
        }
    }

    fn fail(&self, job_id: &str, item_id: &str, job: &Job, name: &str, why: &str) {
        self.edit_item(job_id, item_id, |i| {
            i.state = State::Failed;
            i.note = why.to_string();
            i.speed = 0.0;
        });
        self.global.note("download.failed", &format!("{}: {name} failed: {why}.", who(job)));
        if let Some(item) = job.items.iter().find(|i| i.id == item_id) {
            self.remember(job, item, "", item.got, "failed", why);
        }
    }

    #[allow(clippy::too_many_arguments)]
    fn transfer(&self, job_id: &str, item_id: &str, via: Route, url: &str, part: &Path, have: u64, control: &Control) -> Result<(), Stop> {
        let opened = open(via, "GET", url, have).map_err(Stop::Again)?;
        let mut from = have;
        match opened.status {
            206 => {}
            200 => from = 0, // the server sends it all again: start over
            416 if have > 0 => return Ok(()), // nothing left to send: it was all here
            401 | 403 => return Err(Stop::Fatal(format!("the server will not hand this file to the box ({})", opened.status))),
            404 | 410 => return Err(Stop::Fatal(format!("the server says the file is not there ({})", opened.status))),
            429 | 500..=599 => return Err(Stop::Again(format!("the server is busy ({})", opened.status))),
            code => return Err(Stop::Fatal(format!("the server answered {code}"))),
        }
        let total = if opened.status == 206 {
            opened.header("content-range").and_then(range_total)
        } else {
            opened.header("content-length").and_then(|v| v.parse().ok())
        };
        let resumable = opened.status == 206 || opened.header("accept-ranges").is_some_and(|v| v.contains("bytes"));
        if opened.header("content-type").is_some_and(|t| t.contains("text/html")) && !url.contains(".htm") {
            // Worth saying, not worth stopping for: some file hosts label files oddly.
            self.edit_item(job_id, item_id, |i| i.note = "The server labels this a web page; it may want a browser or a sign-in.".into());
        }
        self.edit_item(job_id, item_id, |i| {
            i.size = total.or(i.size);
            i.resumable = resumable;
            i.got = from;
        });
        let dir = part.parent().unwrap_or(Path::new("."));
        if let Some(why) = too_full(dir, total.unwrap_or(0).saturating_sub(from)) {
            return Err(Stop::Fatal(why));
        }
        let mut file = std::fs::OpenOptions::new()
            .create(true)
            .write(true)
            .truncate(from == 0)
            .append(from > 0)
            .open(part)
            .map_err(|e| Stop::Fatal(format!("the file could not be written: {e}")))?;
        let mut body = opened.body;
        let mut buf = vec![0u8; BUFFER];
        let mut got = from;
        let mut window: VecDeque<(Instant, u64)> = VecDeque::new();
        let mut last_tell = Instant::now();
        loop {
            match control.load(Ordering::SeqCst) {
                GO => {}
                _ => {
                    let _ = file.flush();
                    return Err(Stop::Control);
                }
            }
            let n = match body.read(&mut buf) {
                Ok(0) => break,
                Ok(n) => n,
                Err(_) => {
                    let _ = file.flush();
                    return Err(Stop::Again("the line dropped".into()));
                }
            };
            file.write_all(&buf[..n]).map_err(|e| Stop::Fatal(format!("the file could not be written: {e}")))?;
            got += n as u64;
            if got / FREE_CHECK_EVERY != (got - n as u64) / FREE_CHECK_EVERY {
                if let Some(why) = too_full(dir, 0) {
                    let _ = file.flush();
                    return Err(Stop::Fatal(why));
                }
            }
            if last_tell.elapsed() >= TICK {
                let now = Instant::now();
                window.push_back((now, got));
                while window.len() > 8 {
                    window.pop_front();
                }
                let speed = match (window.front(), window.back()) {
                    (Some((t0, g0)), Some((t1, g1))) if t1 > t0 => (g1 - g0) as f64 / (*t1 - *t0).as_secs_f64(),
                    _ => 0.0,
                };
                self.edit_item(job_id, item_id, |i| {
                    i.got = got;
                    i.speed = speed;
                });
                last_tell = now;
            }
        }
        file.flush().map_err(|e| Stop::Fatal(format!("the file could not be written: {e}")))?;
        drop(file);
        if let Some(total) = total {
            if got < total {
                return Err(Stop::Again(format!("the server stopped at {} of {}", human(got), human(total))));
            }
        }
        self.edit_item(job_id, item_id, |i| i.got = got);
        Ok(())
    }

    /// Everything in: the zip of all of it, or each file's own after-steps, then the log.
    fn finish(&self, job_id: &str) {
        let Some(job) = self.jobs.lock().ok().and_then(|j| j.iter().find(|j| j.id == job_id).cloned()) else { return };
        let done: Vec<&Item> = job.items.iter().filter(|i| i.state == State::Done).collect();
        let mut problems = Vec::new();
        let mut result = String::new();
        if !job.bundle.is_empty() && !done.is_empty() {
            let dest = PathBuf::from(&job.dest);
            let name = crate::free_name(&dest, &job.bundle);
            let files: Vec<PathBuf> = done.iter().map(|i| PathBuf::from(&i.path)).collect();
            match zip_many(&files, &dest.join(&name), job.after.compress) {
                Ok(path) => {
                    let _ = std::fs::remove_dir_all(job.work_dir());
                    result = path.to_string_lossy().into();
                    let total = std::fs::metadata(&path).map(|m| m.len()).unwrap_or(0);
                    self.global.note("download.finished", &format!("{} downloaded {} into one zip, {} ({}), in {}.", who(&job), count(done.len()), name, human(total), job.dest));
                }
                Err(e) => problems.push(format!("the zip of everything could not be made: {e}")),
            }
        } else {
            for item in &done {
                let mut path = PathBuf::from(&item.path);
                let mut made = Vec::new();
                if !job.after.convert.is_empty() && matches!(kind_of(&ext_of(&path)), "video" | "audio") {
                    match self.convert(&path, &job.after.convert) {
                        Ok(out) => made.push(out.to_string_lossy().to_string()),
                        Err(e) => problems.push(format!("{}: {e}", item.name)),
                    }
                }
                if job.after.archive || job.after.compress {
                    match zip_one(&path, job.after.compress) {
                        Ok(out) => {
                            path = out;
                            made.push(path.to_string_lossy().to_string());
                        }
                        Err(e) => problems.push(format!("{}: {e}", item.name)),
                    }
                }
                if !made.is_empty() {
                    let id = item.id.clone();
                    let new_path = path.to_string_lossy().to_string();
                    self.edit_item(job_id, &id, |i| {
                        i.path = new_path;
                        i.made.extend(made);
                    });
                }
            }
        }
        let failed = job.items.iter().filter(|i| i.state == State::Failed).count();
        self.edit(job_id, |j| {
            j.state = if j.items.iter().all(|i| i.state == State::Canceled) {
                State::Canceled
            } else if failed > 0 && failed == j.items.len() {
                State::Failed
            } else {
                State::Done
            };
            j.finished = now_ms();
            j.result = result;
            j.note = problems.join("; ");
        });
        self.save();
        self.bump();
    }

    /// Converts a song or a video with the box's ffmpeg. The original stays.
    fn convert(&self, path: &Path, to: &str) -> DlResult<PathBuf> {
        if !CONVERT_TO.contains(&to) {
            return Err("that conversion is not one the box makes".into());
        }
        let (ffmpeg, ffprobe) = self.ffmpeg.clone().ok_or("converting needs ffmpeg on the box")?;
        let dir = path.parent().ok_or("no folder")?;
        let stem = path.file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_else(|| "converted".into());
        let out = dir.join(crate::free_name(dir, &format!("{stem}.{to}")));
        let has_video = has_video(&ffprobe, path);
        let mut cmd = crate::service_paths::command(ffmpeg);
        cmd.args(["-hide_banner", "-loglevel", "error", "-nostdin", "-y"]);
        match to {
            "mp4" if !has_video => {
                // A song becomes a video of a black picture with the song, which every player plays.
                cmd.args(["-f", "lavfi", "-i", "color=c=black:s=1280x720:r=2", "-i"]).arg(path);
                cmd.args(["-shortest", "-map", "0:v", "-map", "1:a", "-c:v", "libx264", "-tune", "stillimage", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "192k", "-movflags", "+faststart"]);
            }
            "mp4" => {
                cmd.arg("-i").arg(path);
                cmd.args(["-c:v", "libx264", "-preset", "veryfast", "-crf", "22", "-pix_fmt", "yuv420p", "-c:a", "aac", "-b:a", "160k", "-movflags", "+faststart"]);
            }
            "mp3" => {
                cmd.arg("-i").arg(path);
                cmd.args(["-vn", "-c:a", "libmp3lame", "-q:a", "2"]);
            }
            "m4a" => {
                cmd.arg("-i").arg(path);
                cmd.args(["-vn", "-c:a", "aac", "-b:a", "192k"]);
            }
            _ => {
                cmd.arg("-i").arg(path);
                cmd.args(["-vn", "-c:a", "pcm_s16le"]);
            }
        }
        cmd.arg(&out);
        cmd.stdin(std::process::Stdio::null()).stdout(std::process::Stdio::null()).stderr(std::process::Stdio::piped());
        let done = cmd.output().map_err(|_| "ffmpeg could not be started".to_string())?;
        if !done.status.success() {
            let _ = std::fs::remove_file(&out);
            let said = String::from_utf8_lossy(&done.stderr).lines().last().unwrap_or("").chars().take(200).collect::<String>();
            return Err(format!("ffmpeg could not convert it: {said}"));
        }
        Ok(out)
    }

    // ---- Later: notes and links kept for later, never fetched ----

    fn later_file(&self, person: &str) -> PathBuf {
        self.dir.join("later").join(format!("{}.json", safe_name(person)))
    }

    pub fn later(&self, person: &str) -> Vec<LaterView> {
        let speeds = self.speeds();
        let list: Vec<Later> = std::fs::read_to_string(self.later_file(person)).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        list.into_iter().rev().map(|l| LaterView { looks: l.urls.iter().map(|u| look(u, &speeds)).collect(), item: l }).collect()
    }

    pub fn later_add(&self, person: &str, text: &str, device: &str) -> DlResult<Later> {
        let text: String = text.trim().chars().take(MAX_NOTE).collect();
        if text.is_empty() {
            return Err("there is nothing to keep".into());
        }
        let path = self.later_file(person);
        let mut list: Vec<Later> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        if list.len() >= MAX_LATER {
            return Err("the Later list is full".into());
        }
        let item = Later { id: random_id(), at: now_ms(), urls: urls_in(&text), text, device: device.into(), done: false };
        list.push(item.clone());
        write_atomic(&path, serde_json::to_string(&list).unwrap_or_default().as_bytes());
        Ok(item)
    }

    pub fn later_edit(&self, person: &str, id: &str, text: Option<String>, done: Option<bool>, delete: bool) -> DlResult<()> {
        let path = self.later_file(person);
        let mut list: Vec<Later> = std::fs::read_to_string(&path).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let before = list.len();
        if delete {
            list.retain(|l| l.id != id);
            if list.len() == before {
                return Err("that is not in Later".into());
            }
        } else {
            let item = list.iter_mut().find(|l| l.id == id).ok_or("that is not in Later")?;
            if let Some(text) = text {
                item.text = text.trim().chars().take(MAX_NOTE).collect();
                item.urls = urls_in(&item.text);
            }
            if let Some(done) = done {
                item.done = done;
            }
        }
        write_atomic(&path, serde_json::to_string(&list).unwrap_or_default().as_bytes());
        Ok(())
    }
}

#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Later {
    pub id: String,
    pub at: u64,
    pub text: String,
    pub urls: Vec<String>,
    #[serde(default)]
    pub device: String,
    #[serde(default)]
    pub done: bool,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct LaterView {
    #[serde(flatten)]
    pub item: Later,
    /// Read from the addresses alone: nothing was fetched.
    pub looks: Vec<Look>,
}

enum Stop {
    Control,
    Again(String),
    Fatal(String),
}

fn stopped(control: &Control) -> (State, String) {
    if control.load(Ordering::SeqCst) == CANCEL { (State::Canceled, String::new()) } else { (State::Paused, String::new()) }
}

/// Sleeps, waking early to stop. False when told to stop.
fn sleep_watching(control: &Control, total: Duration) -> bool {
    let until = Instant::now() + total;
    while Instant::now() < until {
        if control.load(Ordering::SeqCst) != GO {
            return false;
        }
        std::thread::sleep(Duration::from_millis(200));
    }
    true
}

/// Why a download may not write `more` bytes here, or None when there is room.
fn too_full(dir: &Path, more: u64) -> Option<String> {
    let free = fs4::available_space(dir).ok()?;
    (free < KEEP_FREE.saturating_add(more)).then(|| {
        format!("stopped to keep {} free on this drive ({} left); free some space or choose another folder, then try again", human(KEEP_FREE), human(free))
    })
}

fn part_path(dir: &Path, item: &str) -> PathBuf {
    dir.join(format!(".castle-download-{item}.part"))
}

fn ext_of(path: &Path) -> String {
    path.extension().map(|e| e.to_string_lossy().to_ascii_lowercase()).unwrap_or_default()
}

fn has_video(ffprobe: &Path, file: &Path) -> bool {
    crate::service_paths::command(ffprobe)
        .args(["-v", "error", "-select_streams", "v", "-show_entries", "stream=codec_type", "-of", "csv=p=0"])
        .arg(file)
        .stdin(std::process::Stdio::null())
        .output()
        .map(|o| String::from_utf8_lossy(&o.stdout).contains("video"))
        .unwrap_or(false)
}

fn who(job: &Job) -> String {
    match (job.person.is_empty(), job.device.is_empty()) {
        (true, _) => "Someone".into(),
        (false, true) => job.person.clone(),
        (false, false) => format!("{} ({})", job.person, job.device),
    }
}

fn count(n: usize) -> String {
    if n == 1 { "1 file".into() } else { format!("{n} files") }
}

fn duration(secs: f64) -> String {
    let s = secs.round() as u64;
    if s < 60 {
        format!("{s} s")
    } else if s < 3600 {
        format!("{} min {} s", s / 60, s % 60)
    } else {
        format!("{} h {} min", s / 3600, s / 60 % 60)
    }
}

/// Every web or magnet address in some text, in order, each once.
pub fn urls_in(text: &str) -> Vec<String> {
    let mut found: Vec<String> = Vec::new();
    for word in text.split(|c: char| c.is_whitespace() || c == '<' || c == '>' || c == '"') {
        let word = word.trim_matches(|c: char| matches!(c, '(' | ')' | '[' | ']' | ',' | ';' | '\'' ));
        let start = ["https://", "http://", "magnet:?"].iter().filter_map(|p| word.find(p)).min();
        let Some(start) = start else { continue };
        let url = word[start..].trim_end_matches(['.', ',', ')', '!', '?']).to_string();
        if url.len() > 8 && url.len() <= 4000 && !found.contains(&url) {
            found.push(url);
        }
    }
    found
}

fn write_atomic(path: &Path, bytes: &[u8]) {
    let tmp = path.with_extension("tmp");
    if std::fs::write(&tmp, bytes).is_ok() {
        let _ = std::fs::rename(&tmp, path);
    }
}

/// One file into `<name>.zip` beside it, stored or deflated. The original goes once the zip is made.
pub fn zip_one(path: &Path, deflate: bool) -> DlResult<PathBuf> {
    let dir = path.parent().ok_or("no folder")?;
    let name = path.file_name().map(|n| n.to_string_lossy().to_string()).ok_or("no name")?;
    let out = dir.join(crate::free_name(dir, &format!("{name}.zip")));
    zip_many(&[path.to_path_buf()], &out, deflate)?;
    let _ = std::fs::remove_file(path);
    Ok(out)
}

/// Several files into one zip, each by its own name (a repeated name gets a number).
pub fn zip_many(files: &[PathBuf], out: &Path, deflate: bool) -> DlResult<PathBuf> {
    use zip::write::SimpleFileOptions;
    let part = out.with_extension("zip.part");
    let made = (|| -> std::io::Result<()> {
        let file = std::fs::File::create(&part)?;
        let mut zip = zip::ZipWriter::new(std::io::BufWriter::new(file));
        let method = if deflate { zip::CompressionMethod::Deflated } else { zip::CompressionMethod::Stored };
        let options = SimpleFileOptions::default().compression_method(method).large_file(true);
        let mut used = std::collections::HashSet::new();
        for path in files {
            let mut name = path.file_name().map(|n| n.to_string_lossy().to_string()).unwrap_or_else(|| "file".into());
            let mut n = 2;
            let original = name.clone();
            while !used.insert(name.clone()) {
                name = format!("{n} {original}");
                n += 1;
            }
            zip.start_file(name, options).map_err(|e| std::io::Error::other(e.to_string()))?;
            let mut source = std::fs::File::open(path)?;
            std::io::copy(&mut source, &mut zip)?;
        }
        zip.finish().map_err(|e| std::io::Error::other(e.to_string()))?.flush()?;
        Ok(())
    })();
    match made {
        Ok(()) => {
            std::fs::rename(&part, out).map_err(|e| e.to_string())?;
            Ok(out.to_path_buf())
        }
        Err(e) => {
            let _ = std::fs::remove_file(&part);
            Err(e.to_string())
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn an_address_is_read_with_nothing_sent() {
        let speeds = Speeds { home: Some((128u64 << 20) as f64), mullvad: None };
        let l = look("http://ipv4.download.thinkbroadband.com/1GB.zip", &speeds);
        assert_eq!((l.name.as_str(), l.kind.as_str(), l.size, l.size_from.as_str()), ("1GB.zip", "archive", Some(1 << 30), "name"));
        assert_eq!(l.eta_home, Some(8), "1 GiB at 128 MiB/s");
        assert_eq!(l.eta_mullvad, None, "no Mullvad speed measured yet");
        assert!(!l.checked && l.problem.is_empty());
        assert!(l.notes.iter().any(|n| n.contains("Plain http")));

        let ia = look("https://archive.org/download/danny-phantom-orange-collection/Danny%20Phantom%20Orange%20Collection.ia.mp4", &Speeds::default());
        assert_eq!(ia.name, "Danny Phantom Orange Collection.ia.mp4");
        assert_eq!((ia.site.as_str(), ia.kind.as_str()), ("Internet Archive", "video"));
        assert!(ia.notes.iter().any(|n| n.contains("own copy")), "{:?}", ia.notes);
        let torrent = look("https://archive.org/download/danny-phantom-orange-collection/danny-phantom-orange-collection_archive.torrent", &Speeds::default());
        assert_eq!(torrent.kind, "torrent");
        assert!(torrent.notes.iter().any(|n| n.contains("whole item")));
        let original = look("https://archive.org/download/danny-phantom-orange-collection/Danny%20Phantom%20Orange%20Collection.mp4", &Speeds::default());
        assert!(original.notes.iter().any(|n| n.contains("as it was uploaded")));
    }

    #[test]
    fn sizes_are_read_from_names() {
        assert_eq!(size_in_name("512MB.zip"), Some(512 << 20));
        assert_eq!(size_in_name("ubuntu 4.7 GiB.iso"), Some((4.7 * (1u64 << 30) as f64) as u64));
        assert_eq!(size_in_name("5MB.zip"), Some(5 << 20));
        assert_eq!(size_in_name("mp3 track 2024.mp3"), None);
        assert_eq!(size_in_name("my-mbox-file.txt"), None);
        assert_eq!(size_in_name("x10mbps.txt"), None);
    }

    #[test]
    fn magnet_links_say_their_name_and_size() {
        let (name, size, hash) = magnet("magnet:?xt=urn:btih:ABCDEF0123&dn=Some+Show+S01&xl=1048576").unwrap();
        assert_eq!((name.as_str(), size, hash.as_str()), ("Some Show S01", Some(1_048_576), "ABCDEF0123"));
        let l = look("magnet:?xt=urn:btih:ABCDEF0123&dn=Some+Show+S01&xl=1048576", &Speeds::default());
        assert_eq!((l.kind.as_str(), l.size_from.as_str()), ("magnet", "magnet"));
        assert!(!l.problem.is_empty(), "torrents wait for qBittorrent");
    }

    #[test]
    fn addresses_are_found_in_pasted_text() {
        let text = "watch this (https://www.instagram.com/reel/abc/?igsh=x) and http://a.com/1GB.zip, also https://a.com/1GB.zip.\nmagnet:?xt=urn:btih:ff&dn=x";
        assert_eq!(urls_in(text), ["https://www.instagram.com/reel/abc/?igsh=x", "http://a.com/1GB.zip", "https://a.com/1GB.zip", "magnet:?xt=urn:btih:ff&dn=x"]);
        let reel = look("https://www.instagram.com/reel/abc/", &Speeds::default());
        assert_eq!((reel.site.as_str(), reel.kind.as_str()), ("Instagram", "page"));
    }

    #[test]
    fn names_are_safe_and_decoded() {
        assert_eq!(decode("Danny%20Phantom%2FX"), "Danny Phantom/X");
        assert_eq!(safe_name("../a:b*c?.mp4"), "_a_b_c_.mp4");
        assert_eq!(safe_name("..."), "download");
        assert_eq!(disposition_name("attachment; filename=\"a b.mp4\"; filename*=UTF-8''a%20c.mp4").as_deref(), Some("a c.mp4"));
        assert_eq!(disposition_name("inline; filename=report.pdf").as_deref(), Some("report.pdf"));
        assert_eq!(range_total("bytes 0-0/1048576"), Some(1_048_576));
    }

    #[test]
    fn a_torrent_says_what_it_holds() {
        let t = b"d4:infod5:filesld6:lengthi1000e4:pathl1:a5:b.mp4eed6:lengthi24e4:pathl5:c.txteee4:name4:Showee";
        let mut l = Look::default();
        torrent_files(t, &mut l);
        assert_eq!(l.files_total, 2);
        assert_eq!(l.files[0].name, "a/b.mp4");
        assert_eq!(l.files[0].size, Some(1000));
        assert!(l.notes.iter().any(|n| n.contains("\u{201c}Show\u{201d}")));
        let mut bad = Look::default();
        torrent_files(b"d4:info", &mut bad);
        assert!(bad.files.is_empty());
    }

    #[test]
    fn files_zip_into_one() {
        let dir = std::env::temp_dir().join(format!("castle-dl-zip-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        std::fs::create_dir_all(&dir).unwrap();
        std::fs::write(dir.join("a.txt"), b"hello").unwrap();
        std::fs::write(dir.join("b.txt"), vec![b'x'; 10_000]).unwrap();
        let out = zip_many(&[dir.join("a.txt"), dir.join("b.txt")], &dir.join("all.zip"), true).unwrap();
        let mut archive = zip::ZipArchive::new(std::fs::File::open(&out).unwrap()).unwrap();
        assert_eq!(archive.len(), 2);
        let mut text = String::new();
        archive.by_name("a.txt").unwrap().read_to_string(&mut text).unwrap();
        assert_eq!(text, "hello");
        let one = zip_one(&dir.join("a.txt"), false).unwrap();
        assert!(one.ends_with("a.txt.zip") && !dir.join("a.txt").exists());
        let _ = std::fs::remove_dir_all(&dir);
    }
}

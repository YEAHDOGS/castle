//! Torrents: the box's qBittorrent, sealed into castle-net's Mullvad tunnel, run from Castle.
//!
//! One qBittorrent runs on the box (`castle-torrent.service`, set up by
//! os/tools/castle/box/castle-torrent-install): its own account, which the box's firewall
//! lets out nowhere, not even DNS, and whose only way to the internet is castle-net's SOCKS
//! door into Mullvad. If the tunnel is down, torrents wait; they cannot leak. It has a window
//! on a desktop with no monitor, which the apps show as Screen > Torrents (relay.rs), and a
//! Web API on 127.0.0.1 that this module uses. There is never a second copy: Castle and the
//! window are two ways into the same one.
//!
//! What Castle adds around it:
//!
//! - **Settings** (Torrents > Settings), Castle's own, with the owner's chosen defaults:
//!   upload 100 KiB/s, download unlimited, anonymous mode on, 10,000 connections in all and
//!   per torrent, stop at a share ratio of 0.10. Saved here, pushed to qBittorrent. A change
//!   made in the qBittorrent window is taken in (and said), except the parts that keep the
//!   seal: the proxy, UPnP, local peer discovery and where the Web UI listens are put back.
//! - **Who started it.** A torrent added from Castle carries its person; one added in the
//!   qBittorrent window belongs to whoever was watching that window when it appeared (the
//!   owner if no one was). Notices go to that person only.
//! - **Notices** (`/torrents/notices`): started, the file list arrived, downloaded, done
//!   seeding, stalled, a problem, removed, a tracker removed, the connection limit reached
//!   (with a raised limit to accept in one tap), the tunnel down and back; and live progress
//!   for the phone's progress notification. The apps turn them into notifications.
//! - **The tracker guard.** Every address a torrent would make the box contact (its
//!   trackers, its web seeds, peers named in a magnet) is checked when it is added, and the
//!   trackers and web seeds of every torrent are checked again while it runs, since peers can
//!   hand out new trackers. What fails is removed and said (tracker_verdict): only http,
//!   https and udp; no names or addresses of this computer, the home network, the tailnet or
//!   other private ranges; no user names or passwords in the address; no hidden-service
//!   names; nothing on the owner's own block list. Everything leaves through Mullvad anyway,
//!   so a tracker never learns the home address; the guard is about where the box is sent.
//!
//! On disk: `<vault>/.castle/torrents/settings.json`, `who.json` (each torrent's person),
//! `notices.json` (the last notices, without progress).

use std::{
    collections::{HashMap, HashSet, VecDeque},
    net::IpAddr,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, SystemTime, UNIX_EPOCH},
};

use reqwest::blocking::Client;
use serde::{Deserialize, Serialize};

use crate::{downloads, global::Global, people};

pub type TResult<T> = Result<T, String>;

const DEFAULT_WEBUI: &str = "http://127.0.0.1:8090";
const DEFAULT_KEY_FILE: &str = "/etc/castle/torrent/webui.key";
const DEFAULT_SOCKS_KEY_FILE: &str = "/etc/castle/torrent/socks.key";
const WEBUI_USER: &str = "castle";
/// castle-net's SOCKS door into Mullvad (tunnel/socks.go).
const DOOR_IP: &str = "127.0.0.1";
const DOOR_PORT: u64 = 9050;
/// How often the box looks at qBittorrent while it answers, and while it does not.
const TICK: Duration = Duration::from_secs(4);
const TICK_DOWN: Duration = Duration::from_secs(20);
/// How often every torrent's trackers are read again, besides whenever their number changes.
const TRACKERS_EVERY_MS: u64 = 60_000;
/// How often the sealed settings are compared with what qBittorrent has.
const SETTINGS_EVERY_MS: u64 = 15_000;
/// A download with no one sending for this long is called stalled (once).
const STALLED_AFTER_MS: u64 = 5 * 60_000;
/// The connection-limit notice comes at most this often per torrent.
const CAP_TOLD_EVERY_MS: u64 = 60 * 60_000;
const NOTICES_KEPT: usize = 400;
const NOTICES_TO_A_NEW_WATCHER: usize = 60;
const MAX_TORRENT_FILE: usize = 4 * 1024 * 1024;
const MAX_MAGNET: usize = 16 * 1024;
const MAX_TRACKER_URL: usize = 512;
const MAX_BLOCKED: usize = 2000;
/// qBittorrent takes at most this many connections in its settings.
const MOST_CONNECTIONS: u32 = 65_535;

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

// ---------------------------------------------------------------------------------------
// Settings
// ---------------------------------------------------------------------------------------

/// What the owner chose for torrents (Torrents > Settings). The defaults are theirs.
#[derive(Serialize, Deserialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Settings {
    /// Upload limit in KiB/s; 0 is none.
    pub up_kib: u64,
    /// Download limit in KiB/s; 0 is none.
    pub down_kib: u64,
    pub anonymous: bool,
    /// Connections in all, and for one torrent.
    pub max_connections: u32,
    pub max_per_torrent: u32,
    /// Stop (or remove) a torrent when its share ratio reaches this.
    pub ratio_on: bool,
    pub ratio_limit: f64,
    /// "stop" or "remove" (the files stay).
    pub at_ratio: String,
    /// Check trackers and web seeds, and remove the ones that fail.
    pub tracker_guard: bool,
    /// The owner's own blocked trackers: a host ("tracker.example.com"), every name under a
    /// domain ("*.example.com"), or an address ("203.0.113.7").
    pub blocked: Vec<String>,
    /// Live progress for the phone's progress notification.
    pub progress: bool,
}

impl Default for Settings {
    fn default() -> Self {
        Self {
            up_kib: 100,
            down_kib: 0,
            anonymous: true,
            max_connections: 10_000,
            max_per_torrent: 10_000,
            ratio_on: true,
            ratio_limit: 0.10,
            at_ratio: "stop".into(),
            tracker_guard: true,
            blocked: Vec::new(),
            progress: true,
        }
    }
}

impl Settings {
    fn checked(mut self) -> TResult<Self> {
        if self.up_kib > 10_000_000 || self.down_kib > 10_000_000 {
            return Err("A speed limit that high is not one: use 0 for no limit.".into());
        }
        if !(1..=MOST_CONNECTIONS).contains(&self.max_connections) || !(1..=MOST_CONNECTIONS).contains(&self.max_per_torrent) {
            return Err(format!("Connection limits go from 1 to {MOST_CONNECTIONS}."));
        }
        if !self.ratio_limit.is_finite() || self.ratio_limit < 0.0 || self.ratio_limit > 1000.0 {
            return Err("The share ratio goes from 0 to 1000.".into());
        }
        if !matches!(self.at_ratio.as_str(), "stop" | "remove") {
            return Err("At the ratio, a torrent stops or is removed.".into());
        }
        let mut seen = HashSet::new();
        let mut blocked = Vec::new();
        for b in self.blocked.iter().map(|b| b.trim().to_ascii_lowercase()).filter(|b| !b.is_empty()) {
            if b.len() > 253 || b.chars().any(|c| c.is_whitespace() || c.is_control() || c == '/' || c == '@') {
                return Err(format!("\u{201c}{b}\u{201d} is not a tracker's name or address."));
            }
            if seen.insert(b.clone()) {
                blocked.push(b);
            }
        }
        if blocked.len() > MAX_BLOCKED {
            return Err(format!("At most {MAX_BLOCKED} blocked trackers."));
        }
        self.blocked = blocked;
        self.ratio_limit = (self.ratio_limit * 100.0).round() / 100.0;
        Ok(self)
    }

    /// What qBittorrent is told (its Web API's names).
    fn to_qbt(&self) -> serde_json::Value {
        serde_json::json!({
            "up_limit": self.up_kib * 1024,
            "dl_limit": self.down_kib * 1024,
            "anonymous_mode": self.anonymous,
            "max_connec": self.max_connections,
            "max_connec_per_torrent": self.max_per_torrent,
            "max_ratio_enabled": self.ratio_on,
            "max_ratio": self.ratio_limit,
            // qBittorrent: 0 stop, 1 remove (the files stay).
            "max_ratio_act": if self.at_ratio == "remove" { 1 } else { 0 },
            // Sharing ends by the ratio alone: no time limits besides it.
            "max_seeding_time_enabled": false,
            "max_inactive_seeding_time_enabled": false,
        })
    }

    /// The same settings as qBittorrent has them now, over these.
    fn from_qbt(&self, p: &serde_json::Value) -> Settings {
        let n = |k: &str| p.get(k).and_then(|v| v.as_i64());
        let mut s = self.clone();
        if let Some(v) = n("up_limit") {
            s.up_kib = (v.max(0) as u64).div_ceil(1024);
        }
        if let Some(v) = n("dl_limit") {
            s.down_kib = (v.max(0) as u64).div_ceil(1024);
        }
        if let Some(v) = p.get("anonymous_mode").and_then(|v| v.as_bool()) {
            s.anonymous = v;
        }
        // qBittorrent says -1 for "no limit": Castle keeps the highest it takes.
        if let Some(v) = n("max_connec") {
            s.max_connections = if v <= 0 { MOST_CONNECTIONS } else { (v as u32).min(MOST_CONNECTIONS) };
        }
        if let Some(v) = n("max_connec_per_torrent") {
            s.max_per_torrent = if v <= 0 { MOST_CONNECTIONS } else { (v as u32).min(MOST_CONNECTIONS) };
        }
        if let Some(v) = p.get("max_ratio_enabled").and_then(|v| v.as_bool()) {
            s.ratio_on = v;
        }
        if let Some(v) = p.get("max_ratio").and_then(|v| v.as_f64()) {
            if v >= 0.0 {
                s.ratio_limit = (v * 100.0).round() / 100.0;
            }
        }
        if let Some(v) = n("max_ratio_act") {
            s.at_ratio = if v == 1 { "remove".into() } else { "stop".into() };
        }
        s
    }

    /// In words, what differs from another (for the notice when the window changed them).
    fn differences(&self, other: &Settings) -> Vec<String> {
        let speed = |k: u64| if k == 0 { "no limit".to_string() } else { format!("{k} KiB/s") };
        let mut d = Vec::new();
        if self.up_kib != other.up_kib {
            d.push(format!("upload {}", speed(other.up_kib)));
        }
        if self.down_kib != other.down_kib {
            d.push(format!("download {}", speed(other.down_kib)));
        }
        if self.anonymous != other.anonymous {
            d.push(format!("anonymous mode {}", if other.anonymous { "on" } else { "off" }));
        }
        if self.max_connections != other.max_connections {
            d.push(format!("{} connections in all", other.max_connections));
        }
        if self.max_per_torrent != other.max_per_torrent {
            d.push(format!("{} per torrent", other.max_per_torrent));
        }
        if self.ratio_on != other.ratio_on || self.ratio_limit != other.ratio_limit || self.at_ratio != other.at_ratio {
            d.push(if other.ratio_on { format!("{} at ratio {:.2}", other.at_ratio, other.ratio_limit) } else { "no ratio limit".into() });
        }
        d
    }
}

// ---------------------------------------------------------------------------------------
// The tracker guard
// ---------------------------------------------------------------------------------------

/// Why an address a torrent names may not be contacted, or None when it may.
pub fn tracker_verdict(url: &str, blocked: &[String]) -> Option<String> {
    let url = url.trim();
    if url.len() > MAX_TRACKER_URL {
        return Some("the address is too long".into());
    }
    if url.chars().any(|c| c.is_control() || c.is_whitespace()) {
        return Some("the address has spaces or hidden characters in it".into());
    }
    let Some((scheme, rest)) = url.split_once("://") else {
        return Some("not a web or udp address".into());
    };
    let scheme = scheme.to_ascii_lowercase();
    if !matches!(scheme.as_str(), "http" | "https" | "udp") {
        return Some(format!("{scheme}:// is not a kind of tracker the box uses"));
    }
    let authority = rest.split(['/', '?', '#']).next().unwrap_or("");
    if authority.contains('@') {
        return Some("the address carries a user name or password".into());
    }
    let (host, port) = split_host_port(authority);
    let host = host.trim_end_matches('.').to_ascii_lowercase();
    if host.is_empty() {
        return Some("the address names no server".into());
    }
    if let Some(port) = port {
        match port.parse::<u32>() {
            Ok(p) if (1..=65535).contains(&p) => {}
            _ => return Some("the address has no real port".into()),
        }
    }
    if let Ok(ip) = host.trim_start_matches('[').trim_end_matches(']').parse::<IpAddr>() {
        if let Some(why) = private_ip(&ip) {
            return Some(format!("{ip} is {why}"));
        }
    } else {
        if !host.contains('.') {
            return Some(format!("\u{201c}{host}\u{201d} is a name on this network, not the internet"));
        }
        // 127.1, 0x7f.0.0.1, 017700000001: numbers written another way still reach an address.
        let numeric = |l: &str| !l.is_empty() && (l.chars().all(|c| c.is_ascii_digit()) || l.strip_prefix("0x").is_some_and(|h| h.chars().all(|c| c.is_ascii_hexdigit())));
        if host.split('.').all(numeric) {
            return Some("an odd way of writing an address".into());
        }
        for local in [".local", ".lan", ".home", ".internal", ".intranet", ".arpa", ".localhost", ".localdomain", ".home.arpa", ".corp", ".private", ".ts.net"] {
            if host.ends_with(local) || host == &local[1..] {
                return Some(format!("{host} is a name on a private network"));
            }
        }
        if host.ends_with(".onion") || host.ends_with(".i2p") {
            return Some(format!("{host} is a hidden-service name the tunnel cannot reach"));
        }
    }
    for b in blocked {
        let b = b.trim().to_ascii_lowercase();
        if b.is_empty() {
            continue;
        }
        let hit = if let Some(domain) = b.strip_prefix("*.") { host == domain || host.ends_with(&format!(".{domain}")) } else { host == b || host.trim_start_matches('[').trim_end_matches(']') == b };
        if hit {
            return Some(format!("{host} is on your blocked list"));
        }
    }
    None
}

fn split_host_port(authority: &str) -> (&str, Option<&str>) {
    if let Some(rest) = authority.strip_prefix('[') {
        // [v6]:port
        return match rest.split_once(']') {
            Some((h, tail)) => (h, tail.strip_prefix(':')),
            None => (authority, None),
        };
    }
    match authority.rsplit_once(':') {
        Some((h, p)) if !h.contains(':') => (h, Some(p)),
        _ => (authority, None),
    }
}

/// Why an address is not on the public internet, or None.
fn private_ip(ip: &IpAddr) -> Option<&'static str> {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            if v4.is_loopback() {
                Some("this computer")
            } else if v4.is_private() {
                Some("on the home network")
            } else if o[0] == 100 && (o[1] & 0xc0) == 64 {
                Some("on the tailnet or a carrier's network")
            } else if v4.is_link_local() {
                Some("a link-local address")
            } else if v4.is_unspecified() || v4.is_broadcast() || v4.is_multicast() || o[0] == 0 || o[0] >= 240 {
                Some("not an address a server has")
            } else if v4.is_documentation() || (o[0] == 198 && (o[1] & 0xfe) == 18) {
                Some("a test address")
            } else {
                None
            }
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            if let Some(v4) = v6.to_ipv4_mapped() {
                return private_ip(&IpAddr::V4(v4));
            }
            if v6.is_loopback() {
                Some("this computer")
            } else if v6.is_unspecified() || v6.is_multicast() {
                Some("not an address a server has")
            } else if (s[0] & 0xfe00) == 0xfc00 {
                Some("on a private network")
            } else if (s[0] & 0xffc0) == 0xfe80 {
                Some("a link-local address")
            } else if s[0] == 0x2001 && s[1] == 0x0db8 {
                Some("a test address")
            } else {
                None
            }
        }
    }
}

/// A magnet link with what may not be contacted taken out, and what was taken out (in
/// words). Refused when it is not a magnet link for one torrent.
pub fn clean_magnet(text: &str, blocked: &[String], guard: bool) -> TResult<(String, String, Vec<String>)> {
    let text = text.trim();
    if text.len() > MAX_MAGNET {
        return Err("That magnet link is too long.".into());
    }
    let Some(query) = text.strip_prefix("magnet:?").or_else(|| text.strip_prefix("MAGNET:?")) else {
        return Err("Torrents start from a magnet link (magnet:?xt=...) or a .torrent file.".into());
    };
    let mut kept: Vec<String> = Vec::new();
    let mut removed = Vec::new();
    let mut hash = String::new();
    for part in query.split('&').filter(|p| !p.is_empty()) {
        let (key, value) = part.split_once('=').unwrap_or((part, ""));
        let decoded = downloads::decode(value);
        let base = key.split('.').next().unwrap_or(key).to_ascii_lowercase();
        let key_l = key.to_ascii_lowercase();
        match base.as_str() {
            "xt" => {
                let v = decoded.to_ascii_lowercase();
                if let Some(h) = v.strip_prefix("urn:btih:") {
                    let ok = (h.len() == 40 && h.chars().all(|c| c.is_ascii_hexdigit())) || (h.len() == 32 && h.chars().all(|c| c.is_ascii_alphanumeric()));
                    if !ok {
                        return Err("That magnet link's torrent id is not one.".into());
                    }
                    if hash.is_empty() {
                        hash = if h.len() == 40 { h.to_string() } else { base32_hex(h).unwrap_or_default() };
                    }
                } else if v.strip_prefix("urn:btmh:").is_some_and(|h| h.len() == 68 && h.starts_with("1220") && h.chars().all(|c| c.is_ascii_hexdigit())) {
                    // A v2 torrent: qBittorrent names it by the first 40 characters of its id.
                } else {
                    removed.push(format!("{decoded}: not a torrent id"));
                    continue;
                }
                kept.push(part.to_string());
            }
            "dn" | "xl" | "so" => kept.push(part.to_string()),
            "tr" | "ws" => {
                let what = if base == "tr" { "tracker" } else { "web seed" };
                match guard.then(|| tracker_verdict(&decoded, blocked)).flatten() {
                    Some(why) => removed.push(format!("{what} {decoded}: {why}")),
                    None => kept.push(part.to_string()),
                }
            }
            "x" if key_l == "x.pe" => {
                // A peer named in the link: only public addresses.
                let (host, _) = split_host_port(&decoded);
                let host = host.trim_start_matches('[').trim_end_matches(']');
                match host.parse::<IpAddr>() {
                    Ok(ip) if private_ip(&ip).is_none() => kept.push(part.to_string()),
                    _ => removed.push(format!("peer {decoded}: not a public address")),
                }
            }
            // Where to fetch a .torrent from (as, xs), keywords, and anything else: the box
            // is sent nowhere a magnet link does not need.
            _ => removed.push(format!("{key}={decoded}: not needed, left out")),
        }
    }
    if !kept.iter().any(|p| p.to_ascii_lowercase().starts_with("xt=")) {
        return Err("That magnet link names no torrent (no xt=urn:btih:...).".into());
    }
    Ok((format!("magnet:?{}", kept.join("&")), hash, removed))
}

/// A base32 torrent id as the usual 40 hex characters.
fn base32_hex(s: &str) -> Option<String> {
    let mut bits: u64 = 0;
    let mut n = 0;
    let mut out = String::new();
    for c in s.chars() {
        let v = match c.to_ascii_uppercase() {
            c @ 'A'..='Z' => c as u64 - 'A' as u64,
            c @ '2'..='7' => c as u64 - '2' as u64 + 26,
            _ => return None,
        };
        bits = (bits << 5) | v;
        n += 5;
        while n >= 4 {
            n -= 4;
            out.push(std::char::from_digit(((bits >> n) & 0xf) as u32, 16)?);
        }
    }
    (out.len() == 40).then_some(out)
}

// ---------------------------------------------------------------------------------------
// qBittorrent's Web API
// ---------------------------------------------------------------------------------------

struct Qbt {
    base: String,
    key_file: PathBuf,
    /// Made when first used, which is always on a blocking thread: a blocking client may not
    /// be made where the box starts, inside its async runtime.
    http: std::sync::OnceLock<Client>,
    sid: Mutex<Option<String>>,
}

impl Qbt {
    fn new() -> Self {
        let base = std::env::var("CASTLE_TORRENT_WEBUI").unwrap_or_else(|_| DEFAULT_WEBUI.into());
        let key_file = std::env::var("CASTLE_TORRENT_KEY").map(PathBuf::from).unwrap_or_else(|_| DEFAULT_KEY_FILE.into());
        Self { base: base.trim_end_matches('/').to_string(), key_file, http: std::sync::OnceLock::new(), sid: Mutex::new(None) }
    }

    fn http(&self) -> &Client {
        self.http.get_or_init(|| Client::builder().no_proxy().connect_timeout(Duration::from_secs(3)).timeout(Duration::from_secs(20)).build().unwrap_or_else(|_| Client::new()))
    }

    fn login(&self) -> TResult<String> {
        let key = std::fs::read_to_string(&self.key_file).map_err(|_| "Castle cannot read qBittorrent's key (castle-torrent-install sets it up).".to_string())?;
        let res = self
            .http()
            .post(format!("{}/api/v2/auth/login", self.base))
            .header(reqwest::header::CONTENT_TYPE, "application/x-www-form-urlencoded")
            .body(format!("username={}&password={}", enc(WEBUI_USER), enc(key.trim())))
            .send()
            .map_err(|_| "qBittorrent is not running on this box.".to_string())?;
        let sid = res
            .headers()
            .get_all(reqwest::header::SET_COOKIE)
            .iter()
            .filter_map(|v| v.to_str().ok())
            // qBittorrent 5 names it QBT_SID_<port>; older ones SID. Kept as name=value.
            .filter_map(|c| c.split(';').next().map(str::trim))
            .find(|pair| (pair.starts_with("SID=") || pair.starts_with("QBT_SID_")) && pair.split_once('=').is_some_and(|(_, v)| !v.is_empty()))
            .map(str::to_string);
        match sid {
            Some(sid) => {
                if let Ok(mut held) = self.sid.lock() {
                    *held = Some(sid.clone());
                }
                Ok(sid)
            }
            None => Err("qBittorrent did not take Castle's key.".into()),
        }
    }

    fn sid(&self) -> TResult<String> {
        if let Some(sid) = self.sid.lock().ok().and_then(|s| s.clone()) {
            return Ok(sid);
        }
        self.login()
    }

    /// One call, signing in again once if qBittorrent forgot Castle.
    fn call(&self, method: &str, path: &str, body: Option<(Vec<u8>, String)>) -> TResult<String> {
        for attempt in 0..2 {
            let sid = self.sid()?;
            let url = format!("{}/api/v2/{path}", self.base);
            let mut req = if method == "GET" { self.http().get(&url) } else { self.http().post(&url) };
            req = req.header(reqwest::header::COOKIE, sid.clone());
            if let Some((bytes, kind)) = &body {
                req = req.header(reqwest::header::CONTENT_TYPE, kind.clone()).body(bytes.clone());
            }
            let res = req.send().map_err(|_| "qBittorrent is not answering.".to_string())?;
            let status = res.status();
            if status.as_u16() == 403 && attempt == 0 {
                if let Ok(mut held) = self.sid.lock() {
                    *held = None;
                }
                continue;
            }
            let text = res.text().unwrap_or_default();
            if !status.is_success() {
                return Err(if text.trim().is_empty() { format!("qBittorrent said {status}.") } else { format!("qBittorrent said: {}", text.trim()) });
            }
            return Ok(text);
        }
        Err("qBittorrent would not let Castle in.".into())
    }

    fn get_json(&self, path: &str) -> TResult<serde_json::Value> {
        let text = self.call("GET", path, None)?;
        serde_json::from_str(&text).map_err(|_| "qBittorrent answered oddly.".to_string())
    }

    fn post_form(&self, path: &str, form: &[(&str, &str)]) -> TResult<String> {
        let body = form.iter().map(|(k, v)| format!("{}={}", enc(k), enc(v))).collect::<Vec<_>>().join("&");
        self.call("POST", path, Some((body.into_bytes(), "application/x-www-form-urlencoded".into())))
    }

    /// torrents/add takes multipart form data; built here (no new library for it).
    fn add(&self, fields: &[(&str, &str)], file: Option<(&str, &[u8])>) -> TResult<String> {
        let boundary = format!("castle{:x}{:x}", now_ms(), std::process::id());
        let mut body = Vec::new();
        for (k, v) in fields {
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"{k}\"\r\n\r\n{v}\r\n").as_bytes());
        }
        if let Some((name, bytes)) = file {
            let safe: String = name.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '.' | '-' | '_' | ' ')).take(120).collect();
            body.extend_from_slice(format!("--{boundary}\r\nContent-Disposition: form-data; name=\"torrents\"; filename=\"{}\"\r\nContent-Type: application/x-bittorrent\r\n\r\n", if safe.is_empty() { "added.torrent" } else { &safe }).as_bytes());
            body.extend_from_slice(bytes);
            body.extend_from_slice(b"\r\n");
        }
        body.extend_from_slice(format!("--{boundary}--\r\n").as_bytes());
        self.call("POST", "torrents/add", Some((body, format!("multipart/form-data; boundary={boundary}"))))
    }
}

fn enc(s: &str) -> String {
    let mut out = String::with_capacity(s.len());
    for b in s.bytes() {
        if b.is_ascii_alphanumeric() || matches!(b, b'-' | b'_' | b'.' | b'~') {
            out.push(b as char);
        } else {
            out.push_str(&format!("%{b:02X}"));
        }
    }
    out
}

// ---------------------------------------------------------------------------------------
// What the apps see
// ---------------------------------------------------------------------------------------

/// A higher connection limit to accept in one tap.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Raise {
    /// "perTorrent" or "total".
    pub which: String,
    pub from: u32,
    pub to: u32,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct TorrentView {
    pub hash: String,
    pub name: String,
    pub size: u64,
    pub progress: f64,
    pub dl: u64,
    pub up: u64,
    pub downloaded: u64,
    pub uploaded: u64,
    /// Connected seeds and peers, and how many the trackers say there are.
    pub seeds: u64,
    pub peers: u64,
    pub swarm_seeds: u64,
    pub swarm_peers: u64,
    pub connections: u64,
    pub state: String,
    /// The state in words.
    pub status: String,
    pub ratio: f64,
    pub eta: i64,
    pub added_on: u64,
    pub completed_on: u64,
    pub save_path: String,
    pub who: String,
    /// Added in Castle, or in the qBittorrent window.
    pub from: String,
    pub trackers: u64,
    /// At its connection limit while the swarm has more: the raise to offer.
    pub raise: Option<Raise>,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Engine {
    pub running: bool,
    pub version: String,
    pub problem: String,
}

#[derive(Serialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Overview {
    pub client: Engine,
    pub door: downloads::Tunnel,
    pub settings: Settings,
    pub torrents: Vec<TorrentView>,
    pub connections: u64,
    pub dl: u64,
    pub up: u64,
    pub raise_total: Option<Raise>,
    /// The qBittorrent window's desktop is running (Screen > Torrents).
    pub window: bool,
}

/// One thing a person is told about their torrents.
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Notice {
    pub seq: u64,
    pub at: u64,
    pub person: String,
    /// added, files, finished, seeded, stalled, problem, removed, tracker, limit, door,
    /// settings, refused, progress.
    pub kind: String,
    pub title: String,
    pub detail: String,
    #[serde(default)]
    pub hash: String,
    #[serde(default)]
    pub name: String,
    #[serde(default)]
    pub progress: f64,
    #[serde(default)]
    pub dl: u64,
    #[serde(default)]
    pub up: u64,
    #[serde(default)]
    pub eta: i64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub raise: Option<RaiseKept>,
}

/// A raise kept with a notice (the notice's own copy).
#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct RaiseKept {
    pub which: String,
    pub from: u32,
    pub to: u32,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", default)]
struct Owned {
    person: String,
    name: String,
    added: u64,
    /// "castle" or "window".
    from: String,
}

#[derive(Default)]
struct Seen {
    state: String,
    progress: f64,
    trackers: i64,
    trackers_checked: u64,
    stalled_since: u64,
    stalled_told: bool,
    cap_told: u64,
    files_told: bool,
    finished_told: bool,
    seeded_told: bool,
    problem_told: bool,
    name: String,
    size: u64,
    added: u64,
}

#[derive(Default)]
struct Inner {
    settings: Settings,
    /// What Castle last pushed (or read): a difference from it means the window changed it.
    applied: Option<Settings>,
    owned: HashMap<String, Owned>,
    seen: HashMap<String, Seen>,
    recent: VecDeque<Notice>,
    seq: u64,
    client: Engine,
    last: Vec<TorrentView>,
    settings_checked: u64,
    door_up: Option<bool>,
    first_look: bool,
}

pub struct Torrents {
    dir: PathBuf,
    qbt: Qbt,
    global: Arc<Global>,
    inner: Mutex<Inner>,
    notices: tokio::sync::broadcast::Sender<Notice>,
    changed: tokio::sync::watch::Sender<u64>,
    /// Who is watching the qBittorrent window right now (relay.rs), set by main.
    watcher: Mutex<Option<Box<dyn Fn() -> Option<String> + Send + Sync>>>,
}

impl Torrents {
    pub fn open(dir: PathBuf, global: Arc<Global>) -> Arc<Self> {
        let _ = std::fs::create_dir_all(&dir);
        let settings = std::fs::read_to_string(dir.join("settings.json")).ok().and_then(|t| serde_json::from_str::<Settings>(&t).ok()).and_then(|s| s.checked().ok());
        let fresh = settings.is_none();
        let owned = std::fs::read_to_string(dir.join("who.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let recent: VecDeque<Notice> = std::fs::read_to_string(dir.join("notices.json")).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_default();
        let seq = recent.back().map(|n| n.seq).unwrap_or(0);
        let (notices, _) = tokio::sync::broadcast::channel(256);
        let (changed, _) = tokio::sync::watch::channel(0);
        let me = Arc::new(Self {
            dir,
            qbt: Qbt::new(),
            global,
            inner: Mutex::new(Inner { settings: settings.unwrap_or_default(), owned, recent, seq, first_look: true, ..Default::default() }),
            notices,
            changed,
            watcher: Mutex::new(None),
        });
        if fresh {
            // The owner's defaults go to qBittorrent on the first look (applied stays None).
            let _ = me.save_settings_file();
        }
        me
    }

    /// Tells this module who is watching the qBittorrent window (main.rs, from relay.rs).
    pub fn set_watcher(&self, f: impl Fn() -> Option<String> + Send + Sync + 'static) {
        if let Ok(mut w) = self.watcher.lock() {
            *w = Some(Box::new(f));
        }
    }

    /// Looks at qBittorrent from now on, on its own thread.
    pub fn start(self: &Arc<Self>) {
        let me = self.clone();
        std::thread::Builder::new()
            .name("castle-torrents".into())
            .spawn(move || {
                loop {
                    let ok = me.look();
                    std::thread::sleep(if ok { TICK } else { TICK_DOWN });
                }
            })
            .ok();
    }

    pub fn subscribe(&self) -> (tokio::sync::broadcast::Receiver<Notice>, tokio::sync::watch::Receiver<u64>) {
        (self.notices.subscribe(), self.changed.subscribe())
    }

    /// The last notices for one person (newest last), for an app that starts watching.
    pub fn recent_for(&self, person: &str) -> Vec<Notice> {
        let inner = match self.inner.lock() {
            Ok(i) => i,
            Err(_) => return Vec::new(),
        };
        let mine: Vec<Notice> = inner.recent.iter().filter(|n| n.person == person).cloned().collect();
        mine[mine.len().saturating_sub(NOTICES_TO_A_NEW_WATCHER)..].to_vec()
    }

    pub fn overview(&self, window: bool) -> Overview {
        let door = downloads::tunnel();
        let inner = self.inner.lock();
        let (client, settings, torrents) = match inner {
            Ok(i) => (i.client.clone(), i.settings.clone(), i.last.clone()),
            Err(_) => (Engine::default(), Settings::default(), Vec::new()),
        };
        let connections: u64 = torrents.iter().map(|t| t.connections).sum();
        let raise_total = (connections as f64 >= settings.max_connections as f64 * 0.9 && settings.max_connections < MOST_CONNECTIONS)
            .then(|| Raise { which: "total".into(), from: settings.max_connections, to: next_limit(settings.max_connections, connections) });
        Overview {
            dl: torrents.iter().map(|t| t.dl).sum(),
            up: torrents.iter().map(|t| t.up).sum(),
            client,
            door,
            settings,
            torrents,
            connections,
            raise_total,
            window,
        }
    }

    pub fn settings(&self) -> Settings {
        self.inner.lock().map(|i| i.settings.clone()).unwrap_or_default()
    }

    /// Saves new settings and gives them to qBittorrent.
    pub fn save_settings(&self, s: Settings, by: &str) -> TResult<Settings> {
        let s = s.checked()?;
        let before = self.settings();
        self.qbt.post_form("app/setPreferences", &[("json", &s.to_qbt().to_string())])?;
        {
            let mut inner = self.inner.lock().map_err(|_| "busy")?;
            inner.settings = s.clone();
            inner.applied = Some(s.clone());
        }
        self.save_settings_file()?;
        let changes = before.differences(&s);
        if !changes.is_empty() {
            self.global.note("torrent.settings", &format!("{by} changed torrent settings: {}.", changes.join(", ")));
        }
        if before.blocked != s.blocked || (!before.tracker_guard && s.tracker_guard) {
            // A new block list applies to running torrents at the next look.
            if let Ok(mut inner) = self.inner.lock() {
                for seen in inner.seen.values_mut() {
                    seen.trackers_checked = 0;
                }
            }
        }
        let _ = self.changed.send(now_ms());
        Ok(s)
    }

    /// Raises one connection limit (the button on a "limit reached" notice).
    pub fn raise(&self, which: &str, to: u32, by: &str) -> TResult<Settings> {
        let mut s = self.settings();
        let to = to.clamp(1, MOST_CONNECTIONS);
        match which {
            "perTorrent" => s.max_per_torrent = s.max_per_torrent.max(to),
            "total" => s.max_connections = s.max_connections.max(to),
            _ => return Err("Raise which limit?".into()),
        }
        if s.max_connections < s.max_per_torrent {
            s.max_connections = s.max_per_torrent;
        }
        self.save_settings(s, by)
    }

    fn save_settings_file(&self) -> TResult<()> {
        let s = self.settings();
        write_json(&self.dir.join("settings.json"), &s)
    }

    /// Adds a torrent for a person: a magnet link, or a .torrent file's bytes. It is added
    /// stopped, its trackers and web seeds are checked and cleaned, then it starts.
    pub fn add(&self, magnet: &str, file: Option<(&str, &[u8])>, person: &str, device: &str) -> TResult<TorrentView> {
        let settings = self.settings();
        let mut removed = Vec::new();
        let tag_add = format!("castle-add-{:x}", now_ms() ^ (std::process::id() as u64) << 20);
        let tag_who = person_tag(person);
        let tags = format!("{tag_who},{tag_add}");
        let mut known_hash = String::new();
        match (magnet.trim().is_empty(), file) {
            (false, None) => {
                let (clean, hash, gone) = clean_magnet(magnet, &settings.blocked, settings.tracker_guard)?;
                removed.extend(gone);
                known_hash = hash;
                self.qbt.add(&[("urls", &clean), ("tags", &tags), ("stopped", "true"), ("paused", "true")], None)?;
            }
            (true, Some((name, bytes))) => {
                if bytes.len() > MAX_TORRENT_FILE {
                    return Err("That .torrent file is too big to be one.".into());
                }
                if !bytes.starts_with(b"d") || !bytes.windows(6).any(|w| w == b"4:info") {
                    return Err("That is not a .torrent file.".into());
                }
                self.qbt.add(&[("tags", &tags), ("stopped", "true"), ("paused", "true")], Some((name, bytes)))?;
            }
            (false, Some(_)) => return Err("A magnet link or a .torrent file, one at a time.".into()),
            (true, None) => return Err("Paste a magnet link or choose a .torrent file.".into()),
        }
        // Find it by its one-off tag (a .torrent's id is not worked out here).
        let mut found: Option<serde_json::Value> = None;
        for _ in 0..40 {
            if let Ok(serde_json::Value::Array(list)) = self.qbt.get_json(&format!("torrents/info?tag={tag_add}")) {
                if let Some(t) = list.into_iter().next() {
                    found = Some(t);
                    break;
                }
            }
            if !known_hash.is_empty() {
                if let Ok(serde_json::Value::Array(list)) = self.qbt.get_json(&format!("torrents/info?hashes={known_hash}")) {
                    if let Some(t) = list.into_iter().next() {
                        found = Some(t);
                        break;
                    }
                }
            }
            std::thread::sleep(Duration::from_millis(250));
        }
        let t = found.ok_or("qBittorrent did not take it (is it already in the list?).")?;
        let hash = t.get("hash").and_then(|v| v.as_str()).unwrap_or_default().to_string();
        let _ = self.qbt.post_form("torrents/removeTags", &[("hashes", &hash), ("tags", &tag_add)]);
        let _ = self.qbt.post_form("torrents/deleteTags", &[("tags", &tag_add)]);
        // Everything the box would contact for it, checked before it starts.
        if settings.tracker_guard {
            removed.extend(self.clean_running(&hash, &settings.blocked));
        }
        let name = t.get("name").and_then(|v| v.as_str()).unwrap_or("a torrent").to_string();
        {
            let mut inner = self.inner.lock().map_err(|_| "busy")?;
            inner.owned.insert(hash.clone(), Owned { person: person.into(), name: name.clone(), added: now_ms(), from: "castle".into() });
            let owned = inner.owned.clone();
            drop(inner);
            let _ = write_json(&self.dir.join("who.json"), &owned);
        }
        self.qbt.post_form("torrents/start", &[("hashes", &hash)]).or_else(|_| self.qbt.post_form("torrents/resume", &[("hashes", &hash)]))?;
        let door = downloads::tunnel();
        let through = if door.up { format!("Through Mullvad ({}).", if door.relay.is_empty() { door.location.clone() } else { door.relay.clone() }) } else { "Mullvad's tunnel is down: it waits until it is up.".to_string() };
        let cleaned = if removed.is_empty() { String::new() } else { format!(" Left out: {}.", removed.join("; ")) };
        self.global.note("torrent.added", &format!("{} added \u{201c}{name}\u{201d} from {}.{cleaned}", people_name(person), if device.is_empty() { "Castle" } else { device }));
        self.notify(person, "added", &format!("Started: {name}"), &format!("{through}{cleaned}"), &hash, &name, None);
        let _ = self.look();
        let view = self.inner.lock().ok().and_then(|i| i.last.iter().find(|t| t.hash == hash).cloned());
        view.ok_or_else(|| "Added, but qBittorrent has not listed it yet.".to_string())
    }

    /// stop, start, remove (the files stay), delete (with its files), recheck, reannounce.
    pub fn act(&self, hash: &str, action: &str, by: &str) -> TResult<()> {
        if hash.len() != 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("Which torrent?".into());
        }
        let name = self.inner.lock().ok().and_then(|i| i.seen.get(hash).map(|s| s.name.clone())).unwrap_or_default();
        match action {
            "stop" => {
                self.qbt.post_form("torrents/stop", &[("hashes", hash)]).or_else(|_| self.qbt.post_form("torrents/pause", &[("hashes", hash)]))?;
            }
            "start" => {
                self.qbt.post_form("torrents/start", &[("hashes", hash)]).or_else(|_| self.qbt.post_form("torrents/resume", &[("hashes", hash)]))?;
            }
            "remove" | "delete" => {
                self.qbt.post_form("torrents/delete", &[("hashes", hash), ("deleteFiles", if action == "delete" { "true" } else { "false" })])?;
                self.global.note("torrent.removed", &format!("{by} removed \u{201c}{name}\u{201d}{}.", if action == "delete" { " and its files" } else { " (the files stay)" }));
            }
            "recheck" => {
                self.qbt.post_form("torrents/recheck", &[("hashes", hash)])?;
            }
            "reannounce" => {
                self.qbt.post_form("torrents/reannounce", &[("hashes", hash)])?;
            }
            _ => return Err("The box does not know that.".into()),
        }
        let _ = self.look();
        Ok(())
    }

    /// One torrent's trackers and web seeds, each with what the guard says.
    pub fn trackers(&self, hash: &str) -> TResult<serde_json::Value> {
        if hash.len() != 40 || !hash.chars().all(|c| c.is_ascii_hexdigit()) {
            return Err("Which torrent?".into());
        }
        let blocked = self.settings().blocked;
        let list = self.qbt.get_json(&format!("torrents/trackers?hash={hash}"))?;
        let trackers: Vec<serde_json::Value> = list
            .as_array()
            .map(|a| {
                a.iter()
                    .filter_map(|t| {
                        let url = t.get("url")?.as_str()?;
                        (!url.starts_with("** [")).then(|| {
                            serde_json::json!({
                                "url": url,
                                "working": t.get("status").and_then(|v| v.as_i64()) == Some(2),
                                "message": t.get("msg").and_then(|v| v.as_str()).unwrap_or(""),
                                "peers": t.get("num_peers").and_then(|v| v.as_i64()).unwrap_or(-1),
                                "verdict": tracker_verdict(url, &blocked),
                            })
                        })
                    })
                    .collect()
            })
            .unwrap_or_default();
        let seeds: Vec<serde_json::Value> = self
            .qbt
            .get_json(&format!("torrents/webseeds?hash={hash}"))
            .ok()
            .and_then(|v| v.as_array().cloned())
            .unwrap_or_default()
            .iter()
            .filter_map(|s| s.get("url").and_then(|u| u.as_str()).map(|u| serde_json::json!({ "url": u, "verdict": tracker_verdict(u, &blocked) })))
            .collect();
        Ok(serde_json::json!({ "trackers": trackers, "webSeeds": seeds }))
    }

    /// Removes a running torrent's trackers and web seeds that fail the guard. Answers what
    /// was removed, in words. A web seed that cannot be removed stops the torrent.
    fn clean_running(&self, hash: &str, blocked: &[String]) -> Vec<String> {
        let mut removed = Vec::new();
        if let Ok(list) = self.qbt.get_json(&format!("torrents/trackers?hash={hash}")) {
            let bad: Vec<(String, String)> = list
                .as_array()
                .map(|a| a.iter().filter_map(|t| t.get("url").and_then(|u| u.as_str())).filter(|u| !u.starts_with("** [")).filter_map(|u| tracker_verdict(u, blocked).map(|why| (u.to_string(), why))).collect())
                .unwrap_or_default();
            if !bad.is_empty() {
                let urls = bad.iter().map(|(u, _)| u.as_str()).collect::<Vec<_>>().join("|");
                if self.qbt.post_form("torrents/removeTrackers", &[("hash", hash), ("urls", &urls)]).is_ok() {
                    removed.extend(bad.iter().map(|(u, why)| format!("tracker {u}: {why}")));
                } else {
                    let _ = self.qbt.post_form("torrents/stop", &[("hashes", hash)]);
                    removed.extend(bad.iter().map(|(u, why)| format!("tracker {u}: {why} (could not be removed, so the torrent was stopped)")));
                }
            }
        }
        if let Ok(list) = self.qbt.get_json(&format!("torrents/webseeds?hash={hash}")) {
            let bad: Vec<(String, String)> = list
                .as_array()
                .map(|a| a.iter().filter_map(|s| s.get("url").and_then(|u| u.as_str())).filter_map(|u| tracker_verdict(u, blocked).map(|why| (u.to_string(), why))).collect())
                .unwrap_or_default();
            if !bad.is_empty() {
                let urls = bad.iter().map(|(u, _)| u.as_str()).collect::<Vec<_>>().join("|");
                if self.qbt.post_form("torrents/removeWebSeeds", &[("hash", hash), ("urls", &urls)]).is_ok() {
                    removed.extend(bad.iter().map(|(u, why)| format!("web seed {u}: {why}")));
                } else {
                    let _ = self.qbt.post_form("torrents/stop", &[("hashes", hash)]);
                    removed.extend(bad.iter().map(|(u, why)| format!("web seed {u}: {why} (could not be removed, so the torrent was stopped)")));
                }
            }
        }
        removed
    }

    fn who_watches(&self) -> Option<String> {
        self.watcher.lock().ok().and_then(|w| w.as_ref().and_then(|f| f()))
    }

    fn notify(&self, person: &str, kind: &str, title: &str, detail: &str, hash: &str, name: &str, raise: Option<&Raise>) {
        let notice = {
            let Ok(mut inner) = self.inner.lock() else { return };
            inner.seq += 1;
            let n = Notice {
                seq: inner.seq,
                at: now_ms(),
                person: person.to_string(),
                kind: kind.into(),
                title: title.into(),
                detail: detail.into(),
                hash: hash.into(),
                name: name.into(),
                progress: 0.0,
                dl: 0,
                up: 0,
                eta: 0,
                raise: raise.map(|r| RaiseKept { which: r.which.clone(), from: r.from, to: r.to }),
            };
            inner.recent.push_back(n.clone());
            while inner.recent.len() > NOTICES_KEPT {
                inner.recent.pop_front();
            }
            let recent = inner.recent.clone();
            drop(inner);
            let _ = write_json(&self.dir.join("notices.json"), &recent);
            n
        };
        let _ = self.notices.send(notice);
    }

    fn progress_to(&self, person: &str, t: &TorrentView) {
        let n = Notice {
            seq: 0,
            at: now_ms(),
            person: person.into(),
            kind: "progress".into(),
            title: t.name.clone(),
            detail: t.status.clone(),
            hash: t.hash.clone(),
            name: t.name.clone(),
            progress: t.progress,
            dl: t.dl,
            up: t.up,
            eta: t.eta,
            raise: None,
        };
        let _ = self.notices.send(n);
    }

    /// One look at qBittorrent: the list, what changed (notices), the guard, the settings.
    /// Answers whether qBittorrent answered.
    pub fn look(&self) -> bool {
        let version = match self.qbt.call("GET", "app/version", None) {
            Ok(v) => v.trim().to_string(),
            Err(problem) => {
                if let Ok(mut inner) = self.inner.lock() {
                    inner.client = Engine { running: false, version: String::new(), problem };
                    inner.last.clear();
                }
                let _ = self.changed.send(now_ms());
                return false;
            }
        };
        let list = match self.qbt.get_json("torrents/info") {
            Ok(serde_json::Value::Array(list)) => list,
            _ => return false,
        };
        let now = now_ms();
        self.check_settings(now);
        let settings = self.settings();
        let door = downloads::tunnel();
        let first_look = self.inner.lock().map(|i| i.first_look).unwrap_or(false);

        let mut views = Vec::new();
        let mut present = HashSet::new();
        for t in &list {
            let s = |k: &str| t.get(k).and_then(|v| v.as_str()).unwrap_or("").to_string();
            let u = |k: &str| t.get(k).and_then(|v| v.as_i64()).unwrap_or(0).max(0) as u64;
            let hash = s("hash");
            if hash.is_empty() {
                continue;
            }
            present.insert(hash.clone());
            let tags = s("tags");
            if tags.contains("castle-add-") {
                // Being added from Castle right now (add() finishes it).
                continue;
            }
            // Who it belongs to: Castle's record, then its tag, then whoever was watching
            // the window when it appeared, then the owner.
            let (who, from, new_here) = {
                let inner = self.inner.lock();
                match inner.ok().and_then(|i| i.owned.get(&hash).cloned()) {
                    Some(o) => (o.person, o.from, false),
                    None => {
                        let tagged = tags.split(',').map(str::trim).find_map(|t| t.strip_prefix("castle-by-")).map(str::to_string);
                        match tagged {
                            Some(p) => (p, "castle".to_string(), true),
                            None => (self.who_watches().unwrap_or_else(|| people::OWNER.to_string()), "window".to_string(), true),
                        }
                    }
                }
            };
            let name = s("name");
            if new_here {
                if let Ok(mut inner) = self.inner.lock() {
                    inner.owned.insert(hash.clone(), Owned { person: who.clone(), name: name.clone(), added: now, from: from.clone() });
                    let owned = inner.owned.clone();
                    drop(inner);
                    let _ = write_json(&self.dir.join("who.json"), &owned);
                }
                if !tags.contains("castle-by-") {
                    let _ = self.qbt.post_form("torrents/addTags", &[("hashes", &hash), ("tags", &person_tag(&who))]);
                }
                if !first_look && from == "window" {
                    self.global.note("torrent.added", &format!("{} added \u{201c}{name}\u{201d} in the qBittorrent window.", people_name(&who)));
                    self.notify(&who, "added", &format!("Started: {name}"), "Added in the qBittorrent window. Castle is watching it for you.", &hash, &name, None);
                }
            }
            let seeds = u("num_seeds");
            let peers = u("num_leechs");
            let connections = seeds + peers;
            let swarm = u("num_complete") + u("num_incomplete");
            let state = s("state");
            let downloading = matches!(state.as_str(), "downloading" | "forcedDL" | "stalledDL" | "metaDL" | "forcedMetaDL");
            let raise = (downloading
                && settings.max_per_torrent < MOST_CONNECTIONS
                && connections as f64 >= settings.max_per_torrent as f64 * 0.9
                && swarm > settings.max_per_torrent as u64)
                .then(|| Raise { which: "perTorrent".into(), from: settings.max_per_torrent, to: next_limit(settings.max_per_torrent, swarm) });
            let view = TorrentView {
                hash: hash.clone(),
                name: name.clone(),
                size: u("size"),
                progress: t.get("progress").and_then(|v| v.as_f64()).unwrap_or(0.0),
                dl: u("dlspeed"),
                up: u("upspeed"),
                downloaded: u("downloaded"),
                uploaded: u("uploaded"),
                seeds,
                peers,
                swarm_seeds: u("num_complete"),
                swarm_peers: u("num_incomplete"),
                connections,
                status: status_words(&state, &door),
                state: state.clone(),
                ratio: t.get("ratio").and_then(|v| v.as_f64()).unwrap_or(0.0),
                eta: t.get("eta").and_then(|v| v.as_i64()).unwrap_or(8_640_000),
                added_on: u("added_on"),
                completed_on: u("completion_on"),
                save_path: s("save_path"),
                who: who.clone(),
                from,
                trackers: u("trackers_count"),
                raise,
            };
            self.what_changed(&view, &settings, now, first_look);
            if settings.progress && downloading && !first_look {
                self.progress_to(&who, &view);
            }
            views.push(view);
        }

        // Removed in the window (or by its ratio rule): said once, and forgotten.
        let gone: Vec<(String, Owned)> = self.inner.lock().map(|i| i.owned.iter().filter(|(h, _)| !present.contains(*h)).map(|(h, o)| (h.clone(), o.clone())).collect()).unwrap_or_default();
        if !gone.is_empty() {
            for (hash, o) in &gone {
                let ratio_rule = settings.ratio_on && settings.at_ratio == "remove";
                self.notify(&o.person, "removed", &format!("Removed: {}", o.name), if ratio_rule { "Taken off the list (it reached its share ratio, or was removed in the window). The files stay." } else { "Taken off the list. The files stay unless they were deleted with it." }, hash, &o.name, None);
            }
            if let Ok(mut inner) = self.inner.lock() {
                for (hash, _) in &gone {
                    inner.owned.remove(hash);
                    inner.seen.remove(hash);
                }
                let owned = inner.owned.clone();
                drop(inner);
                let _ = write_json(&self.dir.join("who.json"), &owned);
            }
        }

        // The tunnel going down or coming back, said to whoever has a torrent running.
        let active: Vec<String> = views.iter().filter(|v| !v.state.starts_with("stopped") && !v.state.starts_with("paused")).map(|v| v.who.clone()).collect::<HashSet<_>>().into_iter().collect();
        let was = self.inner.lock().ok().and_then(|i| i.door_up);
        if was != Some(door.up) {
            if was.is_some() {
                for person in &active {
                    if door.up {
                        self.notify(person, "door", "Mullvad is back", &format!("Torrents go on, through {}.", if door.relay.is_empty() { "Mullvad" } else { &door.relay }), "", "", None);
                    } else {
                        self.notify(person, "door", "Torrents are waiting: Mullvad is down", "Nothing goes out any other way. They go on by themselves when the tunnel is back.", "", "", None);
                    }
                }
            }
            if let Ok(mut inner) = self.inner.lock() {
                inner.door_up = Some(door.up);
            }
        }

        if let Ok(mut inner) = self.inner.lock() {
            inner.client = Engine { running: true, version, problem: String::new() };
            inner.last = views;
            inner.first_look = false;
        }
        let _ = self.changed.send(now);
        true
    }

    /// Notices for what changed in one torrent since the last look, and the tracker guard.
    fn what_changed(&self, t: &TorrentView, settings: &Settings, now: u64, first_look: bool) {
        let (prev_state, prev_progress, tracker_due, cap_due, mut seen_flags) = {
            let Ok(mut inner) = self.inner.lock() else { return };
            let seen = inner.seen.entry(t.hash.clone()).or_default();
            if seen.added == 0 {
                seen.added = now;
                // Already finished when Castle first saw it: nothing to say about that.
                seen.finished_told = t.progress >= 1.0;
                seen.files_told = t.state != "metaDL" && t.state != "forcedMetaDL";
                seen.seeded_told = t.state.starts_with("stopped") && t.progress >= 1.0;
                seen.state = t.state.clone();
                seen.progress = t.progress;
            }
            seen.name = t.name.clone();
            seen.size = t.size;
            let tracker_due = settings.tracker_guard && (seen.trackers != t.trackers as i64 || now.saturating_sub(seen.trackers_checked) >= TRACKERS_EVERY_MS);
            if tracker_due {
                seen.trackers = t.trackers as i64;
                seen.trackers_checked = now;
            }
            let cap_due = t.raise.is_some() && now.saturating_sub(seen.cap_told) >= CAP_TOLD_EVERY_MS;
            if cap_due {
                seen.cap_told = now;
            }
            let prev = (seen.state.clone(), seen.progress);
            seen.state = t.state.clone();
            seen.progress = t.progress;
            (prev.0, prev.1, tracker_due, cap_due, (seen.files_told, seen.finished_told, seen.seeded_told, seen.problem_told, seen.stalled_told, seen.stalled_since))
        };
        let person = &t.who;
        let name = &t.name;

        if tracker_due {
            let removed = self.clean_running(&t.hash, &settings.blocked);
            if !removed.is_empty() {
                self.global.note("torrent.tracker-removed", &format!("\u{201c}{name}\u{201d}: {}.", removed.join("; ")));
                self.notify(person, "tracker", &format!("Tracker removed: {name}"), &removed.join("; "), &t.hash, name, None);
            }
        }
        if first_look {
            return;
        }
        // The file list arrived (a magnet link's metadata).
        if !seen_flags.0 && !matches!(t.state.as_str(), "metaDL" | "forcedMetaDL") && t.size > 0 {
            seen_flags.0 = true;
            self.notify(person, "files", &format!("Got the file list: {name}"), &format!("{} to download.", downloads::human(t.size)), &t.hash, name, None);
        }
        // Downloaded.
        if !seen_flags.1 && t.progress >= 1.0 && prev_progress < 1.0 {
            seen_flags.1 = true;
            let seeding = if settings.ratio_on { format!(" Sharing back until ratio {:.2}, then it {}.", settings.ratio_limit, if settings.at_ratio == "remove" { "is removed (the files stay)" } else { "stops" }) } else { String::new() };
            self.global.note("torrent.finished", &format!("{} has \u{201c}{name}\u{201d} ({}).", people_name(person), downloads::human(t.size)));
            self.notify(person, "finished", &format!("Downloaded: {name}"), &format!("{} in {}.{seeding}", downloads::human(t.size), t.save_path), &t.hash, name, None);
        }
        // Done seeding (stopped by its ratio).
        if !seen_flags.2 && t.progress >= 1.0 && (t.state == "stoppedUP" || t.state == "pausedUP") && !(prev_state == "stoppedUP" || prev_state == "pausedUP") {
            seen_flags.2 = true;
            let by_ratio = settings.ratio_on && t.ratio + 0.005 >= settings.ratio_limit;
            self.notify(person, "seeded", &format!("Done: {name}"), &if by_ratio { format!("Shared back to ratio {:.2}; it stopped, as set.", t.ratio) } else { "Stopped.".into() }, &t.hash, name, None);
        }
        // A problem.
        if matches!(t.state.as_str(), "error" | "missingFiles") {
            if !seen_flags.3 {
                seen_flags.3 = true;
                self.notify(person, "problem", &format!("Problem: {name}"), if t.state == "missingFiles" { "Its files are missing from the drive." } else { "qBittorrent stopped it with an error; open the qBittorrent window to see why." }, &t.hash, name, None);
            }
        } else {
            seen_flags.3 = false;
        }
        // Stalled: nothing coming in for a while, while it should be.
        if t.state == "stalledDL" || (t.state == "metaDL" && t.connections == 0) {
            if seen_flags.5 == 0 {
                seen_flags.5 = now;
            }
            if !seen_flags.4 && now.saturating_sub(seen_flags.5) >= STALLED_AFTER_MS {
                seen_flags.4 = true;
                let door = downloads::tunnel();
                let why = if !door.up { "Mullvad's tunnel is down, so nothing can come in.".to_string() } else { format!("{} seeds and {} peers known, none sending. It keeps trying.", t.swarm_seeds, t.swarm_peers) };
                self.notify(person, "stalled", &format!("Stalled: {name}"), &why, &t.hash, name, None);
            }
        } else if t.dl > 0 {
            seen_flags.5 = 0;
            seen_flags.4 = false;
        }
        // At its connection limit while the swarm has more.
        if cap_due {
            if let Some(r) = &t.raise {
                self.notify(person, "limit", &format!("Connection limit reached: {name}"), &format!("{} of {} connections in use, and the swarm has {} more. Raise the limit to {}?", t.connections, r.from, (t.swarm_seeds + t.swarm_peers).saturating_sub(t.connections), r.to), &t.hash, name, Some(r));
            }
        }
        if let Ok(mut inner) = self.inner.lock() {
            if let Some(seen) = inner.seen.get_mut(&t.hash) {
                seen.files_told = seen_flags.0;
                seen.finished_told = seen_flags.1;
                seen.seeded_told = seen_flags.2;
                seen.problem_told = seen_flags.3;
                seen.stalled_told = seen_flags.4;
                seen.stalled_since = seen_flags.5;
            }
        }
    }

    /// Keeps qBittorrent sealed, and the settings in step: what the window changed is taken
    /// in, what keeps the seal is put back.
    fn check_settings(&self, now: u64) {
        {
            let Ok(mut inner) = self.inner.lock() else { return };
            if now.saturating_sub(inner.settings_checked) < SETTINGS_EVERY_MS {
                return;
            }
            inner.settings_checked = now;
        }
        let Ok(p) = self.qbt.get_json("app/preferences") else { return };
        let mut put_back = serde_json::Map::new();
        let mut said = Vec::new();
        let proxy_ok = p.get("proxy_type").map(|v| v.as_str() == Some("SOCKS5") || v.as_i64() == Some(2)).unwrap_or(false)
            && p.get("proxy_ip").and_then(|v| v.as_str()) == Some(DOOR_IP)
            && p.get("proxy_port").and_then(|v| v.as_u64()) == Some(DOOR_PORT)
            && p.get("proxy_peer_connections").and_then(|v| v.as_bool()) == Some(true)
            && p.get("proxy_hostname_lookup").and_then(|v| v.as_bool()) != Some(false)
            && p.get("proxy_bittorrent").and_then(|v| v.as_bool()) != Some(false);
        if !proxy_ok {
            put_back.insert("proxy_type".into(), "SOCKS5".into());
            put_back.insert("proxy_ip".into(), DOOR_IP.into());
            put_back.insert("proxy_port".into(), DOOR_PORT.into());
            put_back.insert("proxy_peer_connections".into(), true.into());
            put_back.insert("proxy_hostname_lookup".into(), true.into());
            put_back.insert("proxy_bittorrent".into(), true.into());
            let key_file = std::env::var("CASTLE_TORRENT_SOCKS_KEY").unwrap_or_else(|_| DEFAULT_SOCKS_KEY_FILE.into());
            if let Ok(key) = std::fs::read_to_string(key_file) {
                put_back.insert("proxy_auth_enabled".into(), true.into());
                put_back.insert("proxy_username".into(), "castle".into());
                put_back.insert("proxy_password".into(), key.trim().into());
            }
            said.push("the proxy (torrents only leave through Mullvad)");
        }
        for (key, want, words) in [("upnp", false, "UPnP"), ("lsd", false, "local peer discovery")] {
            if p.get(key).and_then(|v| v.as_bool()) != Some(want) {
                put_back.insert(key.into(), want.into());
                said.push(words);
            }
        }
        // Sharing ends by the owner's ratio alone (a time limit of 0 would stop it at once).
        for key in ["max_seeding_time_enabled", "max_inactive_seeding_time_enabled"] {
            if p.get(key).and_then(|v| v.as_bool()) == Some(true) {
                put_back.insert(key.into(), false.into());
                if !said.contains(&"seeding time limits (sharing stops by the ratio)") {
                    said.push("seeding time limits (sharing stops by the ratio)");
                }
            }
        }
        if p.get("web_ui_address").and_then(|v| v.as_str()).is_some_and(|a| a != "127.0.0.1") {
            put_back.insert("web_ui_address".into(), "127.0.0.1".into());
            said.push("where its Web UI listens");
        }
        if !put_back.is_empty() && self.qbt.post_form("app/setPreferences", &[("json", &serde_json::Value::Object(put_back).to_string())]).is_ok() {
            let detail = format!("Changed in the qBittorrent window, and put back: {}.", said.join(", "));
            self.global.note("torrent.sealed", &detail);
            self.notify(people::OWNER, "settings", "Castle put a torrent setting back", &detail, "", "", None);
        }

        // The owner's settings: Castle's first push, or taking in the window's changes.
        let (settings, applied) = match self.inner.lock() {
            Ok(i) => (i.settings.clone(), i.applied.clone()),
            Err(_) => return,
        };
        let there = settings.from_qbt(&p);
        match applied {
            None => {
                if there != settings {
                    let _ = self.qbt.post_form("app/setPreferences", &[("json", &settings.to_qbt().to_string())]);
                }
                if let Ok(mut inner) = self.inner.lock() {
                    inner.applied = Some(settings);
                }
            }
            Some(applied) if there != applied => {
                let changes = applied.differences(&there);
                let taken = there.clone().checked().unwrap_or(there);
                if let Ok(mut inner) = self.inner.lock() {
                    inner.settings = taken.clone();
                    inner.applied = Some(taken);
                }
                let _ = self.save_settings_file();
                if !changes.is_empty() {
                    let detail = format!("Changed in the qBittorrent window: {}. Castle's Torrents settings now say the same.", changes.join(", "));
                    self.global.note("torrent.settings", &detail);
                    self.notify(people::OWNER, "settings", "Torrent settings changed in the window", &detail, "", "", None);
                }
            }
            Some(_) => {}
        }
    }
}

/// The next round limit above `from` that fits `need` (the swarm), up to qBittorrent's most.
fn next_limit(from: u32, need: u64) -> u32 {
    let mut to = (from as u64).saturating_mul(2).max(need.saturating_add(need / 10));
    to = to.div_ceil(500) * 500;
    to.min(MOST_CONNECTIONS as u64) as u32
}

fn person_tag(person: &str) -> String {
    let p: String = person.chars().filter(|c| c.is_ascii_alphanumeric() || matches!(c, '-' | '_' | '.')).take(64).collect();
    format!("castle-by-{}", if p.is_empty() { "owner" } else { &p })
}

fn people_name(person: &str) -> String {
    if person == people::OWNER { "The owner".into() } else { person.to_string() }
}

fn status_words(state: &str, door: &downloads::Tunnel) -> String {
    let waiting = if door.up { "" } else { " (Mullvad is down)" };
    match state {
        "downloading" | "forcedDL" => "Downloading".into(),
        "metaDL" | "forcedMetaDL" => format!("Getting the file list{waiting}"),
        "stalledDL" => format!("Waiting for peers{waiting}"),
        "uploading" | "forcedUP" => "Sharing back".into(),
        "stalledUP" => "Sharing back (no one asking)".into(),
        "stoppedUP" | "pausedUP" => "Done".into(),
        "stoppedDL" | "pausedDL" => "Stopped".into(),
        "queuedDL" | "queuedUP" => "Queued".into(),
        "checkingDL" | "checkingUP" | "checkingResumeData" => "Checking".into(),
        "moving" => "Moving".into(),
        "missingFiles" => "Files missing".into(),
        "error" => "Problem".into(),
        other => other.to_string(),
    }
}

fn write_json<T: Serialize>(path: &std::path::Path, value: &T) -> TResult<()> {
    let text = serde_json::to_string_pretty(value).map_err(|_| "could not write that down")?;
    let tmp = path.with_extension("tmp");
    std::fs::write(&tmp, text).map_err(|_| "could not write that down")?;
    std::fs::rename(&tmp, path).map_err(|_| "could not write that down".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn trackers_on_the_internet_pass() {
        for ok in ["udp://tracker.opentrackr.org:1337/announce", "https://tracker.example.org/announce", "http://93.184.216.34:6969/announce", "udp://[2606:4700::1111]:80"] {
            assert_eq!(tracker_verdict(ok, &[]), None, "{ok}");
        }
    }

    #[test]
    fn trackers_that_point_home_or_odd_fail() {
        for bad in [
            "udp://127.0.0.1:6969",
            "http://192.168.1.127:8787/api",
            "http://10.0.0.1/announce",
            "udp://100.126.21.33:80",
            "http://[::1]:8090/",
            "http://[fd00::1]/",
            "http://[::ffff:192.168.1.1]/",
            "http://localhost:8090/",
            "http://castle.tail4d7038.ts.net/",
            "http://printer.local/",
            "http://router/",
            "http://user:pass@tracker.example.org/",
            "ws://tracker.example.org/",
            "file:///etc/passwd",
            "http://abc.onion/announce",
            "http://0x7f.1/",
            "http://tracker.example.org:0/",
            "http://tracker.example.org/a b",
        ] {
            assert!(tracker_verdict(bad, &[]).is_some(), "{bad}");
        }
    }

    #[test]
    fn the_owners_block_list_holds() {
        let blocked = vec!["bad.example.com".to_string(), "*.evil.net".to_string(), "203.0.113.7".to_string()];
        assert!(tracker_verdict("udp://bad.example.com:80", &blocked).is_some());
        assert!(tracker_verdict("udp://x.y.evil.net:80", &blocked).is_some());
        assert!(tracker_verdict("udp://evil.net:80", &blocked).is_some());
        assert!(tracker_verdict("udp://notevil.net:80", &blocked).is_none());
        assert!(tracker_verdict("udp://good.example.com:80", &blocked).is_none());
    }

    #[test]
    fn magnets_are_cleaned_and_named() {
        let m = "magnet:?xt=urn:btih:C12FE1C06BBA254A9DC9F519B335AA7C1367A88A&dn=Debian&tr=udp%3A%2F%2Ftracker.opentrackr.org%3A1337&tr=http%3A%2F%2F192.168.1.1%2Fa&xs=http%3A%2F%2Fevil.example%2Fx.torrent&x.pe=10.0.0.2:6881&x.pe=93.184.216.34:6881&ws=http%3A%2F%2Flocalhost%2Fseed";
        let (clean, hash, removed) = clean_magnet(m, &[], true).unwrap();
        assert_eq!(hash, "c12fe1c06bba254a9dc9f519b335aa7c1367a88a");
        assert!(clean.contains("tracker.opentrackr.org"));
        assert!(clean.contains("dn=Debian"));
        assert!(clean.contains("x.pe=93.184.216.34"));
        assert!(!clean.contains("192.168"));
        assert!(!clean.contains("xs="));
        assert!(!clean.contains("10.0.0.2"));
        assert!(!clean.contains("localhost"));
        assert_eq!(removed.len(), 4, "{removed:?}");
    }

    #[test]
    fn not_a_magnet_is_refused() {
        assert!(clean_magnet("https://example.org/x.torrent", &[], true).is_err());
        assert!(clean_magnet("magnet:?dn=nothing", &[], true).is_err());
        assert!(clean_magnet("magnet:?xt=urn:btih:zz", &[], true).is_err());
    }

    #[test]
    fn base32_ids_become_hex() {
        // The same id as above, in base32.
        assert_eq!(base32_hex("YEX6DQDLXISUVHOJ6UM3GNNKPQJWPKEK").as_deref(), Some("c12fe1c06bba254a9dc9f519b335aa7c1367a88a"));
    }

    #[test]
    fn limits_rise_in_round_steps() {
        assert_eq!(next_limit(500, 800), 1000);
        assert_eq!(next_limit(10_000, 55_000), 60_500);
        assert_eq!(next_limit(60_000, 90_000), MOST_CONNECTIONS);
    }

    #[test]
    fn settings_default_to_the_owners_choice() {
        let s = Settings::default();
        assert_eq!((s.up_kib, s.down_kib, s.anonymous, s.max_connections, s.max_per_torrent, s.ratio_limit, s.at_ratio.as_str()), (100, 0, true, 10_000, 10_000, 0.10, "stop"));
        let q = s.to_qbt();
        assert_eq!(q["up_limit"], 102_400);
        assert_eq!(q["max_ratio_act"], 0);
        assert_eq!(s.from_qbt(&q), s);
    }

    #[test]
    fn settings_out_of_range_are_refused() {
        assert!(Settings { max_per_torrent: 0, ..Default::default() }.checked().is_err());
        assert!(Settings { ratio_limit: -1.0, ..Default::default() }.checked().is_err());
        assert!(Settings { blocked: vec!["a b".into()], ..Default::default() }.checked().is_err());
        assert_eq!(Settings { blocked: vec![" Bad.Example.com ".into(), "bad.example.com".into()], ..Default::default() }.checked().unwrap().blocked, vec!["bad.example.com"]);
    }
}

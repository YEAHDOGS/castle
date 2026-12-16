//! Docked phones: the Android devices plugged into the box, as Automation Stable shows them,
//! and driving one from far away: its screen as a picture, and taps, swipes, keys and text.
//!
//! Everything here goes through `adb`, the tool Android itself provides for a computer to
//! talk to a phone over its cable. The box runs one adb server (on a Castle box,
//! `castle-phones.service`); this module is only ever a client of it, so the daemon needs no
//! access to USB of its own. A phone has to have USB debugging on and to have accepted this
//! box once ("Always allow from this computer") before it says anything.
//!
//! Reading (`list`) changes nothing. It reads what the phone already knows about itself:
//!   * whether it is awake and locked, and how long ago its screen last came on and went off
//!   * how long ago a person last touched it (Android's own "last user activity")
//!   * battery, charging and temperature, whether Wi-Fi and Bluetooth are on, its screen size
//!
//! "Last reached" is this box's side of it: the last moment a phone answered the box.
//!
//! Driving (`screen`, `input`) is a remote screen built from pictures, not video: the app asks
//! for one picture after another (`adb exec-out screencap -p`, a PNG), and sends each touch as
//! one `adb shell input ...` command. On a phone on a USB 2 cable that is one or two pictures
//! a second; good enough to answer a message or tap through a game's menu, not to play one.
//!
//! The one dangerous part is text. `adb shell` joins its arguments with spaces and hands the
//! line to `sh -c` on the phone, so whatever a person types would be read by a shell. How it
//! is made safe (see `text_command`):
//!   * only printable ASCII is sent; other characters are left out and the caller is told
//!     which. Control characters (newline, escape, ...) are refused outright: Enter and Tab
//!     are keys, sent as keys.
//!   * each piece is wrapped in single quotes for the phone's `sh`, a quote inside written as
//!     `'\''`. Inside single quotes `sh` reads nothing: no `$()`, backticks, `;` or `&&`.
//!   * `input text` itself reads `%s` as a space, and nothing else. Spaces are sent as `%s`
//!     (the one form every Android version takes), and a typed `%` followed by a typed `s`
//!     is split into two `input text` commands so it cannot turn into a space.
//!
//! The serial is checked against `[A-Za-z0-9._:-]` and against the phones adb lists right now
//! before anything is sent, and it is only ever an argument to adb on the box, never part of
//! the phone's shell line. Taps are bounded to the screen.
//!
//! What this does not protect against: anyone the box lets call `/docked/input` (admins only)
//! can do anything on the phone a person holding it could, short of what its lock screen
//! asks. The pictures cross the box's own connection like every other answer; they are not
//! encrypted here. A phone's lock screen is the phone's business: if it has a PIN, the PIN
//! has to be typed, and it passes through as text (never written to the activity record).

use std::{
    collections::HashMap,
    ffi::OsString,
    io::Read,
    process::{Command, Stdio},
    sync::{Arc, LazyLock, Mutex, mpsc},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

pub mod dark;
pub mod tasks;
pub mod used;

/// A phone that does not answer in this long is shown as not answering, not waited for.
const ADB_TIMEOUT: Duration = Duration::from_secs(8);
/// After adb has finished printing, how long it may take to exit.
const ADB_EXIT: Duration = Duration::from_secs(2);
const ADB_POLL: Duration = Duration::from_millis(20);
/// The most one text answer may be. A phone's `dumpsys` is far smaller.
const MAX_ANSWER: usize = 1 << 20;
/// The most one picture may be. A 1440×3200 screen as a PNG is a few megabytes at worst.
const MAX_PICTURE: usize = 16 << 20;
/// Between the answers to the questions asked of a phone in one go.
const MARK: &str = "---castle---";
/// The most characters one text call may carry.
pub const MAX_TEXT: usize = 500;
/// The longest a swipe may take, in milliseconds.
const MAX_SWIPE_MS: u32 = 5000;
const SWIPE_MS: u32 = 300;
/// A long press: a swipe that does not move, held this long.
const LONG_PRESS_MS: u32 = 650;
/// Taps are bounded to this when the phone would not say its size.
const UNKNOWN_SIDE: u32 = 8192;
/// How long the list of phones adb gave is trusted before a call asks again.
const DEVICES_FOR: Duration = Duration::from_secs(2);
const PNG_SIGNATURE: &[u8] = b"\x89PNG\r\n\x1a\n";
#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

#[derive(Serialize, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Phone {
    /// The phone's serial number: how adb names it.
    pub id: String,
    pub name: String,
    /// ready, locked (it has not accepted this box yet), or offline.
    pub state: &'static str,
    pub android: String,
    pub battery: Option<u8>,
    pub charging: bool,
    /// The most the port it is on will give it, in milliamps. A phone that works harder
    /// than this drains while plugged in.
    pub charge_milliamps: Option<u32>,
    pub celsius: Option<f32>,
    pub awake: Option<bool>,
    /// Whether its lock screen is up (not whether it has a PIN).
    pub screen_locked: Option<bool>,
    /// Its screen in pixels, upright.
    pub screen_width: Option<u32>,
    pub screen_height: Option<u32>,
    /// Seconds since the screen last came on, last went off, and since a person last touched it.
    pub screen_on_ago: Option<u64>,
    pub screen_off_ago: Option<u64>,
    pub touched_ago: Option<u64>,
    /// Seconds since the phone started.
    pub up: Option<u64>,
    pub wifi: Option<bool>,
    pub bluetooth: Option<bool>,
    /// When it last answered this box, in milliseconds since 1970. 0 when it did not.
    pub reached: u64,
    /// When Castle last used it from afar (a tap, typing, its tasks started), in milliseconds
    /// since 1970, and what that was (docked/used.rs). None when Castle never has.
    pub used_at: Option<u64>,
    pub used_how: Option<String>,
    /// Whether Android's last touch (`touched_ago`) was that use rather than a person.
    pub touched_by_castle: Option<bool>,
    /// Whether it is in dark mode (docked/dark.rs): lowest brightness, never sleeping.
    pub dark: Option<bool>,
}

#[derive(Serialize)]
pub struct Docked {
    /// False when the box has no adb to ask with; `reason` says so.
    pub available: bool,
    pub reason: String,
    pub phones: Vec<Phone>,
}

// ---------------------------------------------------------------------------------------
// Running adb
// ---------------------------------------------------------------------------------------

/// The adb program: `CASTLE_ADB`, or `adb` on the path. `lead` is put before every call's
/// own arguments (tests run a stand-in script through a shell this way).
pub struct Adb {
    program: OsString,
    lead: Vec<OsString>,
}

impl Adb {
    pub fn from_env() -> Self {
        Self { program: std::env::var_os("CASTLE_ADB").unwrap_or_else(|| "adb".into()), lead: Vec::new() }
    }

    fn command(&self) -> Command {
        let mut cmd = crate::service_paths::command(&self.program);
        #[cfg(windows)]
        {
            use std::os::windows::process::CommandExt;
            cmd.creation_flags(CREATE_NO_WINDOW);
        }
        cmd.args(&self.lead).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
        cmd
    }

    /// Runs adb and returns what it printed, or None when it is missing, fails, takes too
    /// long or prints more than `cap` bytes. What it prints is read while it runs, so a big
    /// picture cannot fill the pipe and stall it.
    fn run(&self, args: &[&str], cap: usize) -> Option<Vec<u8>> {
        let mut child = self.command().args(args).spawn().ok()?;
        let Some(mut out) = child.stdout.take() else {
            let _ = child.kill();
            let _ = child.wait();
            return None;
        };
        let (tx, rx) = mpsc::channel();
        std::thread::spawn(move || {
            let mut bytes = Vec::new();
            let read = (&mut out).take(cap as u64 + 1).read_to_end(&mut bytes);
            let _ = tx.send(read.map(|_| bytes));
        });
        let printed = match rx.recv_timeout(ADB_TIMEOUT) {
            Ok(Ok(bytes)) if bytes.len() <= cap => bytes,
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        };
        let finished = Instant::now();
        loop {
            match child.try_wait() {
                Ok(Some(status)) => return status.success().then_some(printed),
                Ok(None) if finished.elapsed() < ADB_EXIT => std::thread::sleep(ADB_POLL),
                _ => {
                    let _ = child.kill();
                    let _ = child.wait();
                    return None;
                }
            }
        }
    }

    /// Runs adb for text.
    fn ask(&self, args: &[&str]) -> Option<String> {
        self.run(args, MAX_ANSWER).map(|out| String::from_utf8_lossy(&out).replace('\r', ""))
    }
}

// ---------------------------------------------------------------------------------------
// What the box remembers between calls
// ---------------------------------------------------------------------------------------

#[derive(Default)]
struct Memory {
    /// The phones adb said were ready, when, and from which adb.
    devices: Option<(OsString, Instant, Vec<String>)>,
    /// Each phone's screen (width, height), as it last said.
    sizes: HashMap<String, (u32, u32)>,
    /// One lock a phone, so its taps go one at a time and keep their order.
    locks: HashMap<String, Arc<Mutex<()>>>,
}

static MEMORY: LazyLock<Mutex<Memory>> = LazyLock::new(|| Mutex::new(Memory::default()));

fn remember_size(serial: &str, size: (u32, u32)) {
    if let Ok(mut memory) = MEMORY.lock() {
        memory.sizes.insert(serial.to_string(), size);
    }
}

fn lock_for(serial: &str) -> Arc<Mutex<()>> {
    let mut memory = MEMORY.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    memory.locks.entry(serial.to_string()).or_default().clone()
}

// ---------------------------------------------------------------------------------------
// Reading the phones
// ---------------------------------------------------------------------------------------

/// The lines of `adb devices -l` as (serial, adb's state, model).
fn parse_devices(text: &str) -> Vec<(String, String, String)> {
    text.lines()
        .skip_while(|line| !line.starts_with("List of devices"))
        .skip(1)
        .filter_map(|line| {
            let mut parts = line.split_whitespace();
            let (serial, state) = (parts.next()?, parts.next()?);
            let model = parts.find_map(|p| p.strip_prefix("model:")).unwrap_or("").replace('_', " ");
            Some((serial.to_string(), state.to_string(), model.split_whitespace().collect::<Vec<_>>().join(" ")))
        })
        .collect()
}

/// The value after `key` on the first line that starts with it.
fn field<'a>(text: &'a str, key: &str) -> Option<&'a str> {
    text.lines().map(str::trim).find_map(|line| line.strip_prefix(key)).map(str::trim)
}

/// true or false after `key`, wherever on a line it is: "mShowingDream=false mDreamingLockscreen=true".
fn flag(text: &str, key: &str) -> Option<bool> {
    let after = &text[text.find(key)? + key.len()..];
    if after.starts_with("true") {
        Some(true)
    } else if after.starts_with("false") {
        Some(false)
    } else {
        None
    }
}

/// "886201 (71796 ms ago)" -> 71 (seconds).
fn seconds_ago(value: Option<&str>) -> Option<u64> {
    let inside = value?.split_once('(')?.1;
    inside.split_whitespace().next()?.parse::<u64>().ok().map(|ms| ms / 1000)
}

/// `wm size`: "Physical size: 720x1604", and "Override size: ..." when it was changed, which wins.
fn parse_size(text: &str) -> Option<(u32, u32)> {
    let size = field(text, "Override size:").or_else(|| field(text, "Physical size:"))?;
    let (w, h) = size.split_once('x')?;
    let (w, h) = (w.trim().parse::<u32>().ok()?, h.trim().parse::<u32>().ok()?);
    (w > 0 && h > 0 && w <= UNKNOWN_SIDE && h <= UNKNOWN_SIDE).then_some((w, h))
}

/// Fills a phone in from the answers to `questions()`, in order.
fn read_answers(phone: &mut Phone, answers: &str) {
    let mut parts = answers.split(MARK).map(str::trim);
    let mut next = || parts.next().unwrap_or("");
    let (model, android, battery, power, uptime) = (next(), next(), next(), next(), next());
    let (wifi, bluetooth, size, lock, dark) = (next(), next(), next(), next(), next());
    if !model.is_empty() {
        phone.name = model.to_string();
    }
    phone.android = android.to_string();
    phone.battery = field(battery, "level:").and_then(|v| v.parse().ok());
    // 2 is charging and 5 is full, in Android's BatteryManager.
    phone.charging = matches!(field(battery, "status:"), Some("2" | "5"));
    phone.charge_milliamps = field(battery, "Max charging current:").and_then(|v| v.parse::<u32>().ok()).map(|microamps| microamps / 1000);
    phone.celsius = field(battery, "temperature:").and_then(|v| v.parse::<f32>().ok()).map(|tenths| tenths / 10.0);
    phone.awake = field(power, "mWakefulness=").map(|w| w == "Awake");
    phone.screen_on_ago = seconds_ago(field(power, "mLastWakeTime="));
    phone.screen_off_ago = seconds_ago(field(power, "mLastSleepTime="));
    phone.touched_ago = seconds_ago(field(power, "lastUserActivityTime="));
    phone.up = uptime.split_whitespace().next().and_then(|s| s.parse::<f64>().ok()).map(|s| s as u64);
    phone.wifi = wifi.parse::<u8>().ok().map(|n| n != 0);
    phone.bluetooth = bluetooth.parse::<u8>().ok().map(|n| n != 0);
    if let Some((w, h)) = parse_size(size) {
        (phone.screen_width, phone.screen_height) = (Some(w), Some(h));
    }
    // Android has said this in different places over the years; the first one found counts.
    phone.screen_locked = ["mScreenLocked=", "mDreamingLockscreen=", "mShowingLockscreen="].iter().find_map(|key| flag(lock, key));
    phone.dark = dark::read(dark);
}

/// One line sent to the phone's shell, so a phone is asked once, not nine times.
fn questions() -> String {
    [
        "getprop ro.product.model",
        "getprop ro.build.version.release",
        "dumpsys battery",
        "dumpsys power | grep -E 'mWakefulness=|mLastWakeTime=|mLastSleepTime=|lastUserActivityTime='",
        "cat /proc/uptime",
        "settings get global wifi_on",
        "settings get global bluetooth_on",
        "wm size",
        "{ dumpsys deviceidle | grep -m1 'mScreenLocked='; dumpsys window | grep -m1 -E 'mDreamingLockscreen=|mShowingLockscreen='; } 2>/dev/null",
        dark::QUESTION,
    ]
    .join(&format!("; echo {MARK}; "))
}

/// Every phone plugged into the box, with what each says of itself.
pub fn list() -> Docked {
    let adb = Adb::from_env();
    let Some(devices) = adb.ask(&["devices", "-l"]) else {
        return Docked { available: false, reason: "The box has no adb, or its adb server is not running.".into(), phones: Vec::new() };
    };
    let ask_each = questions();
    let phones = parse_devices(&devices)
        .into_iter()
        .map(|(serial, state, model)| {
            let mut phone = Phone { id: serial.clone(), name: model, state: if state == "unauthorized" { "locked" } else { "offline" }, ..Phone::default() };
            if state == "device" {
                if let Some(answers) = adb.ask(&["-s", &serial, "shell", &ask_each]) {
                    read_answers(&mut phone, &answers);
                    phone.state = "ready";
                    phone.reached = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
                    if let (Some(w), Some(h)) = (phone.screen_width, phone.screen_height) {
                        remember_size(&serial, (w, h));
                    }
                }
            }
            phone
        })
        .collect();
    Docked { available: true, reason: String::new(), phones }
}

// ---------------------------------------------------------------------------------------
// Driving a phone
// ---------------------------------------------------------------------------------------

/// Why a call to drive a phone was not done.
#[derive(Debug, PartialEq)]
pub enum Refused {
    /// The call itself is wrong: says what.
    Bad(String),
    /// No phone by that serial is plugged in and ready now.
    NotDocked,
    /// The phone was asked and did not answer.
    NoAnswer,
}

impl Refused {
    pub fn message(&self) -> String {
        match self {
            Self::Bad(why) => why.clone(),
            Self::NotDocked => "that phone is not docked to the box now".into(),
            Self::NoAnswer => "the phone did not answer".into(),
        }
    }
}

fn bad(why: &str) -> Refused {
    Refused::Bad(why.into())
}

/// adb's names for phones: letters, digits and `._:-` (a phone on Wi-Fi is host:port).
pub fn valid_serial(serial: &str) -> bool {
    !serial.is_empty() && serial.len() <= 64 && serial.bytes().all(|b| b.is_ascii_alphanumeric() || b"._:-".contains(&b))
}

/// Whether adb lists this phone as ready now. adb is asked at most once every two seconds.
fn is_docked(adb: &Adb, serial: &str) -> bool {
    let known = MEMORY.lock().ok().and_then(|memory| match &memory.devices {
        Some((program, at, ready)) if *program == adb.program && at.elapsed() < DEVICES_FOR => Some(ready.iter().any(|s| s == serial)),
        _ => None,
    });
    if let Some(known) = known {
        return known;
    }
    let Some(text) = adb.ask(&["devices"]) else { return false };
    let ready: Vec<String> = parse_devices(&text).into_iter().filter(|(_, state, _)| state == "device").map(|(s, _, _)| s).collect();
    let docked = ready.iter().any(|s| s == serial);
    if let Ok(mut memory) = MEMORY.lock() {
        memory.devices = Some((adb.program.clone(), Instant::now(), ready));
    }
    docked
}

fn checked(adb: &Adb, serial: &str) -> Result<(), Refused> {
    if !valid_serial(serial) {
        return Err(bad("that is not a phone's serial"));
    }
    if !is_docked(adb, serial) { Err(Refused::NotDocked) } else { Ok(()) }
}

/// The phone's screen right now, as a PNG.
pub fn screen(serial: &str) -> Result<Vec<u8>, Refused> {
    screen_with(&Adb::from_env(), serial)
}

// ---------------------------------------------------------------------------------------
// What is on the screen, in words
// ---------------------------------------------------------------------------------------

/// The most things one screen's words may list.
const MAX_ITEMS: usize = 300;
/// Characters kept of one thing's words.
const ITEM_CHARS: usize = 300;

/// One thing on a phone's screen a person could read or tap, from Android's own account of
/// the screen (`uiautomator dump`): the same words a screen reader says.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct OnScreen {
    /// The words it shows.
    pub text: String,
    /// What a screen reader says for it: the name of an icon-only button or a picture.
    pub label: String,
    /// The app's own name for it, when it has one (`com.example:id/send`).
    pub id: String,
    /// Tapping it does something.
    pub tappable: bool,
    /// Its middle, in the screen's pixels: where a tap on it lands.
    pub x: u32,
    pub y: u32,
}

/// A phone's screen in words: the app in front and what it shows, top to bottom.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct ScreenWords {
    /// The app in front (its package name), or empty when Android did not say.
    pub app: String,
    pub items: Vec<OnScreen>,
    /// More things were on the screen than are listed.
    pub more: bool,
}

/// What is on the phone's screen right now, in words. Reads only: Android describes the
/// screen to /dev/tty and nothing is written on the phone. A screen an app keeps secret
/// (a bank app, a password box) comes back with fewer words, as it would to a screen reader.
pub fn screen_words(serial: &str) -> Result<ScreenWords, Refused> {
    screen_words_with(&Adb::from_env(), serial)
}

fn screen_words_with(adb: &Adb, serial: &str) -> Result<ScreenWords, Refused> {
    checked(adb, serial)?;
    let dump = adb.ask(&["-s", serial, "exec-out", "uiautomator", "dump", "/dev/tty"]).ok_or(Refused::NoAnswer)?;
    read_screen(&dump).ok_or(Refused::NoAnswer)
}

/// Reads `uiautomator dump`'s XML: each `<node ...>` with words, or that can be tapped and has
/// a name, becomes one `OnScreen`. Android writes its XML on one line with every value in
/// double quotes and `<`, `>` and `"` escaped inside them, which is all this needs to know.
fn read_screen(dump: &str) -> Option<ScreenWords> {
    let start = dump.find("<hierarchy")?;
    let mut words = ScreenWords { app: String::new(), items: Vec::new(), more: false };
    let mut first_app = String::new();
    for tag in dump[start..].split('<').skip(1) {
        let Some(attrs) = tag.strip_prefix("node ") else { continue };
        let attrs = attrs.split('>').next().unwrap_or(attrs);
        let package = attribute(attrs, "package");
        if first_app.is_empty() {
            first_app.clone_from(&package);
        }
        // The status bar and the navigation bar belong to the system; the app in front is
        // the first package that is not it.
        if words.app.is_empty() && !package.is_empty() && package != "com.android.systemui" {
            words.app = package;
        }
        let text = clip(attribute(attrs, "text"));
        let label = clip(attribute(attrs, "content-desc"));
        let id = clip(attribute(attrs, "resource-id"));
        let tappable = attribute(attrs, "clickable") == "true" || attribute(attrs, "long-clickable") == "true";
        if text.trim().is_empty() && label.trim().is_empty() && !(tappable && !id.is_empty()) {
            continue;
        }
        let Some((x, y)) = middle(&attribute(attrs, "bounds")) else { continue };
        if words.items.len() >= MAX_ITEMS {
            words.more = true;
            break;
        }
        words.items.push(OnScreen { text, label, id, tappable, x, y });
    }
    if words.app.is_empty() {
        words.app = first_app;
    }
    Some(words)
}

/// The value of ` key="..."` in a tag's attributes, unescaped; empty when it is not there.
fn attribute(attrs: &str, key: &str) -> String {
    let needle = format!(" {key}=\"");
    let padded = format!(" {attrs}");
    let Some(at) = padded.find(&needle) else { return String::new() };
    let rest = &padded[at + needle.len()..];
    unescape(&rest[..rest.find('"').unwrap_or(rest.len())])
}

/// XML's escapes: the five named ones and numbered characters. Anything else is kept as is.
fn unescape(value: &str) -> String {
    let mut out = String::with_capacity(value.len());
    let mut rest = value;
    while let Some(at) = rest.find('&') {
        out.push_str(&rest[..at]);
        rest = &rest[at..];
        let Some(end) = rest.find(';').filter(|e| *e <= 10) else {
            out.push('&');
            rest = &rest[1..];
            continue;
        };
        let name = &rest[1..end];
        let ch = match name {
            "amp" => Some('&'),
            "lt" => Some('<'),
            "gt" => Some('>'),
            "quot" => Some('"'),
            "apos" => Some('\''),
            _ => name
                .strip_prefix("#x")
                .map(|hex| u32::from_str_radix(hex, 16).ok())
                .unwrap_or_else(|| name.strip_prefix('#').and_then(|dec| dec.parse().ok()))
                .and_then(char::from_u32),
        };
        match ch {
            Some(ch) => {
                out.push(ch);
                rest = &rest[end + 1..];
            }
            None => {
                out.push('&');
                rest = &rest[1..];
            }
        }
    }
    out.push_str(rest);
    out
}

fn clip(text: String) -> String {
    if text.chars().count() <= ITEM_CHARS { text } else { text.chars().take(ITEM_CHARS).chain(['…']).collect() }
}

/// The middle of Android's `[left,top][right,bottom]`.
fn middle(bounds: &str) -> Option<(u32, u32)> {
    let numbers: Vec<u32> = bounds.split(|c: char| !c.is_ascii_digit()).filter(|s| !s.is_empty()).map(|s| s.parse().ok()).collect::<Option<_>>()?;
    match numbers[..] {
        [left, top, right, bottom] if right >= left && bottom >= top => Some(((left + right) / 2, (top + bottom) / 2)),
        _ => None,
    }
}

fn screen_with(adb: &Adb, serial: &str) -> Result<Vec<u8>, Refused> {
    checked(adb, serial)?;
    let picture = adb.run(&["-s", serial, "exec-out", "screencap", "-p"], MAX_PICTURE).ok_or(Refused::NoAnswer)?;
    if !picture.starts_with(PNG_SIGNATURE) {
        return Err(Refused::NoAnswer);
    }
    Ok(picture)
}

/// The keys a caller may press, by name, and Android's key code for each.
const KEYS: [(&str, u16); 17] = [
    ("home", 3),
    ("back", 4),
    ("recents", 187),
    ("power", 26),
    ("wake", 224),
    ("sleep", 223),
    ("volumeUp", 24),
    ("volumeDown", 25),
    ("enter", 66),
    ("delete", 67),
    ("tab", 61),
    ("escape", 111),
    ("up", 19),
    ("down", 20),
    ("left", 21),
    ("right", 22),
    ("menu", 82),
];
/// Not a key: wakes the phone and swipes up from the bottom, as a thumb opens a lock screen.
const UNLOCK: &str = "unlock";
const WAKE: u16 = 224;

fn key_code(name: &str) -> Option<u16> {
    KEYS.iter().find(|(n, _)| *n == name).map(|(_, code)| *code)
}

/// A call to `/docked/input`: the phone, and what to do on it.
#[derive(Deserialize)]
pub struct InputBody {
    pub serial: String,
    #[serde(flatten)]
    pub action: Action,
}

/// Coordinates are the phone's own screen pixels, from its top left.
#[derive(Deserialize, Debug)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Action {
    Tap { x: f64, y: f64 },
    LongPress { x: f64, y: f64 },
    Swipe { x1: f64, y1: f64, x2: f64, y2: f64, ms: Option<u32> },
    Key { name: String },
    Text { text: String },
}

/// What the box answers a call with: the characters it left out, if any.
#[derive(Serialize, Debug, PartialEq, Default)]
pub struct Done {
    pub skipped: String,
}

/// A coordinate on a screen whose longer side is `side` (either way up: a phone turned on its
/// side has the same pixels, the other way round).
fn coordinate(value: f64, side: u32) -> Result<u32, Refused> {
    if !value.is_finite() || value < 0.0 || value >= side as f64 {
        return Err(bad("that point is off the phone's screen"));
    }
    Ok(value as u32)
}

/// What to run in the phone's shell for an action, and the characters left out of a text.
/// `size` is the phone's screen (width, height), upright.
pub(crate) fn plan(action: &Action, size: (u32, u32)) -> Result<(String, String), Refused> {
    let side = size.0.max(size.1);
    let at = |x: f64, y: f64| -> Result<(u32, u32), Refused> { Ok((coordinate(x, side)?, coordinate(y, side)?)) };
    let command = match action {
        Action::Tap { x, y } => {
            let (x, y) = at(*x, *y)?;
            format!("input tap {x} {y}")
        }
        Action::LongPress { x, y } => {
            let (x, y) = at(*x, *y)?;
            format!("input swipe {x} {y} {x} {y} {LONG_PRESS_MS}")
        }
        Action::Swipe { x1, y1, x2, y2, ms } => {
            let ((x1, y1), (x2, y2)) = (at(*x1, *y1)?, at(*x2, *y2)?);
            let ms = ms.unwrap_or(SWIPE_MS);
            if ms == 0 || ms > MAX_SWIPE_MS {
                return Err(bad("a swipe takes between 1 and 5000 milliseconds"));
            }
            format!("input swipe {x1} {y1} {x2} {y2} {ms}")
        }
        Action::Key { name } if name == UNLOCK => {
            let (w, h) = size;
            format!("input keyevent {WAKE}; input swipe {} {} {} {} 250", w / 2, h * 9 / 10, w / 2, h * 3 / 10)
        }
        Action::Key { name } => {
            let code = key_code(name).ok_or_else(|| bad("there is no such key"))?;
            format!("input keyevent {code}")
        }
        Action::Text { text } => return text_command(text),
    };
    Ok((command, String::new()))
}

/// Wraps text in single quotes for `sh`: inside them nothing is read but the closing quote,
/// and a quote of its own is written as `'\''` (close, an escaped quote, open again).
fn sh_quote(text: &str) -> String {
    format!("'{}'", text.replace('\'', r"'\''"))
}

/// The phone's shell line that types `text`, and the characters left out (not printable
/// ASCII, which `input text` cannot type). See the module comment for why it is built so.
fn text_command(text: &str) -> Result<(String, String), Refused> {
    if text.chars().count() > MAX_TEXT {
        return Err(bad("send at most 500 characters at a time"));
    }
    if text.chars().any(char::is_control) {
        return Err(bad("control characters cannot be typed: send Enter and Tab as keys"));
    }
    let mut skipped = String::new();
    let mut runs: Vec<String> = Vec::new();
    let mut run = String::new();
    let mut last = None;
    for ch in text.chars() {
        if !(' '..='~').contains(&ch) {
            if !skipped.contains(ch) {
                skipped.push(ch);
            }
            continue;
        }
        // `input text` turns % then s into a space: a typed one goes in a command of its own.
        if ch == 's' && last == Some('%') && !run.is_empty() {
            runs.push(std::mem::take(&mut run));
        }
        if ch == ' ' {
            run.push_str("%s");
        } else {
            run.push(ch);
        }
        last = Some(ch);
    }
    if !run.is_empty() {
        runs.push(run);
    }
    let command = runs.iter().map(|run| format!("input text {}", sh_quote(run))).collect::<Vec<_>>().join("; ");
    Ok((command, skipped))
}

/// The phone's screen size, from memory or by asking it.
fn size_of(adb: &Adb, serial: &str) -> (u32, u32) {
    if let Some(size) = MEMORY.lock().ok().and_then(|memory| memory.sizes.get(serial).copied()) {
        return size;
    }
    match adb.ask(&["-s", serial, "shell", "wm size"]).as_deref().and_then(parse_size) {
        Some(size) => {
            remember_size(serial, size);
            size
        }
        None => (UNKNOWN_SIDE, UNKNOWN_SIDE),
    }
}

/// Does one action on a docked phone.
pub fn input(body: &InputBody) -> Result<Done, Refused> {
    input_with(&Adb::from_env(), body)
}

fn input_with(adb: &Adb, body: &InputBody) -> Result<Done, Refused> {
    // The text is checked before adb is asked anything.
    if let Action::Text { text } = &body.action {
        text_command(text)?;
    }
    checked(adb, &body.serial)?;
    let needs_size = !matches!(&body.action, Action::Text { .. }) && !matches!(&body.action, Action::Key { name } if name != UNLOCK);
    let size = if needs_size { size_of(adb, &body.serial) } else { (UNKNOWN_SIDE, UNKNOWN_SIDE) };
    let (command, skipped) = plan(&body.action, size)?;
    if !command.is_empty() {
        let lock = lock_for(&body.serial);
        let _one_at_a_time = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        adb.run(&["-s", &body.serial, "shell", &command], MAX_ANSWER).ok_or(Refused::NoAnswer)?;
    }
    Ok(Done { skipped })
}

/// What the activity record says of a call to `/docked/input`: what kind of thing was done,
/// never what was typed. A password typed on the phone passes through here.
pub fn recorded(body: &[u8]) -> String {
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_slice(body) else { return String::new() };
    let text = |key: &str| fields.get(key).and_then(|v| v.as_str()).unwrap_or("");
    let what = match text("action") {
        "tap" => "tap".to_string(),
        "longPress" => "long press".to_string(),
        "swipe" => "swipe".to_string(),
        "key" => match text("name") {
            name if name == UNLOCK || key_code(name).is_some() => format!("key {name}"),
            _ => "key".to_string(),
        },
        "text" => format!("text, {} characters", text("text").chars().count()),
        _ => "unknown".to_string(),
    };
    let serial = text("serial");
    if valid_serial(serial) && serial.len() >= 4 { format!("{what} on …{}", &serial[serial.len() - 4..]) } else { what }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_screen_is_read_as_words_with_where_to_tap() {
        let dump = concat!(
            "<?xml version='1.0' encoding='UTF-8' standalone='yes' ?><hierarchy rotation=\"0\">",
            "<node index=\"0\" text=\"\" resource-id=\"\" class=\"android.widget.FrameLayout\" package=\"com.android.systemui\" content-desc=\"\" clickable=\"false\" bounds=\"[0,0][720,40]\">",
            "<node index=\"0\" text=\"9:41\" resource-id=\"com.android.systemui:id/clock\" package=\"com.android.systemui\" content-desc=\"\" clickable=\"false\" bounds=\"[10,0][90,40]\" /></node>",
            "<node index=\"1\" text=\"\" resource-id=\"\" class=\"android.widget.FrameLayout\" package=\"com.example.notes\" content-desc=\"\" clickable=\"false\" bounds=\"[0,40][720,1604]\">",
            "<node index=\"0\" text=\"Milk &amp; bread &lt;2&gt; &quot;today&quot; &#233;t&#xE9;\" resource-id=\"\" package=\"com.example.notes\" content-desc=\"\" clickable=\"false\" bounds=\"[0,100][720,200]\" />",
            "<node index=\"1\" text=\"\" resource-id=\"com.example.notes:id/send\" package=\"com.example.notes\" content-desc=\"Send\" clickable=\"true\" bounds=\"[600,1500][700,1580]\" />",
            "<node index=\"2\" text=\"\" resource-id=\"com.example.notes:id/menu\" package=\"com.example.notes\" content-desc=\"\" clickable=\"true\" bounds=\"[0,1500][100,1580]\" />",
            "<node index=\"3\" text=\"\" resource-id=\"\" package=\"com.example.notes\" content-desc=\"\" clickable=\"true\" bounds=\"[0,0][1,1]\" />",
            "<node index=\"4\" text=\"broken\" resource-id=\"\" package=\"com.example.notes\" content-desc=\"\" clickable=\"false\" bounds=\"nonsense\" />",
            "</node></hierarchy>UI hierchary dumped to: /dev/tty\n"
        );
        let words = read_screen(dump).unwrap();
        assert_eq!(words.app, "com.example.notes", "the system bar is not the app in front");
        assert!(!words.more);
        let shown: Vec<(&str, &str, bool, u32, u32)> = words.items.iter().map(|i| (i.text.as_str(), i.label.as_str(), i.tappable, i.x, i.y)).collect();
        assert_eq!(
            shown,
            [
                ("9:41", "", false, 50, 20),
                ("Milk & bread <2> \"today\" été", "", false, 360, 150),
                ("", "Send", true, 650, 1540),
                ("", "", true, 50, 1540),
            ],
            "a nameless tap target and one with no place are left out"
        );
        assert_eq!(words.items[3].id, "com.example.notes:id/menu");
        assert_eq!(read_screen("ERROR: could not get idle state."), None);
    }

    #[test]
    fn a_crowded_screen_is_cut_and_says_so() {
        let node = "<node text=\"row\" package=\"p\" bounds=\"[0,0][10,10]\" />";
        let dump = format!("<hierarchy>{}</hierarchy>", node.repeat(MAX_ITEMS + 5));
        let words = read_screen(&dump).unwrap();
        assert_eq!((words.items.len(), words.more), (MAX_ITEMS, true));
        let long = format!("<hierarchy><node text=\"{}\" bounds=\"[0,0][2,2]\" /></hierarchy>", "y".repeat(400));
        assert_eq!(read_screen(&long).unwrap().items[0].text.chars().count(), ITEM_CHARS + 1);
        assert_eq!(unescape("a & b &bogus; &#xZZ; &;"), "a & b &bogus; &#xZZ; &;");
        assert_eq!(middle("[0,0][10]"), None);
        assert_eq!(middle("[10,10][0,0]"), None);
    }

    #[test]
    fn the_device_list_gives_serial_state_and_a_readable_model() {
        let text = "* daemon started successfully\nList of devices attached\nTEST28 device usb:3-3 product:kansas_g_sys model:moto_g___2025 device:kansas transport_id:1\nR58M unauthorized usb:1-2 transport_id:2\n\n";
        assert_eq!(
            parse_devices(text),
            [("TEST28".to_string(), "device".to_string(), "moto g 2025".to_string()), ("R58M".to_string(), "unauthorized".to_string(), String::new())]
        );
        assert!(parse_devices("List of devices attached\n\n").is_empty());
    }

    #[test]
    fn a_phone_is_filled_in_from_its_answers() {
        let answers = [
            "moto g - 2025",
            "16",
            "Current Battery Service state:\n  AC powered: false\n  USB powered: true\n  Max charging current: 500000\n  status: 2\n  level: 43\n  temperature: 280",
            "  mWakefulness=Awake\n  mLastWakeTime=886201 (71796 ms ago)\n  mLastSleepTime=884109 (73888 ms ago)\n  lastUserActivityTime=887593 (151312 ms ago)",
            "958.11 7000.02",
            "0",
            "1",
            "Physical size: 720x1604",
            "    mShowingDream=false mDreamingLockscreen=true mDreamingSleepToken=null",
        ]
        .join(&format!("\n{MARK}\n"));
        let mut phone = Phone::default();
        read_answers(&mut phone, &answers);
        assert_eq!(phone.name, "moto g - 2025");
        assert_eq!((phone.battery, phone.charging, phone.charge_milliamps, phone.celsius), (Some(43), true, Some(500), Some(28.0)));
        assert_eq!((phone.awake, phone.screen_on_ago, phone.screen_off_ago, phone.touched_ago), (Some(true), Some(71), Some(73), Some(151)));
        assert_eq!((phone.up, phone.wifi, phone.bluetooth), (Some(958), Some(false), Some(true)));
        assert_eq!((phone.screen_width, phone.screen_height, phone.screen_locked), (Some(720), Some(1604), Some(true)));
    }

    #[test]
    fn a_phone_that_says_nothing_is_left_empty() {
        let mut phone = Phone { name: "from adb".into(), ..Phone::default() };
        read_answers(&mut phone, "");
        assert_eq!(phone.name, "from adb");
        assert_eq!((phone.battery, phone.awake, phone.touched_ago, phone.wifi), (None, None, None, None));
        assert_eq!((phone.screen_width, phone.screen_locked), (None, None));
    }

    #[test]
    fn the_screen_size_prefers_an_override_and_refuses_nonsense() {
        assert_eq!(parse_size("Physical size: 720x1604"), Some((720, 1604)));
        assert_eq!(parse_size("Physical size: 1080x2400\nOverride size: 720x1600"), Some((720, 1600)));
        for bad in ["", "Physical size: ", "Physical size: 0x100", "Physical size: 99999x2", "Physical size: axb", "error: closed"] {
            assert_eq!(parse_size(bad), None, "{bad:?}");
        }
        assert_eq!(flag("mScreenLocked=false", "mScreenLocked="), Some(false));
        assert_eq!(flag("mScreenLocked=maybe", "mScreenLocked="), None);
    }

    #[test]
    fn only_adb_style_serials_are_taken() {
        for good in ["TEST28", "emulator-5554", "adb-TEST-x._adb-tls-connect._tcp", "phone:5555", "a.b_c-d", "R58M123ABC"] {
            assert!(valid_serial(good), "{good:?}");
        }
        let long = "x".repeat(65);
        for bad in ["", " ", "a b", "a;b", "$(id)", "`id`", "a&&b", "a|b", "a\nb", "a'b", "a\"b", "é", "a/b", "a\\b", long.as_str()] {
            assert!(!valid_serial(bad), "{bad:?} should be refused");
        }
    }

    #[test]
    fn keys_come_only_from_the_list() {
        assert_eq!(key_code("home"), Some(3));
        assert_eq!(key_code("recents"), Some(187));
        assert_eq!(key_code("wake"), Some(224));
        assert_eq!(key_code("delete"), Some(67));
        for bad in ["", "HOME", "home ", "3", "KEYCODE_HOME", "unlock", "reboot", "home; reboot"] {
            assert_eq!(key_code(bad), None, "{bad:?}");
        }
        let size = (720, 1604);
        let key = |name: &str| plan(&Action::Key { name: name.into() }, size);
        assert_eq!(key("home").unwrap().0, "input keyevent 3");
        assert_eq!(key("volumeDown").unwrap().0, "input keyevent 25");
        assert_eq!(key("unlock").unwrap().0, "input keyevent 224; input swipe 360 1443 360 481 250");
        assert!(matches!(key("reboot"), Err(Refused::Bad(_))));
        assert!(matches!(key("home; reboot"), Err(Refused::Bad(_))));
    }

    #[test]
    fn every_action_becomes_one_input_command() {
        let size = (720, 1604);
        let run = |action: Action| plan(&action, size).map(|(command, _)| command);
        assert_eq!(run(Action::Tap { x: 100.7, y: 1500.2 }).unwrap(), "input tap 100 1500");
        assert_eq!(run(Action::LongPress { x: 5.0, y: 6.0 }).unwrap(), "input swipe 5 6 5 6 650");
        assert_eq!(run(Action::Swipe { x1: 360.0, y1: 1400.0, x2: 360.0, y2: 400.0, ms: Some(200) }).unwrap(), "input swipe 360 1400 360 400 200");
        assert_eq!(run(Action::Swipe { x1: 1.0, y1: 2.0, x2: 3.0, y2: 4.0, ms: None }).unwrap(), "input swipe 1 2 3 4 300");
        assert_eq!(run(Action::Text { text: "hi there".into() }).unwrap(), "input text 'hi%sthere'");
    }

    #[test]
    fn points_off_the_screen_and_silly_swipes_are_refused() {
        let size = (720, 1604);
        // Turned on its side, the same phone is 1604 wide: that is still on the screen.
        assert!(plan(&Action::Tap { x: 1603.0, y: 700.0 }, size).is_ok());
        for (x, y) in [(-1.0, 5.0), (5.0, 1604.0), (f64::NAN, 1.0), (1.0, f64::INFINITY), (1e12, 1.0)] {
            assert!(matches!(plan(&Action::Tap { x, y }, size), Err(Refused::Bad(_))), "({x}, {y})");
            assert!(matches!(plan(&Action::LongPress { x, y }, size), Err(Refused::Bad(_))), "({x}, {y})");
        }
        assert!(matches!(plan(&Action::Swipe { x1: 1.0, y1: 1.0, x2: 2.0, y2: 2.0, ms: Some(0) }, size), Err(Refused::Bad(_))));
        assert!(matches!(plan(&Action::Swipe { x1: 1.0, y1: 1.0, x2: 2.0, y2: 2.0, ms: Some(5001) }, size), Err(Refused::Bad(_))));
        assert!(matches!(plan(&Action::Swipe { x1: 1.0, y1: 1.0, x2: 2000.0, y2: 2.0, ms: None }, size), Err(Refused::Bad(_))));
    }

    /// What `sh -c` on the phone would hand `input` as arguments for `line`, for the subset of
    /// sh a quoted line can use: words, single quotes, `\'` outside quotes, and `; ` between
    /// commands. Anything else outside quotes (a `$`, a backtick, `&`, `|`, `(`, a newline...)
    /// fails the test: it would be the shell reading the text.
    fn sh_words(line: &str) -> Vec<Vec<String>> {
        let mut commands = vec![vec![]];
        let mut word: Option<String> = None;
        let mut chars = line.chars();
        while let Some(ch) = chars.next() {
            match ch {
                '\'' => {
                    let w = word.get_or_insert_with(String::new);
                    loop {
                        match chars.next() {
                            Some('\'') => break,
                            Some(c) => w.push(c),
                            None => panic!("an open quote in {line:?}"),
                        }
                    }
                }
                '\\' => {
                    let next = chars.next().expect("a backslash at the end");
                    assert_eq!(next, '\'', "only a quote is ever escaped, in {line:?}");
                    word.get_or_insert_with(String::new).push('\'');
                }
                ' ' => {
                    if let Some(w) = word.take() {
                        commands.last_mut().unwrap().push(w);
                    }
                }
                ';' => {
                    if let Some(w) = word.take() {
                        commands.last_mut().unwrap().push(w);
                    }
                    commands.push(vec![]);
                }
                c if c.is_ascii_alphanumeric() => word.get_or_insert_with(String::new).push(c),
                other => panic!("{other:?} outside quotes in {line:?}: the shell would read it"),
            }
        }
        if let Some(w) = word.take() {
            commands.last_mut().unwrap().push(w);
        }
        commands
    }

    /// What `input text` types for its argument (Android's InputShellCommand.sendText): a %
    /// followed by s becomes a space; everything else is typed as it is.
    fn input_types(arg: &str) -> String {
        let mut buff: Vec<char> = arg.chars().collect();
        let (mut escape, mut i) = (false, 0usize);
        while i < buff.len() {
            if escape {
                escape = false;
                if buff[i] == 's' {
                    buff[i] = ' ';
                    buff.remove(i - 1);
                    i -= 1;
                }
            }
            if buff[i] == '%' {
                escape = true;
            }
            i += 1;
        }
        buff.into_iter().collect()
    }

    /// Types `text` the way the phone would: through its shell, then `input text`.
    fn typed_on_phone(text: &str) -> (String, String) {
        let (command, skipped) = text_command(text).expect("accepted");
        let mut typed = String::new();
        if command.is_empty() {
            return (typed, skipped);
        }
        for words in sh_words(&command) {
            assert_eq!(words.len(), 3, "one argument each: {words:?} from {command:?}");
            assert_eq!((words[0].as_str(), words[1].as_str()), ("input", "text"));
            typed.push_str(&input_types(&words[2]));
        }
        (typed, skipped)
    }

    #[test]
    fn hostile_text_is_typed_exactly_and_never_read_by_the_shell() {
        let hostile = [
            "hello world",
            "it's",
            "'",
            "''''",
            "'; reboot; echo '",
            "$(reboot)",
            "${HOME}",
            "`reboot`",
            "a; rm -rf /",
            "a && b || c",
            "a | b > c < d",
            "&",
            "\\",
            "\\'",
            "'\\''",
            "\"double\" quotes",
            "%s",
            "%%s",
            "%%%s%",
            "100% sure",
            "a%sb%s",
            "%",
            "s%",
            "% s",
            "#comment",
            "~user *.* ?[a-z]",
            "!history !!",
            "(sub) {group}",
            "   leading and trailing   ",
            "-d 1 text",
            "Passw0rd!@#$%^&*()_+-=[]{}|;:',.<>/?`~",
        ];
        for text in hostile {
            let (typed, skipped) = typed_on_phone(text);
            assert_eq!(typed, text, "typing {text:?}");
            assert_eq!(skipped, "", "typing {text:?}");
        }
        // Every printable ASCII character at once.
        let all: String = (' '..='~').collect();
        assert_eq!(typed_on_phone(&all).0, all);
    }

    #[test]
    fn characters_input_text_cannot_type_are_left_out_and_named() {
        assert_eq!(typed_on_phone("café ☕ ok"), ("caf  ok".to_string(), "é☕".to_string()));
        assert_eq!(typed_on_phone("日本日本"), (String::new(), "日本".to_string()));
        assert_eq!(text_command("日本").unwrap().0, "", "nothing left: nothing is sent");
        // A right-to-left mark and a zero-width joiner are not printable ASCII either.
        assert_eq!(typed_on_phone("a\u{200d}b\u{200f}").0, "ab");
    }

    #[test]
    fn control_characters_and_long_text_are_refused() {
        for bad in ["line\nbreak", "cr\r", "tab\t", "nul\0", "esc\x1b[2J", "del\x7f", "c1\u{85}"] {
            assert!(matches!(text_command(bad), Err(Refused::Bad(_))), "{bad:?} should be refused");
        }
        assert!(text_command(&"a".repeat(MAX_TEXT)).is_ok());
        assert!(matches!(text_command(&"a".repeat(MAX_TEXT + 1)), Err(Refused::Bad(_))));
        // Counted in characters, not bytes.
        assert!(text_command(&"é".repeat(MAX_TEXT)).is_ok());
    }

    #[test]
    fn the_activity_record_never_holds_what_was_typed() {
        let password = "hunter2-correct-horse";
        let body = serde_json::json!({ "serial": "TEST28AB", "action": "text", "text": password }).to_string();
        let said = recorded(body.as_bytes());
        assert_eq!(said, format!("text, {} characters on …28AB", password.chars().count()));
        assert!(!said.contains("hunter"));
        assert_eq!(recorded(br#"{"serial":"TEST28AB","action":"key","name":"home"}"#), "key home on …28AB");
        assert_eq!(recorded(br#"{"serial":"TEST28AB","action":"key","name":"my secret"}"#), "key on …28AB");
        assert_eq!(recorded(br#"{"serial":"$(x)","action":"tap","x":1,"y":2}"#), "tap");
        assert_eq!(recorded(br#"{"action":"swipe"}"#), "swipe");
        assert_eq!(recorded(b"not json"), "");
    }

    #[test]
    fn a_body_reads_as_its_action() {
        let body: InputBody = serde_json::from_str(r#"{"serial":"ZT1","action":"swipe","x1":1,"y1":2.5,"x2":3,"y2":4,"ms":100}"#).unwrap();
        assert_eq!(body.serial, "ZT1");
        assert!(matches!(body.action, Action::Swipe { ms: Some(100), .. }));
        let body: InputBody = serde_json::from_str(r#"{"serial":"ZT1","action":"longPress","x":1,"y":2}"#).unwrap();
        assert!(matches!(body.action, Action::LongPress { .. }));
        assert!(serde_json::from_str::<InputBody>(r#"{"serial":"ZT1","action":"shell","command":"reboot"}"#).is_err());
        assert!(serde_json::from_str::<InputBody>(r#"{"serial":"ZT1","action":"tap","x":"1","y":2}"#).is_err());
    }

    /// A stand-in adb: a shell script that writes each call's arguments to calls.txt beside it
    /// and answers like adb would. Run through `sh`, found on Linux at /bin/sh and on Windows
    /// in Git for Windows; where there is none the test says so and passes.
    pub(super) fn fake_adb(name: &str) -> Option<(Adb, std::path::PathBuf)> {
        let mut shells: Vec<std::path::PathBuf> = vec!["/bin/sh".into(), r"C:\Program Files\Git\usr\bin\sh.exe".into()];
        if let Some(local) = std::env::var_os("LOCALAPPDATA") {
            shells.push(std::path::PathBuf::from(local).join(r"Programs\Git\usr\bin\sh.exe"));
        }
        if let Some(path) = std::env::var_os("PATH") {
            shells.extend(std::env::split_paths(&path).map(|dir| dir.join(if cfg!(windows) { "sh.exe" } else { "sh" })));
        }
        let Some(shell) = shells.into_iter().find(|s| s.is_file()) else {
            eprintln!("no sh here: the end-to-end adb test did not run");
            return None;
        };
        let dir = std::env::temp_dir().join(format!("castled-fake-adb-{name}-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let script = r#"#!/bin/sh
here=${0%/*}
for arg in "$@"; do printf '%s\n' "$arg" >> "$here/calls.txt"; done
printf '%s\n' '--end--' >> "$here/calls.txt"
case "$*" in
  devices*) printf 'List of devices attached\nFAKE0001\tdevice\nFAKE0002\tunauthorized\n\n' ;;
  *screencap*) printf '\211PNG\r\n\032\nfake' ;;
  *"wm size"*) printf 'Physical size: 720x1604\n' ;;
  *"tail -n"*) printf 'running\n---castle---\n[castle] 10:00:00 Wake\n' ;;
esac
exit 0
"#;
        std::fs::write(dir.join("adb.sh"), script).unwrap();
        // The script is given by its path with forward slashes, which both shells take.
        let path = dir.join("adb.sh").to_string_lossy().replace('\\', "/");
        Some((Adb { program: shell.into(), lead: vec![path.into()] }, dir))
    }

    pub(super) fn calls(dir: &std::path::Path) -> Vec<Vec<String>> {
        let text = std::fs::read_to_string(dir.join("calls.txt")).unwrap_or_default().replace('\r', "");
        text.split("--end--\n").filter(|c| !c.is_empty()).map(|c| c.lines().map(str::to_string).collect()).collect()
    }

    #[test]
    fn end_to_end_through_a_stand_in_adb() {
        let Some((adb, dir)) = fake_adb("e2e") else { return };
        let picture = screen_with(&adb, "FAKE0001").unwrap();
        assert!(picture.starts_with(PNG_SIGNATURE));
        assert_eq!(screen_with(&adb, "FAKE0002"), Err(Refused::NotDocked), "not accepted yet is not docked");
        assert_eq!(screen_with(&adb, "NOPE"), Err(Refused::NotDocked));
        assert!(matches!(screen_with(&adb, "a;b"), Err(Refused::Bad(_))));

        let tap = InputBody { serial: "FAKE0001".into(), action: Action::Tap { x: 10.0, y: 20.0 } };
        assert_eq!(input_with(&adb, &tap), Ok(Done::default()));
        let typed = InputBody { serial: "FAKE0001".into(), action: Action::Text { text: "it's $(x) é".into() } };
        assert_eq!(input_with(&adb, &typed), Ok(Done { skipped: "é".into() }));
        let off = InputBody { serial: "FAKE0001".into(), action: Action::Tap { x: 10.0, y: 1700.0 } };
        assert!(matches!(input_with(&adb, &off), Err(Refused::Bad(_))));
        let control = InputBody { serial: "FAKE0001".into(), action: Action::Text { text: "a\nb".into() } };
        assert!(matches!(input_with(&adb, &control), Err(Refused::Bad(_))));

        let made: Vec<Vec<String>> = calls(&dir).into_iter().filter(|c| c.first().map(String::as_str) != Some("devices")).collect();
        let screencap: Vec<String> = ["-s", "FAKE0001", "exec-out", "screencap", "-p"].map(String::from).to_vec();
        let wm: Vec<String> = ["-s", "FAKE0001", "shell", "wm size"].map(String::from).to_vec();
        let tap: Vec<String> = ["-s", "FAKE0001", "shell", "input tap 10 20"].map(String::from).to_vec();
        let text: Vec<String> = ["-s", "FAKE0001", "shell", r"input text 'it'\''s%s$(x)%s'"].map(String::from).to_vec();
        assert_eq!(made, [screencap, wm, tap, text], "nothing else reached adb");
        let _ = std::fs::remove_dir_all(dir);
    }
}

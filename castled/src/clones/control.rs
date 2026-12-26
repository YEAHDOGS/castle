//! Driving a clone from any device, and what this computer has to run clones with.
//!
//! The screen view (`Clones::screen`) is pictures the box takes; this is the other half:
//! taps, swipes, keys and typing sent back, in the picture's own pixels. Each engine gets
//! them its own way, with tools that are already there:
//!   * a Linux container: `xdotool` inside it (the images ship it), on its Xvfb screen;
//!   * a QEMU VM: QMP `input-send-event` on the absolute pointer every VM gets
//!     (`-device usb-tablet` in launch.ps1) and `send-key` for keys and typing;
//!   * an Android emulator, on the box or in a container: `adb shell input`, as for a docked
//!     phone (docked.rs plans those lines).
//!
//! Nothing here needs a viewer port or a window on the box, so it works the same from a
//! phone across the internet as from the box's own keyboard. What is typed is never
//! recorded (`recorded`).
//!
//! `host` says what this computer has for running clones (Docker, QEMU, PowerShell 7, git), for
//! the app's choice of where machines run. Each tool is asked, not only looked for: Docker is
//! there only when its engine answers. An answer is kept for PROBE_HOLDS, or until `recheck`.

use std::{
    ffi::OsStr,
    io::{BufRead, BufReader, Read, Write},
    net::TcpStream,
    sync::Mutex,
    time::{Duration, Instant},
};

use serde::{Deserialize, Serialize};
use serde_json::{json, Value};

use super::{hidden, Clones, ClonesResult, Engine, QMP_TIMEOUT};
use crate::docked;

/// The most characters one call types.
const MAX_TEXT: usize = 500;
/// The most wheel steps one call scrolls.
const MAX_SCROLL: i32 = 20;
/// QMP's absolute pointer runs from 0 to this on each axis.
const ABS_MAX: f64 = 32767.0;
/// Steps a VM drag is cut into, so the guest sees the pointer move rather than jump.
const DRAG_STEPS: u32 = 8;
/// How long each typed key is held down in a VM, in milliseconds.
const VM_KEY_HOLD_MS: u32 = 10;
/// The Android emulator inside a container is always this one.
const CONTAINER_PHONE: &str = "emulator-5554";
/// QEMU's own install folder on Windows, when it is not on the PATH (launch.ps1 looks here too).
#[cfg(windows)]
const QEMU_WINDOWS: &str = r"C:\Program Files\qemu\qemu-system-x86_64.exe";

/// A call to `/clones/input`: the machine and what to do on it.
#[derive(Deserialize)]
pub struct InputBody {
    pub key: String,
    #[serde(flatten)]
    pub input: Input,
}

/// Coordinates are pixels of the machine's screen, as its pictures show it.
#[derive(Deserialize, Debug, Clone)]
#[serde(tag = "action", rename_all = "camelCase")]
pub enum Input {
    Tap { x: f64, y: f64 },
    /// A held touch on a phone; the right button on a desktop.
    LongPress { x: f64, y: f64 },
    MouseDown { x: f64, y: f64 },
    MouseUp,
    Swipe { x1: f64, y1: f64, x2: f64, y2: f64, ms: Option<u32> },
    /// Wheel steps at a point: positive scrolls down.
    Scroll { x: f64, y: f64, dy: i32 },
    Key { name: String },
    Text { text: String },
}

/// The keys a desktop machine takes by name: the app's name, X11's, then QEMU's.
const DESKTOP_KEYS: [(&str, &str, &str); 8] = [
    ("enter", "Return", "ret"),
    ("delete", "BackSpace", "backspace"),
    ("tab", "Tab", "tab"),
    ("escape", "Escape", "esc"),
    ("up", "Up", "up"),
    ("down", "Down", "down"),
    ("left", "Left", "left"),
    ("right", "Right", "right"),
];

fn desktop_key(name: &str) -> ClonesResult<(&'static str, &'static str)> {
    DESKTOP_KEYS.iter().find(|(n, _, _)| *n == name).map(|(_, x, q)| (*x, *q)).ok_or_else(|| "there is no such key on this machine".to_string())
}

/// A point inside a screen of `size` (width, height), as whole pixels.
fn point(x: f64, y: f64, size: (u32, u32)) -> ClonesResult<(u32, u32)> {
    let inside = |v: f64, side: u32| v.is_finite() && v >= 0.0 && v < side as f64;
    if !inside(x, size.0) || !inside(y, size.1) {
        return Err("that point is off the machine's screen".into());
    }
    Ok((x as u32, y as u32))
}

fn check_text(text: &str) -> ClonesResult<()> {
    if text.chars().count() > MAX_TEXT {
        return Err("send at most 500 characters at a time".into());
    }
    if text.chars().any(char::is_control) {
        return Err("control characters cannot be typed: send Enter and Tab as keys".into());
    }
    Ok(())
}

fn scroll_steps(dy: i32) -> ClonesResult<i32> {
    if dy == 0 || dy.abs() > MAX_SCROLL {
        return Err("scroll between 1 and 20 steps at a time".into());
    }
    Ok(dy)
}

/// What `xdotool` is given for one input in a Linux container. Arguments, never a shell line.
pub fn xdotool_args(input: &Input, size: (u32, u32)) -> ClonesResult<Vec<String>> {
    let s = |v: &[&str]| v.iter().map(|a| a.to_string()).collect::<Vec<_>>();
    Ok(match input {
        Input::Tap { x, y } => {
            let (x, y) = point(*x, *y, size)?;
            s(&["mousemove", &x.to_string(), &y.to_string(), "click", "1"])
        }
        Input::MouseDown { x, y } => {
            let (x, y) = point(*x, *y, size)?;
            s(&["mousemove", &x.to_string(), &y.to_string(), "mousedown", "1"])
        }
        Input::MouseUp => s(&["mouseup", "1"]),
        Input::LongPress { x, y } => {
            let (x, y) = point(*x, *y, size)?;
            s(&["mousemove", &x.to_string(), &y.to_string(), "click", "3"])
        }
        Input::Swipe { x1, y1, x2, y2, .. } => {
            let ((x1, y1), (x2, y2)) = (point(*x1, *y1, size)?, point(*x2, *y2, size)?);
            s(&["mousemove", &x1.to_string(), &y1.to_string(), "mousedown", "1", "mousemove", &x2.to_string(), &y2.to_string(), "mouseup", "1"])
        }
        Input::Scroll { x, y, dy } => {
            let (x, y) = point(*x, *y, size)?;
            let dy = scroll_steps(*dy)?;
            let button = if dy > 0 { "5" } else { "4" };
            s(&["mousemove", &x.to_string(), &y.to_string(), "click", "--repeat", &dy.abs().to_string(), button])
        }
        Input::Key { name } => s(&["key", desktop_key(name)?.0]),
        Input::Text { text } => {
            check_text(text)?;
            s(&["type", "--delay", "8", "--", text])
        }
    })
}

/// QEMU's name for the key that types `ch` on a US keyboard, and whether Shift is held.
fn qcode(ch: char) -> Option<(bool, String)> {
    const PLAIN: [(char, &str); 11] = [
        ('-', "minus"), ('=', "equal"), ('[', "bracket_left"), (']', "bracket_right"), ('\\', "backslash"), (';', "semicolon"),
        ('\'', "apostrophe"), ('`', "grave_accent"), (',', "comma"), ('.', "dot"), ('/', "slash"),
    ];
    const SHIFTED: [(char, &str); 21] = [
        ('!', "1"), ('@', "2"), ('#', "3"), ('$', "4"), ('%', "5"), ('^', "6"), ('&', "7"), ('*', "8"), ('(', "9"), (')', "0"),
        ('_', "minus"), ('+', "equal"), ('{', "bracket_left"), ('}', "bracket_right"), ('|', "backslash"), (':', "semicolon"),
        ('"', "apostrophe"), ('~', "grave_accent"), ('<', "comma"), ('>', "dot"), ('?', "slash"),
    ];
    match ch {
        'a'..='z' | '0'..='9' => Some((false, ch.to_string())),
        'A'..='Z' => Some((true, ch.to_ascii_lowercase().to_string())),
        ' ' => Some((false, "spc".into())),
        _ => PLAIN
            .iter()
            .find(|(c, _)| *c == ch)
            .map(|(_, q)| (false, q.to_string()))
            .or_else(|| SHIFTED.iter().find(|(c, _)| *c == ch).map(|(_, q)| (true, q.to_string()))),
    }
}

fn abs_events(x: u32, y: u32, size: (u32, u32)) -> Value {
    let scale = |v: u32, side: u32| ((v as f64) * ABS_MAX / (side.max(2) - 1) as f64).round().min(ABS_MAX) as u32;
    json!({ "execute": "input-send-event", "arguments": { "events": [
        { "type": "abs", "data": { "axis": "x", "value": scale(x, size.0) } },
        { "type": "abs", "data": { "axis": "y", "value": scale(y, size.1) } },
    ] } })
}

fn button(name: &str, down: bool) -> Value {
    json!({ "execute": "input-send-event", "arguments": { "events": [{ "type": "btn", "data": { "down": down, "button": name } }] } })
}

fn send_key(keys: &[&str], hold_ms: Option<u32>) -> Value {
    let keys: Vec<Value> = keys.iter().map(|k| json!({ "type": "qcode", "data": k })).collect();
    match hold_ms {
        Some(ms) => json!({ "execute": "send-key", "arguments": { "keys": keys, "hold-time": ms } }),
        None => json!({ "execute": "send-key", "arguments": { "keys": keys } }),
    }
}

/// The QMP commands for one input on a VM, in order, and the characters it cannot type.
/// A press and its release go in commands of their own: in one batch the guest would only
/// see the button as it ended up, not pressed.
pub fn qmp_commands(input: &Input, size: (u32, u32)) -> ClonesResult<(Vec<Value>, String)> {
    let click = |x: f64, y: f64, which: &str| -> ClonesResult<Vec<Value>> {
        let (x, y) = point(x, y, size)?;
        Ok(vec![abs_events(x, y, size), button(which, true), button(which, false)])
    };
    let mut skipped = String::new();
    let commands = match input {
        Input::MouseDown { x, y } => {
            let (x, y) = point(*x, *y, size)?;
            vec![abs_events(x, y, size), button("left", true)]
        }
        Input::MouseUp => vec![button("left", false)],
        Input::Tap { x, y } => click(*x, *y, "left")?,
        Input::LongPress { x, y } => click(*x, *y, "right")?,
        Input::Swipe { x1, y1, x2, y2, .. } => {
            let ((x1, y1), (x2, y2)) = (point(*x1, *y1, size)?, point(*x2, *y2, size)?);
            let mut list = vec![abs_events(x1, y1, size), button("left", true)];
            for step in 1..=DRAG_STEPS {
                let along = |a: u32, b: u32| (a as f64 + (b as f64 - a as f64) * step as f64 / DRAG_STEPS as f64).round() as u32;
                list.push(abs_events(along(x1, x2), along(y1, y2), size));
            }
            list.push(button("left", false));
            list
        }
        Input::Scroll { x, y, dy } => {
            let (x, y) = point(*x, *y, size)?;
            let dy = scroll_steps(*dy)?;
            let wheel = if dy > 0 { "wheel-down" } else { "wheel-up" };
            let mut list = vec![abs_events(x, y, size)];
            for _ in 0..dy.abs() {
                list.push(button(wheel, true));
                list.push(button(wheel, false));
            }
            list
        }
        Input::Key { name } => vec![send_key(&[desktop_key(name)?.1], None)],
        Input::Text { text } => {
            check_text(text)?;
            let mut list = Vec::new();
            for ch in text.chars() {
                match qcode(ch) {
                    Some((true, key)) => list.push(send_key(&["shift", &key], Some(VM_KEY_HOLD_MS))),
                    Some((false, key)) => list.push(send_key(&[&key], Some(VM_KEY_HOLD_MS))),
                    None if !skipped.contains(ch) => skipped.push(ch),
                    None => {}
                }
            }
            list
        }
    };
    Ok((commands, skipped))
}

/// The phone's shell line for one input on an Android machine (docked.rs plans it), and the
/// characters it cannot type. A scroll is a short swipe; a desktop key name is the phone's.
pub fn android_command(input: &Input, size: (u32, u32)) -> ClonesResult<(String, String)> {
    let action = match input.clone() {
        Input::MouseDown { .. } | Input::MouseUp => return Err("mouse buttons require a desktop".into()),
        Input::Tap { x, y } => docked::Action::Tap { x, y },
        Input::LongPress { x, y } => docked::Action::LongPress { x, y },
        Input::Swipe { x1, y1, x2, y2, ms } => docked::Action::Swipe { x1, y1, x2, y2, ms },
        Input::Scroll { x, y, dy } => {
            let dy = scroll_steps(dy)?;
            let reach = size.1 as f64 * 0.08 * dy as f64; // a wheel step moves the page about this far
            let clamp = |v: f64| v.clamp(0.0, size.1.saturating_sub(1) as f64);
            // Scrolling down drags the page up: a finger from lower to higher.
            docked::Action::Swipe { x1: x, y1: clamp(y + reach / 2.0), x2: x, y2: clamp(y - reach / 2.0), ms: Some(200) }
        }
        Input::Key { name } => docked::Action::Key { name },
        Input::Text { text } => docked::Action::Text { text },
    };
    docked::plan(&action, size).map_err(|refused| refused.message())
}

/// What the access log keeps of a call to `/clones/input`: the kind of thing done, never
/// what was typed (a password typed into a machine passes through here).
pub fn recorded(body: &[u8]) -> String {
    match serde_json::from_slice::<Value>(body).ok().as_ref().and_then(|v| v.get("action")).and_then(Value::as_str) {
        Some("scroll") => "scroll".into(),
        _ => docked::recorded(body),
    }
}

/// QMP handshake, then each command in turn, each answered before the next goes.
fn qmp_send(port: u16, commands: &[Value]) -> ClonesResult<()> {
    const MAX_REPLY_LINES: usize = 20; // events can arrive before an answer; skip a few, not forever
    let fail = |_| "the VM did not answer its control port".to_string();
    let stream = TcpStream::connect_timeout(&([127, 0, 0, 1], port).into(), QMP_TIMEOUT).map_err(fail)?;
    stream.set_read_timeout(Some(QMP_TIMEOUT)).map_err(fail)?;
    let mut reader = BufReader::new(stream.try_clone().map_err(fail)?);
    let mut writer = stream;
    let mut line = String::new();
    reader.read_line(&mut line).map_err(fail)?; // greeting
    writer.write_all(b"{\"execute\":\"qmp_capabilities\"}\n").map_err(fail)?;
    reader.read_line(&mut line).map_err(fail)?;
    for command in commands {
        writer.write_all(format!("{command}\n").as_bytes()).map_err(fail)?;
        let mut answered = false;
        for _ in 0..MAX_REPLY_LINES {
            line.clear();
            reader.read_line(&mut line).map_err(fail)?;
            let Ok(reply) = serde_json::from_str::<Value>(&line) else { continue };
            if reply.get("return").is_some() {
                answered = true;
                break;
            }
            if reply.get("error").is_some() {
                return Err("the VM did not take that".into());
            }
        }
        if !answered {
            return Err("the VM did not answer its control port".into());
        }
    }
    Ok(())
}

/// A PNG's width and height, from its header.
pub fn png_size(png: &[u8]) -> Option<(u32, u32)> {
    if png.len() < 24 || &png[12..16] != b"IHDR" {
        return None;
    }
    let read = |at: usize| u32::from_be_bytes([png[at], png[at + 1], png[at + 2], png[at + 3]]);
    Some((read(16), read(20))).filter(|(w, h)| *w > 0 && *h > 0)
}

/// True when a program of this name is in a folder on the PATH.
pub fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let names: Vec<String> = if cfg!(windows) { ["exe", "cmd", "bat"].iter().map(|ext| format!("{name}.{ext}")).collect() } else { vec![name.to_string()] };
    std::env::split_paths(&path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
}

// ---- what is ready here ----

/// How long an answer about a tool is used before the tool is asked again.
const PROBE_HOLDS: Duration = Duration::from_secs(8);
/// How long a tool gets to answer: Docker's command can hang while its engine starts.
const PROBE_TIMEOUT: Duration = Duration::from_secs(6);
/// The oldest PowerShell the launcher scripts run on.
const PWSH_OLDEST: (u32, u32) = (7, 2);

pub const READY: &str = "ready";
pub const MISSING: &str = "missing";
pub const DAEMON_STOPPED: &str = "daemon_stopped";
pub const PERMISSION_DENIED: &str = "permission_denied";
const TOO_OLD: &str = "too_old";
/// Castle's Windows service never starts these programs, not even to ask their version.
const NOT_ASKED: &str = "unknown";

/// One tool, as it answered.
#[derive(Serialize, Clone, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Tool {
    /// ready, missing, daemon_stopped, permission_denied, too_old or unknown
    pub state: &'static str,
    pub version: String,
    /// What is wrong and what to do about it, for a person. Empty when nothing is.
    pub detail: String,
    /// QEMU only: what runs its machines fast (kvm, whpx), or tcg when nothing does.
    #[serde(skip_serializing_if = "str::is_empty")]
    pub accel: &'static str,
}

impl Tool {
    fn ready(version: String) -> Self {
        Self { state: READY, version, detail: String::new(), accel: "" }
    }

    fn not(state: &'static str, detail: &str) -> Self {
        Self { state, version: String::new(), detail: detail.into(), accel: "" }
    }

    pub fn is_ready(&self) -> bool {
        self.state == READY
    }

    pub fn is_here(&self) -> bool {
        !matches!(self.state, MISSING | NOT_ASKED)
    }
}

/// What a program said when it was asked something.
enum Said {
    NotHere,
    Nothing,
    This { ok: bool, out: String, err: String },
}

/// Runs a program that only answers a question, for PROBE_TIMEOUT at most.
fn ask(program: &OsStr, args: &[&str]) -> Said {
    use std::process::Stdio;
    let mut cmd = hidden(crate::service_paths::command(program));
    let Ok(mut child) = cmd.args(args).stdout(Stdio::piped()).stderr(Stdio::piped()).spawn() else { return Said::NotHere };
    fn reader(from: Option<impl Read + Send + 'static>) -> std::sync::mpsc::Receiver<String> {
        let (tell, told) = std::sync::mpsc::channel();
        std::thread::spawn(move || {
            let mut raw = Vec::new();
            if let Some(mut from) = from {
                let _ = from.read_to_end(&mut raw);
            }
            let _ = tell.send(String::from_utf8_lossy(&raw).into_owned());
        });
        told
    }
    let (out, err) = (reader(child.stdout.take()), reader(child.stderr.take()));
    let until = Instant::now() + PROBE_TIMEOUT;
    let ok = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status.success(),
            Ok(None) if Instant::now() < until => std::thread::sleep(Duration::from_millis(20)),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Said::Nothing;
            }
        }
    };
    // A helper the program left behind can hold its pipes open: what was said by then counts.
    let text = |from: std::sync::mpsc::Receiver<String>| from.recv_timeout(Duration::from_secs(1)).unwrap_or_default();
    Said::This { ok, out: text(out), err: text(err) }
}

/// The last answer, when it is younger than PROBE_HOLDS; otherwise the tool is asked now, by
/// one caller while the others wait for that answer.
fn kept<T: Clone>(slot: &Mutex<Option<(Instant, T)>>, probe: impl FnOnce() -> T) -> T {
    let mut slot = slot.lock().unwrap_or_else(|e| e.into_inner());
    if let Some((at, known)) = slot.as_ref() {
        if at.elapsed() < PROBE_HOLDS {
            return known.clone();
        }
    }
    let now = probe();
    *slot = Some((Instant::now(), now.clone()));
    now
}

static DOCKER: Mutex<Option<(Instant, Tool)>> = Mutex::new(None);
static PWSH: Mutex<Option<(Instant, Tool)>> = Mutex::new(None);
static QEMU: Mutex<Option<(Instant, Tool)>> = Mutex::new(None);
static GIT: Mutex<Option<(Instant, Tool)>> = Mutex::new(None);

/// Forgets every answer, so the next question asks the tools themselves.
pub fn recheck() {
    for slot in [&DOCKER, &PWSH, &QEMU, &GIT] {
        *slot.lock().unwrap_or_else(|e| e.into_inner()) = None;
    }
}

/// `docker info` as a state: its engine answers, is stopped, or is not for this person.
fn docker_from(said: Said) -> Tool {
    const STOPPED: &str = "Docker is installed, but its engine is not running. Start Docker Desktop (or the docker service).";
    match said {
        Said::NotHere => Tool::not(MISSING, "Docker is not installed."),
        Said::Nothing => Tool::not(DAEMON_STOPPED, "Docker did not answer in time. Its engine may still be starting."),
        Said::This { ok, out, err } => {
            let version = out.trim().lines().next().unwrap_or_default().trim().to_string();
            let err = err.to_lowercase();
            if err.contains("permission denied") || err.contains("access is denied") {
                Tool::not(PERMISSION_DENIED, "This account may not use Docker. Add it to the docker group (docker-users on Windows), then sign in again.")
            } else if ok && version.starts_with(|c: char| c.is_ascii_digit()) {
                Tool::ready(version)
            } else {
                Tool::not(DAEMON_STOPPED, STOPPED)
            }
        }
    }
}

pub(super) fn ask_docker(program: &OsStr) -> Tool {
    if crate::service_paths::as_service() {
        return Tool::not(NOT_ASKED, "");
    }
    docker_from(ask(program, &["info", "--format", "{{.ServerVersion}}"]))
}

pub fn docker() -> Tool {
    kept(&DOCKER, || ask_docker("docker".as_ref()))
}

/// The first "1.2.3" in what a program said about its version.
fn version_in(text: &str) -> Option<String> {
    text.split(|c: char| !(c.is_ascii_digit() || c == '.')).map(|part| part.trim_matches('.')).find(|part| part.contains('.') && part.starts_with(|c: char| c.is_ascii_digit())).map(str::to_string)
}

fn pwsh_from(said: Said) -> Tool {
    let found = match said {
        Said::This { ok: true, out, .. } => version_in(&out),
        Said::NotHere => return Tool::not(MISSING, "PowerShell 7 is not installed."),
        _ => None,
    };
    let Some(version) = found else { return Tool::not(MISSING, "PowerShell 7 did not answer.") };
    let mut parts = version.split('.').map(|n| n.parse::<u32>().unwrap_or(0));
    if (parts.next().unwrap_or(0), parts.next().unwrap_or(0)) < PWSH_OLDEST {
        return Tool { version: version.clone(), ..Tool::not(TOO_OLD, &format!("PowerShell {version} is too old: {}.{} or newer is needed.", PWSH_OLDEST.0, PWSH_OLDEST.1)) };
    }
    Tool::ready(version)
}

pub fn pwsh() -> Tool {
    if crate::service_paths::as_service() {
        return Tool::not(NOT_ASKED, "");
    }
    kept(&PWSH, || pwsh_from(ask("pwsh".as_ref(), &["--version"])))
}

fn git() -> Tool {
    if crate::service_paths::as_service() {
        return Tool::not(NOT_ASKED, "");
    }
    kept(&GIT, || match ask("git".as_ref(), &["--version"]) {
        Said::This { ok: true, out, .. } => Tool::ready(version_in(&out).unwrap_or_default()),
        _ => Tool::not(MISSING, "git is not installed: projects cannot be fetched from an address."),
    })
}

fn qemu_from(version: String, accel: &'static str) -> Tool {
    let detail = match accel {
        "tcg" if cfg!(windows) => "Machines will run very slowly: Windows Hypervisor Platform is off. Turn it on in Windows Features, then restart.",
        "tcg" => "Machines will run very slowly: this account cannot use /dev/kvm.",
        _ => "",
    };
    Tool { accel, detail: detail.into(), ..Tool::ready(version) }
}

fn qemu() -> Tool {
    if crate::service_paths::as_service() {
        return Tool::not(NOT_ASKED, "");
    }
    kept(&QEMU, || {
        #[cfg(windows)]
        let program = if std::path::Path::new(QEMU_WINDOWS).is_file() { QEMU_WINDOWS } else { "qemu-system-x86_64" };
        #[cfg(not(windows))]
        let program = "qemu-system-x86_64";
        match ask(program.as_ref(), &["--version"]) {
            Said::This { ok: true, out, .. } => qemu_from(version_in(&out).unwrap_or_default(), accel()),
            _ => Tool::not(MISSING, "QEMU is not installed: virtual machines need it, containers do not."),
        }
    })
}

/// What QEMU's machines can run on here, as launch.ps1 asks for it: KVM, or Windows'
/// hypervisor platform. "tcg" is neither: every instruction is imitated.
#[cfg(not(windows))]
fn accel() -> &'static str {
    if std::fs::OpenOptions::new().read(true).write(true).open("/dev/kvm").is_ok() { "kvm" } else { "tcg" }
}

#[cfg(windows)]
fn accel() -> &'static str {
    use std::ffi::c_void;
    type GetCapability = unsafe extern "system" fn(code: u32, buffer: *mut c_void, size: u32, written: *mut u32) -> i32;
    const ONLY_SYSTEM32: u32 = 0x800;
    const HYPERVISOR_PRESENT: u32 = 0;
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
        fn GetProcAddress(library: *mut c_void, name: *const u8) -> *mut c_void;
    }
    let name: Vec<u16> = "WinHvPlatform.dll".encode_utf16().chain(Some(0)).collect();
    // SAFETY: the names are terminated; the function is called as winhvplatform.h declares it,
    // with a buffer of the size given. The library stays loaded, as it is asked again later.
    let present = unsafe {
        let library = LoadLibraryExW(name.as_ptr(), std::ptr::null_mut(), ONLY_SYSTEM32);
        let get = if library.is_null() { std::ptr::null_mut() } else { GetProcAddress(library, c"WHvGetCapability".as_ptr().cast()) };
        if get.is_null() {
            false
        } else {
            let get: GetCapability = std::mem::transmute::<*mut c_void, GetCapability>(get);
            let (mut value, mut written) = ([0u8; 8], 0u32);
            get(HYPERVISOR_PRESENT, value.as_mut_ptr().cast(), value.len() as u32, &mut written) == 0 && value[..4] != [0; 4]
        }
    };
    if present { "whpx" } else { "tcg" }
}

/// What keeps the Stable from running anything here, in words; empty when it can run.
pub fn stable_problem(docker: &Tool, pwsh: &Tool) -> String {
    [pwsh, docker].into_iter().find(|tool| !tool.is_ready()).map(|tool| tool.detail.clone()).unwrap_or_default()
}

/// What this computer has for running clones. `on`: the box has its clonewars folder now.
/// `loopback`: it listens on this computer alone, which starting machines needs.
/// `folder`: a clonewars folder is near it, so Automation Stable can be turned on.
pub fn host(on: bool, loopback: bool, folder: bool) -> Value {
    // Asked together: each may take a moment to answer.
    let (docker, pwsh, qemu, git) = std::thread::scope(|all| {
        let (d, p, q) = (all.spawn(docker), all.spawn(pwsh), all.spawn(qemu));
        let git = git();
        let or = |_| Tool::not(NOT_ASKED, "");
        (d.join().unwrap_or_else(or), p.join().unwrap_or_else(or), q.join().unwrap_or_else(or), git)
    });
    let room = super::room();
    json!({
        "on": on,
        "loopback": loopback,
        "folder": folder,
        "os": std::env::consts::OS,
        // Whether each is here at all; `tools` says how each one is.
        "docker": docker.is_here(),
        "qemu": qemu.is_here(),
        "pwsh": pwsh.is_ready(),
        "git": git.is_ready(),
        "tools": { "docker": docker, "qemu": qemu, "pwsh": pwsh, "git": git },
        "most": { "memoryGb": room.memory_gb, "cores": room.cores },
    })
}

impl Clones {
    /// Does one input on a running machine. The picture the app shows sets the pixels; a
    /// machine whose screen has not been looked at yet has no size to go by.
    pub fn input(self: &std::sync::Arc<Self>, body: &InputBody) -> ClonesResult<Value> {
        if !matches!(body.input, Input::MouseDown { .. } | Input::MouseUp) {
            return self.send_input(body);
        }
        let mut holds = self.holds.lock().unwrap();
        let result = self.send_input(body)?;
        if matches!(body.input, Input::MouseUp) {
            holds.remove(&body.key);
        } else {
            // A lost connection must not leave the guest dragging indefinitely.
            let key = body.key.clone();
            let started = Instant::now();
            holds.insert(key.clone(), started);
            let machines = std::sync::Arc::downgrade(self);
            tokio::spawn(async move {
                tokio::time::sleep(Duration::from_secs(30)).await;
                tokio::task::spawn_blocking(move || {
                    let Some(machines) = machines.upgrade() else { return };
                    let mut holds = machines.holds.lock().unwrap();
                    if holds.get(&key) == Some(&started) {
                        holds.remove(&key);
                        let _ = machines.send_input(&InputBody { key, input: Input::MouseUp });
                    }
                }).await.ok();
            });
        }
        Ok(result)
    }

    fn send_input(&self, body: &InputBody) -> ClonesResult<Value> {
        let unit = self.unit_for(&body.key)?;
        if let Input::Text { text } = &body.input {
            check_text(text)?;
        }
        let size = self.sizes.lock().unwrap().get(&body.key).copied().ok_or_else(|| "open the machine's screen first".to_string())?;
        if !self.is_up(&unit) {
            return Err("this machine is not running".into());
        }
        let android = self.runtime_kind(&unit.target) == "android";
        let skipped = match &unit.engine {
            Engine::Container(name) if android => {
                let (line, skipped) = android_command(&body.input, size)?;
                ran(self.docker(&["exec", name, "adb", "-s", CONTAINER_PHONE, "shell", &line])?)?;
                skipped
            }
            Engine::Container(name) => {
                let args = xdotool_args(&body.input, size)?;
                let mut all = vec!["exec", "-e", "DISPLAY=:0", name.as_str(), "xdotool"];
                all.extend(args.iter().map(String::as_str));
                ran(self.docker(&all)?)?;
                String::new()
            }
            Engine::Emulator(avd) => {
                let (line, skipped) = android_command(&body.input, size)?;
                let port = std::fs::read_to_string(self.android_state_dir().join(format!("{avd}.port"))).map_err(|_| "this machine is not running".to_string())?;
                let adb = self.data().join("android-sdk").join("platform-tools").join(if cfg!(windows) { "adb.exe" } else { "adb" });
                let mut cmd = hidden(crate::service_paths::command(adb));
                cmd.args(["-s", &format!("emulator-{}", port.trim()), "shell", &line]);
                ran(cmd.output().map_err(|_| "adb is not installed in the Android SDK folder".to_string())?)?;
                skipped
            }
            Engine::Vm => {
                let line = self.disk(&unit).and_then(|disk| self.vm_command_line(&disk)).ok_or_else(|| "this machine is not running".to_string())?;
                let port = super::qmp_port(&line).ok_or_else(|| "this VM has no control port".to_string())?;
                let (commands, skipped) = qmp_commands(&body.input, size)?;
                let _one_at_a_time = self.screen.lock(); // the control port serves one caller at a time
                qmp_send(port, &commands)?;
                skipped
            }
        };
        Ok(json!({ "skipped": skipped }))
    }

    /// Remembers the size of the picture just taken of a machine, for the input that follows.
    pub(super) fn note_size(&self, key: &str, png: &[u8]) {
        if let Some(size) = png_size(png) {
            self.sizes.lock().unwrap().insert(key.to_string(), size);
        }
    }
}

fn ran(out: std::process::Output) -> ClonesResult<()> {
    if out.status.success() {
        Ok(())
    } else {
        Err("the machine did not take that".into())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SCREEN: (u32, u32) = (1280, 800);

    #[test]
    fn a_tap_in_a_container_is_a_click_where_it_landed() {
        let down: Input = serde_json::from_str(r#"{"action":"mouseDown","x":10,"y":20}"#).unwrap();
        let up: Input = serde_json::from_str(r#"{"action":"mouseUp"}"#).unwrap();
        assert_eq!(xdotool_args(&down, SCREEN).unwrap(), ["mousemove", "10", "20", "mousedown", "1"]);
        assert_eq!(xdotool_args(&up, SCREEN).unwrap(), ["mouseup", "1"]);
        assert_eq!(qmp_commands(&down, SCREEN).unwrap().0, vec![abs_events(10, 20, SCREEN), button("left", true)]);
        assert_eq!(qmp_commands(&up, SCREEN).unwrap().0, vec![button("left", false)]);
        assert!(android_command(&down, SCREEN).is_err());
        let args = xdotool_args(&Input::Tap { x: 10.6, y: 20.0 }, SCREEN).unwrap();
        assert_eq!(args, ["mousemove", "10", "20", "click", "1"]);
        let right = xdotool_args(&Input::LongPress { x: 5.0, y: 5.0 }, SCREEN).unwrap();
        assert_eq!(right.last().map(String::as_str), Some("3"));
    }

    #[test]
    fn a_point_off_the_screen_is_refused() {
        assert!(xdotool_args(&Input::Tap { x: 1280.0, y: 10.0 }, SCREEN).is_err());
        assert!(xdotool_args(&Input::Tap { x: -1.0, y: 10.0 }, SCREEN).is_err());
        assert!(qmp_commands(&Input::Tap { x: f64::NAN, y: 10.0 }, SCREEN).is_err());
    }

    #[test]
    fn typing_is_one_argument_after_a_double_dash() {
        let args = xdotool_args(&Input::Text { text: "--help; rm -rf /".into() }, SCREEN).unwrap();
        assert_eq!(args, ["type", "--delay", "8", "--", "--help; rm -rf /"]);
        assert!(xdotool_args(&Input::Text { text: "a\nb".into() }, SCREEN).is_err());
        assert!(xdotool_args(&Input::Text { text: "x".repeat(MAX_TEXT + 1) }, SCREEN).is_err());
    }

    #[test]
    fn only_known_keys_are_pressed() {
        assert_eq!(xdotool_args(&Input::Key { name: "enter".into() }, SCREEN).unwrap(), ["key", "Return"]);
        assert!(xdotool_args(&Input::Key { name: "ctrl+alt+Delete".into() }, SCREEN).is_err());
        assert!(qmp_commands(&Input::Key { name: "home".into() }, SCREEN).is_err());
    }

    #[test]
    fn scrolling_down_is_the_wheel_down_button() {
        let args = xdotool_args(&Input::Scroll { x: 1.0, y: 1.0, dy: 3 }, SCREEN).unwrap();
        assert_eq!(args[3..], ["click", "--repeat", "3", "5"]);
        let up = xdotool_args(&Input::Scroll { x: 1.0, y: 1.0, dy: -2 }, SCREEN).unwrap();
        assert_eq!(up.last().map(String::as_str), Some("4"));
        assert!(xdotool_args(&Input::Scroll { x: 1.0, y: 1.0, dy: 0 }, SCREEN).is_err());
        assert!(xdotool_args(&Input::Scroll { x: 1.0, y: 1.0, dy: 99 }, SCREEN).is_err());
    }

    #[test]
    fn a_vm_click_presses_and_releases_in_separate_commands() {
        let (list, _) = qmp_commands(&Input::Tap { x: 1279.0, y: 0.0 }, SCREEN).unwrap();
        assert_eq!(list.len(), 3);
        let events = &list[0]["arguments"]["events"];
        assert_eq!(events[0]["data"]["value"], 32767);
        assert_eq!(events[1]["data"]["value"], 0);
        assert_eq!(list[1]["arguments"]["events"][0]["data"], json!({ "down": true, "button": "left" }));
        assert_eq!(list[2]["arguments"]["events"][0]["data"], json!({ "down": false, "button": "left" }));
    }

    #[test]
    fn a_vm_types_with_shift_and_skips_what_a_keyboard_cannot() {
        let (list, skipped) = qmp_commands(&Input::Text { text: "Hi!é".into() }, SCREEN).unwrap();
        assert_eq!(list.len(), 3);
        assert_eq!(list[0]["arguments"]["keys"], json!([{ "type": "qcode", "data": "shift" }, { "type": "qcode", "data": "h" }]));
        assert_eq!(list[1]["arguments"]["keys"], json!([{ "type": "qcode", "data": "i" }]));
        assert_eq!(list[2]["arguments"]["keys"][1]["data"], "1");
        assert_eq!(skipped, "é");
    }

    #[test]
    fn an_android_clone_is_driven_like_a_docked_phone() {
        let (line, _) = android_command(&Input::Tap { x: 100.0, y: 200.0 }, (1080, 2400)).unwrap();
        assert_eq!(line, "input tap 100 200");
        let (line, _) = android_command(&Input::Key { name: "back".into() }, (1080, 2400)).unwrap();
        assert_eq!(line, "input keyevent 4");
        let (line, _) = android_command(&Input::Scroll { x: 500.0, y: 1200.0, dy: 2 }, (1080, 2400)).unwrap();
        assert!(line.starts_with("input swipe 500 1392 500 1008"), "{line}");
    }

    #[test]
    fn typed_words_never_reach_the_access_log() {
        let body = br#"{"key":"m:debian-1","action":"text","text":"hunter2"}"#;
        assert!(!recorded(body).contains("hunter2"));
        assert_eq!(recorded(br#"{"key":"m:x","action":"scroll","x":1,"y":1,"dy":2}"#), "scroll");
    }

    /// A stand-in for QEMU's control port: greets, then answers every line, an event first.
    fn fake_qmp(answer: &'static str) -> (u16, std::thread::JoinHandle<Vec<String>>) {
        let listener = std::net::TcpListener::bind("127.0.0.1:0").unwrap();
        let port = listener.local_addr().unwrap().port();
        let seen = std::thread::spawn(move || {
            let (stream, _) = listener.accept().unwrap();
            let mut reader = BufReader::new(stream.try_clone().unwrap());
            let mut writer = stream;
            writer.write_all(b"{\"QMP\":{}}\n").unwrap();
            let mut lines = Vec::new();
            let mut line = String::new();
            while reader.read_line(&mut line).unwrap_or(0) > 0 {
                lines.push(line.trim().to_string());
                // QEMU sends events only once the handshake is done.
                let reply = if line.contains("qmp_capabilities") { "{\"return\":{}}".to_string() } else { format!("{{\"event\":\"X\"}}\n{answer}") };
                if writer.write_all(format!("{reply}\n").as_bytes()).is_err() {
                    break;
                }
                line.clear();
            }
            lines
        });
        (port, seen)
    }

    #[test]
    fn a_vm_gets_each_command_in_turn_over_its_control_port() {
        let (port, seen) = fake_qmp("{\"return\":{}}");
        let (commands, _) = qmp_commands(&Input::Tap { x: 10.0, y: 10.0 }, SCREEN).unwrap();
        qmp_send(port, &commands).unwrap();
        let lines = seen.join().unwrap();
        assert_eq!(lines.len(), 4, "the handshake, then the move, the press and the release");
        assert!(lines[0].contains("qmp_capabilities"));
        assert!(lines[2].contains("\"down\":true") && lines[3].contains("\"down\":false"));
    }

    #[test]
    fn a_vm_that_refuses_says_so() {
        let (port, _seen) = fake_qmp("{\"error\":{\"class\":\"GenericError\"}}");
        let (commands, _) = qmp_commands(&Input::Key { name: "enter".into() }, SCREEN).unwrap();
        assert_eq!(qmp_send(port, &commands).unwrap_err(), "the VM did not take that");
    }

    #[test]
    fn a_png_header_gives_the_screen_size() {
        let mut png = b"\x89PNG\r\n\x1a\n\0\0\0\rIHDR".to_vec();
        png.extend_from_slice(&1280u32.to_be_bytes());
        png.extend_from_slice(&800u32.to_be_bytes());
        assert_eq!(png_size(&png), Some((1280, 800)));
        assert_eq!(png_size(b"not a picture at all, not at all"), None);
    }

    #[test]
    fn the_host_report_says_what_runs_machines() {
        let report = host(true, false, true);
        assert_eq!(report["on"], true);
        assert_eq!(report["loopback"], false);
        for key in ["docker", "qemu", "pwsh", "git"] {
            assert!(report[key].is_boolean(), "{key}");
            assert!(report["tools"][key]["state"].is_string(), "{key}");
        }
        assert!(report["most"]["cores"].as_u64().unwrap() >= 1);
    }

    fn said(ok: bool, out: &str, err: &str) -> Said {
        Said::This { ok, out: out.into(), err: err.into() }
    }

    #[test]
    fn docker_is_ready_only_when_its_engine_answers() {
        let ready = docker_from(said(true, "29.10.2\n", ""));
        assert_eq!((ready.state, ready.version.as_str()), (READY, "29.10.2"));
        assert_eq!(docker_from(Said::NotHere).state, MISSING);
        assert_eq!(docker_from(Said::Nothing).state, DAEMON_STOPPED, "one that hangs is not ready");
        for err in ["Cannot connect to the Docker daemon at unix:///var/run/docker.sock. Is the docker daemon running?", "error during connect: open //./pipe/dockerDesktopLinuxEngine: The system cannot find the file specified."] {
            assert_eq!(docker_from(said(false, "", err)).state, DAEMON_STOPPED, "{err}");
        }
        // Older versions answer with nothing and still say it went well.
        assert_eq!(docker_from(said(true, "\n", "ERROR: Cannot connect to the Docker daemon")).state, DAEMON_STOPPED);
        for err in ["permission denied while trying to connect to the Docker daemon socket", "open //./pipe/docker_engine: Access is denied."] {
            let denied = docker_from(said(false, "", err));
            assert!(denied.state == PERMISSION_DENIED && denied.is_here() && !denied.is_ready(), "{err}");
        }
    }

    #[test]
    fn an_old_powershell_is_not_enough() {
        assert_eq!(pwsh_from(said(true, "PowerShell 7.4.6\n", "")).state, READY);
        assert_eq!(pwsh_from(said(true, "PowerShell 7.2.0\n", "")).state, READY);
        assert_eq!(pwsh_from(said(true, "PowerShell 10.0.1\n", "")).state, READY);
        let old = pwsh_from(said(true, "PowerShell 7.1.7\n", ""));
        assert_eq!((old.state, old.version.as_str()), (TOO_OLD, "7.1.7"));
        assert!(old.detail.contains("7.2"));
        assert_eq!(pwsh_from(Said::NotHere).state, MISSING);
    }

    #[test]
    fn a_vm_with_no_hypervisor_is_called_slow() {
        assert!(qemu_from("9.1.0".into(), "tcg").detail.contains("very slowly"));
        assert!(qemu_from("9.1.0".into(), "kvm").detail.is_empty() && qemu_from("9.1.0".into(), "whpx").is_ready());
        assert_eq!(version_in("QEMU emulator version 9.1.0 (v9.1.0-12064)").as_deref(), Some("9.1.0"));
        assert!(["kvm", "whpx", "tcg"].contains(&accel()));
    }

    #[test]
    fn an_answer_is_kept_a_moment_then_asked_for_again() {
        let slot = Mutex::new(None);
        assert_eq!(kept(&slot, || 1), 1);
        assert_eq!(kept(&slot, || 2), 1, "still fresh");
        *slot.lock().unwrap() = Instant::now().checked_sub(PROBE_HOLDS).map(|old| (old, 1));
        assert_eq!(kept(&slot, || 3), 3, "asked again");
    }

    #[test]
    fn a_program_that_is_not_there_is_missing() {
        assert!(matches!(ask("castle-no-such-program".as_ref(), &["--version"]), Said::NotHere));
    }
}

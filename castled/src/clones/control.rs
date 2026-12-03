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
//! `host` says what this computer has for running clones (Docker, QEMU, PowerShell 7), for
//! the app's choice of where machines run.

use std::{
    io::{BufRead, BufReader, Write},
    net::TcpStream,
    process::Command,
};

use serde::Deserialize;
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
fn on_path(name: &str) -> bool {
    let Some(path) = std::env::var_os("PATH") else { return false };
    let names: Vec<String> = if cfg!(windows) { ["exe", "cmd", "bat"].iter().map(|ext| format!("{name}.{ext}")).collect() } else { vec![name.to_string()] };
    std::env::split_paths(&path).any(|dir| names.iter().any(|n| dir.join(n).is_file()))
}

fn qemu_found() -> bool {
    #[cfg(windows)]
    if std::path::Path::new(QEMU_WINDOWS).is_file() {
        return true;
    }
    on_path("qemu-system-x86_64")
}

/// What this computer has for running clones. `on`: the box has its clonewars folder now.
/// `loopback`: it listens on this computer alone, which starting machines needs.
/// `folder`: a clonewars folder is near it, so Automation Stable can be turned on.
pub fn host(on: bool, loopback: bool, folder: bool) -> Value {
    json!({
        "on": on,
        "loopback": loopback,
        "folder": folder,
        "os": std::env::consts::OS,
        "docker": on_path("docker"),
        "qemu": qemu_found(),
        "pwsh": on_path("pwsh"),
    })
}

impl Clones {
    /// Does one input on a running machine. The picture the app shows sets the pixels; a
    /// machine whose screen has not been looked at yet has no size to go by.
    pub fn input(&self, body: &InputBody) -> ClonesResult<Value> {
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
                let mut cmd = hidden(Command::new(adb));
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
        for key in ["docker", "qemu", "pwsh"] {
            assert!(report[key].is_boolean(), "{key}");
        }
    }
}

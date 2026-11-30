//! Docked phones: the Android devices plugged into the box, as Automation Stable shows them.
//!
//! Everything here is read through `adb`, the tool Android itself provides for a computer to
//! talk to a phone over its cable. The box runs one adb server (on a Castle box,
//! `castle-adb.service`); this module is only ever a client of it, so the daemon needs no
//! access to USB of its own. A phone has to have USB debugging on and to have accepted this
//! box once ("Always allow from this computer") before it says anything.
//!
//! Nothing here changes a phone. It reads what the phone already knows about itself:
//!   * whether it is awake, and how long ago its screen last came on and went off
//!   * how long ago a person last touched it (Android's own "last user activity")
//!   * battery, charging and temperature, and whether Wi-Fi and Bluetooth are on
//!
//! "Last reached" is this box's side of it: the last moment a phone answered the box.

use std::{
    process::{Command, Stdio},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::Serialize;

/// A phone that does not answer in this long is shown as not answering, not waited for.
const ADB_TIMEOUT: Duration = Duration::from_secs(8);
const ADB_POLL: Duration = Duration::from_millis(40);
/// Between the answers to the questions asked of a phone in one go.
const MARK: &str = "---castle---";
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
}

#[derive(Serialize)]
pub struct Docked {
    /// False when the box has no adb to ask with; `reason` says so.
    pub available: bool,
    pub reason: String,
    pub phones: Vec<Phone>,
}

fn adb() -> Command {
    let mut cmd = Command::new(std::env::var("CASTLE_ADB").unwrap_or_else(|_| "adb".into()));
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::null());
    cmd
}

/// Runs adb and returns what it printed, or None when it is missing, fails or takes too long.
fn ask(args: &[&str]) -> Option<String> {
    let mut child = adb().args(args).spawn().ok()?;
    let started = Instant::now();
    loop {
        match child.try_wait() {
            Ok(Some(_)) => break,
            Ok(None) if started.elapsed() < ADB_TIMEOUT => std::thread::sleep(ADB_POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return None;
            }
        }
    }
    let out = child.wait_with_output().ok()?;
    out.status.success().then(|| String::from_utf8_lossy(&out.stdout).replace('\r', ""))
}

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

/// "886201 (71796 ms ago)" -> 71 (seconds).
fn seconds_ago(value: Option<&str>) -> Option<u64> {
    let inside = value?.split_once('(')?.1;
    inside.split_whitespace().next()?.parse::<u64>().ok().map(|ms| ms / 1000)
}

/// Fills a phone in from the answers to `QUESTIONS`, in order.
fn read_answers(phone: &mut Phone, answers: &str) {
    let mut parts = answers.split(MARK).map(str::trim);
    let (model, android) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (battery, power, uptime) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""), parts.next().unwrap_or(""));
    let (wifi, bluetooth) = (parts.next().unwrap_or(""), parts.next().unwrap_or(""));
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
}

/// One line sent to the phone's shell, so a phone is asked once, not seven times.
fn questions() -> String {
    [
        "getprop ro.product.model",
        "getprop ro.build.version.release",
        "dumpsys battery",
        "dumpsys power | grep -E 'mWakefulness=|mLastWakeTime=|mLastSleepTime=|lastUserActivityTime='",
        "cat /proc/uptime",
        "settings get global wifi_on",
        "settings get global bluetooth_on",
    ]
    .join(&format!("; echo {MARK}; "))
}

/// Every phone plugged into the box, with what each says of itself.
pub fn list() -> Docked {
    let Some(devices) = ask(&["devices", "-l"]) else {
        return Docked { available: false, reason: "The box has no adb, or its adb server is not running.".into(), phones: Vec::new() };
    };
    let ask_each = questions();
    let phones = parse_devices(&devices)
        .into_iter()
        .map(|(serial, state, model)| {
            let mut phone = Phone { id: serial.clone(), name: model, state: if state == "unauthorized" { "locked" } else { "offline" }, ..Phone::default() };
            if state == "device" {
                if let Some(answers) = ask(&["-s", &serial, "shell", &ask_each]) {
                    read_answers(&mut phone, &answers);
                    phone.state = "ready";
                    phone.reached = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64);
                }
            }
            phone
        })
        .collect();
    Docked { available: true, reason: String::new(), phones }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_device_list_gives_serial_state_and_a_readable_model() {
        let text = "* daemon started successfully\nList of devices attached\nZT4228 device usb:3-3 product:kansas_g_sys model:moto_g___2025 device:kansas transport_id:1\nR58M unauthorized usb:1-2 transport_id:2\n\n";
        assert_eq!(
            parse_devices(text),
            [("ZT4228".to_string(), "device".to_string(), "moto g 2025".to_string()), ("R58M".to_string(), "unauthorized".to_string(), String::new())]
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
        ]
        .join(&format!("\n{MARK}\n"));
        let mut phone = Phone::default();
        read_answers(&mut phone, &answers);
        assert_eq!(phone.name, "moto g - 2025");
        assert_eq!((phone.battery, phone.charging, phone.charge_milliamps, phone.celsius), (Some(43), true, Some(500), Some(28.0)));
        assert_eq!((phone.awake, phone.screen_on_ago, phone.screen_off_ago, phone.touched_ago), (Some(true), Some(71), Some(73), Some(151)));
        assert_eq!((phone.up, phone.wifi, phone.bluetooth), (Some(958), Some(false), Some(true)));
    }

    #[test]
    fn a_phone_that_says_nothing_is_left_empty() {
        let mut phone = Phone { name: "from adb".into(), ..Phone::default() };
        read_answers(&mut phone, "");
        assert_eq!(phone.name, "from adb");
        assert_eq!((phone.battery, phone.awake, phone.touched_ago, phone.wifi), (None, None, None, None));
    }
}

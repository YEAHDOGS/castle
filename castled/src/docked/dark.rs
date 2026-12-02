//! Dark mode for a docked phone that runs something all day: its screen at the lowest
//! brightness and never going to sleep while it is plugged in, so a game or an automation
//! keeps running (Android pauses most apps when the screen sleeps) without lighting the room
//! or wearing the screen. Light puts back what the phone had before.
//!
//! It is not the panel switched off: without root, the only way to do that with apps still
//! drawing is a helper program pushed to the phone (how scrcpy does it), which Castle does
//! not have. The lowest brightness is what Android's own settings allow.
//!
//! The phone keeps its own earlier settings in `/data/local/tmp/castle/castle-dark.saved`
//! (brightness, automatic brightness, stay awake while charging), written once when dark mode
//! starts, so Light restores them even after the box restarted. Whether that file is there is
//! how the box tells a phone is in dark mode (docked.rs asks with the other questions).
//!
//! The lines sent over adb are fixed text: nothing a caller sends is part of them.

use serde::{Deserialize, Serialize};

use super::{Adb, Refused, checked, lock_for};

/// The file whose being there means dark mode is on.
pub const SAVED: &str = "/data/local/tmp/castle/castle-dark.saved";

/// Keeps the phone's settings once, then: brightness by hand at its lowest, stay awake on
/// every kind of charger (1 AC, 2 USB, 4 wireless), and the screen woken so it stays on.
const DARK: &str = "mkdir -p /data/local/tmp/castle && cd /data/local/tmp/castle && if [ ! -f castle-dark.saved ]; then echo \"$(settings get system screen_brightness) $(settings get system screen_brightness_mode) $(settings get global stay_on_while_plugged_in)\" > castle-dark.saved; fi; settings put system screen_brightness_mode 0; settings put system screen_brightness 0; settings put global stay_on_while_plugged_in 7; input keyevent KEYCODE_WAKEUP; echo dark";

/// Puts back what was kept, each value only when the phone had one (a number). Fixed text;
/// the values read back are the phone's own and are checked to be digits before use.
const LIGHT: &str = "cd /data/local/tmp/castle 2>/dev/null && if [ -f castle-dark.saved ]; then read b m s < castle-dark.saved; case \"$b\" in ''|*[!0-9]*) ;; *) settings put system screen_brightness \"$b\" ;; esac; case \"$m\" in ''|*[!0-9]*) ;; *) settings put system screen_brightness_mode \"$m\" ;; esac; case \"$s\" in ''|*[!0-9]*) settings put global stay_on_while_plugged_in 0 ;; *) settings put global stay_on_while_plugged_in \"$s\" ;; esac; rm -f castle-dark.saved; fi; echo light";

/// The question docked.rs adds to the ones it asks every phone.
pub const QUESTION: &str = "if [ -f /data/local/tmp/castle/castle-dark.saved ]; then echo dark; else echo light; fi";

#[derive(Deserialize)]
pub struct Body {
    pub serial: String,
    pub on: bool,
}

#[derive(Serialize, Debug, PartialEq)]
pub struct View {
    pub serial: String,
    /// Whether the phone is in dark mode now; None when its answer was not understood.
    pub dark: Option<bool>,
}

/// What the phone answered to `QUESTION`, `DARK` or `LIGHT`.
pub fn read(answer: &str) -> Option<bool> {
    match answer.trim().lines().last().map(str::trim) {
        Some("dark") => Some(true),
        Some("light") => Some(false),
        _ => None,
    }
}

pub fn set(body: &Body) -> Result<View, Refused> {
    set_with(&Adb::from_env(), body)
}

fn set_with(adb: &Adb, body: &Body) -> Result<View, Refused> {
    checked(adb, &body.serial)?;
    let lock = lock_for(&body.serial);
    let _one_at_a_time = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    let answer = adb.ask(&["-s", &body.serial, "shell", if body.on { DARK } else { LIGHT }]).ok_or(Refused::NoAnswer)?;
    Ok(View { serial: body.serial.clone(), dark: read(&answer) })
}

#[cfg(test)]
mod tests {
    use super::super::tests::{calls, fake_adb};
    use super::*;

    #[test]
    fn answers() {
        assert_eq!(read("dark\n"), Some(true));
        assert_eq!(read("Error: something\nlight"), Some(false));
        assert_eq!(read(""), None);
        assert_eq!(read("darkness"), None);
    }

    #[test]
    fn the_lines_are_fixed_and_restore_only_numbers() {
        for line in [DARK, LIGHT, QUESTION] {
            assert!(line.contains(SAVED.rsplit('/').next().unwrap()), "every line uses the one saved file");
        }
        // Nothing read back from the phone reaches `settings` unless it is digits.
        assert_eq!(LIGHT.matches("*[!0-9]*").count(), 3);
        assert!(DARK.contains("if [ ! -f castle-dark.saved ]"), "a second Dark never overwrites what was kept");
    }

    #[test]
    fn only_a_docked_phone_is_sent_a_line() {
        let Some((adb, dir)) = fake_adb("dark") else { return };
        assert_eq!(set_with(&adb, &Body { serial: "NOPE0001".into(), on: true }), Err(Refused::NotDocked));
        assert!(matches!(set_with(&adb, &Body { serial: "bad serial; reboot".into(), on: true }), Err(Refused::Bad(_))));
        let done = set_with(&adb, &Body { serial: "FAKE0001".into(), on: true }).unwrap();
        assert_eq!(done.serial, "FAKE0001");
        let made = calls(&dir);
        let sent: Vec<&Vec<String>> = made.iter().filter(|c| c.first().map(String::as_str) == Some("-s")).collect();
        assert_eq!(sent.len(), 1, "one line, to the docked phone only: {made:?}");
        assert_eq!(sent[0], &vec!["-s".to_string(), "FAKE0001".into(), "shell".into(), DARK.into()]);
        let _ = std::fs::remove_dir_all(dir);
    }
}

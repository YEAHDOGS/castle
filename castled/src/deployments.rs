//! Deployments: a plan for getting a machine the way it should be, as steps in order.
//!
//! A deployment has a name, what it is for, what it is run against (an Android phone docked
//! to the box, a PC, the box itself, or nothing) and a list of steps. A step is one of:
//!   * person: instructions for a person (a small Markdown subset, read by the app), which
//!     they confirm with "Done". It may ask for a short answer, kept in the run ("what did
//!     the site say?").
//!   * action: something a machine does. Always one entry from the fixed catalog below, with
//!     parameters checked against what that entry accepts.
//!   * check: a catalog entry whose result decides pass or fail ("the phone is seen and has
//!     allowed this box").
//!
//! There is no free shell, ever. A deployment made in the app can only name catalog entries,
//! and every parameter is checked: package names are `[A-Za-z0-9._]` only, choices come from
//! fixed lists, numbers from fixed ranges, and nothing unknown is accepted (an extra field is
//! refused, not ignored). That is what keeps "create a deployment" from being "run any
//! command on the box" for whoever holds an admin session. It matters doubly for Android:
//! `adb shell` joins its arguments into one line for the phone's own shell, so a package name
//! with a space or a `;` in it would be a command. The checks are the protection there.
//!
//! The built-in deployments are JSON files compiled in from `castled/deployments/`. They are
//! read-only in the app and can be copied as the start of a new one. Custom deployments and
//! runs are kept in the vault's private folder (`.castle/deployments/`), written only when
//! they change.
//!
//! A run is one deployment carried out against one target. It keeps each step's state
//! (waiting, running, done, failed, skipped, interrupted), who did it, when, and its output.
//! Steps go strictly in order. Machine steps run in the background, one at a time across the
//! whole box. A person can run "everything automatic up to the next step that needs me";
//! steps marked careful (removing apps, restarting into the bootloader) never run by
//! chaining: each needs its own press. A failed step can be retried or skipped with a reason,
//! and a run can be stopped (a step already running finishes, bounded by its time limit).
//! Runs survive a restart of the daemon: a step that was running is marked interrupted.
//! A start may carry a key of the caller's (`Idempotency-Key`): asking again with it within a
//! day gives back the run it started, so a lost answer never starts a second one.
//!
//! What this does not protect against:
//!   * an admin who removes apps the phone needs. Removals are "for this user only", so
//!     `android.restore` (or a factory reset) brings them back, but a phone without its
//!     keyboard or launcher can be awkward to reach until then.
//!   * what F-Droid (or any app installed later) does. The box downloads F-Droid over HTTPS
//!     from its fixed address, records the size and SHA-256 in the run, and installs it only
//!     when its signing certificate is F-Droid's (`signing_certs`). The box reads which
//!     certificate signed it; the phone checks that the signature is good when it installs,
//!     and checks every later update against the first install.
//!   * a phone that lies about itself. Bootloader state and the like are what `getprop` says.
//!   * anyone with the box's admin rights: they can run deployments, which is the point.
//!
//! Nothing here flashes a phone or unlocks a bootloader. Reading Motorola's unlock data is
//! as far as it goes.

use std::{
    collections::{HashMap, HashSet},
    ffi::{OsStr, OsString},
    io::Read,
    path::{Path, PathBuf},
    process::Stdio,
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use axum::{
    Extension, Json,
    extract::{Query, State},
    http::{HeaderMap, StatusCode},
};
use serde::{Deserialize, Serialize};
use serde_json::{Map, Value, json};

use crate::{ApiError, ApiResult, Who};

// ---------------------------------------------------------------------------------------
// Limits
// ---------------------------------------------------------------------------------------

const MAX_NAME: usize = 80;
const MAX_PURPOSE: usize = 600;
const MAX_STEPS: usize = 60;
const MAX_TITLE: usize = 120;
const MAX_TEXT: usize = 8000;
const MAX_WARNING: usize = 1200;
const MAX_ASK: usize = 200;
const MAX_ANSWER: usize = 2000;
const MAX_REASON: usize = 300;
const MAX_PACKAGES: usize = 100;
const MAX_PACKAGE_LEN: usize = 200;
const MAX_ID: usize = 40;
const MAX_CUSTOM: usize = 100;
const MAX_RUNS: usize = 100;
/// A step's output is kept to this many bytes; the rest is cut with a note.
const MAX_OUTPUT: usize = 64 * 1024;
/// What is read from a program before the rest is thrown away.
const MAX_READ: usize = 1024 * 1024;
/// Package lists kept in a run.
const MAX_LISTED: usize = 3000;
/// Rows of a box report kept in a run.
const MAX_REPORT_ROWS: usize = 200;
const MAX_WAIT_SECONDS: i64 = 600;
const MAX_DOWNLOAD: u64 = 80 * 1024 * 1024;

const SHELL_TIMEOUT: Duration = Duration::from_secs(30);
const INSTALL_TIMEOUT: Duration = Duration::from_secs(180);
const DOWNLOAD_TIMEOUT: Duration = Duration::from_secs(180);
const REBOOT_TIMEOUT: Duration = Duration::from_secs(20);
const FASTBOOT_TIMEOUT: Duration = Duration::from_secs(20);
/// How long a phone sent to its bootloader is looked for before the step says so and ends.
const BOOTLOADER_LOOK: Duration = Duration::from_secs(40);
const POLL: Duration = Duration::from_millis(50);
const LOOK_EVERY: Duration = Duration::from_secs(2);

#[cfg(windows)]
const CREATE_NO_WINDOW: u32 = 0x0800_0000;

// Step and run states.
const WAITING: &str = "waiting";
const RUNNING: &str = "running";
const DONE: &str = "done";
const FAILED: &str = "failed";
const SKIPPED: &str = "skipped";
const INTERRUPTED: &str = "interrupted";
const ACTIVE: &str = "active";
const STOPPED: &str = "stopped";

const PERSON: &str = "person";
const ACTION: &str = "action";
const CHECK: &str = "check";
const TARGETS: [&str; 4] = ["android", "pc", "box", ""];

// ---------------------------------------------------------------------------------------
// Deployments and steps
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Step {
    #[serde(default)]
    pub id: String,
    /// person, action or check.
    pub kind: String,
    pub title: String,
    /// What the person reads, in the app's Markdown subset.
    #[serde(default)]
    pub text: String,
    /// Shown boxed, before the step is done.
    #[serde(default)]
    pub warning: String,
    /// A person step's question; the answer is kept in the run.
    #[serde(default)]
    pub ask: String,
    /// The catalog entry, for action and check steps.
    #[serde(default)]
    pub action: String,
    #[serde(default)]
    pub params: Map<String, Value>,
    /// Never run by chaining. Removing apps and restarting into the bootloader always are.
    #[serde(default)]
    pub careful: bool,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase", deny_unknown_fields)]
pub struct Deployment {
    #[serde(default)]
    pub id: String,
    pub name: String,
    #[serde(default)]
    pub purpose: String,
    /// android, pc, box, or "" for nothing in particular.
    #[serde(default)]
    pub target: String,
    /// Another deployment that has to have finished on the same target first.
    #[serde(default)]
    pub requires: String,
    /// Compiled in: read-only. Set by the box, whatever a caller sends.
    #[serde(default)]
    pub builtin: bool,
    pub steps: Vec<Step>,
}

/// The built-in deployments, in the order the app lists them.
const BUILT_IN: [&str; 6] = [
    include_str!("../deployments/android-clean.json"),
    include_str!("../deployments/android-unlock-check.json"),
    include_str!("../deployments/android-new-system.json"),
    include_str!("../deployments/windows-phoenix.json"),
    include_str!("../deployments/windows-emergency.json"),
    include_str!("../deployments/android-bring-back.json"),
];

fn built_ins() -> Vec<Deployment> {
    BUILT_IN
        .iter()
        .filter_map(|raw| {
            let parsed = serde_json::from_str::<Deployment>(raw).map_err(|e| e.to_string()).and_then(|d| validate(d, true));
            match parsed {
                Ok(mut d) => {
                    d.builtin = true;
                    Some(d)
                }
                Err(e) => {
                    eprintln!("[castled] a built-in deployment is not valid: {e}");
                    None
                }
            }
        })
        .collect()
}

// ---------------------------------------------------------------------------------------
// The action catalog
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct Param {
    name: &'static str,
    label: &'static str,
    /// packages, choice, bool, number or report.
    kind: &'static str,
    /// For a choice: (value, words). The first is the default.
    choices: &'static [(&'static str, &'static str)],
    min: i64,
    max: i64,
    /// For a bool: its value when not given.
    on: bool,
}

const fn param(name: &'static str, label: &'static str, kind: &'static str) -> Param {
    Param { name, label, kind, choices: &[], min: 0, max: 0, on: false }
}

const fn choice(name: &'static str, label: &'static str, choices: &'static [(&'static str, &'static str)]) -> Param {
    Param { name, label, kind: "choice", choices, min: 0, max: 0, on: false }
}

#[derive(Serialize, Clone, Copy)]
#[serde(rename_all = "camelCase")]
pub struct Action {
    id: &'static str,
    label: &'static str,
    about: &'static str,
    /// "android" when it needs a docked phone, "" when it runs on the box itself.
    target: &'static str,
    /// It can be a check: its result is a pass or a fail.
    check: bool,
    /// always, never, or sometimes (see `careful_by_catalog`).
    careful: &'static str,
    params: &'static [Param],
}

const PACKAGES: Param = param("packages", "Package names", "packages");
const WHICH: &[(&str, &str)] = &[("third-party", "Apps a person installed"), ("all", "Every package"), ("disabled", "Turned off packages")];
const NEED: &[(&str, &str)] = &[("any", "At least one is installed"), ("all", "Every one is installed")];
const LOCK_STATES: &[(&str, &str)] = &[("unlocked", "Unlocked"), ("locked", "Locked")];
const REBOOT_TO: &[(&str, &str)] = &[("system", "Android"), ("bootloader", "The bootloader"), ("recovery", "Recovery")];
const ON_OFF: &[(&str, &str)] = &[("on", "On"), ("off", "Off")];

/// Things the box can download and put on a phone. Nothing else is ever fetched.
/// What the box can install: id, name, its fixed address, and the SHA-256 of the certificate
/// it must be signed with (F-Droid's, as F-Droid publishes it; read from F-Droid.apk on
/// 2026-12-01 too).
const INSTALLABLE: [(&str, &str, &str, &str); 1] = [("fdroid", "F-Droid", "https://f-droid.org/F-Droid.apk", "43238d512c1e5eb2d6569f4a3afbf5523418b82e0a3ed1552770abb9a9c9ccab")];
const INSTALL_WHAT: &[(&str, &str)] = &[("fdroid", "F-Droid")];

/// Settings a check may read: (id, words, namespace, key). Reading only.
const SETTINGS: [(&str, &str, &str, &str); 6] = [
    ("debugging", "USB debugging", "global", "adb_enabled"),
    ("developer-options", "Developer options", "global", "development_settings_enabled"),
    ("stay-awake", "Stay awake while charging", "global", "stay_on_while_plugged_in"),
    ("wifi", "Wi-Fi", "global", "wifi_on"),
    ("bluetooth", "Bluetooth", "global", "bluetooth_on"),
    ("mobile-data", "Mobile data", "global", "mobile_data"),
];
const SETTING_NAMES: &[(&str, &str)] = &[
    ("debugging", "USB debugging"),
    ("developer-options", "Developer options"),
    ("stay-awake", "Stay awake while charging"),
    ("wifi", "Wi-Fi"),
    ("bluetooth", "Bluetooth"),
    ("mobile-data", "Mobile data"),
];

pub const CATALOG: [Action; 14] = [
    Action { id: "android.seen", label: "The phone is seen", about: "The chosen phone is plugged in and has allowed this box.", target: "android", check: true, careful: "never", params: &[] },
    Action { id: "android.info", label: "Read about the phone", about: "Model, Android version, carrier, chip, and whether its bootloader is locked and may be unlocked.", target: "android", check: false, careful: "never", params: &[] },
    Action { id: "android.bootloader", label: "Bootloader state", about: "Passes when the phone's bootloader is locked or unlocked, as chosen.", target: "android", check: true, careful: "never", params: &[choice("expect", "It should be", LOCK_STATES)] },
    Action { id: "android.packages", label: "List the apps", about: "Lists the packages on the phone. The list is kept in the run.", target: "android", check: false, careful: "never", params: &[choice("which", "Which", WHICH)] },
    Action { id: "android.installed", label: "Apps are installed", about: "Passes when any one, or every one, of these packages is on the phone.", target: "android", check: true, careful: "never", params: &[PACKAGES, choice("need", "Passes when", NEED)] },
    Action {
        id: "android.uninstall",
        label: "Remove apps",
        about: "Removes these packages, skipping any that are not there, and reports each. For this user only, it can be undone with Bring apps back.",
        target: "android",
        check: false,
        careful: "always",
        params: &[PACKAGES, Param { name: "forUserOnly", label: "For this user only (can be undone)", kind: "bool", choices: &[], min: 0, max: 0, on: true }],
    },
    Action { id: "android.restore", label: "Bring apps back", about: "Puts back packages that were removed for this user, from the copy the phone keeps.", target: "android", check: false, careful: "never", params: &[PACKAGES] },
    Action { id: "android.disable", label: "Turn apps off", about: "Turns these packages off for this user, skipping any that are not there.", target: "android", check: false, careful: "always", params: &[PACKAGES] },
    Action { id: "android.install", label: "Install an app", about: "The box downloads it over HTTPS from its fixed address, records its size and SHA-256, and installs it only when the certificate it is signed with is its maker's.", target: "android", check: false, careful: "never", params: &[choice("what", "App", INSTALL_WHAT)] },
    Action { id: "android.reboot", label: "Restart the phone", about: "Restarts it into Android, its bootloader or recovery.", target: "android", check: false, careful: "sometimes", params: &[choice("to", "Into", REBOOT_TO)] },
    Action { id: "android.setting", label: "A setting is on or off", about: "Reads one setting and passes when it is as expected. Changes nothing.", target: "android", check: true, careful: "never", params: &[choice("name", "Setting", SETTING_NAMES), choice("expect", "It should be", ON_OFF)] },
    Action { id: "android.unlock-data", label: "Read the unlock data", about: "With the phone in its bootloader, reads Motorola's unlock data for their unlock page. Unlocks nothing.", target: "android", check: false, careful: "never", params: &[] },
    Action { id: "box.report", label: "Attach a box report", about: "Runs one of the box's read-only inventory reports and keeps it in the run.", target: "", check: false, careful: "never", params: &[param("id", "Report", "report")] },
    Action { id: "wait", label: "Wait", about: "Waits a number of seconds.", target: "", check: false, careful: "never", params: &[Param { name: "seconds", label: "Seconds", kind: "number", choices: &[], min: 1, max: MAX_WAIT_SECONDS, on: false }] },
];

fn catalog_entry(id: &str) -> Option<&'static Action> {
    CATALOG.iter().find(|a| a.id == id)
}

/// The catalog's own rule: removing and turning off apps, and restarting into anything but
/// Android, are always careful.
fn careful_by_catalog(action: &str, params: &Map<String, Value>) -> bool {
    match action {
        "android.uninstall" | "android.disable" => true,
        "android.reboot" => params.get("to").and_then(Value::as_str).unwrap_or("system") != "system",
        _ => false,
    }
}

/// Whether a step needs its own press: its deployment says so, or the catalog does.
pub fn careful(step: &Step) -> bool {
    step.kind != PERSON && (step.careful || careful_by_catalog(&step.action, &step.params))
}

fn report_ids() -> Vec<String> {
    let list = serde_json::to_value(crate::inventory::list()).unwrap_or(Value::Null);
    list["reports"].as_array().map(|r| r.iter().filter_map(|x| x["id"].as_str().map(str::to_string)).collect()).unwrap_or_default()
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct CatalogView {
    actions: &'static [Action],
    /// The box's inventory reports, for box.report: [{ id, label, about }].
    reports: Value,
}

// ---------------------------------------------------------------------------------------
// Checking a deployment
// ---------------------------------------------------------------------------------------

/// A package name as Android has them: a letter, then letters, digits, dots and underscores.
pub fn valid_package(name: &str) -> bool {
    !name.is_empty()
        && name.len() <= MAX_PACKAGE_LEN
        && name.starts_with(|c: char| c.is_ascii_alphabetic())
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '.' || c == '_')
}

/// An id for a deployment or a step: lower-case letters, digits and dashes.
fn valid_id(id: &str) -> bool {
    !id.is_empty() && id.len() <= MAX_ID && id.chars().all(|c| c.is_ascii_lowercase() || c.is_ascii_digit() || c == '-') && !id.starts_with('-')
}

/// An adb serial: what `adb devices` prints. It goes to adb as its own argument, never into
/// a shell line, but it is still kept to plain characters and may not look like an option.
fn valid_serial(serial: &str) -> bool {
    !serial.is_empty() && serial.len() <= 64 && !serial.starts_with('-') && serial.chars().all(|c| c.is_ascii_alphanumeric() || ".:_-".contains(c))
}

fn plain_text(text: &str, max: usize, what: &str) -> Result<String, String> {
    let text = text.trim();
    if text.chars().count() > max {
        return Err(format!("{what} is too long (at most {max} characters)"));
    }
    if text.chars().any(|c| c.is_control() && c != '\n' && c != '\t') {
        return Err(format!("{what} has characters that cannot be shown"));
    }
    Ok(text.to_string())
}

fn check_params(action: &Action, given: &Map<String, Value>, reports: &[String]) -> Result<Map<String, Value>, String> {
    if let Some(key) = given.keys().find(|k| !action.params.iter().any(|p| p.name == k.as_str())) {
        return Err(format!("“{}” has no setting called {key}", action.label));
    }
    let mut out = Map::new();
    for p in action.params {
        let value = given.get(p.name);
        let checked = match p.kind {
            "packages" => {
                let Some(Value::Array(list)) = value else {
                    return Err(format!("{} needs a list of package names", action.label));
                };
                if list.is_empty() || list.len() > MAX_PACKAGES {
                    return Err(format!("{} needs between 1 and {MAX_PACKAGES} package names", action.label));
                }
                let mut seen = HashSet::new();
                let mut names = Vec::new();
                for item in list {
                    let Some(name) = item.as_str() else { return Err("a package name has to be text".into()) };
                    if !valid_package(name) {
                        return Err(format!("“{}” is not a package name (letters, digits, dots and underscores only)", name.chars().take(60).collect::<String>()));
                    }
                    if seen.insert(name) {
                        names.push(Value::String(name.to_string()));
                    }
                }
                Value::Array(names)
            }
            "choice" => match value {
                None => Value::String(p.choices[0].0.to_string()),
                Some(Value::String(s)) if p.choices.iter().any(|c| c.0 == s) => Value::String(s.clone()),
                Some(_) => return Err(format!("{} for “{}” has to be one of: {}", p.label, action.label, p.choices.iter().map(|c| c.0).collect::<Vec<_>>().join(", "))),
            },
            "bool" => match value {
                None => Value::Bool(p.on),
                Some(Value::Bool(b)) => Value::Bool(*b),
                Some(_) => return Err(format!("{} for “{}” has to be true or false", p.label, action.label)),
            },
            "number" => match value.map(|v| v.as_i64()) {
                None => Value::from(p.min),
                Some(Some(n)) if (p.min..=p.max).contains(&n) => Value::from(n),
                Some(_) => return Err(format!("{} for “{}” has to be a whole number from {} to {}", p.label, action.label, p.min, p.max)),
            },
            "report" => match value {
                Some(Value::String(s)) if reports.iter().any(|r| r == s) => Value::String(s.clone()),
                _ => return Err(format!("“{}” needs one of the box's reports: {}", action.label, reports.join(", "))),
            },
            _ => return Err("unknown kind of setting".into()),
        };
        out.insert(p.name.to_string(), checked);
    }
    Ok(out)
}

/// Checks a deployment and returns it tidied: text trimmed, step ids filled in, every
/// parameter present with its default, and steps the catalog calls careful marked careful.
pub fn validate(mut d: Deployment, builtin: bool) -> Result<Deployment, String> {
    d.name = plain_text(&d.name, MAX_NAME, "The name")?;
    if d.name.is_empty() || d.name.contains('\n') {
        return Err("A deployment needs a name on one line".into());
    }
    d.purpose = plain_text(&d.purpose, MAX_PURPOSE, "What it is for")?;
    if !TARGETS.contains(&d.target.as_str()) {
        return Err("It runs against an Android phone, a PC, the box, or nothing".into());
    }
    if !d.id.is_empty() && !valid_id(&d.id) {
        return Err("That deployment id is not valid".into());
    }
    if !d.requires.is_empty() && (!valid_id(&d.requires) || d.requires == d.id) {
        return Err("What it needs first is not another deployment".into());
    }
    if builtin && d.id.is_empty() {
        return Err("A built-in deployment needs an id".into());
    }
    d.builtin = builtin;
    if d.steps.is_empty() || d.steps.len() > MAX_STEPS {
        return Err(format!("A deployment has between 1 and {MAX_STEPS} steps"));
    }
    // The box's reports are only looked up when a step attaches one.
    let reports = if d.steps.iter().any(|s| s.action == "box.report") { report_ids() } else { Vec::new() };
    let mut ids = HashSet::new();
    for (n, step) in d.steps.iter_mut().enumerate() {
        let at = format!("Step {}", n + 1);
        if step.id.is_empty() {
            step.id = format!("s{}", n + 1);
        }
        if !valid_id(&step.id) || !ids.insert(step.id.clone()) {
            return Err(format!("{at} needs an id of its own"));
        }
        step.title = plain_text(&step.title, MAX_TITLE, &format!("{at}'s title"))?;
        if step.title.is_empty() || step.title.contains('\n') {
            return Err(format!("{at} needs a title on one line"));
        }
        step.text = plain_text(&step.text, MAX_TEXT, &format!("{at}'s instructions"))?;
        step.warning = plain_text(&step.warning, MAX_WARNING, &format!("{at}'s warning"))?;
        step.ask = plain_text(&step.ask, MAX_ASK, &format!("{at}'s question"))?;
        match step.kind.as_str() {
            PERSON => {
                if !step.action.is_empty() || !step.params.is_empty() {
                    return Err(format!("{at} is for a person, so it runs nothing"));
                }
                step.careful = false;
            }
            ACTION | CHECK => {
                let Some(action) = catalog_entry(&step.action) else {
                    return Err(format!("{at}: “{}” is not something the box knows how to do", step.action.chars().take(60).collect::<String>()));
                };
                if step.kind == CHECK && !action.check {
                    return Err(format!("{at}: “{}” has no pass or fail, so it cannot be a check", action.label));
                }
                if action.target == "android" && d.target != "android" {
                    return Err(format!("{at}: “{}” needs a deployment run against an Android phone", action.label));
                }
                if !step.ask.is_empty() {
                    return Err(format!("{at} is done by the box, so it asks nothing"));
                }
                step.params = check_params(action, &step.params, &reports).map_err(|e| format!("{at}: {e}"))?;
                step.careful = step.careful || careful_by_catalog(&step.action, &step.params);
            }
            _ => return Err(format!("{at} is for a person, an action or a check")),
        }
    }
    Ok(d)
}

// ---------------------------------------------------------------------------------------
// Runs
// ---------------------------------------------------------------------------------------

#[derive(Serialize, Deserialize, Clone, Debug, Default, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct Target {
    /// android, pc, box, or "".
    pub kind: String,
    /// For a phone, its adb serial.
    pub id: String,
    pub name: String,
}

#[derive(Serialize, Deserialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct StepRun {
    pub state: String,
    /// Who confirmed, started or skipped it.
    pub by: String,
    pub started: u64,
    pub ended: u64,
    pub output: String,
    /// A person step's answer.
    pub answer: String,
    /// Why it was skipped.
    pub reason: String,
    /// What a machine step found, for the app to show (a package list, the unlock data).
    #[serde(default)]
    pub data: Value,
}

#[derive(Serialize, Deserialize, Clone, Debug)]
#[serde(rename_all = "camelCase")]
pub struct Run {
    pub id: String,
    /// The deployment as it was when the run started: changing it later changes no run.
    pub deployment: Deployment,
    pub target: Target,
    /// active, done or stopped.
    pub state: String,
    pub by: String,
    pub started: u64,
    pub ended: u64,
    pub steps: Vec<StepRun>,
    /// The key it was started with, good for a day (results.rs KEY_HOLDS_MS).
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub idempotency_key: Option<String>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct RunSummary {
    id: String,
    deployment: String,
    name: String,
    target: Target,
    state: String,
    started: u64,
    ended: u64,
    done: usize,
    total: usize,
    /// The step it is on, in words.
    current: String,
}

fn now() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_millis() as u64)
}

/// The step a run is on: the first one not done or skipped.
pub fn current(run: &Run) -> Option<usize> {
    run.steps.iter().position(|s| s.state != DONE && s.state != SKIPPED)
}

fn automatic(step: &Step) -> bool {
    step.kind == ACTION || step.kind == CHECK
}

/// A step that "run everything automatic" may start by itself.
fn chainable(run: &Run, i: usize) -> bool {
    let step = &run.deployment.steps[i];
    automatic(step) && !careful(step) && run.steps[i].state == WAITING
}

fn finish_if_done(run: &mut Run) {
    if current(run).is_none() {
        run.state = DONE.into();
        run.ended = now();
    }
}

fn mark_running(step: &mut StepRun, by: &str) {
    step.state = RUNNING.into();
    step.by = by.to_string();
    step.started = now();
    step.ended = 0;
    step.output.clear();
    step.reason.clear();
    step.data = Value::Null;
}

/// Keeps output to its bound, cutting at a character boundary.
fn bounded(mut text: String) -> String {
    if text.len() > MAX_OUTPUT {
        let mut cut = MAX_OUTPUT;
        while !text.is_char_boundary(cut) {
            cut -= 1;
        }
        text.truncate(cut);
        text.push_str("\n[cut: the rest was too long to keep]");
    }
    text
}

fn summary(run: &Run) -> RunSummary {
    RunSummary {
        id: run.id.clone(),
        deployment: run.deployment.id.clone(),
        name: run.deployment.name.clone(),
        target: run.target.clone(),
        state: run.state.clone(),
        started: run.started,
        ended: run.ended,
        done: run.steps.iter().filter(|s| s.state == DONE || s.state == SKIPPED).count(),
        total: run.steps.len(),
        current: current(run).map(|i| run.deployment.steps[i].title.clone()).unwrap_or_default(),
    }
}

/// What a machine step came to.
#[derive(Debug, Default)]
pub struct Outcome {
    pub ok: bool,
    pub output: String,
    pub data: Value,
}

impl Outcome {
    fn pass(output: impl Into<String>, data: Value) -> Self {
        Self { ok: true, output: output.into(), data }
    }
    fn fail(output: impl Into<String>) -> Self {
        Self { ok: false, output: output.into(), data: Value::Null }
    }
}

/// What a machine step is given while it works.
pub struct Ctx<'a> {
    pub dir: &'a Path,
    pub tools: &'a Tools,
    /// Adds a line to the step's output as it happens.
    pub say: &'a dyn Fn(&str),
    /// True once the run was stopped.
    pub stopped: &'a dyn Fn() -> bool,
}

/// What the box has to do after answering: start step `step` of run `run` in the background,
/// and carry on through the automatic steps after it when `chain` is set.
#[derive(Debug, Clone)]
pub struct Work {
    pub run: String,
    pub step: usize,
    pub chain: bool,
}

pub type Exec = dyn Fn(&Step, &Target, &Ctx) -> Outcome + Send + Sync;

pub struct Deployments {
    dir: PathBuf,
    builtin: Vec<Deployment>,
    custom: Mutex<Vec<Deployment>>,
    runs: Mutex<Vec<Run>>,
    tools: Tools,
    /// One machine step at a time across the whole box.
    turn: Mutex<()>,
}

fn lock<T>(m: &Mutex<T>) -> MutexGuard<'_, T> {
    m.lock().unwrap_or_else(|e| e.into_inner())
}

fn conflict(msg: &str) -> ApiError {
    ApiError::conflict(msg)
}

impl Deployments {
    /// Reads what was kept. A step that was running when the box stopped is marked
    /// interrupted: nobody knows how far it got.
    pub fn open(dir: PathBuf) -> Self {
        let read = |name: &str| std::fs::read(dir.join(name)).ok();
        let custom: Vec<Deployment> = read("custom.json").and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let mut runs: Vec<Run> = read("runs.json").and_then(|raw| serde_json::from_slice(&raw).ok()).unwrap_or_default();
        let mut interrupted = false;
        for step in runs.iter_mut().flat_map(|r| r.steps.iter_mut()).filter(|s| s.state == RUNNING) {
            step.state = INTERRUPTED.into();
            step.ended = now();
            step.output = bounded(format!("{}\nThe box restarted while this step was running, so how far it got is not known. Look at the machine before trying it again.", step.output).trim_start().to_string());
            interrupted = true;
        }
        let me = Self { dir, builtin: built_ins(), custom: Mutex::new(custom), runs: Mutex::new(runs), tools: Tools::from_env(), turn: Mutex::new(()) };
        if interrupted {
            me.save_runs(&lock(&me.runs));
        }
        me
    }

    fn save_runs(&self, runs: &[Run]) {
        if let Ok(raw) = serde_json::to_vec(runs) {
            crate::write_if_changed(&self.dir.join("runs.json"), &raw);
        }
    }

    fn save_custom(&self, custom: &[Deployment]) -> bool {
        serde_json::to_vec_pretty(custom).is_ok_and(|raw| crate::write_if_changed(&self.dir.join("custom.json"), &raw))
    }

    /// Built-in first, then the box's own, in the order they were made.
    pub fn all(&self) -> Vec<Deployment> {
        self.builtin.iter().cloned().chain(lock(&self.custom).iter().cloned()).collect()
    }

    pub fn find(&self, id: &str) -> Option<Deployment> {
        self.all().into_iter().find(|d| d.id == id)
    }

    /// Makes a deployment (no id) or changes one of the box's own.
    pub fn save(&self, d: Deployment) -> ApiResult<Deployment> {
        if self.builtin.iter().any(|b| b.id == d.id) {
            return Err(conflict("Built-in deployments cannot be changed. Copy one to start your own."));
        }
        let mut d = validate(d, false).map_err(|e| ApiError::bad(&e))?;
        if !d.requires.is_empty() && self.find(&d.requires).is_none() {
            return Err(ApiError::bad("What it needs first is not a deployment on this box"));
        }
        let mut custom = lock(&self.custom);
        if d.id.is_empty() {
            if custom.len() >= MAX_CUSTOM {
                return Err(conflict("This box has as many deployments as it keeps. Remove one first."));
            }
            d.id = format!("c-{}", crate::random_hex(4));
            custom.push(d.clone());
        } else {
            let Some(slot) = custom.iter_mut().find(|c| c.id == d.id) else { return Err(ApiError::not_found()) };
            *slot = d.clone();
        }
        if !self.save_custom(&custom) {
            return Err(ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()));
        }
        Ok(d)
    }

    /// Removes one of the box's own. Its runs stay: each keeps its own copy.
    pub fn delete(&self, id: &str) -> ApiResult<()> {
        if self.builtin.iter().any(|b| b.id == id) {
            return Err(conflict("Built-in deployments cannot be removed."));
        }
        let mut custom = lock(&self.custom);
        let before = custom.len();
        custom.retain(|c| c.id != id);
        if custom.len() == before {
            return Err(ApiError::not_found());
        }
        self.save_custom(&custom);
        Ok(())
    }

    /// The run this key started in the last day, running or ended. A key that started another
    /// deployment, or the same one on another machine, is refused.
    fn keyed(runs: &[Run], key: Option<&str>, id: &str, machine: &str) -> ApiResult<Option<Run>> {
        let Some(key) = key else { return Ok(None) };
        let fresh = now().saturating_sub(crate::results::KEY_HOLDS_MS as u64);
        match runs.iter().find(|r| r.idempotency_key.as_deref() == Some(key) && r.started > fresh) {
            Some(r) if r.deployment.id != id || r.target.id != machine => Err(conflict("That idempotency key already started something else.")),
            found => Ok(found.cloned()),
        }
    }

    /// The run a start's key already made, if it made one.
    pub fn replay(&self, id: &str, machine: &str, key: Option<&str>) -> ApiResult<Option<Run>> {
        Self::keyed(&lock(&self.runs), key, id, machine)
    }

    /// Starts a run of a deployment against a target the caller has already checked. With a
    /// `key` that already started it, that run comes back and nothing is started.
    pub fn start(&self, id: &str, target: Target, by: &str, key: Option<&str>) -> ApiResult<Run> {
        let d = self.find(id).ok_or_else(ApiError::not_found)?;
        if d.target != target.kind {
            return Err(ApiError::bad("That is not what this deployment runs against"));
        }
        let mut runs = lock(&self.runs);
        if let Some(run) = Self::keyed(&runs, key, id, &target.id)? {
            return Ok(run);
        }
        if !d.requires.is_empty() && !runs.iter().any(|r| r.deployment.id == d.requires && r.state == DONE && r.target.id == target.id) {
            let first = self.find(&d.requires).map(|r| r.name).unwrap_or_else(|| d.requires.clone());
            return Err(conflict(&format!("Finish “{first}” on this {} first.", if target.kind == "android" { "phone" } else { "machine" })));
        }
        let run = Run {
            id: crate::random_hex(6),
            steps: vec![StepRun { state: WAITING.into(), ..StepRun::default() }; d.steps.len()],
            deployment: d,
            target,
            state: ACTIVE.into(),
            by: by.to_string(),
            started: now(),
            ended: 0,
            idempotency_key: key.map(str::to_string),
        };
        runs.push(run.clone());
        prune(&mut runs);
        self.save_runs(&runs);
        Ok(run)
    }

    /// Runs, newest first; only one deployment's when `deployment` is given.
    pub fn runs(&self, deployment: &str) -> Vec<RunSummary> {
        lock(&self.runs).iter().rev().filter(|r| deployment.is_empty() || r.deployment.id == deployment).map(summary).collect()
    }

    pub fn run(&self, id: &str) -> Option<Run> {
        lock(&self.runs).iter().find(|r| r.id == id).cloned()
    }

    /// A person acts on the step a run is on: confirm, run, run-through, retry or skip.
    /// Returns the run, and the work to start in the background when there is some.
    pub fn act(&self, run_id: &str, step_id: &str, act: &str, answer: &str, reason: &str, by: &str) -> ApiResult<(Run, Option<Work>)> {
        let mut runs = lock(&self.runs);
        let run = runs.iter_mut().find(|r| r.id == run_id).ok_or_else(ApiError::not_found)?;
        if run.state != ACTIVE {
            return Err(conflict("This run has ended."));
        }
        let i = run.deployment.steps.iter().position(|s| s.id == step_id).ok_or_else(ApiError::not_found)?;
        if run.steps[i].state == RUNNING {
            return Err(conflict("That step is running. Wait for it to finish."));
        }
        if current(run) != Some(i) {
            return Err(conflict("Steps go in order, and the run is not on that one."));
        }
        let step = run.deployment.steps[i].clone();
        let state = run.steps[i].state.clone();
        let mut work = None;
        match act {
            "confirm" => {
                if step.kind != PERSON {
                    return Err(ApiError::bad("The box does this step: run it, do not confirm it."));
                }
                let answer = plain_text(answer, MAX_ANSWER, "The answer").map_err(|e| ApiError::bad(&e))?;
                let s = &mut run.steps[i];
                s.state = DONE.into();
                s.by = by.to_string();
                s.started = if s.started == 0 { now() } else { s.started };
                s.ended = now();
                s.answer = answer;
                finish_if_done(run);
            }
            "run" | "run-through" | "retry" => {
                if !automatic(&step) {
                    return Err(ApiError::bad("This step is for a person: confirm it with Done."));
                }
                let ready = if act == "retry" { state == FAILED || state == INTERRUPTED } else { state == WAITING };
                if !ready {
                    return Err(conflict(if act == "retry" { "Only a step that failed or was interrupted is tried again." } else { "This step has already been tried: retry it or skip it." }));
                }
                if act == "run-through" && careful(&step) {
                    return Err(conflict("This step is careful, so it never runs by itself. Start it on its own."));
                }
                mark_running(&mut run.steps[i], by);
                work = Some(Work { run: run_id.to_string(), step: i, chain: act == "run-through" });
            }
            "skip" => {
                let reason = plain_text(reason, MAX_REASON, "The reason").map_err(|e| ApiError::bad(&e))?;
                if reason.is_empty() {
                    return Err(ApiError::bad("Say why this step is skipped."));
                }
                let s = &mut run.steps[i];
                s.state = SKIPPED.into();
                s.by = by.to_string();
                s.ended = now();
                s.reason = reason;
                finish_if_done(run);
            }
            _ => return Err(ApiError::bad("unknown step action")),
        }
        let out = run.clone();
        self.save_runs(&runs);
        Ok((out, work))
    }

    /// Stops a run. A step already running finishes (it has its own time limit); nothing
    /// after it starts.
    pub fn stop(&self, run_id: &str) -> ApiResult<Run> {
        let mut runs = lock(&self.runs);
        let run = runs.iter_mut().find(|r| r.id == run_id).ok_or_else(ApiError::not_found)?;
        if run.state != ACTIVE {
            return Err(conflict("This run has already ended."));
        }
        run.state = STOPPED.into();
        run.ended = now();
        let out = run.clone();
        self.save_runs(&runs);
        Ok(out)
    }

    fn append(&self, run_id: &str, i: usize, line: &str) {
        let mut runs = lock(&self.runs);
        if let Some(step) = runs.iter_mut().find(|r| r.id == run_id).and_then(|r| r.steps.get_mut(i)) {
            let joined = if step.output.is_empty() { line.to_string() } else { format!("{}\n{line}", step.output) };
            step.output = bounded(joined);
        }
        self.save_runs(&runs);
    }

    fn is_stopped(&self, run_id: &str) -> bool {
        lock(&self.runs).iter().find(|r| r.id == run_id).is_none_or(|r| r.state != ACTIVE)
    }

    /// Carries out work handed back by `act`, on the calling thread: the step, and with
    /// `chain` every automatic step after it up to one that needs a person, is careful, or
    /// fails.
    pub fn work(&self, w: Work, exec: &Exec) {
        let _turn = lock(&self.turn);
        let mut i = w.step;
        loop {
            let picked = {
                let runs = lock(&self.runs);
                runs.iter().find(|r| r.id == w.run).filter(|r| r.steps.get(i).is_some_and(|s| s.state == RUNNING)).map(|r| (r.deployment.steps[i].clone(), r.target.clone()))
            };
            let Some((step, target)) = picked else { return };
            let say = |line: &str| self.append(&w.run, i, line);
            let stopped = || self.is_stopped(&w.run);
            let outcome = exec(&step, &target, &Ctx { dir: &self.dir, tools: &self.tools, say: &say, stopped: &stopped });
            let next = {
                let mut runs = lock(&self.runs);
                let Some(run) = runs.iter_mut().find(|r| r.id == w.run) else { return };
                let s = &mut run.steps[i];
                s.state = if outcome.ok { DONE.into() } else { FAILED.into() };
                s.ended = now();
                if !outcome.output.is_empty() {
                    s.output = bounded(if s.output.is_empty() { outcome.output } else { format!("{}\n{}", s.output, outcome.output) });
                }
                s.data = outcome.data;
                let by = s.by.clone();
                if run.state == ACTIVE {
                    finish_if_done(run);
                }
                let next = match current(run) {
                    Some(c) if outcome.ok && w.chain && run.state == ACTIVE && chainable(run, c) => {
                        mark_running(&mut run.steps[c], &by);
                        Some(c)
                    }
                    _ => None,
                };
                self.save_runs(&runs);
                next
            };
            match next {
                Some(n) => i = n,
                None => return,
            }
        }
    }
}

/// Keeps the newest runs; finished ones go first when there are too many.
fn prune(runs: &mut Vec<Run>) {
    while runs.len() > MAX_RUNS {
        match runs.iter().position(|r| r.state != ACTIVE) {
            Some(oldest) => runs.remove(oldest),
            None => runs.remove(0),
        };
    }
}

// ---------------------------------------------------------------------------------------
// Running programs: adb and fastboot
// ---------------------------------------------------------------------------------------

/// The programs machine steps use. CASTLE_ADB and CASTLE_FASTBOOT name them; by default
/// whatever `adb` and `fastboot` are on the box's PATH.
#[derive(Clone, Debug)]
pub struct Tools {
    pub adb: OsString,
    pub fastboot: OsString,
}

impl Tools {
    fn from_env() -> Self {
        Self {
            adb: std::env::var_os("CASTLE_ADB").unwrap_or_else(|| "adb".into()),
            fastboot: std::env::var_os("CASTLE_FASTBOOT").unwrap_or_else(|| "fastboot".into()),
        }
    }
}

#[derive(Debug)]
pub struct Ran {
    pub ok: bool,
    /// What it printed, then what it printed as errors.
    pub out: String,
}

fn read_capped(mut from: impl Read) -> Vec<u8> {
    let mut kept = Vec::new();
    let mut buf = [0u8; 8192];
    while let Ok(n) = from.read(&mut buf) {
        if n == 0 {
            break;
        }
        // Read on to the end so the program never waits on a full pipe; keep only the start.
        let room = MAX_READ.saturating_sub(kept.len());
        kept.extend_from_slice(&buf[..n.min(room)]);
    }
    kept
}

/// Runs a program with these arguments (never through a shell on the box), with a time limit.
pub fn run_tool(program: &OsStr, args: &[String], timeout: Duration) -> Result<Ran, String> {
    // As the Windows service, nothing reaches phones (service_paths.rs).
    if crate::service_paths::as_service() {
        return Err(crate::service_paths::NOT_HOSTED.into());
    }
    let name = Path::new(program).file_stem().map(|s| s.to_string_lossy().to_string()).unwrap_or_default();
    let mut cmd = crate::service_paths::command(program);
    #[cfg(windows)]
    {
        use std::os::windows::process::CommandExt;
        cmd.creation_flags(CREATE_NO_WINDOW);
    }
    cmd.args(args).stdin(Stdio::null()).stdout(Stdio::piped()).stderr(Stdio::piped());
    let mut child = cmd.spawn().map_err(|_| format!("The box could not start {name}. Is it installed there?"))?;
    let out = child.stdout.take().map(|o| std::thread::spawn(move || read_capped(o)));
    let err = child.stderr.take().map(|e| std::thread::spawn(move || read_capped(e)));
    let started = Instant::now();
    let status = loop {
        match child.try_wait() {
            Ok(Some(status)) => break status,
            Ok(None) if started.elapsed() < timeout => std::thread::sleep(POLL),
            _ => {
                let _ = child.kill();
                let _ = child.wait();
                return Err(format!("{name} took longer than {} seconds and was stopped.", timeout.as_secs()));
            }
        }
    };
    let text = |h: Option<std::thread::JoinHandle<Vec<u8>>>| h.and_then(|h| h.join().ok()).map(|b| String::from_utf8_lossy(&b).replace('\r', "")).unwrap_or_default();
    let (stdout, stderr) = (text(out), text(err));
    let out = match (stdout.trim().is_empty(), stderr.trim().is_empty()) {
        (_, true) => stdout,
        (true, false) => stderr,
        (false, false) => format!("{}\n{}", stdout.trim_end(), stderr),
    };
    Ok(Ran { ok: status.success(), out })
}

fn strings(parts: &[&str]) -> Vec<String> {
    parts.iter().map(|s| s.to_string()).collect()
}

/// `adb -s <serial> <rest>`.
fn on_phone(serial: &str, rest: &[&str]) -> Vec<String> {
    let mut args = strings(&["-s", serial]);
    args.extend(strings(rest));
    args
}

pub fn list_args(serial: &str, which: &str) -> Vec<String> {
    match which {
        "third-party" => on_phone(serial, &["shell", "pm", "list", "packages", "-3", "--user", "0"]),
        "disabled" => on_phone(serial, &["shell", "pm", "list", "packages", "-d", "--user", "0"]),
        _ => on_phone(serial, &["shell", "pm", "list", "packages", "--user", "0"]),
    }
}

pub fn uninstall_args(serial: &str, package: &str, user_only: bool) -> Vec<String> {
    if user_only { on_phone(serial, &["shell", "pm", "uninstall", "--user", "0", package]) } else { on_phone(serial, &["shell", "pm", "uninstall", package]) }
}

pub fn restore_args(serial: &str, package: &str) -> Vec<String> {
    on_phone(serial, &["shell", "cmd", "package", "install-existing", "--user", "0", package])
}

pub fn disable_args(serial: &str, package: &str) -> Vec<String> {
    on_phone(serial, &["shell", "pm", "disable-user", "--user", "0", package])
}

pub fn getprop_args(serial: &str) -> Vec<String> {
    on_phone(serial, &["shell", "getprop"])
}

pub fn setting_args(serial: &str, name: &str) -> Option<Vec<String>> {
    let (_, _, ns, key) = SETTINGS.iter().find(|s| s.0 == name)?;
    Some(on_phone(serial, &["shell", "settings", "get", ns, key]))
}

pub fn reboot_args(serial: &str, to: &str) -> Vec<String> {
    match to {
        "bootloader" | "recovery" => on_phone(serial, &["reboot", to]),
        _ => on_phone(serial, &["reboot"]),
    }
}

pub fn install_args(serial: &str, apk: &Path) -> Vec<String> {
    let mut args = on_phone(serial, &["install", "-r"]);
    args.push(apk.to_string_lossy().to_string());
    args
}

/// For fastboot, which takes `-s` the same way.
pub fn unlock_data_args(serial: &str) -> Vec<String> {
    on_phone(serial, &["oem", "get_unlock_data"])
}

/// `adb devices -l` as (serial, state, model).
pub fn parse_devices(text: &str) -> Vec<(String, String, String)> {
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

/// `fastboot devices` as (serial, what fastboot says of it: "fastboot", or "no permissions...").
pub fn parse_fastboot(text: &str) -> Vec<(String, String)> {
    text.lines().filter_map(|line| line.split_once(char::is_whitespace)).map(|(s, rest)| (s.trim().to_string(), rest.trim().to_string())).filter(|(s, _)| !s.is_empty()).collect()
}

/// `pm list packages` as names.
pub fn parse_packages(text: &str) -> Vec<String> {
    let mut names: Vec<String> = text.lines().filter_map(|l| l.trim().strip_prefix("package:")).map(str::to_string).collect();
    names.sort();
    names
}

/// `getprop` as a map: lines of `[key]: [value]`.
pub fn parse_props(text: &str) -> HashMap<String, String> {
    text.lines()
        .filter_map(|line| {
            let (key, value) = line.trim().split_once("]: [")?;
            Some((key.strip_prefix('[')?.to_string(), value.strip_suffix(']')?.to_string()))
        })
        .collect()
}

/// Whether the bootloader is locked, from what the phone says: Some(true) locked.
pub fn bootloader_locked(props: &HashMap<String, String>) -> Option<bool> {
    let get = |k: &str| props.get(k).map(String::as_str).filter(|v| !v.is_empty());
    match get("ro.boot.flash.locked") {
        Some("1") => return Some(true),
        Some("0") => return Some(false),
        _ => {}
    }
    match get("ro.boot.vbmeta.device_state") {
        Some("locked") => return Some(true),
        Some("unlocked") => return Some(false),
        _ => {}
    }
    match get("ro.boot.verifiedbootstate") {
        Some("green") => Some(true),
        Some("orange" | "yellow") => Some(false),
        _ => None,
    }
}

/// Motorola's unlock data, out of what `fastboot oem get_unlock_data` printed: the lines
/// after "Unlock data:", without their "(bootloader) " prefix, joined into one.
pub fn parse_unlock_data(text: &str) -> Option<String> {
    let mut lines = text.lines().map(str::trim).skip_while(|l| !l.contains("Unlock data:"));
    lines.next()?;
    let joined: String = lines.map_while(|l| l.strip_prefix("(bootloader)")).map(str::trim).collect();
    (!joined.is_empty()).then_some(joined)
}

// ---------------------------------------------------------------------------------------
// Carrying out a machine step
// ---------------------------------------------------------------------------------------

fn text_param<'a>(step: &'a Step, name: &str) -> &'a str {
    step.params.get(name).and_then(Value::as_str).unwrap_or("")
}

fn package_param(step: &Step) -> Vec<String> {
    step.params.get("packages").and_then(Value::as_array).map(|l| l.iter().filter_map(Value::as_str).map(str::to_string).collect()).unwrap_or_default()
}

fn adb(ctx: &Ctx, args: &[String], timeout: Duration) -> Result<Ran, String> {
    run_tool(&ctx.tools.adb, args, timeout)
}

fn phone_state(ctx: &Ctx, serial: &str) -> Result<Option<(String, String)>, String> {
    let ran = adb(ctx, &strings(&["devices", "-l"]), SHELL_TIMEOUT).map_err(|_| "The box has no adb, or its adb server is not running.".to_string())?;
    Ok(parse_devices(&ran.out).into_iter().find(|d| d.0 == serial).map(|d| (d.1, d.2)))
}

fn fastboot_devices(ctx: &Ctx) -> Result<Vec<(String, String)>, String> {
    run_tool(&ctx.tools.fastboot, &strings(&["devices"]), FASTBOOT_TIMEOUT).map(|r| parse_fastboot(&r.out))
}

fn installed(ctx: &Ctx, serial: &str) -> Result<HashSet<String>, String> {
    let ran = adb(ctx, &list_args(serial, "all"), SHELL_TIMEOUT)?;
    if !ran.ok {
        return Err(format!("The phone would not list its apps: {}", first_line(&ran.out)));
    }
    Ok(parse_packages(&ran.out).into_iter().collect())
}

fn first_line(text: &str) -> String {
    text.lines().map(str::trim).find(|l| !l.is_empty()).unwrap_or("no answer").chars().take(200).collect()
}

/// Carries out one machine step. The step was checked when its deployment was saved.
pub fn execute(step: &Step, target: &Target, ctx: &Ctx) -> Outcome {
    let serial = target.id.as_str();
    if catalog_entry(&step.action).is_some_and(|a| a.target == "android") && !valid_serial(serial) {
        return Outcome::fail("This run has no phone to work on.");
    }
    let result = match step.action.as_str() {
        "android.seen" => seen(ctx, serial),
        "android.info" => info(ctx, serial),
        "android.bootloader" => bootloader(ctx, serial, text_param(step, "expect")),
        "android.packages" => packages(ctx, serial, text_param(step, "which")),
        "android.installed" => are_installed(ctx, serial, &package_param(step), text_param(step, "need")),
        "android.uninstall" => each_package(ctx, serial, &package_param(step), Removal::Uninstall(step.params.get("forUserOnly").and_then(Value::as_bool).unwrap_or(true))),
        "android.restore" => each_package(ctx, serial, &package_param(step), Removal::Restore),
        "android.disable" => each_package(ctx, serial, &package_param(step), Removal::Disable),
        "android.install" => install(ctx, serial, text_param(step, "what")),
        "android.reboot" => reboot(ctx, serial, text_param(step, "to")),
        "android.setting" => setting(ctx, serial, text_param(step, "name"), text_param(step, "expect")),
        "android.unlock-data" => unlock_data(ctx, serial),
        "box.report" => box_report(text_param(step, "id")),
        "wait" => wait(ctx, step.params.get("seconds").and_then(Value::as_i64).unwrap_or(1)),
        _ => Err("The box does not know how to do this.".to_string()),
    };
    result.unwrap_or_else(Outcome::fail)
}

fn seen(ctx: &Ctx, serial: &str) -> Result<Outcome, String> {
    Ok(match phone_state(ctx, serial)? {
        Some((state, model)) if state == "device" => Outcome::pass("The phone answers and has allowed this box.", json!({ "state": "ready", "model": model })),
        Some((state, _)) if state == "unauthorized" => Outcome::fail("The phone is plugged in but has not allowed this box yet. Unlock it, then tap Allow (and tick Always allow from this computer)."),
        Some((state, _)) => Outcome::fail(format!("The phone is plugged in but not ready (adb says {state}). Unplug it and plug it back in.")),
        None => Outcome::fail("The box does not see the phone. Check the cable, and that USB debugging is on."),
    })
}

fn props(ctx: &Ctx, serial: &str) -> Result<HashMap<String, String>, String> {
    let ran = adb(ctx, &getprop_args(serial), SHELL_TIMEOUT)?;
    if !ran.ok {
        return Err(format!("The phone did not answer: {}", first_line(&ran.out)));
    }
    Ok(parse_props(&ran.out))
}

fn yes_no(value: Option<&String>) -> Value {
    match value.map(String::as_str) {
        Some("1") => Value::Bool(true),
        Some("0") => Value::Bool(false),
        _ => Value::Null,
    }
}

fn info(ctx: &Ctx, serial: &str) -> Result<Outcome, String> {
    let p = props(ctx, serial)?;
    let get = |keys: &[&str]| keys.iter().find_map(|k| p.get(*k).filter(|v| !v.is_empty())).cloned().unwrap_or_default();
    let locked = bootloader_locked(&p);
    let data = json!({
        "maker": get(&["ro.product.manufacturer", "ro.product.vendor.manufacturer"]),
        "model": get(&["ro.product.model", "ro.product.vendor.model"]),
        "device": get(&["ro.product.device", "ro.product.vendor.device"]),
        "android": get(&["ro.build.version.release"]),
        "sdk": get(&["ro.build.version.sdk"]),
        "build": get(&["ro.build.display.id"]),
        "securityPatch": get(&["ro.build.version.security_patch"]),
        "carrier": get(&["ro.carrier", "ro.boot.carrier", "gsm.sim.operator.alpha", "gsm.operator.alpha"]),
        "chip": get(&["ro.board.platform", "ro.hardware", "ro.boot.hardware"]),
        "abi": get(&["ro.product.cpu.abi"]),
        "bootloader": match locked { Some(true) => "locked", Some(false) => "unlocked", None => "unknown" },
        "unlockSupported": yes_no(p.get("ro.oem_unlock_supported")),
        "oemUnlockingOn": yes_no(p.get("sys.oem_unlock_allowed")),
        "treble": p.get("ro.treble.enabled").map(|v| v == "true"),
    });
    let word = |v: &Value, yes: &str, no: &str| match v.as_bool() {
        Some(true) => yes.to_string(),
        Some(false) => no.to_string(),
        None => "not said".to_string(),
    };
    let lines = [
        format!("Phone: {} {}", data["maker"].as_str().unwrap_or(""), data["model"].as_str().unwrap_or("")),
        format!("Android {} (SDK {}), build {}", data["android"].as_str().unwrap_or(""), data["sdk"].as_str().unwrap_or(""), data["build"].as_str().unwrap_or("")),
        format!("Carrier: {}", data["carrier"].as_str().filter(|c| !c.is_empty()).unwrap_or("not said")),
        format!("Chip: {}, {}", data["chip"].as_str().unwrap_or(""), data["abi"].as_str().unwrap_or("")),
        format!("Bootloader: {}", data["bootloader"].as_str().unwrap_or("")),
        format!("Unlocking supported: {}", word(&data["unlockSupported"], "yes", "no")),
        format!("OEM unlocking switch: {}", word(&data["oemUnlockingOn"], "on", "off")),
        format!("Generic system images (Treble): {}", word(&data["treble"], "supported", "not supported")),
    ];
    Ok(Outcome::pass(lines.join("\n"), data))
}

fn bootloader(ctx: &Ctx, serial: &str, expect: &str) -> Result<Outcome, String> {
    let locked = bootloader_locked(&props(ctx, serial)?);
    let now = match locked {
        Some(true) => "locked",
        Some(false) => "unlocked",
        None => return Ok(Outcome::fail("The phone does not say whether its bootloader is locked.")),
    };
    let text = format!("The bootloader is {now}.");
    Ok(if now == expect { Outcome::pass(text, json!({ "bootloader": now })) } else { Outcome { ok: false, output: format!("{text} This step needs it {expect}."), data: json!({ "bootloader": now }) } })
}

fn packages(ctx: &Ctx, serial: &str, which: &str) -> Result<Outcome, String> {
    let ran = adb(ctx, &list_args(serial, which), SHELL_TIMEOUT)?;
    if !ran.ok {
        return Err(format!("The phone would not list its apps: {}", first_line(&ran.out)));
    }
    let mut list = parse_packages(&ran.out);
    let total = list.len();
    list.truncate(MAX_LISTED);
    let what = match which {
        "third-party" => "installed by a person",
        "disabled" => "turned off",
        _ => "in all",
    };
    Ok(Outcome::pass(format!("{total} packages {what}.\n{}", list.join("\n")), json!({ "which": which, "total": total, "packages": list })))
}

fn are_installed(ctx: &Ctx, serial: &str, wanted: &[String], need: &str) -> Result<Outcome, String> {
    let have = installed(ctx, serial)?;
    let present: Vec<&String> = wanted.iter().filter(|p| have.contains(*p)).collect();
    let lines: Vec<String> = wanted.iter().map(|p| format!("{p}: {}", if have.contains(p) { "installed" } else { "not installed" })).collect();
    let ok = if need == "all" { present.len() == wanted.len() } else { !present.is_empty() };
    Ok(Outcome { ok, output: lines.join("\n"), data: json!({ "installed": present }) })
}

#[derive(Clone, Copy)]
enum Removal {
    Uninstall(bool),
    Restore,
    Disable,
}

/// Removes, brings back or turns off packages one at a time, saying how each went.
fn each_package(ctx: &Ctx, serial: &str, list: &[String], how: Removal) -> Result<Outcome, String> {
    let have = installed(ctx, serial)?;
    let (mut changed, mut skipped, mut failed) = (Vec::new(), Vec::new(), Vec::new());
    for package in list {
        if (ctx.stopped)() {
            (ctx.say)("The run was stopped, so the rest were left alone.");
            break;
        }
        let present = have.contains(package);
        let (args, done_word, ok_when): (Vec<String>, &str, fn(&str) -> bool) = match how {
            Removal::Uninstall(user_only) => (uninstall_args(serial, package, user_only), "removed", |out| out.contains("Success")),
            Removal::Restore => (restore_args(serial, package), "brought back", |out| out.contains("installed for user")),
            Removal::Disable => (disable_args(serial, package), "turned off", |out| out.contains("disabled-user")),
        };
        let skip_word = match how {
            Removal::Restore if present => Some("already there"),
            Removal::Restore => None,
            _ if !present => Some("not on this phone, skipped"),
            _ => None,
        };
        if let Some(word) = skip_word {
            (ctx.say)(&format!("{package}: {word}"));
            skipped.push(package.clone());
            continue;
        }
        match adb(ctx, &args, SHELL_TIMEOUT) {
            Ok(ran) if ok_when(&ran.out) => {
                (ctx.say)(&format!("{package}: {done_word}"));
                changed.push(package.clone());
            }
            Ok(ran) => {
                (ctx.say)(&format!("{package}: failed ({})", first_line(&ran.out)));
                failed.push(package.clone());
            }
            Err(e) => {
                (ctx.say)(&format!("{package}: failed ({e})"));
                failed.push(package.clone());
            }
        }
    }
    let summary = format!("{} {}, {} skipped, {} failed.", changed.len(), match how {
        Removal::Uninstall(_) => "removed",
        Removal::Restore => "brought back",
        Removal::Disable => "turned off",
    }, skipped.len(), failed.len());
    let data = json!({ "changed": changed, "skipped": skipped, "failed": failed });
    Ok(Outcome { ok: failed.is_empty() && !(ctx.stopped)(), output: summary, data })
}

/// Downloads one of the INSTALLABLE apps into `dir`, and returns the file, its size and SHA-256.
fn download(url: &str, dir: &Path) -> Result<(PathBuf, u64, String), String> {
    use sha2::Digest;
    let client = reqwest::blocking::Client::builder().timeout(DOWNLOAD_TIMEOUT).https_only(true).build().map_err(|_| "The box could not prepare a download.".to_string())?;
    let res = client.get(url).send().map_err(|_| "The box could not reach the download. Is it online?".to_string())?;
    if !res.status().is_success() {
        return Err(format!("The download answered {}.", res.status().as_u16()));
    }
    std::fs::create_dir_all(dir).map_err(|_| "storage error".to_string())?;
    let file = dir.join(format!("download-{}.apk", crate::random_hex(4)));
    let mut body = res.take(MAX_DOWNLOAD + 1);
    let mut bytes = Vec::new();
    body.read_to_end(&mut bytes).map_err(|_| "The download broke off.".to_string())?;
    if bytes.len() as u64 > MAX_DOWNLOAD {
        return Err("The download was far bigger than it should be, so it was not kept.".into());
    }
    let hash: String = sha2::Sha256::digest(&bytes).iter().map(|b| format!("{b:02x}")).collect();
    std::fs::write(&file, &bytes).map_err(|_| "storage error".to_string())?;
    Ok((file, bytes.len() as u64, hash))
}

/// APK Signature Scheme v3 and v2: the blocks in an APK's signing block that name who signed it.
const APK_V3: u32 = 0xf053_68c0;
const APK_V2: u32 = 0x7109_871a;

/// The SHA-256 of each signer's certificate in an APK, from its signing block (scheme v3 when
/// it has one, as Android reads it, else v2), in hex. Only reads: whether the signature is good
/// is for the phone to check when it installs. An APK signed only the old way (v1, inside the
/// zip) has no block and is refused.
fn signing_certs(apk: &[u8]) -> Result<Vec<String>, String> {
    use sha2::Digest;
    const BAD: &str = "It is not a signed Android app.";
    let u32_at = |b: &[u8], at: usize| b.get(at..at.checked_add(4)?).map(|x| u32::from_le_bytes(x.try_into().unwrap()));
    let u64_at = |b: &[u8], at: usize| b.get(at..at.checked_add(8)?).map(|x| u64::from_le_bytes(x.try_into().unwrap()));
    // A part that starts with its own length (four bytes), and what follows it.
    fn part(b: &[u8]) -> Option<(&[u8], &[u8])> {
        let n = u32::from_le_bytes(b.get(..4)?.try_into().ok()?) as usize;
        let body = b.get(4..4usize.checked_add(n)?)?;
        Some((body, &b[4 + n..]))
    }
    // The end of the zip's central directory: the last one, within the 64 KiB a comment may take.
    let from = apk.len().saturating_sub(22 + 0xffff);
    let end = (from..apk.len().saturating_sub(21)).rev().find(|&i| apk[i..].starts_with(b"PK\x05\x06")).ok_or(BAD)?;
    let cd = u32_at(apk, end + 16).ok_or(BAD)? as usize;
    if cd < 24 || cd > end || &apk[cd - 16..cd] != b"APK Sig Block 42" {
        return Err("It has no signing block (APK signature v2 or v3).".into());
    }
    let size = u64_at(apk, cd - 24).ok_or(BAD)? as usize;
    let start = cd.checked_sub(size).and_then(|x| x.checked_sub(8)).ok_or(BAD)?;
    if u64_at(apk, start) != Some(size as u64) {
        return Err(BAD.into());
    }
    let mut blocks: HashMap<u32, &[u8]> = HashMap::new();
    let mut at = start + 8;
    while at < cd - 24 {
        let len = u64_at(apk, at).ok_or(BAD)? as usize;
        let id = u32_at(apk, at + 8).ok_or(BAD)?;
        let value = apk.get(at + 12..at.checked_add(8).and_then(|x| x.checked_add(len)).ok_or(BAD)?).filter(|_| len >= 4).ok_or(BAD)?;
        blocks.entry(id).or_insert(value);
        at += 8 + len;
    }
    let block = blocks.get(&APK_V3).or_else(|| blocks.get(&APK_V2)).ok_or("It has no signing block (APK signature v2 or v3).")?;
    let (mut signers, _) = part(block).ok_or(BAD)?;
    let mut out = Vec::new();
    while !signers.is_empty() {
        let (signer, rest) = part(signers).ok_or(BAD)?;
        signers = rest;
        // signer: signed data first; in it the digests, then the certificates, the first of
        // which is the signer's own.
        let (signed, _) = part(signer).ok_or(BAD)?;
        let (_, after_digests) = part(signed).ok_or(BAD)?;
        let (certs, _) = part(after_digests).ok_or(BAD)?;
        let (cert, _) = part(certs).ok_or(BAD)?;
        out.push(sha2::Sha256::digest(cert).iter().map(|b| format!("{b:02x}")).collect());
    }
    if out.is_empty() {
        return Err(BAD.into());
    }
    Ok(out)
}

/// Whether an APK is signed by the certificate `want` and nobody else.
fn signed_by(apk: &[u8], want: &str) -> Result<(), String> {
    let certs = signing_certs(apk)?;
    if certs.iter().all(|c| c == want) {
        Ok(())
    } else {
        Err(format!("It is not signed by the expected certificate (it has {}), so it was not installed.", certs.join(", ")))
    }
}

fn install(ctx: &Ctx, serial: &str, what: &str) -> Result<Outcome, String> {
    let (_, label, url, cert) = INSTALLABLE.iter().find(|i| i.0 == what).ok_or("The box does not know that app.")?;
    (ctx.say)(&format!("Downloading {label} from {url}"));
    let (file, size, hash) = download(url, &ctx.dir.join("downloads"))?;
    (ctx.say)(&format!("Downloaded {:.1} MB, SHA-256 {hash}", size as f64 / 1_048_576.0));
    let checked = std::fs::read(&file).map_err(|_| "storage error".to_string()).and_then(|apk| signed_by(&apk, cert));
    if let Err(why) = checked {
        let _ = std::fs::remove_file(&file);
        return Ok(Outcome { ok: false, output: format!("{label}: {why}"), data: json!({ "what": what, "url": url, "bytes": size, "sha256": hash }) });
    }
    (ctx.say)(&format!("Signed by {label}'s certificate {cert}"));
    let ran = adb(ctx, &install_args(serial, &file), INSTALL_TIMEOUT);
    let _ = std::fs::remove_file(&file);
    let ran = ran?;
    let data = json!({ "what": what, "url": url, "bytes": size, "sha256": hash, "certificate": cert });
    Ok(if ran.out.contains("Success") {
        Outcome::pass(format!("{label} is installed."), data)
    } else {
        Outcome { ok: false, output: format!("The phone would not install it: {}", first_line(&ran.out)), data }
    })
}

fn reboot(ctx: &Ctx, serial: &str, to: &str) -> Result<Outcome, String> {
    let words = match to {
        "bootloader" => "its bootloader",
        "recovery" => "recovery",
        _ => "Android",
    };
    // A phone already in its bootloader is not seen by adb: fastboot restarts it.
    let in_adb = phone_state(ctx, serial).ok().flatten().is_some();
    if !in_adb && to == "system" {
        let in_fastboot = fastboot_devices(ctx).unwrap_or_default().iter().any(|d| d.0 == serial);
        if in_fastboot {
            let ran = run_tool(&ctx.tools.fastboot, &on_phone(serial, &["reboot"]), FASTBOOT_TIMEOUT)?;
            return Ok(if ran.ok { Outcome::pass("Asked the phone, in its bootloader, to start Android.", Value::Null) } else { Outcome::fail(format!("fastboot could not restart it: {}", first_line(&ran.out))) });
        }
        return Ok(Outcome::fail("The box does not see the phone, in Android or in its bootloader."));
    }
    let ran = adb(ctx, &reboot_args(serial, to), REBOOT_TIMEOUT)?;
    if !ran.ok {
        return Ok(Outcome::fail(format!("The phone would not restart: {}", first_line(&ran.out))));
    }
    (ctx.say)(&format!("Asked the phone to restart into {words}."));
    if to != "bootloader" {
        return Ok(Outcome::pass("", Value::Null));
    }
    // Look for it in fastboot for a while, so the next step can say what is going on.
    let started = Instant::now();
    while started.elapsed() < BOOTLOADER_LOOK && !(ctx.stopped)() {
        std::thread::sleep(LOOK_EVERY);
        let found = fastboot_devices(ctx).unwrap_or_default();
        if found.iter().any(|d| d.1.contains("no permissions")) {
            return Ok(Outcome::pass("The phone is in its bootloader, but this box's account may not use it over USB there. See the next step.", json!({ "fastboot": "no permissions" })));
        }
        if found.iter().any(|d| d.0 == serial) {
            return Ok(Outcome::pass("The phone is in its bootloader.", json!({ "fastboot": "seen" })));
        }
    }
    Ok(Outcome::pass("The box has not seen it in its bootloader yet. Look at the phone's screen.", json!({ "fastboot": "not seen" })))
}

fn setting(ctx: &Ctx, serial: &str, name: &str, expect: &str) -> Result<Outcome, String> {
    let args = setting_args(serial, name).ok_or("unknown setting")?;
    let label = SETTINGS.iter().find(|s| s.0 == name).map(|s| s.1).unwrap_or(name);
    let ran = adb(ctx, &args, SHELL_TIMEOUT)?;
    let value = ran.out.trim();
    let on = match value.parse::<i64>() {
        Ok(n) => n > 0,
        Err(_) => return Ok(Outcome::fail(format!("The phone does not say whether {label} is on."))),
    };
    let now = if on { "on" } else { "off" };
    let text = format!("{label} is {now}.");
    Ok(if now == expect { Outcome::pass(text, json!({ "value": now })) } else { Outcome { ok: false, output: format!("{text} It should be {expect}."), data: json!({ "value": now }) } })
}

fn unlock_data(ctx: &Ctx, serial: &str) -> Result<Outcome, String> {
    let found = fastboot_devices(ctx).map_err(|e| format!("{e} The box needs fastboot to read the unlock data."))?;
    if found.iter().any(|d| d.1.contains("no permissions")) {
        return Ok(Outcome::fail(
            "The phone is in its bootloader, but this box's account is not allowed to use it over USB there. On the box, the phone needs a udev rule for its bootloader mode (Android's own udev rules cover it). Castle does not change that itself.",
        ));
    }
    let serial = if found.iter().any(|d| d.0 == serial) {
        serial.to_string()
    } else if let [(only, _)] = found.as_slice() {
        (ctx.say)("The phone has a different name in its bootloader; it is the only one there, so it is used.");
        only.clone()
    } else if found.is_empty() {
        return Ok(Outcome::fail("fastboot does not see the phone. Restart it into its bootloader first."));
    } else {
        return Ok(Outcome::fail("fastboot sees more than one phone, and none by this phone's name. Leave only this one plugged in."));
    };
    let ran = run_tool(&ctx.tools.fastboot, &unlock_data_args(&serial), FASTBOOT_TIMEOUT)?;
    Ok(match parse_unlock_data(&ran.out) {
        Some(data) => Outcome::pass(format!("Unlock data, as one line for Motorola's page:\n{data}"), json!({ "unlockData": data })),
        None => Outcome::fail(format!("The phone gave no unlock data. It said: {}", first_line(&ran.out))),
    })
}

fn box_report(id: &str) -> Result<Outcome, String> {
    let report = crate::inventory::run(id)?;
    let mut value = serde_json::to_value(report).map_err(|_| "the report could not be read".to_string())?;
    let total = value["rows"].as_array().map_or(0, Vec::len);
    if let Some(rows) = value["rows"].as_array_mut() {
        rows.truncate(MAX_REPORT_ROWS);
    }
    Ok(Outcome::pass(format!("{total} rows{}.", if total > MAX_REPORT_ROWS { format!(", the first {MAX_REPORT_ROWS} kept") } else { String::new() }), value))
}

fn wait(ctx: &Ctx, seconds: i64) -> Result<Outcome, String> {
    let until = Instant::now() + Duration::from_secs(seconds.clamp(1, MAX_WAIT_SECONDS) as u64);
    while Instant::now() < until {
        if (ctx.stopped)() {
            return Ok(Outcome::fail("Stopped."));
        }
        std::thread::sleep(Duration::from_millis(250));
    }
    Ok(Outcome::pass(format!("Waited {seconds} seconds."), Value::Null))
}

// ---------------------------------------------------------------------------------------
// Routes (admins only: none of them is on main.rs's MEMBER_CALLS)
// ---------------------------------------------------------------------------------------

pub type Shared = Arc<Deployments>;

async fn blocking<T: Send + 'static>(f: impl FnOnce() -> ApiResult<T> + Send + 'static) -> ApiResult<T> {
    tokio::task::spawn_blocking(f).await.map_err(|_| ApiError(StatusCode::INTERNAL_SERVER_ERROR, "storage error".into()))?
}

#[derive(Deserialize)]
pub struct IdQuery {
    id: String,
}

#[derive(Deserialize)]
pub struct RunsQuery {
    #[serde(default)]
    deployment: String,
}

#[derive(Deserialize)]
pub struct StartBody {
    deployment: String,
    #[serde(default)]
    phone: String,
    /// The same as the Idempotency-Key header, for a caller that cannot set one.
    #[serde(default, rename = "idempotencyKey")]
    idempotency_key: Option<String>,
}

#[derive(Deserialize)]
pub struct StepBody {
    run: String,
    step: String,
    act: String,
    #[serde(default)]
    answer: String,
    #[serde(default)]
    reason: String,
}

#[derive(Deserialize)]
pub struct RunBody {
    run: String,
}

/// GET /deployments
pub async fn list(State(d): State<Shared>) -> Json<Vec<Deployment>> {
    Json(d.all())
}

/// GET /deployments/item?id=
pub async fn item(State(d): State<Shared>, Query(q): Query<IdQuery>) -> ApiResult<Json<Deployment>> {
    d.find(&q.id).map(Json).ok_or_else(ApiError::not_found)
}

/// GET /deployments/catalog: what the editor offers.
pub async fn catalog() -> Json<CatalogView> {
    let reports = serde_json::to_value(crate::inventory::list()).map(|v| v["reports"].clone()).unwrap_or(Value::Null);
    Json(CatalogView { actions: &CATALOG, reports })
}

/// POST /deployments/save
pub async fn save(State(d): State<Shared>, Json(body): Json<Deployment>) -> ApiResult<Json<Deployment>> {
    blocking(move || d.save(body)).await.map(Json)
}

/// POST /deployments/delete
pub async fn delete(State(d): State<Shared>, Json(body): Json<IdQuery>) -> ApiResult<Json<Value>> {
    blocking(move || d.delete(&body.id)).await.map(|_| Json(json!({ "ok": true })))
}

fn started(run: &Run, replayed: bool) -> Value {
    let mut answer = serde_json::to_value(run).unwrap_or_default();
    answer["runId"] = json!(run.id);
    answer["replayed"] = json!(replayed);
    answer
}

/// POST /deployments/start: for a phone, it has to be plugged into the box now.
/// The answer is the run, with `runId`, and `replayed` when its key had already started it.
pub async fn start(State(d): State<Shared>, Extension(who): Extension<Who>, headers: HeaderMap, Json(body): Json<StartBody>) -> ApiResult<Json<Value>> {
    let key = crate::start_key(&headers, body.idempotency_key.as_deref())?;
    blocking(move || {
        // Looked up before the phone is: by now it may be unplugged, and the run is the same.
        let machine = if d.find(&body.deployment).is_some_and(|dep| dep.target == "android") { body.phone.as_str() } else { "" };
        if let Some(run) = d.replay(&body.deployment, machine, key.as_deref())? {
            return Ok(started(&run, true));
        }
        let dep = d.find(&body.deployment).ok_or_else(ApiError::not_found)?;
        let target = match dep.target.as_str() {
            "android" => {
                if !valid_serial(&body.phone) {
                    return Err(ApiError::bad("Choose the phone to run it on"));
                }
                let adb = run_tool(&d.tools.adb, &strings(&["devices", "-l"]), SHELL_TIMEOUT).map_err(|_| conflict("The box has no adb, or its adb server is not running."))?;
                let listed = parse_devices(&adb.out).into_iter().find(|p| p.0 == body.phone);
                let in_fastboot = || run_tool(&d.tools.fastboot, &strings(&["devices"]), FASTBOOT_TIMEOUT).is_ok_and(|r| parse_fastboot(&r.out).iter().any(|p| p.0 == body.phone));
                let name = match listed {
                    Some((_, _, model)) => model,
                    None if in_fastboot() => "Phone in its bootloader".into(),
                    None => return Err(conflict("That phone is not plugged into the box.")),
                };
                Target { kind: "android".into(), id: body.phone.clone(), name: if name.is_empty() { "Android phone".into() } else { name } }
            }
            "box" => Target { kind: "box".into(), id: String::new(), name: "This box".into() },
            "pc" => Target { kind: "pc".into(), id: String::new(), name: "A PC".into() },
            _ => Target::default(),
        };
        d.start(&dep.id, target, &who.person, key.as_deref()).map(|run| started(&run, false))
    })
    .await
    .map(Json)
}

/// GET /deployments/runs?deployment=
pub async fn runs(State(d): State<Shared>, Query(q): Query<RunsQuery>) -> Json<Vec<RunSummary>> {
    Json(d.runs(&q.deployment))
}

/// GET /deployments/run?id=
pub async fn run(State(d): State<Shared>, Query(q): Query<IdQuery>) -> ApiResult<Json<Run>> {
    d.run(&q.id).map(Json).ok_or_else(ApiError::not_found)
}

/// POST /deployments/step: confirm, run, run-through, retry or skip the step a run is on.
pub async fn step(State(d): State<Shared>, Extension(who): Extension<Who>, Json(b): Json<StepBody>) -> ApiResult<Json<Run>> {
    let worker = d.clone();
    let (run, work) = blocking(move || d.act(&b.run, &b.step, &b.act, &b.answer, &b.reason, &who.person)).await?;
    if let Some(w) = work {
        std::thread::spawn(move || worker.work(w, &execute));
    }
    Ok(Json(run))
}

/// POST /deployments/stop
pub async fn stop(State(d): State<Shared>, Json(b): Json<RunBody>) -> ApiResult<Json<Run>> {
    blocking(move || d.stop(&b.run)).await.map(Json)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn scratch() -> PathBuf {
        let dir = std::env::temp_dir().join(format!("castled-deployments-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        dir
    }

    fn person(id: &str) -> Step {
        Step { id: id.into(), kind: PERSON.into(), title: format!("Do {id}"), ..Step::default() }
    }

    fn action(id: &str, what: &str, params: Value) -> Step {
        Step { id: id.into(), kind: ACTION.into(), title: format!("Run {id}"), action: what.into(), params: params.as_object().cloned().unwrap_or_default(), ..Step::default() }
    }

    fn android(steps: Vec<Step>) -> Deployment {
        Deployment { name: "Test".into(), target: "android".into(), steps, ..Deployment::default() }
    }

    fn phone() -> Target {
        Target { kind: "android".into(), id: "FAKE123".into(), name: "test phone".into() }
    }

    // ---- an APK's signer ----

    /// A pretend APK: some zip bytes, a signing block holding `blocks`, a central directory and
    /// its end record.
    fn apk_with(blocks: &[(u32, Vec<u8>)]) -> Vec<u8> {
        let mut apk = b"PK\x03\x04 pretend entries ".to_vec();
        let mut pairs = Vec::new();
        for (id, value) in blocks {
            pairs.extend_from_slice(&((value.len() + 4) as u64).to_le_bytes());
            pairs.extend_from_slice(&id.to_le_bytes());
            pairs.extend_from_slice(value);
        }
        let size = (pairs.len() + 8 + 16) as u64;
        apk.extend_from_slice(&size.to_le_bytes());
        apk.extend_from_slice(&pairs);
        apk.extend_from_slice(&size.to_le_bytes());
        apk.extend_from_slice(b"APK Sig Block 42");
        let cd = apk.len() as u32;
        apk.extend_from_slice(b"PK\x01\x02 pretend directory");
        let mut end = b"PK\x05\x06".to_vec();
        end.extend_from_slice(&[0; 12]);
        end.extend_from_slice(&cd.to_le_bytes());
        end.extend_from_slice(&[0, 0]);
        apk.extend_from_slice(&end);
        apk
    }

    fn lp(b: &[u8]) -> Vec<u8> {
        let mut out = (b.len() as u32).to_le_bytes().to_vec();
        out.extend_from_slice(b);
        out
    }

    /// A v2 or v3 block with one signer per certificate.
    fn signers(certs: &[&[u8]]) -> Vec<u8> {
        let mut all = Vec::new();
        for cert in certs {
            let signed = [lp(&lp(b"digest")), lp(&lp(cert)), lp(b"")].concat();
            all.extend(lp(&[lp(&signed), lp(b"signatures"), lp(b"public key")].concat()));
        }
        lp(&all)
    }

    fn hex_sha(b: &[u8]) -> String {
        use sha2::Digest;
        sha2::Sha256::digest(b).iter().map(|x| format!("{x:02x}")).collect()
    }

    #[test]
    fn an_apk_is_installed_only_when_its_signer_is_the_expected_one() {
        let ours: &[u8] = b"pretend F-Droid certificate";
        let theirs: &[u8] = b"someone else's certificate";
        let want = hex_sha(ours);
        assert_eq!(signing_certs(&apk_with(&[(APK_V2, signers(&[ours]))])).unwrap(), vec![want.clone()]);
        assert!(signed_by(&apk_with(&[(APK_V2, signers(&[ours]))]), &want).is_ok());
        assert!(signed_by(&apk_with(&[(APK_V3, signers(&[theirs]))]), &want).is_err());
        // v3 is what Android reads when there is one, so v3 decides.
        assert!(signed_by(&apk_with(&[(APK_V2, signers(&[ours])), (APK_V3, signers(&[theirs]))]), &want).is_err());
        assert!(signed_by(&apk_with(&[(0x4272_6577, vec![0; 8]), (APK_V3, signers(&[ours]))]), &want).is_ok(), "other blocks are passed over");
        // Every signer must be the expected one.
        assert!(signed_by(&apk_with(&[(APK_V2, signers(&[ours, theirs]))]), &want).is_err());
        // No block, no signers, or not an APK at all: refused, never a panic.
        let none = apk_with(&[(0x4272_6577, vec![0; 8])]);
        assert!(signing_certs(&none).unwrap_err().contains("no signing block"));
        assert!(signing_certs(&apk_with(&[(APK_V2, lp(b""))])).is_err());
        assert!(signing_certs(b"PK\x03\x04 just a zip PK\x05\x06").is_err());
        assert!(signing_certs(b"").is_err());
        let whole = apk_with(&[(APK_V3, signers(&[ours]))]);
        for cut in 0..whole.len() {
            let _ = signing_certs(&whole[..cut]);
            let mut bent = whole.clone();
            bent[cut] ^= 0xff;
            let _ = signing_certs(&bent);
        }
        // The address and the certificate the box installs from.
        assert_eq!(INSTALLABLE[0].3.len(), 64);
    }

    /// The real F-Droid.apk, when one is at CASTLE_TEST_FDROID_APK.
    #[test]
    #[ignore]
    fn the_real_f_droid_is_signed_by_f_droid() {
        let apk = std::fs::read(std::env::var("CASTLE_TEST_FDROID_APK").unwrap()).unwrap();
        signed_by(&apk, INSTALLABLE[0].3).unwrap();
    }

    // ---- checking a deployment ----

    #[test]
    fn every_built_in_deployment_is_valid() {
        assert_eq!(built_ins().len(), BUILT_IN.len(), "a built-in failed to parse or validate (see the printed reason)");
        for raw in BUILT_IN {
            let d: Deployment = serde_json::from_str(raw).unwrap();
            let id = d.id.clone();
            validate(d, true).unwrap_or_else(|e| panic!("{id}: {e}"));
        }
        let ids: Vec<String> = built_ins().into_iter().map(|d| d.id).collect();
        assert_eq!(ids.iter().collect::<HashSet<_>>().len(), ids.len(), "built-in ids are unique");
        for d in built_ins() {
            assert!(d.requires.is_empty() || ids.contains(&d.requires), "{} needs {}, which is not built in", d.id, d.requires);
        }
    }

    #[test]
    fn built_in_removals_are_undoable_and_careful() {
        for d in built_ins() {
            for s in d.steps.iter().filter(|s| s.action == "android.uninstall") {
                assert_eq!(s.params["forUserOnly"], Value::Bool(true), "{}/{} removes for good", d.id, s.id);
                assert!(careful(s), "{}/{} should be careful", d.id, s.id);
            }
            for s in d.steps.iter().filter(|s| s.action == "android.reboot" && s.params["to"] == "bootloader") {
                assert!(careful(s));
            }
        }
    }

    #[test]
    fn an_unknown_action_is_refused() {
        let err = validate(android(vec![action("a", "shell", json!({ "command": "rm -rf /" }))]), false).unwrap_err();
        assert!(err.contains("not something the box knows"), "{err}");
        let err = validate(android(vec![action("a", "android.shell", json!({}))]), false).unwrap_err();
        assert!(err.contains("not something the box knows"), "{err}");
    }

    #[test]
    fn a_bad_package_name_is_refused() {
        for bad in ["com.x; reboot", "com.x && rm -rf /sdcard", "--user", "-k", "com.x\nreboot", "com x", "$(reboot)", "com.x|sh", "", "1abc", "com/x"] {
            let d = android(vec![action("a", "android.uninstall", json!({ "packages": [bad] }))]);
            assert!(validate(d, false).is_err(), "{bad:?} got through");
        }
        let ok = validate(android(vec![action("a", "android.uninstall", json!({ "packages": ["com.facebook.appmanager", "com.LogiaGroup.LogiaDeck", "a_b.c9"] }))]), false).unwrap();
        assert_eq!(ok.steps[0].params["forUserOnly"], Value::Bool(true), "the default is the undoable one");
    }

    #[test]
    fn free_text_where_a_list_is_expected_is_refused() {
        let d = android(vec![action("a", "android.uninstall", json!({ "packages": "com.a com.b" }))]);
        assert!(validate(d, false).unwrap_err().contains("list of package names"));
        let d = android(vec![action("a", "android.uninstall", json!({ "packages": [] }))]);
        assert!(validate(d, false).is_err());
        let d = android(vec![action("a", "android.uninstall", json!({ "packages": [["com.a"]] }))]);
        assert!(validate(d, false).is_err());
    }

    #[test]
    fn a_custom_deployment_cannot_smuggle_a_shell_command() {
        // An extra field on a step is refused, not ignored.
        let raw = r#"{"name":"x","target":"android","steps":[{"kind":"action","title":"t","action":"android.seen","command":"reboot"}]}"#;
        assert!(serde_json::from_str::<Deployment>(raw).is_err());
        // An extra parameter on a catalog entry.
        let d = android(vec![action("a", "android.reboot", json!({ "to": "system", "args": "; reboot" }))]);
        assert!(validate(d, false).unwrap_err().contains("no setting called args"));
        // A choice outside its list.
        let d = android(vec![action("a", "android.reboot", json!({ "to": "bootloader; reboot" }))]);
        assert!(validate(d, false).is_err());
        let d = android(vec![action("a", "android.setting", json!({ "name": "adb_enabled; reboot" }))]);
        assert!(validate(d, false).is_err());
        // A download from anywhere else.
        let d = android(vec![action("a", "android.install", json!({ "what": "https://example.com/x.apk" }))]);
        assert!(validate(d, false).is_err());
        // A report that is not one of the box's own.
        let d = Deployment { name: "x".into(), steps: vec![action("a", "box.report", json!({ "id": "../../etc/passwd" }))], ..Deployment::default() };
        assert!(validate(d, false).is_err());
        // A person step that tries to run something.
        let mut p = person("p");
        p.action = "android.uninstall".into();
        assert!(validate(android(vec![p]), false).is_err());
        // A number out of range.
        let d = Deployment { name: "x".into(), steps: vec![action("a", "wait", json!({ "seconds": 99999 }))], ..Deployment::default() };
        assert!(validate(d, false).is_err());
        // And whatever got through goes to adb as separate arguments.
        assert_eq!(uninstall_args("S1", "com.a", true), ["-s", "S1", "shell", "pm", "uninstall", "--user", "0", "com.a"]);
    }

    #[test]
    fn android_actions_need_an_android_deployment_and_checks_need_a_pass_or_fail() {
        let d = Deployment { name: "x".into(), target: "pc".into(), steps: vec![action("a", "android.seen", json!({}))], ..Deployment::default() };
        assert!(validate(d, false).unwrap_err().contains("Android phone"));
        let mut s = action("a", "android.info", json!({}));
        s.kind = CHECK.into();
        assert!(validate(android(vec![s]), false).unwrap_err().contains("cannot be a check"));
        let d = Deployment { name: "x".into(), target: "router".into(), steps: vec![person("p")], ..Deployment::default() };
        assert!(validate(d, false).is_err());
    }

    // ---- runs ----

    fn opened(steps: Vec<Step>) -> (Deployments, Deployment, PathBuf) {
        let dir = scratch();
        let d = Deployments::open(dir.clone());
        let saved = d.save(android(steps)).unwrap();
        (d, saved, dir)
    }

    fn ok_exec(log: Arc<Mutex<Vec<String>>>) -> impl Fn(&Step, &Target, &Ctx) -> Outcome + Send + Sync {
        move |s: &Step, _: &Target, _: &Ctx| {
            log.lock().unwrap().push(s.id.clone());
            if s.id.starts_with("bad") { Outcome::fail("it did not work") } else { Outcome::pass(format!("{} ran", s.id), Value::Null) }
        }
    }

    #[test]
    fn steps_go_in_order_and_people_confirm_theirs() {
        let (d, dep, dir) = opened(vec![person("one"), action("two", "android.seen", json!({}))]);
        let run = d.start(&dep.id, phone(), "tester", None).unwrap();
        assert!(d.act(&run.id, "two", "run", "", "", "tester").is_err(), "not the step it is on");
        assert!(d.act(&run.id, "one", "run", "", "", "tester").is_err(), "a person step is not run");
        let (after, work) = d.act(&run.id, "one", "confirm", "it said yes", "", "tester").unwrap();
        assert!(work.is_none());
        assert_eq!((after.steps[0].state.as_str(), after.steps[0].answer.as_str(), after.steps[0].by.as_str()), (DONE, "it said yes", "tester"));
        assert!(d.act(&run.id, "two", "confirm", "", "", "tester").is_err(), "a machine step is not confirmed");
        let log = Arc::new(Mutex::new(Vec::new()));
        let (_, work) = d.act(&run.id, "two", "run", "", "", "tester").unwrap();
        assert_eq!(d.run(&run.id).unwrap().steps[1].state, RUNNING);
        d.work(work.unwrap(), &ok_exec(log.clone()));
        let done = d.run(&run.id).unwrap();
        assert_eq!((done.steps[1].state.as_str(), done.state.as_str(), done.steps[1].output.as_str()), (DONE, DONE, "two ran"));
        assert!(d.act(&run.id, "two", "retry", "", "", "tester").is_err(), "a finished run takes nothing more");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn running_through_stops_at_a_person_a_careful_step_or_a_failure() {
        let steps = vec![
            action("a1", "android.seen", json!({})),
            action("a2", "android.info", json!({})),
            person("p"),
            action("a3", "android.packages", json!({})),
            action("careful", "android.uninstall", json!({ "packages": ["com.a"] })),
            action("a4", "android.info", json!({})),
            action("bad", "android.info", json!({})),
            action("a5", "android.info", json!({})),
        ];
        let (d, dep, dir) = opened(steps);
        let run = d.start(&dep.id, phone(), "tester", None).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        let exec = ok_exec(log.clone());

        let (_, w) = d.act(&run.id, "a1", "run-through", "", "", "tester").unwrap();
        d.work(w.unwrap(), &exec);
        assert_eq!(*log.lock().unwrap(), ["a1", "a2"], "stops before the person");
        d.act(&run.id, "p", "confirm", "", "", "tester").unwrap();

        let (_, w) = d.act(&run.id, "a3", "run-through", "", "", "tester").unwrap();
        d.work(w.unwrap(), &exec);
        assert_eq!(log.lock().unwrap().last().unwrap(), "a3", "a careful step is never chained");
        assert_eq!(d.run(&run.id).unwrap().steps[4].state, WAITING);
        assert!(d.act(&run.id, "careful", "run-through", "", "", "tester").unwrap_err().1.contains("careful"));

        let (_, w) = d.act(&run.id, "careful", "run", "", "", "tester").unwrap();
        d.work(w.unwrap(), &exec);
        assert_eq!(d.run(&run.id).unwrap().steps[5].state, WAITING, "running one step runs only that step");

        let (_, w) = d.act(&run.id, "a4", "run-through", "", "", "tester").unwrap();
        d.work(w.unwrap(), &exec);
        let now = d.run(&run.id).unwrap();
        assert_eq!((now.steps[6].state.as_str(), now.steps[7].state.as_str()), (FAILED, WAITING), "a failure stops the chain");
        assert_eq!(now.steps[6].output, "it did not work");

        // A failed step: retried, then skipped with a reason.
        assert!(d.act(&run.id, "bad", "run", "", "", "tester").is_err(), "a failed step is retried, not run");
        let (_, w) = d.act(&run.id, "bad", "retry", "", "", "tester").unwrap();
        d.work(w.unwrap(), &exec);
        assert_eq!(d.run(&run.id).unwrap().steps[6].state, FAILED);
        assert!(d.act(&run.id, "bad", "skip", "", "   ", "tester").is_err(), "skipping needs a reason");
        let (after, _) = d.act(&run.id, "bad", "skip", "", "the phone has no such app", "tester").unwrap();
        assert_eq!((after.steps[6].state.as_str(), after.steps[6].reason.as_str()), (SKIPPED, "the phone has no such app"));

        let (_, w) = d.act(&run.id, "a5", "run-through", "", "", "tester").unwrap();
        d.work(w.unwrap(), &exec);
        assert_eq!(d.run(&run.id).unwrap().state, DONE);
        assert_eq!(log.lock().unwrap().iter().filter(|s| *s == "careful").count(), 1);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_stopped_run_starts_nothing_more() {
        let (d, dep, dir) = opened(vec![action("a1", "android.seen", json!({})), action("a2", "android.info", json!({}))]);
        let run = d.start(&dep.id, phone(), "tester", None).unwrap();
        let (_, w) = d.act(&run.id, "a1", "run-through", "", "", "tester").unwrap();
        d.stop(&run.id).unwrap();
        let log = Arc::new(Mutex::new(Vec::new()));
        d.work(w.unwrap(), &ok_exec(log.clone()));
        let after = d.run(&run.id).unwrap();
        assert_eq!((after.state.as_str(), after.steps[0].state.as_str(), after.steps[1].state.as_str()), (STOPPED, DONE, WAITING));
        assert!(d.act(&run.id, "a2", "run", "", "", "tester").is_err());
        assert!(d.stop(&run.id).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_step_running_when_the_box_stopped_is_interrupted_after_a_restart() {
        let (d, dep, dir) = opened(vec![action("a1", "android.seen", json!({})), person("p")]);
        let run = d.start(&dep.id, phone(), "tester", None).unwrap();
        d.act(&run.id, "a1", "run", "", "", "tester").unwrap();
        drop(d); // the box stops with the step running
        let again = Deployments::open(dir.clone());
        let after = again.run(&run.id).unwrap();
        assert_eq!(after.steps[0].state, INTERRUPTED);
        assert!(after.steps[0].output.contains("restarted"));
        assert_eq!(again.find(&dep.id).unwrap().name, "Test", "custom deployments are kept too");
        let (_, w) = again.act(&run.id, "a1", "retry", "", "", "tester").unwrap();
        again.work(w.unwrap(), &ok_exec(Arc::new(Mutex::new(Vec::new()))));
        assert_eq!(again.run(&run.id).unwrap().steps[0].state, DONE);
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn built_ins_are_read_only_and_needs_are_enforced() {
        let dir = scratch();
        let d = Deployments::open(dir.clone());
        let mut copy = d.find("android-clean").unwrap();
        assert!(d.save(copy.clone()).is_err(), "a built-in cannot be changed");
        assert!(d.delete("android-clean").is_err());
        copy.id.clear();
        copy.name = "My copy".into();
        let saved = d.save(copy).unwrap();
        assert!(saved.id.starts_with("c-") && !saved.builtin);
        // Putting another system on needs the unlock check finished on the same phone.
        let err = d.start("android-new-system", phone(), "tester", None).unwrap_err();
        assert_eq!(err.0, StatusCode::CONFLICT);
        let check = d.start("android-unlock-check", phone(), "tester", None).unwrap();
        for i in 0..check.steps.len() {
            let id = check.deployment.steps[i].id.clone();
            d.act(&check.id, &id, "skip", "", "test", "tester").unwrap();
        }
        assert_eq!(d.run(&check.id).unwrap().state, DONE);
        assert!(d.start("android-new-system", Target { id: "OTHER".into(), ..phone() }, "tester", None).is_err(), "another phone");
        assert!(d.start("android-new-system", phone(), "tester", None).is_ok());
        assert!(d.start("windows-phoenix", phone(), "tester", None).is_err(), "a PC deployment is not run on a phone");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_start_asked_for_twice_with_one_key_makes_one_run() {
        let (d, dep, dir) = opened(vec![person("one")]);
        let first = d.start(&dep.id, phone(), "tester", Some("key-1")).unwrap();
        assert_eq!(d.start(&dep.id, phone(), "tester", Some("key-1")).unwrap().id, first.id, "while it runs");
        d.act(&first.id, "one", "confirm", "", "", "tester").unwrap();
        assert_eq!(d.start(&dep.id, phone(), "tester", Some("key-1")).unwrap().id, first.id, "after it is done");
        assert_eq!(d.runs("").len(), 1);
        // The key is kept with the run, so a restart of the box changes nothing.
        let d = Deployments::open(dir.clone());
        assert_eq!(d.replay(&dep.id, "FAKE123", Some("key-1")).unwrap().unwrap().id, first.id);
        // It is for that deployment on that phone; another key, or none, is another run.
        assert_eq!(d.start(&dep.id, Target { id: "OTHER".into(), ..phone() }, "tester", Some("key-1")).unwrap_err().0, StatusCode::CONFLICT);
        assert_ne!(d.start(&dep.id, phone(), "tester", Some("key-2")).unwrap().id, first.id);
        assert_ne!(d.start(&dep.id, phone(), "tester", None).unwrap().id, first.id);
        // After a day the key is forgotten.
        lock(&d.runs)[0].started -= crate::results::KEY_HOLDS_MS as u64 + 1000;
        assert_ne!(d.start(&dep.id, phone(), "tester", Some("key-1")).unwrap().id, first.id);
        let _ = std::fs::remove_dir_all(dir);
    }

    // ---- what goes to adb ----

    #[test]
    fn each_android_action_builds_plain_adb_arguments() {
        assert_eq!(list_args("S", "all"), ["-s", "S", "shell", "pm", "list", "packages", "--user", "0"]);
        assert_eq!(list_args("S", "third-party"), ["-s", "S", "shell", "pm", "list", "packages", "-3", "--user", "0"]);
        assert_eq!(list_args("S", "disabled"), ["-s", "S", "shell", "pm", "list", "packages", "-d", "--user", "0"]);
        assert_eq!(uninstall_args("S", "com.a", false), ["-s", "S", "shell", "pm", "uninstall", "com.a"]);
        assert_eq!(restore_args("S", "com.a"), ["-s", "S", "shell", "cmd", "package", "install-existing", "--user", "0", "com.a"]);
        assert_eq!(disable_args("S", "com.a"), ["-s", "S", "shell", "pm", "disable-user", "--user", "0", "com.a"]);
        assert_eq!(getprop_args("S"), ["-s", "S", "shell", "getprop"]);
        assert_eq!(setting_args("S", "debugging").unwrap(), ["-s", "S", "shell", "settings", "get", "global", "adb_enabled"]);
        assert!(setting_args("S", "adb_enabled; reboot").is_none());
        assert_eq!(reboot_args("S", "system"), ["-s", "S", "reboot"]);
        assert_eq!(reboot_args("S", "bootloader"), ["-s", "S", "reboot", "bootloader"]);
        assert_eq!(reboot_args("S", "recovery"), ["-s", "S", "reboot", "recovery"]);
        assert_eq!(install_args("S", Path::new("f.apk")), ["-s", "S", "install", "-r", "f.apk"]);
        assert_eq!(unlock_data_args("S"), ["-s", "S", "oem", "get_unlock_data"]);
    }

    #[test]
    fn what_phones_print_is_read() {
        let props = parse_props("[ro.product.model]: [moto g - 2025]\n[ro.boot.flash.locked]: [1]\n[ro.oem_unlock_supported]: [0]\n[empty]: []\n");
        assert_eq!(props["ro.product.model"], "moto g - 2025");
        assert_eq!(bootloader_locked(&props), Some(true));
        assert_eq!(bootloader_locked(&parse_props("[ro.boot.verifiedbootstate]: [orange]")), Some(false));
        assert_eq!(bootloader_locked(&parse_props("[ro.boot.vbmeta.device_state]: [unlocked]")), Some(false));
        assert_eq!(bootloader_locked(&HashMap::new()), None);
        assert_eq!(parse_packages("package:com.b\npackage:com.a\n\n"), ["com.a", "com.b"]);
        assert_eq!(parse_fastboot("ZY22\tfastboot\n????????????\tno permissions; see [http://developer.android.com/tools/device.html]\n"), [
            ("ZY22".to_string(), "fastboot".to_string()),
            ("????????????".to_string(), "no permissions; see [http://developer.android.com/tools/device.html]".to_string())
        ]);
        let unlock = "(bootloader) Unlock data:\n(bootloader) 3A85040213513423#4C4D3556313230\n(bootloader) 30373731363031303332323239#BD00\n(bootloader) 0000000\nOKAY [  0.058s]\nfinished. total time: 0.058s\n";
        assert_eq!(parse_unlock_data(unlock).unwrap(), "3A85040213513423#4C4D355631323030373731363031303332323239#BD000000000");
        assert_eq!(parse_unlock_data("FAILED (remote: 'unknown command')"), None);
    }

    /// A pretend adb that writes each call's arguments to a log and answers like a phone
    /// with two of the packages asked about. A batch file on Windows, a shell script elsewhere.
    fn fake_adb(dir: &Path) -> (OsString, PathBuf) {
        let log = dir.join("calls.txt");
        #[cfg(windows)]
        let (file, script) = (
            dir.join("fake-adb.bat"),
            format!(
                "@echo off\r\n>>\"{log}\" echo %*\r\nif \"%1\"==\"devices\" (\r\necho List of devices attached\r\necho FAKE123 device usb:1 model:moto_g\r\nexit /b 0\r\n)\r\nif \"%5\"==\"list\" (\r\necho package:com.present.one\r\necho package:com.android.vending\r\nexit /b 0\r\n)\r\nif \"%4\"==\"getprop\" (\r\necho [ro.product.model]: [moto g]\r\necho [ro.boot.flash.locked]: [1]\r\necho [ro.oem_unlock_supported]: [0]\r\nexit /b 0\r\n)\r\nif \"%4\"==\"cmd\" (\r\necho Package %9 installed for user: 0\r\nexit /b 0\r\n)\r\nif \"%4\"==\"settings\" (\r\necho 1\r\nexit /b 0\r\n)\r\necho Success\r\n",
                log = log.display()
            ),
        );
        #[cfg(not(windows))]
        let (file, script) = (
            dir.join("fake-adb.sh"),
            format!(
                "#!/bin/sh\necho \"$@\" >> '{log}'\ncase \"$1\" in devices) printf 'List of devices attached\\nFAKE123 device usb:1 model:moto_g\\n'; exit 0;; esac\nif [ \"$5\" = list ]; then printf 'package:com.present.one\\npackage:com.android.vending\\n'; exit 0; fi\nif [ \"$4\" = getprop ]; then printf '[ro.product.model]: [moto g]\\n[ro.boot.flash.locked]: [1]\\n[ro.oem_unlock_supported]: [0]\\n'; exit 0; fi\nif [ \"$4\" = cmd ]; then echo \"Package $9 installed for user: 0\"; exit 0; fi\nif [ \"$4\" = settings ]; then echo 1; exit 0; fi\necho Success\n",
                log = log.display()
            ),
        );
        std::fs::write(&file, script).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            std::fs::set_permissions(&file, std::fs::Permissions::from_mode(0o755)).unwrap();
        }
        (file.into_os_string(), log)
    }

    fn exec_with_fake(step: &Step, dir: &Path, adb: &OsString) -> (Outcome, Vec<String>) {
        let tools = Tools { adb: adb.clone(), fastboot: "no-such-fastboot-here".into() };
        let said = Mutex::new(Vec::new());
        let say = |l: &str| said.lock().unwrap().push(l.to_string());
        let outcome = execute(step, &phone(), &Ctx { dir, tools: &tools, say: &say, stopped: &|| false });
        (outcome, said.into_inner().unwrap())
    }

    #[test]
    fn android_steps_drive_a_pretend_adb() {
        let dir = scratch();
        let (adb, log) = fake_adb(&dir);

        let (seen, _) = exec_with_fake(&action("s", "android.seen", json!({})), &dir, &adb);
        assert!(seen.ok, "{}", seen.output);

        let (info, _) = exec_with_fake(&action("i", "android.info", json!({})), &dir, &adb);
        assert!(info.ok, "{}", info.output);
        assert_eq!((info.data["bootloader"].as_str(), info.data["unlockSupported"].as_bool()), (Some("locked"), Some(false)));
        let (locked, _) = exec_with_fake(&action("b", "android.bootloader", json!({ "expect": "unlocked" })), &dir, &adb);
        assert!(!locked.ok && locked.output.contains("locked"), "a locked phone fails the unlocked check");

        let remove = validate(android(vec![action("u", "android.uninstall", json!({ "packages": ["com.present.one", "com.absent.two"] }))]), false).unwrap();
        let (removed, said) = exec_with_fake(&remove.steps[0], &dir, &adb);
        assert!(removed.ok, "{}", removed.output);
        assert_eq!(said, ["com.present.one: removed", "com.absent.two: not on this phone, skipped"]);
        assert_eq!(removed.data["changed"], json!(["com.present.one"]));

        let (restored, said) = exec_with_fake(&action("r", "android.restore", json!({ "packages": ["com.gone.three"] })), &dir, &adb);
        assert!(restored.ok, "{} / {said:?}", restored.output);

        let (has, _) = exec_with_fake(&action("h", "android.installed", json!({ "packages": ["com.android.vending", "com.nope"], "need": "all" })), &dir, &adb);
        assert!(!has.ok, "not every one is there");
        let (setting, _) = exec_with_fake(&action("t", "android.setting", json!({ "name": "debugging", "expect": "on" })), &dir, &adb);
        assert!(setting.ok, "{}", setting.output);

        let calls = std::fs::read_to_string(&log).unwrap().replace('\r', "");
        let calls: Vec<&str> = calls.lines().map(str::trim).collect();
        assert!(calls.contains(&"-s FAKE123 shell pm uninstall --user 0 com.present.one"), "{calls:?}");
        assert!(!calls.iter().any(|c| c.contains("com.absent.two")), "an absent package is not touched: {calls:?}");
        assert!(calls.contains(&"-s FAKE123 shell cmd package install-existing --user 0 com.gone.three"), "{calls:?}");
        assert!(calls.contains(&"-s FAKE123 shell settings get global adb_enabled"), "{calls:?}");

        // No fastboot on this machine: reading the unlock data says so plainly.
        let (unlock, _) = exec_with_fake(&action("x", "android.unlock-data", json!({})), &dir, &adb);
        assert!(!unlock.ok && unlock.output.contains("fastboot"), "{}", unlock.output);
        let _ = std::fs::remove_dir_all(dir);
    }
}

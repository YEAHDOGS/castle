//! Tasks on a docked phone: a list of shell lines the box runs on the phone itself, one
//! after another, once or again and again, while nobody holds it. The docked side of
//! Automation Stable: a clone's Android automation runs its tasks the same way inside an
//! emulator (clones.rs, `android_tasks_script`), and this needs no Clonewars on the box.
//!
//! How it runs: on Start the box writes the list as a script, pushes it to the phone
//! (`/data/local/tmp/castle/castle-tasks.sh`, a folder Android lets adb's shell user write)
//! and starts it in a session of its own, with what it prints going to a log beside it.
//! The script keeps running on the phone when the cable's adb call returns, and when the
//! box restarts. Stop ends that session; the state and the log are read from the phone.
//!
//! What a task may do is what `adb shell` may do on that phone: open apps (`am start`),
//! tap and type (`input`), read the screen, change settings a shell can change. Not root.
//! The lines are the admin's own, like a clone's tasks: only admins reach these calls
//! (they are not member calls), the same people who can already tap anything on the phone
//! through /docked/input. The activity record keeps only how many tasks were saved, never
//! the lines, which may hold a sign-in.
//!
//! The lines the box itself sends over adb (start, stop, state) are fixed text: nothing a
//! caller sends is ever part of them. The serial is checked like every other docked call.

use std::{
    collections::BTreeMap,
    path::{Path, PathBuf},
    sync::Mutex,
};

use serde::{Deserialize, Serialize};

use super::{Adb, MARK, MAX_ANSWER, Refused, bad, checked, lock_for, valid_serial};

/// The folder on the phone. `/data/local/tmp` is writable by adb's shell user on every phone.
const PHONE_DIR: &str = "/data/local/tmp/castle";
const PHONE_SCRIPT: &str = "/data/local/tmp/castle/castle-tasks.sh";
/// The most tasks one phone may have, and the longest a name and a line may be.
pub const MAX_TASKS: usize = 40;
const MAX_NAME: usize = 80;
const MAX_COMMAND: usize = 2000;
/// How many lines of the log the state answer carries.
const LOG_LINES: usize = 40;
/// Between rounds when the tasks start again.
const ROUND_PAUSE_S: u32 = 5;

/// Starts the script in its own session unless it already runs. Fixed text.
const START: &str = "mkdir -p /data/local/tmp/castle && cd /data/local/tmp/castle && if [ -f castle-tasks.pid ] && kill -0 \"$(cat castle-tasks.pid)\" 2>/dev/null; then echo already; else setsid sh castle-tasks.sh > castle-tasks.log 2>&1 < /dev/null & echo $! > castle-tasks.pid; echo started; fi";
/// Ends the script's session (the script and every task it started), then the script itself
/// if the session could not be signalled. Fixed text.
const STOP: &str = "cd /data/local/tmp/castle 2>/dev/null && if [ -f castle-tasks.pid ]; then p=\"$(cat castle-tasks.pid)\"; kill -TERM -\"$p\" 2>/dev/null || kill -TERM \"$p\" 2>/dev/null; rm -f castle-tasks.pid; echo '[castle] stopped from Castle' >> castle-tasks.log; fi; echo stopped";
/// Whether it runs, then the end of its log. Fixed text.
const STATE: &str = "cd /data/local/tmp/castle 2>/dev/null || exit 0; if [ -f castle-tasks.pid ] && kill -0 \"$(cat castle-tasks.pid)\" 2>/dev/null; then echo running; else echo stopped; fi; echo ---castle---; tail -n 40 castle-tasks.log 2>/dev/null";

#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Task {
    pub name: String,
    pub command: String,
}

/// One phone's saved list.
#[derive(Serialize, Deserialize, Clone, Default, Debug, PartialEq)]
#[serde(rename_all = "camelCase", default)]
pub struct Tasks {
    pub tasks: Vec<Task>,
    /// Start the list again whenever it finishes.
    pub restart: bool,
}

#[derive(Deserialize, Default)]
#[serde(rename_all = "camelCase", default)]
pub struct SaveBody {
    pub serial: String,
    pub tasks: Vec<Task>,
    pub restart: bool,
}

/// What the app shows for a phone's tasks.
#[derive(Serialize, Debug, PartialEq)]
#[serde(rename_all = "camelCase")]
pub struct View {
    pub serial: String,
    pub tasks: Vec<Task>,
    pub restart: bool,
    /// Whether the script runs on the phone now; None when the phone was not asked or did
    /// not answer.
    pub running: Option<bool>,
    /// The end of what the script printed, oldest first.
    pub log: Vec<String>,
}

/// The saved lists, one file in the box's own folder: `{ serial: Tasks }`.
pub struct Store {
    file: PathBuf,
    lock: Mutex<()>,
}

impl Store {
    pub fn new(file: PathBuf) -> Self {
        Self { file, lock: Mutex::new(()) }
    }

    fn all(&self) -> BTreeMap<String, Tasks> {
        std::fs::read(&self.file).ok().and_then(|bytes| serde_json::from_slice(&bytes).ok()).unwrap_or_default()
    }

    pub fn get(&self, serial: &str) -> Tasks {
        self.all().remove(serial).unwrap_or_default()
    }

    /// Saves a phone's list. An empty list forgets the phone.
    pub fn save(&self, serial: &str, tasks: Tasks) -> Result<(), Refused> {
        let _one_writer = self.lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
        let mut all = self.all();
        if tasks.tasks.is_empty() {
            all.remove(serial);
        } else {
            all.insert(serial.to_string(), tasks);
        }
        let fail = |_| Refused::Bad("the tasks could not be saved".into());
        if let Some(dir) = self.file.parent() {
            std::fs::create_dir_all(dir).map_err(fail)?;
        }
        let tmp = self.file.with_extension("json.tmp");
        std::fs::write(&tmp, serde_json::to_vec_pretty(&all).unwrap_or_default()).map_err(fail)?;
        std::fs::rename(&tmp, &self.file).map_err(fail)
    }
}

/// Trims a list and refuses one that is too long or has a line that is not one line.
fn cleaned(tasks: Vec<Task>) -> Result<Vec<Task>, Refused> {
    let tasks: Vec<Task> = tasks
        .into_iter()
        .map(|t| Task { name: t.name.trim().to_string(), command: t.command.trim().to_string() })
        .filter(|t| !t.command.is_empty())
        .collect();
    if tasks.len() > MAX_TASKS {
        return Err(bad(&format!("a phone can have {MAX_TASKS} tasks at most")));
    }
    for t in &tasks {
        if t.name.chars().count() > MAX_NAME || t.command.chars().count() > MAX_COMMAND {
            return Err(bad("a task's name or line is too long"));
        }
        if t.name.chars().chain(t.command.chars()).any(char::is_control) {
            return Err(bad("each task is one line"));
        }
    }
    Ok(tasks)
}

/// The script the phone runs (Android's own `sh`). A task's name only goes into an echo,
/// with the characters `sh` would read inside double quotes taken out.
pub fn script(tasks: &Tasks) -> String {
    let mut lines = vec![
        "#!/system/bin/sh".to_string(),
        "# Castle tasks for this phone (written by the Castle box on every start)".to_string(),
        format!("cd {PHONE_DIR} || exit 1"),
    ];
    let steps: Vec<String> = tasks
        .tasks
        .iter()
        .filter(|t| !t.command.trim().is_empty())
        .map(|t| {
            let name = if t.name.trim().is_empty() { t.command.trim() } else { t.name.trim() };
            let name: String = name.chars().filter(|c| !matches!(c, '"' | '\\' | '$' | '`') && !c.is_control()).take(MAX_NAME).collect();
            format!("  echo \"[castle] $(date +%T) {name}\"; ( {} )", t.command.trim())
        })
        .collect();
    if steps.is_empty() {
        lines.push("echo \"[castle] no tasks\"".into());
    } else if tasks.restart {
        lines.push("while true; do".into());
        lines.extend(steps);
        lines.push(format!("  sleep {ROUND_PAUSE_S}"));
        lines.push("done".into());
    } else {
        lines.extend(steps);
        lines.push("echo \"[castle] tasks done\"".into());
    }
    lines.join("\n") + "\n"
}

/// Reads the state answer: "running" or "stopped", the mark, then the log.
fn read_state(answer: &str) -> (Option<bool>, Vec<String>) {
    let (head, log) = answer.split_once(MARK).unwrap_or((answer, ""));
    let running = match head.trim() {
        "running" => Some(true),
        "stopped" | "" => Some(false),
        _ => None,
    };
    let mut log: Vec<String> = log.lines().map(str::trim_end).filter(|l| !l.is_empty()).map(str::to_string).collect();
    if log.len() > LOG_LINES {
        log.drain(..log.len() - LOG_LINES);
    }
    (running, log)
}

fn view(serial: &str, saved: Tasks, state: Option<(Option<bool>, Vec<String>)>) -> View {
    let (running, log) = state.unwrap_or((None, Vec::new()));
    View { serial: serial.to_string(), tasks: saved.tasks, restart: saved.restart, running, log }
}

fn ask_state(adb: &Adb, serial: &str) -> Option<(Option<bool>, Vec<String>)> {
    adb.ask(&["-s", serial, "shell", STATE]).map(|answer| read_state(&answer))
}

/// A phone's saved tasks, and whether they run on it now (asked only when it is docked).
pub fn show(store: &Store, serial: &str) -> Result<View, Refused> {
    show_with(&Adb::from_env(), store, serial)
}

fn show_with(adb: &Adb, store: &Store, serial: &str) -> Result<View, Refused> {
    if !valid_serial(serial) {
        return Err(bad("that is not a phone's serial"));
    }
    let state = checked(adb, serial).ok().and_then(|_| ask_state(adb, serial));
    Ok(view(serial, store.get(serial), state))
}

/// Saves a phone's list. The phone need not be docked; a running list is not changed until
/// it is started again.
pub fn save(store: &Store, body: SaveBody) -> Result<View, Refused> {
    if !valid_serial(&body.serial) {
        return Err(bad("that is not a phone's serial"));
    }
    let tasks = Tasks { tasks: cleaned(body.tasks)?, restart: body.restart };
    store.save(&body.serial, tasks.clone())?;
    Ok(view(&body.serial, tasks, None))
}

pub fn start(store: &Store, serial: &str) -> Result<View, Refused> {
    start_with(&Adb::from_env(), store, serial, &std::env::temp_dir())
}

/// Pushes the saved list to the phone as a script and starts it, unless it already runs.
fn start_with(adb: &Adb, store: &Store, serial: &str, scratch: &Path) -> Result<View, Refused> {
    checked(adb, serial)?;
    let saved = store.get(serial);
    if saved.tasks.is_empty() {
        return Err(bad("this phone has no tasks yet"));
    }
    let lock = lock_for(serial);
    let _one_at_a_time = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    // The serial was checked above, so it is safe in a file name.
    let local = scratch.join(format!("castle-phone-tasks-{}-{}.sh", serial.replace(':', "_"), std::process::id()));
    std::fs::write(&local, script(&saved)).map_err(|_| bad("the tasks could not be written for the phone"))?;
    let local_arg = local.to_string_lossy().into_owned();
    let made = adb.run(&["-s", serial, "shell", &format!("mkdir -p {PHONE_DIR}")], MAX_ANSWER);
    let pushed = made.and_then(|_| adb.run(&["-s", serial, "push", &local_arg, PHONE_SCRIPT], MAX_ANSWER));
    let _ = std::fs::remove_file(&local);
    pushed.ok_or(Refused::NoAnswer)?;
    adb.ask(&["-s", serial, "shell", START]).ok_or(Refused::NoAnswer)?;
    Ok(view(serial, saved, ask_state(adb, serial)))
}

pub fn stop(store: &Store, serial: &str) -> Result<View, Refused> {
    stop_with(&Adb::from_env(), store, serial)
}

fn stop_with(adb: &Adb, store: &Store, serial: &str) -> Result<View, Refused> {
    checked(adb, serial)?;
    let lock = lock_for(serial);
    let _one_at_a_time = lock.lock().unwrap_or_else(|poisoned| poisoned.into_inner());
    adb.ask(&["-s", serial, "shell", STOP]).ok_or(Refused::NoAnswer)?;
    Ok(view(serial, store.get(serial), ask_state(adb, serial)))
}

/// What the activity record says of a save: how many tasks, never the lines.
pub fn recorded(body: &[u8]) -> String {
    let Ok(serde_json::Value::Object(fields)) = serde_json::from_slice(body) else { return String::new() };
    let count = fields.get("tasks").and_then(|v| v.as_array()).map_or(0, Vec::len);
    let serial = fields.get("serial").and_then(|v| v.as_str()).unwrap_or("");
    let tail = if valid_serial(serial) && serial.len() >= 4 { format!(" on …{}", &serial[serial.len() - 4..]) } else { String::new() };
    format!("{count} task{}{tail}", if count == 1 { "" } else { "s" })
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::docked::tests::{calls, fake_adb};

    fn task(name: &str, command: &str) -> Task {
        Task { name: name.into(), command: command.into() }
    }

    #[test]
    fn the_script_runs_each_task_once_or_again_and_again() {
        let once = Tasks { tasks: vec![task("Open the game", "am start -n com.example/.Main"), task("", "input tap 10 20")], restart: false };
        let text = script(&once);
        assert!(text.starts_with("#!/system/bin/sh\n"));
        assert!(text.contains("cd /data/local/tmp/castle || exit 1\n"));
        assert!(text.contains("  echo \"[castle] $(date +%T) Open the game\"; ( am start -n com.example/.Main )\n"));
        assert!(text.contains("  echo \"[castle] $(date +%T) input tap 10 20\"; ( input tap 10 20 )\n"), "a task with no name is shown by its line");
        assert!(text.ends_with("echo \"[castle] tasks done\"\n") && !text.contains("while true"));

        let again = Tasks { restart: true, ..once };
        let text = script(&again);
        assert!(text.contains("while true; do\n") && text.contains("  sleep 5\ndone\n") && !text.contains("tasks done"));
    }

    #[test]
    fn a_name_cannot_break_out_of_its_echo() {
        let text = script(&Tasks { tasks: vec![task("a\"; rm -rf / #$(x)`y`\\", "true")], restart: false });
        let echo = text.lines().find(|l| l.contains("echo \"[castle] $(date")).unwrap().trim_start();
        assert_eq!(echo, "echo \"[castle] $(date +%T) a; rm -rf / #(x)y\"; ( true )");
    }

    #[test]
    fn lists_are_trimmed_and_bounded() {
        let kept = cleaned(vec![task(" Wake ", " input keyevent 224 "), task("empty", "   ")]).unwrap();
        assert_eq!(kept, vec![task("Wake", "input keyevent 224")], "a task with no line is dropped");
        assert!(cleaned(vec![task("two", "a\nb")]).is_err(), "one line each");
        assert!(cleaned(vec![task("x", &"y".repeat(MAX_COMMAND + 1))]).is_err());
        assert!(cleaned((0..=MAX_TASKS).map(|i| task("t", &format!("echo {i}"))).collect()).is_err());
    }

    #[test]
    fn the_state_answer_reads_as_running_and_its_log() {
        assert_eq!(read_state("running\n---castle---\n[castle] 10:00:00 Wake\n\nok\n"), (Some(true), vec!["[castle] 10:00:00 Wake".into(), "ok".into()]));
        assert_eq!(read_state("stopped\n---castle---\n"), (Some(false), vec![]));
        assert_eq!(read_state(""), (Some(false), vec![]), "no folder on the phone yet: never started");
        assert_eq!(read_state("sh: something odd"), (None, vec![]));
        let long: String = (0..100).map(|i| format!("line {i}\n")).collect();
        let (_, log) = read_state(&format!("running\n---castle---\n{long}"));
        assert_eq!((log.len(), log[0].as_str()), (LOG_LINES, "line 60"));
    }

    #[test]
    fn the_record_counts_tasks_and_never_holds_a_line() {
        let body = br#"{"serial":"ZY22ABCD","tasks":[{"name":"Sign in","command":"input text hunter2"}],"restart":true}"#;
        let said = recorded(body);
        assert_eq!(said, "1 task on …ABCD");
        assert!(!said.contains("hunter2"));
    }

    #[test]
    fn the_box_sends_only_its_own_fixed_lines() {
        for line in [START, STOP, STATE] {
            assert!(!line.contains('\n'), "one line each");
        }
        assert!(STATE.contains(MARK) && STATE.contains(&format!("tail -n {LOG_LINES}")));
    }

    #[test]
    fn saved_lists_are_kept_per_phone() {
        let dir = std::env::temp_dir().join(format!("castled-phone-tasks-store-{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let store = Store::new(dir.join("docked-tasks.json"));
        assert_eq!(store.get("A1"), Tasks::default());
        let view = save(&store, SaveBody { serial: "A1".into(), tasks: vec![task("Wake", "input keyevent 224")], restart: true }).unwrap();
        assert_eq!((view.tasks.len(), view.restart, view.running), (1, true, None));
        save(&store, SaveBody { serial: "B2".into(), tasks: vec![task("x", "true")], restart: false }).unwrap();
        assert_eq!(store.get("A1").tasks, vec![task("Wake", "input keyevent 224")]);
        save(&store, SaveBody { serial: "A1".into(), tasks: vec![], restart: false }).unwrap();
        assert_eq!(store.get("A1"), Tasks::default(), "an empty list forgets the phone");
        assert_eq!(store.get("B2").tasks.len(), 1, "other phones keep theirs");
        assert!(matches!(save(&store, SaveBody { serial: "a;b".into(), ..Default::default() }), Err(Refused::Bad(_))));
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn start_and_stop_through_a_stand_in_adb() {
        let Some((adb, dir)) = fake_adb("tasks") else { return };
        let store = Store::new(dir.join("docked-tasks.json"));
        assert!(matches!(start_with(&adb, &store, "FAKE0001", &dir), Err(Refused::Bad(_))), "nothing saved, nothing to start");
        save(&store, SaveBody { serial: "FAKE0001".into(), tasks: vec![task("Wake", "input keyevent 224")], restart: true }).unwrap();
        assert_eq!(start_with(&adb, &store, "FAKE0002", &dir).unwrap_err(), Refused::NotDocked);

        let started = start_with(&adb, &store, "FAKE0001", &dir).unwrap();
        assert_eq!(started.running, Some(true), "the stand-in says it runs");
        assert_eq!(started.log, vec!["[castle] 10:00:00 Wake".to_string()]);
        let stopped = stop_with(&adb, &store, "FAKE0001").unwrap();
        assert_eq!(stopped.tasks.len(), 1);
        let shown = show_with(&adb, &store, "FAKE0002").unwrap();
        assert_eq!(shown.running, None, "a phone that is not docked is not asked");

        let made: Vec<Vec<String>> = calls(&dir).into_iter().filter(|c| c.first().map(String::as_str) != Some("devices")).collect();
        let shell = |line: &str| vec!["-s".to_string(), "FAKE0001".into(), "shell".into(), line.to_string()];
        assert_eq!(made.len(), 6, "{made:?}");
        assert_eq!(made[0], shell("mkdir -p /data/local/tmp/castle"));
        assert_eq!(&made[1][..3], &["-s".to_string(), "FAKE0001".into(), "push".into()]);
        assert_eq!(made[1][4], PHONE_SCRIPT);
        assert_eq!(made[2], shell(START));
        assert_eq!(made[3], shell(STATE));
        assert_eq!(made[4], shell(STOP));
        assert_eq!(made[5], shell(STATE));
        let leftovers: Vec<_> = std::fs::read_dir(&dir).unwrap().flatten().filter(|e| e.file_name().to_string_lossy().starts_with("castle-phone-tasks-")).collect();
        assert!(leftovers.is_empty(), "the box's copy of the script is removed after the push");
        let _ = std::fs::remove_dir_all(dir);
    }
}

//! Settings > Add-ons: the outside software Castle uses, in one place. For each: what it is
//! for, whether it is on the box, whether it runs, whether it is signed in, and a way to
//! install it from the app.
//!
//! Castle runs unprivileged, so installing goes through the box's root helper
//! (os/tools/castle/box/castle-addons, on /run/castle/addons.sock, which only Castle can
//! open). It takes an add-on's id and installs only what it lists for that id, with the
//! system's own package manager; Castle cannot name a package or a command. One install at
//! a time; its lines stream into the job shown on the page, and the start and the result go
//! into the global log with who asked.
//!
//! Checking reads only: the package database (`pacman -Q`), systemd (`systemctl is-active`)
//! and, for the ones you sign in to, their own status (Tailscale, Mullvad through castle-net).
//! On a computer with no pacman (another Linux, Windows, a Mac) an add-on is there when its
//! program is: on the PATH, or where it installs itself.

use std::{
    io::{BufRead, BufReader, Write},
    path::PathBuf,
    sync::{Arc, Mutex},
    time::Duration,
};

use serde::Serialize;

use crate::{access, clones, downloads, global::Global, service_paths};

const DEFAULT_SOCKET: &str = "/run/castle/addons.sock";
const KEEP_LINES: usize = 300;

/// One add-on. `packages` are the box's package names that mean it is installed.
struct Spec {
    id: &'static str,
    name: &'static str,
    what: &'static str,
    used_by: &'static [&'static str],
    /// "box", or "windows" for what lives on Windows PCs (Phoenix), which the box cannot check.
    place: &'static str,
    packages: &'static [&'static str],
    service: Option<&'static str>,
    /// The box can install it from the app (castle-addons lists it).
    installable: bool,
    link: &'static str,
    note: &'static str,
}

const CATALOG: [Spec; 13] = [
    Spec { id: "tailscale", name: "Tailscale", what: "The private network your devices reach the box over, from anywhere.", used_by: &["Connecting", "Sign-in"], place: "box", packages: &["tailscale"], service: Some("tailscaled"), installable: false, link: "https://tailscale.com", note: "" },
    Spec { id: "mullvad", name: "Mullvad", what: "Your own Mullvad account, inside Castle (castle-net): quantum-resistant WireGuard for the downloads you choose.", used_by: &["Links and Downloads"], place: "box", packages: &[], service: Some("castle-net"), installable: false, link: "https://mullvad.net", note: "" },
    Spec { id: "qbittorrent", name: "qBittorrent", what: "Torrents, run by Castle on the box.", used_by: &["Links and Downloads"], place: "box", packages: &["qbittorrent-nox"], service: None, installable: true, link: "https://www.qbittorrent.org", note: "Castle runs torrents only through Mullvad, sealed so nothing can use the home connection. Until that runner is built, an installed qBittorrent stays off." },
    Spec { id: "docker", name: "Docker", what: "Containers, for machines in the Automation Stable.", used_by: &["Automation Stable"], place: "box", packages: &["docker"], service: Some("docker"), installable: true, link: "https://www.docker.com", note: "Docker's service runs as root: anything allowed to control it controls the box. Castle does not get that right by installing it." },
    Spec { id: "qemu", name: "QEMU", what: "Virtual machines (Windows and others), with UEFI and a TPM for Windows 11.", used_by: &["Automation Stable", "Phoenix"], place: "box", packages: &["qemu-base", "edk2-ovmf", "swtpm"], service: None, installable: true, link: "https://www.qemu.org", note: "The box has 8 GB of memory: one Windows machine at a time." },
    Spec { id: "ffmpeg", name: "FFmpeg", what: "Converts and reads films, songs and videos.", used_by: &["Theater", "Links and Downloads"], place: "box", packages: &["ffmpeg"], service: None, installable: true, link: "https://ffmpeg.org", note: "" },
    Spec { id: "retroarch", name: "RetroArch", what: "Emulators for the Arcade's games.", used_by: &["Arcade"], place: "box", packages: &["retroarch"], service: None, installable: true, link: "https://www.retroarch.com", note: "The emulators on the storage drive are for Windows; on the box, games play through RetroArch's cores." },
    Spec { id: "ollama", name: "Ollama", what: "Runs AI models on the box for DOGS AI.", used_by: &["AI"], place: "box", packages: &["ollama"], service: Some("ollama"), installable: true, link: "https://ollama.com", note: "Models are large and this box has 8 GB of memory: small models only." },
    Spec { id: "screen", name: "Box screen", what: "A desktop on the box you watch and use from the app (labwc, wayvnc, swaylock).", used_by: &["Box > Screen"], place: "box", packages: &["labwc", "wayvnc", "swaylock"], service: None, installable: true, link: "", note: "" },
    Spec { id: "adb", name: "Android tools (adb)", what: "Talks to the phones docked to the box by USB.", used_by: &["Docked phones"], place: "box", packages: &["android-tools"], service: Some("castle-adb"), installable: true, link: "https://developer.android.com/tools/adb", note: "" },
    Spec { id: "ntfs", name: "NTFS-3G", what: "Reads the storage drive's NTFS part (BIGSHIP).", used_by: &["Storage"], place: "box", packages: &["ntfs-3g"], service: None, installable: false, link: "", note: "Castle's folder types keep BIGSHIP's folders sealed." },
    Spec { id: "node", name: "Node.js", what: "Runs Money24 and builds DOGS AI.", used_by: &["Money24", "AI"], place: "box", packages: &[], service: None, installable: false, link: "https://nodejs.org", note: "Money24 brings its own copy (in its account), kept by its own updater." },
    Spec { id: "chocolatey", name: "Chocolatey", what: "Installs programs on Windows PCs for Phoenix's setups.", used_by: &["Phoenix"], place: "windows", packages: &[], service: None, installable: false, link: "https://chocolatey.org/install", note: "It lives on each Windows PC, not on the box: Phoenix sets it up on the PC it prepares." },
];

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Addon {
    pub id: String,
    pub name: String,
    pub what: String,
    pub used_by: Vec<String>,
    pub place: String,
    pub installable: bool,
    pub link: String,
    pub note: String,
    /// installed, missing, partial (some of its packages), elsewhere (not on the box), unknown
    pub state: String,
    pub version: String,
    /// Its service: active, inactive, failed, or empty when it has none.
    pub running: String,
    /// Signed in as (Tailscale's account, Mullvad's device), when that applies.
    pub signed_in: String,
    pub detail: String,
}

#[derive(Serialize, Clone, Debug, Default)]
#[serde(rename_all = "camelCase")]
pub struct Job {
    pub id: String,
    pub by: String,
    /// running, installed, queued, failed
    pub state: String,
    pub lines: Vec<String>,
    pub started: u64,
    pub ended: u64,
}

pub struct Addons {
    job: Mutex<Option<Job>>,
    global: Arc<Global>,
}

fn now_ms() -> u64 {
    std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

fn run(program: &str, args: &[&str]) -> Option<String> {
    let mut cmd = access::quiet(program);
    cmd.args(args);
    access::run_bounded(cmd).ok().map(|(out, _)| out)
}

/// How to tell an add-on is here without a package database.
struct Program {
    id: &'static str,
    /// The programs that are it: all of them, or it is only partly here.
    names: &'static [&'static str],
    /// Where its Windows installer puts the first of them, under Program Files or, when it
    /// begins with a drive, there.
    windows: &'static str,
    /// What it is asked to say its version. Empty for one with a window: asking would open it.
    version: &'static str,
    /// Only a Linux box has a use for it.
    linux: bool,
}

const PROGRAMS: [Program; 11] = [
    Program { id: "tailscale", names: &["tailscale"], windows: r"Tailscale\tailscale.exe", version: "version", linux: false },
    Program { id: "qbittorrent", names: &["qbittorrent-nox"], windows: r"qBittorrent\qbittorrent.exe", version: "", linux: false },
    Program { id: "docker", names: &["docker"], windows: r"Docker\Docker\resources\bin\docker.exe", version: "--version", linux: false },
    Program { id: "qemu", names: &["qemu-system-x86_64"], windows: r"qemu\qemu-system-x86_64.exe", version: "--version", linux: false },
    Program { id: "ffmpeg", names: &["ffmpeg"], windows: r"ffmpeg\bin\ffmpeg.exe", version: "-version", linux: false },
    Program { id: "retroarch", names: &["retroarch"], windows: r"C:\RetroArch-Win64\retroarch.exe", version: "", linux: false },
    Program { id: "ollama", names: &["ollama"], windows: r"Ollama\ollama.exe", version: "--version", linux: false },
    Program { id: "screen", names: &["labwc", "wayvnc", "swaylock"], windows: "", version: "", linux: true },
    Program { id: "adb", names: &["adb"], windows: "", version: "version", linux: false },
    Program { id: "ntfs", names: &["ntfs-3g"], windows: "", version: "", linux: true },
    Program { id: "node", names: &["node"], windows: r"nodejs\node.exe", version: "--version", linux: false },
];

impl Program {
    /// Its state and, when it is here, what to run to ask its version.
    fn found(&self, on_path: impl Fn(&str) -> bool, is_file: impl Fn(&PathBuf) -> bool) -> (&'static str, Option<PathBuf>) {
        if self.linux && !cfg!(target_os = "linux") {
            return ("elsewhere", None);
        }
        match self.names.iter().filter(|n| on_path(n)).count() {
            n if n == self.names.len() => return ("installed", Some(self.names[0].into())),
            0 => {}
            _ => return ("partial", None),
        }
        if cfg!(windows) && !self.windows.is_empty() {
            let own = |base: &str| std::env::var_os(base).map(|dir| PathBuf::from(dir).join(self.windows));
            let per_person = std::env::var_os("LOCALAPPDATA").map(|dir| PathBuf::from(dir).join("Programs").join(self.windows));
            if let Some(at) = [own("ProgramFiles"), own("ProgramFiles(x86)"), per_person].into_iter().flatten().find(is_file) {
                return ("installed", Some(at));
            }
        }
        ("missing", None)
    }
}

/// The first thing in `text` that looks like a version: "1.2", "v20.1.0", "29.1.3,".
fn version_in(text: &str) -> String {
    text.split_whitespace()
        .map(|word| word.trim_start_matches('v').trim_matches(|c: char| !c.is_ascii_alphanumeric()))
        .find(|word| word.starts_with(|c: char| c.is_ascii_digit()) && word.contains('.'))
        .unwrap_or("")
        .chars()
        .take(40)
        .collect()
}

/// An add-on on a computer with no pacman.
fn by_program(a: &mut Addon) {
    let Some(program) = PROGRAMS.iter().find(|p| p.id == a.id) else {
        // Mullvad is Castle's own castle-net, on a Linux box alone.
        if cfg!(target_os = "linux") { mullvad(a) } else { a.state = "elsewhere".into() }
        return;
    };
    let (state, at) = program.found(clones::on_path, |file| file.is_file());
    a.state = state.into();
    // Castle's Windows service starts none of these, not even to ask their version.
    let Some(at) = at.filter(|_| !service_paths::as_service()) else { return };
    if program.id == "docker" {
        // It being there is not enough for the Stable: its engine has to answer.
        let docker = clones::docker_state();
        a.running = if docker.is_ready() { "active" } else { "inactive" }.into();
        a.version = docker.version;
        a.detail = docker.detail;
    }
    if a.version.is_empty() && !program.version.is_empty() {
        a.version = run(&at.to_string_lossy(), &[program.version]).map(|said| version_in(&said)).unwrap_or_default();
    }
    if program.id == "tailscale" {
        tailscale(a);
    }
}

impl Addons {
    pub fn new(global: Arc<Global>) -> Self {
        Self { job: Mutex::new(None), global }
    }

    pub fn job(&self) -> Option<Job> {
        self.job.lock().ok().and_then(|j| j.clone())
    }

    /// Every add-on and how it stands on this box. Blocking (it asks pacman and systemd).
    pub fn list(&self) -> Vec<Addon> {
        let linux = cfg!(target_os = "linux");
        let pacman = linux && clones::on_path("pacman");
        CATALOG
            .iter()
            .map(|s| {
                let mut a = Addon {
                    id: s.id.into(),
                    name: s.name.into(),
                    what: s.what.into(),
                    used_by: s.used_by.iter().map(|u| u.to_string()).collect(),
                    place: s.place.into(),
                    installable: s.installable && pacman,
                    link: s.link.into(),
                    note: s.note.into(),
                    ..Addon::default()
                };
                if s.place != "box" {
                    a.state = "elsewhere".into();
                    return a;
                }
                if !pacman {
                    by_program(&mut a);
                    if let Some(service) = s.service.filter(|_| linux && a.state == "installed" && a.running.is_empty()) {
                        a.running = run("systemctl", &["is-active", service]).map(|o| o.trim().to_string()).unwrap_or_default();
                    }
                    return a;
                }
                let versions: Vec<String> = s.packages.iter().filter_map(|p| run("pacman", &["-Q", p]).map(|o| o.trim().to_string()).filter(|o| !o.is_empty())).collect();
                a.state = match (s.packages.len(), versions.len()) {
                    (0, _) => "installed".into(),
                    (n, m) if m == n => "installed".into(),
                    (_, 0) => "missing".into(),
                    _ => "partial".into(),
                };
                a.version = versions.first().and_then(|v| v.split_whitespace().nth(1)).unwrap_or("").to_string();
                if let Some(service) = s.service {
                    a.running = run("systemctl", &["is-active", service]).map(|o| o.trim().to_string()).unwrap_or_default();
                }
                match s.id {
                    "tailscale" => tailscale(&mut a),
                    "mullvad" => mullvad(&mut a),
                    "node" => {
                        a.state = if std::path::Path::new("/home/money24").exists() || run("node", &["--version"]).is_some() { "installed".into() } else { "missing".into() };
                    }
                    _ => {}
                }
                a
            })
            .collect()
    }

    /// Starts installing one add-on through the root helper. One at a time.
    pub fn install(self: &Arc<Self>, id: &str, by: &str) -> Result<Job, String> {
        let spec = CATALOG.iter().find(|s| s.id == id).ok_or("Castle does not know that add-on")?;
        if !spec.installable || !cfg!(target_os = "linux") {
            return Err(format!("{} is not installed from here", spec.name));
        }
        let mut slot = self.job.lock().map_err(|_| "busy")?;
        if slot.as_ref().is_some_and(|j| j.state == "running") {
            return Err("another add-on is being installed: wait for it to finish".into());
        }
        let job = Job { id: id.into(), by: by.into(), state: "running".into(), lines: Vec::new(), started: now_ms(), ended: 0 };
        *slot = Some(job.clone());
        drop(slot);
        self.global.note("addon.install", &format!("{by} asked the box to install {}.", spec.name));
        let me = self.clone();
        let (id, name) = (id.to_string(), spec.name.to_string());
        std::thread::Builder::new().name("addon".into()).spawn(move || me.work(&id, &name)).map_err(|e| e.to_string())?;
        Ok(job)
    }

    fn say(&self, line: &str) {
        if let Ok(mut slot) = self.job.lock() {
            if let Some(job) = slot.as_mut() {
                job.lines.push(line.chars().take(300).collect());
                let extra = job.lines.len().saturating_sub(KEEP_LINES);
                job.lines.drain(..extra);
            }
        }
    }

    fn work(&self, id: &str, name: &str) {
        let outcome = self.talk(id);
        let (state, said) = match outcome {
            Ok(last) if last.starts_with(&format!("result: installed {id}")) => ("installed", format!("{name} is installed.")),
            Ok(last) if last.starts_with(&format!("result: queued {id}")) => ("queued", format!("{name} will be installed in the next update window (06:20).")),
            Ok(last) => ("failed", format!("{name} could not be installed: {}", last.trim_start_matches("result: failed ").trim())),
            Err(why) => ("failed", format!("{name} could not be installed: {why}")),
        };
        if let Ok(mut slot) = self.job.lock() {
            if let Some(job) = slot.as_mut() {
                job.state = state.into();
                job.ended = now_ms();
            }
        }
        self.global.note(&format!("addon.{state}"), &said);
    }

    #[cfg(unix)]
    fn talk(&self, id: &str) -> Result<String, String> {
        use std::os::unix::net::UnixStream;
        let path = std::env::var("CASTLE_ADDONS_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into());
        let mut stream = UnixStream::connect(&path).map_err(|_| "the box's installer is not set up (castle-addons.socket)".to_string())?;
        stream.set_read_timeout(Some(Duration::from_secs(1800))).ok();
        stream.write_all(format!("install {id}\n").as_bytes()).map_err(|_| "the installer did not answer".to_string())?;
        let mut last = String::new();
        for line in BufReader::new(stream).lines() {
            let Ok(line) = line else { break };
            self.say(&line);
            if line.starts_with("result: ") {
                last = line;
            }
        }
        if last.is_empty() { Err("the installer stopped without saying how it went".into()) } else { Ok(last) }
    }

    #[cfg(not(unix))]
    fn talk(&self, _id: &str) -> Result<String, String> {
        Err("add-ons are installed on a Linux box".into())
    }
}

fn tailscale(a: &mut Addon) {
    let Some(out) = run("tailscale", &["status", "--json", "--peers=false"]) else { return };
    let Ok(s) = serde_json::from_str::<serde_json::Value>(&out) else { return };
    let backend = s.get("BackendState").and_then(|v| v.as_str()).unwrap_or("");
    let name = s.pointer("/Self/DNSName").and_then(|v| v.as_str()).unwrap_or("").trim_end_matches('.');
    let user = s.pointer("/Self/UserID").map(|v| v.to_string()).unwrap_or_default();
    let login = s.get("User").and_then(|u| u.get(user.as_str())).and_then(|u| u.get("LoginName")).and_then(|v| v.as_str()).unwrap_or("");
    if backend == "Running" {
        a.signed_in = login.to_string();
        a.detail = format!("The box is {name} on your tailnet.");
    } else {
        a.detail = format!("Tailscale says: {backend}. Signing the box in to Tailscale is done at the box for now (tailscale login).");
    }
}

fn mullvad(a: &mut Addon) {
    let t = downloads::tunnel();
    if !t.available {
        a.state = "missing".into();
        a.detail = "castle-net is not running on the box.".into();
        return;
    }
    if t.set_up {
        a.signed_in = format!("device \u{201c}{}\u{201d}", t.device_name);
    }
    a.detail = if t.up {
        format!("Connected in {}{}.", t.location, if t.quantum { ", quantum-resistant" } else { "" })
    } else if t.set_up {
        "Signed in, not connected.".into()
    } else {
        "Not signed in: sign in with your account number.".into()
    };
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn without_pacman_an_add_on_is_here_when_its_program_is() {
        let of = |id: &str| PROGRAMS.iter().find(|p| p.id == id).unwrap();
        assert_eq!(of("ffmpeg").found(|n| n == "ffmpeg", |_| false), ("installed", Some("ffmpeg".into())));
        assert_eq!(of("ffmpeg").found(|_| false, |_| false), ("missing", None));
        // Found where its installer put it, on Windows only.
        assert_eq!(of("docker").found(|_| false, |_| true).0, if cfg!(windows) { "installed" } else { "missing" });
        // Some of its programs; or no use for it on this kind of computer.
        assert_eq!(of("screen").found(|n| n == "labwc", |_| false).0, if cfg!(target_os = "linux") { "partial" } else { "elsewhere" });
    }

    #[test]
    fn every_add_on_of_the_box_can_be_told_without_pacman() {
        for spec in CATALOG.iter().filter(|s| s.place == "box" && s.id != "mullvad") {
            assert!(PROGRAMS.iter().any(|p| p.id == spec.id), "{}", spec.id);
        }
    }

    #[test]
    fn versions_are_read_from_what_programs_say() {
        assert_eq!(version_in("ffmpeg version 7.1-essentials Copyright"), "7.1-essentials");
        assert_eq!(version_in("v22.11.0\n"), "22.11.0");
        assert_eq!(version_in("Docker version 29.1.3, build f52814d"), "29.1.3");
        assert_eq!(version_in("Android Debug Bridge version 1.0.41"), "1.0.41");
        assert_eq!(version_in("no version here"), "");
    }
}

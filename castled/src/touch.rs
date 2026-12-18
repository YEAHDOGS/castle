//! Hands on the box: anything a person does to the computer itself, told within a second.
//!
//! Every second the box looks at what is plugged into it and writes what changed to the global
//! log (group `touch`), which rings the owner's phone:
//!
//! - every USB device plugged in or pulled out, with its maker, model, serial and what it is
//!   (a keyboard, a drive, a network adapter...). A device the lockdown blocked says so;
//! - the network cable going out and coming back, from the port's own count of link changes,
//!   so a pull shorter than a second is still seen;
//! - the router at the other end of the cable changing (the box moved to another network, or
//!   a device put between it and the router);
//! - a screen plugged into the box, a keyboard or other input that is not USB (PS/2), a disk
//!   that is not USB (opened case, SATA), the case's intrusion switch where the board has one;
//! - the box's clock being moved (to make the log lie about when things happened).
//!
//! What was plugged in or pulled out while Castle was not running (the box off or restarting)
//! is told when it starts again: what it saw last is kept beside the global log.
//!
//! Reading these is reading files under /sys and /proc that every account may read; nothing is
//! changed. The power button, the boot seal (what changed on the disks while the box was off)
//! and LAN knocks come from the journal instead (global.rs).

use std::{
    collections::{BTreeMap, BTreeSet},
    path::{Path, PathBuf},
    time::{Duration, Instant, SystemTime, UNIX_EPOCH},
};

use serde::{Deserialize, Serialize};

/// How often the box looks.
pub const LOOK_EVERY: Duration = Duration::from_secs(1);
/// The router is read this often (it comes from the ARP table, which moves slower).
const ROUTER_EVERY: u32 = 5;
/// A clock moved by more than this between two looks was moved by someone (or NTP's first
/// sync after a cold start, which the detail says).
const CLOCK_JUMP_MS: i64 = 30_000;
const STATE_FILE: &str = "touch-state.json";

fn now_ms() -> u64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_millis() as u64).unwrap_or(0)
}

/// What is plugged in and how the cable is, at one moment.
#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Seen {
    #[serde(default)]
    pub boot: String,
    /// USB devices by port ("3-4"): a line that says what it is.
    #[serde(default)]
    pub usb: BTreeMap<String, Usb>,
    /// Physical network ports: (link changes since boot, cable in).
    #[serde(default)]
    pub links: BTreeMap<String, (u64, bool)>,
    /// Screen connectors with a screen on them.
    #[serde(default)]
    pub screens: BTreeSet<String>,
    /// Inputs that are not USB (PS/2 keyboards and mice), by "name @ phys".
    #[serde(default)]
    pub inputs: BTreeSet<String>,
    /// Disks that are not USB, by "model, size".
    #[serde(default)]
    pub disks: BTreeSet<String>,
    /// Case intrusion switches that are set.
    #[serde(default)]
    pub intrusion: BTreeSet<String>,
    /// "192.168.1.1 02:00:00:00:00:01"; None when not known.
    #[serde(default)]
    pub router: Option<String>,
}

#[derive(Serialize, Deserialize, Default, Clone, Debug, PartialEq)]
pub struct Usb {
    pub id: String,
    pub what: String,
    pub blocked: bool,
}

fn read(p: &Path) -> String {
    std::fs::read_to_string(p).map(|s| s.trim().to_string()).unwrap_or_default()
}

fn dirs(p: &Path) -> Vec<(String, PathBuf)> {
    let mut out: Vec<(String, PathBuf)> = std::fs::read_dir(p)
        .map(|rd| rd.flatten().map(|e| (e.file_name().to_string_lossy().into_owned(), e.path())).collect())
        .unwrap_or_default();
    out.sort();
    out
}

/// What a USB device is, from its interfaces' classes, in a person's words.
pub fn usb_kind(classes: &[(u8, u8)]) -> &'static str {
    // (class, protocol). HID protocol 1 = keyboard, 2 = mouse.
    if classes.iter().any(|&(c, p)| c == 0x03 && p == 1) {
        return "keyboard";
    }
    if classes.iter().any(|&(c, _)| c == 0x08) {
        return "drive";
    }
    if classes.iter().any(|&(c, _)| c == 0x02 || c == 0x0a || c == 0xe0) {
        return "network adapter or modem";
    }
    if classes.iter().any(|&(c, p)| c == 0x03 && p == 2) {
        return "mouse";
    }
    if classes.iter().any(|&(c, _)| c == 0x03) {
        return "input device";
    }
    if classes.iter().any(|&(c, _)| c == 0x0e) {
        return "camera";
    }
    if classes.iter().any(|&(c, _)| c == 0x06) {
        return "phone or camera";
    }
    if classes.iter().any(|&(c, _)| c == 0x01) {
        return "sound device";
    }
    if classes.iter().any(|&(c, _)| c == 0x09) {
        return "hub";
    }
    if classes.iter().any(|&(c, _)| c == 0xe0 || c == 0xef) {
        return "wireless device";
    }
    "device"
}

fn hex(s: &str) -> u8 {
    u8::from_str_radix(s.trim(), 16).unwrap_or(0)
}

fn usb_devices(sys: &Path) -> BTreeMap<String, Usb> {
    let mut out = BTreeMap::new();
    for (name, path) in dirs(&sys.join("bus/usb/devices")) {
        // Root hubs (usb1) and interfaces (3-4:1.0) are not devices someone plugs in.
        if name.starts_with("usb") || name.contains(':') {
            continue;
        }
        let vendor = read(&path.join("idVendor"));
        let product = read(&path.join("idProduct"));
        if vendor.is_empty() {
            continue;
        }
        let mut classes = Vec::new();
        for (iface, ipath) in dirs(&path) {
            if iface.starts_with(&format!("{name}:")) {
                classes.push((hex(&read(&ipath.join("bInterfaceClass"))), hex(&read(&ipath.join("bInterfaceProtocol")))));
            }
        }
        if classes.is_empty() {
            // Not yet set up, or blocked before its interfaces were read: the device's own class.
            classes.push((hex(&read(&path.join("bDeviceClass"))), hex(&read(&path.join("bDeviceProtocol")))));
        }
        let maker = read(&path.join("manufacturer"));
        let model = read(&path.join("product"));
        let serial = read(&path.join("serial"));
        let named = [maker.as_str(), model.as_str()].iter().filter(|s| !s.is_empty()).cloned().collect::<Vec<_>>().join(" ");
        let kind = usb_kind(&classes);
        let mut what = if named.is_empty() { format!("a USB {kind}") } else { format!("a USB {kind}, {named}") };
        what.push_str(&format!(" ({vendor}:{product}"));
        if !serial.is_empty() {
            what.push_str(&format!(", serial {serial}"));
        }
        what.push(')');
        out.insert(name, Usb { id: format!("{vendor}:{product}:{serial}"), what, blocked: read(&path.join("authorized")) == "0" });
    }
    out
}

fn links(sys: &Path) -> BTreeMap<String, (u64, bool)> {
    let mut out = BTreeMap::new();
    for (name, path) in dirs(&sys.join("class/net")) {
        // Only ports with hardware behind them (not lo, docker0, tailscale0).
        if !path.join("device").exists() {
            continue;
        }
        let changes = read(&path.join("carrier_changes")).parse().unwrap_or(0);
        // carrier cannot be read on a port that is down: that is no cable.
        let up = read(&path.join("carrier")) == "1";
        out.insert(name, (changes, up));
    }
    out
}

fn screens(sys: &Path) -> BTreeSet<String> {
    dirs(&sys.join("class/drm"))
        .into_iter()
        .filter(|(name, path)| name.contains('-') && read(&path.join("status")) == "connected")
        .map(|(name, _)| name.split_once('-').map(|(_, c)| c.to_string()).unwrap_or(name))
        .collect()
}

fn inputs(sys: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (name, path) in dirs(&sys.join("class/input")) {
        if !name.starts_with("input") {
            continue;
        }
        let phys = read(&path.join("phys"));
        let real = std::fs::canonicalize(&path).map(|p| p.display().to_string()).unwrap_or_default();
        if phys.contains("usb") || real.contains("/usb") {
            continue; // USB devices are told as USB
        }
        let named = read(&path.join("name"));
        // Only keyboards and mice on the PS/2 port (serio): the board's own buttons, its
        // speaker and the sound card's jacks are always there and say nothing about a person.
        if phys.starts_with("isa0060") || real.contains("/serio") {
            out.insert(format!("{named} @ {phys}"));
        }
    }
    out
}

fn disks(sys: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (name, path) in dirs(&sys.join("block")) {
        if ["loop", "ram", "zram", "dm-", "md", "nbd", "sr", "fd"].iter().any(|p| name.starts_with(p)) {
            continue;
        }
        let real = std::fs::canonicalize(&path).map(|p| p.display().to_string()).unwrap_or_default();
        if real.contains("/usb") || real.contains("/virtual/") {
            continue;
        }
        let model = read(&path.join("device/model"));
        let sectors: u64 = read(&path.join("size")).parse().unwrap_or(0);
        out.insert(format!("{}, {} GB", if model.is_empty() { name.as_str() } else { model.as_str() }, sectors * 512 / 1_000_000_000));
    }
    out
}

fn intrusion(sys: &Path) -> BTreeSet<String> {
    let mut out = BTreeSet::new();
    for (name, path) in dirs(&sys.join("class/hwmon")) {
        for (file, fpath) in dirs(&path) {
            if file.starts_with("intrusion") && file.ends_with("_alarm") && read(&fpath) == "1" {
                out.insert(format!("{name}/{file}"));
            }
        }
    }
    out
}

/// The default route's gateway and its hardware address, from /proc/net/route and /proc/net/arp.
pub fn router(route: &str, arp: &str) -> Option<String> {
    let gw = route.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 2 && f[1] == "00000000" && f[2] != "00000000").then(|| f[2].to_string())
    })?;
    let n = u32::from_str_radix(&gw, 16).ok()?;
    let ip = format!("{}.{}.{}.{}", n & 0xff, (n >> 8) & 0xff, (n >> 16) & 0xff, n >> 24);
    let mac = arp.lines().skip(1).find_map(|l| {
        let f: Vec<&str> = l.split_whitespace().collect();
        (f.len() > 3 && f[0] == ip && f[2] == "0x2").then(|| f[3].to_string())
    })?;
    Some(format!("{ip} {mac}"))
}

/// Everything at once. `sys` is /sys (a test folder in tests).
pub fn look(sys: &Path, proc_net: Option<&Path>, boot: &str) -> Seen {
    Seen {
        boot: boot.to_string(),
        usb: usb_devices(sys),
        links: links(sys),
        screens: screens(sys),
        inputs: inputs(sys),
        disks: disks(sys),
        intrusion: intrusion(sys),
        router: proc_net.and_then(|p| router(&read(&p.join("route")), &read(&p.join("arp")))),
    }
}

/// What changed between two looks, as global log entries (action, detail). `off`: the looks
/// are from two different boots, or Castle was not running between them.
pub fn changes(old: &Seen, new: &Seen, off: bool) -> Vec<(&'static str, String)> {
    let mut out = Vec::new();
    let when = if off { " while Castle was not watching (the box was off or restarting)" } else { "" };
    for (port, dev) in &old.usb {
        if new.usb.get(port).is_none_or(|d| d.id != dev.id) {
            out.push(("touch.usb-out", format!("Pulled out of the box{when}: {} on USB port {port}.", dev.what)));
        }
    }
    for (port, dev) in &new.usb {
        if old.usb.get(port).is_none_or(|d| d.id != dev.id) {
            let action = if dev.what.starts_with("a USB keyboard") { "touch.keyboard-in" } else { "touch.usb-in" };
            let blocked = if dev.blocked { " Blocked: the lockdown is on, so it does nothing." } else { "" };
            out.push((action, format!("Plugged into the box{when}: {} on USB port {port}.{blocked}", dev.what)));
        }
    }
    for (port, (count, up)) in &new.links {
        let Some((was_count, was_up)) = old.links.get(port) else { continue };
        let moved = if off { 0 } else { count.saturating_sub(*was_count) };
        if *up && !*was_up {
            out.push(("touch.cable-in", format!("The network cable is back in the box ({port}){when}.")));
        } else if !*up && *was_up {
            out.push(("touch.cable-out", format!("The network cable came out of the box ({port}){when}.")));
        } else if *up && moved >= 2 {
            out.push(("touch.cable-blip", format!("The network cable was pulled and put back within a second ({port}, {} link changes).", moved)));
        } else if !*up && moved >= 2 {
            out.push(("touch.cable-blip", format!("The cable was put in and pulled out again within a second ({port}).")));
        }
    }
    if let (Some(was), Some(now)) = (&old.router, &new.router) {
        if was != now {
            out.push(("touch.router-changed", format!("The box's router changed{when}: was {was}, now {now}. The cable may go to another network now, or a device sits between the box and the router.")));
        }
    }
    for s in new.screens.difference(&old.screens) {
        out.push(("touch.screen-in", format!("A screen was plugged into the box{when} ({s}).")));
    }
    for s in old.screens.difference(&new.screens) {
        out.push(("touch.screen-out", format!("A screen was unplugged from the box{when} ({s}).")));
    }
    for i in new.inputs.difference(&old.inputs) {
        out.push(("touch.keyboard-in", format!("A keyboard or mouse appeared on the box's PS/2 port{when}: {i}.")));
    }
    for d in new.disks.difference(&old.disks) {
        out.push(("touch.disk-in", format!("A disk appeared inside the box{when}: {d}. Someone may have opened the case.")));
    }
    for d in old.disks.difference(&new.disks) {
        out.push(("touch.disk-out", format!("A disk inside the box is gone{when}: {d}.")));
    }
    for i in new.intrusion.difference(&old.intrusion) {
        out.push(("touch.case-opened", format!("The box's case was opened ({i}).")));
    }
    out
}

/// The watcher: what it saw last, and the clocks it compares.
pub struct Watch {
    sys: PathBuf,
    proc_net: PathBuf,
    file: PathBuf,
    seen: Option<Seen>,
    ticks: u32,
    clocks: (Instant, u64),
}

impl Watch {
    /// `dir` is the box's private security folder (beside the global log).
    pub fn new(dir: &Path) -> Self {
        Self { sys: "/sys".into(), proc_net: "/proc/net".into(), file: dir.join(STATE_FILE), seen: None, ticks: 0, clocks: (Instant::now(), now_ms()) }
    }

    /// One look. Returns the entries to write. Blocking (reads small files).
    pub fn tick(&mut self, boot: &str) -> Vec<(&'static str, String)> {
        if !cfg!(target_os = "linux") {
            return Vec::new();
        }
        let mut out = Vec::new();
        // The clock: wall time should move as much as the monotonic clock did.
        let (then, then_wall) = self.clocks;
        let (now, wall) = (Instant::now(), now_ms());
        let drift = wall as i64 - then_wall as i64 - now.duration_since(then).as_millis() as i64;
        if self.seen.is_some() && drift.abs() > CLOCK_JUMP_MS {
            let fmt = |ms: u64| chrono::DateTime::<chrono::Local>::from(UNIX_EPOCH + Duration::from_millis(ms)).format("%b %-d %H:%M:%S").to_string();
            out.push(("touch.clock-changed", format!("The box's clock was moved {} by {}: from {} to {}.", if drift > 0 { "forward" } else { "back" }, crate::global::span(drift.unsigned_abs()), fmt(then_wall + now.duration_since(then).as_millis() as u64), fmt(wall))));
        }
        self.clocks = (now, wall);

        let router_now = self.ticks % ROUTER_EVERY == 0;
        self.ticks = self.ticks.wrapping_add(1);
        let mut new = look(&self.sys, router_now.then_some(self.proc_net.as_path()), boot);
        let first = self.seen.is_none();
        let old = match self.seen.take() {
            Some(s) => s,
            None => std::fs::read_to_string(&self.file).ok().and_then(|t| serde_json::from_str(&t).ok()).unwrap_or_else(|| new.clone()),
        };
        if !router_now {
            new.router = old.router.clone();
        }
        // The router can be briefly unknown (ARP entry expiring): keep the last one known.
        if new.router.is_none() {
            new.router = old.router.clone();
        }
        out.extend(changes(&old, &new, first));
        if first || old != new {
            if let Ok(text) = serde_json::to_string(&new) {
                let tmp = self.file.with_extension("json.tmp");
                if std::fs::write(&tmp, text).and_then(|()| std::fs::rename(&tmp, &self.file)).is_err() {
                    eprintln!("[castled] could not keep what is plugged into the box");
                }
            }
        }
        self.seen = Some(new);
        out
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn usb(id: &str, what: &str) -> Usb {
        Usb { id: id.into(), what: what.into(), blocked: false }
    }

    #[test]
    fn kinds_read_like_a_person_says_them() {
        assert_eq!(usb_kind(&[(0x03, 1), (0x03, 2)]), "keyboard");
        assert_eq!(usb_kind(&[(0x08, 0x50)]), "drive");
        assert_eq!(usb_kind(&[(0x02, 0), (0x0a, 0)]), "network adapter or modem");
        assert_eq!(usb_kind(&[(0x06, 1), (0xff, 0)]), "phone or camera");
        assert_eq!(usb_kind(&[(0xff, 0)]), "device");
    }

    #[test]
    fn plugging_and_pulling_are_told() {
        let mut a = Seen::default();
        a.usb.insert("4-3".into(), usb("1058:25a3:X", "a USB drive, WD"));
        let mut b = a.clone();
        b.usb.insert("1-2".into(), usb("046d:c31c:", "a USB keyboard, Logitech"));
        let got = changes(&a, &b, false);
        assert_eq!(got.len(), 1);
        assert_eq!(got[0].0, "touch.keyboard-in");
        let back = changes(&b, &a, false);
        assert_eq!(back[0].0, "touch.usb-out");
        // Another device on the same port: out and in.
        let mut c = a.clone();
        c.usb.insert("4-3".into(), usb("1234:5678:Y", "a USB drive, Other"));
        let swapped: Vec<_> = changes(&a, &c, false).into_iter().map(|c| c.0).collect();
        assert_eq!(swapped, ["touch.usb-out", "touch.usb-in"]);
        assert!(changes(&a, &c, true)[1].1.contains("while Castle was not watching"));
    }

    #[test]
    fn a_blip_shorter_than_a_look_is_seen() {
        let mut a = Seen::default();
        a.links.insert("enp30s0".into(), (2, true));
        let mut b = a.clone();
        b.links.insert("enp30s0".into(), (4, true));
        assert_eq!(changes(&a, &b, false)[0].0, "touch.cable-blip");
        b.links.insert("enp30s0".into(), (3, false));
        assert_eq!(changes(&a, &b, false)[0].0, "touch.cable-out");
        assert_eq!(changes(&b, &a, false)[0].0, "touch.cable-in");
        // A new boot counts from zero: no blip from that.
        let mut c = a.clone();
        c.links.insert("enp30s0".into(), (0, true));
        assert!(changes(&a, &c, true).is_empty());
    }

    #[test]
    fn the_router_is_read_from_proc() {
        let route = "Iface\tDestination\tGateway \tFlags\tRefCnt\tUse\tMetric\tMask\nenp30s0\t00000000\t0101A8C0\t0003\t0\t0\t100\t00000000\nenp30s0\t0001A8C0\t00000000\t0001\t0\t0\t100\t00FFFFFF\n";
        let arp = "IP address       HW type     Flags       HW address            Mask     Device\n192.168.1.1      0x1         0x2         02:00:00:00:00:01     *        enp30s0\n";
        assert_eq!(router(route, arp).as_deref(), Some("192.168.1.1 02:00:00:00:00:01"));
        assert_eq!(router(route, "IP address HW type Flags HW address Mask Device\n"), None);
        let mut a = Seen { router: router(route, arp), ..Default::default() };
        let b = a.clone();
        a.router = Some("192.168.1.1 de:ad:be:ef:00:01".into());
        assert_eq!(changes(&a, &b, false)[0].0, "touch.router-changed");
    }

    // USB interface folders have a colon in their name, which Windows does not allow.
    #[cfg(unix)]
    #[test]
    fn a_fake_sys_is_read() {
        let dir = std::env::temp_dir().join(format!("castle-touch-{}", std::process::id()));
        let dev = dir.join("bus/usb/devices/3-4");
        std::fs::create_dir_all(dev.join("3-4:1.0")).unwrap();
        std::fs::write(dev.join("idVendor"), "22b8\n").unwrap();
        std::fs::write(dev.join("idProduct"), "2e81\n").unwrap();
        std::fs::write(dev.join("manufacturer"), "motorola\n").unwrap();
        std::fs::write(dev.join("product"), "moto g\n").unwrap();
        std::fs::write(dev.join("authorized"), "0\n").unwrap();
        std::fs::write(dev.join("3-4:1.0/bInterfaceClass"), "06\n").unwrap();
        std::fs::write(dev.join("3-4:1.0/bInterfaceProtocol"), "01\n").unwrap();
        std::fs::create_dir_all(dir.join("bus/usb/devices/usb3")).unwrap();
        let drm = dir.join("class/drm/card0-HDMI-A-1");
        std::fs::create_dir_all(&drm).unwrap();
        std::fs::write(drm.join("status"), "connected\n").unwrap();
        let seen = look(&dir, None, "b");
        let _ = std::fs::remove_dir_all(&dir);
        let d = &seen.usb["3-4"];
        assert!(d.blocked);
        assert_eq!(d.what, "a USB phone or camera, motorola moto g (22b8:2e81)");
        assert_eq!(seen.usb.len(), 1);
        assert!(seen.screens.contains("HDMI-A-1"));
    }
}

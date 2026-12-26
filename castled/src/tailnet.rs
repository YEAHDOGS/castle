//! Who is calling, as Tailscale says, for sign-ins that come over the tailnet.
//!
//! The box is published with `tailscale serve`, which hands calls on from 127.0.0.1 with the
//! caller's tailnet address in X-Forwarded-For. For a sign-in, the box does not take the
//! caller's word for who it is: it asks tailscaled itself (`tailscale whois`), which knows
//! which Tailscale account each tailnet address belongs to.
//!
//! Two rules. With a name and password (main.rs, session_signin): an admin signs in over the
//! tailnet only from a device on the box owner's own Tailscale account. With nothing typed
//! (main.rs, session_tailnet; `owner_device` here): a device on the box owner's own Tailscale
//! account is the Owner. The owner chose this on 2026-12-14 ("no passwords"): their Tailscale
//! account, with its own sign-in and device keys, is the proof.
//! Members (family on the owner's tailnet, or with the box shared to their own account) may
//! come from any Tailscale account the box can see, with their own password.
//!
//! A local process on the box could write X-Forwarded-For itself; then it only names some
//! tailnet device's account, and the password is still needed. A box with no Tailscale
//! answers None everywhere and nothing here applies.

use std::{
    net::{IpAddr, SocketAddr},
    sync::Mutex,
    time::{Duration, Instant},
};

use axum::http::HeaderMap;

use crate::access;

const BOX_LOGIN_FRESH: Duration = Duration::from_secs(600);

static BOX_LOGIN: Mutex<Option<(Instant, String)>> = Mutex::new(None);

/// The tailnet address a call came from, when it came through `tailscale serve`.
pub fn caller(peer: SocketAddr, headers: &HeaderMap) -> Option<IpAddr> {
    if !peer.ip().is_loopback() {
        return None;
    }
    let forwarded = headers.get("x-forwarded-for")?.to_str().ok()?;
    let ip: IpAddr = forwarded.rsplit(',').next()?.trim().parse().ok()?;
    in_tailnet(ip).then_some(ip)
}

/// 100.64.0.0/10 or fd7a:115c:a1e0::/48: the addresses Tailscale gives out.
pub fn in_tailnet(ip: IpAddr) -> bool {
    match ip {
        IpAddr::V4(v4) => {
            let o = v4.octets();
            o[0] == 100 && (o[1] & 0xc0) == 64
        }
        IpAddr::V6(v6) => {
            let s = v6.segments();
            s[0] == 0xfd7a && s[1] == 0x115c && s[2] == 0xa1e0
        }
    }
}

/// The Tailscale command line: on Windows where its installer puts it, since a service started
/// before Tailscale was installed does not have it on its PATH.
fn tailscale_program() -> String {
    #[cfg(windows)]
    {
        let base = std::env::var_os("ProgramFiles").map(std::path::PathBuf::from).unwrap_or_else(|| std::path::PathBuf::from(r"C:\Program Files"));
        let exe = base.join("Tailscale").join("tailscale.exe");
        if exe.is_file() {
            return exe.to_string_lossy().into_owned();
        }
    }
    "tailscale".to_string()
}

fn tailscale(args: &[&str]) -> Result<serde_json::Value, String> {
    let mut cmd = access::quiet(&tailscale_program());
    cmd.args(args);
    let (out, err) = access::run_bounded(cmd)?;
    serde_json::from_str(&out).map_err(|_| {
        let said = err.lines().next().unwrap_or("").trim();
        if said.is_empty() { "Tailscale did not answer".to_string() } else { format!("Tailscale said: {said}") }
    })
}

/// The Tailscale account a tailnet address belongs to (a login, such as name@example.com).
pub fn whois(ip: IpAddr) -> Result<String, String> {
    let said = tailscale(&["whois", "--json", &ip.to_string()])?;
    let login = said.pointer("/UserProfile/LoginName").and_then(|v| v.as_str()).unwrap_or("");
    if login.is_empty() {
        return Err("Tailscale could not say whose device this is".into());
    }
    Ok(login.to_string())
}

/// The Tailscale account the box itself is signed in to.
pub fn box_login() -> Result<String, String> {
    if let Ok(cached) = BOX_LOGIN.lock() {
        if let Some((at, login)) = cached.as_ref() {
            if at.elapsed() < BOX_LOGIN_FRESH {
                return Ok(login.clone());
            }
        }
    }
    let status = tailscale(&["status", "--json"])?;
    let user = status.pointer("/Self/UserID").map(|v| v.to_string()).unwrap_or_default();
    let login = status.get("User").and_then(|u| u.get(user.as_str())).and_then(|u| u.get("LoginName")).and_then(|v| v.as_str()).unwrap_or("").to_string();
    if login.is_empty() {
        return Err("the box could not read its own Tailscale account".into());
    }
    if let Ok(mut cached) = BOX_LOGIN.lock() {
        *cached = Some((Instant::now(), login.clone()));
    }
    Ok(login)
}

/// Whether someone may sign in from `ip`: Ok(login) when yes, Err(why) when not.
pub fn may_sign_in(ip: IpAddr, admin: bool) -> Result<String, String> {
    let login = whois(ip)?;
    if !admin {
        return Ok(login);
    }
    let owner = box_login()?;
    if login.eq_ignore_ascii_case(&owner) {
        Ok(login)
    } else {
        Err("this device is not signed in to Tailscale as the box's owner, so the Owner cannot sign in from it".into())
    }
}

/// Whether the box's owner may come in from the tailnet address `ip` with nothing typed: the
/// call must have come through tailscaled itself (`opened_by_tailscaled`), and Tailscale must say
/// the device is signed in to the same Tailscale account as the box. Ok(login) when yes.
///
/// This is the way in when castle.dogs.red is down: the device is already proven by Tailscale
/// (its own sign-in, its own keys), so no Castle password is asked. Only the Owner comes in
/// this way; anyone else signs in through their Castle account.
pub fn owner_device(peer: SocketAddr, ip: IpAddr) -> Result<String, String> {
    if !opened_by_tailscaled(peer) {
        return Err("this call did not come through Tailscale".into());
    }
    let login = whois(ip)?;
    let owner = box_login()?;
    if login.eq_ignore_ascii_case(&owner) {
        Ok(login)
    } else {
        Err(format!("this device is on Tailscale as {login}, not as the box owner's account"))
    }
}

/// How Tailscale carries the device at `ip` to the box right now, for the network test log
/// (netlog.rs). None when Tailscale does not answer or does not know the device.
pub fn path_of(ip: IpAddr) -> Option<serde_json::Value> {
    path_in(&tailscale(&["status", "--json"]).ok()?, ip)
}

/// `path_of`, from Tailscale's own status. `kind` is "direct" (device to box, nothing between),
/// "peer-relay" (through another device of the tailnet) or "relay" (through one of Tailscale's
/// relays, named in `relay`). `endpoint` is the address the device is reached at when direct:
/// the public address of the network it is on. The status layout is not a documented contract,
/// so every field is optional and a missing one is left blank.
fn path_in(status: &serde_json::Value, ip: IpAddr) -> Option<serde_json::Value> {
    let address = ip.to_string();
    let peer = status.get("Peer")?.as_object()?.values().find(|peer| {
        peer.get("TailscaleIPs").and_then(|ips| ips.as_array()).is_some_and(|ips| ips.iter().any(|at| at.as_str() == Some(address.as_str())))
    })?;
    let text = |name: &str| peer.get(name).and_then(|v| v.as_str()).unwrap_or("");
    let kind = match (text("CurAddr"), text("PeerRelay")) {
        ("", "") => "relay",
        ("", _) => "peer-relay",
        _ => "direct",
    };
    Some(serde_json::json!({ "kind": kind, "relay": text("Relay"), "endpoint": text("CurAddr"), "device": text("HostName"), "os": text("OS") }))
}

/// How long an owner device found by `owner_device_seen` is taken as one without asking again.
const OWNER_SEEN_FRESH: Duration = Duration::from_secs(60);
const MOST_SEEN: usize = 32;

static OWNERS_SEEN: Mutex<Vec<(IpAddr, Instant, String)>> = Mutex::new(Vec::new());

/// `owner_device`, remembered for a minute per address: an app's page makes many calls, and
/// each would otherwise ask tailscaled. The connection is still checked every time.
pub fn owner_device_seen(peer: SocketAddr, ip: IpAddr) -> Result<String, String> {
    if !opened_by_tailscaled(peer) {
        return Err("this call did not come through Tailscale".into());
    }
    if let Ok(seen) = OWNERS_SEEN.lock() {
        if let Some((_, _, login)) = seen.iter().find(|(at, when, _)| *at == ip && when.elapsed() < OWNER_SEEN_FRESH) {
            return Ok(login.clone());
        }
    }
    let login = owner_device(peer, ip)?;
    if let Ok(mut seen) = OWNERS_SEEN.lock() {
        seen.retain(|(at, when, _)| *at != ip && when.elapsed() < OWNER_SEEN_FRESH);
        if seen.len() >= MOST_SEEN {
            seen.remove(0);
        }
        seen.push((ip, Instant::now(), login.clone()));
    }
    Ok(login)
}

/// Whether the loopback connection from `peer` was opened by tailscaled. On Linux: by root (on
/// the box only tailscaled runs as root and calls Castle), read from /proc/net/tcp. On Windows:
/// by the program `%ProgramFiles%\Tailscale\tailscaled.exe` (a folder only administrators can
/// change), found from the connection's owning process (`windows_owner`). So a call another local
/// program makes (which could write any X-Forwarded-For it likes) is not taken for a tailnet
/// device. Elsewhere nothing can be told, and the answer is no.
pub fn opened_by_tailscaled(peer: SocketAddr) -> bool {
    if !peer.ip().is_loopback() {
        return false;
    }
    #[cfg(windows)]
    {
        windows_owner::is_tailscaled(peer)
    }
    #[cfg(not(windows))]
    {
        let mut uids = Vec::new();
        for table in ["/proc/net/tcp", "/proc/net/tcp6"] {
            if let Ok(text) = std::fs::read_to_string(table) {
                uids.extend(uids_on_port(&text, peer.port()));
            }
        }
        !uids.is_empty() && uids.iter().all(|&uid| uid == 0)
    }
}

/// The owners (uid) of the sockets in a /proc/net/tcp table whose own end is on loopback `port`.
#[cfg_attr(windows, allow(dead_code))]
fn uids_on_port(table: &str, port: u16) -> Vec<u32> {
    table
        .lines()
        .skip(1)
        .filter_map(|line| {
            let fields: Vec<&str> = line.split_whitespace().collect();
            let local = fields.get(1)?;
            let (addr, hex_port) = local.split_once(':')?;
            if u16::from_str_radix(hex_port, 16).ok()? != port || !loopback_hex(addr) {
                return None;
            }
            fields.get(7)?.parse().ok()
        })
        .collect()
}

/// 127.x.x.x as /proc writes it (little-endian hex), or ::1 and ::ffff:127.x.x.x.
#[cfg_attr(windows, allow(dead_code))]
fn loopback_hex(addr: &str) -> bool {
    match addr.len() {
        8 => addr.ends_with("7F"),
        32 => addr == "00000000000000000000000001000000" || (addr.starts_with("0000000000000000FFFF0000") && addr.ends_with("7F")),
        _ => false,
    }
}

/// Which program holds the other end of a loopback connection, on Windows (tcp_owner.rs).
#[cfg_attr(not(windows), allow(dead_code))]
mod windows_owner {
    /// Whether `path` is Tailscale's own service program.
    pub fn is_tailscaled_path(path: &str, program_files: &str) -> bool {
        let want = format!("{}\\Tailscale\\tailscaled.exe", program_files.trim_end_matches('\\'));
        path.eq_ignore_ascii_case(&want)
    }

    #[cfg(windows)]
    pub fn is_tailscaled(peer: std::net::SocketAddr) -> bool {
        let pids = crate::tcp_owner::loopback_pids(peer);
        let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
        !pids.is_empty() && pids.iter().all(|&pid| crate::tcp_owner::image(pid).is_some_and(|p| is_tailscaled_path(&p, &program_files)))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_tailscales_own_program_is_tailscaled() {
        assert!(windows_owner::is_tailscaled_path(r"C:\PROGRAM FILES\Tailscale\tailscaled.exe", r"C:\Program Files"));
        assert!(!windows_owner::is_tailscaled_path(r"C:\Users\x\Tailscale\tailscaled.exe", r"C:\Program Files"));
        assert!(!windows_owner::is_tailscaled_path(r"C:\Program Files\Tailscale\tailscale.exe", r"C:\Program Files\"));
    }

    #[test]
    fn only_a_call_through_tailscale_serve_names_a_tailnet_caller() {
        let mut headers = HeaderMap::new();
        headers.insert("x-forwarded-for", "203.0.113.9, 100.94.137.44".parse().unwrap());
        let local: SocketAddr = "127.0.0.1:5000".parse().unwrap();
        let outside: SocketAddr = "192.168.1.129:5000".parse().unwrap();
        assert_eq!(caller(local, &headers), Some("100.94.137.44".parse().unwrap()));
        assert_eq!(caller(outside, &headers), None, "a header from another machine is not believed");
        headers.insert("x-forwarded-for", "192.168.1.50".parse().unwrap());
        assert_eq!(caller(local, &headers), None, "not a tailnet address");
        assert!(in_tailnet("fd7a:115c:a1e0::f239:1523".parse().unwrap()));
        assert!(!in_tailnet("100.128.0.1".parse().unwrap()));
    }

    #[test]
    fn only_root_sockets_on_loopback_count_as_tailscaled() {
        let table = "  sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid  timeout inode\n\
   0: 0100007F:D431 0100007F:2253 01 00000000:00000000 00:00000000 00000000     0        0 1 1\n\
   1: 0100007F:D432 0100007F:2253 01 00000000:00000000 00:00000000 00000000   970        0 2 1\n\
   2: 2115007E:D433 0100007F:2253 01 00000000:00000000 00:00000000 00000000     0        0 3 1\n";
        assert_eq!(uids_on_port(table, 0xD431), vec![0], "tailscaled's own socket");
        assert_eq!(uids_on_port(table, 0xD432), vec![970], "another program's socket");
        assert!(uids_on_port(table, 0xD433).is_empty(), "not on loopback");
        assert!(loopback_hex("0000000000000000FFFF00000100007F"));
        assert!(!opened_by_tailscaled("192.168.1.5:5000".parse().unwrap()));
    }

    #[test]
    fn a_devices_path_is_direct_or_through_a_relay_as_tailscale_says() {
        let status = serde_json::json!({ "Peer": {
            "nodekey:a": { "TailscaleIPs": ["100.94.137.44", "fd7a:115c:a1e0::1"], "CurAddr": "203.0.113.9:41641", "Relay": "dfw", "HostName": "phone", "OS": "android" },
            "nodekey:b": { "TailscaleIPs": ["100.94.137.45"], "CurAddr": "", "Relay": "mia" },
            "nodekey:c": { "TailscaleIPs": ["100.94.137.46"], "CurAddr": "", "PeerRelay": "198.51.100.7:40000:vni:1", "Relay": "mia" },
        } });
        let path = |ip: &str| path_in(&status, ip.parse().unwrap());
        let direct = path("100.94.137.44").unwrap();
        assert_eq!((direct["kind"].as_str(), direct["endpoint"].as_str(), direct["os"].as_str()), (Some("direct"), Some("203.0.113.9:41641"), Some("android")));
        assert_eq!(path("fd7a:115c:a1e0::1").unwrap()["kind"], "direct");
        let relayed = path("100.94.137.45").unwrap();
        assert_eq!((relayed["kind"].as_str(), relayed["relay"].as_str(), relayed["device"].as_str()), (Some("relay"), Some("mia"), Some("")));
        assert_eq!(path("100.94.137.46").unwrap()["kind"], "peer-relay");
        assert_eq!(path("100.94.137.99"), None, "a device Tailscale does not know");
        assert_eq!(path_in(&serde_json::json!({}), "100.94.137.44".parse().unwrap()), None);
    }
}

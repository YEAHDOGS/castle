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

/// Which program holds the other end of a loopback connection, on Windows (iphlpapi's TCP
/// table with owning process ids, then the process's own path). No crate: the API directly.
#[cfg_attr(not(windows), allow(dead_code))]
mod windows_owner {
    use std::net::SocketAddr;

    /// A MIB_TCPROW_OWNER_PID: state, local address, local port, remote address, remote port, pid.
    const ROW4: usize = 24;
    /// A MIB_TCP6ROW_OWNER_PID: local address (16), scope, port, remote address (16), scope, port,
    /// state, pid.
    const ROW6: usize = 56;

    fn word(b: &[u8], at: usize) -> Option<u32> {
        Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
    }

    /// The ports in these tables are in network order in the low 16 bits.
    fn port_of(dw: u32) -> u16 {
        u16::from_be((dw & 0xffff) as u16)
    }

    /// The pids of IPv4 rows whose local end is 127.x.x.x:`port`, from a MIB_TCPTABLE_OWNER_PID.
    pub fn pids4(table: &[u8], port: u16) -> Vec<u32> {
        let count = word(table, 0).unwrap_or(0) as usize;
        (0..count)
            .filter_map(|i| {
                let row = table.get(4 + i * ROW4..4 + (i + 1) * ROW4)?;
                let local = word(row, 4)?.to_le_bytes();
                (local[0] == 127 && port_of(word(row, 8)?) == port).then(|| word(row, 20)).flatten()
            })
            .collect()
    }

    /// The same for IPv6 rows (::1, or ::ffff:127.x.x.x), from a MIB_TCP6TABLE_OWNER_PID.
    pub fn pids6(table: &[u8], port: u16) -> Vec<u32> {
        let count = word(table, 0).unwrap_or(0) as usize;
        (0..count)
            .filter_map(|i| {
                let row = table.get(4 + i * ROW6..4 + (i + 1) * ROW6)?;
                let addr: [u8; 16] = row.get(0..16)?.try_into().ok()?;
                let ip = std::net::Ipv6Addr::from(addr);
                let loopback = ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback());
                (loopback && port_of(word(row, 20)?) == port).then(|| word(row, 52)).flatten()
            })
            .collect()
    }

    /// Whether `path` is Tailscale's own service program.
    pub fn is_tailscaled_path(path: &str, program_files: &str) -> bool {
        let want = format!("{}\\Tailscale\\tailscaled.exe", program_files.trim_end_matches('\\'));
        path.eq_ignore_ascii_case(&want)
    }

    #[cfg(windows)]
    pub fn is_tailscaled(peer: SocketAddr) -> bool {
        let pids = if peer.is_ipv4() { table(2).map(|t| pids4(&t, peer.port())) } else { table(23).map(|t| pids6(&t, peer.port())) }.unwrap_or_default();
        let program_files = std::env::var("ProgramFiles").unwrap_or_else(|_| r"C:\Program Files".to_string());
        !pids.is_empty() && pids.iter().all(|&pid| image(pid).is_some_and(|p| is_tailscaled_path(&p, &program_files)))
    }

    #[cfg(windows)]
    #[link(name = "iphlpapi")]
    unsafe extern "system" {
        fn GetExtendedTcpTable(table: *mut u8, size: *mut u32, order: i32, family: u32, class: u32, reserved: u32) -> u32;
    }

    #[cfg(windows)]
    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn OpenProcess(access: u32, inherit: i32, pid: u32) -> *mut std::ffi::c_void;
        fn QueryFullProcessImageNameW(process: *mut std::ffi::c_void, flags: u32, name: *mut u16, size: *mut u32) -> i32;
        // Declared as drives.rs declares it: one signature per foreign function.
        fn CloseHandle(handle: *mut std::ffi::c_void) -> i32;
    }

    /// The whole TCP table with owning pids, for AF_INET (2) or AF_INET6 (23).
    #[cfg(windows)]
    fn table(family: u32) -> Option<Vec<u8>> {
        const TCP_TABLE_OWNER_PID_ALL: u32 = 5;
        let mut size = 0u32;
        for _ in 0..4 {
            let mut buf = vec![0u8; size as usize + 4096];
            size = buf.len() as u32;
            let said = unsafe { GetExtendedTcpTable(buf.as_mut_ptr(), &mut size, 0, family, TCP_TABLE_OWNER_PID_ALL, 0) };
            if said == 0 {
                buf.truncate(size as usize);
                return Some(buf);
            }
            if said != 122 {
                return None; // not ERROR_INSUFFICIENT_BUFFER
            }
        }
        None
    }

    /// The full path of a process's program.
    #[cfg(windows)]
    fn image(pid: u32) -> Option<String> {
        const PROCESS_QUERY_LIMITED_INFORMATION: u32 = 0x1000;
        let handle = unsafe { OpenProcess(PROCESS_QUERY_LIMITED_INFORMATION, 0, pid) };
        if handle.is_null() {
            return None;
        }
        let mut buf = [0u16; 1024];
        let mut len = buf.len() as u32;
        let ok = unsafe { QueryFullProcessImageNameW(handle, 0, buf.as_mut_ptr(), &mut len) };
        unsafe { CloseHandle(handle) };
        (ok != 0).then(|| String::from_utf16_lossy(&buf[..len as usize]))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_tables_name_the_owner_of_a_loopback_port() {
        // Two IPv4 rows: 127.0.0.1:54321 (pid 4242) and 192.168.1.5:54321 (pid 7).
        let mut t = 2u32.to_le_bytes().to_vec();
        for (addr, pid) in [([127u8, 0, 0, 1], 4242u32), ([192, 168, 1, 5], 7)] {
            t.extend_from_slice(&5u32.to_le_bytes()); // state
            t.extend_from_slice(&addr);
            t.extend_from_slice(&(u16::to_be(54321) as u32).to_le_bytes());
            t.extend_from_slice(&[127, 0, 0, 1]);
            t.extend_from_slice(&(u16::to_be(8787) as u32).to_le_bytes());
            t.extend_from_slice(&pid.to_le_bytes());
        }
        assert_eq!(windows_owner::pids4(&t, 54321), vec![4242]);
        assert!(windows_owner::pids4(&t, 8787).is_empty(), "the box's own end is not the caller");
        let mut t6 = 1u32.to_le_bytes().to_vec();
        t6.extend_from_slice(&std::net::Ipv6Addr::LOCALHOST.octets());
        t6.extend_from_slice(&0u32.to_le_bytes());
        t6.extend_from_slice(&(u16::to_be(50000) as u32).to_le_bytes());
        t6.extend_from_slice(&[0u8; 16]);
        t6.extend_from_slice(&0u32.to_le_bytes());
        t6.extend_from_slice(&0u32.to_le_bytes());
        t6.extend_from_slice(&5u32.to_le_bytes());
        t6.extend_from_slice(&99u32.to_le_bytes());
        assert_eq!(windows_owner::pids6(&t6, 50000), vec![99]);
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
}

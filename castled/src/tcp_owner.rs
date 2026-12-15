//! Which program owns a TCP socket on this computer, on Windows: iphlpapi's TCP tables with
//! owning process ids, then the process's own path. No crate: the API directly. Used to tell
//! tailscaled's calls from any other program's (tailnet.rs) and that the DOGS AI port is held by
//! the server castled started (ai.rs).
#![cfg_attr(not(windows), allow(dead_code))]

/// A MIB_TCPROW_OWNER_PID: state, local address, local port, remote address, remote port, pid.
const ROW4: usize = 24;
/// A MIB_TCP6ROW_OWNER_PID: local address (16), scope, port, remote address (16), scope, port,
/// state, pid.
const ROW6: usize = 56;
/// MIB_TCP_STATE_LISTEN.
const LISTEN: u32 = 2;

fn word(b: &[u8], at: usize) -> Option<u32> {
    Some(u32::from_le_bytes(b.get(at..at + 4)?.try_into().ok()?))
}

/// The ports in these tables are in network order in the low 16 bits.
fn port_of(dw: u32) -> u16 {
    u16::from_be((dw & 0xffff) as u16)
}

fn rows(table: &[u8], size: usize) -> impl Iterator<Item = &[u8]> {
    let count = word(table, 0).unwrap_or(0) as usize;
    (0..count).map_while(move |i| table.get(4 + i * size..4 + (i + 1) * size))
}

/// The pids of IPv4 rows whose local end is 127.x.x.x:`port`, from a MIB_TCPTABLE_OWNER_PID.
pub fn pids4(table: &[u8], port: u16) -> Vec<u32> {
    rows(table, ROW4)
        .filter_map(|row| {
            let local = word(row, 4)?.to_le_bytes();
            (local[0] == 127 && port_of(word(row, 8)?) == port).then(|| word(row, 20)).flatten()
        })
        .collect()
}

/// The same for IPv6 rows (::1, or ::ffff:127.x.x.x), from a MIB_TCP6TABLE_OWNER_PID.
pub fn pids6(table: &[u8], port: u16) -> Vec<u32> {
    rows(table, ROW6)
        .filter_map(|row| {
            let addr: [u8; 16] = row.get(0..16)?.try_into().ok()?;
            let ip = std::net::Ipv6Addr::from(addr);
            let loopback = ip.is_loopback() || ip.to_ipv4_mapped().is_some_and(|v4| v4.is_loopback());
            (loopback && port_of(word(row, 20)?) == port).then(|| word(row, 52)).flatten()
        })
        .collect()
}

/// The pids listening on `port` (any local address) in a MIB_TCPTABLE_OWNER_PID.
pub fn listeners4(table: &[u8], port: u16) -> Vec<u32> {
    rows(table, ROW4).filter_map(|row| (word(row, 0)? == LISTEN && port_of(word(row, 8)?) == port).then(|| word(row, 20)).flatten()).collect()
}

/// The same in a MIB_TCP6TABLE_OWNER_PID.
pub fn listeners6(table: &[u8], port: u16) -> Vec<u32> {
    rows(table, ROW6).filter_map(|row| (word(row, 48)? == LISTEN && port_of(word(row, 20)?) == port).then(|| word(row, 52)).flatten()).collect()
}

/// Every pid listening on `port`, IPv4 and IPv6; None when the tables cannot be read.
#[cfg(windows)]
pub fn listening(port: u16) -> Option<Vec<u32>> {
    let mut pids = listeners4(&table(2)?, port);
    pids.extend(listeners6(&table(23)?, port));
    Some(pids)
}

/// The pids holding the loopback end `peer` of a connection.
#[cfg(windows)]
pub fn loopback_pids(peer: std::net::SocketAddr) -> Vec<u32> {
    if peer.is_ipv4() { table(2).map(|t| pids4(&t, peer.port())) } else { table(23).map(|t| pids6(&t, peer.port())) }.unwrap_or_default()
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
pub fn image(pid: u32) -> Option<String> {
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

#[cfg(test)]
mod tests {
    use super::*;

    fn row4(state: u32, local: [u8; 4], port: u16, remote_port: u16, pid: u32) -> Vec<u8> {
        let mut r = state.to_le_bytes().to_vec();
        r.extend_from_slice(&local);
        r.extend_from_slice(&(u16::to_be(port) as u32).to_le_bytes());
        r.extend_from_slice(&[127, 0, 0, 1]);
        r.extend_from_slice(&(u16::to_be(remote_port) as u32).to_le_bytes());
        r.extend_from_slice(&pid.to_le_bytes());
        r
    }

    fn row6(state: u32, local: std::net::Ipv6Addr, port: u16, pid: u32) -> Vec<u8> {
        let mut r = local.octets().to_vec();
        r.extend_from_slice(&0u32.to_le_bytes());
        r.extend_from_slice(&(u16::to_be(port) as u32).to_le_bytes());
        r.extend_from_slice(&[0u8; 16]);
        r.extend_from_slice(&0u32.to_le_bytes());
        r.extend_from_slice(&0u32.to_le_bytes());
        r.extend_from_slice(&state.to_le_bytes());
        r.extend_from_slice(&pid.to_le_bytes());
        r
    }

    fn table_of(rows: &[Vec<u8>]) -> Vec<u8> {
        let mut t = (rows.len() as u32).to_le_bytes().to_vec();
        rows.iter().for_each(|r| t.extend_from_slice(r));
        t
    }

    #[test]
    fn tables_name_the_owner_of_a_loopback_port() {
        // 127.0.0.1:54321 (pid 4242) and 192.168.1.5:54321 (pid 7), both talking to :8787.
        let t = table_of(&[row4(5, [127, 0, 0, 1], 54321, 8787, 4242), row4(5, [192, 168, 1, 5], 54321, 8787, 7)]);
        assert_eq!(pids4(&t, 54321), vec![4242]);
        assert!(pids4(&t, 8787).is_empty(), "the box's own end is not the caller");
        let t6 = table_of(&[row6(5, std::net::Ipv6Addr::LOCALHOST, 50000, 99)]);
        assert_eq!(pids6(&t6, 50000), vec![99]);
    }

    #[test]
    fn only_listening_rows_hold_a_port() {
        // The server listening on 0.0.0.0:8790 (pid 50), a connection it accepted (pid 50), one
        // left in TIME_WAIT (11, pid 0), and a client whose far end is 8790 (pid 60).
        let t = table_of(&[
            row4(LISTEN, [0, 0, 0, 0], 8790, 0, 50),
            row4(5, [127, 0, 0, 1], 8790, 50123, 50),
            row4(11, [127, 0, 0, 1], 8790, 50124, 0),
            row4(5, [127, 0, 0, 1], 50123, 8790, 60),
            row4(LISTEN, [127, 0, 0, 1], 8791, 0, 70),
        ]);
        assert_eq!(listeners4(&t, 8790), vec![50]);
        assert_eq!(listeners4(&t, 8791), vec![70]);
        assert!(listeners4(&t, 50123).is_empty());
        let t6 = table_of(&[row6(LISTEN, std::net::Ipv6Addr::UNSPECIFIED, 8790, 80), row6(5, std::net::Ipv6Addr::LOCALHOST, 8790, 81)]);
        assert_eq!(listeners6(&t6, 8790), vec![80]);
        assert!(listeners4(&[], 8790).is_empty(), "an empty table");
    }
}

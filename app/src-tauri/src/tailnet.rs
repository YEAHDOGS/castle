//! Finding the person's Castle box on their Tailscale network, with nothing typed.
//!
//! Tailscale answers names itself at 100.100.100.100 (MagicDNS) on every device that runs it,
//! phone or computer. Asked "castle" it gives the box's tailnet address, and asked who that
//! address is it gives the box's full name (castle.<tailnet>.ts.net), which the box's HTTPS
//! certificate is for. The full name comes from asking it directly, over UDP; the address from it
//! too, or (Android, whose Tailscale resolver ignores bare names) from the system's lookup.
//!
//! Boxes are named "castle" when they are set up; Tailscale names a second one "castle-1", and
//! so on. The page then asks each address's /api/v1/hello whether it is Castle (lib/tailnet.js).

use std::{
  net::{Ipv4Addr, SocketAddr, UdpSocket},
  time::Duration,
};

/// Tailscale's own resolver, on every device that runs Tailscale.
const QUAD100: &str = "100.100.100.100:53";
const NAMES: [&str; 5] = ["castle", "castle-1", "castle-2", "castle-3", "castle-4"];
const WAIT: Duration = Duration::from_millis(1500);
const TYPE_A: u16 = 1;
const TYPE_PTR: u16 = 12;

#[derive(serde::Serialize, Debug, PartialEq)]
pub struct Found {
  /// https://castle.<tailnet>.ts.net
  url: String,
  /// The name the box has on the tailnet ("castle").
  name: String,
}

/// The Castle boxes Tailscale knows by name. Empty when Tailscale is off on this device.
#[tauri::command]
pub async fn tailnet_find() -> Vec<Found> {
  tauri::async_runtime::spawn_blocking(find).await.unwrap_or_default()
}

fn find() -> Vec<Found> {
  let mut found: Vec<Found> = Vec::new();
  for (n, name) in NAMES.iter().enumerate() {
    let Some(ip) = address_of(name, n as u16 * 2 + 1) else {
      // Tailscale numbers names in order: past the first one missing there are no more.
      if n > 0 { break } else { continue }
    };
    if !in_tailnet(ip) {
      continue;
    }
    let Some(full) = ask(&reverse_name(ip), TYPE_PTR, n as u16 * 2 + 2).and_then(|a| a.into_iter().find_map(Answer::name)) else { continue };
    let full = full.trim_end_matches('.').to_ascii_lowercase();
    if !full.ends_with(".ts.net") || found.iter().any(|f| f.url.ends_with(&full)) {
      continue;
    }
    found.push(Found { url: format!("https://{full}"), name: name.to_string() });
  }
  found
}

/// The tailnet address of a bare name. Tailscale's resolver answers bare names on Windows but
/// not on Android (seen 2026-12-14: an empty answer), where the system's own lookup, which adds
/// the tailnet's search domain, does.
fn address_of(name: &str, id: u16) -> Option<Ipv4Addr> {
  if let Some(ip) = ask(name, TYPE_A, id).and_then(|a| a.into_iter().find_map(Answer::ip)) {
    return Some(ip);
  }
  use std::net::{IpAddr, ToSocketAddrs};
  (name, 443).to_socket_addrs().ok()?.find_map(|a| match a.ip() {
    IpAddr::V4(v4) if in_tailnet(v4) => Some(v4),
    _ => None,
  })
}

/// 100.64.0.0/10: the addresses Tailscale gives out.
fn in_tailnet(ip: Ipv4Addr) -> bool {
  let o = ip.octets();
  o[0] == 100 && (o[1] & 0xc0) == 64
}

fn reverse_name(ip: Ipv4Addr) -> String {
  let o = ip.octets();
  format!("{}.{}.{}.{}.in-addr.arpa", o[3], o[2], o[1], o[0])
}

#[derive(Debug, PartialEq)]
enum Answer {
  Ip(Ipv4Addr),
  Name(String),
  Other,
}

impl Answer {
  fn ip(self) -> Option<Ipv4Addr> {
    if let Answer::Ip(ip) = self { Some(ip) } else { None }
  }
  fn name(self) -> Option<String> {
    if let Answer::Name(n) = self { Some(n) } else { None }
  }
}

fn ask(name: &str, kind: u16, id: u16) -> Option<Vec<Answer>> {
  let server: SocketAddr = QUAD100.parse().ok()?;
  let socket = UdpSocket::bind("0.0.0.0:0").ok()?;
  socket.set_read_timeout(Some(WAIT)).ok()?;
  socket.send_to(&question(name, kind, id), server).ok()?;
  let mut buf = [0u8; 1500];
  let (len, from) = socket.recv_from(&mut buf).ok()?;
  if from != server {
    return None;
  }
  answers(&buf[..len], id)
}

/// A DNS query for `name`, recursion desired.
fn question(name: &str, kind: u16, id: u16) -> Vec<u8> {
  let mut q = Vec::with_capacity(32 + name.len());
  q.extend_from_slice(&id.to_be_bytes());
  q.extend_from_slice(&[0x01, 0x00, 0, 1, 0, 0, 0, 0, 0, 0]);
  for label in name.split('.').filter(|l| !l.is_empty()) {
    q.push(label.len().min(63) as u8);
    q.extend_from_slice(&label.as_bytes()[..label.len().min(63)]);
  }
  q.push(0);
  q.extend_from_slice(&kind.to_be_bytes());
  q.extend_from_slice(&1u16.to_be_bytes());
  q
}

/// The answers in a DNS reply to query `id`, or None when it is not one or says no.
fn answers(msg: &[u8], id: u16) -> Option<Vec<Answer>> {
  if msg.len() < 12 || u16::from_be_bytes([msg[0], msg[1]]) != id || msg[2] & 0x80 == 0 || msg[3] & 0x0f != 0 {
    return None;
  }
  let questions = u16::from_be_bytes([msg[4], msg[5]]);
  let count = u16::from_be_bytes([msg[6], msg[7]]);
  let mut at = 12;
  for _ in 0..questions {
    at = read_name(msg, at)?.1 + 4;
  }
  let mut out = Vec::new();
  for _ in 0..count {
    let (_, after) = read_name(msg, at)?;
    let head = msg.get(after..after + 10)?;
    let kind = u16::from_be_bytes([head[0], head[1]]);
    let len = u16::from_be_bytes([head[8], head[9]]) as usize;
    let data = after + 10;
    let rdata = msg.get(data..data + len)?;
    out.push(match kind {
      TYPE_A if len == 4 => Answer::Ip(Ipv4Addr::new(rdata[0], rdata[1], rdata[2], rdata[3])),
      TYPE_PTR => Answer::Name(read_name(msg, data)?.0),
      _ => Answer::Other,
    });
    at = data + len;
  }
  Some(out)
}

/// The name at `at` (following compression pointers) and where the record goes on after it.
fn read_name(msg: &[u8], mut at: usize) -> Option<(String, usize)> {
  let mut labels: Vec<String> = Vec::new();
  let mut end = None;
  for _ in 0..64 {
    let len = *msg.get(at)? as usize;
    if len == 0 {
      return Some((labels.join("."), end.unwrap_or(at + 1)));
    }
    if len & 0xc0 == 0xc0 {
      let to = ((len & 0x3f) << 8) | *msg.get(at + 1)? as usize;
      end.get_or_insert(at + 2);
      at = to;
      continue;
    }
    labels.push(String::from_utf8_lossy(msg.get(at + 1..at + 1 + len)?).into_owned());
    at += 1 + len;
  }
  None
}

#[cfg(test)]
mod tests {
  use super::*;

  /// What 100.100.100.100 answered on this PC, 2026-12-14, for "castle" and its address.
  fn reply(id: u16, qname: &str, kind: u16, rdata: &[u8]) -> Vec<u8> {
    let mut m = question(qname, kind, id);
    m[2] = 0x81;
    m[3] = 0x80;
    m[7] = 1;
    m.extend_from_slice(&[0xc0, 12]);
    m.extend_from_slice(&kind.to_be_bytes());
    m.extend_from_slice(&[0, 1, 0, 0, 2, 0x58]);
    m.extend_from_slice(&(rdata.len() as u16).to_be_bytes());
    m.extend_from_slice(rdata);
    m
  }

  #[test]
  fn reads_an_address_and_a_full_name() {
    let a = reply(7, "castle", TYPE_A, &[100, 126, 21, 33]);
    assert_eq!(answers(&a, 7), Some(vec![Answer::Ip(Ipv4Addr::new(100, 126, 21, 33))]));
    assert_eq!(answers(&a, 8), None, "an answer to another question");
    let full = question("castle.tail4d7038.ts.net", 0, 0)[12..][..26].to_vec();
    let p = reply(9, &reverse_name(Ipv4Addr::new(100, 126, 21, 33)), TYPE_PTR, &full);
    assert_eq!(answers(&p, 9), Some(vec![Answer::Name("castle.tail4d7038.ts.net".into())]));
  }

  #[test]
  fn a_refusal_is_no_answer() {
    let mut a = reply(3, "castle", TYPE_A, &[100, 126, 21, 33]);
    a[3] = 0x83; // NXDOMAIN
    assert_eq!(answers(&a, 3), None);
  }

  #[test]
  fn only_tailnet_addresses() {
    assert!(in_tailnet(Ipv4Addr::new(100, 126, 21, 33)));
    assert!(!in_tailnet(Ipv4Addr::new(192, 168, 1, 127)));
    assert_eq!(reverse_name(Ipv4Addr::new(100, 126, 21, 33)), "33.21.126.100.in-addr.arpa");
  }

  /// Asks the real Tailscale on this computer. Run by hand: cargo test tailnet -- --ignored
  #[test]
  #[ignore]
  fn finds_the_box_here() {
    let found = find();
    println!("{found:?}");
    assert!(!found.is_empty());
  }
}

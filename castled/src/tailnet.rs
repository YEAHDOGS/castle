//! Who is calling, as Tailscale says, for sign-ins that come over the tailnet.
//!
//! The box is published with `tailscale serve`, which hands calls on from 127.0.0.1 with the
//! caller's tailnet address in X-Forwarded-For. For a sign-in, the box does not take the
//! caller's word for who it is: it asks tailscaled itself (`tailscale whois`), which knows
//! which Tailscale account each tailnet address belongs to.
//!
//! The rule (castled/src/main.rs, session_signin): an admin (the Owner) signs in over the
//! tailnet only from a device on the box owner's own Tailscale account, and still needs their
//! Castle password. So neither a stolen Tailscale login nor a known password is enough alone.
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

fn tailscale(args: &[&str]) -> Result<serde_json::Value, String> {
    let mut cmd = access::quiet("tailscale");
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

#[cfg(test)]
mod tests {
    use super::*;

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
}

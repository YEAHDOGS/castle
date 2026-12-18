//! Lockdown: the Owner closes the box to everyone standing next to it, from the app.
//!
//! The work is done as root by castle-lockdown (os/tools/castle/box/castle-lockdown), on
//! /run/castle/lockdown.sock, which only the castle account can open. Castle only asks: "on",
//! "off" or "status". While it is on: a USB device plugged in does nothing (the ones in now
//! keep working), there is no console sign-in, SSH from the home network is closed, Box >
//! Screen and Terminal are closed, and the power and reboot buttons do nothing. It stays on
//! through a restart. What it did goes to the global log (castle-lockdown's journal lines).

use std::time::Duration;

use serde::Serialize;

const DEFAULT_SOCKET: &str = "/run/castle/lockdown.sock";

#[derive(Serialize, Clone, Debug, Default, PartialEq)]
pub struct Status {
    /// The box has the lockdown helper.
    pub available: bool,
    pub on: bool,
    /// When it was turned on, ms since 1970; 0 when off.
    pub since: u64,
    pub why: String,
}

/// The helper's last line: "result: on <since-seconds>", "result: off", "result: failed (why)".
pub fn parse(last: &str) -> Status {
    let rest = last.trim().trim_start_matches("result: ");
    let mut words = rest.split_whitespace();
    match words.next() {
        Some("on") => Status { available: true, on: true, since: words.next().and_then(|s| s.parse::<u64>().ok()).unwrap_or(0) * 1000, why: String::new() },
        Some("off") => Status { available: true, ..Default::default() },
        _ => Status { available: true, why: rest.trim_start_matches("failed").trim().trim_matches(|c| c == '(' || c == ')').to_string(), ..Default::default() },
    }
}

/// Asks the helper. `ask` is "status", "on <who>" or "off <who>". Blocking.
#[cfg(unix)]
pub fn ask(ask: &str) -> Status {
    use std::io::{BufRead, BufReader, Write};
    use std::os::unix::net::UnixStream;
    let path = std::env::var("CASTLE_LOCKDOWN_SOCKET").unwrap_or_else(|_| DEFAULT_SOCKET.into());
    let Ok(mut stream) = UnixStream::connect(&path) else {
        return Status { why: "This box has no lockdown yet (castle-lockdown.socket).".into(), ..Default::default() };
    };
    stream.set_read_timeout(Some(Duration::from_secs(60))).ok();
    if stream.write_all(format!("{ask}\n").as_bytes()).is_err() {
        return Status { available: true, why: "The lockdown helper did not answer.".into(), ..Default::default() };
    }
    let mut last = String::new();
    for line in BufReader::new(stream).lines() {
        let Ok(line) = line else { break };
        if line.starts_with("result: ") {
            last = line;
        }
    }
    if last.is_empty() { Status { available: true, why: "The lockdown helper stopped without an answer.".into(), ..Default::default() } } else { parse(&last) }
}

#[cfg(not(unix))]
pub fn ask(_ask: &str) -> Status {
    let _ = Duration::ZERO;
    Status { why: "Lockdown is for a Linux box.".into(), ..Default::default() }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_helpers_answers_are_read() {
        assert_eq!(parse("result: on 1797000000"), Status { available: true, on: true, since: 1_797_000_000_000, why: String::new() });
        assert!(!parse("result: off").on);
        assert_eq!(parse("result: failed (not root)").why, "not root");
    }
}

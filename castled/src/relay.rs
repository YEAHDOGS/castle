//! The terminal and the screen, carried between the app and the box.
//!
//! Both live behind a local socket only the `castle` account can open: the terminal is the
//! box's own sign-in prompt (console.rs, `castle-console.socket`); the screen is a desktop
//! that systemd starts when someone connects and stops a minute after the last one leaves
//! (`castle-screen.socket`); the torrents screen is the always-on desktop qBittorrent's
//! window lives on (`castle-torrent.service`, torrents.rs). The daemon does not read or
//! change what passes: it carries bytes, in order, both ways.
//!
//! Over HTTP that is two halves: one long answer the app keeps reading (what the box
//! sends), and short posts (what the app sends). No WebSocket library is needed, and it
//! passes through `tailscale serve` and SSH forwards as it is. What it keeps to:
//!   * Opening one needs an admin (members never reach these routes), and each one belongs
//!     to the device session that opened it: another session cannot read or type into it.
//!   * The keys typed are never written down anywhere (the activity record leaves the
//!     input route out entirely: a password typed at the prompt passes through it).
//!   * The output can be read once. When the device stops reading, the connection to the
//!     box is closed: the terminal hangs up and the screen's viewer is gone.
//!   * A few at a time per kind, and one that was opened but never read is dropped after
//!     half a minute.

use std::{
    collections::HashMap,
    path::PathBuf,
    sync::{Arc, Mutex},
    time::{Duration, Instant},
};

use serde::Serialize;

#[derive(Clone, Copy, PartialEq, Eq, Serialize, Debug)]
#[serde(rename_all = "lowercase")]
pub enum Kind {
    Terminal,
    Screen,
    /// The torrents desktop: qBittorrent's own window (castle-torrent.service).
    Torrents,
}

impl Kind {
    fn most(self) -> usize {
        match self {
            Kind::Terminal => 6,
            Kind::Screen | Kind::Torrents => 3,
        }
    }

    fn name(self) -> &'static str {
        match self {
            Kind::Terminal => "terminal",
            Kind::Screen => "screen",
            Kind::Torrents => "torrents screen",
        }
    }
}

const UNREAD_FOR: Duration = Duration::from_secs(30);
#[cfg(unix)]
const CONNECT_WITHIN: Duration = Duration::from_secs(15);
pub const MAX_INPUT: usize = 256 * 1024;

#[cfg(unix)]
type Reader = tokio::net::unix::OwnedReadHalf;
#[cfg(unix)]
type Writer = tokio::net::unix::OwnedWriteHalf;
#[cfg(not(unix))]
type Reader = tokio::io::Empty;
#[cfg(not(unix))]
type Writer = tokio::io::Sink;

struct Open {
    kind: Kind,
    /// The device session that opened it ("" for the box token).
    owner: String,
    opened: Instant,
    reader: Option<Reader>,
    writer: Arc<tokio::sync::Mutex<Writer>>,
}

pub struct Relays {
    terminal: PathBuf,
    screen: PathBuf,
    torrents: PathBuf,
    open: Mutex<HashMap<String, Open>>,
}

#[derive(Serialize)]
#[serde(rename_all = "camelCase")]
pub struct Availability {
    terminal: bool,
    screen: bool,
    /// The torrents desktop (qBittorrent's window) is running.
    torrents: bool,
    /// Why one or both are missing, in words for the app.
    reason: String,
}

/// Removes the connection when the device stops reading it (the answer is dropped).
pub struct Hangup {
    relays: Arc<Relays>,
    id: String,
}

impl Drop for Hangup {
    fn drop(&mut self) {
        if let Ok(mut open) = self.relays.open.lock() {
            open.remove(&self.id);
        }
    }
}

impl Relays {
    pub fn new(terminal: PathBuf, screen: PathBuf, torrents: PathBuf) -> Self {
        Self { terminal, screen, torrents, open: Mutex::new(HashMap::new()) }
    }

    fn socket(&self, kind: Kind) -> &PathBuf {
        match kind {
            Kind::Terminal => &self.terminal,
            Kind::Screen => &self.screen,
            Kind::Torrents => &self.torrents,
        }
    }

    pub fn availability(&self) -> Availability {
        if !cfg!(target_os = "linux") {
            return Availability { terminal: false, screen: false, torrents: false, reason: "The terminal and the screen are for a Linux box. This box is not running Linux.".into() };
        }
        let terminal = self.terminal.exists();
        let screen = self.screen.exists();
        let reason = match (terminal, screen) {
            (true, true) => String::new(),
            (false, false) => "The box's terminal and screen are not set up yet (castle-console.socket and castle-screen.socket).".into(),
            (true, false) => "The screen is not set up on this box yet (castle-screen.socket).".into(),
            (false, true) => "The terminal is not set up on this box yet (castle-console.socket).".into(),
        };
        Availability { terminal, screen, torrents: self.torrents.exists(), reason }
    }

    /// Connects to the box's terminal or screen for one device session. Answers its id.
    pub async fn open(&self, kind: Kind, owner: &str, id: String) -> Result<String, String> {
        {
            let mut open = self.open.lock().map_err(|_| "busy")?;
            open.retain(|_, o| o.reader.is_none() || o.opened.elapsed() < UNREAD_FOR);
            if open.values().filter(|o| o.kind == kind).count() >= kind.most() {
                return Err(format!("Too many open at once: close a {} first.", kind.name()));
            }
        }
        let (reader, writer) = connect(self.socket(kind), kind).await?;
        let mut open = self.open.lock().map_err(|_| "busy")?;
        open.insert(id.clone(), Open { kind, owner: owner.to_string(), opened: Instant::now(), reader: Some(reader), writer: Arc::new(tokio::sync::Mutex::new(writer)) });
        Ok(id)
    }

    /// What the box sends, for the session that opened it, once. Dropping the guard closes it.
    pub fn take_output(self: &Arc<Self>, id: &str, owner: &str) -> Result<(Reader, Kind, Hangup), String> {
        let mut open = self.open.lock().map_err(|_| "busy")?;
        let entry = open.get_mut(id).filter(|o| o.owner == owner).ok_or("That connection is closed.")?;
        let reader = entry.reader.take().ok_or("That connection is already being read.")?;
        Ok((reader, entry.kind, Hangup { relays: self.clone(), id: id.to_string() }))
    }

    /// Passes what the app sends on to the box.
    pub async fn send(&self, id: &str, owner: &str, bytes: &[u8]) -> Result<(), String> {
        let writer = {
            let open = self.open.lock().map_err(|_| "busy")?;
            open.get(id).filter(|o| o.owner == owner).map(|o| o.writer.clone()).ok_or("That connection is closed.")?
        };
        let mut writer = writer.lock().await;
        tokio::time::timeout(Duration::from_secs(10), tokio::io::AsyncWriteExt::write_all(&mut *writer, bytes))
            .await
            .map_err(|_| "The box stopped taking input.".to_string())?
            .map_err(|_| "That connection is closed.".to_string())
    }

    pub fn close(&self, id: &str, owner: &str) -> Option<Kind> {
        let mut open = self.open.lock().ok()?;
        if open.get(id).is_some_and(|o| o.owner == owner) { open.remove(id).map(|o| o.kind) } else { None }
    }

    /// Whether the torrents desktop is running (its screen's socket is there).
    pub fn availability_torrents(&self) -> bool {
        cfg!(target_os = "linux") && self.torrents.exists()
    }

    /// The device sessions watching this kind right now ("" is the box token).
    pub fn watching(&self, kind: Kind) -> Vec<String> {
        self.open.lock().map(|open| open.values().filter(|o| o.kind == kind).map(|o| o.owner.clone()).collect()).unwrap_or_default()
    }

    /// Ends every connection a device session opened (it signed out or was ended).
    pub fn close_owner(&self, owner: &str) {
        if let Ok(mut open) = self.open.lock() {
            open.retain(|_, o| o.owner != owner);
        }
    }
}

#[cfg(unix)]
async fn connect(path: &PathBuf, kind: Kind) -> Result<(Reader, Writer), String> {
    let stream = tokio::time::timeout(CONNECT_WITHIN, tokio::net::UnixStream::connect(path))
        .await
        .map_err(|_| format!("The box's {} did not answer.", kind.name()))?
        .map_err(|_| format!("The box's {} is not set up or not running.", kind.name()))?;
    Ok(stream.into_split())
}

#[cfg(not(unix))]
async fn connect(_path: &PathBuf, kind: Kind) -> Result<(Reader, Writer), String> {
    Err(format!("The {} is for a Linux box.", kind.name()))
}

#[cfg(all(test, unix))]
mod tests {
    use super::*;
    use tokio::io::{AsyncReadExt, AsyncWriteExt};

    #[tokio::test]
    async fn bytes_pass_both_ways_and_only_for_the_owner() {
        let dir = std::env::temp_dir().join(format!("castled-relay-{}", std::process::id()));
        let _ = std::fs::create_dir_all(&dir);
        let sock = dir.join("t.sock");
        let _ = std::fs::remove_file(&sock);
        let listener = tokio::net::UnixListener::bind(&sock).unwrap();
        // An echo server standing in for the terminal.
        tokio::spawn(async move {
            let (mut s, _) = listener.accept().await.unwrap();
            let mut buf = [0u8; 64];
            let n = s.read(&mut buf).await.unwrap();
            s.write_all(&buf[..n]).await.unwrap();
        });
        let relays = Arc::new(Relays::new(sock.clone(), dir.join("none.sock"), dir.join("none2.sock")));
        let id = relays.open(Kind::Terminal, "me", "abc".into()).await.unwrap();
        assert!(relays.send(&id, "someone else", b"x").await.is_err());
        assert!(relays.take_output(&id, "someone else").is_err());
        relays.send(&id, "me", b"hello").await.unwrap();
        let (mut reader, kind, hangup) = relays.take_output(&id, "me").unwrap();
        assert_eq!(kind, Kind::Terminal);
        assert!(relays.take_output(&id, "me").is_err(), "read once");
        let mut got = [0u8; 5];
        reader.read_exact(&mut got).await.unwrap();
        assert_eq!(&got, b"hello");
        drop(hangup);
        assert!(relays.send(&id, "me", b"x").await.is_err(), "closed when the reader goes");
        assert!(relays.open(Kind::Screen, "me", "def".into()).await.is_err(), "no screen socket");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

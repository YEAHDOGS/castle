//! The uplink: how castle.dogs.red reaches a box paired at castle.dogs.red/pair, with no tunnel
//! program, no DNS record and nothing on the box listening to the internet (notes/self-host.md).
//!
//! The box dials out one WebSocket to `castle.dogs.red/api/door/uplink`, signed with its door
//! secret like its other calls, and keeps it open. castle-edge's BoxUplink object
//! (accounts/edge/uplink.js) sends each request for `castle.dogs.red/<castle>/...` down it,
//! already signed with `X-Castle-Edge`; the box hands it to its own public door on
//! 127.0.0.1:8788 (which checks that signature exactly as for cloudflared) and sends the answer
//! back up. Wire format, both ways, binary messages `[type u8][stream u32 BE][payload]`:
//! OPEN 1 (JSON {m, p, h}), BODY 2, END 3, HEAD 4 (JSON {s, h}), RESET 5, CREDIT 6 (u32).
//! At most WINDOW body bytes per stream are in flight each way until the other side gives
//! CREDIT. Text: `ping` / `pong` every PING_EVERY; `nudge` means someone asked to join.
//!
//! The WebSocket itself is written here (RFC 6455, client side, about 100 lines): reqwest's
//! HTTP/1.1 upgrade gives the connection, and TLS already proves it is castle.dogs.red.

use std::collections::HashMap;
use std::net::SocketAddr;
use std::sync::Arc;
use std::sync::atomic::Ordering;
use std::time::{Duration, Instant};

use futures_util::StreamExt;
use tokio::io::{AsyncRead, AsyncReadExt, AsyncWriteExt};
use tokio::sync::{Semaphore, mpsc};

use super::Door;
use crate::Shared;

pub const WINDOW: usize = 2 * 1024 * 1024;
pub const CHUNK: usize = 256 * 1024;
const MAX_STREAMS: usize = 64;
const MAX_MESSAGE: usize = CHUNK + 64 * 1024 + 5;
const PING_EVERY: Duration = Duration::from_secs(30);
const SILENT_FOR: Duration = Duration::from_secs(75);
const BACKOFF_MIN: Duration = Duration::from_secs(2);
const BACKOFF_MAX: Duration = Duration::from_secs(60);
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);
/// castle.dogs.red answers 429 when this castle has used today's share: knocking again before
/// the next UTC day only spends more of it.
const SPENT: &str = "today's share is used";
const HOP: [&str; 9] = ["connection", "keep-alive", "proxy-connection", "transfer-encoding", "upgrade", "te", "trailer", "host", "content-length"];

pub mod t {
    pub const OPEN: u8 = 1;
    pub const BODY: u8 = 2;
    pub const END: u8 = 3;
    pub const HEAD: u8 = 4;
    pub const RESET: u8 = 5;
    pub const CREDIT: u8 = 6;
}

pub fn frame(kind: u8, stream: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(5 + payload.len());
    out.push(kind);
    out.extend_from_slice(&stream.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

pub fn parse(data: &[u8]) -> Option<(u8, u32, &[u8])> {
    if data.len() < 5 || !(t::OPEN..=t::CREDIT).contains(&data[0]) {
        return None;
    }
    Some((data[0], u32::from_be_bytes([data[1], data[2], data[3], data[4]]), &data[5..]))
}

// ---- The WebSocket, client side (RFC 6455) ----

const OP_CONT: u8 = 0;
const OP_TEXT: u8 = 1;
const OP_BINARY: u8 = 2;
const OP_CLOSE: u8 = 8;
const OP_PING: u8 = 9;
const OP_PONG: u8 = 10;

/// One frame from the client: final, masked (as every client frame must be).
pub fn ws_encode(opcode: u8, payload: &[u8], mask: [u8; 4]) -> Vec<u8> {
    let mut out = Vec::with_capacity(payload.len() + 14);
    out.push(0x80 | opcode);
    match payload.len() {
        n if n < 126 => out.push(0x80 | n as u8),
        n if n <= u16::MAX as usize => {
            out.push(0x80 | 126);
            out.extend_from_slice(&(n as u16).to_be_bytes());
        }
        n => {
            out.push(0x80 | 127);
            out.extend_from_slice(&(n as u64).to_be_bytes());
        }
    }
    out.extend_from_slice(&mask);
    out.extend(payload.iter().enumerate().map(|(i, b)| b ^ mask[i % 4]));
    out
}

/// Reads whole messages; control frames come out as they arrive, between fragments too.
#[derive(Default)]
pub struct WsReader {
    partial: Option<(u8, Vec<u8>)>,
}

impl WsReader {
    pub async fn next<R: AsyncRead + Unpin>(&mut self, r: &mut R) -> std::io::Result<(u8, Vec<u8>)> {
        let bad = |why: &str| std::io::Error::new(std::io::ErrorKind::InvalidData, why.to_string());
        loop {
            let mut head = [0u8; 2];
            r.read_exact(&mut head).await?;
            let fin = head[0] & 0x80 != 0;
            let opcode = head[0] & 0x0f;
            let masked = head[1] & 0x80 != 0;
            let len = match head[1] & 0x7f {
                126 => r.read_u16().await? as usize,
                127 => usize::try_from(r.read_u64().await?).map_err(|_| bad("frame too large"))?,
                n => n as usize,
            };
            let so_far = self.partial.as_ref().map_or(0, |(_, p)| p.len());
            if len + so_far > MAX_MESSAGE {
                return Err(bad("message too large"));
            }
            let mut mask = [0u8; 4];
            if masked {
                r.read_exact(&mut mask).await?;
            }
            let mut payload = vec![0u8; len];
            r.read_exact(&mut payload).await?;
            if masked {
                payload.iter_mut().enumerate().for_each(|(i, b)| *b ^= mask[i % 4]);
            }
            if opcode >= OP_CLOSE {
                return Ok((opcode, payload));
            }
            match (opcode, self.partial.take()) {
                (OP_CONT, Some((first, mut so_far))) => {
                    so_far.extend_from_slice(&payload);
                    if fin {
                        return Ok((first, so_far));
                    }
                    self.partial = Some((first, so_far));
                }
                (OP_CONT, None) => return Err(bad("continuation without a start")),
                (_, Some(_)) => return Err(bad("new message inside a fragmented one")),
                (op, None) if fin => return Ok((op, payload)),
                (op, None) => self.partial = Some((op, payload)),
            }
        }
    }
}

/// Standard base64, padded: only for the 16-byte Sec-WebSocket-Key.
pub fn base64(bytes: &[u8]) -> String {
    const ABC: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";
    let mut out = String::with_capacity(bytes.len().div_ceil(3) * 4);
    for chunk in bytes.chunks(3) {
        let n = (chunk[0] as u32) << 16 | (*chunk.get(1).unwrap_or(&0) as u32) << 8 | *chunk.get(2).unwrap_or(&0) as u32;
        for i in 0..4 {
            if i <= chunk.len() {
                out.push(ABC[(n >> (18 - 6 * i) & 63) as usize] as char);
            } else {
                out.push('=');
            }
        }
    }
    out
}

// ---- The uplink ----

enum Out {
    Text(&'static str),
    Binary(Vec<u8>),
    Pong(Vec<u8>),
    Close,
}

#[derive(serde::Deserialize)]
struct Open {
    m: String,
    p: String,
    #[serde(default)]
    h: Vec<(String, String)>,
}

struct Stream {
    body: Option<mpsc::UnboundedSender<Result<Vec<u8>, std::io::Error>>>,
    credit: Arc<Semaphore>,
    task: tokio::task::AbortHandle,
}

/// Keeps the uplink open while castled runs: reconnects after 2 s, then backs off to a minute.
pub async fn run(st: Shared, mut stopping: tokio::sync::watch::Receiver<bool>) {
    let Some(door) = st.door.clone() else { return };
    if !door.config.uplink {
        return;
    }
    if !st.setup.remote {
        eprintln!("[castled] remote access is off in Castle setup: castle.dogs.red cannot reach this box");
        return;
    }
    let cloud = reqwest::Client::builder()
        .connect_timeout(CONNECT_TIMEOUT)
        .https_only(!door.config.cloud.starts_with("http://127.0.0.1"))
        .build()
        .unwrap_or_default();
    let local = reqwest::Client::builder().redirect(reqwest::redirect::Policy::none()).no_proxy().build().unwrap_or_default();
    let mut backoff = BACKOFF_MIN;
    let mut said_down = false;
    loop {
        if *stopping.borrow() {
            return;
        }
        let began = Instant::now();
        match connect(&cloud, &door).await {
            Ok(socket) => {
                if said_down {
                    eprintln!("[castled] uplink to castle.dogs.red open again");
                } else {
                    eprintln!("[castled] uplink to castle.dogs.red open: {} is reachable", door.config.url);
                }
                said_down = false;
                door.uplinked.store(true, Ordering::Relaxed);
                // Someone may have asked to join while the box was away.
                door.nudge.notify_one();
                let why = carry(&door, &local, socket, &mut stopping).await;
                door.uplinked.store(false, Ordering::Relaxed);
                if *stopping.borrow() {
                    return;
                }
                eprintln!("[castled] uplink closed: {why}");
            }
            Err(why) => {
                if !said_down {
                    eprintln!("[castled] uplink to castle.dogs.red: {why}");
                    said_down = true;
                }
                if why.starts_with(SPENT) {
                    // Until the next UTC day, an hour at most at a time: a box clock a little off,
                    // or a share reset early, costs at most an hour, for about 24 calls a day.
                    let now = std::time::SystemTime::now().duration_since(std::time::UNIX_EPOCH).map(|d| d.as_secs()).unwrap_or(0);
                    let wait = Duration::from_secs((86_400 - now % 86_400 + 120).min(3_600));
                    tokio::select! {
                        _ = tokio::time::sleep(wait) => {}
                        _ = stopped(&mut stopping) => return,
                    }
                    backoff = BACKOFF_MIN;
                    continue;
                }
            }
        }
        if began.elapsed() > BACKOFF_MAX {
            backoff = BACKOFF_MIN;
        }
        tokio::select! {
            _ = tokio::time::sleep(backoff) => {}
            _ = stopped(&mut stopping) => return,
        }
        backoff = (backoff * 2).min(BACKOFF_MAX);
    }
}

async fn stopped(stopping: &mut tokio::sync::watch::Receiver<bool>) {
    let _ = stopping.wait_for(|s| *s).await;
}

async fn connect(cloud: &reqwest::Client, door: &Door) -> Result<reqwest::Upgraded, String> {
    const PATH: &str = "/api/door/uplink";
    let mut nonce = [0u8; 16];
    getrandom::fill(&mut nonce).map_err(|_| "no randomness".to_string())?;
    let mut req = cloud
        .get(format!("{}{PATH}", door.config.cloud))
        .header("Connection", "Upgrade")
        .header("Upgrade", "websocket")
        .header("Sec-WebSocket-Version", "13")
        .header("Sec-WebSocket-Key", base64(&nonce));
    for (name, value) in door.box_signature("GET", PATH, b"") {
        req = req.header(name, value);
    }
    let res = tokio::time::timeout(CONNECT_TIMEOUT, req.send())
        .await
        .map_err(|_| "castle.dogs.red took too long".to_string())?
        .map_err(|_| "castle.dogs.red could not be reached".to_string())?;
    if res.status() != reqwest::StatusCode::SWITCHING_PROTOCOLS {
        let status = res.status();
        let body = res.json::<serde_json::Value>().await.ok();
        // Only the castle's own "today's share is used" (spent: true) means wait; any other 429
        // (slow down, Cloudflare's own) takes the usual backoff.
        if status == reqwest::StatusCode::TOO_MANY_REQUESTS && body.as_ref().and_then(|v| v.get("spent")).and_then(|v| v.as_bool()) == Some(true) {
            return Err(format!("{SPENT}: castle.dogs.red opens again tomorrow (UTC)"));
        }
        let said = body.and_then(|v| v.get("error").and_then(|e| e.as_str()).map(str::to_string));
        return Err(said.map(|e| format!("castle.dogs.red said: {e}")).unwrap_or_else(|| format!("castle.dogs.red said {status}")));
    }
    res.upgrade().await.map_err(|_| "castle.dogs.red did not open the uplink".to_string())
}

/// Carries requests until the socket closes, goes quiet, or castled stops. Returns why it ended.
async fn carry(door: &Arc<Door>, local: &reqwest::Client, socket: reqwest::Upgraded, stopping: &mut tokio::sync::watch::Receiver<bool>) -> String {
    let (mut rd, mut wr) = tokio::io::split(socket);
    let (out, mut out_rx) = mpsc::channel::<Out>(256);
    let writer = tokio::spawn(async move {
        while let Some(o) = out_rx.recv().await {
            let (op, data, last) = match o {
                Out::Text(text) => (OP_TEXT, text.as_bytes().to_vec(), false),
                Out::Binary(data) => (OP_BINARY, data, false),
                Out::Pong(data) => (OP_PONG, data, false),
                Out::Close => (OP_CLOSE, 1000u16.to_be_bytes().to_vec(), true),
            };
            let mut mask = [0u8; 4];
            let _ = getrandom::fill(&mut mask);
            if wr.write_all(&ws_encode(op, &data, mask)).await.is_err() || wr.flush().await.is_err() || last {
                break;
            }
        }
        let _ = wr.shutdown().await;
    });
    let (heard_tx, mut heard) = mpsc::channel::<std::io::Result<(u8, Vec<u8>)>>(16);
    let reader = tokio::spawn(async move {
        let mut ws = WsReader::default();
        loop {
            let got = ws.next(&mut rd).await;
            let failed = got.is_err();
            if heard_tx.send(got).await.is_err() || failed {
                break;
            }
        }
    });
    let (done_tx, mut done) = mpsc::unbounded_channel::<u32>();
    let mut streams: HashMap<u32, Stream> = HashMap::new();
    let mut ping = tokio::time::interval(PING_EVERY);
    let mut last_heard = Instant::now();
    let why = loop {
        tokio::select! {
            _ = stopped(stopping) => {
                let _ = out.send(Out::Close).await;
                break "castled is stopping".to_string();
            }
            _ = ping.tick() => {
                if last_heard.elapsed() > SILENT_FOR {
                    break "castle.dogs.red went quiet".to_string();
                }
                let _ = out.send(Out::Text("ping")).await;
            }
            Some(id) = done.recv() => {
                streams.remove(&id);
            }
            got = heard.recv() => {
                let (op, data) = match got {
                    Some(Ok(message)) => message,
                    Some(Err(e)) => break format!("the connection broke: {e}"),
                    None => break "the connection ended".to_string(),
                };
                last_heard = Instant::now();
                match op {
                    OP_PING => { let _ = out.send(Out::Pong(data)).await; }
                    OP_PONG => {}
                    OP_CLOSE => {
                        let _ = out.send(Out::Close).await;
                        break "castle.dogs.red closed it".to_string();
                    }
                    OP_TEXT => {
                        if data == b"nudge" {
                            door.nudge.notify_one();
                        }
                    }
                    OP_BINARY => on_frame(door, local, &out, &done_tx, &mut streams, &data).await,
                    _ => {}
                }
            }
        }
    };
    for (_, stream) in streams.drain() {
        stream.task.abort();
    }
    reader.abort();
    drop(out);
    let _ = tokio::time::timeout(Duration::from_secs(2), writer).await;
    why
}

async fn on_frame(door: &Arc<Door>, local: &reqwest::Client, out: &mpsc::Sender<Out>, done: &mpsc::UnboundedSender<u32>, streams: &mut HashMap<u32, Stream>, data: &[u8]) {
    let Some((kind, id, payload)) = parse(data) else { return };
    if kind == t::OPEN {
        let open = serde_json::from_slice::<Open>(payload).ok().filter(|o| o.p.starts_with('/'));
        let Some(open) = open.filter(|_| streams.len() < MAX_STREAMS && !streams.contains_key(&id)) else {
            let _ = out.send(Out::Binary(frame(t::RESET, id, b"refused"))).await;
            return;
        };
        let (body_tx, body_rx) = mpsc::unbounded_channel();
        let credit = Arc::new(Semaphore::new(WINDOW));
        let task = tokio::spawn(one_stream(local.clone(), door.config.bind, open, body_rx, credit.clone(), out.clone(), done.clone(), id));
        streams.insert(id, Stream { body: Some(body_tx), credit, task: task.abort_handle() });
        return;
    }
    let Some(stream) = streams.get_mut(&id) else {
        if kind != t::RESET && kind != t::CREDIT {
            let _ = out.send(Out::Binary(frame(t::RESET, id, b"unknown stream"))).await;
        }
        return;
    };
    match kind {
        t::BODY => {
            if payload.len() > CHUNK || stream.body.as_ref().is_none_or(|b| b.send(Ok(payload.to_vec())).is_err()) {
                if let Some(gone) = streams.remove(&id) {
                    gone.task.abort();
                }
                let _ = out.send(Out::Binary(frame(t::RESET, id, b"bad body"))).await;
            }
        }
        t::END => stream.body = None,
        t::CREDIT if payload.len() >= 4 => {
            let n = u32::from_be_bytes([payload[0], payload[1], payload[2], payload[3]]) as usize;
            let room = WINDOW.saturating_sub(stream.credit.available_permits());
            stream.credit.add_permits(n.min(room));
        }
        t::RESET => {
            if let Some(gone) = streams.remove(&id) {
                gone.task.abort();
            }
        }
        _ => {}
    }
}

#[allow(clippy::too_many_arguments)]
async fn one_stream(
    local: reqwest::Client,
    bind: SocketAddr,
    open: Open,
    body: mpsc::UnboundedReceiver<Result<Vec<u8>, std::io::Error>>,
    credit: Arc<Semaphore>,
    out: mpsc::Sender<Out>,
    done: mpsc::UnboundedSender<u32>,
    id: u32,
) {
    if let Err(why) = answer(local, bind, open, body, credit, &out, id).await {
        let _ = out.send(Out::Binary(frame(t::RESET, id, why.as_bytes()))).await;
    }
    let _ = done.send(id);
}

async fn answer(
    local: reqwest::Client,
    bind: SocketAddr,
    open: Open,
    body: mpsc::UnboundedReceiver<Result<Vec<u8>, std::io::Error>>,
    credit: Arc<Semaphore>,
    out: &mpsc::Sender<Out>,
    id: u32,
) -> Result<(), String> {
    let method = reqwest::Method::from_bytes(open.m.as_bytes()).map_err(|_| "bad method".to_string())?;
    let mut req = local.request(method.clone(), format!("http://{bind}{}", open.p));
    let mut length = None;
    for (name, value) in &open.h {
        let lower = name.to_ascii_lowercase();
        if lower == "content-length" {
            length = value.parse::<u64>().ok();
        }
        if HOP.contains(&lower.as_str()) {
            continue;
        }
        req = req.header(name.as_str(), value.as_str());
    }
    if method != reqwest::Method::GET && method != reqwest::Method::HEAD {
        // Each piece taken is credit for castle.dogs.red to send the next.
        let credits = out.clone();
        let pieces = futures_util::stream::unfold(body, move |mut body| {
            let credits = credits.clone();
            async move {
                let piece = body.recv().await?;
                if let Ok(bytes) = &piece {
                    let n = (bytes.len() as u32).to_be_bytes();
                    let _ = credits.send(Out::Binary(frame(t::CREDIT, id, &n))).await;
                }
                Some((piece, body))
            }
        });
        if let Some(n) = length {
            req = req.header(reqwest::header::CONTENT_LENGTH, n);
        }
        req = req.body(reqwest::Body::wrap_stream(pieces));
    }
    let res = req.send().await.map_err(|_| "the box's door did not answer".to_string())?;
    let headers: Vec<(String, String)> =
        res.headers().iter().filter_map(|(name, value)| Some((name.as_str().to_string(), value.to_str().ok()?.to_string()))).collect();
    let head = serde_json::json!({ "s": res.status().as_u16(), "h": headers });
    out.send(Out::Binary(frame(t::HEAD, id, head.to_string().as_bytes()))).await.map_err(|_| "uplink closed".to_string())?;
    let mut answer = res.bytes_stream();
    while let Some(chunk) = answer.next().await {
        let chunk = chunk.map_err(|_| "the answer broke off".to_string())?;
        for piece in chunk.chunks(CHUNK) {
            credit.acquire_many(piece.len() as u32).await.map_err(|_| "closed".to_string())?.forget();
            out.send(Out::Binary(frame(t::BODY, id, piece))).await.map_err(|_| "uplink closed".to_string())?;
        }
    }
    out.send(Out::Binary(frame(t::END, id, &[]))).await.map_err(|_| "uplink closed".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_round_trip() {
        let f = frame(t::HEAD, 0x0102_0304, b"{}");
        assert_eq!(&f[..5], &[4, 1, 2, 3, 4]);
        assert_eq!(parse(&f), Some((t::HEAD, 0x0102_0304, &b"{}"[..])));
        assert_eq!(parse(&[9, 0, 0, 0, 1]), None);
        assert_eq!(parse(&[1, 0, 0]), None);
    }

    #[test]
    fn base64_matches_the_rfc() {
        assert_eq!(base64(b""), "");
        assert_eq!(base64(b"f"), "Zg==");
        assert_eq!(base64(b"fo"), "Zm8=");
        assert_eq!(base64(b"foo"), "Zm9v");
        assert_eq!(base64(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64(&[0u8; 16]).len(), 24);
    }

    /// The same frame bytes a server would send (unmasked), read back through the reader,
    /// fragments and a ping between them included.
    #[tokio::test]
    async fn the_reader_joins_fragments_and_lets_control_frames_through() {
        fn server(fin: bool, op: u8, payload: &[u8]) -> Vec<u8> {
            let mut out = vec![if fin { 0x80 } else { 0 } | op];
            if payload.len() < 126 {
                out.push(payload.len() as u8);
            } else {
                out.push(126);
                out.extend_from_slice(&(payload.len() as u16).to_be_bytes());
            }
            out.extend_from_slice(payload);
            out
        }
        let big = vec![7u8; 300];
        let mut wire = Vec::new();
        wire.extend(server(false, OP_BINARY, b"ab"));
        wire.extend(server(true, OP_PING, b"x"));
        wire.extend(server(true, OP_CONT, b"cd"));
        wire.extend(server(true, OP_TEXT, b"nudge"));
        wire.extend(server(true, OP_BINARY, &big));
        // A client frame (masked) reads the same: the mask is undone.
        wire.extend(ws_encode(OP_TEXT, b"pong", [1, 2, 3, 4]));
        let mut r = &wire[..];
        let mut ws = WsReader::default();
        assert_eq!(ws.next(&mut r).await.unwrap(), (OP_PING, b"x".to_vec()));
        assert_eq!(ws.next(&mut r).await.unwrap(), (OP_BINARY, b"abcd".to_vec()));
        assert_eq!(ws.next(&mut r).await.unwrap(), (OP_TEXT, b"nudge".to_vec()));
        assert_eq!(ws.next(&mut r).await.unwrap(), (OP_BINARY, big));
        assert_eq!(ws.next(&mut r).await.unwrap(), (OP_TEXT, b"pong".to_vec()));
        assert!(ws.next(&mut r).await.is_err(), "the end of the connection");
    }

    /// The box half: an OPEN with a body goes to the door on this computer, credit goes back for
    /// each piece taken, and the answer comes back as HEAD, BODY in pieces of at most CHUNK
    /// (never more than WINDOW before credit), END.
    #[tokio::test]
    async fn a_stream_reaches_the_local_door_and_answers_within_its_window() {
        use axum::{Router, routing::put};
        let app = Router::new().route(
            "/home/echo",
            put(|headers: axum::http::HeaderMap, body: axum::body::Bytes| async move {
                let mut big = body.to_vec();
                big.extend(std::iter::repeat_n(b'x', 3 * 1024 * 1024));
                ([("x-seen", headers.get("x-castle-edge").and_then(|v| v.to_str().ok()).unwrap_or("").to_string())], big)
            }),
        );
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });

        let local = reqwest::Client::builder().no_proxy().build().unwrap();
        let (out, mut sent) = mpsc::channel::<Out>(1024);
        let (done_tx, mut done) = mpsc::unbounded_channel();
        let (body_tx, body_rx) = mpsc::unbounded_channel();
        let credit = Arc::new(Semaphore::new(WINDOW));
        let open = Open {
            m: "PUT".into(),
            p: "/home/echo".into(),
            h: vec![("X-Castle-Edge".into(), "signed".into()), ("Host".into(), "castle.dogs.red".into()), ("Content-Length".into(), "6".into())],
        };
        tokio::spawn(one_stream(local, bind, open, body_rx, credit.clone(), out, done_tx, 9));
        body_tx.send(Ok(b"abc".to_vec())).unwrap();
        body_tx.send(Ok(b"def".to_vec())).unwrap();
        drop(body_tx);

        let mut credits = 0;
        let mut head = None;
        let mut body = Vec::new();
        let mut ended = false;
        while !ended {
            let got = tokio::time::timeout(Duration::from_secs(10), sent.recv()).await.expect("an answer").expect("open");
            let Out::Binary(data) = got else { panic!("only binary frames") };
            let (kind, id, payload) = parse(&data).unwrap();
            assert_eq!(id, 9);
            match kind {
                t::CREDIT => credits += u32::from_be_bytes(payload.try_into().unwrap()),
                t::HEAD => head = Some(serde_json::from_slice::<serde_json::Value>(payload).unwrap()),
                t::BODY => {
                    assert!(payload.len() <= CHUNK);
                    body.extend_from_slice(payload);
                    // The edge gives credit as the phone takes each piece.
                    credit.add_permits(payload.len());
                }
                t::END => ended = true,
                other => panic!("unexpected frame {other}"),
            }
        }
        assert_eq!(credits, 6, "credit for both pieces of the upload");
        let head = head.unwrap();
        assert_eq!(head["s"], 200);
        let seen = head["h"].as_array().unwrap().iter().find(|h| h[0] == "x-seen").unwrap();
        assert_eq!(seen[1], "signed", "the edge's signature reaches the door");
        assert_eq!(body.len(), 6 + 3 * 1024 * 1024);
        assert_eq!(&body[..6], b"abcdef");
        assert_eq!(done.recv().await, Some(9));
    }

    #[tokio::test]
    async fn without_credit_the_box_stops_at_its_window() {
        use axum::{Router, routing::get};
        let app = Router::new().route("/home/film", get(|| async { vec![1u8; 5 * 1024 * 1024] }));
        let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(listener, app).await.unwrap() });
        let (out, mut sent) = mpsc::channel::<Out>(1024);
        let (done_tx, _done) = mpsc::unbounded_channel();
        let (_body_tx, body_rx) = mpsc::unbounded_channel();
        let open = Open { m: "GET".into(), p: "/home/film".into(), h: vec![] };
        tokio::spawn(one_stream(reqwest::Client::builder().no_proxy().build().unwrap(), bind, open, body_rx, Arc::new(Semaphore::new(WINDOW)), out, done_tx, 1));
        let mut body = 0;
        while let Ok(Some(Out::Binary(data))) = tokio::time::timeout(Duration::from_millis(1500), sent.recv()).await {
            let (kind, _, payload) = parse(&data).unwrap();
            assert_ne!(kind, t::END, "the film cannot end without credit");
            if kind == t::BODY {
                body += payload.len();
            }
        }
        assert!(body <= WINDOW && body > WINDOW - CHUNK, "stopped at the window: {body}");
    }

    #[tokio::test]
    async fn a_too_large_message_is_refused() {
        let mut wire = vec![0x82, 127];
        wire.extend_from_slice(&((MAX_MESSAGE as u64) + 1).to_be_bytes());
        let mut r = &wire[..];
        assert!(WsReader::default().next(&mut r).await.is_err());
    }

    /// The whole client against a pretend castle.dogs.red: the signed WebSocket handshake,
    /// a request carried down to the door on this computer and its answer back up, a nudge,
    /// and a clean close when castled stops.
    #[tokio::test]
    async fn the_uplink_carries_a_request_end_to_end() {
        use axum::{Router, routing::get};
        use tokio::io::AsyncWriteExt;
        // The door on this computer.
        let door_app = Router::new().route("/home/hello", get(|| async { "hi from the box" }));
        let door_listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let bind = door_listener.local_addr().unwrap();
        tokio::spawn(async move { axum::serve(door_listener, door_app).await.unwrap() });
        // castle.dogs.red.
        let cloud = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
        let cloud_url = format!("http://{}", cloud.local_addr().unwrap());

        let dir = std::env::temp_dir().join(format!("castle-uplink-{}", crate::random_hex(6)));
        std::fs::create_dir_all(&dir).unwrap();
        let config = super::super::Config {
            name: "home".into(),
            url: "https://castle.dogs.red/home".into(),
            origin: "https://castle.dogs.red".into(),
            bind,
            cloud: cloud_url,
            keys: vec![vec![7u8; 32]],
            apps: None,
            uplink: true,
            owner: None,
            title: None,
        };
        let door = Arc::new(Door::open(config, &dir));

        let edge = tokio::spawn(async move {
            let (mut sock, _) = cloud.accept().await.unwrap();
            let mut head = Vec::new();
            let mut byte = [0u8; 1];
            while !head.ends_with(b"\r\n\r\n") {
                sock.read_exact(&mut byte).await.unwrap();
                head.push(byte[0]);
            }
            let head = String::from_utf8(head).unwrap().to_ascii_lowercase();
            assert!(head.starts_with("get /api/door/uplink http/1.1"), "{head}");
            for needed in ["upgrade: websocket", "sec-websocket-version: 13", "x-castle-name: home", "x-castle-sig: ", "x-castle-time: "] {
                assert!(head.contains(needed), "{needed} in {head}");
            }
            sock.write_all(b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: websocket\r\nConnection: Upgrade\r\nSec-WebSocket-Accept: x\r\n\r\n").await.unwrap();
            let server = |op: u8, payload: &[u8]| {
                let mut out = vec![0x80 | op, payload.len() as u8];
                out.extend_from_slice(payload);
                out
            };
            let open = serde_json::json!({ "m": "GET", "p": "/home/hello", "h": [["x-castle-edge", "signed"]] }).to_string();
            sock.write_all(&server(OP_BINARY, &frame(t::OPEN, 5, open.as_bytes()))).await.unwrap();
            sock.write_all(&server(OP_BINARY, &frame(t::END, 5, &[]))).await.unwrap();
            sock.write_all(&server(OP_TEXT, b"nudge")).await.unwrap();
            let mut ws = WsReader::default();
            let (mut status, mut body, mut ended) = (0, Vec::new(), false);
            while !ended {
                let (op, data) = ws.next(&mut sock).await.unwrap();
                if op != OP_BINARY {
                    continue;
                }
                let (kind, id, payload) = parse(&data).unwrap();
                assert_eq!(id, 5);
                match kind {
                    t::HEAD => status = serde_json::from_slice::<serde_json::Value>(payload).unwrap()["s"].as_u64().unwrap(),
                    t::BODY => body.extend_from_slice(payload),
                    t::END => ended = true,
                    _ => {}
                }
            }
            (status, body)
        });

        let (stop_tx, mut stop_rx) = tokio::sync::watch::channel(false);
        let cloud_client = reqwest::Client::builder().no_proxy().build().unwrap();
        let local = reqwest::Client::builder().no_proxy().build().unwrap();
        let socket = connect(&cloud_client, &door).await.expect("the uplink opens");
        let door2 = door.clone();
        let carrying = tokio::spawn(async move { carry(&door2, &local, socket, &mut stop_rx).await });
        let (status, body) = tokio::time::timeout(Duration::from_secs(10), edge).await.unwrap().unwrap();
        assert_eq!(status, 200);
        assert_eq!(body, b"hi from the box");
        tokio::time::timeout(Duration::from_secs(5), door.nudge.notified()).await.expect("the nudge reaches the door");
        stop_tx.send(true).unwrap();
        let why = tokio::time::timeout(Duration::from_secs(5), carrying).await.unwrap().unwrap();
        assert!(why.contains("stopping") || why.contains("ended") || why.contains("broke"), "{why}");
        let _ = std::fs::remove_dir_all(&dir);
    }
}

//! One game being played: the stage at one end, whoever watches at the other, and the rules
//! between them.
//!
//! What the stage sends is passed on as it is. What is kept of it is only what someone who
//! begins to watch (or comes back after a lost connection) needs to see a picture at once:
//! the pictures since the last one that stands alone.

use std::{
    sync::{Arc, Mutex, MutexGuard},
    time::{Duration, Instant},
};

use axum::body::Bytes;
use tokio::{
    io::{AsyncRead, AsyncReadExt, AsyncWrite, AsyncWriteExt},
    sync::{Notify, mpsc},
};

use super::{
    pace::Pace,
    wire::{self, Act},
};

/// A game nobody watches stops after this long: long enough for a lost connection or a phone
/// put away for a moment.
pub const UNWATCHED_FOR: Duration = Duration::from_secs(60);
/// A game someone watches but nobody plays stops after this long.
pub const IDLE_FOR: Duration = Duration::from_secs(60 * 60);
/// Frames on their way to a player before the line counts as full: about two seconds.
const MOST_WAITING: usize = 400;
/// Longer than the stage's normal quit and desktop cleanup.
#[cfg(not(test))]
const STOP_WITHIN: Duration = Duration::from_secs(20);
#[cfg(test)]
const STOP_WITHIN: Duration = Duration::from_millis(500);

/// Who started which game.
#[derive(Clone)]
pub struct Started {
    pub id: String,
    /// The device session that started it ("" for the box token), and the person.
    pub session: String,
    pub person: String,
    pub system: String,
    pub game: usize,
    pub disc: usize,
    pub title: String,
}

struct Viewer {
    number: u64,
    to: mpsc::Sender<Bytes>,
}

struct Live {
    /// Towards the stage. None once it was told to stop.
    stage: Option<mpsc::UnboundedSender<Vec<u8>>>,
    hello: Bytes,
    state: Bytes,
    /// How to read the pictures, then those since the last that stands alone.
    config: Bytes,
    since_key: Vec<Bytes>,
    stamp: u32,
    viewer: Option<Viewer>,
    viewers: u64,
    unwatched: Option<Instant>,
    pressed: Instant,
    buttons_seen: u32,
    /// The person paused it. `held`: it waits only because nobody watches.
    paused: bool,
    held: bool,
    pace: Pace,
    over: bool,
}

pub struct Session {
    pub started: Started,
    began: Instant,
    live: Mutex<Live>,
    ended: Notify,
    stopping: Notify,
}

const OVER: &str = "That game is over.";

impl Session {
    /// Starts looking after a game whose stage is at the other end of these two. `after` runs
    /// when the stage is gone.
    pub fn begin(
        started: Started, order: Vec<u8>, level: usize, from: impl AsyncRead + Send + Unpin + 'static, mut to: impl AsyncWrite + Send + Unpin + 'static, after: impl FnOnce() + Send + 'static,
    ) -> Arc<Self> {
        let (stage, mut sending) = mpsc::unbounded_channel::<Vec<u8>>();
        let _ = stage.send(wire::frame(wire::START, 0, 0, &order));
        let now = Instant::now();
        let live = Live {
            stage: Some(stage),
            hello: Bytes::new(),
            state: Bytes::new(),
            config: Bytes::new(),
            since_key: Vec::new(),
            stamp: 0,
            viewer: None,
            viewers: 0,
            unwatched: Some(now),
            pressed: now,
            buttons_seen: 0,
            paused: false,
            held: false,
            pace: Pace::new(level, 0),
            over: false,
        };
        let session = Arc::new(Self { started, began: now, live: Mutex::new(live), ended: Notify::new(), stopping: Notify::new() });
        // When the last sender goes, so does the connection's writing half: the stage ends.
        let writer = tokio::spawn(async move {
            while let Some(frame) = sending.recv().await {
                if to.write_all(&frame).await.is_err() {
                    break;
                }
            }
            let _ = to.shutdown().await;
        });
        let reading = session.clone();
        tokio::spawn(async move {
            // Keep reading during a normal quit so the stage can flush its saves and say
            // why it ended. A stuck stage cannot keep the next game waiting forever.
            let deadline = async {
                reading.stopping.notified().await;
                tokio::time::sleep(STOP_WITHIN).await;
            };
            tokio::select! {
                _ = reading.read(from) => {}
                _ = deadline => {
                    let words = br#"{"words":"The game took too long to close. Check its last save."}"#;
                    reading.pass(wire::END, 0, 0, wire::frame(wire::END, 0, 0, words).into());
                }
            }
            writer.abort();
            reading.stop();
            let _ = tokio::task::spawn_blocking(after).await;
            let mut live = reading.live();
            (live.over, live.viewer, live.stage) = (true, None, None);
            drop(live);
            reading.ended.notify_waiters();
        });
        let ticking = Arc::downgrade(&session);
        tokio::spawn(async move {
            loop {
                tokio::time::sleep(Duration::from_secs(1)).await;
                match ticking.upgrade() {
                    Some(session) if !session.over() => session.look(Instant::now()),
                    _ => return,
                }
            }
        });
        session
    }

    fn live(&self) -> MutexGuard<'_, Live> {
        self.live.lock().unwrap_or_else(|broken| broken.into_inner())
    }

    fn now(&self) -> u64 {
        self.began.elapsed().as_millis() as u64
    }

    pub fn over(&self) -> bool {
        self.live().over
    }

    /// Told to stop, and not yet gone.
    pub fn stopping(&self) -> bool {
        let live = self.live();
        live.stage.is_none() && !live.over
    }

    pub fn minutes(&self) -> u64 {
        self.began.elapsed().as_secs() / 60
    }

    /// Resolves when the game is gone and its saves are written.
    pub async fn gone(&self) {
        loop {
            let ended = self.ended.notified();
            tokio::pin!(ended);
            ended.as_mut().enable();
            if self.over() {
                return;
            }
            ended.await;
        }
    }

    pub fn stop_if(&self, id: &str) -> Result<(), &'static str> {
        if self.started.id != id && crate::saves::fingerprint(self.started.id.as_bytes()) != id {
            return Err(OVER);
        }
        self.stop();
        Ok(())
    }

    pub fn stop(&self) {
        if self.live().stage.take().is_some() {
            self.stopping.notify_one();
        }
    }

    /// Ends what nobody watches or plays.
    fn look(&self, now: Instant) {
        let live = self.live();
        let long = |since: Instant, most: Duration| now.saturating_duration_since(since) > most;
        if live.unwatched.is_some_and(|since| long(since, UNWATCHED_FOR)) || long(live.pressed, IDLE_FOR) {
            drop(live);
            self.stop();
        }
    }

    async fn read(&self, mut from: impl AsyncRead + Unpin) {
        loop {
            let mut head = [0u8; wire::HEAD];
            if from.read_exact(&mut head).await.is_err() {
                break;
            }
            let Some((kind, flags, len, stamp)) = wire::head(&head) else { break };
            let mut frame = vec![0u8; wire::HEAD + len];
            frame[..wire::HEAD].copy_from_slice(&head);
            if from.read_exact(&mut frame[wire::HEAD..]).await.is_err() {
                break;
            }
            self.pass(kind, flags, stamp, frame.into());
            if kind == wire::END {
                // The rest of the stage is being taken down: the next game waits for that.
                let mut rest = tokio::io::sink();
                let _ = tokio::time::timeout(Duration::from_secs(5), tokio::io::copy(&mut from, &mut rest)).await;
                return;
            }
        }
        let words = serde_json::json!({ "words": "The castle's game job stopped." }).to_string();
        self.pass(wire::END, 0, 0, wire::frame(wire::END, 0, 0, words.as_bytes()).into());
    }

    /// One frame from the stage, kept as far as needed and sent to whoever watches.
    fn pass(&self, kind: u8, flags: u8, stamp: u32, frame: Bytes) {
        let now = self.now();
        let mut live = self.live();
        let mut goes = true;
        match kind {
            wire::HELLO => live.hello = frame.clone(),
            wire::CONFIG => live.config = frame.clone(),
            // What was only said passes; what is so is told to the next who watches as well.
            wire::STATE => {
                if !frame[wire::HEAD..].windows(6).any(|part| part == b"\"said\"") {
                    live.state = frame.clone();
                }
            }
            wire::PICTURE => {
                let alone = flags & wire::KEY != 0;
                if alone {
                    live.since_key.clear();
                }
                live.since_key.push(frame.clone());
                live.stamp = stamp;
                if live.viewer.is_some() {
                    let (may, level) = live.pace.may_send(stamp, alone, now);
                    live.set_level(level);
                    goes = may;
                }
            }
            wire::SOUND => goes = live.pace.flowing(),
            _ => {}
        }
        if goes {
            live.send(frame, now);
        }
    }

    /// Begins to watch: what comes is the whole of what the app needs, from the first picture.
    /// Whoever watched before no longer does.
    pub fn watch(self: &Arc<Self>, session: &str) -> Result<Watching, &'static str> {
        let mut live = self.live();
        if session != self.started.session || live.over {
            return Err(OVER);
        }
        let (to, frames) = mpsc::channel(MOST_WAITING + 200);
        // Paused only because nobody watched: it goes on now, so there is nothing to say of it.
        let held = std::mem::take(&mut live.held);
        if held {
            live.state = Bytes::new();
        }
        for frame in [&live.hello, &live.state, &live.config].into_iter().chain(&live.since_key).filter(|f| !f.is_empty()) {
            let _ = to.try_send(frame.clone());
        }
        // A page that was loaded again counts its pad states from the start.
        live.buttons_seen = 0;
        if let Some(before) = &live.viewer {
            // Told, so it does not come back and take the line again.
            let words = serde_json::json!({ "words": "This game went on in another window." }).to_string();
            let _ = before.to.try_send(wire::frame(wire::END, 0, 0, words.as_bytes()).into());
            live.tell(wire::PAD, &[]);
        }
        live.viewers += 1;
        let number = live.viewers;
        live.viewer = Some(Viewer { number, to });
        live.unwatched = None;
        let stamp = live.stamp;
        live.pace.begin(stamp);
        if held {
            live.tell(wire::DO, &[Act::Resume as u8]);
        }
        Ok(Watching { frames, session: self.clone(), number })
    }

    fn unwatch(&self, number: u64) {
        let mut live = self.live();
        if live.viewer.as_ref().is_none_or(|viewer| viewer.number != number) {
            return;
        }
        live.viewer = None;
        live.unwatched = Some(Instant::now());
        live.tell(wire::PAD, &[]);
        if !live.paused {
            live.held = true;
            live.tell(wire::DO, &[Act::Pause as u8]);
        }
    }

    /// A post from the player: the picture they have, and what they hold.
    pub fn input(&self, session: &str, body: &[u8]) -> Result<(), &'static str> {
        let now = self.now();
        let (has, pads) = wire::read_post(body).ok_or("That is not a button.")?;
        let mut live = self.live();
        if session != self.started.session || live.stage.is_none() {
            return Err(OVER);
        }
        let level = live.pace.has(has, now);
        live.set_level(level);
        if let Some(newest) = pads.iter().map(|pad| pad.seq).max()
            && newest > live.buttons_seen
        {
            live.buttons_seen = newest;
            live.pressed = Instant::now();
            live.tell(wire::PAD, &body[6..]);
        }
        Ok(())
    }

    pub fn act(&self, session: &str, act: Act) -> Result<(), &'static str> {
        let mut live = self.live();
        if session != self.started.session || live.stage.is_none() {
            return Err(OVER);
        }
        live.pressed = Instant::now();
        match act {
            Act::Pause => live.paused = true,
            Act::Resume => live.paused = false,
            _ => {}
        }
        live.tell(wire::DO, &[act as u8]);
        Ok(())
    }
}

impl Live {
    fn tell(&self, kind: u8, payload: &[u8]) {
        if let Some(stage) = &self.stage {
            let _ = stage.send(wire::frame(kind, 0, 0, payload));
        }
    }

    fn set_level(&mut self, level: Option<usize>) {
        if let Some(level) = level {
            self.tell(wire::LEVEL, &[level as u8]);
        }
    }

    fn send(&mut self, frame: Bytes, now: u64) {
        let Some(viewer) = &self.viewer else { return };
        // A picture that cannot go would leave the next ones unreadable: wait for a fresh one.
        if viewer.to.max_capacity() - viewer.to.capacity() > MOST_WAITING {
            let level = self.pace.full(now);
            self.set_level(level);
        }
        if let Some(viewer) = &self.viewer {
            let _ = viewer.to.try_send(frame);
        }
    }
}

/// What a player reads. Dropped (they left, or the line broke), the game waits for them.
pub struct Watching {
    frames: mpsc::Receiver<Bytes>,
    session: Arc<Session>,
    number: u64,
}

impl Watching {
    /// What is ready, in one piece, so many small frames do not make many small packets.
    pub async fn next(&mut self) -> Option<Bytes> {
        let first = self.frames.recv().await?;
        let Ok(second) = self.frames.try_recv() else { return Some(first) };
        let mut all = first.to_vec();
        all.extend_from_slice(&second);
        while all.len() < 256 * 1024
            && let Ok(more) = self.frames.try_recv()
        {
            all.extend_from_slice(&more);
        }
        Some(all.into())
    }
}

impl Drop for Watching {
    fn drop(&mut self) {
        self.session.unwatch(self.number);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::arcade_stream::wire::{Pad, frame};
    use tokio::io::DuplexStream;

    /// A session whose stage is this test.
    struct Stage {
        session: Arc<Session>,
        wire: DuplexStream,
        saved: Arc<Mutex<u32>>,
    }

    async fn stage() -> Stage {
        let (ours, theirs) = tokio::io::duplex(1 << 20);
        let (from, to) = tokio::io::split(theirs);
        let saved = Arc::new(Mutex::new(0));
        let counting = saved.clone();
        let started = Started { id: "g1".into(), session: "phone".into(), person: "owner".into(), system: "s".into(), game: 0, disc: 0, title: "Test Card".into() };
        let session = Session::begin(started, b"{}".to_vec(), 1, from, to, move || *counting.lock().unwrap() += 1);
        let mut stage = Stage { session, wire: ours, saved };
        assert_eq!(stage.told().await, (wire::START, b"{}".to_vec()));
        stage
    }

    impl Stage {
        async fn told(&mut self) -> (u8, Vec<u8>) {
            let mut head = [0u8; wire::HEAD];
            tokio::time::timeout(Duration::from_secs(5), self.wire.read_exact(&mut head)).await.expect("told in time").expect("still connected");
            let (kind, _, len, _) = wire::head(&head).unwrap();
            let mut payload = vec![0; len];
            self.wire.read_exact(&mut payload).await.unwrap();
            (kind, payload)
        }

        async fn says(&mut self, kind: u8, flags: u8, stamp: u32, payload: &[u8]) {
            self.wire.write_all(&frame(kind, flags, stamp, payload)).await.unwrap();
        }
    }

    /// Reads until `count` frames came: their kinds and first bytes.
    async fn seen(watching: &mut Watching, count: usize) -> Vec<(u8, u8)> {
        let mut out = vec![];
        while out.len() < count {
            let bytes = tokio::time::timeout(Duration::from_secs(5), watching.next()).await.expect("in time").expect("not over");
            let mut at = 0;
            while at < bytes.len() {
                let (kind, _, len, _) = wire::head(bytes[at..at + wire::HEAD].try_into().unwrap()).unwrap();
                out.push((kind, bytes[at + wire::HEAD]));
                at += wire::HEAD + len;
            }
        }
        out
    }

    fn post(seq: u32, buttons: u16) -> Vec<u8> {
        let mut body = vec![1, 0, 0, 0, 0, 1];
        Pad { seq, buttons, sticks: [0; 4] }.write(&mut body);
        body
    }

    #[tokio::test]
    async fn one_who_comes_back_sees_the_picture_at_once() {
        let mut stage = stage().await;
        let mut first = stage.session.watch("phone").unwrap();
        stage.says(wire::HELLO, 0, 0, b"h").await;
        stage.says(wire::CONFIG, 0, 1, b"c").await;
        for (n, key) in [(1, true), (2, false), (3, true), (4, false)] {
            stage.says(wire::PICTURE, key as u8, n, &[n as u8]).await;
        }
        assert_eq!(seen(&mut first, 6).await.len(), 6);
        drop(first);
        assert_eq!(stage.told().await, (wire::PAD, vec![]), "what was held is let go");
        assert_eq!(stage.told().await, (wire::DO, vec![Act::Pause as u8]), "the game waits");
        stage.says(wire::STATE, 0, 5, br#"{"state":"paused"}"#).await;
        while stage.session.live().state.is_empty() {
            tokio::time::sleep(Duration::from_millis(5)).await;
        }

        assert!(stage.session.watch("someone else").is_err());
        let mut again = stage.session.watch("phone").unwrap();
        assert_eq!(stage.told().await, (wire::DO, vec![Act::Resume as u8]));
        assert_eq!(seen(&mut again, 4).await, vec![(wire::HELLO, b'h'), (wire::CONFIG, b'c'), (wire::PICTURE, 3), (wire::PICTURE, 4)], "from the last picture that stands alone");

        // A second place takes the line over; the first leaving later changes nothing.
        let _new = stage.session.watch("phone").unwrap();
        assert_eq!(seen(&mut again, 1).await, vec![(wire::END, b'{')], "and is told so");
        assert!(again.next().await.is_none());
        drop(again);
        assert_eq!(stage.told().await, (wire::PAD, vec![]));
        stage.session.act("phone", Act::Save).unwrap();
        assert_eq!(stage.told().await, (wire::DO, vec![Act::Save as u8]), "and no pause came before it");
    }

    #[tokio::test]
    async fn a_game_the_person_paused_stays_paused() {
        let mut stage = stage().await;
        let mut watching = stage.session.watch("phone").unwrap();
        stage.session.act("phone", Act::Pause).unwrap();
        assert_eq!(stage.told().await, (wire::DO, vec![Act::Pause as u8]));
        stage.says(wire::STATE, 0, 5, b"paused").await;
        assert_eq!(seen(&mut watching, 1).await, vec![(wire::STATE, b'p')]);
        drop(watching);
        assert_eq!(stage.told().await, (wire::PAD, vec![]));
        let mut watching = stage.session.watch("phone").unwrap();
        assert_eq!(seen(&mut watching, 1).await, vec![(wire::STATE, b'p')], "and is told it is");
        stage.session.act("phone", Act::Resume).unwrap();
        assert_eq!(stage.told().await, (wire::DO, vec![Act::Resume as u8]), "resumed by the person, not by watching");
    }

    #[tokio::test]
    async fn only_who_started_it_presses_its_buttons() {
        let mut stage = stage().await;
        let _watching = stage.session.watch("phone").unwrap();
        assert!(stage.session.input("laptop", &post(1, 1)).is_err());
        assert!(stage.session.act("laptop", Act::Save).is_err());
        assert!(stage.session.input("phone", b"QUIT\n").is_err());
        stage.session.input("phone", &post(1, 1)).unwrap();
        stage.session.input("phone", &post(1, 1)).unwrap();
        stage.session.input("phone", &post(2, 0)).unwrap();
        for want in [post(1, 1), post(2, 0)] {
            assert_eq!(stage.told().await, (wire::PAD, want[6..].to_vec()), "each state once");
        }
    }

    #[tokio::test]
    async fn it_ends_when_told_and_the_saves_are_kept_before_the_next() {
        let mut stage = stage().await;
        let mut watching = stage.session.watch("phone").unwrap();
        stage.session.stop();
        assert!(stage.session.stopping());
        assert!(stage.session.input("phone", &post(1, 1)).is_err());
        let mut rest = vec![];
        stage.wire.read_to_end(&mut rest).await.unwrap();
        assert!(rest.is_empty(), "the stage is told by the line closing");
        stage.says(wire::END, 0, 9, b"{}").await;
        drop(stage.wire);
        tokio::time::timeout(Duration::from_secs(5), stage.session.gone()).await.unwrap();
        assert_eq!(*stage.saved.lock().unwrap(), 1);
        assert_eq!(seen(&mut watching, 1).await, vec![(wire::END, b'{')]);
        assert!(watching.next().await.is_none());
        assert!(stage.session.watch("phone").is_err());
    }

    #[tokio::test]
    async fn an_old_stop_cannot_end_a_new_run() {
        let stage = stage().await;
        assert!(stage.session.stop_if("earlier").is_err());
        assert!(!stage.session.stopping());
        stage.session.stop_if(&crate::saves::fingerprint(b"g1")).unwrap();
        assert!(stage.session.stopping());
    }

    #[tokio::test]
    async fn a_stage_that_never_closes_still_releases_the_saves() {
        let mut stage = stage().await;
        let mut watching = stage.session.watch("phone").unwrap();
        stage.session.stop_if("g1").unwrap();
        stage.wire.write_all(&[wire::END]).await.unwrap(); // a frame cut short
        tokio::time::timeout(Duration::from_secs(3), stage.session.gone()).await.unwrap();
        assert_eq!(*stage.saved.lock().unwrap(), 1);
        assert_eq!(seen(&mut watching, 1).await[0].0, wire::END);
        assert!(stage.session.over());
    }

    #[tokio::test]
    async fn a_stage_that_dies_is_said_so() {
        let stage = stage().await;
        let mut watching = stage.session.watch("phone").unwrap();
        drop(stage.wire);
        assert_eq!(seen(&mut watching, 1).await[0].0, wire::END);
        tokio::time::timeout(Duration::from_secs(5), stage.session.gone()).await.unwrap();
    }

    #[tokio::test]
    async fn a_picture_failure_mid_game_still_ends_cleanly_and_records_saves() {
        let mut stage = stage().await;
        let mut watching = stage.session.watch("phone").unwrap();
        stage.says(wire::HELLO, 0, 0, br#"{"width":640,"height":480,"sound":true}"#).await;
        stage.says(wire::STATE, 0, 1, br#"{"state":"playing","words":""}"#).await;
        stage.says(wire::CONFIG, 0, 2, b"c").await;
        stage.says(wire::PICTURE, wire::KEY, 3, b"p").await;
        stage.says(wire::SOUND, 0, 4, b"s").await;
        assert_eq!(seen(&mut watching, 5).await.len(), 5);

        // Encoder stopped mid-session: stage notifies the viewer, closes the game, and sends END.
        stage.says(wire::STATE, 0, 5, br#"{"state":"said","words":"The picture stopped. Closing the game so its save is kept."}"#).await;
        stage.says(wire::END, 0, 6, br#"{"words":"The game's picture stopped on the castle. What the game saved is kept."}"#).await;
        drop(stage.wire);
        let tail = seen(&mut watching, 2).await;
        assert_eq!(tail[0].0, wire::STATE);
        assert_eq!(tail[1].0, wire::END);
        tokio::time::timeout(Duration::from_secs(5), stage.session.gone()).await.unwrap();
        assert_eq!(*stage.saved.lock().unwrap(), 1);
        assert!(stage.session.over());
    }

    #[tokio::test]
    async fn a_game_nobody_watches_or_plays_ends() {
        let stage = stage().await;
        let later = |by: Duration| Instant::now() + by + Duration::from_secs(1);
        let watching = stage.session.watch("phone").unwrap();
        stage.session.look(later(UNWATCHED_FOR));
        assert!(!stage.session.stopping(), "someone watches");
        drop(watching);
        stage.session.look(Instant::now());
        assert!(!stage.session.stopping(), "they may come back");
        stage.session.look(later(UNWATCHED_FOR));
        assert!(stage.session.stopping());

        let stage = self::stage().await;
        let _watching = stage.session.watch("phone").unwrap();
        stage.session.look(later(IDLE_FOR));
        assert!(stage.session.stopping(), "a game left on");
    }

    #[tokio::test]
    async fn a_player_who_stops_reading_gets_a_fresh_start_not_a_backlog() {
        let mut stage = stage().await;
        let mut watching = stage.session.watch("phone").unwrap();
        for n in 1..=2000u32 {
            stage.says(wire::PICTURE, n.is_multiple_of(60) as u8, n * 16, &[0; 100]).await;
        }
        assert_eq!(stage.told().await.0, wire::LEVEL, "a smaller picture is asked for");
        let mut came = 0;
        while let Ok(Some(bytes)) = tokio::time::timeout(Duration::from_millis(200), watching.next()).await {
            came += bytes.len() / (wire::HEAD + 100);
        }
        assert!(came < 200, "{came} pictures were kept for a line that takes none");
    }
}

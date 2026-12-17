//! The bytes that pass between the stage (the job that runs a game, stage.rs), the daemon and
//! the app. Everything is a frame: one byte of kind, one of flags, four of length and four of
//! stamp (both big-endian), then the payload. The stamp is milliseconds since the stage began.
//!
//! The app sends what its player holds as whole states, never as presses: each is the sixteen
//! buttons and four stick positions with a number that only grows, and each post carries the
//! last few again. A post that comes late or twice changes nothing, and a short tap whose post
//! was overtaken still counts. There is nothing else in it: no text, no name, no path.

pub const HEAD: usize = 10;
/// Larger than any picture the encoder makes.
pub const MAX_PAYLOAD: usize = 4 * 1024 * 1024;
/// A frame the picture can start from.
pub const KEY: u8 = 1;

/// From the stage, through the daemon, to the app.
pub const HELLO: u8 = 1; // JSON: the picture's size and the sound's rate
pub const CONFIG: u8 = 2; // how to read the pictures that follow (an avcC record)
pub const PICTURE: u8 = 3; // one H.264 picture
pub const SOUND: u8 = 4; // one Opus packet
pub const STATE: u8 = 5; // JSON: { state, words }
pub const END: u8 = 6; // JSON: { words }
pub const ECHO: u8 = 7; // the number of the newest pad state the game has been given

/// From the daemon to the stage.
pub const START: u8 = 0x21; // JSON: stage::Order
pub const PAD: u8 = 0x22; // pad states, as below
pub const DO: u8 = 0x23; // one byte: an Act
pub const LEVEL: u8 = 0x24; // one byte: an index into LEVELS

/// One thing a player can ask for besides playing.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
#[repr(u8)]
pub enum Act {
    Save = 1,
    Load = 2,
    Pause = 3,
    Resume = 4,
}

impl Act {
    pub fn named(name: &str) -> Option<Self> {
        Some(match name {
            "save" => Act::Save,
            "load" => Act::Load,
            "pause" => Act::Pause,
            "resume" => Act::Resume,
            _ => return None,
        })
    }

    pub fn of(byte: u8) -> Option<Self> {
        [Act::Save, Act::Load, Act::Pause, Act::Resume].into_iter().find(|a| *a as u8 == byte)
    }
}

/// How much the picture may take: thousands of bits a second, and whether it is sent at half
/// its width and height. The best first.
pub const LEVELS: [(u32, bool); 5] = [(8000, false), (5000, false), (3000, false), (1500, true), (700, true)];

#[derive(Debug, PartialEq, Clone)]
pub struct Frame {
    pub kind: u8,
    pub flags: u8,
    pub stamp: u32,
    pub payload: Vec<u8>,
}

pub fn frame(kind: u8, flags: u8, stamp: u32, payload: &[u8]) -> Vec<u8> {
    let mut out = Vec::with_capacity(HEAD + payload.len());
    out.push(kind);
    out.push(flags);
    out.extend_from_slice(&(payload.len() as u32).to_be_bytes());
    out.extend_from_slice(&stamp.to_be_bytes());
    out.extend_from_slice(payload);
    out
}

/// The length and the stamp a frame's first bytes give. None when no frame is that long.
pub fn head(head: &[u8; HEAD]) -> Option<(u8, u8, usize, u32)> {
    let len = u32::from_be_bytes([head[2], head[3], head[4], head[5]]) as usize;
    (len <= MAX_PAYLOAD).then(|| (head[0], head[1], len, u32::from_be_bytes([head[6], head[7], head[8], head[9]])))
}

/// The next frame of a connection. An error: the connection ended, or sent what is no frame.
#[cfg(target_os = "linux")]
pub fn read_frame(from: &mut impl std::io::Read) -> std::io::Result<Frame> {
    let mut first = [0u8; HEAD];
    from.read_exact(&mut first)?;
    let (kind, flags, len, stamp) = head(&first).ok_or(std::io::ErrorKind::InvalidData)?;
    let mut payload = vec![0u8; len];
    from.read_exact(&mut payload)?;
    Ok(Frame { kind, flags, stamp, payload })
}

/// What the player holds: RetroPad buttons, one bit each (B Y Select Start, up down left right,
/// A X L R, L2 R2 L3 R3), and the two sticks (left x, left y, right x, right y).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Default)]
pub struct Pad {
    pub seq: u32,
    pub buttons: u16,
    pub sticks: [i16; 4],
}

pub const PAD_BYTES: usize = 14;
/// The most states one post may carry.
pub const MAX_PADS: usize = 32;
const VERSION: u8 = 1;
/// What an app's post may be: a version, the stamp of the newest picture it has, a count.
pub const MAX_POST: usize = 6 + MAX_PADS * PAD_BYTES;

impl Pad {
    pub fn write(&self, out: &mut Vec<u8>) {
        out.extend_from_slice(&self.seq.to_be_bytes());
        out.extend_from_slice(&self.buttons.to_be_bytes());
        for axis in self.sticks {
            out.extend_from_slice(&axis.to_be_bytes());
        }
    }

    fn read(b: &[u8]) -> Self {
        let axis = |at: usize| i16::from_be_bytes([b[at], b[at + 1]]);
        Pad { seq: u32::from_be_bytes([b[0], b[1], b[2], b[3]]), buttons: u16::from_be_bytes([b[4], b[5]]), sticks: [axis(6), axis(8), axis(10), axis(12)] }
    }
}

/// Pad states one after the other. None when the bytes are not whole states.
pub fn read_pads(bytes: &[u8]) -> Option<Vec<Pad>> {
    (bytes.len() % PAD_BYTES == 0 && bytes.len() <= MAX_PADS * PAD_BYTES).then(|| bytes.chunks_exact(PAD_BYTES).map(Pad::read).collect())
}

/// An app's post: the stamp of the newest picture it has, and its pad states.
pub fn read_post(body: &[u8]) -> Option<(u32, Vec<Pad>)> {
    if body.len() < 6 || body[0] != VERSION || body.len() != 6 + body[5] as usize * PAD_BYTES {
        return None;
    }
    Some((u32::from_be_bytes([body[1], body[2], body[3], body[4]]), read_pads(&body[6..])?))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn frames_say_their_length_and_stamp() {
        let f = frame(PICTURE, KEY, 0x0102_0304, b"abc");
        assert_eq!(&f[..HEAD], &[3, 1, 0, 0, 0, 3, 1, 2, 3, 4]);
        assert_eq!(head(f[..HEAD].try_into().unwrap()), Some((PICTURE, KEY, 3, 0x0102_0304)));
        assert_eq!(head(&[3, 0, 0xff, 0, 0, 0, 0, 0, 0, 0]), None, "no frame is that long");
    }

    /// The same bytes app/src/lib/arcade-stream.test.js makes.
    #[test]
    fn a_post_is_whole_pad_states_and_nothing_else() {
        let body = [1, 0, 0, 1, 0, 1, 0, 0, 0, 7, 0x01, 0x10, 0x7f, 0xff, 0x80, 0x01, 0, 0, 0xff, 0xff];
        let (ack, pads) = read_post(&body).unwrap();
        assert_eq!(ack, 256);
        assert_eq!(pads, vec![Pad { seq: 7, buttons: 0x0110, sticks: [32767, -32767, 0, -1] }]);
        let mut again = Vec::new();
        pads[0].write(&mut again);
        assert_eq!(again, body[6..]);

        assert_eq!(read_post(&[1, 0, 0, 0, 9, 0]), Some((9, vec![])), "an answer with nothing pressed");
        assert!(read_post(&body[..19]).is_none(), "a state cut short");
        assert!(read_post(&[2, 0, 0, 0, 0, 0]).is_none(), "another version");
        assert!(read_post(b"; rm -rf /").is_none());
        let mut many = vec![1, 0, 0, 0, 0, 33];
        many.resize(6 + 33 * PAD_BYTES, 0);
        assert!(read_post(&many).is_none(), "more than a post may carry");
    }

    #[test]
    fn only_the_four_acts_exist() {
        for (name, act) in [("save", Act::Save), ("load", Act::Load), ("pause", Act::Pause), ("resume", Act::Resume)] {
            assert_eq!(Act::named(name), Some(act));
            assert_eq!(Act::of(act as u8), Some(act));
        }
        assert_eq!(Act::named("QUIT"), None);
        assert_eq!(Act::of(0), None);
    }
}

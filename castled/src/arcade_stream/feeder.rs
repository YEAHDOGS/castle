//! Gives a game what the player holds, through RetroArch's own "remote RetroPad": a pad it
//! takes over the network. (The stage has a network of its own with nothing else on it.)
//!
//! RetroArch reads one message a frame and each message is one button or one stick's one way.
//! So what changed is sent one change at a time, buttons first, the next only when the last was
//! read. A short tap is a press and a release that arrive together: each still gets its turn,
//! and the press stands long enough for a game that looks only every other frame.

use std::collections::VecDeque;

use super::wire::Pad;

pub const PORT: u16 = 55400;
/// How long a button stays down at least: two frames, and a little.
const HELD_MS: u64 = 36;
/// More states than this waiting is a line that stalled: what was pressed long ago is dropped.
const MOST_WAITING: usize = 8;

const JOYPAD: i32 = 1;
const ANALOG: i32 = 5;

pub type Message = [u8; 20];

#[derive(Default)]
pub struct Feeder {
    newest: Option<u32>,
    waiting: VecDeque<Pad>,
    /// What the game has been told.
    given: Pad,
    down_since: [u64; 16],
}

/// What to do now.
#[derive(Debug, PartialEq)]
pub enum Next {
    /// Nothing to tell the game.
    Nothing,
    /// A button went down a moment ago; its release waits.
    Wait,
    Send(Message),
}

impl Feeder {
    /// States as the app sent them. Ones already seen change nothing.
    pub fn take(&mut self, pads: &[Pad]) {
        for pad in pads {
            if self.newest.is_some_and(|newest| pad.seq <= newest) {
                continue;
            }
            self.newest = Some(pad.seq);
            match self.waiting.back_mut() {
                // Only the sticks moved since: where they are now is all that counts.
                Some(last) if last.buttons == pad.buttons => *last = *pad,
                _ => self.waiting.push_back(*pad),
            }
        }
        while self.waiting.len() > MOST_WAITING {
            self.waiting.pop_front();
        }
    }

    /// Everything is let go: the player went away. Whoever comes next counts anew.
    pub fn release(&mut self) {
        self.newest = None;
        self.waiting.clear();
        self.waiting.push_back(Pad { seq: self.given.seq, ..Pad::default() });
    }

    /// The number of the newest state the game has in full.
    pub fn seen(&self) -> u32 {
        self.given.seq
    }

    pub fn next(&mut self, now: u64) -> Next {
        while let Some(&want) = self.waiting.front() {
            let changed = want.buttons ^ self.given.buttons;
            if changed != 0 {
                // Presses before releases, so a roll from one button to the next leaves no gap.
                let pressed = changed & want.buttons;
                let button = if pressed != 0 { pressed } else { changed }.trailing_zeros() as usize;
                let down = pressed != 0;
                if down {
                    self.down_since[button] = now;
                } else if now < self.down_since[button] + HELD_MS {
                    return Next::Wait;
                }
                self.given.buttons ^= 1 << button;
                return Next::Send(message(JOYPAD, 0, button as i32, down as u16));
            }
            // The sticks of a state that another already follows are passed over.
            if self.waiting.len() == 1
                && let Some(axis) = (0..4).find(|&a| want.sticks[a] != self.given.sticks[a])
            {
                self.given.sticks[axis] = want.sticks[axis];
                return Next::Send(message(ANALOG, axis as i32 / 2, axis as i32 % 2, want.sticks[axis] as u16));
            }
            self.given.seq = want.seq;
            self.waiting.pop_front();
        }
        Next::Nothing
    }
}

/// RetroArch's `struct remote_message`: port, device, index and id, then the state.
fn message(device: i32, index: i32, id: i32, state: u16) -> Message {
    let mut out = [0u8; 20];
    for (at, value) in [0, device, index, id].into_iter().enumerate() {
        out[at * 4..at * 4 + 4].copy_from_slice(&value.to_ne_bytes());
    }
    out[16..18].copy_from_slice(&state.to_ne_bytes());
    out
}

/// Whether RetroArch has read what was sent to its pad's port, from the system's own table of
/// sockets (/proc/net/udp). None: it is not listening (yet).
pub fn all_read(table: &str) -> Option<bool> {
    let port = format!(":{PORT:04X}");
    table.lines().skip(1).find_map(|line| {
        let mut fields = line.split_whitespace();
        let local = fields.nth(1)?;
        let queues = fields.nth(2)?;
        local.ends_with(&port).then(|| queues.split_once(':').is_some_and(|(_, unread)| unread.bytes().all(|b| b == b'0')))
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pad(seq: u32, buttons: u16, sticks: [i16; 4]) -> Pad {
        Pad { seq, buttons, sticks }
    }

    /// Everything the game is told until nothing is left, as (device, index, id, state).
    fn told(feeder: &mut Feeder, now: &mut u64) -> Vec<(i32, i32, i32, i16)> {
        let mut out = Vec::new();
        loop {
            match feeder.next(*now) {
                Next::Nothing => return out,
                Next::Wait => {}
                Next::Send(m) => {
                    let at = |i: usize| i32::from_ne_bytes(m[i..i + 4].try_into().unwrap());
                    out.push((at(4), at(8), at(12), i16::from_ne_bytes([m[16], m[17]])));
                }
            }
            *now += 16;
        }
    }

    #[test]
    fn a_tap_that_comes_in_one_post_still_reaches_the_game() {
        let (mut feeder, mut now) = (Feeder::default(), 1000);
        feeder.take(&[pad(1, 1 << 8, [0; 4]), pad(2, 0, [0; 4])]);
        let began = now;
        assert_eq!(told(&mut feeder, &mut now), vec![(JOYPAD, 0, 8, 1), (JOYPAD, 0, 8, 0)]);
        assert!(now - began >= HELD_MS, "held long enough to be seen");
        assert_eq!(feeder.seen(), 2);
        feeder.take(&[pad(1, 1 << 8, [0; 4]), pad(2, 0, [0; 4])]);
        assert_eq!(told(&mut feeder, &mut now), vec![], "the same post again changes nothing");
    }

    #[test]
    fn the_sticks_go_to_where_they_are_now_after_the_buttons() {
        let (mut feeder, mut now) = (Feeder::default(), 0);
        feeder.take(&[pad(1, 0, [100, 0, 0, 0]), pad(2, 0, [200, 0, 0, 0]), pad(3, 1, [300, -5, 0, 7])]);
        assert_eq!(told(&mut feeder, &mut now), vec![(JOYPAD, 0, 0, 1), (ANALOG, 0, 0, 300), (ANALOG, 0, 1, -5), (ANALOG, 1, 1, 7)]);
        feeder.release();
        now += 100;
        assert_eq!(told(&mut feeder, &mut now), vec![(JOYPAD, 0, 0, 0), (ANALOG, 0, 0, 0), (ANALOG, 0, 1, 0), (ANALOG, 1, 1, 0)]);
    }

    #[test]
    fn a_stalled_line_does_not_play_out_old_presses() {
        let mut feeder = Feeder::default();
        let many: Vec<Pad> = (1..=30).map(|n| pad(n, (n % 2) as u16, [0; 4])).collect();
        feeder.take(&many);
        assert_eq!(feeder.waiting.len(), MOST_WAITING);
        assert_eq!(feeder.waiting.back().unwrap().seq, 30, "what is held now is never dropped");
    }

    #[test]
    fn the_systems_table_says_whether_the_last_was_read() {
        let head = "   sl  local_address rem_address   st tx_queue rx_queue tr tm->when retrnsmt   uid\n";
        let line = |rx: &str| format!("{head}  12: 00000000:D868 00000000:0000 07 00000000:{rx} 00:00000000 00000000  1000 0 1 2 0\n");
        assert_eq!(PORT, 0xD868);
        assert_eq!(all_read(&line("00000000")), Some(true));
        assert_eq!(all_read(&line("00000300")), Some(false));
        assert_eq!(all_read(head), None);
    }
}

//! How much picture the line to the player can carry.
//!
//! A long answer over HTTP loses nothing: on a line too thin for it, it only comes later and
//! later, and a game that answers two seconds after a press cannot be played. So the app says,
//! with every post, which picture it has last, and this works out how far behind that is. Too
//! far: nothing more is sent until what is under way has arrived, then it goes on from a
//! picture that stands alone, one level smaller. When the line has been good for a while the
//! next larger level is tried again.
//!
//! Times are milliseconds. Pictures are known by their stamps.

use super::wire::LEVELS;

/// This much later than the line's usual is a line that is filling up.
const BEHIND_MS: u32 = 350;
/// The app says what it has at least twice a second. This long without is no better.
const UNHEARD_MS: u32 = 1500;
/// No picture for this long means the game stood still (paused, or loading), not the line.
const STOOD_MS: u32 = 250;
/// How long a level must hold before a larger one is tried, at first and at most.
const PATIENCE_MS: u64 = 20_000;
const MOST_PATIENCE_MS: u64 = 5 * 60_000;

pub struct Pace {
    pub level: usize,
    /// Nothing is sent until the line is empty again.
    waiting: bool,
    /// How far behind the player usually is: the line's own length, there and back.
    usual: Option<u32>,
    sent: u32,
    has: u32,
    /// When the level last changed, and whether it was to a larger one.
    changed: u64,
    raised: bool,
    patience: u64,
}

impl Pace {
    pub fn new(level: usize, now: u64) -> Self {
        Self { level: level.min(LEVELS.len() - 1), waiting: false, usual: None, sent: 0, has: 0, changed: now, raised: false, patience: PATIENCE_MS }
    }

    /// Someone begins to watch: all they have had so far is what is sent now.
    pub fn begin(&mut self, stamp: u32) {
        (self.sent, self.has, self.usual, self.waiting) = (stamp, stamp, None, false);
    }

    /// Whether a picture may go out. `alone`: it can be shown without the ones before it.
    /// The second answer is a new level, when the line turned out too thin for this one.
    pub fn may_send(&mut self, stamp: u32, alone: bool, now: u64) -> (bool, Option<usize>) {
        if self.waiting {
            if !alone || self.has < self.sent {
                return (false, None);
            }
            self.waiting = false;
        }
        // The time the game stood still is not time the line is behind.
        if stamp.saturating_sub(self.sent) > STOOD_MS {
            (self.sent, self.has) = (stamp, stamp);
        }
        if self.sent.saturating_sub(self.has) > self.usual.unwrap_or(0) + UNHEARD_MS {
            return (false, self.full(now));
        }
        self.sent = self.sent.max(stamp);
        (true, None)
    }

    /// Sound goes only while pictures do.
    pub fn flowing(&self) -> bool {
        !self.waiting
    }

    /// The app has the picture with this stamp. Answers a new level, if it is time for one.
    pub fn has(&mut self, stamp: u32, now: u64) -> Option<usize> {
        // Nobody can have a picture that was never sent.
        self.has = self.has.max(stamp.min(self.sent));
        if self.waiting {
            return None;
        }
        let behind = self.sent - self.has;
        // The usual creeps up, so a line that became longer for good is no trouble for ever.
        let usual = self.usual.map_or(behind, |usual| behind.min(usual + 1));
        self.usual = Some(usual);
        if behind > usual + BEHIND_MS {
            return self.full(now);
        }
        if self.level > 0 && now.saturating_sub(self.changed) > self.patience {
            (self.level, self.changed, self.raised) = (self.level - 1, now, true);
            return Some(self.level);
        }
        None
    }

    /// The line is full: wait for it to empty, and ask less of it.
    pub fn full(&mut self, now: u64) -> Option<usize> {
        if self.waiting {
            return None;
        }
        self.waiting = true;
        // The larger level did not hold: wait longer before trying it again.
        if self.raised && now.saturating_sub(self.changed) < PATIENCE_MS {
            self.patience = (self.patience * 2).min(MOST_PATIENCE_MS);
        }
        (self.changed, self.raised) = (now, false);
        (self.level + 1 < LEVELS.len()).then(|| {
            self.level += 1;
            self.level
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Sixty pictures a second for `ms`, each had by the app `late` ms after it was sent.
    fn play(pace: &mut Pace, now: &mut u64, ms: u64, late: u64) -> (usize, Vec<usize>) {
        let (mut sent, mut levels) = (0, vec![]);
        let end = *now + ms;
        while *now < end {
            let (may, level) = pace.may_send(*now as u32, (*now / 16).is_multiple_of(60), *now);
            sent += may as usize;
            levels.extend(level);
            levels.extend(pace.has(now.saturating_sub(late) as u32, *now));
            *now += 16;
        }
        (sent, levels)
    }

    #[test]
    fn a_good_line_gets_the_best_picture_in_time() {
        let mut now = 10_000;
        let mut pace = Pace::new(2, now);
        pace.begin(now as u32);
        let (sent, levels) = play(&mut pace, &mut now, 16_000, 100);
        assert_eq!((sent, levels), (1000, vec![]), "nothing is held back on a line that is only long");
        assert_eq!(play(&mut pace, &mut now, 40_000, 100).1, vec![1, 0]);
        assert_eq!(play(&mut pace, &mut now, 60_000, 100).1, vec![0usize; 0], "there is none better");
    }

    #[test]
    fn a_thin_line_is_let_empty_and_asked_for_less() {
        let mut now = 10_000;
        let mut pace = Pace::new(0, now);
        pace.begin(now as u32);
        play(&mut pace, &mut now, 3000, 50);
        let had = now as u32;
        for _ in 0..40 {
            assert_eq!(pace.may_send(now as u32, false, now), (true, None));
            now += 16;
        }
        // What was sent 640 ms ago has only now arrived.
        assert_eq!(pace.has(had, now), Some(1));
        let before = now as u32;
        assert!(!pace.flowing());
        assert_eq!(pace.may_send(before, true, now), (false, None), "not while the rest is under way");
        pace.has(before, now);
        assert_eq!(pace.may_send(before + 1, false, now), (false, None), "not from a picture that needs the one before");
        assert_eq!(pace.may_send(before + 2, true, now), (true, None));
    }

    #[test]
    fn a_pause_is_not_a_slow_line() {
        let mut now = 10_000;
        let mut pace = Pace::new(0, now);
        pace.begin(now as u32);
        play(&mut pace, &mut now, 3000, 200);
        for pause in [400, 5000, 700] {
            let before = now as u32;
            now += pause;
            // The first post after it still speaks of a picture from before.
            assert_eq!(pace.may_send(now as u32, false, now), (true, None));
            assert_eq!(pace.has(before - 16, now), None);
            assert_eq!(play(&mut pace, &mut now, 3000, 200), (188, vec![]), "after {pause} ms");
        }
        // And a line that fills up after one is still seen.
        now += 5000;
        assert!(play(&mut pace, &mut now, 4000, 1200).1.contains(&1));
    }

    #[test]
    fn a_level_that_did_not_hold_is_tried_less_often() {
        let mut now = 0;
        let mut pace = Pace::new(1, now);
        pace.begin(0);
        assert_eq!(play(&mut pace, &mut now, 21_000, 20).1, vec![0]);
        assert_eq!(pace.full(now), Some(1));
        assert_eq!(play(&mut pace, &mut now, 35_000, 20).1, vec![0usize; 0], "twice as long this time");
        assert_eq!(play(&mut pace, &mut now, 10_000, 20).1, vec![0]);
    }

    #[test]
    fn an_app_that_says_nothing_gets_nothing_more() {
        let mut now = 0;
        let mut pace = Pace::new(4, now);
        pace.begin(0);
        let mut sent = 0;
        while now < 10_000 {
            sent += pace.may_send(now as u32, true, now).0 as usize;
            now += 16;
        }
        assert!(sent < 100, "{sent}");
        assert_eq!(pace.level, 4, "there is none smaller");
    }
}

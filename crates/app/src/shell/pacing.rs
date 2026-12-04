//! How often a terminal pane's picture is rebuilt while its program is writing.
//!
//! The first output after a quiet moment is drawn at once. A burst is drawn up to 120 times a second, and after a few
//! such frames about 30 times a second (nobody reads faster, and every frame costs CPU). Shortly after
//! a key press the burst gap is back, so the echo of what is typed does not wait behind a build log. (A shorter gap than that
//! was measured to make things worse: the extra frames pile up in front of the display server.)

use std::time::{Duration, Instant};

/// Gap for a burst of output, and for the answer to a key. 8 ms measured best for typing while output streams (p95
/// key to screen 20 ms; 16 ms gave 29, 4 ms and less gave 30: frames then queue in front of the display server).
const BURST_GAP: Duration = Duration::from_millis(8);
/// Gap once output has kept coming (about 30 frames per second).
const STREAM_GAP: Duration = Duration::from_millis(33);
/// How long after a key press its answer is expected.
const ECHO_WINDOW: Duration = Duration::from_millis(100);
/// This many deferred frames in a row make it a stream.
const STREAM_AFTER: u8 = 8;
/// When to look again after a key press while output is already being paced: the echo is in by then.
pub const ECHO_LOOK: Duration = BURST_GAP;

/// Per-pane pacing state.
#[derive(Debug, Default)]
pub struct Pacer {
    drawn: Option<Instant>,
    key: Option<Instant>,
    streak: u8,
    deferred: bool,
}

impl Pacer {
    /// How long a rebuild asked for at `now` has to wait; zero means rebuild now. A non-zero answer means the caller
    /// queues one wake after that long.
    pub fn wait(&mut self, now: Instant) -> Duration {
        let Some(drawn) = self.drawn else {
            return Duration::ZERO;
        };
        let echo = self
            .key
            .is_some_and(|k| now.saturating_duration_since(k) < ECHO_WINDOW);
        let gap = if !echo && self.streak >= STREAM_AFTER {
            STREAM_GAP
        } else {
            BURST_GAP
        };
        let wait = gap.saturating_sub(now.saturating_duration_since(drawn));
        self.deferred |= !wait.is_zero();
        wait
    }

    /// The picture was rebuilt at `now`.
    pub fn drawn(&mut self, now: Instant) {
        let quiet = self
            .drawn
            .is_none_or(|d| now.saturating_duration_since(d) > STREAM_GAP * 2);
        if quiet {
            self.streak = 0;
        } else if self.deferred {
            self.streak = self.streak.saturating_add(1);
        }
        self.deferred = false;
        self.drawn = Some(now);
    }

    /// A key was sent to the program.
    pub fn key(&mut self, now: Instant) {
        self.key = Some(now);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ms(n: u64) -> Duration {
        Duration::from_millis(n)
    }

    /// Output arriving all the time: returns the gap in use after `frames` frames.
    fn stream(p: &mut Pacer, mut now: Instant, frames: usize) -> (Instant, Duration) {
        let mut wait = Duration::ZERO;
        for _ in 0..frames {
            now += ms(1);
            wait = p.wait(now);
            now += wait;
            p.drawn(now);
        }
        (now, wait + ms(1))
    }

    #[test]
    fn the_first_output_after_a_quiet_moment_is_not_delayed() {
        let mut p = Pacer::default();
        let t = Instant::now();
        assert_eq!(p.wait(t), Duration::ZERO);
        p.drawn(t);
        assert_eq!(p.wait(t + ms(50)), Duration::ZERO);
    }

    #[test]
    fn a_stream_slows_to_thirty_frames_and_quiet_resets_it() {
        let mut p = Pacer::default();
        let (now, gap) = stream(&mut p, Instant::now(), 3);
        assert_eq!(gap, BURST_GAP);
        let (now, gap) = stream(&mut p, now, 20);
        assert_eq!(gap, STREAM_GAP);
        let later = now + ms(500);
        assert_eq!(p.wait(later), Duration::ZERO);
        p.drawn(later);
        assert_eq!(p.wait(later + ms(1)), BURST_GAP - ms(1));
    }

    #[test]
    fn a_key_press_shortens_the_gap_for_a_moment() {
        let mut p = Pacer::default();
        let (now, _) = stream(&mut p, Instant::now(), 20);
        p.key(now);
        assert_eq!(p.wait(now + ms(1)), BURST_GAP - ms(1));
        assert_eq!(p.wait(now + ECHO_LOOK), Duration::ZERO);
    }
}

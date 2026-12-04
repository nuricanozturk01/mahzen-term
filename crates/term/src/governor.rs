//! Keeps a program that never stops writing from keeping a whole core busy.
//!
//! The reader parses as fast as output arrives, so `yes` or a runaway log fills one core for as long as it runs.
//! Once the reader has been busy without a break for a second it takes a short pause after every few milliseconds of
//! work; the program then waits on the terminal, as it does for any terminal that is slower than it. Everything
//! shorter than that (a build's bursts, `cat` of a large file) is read at full speed.

use std::time::{Duration, Instant};

/// Busyness is judged over windows of this length.
const WINDOW: Duration = Duration::from_millis(100);
/// A window starts or extends a flood when at least this share of it was work (percent).
const ENTER: u32 = 70;
/// A running flood ends below this share. Lower than [`ENTER`] because the pauses themselves lower the share.
const LEAVE: u32 = 50;
/// This many busy windows in a row make a flood.
const SUSTAINED: u32 = 10;
/// Work between two pauses.
const SLICE: Duration = Duration::from_millis(8);
/// One pause.
const PAUSE: Duration = Duration::from_millis(2);

#[derive(Debug)]
pub(crate) struct Governor {
    window: Instant,
    busy: Duration,
    windows: u32,
    since_pause: Duration,
}

impl Governor {
    pub(crate) fn new(now: Instant) -> Self {
        Self {
            window: now,
            busy: Duration::ZERO,
            windows: 0,
            since_pause: Duration::ZERO,
        }
    }

    /// Record `work` that ended at `now`; returns how long the reader should rest before it reads on.
    pub(crate) fn worked(&mut self, work: Duration, now: Instant) -> Option<Duration> {
        self.busy += work;
        let length = now.saturating_duration_since(self.window);
        if length >= WINDOW {
            let threshold = if self.windows >= SUSTAINED {
                LEAVE
            } else {
                ENTER
            };
            if self.busy * 100 >= length * threshold {
                self.windows = self.windows.saturating_add(1);
            } else {
                self.windows = 0;
            }
            self.window = now;
            self.busy = Duration::ZERO;
        }
        if self.windows < SUSTAINED {
            self.since_pause = Duration::ZERO;
            return None;
        }
        self.since_pause += work;
        if self.since_pause < SLICE {
            return None;
        }
        self.since_pause = Duration::ZERO;
        Some(PAUSE)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run `millis` of reading in which each millisecond holds `work_us` of work; returns the pauses asked for.
    fn run(g: &mut Governor, now: &mut Instant, millis: u32, work_us: u64) -> u32 {
        let mut pauses = 0;
        for _ in 0..millis {
            *now += Duration::from_millis(1);
            if g.worked(Duration::from_micros(work_us), *now).is_some() {
                pauses += 1;
            }
        }
        pauses
    }

    #[test]
    fn a_short_burst_is_read_at_full_speed() {
        let mut now = Instant::now();
        let mut g = Governor::new(now);
        assert_eq!(run(&mut g, &mut now, 900, 1000), 0);
    }

    #[test]
    fn a_flood_is_paused_a_little_and_a_quiet_moment_ends_that() {
        let mut now = Instant::now();
        let mut g = Governor::new(now);
        run(&mut g, &mut now, 1000, 900);
        let pauses = run(&mut g, &mut now, 1000, 900);
        // 900 ms of work, one pause per 8 ms of it.
        assert!((100..=130).contains(&pauses), "{pauses}");
        run(&mut g, &mut now, 200, 10);
        assert_eq!(run(&mut g, &mut now, 900, 1000), 0);
    }

    #[test]
    fn steady_light_output_is_never_paused() {
        let mut now = Instant::now();
        let mut g = Governor::new(now);
        assert_eq!(run(&mut g, &mut now, 5000, 300), 0);
    }
}

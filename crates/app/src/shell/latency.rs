//! Key-to-screen timing for the terminal, switched on with `MAHZENTERM_LATENCY=1`.
//!
//! It measures from a key press being handed to the shell to the moment the shell's answer (the echo) has been turned
//! into the picture; the last step, drawing, adds at most one frame. Every 50 samples a summary goes to the log.

use std::time::{Duration, Instant};

/// Samples kept for one summary.
const BATCH: usize = 50;

#[derive(Default)]
pub struct Latency {
    pending: Option<Instant>,
    samples: Vec<Duration>,
}

impl Latency {
    /// A key was sent to the shell.
    pub fn key_sent(&mut self, now: Instant) {
        self.pending.get_or_insert(now);
    }

    /// The next output of the pane was turned into a picture.
    pub fn output_ready(&mut self, now: Instant) {
        if let Some(t) = self.pending.take() {
            self.samples.push(now.saturating_duration_since(t));
            if self.samples.len() >= BATCH {
                let (p50, p95, max) = summary(&mut self.samples);
                tracing::info!(?p50, ?p95, ?max, "key to picture, {BATCH} samples");
                self.samples.clear();
            }
        }
    }
}

/// Median, 95th percentile and maximum of `samples` (sorted in place).
pub fn summary(samples: &mut [Duration]) -> (Duration, Duration, Duration) {
    samples.sort_unstable();
    let at = |q: f64| samples[((samples.len() - 1) as f64 * q).round() as usize];
    (at(0.5), at(0.95), at(1.0))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn percentiles_come_from_the_sorted_samples() {
        let mut v: Vec<Duration> = (1..=100).rev().map(Duration::from_millis).collect();
        let (p50, p95, max) = summary(&mut v);
        assert_eq!(max, Duration::from_millis(100));
        assert!(p50 >= Duration::from_millis(50) && p50 <= Duration::from_millis(51));
        assert!(p95 >= Duration::from_millis(95) && p95 <= Duration::from_millis(96));
    }

    #[test]
    fn only_the_first_key_before_an_answer_counts_and_an_answer_without_a_key_is_ignored() {
        let mut l = Latency::default();
        let t = Instant::now();
        l.output_ready(t); // no key sent: nothing recorded
        assert!(l.samples.is_empty());
        l.key_sent(t);
        l.key_sent(t + Duration::from_millis(5)); // typed fast: still measured from the first
        l.output_ready(t + Duration::from_millis(8));
        assert_eq!(l.samples, vec![Duration::from_millis(8)]);
        assert!(l.pending.is_none());
    }
}

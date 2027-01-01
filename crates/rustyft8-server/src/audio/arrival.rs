// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Timestamps for audio that arrives over a network: a sample count (smooth, so jitter in the
//! arrivals does not reach the decoder), re-anchored now and then to the least-delayed packet
//! (so a sender whose true rate differs from its nominal one, or audio lost on the way, does
//! not make the time drift). FT8 needs the time within a fraction of a second.

use std::time::{SystemTime, UNIX_EPOCH};

/// How often the count is checked against the arrivals, seconds.
const RETIME_EVERY: f64 = 5.0;

fn now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// When the audio was heard, from a sample count corrected now and then by packet arrivals.
#[derive(Clone, Debug, Default)]
pub struct ArrivalClock {
    /// System time of the first sample handed out.
    epoch: Option<f64>,
    /// Seconds of audio received so far, by its nominal rate.
    received: f64,
    /// 12 kHz samples handed out so far.
    emitted: u64,
    /// Smallest (arrival - count) seen since `window`, i.e. the least-delayed packet.
    least_late: f64,
    window: f64,
}

impl ArrivalClock {
    /// A packet of `secs` of audio arrived at system time `at`.
    pub fn arrived(&mut self, at: f64, secs: f64) {
        let epoch = *self.epoch.get_or_insert(at - secs);
        self.received += secs;
        let late = at - (epoch + self.received);
        if self.window == 0.0 {
            self.window = at;
            self.least_late = late;
        }
        self.least_late = self.least_late.min(late);
        if at - self.window >= RETIME_EVERY {
            if self.least_late.abs() > 0.02 {
                self.epoch = Some(epoch + self.least_late);
            }
            self.window = at;
            self.least_late = f64::INFINITY;
        }
    }

    /// The time of the next `n` samples handed out.
    pub fn take(&mut self, n: usize) -> f64 {
        let t = self.epoch.unwrap_or_else(now) + self.emitted as f64 / 12_000.0;
        self.emitted += n as u64;
        t
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn timing_counts_samples_and_ignores_jitter() {
        let mut t = ArrivalClock::default();
        let start = 1000.0;
        // 10 ms packets, arriving up to 30 ms late in a pattern.
        for i in 0..200 {
            let late = [0.0, 0.03, 0.01, 0.02][i % 4];
            t.arrived(start + (i + 1) as f64 * 0.01 + late, 0.01);
        }
        assert!((t.take(1200) - start).abs() < 1e-9, "the first sample is when the first packet began");
        assert!((t.take(1200) - (start + 0.1)).abs() < 1e-9, "then by count");
    }

    #[test]
    fn timing_catches_up_after_lost_packets() {
        let mut t = ArrivalClock::default();
        let start = 1000.0;
        let mut at = start;
        for i in 0..1200 {
            at += 0.01;
            if i == 300 {
                at += 0.2; // 200 ms of audio lost for good: arrivals run ahead of the count
            }
            t.arrived(at, 0.01);
        }
        let first = t.take(1200);
        assert!((first - (start + 0.2)).abs() < 0.005, "re-anchored by the lost time: {}", first - start);
    }

    #[test]
    fn a_sender_running_slow_does_not_drift() {
        // It says 8000 Hz but sends 7992 (0.1% slow): by count alone the time would run
        // ahead by a second every 1000 s. Re-anchoring keeps it within 20 ms of arrivals.
        let mut t = ArrivalClock::default();
        let start = 1000.0;
        let mut worst: f64 = 0.0;
        for i in 0..36_000u64 {
            // 100 ms packets of nominal audio, each taking 100.1 ms to arrive.
            let at = start + (i + 1) as f64 * 0.1001;
            t.arrived(at, 0.1);
            let heard = t.take(1200); // the 100 ms just handed out
            let truly = at - 0.1001;
            worst = worst.max((heard - truly).abs());
        }
        assert!(worst < 0.03, "within 30 ms over an hour: {worst:.3} s");
    }
}

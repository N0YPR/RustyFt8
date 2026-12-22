// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! A streaming resampler: converts a sound card's rate to the 12 kHz the decoders want.
//!
//! Audio arrives in chunks, so the resampler has to carry state across calls - filtering each
//! chunk independently would put a discontinuity at every boundary. This keeps the tail of the
//! previous chunk and tracks a fractional read position, so the output is identical to
//! resampling the whole stream at once.

/// Half-width of the windowed-sinc kernel, in output samples.
const HALF: usize = 24;

/// Converts a stream from `from_rate` to `to_rate`, one chunk at a time.
pub struct Resampler {
    ratio: f64,
    /// Cutoff as a fraction of the input Nyquist frequency (<= 1.0 when downsampling).
    cutoff: f64,
    /// Samples kept from previous chunks, with `pos` indexed into it.
    history: Vec<f32>,
    /// Fractional read position within `history`.
    pos: f64,
    /// Total input samples consumed and output produced, for timestamping.
    consumed: u64,
    produced: u64,
}

impl Resampler {
    /// A resampler from `from_rate` to `to_rate` (Hz). Equal rates give a pass-through.
    pub fn new(from_rate: f64, to_rate: f64) -> Self {
        assert!(from_rate > 0.0 && to_rate > 0.0, "sample rates must be positive");
        Resampler {
            ratio: to_rate / from_rate,
            cutoff: (to_rate / from_rate).min(1.0),
            history: Vec::new(),
            pos: 0.0,
            consumed: 0,
            produced: 0,
        }
    }

    /// True when input and output rates match, so samples pass through untouched.
    pub fn is_passthrough(&self) -> bool {
        (self.ratio - 1.0).abs() < 1e-12
    }

    /// Output samples produced so far.
    pub fn produced(&self) -> u64 {
        self.produced
    }

    /// Feed a chunk of input, returning whatever output samples are now complete.
    pub fn push(&mut self, input: &[f32]) -> Vec<f32> {
        self.consumed += input.len() as u64;
        if self.is_passthrough() {
            self.produced += input.len() as u64;
            return input.to_vec();
        }
        self.history.extend_from_slice(input);

        // The kernel spans +-HALF/cutoff input samples, so an output at `pos` needs input up to
        // pos + span; stop before running past what we have.
        let span = (HALF as f64 / self.cutoff).ceil();
        let mut out = Vec::new();
        while self.pos + span < self.history.len() as f64 {
            out.push(self.sample_at(self.pos));
            self.pos += 1.0 / self.ratio;
        }
        // Drop history we can no longer reach, keeping the kernel's left half.
        let keep_from = (self.pos - span).floor().max(0.0) as usize;
        if keep_from > 0 {
            self.history.drain(..keep_from);
            self.pos -= keep_from as f64;
        }
        self.produced += out.len() as u64;
        out
    }

    /// Flush the tail: call at end of stream to emit the final samples, padding with zeros.
    pub fn flush(&mut self) -> Vec<f32> {
        if self.is_passthrough() {
            return Vec::new();
        }
        let span = (HALF as f64 / self.cutoff).ceil() as usize;
        let pad = vec![0f32; span + 1];
        let out = self.push(&pad);
        self.consumed -= pad.len() as u64;
        out
    }

    /// One output sample at fractional input position `t`, by windowed-sinc interpolation.
    fn sample_at(&self, t: f64) -> f32 {
        let span = HALF as f64 / self.cutoff;
        let lo = (t - span).ceil() as i64;
        let hi = (t + span).floor() as i64;
        let mut acc = 0f64;
        for k in lo..=hi {
            if k < 0 || k as usize >= self.history.len() {
                continue;
            }
            let d = k as f64 - t;
            let x = d * self.cutoff;
            let sinc = if x.abs() < 1e-9 {
                1.0
            } else {
                (std::f64::consts::PI * x).sin() / (std::f64::consts::PI * x)
            };
            // Hann window over the kernel's support.
            let w = 0.5 * (1.0 + (std::f64::consts::PI * d / span).cos());
            acc += self.history[k as usize] as f64 * sinc * w * self.cutoff;
        }
        acc as f32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A sine wave resampled must stay a sine wave of the same frequency.
    #[test]
    fn preserves_a_tone() {
        for (from, to) in [(48000.0, 12000.0), (44100.0, 12000.0), (8000.0, 12000.0), (16000.0, 12000.0)] {
            let f = 1500.0;
            let n = (from * 0.5) as usize;
            let input: Vec<f32> = (0..n)
                .map(|i| (2.0 * std::f64::consts::PI * f * i as f64 / from).sin() as f32)
                .collect();
            let mut r = Resampler::new(from, to);
            let mut out = r.push(&input);
            out.extend(r.flush());

            let expected = (n as f64 * to / from) as usize;
            assert!(
                (out.len() as i64 - expected as i64).abs() < 50,
                "{from} -> {to}: got {} samples, expected about {expected}",
                out.len()
            );
            // Compare against the ideal tone, away from the edges where the window rolls off.
            let skip = (to * 0.05) as usize;
            let mut worst = 0f64;
            // `i` is the sample index in the output signal, needed to evaluate the reference
            // tone's phase; iterating over values alone would not give it.
            #[allow(clippy::needless_range_loop)]
            for i in skip..out.len() - skip {
                let want = (2.0 * std::f64::consts::PI * f * i as f64 / to).sin();
                worst = worst.max((out[i] as f64 - want).abs());
            }
            assert!(worst < 0.05, "{from} -> {to}: worst error {worst:.4}");
        }
    }

    /// Chunked input must give exactly the same result as one big call.
    #[test]
    fn chunking_does_not_change_the_output() {
        let from = 48000.0;
        let input: Vec<f32> = (0..24000)
            .map(|i| ((i as f64 * 0.013).sin() + 0.3 * (i as f64 * 0.21).sin()) as f32)
            .collect();

        let mut whole = Resampler::new(from, 12000.0);
        let mut a = whole.push(&input);
        a.extend(whole.flush());

        let mut chunked = Resampler::new(from, 12000.0);
        let mut b = Vec::new();
        for c in input.chunks(997) {
            b.extend(chunked.push(c));
        }
        b.extend(chunked.flush());

        assert_eq!(a.len(), b.len(), "sample counts differ");
        let worst = a.iter().zip(&b).map(|(x, y)| (x - y).abs()).fold(0f32, f32::max);
        assert_eq!(worst, 0.0, "chunk boundaries changed the output by {worst}");
    }

    #[test]
    fn equal_rates_pass_through() {
        let mut r = Resampler::new(12000.0, 12000.0);
        assert!(r.is_passthrough());
        let input: Vec<f32> = (0..100).map(|i| i as f32).collect();
        assert_eq!(r.push(&input), input);
        assert!(r.flush().is_empty());
    }
}

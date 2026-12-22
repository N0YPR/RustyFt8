// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Test-signal synthesis: sums FT8 signals at specified SNRs into Gaussian noise, using the
//! same conventions as WSJT-X `ft8sim` (SNR in a 2500 Hz reference bandwidth).

use crate::message::{pack77, Context};
use crate::ft8::modulate::{gen_wave, tones_from_bits, NMAX};

/// One simulated transmission.
#[derive(Clone, Debug)]
pub struct SimSignal {
    /// Message text to transmit, e.g. `"CQ K1ABC FN42"`.
    pub message: String,
    /// Frequency of tone 0 (Hz).
    pub freq: f64,
    /// Time offset from the nominal 0.5 s start (s).
    pub dt: f64,
    /// SNR in dB (2500 Hz reference bandwidth).
    pub snr_db: f64,
}

/// Small deterministic Gaussian noise source (xorshift64* + Box-Muller).
pub struct Rng {
    state: u64,
    spare: Option<f64>,
}

impl Rng {
    pub fn new(seed: u64) -> Self {
        Rng { state: seed.wrapping_mul(0x9E37_79B9_7F4A_7C15) | 1, spare: None }
    }
    fn next_u64(&mut self) -> u64 {
        let mut x = self.state;
        x ^= x >> 12;
        x ^= x << 25;
        x ^= x >> 27;
        self.state = x;
        x.wrapping_mul(0x2545_F491_4F6C_DD1D)
    }
    /// Uniform in (0, 1).
    pub fn uniform(&mut self) -> f64 {
        ((self.next_u64() >> 11) as f64 + 0.5) / (1u64 << 53) as f64
    }
    /// Standard normal (mean 0, variance 1).
    pub fn gauss(&mut self) -> f64 {
        if let Some(s) = self.spare.take() {
            return s;
        }
        let (u1, u2) = (self.uniform(), self.uniform());
        let r = (-2.0 * u1.ln()).sqrt();
        let t = 2.0 * std::f64::consts::PI * u2;
        self.spare = Some(r * t.sin());
        r * t.cos()
    }
}

/// Generate a 15 s frame (16-bit units) with the signals plus noise. `gain` is applied to the
/// unit-variance noise and signals together (WSJT-X uses 100).
pub fn simulate(signals: &[SimSignal], seed: u64, gain: f32) -> Vec<f32> {
    let mut rng = Rng::new(seed);
    let mut wave = vec![0f64; NMAX];
    let bandwidth_ratio = 2500.0 / 6000.0;
    for s in signals {
        let mut ctx = Context::new();
        let p = pack77(&s.message, &mut ctx);
        let tones = tones_from_bits(&p.bits);
        let w = gen_wave(&tones, s.freq);
        let sig = (2.0f64 * bandwidth_ratio).sqrt() * 10f64.powf(0.05 * s.snr_db);
        let shift = ((s.dt + 0.5) * 12000.0).round() as isize;
        for (i, &v) in w.iter().enumerate() {
            let j = i as isize + shift;
            if j >= 0 && (j as usize) < NMAX {
                wave[j as usize] += sig * v as f64;
            }
        }
    }
    wave.iter()
        .map(|&v| ((v + rng.gauss()) as f32 * gain).round().clamp(-32768.0, 32767.0))
        .collect()
}

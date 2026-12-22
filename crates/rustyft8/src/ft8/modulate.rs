// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! FT8 symbol mapping and GFSK waveform synthesis (`genft8`, `gen_ft8wave`).

use crate::fec::ldpc;
use rustfft::num_complex::Complex32;

pub const NN: usize = 79;
pub const ND: usize = 58;
pub const NSPS: usize = 1920;
pub const SAMPLE_RATE: f64 = 12000.0;
pub const NMAX: usize = 15 * 12000;

/// Costas 7x7 sync tone pattern.
pub const ICOS7: [u8; 7] = [3, 1, 4, 0, 6, 5, 2];
/// Gray code map from 3-bit value to tone number.
pub const GRAYMAP: [u8; 8] = [0, 1, 3, 2, 5, 6, 4, 7];

/// Compute the 79 channel tones for a 77-bit message.
pub fn tones_from_bits(msg77: &[u8; 77]) -> [u8; NN] {
    let cw = ldpc::encode_with_crc(msg77);
    tones_from_codeword(&cw)
}

/// Map a 174-bit codeword to the 79 channel tones (Costas sync plus Gray-coded data).
pub fn tones_from_codeword(cw: &[u8; 174]) -> [u8; NN] {
    let mut t = [0u8; NN];
    t[..7].copy_from_slice(&ICOS7);
    t[36..43].copy_from_slice(&ICOS7);
    t[72..79].copy_from_slice(&ICOS7);
    let mut k = 7;
    for j in 0..ND {
        let i = 3 * j;
        k += 1;
        if j == 29 {
            k += 7;
        }
        let idx = (cw[i] * 4 + cw[i + 1] * 2 + cw[i + 2]) as usize;
        t[k - 1] = GRAYMAP[idx];
    }
    t
}

fn gfsk_pulse(b: f64, t: f64) -> f64 {
    let c = std::f64::consts::PI * (2.0f64 / 2.0f64.ln()).sqrt();
    0.5 * (libm::erf(c * b * (t + 0.5)) - libm::erf(c * b * (t - 0.5)))
}

/// Unramped phase increments for the full waveform (length `nsym*nsps`).
fn phase_increments(tones: &[u8], nsps: usize, bt: f64, fsample: f64, f0: f64) -> Vec<f64> {
    let nsym = tones.len();
    let twopi = 2.0 * std::f64::consts::PI;
    let dt = 1.0 / fsample;
    let pulse: Vec<f64> = (1..=3 * nsps)
        .map(|i| gfsk_pulse(bt, (i as f64 - 1.5 * nsps as f64) / nsps as f64))
        .collect();
    let dphi_peak = twopi / nsps as f64;
    let mut dphi = vec![0f64; (nsym + 2) * nsps];
    for j in 0..nsym {
        let ib = j * nsps;
        for k in 0..3 * nsps {
            dphi[ib + k] += dphi_peak * pulse[k] * tones[j] as f64;
        }
    }
    // dummy symbols at the beginning and end
    for k in 0..2 * nsps {
        dphi[k] += dphi_peak * tones[0] as f64 * pulse[nsps + k];
    }
    for k in 0..2 * nsps {
        dphi[nsym * nsps + k] += dphi_peak * tones[nsym - 1] as f64 * pulse[k];
    }
    for d in dphi.iter_mut() {
        *d += twopi * f0 * dt;
    }
    dphi[nsps..nsps + nsym * nsps].to_vec()
}

fn ramp(nsps: usize, nsym: usize) -> (usize, Vec<f64>, Vec<f64>, usize) {
    let nramp = (nsps as f64 / 8.0).round() as usize;
    let twopi = 2.0 * std::f64::consts::PI;
    let up: Vec<f64> = (0..nramp)
        .map(|i| (1.0 - (twopi * i as f64 / (2.0 * nramp as f64)).cos()) / 2.0)
        .collect();
    let down: Vec<f64> = (0..nramp)
        .map(|i| (1.0 + (twopi * i as f64 / (2.0 * nramp as f64)).cos()) / 2.0)
        .collect();
    (nramp, up, down, nsym * nsps - nramp)
}

/// Real-valued FT8 waveform (`gen_ft8wave`, icmplx=0), amplitude 1.0, length 79*1920.
pub fn gen_wave(tones: &[u8; NN], f0: f64) -> Vec<f32> {
    let dphi = phase_increments(tones, NSPS, 2.0, SAMPLE_RATE, f0);
    let twopi = 2.0 * std::f64::consts::PI;
    let mut phi = 0f64;
    let mut wave: Vec<f32> = Vec::with_capacity(dphi.len());
    for &d in &dphi {
        wave.push(phi.sin() as f32);
        phi = (phi + d) % twopi;
    }
    let (nramp, up, down, k1) = ramp(NSPS, NN);
    for i in 0..nramp {
        wave[i] *= up[i] as f32;
        wave[k1 + i] *= down[i] as f32;
    }
    wave
}

/// Complex baseband-free reference waveform `exp(j*phi)` used for signal subtraction.
pub fn gen_cwave(tones: &[u8; NN], f0: f64) -> Vec<Complex32> {
    let dphi = phase_increments(tones, NSPS, 2.0, SAMPLE_RATE, f0);
    let twopi = 2.0 * std::f64::consts::PI;
    let mut phi = 0f64;
    let mut wave = Vec::with_capacity(dphi.len());
    for &d in &dphi {
        wave.push(Complex32::new(phi.cos() as f32, phi.sin() as f32));
        phi = (phi + d) % twopi;
    }
    let (nramp, up, down, k1) = ramp(NSPS, NN);
    for i in 0..nramp {
        wave[i] *= up[i] as f32;
        wave[k1 + i] *= down[i] as f32;
    }
    wave
}

/// Complex FT8 waveform at 200 Hz sampling (32 samples/symbol, f0 = 0), used by the a8 decoder.
pub fn gen_cwave_ds(tones: &[u8; NN]) -> Vec<Complex32> {
    let nsps = 32;
    let dphi = phase_increments(tones, nsps, 2.0, 200.0, 0.0);
    let twopi = 2.0 * std::f64::consts::PI;
    let mut phi = 0f64;
    let mut wave = Vec::with_capacity(dphi.len());
    for &d in &dphi {
        wave.push(Complex32::new(phi.cos() as f32, phi.sin() as f32));
        phi = (phi + d) % twopi;
    }
    let (nramp, up, down, k1) = ramp(nsps, NN);
    for i in 0..nramp {
        wave[i] *= up[i] as f32;
        wave[k1 + i] *= down[i] as f32;
    }
    wave
}

/// Build a 15-second, 12 kHz audio frame containing the message waveform starting at
/// `start_s` seconds (WSJT-X transmits at 0.5 s), scaled so the peak amplitude is `amp`.
pub fn frame_with_signal(tones: &[u8; NN], f0: f64, start_s: f64, amp: f32) -> Vec<f32> {
    let wave = gen_wave(tones, f0);
    let mut frame = vec![0f32; NMAX];
    let start = (start_s * SAMPLE_RATE).round() as isize;
    for (i, &s) in wave.iter().enumerate() {
        let j = start + i as isize;
        if j >= 0 && (j as usize) < NMAX {
            frame[j as usize] += amp * s;
        }
    }
    frame
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn sync_positions() {
        let m = [0u8; 77];
        let t = tones_from_bits(&m);
        assert_eq!(&t[..7], &ICOS7);
        assert_eq!(&t[36..43], &ICOS7);
        assert_eq!(&t[72..], &ICOS7);
        assert!(t.iter().all(|&x| x < 8));
    }

    #[test]
    fn wave_length_and_ramp() {
        let t = tones_from_bits(&[0u8; 77]);
        let w = gen_wave(&t, 1000.0);
        assert_eq!(w.len(), NN * NSPS);
        assert!(w[0].abs() < 1e-3);
        assert!(w.iter().all(|x| x.abs() <= 1.0001));
    }
}

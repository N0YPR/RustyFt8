// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! FT4 symbol mapping and GFSK waveform synthesis.
//!
//! WSJT-X: `genft4.f90`, `gen_ft4wave.f90`.

use crate::fec::ldpc;
use rustfft::num_complex::Complex32;

/// Sync plus data symbols.
pub const NN: usize = 103;
/// Total channel symbols, including the ramp-up and ramp-down symbols.
pub const NN2: usize = 105;
/// Data symbols.
pub const ND: usize = 87;
/// Samples per symbol at 12 kHz.
pub const NSPS: usize = 576;
pub const SAMPLE_RATE: f64 = 12000.0;
/// Samples in a full FT4 slot (7.5 s at 12 kHz, as WSJT-X buffers it).
pub const NMAX: usize = 21 * 3456;
/// Gaussian smoothing parameter (FT8 uses 2.0).
pub const BT: f64 = 1.0;

/// The four 4x4 Costas sync arrays, at symbols 0, 33, 66 and 99 of the 103.
pub const ICOS4: [[u8; 4]; 4] = [[0, 1, 3, 2], [1, 0, 2, 3], [2, 3, 1, 0], [3, 2, 0, 1]];

/// Gray map from a 2-bit value to a tone: `00->0, 01->1, 11->2, 10->3`.
pub const GRAYMAP: [u8; 4] = [0, 1, 3, 2];

/// The pseudo-random vector XORed into the 77 message bits before encoding. Without it, an
/// all-zero message would produce an all-zero codeword. WSJT-X: `rvec` in `genft4.f90`.
pub const RVEC: [u8; 77] = [
    0, 1, 0, 0, 1, 0, 1, 0, 0, 1, 0, 1, 1, 1, 1, 0, 1, 0, 0, 0, 1, 0, 0, 1, 1, 0, 1, 1, 0, 1, 0,
    0, 1, 0, 1, 1, 0, 0, 0, 0, 1, 0, 0, 0, 1, 0, 1, 0, 0, 1, 1, 1, 1, 0, 0, 1, 0, 1, 0, 1, 0, 1,
    0, 1, 1, 0, 1, 1, 1, 1, 1, 0, 0, 0, 1, 0, 1,
];

/// Apply the FT4 scramble to 77 message bits (it is its own inverse).
pub fn scramble(bits: &[u8; 77]) -> [u8; 77] {
    let mut out = [0u8; 77];
    for i in 0..77 {
        out[i] = bits[i] ^ RVEC[i];
    }
    out
}

/// The 103 channel tones (sync + data) for a 77-bit message.
pub fn tones_from_bits(msg77: &[u8; 77]) -> [u8; NN] {
    let cw = ldpc::encode_with_crc(&scramble(msg77));
    tones_from_codeword(&cw)
}

/// Map a 174-bit codeword to the 103 channel tones: four Costas arrays interleaved with three
/// blocks of 29 Gray-coded data symbols.
pub fn tones_from_codeword(cw: &[u8; 174]) -> [u8; NN] {
    let mut data = [0u8; ND];
    for i in 0..ND {
        let is = (cw[2 * i] * 2 + cw[2 * i + 1]) as usize;
        data[i] = GRAYMAP[is];
    }
    let mut t = [0u8; NN];
    for (blk, costas) in ICOS4.iter().enumerate() {
        t[blk * 33..blk * 33 + 4].copy_from_slice(costas);
        if blk < 3 {
            t[blk * 33 + 4..blk * 33 + 33].copy_from_slice(&data[blk * 29..(blk + 1) * 29]);
        }
    }
    t
}

/// The 105 symbols actually transmitted: a ramp-up symbol, the 103 channel symbols, and a
/// ramp-down symbol. Both ramp symbols are tone 0 (WSJT-X `ft4code` prints them as `0`); the
/// cosine ramps in [`gen_wave`] shape the amplitude across them.
pub fn transmitted_tones(tones: &[u8; NN]) -> [u8; NN2] {
    let mut t = [0u8; NN2];
    t[1..=NN].copy_from_slice(tones);
    t
}

fn gfsk_pulse(b: f64, t: f64) -> f64 {
    let c = std::f64::consts::PI * (2.0f64 / 2.0f64.ln()).sqrt();
    0.5 * (libm::erf(c * b * (t + 0.5)) - libm::erf(c * b * (t - 0.5)))
}

/// Phase increments for the full waveform, `(nsym + 2) * NSPS` samples long.
fn phase_increments(tones: &[u8], f0: f64) -> Vec<f64> {
    let nsym = tones.len();
    let twopi = 2.0 * std::f64::consts::PI;
    let dt = 1.0 / SAMPLE_RATE;
    let pulse: Vec<f64> = (1..=3 * NSPS)
        .map(|i| gfsk_pulse(BT, (i as f64 - 1.5 * NSPS as f64) / NSPS as f64))
        .collect();
    let dphi_peak = twopi / NSPS as f64;
    let mut dphi = vec![0f64; (nsym + 2) * NSPS];
    for j in 0..nsym {
        let ib = j * NSPS;
        for k in 0..3 * NSPS {
            dphi[ib + k] += dphi_peak * pulse[k] * tones[j] as f64;
        }
    }
    for d in dphi.iter_mut() {
        *d += twopi * f0 * dt;
    }
    dphi
}

/// Cosine ramp over the first and last symbol, applied in place.
fn apply_ramps<T: std::ops::MulAssign<f32>>(wave: &mut [T], nsym: usize) {
    let twopi = 2.0 * std::f64::consts::PI;
    for i in 0..NSPS {
        let up = ((1.0 - (twopi * i as f64 / (2.0 * NSPS as f64)).cos()) / 2.0) as f32;
        let down = ((1.0 + (twopi * i as f64 / (2.0 * NSPS as f64)).cos()) / 2.0) as f32;
        wave[i] *= up;
        wave[(nsym + 1) * NSPS + i] *= down;
    }
}

/// Real FT4 waveform for the 103 channel tones: `(103 + 2) * 576` samples, amplitude 1.0.
pub fn gen_wave(tones: &[u8; NN], f0: f64) -> Vec<f32> {
    let dphi = phase_increments(tones, f0);
    let twopi = 2.0 * std::f64::consts::PI;
    let mut phi = 0f64;
    let mut wave: Vec<f32> = Vec::with_capacity(dphi.len());
    for &d in &dphi {
        wave.push(phi.sin() as f32);
        phi = (phi + d) % twopi;
    }
    apply_ramps(&mut wave, NN);
    wave
}

/// Complex FT4 waveform, used for subtracting a decoded signal.
pub fn gen_cwave(tones: &[u8; NN], f0: f64) -> Vec<Complex32> {
    let dphi = phase_increments(tones, f0);
    let twopi = 2.0 * std::f64::consts::PI;
    let mut phi = 0f64;
    let mut wave: Vec<Complex32> = Vec::with_capacity(dphi.len());
    for &d in &dphi {
        wave.push(Complex32::new(phi.cos() as f32, phi.sin() as f32));
        phi = (phi + d) % twopi;
    }
    apply_ramps(&mut wave, NN);
    wave
}

/// A full FT4 slot of audio with the signal starting `start_s` seconds in, scaled to `amp`.
///
/// `start_s` is where the *first channel symbol* begins; the ramp-up symbol is placed one
/// symbol earlier, so the waveform is clipped if `start_s` is less than one symbol.
pub fn frame_with_signal(tones: &[u8; NN], f0: f64, start_s: f64, amp: f32) -> Vec<f32> {
    let wave = gen_wave(tones, f0);
    let mut frame = vec![0f32; NMAX];
    // gen_wave begins with the ramp-up symbol, one symbol before the first channel symbol.
    let start = (start_s * SAMPLE_RATE).round() as isize - NSPS as isize;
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
    fn sync_positions_and_ranges() {
        let t = tones_from_bits(&[0u8; 77]);
        for (blk, costas) in ICOS4.iter().enumerate() {
            assert_eq!(&t[blk * 33..blk * 33 + 4], costas, "Costas block {blk}");
        }
        assert!(t.iter().all(|&x| x < 4), "FT4 is 4-tone");
    }

    #[test]
    fn scramble_is_its_own_inverse() {
        let mut m = [0u8; 77];
        for (i, b) in m.iter_mut().enumerate() {
            *b = ((i * 7) % 3 == 0) as u8;
        }
        assert_eq!(scramble(&scramble(&m)), m);
        // ...and it is not a no-op.
        assert_ne!(scramble(&m), m);
    }

    #[test]
    fn wave_length_and_ramps() {
        let t = tones_from_bits(&[0u8; 77]);
        let w = gen_wave(&t, 1500.0);
        assert_eq!(w.len(), (NN + 2) * NSPS);
        assert!(w[0].abs() < 1e-3, "starts ramped up from zero");
        assert!(w.iter().all(|x| x.abs() <= 1.0001));
    }
}

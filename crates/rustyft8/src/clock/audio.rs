// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Clock error from raw audio alone.
//!
//! Every FT8 station starts transmitting at a 15 s boundary (plus 0.5 s) give or take its own
//! clock error. So the Costas sync patterns found anywhere in a stretch of audio, *whether or
//! not the message decodes*, cluster at one phase modulo 15 s. That phase gives the slot
//! boundary and therefore our clock error, from any starting error.
//!
//! Limits: it recovers the offset modulo 15 s (it cannot tell even from odd slots), and needs
//! at least ~30 s of contiguous audio with a few signals in it.

use super::{wrap_slot, SLOT};
use crate::ft8::modulate::{ICOS7, NSPS};
use rustfft::{num_complex::Complex32, FftPlanner};

const NSTEP: usize = NSPS / 4; // 480 samples = 0.04 s
const NFFT: usize = 2 * NSPS; // 3840
const STEP_S: f64 = NSTEP as f64 / 12000.0;
/// Steps per slot (375).
const SLOT_STEPS: usize = (SLOT / STEP_S) as usize;
/// Symbols 0..78 of a message span this many steps of start-time offset (78 symbols * 4).
const SPAN_STEPS: usize = 78 * 4;
/// Minimum audio needed (samples).
pub const MIN_AUDIO: usize = 30 * 12000;
/// Frequency bin spacing of the spectrogram (Hz).
const DF: f32 = 12000.0 / NFFT as f32;

/// Result of [`estimate_from_audio`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct AudioClockEstimate {
    /// Seconds to add to the clock that produced `t_start`.
    pub delta: f64,
    /// 0..1: how clearly one timing phase dominates the sync peaks.
    pub confidence: f64,
    /// Sync peaks supporting the estimate.
    pub signals: usize,
}

/// Estimate the clock error from `audio` (contiguous, 12 kHz, any scaling).
///
/// `t_start` is the *current corrected* UTC time (Unix seconds) of `audio[0]`;
/// `expected_dt` the DT a perfectly synchronised station would show. The returned `delta` is to
/// be added to the offset that produced `t_start`.
pub fn estimate_from_audio(audio: &[f32], t_start: f64, expected_dt: f64) -> Option<AudioClockEstimate> {
    if audio.len() < MIN_AUDIO {
        return None;
    }
    let n_steps = (audio.len() - NSPS) / NSTEP + 1;
    if n_steps < SPAN_STEPS + 8 {
        return None;
    }
    // Spectrogram over 200..3200 Hz plus room for the 7 tones above each start bin.
    let b_lo = (200.0 / DF) as usize;
    let b_hi = (3200.0 / DF) as usize;
    let nb = b_hi - b_lo + 1 + 14;
    let mut planner = FftPlanner::<f32>::new();
    let fft = planner.plan_fft_forward(NFFT);
    let mut spec = vec![0f32; n_steps * nb];
    let mut buf = vec![Complex32::new(0.0, 0.0); NFFT];
    for j in 0..n_steps {
        let a = j * NSTEP;
        for i in 0..NSPS {
            buf[i] = Complex32::new(audio[a + i], 0.0);
        }
        for b in buf[NSPS..].iter_mut() {
            *b = Complex32::new(0.0, 0.0);
        }
        fft.process(&mut buf);
        for k in 0..nb {
            spec[j * nb + k] = buf[b_lo + k].norm_sqr();
        }
    }
    // row7[m][i] = power summed over the 7 tone slots starting at bin i.
    let nstart = nb - 14;
    let mut row7 = vec![0f32; n_steps * nstart];
    for m in 0..n_steps {
        for i in 0..nstart {
            let mut s = 0f32;
            for k in 0..7 {
                s += spec[m * nb + i + 2 * k];
            }
            row7[m * nstart + i] = s;
        }
    }
    // Sync score at start step m0 and bin i, as in WSJT-X find_candidates (all three Costas blocks).
    let m_max = n_steps - SPAN_STEPS - 1;
    let mut score = vec![0f32; (m_max + 1) * nstart];
    for m0 in 0..=m_max {
        for i in 0..nstart {
            let mut t = 0f32;
            let mut t0all = 0f32;
            for blk in [0usize, 144, 288] {
                for n in 0..7 {
                    let m = m0 + blk + 4 * n;
                    t += spec[m * nb + i + 2 * ICOS7[n] as usize];
                    t0all += row7[m * nstart + i];
                }
            }
            let t0 = (t0all - t) / 6.0;
            score[m0 * nstart + i] = if t0 > 0.0 { t / t0 } else { 0.0 };
        }
    }
    // Pick isolated strong peaks and fold their start times modulo one slot.
    // Suppress everything within about one symbol (4 steps) and one tone (2 bins) of a peak:
    // the Costas pattern also correlates partially at those shifts.
    const THR: f32 = 2.5;
    const NMS_T: usize = 6;
    const NMS_F: usize = 5;
    let mut peaks: Vec<(f64, f64)> = Vec::new(); // (phase seconds, weight)
    for m0 in 0..=m_max {
        for i in 0..nstart {
            let s = score[m0 * nstart + i];
            if s < THR {
                continue;
            }
            let mut is_max = true;
            'nms: for dm in m0.saturating_sub(NMS_T)..=(m0 + NMS_T).min(m_max) {
                for di in i.saturating_sub(NMS_F)..=(i + NMS_F).min(nstart - 1) {
                    if score[dm * nstart + di] > s || (score[dm * nstart + di] == s && (dm, di) < (m0, i)) {
                        is_max = false;
                        break 'nms;
                    }
                }
            }
            if !is_max {
                continue;
            }
            // Parabolic refinement of the start time.
            let (a, b, c) = (
                if m0 > 0 { score[(m0 - 1) * nstart + i] } else { s },
                s,
                if m0 < m_max { score[(m0 + 1) * nstart + i] } else { s },
            );
            let den = a - 2.0 * b + c;
            let frac = if den < 0.0 { (0.5 * (a - c) / den).clamp(-0.5, 0.5) as f64 } else { 0.0 };
            let t = (m0 as f64 + frac) * STEP_S;
            let w = ((s - 1.0) as f64).powi(2);
            peaks.push((t.rem_euclid(SLOT), w));
        }
    }
    if peaks.len() < 3 {
        return None;
    }
    // Circular histogram, lightly smoothed; the strongest phase wins.
    let mut hist = vec![0f64; SLOT_STEPS];
    for &(t, w) in &peaks {
        hist[((t / STEP_S).round() as usize) % SLOT_STEPS] += w;
    }
    let kernel = [1.0, 2.0, 3.0, 2.0, 1.0];
    let smooth: Vec<f64> = (0..SLOT_STEPS)
        .map(|b| {
            kernel
                .iter()
                .enumerate()
                .map(|(k, w)| w * hist[(b + SLOT_STEPS + k - 2) % SLOT_STEPS])
                .sum::<f64>()
        })
        .collect();
    let (bpk, _) = smooth.iter().enumerate().fold((0, f64::MIN), |m, (i, &v)| if v > m.1 { (i, v) } else { m });
    let centre = bpk as f64 * STEP_S;
    // Weighted circular mean of the peaks within +-0.2 s of the mode.
    let (mut sw, mut sd, mut n_near) = (0f64, 0f64, 0usize);
    for &(t, w) in &peaks {
        let d = wrap_slot(t - centre);
        if d.abs() <= 0.2 {
            sw += w;
            sd += w * d;
            n_near += 1;
        }
    }
    if n_near < 3 || sw <= 0.0 {
        return None;
    }
    let phase = centre + sd / sw;
    let total_w: f64 = peaks.iter().map(|p| p.1).sum();
    // Confidence combines how concentrated the sync weight is at the winning phase (false peaks
    // spread evenly: 0.4 s of 15 s is 2.7 %; sidelobes of real signals add a diffuse floor), how
    // many peaks agree, and the absolute strength (noise-only peaks weigh a few units each, real
    // alignments tens to thousands).
    let share = sw / total_w;
    let confidence = ((share - 0.08) / 0.3).clamp(0.0, 1.0)
        * (n_near as f64 / 5.0).min(1.0)
        * (sw / 150.0).min(1.0);

    // Stations start at (boundary + 0.5 + expected_dt): that is `phase` into the audio.
    let delta = wrap_slot(0.5 + expected_dt - phase - t_start);
    Some(AudioClockEstimate { delta, confidence, signals: n_near })
}

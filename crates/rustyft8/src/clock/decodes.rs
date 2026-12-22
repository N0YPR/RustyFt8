// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Clock error from decoded stations: other stations' time offsets are random, so the median
//! DT of everything decoded in a slot estimates *our* error.

use crate::ft8::decode::Decoded;

/// Result of [`estimate_from_decodes`].
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct DecodeClockEstimate {
    /// Seconds to add to the current clock offset (`-median(DT)`, after rejecting outliers).
    pub delta: f64,
    /// Robust spread (sigma from the median absolute deviation) of the DTs used.
    pub spread: f64,
    /// Number of decodes used.
    pub n: usize,
}

/// Estimate how far our clock is off from the DTs of `decodes`.
///
/// `expected_dt` is the DT a perfectly synchronised station would show on this setup (0 for an
/// ideal chain; many users see a small positive value from audio latency). a7/a8 decodes are
/// ignored. Needs at least three decodes.
pub fn estimate_from_decodes(decodes: &[Decoded], expected_dt: f64) -> Option<DecodeClockEstimate> {
    let mut v: Vec<f64> = decodes.iter().filter(|d| d.ap_type < 7).map(|d| d.dt as f64).collect();
    if v.len() < 3 {
        return None;
    }
    let med = median(&mut v.clone());
    let mut dev: Vec<f64> = v.iter().map(|x| (x - med).abs()).collect();
    let sigma = 1.4826 * median(&mut dev);
    // Drop stations whose own clocks are far off the group.
    let lim = 3.0 * sigma.max(0.1);
    v.retain(|x| (x - med).abs() <= lim);
    if v.len() < 3 {
        return None;
    }
    let med2 = median(&mut v.clone());
    let mut dev2: Vec<f64> = v.iter().map(|x| (x - med2).abs()).collect();
    Some(DecodeClockEstimate { delta: -(med2 - expected_dt), spread: 1.4826 * median(&mut dev2), n: v.len() })
}

pub(crate) fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    let n = v.len();
    if n % 2 == 1 {
        v[n / 2]
    } else {
        0.5 * (v[n / 2 - 1] + v[n / 2])
    }
}

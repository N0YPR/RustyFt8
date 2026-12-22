// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The sync / decode / subtract passes over one slot's audio: the body of WSJT-X's
//! `ft8_decode`, including the pass-by-pass subtraction that feeds the next pass.

use super::*;

impl Decoder {
    /// Up to three sync/decode/subtract passes over `dd` (the body of WSJT-X `ft8_decode`).
    pub(super) fn run_passes(
        &mut self,
        dd: &mut Vec<f32>,
        params: &Params,
        final_stage: bool,
        min_sync: f32,
        decoded: &mut Vec<Decoded>,
        hits: &mut Vec<EarlyHit>,
    ) {
        let npass = if params.depth == 1 { 2 } else { 3 };
        let syncmin = if params.depth <= 2 { 2.1f32 } else { 1.3f32 }.max(min_sync);
        let freq_min = params.freq_min;
        let freq_max = params.freq_max;
        for ipass in 1..=npass {
            let imetric = if ipass == 1 { 1 } else { 2 };
            if ipass == 3 && decoded.is_empty() {
                continue;
            }
            self.dsp.load_frame(dd);
            let (cands, sbase) = self.dsp.find_candidates(dd, freq_min, freq_max, syncmin, params.rx_freq, 1000);
            self.last_sbase = sbase.clone();
            let mut to_subtract: Vec<([u8; NN], f32, f32)> = Vec::new();
            let trace = std::env::var_os("RUSTYFT8_TRACE").is_some();
            let nz = if final_stage { 50 } else { 41 };
            if trace {
                for (ic, c) in cands.iter().enumerate() {
                    eprintln!("CAND{:>3}{:>3}{:>4}{:>9.2}{:>8.3}{:>8.3}", nz, ipass, ic + 1, c.freq, c.dt, c.sync);
                }
            }
            for (ic, cand) in cands.iter().enumerate() {
                let bin = ((cand.freq / 3.125).round() as usize).clamp(0, sbase.len() - 1);
                let xbase = 10f32.powf(0.1 * (sbase[bin] - 40.0));
                let res = self.decode_candidate(cand, xbase, imetric, params, final_stage);
                if trace {
                    if let Some(h) = &res {
                        eprintln!("RES {:>3}{:>3}{:>4}{:>3}{:>9.2}{:>7.2}{:>5} {}", nz, ipass, ic + 1, 0, h.freq, h.dt - 0.5, h.snr, h.message);
                    }
                }
                if let Some(hit) = res {
                    // WSJT-X's decode_candidate subtracts every successful decode on the spot; the duplicate
                    // and table-size checks happen later, in ft8_decode. A signal decoded from
                    // two neighbouring candidates is therefore subtracted twice.
                    to_subtract.push((hit.itone, hit.freq, hit.dt));
                    self.stats.successes += 1;
                    if decoded.iter().any(|d| d.message == hit.message) {
                        continue;
                    }
                    if decoded.len() >= 200 {
                        continue;
                    }
                    self.stats.unique += 1;
                    let qual = 1.0 - (hit.nharderrors as f32 + hit.dmin) / 60.0;
                    decoded.push(Decoded {
                        message: hit.message.clone(),
                        snr: hit.snr,
                        dt: hit.dt - 0.5,
                        freq: hit.freq,
                        sync: cand.sync,
                        ap_type: hit.iaptype,
                        quality: qual,
                    });
                    self.a7.save(params.sequence & 1, hit.dt - 0.5, hit.freq, &hit.message);
                    hits.push(EarlyHit {
                        itone: hit.itone,
                        freq: hit.freq,
                        dt: hit.dt,
                        subtracted: false,
                    });
                }
            }
            // WSJT-X subtracts as each decode is found, but the cached spectrum used for
            // downsampling is not refreshed within a pass, so subtracting afterwards is
            // equivalent for the remaining candidates of this pass.
            for (itone, freq, dt) in to_subtract {
                self.subtract(dd, &itone, freq, dt);
                self.stats.subtractions += 1;
            }
        }
    }
}

/// Regression tests for the pass logic.
#[cfg(test)]
mod tests {
    use super::*;
    use crate::audio::sim::{simulate, Rng, SimSignal};

    /// A crowded slot of 20 distinct messages.
    fn crowded(seed: u64) -> Vec<f32> {
        let mut r = Rng::new(seed);
        let mut sigs: Vec<SimSignal> = Vec::new();
        while sigs.len() < 20 {
            let f = 300.0 + 2900.0 * r.uniform();
            if sigs.iter().all(|s| (s.freq - f).abs() > 12.0) {
                let n = sigs.len();
                sigs.push(SimSignal {
                    message: format!("CQ W{}{}{} FN{}{}", n / 10, "ABCDEFGHIJ".chars().nth(n % 10).unwrap(), "XYZ".chars().nth(n % 3).unwrap(), n % 10, n / 10),
                    freq: (f * 10.0).round() / 10.0,
                    dt: -0.4 + 1.4 * r.uniform(),
                    snr_db: -24.0 + 18.0 * r.uniform(),
                });
            }
        }
        simulate(&sigs, seed, 100.0)
    }

    /// WSJT-X's `decode_candidate` subtracts every successful decode on the spot; the duplicate check comes
    /// afterwards. A signal that two nearby candidates both decode is therefore subtracted twice.
    /// (Skipping the repeat leaves different audio for the next pass and changes what decodes;
    /// found by comparing against WSJT-X on real off-air recordings.)
    #[test]
    fn every_successful_decode_is_subtracted_even_repeats() {
        let mut total_repeats = 0;
        for seed in 1..=6u64 {
            let mut dec = Decoder::new();
            let out = dec.decode(&crowded(seed), &Params::default());
            let st = dec.stats;
            assert_eq!(st.unique, out.len(), "seed {seed}");
            assert_eq!(st.subtractions, st.successes, "seed {seed}: {st:?}");
            total_repeats += st.successes - st.unique;
        }
        assert!(total_repeats > 0, "scenario must contain repeated decodes to mean anything");
    }
}

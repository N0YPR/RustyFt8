// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The FT4 decoder: candidate search, time/frequency search, soft demodulation and LDPC/OSD
//! decoding, with subtraction between passes.
//!
//! WSJT-X: `ft4_decode.f90`, `get_ft4_bitmetrics.f90`, `subtractft4.f90`.

use super::dsp::{Candidate, Dsp, NDOWN, NP, NSS};
use super::modulate::{gen_cwave, scramble, tones_from_bits, GRAYMAP, ICOS4, NMAX, NN, NSPS, RVEC};

/// The 29 message bits of a bare `CQ` call, used as a-priori information (WSJT-X: `mcq`).
const MCQ: [u8; 29] = [
    0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0,
];
use crate::fec::ldpc;
use crate::message::{unpack77, Context};
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::sync::Arc;

/// Baseband sample rate after downsampling (12000/18 Hz).
pub const FS2: f64 = 12000.0 / NDOWN as f64;

/// Decoder settings.
#[derive(Clone, Debug)]
pub struct Params {
    /// Lowest audio frequency searched (Hz). WSJT-X: `nfa`.
    pub freq_min: f32,
    /// Highest audio frequency searched (Hz). WSJT-X: `nfb`.
    pub freq_max: f32,
    /// RX frequency (Hz): candidates within 20 Hz are tried first. WSJT-X: `nfqso`.
    pub rx_freq: f32,
    /// 1 (one pass, no subtraction), 2 (three passes, BP only) or 3 (three passes, BP+OSD).
    pub depth: i32,
}

impl Default for Params {
    fn default() -> Self {
        Params { freq_min: 200.0, freq_max: 4000.0, rx_freq: 1500.0, depth: 3 }
    }
}

/// One decoded FT4 message.
#[derive(Clone, Debug, PartialEq)]
pub struct Decoded {
    /// The decoded message text.
    pub message: String,
    /// Signal-to-noise ratio in dB (2500 Hz reference bandwidth).
    pub snr: i32,
    /// Time offset from the slot's nominal start (s).
    pub dt: f32,
    /// Audio frequency of tone 0 (Hz).
    pub freq: f32,
    /// Sync power of the winning time/frequency alignment.
    pub sync: f32,
    /// Decode quality in 0..1.
    pub quality: f32,
}

/// The FT4 decoder. Keep one instance across slots so callsign hash tables persist.
pub struct Decoder {
    dsp: Dsp,
    ctx: Context,
    fft_sym: Arc<dyn Fft<f32>>,
    fft_sub: Arc<dyn Fft<f32>>,
    ifft_sub: Arc<dyn Fft<f32>>,
    /// Frequency-domain low-pass kernel used when subtracting a decoded signal.
    cw_filter: Option<Vec<Complex32>>,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new()
    }
}

/// Soft bit metrics for the 103 symbols: 2 bits each, for 1-, 2- and 4-symbol coherent blocks.
struct BitMetrics {
    m: [[f32; 2 * NN]; 3],
}

impl Decoder {
    pub fn new() -> Self {
        let mut p = FftPlanner::<f32>::new();
        Decoder {
            dsp: Dsp::new(),
            ctx: Context::new(),
            fft_sym: p.plan_fft_forward(NSS),
            fft_sub: p.plan_fft_forward(NMAX),
            ifft_sub: p.plan_fft_inverse(NMAX),
            cw_filter: None,
        }
    }

    /// Callsign hash tables, shared with FT8 if you pass the same [`Context`].
    pub fn context_mut(&mut self) -> &mut Context {
        &mut self.ctx
    }

    /// Decode one FT4 slot: mono 12 kHz audio scaled like 16-bit samples (+-32768). Shorter
    /// input is zero padded.
    pub fn decode(&mut self, samples: &[f32], params: &Params) -> Vec<Decoded> {
        let mut dd = vec![0f32; NMAX];
        let n = samples.len().min(NMAX);
        dd[..n].copy_from_slice(&samples[..n]);

        let (nsp, dosubtract, doosd) = match params.depth {
            1 => (1, false, false),
            2 => (3, true, false),
            _ => (3, true, true),
        };
        let mut out: Vec<Decoded> = Vec::new();
        let mut nd1 = 0usize;
        for isp in 1..=nsp {
            if isp == 2 {
                if out.is_empty() {
                    break;
                }
                nd1 = out.len();
            } else if isp == 3 && out.len() == nd1 {
                break;
            }
            self.dsp.load_frame(&dd);
            let (cands, _sbase) =
                self.dsp.find_candidates(&dd, params.freq_min, params.freq_max, 1.18, params.rx_freq, 600);
            for cand in &cands {
                if let Some((d, tones, dt_samples)) = self.decode_candidate(cand, doosd) {
                    if out.iter().any(|o| o.message == d.message) {
                        continue;
                    }
                    if dosubtract {
                        self.subtract(&mut dd, &tones, d.freq, dt_samples);
                    }
                    out.push(d);
                }
            }
        }
        out
    }

    /// Search time and frequency around one candidate, demodulate and try to decode it.
    /// Returns the decode, its tones and the start offset in baseband samples.
    fn decode_candidate(
        &mut self,
        cand: &Candidate,
        doosd: bool,
    ) -> Option<(Decoded, [u8; NN], i64)> {
        let f0 = cand.freq;
        let mut cd2 = self.dsp.downsample(f0);
        normalize(&mut cd2, NP as f32);

        // The DT search runs over three segments; the first covers the expected arrival time.
        let mut smax1 = f32::MIN;
        for iseg in 1..=3 {
            let (mut ibest, mut idfbest, mut smax) = (-1i64, 0i32, f32::MIN);
            for isync in 1..=2 {
                let (idfmin, idfmax, idfstp, ibmin, ibmax, ibstp) = if isync == 1 {
                    let (lo, hi) = match iseg {
                        1 => (108, 560),
                        2 => (560, 1012),
                        _ => (-344, 108),
                    };
                    (-12, 12, 3, lo, hi, 4)
                } else {
                    (idfbest - 4, idfbest + 4, 1, ibest - 5, ibest + 5, 1)
                };
                let (mut bi, mut bdf, mut bs) = (-1i64, 0i32, f32::MIN);
                let mut idf = idfmin;
                while idf <= idfmax {
                    let tw = freq_tweak(idf as f32);
                    let mut istart = ibmin;
                    while istart <= ibmax {
                        let sync = self.dsp.sync_power(&cd2, istart, Some(&tw));
                        if sync > bs {
                            bs = sync;
                            bi = istart;
                            bdf = idf;
                        }
                        istart += ibstp;
                    }
                    idf += idfstp;
                }
                ibest = bi;
                idfbest = bdf;
                smax = bs;
            }
            if iseg == 1 {
                smax1 = smax;
            }
            if smax < 1.2 {
                continue;
            }
            if iseg > 1 && smax < smax1 {
                continue;
            }
            let freq = f0 + idfbest as f32;
            if freq <= 10.0 || freq >= 4990.0 {
                continue;
            }
            // Re-downsample at the corrected frequency and align to the best start.
            let mut cb = self.dsp.downsample(freq);
            normalize(&mut cb, (NSS * NN) as f32);
            let mut cd = vec![Complex32::new(0.0, 0.0); NN * NSS];
            if ibest >= 0 {
                let it = std::cmp::min(NP - 1, ibest as usize + NN * NSS - 1);
                let np = it - ibest as usize + 1;
                cd[..np].copy_from_slice(&cb[ibest as usize..=it]);
            } else {
                let off = (-ibest) as usize;
                let take = NN * NSS - off;
                cd[off..].copy_from_slice(&cb[..take]);
            }
            let bm = match self.bit_metrics(&cd) {
                Some(b) => b,
                None => continue,
            };
            // Hard sync check against the four known Costas bit patterns.
            let hb = |i: usize| (bm.m[0][i] >= 0.0) as u8;
            let expect: [[u8; 8]; 4] = [
                [0, 0, 0, 1, 1, 0, 1, 1],
                [0, 1, 0, 0, 1, 1, 1, 0],
                [1, 1, 1, 0, 0, 1, 0, 0],
                [1, 0, 1, 1, 0, 0, 0, 1],
            ];
            let mut nsync_qual = 0;
            for (b, pat) in expect.iter().enumerate() {
                for (k, &want) in pat.iter().enumerate() {
                    if hb(b * 66 + k) == want {
                        nsync_qual += 1;
                    }
                }
            }
            if nsync_qual < 20 {
                continue;
            }
            // Strip the sync symbols: data bits are at 9..66, 75..132 and 141..198 (1-based).
            let scalefac = 2.83f32;
            let mut llrs = [[0f32; 174]; 3];
            for seq in 0..3 {
                for (dst, src) in [(0usize, 8usize), (58, 74), (116, 140)] {
                    for i in 0..58 {
                        llrs[seq][dst + i] = scalefac * bm.m[seq][src + i];
                    }
                }
            }
            // Passes 1-3 use the three coherent-block metrics; pass 4 retries the 4-symbol
            // metric with the "CQ" bits assumed known (AP type 1). WSJT-X runs further AP
            // passes only when a callsign is configured.
            let apmag = llrs[0].iter().fold(0f32, |m, &x| m.max(x.abs())) * 1.1;
            let mut attempts: Vec<([f32; 174], [u8; 174])> =
                llrs.iter().map(|l| (*l, [0u8; 174])).collect();
            {
                let mut llr_ap = llrs[2];
                let mut apmask = [0u8; 174];
                for i in 0..29 {
                    apmask[i] = 1;
                    // The CQ pattern is scrambled like any other message payload.
                    let bit = MCQ[i] ^ RVEC[i];
                    llr_ap[i] = apmag * (2.0 * bit as f32 - 1.0);
                }
                attempts.push((llr_ap, apmask));
            }
            for (llr, apmask) in attempts.iter() {
                let maxosd = if doosd { 2 } else { -1 };
                let res = match ldpc::decode(llr, maxosd, 2, apmask) {
                    Some(r) => r,
                    None => continue,
                };
                if res.nharderror < 0 {
                    continue;
                }
                let mut m77 = [0u8; 77];
                m77.copy_from_slice(&res.message91[..77]);
                if m77.iter().all(|&b| b == 0) {
                    continue;
                }
                // Remove the FT4 scramble before unpacking.
                let msg_bits = scramble(&m77);
                let message = match unpack77(&msg_bits, true, &mut self.ctx) {
                    Some(m) => m,
                    None => continue,
                };
                let tones = tones_from_bits(&msg_bits);
                let snr_lin = cand.sync - 1.0;
                let xsnr = if snr_lin > 0.0 { 10.0 * snr_lin.log10() - 14.8 } else { -21.0 };
                return Some((
                    Decoded {
                        message,
                        snr: xsnr.max(-21.0).round() as i32,
                        dt: (ibest as f32) / FS2 as f32 - 0.5,
                        freq,
                        sync: smax,
                        quality: 1.0 - (res.nharderror as f32 + res.dmin) / 60.0,
                    },
                    tones,
                    ibest,
                ));
            }
        }
        None
    }

    /// Soft bit metrics from the aligned baseband signal (`get_ft4_bitmetrics`).
    /// Returns `None` when the hard sync symbols do not match well enough.
    fn bit_metrics(&self, cd: &[Complex32]) -> Option<BitMetrics> {
        let mut cs = [[Complex32::new(0.0, 0.0); 4]; NN];
        let mut s4 = [[0f32; 4]; NN];
        for k in 0..NN {
            let mut sym: Vec<Complex32> = cd[k * NSS..(k + 1) * NSS].to_vec();
            self.fft_sym.process(&mut sym);
            for t in 0..4 {
                cs[k][t] = sym[t];
                s4[k][t] = sym[t].norm();
            }
        }
        // Hard sync check: how many Costas symbols are the strongest tone?
        let argmax = |k: usize| (0..4).max_by(|&a, &b| s4[k][a].partial_cmp(&s4[k][b]).unwrap()).unwrap();
        let mut nsync = 0;
        for (b, arr) in ICOS4.iter().enumerate() {
            for k in 0..4 {
                if argmax(b * 33 + k) == arr[k] as usize {
                    nsync += 1;
                }
            }
        }
        if nsync < 8 {
            return None;
        }

        let mut m = [[0f32; 2 * NN]; 3];
        for (seq, nsym) in [(0usize, 1usize), (1, 2), (2, 4)] {
            let nt = 1usize << (2 * nsym);
            let mut ks = 0;
            while ks + nsym <= NN {
                let mut s2 = vec![0f32; nt];
                for i in 0..nt {
                    let idx = [(i >> 6) & 3, (i >> 4) & 3, (i >> 2) & 3, i & 3];
                    let sum: Complex32 = (0..nsym)
                        .map(|j| cs[ks + j][GRAYMAP[idx[4 - nsym + j]] as usize])
                        .sum();
                    s2[i] = sum.norm();
                }
                let ipt = ks * 2;
                let ibmax = 2 * nsym - 1;
                for ib in 0..=ibmax {
                    let bit = ibmax - ib;
                    let mut m1 = f32::NEG_INFINITY;
                    let mut m0 = f32::NEG_INFINITY;
                    for i in 0..nt {
                        if (i >> bit) & 1 == 1 {
                            m1 = m1.max(s2[i]);
                        } else {
                            m0 = m0.max(s2[i]);
                        }
                    }
                    if ipt + ib < 2 * NN {
                        m[seq][ipt + ib] = m1 - m0;
                    }
                }
                ks += nsym;
            }
        }
        // The last symbols have no longer coherent block: fall back to the shorter one.
        for i in 204..206 {
            m[1][i] = m[0][i];
            m[2][i] = m[0][i];
        }
        for i in 200..204 {
            m[2][i] = m[1][i];
        }
        for seq in 0..3 {
            normalize_metric(&mut m[seq]);
        }
        Some(BitMetrics { m })
    }

    /// Subtract a decoded signal from the audio (`subtractft4`).
    ///
    /// Mixes the audio down by the reconstructed reference waveform, low-pass filters the
    /// resulting complex amplitude with a cos^2 window, and subtracts the reconstruction.
    fn subtract(&mut self, dd: &mut [f32], tones: &[u8; NN], f0: f32, ibest: i64) {
        self.ensure_filter();
        // The reference waveform covers all 105 transmitted symbols and starts one symbol
        // before the first data symbol.
        let nframe = (NN + 2) * NSPS;
        let cref = gen_cwave(tones, f0 as f64);
        debug_assert_eq!(cref.len(), nframe);
        let dt = ibest as f64 / FS2;
        // The reference waveform begins with the ramp-up symbol, one symbol before the first
        // channel symbol, so the mixing starts one symbol before the signal's nominal start
        // (WSJT-X: `nstart = dt*12000 + 1 - NSPS`).
        let nstart = (dt * 12000.0) as i64 + 1 - NSPS as i64;

        let mut cfilt = vec![Complex32::new(0.0, 0.0); NMAX];
        for i in 0..nframe {
            let j = nstart - 1 + i as i64;
            if j >= 0 && (j as usize) < NMAX {
                cfilt[i] = Complex32::new(dd[j as usize], 0.0) * cref[i].conj();
            }
        }
        self.fft_sub.process(&mut cfilt);
        let cw = self.cw_filter.as_ref().unwrap();
        for i in 0..NMAX {
            cfilt[i] *= cw[i];
        }
        self.ifft_sub.process(&mut cfilt);
        for i in 0..nframe {
            let j = nstart - 1 + i as i64;
            if j >= 0 && (j as usize) < NMAX {
                dd[j as usize] -= 2.0 * (cfilt[i] * cref[i]).re;
            }
        }
    }

    /// Build the low-pass filter kernel in the frequency domain (once per decoder).
    fn ensure_filter(&mut self) {
        if self.cw_filter.is_some() {
            return;
        }
        const NFILT: usize = 1400;
        let pi = std::f32::consts::PI;
        let mut window = vec![0f32; NFILT + 1];
        let mut sum = 0f32;
        for (k, w) in window.iter_mut().enumerate() {
            let j = k as f32 - (NFILT / 2) as f32;
            let c = (pi * j / NFILT as f32).cos();
            *w = c * c;
            sum += *w;
        }
        let mut cw0 = vec![Complex32::new(0.0, 0.0); NMAX];
        for k in 0..=NFILT {
            cw0[k] = Complex32::new(window[k] / sum, 0.0);
        }
        // cshift(cw, NFILT/2+1)
        let mut cw = vec![Complex32::new(0.0, 0.0); NMAX];
        for n in 0..NMAX {
            cw[n] = cw0[(n + NFILT / 2 + 1) % NMAX];
        }
        self.fft_sub.process(&mut cw);
        let fac = 1.0 / NMAX as f32;
        for c in cw.iter_mut() {
            *c *= fac;
        }
        self.cw_filter = Some(cw);
    }
}

/// Unit-power normalisation of a complex buffer.
fn normalize(c: &mut [Complex32], n: f32) {
    let sum2: f32 = c.iter().map(|z| z.norm_sqr()).sum::<f32>() / n;
    if sum2 > 0.0 {
        let s = 1.0 / sum2.sqrt();
        for z in c.iter_mut() {
            *z *= s;
        }
    }
}

/// Frequency-tweak reference for the sync search: a complex tone of `df` Hz.
///
/// The sync correlation takes every other baseband sample, so the effective sample rate is
/// `FS2 / 2` (WSJT-X calls `twkfreq1` with `fs/2.0`, where `fs` is the downsampled rate).
/// WSJT-X applies the phase step *before* the first sample, so the series starts at `dphi`.
fn freq_tweak(df: f32) -> Vec<Complex32> {
    let twopi = 2.0 * std::f32::consts::PI;
    let dphi = twopi * df / (FS2 as f32 / 2.0);
    let mut phi = 0f32;
    (0..2 * NSS)
        .map(|_| {
            phi = (phi + dphi) % twopi;
            Complex32::new(phi.cos(), phi.sin())
        })
        .collect()
}

/// Scale a metric vector to unit standard deviation (WSJT-X: `normalizebmet`).
fn normalize_metric(b: &mut [f32]) {
    let n = b.len() as f32;
    let av: f32 = b.iter().sum::<f32>() / n;
    let av2: f32 = b.iter().map(|x| x * x).sum::<f32>() / n;
    let var = av2 - av * av;
    let sig = if var > 0.0 { var.sqrt() } else { av2.sqrt() };
    if sig > 0.0 {
        for x in b.iter_mut() {
            *x /= sig;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::message::pack77;

    /// Build a slot of FT4 audio containing the given signals.
    fn slot(sigs: &[(&str, f64, f64, f64)], seed: u64) -> Vec<f32> {
        use crate::audio::sim::Rng;
        let mut rng = Rng::new(seed);
        let mut wave = vec![0f64; NMAX];
        let bw_ratio = 2500.0 / 6000.0;
        for (msg, freq, dt, snr) in sigs {
            let mut ctx = Context::new();
            let p = pack77(msg, &mut ctx);
            let w = super::super::modulate::gen_wave(&tones_from_bits(&p.bits), *freq);
            let amp = (2.0f64 * bw_ratio).sqrt() * 10f64.powf(0.05 * snr);
            let shift = ((dt + 0.5) * 12000.0).round() as isize;
            for (i, &v) in w.iter().enumerate() {
                let j = i as isize + shift;
                if j >= 0 && (j as usize) < NMAX {
                    wave[j as usize] += amp * v as f64;
                }
            }
        }
        wave.iter().map(|&v| ((v + rng.gauss()) * 100.0) as f32).collect()
    }

    #[test]
    fn decodes_a_strong_signal() {
        let audio = slot(&[("CQ K1ABC FN42", 1500.0, 0.0, 10.0)], 1);
        let got = Decoder::new().decode(&audio, &Params::default());
        assert!(
            got.iter().any(|d| d.message == "CQ K1ABC FN42"),
            "expected the message, got {:?}",
            got.iter().map(|d| &d.message).collect::<Vec<_>>()
        );
    }
}

#[cfg(test)]
mod subtract_tests {
    use super::*;
    use crate::message::pack77;

    /// Subtracting a decoded signal must remove essentially all of its power, at any arrival
    /// time (the real decoder most often sees dt slightly negative).
    #[test]
    fn subtraction_removes_the_signal_at_any_dt() {
        for dt in [0.5f64, 0.16, 0.0, 0.3, 0.9] {
            let mut ctx = Context::new();
            let p = pack77("CQ K1ABC FN42", &mut ctx);
            let tones = tones_from_bits(&p.bits);
            let freq = 1500.0;
            let mut dd = super::super::modulate::frame_with_signal(&tones, freq as f64, dt, 1000.0);
            let power = |d: &[f32]| d.iter().map(|x| (x * x) as f64).sum::<f64>();
            let before = power(&dd);
            let mut dec = Decoder::new();
            let ibest = (dt * FS2).round() as i64;
            dec.subtract(&mut dd, &tones, freq, ibest);
            let after = power(&dd);
            assert!(
                after < before * 0.05,
                "dt {dt}: subtraction left {:.1}% of the power",
                100.0 * after / before
            );
        }
    }

    #[test]
    fn subtraction_removes_the_signal() {
        let mut ctx = Context::new();
        let p = pack77("CQ K1ABC FN42", &mut ctx);
        let tones = tones_from_bits(&p.bits);
        let freq = 1500.0;
        // A clean slot: signal starting exactly at the nominal 0.5 s offset.
        let mut dd = super::super::modulate::frame_with_signal(&tones, freq as f64, 0.5, 1000.0);
        let power = |d: &[f32]| d.iter().map(|x| (x * x) as f64).sum::<f64>();
        let before = power(&dd);
        let mut dec = Decoder::new();
        // ibest in baseband samples corresponding to dt = 0.5 s
        let ibest = (0.5 * FS2) as i64;
        dec.subtract(&mut dd, &tones, freq, ibest);
        let after = power(&dd);
        assert!(
            after < before * 0.02,
            "subtraction left {:.1}% of the power (before {before:.3e}, after {after:.3e})",
            100.0 * after / before
        );
    }
}

// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! FT4 signal-processing front end: candidate search, baseline, downsampling and fine sync.
//!
//! WSJT-X: `getcandidates4.f90`, `ft4_baseline.f90`, `ft4_downsample.f90`, `sync4d.f90`.
//!
//! Unlike FT8, FT4 finds candidates by looking for peaks in the averaged spectrum rather than
//! by correlating a sync pattern over a time/frequency grid; the time search happens later, in
//! the per-candidate decode.

use super::modulate::{ICOS4, NMAX, NSPS};
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::sync::Arc;

/// FFT length for the symbol spectra.
pub const NFFT1: usize = 2304;
pub const NH1: usize = NFFT1 / 2;
/// Coarse time-sync step: one symbol.
pub const NSTEP: usize = NSPS;
/// Number of symbol spectra.
pub const NHSYM: usize = (NMAX - NFFT1) / NSTEP;
/// Downsample factor; the baseband rate is 12000/18 = 666.67 Hz.
pub const NDOWN: usize = 18;
/// Samples in the downsampled signal.
pub const NP: usize = NMAX / NDOWN;
/// Downsampled samples per symbol.
pub const NSS: usize = NSPS / NDOWN;

/// A candidate signal found in the spectrum.
#[derive(Clone, Copy, Debug)]
pub struct Candidate {
    /// Audio frequency of tone 0 (Hz).
    pub freq: f32,
    /// Peak height above the spectral baseline.
    pub sync: f32,
}

/// Cached FFT plans and windows for FT4 decoding.
pub struct Dsp {
    fft_spec: Arc<dyn Fft<f32>>,
    fft_big: Arc<dyn Fft<f32>>,
    fft_ds: Arc<dyn Fft<f32>>,
    nuttall: Vec<f32>,
    /// Bandpass window applied to the shifted spectrum before downsampling.
    ds_window: Vec<f32>,
    /// Costas reference waveforms, one per sync block, at half the baseband rate.
    csync: [[Complex32; 2 * NSS]; 4],
    /// Spectrum of the whole slot, for repeated downsampling at different frequencies.
    big_spec: Vec<Complex32>,
}

impl Default for Dsp {
    fn default() -> Self {
        Self::new()
    }
}

impl Dsp {
    pub fn new() -> Self {
        let mut p = FftPlanner::<f32>::new();
        let pi = std::f32::consts::PI;

        let mut nuttall = vec![0f32; NFFT1];
        let (a0, a1, a2, a3) = (0.3635819f32, -0.4891775f32, 0.1365995f32, -0.0106411f32);
        for (i, w) in nuttall.iter_mut().enumerate() {
            let x = 2.0 * pi * i as f32 / NFFT1 as f32;
            *w = a0 + a1 * x.cos() + a2 * (2.0 * x).cos() + a3 * (3.0 * x).cos();
        }

        // Downsample window: a flat passband of 4 baud with half-baud cosine transitions,
        // rotated so that tone 0 lands at baseband.
        let df = 12000.0f32 / NMAX as f32;
        let baud = 12000.0f32 / NSPS as f32;
        let iwt = (0.5 * baud / df) as usize;
        let iwf = (4.0 * baud / df) as usize;
        let mut w0 = vec![0f32; NP];
        for i in 0..iwt {
            w0[i] = 0.5 * (1.0 + (pi * (iwt - 1 - i) as f32 / iwt as f32).cos());
        }
        for i in iwt..iwt + iwf {
            w0[i] = 1.0;
        }
        for i in 0..iwt {
            w0[iwt + iwf + i] = 0.5 * (1.0 + (pi * i as f32 / iwt as f32).cos());
        }
        let iws = (baud / df) as usize;
        let mut ds_window = vec![0f32; NP];
        for n in 0..NP {
            ds_window[n] = w0[(n + iws) % NP];
        }

        // Costas references: each symbol is sampled at every other baseband sample, so the
        // phase step is doubled and each symbol contributes NSS/2 points.
        let twopi = 2.0 * std::f32::consts::PI;
        let mut csync = [[Complex32::new(0.0, 0.0); 2 * NSS]; 4];
        for (b, arr) in ICOS4.iter().enumerate() {
            let mut phi = 0f32;
            let mut k = 0;
            for i in 0..4 {
                let dphi = 2.0 * twopi * arr[i] as f32 / NSS as f32;
                for _ in 0..NSS / 2 {
                    csync[b][k] = Complex32::new(phi.cos(), phi.sin());
                    phi = (phi + dphi) % twopi;
                    k += 1;
                }
            }
        }

        Dsp {
            fft_spec: p.plan_fft_forward(NFFT1),
            fft_big: p.plan_fft_forward(NMAX),
            fft_ds: p.plan_fft_inverse(NP),
            nuttall,
            ds_window,
            csync,
            big_spec: Vec::new(),
        }
    }

    /// Find candidate signals (`getcandidates4`). Returns them ordered with anything within
    /// 20 Hz of `rx_freq` first, and the spectral baseline.
    pub fn find_candidates(
        &self,
        dd: &[f32],
        freq_min: f32,
        freq_max: f32,
        syncmin: f32,
        rx_freq: f32,
        maxcand: usize,
    ) -> (Vec<Candidate>, Vec<f32>) {
        let df = 12000.0f32 / NFFT1 as f32;
        let mut savg = vec![0f32; NH1 + 1];
        let mut buf = vec![Complex32::new(0.0, 0.0); NFFT1];
        let fac = 1.0f32 / 300.0;
        for j in 0..NHSYM {
            let ia = j * NSTEP;
            if ia + NFFT1 > NMAX {
                break;
            }
            for i in 0..NFFT1 {
                buf[i] = Complex32::new(fac * dd[ia + i] * self.nuttall[i], 0.0);
            }
            self.fft_spec.process(&mut buf);
            for i in 1..=NH1 {
                savg[i] += buf[i].norm_sqr();
            }
        }
        for v in savg.iter_mut() {
            *v /= NHSYM as f32;
        }
        // 15-bin smoothing
        let mut savsm = vec![0f32; NH1 + 1];
        for i in 8..=NH1 - 7 {
            savsm[i] = savg[i - 7..=i + 7].iter().sum::<f32>() / 15.0;
        }

        let mut nfa = (freq_min / df) as usize;
        let nfa_min = (200.0 / df).round() as usize;
        if nfa < nfa_min {
            nfa = nfa_min;
        }
        let mut nfb = (freq_max / df) as usize;
        let nfb_max = (4910.0 / df).round() as usize;
        if nfb > nfb_max {
            nfb = nfb_max;
        }
        if nfb > NH1 {
            nfb = NH1;
        }
        let sbase = baseline(&mut savg, nfa, nfb);
        if (nfa..=nfb).any(|i| sbase[i] <= 0.0) {
            return (Vec::new(), sbase);
        }
        for i in nfa..=nfb {
            savsm[i] /= sbase[i];
        }

        // Tone 0 sits 1.5 baud below the spectral peak.
        let f_offset = -1.5 * 12000.0 / NSPS as f32;
        let mut cands: Vec<Candidate> = Vec::new();
        for i in nfa + 1..nfb {
            if savsm[i] >= savsm[i - 1] && savsm[i] >= savsm[i + 1] && savsm[i] >= syncmin {
                let den = savsm[i - 1] - 2.0 * savsm[i] + savsm[i + 1];
                let del = if den != 0.0 { 0.5 * (savsm[i - 1] - savsm[i + 1]) / den } else { 0.0 };
                let fpeak = (i as f32 + del) * df + f_offset;
                if !(200.0..=4910.0).contains(&fpeak) {
                    continue;
                }
                let speak = savsm[i] - 0.25 * (savsm[i - 1] - savsm[i + 1]) * del;
                cands.push(Candidate { freq: fpeak, sync: speak });
                if cands.len() == maxcand {
                    break;
                }
            }
        }
        // Candidates near the RX frequency are tried first.
        let (near, far): (Vec<_>, Vec<_>) =
            cands.into_iter().partition(|c| (c.freq - rx_freq).abs() <= 20.0);
        (near.into_iter().chain(far).collect(), sbase)
    }

    /// Compute (and cache) the spectrum of the whole slot for repeated downsampling.
    pub fn load_frame(&mut self, dd: &[f32]) {
        let mut x: Vec<Complex32> = (0..NMAX).map(|i| Complex32::new(dd[i], 0.0)).collect();
        self.fft_big.process(&mut x);
        x.truncate(NMAX / 2 + 1);
        self.big_spec = x;
    }

    /// Mix `f0` to baseband and downsample to 666.67 Hz (`ft4_downsample`).
    pub fn downsample(&self, f0: f32) -> Vec<Complex32> {
        let df = 12000.0f32 / NMAX as f32;
        let i0 = (f0 / df).round() as i64;
        let half = NMAX as i64 / 2;
        let mut c1 = vec![Complex32::new(0.0, 0.0); NP];
        if (0..=half).contains(&i0) {
            c1[0] = self.big_spec[i0 as usize];
        }
        for i in 1..=NP / 2 {
            let hi = i0 + i as i64;
            if (0..=half).contains(&hi) {
                c1[i] = self.big_spec[hi as usize];
            }
            let lo = i0 - i as i64;
            if (0..=half).contains(&lo) {
                c1[NP - i] = self.big_spec[lo as usize];
            }
        }
        let scale = 1.0 / NP as f32;
        for i in 0..NP {
            c1[i] *= self.ds_window[i] * scale;
        }
        self.fft_ds.process(&mut c1);
        c1
    }

    /// Sync power of a downsampled signal starting at sample `i0` (`sync4d`). `ctwk`, when
    /// given, applies a small frequency tweak.
    pub fn sync_power(&self, cd0: &[Complex32], i0: i64, ctwk: Option<&[Complex32]>) -> f32 {
        let fac = 1.0 / (2.0 * NSS as f32);
        let mut sync = 0f32;
        for (b, start) in [(0usize, i0), (1, i0 + 33 * NSS as i64), (2, i0 + 66 * NSS as i64), (3, i0 + 99 * NSS as i64)] {
            let mut cs = self.csync[b];
            if let Some(tw) = ctwk {
                for k in 0..2 * NSS {
                    cs[k] *= tw[k];
                }
            }
            let span = 4 * NSS as i64;
            let mut z = Complex32::new(0.0, 0.0);
            if start >= 0 && start + span - 1 <= NP as i64 - 1 {
                for k in 0..2 * NSS {
                    z += cd0[(start + 2 * k as i64) as usize] * cs[k].conj();
                }
            } else if start < 0 {
                // Partially before the start of the buffer: use what is available.
                let npts = ((start + span - 1) / 2) as i64;
                if npts > 16 {
                    let off = 2 * NSS - npts as usize;
                    for k in 0..npts as usize {
                        let idx = 2 * k as i64;
                        if idx <= start + span - 1 {
                            z += cd0[idx as usize] * cs[off + k].conj();
                        }
                    }
                }
            } else {
                // Partially past the end.
                let npts = (NP as i64 - start) / 2;
                if npts > 16 {
                    for k in 0..npts as usize {
                        z += cd0[(start + 2 * k as i64) as usize] * cs[k].conj();
                    }
                }
            }
            sync += ((z * fac).norm_sqr()).sqrt();
        }
        sync
    }
}

/// Fit a polynomial baseline to the lower envelope of the spectrum (`ft4_baseline`).
/// Unlike the FT8 version this returns the baseline in *linear* power, not dB.
fn baseline(s: &mut [f32], nfa: usize, nfb: usize) -> Vec<f32> {
    let df = 12000.0f32 / NFFT1 as f32;
    let ia = std::cmp::max((200.0 / df).round() as usize, nfa);
    let ib = std::cmp::min(NH1, nfb);
    if ib <= ia {
        return vec![0f32; NH1 + 1];
    }
    for i in ia..=ib {
        s[i] = 10.0 * s[i].max(1e-30).log10();
    }
    let nseg = 10usize;
    let npct = 10usize;
    let nterms = 5usize;
    let nlen = (ib - ia + 1) / nseg;
    let i0 = ((ib - ia + 1) / 2) as f64;
    let mut x: Vec<f64> = Vec::new();
    let mut y: Vec<f64> = Vec::new();
    for n in 0..nseg {
        let ja = ia + n * nlen;
        let jb = ja + nlen - 1;
        let mut tmp: Vec<f32> = s[ja..=jb].to_vec();
        tmp.sort_by(|a, b| a.partial_cmp(b).unwrap_or(std::cmp::Ordering::Equal));
        let mut j = (nlen as f32 * 0.01 * npct as f32).round() as usize;
        j = j.clamp(1, nlen);
        let base = tmp[j - 1];
        for i in ja..=jb {
            if s[i] <= base && x.len() < 1000 {
                x.push(i as f64 - i0);
                y.push(s[i] as f64);
            }
        }
    }
    let a = crate::dsp_util::polyfit(&x, &y, nterms);
    let mut sbase = vec![0f32; NH1 + 1];
    for i in ia..=ib {
        let t = i as f64 - i0;
        let v = a[0] + t * (a[1] + t * (a[2] + t * (a[3] + t * a[4]))) + 0.65;
        sbase[i] = 10f64.powf(v / 10.0) as f32;
    }
    sbase
}

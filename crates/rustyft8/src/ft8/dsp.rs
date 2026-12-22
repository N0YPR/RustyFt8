// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Signal-processing front end of the FT8 decoder: symbol spectra, baseline estimation,
//! candidate search, downsampling and fine synchronisation.
//!
//! Ported from WSJT-X `find_candidates.f90`, `sync_power.f90`, `ft8_downsample.f90`,
//! `get_spectrum_baseline.f90`, `baseline.f90`.

use crate::ft8::modulate::{ICOS7, NMAX, NSPS};
use crate::dsp_util::polyfit;
use rustfft::{num_complex::Complex32, Fft, FftPlanner};
use std::sync::Arc;

pub const NFFT1: usize = 2 * NSPS; // 3840
pub const NH1: usize = NFFT1 / 2; // 1920
pub const NSTEP: usize = NSPS / 4; // 480
pub const NHSYM: usize = NMAX / NSTEP - 3; // 372
pub const NDOWN: usize = 60;
pub const NFFT_BIG: usize = 192_000;
pub const NFFT_DS: usize = 3200;
pub const NP2: usize = 2812;

/// A decoding candidate from the coarse sync search.
#[derive(Clone, Copy, Debug)]
pub struct Candidate {
    pub freq: f32,
    pub dt: f32,
    pub sync: f32,
}

/// Cached FFT plans and scratch state for one decoder instance.
pub struct Dsp {
    fft_3840: Arc<dyn Fft<f32>>,
    fft_big: Arc<dyn Fft<f32>>,
    fft_ds_inv: Arc<dyn Fft<f32>>,
    fft_32: Arc<dyn Fft<f32>>,
    pub fft_nmax: Arc<dyn Fft<f32>>,
    pub ifft_nmax: Arc<dyn Fft<f32>>,
    taper: [f32; 101],
    csync: [[Complex32; 32]; 7],
    nuttall: Vec<f32>,
    /// Spectrum of the whole 15 s frame (bins 0..=96000) for `ft8_downsample`.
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
        let fft_3840 = p.plan_fft_forward(NFFT1);
        let fft_big = p.plan_fft_forward(NFFT_BIG);
        let fft_ds_inv = p.plan_fft_inverse(NFFT_DS);
        let fft_32 = p.plan_fft_forward(32);
        let fft_nmax = p.plan_fft_forward(NMAX);
        let ifft_nmax = p.plan_fft_inverse(NMAX);
        let mut taper = [0f32; 101];
        let pi = 4.0f32 * 1.0f32.atan();
        for (i, t) in taper.iter_mut().enumerate() {
            *t = 0.5 * (1.0 + (i as f32 * pi / 100.0).cos());
        }
        let twopi = 8.0f32 * 1.0f32.atan();
        let mut csync = [[Complex32::new(0.0, 0.0); 32]; 7];
        for i in 0..7 {
            let mut phi = 0f32;
            let dphi = twopi * ICOS7[i] as f32 / 32.0;
            for j in 0..32 {
                csync[i][j] = Complex32::new(phi.cos(), phi.sin());
                phi = (phi + dphi) % twopi;
            }
        }
        // Nuttall window for baseline spectra
        let mut nuttall = vec![0f32; NFFT1];
        let (a0, a1, a2, a3) = (0.3635819f32, -0.4891775f32, 0.1365995f32, -0.0106411f32);
        for (i, w) in nuttall.iter_mut().enumerate() {
            let x = 2.0 * pi * i as f32 / NFFT1 as f32;
            *w = a0 + a1 * x.cos() + a2 * (2.0 * x).cos() + a3 * (3.0 * x).cos();
        }
        let sum: f32 = nuttall.iter().sum();
        for w in nuttall.iter_mut() {
            *w = *w / sum * (NSPS as f32 * 2.0) / 300.0;
        }
        Dsp {
            fft_3840,
            fft_big,
            fft_ds_inv,
            fft_32,
            fft_nmax,
            ifft_nmax,
            taper,
            csync,
            nuttall,
            big_spec: Vec::new(),
        }
    }

    /// Spectrum baseline in dB (indexed by 3.125 Hz bin, 1-based like the Fortran).
    pub fn spectrum_baseline(&self, dd: &[f32], freq_min: &mut i32, freq_max: &mut i32) -> Vec<f32> {
        const NST: usize = NFFT1 / 2;
        let mut savg = vec![0f32; NH1 + 1];
        let mut buf = vec![Complex32::new(0.0, 0.0); NFFT1];
        for j in 0..93 {
            let ia = j * NST;
            let ib = ia + NFFT1;
            if ib > NMAX {
                break;
            }
            for i in 0..NFFT1 {
                buf[i] = Complex32::new(dd[ia + i] * self.nuttall[i], 0.0);
            }
            self.fft_3840.process(&mut buf);
            for i in 1..=NH1 {
                savg[i] += buf[i].norm_sqr();
            }
        }
        let nwin = *freq_max - *freq_min;
        if *freq_min < 100 {
            *freq_min = 100;
            if nwin < 100 {
                *freq_max = *freq_min + nwin;
            }
        }
        if *freq_max > 4910 {
            *freq_max = 4910;
            if nwin < 100 {
                *freq_min = *freq_max - nwin;
            }
        }
        let sb = baseline(&mut savg, *freq_min, *freq_max);
        sb
    }

    /// Coarse sync search over the whole frame. WSJT-X: `sync8`.
    /// Returns candidates sorted as WSJT-X does, and the spectral baseline.
    pub fn find_candidates(
        &self,
        dd: &[f32],
        nfa_in: i32,
        nfb_in: i32,
        syncmin: f32,
        rx_freq: f32,
        maxcand: usize,
    ) -> (Vec<Candidate>, Vec<f32>) {
        const JZ: i32 = 62;
        const MAXPRECAND: usize = 1000;
        let mut freq_min = nfa_in;
        let mut freq_max = nfb_in;

        // Symbol spectra: s[j][i], 1-based i in 1..=NH1, j in 1..=NHSYM
        let w = NH1 + 1;
        let mut s = vec![0f32; (NHSYM + 1) * w];
        let fac = 1.0f32 / 300.0;
        let mut buf = vec![Complex32::new(0.0, 0.0); NFFT1];
        for j in 1..=NHSYM {
            let ia = (j - 1) * NSTEP;
            for i in 0..NSPS {
                buf[i] = Complex32::new(fac * dd[ia + i], 0.0);
            }
            for b in buf[NSPS..].iter_mut() {
                *b = Complex32::new(0.0, 0.0);
            }
            self.fft_3840.process(&mut buf);
            for i in 1..=NH1 {
                s[j * w + i] = buf[i].norm_sqr();
            }
        }
        let sbase = self.spectrum_baseline(dd, &mut freq_min, &mut freq_max);

        let df = 12000.0f32 / NFFT1 as f32; // 3.125
        let tstep = NSTEP as f32 / 12000.0;
        let ia = std::cmp::max(1, (freq_min as f32 / df).round() as i32);
        let ib = (freq_max as f32 / df).round() as i32;
        let nssy = (NSPS / NSTEP) as i32; // 4
        let nfos = (NFFT1 / NSPS) as i32; // 2
        let jstrt = (0.5f32 / tstep) as i32; // 12

        let nj = (2 * JZ + 1) as usize;
        let mut sync2d = vec![0f32; (NH1 + 1) * nj];
        let sidx = |i: i32, m: i32| -> f32 { s[m as usize * w + i as usize] };
        for i in ia..=ib {
            for j in -JZ..=JZ {
                let (mut ta, mut tb, mut tc) = (0f32, 0f32, 0f32);
                let (mut t0a, mut t0b, mut t0c) = (0f32, 0f32, 0f32);
                for n in 0..7i32 {
                    let m = j + jstrt + nssy * n;
                    let tone = ICOS7[n as usize] as i32;
                    if m >= 1 && m <= NHSYM as i32 {
                        ta += sidx(i + nfos * tone, m);
                        let mut sm = 0f32;
                        for k in 0..7 {
                            sm += sidx(i + nfos * k, m);
                        }
                        t0a += sm;
                    }
                    let mb = m + nssy * 36;
                    if mb >= 1 && mb <= NHSYM as i32 {
                        tb += sidx(i + nfos * tone, mb);
                        let mut sm = 0f32;
                        for k in 0..7 {
                            sm += sidx(i + nfos * k, mb);
                        }
                        t0b += sm;
                    }
                    let mc = m + nssy * 72;
                    if mc >= 1 && mc <= NHSYM as i32 {
                        tc += sidx(i + nfos * tone, mc);
                        let mut sm = 0f32;
                        for k in 0..7 {
                            sm += sidx(i + nfos * k, mc);
                        }
                        t0c += sm;
                    }
                }
                let t = ta + tb + tc;
                let t0 = (t0a + t0b + t0c - t) / 6.0;
                let sync_abc = t / t0;
                let t = tb + tc;
                let t0 = (t0b + t0c - t) / 6.0;
                let sync_bc = t / t0;
                let v = if sync_abc >= sync_bc || sync_bc.is_nan() { sync_abc } else { sync_bc };
                sync2d[i as usize * nj + (j + JZ) as usize] = v;
            }
        }

        let mlag = 13i32;
        let mlag2 = JZ;
        let mut red = vec![0f32; NH1 + 2];
        let mut red2 = vec![0f32; NH1 + 2];
        let mut jpeak = vec![0i32; NH1 + 2];
        let mut jpeak2 = vec![0i32; NH1 + 2];
        let argmax = |i: i32, lo: i32, hi: i32| -> i32 {
            let mut best = lo;
            let mut bv = sync2d[i as usize * nj + (lo + JZ) as usize];
            for j in lo + 1..=hi {
                let v = sync2d[i as usize * nj + (j + JZ) as usize];
                if v > bv {
                    bv = v;
                    best = j;
                }
            }
            best
        };
        for i in ia..=ib {
            let jp = argmax(i, -mlag, mlag);
            jpeak[i as usize] = jp;
            red[i as usize] = sync2d[i as usize * nj + (jp + JZ) as usize];
            let jp2 = argmax(i, -mlag2, mlag2);
            jpeak2[i as usize] = jp2;
            red2[i as usize] = sync2d[i as usize * nj + (jp2 + JZ) as usize];
        }
        let iz = (ib - ia + 1) as usize;
        let npctile = (0.40f32 * iz as f32).round() as usize;
        if npctile < 1 {
            return (Vec::new(), sbase);
        }
        let argsort = |v: &[f32]| -> Vec<usize> {
            let mut idx: Vec<usize> = (0..v.len()).collect();
            idx.sort_by(|&a, &b| {
                v[a].partial_cmp(&v[b]).unwrap_or(std::cmp::Ordering::Equal).then(a.cmp(&b))
            });
            idx
        };
        let red_seg: Vec<f32> = red[ia as usize..=ib as usize].to_vec();
        let indx = argsort(&red_seg);
        let mut ibase = (indx[npctile - 1] as i32) + ia;
        ibase = ibase.clamp(1, NH1 as i32);
        let base = red[ibase as usize];
        for r in red.iter_mut() {
            *r /= base;
        }
        let red2_seg: Vec<f32> = red2[ia as usize..=ib as usize].to_vec();
        let indx2 = argsort(&red2_seg);
        let mut ibase2 = (indx2[npctile - 1] as i32) + ia;
        ibase2 = ibase2.clamp(1, NH1 as i32);
        let base2 = red2[ibase2 as usize];
        for r in red2.iter_mut() {
            *r /= base2;
        }

        let mut cand0: Vec<[f32; 3]> = Vec::new();
        for ii in 1..=std::cmp::min(MAXPRECAND, iz) {
            let n = (ia as usize) + indx[iz - ii]; // descending order
            if cand0.len() >= MAXPRECAND {
                break;
            }
            if red[n] >= syncmin && !red[n].is_nan() {
                cand0.push([n as f32 * df, (jpeak[n] as f32 - 0.5) * tstep, red[n]]);
            }
            if (jpeak2[n] - jpeak[n]).abs() == 0 {
                continue;
            }
            if cand0.len() >= MAXPRECAND {
                break;
            }
            if red2[n] >= syncmin && !red2[n].is_nan() {
                cand0.push([n as f32 * df, (jpeak2[n] as f32 - 0.5) * tstep, red2[n]]);
            }
        }
        let ncand = cand0.len();

        // Keep only the best of near-duplicate candidates.
        for i in 0..ncand {
            if i >= 1 {
                for j in 0..i {
                    let fdiff = cand0[i][0].abs() - cand0[j][0].abs();
                    let tdiff = (cand0[i][1] - cand0[j][1]).abs();
                    if fdiff.abs() < 4.0 && tdiff < 0.04 {
                        if cand0[i][2] >= cand0[j][2] {
                            cand0[j][2] = 0.0;
                        }
                        if cand0[i][2] < cand0[j][2] {
                            cand0[i][2] = 0.0;
                        }
                    }
                }
            }
        }

        // Sort by sync, putting candidates within 10 Hz of rx_freq first.
        let sync_vals: Vec<f32> = cand0.iter().map(|c| c[2]).collect();
        let order = argsort(&sync_vals);
        let mut out: Vec<Candidate> = Vec::new();
        for i in 0..ncand {
            if (cand0[i][0] - rx_freq).abs() <= 10.0 && cand0[i][2] >= syncmin {
                out.push(Candidate { freq: cand0[i][0], dt: cand0[i][1], sync: cand0[i][2] });
                cand0[i][2] = 0.0;
            }
        }
        for i in (0..ncand).rev() {
            let j = order[i];
            if cand0[j][2] >= syncmin {
                out.push(Candidate {
                    freq: cand0[j][0].abs(),
                    dt: cand0[j][1],
                    sync: cand0[j][2],
                });
                if out.len() >= maxcand {
                    break;
                }
            }
        }
        (out, sbase)
    }

    /// Compute (and cache) the spectrum of the entire frame for subsequent downsampling.
    pub fn load_frame(&mut self, dd: &[f32]) {
        let mut x = vec![Complex32::new(0.0, 0.0); NFFT_BIG];
        for i in 0..NMAX {
            x[i] = Complex32::new(dd[i], 0.0);
        }
        self.fft_big.process(&mut x);
        x.truncate(NFFT_BIG / 2 + 1);
        self.big_spec = x;
    }

    /// Downconvert to a complex 200 Hz signal centred on `f0` (`ft8_downsample`).
    pub fn downsample(&self, f0: f32) -> Vec<Complex32> {
        let df = 12000.0f32 / NFFT_BIG as f32;
        let baud = 12000.0f32 / NSPS as f32;
        let i0 = (f0 / df).round() as i64;
        let ft = f0 + 8.5 * baud;
        let it = std::cmp::min((ft / df).round() as i64, (NFFT_BIG / 2) as i64);
        let fb = f0 - 1.5 * baud;
        let ib = std::cmp::max(1, (fb / df).round() as i64);
        let mut c1 = vec![Complex32::new(0.0, 0.0); NFFT_DS];
        let mut k = 0usize;
        for i in ib..=it {
            c1[k] = self.big_spec[i as usize];
            k += 1;
        }
        for i in 0..=100usize {
            c1[i] *= self.taper[100 - i];
        }
        for t in 0..=100usize {
            c1[k - 1 - 100 + t] *= self.taper[t];
        }
        // cshift: result[n] = c1[(n + shift) mod N]
        let shift = ((i0 - ib).rem_euclid(NFFT_DS as i64)) as usize;
        let mut c2 = vec![Complex32::new(0.0, 0.0); NFFT_DS];
        for n in 0..NFFT_DS {
            c2[n] = c1[(n + shift) % NFFT_DS];
        }
        self.fft_ds_inv.process(&mut c2);
        let fac = 1.0f32 / ((NFFT_BIG as f32) * (NFFT_DS as f32)).sqrt();
        for c in c2.iter_mut() {
            *c *= fac;
        }
        c2
    }

    /// Sync power of a downsampled signal at start sample `i0`. WSJT-X: `sync8d`.
    pub fn sync_power(&self, cd0: &[Complex32], i0: i32, ctwk: Option<&[Complex32; 32]>) -> f32 {
        let mut sync = 0f32;
        for i in 0..7i32 {
            let i1 = i0 + i * 32;
            let i2 = i1 + 36 * 32;
            let i3 = i1 + 72 * 32;
            let mut cs2 = self.csync[i as usize];
            if let Some(tw) = ctwk {
                for k in 0..32 {
                    cs2[k] = tw[k] * cs2[k];
                }
            }
            let corr = |start: i32| -> f32 {
                if start >= 0 && start + 31 <= NP2 as i32 - 1 {
                    let mut z = Complex32::new(0.0, 0.0);
                    for k in 0..32 {
                        z += cd0[start as usize + k] * cs2[k].conj();
                    }
                    z.norm_sqr()
                } else {
                    0.0
                }
            };
            sync += corr(i1) + corr(i2) + corr(i3);
        }
        sync
    }

    /// 32-point forward FFT of one symbol.
    pub fn symbol_fft(&self, buf: &mut [Complex32; 32]) {
        self.fft_32.process(buf);
    }
}

/// `baseline`: fit a low-order polynomial to the lower envelope of the (dB) spectrum.
fn baseline(s: &mut [f32], freq_min: i32, freq_max: i32) -> Vec<f32> {
    let df = 12000.0f32 / 3840.0;
    let ia = std::cmp::max(1, (freq_min as f32 / df).round() as i32) as usize;
    let ib = (freq_max as f32 / df).round() as usize;
    for i in ia..=ib {
        s[i] = 10.0 * s[i].log10();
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
        // pctile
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
    let a = polyfit(&x, &y, nterms);
    let mut sbase = vec![0f32; NH1 + 1];
    for i in ia..=ib {
        let t = i as f64 - i0;
        let v = a[0] + t * (a[1] + t * (a[2] + t * (a[3] + t * a[4])));
        sbase[i] = (v + 0.65) as f32;
    }
    sbase
}


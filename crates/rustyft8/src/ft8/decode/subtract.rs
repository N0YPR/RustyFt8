// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Removing a decoded signal from the audio so that weaker signals hidden beneath it can be
//! decoded in a later pass (WSJT-X `subtractft8.f90`).

use super::*;

impl Decoder {
    fn ensure_filter(&mut self) {
        if self.cw_filter.is_some() {
            return;
        }
        let pi = 4.0f32 * 1.0f32.atan();
        let nfft = NMAX;
        let mut window = vec![0f32; NFILT + 1];
        let mut sumw = 0f32;
        for (k, w) in window.iter_mut().enumerate() {
            let j = k as i32 - (NFILT / 2) as i32;
            let c = (pi * j as f32 / NFILT as f32).cos();
            *w = c * c;
            sumw += *w;
        }
        let mut cw0 = vec![Complex32::new(0.0, 0.0); nfft];
        for k in 0..=NFILT {
            cw0[k] = Complex32::new(window[k] / sumw, 0.0);
        }
        // cshift(cw, NFILT/2+1): result[n] = cw[(n + 2001) mod N]
        let mut cw = vec![Complex32::new(0.0, 0.0); nfft];
        for n in 0..nfft {
            cw[n] = cw0[(n + NFILT / 2 + 1) % nfft];
        }
        self.dsp.fft_nmax.process(&mut cw);
        let fac = 1.0 / nfft as f32;
        for c in cw.iter_mut() {
            *c *= fac;
        }
        let mut endc = vec![0f32; NFILT / 2 + 1];
        for t in 0..=NFILT / 2 {
            // sum(window(t:NFILT/2)) in the Fortran -NFILT/2..NFILT/2 indexing
            let s: f32 = (t..=NFILT / 2).map(|m| window[m + NFILT / 2]).sum();
            endc[t] = 1.0 / (1.0 - s / sumw);
        }
        self.cw_filter = Some(cw);
        self.end_correction = endc;
    }

    /// Subtract a decoded signal from `dd` (`subtractft8` with `lrefinedt = false`).
    pub fn subtract(&mut self, dd: &mut [f32], itone: &[u8; NN], freq: f32, dt: f32) {
        self.subtract_refined(dd, itone, freq, dt, false);
    }

    /// One subtraction trial at time offset `idt` samples: returns the residual audio and the
    /// residual power in the signal's band (the latter only when `want_power`).
    /// WSJT-X: the sqf() internal function of subtractft8.
    fn subtract_trial(
        &mut self,
        dd0: &[f32],
        cref: &[Complex32],
        freq: f32,
        dt: f32,
        idt: i64,
        want_power: bool,
    ) -> (Vec<f32>, f32) {
        let nframe = NN * 1920;
        let nstart = (dt * 12000.0 + 1.0) as i64 + idt; // 1-based like the Fortran
        let mut dd = dd0.to_vec();
        let mut cfilt = vec![Complex32::new(0.0, 0.0); NMAX];
        for i in 0..nframe {
            let j = nstart - 1 + i as i64;
            if j >= 0 && (j as usize) < NMAX {
                cfilt[i] = Complex32::new(dd0[j as usize], 0.0) * cref[i].conj();
            }
        }
        self.dsp.fft_nmax.process(&mut cfilt);
        let cw = self.cw_filter.as_ref().unwrap();
        for i in 0..NMAX {
            cfilt[i] *= cw[i];
        }
        self.dsp.ifft_nmax.process(&mut cfilt);
        for t in 0..=NFILT / 2 {
            cfilt[t] *= self.end_correction[t];
            cfilt[nframe - 1 - t] *= self.end_correction[t];
        }
        let mut x = vec![Complex32::new(0.0, 0.0); if want_power { NMAX } else { 0 }];
        for i in 0..nframe {
            let j = nstart - 1 + i as i64;
            if j >= 0 && (j as usize) < NMAX {
                let z = cfilt[i] * cref[i];
                dd[j as usize] -= 2.0 * z.re;
                if want_power {
                    x[i] = Complex32::new(dd[j as usize], 0.0);
                }
            }
        }
        let mut sqq = 0f32;
        if want_power {
            self.dsp.fft_nmax.process(&mut x);
            let df = 12000.0f32 / NMAX as f32;
            let ia = ((freq - 1.5 * 6.25) / df) as usize;
            let ib = ((freq + 8.5 * 6.25) / df) as usize;
            for i in ia..=ib {
                sqq += x[i].norm_sqr();
            }
        }
        (dd, sqq)
    }

    /// Subtract a decoded signal, optionally refining its start time by minimising the residual
    /// power (`subtractft8` with `lrefinedt`).
    pub fn subtract_refined(
        &mut self,
        dd: &mut [f32],
        itone: &[u8; NN],
        freq: f32,
        dt: f32,
        refine: bool,
    ) {
        self.ensure_filter();
        let cref = gen_cwave(itone, freq as f64);
        let mut idt = 0i64;
        if refine {
            let (_, sqa) = self.subtract_trial(dd, &cref, freq, dt, -90, true);
            let (_, sqb) = self.subtract_trial(dd, &cref, freq, dt, 90, true);
            let (_, sq0) = self.subtract_trial(dd, &cref, freq, dt, 0, true);
            let b = sqb - sqa;
            let c = sqb + sqa - 2.0 * sq0;
            let dx = -b / (2.0 * c);
            if dx.abs() > 1.0 || dx.is_nan() {
                return; // no acceptable minimum: do not subtract
            }
            idt = (90.0 * dx).round() as i64;
        }
        let (res, _) = self.subtract_trial(dd, &cref, freq, dt, idt, false);
        dd.copy_from_slice(&res);
    }
}

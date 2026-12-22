// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The "a8" list decoder: at the RX frequency, correlate the audio against every message the
//! configured DX station is likely to send (WSJT-X `ft8_a8d.f90`).

use super::*;

impl Decoder {
    /// `ft8_a8d`: list decoding at the RX frequency for MyCall/DxCall/DxGrid.
    pub(crate) fn decode_a8(
        &mut self,
        dd: &[f32],
        mycall: &str,
        dxcall: &str,
        dxgrid: &str,
        freq_in: f32,
    ) -> Option<Decoded> {
        const NZZ: usize = 3200;
        const NH: i64 = (NZZ / 2) as i64;
        const NWAVE: usize = NN * 32;
        self.dsp.load_frame(dd);
        let freq = freq_in;
        let cd = self.dsp.downsample(freq);
        let fac = 1.0e-6f32;
        let df = 200.0f32 / NZZ as f32;
        let dt = 1.0f32 / 200.0;
        let mut planner = FftPlanner::<f32>::new();
        let fft = planner.plan_fft_forward(NZZ);
        let fft32 = planner.plan_fft_forward(32);

        let std_my = is_std_call(mycall);
        let std_his = is_std_call(dxcall);
        let grid4: String = dxgrid.chars().take(4).collect();

        let mut sbest = 0f32;
        let mut tbest = 0f32;
        let mut fbest = 0f32;
        let mut msgbest = String::new();
        let mut itone_best = [0u8; NN];
        let mut s1 = vec![0f32; NZZ + 1];
        let mut s = vec![0f32; NZZ + 1]; // index j+NH for j in -NH..=NH
        let mut s0 = vec![0f32; NZZ + 1];
        let mut cd0 = vec![Complex32::new(0.0, 0.0); NZZ];

        for imsg in 1..=206usize {
            // getmsg
            let isnr = if imsg >= 7 { -50 + ((imsg - 7) / 2) as i32 } else { 0 };
            let mut msg = format!("{} {}", mycall, dxcall);
            if !std_my {
                if imsg == 1 || imsg >= 6 {
                    msg = format!("<{}> {}", mycall, dxcall);
                }
                if (2..=4).contains(&imsg) {
                    msg = format!("{} <{}>", mycall, dxcall);
                }
            } else if !std_his {
                if imsg <= 4 || imsg == 6 {
                    msg = format!("<{}> {}", mycall, dxcall);
                }
                if imsg >= 7 {
                    msg = format!("{} <{}>", mycall, dxcall);
                }
            }
            match imsg {
                2 => msg.push_str(" RRR"),
                3 => msg.push_str(" RR73"),
                4 => msg.push_str(" 73"),
                5 => {
                    msg = if std_his { format!("CQ {} {}", dxcall, grid4) } else { format!("CQ {}", dxcall) };
                }
                6 if std_his => msg = format!("{} {}", msg, grid4),
                _ => {}
            }
            if imsg >= 7 {
                let r = format!("{:+03}", isnr);
                msg = if imsg & 1 == 1 { format!("{} {}", msg, r) } else { format!("{} R{}", msg, r) };
            }
            if isnr.abs() > 30 {
                msg = String::new();
            }
            let msg = msg.trim_end().to_string();

            let p = pack77(&msg, &mut self.ctx);
            let itone = match unpack77(&p.bits, false, &mut self.ctx) {
                Some(_) => tones_from_bits(&p.bits),
                None => [0u8; NN],
            };
            let mut cwave = gen_cwave_ds(&itone);
            cwave.resize(NZZ, Complex32::new(0.0, 0.0));

            let mut spk = 0f32;
            let mut fpk = 0f32;
            let mut tpk = 0f32;
            let mut lagpk = 0i32;
            let (mut lag1, mut lag2, mut lagstep) = (-200i32, 200i32, 4i32);
            for iter in 1..=2 {
                if iter == 2 {
                    lag1 = lagpk - 8;
                    lag2 = lagpk + 8;
                    lagstep = 1;
                }
                let mut lag = lag1;
                while lag <= lag2 {
                    for i in 0..NWAVE {
                        let j = i as i32 + lag + 100;
                        cd0[i] = if j >= 0 && (j as usize) <= NWAVE - 1 {
                            cd[j as usize] * cwave[i].conj()
                        } else {
                            Complex32::new(0.0, 0.0)
                        };
                    }
                    for c in cd0[NWAVE..].iter_mut() {
                        *c = Complex32::new(0.0, 0.0);
                    }
                    fft.process(&mut cd0);
                    for i in 0..NZZ {
                        let j: i64 = if (i as i64) > NH { i as i64 - NZZ as i64 } else { i as i64 };
                        s[(j + NH) as usize] = fac * cd0[i].norm_sqr();
                    }
                    // smo121 over the NZZ+1 points s(-NH..NH)
                    let mut x0 = s[0];
                    for i in 1..NZZ {
                        let x1 = s[i];
                        s[i] = 0.5 * s[i] + 0.25 * (x0 + s[i + 1]);
                        x0 = x1;
                    }
                    for jj in 0..=NZZ {
                        if s[jj] > spk {
                            spk = s[jj];
                            fpk = (jj as i64 - NH) as f32 * df + freq;
                            lagpk = lag;
                            tpk = lag as f32 * dt;
                            s0.copy_from_slice(&s);
                        }
                    }
                    lag += lagstep;
                }
            }
            if spk > sbest {
                sbest = spk;
                fbest = fpk;
                tbest = tpk;
                msgbest = msg.clone();
                itone_best = itone;
                s1.copy_from_slice(&s0);
            }
        }

        let a1 = freq - fbest;
        if a1.abs() > 5.0 {
            return None;
        }
        // Re-centre the spectrum (only a(1) is non-zero: a pure frequency shift).
        let mut cdt = cd.clone();
        {
            // WSJT-X twkfreq1 uses this exact single-precision constant; keep it for fidelity.
            #[allow(clippy::approx_constant)]
            let twopi = 6.283185307f32;
            let mut w = Complex32::new(1.0, 0.0);
            let dphi = a1 * (twopi / 200.0);
            let wstep = Complex32::new(dphi.cos(), dphi.sin());
            for c in cdt.iter_mut() {
                w *= wstep;
                *c *= w;
            }
        }
        let xdt = tbest;
        let c = |j: i64| (j + NH) as usize;
        let mut ave = 0f32;
        for j in -200..=-100 {
            ave += s1[c(j)];
        }
        for j in 100..=200 {
            ave += s1[c(j)];
        }
        ave /= 202.0;
        for v in s1.iter_mut() {
            *v = *v / ave - 1.0;
        }
        let mut s1pk = f32::NEG_INFINITY;
        for j in -32..=32 {
            s1pk = s1pk.max(s1[c(j)]);
        }
        let mut sig = 0f32;
        let mut nsig = 0;
        for j in -32..=32 {
            if s1[c(j)] < 0.5 * s1pk {
                continue;
            }
            sig += s1[c(j)];
            nsig += 1;
        }
        sig /= nsig as f32;
        let mut xsnr = db(sig) - 35.0;
        if xsnr < -30.0 {
            xsnr = -30.0;
        }

        if msgbest.is_empty() {
            return None;
        }
        // Probability of a correct decode
        let mut plog = 0f32;
        let mut nhard = 0;
        let mut nsum = 0;
        let (mut sum_sync, mut sum_sig, mut sum_big) = (0f32, 0f32, 0f32);
        for k in 1..=NN {
            let i0 = 32 * (k as i64 - 1) + ((tbest + 0.5) / 0.005).round() as i64;
            let mut csymb = [Complex32::new(0.0, 0.0); 32];
            for i in 0..32i64 {
                if i0 + i >= 0 && i0 + i <= NZZ as i64 - 1 {
                    csymb[i as usize] = cdt[(i0 + i) as usize];
                }
            }
            fft32.process(&mut csymb);
            let mut tone_mags = [0f32; 8];
            for i in 0..8 {
                tone_mags[i] = csymb[i].norm_sqr();
            }
            let s8sum: f32 = tone_mags.iter().sum();
            let tk = itone_best[k - 1] as usize;
            if s8sum > 0.0 {
                let pr = tone_mags[tk] / s8sum;
                plog += pr.ln();
                nsum += 1;
            }
            let mut ipk = 0;
            for i in 1..8 {
                if tone_mags[i] > tone_mags[ipk] {
                    ipk = i;
                }
            }
            if ipk != tk {
                nhard += 1;
            }
            if k <= 7 || (37..=43).contains(&k) || k >= 73 {
                sum_sync += tone_mags[tk];
            } else {
                sum_sig += tone_mags[tk];
            }
            sum_big += tone_mags[ipk];
        }
        if nsum < NN {
            plog += (NN - nsum) as f32 * 0.125f32.ln();
        }
        let sigobig = (sum_sync + sum_sig) / sum_big;
        if nhard > 54 || plog < -159.0 || sigobig < 0.71 {
            return None;
        }
        let mut qual = 1.0;
        if plog < -147.0 {
            qual = 0.16;
        }
        Some(Decoded {
            message: msgbest,
            snr: xsnr.round() as i32,
            dt: xdt,
            freq: fbest,
            sync: 10.0,
            ap_type: 8,
            quality: qual,
        })
    }
}

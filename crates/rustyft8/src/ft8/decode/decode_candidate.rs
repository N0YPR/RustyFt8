// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Decoding one candidate: fine synchronisation, soft-decision demodulation, and the LDPC/OSD
//! decoding passes. A close port of WSJT-X `decode_candidate.f90`, kept in one piece so it can be audited
//! line by line against the Fortran.

use super::*;

impl Decoder {
    /// Fine time/frequency synchronisation and symbol extraction shared by `decode_candidate` and the
    /// a7 decoder. `xdt_in` is the coarse DT estimate (s, relative to the 0.5 s offset).
    /// WSJT-X: the sync block of ft8b.
    pub(crate) fn sync_symbols(&mut self, freq_in: f32, xdt_in: f32) -> Symbols {
        let fs2 = 12000.0f32 / 60.0;
        let dt2 = 1.0 / fs2;
        let twopi = 8.0f32 * 1.0f32.atan();
        let mut freq = freq_in;
        let mut cd0 = self.dsp.downsample(freq);

        let i0 = ((xdt_in + 0.5) * fs2).round() as i32;
        let mut smax = 0f32;
        let mut ibest = 0i32;
        for idt in i0 - 10..=i0 + 10 {
            let sync = self.dsp.sync_power(&cd0, idt, None);
            if sync > smax {
                smax = sync;
                ibest = idt;
            }
        }
        // peak up in frequency
        smax = 0.0;
        let mut delfbest = 0f32;
        for ifr in -5..=5 {
            let delf = ifr as f32 * 0.5;
            let dphi = twopi * delf * dt2;
            let mut phi = 0f32;
            let mut ctwk = [Complex32::new(0.0, 0.0); 32];
            for c in ctwk.iter_mut() {
                *c = Complex32::new(phi.cos(), phi.sin());
                phi = (phi + dphi) % twopi;
            }
            let sync = self.dsp.sync_power(&cd0, ibest, Some(&ctwk));
            if sync > smax {
                smax = sync;
                delfbest = delf;
            }
        }
        // (the tweaked copy is discarded: the signal is re-downsampled at the new frequency)
        freq += delfbest;
        cd0 = self.dsp.downsample(freq);

        let mut ss = [0f32; 9];
        for idt in -4..=4i32 {
            ss[(idt + 4) as usize] = self.dsp.sync_power(&cd0, ibest + idt, None);
        }
        let mut best = 0usize;
        for k in 1..9 {
            if ss[k] > ss[best] {
                best = k;
            }
        }
        ibest = best as i32 - 4 + ibest;
        let dt = (ibest - 1) as f32 * dt2;

        let mut symbol_spectra = [[Complex32::new(0.0, 0.0); 8]; NN];
        let mut tone_mags = [[0f32; NN]; 8];
        for k in 0..NN {
            let i1 = ibest + 32 * k as i32;
            let mut csymb = [Complex32::new(0.0, 0.0); 32];
            if i1 >= 0 && i1 + 31 <= NP2 as i32 - 1 {
                csymb.copy_from_slice(&cd0[i1 as usize..i1 as usize + 32]);
            }
            self.dsp.symbol_fft(&mut csymb);
            for t in 0..8 {
                symbol_spectra[k][t] = csymb[t] / 1e3;
                tone_mags[t][k] = csymb[t].norm();
            }
        }
        let argmax8 = |k: usize| -> usize {
            let mut b = 0;
            for t in 1..8 {
                if tone_mags[t][k] > tone_mags[b][k] {
                    b = t;
                }
            }
            b
        };
        let mut sync_score = 0;
        for k in 0..7 {
            for off in [0, 36, 72] {
                if argmax8(k + off) == ICOS7[k] as usize {
                    sync_score += 1;
                }
            }
        }
        Symbols { freq, dt, symbol_spectra, tone_mags, sync_score }
    }

    /// Fine-synchronise a candidate, demodulate and try to decode it.
    /// WSJT-X: `ft8b`.
    pub(super) fn decode_candidate(
        &mut self,
        cand: &Candidate,
        xbase: f32,
        imetric: i32,
        p: &Params,
        final_stage: bool,
    ) -> Option<Hit> {
        let sy = self.sync_symbols(cand.freq, cand.dt);
        let (freq, dt, tone_mags, sync_score) = (sy.freq, sy.dt, sy.tone_mags, sy.sync_score);
        let mut syncmin = 6;
        if imetric == 2 {
            syncmin = 7;
        }
        if p.depth <= 2 {
            syncmin = 8;
        }
        if sync_score <= syncmin {
            return None;
        }
        let Metrics { a: llra, b: llrb, c: llrc, d: llrd, e: llre } =
            soft_metrics(&sy.symbol_spectra, imetric);

        // AP bookkeeping
        let nappasses = [2usize, 2, 2, 4, 4, 3];
        let naptypes: [[i32; 4]; 6] = [
            [1, 2, 0, 0],
            [2, 3, 0, 0],
            [2, 3, 0, 0],
            [3, 4, 5, 6],
            [3, 4, 5, 6],
            [3, 1, 2, 0],
        ];
        let mut npasses = 5;
        if p.use_ap || p.contest_mode == contest::HOUND {
            npasses = if !p.ap_cq_only { 5 + 2 * nappasses[p.qso_progress.min(5)] } else { 7 };
        }

        if !final_stage {
            npasses = 5;
        }
        for ipass in 1..=npasses {
            let mut llrz = match ipass {
                1 => llra,
                2 => llrb,
                3 => llrc,
                4 => llrd,
                5 => llre,
                _ => {
                    if (ipass - 5) % 2 == 1 {
                        llra
                    } else {
                        llrc
                    }
                }
            };
            let mut apmask = [0u8; 174];
            let mut iaptype = 0;
            if ipass > 5 {
                let apmag = llrz.iter().fold(0f32, |m, &x| m.max(x.abs())) * 1.1;
                iaptype = if !p.ap_cq_only {
                    naptypes[p.qso_progress.min(5)][(ipass - 4) / 2 - 1 + 0]
                } else {
                    1
                };
                // Fortran indexes naptypes(nQSOProgress,(ipass-4)/2) with a 1-based pass slot
                if iaptype == 0 || !self.ap_setup(&mut llrz, &mut apmask, iaptype, apmag, freq, p) {
                    continue;
                }
            }
            let maxosd = if p.depth == 1 { -1 } else { 2 };
            let res = match ldpc::decode(&llrz, maxosd, 2, &apmask) {
                Some(r) => r,
                None => continue,
            };
            if res.nharderror < 0 || res.nharderror > 36 {
                continue;
            }
            if res.codeword.iter().all(|&b| b == 0) {
                continue;
            }
            let mut message77 = [0u8; 77];
            message77.copy_from_slice(&res.message91[..77]);
            let n3 = (message77[71] as u32) << 2 | (message77[72] as u32) << 1 | message77[73] as u32;
            let i3 = (message77[74] as u32) << 2 | (message77[75] as u32) << 1 | message77[76] as u32;
            if i3 > 5 || (i3 == 0 && n3 > 6) {
                continue;
            }
            if i3 == 0 && n3 == 2 {
                continue;
            }
            let msg = match unpack77(&message77, true, &mut self.ctx) {
                Some(m) => m,
                None => continue,
            };
            if (msg.contains("/R") || msg.starts_with("TU; "))
                && (1..=3).contains(&i3)
                && p.contest_mode == contest::NONE
            {
                continue;
            }
            let itone = tones_from_bits(&message77);
            let mut xsig = 0f32;
            let mut xnoi = 0f32;
            for i in 0..NN {
                let t = itone[i] as usize;
                xsig += tone_mags[t][i] * tone_mags[t][i];
                let ios = (t + 4) % 7;
                xnoi += tone_mags[ios][i] * tone_mags[ios][i];
            }
            let mut xsnr = 0.001f32;
            let mut xsnr2 = 0.001f32;
            let arg = xsig / xnoi - 1.0;
            if arg > 0.1 {
                xsnr = arg;
            }
            let arg = xsig / xbase / 3.0e6 - 1.0;
            if arg > 0.1 {
                xsnr2 = arg;
            }
            let _ = xsnr;
            xsnr2 = 10.0 * xsnr2.log10() - 27.0;
            let mut xsnr = xsnr2;
            if sync_score <= 10 && xsnr < -25.0 {
                return None;
            }
            if xsnr < -25.0 {
                xsnr = -25.0;
            }
            return Some(Hit {
                message: msg,
                snr: xsnr.round() as i32,
                dt,
                freq,
                nharderrors: res.nharderror,
                dmin: res.dmin,
                itone,
                iaptype,
            });
        }
        None
    }
}

/// Output of fine synchronisation: refined frequency/DT and the 8-tone symbol spectra.
pub(crate) struct Symbols {
    pub freq: f32,
    pub dt: f32,
    pub symbol_spectra: [[Complex32; 8]; NN],
    pub tone_mags: [[f32; NN]; 8],
    pub sync_score: i32,
}

/// Soft-decision LLR sets: single-symbol (a), two-symbol (b), three-symbol (c), normalised
/// single-symbol (d) and best-of (e) metrics, each scaled by 2.83.
pub(crate) struct Metrics {
    pub a: [f32; 174],
    pub b: [f32; 174],
    pub c: [f32; 174],
    pub d: [f32; 174],
    pub e: [f32; 174],
}

/// Bit metrics from the complex symbol spectra (the middle of `decode_candidate`).
/// WSJT-X: the bmeta/b/c/d block of ft8b.
pub(crate) fn soft_metrics(symbol_spectra: &[[Complex32; 8]; NN], imetric: i32) -> Metrics {
    let mut bmeta = [0f32; 174];
    let mut bmetb = [0f32; 174];
    let mut bmetc = [0f32; 174];
    let mut bmetd = [0f32; 174];
    for nsym in 1..=3usize {
        let nt = 1usize << (3 * nsym);
        for ihalf in 1..=2usize {
            let mut k = 1usize;
            while k <= 29 {
                let ks = if ihalf == 1 { k + 7 } else { k + 43 }; // 1-based symbol
                let mut s2 = [0f32; 512];
                for i in 0..nt {
                    let i1 = i / 64;
                    let i2 = (i & 63) / 8;
                    let i3 = i & 7;
                    let c = |t: usize, sym: usize| symbol_spectra[sym - 1][GRAYMAP[t] as usize];
                    let v = match nsym {
                        1 => c(i3, ks).norm(),
                        2 => (c(i2, ks) + c(i3, ks + 1)).norm(),
                        _ => (c(i1, ks) + c(i2, ks + 1) + c(i3, ks + 2)).norm(),
                    };
                    s2[i] = if imetric == 2 { v * v } else { v };
                }
                let bit_base = 1 + (k - 1) * 3 + (ihalf - 1) * 87;
                let ibmax = match nsym {
                    1 => 2,
                    2 => 5,
                    _ => 8,
                };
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
                    let bm = m1 - m0;
                    let pos = bit_base + ib;
                    if pos > 174 {
                        continue;
                    }
                    let pi = pos - 1;
                    match nsym {
                        1 => {
                            bmeta[pi] = bm;
                            let den = m1.max(m0);
                            bmetd[pi] = if den > 0.0 { bm / den } else { 0.0 };
                        }
                        2 => bmetb[pi] = bm,
                        _ => bmetc[pi] = bm,
                    }
                }
                k += nsym;
            }
        }
    }
    let mut bmete = [0f32; 174];
    for i in 0..174 {
        let t = [bmeta[i], bmetb[i], bmetc[i]];
        let mut b = 0;
        for j in 1..3 {
            if t[j].abs() > t[b].abs() {
                b = j;
            }
        }
        bmete[i] = t[b];
    }
    for v in [&mut bmeta, &mut bmetb, &mut bmetc, &mut bmetd, &mut bmete] {
        normalize_metric(v);
    }
    let scale = |v: &[f32; 174]| -> [f32; 174] {
        let mut o = [0f32; 174];
        for i in 0..174 {
            o[i] = 2.83 * v[i];
        }
        o
    };
    Metrics { a: scale(&bmeta), b: scale(&bmetb), c: scale(&bmetc), d: scale(&bmetd), e: scale(&bmete) }
}

/// WSJT-X: `normalizebmet`.
fn normalize_metric(b: &mut [f32; 174]) {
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


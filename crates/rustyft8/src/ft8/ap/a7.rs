// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The "a7" decoder: for each station heard in the previous same-parity slot, test a list of
//! 206 likely follow-up messages against the audio and accept the best if it clearly wins
//! (WSJT-X `ft8_a7d`).

use super::*;

/// `getmsg`/`ft8_a7d` hypothesis list entry `i` (1..=206).
fn hypothesis(i: usize, c1: &str, c2: &str, grid4: &str, std_1: bool, std_2: bool) -> String {
    let mut msg = format!("{} {}", c1, c2);
    if c1 == "CQ" && i != 5 {
        msg = format!("QU1RK {}", c2);
    }
    if !std_1 {
        if i == 1 || i >= 6 {
            msg = format!("<{}> {}", c1, c2);
        }
        if (2..=4).contains(&i) {
            msg = format!("{} <{}>", c1, c2);
        }
    } else if !std_2 {
        if i <= 4 || i == 6 {
            msg = format!("<{}> {}", c1, c2);
        }
        if i >= 7 {
            msg = format!("{} <{}>", c1, c2);
        }
    }
    match i {
        2 => msg.push_str(" RRR"),
        3 => msg.push_str(" RR73"),
        4 => msg.push_str(" 73"),
        5 => {
            if std_2 {
                msg = format!("CQ {}", c2);
                if c1.chars().nth(2) == Some('_') {
                    msg = format!("{} {}", c1, c2);
                }
                if grid4 != "RR73" {
                    msg = format!("{} {}", msg, grid4);
                }
            } else {
                msg = format!("CQ {}", c2);
            }
        }
        6 if std_2 => msg = format!("{} {}", msg, grid4),
        _ => {}
    }
    if i >= 7 {
        let isnr = -50 + ((i - 7) / 2) as i32;
        let r = format!("{:+03}", isnr);
        if i & 1 == 1 {
            msg = format!("{} {}", msg, r);
        } else {
            msg = format!("{} R{}", msg, r);
        }
    }
    msg.trim_end().to_string()
}

impl Decoder {
    /// Run the a7 pass over the previous same-parity slot's decodes (`ft8_a7d` loop in
    /// `ft8_decode`). Returns the new decodes.
    pub(crate) fn run_a7(
        &mut self,
        dd: &[f32],
        sbase: &[f32],
        jseq: usize,
        hiscall: &str,
    ) -> (Vec<Decoded>, bool) {
        let mut out = Vec::new();
        let mut la8 = true;
        self.dsp.load_frame(dd);
        let entries: Vec<A7Entry> = self.a7.tables[jseq][0].clone();
        for e in entries.iter() {
            if e.f == -99.0 {
                break;
            }
            if e.f == -98.0 {
                continue;
            }
            if e.msg.contains('<') {
                continue;
            }
            let msg37 = &e.msg;
            let i1 = msg37.find(' ').map(|p| p + 1).unwrap_or(0);
            let rest = &msg37[i1.min(msg37.len())..];
            let call_1 = msg37[..i1.saturating_sub(1)].to_string();
            let (call_2, grid_s) = match rest.find(' ') {
                Some(p) => (rest[..p].to_string(), rest[p + 1..].to_string()),
                None => (rest.to_string(), String::new()),
            };
            let mut grid4: String = grid_s.chars().take(4).collect();
            if grid4 == "RR73" || grid4.contains('+') || grid4.contains('-') {
                grid4 = String::new();
            }
            let bin = ((e.f / 3.125).round() as usize).max(1).min(sbase.len() - 1);
            let xbase = 10f32.powf(0.1 * (sbase[bin] - 40.0));
            if let Some((msg, snr, xdt, freq)) = self.decode_a7_at(&call_1, &call_2, &grid4, e.dt, e.f, xbase) {
                if !hiscall.is_empty() && msg.contains(hiscall) {
                    la8 = false;
                }
                out.push(Decoded {
                    message: msg,
                    snr: snr as i32,
                    dt: xdt,
                    freq: freq,
                    sync: 0.0,
                    ap_type: 7,
                    quality: 1.0,
                });
            }
        }
        (out, la8)
    }

    /// `ft8_a7d`: returns (message, snr, dt, freq) if a hypothesis clearly wins.
    /// WSJT-X: `ft8_a7d`.
    fn decode_a7_at(
        &mut self,
        call_1: &str,
        call_2: &str,
        grid4: &str,
        xdt_in: f32,
        freq_in: f32,
        xbase: f32,
    ) -> Option<(String, f32, f32, f32)> {
        let std_1 = call_1 == "CQ" || is_std_call(call_1);
        let std_2 = is_std_call(call_2);
        let sy = self.sync_symbols(freq_in, xdt_in);
        let m = soft_metrics(&sy.symbol_spectra, 1);
        let (freq, xdt) = (sy.freq, sy.dt - 0.5);

        let mut dmm = Vec::with_capacity(206);
        let mut pbest = 0f32;
        let mut dmin = 1e30f32;
        let mut msgbest = String::new();
        let mut nharderrors = -1i32;
        for imsg in 1..=206usize {
            let msg = hypothesis(imsg, call_1, call_2, grid4, std_1, std_2);
            let p = pack77(&msg, &mut self.ctx);
            let (bits, sent) = match unpack77(&p.bits, false, &mut self.ctx) {
                Some(s) => (p.bits, s),
                None => ([0u8; 77], "*** bad message ***".to_string()),
            };
            let itone = if sent.starts_with("***") { [0u8; NN] } else { tones_from_bits(&bits) };
            let cw = encode_with_crc(&bits);
            let mut pow = 0f32;
            for i in 0..NN {
                let t = itone[i] as usize;
                pow += sy.tone_mags[t][i] * sy.tone_mags[t][i];
            }
            let (da, ha) = hamming_metric(&m.a, &cw);
            let (dbb, hb) = hamming_metric(&m.b, &cw);
            let (dc, hc) = hamming_metric(&m.c, &cw);
            let (ddd, hd) = hamming_metric(&m.d, &cw);
            let dm = da.min(dbb).min(dc).min(ddd);
            dmm.push(dm);
            if dm < dmin {
                dmin = dm;
                msgbest = sent;
                pbest = pow;
                nharderrors = if dm == da {
                    ha
                } else if dm == dbb {
                    hb
                } else if dm == dc {
                    hc
                } else {
                    hd
                };
            }
        }
        let mut idx_min = 0;
        for i in 1..dmm.len() {
            if dmm[i] < dmm[idx_min] {
                idx_min = i;
            }
        }
        dmm[idx_min] = 1e30;
        let mut dmin2 = dmm[0];
        for &v in &dmm {
            if v < dmin2 {
                dmin2 = v;
            }
        }
        let mut xsnr = -25f32;
        let arg = pbest / xbase / 3.0e6 - 1.0;
        if arg > 0.0 {
            xsnr = (db(arg) - 27.0).max(-25.0);
        }
        if dmin > 100.0 || dmin2 / dmin < 1.3 {
            nharderrors = -1;
        }
        if msgbest.starts_with("CQ ") && std_2 && grid4.is_empty() {
            nharderrors = -1;
        }
        if msgbest.starts_with("QU1RK ") {
            nharderrors = -1;
        }
        if nharderrors >= 0 {
            Some((msgbest, xsnr, xdt, freq))
        } else {
            None
        }
    }
}

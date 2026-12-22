// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! A-priori (AP) decoding: the bit patterns WSJT-X assumes when it can guess part of a
//! message, and the per-contest masks that go with them (`ft8apset.f90` and the `iaptype`
//! blocks of `decode_candidate.f90`).

use super::*;

impl Decoder {
    /// `ft8apset`: bit pattern of "MyCall HisCall RRR" used for AP decoding.
    pub(super) fn make_ap(&mut self, mycall: &str, hiscall: &str) -> ApSymbols {
        let mut ap = ApSymbols { apsym: [0; 58], aph10: [0; 10] };
        ap.apsym[0] = 99;
        ap.apsym[29] = 99;
        ap.aph10[0] = 99;
        let mycall = mycall.trim().to_uppercase();
        let mut hiscall = hiscall.trim().to_uppercase();
        if mycall.len() < 3 {
            return ap;
        }
        let mut nohiscall = false;
        if hiscall.len() < 3 {
            hiscall = "KA1ABC".into();
            nohiscall = true;
        } else if let Some((n10, _, _)) = self.ctx.save_hash_call(&hiscall) {
            for i in 0..10 {
                ap.aph10[i] = 2 * ((n10 >> (9 - i)) & 1) as i32 - 1;
            }
        }
        let std = crate::message::check_callsign(&mycall);
        let msg = if !std.1 {
            format!("<{}> {} RRR", mycall, hiscall)
        } else {
            format!("{} {} RRR", mycall, hiscall)
        };
        let mut tmp = self.ctx.clone();
        let p = pack77(&msg, &mut tmp);
        let chk = unpack77(&p.bits, true, &mut tmp);
        if p.i3 != 1 || chk.as_deref() != Some(msg.as_str()) {
            return ap;
        }
        for i in 0..58 {
            ap.apsym[i] = 2 * p.bits[i] as i32 - 1;
        }
        if nohiscall {
            ap.apsym[29] = 99;
            ap.aph10[0] = 99;
        }
        ap
    }
    /// Fill `llrz`/`apmask` for AP pass type `iaptype`. Returns false if the pass is skipped.
    pub(super) fn ap_setup(
        &self,
        llrz: &mut [f32; 174],
        apmask: &mut [u8; 174],
        iaptype: i32,
        apmag: f32,
        freq: f32,
        p: &Params,
    ) -> bool {
        let nc = p.contest_mode;
        let ap = &self.ap;
        let mcq: [i32; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0,
        ];
        let mcqru: [i32; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 1, 1, 1, 1, 0, 0, 1, 1, 0, 0,
        ];
        let mcqfd: [i32; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0, 1, 0,
        ];
        let mcqtest: [i32; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 0, 0, 1, 0, 1, 0, 1, 1, 1, 1, 1, 1, 0, 0, 1, 0,
        ];
        let mcqww: [i32; 29] = [
            0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 1, 0, 0, 1, 1, 0, 1, 1, 1, 1, 0,
        ];
        let mrrr: [i32; 19] = [0, 1, 1, 1, 1, 1, 1, 0, 1, 0, 0, 1, 0, 0, 1, 0, 0, 0, 1];
        let m73: [i32; 19] = [0, 1, 1, 1, 1, 1, 1, 0, 1, 0, 0, 1, 0, 1, 0, 0, 0, 0, 1];
        let mrr73: [i32; 19] = [0, 1, 1, 1, 1, 1, 1, 0, 0, 1, 1, 1, 0, 1, 0, 1, 0, 0, 1];
        let pm = |b: i32| (2 * b - 1) as f32;

        if nc <= 5
            && iaptype >= 3
            && ((freq - p.rx_freq).abs() > p.ap_freq_window && (freq - p.tx_freq).abs() > p.ap_freq_window)
        {
            return false;
        }
        if nc == contest::FOX {
            return false;
        }
        if nc == contest::HOUND && freq > 950.0 {
            return false;
        }
        if iaptype >= 2 && ap.apsym[0] > 1 {
            return false;
        }
        if nc == contest::HOUND && iaptype >= 2 && ap.aph10[0] > 1 {
            return false;
        }
        if iaptype >= 3 && ap.apsym[29] > 1 {
            return false;
        }
        let a = |i: usize| ap.apsym[i] as f32;
        match iaptype {
            1 => {
                for i in 0..29 {
                    apmask[i] = 1;
                }
                let t: &[i32; 29] = match nc {
                    0 | 7 => &mcq,
                    1 | 2 | 8 => &mcqtest,
                    3 => &mcqfd,
                    4 => &mcqru,
                    5 => &mcqww,
                    _ => &mcq,
                };
                for i in 0..29 {
                    llrz[i] = apmag * pm(t[i]);
                }
                for i in 74..77 {
                    apmask[i] = 1;
                }
                llrz[74] = -apmag;
                llrz[75] = -apmag;
                llrz[76] = apmag;
            }
            2 => match nc {
                0 | 1 | 5 | 8 => {
                    for i in 0..29 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i);
                    }
                    for i in 74..77 {
                        apmask[i] = 1;
                    }
                    llrz[74] = -apmag;
                    llrz[75] = -apmag;
                    llrz[76] = apmag;
                }
                2 => {
                    for i in 0..28 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i);
                    }
                    for i in 71..74 {
                        apmask[i] = 1;
                    }
                    llrz[71] = -apmag;
                    llrz[72] = apmag;
                    llrz[73] = -apmag;
                    for i in 74..77 {
                        apmask[i] = 1;
                        llrz[i] = -apmag;
                    }
                }
                3 => {
                    for i in 0..28 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i);
                    }
                    for i in 74..77 {
                        apmask[i] = 1;
                        llrz[i] = -apmag;
                    }
                }
                4 => {
                    for i in 1..29 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i - 1);
                    }
                    for i in 74..77 {
                        apmask[i] = 1;
                    }
                    llrz[74] = -apmag;
                    llrz[75] = apmag;
                    llrz[76] = apmag;
                }
                7 => {
                    for i in 28..56 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i - 28);
                    }
                    for i in 56..66 {
                        apmask[i] = 1;
                        llrz[i] = apmag * ap.aph10[i - 56] as f32;
                    }
                    for i in 71..77 {
                        apmask[i] = 1;
                    }
                    llrz[71] = -apmag;
                    llrz[72] = -apmag;
                    llrz[73] = apmag;
                    llrz[74] = -apmag;
                    llrz[75] = -apmag;
                    llrz[76] = -apmag;
                }
                _ => {}
            },
            3 => match nc {
                0 | 1 | 2 | 5 | 7 | 8 => {
                    for i in 0..58 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i);
                    }
                    for i in 74..77 {
                        apmask[i] = 1;
                    }
                    llrz[74] = -apmag;
                    llrz[75] = -apmag;
                    llrz[76] = apmag;
                }
                3 => {
                    for i in 0..56 {
                        apmask[i] = 1;
                    }
                    for i in 0..28 {
                        llrz[i] = apmag * a(i);
                    }
                    for i in 28..56 {
                        llrz[i] = apmag * a(i + 1);
                    }
                    for i in 71..74 {
                        apmask[i] = 1;
                    }
                    for i in 74..77 {
                        apmask[i] = 1;
                        llrz[i] = -apmag;
                    }
                }
                4 => {
                    for i in 1..57 {
                        apmask[i] = 1;
                    }
                    for i in 1..29 {
                        llrz[i] = apmag * a(i - 1);
                    }
                    for i in 29..57 {
                        llrz[i] = apmag * a(i);
                    }
                    for i in 74..77 {
                        apmask[i] = 1;
                    }
                    llrz[74] = -apmag;
                    llrz[75] = apmag;
                    llrz[76] = apmag;
                }
                _ => {}
            },
            4 | 5 | 6 => {
                if iaptype == 5 && nc == contest::HOUND {
                    return false;
                }
                if nc <= 5 || (nc == 7 && iaptype == 6) || nc == 8 {
                    for i in 0..77 {
                        apmask[i] = 1;
                    }
                    for i in 0..58 {
                        llrz[i] = apmag * a(i);
                    }
                    let t = match iaptype {
                        4 => &mrrr,
                        5 => &m73,
                        _ => &mrr73,
                    };
                    for i in 0..19 {
                        llrz[58 + i] = apmag * pm(t[i]);
                    }
                } else if nc == 7 && iaptype == 4 {
                    for i in 0..28 {
                        apmask[i] = 1;
                        llrz[i] = apmag * a(i);
                    }
                    for i in 56..66 {
                        apmask[i] = 1;
                        llrz[i] = apmag * ap.aph10[i - 56] as f32;
                    }
                    for i in 71..77 {
                        apmask[i] = 1;
                    }
                    llrz[71] = -apmag;
                    llrz[72] = -apmag;
                    llrz[73] = apmag;
                    llrz[74] = -apmag;
                    llrz[75] = -apmag;
                    llrz[76] = -apmag;
                }
            }
            _ => {}
        }
        true
    }
}

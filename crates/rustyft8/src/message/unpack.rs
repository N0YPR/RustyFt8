// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! 77-bit message -> text unpacking (`unpack77`).

use super::*;

/// Fortran `i3.2` with a `+` replacing the leading blank of non-negative values (3 digits
/// already fill the field, so reports of 100 or more carry no sign).
pub(super) fn fmt_rpt(isnr: i32) -> String {
    if (0..=99).contains(&isnr) {
        format!("+{:02}", isnr)
    } else if isnr >= 100 {
        format!("{}", isnr)
    } else {
        format!("{:03}", isnr)
    }
}

/// Unpack 77 bits into message text (`unpack77`). `nrx` is true when unpacking a
/// received message (own-call/DX-call hash resolution applies). Returns `None` when
/// the bits do not form a valid message.
pub fn unpack77(bits: &Bits77, nrx: bool, ctx: &mut Context) -> Option<String> {
    let mut p = 71;
    let n3 = get(bits, &mut p, 3) as u32;
    let i3 = get(bits, &mut p, 3) as u32;
    let mut ok = true;
    let mut msg = String::new();

    let mycall_set = ctx.my_call.len() > 2;
    let dxcall_set = ctx.dx_call.len() > 2;

    if i3 == 0 && n3 == 0 {
        let mut v: u128 = 0;
        for i in 0..71 {
            v = (v << 1) | bits[i] as u128;
        }
        msg = unpack_free_text_value(v).trim().to_string();
        if msg.is_empty() {
            return None;
        }
    } else if i3 == 0 && n3 == 1 {
        let mut p = 0;
        let n28a = get(bits, &mut p, 28) as u32;
        let n28b = get(bits, &mut p, 28) as u32;
        let n10 = get(bits, &mut p, 10) as u32;
        let n5 = get(bits, &mut p, 5) as i32;
        let irpt = 2 * n5 - 30;
        let (c1, s1) = unpack_callsign(n28a, ctx);
        if !s1 || n28a <= 2 {
            ok = false;
        }
        let (c2, s2) = unpack_callsign(n28b, ctx);
        if !s2 || n28b <= 2 {
            ok = false;
        }
        let mut c3 = ctx.call_from_hash10(n10);
        if nrx && dxcall_set && ctx.hashdx10 == Some(n10) {
            c3 = format!("<{}>", ctx.dx_call);
        }
        if !nrx && mycall_set && callsign_hash(&ctx.my_call, 10) == n10 {
            c3 = format!("<{}>", ctx.my_call);
        }
        msg = format!("{} RR73; {} {} {}", c1, c2, c3, fmt_rpt(irpt));
    } else if i3 == 0 && n3 == 2 {
        return None;
    } else if i3 == 0 && (n3 == 3 || n3 == 4) {
        let mut p = 0;
        let n28a = get(bits, &mut p, 28) as u32;
        let n28b = get(bits, &mut p, 28) as u32;
        let ir = get(bits, &mut p, 1);
        let intx = get(bits, &mut p, 4) as i32;
        let nclass = get(bits, &mut p, 3) as u8;
        let mut isec = get(bits, &mut p, 7) as usize;
        if isec > 86 || isec < 1 {
            ok = false;
            isec = 1;
        }
        let (c1, s1) = unpack_callsign(n28a, ctx);
        if !s1 || n28a <= 2 {
            ok = false;
        }
        let (c2, s2) = unpack_callsign(n28b, ctx);
        if !s2 || n28b <= 2 {
            ok = false;
        }
        let mut ntx = intx + 1;
        if n3 == 4 {
            ntx += 16;
        }
        let cntx = format!("{:>2}{}", ntx, (b'A' + nclass) as char);
        let sec = CSEC[isec - 1];
        msg = match (ir, ntx < 10) {
            (0, true) => format!("{} {}{} {}", c1, c2, cntx, sec),
            (1, true) => format!("{} {} R{} {}", c1, c2, cntx, sec),
            (0, false) => format!("{} {} {} {}", c1, c2, cntx, sec),
            _ => format!("{} {} R {} {}", c1, c2, cntx, sec),
        };
    } else if i3 == 0 && n3 == 5 {
        let mut p = 0;
        let a = get(bits, &mut p, 23);
        let b = get(bits, &mut p, 24);
        let c = get(bits, &mut p, 24);
        let s = format!("{:06X}{:06X}{:06X}", a, b, c);
        msg = s.trim_start_matches('0').to_string();
    } else if i3 == 0 && n3 == 6 {
        let j48 = bits[47];
        let j49 = bits[48];
        let j50 = bits[49];
        let itype = if j50 == 1 {
            2
        } else if j49 == 0 {
            1
        } else if j48 == 0 {
            3
        } else {
            -1
        };
        if itype == -1 {
            ok = false;
        }
        let mut p = 0;
        if itype == 1 {
            let n28 = get(bits, &mut p, 28) as u32;
            let igrid4 = get(bits, &mut p, 15) as i64;
            let idbm_raw = get(bits, &mut p, 5) as f64;
            let idbm = (idbm_raw * 10.0 / 3.0).round() as i32;
            if !(0..=60).contains(&idbm) {
                ok = false;
            }
            let (c1, s1) = unpack_callsign(n28, ctx);
            if !s1 {
                ok = false;
            }
            let g4 = grid4_from_index(igrid4);
            if g4.is_none() {
                ok = false;
            }
            msg = format!("{} {} {}", c1, g4.clone().unwrap_or_default(), idbm);
            if ok {
                ctx.save_hash_call(&c1);
            }
        } else if itype == 2 {
            let n28 = get(bits, &mut p, 28) as u32;
            let mut npfx = get(bits, &mut p, 16) as i64;
            let idbm_raw = get(bits, &mut p, 5) as f64;
            let idbm = (idbm_raw * 10.0 / 3.0).round() as i32;
            if !(0..=60).contains(&idbm) {
                ok = false;
            }
            let (c1, s1) = unpack_callsign(n28, ctx);
            if !s1 {
                ok = false;
            }
            let a2c = |i: i64| A2[i as usize] as char;
            if npfx < 46656 {
                let mut cpfx = [' '; 3];
                for i in (0..3).rev() {
                    let j = npfx % 36;
                    cpfx[i] = a2c(j);
                    npfx /= 36;
                    if npfx == 0 {
                        break;
                    }
                }
                let pf: String = cpfx.iter().collect::<String>().trim().to_string();
                msg = format!("{}/{} {}", pf, c1, idbm);
                let call1a = format!("{}/{}", pf, c1);
                ctx.save_hash_call(&call1a);
            } else {
                npfx -= 46656;
                let pf: String;
                if npfx <= 35 {
                    pf = a2c(npfx).to_string();
                } else if npfx <= 1295 {
                    pf = format!("{}{}", a2c(npfx / 36), a2c(npfx % 36));
                } else if npfx <= 12959 {
                    pf = format!("{}{}{}", a2c(npfx / 360), a2c((npfx / 10) % 36), a2c(npfx % 10));
                } else {
                    return None;
                }
                msg = format!("{}/{} {}", c1, pf, idbm);
                let call1a = format!("{}/{}", c1, pf);
                ctx.save_hash_call(&call1a);
            }
        } else if itype == 3 {
            let n22 = get(bits, &mut p, 22) as u32;
            let igrid6 = get(bits, &mut p, 25) as i64;
            let n28 = n22 + 2_063_592;
            let (c1, s1) = unpack_callsign(n28, ctx);
            if !s1 {
                ok = false;
            }
            let g6 = grid_from_index(igrid6);
            if g6.is_none() {
                ok = false;
            }
            msg = format!("{} {}", c1, g6.unwrap_or_default());
        }
    } else if i3 == 0 && n3 > 6 {
        return None;
    } else if i3 == 1 || i3 == 2 {
        let mut p = 0;
        let n28a = get(bits, &mut p, 28) as u32;
        let ipa = get(bits, &mut p, 1);
        let n28b = get(bits, &mut p, 28) as u32;
        let ipb = get(bits, &mut p, 1);
        let ir = get(bits, &mut p, 1);
        let igrid4 = get(bits, &mut p, 15) as u32;
        let (mut call_1, mut s1) = unpack_callsign(n28a, ctx);
        if nrx && mycall_set && ctx.hashmy22 == Some(n28a.wrapping_sub(NTOKENS)) {
            call_1 = format!("<{}>", ctx.my_call);
            s1 = true;
        }
        if !s1 {
            ok = false;
        }
        let (mut call_2, s2) = unpack_callsign(n28b, ctx);
        if !s2 {
            ok = false;
        }
        if call_1.starts_with("CQ_") {
            call_1.replace_range(2..3, " ");
        }
        let suffix = if i3 == 1 { "/R" } else { "/P" };
        if !call_1.contains('<') {
            let i = findex(&call_1, " ");
            let i = if i == 0 { call_1.len() + 1 } else { i };
            if i >= 4 && ipa == 1 {
                call_1.truncate(i - 1);
                call_1.push_str(suffix);
            }
        }
        if !call_2.contains('<') {
            let i = call_2.len() + 1;
            if i >= 4 && ipb == 1 {
                call_2.push_str(suffix);
            }
            if i >= 4 {
                ctx.save_hash_call(&call_2);
            }
        }
        if igrid4 <= MAXGRID4 {
            match grid4_from_index(igrid4 as i64) {
                None => ok = false,
                Some(g4) => {
                    msg = if ir == 0 {
                        format!("{} {} {}", call_1, call_2, g4)
                    } else {
                        format!("{} {} R {}", call_1, call_2, g4)
                    };
                    if msg.starts_with("CQ ") && ir == 1 {
                        ok = false;
                    }
                }
            }
        } else {
            let irpt = igrid4 - MAXGRID4;
            match irpt {
                1 => msg = format!("{} {}", call_1, call_2),
                2 => msg = format!("{} {} RRR", call_1, call_2),
                3 => msg = format!("{} {} RR73", call_1, call_2),
                4 => msg = format!("{} {} 73", call_1, call_2),
                _ if irpt >= 5 => {
                    let mut isnr = irpt as i32 - 35;
                    if isnr > 50 {
                        isnr -= 101;
                    }
                    let crpt = fmt_rpt(isnr);
                    msg = if ir == 0 {
                        format!("{} {} {}", call_1, call_2, crpt)
                    } else {
                        format!("{} {} R{}", call_1, call_2, crpt)
                    };
                }
                _ => {
                    return None;
                }
            }
            if msg.starts_with("CQ ") && irpt >= 2 {
                ok = false;
            }
        }
    } else if i3 == 3 {
        let mut p = 0;
        let itu = get(bits, &mut p, 1);
        let n28a = get(bits, &mut p, 28) as u32;
        let n28b = get(bits, &mut p, 28) as u32;
        let ir = get(bits, &mut p, 1);
        let irpt = get(bits, &mut p, 3) as i32;
        let nexch = get(bits, &mut p, 13) as i32;
        let crpt = format!("5{}9", irpt + 2);
        let (c1, s1) = unpack_callsign(n28a, ctx);
        if !s1 {
            ok = false;
        }
        let (c2, s2) = unpack_callsign(n28b, ctx);
        if !s2 {
            ok = false;
        }
        let mut imult = 0;
        let mut nserial = 0;
        if nexch > 8000 {
            imult = nexch - 8000;
        }
        if nexch < 8000 {
            nserial = nexch;
        }
        let tail: Option<String> = if (1..=171).contains(&imult) {
            Some(CMULT[imult as usize - 1].to_string())
        } else if (1..=7999).contains(&nserial) {
            Some(format!("{:04}", nserial))
        } else {
            None
        };
        if let Some(t) = tail {
            let tu = if itu == 1 { "TU; " } else { "" };
            let r = if ir == 1 { "R " } else { "" };
            msg = format!("{}{} {} {}{} {}", tu, c1, c2, r, crpt, t);
        }
    } else if i3 == 4 {
        let mut p = 0;
        let n12 = get(bits, &mut p, 12) as u32;
        let mut n58 = get(bits, &mut p, 58);
        let iflip = get(bits, &mut p, 1);
        let nrpt = get(bits, &mut p, 2);
        let icq = get(bits, &mut p, 1);
        let mut c11 = [' '; 11];
        for i in (0..11).rev() {
            c11[i] = C38[(n58 % 38) as usize] as char;
            n58 /= 38;
        }
        let c11: String = c11.iter().collect::<String>().trim().to_string();
        let call_3 = ctx.call_from_hash12(n12);
        let call_1: String;
        let call_2: String;
        if iflip == 0 {
            let mut c1 = call_3.clone();
            call_2 = c11.clone();
            ctx.save_hash_call(&call_2);
            if nrx
                && dxcall_set
                && mycall_set
                && call_2 == ctx.dx_call
                && ctx.hashmy12 == Some(n12)
            {
                c1 = format!("<{}>", ctx.my_call);
            }
            if nrx && mycall_set && c1.contains("<...>") && ctx.hashmy12 == Some(n12) {
                c1 = format!("<{}>", ctx.my_call);
            }
            call_1 = c1;
        } else {
            call_1 = c11.clone();
            let mut c2 = call_3.clone();
            if !nrx && mycall_set && ctx.hashmy12 == Some(n12) {
                c2 = format!("<{}>", ctx.my_call);
            }
            call_2 = c2;
        }
        msg = if icq == 0 {
            match nrpt {
                0 => format!("{} {}", call_1, call_2),
                1 => format!("{} {} RRR", call_1, call_2),
                2 => format!("{} {} RR73", call_1, call_2),
                _ => format!("{} {} 73", call_1, call_2),
            }
        } else {
            format!("CQ {}", call_2)
        };
    } else if i3 == 5 {
        let mut p = 0;
        let n12 = get(bits, &mut p, 12) as u32;
        let n22 = get(bits, &mut p, 22) as u32;
        let ir = get(bits, &mut p, 1);
        let irpt = get(bits, &mut p, 3) as i32;
        let iserial = get(bits, &mut p, 11) as i32;
        let igrid6 = get(bits, &mut p, 25) as i64;
        if igrid6 > 18_662_399 {
            return None;
        }
        let mut call_1 = ctx.call_from_hash12(n12);
        if ctx.hashmy12 == Some(n12) && mycall_set {
            call_1 = format!("<{}>", ctx.my_call);
        }
        let call_2 = ctx.call_from_hash22(n22);
        let nrs = 52 + irpt;
        let cexch = format!("{:2}{:04}", nrs, iserial);
        match grid6_from_index(igrid6) {
            None => return None,
            Some(g6) => {
                msg = if ir == 0 {
                    format!("{} {} {} {}", call_1, call_2, cexch, g6)
                } else {
                    format!("{} {} R {} {}", call_1, call_2, cexch, g6)
                };
            }
        }
    } else {
        return None;
    }
    if msg.starts_with("CQ <") {
        ok = false;
    }
    if ok {
        Some(msg.trim().to_string())
    } else {
        None
    }
}

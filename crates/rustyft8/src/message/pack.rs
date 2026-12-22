// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Text -> 77-bit message packing (`pack77` and the per-type packers).

use super::*;

// ---------------------------------------------------------------------------
// Packing
// ---------------------------------------------------------------------------

/// Result of packing a text message.
#[derive(Clone, Debug)]
pub struct Packed {
    pub bits: Bits77,
    pub i3: u8,
    pub n3: u8,
}

pub(super) fn pack77_01(w: &[String], ctx: &mut Context) -> Option<Bits77> {
    if w.len() != 5 || w[1] != "RR73;" {
        return None;
    }
    if !w[3].starts_with('<') || !w[3].contains('>') {
        return None;
    }
    let n = read_int(&w[4])?;
    let mut n5 = (n + 30) / 2;
    n5 = n5.clamp(0, 31);
    if !check_callsign(&w[0]).1 || !check_callsign(&w[2]).1 {
        return None;
    }
    let n28a = pack_callsign(&w[0], ctx);
    let n28b = pack_callsign(&w[2], ctx);
    ctx.save_hash_call(&w[3]);
    let i2 = w[3].find('>').unwrap();
    let n10 = callsign_hash(&w[3][1..i2], 10);
    let mut bits = [0u8; 77];
    let mut p = 0;
    put(&mut bits, &mut p, 28, n28a as u64);
    put(&mut bits, &mut p, 28, n28b as u64);
    put(&mut bits, &mut p, 10, n10 as u64);
    put(&mut bits, &mut p, 5, n5 as u64);
    put(&mut bits, &mut p, 3, 1);
    put(&mut bits, &mut p, 3, 0);
    Some(bits)
}

pub(super) fn pack77_03(w: &[String], ctx: &mut Context) -> Option<(Bits77, u8)> {
    let nw = w.len();
    if !(4..=5).contains(&nw) {
        return None;
    }
    if !check_callsign(&w[0]).1 || !check_callsign(&w[1]).1 {
        return None;
    }
    let isec = CSEC.iter().position(|&s| s == w[nw - 1])? + 1;
    if nw == 5 && w[2] != "R" {
        return None;
    }
    let wn1 = &w[nw - 2];
    let j = wn1.len().checked_sub(1)?;
    let ntx = read_int(&wn1[..j])?;
    if !(1..=32).contains(&ntx) {
        return None;
    }
    let nclass = (wn1.as_bytes()[j] as i32) - ('A' as i32);
    let m = w[nw - 1].len();
    if !(2..=3).contains(&m) {
        return None;
    }
    let mut n3 = 3u64;
    let mut intx = ntx - 1;
    if intx >= 16 {
        n3 = 4;
        intx = ntx - 17;
    }
    let n28a = pack_callsign(&w[0], ctx);
    let n28b = pack_callsign(&w[1], ctx);
    let ir = (w[2] == "R") as u64;
    let mut bits = [0u8; 77];
    let mut p = 0;
    put(&mut bits, &mut p, 28, n28a as u64);
    put(&mut bits, &mut p, 28, n28b as u64);
    put(&mut bits, &mut p, 1, ir);
    put(&mut bits, &mut p, 4, intx as u64);
    put(&mut bits, &mut p, 3, (nclass & 7) as u64);
    put(&mut bits, &mut p, 7, isec as u64);
    put(&mut bits, &mut p, 3, n3);
    put(&mut bits, &mut p, 3, 0);
    Some((bits, n3 as u8))
}

pub(super) fn pack77_06(w: &[String], ctx: &mut Context) -> Option<Bits77> {
    let nw = w.len();
    let m1 = wd(w, 1).len();
    let m2 = wd(w, 2).len();
    let m3 = wd(w, 3).len();
    if nw == 3 && (3..=6).contains(&m1) && m2 == 4 && m3 <= 2 {
        // WSPR type 1
        if !is_grid4(&w[1]) || !is_digit(ch(&w[2], 0)) {
            return None;
        }
        if m3 == 2 && !is_digit(ch(&w[2], 1)) {
            return None;
        }
        let n28 = pack_callsign(&w[0], ctx);
        let g: Vec<char> = w[1].chars().collect();
        let igrid4 = (g[0] as i64 - 'A' as i64) * 1800
            + (g[1] as i64 - 'A' as i64) * 100
            + (g[2] as i64 - '0' as i64) * 10
            + (g[3] as i64 - '0' as i64);
        let mut idbm = read_int(&w[2])?;
        idbm = idbm.clamp(0, 60);
        let idbm = (0.3 * idbm as f64).round() as u64;
        let mut bits = [0u8; 77];
        let mut p = 0;
        put(&mut bits, &mut p, 28, n28 as u64);
        put(&mut bits, &mut p, 15, igrid4 as u64);
        put(&mut bits, &mut p, 5, idbm);
        put(&mut bits, &mut p, 1, 0);
        put(&mut bits, &mut p, 1, 0);
        put(&mut bits, &mut p, 21, 0);
        put(&mut bits, &mut p, 3, 6);
        put(&mut bits, &mut p, 3, 0);
        return Some(bits);
    }
    if nw == 2 && (5..=10).contains(&m1) && m2 <= 2 {
        // WSPR type 2
        let i1 = findex(&w[0], "/");
        if i1 < 2 || i1 == m1 {
            return None;
        }
        if !is_digit(ch(&w[1], 0)) {
            return None;
        }
        if i1 + 3 == m1 && !is_digit(ch(&w[0], m1 - 1)) {
            return None;
        }
        if m2 == 2 && !is_digit(ch(&w[1], 1)) {
            return None;
        }
        let (bcall, ok) = check_callsign(&w[0]);
        if !ok {
            return None;
        }
        let a2i = |c: char| idx(A2, c);
        let w0: Vec<char> = w[0].chars().collect();
        let mut npfx: i64;
        if i1 <= 4 {
            npfx = a2i(w0[0]);
            if i1 >= 3 {
                npfx = 36 * npfx + a2i(w0[1]);
            }
            if i1 == 4 {
                npfx = 36 * npfx + a2i(w0[2]);
            }
        } else {
            let d = m1 - i1;
            npfx = 0;
            if d == 1 {
                npfx = a2i(w0[i1]);
            }
            if d == 2 {
                npfx = 36 * a2i(w0[i1]) + a2i(w0[i1 + 1]);
            }
            if d == 3 {
                if !is_digit(w0[i1 + 2]) {
                    return None;
                }
                npfx = 36 * 10 * a2i(w0[i1]) + 10 * a2i(w0[i1 + 1]) + a2i(w0[i1 + 2]);
            }
            npfx += 46656;
        }
        let n28 = pack_callsign(&bcall, ctx);
        let mut idbm = read_int(&w[1])?;
        idbm = idbm.clamp(0, 60);
        let idbm = (0.3 * idbm as f64).round() as u64;
        let mut bits = [0u8; 77];
        let mut p = 0;
        put(&mut bits, &mut p, 28, n28 as u64);
        put(&mut bits, &mut p, 16, npfx as u64);
        put(&mut bits, &mut p, 5, idbm);
        put(&mut bits, &mut p, 1, 1);
        put(&mut bits, &mut p, 21, 0);
        put(&mut bits, &mut p, 3, 6);
        put(&mut bits, &mut p, 3, 0);
        return Some(bits);
    }
    None
}

pub(super) fn pack77_1(w: &[String], ctx: &mut Context) -> Option<(Bits77, u8)> {
    let nw = w.len();
    if !(2..=4).contains(&nw) {
        return None;
    }
    let (bcall_1, mut ok1) = check_callsign(&w[0]);
    let (bcall_2, mut ok2) = check_callsign(&w[1]);
    let w1 = w[0].as_str();
    let w2 = w[1].as_str();
    if w1 == "DE" || w1.starts_with("CQ_") || w1 == "CQ" || w1 == "QRZ" {
        ok1 = true;
    }
    if w1.starts_with('<') && findex(w1, ">") >= 5 {
        ok1 = true;
    }
    if w2.starts_with('<') && findex(w2, ">") >= 5 {
        ok2 = true;
    }
    if !ok1 || !ok2 {
        return None;
    }
    if w1.starts_with('<') && findex(w2, "/") > 0 {
        return None;
    }
    if w2.starts_with('<') && findex(w1, "/") > 0 {
        return None;
    }
    if nw == 2 && (!ok2 || findex(w2, "/") >= 2) {
        return None;
    }
    let mut ir = 0u64;
    let mut irpt: i64 = 0;
    let last = w[nw - 1].as_str();
    if nw != 2 {
        let c1 = ch(last, 0);
        let c2: String = last.chars().take(2).collect();
        if !is_grid4(last)
            && c1 != '+'
            && c1 != '-'
            && c2 != "R+"
            && c2 != "R-"
            && last != "RRR"
            && last != "RR73"
            && last != "73"
        {
            return None;
        }
        if c1 == '+' || c1 == '-' {
            ir = 0;
            irpt = read_int(last)? as i64;
            if (-50..=-31).contains(&irpt) {
                irpt += 101;
            }
            irpt += 35;
        } else if c2 == "R+" || c2 == "R-" {
            ir = 1;
            irpt = read_int(&last[1..])? as i64;
            if (-50..=-31).contains(&irpt) {
                irpt += 101;
            }
            irpt += 35;
        } else if last == "RRR" {
            irpt = 2;
        } else if last == "RR73" {
            irpt = 3;
        } else if last == "73" {
            irpt = 4;
        }
    }
    let ends = |s: &str, suf: &str| s.ends_with(suf) && s.len() >= 5;
    let i1p = ends(w1, "/P");
    let i2p = ends(w2, "/P");
    let valid_form = nw == 2 || nw == 3 || (nw == 4 && w[2] == "R");
    if !valid_form {
        return None;
    }
    let i3: u8 = if i1p || i2p { 2 } else { 1 };
    let c13_1 = if w1.starts_with("CQ_") || w1.starts_with('<') {
        w1.to_string()
    } else {
        bcall_1
    };
    let n28a = pack_callsign(&c13_1, ctx);
    let c13_2 = if w2.starts_with('<') { w2.to_string() } else { bcall_2 };
    let n28b = pack_callsign(&c13_2, ctx);
    let ipa = (i1p || ends(w1, "/R")) as u64;
    let ipb = (i2p || ends(w2, "/R")) as u64;
    let igrid4: i64;
    if is_grid4(last) && nw != 2 {
        ir = 0;
        if nw >= 3 && w[2] == "R" {
            ir = 1;
        }
        let g: Vec<char> = last.chars().collect();
        igrid4 = (g[0] as i64 - 'A' as i64) * 1800
            + (g[1] as i64 - 'A' as i64) * 100
            + (g[2] as i64 - '0' as i64) * 10
            + (g[3] as i64 - '0' as i64);
    } else {
        igrid4 = MAXGRID4 as i64 + irpt;
    }
    let (ir, igrid4) = if nw == 2 { (0, MAXGRID4 as i64 + 1) } else { (ir, igrid4) };
    if !(0..32768).contains(&igrid4) {
        return None;
    }
    let mut bits = [0u8; 77];
    let mut p = 0;
    put(&mut bits, &mut p, 28, n28a as u64);
    put(&mut bits, &mut p, 1, ipa);
    put(&mut bits, &mut p, 28, n28b as u64);
    put(&mut bits, &mut p, 1, ipb);
    put(&mut bits, &mut p, 1, ir);
    put(&mut bits, &mut p, 15, igrid4 as u64);
    put(&mut bits, &mut p, 3, i3 as u64);
    Some((bits, i3))
}

pub(super) fn pack77_3(w: &[String], ctx: &mut Context) -> Option<Bits77> {
    let nw = w.len();
    if wd(w, 1).starts_with('<') && wd(w, 2).starts_with('<') {
        return None;
    }
    if !(4..=6).contains(&nw) {
        return None;
    }
    let i1 = if w[0] == "TU;" { 2 } else { 1 };
    let (_, ok1) = check_callsign(wd(w, i1));
    let (_, ok2) = check_callsign(wd(w, i1 + 1));
    if !ok1 || !ok2 {
        return None;
    }
    let crpt: String = w[nw - 2].chars().take(3).collect();
    if crpt.contains('-') || crpt.contains('+') {
        return None;
    }
    let cb: Vec<char> = crpt.chars().collect();
    let mut nserial = 0;
    if cb.len() == 3 && cb[0] == '5' && ('2'..='9').contains(&cb[1]) && cb[2] == '9' {
        nserial = read_int(&w[nw - 1]).unwrap_or(0);
    }
    let imult = CMULT.iter().position(|&m| m == w[nw - 1]).map(|p| p as i32 + 1).unwrap_or(-1);
    let mut nexch = 0;
    if nserial > 0 {
        nexch = nserial;
    }
    if imult > 0 {
        nexch = 8000 + imult;
    }
    if imult > 0 || nserial > 0 {
        let itu = (w[0] == "TU;") as usize;
        let n28a = pack_callsign(wd(w, 1 + itu), ctx);
        let n28b = pack_callsign(wd(w, 2 + itu), ctx);
        let ir = (wd(w, 3 + itu) == "R") as usize;
        let mut irpt = read_int(wd(w, 3 + itu + ir))?;
        irpt = (irpt - 509) / 10 - 2;
        irpt = irpt.clamp(0, 7);
        if nexch >= 8192 {
            return None;
        }
        let mut bits = [0u8; 77];
        let mut p = 0;
        put(&mut bits, &mut p, 1, itu as u64);
        put(&mut bits, &mut p, 28, n28a as u64);
        put(&mut bits, &mut p, 28, n28b as u64);
        put(&mut bits, &mut p, 1, ir as u64);
        put(&mut bits, &mut p, 3, irpt as u64);
        put(&mut bits, &mut p, 13, nexch as u64);
        put(&mut bits, &mut p, 3, 3);
        return Some(bits);
    }
    None
}

pub(super) fn pack77_4(w: &[String], ctx: &mut Context) -> Option<Bits77> {
    let nw = w.len();
    if nw != 2 && nw != 3 {
        return None;
    }
    let strip = |s: &str| -> String {
        if s.starts_with('<') {
            s[1..s.len().saturating_sub(1).max(1)].to_string()
        } else {
            s.to_string()
        }
    };
    let call_1 = strip(&w[0]);
    let call_2 = strip(&w[1]);
    let (bcall_1, ok1) = check_callsign(&call_1);
    let (bcall_2, ok2) = check_callsign(&call_2);
    if call_1 == bcall_1 && call_2 == bcall_2 && ok1 && ok2 {
        return None;
    }
    let mut icq = 0u64;
    if w[0] == "CQ" || (ok1 && ok2) {
        if w[0] == "CQ" && w[1].len() <= 4 {
            return None;
        }
        if w[0] == "CQ" {
            icq = 1;
        }
    }
    let mut n12: u32 = 0;
    let iflip: u64;
    let c11: String;
    let trunc11 = |s: &str| -> String { s.chars().take(11).collect() };
    if icq == 1 {
        iflip = 0;
        c11 = trunc11(&call_2);
        if let Some((_, h12, _)) = ctx.save_hash_call(&w[1]) {
            n12 = h12;
        }
    } else if w[0].starts_with('<') {
        iflip = 0;
        if let Some((_, h12, _)) = ctx.save_hash_call(&w[0]) {
            n12 = h12;
        }
        c11 = trunc11(&call_2);
    } else if w[1].starts_with('<') {
        iflip = 1;
        if let Some((_, h12, _)) = ctx.save_hash_call(&w[1]) {
            n12 = h12;
        }
        c11 = trunc11(&call_1);
    } else {
        return None;
    }
    // adjustr to 11
    let mut cc: Vec<char> = vec![' '; 11 - c11.chars().count()];
    cc.extend(c11.chars());
    let mut n58: u64 = 0;
    for c in cc {
        let j = idx(C38, c);
        n58 = n58 * 38 + if j < 0 { 0 } else { j as u64 };
    }
    let w3 = wd(w, 3);
    let mut nrpt = 0u64;
    if w3 == "RRR" {
        nrpt = 1;
    }
    if w3 == "RR73" {
        nrpt = 2;
    }
    if w3 == "73" {
        nrpt = 3;
    }
    if icq == 1 {
        nrpt = 0;
    }
    let mut bits = [0u8; 77];
    let mut p = 0;
    put(&mut bits, &mut p, 12, n12 as u64);
    put(&mut bits, &mut p, 58, n58);
    put(&mut bits, &mut p, 1, iflip);
    put(&mut bits, &mut p, 2, nrpt);
    put(&mut bits, &mut p, 1, icq);
    put(&mut bits, &mut p, 3, 4);
    Some(bits)
}


pub(super) fn pack77_5(w: &[String], ctx: &mut Context) -> Option<Bits77> {
    let nw = w.len();
    if !(4..=5).contains(&nw) {
        return None;
    }
    if !w[0].starts_with('<') || !w[1].starts_with('<') {
        return None;
    }
    let nx = read_int(&w[nw - 2])?;
    if !(520_001..=594_095).contains(&nx) {
        return None;
    }
    if !is_grid6(&w[nw - 1]) {
        return None;
    }
    ctx.save_hash_call(&w[0]);
    let i2 = w[0].find('>')?;
    let n12 = callsign_hash(&w[0][1..i2], 12);
    ctx.save_hash_call(&w[1]);
    let i2 = w[1].find('>')?;
    let n22 = callsign_hash(&w[1][1..i2], 22);
    let ir = (w[2] == "R") as u64;
    let irpt = (nx / 10000 - 52) as u64;
    let mut iserial = nx % 10000;
    if iserial > 2047 {
        iserial = 2047;
    }
    let g: Vec<char> = w[nw - 1].chars().collect();
    let igrid6 = (g[0] as i64 - 'A' as i64) * 18 * 10 * 10 * 24 * 24
        + (g[1] as i64 - 'A' as i64) * 10 * 10 * 24 * 24
        + (g[2] as i64 - '0' as i64) * 10 * 24 * 24
        + (g[3] as i64 - '0' as i64) * 24 * 24
        + (g[4] as i64 - 'A' as i64) * 24
        + (g[5] as i64 - 'A' as i64);
    let mut bits = [0u8; 77];
    let mut p = 0;
    put(&mut bits, &mut p, 12, n12 as u64);
    put(&mut bits, &mut p, 22, n22 as u64);
    put(&mut bits, &mut p, 1, ir);
    put(&mut bits, &mut p, 3, irpt);
    put(&mut bits, &mut p, 11, iserial as u64);
    put(&mut bits, &mut p, 25, igrid6 as u64);
    put(&mut bits, &mut p, 3, 5);
    Some(bits)
}

pub(super) fn pack_free_text(msg: &str) -> Bits77 {
    let v = pack_free_text_value(msg);
    let mut bits = [0u8; 77];
    for i in 0..71 {
        bits[i] = ((v >> (70 - i)) & 1) as u8;
    }
    // n3 = 0, i3 = 0
    bits
}

/// Pack a text message into 77 bits (`pack77`). Always succeeds: anything that does not
/// fit a structured type becomes free text (truncated to 13 characters).
pub fn pack77(msg0: &str, ctx: &mut Context) -> Packed {
    let msg = msg0.to_uppercase();
    let words = split_message(&msg);
    // Normalized message (upper case, blanks collapsed) as WSJT-X's split_message leaves it.
    let norm = msg.split_whitespace().collect::<Vec<_>>().join(" ");
    let first = words.first().map(|s| s.as_str()).unwrap_or("");
    let skip_to_100 = first == "CQ" || first == "DE" || first == "QRZ";
    let nwords = words.len();

    if !skip_to_100 {
        if let Some(bits) = pack77_01(&words, ctx) {
            return Packed { bits, i3: 0, n3: 1 };
        }
        if let Some((bits, n3)) = pack77_03(&words, ctx) {
            return Packed { bits, i3: 0, n3 };
        }
        if nwords < 2 {
            // telemetry: up to 18 hex digits, first field < 2^23
            let w = norm.split(' ').next().unwrap_or("");
            if !w.is_empty() && w.len() <= 18 && w.chars().all(|c| c.is_ascii_hexdigit()) {
                let padded = format!("{:0>18}", w);
                let n1 = u64::from_str_radix(&padded[0..6], 16).unwrap();
                let n2 = u64::from_str_radix(&padded[6..12], 16).unwrap();
                let n3v = u64::from_str_radix(&padded[12..18], 16).unwrap();
                if n1 < (1 << 23) {
                    let mut bits = [0u8; 77];
                    let mut p = 0;
                    put(&mut bits, &mut p, 23, n1);
                    put(&mut bits, &mut p, 24, n2);
                    put(&mut bits, &mut p, 24, n3v);
                    put(&mut bits, &mut p, 3, 5);
                    put(&mut bits, &mut p, 3, 0);
                    return Packed { bits, i3: 0, n3: 5 };
                }
            }
        }
    }
    if let Some(bits) = pack77_06(&words, ctx) {
        return Packed { bits, i3: 0, n3: 6 };
    }
    if let Some((bits, i3)) = pack77_1(&words, ctx) {
        return Packed { bits, i3, n3: 0 };
    }
    if let Some(bits) = pack77_3(&words, ctx) {
        return Packed { bits, i3: 3, n3: 0 };
    }
    if let Some(bits) = pack77_4(&words, ctx) {
        return Packed { bits, i3: 4, n3: 0 };
    }
    if let Some(bits) = pack77_5(&words, ctx) {
        return Packed { bits, i3: 5, n3: 0 };
    }
    let bits = pack_free_text(&norm);
    Packed { bits, i3: 0, n3: 0 }
}

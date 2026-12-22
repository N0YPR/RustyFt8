// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Callsign validation and the 28-bit callsign field (`check_callsign`, `pack_callsign`, `unpack_callsign`).

use super::*;


/// `check_callsign`: returns the base call (<=6 chars) and whether `w` is a valid standard
/// or compound callsign.
/// WSJT-X: `chkcall`.
pub fn check_callsign(w: &str) -> (String, bool) {
    let w = w.trim_end();
    let wb: Vec<char> = w.chars().collect();
    let mut bc: String = wb.iter().take(6).collect();
    let n1 = wb.len();
    let fail = |bc: String| (bc, false);
    if n1 > 11 {
        return fail(bc);
    }
    if w.contains('.') || w.contains('+') || w.contains('-') || w.contains('?') {
        return fail(bc);
    }
    let i0 = findex(w, "/");
    if n1 > 6 && i0 == 0 {
        return fail(bc);
    }
    let i0i = i0 as i64;
    let n1i = n1 as i64;
    if std::cmp::max(i0i - 1, n1i - i0i) > 6 {
        return fail(bc);
    }
    if i0 >= 2 && i0 + 1 <= n1 {
        if i0i - 1 <= n1i - i0i {
            bc = wb[i0..n1].iter().collect();
        } else {
            bc = wb[..i0 - 1].iter().collect();
        }
    }
    let bc_t = bc.trim_end().to_string();
    let nbc = bc_t.len();
    if nbc > 6 {
        return fail(bc_t);
    }
    let b = bc_t.as_str();
    if !is_letter(ch(b, 0)) && !is_letter(ch(b, 1)) {
        return fail(bc_t);
    }
    if ch(b, 0) == 'Q' && !b.starts_with("QU1RK") {
        return fail(bc_t);
    }
    let mut i1 = 0usize;
    if is_digit(ch(b, 1)) {
        i1 = 2;
    }
    if is_digit(ch(b, 2)) {
        i1 = 3;
    }
    if i1 == 0 {
        return fail(bc_t);
    }
    if i1 == nbc {
        return fail(bc_t);
    }
    let mut n = 0;
    for i in i1..nbc {
        if !is_letter(ch(b, i)) {
            return fail(bc_t);
        }
        n += 1;
    }
    if (1..=3).contains(&n) {
        (bc_t, true)
    } else {
        (bc_t, false)
    }
}

/// `is_valid_unpacked_call` from packjt77.f90 (validity check on unpacked standard callsigns).
pub(super) fn is_valid_unpacked_call(w: &str) -> bool {
    let w = w.trim_end();
    let n = w.len();
    if n < 3 {
        return false;
    }
    if w.starts_with('Q') {
        return false;
    }
    let b = w.as_bytes();
    let mut i0 = 0usize;
    for i in (1..=n).rev() {
        if b[i - 1].is_ascii_digit() {
            i0 = i;
            break;
        }
    }
    if i0 != 2 && i0 != 3 {
        return false;
    }
    let pfx = &w[..i0 - 1];
    let sfx = &w[i0..];
    if !pfx.bytes().any(|c| c.is_ascii_alphabetic()) {
        return false;
    }
    sfx.bytes().all(|c| c.is_ascii_alphabetic())
}

// ---------------------------------------------------------------------------
// pack_callsign / unpack_callsign
// ---------------------------------------------------------------------------

pub(super) fn idx(table: &[u8], c: char) -> i64 {
    table
        .iter()
        .position(|&t| t as char == c)
        .map(|p| p as i64)
        .unwrap_or(-1)
}

/// Pack a callsign or special token into 28 bits.
/// WSJT-X: `pack28`.
pub fn pack_callsign(c13: &str, ctx: &mut Context) -> u32 {
    let c13 = c13.trim_end();
    let c: Vec<char> = c13.chars().collect();
    if c13 == "DE" {
        return 0;
    }
    if c13 == "QRZ" {
        return 1;
    }
    if c13 == "CQ" {
        return 2;
    }
    if c13.starts_with("CQ_") {
        let n = c13.len();
        if (4..=7).contains(&n) {
            let rest: Vec<char> = c[3..].to_vec();
            let nlet = rest.iter().filter(|x| x.is_ascii_uppercase()).count();
            let nnum = rest.iter().filter(|x| x.is_ascii_digit()).count();
            if nnum == 3 && nlet == 0 {
                let s: String = rest.iter().collect();
                if let Ok(nqsy) = s.parse::<u32>() {
                    return (3 + nqsy) & 0x0fff_ffff;
                }
            }
            if (1..=4).contains(&nlet) && nnum == 0 {
                let mut c4 = vec![' '; 4 - rest.len()];
                c4.extend(rest.iter());
                let mut m: u32 = 0;
                for &x in &c4 {
                    let j = if x.is_ascii_uppercase() { x as u32 - 'A' as u32 + 1 } else { 0 };
                    m = 27 * m + j;
                }
                return (3 + 1000 + m) & 0x0fff_ffff;
            }
        }
    }
    if c13.starts_with('<') {
        ctx.save_hash_call(c13);
        let i2 = c13.find('>').unwrap_or(c13.len());
        let inner = &c13[1..i2];
        let n22 = callsign_hash(inner, 22);
        return (NTOKENS + n22) & 0x0fff_ffff;
    }

    // Standard callsign?
    let n = c.len();
    let mut iarea = 1usize; // 1-based call-area position; 1 means "none"
    for i in (2..=n).rev() {
        if is_digit(c[i - 1]) {
            iarea = i;
            break;
        }
    }
    let mut npdig = 0;
    let mut nplet = 0;
    for i in 1..iarea {
        if is_digit(c[i - 1]) {
            npdig += 1;
        }
        if is_letter(c[i - 1]) {
            nplet += 1;
        }
    }
    let mut nslet = 0;
    for i in iarea + 1..=n {
        if is_letter(c[i - 1]) {
            nslet += 1;
        }
    }
    if iarea < 2 || iarea > 3 || nplet == 0 || npdig >= iarea - 1 || nslet > 3 {
        ctx.save_hash_call(c13);
        let n22 = callsign_hash(c13, 22);
        return (NTOKENS + n22) & 0x0fff_ffff;
    }
    ctx.save_hash_call(c13);
    let callsign: Vec<char> = if iarea == 2 {
        let mut v = vec![' '];
        v.extend(c.iter().take(5));
        v
    } else {
        c.iter().take(6).cloned().collect()
    };
    let g = |i: usize| callsign.get(i).cloned().unwrap_or(' ');
    let i1 = idx(A1, g(0));
    let i2 = idx(A2, g(1));
    let i3 = idx(A3, g(2));
    let i4 = idx(A4, g(3));
    let i5 = idx(A4, g(4));
    let i6 = idx(A4, g(5));
    let n28: i64 = 36 * 10 * 27 * 27 * 27 * i1
        + 10 * 27 * 27 * 27 * i2
        + 27 * 27 * 27 * i3
        + 27 * 27 * i4
        + 27 * i5
        + i6;
    ((n28 + NTOKENS as i64 + MAX22 as i64) & 0x0fff_ffff) as u32
}

/// Unpack a 28-bit callsign field. Returns the callsign text and a success flag.
/// WSJT-X: `unpack28`.
pub fn unpack_callsign(n28_0: u32, ctx: &Context) -> (String, bool) {
    let mut n28 = n28_0;
    let mut success = true;
    let mut c13: String;
    'out: {
        if n28 < NTOKENS {
            if n28 == 0 {
                c13 = "DE".into();
                break 'out;
            }
            if n28 == 1 {
                c13 = "QRZ".into();
                break 'out;
            }
            if n28 == 2 {
                c13 = "CQ".into();
                break 'out;
            }
            if n28 <= 1002 {
                c13 = format!("CQ_{:03}", n28 - 3);
                break 'out;
            }
            if n28 <= 532_443 {
                let mut n = n28 - 1003;
                let i1 = n / (27 * 27 * 27);
                n -= 27 * 27 * 27 * i1;
                let i2 = n / (27 * 27);
                n -= 27 * 27 * i2;
                let i3 = n / 27;
                let i4 = n - 27 * i3;
                let s: String = [i1, i2, i3, i4]
                    .iter()
                    .map(|&i| A4[i as usize] as char)
                    .collect();
                let s = s.trim_start().to_string();
                c13 = format!("CQ_{}", s);
                break 'out;
            }
        }
        // Unused token codes (532444..NTOKENS) go negative here and match no hash: "<...>".
        let n28s = n28 as i64 - NTOKENS as i64;
        if n28s < MAX22 as i64 {
            c13 = if n28s < 0 { "<...>".to_string() } else { ctx.call_from_hash22(n28s as u32) };
            break 'out;
        }
        n28 = n28s as u32;
        let mut n = n28 - MAX22;
        let i1 = n / (36 * 10 * 27 * 27 * 27);
        n -= 36 * 10 * 27 * 27 * 27 * i1;
        let i2 = n / (10 * 27 * 27 * 27);
        n -= 10 * 27 * 27 * 27 * i2;
        let i3 = n / (27 * 27 * 27);
        n -= 27 * 27 * 27 * i3;
        let i4 = n / (27 * 27);
        n -= 27 * 27 * i4;
        let i5 = n / 27;
        let i6 = n - 27 * i5;
        let get = |t: &[u8], i: u32| -> Option<char> { t.get(i as usize).map(|&b| b as char) };
        match (
            get(A1, i1),
            get(A2, i2),
            get(A3, i3),
            get(A4, i4),
            get(A4, i5),
            get(A4, i6),
        ) {
            (Some(a), Some(b), Some(c), Some(d), Some(e), Some(f)) => {
                let s: String = [a, b, c, d, e, f].iter().collect();
                c13 = s.trim_start().to_string();
            }
            _ => {
                c13 = "QU1RK".into();
                success = false;
                break 'out;
            }
        }
        if !is_valid_unpacked_call(&c13) {
            c13 = "QU1RK".into();
            success = false;
        }
    }
    // An embedded blank (after trimming) makes the call invalid.
    let t = c13.trim_end();
    if t.contains(' ') {
        return ("QU1RK".into(), false);
    }
    (t.to_string(), success)
}

/// `stdcall`: does `callsign` fit the standard 28-bit callsign format?
pub fn is_std_call(callsign: &str) -> bool {
    let c: Vec<char> = callsign.trim_end().chars().collect();
    let n = c.len();
    let mut iarea = 1usize;
    for i in (2..=n).rev() {
        if is_digit(c[i - 1]) {
            iarea = i;
            break;
        }
    }
    let mut npdig = 0;
    let mut nplet = 0;
    for i in 1..iarea {
        if is_digit(c[i - 1]) {
            npdig += 1;
        }
        if is_letter(c[i - 1]) {
            nplet += 1;
        }
    }
    let nslet = (iarea + 1..=n).filter(|&i| is_letter(c[i - 1])).count();
    !(iarea < 2 || iarea > 3 || nplet == 0 || npdig >= iarea - 1 || nslet > 3)
}

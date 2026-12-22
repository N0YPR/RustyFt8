// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Free-text codec and message word splitting.

use super::*;

/// WSJT-X: `packtext77`.
pub(super) fn pack_free_text_value(text: &str) -> u128 {
    // First 13 characters, then Fortran `adjustr`: trailing blanks move to the front.
    let t: String = text.chars().take(13).collect();
    let t = t.trim_end();
    let n = t.chars().count();
    let mut w = vec![' '; 13 - n];
    w.extend(t.chars());
    let mut v: u128 = 0;
    for c in w {
        let j = C42.iter().position(|&x| x as char == c).unwrap_or(0) as u128;
        v = v * 42 + j;
    }
    v
}

/// WSJT-X: `unpacktext77`.
pub(super) fn unpack_free_text_value(mut v: u128) -> String {
    let mut out = vec![' '; 13];
    for i in (0..13).rev() {
        out[i] = C42[(v % 42) as usize] as char;
        v /= 42;
    }
    out.iter().collect()
}

// ---------------------------------------------------------------------------
// Word splitting
// ---------------------------------------------------------------------------

/// Upper-case, collapse blanks, split into words (each truncated to 13 chars); apply
/// the `CQ nnn`/`CQ aaaa` -> `CQ_xxx` rewrite.
/// WSJT-X: `split77`.
pub fn split_message(msg: &str) -> Vec<String> {
    let mut words: Vec<String> = msg
        .to_uppercase()
        .split_whitespace()
        .map(|w| w.chars().take(13).collect::<String>())
        .collect();
    if words.len() >= 3 {
        let (_, ok1) = check_callsign(&words[2]);
        if ok1 && words[0] == "CQ" {
            let w2: String = words[1].chars().take(10).collect();
            words[0] = format!("CQ_{}", w2);
            words.remove(1);
        }
    }
    words
}

pub(super) fn wd(w: &[String], i: usize) -> &str {
    // 1-based word accessor returning "" beyond the end
    w.get(i - 1).map(|s| s.as_str()).unwrap_or("")
}

// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Maidenhead grid <-> integer conversions.



pub(super) fn is_grid4(s: &str) -> bool {
    // is_grid4 looks at exactly the first 4 characters of the word.
    let b: Vec<char> = s.chars().collect();
    let t: String = b.iter().take(4).collect();
    if t.len() != 4 {
        return false;
    }
    let c: Vec<char> = t.chars().collect();
    ('A'..='R').contains(&c[0])
        && ('A'..='R').contains(&c[1])
        && c[2].is_ascii_digit()
        && c[3].is_ascii_digit()
}


pub(super) fn is_grid6(s: &str) -> bool {
    let c: Vec<char> = s.chars().collect();
    c.len() == 6
        && ('A'..='R').contains(&c[0])
        && ('A'..='R').contains(&c[1])
        && c[2].is_ascii_digit()
        && c[3].is_ascii_digit()
        && ('A'..='X').contains(&c[4])
        && ('A'..='X').contains(&c[5])
}

/// WSJT-X: `to_grid4`.
pub(super) fn grid4_from_index(mut n: i64) -> Option<String> {
    let j1 = n / 1800;
    if !(0..=17).contains(&j1) {
        return None;
    }
    n -= j1 * 1800;
    let j2 = n / 100;
    if !(0..=17).contains(&j2) {
        return None;
    }
    n -= j2 * 100;
    let j3 = n / 10;
    if !(0..=9).contains(&j3) {
        return None;
    }
    let j4 = n - j3 * 10;
    if !(0..=9).contains(&j4) {
        return None;
    }
    Some(format!(
        "{}{}{}{}",
        (b'A' + j1 as u8) as char,
        (b'A' + j2 as u8) as char,
        j3,
        j4
    ))
}

/// WSJT-X: `to_grid6`.
pub(super) fn grid6_from_index(mut n: i64) -> Option<String> {
    let j1 = n / (18 * 10 * 10 * 24 * 24);
    if !(0..=17).contains(&j1) {
        return None;
    }
    n -= j1 * 18 * 10 * 10 * 24 * 24;
    let j2 = n / (10 * 10 * 24 * 24);
    if !(0..=17).contains(&j2) {
        return None;
    }
    n -= j2 * 10 * 10 * 24 * 24;
    let j3 = n / (10 * 24 * 24);
    if !(0..=9).contains(&j3) {
        return None;
    }
    n -= j3 * 10 * 24 * 24;
    let j4 = n / (24 * 24);
    if !(0..=9).contains(&j4) {
        return None;
    }
    n -= j4 * 24 * 24;
    let j5 = n / 24;
    if !(0..=23).contains(&j5) {
        return None;
    }
    let j6 = n - j5 * 24;
    if !(0..=23).contains(&j6) {
        return None;
    }
    Some(format!(
        "{}{}{}{}{}{}",
        (b'A' + j1 as u8) as char,
        (b'A' + j2 as u8) as char,
        j3,
        j4,
        (b'A' + j5 as u8) as char,
        (b'A' + j6 as u8) as char
    ))
}

/// WSJT-X: `to_grid`.
pub(super) fn grid_from_index(mut n: i64) -> Option<String> {
    let j1 = n / (18 * 10 * 10 * 25 * 25);
    if !(0..=17).contains(&j1) {
        return None;
    }
    n -= j1 * 18 * 10 * 10 * 25 * 25;
    let j2 = n / (10 * 10 * 25 * 25);
    if !(0..=17).contains(&j2) {
        return None;
    }
    n -= j2 * 10 * 10 * 25 * 25;
    let j3 = n / (10 * 25 * 25);
    if !(0..=9).contains(&j3) {
        return None;
    }
    n -= j3 * 10 * 25 * 25;
    let j4 = n / (25 * 25);
    if !(0..=9).contains(&j4) {
        return None;
    }
    n -= j4 * 25 * 25;
    let j5 = n / 25;
    if !(0..=24).contains(&j5) {
        return None;
    }
    let j6 = n - j5 * 25;
    if !(0..=24).contains(&j6) {
        return None;
    }
    let mut s = format!(
        "{}{}{}{}",
        (b'A' + j1 as u8) as char,
        (b'A' + j2 as u8) as char,
        j3,
        j4
    );
    if j5 != 24 || j6 != 24 {
        s.push((b'A' + j5 as u8) as char);
        s.push((b'A' + j6 as u8) as char);
    }
    Some(s)
}

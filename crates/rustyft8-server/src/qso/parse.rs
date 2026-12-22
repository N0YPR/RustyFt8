// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Structured view of a decoded FT8 message, plus callsign/grid helpers for QSO logic.

use rustyft8::message::check_callsign;

/// What follows the two callsigns.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Tail {
    /// Just two calls, e.g. `K1ABC W9XYZ`.
    None,
    Grid(String),
    /// Signal report, e.g. `-11`.
    Report(i32),
    /// `R-11`
    RReport(i32),
    /// Lone `R`, optionally followed by a grid (`R FN42`).
    R(Option<String>),
    Rrr,
    Rr73,
    Seventy3,
    Other(String),
}

/// A decoded standard-form message: `TO FROM [tail]` or `CQ [mod] FROM [grid]`.
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct Parsed {
    /// Addressee: a callsign, or `CQ` / `QRZ` / `DE`.
    pub to: String,
    pub from: String,
    pub tail: Tail,
    /// `CQ` or `QRZ` call.
    pub cq: bool,
    /// Directed-CQ modifier (`DX`, `TEST`, `NA`, `123`, ...).
    pub cq_mod: Option<String>,
}

/// Is `s` exactly a 4-character Maidenhead locator (and not `RR73`)?
pub fn is_grid4(s: &str) -> bool {
    let c: Vec<char> = s.chars().collect();
    c.len() == 4
        && ('A'..='R').contains(&c[0])
        && ('A'..='R').contains(&c[1])
        && c[2].is_ascii_digit()
        && c[3].is_ascii_digit()
        && s != "RR73"
}

fn parse_report(s: &str) -> Option<i32> {
    let t = s.strip_prefix('+').unwrap_or(s);
    if (s.starts_with('+') || s.starts_with('-')) && t.len() <= 3 {
        t.parse::<i32>().ok().filter(|n| (-50..=49).contains(n))
    } else {
        None
    }
}

fn parse_tail(w: &[&str]) -> Tail {
    match w {
        [] => Tail::None,
        ["R", g] if is_grid4(g) => Tail::R(Some((*g).to_string())),
        [t, ..] => {
            let t = *t;
            if t == "RRR" {
                Tail::Rrr
            } else if t == "RR73" {
                Tail::Rr73
            } else if t == "73" {
                Tail::Seventy3
            } else if t == "R" {
                Tail::R(None)
            } else if is_grid4(t) {
                Tail::Grid(t.to_string())
            } else if let Some(n) = parse_report(t) {
                Tail::Report(n)
            } else if let Some(n) = t.strip_prefix('R').and_then(parse_report) {
                Tail::RReport(n)
            } else {
                Tail::Other(t.to_string())
            }
        }
    }
}

/// Does `w` look like a callsign (letters+digits, at least 3 characters, `/` allowed)?
pub fn looks_like_call(w: &str) -> bool {
    w.len() >= 3
        && w.chars().all(|c| c.is_ascii_uppercase() || c.is_ascii_digit() || c == '/')
        && w.chars().any(|c| c.is_ascii_digit())
        && w.chars().any(|c| c.is_ascii_uppercase())
}

fn is_cq_modifier(w: &str) -> bool {
    (!w.is_empty() && w.len() <= 4 && w.chars().all(|c| c.is_ascii_uppercase()))
        || (w.len() == 3 && w.chars().all(|c| c.is_ascii_digit()))
}

/// Parse a decoded message. Returns `None` for free text, telemetry, contest exchanges and
/// DXpedition (`RR73;`) messages, none of which take part in a plain QSO sequence.
pub fn parse(text: &str) -> Option<Parsed> {
    if text.contains(';') {
        return None;
    }
    let words: Vec<String> = text
        .split_whitespace()
        .map(|w| w.trim_start_matches('<').trim_end_matches('>').to_string())
        .collect();
    let w: Vec<&str> = words.iter().map(|s| s.as_str()).collect();
    if w.len() < 2 || w.len() > 4 {
        return None;
    }
    if w[0] == "CQ" || w[0] == "QRZ" {
        let (cq_mod, from, rest): (Option<String>, &str, &[&str]) =
            if w.len() >= 3 && is_cq_modifier(w[1]) && looks_like_call(w[2]) {
                (Some(w[1].to_string()), w[2], &w[3..])
            } else {
                (None, w[1], &w[2..])
            };
        if !looks_like_call(from) {
            return None;
        }
        let tail = match rest {
            [] => Tail::None,
            [g] if is_grid4(g) => Tail::Grid((*g).to_string()),
            _ => return None,
        };
        return Some(Parsed { to: w[0].to_string(), from: from.to_string(), tail, cq: true, cq_mod });
    }
    if (!looks_like_call(w[0]) && w[0] != "DE") || !looks_like_call(w[1]) {
        return None;
    }
    let tail = parse_tail(&w[2..]);
    if w.len() == 4 && !matches!(tail, Tail::R(Some(_))) {
        return None;
    }
    Some(Parsed { to: w[0].to_string(), from: w[1].to_string(), tail, cq: false, cq_mod: None })
}

/// Base callsign (`PJ4/K1ABC` and `K1ABC/P` both give `K1ABC`).
pub fn base_call(c: &str) -> String {
    let (bc, ok) = check_callsign(c);
    if ok && !bc.is_empty() {
        bc
    } else {
        c.to_string()
    }
}

/// WSJT-X's GUI `stdCall`: a standard callsign with an optional `/R` or `/P`.
pub fn std_call_gui(w: &str) -> bool {
    let w = w.trim().to_uppercase();
    let core = w.strip_suffix("/R").or_else(|| w.strip_suffix("/P")).unwrap_or(&w);
    let b = core.as_bytes();
    let letter = |c: u8| c.is_ascii_uppercase();
    let digit = |c: u8| c.is_ascii_digit();
    // part 1: [A-Z]{0,2} | [A-Z][0-9] | [0-9][A-Z]; part 2: [0-9][A-Z]{0,3}
    for p1 in 0..=2usize.min(b.len()) {
        let p1_ok = match p1 {
            0 => true,
            1 => letter(b[0]),
            _ => (letter(b[0]) && letter(b[1]))
                || (letter(b[0]) && digit(b[1]))
                || (digit(b[0]) && letter(b[1])),
        };
        let rest = &b[p1..];
        if p1_ok
            && !rest.is_empty()
            && rest.len() <= 4
            && digit(rest[0])
            && rest[1..].iter().all(|&c| letter(c))
        {
            return true;
        }
    }
    false
}

/// Centre of a 4- or 6-character Maidenhead locator as (latitude, longitude) degrees.
pub fn grid_center(g: &str) -> Option<(f64, f64)> {
    let b = g.to_uppercase().into_bytes();
    if b.len() < 4 || !(b'A'..=b'R').contains(&b[0]) || !(b'A'..=b'R').contains(&b[1]) {
        return None;
    }
    if !b[2].is_ascii_digit() || !b[3].is_ascii_digit() {
        return None;
    }
    let mut lon = -180.0 + (b[0] - b'A') as f64 * 20.0 + (b[2] - b'0') as f64 * 2.0;
    let mut lat = -90.0 + (b[1] - b'A') as f64 * 10.0 + (b[3] - b'0') as f64;
    if b.len() >= 6 && (b'A'..=b'X').contains(&b[4]) && (b'A'..=b'X').contains(&b[5]) {
        lon += (b[4] - b'A') as f64 * (2.0 / 24.0) + 1.0 / 24.0;
        lat += (b[5] - b'A') as f64 * (1.0 / 24.0) + 0.5 / 24.0;
    } else {
        lon += 1.0;
        lat += 0.5;
    }
    Some((lat, lon))
}

/// Great-circle distance in km between two grid locators.
pub fn grid_distance_km(a: &str, b: &str) -> Option<f64> {
    let (la, oa) = grid_center(a)?;
    let (lb, ob) = grid_center(b)?;
    let (la, oa, lb, ob) = (la.to_radians(), oa.to_radians(), lb.to_radians(), ob.to_radians());
    let h = ((lb - la) / 2.0).sin().powi(2) + la.cos() * lb.cos() * ((ob - oa) / 2.0).sin().powi(2);
    Some(2.0 * 6371.0 * h.sqrt().asin())
}

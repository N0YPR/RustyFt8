// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The table of stations heard in each slot, which the a7 decoder works from
//! (`ft8_a7_save` in WSJT-X `ft8_a7.f90`).

use super::*;

const MAXDEC: usize = 200;

/// One remembered decode of a previous sequence.
#[derive(Clone, Debug)]
pub struct A7Entry {
    pub dt: f32,
    pub f: f32,
    /// "call_1 call_2" or "CQ DX call_2", with an optional trailing 4-character grid.
    pub msg: String,
}

/// Per-parity tables of decodes: `tables[parity][0]` is the previous same-parity slot,
/// `tables[parity][1]` the current one.
#[derive(Clone, Debug, Default)]
pub struct A7State {
    pub tables: [[Vec<A7Entry>; 2]; 2],
}

fn isgrid4(g: &str) -> bool {
    let c: Vec<char> = g.chars().collect();
    c.len() == 4
        && ('A'..='R').contains(&c[0])
        && ('A'..='R').contains(&c[1])
        && c[2].is_ascii_digit()
        && c[3].is_ascii_digit()
}

impl A7State {
    /// New slot of the given parity: the current table becomes the previous one.
    pub fn begin_slot(&mut self, j: usize) {
        self.tables[j][0] = std::mem::take(&mut self.tables[j][1]);
    }

    /// `ft8_a7_save`: record a decode in the current table.
    pub fn save(&mut self, j: usize, dt: f32, f: f32, msg: &str) {
        if msg.contains('/') || msg.contains('<') {
            return;
        }
        let w = split_message(msg);
        if w.is_empty() || w[0].starts_with("CQ_") {
            return;
        }
        if self.tables[j][1].len() >= MAXDEC {
            return;
        }
        let w2 = w.get(1).cloned().unwrap_or_default();
        let mut m = format!("{} {}", w[0], w2);
        if w[0] == "CQ" && w2.len() <= 2 {
            m = format!("CQ {} {}", w2, w.get(2).cloned().unwrap_or_default());
        }
        if isgrid4(w.last().unwrap()) {
            m = format!("{} {}", m.trim_end(), w.last().unwrap());
        }
        let m = m.trim_end().to_string();
        self.tables[j][1].push(A7Entry { dt, f, msg: m.clone() });
        // If the previous sequence had this station at this frequency, we have already decoded
        // (and subtracted) its follow-up: flag the old entry "do not use".
        let w = split_message(&m);
        let w2 = w.get(1).cloned().unwrap_or_default();
        for e in self.tables[j][0].iter_mut() {
            if e.f <= -98.0 {
                continue;
            }
            let i2 = e.msg.find(&format!(" {}", w2)).map(|p| p + 1).unwrap_or(0);
            if (f - e.f).abs() <= 3.0 && i2 >= 3 {
                e.f = -98.0;
            }
        }
    }
}

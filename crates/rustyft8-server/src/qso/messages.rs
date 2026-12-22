// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The six canned FT8 transmit messages (WSJT-X `genStdMsgs` / `genCQMsg`, 77-bit mode).

use super::parse::{base_call, std_call_gui};

/// Build Tx1..Tx6 as `[tx1, tx2, tx3, tx4, tx5, tx6]`.
///
/// * Tx1 `DX ME GRID`, Tx2 `DX ME -12`, Tx3 `DX ME R-12`, Tx4 `DX ME RR73` (or `RRR`),
///   Tx5 `DX ME 73`, Tx6 `CQ ME GRID`.
/// * Nonstandard callsigns use the hashed forms `<DX> ME` / `DX <ME>` exactly as WSJT-X does.
///
/// `his_call` empty yields only Tx6. `rpt` is the report to send (clamped to -50..=49).
pub fn gen_std_msgs(
    my_call: &str,
    my_grid: &str,
    his_call: &str,
    rpt: i32,
    send_rr73: bool,
    cq_modifier: Option<&str>,
) -> [String; 6] {
    let my = my_call.trim().to_uppercase();
    let grid: String = my_grid.trim().to_uppercase().chars().take(4).collect();
    let mut out: [String; 6] = Default::default();

    // Tx6: CQ
    let cq = match cq_modifier.filter(|m| !m.is_empty()) {
        Some(m) => format!("CQ {m}"),
        None => "CQ".to_string(),
    };
    out[5] = if std_call_gui(&my) && !grid.is_empty() {
        format!("{cq} {my} {grid}")
    } else {
        format!("{cq} {my}")
    };

    let his = his_call.trim().to_uppercase();
    if his.is_empty() {
        return out;
    }
    let my_base = base_call(&my);
    let his_base = base_call(&his);
    let b_my = std_call_gui(&my);
    let b_his = std_call_gui(&his);

    let mut t0 = format!("{his_base} {my_base} ");
    if b_his && b_my {
        t0 = format!("{his} {my} ");
    }
    let t0a = format!("<{his}> {my} ");
    let t0b = format!("{his} <{my}> ");

    // Tx1
    let mut tx1 = format!("{t0}{grid}");
    if !b_my {
        tx1 = t0a.trim_end().to_string();
    }
    let mut t = t0.clone();
    if !b_my {
        t = t0b.clone();
    }
    if !b_his {
        t = t0a.clone();
        tx1 = format!("{t0a}{grid}");
    }
    out[0] = tx1.trim_end().to_string();

    // Tx2 / Tx3
    let n = rpt.clamp(-50, 49);
    let sent = format!("{:+03}", n);
    out[1] = format!("{t}{sent}");
    out[2] = format!("{t}R{sent}");

    // Tx4 / Tx5
    let closing = if send_rr73 { "RR73" } else { "RRR" };
    let mut t4 = format!("{t0}{closing}");
    let mut t5 = format!("{t0}73");
    if !b_his && b_my {
        t4 = format!("{his} <{my}> {closing}");
        t5 = format!("{his} <{my}> 73");
    }
    if b_his && !b_my {
        t4 = format!("<{his}> {my} {closing}");
        t5 = format!("<{his}> {my} 73");
    }
    out[3] = t4;
    out[4] = t5;
    out
}

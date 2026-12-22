// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Replays simulated scenarios and checks the decoder's output against what the reference
//! WSJT-X decoder produced for the same audio (recorded by `tools/gen_decode_fixtures.py`).
//!
//! Messages and AP types must match exactly; SNR/DT/frequency allow tiny float differences.

use rustyft8::{Decoder, Params};
use rustyft8::audio::sim::{simulate, SimSignal};

struct Expect {
    slot: usize,
    snr: i32,
    dt: f32,
    freq: f32,
    ap: i32,
    msg: String,
}

struct Case {
    name: String,
    depth: i32,
    contest: i32,
    ap: bool,
    my: String,
    his: String,
    grid: String,
    a8: bool,
    slots: Vec<(u64, Vec<SimSignal>)>,
    expect: Vec<Expect>,
}

fn dash(s: &str) -> String {
    if s == "-" {
        String::new()
    } else {
        s.to_string()
    }
}

fn parse() -> Vec<Case> {
    let data = include_str!("data/decode_cases.tsv");
    let mut cases = Vec::new();
    let mut cur: Option<Case> = None;
    for line in data.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        match f[0] {
            "CASE" => {
                cur = Some(Case {
                    name: f[1].into(),
                    depth: f[2].parse().unwrap(),
                    contest: f[3].parse().unwrap(),
                    ap: f[4] == "1",
                    my: dash(f[5]),
                    his: dash(f[6]),
                    grid: dash(f[7]),
                    a8: f[8] == "1",
                    slots: Vec::new(),
                    expect: Vec::new(),
                })
            }
            "SLOT" => cur.as_mut().unwrap().slots.push((f[1].parse().unwrap(), Vec::new())),
            "SIG" => cur.as_mut().unwrap().slots.last_mut().unwrap().1.push(SimSignal {
                message: f[1].into(),
                freq: f[2].parse().unwrap(),
                dt: f[3].parse().unwrap(),
                snr_db: f[4].parse().unwrap(),
            }),
            "EXPECT" => cur.as_mut().unwrap().expect.push(Expect {
                slot: f[1].parse().unwrap(),
                snr: f[2].parse().unwrap(),
                dt: f[3].parse().unwrap(),
                freq: f[4].parse().unwrap(),
                ap: f[5].parse().unwrap(),
                msg: f[6].into(),
            }),
            "END" => cases.push(cur.take().unwrap()),
            _ => {}
        }
    }
    cases
}

#[test]
fn decoder_matches_wsjtx_on_simulated_slots() {
    let cases = parse();
    assert!(cases.len() >= 20);
    let mut problems = Vec::new();
    let mut total = 0;
    for c in &cases {
        let mut dec = Decoder::new();
        dec.set_calls(&c.my, &c.his);
        let params = Params {
            depth: c.depth,
            contest_mode: c.contest,
            use_ap: c.ap,
            dx_grid: c.grid.clone(),
            try_a8: c.a8,
            sequence: 0,
            ..Params::default()
        };
        for (si, (seed, sigs)) in c.slots.iter().enumerate() {
            let audio = simulate(sigs, *seed, 100.0);
            let got = dec.decode(&audio, &params);
            let want: Vec<&Expect> = c.expect.iter().filter(|e| e.slot == si).collect();
            total += want.len();
            for e in &want {
                match got.iter().find(|g| g.message == e.msg) {
                    None => problems.push(format!("{} slot {si}: missing {:?}", c.name, e.msg)),
                    Some(g) => {
                        if (g.snr - e.snr).abs() > 1
                            || (g.dt - e.dt).abs() > 0.051
                            || (g.freq - e.freq).abs() > 1.0
                            || g.ap_type != e.ap
                        {
                            problems.push(format!(
                                "{} slot {si}: {:?} got snr={} dt={:.2} f={:.0} ap={} want snr={} dt={:.1} f={:.0} ap={}",
                                c.name, e.msg, g.snr, g.dt, g.freq, g.ap_type, e.snr, e.dt, e.freq, e.ap
                            ));
                        }
                    }
                }
            }
            for g in &got {
                if !want.iter().any(|e| e.msg == g.message) {
                    problems.push(format!("{} slot {si}: extra decode {:?}", c.name, g.message));
                }
            }
        }
    }
    assert!(total > 150, "fixture too small: {total}");
    assert!(problems.is_empty(), "{} differences vs WSJT-X:\n{}", problems.len(), problems.join("\n"));
}

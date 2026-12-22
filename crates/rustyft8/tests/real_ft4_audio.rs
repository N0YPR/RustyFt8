// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Real off-air FT4 slots decoded against WSJT-X's own output (recorded by the reference
//! decoder `build/ref/ft4ref`). Recorded on 20 m, 2026-12-22, a busy band.
//!
//! RustyFT8 is not yet identical to WSJT-X on FT4: a handful of decodes per hundred are still
//! missed. The test pins the current behaviour so that it cannot silently regress, and the
//! allowance is tightened as the remaining differences are fixed.

use rustyft8::ft4::decode::{Decoder, Params};
use rustyft8::read_wav;
use std::collections::BTreeMap;

/// Messages WSJT-X finds that RustyFT8 does not yet. Each is a known gap, not an accepted one.
const KNOWN_MISSES: &[&str] = &[
    "KC9RXM W4TM EM73",
    "KC3SUW K9OM +03",
    "K9OM <...> R+13",
    "KB5ROD KF0UR +09",
];

#[test]
fn real_ft4_slots_match_wsjtx() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_ft4");
    let mut expected: BTreeMap<String, Vec<(i32, f32, f32, String)>> = BTreeMap::new();
    for line in std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap().lines() {
        let f: Vec<&str> = line.split('\t').collect();
        expected.entry(f[0].into()).or_default().push((
            f[1].parse().unwrap(),
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].into(),
        ));
    }
    assert_eq!(expected.len(), 4);

    let mut missing = Vec::new();
    let mut extra = Vec::new();
    let mut mismatched = Vec::new();
    let mut total = 0;
    for (name, want) in &expected {
        let audio = read_wav(format!("{dir}/{name}")).unwrap();
        let got = Decoder::new().decode(&audio, &Params::default());
        total += want.len();
        for (snr, dt, freq, msg) in want {
            match got.iter().find(|g| &g.message == msg) {
                None => missing.push(format!("{name}: {msg:?}")),
                Some(g) => {
                    // SNR is derived from the candidate's peak height, so allow a few dB.
                    if (g.snr - snr).abs() > 3 || (g.dt - dt).abs() > 0.12 || (g.freq - freq).abs() > 3.0 {
                        mismatched.push(format!(
                            "{name}: {msg:?} got snr {} dt {:.1} f {:.0}, WSJT-X snr {snr} dt {dt} f {freq}",
                            g.snr, g.dt, g.freq
                        ));
                    }
                }
            }
        }
        for g in &got {
            if !want.iter().any(|w| w.3 == g.message) {
                extra.push(format!("{name}: {:?}", g.message));
            }
        }
    }
    assert!(total >= 60, "fixture too small: {total}");
    assert!(mismatched.is_empty(), "{} value mismatches:\n{}", mismatched.len(), mismatched.join("\n"));

    // Every miss must be one of the known gaps: a new one is a regression.
    let unexpected: Vec<&String> =
        missing.iter().filter(|m| !KNOWN_MISSES.iter().any(|k| m.contains(k))).collect();
    assert!(unexpected.is_empty(), "new misses vs WSJT-X:\n{unexpected:#?}");
    // And the gap must not grow.
    assert!(
        missing.len() <= KNOWN_MISSES.len(),
        "more misses ({}) than the {} known gaps",
        missing.len(),
        KNOWN_MISSES.len()
    );
    // Extra decodes are allowed only if they are plausible: none should be frequent.
    assert!(extra.len() <= 1, "unexpected extra decodes:\n{extra:#?}");
}

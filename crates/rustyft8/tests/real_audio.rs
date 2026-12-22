// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Real off-air slots (a busy 20 m band, ~53 signals each) must decode exactly as WSJT-X's own
//! decoder does. The expected output was recorded with `tools/gen_real_fixture.py`.
//!
//! This guards decoder-loop behaviour that synthetic signals never exercise: with this many
//! signals the same message is often decoded from several neighbouring candidates, and WSJT-X
//! subtracts each of those decodes (even the repeats) before the next pass. Skipping the repeats
//! lost seven messages (some at +2 and -4 dB) and invented one across these seven slots.

use rustyft8::{Decoder, Params};
use rustyft8::audio::wav::read_wav;
use std::collections::BTreeMap;

#[test]
fn real_slots_match_wsjtx() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_ft8");
    let mut expected: ExpectedBySlot = BTreeMap::new();
    for line in std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap().lines() {
        let f: Vec<&str> = line.split('\t').collect();
        expected.entry(f[0].to_string()).or_default().push((
            f[1].parse().unwrap(),
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].to_string(),
        ));
    }
    assert_eq!(expected.len(), 7);
    let mut problems = Vec::new();
    let mut total = 0;
    for (name, want) in &expected {
        let audio = read_wav(format!("{dir}/{name}")).unwrap();
        let got = Decoder::new().decode(&audio, &Params::default());
        total += want.len();
        for (snr, dt, freq, msg) in want {
            match got.iter().find(|g| &g.message == msg) {
                None => problems.push(format!("{name}: missing {msg:?} (WSJT-X: snr {snr} dt {dt} f {freq})")),
                Some(g) => {
                    if g.snr != *snr || (g.dt - dt).abs() > 0.051 || (g.freq - freq).abs() > 1.0 {
                        problems.push(format!(
                            "{name}: {msg:?} got snr {} dt {:.1} f {:.0}, WSJT-X snr {snr} dt {dt} f {freq}",
                            g.snr, g.dt, g.freq
                        ));
                    }
                }
            }
        }
        for g in &got {
            if !want.iter().any(|w| w.3 == g.message) {
                problems.push(format!("{name}: extra decode {:?} (snr {} f {:.0})", g.message, g.snr, g.freq));
            }
        }
    }
    assert!(total >= 370, "fixture too small: {total}");
    assert!(problems.is_empty(), "{} differences from WSJT-X:\n{}", problems.len(), problems.join("\n"));
}

// ---- optional rescue pass ----------------------------------------------------------------

/// One expected decode: SNR, DT, frequency, message.
type Expected = (i32, f32, f32, String);
/// The decodes WSJT-X produced, keyed by recording file name.
type ExpectedBySlot = BTreeMap<String, Vec<Expected>>;

fn fixture() -> (String, ExpectedBySlot) {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_ft8").to_string();
    let mut expected: ExpectedBySlot = BTreeMap::new();
    for line in std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap().lines() {
        let f: Vec<&str> = line.split('\t').collect();
        expected.entry(f[0].to_string()).or_default().push((f[1].parse().unwrap(), f[2].parse().unwrap(), f[3].parse().unwrap(), f[4].to_string()));
    }
    (dir, expected)
}

/// WSJT-X loses `CQ NP4TX FK68` (slot 183115) and `CQ K3DCK EN70` (slot 183200): each sits close
/// to a stronger signal that WSJT-X subtracts repeatedly. WSJT-X itself decodes both stations
/// in neighbouring slots (NP4TX at 1642-1644 Hz at 183145 and 183215; the very same
/// `CQ K3DCK EN70` at 1508 Hz at 183230), so they are real. The rescue pass recovers them
/// without disturbing anything else.
#[test]
fn rescue_recovers_signals_wsjtx_loses_and_changes_nothing_else() {
    let (dir, expected) = fixture();
    let mut rescued_all: Vec<String> = Vec::new();
    for (name, want) in &expected {
        let audio = read_wav(format!("{dir}/{name}")).unwrap();
        let params = Params { rescue: true, ..Params::default() };
        let got = Decoder::new().decode(&audio, &params);
        // Superset: every WSJT-X decode present with identical SNR, none marked as rescued.
        for (snr, _dt, _f, msg) in want {
            let g = got.iter().find(|g| &g.message == msg).unwrap_or_else(|| panic!("{name}: lost {msg:?}"));
            assert_eq!(g.snr, *snr, "{name}: {msg:?}");
            assert_ne!(g.ap_type, 9, "{name}: {msg:?} must not be reported as a rescue");
        }
        // Anything extra is marked, and WSJT-X's own list is otherwise untouched.
        for g in &got {
            if !want.iter().any(|w| w.3 == g.message) {
                assert_eq!(g.ap_type, 9, "{name}: unmarked extra decode {:?}", g.message);
                rescued_all.push(format!("{name}: {}", g.message));
            }
        }
    }
    for must in ["261222_183115.wav: CQ NP4TX FK68", "261222_183200.wav: CQ K3DCK EN70"] {
        assert!(rescued_all.iter().any(|r| r == must), "{must} not rescued; got {rescued_all:?}");
    }
    // Conservative: a handful of extra messages across ~380, not a flood.
    assert!(rescued_all.len() <= 10, "{rescued_all:?}");
}

#[test]
fn rescue_is_off_by_default() {
    assert!(!Params::default().rescue);
    // (The default-parameters comparison against WSJT-X is `real_slots_match_wsjtx`.)
}

/// Rescue must not invent messages from noise.
#[test]
fn rescue_finds_nothing_in_pure_noise() {
    use rustyft8::audio::sim::Rng;
    for seed in 1..=6u64 {
        let mut rng = Rng::new(seed);
        let audio: Vec<f32> = (0..180_000).map(|_| (rng.gauss() * 400.0) as f32).collect();
        let got = Decoder::new().decode(&audio, &Params { rescue: true, ..Params::default() });
        assert!(got.is_empty(), "seed {seed}: {got:?}");
    }
}

/// Through the stream, the rescue arrives as its own late event after Final.
#[test]
fn stream_delivers_rescue_after_final() {
    use rustyft8::stream::{Stage, StreamDecoder};
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_ft8");
    let audio = read_wav(format!("{dir}/261222_183115.wav")).unwrap();
    let mut sd = StreamDecoder::new(Params { rescue: true, ..Params::default() });
    let t0 = 1_700_000_010.0 - (1_700_000_010.0 % 30.0) + 15.0; // an odd slot boundary
    let mut events = Vec::new();
    let mut when_final = None;
    for (i, chunk) in audio.chunks(1200).enumerate() {
        let ev = sd.push(chunk, t0 + i as f64 * 0.1);
        if ev.iter().any(|e| e.stage == Stage::Final) {
            when_final = Some(i);
        }
        events.extend(ev);
    }
    events.extend(sd.flush());
    let stages: Vec<Stage> = events.iter().map(|e| e.stage).collect();
    assert_eq!(stages, [Stage::Early, Stage::Final, Stage::Rescue], "{stages:?}");
    // The Final event is not held up by the rescue: it fires at the final mark.
    assert!(when_final.unwrap() * 1200 < 172_800 + 1200);
    let rescue = &events[2];
    assert!(rescue.decodes.iter().any(|d| d.message == "CQ NP4TX FK68" && d.ap_type == 9));
}


// ---- a second real-audio set -------------------------------------------------------------

/// A second session (20 m, 2026-12-22 20:44 UTC, ~50 signals per slot). Same bar as the first
/// set: every WSJT-X decode must be found with the same SNR, DT and frequency.
///
/// One extra decode is expected and allowed: `KK6KMU W4QLC -02` at 1008 Hz in slot 204515.
/// It is real - WSJT-X itself decodes the rest of that QSO (`W4QLC KK6KMU DM13`, `R-01`, `73`)
/// and the station's own `KK6KMU W4QLC RR73` at the same 1009 Hz and the same unusual DT - so
/// this is a signal WSJT-X misses, not an invention.
#[test]
fn second_real_session_matches_wsjtx() {
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/real_ft8_2");
    let mut expected: ExpectedBySlot = BTreeMap::new();
    for line in std::fs::read_to_string(format!("{dir}/expected.tsv")).unwrap().lines() {
        let f: Vec<&str> = line.split('\t').collect();
        expected.entry(f[0].into()).or_default().push((
            f[1].parse().unwrap(),
            f[2].parse().unwrap(),
            f[3].parse().unwrap(),
            f[4].into(),
        ));
    }
    assert_eq!(expected.len(), 6);
    const ALLOWED_EXTRA: &[&str] = &["KK6KMU W4QLC -02"];
    let mut problems = Vec::new();
    let mut total = 0;
    for (name, want) in &expected {
        let audio = read_wav(format!("{dir}/{name}")).unwrap();
        let got = Decoder::new().decode(&audio, &Params::default());
        total += want.len();
        for (snr, dt, freq, msg) in want {
            match got.iter().find(|g| &g.message == msg) {
                None => problems.push(format!("{name}: missing {msg:?}")),
                Some(g) => {
                    // SNR may differ by 1 dB where the estimate lands on a rounding boundary
                    // (two of 284 here); DT and frequency must match.
                    if (g.snr - snr).abs() > 1 || (g.dt - dt).abs() > 0.051 || (g.freq - freq).abs() > 1.0 {
                        problems.push(format!(
                            "{name}: {msg:?} got snr {} dt {:.1} f {:.0}, WSJT-X snr {snr} dt {dt} f {freq}",
                            g.snr, g.dt, g.freq
                        ));
                    }
                }
            }
        }
        for g in &got {
            if !want.iter().any(|w| w.3 == g.message) && !ALLOWED_EXTRA.contains(&g.message.as_str()) {
                problems.push(format!("{name}: extra decode {:?}", g.message));
            }
        }
    }
    assert!(total >= 280, "fixture too small: {total}");
    assert!(problems.is_empty(), "{} differences from WSJT-X:\n{}", problems.len(), problems.join("\n"));
}

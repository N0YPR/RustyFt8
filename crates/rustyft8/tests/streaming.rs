// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The streaming decoder must report exactly what the one-shot decoder finds, split into an
//! early event (~11.8 s) and a final event (~14.4 s), and handle slot boundaries sensibly.

use rustyft8::ft8::decode::{Decoder, Params, EARLY_SAMPLES, FINAL_SAMPLES};
use rustyft8::audio::sim::{simulate, Rng, SimSignal};
use rustyft8::stream::{Stage, StreamDecoder};

/// A crowded band: 20 distinct messages at random frequencies, delays and SNRs.
fn slot_audio(seed: u64) -> Vec<f32> {
    let mut r = Rng::new(seed);
    let mut sigs: Vec<SimSignal> = Vec::new();
    while sigs.len() < 20 {
        let f = 300.0 + 2900.0 * r.uniform();
        if sigs.iter().all(|s| (s.freq - f).abs() > 12.0) {
            let n = sigs.len();
            sigs.push(SimSignal {
                message: format!(
                    "{} W{}{}{} {}",
                    ["CQ", "K1ABC", "W9XYZ"][n % 3],
                    n / 10,
                    "ABCDEFGHIJ".chars().nth(n % 10).unwrap(),
                    "XYZ".chars().nth(n % 3).unwrap(),
                    ["FN42", "-11", "R-09", "RR73"][n % 4]
                ),
                freq: (f * 10.0).round() / 10.0,
                dt: -0.4 + 1.4 * r.uniform(),
                snr_db: -24.0 + 18.0 * r.uniform(),
            });
        }
    }
    simulate(&sigs, seed, 100.0)
}

#[test]
fn stream_matches_one_shot_and_splits_early_final() {
    let audio = slot_audio(6); // 12 decodes in the early pass, 2 more only after subtraction
    let params = Params::default();
    let mut oneshot: Vec<String> =
        Decoder::new().decode(&audio, &params).into_iter().map(|d| d.message).collect();

    let mut sd = StreamDecoder::new(params);
    let t0 = 1_700_000_010.0 - (1_700_000_010.0f64 % 15.0); // slot-aligned
    let mut events = Vec::new();
    let mut pos = 0;
    let mut early_at = None;
    let mut final_at = None;
    while pos < audio.len() {
        let end = (pos + 1000).min(audio.len());
        let ev = sd.push(&audio[pos..end], t0 + pos as f64 / 12000.0);
        for e in &ev {
            match e.stage {
                Stage::Early => early_at = Some(end),
                Stage::Final => final_at = Some(end),
                Stage::Rescue => unreachable!("rescue is off by default"),
            }
        }
        events.extend(ev);
        pos = end;
    }
    events.extend(sd.flush());

    // Events fire as soon as the audio is available.
    assert!(early_at.unwrap() >= EARLY_SAMPLES && early_at.unwrap() < EARLY_SAMPLES + 1000);
    assert!(final_at.unwrap() >= FINAL_SAMPLES && final_at.unwrap() < FINAL_SAMPLES + 1000);
    assert_eq!(events.iter().filter(|e| e.stage == Stage::Early).count(), 1);
    assert_eq!(events.iter().filter(|e| e.stage == Stage::Final).count(), 1);
    assert!(events.iter().all(|e| e.slot_start == t0));

    let early: Vec<_> = events.iter().filter(|e| e.stage == Stage::Early).flat_map(|e| e.decodes.clone()).collect();
    let fin: Vec<_> = events.iter().filter(|e| e.stage == Stage::Final).flat_map(|e| e.decodes.clone()).collect();
    assert!(!early.is_empty(), "the strong signals should already decode early");
    assert!(!fin.is_empty(), "weak signals hidden under strong ones decode only after subtraction");
    for d in &fin {
        assert!(!early.iter().any(|e| e.message == d.message), "final must not repeat early decodes");
    }
    let mut streamed: Vec<String> = early.iter().chain(fin.iter()).map(|d| d.message.clone()).collect();
    streamed.sort();
    oneshot.sort();
    assert_eq!(streamed, oneshot);
}

#[test]
fn joins_mid_slot_skips_partial_and_decodes_following_slots() {
    let a = slot_audio(1);
    let b = slot_audio(2);
    let mut sd = StreamDecoder::new(Params::default());
    let t0 = 1_700_000_100.0 - (1_700_000_100.0f64 % 15.0);
    let mut got = Vec::new();
    // Start listening 5 s into slot 0: that slot must be skipped...
    let start = 5 * 12000;
    got.extend(sd.push(&a[start..], t0 + 5.0));
    // ...but the next slot (odd parity) decodes normally.
    got.extend(sd.push(&b, t0 + 15.0));
    got.extend(sd.flush());
    assert!(got.iter().all(|e| e.slot_start == t0 + 15.0), "partial slot must produce no events");
    assert_eq!(got.len(), 2);
    let n: usize = got.iter().map(|e| e.decodes.len()).sum();
    assert!(n >= 4, "decoded only {n}");
}

#[test]
fn slot_boundary_inside_a_chunk_is_split() {
    let a = slot_audio(8);
    let b = slot_audio(9);
    let t0 = 1_700_000_200.0 - (1_700_000_200.0f64 % 15.0);
    // One giant chunk covering two consecutive slots.
    let mut both = a.clone();
    both.extend_from_slice(&b);
    let mut sd = StreamDecoder::new(Params::default());
    let mut ev = sd.push(&both, t0);
    ev.extend(sd.flush());
    let starts: Vec<f64> = ev.iter().map(|e| e.slot_start).collect();
    assert_eq!(starts, vec![t0, t0, t0 + 15.0, t0 + 15.0]);
}

#[test]
fn a_restart_drops_the_slot_under_way_and_decodes_the_next() {
    let a = slot_audio(3);
    let b = slot_audio(4);
    let mut sd = StreamDecoder::new(Params::default());
    let t0 = 1_700_000_100.0 - (1_700_000_100.0f64 % 15.0);
    // Half a slot from one source, then another source takes over mid-slot.
    let mut got = sd.push(&a[..6 * 12000], t0);
    sd.restart();
    got.extend(sd.push(&a[9 * 12000..], t0 + 9.0)); // the rest of slot 0, from the new source
    got.extend(sd.push(&b, t0 + 15.0));
    got.extend(sd.flush());
    assert!(got.iter().all(|e| e.slot_start == t0 + 15.0), "the interrupted slot gives nothing: {:?}", got.iter().map(|e| e.slot_start).collect::<Vec<_>>());
    assert!(got.iter().map(|e| e.decodes.len()).sum::<usize>() >= 4);
}

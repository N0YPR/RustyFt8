// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The WebSDR decoder against a real stream: 40 s recorded from a public WebSDR tuned to the 20 m
//! FT8 frequency (14074 kHz USB), each frame with the time it arrived. Decoded, resampled to
//! 12 kHz and given to the FT8 decoder, it must yield FT8 decodes: the stream codec is
//! adaptive, so any mistake in it turns the audio to noise.
#![cfg(feature = "websdr")]

use rustyft8::stream::StreamDecoder;
use rustyft8::Params;
use rustyft8_server::audio::websdr::codec::{Decoder, Event};
use rustyft8_server::audio::Resampler;

/// The recording: (arrival time, frame) pairs. Each record is `len:u32le, time:f64le, bytes`.
fn frames() -> Vec<(f64, Vec<u8>)> {
    let data = std::fs::read(concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/websdr_20m_ft8.bin")).unwrap();
    let mut out = Vec::new();
    let mut i = 0;
    while i + 12 <= data.len() {
        let n = u32::from_le_bytes(data[i..i + 4].try_into().unwrap()) as usize;
        let t = f64::from_le_bytes(data[i + 4..i + 12].try_into().unwrap());
        out.push((t, data[i + 12..i + 12 + n].to_vec()));
        i += 12 + n;
    }
    out
}

#[test]
fn a_real_websdr_stream_decodes_to_ft8() {
    let frames = frames();
    assert!(frames.len() > 500, "{} frames", frames.len());
    let mut dec = Decoder::new();
    let mut audio: Vec<i16> = Vec::new();
    for (_, f) in &frames {
        for e in dec.push(f) {
            if let Event::Samples(s) = e {
                audio.extend(s);
            }
        }
    }
    assert_eq!(dec.rate(), 8000);
    let secs = audio.len() as f64 / 8000.0;
    assert!((38.0..42.0).contains(&secs), "{secs:.1} s of audio from a 40 s recording");
    let rms = (audio.iter().map(|&v| (v as f64).powi(2)).sum::<f64>() / audio.len() as f64).sqrt();
    assert!(rms > 100.0 && rms < 20_000.0, "a sensible level, not silence or overflow: rms {rms:.0}");

    // To 12 kHz, then the streaming decoder, stamped from the first frame's arrival (the audio
    // arrives a little after it was heard; DT absorbs that).
    let mut rs = Resampler::new(8000.0, 12_000.0);
    let x: Vec<f32> = audio.iter().map(|&v| v as f32).collect();
    let mut at12 = rs.push(&x);
    at12.extend(rs.flush());
    let t0 = frames[0].0 - 0.0;
    let mut sd = StreamDecoder::new(Params::default());
    let mut found = Vec::new();
    for (k, chunk) in at12.chunks(1200).enumerate() {
        for ev in sd.push(chunk, t0 + k as f64 * 0.1) {
            found.extend(ev.decodes.into_iter().map(|d| d.message));
        }
    }
    for ev in sd.flush() {
        found.extend(ev.decodes.into_iter().map(|d| d.message));
    }
    found.sort();
    found.dedup();
    println!("{} decodes: {found:#?}", found.len());
    assert!(found.len() >= 3, "FT8 decodes from the WebSDR's audio: {found:?}");
}

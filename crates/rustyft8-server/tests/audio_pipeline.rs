// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! An [`AudioSource`] driving the streaming decoder: the path a live radio will take, tested
//! with a file source so it needs no hardware.

use rustyft8::stream::{Stage, StreamDecoder};
use rustyft8::Params;
use rustyft8_server::audio::{AudioSource, FileSource, Resampler};

/// A real off-air slot replayed through the source trait must decode as it does directly.
#[test]
fn file_source_feeds_the_decoder() {
    let wav = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../rustyft8/tests/data/real_ft8/261222_183115.wav"
    );
    // Decode it directly, as the baseline.
    let audio = rustyft8::read_wav(wav).unwrap();
    let direct: Vec<String> = rustyft8::Decoder::new()
        .decode(&audio, &Params::default())
        .into_iter()
        .map(|d| d.message)
        .collect();
    assert!(direct.len() > 50, "expected a busy slot, got {}", direct.len());

    // Now the same audio through the source trait and the streaming decoder.
    let t0 = 1_700_000_010.0 - (1_700_000_010.0 % 15.0);
    let mut src = FileSource::open(wav, t0, 100).unwrap();
    assert!(src.describe().contains("261222_183115"));
    let mut sd = StreamDecoder::new(Params::default());
    let mut streamed = Vec::new();
    let mut stages = Vec::new();
    while let Some(chunk) = src.next_chunk().unwrap() {
        for ev in sd.push(&chunk.samples, chunk.time) {
            stages.push(ev.stage);
            streamed.extend(ev.decodes.into_iter().map(|d| d.message));
        }
    }
    for ev in sd.flush() {
        stages.push(ev.stage);
        streamed.extend(ev.decodes.into_iter().map(|d| d.message));
    }

    assert_eq!(stages, [Stage::Early, Stage::Final], "one early and one final event");
    let mut a = direct.clone();
    let mut b = streamed.clone();
    a.sort();
    b.sort();
    assert_eq!(a, b, "streaming through an AudioSource changed the decodes");
}

/// A source running at a sound card's rate must still decode after resampling: this is what
/// the live path does with a 48 kHz device.
#[test]
fn resampled_48k_audio_still_decodes() {
    let wav = concat!(
        env!("CARGO_MANIFEST_DIR"),
        "/../rustyft8/tests/data/real_ft8/261222_183115.wav"
    );
    let base = rustyft8::read_wav(wav).unwrap();

    // Upsample 12k -> 48k to stand in for a sound card, then back down as the live path would.
    let mut up = Resampler::new(12_000.0, 48_000.0);
    let mut wide = up.push(&base);
    wide.extend(up.flush());

    let mut down = Resampler::new(48_000.0, 12_000.0);
    let mut back = Vec::new();
    for chunk in wide.chunks(4800) {
        back.extend(down.push(chunk));
    }
    back.extend(down.flush());

    let decoded = rustyft8::Decoder::new().decode(&back, &Params::default());
    let direct = rustyft8::Decoder::new().decode(&base, &Params::default());
    // A round trip through 48 kHz is not lossless, so allow a small shortfall.
    let kept = decoded
        .iter()
        .filter(|d| direct.iter().any(|o| o.message == d.message))
        .count();
    assert!(
        kept * 100 >= direct.len() * 90,
        "resampling lost too much: kept {kept} of {}",
        direct.len()
    );
}

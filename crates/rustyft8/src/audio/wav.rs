// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Minimal WAV input/output for FT8 audio (12 kHz, 16-bit mono is the native format).

use crate::ft8::modulate::SAMPLE_RATE;
use std::path::Path;

/// Read a WAV file as mono samples at 12 kHz scaled like 16-bit integers (+-32768).
/// Other sample rates are converted with a windowed-sinc resampler; multi-channel files
/// use the first channel.
pub fn read_wav<P: AsRef<Path>>(path: P) -> Result<Vec<f32>, String> {
    let mut r = hound::WavReader::open(path).map_err(|e| e.to_string())?;
    let spec = r.spec();
    let ch = spec.channels as usize;
    let raw: Vec<f32> = match (spec.sample_format, spec.bits_per_sample) {
        (hound::SampleFormat::Int, 16) => r
            .samples::<i16>()
            .step_by(ch)
            .map(|s| s.map(|v| v as f32))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?,
        (hound::SampleFormat::Int, b @ (8 | 24 | 32)) => {
            let shift = (b as i32 - 16).max(0);
            r.samples::<i32>()
                .step_by(ch)
                .map(|s| {
                    s.map(|v| {
                        if b == 8 {
                            (v as f32 - 128.0) * 256.0
                        } else {
                            (v >> shift) as f32
                        }
                    })
                })
                .collect::<Result<_, _>>()
                .map_err(|e| e.to_string())?
        }
        (hound::SampleFormat::Float, 32) => r
            .samples::<f32>()
            .step_by(ch)
            .map(|s| s.map(|v| v * 32768.0))
            .collect::<Result<_, _>>()
            .map_err(|e| e.to_string())?,
        (f, b) => return Err(format!("unsupported WAV format {f:?} {b}-bit")),
    };
    if spec.sample_rate == 12000 {
        Ok(raw)
    } else {
        Ok(resample(&raw, spec.sample_rate as f64, SAMPLE_RATE))
    }
}

/// Write mono 16-bit samples (already in +-32768 units) at 12 kHz.
pub fn write_wav<P: AsRef<Path>>(path: P, samples: &[f32]) -> Result<(), String> {
    let spec = hound::WavSpec {
        channels: 1,
        sample_rate: 12000,
        bits_per_sample: 16,
        sample_format: hound::SampleFormat::Int,
    };
    let mut w = hound::WavWriter::create(path, spec).map_err(|e| e.to_string())?;
    for &s in samples {
        w.write_sample(s.round().clamp(-32768.0, 32767.0) as i16).map_err(|e| e.to_string())?;
    }
    w.finalize().map_err(|e| e.to_string())
}

/// Windowed-sinc resampler (Hann window, 32 taps per side).
pub fn resample(x: &[f32], from: f64, to: f64) -> Vec<f32> {
    let ratio = to / from;
    let n_out = (x.len() as f64 * ratio).floor() as usize;
    let cutoff = ratio.min(1.0);
    let half = 32.0;
    let mut out = Vec::with_capacity(n_out);
    for i in 0..n_out {
        let t = i as f64 / ratio;
        let c = t.floor() as i64;
        let mut acc = 0f64;
        let lo = (t - half / cutoff).ceil() as i64;
        let hi = (t + half / cutoff).floor() as i64;
        for k in lo.max(0)..=hi.min(x.len() as i64 - 1) {
            let d = k as f64 - t;
            let a = d * cutoff;
            let sinc = if a.abs() < 1e-9 { 1.0 } else { (std::f64::consts::PI * a).sin() / (std::f64::consts::PI * a) };
            let w = 0.5 * (1.0 + (std::f64::consts::PI * d * cutoff / half).cos());
            acc += x[k as usize] as f64 * sinc * w * cutoff;
        }
        let _ = c;
        out.push(acc as f32);
    }
    out
}

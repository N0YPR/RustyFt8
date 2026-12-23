// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio going out to the radio: the transmit side of [`audio`](super).
//!
//! An [`AudioSink`] plays mono 12 kHz audio at full scale +-1.0 (the transmit level is applied
//! before it gets here). The transmit scheduler decides *when*; a sink just starts playing as
//! soon as it is asked and can be stopped at any moment.

use super::AudioError;
use std::path::PathBuf;

/// Where transmit audio goes: a sound card, a file, or (in tests) a buffer.
pub trait AudioSink: Send {
    /// Start playing `samples` (mono 12 kHz, full scale +-1.0) now, replacing anything still
    /// queued. `time` is the UTC (Unix seconds) the first sample is meant to go out at; a sink
    /// that plays in real time can ignore it, one that records uses it to place the audio.
    /// Returns without waiting for the audio to finish.
    fn play(&mut self, samples: Vec<f32>, time: f64) -> Result<(), AudioError>;

    /// Stop at once, discarding whatever has not been played.
    fn stop(&mut self);

    /// True while audio given to [`play`](Self::play) is still going out.
    fn is_playing(&self) -> bool;

    /// A human-readable description, for logs and the UI.
    fn describe(&self) -> String;
}

/// Writes each transmission to a WAV file instead of playing it: one 15 s, 12 kHz file per slot,
/// named `YYMMDD_HHMMSS.wav` after the slot's UTC start as WSJT-X names its recordings, with
/// the audio placed where it would have been heard. `rustyft8 decode` reads these directly,
/// which makes this the way to check the whole transmit path without a radio.
pub struct WavSink {
    dir: PathBuf,
    period: f64,
    last: Option<PathBuf>,
}

impl WavSink {
    /// Write files into `dir` (created if missing), for slots of `period` seconds (15 for FT8).
    pub fn new(dir: impl Into<PathBuf>, period: f64) -> Result<Self, AudioError> {
        let dir = dir.into();
        std::fs::create_dir_all(&dir).map_err(|e| AudioError::Open(format!("{}: {e}", dir.display())))?;
        Ok(WavSink { dir, period, last: None })
    }

    /// The file written by the last [`play`](AudioSink::play).
    pub fn last_file(&self) -> Option<&std::path::Path> {
        self.last.as_deref()
    }
}

impl AudioSink for WavSink {
    fn play(&mut self, samples: Vec<f32>, time: f64) -> Result<(), AudioError> {
        let slot = (time / self.period).floor() * self.period;
        let len = (self.period * 12_000.0).round() as usize;
        let mut frame = vec![0f32; len];
        let start = ((time - slot) * 12_000.0).round() as usize;
        for (i, s) in samples.iter().enumerate() {
            if let Some(f) = frame.get_mut(start + i) {
                *f = s * 32767.0;
            }
        }
        let path = self.dir.join(format!("{}.wav", utc_stamp(slot)));
        rustyft8::write_wav(&path, &frame).map_err(|e| AudioError::Stream(format!("{}: {e}", path.display())))?;
        self.last = Some(path);
        Ok(())
    }

    fn stop(&mut self) {}

    fn is_playing(&self) -> bool {
        false
    }

    fn describe(&self) -> String {
        format!("WAV files in {}", self.dir.display())
    }
}

/// `YYMMDD_HHMMSS` for a UTC Unix time, as in WSJT-X's file names.
pub fn utc_stamp(t: f64) -> String {
    let secs = t.floor() as i64;
    let (days, rem) = (secs.div_euclid(86_400), secs.rem_euclid(86_400));
    // Civil date from days since 1970-01-01 (Howard Hinnant's algorithm).
    let z = days + 719_468;
    let era = z.div_euclid(146_097);
    let doe = z.rem_euclid(146_097);
    let yoe = (doe - doe / 1460 + doe / 36_524 - doe / 146_096) / 365;
    let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
    let mp = (5 * doy + 2) / 153;
    let d = doy - (153 * mp + 2) / 5 + 1;
    let m = if mp < 10 { mp + 3 } else { mp - 9 };
    let y = yoe + era * 400 + if m <= 2 { 1 } else { 0 };
    format!("{:02}{:02}{:02}_{:02}{:02}{:02}", y % 100, m, d, rem / 3600, rem / 60 % 60, rem % 60)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_stamps() {
        assert_eq!(utc_stamp(0.0), "700101_000000");
        assert_eq!(utc_stamp(1_766_448_030.0), "251223_000030");
        assert_eq!(utc_stamp(951_782_399.9), "000228_235959"); // 2000 is a leap year
        assert_eq!(utc_stamp(951_782_400.0), "000229_000000");
    }
}

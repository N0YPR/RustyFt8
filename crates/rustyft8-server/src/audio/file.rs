// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Audio from a WAV file: the source used to test the whole server without a radio.

use super::{AudioChunk, AudioError, AudioSource};
use std::path::Path;

/// Replays a WAV file as if it were arriving live.
///
/// The file is read once and handed out in chunks with synthetic timestamps, so a test can run
/// the full pipeline deterministically and far faster than real time.
pub struct FileSource {
    samples: Vec<f32>,
    pos: usize,
    chunk: usize,
    start_time: f64,
    name: String,
}

impl FileSource {
    /// Open a WAV file (any rate; converted to 12 kHz mono).
    ///
    /// `start_time` is the system time to report for the first sample, and `chunk_ms` how much
    /// audio each call returns.
    pub fn open<P: AsRef<Path>>(path: P, start_time: f64, chunk_ms: u64) -> Result<Self, AudioError> {
        let name = path.as_ref().display().to_string();
        let samples = rustyft8::read_wav(&path).map_err(AudioError::Open)?;
        Ok(FileSource {
            samples,
            pos: 0,
            chunk: ((chunk_ms * 12_000 / 1000) as usize).max(1),
            start_time,
            name,
        })
    }

    /// Replay a buffer that is already 12 kHz mono (used by tests).
    pub fn from_samples(samples: Vec<f32>, start_time: f64, chunk_ms: u64) -> Self {
        FileSource {
            samples,
            pos: 0,
            chunk: ((chunk_ms * 12_000 / 1000) as usize).max(1),
            start_time,
            name: "<memory>".into(),
        }
    }
}

impl AudioSource for FileSource {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        if self.pos >= self.samples.len() {
            return Ok(None);
        }
        let end = (self.pos + self.chunk).min(self.samples.len());
        let chunk = AudioChunk {
            samples: self.samples[self.pos..end].to_vec(),
            time: self.start_time + self.pos as f64 / 12_000.0,
        };
        self.pos = end;
        Ok(Some(chunk))
    }

    fn describe(&self) -> String {
        format!("file {} ({:.1} s)", self.name, self.samples.len() as f64 / 12_000.0)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn replays_in_chunks_with_consistent_timestamps() {
        let samples: Vec<f32> = (0..12_000).map(|i| i as f32).collect();
        let mut src = FileSource::from_samples(samples.clone(), 1_700_000_000.0, 100);
        let mut got = Vec::new();
        let mut n = 0;
        while let Some(c) = src.next_chunk().unwrap() {
            // Each chunk's timestamp must match its position in the stream.
            assert!((c.time - (1_700_000_000.0 + got.len() as f64 / 12_000.0)).abs() < 1e-9);
            got.extend(c.samples);
            n += 1;
        }
        assert_eq!(got, samples, "the stream must survive chunking");
        assert_eq!(n, 10, "1 s at 100 ms per chunk");
        assert!(src.next_chunk().unwrap().is_none(), "ends cleanly");
    }
}

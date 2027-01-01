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

/// Replays a WAV file forever, in real time, like a receiver: the stand-in for a radio when
/// trying the server out. The file starts on the next slot boundary (every 15 s), so decodes
/// and the waterfall's slot lines line up; until then it gives silence, so audio flows at once.
pub struct LoopedFile {
    samples: Vec<f32>,
    name: String,
    /// Silence still to give before the file starts, in samples.
    lead: usize,
    pos: usize,
    started: std::time::Instant,
    start_time: f64,
    sent: usize,
}

impl LoopedFile {
    /// Open `path` (any rate; converted to 12 kHz mono). `now` is the system time, Unix
    /// seconds, stamped on the first sample.
    pub fn open<P: AsRef<Path>>(path: P, now: f64) -> Result<Self, AudioError> {
        let name = path.as_ref().display().to_string();
        let samples = rustyft8::read_wav(&path).map_err(|e| AudioError::Open(format!("{name}: {e}")))?;
        if samples.is_empty() {
            return Err(AudioError::Open(format!("{name}: no audio")));
        }
        let lead = (((now / 15.0).ceil() * 15.0 - now) * 12_000.0).round() as usize;
        Ok(LoopedFile { samples, name, lead, pos: 0, started: std::time::Instant::now(), start_time: now, sent: 0 })
    }
}

impl AudioSource for LoopedFile {
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError> {
        const CHUNK: usize = 1200; // 100 ms
        let due = std::time::Duration::from_secs_f64((self.sent + CHUNK) as f64 / 12_000.0);
        if let Some(wait) = due.checked_sub(self.started.elapsed()) {
            std::thread::sleep(wait);
        }
        let mut out = Vec::with_capacity(CHUNK);
        let quiet = self.lead.min(CHUNK);
        out.resize(quiet, 0.0);
        self.lead -= quiet;
        while out.len() < CHUNK {
            let take = (CHUNK - out.len()).min(self.samples.len() - self.pos);
            out.extend_from_slice(&self.samples[self.pos..self.pos + take]);
            self.pos = (self.pos + take) % self.samples.len();
        }
        let time = self.start_time + self.sent as f64 / 12_000.0;
        self.sent += CHUNK;
        Ok(Some(AudioChunk { samples: out, time }))
    }

    fn describe(&self) -> String {
        format!("file {} (looped, real time)", self.name)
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

    #[test]
    fn a_looped_file_starts_on_the_slot_boundary_after_silence() {
        let dir = std::env::temp_dir().join(format!("rustyft8-looped-{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("tone.wav");
        rustyft8::audio::wav::write_wav(&path, &vec![1000.0f32; 6000]).unwrap();
        // 0.25 s before a boundary: 3000 samples of silence, then the file, looped.
        let mut src = LoopedFile::open(&path, 1_700_000_085.0 - 0.25).unwrap();
        let c = src.next_chunk().unwrap().unwrap();
        assert_eq!(c.samples.len(), 1200);
        assert!(c.samples.iter().all(|&v| v == 0.0));
        assert!((c.time - (1_700_000_085.0 - 0.25)).abs() < 1e-9);
        let mut all = c.samples;
        for _ in 0..10 {
            all.extend(src.next_chunk().unwrap().unwrap().samples);
        }
        assert_eq!(all.iter().position(|&v| v != 0.0), Some(3000), "the file starts on the boundary");
        assert!(all[3000..].iter().all(|&v| v != 0.0), "and loops without a gap");
        assert!(LoopedFile::open(dir.join("missing.wav"), 0.0).is_err());
        let _ = std::fs::remove_dir_all(dir);
    }
}

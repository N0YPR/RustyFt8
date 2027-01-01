// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Getting audio from the radio into the decoder.
//!
//! Everything the decoders need is mono 12 kHz `f32` scaled like 16-bit samples, timestamped
//! with the system time of the first sample in each chunk. An [`AudioSource`] produces exactly
//! that, whatever it is reading from.
//!
//! The other direction, transmit audio, goes to an [`AudioSink`]: mono 12 kHz at full scale
//! +-1.0, played to a sound card or written to a file.

pub mod file;
#[cfg(any(feature = "kiwisdr", feature = "openwebrx"))]
mod handshake;
#[cfg(feature = "openwebrx")]
pub mod openwebrx;
#[cfg(feature = "kiwisdr")]
pub mod kiwisdr;
pub mod resample;
pub mod sink;
#[cfg(feature = "soundcard")]
pub mod soundcard;

pub use file::{FileSource, LoopedFile};
#[cfg(feature = "openwebrx")]
pub use openwebrx::{OpenWebRxConfig, OpenWebRxSource};
#[cfg(feature = "kiwisdr")]
pub use kiwisdr::{KiwiConfig, KiwiSource};
pub use resample::Resampler;
pub use sink::{AudioSink, WavSink};

/// A chunk of audio ready for the decoder.
#[derive(Clone, Debug, PartialEq)]
pub struct AudioChunk {
    /// Mono 12 kHz samples, scaled like 16-bit integers (full scale +-32768).
    pub samples: Vec<f32>,
    /// System time of `samples[0]`, in seconds since the Unix epoch. This is *uncorrected*
    /// system time; the clock tracker converts it to UTC.
    pub time: f64,
}

/// A source of 12 kHz mono audio: a sound card, a file, or a network stream.
///
/// Implementations block until audio is available, so a caller typically runs one in its own
/// thread and forwards chunks to the decoder.
pub trait AudioSource: Send {
    /// Wait for and return the next chunk, or `None` when the source has ended.
    fn next_chunk(&mut self) -> Result<Option<AudioChunk>, AudioError>;

    /// A human-readable description, for logs and the UI.
    fn describe(&self) -> String;
}

/// What can go wrong while reading audio.
#[derive(Debug)]
pub enum AudioError {
    /// The device or file could not be opened.
    Open(String),
    /// The stream failed after it had started.
    Stream(String),
    /// The source's format cannot be used (e.g. an unsupported sample format).
    Format(String),
}

impl std::fmt::Display for AudioError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            AudioError::Open(m) => write!(f, "cannot open audio source: {m}"),
            AudioError::Stream(m) => write!(f, "audio stream failed: {m}"),
            AudioError::Format(m) => write!(f, "unusable audio format: {m}"),
        }
    }
}

impl std::error::Error for AudioError {}

// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Clock-offset estimation, for operating without a trustworthy system clock.
//!
//! FT8 needs the slot boundaries to be right to within about a second. This module lets the
//! application keep its *own* correction instead of disciplining the OS clock:
//! `corrected_utc = system_time + offset`. By default ([`ClockMode::System`]) the offset is
//! zero and the system clock is trusted. The user can instead pick one of three sources:
//!
//! * **Decodes** ([`ClockMode::Decodes`]): the median DT of the stations decoded in a slot.
//!   Cheap and accurate once decoding works, but only converges from errors of roughly
//!   +-1.5 s, because the decoder has to find the signals first.
//! * **Audio** ([`ClockMode::Audio`]): finds where the Costas sync patterns of *all* signals,
//!   decoded or not, cluster in time, modulo 15 s. Works from any starting error, but cannot
//!   tell an even slot from an odd one (a 15 s ambiguity) and needs 30 s+ of audio.
//! * **GPS** ([`ClockMode::Gps`]): reads `gpsd` (PPS when available) or raw NMEA from a device.
//!   Absolute; accuracy depends on the receiver (see [`gps`]).
//!
//! [`ClockTracker`] holds the offset and the update policy; `StreamDecoder` can drive it
//! automatically.

pub mod audio;
pub mod decodes;
pub mod gps;

use crate::ft8::decode::Decoded;
pub use audio::{estimate_from_audio, AudioClockEstimate};
pub use decodes::{estimate_from_decodes, DecodeClockEstimate};
pub use gps::{GpsConfig, GpsMonitor, GpsOffset, GpsSource};
use std::sync::atomic::{AtomicU64, Ordering};
use std::sync::Arc;
use std::time::{SystemTime, UNIX_EPOCH};

/// FT8 slot length (s).
pub const SLOT: f64 = 15.0;

/// Where clock corrections come from. The default is [`System`](ClockMode::System): trust the
/// operating system clock and never adjust it.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum ClockMode {
    /// Use the system clock as it is (offset 0). Nothing is estimated or adjusted; an offset
    /// can still be set by hand with [`ClockTracker::set_offset`].
    #[default]
    System,
    /// Track the median DT of decoded stations.
    Decodes,
    /// Track the timing of Costas sync patterns found in the raw audio.
    Audio,
    /// Follow a GPS receiver.
    Gps,
}

/// An applied correction, for display and logging.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct ClockAdjustment {
    /// Which source produced the correction.
    pub source: ClockMode,
    /// Offset before the correction (s).
    pub old_offset: f64,
    /// Offset after it (s): add this to the system clock to get UTC.
    pub new_offset: f64,
    /// Rough quality in 0..1 (source dependent).
    pub confidence: f64,
    /// Number of decodes / sync peaks / GPS samples behind the estimate.
    pub evidence: usize,
}

/// Tuning for [`ClockTracker`].
#[derive(Clone, Debug)]
pub struct ClockConfig {
    /// DT a perfectly synchronised station would show here.
    pub expected_dt: f64,
    /// Fraction of a decode-based correction applied per slot (damping).
    pub decode_gain: f64,
    /// Ignore decode-based corrections smaller than this (s).
    pub deadband: f64,
    /// Need this many decodes for a decode-based correction.
    pub min_decodes: usize,
    /// Largest single decode-based step (s).
    pub max_step: f64,
    /// Minimum audio-estimator confidence to act on.
    pub min_audio_confidence: f64,
}

impl Default for ClockConfig {
    fn default() -> Self {
        ClockConfig {
            expected_dt: 0.0,
            decode_gain: 0.7,
            deadband: 0.05,
            min_decodes: 4,
            max_step: 2.0,
            min_audio_confidence: 0.5,
        }
    }
}

/// Holds the clock offset and decides when to change it.
#[derive(Clone, Debug)]
pub struct ClockTracker {
    /// Tuning for the estimators (gain, dead band, thresholds).
    pub cfg: ClockConfig,
    mode: ClockMode,
    offset: f64,
}

impl Default for ClockTracker {
    /// System clock, no correction.
    fn default() -> Self {
        ClockTracker::new(ClockMode::System)
    }
}

impl ClockTracker {
    pub fn new(mode: ClockMode) -> Self {
        ClockTracker { cfg: ClockConfig::default(), mode, offset: 0.0 }
    }
    pub fn mode(&self) -> ClockMode {
        self.mode
    }
    /// Change the source. Selecting [`ClockMode::System`] drops any correction (offset 0);
    /// switching between the other modes keeps the current offset as the starting point.
    pub fn set_mode(&mut self, mode: ClockMode) {
        self.mode = mode;
        if mode == ClockMode::System {
            self.offset = 0.0;
        }
    }
    /// Seconds to add to the system clock to get UTC.
    pub fn offset(&self) -> f64 {
        self.offset
    }
    /// Set the offset by hand (seconds to add to the system clock).
    pub fn set_offset(&mut self, offset: f64) {
        self.offset = offset;
    }
    /// Corrected UTC for a system time (Unix seconds).
    pub fn system_to_utc(&self, system: f64) -> f64 {
        system + self.offset
    }
    /// System time at which corrected UTC `utc` occurs (e.g. when to start a transmission).
    pub fn utc_to_system(&self, utc: f64) -> f64 {
        utc - self.offset
    }
    /// Corrected UTC now.
    pub fn utc_now(&self) -> f64 {
        system_now() + self.offset
    }

    fn apply(&mut self, source: ClockMode, new: f64, confidence: f64, evidence: usize) -> ClockAdjustment {
        let adj = ClockAdjustment { source, old_offset: self.offset, new_offset: new, confidence, evidence };
        self.offset = new;
        adj
    }

    /// Decode-based update from one slot's decodes (only in [`ClockMode::Decodes`]).
    pub fn observe_decodes(&mut self, decodes: &[Decoded]) -> Option<ClockAdjustment> {
        if self.mode != ClockMode::Decodes {
            return None;
        }
        let est = estimate_from_decodes(decodes, self.cfg.expected_dt)?;
        if est.n < self.cfg.min_decodes || est.spread > 0.5 || est.delta.abs() < self.cfg.deadband {
            return None;
        }
        let step = (est.delta * self.cfg.decode_gain).clamp(-self.cfg.max_step, self.cfg.max_step);
        let conf = (est.n as f64 / 10.0).min(1.0) * (1.0 - est.spread / 0.5).max(0.0);
        Some(self.apply(ClockMode::Decodes, self.offset + step, conf, est.n))
    }

    /// Audio-based update (only in [`ClockMode::Audio`]). `audio` is contiguous 12 kHz audio
    /// and `system_time_of_first_sample` its *uncorrected* start time (Unix seconds).
    pub fn observe_audio(&mut self, audio: &[f32], system_time_of_first_sample: f64) -> Option<ClockAdjustment> {
        if self.mode != ClockMode::Audio {
            return None;
        }
        let t_start = system_time_of_first_sample + self.offset;
        let est = estimate_from_audio(audio, t_start, self.cfg.expected_dt)?;
        if est.confidence < self.cfg.min_audio_confidence || est.delta.abs() < self.cfg.deadband {
            return None;
        }
        Some(self.apply(ClockMode::Audio, self.offset + est.delta, est.confidence, est.signals))
    }

    /// GPS update (only in [`ClockMode::Gps`]); `g.offset` is already relative to the system clock.
    pub fn observe_gps(&mut self, g: &GpsOffset) -> Option<ClockAdjustment> {
        if self.mode != ClockMode::Gps || (g.offset - self.offset).abs() < 0.02 {
            return None;
        }
        let conf = if g.precise { 1.0 } else { (1.0 - g.spread / 0.5).clamp(0.0, 1.0) };
        Some(self.apply(ClockMode::Gps, g.offset, conf, g.n))
    }
}

/// System clock as Unix seconds.
pub fn system_now() -> f64 {
    SystemTime::now().duration_since(UNIX_EPOCH).map(|d| d.as_secs_f64()).unwrap_or(0.0)
}

/// The clock correction shared between threads: the decoder's [`ClockTracker`] publishes its
/// offset here, and whatever else keeps time — the transmitter, the QSO engine, the waterfall
/// — reads the same corrected UTC from it, so we transmit in the slots we decode in.
/// Clones share one offset.
///
/// ```
/// use rustyft8::clock::SharedOffset;
/// let offset = SharedOffset::default();
/// let now = offset.clock(); // hand this to anything that takes `Fn() -> f64`
/// offset.set(2.5);          // the system clock is 2.5 s slow
/// assert!((now() - rustyft8::clock::system_now() - 2.5).abs() < 0.1);
/// ```
#[derive(Clone, Debug, Default)]
pub struct SharedOffset(Arc<AtomicU64>);

impl SharedOffset {
    /// Seconds to add to the system clock to get UTC.
    pub fn get(&self) -> f64 {
        f64::from_bits(self.0.load(Ordering::Relaxed))
    }
    /// Change the offset (seconds to add to the system clock).
    pub fn set(&self, offset: f64) {
        self.0.store(offset.to_bits(), Ordering::Relaxed);
    }
    /// Corrected UTC for a system time (Unix seconds).
    pub fn system_to_utc(&self, system: f64) -> f64 {
        system + self.get()
    }
    /// Corrected UTC now (Unix seconds).
    pub fn utc_now(&self) -> f64 {
        system_now() + self.get()
    }
    /// A clock reading corrected UTC, following later changes to the offset.
    pub fn clock(&self) -> impl Fn() -> f64 + Send + Sync + Clone + 'static {
        let s = self.clone();
        move || s.utc_now()
    }
}

/// Wrap `x` into (-SLOT/2, SLOT/2].
pub fn wrap_slot(x: f64) -> f64 {
    let mut r = x.rem_euclid(SLOT);
    if r > SLOT / 2.0 {
        r -= SLOT;
    }
    r
}

#[cfg(test)]
mod tests;

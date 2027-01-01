// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Controlling the radio: PTT, dial frequency and mode.
//!
//! * [`Rigctld`] talks to Hamlib's `rigctld`, which one person may already run for their
//!   radio (and share with a logger or other programs). Through it, anything Hamlib supports.
//! * [`RigControl`] is what the station uses: the radio's dial frequency, its antenna tuner,
//!   and whether it is transmitting. [`Rigctld`] provides it.
//!
//! An Icom radio on the network is controlled directly by CI-V instead, with no Hamlib:
//! see `icom::IcomRig`, which provides [`RigControl`] too.

pub mod rigctld;

pub use rigctld::{PttMode, RigError, Rigctld};

/// A meter a radio can report.
#[derive(Clone, Copy, Debug, PartialEq, Eq, Hash)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
#[cfg_attr(feature = "web", serde(rename_all = "lowercase"))]
pub enum MeterKind {
    /// Signal strength (receiving).
    S,
    /// Output power.
    Power,
    /// Standing-wave ratio.
    Swr,
    /// Automatic level control: rises once the audio drives the radio past its set power.
    Alc,
    /// Speech compression.
    Comp,
    /// Supply voltage.
    Voltage,
    /// Drain current.
    Current,
}

/// One meter reading.
#[derive(Clone, Copy, Debug, PartialEq)]
#[cfg_attr(feature = "web", derive(serde::Serialize))]
pub struct MeterReading {
    pub kind: MeterKind,
    /// Where the needle is, 0..=1 of full scale.
    pub level: f32,
    /// In the meter's own unit, where the radio's scale is known: S as dB relative to S9,
    /// power as % of the set power, SWR as a ratio, ALC as % of its zone, COMP in dB. `None`
    /// for a meter shown only as a bar.
    pub value: Option<f32>,
}

/// The rig control the station uses, beyond PTT.
pub trait RigControl: Send {
    /// The dial frequency, Hz.
    fn dial(&mut self) -> Result<f64, RigError>;
    /// Tune the dial, Hz.
    fn set_dial(&mut self, hz: f64) -> Result<(), RigError>;
    /// Start the radio's own antenna-tuner cycle (built in, or an external tuner it controls).
    /// The radio keys itself and stops when done.
    fn start_atu_tune(&mut self) -> Result<(), RigError>;
    /// Whether the radio reports it is transmitting.
    fn transmitting(&mut self) -> Result<bool, RigError>;
    /// The meters this rig can read. None by default: only radios controlled directly that
    /// report them (an Icom by CI-V) have any.
    fn meter_kinds(&self) -> Vec<MeterKind> {
        Vec::new()
    }
    /// Read every meter in [`meter_kinds`](Self::meter_kinds) now.
    fn meters(&mut self) -> Result<Vec<MeterReading>, RigError> {
        Ok(Vec::new())
    }
}

impl RigControl for Rigctld {
    fn dial(&mut self) -> Result<f64, RigError> {
        self.freq()
    }
    fn set_dial(&mut self, hz: f64) -> Result<(), RigError> {
        self.set_freq(hz)
    }
    fn start_atu_tune(&mut self) -> Result<(), RigError> {
        self.vfo_op("TUNE")
    }
    fn transmitting(&mut self) -> Result<bool, RigError> {
        self.ptt()
    }
}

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

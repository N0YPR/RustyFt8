// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Controlling the radio: PTT, dial frequency and mode.
//!
//! * [`Rigctld`] talks to Hamlib's `rigctld`, which one person may already run for their
//!   radio (and share with a logger or other programs). Through it, anything Hamlib supports.
//! * [`Dial`] is the part of rig control the station uses to show and change the radio's
//!   frequency; [`Rigctld`] provides it.
//!
//! Direct Icom CI-V (no Hamlib needed on the Pi) is planned alongside.

pub mod rigctld;

pub use rigctld::{PttMode, RigError, Rigctld};

/// The radio's dial (VFO) frequency, read and set through rig control.
pub trait Dial: Send {
    /// The dial frequency, Hz.
    fn dial(&mut self) -> Result<f64, RigError>;
    /// Tune the dial, Hz.
    fn set_dial(&mut self, hz: f64) -> Result<(), RigError>;
}

impl Dial for Rigctld {
    fn dial(&mut self) -> Result<f64, RigError> {
        self.freq()
    }
    fn set_dial(&mut self, hz: f64) -> Result<(), RigError> {
        self.set_freq(hz)
    }
}

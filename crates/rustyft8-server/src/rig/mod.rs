// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Controlling the radio: PTT, dial frequency and mode.
//!
//! * [`Rigctld`] talks to Hamlib's `rigctld`, which one person may already run for their
//!   radio (and share with a logger or other programs). Through it, anything Hamlib supports.
//!
//! Direct Icom CI-V (no Hamlib needed on the Pi) is planned alongside.

pub mod rigctld;

pub use rigctld::{PttMode, RigError, Rigctld};

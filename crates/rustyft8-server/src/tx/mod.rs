// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Transmitting: turning "send this message in that slot" into keyed RF at the right moment.
//!
//! * [`waveform`] encodes a message to FT8 audio, refusing one that would not go out as written.
//! * [`Ptt`] keys the transmitter (VOX needs nothing; CAT and serial lines come later).
//! * [`TxScheduler`] decides when: it asks a [`TxSource`] (in time, the
//!   [`QsoEngine`](crate::qso::QsoEngine)) what to send shortly before each slot, keys PTT,
//!   starts the audio 0.5 s into the slot as WSJT-X does, and unkeys when it ends.
//! * [`TxRunner`] drives a scheduler from a real clock on its own thread.
//!
//! The scheduler is a plain state machine advanced by [`TxScheduler::tick`] with the current
//! time, so the whole transmit path is tested with simulated time and no radio.
//!
//! # Safety
//!
//! Nothing transmits unless a source asks for it. [`TxScheduler::halt`] stops the audio and
//! unkeys at once, and dropping a scheduler (or a [`TxRunner`]'s handle) does the same, so an
//! error or a shutdown cannot leave the transmitter keyed.

mod ptt;
mod runner;
mod scheduler;
pub mod waveform;

pub use ptt::{Ptt, PttError, Vox};
pub use runner::{system_time, TxCommand, TxRunner};
pub use scheduler::{TxConfig, TxEvent, TxRequest, TxScheduler, TxSource};
pub use waveform::{ft8_waveform, TxError};

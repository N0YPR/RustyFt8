// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The RustyFT8 back end: everything a user interface needs that is not the protocol itself.
//!
//! The [`rustyft8`] crate decodes and encodes; this crate decides what to *do* about it and,
//! in time, how to talk to a UI. It is deliberately kept out of the protocol library so that
//! the WSJT-X-verified code stays free of application concerns, async runtimes and wire
//! formats.
//!
//! * [`audio`] - audio from the radio (sound card, file, network receivers) and back to it.
//! * [`qso`] - QSO automation: turns decodes into the next message to transmit.
//! * [`waterfall`] - spectrum rows for a waterfall display.
//! * `web` - the HTTP/websocket interface a browser UI talks to (feature `web`, experimental).
//! * [`tx`] - transmitting: encoding, PTT and slot timing.
//! * [`drive`] - the transmit level per band, and finding it from the radio's meters.
//! * [`rig`] - radio control: PTT, frequency and mode via Hamlib's `rigctld`.
//! * `icom` - Icom radios over the network: audio both ways and CI-V, nothing in between
//!   (feature `icom`).
//! * [`enrich`] - who sent each decode, where they are, how far: grid, distance, country, state.
//! * `pskreporter` - who heard us, and uploading what we hear (feature `pskreporter`).
//! * [`station`] - what the operator controls: Enable TX, raw transmissions and the QSO engine.
//!
//! Unlike the decoder, nothing here is verified against WSJT-X: its sequencing lives in GUI
//! code that cannot be run headlessly. This crate is covered by scenario tests instead.

pub mod audio;
pub mod qso;
pub mod waterfall;
#[cfg(feature = "web")]
pub mod web;
#[cfg(feature = "web")]
pub mod settings;
#[cfg(feature = "web")]
pub mod run;
#[cfg(feature = "web")]
pub mod auth;
pub mod tx;
pub mod drive;
pub mod rig;
#[cfg(feature = "icom")]
pub mod icom;
pub mod station;
pub mod enrich;
#[cfg(feature = "pskreporter")]
pub mod pskreporter;

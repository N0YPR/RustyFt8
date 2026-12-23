// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The RustyFT8 back end: everything a user interface needs that is not the protocol itself.
//!
//! The [`rustyft8`] crate decodes and encodes; this crate decides what to *do* about it and,
//! in time, how to talk to a UI. It is deliberately kept out of the protocol library so that
//! the WSJT-X-verified code stays free of application concerns, async runtimes and wire
//! formats.
//!
//! * [`audio`] - getting audio from a radio (sound card, file, later a network stream).
//! * [`qso`] - QSO automation: turns decodes into the next message to transmit.
//! * [`waterfall`] - spectrum rows for a waterfall display.
//! * `web` - the HTTP/websocket interface a browser UI talks to (feature `web`, experimental).
//!
//! Unlike the decoder, nothing here is verified against WSJT-X: its sequencing lives in GUI
//! code that cannot be run headlessly. This crate is covered by scenario tests instead.

pub mod audio;
pub mod qso;
pub mod waterfall;
#[cfg(feature = "web")]
pub mod web;

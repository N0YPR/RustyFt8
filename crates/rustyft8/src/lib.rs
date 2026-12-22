// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! RustyFT8: an FT8 encoder and decoder that matches WSJT-X 3.0.2.
//!
//! # Layout
//!
//! * [`message`] and [`fec`] - the 77-bit messages and the LDPC(174,91) code, shared by
//!   both modes.
//! * [`ft8`] / [`ft4`] - the modes themselves: modulation, DSP and decoding. These layers are
//!   verified byte-for-byte against WSJT-X and should stay that way.
//! * [`stream`] - slot timing: feed it audio chunks, get decodes per 15 s slot.
//! * [`clock`] - keeping UTC without a trustworthy system clock (decodes, audio or GPS).
//! * [`audio`] - WAV I/O and synthesis of test signals.
//!
//! # Getting started
//!
//! ```no_run
//! use rustyft8::{Decoder, Params};
//! # let audio: Vec<f32> = vec![];
//! for d in Decoder::new().decode(&audio, &Params::default()) {
//!     println!("{:>4} {:>5.1} {:>5.0}  {}", d.snr, d.dt, d.freq, d.message);
//! }
//! ```
//!
//! The decoder is a close port of the WSJT-X reference algorithms. Index-based loops are kept
//! deliberately so each routine can be audited line by line against the Fortran source.
#![allow(clippy::needless_range_loop, clippy::manual_range_contains, clippy::too_many_arguments)]

pub mod audio;
pub mod clock;
pub mod dsp_util;
pub mod fec;
pub mod ft4;
pub mod ft8;
pub mod message;
pub mod stream;

/// The types most callers need, re-exported so they need not know the module layout.
pub use audio::{read_wav, simulate, write_wav, SimSignal};
pub use clock::{ClockMode, ClockTracker};
pub use ft8::decode::{Decoded, Decoder, Params};
pub use message::{pack77, unpack77, Context};
pub use ft8::modulate::{frame_with_signal, gen_wave, tones_from_bits};
pub use stream::{SlotEvent, Stage, StreamDecoder};

// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The FT8 mode: modulation, DSP and the decoder.
//!
//! The message layer ([`crate::message`]) and the FEC ([`crate::fec`]) are shared with FT4.
//!
//! Changes here must keep the reference fixtures passing (`tests/ft8code_vectors.rs`,
//! `tests/decode_vs_wsjtx.rs`, `tests/real_audio.rs`). The layers above - [`crate::qso`],
//! [`crate::clock`], [`crate::stream`] - are application logic with their own standards.
//!
//! * [`modulate`] - tones and the GFSK waveform
//! * [`dsp`] - candidate search, downsampling, fine sync
//! * [`decode`] - the decoder itself
//! * [`ap`] - the a7 and a8 a-priori decoders

pub mod ap;
pub mod decode;
pub mod dsp;
pub mod modulate;

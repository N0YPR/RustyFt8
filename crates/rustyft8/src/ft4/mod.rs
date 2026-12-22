// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The FT4 mode: 4-GFSK, 7.5 s slots.
//!
//! FT4 carries exactly the same 77-bit messages as FT8 ([`crate::message`]) in the same
//! LDPC(174,91) codeword ([`crate::fec`]); only the modulation and the DSP front end differ.
//! WSJT-X: `lib/ft4/`.

pub mod decode;
pub mod dsp;
pub mod modulate;

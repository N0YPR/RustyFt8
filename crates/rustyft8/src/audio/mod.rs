// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Getting audio in and out: file I/O and synthesis of test signals.

pub mod sim;
pub mod wav;

pub use sim::{simulate, Rng, SimSignal};
pub use wav::{read_wav, resample, write_wav};

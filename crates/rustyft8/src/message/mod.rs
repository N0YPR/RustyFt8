// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! FT8 77-bit message packing and unpacking.
//!
//! A faithful port of the message handling in WSJT-X `packjt77.f90` (v3.0.2),
//! including callsign hash tables (10/12/22 bit) used for `<...>` callsigns.
//!
//! * [`pack77`] / [`unpack77`] - text <-> 77 bits
//! * [`Context`] - hash tables and own-call state shared across messages
//! * [`check_callsign`], [`pack_callsign`], [`unpack_callsign`] - callsign handling

mod callsign;
mod context;
mod grid;
mod pack;
mod tables;
mod text;
mod unpack;

pub use callsign::{check_callsign, is_std_call, pack_callsign, unpack_callsign};
pub use context::Context;
pub use pack::{pack77, Packed};
pub use text::split_message;
pub use unpack::unpack77;

mod hash;
pub use hash::callsign_hash;
use callsign::*;
use grid::*;
use tables::*;
use text::*;

pub type Bits77 = [u8; 77];

pub(super) const NTOKENS: u32 = 2_063_592;
pub(super) const MAX22: u32 = 4_194_304;
pub(super) const MAXGRID4: u32 = 32400;
pub(super) const MAXHASH: usize = 1000;

pub(super) fn put(bits: &mut Bits77, pos: &mut usize, width: usize, val: u64) {
    for i in 0..width {
        bits[*pos + i] = ((val >> (width - 1 - i)) & 1) as u8;
    }
    *pos += width;
}

pub(super) fn get(bits: &Bits77, pos: &mut usize, width: usize) -> u64 {
    let mut v = 0u64;
    for i in 0..width {
        v = (v << 1) | bits[*pos + i] as u64;
    }
    *pos += width;
    v
}

pub(super) fn ch(s: &str, i: usize) -> char {
    s.as_bytes().get(i).map(|&b| b as char).unwrap_or(' ')
}

pub(super) fn is_digit(c: char) -> bool {
    c.is_ascii_digit()
}
pub(super) fn is_letter(c: char) -> bool {
    c.is_ascii_uppercase()
}

/// 1-based Fortran `index(s, sub)`; 0 if not found.
pub(super) fn findex(s: &str, sub: &str) -> usize {
    s.find(sub).map(|p| p + 1).unwrap_or(0)
}

pub(super) fn read_int(s: &str) -> Option<i32> {
    let t = s.trim();
    let t = t.strip_prefix('+').unwrap_or(t);
    t.parse::<i32>().ok()
}

#[cfg(test)]
mod tests;

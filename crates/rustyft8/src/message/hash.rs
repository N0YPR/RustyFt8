// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! The WSJT-X callsign hash, used for the `<...>` compound-callsign forms.

/// WSJT-X callsign hash: the top `m` bits of `47055833459 * n` (mod 2^64), where `n` is the
/// first 11 characters of the callsign read as a base-38 number.
pub fn callsign_hash(call: &str, m: u32) -> u32 {
    const C: &[u8; 38] = b" 0123456789ABCDEFGHIJKLMNOPQRSTUVWXYZ/";
    let mut n8: i64 = 0;
    let bytes = call.as_bytes();
    for i in 0..11 {
        let ch = bytes.get(i).copied().unwrap_or(b' ');
        let j = C.iter().position(|&c| c == ch).map(|p| p as i64).unwrap_or(-1);
        n8 = n8.wrapping_mul(38).wrapping_add(j);
    }
    let prod = (n8 as u64).wrapping_mul(47_055_833_459u64);
    (prod >> (64 - m)) as u32
}

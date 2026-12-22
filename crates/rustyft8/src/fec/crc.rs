// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! 14-bit CRC used by FT8 (polynomial 0x2757, no reflection, zero init).

/// Full 15-bit polynomial x^14 + x^13 + x^10 + x^9 + x^8 + x^6 + x^4 + x^2 + x + 1 (0x6757).
const POLY: u16 = 0x6757;

/// CRC-14 of a 77-bit message, matching WSJT-X (`crc14` over the 77 message bits
/// padded with 19 zero bits, i.e. the message followed by 5 pad bits and 14 CRC bits).
pub fn crc14_77(msg: &[u8; 77]) -> u16 {
    let mut bits = [0u8; 96];
    bits[..77].copy_from_slice(msg);
    crc14_bits(&bits)
}

/// Polynomial remainder of an arbitrary bit string (MSB first) modulo the CRC polynomial.
/// For a 96-bit string `msg77 | 00000 | crc14` the result is zero iff the CRC is valid.
pub fn crc14_bits(bits: &[u8]) -> u16 {
    assert!(bits.len() >= 15);
    let mut r: u16 = 0; // 14-bit register
    for &b in bits {
        let top = (r >> 13) & 1;
        r = ((r << 1) | (b as u16 & 1)) & 0x3fff;
        if top == 1 {
            r ^= POLY & 0x3fff;
        }
    }
    r
}

/// Check the CRC of a received 91-bit word (77 message bits + 14 CRC bits).
pub fn check91(word: &[u8]) -> bool {
    debug_assert!(word.len() >= 91);
    let mut bits = [0u8; 96];
    bits[..77].copy_from_slice(&word[..77]);
    bits[82..96].copy_from_slice(&word[77..91]);
    crc14_bits(&bits) == 0
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn roundtrip() {
        let mut m = [0u8; 77];
        for (i, b) in m.iter_mut().enumerate() {
            *b = ((i * 7 + 3) % 5 < 2) as u8;
        }
        let crc = crc14_77(&m);
        let mut w = [0u8; 91];
        w[..77].copy_from_slice(&m);
        for i in 0..14 {
            w[77 + i] = ((crc >> (13 - i)) & 1) as u8;
        }
        assert!(check91(&w));
        w[10] ^= 1;
        assert!(!check91(&w));
    }
}

// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Forward error correction shared by FT8 and FT4: both carry 77 message bits plus a 14-bit
//! CRC in the same LDPC(174,91) codeword.

pub mod crc;
pub mod ldpc;
pub mod tables;

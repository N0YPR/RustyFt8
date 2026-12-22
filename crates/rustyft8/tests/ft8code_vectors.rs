// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Compares the encoder against vectors produced by the reference WSJT-X `ft8code`
//! (regenerate with `tools/gen_vectors.py`).

use rustyft8::fec::ldpc::encode_with_crc;
use rustyft8::message::{pack77, unpack77, Context};
use rustyft8::ft8::modulate::tones_from_bits;

fn bits_str(b: &[u8]) -> String {
    b.iter().map(|&x| (b'0' + x) as char).collect()
}

#[test]
fn matches_wsjtx_ft8code() {
    let data = include_str!("data/ft8code_vectors.tsv");
    let mut failures = Vec::new();
    let mut n = 0;
    for line in data.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(f.len(), 8, "bad line {line}");
        let (msg, sent, i3, n3, bits, crc, par, tones) =
            (f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7]);
        n += 1;
        let mut ctx = Context::new();
        let p = pack77(msg, &mut ctx);
        let mut errs = Vec::new();
        if bits_str(&p.bits) != bits {
            errs.push(format!("bits\n  got  {}\n  want {}", bits_str(&p.bits), bits));
        }
        let want_n3: i32 = n3.parse().unwrap();
        let got_n3 = if p.i3 == 0 { p.n3 as i32 } else { -1 };
        if p.i3.to_string() != i3 || got_n3 != want_n3 {
            errs.push(format!("type got {}.{} want {}.{}", p.i3, got_n3, i3, n3));
        }
        let mut u = unpack77(&p.bits, false, &mut ctx).unwrap_or_else(|| "*** bad message ***".into());
        u.truncate(37); // ft8code prints the sent message in a 37-character field
        if u != sent && !(sent.starts_with("***") && u.starts_with("***")) {
            errs.push(format!("msgsent got {u:?} want {sent:?}"));
        }
        if !sent.starts_with("***") {
            let cw = encode_with_crc(&p.bits);
            if bits_str(&cw[77..91]) != crc {
                errs.push("crc".into());
            }
            if bits_str(&cw[91..]) != par {
                errs.push("parity".into());
            }
            let t: String = tones_from_bits(&p.bits).iter().map(|&x| (b'0' + x) as char).collect();
            if t != tones {
                errs.push(format!("tones\n  got  {t}\n  want {tones}"));
            }
        }
        if !errs.is_empty() {
            failures.push(format!("{msg:?}: {}", errs.join("; ")));
        }
    }
    assert!(n > 800, "expected many vectors, got {n}");
    if !failures.is_empty() {
        let shown: Vec<_> = failures.iter().take(25).cloned().collect();
        panic!("{} of {} vectors differ from WSJT-X:\n{}", failures.len(), n, shown.join("\n"));
    }
}

/// Unpacking of arbitrary 77-bit words must agree with WSJT-X's `unpack77`, including which
/// words are rejected. Words are processed in order so hash-table state evolves identically.
#[test]
fn unpack_matches_wsjtx() {
    let data = include_str!("data/unpack_vectors.tsv");
    let mut ctx = Context::new();
    let mut failures = Vec::new();
    let mut n = 0;
    for line in data.lines() {
        let (bits_s, want) = line.split_once('\t').unwrap();
        let mut bits = [0u8; 77];
        for (i, c) in bits_s.chars().enumerate() {
            bits[i] = (c == '1') as u8;
        }
        let got = unpack77(&bits, true, &mut ctx).unwrap_or_else(|| "FAIL".into());
        n += 1;
        if got != want {
            failures.push(format!("{bits_s}: got {got:?} want {want:?}"));
        }
    }
    if !failures.is_empty() {
        let shown: Vec<_> = failures.iter().take(25).cloned().collect();
        panic!("{} of {} words differ from WSJT-X:\n{}", failures.len(), n, shown.join("\n"));
    }
}

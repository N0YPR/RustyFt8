// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Compares the FT4 encoder against vectors produced by the reference WSJT-X `ft4code`
//! (regenerate with `tools/gen_ft4_vectors.py`).

use rustyft8::fec::ldpc::encode_with_crc;
use rustyft8::ft4::modulate::{scramble, tones_from_bits, transmitted_tones};
use rustyft8::message::{pack77, unpack77, Context};

fn bits_str(b: &[u8]) -> String {
    b.iter().map(|&x| (b'0' + x) as char).collect()
}

#[test]
fn matches_wsjtx_ft4code() {
    let data = include_str!("data/ft4code_vectors.tsv");
    let mut failures = Vec::new();
    let mut n = 0;
    for line in data.lines() {
        let f: Vec<&str> = line.split('\t').collect();
        assert_eq!(f.len(), 9, "bad line {line}");
        let (msg, sent, i3, n3, pre, post, crc, par, tones) =
            (f[0], f[1], f[2], f[3], f[4], f[5], f[6], f[7], f[8]);
        n += 1;
        let mut ctx = Context::new();
        let p = pack77(msg, &mut ctx);
        let mut errs = Vec::new();
        if bits_str(&p.bits) != pre {
            errs.push(format!("bits\n  got  {}\n  want {}", bits_str(&p.bits), pre));
        }
        let want_n3: i32 = n3.parse().unwrap();
        let got_n3 = if p.i3 == 0 { p.n3 as i32 } else { -1 };
        if p.i3.to_string() != i3 || got_n3 != want_n3 {
            errs.push(format!("type got {}.{} want {}.{}", p.i3, got_n3, i3, n3));
        }
        let mut u = unpack77(&p.bits, false, &mut ctx).unwrap_or_else(|| "*** bad message ***".into());
        u.truncate(37);
        if u != sent && !(sent.starts_with("***") && u.starts_with("***")) {
            errs.push(format!("msgsent got {u:?} want {sent:?}"));
        }
        if !sent.starts_with("***") {
            let scrambled = scramble(&p.bits);
            if bits_str(&scrambled) != post {
                errs.push("scramble".into());
            }
            let cw = encode_with_crc(&scrambled);
            if bits_str(&cw[77..91]) != crc {
                errs.push("crc".into());
            }
            if bits_str(&cw[91..]) != par {
                errs.push("parity".into());
            }
            let t: String = transmitted_tones(&tones_from_bits(&p.bits))
                .iter()
                .map(|&x| (b'0' + x) as char)
                .collect();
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
        let shown: Vec<_> = failures.iter().take(10).cloned().collect();
        panic!("{} of {} vectors differ from WSJT-X:\n{}", failures.len(), n, shown.join("\n"));
    }
}

/// The transmitted waveform must match WSJT-X `gen_ft4wave` sample for sample (within the
/// rounding of its single-precision phase accumulator). Fixtures from `tools/ref/wavegen4.f90`.
#[test]
fn waveform_matches_wsjtx() {
    use rustyft8::ft4::modulate::gen_wave;
    let dir = concat!(env!("CARGO_MANIFEST_DIR"), "/tests/data/ft4_wave");
    for i in 0..3 {
        let meta = std::fs::read_to_string(format!("{dir}/{i}.txt")).unwrap();
        let mut it = meta.lines();
        let (msg, f0) = (it.next().unwrap(), it.next().unwrap().parse::<f64>().unwrap());
        let raw = std::fs::read(format!("{dir}/{i}.raw")).unwrap();
        let want: Vec<f32> = raw
            .chunks_exact(4)
            .map(|c| f32::from_le_bytes([c[0], c[1], c[2], c[3]]))
            .collect();

        let mut ctx = Context::new();
        let p = pack77(msg, &mut ctx);
        let got = gen_wave(&tones_from_bits(&p.bits), f0);

        assert_eq!(got.len(), want.len(), "{msg}");
        let worst = got.iter().zip(&want).map(|(a, b)| (a - b).abs()).fold(0f32, f32::max);
        assert!(worst < 0.01, "{msg} at {f0} Hz: worst sample error {worst}");
    }
}

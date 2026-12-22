// SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
// SPDX-License-Identifier: GPL-3.0-or-later
//! Round-trip tests for message packing: quick, readable checks that `pack77` and `unpack77`
//! are inverses for every message type.
//!
//! These prove *self-consistency*, not agreement with WSJT-X. The byte-level proofs against the
//! real WSJT-X binaries live in `tests/` and run with `cargo test`:
//!
//! * `tests/ft8code_vectors.rs::matches_wsjtx_ft8code` - 869 messages (every list shipped in
//!   WSJT-X's `lib/77bit`, its own `ft8_testmsg` list, and seeded random messages of every type)
//!   must match the reference `ft8code` on packed bits, i3/n3 type, re-decoded text, the 14-bit
//!   CRC, all 83 parity bits and all 79 channel tones.
//! * `tests/ft8code_vectors.rs::unpack_matches_wsjtx` - 12,400 arbitrary 77-bit words must
//!   unpack to the same text, or be rejected, exactly as WSJT-X does.
//! * `tests/decode_vs_wsjtx.rs` and `tests/real_audio.rs` - the decoder against WSJT-X on
//!   simulated and real off-air audio.
//!
//! Fixtures are recorded by `tools/gen_vectors.py` / `tools/gen_real_fixture.py` from binaries
//! built out of the WSJT-X source in `reference/` (see `build/ref/build_ref.sh`).

use super::*;


    fn roundtrip(msg: &str) -> String {
        let mut ctx = Context::new();
        let p = pack77(msg, &mut ctx);
        unpack77(&p.bits, false, &mut ctx).unwrap_or_else(|| "<fail>".into())
    }

    #[test]
    fn standard_messages() {
        for m in [
            "CQ K1ABC FN42",
            "K1ABC W9XYZ EN37",
            "W9XYZ K1ABC -11",
            "K1ABC W9XYZ R-09",
            "W9XYZ K1ABC RRR",
            "K1ABC W9XYZ 73",
            "K1ABC W9XYZ RR73",
            "CQ FD K1ABC FN42",
            "CQ TEST K1ABC/R FN42",
            "K1ABC/R W9XYZ EN37",
            "W9XYZ K1ABC/R R FN42",
            "CQ W9XYZ EN37",
            "CQ DX K1ABC FN42",
            "CQ 123 K1ABC FN42",
            "TNX BOB 73 GL",
            "K1ABC RR73; W9XYZ <KH1/KH7Z> -08",
            "K1ABC W9XYZ 6A WI",
            "W9XYZ K1ABC R 17B EMA",
            "123456789ABCDEF012",
            "CQ G4ABC/P IO91",
            "G4ABC/P PA9XYZ JO22",
            "PA9XYZ G4ABC/P RR73",
            "K1ABC W9XYZ 579 WI",
            "W9XYZ K1ABC R 589 MA",
            "TU; KA0DEF K1ABC R 569 MA",
            "KA1ABC G3AAA 529 0013",
            "TU; G3AAA K1ABC R 559 MA",
            "CQ KH1/KH7Z",
            "CQ PJ4/K1ABC",
            "CQ YW18FIFA",
        ] {
            assert_eq!(roundtrip(m), m, "roundtrip of {m}");
        }
    }

    #[test]
    fn hashed_messages() {
        let mut ctx = Context::new();
        // Pack with the hashed calls known: they are saved as a side effect of packing.
        for m in [
            "W9XYZ <PJ4/K1ABC> -11",
            "<PJ4/K1ABC> W9XYZ R-09",
            "<YW18FIFA> KA1ABC R-17",
            "PJ4/K1ABC <W9XYZ>",
            "<W9XYZ> PJ4/K1ABC RRR",
            "YW18FIFA <W9XYZ> RRR",
            "<KA1ABC> YW18FIFA RR73",
            "<PA9XYZ> <G4ABC/P> 570123 IO91NP",
            "<G4ABC/P> <PA9XYZ> R 580071 JO22DB",
        ] {
            let p = pack77(m, &mut ctx);
            let u = unpack77(&p.bits, false, &mut ctx).unwrap_or_default();
            assert_eq!(u, m);
        }
    }

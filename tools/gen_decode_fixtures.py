#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Record the reference WSJT-X decoder's output for a set of simulated scenarios into
crates/rustyft8/tests/data/decode_cases.tsv, to be replayed by tests/decode_vs_wsjtx.rs.

Needs build/ref/ft8ref2 (see build/ref/build_ref.sh) and target/release/rustyft8.
Each CASE has one or more slots (consecutive same-parity 15 s recordings, decoded by one
decoder instance so hash tables / a7 state carry over).
"""
import random, re, subprocess, pathlib, tempfile

root = pathlib.Path(__file__).resolve().parent.parent
rust = root/"target/release/rustyft8"; ref = root/"build/ref/ft8ref2"
out = root/"crates/rustyft8/tests/data/decode_cases.tsv"
rnd = random.Random(2024)

pool = []
for line in (root/"crates/rustyft8/tests/data/ft8code_vectors.tsv").read_text().splitlines():
    f = line.split("\t")
    if f[0] == f[1] and not f[1].startswith("***") and len(f[0]) > 3 and f[3] != "2" and "<" not in f[0] \
       and "/R" not in f[0] and not f[0].startswith("TU;"):
        pool.append(f[0])

def spread(n, lo=300, hi=3200, gap=15):
    fs = []
    while len(fs) < n:
        f = round(rnd.uniform(lo, hi), 1)
        if all(abs(f - g) > gap for g in fs): fs.append(f)
    return fs

def random_slot(n, snr_lo, snr_hi, msgs=None):
    return [((msgs[i] if msgs else rnd.choice(pool)), f, round(rnd.uniform(-0.5, 1.2), 2), round(rnd.uniform(snr_lo, snr_hi), 1))
            for i, f in enumerate(spread(n))]

L = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"; D = "0123456789"
def call(): return rnd.choice("KWNA") + rnd.choice(D) + "".join(rnd.choice(L) for _ in range(rnd.randint(2, 3)))
def grid(): return rnd.choice(L[:18]) + rnd.choice(L[:18]) + rnd.choice(D) + rnd.choice(D)

cases = []
def case(name, slots, depth=3, contest=0, ap=False, my="-", his="-", dxgrid="-", a8=False):
    cases.append(dict(name=name, slots=slots, depth=depth, contest=contest, ap=ap, my=my, his=his, grid=dxgrid, a8=a8))

case("basic4", [[("CQ K1ABC FN42", 1000, 0.1, -12), ("K1ABC W9XYZ -15", 1500, -0.2, -18),
                 ("W9XYZ K1ABC R-09", 2200, 0.3, -8), ("CQ DX N0YPR DM42", 2700, 0.0, -20)]])
case("crowded20_d3", [random_slot(20, -24, -6)], depth=3)
case("crowded20_d3_b", [random_slot(20, -26, -12)], depth=3)
case("crowded14_d2", [random_slot(14, -24, -6)], depth=2)
case("crowded12_d1", [random_slot(12, -22, -6)], depth=1)
case("weak8", [random_slot(8, -27, -21)])
case("strong", [random_slot(10, -6, +5)])
# contest modes and message types normally filtered
special = ["CQ TEST K1ABC/R FN42", "K1ABC/R W9XYZ EN37", "W9XYZ K1ABC/R R FN42", "TU; KA0DEF K1ABC R 569 MA",
           "TU; G3AAA K1ABC R 559 MA", "K1ABC W9XYZ 579 WI", "KA1ABC G3AAA 529 0013", "<PA9XYZ> <G4ABC/P> 570123 IO91NP",
           "K1ABC RR73; W9XYZ <KH1/KH7Z> -08", "WA9XYZ KA1ABC R 16A EMA", "K1ABC W9XYZ 6A WI", "CQ G4ABC/P IO91"]
for c in (0, 1, 2, 3, 4, 5, 8):
    case(f"contest{c}", [random_slot(len(special), -16, -8, special)], contest=c)
# every message form, one signal each, moderate SNR (hash-free)
case("freetext", [random_slot(6, -14, -8, ["TNX BOB 73 GL", "HELLO WORLD", "123456789ABCDEF012", "73 DE K1ABC", "CQ CQ CQ", "+-./? 0123"])])
# hash learning across slots
case("hash_learning", [
    [("CQ PJ4/K1ABC", 1200.0, 0.1, -10), ("CQ YW18FIFA", 1800.0, 0.2, -12), ("CQ W9XYZ EN37", 2400.0, 0.0, -9)],
    [("<PJ4/K1ABC> W9XYZ -11", 1210.0, 0.1, -10), ("YW18FIFA <W9XYZ> RRR", 1790.0, 0.2, -12), ("W9XYZ <PJ4/K1ABC> R-09", 2400.0, 0.0, -9)],
])
for i in range(3):
    me, him, g = call(), call(), grid()
    f1 = round(rnd.uniform(500, 2500), 1); dt = round(rnd.uniform(-0.3, 0.8), 2)
    other = [s for s in random_slot(3, -18, -9) if abs(s[1] - f1) > 30]
    case(f"ap{i}", [other + [(f"CQ {him} {g}", f1, dt, -23.5), (f"{me} {him} {rnd.choice(['-12','R-08','RRR'])}", round(f1 + 400 if f1 < 2000 else f1 - 400, 1), dt, -23.0)]],
         ap=True, my=me, his=him)
    m1 = f"{me} {him} -12"; m2 = f"{me} {him} " + rnd.choice(["RRR", "RR73", "73", "R-14"])
    case(f"a7_{i}", [other + [(m1, f1, dt, -10)], other + [(m2, f1, dt, -25.5)]], ap=True, my=me, his=him)
    ff = round(rnd.uniform(1496, 1504), 1)
    case(f"a8_{i}", [other + [(f"{me} {him} " + rnd.choice(["RR73", "R-12", "73"]), ff, dt, -26)]], ap=True, my=me, his=him, dxgrid=g, a8=True)

lines = []
wavdir = pathlib.Path(tempfile.mkdtemp())
for ci, c in enumerate(cases):
    paths = []
    for si, sigs in enumerate(c["slots"]):
        p = wavdir/f"c{ci}_{si*30//60:02d}{si*30%60:02d}00.wav"   # consecutive same-parity slots
        p = wavdir/f"c{ci}s{si}_0000{si*30:02d}.wav"
        seed = 7000 + ci * 10 + si
        subprocess.run([str(rust), "simulate", "-o", str(p), "--seed", str(seed)] + [f"--sig={m},{f},{dt},{snr}" for m, f, dt, snr in sigs], check=True, capture_output=True)
        paths.append(p)
    r = subprocess.run([str(ref), "jt9", str(c["depth"]), c["my"], c["his"], c["grid"], "1" if c["ap"] else "0",
                        "1" if c["a8"] else "0", str(c["contest"])] + [str(p) for p in paths],
                       capture_output=True, text=True, cwd=root/"build/ref").stdout
    header = f"CASE\t{c['name']}\t{c['depth']}\t{c['contest']}\t{int(c['ap'])}\t{c['my']}\t{c['his']}\t{c['grid']}\t{int(c['a8'])}\t{len(c['slots'])}"
    lines.append(header)
    for si, sigs in enumerate(c["slots"]):
        lines.append(f"SLOT\t{7000 + ci*10 + si}")
        for m, f, dt, snr in sigs:
            lines.append(f"SIG\t{m}\t{f}\t{dt}\t{snr}")
    slot = 0; n = 0
    for l in r.splitlines():
        if l.startswith("---"):
            slot += 1; continue
        m = re.match(r"^\s*(-?\d+)\s+(-?\d+\.\d)\s+(\d+)\.?\s+~\s+(.+?)\s+(\d)\s*$", l)
        if m:
            lines.append(f"EXPECT\t{slot}\t{m[1]}\t{m[2]}\t{m[3]}\t{m[5]}\t{m[4]}"); n += 1
    lines.append("END")
    print(f"{c['name']:16s} slots={len(c['slots'])} expected decodes={n}")
out.write_text("\n".join(lines) + "\n")
print("wrote", out)

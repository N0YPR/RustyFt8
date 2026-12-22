#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare rustyft8 against the reference WSJT-X ft8_decode on simulated noisy recordings.

usage: compare.py [--files N] [--seed S] [--snr-lo -26] [--snr-hi -3] [--nsig-max 10] [--keep]
Writes wavs to build/wav/cmp_*.wav. Exit status 1 if any message decoded by one but not the other.
"""
import argparse, random, re, subprocess, pathlib, sys

root = pathlib.Path(__file__).resolve().parent.parent
ap = argparse.ArgumentParser()
ap.add_argument("--files", type=int, default=20)
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--snr-lo", type=float, default=-26)
ap.add_argument("--snr-hi", type=float, default=-3)
ap.add_argument("--nsig-max", type=int, default=10)
ap.add_argument("--depth", type=int, default=3)
ap.add_argument("--keep", action="store_true")
ap.add_argument("--contest", type=int, default=0)
ap.add_argument("--sweep", action="store_true", help="send every pool message exactly once, in chunks")
ap.add_argument("--all-types", action="store_true", help="include /R, TU; and <hashed> messages")
ap.add_argument("--rust-bin", default=None)
ap.add_argument("--ref-bin", default=None)
a = ap.parse_args()

# message pool: messages WSJT-X round-trips unchanged and whose decode is not filtered ('/R', 'TU;')
pool = []
for line in (root/"crates/rustyft8/tests/data/ft8code_vectors.tsv").read_text().splitlines():
    f = line.split("\t")
    msg, sent = f[0], f[1]
    if msg == sent and not sent.startswith("***") and len(msg) > 3 and f[3] != "2" and \
       (a.all_types or ("<" not in msg and "/R" not in msg and not msg.startswith("TU;"))):
        pool.append(msg)
rnd = random.Random(a.seed)
rust = pathlib.Path(a.rust_bin) if a.rust_bin else root/"target/release/rustyft8"
ref = pathlib.Path(a.ref_bin) if a.ref_bin else root/"build/ref/ft8ref2"
wavdir = root/"build/wav"; wavdir.mkdir(parents=True, exist_ok=True)

pat = re.compile(r"^\s*(-?\d+)\s+(-?[\d.]+)\s+(\d+)\.?\s+~\s+(.*?)\s*(?:a?\d)?\s*$")
def parse(out):
    res = {}
    for l in out.splitlines():
        m = re.match(r"^\s*(-?\d+)\s+(-?\d+\.\d)\s+(\d+)\.?\s+~\s+(.+?)\s*$", l)
        if m:
            snr, dt, fr, msg = int(m[1]), float(m[2]), int(m[3]), m[4].rstrip()
            msg = re.sub(r"\s+(a\d|\d)$", "", msg) if False else msg
            res[msg] = (snr, dt, fr)
    return res

tot = dict(ref=0, rust=0, both=0, ref_only=0, rust_only=0)
snrdiff = {}
bad = []
sweep = list(pool); rnd.shuffle(sweep)
nfiles = a.files if not a.sweep else (len(sweep) + a.nsig_max - 1) // a.nsig_max
for i in range(nfiles):
    n = rnd.randint(1, a.nsig_max) if not a.sweep else min(a.nsig_max, len(sweep) - i * a.nsig_max)
    freqs = []
    sigs = []
    while len(sigs) < n:
        f = rnd.uniform(250, 3300)
        if all(abs(f - g) > 12 for g in freqs):
            freqs.append(f)
            sigs.append((rnd.choice(pool) if not a.sweep else sweep[i * a.nsig_max + len(sigs)], round(f, 1), round(rnd.uniform(-0.6, 1.4), 2), round(rnd.uniform(a.snr_lo, a.snr_hi), 1)))
    wav = wavdir/f"cmp_{i:03d}.wav"
    cmd = [str(rust), "simulate", "-o", str(wav), "--seed", str(a.seed*1000+i)]
    for m, f, dt, snr in sigs:
        cmd += [f"--sig={m},{f},{dt},{snr}"]
    subprocess.run(cmd, check=True, capture_output=True)
    r1 = subprocess.run([str(rust), "decode", "-d", str(a.depth), "--contest", str(a.contest), str(wav)], capture_output=True, text=True).stdout
    r2 = subprocess.run([str(ref), "jt9", str(a.depth), "-", "-", "-", "0", "0", str(a.contest), str(wav)], capture_output=True, text=True, cwd=root/"build/ref").stdout
    r2 = re.sub(r"^---.*$", "", r2, flags=re.M)
    # reference lines end with "<nap>"; strip it
    d1 = parse(re.sub(r"[ ]+a\d\s*$", "", r1, flags=re.M)); d2 = parse(re.sub(r"\s+\d\s*$", "", r2, flags=re.M))
    ro = sorted(set(d2) - set(d1)); uo = sorted(set(d1) - set(d2)); bo = set(d1) & set(d2)
    tot["ref"] += len(d2); tot["rust"] += len(d1); tot["both"] += len(bo)
    tot["ref_only"] += len(ro); tot["rust_only"] += len(uo)
    for m in bo:
        k = d1[m][0] - d2[m][0]; snrdiff[k] = snrdiff.get(k, 0) + 1
        if abs(d1[m][1]-d2[m][1]) > 0.051 or abs(d1[m][2]-d2[m][2]) > 1:
            bad.append(f"{wav.name}: {m!r}: rust {d1[m]} ref {d2[m]}")
    status = "ok " if not ro and not uo else "DIFF"
    print(f"{status} {wav.name}: sent {len(sigs):2d}  ref {len(d2):2d}  rust {len(d1):2d}", end="")
    if ro: print(f"  ref-only {ro}", end="")
    if uo: print(f"  rust-only {uo}", end="")
    print()
    if not a.keep and not ro and not uo:
        wav.unlink(missing_ok=True)
print("\nTOTAL", tot)
print("SNR(rust-ref) histogram:", dict(sorted(snrdiff.items())))
if bad:
    print("freq/dt mismatches:"); [print("  ", b) for b in bad[:20]]
sys.exit(1 if tot["ref_only"] or tot["rust_only"] else 0)

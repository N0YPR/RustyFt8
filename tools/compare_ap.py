#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare rustyft8 against WSJT-X's ft8_decode for the a-priori decoders (AP, a7, a8).

usage: compare_ap.py --mode ap|a7|a8 [--cases N] [--seed S] [--rust PATH]
"""
import argparse, random, re, subprocess, pathlib, sys

root = pathlib.Path(__file__).resolve().parent.parent
ap = argparse.ArgumentParser()
ap.add_argument("--mode", required=True, choices=["ap", "a7", "a8", "hound"])
ap.add_argument("--cases", type=int, default=20)
ap.add_argument("--seed", type=int, default=1)
ap.add_argument("--rust", default=str(root/"target/release/rustyft8"))
ap.add_argument("--ref", default=str(root/"build/ref/ft8ref2"))
ap.add_argument("--keep", action="store_true")
ap.add_argument("--contest", type=int, default=0)
a = ap.parse_args()
rnd = random.Random(a.seed)
wavdir = root/"build/wav"; wavdir.mkdir(parents=True, exist_ok=True)
L = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"; D = "0123456789"
def call():
    return rnd.choice("KWNA") + rnd.choice(D) + "".join(rnd.choice(L) for _ in range(rnd.randint(2, 3)))
def grid(): return rnd.choice(L[:18]) + rnd.choice(L[:18]) + rnd.choice(D) + rnd.choice(D)
def rpt(): return "%+03d" % rnd.randint(-24, 10)

def parse(text):
    """-> list of per-file lists of (msg, snr, dt, freq)"""
    files, cur = [], []
    for l in text.splitlines():
        if l.startswith("---"):
            files.append(cur); cur = []; continue
        m = re.match(r"^\s*(-?\d+)\s+(-?\d+\.\d)\s+(\d+)\.?\s+~\s+(.+?)\s*$", l)
        if m:
            msg = re.sub(r"\s+(a\d|\d)$", "", m[4]).rstrip()
            cur.append((msg, int(m[1]), float(m[2]), int(m[3])))
    if cur: files.append(cur)
    return files

def sim(path, sigs, seed):
    cmd = [a.rust, "simulate", "-o", str(path), "--seed", str(seed)] + [f"--sig={m},{f},{dt},{snr}" for m, f, dt, snr in sigs]
    subprocess.run(cmd, check=True, capture_output=True)

tot = dict(ref=0, rust=0, both=0, ref_only=0, rust_only=0, ap_found=0)
for case in range(a.cases):
    me, him, g = call(), call(), grid()
    f1 = round(rnd.uniform(500, 2500), 1); dt = round(rnd.uniform(-0.3, 0.8), 2)
    other = [(f"CQ {call()} {grid()}", round(rnd.uniform(300, 3000), 1), round(rnd.uniform(-0.3, 0.8), 2), round(rnd.uniform(-18, -8), 1)) for _ in range(rnd.randint(1, 4))]
    other = [s for s in other if abs(s[1] - f1) > 30 and abs(s[1] - 1500) > 30]
    files = []
    if a.mode == "ap":
        fa = round(rnd.uniform(300, 3000), 1)
        sigs = other + [(f"CQ {him} {g}", f1, dt, round(rnd.uniform(-26, -21), 1)),
                        (f"{me} {him} {rpt()}", round(rnd.uniform(300, 3000), 1), dt, round(rnd.uniform(-26, -21), 1))]
        sigs = [s for s in sigs if all(abs(s[1] - t[1]) > 25 for t in sigs if t is not s)]
        files = [(wavdir/"ap_000000.wav", sigs)]
        extra = ["--ap", "--mycall", me, "--hiscall", him]
        refargs = [me, him, "-", "1", "0", str(a.contest)]
    elif a.mode == "hound":
        # Fox-style "ME RR73; OTHER <FOX> -nn" and "ME <FOX> rpt" below 950 Hz, weak
        a.contest = 7
        sigs = [(f"{me} RR73; {call()} <{him}> {rpt()}", round(rnd.uniform(320, 900), 1), dt, round(rnd.uniform(-25, -19), 1)),
                (f"{me} {him} {rpt()}", round(rnd.uniform(1000, 2900), 1), dt, round(rnd.uniform(-24, -12), 1))] + other
        sigs = [s for s in sigs if all(abs(s[1] - t[1]) > 25 for t in sigs if t is not s)]
        files = [(wavdir/"hound_000000.wav", sigs)]
        extra = ["--mycall", me, "--hiscall", him]
        refargs = [me, him, "-", "0", "0", "7"]
    elif a.mode == "a7":
        # slot 1: strong exchange; slot 2: weak reply from the same station at the same place
        m1 = f"{me} {him} {rpt()}"
        m2 = f"{me} {him} " + rnd.choice(["RRR", "RR73", "73", rpt(), "R" + rpt(), g])
        s1 = other + [(m1, f1, dt, round(rnd.uniform(-14, -8), 1))]
        s2 = other + [(m2, f1 + rnd.choice([0, 0.5, -0.5, 1.0]), dt, round(rnd.uniform(-27, -22), 1))]
        files = [(wavdir/"a7_000000.wav", s1), (wavdir/"a7_000030.wav", s2)]
        extra = ["--ap", "--mycall", me, "--hiscall", him]
        refargs = [me, him, "-", "1", "0", str(a.contest)]
    else:
        f1 = round(rnd.uniform(1495, 1505), 1)
        m = f"{me} {him} " + rnd.choice(["RRR", "RR73", "73", rpt(), "R" + rpt(), g])
        sigs = other + [(m, f1, dt, round(rnd.uniform(-28, -22), 1))]
        files = [(wavdir/"a8_000000.wav", sigs)]
        extra = ["--ap", "--a8", "--mycall", me, "--hiscall", him, "--grid", g]
        refargs = [me, him, g, "1", "1", str(a.contest)]
    for i, (p, sigs) in enumerate(files):
        sim(p, sigs, a.seed * 100000 + case * 10 + i)
    paths = [str(p) for p, _ in files]
    r1 = subprocess.run([a.rust, "decode", "--contest", str(a.contest)] + extra + paths, capture_output=True, text=True)
    r2 = subprocess.run([a.ref, "jt9", "3"] + refargs + paths, capture_output=True, text=True, cwd=root/"build/ref")
    rust = parse(r1.stdout) if len(paths) > 1 else [parse(r1.stdout)[0] if parse(r1.stdout) else []]
    ref = parse(r2.stdout)
    # Rust prints a separator only for multi-file runs; normalise to one list per file
    if len(paths) == 1: rust = [parse(r1.stdout + "\n---\n")[0]]
    ok = True
    for k in range(len(paths)):
        d1 = {m: v for m, *v in (rust[k] if k < len(rust) else [])}
        d2 = {m: v for m, *v in (ref[k] if k < len(ref) else [])}
        ro, uo, bo = sorted(set(d2) - set(d1)), sorted(set(d1) - set(d2)), set(d1) & set(d2)
        tot["ref"] += len(d2); tot["rust"] += len(d1); tot["both"] += len(bo)
        tot["ref_only"] += len(ro); tot["rust_only"] += len(uo)
        sent = {s[0] for s in files[k][1]}
        hit = [m for m in d2 if m in sent and re.search(re.escape(him), m)]
        tot["ap_found"] += len(hit)
        diffs = [m for m in bo if d1[m] != d2[m]]
        if ro or uo or diffs:
            ok = False
            print(f"DIFF case {case} file {k}: ref-only {ro} rust-only {uo} value-diffs " + str([(m, d1[m], d2[m]) for m in diffs]))
    if ok:
        print(f"ok   case {case}: {a.mode}  ref={sum(len(x) for x in ref)} rust={sum(len(x) for x in rust)}")
print("\nTOTAL", tot)
sys.exit(1 if tot["ref_only"] or tot["rust_only"] else 0)

#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Measure the rescue pass on synthetic slots where the truth is known.

usage: rescue_eval.py [--slots N] [--noise-slots N] [--seed S] [--min-sync X]
Crowded slots: counts rescue decodes that were actually sent (true) vs not sent (false).
Noise-only slots: any decode at all is false.
"""
import argparse, random, re, subprocess, pathlib
root = pathlib.Path(__file__).resolve().parent.parent
ap = argparse.ArgumentParser()
ap.add_argument("--slots", type=int, default=30); ap.add_argument("--noise-slots", type=int, default=40)
ap.add_argument("--seed", type=int, default=1); ap.add_argument("--min-sync", default="3.0")
ap.add_argument("--rust", default=str(root / "target/release/rustyft8"))
a = ap.parse_args()
rnd = random.Random(a.seed)
L = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"
def call(): return rnd.choice("KWNA") + rnd.choice("0123456789") + "".join(rnd.choice(L) for _ in range(rnd.randint(2, 3)))
wav = root / "build/wav/rescue_eval.wav"
def run(sigs, seed):
    cmd = [a.rust, "simulate", "-o", str(wav), "--seed", str(seed)] + [f"--sig={m},{f},{dt},{snr}" for m, f, dt, snr in sigs]
    subprocess.run(cmd, check=True, capture_output=True)
    out = subprocess.run([a.rust, "decode", "--rescue", "--rescue-min-sync", a.min_sync, str(wav)], capture_output=True, text=True).stdout
    res = []
    for l in out.splitlines():
        m = re.match(r"\s*(-?\d+)\s+(-?[\d.]+)\s+(\d+)\s+~\s+(.+?)\s*(r)?\s*$", l)
        if m: res.append((m[4].strip(), bool(m[5])))
    return res
base = rescue_true = rescue_false = 0
for i in range(a.slots):
    fs = []
    while len(fs) < rnd.randint(15, 30):
        f = round(rnd.uniform(300, 3200), 1)
        if all(abs(f - g) > 10 for g in fs): fs.append(f)
    sigs = []
    for k, f in enumerate(fs):
        msg = f"CQ {call()} {rnd.choice(L[:18])}{rnd.choice(L[:18])}{rnd.randint(0,9)}{rnd.randint(0,9)}"
        sigs.append((msg, f, round(rnd.uniform(-0.5, 1.0), 2), round(rnd.uniform(-25, 0), 1)))
    sent = {s[0] for s in sigs}
    for msg, is_r in run(sigs, 500 + i):
        if is_r:
            if msg in sent: rescue_true += 1
            else: rescue_false += 1; print("  FALSE rescue decode in crowded slot:", msg)
        else: base += 1
print(f"crowded slots: normal decodes {base}; rescue decodes true {rescue_true}, false {rescue_false}")
false_noise = 0
for i in range(a.noise_slots):
    for msg, is_r in run([("CQ K1ABC FN42", 1500.0, 0.0, -60.0)], 900 + i):
        false_noise += 1; print("  decode in noise-only slot:", msg, "(rescue)" if is_r else "")
print(f"noise-only slots: {false_noise} decodes in {a.noise_slots} slots")

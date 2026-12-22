#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Compare the RustyFT8 FT4 decoder with the WSJT-X reference on a folder of 12 kHz slots."""
import glob, os, re, subprocess, sys, tempfile
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
R = os.path.join(root, "target/release/rustyft8")
J = os.path.join(root, "build/ref/ft4ref")
files = sorted(glob.glob(sys.argv[1] if len(sys.argv) > 1 else os.path.join(root, "build/ft4slots/*.wav")))
depth = sys.argv[2] if len(sys.argv) > 2 else "3"
def parse(out):
    d = {}
    for l in out.splitlines():
        m = re.match(r"\s*(-?\d+)\s+(-?\d+\.\d)\s+(\d+)\.?\s+~\s+(.+?)(\s+\d)?\s*$", l)
        if m:
            d.setdefault(m[4].strip(), (int(m[1]), float(m[2]), int(m[3])))
    return d
T = [0]*5; snrd = {}
for f in files:
    r = parse(subprocess.run([R, "ft4-decode", "-d", depth, f], capture_output=True, text=True).stdout)
    j = parse(subprocess.run([J, depth, "-", "-", f], capture_output=True, text=True, cwd=os.path.join(root,"build/ref")).stdout)
    both = set(r) & set(j); ro = sorted(set(r)-both); jo = sorted(set(j)-both)
    print(f"{os.path.basename(f)}  rusty {len(r):2d}  wsjtx {len(j):2d}  both {len(both):2d}")
    for m in ro: print("    rusty only", r[m], m)
    for m in jo: print("    wsjtx only", j[m], m)
    for m in both:
        dd = r[m][0]-j[m][0]; snrd[dd] = snrd.get(dd,0)+1
        if abs(r[m][1]-j[m][1]) > .051 or abs(r[m][2]-j[m][2]) > 1:
            print("    differs  rusty", r[m], "wsjtx", j[m], m)
    for i,v in enumerate((len(r),len(j),len(both),len(ro),len(jo))): T[i]+=v
print("TOTAL rusty %d wsjtx %d both %d rusty-only %d wsjtx-only %d" % tuple(T), "snr diff", dict(sorted(snrd.items())))

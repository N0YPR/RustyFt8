#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Diff CAND/RES trace lines from the instrumented reference and RustyFT8 (see build_trace.sh)."""
import re, sys, collections
def load(path):
    cand = collections.defaultdict(list); res = collections.defaultdict(list)
    for l in open(path, errors="replace"):
        if l.startswith("CAND"):
            nz, ip, ic = int(l[4:7]), int(l[7:10]), int(l[10:14])
            f, dt, sy = float(l[14:23]), float(l[23:31]), float(l[31:39])
            cand[(nz, ip)].append((ic, f, dt, sy))
        elif l.startswith("RES"):
            m = re.match(r"RES\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(-?[\d.]+)\s+(-?[\d.]+)\s+(-?\d+)\s*(.*)", l)
            if m and m[4] == "0":
                res[(int(m[1]), int(m[2]))].append((int(m[3]), float(m[5]), float(m[6]), int(m[7]), m[8].strip()))
    return cand, res
rc, rr = load(sys.argv[1]); uc, ur = load(sys.argv[2])   # reference, rust
keys = sorted(set(rc) | set(uc))
for k in keys:
    a, b = rc.get(k, []), uc.get(k, [])
    same = a == b or all(abs(x[1]-y[1]) < .006 and abs(x[2]-y[2]) < .0015 and abs(x[3]-y[3]) < .0015 for x, y in zip(a, b)) and len(a) == len(b)
    ra, rb = {m for *_, m in rr.get(k, [])}, {m for *_, m in ur.get(k, [])}
    print(f"stage {k[0]} pass {k[1]}: candidates ref {len(a)} rust {len(b)} {'identical' if same else 'DIFFER'};"
          f" decodes ref {len(ra)} rust {len(rb)}  ref-only {sorted(ra-rb)}  rust-only {sorted(rb-ra)}")
    if not same and len(sys.argv) > 3:
        sa = {(round(x[1], 1), round(x[2], 2)): x for x in a}; sb = {(round(x[1], 1), round(x[2], 2)): x for x in b}
        print("   first candidates present in only one list:")
        n = 0
        for key in list(sa) + list(sb):
            if (key in sa) != (key in sb) and n < int(sys.argv[3]):
                print("    ", "ref-only " if key in sa else "rust-only", key, (sa.get(key) or sb.get(key))); n += 1

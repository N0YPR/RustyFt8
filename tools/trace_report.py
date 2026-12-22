#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Per-slot divergence report: reference trace vs RustyFT8 trace (see tools/trace_diff.py).

usage: trace_report.py REF_TRACE_BIN RUST_BIN [RUST_BIN_LABEL] file.wav...
Prints, for each file: the first (stage, pass) whose candidate list or decode set differs, the
number of duplicate subtractions the reference had performed before that pass, and where the
reference decoded each message RustyFT8 failed to.
"""
import collections, re, subprocess, sys, os, tempfile
ref_bin, rust_bin, *files = sys.argv[1:]
def parse(text):
    cand = collections.defaultdict(list); res = collections.defaultdict(list)
    for l in text.splitlines():
        if l.startswith("CAND"):
            cand[(int(l[4:7]), int(l[7:10]))].append((int(l[10:14]), float(l[14:23]), float(l[23:31]), float(l[31:39])))
        elif l.startswith("RES"):
            m = re.match(r"RES\s+(\d+)\s+(\d+)\s+(\d+)\s+(\d+)\s+(-?[\d.]+)\s+(-?[\d.]+)\s+(-?\d+)\s*(.*)", l)
            if m and m[4] == "0":
                res[(int(m[1]), int(m[2]))].append((int(m[3]), m[8].strip()))
    return cand, res
def run(cmd, env=None):
    r = subprocess.run(cmd, capture_output=True, text=True, cwd=tempfile.gettempdir(), env={**os.environ, **(env or {})})
    return r.stdout + "\n" + r.stderr
for f in files:
    rc, rr = parse(run([ref_bin, "jt9", "3", "-", "-", "-", "0", "0", "0", f]))
    uc, ur = parse(run([rust_bin, "decode", "-d", "3", f], {"RUSTYFT8_TRACE": "1"}))
    dup_before = 0
    first = None
    for k in sorted(set(rc) | set(uc)):
        a, b = rc.get(k, []), uc.get(k, [])
        sa, sb = {m for _, m in rr.get(k, [])}, {m for _, m in ur.get(k, [])}
        if len(a) != len(b) or sa != sb:
            first = (k, len(a), len(b), sorted(sa - sb), sorted(sb - sa)); break
        dup_before += len(rr.get(k, [])) - len(sa)
    name = os.path.basename(f)
    if first is None:
        print(f"{name}: identical candidates and decodes in every pass ({dup_before} duplicate subtractions in the reference)")
    else:
        k, na, nb, ro, uo = first
        print(f"{name}: first divergence at stage {k[0]} pass {k[1]}: candidates ref {na} rust {nb}; "
              f"ref-only {ro}; rust-only {uo}; reference had made {dup_before} duplicate subtractions before it")

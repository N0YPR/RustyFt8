#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Record WSJT-X's decodes of real off-air slots as a regression fixture.

usage: gen_real_fixture.py SRC_DIR   (a folder of 12 kHz mono *.wav slots)
Copies the WAVs to crates/rustyft8/tests/data/real_ft8/ (SRC_DIR is only read) and writes
crates/rustyft8/tests/data/real_ft8/expected.tsv: slot<TAB>snr<TAB>dt<TAB>freq<TAB>message, from the reference
decoder (build/ref/ft8ref2, nzhsym 41/47/50, depth 3), each slot decoded on its own.
"""
import glob, os, re, shutil, subprocess, sys
root = os.path.dirname(os.path.dirname(os.path.abspath(__file__)))
src = sys.argv[1]
dst = os.path.join(root, "crates/rustyft8/tests/data/real_ft8"); os.makedirs(dst, exist_ok=True)
rows = []
for f in sorted(glob.glob(os.path.join(src, "*.wav"))):
    name = os.path.basename(f); shutil.copyfile(f, os.path.join(dst, name))
    out = subprocess.run([os.path.join(root, "build/ref/ft8ref2"), "jt9", "3", "-", "-", "-", "0", "0", "0", f],
                         capture_output=True, text=True, cwd="/tmp").stdout
    for l in out.splitlines():
        m = re.match(r"\s*(-?\d+)\s+(-?\d+\.\d)\s+(\d+)\.?\s+~\s+(.+?)\s+\d\s*$", l)
        if m: rows.append("\t".join([name, m[1], m[2], m[3], m[4].strip()]))
open(os.path.join(dst, "expected.tsv"), "w").write("\n".join(rows) + "\n")
print(len(rows), "reference decodes in", len(glob.glob(os.path.join(dst, "*.wav"))), "slots")

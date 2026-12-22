#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate crates/rustyft8/tests/data/ft4code_vectors.tsv from the reference WSJT-X `ft4code`.

usage: gen_ft4_vectors.py <path-to-ft4code> <wsjtx lib dir> <out.tsv>
Columns: message, msgsent, i3, n3, bits77(pre-scramble), scrambled77, crc14, parity83, tones105
"""
import re, subprocess, sys, pathlib

ft4code, lib, out = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
msgs = []
def add(m):
    m = " ".join(m.split())
    if m and len(m) <= 37 and m not in msgs:
        msgs.append(m)

# Reuse the FT8 corpus: the message layer is identical between the modes.
for line in pathlib.Path("crates/rustyft8/tests/data/ft8code_vectors.tsv").read_text().splitlines():
    add(line.split("\t")[0])
# plus FT4's own test list
src = (lib / "ft4" / "ft4_testmsg.f90").read_text()
for m in re.findall(r'^\s*"([^"]+)"', src, re.M):
    add(m)

rows = []
for m in msgs:
    p = subprocess.run([ft4code, m], capture_output=True, text=True).stdout.splitlines()
    try:
        row = next(l for l in p if re.match(r"\s*1\.\s", l))
        body = row[4:]
        msg, sent = body[:37].rstrip(), body[38:75].rstrip()
        t = re.search(r"(\d)\.(\d|\s)", body[75:])
        i3, n3 = t.group(1), (t.group(2).strip() or "-1")
        def after(label, n=1):
            i = next(k for k, l in enumerate(p) if l.startswith(label))
            return p[i + n].strip()
        pre = after("Source-encoded message before scrambling")
        post = after("Source-encoded message after scrambling")
        crc = after("14-bit CRC")
        par = after("83 Parity bits")
        j = next(k for k, l in enumerate(p) if l.startswith("Channel symbols"))
        tones = p[j + 2].replace(" ", "").strip()
        assert len(pre) == 77 and len(post) == 77 and len(crc) == 14 and len(par) == 83, (m, len(pre))
        assert len(tones) == 105, (m, len(tones))
    except Exception as e:
        print("skip", repr(m), e, file=sys.stderr); continue
    rows.append("\t".join([msg, sent, i3, n3, pre, post, crc, par, tones]))
pathlib.Path(out).write_text("\n".join(rows) + "\n")
print(len(rows), "FT4 vectors written to", out)

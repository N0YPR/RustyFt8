#!/usr/bin/env python3
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
"""Generate crates/rustyft8/tests/data/ft8code_vectors.tsv by running the reference WSJT-X `ft8code`.

Usage: gen_vectors.py <path-to-ft8code> <wsjtx lib dir> <out.tsv>

Messages come from (a) the *.txt files shipped in lib/77bit, (b) the ft8_testmsg.f90 list and
(c) a seeded random generator covering every message type.
"""
import random, re, subprocess, sys, pathlib

ft8code, lib, out = sys.argv[1], pathlib.Path(sys.argv[2]), sys.argv[3]
msgs = []

def add(m):
    m = " ".join(m.split())
    if m and len(m) <= 37 and m not in msgs:
        msgs.append(m)

# (a) text files in lib/77bit
for f in sorted((lib/"77bit").glob("*.txt")):
    for line in f.read_text(errors="replace").splitlines():
        line = line.strip()
        if not line or line.startswith(("-", "=", "#")):
            continue
        add(re.split(r"\s{3,}", line)[0])

# (b) ft8_testmsg.f90
src = (lib/"ft8"/"ft8_testmsg.f90").read_text()
for m in re.findall(r'^\s*"([^"]+)"', src, re.M):
    add(m)

# (c) random messages
rnd = random.Random(8)
L = "ABCDEFGHIJKLMNOPQRSTUVWXYZ"; D = "0123456789"
def call():
    k = rnd.random()
    if k < .55:   # 1x2 / 2x1 prefix standard
        return rnd.choice(["K","W","N","A"]+list(L)[:0]) + rnd.choice(D) + "".join(rnd.choice(L) for _ in range(rnd.randint(1,3)))
    if k < .8:
        return rnd.choice(L)+rnd.choice(L+D)+rnd.choice(D)+"".join(rnd.choice(L) for _ in range(rnd.randint(1,3)))
    if k < .9:
        return rnd.choice(["PJ4","KH1","VP2E","3DA0","EA8"])+"/"+rnd.choice(["K1ABC","W9XYZ","N0YPR"])
    return rnd.choice(["YW18FIFA","XX9TEST","G4ABC/P","K1ABC/R","W9XYZ/P"])
def grid(): return rnd.choice(L[:18])+rnd.choice(L[:18])+rnd.choice(D)+rnd.choice(D)
def rpt(): return "%+03d" % rnd.randint(-30, 32)
for _ in range(500):
    c1, c2 = call(), call()
    t = rnd.randint(0, 17)
    if t == 0: add(f"CQ {c1} {grid()}")
    elif t == 1: add(f"{c1} {c2} {grid()}")
    elif t == 2: add(f"{c1} {c2} {rpt()}")
    elif t == 3: add(f"{c1} {c2} R{rpt()}")
    elif t == 4: add(f"{c1} {c2} {rnd.choice(['RRR','RR73','73'])}")
    elif t == 5: add(f"CQ {rnd.choice(['DX','TEST','FD','NA','EU','POTA','SOTA','123','000','999'])} {c1} {grid()}")
    elif t == 6: add(f"<{c1}> {c2} {rpt()}")
    elif t == 7: add(f"{c1} <{c2}> {rnd.choice(['RRR','RR73','73',rpt(),'R'+rpt()])}")
    elif t == 8: add(f"CQ {c1}")
    elif t == 9: add(f"{c1} RR73; {c2} <{call()}> {rpt()}")
    elif t == 10: add(f"{c1} {c2} {rnd.randint(1,32)}{rnd.choice('ABCDEF')} {rnd.choice(['WI','EMA','DX','STX','NNJ','PAC'])}")
    elif t == 11: add(f"{c1} {c2} R {rnd.randint(1,32)}{rnd.choice('ABCDEF')} {rnd.choice(['WI','EMA','DX','STX','NNJ','PAC'])}")
    elif t == 12: add(f"{rnd.choice(['','TU; '])}{c1} {c2} {rnd.choice(['','R '])}5{rnd.randint(2,9)}9 {rnd.choice(['MA','CA','NWT','X07','TX','0013','1234'])}")
    elif t == 13: add(f"<{c1}> <{c2}> {rnd.choice(['','R '])}5{rnd.randint(2,9)}{rnd.randint(0,9)}{rnd.randint(0,9)}{rnd.randint(0,9)}{rnd.randint(0,9)} {grid()}{rnd.choice(L[:24])}{rnd.choice(L[:24])}")
    elif t == 14: add("".join(rnd.choice(L+D+" +-./?") for _ in range(rnd.randint(1,13))).strip())
    elif t == 15: add("%x" % rnd.getrandbits(rnd.randint(8, 70)))
    elif t == 16: add(f"{c1} {grid()} {rnd.randint(0,60)}")
    else: add(f"{c1}/{rnd.choice(['1','QRP','P','7'])} {rnd.randint(0,60)}")

rows = []
for m in msgs:
    p = subprocess.run([ft8code, m], capture_output=True, text=True).stdout.splitlines()
    try:
        row = next(l for l in p if re.match(r"\s*1\.\s", l))
        body = row[4:]
        msg, sent = body[:37].rstrip(), body[38:75].rstrip()
        m2 = re.search(r"(\d)\.(\d|\s)", body[75:])
        i3 = m2.group(1); n3 = m2.group(2).strip() or "-1"
        i = p.index("Source-encoded message, 77 bits: ")
        bits = p[i+1].strip(); crc = p[i+4].strip(); par = p[i+7].strip()
        j = next(k for k, l in enumerate(p) if l.startswith("Channel symbols"))
        tones = p[j+2].replace(" ", "").strip()
        assert len(bits) == 77 and len(crc) == 14 and len(par) == 83 and len(tones) == 79, (m, p)
    except Exception as e:
        print("skip", repr(m), e, file=sys.stderr); continue
    rows.append("\t".join([m, sent, i3, n3, bits, crc, par, tones]))
pathlib.Path(out).write_text("\n".join(rows) + "\n")
print(len(rows), "vectors written to", out)

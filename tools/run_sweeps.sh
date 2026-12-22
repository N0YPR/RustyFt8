#!/bin/sh
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
# Send every message of the ft8code vector set through encode -> noisy audio -> decode, in each
# WSJT-X contest mode, comparing rustyft8 against the reference decoder.
cd "$(dirname "$0")/.."
for c in 0 1 2 3 4 5 8; do
  python3 -I tools/compare.py --rust-bin build/rustyft8_sweep --sweep --all-types --contest $c --seed 2$c --nsig-max 8 \
      --snr-lo -14 --snr-hi -6 > build/sweep_$c.log 2>&1
done
echo finished > build/sweep_done

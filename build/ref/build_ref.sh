#!/bin/sh
# SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
# SPDX-License-Identifier: GPL-3.0-or-later
# Build the reference WSJT-X FT8 tools (ft8code, unpack_driver, ft8ref) with gfortran.
set -e
cd "$(dirname "$0")"
R=../../reference/wsjtx-src/wsjtx-3.0.2/lib
T=../../tools/ref
cc -c -O2 $T/crc_stub.c -o crc_stub.o
cc -c -O2 $T/shmem_stub.c -o shmem_stub.o
FF="-O1 -w -ffree-line-length-none -fno-second-underscore -I$PWD -J$PWD -I$R -I$R/ft8 -I/opt/homebrew/include"
CORE="$R/crc.f90 $R/packjt.f90 $R/77bit/packjt77.f90 $R/chkcall.f90 $R/deg2grid.f90 $R/grid2deg.f90 $R/fmtmsg.f90"
gfortran $FF -o ft8code $CORE $R/ft8/ft8code.f90 $R/ft8/genft8.f90 $R/ft8/encode174_91.f90 crc_stub.o
gfortran $FF -o unpack_driver $CORE $T/unpack_driver.f90 crc_stub.o
gfortran $FF -L/opt/homebrew/lib -Wl,-stack_size,0x20000000 -o ${OUT:-ft8ref} $CORE \
  $R/timer_module.f90 $R/shmem.f90 $R/fftw3mod.f90 $R/four2a.f90 $R/indexx.f90 $R/shell.f90 $R/determ.f90 \
  $R/polyfit.f90 $R/pctile.f90 $R/nuttal_window.f90 $R/platanh.f90 $R/db.f90 $R/peakup.f90 $R/smo121.f90 \
  $R/ft8/ft8_a7.f90 ${FT8DEC:-$R/ft8_decode.f90} $R/ft8/sync8.f90 $R/ft8/sync8d.f90 ${FT8B:-$R/ft8/ft8b.f90} \
  $R/ft8/ft8_downsample.f90 $R/ft8/subtractft8.f90 $R/ft8/gen_ft8wave.f90 $R/ft2/gfsk_pulse.f90 \
  $R/ft8/genft8.f90 $R/ft8/encode174_91.f90 $R/ft8/encode174_91_nocrc.f90 $R/ft8/decode174_91.f90 \
  $R/ft8/osd174_91.f90 $R/ft8/get_crc14.f90 $R/ft8/chkcrc14a.f90 $R/ft8/twkfreq1.f90 ${BL:-$R/ft8/baseline.f90} \
  ${GSB:-$R/ft8/get_spectrum_baseline.f90} $R/ft8/ft8apset.f90 ${A8D:-$R/ft8/ft8_a8d.f90} \
  $T/stdcall.f90 $T/ft8ref.f90 crc_stub.o shmem_stub.o -lfftw3f
echo built

! SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
! SPDX-License-Identifier: GPL-3.0-or-later
! Writes the raw float32 FT4 waveform produced by WSJT-X gen_ft4wave for a message.
!   wavegen4 "MESSAGE" f0 out.raw
program wavegen4
  use packjt77
  include 'ft4_params.f90'
  parameter (NWAVE=(NN+2)*NSPS)
  character*37 msg, msgsent
  character arg*32, fname*256
  integer itone(NN)
  integer*1 msgbits(77)
  complex cwave(NWAVE)
  real wave(NWAVE)
  call getarg(1,msg)
  call getarg(2,arg); read(arg,*) f0
  call getarg(3,fname)
  call genft4(msg,0,msgsent,msgbits,itone)
  call gen_ft4wave(itone,NN,NSPS,12000.0,f0,cwave,wave,0,NWAVE)
  open(10,file=trim(fname),status='unknown',access='stream')
  write(10) wave
  close(10)
end program wavegen4

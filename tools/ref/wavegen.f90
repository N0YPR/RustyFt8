! SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
! SPDX-License-Identifier: GPL-3.0-or-later
! Writes the raw float32 FT8 waveform produced by WSJT-X gen_ft8wave for a message.
!   wavegen "MESSAGE" f0 out.raw
program wavegen
  use packjt77
  include 'ft8_params.f90'
  parameter (NWAVE=NN*NSPS)
  character*37 msg, msgsent
  character arg*32, fname*256
  integer itone(NN)
  integer*1 msgbits(77)
  complex cwave(NWAVE)
  real wave(NWAVE)
  call getarg(1,msg)
  call getarg(2,arg); read(arg,*) f0
  call getarg(3,fname)
  i3=-1; n3=-1
  call genft8(msg,i3,n3,msgsent,msgbits,itone)
  call gen_ft8wave(itone,NN,NSPS,2.0,12000.0,f0,cwave,wave,0,NWAVE)
  open(10,file=trim(fname),status='unknown',access='stream')
  write(10) wave
  close(10)
end program wavegen

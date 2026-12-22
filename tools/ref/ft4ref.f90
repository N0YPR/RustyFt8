! SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
! SPDX-License-Identifier: GPL-3.0-or-later
! Reference FT4 decoder harness: runs WSJT-X's own ft4_decode on 12 kHz wav files.
!   ft4ref ndepth mycall hiscall file1.wav [file2.wav ...]
module ft4ref_cb
contains
  subroutine my_callback(this,sync,snr,dt,freq,decoded,nap,qual)
    use ft4_decode
    class(ft4_decoder), intent(inout) :: this
    real, intent(in) :: sync
    integer, intent(in) :: snr
    real, intent(in) :: dt
    real, intent(in) :: freq
    character(len=37), intent(in) :: decoded
    integer, intent(in) :: nap
    real, intent(in) :: qual
    write(*,'(i4,f6.1,f7.0," ~  ",a,1x,i2)') snr,dt,freq,trim(decoded),nap
  end subroutine my_callback
end module ft4ref_cb

program ft4ref
  use ft4_decode
  use ft4ref_cb
  type(ft4_decoder) :: dec
  integer*2 iwave(21*3456)
  integer*2 ihdr(22)
  character*256 fname, arg
  character*12 mycall, hiscall
  call getarg(1,arg); read(arg,*) ndepth
  call getarg(2,mycall); call getarg(3,hiscall)
  if(mycall(1:1).eq.'-') mycall=''
  if(hiscall(1:1).eq.'-') hiscall=''
  do ifile=4,iargc()
     call getarg(ifile,fname)
     open(10,file=trim(fname),status='old',access='stream')
     read(10) ihdr
     iwave=0
     read(10,end=5) iwave
5    close(10)
     call dec%decode(my_callback,iwave,0,1500,200,4000,ndepth,.false.,0,mycall,hiscall)
     write(*,'(a)') '--- end of '//trim(fname)
  enddo
end program ft4ref

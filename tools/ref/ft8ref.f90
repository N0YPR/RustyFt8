! SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
! SPDX-License-Identifier: GPL-3.0-or-later
! Reference FT8 decoder harness: runs WSJT-X's own ft8_decode module on 12 kHz wav files.
!   ft8ref mode ndepth mycall hiscall hisgrid lapon try_a8 ncontest file1.wav [file2.wav ...]
! mode "jt9": nzhsym=41,47,50 per file like jt9/WSJT-X do for disk data (the audio beyond
! nzhsym*3456 samples is zeroed for each call).  mode "final": single nzhsym=50 call.
! Files are treated as consecutive same-parity slots (UTC 000000, 000030, 000100, ...), so
! the a7 tables carry over from one file to the next.
module ft8ref_cb
contains
  subroutine my_callback(this,sync,snr,dt,freq,decoded,nap,qual)
    use ft8_decode
    class(ft8_decoder), intent(inout) :: this
    real, intent(in) :: sync
    integer, intent(in) :: snr
    real, intent(in) :: dt
    real, intent(in) :: freq
    character(len=37), intent(in) :: decoded
    integer, intent(in) :: nap
    real, intent(in) :: qual
    write(*,'(i4,f6.1,f7.0," ~  ",a,1x,i2)') snr,dt,freq,trim(decoded),nap
  end subroutine my_callback
end module ft8ref_cb

program ft8ref
  use ft8_decode
  use ft8ref_cb
  type(ft8_decoder) :: dec
  integer*2 iwave(180000), iw(180000)
  integer*2 ihdr(22)
  character*256 fname, mode, arg
  character*12 mycall, hiscall
  character*6 hisgrid
  logical lapon, ltry
  logical*1 ldisk
  logical newdat
  call getarg(1,mode)
  call getarg(2,arg); read(arg,*) ndepth
  call getarg(3,mycall); call getarg(4,hiscall); call getarg(5,hisgrid)
  call getarg(6,arg); lapon=(arg(1:1).eq.'1')
  call getarg(7,arg); ltry=(arg(1:1).eq.'1')
  if(mycall(1:1).eq.'-') mycall=''
  if(hiscall(1:1).eq.'-') hiscall=''
  if(hisgrid(1:1).eq.'-') hisgrid=''
  call getarg(8,arg); read(arg,*) ncontest
  ldisk=.true.
  do ifile=9,iargc()
     call getarg(ifile,fname)
     open(10,file=trim(fname),status='old',access='stream')
     read(10) ihdr
     iwave=0
     read(10,end=5) iwave
5    close(10)
     it=(ifile-9)*30
     nutc=(it/60)*100+mod(it,60)
     newdat=.true.
     if(trim(mode).eq.'jt9') then
        iw=iwave
        iw(41*3456+1:)=0
        call dec%decode(my_callback,iw,0,1500,1500,newdat,nutc,200,4000,41,ndepth,0.0,ncontest,.false.,lapon,ltry,.false.,50,mycall,hiscall,hisgrid,ldisk)
        iw=iwave
        iw(47*3456+1:)=0
        call dec%decode(my_callback,iw,0,1500,1500,newdat,nutc,200,4000,47,ndepth,0.0,ncontest,.false.,lapon,ltry,.false.,50,mycall,hiscall,hisgrid,ldisk)
        iw=iwave
        iw(50*3456+1:)=0
        call dec%decode(my_callback,iw,0,1500,1500,newdat,nutc,200,4000,50,ndepth,0.0,ncontest,.false.,lapon,ltry,.false.,50,mycall,hiscall,hisgrid,ldisk)
     else
        call dec%decode(my_callback,iwave,0,1500,1500,newdat,nutc,200,4000,50,ndepth,0.0,ncontest,.false.,lapon,ltry,.false.,50,mycall,hiscall,hisgrid,ldisk)
     endif
     write(*,'(a)') '--- end of '//trim(fname)
  enddo
end program ft8ref

! SPDX-FileCopyrightText: 2026 John Rudolf Lewis (N0YPR)
! SPDX-License-Identifier: GPL-3.0-or-later
! Reads 77-bit strings (one per line) from stdin; prints "<bits>\t<message or FAIL>".
! Uses WSJT-X's own unpack77 exactly as ft8b does for received messages (nrx=1).
program unpack_driver
  use packjt77
  character*77 c77
  character*37 msg
  logical ok
  do
     read(*,'(a77)',end=900) c77
     msg=''
     call unpack77(c77,1,msg,ok)
     if(ok) then
        write(*,'(a,a,a)') c77,char(9),trim(msg)
     else
        write(*,'(a,a,a)') c77,char(9),'FAIL'
     endif
  enddo
900 continue
end program unpack_driver

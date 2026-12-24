! Start of the program on the disc, after the place for the system code:
! jump to the program, which has been loaded.
        .text
        mov.l   1f,r0
        jmp     @r0
        nop
        .align  2
1:      .long   0x06004000

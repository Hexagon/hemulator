| The beginning of a Starling-16 game in C. The library is before it in the ROM, and
| finds the parts of the game through this table.
    .section .head, "a"
    .ascii "GAME"
    .long init
    .long update
    .long draw
    .long art_pictures
    .long art_colors
    .long art_map
    .long lines
    .long start
    .long heap
    .long roots
    .long art_waves
    .long code_end
    .weak irq2, irq3
    .long irq2
    .long irq3

    .text
| Give the variables their first values.
start:
    lea     data_from, %a0
    lea     data_start, %a1
    move.l  #data_words, %d0
    bra.s   2f
1:  move.w  (%a0)+, (%a1)+
2:  subq.l  #1, %d0
    bpl.s   1b
nothing:
    rts

| The 68000 cannot multiply or divide 32 bits. GCC calls these, and the library has them.
| Those that come with some versions of GCC are for later processors.
    .global __mulsi3, __udivsi3, __umodsi3, __divsi3, __modsi3
__mulsi3:
    movem.l 4(%sp), %d0-%d1
    jmp     library_mul
__udivsi3:
    movem.l 4(%sp), %d0-%d1
    jmp     library_udiv
__umodsi3:
    movem.l 4(%sp), %d0-%d1
    jsr     library_udiv
    move.l  %d1, %d0
    rts
__divsi3:
    movem.l 4(%sp), %d0-%d1
    jmp     library_div
| The rest has the sign of the first number.
__modsi3:
    movem.l 4(%sp), %d0-%d1
    tst.l   %d1
    bpl.s   1f
    neg.l   %d1
1:  tst.l   %d0
    bpl.s   2f
    neg.l   %d0
    jsr     library_udiv
    move.l  %d1, %d0
    neg.l   %d0
    rts
2:  jsr     library_udiv
    move.l  %d1, %d0
    rts

    .section .rodata
    .align  2
| There is no list of lines, and C has no tables that the library cleans up.
lines:
roots:
    .long 0

| A game needs none of these.
    .weak init, update, draw
    .set init, nothing
    .set update, nothing
    .set draw, nothing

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

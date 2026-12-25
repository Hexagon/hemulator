| Program for the 68000 of the sound block: play a tone, then report to the
| main CPU by writing a number to the memory.
        .text
        .long   0x7000                  | stack pointer
        .long   start
start:
        | Wave of 100 samples, half high and half low: 441 Hz
        lea     0x1000,%a0
        moveq   #49,%d0
1:      move.b  #0x60,%a0@+
        dbf     %d0,1b
        moveq   #49,%d0
2:      move.b  #0xA0,%a0@+
        dbf     %d0,2b

        move.w  #0x020F,0x100400        | master volume
        lea     0x100000,%a1            | slot 0
        lea     slot(%pc),%a0
        moveq   #11,%d0
3:      move.w  %a0@+,%a1@+
        dbf     %d0,3b
        move.w  #0x1830,0x100000        | key on
        move.l  #0x53434F4B,0x800
4:      bra.s   4b

slot:   .word   0x0830                  | loop, 8 bits
        .word   0x1000                  | start
        .word   0, 100                  | loop start and end
        .word   0x001F, 0x001F          | fast attack, no decay
        .word   0x0010                  | level
        .word   0, 0, 0, 0
        .word   0xE000                  | to both channels

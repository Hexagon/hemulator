| Mega Drive smoke test, see README.md

        .equ    VDP_DATA, 0xC00000
        .equ    VDP_CONTROL, 0xC00004
        .equ    PSG, 0xC00011
        .equ    Z80_RAM, 0xA00000
        .equ    YM, 0xA04000
        .equ    PAD_DATA, 0xA10003
        .equ    PAD_CONTROL, 0xA10009
        .equ    Z80_BUS, 0xA11100
        .equ    Z80_RESET, 0xA11200
        .equ    SAVE_SWITCH, 0xA130F1
        .equ    SAVE_RAM, 0x200001

        .equ    PLANE_A, 0xC000
        .equ    PLANE_B, 0xE000
        .equ    SPRITES, 0xF000
        .equ    SCRATCH, 0x8000

        .equ    TILE_BOARD, 16
        .equ    DMA_DATA, 0x0F00

| Work RAM
        .equ    results, 0xFFFF0000     | one bit for each test that worked
        .equ    frames, 0xFFFF0002
        .equ    lines, 0xFFFF0004       | horizontal interrupts in this frame
        .equ    last_lines, 0xFFFF0006  | and in the last one
        .equ    sprite_x, 0xFFFF0008
        .equ    sprite_y, 0xFFFF000A
        .equ    pad, 0xFFFF000C         | pressed buttons: SACBRLDU
        .equ    buffer, 0xFFFF0100

| Command for the control port
        .macro  vdp_address kind, address
        move.l  #(\kind + ((\address & 0x3FFF) << 16) + (\address >> 14)), (a5)
        .endm
        .equ    VRAM_WRITE, 0x40000000
        .equ    VRAM_READ, 0x00000000
        .equ    CRAM_WRITE, 0xC0000000
        .equ    VSRAM_WRITE, 0x40000010
        .equ    DMA, 0x80

        .text
| --- Vectors and header ---
        .long   0x00FFFE00, start
        .rept   26
        .long   failure
        .endr
        .long   line_interrupt          | level 4
        .long   failure
        .long   frame_interrupt         | level 6
        .rept   33
        .long   failure
        .endr

        .org    0x100
        .ascii  "SEGA MEGA DRIVE "
        .org    0x110
        .ascii  "HEMULATOR 2026"
        .org    0x120
        .ascii  "HEMULATOR SMOKE TEST"
        .org    0x150
        .ascii  "HEMULATOR SMOKE TEST"
        .org    0x180
        .ascii  "GM 00000000-00"
        .org    0x190
        .ascii  "J6"
        .org    0x1A0
        .long   0, rom_end - 1, 0xFF0000, 0xFFFFFF
        .ascii  "RA"
        .byte   0xF8, 0x20              | with a battery, odd addresses
        .long   SAVE_RAM, SAVE_RAM + 0x1FFE
        .org    0x1F0
        .ascii  "JUE             "

| --- Setup ---
start:
        move.w  #0x2700, sr
        move.b  0xA10001, d0            | newer consoles want to see a name
        andi.b  #0x0F, d0
        beq.s   1f
        move.l  #0x53454741, 0xA14000
1:
        lea     VDP_DATA, a4
        lea     VDP_CONTROL, a5
        lea     0xFFFF0000, a0
        move.w  #0x3F7F, d0
1:      clr.l   (a0)+
        dbra    d0, 1b
        moveq   #0, d7                  | results

        lea     registers, a0
        move.w  #0x8000, d0
        moveq   #23, d1
1:      move.b  (a0)+, d0
        move.w  d0, (a5)
        addi.w  #0x100, d0
        dbra    d1, 1b

        vdp_address VSRAM_WRITE, 0
        move.l  #0, (a4)

| Test 0: DMA fill clears the VRAM. Two bytes in the middle show it.
        vdp_address VRAM_WRITE, SCRATCH
        move.w  #0x1234, (a4)
        move.w  #0x8F01, (a5)           | one byte further each time
        move.l  #0x93FF94FF, (a5)
        move.w  #0x9780, (a5)
        vdp_address (VRAM_WRITE + DMA), 0
        move.w  #0, (a4)
        bsr     wait_dma
        move.w  #0x8F02, (a5)
        vdp_address VRAM_READ, SCRATCH
        tst.w   (a4)
        bne.s   1f
        bset    #0, d7
1:
| Test 1: DMA from the ROM, read back by the CPU
        move.l  #(0x93009400 + (dma_words << 16)), (a5)
        move.l  #(0x95009600 + (((DMA_DATA / 2) & 0xFF) << 16) + ((DMA_DATA / 512) & 0xFF)), (a5)
        move.w  #0x9700, (a5)
        lea     buffer, a0              | the last word has to come from RAM
        move.l  #(VRAM_WRITE + DMA + ((SCRATCH & 0x3FFF) << 16) + (SCRATCH >> 14)), (a0)
        move.w  (a0)+, (a5)
        move.w  (a0), (a5)
        vdp_address VRAM_READ, SCRATCH
        lea     dma_data, a0
        moveq   #dma_words - 1, d0
1:      move.w  (a4), d1
        cmp.w   (a0)+, d1
        dbne    d0, 1b
        bne.s   1f
        bset    #1, d7
1:
| Test 2: copy inside the VRAM
        move.w  #0x8F01, (a5)
        move.l  #(0x93009400 + ((dma_words * 2) << 16)), (a5)
        move.l  #(0x95009600 + ((SCRATCH & 0xFF) << 16) + (SCRATCH >> 8)), (a5)
        move.w  #0x97C0, (a5)
        move.l  #(((SCRATCH + 0x100) & 0x3FFF) << 16 + (SCRATCH >> 14) + 0xC0), (a5)
        bsr     wait_dma
        move.w  #0x8F02, (a5)
        vdp_address VRAM_READ, (SCRATCH + 0x100)
        lea     dma_data, a0
        moveq   #dma_words - 1, d0
1:      move.w  (a4), d1
        cmp.w   (a0)+, d1
        dbne    d0, 1b
        bne.s   1f
        bset    #2, d7
1:
| Palette
        vdp_address CRAM_WRITE, 0
        lea     palette, a0
        moveq   #15, d0
1:      move.w  (a0)+, (a4)
        dbra    d0, 1b

| Tiles: 16 with one colour each and a board
        vdp_address VRAM_WRITE, 0
        moveq   #0, d0
1:      moveq   #7, d1
2:      move.l  d0, (a4)
        dbra    d1, 2b
        addi.l  #0x11111111, d0
        bcc.s   1b
        moveq   #3, d1
1:      move.l  #0x11112222, (a4)
        dbra    d1, 1b
        moveq   #3, d1
1:      move.l  #0x22221111, (a4)
        dbra    d1, 1b

| Plane B: the board, with the backdrop below
        vdp_address VRAM_WRITE, PLANE_B
        move.w  #64 * 24 - 1, d0
1:      move.w  #TILE_BOARD, (a4)
        dbra    d0, 1b

| Plane A: a bar for each colour in lines 4 to 9
        moveq   #5, d2
        move.l  #(VRAM_WRITE + (((PLANE_A + 4 * 128 + 8) & 0x3FFF) << 16) + (PLANE_A >> 14)), d3
1:      move.l  d3, (a5)
        moveq   #0, d0
2:      move.w  d0, (a4)
        move.w  d0, (a4)
        addq.w  #1, d0
        cmpi.w  #16, d0
        bne.s   2b
        addi.l  #0x00800000, d3
        dbra    d2, 1b

| Test 3: the Z80 runs a program from its RAM
        move.w  #0x100, Z80_RESET
        move.w  #0x100, Z80_BUS
1:      btst    #0, Z80_BUS
        bne.s   1b
        lea     z80_program, a0
        lea     Z80_RAM, a1
        moveq   #z80_end - z80_program - 1, d0
1:      move.b  (a0)+, (a1)+
        dbra    d0, 1b
        clr.b   Z80_RAM + 0x100
        move.w  #0, Z80_RESET
        moveq   #40, d0
1:      dbra    d0, 1b
        move.w  #0x100, Z80_RESET
        move.w  #0, Z80_BUS
        move.w  #2000, d0
1:      dbra    d0, 1b
        move.w  #0x100, Z80_BUS
1:      btst    #0, Z80_BUS
        bne.s   1b
        cmpi.b  #0x5A, Z80_RAM + 0x100
        bne.s   1f
        bset    #3, d7
1:
| Test 4: timer A of the YM2612 takes 24 samples of 1008 / 7 clocks
        lea     YM, a3
        move.w  #0x24FA, d0
        bsr     write_ym
        move.w  #0x2500, d0
        bsr     write_ym
        move.w  #0x2715, d0
        bsr     write_ym
        move.w  #0x2715, d0
        bsr     write_ym
        moveq   #0, d1
1:      addq.w  #1, d1                  | a turn takes about 24 clocks
        btst    #0, (a3)
        beq.s   1b
        cmpi.w  #90, d1
        bcs.s   1f
        cmpi.w  #130, d1
        bcc.s   1f
        bset    #4, d7
1:
| Tones from both sound chips
        lea     fm_tone, a0
        moveq   #(fm_tone_end - fm_tone) / 2 - 1, d2
1:      move.w  (a0)+, d0
        bsr     write_ym
        dbra    d2, 1b
        move.b  #0x8E, PSG
        move.b  #0x0F, PSG
        move.b  #0x96, PSG
        move.b  #0xBF, PSG
        move.b  #0xDF, PSG
        move.b  #0xFF, PSG
        move.w  #0, Z80_BUS

| Test 5: the save RAM keeps its values. The first byte counts the starts.
        move.b  #1, SAVE_SWITCH
        lea     SAVE_RAM, a0
        addq.b  #1, (a0)
        move.b  #0xA5, 0x1FFE(a0)
        cmpi.b  #0xA5, 0x1FFE(a0)
        bne.s   1f
        bset    #5, d7
1:      move.b  #0, SAVE_SWITCH

        move.b  #0x40, PAD_CONTROL
        move.w  #368, sprite_x
        move.w  #240, sprite_y
        move.w  d7, results
        move.w  #0x8174, (a5)           | display and interrupts on
        move.w  #0x2300, sr

main:   stop    #0x2300
        cmpi.w  #4, frames
        bcs.s   main

| Test 6: an interrupt for every eighth of the 224 lines
        cmpi.w  #28, last_lines
        bne.s   1f
        bset    #6, results + 1
1:
| Test 7: a sprite collision. The two sprites touch each other.
        move.w  (a5), d0
        btst    #5, d0
        beq.s   main
        bset    #7, results + 1
        bra.s   main

failure:
        move.w  #0x8700, (a5)
        bra.s   failure

| --- Interrupts ---
line_interrupt:
        addq.w  #1, lines
        rte

frame_interrupt:
        movem.l d0-d3/a0, -(sp)
        addq.w  #1, frames
        move.w  lines, last_lines
        clr.w   lines

| Read the pad.
        move.b  #0x40, PAD_DATA
        nop
        nop
        move.b  PAD_DATA, d0
        andi.b  #0x3F, d0
        move.b  #0, PAD_DATA
        nop
        nop
        move.b  PAD_DATA, d1
        lsl.b   #2, d1
        andi.b  #0xC0, d1
        or.b    d1, d0
        not.b   d0
        move.b  d0, pad

| Move the sprites with it.
        btst    #0, d0
        beq.s   1f
        subq.w  #1, sprite_y
1:      btst    #1, d0
        beq.s   1f
        addq.w  #1, sprite_y
1:      btst    #2, d0
        beq.s   1f
        subq.w  #1, sprite_x
1:      btst    #3, d0
        beq.s   1f
        addq.w  #1, sprite_x
1:
        vdp_address VRAM_WRITE, SPRITES
        move.w  sprite_y, (a4)
        move.w  #0x0001, (a4)           | one tile, then sprite 1
        move.w  #0x800F, (a4)
        move.w  sprite_x, (a4)
        move.w  sprite_y, d1
        addq.w  #4, d1
        move.w  d1, (a4)
        move.w  #0x0000, (a4)
        move.w  #0x800E, (a4)
        move.w  sprite_x, d1
        addq.w  #4, d1
        move.w  d1, (a4)

| Show the results in line 14: green or red.
        vdp_address VRAM_WRITE, (PLANE_A + 14 * 128 + 8)
        move.w  results, d1
        moveq   #7, d2
1:      move.w  #0x000C, d3
        lsr.w   #1, d1
        bcs.s   2f
        moveq   #0x0009, d3
2:      move.w  d3, (a4)
        move.w  #0, (a4)
        dbra    d2, 1b

| Start brings the backdrop to another colour.
        move.w  #0x8700, d1
        tst.b   d0
        bpl.s   1f
        addq.b  #4, d1
1:      move.w  d1, (a5)
        movem.l (sp)+, d0-d3/a0
        rte

| --- Helpers ---
wait_dma:
        move.w  (a5), d0
        btst    #1, d0
        bne.s   wait_dma
        rts

| Write register and value from the two bytes of d0.
write_ym:
        btst    #7, (a3)
        bne.s   write_ym
        move.w  d0, -(sp)
        move.b  (sp)+, (a3)
        nop
        nop
        move.b  d0, 1(a3)
        rts

| --- Data ---
registers:
        .byte   0x14, 0x14, PLANE_A >> 10, 0x00, PLANE_B >> 13, SPRITES >> 9
        .byte   0x00, 0x00, 0x00, 0x00, 0x07, 0x00, 0x81, 0x3D
        .byte   0x00, 0x02, 0x01, 0x00, 0x00, 0x00, 0x00, 0x00
        .byte   0x00, 0x00

        .balign 2
palette:
        .word   0x000, 0x222, 0x444, 0xEEE, 0x008, 0x00E, 0x08E, 0x0EE
        .word   0x080, 0x00E, 0x880, 0xEE0, 0x0E0, 0xE00, 0xE0E, 0x8EE

z80_program:
        .byte   0xF3                    | di
        .byte   0x3E, 0x5A              | ld a,5Ah
        .byte   0x32, 0x00, 0x01        | ld (0100h),a
        .byte   0x18, 0xFE              | jr $
z80_end:

        .balign 2
| All operators of channel 1 audible, 440 Hz
fm_tone:
        .word   0x2800, 0x2B00, 0x2200, 0xB007, 0xB4C0
        .word   0x3001, 0x3401, 0x3801, 0x3C01
        .word   0x4020, 0x447F, 0x487F, 0x4C7F
        .word   0x501F, 0x541F, 0x581F, 0x5C1F
        .word   0x6000, 0x6400, 0x6800, 0x6C00
        .word   0x7000, 0x7400, 0x7800, 0x7C00
        .word   0x800F, 0x840F, 0x880F, 0x8C0F
        .word   0xA422, 0xA069, 0x28F0
fm_tone_end:

        .org    DMA_DATA
dma_data:
        .word   0x0123, 0x4567, 0x89AB, 0xCDEF, 0xFEDC, 0xBA98, 0x7654, 0x3210
        .equ    dma_words, 8

        .org    0x1000
rom_end:

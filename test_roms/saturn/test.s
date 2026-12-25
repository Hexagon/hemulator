! Sega Saturn test program for Hemulator
!
! Shows the results of tests of the hardware, scroll screens with a window and
! rotation, and shapes of the VDP1. The last sprite moves with the controller.
! Loaded to 0x06004000 by the BIOS (or its replacement) and started by the code
! in the first sectors of the disc.

        .macro  LDL value, reg          ! load any 32-bit value
        mov.l   77777f,\reg
        bra     77776f
        nop
        .align  2
77777:  .long   \value
77776:
        .endm

        .macro  CALL function
        LDL     \function, r0
        jsr     @r0
        nop
        .endm

        .macro  ENTER
        sts.l   pr,@-r15
        .endm

        .macro  LEAVE
        lds.l   @r15+,pr
        rts
        nop
        .endm

        .macro  TEST function, name     ! run a test and show the result
        CALL    \function
        mov     r0,r4
        LDL     \name, r5
        CALL    report
        .endm

        .equ    VDP1_VRAM, 0x25C00000
        .equ    VDP2_VRAM, 0x25E00000
        .equ    CRAM, 0x25F00000
        .equ    VDP2, 0x25F80000
        .equ    SCU, 0x25FE0000
        .equ    SMPC, 0x20100000
        .equ    CD, 0x25890000
        .equ    SOUND_RAM, 0x25A00000
        ! Patterns of NBG2: 64 cells of 4 bytes per row
        .equ    TEXT, VDP2_VRAM + 0x10000

        .text
        .global start
start:
        CALL    clear_vram
        LDL     setup, r4
        CALL    write_table
        CALL    make_patterns
        CALL    load_font

        LDL     title, r4
        LDL     TEXT + 2 * 256 + 2 * 4, r5
        mov     #0,r6
        CALL    print
        ! Row for the next result
        LDL     results, r1
        mov     #0,r0
        mov.l   r0,@r1
        LDL     row, r1
        LDL     TEXT + 5 * 256 + 2 * 4, r0
        mov.l   r0,@r1

        LDL     vblank_handler, r5
        mov     #0x40,r4
        LDL     0x06000300, r0
        mov.l   @r0,r0
        jsr     @r0
        nop
        LDL     dma_handler, r5
        mov     #0x4B,r4
        LDL     0x06000300, r0
        mov.l   @r0,r0
        jsr     @r0
        nop
        LDL     0xFFFFF7FE, r4          ! let VBlank-IN and DMA 0 through
        mov     #0,r5
        LDL     0x06000344, r0
        mov.l   @r0,r0
        jsr     @r0
        nop

        TEST    test_multiply, name_multiply
        TEST    test_divide, name_divide
        TEST    test_vblank, name_vblank
        TEST    test_dma, name_dma
        TEST    test_dsp, name_dsp
        TEST    test_slave, name_slave
        TEST    test_smpc, name_smpc
        TEST    test_cd, name_cd
        TEST    test_backup, name_backup
        TEST    test_sound, name_sound

        ! Tell a smoke test that all is done
        LDL     finished, r1
        LDL     0x600DCAFE, r0
        mov.l   r0,@r1

! Move the last sprite with the controller, for each picture
main_loop:
        CALL    wait_vblank
        LDL     SMPC, r1
        mov     #0,r0
        mov.b   r0,@(1,r1)
        mov     #8,r0
        mov.b   r0,@(3,r1)
        mov     #0xF0,r0
        mov.b   r0,@(5,r1)
        mov     #0x10,r4
        CALL    smpc_command
        LDL     SMPC + 0x21, r1
        mov.b   @r1,r0                  ! 0xF1: one controller
        extu.b  r0,r0
        LDL     0xF1, r2
        cmp/eq  r2,r0
        bf      main_loop
        mov.b   @(4,r1),r0              ! right 7, left 6, down 5, up 4
        not     r0,r3
        LDL     VDP1_VRAM + (commands_move - commands) + 12, r2
        mov.w   @r2,r4
        mov.w   @(2,r2),r0
        mov     r0,r5
        mov     r3,r0
        tst     #0x80,r0
        bt      1f
        add     #1,r4
1:      tst     #0x40,r0
        bt      1f
        add     #-1,r4
1:      tst     #0x20,r0
        bt      1f
        add     #1,r5
1:      tst     #0x10,r0
        bt      1f
        add     #-1,r5
1:      mov.w   r4,@r2
        mov     r5,r0
        mov.w   r0,@(2,r2)
        bra     main_loop
        nop

! --- Helpers ---

! Fill both video memories with zeros
clear_vram:
        mov     #0,r0
        LDL     VDP2_VRAM, r1
        LDL     0x20000, r2
1:      mov.l   r0,@r1
        dt      r2
        bf/s    1b
        add     #4,r1
        LDL     VDP1_VRAM, r1
        LDL     0x20000, r2
1:      mov.l   r0,@r1
        dt      r2
        bf/s    1b
        add     #4,r1
        rts
        nop

! r4: blocks with address, number of words, and the words. Address 0 ends it.
write_table:
        mov.l   @r4+,r1
        tst     r1,r1
        bt      2f
        mov.l   @r4+,r2
1:      mov.w   @r4+,r0
        mov.w   r0,@r1
        dt      r2
        bf/s    1b
        add     #2,r1
        ! Blocks are aligned
        mov     r4,r0
        add     #3,r0
        mov     #-4,r3
        and     r3,r0
        bra     write_table
        mov     r0,r4
2:      rts
        nop

make_patterns:
        ! NBG1: one cell with 256 colors, everywhere
        LDL     VDP2_VRAM + 0x2000, r1
        mov     #0,r0
        mov     #64,r2
1:      mov.b   r0,@r1
        add     #1,r1
        dt      r2
        bf/s    1b
        add     #4,r0
        LDL     VDP2_VRAM + 0x14000, r1
        LDL     0x00100100, r0
        LDL     4096, r2
1:      mov.l   r0,@r1
        dt      r2
        bf/s    1b
        add     #4,r1
        ! Colors for it: blue and green steps
        LDL     CRAM + 0x200, r1
        LDL     256, r2
        LDL     0x2041, r0
1:      mov.w   r0,@r1
        add     #0x20,r0
        dt      r2
        bf/s    1b
        add     #2,r1
        ! RBG0: 16 cells in turn, each of one color
        LDL     VDP2_VRAM + 0x60000, r1
        mov     #0,r0
        LDL     0x11111111, r3
        mov     #16,r2
2:      mov     #8,r4
1:      mov.l   r0,@r1
        dt      r4
        bf/s    1b
        add     #4,r1
        dt      r2
        bf/s    2b
        add     r3,r0
        LDL     VDP2_VRAM + 0x40000, r1
        LDL     0x00203000, r3
        LDL     4096, r2
        mov     #0,r4
1:      mov     r4,r0
        shlr2   r0
        shlr2   r0
        shlr2   r0
        add     r4,r0
        and     #15,r0
        or      r3,r0
        mov.l   r0,@r1
        add     #1,r4
        dt      r2
        bf/s    1b
        add     #4,r1
        ! Back screen: one color for each line
        LDL     VDP2_VRAM + 0x1F000, r1
        LDL     224, r2
        mov     #0,r4
1:      mov     r4,r0
        shlr2   r0
        shlr    r0
        mov.w   r0,@r1
        add     #1,r4
        dt      r2
        bf/s    1b
        add     #2,r1
        rts
        nop

! Letters have one bit per dot here, and four in the video memory
load_font:
        LDL     font, r4
        LDL     VDP2_VRAM + 32 * 32, r1
        LDL     font_end - font, r2
1:      mov.b   @r4+,r3
        shll16  r3
        shll8   r3
        mov     #8,r5
        mov     #0,r0
2:      shll2   r0
        shll2   r0
        shll    r3
        bf      3f
        or      #1,r0
3:      dt      r5
        bf      2b
        mov.l   r0,@r1
        dt      r2
        bf/s    1b
        add     #4,r1
        rts
        nop

! Print the text at r4 to the cells at r5 with palette r6
print:
        shll16  r6
1:      mov.b   @r4+,r0
        tst     r0,r0
        bt      2f
        or      r6,r0
        mov.l   r0,@r5
        bra     1b
        add     #4,r5
2:      rts
        nop

! Print the name at r5 and the result r4 (1 is good)
report:
        ENTER
        mov.l   r8,@-r15
        mov     r4,r8
        mov     r5,r4
        LDL     row, r1
        mov.l   @r1,r5
        mov     #0,r6
        CALL    print
        LDL     text_bad, r4
        mov     #2,r6
        mov     r8,r0
        cmp/eq  #1,r0
        bf      1f
        LDL     text_ok, r4
        mov     #1,r6
1:      LDL     row, r1
        mov.l   @r1,r5
        LDL     256, r0
        add     r5,r0
        mov.l   r0,@r1
        add     #40,r5
        CALL    print
        LDL     results, r1
        mov.l   @r1,r0
        shll    r0
        mov     r8,r2
        add     r2,r0
        mov.l   r0,@r1
        mov.l   @r15+,r8
        LEAVE

! Wait until the memory at r4 has the value r5. r0: 1, or 0 after a while
wait_for:
        LDL     3000000, r2
1:      mov.l   @r4,r0
        cmp/eq  r5,r0
        bt      2f
        dt      r2
        bf      1b
        rts
        mov     #0,r0
2:      rts
        mov     #1,r0

wait_vblank:
        LDL     vblanks, r1
        mov.l   @r1,r2
        LDL     3000000, r3
1:      mov.l   @r1,r0
        cmp/eq  r0,r2
        bf      2f
        dt      r3
        bf      1b
        rts
        mov     #0,r0
2:      rts
        mov     #1,r0

vblank_handler:
        LDL     vblanks, r1
        mov.l   @r1,r0
        add     #1,r0
        rts
        mov.l   r0,@r1

dma_handler:
        LDL     dma_ended, r1
        mov     #1,r0
        rts
        mov.l   r0,@r1

! Give the SMPC the command r4 and wait for the end
smpc_command:
        LDL     SMPC + 0x63, r1
        mov     #1,r0
        mov.b   r0,@r1
        LDL     SMPC + 0x1F, r2
        mov.b   r4,@r2
        LDL     1000000, r3
1:      mov.b   @r1,r0
        tst     #1,r0
        bt      2f
        dt      r3
        bf      1b
2:      rts
        nop

! --- Tests. They return 1 in r0 when the result is right. ---

test_multiply:
        LDL     -123456789, r1
        LDL     987654321, r2
        dmuls.l r1,r2
        sts     mach,r3
        sts     macl,r4
        LDL     0xFE4ECEEB, r1
        cmp/eq  r1,r3
        bf      1f
        LDL     0x0400AC7B, r1
        cmp/eq  r1,r4
1:      rts
        movt    r0

test_divide:
        LDL     0xFFFFFF00, r1
        LDL     1000, r0
        mov.l   r0,@r1
        LDL     1000003, r0
        mov.l   r0,@(4,r1)
        mov.l   @(4,r1),r2              ! 1000
        mov.l   @(16,r1),r3             ! 3
        LDL     1000, r0
        cmp/eq  r0,r2
        bf      1f
        mov     r3,r0
        cmp/eq  #3,r0
1:      rts
        movt    r0

test_vblank:
        ENTER
        CALL    wait_vblank
        CALL    wait_vblank
        LEAVE

! SCU DMA to the memory of the VDP1, with an interrupt at the end
test_dma:
        ENTER
        LDL     SCU, r1
        LDL     font, r0
        mov.l   r0,@r1
        LDL     VDP1_VRAM + 0x7F000, r0
        mov.l   r0,@(4,r1)
        LDL     256, r0
        mov.l   r0,@(8,r1)
        LDL     0x101, r0
        mov.l   r0,@(12,r1)
        mov     #7,r0
        mov.l   r0,@(20,r1)
        LDL     0x101, r0
        mov.l   r0,@(16,r1)
        LDL     dma_ended, r4
        mov     #1,r5
        CALL    wait_for
        tst     r0,r0
        bt      3f
        LDL     font, r1
        LDL     VDP1_VRAM + 0x7F000, r2
        mov     #64,r3
1:      mov.l   @r1+,r0
        mov.l   @r2+,r4
        cmp/eq  r0,r4
        bf      2f
        dt      r3
        bf      1b
2:      movt    r0
3:      LEAVE

! The DSP calculates 3 * 5 - 7 * 4
test_dsp:
        LDL     SCU + 0x80, r1
        LDL     0x8000, r0
        mov.l   r0,@r1
        LDL     dsp_program, r2
        mov     #5,r3
1:      mov.l   @r2+,r0
        mov.l   r0,@(4,r1)
        dt      r3
        bf      1b
        LDL     dsp_data, r2
        mov     #4,r3
1:      mov.l   @r2+,r0
        mov.l   r0,@(8,r1)
        mov.l   @r2+,r0
        mov.l   r0,@(12,r1)
        dt      r3
        bf      1b
        LDL     0x18000, r0
        mov.l   r0,@r1
        LDL     10000, r3
1:      dt      r3
        bf      1b
        LDL     0x80, r0
        mov.l   r0,@(8,r1)
        mov.l   @(12,r1),r0
        cmp/eq  #-13,r0
        rts
        movt    r0

! The slave CPU writes a number
test_slave:
        ENTER
        mov     #3,r4
        CALL    smpc_command
        LDL     0x26000250, r1
        LDL     slave_start, r0
        mov.l   r0,@r1
        mov     #2,r4
        CALL    smpc_command
        LDL     slave_result + 0x20000000, r4
        LDL     0x51415645, r5
        CALL    wait_for
        LEAVE

slave_start:
        LDL     slave_result + 0x20000000, r1
        LDL     0x51415645, r0
        mov.l   r0,@r1
1:      bra     1b
        nop

! INTBACK with the status
test_smpc:
        ENTER
        LDL     SMPC, r1
        mov     #1,r0
        mov.b   r0,@(1,r1)
        mov     #0,r0
        mov.b   r0,@(3,r1)
        mov     #0xF0,r0
        mov.b   r0,@(5,r1)
        mov     #0x10,r4
        CALL    smpc_command
        LDL     SMPC + 0x21, r1
        mov.b   @r1,r0                  ! clock is set
        tst     #0x80,r0
        bt      1f
        LDL     SMPC + 0x33, r1
        mov.b   @r1,r0                  ! area of the console
        tst     #0x0F,r0
        bt      1f
        LDL     SMPC + 0x5F, r1
        mov.b   @r1,r0
        cmp/eq  #0x10,r0
        movt    r0
        bra     2f
        nop
1:      mov     #0,r0
2:      LEAVE

! Read the volume descriptor from the disc
test_cd:
        ENTER
        mov.l   r8,@-r15
        LDL     cd_commands, r8
1:      mov     r8,r4
        CALL    cd_command
        tst     r0,r0
        bt      3f
        add     #8,r8
        LDL     cd_commands_read, r0
        cmp/eq  r0,r8
        bf      1b
        ! Wait for a sector
        LDL     CD + 8, r1
        LDL     3000000, r2
1:      mov.w   @r1,r0
        tst     #4,r0
        bf      2f
        dt      r2
        bf      1b
        bra     3f
        mov     #0,r0
2:      mov     r8,r4
        CALL    cd_command
        LDL     CD + 8, r1
1:      mov.w   @r1,r0
        tst     #2,r0
        bt      1b
        LDL     0x25818000, r1
        mov.l   @r1,r2
        LDL     0x01434430, r0          ! 1, "CD0"
        cmp/eq  r0,r2
        movt    r8
        LDL     cd_commands_end, r4
        CALL    cd_command
        mov     r8,r0
3:      mov.l   @r15+,r8
        LEAVE

! Give the CD block the four words at r4
cd_command:
        LDL     CD, r1
        mov     #-2,r0
        mov.w   r0,@(8,r1)
        add     #0x18,r1
        mov.w   @r4+,r0
        mov.w   r0,@r1
        mov.w   @r4+,r0
        mov.w   r0,@(4,r1)
        mov.w   @r4+,r0
        mov.w   r0,@(8,r1)
        mov.w   @r4+,r0
        mov.w   r0,@(12,r1)
        add     #-0x18,r1
        LDL     1000000, r2
1:      mov.w   @(8,r1),r0
        tst     #1,r0
        bf      2f
        dt      r2
        bf      1b
        rts
        mov     #0,r0
2:      add     #0x18,r1
        mov.w   @(12,r1),r0
        rts
        mov     #1,r0

! Write a file to the backup memory and read it back
test_backup:
        ENTER
        LDL     backup_work, r4
        LDL     backup_table, r5
        LDL     backup_devices, r6
        LDL     0x06000358, r0
        mov.l   @r0,r0
        jsr     @r0
        nop
        mov     #0,r4
        LDL     backup_file, r5
        LDL     font, r6
        mov     #0,r7
        LDL     0x06000354, r0
        mov.l   @r0,r0
        mov.l   @(16,r0),r0
        jsr     @r0
        nop
        tst     r0,r0
        bf      2f
        mov     #0,r4
        LDL     backup_file, r5
        LDL     backup_data, r6
        LDL     0x06000354, r0
        mov.l   @r0,r0
        mov.l   @(20,r0),r0
        jsr     @r0
        nop
        LDL     font, r1
        LDL     backup_data, r2
        mov     #50,r3
1:      mov.l   @r1+,r0
        mov.l   @r2+,r4
        cmp/eq  r0,r4
        bf      2f
        dt      r3
        bf      1b
        bra     3f
        mov     #1,r0
2:      mov     #0,r0
3:      LEAVE

! Start the program for the sound CPU
test_sound:
        ENTER
        mov     #7,r4
        CALL    smpc_command
        LDL     sound_program, r1
        LDL     SOUND_RAM, r2
        LDL     sound_program_end, r3
1:      mov.l   @r1+,r0
        mov.l   r0,@r2
        cmp/hs  r3,r1
        bf/s    1b
        add     #4,r2
        mov     #6,r4
        CALL    smpc_command
        LDL     SOUND_RAM + 0x800, r4
        LDL     0x53434F4B, r5
        CALL    wait_for
        LEAVE

! --- Data ---

        .align  2
        .macro  BLOCK address, words
        .long   \address, \words
        .endm

setup:
        ! VDP2 registers, from RAMCTL and the access patterns on
        BLOCK   VDP2 + 0x0E, 9
        .word   0x03E0
        .word   0x2165, 0x5FFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF, 0xFFFF
        .align  2
        BLOCK   VDP2 + 0x20, 6
        .word   0x0016, 0, 0, 0, 0x1000, 0
        BLOCK   VDP2 + 0x3C, 18
        .word   0, 0                    ! map: NBG2 0x10000, NBG1 0x14000
        .word   0, 0, 0x0505, 0x0505, 0x0404, 0x0404, 0, 0
        .word   0x1010, 0x1010, 0x1010, 0x1010, 0x1010, 0x1010, 0x1010, 0x1010
        BLOCK   VDP2 + 0x70, 16
        .word   0, 0, 0, 0, 1, 0, 1, 0
        .word   3, 0, 5, 0, 0, 0xC000, 0, 0xC000
        BLOCK   VDP2 + 0xAC, 16
        .word   0x8000, 0xF800          ! back screen for each line
        .word   0, 0, 0, 0, 0, 0
        .word   0x0000, 0xFC00          ! rotation parameters
        .word   400, 20, 620, 100       ! window 0
        .word   0, 0
        BLOCK   VDP2 + 0xD0, 4
        .word   0, 0, 0x0003, 0         ! RBG0 inside window 0
        BLOCK   VDP2 + 0xE0, 8
        .word   0x0020, 0, 0, 0x0030, 0, 0, 0x0010, 0
        BLOCK   VDP2 + 0xF0, 8
        .word   0x0606, 0x0606, 0x0606, 0x0606, 0x0200, 0x0007, 0x0004, 0
        BLOCK   VDP2 + 0x10C, 1
        .word   0x000F
        .align  2
        ! Colors of the texts: white, green and red
        BLOCK   CRAM + 2, 1
        .word   0x7FFF
        .align  2
        BLOCK   CRAM + 34, 1
        .word   0x03E0
        .align  2
        BLOCK   CRAM + 66, 1
        .word   0x001F
        .align  2
        BLOCK   CRAM + 0x400, 16
        .word   0, 0x001F, 0x00FF, 0x01FF, 0x03FF, 0x03F0, 0x03E0, 0x23E0
        .word   0x43E0, 0x7FE0, 0x7E00, 0x7C00, 0x7C0F, 0x7C1F, 0x5C1F, 0x3C1F
        BLOCK   CRAM + 0x600, 16
        .word   0, 0x7FFF, 0x001F, 0x03E0, 0x7C00, 0x03FF, 0x7C1F, 0x7FE0
        .word   0x4210, 0x2108, 0x0010, 0x0200, 0x4000, 0x0210, 0x4010, 0x4200
        ! Rotation by 30 degrees around the center of the window, a bit smaller
        BLOCK   VDP2_VRAM + 0x1F800, 48
        .long   0, 0, 0                 ! start
        .long   0, 0x10000              ! step for each line
        .long   0x10000, 0              ! and for each dot
        .long   0x00011500, 0xFFFF6000, 0
        .long   0x0000A000, 0x00011500, 0
        .word   255, 60, 0, 0           ! view point
        .word   255, 60, 0, 0           ! center
        .long   0, 0                    ! movement
        .long   0x10000, 0x10000        ! zoom
        .long   0, 0, 0
        ! VDP1: colors at the corners, picture for the sprites, and commands
        BLOCK   VDP1_VRAM + 0x2000, 4
        .word   0x801F, 0x83E0, 0xFC00, 0xFFFF
        BLOCK   VDP1_VRAM + 0x1000, 64
        .word   0x1111, 0x1111, 0x1111, 0x1111
        .word   0x1222, 0x2222, 0x2222, 0x2221
        .word   0x1233, 0x3333, 0x3333, 0x3321
        .word   0x1234, 0x4444, 0x4444, 0x4321
        .word   0x1234, 0x0000, 0x0000, 0x4321
        .word   0x1234, 0x0555, 0x5550, 0x4321
        .word   0x1234, 0x0566, 0x6650, 0x4321
        .word   0x1234, 0x0567, 0x7650, 0x4321
        .word   0x1234, 0x0567, 0x0000, 0x0021
        .word   0x1234, 0x0566, 0x0888, 0x8021
        .word   0x1234, 0x0555, 0x0899, 0x8021
        .word   0x1234, 0x0000, 0x0888, 0x8021
        .word   0x1234, 0x4444, 0x0000, 0x0021
        .word   0x1233, 0x3333, 0x3333, 0x3321
        .word   0x1222, 0x2222, 0x2222, 0x2221
        .word   0x1111, 0x1111, 0x1111, 0x1111
        BLOCK   VDP1_VRAM, (commands_end - commands) / 2
commands:
        .macro  SHAPE control, mode, color, picture, size, xa, ya, xb, yb, xc, yc, xd, yd, shading
        .word   \control, 0, \mode, \color, \picture, \size
        .word   \xa, \ya, \xb, \yb, \xc, \yc, \xd, \yd, \shading, 0
        .endm
        SHAPE   9, 0, 0, 0, 0, 0, 0, 0, 0, 319, 223, 0, 0, 0
        SHAPE   10, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0, 0
        ! Polygon with shading
        SHAPE   4, 0x00C4, 0xC210, 0, 0, 20, 140, 90, 130, 100, 200, 30, 210, 0x400
        ! Half-transparent polygon over it
        SHAPE   4, 0x00C3, 0x83FF, 0, 0, 60, 160, 120, 160, 120, 190, 60, 190, 0
        ! Picture on a distorted shape, in twice its size, and reversed
        SHAPE   2, 0x0080, 0, 0x200, 0x0210, 140, 130, 190, 140, 180, 200, 130, 180, 0
        SHAPE   1, 0x0080, 0, 0x200, 0x0210, 200, 130, 0, 0, 231, 161, 0, 0, 0
        SHAPE   0x30, 0x0080, 0, 0x200, 0x0210, 240, 130, 0, 0, 0, 0, 0, 0, 0
        ! Lines, and a polygon with every second dot
        SHAPE   5, 0x00C0, 0xFFFF, 0, 0, 200, 170, 240, 170, 230, 210, 210, 210, 0
        SHAPE   6, 0x00C0, 0x801F, 0, 0, 200, 170, 230, 210, 0, 0, 0, 0, 0
        SHAPE   4, 0x01C0, 0xFC1F, 0, 0, 260, 160, 300, 160, 300, 210, 260, 210, 0
commands_move:
        SHAPE   0, 0x0080, 0, 0x200, 0x0210, 280, 130, 0, 0, 0, 0, 0, 0, 0
        .word   0x8000
        .align  2
commands_end:
        BLOCK   0x25D00000, 7
        .word   0, 0, 2, 0, 0, 0x50DF, 0
        .align  2
        BLOCK   VDP2, 1
        .word   0x8000
        .align  2
        .long   0

        ! 3 * 5 - 7 * 4: load, multiply, add twice, end
dsp_program:
        .long   (1 << 25) | (4 << 20) | (1 << 19) | (1 << 17) | (5 << 14)
        .long   (2 << 23) | (1 << 25) | (4 << 20) | (1 << 19) | (5 << 14)
        .long   (6 << 26) | (2 << 23) | (2 << 17)
        .long   (6 << 26) | (3 << 12) | (2 << 8) | 9
        .long   0xF0000000
dsp_data:
        .long   0x00, 3, 0x40, 5, 0x01, -7, 0x41, 4

cd_commands:
        .word   0x0400, 0, 0, 0x040F    ! initialize
        .word   0x48FC, 0, 0, 0         ! reset filters and buffer
        .word   0x6000, 0, 0, 0         ! 2048 bytes per sector
        .word   0x3000, 0, 0, 0         ! drive to filter 0
        .word   0x1080, 166, 0x0080, 1  ! play one sector
cd_commands_read:
        .word   0x6100, 0, 0, 1         ! get it
cd_commands_end:
        .word   0x0600, 0, 0, 0         ! end of the transfer

backup_file:
        .ascii  "HEMU_TEST\0\0\0"
        .ascii  "Test file\0"
        .byte   1, 0
        .align  2
backup_date:
        .long   0, 200, 0
backup_devices:
        .long   0, 0, 0

sound_program:
        .incbin "sound.bin"
        .align  2
sound_program_end:

title:          .asciz "HEMULATOR SATURN TEST"
name_multiply:  .asciz "MULTIPLY"
name_divide:    .asciz "DIVIDE"
name_vblank:    .asciz "VBLANK"
name_dma:       .asciz "SCU DMA"
name_dsp:       .asciz "SCU DSP"
name_slave:     .asciz "SLAVE"
name_smpc:      .asciz "SMPC"
name_cd:        .asciz "CD BLOCK"
name_backup:    .asciz "BACKUP"
name_sound:     .asciz "SOUND"
text_ok:        .asciz "OK "
text_bad:       .asciz "BAD"
        .align  2

! Characters from the space on, with 8 lines
font:
        .include "font.inc"
font_end:
        .align  2

! --- Variables ---

        .equ    vblanks, 0x06030000
        .equ    dma_ended, 0x06030004
        .equ    row, 0x06030008
        .equ    slave_result, 0x0603000C
        .equ    results, 0x06030010
        .equ    finished, 0x06030014
        .equ    backup_data, 0x06030100
        .equ    backup_table, 0x06032000
        .equ    backup_work, 0x06034000

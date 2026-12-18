# Hemulator PS1 smoke test (PS-X EXE, loaded at 0x80010000).
#
# 1. Runs a few CPU checks (load delay slot rules, LWL/LWR merge).
# 2. Sets up a 320x240 display, clears it to blue and draws a 64x64 box
#    in the centre: green if every check passed, red otherwise.
# 3. Prints "PASS" or "FAIL" to the expansion-2 DUART TTY (0x1F802023).
#
# Assemble with GNU as for mipsel (see build.sh). Written from scratch for
# hemulator; register and command layouts from psx-spx.

    .set noreorder
    .set noat
    .text
    .globl _start
_start:
    move    $s0, $zero              # failure count
    la      $t9, data

    # --- load delay: the delay slot sees the old value ---
    li      $at, 7
    lw      $at, 0($t9)             # 0x11223344
    addu    $t0, $at, $zero         # must be 7
    li      $t1, 7
    beq     $t0, $t1, 1f
    nop
    addiu   $s0, $s0, 1
1:
    # --- the load lands after the delay slot ---
    li      $t1, 0x11223344
    beq     $at, $t1, 1f
    nop
    addiu   $s0, $s0, 1
1:
    # --- a write in the delay slot wins over the load ---
    lw      $t2, 0($t9)
    li      $t2, 5
    nop
    li      $t1, 5
    beq     $t2, $t1, 1f
    nop
    addiu   $s0, $s0, 1
1:
    # --- unaligned load with LWR/LWL back to back ---
    lwr     $t3, 1($t9)
    lwl     $t3, 4($t9)
    nop
    li      $t1, 0x55112233
    beq     $t3, $t1, 1f
    nop
    addiu   $s0, $s0, 1
1:
    # --- GPU setup ---
    li      $a0, 0x1F801810         # GP0
    li      $a1, 0x1F801814         # GP1
    sw      $zero, 0($a1)           # GP1(00) reset
    li      $t0, 0x08000001         # GP1(08) 320x240, NTSC, 15bpp
    sw      $t0, 0($a1)
    li      $t0, 0x05000000         # GP1(05) display start 0,0
    sw      $t0, 0($a1)
    li      $t0, 0x06C60260         # GP1(06) horizontal range 0x260..0xC60
    sw      $t0, 0($a1)
    li      $t0, 0x07040010         # GP1(07) vertical range 16..256
    sw      $t0, 0($a1)
    li      $t0, 0xE3000000         # drawing area top-left 0,0
    sw      $t0, 0($a0)
    li      $t0, 0xE403BD3F         # drawing area bottom-right 319,239
    sw      $t0, 0($a0)
    li      $t0, 0xE5000000         # drawing offset 0,0
    sw      $t0, 0($a0)
    li      $t0, 0xE1000400         # draw mode: drawing to display area allowed
    sw      $t0, 0($a0)

    # Fill screen blue: GP0(02) colour, xy, wh
    li      $t0, 0x02FF0000
    sw      $t0, 0($a0)
    sw      $zero, 0($a0)
    li      $t0, 0x00F00140         # h=240, w=320
    sw      $t0, 0($a0)

    # Centre box: green on pass, red on fail
    li      $t0, 0x0000FF00         # green
    beq     $s0, $zero, 1f
    nop
    li      $t0, 0x000000FF         # red
1:
    lui     $t1, 0x0200
    or      $t0, $t0, $t1
    sw      $t0, 0($a0)
    li      $t0, 0x00500080         # y=80, x=128
    sw      $t0, 0($a0)
    li      $t0, 0x00400040         # 64x64
    sw      $t0, 0($a0)

    li      $t0, 0x03000000         # GP1(03) display enable
    sw      $t0, 0($a1)

    # --- report on the TTY ---
    la      $t2, msg_pass
    beq     $s0, $zero, 1f
    nop
    la      $t2, msg_fail
1:
    li      $t3, 0x1F802023
2:
    lbu     $t4, 0($t2)
    nop
    beq     $t4, $zero, done
    nop
    sb      $t4, 0($t3)
    b       2b
    addiu   $t2, $t2, 1
done:
    b       done
    nop

    # data follows the code in the same section
    .align 2
data:
    .word   0x11223344
    .word   0x99887755
msg_pass:
    .asciz  "PASS\n"
msg_fail:
    .asciz  "FAIL\n"

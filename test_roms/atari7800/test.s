; Atari 7800 smoke test (16 KB cartridge with .a78 header), for ca65/ld65.
;
; Expected picture: 12 color bars of 16 lines made by display list interrupts,
; the text HEMULATOR 7800 in the second bar, a white box with a red border in
; the sixth that joystick 1 moves sideways, and a tone.
;
; The cartridge is not signed, so an original BIOS does not start it.

INPTCTRL = $01
AUDC0    = $15
AUDF0    = $17
AUDV0    = $19
BACKGRND = $20
P0C2     = $22
WSYNC    = $24
P1C1     = $25
P1C2     = $26
MSTAT    = $28
DPPH     = $2C
DPPL     = $30
CHARBASE = $34
OFFSET   = $38
CTRL     = $3C
SWCHA    = $0280

BAR      = $40          ; background of the next zone
BOX      = $1800        ; display list with the box, in RAM

        .segment "HEADER"
        .byte   1, "ATARI7800"
        .res    7, 0
        .byte   "HEMULATOR TEST"
        .res    18, 0
        .byte   0, 0, $40, 0    ; 16 KB
        .byte   0, 0            ; no extra hardware
        .byte   1, 1            ; joysticks
        .byte   0               ; NTSC

        .segment "CODE"

start:  sei
        cld
        lda     #$07            ; MARIA and cartridge on, locked
        sta     INPTCTRL
        lda     #$7F            ; DMA off
        sta     CTRL
        ldx     #$FF
        txs
        lda     #0
        sta     OFFSET
        sta     BACKGRND
        sta     BAR

        ldx     #boxend-boxlist-1
copy:   lda     boxlist,x
        sta     BOX,x
        dex
        bpl     copy

        lda     #$0F            ; white text
        sta     P0C2
        sta     P1C2            ; white box
        lda     #$46            ; red border
        sta     P1C1
        lda     #>font
        sta     CHARBASE
        lda     #<dll
        sta     DPPL
        lda     #>dll
        sta     DPPH

        lda     #4              ; tone
        sta     AUDC0
        lda     #30
        sta     AUDF0
        lda     #8
        sta     AUDV0

        jsr     vblank
        lda     #$40            ; DMA on, 160 mode
        sta     CTRL

loop:   jsr     vblank
        lda     #0
        sta     BACKGRND
        lda     #$14            ; first bar
        sta     BAR
        lda     SWCHA
        bmi     noright
        inc     BOX+4
noright:
        asl     a
        bmi     noleft
        dec     BOX+4
noleft: jmp     loop

; Wait for the start of the vertical blank.
vblank: bit     MSTAT
        bmi     vblank
wait:   bit     MSTAT
        bpl     wait
        rts

; Display list interrupt: next color bar. The last one is black.
dli:    pha
        lda     BAR
        sta     WSYNC
        sta     BACKGRND
        clc
        adc     #$10
        cmp     #$D4
        bne     store
        lda     #0
store:  sta     BAR
        pla
irq:    rti

        .macro  zone lines, list
        .byte   lines, >(list), <(list)
        .endmacro

; Display list list: 25 blank lines, 192 lines, 26 blank lines
dll:    zone    $0F, blank
        zone    $08, blank
        zone    $8F, blank
        zone    $8F, textlist
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, BOX
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, blank
        zone    $8F, blank
        zone    $0F, blank

blank:  .byte   0, 0

; Text: characters (indirect mode), palette 0, x = 32
textlist:
        .byte   <text, $60, >text, 32-14, 32
        .byte   0, 0

; Box: 4 bytes of graphics, palette 1, x = 72
boxlist:
        .byte   <box, $40, >box, (1<<5) | (32-4), 72
        .byte   0, 0
boxend:

; Characters by their place in the font: HEMULATOR 7800
text:   .byte   1, 2, 3, 4, 5, 6, 7, 8, 9, 0, 10, 11, 12, 12

; Graphics: line n of a zone is in page 15 - n. A character is 4 pixels wide.
        .macro  row c0,c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11
        .byte   0, c0,c1,c2,c3,c4,c5,c6,c7,c8,c9,c10,c11
        .align  $20, 0
        .endmacro
        .macro  solid
        .byte   $6A,$AA,$AA,$A9
        .align  $100, 0
        .endmacro
        .macro  edge
        .byte   $55,$55,$55,$55
        .align  $100, 0
        .endmacro

        .segment "GRAPHICS"

font    = *
box     = * + $20

; Letters are 3 pixels: X.. = $80, .X. = $20, ..X = $08
        .define ___ $00
        .define X__ $80
        .define _X_ $20
        .define __X $08
        .define XX_ $A0
        .define X_X $88
        .define _XX $28
        .define XXX $A8

;             H    E    M    U    L    A    T    O    R    7    8    0
        row   ___, ___, ___, ___, ___, ___, ___, ___, ___, ___, ___, ___
        edge
        .repeat 8               ; lines 14-7
        row   ___, ___, ___, ___, ___, ___, ___, ___, ___, ___, ___, ___
        solid
        .endrepeat
        .repeat 2               ; lines 6-5
        row   X_X, XXX, X_X, XXX, XXX, X_X, _X_, XXX, X_X, _X_, XXX, XXX
        solid
        .endrepeat
        row   X_X, X__, X_X, X_X, X__, XXX, _X_, X_X, XX_, _X_, X_X, X_X
        solid
        row   XXX, XX_, XXX, X_X, X__, X_X, _X_, X_X, XXX, __X, XXX, X_X
        solid
        row   X_X, X__, XXX, X_X, X__, X_X, _X_, X_X, X_X, __X, X_X, X_X
        solid
        row   X_X, XXX, X_X, X_X, X__, _X_, XXX, XXX, XX_, XXX, XXX, XXX
        solid
        row   ___, ___, ___, ___, ___, ___, ___, ___, ___, ___, ___, ___
        edge

        .segment "VECTORS"
        .word   dli, start, irq

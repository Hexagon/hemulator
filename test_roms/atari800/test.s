; Test program for the Atari 400/800/XL/XE, written from scratch for Hemulator.
;
; The same code starts as a program (.xex), from a disk (.atr) and from a tape
; (.cas): it begins with the header that the OS wants on disks and tapes.
;
; The results are on the screen and at RESULTS: 0 not possible, 1 OK, 2 failed.

.include "atari.inc"

RESULTS   = $0600
TESTS     = 9
BUFFER    = $0680
SECTOR    = 400             ; test pattern: byte n is n ^ $A5
BLOCKS    = (END - HEADER + 127) / 128

ptr       = $80
index     = $82
tmp       = $83
count     = $84

.segment "CODE"

HEADER: .byte 0, BLOCKS
        .word HEADER, RETURN
        ; The OS calls this when it has loaded everything
        lda #<START
        sta DOSVEC
        lda #>START
        sta DOSVEC+1
        jmp START
RETURN: rts

START:  cld
        ldx #TESTS-1
        lda #0
@clear: sta RESULTS,x
        dex
        bpl @clear
        jsr PICTURE

        ldx #0
        stx index
@next:  lda index
        asl a
        tax
        lda ROUTINES,x
        sta ptr
        lda ROUTINES+1,x
        sta ptr+1
        jsr CALL
        ldx index
        sta RESULTS,x
        jsr SHOW
        inc index
        lda index
        cmp #TESTS
        bne @next

        ; The end: a tone, and joystick 1 moves player 0
        lda #$A0
        sta AUDC2
        lda #$48                ; about 440 Hz
        sta AUDF2
        lda #$A8
        sta AUDC2
LOOP:   lda RTCLOK+2
@wait:  cmp RTCLOK+2
        beq @wait
        lda STICK0
        and #$04
        bne :+
        dec POSITION
:       lda STICK0
        and #$08
        bne :+
        inc POSITION
:       lda POSITION
        sta HPOSP0
        jmp LOOP

CALL:   jmp (ptr)

ROUTINES:
        .word T_LINES, T_TIMER, T_RANDOM, T_PIA, T_COLLISION
        .word T_MEMORY, T_BANKS, T_READ, T_WRITE

; ----------------------------------------------------------------------------
; Each test returns its result in A

OK:     lda #1
        rts
FAILED: lda #2
        rts
NONE:   lda #0
        rts

; The highest VCOUNT agrees with the PAL register
T_LINES:
        lda #0
        sta tmp
        ldx #3
@top:   lda VCOUNT
        bne @top
@line:  lda VCOUNT
        cmp tmp
        bcc @wrap
        sta tmp
        bcs @line
@wrap:  dex
        bne @top
        ldx #130                ; 262 lines; the last value takes one cycle
        lda PAL
        and #$0E
        bne :+
        ldx #155                ; 312 lines
:       cpx tmp
        beq OK
        inx
        cpx tmp
        beq OK
        jmp FAILED

; Timer 1 at 64 kHz / 200 interrupts about 16 times in 3 frames of 262 lines
T_TIMER:
        lda #0
        sta count
        sta AUDCTL
        sta AUDC1
        lda VIMIRQ
        pha
        lda VIMIRQ+1
        pha
        lda VTIMR1
        pha
        lda VTIMR1+1
        pha
        lda #<@irq
        sta VTIMR1
        lda #>@irq
        sta VTIMR1+1
        lda #199
        sta AUDF1
        lda RTCLOK+2
@sync:  cmp RTCLOK+2
        beq @sync
        sta STIMER
        lda POKMSK
        ora #$01
        sta POKMSK
        sta IRQEN
        lda RTCLOK+2
        clc
        adc #3
@wait:  cmp RTCLOK+2
        bne @wait
        lda POKMSK
        and #$FE
        sta POKMSK
        sta IRQEN
        pla
        sta VTIMR1+1
        pla
        sta VTIMR1
        pla
        sta VIMIRQ+1
        pla
        sta VIMIRQ
        ; 3 * 262 * 114 / (28 * 200) = 16, or 19 with 312 lines
        lda count
        cmp #15
        bcc @bad
        cmp #21
        bcs @bad
        jmp OK
@bad:   jmp FAILED
@irq:   inc count
        pla
        rti

; RANDOM changes while POKEY runs, and stands still at $FF when it is reset
T_RANDOM:
        lda RANDOM
        ldx #0
@same:  cmp RANDOM
        bne @moves
        inx
        bne @same
        jmp FAILED
@moves: lda #0
        sta SKCTL
        sta WSYNC
        sta WSYNC
        lda RANDOM
        ldx SSKCTL
        stx SKCTL
        cmp #$FF
        bne @bad
        jmp OK
@bad:   jmp FAILED

; Data direction register and output register of port A
T_PIA:  lda PACTL
        pha
        and #$FB
        sta PACTL
        lda #$F0
        sta PORTA
        lda PORTA
        tay
        pla
        pha
        ora #$04
        sta PACTL
        lda #$50
        sta PORTA
        lda PORTA
        and #$F0
        tax
        lda PACTL
        and #$FB
        sta PACTL
        lda #0
        sta PORTA
        pla
        sta PACTL
        cpy #$F0
        bne @bad
        cpx #$50
        bne @bad
        jmp OK
@bad:   jmp FAILED

; Player 0 is on the text of the first line, and player 1 on the bars
T_COLLISION:
        lda RTCLOK+2
        clc
        adc #2
@wait:  cmp RTCLOK+2
        bne @wait
        sta HITCLR
        clc
        adc #2
@wait2: cmp RTCLOK+2
        bne @wait2
        lda P0PF
        and #$04
        beq @bad
        lda M0PL
        and #$02
        beq @bad
        lda P0PL
        bne @bad
        jmp OK
@bad:   jmp FAILED

; RAM below the operating system of the XL and XE
T_MEMORY:
        php
        sei
        lda #0
        sta NMIEN
        lda PORTB
        pha
        and #$FE
        sta PORTB
        lda #$5A
        sta $E000
        ldx $E000
        pla
        sta PORTB
        ldy $E000               ; the font: a space
        lda #$C0
        sta NMIEN
        plp
        cpy #0
        bne @bad
        cpx #0                  ; it was still the font
        beq @none
        cpx #$5A
        bne @bad
        jmp OK
@none:  jmp NONE
@bad:   jmp FAILED

; Four banks of the 130XE
T_BANKS:
        ldx $4000
        ldy #3
@write: jsr @select
        tya
        ora #$70
        sta $4000
        dey
        bpl @write
        lda PORTB
        ora #$10
        sta PORTB
        cpx $4000
        bne @no                 ; no extended memory
        ldy #3
@check: jsr @select
        tya
        ora #$70
        cmp $4000
        bne @fail
        dey
        bpl @check
        lda PORTB
        ora #$1C
        sta PORTB
        jmp OK
@fail:  lda PORTB
        ora #$1C
        sta PORTB
        jmp FAILED
@no:    stx $4000
        jmp NONE
@select:
        tya
        asl a
        asl a
        sta tmp
        lda PORTB
        and #$E3
        ora tmp
        sta PORTB
        rts

; Read a sector
T_READ: jsr DRIVE
        bmi NO_DISK
        lda #$52
        ldy #$40
        jsr TRANSFER
        bmi BAD_DISK
        ldx #127
@check: txa
        eor #$A5
        cmp BUFFER,x
        bne BAD_DISK
        dex
        bpl @check
        jmp OK
NO_DISK:
        jmp NONE
BAD_DISK:
        jmp FAILED

; Write a sector with what it had, and look at an error
T_WRITE:
        jsr DRIVE
        bmi NO_DISK
        ldx #127
@fill:  txa
        eor #$A5
        sta BUFFER,x
        dex
        bpl @fill
        lda #$50
        ldy #$80
        jsr TRANSFER
        bmi BAD_DISK
        lda #$52
        ldy #$40
        jsr TRANSFER
        bmi BAD_DISK
        lda BUFFER+1
        cmp #$A4
        bne BAD_DISK
        ; There is no sector 0
        lda #$52
        ldy #$40
        jsr PREPARE
        lda #0
        sta DAUX1
        sta DAUX2
        jsr SIOV
        tya                     ; an error: 139, refused by the drive
        bpl BAD_DISK
        jmp OK

DRIVE:  lda #$53
        ldy #$40
        jsr PREPARE
        lda #<DVSTAT
        sta DBUFLO
        lda #>DVSTAT
        sta DBUFHI
        lda #4
        sta DBYTLO
        jmp SIOV

TRANSFER:
        jsr PREPARE
        jmp SIOV

PREPARE:
        sta DCOMND
        sty DSTATS
        lda #$31
        sta DDEVIC
        lda #1
        sta DUNIT
        lda #<BUFFER
        sta DBUFLO
        lda #>BUFFER
        sta DBUFHI
        lda #7
        sta DTIMLO
        lda #128
        sta DBYTLO
        lda #0
        sta DBYTHI
        lda #<SECTOR
        sta DAUX1
        lda #>SECTOR
        sta DAUX2
        rts

; ----------------------------------------------------------------------------
; Show the result of test X behind its name

SHOW:   ldy RESULTS,x
        lda PLACES,x
        tax
        lda LETTERS,y
        sta TEXT,x
        rts

LETTERS: .byte $0D, $2F, $26    ; "-", "O", "F"

.define AT(n) <(((n) / 3 + 1) * 40 + ((n) .mod 3) * 13 + 11)
PLACES: .byte AT(0), AT(1), AT(2), AT(3), AT(4), AT(5), AT(6), AT(7), AT(8)

; ----------------------------------------------------------------------------
; The picture

PICTURE:
        lda #0
        sta SDMCTL
        sta DMACTL
        sta GRACTL
        ldx #0
@clear: sta PMBASE_AREA+$300,x
        sta PMBASE_AREA+$400,x
        sta PMBASE_AREA+$500,x
        inx
        bne @clear
        ; Player 0 on the first line of text, player 1 with a missile lower
        ldx #7
@p0:    lda SHAPE,x
        sta PMBASE_AREA+$400+32,x
        dex
        bpl @p0
        ldx #39
@p1:    lda #$C3
        sta PMBASE_AREA+$500+120,x
        lda #$03
        sta PMBASE_AREA+$300+130,x
        dex
        bpl @p1
        ldx #8
@color: lda COLORS,x
        sta PCOLR0,x
        dex
        bpl @color
        lda #>PMBASE_AREA
        sta PMBASE
        lda POSITION
        sta HPOSP0
        lda #100
        sta HPOSP1
        lda #101
        sta HPOSM0
        lda #0
        sta HPOSP2
        sta HPOSP3
        sta HPOSM1
        sta HPOSM2
        sta HPOSM3
        sta SIZEP0
        sta SIZEM
        lda #1
        sta SIZEP1
        lda #$21                ; players first, overlaps in a third color
        sta GPRIOR
        lda #3
        sta GRACTL
        sei
        lda #0
        sta NMIEN
        lda #<DLIST
        sta SDLSTL
        lda #>DLIST
        sta SDLSTH
        lda #<DLI
        sta VDSLST
        lda #>DLI
        sta VDSLST+1
        lda #$3E
        sta SDMCTL
        lda #$C0
        sta NMIEN
        cli
        rts

SHAPE:  .byte $18, $3C, $7E, $FF, $FF, $7E, $3C, $18
POSITION: .byte 140
;            PM0  PM1  PM2  PM3  PF0  PF1  PF2  PF3  BAK
COLORS: .byte $1A, $46, $00, $00, $28, $CA, $94, $46, $00

; The interrupts divide the screen. Each one comes at the end of a mode line.
DLI:    pha
        txa
        pha
        ldx STEP
        lda PRIORS,x
        sta WSYNC
        sta PRIOR
        lda SCROLLS,x
        sta HSCROL
        lda BACKS,x
        sta COLBK
        inx
        cpx #STEPS
        bne :+
        ldx #0
:       stx STEP
        pla
        tax
        pla
        rti

STEP:   .byte 0
STEPS   = 6
;             modes 4-7, D  9    10   11   end
PRIORS: .byte $21, $21, $61, $A1, $E1, $21
SCROLLS: .byte 5, 0, 0, 0, 0, 0
BACKS:  .byte $72, $00, $30, $00, $06, $00

.align 1024                     ; a display list cannot cross 1 KB
DLIST:  .byte $70, $70, $70
        .byte $42
        .word TEXT
        .byte $02, $02, $82
        .byte $10
        .byte $44+$10           ; mode 4 with horizontal scrolling
        .word MULTI
        .byte $00
        .byte $46               ; large text in four colors
        .word LARGE
        .byte $07
        .byte $90
        .byte $4D               ; bitmap in four colors
        .word BITS
.repeat 10
        .byte $4D
        .word BITS
.endrep
        .byte $CD
        .word BITS
.repeat 3
    .repeat 15
        .byte $4F
        .word SHADES
    .endrep
        .byte $CF
        .word SHADES
.endrep
        .byte $4E
        .word BITS
        .byte $4B
        .word BITS
        .byte $4A
        .word BITS
        .byte $49
        .word BITS
        .byte $48
        .word BITS
        .byte $41
        .word DLIST

.macro SCREEN text
    .repeat .strlen(text), i
        .if .strat(text, i) >= $60
            .byte .strat(text, i)
        .else
            .byte .strat(text, i) - $20
        .endif
    .endrep
.endmacro

TEXT:   SCREEN "  HEMULATOR ATARI 800 TEST              "
        SCREEN "  LINES    .   TIMER    .   RANDOM   .  "
        SCREEN "  PIA      .   COLLISION.   MEMORY   .  "
        SCREEN "  BANKS    .   READ     .   WRITE    .  "
MULTI:  .repeat 48, i
        .byte (i * 5 + 1) & $3F | (i & 1) << 7
        .endrep
LARGE:  .repeat 40, i
        .byte (i + $21) & $3F | (i & 3) << 6
        .endrep
BITS:   .repeat 40, i
        .byte (i * $1B + i / 8) & $FF
        .endrep
SHADES: .repeat 40, i
        .byte (i * 2 & 15) << 4 | (i * 2 + 1 & 15)
        .endrep

.align 2048
PMBASE_AREA:
END:

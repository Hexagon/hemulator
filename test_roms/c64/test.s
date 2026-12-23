; Commodore 64 smoke test: an Ultimax cartridge, which needs no system ROMs.
;
; White text on blue, 16 color bars drawn by raster interrupts, a yellow
; sprite that the joystick in port 2 moves, and a tone. The byte at RESULT
; collects what worked (see CHECK_*) and is $1F when everything did.
; Any key on the keyboard makes the border white.

VIC = $D000
SID = $D400
COLORS = $D800
CIA1 = $DC00
CIA2 = $DD00
SCREEN = $0400
SPRITE = $0C00

RESULT = $02
CHECK_RASTER = $01     ; 16 raster interrupts in a frame
CHECK_COLLISION = $02  ; the sprite touched the text
CHECK_TIMER = $04      ; timer A counts clock cycles exactly
CHECK_CHAIN = $08      ; timer B counts underflows of timer A
CHECK_SID = $10        ; oscillator 3 can be read and moves
FRAMES = $03
BAR = $04
TEMP = $05

FIRST_BAR = 100         ; raster line
BAR_HEIGHT = 8

.segment "HEADER"
    .byte "C64 CARTRIDGE   "
    .dbyt 0, $40        ; header length
    .dbyt $0100, 0      ; version, normal cartridge
    .byte 1, 0          ; EXROM high, GAME low: Ultimax
    .res 6
    .byte "HEMULATOR C64 TEST"
    .res 14
    .byte "CHIP"
    .dbyt 0, $2010      ; length with this header
    .dbyt 0, 0, $E000, $2000

.code
reset:
    sei
    cld
    ldx #$FF
    txs
    lda #$7F            ; no CIA interrupts
    sta CIA1+13
    sta CIA2+13
    lda CIA1+13
    lda CIA2+13
    lda #$03            ; VIC bank 0
    sta CIA2+2
    sta CIA2
    lda #$FF            ; port A drives the columns of the keyboard
    sta CIA1+2
    lda #0
    sta CIA1+3
    ldx #0
    txa
:   sta 0+RESULT,x
    inx
    cpx #$20
    bne :-
:   sta SCREEN,x        ; character 0 is a space
    sta SCREEN+$100,x
    sta SCREEN+$200,x
    sta SCREEN+$2E8,x
    inx
    bne :-

    ldx #TITLE_LENGTH-1
:   lda title,x
    sta SCREEN+2*40+11,x
    lda #1
    sta COLORS+2*40+11,x
    dex
    bpl :-

    ldx #62             ; the sprite is a filled block
    lda #$FF
:   sta SPRITE,x
    dex
    bpl :-
    lda #SPRITE/64
    sta SCREEN+$3F8
    lda #160
    sta VIC             ; X
    lda #60
    sta VIC+1           ; Y, over the text
    lda #7
    sta VIC+$27
    lda #1
    sta VIC+$15
    lda #6
    sta VIC+$20
    sta VIC+$21
    lda #$1C            ; screen $0400, characters at $3000: ROM at $F000
    sta VIC+$18
    lda #$C8
    sta VIC+$16

; Two reads of timer A, 8 cycles apart
    lda #$FF
    sta CIA1+4
    sta CIA1+5
    lda #$11
    sta CIA1+14
    lda CIA1+4          ; 4 cycles, the timer is read in the last one
    sta TEMP            ; 3
    lda CIA1+4          ; 4
    sec
    sbc TEMP
    cmp #<-7
    bne :+
    lda #CHECK_TIMER
    ora RESULT
    sta RESULT
:
; Timer B counts 100 underflows of timer A, one each 10 cycles
    lda #0
    sta CIA2+14
    sta CIA2+5
    lda #9
    sta CIA2+4
    lda #$FF
    sta CIA2+6
    sta CIA2+7
    lda #$51
    sta CIA2+15
    lda #$11
    sta CIA2+14
    ldx #200            ; 200 * 5 cycles
:   dex
    bne :-
    lda CIA2+6
    cmp #$FF-100
    bcc :+
    cmp #$FF-100+3
    bcs :+
    lda #CHECK_CHAIN
    ora RESULT
    sta RESULT
:
    lda #$0F            ; a tone from voice 1
    sta SID+24
    lda #$45
    sta SID
    lda #$1D
    sta SID+1
    lda #$F0
    sta SID+6
    lda #$11
    sta SID+4
    lda #$20            ; a sawtooth from voice 3 for its register
    sta SID+18
    sta SID+15
    ldy SID+27
    ldx #0
:   dex
    bne :-
    cpy SID+27
    beq :+
    lda #CHECK_SID
    ora RESULT
    sta RESULT
:
    lda #FIRST_BAR
    sta VIC+$12
    lda #$1B
    sta VIC+$11
    lda #1
    sta VIC+$1A
    sta VIC+$19
    cli
forever:
    jmp forever

irq:
    pha
    txa
    pha
    lda #1
    sta VIC+$19
    ldx BAR
    cpx #16
    beq last
    stx VIC+$21
    inx
    stx BAR
    lda VIC+$12
    clc
    adc #BAR_HEIGHT
    sta VIC+$12
    pla
    tax
    pla
    rti

last:                   ; below the bars: once in a frame
    lda #6
    sta VIC+$21
    ldx #0
    stx BAR
    lda #FIRST_BAR
    sta VIC+$12
    inc FRAMES
    lda #CHECK_RASTER
    ora RESULT
    sta RESULT
    lda VIC+$1F
    lsr
    bcc :+
    lda #CHECK_COLLISION
    ora RESULT
    sta RESULT
:
    ldx #$FF            ; no column, so that only the joystick is read
    stx CIA1
    lda CIA1
    lsr
    bcs :+
    dec VIC+1
:   lsr
    bcs :+
    inc VIC+1
:   lsr
    bcs :+
    dec VIC
:   lsr
    bcs :+
    inc VIC
:   inx                 ; all columns
    stx CIA1
    ldx #6
    lda CIA1+1
    cmp #$FF
    beq :+
    ldx #1
:   stx VIC+$20
    pla
    tax
    pla
nmi:
    rti

title: .byte 4, 3, 8, 13, 7, 1, 12, 9, 10, 0, 2, 15, 14, 0, 12, 3, 11, 12 ; HEMULATOR C64 TEST

.segment "FONT"
    .include "font.inc"

.segment "VECTORS"
    .word nmi, reset, irq

; PC Engine smoke test
;
; 256x224 pixels:
;   lines   0-127  eight bars of 32 dots: white, yellow, cyan, green, magenta, red,
;                  blue, grey
;   lines 128-159  nothing: black
;   lines 160-223  dark blue, by an interrupt at line 160. Every other tile of the lines
;                  176-183 has a white left half and a red right half
;   sprite 0       16x16 dots, orange, at (120, 136). The pad moves it, one dot per frame.
;   sprite 1       32x64 dots, green, at (32, 152), behind the background
; Sound: a square wave of 440 Hz on both sides

.setcpu "huc6280"

; `a:` is needed for the first two: they would be taken for the zero page.
VDC_SELECT = $0000
VDC_DATA   = $0002
VCE_CONTROL = $0400
VCE_INDEX  = $0402
VCE_DATA   = $0404
PSG        = $0800
PAD        = $1000
IRQ_OFF    = $1402
IRQ_TIMER  = $1403

; Video memory, in words
BAT     = $0000
TILES   = $1000
SPRITES = $2000
SATB    = $7F00

BOX_X = 120
BOX_Y = 136

.segment "ZEROPAGE"
box_x:   .res 1
box_y:   .res 1
pressed: .res 1
vblank:  .res 1

.segment "CODE"

; Set a register of the video controller.
.macro vreg number, value
        st0 #number
        st1 #<(value)
        st2 #>(value)
.endmacro

reset:  sei
        csh
        cld
        lda #$FF                ; The chips at $0000
        tam #$01
        lda #$F8                ; RAM at $2000, with the zero page and the stack
        tam #$02
        ldx #$FF
        txs
        stz IRQ_TIMER
        lda #%101               ; Only the video controller interrupts.
        sta IRQ_OFF
        lda a:VDC_SELECT          ; End an interrupt from before.

        ; Video controller: 256 dots, 224 lines
        clx
@regs:  lda registers,x
        sta a:VDC_SELECT
        lda registers + 1,x
        sta a:VDC_DATA
        lda registers + 2,x
        sta a:VDC_DATA + 1
        inx
        inx
        inx
        cpx #registers_end - registers
        bne @regs

        ; Colours
        stz VCE_CONTROL
        stz VCE_INDEX
        stz VCE_INDEX + 1
        tia colors, VCE_DATA, colors_end - colors
        lda #<$100
        sta VCE_INDEX
        lda #>$100
        sta VCE_INDEX + 1
        tia sprite_colors, VCE_DATA, sprite_colors_end - sprite_colors

        ; Tiles
        vreg 0, TILES
        st0 #2
        tia tiles, VDC_DATA, tiles_end - tiles

        ; Sprites: 16 lines of 16 dots in colour 1, ten times
        vreg 0, SPRITES
        st0 #2
        ldy #10
@sprite:
        ldx #16
@ones:  st1 #$FF
        st2 #$FF
        dex
        bne @ones
        ldx #48
@zeros: st1 #0
        st2 #0
        dex
        bne @zeros
        dey
        bne @sprite

        ; Background: 16 lines of bars, 16 lines of nothing
        vreg 0, BAT
        st0 #2
        ldy #16
@bars:  clx
@bar:   st1 #<(TILES / 16 + 1)
        txa                     ; Palette: column / 4
        asl
        asl
        and #$F0
        ora #>(TILES / 16 + 1)
        sta a:VDC_DATA + 1
        inx
        cpx #32
        bne @bar
        dey
        bne @bars
        ldy #2                  ; 512 tiles
        clx
@empty: st1 #<(TILES / 16)
        st2 #>(TILES / 16)
        dex
        bne @empty
        dey
        bne @empty
        vreg 0, BAT + 22 * 32   ; Every other tile of a line has two colours.
        st0 #2
        ldx #16
@two:   st1 #<(TILES / 16 + 2)
        st2 #>(TILES / 16 + 2)
        st1 #<(TILES / 16)
        st2 #>(TILES / 16)
        dex
        bne @two

        ; Sound: 3.58 MHz / 32 / 254 = 440 Hz
        lda #$FF                ; All on both sides
        sta PSG + 1
        ldx #5
@quiet: stx PSG                 ; All channels off
        stz PSG + 4
        stz PSG + 7
        dex
        bpl @quiet
        stz PSG + 9
        lda #31                 ; Half of the waveform high, half of it low
        ldx #16
@high:  sta PSG + 6
        dex
        bne @high
        ldx #16
@low:   stz PSG + 6
        dex
        bne @low
        lda #<254
        sta PSG + 2
        lda #>254
        sta PSG + 3
        lda #$FF
        sta PSG + 5
        lda #$9F
        sta PSG + 4

        lda #BOX_X
        sta box_x
        lda #BOX_Y
        sta box_y
        jsr write_sprites
        stz vblank
        st0 #5                  ; Picture and interrupts on
        st1 #%11001100
        st2 #0
        cli

main:   lda vblank
        beq main
        stz vblank
        jsr read_pad
        jsr move
        jsr write_sprites
        bra main

; pressed = left, down, right, up, Run, Select, II, I (1 = pressed)
read_pad:
        lda #1
        sta PAD
        lda #3
        sta PAD
        lda #1
        sta PAD
        pha                     ; The pad needs a little time.
        pla
        lda PAD
        asl
        asl
        asl
        asl
        sta pressed
        stz PAD
        pha
        pla
        lda PAD
        and #$0F
        ora pressed
        eor #$FF
        sta pressed
        rts

move:   bbr4 pressed, @right
        dec box_y
@right: bbr5 pressed, @down
        inc box_x
@down:  bbr6 pressed, @left
        inc box_y
@left:  bbr7 pressed, @end
        dec box_x
@end:   rts

; The table is copied to the video controller in the next vertical blank.
write_sprites:
        vreg 0, SATB
        st0 #2
        lda box_y               ; The picture begins at (32, 64).
        clc
        adc #64
        sta a:VDC_DATA
        cla
        adc #0
        sta a:VDC_DATA + 1
        lda box_x
        clc
        adc #32
        sta a:VDC_DATA
        cla
        adc #0
        sta a:VDC_DATA + 1
        st1 #<(SPRITES / 32)
        st2 #>(SPRITES / 32)
        st1 #$80                ; In front, 16x16, palette 0
        st2 #0
        tia behind, VDC_DATA, 8
        rts

; Interrupt of the video controller
irq:    pha
        lda a:VDC_SELECT          ; Reading ends the request.
        bit #$20
        bne @vblank
        stz VCE_INDEX           ; Line 160: dark blue
        stz VCE_INDEX + 1
        lda #3
        sta VCE_DATA
        stz VCE_DATA + 1
        pla
        rti
@vblank:
        stz VCE_INDEX           ; Black again
        stz VCE_INDEX + 1
        stz VCE_DATA
        stz VCE_DATA + 1
        lda #1
        sta vblank
        pla
        rti

timer:  stz IRQ_TIMER
nothing:
        rti

; Number and value of the registers
registers:
        .byte 5
        .word 0                 ; Everything off
        .byte 6
        .word 160 + 64          ; Interrupt at line 160
        .byte 7
        .word 0                 ; Scroll position
        .byte 8
        .word 0
        .byte 9
        .word 0                 ; 32x32 tiles
        .byte 10
        .word $0202             ; Sync, start
        .byte 11
        .word $041F             ; Display, end
        .byte 12
        .word $1702             ; The same for the lines
        .byte 13
        .word 223
        .byte 14
        .word $0C
        .byte 15
        .word $10               ; Copy the sprite table in every field.
        .byte 19
        .word SATB
registers_end:

; Green, red, blue
.macro color g, r, b
        .word g << 6 | r << 3 | b
.endmacro

; Colours 0 to 2 of eight palettes
.macro palette g, r, b
        color 0, 0, 0
        color g, r, b
        color 0, 7, 0
        .res 26, 0
.endmacro

colors: palette 7, 7, 7
        palette 7, 7, 0
        palette 7, 0, 7
        palette 7, 0, 0
        palette 0, 7, 7
        palette 0, 7, 0
        palette 0, 0, 7
        palette 3, 3, 3
colors_end:

sprite_colors:
        color 0, 0, 0
        color 4, 7, 0           ; Orange
        .res 28, 0
        color 0, 0, 0
        color 5, 1, 1           ; Green
sprite_colors_end:

; Nothing, all in colour 1, left half in colour 1 and right half in colour 2
tiles:  .res 32, 0
        .repeat 8
        .byte $FF, 0
        .endrepeat
        .res 16, 0
        .repeat 8
        .byte $F0, $0F
        .endrepeat
        .res 16, 0
tiles_end:

; Sprite 1: 32x64 dots at (32, 152), palette 1, behind the background
behind: .word 152 + 64, 32 + 32, SPRITES / 32, $3101

.segment "VECTORS"
        .word nothing           ; IRQ2, BRK
        .word irq               ; IRQ1: video controller
        .word timer
        .word nothing           ; NMI
        .word reset

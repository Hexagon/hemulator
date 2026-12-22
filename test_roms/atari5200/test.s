; Atari 5200 smoke test (8 KB cartridge), for ca65/ld65.
;
; Works without help from the BIOS, apart from its font and interrupt vectors.
;
; Expected picture: a line of white text on blue, 16 color bars drawn by a
; display list interrupt, a gold bar (player 0) that the stick of controller 1
; moves sideways, and a tone. RESULT ends up as $A5 when the collision between
; the gold bar and the text line was seen, else $EE.

HPOSP0  = $C000
P0PF    = $C004
SIZEP0  = $C008
GRAFP0  = $C00D
COLPM0  = $C012
COLPF1  = $C017
COLPF2  = $C018
COLBK   = $C01A
PRIOR   = $C01B
GRACTL  = $C01D
HITCLR  = $C01E
CONSOL  = $C01F
DMACTL  = $D400
CHACTL  = $D401
DLISTL  = $D402
DLISTH  = $D403
CHBASE  = $D409
WSYNC   = $D40A
VCOUNT  = $D40B
NMIEN   = $D40E
NMIST   = $D40F
AUDF1   = $E800
AUDC1   = $E801
AUDCTL  = $E808
POTGO   = $E80B
SKCTL   = $E80F
VDSLST  = $0206         ; BIOS vector: display list interrupt
VVBLKI  = $0202         ; BIOS vector: vertical blank interrupt

RESULT  = $3FFF
FRAMES  = $80
BAR     = $81

        .segment "CODE"

start:  sei
        cld
        ldx     #$FF
        txs
        lda     #0
        sta     NMIEN
        sta     DMACTL
        tax
clear:  sta     $00,x
        sta     $C000,x         ; GTIA
        sta     $E800,x         ; POKEY
        inx
        bne     clear

        lda     #<vbi
        sta     VVBLKI
        lda     #>vbi
        sta     VVBLKI+1
        lda     #<dli
        sta     VDSLST
        lda     #>dli
        sta     VDSLST+1

        lda     #<dlist
        sta     DLISTL
        lda     #>dlist
        sta     DLISTH
        lda     #$F8            ; BIOS font
        sta     CHBASE
        lda     #2
        sta     CHACTL
        lda     #$94            ; blue
        sta     COLPF2
        lda     #$0E            ; white
        sta     COLPF1
        lda     #$1A            ; gold
        sta     COLPM0
        lda     #$01
        sta     PRIOR
        lda     #$04            ; controller 1, sticks powered
        sta     CONSOL
        lda     #$03
        sta     SKCTL
        lda     #121            ; tone, about 260 Hz
        sta     AUDF1
        lda     #$A4
        sta     AUDC1
        lda     #$C0
        sta     NMIEN

loop:   lda     FRAMES
wait:   cmp     FRAMES
        beq     wait
        lda     FRAMES
        cmp     #1
        bne     loop
        sta     HITCLR
two:    lda     FRAMES
        cmp     #3
        bcc     two
        lda     #$EE
        ldx     P0PF
        cpx     #$04            ; only high resolution text counts, as PF2
        bne     done
        lda     #$A5
done:   sta     RESULT
        jmp     loop

; Vertical blank: display on, move the bar.
vbi:    pha
        lda     #$22
        sta     DMACTL
        lda     #0
        sta     BAR
        sta     COLBK
        lda     $E800           ; POT0
        lsr     a
        clc
        adc     #$47            ; center: $80
        sta     HPOSP0
        sta     POTGO
        lda     #$FF
        sta     GRAFP0
        inc     FRAMES
        pla
        rti

; Next color bar
dli:    pha
        lda     BAR
        ora     #$06
        sta     WSYNC
        sta     COLBK
        lda     BAR
        clc
        adc     #$10
        sta     BAR
        pla
        rti

        .align  256
dlist:  .byte   $70,$70,$70
        .byte   $42,<text,>text
        .byte   $70
        .repeat 16
        .byte   $F0
        .endrepeat
        .byte   $70
        .byte   $41,<dlist,>dlist

; 40 characters in ANTIC order (ASCII - 32)
        .macro  screen str
        .repeat .strlen(str), i
        .byte   .strat(str, i) - 32
        .endrepeat
        .endmacro
text:   screen  "       HEMULATOR ATARI 5200 TEST        "

        .segment "VECTORS"
        .res    20, 0           ; no title
        .byte   $FF, $FF        ; $BFFD = $FF: start without a title screen
        .word   start

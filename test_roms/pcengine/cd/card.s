; Stand-in for a system card: starts the program on our test disc
;
; It finds the data track, loads the program to the RAM of the CD-ROM unit and runs it.
; A red picture shows an error. None of the functions of a system card are there.

.setcpu "huc6280"
.include "cd.inc"

DISC_PROGRAM = $4000
IRQ2_HOOK = $2200

.segment "ZEROPAGE"
track:  .res 1
kind:   .res 1
pointer: .res 2

.segment "CODE"

reset:  sei
        csh
        cld
        lda #$FF                ; The chips at $0000
        tam #$01
        lda #$F8                ; RAM at $2000, with the zero page and the stack
        tam #$02
        lda #$80                ; RAM of the CD-ROM unit at $4000
        tam #$04
        ldx #$FF
        txs
        stz IRQ_TIMER
        lda #%110               ; Only the CD-ROM unit interrupts.
        sta IRQ_OFF
        lda a:VDC_SELECT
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
        stz VCE_CONTROL
        picture 0, 0, 0

        lda #2                  ; Reset the drive.
        sta CD_RESET
        stz CD_RESET
        stz CD_CONTROL
        lda #<nothing
        sta IRQ2_HOOK
        lda #>nothing
        sta IRQ2_HOOK + 1

        ; Look for the data track.
        stz track
@track: inc track
        jsr clear_command
        lda #$DE
        sta command
        lda #2
        sta command + 1
        lda track
        sta command + 2
        jsr send_command
        cmp #DATA_IN
        bne error
        jsr read_byte           ; The disc is shorter than a minute.
        jsr read_byte
        pha
        jsr read_byte
        jsr from_bcd
        sta data_track
        stz data_track + 1
        jsr read_byte           ; 4 for data
        sta kind
        jsr finish_command
        pla
        ldx kind
        beq @track

        ; Sector = (second - 2) * 75 + frame
        jsr from_bcd
        dec
        dec
        tax
        beq @load
@second:
        lda data_track
        clc
        adc #75
        sta data_track
        bcc @next
        inc data_track + 1
@next:  dex
        bne @second

@load:  lda #PROGRAM_SECTOR
        ldx #PROGRAM_SECTORS
        jsr read_sectors
        cmp #DATA_IN
        bne error
        stz pointer
        lda #>DISC_PROGRAM
        sta pointer + 1
        ldx #PROGRAM_SECTORS * 8
        cly
@byte:  jsr read_byte
        sta (pointer),y
        iny
        bne @byte
        inc pointer + 1
        dex
        bne @byte
        jsr finish_command
        bne error
        jmp DISC_PROGRAM

error:  picture 0, 7, 0
@stop:  bra @stop

; A = ten times the high digit + the low one
from_bcd:
        pha
        lsr
        lsr
        lsr
        lsr
        tax
        pla
        and #$0F
        cpx #0
        beq @done
        clc
@ten:   adc #10
        dex
        bne @ten
@done:  rts

irq2:   jmp (IRQ2_HOOK)

nothing:
        rti

; Number and value of the registers of the video controller
registers:
        .byte 0
        .word 0
        .byte 5
        .word $0080             ; Background on. The video memory is empty.
        .byte 7
        .word 0
        .byte 8
        .word 0
        .byte 9
        .word 0
        .byte 10
        .word $0202
        .byte 11
        .word $041F
        .byte 12
        .word $1702
        .byte 13
        .word 223
        .byte 14
        .word $0C
        .byte 15
        .word 0
registers_end:

.segment "VECTORS"
        .word irq2
        .word nothing
        .word nothing
        .word nothing
        .word reset

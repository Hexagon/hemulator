; What the card and the program on the disc share: addresses and the bus of the drive

VDC_SELECT = $0000
VDC_DATA   = $0002
VCE_CONTROL = $0400
VCE_INDEX  = $0402
VCE_DATA   = $0404
PAD        = $1000
IRQ_OFF    = $1402
IRQ_TIMER  = $1403

CD_BUS     = $1800
CD_DATA    = $1801
CD_CONTROL = $1802              ; Acknowledge, and the interrupts that are on
CD_IRQ     = $1803
CD_RESET   = $1804
ADPCM_ADDRESS = $1808
ADPCM_DATA = $180A
ADPCM_DMA  = $180B
ADPCM_STATUS = $180C
ADPCM_CONTROL = $180D
ADPCM_RATE = $180E

ACK        = $80
IRQ_ADPCM_END = $08

; The lines of the bus in each phase
PHASE      = $F8
COMMAND    = $D0
DATA_IN    = $C8
STATUS     = $D8
MESSAGE_IN = $F8

; Sectors of the data track
PROGRAM_SECTOR = 2
PROGRAM_SECTORS = 4
SOUND_SECTOR = PROGRAM_SECTOR + PROGRAM_SECTORS
SOUND_SECTORS = 2

.segment "ZEROPAGE"
command: .res 10
data_track: .res 2              ; First sector, low byte first
status: .res 1
pressed: .res 1

.segment "CODE"

; Set the colour of the whole picture, as green, red, blue
.macro picture g, r, b
        stz VCE_INDEX
        stz VCE_INDEX + 1
        lda #<(g << 6 | r << 3 | b)
        sta VCE_DATA
        lda #>(g << 6 | r << 3 | b)
        sta VCE_DATA + 1
.endmacro

clear_command:
        clx
@next:  stz command,x
        inx
        cpx #10
        bne @next
        rts

; Send the command. Returns the phase that follows.
send_command:
        stz CD_BUS
        clx
@wait:  lda CD_BUS
        and #PHASE
        bit #$40
        beq @wait
        cmp #COMMAND
        bne @done
        lda command,x
        inx
        sta CD_DATA
        jsr acknowledge
        bra @wait
@done:  rts

acknowledge:
        lda #ACK
        tsb CD_CONTROL
@wait:  tst #$40, CD_BUS
        bne @wait
        trb CD_CONTROL
        rts

; Wait for the next byte of the drive.
read_byte:
        tst #$40, CD_BUS
        beq read_byte
        lda CD_DATA
        pha
        jsr acknowledge
        pla
        rts

; Take the status and the message. Z is set without an error.
finish_command:
        lda CD_BUS
        and #PHASE
        cmp #STATUS
        bne finish_command
        jsr read_byte
        sta status
        jsr read_byte
        lda status
        rts

; Command to read X sectors from sector A of the data track
read_sectors:
        phx
        pha
        jsr clear_command
        lda #$08
        sta command
        pla
        clc
        adc data_track
        sta command + 3
        lda data_track + 1
        adc #0
        sta command + 2
        plx
        stx command + 4
        jmp send_command

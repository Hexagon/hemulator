; Program on the test disc, at $4000 in the RAM of the CD-ROM unit
;
; The picture has one colour: green while nothing happens, blue while the CD plays,
; yellow while sampled sound plays, red after an error.
; Pad: I plays track 1 again and again, II plays the sampled sound once, Run pauses the CD.

.setcpu "huc6280"

IRQ2_HOOK = $2200
; Where the sampled sound is in its RAM, and its size
SOUND = $1000
SOUND_SIZE = SOUND_SECTORS * 2048

.segment "CODE"
        jmp start

.include "cd.inc"

start:  lda #<sound_end
        sta IRQ2_HOOK
        lda #>sound_end
        sta IRQ2_HOOK + 1
        lda #$80                ; Reset the sampled sound.
        sta ADPCM_CONTROL
        stz ADPCM_CONTROL
        stz ADPCM_DMA

        ; The drive writes the sound to its RAM.
        lda #<SOUND
        sta ADPCM_ADDRESS
        lda #>SOUND
        sta ADPCM_ADDRESS + 1
        lda #$03
        sta ADPCM_CONTROL
        stz ADPCM_CONTROL
        lda #SOUND_SECTOR
        ldx #SOUND_SECTORS
        jsr read_sectors
        cmp #DATA_IN
        bne error
        lda #1
        sta ADPCM_DMA
        jsr finish_command
        bne error
        lda ADPCM_DMA           ; It turns itself off.
        bne error
        cli
        picture 7, 0, 0

main:   jsr read_pad
        bbs0 pressed, play_disc
        bbs1 pressed, play_sound
        bbs3 pressed, pause
        bra main

error:  picture 0, 7, 0
@stop:  bra @stop

play_disc:
        jsr clear_command
        lda #$D8                ; Go to track 1.
        sta command
        lda #1
        sta command + 2
        lda #$80
        sta command + 9
        jsr send_command
        jsr finish_command
        bne error
        lda #$D9                ; Play until track 2, and again.
        sta command
        lda #1
        sta command + 1
        lda #2
        sta command + 2
        jsr send_command
        jsr finish_command
        bne error
        picture 0, 0, 7
        bra main

pause:  jsr clear_command
        lda #$DA
        sta command
        jsr send_command
        jsr finish_command
        bne error
        picture 7, 0, 0
        bra main

play_sound:
        lda #<SOUND
        sta ADPCM_ADDRESS
        lda #>SOUND
        sta ADPCM_ADDRESS + 1
        lda #$0C
        sta ADPCM_CONTROL
        stz ADPCM_CONTROL
        lda #<SOUND_SIZE
        sta ADPCM_ADDRESS
        lda #>SOUND_SIZE
        sta ADPCM_ADDRESS + 1
        lda #$10
        sta ADPCM_CONTROL
        stz ADPCM_CONTROL
        lda #$0E                ; 16 kHz
        sta ADPCM_RATE
        picture 7, 7, 0
        lda #IRQ_ADPCM_END
        tsb CD_CONTROL
        lda #$60
        sta ADPCM_CONTROL
@held:  jsr read_pad
        bbs1 pressed, @held
        jmp main

; Interrupt at the end of the sampled sound
sound_end:
        pha
        lda #IRQ_ADPCM_END
        trb CD_CONTROL
        stz ADPCM_CONTROL
        picture 7, 0, 0
        pla
        rti

; pressed = Run, Select, II, I in the low bits (1 = pressed)
read_pad:
        lda #1
        sta PAD
        lda #3
        sta PAD
        stz PAD
        pha                     ; The pad needs a little time.
        pla
        lda PAD
        and #$0F
        eor #$0F
        sta pressed
        rts

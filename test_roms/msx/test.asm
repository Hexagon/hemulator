; MSX and MSX2 test ROM
;
; Shows eight color bars, a sprite in front of them and plays a tone. An MSX2
; draws the bars with the fill command of the V9938 in SCREEN 5, an MSX with the
; characters of SCREEN 2. Assemble with pasmo, see build.sh.

CHGMOD equ 005Fh        ; A = screen mode
WRTVDP equ 0047h        ; B = value, C = register
FILVRM equ 0056h        ; HL = address, BC = length, A = value
LDIRVM equ 005Ch        ; HL = source, DE = VRAM address, BC = length
WRTPSG equ 0093h        ; A = register, E = value
MSXVER equ 002Dh        ; 0 = MSX, 1 = MSX2
FORCLR equ 0F3E9h       ; colors: foreground, background, border

VDP    equ 99h
VDPREG equ 9Bh

    org 4000h
    db 'AB'
    dw start,0,0,0,0,0,0

start:
    ld hl,0101h         ; black background and border
    ld (FORCLR+1),hl
    ld a,(MSXVER)
    or a
    jr nz,msx2

; ---- MSX: every column of 4 characters has its own color ----
    ld a,2
    call CHGMOD
    ld hl,0             ; patterns: all dots on
    ld bc,1800h
    ld a,0FFh
    call FILVRM
    ld hl,2000h         ; colors: character n has the color of bar n/4 mod 8
    ld d,0
color:
    ld a,d
    rrca
    rrca
    and 7
    add a,2
    rlca
    rlca
    rlca
    rlca
    or 1
    ld bc,8
    push de
    call FILVRM
    pop de
    ld bc,8
    add hl,bc
    inc d
    ld a,h
    cp 38h
    jr nz,color
    ld hl,sprite
    ld de,3800h
    ld bc,8
    call LDIRVM
    ld hl,place
    ld de,1B00h
    ld bc,8
    call LDIRVM
    jr sound

; ---- MSX2: eight fill commands ----
msx2:
    ld a,5
    call CHGMOD
    di
    ld d,0              ; number of the bar
bar:
    ld a,2              ; wait for the last command
    out (VDP),a
    ld a,80h+15
    out (VDP),a
wait:
    in a,(VDP)
    rrca
    jr c,wait
    ld a,36             ; to register 36 and up
    out (VDP),a
    ld a,80h+17
    out (VDP),a
    ld a,d              ; DX = bar * 32
    rrca
    rrca
    rrca
    out (VDPREG),a
    ld hl,fill
    ld bc,0700h+VDPREG
    otir
    ld a,d              ; color of two dots
    add a,2
    ld e,a
    rlca
    rlca
    rlca
    rlca
    or e
    out (VDPREG),a
    xor a
    out (VDPREG),a
    ld a,0C0h           ; HMMV
    out (VDPREG),a
    inc d
    ld a,d
    cp 8
    jr nz,bar
    xor a               ; back to status register 0
    out (VDP),a
    ld a,80h+15
    out (VDP),a
    ei
    ld hl,sprite
    ld de,7800h
    ld bc,8
    call LDIRVM
    ld hl,7400h         ; colors of the sprite
    ld bc,16
    ld a,15
    call FILVRM
    ld hl,place
    ld de,7600h
    ld bc,8
    call LDIRVM

; ---- 440 Hz on channel A ----
sound:
    ld a,0
    ld e,0FEh
    call WRTPSG
    ld a,1
    ld e,0
    call WRTPSG
    ld a,7
    ld e,0BEh
    call WRTPSG
    ld a,8
    ld e,12
    call WRTPSG
stop:
    ei
    halt
    jr stop

fill:                   ; upper half of DX, DY, NX, NY
    db 0, 0,0, 32,0, 212,0
sprite:
    db 3Ch,7Eh,0FFh,0FFh,0FFh,0FFh,7Eh,3Ch
place:                  ; the sprite at (124, 92), and the end of the list
    db 91,124,0,15
    db 208,0,0,0

    ds 8000h-$,0FFh

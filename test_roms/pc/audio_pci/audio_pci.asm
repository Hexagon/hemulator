; Two tones at the same time from the Ensoniq AudioPCI (ES1371)
;
; The boot sector finds the card with the PCI BIOS, puts a square wave in the memory for
; each of the two outputs, and counts their interrupts:
;
;            rate    format          wave         an interrupt after
;   DAC1   22,050    8 bit, mono      441   Hz    1103 samples, count at 0600h
;   DAC2   44,100   16 bit, stereo   1102.5 Hz     441 samples, count at 0602h
;
; DAC2 is half as loud on the right. The byte `outputs` says which of them play: a test
; can change it to hear one alone, with everything else the same. It needs a 386.
;
; The registers are as in crates/core/src/es1371.rs and the PCI BIOS as in
; crates/systems/pc/src/pci.rs, which name their sources.

        cpu 386
        org 7C00h

WAVE1   equ 9000h
WAVE2   equ 0A000h
COUNT1  equ 0600h
COUNT2  equ 0602h

; Serial control: interrupts of both, DAC2 with steps of two bytes, 16 bits and stereo
SERIAL  equ 10030Ch

start:
        cli
        cld
        xor eax, eax
        mov ds, ax
        mov es, ax
        mov ss, ax
        mov sp, 7C00h
        mov [COUNT1], eax               ; both

; DAC1: 25 samples up and 25 down, twice
        mov di, WAVE1
        mov dl, 2
.wave1: mov al, 90h
        mov cx, 25
        rep stosb
        mov al, 70h
        mov cx, 25
        rep stosb
        dec dl
        jnz .wave1
; DAC2: 20 samples up and 20 down, both sides
        mov di, WAVE2
        mov ax, 1800h
        mov cx, 40
        rep stosw
        neg ax
        mov cx, 40
        rep stosw

; The card: its ports, its interrupt, and its access to the memory
        mov ax, 0B102h                  ; find a device
        mov cx, 1371h
        mov dx, 1274h
        xor si, si
        int 1Ah
        jc $
        mov ax, 0B109h                  ; read a word
        mov di, 10h
        int 1Ah
        and cl, 0FCh
        mov [ports], cx
        mov ax, 0B108h                  ; read a byte
        mov di, 3Ch
        int 1Ah
        movzx di, cl                    ; IRQ 8 to 15 are interrupts 70h to 77h
        shl di, 2
        mov word [di + (70h - 8) * 4], interrupt
        mov word [di + (70h - 8) * 4 + 2], 0
        mov ax, 0B10Bh                  ; write a word
        mov di, 04h
        mov cx, 5
        int 1Ah

        mov si, table
        mov cx, (table_end - table) / 5
.next:  movzx dx, byte [si]
        add dx, [ports]
        mov eax, [si + 1]
        add si, 5
        out dx, eax
.busy:  mov dx, [ports]                 ; until the converter has taken it
        add dx, 10h
        in eax, dx
        test eax, 1 << 23
        jnz .busy
        loop .next

        in al, 0A1h                     ; let the interrupt through, and the second
        and al, 0F1h                    ; controller
        out 0A1h, al
        in al, 21h
        and al, 0FBh
        out 21h, al
        mov dx, [ports]
        movzx eax, byte [outputs]
        out dx, eax
        sti
.sleep: hlt
        jmp .sleep

; Each output has its own bit in the status, and its interrupt goes away when it is turned
; off and on again.
interrupt:
        push eax
        push ebx
        push dx
        mov dx, [cs:ports]
        add dx, 04h
        in eax, dx
        xor ebx, ebx
        test al, 1 << 2
        jz .second
        inc word [cs:COUNT1]
        or bh, 1 << 0
.second:
        test al, 1 << 1
        jz .clear
        inc word [cs:COUNT2]
        or bh, 1 << 1
.clear: add dx, 20h - 04h
        mov eax, SERIAL
        xor eax, ebx
        out dx, eax
        mov eax, SERIAL
        out dx, eax
        mov al, 20h
        out 0A0h, al
        out 20h, al
        pop dx
        pop ebx
        pop eax
        iret

%macro  port 2
        db %1
        dd %2
%endmacro
; A word in the memory of the converter
%macro  converter 2
        port 10h, %1 << 25 | 1 << 24 | %2
%endmacro
; The rate of an output: the step is the rate / 3000 in 1/32768
%macro  rate 2
        converter %1 + 1, ((%2 << 15) / 3000 >> 15) << 10
        converter %1 + 3, (%2 << 15) / 3000 & 7FFFh
%endmacro

table:
        port 14h, 02h << 16             ; codec: all the sound at 0 dB
        port 14h, 18h << 16 | 0808h     ; and that of the controller
        rate 70h, 22050
        rate 74h, 44100
        converter 7Ch, 1000h            ; DAC1: 1.0 left and right
        converter 7Dh, 1000h
        converter 7Eh, 1000h            ; DAC2: 1.0 left, 0.5 right
        converter 7Fh, 0800h
        port 0Ch, 0Ch                   ; the page with the places in the memory
        port 30h, WAVE1
        port 34h, 100 / 4 - 1
        port 38h, WAVE2
        port 3Ch, 160 / 4 - 1
        port 24h, 1103 - 1
        port 28h, 441 - 1
        port 20h, SERIAL
table_end:

ports:  dw 0

        times 509 - ($ - $$) db 0
outputs: db 1 << 6 | 1 << 5             ; DAC1 and DAC2
        dw 0AA55h

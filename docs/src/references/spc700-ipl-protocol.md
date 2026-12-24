---
title: "SPC700 IPL Protocol"
seo_title: "SPC700 IPL Boot ROM and Upload Protocol"
description: "How the SNES uploads code to the SPC700: annotated disassembly of the 64-byte IPL ROM and the $2140-$2143 handshake step by step, with 65816 code."
parent: "CPU & Hardware References"
---

# SPC700 IPL Boot ROM and Upload Protocol

> **Not a specification.** This page documents the protocol as it runs in Hemulator. For the definition, use the sources under [References](#references).

When the SNES starts, the audio CPU (SPC700) runs a 64-byte boot ROM, the IPL (Initial Program Loader). The IPL waits for the main CPU to send a program through four I/O ports, stores it in audio RAM and jumps to it. This page explains the handshake, shows a working upload routine and annotates every instruction of the ROM.

## The Ports

Each port is two separate one-way registers: what one CPU writes, the other one reads.

| SNES (65816) | SPC700 | Written by the SNES | Written by the IPL |
|--------------|--------|---------------------|--------------------|
| $2140 | $F4 | Byte index, or a "kick" value | $AA when ready, then an echo of the value received |
| $2141 | $F5 | Data byte, or 0 / non-zero with a kick | $BB when ready |
| $2142 | $F6 | Address, low byte | - |
| $2143 | $F7 | Address, high byte | - |

## Protocol Step by Step

**1. Wait until the IPL is ready.** Read $2140 and $2141 until they contain $AA and $BB.

**2. Start the first block.**
1. Write the destination address in audio RAM to $2142/$2143.
2. Write a non-zero value to $2141 (it means "a block follows").
3. Write $CC to $2140.
4. Wait until $2140 reads $CC.

**3. Send the bytes.** For each byte, with an index that starts at 0:
1. Write the data byte to $2141.
2. Write the low 8 bits of the index to $2140. This must come last, since it is what the SPC700 waits for.
3. Wait until $2140 reads the same index.

The index wraps from $FF to $00 and the IPL moves on to the next 256-byte page by itself, so a block can be longer than 256 bytes.

**4. End the block.** Write the next address to $2142/$2143, then:
- a non-zero value to $2141 to send **another block** to that address, or
- zero to $2141 to **start the program** at that address.

Then write a kick value to $2140 and wait for its echo. The kick must be the last index plus 2 or more (up to 128 more), because the last index plus 1 would be taken as another data byte. When another block follows, the kick must not be zero either: zero is the index of its first byte.

## Upload Routine for the 65816

This routine sends one block and starts it. `A` is 8 bits wide, `X` and `Y` are 16 bits.

```asm
        ldx #$BBAA
wait:   cpx $2140           ; $2140 = $AA and $2141 = $BB?
        bne wait

        ldx #dest           ; address in audio RAM
        stx $2142
        lda #$01            ; non-zero: a block follows
        sta $2141
        lda #$CC
        sta $2140
kick:   cmp $2140           ; wait for the echo
        bne kick

        ldy #$0000
next:   lda data,y
        sta $2141           ; data first
        tya
        sta $2140           ; then the index
echo:   cmp $2140
        bne echo
        iny
        cpy #size
        bne next

        ldx #entry          ; address to start at
        stx $2142
        stz $2141           ; zero: start the program
        tya                 ; Y = size = last index + 1
        inc a               ; last index + 2
        bne go
        inc a               ; never zero
go:     sta $2140
done:   cmp $2140
        bne done
```

## The IPL ROM, Annotated

The ROM is mapped at $FFC0-$FFFF while bit 7 of the control register $F1 is set, which it is after reset. Writes to that area always go to the RAM below it.

### Start: clear memory and signal ready

```asm
$FFC0: CD EF      MOV X, #$EF
$FFC2: BD         MOV SP, X         ; stack at $01EF
$FFC3: E8 00      MOV A, #$00
$FFC5: C6         MOV (X), A        ; clear $EF down to $01
$FFC6: 1D         DEC X
$FFC7: D0 FC      BNE $FFC5
$FFC9: 8F AA F4   MOV $F4, #$AA     ; ready signature
$FFCC: 8F BB F5   MOV $F5, #$BB
$FFCF: 78 CC F4   CMP $F4, #$CC     ; wait for the first kick
$FFD2: D0 FB      BNE $FFCF
$FFD4: 2F 19      BRA $FFEF
```

The loop clears $01-$EF, so it stops below the I/O registers at $F0-$FF. It takes about 2,400 cycles, or 2.3 ms at 1.024 MHz.

### Receive a block

```asm
$FFD6: EB F4      MOV Y, $F4        ; wait for index 0
$FFD8: D0 FC      BNE $FFD6
$FFDA: 7E F4      CMP Y, $F4        ; has the expected index arrived?
$FFDC: D0 0B      BNE $FFE9
$FFDE: E4 F5      MOV A, $F5        ; yes: read the data byte
$FFE0: CB F4      MOV $F4, Y        ; echo the index
$FFE2: D7 00      MOV [$00]+Y, A    ; store at pointer ($00/$01) + Y
$FFE4: FC         INC Y
$FFE5: D0 F3      BNE $FFDA
$FFE7: AB 01      INC $01           ; Y wrapped: next page
$FFE9: 10 EF      BPL $FFDA         ; port not ahead of Y: keep waiting
$FFEB: 7E F4      CMP Y, $F4        ; read the port again to be sure
$FFED: 10 EB      BPL $FFDA
```

The end of a block is found by comparison, not by a length. `CMP Y, $F4` calculates Y minus the port. While the port still holds the previous index the result is positive and the loop continues. When the port is ahead of the expected index, the result is negative and the code falls through. The second compare covers two cases: a port that changed while it was read, and an `INC $01` that gave a page of $80 or higher.

### Next block or start

```asm
$FFEF: BA F6      MOVW YA, $F6      ; address from $2142/$2143
$FFF1: DA 00      MOVW $00, YA      ; becomes the pointer in $00/$01
$FFF3: BA F4      MOVW YA, $F4      ; A = kick value, Y = $2141
$FFF5: C4 F4      MOV $F4, A        ; echo the kick
$FFF7: DD         MOV A, Y
$FFF8: 5D         MOV X, A
$FFF9: D0 DB      BNE $FFD6         ; $2141 not zero: receive a block
$FFFB: 1F 00 00   JMP [$0000+X]     ; X = 0: jump to the address in $00/$01
$FFFE: C0 FF      reset vector = $FFC0
```

## Good to Know

- **State at entry**: A, X and Y are 0 and SP is $EF. The IPL ROM is still mapped; clear bit 7 of $F1 to read the RAM at $FFC0-$FFFF.
- **$00/$01 are in use**: the IPL keeps its pointer there, so a block cannot load data into those two bytes.
- **Speed**: the receive loop takes at least 25 SPC700 cycles per byte, so an upload cannot be faster than about 40 KB per second.
- **Uploading again later**: the program can jump to $FFC0 with the IPL ROM mapped to start the handshake from the beginning. Most sound drivers have their own transfer routine instead.

## For Emulator Developers

- Keep two sets of latches for the ports. If the SNES reads back its own writes, the handshake appears to succeed before the SPC700 has run.
- Run the SPC700 often enough while the main CPU polls $2140. A game that hangs on a black screen at start is often stuck in one of these wait loops.
- Bits 4 and 5 of $F1 clear the values that the SPC700 reads from the ports, not the ones it has written.

Hemulator runs the original IPL code on its [SPC700 core](spc700.md), together with a [65C816](65c816.md). See the [SNES status](../user/systems.md#snes-super-nintendo-entertainment-system).

## References

- [SPC700/IPL ROM - SnesLab](https://sneslab.net/wiki/SPC700/IPL_ROM)
- [Booting the SPC700 - SNESdev Wiki](https://snes.nesdev.org/wiki/Booting_the_SPC700)
- [S-SMP - SNESdev Wiki](https://snes.nesdev.org/wiki/S-SMP)
- [Anomie's SPC700 Documentation](https://github.com/gilligan/snesdev/blob/master/docs/spc700.txt)
- [Fullsnes - Nocash SNES Specs](https://www.problemkaputt.de/fullsnes.htm)

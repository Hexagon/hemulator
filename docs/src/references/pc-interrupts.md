---
title: "PC Interrupts"
seo_title: "PC BIOS and DOS Interrupt List: INT 10h, 13h, 21h"
description: "PC interrupt reference: BIOS services INT 10h, 13h, 15h, 16h and 1Ah, DOS INT 21h, IRQ vectors, the interrupt vector table and BIOS data area."
parent: "CPU & Hardware References"
---

# PC Interrupt List: BIOS, DOS and Hardware

> **Not a specification.** This page documents the interrupts as Hemulator implements them, and how much of them is implemented. For the definitions, use the sources under [References](#references).

A compact list of the interrupts that DOS programs, boot loaders and emulators use, with registers. `CF` is the carry flag; unless noted, a set CF means an error and AH holds the error code.

The lines marked **Hemulator** say what the built-in BIOS of the [PC emulator](../user/systems/pc.md) supports.

<!-- toc -->

## CPU Exceptions (INT 00h-12h)

| INT | Exception | From | Error code (protected mode) |
|-----|-----------|------|------------|
| 00h | Divide error | 8086 | No |
| 01h | Single step / debug | 8086 | No |
| 02h | Non-maskable interrupt (NMI) | 8086 | No |
| 03h | Breakpoint (`INT3`) | 8086 | No |
| 04h | Overflow (`INTO`) | 8086 | No |
| 05h | BOUND range exceeded | 80186 | No |
| 06h | Invalid opcode | 80186 | No |
| 07h | Coprocessor not available | 80186 | No |
| 08h | Double fault | 80286 | Yes (0) |
| 09h | Coprocessor segment overrun | 80286 | No |
| 0Ah | Invalid TSS | 80286 | Yes |
| 0Bh | Segment not present | 80286 | Yes |
| 0Ch | Stack fault | 80286 | Yes |
| 0Dh | General protection fault | 80286 | Yes |
| 0Eh | Page fault (address in CR2) | 80386 | Yes |
| 10h | Coprocessor error | 80286 | No |
| 11h | Alignment check | 80486 | Yes (0) |
| 12h | Machine check | Pentium | No |

Intel reserved INT 00h-1Fh for the CPU, but the IBM PC already used 05h and 08h-1Fh for other things. That is why INT 05h is both BOUND and Print Screen, and why protected-mode systems move IRQ 0-7 to other vectors.

## Hardware Interrupts (IRQ)

| IRQ | INT | Device |
|-----|-----|--------|
| 0 | 08h | Timer, 18.2 times per second; the BIOS handler then calls INT 1Ch |
| 1 | 09h | Keyboard |
| 2 | 0Ah | Cascade from the second PIC (AT) |
| 3 | 0Bh | Serial port COM2 / COM4 |
| 4 | 0Ch | Serial port COM1 / COM3 |
| 5 | 0Dh | LPT2, or the hard disk on an XT |
| 6 | 0Eh | Floppy controller |
| 7 | 0Fh | LPT1 |
| 8 | 70h | Real-time clock (AT) |
| 9 | 71h | Redirected to INT 0Ah |
| 10-11 | 72h-73h | Free |
| 12 | 74h | PS/2 mouse |
| 13 | 75h | Coprocessor |
| 14 | 76h | Primary hard disk controller |
| 15 | 77h | Secondary hard disk controller |

A handler must send an end of interrupt, `OUT 20h, 20h`, and for IRQ 8-15 also `OUT A0h, 20h`.

**Hemulator**: IRQs go through an emulated 8259 PIC pair, and the default handlers are x86 code in ROM, so programs can hook and chain them. IRQ 9 goes on to INT 0Ah only in a PC with the [MIDI card](mpu-401.md), which uses it; in the others its handler just ends the interrupt.

## INT 10h - Video

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Set video mode | AL = mode | |
| 01h | Set cursor shape | CH = start line, CL = end line | |
| 02h | Set cursor position | BH = page, DH = row, DL = column | |
| 03h | Get cursor position | BH = page | DH = row, DL = column, CH/CL = shape |
| 04h | Read light pen (not on VGA) | | AH = 1 if triggered, DH/DL = row and column, BX = x |
| 05h | Select page | AL = page | |
| 06h / 07h | Scroll up / down | AL = lines (0 = clear), BH = attribute, CH,CL = top left, DH,DL = bottom right | |
| 08h | Read character | BH = page | AL = character, AH = attribute |
| 09h | Write character and attribute | AL, BH = page, BL = attribute, CX = count | |
| 0Ah | Write character | AL, BH = page, CX = count | |
| 0Bh | Set background or CGA palette | BH = 0: BL = color; BH = 1: BL = palette | |
| 0Ch | Write pixel | AL = color, BH = page, CX = x, DX = y | |
| 0Dh | Read pixel | BH = page, CX = x, DX = y | AL = color |
| 0Eh | Teletype output | AL = character, BH = page, BL = color (graphics) | |
| 0Fh | Get video mode | | AL = mode, AH = columns, BH = page |
| 10h | Palette and DAC | AL = subfunction, see below | |
| 11h | Fonts | AL = subfunction, see below | |
| 12h | EGA/VGA configuration | BL = subfunction, see below | |
| 13h | Write string | AL = mode, BH = page, BL = attribute, CX = length, DH/DL = position, ES:BP = text | |
| 1Ah | Display combination | AL = 0 | AL = 1Ah if supported, BL = active display (08h = color VGA) |
| 1Bh | Video state | BX = 0, ES:DI = 64-byte buffer | AL = 1Bh if supported |
| 1Ch | Save or restore the video state (VGA) | AL = 0 size, 1 save, 2 restore; CX = parts, ES:BX = buffer | AL = 1Ch if supported, BX = 64-byte blocks (AL = 0) |
| 4Fh | VESA BIOS extensions | AL = subfunction, see below | AX = 004Fh if successful |

### Video modes

| AL | Mode | Adapter | Memory |
|----|------|---------|--------|
| 00h / 01h | 40×25 text | CGA | B800h |
| 02h / 03h | 80×25 text | CGA | B800h |
| 04h / 05h | 320×200, 4 colors | CGA | B800h |
| 06h | 640×200, 2 colors | CGA | B800h |
| 07h | 80×25 text, monochrome | MDA | B000h |
| 0Dh | 320×200, 16 colors | EGA | A000h |
| 0Eh | 640×200, 16 colors | EGA | A000h |
| 0Fh | 640×350, monochrome | EGA | A000h |
| 10h | 640×350, 16 colors | EGA | A000h |
| 11h | 640×480, 2 colors | VGA | A000h |
| 12h | 640×480, 16 colors | VGA | A000h |
| 13h | 320×200, 256 colors | VGA | A000h |

On the EGA and later, setting bit 7 of AL keeps the contents of the display memory.

### Palette, fonts and configuration (10h, 11h, 12h)

| AX | Function | Input | Returns |
|----|----------|-------|---------|
| 1000h | Set a palette register | BL = register, BH = value | |
| 1001h | Set the border color | BH = color | |
| 1002h | Set all palette registers | ES:DX = 16 colors and the border | |
| 1003h | Blinking or bright backgrounds | BL = 0 bright, 1 blinking | |
| 1007h | Get a palette register (VGA) | BL = register | BH = value |
| 1010h | Set a DAC color | BX = number, DH = red, CH = green, CL = blue (0-63) | |
| 1012h | Set a block of DAC colors | BX = first, CX = count, ES:DX = red, green, blue bytes | |
| 1013h | Select the DAC color page | BL = 0: BH = paging mode; BL = 1: BH = page | |
| 1015h | Get a DAC color | BL = number | DH = red, CH = green, CL = blue |
| 1017h | Get a block of DAC colors | BX = first, CX = count, ES:DX = buffer | |
| 1100h / 1110h | Load a font of your own | ES:BP = font, CX = characters, DX = first, BL = block, BH = bytes per character | |
| 1101h / 1111h | Load the 8×14 font | BL = block | |
| 1102h / 1112h | Load the 8×8 font (43 lines on EGA, 50 on VGA) | BL = block | |
| 1104h / 1114h | Load the 8×16 font (VGA) | BL = block | |
| 1130h | Get font information | BH = 0 INT 1Fh, 1 INT 43h, 2 8×14, 3 8×8, 4 8×8 from 80h, 6 8×16 | ES:BP = font, CX = bytes per character, DL = rows minus 1 |

The versions 1110h-1114h also change the number of text rows, and are called right after a mode set.

| AH = 12h, BL | Function | Input | Returns |
|----|----------|-------|---------|
| 10h | EGA information | | BH = 0 color, 1 monochrome; BL = memory (0 = 64 KB to 3 = 256 KB); CL = switches |
| 30h | Lines in text modes (VGA) | AL = 0 200, 1 350, 2 400 | AL = 12h |
| 31h | Load the palette at a mode set | AL = 0 on, 1 off | AL = 12h |
| 33h | Gray scale | AL = 0 on, 1 off | AL = 12h |
| 34h | Cursor emulation | AL = 0 on, 1 off | AL = 12h |
| 36h | Screen output | AL = 0 on, 1 off | AL = 12h |

### VESA BIOS extensions (4Fh)

All return AL = 4Fh if the function exists, and AH = 0 if it succeeded.

| AX | Function | Input | Returns |
|----|----------|-------|---------|
| 4F00h | Controller information | ES:DI = buffer (512 bytes, starting with "VBE2" for version 2.0) | "VESA", the version and the list of modes |
| 4F01h | Mode information | CX = mode, ES:DI = 256-byte buffer | Size, bits per pixel, window and frame buffer address |
| 4F02h | Set mode | BX = mode; bit 14 = linear frame buffer, bit 15 = keep the memory | |
| 4F03h | Get mode | | BX = mode |
| 4F04h | Save or restore the state | DL = 0 size, 1 save, 2 restore; CX = parts, ES:BX = buffer | BX = 64-byte blocks (DL = 0) |
| 4F05h | Memory window (bank) | BH = 0 set, 1 get; BL = window, DX = position | DX = position |
| 4F06h | Length of a line | BL = 0 set, 1 get; CX = pixels | BX = bytes, CX = pixels, DX = lines |
| 4F07h | Start of the picture | BL = 0 set, 1 get; CX = x, DX = y | CX, DX |
| 4F0Ah | Protected-mode interface (2.0) | BL = 0 | ES:DI = table, CX = length |

**VESA modes**: 100h = 640×400, 101h = 640×480, 103h = 800×600, 105h = 1024×768 and 107h = 1280×1024, all with 256 colors. 102h = 800×600, 104h = 1024×768 and 106h = 1280×1024 with 16 colors.

**Hemulator**: all of the above except 04h and 1Ch. VESA (4Fh) works with the SVGA adapter, the Voodoo3 and the GeForce 3, except 4F04h and 4F0Ah. 4F15h (DDC) is there with the GeForce 3 only, and reads block 0. Of 12h, 10h works; 30h-36h are accepted but change nothing. As on real adapters, the MDA, the Hercules and the CGA have no 10h-12h, 1Ah or 1Bh, and the EGA has no 1Ah or 1Bh. The MDA and the Hercules are always in mode 07h: a call of 00h for another mode sets that one.

## INT 11h and 12h - Equipment and Memory

| INT | Returns |
|-----|---------|
| 11h | AX = equipment word: bit 0 = floppy present, bit 1 = coprocessor, bits 2-3 = memory on the system board of a PC/XT (11 = 64 KB or more), or bit 2 = PS/2 mouse on an AT or later, bits 4-5 = initial video mode, bits 6-7 = number of floppy drives minus 1 (with or without a disk), bits 9-11 = serial ports, bits 14-15 = parallel ports |
| 12h | AX = conventional memory in KB (at most 640) |

## INT 13h - Disk

DL is the drive: 00h = A:, 01h = B:, 80h = first hard disk, 81h = second.

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Reset | DL | |
| 01h | Status of the last operation | DL | AH = status |
| 02h / 03h | Read / write sectors | AL = count, CH = cylinder (low 8 bits), CL = sector (bits 0-5) and cylinder (bits 6-7 = bits 8-9), DH = head, DL, ES:BX = buffer | AH = status, AL = sectors |
| 04h | Verify sectors | As 02h | AH = status |
| 05h | Format track | CH, DH, DL, ES:BX = address fields | |
| 08h | Drive parameters | DL | CH/CL = last cylinder and sector, DH = last head, DL = number of drives; floppies: BL = drive type, ES:DI = parameter table |
| 09h | Set up the controller for the drive | DL = 80h or 81h | |
| 0Ch | Seek (hard disk) | CH, CL, DH, DL | |
| 0Dh | Reset the hard disks | DL | |
| 10h / 11h | Drive ready? / recalibrate | DL | |
| 15h | Disk type | DL | AH = 0 none, 1 floppy, 2 floppy with change line, 3 hard disk (CX:DX = sectors) |
| 16h | Disk changed? | DL | AH = 0 no, 6 yes |
| 17h / 18h | Set the disk / media type before formatting | AL = type (17h); CH, CL = last cylinder and sector (18h) | ES:DI = parameter table (18h) |
| 41h | Check for extensions | BX = 55AAh, DL | BX = AA55h, CX = features |
| 42h / 43h | Extended read / write (LBA) | DL, DS:SI = address packet | |
| 44h / 47h | Extended verify / seek | DL, DS:SI = address packet | |
| 48h | Extended drive parameters | DL, DS:SI = buffer, first word = its size (1Ah or more) | Cylinders, heads and sectors (dwords at 04h, 08h, 0Ch), all sectors (qword at 10h), bytes per sector (word at 18h) |
| 4Bh | Bootable CD | AL = 0 end emulation, 1 status; DL, DS:SI = packet | |

**Disk address packet** for 42h and 43h:

| Offset | Size | Contents |
|--------|------|----------|
| 00h | Byte | Size of the packet, 10h |
| 01h | Byte | 0 |
| 02h | Word | Number of sectors |
| 04h | Dword | Buffer, as offset and segment |
| 08h | Qword | First sector (LBA) |

**Floppy drive types** (BL from 08h): 01h = 360 KB, 02h = 1.2 MB, 03h = 720 KB, 04h = 1.44 MB, 06h = 2.88 MB.

**Status codes** in AH:

| AH | Meaning |
|----|---------|
| 00h | No error |
| 01h | Invalid function or parameter |
| 02h | Address mark not found |
| 03h | Write-protected |
| 04h | Sector not found |
| 05h | Reset failed (hard disk) |
| 06h | Disk changed |
| 08h | DMA overrun |
| 09h | DMA across a 64 KB boundary |
| 0Ah / 0Bh | Bad sector / bad track (hard disk) |
| 0Ch | Media type not found |
| 10h | CRC or ECC error |
| 11h | Data corrected by ECC (hard disk) |
| 20h | Controller failed |
| 40h | Seek failed |
| 80h | Timeout, drive not ready |
| AAh | Drive not ready (hard disk) |
| BBh | Undefined error (hard disk) |
| CCh | Write fault (hard disk) |

Floppy drives need time to start: on an error, reset with 00h and try again, at least three times.

**Windows 95 and 98 and the floppy drives**: their floppy driver has to know which drive of the controller a BIOS drive is. It writes a sector with 03h for each BIOS drive, watches port 3F2h, and ends the call when the BIOS turns on a motor. So the BIOS has to write the drive and its motor bit to the port before it changes the disk. If it never does, Windows uses the floppy drives through the BIOS ("MS-DOS compatibility mode"). The equipment word, 08h and byte 10h of the CMOS memory have to agree on the number of drives, or Windows gives a floppy drive the wrong letter.

**CHS to LBA**: `LBA = (cylinder × heads + head) × sectors per track + sector − 1`. Sectors count from 1, cylinders and heads from 0.

**Hemulator**: all of the above except 09h-11h, for floppies and two hard disks (80h and 81h). A PC that started from a disk image on a CD has that image as 00h or 80h, write-protected, and the real drives have the next numbers until 4Bh ends it. 05h succeeds for floppies but does not erase anything. The machine types XT and AT have no functions from 41h.

## INT 14h - Serial Port

DX is the port (0 = COM1).

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Initialize | AL = speed, parity, stop bits, length | AH = line status, AL = modem status |
| 01h | Send | AL = character | AH = status (bit 7 = timeout) |
| 02h | Receive | | AL = character, AH = status |
| 03h | Status | | AH = line status, AL = modem status |
| 04h / 05h | Extended initialize / modem control (PS/2) | | |

| Bits | Setup (AL for 00h) |
|------|--------------------|
| 7-5 | Speed: 0 = 110, 1 = 150, 2 = 300, 3 = 600, 4 = 1200, 5 = 2400, 6 = 4800, 7 = 9600 |
| 4-3 | Parity: 0 or 2 = none, 1 = odd, 3 = even |
| 2 | Stop bits: 0 = one, 1 = two |
| 1-0 | Data bits: 2 = 7, 3 = 8 |

| Bit | Line status (AH) | Modem status (AL) |
|-----|------------------|-------------------|
| 7 | Timeout | Carrier detect |
| 6 | Transmitter empty | Ring |
| 5 | Ready for the next character | Data set ready |
| 4 | Break | Clear to send |
| 3 | Framing error | Carrier detect changed |
| 2 | Parity error | Ring ended |
| 1 | Overrun | Data set ready changed |
| 0 | Character received | Clear to send changed |

**Hemulator**: 00h-03h, on emulated 16550A UARTs.

## INT 15h - System Services

| AH / AX | Function | Input | Returns |
|---------|----------|-------|---------|
| 24h | A20 gate | AL = 0 off, 1 on, 2 status, 3 support | |
| 4Fh | Keyboard intercept, called by INT 09h | AL = scan code, CF set | CF clear = ignore the key |
| 53h | Power management (APM) | AL = subfunction: 00h check, 01h-03h connect (real mode, 16 or 32 bits), 04h disconnect, 05h idle, 07h set the power state (BX = 1, CX = 3: off), 0Ah battery, 0Bh event, 0Eh version of the driver | 5300h: AH/AL = version, BX = "PM" |
| 83h | Set a flag after a time | AL = 0 start, 1 cancel; CX:DX = microseconds, ES:BX = byte that gets bit 7 set | |
| 84h | Joystick | DX = 0 buttons, 1 positions | AL bits 4-7 = buttons; AX, BX = first stick, CX, DX = second |
| 85h | SysRq key, called by INT 09h | AL = 0 pressed, 1 released | |
| 86h | Wait | CX:DX = microseconds | |
| 87h | Copy extended memory | CX = words, ES:SI = descriptor table | |
| 88h | Extended memory size | | AX = KB above 1 MB |
| 89h | Switch to protected mode | BL, BH = first vectors for IRQ 0 and 8, ES:SI = descriptor table | |
| 90h / 91h | Device busy / finished, for multitasking systems to hook | AL = device | |
| C0h | System configuration | | ES:BX = table with model and features |
| C1h | Extended BIOS data area | | ES = segment |
| C2h | PS/2 mouse | AL = subfunction | |
| E801h | Memory above 1 MB | | AX/CX = KB between 1 and 16 MB, BX/DX = 64 KB blocks above 16 MB |
| E820h | Memory map | EAX = E820h, EDX = "SMAP", EBX = 0 first time, ECX = buffer size, ES:DI = buffer | EAX = "SMAP", EBX = value for the next call (0 = last), ECX = bytes |

An E820h entry is a 64-bit base, a 64-bit length and a 32-bit type (1 = usable, 2 = reserved).

**Hemulator**: 24h, 4Fh, 83h, 84h, 85h, 86h, 87h, 88h, 90h, 91h, C0h, E801h and E820h. The motherboards with PCI also have 53h (APM 1.2) and C1h, and C2h with a PS/2 mouse. E820h needs a 386 or later. The IBM XT has none of them, and AT not E801h and E820h: they answer AH = 86h with CF set. Without a PS/2 mouse, C2h answers the same, and the mouse is a serial one on COM1.

## INT 16h - Keyboard

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h / 10h | Wait for a key | | AH = scan code, AL = ASCII |
| 01h / 11h | Is a key waiting? | | ZF set = no; else AX = key, left in the buffer |
| 02h / 12h | Shift state | | AL = flags (12h: more flags in AH) |
| 03h | Set repeat rate | AL = 5, BH = delay, BL = rate | |
| 05h | Put a key in the buffer | CH = scan code, CL = ASCII | AL = 0 if stored, 1 if full |
| 09h | Supported functions | | AL = flags |
| 0Ah | Keyboard ID | | BX = ID |

10h-12h are the versions for keyboards with 101 keys or more: they also return F11, F12 and the separate cursor keys.

| Bit | AL (02h and 12h, also at 0040:0017) | AH (12h only) |
|-----|-------------------------------------|---------------|
| 7 | Insert on | SysRq held |
| 6 | Caps Lock on | Caps Lock held |
| 5 | Num Lock on | Num Lock held |
| 4 | Scroll Lock on | Scroll Lock held |
| 3 | Alt held | Right Alt held |
| 2 | Ctrl held | Right Ctrl held |
| 1 | Left Shift held | Left Alt held |
| 0 | Right Shift held | Left Ctrl held |

**Hemulator**: all of the above, but only 00h-02h with the IBM XT. 03h is accepted, but the repeat rate is that of the host.

## INT 17h, 18h and 19h - Printer and Boot

| INT | Function |
|-----|----------|
| 17h | Printer: AH = 0 print AL, 1 initialize, 2 status; DX = port. Status in AH |
| 18h | Called when nothing can be booted; started BASIC in ROM on IBM machines |
| 19h | Load the boot sector to 0000:7C00 and jump to it, with DL = boot drive |

**Printer status**: bit 7 = ready, 6 = acknowledge, 5 = out of paper, 4 = selected, 3 = error, 0 = timeout.

**Hemulator**: 17h prints on LPT1, the only port with a printer. 18h returns to the caller.

## INT 1Ah - Time and Date

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Get tick count | | CX:DX = ticks since midnight, AL ≠ 0 if midnight has passed |
| 01h | Set tick count | CX:DX | |
| 02h / 03h | Get / set the clock | CH = hours, CL = minutes, DH = seconds (BCD) | The same registers |
| 04h / 05h | Get / set the date | CH = century, CL = year, DH = month, DL = day (BCD) | The same registers |
| 06h | Set the alarm, which calls INT 4Ah every day | CH, CL, DH (BCD) | CF set if there is one already |
| 07h | Remove the alarm | | |
| B1h | PCI BIOS | AL = 01h check, 02h find a device, 03h find a class, 06h start a special cycle, 08h-0Ah read, 0Bh-0Dh write configuration, 0Eh interrupt routing, 0Fh choose an interrupt | 01h: EDX = "PCI ", BX = version |

A day has 1,573,040 (1800B0h) ticks.

**Hemulator**: 00h-07h, and B1h (01h-03h and 08h-0Dh) on machines with PCI. The motherboards with PCI also have 06h, 0Eh and 0Fh. Others answer that there is no PCI bus. The IBM XT has only 00h and 01h, and returns from the rest with nothing changed.

## INT 20h-2Fh - DOS

These belong to DOS, not to the BIOS. File and memory functions set CF on an error, with the code in AX. Names end with a zero byte.

### INT 21h: console

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 01h | Read a key with echo | | AL |
| 02h | Print a character | DL | |
| 06h | Direct input and output | DL = character, or FFh to read | FFh: ZF set = no key, else AL |
| 07h / 08h | Read a key without echo (08h checks Ctrl-C) | | AL |
| 09h | Print a string | DS:DX = text ending with `$` | |
| 0Ah | Read a line | DS:DX = buffer, first byte = size | Second byte = length, then the text |
| 0Bh | Is a key waiting? | | AL = 0 no, FFh yes |
| 0Ch | Empty the buffer, then read | AL = 01h, 06h, 07h, 08h or 0Ah | As that function |

### INT 21h: files

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 3Ch | Create file, or empty it | CX = attributes, DS:DX = name | AX = handle |
| 3Dh | Open file | AL = 0 read, 1 write, 2 both; bits 4-6 = sharing; DS:DX = name | AX = handle |
| 3Eh | Close file | BX = handle | |
| 3Fh / 40h | Read / write (writing 0 bytes cuts the file off) | BX = handle, CX = bytes, DS:DX = buffer | AX = bytes |
| 41h | Delete file | DS:DX = name | |
| 42h | Seek | AL = 0 start, 1 current, 2 end; BX, CX:DX = offset | DX:AX = position |
| 43h | File attributes | AL = 0 get, 1 set; CX = attributes, DS:DX = name | CX |
| 44h | Device control (IOCTL) | AL = subfunction (00h = information), BX = handle | 4400h: DX, bit 7 set = device, not a file |
| 45h / 46h | Copy a handle / to a given handle | BX = handle, CX = the other handle (46h) | AX = new handle (45h) |
| 56h | Rename or move file | DS:DX = old name, ES:DI = new name | |
| 57h | Date and time of a file | AL = 0 get, 1 set; BX = handle, CX = time, DX = date (1) | CX = time, DX = date |
| 5Ah / 5Bh | Create a temporary file / a file that must be new | CX = attributes, DS:DX = path (5Ah: ending with `\`, and 13 bytes free) or name | AX = handle |
| 5Ch | Lock / unlock a part of a file | AL = 0 / 1, BX = handle, CX:DX = start, SI:DI = length | |
| 68h | Write the buffers of a file to disk | BX = handle | |
| 6Ch | Open or create (DOS 4) | AL = 0, BX = mode, CX = attributes, DX = action, DS:SI = name | AX = handle, CX = action taken |

**Standard handles**: 0 = input, 1 = output, 2 = error, 3 = AUX, 4 = PRN.

**Attributes**: bit 0 = read-only, 1 = hidden, 2 = system, 3 = volume label, 4 = directory, 5 = archive.

**Time**: bits 11-15 = hours, 5-10 = minutes, 0-4 = seconds / 2. **Date**: bits 9-15 = year − 1980, 5-8 = month, 0-4 = day.

### INT 21h: drives, directories and searching

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 0Eh | Select drive | DL (0 = A:) | AL = number of drive letters |
| 19h | Current drive | | AL (0 = A:) |
| 1Ah / 2Fh | Set / get the disk transfer area (DTA) | DS:DX (1Ah) | ES:BX (2Fh) |
| 36h | Free disk space | DL (0 = current, 1 = A:) | AX = sectors per cluster (FFFFh = no such drive), BX = free clusters, CX = bytes per sector, DX = clusters |
| 39h / 3Ah / 3Bh | Create / remove / change directory | DS:DX = path | |
| 47h | Current directory | DL (0 = current, 1 = A:), DS:SI = 64-byte buffer | The path, without drive and first `\` |
| 4Eh | Find first file | CX = attributes, DS:DX = pattern | Result in the DTA |
| 4Fh | Find next file | | Result in the DTA |
| 60h | Full name of a path | DS:SI = path, ES:DI = 128-byte buffer | |

**Search result in the DTA**: 15h = attributes (byte), 16h = time, 18h = date (words), 1Ah = size (dword), 1Eh = name (13 bytes). The first 15h bytes are for 4Fh, so leave them as they are. The DTA is at offset 80h in the PSP, over the command line, until 1Ah moves it.

### INT 21h: programs and memory

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 31h | Stay resident (TSR) | AL = exit code, DX = paragraphs to keep | |
| 48h | Allocate memory | BX = paragraphs | AX = segment; on an error BX = largest free block |
| 49h | Free memory | ES = segment | |
| 4Ah | Resize memory block | BX = paragraphs, ES = segment | On an error BX = largest possible |
| 4Bh | Run a program | AL = 0 run, 1 load only, 3 overlay; DS:DX = name, ES:BX = parameters | |
| 4Ch | Exit | AL = exit code | |
| 4Dh | Exit code of the last program | | AL = code, AH = 0 normal, 1 Ctrl-C, 2 critical error, 3 resident |
| 50h / 62h | Set / get the PSP | BX = segment (50h) | BX = segment (62h) |
| 58h | Allocation strategy | AL = 0 get, 1 set, 2 / 3 get / set the link to upper memory; BX | AX (AL for 2) |

### INT 21h: system

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 25h / 35h | Set / get interrupt vector | AL = number, DS:DX = handler (25h) | ES:BX (35h) |
| 2Ah / 2Bh | Get / set date | CX = year, DH = month, DL = day (2Bh) | 2Ah: the same registers, AL = weekday (0 = Sunday); 2Bh: AL = 0 or FFh |
| 2Ch / 2Dh | Get / set time | CH = hours, CL = minutes, DH = seconds, DL = 1/100 (2Dh) | 2Ch: the same registers; 2Dh: AL = 0 or FFh |
| 30h | DOS version | | AL = major, AH = minor |
| 33h | Ctrl-C check | AL = 0 get, 1 set; DL = 0 off, 1 on | DL |
| 34h | Address of the InDOS flag | | ES:BX; not 0 = DOS is busy |
| 38h | Country information | AL = 0, DS:DX = 34-byte buffer | BX = country |
| 52h | Internal list of lists | | ES:BX |
| 59h | Details of the last error | BX = 0 | AX = code, BH = class, BL = what to do, CH = where; also changes other registers |
| 67h | Number of handles for the program | BX | |

### DOS error codes

| AX | Meaning | AX | Meaning |
|----|---------|----|---------|
| 01h | Invalid function | 10h | Cannot remove the current directory |
| 02h | File not found | 11h | Not the same drive |
| 03h | Path not found | 12h | No more files |
| 04h | Too many open files | 13h | Write-protected |
| 05h | Access denied | 14h | Unknown drive |
| 06h | Invalid handle | 15h | Drive not ready |
| 07h | Memory blocks destroyed | 17h | CRC error |
| 08h | Not enough memory | 19h | Seek error |
| 09h | Invalid memory block | 1Bh | Sector not found |
| 0Ah | Invalid environment | 1Ch | Printer out of paper |
| 0Bh | Invalid format | 1Fh | General failure |
| 0Ch | Invalid access code | 20h | Sharing violation |
| 0Dh | Invalid data | 21h | Lock violation |
| 0Fh | Invalid drive | 50h | File exists |

### Program segment prefix (PSP)

DOS puts these 256 bytes in front of every program. DS and ES point to them at the start.

| Offset | Contents |
|--------|----------|
| 00h | `INT 20h` |
| 02h | Segment after the memory of the program (word) |
| 0Ah / 0Eh / 12h | Saved INT 22h, 23h and 24h vectors |
| 16h | PSP of the parent (word) |
| 18h | Handle table (20 bytes) |
| 2Ch | Segment of the environment (word) |
| 5Ch / 6Ch | File control blocks from the first two parameters |
| 80h | Length of the command line (byte), then the text and 0Dh |

### Other DOS interrupts

| INT | Function |
|-----|----------|
| 20h | Exit (COM programs) |
| 22h-24h | Exit address, Ctrl-Break handler, critical error handler |
| 25h / 26h | Absolute disk read / write |
| 27h | Stay resident (old form) |
| 28h | DOS is idle |
| 29h | Fast console output of AL |
| 2Fh | Multiplex: AX = 1600h Windows check, 1680h give up the time slice, 1687h DPMI check (AX = 0, entry point in ES:DI), 4300h XMS check (AL = 80h), 4310h XMS entry point in ES:BX |

**Hemulator**: boot a real DOS for these. If none is loaded, a small built-in set lets simple COM and EXE programs run: console functions, memory blocks and standard handles, but no files.

## INT 31h - DPMI

For protected-mode programs, once they have switched with the entry point from INT 2Fh, AX = 1687h. CF is set on an error. 32-bit programs use EDI and EDX for the offsets.

| AX | Function | Input | Returns |
|----|----------|-------|---------|
| 0000h | Allocate descriptors | CX = count | AX = first selector |
| 0001h | Free a descriptor | BX = selector | |
| 0002h | Descriptor for a real-mode segment | BX = segment | AX = selector |
| 0006h / 0007h | Get / set the base | BX = selector, CX:DX = base (0007h) | CX:DX (0006h) |
| 0008h | Set the limit | BX = selector, CX:DX = limit | |
| 0009h | Set the access rights | BX = selector, CX = rights | |
| 000Bh / 000Ch | Get / set a whole descriptor | BX = selector, ES:DI = 8 bytes | |
| 0100h / 0101h | Allocate / free DOS memory | BX = paragraphs (0100h), DX = selector (0101h) | AX = segment, DX = selector (0100h) |
| 0200h / 0201h | Get / set a real-mode vector | BL = number, CX:DX = handler (0201h) | CX:DX (0200h) |
| 0204h / 0205h | Get / set a protected-mode vector | BL = number, CX:DX = handler (0205h) | CX:DX (0204h) |
| 0300h | Call a real-mode interrupt | BL = number, BH = 0, CX = words of stack to copy, ES:DI = registers | The registers |
| 0301h | Call a real-mode procedure | BH = 0, CX, ES:DI as above | The registers |
| 0400h | Version | | AH/AL = version, BX = flags, CL = CPU (3 = 80386) |
| 0500h | Free memory | ES:DI = 48-byte buffer | |
| 0501h | Allocate memory | BX:CX = bytes | BX:CX = address, SI:DI = handle |
| 0502h / 0503h | Free / resize memory | SI:DI = handle, BX:CX = bytes (0503h) | As 0501h (0503h) |
| 0800h | Map physical memory | BX:CX = address, SI:DI = size | BX:CX = linear address |

**Hemulator**: the BIOS has no usable DPMI host. Programs need one that runs in DOS or Windows.

## INT 33h - Mouse Driver

| AX | Function | Input | Returns |
|----|----------|-------|---------|
| 0000h | Reset | | AX = FFFFh if installed, BX = buttons |
| 0001h / 0002h | Show / hide pointer | | |
| 0003h | Position and buttons | | BX = buttons, CX = x, DX = y |
| 0004h | Set position | CX = x, DX = y | |
| 0005h / 0006h | Button pressed / released | BX = button | AX = state, BX = count, CX, DX |
| 0007h / 0008h | Horizontal / vertical limits | CX = min, DX = max | |
| 0009h | Pointer shape in graphics modes | BX, CX = hot spot, ES:DX = masks (64 bytes) | |
| 000Ah | Pointer in text modes | BX = 0: CX, DX = masks; BX = 1: CX, DX = first and last line | |
| 000Bh | Movement since last call | | CX, DX = mickeys |
| 000Ch | Install a handler | CX = event mask, ES:DX = handler | |
| 000Fh | Speed | CX, DX = mickeys per 8 pixels (normally 8 and 16) | |
| 0010h | Hide the pointer in an area | CX, DX = top left, SI, DI = bottom right | |
| 0014h | Exchange the handler | As 000Ch | The old mask and handler |
| 0015h-0017h | Size of the state / save / restore | ES:DX = buffer | BX = bytes (0015h) |
| 001Ah / 001Bh | Set / get sensitivity | BX, CX = speed, DX = threshold | The same registers |
| 0021h | Reset the driver only | | As 0000h |
| 0024h | Version and type | BX = 0 | BH/BL = version, CH = type (2 = serial, 4 = PS/2), CL = IRQ |

**Buttons**: bit 0 = left, 1 = right, 2 = middle. **Event mask**: bit 0 = moved, 1 / 2 = left pressed / released, 3 / 4 = right, 5 / 6 = middle.

**Hemulator**: a built-in driver supports 0000h-0008h, 000Fh and 0024h. Load a DOS mouse driver for the rest.

## INT 67h - Expanded Memory (EMS)

Provided by a driver such as EMM386. Memory is handled in pages of 16 KB, which are shown in a 64 KB page frame below 1 MB. All functions return a status in AH: 00h = success, 80h = internal error, 83h = invalid handle, 84h = unknown function, 85h = no more handles, 87h / 88h = not enough pages in total / free, 8Ah / 8Bh = invalid logical / physical page.

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 40h | Status | | AH |
| 41h | Page frame | | BX = segment |
| 42h | Number of pages | | BX = free, DX = total |
| 43h | Allocate | BX = pages | DX = handle |
| 44h | Map a page | AL = physical page (0-3), BX = logical page (FFFFh = none), DX = handle | |
| 45h | Free | DX = handle | |
| 46h | Version | | AL (BCD, 40h = 4.0) |
| 4Bh | Number of handles | | BX |
| 4Ch | Pages of a handle | DX = handle | BX |
| DE00h (AX) | VCPI check | | AH = 0 if present, BX = version |

To check for a driver, open the file `EMMXXXX0`, or compare the 8 bytes at offset 0Ah in the segment of the INT 67h vector with that name.

**Hemulator**: not in the BIOS. EMM386 provides it on an 80386 or later.

## Vectors That Are Pointers or Hooks

| INT | Contents |
|-----|----------|
| 1Bh | Ctrl-Break handler |
| 1Ch | Called on every timer tick, for programs to hook |
| 1Dh | Pointer to the video parameter table |
| 1Eh | Pointer to the diskette parameter table |
| 1Fh | Pointer to the 8×8 font for characters 80h-FFh |
| 40h | The floppy INT 13h, when a hard disk BIOS has taken over INT 13h |
| 41h / 46h | Pointers to the parameters of hard disk 0 / 1. **Hemulator**: when the hard disks are mounted |
| 43h | Pointer to the font of the graphics modes (EGA and later) |
| 4Ah | Called when the real-time clock alarm goes off |

## Interrupt Vector Table

In real mode the table is at 0000:0000. Each entry is 4 bytes, offset first, so INT n is at address n × 4.

```
0000:0000  INT 00h  Divide error
0000:0004  INT 01h  Single step exception
0000:0008  INT 02h  NMI
0000:000C  INT 03h  Breakpoint
0000:0010  INT 04h  Overflow exception
0000:0014  INT 05h  BOUND exception / Print screen
...
0000:0020  INT 08h  IRQ0 Timer tick
0000:0024  INT 09h  IRQ1 Keyboard
0000:0028  INT 0Ah  IRQ2 Cascade
0000:002C  INT 0Bh  IRQ3 Serial COM2/4
0000:0030  INT 0Ch  IRQ4 Serial COM1/3
0000:0034  INT 0Dh  IRQ5 LPT2/HDD
0000:0038  INT 0Eh  IRQ6 Floppy
0000:003C  INT 0Fh  IRQ7 LPT1
0000:0040  INT 10h  Video BIOS
0000:0044  INT 11h  Equipment list
0000:0048  INT 12h  Memory size
0000:004C  INT 13h  Disk BIOS
0000:0050  INT 14h  Serial port
0000:0054  INT 15h  System services
0000:0058  INT 16h  Keyboard BIOS
0000:005C  INT 17h  Printer
0000:0060  INT 18h  Boot failure
0000:0064  INT 19h  Bootstrap
0000:0068  INT 1Ah  Time of day
0000:006C  INT 1Bh  Ctrl-Break
0000:0070  INT 1Ch  Timer tick user
0000:0074  INT 1Dh  Video params pointer
0000:0078  INT 1Eh  Disk params pointer
0000:007C  INT 1Fh  Graphics chars pointer
0000:0080  INT 20h  DOS terminate
0000:0084  INT 21h  DOS API
...
0000:01C0  INT 70h  IRQ8 RTC (AT+)
0000:01C4  INT 71h  IRQ9 Redirect
0000:01C8  INT 72h  IRQ10 Free
0000:01CC  INT 73h  IRQ11 Free
0000:01D0  INT 74h  IRQ12 Mouse
0000:01D4  INT 75h  IRQ13 Math coproc
0000:01D8  INT 76h  IRQ14 Primary HDD controller
0000:01DC  INT 77h  IRQ15 Secondary HDD controller
```

## BIOS Data Area

The BIOS keeps its variables in segment 0040h:

```
0040:0000  COM port addresses (4 words)
0040:0008  LPT port addresses (3 words)
0040:000E  Segment of the extended BIOS data area
0040:0010  Equipment word (INT 11h)
0040:0013  Conventional memory in KB (INT 12h)
0040:0017  Shift and lock state (2 bytes)
0040:0019  Character being typed with Alt and the keypad
0040:001A  Keyboard buffer head pointer
0040:001C  Keyboard buffer tail pointer
0040:001E  Keyboard buffer (32 bytes)
0040:003E  Floppy recalibration status
0040:003F  Floppy motor status
0040:0040  Floppy motor timeout
0040:0041  Floppy status of the last operation
0040:0042  Status bytes of the disk controller (7 bytes)
0040:0049  Video mode
0040:004A  Number of columns (word)
0040:004C  Size of a video page in bytes (word)
0040:004E  Offset of the active page (word)
0040:0050  Cursor positions for 8 pages (16 bytes)
0040:0060  Cursor shape (word)
0040:0062  Active page
0040:0063  CRT controller port (word: 3B4h or 3D4h)
0040:0065  CGA mode register
0040:0066  CGA palette register
0040:0067  Where to continue after a CPU reset (offset and segment)
0040:006C  Timer ticks since midnight (4 bytes)
0040:0070  Midnight flag
0040:0071  Ctrl-Break flag
0040:0072  1234h = warm boot (word)
0040:0074  Hard disk status of the last operation
0040:0075  Number of hard disks
0040:0078  LPT timeouts (4 bytes)
0040:007C  COM timeouts (4 bytes)
0040:0080  Keyboard buffer start (word)
0040:0082  Keyboard buffer end (word)
0040:0084  Text rows minus 1 (EGA and later)
0040:0085  Character height (word, EGA and later)
0040:0087  Video control flags (EGA and later)
0040:0088  Video switches (EGA and later)
0040:0089  Video options (VGA)
0040:008B  Floppy data rate (AT)
0040:0090  Floppy media state, A: and B: (2 bytes, AT)
0040:0094  Current track, A: and B: (2 bytes, AT)
0040:0096  Keyboard state: right Alt and Ctrl, E0h and E1h prefixes
0040:0097  Keyboard LEDs
0040:0098  Address of the flag for INT 15h, AH = 83h (4 bytes)
0040:009C  Time left for it in microseconds (4 bytes)
0040:00A0  Wait in progress
0040:00A8  Pointer to the video parameter tables (4 bytes, EGA and later)
```

## PC Model Byte

The byte at F000:FFFE identifies the type of machine:

| Value | Machine |
|-------|---------|
| FFh | IBM PC |
| FEh | PC/XT |
| FDh | PCjr |
| FCh | PC/AT and most compatibles, XT/286, PS/2 Model 50 and 60 |
| FBh | PC/XT, later version |
| FAh | PS/2 Model 25 and 30 |
| F9h | PC Convertible |
| F8h | PS/2 Model 70 and 80 |

**Hemulator** reports FEh for the IBM XT and FCh for the others. A generic PC reports FEh for 8086 to 80188, FCh for the 80286, and F8h for the 80386 and later.

## Related Pages

- [Intel 8086 to 80386 CPU reference](8086.md)
- [How to run Windows 95 and 3.1 without BIOS files](../guides/windows-95-3.1-emulator.md)
- [PC emulator internals](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md) on GitHub: how the BIOS services are implemented

## References

- [Ralf Brown's Interrupt List](https://www.cs.cmu.edu/~ralf/files.html) - The complete list
- [OSDev Wiki: BIOS](https://wiki.osdev.org/BIOS)
- IBM PC/AT Technical Reference

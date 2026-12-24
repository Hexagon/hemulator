---
title: "PC Interrupts"
seo_title: "PC BIOS and DOS Interrupt List: INT 10h, 13h, 21h"
description: "PC interrupt reference: BIOS services INT 10h, 13h, 15h, 16h and 1Ah, DOS INT 21h, IRQ vectors, the interrupt vector table and BIOS data area."
parent: "CPU & Hardware References"
---

# PC Interrupt List: BIOS, DOS and Hardware

A compact list of the interrupts that DOS programs, boot loaders and emulators use, with registers. `CF` is the carry flag; unless noted, a set CF means an error and AH holds the error code.

The lines marked **Hemulator** say what the built-in BIOS of the [PC emulator](../user/systems.md#pcdos-ibm-pcxt) supports.

<!-- toc -->

## CPU Exceptions (INT 00h-10h)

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

**Hemulator**: IRQs go through an emulated 8259 PIC pair, and the default handlers are x86 code in ROM, so programs can hook and chain them.

## INT 10h - Video

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Set video mode | AL = mode | |
| 01h | Set cursor shape | CH = start line, CL = end line | |
| 02h | Set cursor position | BH = page, DH = row, DL = column | |
| 03h | Get cursor position | BH = page | DH = row, DL = column, CH/CL = shape |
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
| 10h | Palette and DAC | AL = subfunction (12h = set a block of DAC colors) | |
| 11h | Fonts | AL = subfunction (30h = get font pointer) | |
| 12h | EGA/VGA configuration | BL = subfunction (10h = EGA information) | |
| 13h | Write string | AL = mode, BH = page, BL = attribute, CX = length, DH/DL = position, ES:BP = text | |
| 1Ah | Display combination | AL = 0 | AL = 1Ah if supported, BL = active display (08h = color VGA) |
| 1Bh | Video state | BX = 0, ES:DI = 64-byte buffer | AL = 1Bh if supported |
| 4Fh | VESA BIOS extensions | AL = subfunction | AX = 004Fh if successful |

**Common modes**: 03h = 80×25 text, 04h = 320×200 with 4 colors (CGA), 06h = 640×200 with 2 colors (CGA), 0Dh = 320×200 with 16 colors (EGA), 10h = 640×350 with 16 colors (EGA), 12h = 640×480 with 16 colors (VGA), 13h = 320×200 with 256 colors (VGA).

**Hemulator**: all of the above except 1Bh and VESA (4Fh). As on real adapters, the CGA has no 10h-12h or 1Ah, and the EGA has no 1Ah.

## INT 11h and 12h - Equipment and Memory

| INT | Returns |
|-----|---------|
| 11h | AX = equipment word: bit 0 = floppy present, bit 1 = coprocessor, bits 4-5 = initial video mode, bits 6-7 = number of floppies minus 1, bits 9-11 = serial ports, bits 14-15 = parallel ports |
| 12h | AX = conventional memory in KB (at most 640) |

## INT 13h - Disk

DL is the drive: 00h = A:, 01h = B:, 80h = first hard disk.

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Reset | DL | |
| 01h | Status of the last operation | DL | AH = status |
| 02h / 03h | Read / write sectors | AL = count, CH = cylinder (low 8 bits), CL = sector (bits 0-5) and cylinder (bits 6-7 = bits 8-9), DH = head, DL, ES:BX = buffer | AH = status, AL = sectors |
| 04h | Verify sectors | As 02h | AH = status |
| 05h | Format track | CH, DH, DL, ES:BX = address fields | |
| 08h | Drive parameters | DL | CH/CL = last cylinder and sector, DH = last head, DL = number of drives |
| 15h | Disk type | DL | AH = 0 none, 1 floppy, 2 floppy with change line, 3 hard disk (CX:DX = sectors) |
| 16h | Disk changed? | DL | AH = 0 no, 6 yes |
| 41h | Check for extensions | BX = 55AAh, DL | BX = AA55h, CX = features |
| 42h / 43h | Extended read / write (LBA) | DL, DS:SI = address packet | |
| 48h | Extended drive parameters | DL, DS:SI = buffer | |

**Disk address packet** for 42h and 43h:

| Offset | Size | Contents |
|--------|------|----------|
| 00h | Byte | Size of the packet, 10h |
| 01h | Byte | 0 |
| 02h | Word | Number of sectors |
| 04h | Dword | Buffer, as offset and segment |
| 08h | Qword | First sector (LBA) |

**CHS to LBA**: `LBA = (cylinder × heads + head) × sectors per track + sector − 1`. Sectors count from 1, cylinders and heads from 0.

**Hemulator**: all of the above, for floppy and hard disk images.

## INT 14h - Serial Port

DX is the port (0 = COM1).

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Initialize | AL = speed, parity, stop bits, length | AH = line status, AL = modem status |
| 01h | Send | AL = character | AH = status (bit 7 = timeout) |
| 02h | Receive | | AL = character, AH = status |
| 03h | Status | | AH = line status, AL = modem status |

**Hemulator**: supported on emulated 16550A UARTs.

## INT 15h - System Services

| AH / AX | Function | Input | Returns |
|---------|----------|-------|---------|
| 24h | A20 gate | AL = 0 off, 1 on, 2 status, 3 support | |
| 4Fh | Keyboard intercept, called by INT 09h | AL = scan code, CF set | CF clear = ignore the key |
| 86h | Wait | CX:DX = microseconds | |
| 87h | Copy extended memory | CX = words, ES:SI = descriptor table | |
| 88h | Extended memory size | | AX = KB above 1 MB |
| C0h | System configuration | | ES:BX = table with model and features |
| C1h | Extended BIOS data area | | ES = segment |
| C2h | PS/2 mouse | AL = subfunction | |
| E801h | Memory above 1 MB | | AX/CX = KB between 1 and 16 MB, BX/DX = 64 KB blocks above 16 MB |
| E820h | Memory map | EAX = E820h, EDX = "SMAP", EBX = 0 first time, ECX = buffer size, ES:DI = buffer | EAX = "SMAP", EBX = value for the next call (0 = last), ECX = bytes |

An E820h entry is a 64-bit base, a 64-bit length and a 32-bit type (1 = usable, 2 = reserved).

**Hemulator**: 24h, 4Fh, 87h, 88h, C0h, E801h and E820h. 86h returns at once, without waiting. E820h returns only the low half of "SMAP" in EAX, so programs that compare all of it do not accept the answer. There is no PS/2 mouse; the emulated mouse is a serial one on COM1.

## INT 16h - Keyboard

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h / 10h | Wait for a key | | AH = scan code, AL = ASCII |
| 01h / 11h | Is a key waiting? | | ZF set = no; else AX = key, left in the buffer |
| 02h / 12h | Shift state | | AL = flags (12h: more flags in AH) |
| 03h | Set repeat rate | AL = 5, BH = delay, BL = rate | |
| 05h | Put a key in the buffer | CH = scan code, CL = ASCII | AL = 0 if stored, 1 if full |

10h-12h are the versions for keyboards with 101 keys or more: they also return F11, F12 and the separate cursor keys.

**Hemulator**: all of the above, plus 09h and 0Ah.

## INT 17h, 18h and 19h - Printer and Boot

| INT | Function |
|-----|----------|
| 17h | Printer: AH = 0 print AL, 1 initialize, 2 status; DX = port. Status in AH |
| 18h | Called when nothing can be booted; started BASIC in ROM on IBM machines |
| 19h | Load the boot sector to 0000:7C00 and jump to it, with DL = boot drive |

**Hemulator**: 17h always answers that the printer is ready, but nothing is printed. 18h returns to the caller.

## INT 1Ah - Time and Date

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 00h | Get tick count | | CX:DX = ticks since midnight, AL ≠ 0 if midnight has passed |
| 01h | Set tick count | CX:DX | |
| 02h / 03h | Get / set the clock | CH = hours, CL = minutes, DH = seconds (BCD) | The same registers |
| 04h / 05h | Get / set the date | CH = century, CL = year, DH = month, DL = day (BCD) | The same registers |
| B1h | PCI BIOS | AL = function | |

A day has 1,573,040 (1800B0h) ticks.

**Hemulator**: 00h-05h. The PCI check answers that there is no PCI bus.

## INT 20h-2Fh - DOS

These belong to DOS, not to the BIOS. The most used INT 21h functions:

| AH | Function | Input | Returns |
|----|----------|-------|---------|
| 01h | Read a key with echo | | AL |
| 02h | Print a character | DL | |
| 09h | Print a string | DS:DX = text ending with `$` | |
| 0Ah | Read a line | DS:DX = buffer, first byte = size | |
| 25h / 35h | Set / get interrupt vector | AL = number, DS:DX = handler | ES:BX (35h) |
| 2Ah / 2Ch | Get date / time | | CX, DX |
| 30h | DOS version | | AL = major, AH = minor |
| 31h | Stay resident (TSR) | AL = exit code, DX = paragraphs to keep | |
| 3Ch | Create file | CX = attributes, DS:DX = name | AX = handle |
| 3Dh | Open file | AL = mode, DS:DX = name | AX = handle |
| 3Eh | Close file | BX = handle | |
| 3Fh / 40h | Read / write | BX = handle, CX = bytes, DS:DX = buffer | AX = bytes |
| 42h | Seek | AL = 0 start, 1 current, 2 end; BX, CX:DX = offset | DX:AX = position |
| 48h / 49h / 4Ah | Allocate / free / resize memory | BX = paragraphs, ES = segment | AX = segment (48h) |
| 4Bh | Run a program | AL = 0, DS:DX = name, ES:BX = parameters | |
| 4Ch | Exit | AL = exit code | |
| 4Eh / 4Fh | Find first / next file | CX = attributes, DS:DX = pattern | Result in the DTA |

| INT | Function |
|-----|----------|
| 20h | Exit (COM programs) |
| 22h-24h | Exit address, Ctrl-Break handler, critical error handler |
| 25h / 26h | Absolute disk read / write |
| 27h | Stay resident (old form) |
| 28h | DOS is idle |
| 29h | Fast console output of AL |
| 2Fh | Multiplex: AX = 1600h Windows check, 1687h DPMI entry point, 4300h XMS check (AL = 80h), 4310h XMS entry point in ES:BX |

**Hemulator**: boot a real DOS for these. If none is loaded, a small built-in set lets simple COM and EXE programs run: console functions, memory blocks and standard handles, but no files.

## INT 33h - Mouse Driver

| AX | Function | Input | Returns |
|----|----------|-------|---------|
| 0000h | Reset | | AX = FFFFh if installed, BX = buttons |
| 0001h / 0002h | Show / hide pointer | | |
| 0003h | Position and buttons | | BX = buttons, CX = x, DX = y |
| 0004h | Set position | CX = x, DX = y | |
| 0005h / 0006h | Button pressed / released | BX = button | AX = state, BX = count, CX, DX |
| 0007h / 0008h | Horizontal / vertical limits | CX = min, DX = max | |
| 000Bh | Movement since last call | | CX, DX = mickeys |
| 000Ch | Install a handler | CX = event mask, ES:DX = handler | |

**Hemulator**: a built-in driver supports 0000h-0008h, 000Fh and 0024h. Load a DOS mouse driver for the rest.

## Vectors That Are Pointers or Hooks

| INT | Contents |
|-----|----------|
| 1Bh | Ctrl-Break handler |
| 1Ch | Called on every timer tick, for programs to hook |
| 1Dh | Pointer to the video parameter table |
| 1Eh | Pointer to the diskette parameter table |
| 1Fh | Pointer to the 8×8 font for characters 80h-FFh |
| 40h | The floppy INT 13h, when a hard disk BIOS has taken over INT 13h |
| 41h / 46h | Pointers to the parameters of hard disk 0 / 1 |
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
0040:001A  Keyboard buffer head pointer
0040:001C  Keyboard buffer tail pointer
0040:001E  Keyboard buffer (32 bytes)
0040:003E  Floppy recalibration status
0040:003F  Floppy motor status
0040:0040  Floppy motor timeout
0040:0041  Floppy status of the last operation
0040:0049  Video mode
0040:004A  Number of columns (word)
0040:004C  Size of a video page in bytes (word)
0040:004E  Offset of the active page (word)
0040:0050  Cursor positions for 8 pages (16 bytes)
0040:0060  Cursor shape (word)
0040:0062  Active page
0040:0063  CRT controller port (word: 3B4h or 3D4h)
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

**Hemulator** reports FEh for 8086 to 80188, FCh for the 80286, and F8h for the 80386 and later.

## Related Pages

- [Intel 8086 to 80386 CPU reference](8086.md)
- [How to run Windows 95 and 3.1 without BIOS files](../guides/windows-95-3.1-emulator.md)
- [PC emulator internals](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md) on GitHub: how the BIOS services are implemented

## References

- [Ralf Brown's Interrupt List](https://www.cs.cmu.edu/~ralf/files.html) - The complete list
- [OSDev Wiki: BIOS](https://wiki.osdev.org/BIOS)
- IBM PC/AT Technical Reference

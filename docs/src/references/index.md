---
title: "CPU & Hardware References"
seo_title: "CPU and Hardware References for Emulator Developers"
description: "Technical references for emulator developers: 6502, Z80, 65C816, SPC700, LR35902 (SM83), VR4300, 8080, 8086 to Pentium, TIA and PC interrupts."
has_children: true
nav_order: 5
---

# CPU & Hardware References

These pages describe the chips that Hemulator emulates, for those who write an emulator or program the old machines. Each one has tables of registers, instructions and timing, the special cases, and links to the sources. The section **Status in Hemulator** says how much is implemented, how it was checked and what is missing.

## CPUs

| CPU | Used by | Status in Hemulator |
|-----|---------|---------------------|
| [6502](6502.md) | NES, Atari 2600, 5200 and 7800, C64 | Complete, every bus cycle exact |
| [65C816](65c816.md) | SNES | All instructions. A few cycle counts and rare cases differ |
| [8080](8080.md) | No system yet | Runs programs, but some flags are wrong |
| [8086 to Pentium MMX](8086.md) | PC | Protected mode, paging, x87 and MMX. Segment limits are not checked everywhere |
| [LR35902 (SM83)](lr35902.md) | Game Boy, Game Boy Color | Complete, with exact cycle counts |
| [VR4300 (MIPS R4300i)](mips-r4300i.md) | Nintendo 64 | Complete instruction set, recompiler. Memory timing is estimated |
| [SPC700](spc700.md) | SNES sound | Complete, except `SLEEP` and `STOP` |
| [Z80](z80.md) | Master System, Game Gear, SG-1000, SC-3000, MSX, ColecoVision, Mega Drive | Complete, undocumented parts included |

Hemulator also has cores for the 68000 (Mega Drive), ARM7TDMI (Game Boy Advance, Nintendo DS) and MIPS R3000A (PlayStation), which have no page here yet.

## Other Hardware

- [TIA](tia.md) - the video and sound chip of the Atari 2600, with all registers
- [PC Interrupts](pc-interrupts.md) - BIOS, DOS and hardware interrupts, with the services the built-in PC BIOS supports
- [SPC700 IPL Protocol](spc700-ipl-protocol.md) - how the SNES starts its sound processor and sends a program to it

## Contributing

Corrections are welcome, both of the pages and of the code: use "Edit this page" at the bottom, or see the [Contributing Guide](../developer/contributing.md). Give a source for technical claims. [Architecture Overview](../developer/architecture.md) shows how the chips are put together into systems.

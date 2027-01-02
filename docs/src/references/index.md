---
title: "CPU & Hardware References"
seo_title: "CPU and Hardware Emulation: What Hemulator Implements"
description: "How Hemulator emulates each CPU, sound, video and I/O chip, and how much of it is implemented: registers, timing, known gaps, tests and Rust examples."
has_children: true
nav_order: 7
---

# CPU & Hardware References

> **These pages are not specifications.** They are Hemulator's own documentation: how each chip is emulated and how much of it is implemented. They can be wrong or incomplete. The definition of a chip is in the data sheets, test suites and measurements that each page links to under **References**.

The section **Status in Hemulator** on each page says what works, how it was checked and what is missing. The rest covers registers, timing and special cases as they are in the code, with an example of how to use the chip from Rust.

## CPUs

| CPU | Used by | Status in Hemulator |
|-----|---------|---------------------|
| [6502](6502.md) | NES, Atari 2600, 5200 and 7800, C64 | Complete, every bus cycle exact |
| [65C816](65c816.md) | SNES | All instructions, with exact cycle counts |
| [68000](68000.md) | Mega Drive, Saturn sound, Starling-16 | Complete, every bus cycle exact. No bus errors |
| [8080](8080.md) | No system yet | Complete, with exact cycle counts |
| [8086 to Pentium III](8086.md) | PC | Protected mode, paging, x87, MMX and SSE. No cache or prefetch queue |
| [ARM7TDMI](arm7tdmi.md) | Game Boy Advance, Nintendo DS, Atari 2600 cartridges | All instructions, and those of ARMv5TE. No caches |
| [HuC6280](huc6280.md) | PC Engine | All instructions, every cycle exact. With timer and interrupt controller |
| [LR35902 (SM83)](lr35902.md) | Game Boy, Game Boy Color | Complete, with exact cycle counts |
| [R3000A and GTE](r3000a.md) | PlayStation | All instructions and commands. Memory timing is fixed |
| [VR4300 (MIPS R4300i)](mips-r4300i.md) | Nintendo 64 | Complete instruction set, recompiler. Memory timing is estimated |
| [SH-2 (SH7604)](sh2.md) | Saturn | All instructions and most of the chip around them. The cache only affects the time |
| [SPC700](spc700.md) | SNES sound | Complete, except wait states |
| [Z80](z80.md) | Master System, Game Gear, SG-1000, SC-3000, MSX, ColecoVision, Mega Drive | Complete, undocumented parts included |

## Sound

| Chip | Used by | Status in Hemulator |
|------|---------|---------------------|
| [AY-3-8910 and YM2149](ay-3-8910.md) | MSX | Complete |
| [HuC6280 PSG](huc6280.md#sound-generator) | PC Engine, Starling-16 | Complete, both revisions |
| [Konami SCC and SCC+](konami-scc.md) | MSX cartridges | Complete |
| [MSM5205](msm5205.md) | PC Engine CD-ROM units | Complete for values of 4 bits |
| [NES APU (2A03)](nes-apu.md) | NES | All channels, clocked with the CPU. Filters of the audio output as an option |
| [POKEY](pokey.md) | Atari 5200, 7800 and 400/800 | Complete, except the clock on the serial connector |
| [S-DSP](s-dsp.md) | SNES | Complete, exact to the bit |
| [SCSP (YMF292)](scsp.md) | Saturn | Complete, except MIDI output and the times of single slots |
| [SID](sid.md) | C64 | Complete. The filter is a model |
| [SN76489](sn76489.md) | SG-1000, ColecoVision, Master System, Game Gear, Mega Drive | Complete |
| [YM2413](ym2413.md) | MSX-MUSIC, Master System | Complete, but drums and some instruments may sound wrong |
| [YM2612](ym2612.md) | Mega Drive | Complete, except some test bits |

## Video

| Chip | Used by | Status in Hemulator |
|------|---------|---------------------|
| [3dfx Voodoo and Voodoo2](voodoo.md) | PC | Complete, except the video filter and two cards together. Drawing takes no time |
| [ANTIC and GTIA](antic-gtia.md) | Atari 5200 and 400/800 | Complete, except the light pen and PAL colors |
| [HuC6270, HuC6260 and HuC6202](huc6270.md) | PC Engine, SuperGrafx, Starling-16 | Complete, drawn dot by dot |
| [MDA, Hercules, CGA, EGA and VGA](vga.md) | PC | Complete modes and memory. No light pen |
| [3dfx Voodoo3](voodoo3.md) | PC | VGA, 2D, 3D and video overlay. AGP and the video filter are missing. Drawing takes no time |
| [NVIDIA GeForce 3](geforce3.md) | PC | Display, 2D and 3D, PCI expansion ROM. Some texture shader operations are missing |
| [TIA](tia.md) | Atari 2600 and 7800 | Video and sound |
| [TMS9918A](tms9918a.md) | SG-1000, ColecoVision, MSX | All modes, drawn line by line |
| [V9938](v9938.md) | MSX2 | All modes and commands, with their timing |

## I/O and Support Chips

| Chips | Used by | Status in Hemulator |
|-------|---------|---------------------|
| [6520, 6522, 6526, 6532 and 8726](mos-io-chips.md) | C64, Atari 2600, 7800 and 400/800 | Complete |
| [Roland MPU-401](mpu-401.md) | PC | Intelligent and UART mode. No MIDI input, no sync to tape or MIDI, no metronome |
| [PC chipset, 8255 and RP5C01](pc-chipset.md) | PC, SC-3000, MSX | Interrupts, timer, DMA, serial ports, keyboard, clock, floppy disks, ATA, USB. Complete, with fixed times for disks |
| [WD2793, 93C and 24C EEPROM](storage-chips.md) | MSX, Game Boy, C64, NES, Atari 2600 and 7800 | Complete for double density. Only disks with standard sectors |

## Firmware Interfaces

- [PC Interrupts](pc-interrupts.md) - BIOS, DOS and hardware interrupts, with the services the built-in PC BIOS supports
- [SPC700 IPL Protocol](spc700-ipl-protocol.md) - how the SNES starts its sound processor and sends a program to it

Chips without a page, such as the picture processors of the NES, SNES and Game Boy, are described in the README of their [system](https://github.com/Hexagon/hemulator/tree/main/crates/systems).

## Contributing

Corrections are welcome, both of the pages and of the code: use "Edit this page" at the bottom, or see the [Contributing Guide](../developer/contributing.md). Give a source for technical claims. [Architecture Overview](../developer/architecture.md) shows how the chips are put together into systems.

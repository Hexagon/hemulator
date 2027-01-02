---
title: "Architecture Overview"
seo_title: "Hemulator Architecture: Multi-System Emulator in Rust"
description: "How Hemulator shares CPU, sound, video and storage chips between 23 emulated systems in Rust: crates, traits and the path from ROM to picture."
parent: "Developer Manual"
nav_order: 1
---

# Hemulator Architecture Overview

Hemulator emulates 23 systems that often contain the same chips. Each chip is therefore written once, without knowledge of the machine it sits in, and a system is a crate that connects the chips. This page is a summary. [ARCHITECTURE.md](https://github.com/Hexagon/hemulator/blob/main/ARCHITECTURE.md) in the repository has the details.

## Crates

```
┌──────────────────────────────────────────────────────────────┐
│ Frontend: crates/frontend/gui (the program hemu)             │
│ Window and input (SDL2), interface (egui), sound (rodio),    │
│ display filters (OpenGL), inspector                          │
└──────────────────────────────┬───────────────────────────────┘
                               │ Machine trait
┌──────────────────────────────┴───────────────────────────────┐
│ Without a window: crates/frontend/common (emu_frontend)      │
│ Opening games, media, projects, saved games, settings        │
└──────────────────────────────┬───────────────────────────────┘
                               │ System trait
┌──────────────────────────────┴───────────────────────────────┐
│ Systems: crates/systems/*                                    │
│ Memory bus, cartridges, and chips that only one system has   │
└──────────────────────────────┬───────────────────────────────┘
                               │ Memory traits, chip types
┌──────────────────────────────┴───────────────────────────────┐
│ Core: crates/core (emu_core)                                 │
│ CPUs, sound chips, video and I/O chips, disks, tapes, CD,    │
│ debugger, logging, save state helpers                        │
└──────────────────────────────────────────────────────────────┘
```

The systems do not depend on each other or on the frontend, so each can be built and tested alone, or used in another program.

| Crate | System |
|-------|--------|
| `emu_nes`, `emu_snes`, `emu_n64` | NES, SNES, Nintendo 64 |
| `emu_gb`, `hemu_gba`, `emu_nds` | Game Boy and Game Boy Color, Game Boy Advance, Nintendo DS |
| `emu_gameandwatch` | Game & Watch |
| `emu_sg1000`, `emu_sms`, `emu_megadrive`, `emu_saturn` | SG-1000 and SC-3000, Master System and Game Gear, Mega Drive, Saturn |
| `emu_atari2600`, `emu_atari5200`, `emu_atari7800`, `emu_atari800` | Atari 2600, 5200, 7800, 400/800 with XL and XE |
| `emu_colecovision`, `emu_c64`, `emu_ps1`, `emu_pcengine` | ColecoVision, Commodore 64, PlayStation, PC Engine |
| `emu_msx` | MSX and MSX2 |
| `emu_pc`, `emu_pc64`, `emu_chip8`, `emu_starling` | PC, PC (64-bit), CHIP-8, Starling-16 |

Three more crates carry the network of emulated computers: `emu_nat` is a router with address translation, `emu_bridge` connects to a network of the host, and `emu_dialup` the internet provider that answers the modem. `emu_gpu` opens the graphics card of the host, which can draw for the 3dfx cards of the PC. `emu_hypervisor` makes virtual machines with several processors of the host, for a PC of today that is being built. No machine uses it yet. `emu_stream` shows pictures and plays sound in a browser on the network, and takes its input. It has the web page for that and a way of its own to pack the picture, and knows nothing about emulators. `emu_video` encodes H.264 with the graphics chip of the host, through its driver. `emu_server` is the program that plays packaged machines through it.

What each one can do is described in [Supported Systems](../user/systems.md).

## Shared Chips

### CPUs

| Module in `emu_core` | CPU | Used by |
|----------------------|-----|---------|
| `cpu_6502` | [6502](../references/6502.md), with the variants 2A03, 6507, 6510 and 6502C | NES, Atari 2600, 5200, 7800, 400/800, C64 |
| `cpu_65c816` | [65C816](../references/65c816.md) | SNES |
| `cpu_huc6280` | [HuC6280](../references/huc6280.md) | PC Engine |
| `cpu_spc700` | [SPC700](../references/spc700.md) | SNES sound |
| `cpu_lr35902` | [LR35902](../references/lr35902.md) | Game Boy, Game Boy Color |
| `cpu_z80` | [Z80](../references/z80.md) | SG-1000, MSX, Master System, Game Gear, ColecoVision, Mega Drive |
| `cpu_68000` | [68000](../references/68000.md) | Mega Drive, Saturn sound, Starling-16 |
| `cpu_sh2` | [SH-2 (SH7604)](../references/sh2.md) | Saturn |
| `cpu_arm7tdmi` | [ARM7TDMI](../references/arm7tdmi.md), and ARM946E-S | Game Boy Advance, Nintendo DS, Atari 2600 cartridges |
| `cpu_mips_r3000a` | [R3000A](../references/r3000a.md), with the GTE in `gte` | PlayStation |
| `cpu_vr4300` | [VR4300](../references/mips-r4300i.md) | Nintendo 64 |
| `cpu_8086` | [8086 to Pentium III and AMD K6-2](../references/8086.md), with `x87` | PC |
| `cpu_8080` | [8080](../references/8080.md) | No system yet |

### Other Chips and Media

| Area | Modules |
|------|---------|
| Sound (`apu`) | Channels of the [NES](../references/nes-apu.md), [SN76489](../references/sn76489.md), [AY-3-8910](../references/ay-3-8910.md), [SCC](../references/konami-scc.md), [YM2413](../references/ym2413.md), [YM2612](../references/ym2612.md), [SID](../references/sid.md), [POKEY](../references/pokey.md), [TIA](../references/tia.md), [SCSP](../references/scsp.md), [PSG of the HuC6280](../references/huc6280.md#sound-generator), [MSM5205](../references/msm5205.md), SPC700 with [S-DSP](../references/s-dsp.md), YMF262 (OPL3), PC speaker. Beside `apu`: `midi` (synthesizer), and the sound cards `sound_blaster`, `ultrasound` and `es1371`, and the MIDI interface [`mpu401`](../references/mpu-401.md) |
| Video | [HuC6270, HuC6260 and HuC6202](../references/huc6270.md), [TMS9918A](../references/tms9918a.md), [V9938](../references/v9938.md), [ANTIC and GTIA](../references/antic-gtia.md), [MDA, Hercules, CGA, EGA and VGA](../references/vga.md), [GeForce 3](../references/geforce3.md), [3dfx Voodoo](../references/voodoo.md) |
| I/O | [6522, 6526, 6532, 8726](../references/mos-io-chips.md), [8259, 8254, 8237, 8250, 8042, MC146818, 82077, ATA, USB, 8255, RP5C01](../references/pc-chipset.md), [WD2793, 93C and 24C EEPROM](../references/storage-chips.md), `dp8390` with the network cards `ne2000` and `rtl8029`, `rtl8139`, `modem` |
| Storage | `media` (disk images and written parts), `cassette`, `commodore` (1541 drive), `optical` (CD images), `floppy` and `fat` |

Chips that only one system has, such as the PPU of the NES, are in the crate of that system.

## How the Parts Meet

- **A CPU core is generic over its memory.** Each core defines a trait, such as `Memory6502` or `MemoryZ80`, with functions to read and write. The system implements it on its bus, and the core has no other contact with the machine. Some traits also have I/O ports, or are called for every bus cycle so that the video chip can keep up. The reference pages above have an example each.
- **A system implements the `System` trait.** The frontend knows nothing else about it. `step_frame` runs until the next picture is done. Other functions mount cartridges and disks, save and load states, list the settings of the machine, and give the frame rate and the shape of a pixel.
- **Sound chips** implement `AudioChip`, or have functions of their own when they need finer control of the time.
- **The debugger** in the frontend uses the `Debugger` trait, which gives registers, memory and disassembly.
- **Time** is counted in the clock of the machine. How fine the steps are depends on the system: many run the video chip along with every bus cycle, others after each instruction or line. [Emulation Methods](../user/systems/emulation-methods.md) lists what is emulated at a low level.

## From ROM to Picture

1. The frontend recognizes the file, creates the system and mounts the file.
2. Once per frame it passes on the input and calls `step_frame`.
3. The CPU runs. Its reads and writes reach the other chips through the bus.
4. The system returns a picture in RGB, and the frontend collects the sound.
5. The frontend scales the picture with the chosen filter on the GPU.

The systems draw on the CPU, since their video chips depend on when in a frame a register is written.

## Further Reading

- [ARCHITECTURE.md](https://github.com/Hexagon/hemulator/blob/main/ARCHITECTURE.md) - debugger, screen filters, save states, interface
- The `README.md` of each [system](https://github.com/Hexagon/hemulator/tree/main/crates/systems) - how it works, how it was verified and what is missing
- [Contributing](contributing.md) - how to build and test
- [CPU & Hardware References](../references/index.md) - how each chip is emulated, and how much of it is implemented

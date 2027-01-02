---
title: "Atari 7800"
seo_title: "Atari 7800 Emulator: Status and Cartridges | Hemulator"
description: "Atari 7800 in Hemulator: what is emulated so far, supported cartridges, the optional BIOS and known limitations."
parent: "Supported Systems"
nav_order: 13
---

# Atari 7800

**Status**: 🚧 In Development

The hardware that games use is emulated, and its picture and timing have been compared with the MiSTer core using homebrew and sample programs. Please [report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml) how games run.

The Atari 7800 ProSystem (1986) is a console with a video chip, MARIA, that draws large numbers of moving objects, and the sound chip of the Atari 2600.

## Files

Images with a header (.a78). The header names the cartridge type, both controllers and the television standard. Raw images (.bin) are found by the signature at their end, which the console itself checks; without one, they work with the .a78 extension or `--system atari7800`. Their cartridge type is guessed from the size.

## BIOS

Not needed. An original BIOS (4 KB NTSC or 16 KB PAL) can be mounted or chosen with `--bios`. It shows the logo and refuses cartridges without a valid signature, which includes some homebrew.

## What Works

- **CPU**: 6502C @ 1.79 MHz with undocumented instructions, and slower access to the TIA and RIOT
- **MARIA**: Display lists, 160A/B and 320A/B/C/D modes, indirect mode, holey DMA, kangaroo mode, display list interrupts, WSYNC, and the time that DMA takes from the CPU
- **Sound**: TIA, and POKEY on cartridges
- **Cartridges**: Up to 52 KB flat, SuperGame (with RAM or a ninth bank), Activision and Absolute boards
- **Controllers**: Joysticks with two buttons, paddles, keypad, light gun, trackball, driving controller, and Atari ST or Amiga mouse in either port. Choose the controllers under **View → Machine**, or let the cartridge header choose them. Reset, Select and Pause are on the console
- **NTSC and PAL**, chosen by the cartridge
- **High scores**: The SaveKey, which many homebrew games use, shares the right port with a joystick. For the High Score Cart, mount its ROM (4 KB) under **Mount Points > High Score Cart ROM**; its scores are shared by all games
- Difficulty switches, in **View → Machine**
- **Debugger** and **save states**
- 320×240 picture (PAL: 320×288)

## Known Limitations

- Atari 2600 cartridges do not run in this system; open them as Atari 2600 games instead
- The High Score Cart has not been tried with its original ROM
- No YM2151 sound, and no Banksets or HALT-banked RAM cartridges (recent homebrew). Souper cartridges work if they only use its ROM banks and 16 KB of RAM

## Controls

See [Atari 7800 Controller Input](../controls.md#atari-7800-controller-input).

For technical details, see [crates/systems/atari7800/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari7800/README.md).

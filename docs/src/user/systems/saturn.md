---
title: "Saturn"
seo_title: "Sega Saturn Emulator Without BIOS: Status | Hemulator"
description: "Sega Saturn in Hemulator: what works, supported disc images, the optional BIOS, saves and known limitations."
parent: "Supported Systems"
nav_order: 10
---

# Sega Saturn

**Status**: ✅ Functional

The hardware that games use is emulated, and homebrew games in 2D and 3D run with and without a BIOS. Few commercial games have been tried. Please [report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml) how games run.

The Sega Saturn (1994) has two 32-bit CPUs that share the work, one video chip that draws sprites and polygons, and another one for up to five scrolling and rotating backgrounds.

## Files

`.cue` with its `.bin` files, `.iso`, or a `.bin`/`.img` with the whole disc. A disc is recognized by its header, whatever its extension. Use the `.cue` file for games with CD audio, or a `.chd` file, which has the whole disc.

## BIOS

Not needed. Without one, Hemulator starts the disc directly and answers the calls to the BIOS itself. A real BIOS (512 KB) can be mounted, chosen with `--bios`, or put next to the game as `saturn_bios.bin`.

## What Works

- **CPUs**: Two SH-2 @ 26.9 or 28.6 MHz with their timers, DMA, division unit and the timing of cache and memory
- **SCU**: Three DMA channels, timers, interrupts and the DSP
- **VDP1**: Sprites, scaled and distorted sprites, polygons and lines, with Gouraud shading, half transparency, mesh and clipping
- **VDP2**: Four scrolling and two rotating backgrounds with zoom, line and column scroll, windows, mosaic, color calculation, color offset, line colors and shadows
- **Sound**: 68EC000 and SCSP with 32 voices, frequency modulation, envelopes, its effect DSP, and CD audio
- **Region and TV standard** from the disc
- **Controllers**: Two control pads. Move the analog stick to change to a 3D Control Pad
- **Saves**: The internal memory of 32 KB, with one file for each game
- **RAM cartridge** of 4 MB, 1 MB or none: **View → Machine → Cartridge**. A few games only know the one of 1 MB
- **ROM cartridge**, which The King of Fighters '95 and Ultraman need besides their disc: mount its file as **ROM Cartridge**. It takes the place of the RAM cartridge
- **Debugger** and **save states**

## Known Limitations

- The caches of the CPUs affect the timing, but never return old data as on a console
- Without a BIOS there is no CD player, no screen for the settings and saves, and no built-in font, which a few homebrew programs use
- No MPEG card, backup memory cartridge or cheat cartridge
- Mouse, racing wheel, light gun, keyboard and multitap are not emulated

## Controls

See [Saturn Controller Input](../controls.md#saturn-controller-input).

For technical details, see [crates/systems/saturn/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/saturn/README.md).

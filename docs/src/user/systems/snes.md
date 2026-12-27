---
title: "SNES"
seo_title: "SNES Emulator: Status and Enhancement Chips | Hemulator"
description: "Super Nintendo in Hemulator: graphics modes, sound, Super FX, SA-1 and other enhancement chips, saves, and known limitations."
parent: "Supported Systems"
nav_order: 2
---

# SNES

**Status**: ✅ Functional

Most SNES games run, with sound. Games that need an enhancement chip other than those below may not.

## Files

`.smc` and `.sfc`. LoROM, HiROM and ExHiROM cartridges are recognized by themselves. No BIOS is needed.

## What Works

- **CPU**: the complete 65C816
- **Graphics**: all modes 0-7 with rotation and scaling, 128 sprites with the limits of the console, windows, color math, mosaic, offset-per-tile scrolling, high resolution and interlace. Settings can change between lines, which gives Mode 7 floors and split screens
- **Sound**: SPC700 and a clock-accurate S-DSP, with echo, noise and pitch modulation
- **DMA and HDMA**: all 8 channels and transfer modes
- **Super FX** (Mario Chip 1, GSU-1 and GSU-2): complete
- **DSP-1**: the math chip of Super Mario Kart, Pilotwings and others
- **SA-1**: the second processor of the cartridge, with its memory, DMA, arithmetic and timer
- **S-DD1**: unpacks the pictures of Star Ocean and Street Fighter Alpha 2
- **NTSC and PAL**: European cartridges run at 50 Hz, with 224 or 239 lines
- **Battery saves**, also on Super FX and SA-1 boards, kept in `saves/<rom_hash>/saveram.srm`
- Save states

## Known Limitations

- **CX4, DSP-2 to DSP-4** and other enhancement chips are not emulated, so their games do not run
- A line is drawn at once, so changes in the middle of a line are seen from the next one
- Forced blank set through HDMA: a DMA to video RAM under such a table loses writes

## Controls

All 12 buttons work, see [Controls](../controls.md).

For technical details, see [crates/systems/snes/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/snes/README.md).

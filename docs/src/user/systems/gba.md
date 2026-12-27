---
title: "Game Boy Advance"
seo_title: "Game Boy Advance (GBA) Emulator: Status | Hemulator"
description: "Game Boy Advance in Hemulator: graphics, sound, battery saves, debugging, and what is missing. No BIOS file is needed."
parent: "Supported Systems"
nav_order: 5
---

# Game Boy Advance

**Status**: ✅ Functional

Most games run.

## Files

`.gba` and `.agb`. No BIOS is needed; the emulator carries out the BIOS calls itself.

## What Works

- **CPU**: ARM7TDMI with the complete ARM and Thumb instruction sets
- **Graphics**: all 6 background modes, rotation and scaling, 128 sprites, windows, blending, brightness and mosaic
- **Sound**, all four timers and all four DMA channels
- **Battery saves**: EEPROM, SRAM and Flash (64 and 128 KB), recognized by themselves and kept in `saves/<rom_hash>/saveram.srm`
- **Clock** in the cartridge, which shows the time of your computer (Pokémon Ruby, Sapphire and Emerald, Boktai)
- **Rumble**: the gamepad shakes with Drill Dozer and WarioWare: Twisted!
- **Sunlight** for Boktai: choose how bright it is in the Machine section of the property pane, so you can play in the dark
- Save states
- **Debugger**, also from the command line, see [Advanced Features](../advanced.md)

## Known Limitations

- No motion sensors (WarioWare: Twisted!, Yoshi Topsy-Turvy)
- No link cable, so no trading or games for several players
- A line is drawn at once, so changes in the middle of a line are seen from the next one

## Controls

See [Controls](../controls.md).

For technical details, see [crates/systems/gba/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gba/README.md).

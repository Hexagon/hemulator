---
title: "Game Boy and Game Boy Color"
seo_title: "Game Boy and Game Boy Color Emulator | Hemulator"
description: "Game Boy and Game Boy Color in Hemulator: supported cartridges, choosing the model, saves with clock, and what is missing."
parent: "Supported Systems"
nav_order: 4
---

# Game Boy and Game Boy Color

**Status**: Game Boy ✅ Fully Working, Game Boy Color ✅ Functional

Nearly all cartridge types work. The Mooneye and blargg test ROMs pass.

## Files

`.gb` and `.gbc`. No BIOS is needed.

## What Works

- CPU, picture, sound, timer and DMA run in step, cycle by cycle. Effects that change scrolling, window or colours in the middle of a line work
- **Model**: chosen from the cartridge. Games with colours run on a Game Boy Color, others on a Game Boy. Choose **Model** under **View → Machine** to run a game on the other one; a Game Boy Color gives colours to old games as the real one does
- **Game Boy Color**: double speed, HDMA, 32 KB work RAM, 16 KB video RAM, 8 + 8 palettes
- **Cartridges**: without controller, MBC1 (also multicarts), MBC2, MBC3 with clock, MBC5, MBC7 with tilt sensor, MMM01, HuC1, HuC3, Game Boy Camera (sees a test pattern), and the unlicensed cartridges of Rocket Games and Sachen (without a boot ROM)
- **Saves**: save RAM and clock are kept in `saves/<rom_hash>/saveram.srm`, and the clock goes on while the emulator is closed. Another file (`.sav`, `.srm`) can be mounted
- **Rumble**: the gamepad shakes with cartridges that have a motor
- **Boot ROM** (optional): mount one to see the logo; not needed
- Save states

## Known Limitations

- No link cable, infrared port or printer, so no trading or games for two
- MBC6 and TAMA5 cartridges do not work
- No Super Game Boy borders or colours

## Controls

- Arrow keys or left stick = D-pad
- Z = A button
- X = B button
- Enter = Start
- Left Shift = Select
- Left stick = tilt, for games with a tilt sensor (Kirby Tilt 'n' Tumble)

For technical details, see [crates/systems/gb/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gb/README.md).

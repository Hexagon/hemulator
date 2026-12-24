---
title: "Nintendo DS"
seo_title: "Nintendo DS Emulator: Development Status | Hemulator"
description: "Nintendo DS in Hemulator is in development: 2D graphics, buttons and saves work. 3D, sound and the touch screen are missing."
parent: "Supported Systems"
nav_order: 6
---

# Nintendo DS

**Status**: 🚧 In Development

A game can reach its menu, but do not expect to play yet.

## Files

`.nds`. No BIOS or firmware is needed; the cartridge starts directly.

## What Works

- Both CPUs, their timers, DMA and the communication between them
- 2D graphics on both screens: text, rotated and extended backgrounds, and sprites
- The buttons
- The save chip of the cartridge. A save file (`.sav`, `.srm`) can be mounted

## Known Limitations

- No 3D graphics, which most games use for a part of their picture
- No sound
- No touch screen
- No windows, blending or mosaic
- No clock or firmware settings
- No save states

## Controls

The buttons are those of the [default mapping](../controls.md).

For technical details, see [crates/systems/nds/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nds/README.md).

---
title: "Nintendo DS"
seo_title: "Nintendo DS Emulator: Development Status | Hemulator"
description: "Nintendo DS in Hemulator is in development: 2D graphics, buttons, sound, the touch screen and saves work. 3D is missing."
parent: "Supported Systems"
nav_order: 6
---

# Nintendo DS

**Status**: 🚧 In Development

Simple 2D games can be played. Do not expect commercial games to work yet.

## Files

`.nds`. No BIOS or firmware is needed; the cartridge starts directly.

## What Works

- Both CPUs, their timers, DMA and the communication between them
- 2D graphics on both screens: text, rotated and extended backgrounds, and sprites
- Sound: samples, square waves and noise
- The buttons and the touch screen
- The save chip of the cartridge. A save file (`.sav`, `.srm`) can be mounted

## Known Limitations

- No 3D graphics, which most games use for a part of their picture
- No sound capture, which some games use for echo and surround effects
- No windows, blending or mosaic
- No clock, and the console's settings (language, name) cannot be changed
- No save states

## Controls

The buttons are those of the [default mapping](../controls.md). Click or drag with the mouse on the lower screen to use the touch screen. It needs "Mouse Input Enabled" in the Input pane, which is on from the start.

For technical details, see [crates/systems/nds/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nds/README.md).

---
title: "Nintendo DS"
seo_title: "Nintendo DS Emulator: Development Status | Hemulator"
description: "Nintendo DS in Hemulator is in development: 2D and 3D graphics, buttons, sound, the touch screen and saves work."
parent: "Supported Systems"
nav_order: 6
---

# Nintendo DS

**Status**: 🚧 In Development

Simple games can be played, and some commercial games start and can be played too. Expect faults in the picture, and slowdowns in 3D.

## Files

`.nds`. No BIOS or firmware is needed; the cartridge starts directly.

## What Works

- Both CPUs, their timers, DMA and the communication between them
- 2D graphics on both screens: text, rotated and extended backgrounds, and sprites
- 3D graphics, with textures, lights and see-through polygons
- Sound: samples, square waves and noise
- The buttons and the touch screen
- The save chip of the cartridge. A save file (`.sav`, `.srm`) can be mounted

## Known Limitations

- 3D graphics have no cartoon shading, fog, outlines, shadows or smooth edges
- 3D games may be slower than the real console
- No sound capture, which some games use for echo and surround effects
- No windows, blending or mosaic
- The console's settings (language, name) cannot be changed
- No save states

## Controls

The buttons are those of the [default mapping](../controls.md). Click or drag with the mouse on the lower screen to use the touch screen. It needs "Mouse Input Enabled" under **View → Controller Settings**, which is on from the start.

For technical details, see [crates/systems/nds/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nds/README.md).

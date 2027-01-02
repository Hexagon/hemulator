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
- 2D graphics on both screens: text, rotated and extended backgrounds, sprites, windows, blending and mosaic
- 3D graphics, with textures, lights, see-through polygons, cartoon shading, shadows, outlines and fog
- Sound: samples, square waves and noise
- The buttons and the touch screen
- The save chip of the cartridge. A save file (`.sav`, `.srm`) can be mounted
- Games that turn the console off, as some do after a change of the Wi-Fi settings. The screens go dark and the status bar says so; **Reset** turns it on again
- [Save states](../save-states.md): save and resume the whole machine, including the game’s save chip

## Known Limitations

- 3D graphics have no smooth edges
- 3D games may be slower than the real console
- No sound capture, which some games use for echo and surround effects
- The console's settings (language, name) cannot be changed

## Controls

The buttons are those of the [default mapping](../controls.md). Click or drag with the mouse on the lower screen to use the touch screen. It needs "Mouse Input Enabled" under **View → Controller Settings**, which is on from the start.

For technical details, see [crates/systems/nds/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nds/README.md).

---
title: "Mega Drive / Genesis"
seo_title: "Sega Mega Drive / Genesis Emulator | Hemulator"
description: "Sega Mega Drive / Genesis in Hemulator: file formats, pads with six buttons, saves, regions and known limitations."
parent: "Supported Systems"
nav_order: 10
---

# Mega Drive / Genesis

**Status**: ✅ Functional

Sega Mega Drive / Genesis (1988) — one of the defining 16-bit home consoles.

## Files

`.md`, `.gen`, `.bin` and `.smd` (undone while loading). No BIOS is needed.

## Hardware

- **Main CPU**: Motorola 68000 @ 7.67 MHz (NTSC)
- **Sound CPU**: Zilog Z80 @ 3.58 MHz (NTSC)
- **VDP**: 315-5313 — 64KB VRAM, two planes, window, 80 sprites
- **FM Synth**: Yamaha YM2612 (6 FM channels, one of which can play samples)
- **PSG**: SN76489 (4 channels, integrated in VDP)

## What Works

- All chips run on one master clock. The VDP does each memory access in its slot, so effects in the
  middle of a line, DMA speed and the FIFO behave as on the console
- Shadow and highlight, interlace with double height, all scroll modes
- YM2612 incl. LFO, SSG-EG, CSM and the converter of the first model
- Pads with three and six buttons in both ports
- Four players with the cartridges that have two more sockets for pads (J-Cart), such as Micro Machines 2
- Save RAM and serial EEPROM (NBA Jam, Micro Machines 2, Wonder Boy in Monster World), kept in `saves/<rom_hash>/saveram.srm`. Another file (`.srm`, `.sav`) can be mounted
- Bank switching (SSF2 mapper) for ROMs above 4 MB
- The SVP, the extra processor in the cartridge of Virtua Racing
- NTSC and PAL; the ROM header decides, or **View → Machine**, which also has the kind of pads
- Save states, debugger, tile and palette viewer

## Known Limitations

- No multitap, light guns or mouse
- No Master System mode, Mega-CD or 32X

## Controls

See [Mega Drive Input](../controls.md#mega-drive-input).

For technical details, see [crates/systems/megadrive/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/megadrive/README.md).

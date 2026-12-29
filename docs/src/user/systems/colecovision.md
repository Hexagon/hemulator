---
title: "ColecoVision"
seo_title: "ColecoVision Emulator: BIOS, Cartridges, Keypad | Hemulator"
description: "ColecoVision in Hemulator: where to put the BIOS it needs, supported cartridges, joystick and keypad, and known limitations."
parent: "Supported Systems"
nav_order: 15
---

# ColecoVision

**Status**: ✅ Functional

Games run with the real BIOS.

## BIOS

An 8 KB BIOS is required and not included. It is found by itself if it is next to the game as `coleco.rom`, `coleco.bin`, `bios.rom` or `bios.bin`. Otherwise mount it, or use `--bios <file>`.

## Files

`.col`, or `.bin` with the mark that the console looks for. Cartridges up to 32 KB, and larger ones with MegaCart bank switching.

## What Works

- **CPU**: the complete Z80
- **Graphics**: TMS9918A with its four modes, and 32 sprites with collisions and the limit of 4 on a line
- **Sound**: SN76489 with three tones and noise
- **Super Game Module**: 32 KB of RAM and a second sound chip (AY-3-8910), which many newer games need. Always connected
- **Controllers**: two joysticks with two fire buttons, and the keypad of player 1
- **Steering wheel** (Turbo) and **Roller Controller**, a ball (Slither, Victory): choose one as controller 1 in the Machine section of the property pane, click on the picture and use the mouse
- Save states

## Known Limitations

- The keypad of player 2 has no keys yet
- No Atari 2600 adapter
- No Super Action Controllers

## Controls

See [ColecoVision Controller Input](../controls.md#colecovision-controller-input).

For technical details, see [crates/systems/colecovision/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/colecovision/README.md).

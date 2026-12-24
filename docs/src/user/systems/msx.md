---
title: "MSX and MSX2"
seo_title: "MSX and MSX2 Emulator: Cartridges and BIOS | Hemulator"
description: "MSX and MSX2 in Hemulator: cartridges and mappers, the built-in BIOS, keyboard, regions and known limitations."
parent: "Supported Systems"
nav_order: 17
---

# MSX and MSX2

**Status**: ✅ Functional

A computer of each of the first two MSX generations. The MSX has a TMS9918A, an AY-3-8910 and 64 KB RAM; the MSX2 a V9938 with 128 KB video RAM, 512 KB RAM and a clock.

## Files

`.rom`, `.bin`, `.mx1` and `.mx2`. Cartridges start an MSX2, which runs those for both generations, except `.mx1` files, which start an MSX. You can also pick the machine with **File > New Project** and mount a cartridge in it, or start with `--system msx` or `--system msx2`.

## BIOS

None is needed, the free [C-BIOS](https://cbios.sourceforge.net/) is built in. It runs cartridges but has no BASIC. For BASIC, and the few cartridges that use it, mount the 32 KB BIOS of a real machine under **Mount Points > BIOS and BASIC**, and for an MSX2 also its 16 KB sub ROM.

## Cartridges

Up to 4 MB. The mapper is found from the contents. If a game does not start, choose another one under **View → Machine → Mapper**: No mapper, Konami, Konami SCC, ASCII 8 KB and 16 KB (also with save RAM), Game Master 2, R-Type and others. For a game that saves to its cartridge, choose the mapper with save RAM; the saves are then kept on disk.

## Second Slot

Mount another cartridge there, or choose the Konami Sound Cartridge under **View → Machine → Second slot without a cartridge**.

## Settings

In **View → Machine**: the region sets the picture to 60 Hz (International, Japan) or 50 Hz (Europe), and the character set.

## Joystick

Arrow keys, Z = trigger A, X = trigger B. The arrow keys are also the cursor keys of the computer, which many games use instead, with Space to fire.

## Keyboard

Keys are mapped by position. These have other names:

| MSX key | PC key |
|---------|--------|
| GRAPH | Left Alt |
| CODE / KANA | Right Alt |
| SELECT | Page Up or End |
| STOP | Page Down or Pause |
| CLS/HOME | Home |
| BS | Backspace |
| Dead key | The key between left Shift and Z |

## Known Limitations

- No tape, disk drive, MSX-MUSIC, mouse or printer yet
- The settings in the clock chip of the MSX2 are lost when the emulator closes
- No MSX2+ or turbo R

For technical details, see [crates/systems/msx/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md).

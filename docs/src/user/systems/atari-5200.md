---
title: "Atari 5200"
seo_title: "Atari 5200 Emulator: Status and Cartridges | Hemulator"
description: "Atari 5200 in Hemulator: cartridge sizes, the built-in BIOS, analog sticks and keypads for four players, and known limitations."
parent: "Supported Systems"
nav_order: 12
---

# Atari 5200

> Guide: [Play Atari 5200 games without a BIOS file](../../guides/atari-5200-emulator.md)

**Status**: ✅ Fully Working

Cartridge games, prototypes and homebrew run. All 47 tests of the Acid5200 hardware test suite pass.

The Atari 5200 (1982) is a console built from the chips of the Atari 400/800 home computers.

## Files

Raw dumps (.a52, .bin) and images with a `CART` header (.car). Files named .bin or .rom are recognized by their contents.

## BIOS

Not needed. The free 5200 OS from the Altirra emulator is built in; an original 2 KB BIOS can be mounted instead.

## What Works

- **CPU**: 6502C @ 1.79 MHz (NTSC) with undocumented instructions, decimal mode and the exact bus cycles of each instruction
- **ANTIC**: All display list modes, scrolling, display list and vertical blank interrupts, WSYNC, and the DMA cycles taken from the CPU
- **GTIA**: Players and missiles with collisions, priorities, the 9- and 16-color modes, and register changes in the middle of a line
- **POKEY**: Four sound channels with all distortions, 16-bit and high-pass modes, timers, keypad scanning and analog sticks
- **Cartridges**: 4, 8, 16 (one or two chips), 32 and 40 KB (Bounty Bob), and Super Cart 64-512 KB
- **Controllers**: Up to four, with analog stick, two fire buttons and keypad
- **Trackball**: choose it as controller 1 in the Machine section of the property pane, and roll it with the mouse (Centipede, Missile Command). The mouse buttons fire
- **Debugger** and **save states**
- 336×240 picture, including the border

## Known Limitations

- The expansion port and light pen are not emulated (no released 5200 product used them)

## Controls

See [Atari 5200 Controller Input](../controls.md#atari-5200-controller-input).

For technical details, see [crates/systems/atari5200/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari5200/README.md).

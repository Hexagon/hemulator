---
title: "CHIP-8"
seo_title: "CHIP-8, SUPER-CHIP and XO-CHIP Emulator | Hemulator"
description: "CHIP-8, SUPER-CHIP and XO-CHIP in Hemulator: which programs run, the keypad on your keyboard, and known limitations."
parent: "Supported Systems"
nav_order: 19
---

# CHIP-8

**Status**: ✅ Fully Working

CHIP-8 of the COSMAC VIP (also with two pages, 64x64), CHIP-48, SUPER-CHIP and XO-CHIP programs run.

## Files

`.ch8` and `.c8`, up to 65,024 bytes

## What Works

- The right interpreter for each program. The members of the CHIP-8 family treat some instructions differently, and programs depend on it. Known programs are looked up in the [CHIP-8 database](https://github.com/chip-8/chip-8-database), which also gives their speed; for others, the instructions they use decide
- SUPER-CHIP: 128x64 pixels, scrolling, 16x16 sprites, large digits
- XO-CHIP: four colors, 64 KB of memory, sampled sound with variable pitch
- Save states (**Emulation → Save State**)

## Controls

Arrow keys, Space and Enter, or a gamepad, press the keys that the program uses for directions and buttons. For programs that are not in the database, they are 5, 7, 8, 9 (directions), 6 and 4. The whole hexadecimal keypad is at the left of the keyboard, and everything can be changed in [Input Configuration](../controls.md#input-configuration):
```
CHIP-8 Keypad:     Keyboard Mapping:
1 2 3 C            1 2 3 4
4 5 6 D      →     Q W E R
7 8 9 E            A S D F
A 0 B F            Z X C V
```

## Known Limitations

- Programs for the Mega-CHIP are not supported
- Machine code of the COSMAC VIP inside a program (instruction 0NNN) is not run
- The interpreter runs a number of instructions per frame, whatever each of them would take on the original machine

For technical details, see [crates/systems/chip8/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/chip8/README.md).

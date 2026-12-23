---
title: "Sega SC-3000 and SG-1000"
seo_title: "Sega SC-3000 and SG-1000 Emulator with BASIC and Tape"
description: "Emulate the Sega SC-3000 home computer and SG-1000 console on Windows and Linux: type BASIC, load and save cassette tapes, and play cartridges."
parent: "Guides"
nav_order: 3
---

# Sega SC-3000 and SG-1000 Emulator

The SC-3000 was Sega's home computer from 1983, and the SG-1000 the console version of the same hardware. Hemulator emulates both on Windows and Linux, with the keyboard and the cassette recorder of the computer. No BIOS is needed.

![A BASIC program loaded from tape on the SC-3000 in Hemulator](/img/sc-3000-basic-tape.png)

## Start a Cartridge

1. [Download Hemulator](../download.md) and start it.
2. Press **Ctrl+O** and open a cartridge image. `.sc` files start the SC-3000 and `.sg` files the SG-1000.

If a program does not react to the controls, it was probably made for the other machine. Choose it under **File → New Project**, or start with `hemu --system sc3000 file.sg`.

## Write a BASIC Program

BASIC was sold on a cartridge, so you need an image of one, such as BASIC Level III. Open it as an SC-3000 cartridge and type:

```
10 PRINT "HELLO, WORLD!"
20 GOTO 10
RUN
```

**Escape** is the BREAK key and stops the program. Keys are placed as on the original keyboard, so `"` is **Shift+2** and `(` is **Shift+8**. The [key table](../user/systems.md#sg-1000-and-sc-3000) has the special keys, such as FUNC and GRAPH.

## Load and Save Tapes

1. Open **View → Mount Points**. Mount a recording as **Cassette tape**, or make an empty one with **New...**.
2. In BASIC, type `LOAD`, or `SAVE "NAME"`.

The tape runs by itself while the computer loads or saves, so there are no buttons to press. `.wav` files can be both loaded and recorded. `.bit` files can be loaded only.

## Play SG-1000 Games

| SG-1000 | Keyboard |
|---------|----------|
| Joystick | Arrow keys |
| Left / right button | Z / X |
| PAUSE on the console | Enter |

Gamepads work too. Cartridges with extra RAM, games on the Taiwanese MSX adapter and banked homebrew up to 4 MB are recognized from their contents.

## Accuracy

About 100 homebrew games, Monaco GP, Choplifter and BASIC Level III were compared with MAME, both picture and sound. The CPU core is checked instruction by instruction with the SingleStepTests suite for the Z80.

**Not emulated**: the SF-7000 disk station, the printer, and moving the pen of the Terebi Oekaki graphic board. The machine always runs at 60 Hz.

More details: [SG-1000 and SC-3000 in Supported Systems](../user/systems.md#sg-1000-and-sc-3000).

---
title: "Starling-16 hardware and C"
seo_title: "Starling-16 Hardware, Memory Map and C Programming"
description: "The hardware of the Starling-16: a 68000 with two HuC6270 video chips. Memory map, ROM format, and how to write games for it in C."
parent: "Guides"
nav_order: 6
---

# The Starling-16 Inside

The console never existed, but all of its chips did. Hemulator emulates them as in the [PC Engine](../user/systems/pc-engine.md) and the [Mega Drive](../user/systems/mega-drive.md), so a game runs as it would on such a machine. Nobody has built one yet.

## The Chips

| Part | What |
| --- | --- |
| Processor | 68000 at 10.74 MHz ([reference](../references/68000.md)) |
| RAM | 256 KB |
| Video | Two HuC6270 with 64 KB each ([reference](../references/huc6270.md)), a HuC6202 that puts their pictures over each other, and a HuC6260 with 512 colors |
| Sound | The sound generator of the HuC6280: six voices, two with noise ([reference](../references/huc6280.md)) |
| Saves | EEPROM with 8 KB, as the 24C65 ([reference](../references/storage-chips.md)) |
| Cartridge | ROM of up to 4 MB |
| Pads | Two, with the buttons of the SNES pad |

## Memory Map

| Address | |
| --- | --- |
| `$000000`-`$3FFFFF` | ROM |
| `$800000`, `$800002` | First HuC6270: register number and status, data |
| `$800010`, `$800012` | Second HuC6270 |
| `$800021`-`$80002D` | HuC6202, a register on every odd address |
| `$800041`-`$80004B` | HuC6260, the same way |
| `$800061`-`$800073` | Sound generator, the same way |
| `$800080`, `$800082` | Pads. From bit 15: B, Y, Select, Start, up, down, left, right, A, X, L, R |
| `$800091` | EEPROM: bit 0 is the data line and bit 1 the clock |
| `$8000C1` | Page of 256 KB where the ROM starts after the instruction `RESET` |
| `$800100`-`$8001FF` | Data of the first HuC6270 again, for `MOVEM` |
| `$800200`-`$8002FF` | Data of the second HuC6270 again |
| `$FC0000`-`$FFFFFF` | RAM |

An access takes four clocks. The first HuC6270 interrupts on level 6 and the second one on level 4, with autovectors. The buttons are read once in every frame.

A program that does not use the library has the whole machine for itself: a ROM only needs the vectors of the 68000 at its start, and `STARLING` at address `$100`. A title of up to 32 letters can be at `$110`.

## What the Library Uses

A game in Lua, and one in C that uses the library, has this in memory:

| Address | |
| --- | --- |
| `$000200` | A jump to each function of the library |
| `$010000` | The game |
| `$FC0000`-`$FEF3FF` | Variables in C, tables and texts |
| `$FEF400`-`$FFDFFF` | The library, and the variables of a game in Lua |
| `$FFE000`-`$FFFFFF` | Stack |

The first HuC6270 shows the drawings and the last 64 sprites. The second one shows the map and the other sprites. After `behind`, the map is on the first one and the drawings on the second one. The chip with the drawings interrupts where a strip begins. If there are layers, they are its sprites, and the first one shows the other sprites, up to 64.

## The Program `starling`

It is made from the source of Hemulator, with [Rust](https://rust-lang.org): `cargo install --path crates/systems/starling`.

| Command | |
| --- | --- |
| `starling build game.s16 game.rom` | Make a ROM of a game in Lua |
| `starling new folder` | Make a project for a game in C |
| `starling art art.s16 art.s` | Make assembly of pictures, maps and tunes |

Hemulator opens ROMs if their name ends with `.s16`, too.

## Games in C

You need GCC for the 68000, such as `m68k-elf-gcc`, and `make`.

1. `starling new mygame` makes a folder with a small game.
2. `make` in that folder makes `game.rom`.
3. Rename it to `game.s16` and open it in Hemulator.

> This part is new, and the project has not been tried with every version of GCC. Please [report](https://github.com/Hexagon/hemulator/issues) what does not work.

The functions are the same as in [Lua](starling-16-lua.md), with these differences:

| Lua | C |
| --- | --- |
| `spr(1, x, y)` | `spr(1, x, y, 0, 0, 0, 1, 1);` All values have to be given |
| `print("HI", 8, 8)` | `print("HI", 8, 8, 7, 1, NONE);` |
| `btn("left")` | `btn(LEFT, 1)` |
| `btn("a")` | `btn(BUTTON_A, 1)` |
| `sfx("coin")` | `sfx(SOUND_COIN, 5);` |
| `tone(0, "A4")` | `tone(0, 440, 10, SQUARE, FIXED(0.5));` |
| `image("hills")` | `image(&hills, 0, 0);` |
| `layer("trees", x, 80)` | `layer(&trees, x, 80, 0);` |
| `x = 1.5` | `fixed x = FIXED(1.5);` |
| `x * y` with fractions | `fixed_mul(x, y)` |
| `x / y` with fractions | `fixed_div(x, y)` |
| `flr(rnd(6))` | `rnd(FIXED(6)) >> 16` |

`fixed` is a number with 16 bits behind the point. Pictures, images, layers, maps and tunes are in `art.s16`, written as in Lua. A map, image, layer or tune has its name in C as well: `extern const char tune[];`, `extern const struct image hills;` and `extern const struct layer trees;`.

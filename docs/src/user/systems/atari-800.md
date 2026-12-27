---
title: "Atari 400/800, XL and XE"
seo_title: "Atari 800XL and 130XE Emulator, No BIOS | Hemulator"
description: "Atari 400/800, XL and XE in Hemulator: programs, disks, tapes, cartridges, the built-in OS and BASIC, keyboard, joysticks and known limitations."
parent: "Supported Systems"
nav_order: 13
---

# Atari 400/800, XL and XE

**Status**: 🚧 In Development

The 8-bit home computers of Atari (1979-1992), under the name **Atari 8-bit**. Programs, disks, tapes and cartridges start, and all 57 tests of the Acid800 hardware test suite pass, but it has not been checked with commercial games yet.

## Files

| Kind | Extensions |
|------|------------|
| Programs | `.xex`, `.obx`, and Atari programs named `.com` or `.exe` |
| Disks | `.atr`, `.xfd` |
| Tapes | `.cas` |
| Cartridges | `.car`, and dumps with 8 or 16 KB in `.rom` or `.bin` |

Open a file and it starts. Other cartridge dumps without a header start with `hemu --system atari800 game.rom`.

## BIOS

None is needed. The free AltirraOS and Altirra BASIC are built in. If a program does not run with them, mount the original ROM under **Mount Points > Operating system**: 10 KB for the 400/800, 16 KB for the XL and XE. A file named `atarixl.rom` next to the game is used by itself.

## Models and Settings

In **View → Machine**:

- **Model**: 400/800 with 48 KB, 800XL with 64 KB (the default), 130XE with 128 KB, or an XE with 320 KB. Some early games only run on the 800.
- **Region**: NTSC or PAL, each with its own colors. Many European games and demos need PAL.
- **BASIC**: off when a game is started, as games need the memory, and on when nothing is. Turn it on for programs written in BASIC.
- **Fast disk drives**: disks load at once. Turn it off if a disk does not work.
- **Controllers**: joysticks or paddles.
- **NTSC artifact colors**: some games draw fine patterns that turn into colors on an American television. Which color comes first differs between computers, so there are two choices. Off by default.
- **Cartridge board**: found from the header or the size. If a cartridge does not start, choose another one.

## Disks

Four drives. The computer starts from the first; after that you can change disks while a program runs. **New...** makes an empty disk, which has to be formatted from a DOS. What is written is saved in the file.

## Tapes

A tape starts by itself, at the speed of a real one, so a game takes minutes. Hold **Tab** with Right Ctrl to go faster. To load a BASIC program, turn BASIC on, reset, and type `CLOAD`.

## Keyboard

Letters, digits and most signs are where they are on your keyboard. These differ:

| Atari key | PC key |
|-----------|--------|
| OPTION, SELECT, START | F2, F3, F4 |
| RESET | F5 |
| HELP | F6 |
| BREAK | F7 or Pause |
| Inverse video | The key left of 1 |
| `<` and `>` (Clear, Insert) | `[` and `]` |
| `+` and `*` | `'` and `\` |
| Cursor (CTRL with `-` `=` `+` `*`) | Arrow keys |

Shift gives what is on the keys of the Atari, for example `"` on 2.

## Joysticks and Paddles

Arrow keys, and Z or left Alt to fire. The keys also type on the computer. With paddles, click the picture and move the mouse: sideways for the first paddle, up and down for the second, with the left and right button. Left and right on a gamepad turn one, too.

## What Works

- All graphics modes, players and missiles, scrolling, and changes in the middle of a line
- Four sound channels, and the speaker
- Extended memory, also for the video chip on the 130XE
- 24 types of cartridges with up to 4 MB, such as XEGS, MegaCart, OSS, Williams, Atarimax and SpartaDOS X
- **Debugger** and **save states**

## Known Limitations

- Copy-protected disks do not work (`.atx` files cannot be opened)
- Tapes with turbo formats do not load, and nothing can be recorded
- No printer, modem or light pen, and no fast drives such as the Happy or Speedy

For technical details, see [crates/systems/atari800/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari800/README.md).

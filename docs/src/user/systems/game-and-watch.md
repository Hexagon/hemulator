---
title: "Game & Watch"
seo_title: "Game & Watch Emulator: MAME Sets and .gw Files | Hemulator"
description: "Play Game & Watch and Elektronika handhelds in Hemulator from MAME ROM sets or .gw files. What works and what is missing."
parent: "Supported Systems"
nav_order: 7
---

# Game & Watch

**Status**: ✅ Functional

Nintendo's Game & Watch handhelds (1980–1991), the Elektronika games made in the Soviet Union, and LCD games by Tiger (1988–1996), Konami (1989–1991) and Tronica (1982–1983). All of them run on a small Sharp microcontroller with a watch crystal.

## Hardware

- **CPU**: Sharp SM500, SM5A, SM510, SM511 and SM512, 4-bit @ 32.768 kHz
- **Display**: LCD segments, on one or two screens
- **Audio**: piezo buzzer; the SM511 and SM512 play melodies from their own ROM

## Files

- **`.zip`**: a MAME ROM set such as `gnw_popeye.zip`, with the program and the `.svg` artwork. 159 games are known: 59 by Nintendo, 56 by Tiger, such as Mortal Kombat, Sonic The Hedgehog and Street Fighter II, 20 by Elektronika, 17 by Konami, such as Contra, Gradius and Teenage Mutant Ninja Turtles, and 7 by Tronica. Use sets that hold all files of the game (merged or non-merged)
- **`.gw`**: files made by LCD-Game-Shrinker, in all its variants (LZ4, ZLIB, LZMA, JPEG background). These also cover games from other makers

`.mgw` files from gw-libretro are not supported. They contain a simulation of the game in a script, not the program of the original chip. Hemulator says so when you open one.

## What Works

- All CPUs (SM500, SM5A, SM510, SM511, SM512), with picture and sound
- Button wiring for every known game, including two-player Micro Vs. System models
- LCD response time, so there is no flicker
- Save states and the debugger

## Known Limitations

- MAME's separate artwork archives with backdrops and cases are not used, so panorama and tabletop games lack their colors
- Raw program dumps without artwork are not supported

## Controls

See [Game & Watch Input](../controls.md#game-watch-input).

For technical details, see [crates/systems/gameandwatch/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gameandwatch/README.md).

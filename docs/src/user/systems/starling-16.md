---
title: "Starling-16"
seo_title: "Starling-16: a Made-Up 16-bit Console | Hemulator"
description: "Starling-16 is a made-up 16-bit console in Hemulator, with three built-in games. Write your own games for it in a text file."
parent: "Supported Systems"
nav_order: 20
---

# Starling-16

**Status**: ✅ Functional

A 16-bit console that never existed, made up for Hemulator. It comes with three games, and you can write your own in a text file.

## Files

`.s16`, plain text

## Built-in Games

Choose **File** > **New Machine** > **Other** > **Starling-16** and start it without a cartridge. Its menu has *Star Blaster*, *Brick Bounce* and *Pip's Big Jump*. Start and Select together go back to the menu.

## The Console

- 256x224 pixels, 256 colors, 60 frames per second
- 255 sprites of 16x16 pixels, and a map of 128x64 sprites
- Four voices for sound effects and tunes
- A pad with the same buttons as that of the SNES

## Your Own Games

A game is a program in a small language in the style of Lua, with its sprites below it in the same file. Mistakes are shown on the screen with their line. The [Starling-16 README](https://github.com/Hexagon/hemulator/blob/main/crates/systems/starling/README.md) has a first game to copy, and describes the whole language.

## Known Limitations

- No save states, and a game cannot save anything
- One player

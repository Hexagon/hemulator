---
title: "Starling-16"
seo_title: "Starling-16: a Made-Up 16-bit Console | Hemulator"
description: "Starling-16 is a made-up 16-bit console in Hemulator, built from real chips, with four built-in games. Write your own games for it in Lua or C."
parent: "Supported Systems"
nav_order: 20
---

# Starling-16

**Status**: ✅ Functional

A 16-bit console that never existed, made up for Hemulator from real chips of its time. It comes with four games, and you can make your own.

## Files

`.s16`, either a game in Lua as plain text, or a ROM

## Built-in Games

Choose **File** > **New Machine** > **Other** > **Starling-16** and start it without a cartridge. Its menu has *Star Blaster*, *Brick Bounce*, *Pip's Big Jump* and *Night Torque*, a motorcycle game with three scrolling levels. Start and Select together go back to the menu.

## The Console

- 68000 processor at 10.74 MHz with 256 KB of RAM
- 256x224 pixels, 512 colors, 60 frames per second
- Two video chips of the PC Engine family, with 64 sprites each
- Six voices
- Two pads with the same buttons as that of the SNES
- Saves on the cartridge

## Your Own Games

- **[Make a Starling-16 game](../../guides/starling-16-first-game.md)**, step by step
- **[Starling-16 Lua](../../guides/starling-16-lua.md)**, everything in the language
- **[Starling-16 hardware and C](../../guides/starling-16-machine.md)**

## Known Limitations

- The built-in games forget their best results when the console is turned off. Only games on a cartridge have saves
- Nobody has built the console yet, so games have only run in Hemulator
- The project for games in C has not been tried with a compiler yet
- Games for the Starling-16 of version 0.0.51 and earlier may need changes, since the language is stricter now

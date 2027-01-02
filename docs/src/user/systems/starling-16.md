---
title: "Starling-16"
seo_title: "Starling-16: a Made-Up 16-bit Console | Hemulator"
description: "Starling-16 is a made-up 16-bit console in Hemulator, built from real chips. Download games for it, or write your own in Lua or C."
parent: "Supported Systems"
nav_order: 20
aliases:
  - /guides/starling-16-first-game/
  - /guides/starling-16-lua/
  - /guides/starling-16-machine/
---

# Starling-16

**Status**: 🚧 Preview

> **The Starling-16 is not finished.** The machine and its language can still change, so games made now may need changes to run in later versions of Hemulator.

A 16-bit console that never existed, made up for Hemulator from real chips of its time. The Dream Machine revision adds a faster 68000, expanded RAM, Super FX and SPC700/S-DSP audio, four pads and an optional mouse. It has a site of its own, **[starling.56k.guru](https://starling.56k.guru)**, with games, guides and all about the hardware.

## Files

`.s16`, either a game in Lua as plain text, or a ROM

## Games

Download one from the [games page](https://starling.56k.guru/games/) and open it in Hemulator. Without a cartridge the console only shows a start screen.

## Your Own Games

- **[Make a Starling-16 game](https://starling.56k.guru/guides/starling-16-first-game/)**, step by step
- **[Starling-16 Lua](https://starling.56k.guru/guides/starling-16-lua/)**, everything in the language
- **[Starling-16 hardware and C](https://starling.56k.guru/guides/starling-16-machine/)**

If a game in Lua has a mistake, the console shows the line and what is wrong.

## Known Limitations

- The project for games in C has not been tried with a compiler yet
- Games and save states from this version may not work in later ones

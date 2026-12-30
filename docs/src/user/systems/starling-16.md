---
title: "Starling-16"
seo_title: "Starling-16: a Made-Up 16-bit Console | Hemulator"
description: "Hemulator is the first emulator for the Starling-16, a fictional 16-bit console made of real chips. It has four built-in games and runs your own."
parent: "Supported Systems"
nav_order: 20
aliases: [/guides/starling-16-first-game/, /guides/starling-16-lua/, /guides/starling-16-machine/]
---

# Starling-16

**Status**: ✅ Functional

A fictional 16-bit console, made up from real chips of its time. Hemulator is the first emulator that runs it.

**Everything about the console is on its own site, [starling.56k.guru](https://starling.56k.guru)**: how to make games for it, the language, the hardware, and programs to download. This page is only about the console in Hemulator.

## Files

`.s16`, either a game in Lua as plain text, or a ROM

## Built-in Games

Choose **File** > **New Machine** > **Other** > **Starling-16** and start it without a cartridge. Its menu has *Star Blaster*, *Brick Bounce*, *Pip's Big Jump* and *Night Torque*, a motorcycle game with three scrolling levels. Start and Select together go back to the menu.

## Your Own Games

- **[Make a Starling-16 game](https://starling.56k.guru/guides/starling-16-first-game/)**, step by step
- **[Language reference](https://starling.56k.guru/guides/starling-16-lua/)**
- **[Hardware specification](https://starling.56k.guru/specification/)**

## Known Limitations

- The built-in games forget their best results when the console is turned off. Only games on a cartridge have saves
- Games for the Starling-16 of version 0.0.51 and earlier may need changes, since the language is stricter now

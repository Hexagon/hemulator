---
title: "Atari 2600"
seo_title: "Atari 2600 Emulator: Cartridges and Controllers | Hemulator"
description: "Atari 2600 in Hemulator: supported cartridge types, paddles, light gun, trackball and other controllers, and known limitations."
parent: "Supported Systems"
nav_order: 11
---

# Atari 2600

**Status**: ✅ Fully Working

Nearly all games run.

## Files

Raw binary (.a26, .bin). The cartridge type is found by looking at the contents.

## What Works

- CPU, TIA and RIOT emulated clock by clock, so effects made while the line is drawn come out right
- Sound with both channels
- Cartridges: 2-4 KB, F8/F6/F4 with and without RAM, FA, FA2, FE, E0, E7, F0, EF, DF, BF, 3F, 3E, 3E+, CommaVid, DPC (Pitfall II), Supercharger tape images, multicarts, several rare boards, and the ARM-based DPC+, CDF, CDFJ and CDFJ+ of newer homebrew games
- Joystick, two joysticks on a QuadTari, paddles, keypad, driving controller, Booster Grip, Genesis pad, light gun, trackball, Atari ST and Amiga mouse
- NTSC and PAL, chosen by the number of lines the game draws
- Save states (**State** menu)
- High scores that FA2 cartridges with 28 KB keep in flash memory, or that homebrew games keep in a SaveKey. It is always connected beside a joystick, Booster Grip or Genesis pad on the right

## Settings

The Machine section of the property pane (View menu) has the controllers, the television standard, the difficulty switches and the black and white switch. Paddles, keypads and light guns are recognized automatically in almost all games; choose them there if a game does not react. Trackballs and mice must always be chosen. Reset and Select are buttons, see [Controls](../controls.md#atari-2600-controller-input).

## Known Limitations

- A few rare boards (4A50, CTY, TVBoy, ELF, BUS, MovieCart) do not work
- Light gun shots can land a few pixels beside the pointer
- No voice units, so games find an AtariVox only as a SaveKey
- Flickering objects are how the games work: the console can only show a few at a time. The **Phosphor Persistence** display filter blends the frames like an old television

For technical details, see [crates/systems/atari2600/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari2600/README.md).

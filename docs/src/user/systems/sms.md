---
title: "Master System and Game Gear"
seo_title: "Sega Master System and Game Gear Emulator | Hemulator"
description: "Sega Master System and Game Gear in Hemulator: file formats, optional BIOS, NTSC and PAL, saves, controls and known limitations."
parent: "Supported Systems"
nav_order: 8
---

# Master System and Game Gear

**Status**: ✅ Fully Working

About 90 % of the Master System games run. The Game Gear uses the same core, with its own screen, colors, stereo sound and START button.

## Files

`.sms` for the Master System and `.gg` for the Game Gear. Files with another extension are recognized by the `TMR SEGA` header. A real BIOS is optional: mount one, or put it next to the game as `bios.sms`.

## What Works

- **CPU**: the complete Z80
- **Graphics**: backgrounds, and sprites with collisions and the limit of 8 on a line. 256×192 pixels, and 160×144 with 12-bit colors on the Game Gear
- **Sound**: SN76489 with three tones and noise, in stereo on the Game Gear
- **FM sound**: the YM2413 of the Japanese Master System. Games that know it play their music with it. Turn it off in **View → Machine** to hear them as on consoles sold elsewhere
- **Cartridges**: bank switching, and save RAM kept in `saves/<rom_hash>/saveram.srm`
- **NTSC and PAL**: files with a European region tag in their name, such as `(Europe)`, run at 50 Hz
- Two controllers on the Master System
- **Light Phaser**: choose it as controller 1 in the Machine section of the property pane, point with the mouse and shoot with its button (Safari Hunt, Operation Wolf)
- **Paddle**: choose it the same way, click on the picture and turn it with the mouse; its button is the left one (Alex Kidd: BMX Trial, Woody Pop)
- Save states

## Known Limitations

- No Sports Pad or 3-D glasses. The Light Phaser and the paddle work as controller 1 only
- No link cable for the Game Gear

## Controls

| Key | Master System | Game Gear |
|-----|---------------|-----------|
| Arrow keys | D-pad | D-pad |
| X | Button 1 | Button 1 |
| Z | Button 2 | Button 2 |
| Enter | PAUSE on the console | START |

The keys can be changed, see [Controls](../controls.md).

For technical details, see [crates/systems/sms/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/sms/README.md).

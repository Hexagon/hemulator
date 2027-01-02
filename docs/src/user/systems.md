---
title: "Supported Systems"
seo_title: "Hemulator Supported Systems and Compatibility"
description: "Status of every system in Hemulator, from NES, SNES and N64 to PlayStation, C64, MSX and PC/DOS, with a page for each of them."
parent: "User Manual"
nav_order: 5
has_children: true
---

# Supported Systems

Each system has its own page, with the files you can open, settings and known limitations. Games that players have tried are in the [compatibility list](../compatibility/index.md). Please [report how yours runs](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml), also when it runs well.

*Status last reviewed: January 2, 2027.*

✅ **Fully Working**: most games run correctly. ✅ **Functional**: playable, with known gaps. 🚧 **In Development**: runs some software. 🚧 **Preview**: can still change, so what you make for it may stop working.

## Nintendo

| System | Status | Needs BIOS | Main gaps |
|--------|--------|------|-----------|
| <a id="nes-nintendo-entertainment-system"></a>**[NES](systems/nes.md)** | ✅ Fully Working | No | Some rare cartridge boards |
| <a id="snes-super-nintendo-entertainment-system"></a>**[SNES](systems/snes.md)** | ✅ Functional | No | CX4 and other rare enhancement chips |
| <a id="n64-nintendo-64"></a>**[Nintendo 64](systems/n64.md)** | ✅ Functional | No | Full speed in heavy scenes on slow computers, Transfer Pak |
| <a id="game-boy-game-boy-color"></a><a id="game-boy--game-boy-color"></a>**[Game Boy](systems/game-boy.md)** | ✅ Fully Working | Optional | Link cable, Super Game Boy |
| **[Game Boy Color](systems/game-boy.md)** | ✅ Functional | Optional | Link cable, infrared port |
| <a id="gba-game-boy-advance"></a>**[Game Boy Advance](systems/gba.md)** | ✅ Functional | No | Link cable |
| **[Nintendo DS](systems/nintendo-ds.md)** | 🚧 In Development | No | Some 3D effects, sound capture |
| <a id="game-watch"></a><a id="game--watch"></a>**[Game & Watch](systems/game-and-watch.md)** | ✅ Functional | No | Case artwork, colors of panorama and tabletop games |

## Sega

| System | Status | Needs BIOS | Main gaps |
|--------|--------|------|-----------|
| <a id="sms-sega-master-system"></a>**[Master System](systems/sms.md)** | ✅ Fully Working | Optional | 3-D glasses, Sports Pad |
| **[Game Gear](systems/sms.md)** | ✅ Fully Working | Optional | Link cable |
| <a id="sg-1000-and-sc-3000"></a>**[SG-1000 and SC-3000](systems/sg-1000.md)** | ✅ Fully Working | No | Disk station, printer |
| <a id="mega-drive"></a>**[Mega Drive / Genesis](systems/mega-drive.md)** | ✅ Functional | No | Multitap, light guns, Mega-CD, 32X |
| <a id="saturn"></a>**[Saturn](systems/saturn.md)** | ✅ Functional | Optional | Few commercial games tried; MPEG card, light gun, multitap |

## Atari

| System | Status | Needs BIOS | Main gaps |
|--------|--------|------|-----------|
| <a id="atari-2600"></a>**[Atari 2600](systems/atari-2600.md)** | ✅ Fully Working | No | A few rare cartridge boards and controllers |
| <a id="atari-5200"></a>**[Atari 5200](systems/atari-5200.md)** | ✅ Fully Working | Optional | Light pen |
| <a id="atari-7800"></a>**[Atari 7800](systems/atari-7800.md)** | 🚧 In Development | Optional | Paddles, some homebrew cartridges |

## Other Consoles

| System | Status | Needs BIOS | Main gaps |
|--------|--------|------|-----------|
| <a id="ps1-sony-playstation"></a>**[PlayStation](systems/playstation.md)** | ✅ Functional | **Yes** | Not every game runs yet; multitap |
| <a id="pc-engine"></a>**[PC Engine / TurboGrafx-16](systems/pc-engine.md)** | 🚧 In Development | Only for CD games: system card | Few games tried yet, none on CD |
| <a id="colecovision"></a>**[ColecoVision](systems/colecovision.md)** | ✅ Functional | **Yes** | Keypad of player 2, Super Action Controllers |

## Computers

| System | Status | Needs BIOS | Main gaps |
|--------|--------|------|-----------|
| <a id="atari-800"></a>**[Atari 400/800, XL and XE](systems/atari-800.md)** | 🚧 In Development | Optional | Not yet checked with games; protected disks, turbo tapes |
| <a id="c64-commodore-64"></a>**[Commodore 64](systems/c64.md)** | ✅ Functional | **Yes** (ROMs) | Second drive, printer, some cartridge types |
| <a id="msx-and-msx2"></a>**[MSX and MSX2](systems/msx.md)** | ✅ Functional | Only for BASIC on the MSX2 | Printer |
| <a id="pc-dos-ibm-pc-xt"></a><a id="pcdos-ibm-pcxt"></a>**[PC (DOS and Windows)](systems/pc.md)** | ✅ Functional | Optional | games in Windows 98 and later little tested, connections to the PC from outside, recording sound |
| **[PC (64-bit)](systems/pc-64-bit.md)** | 🚧 In Development | No | Needs virtualization; no sound, network or 3D; Windows not tried |
| <a id="chip-8"></a>**[CHIP-8](systems/chip-8.md)** | ✅ Fully Working | No | Mega-CHIP |

## Made Up for Hemulator

| System | Status | Needs BIOS | Main gaps |
|--------|--------|------|-----------|
| <a id="starling-16"></a>**[Starling-16](systems/starling-16.md)** | 🚧 Preview | No | Not finished: games may need changes in later versions |

## See Also

- <a id="emulation-methods"></a>[Emulation Methods](systems/emulation-methods.md): which parts of each system are emulated at low or high level
- [Save States](save-states.md) and [Controls](controls.md) for all systems

---
title: "NES"
seo_title: "NES Emulator: Mappers, Saves and Limitations | Hemulator"
description: "How NES games run in Hemulator: 156 mappers, arcade games, light gun, four players, cheat codes, saves, PAL, and the boards that do not work yet."
parent: "Supported Systems"
nav_order: 1
---

# NES

**Status**: ✅ Fully Working

Most NES games run, with 156 mappers. 176 of 181 test ROMs that report as text pass.

## Files

`.nes` (iNES and NES 2.0) and `.unf` (UNIF). No BIOS is needed.

## What Works

- Full PPU (video) and APU (audio) emulation
- Save states (**Emulation → Save State**)
- Battery saves for cartridges whose header has the battery flag or whose board has an EEPROM, kept in `saves/<rom_hash>/saveram.srm`
- NTSC and PAL timing modes (auto-detected)
- Controller support with customizable key mappings
- **Light gun** (Zapper): point with the mouse and shoot with the left button. Known games, such as Duck Hunt, Hogan's Alley and Wild Gunman, get it by themselves
- **Four players**, with the Four Score or the adapter of the Famicom. Known games, such as Gauntlet II, get it by themselves
- **Power Pad**, the mat to run and dance on: its 12 spots are the keys **1** to **9**, **0**, **-** and **=**. Known games, such as World Class Track Meet and Dance Aerobics, get it by themselves
- **Arkanoid controller**: click on the picture, turn the knob with the mouse and press its button with the left one

What the game does not get by itself is under **View → Machine → Controllers**. A game is known by the name of its file, or by its header if that is NES 2.0.

## Picture Edges

A TV hid the outermost part of the picture, and some games leave things there that were not meant to be seen, such as lines that blink at the bottom or wrong colors at the sides. Turn on **View → Machine → Hide picture edges** to leave out 8 pixels at the top and at each side, and 16 at the bottom. It is off from the start, and arcade games always show the whole picture. A few games write text that low, and then a part of it is hidden too.

## Cheat Codes

Write codes under **View → Machine → Cheat codes**, with a comma between them, and press **Enter**. They work at once; delete the text to turn them off. A project keeps them, and otherwise the next game starts without codes.

| Kind | Example | |
|------|---------|---|
| Game Genie | `SXIOPO`, `ZEXPYGLA` | 6 or 8 letters |
| Address | `075A:09` | The game always reads 09 at address 075A |
| Address with a check | `91D9?CE:AD` | The game reads AD there instead of CE, and otherwise what is there |
| Pro Action Replay | `00075A09` | The same as `075A:09` |

Some codes only do something after a reset, such as the number of lives at the start. A code is for one version of a game: that of another region is often different.

## Arcade Games

Games of the **Vs. System**, the arcade machines with the insides of an NES, run too, with the colors of their own picture chips. They are known by their contents, whatever the header says.

**For one computer**: Atari R.B.I. Baseball, Battle City, Castlevania, Clu Clu Land, Dr. Mario, Duck Hunt, Excitebike, Freedom Force, Golf, The Goonies, Gradius, Hogan's Alley, Ice Climber, Mach Rider, Mighty Bomb Jack, Ninja Jajamaru-kun, Pinball, Platoon, Raid on Bungeling Bay, Slalom, Soccer, Star Luster, Super Mario Bros., Super Sky Kid, Super Xevious, Tetris, T.K.O. Boxing and Top Gun. Others, such as Gumshoe, need a NES 2.0 header.

These games have not been tested much, so tell us if one does not work. The PlayChoice-10, the other arcade machine with NES games, is not supported.

- **Select** throws in a coin, and **Start** starts. The first game needs one or two coins
- **View → Machine** has the eight switches inside the cabinet, which set things such as the difficulty and the price of a game; what each does differs from game to game. Press reset after a change
- **Picture chip** in the same place is for games that are not known. With the wrong one the colors are wrong or the game stops
- **Two computers**: the machines of Tennis, Baseball, Balloon Fight, Ice Climber, Mahjong and Wrecking Crew have two computers and two monitors, which are next to each other in the picture. Players 1 and 2 have the left side, 3 and 4 the right one, and each side takes its own coins. The switches are for both
- The ROMs of such a machine are often in two files, with names such as "Player 1 Mode" and "Player 2 Mode". Open either of them: the other one is found if it is in the same folder, with any name. Otherwise a message says that it is missing, and it can be mounted as **ROMs of the other computer**

## Cartridge Boards

These are supported:

| Mapper | Board |
|--------|-------|
| 0 | NROM, Family BASIC |
| 1, 155 | MMC1 (SxROM) |
| 105 | Nintendo World Championships 1990 (the contest takes 6 minutes and 15 seconds) |
| 2, 94, 180 | UxROM and its variants |
| 3, 185 | CNROM, also with copy protection |
| 4, 118, 119 | MMC3 (TxROM, TxSROM, TQROM) |
| 5 | MMC5 (ExROM), with its sound |
| 6, 8, 17 | Games changed for the copiers of Front Fareast |
| 7 | AxROM |
| 9, 10 | MMC2 and MMC4 |
| 11, 144 | Color Dreams |
| 13 | CPROM |
| 15, 51, 53, 59, 60, 200–204, 212, 213, 225–227, 229–231, 233–235, 242, 255 | Cartridges with many games. Some choose the game with the reset button |
| 16, 153, 159 | Bandai FCG-1/2 and LZ93D50, which can save to an EEPROM |
| 18 | Jaleco SS 88006 (samples that some play are missing) |
| 19 | Namco 129 and 163, with its sound |
| 21, 22, 23, 25 | Konami VRC2 and VRC4 |
| 24, 26 | Konami VRC6, with its sound |
| 28, 29 | Action 53 and Sealie Computing (homebrew) |
| 30 | UNROM 512 (homebrew), which can save to its flash memory |
| 32, 65 | Irem G-101 and H3001 |
| 33, 48 | Taito TC0190 and TC0690 |
| 34 | BNROM and NINA-001 |
| 37, 44, 45, 47, 49, 52, 205 | MMC3 with several games |
| 12, 114, 115, 121, 182, 187, 189, 245, 248, 254 | MMC3 with changes by makers of unlicensed games |
| 38, 39, 41, 46, 57, 58, 61, 62, 107, 177, 228, 240, 241, 246 | Unlicensed boards with simple logic, such as those of Caltron and Action 52 |
| 56, 83, 91, 117, 142, 193 | Unlicensed boards with a timer, or many banks |
| 90, 209, 211 | J.Y. Company |
| 133, 149, 150, 243 | Sachen |
| 99, 151 | Arcade machines (Vs. System) |
| 188 | Bandai Karaoke Studio, without its microphone |
| 40, 42, 43, 50 | Copies of the disk game Super Mario Bros. 2 |
| 64, 158 | Tengen RAMBO-1 |
| 66, 140 | GxROM, Jaleco JF-11 and JF-14 |
| 67, 68 | Sunsoft-3 and Sunsoft-4 |
| 69 | Sunsoft FME-7 and 5B, with its sound |
| 70, 152 | Bandai 74161/32 |
| 71, 232 | Camerica, Quattro |
| 72, 86, 87, 92, 101 | Jaleco boards with simple logic (samples that some play are missing) |
| 73, 75 | Konami VRC3 and VRC1 |
| 74, 192, 194, 195 | MMC3 with pattern ROM and RAM |
| 76, 88, 95, 154, 206 | Namco 108 family |
| 80, 82, 207 | Taito X1-005 and X1-017 |
| 85 | Konami VRC7, with its sound |
| 78, 97 | Irem and Jaleco boards with simple logic |
| 79, 113, 146, 148 | NINA-03/06, HES, Sachen |
| 89, 93, 184 | Sunsoft-1 and Sunsoft-2 |
| 210 | Namco 175 and 340 |

A cartridge with another board is refused with a message that names its mapper. Files whose headers are known to be wrong get the right board by themselves.

## Known Limitations

- **Remaining test ROM failures**: the colors that one console had right after power-on, three programs for a rare revision of the MMC3 whose files do not say so (they pass with a NES 2.0 header that does), and one that counts the reading errors of a pad while a sample plays, which a real console makes too
- **Unsupported boards**: for example Bandai Datach and the drawing board Oeka Kids. No games from disks for the Famicom Disk System
- **Samples** that some games by Jaleco play from a chip of their own are missing

For technical details, see [crates/systems/nes/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nes/README.md).

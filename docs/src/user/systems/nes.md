---
title: "NES"
seo_title: "NES Emulator: Mappers, Saves and Limitations | Hemulator"
description: "How NES games run in Hemulator: the 58 supported mappers, battery saves, NTSC and PAL, and the cartridge boards that do not work yet."
parent: "Supported Systems"
nav_order: 1
---

# NES

**Status**: ✅ Fully Working

Most NES games run, with 58 mappers. 84 of 92 test ROMs that report as text pass.

## Files

`.nes` (iNES). No BIOS is needed.

## What Works

- Full PPU (video) and APU (audio) emulation
- Save states (**State** menu)
- Battery saves for cartridges whose header has the battery flag or whose board has an EEPROM, kept in `saves/<rom_hash>/saveram.srm`
- NTSC and PAL timing modes (auto-detected)
- Controller support with customizable key mappings

## Cartridge Boards

These are supported:

| Mapper | Board |
|--------|-------|
| 0 | NROM, Family BASIC |
| 1, 155 | MMC1 (SxROM) |
| 2, 94, 180 | UxROM and its variants |
| 3, 185 | CNROM, also with copy protection |
| 4, 118, 119 | MMC3 (TxROM, TxSROM, TQROM) |
| 5 | MMC5 (ExROM), with its sound |
| 7 | AxROM |
| 9, 10 | MMC2 and MMC4 |
| 11, 144 | Color Dreams |
| 13 | CPROM |
| 16, 153, 159 | Bandai FCG-1/2 and LZ93D50, which can save to an EEPROM |
| 19 | Namco 129 and 163, with its sound |
| 21, 22, 23, 25 | Konami VRC2 and VRC4 |
| 24, 26 | Konami VRC6, with its sound |
| 30 | UNROM 512 (homebrew), which can save to its flash memory |
| 34 | BNROM |
| 66, 140 | GxROM, Jaleco JF-11 and JF-14 |
| 69 | Sunsoft FME-7 (the sound of the 5B is missing) |
| 70, 152 | Bandai 74161/32 |
| 71, 232 | Camerica, Quattro |
| 72, 86, 87, 92, 101 | Jaleco boards with simple logic (samples that some play are missing) |
| 73, 75 | Konami VRC3 and VRC1 |
| 76, 88, 95, 154, 206 | Namco 108 family |
| 78, 97 | Irem and Jaleco boards with simple logic |
| 79, 113, 146, 148 | NINA-03/06, HES, Sachen |
| 89, 93, 184 | Sunsoft-1 and Sunsoft-2 |

A cartridge with another board is refused with a message that names its mapper.

## Known Limitations

- **Timing Model**: CPU, PPU and APU are cycle-accurate (NMI hijacking, OAM DMA alignment, DMC). Background/sprite content is still fetched per scanline, so mid-scanline scroll or bank changes show on the next line
- **Remaining test ROM failures**: OAMDATA reads during sprite evaluation, DMC DMA bus conflicts, odd-frame dot skip edge case (see TODO.md)
- **Unsupported boards**: games with, for example, Konami VRC7, Namco 175/340, Bandai Datach, Taito or Irem G-101/H3001 boards do not start

For technical details, see [crates/systems/nes/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nes/README.md).

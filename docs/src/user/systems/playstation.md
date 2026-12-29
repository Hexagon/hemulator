---
title: "PlayStation"
seo_title: "PlayStation (PS1) Emulator: BIOS, Discs, Saves | Hemulator"
description: "PlayStation (PS1) in Hemulator: the BIOS it needs, disc images, memory cards, controllers, what works and known limitations."
parent: "Supported Systems"
nav_order: 14
---

# PlayStation

**Status**: ✅ Functional (games, demos and homebrew run, but not every game does yet)

The SCPH-1001 BIOS boots discs. Some games stop after their first screens.

## Files

| What | Files |
|------|-------|
| BIOS (required for discs) | 512 KB, `.bin` or `.rom` |
| Disc | `.cue` with one or more `.bin` files, `.chd`, `.bin` or `.img` with 2352-byte sectors, `.iso` with 2048-byte sectors |
| Program (PS-X EXE) | `.exe`, `.psexe` |
| Memory card | 128 KB images: `.mcr`, `.mcd`, `.mc` |

In the GUI, choose **File → New Project → PS1**, then mount the BIOS and the disc. From the command line:

```bash
# A disc
hemu --bios scph1001.bin game.cue

# A PS-X EXE. Test programs that do not use the BIOS also run without --bios
hemu --bios scph1001.bin game.exe
```

## Memory Cards

Without a mounted card, slot 1 uses `saves/ps1/memcard1.mcr`, which all games share like a real card. Writes are saved within 2 seconds. Loading a save state never changes what is on the cards.

## What Works

- **CPU and GTE**: complete, with the instruction cache and memory delays
- **Graphics**: a software rasterizer that gives the same pixels as the console, with dithering, transparency and the texture cache. The picture is drawn line by line
- **Sound**: all 24 voices with reverb, CD audio and XA
- **Movies** (MDEC)
- **CD-ROM**: single and double speed, all commands of retail consoles
- **Controllers**: digital pad, DualShock with analog sticks, and the light gun GunCon for games such as Time Crisis and Point Blank (**View → Machine → Controller 1**)
- **NTSC and PAL**, from the region of the BIOS
- Save states, of about 0.7 MB each

## Known Limitations

- **Controllers**: no multitap or mouse. The other light gun, the Konami Justifier, is not emulated, and the GunCon has not been tried with its games yet
- **Sound**: no XA emphasis, and no ADPCM from RAM ("sound map")
- **CD-ROM**: seek times are approximate. No multi-session discs, and no subchannel data beyond Q
- **Timing**: DMA, GPU and movie decoding times are averages and estimates. The CPU stands still during DMA bursts, and a drawing command starts only when the one before it is done

## Controls

See [PlayStation Controller](../controls.md#playstation-controller).

For technical details, see [crates/systems/ps1/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/ps1/README.md).

---
title: "PC Engine"
seo_title: "PC Engine and TurboGrafx-16 Emulator: Status | Hemulator"
description: "PC Engine, TurboGrafx-16 and SuperGrafx in Hemulator: HuCards and CD-ROM² discs, system card, saves, pads, settings, what works and known limitations."
parent: "Supported Systems"
nav_order: 15
---

# PC Engine / TurboGrafx-16

**Status**: 🚧 In Development

The console, the SuperGrafx and the CD-ROM² units are emulated, but only few games on cards and none on CD have been tried so far. Please [report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml) how games run.

The PC Engine (1987) from NEC and Hudson Soft is a small console with games on cards, called HuCards. In America it was sold as the TurboGrafx-16. The SuperGrafx (1989) is a later model with twice the graphics hardware and only a few games of its own. From 1988 there was a CD-ROM drive for the console, CD-ROM² (TurboGrafx-CD), and most of the later games came on CD.

## Files

HuCard images (`.pce`), and `.sgx` for SuperGrafx games. A `.bin` file works with `--system pcengine`. Images with a copier header, and those with the bits in the order of the American cards, are recognized.

If a SuperGrafx game has the extension `.pce`, choose the SuperGrafx in **View → Machine**.

CD-ROM² games: open the CUE sheet (`.cue`) with its `.bin`, `.iso` or `.wav` files next to it, or in a zip archive. An `.iso` of the data track alone also starts, without the music. Discs are recognized by their content.

## BIOS

HuCards need none. Games on CD need a **system card**, the card that was in the slot of the console when it played CDs. It is copyrighted and not included. Use a dump of your own:

- as `syscard3.pce` in the folder of the game, where it is found by its name (`syscard2.pce`, `syscard1.pce` and `bios.pce` too), or
- with `--bios <file>`, or
- in the mount point **System Card**

Version 3 runs all but the few unlicensed games that came with a card of their own.

## What Works

- **CPU**: HuC6280 @ 7.16 or 1.79 MHz with all instructions, timer and interrupts
- **Video**: Backgrounds, sprites, scrolling in the middle of the picture, all resolutions and 512 colors
- **SuperGrafx**: Two video controllers with priorities and windows, and 32 KB RAM
- **Sound**: Six channels with waveforms, samples, noise and frequency modulation, in stereo
- **HuCards** of all sizes, also the largest one with 2.5 MB, and the one with battery-backed RAM
- **CD-ROM²**: Drive, CD audio, sampled sound (ADPCM), fader, and the RAM of CD-ROM², Super CD-ROM² and the Arcade Card. Tested with free test programs
- **Saves**: Games that can save in the backup memory of a CD-ROM unit or Tennokoe 2 find it. Each game has its own
- **Controllers**: Up to four pads on a multitap, with two or six buttons
- **Debugger** and **save states**

## Settings

In **View → Machine**:

| Setting | Use |
|---------|-----|
| Console | PC Engine or SuperGrafx. **Automatic** decides by the extension of the file |
| Region | America runs games from both regions. Change it if a game refuses to start |
| Pads | Choose 6 buttons only for games that support them. Others react to buttons that you have not pressed |
| Multitap | Turn it off if a game does not react to the pad |
| Backup memory | Turn it off to play as on a console without accessories. The CD-ROM units always have it |
| CD-ROM² memory | **Arcade Card** runs everything. Choose less only to see a game as on an older unit |

## Known Limitations

- CD-ROM² has not been tried with a real system card and games yet
- How long the drive takes to find a place is an estimate, so scenes that follow the music can be a little off
- Discs cannot be changed while a game runs, and CD+G discs show no pictures
- Audio tracks in MP3, OGG or FLAC files, and CHD images, are not supported
- The fifth player, the mouse and the pad with three buttons are not supported
- Colors are pure RGB, a little different from those on a television

## Controls

See [PC Engine Controller Input](../controls.md#pc-engine-controller-input).

For technical details, see [crates/systems/pcengine/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pcengine/README.md).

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

CD-ROM² games: open the CUE sheet (`.cue`) with its `.bin`, `.iso` or `.wav` files next to it, or in a zip archive. A `.chd` file has all of the disc in one file. An `.iso` of the data track alone also starts, without the music. Discs are recognized by their content.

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
- **Games on two discs**: eject the disc under Mount Points while the game runs, and insert the other one
- **Saves**: Games that can save in the backup memory of a CD-ROM unit or Tennokoe 2 find it. Each game has its own
- **Memory Base 128**: The save unit that some later games on CD use. All games share it, as on the real one
- **Controllers**: Up to five pads on a multitap, with two, three or six buttons, and the mouse
- **Debugger** and **save states**

## Settings

In **View → Machine**:

| Setting | Use |
|---------|-----|
| Console | PC Engine or SuperGrafx. **Automatic** decides by the extension of the file |
| Region | America runs games from both regions. Change it if a game refuses to start |
| Pads | Choose 6 buttons only for games that support them. Others react to buttons that you have not pressed. With 3 buttons, III is a second Select or Run, for all games |
| Turbo for button I, II | The switches of the Turbo Pad: hold the button and it fires by itself, slow (about 7 shots per second) or fast (about 15) |
| Multitap | Turn it off if a game does not react to the pad |
| Mouse | Choose the place of the first or second pad, only for games that support it. Others see directions that you have not pressed |
| Backup memory | Turn it off to play as on a console without accessories. The CD-ROM units always have it |
| Memory Base 128 | Turn it on for games that save there |
| Colors | **RGB** shows the colors that the game chooses, **Composite** those that a television shows |
| CD-ROM² memory | **Arcade Card** runs everything. Choose less only to see a game as on an older unit |

## Known Limitations

- CD-ROM² has not been tried with a real system card and games yet
- How long the drive takes to find a place is an estimate, so scenes that follow the music can be a little off
- CD+G discs show no pictures
- A CUE sheet with audio tracks in MP3, OGG or FLAC files is not supported
- The mouse and the Memory Base 128 work in free test programs, but have not been tried with commercial games

## Controls

See [PC Engine Controller Input](../controls.md#pc-engine-controller-input).

For technical details, see [crates/systems/pcengine/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pcengine/README.md).

---
title: "PC Engine"
seo_title: "PC Engine and TurboGrafx-16 Emulator: Status | Hemulator"
description: "PC Engine, TurboGrafx-16 and SuperGrafx in Hemulator: HuCard files, saves, pads, settings, what works and known limitations. No BIOS needed."
parent: "Supported Systems"
nav_order: 15
---

# PC Engine / TurboGrafx-16

**Status**: 🚧 In Development

The console and the SuperGrafx are emulated, but have only been checked with test programs so far. Please [report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml) how games run.

The PC Engine (1987) from NEC and Hudson Soft is a small console with games on cards, called HuCards. In America it was sold as the TurboGrafx-16. The SuperGrafx (1989) is a later model with twice the graphics hardware and only a few games of its own.

## Files

HuCard images (`.pce`), and `.sgx` for SuperGrafx games. A `.bin` file works with `--system pcengine`. Images with a copier header, and those with the bits in the order of the American cards, are recognized.

If a SuperGrafx game has the extension `.pce`, choose the SuperGrafx in **View → Machine**.

## BIOS

Not needed. The console has none.

## What Works

- **CPU**: HuC6280 @ 7.16 or 1.79 MHz with all instructions, timer and interrupts
- **Video**: Backgrounds, sprites, scrolling in the middle of the picture, all resolutions and 512 colors
- **SuperGrafx**: Two video controllers with priorities and windows, and 32 KB RAM
- **Sound**: Six channels with waveforms, samples, noise and frequency modulation, in stereo
- **HuCards** of all sizes, also the largest one with 2.5 MB, and the one with battery-backed RAM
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
| Backup memory | Turn it off to play as on a console without accessories |

## Known Limitations

- CD-ROM² games do not run yet
- The fifth player, the mouse and the pad with three buttons are not supported
- Colors are pure RGB, a little different from those on a television

## Controls

See [PC Engine Controller Input](../controls.md#pc-engine-controller-input).

For technical details, see [crates/systems/pcengine/README.md](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pcengine/README.md).

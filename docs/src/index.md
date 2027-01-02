---
title: "Home"
seo_title: "Hemulator: Free Multi-System Emulator for Windows and Linux"
description: "Free, open source emulator for 23 systems in one program: NES, SNES, Game Boy, GBA, Atari 5200, SC-3000, a PC that runs Windows 95, and more."
nav_order: 1
---

<p align="center">
<img src="/img/icon.png" alt="" width="120" height="120">
</p>

# Hemulator: One Emulator for 23 Systems

Hemulator is a free, open source emulator for Windows and Linux. One program covers Nintendo, Sega and Atari consoles, home computers, and a PC that runs DOS, Windows 3.1 and Windows 95. Nearly all of them are playable; the [system list](user/systems.md) says what works and what is missing.

**[📦 Download for Windows](https://github.com/Hexagon/hemulator/releases/latest/download/hemu-windows-x86_64.msi)** | **[Linux and other downloads](download.md)** | **[🎮 Getting Started](user/getting-started.md)** | **[📋 Supported Systems](user/systems.md)**

![The Windows 95 desktop running in Hemulator](/img/windows-95-desktop.png)

*Microsoft Windows 95 screenshot [used with permission from Microsoft](https://www.microsoft.com/en-us/legal/intellectualproperty/copyright/permissions).*

## What Runs Today

| Status | Systems |
|--------|---------|
| ✅ Fully working | NES, Game Boy, Atari 2600, Atari 5200, Master System, Game Gear, SG-1000 / SC-3000, CHIP-8 |
| ✅ Functional, with known gaps | SNES, Game Boy Color, Game Boy Advance, ColecoVision, C64, MSX and MSX2, Mega Drive, N64, PlayStation, Saturn, Game & Watch, PC (DOS, Windows 3.1, Windows 95) |
| 🚧 In development | Atari 400/800, XL and XE, Atari 7800, Nintendo DS, PC Engine / TurboGrafx-16, PC (64-bit), Starling-16 (preview) |

The [system list](user/systems.md) has the details: what works, which files you can open and what is missing. The [compatibility list](compatibility/index.md) has the games that players have tried. **[Tell us how your game runs](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml)**, also when it runs well.

## Guides

- **[Run Windows 95 and Windows 3.1](guides/windows-95-3.1-emulator.md)** without looking for BIOS files
- **[Play Atari 5200 games](guides/atari-5200-emulator.md)** without a BIOS, with analog sticks and keypad
- **[Use the Sega SC-3000 and SG-1000](guides/sega-sc-3000-emulator.md)** with BASIC and cassette tapes

## Features

- **Save states**: 5 slots per game on [every system except the Nintendo DS and the PC (64-bit)](user/save-states.md)
- **Game server**: run the games on one computer, and [play them on a phone, tablet or TV](server/index.md) at home (not in the releases yet)
- **Gamepads**: Xbox, PlayStation, Switch and other pads for up to 4 players, or 5 on the PC Engine, [remappable per system](user/controls.md)
- **CRT filters**: scanlines, phosphor and full CRT
- **Disk images**: create floppies and hard disks for the PC, and save changes back to them
- **Shared folder**: use a folder on your computer as a drive in DOS and Windows
- **Internet in the PC**: through a [modem or a network card](user/systems/pc.md#modem-and-internet), without extra software
- **Debugging tools**: disassembly, memory, tile and palette viewers, breakpoints and [instruction traces](user/advanced.md)
- **Openness about accuracy**: the status bar shows whether each part is emulated at low or high level

## For Emulator Developers

Hemulator is written in Rust, with CPUs and chips as reusable parts.

- **[CPU and hardware references](references/index.md)**: how Hemulator emulates each CPU, sound, video and I/O chip, and how much of it is implemented
- **[SPC700 boot ROM and upload protocol](references/spc700-ipl-protocol.md)**, **[PC interrupt list](references/pc-interrupts.md)**, **[TIA registers](references/tia.md)**
- **[Architecture](developer/architecture.md)**, **[package format](developer/package-format.md)** and **[how to contribute](developer/contributing.md)**
- [Source code on GitHub](https://github.com/Hexagon/hemulator), [game reports](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml), [bug reports](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml) and [feature requests](https://github.com/Hexagon/hemulator/issues/new?template=feature_request.yml)

## Open Source Community Project

Hemulator is a **free and open source** community effort founded and maintained by GitHub users **[@Hexagon](https://github.com/Hexagon)** and **[@Oliodh](https://github.com/Oliodh)**. This project exists thanks to the passionate developers, contributors, and retro gaming enthusiasts who volunteer their time and expertise.

**🤝 Contributions are Crucial and Invaluable**

Every contribution, no matter how small, helps make Hemulator better:
- Game reports show what works and what needs fixing
- Bug reports help us identify and fix issues
- Feature requests guide development priorities
- Code contributions add new features and improve quality
- Documentation improvements help users and developers
- Testing and feedback ensure compatibility and usability

**We deeply value every contribution and contributor** - from first-time contributors to long-time maintainers. If you're interested in contributing, see our [Contributing Guide](developer/contributing.md).

**💝 Support the Project**

If you find Hemulator useful and want to support its development, consider sponsoring the maintainers:
- **[Sponsor @Hexagon on GitHub](https://github.com/sponsors/Hexagon)** - Your support helps sustain development and maintenance

All donations go directly to supporting the developers who volunteer their time to make Hemulator better.

## Development Resources

Hemulator's development relies on excellent documentation and resources from the emulation community:

**Technical Documentation**:
- [NESDev Wiki](https://www.nesdev.org/) - Comprehensive NES hardware documentation
- [Pan Docs](https://gbdev.io/pandocs/) - Game Boy technical reference
- [SMS Power!](https://www.smspower.org/) - Sega Master System documentation
- [SNESdev Wiki](https://snes.nesdev.org/) - SNES hardware documentation
- [N64brew](https://n64brew.dev/) - Nintendo 64 development resources
- [OSDev Wiki](https://wiki.osdev.org/) - PC/x86 hardware documentation

**Datasheets & Specifications**:
- CPU datasheets (6502, Z80, 65C816, MIPS, x86)
- Video and audio chip specifications
- Original system manuals and developer documentation

**Community Resources**:
- Emulation development forums and Discord servers
- Test ROMs and validation suites
- Open source emulator projects for reference

We are grateful to all these communities and resources that make emulation development possible. See our [CPU & Hardware References](references/index.md) section for detailed source attribution.

## License

Hemulator is open source software. See the [LICENSE](https://github.com/Hexagon/hemulator/blob/main/LICENSE) file for details.

It has some free software by others built in, under their own licenses. `THIRD-PARTY-LICENSES.txt` in each download has the full texts, also for the Rust libraries. The main ones:

- [Altirra](https://www.virtualdub.org/altirra.html) replacement ROMs for the [Atari 5200](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari5200/assets/README.md) and [Atari 800](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari800/assets/README.md), by Avery Lee
- [C-BIOS](https://cbios.github.io/) and [zerobas](https://github.com/andete/zerobas) for the [MSX](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/assets/README.md)
- Code from [parallel-rdp](https://github.com/Themaister/parallel-rdp) (MIT) and [ares](https://github.com/ares-emulator/ares) (ISC) for the [N64](https://github.com/Hexagon/hemulator/blob/main/crates/systems/n64/README.md)
- The list of Game & Watch games from [MAME](https://github.com/mamedev/mame) (BSD 3-Clause)
- Program data from the [CHIP-8 database](https://github.com/chip-8/chip-8-database) (MIT)

## Educational Purpose

This emulator is for educational purposes. Users must provide their own legally obtained ROM files. The project does not include or distribute any commercial games.

## Trademarks

Hemulator is an independent project. It is not affiliated with, sponsored by or endorsed by Nintendo, Sega, Sony, Atari, Commodore, Microsoft or any other company named on this site. Product names and trademarks belong to their owners and are used only to say what Hemulator is compatible with. Screenshots show software that belongs to its respective owners.

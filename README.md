<p align="center">
  <img src="assets/banner.jpg" alt="Hemulator: one emulator for 23 systems, written in Rust" width="100%">
</p>

# Hemulator

A free, open source emulator for consoles and computers, written in Rust. One program, `hemu`, runs all the [systems](#systems) below on Windows and Linux.

This README is about the repository. For downloads, the manual and what works in each system, see **[hemulator.56k.guru](https://hemulator.56k.guru)**:

- **[Download](https://hemulator.56k.guru/download/)** and [getting started](https://hemulator.56k.guru/user/getting-started/)
- **[Status of each system](https://hemulator.56k.guru/user/systems/)**, and [how each one is emulated](https://hemulator.56k.guru/user/systems/emulation-methods/)
- **[Compatibility list](https://hemulator.56k.guru/compatibility/)** with games that players have tried

## Systems

The name leads to the page for players, with status, files and known limitations. The code of each system has a README about how it works, how it was verified and its sources.

### PC and Home Computers

| System | What it is | Code |
|--------|------------|------|
| **[PC](https://hemulator.56k.guru/user/systems/pc/)** | From the XT to the Pentium III, for DOS and Windows | [`pc`](crates/systems/pc/) |
| **[PC (64-bit)](https://hemulator.56k.guru/user/systems/pc-64-bit/)** | **In development.** A virtual machine with UEFI, for 64-bit systems of today | [`pc64`](crates/systems/pc64/) |
| **[Commodore 64](https://hemulator.56k.guru/user/systems/c64/)** | Home computer, with disk drive, tapes and cartridges | [`c64`](crates/systems/c64/) |
| **[MSX and MSX2](https://hemulator.56k.guru/user/systems/msx/)** | Home computers built to a common standard | [`msx`](crates/systems/msx/) |
| **[Atari 400/800, XL and XE](https://hemulator.56k.guru/user/systems/atari-800/)** | Atari's 8-bit home computers | [`atari800`](crates/systems/atari800/) |

### Consoles

| System | What it is | Code |
|--------|------------|------|
| **[NES](https://hemulator.56k.guru/user/systems/nes/)** | Nintendo, 8-bit | [`nes`](crates/systems/nes/) |
| **[SNES](https://hemulator.56k.guru/user/systems/snes/)** | Nintendo, 16-bit | [`snes`](crates/systems/snes/) |
| **[Nintendo 64](https://hemulator.56k.guru/user/systems/n64/)** | Nintendo, 3D | [`n64`](crates/systems/n64/) |
| **[Game Boy and Game Boy Color](https://hemulator.56k.guru/user/systems/game-boy/)** | Nintendo, handheld | [`gb`](crates/systems/gb/) |
| **[Game Boy Advance](https://hemulator.56k.guru/user/systems/gba/)** | Nintendo, 32-bit handheld | [`gba`](crates/systems/gba/) |
| **[Nintendo DS](https://hemulator.56k.guru/user/systems/nintendo-ds/)** | Nintendo, handheld with two screens | [`nds`](crates/systems/nds/) |
| **[Game & Watch](https://hemulator.56k.guru/user/systems/game-and-watch/)** | Nintendo and others, handhelds with one game each | [`gameandwatch`](crates/systems/gameandwatch/) |
| **[SG-1000 and SC-3000](https://hemulator.56k.guru/user/systems/sg-1000/)** | Sega's first console, and the same machine as a computer | [`sg1000`](crates/systems/sg1000/) |
| **[Master System and Game Gear](https://hemulator.56k.guru/user/systems/sms/)** | Sega, 8-bit console and handheld | [`sms`](crates/systems/sms/) |
| **[Mega Drive / Genesis](https://hemulator.56k.guru/user/systems/mega-drive/)** | Sega, 16-bit | [`megadrive`](crates/systems/megadrive/) |
| **[Saturn](https://hemulator.56k.guru/user/systems/saturn/)** | Sega, 32-bit with CD | [`saturn`](crates/systems/saturn/) |
| **[Atari 2600](https://hemulator.56k.guru/user/systems/atari-2600/)** | Atari, 1977 | [`atari2600`](crates/systems/atari2600/) |
| **[Atari 5200](https://hemulator.56k.guru/user/systems/atari-5200/)** | Atari, 1982 | [`atari5200`](crates/systems/atari5200/) |
| **[Atari 7800](https://hemulator.56k.guru/user/systems/atari-7800/)** | Atari, 1986 | [`atari7800`](crates/systems/atari7800/) |
| **[PlayStation](https://hemulator.56k.guru/user/systems/playstation/)** | Sony, 32-bit with CD | [`ps1`](crates/systems/ps1/) |
| **[PC Engine / TurboGrafx-16](https://hemulator.56k.guru/user/systems/pc-engine/)** | NEC, with SuperGrafx and the CD-ROM units | [`pcengine`](crates/systems/pcengine/) |
| **[ColecoVision](https://hemulator.56k.guru/user/systems/colecovision/)** | Coleco, 1982 | [`colecovision`](crates/systems/colecovision/) |

### Fictional Consoles

| System | What it is | Code |
|--------|------------|------|
| **[Starling-16](https://hemulator.56k.guru/user/systems/starling-16/)** | **Preview.** A 16-bit console made up for Hemulator from real chips. Write games for it in Lua or C: **[starling.56k.guru](https://starling.56k.guru)** | [`starling`](crates/systems/starling/) |
| **[CHIP-8](https://hemulator.56k.guru/user/systems/chip-8/)** | A virtual machine from the 1970s for simple games, with its later variants | [`chip8`](crates/systems/chip8/) |

## Build and Run

You need [Rust](https://rustup.rs/), a C++ compiler and CMake. On Debian, Ubuntu and Raspberry Pi OS:

```bash
sudo apt-get install build-essential libasound2-dev libwayland-dev cmake pkg-config
```

```bash
git clone https://github.com/Hexagon/hemulator.git
cd hemulator
cargo run --profile release-quick -- path/to/game.nes
```

The profile `release-quick` builds fast after a change. Use `cargo build --release` for a program to keep: it ends up in `target/release/hemu`. Other platforms and 32-bit builds are in the [Contributing Guide](https://hemulator.56k.guru/developer/contributing/#build-dependencies).

## Repository Layout

| Path | Contents |
|------|----------|
| [`crates/core`](crates/core/) | `emu_core`: CPUs, sound, video and storage chips, disk and CD images, and the traits that all systems share |
| [`crates/systems`](crates/systems/) | One crate for each system |
| [`crates/frontend/common`](crates/frontend/common/) | `emu_frontend`: opens games, and handles media, projects and saves, without a window |
| [`crates/frontend/gui`](crates/frontend/gui/) | The program `hemu`: window, menus and debugging tools, with SDL2 and egui |
| [`crates/frontend/server`](crates/frontend/server/) | `hemu-server`: plays packaged machines on thin clients in the network |
| [`crates/stream`](crates/stream/) | `emu_stream`: sends picture and sound to a client and takes its input, for any program |
| [`crates/video`](crates/video/) | `emu_video`: H.264 by the graphics chip of the computer |
| [`crates/nat`](crates/nat/), [`crates/bridge`](crates/bridge/), [`crates/dialup`](crates/dialup/) | Router, bridge to the local network and internet provider for the emulated computers |
| [`crates/hypervisor`](crates/hypervisor/) | Virtual machines with several processors, the base for a PC of today (not in use yet) |
| [`docs`](docs/) | Source of the documentation site |
| [`test_roms`](test_roms/) | Free test programs, most with source |
| [`packaging`](packaging/) | Windows installer, the built-in sounds for MIDI, and the licenses of what is built in |
| [`workbench`](workbench/) | Try out x86 assembly under DOS |

[ARCHITECTURE.md](ARCHITECTURE.md) explains how the parts fit together.

## Development

One system builds and tests without the rest, which is much faster:

```bash
cargo test -p emu_nes
```

This checks what your changes affect, and must pass before a commit. CI checks the rest:

```bash
python3 .github/scripts/check.py
```

- **[Contributing Guide](https://hemulator.56k.guru/developer/contributing/)**: workflow, build profiles, tests and debugging
- **[AGENTS.md](AGENTS.md)**: rules for contributors and AI agents, such as allowed sources and which CI to run
- **[CPU and hardware references](https://hemulator.56k.guru/references/)**: each chip, and how much of it is implemented
- **[TODO.md](TODO.md)** and **[CHANGELOG.md](CHANGELOG.md)**: what is missing, and what has changed

## Contributing

Contributions are welcome. The easiest one is a **[game report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml)**: tell us how a game runs, good or bad. There are also forms for [bugs](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml) and [feature requests](https://github.com/Hexagon/hemulator/issues/new?template=feature_request.yml).

Founded and maintained by **[@Hexagon](https://github.com/Hexagon)** and **[@Oliodh](https://github.com/Oliodh)**, and built by volunteers.

## License

MIT, see [LICENSE](LICENSE). What is built in from others is listed in [third-party.txt](packaging/licenses/third-party.txt). The FreeDOS boot disks used for tests are separate works, mostly under the GPL: see [FREEDOS.md](test_roms/pc/FREEDOS.md).

Hemulator comes without commercial games. Use your own legally obtained files.

<p align="center">
  <img src="assets/banner.jpg" alt="Hemulator: one emulator for 23 systems, written in Rust" width="100%">
</p>

# Hemulator — Multi-System Console Emulator

A cross-platform, multi-system console emulator written in Rust. **NES emulation is fully working** with ~90% game coverage. **GBA emulation is functional** with most games working. **PC emulation is functional**: MS-DOS, Windows 3.1 and Windows 95 run. 23 systems are supported in various stages of development — see [System Status](#system-status) below.

## Features

- 🎮 **Multiple Systems**: 23 emulated systems — see [System Status](#system-status) for details
- 💾 **Save States**: 5 slots per game on every system except the Nintendo DS (Ctrl+1-5 / Ctrl+Shift+1-5)
- 🕹️ **Gamepads**: Xbox, PlayStation, Switch and other SDL GameController pads for up to 4 players, analog sticks included; remap keys and buttons per system in View → Input Configuration
- ⚙️ **Persistent Settings**: Customizable controls, window scaling, and project files
- 🖥️ **Cross-Platform GUI**: Built with SDL2 for Windows, Linux, and macOS
- 🎨 **CRT Filters**: GPU shaders at the resolution of the window (scan lines, phosphor, afterglow, LCD)
- 🎵 **Audio Support**: Integrated audio playback via rodio
- 📁 **ROM Auto-Detection**: Automatically detects ROM formats and system types
- 🖱️ **Modern Interface**: Menu bar, status bar, Inspector panel for debugging

## System Status

| System | Status | Coverage/Notes |
|--------|--------|----------------|
| **NES** | ✅ Fully Working | Most games, with 156 mappers; arcade games, light gun and four players; cycle-accurate CPU/PPU/APU, 176/181 accuracy test ROMs pass |
| **Game Boy** | ✅ Fully Working | CPU, picture and sound emulated cycle by cycle; passes the Mooneye and blargg tests for this model; nearly all cartridge types, saves and clock on disk |
| **Game Boy Color** | ✅ Functional | Same core with double speed, HDMA and colours; saves and clock on disk. No link cable or infrared port |
| **GBA** | ✅ Functional | Most games working; ARM7TDMI CPU, PPU, Flash/EEPROM/SRAM saves, save states |
| **Nintendo DS** | 🚧 In Development | Both CPUs, 2D graphics (backgrounds and sprites), sound, cartridge, saves, buttons and touch screen. New Super Mario Bros. reaches its title menu. No 3D yet |
| **CHIP-8** | ✅ Fully Working | CHIP-8, CHIP-48, SUPER-CHIP and XO-CHIP, found out per program |
| **Starling-16** | ✅ Functional | Made-up 16-bit console with a 68000 and real chips, and four built-in games; [write your own](https://hemulator.56k.guru/guides/starling-16-first-game/) in Lua |
| **SMS** | ✅ Fully Working | Z80 CPU, VDP, PSG, ROM banking; ~90% game compatibility |
| **Game Gear** | ✅ Fully Working | SMS-compatible; 160×144 viewport, 12-bit CRAM, GG I/O ports |
| **Game & Watch** | ✅ Functional | 159 handhelds by Nintendo, Tiger, Elektronika, Konami and Tronica from MAME ROM sets, and `.gw` files; picture, sound, melodies and save states. No case artwork |
| **ColecoVision** | ✅ Functional | Games run with the real BIOS (required); keypad, MegaCart cartridges, save states. No Player 2 keypad or expansion modules |
| **SG-1000 / SC-3000** | ✅ Fully Working | Joysticks, PAUSE, cartridge RAM and banked homebrew; SC-3000 computer with keyboard and tape (BASIC loads and saves). No disk station or printer |
| **MSX / MSX2** | ✅ Functional | Cartridges for both generations with 19 mappers, SCC and MSX-MUSIC sound, save RAM on disk, keyboard, two joysticks, mouse, 50 and 60 Hz; BASIC, tapes and disks. No BIOS needed, but BASIC on the MSX2 needs a real one. No printer |
| **Atari 2600** | ✅ Fully Working | TIA emulated clock by clock; nearly all cartridge types, incl. Pitfall II (DPC), Supercharger and ARM-based homebrew (DPC+, CDF); joysticks, paddles and trackball (mouse), keypads, light gun; NTSC and PAL |
| **Atari 5200** | ✅ Fully Working | Cycle-accurate CPU, ANTIC, GTIA and POKEY (Acid5200 47/47); all common cartridge types; no BIOS needed; analog sticks, keypads, 4 players |
| **Atari 400/800, XL, XE** | 🚧 In Development | Programs, disks, tapes and cartridges (24 boards); keyboard, joysticks and paddles, 48 to 320 KB, NTSC and PAL, save states; OS and BASIC built in, no BIOS needed. Cycle-accurate (Acid800 57/57), not yet checked with commercial games |
| **Atari 7800** | 🚧 In Development | CPU, MARIA (all graphics modes), TIA and POKEY sound, common cartridge types, NTSC and PAL, save states; no BIOS needed. DMA timing compared with the MiSTer core |
| **C64** | ✅ Functional | CPU, VIC-II, SID and CIAs emulated clock by clock; 1541 disk drive, tapes, cartridges with freezers and EasyFlash, REU and GeoRAM; PAL and NTSC. Needs the C64 ROMs. Joysticks, paddles and 1351 mouse. No second drive |
| **Mega Drive** | ✅ Functional | 68000, Z80, VDP, YM2612 and PSG run on one master clock; pads with six buttons, save RAM on disk, bank switching, NTSC and PAL. No EEPROM saves, light guns, Master System mode, Mega-CD or 32X |
| **Saturn** | ✅ Functional | Both SH-2 CPUs, SCU, VDP1, VDP2, sound CPU and SCSP, CD block (CUE/BIN/ISO/CHD), control pad and 3D pad, internal save memory, 4 MB RAM cartridge, save states; no BIOS needed. Few commercial games tried; no light guns, multitap, MPEG card or ROM cartridges |
| **PC Engine / TurboGrafx-16** | 🚧 In Development | HuC6280 CPU, video chips and sound emulated cycle by cycle, SuperGrafx, all HuCard types, multitap for five pads, pads with three and six buttons, mouse, saves in backup memory and Memory Base 128, save states. CD-ROM², Super CD-ROM² and Arcade Card with a system card (not included). Few games tried yet, none on CD |
| **SNES** | ✅ Functional | All PPU modes 0-7, sprites, DMA/HDMA; clock-accurate SPC700+S-DSP stereo audio; Super FX (GSU), SA-1 and S-DD1. No CX4 or other enhancement chips |
| **N64** | ✅ Functional | LLE CPU/RSP/pixel-accurate RDP + audio with JIT for CPU and RSP, passes n64-systemtest 3721/3721; save states, cartridge and Controller Pak saves on disk; heavy 3D scenes can run below full speed on slow computers. No Rumble Pak or Transfer Pak |
| **PS1** | ✅ Functional | CPU, GTE and GPU pass Amidog's and krom's test programs; discs (CUE/BIN/ISO/CHD) with CD audio and XA, FMV, pads incl. DualShock, memory cards, save states. Needs a BIOS. Not every game runs yet; no multitap, mouse, light guns or rumble |
| **PC/DOS** | ✅ Functional | 8086 to Pentium III CPU; MS-DOS 6.22 and FreeDOS boot, Windows 3.1 runs in standard and 386 enhanced mode (DOS prompt included), EMM386 works, Small Linux 0.8.1 boots to a shell, Windows 95 OSR2 installs and boots to the desktop; national keyboard layouts (å/ä/ö) via KEYB, serial mouse, x87 FPU, IDE hard disks and CD-ROM drive with audio tracks, a folder of the host as a drive, Super VGA with VESA modes, NVIDIA GeForce 3 (2D and 3D; Windows XP in-box driver not verified), 3dfx Voodoo and Voodoo2, PCI bus on the 486 and later, Sound Blaster 16 with OPL3 and General MIDI music, joysticks, modem with a built-in internet provider, network cards (NE2000, RTL8029, RTL8139), save states |

**Legend:**
- ✅ Fully Working - Production ready
- ✅ Functional - Playable, with known gaps
- 🚧 In Development - Partial functionality
- ⚠️ Experimental - Early development

## Emulation Methods

How each system is emulated. **LLE** (low-level): the hardware is modelled and the original code and firmware run on it. **HLE** (high-level): the emulator implements a component's behaviour or firmware itself. **Stub**: not emulated yet. **Interpreter / JIT**: how guest code is executed (JIT recompiles hot code to native code). The GUI shows the same information for the running system in the status bar (hover for details) and under Metrics in the property pane.

| System | CPU execution | Emulated at low level | High level / not yet emulated |
|--------|---------------|-----------------------|-------------------------------|
| **NES** | Interpreter | 2A03 CPU (cycle-accurate), PPU, APU, mappers | – |
| **Game Boy / Game Boy Color** | Interpreter | LR35902, PPU (dot by dot), APU, timer, DMA, bank controllers | HLE boot ROM (sets the state after it, no logo) unless a real one is mounted |
| **GBA** | Interpreter | ARM7TDMI, PPU, APU, DMA | HLE BIOS (SWI calls implemented by the emulator) |
| **Nintendo DS** | Interpreter | ARM946E-S (ARMv5TE, CP15) and ARM7TDMI, 2D engines, IPC, timers, DMA, cartridge bus, save chip | HLE BIOS (GBA SWI calls); cartridges start without the BIOS or firmware |
| **CHIP-8** | Interpreter | CHIP-8 VM (no real hardware) | – |
| **Starling-16** | Interpreter | 68000 (instruction level) | – |
| **SMS / Game Gear** | Interpreter | Z80, VDP, SN76489 | Real BIOS optional; built-in HLE BIOS otherwise |
| **Game & Watch** | Interpreter | SM500, SM5A, SM510, SM511 or SM512 with divider, buzzer or melody generator; LCD segments | – |
| **ColecoVision** | Interpreter | Z80, TMS9918A, SN76489, real BIOS (required) | – |
| **SG-1000 / SC-3000** | Interpreter | Z80, TMS9918A, SN76489AN, 8255 PPI (SC-3000) | – |
| **MSX / MSX2** | Interpreter | Z80A, TMS9918A or V9938 (with its commands), AY-3-8910 or YM2149, 8255 PPI, RP5C01 clock, cartridge mappers, Konami SCC, cassette, YM2413, WD2793 disk interface; built-in C-BIOS and zerobas or a real BIOS | – |
| **Atari 2600** | Interpreter | 6507, TIA, RIOT (cycle-accurate), cartridge hardware incl. DPC and the ARM7TDMI of DPC+/CDF | HLE Supercharger BIOS (loads are instant) and DPC+/CDF driver |
| **Atari 5200** | Interpreter | 6502C, ANTIC, GTIA, POKEY (cycle-accurate), BIOS (built-in Altirra replacement ROM or a real one) | – |
| **Atari 400/800, XL, XE** | Interpreter | 6502C, ANTIC, GTIA, POKEY (cycle-accurate), 6520 PIA, serial bus, OS (built-in AltirraOS or a real one) | Disk drives (commands of the drive; sectors at once unless turned off), loader for programs |
| **Atari 7800** | Interpreter | 6502C, MARIA, TIA sound, RIOT, POKEY on cartridges, real BIOS (optional) | Without a BIOS, cartridges start at once |
| **C64** | Interpreter | 6510, VIC-II, SID, CIAs (cycle-accurate), 1541 with its own 6502, real KERNAL, BASIC and character ROMs (required) | HLE disk loading (first program only) without a 1541 ROM |
| **Mega Drive** | Interpreter | 68000 (with prefetch), Z80, VDP (each memory access in its slot), YM2612, SN76489, pads with three and six buttons | – |
| **Saturn** | Interpreter | Two SH-2, SCU with DMA and DSP, VDP1, VDP2, 68EC000, SCSP with its DSP, real BIOS (optional) | HLE CD block and SMPC (command-level models of their firmware); HLE BIOS that starts the disc directly unless a real one is mounted |
| **PC Engine** | Interpreter | HuC6280 with its sound generator, HuC6270 and HuC6260 (dot by dot), HuC6202 (SuperGrafx), backup memory, pads, multitap, mouse and Memory Base 128, MSM5205 and registers of the CD-ROM units | CD-ROM drive (commands) |
| **SNES** | Interpreter | 65C816, PPU, SPC700, S-DSP, Super FX (GSU), SA-1 | HLE: DSP-1 |
| **N64** | JIT for CPU and RSP (Cranelift, x86-64/AArch64), interpreter on other hosts | VR4300, RSP running game microcode, pixel-accurate RDP, VI, AI | HLE PIF boot (IPL1/IPL2); the cartridge's IPL3 runs |
| **PS1** | Interpreter | R3000A, GTE, GPU, SPU, MDEC, real BIOS (required for discs) | HLE CD-ROM controller (command-level model of its firmware) |
| **PC/DOS** | Interpreter (keeps decoded instructions on the 386 and later; hot blocks of common instructions are recompiled with Cranelift on x86-64/AArch64) | 8086 to Pentium III, x87, MDA/Hercules/CGA/EGA/EXEGA-II/VGA/SVGA (Cirrus GD5446)/GeForce 3, 3dfx Voodoo and Voodoo2, chipset (PIC, PIT, DMA, FDC, KBC, RTC, PCI), IDE with an ATAPI CD-ROM drive, Sound Blaster 16 with OPL3 and a General MIDI synthesizer, Ensoniq AudioPCI, Gravis UltraSound, game port, NE2000, RTL8029 and RTL8139 network cards, parallel port | HLE BIOS and video BIOS (a real BIOS ROM can be mounted), built-in XMS/DPMI host, modem (its commands and sounds) with a built-in internet provider, router behind the network cards, printer |

## Documentation

- 📚 **[Complete Documentation Site](https://hemulator.56k.guru)** - User guides, developer references, system details
- 📖 **[User Manual](https://hemulator.56k.guru/user/)** - Controls, configuration, and usage
- 🏗️ **[Architecture Guide](ARCHITECTURE.md)** - System architecture and design patterns
- 🤝 **[Contributing Guide](https://hemulator.56k.guru/developer/contributing/)** - Development workflow
- 🤖 **[Agent Guidelines](AGENTS.md)** - CI requirements and implementation guidelines

## Quick Start

### For Users

**Windows**: download and run the [installer](https://github.com/Hexagon/hemulator/releases/latest/download/hemu-windows-x86_64.msi). A newer one upgrades the installed version.

Linux packages, portable Windows versions and 32-bit versions are on the [Releases](https://github.com/Hexagon/hemulator/releases) page.

### For Developers

**Linux Dependencies:**
```bash
sudo apt-get install build-essential libasound2-dev libwayland-dev cmake pkg-config
```

**Build and Run:**
```bash
# Clone the repository
git clone https://github.com/Hexagon/hemulator.git
cd hemulator

# Build (optimized for iterative development)
cargo build --profile release-quick

# Run the emulator
cargo run --profile release-quick -p emu_gui

# Or build for distribution
cargo build --release
./target/release/hemu path/to/game.nes
```

**Pre-commit Checks** (required before committing):
```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --profile release-quick
cargo test --workspace
```

### ARM / Raspberry Pi 5

The emulator supports ARM64 (aarch64) platforms including Raspberry Pi 5. 

**Pre-built ARM packages** are available from GitHub Actions or can be built locally:

```bash
# Option 1: Build natively on ARM device (Raspberry Pi 5, etc.)
cargo build --profile release-quick

# Option 2: Cross-compile from x86_64 Linux using 'cross'
cargo install cross --git https://github.com/cross-rs/cross
cross build --profile release-quick --target aarch64-unknown-linux-gnu

# Option 3: Use GitHub Actions workflow
# ARM64 packages (.tar.gz and .deb) are automatically built on tagged releases
```

**Dependencies on Raspberry Pi OS:**
```bash
sudo apt-get install build-essential libasound2-dev libwayland-dev cmake pkg-config
```

The ARM build produces both a standalone binary (`hemu`) and a Debian package (`hemu_*_arm64.deb`) for easy installation.

## Project Structure

```
hemulator/
├── crates/
│   ├── dialup/            # Internet provider for the modem of an emulated computer
│   ├── nat/               # Router with address translation (NAT) for network cards and the modem
│   ├── core/              # Shared CPU implementations, audio/graphics utilities, traits
│   ├── systems/           # System implementations (NES, GB, SNES, N64, PC, etc.)
│   │   ├── nes/           # Nintendo Entertainment System
│   │   ├── gb/            # Game Boy / Game Boy Color
│   │   ├── gba/           # Game Boy Advance
│   │   ├── nds/           # Nintendo DS
│   │   ├── chip8/         # CHIP-8 variants
│   │   ├── starling/      # Starling-16, a made-up console
│   │   ├── sms/           # Sega Master System
│   │   ├── colecovision/  # ColecoVision
│   │   ├── sg1000/        # Sega SG-1000
│   │   ├── msx/           # MSX and MSX2
│   │   ├── atari2600/     # Atari 2600
│   │   ├── atari5200/     # Atari 5200
│   │   ├── atari800/      # Atari 400/800, XL and XE
│   │   ├── atari7800/     # Atari 7800
│   │   ├── pcengine/      # PC Engine / TurboGrafx-16, SuperGrafx
│   │   ├── c64/           # Commodore 64
│   │   ├── gameandwatch/  # Game & Watch (Sharp SM5xx)
│   │   ├── megadrive/     # Sega Mega Drive / Genesis
│   │   ├── saturn/        # Sega Saturn
│   │   ├── snes/          # Super Nintendo
│   │   ├── n64/           # Nintendo 64
│   │   ├── ps1/           # Sony PlayStation 1
│   │   └── pc/            # PC, from the XT to the Pentium III
│   ├── frontend/common/   # Games, media, projects and saves, without a window
│   └── frontend/gui/      # GUI frontend (SDL2 + egui) - builds as 'hemu'
├── docs/                  # Documentation site source (ombryt)
├── ARCHITECTURE.md        # Architecture documentation
└── AGENTS.md              # Agent/CI guidelines
```

See [ARCHITECTURE.md](ARCHITECTURE.md) for detailed architecture information and the [documentation site](https://hemulator.56k.guru) for system-specific implementation details.

## Contributing

Contributions are welcome! The easiest one is a **[game report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml)**: tell us how a game runs, good or bad. Working games go on the [compatibility list](https://hemulator.56k.guru/compatibility/). For the rest, see:
- **[Contributing Guide](https://hemulator.56k.guru/developer/contributing/)** - Development workflow, coding standards, debug tools
- **[AGENTS.md](AGENTS.md)** - CI requirements and agent guidelines
- **[System READMEs](crates/systems/)** - Implementation details for each system

## License

MIT License - see the [LICENSE](LICENSE) file for details. What is built in from others is listed in [third-party.txt](packaging/licenses/third-party.txt). The FreeDOS boot disks used for tests are separate works, mostly under the GPL: see [FREEDOS.md](test_roms/pc/FREEDOS.md).

## Project Maintainers

Founded and maintained by **[@Hexagon](https://github.com/Hexagon)** and **[@Oliodh](https://github.com/Oliodh)**.

This is a free and open source community project. Contributions from the community are crucial and invaluable.

---

**Note**: This emulator is for educational purposes. Users must provide their own legally obtained ROM files. The project does not include or distribute any commercial games.

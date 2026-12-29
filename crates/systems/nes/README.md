# NES Emulation - Nintendo Entertainment System

This crate implements Nintendo Entertainment System emulation for the Hemulator project.

**For overall architecture**, see [ARCHITECTURE.md](../../../ARCHITECTURE.md)

## Current Status

The NES emulator is **fully working** with 156 mappers. 176 of the 181 text-reporting test ROMs from christopherpow/nes-test-roms pass (remaining failures are listed in TODO.md).

### What Works

- ✅ **CPU (6502)** - Complete instruction set from `emu_core::cpu_6502`
  - All official opcodes
  - 56 illegal/undocumented opcodes (LAX, SAX, DCP, ISC, SLO, RLA, SRE, RRA)
- ✅ **PPU (2C02)** - Full PPU emulation with background, sprites, scrolling
- ✅ **APU (RP2A03)** - Complete audio with all 5 channels
- ✅ **Mappers** - 156 mappers
- ✅ **Arcade** - Vs. System games with one computer or two: picture chips, coins, switches and protection (`src/vs.rs`, `src/picture_chip.rs`)
- ✅ **Controllers** - Pads, Zapper, Power Pad, Four Score, the four-player adapter of the Famicom, and both Arkanoid controllers (`src/input.rs`). The header of NES 2.0 or the name of the file chooses them
- ✅ **Cheat codes** - Game Genie, Pro Action Replay and plain addresses (`src/cheats.rs`). They change what the CPU reads
- ✅ **Hide picture edges** setting - leaves out what a TV hid (`INNER` in `src/lib.rs`): 8 pixels at the top and the sides, 16 at the bottom. Only the finished picture is cut, so save states and timing are the same
- ✅ **Save States** - The whole machine except the ROM, for all mappers (`src/save_state.rs`); 261 test ROMs go on identically after loading
- ✅ **Battery saves** - PRG RAM at $6000-$7FFF of cartridges with the battery flag, as the `SaveRam` mount point (8 KB)
- ✅ **PAL/NTSC** - Auto-detection and timing support

### Supported Mappers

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

A cartridge with another board is refused with a message that names its mapper.

Boards made of simple logic, and the chips by Bandai, Irem, Jaleco, Konami, Namco, Sunsoft, Taito and Tengen, share
one implementation in `src/mappers/board/`: `banks.rs` has the memory and its
windows, and each chip only moves them. What MMC5 adds to the background is in
`src/expansion.rs`; Namco 163 uses `Ppu::connect_tables` to swap patterns and
nametables. Its channels are mixed as their mean, and are 12 dB louder than those of
the console, or more if a submapper says so. A new board is an entry in `latch.rs` or
`multi.rs`, or a new chip there. What unlicensed boards add to MMC3 is in
`src/mappers/mmc3_outer.rs`.

## Architecture

### Component Structure

```
NesSystem
  └── NesCpu (wraps Cpu6502<NesMemory>)
      └── NesMemory (implements Memory6502)
          ├── 2KB CPU RAM
          ├── NES PPU (2C02)
          │   ├── 2KB VRAM (nametables)
          │   ├── 32-byte palette RAM
          │   ├── 8KB CHR memory
          │   └── 256-byte OAM (sprites)
          ├── NES APU (RP2A03)
          │   ├── Pulse 1 (with sweep)
          │   ├── Pulse 2
          │   ├── Triangle
          │   ├── Noise
          │   └── DMC
          ├── Controllers (2x)
          └── Mapper (cartridge banking)
```

### PPU Implementation

**Location**: `src/ppu.rs`, `src/ppu_renderer.rs`

The 2C02 PPU implements:

- **Scrolling**:
  - Proper loopy register system (v, t, fine_x)
  - Accurate PPUSCROLL ($2005) behavior with separate coarse/fine components
  - Correct PPUADDR ($2006) interaction with scroll registers
  - Shared write latch between $2005 and $2006
  - Nametable selection via v register bits 10-11 (hardware-accurate loopy registers)
  - v→t synchronization at scanline boundaries for mid-frame scroll changes
  
- **Rendering**:
  - 256x240 resolution (NTSC) / 256x240 (PAL)
  - Background rendering with attribute tables
  - 64 sprites (8x8 or 8x16 modes)
  - Accurate sprite 0 hit detection with all edge cases:
    - Checks for opaque pixel overlap
    - Respects x=255 boundary (no hit)
    - Respects left 8-pixel clipping
  - Sprite overflow detection (>8 sprites per scanline)
  - 8-sprite-per-scanline hardware limit
  - Correct sprite priority (front-to-back buffer fill)
  - `Ppu::tick` runs the chip for one dot: it reads the nametables and patterns in the order of the hardware and outputs one pixel, so that changes in the middle of a line work
  
- **Memory**:
  - 2KB internal VRAM for nametables (4KB for four-screen)
  - 32-byte palette RAM (8 background + 8 sprite palettes)
  - 8KB CHR memory (ROM or RAM)
  - 256-byte OAM (Object Attribute Memory)
  
- **Timing Model**: Cycle-accurate CPU/PPU/APU interleaving (PPU registers accessed on the right CPU cycle, NMI hijacking, OAM DMA alignment, repeated reads while the DMC takes the bus)
  - **NTSC**: 262 scanlines per frame (60.1 Hz refresh rate)
    - 240 visible scanlines (0-239)
    - Post-render scanline (240)
    - 20 VBlank scanlines (241-260)
    - Pre-render scanline (261)
  - **PAL**: 312 scanlines per frame (50.0 Hz refresh rate), with 3.2 PPU dots per CPU cycle instead of 3
    - 240 visible scanlines (0-239)
    - Post-render scanline (240)
    - 70 VBlank scanlines (241-310) - 3.3x longer than NTSC
    - Pre-render scanline (311)
  - **VBlank**: Starts at scanline 241 for both NTSC and PAL
  - **Timing Detection**: Automatic from iNES header (byte 9 for 1.0, byte 12 for 2.0); the GUI also treats iNES 1.0 files named "(E)", "(Europe)", "(EU)" or "(PAL)" as PAL, since most European dumps do not set byte 9. Save states from the other region can be loaded, and go on at the speed of the cartridge
  - **Dynamic Switching**: Can change timing mode at runtime via `set_timing()`

- **APU Timing**: Audio timing automatically adjusts to match ROM timing mode

### APU Implementation

**Location**: `src/apu.rs`

Uses reusable components from `emu_core::apu`:

- **Pulse 1 and 2** (`PulseChannel`, with the sweep unit of the NES in `src/apu.rs`): the sequence steps every 2 × (t + 1) CPU cycles. A channel is silent when its period is below 8 or the target of its sweep is above $7FF, also when the sweep is off
- **Triangle** (`TriangleChannel`): 32-step triangle wave, which stays at its level when it stops
- **Noise** (`NoiseChannel`): LFSR-based noise, with the periods of the NTSC or the PAL chip
- **DMC**: Delta modulation channel with full memory read support
  - Sample playback from CPU memory via DMA
  - Automatic memory reads at configurable sample rates
  - IRQ generation on sample completion
  - Loop support for continuous playback
  - The timer also runs during the CPU cycles that a read steals, and during the start of an interrupt

**Frame Sequencer**: 240Hz timing for envelopes, length counters, and sweep

**Audio Output**: 44.1 kHz, made while the machine runs
- The channels, and the sound of the cartridge, are clocked together with the CPU, one cycle at a time (`run_apu` in `src/lib.rs`, `NesBus::run_apu_to`). A register write changes the sound at the cycle of the write, which is what samples played through `$4011` and the DMC need
- Each cycle goes through the non-linear mixer of the console ([APU Mixer](https://www.nesdev.org/wiki/APU_Mixer)); the mean of about 40 cycles is one sample
- The samples wait in a buffer (`emu_core::apu::Sampler`) until the frontend takes them with `get_audio_samples`

**How the sound was verified** (December 2026)
- Record a ROM as a WAV file: `NES_GAME=rom.nes NES_FRAMES=600 NES_WAV=out.wav cargo test -p emu_nes --release audio_capture -- --ignored`
- Reference: Mednafen, `mednafen -sound.driver dummy -soundrecord ref.wav rom.nes` under `xvfb-run`, stopped with SIGINT. The two machines differ by about 30 ppm in speed, so compare in windows of half a second, each with its own shift
- Small programs written for this: a 700 Hz square wave through `$4011`, a looping DPCM sample, and one note at a time on the other channels. Against Mednafen the correlation of the waveforms is 0.99 or better (before: no correlation for the first two)
- `apu_mixer` of `nes-test-roms`, which cancels each channel with the DMC and should be nearly silent between its beeps: the pulse and DMC tests are 32 dB or more below the beep (before: as loud as the beep). The triangle test is 13 to 18 dB below, about as in Mednafen; the console cancels better in the recordings that come with the tests
- **Audio filter** setting: the filters of the audio output of the NES (high-pass at 90 and 440 Hz, low-pass at 14 kHz) or the Famicom (high-pass at 37 Hz). Off from the start


### Mapper System

**Location**: `src/mappers/`

Each mapper handles:
- PRG ROM banking (program code)
- CHR ROM/RAM banking (graphics)
- Mirroring control (horizontal, vertical, single-screen)
- IRQ generation (MMC3, MMC5)
- CHR latch switching (MMC2, MMC4)

**Mapper Selection**: Auto-detected from iNES header

### ROM Format Support

The emulator supports both **iNES 1.0** and **iNES 2.0** ROM formats:

**iNES 1.0** (Legacy):
- 8-bit mapper number (0-255)
- Basic timing detection via unofficial flags
- Limited metadata

**iNES 2.0** (Modern):
- 12-bit mapper number (0-4095) - supports extended mapper range
- 4-bit submapper number (0-15) - distinguishes mapper variants
- Official timing flags (NTSC/PAL/Dual/Dendy)
- Enhanced ROM size fields
- VS System and other metadata

The format is auto-detected from the header (byte 7, bits 2-3):
- iNES 1.0: bits 2-3 != `10`
- iNES 2.0: bits 2-3 == `10`

**Submapper Support**: When present in iNES 2.0 ROMs, the submapper number is stored and available for mapper implementations to distinguish between hardware variants (e.g., BNROM vs NINA-001 for mapper 34).

## Building

```bash
# Build NES crate
cargo build --package emu_nes

# Run tests
cargo test --package emu_nes

# Run with specific ROM
cargo run --release -p emu_gui -- path/to/game.nes
```

## Testing

The NES crate includes comprehensive tests:

- **215+ total tests**:
  - PPU tests (scrolling, loopy registers, sprite handling, rendering)
    - Loopy register behavior (5 tests)
    - Sprite 0 hit edge cases (2 tests)
    - Sprite overflow detection (3 tests)
    - Sprite priority and rendering (8 tests)
    - Nametable scrolling (5 tests)
  - APU tests (pulse, triangle, noise, sweep, frame counter)
  - Mapper tests
  - PPU tests (rendering, registers, scrolling)
  - System integration tests

- **Smoke Test**: Uses `test_roms/nes/test.nes` to verify:
  - ROM loading
  - CPU execution
  - PPU rendering
  - Checkerboard pattern output

## Usage Example

```rust
use emu_nes::NesSystem;
use emu_core::System;

// Create system
let mut nes = NesSystem::new();

// Load ROM
let rom_data = std::fs::read("game.nes")?;
nes.mount("Cartridge", &rom_data)?;

// Run one frame
let frame = nes.step_frame()?;

// Access audio samples
let samples = nes.audio_samples();
```

## ROM Database

The NES emulator includes a ROM database system to override incorrect or missing cartridge header information.

**Location**: `src/rom_db.rs`

### Purpose

Some NES ROM files have corrupted or incorrect headers due to:
- DiskDude! corruption (automated header fixing is already implemented)
- Incorrect mapper assignments
- Incorrect mirroring flags
- Homebrew ROMs not following iNES conventions

The ROM database allows overriding the mapper number and mirroring mode based on the ROM's CRC32 checksum.

`src/rom_corrections.rs` has a longer list of the same kind for common dumps. It goes by the CRC32 of the program and patterns without the header, so it also finds copies with different headers. `ROM_DATABASE` comes first.

### Adding Database Entries

To add a ROM to the database:

1. Calculate the CRC32 of the entire ROM file (including header):
   ```rust
   use emu_nes::rom_db::calculate_crc32;
   let crc32 = calculate_crc32(&rom_data);
   println!("CRC32: 0x{:08X}", crc32);
   ```

2. Determine the correct mapper and mirroring from:
   - BootGod's Database: http://bootgod.dyndns.org:7777/
   - NesCartDB: https://nescartdb.com/
   - NESdev Wiki: https://www.nesdev.org/

3. Add an entry to `ROM_DATABASE` in `src/rom_db.rs`:
   ```rust
   RomDbEntry::new(
       0x12345678,                      // CRC32 of full ROM file
       Some(4),                          // Override to mapper 4 (MMC3)
       Some(Mirroring::Horizontal),      // Override to horizontal mirroring
       Some("TLSROM"),                   // Board type (optional)
   ),
   ```

### How It Works

When a ROM is loaded:
1. CRC32 is calculated for the entire ROM file
2. The database is checked for a matching CRC32
3. If found, mapper and/or mirroring are overridden
4. Log messages indicate when overrides are applied

Example log output:
```
NES ROM DB: Overriding mapper 0 -> 4 for CRC32 0x12345678 (TLSROM)
NES ROM DB: Overriding mirroring Vertical -> Horizontal for CRC32 0x12345678 (TLSROM)
```

## Known Limitations

See [User Manual](https://hemulator.56k.guru/user/systems/nes/) for user-facing limitations.

**Technical Limitations**:
- MMC2/MMC4 latch switching happens per tile: the tiles $FD and $FE change the bank of the tiles after them on the same line

**Cycle-Accurate Features** (implemented):
- ✅ **NMI/VBlank timing**: Cycle-accurate with scanline 241, dot 1 precision
- ✅ **$2002 race condition**: Proper NMI suppression when reading PPUSTATUS at VBlank start
- ✅ **Sprite overflow bug**: Hardware-accurate m/n pointer increment bug with false positives/negatives
- ✅ **Sprite flags**: Cleared at exact cycle (scanline 261, dot 1)
- ✅ **Odd frame skip**: The last dot of the pre-render scanline is skipped on odd frames when rendering is enabled

**Supported Edge Cases**:
- ✅ **Illegal/undocumented 6502 opcodes**: Full support for LAX, SAX, DCP, ISC, SLO, RLA, SRE, RRA with all addressing modes
- ✅ **Sprite 0 hit**: Accurate detection with proper left-clip and x=255 boundary handling
- ✅ **Sprite overflow**: Hardware-accurate with m/n pointer bug emulation
- ✅ **MMC3 IRQ timing**: Uses MMC3B/C behavior (counter decrements to 0 triggers IRQ)
- ✅ **DMC DMA**: Full memory read support with automatic sample playback
- ✅ **Cycle-accurate PPU**: 3:1 PPU-CPU clock ratio, 341 dots per scanline, 262 scanlines per frame

## Performance

- **Target**: 60 FPS (NTSC) / 50 FPS (PAL)
- **Typical**: Runs at full speed on modern CPUs
- **Single-threaded**: Uses one CPU core

### Performance Optimizations

The NES emulator includes cycle-accurate PPU timing with the following rendering optimizations:

**Implemented Optimizations**:
- ✅ **Pixels in registers**: the next 16 pixels of the background are one 64-bit number, and the sprites of a line are drawn into a small buffer when they are read
- ✅ **Events by dot**: a dot only checks for what can happen in its line

**Cycle Accuracy**: All optimizations preserve perfect cycle accuracy. The emulator maintains exact timing regardless of display framerate:
- VBlank/NMI timing: Scanline 241, dot 1 (hardware-accurate)
- PPU clock ratio: 3× CPU clock (hardware-accurate)
- Low FPS does NOT affect emulation accuracy - time-based model preserves timing

**Future Performance Enhancements** (not yet implemented):
- **PPU Tick Batching**: Batch multiple PPU ticks when no timing events pending (5-10% improvement, requires careful preservation of exact event timing)

The [reference page](https://hemulator.56k.guru/references/nes-apu/) has the details.

## Future Improvements

- Famicom Disk System
- More boards: Bandai Datach (157), Oeka Kids (96)

## Contributing

When adding NES features:

1. **Mappers**: Add to `src/mappers/`, implement `Mapper` trait
2. **Tests**: Add unit tests for new functionality
3. **Documentation**: Update this README and [User Manual](https://hemulator.56k.guru/user/systems/nes/)
4. **Known Limitations**: Update limitations when features are added

## References

- **Architecture**: [ARCHITECTURE.md](../../../ARCHITECTURE.md)
- **User Manual**: [User Manual](https://hemulator.56k.guru/user/systems/nes/)
- **Contributing**: [Contributing Guide](https://hemulator.56k.guru/developer/contributing/)
- **NESDev Wiki**: https://www.nesdev.org/

## License

Same as the parent Hemulator project.

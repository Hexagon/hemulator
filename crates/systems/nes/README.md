# NES Emulation - Nintendo Entertainment System

This crate implements Nintendo Entertainment System emulation for the Hemulator project.

**For overall architecture**, see [ARCHITECTURE.md](../../../ARCHITECTURE.md)

## Current Status

The NES emulator is **fully working** with 54 mappers. 84 of 92 text-reporting test ROMs from christopherpow/nes-test-roms pass (remaining failures are listed in TODO.md).

### What Works

- ✅ **CPU (6502)** - Complete instruction set from `emu_core::cpu_6502`
  - All official opcodes
  - 56 illegal/undocumented opcodes (LAX, SAX, DCP, ISC, SLO, RLA, SRE, RRA)
- ✅ **PPU (2C02)** - Full PPU emulation with background, sprites, scrolling
- ✅ **APU (RP2A03)** - Complete audio with all 5 channels
- ✅ **Mappers** - 54 mappers
- ✅ **Controllers** - Full input support
- ✅ **Save States** - The whole machine except the ROM, for all mappers (`src/save_state.rs`); 261 test ROMs go on identically after loading
- ✅ **Battery saves** - PRG RAM at $6000-$7FFF of cartridges with the battery flag, as the `SaveRam` mount point (8 KB)
- ✅ **PAL/NTSC** - Auto-detection and timing support

### Supported Mappers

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
| 21, 22, 23, 25 | Konami VRC2 and VRC4 |
| 24, 26 | Konami VRC6, with its sound |
| 30 | UNROM 512 (homebrew; saving to flash is missing) |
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

Boards made of simple logic, and the chips by Konami, Sunsoft and Namco, share
one implementation in `src/mappers/board/`: `banks.rs` has the memory and its
windows, and each chip only moves them. What MMC5 adds to the background is in
`src/expansion.rs`. A new board is an entry in `latch.rs` or a
new chip there.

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
  - Drawn on the CPU line by line, so that changes in the middle of a frame work
  
- **Memory**:
  - 2KB internal VRAM for nametables (4KB for four-screen)
  - 32-byte palette RAM (8 background + 8 sprite palettes)
  - 8KB CHR memory (ROM or RAM)
  - 256-byte OAM (Object Attribute Memory)
  
- **Timing Model**: Cycle-accurate CPU/PPU/APU interleaving (PPU registers accessed on the right CPU cycle, NMI hijacking, OAM DMA alignment); background/sprite fetches are still done per scanline
  - **NTSC**: 262 scanlines per frame (60.1 Hz refresh rate)
    - 240 visible scanlines (0-239)
    - Post-render scanline (240)
    - 20 VBlank scanlines (241-260)
    - Pre-render scanline (261)
  - **PAL**: 312 scanlines per frame (50.0 Hz refresh rate)
    - 240 visible scanlines (0-239)
    - Post-render scanline (240)
    - 70 VBlank scanlines (241-310) - 3.3x longer than NTSC
    - Pre-render scanline (311)
  - **VBlank**: Starts at scanline 241 for both NTSC and PAL
  - **Timing Detection**: Automatic from iNES header (byte 9 for 1.0, byte 12 for 2.0); the GUI also treats iNES 1.0 files named "(E)", "(Europe)", "(EU)" or "(PAL)" as PAL, since most European dumps do not set byte 9. Save states from the other region can be loaded, and go on at the speed of the cartridge
  - **Dynamic Switching**: Can change timing mode at runtime via `set_timing()`

- **APU Timing**: Audio timing automatically adjusts to match ROM timing mode
  - Renders complete 256x240 frames on-demand
  - Scanline rendering for mid-frame register changes
  - Suitable for ~90%+ of games

### APU Implementation

**Location**: `src/apu.rs`

Uses reusable components from `emu_core::apu`:

- **Pulse 1** (`PulseChannel` + `SweepUnit`): Square wave with sweep
- **Pulse 2** (`PulseChannel`): Square wave
- **Triangle** (`TriangleChannel`): 32-step triangle wave
- **Noise** (`NoiseChannel`): LFSR-based noise
- **DMC**: Delta modulation channel with full memory read support
  - Sample playback from CPU memory via DMA
  - Automatic memory reads at configurable sample rates
  - IRQ generation on sample completion
  - Loop support for continuous playback

**Frame Sequencer**: 240Hz timing for envelopes, length counters, and sweep

**Audio Output**: 44.1 kHz sample rate with improved non-linear mixing
- Non-linear APU mixer for authentic NES sound
- Gentle dynamic compression curve
- Enhanced mid-range dynamics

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

See [User Manual](https://hemulator.56k.guru/user/systems/#nes-nintendo-entertainment-system) for user-facing limitations.

**Technical Limitations**:
- MMC2/MMC4 latch switching happens per-scanline (improved from per-frame)
  - CHR banks update after each scanline instead of after full frame
  - This reduces glitches in games like Punch Out!! from 240-scanline delay to 1-scanline delay
  - True mid-scanline switching would require architectural changes for immediate CHR buffer updates
- Some games requiring dot-level PPU rendering may not work perfectly

**Cycle-Accurate Features** (implemented):
- ✅ **NMI/VBlank timing**: Cycle-accurate with scanline 241, dot 1 precision
- ✅ **$2002 race condition**: Proper NMI suppression when reading PPUSTATUS at VBlank start
- ✅ **Sprite overflow bug**: Hardware-accurate m/n pointer increment bug with false positives/negatives
- ✅ **Sprite flags**: Cleared at exact cycle (scanline 261, dot 1)
- ✅ **Odd frame skip**: Scanline 0, dot 0 skipped on odd frames when rendering enabled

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
- ✅ **CHR Fetch Optimization**: Fast-path CHR reads during rendering bypass RefCell overhead while maintaining MMC2/MMC4 mapper compatibility
- ✅ **Background Tile Batching**: Processes background in 8-pixel tile chunks instead of per-pixel, reducing divisions and improving cache locality

**Cycle Accuracy**: All optimizations preserve perfect cycle accuracy. The emulator maintains exact timing regardless of display framerate:
- VBlank/NMI timing: Scanline 241, dot 1 (hardware-accurate)
- Sprite evaluation: Dot 192 (hardware-accurate)
- PPU clock ratio: 3× CPU clock (hardware-accurate)
- Low FPS does NOT affect emulation accuracy - time-based model preserves timing

**Future Performance Enhancements** (not yet implemented):
- **Sprite Pre-filtering**: Build per-scanline sprite lists to avoid checking all 64 sprites (5-10% improvement, requires careful timing preservation for sprite overflow flag)
- **PPU Tick Batching**: Batch multiple PPU ticks when no timing events pending (5-10% improvement, requires careful preservation of exact event timing)

## Known Limitations of the Sound

- The sound of a frame is made at its end, so samples from the DMC or `$4011` are not heard right ([#952](https://github.com/Hexagon/hemulator/issues/952))
- Small errors in the periods, the sweep and the triangle ([#953](https://github.com/Hexagon/hemulator/issues/953))

The [reference page](https://hemulator.56k.guru/references/nes-apu/) has the details.

## Future Improvements

- Expansion audio of Sunsoft 5B, Namco 163 and VRC7
- More boards: Namco 129/163, VRC7, Bandai FCG, Taito, Irem G-101/H3001
- High-pass and low-pass audio filters for even better sound quality

## Contributing

When adding NES features:

1. **Mappers**: Add to `src/mappers/`, implement `Mapper` trait
2. **Tests**: Add unit tests for new functionality
3. **Documentation**: Update this README and [User Manual](https://hemulator.56k.guru/user/systems/)
4. **Known Limitations**: Update limitations when features are added

## References

- **Architecture**: [ARCHITECTURE.md](../../../ARCHITECTURE.md)
- **User Manual**: [User Manual](https://hemulator.56k.guru/user/systems/#nes-nintendo-entertainment-system)
- **Contributing**: [Contributing Guide](https://hemulator.56k.guru/developer/contributing/)
- **NESDev Wiki**: https://www.nesdev.org/

## License

Same as the parent Hemulator project.

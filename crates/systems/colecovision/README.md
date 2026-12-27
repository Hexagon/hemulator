# ColecoVision Emulator

This crate implements a ColecoVision emulator for the Hemulator multi-system emulator.

## Hardware

The ColecoVision (1982) is a second-generation home video game console.

### CPU
- **Zilog Z80A** @ 3.579545 MHz (NTSC)
- 8-bit microprocessor
- Reuses the Z80 CPU implementation from `emu_core`

### Graphics - TMS9918A VDP
- **Texas Instruments TMS9918A** Video Display Processor
- 256×192 pixel resolution
- 16-color palette
- 16 KB VRAM
- 4 graphics modes:
  - **Graphics I**: 256×192, 8×8 tiles, 2 colors per 8 patterns
  - **Graphics II**: 256×192, 8×8 tiles, 2 colors per pattern row (most common for games)
  - **Text**: 40×24 characters, 6×8 font
  - **Multicolor**: 64×48 blocks, 4×4 pixels per block
- 32 hardware sprites:
  - 8×8 or 16×16 pixels
  - 1× or 2× magnification
  - 4 sprites per scanline limit
  - Sprite collision detection
  - Early clock shift (-32 pixels)

### Audio - SN76489 PSG
- **Texas Instruments SN76489** Programmable Sound Generator
- A write stops the CPU for the 32 clocks until the chip is ready
- 3 square wave tone generators (10-bit frequency)
- 1 noise generator (white/periodic noise)
- 4-bit volume control per channel
- Reuses the SN76489 implementation from `emu_core`

### Memory Map

```
0x0000-0x1FFF  BIOS ROM (8 KB)
0x2000-0x5FFF  Expansion port (open bus)
0x0000-0x7FFF  RAM of the Super Game Module (32 KB), when a program turns it on
0x6000-0x7FFF  RAM (1 KB, mirrored 8 times)
0x8000-0xFFFF  Cartridge ROM (32 KB; larger ROMs use the MegaCart mapper)
```

MegaCart (ROMs > 32 KB): the last 16 KB bank is fixed at 0x8000-0xBFFF and
0xC000-0xFFFF is switched by accessing 0xFFC0-0xFFFF (bank = address & 0x3F).

### I/O Ports

Ports are decoded on A7-A5 only, so each function is mirrored across 32 ports:

```
0x50-0x53  Super Game Module: AY-3-8910 (select, write, read) and RAM at 0x2000
0x7F       write: Super Game Module RAM in place of the BIOS (bit 1 off)
0x80-0x9F  write: select keypad mode (both controllers)
0xA0-0xBF  TMS9918A VDP (even = data, odd = control/status)
0xC0-0xDF  write: select joystick mode (both controllers)
0xE0-0xFF  write: SN76489 PSG
0xE0-0xFF  read:  controller 1 (A1=0, e.g. 0xFC) / controller 2 (A1=1, e.g. 0xFF)
```

### Interrupts

The VDP /INT output is wired to the Z80 **/NMI** pin (not /INT). NMI is
edge-triggered: a new NMI only happens after the program reads the VDP status
register (clearing the frame flag) and the next frame sets it again.

## Implementation Details

### VDP Rendering

The VDP implements all 4 graphics modes with full sprite support:

- **Graphics I/II**: Most commonly used for games, renders tiled backgrounds with per-tile or per-row color control
- **Text Mode**: 40-column text display with 6-pixel wide characters
- **Multicolor Mode**: Low-resolution color block mode for simple graphics
- **Sprites**: Rendered on top of background with collision detection

The VDP generates frame interrupts at 60 Hz (NTSC) to drive game logic.

### Audio Generation

The PSG runs at the CPU clock frequency (3.579545 MHz) and generates audio at 44.1 kHz sample rate using cycle-accurate timing and downsampling.

### Save States

Full save state support includes:
- CPU state (all Z80 registers)
- VDP state (VRAM, registers, internal state)
- PSG state (all channel states)
- Memory (RAM contents)

## System Requirements

The ColecoVision requires a BIOS ROM to boot. The emulator supports loading BIOS via:

1. **Command-line argument** (recommended):
   ```bash
   hemu --bios coleco.rom game.col
   ```

2. **Auto-detection**: If `--bios` is not specified, the emulator automatically searches for BIOS files in the same directory as the cartridge ROM using these filenames:
   - `coleco.rom`
   - `coleco.bin`
   - `bios.rom`
   - `bios.bin`
   - `ColecoVision BIOS (1982).col`

The BIOS must be 8KB (8192 bytes) in size.

**Mount points:**
- **BIOS**: 8 KB system ROM (required)
- **Cartridge**: Game ROM up to 32 KB (required)

## Controllers

The ColecoVision has a unique controller design with:
- **Joystick**: 4-way directional control
- **Two fire buttons**: Left and right side buttons
- **12-key numeric keypad**: Numbers 0-9 plus * and # keys

### Controller Mapping

- **Joystick and fire buttons**: the Player 1 / Player 2 key mappings (A = left fire, B = right fire)
- **Keypad (Player 1)**: number row 0-9, `-` = `*`, `=` = `#`

### Controller Port Format

Reads are active low. In joystick mode (after a write to 0xC0-0xDF): bit 0 up,
bit 1 right, bit 2 down, bit 3 left, bit 6 left fire. In keypad mode (after a
write to 0x80-0x9F): bits 0-3 hold the key code (0=$A, 1=$D, 2=$7, 3=$C, 4=$2,
5=$3, 6=$E, 7=$5, 8=$1, 9=$B, *=$9, #=$6, none=$F) and bit 6 is the right fire
button. Several pressed keys wire-AND their codes like the real hardware.

## Known Limitations

- No expansion modules besides the Super Game Module (`super_game_module.rs`)
- No tape/disk drive support
- No Super Action Controllers. The steering wheel and the Roller Controller (`spinner.rs`) have not been tried with their games yet
- Player 2 keypad is not mapped in the frontend

## Recent Improvements

### Shared Chips (December 2026)
- The Z80 passes the SingleStepTests suite (flags, undocumented instructions, durations)
- SN76489AN: noise had twice the right frequency and tones were slightly flat
- TMS9918A: Graphics II address masks in all modes, 4K/16K address layout

### Audio Pipeline Integration (February 2026)
- **PSG Audio Now Functional**: Complete audio pipeline integration with frontend
  - SN76489 PSG now generates and outputs audio samples to the frontend
  - Cycle-accurate audio generation matching SMS implementation
  - PSG properly resets on system reset
  - Audio quality: 44.1 kHz mono output with exponential volume curve
- **Impact**: Games now have sound! All 3 tone channels and 1 noise channel working correctly

### VDP Edge Cases (January 2026)
- **Sprite Collision Detection**: Now uses dedicated sprite buffer instead of color comparison, correctly detecting sprite-to-sprite overlap
- **Sprite Overflow Handling**: Flags now properly persist across scanlines within a frame, matching TMS9918A hardware behavior
- **Sprite Y Position**: Correctly implements Y offset (-1) for proper sprite positioning
- **Array Bounds Checking**: Added validation for sprite pattern and attribute table accesses to prevent buffer overruns
- **PSG Reset**: PSG state now properly resets on system reset
- **Sprite Rendering**: Corrected sprite enable logic - sprites render whenever display is enabled (no separate enable bit)

### Testing
Unit tests now cover:
- System creation and reset
- VDP sprite collision detection
- VDP sprite overflow detection (5th sprite flag)
- VDP address register wrapping
- Save state roundtrip

### TMS9918A Sprite Fixes (January 2026)
- **Fixed display blanking**: When bit 6 of register 1 is set (display blanked), the entire display now shows only the backdrop color (register 7, lower 4 bits)
  - **Previous behavior**: Only sprites were disabled when blanked, but background tiles were still rendered
  - **Correct behavior**: Both tiles and sprites are disabled when blanked, matching TMS9918A hardware behavior
  - **Impact**: Fixes games that use display blanking during initialization or screen transitions
- **Fixed sprite transparency**: Sprites with color code 0 are now properly treated as transparent and not drawn, matching TMS9918A hardware behavior
  - **Impact**: Resolves rendering issues in games where sprites were incorrectly appearing as black/invisible when they should be completely transparent

## References

### Technical Documentation
- [TMS9918A Datasheet](https://map.grauw.nl/resources/video/texasinstruments_tms9918.pdf)
- [ColecoVision Tech Specs](http://www.atarihq.com/danb/files/CV-Tech.txt)
- [Z80 CPU User Manual](http://www.zilog.com/docs/z80/um0080.pdf)
- [SN76489 Datasheet](http://www.smspower.org/maxim/Documents/SN76489)

### Development Resources
- [ColecoVision Programming Guide](http://www.atarihq.com/danb/files/CV-Programming.txt)
- [TMS9918A Programming](http://map.grauw.nl/resources/video/texasinstruments_tms9918.pdf)
- [ColecoVision Memory Map](http://www.atarihq.com/danb/files/CV-MemMap.txt)

## Testing

Test ROM and smoke tests are now implemented:

**Test ROM** (`test_roms/colecovision/test.col`):
- Production-like test ROM demonstrating Graphics II mode
- 4 horizontal colored bands (white, red, green, cyan)
- 2 sprites (yellow and magenta)
- Built using Python ROM generator (`build_rom.py`)

**Smoke Tests** (`crates/systems/colecovision/src/lib.rs`):
- `smoke_graphics` - The test ROM draws its picture
- `smoke_sound` and `smoke_controls` - in `smoke_tests.rs`
- Donkey Kong and Space Fury run with the real BIOS
- Unit tests for VDP address wrapping, save states, sprite transparency

To build the test ROM:
```bash
cd test_roms/colecovision
python3 build_rom.py
# or
./build.sh
```

To run tests:
```bash
cargo test --package emu_colecovision
```

# N64 Emulation - Nintendo 64 System

This crate implements Nintendo 64 emulation for the Hemulator project.

## Current Status

The CPU, RSP and RDP are all low-level emulated. n64-systemtest passes completely (3721/3721) and commercial games run their own microcode and draw through the software RDP (Donkey Kong 64 plays its intro). Speed and game compatibility are still being worked on.

### What Works

- ✅ **VR4300 CPU** (`emu_core::cpu_vr4300`) - full MIPS III integer unit, precise exceptions, 32-entry TLB, 16 KB I-cache / 8 KB write-back D-cache, FPU with VR4300 semantics. Passes all CPU/TLB/cache/FPU tests in n64-systemtest.
- ✅ **Memory Bus** - 8MB RDRAM (Expansion Pak), RDRAM/RI register model, MI repeat mode, RCP 32-bit bus write rules, PIF boot, SP memory
- ✅ **PI** (`pi.rs`) - 16-bit PBUS with bus latch, posted writes, DMA block algorithm and timing; CIC detected from IPL3 CRC
- ✅ **FlashRAM** (`flashram.rs`) - MX29L1100/1101 command model
- ✅ **VI** (`vi.rs`) - software scanout to a 640x480 raster (scaling, interlace, half-line interrupts)
- ✅ **ISViewer** (`isviewer.rs`) - debug text output
- ✅ **Audio Output** - AI (Audio Interface) with frontend integration
  - DMA transfer from RDRAM to audio buffer
  - 16-bit stereo PCM output at configurable sample rate
  - AI interrupt generation on DMA completion
  - Integrated with rodio audio backend
  - Sample rate control via AI_DACRATE register
- ✅ **RDP Low-Level Emulation** (`rdp/`) - pixel-accurate software rasterizer that draws straight into RDRAM
  - Sequential Rust port of parallel-rdp's rasterizer (bit-exact against angrylion and hardware tests)
  - Edge-coefficient triangles (shade/texture/Z), texture/fill rectangles, 1/2-cycle, COPY and FILL modes
  - Full TMEM model (LOAD_BLOCK/TILE/TLUT incl. 32-bit and YUV splits), every texture format, TLUT, bilinear/median filtering, LOD/detail/sharpen
  - Color combiner, blender (incl. hardware divider LUT), coverage/anti-aliasing, alpha compare/dither, Z buffer with compression, Z modes, prim depth
  - Hidden 9th RDRAM bit for coverage; I4/I8/RGBA5551/RGBA8888 color images
- ✅ **Cartridge Loading** - Z64/N64/V64 formats with byte-order conversion
- ✅ **Save States** - Full state serialization
- ✅ **Controller Input** - Full 4-controller support via PIF
  - All 14 buttons (A, B, Z, Start, D-pad, L, R, C-buttons)
  - Analog stick with full range (-128 to 127 on X/Y axes)
  - Controller command protocol (read state, info)
  - Fully integrated with GUI keyboard mapping
- ✅ **RSP Low-Level Emulation** (`rsp/`) - game microcode (graphics, audio) runs on an interpreted RSP
  - Scalar unit with delay slots; vector unit with all computational ops, divide unit and every LWC2/SWC2 form
  - Pipeline timing: load-use and vector stalls, branch penalty, SU/VU dual issue
  - SP DMA (pending/current registers, count/skip, transfer time), status/signals/semaphore, SP_PC
  - Passes all RSP and SP tests in n64-systemtest
- ✅ **DP command interface** (`dpc.rs`) - DPC_START/END/CURRENT/STATUS/CLOCK semantics, XBUS (commands from DMEM), SYNC_FULL raises the DP interrupt
- ✅ **Test ROMs** - Multiple test ROMs for validation

### What's Missing for Full Compatibility

- ⏳ **RDP edge cases** - see TODO.md: 1-cycle LOD_FRAC (taken from the 2-cycle path), unsupported TMEM load size combinations (hardware gives garbage), chroma key not applied
- ⏳ **VI filters** - VI anti-alias/divot/dither filters and gamma are not applied at scanout
- ⏳ **Save System** - EEPROM, SRAM and FlashRAM; Controller Pak not supported
- ⏳ **CPU timing** - cache miss penalties and uncached latency not cycle-counted

### Recent Improvements (January-February 2026)

- ✅ **RSP F3DEX Command Implementation** (February 2026) - Implemented key F3DEX microcode commands
  - **G_MOVEWORD (0xDB)**: Now handles G_MW_NUMLIGHT and G_MW_SEGMENT
    - Sets number of active lights for lighting calculations
    - Configures segment base addresses for segmented addressing
  - **G_SETOTHERMODE_L (0xB2)**: Stores lower other modes with proper bit masking
    - Controls alpha compare, depth source, render mode settings
  - **G_SETOTHERMODE_H (0xB3)**: Stores upper other modes with proper bit masking
    - Controls cycle type, texture filtering, dithering settings
  - Impact: Better compatibility with games using these rendering configuration commands
- ✅ **RDP SET_OTHER_MODES Implementation** (February 2026) - RDP command for rendering pipeline configuration
  - Stores full 64-bit othermode value (cycle type, texture filtering, alpha compare, z-mode)
  - Extracts and logs common rendering mode fields for debugging
  - Foundation for future rendering pipeline enhancements
- ✅ **Viewport Y-Axis Transformation Fix** (January 15, 2026) - Corrected viewport transformation in RSP HLE
  - Fixed incorrect Y-axis calculation in `clip_to_screen` function
  - Changed from `vp_y + (1.0 - ndc_y) * scale_y` to `vp_y + (ndc_y + 1.0) * scale_y`
  - Aligns with N64 standard viewport transformation: `screen = vtrans + ndc * vscale`
  - Fixes vertical positioning and orientation of rendered 3D triangles
  - Added comprehensive viewport transformation tests
- ✅ **TLB/MMU Integration** (January 13, 2026) - CP0 TLB instructions fully implemented and operational
  - **TLBWI** (TLB Write Indexed) - Write TLB entries at specific index
  - **TLBWR** (TLB Write Random) - Write TLB entries at random index  
  - **TLBR** (TLB Read) - Read TLB entries into CP0 registers
  - **TLBP** (TLB Probe) - Search TLB for matching entries
  - Full CP0 register integration (EntryHi, EntryLo0, EntryLo1, PageMask, Index)
  - Comprehensive logging for TLB operations
- ✅ **Audio Output Integration** (January 13, 2026) - AI module now connected to frontend audio backend
  - Audio samples stream from AI buffer to rodio audio output
  - 16-bit stereo PCM at configurable sample rate (typically 44.1kHz)
  - DMA-based audio transfer from RDRAM fully functional
  - AI interrupts integrated with MI (MIPS Interface)
- ✅ **Performance Optimization** (January 9, 2026) - Reduced frame cycles from 1,562,500 to 50,000 for ~30x better performance (~1fps → ~30-60fps)
  - **Additional optimizations**: Moved interrupt checking from per-instruction to per-scanline (~190x fewer checks)
  - **Configurable cycles**: Added `set_frame_cycles()` method for runtime performance tuning
  - **System-specific settings**: Frame cycles can be configured via `config.json` using `"n64_frame_cycles"` key
- ✅ **Enhanced RDP Logging** - Added INFO-level logging for debugging:
  - Display list processing shows command count and byte size
  - FILL_RECTANGLE operations log coordinates, dimensions, and color
  - SET_FILL_COLOR operations log color values
  - SYNC_FULL operations confirm pipeline synchronization
- ✅ **Better Debugging Visibility** - Critical operations moved to INFO level for runtime monitoring

## Renderer Architecture

The RDP is a CPU software rasterizer (`src/rdp/`), no GPU is needed:

- `mod.rs` - command decoding, RDP state, DPC integration (`process_commands`)
- `raster.rs` - span setup, per-pixel shading (combiner, texture sampling), depth/blend, framebuffer load/store
- `texture.rs` - TMEM, texture loads and sampling
- `blender_lut.dat` - blender divider table (from parallel-rdp)

Primitives are executed as soon as the command interface sees them, and pixels are written to RDRAM
immediately, so CPU readback, frame buffer effects and XBUS command lists behave like hardware.

## Building

```bash
cargo build --package emu_n64
```

## Testing

```bash
cargo test --package emu_n64
```

Verification ROMs (not in the repo): n64-systemtest passes 3721/3721; krom's RDP test ROMs
(PeterLemon/N64 `RDP/`) match the reference captures in shape (the captures include VI filtering,
so exact colours differ slightly). The headless runner can dump the VI framebuffer straight from RDRAM:
`N64_FB=out.ppm:240 n64_headless rom.z64 60 /dev/null`; `N64_SNAP=100` writes every 100th frame.

### Test ROM

**Note**: The simple test ROMs previously in `test_roms/n64/` have been removed as they don't work in known-good emulators.

For comprehensive N64 testing, use **n64-systemtest** from https://github.com/lemmy-64/n64-systemtest:

```bash
# Build n64-systemtest
cd test_roms/n64
./build_systemtest.sh

# Run the test ROM
cargo run --profile release-quick -- test_roms/n64/n64-systemtest.n64
```

The n64-systemtest ROM:
- Tests CPU instructions, exceptions, TLB, memory access, RSP
- Self-validates and reports results on screen
- Works in known-good emulators (Project64, Mupen64Plus, etc.)
- Provides detailed error messages when issues are found

See `test_roms/n64/README.md` for complete information.

## Usage Example

```rust
use emu_n64::N64System;
use emu_core::System;

let mut n64 = N64System::new();

// Load ROM
let rom_data = std::fs::read("game.z64")?;
n64.mount("Cartridge", &rom_data)?;

// Run one frame
let frame = n64.step_frame()?;

// Access framebuffer
println!("Frame: {}x{}", frame.width, frame.height);
for pixel in &frame.pixels {
    // Process ARGB pixel data
}
```

## Architecture

### Directory Structure
```
src/
  ├── lib.rs                    - Public API and System trait impl
  ├── bus.rs                    - Memory bus (RDRAM, PIF, cartridge)
  ├── cpu.rs                    - VR4300 wrapper (IPL2 HLE)
  ├── pi.rs                     - Peripheral Interface (PBUS, DMA)
  ├── flashram.rs               - FlashRAM save chip
  ├── isviewer.rs               - ISViewer debug output
  ├── rdram.rs                  - RDRAM chips + RDRAM Interface
  ├── rdp/                      - RDP LLE (mod.rs: commands/state; raster.rs: rasterizer; texture.rs: TMEM)
  ├── rsp/                      - RSP LLE (mod.rs: SU, DMA, status; vu.rs: vector unit; decoder.rs: pipeline)
  ├── dpc.rs                    - DP command interface
  ├── vi.rs                     - Video Interface registers
  └── cartridge.rs              - ROM loading and format detection
```

### Component Interaction

```
N64System
  └── N64Cpu (VR4300)
      └── N64Bus
          ├── RDRAM (8MB)
          ├── Cartridge ROM
          ├── RDP (software, draws into RDRAM)
          ├── RSP (LLE)
          └── VI (registers only)
```

## Performance

The N64 emulator uses a **reduced cycle count** for practical performance:
- Hardware: 93.75 MHz (1,562,500 cycles/frame at 60Hz)
- Emulator: **50,000 cycles/frame** by default for ~30x better performance
- Maintains proper timing for interrupts and frame rendering
- Trade-off: Not cycle-accurate, may have timing issues with some games

### Performance Tuning

The frame cycles can be adjusted for different performance/accuracy trade-offs:

**Via Code**:
```rust
let mut n64 = N64System::new();
n64.set_frame_cycles(100000); // Increase for better accuracy
```

**Via Configuration File** (`config.json`):
```json
{
  "n64_frame_cycles": 100000
}
```

**Recommended Values**:
- **50,000** (default): Best performance, good for most games
- **100,000**: Better accuracy, still good performance
- **200,000**: Higher accuracy, moderate performance impact
- **1,562,500**: Hardware-accurate, very slow (~1fps)

### Additional Optimizations

- **Interrupt checking**: Optimized to once per scanline (262 times/frame) instead of per instruction (~50,000 times/frame)
- **This allows higher frame_cycles values** with less performance impact

## Known Limitations

See [User Manual](https://hemulator.56k.guru/user/systems.html#n64-nintendo-64) for the complete list of user-facing limitations.

**Main limitations preventing full game compatibility**:
1. **Timing** - CPU stepped per VI line (1,562,500 cycles/frame); RCP components are not cycle-accurate
2. **Audio Interface** - the AI model has no FIFO/timing; Donkey Kong 64 stops queuing audio after ~500 frames (the game itself keeps running through the DK Rap intro)
3. **No Controller Pak**
4. **Speed** - CPU, RSP and RDP are interpreters; commercial games run below full speed

## Future Development

### Critical for Commercial Games
1. **AI (Audio Interface)** - hardware-accurate DMA FIFO and timing (ares model)
2. **Performance** - faster CPU/RSP execution (block caching or recompilation)

### Nice to Have
1. RSP single-step mode
2. Extended controller features (rumble, accessory support)

### Long Term
1. Game compatibility improvements

## Contributing

When adding features to the N64 emulator:

1. **Verify against references**: n64-systemtest, krom test ROMs, parallel-rdp/ares behaviour
2. **Write tests**: Add unit tests for new functionality
3. **Document limitations**: Update the User Manual when fixing issues

### Common Pitfalls and Edge Cases

When working on the N64 emulator, be aware of these potential issues:

#### Sign Extension (CRITICAL)
The R4300i is a 64-bit CPU with many 32-bit operations. **Proper sign extension is essential**:

```rust
// ✅ Correct: Sign-extend 32-bit to 64-bit
let result = value as i32 as u64;  // First cast to i32 (sign extends), then to u64

// ❌ Incorrect: Zero-extends instead
let result = value as u64;  // Only for unsigned operations (LWU, LBU, etc.)
```

**Key locations**:
- Load Word (LW): Must sign-extend loaded value
- 32-bit arithmetic (ADD, SUB, MULT): Results must be sign-extended
- LUI instruction: Shifts into upper 16 bits, then sign-extends

#### Division by Zero
All division instructions **already handle division by zero correctly**:
- DIV, DIVU, DDIV, DDIVU check `divisor != 0`
- If divisor is 0, operation is skipped (HI/LO unchanged)
- Matches MIPS behavior (no trap, unpredictable result)

#### Overflow Traps (NOT IMPLEMENTED)
Signed arithmetic instructions (ADD, ADDI, SUB, etc.) **should trap on overflow** per MIPS spec:
- **Current behavior**: Uses `wrapping_add`/`wrapping_sub` (no trap)
- **Rationale**: Most N64 software doesn't rely on overflow traps
- **Unsigned variants** (ADDU, ADDIU, SUBU): Never trap (correct)

#### Memory Alignment
Load/store instructions have alignment requirements:
- **LH/SH**: 2-byte aligned
- **LW/SW**: 4-byte aligned
- **LD/SD**: 8-byte aligned
- **Current**: Not validated (most code is properly aligned)
- **Unaligned access**: Use LWL/LWR/LDL/LDR instructions

#### TLB Translation Edge Cases
The TLB implementation includes robust edge case handling:
- **Page mask overflow**: Limited to valid range (0x000-0xFFF)
- **Physical address overflow**: Ensures result fits in 32 bits
- **Invalid pages**: V=0 pages are skipped (TLB miss)
- **ASID matching**: Properly handles global vs. per-process entries

#### Register 0 Immutability
GPR[0] is hardwired to zero and **automatically enforced**:
- After every instruction: `self.gpr[0] = 0`
- No special handling needed in individual instructions

#### Shift Operations
All shift operations are **safe against overflow**:
- Uses Rust's `wrapping_shl`/`wrapping_shr`
- 32-bit shifts: Masked to 5 bits (0-31)
- 64-bit shifts: Masked to 6 bits (0-63)

### Testing Edge Cases

When adding new CPU instructions or memory operations:

1. **Test sign extension**: Verify negative values extend correctly
2. **Test division by zero**: Ensure safe handling
3. **Test alignment**: Consider both aligned and unaligned access
4. **Test TLB**: Verify page boundaries and ASID matching
5. **Test Register 0**: Verify it stays zero after all operations

Example test pattern:
```rust
#[test]
fn test_sign_extension_lw() {
    // Test that LW sign-extends negative values
    let val: u32 = 0x80000000; // Negative in signed representation
    let extended = val as i32 as u64;
    assert_eq!(extended, 0xFFFFFFFF80000000); // Should be sign-extended
}
```

## References

- **Project Documentation**: See [README.md](../../../README.md), [User Manual](https://hemulator.56k.guru/user/systems.html), and [AGENTS.md](../../../AGENTS.md)
- **RDP**: [parallel-rdp](https://github.com/Themaister/parallel-rdp) (MIT, Hans-Kristian Arntzen) - the software RDP is a sequential Rust port of its shader logic, and `rdp/blender_lut.dat` comes from its `luts.hpp`. angrylion/MAME RDP code was deliberately not used (non-MIT licences).
- **Hardware references**: NEC VR4300 User's Manual; [n64brew wiki](https://n64brew.dev/); ares N64 core (ISC licence) as behavioural reference for RDRAM/RI, PI, FlashRAM, VI, DPC and VR4300 quirks
- **Test suites**: [n64-systemtest](https://github.com/lemmy-64/n64-systemtest), [PeterLemon/N64](https://github.com/PeterLemon/N64) (krom)
- **Headless runner**: `cargo run --release -p emu_n64 --example n64_headless -- <rom> <frames> <out.ppm>` (ISViewer output goes to stdout)
- **Test ROMs**: See `../../../test_roms/README.md`

## License

Same as the parent Hemulator project.

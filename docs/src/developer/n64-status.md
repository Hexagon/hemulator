---
title: "N64 Status"
parent: "Developer Manual"
nav_order: 3
---
# N64 Emulator Development Status

**Last Updated**: January 6, 2026  
**Status**: Basic implementation with functional RDP graphics processor  
**ROM Tested**: Test ROMs (WORKING - rectangles, triangles), Commercial ROMs (NOT PLAYABLE - require RSP)

## Overview

For detailed implementation information, see:
- **[N64 System README](../../../crates/systems/n64/README.md)** - Complete implementation details
- **[Architecture Documentation](architecture.md)** - Overall emulator architecture
- **[User Manual](../user/)** - End-user features and limitations

## Current Implementation Status

### ✅ Working Components

**Core System**:
- ✅ **VR4300 CPU** - `emu_core::cpu_vr4300`: full MIPS III integer unit, precise exceptions, 32-entry TLB, I/D caches, FPU with VR4300 unimplemented-operation semantics. Passes all CPU tests in n64-systemtest.
- ✅ **Memory Bus** - 8MB RDRAM (Expansion Pak) with modelled RDRAM/RI registers, MI repeat mode, RCP 32-bit bus write semantics, cartridge ROM
- ✅ **PI** - 16-bit PBUS model (bus latch, posted writes, DMA timing and block algorithm), CIC detection by IPL3 CRC (6101/6102/6103/6105/6106/7102)
- ✅ **VI** - Software scanout (640x480 raster, scaling, interlace, half-line interrupts)
- ✅ **ISViewer** - Debug text output (used by n64-systemtest)
- ✅ **Cartridge Loading** - Z64/N64/V64 formats with byte-order conversion
- ✅ **Save States** - Full system state serialization

**Graphics (RDP)**:
- ✅ **OpenGL Hardware Renderer** - GPU-accelerated rendering (REQUIRED)
- ✅ **3D Triangle Rendering** - Flat shading, Gouraud shading, Z-buffer depth testing
- ✅ **Display List Processing** - RDP command execution
- ✅ **Basic RDP Commands** - Fill, scissor, sync operations
- ✅ **Test ROM Rendering** - Colored rectangles and simple 3D scenes work correctly

### ⏳ Partially Working / In Development

**RSP (Reality Signal Processor)** — ✅ Low-level emulation (ported from ares):
- ✅ Scalar unit with branch delay slots, COP0 (SP + DPC registers), BREAK/halt
- ✅ Vector unit: all COP2 computational ops, LWC2/SWC2 (all forms), VRCP/VRSQ tables, flags
- ✅ Pipeline timing model (dual issue, load-use and vector stalls, branch penalties)
- ✅ SP DMA (count/skip, pending/current registers), semaphore, SIG0–SIG7, IMEM/DMEM mirrors
- ✅ Game microcode (graphics and audio) runs as-is; passes all RSP/SP tests in n64-systemtest
- ❌ Single-step mode (SP_STATUS bit 5) not implemented

**Graphics (RDP)**:
- ✅ **OpenGL Hardware Renderer** - GPU-accelerated rendering (REQUIRED)
- ✅ **3D Triangle Rendering** - Flat shading, Gouraud shading, Z-buffer depth testing
- ✅ **Display List Processing** - RDP command execution
- ✅ **Basic RDP Commands** - Fill, scissor, sync operations
- ✅ **Test ROM Rendering** - Colored rectangles and simple 3D scenes work correctly

### ⏳ Partially Working / In Development

**RSP (Reality Signal Processor)**:
- ⏳ **High-Level Emulation (HLE)** - Partial F3DEX/F3DEX2 support implemented
  - ✅ Microcode detection and vertex transformation pipeline
  - ⚠️ Many F3DEX commands are stubs (G_MOVEWORD, G_MOVEMEM, G_SETOTHERMODE_L/H)
  - ❌ Audio microcode tasks not implemented
  - ❌ Semaphore and signal bits not implemented
- ❌ **Instruction-Level Execution** - Not implemented (HLE only, no LLE)
- ❌ **Geometry Processing** - Limited to basic vertex transformation

**Graphics (RDP)**:
- ⏳ **Display List Processing** - Partial command support
  - ✅ Basic commands (FILL_RECTANGLE, SET_FILL_COLOR, SYNC, SET_SCISSOR)
  - ✅ Triangle rendering (all modes 0x08-0x0F)
  - ⚠️ SET_OTHER_MODES stubbed (rendering mode configuration ignored)
  - ⚠️ Performance counters return hardcoded zeros
- ⏳ **Texture Mapping** - TMEM structure in place, some formats missing
  - ✅ RGBA16, RGBA32 formats working
  - ❌ Advanced formats (CI, IA, I) render as white
  - ❌ Perspective-correct mapping not implemented

**Audio**:
- ⏳ **Audio Interface (AI)** - Hardware implemented
  - ✅ AI registers and DMA transfers working
  - ✅ Integration with frontend audio output
  - ✅ Audio microcode runs on the RSP LLE (untested with real games)

**Save System**:
- ✅ **EEPROM** - 4Kbit/16Kbit via PIF joybus
- ✅ **Flash RAM** - MX29L1100/MX29L1101 command model (status, ID, read, program, sector/chip erase)
- ❌ **Controller Pak** - Not implemented (memory card support)

**CPU**:
- ⚠️ Cache miss penalties and uncached bus latency are not cycle-counted

### ❌ Not Implemented

- ❌ **Controller Input** - Input system not connected to frontend (infrastructure complete, mapping needed)
- ⚠️ **Timing** - CPU runs per VI line (1,562,500 cycles/frame); RCP components are not cycle-accurate

## Renderer Architecture

The N64 RDP now uses **OpenGL 3.3+ hardware-accelerated rendering exclusively**. Software renderer has been removed to simplify the codebase and ensure consistent GPU performance.

### OpenGL Renderer (Required)

- ✅ **GPU-accelerated rendering** using OpenGL 3.3 Core Profile
- ✅ **Hardware depth testing** - Leverages GPU Z-buffer
- ✅ **Full triangle rendering** - Flat shading, Gouraud shading, textured triangles
- ✅ **Feature parity** - All RDP rendering capabilities
- ✅ **Default feature** - OpenGL is now part of default features (always enabled)
- **Requirements**: OpenGL 3.3+ compatible graphics hardware

### Architecture Changes (January 2026)

- ❌ **Software renderer removed** - Deleted ~850 lines of CPU-based rasterization code
- ✅ **Simplified initialization** - RDP created directly with OpenGL renderer
- ✅ **Mandatory GL context** - `N64System::new()` requires `glow::Context` parameter
- ✅ **No renderer switching** - Renderer is fixed at system creation time

## Testing

### Test ROMs

**Note**: Simple test ROMs have been removed as they don't work in known-good emulators.

For comprehensive N64 testing, use **n64-systemtest** from https://github.com/lemmy-64/n64-systemtest:

```bash
# Build n64-systemtest
cd test_roms/n64
./build_systemtest.sh

# Run the test ROM in the emulator
cargo run --profile release-quick -- test_roms/n64/n64-systemtest.n64
```

The n64-systemtest ROM tests:
- CPU instructions (MFC0/DMFC0/MTC0/DMTC0, LLD/LD/SC/SCD)
- Exceptions (overflow, unaligned memory access, TRAP, BREAK, SYSCALL)
- TLB (Translation Lookaside Buffer)
- Memory access (8, 16, 32, 64 bit) to RAM, ROM, SPMEM, PIF
- RSP (Reality Signal Processor)

Expected output: "Done! Tests: XXX. Failed: 0" if emulator is perfect

### Running Unit Tests

**Note**: N64 tests require an actual OpenGL context and are marked as `#[ignore]` for CI.

```bash
# Run all N64 tests (non-GL tests only)
cargo test --package emu_n64

# Run all tests including GL-dependent tests (requires OpenGL 3.3+)
cargo test --package emu_n64 -- --ignored
```

## Known Limitations

See [User Manual - N64 section](../user/systems.md#n64-nintendo-64) for complete user-facing limitations.

**Critical blockers for commercial games**:
1. **RDP not low-level** - The RDP rasterizer is still the old simplified one; real microcode-generated triangles (edge coefficients) are not drawn, so commercial games show a black screen (e.g. Donkey Kong 64 boots and runs RSP tasks). Pixel-accurate software RDP is milestone M3.
2. **Controller Pak** - not implemented
3. **RDP Commands Incomplete** - SET_OTHER_MODES ignored; some texture formats missing (render as white); XBUS (commands from DMEM) not implemented
4. **Timing** - CPU pipeline timing approximate (n64-systemtest timing/cycle/CP0-hazard groups fail)

**System Requirements**:
- **OpenGL 3.3+ required** - No software fallback available
- Compatible graphics hardware with OpenGL 3.3+ support

## Development Priorities

For detailed development roadmap, see the [N64 README](../../../crates/systems/n64/README.md#future-development).

### Short Term
1. Complete texture sampling implementation
2. Expand RDP command coverage
3. Improve VI integration

### Medium Term
1. **Pixel-accurate software RDP** (M3, essential for commercial games)
2. Performance (RSP/RDP)
3. Controller Pak

### Long Term
1. Cycle-accurate timing
2. TLB and cache emulation
3. Commercial game compatibility

## Building and Debugging

### Build Commands
```bash
# Default (OpenGL renderer - always enabled)
cargo build --package emu_n64 --profile release-quick

# Frontend with N64 support
cargo build --profile release-quick
```

### Debug Logging
```bash
# CPU execution trace
cargo run --profile release-quick -- rom.z64 --log-cpu trace

# Interrupt debugging
cargo run --profile release-quick -- rom.z64 --log-interrupts info

# PPU/graphics debugging
cargo run --profile release-quick -- rom.z64 --log-ppu info
```

## References

### Documentation
- **[N64 System README](../../../crates/systems/n64/README.md)** - Detailed implementation docs
- **[Architecture documentation](architecture.md)** - Overall emulator architecture
- **[User Manual](../user/)** - User manual and features
- **[AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md)** - Implementation guidelines

### Hardware Reference
- **[VR4300 CPU Reference](../references/mips-r4300i.md)** - CPU documentation
- See N64 README for additional hardware references

## Change History

This document tracks high-level status. For detailed change history:
- See git commit log for implementation changes
- See N64 README for architecture and component details
- Historical detailed session logs have been archived

**Major Milestones**:
- **January 2026**: OpenGL renderer made mandatory, software renderer removed (~850 lines)
- **January 2026**: Basic RDP rendering, test ROMs working
- **December 2025**: Initial MIPS R4300i CPU implementation
- **November 2025**: Project structure and core components

---

**Document Status**: This is a high-level status overview. For implementation details, always refer to the [N64 System README](../../../crates/systems/n64/README.md).

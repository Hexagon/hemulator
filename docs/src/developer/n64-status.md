---
title: "N64 Status"
seo_title: "Hemulator N64 Status: RSP, RDP and Recompiler"
description: "What works in Hemulator's low-level N64 emulation: VR4300 and RSP recompilers, pixel-accurate RDP, audio, test ROM results and known gaps."
parent: "Developer Manual"
nav_order: 3
---
# N64 Emulator Development Status

**Last Updated**: January 1, 2027  
**Status**: Functional. CPU, RSP and RDP low-level emulated; n64-systemtest passes 3721/3721  
**ROM Tested**: n64-systemtest (all pass), krom RDP test ROMs (match reference captures in shape), homebrew demos (see the [system README](https://github.com/Hexagon/hemulator/blob/main/crates/systems/n64/README.md))

## Overview

For detailed implementation information, see:
- **[N64 System README](https://github.com/Hexagon/hemulator/blob/main/crates/systems/n64/README.md)** - Complete implementation details
- **[Architecture Documentation](architecture.md)** - Overall emulator architecture
- **[User Manual](../user/index.md)** - End-user features and limitations

## Current Implementation Status

### ✅ Working Components

**Core System**:
- ✅ **VR4300 CPU** - `emu_core::cpu_vr4300`: full MIPS III integer unit, precise exceptions, 32-entry TLB, I/D caches, FPU with VR4300 unimplemented-operation semantics. Block engine and Cranelift recompiler (x86-64/AArch64), bit-identical to the interpreter. Passes all CPU tests in n64-systemtest.
- ✅ **Memory Bus** - 8MB RDRAM (Expansion Pak) with modelled RDRAM/RI registers, MI repeat mode, RCP 32-bit bus write semantics, cartridge ROM
- ✅ **PI** - 16-bit PBUS model (bus latch, posted writes, DMA timing and block algorithm), CIC detection by IPL3 CRC (6101/6102/6103/6105/6106/7102)
- ✅ **VI** - Software scanout (640x480 raster, scaling, interlace, anti-aliasing, dither and divot filters, gamma, half-line interrupts)
- ✅ **ISViewer** - Debug text output (used by n64-systemtest)
- ✅ **Cartridge Loading** - Z64/N64/V64 formats with byte-order conversion
- ✅ **Save States** - the whole machine; loading is bit-exact (picture, sound and RDRAM are the same with and without reloading)

**RSP (Reality Signal Processor)** — low-level emulation (ported from ares):
- ✅ Scalar unit with branch delay slots, COP0 (SP + DPC registers), BREAK/halt
- ✅ Vector unit: all COP2 computational ops, LWC2/SWC2 (all forms), VRCP/VRSQ tables, flags
- ✅ Pipeline timing model (dual issue, load-use and vector stalls, branch penalties)
- ✅ SP DMA (count/skip, pending/current registers), semaphore, SIG0–SIG7, IMEM/DMEM mirrors
- ✅ Game microcode (graphics and audio) runs as-is
- ✅ Block engine and Cranelift recompiler (x86-64/AArch64) for scalar and vector unit, bit-identical to the interpreter
- ❌ Single-step mode (SP_STATUS bit 5) not implemented

**RDP (Reality Display Processor)** — pixel-accurate software rasterizer (`crates/systems/n64/src/rdp/`), optionally on worker threads with bit-identical output:
- ✅ Sequential Rust port of parallel-rdp (MIT), which is bit-exact against angrylion/hardware tests
- ✅ All commands: edge-coefficient triangles (shade/texture/Z), texture/fill rectangles, loads, tiles, modes, colors, images
- ✅ Eight pixels at a time (AVX2 where the processor has it) for the usual modes, bit-identical to drawing pixel by pixel
- ✅ 1-cycle, 2-cycle, COPY and FILL; combiner, blender (with divider LUT), coverage/AA, alpha compare and dither, Z buffer with compression and all Z modes
- ✅ Full TMEM model and every texture format incl. TLUT, YUV, LOD/detail/sharpen
- ✅ Draws straight into RDRAM (hidden 9th bit modelled); DPC STATUS/XBUS behave like hardware (all RDP tests in n64-systemtest pass)
- ✅ 2 and 4 times the resolution with the host's graphics card (wgpu compute), for the television only; off from the start. Left to the original resolution: YUV textures, conversion of filtered textures, and the combiner's previous pixel
- ⏳ 1-cycle LOD_FRAC uses the 2-cycle LOD path (hardware value is not documented)
- ⏳ Unsupported TMEM load size combinations are ignored (hardware produces garbage)
- ⏳ Chroma key not applied

**Audio**:
- ✅ AI per ares: 2-entry DMA FIFO, DAC timing from AI_DACRATE, length countdown, status/interrupts; 44.1 kHz output to the frontend
- ✅ Audio microcode runs on the RSP LLE

**Save System**:
- ✅ **EEPROM** - 4Kbit/16Kbit on joybus channel 4 (PIF command list parsed like hardware: padding, skips, error flags)
- ✅ **Controllers** - PIF latches the joybus list on SI write and runs it on every SI read; empty ports report no device
- ✅ **SRAM** - 32 KB, and 96 KB in three banks
- ✅ **Flash RAM** - MX29L1100/MX29L1101 command model
- ✅ **Cartridge saves on disk** - stored per game by the GUI (`saves/<rom hash>/saveram.srm`)
- ✅ **Detection** - the kind of chip shows in how the game uses it; only the games with a 16 Kbit EEPROM are listed, because games ask for the size. Homebrew ROMs can name it in the header
- ✅ **Controller Pak** - joybus 0x02/0x03 with address CRC-5 and data CRC-8, pak-inserted status latch, formatted blank pak; accessory slot is modular (`accessory.rs`). The GUI keeps a 32 KB `.mpk` for each controller and game in `saves/<rom hash>/` and also accepts a mounted `.mpk`
- ✅ **Rumble Pak** - chosen for each controller under **View → Machine**

### ⏳ Known Gaps

- ⚠️ **Timing** - CPU stalls for cache misses and uncached reads, and the time the RDP needs per command, are estimates (`cpu_vr4300/mod.rs`, `rdp/timing.rs`); games can depend on a picture taking longer than one video frame. The timing, cycle and CP0-hazard builds of n64-systemtest fail 5 tests
- ⚠️ **PI bus timing** - reads always succeed, also with BSD timings that are too fast for a real ROM; the demo of MGC 2011 uses that to detect emulators
- ⚠️ **9th bits of RDRAM** - only the RDP writes them, so pixels that the CPU or the RSP draws over a picture of the RDP keep its coverage, which the VI filters use
- ⚠️ **Speed** - CPU and RSP use recompilers on x86-64/AArch64; the RDP rasterizes on worker threads, eight pixels at a time. A laptop with a Core i7-8850H (6 cores, 2.6 GHz) emulates the 3D scenes measured so far about three times as fast as a console, headless and plugged in (December 25, 2026). Slower computers, power saving modes and processors without AVX2 can fall below full speed in heavy scenes. On hosts that emulate below real time, the GUI drops the backlog and presents every frame

## Testing

```bash
cargo test --package emu_n64
```

External verification (ROMs are not part of the repository):
- **n64-systemtest** (https://github.com/lemmy-64/n64-systemtest): 3721/3721
- **nemu64-test** (https://github.com/thelemmy/nemu64-test), its successor with more tests (3.0.0, December 24, 2026): 4715/4715, and 425 of 1630 timing tests
- **krom RDP tests** (https://github.com/PeterLemon/N64, `RDP/`): shapes match the reference captures; not compared pixel by pixel since the VI filters were added

Headless runner:
```bash
cargo run --release -p emu_n64 --example n64_headless -- rom.z64 600 out.ppm
# N64_FB=fb.ppm:240  dump the VI framebuffer straight from RDRAM
# N64_SNAP=100       also write every 100th frame
# N64_PC=50          print PC/VI/RSP state every 50 frames
# N64_WAV=out.wav    record the audio output
# N64_HASH=1         print hashes of RDRAM and sound at the end
# N64_PICTURES=1     print a hash of all pictures together
# N64_STATE=300,900  save, start a new machine and load before these frames
# N64_STATE_OUT=300:a.json  write the state before that frame to a file
# N64_STATE_IN=a.json       start from such a file
# N64_PEEK=80744478  print these RDRAM words before each frame
```

## Development Priorities

1. Performance (native FPU arithmetic in the VR4300 recompiler)
2. Cycle-accurate timing

## References

- **[N64 System README](https://github.com/Hexagon/hemulator/blob/main/crates/systems/n64/README.md)**
- **[VR4300 CPU Reference](../references/mips-r4300i.md)**
- [parallel-rdp](https://github.com/Themaister/parallel-rdp) (MIT) - RDP reference
- ares N64 core (ISC) - behavioural reference for RSP, DPC, PI, RDRAM/RI, VI

**Major Milestones**:
- **December 2026**: RSP vector unit in the recompiler, larger pieces of native CPU code, RDP drawing eight pixels at a time (AVX2), devices catch up only when something is due; heavy 3D scenes two to three times as fast
- **December 2026**: PAL consoles
- **December 2026**: Memory and RDP timing, background RSP recompiler, status Functional
- **December 2026**: Complete save states, cartridge saves on disk
- **December 2026**: Recompilers for the RSP and VR4300 (Cranelift), gamepads with analog stick, Controller Pak saved per game
- **December 2026**: Threaded RDP (worker threads, line-interleaved bands, RDRAM page fence); bit-identical output
- **December 2026**: M3 - pixel-accurate software RDP replaces the OpenGL/HLE renderer; n64-systemtest 3721/3721
- **December 2026**: M2 - RSP LLE replaces RSP HLE
- **December 2026**: M1 - new VR4300 core, RDRAM/RI/PI models, IPL3 boot
- **January 2026**: Basic RDP rendering, test ROMs working

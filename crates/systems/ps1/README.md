# PlayStation 1 (PS1/PSX) Implementation

This document describes the PS1 (Sony PlayStation) implementation in Hemulator.

## Current Status

**✅ Functional** — Test programs, demos and the commercial discs tried so far run, with the
gaps listed below. Few commercial games have been available for testing.

**Verified**:

- Amidog `psxtest_cpu` and `psxtest_cpx` (exceptions, breakpoints, bus errors): no errors.
  `psxtest_gte`: all registers and timings correct; the opcode part was run up to RTPS without
  errors (it takes hours). `irq`, `no_code` and `where_am_i` show the expected picture.
- Amidog's demo Tajmiing measures the frame time and accepts it as that of an NTSC console.
- krom (PeterLemon) `CPUTest` 31/31, the in-repo smoke test `test_roms/ps1/test.exe`.
- JaCzekanski's `cdrom/timing` shows command, seek and sector timings close to the
  real-hardware log; `timers` reports delays within a few cycles of it.
- About 35 demos (discs and executables) were run and, where Mednafen starts them, compared
  with it. SPU envelopes and volume sweeps match Mednafen sample by sample.

`cargo run --release -p emu_ps1 --example run -- FILE OUT FRAMES EVERY --bios BIOS` runs a disc or
an executable without a window and saves pictures, sound, RAM and VRAM.

Commercial discs (SCPH-1001 BIOS, headless `disc_boot` harness): Castlevania: Symphony of the
Night (USA) plays its intro FMV and reaches the title screen; Rally Cross (Europe) reaches its
main menu; Tetris Plus (Europe) plays its intro sequence (logos, loading screen, story); Gran
Turismo (Europe) shows its notice screens, then stays black inside its CD streaming interrupt
handler.

### What Works

- ✅ **MIPS R3000A CPU** — Full MIPS I instruction set via the `cpu_mips_r3000a` core crate
- ✅ **GPU** — 2D/3D graphics rendering
  - 1 MB VRAM (1024×512, 16-bit pixels)
  - Rasterizer (`gpu/raster.rs`) verified pixel-exact against real-hardware VRAM dumps
    from JaCzekanski ps1-tests (triangle, quad, clipping, rectangles, texture-flip,
    texture-overflow, uv-interpolation, transparency, vram-to-vram-overlap):
    hardware fill rule, fixed-point colour/UV gradients evaluated from the first vertex,
    quads split as (v0,v1,v2)+(v1,v2,v3)
  - Textured primitives with 4-bit, 8-bit, and 15-bit texture modes, texture window,
    raw/modulated texturing
  - 2 KB texture cache (`gpu/texture.rs`), cleared by GP0(01h) and by VRAM transfers
  - CLUT cache: palettes are cached between primitives and reloaded only for a new CLUT
    position or when more entries are needed; GP0(01h) clears it
  - Semi-transparency blending (4 modes); texel STP bit controls per-pixel transparency
  - Rectangles with texture flip (GP0(E1h) bits 12/13)
  - Lines and polylines (flat and Gouraud) with the hardware step algorithm
  - Dithering (4×4 matrix) for Gouraud/texture-blended polygons and all lines
  - GPUSTAT: raw texpage bits, texture-disable latch (GP1(09h)), DMA request / ready bits
  - Render timing: 16-word GP0 FIFO; each command keeps the GPU busy for a per-pixel time
    fitted to JaCzekanski's gpu/bandwidth (within 5 %), later drawing commands wait in the
    FIFO, GPUSTAT bits 25/26/28 follow it
  - Line-by-line display (`gpu/display.rs`): register changes in the middle of a frame show
  - GPU interrupt (GP0(1Fh))
  - Display resolutions up to 640×480 with correct 5→8-bit color expansion
  - GP0 rendering commands and GP1 display-control commands
  - VRAM-to-VRAM copies (line-buffered, mask bits) and CPU→VRAM transfers (mask bits)
  - Large-primitive culling (> 1023px wide or > 511px tall)
  - Interlace odd/even field tracking in GPUSTAT; in 480-line mode drawing skips the lines of
    the displayed field unless GP0(E1h) bit 10 allows them
  - VBlank interrupt generation
- ✅ **DMA Controller** — 7 channels (MDEC-in/out, GPU, CD-ROM, SPU, PIO, OTC)
  - Burst, block and linked-list modes, chopping, DPCR priorities, device requests (DREQ)
  - Time-based: each burst (transfer, chopping window, block or list node) stalls the CPU
    for its length; the CPU runs between bursts. Costs fitted to JaCzekanski's
    dma/chopping (within about 5-10 %)
  - MADR/BCR updated like hardware; CHCR read/write masks (OTC: bits 24/28/30)
  - DMA interrupt controller with channel-level enable/mask
- ✅ **Root counters** (`timers.rs`) — All clock sources (system clock, dot clock, HBlank,
  system clock/8), sync modes 0-3 for HBlank/VBlank, reset at target or 0xFFFF, one-shot/repeat,
  pulse/toggle IRQ line, reached flags cleared on read
- ✅ **Video timing** (`Gpu::advance`) — 53.693 MHz (NTSC consoles) or 53.203 MHz (PAL
  consoles, by the BIOS region) video clock, 3412.5/3405 clocks per line, 263/314 lines, HBlank at the end of the horizontal display range, VBlank outside the vertical range,
  GPUSTAT bit 31 (even/odd line or interlace field), bit 13
- ✅ **CPU timing** — 4 KB instruction cache (tags/valid bits, line fill from the missed word,
  isolated-cache stores invalidate), RAM/BIOS/I/O load and fetch delays, 4-entry write queue
  (stores drain in the background; loads and bus fetches wait for it), MULT (6/9/13) and
  DIV (36) latency stalling MFHI/MFLO
- ✅ **Scheduling** — Peripherals are synchronised every 32 CPU cycles and before every I/O
  access; a frame ends when VBlank starts
- ✅ **SIO0 controllers and memory cards** (`sio.rs`, `pad.rs`, `memcard.rs`) — JOY_* registers,
  byte timing from JOY_BAUD/JOY_MODE, /ACK with IRQ7, slot select; digital pad (ID 5A41h) and
  DualShock (analog mode 5A73h, config mode F3h with commands 43h-4Dh, Analog button);
  memory cards (128 KB, Read/Write/Get ID, FLAG, checksums, formatted blank cards).
  Light gun Namco GunCon (5A63h) in port 1, aimed with the pointer.
  JaCzekanski's `input/pad` test reports every button; the BIOS memory card manager works.
- ✅ **Save states** — Every component derives serde `Serialize`/`Deserialize` (large memories
  as compressed blobs via `emu_core::serde_state`, CPU via `CpuR3000A::save_state`); the BIOS,
  disc and memory card contents are kept from the running machine. Replay after a load is
  bit-identical (harness test `save_state_replay`)
- ✅ **Interrupt Controller** — I_STAT / I_MASK registers, IRQ routing to CPU COP0
- ✅ **Memory Bus** — 2 MB main RAM, 1 KB scratchpad, 512 KB BIOS ROM, I/O ports
- ✅ **BIOS Loading** — Required 512 KB BIOS ROM (`bin`/`rom`)
- ✅ **PS-X EXE side-loading** — With a BIOS the executable is injected when the BIOS jumps
  to its shell at `0x80030000` (kernel ready); without a BIOS it starts directly (bare-metal
  test programs only). BSS is cleared and `$gp`/`$sp`/`$fp` are set from the header.
- ✅ **Debug TTY** — BIOS putchar (A(3Ch)/B(3Dh)) and the expansion-2 DUART (`0x1F802023`)
  are captured; read with `Ps1System::take_tty_output()`.
- ✅ **Load delay slots** — The delay slot sees the old register value, a write in the slot
  wins over the load, back-to-back loads cancel, LWL/LWR merge with a load in flight
- ✅ **GTE (COP2)** — Geometry Transform Engine; all commands implemented:
  - RTPS/RTPT (perspective transform), NCLIP (back-face culling), AVSZ3/4 (Z-sort)
  - MVMVA (general matrix×vector), OP (outer product), SQR (square)
  - NCS/NCT, NCDS/NCDT, NCCS/NCCT (normal-color lighting pipelines)
  - CC, CDP, DCPL (color operations), DPCS/DPCT (depth cue), INTPL, GPF, GPL
  - FLAG register, the hardware's division and the execution time of every command
- ✅ **SPU** — 24 ADPCM voices, Gaussian interpolation, ADSR and volume sweeps, pitch
  modulation, noise, reverb, capture buffers, IRQ, FIFO/DMA transfers, CD audio input
- ✅ **MDEC** — macroblock decoder (`mdec.rs`): RLE, quant/scale tables, IDCT, 4/8/15/24-bit
  output, 32-word input FIFO handed to the decoder when full, per-block output FIFO with
  pipeline stalls and decode time (status flags follow JaCzekanski mdec/step-by-step-log),
  DMA0/DMA1 driven by the MDEC data requests, DMA1 16x16 re-ordering; verified
  against JaCzekanski mdec tests (4-bit exact, 8/15-bit within one step, frame and movie)
- ✅ **CD audio** — CD-DA and XA-ADPCM (`xa.rs`: 4/8-bit, mono/stereo, 37.8/18.9 kHz,
  25-point zigzag resampling) through the CD volume matrix and mute bits
- ✅ **Debugger** — Full `Debugger` trait implementation via `crates/systems/ps1/src/debugger.rs`:
  - CPU state: all 32 GPRs, PC, HI, LO, COP0 SR/Cause/EPC, status-register flags
  - Memory regions: Main RAM, Scratchpad, I/O, BIOS, KSEG0/KSEG1 mirrors
  - Physical address translation (KSEG0/KSEG1 → physical) for memory reads
  - MIPS R3000A disassembly via `disasm_mips_r3000a` (all MIPS I + GTE COP2 ops)
- ✅ **Instruction Tracing** — Circular-buffer instruction trace with CPU state snapshots;
  enabled with `--trace-instructions` CLI flag; configurable history depth via `--trace-limit`
- ✅ **Breakpoints** — Execute breakpoints via `BreakpointManager`; `step_frame` stops before the
  instruction, `check_breakpoint()` tells where, and the next call goes on. Read and write
  breakpoints stop after the instruction that touched the address.
  Set via `--breakpoint`, `--read-breakpoint` and `--write-breakpoint`, or the Debug tab of the Inspector.
- ✅ **GPU Inspector Tab** — Live GPU state viewer in the Inspector dock:
  - GPUSTAT register decoded (draw/display mode, color depth, interlace, DMA direction)
  - Drawing area (left/top/right/bottom) and drawing offset (X/Y)
  - Texture page (X/Y, bit depth, semi-transparency mode), texture-window mask/offset
  - Display area (VRAM X/Y, horizontal/vertical ranges), display enable/disable
  - Timing info (current scanline, VBlank flag, IRQ flag)

### What's Missing

- ⏳ **Game Compatibility** — Few commercial discs were tested; Gran Turismo stopped after its notice screens when last tried
- ⏳ **Controllers** — No multitap or mouse, and no light gun with the interrupt of the console
  (Konami Justifier). The GunCon has not been tried with its games
- ⏳ **CD audio** — No XA emphasis and no sound map (ADPCM from RAM)

## Hardware Overview

| Component | Specification |
|-----------|---------------|
| CPU | MIPS R3000A @ 33.8688 MHz |
| RAM | 2 MB main RAM + 1 KB scratchpad (D-Cache) |
| GPU | Custom 2D/3D, 1 MB VRAM |
| SPU | 24-channel ADPCM, 512 KB sound RAM |
| CD-ROM | 2× speed drive |
| BIOS | 512 KB ROM |
| GTE | Geometry Transform Engine (COP2) |
| MDEC | Motion Decoder (FMV) |

## Memory Map (Physical)

| Address Range | Size | Description |
|---|---|---|
| `0x00000000–0x001FFFFF` | 2 MB | Main RAM |
| `0x1F000000–0x1F7FFFFF` | 8 MB | Expansion Region 1 |
| `0x1F800000–0x1F8003FF` | 1 KB | Scratchpad (D-Cache) |
| `0x1F801000–0x1F801FFF` | 4 KB | I/O Ports |
| `0x1F802000–0x1F802FFF` | 4 KB | Expansion Region 2 |
| `0x1FC00000–0x1FC7FFFF` | 512 KB | BIOS ROM |

## Module Structure

```
crates/systems/ps1/
├── src/
│   ├── lib.rs       # System trait impl, frame loop, EXE side-loading
│   ├── bus.rs       # Memory map, I/O dispatch, DMA execution
│   ├── cdrom.rs     # CD-ROM controller
│   ├── sio.rs       # SIO0 port (controllers, memory cards)
│   ├── pad.rs       # Digital pad / DualShock
│   ├── memcard.rs   # Memory card
│   ├── dma.rs       # DMA channel/controller registers
│   ├── exe.rs       # PS-X EXE parser
│   ├── irq.rs       # Interrupt controller (I_STAT/I_MASK)
│   ├── timers.rs    # Root counters 0-2
│   ├── debugger.rs  # Debugger trait: CPU state, memory regions, disassembly, breakpoints, tracing
│   ├── gpu/mod.rs   # GPU state machine (GP0/GP1), VRAM, transfers, inspector data
│   ├── gpu/raster.rs # Rasterizer: polygons, rectangles, lines, pixel pipeline
│   ├── spu/         # SPU: voices, envelopes, reverb, transfers (mod.rs) + tables.rs
│   ├── mdec.rs      # MDEC macroblock decoder (FMV)
│   └── xa.rs        # XA-ADPCM decoder and 44.1 kHz zigzag resampler
├── tests/
│   └── testexe_harness.rs  # Runs external test EXEs (PS1_TESTEXE=...)
└── Cargo.toml
```

## Usage

```rust
use emu_ps1::Ps1System;
use emu_core::System;

let mut ps1 = Ps1System::new();

// Mount required BIOS (512 KB PlayStation BIOS ROM)
let bios = std::fs::read("SCPH1001.BIN")?;
ps1.mount("bios", &bios)?;

// Optionally mount a PS-X EXE for direct execution
let exe = std::fs::read("game.exe")?;
ps1.mount("disc", &exe)?;

// Run one frame
let frame = ps1.step_frame()?;
println!("{}×{}", frame.width, frame.height);
```

**GUI / command-line:**
```bash
# Direct CLI launch with BIOS + PS-X EXE
hemu --bios SCPH1001.BIN game.exe
```

## Debugging

### Instruction Tracing

```bash
# Trace all executed MIPS instructions (last 10,000 by default)
hemu --trace-instructions --bios SCPH1001.BIN game.exe

# Limit trace buffer size
hemu --trace-instructions --trace-limit 5000 --bios SCPH1001.BIN game.exe

# Write the instruction trace to a file while debugging with a breakpoint configured
hemu --trace-instructions --trace-dump-file trace.txt --breakpoint 0x80030000 --bios SCPH1001.BIN game.exe
```

Each trace entry records the disassembled instruction and a full CPU state snapshot
(all 32 GPRs, PC, HI, LO, COP0 SR/Cause/EPC).

### Breakpoints

```bash
# Break execution at a specific address
hemu --breakpoint 0x80030000 --bios SCPH1001.BIN game.exe

# Multiple breakpoints
hemu --breakpoint 0x80030000 --breakpoint 0x80031000 --bios SCPH1001.BIN game.exe
```

Breakpoints can also be added and removed at runtime from the **Debug** inspector tab in the GUI.
Breakpoints on addresses that are read or written work the same way, with `--read-breakpoint` and
`--write-breakpoint`. They follow the CPU, not DMA.

### Debug Dump

```bash
# Dump CPU state + disassembly + memory map at a specific PC
hemu --debug-dump-pc 0x80030000 --bios SCPH1001.BIN game.exe

# Dump after N cycles
hemu --debug-dump-cycles 1000000 --bios SCPH1001.BIN game.exe
```

### GPU Inspector Tab

Open the **Inspector** dock (View → Inspector) when a PS1 game is loaded to see the live
**🎮 GPU** tab.  It shows:
- **GPUSTAT** register: draw mode, color depth, interlace, DMA direction, display enable
- **Drawing area** and **drawing offset**
- **Texture page**: X/Y base, bit-depth, semi-transparency mode, texture disable flag
- **Texture window** mask and offset
- **Display area**: VRAM X/Y origin, horizontal/vertical display ranges, 15-bit vs 24-bit color
- **Timing**: current scanline, VBlank status, IRQ flag

## Known Limitations

- **Audio gaps** — XA emphasis and the CD "sound map" (ADPCM from RAM) are not implemented
- **MDEC details** — decode time per block is an estimate (no hardware measurement); IDCT rounding differs by one step for some samples

See the [User Manual](https://hemulator.56k.guru/user/systems/playstation/) for user-facing notes.

## Testing

- `cargo test -p emu_ps1` runs unit tests and the smoke test (`test_roms/ps1/test.exe`, built
  from `test.s` with `build.sh`; needs `binutils-mipsel-linux-gnu`).
- External test executables are run with the harness (not in CI, files are not in the repo):

  ```bash
  git clone https://github.com/PeterLemon/PSX /tmp/PSX
  PS1_TESTEXE=/tmp/PSX/CPUTest cargo test -p emu_ps1 --release \
      --test testexe_harness -- --ignored --nocapture
  ```

  JaCzekanski's ps1-tests need building (PSn00bSDK) and a BIOS; when a `psx.log` sits next to
  an EXE the harness compares the TTY output with it line by line.

  `PS1_BIOS=<bios.bin>` boots through a real BIOS first, `PS1_FRAMES=<n>` sets the run
  length and `PS1_SHOT_DIR=<dir>` saves the last frame of each program as PPM. Programs
  that print to the TTY are judged by `PASS`/`FAIL` in the output, krom's screens by the
  colour of the result column.
- Disc boot: `PS1_BIOS=<bios> PS1_DISC=<image.cue|.chd|.bin|.iso> cargo test -p emu_ps1 --release
  --test testexe_harness disc_boot -- --ignored --nocapture` boots the image through the BIOS
  and prints the TTY (and compares a `psx.log` next to the image). A test disc can be made from
  any PS-X EXE: put it in a folder as `PSX.EXE` with a `SYSTEM.CNF` containing
  `BOOT = cdrom:\PSX.EXE;1`, run `genisoimage -o disc.iso <folder>`, and wrap the ISO in Mode 2
  sectors with `emu_core::optical::sector::RawSector::mode2_form1` (or load the .iso directly).

## References

- **nocash PSX-SPX Specifications**: <https://psx-spx.consoledev.net/graphicsprocessingunitgpu/> — comprehensive PS1 hardware reference (GPU chapter used for all rendering fixes)
- **nocash PSX-SPX (mirror)**: <https://problemkaputt.de/psx-spx.htm>
- **PSX-SPX Timers**: <https://psx-spx.consoledev.net/timers/>
- **PSX-SPX GPU video timing**: <https://psx-spx.consoledev.net/graphicsprocessingunitgpu/#gpu-timings>
- **PSX-SPX Memory Control / cache control**: <https://psx-spx.consoledev.net/memorycontrol/>
- **JaCzekanski ps1-tests** (MIT, hardware logs `psx.log` and VRAM dumps): <https://github.com/JaCzekanski/ps1-tests>
- **PSX-SPX CPU specifications** (load delay, COP0, exceptions): <https://psx-spx.consoledev.net/cpuspecifications/>
- **PSX-SPX Controllers and Memory Cards** (SIO0 ports, pad/DualShock and card protocols): <https://psx-spx.consoledev.net/controllersandmemorycards/>
- **PSX-SPX Macroblock Decoder (MDEC)**: <https://psx-spx.consoledev.net/macroblockdecodermdec/>
- **PSX-SPX Sound Processing Unit** (SPU, reverb, XA-ADPCM): <https://psx-spx.consoledev.net/soundprocessingunitspu/>
- **PSX-SPX CD-ROM drive** (registers, commands, response timing): <https://psx-spx.consoledev.net/cdromdrive/>
- **ECMA-130** (CD-ROM sector format, EDC/ECC) and **ECMA-119** (ISO 9660), used by `emu_core::optical`
- **PSX-SPX PS-X EXE format**: <https://psx-spx.consoledev.net/cdromdrive/#filenameexe-general-purpose-executable>
- **krom (PeterLemon) PSX tests**: <https://github.com/PeterLemon/PSX> — CPU/GTE/GPU test programs
- **Avocado PS1 emulator** — reference implementation
- **Rustation PS1 emulator** — reference implementation

## License

Same as the parent Hemulator project.

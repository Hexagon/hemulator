# N64 Emulation - Nintendo 64 System

This crate implements Nintendo 64 emulation for the Hemulator project.

## Current Status

**Functional**: playable, with known gaps. The CPU, RSP and RDP are all low-level emulated. n64-systemtest passes completely (3721/3721) and commercial games run their own microcode and draw through the software RDP (Donkey Kong 64 plays its intro and 3D level demos, the title screen, main menu and file select respond to the controller, and a new game plays the opening story and continues into the first playable area). 31 of 32 homebrew demos from scene.org and pouët.net run (the first text screens of the POM '99 TRSI intro stay black because it never sets the RDP's primitive color and relies on what was left there). Few commercial games have been tested, and heavy 3D scenes can run below full speed on slow computers.

### What Works

- ✅ **VR4300 CPU** (`emu_core::cpu_vr4300`) - full MIPS III integer unit, precise exceptions, 32-entry TLB, 16 KB I-cache / 8 KB write-back D-cache, FPU with VR4300 semantics. Passes all CPU/TLB/cache/FPU tests in n64-systemtest.
- ✅ **Memory Bus** - 8MB RDRAM (Expansion Pak), RDRAM/RI register model, MI repeat mode, RCP 32-bit bus write rules, PIF boot, SP memory
- ✅ **PI** (`pi.rs`) - 16-bit PBUS with bus latch, posted writes, DMA block algorithm and timing; CIC detected from IPL3 CRC
- ✅ **FlashRAM** (`flashram.rs`) - MX29L1100/1101 command model
- ✅ **VI** (`vi.rs`) - software scanout to a 640x480 raster, 640x576 with PAL timing (scaling, interlace, half-line interrupts)
- ✅ **European games** - the region letter in the ROM header decides whether the console is NTSC or PAL (TV type, audio clock). A game that sets up PAL video timing runs at 50 fields per second
- ✅ **ISViewer** (`isviewer.rs`) - debug text output
- ✅ **AI** (`ai.rs`) - Audio Interface per ares: 2-entry DMA FIFO, DAC clocked from AI_DACRATE, AI_LENGTH countdown, status/interrupt semantics, address carry quirk; resampled (sample-and-hold) to 44.1 kHz stereo for the frontend
- ✅ **Cartridge Loading** - Z64/N64/V64 formats with byte-order conversion
- ✅ **Save States** - the whole machine; a loaded state continues bit for bit as the saved machine did
- ✅ **Controller Input** (`pif.rs`) - 4 controller ports via the PIF joybus
  - Command list latched on SI write (command bit 0) and run on every 64-byte SI read, like the real PIF / ares `joyParse`/`joyRun`; libultra polls with SI reads only after one setup write
  - Empty ports answer "no device" (`set_controller_connected`); port 1 is connected by default
  - All 14 buttons and the analog stick; the GUI feeds keyboard and gamepads through the generic input mapping (`crates/frontend/common/src/input.rs`) with a proportional, octagon-gated stick
- ✅ **RSP Low-Level Emulation** (`rsp/`) - game microcode (graphics, audio) runs on the emulated RSP (recompiled to native code on x86-64/AArch64)
  - Scalar unit with delay slots; vector unit with all computational ops, divide unit and every LWC2/SWC2 form
  - Pipeline timing: load-use and vector stalls, branch penalty, SU/VU dual issue
  - SP DMA (pending/current registers, count/skip, transfer time), status/signals/semaphore, SP_PC
  - Passes all RSP and SP tests in n64-systemtest
- ✅ **DP command interface** (`dpc.rs`) - DPC_START/END/CURRENT/STATUS/CLOCK semantics, XBUS (commands from DMEM), SYNC_FULL raises the DP interrupt
- ✅ **VI filters** (`vi/filter.rs`) - anti-aliasing by coverage, dither filter, divot filter, scaling, gamma and gamma noise, the same bit for bit as parallel-rdp; the machine option `picture_filters` turns them off
- ✅ **Test ROMs** - Multiple test ROMs for validation

### What's Missing for Full Compatibility

- ⏳ **RDP edge cases** - see TODO.md: 1-cycle LOD_FRAC (taken from the 2-cycle path), unsupported TMEM load size combinations (hardware gives garbage), chroma key not applied
- ✅ **Save System** - EEPROM, SRAM (32 and 96 KB), FlashRAM and a Controller Pak in each controller, stored per game by the GUI (`saves/<rom hash>/saveram.srm` and `controller_pak1.mpk` to `controller_pak4.mpk`). The kind of chip shows in how the game uses it; only cartridges with a 16 Kbit EEPROM are listed (`cartridge.rs`), because games ask for the size. Homebrew ROMs can name it in the header
- ⚠️ **Timing** - cache misses, uncached reads and RDP drawing take estimated, not measured, times

## Renderer Architecture

The RDP is a CPU software rasterizer (`src/rdp/`), no GPU is needed for the original resolution:

- `mod.rs` - command decoding, RDP state, DPC integration (`process_commands`), the threaded front end
- `queue.rs` - the ring that hands the commands to the workers
- `worker.rs` - rasterizer worker threads (line-interleaved bands)
- `raster.rs` - span setup, per-pixel shading (combiner, texture sampling), depth/blend, framebuffer load/store
- `raster/sharp.rs`, `sharp.wgsl`, `sharp/programs.rs` - the picture once more on the host's GPU, in 2 or 4 times the resolution (machine option `resolution`, `src/sharpness.rs`). Only the VI sees it. The GPU also draws the original resolution, and where that differs from RDRAM (written by the CPU, or a kind of drawing that the GPU leaves out), RDRAM is shown
- `raster/batch.rs`, `lanes.rs` - the same for eight pixels at a time, for the kinds of drawing that games mostly do
- `texture.rs` - TMEM, texture loads and sampling
- `timing.rs` - how long the RDP is busy
- `blender_lut.dat` - blender divider table (from parallel-rdp)

Commands behave as if they finished the moment the RDP reads them (`timing.rs` says when that is): CPU
readback, frame buffer effects and XBUS command lists behave like hardware.

### Threaded RDP

The rasterizer runs on worker threads while the emulation thread continues, and the result is
bit-identical to single-threaded rendering:

- The **front end** (emulation thread) parses every command when the RDP reads it, so DPC registers,
  `SYNC_FULL` and the DP interrupt are unchanged. It executes state commands and TMEM loads itself
  (loads read RDRAM at the right moment) and writes all commands into a ring (`rdp/queue.rs`), after a
  load also what it changed in TMEM. Every worker reads the ring at its own pace.
- **Page fence** (`memory.rs`): for every draw the front end notes its position in the ring at the
  4 KiB RDRAM pages it reads and writes (colour image and, when depth is tested/updated, depth image
  over the lines it covers). Every RDRAM access from the CPU, RSP DMA and PI/SI/AI DMA goes through
  `Rdram`, which waits only if a worker has not yet passed the last draw that uses the page. The VI's
  picture is read at the end of the field; what is about to change before that is copied first.
- **Bands** (`rdp/worker.rs`): with n workers, worker k draws the lines `y % n == k`. Every worker sees
  all commands, so their state copies stay identical and they agree on synchronisation points.
  Images are drawn in parallel when their lines cannot share bytes (even base and pitch, no
  wrap-around, overlapping images share base and pitch); otherwise the workers meet at a barrier, or
  worker 0 draws alone.

Thread count: `N64System::set_rdp_threads(n)` or the `HEMU_N64_RDP_THREADS` environment variable
(0 = RDP on the emulation thread). Default: 0 on one core, 1 on 2-3 cores, otherwise 2 with AVX2 (more
only make the computer hotter) and cores - 2 (max 4) without.

### Eight Pixels at a Time

The kinds of drawing that games mostly do go through all steps for eight pixels at once (`raster/batch.rs`),
with AVX2 if the processor has it. `Batch::new` turns down the rest, which `raster.rs` draws pixel by pixel.
That code is also the reference: the fast one gives the same bits in RDRAM, including the hidden 9th ones.
`HEMU_N64_RDP_SIMD=0` draws everything pixel by pixel, and `=1` uses eight pixels at a time without AVX2.

## Building

```bash
cargo build --package emu_n64
```

## Testing

```bash
cargo test --package emu_n64
```

Random programs compare the fast ways of running something with the simple one. A normal test run does a few
of them, and these variables choose others:

```bash
VR4300_FUZZ=0..2000 cargo test -p emu_core --features vr4300-jit fuzz  # CPU: blocks and native code against single steps
RSP_FUZZ=0..2000 cargo test -p emu_n64 rsp::fuzz                       # microcode: the same against the interpreter
SHARP_FUZZ=0..2000 cargo test -p emu_n64 fuzz_sharp                     # the GPU against the processor, needs a card or lavapipe
RASTER_FUZZ=0..5000 cargo test -p emu_n64 raster::fuzz                 # eight pixels at a time against single ones
RDP_FUZZ=0..200 cargo test -p emu_n64 rdp::fuzz                        # scenes: drawing threads against none
```

Verification ROMs (not in the repo): n64-systemtest passes 3721/3721, with and without the recompilers.
Its successor [nemu64-test](https://github.com/thelemmy/nemu64-test) (3.0.0, December 24, 2026) passes 4715/4715
with every one of the [switches](#performance) below. Of its additional timing tests, 425 of 1630 pass.
krom's `HelloWorld/*/HelloWorldRDP320x240` shows only the last letter: it rewrites one command buffer for each letter
without waiting, while the RDP is still filling the screen. That is a race in the ROM, not an RDP fault.
krom's RDP test ROMs
(PeterLemon/N64 `RDP/`) match the reference captures in shape (not compared
pixel by pixel since the VI filters were added). The headless runner can dump the VI framebuffer straight from RDRAM:
`N64_FB=out.ppm:240 n64_headless rom.z64 60 /dev/null`; `N64_SNAP=100` writes every 100th frame; `N64_WAV=out.wav` records the audio.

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
  ├── sram.rs                   - SRAM save chip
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
          └── VI (software scanout)
```

## Performance

The CPU runs the full hardware clock (93.75 MHz): 1,562,500 CPU cycles per 60 Hz frame, 1,875,000 per 50 Hz frame. `set_frame_cycles()` / `"n64_frame_cycles"` in `config.json` can lower it, but games then see a slower clock.

All of this gives the same results as the simple way, which is still there for comparison:

| Variable | Effect |
|---|---|
| `HEMU_N64_CPU_JIT=0` | CPU: no native code, only the block engine |
| `HEMU_N64_CPU_INTERP=1` | CPU: single steps |
| `HEMU_N64_RSP_JIT=0` | RSP: no native code, only the block engine |
| `HEMU_N64_RSP_INTERP=1` | RSP: plain interpreter |
| `HEMU_N64_IDLE_SKIP=0` | Idle loops run like any other code |
| `HEMU_N64_RDP_THREADS=n` | Number of drawing threads, 0 for none |
| `HEMU_N64_RDP_SIMD=0` | RDP: pixel by pixel. `1`: eight at a time without AVX2 |

`N64_HASH=1` and `N64_PICTURES=1` make the headless runner print hashes of RDRAM, sound and all pictures to check that.

- **Catching up when something is due** (`N64Bus::sync_interval`): RSP, RDP, PI, SI and AI are brought up to the CPU's time when one of them is going to interrupt it or reads more commands, and always before the CPU touches anything outside RDRAM. So the CPU never sees stale RCP state. While the RSP runs, it also catches up before the CPU writes to RDRAM uncached, so that it does not see a write before its time: libdragon reuses a command buffer as soon as the RSP has left it. Only the RSP cannot tell in advance when its program will interrupt the CPU: it catches up every 1024 cycles while it runs, so its interrupts can be up to 11 µs late.
- **Idle-loop skip**: a `b .` or `j .` with a NOP delay slot (how libultra waits for interrupts; games such as South Park run theirs as a jump in TLB-mapped memory) is fast-forwarded to the next time that something is due. COUNT/COMPARE and Random advance exactly as if the loop had run.
- **VR4300 block engine** (`emu_core::cpu_vr4300::block`): cached kernel code (KSEG0 and TLB-mapped pages) runs from the instruction cache without the work around every single step. A run ends when its cycles are used up (VI line, RCP sync), at Count = Compare, and after accesses to RCP/PI registers and COP0 instructions; Count and Random advance in bulk.
- **VR4300 recompiler** (`emu_core::cpu_vr4300::jit`, feature `vr4300-jit`, x86-64 and AArch64 hosts, Cranelift): what runs often is compiled in regions of up to 64 instructions, loops included, on a background thread; until the code is ready the block engine runs it, so results do not depend on compile timing. Regions jump to each other directly. Integer instructions, branches, multiplications of 32 bits, moves to and from the FPU, and loads/stores that hit the data cache are native. The usual FPU arithmetic is done by short helper functions, which leave an operation to the interpreter if there is anything unusual about it. LW, LHU, SH, SW and CACHE have helpers of their own for what native code cannot do itself, and CACHE needs none when the data cache does not hold the line it is for. The rest (cache misses, divisions, unaligned accesses, uncached and I/O accesses, exceptions) is the interpreter's. Code belongs to an address and the contents of its instruction cache lines, and checks them when it enters a line.
- **RSP block engine** (`rsp/block.rs`): straight-line runs of RSP code are cached per start PC *and* entry pipeline state, with the pipeline timing (stalls, dual issue, taken-branch penalty) worked out once when the block is built. A block can stop at any issue boundary (time budget, halt, DMA into IMEM) and resume there on the next RCP sync, leaving PC, branch unit and pipeline exactly as the interpreter would.
- **RSP recompiler** (`rsp/jit.rs`, x86-64 and AArch64 hosts, Cranelift): blocks that run often are joined to traces and compiled on a background thread. Scalar unit, DMEM accesses and the vector unit are native, with the host's 128-bit vector instructions; the divide unit and COP0 are calls. Registers, accumulator and flags stay in host registers for a whole trace. Compiled code is cached by the contents of IMEM, so swapped microcode is compiled once.
- **RDP**: threads and eight pixels at a time, see [Renderer Architecture](#renderer-architecture).

Frames per second with `n64_headless` (`release-quick`) on a laptop with a Core i7-8850H (6 cores, 2.6 GHz), plugged in:

| | Full speed | Measured |
|---|---|---|
| South Park Rally (PAL), in a race | 50 | 175 |
| South Park, first level | 60 | 170 |
| Zelda: Ocarina of Time, title screen | 60 | 450 |
| Super Mario 64, title screen | 60 | 290 |

The emulation thread is the limit. In the race it spends 14 % of its time in native CPU code, 9 % in the helpers for FPU arithmetic, 7 % copying finished pictures and 4 % in native RSP code. With AVX2 a single drawing thread can nearly keep up with it; without, the RDP needs several times as long and is the limit. In power saving mode, on battery, the same laptop has about a third of this speed.

## Known Limitations

See [User Manual](https://hemulator.56k.guru/user/systems/n64/) for the complete list of user-facing limitations.

**Main limitations preventing full game compatibility**:
1. **Timing** - the VI works in whole lines; memory stalls and RDP drawing times are estimates, and interrupts from the RSP can be up to 11 µs late
2. **Accessories** - only the Controller Pak and the Rumble Pak; no Transfer Pak
3. **Speed** - slow computers, power saving modes and processors without AVX2 can fall below full speed in heavy 3D scenes (the GUI then runs slower than real time but presents every frame). Hosts other than x86-64 and AArch64 have no recompilers

## Future Development

### Critical for Commercial Games
1. **Performance** - native FPU arithmetic in the VR4300 recompiler, handing finished pictures to the frontend without copying them

### Nice to Have
1. RSP single-step mode
2. Transfer Pak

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

#### Overflow Traps
ADD, ADDI, SUB, DADD, DADDI and DSUB raise an integer overflow exception; the unsigned variants (ADDU, ADDIU, SUBU, ...) never trap.

#### Memory Alignment
Unaligned LH/LW/LD/SH/SW/SD and instruction fetches raise address error exceptions (AdEL/AdES). Unaligned access uses LWL/LWR/LDL/LDR and SWL/SWR/SDL/SDR.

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

- **Project Documentation**: See [README.md](../../../README.md), [User Manual](https://hemulator.56k.guru/user/systems/n64/), and [AGENTS.md](../../../AGENTS.md)
- **Controller Pak**: ares `ares/n64/controller/gamepad/gamepad.cpp` (pak read/write, detect latch, `formatControllerPak`) and `ares/n64/pif/hle.cpp` (`addressCRC`, `dataCRC`); [n64brew: Controller Pak](https://n64brew.dev/wiki/Controller_Pak)
- **PIF / joybus**: ares `ares/n64/pif/hle.cpp` (`intA`, `joyParse`, `joyRun`) and [n64brew: PIF-NUS](https://n64brew.dev/wiki/PIF-NUS) / [Joybus Protocol](https://n64brew.dev/wiki/Joybus_Protocol); stick range from [n64brew: Controller](https://n64brew.dev/wiki/Nintendo_64_Controller)
- **RDP**: [parallel-rdp](https://github.com/Themaister/parallel-rdp) (MIT, Hans-Kristian Arntzen) - the software RDP is a sequential Rust port of its shader logic, and `rdp/blender_lut.dat` comes from its `luts.hpp`. angrylion/MAME RDP code was deliberately not used (non-MIT licences).
- **Hardware references**: NEC VR4300 User's Manual; [n64brew wiki](https://n64brew.dev/); ares N64 core (ISC licence) as behavioural reference for RDRAM/RI, PI, PIF joybus, AI, FlashRAM, VI, DPC and VR4300 quirks
- **Test suites**: [n64-systemtest](https://github.com/lemmy-64/n64-systemtest), [PeterLemon/N64](https://github.com/PeterLemon/N64) (krom)
- **Headless runner**: `cargo run --release -p emu_n64 --example n64_headless -- <rom> <frames> <out.ppm>` (ISViewer output goes to stdout)
- **Test ROMs**: See `../../../test_roms/README.md`

## License

Same as the parent Hemulator project.

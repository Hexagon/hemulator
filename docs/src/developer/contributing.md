---
title: "Contributing"
seo_title: "Contributing to Hemulator"
description: "How to build Hemulator from source, run its checks, debug emulated systems and send a pull request."
parent: "Developer Manual"
nav_order: 2
---
# Contributing to Hemulator

**Hemulator is a free and open source community project** founded and maintained by **[@Hexagon](https://github.com/Hexagon)** and **[@Oliodh](https://github.com/Oliodh)**, and built by volunteers.

## Ways to Help

- **Report a game**: play it and send a [game report](https://github.com/Hexagon/hemulator/issues/new?template=game_report.yml), also when it runs well. Working games go on the [compatibility list](../compatibility/index.md).
- **Report an operating system** on the PC with the [form for those](https://github.com/Hexagon/hemulator/issues/new?template=os_report.yml). It goes on the [list of operating systems](../compatibility/operating-systems.md).
- **Report a bug** in the program: say which system and version, and what you expected. Use the [bug report form](https://github.com/Hexagon/hemulator/issues/new?template=bug_report.yml).
- **Suggest or add a feature**, fix a bug, or improve performance.
- **Correct the documentation**: every page has an "Edit this page" link at the bottom.

A corrected typo is as welcome as a new system.

## Getting Started

Fork the repository, make a branch from `main`, and send a pull request. CI builds and tests it on Linux and Windows. For a change that cannot affect all of that, [a word in the title](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md#choosing-the-ci-for-a-pull-request) makes CI faster: `[ci linux]` leaves out Windows, `[ci nes]` tests only that system, and `[ci none]` is for text and images.

**For Users**: See [User Manual](../user/index.md) for usage instructions.

**For Architecture Details**: See [Architecture Overview](architecture.md) for high-level architecture, or [ARCHITECTURE.md](https://github.com/Hexagon/hemulator/blob/main/ARCHITECTURE.md) in the repository for complete details.

**For Implementation Guidelines**: See [AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md) in the repository root for detailed implementation patterns and CI requirements.

## Pre-Commit Checks (REQUIRED)

Before committing any code, run this and make sure that it passes:

```bash
python3 .github/scripts/check.py
```

It runs rustfmt, Clippy and the tests of what your change affects: the crates with changed files and, for a chip in `emu_core`, the systems that use it. It needs Python 3.11 or later. To check everything, as CI does:

```bash
cargo fmt --all -- --check
cargo clippy --workspace --all-targets -- -D warnings
cargo build --workspace
cargo test --workspace
```

Add tests for new features.

CI runs all of these. The first build of everything takes several minutes, since SDL2 is compiled from source. See [Single-System Builds](#single-system-builds-fast-development-workflow) for a faster way to work.

## Build Dependencies

### Linux Development Dependencies

On Ubuntu/Debian, install these packages before building:

```bash
sudo apt-get update
sudo apt-get install -y libasound2-dev libwayland-dev pkg-config cmake
```

**Required packages:**
- `libasound2-dev` - Required for audio support (ALSA)
- `libwayland-dev` - Required for windows under Wayland
- `pkg-config` - Required for library detection during build
- `cmake` - Builds the SDL2 that comes with the program. A C and C++ compiler is needed too (`build-essential`)

### 32-bit Linux Builds (i686)

For building 32-bit binaries on 64-bit Linux (e.g., for release packaging):

```bash
sudo dpkg --add-architecture i386
sudo apt-get update
sudo apt-get install -y gcc-multilib g++-multilib \
  libasound2-dev:i386 libwayland-dev:i386 libx11-dev:i386 libxext-dev:i386
```

**Required packages:**
- `gcc-multilib` - 32-bit C compiler support and libraries
- `g++-multilib` - 32-bit C++ compiler and standard library (required for SDL2 bundled build)
- The `:i386` packages - 32-bit libraries for sound and windows. The [release workflow](https://github.com/Hexagon/hemulator/blob/main/.github/workflows/release.yml) shows how `pkg-config` is told to use them

**Note**: The `g++-multilib` package is essential because SDL2's bundled build compiles C++ code from source using CMake. Without the 32-bit C++ standard library, the build will fail with linker errors like `cannot find -lstdc++`.

### Windows and macOS

Besides the Rust toolchain, a C++ compiler and CMake are needed to build SDL2: Visual Studio Build Tools on Windows, Xcode Command Line Tools and CMake on macOS. macOS is not tested in CI, and there are no releases for it.

## Build Profiles

| Profile | Command | Use |
|---------|---------|-----|
| `dev` | `cargo build` | Tests and debugging. Optimization level 1, since emulation is too slow without any |
| `release-quick` | `cargo build --profile release-quick` | Daily work with the program. Level 2, no link time optimization, so it builds fast after a change |
| `release` | `cargo build --release` | Releases and measurements of performance. Level 3 and link time optimization, slow to build |

## Single-System Builds (Fast Development Workflow)

When working on a specific emulated system, you can build and test only that system crate without compiling the full frontend (egui, SDL2, all other systems).

### Build / Test a Single System

```bash
# Build only the NES system crate
cargo build -p emu_nes

# Run only the NES unit tests
cargo test -p emu_nes

# Other systems follow the same pattern
cargo test -p emu_snes
cargo test -p hemu_gba      # The only one with another prefix
```

### Test a Single Module

```bash
# A chip in emu_core, alone
python3 .github/scripts/check.py --own core/cpu_6502

# The chip and all systems that use it
python3 .github/scripts/check.py core/cpu_6502

# A module of a system
python3 .github/scripts/check.py --own pc/disk_image
```

`--list` shows the commands without running them. The recompilers of `emu_core` are only built with the features `x86-jit` and `vr4300-jit`, which the script adds.

These commands compile only `emu_core` and the target system. [Architecture Overview](architecture.md#crates) lists the crates.

### Run With Only the Picture

When you need a running window to see rendered frames, use the `--no-gui` flag. It shows the picture without menus and panels:

```bash
# Run a ROM
cargo run --profile release-quick -- --no-gui game.nes

# Start a system that runs without a game
cargo run --profile release-quick -- --no-gui --system pc

# As fast as possible, with the speed in the terminal
cargo run --profile release-quick -- --no-gui --benchmark game.sfc
```

It is the same window and main loop as with the GUI, so sound, controls, shortcuts, filters and saves work the same. It needs OpenGL 3.2 like the GUI. Messages go to the terminal, and the exit code is 1 if there is nothing to run or the emulation stops with an error. Note that the binary still compiles all systems; for compile-time savings, use per-crate builds above.

## Sources and Licenses

Hemulator has the MIT license. Write code from hardware documentation, your own measurements, or code under a permissive license such as MIT, BSD or Apache-2.0. Do not copy, translate or closely rewrite code, tables or game databases under the GPL, the LGPL or an unclear license, not even with credit.

List the sources and their licenses in the pull request when it adds emulation code or data. The full rules are in [AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md#sources-and-licenses).

## Testing

`cargo test` runs the unit tests and the free test programs in [`test_roms/`](https://github.com/Hexagon/hemulator/tree/main/test_roms). Add a test for what you fix or add. Every system has the tests `smoke_graphics`, `smoke_sound` and `smoke_controls`; [AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md#smoke-tests-and-the-level-of-testing) says what a new system needs. Do not put commercial games, BIOS files or other copyrighted material in the repository or in an issue.

### CPU Tests

The [SingleStepTests](https://github.com/SingleStepTests) suites have the exact result of thousands of runs of every opcode. They are too large for the repository. Download the suite, and give its directory in a variable:

```bash
# SPC700 and 80386: see the head of each file for the download commands
SPC700_SST_DIR=spc700/v1 cargo test --release -p emu_core --test spc700_single_step
SST386_DIR=80386/v1_ex_real_mode cargo test --release -p emu_core sst386 -- --ignored --nocapture

I8080_SST_DIR=8080/v1/full/core cargo test --release -p emu_core --test i8080_single_step -- --ignored --nocapture
MOS6502_SST_DIR=65x02/6502/v1 NES6502_SST_DIR=65x02/nes6502/v1 cargo test --release -p emu_core --test mos6502_single_step -- --ignored --nocapture
I8088_SST_DIR=8088/v2 cargo test --release -p emu_core --test i8088_single_step -- --ignored --nocapture
SM83_SST_DIR=sm83/v1 cargo test --release -p emu_core --test lr35902_single_step -- --ignored --nocapture
W65C816_SST_DIR=65816/v1 cargo test --release -p emu_core --test w65c816_single_step -- --ignored
Z80_SST_DIR=z80/v1 cargo test --release -p emu_core --test z80_single_step -- --ignored
ARM7_SST_DIR=ARM7TDMI/v1 cargo test --release -p emu_core --test arm7tdmi_single_step -- --ignored
HUC6280_SST_DIR=huc6280/v1 cargo test --release -p emu_core --test huc6280_single_step -- --ignored --nocapture
cargo run --release -p emu_core --example m68000_tests -- m68000/v1
```

The [reference page](../references/index.md) of each CPU says how much of its suite agrees.

## Documentation

Documentation is changed in the same pull request as the code:

| What | Where |
|------|-------|
| Controls, settings, file formats, what a system can do | [User Manual](../user/index.md), in `docs/src/user/` |
| Status of a system | `docs/src/user/systems.md`, the page of the system in `docs/src/user/systems/` and its `README.md` |
| How a system works, how it was verified, its sources | `crates/systems/<system>/README.md`, with a "References" section |
| Chips in `crates/core` | The table "Status in Hemulator" of the [reference page](../references/index.md) |
| Design that concerns several crates | `ARCHITECTURE.md` and [Architecture Overview](architecture.md) |
| Rules for contributors and agents | `AGENTS.md` |

The site is built with [ombryt](https://github.com/Hexagon/ombryt). Use the version in [`pages.yml`](https://github.com/Hexagon/hemulator/blob/main/.github/workflows/pages.yml):

```bash
ombryt -C docs serve           # Preview while you write
ombryt -C docs build --strict  # What CI runs; fails on broken links
```

## Benchmarking

The project uses [Criterion.rs](https://github.com/bheisler/criterion.rs) for performance benchmarking.

### Running Benchmarks

```bash
# Run all benchmarks in a specific crate
cd crates/core
cargo bench

# Run a specific benchmark
cargo bench cpu_6502

# Save baseline for comparison
cargo bench --bench cpu_6502 -- --save-baseline my-baseline

# Compare against baseline
cargo bench --bench cpu_6502 -- --baseline my-baseline
```

The benchmarks are `cpu_6502` in `emu_core` and `nes_hotpaths` in `emu_nes`. New ones go in `benches/` of the crate, with an entry in its `Cargo.toml`.

### Speed of a Whole System

```bash
# Run without the limit to the speed of the console
cargo run --release -- --no-gui --benchmark game.sfc
```

Measure with `--release`, and compare before and after on the same computer. `perf` or `cargo flamegraph` show where the time goes. Set `CARGO_PROFILE_RELEASE_STRIP=false` for that, since the profile removes the symbols. In code that runs for every instruction or pixel, avoid memory allocation and lookups in a `HashMap`.

## Security

### Dependency Auditing

The project uses `cargo-audit` to check for known security vulnerabilities in dependencies.

```bash
# Install cargo-audit
cargo install cargo-audit

# Run security audit (downloads the latest advisories first)
cargo audit
```

Security audits run automatically in CI on every push and pull request. If vulnerabilities are found:

1. Check the advisory details with `cargo audit`
2. Update affected dependencies if patches are available
3. If no patch exists, evaluate risk and document the decision

### Reporting Security Issues

If you discover a security vulnerability, please tell the maintainers without the details in a public issue, so that a private channel can be agreed on.

## Areas for Contribution

- [Open issues](https://github.com/Hexagon/hemulator/issues) are labeled with a priority.
- [TODO.md](https://github.com/Hexagon/hemulator/blob/main/TODO.md) lists what is missing or simplified, by system and priority, with the file it concerns.
- "What's Missing" in [Supported Systems](../user/systems.md) gives an overview. The systems marked 🚧 need the most work.
- The rows with ⚠️ and ❌ on the [reference pages](../references/index.md) are well-defined tasks for those who like CPUs, and the test suites tell when they are done.

Write in the issue that you are working on it, so that nobody does the same work twice.

## Debug Logging

The emulator supports debug logging through command-line arguments.

**For comprehensive logging documentation and implementation guidelines**, see [AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md#logging-system).

### Command-Line Logging Options

Use these flags when running the emulator to enable debug logging:

- **`--log-level <LEVEL>`**: Set global log level for all categories
- **`--log-cpu <LEVEL>`**: Log CPU execution (instruction execution, PC tracing, BRK)
- **`--log-bus <LEVEL>`**: Log bus/memory access (disk I/O, INT13 calls)
- **`--log-ppu <LEVEL>`**: Log PPU/graphics (register writes, rendering, TIA)
- **`--log-apu <LEVEL>`**: Log APU/audio operations
- **`--log-interrupts <LEVEL>`**: Log interrupts (IRQ, NMI)
- **`--log-stubs <LEVEL>`**: Log unimplemented features/opcodes
- **`--log-file <FILE>`**: Write the log to a file instead of the terminal

**Log Levels** (in increasing verbosity):
- `off` - No logging (default)
- `error` - Critical errors only
- `warn` - Warnings and errors
- `info` - Informational messages
- `debug` - Detailed debugging information
- `trace` - Very verbose tracing (performance impact)

### Usage Examples

```bash
# Enable CPU debug logging
cargo run --release -- --log-cpu debug game.nes

# Enable multiple categories
cargo run --release -- --log-cpu debug --log-interrupts info game.nes

# Set global level (applies to all categories)
cargo run --release -- --log-level trace game.nes

# Mix global and specific levels (specific overrides global)
cargo run --release -- --log-level info --log-cpu trace game.nes
```

## Command-Line Debug Dumps

For deep analysis of emulation state at specific execution points, the emulator supports generating comprehensive debug dumps in **headless mode** (no GUI, faster execution).

**For complete documentation**, see [AGENTS.md](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md#command-line-debug-dump).

### Quick Start

```bash
# Dump when PC reaches specific address
cargo run --release -- --debug-dump-pc 0x8000 game.nes

# Dump after N cycles  
cargo run --release -- --debug-dump-cycles 10000 game.nes

# Specify custom output file
cargo run --release -- --debug-dump-pc 0x8000 --debug-dump-file analysis.txt game.nes
```

### What's in a Debug Dump?

- **CPU State**: All registers, flags, program counter
- **Disassembly**: ±100 instructions around current PC
- **Memory Dump**: Complete hex dump of all memory regions with ASCII view
- **Metadata**: Cycle count, timestamp, memory region details

No window is opened, so this also works on a server. The program shows its progress and exits when the dump is written. `--breakpoint`, `--read-breakpoint`, `--write-breakpoint` and `--trace-instructions` record the instructions up to a certain point; see [Instruction Tracing](https://github.com/Hexagon/hemulator/blob/main/AGENTS.md#instruction-tracing).

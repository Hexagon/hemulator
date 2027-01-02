# Hemulator Architecture

This document describes the overall architecture of the Hemulator multi-system console emulator.

**Related Documentation**:
- **[README](README.md)**: List of systems, build instructions, repository layout
- **[User Manual](https://hemulator.56k.guru/user/)**: End-user manual with controls, features, and system-specific information
- **[Contributing](https://hemulator.56k.guru/developer/contributing/)**: Contribution workflow, pre-commit checks, coding standards
- **[Agent Guidelines](AGENTS.md)**: Implementation guidelines for automated agents and CI

**System-Specific Details**:
- **[NES](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nes/README.md)**: Nintendo Entertainment System implementation
- **[Game Boy](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gb/README.md)**: Game Boy / Game Boy Color implementation
- **[GBA](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gba/README.md)**: Game Boy Advance implementation
- **[Nintendo DS](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nds/README.md)**: Nintendo DS implementation
- **[Atari 2600](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari2600/README.md)**: Atari 2600 implementation
- **[Atari 5200](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari5200/README.md)**: Atari 5200 implementation
- **[Atari 800](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari800/README.md)**: Atari 400/800, XL and XE implementation
- **[Atari 7800](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari7800/README.md)**: Atari 7800 implementation
- **[C64](https://github.com/Hexagon/hemulator/blob/main/crates/systems/c64/README.md)**: Commodore 64 implementation
- **[CHIP-8](https://github.com/Hexagon/hemulator/blob/main/crates/systems/chip8/README.md)**: CHIP-8 / Super-CHIP / XO-CHIP implementation
- **[Starling-16](https://github.com/Hexagon/hemulator/blob/main/crates/systems/starling/README.md)**: A made-up console with real chips, and a compiler for games in Lua
- **[SMS](https://github.com/Hexagon/hemulator/blob/main/crates/systems/sms/README.md)**: Sega Master System implementation
- **[ColecoVision](https://github.com/Hexagon/hemulator/blob/main/crates/systems/colecovision/README.md)**: ColecoVision implementation
- **[SG-1000](https://github.com/Hexagon/hemulator/blob/main/crates/systems/sg1000/README.md)**: Sega SG-1000 and SC-3000 implementation
- **[MSX](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md)**: MSX and MSX2 implementation
- **[Game & Watch](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gameandwatch/README.md)**: Game & Watch (Sharp SM5xx) implementation
- **[Mega Drive](https://github.com/Hexagon/hemulator/blob/main/crates/systems/megadrive/README.md)**: Sega Mega Drive / Genesis implementation
- **[Saturn](https://github.com/Hexagon/hemulator/blob/main/crates/systems/saturn/README.md)**: Sega Saturn implementation
- **[SNES](https://github.com/Hexagon/hemulator/blob/main/crates/systems/snes/README.md)**: Super Nintendo Entertainment System implementation
- **[N64](https://github.com/Hexagon/hemulator/blob/main/crates/systems/n64/README.md)**: Nintendo 64 implementation
- **[PS1](https://github.com/Hexagon/hemulator/blob/main/crates/systems/ps1/README.md)**: Sony PlayStation 1 implementation
- **[PC Engine](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pcengine/README.md)**: PC Engine / TurboGrafx-16 and SuperGrafx implementation
- **[PC](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc/README.md)**: PC implementation, from the XT to the Pentium III
- **[PC (64-bit)](https://github.com/Hexagon/hemulator/blob/main/crates/systems/pc64/README.md)**: A virtual machine for the systems of today


## Overview

Hemulator is built on a modular architecture that separates reusable emulation components from system-specific implementations. This design enables:

- **Code Reuse**: Common CPU implementations, audio components, and graphics utilities shared across systems
- **Consistency**: Unified interfaces and patterns across all emulated systems
- **Testability**: Independent testing of core components and system implementations
- **Extensibility**: Easy addition of new systems by composing existing components

## High-Level Architecture

```
┌────────────────────────────────────────────────────────────────┐
│                 Frontend (crates/frontend/gui)                 │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  • Window (SDL2) and interface (egui)                    │  │
│  │  • Audio playback (rodio)                                │  │
│  │  • Input (keyboard, mouse, gamepads)                     │  │
│  │  • Screen (scaling and filters on the GPU)               │  │
│  └──────────────────────────────────────────────────────────┘  │
└────────────────────┬───────────────────────────────────────────┘
                     │ Machine trait
┌────────────────────┴───────────────────────────────────────────┐
│           Without a window (crates/frontend/common)            │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  • Opening games, media, projects and packages           │  │
│  │  • Save states, battery saves, settings (config.json)    │  │
│  │  • A thread for each machine                             │  │
│  └──────────────────────────────────────────────────────────┘  │
└────────────────────┬───────────────────────────────────────────┘
                     │ System trait
┌────────────────────┴───────────────────────────────────────────┐
│                      System Implementations                    │
│  ┌──────────┬──────────┬──────────┬──────────┬──────────┬─────┤
│  │   NES    │  GB/GBC  │ Atari    │  SNES    │   N64    │ PC  │
│  │          │          │  2600    │          │          │     │
│  └──────────┴──────────┴──────────┴──────────┴──────────┴─────┤
└────────────────────┬───────────────────────────────────────────┘
                     │ Uses
┌────────────────────┴───────────────────────────────────────────┐
│                      Core Components                           │
│  ┌──────────────────────────────────────────────────────────┐  │
│  │  • CPU Implementations (6502, Z80, 68000, ARM7TDMI,      │  │
│  │    VR4300, 8086 and more)                                │  │
│  │  • Audio Components (APU channels, envelopes, mixers)    │  │
│  │  • Graphics Utilities (ZBuffer, ColorOps, palettes)      │  │
│  │  • Common Traits (System, Renderer, AudioChip, Debugger) │  │
│  │  • Data Structures (Frame, AudioSample)                  │  │
│  └──────────────────────────────────────────────────────────┘  │
└────────────────────────────────────────────────────────────────┘
```

## Core Module (`crates/core/`)

The core module provides reusable components that multiple systems can share.

### CPU Implementations

Hemulator implements several CPU architectures as generic components:

| Module | CPU | Used by | Reference |
|--------|-----|---------|-----------|
| `cpu_6502` | 6502, with the variants 2A03, 6507, 6510 and 6502C | NES, Atari 2600, 5200, 7800, 400/800, C64 and its 1541 | [6502](https://hemulator.56k.guru/references/6502/) |
| `cpu_65c816` | WDC 65C816 | SNES | [65C816](https://hemulator.56k.guru/references/65c816/) |
| `cpu_huc6280` | Hudson HuC6280, with its timer and interrupt controller | PC Engine | [HuC6280](https://hemulator.56k.guru/references/huc6280/) |
| `cpu_spc700` | Sony SPC700 | SNES sound | [SPC700](https://hemulator.56k.guru/references/spc700/) |
| `cpu_lr35902` | Sharp LR35902 (SM83) | Game Boy, Game Boy Color | [LR35902](https://hemulator.56k.guru/references/lr35902/) |
| `cpu_z80` | Zilog Z80 | SG-1000, SC-3000, MSX, Master System, Game Gear, ColecoVision, Mega Drive | [Z80](https://hemulator.56k.guru/references/z80/) |
| `cpu_68000` | Motorola 68000 | Mega Drive, Saturn sound, Starling-16 | [68000](https://hemulator.56k.guru/references/68000/) |
| `cpu_sh2` | Hitachi SH-2 (SH7604) | Saturn | [SH-2](https://hemulator.56k.guru/references/sh2/) |
| `cpu_arm7tdmi` | ARM7TDMI, and ARM946E-S (ARMv5TE) | Game Boy Advance, Nintendo DS, ARM boards of the Atari 2600 | [ARM7TDMI](https://hemulator.56k.guru/references/arm7tdmi/) |
| `cpu_mips_r3000a` | MIPS R3000A | PlayStation | [R3000A](https://hemulator.56k.guru/references/r3000a/) |
| `cpu_vr4300` | NEC VR4300 / MIPS R4300i with TLB, caches and FPU; block engine and recompiler | Nintendo 64 | [VR4300](https://hemulator.56k.guru/references/mips-r4300i/) |
| `cpu_8086` | Intel 8086 to Pentium III and AMD K6-2, with protected mode, paging and `x87`; interpreter and recompiler | PC | [8086](https://hemulator.56k.guru/references/8086/) |
| `cpu_8080` | Intel 8080 | No system yet | [8080](https://hemulator.56k.guru/references/8080/) |

The PC can also run its programs on the processor of the host, in a virtual machine (`crates/systems/pc/src/vm/`, 64-bit Windows and Linux on x86-64). `processor_mode.rs` chooses between the two.

`crates/hypervisor` (`emu_hypervisor`) is something else: whole virtual machines for the PC of today (#1277), where nothing is emulated but the devices. It knows nothing about PCs. `crates/systems/pc64` (`emu_pc64`) makes a computer of it, see below.

- `Machine` has the memory and takes interrupts as messages (MSI). The local APICs belong to the hypervisor, so the processors start and interrupt each other without a stop
- Each `Processor` runs in a thread of its own, calls `Devices` for ports and the memory of devices, and is stopped with a `Stopper`

`emu_pc64` is that computer, for 64-bit systems that start with UEFI (#1280). It differs from all other systems, because the guest runs by itself, in real time, between the frames:

- `Computer` has a thread for each processor and one that keeps the clocks going. Everything else asks it from outside: the picture, the keyboard, the discs and reset. It stands still when nobody has called `keep_running` for half a second, as when the frontend is paused. Each start makes a new `Machine`
- `Board` has the chips, behind one lock. Almost all work is done without it: the processors, their timers and the memory belong to the hypervisor. The firmware and the system find the devices through PCI Express and ACPI (`tables.rs`), so the machine imitates no certain PC, but for two numbers of Intel's Q35 that the firmware looks for
- The firmware is OVMF, built in (`assets/README.md`). The picture is one that the firmware puts in the memory (`etc/ramfb`)
- `Pc64System` puts it among Hemulator's systems: a frame is only what is on the screen now, and the settings of the firmware are a file beside the disk
- `tests/uefi.rs` starts a program from a disk, and with `HEMU_TEST_ISO` a system from a disc
- CPUID is that of the host, as one package with a core for each processor (`cpuid.rs`)
- It has a module for each host: KVM on Linux (`kvm.rs`) and the Windows Hypervisor Platform (`whp.rs`). There a second library of Windows executes the instructions that reach the memory of a device. Windows lets a program have one machine at a time
- The tests are small programs, the same for both hosts, and left out where there are no virtual machines. GitHub's computers have them
- `tests/linux.rs` starts a Linux kernel with two processors, as far as a first program that runs on each of them. It has the least of a PC that Linux wants: a serial port, the I/O APIC (`emu_core::io_apic`), timers and ACPI tables. The kernel is given with `HEMU_TEST_KERNEL`, and CI uses that of its Linux computer

The reference pages say how complete each core is and how it was checked.

Each CPU implementation follows the same pattern:
1. A trait for its memory (such as `Memory6502` or `MemoryZ80`), which the system implements on its bus
2. A struct with the registers that is generic over the trait
3. A function `step` that runs one instruction and returns its cycles. Several cores also report every bus cycle, so that the other chips keep up within an instruction
4. Unit tests, and for most of them a comparison with the SingleStepTests suite

For implementation details, see `crates/core/src/cpu_*.rs`

### Audio Components (`crates/core/src/apu/`)

Reusable audio building blocks:

- **Waveform Generators**:
  - `PulseChannel`: Square wave with duty cycle control
  - `TriangleChannel`: Triangle wave (NES-style)
  - `WaveChannel`: Programmable waveform playback
  - `NoiseChannel`: Pseudo-random noise (LFSR-based)

- **Modulation Components**:
  - `Envelope`: Volume envelope with decay
  - `LengthCounter`: Automatic note duration
  - `SweepUnit`: Frequency sweep/modulation
  - `FrameCounter`: Timing controller

- **Audio Chip Implementations**:
  - `Sn76489Psg`, `Ay38910`, `Scc`, `Msm5205`, `Ym2413`, `Ym2612`, `Ymf262` (OPL3), `Sid`, `Pokey`, `TiaAudio`, `Huc6280Psg`, `Scsp` (Saturn), `Spc700` with `Dsp` (SNES), `Speaker` (PC). See the [reference pages](https://hemulator.56k.guru/references/)

- **AudioChip Trait**: Common interface for sound chips. Those that need finer control of the time have functions of their own

Beside them in `crates/core/src/` are the sound cards of the PC (`sound_blaster`, `ultrasound`, `es1371` with the codec `ac97`), the MIDI interface `mpu401`, and `midi`, a synthesizer that plays SoundFont instruments.

### Graphics Components

- **`graphics`** (`crates/core/src/graphics/`):
  - `ZBuffer`: 16-bit depth buffer for 3D rendering
  - `ColorOps`: Color manipulation utilities (ARGB8888)
  
- **`ppu`** (`crates/core/src/ppu/`):
  - `IndexedPalette`: Generic palette trait
  - `TileDecoder`: Tile format decoders (NES 2bpp, Game Boy 2bpp)
  - `RamPalette`: Simple palette storage

- **`renderer`** (`crates/core/src/renderer.rs`):
  - `Renderer` trait: Optional interface for a video chip, see [Renderer Architecture](#renderer-architecture)

- **Video chips**: `tms9918a`, `v9938`, `huc6270` with `huc6260` and `huc6202`, `atari8` (ANTIC and GTIA), and for the PC `mda`, `cga`, `vga` and `voodoo`

### Debugger Architecture (`crates/core/src/debug.rs`)

The debugger subsystem provides a unified interface for system introspection, debugging, and analysis across all emulated systems.

#### Core Components

**Debug Trait (`Debugger`)**:
- `disassemble_instruction(address)`: Disassemble a single instruction at a given address
- `disassemble_range(address, count)`: Disassemble multiple instructions (with automatic mode tracking for 65C816)
- `read_memory(address, length)`: Read memory with bounds checking
- `get_memory_regions()`: Return list of memory regions with metadata
- `get_cpu_state()`: Snapshot of all CPU registers and flags
- `get_execution_history()`: Access instruction trace buffer (if enabled)
- `has_execution_history()`: Check if tracing is active
- `processors()` and `processor()`: The processors to choose from, on systems where the debugger shows more than one
- `device_debug_summary()`: State of the devices for a debug dump (optional)

**Breakpoints**: `breakpoints.rs` stops at an address that is executed, read or written. `data_watch.rs` watches the reads and writes, at no cost when there is no such breakpoint

**Data Structures**:
- `MemoryRegion`: Memory region metadata (name, address range, description, permissions)
- `DisassembledInstruction`: Disassembled instruction with address, bytes, mnemonic, optional comment
- `CpuRegister`: Register value with name, value, width (8/16/32 bits)
- `CpuFlags`: Collection of CPU status flags
- `CpuState`: Complete CPU state snapshot (registers + flags + PC)
- `ExecutionTrace`: Instruction + post-execution CPU state

**Instruction Tracer (`crates/core/src/instruction_tracer.rs`)**:
- Circular buffer for execution history (default: 10,000 instructions)
- Configurable at runtime (enable/disable, buffer size)
- Dump to file with formatted output
- Zero overhead when disabled
- Integrated with breakpoint system

#### Implementation Pattern

Each system implements the `Debugger` trait to expose its internals:

```rust
impl Debugger for MySystem {
    fn disassemble_instruction(&self, address: u32) -> Option<DisassembledInstruction> {
        let memory = self.read_memory(address, MAX_INSTR_SIZE)?;
        disasm_mycpu::disassemble(&memory, address)
    }

    fn read_memory(&self, address: u32, length: usize) -> Option<Vec<u8>> {
        // Bounds check address space
        // Read from system bus
    }

    fn get_memory_regions(&self) -> Vec<MemoryRegion> {
        vec![
            MemoryRegion::new("RAM", 0x0000, 0x1FFF, "System RAM", true, true),
            MemoryRegion::new("ROM", 0x8000, 0xFFFF, "Program ROM", true, false),
        ]
    }

    fn get_cpu_state(&self) -> CpuState {
        let mut state = CpuState::new(self.cpu.pc as u32);
        state.add_register(CpuRegister::new_16bit("PC", self.cpu.pc));
        state.add_register(CpuRegister::new_8bit("A", self.cpu.a));
        state.add_flag("Z", (self.cpu.status & 0x02) != 0);
        state
    }

    // Automatically implement execution history methods
    emu_core::impl_debugger_execution_history!();
}
```

**Helper Macros**:
- `impl_debugger_execution_history!()`: Auto-implement execution history methods by delegating to `instruction_tracer` field
- `impl_instruction_tracer_methods!()`: Add convenience methods for tracer control (`set_instruction_tracing`, `get_instruction_tracer`)

#### System-Specific Implementations

| System | Status | Special Features |
|--------|--------|------------------|
| **NES** | ✅ Complete | Full memory map, comprehensive tests |
| **Game Boy** | ✅ Complete | All memory without side effects, IME/HALT flags, bank registers |
| **GBA** | ✅ Complete | ARM and Thumb disassembly, full memory map |
| **Nintendo DS** | ✅ Complete | Both processors, each with its own breakpoints and trace |
| **SNES** | ✅ Complete | M/X flag tracking for accurate disassembly, 24-bit addressing |
| **Atari 2600** | ✅ Complete | TIA registers, 13-bit address space |
| **Atari 5200, Atari 800** | ✅ Complete | Registers, all memory without side effects |
| **Atari 7800** | ✅ Complete | 6502 state, memory map |
| **C64** | ✅ Complete | Memory regions of the PLA, chip registers without side effects |
| **Mega Drive** | ✅ Complete | 68000 with prefetch, memory of the Z80 and the VDP |
| **Saturn** | ✅ Complete | Master SH-2 with its peripherals, memory of all chips |
| **PC Engine** | ✅ Complete | HuC6280 state, memory map |
| **PS1** | ✅ Complete | R3000A state, memory map |
| **CHIP-8** | ✅ Complete | Variable memory size, all variants |
| **Starling-16** | ✅ Complete | 68000, RAM and ROM; mistakes in a game appear on the screen |
| **SMS** | ✅ Complete | Z80 shadow registers, interrupt modes |
| **ColecoVision** | ✅ Complete | BIOS region, Z80 full state |
| **SG-1000** | ✅ Complete | Z80 full state |
| **MSX** | ✅ Complete | Z80 full state, regions of the selected slots |
| **Game & Watch** | ✅ Complete | Chip and LCD state. No instruction trace |
| **N64** | ✅ Complete | 32 GPRs, CP0 registers, MIPS disassembly |
| **PC** | ✅ Complete | BDA/EBDA regions, segment addressing, mode-specific regions |

#### GUI Integration

The debugger is exposed through the Inspector dock in the GUI:

- **Debug Tab** (`src/egui_ui/inspector_tabs.rs`):
  - **CPU State Panel**: Live register and flag values
  - **Memory Viewer**: Hex dump with ASCII view, multiple memory regions
  - **Disassembly Panel**: 
    - ±100 instructions around current PC
    - Current instruction highlighted
    - Address, bytes, mnemonic display
    - Auto-scrolls with PC

- **System-Specific Tabs**: Each system can add custom debug views
  - For example Tiles, Palettes, Nametables and Sprite 0 for the NES, and BDA/EBDA for the PC
  - `get_tabs_for_system` has the full list

#### Command-Line Debug Tools

**Debug Dump** (`--debug-dump-pc`, `--debug-dump-cycles`):
- Headless mode (no GUI, faster execution)
- Generate comprehensive debug dumps:
  - Timestamp and cycle count
  - CPU state (all registers and flags)
  - Disassembly (±100 instructions around PC)
  - Full memory hex dumps for all regions
  - Screenshot of last frame
- Useful for CI/automated testing
- Example: `hemu --debug-dump-pc 0x8000 --debug-dump-file dump.txt game.nes`

**Instruction Tracing** (`--trace-instructions`, `--breakpoint`):
- Record all executed instructions to circular buffer
- Includes full CPU state after each instruction
- Breakpoints trigger automatic trace dump
- Example: `hemu --trace-instructions --breakpoint 0x8100 --trace-dump-file trace.txt game.nes`
- Essential for debugging execution flow issues

#### Testing Strategy

All debugger implementations include comprehensive tests:

1. **Memory Regions Test**: Verify all regions are exposed with correct addresses and permissions
2. **CPU State Test**: Check all registers and flags are present in correct order
3. **Memory Read Test**: Validate address bounds checking and read functionality
4. **Disassembly Test**: Verify instruction disassembly (when ROM can be mounted)

Example test pattern:
```rust
#[test]
fn test_memory_regions() {
    let system = MySystem::new();
    let regions = system.get_memory_regions();
    
    assert!(regions.len() >= 2);
    assert!(regions.iter().any(|r| r.name == "RAM"));
    // Verify each region's properties
}
```

#### Design Principles

1. **Consistency**: Same interface across all systems
2. **Performance**: Zero overhead when debugging is disabled
3. **Completeness**: Expose all system state for inspection
4. **Testability**: All implementations have comprehensive tests
5. **Documentation**: Clear docs for each system's memory map and registers

#### Future Enhancements

- **Data breakpoints on the N64**: the other systems stop when an address is read or written, see `data_watch.rs`
- **Conditional Breakpoints**: Break on register values
- **Trace Analysis**: Statistical analysis of execution traces
- **Symbol Support**: Load symbol files for human-readable debugging
- **Remote Debugging**: GDB protocol support

For implementation examples, see:
- **NES**: `crates/systems/nes/src/debugger.rs` (reference implementation)
- **SNES**: `crates/systems/snes/src/debugger.rs` (advanced M/X flag tracking)
- **N64**: `crates/systems/n64/src/debugger.rs` (32 registers, MIPS example)

### Common Traits

- **`System` trait**: High-level emulator interface
  - `step_frame()`: Execute one frame of emulation
  - `reset()`: Reset system to initial state
  - Mount/unmount media (cartridges, disks)
  - `modified_media()` / `modified_ranges()` / `mark_media_saved()`: what the guest has changed on a medium. The frontend asks every 2 seconds and writes the file, so a system only tracks changes (`emu_core::media`)
  - `save_ram_mount()`: the mount point for the RAM that a battery keeps, if the inserted cartridge can save. The frontend gives it `saves/<rom hash>/saveram.srm`
  - Save state serialization

- **`Renderer` trait**: Graphics rendering interface
  - `get_frame()`: Get current framebuffer
  - `clear()`, `reset()`, `resize()`: Renderer operations
  - Optional: the frontend only uses the frame that `step_frame()` returns

## Internet Provider (`crates/dialup/`)

`emu_dialup::Provider` is a `PhoneLine` for `emu_core::modem::Modem`: it answers the call, speaks PPP and passes the traffic of the emulated computer on through the router of `emu_nat`. It is a crate of its own because it needs TCP and TLS libraries that no other system should have to build. Any system with a serial port can use it.

## Router with Address Translation (`crates/nat/`)

`emu_nat::Nat` takes and gives IP packets of an emulated machine. Its TCP connections end here (`smoltcp`) and go on through ordinary sockets, as do UDP and ping, so no special rights are needed on the host. It knows nothing of PPP, Ethernet or web pages. The `Rules` trait decides which connections pass, and can answer one itself or send it elsewhere: the provider of the modem uses that for its web proxy, safe mode and name server. `Params` holds what differs between a slow line and a fast card.

`emu_nat::Router` is the same router for a network card: an `emu_core::net::NetworkLink` that takes Ethernet frames, answers ARP, gives the guest its address with DHCP, and uses the `Open` rules. Those let every port through unchanged, send questions about names on to the name server of the host, and only look at the address: the local network is reached if `SharedAccess` says so, which can change while the machine runs.

## Network Chips and Links (`crates/core/`)

A network chip never knows its bus, its system or what its cable leads to:

| Layer | Where | |
| --- | --- | --- |
| System | the system crate | maps the card to ports or memory and to an interrupt line, and lets time pass |
| Card | `emu_core::ne2000`, `emu_core::rtl8029`, `emu_core::rtl8139`, `emu_core::i82574` | a chip with what its bus needs: packet memory, address ROM, data and reset ports, and for PCI a function with its configuration space |
| Chip | `emu_core::dp8390` | registers and the receive ring. It reaches packet memory through the `PacketMemory` trait and returns the frames it sends |
| Link | `emu_core::net::NetworkLink` | whole Ethernet frames in both directions: `emu_nat::Router`, `MemoryLink` (a cable in memory, for tests and between two machines), `Unplugged`, and `emu_bridge` |

A link never makes the machine wait: one that needs the host for longer does that on its own thread, and a full queue loses frames. The card for PCI reuses the chip and the card for ISA, and adds its PCI function: the system maps its ports where the base address register says, and sends its interrupt where the chipset routes the line of its slot. 
`emu_bridge::open` gives the link to a network of the host, where the machine is a computer of its own. It is a crate of its own with a module for each host, and only Linux has one: a TAP device that the user has made and put in a bridge. A setting that cannot work on this computer stays as it is and gives `OptionError::NotWorking`: the cable is unplugged, never plugged into something else.

## PCI Devices (`crates/core/`)

A device on a PCI bus never knows its system either:

| Layer | Where | |
| --- | --- | --- |
| Bus | `emu_core::pci` | the configuration spaces, and the buses behind bridges. For PCI Express they are larger, and also in the memory |
| Messages | `emu_core::msix` | interrupts that a device writes to the interrupt controller, instead of holding up a pin |
| Device | `emu_core::pci_device::PciDevice` | answers at the ports and the memory of its base address registers, tells which interrupt pins it holds up, and moves data to and from the memory of the machine |
| System | the system crate | finds the device for an address (`Windows`), routes the pins to its interrupt controller, and implements `DeviceMemory` |

A device gets the memory for the time of a call, and only while software has made it a bus master. It keeps no reference to the machine and calls nothing back, so the processor may run on another thread or on the processor of the host. The system marks memory that a device writes as changed (`CodeWatch`), so that decoded and recompiled code of it is dropped. The IDE controller (`ata::bus_master::IdeController`), the network cards RTL8029AS and RTL8139, the sound card `es1371::Es1371`, the USB controller (`usb::uhci`, which the PC puts on the bus in `usb.rs`) and the disk controller `nvme::Nvme` use this interface, and so does what a machine puts around the USB controller `usb::xhci`. These two are in `emu_pc64`, and Linux also tries them in `crates/hypervisor/tests/linux.rs`. That machine has four more parts of its own: the network card (`i82574`), the DVD drive on USB (`usb::cdrom`, with the commands of `ata::atapi`), the flash memory for the settings of its firmware (`flash_28f`), and the device that tells the firmware about the machine (`fw_cfg`). A message signaled interrupt is a write to memory, so it needs nothing else from it.

## System Implementations (`crates/systems/`)

Each system crate combines core components with system-specific logic.

### Current Systems

For the current system status and coverage, see **[Supported Systems](https://hemulator.56k.guru/user/systems/)**.

For detailed implementation information, see each system's README.md file.

### System Architecture Pattern

Each system follows a consistent architecture:

```
SystemStruct
  ├── CPU (from emu_core)
  │   └── SystemBus (implements Memory trait)
  │       ├── RAM/ROM
  │       ├── Video Hardware (PPU, TIA, RDP, VideoAdapter)
  │       ├── Audio Hardware (APU, TIA audio)
  │       ├── Input/Output
  │       └── System-specific components
  └── Implements System trait
```

Example (NES):
```
NesSystem
  └── NesCpu (wraps Cpu6502<NesMemory>)
      └── NesMemory (implements Memory6502)
          ├── 2KB RAM
          ├── NES PPU (2C02)
          ├── NES APU (RP2A03)
          ├── Controllers
          └── Mapper (cartridge banking)
```

## Frontend (`crates/frontend/common` and `crates/frontend/gui`)

`emu_frontend` in `crates/frontend/common` is the part without a window: the trait `Machine` for all systems, opening games, media, projects, packages, save states and settings. It has no GUI library, so another program can use it. The test `tests/without_a_window.rs` is a small example.

Each machine is a `Session` (the system with its media, saves and project) in a `Runner`, which is a thread of its own. The window borrows the session with `Runner::lock` and gets pictures and messages with `Runner::news`, so several machines can run at once.

The GUI frontend provides a unified interface to all systems.

### Key Components

- **Window Management**: SDL2 for cross-platform windowing and OpenGL context
- **Audio Playback**: rodio for cross-platform audio
- **Input**: Keyboard (with configurable mappings), mouse and gamepads
- **Settings**: Persistent configuration (config.json)
- **Save States**: Per-ROM state management
- **Screen**: Scaling and display filters on the GPU

### Screen

```
System → Frame → Screen → texture → persistence → filter → window
```

`crates/frontend/gui/src/screen/` draws the picture with OpenGL 3.2, in an egui paint callback:

- **`Screen`** takes every emulated frame and is what the UI holds. Only the latest frame is uploaded, or all of them if the filter has afterglow
- **Persistence** mixes a frame with the ones before at the resolution of the system
- **The filter** is a fragment shader that runs at the resolution of the window. `shaders/common.glsl` has the parts: `picture` (scaling), `crt` (electron beam), `phosphor`, `slotMask`, `gap` (LCD), `vignette`. `tv.glsl` (color signal of a TV) and `four_shades.glsl` (Game Boy) are shared by some filters

`System::pixel_aspect` gives the width of a pixel relative to its height, since few old screens had square pixels. It gets the frame, as many systems change resolution. `emu_core::pixel_aspect` calculates it from the pixel clock (TV) or the resolution (4:3 monitor).

A filter is one GLSL function, `vec3 effect(vec2 p)`, and an entry in `DisplayFilter` (`display_filter.rs`). The menu, the shortcut and the settings follow from that. If a filter does not compile on a GPU, the picture is shown without it.

The systems themselves draw on the CPU. Their video chips depend on timing within a frame, which the CPU emulates exactly, and the picture is small. `--no-gui` uses the same window and main loop, with the menus and panels left out.

## Renderer Architecture

Every system draws on the CPU, with one exception, and returns a `Frame` from `step_frame()`. The frontend needs nothing more, so how a system is divided inside is its own choice. Scaling and filters come after that, on the GPU, and are the same for all systems.

- **With the `Renderer` trait**: NES and SNES (`ppu_renderer.rs`), Master System (`vdp.rs`), Saturn and PlayStation. It gives the frame, and clears, resets and resizes it
- **Chips in `emu_core`**: the adapters of the PC (`mda`, `cga`, `vga` with the SVGA chip `gd5446`, the Voodoo3 `avenger` and the GeForce 3 `nv20`, and the 3D cards in `voodoo`), the TMS9918A, the V9938, ANTIC with GTIA, and the HuC6270 draw as the beam moves
- **N64**: the RDP (`crates/systems/n64/src/rdp/`) is a pixel-accurate software rasterizer that draws into emulated RDRAM, and the VI scans the picture out
- **The exception**: the Voodoo cards and the GeForce 3 can draw with the graphics card of the computer, see below
- **Other systems** have their video chip in their own crate

### Drawing with the Graphics Card of the Computer

`crates/gpu` (`emu_gpu`) opens the card with wgpu, without a window, and shares it between machines. An emulated card brings its own compute programs. Today that is the Voodoo family, described here, and the GeForce 3 (`vga/nv20/kelvin/gpu.rs` and `gpu.wgsl`), both in `emu_core` with the feature `gpu`:

- `voodoo/gpu.wgsl` is the pixel pipeline of `render.rs` and `texture.rs`, in whole numbers. It gives the same picture bit for bit, so a change in one belongs in the other. Random settings are compared in the tests
- `voodoo/gpu.rs` sends batches of jobs. The picture is divided into squares of 16 pixels with a list of triangles each, which keeps the order of overlapping triangles
- The frame buffer memory of the emulated card stays in `Shared`. What the program changes goes to the graphics card before the next batch, and what the graphics card draws is read back when the program or the monitor needs it
- Without a graphics card, or if it stops or does not answer for 10 seconds, threads draw as before. Only the picture that it works on is missing then. Save states are the same in both cases
- A picture from the card has a fixed cost, so `emu_gpu::Choice` times the processor and the card and takes the faster one. It tries the other again when the scene changes, and seldom otherwise. `voodoo/pool.rs` notes what the processor draws, so that only that goes to the card at a change
- The picture is on its way back from the swap of the buffers on, before it is shown
- The user's setting, on from the start, calls `emu_gpu::allow`. Until then nothing is opened, so tests and programs without a window use the processor

## Data Flow

### Frame Execution

```
1. Frontend calls system.step_frame()
2. System executes CPU instructions until frame complete
3. CPU reads/writes trigger:
   - Memory bus operations
   - Video hardware updates (PPU, TIA, RDP)
   - Audio hardware updates (APU)
   - Input polling
4. System generates Frame (video) and AudioSamples (audio)
5. Frontend scales and filters the frame on the GPU and plays audio
```

### Save States

```
1. User presses Ctrl+1-5 (save) or Ctrl+Shift+1-5 (load)
2. Frontend calculates ROM hash
3. System serializes/deserializes state
4. State saved to saves/<rom_hash>/state<slot>.json (PC: saves/pc-<hash of the project path>/)
5. 5 slots available per game
```

A state must hold the whole machine except ROMs, so that the game goes on
exactly as if nothing had happened:

- Components derive `Serialize`/`Deserialize`; `emu_core::serde_state` has
  adapters for large arrays and memories. ROMs, callbacks and user settings are
  `#[serde(skip)]` and moved over from the running machine when loading.
- `load_state` decodes and checks everything before it changes the machine.
- The filters behind a sound chip belong to the state, and so do the samples that
  the frontend has not taken yet. Without them loading a state gives a click.
- States have a version number; raise it when the format changes.
- Test with `emu_core::state_check::check_save_state`, which compares picture,
  sound and state of a machine with those of another one that loaded its state.
  NES, SNES and GBA have an ignored test, `states_of_roms`, that does this for
  any list of ROMs.
- Floating point numbers that can be infinite or NaN are saved as their bits
  (`serde_state::f32_bits` and its relatives), since JSON has no such numbers.
- A cache that decides timing belongs to the state too. The fast x86 path
  counts cycles per decoded block, so the state lists the blocks and they are
  decoded again when it is loaded.

The PC (`crates/systems/pc/src/state.rs`) differs, because its disks change
and are not in the state:

- The state names the settings that make the machine and a hash of the BIOS,
  and is refused on another machine.
- It holds a `DiskPrint` of each hard disk in memory: its size and a hash of
  every 64 KB. The guest has an older view of the file system and would write
  it over newer files, so loading takes the hard disks back to the state.
  `emu_core::disk_storage::PieceKeeper` keeps each 64 KB piece that a state
  names before it is written over; the frontend names the states
  (`keep_disk_pieces`), stores the pieces in `saves/pc-<hash>/disk/`
  (`new_disk_pieces`) and gives back the missing ones before a load
  (`missing_disk_pieces`, `give_disk_piece`). A piece is checked against its
  hash, and a state is refused unless all of them are there. A shared folder
  is never taken back. Floppy disks and CDs that differ stay in their drives
  and are reported as changed media.
- Host connections are not saved: the modem loses its call, the network card
  gets a new router.
- The frontend keeps the states by project path, not by a ROM hash.
- The ignored tests `states_of_a_disk` and `a_disk_goes_back_to_each_state`
  run any disk image with given settings and compare at several moments
  (`PC_STATE_DISK`, `PC_STATE_SETTINGS`, `PC_STATE_KEYS`).

## Memory Management

Each system implements its own memory bus with the appropriate Memory trait:

- **NES**: `Memory6502` trait
  - CPU RAM, PPU registers, APU registers, controllers, mapper
  
- **Game Boy**: `MemoryLr35902` trait
  - WRAM, HRAM, I/O registers, PPU, cartridge ROM/RAM
  
- **Atari 2600**: `Memory6502` trait
  - 128 bytes RIOT RAM, TIA registers, cartridge; the RIOT is `emu_core::mos_6532`
  
- **N64**: `Vr4300Bus` trait
  - 8MB RDRAM, PIF, SP memory, RDP registers, cartridge ROM

## Testing Strategy

- **Unit Tests**: Core components (CPUs, audio, graphics utilities)
- **Integration Tests**: System-level functionality
- **Smoke Tests**: Basic ROM loading and execution for each system
- **Test ROMs**: Custom-built minimal ROMs for automated testing

Test ROMs are located in `test_roms/<system>/` and built from assembly source.

## Build System

- **Workspace**: Cargo workspace with multiple crates
- **Binary**: GUI crate builds as `hemu` (not `emu_gui`)
- **Checks**: `.github/scripts/check.py` runs rustfmt, Clippy and the tests for what a change can affect. CI runs the rest, see [Contributing](https://hemulator.56k.guru/developer/contributing/)

## GUI Frontend

The GUI frontend (`crates/frontend/gui/`) provides a modern cross-platform interface using SDL2 with egui for the UI:

### Architecture

```
┌──────────────────────────────────────────────────────────────┐
│ Menu bar: File | Emulation | View | Help, search             │
├───┬──────────────┬───────────────────────────────────────────┤
│ I │ Side panel   │ Tabs: machines, settings, about           │
│ c │ one of:      │ (a tab without a machine is the library)  │
│ o │  Machine     │                                           │
│ n │  Save states │                                           │
│ s │  Debugger    ├───────────────────────────────────────────┤
│   │  Input       │ Inspector, here or to the right           │
├───┴──────────────┴───────────────────────────────────────────┤
│ Status bar: messages, emulation methods, FPS                 │
└──────────────────────────────────────────────────────────────┘
```

### Components

Paths are in `crates/frontend/gui`, or in `crates/frontend` if they begin with `common/`.

- **Commands** (`src/commands.rs`, `src/shortcuts.rs`): `Command` is all that the user can ask for. Menus, command palette, library and keyboard give commands, and the main loop carries them out. `SHORTCUTS` is the only list of keys

- **Machines** (`src/machines.rs`, `common/src/session.rs`, `common/src/runner.rs`): the machines in the tabs. One of them is active: it gets the input and is heard

- **Layout** (`src/egui_ui/layout.rs`, `src/egui_ui/dock_layout.rs`, `src/egui_ui/tabs.rs`): the window and its tabs, with egui_dock. `theme.rs` has the colors and icons
  - `Tab::Machine`: a machine, or the library if there is none in it yet (`library_tab.rs`, `start_page.rs`)
  - `Tab::Settings` (`settings_tab.rs`) and `Tab::About`

- **Menu Bar** (`src/egui_ui/menu_bar.rs`) and **Command Palette** (`src/egui_ui/command_palette.rs`): names, descriptions and conditions come from `COMMANDS`

- **Side Panel** (`src/egui_ui/side_bar.rs`): the icons at the left edge, and the panel that they choose (`SidePanel`)
  - Machine (`property_pane.rs`): mount points, hardware settings, controller settings and metrics
  - Save states, and the debugger with its controls
  - Input configuration (`input_panel.rs`)

- **Inspector** (`src/egui_ui/inspector_tabs.rs`): debugging panel, hidden by default
  - Always there: Log, Debug (processor, memory, disassembly), Memory, and Cartridge or Mounts
  - The other tabs follow the system: see `get_tabs_for_system`

- **Status Bar** (`src/egui_ui/status_bar.rs`): messages, how the system is emulated (details in the tooltip), and FPS

- **Dialogs** (`src/egui_ui/*_dialog.rs`): new machine, new PC, packages and choosing a file in an archive

- **Projects** (`common/src/project.rs`, `common/src/hemu_project.rs`): `hemu_project` is the format of a `.hemu` file, `project` turns it into a running system (`open`) and back (`capture`). The menu, recent files and the command line all use `open`. A system with hardware settings adds them to `machine()` and `apply_machine()`
- **Packages** (`common/src/package.rs`, `src/egui_ui/package_dialog.rs`): a project and its files in one `.hemupack` file. `contents` lists the files, `prepare` and `write` make a package, and `unpack` checks one and makes a folder of it. The main loop stops while a thread does the work (`FileJob`). `MountPointInfo::kind` says what is packed. The [format](docs/src/developer/package-format.md) has a page of its own

- **Files** (`common/src/storage.rs`): atomic writes, writes of changed parts, and setting a damaged file aside

- **Window Backend** (`src/window_backend/`): SDL2 + egui abstraction
  - Event handling (keyboard, mouse, gamepad)
  - Frame presentation with egui overlay
  - Window management

### Design Decisions

- **egui framework**: Modern immediate-mode GUI for responsive, developer-friendly UI
- **Docking system**: egui_dock enables flexible, customizable layout
- **System-aware Inspector**: Tabs dynamically adapt to loaded system's debugging needs
- **Live logging**: Message capture buffer (1000 messages) for real-time log display
- **Cross-platform**: Works identically on Windows, macOS, and Linux
- **No native dependencies**: Pure Rust + SDL2, no GTK/Win32/Cocoa required

For user-facing controls and features, see the [User Manual](https://hemulator.56k.guru/user/).

## Design Principles

1. **Modularity**: Reusable components over monolithic implementations
2. **Accuracy**: Cycle-accurate where feasible, frame-based where practical
3. **Testability**: Comprehensive test coverage for all components
4. **Documentation**: Clear documentation for architecture and implementation
5. **Code Reuse**: Share components across systems when possible
6. **Separation of Concerns**: Clean boundaries between state and rendering

## Future Architecture Improvements

- **Audio Mixing**: Unified audio mixing architecture
- **Network**: Link cable emulation, netplay support

## Related Documentation

- **Implementation Guidelines**: See [AGENTS.md](AGENTS.md) for detailed implementation patterns
- **System Details**: See individual system README files for implementation specifics
- **User Guide**: See the [User Manual](https://hemulator.56k.guru/user/) for user-facing features and limitations
- **Contributing**: See the [Contributing Guide](https://hemulator.56k.guru/developer/contributing/) for development workflow

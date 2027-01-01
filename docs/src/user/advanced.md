---
title: "Advanced Features"
seo_title: "Command-Line Debugging and Tracing in Hemulator"
description: "Debug ROMs from the command line with Hemulator: state dumps, instruction traces, breakpoints, logging and benchmark mode."
parent: "User Manual"
nav_order: 7
---

# Advanced Features & Debugging

### Command-Line Debugging Tools

Hemulator includes powerful debugging and tracing features for developers and advanced users. These tools run in **headless mode** (no GUI) for faster execution and automated testing.

On Windows, the text appears in the terminal that Hemulator was started from. The terminal does not wait for it, so the prompt can come back before the text. To wait, use `start /wait hemu ...` in the Command Prompt, or send the text to a file or another program: `hemu --help | more`.

#### Debug Dumps

Generate comprehensive snapshots of emulation state at specific execution points:

```bash
# Dump when PC reaches a specific address
hemu --debug-dump-pc 0x8000 game.nes

# Dump after N CPU cycles
hemu --debug-dump-cycles 10000 game.nes

# Specify custom output file
hemu --debug-dump-pc 0x8000 --debug-dump-file analysis.txt game.nes
```

**Debug dump contents**:
- Complete CPU state (all registers and flags)
- Disassembly (±100 instructions around current PC)
- Full memory hex dumps with ASCII view
- Cycle count and timestamp
- Screenshot of last rendered frame

#### Instruction Tracing

Track execution history with circular buffer tracing:

```bash
# Enable instruction tracing (default: 10,000 instructions)
hemu --trace-instructions game.nes

# Set custom trace buffer size
hemu --trace-instructions --trace-limit 5000 game.nes

# Dump trace to file when breakpoint is hit
hemu --trace-instructions --trace-dump-file trace.txt --breakpoint 0x8100 game.nes

# Multiple breakpoints
hemu --trace-instructions --breakpoint 0x8000 --breakpoint 0x8100 game.nes

# Stop when the program reads or writes an address
hemu --write-breakpoint 0x0200 --trace-instructions --trace-dump-file trace.txt game.nes
```

**Trace features**:
- Circular buffer keeps last N executed instructions
- Breakpoints stop the machine before the instruction at the address, and trigger the trace dump. On the PC the address is linear, such as `0x7C00` for the boot sector. The N64 and the PC run slower while a breakpoint is set, since they go one instruction at a time
- `--read-breakpoint` and `--write-breakpoint` stop the machine after the instruction that read or wrote the address. They follow the main CPU (on the Nintendo DS either one), with the addresses that the program uses, but not DMA or other processors. On Game & Watch the addresses are those of the memory tab. On the PC the addresses are linear. The N64 accepts them, but does not stop yet
- The Nintendo DS has two processors. An address is one of the ARM9, or of the ARM7 with its name in front, such as `--write-breakpoint arm7:0x04000180`. The dump and the trace are of the processor that stopped. In the Debug tab, choose the processor above the disassembly: registers, memory and new breakpoints belong to it
- Minimal performance overhead when enabled
- Works on all systems except Game & Watch

#### Debug Logging

Enable detailed logging for specific subsystems:

```bash
# CPU-level debugging
hemu --log-cpu debug game.nes

# Multiple log categories
hemu --log-cpu debug --log-interrupts info game.nes

# Global log level
hemu --log-level trace game.nes

# Save logs to file
hemu --log-cpu debug --log-file debug.log game.nes
```

**Log categories**:
- `--log-cpu` - CPU execution and instructions
- `--log-bus` - Memory bus operations
- `--log-ppu` - Graphics processing
- `--log-apu` - Audio processing
- `--log-interrupts` - Interrupt handling
- `--log-stubs` - Unimplemented features

**Log levels**: `off`, `error`, `warn`, `info`, `debug`, `trace`

#### Benchmark Mode

Measure raw emulation performance without frame limiting:

```bash
hemu --benchmark game.nes
```

Runs with no frame rate cap to measure maximum performance. The status bar shows the FPS, and **View → Metrics** has more.

### Use Cases

**Debugging game issues**:
- Use `--debug-dump-pc` to inspect state at specific code locations
- Combine with `--log-cpu trace` for detailed execution flow
- Screenshot captures visual state at breakpoint

**Automated testing**:
- Headless mode enables CI/CD integration
- Generate reference dumps for regression testing
- Deterministic execution for reproducible results

**Performance analysis**:
- Use `--benchmark` to measure optimization impact
- Trace buffer helps identify hot paths
- CPU logging reveals performance bottlenecks

**Development workflow**:
- Set breakpoints at problem addresses
- Trace buffer shows execution history leading to bug
- Memory dumps reveal corruption or incorrect state

For complete debugging documentation, see the [Contributing Guide](../developer/contributing.md#command-line-debug-dumps).


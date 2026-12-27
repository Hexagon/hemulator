# Atari 5200 Implementation

The Atari 5200 SuperSystem (1982) is a console built from the chips of the
Atari 400/800 home computers. NTSC only, as it was never sold elsewhere.

## Current Status

✅ Fully working. Verified with:

- **Acid5200 1.2**: all 47 tests pass (CPU, ANTIC, GTIA, POKEY, most of them
  exact to the cycle). Runs in `cargo test` as `acid5200_passes`.
- **`test_roms/atari5200/test.a52`**: smoke test for text, display list
  interrupts, player collision and sound.
- **69 commercial cartridges, 29 prototypes, 117 homebrew games and hacks**: run
  for 2800 frames each with the same scripted input here and in the atari800
  emulator. All start. The commercial games look the same as in atari800 apart
  from random events, and continue unchanged after a save state is loaded.
- **Atari's PAM Diagnostics 2.3**: the CPU, RAM and ROM tests report no errors.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| CPU, 6502C | `emu_core::cpu_6502` | `CYCLE_EXACT` memory: every bus cycle, dummy ones included, goes through the bus |
| ANTIC | `emu_core::atari8::antic` | Display list, playfield, DMA schedule, NMI, WSYNC; one step per machine cycle |
| GTIA | `emu_core::atari8::gtia` | Two color clocks per machine cycle; colors, players, missiles, priority, collisions |
| POKEY | `emu_core::apu::pokey` | Reusable: polynomial counters, timers, IRQ, serial output timing, keyboard scan, pots, audio |
| Clock | `emu_core::atari8::machine` | A CPU access advances all chips by one cycle, or more while ANTIC has the bus |
| Bus | `bus.rs` | Memory map |
| Cartridges | `cartridge.rs` | Mapper detection and bank switching |
| Controllers | `controller.rs` | Analog stick, fire buttons, keypad matrix |
| Debugger | `debugger.rs` | Disassembly, memory regions, registers |

The chips are shared with the [Atari 800](../atari800/README.md).

## Memory Map

```
$0000-$3FFF: 16 KB RAM
$4000-$BFFF: Cartridge
$C000-$CFFF: GTIA
$D400-$D4FF: ANTIC
$E800-$EFFF: POKEY
$F800-$FFFF: BIOS (2 KB, font included)
```

## Cartridges

| Size | Layout |
|------|--------|
| 4, 8, 16 KB (one chip) | Mirrored through $8000-$BFFF |
| 16 KB (two chips) | $4000-$7FFF and $8000-$BFFF |
| 32 KB | $4000-$BFFF |
| 40 KB (Bounty Bob) | Two 4 KB windows with four banks each, fixed 8 KB |
| 64-512 KB (Super Cart) | 32 KB banks |

Raw dumps (`.a52`, `.bin`) and images with a `CART` header (`.car`).

## BIOS

The built-in BIOS is Altirra's free 5200 OS with a small change for homebrew that
copies code out of the original (see `assets/README.md`). An
original 2 KB ROM can be mounted at the `BIOS` mount point.

## Known Limitations

- Trackball: how far the counts move with its speed is an estimate
- Expansion port (serial input) and light pen: not emulated

## References

- [Altirra Hardware Reference Manual](https://www.virtualdub.org/altirra.html)
- [Acid5200 test suite](https://www.virtualdub.org/altirra.html)
- [Atari 5200 Technical Reference Notes](https://archive.org/details/Atari_5200_Technical_Reference_Notes)

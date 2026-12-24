# Commodore 64 Implementation

The Commodore 64 (1982) is one of the best-selling home computers of all time. All its chips are emulated
in step with the clock cycle.

## Current Status

✅ Functional: every part of the machine works, but few commercial games have been tested. It needs the
KERNAL, BASIC and character ROMs, and for disks the ROM of the 1541. None of them are included.

Verified with the automatic test programs of the VICE project
(<https://svn.code.sf.net/p/vice-emu/code/testprogs>), whose expected results come from real machines:

| Part | Passed | What fails |
|------|--------|------------|
| CPU | 115 of 115 | |
| CIA | 184 of 188 | One serial port test, on both chips and both revisions |
| VIC-II | 246 of 289 | Mostly mode changes within a character (`videomode`, `modesplit`); VSP memory corruption, a few sprite and register corner cases |
| SID | 145 of 167 | Noise written back by combined waveforms |
| General (Lorenz suite and others) | 324 of 324 | |
| Interrupts, incl. during DMA | 40 of 40 | |
| Cartridges and autostart (`C64/`) | 67 of 71 | EAPI flasher, one mixed Ultimax picture, `defaults` (needs the program loaded by name) |
| 1541 | all but one of `drive/` | `inertia`: the drive head has no mass here |

Disks with loaders of their own were tried with about thirty freely available demos from 2012 to 2026, many of which decode
the data while they read it, in step with the drive's cycles. All of them load.

`cargo run --release -p emu_c64 --example testbench` runs the test programs; see the comment at its top. A cartridge written for this
repository, `test_roms/c64/test.crt`, is the smoke test in `cargo test`, and needs no ROMs.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| CPU, 6510 | `emu_core::cpu_6502`, `interrupts_6502` | `CYCLE_EXACT` memory: every bus cycle goes through the bus, and interrupts are sampled in it |
| VIC-II | `vic.rs` | 6567, 6569, 8562, 8565; one step per cycle, eight pixels each |
| SID | `emu_core::apu::mos_6581` | 6581 and 8580, reusable |
| CIA | `emu_core::mos_6526` | 6526 and 8521, reusable |
| Memory map | `memory.rs` | The PLA |
| Bus | `hardware.rs` | The clock: a CPU access advances all chips by one cycle, or more while the VIC has the bus |
| Cartridges | `cartridge/` | CRT files; banked ROMs, freezers, Final Cartridge III, EasyFlash, Pagefox |
| Expansions | `expansion.rs` | REU with its DMA controller, GeoRAM |
| Tape | `datasette.rs`, `emu_core::cassette` | TAP and WAV, playing and recording |
| Disk drive | `emu_core::commodore` | 1541 with a 6502, two 6522 (`emu_core::mos_6522`) and a surface of flux changes (`gcr`, `disk`), reusable |
| Keyboard, joysticks | `keyboard.rs` | Matrix with ghosting, keys by USB HID usage |
| Control ports | `controller.rs` | Joystick, paddles and the 1351 mouse |
| Automatic start | `autostart.rs`, `media.rs` | Types the commands, recognises ROMs and file kinds |
| Debugger | `debugger.rs` | Disassembly, memory regions, registers |

The drive has its own clock and runs when the computer looks at the serial bus, and at the end of every frame.

## Memory Map

```
$0000-$0001  6510 CPU I/O port (DDR + data, controls ROM/IO banking)
$0002-$9FFF  RAM
$A000-$BFFF  BASIC ROM / RAM (controlled by LORAM bit)
$C000-$CFFF  RAM
$D000-$DFFF  I/O / Character ROM / RAM (controlled by CHAREN/HIRAM/LORAM)
$E000-$FFFF  KERNAL ROM / RAM (controlled by HIRAM bit)
```

### I/O Area ($D000–$DFFF when visible)

```
$D000-$D3FF  VIC-II registers (mirrored every 64 bytes)
$D400-$D7FF  SID registers (mirrored every 32 bytes)
$D800-$DBFF  Color RAM (1024 nybbles)
$DC00-$DCFF  CIA 1 (keyboard matrix, both joysticks, IRQ)
$DD00-$DDFF  CIA 2 (VIC bank select, serial bus, user port, NMI)
$DE00-$DFFF  Cartridges and memory expansions
```

### PLA Banking

The 6510 CPU's built-in I/O port at $0001 (bits 0–2) controls which ROM/IO regions are visible:

| HIRAM | LORAM | CHAREN | $A000 | $D000 | $E000 |
|-------|-------|--------|-------|-------|-------|
| 1 | 1 | 1 | BASIC ROM | I/O | KERNAL ROM |
| 1 | 1 | 0 | BASIC ROM | Char ROM | KERNAL ROM |
| 1 | 0 | 1 | RAM | I/O | KERNAL ROM |
| 1 | 0 | 0 | RAM | Char ROM | KERNAL ROM |
| 0 | 1 | 1 | RAM | I/O | RAM |
| 0 | 1 | 0 | RAM | Char ROM | RAM |
| 0 | 0 | x | RAM | RAM | RAM |

The cartridge lines GAME and EXROM change the map further; `memory.rs` has all 32 combinations.

## Files

| Mount point | Files |
|-------------|-------|
| Program | `.prg`, `.p00`, `.t64` (first program) |
| Disk | `.d64` (35 or 40 tracks, with or without error codes), `.g64` |
| Tape | `.tap` (versions 0 to 2), `.wav` |
| Cartridge | `.crt`, `.bin` (4, 8 or 16 KB from $8000) |
| KERNAL, BASIC, Characters, Drive | ROM images. A 16 KB KERNAL holds BASIC as well |

Without a 1541 ROM, the first program of a disk is put into memory directly.

## Known Limitations

See `TODO.md` for the list. In short: one disk drive, no user port, some cartridge types missing.

## References

- [C64 Wiki — Memory Map](https://www.c64-wiki.com/wiki/Memory_Map)
- [C64 Programmer's Reference Guide (Commodore)](https://www.c64-wiki.com/wiki/Commodore_64_Programmer%27s_Reference_Guide)
- [MOS 6569 VIC-II datasheet](http://www.6502.org/documents/datasheets/mos/mos_6569_vic-ii.pdf)
- [MOS 6581 SID datasheet](http://www.6502.org/documents/datasheets/mos/mos_6581_sid.pdf)
- [MOS 6526 CIA datasheet](http://www.6502.org/documents/datasheets/mos/mos_6526_cia.pdf)
- [The MOS 6567/6569 video controller (VIC-II) and its application in the Commodore 64 (Christian Bauer)](http://www.zimmers.net/cbmpics/cbm/c64/vic-ii.txt)
- [The Commodore 64 PLA (Thomas 'skoe' Giesel)](https://skoe.de/docs/c64-dissected/pla/c64_pla_active_active.html)
- [VICE test programs](https://sourceforge.net/p/vice-emu/code/HEAD/tree/testprogs/)
- [CRT file format](https://vice-emu.sourceforge.io/vice_17.html)
- [Inside Commodore DOS (Immers, Neufeld)](https://archive.org/details/Inside_Commodore_DOS_1985_Datamost)

# Sega Saturn Implementation

The Sega Saturn (1994) has two SH-2 CPUs on one bus, a chip for sprites and
polygons (VDP1), one for backgrounds (VDP2), a controller for interrupts and DMA
with its own DSP (SCU), a sound block with a 68EC000 and the SCSP, a
microcontroller for pads and resets (SMPC), and a CD block with its own CPU.

## Current Status

🚧 In development. All of the chips above are emulated, but **no games have been
run yet, and no original BIOS has been tried**. Verified with:

- **`cargo test -p emu_saturn`** and the tests of `cpu_sh2` and `apu::scsp` in
  `emu_core`.
- **`test_roms/saturn/test.iso`**: our own test disc. Its ten tests pass, here
  and in Yabause 0.9.15 (software renderer). The pictures of both are the same
  dot by dot, except for the brightness of Gouraud shading (one or two levels of
  31) and some dots along slanted lines and the edges of distorted sprites.
- **SH-2 against QEMU**: random programs end with the same registers and memory.
  Not covered: `MAC.W` with saturation, the flag of `ROTL` and `ADDV`, and `DIV1`
  with the divisor 0, where QEMU differs from the manual or is not known to be
  right.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| CPUs, SH7604 | `emu_core::cpu_sh2` | Interpreter with division unit, DMA channels, timers and interrupt controller |
| Bus | `bus.rs` | Memory map, SCU DMA, wait states, and the timing of all other chips |
| SCU | `scu.rs`, `scu_dsp.rs` | Interrupts, DMA triggers, timers; DSP |
| VDP1 | `vdp1.rs` | Draws the whole list when it starts, and reports the end after an estimated time |
| VDP2 | `vdp2.rs` | Draws a line of the picture at its end |
| Sound | `sound.rs`, `emu_core::cpu_68000`, `emu_core::apu::scsp` | 32 slots, DSP, timers, CD audio |
| SMPC | `smpc.rs` | Commands, pads, clock and settings (HLE) |
| CD block | `cdblock.rs`, `emu_core::optical` | Commands, filters, partitions and file system (HLE) |
| Backup memory | `backup.rs` | 32 KB, in the format of the BIOS |
| BIOS | `bios.rs` | Replacement, when no real one is mounted |
| Debugger | `debugger.rs` | Disassembly, memory regions, registers |

### Timing

The CPUs run at 26.9 MHz when the picture is 320 or 640 dots wide, and at
28.6 MHz with 352 or 704 dots (a little slower for PAL). The program changes the
clock through the SMPC. A line has 1708 or 1820 cycles, and 263 or 313 lines make a field. A line is
divided into 16 slices. In each of them the master CPU runs first, then the slave,
then the other chips catch up. So the CPUs see each other's writes at most a
sixteenth of a line late. SCU DMA moves all data at once, and its end interrupt
comes after the time that the transfer takes.

## Memory Map

```
$00000000-$0007FFFF: BIOS, 512 KB
$00100000-$0010007F: SMPC
$00180000-$0018FFFF: Backup memory, 32 KB on odd addresses
$00200000-$002FFFFF: Low work RAM, 1 MB
$01000000, $01800000: Signals to the other CPU
$02400000-$027FFFFF: RAM cartridge, 4 MB
$05800000-$058FFFFF: CD block
$05A00000-$05AFFFFF: Sound memory, 512 KB
$05B00000-$05B00FFF: SCSP
$05C00000-$05CFFFFF: VDP1 memory and framebuffer
$05D00000-$05D00017: VDP1 registers
$05E00000-$05EFFFFF: VDP2 memory, 512 KB
$05F00000-$05F00FFF: Color memory
$05F80000-$05F8011F: VDP2 registers
$05FE0000-$05FE00CF: SCU
$06000000-$07FFFFFF: High work RAM, 1 MB (mirrored)
```

## BIOS

A real BIOS (512 KB) is optional. Without one, `bios.rs` loads the program that
the header of the disc names, sets the hardware up as the BIOS does, and starts
it. The services of the BIOS are found through the table at `$06000200`: their
entries point to an undefined opcode in the ROM, and the CPU hands it to
`bios::call`. There are interrupt handlers and masks, semaphores, the clock
change and the files of the backup memory. The CD player and the settings screen
are missing.

Region and television standard come from the disc header.

## Mount Points

| ID | Content |
|----|---------|
| `bios` | 512 KB BIOS (optional) |
| `disc` | CUE/BIN or ISO |
| `saveram` | Backup memory, 32 KB |

## Known Limitations

- The caches are not emulated: reads always see the memory. Wait states are
  estimates, and CPUs and DMA do not wait for each other.
- VDP2 access cycles (CYCxx) are not checked, so a background that a console
  could not read in time is shown.
- Fast forward and rewind of the CD do not move, and *Execute FAD Search* finds
  nothing. No R-W subcode, no MPEG card.
- The priority table of BIOS service `$280` is ignored.
- One fixed 4 MB RAM cartridge (ID `$5C`), no backup cartridge.
- Only the control pad and the 3D Control Pad.
- SCSP slots are all computed at once for a sample. MIDI output goes nowhere.

See [TODO.md](../../../TODO.md) for the open tasks.

## References

Source code consulted for behavior, tables and command formats. No code was taken
from it:

- [Yabause](https://github.com/Yabause/yabause) (SCU, SMPC, CD block, VDPs, BIOS
  services)
- [MAME](https://github.com/mamedev/mame) (`saturn`, `scsp`, `scspdsp`, `sh2`)

Official documentation of the hardware:

- SH-1/SH-2 Software Manual and SH7604 Hardware Manual (Hitachi, now Renesas)
- Sega's manuals for developers: SCU User's Manual, VDP1 User's Manual, VDP2
  User's Manual, SMPC User's Manual, Saturn Custom Sound Processor User's Manual,
  CD Communication Interface User's Guide, System Library User's Guide

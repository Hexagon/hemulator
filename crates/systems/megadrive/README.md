# Sega Mega Drive / Genesis Implementation

The Sega Mega Drive (1988, sold as "Genesis" in North America) is a 16-bit home video game
console and one of the defining platforms of its era.

## Hardware Overview

| Component | Details |
|-----------|---------|
| **Main CPU** | Motorola 68000 @ 7.67 MHz (NTSC) / 7.60 MHz (PAL) |
| **Sound CPU** | Zilog Z80 @ 3.58 MHz (NTSC) / 3.55 MHz (PAL) |
| **VDP** | Yamaha YM7101 (315-5313) — 64KB VRAM, 128B CRAM, 80B VSRAM |
| **FM Synth** | Yamaha YM2612 (6 FM channels) |
| **PSG** | Texas Instruments SN76489 (4 channels, integrated in VDP) |
| **Main RAM** | 64KB (68K) |
| **Sound RAM** | 8KB (Z80) |

## Memory Map (68000)

```
$000000-$3FFFFF: Cartridge ROM (up to 4MB)
$A00000-$A0FFFF: Z80 address space (banked)
$A10000-$A1001F: I/O ports (controllers, etc.)
$A11100-$A11101: Z80 bus request
$A11200-$A11201: Z80 reset
$C00000-$C0001F: VDP ports
$E00000-$FFFFFF: 64KB main RAM (mirrored)
```

The Z80 sees the YM2612 at `$4000`, the bank register at `$6000`, the VDP at `$7F00` and a
bank of 32 KB of the 68000's memory at `$8000`.

## Current Status

✅ Functional: every chip works. Few commercial games have been tested yet.

Verified against other emulators and test data:

| Part | Checked with | Result |
|------|--------------|--------|
| 68000 | SingleStepTests, 317 500 cases with bus cycles | 316 877 pass; the rest are `TRAPV` cases that the suite marks as doubtful |
| YM2612 | Nuked OPN2, sample by sample, random register writes | Equal in nearly all runs |
| Picture | BlastEm, every 150th picture of 9000 | Overdrive 2: 5 of 60 differ, by 700 pixels at most. Overdrive 1: equal, one picture later than BlastEm from 7200 on (one picture differs, by 176 pixels) |
| Picture | Genesis Plus GX | Five other demos equal |
| Sound | Both | Spectrum within 2 dB of BlastEm |
| SVP | The test in Virtua Racing (all buttons held at the start) | All 7 parts "OK" |

`cargo run --release -p emu_megadrive --example run` saves pictures and sound for such comparisons. The
smoke test is `test_roms/megadrive/test.md`.

Missing: Mode 4, other controllers than pads, lock-on cartridges, TMSS, Mega-CD, 32X.

## Architecture

| Part | Where | Notes |
|------|-------|-------|
| 68000 | `emu_core::cpu_68000` | Prefetch queue, bus cycle by bus cycle, reusable |
| Z80 | `emu_core::cpu_z80` | |
| YM2612, YM3438 | `emu_core::apu::ym2612` | Follows the chip's own order of steps, reusable |
| PSG | `emu_core::apu::sn76489` | |
| Bus | `bus.rs` | The clock: the 68000 leads, and the others catch up when it looks at them |
| VDP | `vdp/` | `slots` has the schedule of a line, `render` what each access does for the picture, `ports` the FIFO, DMA and registers |
| Sound output | `audio.rs` | Mix and the console's filters |
| Cartridges | `cartridge.rs`, `eeprom.rs` | Region, save RAM, serial EEPROM, bank switching, SMD files |
| Pads | `pad.rs` | Three and six buttons |
| J-Cart | `j_cart.rs` | Sockets for players 3 and 4 on Codemasters cartridges. Not tried with a game yet |
| SVP | `svp.rs` | The processor on the cartridge of Virtua Racing, with its memory |
| Debugger | `debugger.rs` | |

## References

- [Sega Mega Drive / Genesis Technical Reference (Charles MacDonald)](https://segaretro.org/Mega_Drive_Technical_Reference_Manual)
- [68000 Programmer's Reference Manual (Motorola M68000PM/AD)](https://archive.org/details/M68000PRM)
- [YM2612 Application Manual (Yamaha)](https://www.smspower.org/maxim/Documents/YM2612)
- ["notaz's SVP doc" by Gražvydas Ignotas (notaz), with the pioneering work of Tasco Deluxe](https://notaz.gp2x.de/docs/svpdoc.txt)
- [Genesis/Mega Drive VDP documentation (Charles MacDonald)](http://md.railgun.works/index.php?title=VDP)

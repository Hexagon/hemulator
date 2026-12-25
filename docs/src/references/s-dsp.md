---
title: "S-DSP"
seo_title: "SNES S-DSP Emulation: Accuracy, Registers and Timing"
description: "How Hemulator emulates the S-DSP, the sound chip of the SNES: BRR samples, envelopes, echo, 32-clock pipeline, registers, tests and Rust use."
parent: "CPU & Hardware References"
---

# S-DSP in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The S-DSP makes all sound of the SNES. It plays eight voices of compressed samples from the 64 KB of memory that it shares with the [SPC700](spc700.md), and adds echo.

## Status in Hemulator

The chip is `Dsp` in [`crates/core/src/apu/dsp.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/apu/dsp.rs).

| Feature | Status |
|---------|--------|
| BRR samples with all filters, loops and invalid shifts | ✅ |
| Interpolation with the table of the chip | ✅ |
| ADSR and all GAIN modes | ✅ |
| Pitch modulation and noise | ✅ |
| Echo with its filter and feedback, in the shared memory | ✅ |
| Each of the 32 clocks of a sample does the work that it does on the chip | ✅ |
| Rounding, limits and discarded bits | ✅ |
| Times of register writes by the SPC700 | ⚠️ The CPU runs an instruction at a time, so an access can be a cycle or two off |

**Checked with**: the `.spc` tests in [`test_roms/snes/apu`](https://github.com/Hexagon/hemulator/tree/main/test_roms/snes/apu). The sound is right bit for bit.

## Registers

The SPC700 writes the number to $F2 and the value to $F3. In the first table, x is the voice, 0-7.

| Number | Name | Contents |
|--------|------|----------|
| $x0, $x1 | VOLL, VOLR | Volume left and right, signed |
| $x2, $x3 | PITCHL, PITCHH | Pitch, 14 bits. $1000 is 32 kHz |
| $x4 | SRCN | Sample number in the directory |
| $x5, $x6 | ADSR1, ADSR2 | Envelope |
| $x7 | GAIN | Envelope, when bit 7 of ADSR1 is 0 |
| $x8, $x9 | ENVX, OUTX | Read: envelope and output |

| Number | Name | Contents |
|--------|------|----------|
| $0C, $1C | MVOLL, MVOLR | Main volume |
| $2C, $3C | EVOLL, EVOLR | Echo volume |
| $4C, $5C | KON, KOFF | Start and release voices |
| $6C | FLG | Reset in bit 7, mute in bit 6, no echo writes in bit 5, noise rate in bits 4-0 |
| $7C | ENDX | Voices that have reached the end of their sample. A write clears it |
| $0D | EFB | Echo feedback |
| $2D, $3D, $4D | PMON, NON, EON | Pitch modulation, noise and echo per voice |
| $5D | DIR | Page of the sample directory |
| $6D, $7D | ESA, EDL | Page and length (16 ms steps) of the echo buffer |
| $0F-$7F | FIR | Eight filter coefficients, $xF |

KON and KOFF are looked at every second sample. A voice is heard five samples after it was started.

## Using the Chip from Rust

`step` runs one of the 32 clocks and returns a pair of samples when one is done. `clock` runs all 32.

```rust
use emu_core::apu::dsp::Dsp;

fn main() {
    let mut ram = Box::new([0u8; 0x10000]);
    // Directory at $0200: sample 0 starts and loops at $0300
    ram[0x200..0x204].copy_from_slice(&[0x00, 0x03, 0x00, 0x03]);
    // One BRR block: loudest shift, no filter, end and loop. A square wave
    ram[0x300..0x309].copy_from_slice(&[0xB3, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99]);

    let mut dsp = Dsp::new();
    for (number, value) in [
        (0x6C, 0x20), // No reset, no mute, no echo writes
        (0x0C, 0x7F), (0x1C, 0x7F), // Main volume
        (0x00, 0x7F), (0x01, 0x7F), // Voice 0
        (0x02, 0x00), (0x03, 0x10), // 32 kHz: 16 samples per block, 2 kHz
        (0x04, 0x00), (0x05, 0x00), (0x07, 0x7F), // Sample 0, constant envelope
        (0x5D, 0x02), // Directory
        (0x5C, 0x00), (0x4C, 0x01), // Start voice 0
    ] {
        dsp.write_register(number, value);
    }
    let loudest = (0..200).map(|_| dsp.clock(&mut ram).0).max();
    assert!(loudest > Some(5000));
}
```

## References

- [S-DSP registers](https://snes.nesdev.org/wiki/S-DSP_registers), [DSP envelopes](https://snes.nesdev.org/wiki/DSP_envelopes) and [BRR samples](https://snes.nesdev.org/wiki/BRR_samples) - SNESdev Wiki
- [Fullsnes: SNES APU DSP](https://problemkaputt.de/fullsnes.htm#snesapudspdigitalsignalprocessor) - Martin Korth
- [README of the SNES](https://github.com/Hexagon/hemulator/blob/main/crates/systems/snes/README.md)

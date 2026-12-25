---
title: "SID"
seo_title: "MOS 6581 and 8580 SID Emulation: Status, Registers"
description: "How Hemulator emulates the SID sound chips 6581 and 8580: waveforms, envelopes, filter model, test results, registers and how to use it from Rust."
parent: "CPU & Hardware References"
---

# MOS 6581 and 8580 SID in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The SID is the sound chip of the Commodore 64: three voices with envelopes, a filter and two inputs for potentiometers. The 8580 is the later version, with cleaner sound and a filter that behaves differently.

## Status in Hemulator

The chip is `Sid` in [`crates/core/src/apu/mos_6581.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/apu/mos_6581.rs). `Model` selects 6581 or 8580. The C64 uses it.

| Feature | Status |
|---------|--------|
| Oscillators, pulse width, synchronization, ring modulation | ✅ Every clock cycle |
| Envelopes, with the delay bug | ✅ Every clock cycle |
| Combined waveforms | ✅ |
| Noise written back by combined waveforms | ⚠️ Differs from the chips in some transitions |
| Levels that fade on the data bus and the waveform output | ✅ |
| Reading voice 3 | ✅ |
| Filter, volume and output stage | ⚠️ A model of a typical chip. No two real ones sound the same |
| Samples through the volume register | ✅ |
| Potentiometers | ✅ Measured every 512 cycles, for paddles and the 1351 mouse |
| External audio input | ✅ `set_external_input`, with or without the filter. Nothing is connected to it on the C64 |

**Checked with**: the test programs in `testprogs/SID` of the VICE project, whose results come from real machines. 145 of 167 pass. The rest are about noise in combined waveforms.

## Registers

The three voices have the same seven registers, at offsets 0, 7 and 14.

| Offset | Contents |
|--------|----------|
| 0, 1 | Frequency: value × clock / 16,777,216 Hz |
| 2, 3 | Pulse width, 12 bits |
| 4 | Control: noise, pulse, sawtooth and triangle in bits 7-4, test, ring, sync and gate in bits 3-0 |
| 5 | Attack in bits 7-4, decay in bits 3-0 |
| 6 | Sustain in bits 7-4, release in bits 3-0 |

| Register | Contents |
|----------|----------|
| $15, $16 | Filter cutoff, lower 3 and upper 8 bits |
| $17 | Resonance in bits 7-4, voices through the filter in bits 2-0 |
| $18 | Voice 3 off in bit 7, high, band and low pass in bits 6-4, volume in bits 3-0 |
| $19, $1A | Read: potentiometers X and Y |
| $1B | Read: upper 8 bits of the waveform of voice 3 |
| $1C | Read: envelope of voice 3 |

The other registers cannot be read. They return the last byte on the bus, which fades to 0 after $1D00 cycles on the 6581 and $A2000 on the 8580.

## Output

The mix of the chip runs at the full clock rate, then through the low and high pass of the board, and is filtered down to 44.1 kHz. `take_samples` returns what has been produced.

## Using the Chip from Rust

```rust
use emu_core::apu::mos_6581::{Model, Sid};

fn main() {
    let clock = 985_248; // PAL
    let mut sid = Sid::new(Model::Mos6581, clock);
    sid.write(0x18, 0x0F); // Volume
    sid.write(0x05, 0x00); // Fastest attack and decay
    sid.write(0x06, 0xF0); // Full sustain
    sid.write(0x00, 0x45); // $1D45 = 440 Hz
    sid.write(0x01, 0x1D);
    sid.write(0x04, 0x21); // Sawtooth, gate on

    for _ in 0..clock / 10 {
        sid.tick();
    }
    let samples = sid.take_samples(4000);
    assert!(samples.iter().any(|&sample| sample > 1000));
}
```

## References

- [MOS 6581 SID data sheet](http://www.6502.org/documents/datasheets/mos/mos_6581_sid.pdf)
- [VICE test programs](https://sourceforge.net/p/vice-emu/code/HEAD/tree/testprogs/) - `SID`
- [README of the C64](https://github.com/Hexagon/hemulator/blob/main/crates/systems/c64/README.md)

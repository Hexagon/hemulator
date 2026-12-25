---
title: "SCSP (YMF292)"
seo_title: "SCSP (YMF292) Emulation: Sega Saturn Sound Chip in Rust"
description: "How Hemulator emulates the Saturn's sound chip: 32 slots, envelopes, frequency modulation, the effect DSP, registers and a Rust example."
parent: "CPU & Hardware References"
---

# SCSP (YMF292) in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The Yamaha YMF292-F, or Saturn Custom Sound Processor, plays 32 voices from 512 KB of memory at 44.1 kHz. Voices can modulate each other as in an FM synthesizer, and a DSP adds effects such as echo. The chip also has timers, a DMA channel, MIDI and the interrupts for the sound CPU, a [68000](68000.md).

## Status in Hemulator

The chip is `Scsp` in [`crates/core/src/apu/scsp.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/apu/scsp.rs).

| Feature | Status |
|---------|--------|
| 32 slots with samples of 8 or 16 bits, or noise; three kinds of loop | ✅ |
| Envelopes with key scaling, and the link to the loop start | ✅ |
| Low-frequency oscillators for pitch and volume | ✅ |
| Modulation of a slot by others | ✅ |
| Volume and position of the direct and the effect sound, CD audio | ✅ |
| Effect DSP with 128 steps, its ring buffer and number format | ✅ |
| DMA, timers, interrupts to both CPUs | ✅ |
| MIDI input | ✅ |
| MIDI output | ❌ Accepts bytes that go nowhere |
| Slots one after the other within a sample | ❌ All are computed at once |

**Checked with**: unit tests, among them the envelope times of the manual, and recordings of programs whose loudness and tone follow those of another emulator. A demo that uses the DSP to compute 3D graphics shows the right picture. The chip has not been compared sample by sample with a real one.

## Registers

Offsets from the start of the registers, which the sound CPU sees at $100000.

| Offset | Contents |
|--------|----------|
| $000-$3FF | Slots, $20 bytes each |
| $400-$42F | Main volume, ring buffer, MIDI, position of a slot, DMA, timers, interrupts |
| $600-$67F | Last outputs of the slots, for the modulation |
| $700-$77F | DSP: 64 coefficients, 13 bits from bit 3 |
| $780-$7BF | DSP: 32 addresses |
| $800-$BFF | DSP: program, 128 steps of four words |
| $C00-$DFF | DSP: temporary values, 24 bits in two words, the low byte first |
| $E00-$E7F | DSP: values read from the memory, 24 bits in two words |
| $E80-$EBF | DSP: input from the slots, 20 bits in two words |
| $EC0-$EDF | DSP: output |

| Offset in a slot | Contents |
|------------------|----------|
| $00 | Execute all keys in bit 12, key in bit 11, source in bits 8-7, loop in bits 6-5, 8 bits in bit 4, start address in bits 3-0 |
| $02 | Start address, lower half |
| $04, $06 | Start and end of the loop, in samples |
| $08, $0A | Envelope: two decays and attack; key scaling, decay level and release |
| $0C | Attenuation in bits 7-0, in steps of 3/8 dB |
| $0E | Modulation: level and two sources |
| $10 | Octave in bits 14-11, fraction of the frequency in bits 9-0 |
| $12 | Low-frequency oscillator |
| $14 | Input of the DSP and level to it |
| $16 | Level and position of the direct sound and of the effect |

A step of the DSP starts an access to the memory, and the next step ends it.

## Using the Chip from Rust

```rust
use emu_core::apu::scsp::Scsp;

fn main() {
    let mut chip = Scsp::new();
    // A square wave of 64 samples
    for i in 0..64 {
        let val: i16 = if i < 32 { 0x4000 } else { -0x4000 };
        chip.ram[i * 2..i * 2 + 2].copy_from_slice(&val.to_be_bytes());
    }
    chip.write16(0x400, 0x000F); // Main volume
    chip.write16(0x06, 64); // Loop end
    chip.write16(0x08, 0x001F); // Fastest attack
    chip.write16(0x16, 0xE000); // Direct sound in the middle, loudest
    chip.write16(0x00, 0x1820); // Key down, with a loop

    let left: Vec<i16> = (0..128).map(|_| chip.run_sample([0; 2])[0]).collect();
    assert!(left[5] > 0x3F00 && left[40] < -0x3F00);
}
```

`run_sample` takes a stereo sample of the CD and returns the mix.

## References

- Saturn Custom Sound Processor User's Manual (Sega, ST-077)
- [MAME](https://github.com/mamedev/mame) - `scsp.cpp` and `scspdsp.cpp`: register behavior and times
- [README of the Saturn](https://github.com/Hexagon/hemulator/blob/main/crates/systems/saturn/README.md) - how the rest of the system is verified

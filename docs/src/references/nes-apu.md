---
title: "NES APU"
seo_title: "NES APU Emulation (RP2A03): Status and Known Gaps"
description: "How Hemulator emulates the NES sound hardware: pulse, triangle, noise and DMC channels, frame counter, interrupts, registers and what is missing."
parent: "CPU & Hardware References"
---

# NES APU (RP2A03 and RP2A07) in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The CPU chip of the NES also contains its sound: two pulse channels, a triangle, noise, and a channel for samples of one bit, the DMC. The RP2A03 is for NTSC consoles and the RP2A07 for PAL.

## Status in Hemulator

The channels are in [`crates/core/src/apu/`](https://github.com/Hexagon/hemulator/tree/main/crates/core/src/apu) (`pulse`, `triangle`, `noise`, `envelope`, `dmc`). The registers, the frame counter and the mixer are in [`crates/systems/nes/src/apu.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nes/src/apu.rs).

| Feature | Status |
|---------|--------|
| Registers, length counters, envelopes, sweep | ✅ |
| Frame counter with four and five steps, and its interrupt | ✅ At the right cycle, NTSC and PAL |
| DMC: playback, loop, interrupt, cycles taken from the CPU | ✅ |
| Mixer with the curve of the console | ✅ |
| Changes in the middle of a frame | ✅ The channels are clocked with the CPU, so a write is heard from its cycle. Samples through the DMC or `$4011` sound as they should |
| Periods of the pulse channels and the noise | ✅ NTSC and PAL |
| Pulse channel silenced by the target of its sweep | ✅ |
| Triangle that stops | ✅ Stays at its last level |
| Length of a DMC read | ✅ 2 to 4 CPU cycles, in the middle of an instruction, depending on what the CPU does |
| Repeated reads of `$2007` and `$4016` while the DMC takes the bus | ✅ NTSC |
| Filters of the audio output | ✅ As an option, off from the start. `Nes`: high-pass at 90 and 440 Hz, low-pass at 14 kHz. `Famicom`: high-pass at 37 Hz, low-pass at 14 kHz |

**Checked with**: the `nes-test-roms` collection, which covers the registers, counters and interrupts. All of its programs for the sound pass, also those for the European console. The sound itself was compared with Mednafen in December 2026: a square wave through `$4011`, a DPCM sample and single notes on the other channels have the same pitch and waveform, and the `apu_mixer` tests, which cancel a channel with the DMC, are nearly silent for the pulse channels and the DMC. The triangle cancels less well than on the console.

## Registers

| Address | Contents |
|---------|----------|
| $4000, $4004 | Pulse 1 and 2: duty in bits 7-6, halt in bit 5, constant volume in bit 4, volume in bits 3-0 |
| $4001, $4005 | Sweep: on in bit 7, period in bits 6-4, negate in bit 3, shift in bits 2-0 |
| $4002, $4006 | Period, low 8 bits |
| $4003, $4007 | Length index in bits 7-3, period in bits 2-0. Restarts the envelope and the wave |
| $4008 | Triangle: control in bit 7, linear counter in bits 6-0 |
| $400A, $400B | Triangle period, length index |
| $400C | Noise: as $4000 without duty |
| $400E | Noise: short sequence in bit 7, period index in bits 3-0 |
| $400F | Noise: length index in bits 7-3 |
| $4010 | DMC: interrupt in bit 7, loop in bit 6, rate in bits 3-0 |
| $4011 | DMC: output level, 7 bits |
| $4012 | DMC: address, $C000 + value × 64 |
| $4013 | DMC: length, value × 16 + 1 bytes |
| $4015 | Write: channels on, bit 4 the DMC to bit 0 pulse 1. Read: channels that play, bit 6 frame interrupt, bit 7 DMC interrupt. A read clears bit 6 |
| $4017 | Five steps in bit 7, no interrupt in bit 6 |

## Frame Counter

CPU cycles after the counter was reset. A write to $4017 resets it 3 or 4 cycles later. With five steps, that clocks everything once at once.

| | NTSC | PAL |
|---|---|---|
| Envelopes and linear counter | 7457 | 8313 |
| The same, with lengths and sweep | 14913 | 16627 |
| Envelopes and linear counter | 22371 | 24939 |
| Interrupt, four steps | 29828-29830 | 33252-33254 |
| All, four steps | 29829 | 33253 |
| All, five steps | 37281 | 41565 |

## Using the DMC from Rust

The channel asks for a byte, and the owner fetches it from memory:

```rust
use emu_core::apu::DmcChannel;

fn main() {
    let mut dmc = DmcChannel::new();
    dmc.write_flags_rate(0x0F, false); // Fastest rate, NTSC: 54 cycles per bit
    dmc.write_sample_address(0); // $C000
    dmc.write_sample_length(0); // 1 byte
    dmc.start_sample();

    let mut fetched = Vec::new();
    for _ in 0..54 * 24 {
        if let Some(address) = dmc.clock() {
            fetched.push(address);
            dmc.load_sample_byte(0xFF); // Eight steps up
        }
    }
    assert_eq!(fetched, [0xC000]);
    assert_eq!(dmc.output(), 16);
}
```

## References

- [APU](https://www.nesdev.org/wiki/APU), [APU Frame Counter](https://www.nesdev.org/wiki/APU_Frame_Counter), [APU DMC](https://www.nesdev.org/wiki/APU_DMC) and [APU Mixer](https://www.nesdev.org/wiki/APU_Mixer) - NESdev Wiki
- [nes-test-roms](https://github.com/christopherpow/nes-test-roms)
- [6502](6502.md) - the CPU in the same chip
- [README of the NES](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nes/README.md)

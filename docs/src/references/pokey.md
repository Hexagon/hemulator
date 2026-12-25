---
title: "POKEY"
seo_title: "Atari POKEY Emulation: Timers, Audio and Status"
description: "How Hemulator emulates the Atari POKEY: sound, timers, interrupts, keyboard and pot scan, registers, what is missing and how to use it from Rust."
parent: "CPU & Hardware References"
---

# Atari POKEY in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

POKEY makes the sound of Atari's 8-bit computers and the Atari 5200, and also scans the keyboard, reads potentiometers and handles the serial port. Some cartridges for the Atari 7800 have one too.

## Status in Hemulator

The chip is `Pokey` in [`crates/core/src/apu/pokey.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/apu/pokey.rs). The Atari 5200, 7800 and 400/800 use it.

| Feature | Status |
|---------|--------|
| Four channels with the noise generators of 4, 5, 9 and 17 bits | ✅ Every machine cycle |
| Linked channels, high pass, two-tone mode | ✅ |
| Timers and their interrupts | ✅ |
| Keyboard scan with debounce, shift, control and break | ✅ |
| Potentiometers, slow and fast scan | ✅ |
| Serial output with its timing and interrupts | ✅ |
| Serial input, clocked by timer 4 or by the line | ✅ |
| Clock on the serial connector | ❌ No system needs it |
| Louder channels compress each other in the mix | ✅ Approximate curve |

**Checked with**: Acid800 1.2 on the Atari 800XL and Acid5200 1.2 on the Atari 5200. All 57 and 47 tests of the whole systems pass, POKEY's among them, most of them exact to the cycle. Serial input and output are checked with emulated disk drives and tapes on the Atari 800.

## Timing

One call of `tick` is a machine cycle at 1.79 MHz. A timer that runs out reloads three cycles later and fires on the fourth. The periods are therefore:

| Clock | Period in cycles, N = AUDF |
|-------|----------------------------|
| 1.79 MHz, 8 bits | N + 4 |
| 1.79 MHz, 16 bits (two channels linked) | N + 7 |
| 64 kHz | (N + 1) × 28 |
| 15 kHz | (N + 1) × 114 |

## Serial Port

`set_serial_input` sets the level of the data line, and `take_serial_output` returns a byte with its length in cycles when it has been sent. A byte has a start bit, eight data bits from the lowest, and a stop bit.

## Registers

| Address | Write | Read |
|---------|-------|------|
| $0, 2, 4, 6 | AUDF1-4, period | POT0, 2, 4, 6 |
| $1, 3, 5, 7 | AUDC1-4: distortion in bits 7-5, volume only in bit 4, volume in bits 3-0 | POT1, 3, 5, 7 |
| $8 | AUDCTL | ALLPOT, potentiometers that are not done |
| $9 | STIMER, restarts the timers | KBCODE |
| $A | SKRES, clears the errors | RANDOM |
| $B | POTGO, starts the scan | |
| $D | SEROUT | SERIN |
| $E | IRQEN | IRQST, active low |
| $F | SKCTL | SKSTAT |

AUDCTL, from bit 7 down: 9-bit noise instead of 17, channel 1 at 1.79 MHz, channel 3 at 1.79 MHz, link 1 and 2, link 3 and 4, high pass of channel 1 by 3, high pass of channel 2 by 4, 15 kHz instead of 64 kHz.

## Using the Chip from Rust

```rust
use emu_core::apu::pokey::{Pokey, NTSC_CLOCK};

const TIMER1: u8 = 0x01; // Interrupt of timer 1, bit 0

fn main() {
    let mut pokey = Pokey::new(NTSC_CLOCK, 44_100.0);
    pokey.write(0xF, 0x03); // Leave the initialization mode
    pokey.write(0x8, 0x40); // Channel 1 at 1.79 MHz
    pokey.write(0x0, 96); // Period 96 + 4
    pokey.write(0x1, 0xA8); // Pure tone, volume 8
    pokey.write(0xE, TIMER1);
    pokey.write(0x9, 0); // Start

    let mut interrupts = 0;
    for _ in 0..10_000 {
        pokey.tick();
        if pokey.irq_line() {
            interrupts += 1;
            pokey.write(0xE, 0); // Acknowledge
            pokey.write(0xE, TIMER1);
        }
    }
    assert!((99..=100).contains(&interrupts));
}
```

## References

- [Altirra Hardware Reference Manual](https://www.virtualdub.org/downloads/Altirra%20Hardware%20Reference%20Manual.pdf) - Avery Lee, chapter 5
- [Acid800 and Acid5200](https://www.virtualdub.org/altirra.html) - test program
- POKEY chip specification C012294, Atari, 1982
- READMEs of the [Atari 5200](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari5200/README.md), [Atari 7800](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari7800/README.md) and [Atari 800](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari800/README.md)

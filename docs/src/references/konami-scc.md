---
title: "Konami SCC"
seo_title: "Konami SCC and SCC+ Emulation: Registers and Status"
description: "How Hemulator emulates the Konami SCC and SCC+ wavetable sound chips of MSX cartridges: register areas, test register, what is implemented and Rust use."
parent: "CPU & Hardware References"
---

# Konami SCC and SCC+ in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

Konami put the SCC (K051649) on MSX cartridges for more and better sound: five channels that repeat a waveform of 32 samples. The SCC+ (K052539, also SCC-I) sits on the Sound Cartridge.

## Status in Hemulator

The chip is `Scc` in [`crates/core/src/apu/scc.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/apu/scc.rs). The bank switching that the same chips do is in the cartridge code of the MSX.

| Feature | Status |
|---------|--------|
| Five channels with waveform, period and volume | ✅ |
| Waveform shared by channels 4 and 5 on the SCC | ✅ |
| SCC+ in its own and in the compatible mode | ✅ |
| Test register: shorter periods, waveforms that rotate, restart at a new period | ✅ |
| Periods of 8 and less | ✅ The channel stands still |

**Checked with**: unit tests, and comparison of notes, levels and spectrum with sound from another MSX. See the [README of the MSX](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md).

## Registers

The low 8 bits of the address choose the area, depending on the mode:

| Area | `Scc` | `Compatible` | `Plus` |
|------|-------|--------------|--------|
| Waveforms 1-4 | $00-$7F | $00-$7F | $00-$7F |
| Waveform 5 | Shares 4 | $A0-$BF, read only | $80-$9F |
| Control | $80-$9F | $80-$9F | $A0-$BF |
| Test | $E0-$FF | $C0-$DF | $C0-$DF |

The control area repeats every 16 bytes:

| Offset | Contents |
|--------|----------|
| 0-9 | Period of channels 1-5, 12 bits, low byte first |
| 10-14 | Volume of channels 1-5, 0-15 |
| 15 | Channels on, bits 0-4 |

A channel has the frequency clock / (32 × (period + 1)) with the clock of the MSX, 3.579545 MHz. The control area cannot be read. Reading the test register writes $FF to it.

## Using the Chip from Rust

```rust
use emu_core::apu::scc::{Scc, SccMode};

fn main() {
    let mut scc = Scc::new(SccMode::Scc);
    for address in 0..16 {
        scc.write(address, 0x7F); // First half of waveform 1 high, the rest 0
    }
    scc.write(0x80, 253); // 3579545 / (32 × 254) = 440 Hz
    scc.write(0x8A, 15);
    scc.write(0x8F, 1);

    let (mut periods, mut was_high) = (0, false);
    for _ in 0..3_579_545 {
        let is_high = scc.run(1) > 0.0;
        periods += u32::from(is_high && !was_high);
        was_high = is_high;
    }
    assert!((440..=441).contains(&periods));
}
```

## References

- Notes on the SCC and the Sound Cartridge, listed under [MSX sound resources](https://map.grauw.nl/resources/)
- [README of the MSX](https://github.com/Hexagon/hemulator/blob/main/crates/systems/msx/README.md)

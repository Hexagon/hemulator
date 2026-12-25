---
title: "MOS 6520, 6522, 6526, 6532, 8726"
seo_title: "MOS 6520 PIA, 6522 VIA, 6526 CIA, 6532 RIOT Emulation"
description: "How Hemulator emulates the MOS 6520 PIA, 6522 VIA, 6526 CIA, 6532 RIOT and 8726 REC: timers, ports, registers, test results and known gaps."
parent: "CPU & Hardware References"
---

# MOS 6520, 6522, 6526, 6532 and 8726 in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chips and how much of them is implemented. For the definition of the real chips, use the sources under [References](#references).

The I/O chips around the [6502](6502.md) in the Commodore and Atari machines. All of them are models that know nothing about the machine: the owner calls `tick` once per clock cycle, before the access of that cycle, sets the pins and looks at `irq_line`.

## Status in Hemulator

| Chip | Type | Used by | Status |
|------|------|---------|--------|
| 6520 PIA | [`Mos6520`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/mos_6520.rs) | Atari 400/800, XL and XE | ✅ Complete. The 6820 and 6821 are the same |
| 6522 VIA | [`Mos6522`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/mos_6522.rs) | 1541 disk drive of the C64, two of them | ✅ Complete |
| 6526 CIA | [`Mos6526`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/mos_6526.rs) | C64, two of them | ✅ Complete. In a corner case of the serial port, the interrupt is a cycle off |
| 6532 RIOT | [`Mos6532`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/mos_6532.rs) | Atari 2600 and 7800 | ✅ Complete |
| 8726 REC | [`Mos8726`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/mos_8726.rs) | RAM expansions of the C64 | ✅ Complete, 128 KB to 16 MB |

**Checked with**: the test programs of the VICE project, whose results come from real machines. 184 of 188 for the 6526 pass; the four are one test of the serial port on both chips and both revisions. Those of the disk drive pass but for one that has nothing to do with the 6522. The 6520 passes the two PIA tests of Acid800 on the Atari 800XL. The 6532 has unit tests, and the timer tests of the 2600. See the READMEs of the [C64](https://github.com/Hexagon/hemulator/blob/main/crates/systems/c64/README.md) and [Atari 2600](https://github.com/Hexagon/hemulator/blob/main/crates/systems/atari2600/README.md).

## 6520 PIA

Two ports with two lines each. C1 is an input that can interrupt; C2 can also be an output.

| Register | Contents |
|----------|----------|
| 0 | Port A, or its direction when bit 2 of register 1 is 0 |
| 1 | Control of A |
| 2, 3 | The same for B |

| Bit of the control register | Meaning |
|-----|---------|
| 0, 1 | C1: interrupt on, rising edge instead of falling |
| 2 | The port instead of its direction |
| 3-5 | C2. With bit 5 = 0 an input, with interrupt in bit 3 and edge in bit 4. With bit 5 = 1 an output: a handshake, a pulse, or with bit 4 the level of bit 3 |
| 6, 7 | Flags of C2 and C1. A read of the port clears them |

A write to port B, but a read of port A, starts the handshake. In the Atari computers, the two address lines are swapped, so both ports come first.

## 6522 VIA

Two ports with handshake lines, two timers and a shift register.

| Register | Contents |
|----------|----------|
| 0, 1 | Ports B and A. 15 is port A without handshake |
| 2, 3 | Direction of B and A, 1 = output |
| 4, 5 | Timer 1. A write to 5 starts it |
| 6, 7 | Latch of timer 1 |
| 8, 9 | Timer 2. A write to 9 starts it |
| 10 | Shift register |
| 11 | Auxiliary control: timer modes, shift mode, latched ports |
| 12 | Peripheral control: CA1, CA2, CB1, CB2 |
| 13 | Interrupt flags: CA2, CA1, shift, CB2, CB1, timer 2, timer 1 in bits 0-6 |
| 14 | Interrupts on, with bit 7 = 1 to set and 0 to clear |

A timer started with N shows N in the next cycle and sets its flag when it reaches $FFFF, N + 1 cycles later. Timer 1 then reloads from its latch in both of its modes, which contradicts the data sheet.

## 6526 CIA

Two ports, two timers, a clock with an alarm, and a serial port.

| Register | Contents |
|----------|----------|
| 0, 1 | Ports A and B |
| 2, 3 | Direction of A and B |
| 4-7 | Timers A and B, low byte first |
| 8-11 | Time of day in BCD: tenths, seconds, minutes, hours. A read of the hours holds the time until the tenths are read |
| 12 | Serial data |
| 13 | Interrupts: timer A, timer B, alarm, serial, FLAG in bits 0-4. A read clears them |
| 14, 15 | Control of timers A and B |

| `Revision` | Difference |
|------------|------------|
| `Mos6526` | The interrupt line falls one cycle after the event |
| `Mos6526A` | It falls at once. Also the 8521 |

`tod_pulse` is called for every period of the mains.

## 6532 RIOT

128 bytes of RAM, two ports and a timer. `read_ram` and `write_ram` access the RAM, `read` and `write` the registers with the address lines A0-A4.

| Address | Read | Write |
|---------|------|-------|
| 0-3 | Port A, its direction, port B, its direction | The same |
| 4 | Timer | Edge of PA7 that interrupts |
| 5 | Flags: timer in bit 7, PA7 in bit 6 | The same |
| $14-$17 | | Timer, one step every 1, 8, 64 or 1024 cycles |

A3 turns the interrupt of the timer on or off in the same access. The first step comes in the next cycle. When the timer goes below 0 the flag is set, and it counts every cycle until it is read or written.

## 8726 REC

The controller of the RAM Expansion Units 1700, 1750 and 1764. It takes the bus from the CPU and moves a byte per cycle. The two low bits of register 1 choose the operation:

| Value | Operation |
|-------|-----------|
| 0 | From the computer to the expansion |
| 1 | From the expansion to the computer |
| 2 | Swap, two cycles per byte |
| 3 | Compare |

Registers 2-3 hold the address in the computer, 4-6 the one in the expansion, 7-8 the length, 9 the interrupt mask and 10 which addresses stand still. The transfer starts at once or at a write to $FF00. Sizes above 512 KB are a common modification: a latch holds the upper bits, so an address wraps within 512 KB.

## Using the Chips from Rust

```rust
use emu_core::mos_6526::{Mos6526, Revision};

fn main() {
    let mut cia = Mos6526::new(Revision::Mos6526);
    cia.write(4, 99); // Timer A: every 100 cycles
    cia.write(5, 0);
    cia.write(13, 0x81); // Its interrupt on
    cia.write(14, 0x01); // Start

    let mut interrupts = 0;
    for _ in 0..1050 {
        cia.tick();
        if cia.irq_line() {
            interrupts += 1;
            assert_eq!(cia.read(13), 0x81); // Clears the flag
        }
    }
    assert_eq!(interrupts, 10);
}
```

## References

- [MOS 6522 data sheet](http://www.6502.org/documents/datasheets/mos/mos_6522_preliminary_nov_1977.pdf)
- [MOS 6526 data sheet](http://www.6502.org/documents/datasheets/mos/mos_6526_cia.pdf)
- [MOS 6532 data sheet](http://www.6502.org/documents/datasheets/mos/mos_6532_riot.pdf)
- [VICE test programs](https://sourceforge.net/p/vice-emu/code/HEAD/tree/testprogs/) - `CIA`, `drive`, `REU`
- [2600 specifications](https://problemkaputt.de/2k6specs.htm) - Martin Korth, "PIA 6532"
- Wolfgang Lorenz, A Software Model of the CIA6526
- Richard Hable, The Commodore RAM Expansion Unit Controllers

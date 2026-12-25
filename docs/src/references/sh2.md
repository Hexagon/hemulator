---
title: "SH-2 (SH7604)"
seo_title: "Hitachi SH-2 (SH7604) Emulation in Rust: Cache and Timing"
description: "How Hemulator emulates the two SH-2 CPUs of the Sega Saturn: instructions, cache, on-chip peripherals, bus times, tests and a Rust example."
parent: "CPU & Hardware References"
---

# SH-2 (SH7604) in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The Hitachi SH7604 is a 32-bit RISC CPU with instructions of 16 bits and 16 registers. A cache, a division unit, two DMA channels, two timers and an interrupt controller are on the same chip. The Sega Saturn has two of them on one bus, at 26.9 or 28.6 MHz.

## Status in Hemulator

The CPU is `Sh2` in [`crates/core/src/cpu_sh2.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/cpu_sh2.rs). It is an interpreter.

| Feature | Status |
|---------|--------|
| All SH-2 instructions, delay slots | ✅ |
| Exceptions for illegal instructions, `TRAPA`, NMI, interrupts, sleep | ✅ |
| Division unit, with overflow and its interrupt | ✅ |
| Free-running timer, with compare and input capture; watchdog timer | ✅ |
| DMA channels | ✅ All data moves at once, and the end is reported after the time it takes |
| Cache: 4 KB, four ways, with purges and the two-way mode | ⚠️ Decides how long an access takes. Reads always see the memory, never a stale line |
| Data array of the cache as RAM | ✅ |
| Writes that go on in the background | ✅ The next access outside of the chip waits |
| Stalls of the pipeline | ❌ |
| Address errors | ❌ The low bits of the address are ignored |
| Serial interface, user break controller | ❌ The registers keep what is written |

**Checked with**: unit tests, and random programs that end with the same registers and memory as in another emulator. That did not cover `MAC.W` with saturation, the flag of `ROTL` and `ADDV`, or `DIV1` with the divisor 0. The time of instructions and of accesses to each chip of the Saturn was compared with another emulator, not with a console. See the [README of the Saturn](https://github.com/Hexagon/hemulator/blob/main/crates/systems/saturn/README.md).

## Memory

The upper three address bits choose how the CPU accesses the bus, which gets the other bits.

| Addresses | Use |
|-----------|-----|
| $00000000-$1FFFFFFF | Through the cache |
| $20000000-$3FFFFFFF | Past the cache |
| $40000000-$5FFFFFFF | Purge the line of the address |
| $60000000-$7FFFFFFF | Tags of the cache |
| $C0000000-$DFFFFFFF | Data of the cache, 4 KB |
| $FFFFFE00-$FFFFFFFF | Registers on the chip |

The bus says what an access costs: `read_time` for 1, 2 or 4 bytes or a line of 16, `write_time`, and `dma_time`. All are 0 unless the system defines them.

## Registers on the Chip

| Address | Contents |
|---------|----------|
| $FFFFFE10-$FFFFFE19 | Free-running timer |
| $FFFFFE60-$FFFFFE69, $FFFFFEE0-$FFFFFEE5 | Interrupt priorities and vectors |
| $FFFFFE71, $FFFFFE72 | Source of the DMA requests |
| $FFFFFE80-$FFFFFE83 | Watchdog timer |
| $FFFFFE92 | Cache control: on in bit 0, no replacement for instructions and data in bits 1 and 2, two ways in bit 3, purge in bit 4 |
| $FFFFFF00-$FFFFFF1F | Division unit |
| $FFFFFF80-$FFFFFF9F, $FFFFFFB0 | DMA channels |

A division starts with a write to the lower half of the dividend. A read of the result before it is done waits.

## Using the Core from Rust

```rust
use emu_core::cpu_sh2::{Sh2, Sh2Bus};

struct Ram(Vec<u8>);

impl Sh2Bus for Ram {
    fn read8(&mut self, addr: u32) -> u8 {
        self.0[addr as usize]
    }
    fn read16(&mut self, addr: u32) -> u16 {
        u16::from_be_bytes([self.read8(addr), self.read8(addr + 1)])
    }
    fn read32(&mut self, addr: u32) -> u32 {
        (self.read16(addr) as u32) << 16 | self.read16(addr + 2) as u32
    }
    fn write8(&mut self, addr: u32, val: u8) {
        self.0[addr as usize] = val;
    }
    fn write16(&mut self, addr: u32, val: u16) {
        self.0[addr as usize..][..2].copy_from_slice(&val.to_be_bytes());
    }
    fn write32(&mut self, addr: u32, val: u32) {
        self.0[addr as usize..][..4].copy_from_slice(&val.to_be_bytes());
    }
}

fn main() {
    let mut ram = Ram(vec![0; 0x1000]);
    ram.write32(0, 0x100); // First instruction
    ram.write32(4, 0x1000); // Stack
    ram.write16(0x100, 0xE005); // MOV #5,R0
    ram.write16(0x102, 0x7003); // ADD #3,R0

    let mut cpu = Sh2::new(false);
    cpu.reset(&mut ram);
    cpu.step(&mut ram);
    cpu.step(&mut ram);
    assert_eq!(cpu.r[0], 8);
}
```

`run` goes on until `cycles` reaches a number. A bus can also answer the interrupt lines, and handle instructions that the CPU does not have. `disasm_sh2` has a disassembler.

## References

- SH-1/SH-2 Software Manual (Renesas, REJ09B0171)
- SH7604 Hardware Manual (Renesas, REJ09B0098)
- [README of the Saturn](https://github.com/Hexagon/hemulator/blob/main/crates/systems/saturn/README.md) - how the rest of the system is verified

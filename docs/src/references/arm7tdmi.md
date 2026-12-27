---
title: "ARM7TDMI"
seo_title: "ARM7TDMI and ARM946E-S Emulation: Status and Timing"
description: "How Hemulator emulates the ARM7TDMI of the Game Boy Advance and the ARM946E-S of the Nintendo DS: what is implemented, timing and test results."
parent: "CPU & Hardware References"
---

# ARM7TDMI and ARM946E-S in Hemulator

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The ARM7TDMI (ARMv4T) is a 32-bit CPU with two instruction sets, ARM of 32 bits and Thumb of 16. It is the CPU of the Game Boy Advance, the second CPU of the Nintendo DS, and sits on some cartridges for the Atari 2600. The main CPU of the DS, the ARM946E-S (ARMv5TE), runs on the same core with an addition.

## Status in Hemulator

The core is `Arm7Tdmi` in [`crates/core/src/cpu_arm7tdmi.rs`](https://github.com/Hexagon/hemulator/blob/main/crates/core/src/cpu_arm7tdmi.rs).

| Feature | Status |
|---------|--------|
| ARM and Thumb instructions | ✅ |
| Seven processor modes with their banked registers | ✅ |
| Order and size of all memory accesses | ✅ |
| Pipeline: the next two instructions are already fetched | ✅ |
| Internal cycles, wait states per access | ✅ |
| IRQ, `SWI` and undefined instruction exceptions | ✅ |
| Results that the manual leaves open, such as write-back to R15 | ⚠️ Simplified |
| Carry flag after a multiplication | ⚠️ Kept, while the chip leaves something meaningless in it |
| FIQ, which comes before an IRQ | ✅ The system reports it in `fiq_pending` |
| Prefetch and data aborts | ✅ For a system that sets `ABORTS` and reports them in `take_abort`. No system here has a memory that refuses accesses |
| Registers that an aborted `LDM` has already loaded | ⚠️ They keep their old values. The base register is written back as on the chip |
| ARMv5TE: `BLX`, `CLZ`, saturating arithmetic, DSP multiplications, `LDRD`, `STRD`, `PLD`, `MCR`, `MRC` | ✅ |
| Caches and own cycle counts of the ARM946E-S | ❌ It has the timing of the ARM7TDMI |

**Checked with**: the [SingleStepTests](https://github.com/SingleStepTests/ARM7TDMI) suite in December 2026, 45 files with 50,000 cases each: registers, pipeline and memory accesses. All pass. The runner leaves out the two points marked ⚠️ above, and does not cover the instructions that only ARMv5TE has. FIQ and aborts are not in the suite and have unit tests. `crates/core/tests/arm7tdmi_single_step.rs` runs it.

## Modes

| Mode | Bits 4-0 of CPSR | Own registers |
|------|------------------|---------------|
| User | $10 | |
| FIQ | $11 | R8-R14, SPSR |
| IRQ | $12 | R13, R14, SPSR |
| Supervisor | $13 | R13, R14, SPSR |
| Abort | $17 | R13, R14, SPSR |
| Undefined | $1B | R13, R14, SPSR |
| System | $1F | Those of user mode |

CPSR has N, Z, C and V in bits 31-28, Q in bit 27 (ARMv5TE only), I in bit 7, F in bit 6 and T, Thumb state, in bit 5. After a reset the CPU is in supervisor mode with I and F set.

## Exceptions

| Address | Cause | Implemented |
|---------|-------|-------------|
| $00 | Reset | ✅ |
| $04 | Undefined instruction | ✅ |
| $08 | `SWI` | ✅ Or carried out by the system in `software_interrupt`, when it has no BIOS |
| $0C | Prefetch abort | ✅ |
| $10 | Data abort | ✅ |
| $18 | IRQ | ✅ |
| $1C | FIQ | ✅ |

`vector_base` moves the table to $FFFF0000 for the high vectors of the DS.

## Timing

`step` returns the cycles of one instruction. The core asks `wait_states` before every bus cycle, and says what it is for:

| `Access` | Bus cycle |
|----------|-----------|
| `Sequential` | Fetch of the instruction after the last one |
| `NonSequential` | Fetch after a branch or a store |
| `Data` | Load or store |
| `SequentialData` | The next word of the same `LDM` or `STM` |

A multiplication takes one to four internal cycles, one for each byte of the multiplier that is not only zeros, or only ones if the operation is signed.

## Halt

The bus stops the CPU with `take_halt_request`, as `HALTCNT` does on the Game Boy Advance. It wakes when `halt_irq_pending` is true, even if interrupts are turned off. `wait_for_interrupts` waits for certain ones, like the BIOS calls `IntrWait` and `VBlankIntrWait`.

## Using the Core from Rust

```rust
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};

struct Ram(Vec<u8>);

impl Ram {
    fn at(&self, addr: u32) -> usize {
        addr as usize % self.0.len()
    }
}

impl MemoryArm7 for Ram {
    fn read_byte(&self, addr: u32) -> u8 {
        self.0[self.at(addr)]
    }
    fn read_halfword(&self, addr: u32) -> u16 {
        let addr = addr & !1;
        u16::from_le_bytes([self.read_byte(addr), self.read_byte(addr + 1)])
    }
    fn read_word(&self, addr: u32) -> u32 {
        let addr = addr & !3;
        u32::from(self.read_halfword(addr)) | u32::from(self.read_halfword(addr + 2)) << 16
    }
    fn write_byte(&mut self, addr: u32, val: u8) {
        let at = self.at(addr);
        self.0[at] = val;
    }
    fn write_halfword(&mut self, addr: u32, val: u16) {
        for (n, byte) in val.to_le_bytes().into_iter().enumerate() {
            self.write_byte((addr & !1) + n as u32, byte);
        }
    }
    fn write_word(&mut self, addr: u32, val: u32) {
        for (n, byte) in val.to_le_bytes().into_iter().enumerate() {
            self.write_byte((addr & !3) + n as u32, byte);
        }
    }
}

fn main() {
    let mut ram = vec![0; 0x1000];
    ram[0..4].copy_from_slice(&0xE3A0_0005u32.to_le_bytes()); // MOV R0, #5
    ram[4..8].copy_from_slice(&0xE280_0001u32.to_le_bytes()); // ADD R0, R0, #1

    let mut cpu = Arm7Tdmi::new(Ram(ram));
    cpu.step();
    cpu.step();
    assert_eq!(cpu.gpr[0], 6);
}
```

Set `const ARMV5: bool = true` in the trait for an ARMv5TE. Between instructions R15 is the address of the next instruction. `disasm_arm7tdmi` has a disassembler, which knows the ARMv5TE instructions too.

## References

- [ARM7TDMI Technical Reference Manual](https://developer.arm.com/documentation/ddi0210/c/) - ARM DDI 0210C
- [ARM Architecture Reference Manual](https://developer.arm.com/documentation/ddi0100/latest/) - ARM DDI 0100
- [GBATEK](https://problemkaputt.de/gbatek.htm) - Martin Korth, both CPUs as they are used in the consoles
- [SingleStepTests for the ARM7TDMI](https://github.com/SingleStepTests/ARM7TDMI)
- READMEs of the [Game Boy Advance](https://github.com/Hexagon/hemulator/blob/main/crates/systems/gba/README.md) and [Nintendo DS](https://github.com/Hexagon/hemulator/blob/main/crates/systems/nds/README.md)

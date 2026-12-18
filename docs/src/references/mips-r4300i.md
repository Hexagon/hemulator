---
title: "MIPS R4300i / NEC VR4300"
description: "NEC VR4300 (MIPS R4300i) CPU reference - Nintendo 64 processor core in Hemulator."
keywords: "MIPS R4300i, VR4300, N64 CPU, Nintendo 64, MIPS III"
parent: "CPU & Hardware References"
---

# NEC VR4300 (MIPS R4300i) CPU Reference

**Implementation**: `crates/core/src/cpu_vr4300/`

The VR4300 is the 64-bit MIPS III CPU of the Nintendo 64 (93.75 MHz). The
core is an interpreter that models the CPU as seen by software.

## Modules

| File | Content |
|------|---------|
| `mod.rs` | `Vr4300<B>` state, step loop, address translation, exceptions, load/store paths |
| `exec.rs` | Instruction decode and execution (integer unit, branches, traps, LL/SC, LWL/LWR/LDL/LDR, CACHE) |
| `cop0.rs` | System control coprocessor: register file, Count/Compare, Random/Wired, unused-register latch |
| `tlb.rs` | 32-entry joint TLB (page masks, ASID, global, dirty, cache attribute) |
| `cache.rs` | 16 KB instruction cache (32 B lines) and 8 KB write-back data cache (16 B lines) |
| `fpu.rs` | COP1 with FR=0/1 layouts, rounding modes, IEEE flags and VR4300 unimplemented-operation cases |

## Bus interface

The CPU translates virtual addresses itself and talks to the system with
physical addresses through `Vr4300Bus`:

```rust
pub trait Vr4300Bus {
    fn read_u8(&mut self, paddr: u32) -> u8;
    fn read_u16(&mut self, paddr: u32) -> u16;
    fn read_u32(&mut self, paddr: u32) -> u32;
    fn read_u64(&mut self, paddr: u32) -> u64;
    fn write_u8(&mut self, paddr: u32, val: u8);
    fn write_u16(&mut self, paddr: u32, val: u16);
    fn write_u32(&mut self, paddr: u32, val: u32);
    fn write_u64(&mut self, paddr: u32, val: u64);
    // Uncached SB/SH put the whole register on SysAD; the N64 RCP uses it.
    fn write_u8_reg(&mut self, paddr: u32, reg: u64) { /* default: write_u8 */ }
    fn write_u16_reg(&mut self, paddr: u32, reg: u64) { /* default: write_u16 */ }
}
```

`Vr4300::step()` executes one instruction and returns the cycles used.
External interrupts are driven with `set_interrupt_line(bit, level)` (the N64
connects MI to IP2).

## Behaviour notes

- **Segments**: KUSEG/KSEG0/KSEG1/KSSEG/KSEG3 and the 64-bit XKPHYS/XKSEG
  regions; KSEG0 cacheability from Config.K0, TLB pages from the C field.
- **Exceptions**: precise, with BEV, EXL/ERL, the 32/64-bit TLB refill
  vectors, BD/EPC handling and BadVAddr/Context/XContext/EntryHi updates.
- **Delay slots**: the link address of JAL/JALR/BxxAL is the next fetch
  address + 4, also when the jump itself sits in a delay slot.
- **Reverse endian** (User mode + Status.RE): sub-word accesses are XORed
  within the doubleword, as on hardware.
- **Caches**: hits/misses, write-back of dirty lines and all CACHE operations
  are modelled. Cycle costs of misses are not (see TODO.md).
- **FPU**: results follow the VR4300 (tininess after rounding, flush-to-zero
  with FS, unimplemented operation for denormal/NaN inputs and out-of-range
  conversions). Verified against a C reference of ares's semantics with 2M
  random vectors (`cpu_vr4300::tests::fpu_vectors`, ignored by default).

## Verification

- [n64-systemtest](https://github.com/lemmy-64/n64-systemtest): all CPU,
  TLB, exception, cache and FPU tests pass (remaining failures are RSP/RDP).
- Unit tests in `crates/core/src/cpu_vr4300/tests.rs`.

## References

- NEC VR4300 User's Manual (U10504EJ7V0UM00)
- MIPS R4000 Microprocessor User's Manual, 2nd ed.
- [n64brew wiki](https://n64brew.dev/wiki/VR4300)
- ares N64 core (ISC licence) as behavioural reference

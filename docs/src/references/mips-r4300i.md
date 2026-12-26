---
title: "MIPS R4300i / NEC VR4300"
seo_title: "NEC VR4300 (MIPS R4300i) N64 CPU Reference"
description: "VR4300 reference for N64 emulator developers: registers, COP0, memory map, TLB, caches, exceptions, cycle counts and the odd cases of its FPU."
parent: "CPU & Hardware References"
---

# NEC VR4300 (MIPS R4300i) CPU Reference

> **Not a specification.** This page documents how Hemulator emulates the chip and how much of it is implemented. For the definition of the real chip, use the sources under [References](#references).

The VR4300 is the main CPU of the Nintendo 64, where it runs at 93.75 MHz. It is NEC's version of the MIPS R4300i, a 64-bit MIPS III processor with a five-stage pipeline, a 32-bit bus, small caches and a floating point unit. The Nintendo 64 runs it big-endian.

## Status in Hemulator

The core is `Vr4300` in [`crates/core/src/cpu_vr4300/`](https://github.com/Hexagon/hemulator/tree/main/crates/core/src/cpu_vr4300). The rest of the console is described in [N64 Status](../developer/n64-status.md).

| Feature | Status |
|---------|--------|
| MIPS III integer instructions, 32 and 64-bit | ✅ |
| Kernel, supervisor and user mode, 32 and 64-bit addresses, reverse endian | ✅ |
| Exceptions with the right vectors and registers, also in delay slots | ✅ |
| TLB with 32 entries | ✅ |
| Instruction and data cache with their contents, and all `CACHE` operations | ✅ |
| FPU: rounding modes, flags, and the cases that the chip leaves to software | ✅ |
| Recompiler to x86-64 and AArch64 | ✅ Same result as the interpreter. FPU arithmetic is done by helper functions, division by the interpreter |
| Cycles for multiplication, division and floating point | ✅ |
| Stalls for cache misses and uncached reads | ⚠️ Typical values, not measured per access |
| Load interlocks and a full write buffer | ❌ |
| Watch exception (WatchLo, WatchHi) | ❌ The registers can be read and written, but nothing stops |
| Time when Random starts to count after a write to a COP0 register | ⚠️ |

**Checked with**: [n64-systemtest](https://github.com/lemmy-64/n64-systemtest). All tests of its normal build pass. Its separate builds for timing fail 5 tests. Its successor [nemu64-test](https://github.com/thelemmy/nemu64-test) 3.0.0 passes in its normal build too, but only 425 of its 1630 timing tests do.

### How It Runs

`step` interprets one instruction. `run_block` runs cached code until a number of cycles is used up, and with the feature `vr4300-jit` as native code made by Cranelift in a background thread. Both give the same state and the same number of cycles as `step`.

| File | Contents |
|------|----------|
| `mod.rs` | State, step loop, address translation, exceptions, memory access |
| `exec.rs` | Integer instructions, branches, traps, `CACHE` |
| `cop0.rs`, `tlb.rs`, `cache.rs` | System control registers, TLB, caches |
| `fpu.rs` | Floating point |
| `block.rs`, `jit.rs`, `jit/translate.rs` | Block engine and recompiler |

## Registers

There are 32 general registers of 64 bits. The hardware treats only r0 and r31 in a special way. The rest of the names are a convention for programs.

| Register | Name | Use |
|----------|------|-----|
| r0 | zero | Always 0 |
| r1 | at | Assembler temporary |
| r2-r3 | v0-v1 | Return values |
| r4-r7 | a0-a3 | Arguments |
| r8-r15, r24-r25 | t0-t7, t8-t9 | Temporary |
| r16-r23 | s0-s7 | Saved by the called function |
| r26-r27 | k0-k1 | Exception handler |
| r28, r29, r30 | gp, sp, fp (s8) | Global, stack and frame pointer |
| r31 | ra | Return address, written by `JAL` |

HI and LO hold the result of multiplications and divisions. PC is the address of the next instruction.

32-bit instructions sign-extend their result to 64 bits, also the "unsigned" ones such as `ADDU`. Of the loads, `LBU`, `LHU` and `LWU` clear the upper bits and the others sign-extend.

### COP0

| No. | Name | Contents |
|-----|------|----------|
| 0 | Index | TLB entry for `TLBWI` and `TLBR`. Bit 31 = `TLBP` found nothing |
| 1 | Random | TLB entry for `TLBWR`. Counts down from 31 to Wired |
| 2, 3 | EntryLo0, EntryLo1 | Physical page of the even and the odd page |
| 4 | Context | Address of a page table entry, with the page that failed |
| 5 | PageMask | Page size |
| 6 | Wired | Lowest entry that Random may select. A write sets Random to 31 |
| 8 | BadVAddr | Address that failed |
| 9 | Count | Counts at half the CPU clock |
| 10 | EntryHi | Virtual page and address space (ASID) |
| 11 | Compare | Interrupt IP7 when Count reaches it. A write clears IP7 |
| 12 | Status | See below |
| 13 | Cause | Exception code (bits 2-6), pending interrupts (8-15), coprocessor (28-29), delay slot (31) |
| 14 | EPC | Address to return to |
| 15 | PRId | Processor type, 0B22h |
| 16 | Config | Endianness, clock ratio, cacheability of KSEG0 (bits 0-2) |
| 17 | LLAddr | Physical address of the last `LL` |
| 18, 19 | WatchLo, WatchHi | Watched physical address |
| 20 | XContext | As Context, for 64-bit addresses |
| 26 | Parity Error | Kept for compatibility, the caches have no parity |
| 28, 29 | TagLo, TagHi | Tag for `CACHE`. TagHi is always 0 |
| 30 | ErrorEPC | Return address after reset and NMI |

Registers 7, 21-25 and 31 do not exist, and give back the last value written to any COP0 register.

### Status

| Bit | Name | Meaning |
|-----|------|---------|
| 0 | IE | Interrupts enabled |
| 1 | EXL | In an exception. Kernel mode, no interrupts |
| 2 | ERL | In an error, such as after a reset. As EXL |
| 3-4 | KSU | 0 = kernel, 1 = supervisor, 2 = user |
| 5, 6, 7 | UX, SX, KX | 64-bit addresses in user, supervisor and kernel mode |
| 8-15 | IM | Interrupt mask |
| 20 | SR | Soft reset or NMI |
| 22 | BEV | Exception vectors in ROM |
| 25 | RE | Reverse endian in user mode |
| 26 | FR | 1 = 32 floating point registers of 64 bits, 0 = 16 pairs |
| 28-31 | CU0-CU3 | Coprocessor can be used |

## Memory Map

With 32-bit addresses in kernel mode. Addresses are sign-extended to 64 bits.

| Address | Segment | Translation |
|---------|---------|-------------|
| 00000000-7FFFFFFF | KUSEG | TLB. The only one that user mode can reach |
| 80000000-9FFFFFFF | KSEG0 | Physical address in the low 29 bits, normally cached |
| A0000000-BFFFFFFF | KSEG1 | Physical address in the low 29 bits, not cached |
| C0000000-DFFFFFFF | KSSEG | TLB. Supervisor mode can reach it |
| E0000000-FFFFFFFF | KSEG3 | TLB |

With 64-bit addresses there is also XKPHYS (from 8000000000000000h), which reaches all physical memory with a chosen cacheability, and larger mapped regions of 40 bits.

### TLB

Each of the 32 entries maps two pages next to each other, both 4 KB, 16 KB, 64 KB, 256 KB, 1 MB, 4 MB or 16 MB. An entry matches when the virtual page is the same and the ASID is the same or the entry is global. EntryLo has the physical page (bits 6-25), cacheability (3-5, 2 = not cached), dirty (2, the page can be written), valid (1) and global (0, must be set in both).

### Caches

| | Instruction | Data |
|---|---|---|
| Size | 16 KB | 8 KB |
| Line | 32 bytes | 16 bytes |
| Organization | Direct mapped, virtual index, physical tag | The same, write-back |

Nothing keeps the caches in step with memory. A program must write back the data cache before a DMA reads from memory, and invalidate it before the CPU reads what a DMA has written. A program that forgets it works in an emulator without caches but not on the console, and some depend on the old contents.

## Exceptions

| Code | Name | Cause |
|------|------|-------|
| 0 | Int | Interrupt |
| 1 | Mod | Write to a page with dirty = 0 |
| 2, 3 | TLBL, TLBS | No valid TLB entry for a load or fetch, or for a store |
| 4, 5 | AdEL, AdES | Unaligned address, or a segment that the mode cannot reach |
| 6, 7 | IBE, DBE | Bus error |
| 8 | Sys | `SYSCALL` |
| 9 | Bp | `BREAK` |
| 10 | RI | Reserved instruction |
| 11 | CpU | Coprocessor is not enabled in Status |
| 12 | Ov | Signed overflow in `ADD`, `ADDI`, `SUB` and their 64-bit forms |
| 13 | Tr | Trap instruction |
| 15 | FPE | Floating point, cause in FCR31 |
| 23 | WATCH | Access to the watched address |

| Vector | BEV = 0 | BEV = 1 |
|--------|---------|---------|
| TLB refill, 32-bit addresses | 80000000 | BFC00200 |
| TLB refill, 64-bit addresses | 80000080 | BFC00280 |
| All others, and a TLB refill with EXL = 1 | 80000180 | BFC00380 |
| Reset, soft reset, NMI | BFC00000 | BFC00000 |

- The CPU sets EXL and saves the address in EPC. For an instruction in a delay slot EPC is the branch before it and bit 31 of Cause is 1. If EXL was already set, neither changes.
- `ERET` returns to EPC and clears EXL, or to ErrorEPC and clears ERL. It has no delay slot, and it clears the link bit of `LL`.
- An invalid entry (valid = 0) uses the general vector and not the refill vector.

| Bit in Cause and Status | Source on the Nintendo 64 |
|-------------------------|----------------------------|
| 8, 9 (IP0, IP1) | Software |
| 10 (IP2) | The RCP: VI, AI, SI, PI, SP and DP |
| 11 (IP3) | Cartridge slot |
| 12 (IP4) | Reset button |
| 15 (IP7) | Count = Compare |

## Instructions

Every instruction has 32 bits. The one after a branch or jump, in the delay slot, runs before the jump is made. In the "likely" forms (`BEQL`) it runs only if the branch is taken.

| Group | Instructions |
|-------|--------------|
| Load and store | `LB` `LBU` `LH` `LHU` `LW` `LWU` `LD`, `SB` `SH` `SW` `SD` |
| Unaligned | `LWL` `LWR` `LDL` `LDR`, `SWL` `SWR` `SDL` `SDR` |
| Atomic | `LL` `LLD`, `SC` `SCD` |
| Arithmetic | `ADD` `ADDU` `ADDI` `ADDIU` `SUB` `SUBU` `SLT` `SLTU` `SLTI` `SLTIU`, and `DADD`, `DSUB` and so on for 64 bits |
| Logic | `AND` `OR` `XOR` `NOR` `ANDI` `ORI` `XORI` `LUI` |
| Shift | `SLL` `SRL` `SRA` `SLLV` `SRLV` `SRAV`, `DSLL` `DSLL32` and so on for 64 bits |
| Multiply and divide | `MULT` `MULTU` `DIV` `DIVU` `DMULT` `DMULTU` `DDIV` `DDIVU`, `MFHI` `MFLO` `MTHI` `MTLO` |
| Jump and branch | `J` `JAL` `JR` `JALR` `BEQ` `BNE` `BLEZ` `BGTZ` `BLTZ` `BGEZ` `BLTZAL` `BGEZAL`, and likely forms of the branches |
| Trap | `TEQ` `TNE` `TLT` `TGE` and so on, `SYSCALL` `BREAK` |
| System | `MFC0` `MTC0` `DMFC0` `DMTC0` `TLBR` `TLBWI` `TLBWR` `TLBP` `ERET` `CACHE` `SYNC` |
| Floating point | `ADD` `SUB` `MUL` `DIV` `SQRT` `ABS` `NEG` `MOV` `C.cond` in `.S` and `.D`, `CVT` `ROUND` `TRUNC` `CEIL` `FLOOR`, `BC1T` `BC1F`, `LWC1` `SWC1` `LDC1` `SDC1` `MFC1` `MTC1` `DMFC1` `DMTC1` `CFC1` `CTC1` |

### Cycles

Most instructions take one cycle. These hold up the pipeline longer:

| Instruction | Cycles |
|-------------|--------|
| `MULT`, `MULTU` | 5 |
| `DMULT`, `DMULTU` | 8 |
| `DIV`, `DIVU` | 37 |
| `DDIV`, `DDIVU` | 69 |
| `ADD`, `SUB` (.S and .D) | 3 |
| `MUL.S`, `MUL.D` | 5, 8 |
| `DIV.S`, `SQRT.S` | 29 |
| `DIV.D`, `SQRT.D` | 58 |
| `CVT.S.D` | 2 |
| Between integer and floating point | 5 |

### Special Cases

- Division by zero raises no exception. For `DIV` and `DDIV`, LO becomes -1 for a dividend that is 0 or more, and 1 for a negative one. For `DIVU` and `DDIVU` all bits of LO become 1. HI becomes the dividend.
- The link address of `JAL`, `JALR` and `BGEZAL` is the address of the next fetch + 4. For a jump in the delay slot of another jump that is the target of the first one + 4.
- `BLTZAL` and `BGEZAL` write r31 also when they do not branch.
- `SB` and `SH` to an uncached address put the whole register on the bus. The RCP ignores the size and stores 32 bits.

## Floating Point

COP1 calculates in 32 and 64-bit IEEE 754 formats. FCR31 has the rounding mode (bits 0-1), flags (2-6), enabled exceptions (7-11), cause (12-17), condition (23) and FS (24).

The chip gives up on difficult numbers and raises the exception "unimplemented operation" (bit 17), which cannot be turned off. The operating system is meant to finish the calculation.

- Denormal numbers as operands, and NaNs whose highest fraction bit is 0.
- Denormal results, unless FS = 1 and the underflow and inexact exceptions are off. The result is then 0, or the smallest normal number if the rounding mode points that way.
- Conversion of NaN, infinity and numbers that are too large to integers. The limit is 2^53 for 64-bit integers.

MIPS uses the highest fraction bit of a NaN the opposite way from x86 and ARM: 1 is a signaling NaN and 0 a quiet one. The NaN that the FPU makes is 7FBFFFFFh, or 7FF7FFFFFFFFFFFFh.

## Using the Core from Rust

The core translates the addresses itself, and calls the bus with aligned physical ones.

```rust
use emu_core::cpu_vr4300::{Vr4300, Vr4300Bus};

struct Bus {
    ram: Vec<u8>,
}

impl Vr4300Bus for Bus {
    fn read_u8(&mut self, paddr: u32) -> u8 {
        self.ram.get(paddr as usize).copied().unwrap_or(0)
    }
    fn read_u16(&mut self, paddr: u32) -> u16 {
        u16::from_be_bytes([self.read_u8(paddr), self.read_u8(paddr + 1)])
    }
    fn read_u32(&mut self, paddr: u32) -> u32 {
        (self.read_u16(paddr) as u32) << 16 | self.read_u16(paddr + 2) as u32
    }
    fn read_u64(&mut self, paddr: u32) -> u64 {
        (self.read_u32(paddr) as u64) << 32 | self.read_u32(paddr + 4) as u64
    }
    fn write_u8(&mut self, paddr: u32, val: u8) {
        if let Some(byte) = self.ram.get_mut(paddr as usize) {
            *byte = val;
        }
    }
    fn write_u16(&mut self, paddr: u32, val: u16) {
        self.write_u8(paddr, (val >> 8) as u8);
        self.write_u8(paddr + 1, val as u8);
    }
    fn write_u32(&mut self, paddr: u32, val: u32) {
        self.write_u16(paddr, (val >> 16) as u16);
        self.write_u16(paddr + 2, val as u16);
    }
    fn write_u64(&mut self, paddr: u32, val: u64) {
        self.write_u32(paddr, (val >> 32) as u32);
        self.write_u32(paddr + 4, val as u32);
    }
}

let mut cpu = Vr4300::new(Bus { ram: vec![0; 0x40_0000] });
cpu.set_pc(0xFFFF_FFFF_8000_1000);
let cycles = cpu.step();
cpu.set_interrupt_line(2, true); // IP2, the RCP on the Nintendo 64
```

Other functions in the trait have defaults: `write_u8_reg` and `write_u16_reg` for the whole register on the bus, `memory_wait` for a busy memory, and `advance` and `io_counter`, which a bus needs with `run_block`.

## References

- [VR4300 User's Manual](https://datasheets.chipdb.org/NEC/Vr-Series/Vr43xx/U10504EJ7V0UMJ1.pdf) - NEC, U10504EJ7V0UM
- [VR4300 on the N64brew Wiki](https://n64brew.dev/wiki/VR4300) - with errata and what the manual leaves out
- MIPS R4000 Microprocessor User's Manual, 2nd edition
- [n64-systemtest](https://github.com/lemmy-64/n64-systemtest) - test ROM that checks most of this page

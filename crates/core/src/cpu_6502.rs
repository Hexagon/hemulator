//! MOS 6502 CPU core implementation
//!
//! This module provides a reusable, generic 6502 CPU implementation that can be used
//! by any system (NES, Atari 2600, Apple II, etc.) by implementing the `Memory6502` trait.
//!
//! For detailed CPU reference documentation, see: `docs/src/references/6502.md`

use crate::data_watch::{impl_watched, Watched};
use crate::logging::{log, LogCategory, LogLevel};

/// Memory interface trait for the 6502 CPU
///
/// Systems using the 6502 must implement this trait to provide memory access.
pub trait Memory6502 {
    /// Read a byte from memory at the given address
    fn read(&self, addr: u16) -> u8;

    /// Write a byte to memory at the given address
    fn write(&mut self, addr: u16, val: u8);

    /// Whether the CPU should perform the 6502's dummy (discarded) bus reads
    /// for indexed addressing modes. These are visible on systems with
    /// read-sensitive I/O (e.g. NES PPU registers) and keep the per-instruction
    /// bus access count equal to the cycle count. Defaults to off.
    const DUMMY_READS: bool = false;

    /// Whether read-modify-write instructions perform the hardware dummy
    /// write of the unmodified value. Defaults to off.
    const DUMMY_WRITES: bool = false;

    /// Whether every CPU cycle is a bus access, as on the real chip: internal
    /// cycles perform their (discarded) read in hardware order, so the number
    /// of `read`/`write` calls per instruction equals its cycle count and a
    /// system can run the rest of the machine from the bus callbacks. Combine
    /// with `DUMMY_READS` and `DUMMY_WRITES`. Defaults to off.
    const CYCLE_EXACT: bool = false;

    /// Whether ADC/SBC honour the D flag (binary coded decimal). True for the
    /// 6502, 6507 and 6510; the NES's 2A03 has decimal mode disconnected.
    /// Defaults to off.
    const DECIMAL_MODE: bool = false;

    /// Whether the twelve KIL/JAM opcodes stop the CPU until the next reset, as
    /// on the real chip. When off they are skipped as two-cycle NOPs.
    /// Defaults to off.
    const JAM: bool = false;

    /// Value the accumulator floats to in the unstable ANE ($8B) and LXA ($AB)
    /// opcodes. It depends on the chip and on what surrounds it.
    const ANE_MAGIC: u8 = 0xEE;
    const LXA_MAGIC: u8 = 0xFF;

    /// Whether the RDY line held up the last read. The unofficial SHA, SHX,
    /// SHY and TAS opcodes store a different value when that happens in the
    /// cycle before their write. Defaults to never.
    fn read_was_delayed(&self) -> bool {
        false
    }

    /// Whether there was an edge at the SO pin since the last call, which sets
    /// the V flag. BVC and BVS ask in their second cycle, as programs wait
    /// for the edge with them. After other instructions the system sets the flag,
    /// unless [`writes_overflow`] says that the edge was lost. Defaults to
    /// never.
    fn take_overflow_edge(&self) -> bool {
        false
    }

    /// Side-effect-free read used for instruction pre-decoding (cycle
    /// penalty computation). Defaults to `read`.
    fn peek(&self, addr: u16) -> u8 {
        self.read(addr)
    }

    /// An instruction reads or writes data at `addr`, the address that the
    /// program uses. The access itself is a call of its own. Only for
    /// breakpoints: see [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _addr: u16, _is_write: bool) {}
}

impl<M: Memory6502> Memory6502 for Watched<'_, M> {
    const DUMMY_READS: bool = M::DUMMY_READS;
    const DUMMY_WRITES: bool = M::DUMMY_WRITES;
    const CYCLE_EXACT: bool = M::CYCLE_EXACT;
    const DECIMAL_MODE: bool = M::DECIMAL_MODE;
    const JAM: bool = M::JAM;
    const ANE_MAGIC: u8 = M::ANE_MAGIC;
    const LXA_MAGIC: u8 = M::LXA_MAGIC;

    fn read(&self, addr: u16) -> u8 {
        self.memory.read(addr)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.memory.write(addr, val);
    }

    fn read_was_delayed(&self) -> bool {
        self.memory.read_was_delayed()
    }

    fn take_overflow_edge(&self) -> bool {
        self.memory.take_overflow_edge()
    }

    fn peek(&self, addr: u16) -> u8 {
        self.memory.peek(addr)
    }

    fn on_access(&self, addr: u16, is_write: bool) {
        self.compare(addr.into(), 1, 0xFFFF, is_write);
    }
}

/// Registers of a 6502, for save states
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Registers6502 {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub status: u8,
    pub pc: u16,
    pub jammed: bool,
}

/// MOS 6502 CPU state and execution engine
///
/// This is a generic, reusable 6502 CPU implementation that works with any
/// system through the `Memory6502` trait.
#[derive(Debug)]
pub struct Cpu6502<M: Memory6502> {
    /// Accumulator register
    pub a: u8,
    /// X index register
    pub x: u8,
    /// Y index register
    pub y: u8,
    /// Stack pointer (points to 0x0100 + sp)
    pub sp: u8,
    /// Status register (NV-BDIZC)
    pub status: u8,
    /// Program counter
    pub pc: u16,
    /// Total cycles executed
    pub cycles: u64,
    /// Memory interface
    pub memory: M,
    /// NMI in progress flag
    in_nmi: bool,
    /// Last value read from the bus (for read-modify-write dummy writes)
    last_read: std::cell::Cell<u8>,
    /// Set while a read-modify-write instruction has yet to do its dummy write
    rmw_dummy_write: bool,
    /// Bus accesses, which count the cycles when `M::CYCLE_EXACT` is set
    accesses: std::cell::Cell<u32>,
    /// A KIL/JAM opcode has stopped the CPU (see [`Memory6502::JAM`])
    pub jammed: bool,
}

impl_watched!(
    Cpu6502<Memory6502>,
    M,
    memory,
    [
        a,
        x,
        y,
        sp,
        status,
        pc,
        cycles,
        in_nmi,
        last_read,
        rmw_dummy_write,
        accesses,
        jammed,
    ]
);

impl<M: Memory6502> Cpu6502<M> {
    /// Create a new 6502 CPU with the given memory interface
    pub fn new(memory: M) -> Self {
        Self {
            a: 0,
            x: 0,
            y: 0,
            sp: 0xFD,
            status: 0x24,
            pc: 0x8000,
            cycles: 0,
            memory,
            in_nmi: false,
            last_read: std::cell::Cell::new(0),
            rmw_dummy_write: false,
            accesses: std::cell::Cell::new(0),
            jammed: false,
        }
    }

    /// Reset the CPU to initial state (preserves memory)
    pub fn reset(&mut self) {
        self.a = 0;
        self.x = 0;
        self.y = 0;
        self.sp = 0xFD;
        self.status = 0x24;
        self.cycles = 0;
        self.in_nmi = false;
        self.jammed = false;

        // On real hardware, RESET loads the vector at $FFFC-$FFFD.
        self.pc = self.read_u16(0xFFFC);
    }

    /// The RESET pin of a running CPU. The registers stay, but it goes through an
    /// interrupt that does not write to the stack.
    pub fn press_reset(&mut self) {
        let registers = self.registers();
        self.reset();
        self.set_registers(Registers6502 {
            sp: registers.sp.wrapping_sub(3),
            status: registers.status | 0x04,
            pc: self.pc,
            jammed: false,
            ..registers
        });
    }

    pub fn registers(&self) -> Registers6502 {
        Registers6502 {
            a: self.a,
            x: self.x,
            y: self.y,
            sp: self.sp,
            status: self.status,
            pc: self.pc,
            jammed: self.jammed,
        }
    }

    pub fn set_registers(&mut self, registers: Registers6502) {
        self.a = registers.a;
        self.x = registers.x;
        self.y = registers.y;
        self.sp = registers.sp;
        self.status = registers.status;
        self.pc = registers.pc;
        self.jammed = registers.jammed;
    }

    /// Cycles that the instruction at PC will take, without executing it. A
    /// processor that runs alongside another one can use this to stay behind
    /// it.
    #[inline]
    pub fn next_instruction_cycles(&self) -> u32 {
        if self.jammed {
            return 1;
        }
        let op = self.memory.peek(self.pc);
        CYCLE_TABLE[op as usize] as u32 + self.penalty_cycles(op)
    }

    /// Replace the memory interface while preserving CPU state
    pub fn with_memory<N: Memory6502>(self, new_memory: N) -> Cpu6502<N> {
        Cpu6502 {
            a: self.a,
            x: self.x,
            y: self.y,
            sp: self.sp,
            status: self.status,
            pc: self.pc,
            cycles: self.cycles,
            memory: new_memory,
            in_nmi: self.in_nmi,
            last_read: self.last_read,
            rmw_dummy_write: false,
            accesses: self.accesses,
            jammed: self.jammed,
        }
    }

    /// Check if currently executing an NMI handler
    #[allow(dead_code)]
    pub fn is_in_nmi(&self) -> bool {
        self.in_nmi
    }

    /// Read a byte of data from memory
    #[inline(always)]
    fn read(&self, addr: u16) -> u8 {
        self.memory.on_access(addr, false);
        self.read_bus(addr)
    }

    /// Read cycle for data, an instruction or nothing
    #[inline(always)]
    fn read_bus(&self, addr: u16) -> u8 {
        if M::CYCLE_EXACT {
            self.accesses.set(self.accesses.get().wrapping_add(1));
        }
        let v = self.memory.read(addr);
        if M::DUMMY_WRITES {
            self.last_read.set(v);
        }
        v
    }

    /// Write a byte to memory
    #[inline(always)]
    fn write(&mut self, addr: u16, val: u8) {
        self.memory.on_access(addr, true);
        if M::DUMMY_WRITES && self.rmw_dummy_write {
            // Read-modify-write instructions write the unmodified value back
            // one cycle before the result.
            self.rmw_dummy_write = false;
            if M::CYCLE_EXACT {
                self.accesses.set(self.accesses.get().wrapping_add(1));
            }
            self.memory.write(addr, self.last_read.get());
        }
        if M::CYCLE_EXACT {
            self.accesses.set(self.accesses.get().wrapping_add(1));
        }
        self.memory.write(addr, val);
    }

    fn read_u16(&self, addr: u16) -> u16 {
        let lo = self.read(addr) as u16;
        let hi = self.read(addr.wrapping_add(1)) as u16;
        (hi << 8) | lo
    }

    /// Internal CPU cycle: a discarded read of `addr` (see
    /// [`Memory6502::CYCLE_EXACT`]).
    #[inline(always)]
    fn idle_read(&self, addr: u16) {
        if M::CYCLE_EXACT {
            let _ = self.read_bus(addr);
        }
    }

    /// Internal stack cycle before a pull (JSR, PLA, PLP, RTS, RTI).
    #[inline(always)]
    fn idle_stack(&self) {
        self.idle_read(0x0100 | self.sp as u16);
    }

    #[inline(always)]
    fn fetch_u8(&mut self) -> u8 {
        let v = self.read_bus(self.pc);
        self.pc = self.pc.wrapping_add(1);
        v
    }

    #[inline(always)]
    fn fetch_u16(&mut self) -> u16 {
        let lo = self.fetch_u8() as u16;
        let hi = self.fetch_u8() as u16;
        (hi << 8) | lo
    }

    #[inline]
    fn addr_zero_page_x(&mut self) -> u16 {
        let zp = self.fetch_u8();
        self.idle_read(zp as u16);
        zp.wrapping_add(self.x) as u16
    }

    #[inline]
    fn addr_absolute_x(&mut self) -> u16 {
        let base = self.fetch_u16();
        let addr = base.wrapping_add(self.x as u16);
        self.dummy_read_indexed(base, addr, true);
        addr
    }

    /// Dummy read performed by indexed addressing at the un-carried address
    /// (always for stores/RMW, only on page crossing for reads).
    #[inline(always)]
    fn dummy_read_indexed(&self, base: u16, addr: u16, always: bool) {
        if M::DUMMY_READS && (always || (base & 0xFF00) != (addr & 0xFF00)) {
            let _ = self.read_bus((base & 0xFF00) | (addr & 0x00FF));
        }
    }

    /// Absolute,X addressing with page crossing detection
    /// Returns (address, page_crossed)
    #[inline]
    fn addr_absolute_x_page(&mut self) -> (u16, bool) {
        let base = self.fetch_u16();
        let addr = base.wrapping_add(self.x as u16);
        let page_crossed = (base & 0xFF00) != (addr & 0xFF00);
        self.dummy_read_indexed(base, addr, false);
        (addr, page_crossed)
    }

    #[inline]
    fn addr_zero_page_y(&mut self) -> u16 {
        let zp = self.fetch_u8();
        self.idle_read(zp as u16);
        zp.wrapping_add(self.y) as u16
    }

    #[inline]
    fn addr_absolute_y(&mut self) -> u16 {
        let base = self.fetch_u16();
        let addr = base.wrapping_add(self.y as u16);
        self.dummy_read_indexed(base, addr, true);
        addr
    }

    /// Absolute,Y addressing with page crossing detection
    /// Returns (address, page_crossed)
    #[inline]
    fn addr_absolute_y_page(&mut self) -> (u16, bool) {
        let base = self.fetch_u16();
        let addr = base.wrapping_add(self.y as u16);
        let page_crossed = (base & 0xFF00) != (addr & 0xFF00);
        self.dummy_read_indexed(base, addr, false);
        (addr, page_crossed)
    }

    /// (Indirect,X) addressing: take zero-page operand, add X, then read 16-bit address from that page.
    #[inline]
    fn addr_indirect_x(&mut self) -> u16 {
        let zp0 = self.fetch_u8();
        if M::DUMMY_READS {
            let _ = self.read_bus(zp0 as u16);
        }
        let zp = zp0.wrapping_add(self.x);
        let lo = self.read(zp as u16) as u16;
        let hi = self.read(zp.wrapping_add(1) as u16) as u16;
        (hi << 8) | lo
    }

    /// (Indirect),Y addressing: take zero-page operand, read 16-bit base from page, add Y.
    #[inline]
    fn addr_indirect_y(&mut self) -> u16 {
        let zp = self.fetch_u8();
        let lo = self.read(zp as u16) as u16;
        let hi = self.read(zp.wrapping_add(1) as u16) as u16;
        let base = (hi << 8) | lo;
        let addr = base.wrapping_add(self.y as u16);
        self.dummy_read_indexed(base, addr, true);
        addr
    }

    /// (Indirect),Y addressing with page crossing detection
    /// Returns (address, page_crossed)
    #[inline]
    fn addr_indirect_y_page(&mut self) -> (u16, bool) {
        let zp = self.fetch_u8();
        let lo = self.read(zp as u16) as u16;
        let hi = self.read(zp.wrapping_add(1) as u16) as u16;
        let base = (hi << 8) | lo;
        let addr = base.wrapping_add(self.y as u16);
        let page_crossed = (base & 0xFF00) != (addr & 0xFF00);
        self.dummy_read_indexed(base, addr, false);
        (addr, page_crossed)
    }

    /// Read a 16-bit pointer for JMP (indirect) with the 6502 page-wrapping bug.
    #[inline]
    fn read_indirect_u16_bug(&self, addr: u16) -> u16 {
        let lo = self.read(addr) as u16;
        let hi_addr = (addr & 0xFF00) | ((addr.wrapping_add(1)) & 0x00FF);
        let hi = self.read(hi_addr) as u16;
        (hi << 8) | lo
    }

    #[inline]
    fn push_u8(&mut self, v: u8) {
        let addr = 0x0100u16.wrapping_add(self.sp as u16);
        self.write(addr, v);
        self.sp = self.sp.wrapping_sub(1);
    }

    #[inline]
    fn pop_u8(&mut self) -> u8 {
        self.sp = self.sp.wrapping_add(1);
        let addr = 0x0100u16.wrapping_add(self.sp as u16);
        self.read(addr)
    }

    #[inline]
    fn push_u16(&mut self, v: u16) {
        let hi = ((v >> 8) & 0xFF) as u8;
        let lo = (v & 0xFF) as u8;
        self.push_u8(hi);
        self.push_u8(lo);
    }

    #[inline]
    fn pop_u16(&mut self) -> u16 {
        let lo = self.pop_u8() as u16;
        let hi = self.pop_u8() as u16;
        (hi << 8) | lo
    }

    /// Trigger a Non-Maskable Interrupt (NMI)
    pub fn trigger_nmi(&mut self) {
        // NMI is non-maskable and always triggers, even if already in an NMI handler.
        // The in_nmi flag is kept for tracking purposes but doesn't prevent NMI.
        // Real 6502 behavior: NMIs can interrupt NMI handlers (edge-triggered).
        // Games like Micro Machines rely on this to handle frame-based logic.
        self.in_nmi = true;
        // Push PC and status, then jump to NMI vector at $FFFA.
        self.idle_read(self.pc);
        self.idle_read(self.pc);
        self.push_u16(self.pc);
        let mut s = self.status;
        s &= !0x10; // clear B
        s |= 0x20; // bit 5 is always set
        self.push_u8(s);
        self.status |= 0x04; // set I
        let vector = self.read_u16(0xFFFA);
        // eprintln!("CPU: NMI triggered at PC={:04X}, jumping to {:04X}", self.pc, vector);
        self.pc = vector;
        self.cycles = self.cycles.wrapping_add(7);
    }

    /// Trigger a maskable IRQ (interrupt request)
    pub fn trigger_irq(&mut self) {
        // Respect the I flag: if set, ignore maskable IRQs.
        if (self.status & 0x04) != 0 {
            return;
        }
        self.trigger_irq_unmasked();
    }

    /// Enter the IRQ sequence regardless of the current I flag. Used by systems
    /// that poll the interrupt line themselves (the 6502 samples the I flag
    /// before CLI/SEI/PLP take effect, so the caller decides).
    pub fn trigger_irq_unmasked(&mut self) {
        // Push PC and status, then jump to IRQ/BRK vector at $FFFE.
        self.idle_read(self.pc);
        self.idle_read(self.pc);
        self.push_u16(self.pc);
        let mut s = self.status;
        s &= !0x10; // clear B
        s |= 0x20; // bit 5 always set
        self.push_u8(s);
        self.status |= 0x04; // set I
        let vector = self.read_u16(0xFFFE);
        self.pc = vector;
        self.cycles = self.cycles.wrapping_add(7);
    }

    #[inline(always)]
    fn set_carry(&mut self, c: bool) {
        if c {
            self.status |= 0x01;
        } else {
            self.status &= !0x01;
        }
    }

    /// Store used by the unofficial SHA/SHX/SHY/TAS opcodes: the value is
    /// ANDed with (high byte of the base address + 1); on a page crossing the
    /// high byte of the effective address is replaced by that value.
    fn sh_store(&mut self, base: u16, index: u8, v: u8) {
        let addr = base.wrapping_add(index as u16);
        let hi = (base >> 8) as u8;
        self.dummy_read_indexed(base, addr, true);
        let page = v & hi.wrapping_add(1);
        let val = if self.memory.read_was_delayed() {
            v
        } else {
            page
        };
        let target = if (base & 0xFF00) != (addr & 0xFF00) {
            ((page as u16) << 8) | (addr & 0x00FF)
        } else {
            addr
        };
        self.write(target, val);
    }

    #[inline(always)]
    fn set_zero_and_negative(&mut self, v: u8) {
        if v == 0 {
            self.status |= 0x02; // Z
        } else {
            self.status &= !0x02;
        }
        if (v & 0x80) != 0 {
            self.status |= 0x80; // N
        } else {
            self.status &= !0x80;
        }
    }

    /// Perform ADC operation on a value and update accumulator and flags
    #[inline(always)]
    fn adc(&mut self, val: u8) {
        if M::DECIMAL_MODE && (self.status & 0x08) != 0 {
            self.adc_decimal(val);
        } else {
            self.adc_binary(val);
        }
    }

    /// Perform SBC operation on a value and update accumulator and flags
    #[inline(always)]
    fn sbc(&mut self, val: u8) {
        if M::DECIMAL_MODE && (self.status & 0x08) != 0 {
            self.sbc_decimal(val);
        } else {
            // A - M - (1 - C) is ADC of the one's complement
            self.adc_binary(!val);
        }
    }

    /// NMOS 6502 decimal ADC: Z comes from the binary sum, N and V from the
    /// sum before the high digit is corrected, C from the decimal result.
    fn adc_decimal(&mut self, val: u8) {
        let carry = (self.status & 0x01) as u16;
        let (a, m) = (self.a as u16, val as u16);
        let binary = (a + m + carry) as u8;
        let mut lo = (a & 0x0F) + (m & 0x0F) + carry;
        if lo > 9 {
            lo = ((lo + 6) & 0x0F) + 0x10;
        }
        let mut sum = (a & 0xF0) + (m & 0xF0) + lo;
        self.set_zero_and_negative(binary);
        self.status = (self.status & !0xC0) | (sum as u8 & 0x80);
        if !(a ^ m) & (a ^ sum) & 0x80 != 0 {
            self.status |= 0x40;
        }
        if sum > 0x9F {
            sum += 0x60;
        }
        self.set_carry(sum > 0xFF);
        self.a = sum as u8;
    }

    /// NMOS 6502 decimal SBC: all flags come from the binary subtraction.
    fn sbc_decimal(&mut self, val: u8) {
        let borrow = 1 - (self.status & 0x01) as i16;
        let (a, m) = (self.a as i16, val as i16);
        let mut lo = (a & 0x0F) - (m & 0x0F) - borrow;
        if lo < 0 {
            lo = ((lo - 6) & 0x0F) - 0x10;
        }
        let mut diff = (a & 0xF0) - (m & 0xF0) + lo;
        if diff < 0 {
            diff -= 0x60;
        }
        self.adc_binary(!val);
        self.a = diff as u8;
    }

    #[inline(always)]
    fn adc_binary(&mut self, val: u8) {
        let carry_in = if (self.status & 0x01) != 0 {
            1u16
        } else {
            0u16
        };
        let sum = self.a as u16 + val as u16 + carry_in;
        let result = sum as u8;

        // Set carry flag
        if sum > 0xFF {
            self.status |= 0x01;
        } else {
            self.status &= !0x01;
        }

        // Set overflow flag: (~(A ^ M) & (A ^ R)) & 0x80
        if (((!(self.a ^ val)) & (self.a ^ result)) & 0x80) != 0 {
            self.status |= 0x40;
        } else {
            self.status &= !0x40;
        }

        self.a = result;
        self.set_zero_and_negative(self.a);
    }

    /// Compute the extra cycles (page-crossing / taken-branch penalties) for the
    /// instruction at `pc` *before* it executes, using side-effect-free reads of
    /// the instruction stream and zero-page pointers.
    #[inline(always)]
    fn penalty_cycles(&self, op: u8) -> u32 {
        let pc = self.pc;
        match op {
            // Branches: +1 if taken, +1 more if the target is on another page.
            0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xB0 | 0xD0 | 0xF0 => {
                let flag = match op >> 6 {
                    0 => self.status & 0x80, // N
                    1 => self.status & 0x40, // V
                    2 => self.status & 0x01, // C
                    _ => self.status & 0x02, // Z
                } != 0;
                let want = (op & 0x20) != 0;
                if flag != want {
                    return 0;
                }
                let off = self.memory.peek(pc.wrapping_add(1)) as i8;
                let next = pc.wrapping_add(2);
                let target = next.wrapping_add(off as i16 as u16);
                if (next & 0xFF00) != (target & 0xFF00) {
                    2
                } else {
                    1
                }
            }
            // abs,X reads
            0x1D | 0x3D | 0x5D | 0x7D | 0xBD | 0xDD | 0xFD | 0xBC | 0x1C | 0x3C | 0x5C | 0x7C
            | 0xDC | 0xFC => {
                let lo = self.memory.peek(pc.wrapping_add(1)) as u16;
                u32::from(lo + self.x as u16 > 0xFF)
            }
            // abs,Y reads
            0x19 | 0x39 | 0x59 | 0x79 | 0xB9 | 0xD9 | 0xF9 | 0xBE | 0xBF | 0xBB => {
                let lo = self.memory.peek(pc.wrapping_add(1)) as u16;
                u32::from(lo + self.y as u16 > 0xFF)
            }
            // (ind),Y reads
            0x11 | 0x31 | 0x51 | 0x71 | 0xB1 | 0xD1 | 0xF1 | 0xB3 => {
                let zp = self.memory.peek(pc.wrapping_add(1));
                let lo = self.memory.peek(zp as u16) as u16;
                u32::from(lo + self.y as u16 > 0xFF)
            }
            _ => 0,
        }
    }

    /// Execute one instruction and return cycles used.
    ///
    /// Cycle counts come from the canonical NMOS 6502 table plus page-crossing
    /// and branch penalties, independent of the per-opcode handlers below. A
    /// `CYCLE_EXACT` system has one bus access per cycle, so there the accesses
    /// are counted instead and nothing is read ahead of time.
    #[inline(always)]
    pub fn step(&mut self) -> u32 {
        if M::CYCLE_EXACT {
            let (first, start) = (self.accesses.get(), self.cycles);
            self.execute_instruction();
            self.rmw_dummy_write = false;
            let cycles = self.accesses.get().wrapping_sub(first);
            self.cycles = start.wrapping_add(cycles as u64);
            return cycles;
        }
        let op = self.memory.peek(self.pc);
        let cycles = CYCLE_TABLE[op as usize] as u32 + self.penalty_cycles(op);
        let start = self.cycles;
        if M::DUMMY_WRITES {
            self.rmw_dummy_write = is_rmw_opcode(op);
        }
        self.execute_instruction();
        self.rmw_dummy_write = false;
        self.cycles = start.wrapping_add(cycles as u64);
        cycles
    }

    #[inline(always)]
    fn execute_instruction(&mut self) -> u32 {
        log(LogCategory::CPU, LogLevel::Trace, || {
            let op = self.memory.peek(self.pc);
            format!(
                "CPU: PC={:04X} OP={:02X} A={:02X} X={:02X} Y={:02X} SP={:02X} P={:02X}",
                self.pc, op, self.a, self.x, self.y, self.sp, self.status
            )
        });
        if M::JAM && self.jammed {
            self.idle_read(0xFFFF);
            return 1;
        }
        let op = self.fetch_u8();
        if M::CYCLE_EXACT && M::DUMMY_WRITES {
            self.rmw_dummy_write = is_rmw_opcode(op);
        }
        if M::CYCLE_EXACT && is_single_byte_opcode(op) {
            // The byte after a one-byte instruction (and BRK's padding byte)
            // is always fetched and discarded.
            let _ = self.read_bus(self.pc);
        }
        match op {
            0x08 => {
                // PHP
                let mut s = self.status;
                s |= 0x10; // B flag set when pushed by PHP
                s |= 0x20; // bit 5 always set
                self.push_u8(s);
                self.cycles += 3;
                3
            }
            0x28 => {
                // PLP
                self.idle_stack();
                let mut s = self.pop_u8();
                s |= 0x20; // bit 5 always set
                s &= !0x10; // B flag not stored as a real latch
                self.status = s;
                self.cycles += 4;
                4
            }
            0x18 => {
                // CLC
                self.status &= !0x01;
                self.cycles += 2;
                2
            }
            0x38 => {
                // SEC
                self.status |= 0x01;
                self.cycles += 2;
                2
            }
            0x58 => {
                // CLI
                self.status &= !0x04;
                self.cycles += 2;
                2
            }
            0x78 => {
                // SEI
                self.status |= 0x04;
                self.cycles += 2;
                2
            }
            0xB8 => {
                // CLV
                self.status &= !0x40;
                self.cycles += 2;
                2
            }
            0xD8 => {
                // CLD
                self.status &= !0x08;
                self.cycles += 2;
                2
            }
            0xF8 => {
                // SED
                self.status |= 0x08;
                self.cycles += 2;
                2
            }
            0xEA => {
                // NOP
                self.cycles += 2;
                2
            }
            0xA9 => {
                // LDA immediate
                let val = self.fetch_u8();
                self.a = val;
                self.set_zero_and_negative(self.a);
                self.cycles += 2;
                2
            }
            0xA2 => {
                // LDX immediate
                let val = self.fetch_u8();
                self.x = val;
                self.set_zero_and_negative(self.x);
                self.cycles += 2;
                2
            }
            0xA6 => {
                // LDX zero page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                self.x = val;
                self.set_zero_and_negative(self.x);
                self.cycles += 3;
                3
            }
            0xB6 => {
                // LDX zero page,Y
                let addr = self.addr_zero_page_y();
                let val = self.read(addr);
                self.x = val;
                self.set_zero_and_negative(self.x);
                self.cycles += 4;
                4
            }
            0xAE => {
                // LDX absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                self.x = val;
                self.set_zero_and_negative(self.x);
                self.cycles += 4;
                4
            }
            0xBE => {
                // LDX absolute,Y
                let (addr, page_crossed) = self.addr_absolute_y_page();
                let val = self.read(addr);
                self.x = val;
                self.set_zero_and_negative(self.x);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0xA0 => {
                // LDY immediate
                let val = self.fetch_u8();
                self.y = val;
                self.set_zero_and_negative(self.y);
                self.cycles += 2;
                2
            }
            0xA4 => {
                // LDY zero page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                self.y = val;
                self.set_zero_and_negative(self.y);
                self.cycles += 3;
                3
            }
            0xB4 => {
                // LDY zero page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                self.y = val;
                self.set_zero_and_negative(self.y);
                self.cycles += 4;
                4
            }
            0xAC => {
                // LDY absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                self.y = val;
                self.set_zero_and_negative(self.y);
                self.cycles += 4;
                4
            }
            0xBC => {
                // LDY absolute,X
                let (addr, page_crossed) = self.addr_absolute_x_page();
                let val = self.read(addr);
                self.y = val;
                self.set_zero_and_negative(self.y);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0x69 => {
                // ADC immediate
                let val = self.fetch_u8();
                self.adc(val);
                self.cycles += 2;
                2
            }
            0x29 | 0x25 | 0x2D | 0x21 | 0x31 | 0x35 | 0x39 => {
                // AND variants: immediate/zero/abs/(ind,X)/(ind),Y/zero,X/abs,Y
                if op == 0x29 {
                    let val = self.fetch_u8();
                    self.a &= val;
                    self.set_zero_and_negative(self.a);
                    self.cycles += 2;
                    2
                } else {
                    let (val, page_crossed) = match op {
                        0x25 => {
                            let zp = self.fetch_u8() as u16;
                            (self.read(zp), false)
                        }
                        0x2D => {
                            let a = self.fetch_u16();
                            (self.read(a), false)
                        }
                        0x21 => {
                            let a = self.addr_indirect_x();
                            (self.read(a), false)
                        }
                        0x31 => {
                            let (a, crossed) = self.addr_indirect_y_page();
                            (self.read(a), crossed)
                        }
                        0x35 => {
                            let a = self.addr_zero_page_x();
                            (self.read(a), false)
                        }
                        0x39 => {
                            let (a, crossed) = self.addr_absolute_y_page();
                            (self.read(a), crossed)
                        }
                        _ => (0, false),
                    };
                    self.a &= val;
                    self.set_zero_and_negative(self.a);
                    let cycles = if page_crossed { 5 } else { 4 };
                    self.cycles += cycles as u64;
                    cycles
                }
            }
            0x3D => {
                // AND absolute,X
                let (addr, page_crossed) = self.addr_absolute_x_page();
                let val = self.read(addr);
                self.a &= val;
                self.set_zero_and_negative(self.a);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0x09 | 0x05 | 0x0D | 0x01 | 0x11 | 0x15 | 0x19 | 0x1D => {
                // ORA variants
                if op == 0x09 {
                    let val = self.fetch_u8();
                    self.a |= val;
                    self.set_zero_and_negative(self.a);
                    self.cycles += 2;
                    2
                } else {
                    let (val, page_crossed) = match op {
                        0x05 => {
                            let zp = self.fetch_u8() as u16;
                            (self.read(zp), false)
                        }
                        0x0D => {
                            let a = self.fetch_u16();
                            (self.read(a), false)
                        }
                        0x01 => {
                            let a = self.addr_indirect_x();
                            (self.read(a), false)
                        }
                        0x11 => {
                            let (a, crossed) = self.addr_indirect_y_page();
                            (self.read(a), crossed)
                        }
                        0x15 => {
                            let a = self.addr_zero_page_x();
                            (self.read(a), false)
                        }
                        0x19 => {
                            let (a, crossed) = self.addr_absolute_y_page();
                            (self.read(a), crossed)
                        }
                        0x1D => {
                            let (a, crossed) = self.addr_absolute_x_page();
                            (self.read(a), crossed)
                        }
                        _ => (0, false),
                    };
                    self.a |= val;
                    self.set_zero_and_negative(self.a);
                    let cycles = if page_crossed { 5 } else { 4 };
                    self.cycles += cycles as u64;
                    cycles
                }
            }
            0x49 | 0x45 | 0x4D | 0x41 | 0x51 | 0x55 | 0x59 | 0x5D => {
                // EOR variants
                if op == 0x49 {
                    let val = self.fetch_u8();
                    self.a ^= val;
                    self.set_zero_and_negative(self.a);
                    self.cycles += 2;
                    2
                } else {
                    let (val, page_crossed) = match op {
                        0x45 => {
                            let zp = self.fetch_u8() as u16;
                            (self.read(zp), false)
                        }
                        0x4D => {
                            let a = self.fetch_u16();
                            (self.read(a), false)
                        }
                        0x41 => {
                            let a = self.addr_indirect_x();
                            (self.read(a), false)
                        }
                        0x51 => {
                            let (a, crossed) = self.addr_indirect_y_page();
                            (self.read(a), crossed)
                        }
                        0x55 => {
                            let a = self.addr_zero_page_x();
                            (self.read(a), false)
                        }
                        0x59 => {
                            let (a, crossed) = self.addr_absolute_y_page();
                            (self.read(a), crossed)
                        }
                        0x5D => {
                            let (a, crossed) = self.addr_absolute_x_page();
                            (self.read(a), crossed)
                        }
                        _ => (0, false),
                    };
                    self.a ^= val;
                    self.set_zero_and_negative(self.a);
                    let cycles = if page_crossed { 5 } else { 4 };
                    self.cycles += cycles as u64;
                    cycles
                }
            }
            0xC9 | 0xC5 | 0xCD | 0xC1 | 0xD1 | 0xD5 | 0xD9 | 0xDD => {
                // CMP variants (A - M) - all addressing modes
                let (val, page_crossed) = match op {
                    0xC9 => (self.fetch_u8(), false),
                    0xC5 => {
                        let zp = self.fetch_u8() as u16;
                        (self.read(zp), false)
                    }
                    0xCD => {
                        let a = self.fetch_u16();
                        (self.read(a), false)
                    }
                    0xC1 => {
                        let a = self.addr_indirect_x();
                        (self.read(a), false)
                    }
                    0xD1 => {
                        let (a, crossed) = self.addr_indirect_y_page();
                        (self.read(a), crossed)
                    }
                    0xD5 => {
                        // CMP zp,X
                        let a = self.addr_zero_page_x();
                        (self.read(a), false)
                    }
                    0xD9 => {
                        // CMP abs,Y
                        let (a, crossed) = self.addr_absolute_y_page();
                        (self.read(a), crossed)
                    }
                    0xDD => {
                        // CMP abs,X
                        let (a, crossed) = self.addr_absolute_x_page();
                        (self.read(a), crossed)
                    }
                    _ => (0, false),
                };
                let res = (self.a as i16).wrapping_sub(val as i16) as u8;
                // carry set if A >= M
                if (self.a as u16) >= (val as u16) {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.set_zero_and_negative(res);
                let cycles = if op == 0xC9 {
                    2
                } else if page_crossed {
                    5
                } else {
                    4
                };
                self.cycles += cycles as u64;
                cycles
            }
            0x24 | 0x2C => {
                // BIT zp/abs
                let val = if op == 0x24 {
                    let zp = self.fetch_u8() as u16;
                    self.read(zp)
                } else {
                    let a = self.fetch_u16();
                    self.read(a)
                };
                let res = self.a & val;
                if res == 0 {
                    self.status |= 0x02
                } else {
                    self.status &= !0x02
                }
                // set V to bit 6 of M, N to bit 7
                if (val & 0x40) != 0 {
                    self.status |= 0x40
                } else {
                    self.status &= !0x40
                }
                if (val & 0x80) != 0 {
                    self.status |= 0x80
                } else {
                    self.status &= !0x80
                }
                self.cycles += if op == 0x24 { 3 } else { 4 };
                if op == 0x24 {
                    3
                } else {
                    4
                }
            }
            0x0A => {
                // ASL accumulator
                let old = self.a;
                let carry = (old & 0x80) != 0;
                let res = old << 1;
                self.a = res;
                if carry {
                    self.status |= 0x01
                } else {
                    self.status &= !0x01
                }
                self.set_zero_and_negative(self.a);
                self.cycles += 2;
                2
            }
            0x06 | 0x0E | 0x16 | 0x1E => {
                // ASL zp / abs / zp,X / abs,X
                let addr = match op {
                    0x06 => self.fetch_u8() as u16,
                    0x0E => self.fetch_u16(),
                    0x16 => self.addr_zero_page_x(),
                    0x1E => self.addr_absolute_x(),
                    _ => 0,
                };
                let old = self.read(addr);
                let carry = (old & 0x80) != 0;
                let res = old << 1;
                self.write(addr, res);
                if carry {
                    self.status |= 0x01
                } else {
                    self.status &= !0x01
                }
                self.set_zero_and_negative(res);
                let cycles = match op {
                    0x06 => 5,
                    0x0E => 6,
                    0x16 => 6,
                    0x1E => 7,
                    _ => 5,
                };
                self.cycles += cycles as u64;
                cycles
            }
            0x4A => {
                // LSR accumulator
                let old = self.a;
                let carry = (old & 0x01) != 0;
                let res = old >> 1;
                self.a = res;
                if carry {
                    self.status |= 0x01
                } else {
                    self.status &= !0x01
                }
                self.set_zero_and_negative(self.a);
                self.cycles += 2;
                2
            }
            0x2A | 0x26 | 0x2E | 0x36 | 0x3E => {
                // ROL accumulator / ROL zp / ROL abs / ROL zp,X / ROL abs,X
                if op == 0x2A {
                    let old = self.a;
                    let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                    let carry_out = (old & 0x80) != 0;
                    let res = (old << 1) | carry_in;
                    self.a = res;
                    if carry_out {
                        self.status |= 0x01
                    } else {
                        self.status &= !0x01
                    }
                    self.set_zero_and_negative(self.a);
                    self.cycles += 2;
                    2
                } else {
                    let addr = match op {
                        0x26 => self.fetch_u8() as u16,
                        0x2E => self.fetch_u16(),
                        0x36 => self.addr_zero_page_x(),
                        0x3E => self.addr_absolute_x(),
                        _ => 0,
                    };
                    let old = self.read(addr);
                    let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                    let carry_out = (old & 0x80) != 0;
                    let res = (old << 1) | carry_in;
                    self.write(addr, res);
                    if carry_out {
                        self.status |= 0x01
                    } else {
                        self.status &= !0x01
                    }
                    self.set_zero_and_negative(res);
                    let cycles = match op {
                        0x26 => 5,
                        0x2E => 6,
                        0x36 => 6,
                        0x3E => 7,
                        _ => 5,
                    };
                    self.cycles += cycles as u64;
                    cycles
                }
            }
            0x6A | 0x66 | 0x6E | 0x76 | 0x7E => {
                // ROR accumulator / ROR zp / ROR abs / ROR zp,X / ROR abs,X
                if op == 0x6A {
                    let old = self.a;
                    let carry_in = if (self.status & 0x01) != 0 { 0x80 } else { 0 };
                    let carry_out = (old & 0x01) != 0;
                    let res = (old >> 1) | carry_in;
                    self.a = res;
                    if carry_out {
                        self.status |= 0x01
                    } else {
                        self.status &= !0x01
                    }
                    self.set_zero_and_negative(self.a);
                    self.cycles += 2;
                    2
                } else {
                    let addr = match op {
                        0x66 => self.fetch_u8() as u16,
                        0x6E => self.fetch_u16(),
                        0x76 => self.addr_zero_page_x(),
                        0x7E => self.addr_absolute_x(),
                        _ => 0,
                    };
                    let old = self.read(addr);
                    let carry_in = if (self.status & 0x01) != 0 { 0x80 } else { 0 };
                    let carry_out = (old & 0x01) != 0;
                    let res = (old >> 1) | carry_in;
                    self.write(addr, res);
                    if carry_out {
                        self.status |= 0x01
                    } else {
                        self.status &= !0x01
                    }
                    self.set_zero_and_negative(res);
                    let cycles = match op {
                        0x66 => 5,
                        0x6E => 6,
                        0x76 => 6,
                        0x7E => 7,
                        _ => 5,
                    };
                    self.cycles += cycles as u64;
                    cycles
                }
            }
            0xE9 | 0xE5 | 0xED | 0xE1 | 0xF1 | 0xF5 | 0xF9 | 0xFD => {
                // SBC variants (immediate, zp, abs, (ind,X), (ind),Y, zp,X, abs,Y, abs,X)
                // Implement using ADC on one's complement: A = A - M - (1 - C)
                let (m, page_crossed) = match op {
                    0xE9 => (self.fetch_u8(), false),
                    0xE5 => {
                        let zp = self.fetch_u8() as u16;
                        (self.read(zp), false)
                    }
                    0xED => {
                        let a = self.fetch_u16();
                        (self.read(a), false)
                    }
                    0xE1 => {
                        let a = self.addr_indirect_x();
                        (self.read(a), false)
                    }
                    0xF1 => {
                        let (a, crossed) = self.addr_indirect_y_page();
                        (self.read(a), crossed)
                    }
                    0xF5 => {
                        let a = self.addr_zero_page_x();
                        (self.read(a), false)
                    }
                    0xF9 => {
                        let (a, crossed) = self.addr_absolute_y_page();
                        (self.read(a), crossed)
                    }
                    0xFD => {
                        let (a, crossed) = self.addr_absolute_x_page();
                        (self.read(a), crossed)
                    }
                    _ => (0, false),
                };
                self.sbc(m);
                let base_cycles = match op {
                    0xE9 => 2, // immediate
                    0xE5 => 3, // zero page
                    0xED => 4, // absolute
                    0xE1 => 6, // (indirect,X)
                    0xF1 => 5, // (indirect),Y
                    0xF5 => 4, // zero page,X
                    0xF9 => 4, // absolute,Y
                    0xFD => 4, // absolute,X
                    _ => 2,
                };
                let cycles = if page_crossed {
                    base_cycles + 1
                } else {
                    base_cycles
                };
                self.cycles += cycles as u64;
                cycles
            }
            0xE0 | 0xE4 | 0xEC => {
                // CPX immediate/zp/abs
                let val = if op == 0xE0 {
                    self.fetch_u8()
                } else if op == 0xE4 {
                    let zp = self.fetch_u8() as u16;
                    self.read(zp)
                } else {
                    let a = self.fetch_u16();
                    self.read(a)
                };
                let res = self.x.wrapping_sub(val);
                if (self.x as u16) >= (val as u16) {
                    self.status |= 0x01
                } else {
                    self.status &= !0x01
                }
                self.set_zero_and_negative(res);
                self.cycles += if op == 0xE0 {
                    2
                } else if op == 0xE4 {
                    3
                } else {
                    4
                };
                if op == 0xE0 {
                    2
                } else if op == 0xE4 {
                    3
                } else {
                    4
                }
            }
            0xC0 | 0xC4 | 0xCC => {
                // CPY immediate/zp/abs
                let val = if op == 0xC0 {
                    self.fetch_u8()
                } else if op == 0xC4 {
                    let zp = self.fetch_u8() as u16;
                    self.read(zp)
                } else {
                    let a = self.fetch_u16();
                    self.read(a)
                };
                let res = self.y.wrapping_sub(val);
                if (self.y as u16) >= (val as u16) {
                    self.status |= 0x01
                } else {
                    self.status &= !0x01
                }
                self.set_zero_and_negative(res);
                self.cycles += if op == 0xC0 {
                    2
                } else if op == 0xC4 {
                    3
                } else {
                    4
                };
                if op == 0xC0 {
                    2
                } else if op == 0xC4 {
                    3
                } else {
                    4
                }
            }

            0xC6 | 0xD6 | 0xCE | 0xDE => {
                // DEC zp / DEC zp,X / DEC abs / DEC abs,X
                let addr = match op {
                    0xC6 => self.fetch_u8() as u16,
                    0xD6 => self.addr_zero_page_x(),
                    0xCE => self.fetch_u16(),
                    0xDE => self.addr_absolute_x(),
                    _ => 0,
                };
                let v = self.read(addr).wrapping_sub(1);
                self.write(addr, v);
                self.set_zero_and_negative(v);
                let used = match op {
                    0xC6 => 5,
                    0xD6 => 6,
                    0xCE => 6,
                    0xDE => 7,
                    _ => 5,
                };
                self.cycles += used as u64;
                used
            }

            0xE6 | 0xF6 | 0xEE | 0xFE => {
                // INC zp / INC zp,X / INC abs / INC abs,X
                let addr = match op {
                    0xE6 => self.fetch_u8() as u16,
                    0xF6 => self.addr_zero_page_x(),
                    0xEE => self.fetch_u16(),
                    0xFE => self.addr_absolute_x(),
                    _ => 0,
                };
                let v = self.read(addr).wrapping_add(1);
                self.write(addr, v);
                self.set_zero_and_negative(v);
                let used = match op {
                    0xE6 => 5,
                    0xF6 => 6,
                    0xEE => 6,
                    0xFE => 7,
                    _ => 5,
                };
                self.cycles += used as u64;
                used
            }
            0x90 | 0xB0 | 0x70 | 0x50 | 0x10 | 0x30 | 0xD0 | 0xF0 => {
                // Branches: BCC(0x90), BCS(0xB0), BMI(0x30), BPL(0x10), BVC(0x50), BVS(0x70), BNE(0xD0), BEQ(0xF0)
                let offset = self.fetch_u8() as i8;
                if matches!(op, 0x50 | 0x70) && self.memory.take_overflow_edge() {
                    self.status |= 0x40;
                }
                let cond = match op {
                    0x90 => (self.status & 0x01) == 0, // BCC
                    0xB0 => (self.status & 0x01) != 0, // BCS
                    0x30 => (self.status & 0x80) != 0, // BMI
                    0x10 => (self.status & 0x80) == 0, // BPL
                    0x50 => (self.status & 0x40) == 0, // BVC
                    0x70 => (self.status & 0x40) != 0, // BVS
                    0xD0 => (self.status & 0x02) == 0, // BNE
                    0xF0 => (self.status & 0x02) != 0, // BEQ
                    _ => false,
                };
                if cond {
                    let old_pc = self.pc;
                    let rel = offset as i16 as i32;
                    self.pc = ((self.pc as i32).wrapping_add(rel)) as u16;
                    // Branch taken: 3 cycles, +1 if page boundary crossed
                    let page_crossed = (old_pc & 0xFF00) != (self.pc & 0xFF00);
                    self.idle_read(old_pc);
                    if page_crossed {
                        self.idle_read((old_pc & 0xFF00) | (self.pc & 0x00FF));
                    }
                    let cycles = if page_crossed { 4 } else { 3 };
                    self.cycles += cycles as u64;
                    cycles
                } else {
                    self.cycles += 2;
                    2
                }
            }
            0x46 | 0x4E | 0x56 | 0x5E => {
                // LSR zp / abs / zp,X / abs,X
                let addr = match op {
                    0x46 => self.fetch_u8() as u16,
                    0x4E => self.fetch_u16(),
                    0x56 => self.addr_zero_page_x(),
                    0x5E => self.addr_absolute_x(),
                    _ => 0,
                };
                let old = self.read(addr);
                let carry = (old & 0x01) != 0;
                let res = old >> 1;
                self.write(addr, res);
                if carry {
                    self.status |= 0x01
                } else {
                    self.status &= !0x01
                }
                self.set_zero_and_negative(res);
                let cycles = match op {
                    0x46 => 5,
                    0x4E => 6,
                    0x56 => 6,
                    0x5E => 7,
                    _ => 5,
                };
                self.cycles += cycles as u64;
                cycles
            }
            0xA5 => {
                // LDA zero page
                let zp = self.fetch_u8() as u16;
                let val = self.read(zp);
                self.a = val;
                self.set_zero_and_negative(self.a);
                self.cycles += 3;
                3
            }
            0xB5 => {
                // LDA zero page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                self.a = val;
                self.set_zero_and_negative(self.a);
                self.cycles += 4;
                4
            }
            0x65 => {
                // ADC zero page
                let zp = self.fetch_u8() as u16;
                let val = self.read(zp);
                self.adc(val);
                self.cycles += 3;
                3
            }
            0xAD => {
                // LDA absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                self.a = val;
                self.set_zero_and_negative(self.a);
                self.cycles += 4;
                4
            }
            0xBD => {
                // LDA absolute,X
                let (addr, page_crossed) = self.addr_absolute_x_page();
                let val = self.read(addr);
                self.a = val;
                self.set_zero_and_negative(self.a);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0xB9 => {
                // LDA absolute,Y
                let (addr, page_crossed) = self.addr_absolute_y_page();
                let val = self.read(addr);
                self.a = val;
                self.set_zero_and_negative(self.a);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0xA1 => {
                // LDA (indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                self.a = val;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0xB1 => {
                // LDA (indirect),Y
                let (addr, page_crossed) = self.addr_indirect_y_page();
                let val = self.read(addr);
                self.a = val;
                self.set_zero_and_negative(self.a);
                let cycles = if page_crossed { 6 } else { 5 };
                self.cycles += cycles as u64;
                cycles
            }
            0x6D => {
                // ADC absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                self.adc(val);
                self.cycles += 4;
                4
            }
            0x75 => {
                // ADC zero page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                self.adc(val);
                self.cycles += 4;
                4
            }
            0x7D => {
                // ADC absolute,X
                let (addr, page_crossed) = self.addr_absolute_x_page();
                let val = self.read(addr);
                self.adc(val);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0x79 => {
                // ADC absolute,Y
                let (addr, page_crossed) = self.addr_absolute_y_page();
                let val = self.read(addr);
                self.adc(val);
                let cycles = if page_crossed { 5 } else { 4 };
                self.cycles += cycles as u64;
                cycles
            }
            0x61 => {
                // ADC (indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                self.adc(val);
                self.cycles += 6;
                6
            }
            0x71 => {
                // ADC (indirect),Y
                let (addr, page_crossed) = self.addr_indirect_y_page();
                let val = self.read(addr);
                self.adc(val);
                let cycles = if page_crossed { 6 } else { 5 };
                self.cycles += cycles as u64;
                cycles
            }
            0x85 => {
                // STA zero page
                let zp = self.fetch_u8() as u16;
                self.write(zp, self.a);
                self.cycles += 3;
                3
            }
            0x86 => {
                // STX zero page
                let zp = self.fetch_u8() as u16;
                self.write(zp, self.x);
                self.cycles += 3;
                3
            }
            0x84 => {
                // STY zero page
                let zp = self.fetch_u8() as u16;
                self.write(zp, self.y);
                self.cycles += 3;
                3
            }
            0x8D => {
                // STA absolute
                let addr = self.fetch_u16();
                self.write(addr, self.a);
                self.cycles += 4;
                4
            }
            0x8E => {
                // STX absolute
                let addr = self.fetch_u16();
                self.write(addr, self.x);
                self.cycles += 4;
                4
            }
            0x8C => {
                // STY absolute
                let addr = self.fetch_u16();
                self.write(addr, self.y);
                self.cycles += 4;
                4
            }
            0x95 => {
                // STA zero page,X
                let addr = self.addr_zero_page_x();
                self.write(addr, self.a);
                self.cycles += 4;
                4
            }
            0x96 => {
                // STX zero page,Y
                let zp = self.addr_zero_page_y();
                self.write(zp, self.x);
                self.cycles += 4;
                4
            }
            0x94 => {
                // STY zero page,X
                let addr = self.addr_zero_page_x();
                self.write(addr, self.y);
                self.cycles += 4;
                4
            }
            0x9D => {
                // STA absolute,X
                let addr = self.addr_absolute_x();
                self.write(addr, self.a);
                self.cycles += 5;
                5
            }
            0x99 => {
                // STA absolute,Y
                let addr = self.addr_absolute_y();
                self.write(addr, self.a);
                self.cycles += 5;
                5
            }
            0x81 => {
                // STA (indirect,X)
                let addr = self.addr_indirect_x();
                self.write(addr, self.a);
                self.cycles += 6;
                6
            }
            0x91 => {
                // STA (indirect),Y
                let addr = self.addr_indirect_y();
                self.write(addr, self.a);
                self.cycles += 6;
                6
            }
            0xAA => {
                // TAX
                self.x = self.a;
                self.set_zero_and_negative(self.x);
                self.cycles += 2;
                2
            }
            0xA8 => {
                // TAY
                self.y = self.a;
                self.set_zero_and_negative(self.y);
                self.cycles += 2;
                2
            }
            0x8A => {
                // TXA
                self.a = self.x;
                self.set_zero_and_negative(self.a);
                self.cycles += 2;
                2
            }
            0x98 => {
                // TYA
                self.a = self.y;
                self.set_zero_and_negative(self.a);
                self.cycles += 2;
                2
            }
            0x9A => {
                // TXS
                self.sp = self.x;
                self.cycles += 2;
                2
            }
            0xBA => {
                // TSX
                self.x = self.sp;
                self.set_zero_and_negative(self.x);
                self.cycles += 2;
                2
            }
            0xE8 => {
                // INX
                self.x = self.x.wrapping_add(1);
                self.set_zero_and_negative(self.x);
                self.cycles += 2;
                2
            }
            0xC8 => {
                // INY
                self.y = self.y.wrapping_add(1);
                self.set_zero_and_negative(self.y);
                self.cycles += 2;
                2
            }
            0xCA => {
                // DEX
                self.x = self.x.wrapping_sub(1);
                self.set_zero_and_negative(self.x);
                self.cycles += 2;
                2
            }
            0x88 => {
                // DEY
                self.y = self.y.wrapping_sub(1);
                self.set_zero_and_negative(self.y);
                self.cycles += 2;
                2
            }
            0x4C => {
                // JMP absolute
                let addr = self.fetch_u16();
                self.pc = addr;
                self.cycles += 3;
                3
            }
            0x6C => {
                // JMP indirect (with 6502 page-wrapping bug)
                let ptr = self.fetch_u16();
                let addr = self.read_indirect_u16_bug(ptr);
                self.pc = addr;
                self.cycles += 5;
                5
            }

            0x48 => {
                // PHA
                self.push_u8(self.a);
                self.cycles += 3;
                3
            }
            0x68 => {
                // PLA
                self.idle_stack();
                let v = self.pop_u8();
                self.a = v;
                self.set_zero_and_negative(self.a);
                self.cycles += 4;
                4
            }
            0x20 => {
                // JSR absolute
                if M::CYCLE_EXACT {
                    // The high byte is fetched after the return address (the
                    // address of that byte) has been pushed.
                    let lo = self.fetch_u8() as u16;
                    self.idle_stack();
                    self.push_u16(self.pc);
                    let hi = self.fetch_u8() as u16;
                    self.pc = (hi << 8) | lo;
                } else {
                    let addr = self.fetch_u16();
                    let ret = self.pc.wrapping_sub(1);
                    self.push_u16(ret);
                    self.pc = addr;
                }
                self.cycles += 6;
                6
            }
            0x60 => {
                // RTS
                self.idle_stack();
                let ret = self.pop_u16();
                self.idle_read(ret);
                self.pc = ret.wrapping_add(1);
                self.cycles += 6;
                6
            }
            0x40 => {
                // RTI
                self.idle_stack();
                let mut s = self.pop_u8();
                s |= 0x20; // bit 5 always set
                s &= !0x10; // B flag not stored by interrupts
                self.status = s;
                self.pc = self.pop_u16();
                self.in_nmi = false;
                self.cycles += 6;
                6
            }
            0x00 => {
                // BRK
                // BRK is treated as a 2-byte instruction; PC is incremented by one extra
                // before pushing.
                let pc_to_push = self.pc.wrapping_add(1);
                let brk_pc = self.pc.wrapping_sub(1);
                log(LogCategory::CPU, LogLevel::Debug, || {
                    format!(
                        "CPU: BRK executed at PC={:04X}, pushing {:04X}, status={:02X}",
                        brk_pc, pc_to_push, self.status
                    )
                });
                self.push_u16(pc_to_push);

                let mut s = self.status;
                s |= 0x10; // set B when pushed by BRK
                s |= 0x20; // bit 5 always set
                self.push_u8(s);

                self.status |= 0x04; // set I
                self.pc = self.read_u16(0xFFFE);
                log(LogCategory::CPU, LogLevel::Debug, || {
                    format!("CPU: BRK jumped to {:04X}", self.pc)
                });
                self.cycles += 7;
                7
            }

            // ===== ILLEGAL/UNDOCUMENTED OPCODES =====
            // These are unofficial 6502 opcodes used by some NES games
            // Reference: https://www.nesdev.org/wiki/CPU_unofficial_opcodes

            // LAX - Load A and X with memory value
            // Equivalent to: LDA + LDX (load both registers simultaneously)
            0xA7 => {
                // LAX Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                self.a = val;
                self.x = val;
                self.set_zero_and_negative(val);
                self.cycles += 3;
                3
            }
            0xB7 => {
                // LAX Zero Page,Y
                let addr = self.addr_zero_page_y();
                let val = self.read(addr);
                self.a = val;
                self.x = val;
                self.set_zero_and_negative(val);
                self.cycles += 4;
                4
            }
            0xAF => {
                // LAX Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                self.a = val;
                self.x = val;
                self.set_zero_and_negative(val);
                self.cycles += 4;
                4
            }
            0xBF => {
                // LAX Absolute,Y
                let (addr, _) = self.addr_absolute_y_page();
                let val = self.read(addr);
                self.a = val;
                self.x = val;
                self.set_zero_and_negative(val);
                self.cycles += 4;
                4
            }
            0xA3 => {
                // LAX (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                self.a = val;
                self.x = val;
                self.set_zero_and_negative(val);
                self.cycles += 6;
                6
            }
            0xB3 => {
                // LAX (Indirect),Y
                let (addr, _) = self.addr_indirect_y_page();
                let val = self.read(addr);
                self.a = val;
                self.x = val;
                self.set_zero_and_negative(val);
                self.cycles += 5;
                5
            }

            // SAX - Store A AND X
            // Stores A & X (bitwise AND) into memory
            0x87 => {
                // SAX Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.a & self.x;
                self.write(addr, val);
                self.cycles += 3;
                3
            }
            0x97 => {
                // SAX Zero Page,Y
                let addr = self.addr_zero_page_y();
                let val = self.a & self.x;
                self.write(addr, val);
                self.cycles += 4;
                4
            }
            0x8F => {
                // SAX Absolute
                let addr = self.fetch_u16();
                let val = self.a & self.x;
                self.write(addr, val);
                self.cycles += 4;
                4
            }
            0x83 => {
                // SAX (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.a & self.x;
                self.write(addr, val);
                self.cycles += 6;
                6
            }

            // DCP - DEC then CMP
            // Decrements memory then compares with A
            0xC7 => {
                // DCP Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                // CMP logic
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01; // C
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 5;
                5
            }
            0xD7 => {
                // DCP Zero Page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 6;
                6
            }
            0xCF => {
                // DCP Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 6;
                6
            }
            0xDF => {
                // DCP Absolute,X
                let addr = self.addr_absolute_x();
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 7;
                7
            }
            0xDB => {
                // DCP Absolute,Y
                let addr = self.addr_absolute_y();
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 7;
                7
            }
            0xC3 => {
                // DCP (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 8;
                8
            }
            0xD3 => {
                // DCP (Indirect),Y
                let addr = self.addr_indirect_y();
                let val = self.read(addr).wrapping_sub(1);
                self.write(addr, val);
                let result = self.a.wrapping_sub(val);
                self.set_zero_and_negative(result);
                if self.a >= val {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.cycles += 8;
                8
            }

            // ISC/ISB - INC then SBC
            // Increments memory then subtracts from A with carry
            0xE7 => {
                // ISC Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 5;
                5
            }
            0xF7 => {
                // ISC Zero Page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 6;
                6
            }
            0xEF => {
                // ISC Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 6;
                6
            }
            0xFF => {
                // ISC Absolute,X
                let addr = self.addr_absolute_x();
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 7;
                7
            }
            0xFB => {
                // ISC Absolute,Y
                let addr = self.addr_absolute_y();
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 7;
                7
            }
            0xE3 => {
                // ISC (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 8;
                8
            }
            0xF3 => {
                // ISC (Indirect),Y
                let addr = self.addr_indirect_y();
                let val = self.read(addr).wrapping_add(1);
                self.write(addr, val);
                self.sbc(val);
                self.cycles += 8;
                8
            }

            // SLO - ASL then ORA
            // Shifts memory left then ORs with A
            0x07 => {
                // SLO Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01; // C
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 5;
                5
            }
            0x17 => {
                // SLO Zero Page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0x0F => {
                // SLO Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0x1F => {
                // SLO Absolute,X
                let addr = self.addr_absolute_x();
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 7;
                7
            }
            0x1B => {
                // SLO Absolute,Y
                let addr = self.addr_absolute_y();
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 7;
                7
            }
            0x03 => {
                // SLO (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 8;
                8
            }
            0x13 => {
                // SLO (Indirect),Y
                let addr = self.addr_indirect_y();
                let val = self.read(addr);
                let result = val << 1;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a |= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 8;
                8
            }

            // RLA - ROL then AND
            // Rotates memory left then ANDs with A
            0x27 => {
                // RLA Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 5;
                5
            }
            0x37 => {
                // RLA Zero Page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0x2F => {
                // RLA Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0x3F => {
                // RLA Absolute,X
                let addr = self.addr_absolute_x();
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 7;
                7
            }
            0x3B => {
                // RLA Absolute,Y
                let addr = self.addr_absolute_y();
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 7;
                7
            }
            0x23 => {
                // RLA (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 8;
                8
            }
            0x33 => {
                // RLA (Indirect),Y
                let addr = self.addr_indirect_y();
                let val = self.read(addr);
                let carry_in = if (self.status & 0x01) != 0 { 1 } else { 0 };
                let result = (val << 1) | carry_in;
                self.write(addr, result);
                if (val & 0x80) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a &= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 8;
                8
            }

            // SRE - LSR then EOR
            // Shifts memory right then EORs with A
            0x47 => {
                // SRE Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 5;
                5
            }
            0x57 => {
                // SRE Zero Page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0x4F => {
                // SRE Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 6;
                6
            }
            0x5F => {
                // SRE Absolute,X
                let addr = self.addr_absolute_x();
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 7;
                7
            }
            0x5B => {
                // SRE Absolute,Y
                let addr = self.addr_absolute_y();
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 7;
                7
            }
            0x43 => {
                // SRE (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 8;
                8
            }
            0x53 => {
                // SRE (Indirect),Y
                let addr = self.addr_indirect_y();
                let val = self.read(addr);
                let result = val >> 1;
                self.write(addr, result);
                if (val & 0x01) != 0 {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.a ^= result;
                self.set_zero_and_negative(self.a);
                self.cycles += 8;
                8
            }

            // RRA - ROR then ADC
            // Rotates memory right then adds to A with carry
            0x67 => {
                // RRA Zero Page
                let addr = self.fetch_u8() as u16;
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                // Set carry for ADC operation based on ROR result
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 5;
                5
            }
            0x77 => {
                // RRA Zero Page,X
                let addr = self.addr_zero_page_x();
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 6;
                6
            }
            0x6F => {
                // RRA Absolute
                let addr = self.fetch_u16();
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 6;
                6
            }
            0x7F => {
                // RRA Absolute,X
                let addr = self.addr_absolute_x();
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 7;
                7
            }
            0x7B => {
                // RRA Absolute,Y
                let addr = self.addr_absolute_y();
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 7;
                7
            }
            0x63 => {
                // RRA (Indirect,X)
                let addr = self.addr_indirect_x();
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 8;
                8
            }
            0x73 => {
                // RRA (Indirect),Y
                let addr = self.addr_indirect_y();
                let val = self.read(addr);
                let old_carry = (self.status & 0x01) != 0;
                let new_carry_from_ror = (val & 0x01) != 0;
                let carry_in = if old_carry { 0x80 } else { 0 };
                let result = (val >> 1) | carry_in;
                self.write(addr, result);
                if new_carry_from_ror {
                    self.status |= 0x01;
                } else {
                    self.status &= !0x01;
                }
                self.adc(result);
                self.cycles += 8;
                8
            }

            // ---- Unofficial immediate-mode opcodes ----
            0xEB => {
                // SBC #imm (alias of $E9)
                let m = self.fetch_u8();
                self.sbc(m);
                2
            }
            0x0B | 0x2B => {
                // ANC #imm: AND, then C = N
                let m = self.fetch_u8();
                self.a &= m;
                self.set_zero_and_negative(self.a);
                self.set_carry(self.a & 0x80 != 0);
                2
            }
            0x4B => {
                // ALR #imm: AND then LSR A
                let m = self.fetch_u8();
                let v = self.a & m;
                self.set_carry(v & 1 != 0);
                self.a = v >> 1;
                self.set_zero_and_negative(self.a);
                2
            }
            0x6B => {
                // ARR #imm: AND then ROR A, with C = bit 6, V = bit 6 ^ bit 5
                let m = self.fetch_u8();
                let v = self.a & m;
                let c_in = (self.status & 0x01) << 7;
                self.a = (v >> 1) | c_in;
                self.set_zero_and_negative(self.a);
                let b6 = (self.a >> 6) & 1;
                let b5 = (self.a >> 5) & 1;
                if M::DECIMAL_MODE && (self.status & 0x08) != 0 {
                    // Decimal mode adjusts each digit of the AND result
                    if (v & 0x0F) + (v & 0x01) > 5 {
                        self.a = (self.a & 0xF0) | ((self.a + 6) & 0x0F);
                    }
                    let fix = (v as u16 & 0xF0) + (v as u16 & 0x10) > 0x50;
                    if fix {
                        self.a = self.a.wrapping_add(0x60);
                    }
                    self.set_carry(fix);
                } else {
                    self.set_carry(b6 != 0);
                }
                if (b6 ^ b5) != 0 {
                    self.status |= 0x40;
                } else {
                    self.status &= !0x40;
                }
                2
            }
            0x8B => {
                // XAA/ANE #imm (unstable)
                let m = self.fetch_u8();
                self.a = (self.a | M::ANE_MAGIC) & self.x & m;
                self.set_zero_and_negative(self.a);
                2
            }
            0xAB => {
                // LXA/ATX #imm (unstable): A = X = (A | magic) & imm
                let m = self.fetch_u8() & (self.a | M::LXA_MAGIC);
                self.a = m;
                self.x = m;
                self.set_zero_and_negative(m);
                2
            }
            0xCB => {
                // AXS/SBX #imm: X = (A & X) - imm, C = no borrow
                let m = self.fetch_u8();
                let ax = self.a & self.x;
                self.set_carry(ax >= m);
                self.x = ax.wrapping_sub(m);
                self.set_zero_and_negative(self.x);
                2
            }
            0xBB => {
                // LAS abs,Y: A = X = SP = M & SP
                let (addr, _) = self.addr_absolute_y_page();
                let v = self.read(addr) & self.sp;
                self.a = v;
                self.x = v;
                self.sp = v;
                self.set_zero_and_negative(v);
                4
            }
            // ---- Unofficial "SH*" stores: value & (high byte of base + 1) ----
            0x93 => {
                // SHA (zp),Y
                let zp = self.fetch_u8();
                let lo = self.read(zp as u16) as u16;
                let hi = self.read(zp.wrapping_add(1) as u16) as u16;
                let base = (hi << 8) | lo;
                let v = self.a & self.x;
                self.sh_store(base, self.y, v);
                6
            }
            0x9F => {
                // SHA abs,Y
                let base = self.fetch_u16();
                let v = self.a & self.x;
                self.sh_store(base, self.y, v);
                5
            }
            0x9B => {
                // TAS/SHS abs,Y: SP = A & X, store SP & (H+1)
                let base = self.fetch_u16();
                self.sp = self.a & self.x;
                let v = self.sp;
                self.sh_store(base, self.y, v);
                5
            }
            0x9C => {
                // SHY abs,X
                let base = self.fetch_u16();
                let v = self.y;
                self.sh_store(base, self.x, v);
                5
            }
            0x9E => {
                // SHX abs,Y
                let base = self.fetch_u16();
                let v = self.x;
                self.sh_store(base, self.y, v);
                5
            }
            // Unofficial multi-byte NOPs (DOP/TOP): skip their operand bytes.
            0x04 | 0x44 | 0x64 | 0x14 | 0x34 | 0x54 | 0x74 | 0xD4 | 0xF4 | 0x80 | 0x82 | 0x89
            | 0xC2 | 0xE2 => {
                let a = self.fetch_u8();
                // zero-page forms perform a (harmless) read
                if op & 0x0F == 0x04 {
                    let _ = self.read(a as u16);
                    if op & 0x10 != 0 {
                        self.idle_read(a.wrapping_add(self.x) as u16);
                    }
                }
                2
            }
            0x0C | 0x1C | 0x3C | 0x5C | 0x7C | 0xDC | 0xFC => {
                if M::CYCLE_EXACT {
                    let addr = if op == 0x0C {
                        self.fetch_u16()
                    } else {
                        self.addr_absolute_x_page().0
                    };
                    let _ = self.read(addr);
                } else {
                    let _ = self.fetch_u16();
                }
                4
            }
            0x02 | 0x12 | 0x22 | 0x32 | 0x42 | 0x52 | 0x62 | 0x72 | 0x92 | 0xB2 | 0xD2 | 0xF2
                if M::JAM =>
            {
                self.jammed = true;
                2
            }
            _ => {
                // Unknown opcode: treat as NOP to keep forward progress
                log(LogCategory::Stubs, LogLevel::Info, || {
                    let pc = self.pc.wrapping_sub(1);
                    format!(
                        "UNKNOWN OPCODE: pc=0x{:04X} op=0x{:02X} a=0x{:02X} x=0x{:02X} y=0x{:02X} sp=0x{:02X} p=0x{:02X}",
                        pc, op, self.a, self.x, self.y, self.sp, self.status
                    )
                });
                self.cycles += 2;
                2
            }
        }
    }
}

/// Opcodes without operand bytes. Their second cycle fetches the next byte
/// and throws it away.
const fn is_single_byte_opcode(op: u8) -> bool {
    matches!(op, 0x00 | 0x40 | 0x60) || matches!(op & 0x1F, 0x12) || {
        let lo = op & 0x0F;
        lo == 0x8 || (lo == 0xA) || (lo == 0x2 && op < 0x80)
    }
}

/// Opcodes that write the V flag. They overwrite what an edge at the SO pin
/// during the instruction has set.
#[inline]
pub fn writes_overflow(op: u8) -> bool {
    match op {
        // BIT, PLP, RTI, CLV
        0x24 | 0x2C | 0x28 | 0x40 | 0xB8 => true,
        // ADC, RRA, SBC and ISC in all addressing modes, and ARR
        0x68 | 0x6A | 0xE8 | 0xEA => false,
        _ => matches!(op & 0xE3, 0x61 | 0x63 | 0xE1 | 0xE3),
    }
}

/// Read-modify-write opcodes with a memory operand (official ASL/LSR/ROL/ROR/
/// INC/DEC and unofficial SLO/RLA/SRE/RRA/DCP/ISC).
const fn is_rmw_opcode(op: u8) -> bool {
    let hi = op >> 4;
    if hi >= 0x8 && hi <= 0xB {
        return false;
    }
    let lo = op & 0x0F;
    matches!(lo, 0x6 | 0xE | 0x3 | 0x7 | 0xF) || (lo == 0xB && hi & 1 == 1)
}

/// Base cycle counts for all 256 NMOS 6502 opcodes (official and unofficial),
/// excluding page-crossing and branch-taken penalties.
#[rustfmt::skip]
const CYCLE_TABLE: [u8; 256] = [
    7, 6, 2, 8, 3, 3, 5, 5, 3, 2, 2, 2, 4, 4, 6, 6, 2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    6, 6, 2, 8, 3, 3, 5, 5, 4, 2, 2, 2, 4, 4, 6, 6, 2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    6, 6, 2, 8, 3, 3, 5, 5, 3, 2, 2, 2, 3, 4, 6, 6, 2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    6, 6, 2, 8, 3, 3, 5, 5, 4, 2, 2, 2, 5, 4, 6, 6, 2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    2, 6, 2, 6, 3, 3, 3, 3, 2, 2, 2, 2, 4, 4, 4, 4, 2, 6, 2, 6, 4, 4, 4, 4, 2, 5, 2, 5, 5, 5, 5, 5,
    2, 6, 2, 6, 3, 3, 3, 3, 2, 2, 2, 2, 4, 4, 4, 4, 2, 5, 2, 5, 4, 4, 4, 4, 2, 4, 2, 4, 4, 4, 4, 4,
    2, 6, 2, 8, 3, 3, 5, 5, 2, 2, 2, 2, 4, 4, 6, 6, 2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
    2, 6, 2, 8, 3, 3, 5, 5, 2, 2, 2, 2, 4, 4, 6, 6, 2, 5, 2, 8, 4, 4, 6, 6, 2, 4, 2, 7, 4, 4, 7, 7,
];

/// Simple array-based memory implementation for testing
#[derive(Debug)]
pub struct ArrayMemory {
    pub data: [u8; 0x10000],
}

impl ArrayMemory {
    pub fn new() -> Self {
        Self { data: [0; 0x10000] }
    }

    /// Load a program into memory and set reset vector
    pub fn load_program(&mut self, offset: u16, data: &[u8]) {
        let off = offset as usize;
        self.data[off..off + data.len()].copy_from_slice(data);
        // set reset vector to offset
        let lo = (offset & 0xFF) as u8;
        let hi = ((offset >> 8) & 0xFF) as u8;
        self.data[0xFFFC] = lo;
        self.data[0xFFFD] = hi;
    }
}

impl Default for ArrayMemory {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory6502 for ArrayMemory {
    fn read(&self, addr: u16) -> u8 {
        self.data[addr as usize]
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.data[addr as usize] = val;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn lda_immediate_sets_a_and_flags() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0xA9, 0x05, 0xEA]);
        cpu.reset();
        let c1 = cpu.step();
        assert_eq!(c1, 2);
        assert_eq!(cpu.a, 5);
        assert_eq!(cpu.status & 0x02, 0); // zero flag clear
        let c2 = cpu.step();
        assert_eq!(c2, 2);
    }

    #[test]
    fn lda_zero_sets_zero_flag() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0xA9, 0x00]);
        cpu.reset();
        let _ = cpu.step();
        assert_eq!(cpu.a, 0);
        assert_eq!(cpu.status & 0x02, 0x02);
    }

    #[test]
    fn adc_immediate_and_carry_overflow() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x69, 0x10]); // ADC #$10
        cpu.reset();
        cpu.a = 0x50;
        cpu.status &= !0x01; // clear carry
        assert_eq!(cpu.step(), 2);
        assert_eq!(cpu.a, 0x60);

        // test carry
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0x69, 0x01]);
        cpu2.reset();
        cpu2.a = 0xFF;
        cpu2.status |= 0x01; // carry in
        assert_eq!(cpu2.step(), 2);
        assert_eq!(cpu2.a, 0x01);
        assert_eq!(cpu2.status & 0x01, 0x01);
    }

    #[test]
    fn beq_branches_when_zero() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        // LDA #0; BEQ +2; LDA #1; LDA #2
        cpu.memory
            .load_program(0x8000, &[0xA9, 0x00, 0xF0, 0x02, 0xA9, 0x01, 0xA9, 0x02]);
        cpu.reset();
        assert_eq!(cpu.step(), 2); // LDA #0 -> sets Z
        assert_eq!(cpu.step(), 3); // BEQ taken
        assert_eq!(cpu.step(), 2); // LDA #2
        assert_eq!(cpu.a, 2);
    }

    #[test]
    fn pha_pla_roundtrip() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x48, 0xA9, 0x00, 0x68]); // PHA; LDA #0; PLA
        cpu.reset();
        cpu.a = 0x7F;
        assert_eq!(cpu.step(), 3); // PHA
        assert_eq!(cpu.step(), 2); // LDA #0
        assert_eq!(cpu.step(), 4); // PLA
        assert_eq!(cpu.a, 0x7F);
    }

    #[test]
    fn jsr_rts_returns() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        // JSR to 0x8010; at 0x8010 put RTS
        // program at 0x8000: JSR $8010 ; LDA #1
        cpu.memory
            .load_program(0x8000, &[0x20, 0x10, 0x80, 0xA9, 0x01]);
        // place RTS at 0x8010
        cpu.memory.write(0x8010, 0x60);
        cpu.reset();
        assert_eq!(cpu.step(), 6); // JSR
                                   // Now at subroutine, execute RTS
        assert_eq!(cpu.step(), 6); // RTS
                                   // After RTS, next instruction should be LDA #1
        assert_eq!(cpu.step(), 2);
        assert_eq!(cpu.a, 1);
    }
    #[test]
    fn lda_zero_page_and_sta_zero_page() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        // LDA #$42 ; STA $10
        cpu.memory.load_program(0x8000, &[0xA9, 0x42, 0x85, 0x10]);
        cpu.reset();
        assert_eq!(cpu.step(), 2); // A = 0x42
        assert_eq!(cpu.a, 0x42);
        assert_eq!(cpu.step(), 3); // STA stores A into $0010
        assert_eq!(cpu.memory.read(0x0010), 0x42);
    }

    #[test]
    fn adc_all_addressing_modes() {
        // Test ADC zero page,X (0x75)
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0015, 0x10);
        cpu.memory.load_program(0x8000, &[0x75, 0x10]); // ADC $10,X
        cpu.reset();
        cpu.a = 0x05;
        cpu.x = 0x05;
        cpu.status &= !0x01; // clear carry
        assert_eq!(cpu.step(), 4);
        assert_eq!(cpu.a, 0x15);

        // Test ADC absolute,X (0x7D)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x2005, 0x20);
        cpu2.memory.load_program(0x8000, &[0x7D, 0x00, 0x20]); // ADC $2000,X
        cpu2.reset();
        cpu2.a = 0x10;
        cpu2.x = 0x05;
        cpu2.status &= !0x01;
        assert_eq!(cpu2.step(), 4);
        assert_eq!(cpu2.a, 0x30);

        // Test ADC absolute,Y (0x79)
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.write(0x2003, 0x0F);
        cpu3.memory.load_program(0x8000, &[0x79, 0x00, 0x20]); // ADC $2000,Y
        cpu3.reset();
        cpu3.a = 0x01;
        cpu3.y = 0x03;
        cpu3.status &= !0x01;
        assert_eq!(cpu3.step(), 4);
        assert_eq!(cpu3.a, 0x10);

        // Test ADC (indirect,X) (0x61)
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.write(0x0015, 0x00); // pointer low
        cpu4.memory.write(0x0016, 0x30); // pointer high -> $3000
        cpu4.memory.write(0x3000, 0x42);
        cpu4.memory.load_program(0x8000, &[0x61, 0x10]); // ADC ($10,X)
        cpu4.reset();
        cpu4.a = 0x08;
        cpu4.x = 0x05; // 0x10 + 0x05 = 0x15
        cpu4.status &= !0x01;
        assert_eq!(cpu4.step(), 6);
        assert_eq!(cpu4.a, 0x4A);

        // Test ADC (indirect),Y (0x71)
        let mem5 = ArrayMemory::new();
        let mut cpu5 = Cpu6502::new(mem5);
        cpu5.memory.write(0x0020, 0x00); // pointer low
        cpu5.memory.write(0x0021, 0x30); // pointer high -> $3000
        cpu5.memory.write(0x3002, 0x33);
        cpu5.memory.load_program(0x8000, &[0x71, 0x20]); // ADC ($20),Y
        cpu5.reset();
        cpu5.a = 0x0D;
        cpu5.y = 0x02; // $3000 + 0x02 = $3002
        cpu5.status &= !0x01;
        assert_eq!(cpu5.step(), 5);
        assert_eq!(cpu5.a, 0x40);
    }

    #[test]
    fn shift_and_rotate_indexed_modes() {
        // Test ASL zero page,X (0x16)
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0015, 0x40);
        cpu.memory.load_program(0x8000, &[0x16, 0x10]); // ASL $10,X
        cpu.reset();
        cpu.x = 0x05;
        assert_eq!(cpu.step(), 6);
        assert_eq!(cpu.memory.read(0x0015), 0x80);
        assert_eq!(cpu.status & 0x01, 0); // no carry
        assert_eq!(cpu.status & 0x80, 0x80); // negative

        // Test ASL absolute,X (0x1E)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x2005, 0x81);
        cpu2.memory.load_program(0x8000, &[0x1E, 0x00, 0x20]); // ASL $2000,X
        cpu2.reset();
        cpu2.x = 0x05;
        assert_eq!(cpu2.step(), 7);
        assert_eq!(cpu2.memory.read(0x2005), 0x02);
        assert_eq!(cpu2.status & 0x01, 0x01); // carry set

        // Test LSR zero page,X (0x56)
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.write(0x0012, 0x82);
        cpu3.memory.load_program(0x8000, &[0x56, 0x10]); // LSR $10,X
        cpu3.reset();
        cpu3.x = 0x02;
        assert_eq!(cpu3.step(), 6);
        assert_eq!(cpu3.memory.read(0x0012), 0x41);
        assert_eq!(cpu3.status & 0x01, 0); // no carry

        // Test LSR absolute,X (0x5E)
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.write(0x2010, 0x03);
        cpu4.memory.load_program(0x8000, &[0x5E, 0x00, 0x20]); // LSR $2000,X
        cpu4.reset();
        cpu4.x = 0x10;
        assert_eq!(cpu4.step(), 7);
        assert_eq!(cpu4.memory.read(0x2010), 0x01);
        assert_eq!(cpu4.status & 0x01, 0x01); // carry set

        // Test ROL zero page,X (0x36)
        let mem5 = ArrayMemory::new();
        let mut cpu5 = Cpu6502::new(mem5);
        cpu5.memory.write(0x0015, 0x80);
        cpu5.memory.load_program(0x8000, &[0x36, 0x10]); // ROL $10,X
        cpu5.reset();
        cpu5.x = 0x05;
        cpu5.status |= 0x01; // set carry
        assert_eq!(cpu5.step(), 6);
        assert_eq!(cpu5.memory.read(0x0015), 0x01);
        assert_eq!(cpu5.status & 0x01, 0x01); // carry still set

        // Test ROL absolute,X (0x3E)
        let mem6 = ArrayMemory::new();
        let mut cpu6 = Cpu6502::new(mem6);
        cpu6.memory.write(0x2020, 0x40);
        cpu6.memory.load_program(0x8000, &[0x3E, 0x00, 0x20]); // ROL $2000,X
        cpu6.reset();
        cpu6.x = 0x20;
        cpu6.status &= !0x01; // clear carry
        assert_eq!(cpu6.step(), 7);
        assert_eq!(cpu6.memory.read(0x2020), 0x80);

        // Test ROR zero page,X (0x76)
        let mem7 = ArrayMemory::new();
        let mut cpu7 = Cpu6502::new(mem7);
        cpu7.memory.write(0x0018, 0x01);
        cpu7.memory.load_program(0x8000, &[0x76, 0x10]); // ROR $10,X
        cpu7.reset();
        cpu7.x = 0x08;
        cpu7.status |= 0x01; // set carry
        assert_eq!(cpu7.step(), 6);
        assert_eq!(cpu7.memory.read(0x0018), 0x80);
        assert_eq!(cpu7.status & 0x01, 0x01); // carry still set

        // Test ROR absolute,X (0x7E)
        let mem8 = ArrayMemory::new();
        let mut cpu8 = Cpu6502::new(mem8);
        cpu8.memory.write(0x2030, 0x02);
        cpu8.memory.load_program(0x8000, &[0x7E, 0x00, 0x20]); // ROR $2000,X
        cpu8.reset();
        cpu8.x = 0x30;
        cpu8.status &= !0x01; // clear carry
        assert_eq!(cpu8.step(), 7);
        assert_eq!(cpu8.memory.read(0x2030), 0x01);
    }

    #[test]
    fn logical_ops_absolute_x() {
        // Test ORA absolute,X (0x1D)
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x2005, 0xF0);
        cpu.memory.load_program(0x8000, &[0x1D, 0x00, 0x20]); // ORA $2000,X
        cpu.reset();
        cpu.a = 0x0F;
        cpu.x = 0x05;
        assert_eq!(cpu.step(), 4);
        assert_eq!(cpu.a, 0xFF);

        // Test EOR absolute,X (0x5D)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x2010, 0xAA);
        cpu2.memory.load_program(0x8000, &[0x5D, 0x00, 0x20]); // EOR $2000,X
        cpu2.reset();
        cpu2.a = 0xFF;
        cpu2.x = 0x10;
        assert_eq!(cpu2.step(), 4);
        assert_eq!(cpu2.a, 0x55);
    }

    #[test]
    fn sbc_indexed_modes() {
        // Test SBC zero page,X (0xF5)
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0015, 0x05);
        cpu.memory.load_program(0x8000, &[0xF5, 0x10]); // SBC $10,X
        cpu.reset();
        cpu.a = 0x10;
        cpu.x = 0x05;
        cpu.status |= 0x01; // set carry (no borrow)
        assert_eq!(cpu.step(), 4);
        assert_eq!(cpu.a, 0x0B);

        // Test SBC absolute,X (0xFD)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x2020, 0x08);
        cpu2.memory.load_program(0x8000, &[0xFD, 0x00, 0x20]); // SBC $2000,X
        cpu2.reset();
        cpu2.a = 0x20;
        cpu2.x = 0x20;
        cpu2.status |= 0x01;
        assert_eq!(cpu2.step(), 4);
        assert_eq!(cpu2.a, 0x18);

        // Test SBC absolute,Y (0xF9)
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.write(0x2015, 0x0A);
        cpu3.memory.load_program(0x8000, &[0xF9, 0x00, 0x20]); // SBC $2000,Y
        cpu3.reset();
        cpu3.a = 0x1A;
        cpu3.y = 0x15;
        cpu3.status |= 0x01;
        assert_eq!(cpu3.step(), 4);
        assert_eq!(cpu3.a, 0x10);
    }

    #[test]
    fn sed_flag_operation() {
        // Test SED (0xF8)
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0xF8]); // SED
        cpu.reset();
        cpu.status &= !0x08; // clear decimal flag
        assert_eq!(cpu.step(), 2);
        assert_eq!(cpu.status & 0x08, 0x08); // decimal flag set

        // Verify CLD still works
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0xD8]); // CLD
        cpu2.reset();
        cpu2.status |= 0x08; // set decimal flag
        assert_eq!(cpu2.step(), 2);
        assert_eq!(cpu2.status & 0x08, 0); // decimal flag cleared
    }

    #[test]
    fn lda_indirect_x_and_indirect_y() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.reset();
        // set up pointer table in zero page: at $20 store pointer to $2000
        cpu.memory.write(0x0020, 0x00);
        cpu.memory.write(0x0021, 0x20);
        // place value at $2000
        cpu.memory.write(0x2000, 0xAB);
        // place operand for (indirect,X) at $10 such that (10 + X) -> 20
        // set X = 0x06, operand = 0x0A -> 0x0A + 0x06 = 0x10 -> pointer at 0x10
        cpu.memory.write(0x0010, 0x00);
        cpu.memory.write(0x0011, 0x20);
        // test (indirect,X): set X then LDA (zp,X)
        cpu.x = 6;
        cpu.memory.load_program(0x8000, &[0xA1, 0x0A]);
        cpu.reset();
        cpu.x = 6;
        assert_eq!(cpu.step(), 6);
        assert_eq!(cpu.a, 0xAB);

        // test (indirect),Y: pointer at $20 points to 0x2000, Y = 0
        cpu.memory.load_program(0x8000, &[0xB1, 0x20]);
        cpu.reset();
        cpu.y = 0;
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.a, 0xAB);
    }

    #[test]
    fn and_ora_eor_and_cmp_asl_lsr() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.reset();
        // AND immediate
        cpu.a = 0xF0;
        cpu.memory.load_program(0x8000, &[0x29, 0x0F]);
        cpu.reset();
        cpu.a = 0xF0;
        cpu.step();
        assert_eq!(cpu.a, 0x00);
        assert_eq!(cpu.status & 0x02, 0x02); // zero

        // ORA immediate
        cpu.a = 0x0F;
        cpu.memory.load_program(0x8000, &[0x09, 0xF0]);
        cpu.reset();
        cpu.a = 0x0F;
        cpu.step();
        assert_eq!(cpu.a, 0xFF);

        // EOR immediate
        cpu.a = 0xFF;
        cpu.memory.load_program(0x8000, &[0x49, 0x0F]);
        cpu.reset();
        cpu.a = 0xFF;
        cpu.step();
        assert_eq!(cpu.a, 0xF0);

        // CMP immediate (A >= M)
        cpu.a = 0x10;
        cpu.memory.load_program(0x8000, &[0xC9, 0x0F]);
        cpu.reset();
        cpu.a = 0x10;
        cpu.step();
        assert_eq!(cpu.status & 0x01, 0x01);

        // ASL accumulator
        cpu.a = 0x80;
        cpu.memory.load_program(0x8000, &[0x0A]);
        cpu.reset();
        cpu.a = 0x80;
        cpu.step();
        assert_eq!(cpu.a, 0x00);
        assert_eq!(cpu.status & 0x01, 0x01); // carry set

        // LSR accumulator
        cpu.a = 0x01;
        cpu.memory.load_program(0x8000, &[0x4A]);
        cpu.reset();
        cpu.a = 0x01;
        cpu.step();
        assert_eq!(cpu.a, 0x00);
        assert_eq!(cpu.status & 0x01, 0x01);
    }

    #[test]
    fn jmp_indirect_page_wrap_bug() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.reset();
        // program: JMP ($80FF) placed at 0x8100 so it doesn't overwrite the pointer bytes
        cpu.memory.load_program(0x8100, &[0x6C, 0xFF, 0x80]);
        // place indirect pointer at 0x80FF -> low byte at 0x80FF, high byte should wrap to 0x8000
        cpu.memory.write(0x80FF, 0x34);
        cpu.memory.write(0x8000, 0x12); // wrapped high byte
                                        // ensure PC points to our program start
        cpu.pc = 0x8100;
        cpu.step();
        assert_eq!(cpu.pc, 0x1234);
    }

    #[test]
    fn rol_ror_and_sbc_cpx_cpy_branches() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.reset();
        // ROL accumulator
        cpu.a = 0x80;
        cpu.memory.load_program(0x8000, &[0x2A]);
        cpu.reset();
        cpu.a = 0x80;
        cpu.step();
        assert_eq!(cpu.a, 0x00);
        assert_eq!(cpu.status & 0x01, 0x01);

        // ROR accumulator
        cpu.a = 0x01;
        cpu.status &= !0x01;
        cpu.memory.load_program(0x8000, &[0x6A]);
        cpu.reset();
        cpu.a = 0x01;
        cpu.status &= !0x01;
        cpu.step();
        assert_eq!(cpu.a, 0x00);
        assert_eq!(cpu.status & 0x01, 0x01);

        // SBC immediate: 0x10 - 0x01 = 0x0F
        cpu.a = 0x10;
        cpu.status |= 0x01; // carry set
        cpu.memory.load_program(0x8000, &[0xE9, 0x01]);
        cpu.reset();
        cpu.a = 0x10;
        cpu.status |= 0x01; // carry set
        cpu.step();
        assert_eq!(cpu.a, 0x0F);

        // CPX immediate
        cpu.x = 0x05;
        cpu.memory.load_program(0x8000, &[0xE0, 0x05]);
        cpu.reset();
        cpu.x = 0x05;
        cpu.step();
        assert_eq!(cpu.status & 0x02, 0x02);

        // CPY immediate
        cpu.y = 0x03;
        cpu.memory.load_program(0x8000, &[0xC0, 0x03]);
        cpu.reset();
        cpu.y = 0x03;
        cpu.step();
        assert_eq!(cpu.status & 0x02, 0x02);

        // Branch BCS taken
        cpu.status |= 0x01;
        cpu.memory.load_program(0x8000, &[0xB0, 0x01, 0xEA, 0xEA]);
        cpu.reset();
        cpu.status |= 0x01;
        cpu.step();
        assert_eq!(cpu.step(), 2); // land on the last NOP
    }

    #[test]
    fn lda_absolute_reads_memory() {
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.reset();
        // Place value at 0x1234, then LDA $1234
        cpu.memory.write(0x1234, 0x99);
        cpu.memory.load_program(0x8000, &[0xAD, 0x34, 0x12]);
        cpu.reset();
        assert_eq!(cpu.step(), 4);
        assert_eq!(cpu.a, 0x99);
    }

    #[test]
    fn stack_pointer_wrapping() {
        // Test stack underflow: SP wraps from 0xFF to 0x00
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x68]); // PLA
        cpu.reset();
        cpu.sp = 0xFF; // At top of stack
        cpu.memory.write(0x0100, 0xAB); // Value at bottom of stack page
        cpu.step();
        assert_eq!(cpu.sp, 0x00); // Wrapped to 0
        assert_eq!(cpu.a, 0xAB);

        // Test stack overflow: SP wraps from 0x00 to 0xFF
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0x48]); // PHA
        cpu2.reset();
        cpu2.sp = 0x00;
        cpu2.a = 0xCD;
        cpu2.step();
        assert_eq!(cpu2.sp, 0xFF);
        assert_eq!(cpu2.memory.read(0x0100), 0xCD);
    }

    #[test]
    fn zero_page_wrapping_x() {
        // Test zero page,X wrapping: $FF + X should stay in zero page
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0004, 0x42); // Value at wrapped address
        cpu.memory.load_program(0x8000, &[0xB5, 0xFF]); // LDA $FF,X
        cpu.reset();
        cpu.x = 0x05; // $FF + $05 = $104, should wrap to $04
        cpu.step();
        assert_eq!(cpu.a, 0x42);

        // Test zero page,X store wrapping
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0x95, 0xFE]); // STA $FE,X
        cpu2.reset();
        cpu2.a = 0x88;
        cpu2.x = 0x03; // $FE + $03 = $101, should wrap to $01
        cpu2.step();
        assert_eq!(cpu2.memory.read(0x0001), 0x88);
        assert_eq!(cpu2.memory.read(0x0101), 0x00); // Should not write here
    }

    #[test]
    fn zero_page_wrapping_y() {
        // Test zero page,Y wrapping
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0002, 0x33);
        cpu.memory.load_program(0x8000, &[0xB6, 0xFF]); // LDX $FF,Y
        cpu.reset();
        cpu.y = 0x03; // $FF + $03 = $102, should wrap to $02
        cpu.step();
        assert_eq!(cpu.x, 0x33);
    }

    #[test]
    fn adc_overflow_flag_edge_cases() {
        // Test ADC: $7F + $01 should set V flag (positive overflow)
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x69, 0x01]); // ADC #$01
        cpu.reset();
        cpu.a = 0x7F;
        cpu.status &= !0x01; // Clear carry
        cpu.step();
        assert_eq!(cpu.a, 0x80);
        assert_eq!(cpu.status & 0x40, 0x40); // V flag set
        assert_eq!(cpu.status & 0x80, 0x80); // N flag set (result is negative)

        // Test ADC: $80 + $FF should set V flag (negative overflow)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0x69, 0xFF]); // ADC #$FF
        cpu2.reset();
        cpu2.a = 0x80;
        cpu2.status &= !0x01; // Clear carry
        cpu2.step();
        assert_eq!(cpu2.a, 0x7F);
        assert_eq!(cpu2.status & 0x40, 0x40); // V flag set
        assert_eq!(cpu2.status & 0x01, 0x01); // Carry set

        // Test ADC: $50 + $50 should set V flag
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.load_program(0x8000, &[0x69, 0x50]); // ADC #$50
        cpu3.reset();
        cpu3.a = 0x50;
        cpu3.status &= !0x01;
        cpu3.step();
        assert_eq!(cpu3.a, 0xA0);
        assert_eq!(cpu3.status & 0x40, 0x40); // V flag set

        // Test ADC: $50 + $10 should NOT set V flag
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.load_program(0x8000, &[0x69, 0x10]); // ADC #$10
        cpu4.reset();
        cpu4.a = 0x50;
        cpu4.status &= !0x01;
        cpu4.step();
        assert_eq!(cpu4.a, 0x60);
        assert_eq!(cpu4.status & 0x40, 0x00); // V flag clear
    }

    #[test]
    fn sbc_carry_and_overflow_edge_cases() {
        // Test SBC: $50 - $30 with carry set (no borrow) = $20
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0xE9, 0x30]); // SBC #$30
        cpu.reset();
        cpu.a = 0x50;
        cpu.status |= 0x01; // Set carry (no borrow)
        cpu.step();
        assert_eq!(cpu.a, 0x20);
        assert_eq!(cpu.status & 0x01, 0x01); // Carry should remain set (no borrow)
        assert_eq!(cpu.status & 0x40, 0x00); // V flag should be clear

        // Test SBC: $50 - $70 with carry set = $E0 (with borrow)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0xE9, 0x70]); // SBC #$70
        cpu2.reset();
        cpu2.a = 0x50;
        cpu2.status |= 0x01; // Set carry
        cpu2.step();
        assert_eq!(cpu2.a, 0xE0);
        assert_eq!(cpu2.status & 0x01, 0x00); // Carry should be clear (borrow occurred)

        // Test SBC: $50 - $B0 with carry set = $A0 (with borrow)
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.load_program(0x8000, &[0xE9, 0xB0]); // SBC #$B0
        cpu3.reset();
        cpu3.a = 0x50;
        cpu3.status |= 0x01;
        cpu3.step();
        assert_eq!(cpu3.a, 0xA0);
        assert_eq!(cpu3.status & 0x01, 0x00); // Carry clear (borrow)

        // Test SBC: $50 - $F0 with carry set = $60 (with borrow)
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.load_program(0x8000, &[0xE9, 0xF0]); // SBC #$F0
        cpu4.reset();
        cpu4.a = 0x50;
        cpu4.status |= 0x01;
        cpu4.step();
        assert_eq!(cpu4.a, 0x60);
        assert_eq!(cpu4.status & 0x01, 0x00); // Carry clear (borrow)

        // Test SBC overflow: $50 - $B0 should set V flag
        let mem5 = ArrayMemory::new();
        let mut cpu5 = Cpu6502::new(mem5);
        cpu5.memory.load_program(0x8000, &[0xE9, 0xB0]); // SBC #$B0
        cpu5.reset();
        cpu5.a = 0x50;
        cpu5.status |= 0x01;
        cpu5.step();
        assert_eq!(cpu5.status & 0x40, 0x40); // V flag set (signed overflow)

        // Test SBC: $D0 - $70 should set V flag
        let mem6 = ArrayMemory::new();
        let mut cpu6 = Cpu6502::new(mem6);
        cpu6.memory.load_program(0x8000, &[0xE9, 0x70]); // SBC #$70
        cpu6.reset();
        cpu6.a = 0xD0;
        cpu6.status |= 0x01;
        cpu6.step();
        assert_eq!(cpu6.a, 0x60);
        assert_eq!(cpu6.status & 0x40, 0x40); // V flag set
        assert_eq!(cpu6.status & 0x01, 0x01); // Carry set (no borrow)
    }

    #[test]
    fn indirect_x_zero_page_wrapping() {
        // Test (Indirect,X) with zero page wrapping
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        // Pointer at $FF (wraps): low byte at $FF, high byte at $00
        cpu.memory.write(0x00FF, 0x00);
        cpu.memory.write(0x0000, 0x20); // High byte wraps to $00
        cpu.memory.write(0x2000, 0x77);
        cpu.memory.load_program(0x8000, &[0xA1, 0xF0]); // LDA ($F0,X)
        cpu.reset();
        cpu.x = 0x0F; // $F0 + $0F = $FF
        cpu.step();
        assert_eq!(cpu.a, 0x77);
    }

    #[test]
    fn branch_forward_and_backward() {
        // Test branch forward
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(
            0x8000,
            &[
                0xA9, 0x00, // LDA #$00 (sets Z)
                0xF0, 0x05, // BEQ +5
                0xA9, 0x01, // LDA #$01 (skipped)
                0xA9, 0x02, // LDA #$02 (skipped)
                0xEA, // NOP (skipped)
                0xA9, 0x03, // LDA #$03 (executed)
            ],
        );
        cpu.reset();
        cpu.step(); // LDA #$00
        cpu.step(); // BEQ +5
        cpu.step(); // LDA #$03
        assert_eq!(cpu.a, 0x03);

        // Test branch backward (negative offset)
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(
            0x8000,
            &[
                0xA9, 0x01, // LDA #$01    ; addr 0x8000-0x8001
                0xA9, 0x00, // LDA #$00    ; addr 0x8002-0x8003 (sets Z, target)
                0xF0,
                0xFC, // BEQ -4      ; addr 0x8004-0x8005 (branch back 4 bytes from 0x8006)
            ],
        );
        cpu2.reset();
        cpu2.step(); // LDA #$01, PC now at 0x8002
        cpu2.step(); // LDA #$00 (sets Z), PC now at 0x8004
        cpu2.step(); // BEQ -4: PC becomes 0x8006, then 0x8006 + (-4) = 0x8002
        assert_eq!(cpu2.pc, 0x8002); // Should branch back to LDA #$00
    }

    #[test]
    fn inc_dec_wrapping() {
        // Test INC wrapping from $FF to $00
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0xFF);
        cpu.memory.load_program(0x8000, &[0xE6, 0x10]); // INC $10
        cpu.reset();
        cpu.step();
        assert_eq!(cpu.memory.read(0x0010), 0x00);
        assert_eq!(cpu.status & 0x02, 0x02); // Z flag set
        assert_eq!(cpu.status & 0x80, 0x00); // N flag clear

        // Test DEC wrapping from $00 to $FF
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x0020, 0x00);
        cpu2.memory.load_program(0x8000, &[0xC6, 0x20]); // DEC $20
        cpu2.reset();
        cpu2.step();
        assert_eq!(cpu2.memory.read(0x0020), 0xFF);
        assert_eq!(cpu2.status & 0x02, 0x00); // Z flag clear
        assert_eq!(cpu2.status & 0x80, 0x80); // N flag set

        // Test INX wrapping
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.load_program(0x8000, &[0xE8]); // INX
        cpu3.reset();
        cpu3.x = 0xFF;
        cpu3.step();
        assert_eq!(cpu3.x, 0x00);
        assert_eq!(cpu3.status & 0x02, 0x02); // Z flag set

        // Test DEY wrapping
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.load_program(0x8000, &[0x88]); // DEY
        cpu4.reset();
        cpu4.y = 0x00;
        cpu4.step();
        assert_eq!(cpu4.y, 0xFF);
        assert_eq!(cpu4.status & 0x80, 0x80); // N flag set
    }

    #[test]
    fn php_plp_b_flag_handling() {
        // Test that PHP sets the B flag when pushed
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x08, 0x68]); // PHP, PLA
        cpu.reset();
        cpu.status = 0x24; // Only bit 5 and I flag
        cpu.step(); // PHP
        cpu.step(); // PLA (reads pushed status into A)
        assert_eq!(cpu.a & 0x10, 0x10); // B flag should be set in pushed value
        assert_eq!(cpu.a & 0x20, 0x20); // Bit 5 always set

        // Test that PLP doesn't store the B flag
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0x48, 0x28]); // PHA, PLP
        cpu2.reset();
        cpu2.a = 0xFF; // All flags set including B
        cpu2.step(); // PHA
        cpu2.step(); // PLP
        assert_eq!(cpu2.status & 0x10, 0x00); // B flag should NOT be set in status register
        assert_eq!(cpu2.status & 0x20, 0x20); // Bit 5 always set
    }

    #[test]
    fn bit_instruction_flag_behavior() {
        // Test BIT sets N and V from memory, Z from A & M
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x10, 0xC0); // Bits 7 and 6 set
        cpu.memory.load_program(0x8000, &[0x24, 0x10]); // BIT $10
        cpu.reset();
        cpu.a = 0x80; // Only bit 7 set
        cpu.step();
        assert_eq!(cpu.status & 0x80, 0x80); // N flag set (from memory bit 7)
        assert_eq!(cpu.status & 0x40, 0x40); // V flag set (from memory bit 6)
        assert_eq!(cpu.status & 0x02, 0x00); // Z flag clear (A & M != 0)

        // Test BIT with zero result
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x20, 0x0F); // Lower nibble set
        cpu2.memory.load_program(0x8000, &[0x24, 0x20]); // BIT $20
        cpu2.reset();
        cpu2.a = 0xF0; // Upper nibble set
        cpu2.step();
        assert_eq!(cpu2.status & 0x80, 0x00); // N flag clear
        assert_eq!(cpu2.status & 0x40, 0x00); // V flag clear
        assert_eq!(cpu2.status & 0x02, 0x02); // Z flag set (A & M == 0)
    }

    #[test]
    fn compare_instructions_edge_cases() {
        // Test CMP with equal values
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0xC9, 0x42]); // CMP #$42
        cpu.reset();
        cpu.a = 0x42;
        cpu.step();
        assert_eq!(cpu.status & 0x01, 0x01); // Carry set (A >= M)
        assert_eq!(cpu.status & 0x02, 0x02); // Zero set (A == M)

        // Test CMP with A > M
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0xC9, 0x30]); // CMP #$30
        cpu2.reset();
        cpu2.a = 0x50;
        cpu2.step();
        assert_eq!(cpu2.status & 0x01, 0x01); // Carry set
        assert_eq!(cpu2.status & 0x02, 0x00); // Zero clear

        // Test CMP with A < M
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.load_program(0x8000, &[0xC9, 0x50]); // CMP #$50
        cpu3.reset();
        cpu3.a = 0x30;
        cpu3.step();
        assert_eq!(cpu3.status & 0x01, 0x00); // Carry clear
        assert_eq!(cpu3.status & 0x02, 0x00); // Zero clear
        assert_eq!(cpu3.status & 0x80, 0x80); // Negative set (result has bit 7 set)

        // Test CPX edge cases
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.load_program(0x8000, &[0xE0, 0xFF]); // CPX #$FF
        cpu4.reset();
        cpu4.x = 0x00;
        cpu4.step();
        assert_eq!(cpu4.status & 0x01, 0x00); // Carry clear (X < M)

        // Test CPY edge cases
        let mem5 = ArrayMemory::new();
        let mut cpu5 = Cpu6502::new(mem5);
        cpu5.memory.load_program(0x8000, &[0xC0, 0x00]); // CPY #$00
        cpu5.reset();
        cpu5.y = 0x00;
        cpu5.step();
        assert_eq!(cpu5.status & 0x01, 0x01); // Carry set (Y >= M)
        assert_eq!(cpu5.status & 0x02, 0x02); // Zero set (Y == M)
    }

    #[test]
    fn shift_rotate_with_zero_and_ff() {
        // Test ASL with $00
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x0A]); // ASL A
        cpu.reset();
        cpu.a = 0x00;
        cpu.step();
        assert_eq!(cpu.a, 0x00);
        assert_eq!(cpu.status & 0x01, 0x00); // Carry clear
        assert_eq!(cpu.status & 0x02, 0x02); // Zero set

        // Test LSR with $00
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x8000, &[0x4A]); // LSR A
        cpu2.reset();
        cpu2.a = 0x00;
        cpu2.step();
        assert_eq!(cpu2.a, 0x00);
        assert_eq!(cpu2.status & 0x01, 0x00); // Carry clear
        assert_eq!(cpu2.status & 0x02, 0x02); // Zero set

        // Test ROL with $FF and carry set
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.load_program(0x8000, &[0x2A]); // ROL A
        cpu3.reset();
        cpu3.a = 0xFF;
        cpu3.status |= 0x01; // Set carry
        cpu3.step();
        assert_eq!(cpu3.a, 0xFF); // Rotates to $FF with carry in
        assert_eq!(cpu3.status & 0x01, 0x01); // Carry set

        // Test ROR with $00 and carry set
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.load_program(0x8000, &[0x6A]); // ROR A
        cpu4.reset();
        cpu4.a = 0x00;
        cpu4.status |= 0x01; // Set carry
        cpu4.step();
        assert_eq!(cpu4.a, 0x80); // Carry rotates into bit 7
        assert_eq!(cpu4.status & 0x01, 0x00); // Carry clear
        assert_eq!(cpu4.status & 0x80, 0x80); // Negative set
    }

    #[test]
    fn nmi_and_irq_interrupt_handling() {
        // Test NMI pushes PC and status correctly
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0xFFFA, 0x00); // NMI vector low
        cpu.memory.write(0xFFFB, 0x90); // NMI vector high -> $9000
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.status = 0x24; // Just bit 5 and unused
        let old_sp = cpu.sp;
        cpu.trigger_nmi();
        assert_eq!(cpu.pc, 0x9000); // Jumped to NMI vector
        assert_eq!(cpu.status & 0x04, 0x04); // I flag set
        assert_eq!(cpu.sp, old_sp.wrapping_sub(3)); // 3 bytes pushed

        // Verify stack contents (status is pushed last, at SP+1 after all pushes)
        let pushed_status = cpu.memory.read(0x0100 + (old_sp.wrapping_sub(2)) as u16);
        assert_eq!(pushed_status & 0x10, 0x00); // B flag clear in NMI
        assert_eq!(pushed_status & 0x20, 0x20); // Bit 5 set

        // Test IRQ respects I flag
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0xFFFE, 0x00);
        cpu2.memory.write(0xFFFF, 0x80);
        cpu2.reset();
        cpu2.status |= 0x04; // Set I flag
        let pc_before = cpu2.pc;
        cpu2.trigger_irq();
        assert_eq!(cpu2.pc, pc_before); // Should not jump (I flag set)

        // Test IRQ when I flag clear
        cpu2.status &= !0x04; // Clear I flag
        cpu2.trigger_irq();
        assert_eq!(cpu2.pc, 0x8000); // Should jump to IRQ vector
    }

    #[test]
    fn test_illegal_lax() {
        // LAX - Load A and X with memory value
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x42);
        cpu.memory.load_program(0x8000, &[0xA7, 0x10]); // LAX $10
        cpu.reset();
        cpu.a = 0x00;
        cpu.x = 0x00;
        assert_eq!(cpu.step(), 3);
        assert_eq!(cpu.a, 0x42);
        assert_eq!(cpu.x, 0x42);
        assert_eq!(cpu.status & 0x82, 0x00); // Z=0, N=0
    }

    #[test]
    fn test_illegal_sax() {
        // SAX - Store A AND X
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.load_program(0x8000, &[0x87, 0x20]); // SAX $20
        cpu.reset();
        cpu.a = 0xF0;
        cpu.x = 0x0F;
        assert_eq!(cpu.step(), 3);
        assert_eq!(cpu.memory.read(0x0020), 0x00); // 0xF0 & 0x0F = 0x00
    }

    #[test]
    fn test_illegal_dcp() {
        // DCP - DEC then CMP
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x10);
        cpu.memory.load_program(0x8000, &[0xC7, 0x10]); // DCP $10
        cpu.reset();
        cpu.a = 0x0F;
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.memory.read(0x0010), 0x0F); // Decremented from 0x10
        assert_eq!(cpu.status & 0x01, 0x01); // C=1 (A >= mem)
        assert_eq!(cpu.status & 0x02, 0x02); // Z=1 (A == mem)
    }

    #[test]
    fn test_illegal_isc() {
        // ISC - INC then SBC
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x0F);
        cpu.memory.load_program(0x8000, &[0xE7, 0x10]); // ISC $10
        cpu.reset();
        cpu.a = 0x20;
        cpu.status |= 0x01; // Set carry for SBC
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.memory.read(0x0010), 0x10); // Incremented from 0x0F
        assert_eq!(cpu.a, 0x10); // 0x20 - 0x10 = 0x10
        assert_eq!(cpu.status & 0x01, 0x01); // Carry set
    }

    #[test]
    fn test_illegal_slo() {
        // SLO - ASL then ORA
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x81); // 10000001
        cpu.memory.load_program(0x8000, &[0x07, 0x10]); // SLO $10
        cpu.reset();
        cpu.a = 0x01;
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.memory.read(0x0010), 0x02); // Shifted left
        assert_eq!(cpu.a, 0x03); // 0x01 | 0x02 = 0x03
        assert_eq!(cpu.status & 0x01, 0x01); // Carry set (bit 7 was set)
    }

    #[test]
    fn test_illegal_rla() {
        // RLA - ROL then AND
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x81); // 10000001
        cpu.memory.load_program(0x8000, &[0x27, 0x10]); // RLA $10
        cpu.reset();
        cpu.a = 0xFF;
        cpu.status &= !0x01; // Clear carry
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.memory.read(0x0010), 0x02); // Rotated left with carry=0
        assert_eq!(cpu.a, 0x02); // 0xFF & 0x02 = 0x02
        assert_eq!(cpu.status & 0x01, 0x01); // Carry set (bit 7 was set)
    }

    #[test]
    fn test_illegal_sre() {
        // SRE - LSR then EOR
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x83); // 10000011
        cpu.memory.load_program(0x8000, &[0x47, 0x10]); // SRE $10
        cpu.reset();
        cpu.a = 0x40;
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.memory.read(0x0010), 0x41); // Shifted right
        assert_eq!(cpu.a, 0x01); // 0x40 ^ 0x41 = 0x01
        assert_eq!(cpu.status & 0x01, 0x01); // Carry set (bit 0 was set)
    }

    #[test]
    fn test_illegal_rra() {
        // RRA - ROR then ADC
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0010, 0x83); // 10000011
        cpu.memory.load_program(0x8000, &[0x67, 0x10]); // RRA $10
        cpu.reset();
        cpu.a = 0x10;
        cpu.status &= !0x01; // Clear carry
        assert_eq!(cpu.step(), 5);
        assert_eq!(cpu.memory.read(0x0010), 0x41); // Rotated right with carry=0
                                                   // ROR sets carry to 1 (bit 0 was set), then ADC: 0x10 + 0x41 + 1 = 0x52
        assert_eq!(cpu.a, 0x52);
        assert_eq!(cpu.status & 0x01, 0x00); // Carry clear (no overflow from ADC)
    }

    #[test]
    fn test_page_crossing_penalty() {
        // Test that page crossing adds +1 cycle to indexed read instructions

        // Test LDA absolute,X with NO page crossing
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        cpu.memory.write(0x0210, 0x42);
        cpu.memory.load_program(0x8000, &[0xBD, 0x00, 0x02]); // LDA $0200,X
        cpu.reset();
        cpu.x = 0x10; // $0200 + $10 = $0210 (no page cross: $02 -> $02)
        assert_eq!(cpu.step(), 4); // Base 4 cycles, no page crossing
        assert_eq!(cpu.a, 0x42);

        // Test LDA absolute,X WITH page crossing
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.write(0x0300, 0x55);
        cpu2.memory.load_program(0x8000, &[0xBD, 0xFF, 0x02]); // LDA $02FF,X
        cpu2.reset();
        cpu2.x = 0x01; // $02FF + $01 = $0300 (page cross: $02 -> $03)
        assert_eq!(cpu2.step(), 5); // Base 4 cycles + 1 for page crossing
        assert_eq!(cpu2.a, 0x55);

        // Test LDA absolute,Y with page crossing
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.write(0x0400, 0x77);
        cpu3.memory.load_program(0x8000, &[0xB9, 0x80, 0x03]); // LDA $0380,Y
        cpu3.reset();
        cpu3.y = 0x80; // $0380 + $80 = $0400 (page cross: $03 -> $04)
        assert_eq!(cpu3.step(), 5); // Base 4 cycles + 1 for page crossing
        assert_eq!(cpu3.a, 0x77);

        // Test LDA (indirect),Y with page crossing
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.write(0x20, 0xFE); // Low byte of pointer
        cpu4.memory.write(0x21, 0x01); // High byte of pointer -> $01FE
        cpu4.memory.write(0x0200, 0x99); // Target value at $01FE + $02 = $0200
        cpu4.memory.load_program(0x8000, &[0xB1, 0x20]); // LDA ($20),Y
        cpu4.reset();
        cpu4.y = 0x02; // $01FE + $02 = $0200 (page cross: $01 -> $02)
        assert_eq!(cpu4.step(), 6); // Base 5 cycles + 1 for page crossing
        assert_eq!(cpu4.a, 0x99);

        // Test ADC absolute,X with page crossing
        let mem5 = ArrayMemory::new();
        let mut cpu5 = Cpu6502::new(mem5);
        cpu5.memory.write(0x1000, 0x10);
        cpu5.memory.load_program(0x8000, &[0x7D, 0xFF, 0x0F]); // ADC $0FFF,X
        cpu5.reset();
        cpu5.a = 0x20;
        cpu5.x = 0x01; // $0FFF + $01 = $1000 (page cross: $0F -> $10)
        cpu5.status &= !0x01; // Clear carry
        assert_eq!(cpu5.step(), 5); // Base 4 cycles + 1 for page crossing
        assert_eq!(cpu5.a, 0x30);

        // Test CMP absolute,Y with page crossing
        let mem6 = ArrayMemory::new();
        let mut cpu6 = Cpu6502::new(mem6);
        cpu6.memory.write(0x2100, 0x30);
        cpu6.memory.load_program(0x8000, &[0xD9, 0x00, 0x20]); // CMP $2000,Y
        cpu6.reset();
        cpu6.a = 0x40;
        cpu6.y = 0xFF; // $2000 + $FF = $20FF (no cross)
        assert_eq!(cpu6.step(), 4); // Base 4 cycles, no page crossing

        // Test with actual page crossing
        let mem7 = ArrayMemory::new();
        let mut cpu7 = Cpu6502::new(mem7);
        cpu7.memory.write(0x2100, 0x30);
        cpu7.memory.load_program(0x8000, &[0xD9, 0xFF, 0x20]); // CMP $20FF,Y
        cpu7.reset();
        cpu7.a = 0x40;
        cpu7.y = 0x01; // $20FF + $01 = $2100 (page cross: $20 -> $21)
        assert_eq!(cpu7.step(), 5); // Base 4 cycles + 1 for page crossing
        assert_eq!(cpu7.status & 0x01, 0x01); // Carry set (A >= M)
    }

    #[test]
    fn test_branch_page_crossing_penalty() {
        // Test that branch instructions add +1 cycle when crossing page boundary

        // Test BEQ with NO page crossing
        let mem = ArrayMemory::new();
        let mut cpu = Cpu6502::new(mem);
        // BEQ forward by 10 bytes (stays in same page)
        cpu.memory.load_program(0x8000, &[0xA9, 0x00, 0xF0, 0x0A]);
        cpu.reset();
        assert_eq!(cpu.step(), 2); // LDA #0 (sets Z flag)
        let cycles = cpu.step(); // BEQ +10 (branch taken, no page cross)
        assert_eq!(cycles, 3); // Base 3 cycles for taken branch, no page crossing
        assert_eq!(cpu.pc, 0x800E); // PC should be at 0x8004 + 10 = 0x800E

        // Test BNE with page crossing (backward)
        // Position BNE at $80FE so PC after fetch is $8100, branch back to $80FF
        let mem2 = ArrayMemory::new();
        let mut cpu2 = Cpu6502::new(mem2);
        cpu2.memory.load_program(0x80FC, &[0xA9, 0x01, 0xD0, 0xFF]);
        cpu2.reset();
        cpu2.pc = 0x80FC;
        assert_eq!(cpu2.step(), 2); // LDA #1 (clears Z flag) -> PC now at $80FE
                                    // BNE at $80FE: fetch opcode->$80FF, fetch offset->$8100 (old_pc for calc)
        let cycles = cpu2.step(); // BNE -1 (branch taken, crosses page backward)
        assert_eq!(cycles, 4); // Base 3 cycles + 1 for page crossing
                               // target = $8100 + (-1) = $80FF
        assert_eq!(cpu2.pc, 0x80FF);

        // Test BEQ with page crossing (forward)
        // Position BEQ so PC after fetch is $80FF, branch forward to $8101
        let mem3 = ArrayMemory::new();
        let mut cpu3 = Cpu6502::new(mem3);
        cpu3.memory.load_program(0x80FB, &[0xA9, 0x00, 0xF0, 0x02]);
        cpu3.reset();
        cpu3.pc = 0x80FB;
        assert_eq!(cpu3.step(), 2); // LDA #0 (sets Z flag) -> PC now at $80FD
                                    // BEQ at $80FD: fetch opcode->$80FE, fetch offset->$80FF (old_pc for calc)
        let cycles = cpu3.step(); // BEQ +2 (branch taken, crosses page forward)
        assert_eq!(cycles, 4); // Base 3 cycles + 1 for page crossing
                               // target = $80FF + 2 = $8101
        assert_eq!(cpu3.pc, 0x8101);

        // Test BNE with branch NOT taken (no extra cycles)
        let mem4 = ArrayMemory::new();
        let mut cpu4 = Cpu6502::new(mem4);
        cpu4.memory.load_program(0x8000, &[0xA9, 0x00, 0xD0, 0x10]);
        cpu4.reset();
        assert_eq!(cpu4.step(), 2); // LDA #0 (sets Z flag)
        let cycles = cpu4.step(); // BNE +16 (branch NOT taken because Z=1)
        assert_eq!(cycles, 2); // Only 2 cycles for branch not taken
        assert_eq!(cpu4.pc, 0x8004); // PC advances past the branch instruction
    }

    /// Memory with every cycle-exact option on, logging all bus accesses.
    struct ExactMemory {
        data: Vec<u8>,
        log: std::cell::RefCell<Vec<(u16, bool)>>,
    }

    impl Memory6502 for ExactMemory {
        const DUMMY_READS: bool = true;
        const DUMMY_WRITES: bool = true;
        const CYCLE_EXACT: bool = true;
        const DECIMAL_MODE: bool = true;

        fn read(&self, addr: u16) -> u8 {
            self.log.borrow_mut().push((addr, false));
            self.data[addr as usize]
        }

        fn write(&mut self, addr: u16, val: u8) {
            self.log.borrow_mut().push((addr, true));
            self.data[addr as usize] = val;
        }

        fn peek(&self, addr: u16) -> u8 {
            self.data[addr as usize]
        }
    }

    fn exact_cpu(program: &[u8]) -> Cpu6502<ExactMemory> {
        let mut data = vec![0u8; 0x10000];
        data[0x20F0..0x20F0 + program.len()].copy_from_slice(program);
        let mut cpu = Cpu6502::new(ExactMemory {
            data,
            log: Default::default(),
        });
        cpu.pc = 0x20F0;
        cpu
    }

    #[test]
    fn cycle_exact_bus_has_one_access_per_cycle() {
        for op in 0..=255u8 {
            for index in [0x01, 0xFF] {
                for status in [0x24, 0xE7] {
                    for operand in [0x10, 0x7F] {
                        let mut cpu = exact_cpu(&[op, operand, 0x30]);
                        // Pointer whose low byte crosses a page with index $FF
                        cpu.memory.data[0x10] = 0x80;
                        cpu.memory.data[0x7F] = 0x80;
                        cpu.x = index;
                        cpu.y = index;
                        cpu.status = status;
                        let cycles = cpu.step();
                        assert_eq!(
                            cpu.memory.log.borrow().len() as u32,
                            cycles,
                            "opcode {op:02X} index {index:02X} status {status:02X}"
                        );
                    }
                }
            }
        }
    }

    #[test]
    fn cycle_exact_jsr_and_interrupt_order() {
        let mut cpu = exact_cpu(&[0x20, 0x34, 0x12]);
        cpu.sp = 0xFF;
        cpu.step();
        assert_eq!(cpu.pc, 0x1234);
        assert_eq!(
            *cpu.memory.log.borrow(),
            [
                (0x20F0, false),
                (0x20F1, false),
                (0x01FF, false),
                (0x01FF, true),
                (0x01FE, true),
                (0x20F2, false)
            ]
        );
        assert_eq!(cpu.memory.data[0x01FF], 0x20);
        assert_eq!(cpu.memory.data[0x01FE], 0xF2);

        cpu.memory.log.borrow_mut().clear();
        cpu.trigger_nmi();
        assert_eq!(cpu.memory.log.borrow().len(), 7);
    }

    #[test]
    fn decimal_mode_adc_sbc() {
        let bcd = |v: u8| (v / 10) << 4 | (v % 10);
        for a in 0..100u8 {
            for m in 0..100u8 {
                for carry in 0..2u8 {
                    let mut cpu = exact_cpu(&[0x69, bcd(m), 0xE9, bcd(m)]);
                    cpu.a = bcd(a);
                    cpu.status = 0x28 | carry;
                    cpu.step();
                    let sum = a as u16 + m as u16 + carry as u16;
                    assert_eq!(cpu.a, bcd((sum % 100) as u8));
                    assert_eq!(cpu.status & 1 != 0, sum > 99);

                    cpu.a = bcd(a);
                    cpu.status = 0x28 | carry;
                    cpu.step();
                    let diff = a as i16 - m as i16 - (1 - carry as i16);
                    assert_eq!(cpu.a, bcd(diff.rem_euclid(100) as u8));
                    assert_eq!(cpu.status & 1 != 0, diff >= 0);
                }
            }
        }
    }

    #[test]
    fn decimal_flag_ignored_without_decimal_mode() {
        let mut cpu = Cpu6502::new(ArrayMemory::new());
        cpu.memory.load_program(0x8000, &[0x69, 0x09]);
        cpu.a = 0x09;
        cpu.status = 0x28;
        cpu.step();
        assert_eq!(cpu.a, 0x12);
    }

    #[test]
    fn opcodes_that_write_the_overflow_flag() {
        // Found by running every opcode with V clear and with V set
        for op in 0..=0xFFu8 {
            let results = [0x00, 0x40].map(|flag| {
                let mut memory = ArrayMemory::new();
                memory.load_program(0x0200, &[op, 0x10, 0x03]);
                let mut cpu = Cpu6502::new(memory);
                cpu.pc = 0x0200;
                cpu.sp = 0xF0;
                cpu.status = 0x20 | flag;
                cpu.step();
                cpu.status & 0x40
            });
            assert_eq!(writes_overflow(op), results[0] == results[1], "{op:02X}");
        }
    }
}

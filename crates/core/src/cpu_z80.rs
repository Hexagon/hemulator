//! Zilog Z80 CPU core implementation
//!
//! The Z80 extends the 8080 with additional registers and instructions.
//! This module provides a reusable Z80 implementation.
//!
//! Instructions are decoded by their bit fields rather than one by one. All
//! documented and undocumented behaviour is covered: the X/Y flags, MEMPTR, Q,
//! IXH/IXL/IYH/IYL, the DDCB/FDCB register copies and the flags of interrupted
//! block instructions. The core agrees with all of the SingleStepTests Z80 suite
//! (registers, flags, memory, I/O and cycle counts).
//!
//! For detailed CPU reference documentation, see: `docs/src/references/z80.md`

use crate::data_watch::{impl_watched, Watched};

// Z80 Flag bits
const FLAG_S: u8 = 0b10000000; // Sign
const FLAG_Z: u8 = 0b01000000; // Zero
const FLAG_Y: u8 = 0b00100000; // Undocumented bit 5 (copy of result bit 5)
const FLAG_H: u8 = 0b00010000; // Half Carry
const FLAG_X: u8 = 0b00001000; // Undocumented bit 3 (copy of result bit 3)
const FLAG_P: u8 = 0b00000100; // Parity/Overflow
const FLAG_N: u8 = 0b00000010; // Subtract (BCD)
const FLAG_C: u8 = 0b00000001; // Carry

// Mask for undocumented flag bits 3 and 5
const FLAG_XY: u8 = FLAG_X | FLAG_Y;

/// Memory interface trait for the Z80 CPU
pub trait MemoryZ80 {
    /// Read a byte from memory
    fn read(&mut self, addr: u16) -> u8;

    /// Write a byte to memory
    fn write(&mut self, addr: u16, val: u8);

    /// Read from an I/O port. All 16 address lines carry something: the upper
    /// eight are A or B, by the instruction. Most machines only use the lower.
    fn io_read(&mut self, port: u16) -> u8 {
        let _ = port;
        0xFF
    }

    /// Write to an I/O port, see [`Self::io_read`]
    fn io_write(&mut self, port: u16, val: u8) {
        let _ = (port, val);
    }

    /// T-states that devices have added with the /WAIT line since the last call.
    /// The CPU asks after each instruction.
    fn take_wait_states(&mut self) -> u32 {
        0
    }

    /// An instruction reads or writes data at `addr`, the address that the
    /// program uses. The access itself is a call of its own. Only for
    /// breakpoints: see [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _addr: u16, _is_write: bool) {}
}

impl<M: MemoryZ80 + ?Sized> MemoryZ80 for Watched<'_, M> {
    fn read(&mut self, addr: u16) -> u8 {
        self.memory.read(addr)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.memory.write(addr, val);
    }

    fn io_read(&mut self, port: u16) -> u8 {
        self.memory.io_read(port)
    }

    fn io_write(&mut self, port: u16, val: u8) {
        self.memory.io_write(port, val);
    }

    fn take_wait_states(&mut self) -> u32 {
        self.memory.take_wait_states()
    }

    fn on_access(&self, addr: u16, is_write: bool) {
        self.compare(addr.into(), 1, 0xFFFF, is_write);
    }
}

/// Zilog Z80 CPU state
#[derive(Debug)]
pub struct CpuZ80<M: MemoryZ80> {
    /// Main registers
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,

    /// Shadow registers (Z80 specific)
    pub a_prime: u8,
    pub f_prime: u8,
    pub b_prime: u8,
    pub c_prime: u8,
    pub d_prime: u8,
    pub e_prime: u8,
    pub h_prime: u8,
    pub l_prime: u8,

    /// Index registers (Z80 specific)
    pub ix: u16,
    pub iy: u16,

    /// Special registers
    pub i: u8, // Interrupt vector
    pub r: u8, // Memory refresh

    /// Stack pointer
    pub sp: u16,
    /// Program counter
    pub pc: u16,

    /// Interrupt flags
    pub iff1: bool,
    pub iff2: bool,
    pub im: u8, // Interrupt mode (0, 1, or 2)

    /// State
    pub halted: bool,
    pub cycles: u64,

    /// The previous instruction was EI or an unfinished DD/FD prefix, after which
    /// the CPU does not accept interrupts until one more instruction has run
    pub interrupts_deferred: bool,

    /// Internal MEMPTR/WZ register (visible through the X/Y flags of `BIT n,(HL)`)
    pub wz: u16,
    /// Flags written by the previous instruction, 0 if it left them alone
    /// (visible through the X/Y flags of SCF/CCF)
    pub q: u8,

    /// Wait states that the machine inserts in every M1 cycle (1 on the MSX).
    /// They are part of the T-states that the instructions return.
    pub m1_wait: u32,

    /// What is left of the instruction that a device supplies in IM 0
    supplied: Option<[u8; 4]>,
    /// M1 cycles of the current instruction
    m1_cycles: u32,

    /// Memory interface
    pub memory: M,
}

impl_watched!(
    CpuZ80<MemoryZ80>,
    dyn MemoryZ80 + '_,
    memory,
    [
        a,
        f,
        b,
        c,
        d,
        e,
        h,
        l,
        a_prime,
        f_prime,
        b_prime,
        c_prime,
        d_prime,
        e_prime,
        h_prime,
        l_prime,
        ix,
        iy,
        i,
        r,
        sp,
        pc,
        iff1,
        iff2,
        im,
        halted,
        cycles,
        interrupts_deferred,
        wz,
        q,
        m1_wait,
        supplied,
        m1_cycles,
    ]
);

/// Register pair that takes the place of HL (selected by a DD/FD prefix)
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Index {
    Hl,
    Ix,
    Iy,
}

/// S, Z, X, Y and parity flags of a value
fn szxyp(val: u8) -> u8 {
    szxy(val) | parity(val)
}

/// S, Z, X and Y flags of a value
fn szxy(val: u8) -> u8 {
    (val & (FLAG_S | FLAG_XY)) | if val == 0 { FLAG_Z } else { 0 }
}

/// `FLAG_P` if the value has an even number of set bits
fn parity(val: u8) -> u8 {
    flag_if(FLAG_P, val.count_ones().is_multiple_of(2))
}

fn flag_if(flag: u8, condition: bool) -> u8 {
    if condition {
        flag
    } else {
        0
    }
}

impl<M: MemoryZ80> CpuZ80<M> {
    /// Create a new Z80 CPU
    pub fn new(memory: M) -> Self {
        Self {
            a: 0,
            f: 0,
            b: 0,
            c: 0,
            d: 0,
            e: 0,
            h: 0,
            l: 0,
            a_prime: 0,
            f_prime: 0,
            b_prime: 0,
            c_prime: 0,
            d_prime: 0,
            e_prime: 0,
            h_prime: 0,
            l_prime: 0,
            ix: 0,
            iy: 0,
            i: 0,
            r: 0,
            sp: 0,
            pc: 0,
            iff1: false,
            iff2: false,
            im: 0,
            halted: false,
            cycles: 0,
            interrupts_deferred: false,
            wz: 0,
            q: 0,
            m1_wait: 0,
            supplied: None,
            m1_cycles: 0,
            memory,
        }
    }

    /// Reset the CPU
    pub fn reset(&mut self) {
        self.a = 0;
        self.f = 0;
        self.b = 0;
        self.c = 0;
        self.d = 0;
        self.e = 0;
        self.h = 0;
        self.l = 0;
        self.a_prime = 0;
        self.f_prime = 0;
        self.b_prime = 0;
        self.c_prime = 0;
        self.d_prime = 0;
        self.e_prime = 0;
        self.h_prime = 0;
        self.l_prime = 0;
        self.ix = 0;
        self.iy = 0;
        self.i = 0;
        self.r = 0;
        self.sp = 0;
        self.pc = 0;
        self.iff1 = false;
        self.iff2 = false;
        self.im = 0;
        self.halted = false;
        self.cycles = 0;
        self.interrupts_deferred = false;
        self.wz = 0;
        self.q = 0;
    }

    /// Execute one instruction and return the T-states it took
    pub fn step(&mut self) -> u32 {
        self.interrupts_deferred = false;

        let cycles = if self.halted {
            // A halted CPU executes NOPs
            self.refresh();
            4
        } else {
            let opcode = self.fetch_opcode();
            self.execute(opcode)
        };
        self.finish_step(cycles)
    }

    /// Add the wait states to the cycles of an instruction, and count them all
    fn finish_step(&mut self, cycles: u32) -> u32 {
        let cycles = cycles + self.take_m1_waits() + self.memory.take_wait_states();
        self.cycles += cycles as u64;
        cycles
    }

    /// Signal a maskable interrupt.
    ///
    /// Call this between instructions for as long as the /INT line is active: the
    /// interrupt is only accepted if IFF1 is set and the last instruction was not EI.
    /// Returns the T-states used to accept it, or 0 if it was not accepted.
    ///
    /// `data` is the byte on the data bus (used in IM 0 and IM 2).
    ///
    /// # Interrupt Modes
    /// - **IM 0**: `data` is the first byte of an instruction, usually RST. A
    ///   longer one needs [`Self::interrupt_with`].
    /// - **IM 1**: jump to $0038
    /// - **IM 2**: vectored, the table address is formed from I and `data`
    pub fn interrupt(&mut self, data: u8) -> u32 {
        self.interrupt_with([data, 0, 0, 0])
    }

    /// Like [`Self::interrupt`], from a device that can put a whole instruction
    /// on the data bus for IM 0. Unused bytes are ignored.
    ///
    /// The bytes replace those that the CPU would fetch, and PC stays where it
    /// is, so that a CALL returns to the interrupted program.
    pub fn interrupt_with(&mut self, instruction: [u8; 4]) -> u32 {
        let data = instruction[0];
        if !self.iff1 || self.interrupts_deferred {
            return 0;
        }

        self.halted = false;
        self.iff1 = false;
        self.iff2 = false;
        if self.im == 0 {
            self.supplied = Some(instruction);
            let opcode = self.fetch_opcode();
            // The acknowledge cycle has two wait states of its own
            let cycles = self.execute(opcode) + 2;
            self.supplied = None;
            return self.finish_step(cycles);
        }
        self.q = 0;
        self.refresh();
        self.push_u16(self.pc);

        let (target, cycles) = match self.im {
            2 => (self.read_u16(u16::from_be_bytes([self.i, data])), 19),
            _ => (0x0038, 13),
        };
        self.pc = target;
        self.wz = target;
        self.finish_step(cycles)
    }

    /// Trigger a non-maskable interrupt: jump to $0066 with IFF1 cleared.
    ///
    /// IFF2 keeps the interrupt state from before the NMI, for RETN to restore.
    /// Returns the T-states used.
    pub fn nmi(&mut self) -> u32 {
        self.halted = false;
        self.iff1 = false;
        self.q = 0;
        self.refresh();
        self.push_u16(self.pc);
        self.pc = 0x0066;
        self.wz = 0x0066;
        self.finish_step(11)
    }

    /// The registers and interrupt state for a save state (without the memory)
    pub fn save_state(&self) -> serde_json::Value {
        serde_json::json!({
            "a": self.a, "f": self.f, "b": self.b, "c": self.c,
            "d": self.d, "e": self.e, "h": self.h, "l": self.l,
            "a_prime": self.a_prime, "f_prime": self.f_prime,
            "b_prime": self.b_prime, "c_prime": self.c_prime,
            "d_prime": self.d_prime, "e_prime": self.e_prime,
            "h_prime": self.h_prime, "l_prime": self.l_prime,
            "ix": self.ix, "iy": self.iy, "i": self.i, "r": self.r,
            "sp": self.sp, "pc": self.pc,
            "iff1": self.iff1, "iff2": self.iff2, "im": self.im,
            "halted": self.halted,
            "interrupts_deferred": self.interrupts_deferred,
            "wz": self.wz, "q": self.q,
        })
    }

    /// Restore what [`Self::save_state`] returned. Missing fields keep their value.
    pub fn load_state(&mut self, state: &serde_json::Value) {
        let load_u8 = |name: &str, target: &mut u8| {
            if let Some(val) = state.get(name).and_then(|v| v.as_u64()) {
                *target = val as u8;
            }
        };
        load_u8("a", &mut self.a);
        load_u8("f", &mut self.f);
        load_u8("b", &mut self.b);
        load_u8("c", &mut self.c);
        load_u8("d", &mut self.d);
        load_u8("e", &mut self.e);
        load_u8("h", &mut self.h);
        load_u8("l", &mut self.l);
        load_u8("a_prime", &mut self.a_prime);
        load_u8("f_prime", &mut self.f_prime);
        load_u8("b_prime", &mut self.b_prime);
        load_u8("c_prime", &mut self.c_prime);
        load_u8("d_prime", &mut self.d_prime);
        load_u8("e_prime", &mut self.e_prime);
        load_u8("h_prime", &mut self.h_prime);
        load_u8("l_prime", &mut self.l_prime);
        load_u8("i", &mut self.i);
        load_u8("r", &mut self.r);
        load_u8("im", &mut self.im);
        load_u8("q", &mut self.q);

        let load_u16 = |name: &str, target: &mut u16| {
            if let Some(val) = state.get(name).and_then(|v| v.as_u64()) {
                *target = val as u16;
            }
        };
        load_u16("ix", &mut self.ix);
        load_u16("iy", &mut self.iy);
        load_u16("sp", &mut self.sp);
        load_u16("pc", &mut self.pc);
        load_u16("wz", &mut self.wz);

        let load_bool = |name: &str, target: &mut bool| {
            if let Some(val) = state.get(name).and_then(|v| v.as_bool()) {
                *target = val;
            }
        };
        load_bool("iff1", &mut self.iff1);
        load_bool("iff2", &mut self.iff2);
        load_bool("halted", &mut self.halted);
        load_bool("interrupts_deferred", &mut self.interrupts_deferred);
    }

    // ── Memory access ─────────────────────────────────────────────────────────

    /// Wait states of the M1 cycles since the last call
    fn take_m1_waits(&mut self) -> u32 {
        std::mem::take(&mut self.m1_cycles) * self.m1_wait
    }

    /// Increment the low 7 bits of the refresh register (once per M1 cycle)
    fn refresh(&mut self) {
        self.m1_cycles += 1;
        self.r = (self.r & 0x80) | (self.r.wrapping_add(1) & 0x7F);
    }

    /// Read an opcode or prefix byte (an M1 cycle)
    fn fetch_opcode(&mut self) -> u8 {
        self.refresh();
        self.fetch()
    }

    /// Read an operand byte
    fn fetch(&mut self) -> u8 {
        if let Some([first, rest @ ..]) = self.supplied {
            self.supplied = Some([rest[0], rest[1], rest[2], 0]);
            return first;
        }
        let val = self.memory.read(self.pc);
        self.pc = self.pc.wrapping_add(1);
        val
    }

    fn read(&mut self, addr: u16) -> u8 {
        self.memory.on_access(addr, false);
        self.memory.read(addr)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.memory.on_access(addr, true);
        self.memory.write(addr, val);
    }

    fn fetch_u16(&mut self) -> u16 {
        let low = self.fetch();
        let high = self.fetch();
        u16::from_le_bytes([low, high])
    }

    fn read_u16(&mut self, addr: u16) -> u16 {
        let low = self.read(addr);
        let high = self.read(addr.wrapping_add(1));
        u16::from_le_bytes([low, high])
    }

    fn write_u16(&mut self, addr: u16, val: u16) {
        let [low, high] = val.to_le_bytes();
        self.write(addr, low);
        self.write(addr.wrapping_add(1), high);
    }

    fn push_u16(&mut self, val: u16) {
        let [low, high] = val.to_le_bytes();
        self.sp = self.sp.wrapping_sub(1);
        self.write(self.sp, high);
        self.sp = self.sp.wrapping_sub(1);
        self.write(self.sp, low);
    }

    fn pop_u16(&mut self) -> u16 {
        let val = self.read_u16(self.sp);
        self.sp = self.sp.wrapping_add(2);
        val
    }

    // ── Registers ─────────────────────────────────────────────────────────────

    fn bc(&self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }

    fn set_bc(&mut self, val: u16) {
        [self.b, self.c] = val.to_be_bytes();
    }

    fn de(&self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }

    fn set_de(&mut self, val: u16) {
        [self.d, self.e] = val.to_be_bytes();
    }

    fn hl(&self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }

    fn set_hl(&mut self, val: u16) {
        [self.h, self.l] = val.to_be_bytes();
    }

    fn index(&self, index: Index) -> u16 {
        match index {
            Index::Hl => self.hl(),
            Index::Ix => self.ix,
            Index::Iy => self.iy,
        }
    }

    fn set_index(&mut self, index: Index, val: u16) {
        match index {
            Index::Hl => self.set_hl(val),
            Index::Ix => self.ix = val,
            Index::Iy => self.iy = val,
        }
    }

    /// Register selected by a 3-bit field (B, C, D, E, H, L, -, A), where H and L
    /// are the halves of the index register. Field 6 means memory and is handled
    /// by the callers.
    fn reg8(&self, reg: u8, index: Index) -> u8 {
        match reg {
            0 => self.b,
            1 => self.c,
            2 => self.d,
            3 => self.e,
            4 => (self.index(index) >> 8) as u8,
            5 => self.index(index) as u8,
            _ => self.a,
        }
    }

    fn set_reg8(&mut self, reg: u8, index: Index, val: u8) {
        match reg {
            0 => self.b = val,
            1 => self.c = val,
            2 => self.d = val,
            3 => self.e = val,
            4 => {
                let low = self.index(index) as u8;
                self.set_index(index, u16::from_be_bytes([val, low]));
            }
            5 => {
                let high = (self.index(index) >> 8) as u8;
                self.set_index(index, u16::from_be_bytes([high, val]));
            }
            _ => self.a = val,
        }
    }

    /// Register pair selected by a 2-bit field (BC, DE, HL/IX/IY, SP)
    fn reg16(&self, pair: u8, index: Index) -> u16 {
        match pair {
            0 => self.bc(),
            1 => self.de(),
            2 => self.index(index),
            _ => self.sp,
        }
    }

    fn set_reg16(&mut self, pair: u8, index: Index, val: u16) {
        match pair {
            0 => self.set_bc(val),
            1 => self.set_de(val),
            2 => self.set_index(index, val),
            _ => self.sp = val,
        }
    }

    /// Address of the memory operand: (HL), or (IX+d)/(IY+d) with `d` read from the
    /// instruction. Also returns the extra T-states of the indexed form.
    fn operand_addr(&mut self, index: Index) -> (u16, u32) {
        if index == Index::Hl {
            (self.hl(), 0)
        } else {
            let offset = self.fetch() as i8;
            self.wz = self.index(index).wrapping_add(offset as u16);
            (self.wz, 8)
        }
    }

    // ── Flags ─────────────────────────────────────────────────────────────────

    fn set_flags(&mut self, flags: u8) {
        self.f = flags;
        self.q = flags;
    }

    fn get_flag(&self, flag: u8) -> bool {
        (self.f & flag) != 0
    }

    /// Condition selected by a 3-bit field (NZ, Z, NC, C, PO, PE, P, M)
    fn condition(&self, cc: u8) -> bool {
        let flag = [FLAG_Z, FLAG_C, FLAG_P, FLAG_S][(cc >> 1) as usize & 3];
        self.get_flag(flag) == (cc & 1 != 0)
    }

    // ── Arithmetic and logic ──────────────────────────────────────────────────

    fn add_a(&mut self, val: u8, carry: u8) {
        let sum = self.a as u16 + val as u16 + carry as u16;
        let result = sum as u8;
        self.set_flags(
            szxy(result)
                | ((self.a ^ val ^ result) & FLAG_H)
                | flag_if(FLAG_P, (self.a ^ result) & (val ^ result) & 0x80 != 0)
                | flag_if(FLAG_C, sum > 0xFF),
        );
        self.a = result;
    }

    /// A - `val` - `carry` with flags, without storing the result
    fn subtract(&mut self, val: u8, carry: u8) -> u8 {
        let result = self.a.wrapping_sub(val).wrapping_sub(carry);
        self.set_flags(
            szxy(result)
                | FLAG_N
                | ((self.a ^ val ^ result) & FLAG_H)
                | flag_if(FLAG_P, (self.a ^ val) & (self.a ^ result) & 0x80 != 0)
                | flag_if(FLAG_C, (self.a as u16) < val as u16 + carry as u16),
        );
        result
    }

    /// ADD, ADC, SUB, SBC, AND, XOR, OR or CP with A
    fn alu(&mut self, operation: u8, val: u8) {
        let carry = self.f & FLAG_C;
        match operation {
            0 => self.add_a(val, 0),
            1 => self.add_a(val, carry),
            2 => self.a = self.subtract(val, 0),
            3 => self.a = self.subtract(val, carry),
            4 => {
                self.a &= val;
                self.set_flags(szxyp(self.a) | FLAG_H);
            }
            5 => {
                self.a ^= val;
                self.set_flags(szxyp(self.a));
            }
            6 => {
                self.a |= val;
                self.set_flags(szxyp(self.a));
            }
            _ => {
                // CP takes the X/Y flags from the operand
                self.subtract(val, 0);
                self.set_flags((self.f & !FLAG_XY) | (val & FLAG_XY));
            }
        }
    }

    fn inc8(&mut self, val: u8) -> u8 {
        let result = val.wrapping_add(1);
        self.set_flags(
            (self.f & FLAG_C)
                | szxy(result)
                | flag_if(FLAG_H, result & 0x0F == 0)
                | flag_if(FLAG_P, result == 0x80),
        );
        result
    }

    fn dec8(&mut self, val: u8) -> u8 {
        let result = val.wrapping_sub(1);
        self.set_flags(
            (self.f & FLAG_C)
                | szxy(result)
                | FLAG_N
                | flag_if(FLAG_H, result & 0x0F == 0x0F)
                | flag_if(FLAG_P, result == 0x7F),
        );
        result
    }

    fn add16(&mut self, a: u16, b: u16) -> u16 {
        let sum = a as u32 + b as u32;
        let result = sum as u16;
        self.wz = a.wrapping_add(1);
        self.set_flags(
            (self.f & (FLAG_S | FLAG_Z | FLAG_P))
                | ((result >> 8) as u8 & FLAG_XY)
                | (((a ^ b ^ result) >> 8) as u8 & FLAG_H)
                | flag_if(FLAG_C, sum > 0xFFFF),
        );
        result
    }

    /// ADC HL,rr or SBC HL,rr
    fn carry16(&mut self, val: u16, subtract: bool) {
        let hl = self.hl();
        let carry = (self.f & FLAG_C) as u32;
        let (wide, overflow) = if subtract {
            let wide = (hl as u32).wrapping_sub(val as u32).wrapping_sub(carry);
            (wide, (hl ^ val) & (hl ^ wide as u16))
        } else {
            let wide = hl as u32 + val as u32 + carry;
            (wide, (hl ^ wide as u16) & (val ^ wide as u16))
        };
        let result = wide as u16;
        self.wz = hl.wrapping_add(1);
        self.set_flags(
            ((result >> 8) as u8 & (FLAG_S | FLAG_XY))
                | flag_if(FLAG_Z, result == 0)
                | (((hl ^ val ^ result) >> 8) as u8 & FLAG_H)
                | flag_if(FLAG_P, overflow & 0x8000 != 0)
                | flag_if(FLAG_N, subtract)
                | flag_if(FLAG_C, wide > 0xFFFF),
        );
        self.set_hl(result);
    }

    fn daa(&mut self) {
        let mut correction = 0;
        let mut carry = self.f & FLAG_C;
        if self.get_flag(FLAG_H) || self.a & 0x0F > 9 {
            correction |= 0x06;
        }
        if carry != 0 || self.a > 0x99 {
            correction |= 0x60;
            carry = FLAG_C;
        }
        let result = if self.get_flag(FLAG_N) {
            self.a.wrapping_sub(correction)
        } else {
            self.a.wrapping_add(correction)
        };
        self.set_flags(szxyp(result) | ((self.a ^ result) & FLAG_H) | (self.f & FLAG_N) | carry);
        self.a = result;
    }

    /// RLC, RRC, RL, RR, SLA, SRA, SLL (undocumented) or SRL
    fn shift(&mut self, operation: u8, val: u8) -> u8 {
        let carry_in = self.f & FLAG_C;
        let (result, carry) = match operation {
            0 => (val.rotate_left(1), val >> 7),
            1 => (val.rotate_right(1), val & 1),
            2 => ((val << 1) | carry_in, val >> 7),
            3 => ((val >> 1) | (carry_in << 7), val & 1),
            4 => (val << 1, val >> 7),
            5 => ((val >> 1) | (val & 0x80), val & 1),
            6 => ((val << 1) | 1, val >> 7),
            _ => (val >> 1, val & 1),
        };
        self.set_flags(szxyp(result) | carry);
        result
    }

    /// BIT flags; `xy` is the value that leaks into the X/Y flags
    fn bit_test(&mut self, bit: u8, val: u8, xy: u8) {
        let tested = val & (1 << bit);
        self.set_flags(
            (self.f & FLAG_C)
                | FLAG_H
                | (tested & FLAG_S)
                | flag_if(FLAG_Z | FLAG_P, tested == 0)
                | (xy & FLAG_XY),
        );
    }

    /// Rotate/shift, RES or SET selected by a CB opcode (everything except BIT)
    fn cb_modify(&mut self, opcode: u8, val: u8) -> u8 {
        let bit = (opcode >> 3) & 7;
        match opcode >> 6 {
            0 => self.shift(bit, val),
            2 => val & !(1 << bit),
            _ => val | (1 << bit),
        }
    }

    // ── Jumps ─────────────────────────────────────────────────────────────────

    fn jump_relative(&mut self, taken: bool) -> bool {
        let offset = self.fetch() as i8;
        if taken {
            self.pc = self.pc.wrapping_add(offset as u16);
            self.wz = self.pc;
        }
        taken
    }

    fn call(&mut self, taken: bool) -> u32 {
        self.wz = self.fetch_u16();
        if taken {
            self.push_u16(self.pc);
            self.pc = self.wz;
            17
        } else {
            10
        }
    }

    fn ret(&mut self) {
        self.pc = self.pop_u16();
        self.wz = self.pc;
    }

    // ── Instruction decoding ──────────────────────────────────────────────────

    /// Execute an instruction including its prefixes and return its T-states
    fn execute(&mut self, opcode: u8) -> u32 {
        // An instruction that does not write the flags leaves Q at 0
        let previous_q = std::mem::take(&mut self.q);
        match opcode {
            0xCB => self.execute_cb(),
            0xED => self.execute_ed(),
            0xDD => self.execute_indexed(Index::Ix),
            0xFD => self.execute_indexed(Index::Iy),
            _ => self.execute_main(opcode, Index::Hl, previous_q),
        }
    }

    /// Execute what follows a DD/FD prefix
    fn execute_indexed(&mut self, index: Index) -> u32 {
        // In a run of prefixes only the last one counts. Each of the others takes
        // 4 T-states and holds off interrupts, like an instruction of its own.
        if matches!(self.memory.read(self.pc), 0xDD | 0xFD) {
            self.interrupts_deferred = true;
            return 4;
        }
        let opcode = self.fetch_opcode();
        4 + match opcode {
            0xCB => self.execute_indexed_cb(index),
            // ED instructions ignore the prefix
            0xED => self.execute_ed(),
            // The prefix has already cleared Q
            _ => self.execute_main(opcode, index, 0),
        }
    }

    /// Unprefixed instructions. With an `index` other than HL, that register
    /// replaces HL, and (HL) becomes (IX+d)/(IY+d).
    fn execute_main(&mut self, opcode: u8, index: Index, previous_q: u8) -> u32 {
        // Bit fields of the opcode: xxyyyzzz, where yyy = ppq
        let y = (opcode >> 3) & 7;
        let z = opcode & 7;
        let p = y >> 1;
        let q = y & 1;

        match opcode >> 6 {
            0 => self.execute_misc(opcode, index, previous_q),

            // HALT
            1 if opcode == 0x76 => {
                self.halted = true;
                4
            }
            // LD r,r'. H and L are the real ones when the other operand is memory.
            1 if z == 6 => {
                let (addr, extra) = self.operand_addr(index);
                let val = self.read(addr);
                self.set_reg8(y, Index::Hl, val);
                7 + extra
            }
            1 if y == 6 => {
                let (addr, extra) = self.operand_addr(index);
                self.write(addr, self.reg8(z, Index::Hl));
                7 + extra
            }
            1 => {
                self.set_reg8(y, index, self.reg8(z, index));
                4
            }

            // ALU A,r
            2 if z == 6 => {
                let (addr, extra) = self.operand_addr(index);
                let val = self.read(addr);
                self.alu(y, val);
                7 + extra
            }
            2 => {
                self.alu(y, self.reg8(z, index));
                4
            }

            _ => match (z, y) {
                // RET cc
                (0, _) => {
                    if self.condition(y) {
                        self.ret();
                        11
                    } else {
                        5
                    }
                }
                // RET
                (1, 1) => {
                    self.ret();
                    10
                }
                // EXX
                (1, 3) => {
                    std::mem::swap(&mut self.b, &mut self.b_prime);
                    std::mem::swap(&mut self.c, &mut self.c_prime);
                    std::mem::swap(&mut self.d, &mut self.d_prime);
                    std::mem::swap(&mut self.e, &mut self.e_prime);
                    std::mem::swap(&mut self.h, &mut self.h_prime);
                    std::mem::swap(&mut self.l, &mut self.l_prime);
                    4
                }
                // JP (HL)
                (1, 5) => {
                    self.pc = self.index(index);
                    4
                }
                // LD SP,HL
                (1, 7) => {
                    self.sp = self.index(index);
                    6
                }
                // POP rr
                (1, _) => {
                    let val = self.pop_u16();
                    if p == 3 {
                        [self.a, self.f] = val.to_be_bytes();
                    } else {
                        self.set_reg16(p, index, val);
                    }
                    10
                }
                // JP cc,nn
                (2, _) => {
                    self.wz = self.fetch_u16();
                    if self.condition(y) {
                        self.pc = self.wz;
                    }
                    10
                }
                // JP nn
                (3, 0) => {
                    self.pc = self.fetch_u16();
                    self.wz = self.pc;
                    10
                }
                // OUT (n),A
                (3, 2) => {
                    let port = self.fetch();
                    self.wz = u16::from_be_bytes([self.a, port.wrapping_add(1)]);
                    self.memory
                        .io_write(u16::from_be_bytes([self.a, port]), self.a);
                    11
                }
                // IN A,(n)
                (3, 3) => {
                    let port = self.fetch();
                    self.wz = u16::from_be_bytes([self.a, port]).wrapping_add(1);
                    self.a = self.memory.io_read(u16::from_be_bytes([self.a, port]));
                    11
                }
                // EX (SP),HL
                (3, 4) => {
                    let val = self.read_u16(self.sp);
                    self.write_u16(self.sp, self.index(index));
                    self.set_index(index, val);
                    self.wz = val;
                    19
                }
                // EX DE,HL (never affected by a prefix)
                (3, 5) => {
                    let (de, hl) = (self.de(), self.hl());
                    self.set_de(hl);
                    self.set_hl(de);
                    4
                }
                // DI
                (3, 6) => {
                    self.iff1 = false;
                    self.iff2 = false;
                    4
                }
                // EI
                (3, _) => {
                    self.iff1 = true;
                    self.iff2 = true;
                    self.interrupts_deferred = true;
                    4
                }
                // CALL cc,nn
                (4, _) => {
                    let taken = self.condition(y);
                    self.call(taken)
                }
                // PUSH rr
                (5, _) if q == 0 => {
                    let val = if p == 3 {
                        u16::from_be_bytes([self.a, self.f])
                    } else {
                        self.reg16(p, index)
                    };
                    self.push_u16(val);
                    11
                }
                // CALL nn (the other encodings are prefixes)
                (5, _) => self.call(true),
                // ALU A,n
                (6, _) => {
                    let val = self.fetch();
                    self.alu(y, val);
                    7
                }
                // RST
                _ => {
                    self.push_u16(self.pc);
                    self.pc = (y << 3) as u16;
                    self.wz = self.pc;
                    11
                }
            },
        }
    }

    /// Opcodes 00-3F
    fn execute_misc(&mut self, opcode: u8, index: Index, previous_q: u8) -> u32 {
        let y = (opcode >> 3) & 7;
        let p = y >> 1;
        let q = y & 1;

        match opcode & 7 {
            0 => match y {
                // NOP
                0 => 4,
                // EX AF,AF'
                1 => {
                    std::mem::swap(&mut self.a, &mut self.a_prime);
                    std::mem::swap(&mut self.f, &mut self.f_prime);
                    4
                }
                // DJNZ
                2 => {
                    self.b = self.b.wrapping_sub(1);
                    if self.jump_relative(self.b != 0) {
                        13
                    } else {
                        8
                    }
                }
                // JR, JR cc
                _ => {
                    let taken = y == 3 || self.condition(y - 4);
                    if self.jump_relative(taken) {
                        12
                    } else {
                        7
                    }
                }
            },
            // LD rr,nn
            1 if q == 0 => {
                let val = self.fetch_u16();
                self.set_reg16(p, index, val);
                10
            }
            // ADD HL,rr
            1 => {
                let result = self.add16(self.index(index), self.reg16(p, index));
                self.set_index(index, result);
                11
            }
            2 => match y {
                // LD (BC),A / LD (DE),A
                0 | 2 => {
                    let addr = self.reg16(p, index);
                    self.write(addr, self.a);
                    self.wz = u16::from_be_bytes([self.a, (addr as u8).wrapping_add(1)]);
                    7
                }
                // LD A,(BC) / LD A,(DE)
                1 | 3 => {
                    let addr = self.reg16(p, index);
                    self.a = self.read(addr);
                    self.wz = addr.wrapping_add(1);
                    7
                }
                // LD (nn),HL
                4 => {
                    let addr = self.fetch_u16();
                    self.write_u16(addr, self.index(index));
                    self.wz = addr.wrapping_add(1);
                    16
                }
                // LD HL,(nn)
                5 => {
                    let addr = self.fetch_u16();
                    let val = self.read_u16(addr);
                    self.set_index(index, val);
                    self.wz = addr.wrapping_add(1);
                    16
                }
                // LD (nn),A
                6 => {
                    let addr = self.fetch_u16();
                    self.write(addr, self.a);
                    self.wz = u16::from_be_bytes([self.a, (addr as u8).wrapping_add(1)]);
                    13
                }
                // LD A,(nn)
                _ => {
                    let addr = self.fetch_u16();
                    self.a = self.read(addr);
                    self.wz = addr.wrapping_add(1);
                    13
                }
            },
            // INC rr / DEC rr
            3 => {
                let step = if q == 0 { 1 } else { 0xFFFF };
                let val = self.reg16(p, index).wrapping_add(step);
                self.set_reg16(p, index, val);
                6
            }
            // INC r / DEC r
            z @ (4 | 5) => {
                let (addr, cycles) = if y == 6 {
                    let (addr, extra) = self.operand_addr(index);
                    (Some(addr), 11 + extra)
                } else {
                    (None, 4)
                };
                let val = match addr {
                    Some(addr) => self.read(addr),
                    None => self.reg8(y, index),
                };
                let result = if z == 4 {
                    self.inc8(val)
                } else {
                    self.dec8(val)
                };
                match addr {
                    Some(addr) => self.write(addr, result),
                    None => self.set_reg8(y, index, result),
                }
                cycles
            }
            // LD (HL),n. The indexed form reads n while it computes the address.
            6 if y == 6 => {
                let (addr, extra) = self.operand_addr(index);
                let val = self.fetch();
                self.write(addr, val);
                10 + if extra != 0 { 5 } else { 0 }
            }
            // LD r,n
            6 => {
                let val = self.fetch();
                self.set_reg8(y, index, val);
                7
            }
            _ => {
                match y {
                    // RLCA, RRCA, RLA, RRA keep S, Z and P
                    0..=3 => {
                        let kept = self.f & (FLAG_S | FLAG_Z | FLAG_P);
                        self.a = self.shift(y, self.a);
                        self.set_flags(kept | (self.f & FLAG_C) | (self.a & FLAG_XY));
                    }
                    4 => self.daa(),
                    // CPL
                    5 => {
                        self.a = !self.a;
                        self.set_flags((self.f & !FLAG_XY) | FLAG_H | FLAG_N | (self.a & FLAG_XY));
                    }
                    // SCF / CCF
                    _ => {
                        let kept = self.f & (FLAG_S | FLAG_Z | FLAG_P);
                        let xy = ((previous_q ^ self.f) | self.a) & FLAG_XY;
                        let carry = if y == 6 {
                            FLAG_C
                        } else if self.get_flag(FLAG_C) {
                            FLAG_H
                        } else {
                            FLAG_C
                        };
                        self.set_flags(kept | xy | carry);
                    }
                }
                4
            }
        }
    }

    /// CB prefix: rotates, shifts and bit operations
    fn execute_cb(&mut self) -> u32 {
        let opcode = self.fetch_opcode();
        let bit = (opcode >> 3) & 7;
        let reg = opcode & 7;
        let is_bit = opcode >> 6 == 1;

        if reg == 6 {
            let addr = self.hl();
            let val = self.read(addr);
            if is_bit {
                self.bit_test(bit, val, (self.wz >> 8) as u8);
                12
            } else {
                let result = self.cb_modify(opcode, val);
                self.write(addr, result);
                15
            }
        } else {
            let val = self.reg8(reg, Index::Hl);
            if is_bit {
                self.bit_test(bit, val, val);
            } else {
                let result = self.cb_modify(opcode, val);
                self.set_reg8(reg, Index::Hl, result);
            }
            8
        }
    }

    /// DDCB/FDCB prefix: the displacement comes before the opcode, and the result
    /// is also copied to the register in the opcode (undocumented)
    fn execute_indexed_cb(&mut self, index: Index) -> u32 {
        let (addr, _) = self.operand_addr(index);
        let opcode = self.fetch();
        let val = self.read(addr);
        if opcode >> 6 == 1 {
            self.bit_test((opcode >> 3) & 7, val, (addr >> 8) as u8);
            return 16;
        }
        let result = self.cb_modify(opcode, val);
        self.write(addr, result);
        if opcode & 7 != 6 {
            self.set_reg8(opcode & 7, Index::Hl, result);
        }
        19
    }

    /// ED prefix. Undefined opcodes are two-byte NOPs.
    fn execute_ed(&mut self) -> u32 {
        let opcode = self.fetch_opcode();
        let y = (opcode >> 3) & 7;
        let p = y >> 1;
        let q = y & 1;

        match (opcode >> 6, opcode & 7) {
            // IN r,(C); field 6 only sets the flags
            (1, 0) => {
                self.wz = self.bc().wrapping_add(1);
                let val = self.memory.io_read(self.bc());
                if y != 6 {
                    self.set_reg8(y, Index::Hl, val);
                }
                self.set_flags((self.f & FLAG_C) | szxyp(val));
                12
            }
            // OUT (C),r; field 6 writes 0
            (1, 1) => {
                self.wz = self.bc().wrapping_add(1);
                let val = if y == 6 { 0 } else { self.reg8(y, Index::Hl) };
                self.memory.io_write(self.bc(), val);
                12
            }
            // SBC HL,rr / ADC HL,rr
            (1, 2) => {
                self.carry16(self.reg16(p, Index::Hl), q == 0);
                15
            }
            // LD (nn),rr / LD rr,(nn)
            (1, 3) => {
                let addr = self.fetch_u16();
                self.wz = addr.wrapping_add(1);
                if q == 0 {
                    self.write_u16(addr, self.reg16(p, Index::Hl));
                } else {
                    let val = self.read_u16(addr);
                    self.set_reg16(p, Index::Hl, val);
                }
                20
            }
            // NEG
            (1, 4) => {
                let val = std::mem::take(&mut self.a);
                self.a = self.subtract(val, 0);
                8
            }
            // RETN / RETI
            (1, 5) => {
                self.ret();
                self.iff1 = self.iff2;
                14
            }
            // IM 0/1/2
            (1, 6) => {
                self.im = [0, 0, 1, 2][(y & 3) as usize];
                8
            }
            (1, _) => match y {
                // LD I,A
                0 => {
                    self.i = self.a;
                    9
                }
                // LD R,A
                1 => {
                    self.r = self.a;
                    9
                }
                // LD A,I / LD A,R: P/V = IFF2
                2 | 3 => {
                    self.a = if y == 2 { self.i } else { self.r };
                    self.set_flags((self.f & FLAG_C) | szxy(self.a) | flag_if(FLAG_P, self.iff2));
                    9
                }
                // RRD / RLD
                4 | 5 => {
                    let addr = self.hl();
                    let val = self.read(addr);
                    let (nibble, stored) = if y == 4 {
                        (val & 0x0F, (self.a << 4) | (val >> 4))
                    } else {
                        (val >> 4, (val << 4) | (self.a & 0x0F))
                    };
                    self.write(addr, stored);
                    self.a = (self.a & 0xF0) | nibble;
                    self.wz = addr.wrapping_add(1);
                    self.set_flags((self.f & FLAG_C) | szxyp(self.a));
                    18
                }
                _ => 8,
            },
            (2, z @ 0..=3) if y >= 4 => self.execute_block(z, y),
            _ => 8,
        }
    }

    /// Block instructions: LDx, CPx, INx, OUTx with increment/decrement and repeat
    fn execute_block(&mut self, operation: u8, y: u8) -> u32 {
        let step: u16 = if y & 1 == 0 { 1 } else { 0xFFFF };
        let hl = self.hl();
        self.set_hl(hl.wrapping_add(step));

        // `again`: the condition for the repeating forms to run once more
        let again = match operation {
            // LDI, LDD
            0 => {
                let val = self.read(hl);
                let de = self.de();
                self.write(de, val);
                self.set_de(de.wrapping_add(step));
                let count = self.bc().wrapping_sub(1);
                self.set_bc(count);
                let n = self.a.wrapping_add(val);
                self.set_flags(
                    (self.f & (FLAG_S | FLAG_Z | FLAG_C))
                        | (n & FLAG_X)
                        | ((n << 4) & FLAG_Y)
                        | flag_if(FLAG_P, count != 0),
                );
                count != 0
            }
            // CPI, CPD
            1 => {
                let val = self.read(hl);
                let result = self.a.wrapping_sub(val);
                let half = (self.a ^ val ^ result) & FLAG_H;
                let n = result.wrapping_sub(half >> 4);
                let count = self.bc().wrapping_sub(1);
                self.set_bc(count);
                self.wz = self.wz.wrapping_add(step);
                self.set_flags(
                    (self.f & FLAG_C)
                        | FLAG_N
                        | half
                        | (szxy(result) & !FLAG_XY)
                        | (n & FLAG_X)
                        | ((n << 4) & FLAG_Y)
                        | flag_if(FLAG_P, count != 0),
                );
                count != 0 && result != 0
            }
            // INI, IND, OUTI, OUTD
            _ => {
                let (val, sum) = if operation == 2 {
                    self.wz = self.bc().wrapping_add(step);
                    let val = self.memory.io_read(self.bc());
                    self.write(hl, val);
                    self.b = self.b.wrapping_sub(1);
                    (val, val as u16 + (self.wz & 0xFF))
                } else {
                    let val = self.read(hl);
                    self.b = self.b.wrapping_sub(1);
                    self.wz = self.bc().wrapping_add(step);
                    self.memory.io_write(self.bc(), val);
                    (val, val as u16 + self.l as u16)
                };
                self.set_flags(
                    szxy(self.b)
                        | flag_if(FLAG_N, val & 0x80 != 0)
                        | flag_if(FLAG_H | FLAG_C, sum > 0xFF)
                        | parity((sum as u8 & 7) ^ self.b),
                );
                self.b != 0
            }
        };

        if y < 6 || !again {
            return 16;
        }

        // Repeat: run the same instruction again. The X/Y flags leak from PC.
        self.pc = self.pc.wrapping_sub(2);
        let mut flags = (self.f & !FLAG_XY) | ((self.pc >> 8) as u8 & FLAG_XY);
        self.wz = self.pc.wrapping_add(1);
        if operation < 2 {
            // LDxR and CPxR leave the other flags alone
        } else if flags & FLAG_C != 0 {
            // The interrupted B counter update leaks into H and P/V
            let (adjusted, half) = if flags & FLAG_N != 0 {
                (self.b.wrapping_sub(1), self.b & 0x0F == 0)
            } else {
                (self.b.wrapping_add(1), self.b & 0x0F == 0x0F)
            };
            flags = (flags & !FLAG_H) | flag_if(FLAG_H, half);
            flags ^= parity(adjusted & 7) ^ FLAG_P;
        } else {
            flags ^= parity(self.b & 7) ^ FLAG_P;
        }
        self.set_flags(flags);
        21
    }
}

impl<M: MemoryZ80> crate::Cpu for CpuZ80<M> {
    fn reset(&mut self) {
        self.reset();
    }

    fn step(&mut self) -> u32 {
        self.step()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Simple test memory implementation
    struct TestMemory {
        ram: [u8; 0x10000],
    }

    impl TestMemory {
        fn new() -> Self {
            Self { ram: [0; 0x10000] }
        }

        fn with_program(program: &[u8]) -> Self {
            let mut mem = Self::new();
            mem.ram[..program.len()].copy_from_slice(program);
            mem
        }
    }

    impl MemoryZ80 for TestMemory {
        fn read(&mut self, addr: u16) -> u8 {
            self.ram[addr as usize]
        }

        fn write(&mut self, addr: u16, val: u8) {
            self.ram[addr as usize] = val;
        }
    }

    #[test]
    fn test_interrupt_im0() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.im = 0;
        cpu.iff1 = true; // Enable interrupts

        // The device supplies RST 0x10
        cpu.interrupt(0xD7);

        assert_eq!(cpu.pc, 0x0010); // Should jump to RST vector
        assert!(!cpu.iff1); // Interrupts should be disabled
        assert!(!cpu.iff2);
        assert_eq!(cpu.sp, 0xFFFC); // Stack should have PC pushed
    }

    #[test]
    fn a_device_can_supply_a_long_instruction() {
        let mut cpu = CpuZ80::new(TestMemory::new());
        cpu.reset();
        (cpu.pc, cpu.sp, cpu.im, cpu.iff1) = (0x1234, 0xFFFE, 0, true);
        // CALL $5678 returns to the interrupted program
        assert_eq!(cpu.interrupt_with([0xCD, 0x78, 0x56, 0]), 19);
        assert_eq!((cpu.pc, cpu.sp, cpu.iff1), (0x5678, 0xFFFC, false));
        assert_eq!(cpu.memory.ram[0xFFFC..0xFFFE], [0x34, 0x12]);
        // With a prefix: LD IX,$ABCD. Then the program goes on.
        cpu.iff1 = true;
        cpu.interrupt_with([0xDD, 0x21, 0xCD, 0xAB]);
        assert_eq!((cpu.ix, cpu.pc), (0xABCD, 0x5678));
        cpu.memory.ram[0x5678] = 0x3C; // INC A
        cpu.a = 1;
        cpu.step();
        assert_eq!((cpu.a, cpu.pc), (2, 0x5679));
    }

    #[test]
    fn ports_have_16_bits() {
        struct Ports([u8; 8], Vec<(u16, u8)>);
        impl MemoryZ80 for Ports {
            fn read(&mut self, addr: u16) -> u8 {
                self.0[addr as usize & 7]
            }
            fn write(&mut self, _addr: u16, _val: u8) {}
            fn io_read(&mut self, port: u16) -> u8 {
                (port >> 8) as u8 + 1
            }
            fn io_write(&mut self, port: u16, val: u8) {
                self.1.push((port, val));
            }
            fn take_wait_states(&mut self) -> u32 {
                self.1.len() as u32 * 10
            }
        }
        // OUT (n),A; OUT (C),D; IN A,(n); IN E,(C)
        let program = [0xD3, 0xFE, 0xED, 0x51, 0xDB, 0xFE, 0xED, 0x58];
        let mut cpu = CpuZ80::new(Ports(program, Vec::new()));
        (cpu.a, cpu.b, cpu.c, cpu.d) = (0x12, 0x34, 0x56, 0x78);
        assert_eq!(cpu.step(), 11 + 10);
        cpu.step();
        assert_eq!(cpu.memory.1, [(0x12FE, 0x12), (0x3456, 0x78)]);
        cpu.step();
        cpu.step();
        assert_eq!((cpu.a, cpu.e), (0x13, 0x35));
    }

    #[test]
    fn test_interrupt_im1() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.im = 1;
        cpu.iff1 = true; // Enable interrupts

        // Trigger interrupt (data byte doesn't matter in IM 1)
        cpu.interrupt(0xFF);

        assert_eq!(cpu.pc, 0x0038); // Should jump to $0038
        assert!(!cpu.iff1); // Interrupts should be disabled
        assert!(!cpu.iff2);
        assert_eq!(cpu.sp, 0xFFFC); // Stack should have PC pushed
    }

    #[test]
    fn test_interrupt_im2() {
        let mut memory = TestMemory::new();
        // Set up interrupt vector table at $8000
        memory.ram[0x80FF] = 0x34; // Low byte of handler address
        memory.ram[0x8100] = 0x12; // High byte of handler address

        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x5678;
        cpu.sp = 0xFFFE;
        cpu.im = 2;
        cpu.i = 0x80; // Interrupt vector high byte
        cpu.iff1 = true; // Enable interrupts

        // Trigger interrupt with device byte 0xFF (bit 0 is not masked: uses $80FF)
        cpu.interrupt(0xFF);

        assert_eq!(cpu.pc, 0x1234); // Should jump to handler at $1234
        assert!(!cpu.iff1); // Interrupts should be disabled
        assert!(!cpu.iff2);
        assert_eq!(cpu.sp, 0xFFFC); // Stack should have PC pushed
    }

    #[test]
    fn test_interrupt_disabled() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.im = 1;
        cpu.iff1 = false; // Interrupts disabled

        // Try to trigger interrupt
        cpu.interrupt(0xFF);

        // PC should not change
        assert_eq!(cpu.pc, 0x1234);
        assert_eq!(cpu.sp, 0xFFFE); // Stack should not change
    }

    #[test]
    fn test_interrupt_exits_halt() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.im = 1;
        cpu.iff1 = true;
        cpu.halted = true; // CPU is halted

        // Trigger interrupt
        cpu.interrupt(0xFF);

        assert!(!cpu.halted); // Should exit halt state
        assert_eq!(cpu.pc, 0x0038); // Should jump to interrupt vector
    }

    #[test]
    fn test_nmi() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.iff1 = true; // Interrupts enabled
        cpu.iff2 = true;

        // Trigger NMI
        cpu.nmi();

        assert_eq!(cpu.pc, 0x0066); // Should jump to $0066
        assert!(!cpu.iff1); // IFF1 should be disabled
        assert!(cpu.iff2); // IFF2 should save previous IFF1 state (true)
        assert_eq!(cpu.sp, 0xFFFC); // Stack should have PC pushed
    }

    #[test]
    fn test_nmi_when_interrupts_disabled() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.iff1 = false; // Interrupts disabled

        // Trigger NMI (should still work)
        cpu.nmi();

        assert_eq!(cpu.pc, 0x0066); // Should jump to $0066
        assert!(!cpu.iff1); // IFF1 should be disabled
        assert!(!cpu.iff2); // IFF2 should save previous IFF1 state (false)
        assert_eq!(cpu.sp, 0xFFFC); // Stack should have PC pushed
    }

    #[test]
    fn test_nmi_exits_halt() {
        let memory = TestMemory::new();
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.pc = 0x1234;
        cpu.sp = 0xFFFE;
        cpu.halted = true; // CPU is halted

        // Trigger NMI
        cpu.nmi();

        assert!(!cpu.halted); // Should exit halt state
        assert_eq!(cpu.pc, 0x0066); // Should jump to NMI vector
    }

    #[test]
    fn test_ei_accepts_interrupt_after_next_instruction() {
        let program = [0xFB, 0x00]; // EI, NOP
        let mut cpu = CpuZ80::new(TestMemory::with_program(&program));
        cpu.im = 1;

        cpu.step(); // EI
        assert_eq!(cpu.interrupt(0xFF), 0);
        assert_eq!(cpu.pc, 1);

        cpu.step(); // NOP
        assert_eq!(cpu.interrupt(0xFF), 13);
        assert_eq!(cpu.pc, 0x0038);
    }

    #[test]
    fn test_ei_di_never_accepts_interrupt() {
        let program = [0xFB, 0xF3, 0x00]; // EI, DI, NOP
        let mut cpu = CpuZ80::new(TestMemory::with_program(&program));
        for _ in 0..3 {
            cpu.step();
            assert_eq!(cpu.interrupt(0xFF), 0);
        }
        assert_eq!(cpu.pc, 3);
    }

    #[test]
    fn test_m1_wait_states() {
        // NOP; LD (IX+1),2; SET 0,(IX+1); NOP
        let program = [0x00, 0xDD, 0x36, 1, 2, 0xDD, 0xCB, 1, 0xC6, 0x00];
        let times = |wait| {
            let mut cpu = CpuZ80::new(TestMemory::with_program(&program));
            cpu.ix = 0x8000;
            cpu.m1_wait = wait;
            [0; 4].map(|_| cpu.step())
        };
        assert_eq!(times(0), [4, 19, 23, 4]);
        assert_eq!(times(1), [5, 21, 25, 5]);
    }

    #[test]
    fn test_nested_nmi_keeps_interrupt_state() {
        let mut cpu = CpuZ80::new(TestMemory::new());
        cpu.iff1 = true;
        cpu.iff2 = true;
        cpu.nmi();
        cpu.nmi();
        assert!(!cpu.iff1);
        assert!(cpu.iff2);
    }

    #[test]
    fn test_daa_all_bcd_additions_and_subtractions() {
        let bcd = |n: u8| (n / 10) << 4 | (n % 10);
        for x in 0..100u8 {
            for y in 0..100u8 {
                // ADD A,B / DAA
                let mut cpu = CpuZ80::new(TestMemory::with_program(&[0x80, 0x27]));
                (cpu.a, cpu.b) = (bcd(x), bcd(y));
                cpu.step();
                cpu.step();
                assert_eq!(cpu.a, bcd((x + y) % 100), "{x} + {y}");
                assert_eq!(cpu.get_flag(FLAG_C), x + y > 99, "{x} + {y}");
                // SUB B / DAA
                let mut cpu = CpuZ80::new(TestMemory::with_program(&[0x90, 0x27]));
                (cpu.a, cpu.b) = (bcd(x), bcd(y));
                cpu.step();
                cpu.step();
                assert_eq!(cpu.a, bcd((100 + x - y) % 100), "{x} - {y}");
                assert_eq!(cpu.get_flag(FLAG_C), x < y, "{x} - {y}");
            }
        }
    }

    #[test]
    fn test_refresh_counts_opcode_fetches_only() {
        // LD A,n (1 fetch), LD IX,nn (2), LD (IX+d),n (2), RLC (IX+d) (2)
        let program = [
            0x3E, 0x00, 0xDD, 0x21, 0x00, 0x80, 0xDD, 0x36, 0x00, 0x00, 0xDD, 0xCB, 0x00, 0x06,
        ];
        let mut cpu = CpuZ80::new(TestMemory::with_program(&program));
        let cycles: Vec<u32> = (0..4).map(|_| cpu.step()).collect();
        assert_eq!(cpu.r, 7);
        assert_eq!(cycles, [7, 14, 19, 23]);
    }

    #[test]
    fn test_indexed_bit_operation_copies_result_to_register() {
        // SET 0,(IX+1),B
        let mut mem = TestMemory::with_program(&[0xDD, 0xCB, 0x01, 0xC0]);
        mem.ram[0x8001] = 0x10;
        let mut cpu = CpuZ80::new(mem);
        cpu.ix = 0x8000;
        cpu.step();
        assert_eq!(cpu.memory.ram[0x8001], 0x11);
        assert_eq!(cpu.b, 0x11);
    }

    #[test]
    fn test_di_instruction() {
        let program = [0xF3]; // DI instruction
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.reset();
        cpu.iff1 = true;
        cpu.iff2 = true;

        cpu.step();

        assert!(!cpu.iff1); // Interrupts should be disabled
        assert!(!cpu.iff2);
    }

    // ── IX half-register undocumented instructions ────────────────────────────

    #[test]
    fn test_ix_half_registers_load() {
        // LD IXH, n (DD 26 nn) and LD IXL, n (DD 2E nn)
        let program = [
            0xDD, 0x26, 0x12, // LD IXH,$12
            0xDD, 0x2E, 0x34, // LD IXL,$34
        ];
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.step();
        assert_eq!((cpu.ix >> 8) as u8, 0x12);
        cpu.step();
        assert_eq!((cpu.ix & 0xFF) as u8, 0x34);
        assert_eq!(cpu.ix, 0x1234);
    }

    #[test]
    fn test_ix_half_register_ld_b_ixh() {
        // LD B, IXH (DD 44)
        let program = [0xDD, 0x44];
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.ix = 0xABCD;
        cpu.step();
        assert_eq!(cpu.b, 0xAB);
    }

    #[test]
    fn test_ix_half_register_ld_ixh_a() {
        // LD IXH, A (DD 67)
        let program = [0xDD, 0x67];
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.a = 0x42;
        cpu.ix = 0x0000;
        cpu.step();
        assert_eq!((cpu.ix >> 8) as u8, 0x42);
    }

    #[test]
    fn test_ix_half_register_add_a_ixh() {
        // ADD A, IXH (DD 84)
        let program = [0xDD, 0x84];
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.a = 0x10;
        cpu.ix = 0x0500; // IXH = 0x05
        cpu.step();
        assert_eq!(cpu.a, 0x15);
    }

    // ── IY half-register undocumented instructions ────────────────────────────

    #[test]
    fn test_iy_half_registers() {
        // LD IYH, n (FD 26) and LD A, IYL (FD 7D)
        let program = [
            0xFD, 0x26, 0x56, // LD IYH,$56
            0xFD, 0x2E, 0x78, // LD IYL,$78
            0xFD, 0x7D, // LD A,IYL
        ];
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.step();
        assert_eq!((cpu.iy >> 8) as u8, 0x56);
        cpu.step();
        assert_eq!((cpu.iy & 0xFF) as u8, 0x78);
        cpu.step();
        assert_eq!(cpu.a, 0x78);
    }

    // ── ED undocumented instructions ──────────────────────────────────────────

    #[test]
    fn test_ed_in_f_c_undocumented() {
        // IN F,(C) (ED 70) – reads from port C, sets flags, discards result.
        struct IoMem([u8; 0x10000]);
        impl MemoryZ80 for IoMem {
            fn read(&mut self, a: u16) -> u8 {
                self.0[a as usize]
            }
            fn write(&mut self, a: u16, v: u8) {
                self.0[a as usize] = v;
            }
            fn io_read(&mut self, _port: u16) -> u8 {
                0x42
            }
        }
        let mut mem = IoMem([0; 0x10000]);
        mem.0[0] = 0xED;
        mem.0[1] = 0x70;
        let mut cpu = CpuZ80::new(mem);
        cpu.c = 0x00;
        cpu.step();
        // A should be unchanged (result discarded), but Z flag should be clear
        // (0x42 is non-zero → Z=0).
        assert_eq!(cpu.a, 0x00);
        assert!(!cpu.get_flag(FLAG_Z));
    }

    #[test]
    fn test_ed_out_c_0_undocumented() {
        // OUT (C),0 (ED 71) – writes 0 to port; ensure it executes without panic.
        let program = [0xED, 0x71];
        let memory = TestMemory::with_program(&program);
        let mut cpu = CpuZ80::new(memory);
        cpu.c = 0x7E;
        let cycles = cpu.step();
        assert_eq!(cycles, 12);
    }

    #[test]
    fn test_ed_neg_mirrors() {
        // NEG mirrors (0x4C, 0x54, … 0x7C) should all negate A.
        for &op in &[0x4Cu8, 0x54, 0x5C, 0x64, 0x6C, 0x74, 0x7C] {
            let mut mem = TestMemory::new();
            mem.ram[0] = 0xED;
            mem.ram[1] = op;
            let mut cpu = CpuZ80::new(mem);
            cpu.a = 5;
            cpu.step();
            assert_eq!(cpu.a, 0xFBu8, "NEG mirror 0xED {:02X} failed", op);
        }
    }

    #[test]
    fn test_ed_im_mirrors() {
        // IM 0 mirrors (0x4E, 0x66, 0x6E)
        for &op in &[0x4Eu8, 0x66, 0x6E] {
            let mut mem = TestMemory::new();
            mem.ram[0] = 0xED;
            mem.ram[1] = op;
            let mut cpu = CpuZ80::new(mem);
            cpu.im = 2;
            cpu.step();
            assert_eq!(cpu.im, 0, "IM 0 mirror 0xED {:02X} failed", op);
        }
        // IM 1 mirror (0x76)
        {
            let program = [0xED, 0x76];
            let mem = TestMemory::with_program(&program);
            let mut cpu = CpuZ80::new(mem);
            cpu.im = 0;
            cpu.step();
            assert_eq!(cpu.im, 1);
        }
        // IM 2 mirror (0x7E)
        {
            let program = [0xED, 0x7E];
            let mem = TestMemory::with_program(&program);
            let mut cpu = CpuZ80::new(mem);
            cpu.im = 0;
            cpu.step();
            assert_eq!(cpu.im, 2);
        }
    }

    #[test]
    fn test_ed_retn_mirrors() {
        // RETN mirrors (0x55, 0x65, 0x75) should return from NMI and restore IFF1.
        for &op in &[0x55u8, 0x65, 0x75] {
            let mut mem = TestMemory::new();
            mem.ram[0] = 0xED;
            mem.ram[1] = op;
            // push return address 0x1234 on stack
            mem.ram[0xFFFE] = 0x34;
            mem.ram[0xFFFF] = 0x12;
            let mut cpu = CpuZ80::new(mem);
            cpu.sp = 0xFFFE;
            cpu.iff1 = false;
            cpu.iff2 = true; // IFF2 saved state
            cpu.step();
            assert_eq!(cpu.pc, 0x1234, "RETN mirror 0xED {:02X} failed", op);
            assert!(cpu.iff1, "IFF1 not restored for RETN mirror {:02X}", op);
        }
    }
}

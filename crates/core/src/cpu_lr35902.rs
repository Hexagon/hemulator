//! Sharp LR35902 CPU core (SM83), the CPU of the Game Boy and Game Boy Color
//!
//! Every machine cycle is one call to the bus: a read, a write or an idle
//! cycle. The bus advances the other hardware in it, so each access sees the
//! hardware at the right time.
//!
//! For detailed CPU reference documentation, see `docs/src/references/lr35902.md`.

use crate::data_watch::{impl_watched, Watched};
use serde::{Deserialize, Serialize};

/// What the CPU is connected to. Each access takes one machine cycle.
pub trait MemoryLr35902 {
    fn read(&mut self, addr: u16) -> u8;

    fn write(&mut self, addr: u16, val: u8);

    /// A machine cycle without an access
    fn idle(&mut self);

    /// A machine cycle in which the CPU counts a 16-bit register up or down. The
    /// register is on the address bus then, which disturbs the sprite memory of
    /// the first Game Boy.
    fn count(&mut self, _addr: u16) {
        self.idle();
    }

    /// A read in which the CPU counts the address too
    fn read_counting(&mut self, addr: u16) -> u8 {
        self.read(addr)
    }

    /// The enabled interrupts, bit 0 being the most urgent. Takes no time.
    fn enabled_interrupts(&self) -> u8;

    /// The requested interrupts, whether enabled or not. Takes no time.
    fn requested_interrupts(&self) -> u8;

    fn pending_interrupts(&self) -> u8 {
        self.enabled_interrupts() & self.requested_interrupts()
    }

    /// The CPU starts to serve the interrupt with this bit number.
    fn acknowledge_interrupt(&mut self, number: u8);

    /// STOP was executed. True if it changed the speed and the CPU goes on.
    fn stop(&mut self) -> bool {
        false
    }

    /// Wait for a machine cycle while the CPU is stopped. True if it wakes up.
    fn wait_stopped(&mut self) -> bool {
        self.idle();
        self.pending_interrupts() != 0
    }

    /// Read in a machine cycle while the CPU is halted. It reads the next
    /// instruction all the time.
    fn read_halted(&mut self, addr: u16) -> u8 {
        self.read(addr)
    }

    /// An instruction reads or writes data at `addr`, the address that the
    /// program uses. The access itself is a call of its own. Only for
    /// breakpoints: see [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _addr: u16, _is_write: bool) {}
}

impl<M: MemoryLr35902 + ?Sized> MemoryLr35902 for Watched<'_, M> {
    fn read(&mut self, addr: u16) -> u8 {
        self.memory.read(addr)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.memory.write(addr, val);
    }

    fn idle(&mut self) {
        self.memory.idle();
    }

    fn count(&mut self, addr: u16) {
        self.memory.count(addr);
    }

    fn read_counting(&mut self, addr: u16) -> u8 {
        self.memory.read_counting(addr)
    }

    fn enabled_interrupts(&self) -> u8 {
        self.memory.enabled_interrupts()
    }

    fn requested_interrupts(&self) -> u8 {
        self.memory.requested_interrupts()
    }

    fn pending_interrupts(&self) -> u8 {
        self.memory.pending_interrupts()
    }

    fn acknowledge_interrupt(&mut self, number: u8) {
        self.memory.acknowledge_interrupt(number);
    }

    fn stop(&mut self) -> bool {
        self.memory.stop()
    }

    fn wait_stopped(&mut self) -> bool {
        self.memory.wait_stopped()
    }

    fn read_halted(&mut self, addr: u16) -> u8 {
        self.memory.read_halted(addr)
    }

    fn on_access(&self, addr: u16, is_write: bool) {
        self.compare(addr.into(), 1, 0xFFFF, is_write);
    }
}

/// Bits of F
pub mod flags {
    /// Zero
    pub const Z: u8 = 0x80;
    /// The last operation was a subtraction (for DAA)
    pub const N: u8 = 0x40;
    /// Carry from bit 3 (for DAA)
    pub const H: u8 = 0x20;
    /// Carry
    pub const C: u8 = 0x10;
}
use flags::{C, H, N, Z};

/// Why the CPU does not execute instructions
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Mode {
    #[default]
    Running,
    /// Until an interrupt is requested
    Halted,
    /// HALT ended without serving the interrupt, and this opcode was read
    Woken(u8),
    /// Until the hardware wakes it up
    Stopped,
    /// Forever, after an opcode that does not exist
    Locked,
}

/// Registers and internal state
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
pub struct Registers {
    pub a: u8,
    pub f: u8,
    pub b: u8,
    pub c: u8,
    pub d: u8,
    pub e: u8,
    pub h: u8,
    pub l: u8,
    pub sp: u16,
    pub pc: u16,
    /// Interrupts are served
    pub ime: bool,
    /// EI takes effect after the next instruction
    pub is_ime_next: bool,
    pub mode: Mode,
    /// The next fetch does not count PC up, a bug of HALT
    pub is_pc_stuck: bool,
}

impl Registers {
    /// Whether the next step does not execute the instruction at PC
    pub fn is_waiting(&self) -> bool {
        !matches!(self.mode, Mode::Running | Mode::Woken(_))
    }

    pub fn af(&self) -> u16 {
        u16::from_be_bytes([self.a, self.f])
    }

    pub fn bc(&self) -> u16 {
        u16::from_be_bytes([self.b, self.c])
    }

    pub fn de(&self) -> u16 {
        u16::from_be_bytes([self.d, self.e])
    }

    pub fn hl(&self) -> u16 {
        u16::from_be_bytes([self.h, self.l])
    }

    pub fn set_af(&mut self, val: u16) {
        self.a = (val >> 8) as u8;
        // The lower bits do not exist.
        self.f = val as u8 & 0xF0;
    }

    pub fn set_bc(&mut self, val: u16) {
        [self.b, self.c] = val.to_be_bytes();
    }

    pub fn set_de(&mut self, val: u16) {
        [self.d, self.e] = val.to_be_bytes();
    }

    pub fn set_hl(&mut self, val: u16) {
        [self.h, self.l] = val.to_be_bytes();
    }
}

/// The CPU
#[derive(Debug)]
pub struct CpuLr35902<M: MemoryLr35902> {
    pub regs: Registers,
    pub memory: M,
}

impl_watched!(
    CpuLr35902<MemoryLr35902>,
    dyn MemoryLr35902 + '_,
    memory,
    [regs]
);

impl<M: MemoryLr35902> CpuLr35902<M> {
    /// All registers are zero, as when the power comes on.
    pub fn new(memory: M) -> Self {
        Self {
            regs: Registers::default(),
            memory,
        }
    }

    /// Execute an instruction, begin to serve an interrupt, or wait for one
    /// machine cycle.
    pub fn step(&mut self) {
        let opcode = match self.regs.mode {
            Mode::Running => self.memory.read(self.regs.pc),
            Mode::Halted => {
                let opcode = self.memory.read_halted(self.regs.pc);
                if self.memory.pending_interrupts() == 0 {
                    return;
                }
                if !self.regs.ime {
                    // The instruction is a step of its own
                    self.regs.mode = Mode::Woken(opcode);
                    return;
                }
                self.regs.mode = Mode::Running;
                opcode
            }
            Mode::Woken(opcode) => {
                self.regs.mode = Mode::Running;
                opcode
            }
            Mode::Stopped => {
                if self.memory.wait_stopped() {
                    self.regs.mode = Mode::Running;
                }
                return;
            }
            Mode::Locked => {
                self.memory.idle();
                return;
            }
        };
        // An interrupt that comes in time for the fetch still replaces the
        // instruction.
        if self.regs.ime && self.memory.pending_interrupts() != 0 {
            self.serve_interrupt();
            return;
        }
        if std::mem::take(&mut self.regs.is_ime_next) {
            self.regs.ime = true;
        }
        if !std::mem::take(&mut self.regs.is_pc_stuck) {
            self.regs.pc = self.regs.pc.wrapping_add(1);
        }
        self.execute(opcode);
    }

    fn serve_interrupt(&mut self) {
        self.regs.ime = false;
        self.regs.is_ime_next = false;
        self.memory.count(self.regs.pc);
        // The upper half can end up in the register for enabled interrupts,
        // and that still changes which one is served.
        let [upper, lower] = self.regs.pc.to_be_bytes();
        self.push(upper);
        let enabled = self.memory.enabled_interrupts();
        self.push(lower);
        let number = (self.memory.requested_interrupts() & enabled).trailing_zeros() as u8;
        self.regs.pc = if number < 8 {
            self.memory.acknowledge_interrupt(number);
            0x40 + number as u16 * 8
        } else {
            0
        };
        self.memory.idle();
    }

    // --- Accesses ---

    fn fetch(&mut self) -> u8 {
        let val = self.memory.read(self.regs.pc);
        self.regs.pc = self.regs.pc.wrapping_add(1);
        val
    }

    fn fetch_16(&mut self) -> u16 {
        let lower = self.fetch();
        u16::from_le_bytes([lower, self.fetch()])
    }

    fn read(&mut self, addr: u16) -> u8 {
        self.memory.on_access(addr, false);
        self.memory.read(addr)
    }

    fn read_counting(&mut self, addr: u16) -> u8 {
        self.memory.on_access(addr, false);
        self.memory.read_counting(addr)
    }

    fn write(&mut self, addr: u16, val: u8) {
        self.memory.on_access(addr, true);
        self.memory.write(addr, val);
    }

    fn push(&mut self, val: u8) {
        self.regs.sp = self.regs.sp.wrapping_sub(1);
        self.write(self.regs.sp, val);
    }

    /// The stack pointer counts down in an idle cycle first.
    fn push_16(&mut self, val: u16) {
        self.memory.count(self.regs.sp);
        let [upper, lower] = val.to_be_bytes();
        self.push(upper);
        self.push(lower);
    }

    fn pop_16(&mut self) -> u16 {
        let sp = self.regs.sp;
        self.regs.sp = sp.wrapping_add(2);
        let lower = self.read_counting(sp);
        u16::from_le_bytes([lower, self.read(sp.wrapping_add(1))])
    }

    /// Operand by its number in the opcode: B, C, D, E, H, L, (HL), A
    fn operand(&mut self, number: u8) -> u8 {
        match number {
            0 => self.regs.b,
            1 => self.regs.c,
            2 => self.regs.d,
            3 => self.regs.e,
            4 => self.regs.h,
            5 => self.regs.l,
            6 => self.read(self.regs.hl()),
            _ => self.regs.a,
        }
    }

    fn set_operand(&mut self, number: u8, val: u8) {
        match number {
            0 => self.regs.b = val,
            1 => self.regs.c = val,
            2 => self.regs.d = val,
            3 => self.regs.e = val,
            4 => self.regs.h = val,
            5 => self.regs.l = val,
            6 => self.write(self.regs.hl(), val),
            _ => self.regs.a = val,
        }
    }

    /// Register pair by its number in the opcode: BC, DE, HL, SP
    fn pair(&self, number: u8) -> u16 {
        match number {
            0 => self.regs.bc(),
            1 => self.regs.de(),
            2 => self.regs.hl(),
            _ => self.regs.sp,
        }
    }

    fn set_pair(&mut self, number: u8, val: u16) {
        match number {
            0 => self.regs.set_bc(val),
            1 => self.regs.set_de(val),
            2 => self.regs.set_hl(val),
            _ => self.regs.sp = val,
        }
    }

    /// Address of the loads between A and memory: (BC), (DE), (HL+), (HL-)
    fn indirect(&mut self, number: u8) -> u16 {
        if number < 2 {
            return self.pair(number);
        }
        let addr = self.regs.hl();
        let step = if number == 2 { 1 } else { 0xFFFF };
        self.regs.set_hl(addr.wrapping_add(step));
        addr
    }

    // --- Flags ---

    fn flag(&self, flag: u8) -> bool {
        self.regs.f & flag != 0
    }

    fn set_flags(&mut self, zero: bool, subtract: bool, half: bool, carry: bool) {
        self.regs.f =
            (zero as u8) << 7 | (subtract as u8) << 6 | (half as u8) << 5 | (carry as u8) << 4;
    }

    /// Condition by its number in the opcode: NZ, Z, NC, C
    fn condition(&self, number: u8) -> bool {
        let flag = if number & 2 == 0 { Z } else { C };
        self.flag(flag) == (number & 1 != 0)
    }

    // --- Execution ---

    fn execute(&mut self, opcode: u8) {
        let (y, z) = (opcode >> 3 & 7, opcode & 7);
        match opcode >> 6 {
            0 => self.execute_first_quarter(y, z),
            1 if opcode == 0x76 => self.halt(),
            1 => {
                let val = self.operand(z);
                self.set_operand(y, val);
            }
            2 => {
                let val = self.operand(z);
                self.calculate(y, val);
            }
            _ => self.execute_last_quarter(y, z),
        }
    }

    fn execute_first_quarter(&mut self, y: u8, z: u8) {
        let pair = y >> 1;
        match (z, y & 1) {
            (0, _) => match y {
                0 => {}
                1 => {
                    let addr = self.fetch_16();
                    let [upper, lower] = self.regs.sp.to_be_bytes();
                    self.write(addr, lower);
                    self.write(addr.wrapping_add(1), upper);
                }
                2 => self.stop(),
                _ => {
                    let offset = self.fetch() as i8;
                    if y == 3 || self.condition(y - 4) {
                        self.memory.idle();
                        self.regs.pc = self.regs.pc.wrapping_add_signed(offset as i16);
                    }
                }
            },
            (1, 0) => {
                let val = self.fetch_16();
                self.set_pair(pair, val);
            }
            (1, _) => {
                let (hl, val) = (self.regs.hl(), self.pair(pair));
                let (sum, carry) = hl.overflowing_add(val);
                let half = (hl & 0xFFF) + (val & 0xFFF) > 0xFFF;
                self.set_flags(self.flag(Z), false, half, carry);
                self.regs.set_hl(sum);
                self.memory.idle();
            }
            (2, 0) => {
                let addr = self.indirect(pair);
                self.write(addr, self.regs.a);
            }
            (2, _) => {
                let addr = self.indirect(pair);
                self.regs.a = if pair < 2 {
                    self.read(addr)
                } else {
                    self.read_counting(addr)
                };
            }
            (3, is_down) => {
                let val = self.pair(pair);
                self.memory.count(val);
                let step = if is_down == 0 { 1 } else { 0xFFFF };
                self.set_pair(pair, val.wrapping_add(step));
            }
            (4, _) => {
                let val = self.operand(y).wrapping_add(1);
                self.set_flags(val == 0, false, val & 15 == 0, self.flag(C));
                self.set_operand(y, val);
            }
            (5, _) => {
                let val = self.operand(y).wrapping_sub(1);
                self.set_flags(val == 0, true, val & 15 == 15, self.flag(C));
                self.set_operand(y, val);
            }
            (6, _) => {
                let val = self.fetch();
                self.set_operand(y, val);
            }
            _ => match y {
                0..=3 => {
                    self.regs.a = self.shift(y, self.regs.a);
                    self.regs.f &= !Z;
                }
                4 => self.adjust(),
                5 => {
                    self.regs.a = !self.regs.a;
                    self.regs.f |= N | H;
                }
                6 => self.set_flags(self.flag(Z), false, false, true),
                _ => self.set_flags(self.flag(Z), false, false, !self.flag(C)),
            },
        }
    }

    fn execute_last_quarter(&mut self, y: u8, z: u8) {
        match (z, y) {
            (0, 0..=3) => {
                self.memory.idle();
                if self.condition(y) {
                    self.regs.pc = self.pop_16();
                    self.memory.idle();
                }
            }
            (0, 4) => {
                let addr = 0xFF00 | self.fetch() as u16;
                self.write(addr, self.regs.a);
            }
            (0, 5) => {
                let sum = self.add_to_sp();
                self.memory.idle();
                self.memory.idle();
                self.regs.sp = sum;
            }
            (0, 6) => {
                let addr = 0xFF00 | self.fetch() as u16;
                self.regs.a = self.read(addr);
            }
            (0, _) => {
                let sum = self.add_to_sp();
                self.memory.idle();
                self.regs.set_hl(sum);
            }
            (1, 1 | 3) => {
                self.regs.pc = self.pop_16();
                self.memory.idle();
                self.regs.ime |= y == 3;
            }
            (1, 5) => self.regs.pc = self.regs.hl(),
            (1, 7) => {
                self.memory.count(self.regs.hl());
                self.regs.sp = self.regs.hl();
            }
            (1, _) => {
                let val = self.pop_16();
                match y {
                    6 => self.regs.set_af(val),
                    _ => self.set_pair(y >> 1, val),
                }
            }
            (2, 0..=3) => {
                let addr = self.fetch_16();
                if self.condition(y) {
                    self.memory.idle();
                    self.regs.pc = addr;
                }
            }
            (2, _) => {
                let addr = if y & 1 == 0 {
                    0xFF00 | self.regs.c as u16
                } else {
                    self.fetch_16()
                };
                if y < 6 {
                    self.write(addr, self.regs.a);
                } else {
                    self.regs.a = self.read(addr);
                }
            }
            (3, 0) => {
                let addr = self.fetch_16();
                self.memory.idle();
                self.regs.pc = addr;
            }
            (3, 1) => {
                let opcode = self.fetch();
                self.execute_bits(opcode);
            }
            (3, 6) => {
                self.regs.ime = false;
                self.regs.is_ime_next = false;
            }
            (3, 7) => self.regs.is_ime_next = !self.regs.ime,
            (4, 0..=3) | (5, 1) => {
                let addr = self.fetch_16();
                if z == 5 || self.condition(y) {
                    self.push_16(self.regs.pc);
                    self.regs.pc = addr;
                }
            }
            (5, 0 | 2 | 4) => self.push_16(self.pair(y >> 1)),
            (5, 6) => self.push_16(self.regs.af()),
            (6, _) => {
                let val = self.fetch();
                self.calculate(y, val);
            }
            (7, _) => {
                self.push_16(self.regs.pc);
                self.regs.pc = y as u16 * 8;
            }
            _ => self.regs.mode = Mode::Locked,
        }
    }

    /// Opcodes after the prefix $CB
    fn execute_bits(&mut self, opcode: u8) {
        let (y, z) = (opcode >> 3 & 7, opcode & 7);
        let val = self.operand(z);
        let result = match opcode >> 6 {
            0 => self.shift(y, val),
            1 => {
                self.set_flags(val >> y & 1 == 0, false, true, self.flag(C));
                return;
            }
            2 => val & !(1 << y),
            _ => val | 1 << y,
        };
        self.set_operand(z, result);
    }

    /// Arithmetic with A by its number in the opcode: ADD, ADC, SUB, SBC, AND,
    /// XOR, OR, CP
    fn calculate(&mut self, operation: u8, val: u8) {
        let a = self.regs.a;
        let carry = (operation & 5 == 1 && self.flag(C)) as u8;
        let result = match operation {
            0 | 1 => {
                let sum = a as u16 + val as u16 + carry as u16;
                let half = (a & 15) + (val & 15) + carry > 15;
                self.set_flags(sum as u8 == 0, false, half, sum > 0xFF);
                sum as u8
            }
            4 => a & val,
            5 => a ^ val,
            6 => a | val,
            _ => {
                let difference = a.wrapping_sub(val).wrapping_sub(carry);
                let half = (a & 15) < (val & 15) + carry;
                let is_borrowed = (a as u16) < val as u16 + carry as u16;
                self.set_flags(difference == 0, true, half, is_borrowed);
                difference
            }
        };
        if (4..7).contains(&operation) {
            self.set_flags(result == 0, false, operation == 4, false);
        }
        if operation != 7 {
            self.regs.a = result;
        }
    }

    /// Shift by its number in the opcode: RLC, RRC, RL, RR, SLA, SRA, SWAP, SRL
    fn shift(&mut self, operation: u8, val: u8) -> u8 {
        let carry = self.flag(C) as u8;
        let (result, shifted_out) = match operation {
            0 => (val.rotate_left(1), val >> 7),
            1 => (val.rotate_right(1), val & 1),
            2 => (val << 1 | carry, val >> 7),
            3 => (val >> 1 | carry << 7, val & 1),
            4 => (val << 1, val >> 7),
            5 => (val >> 1 | val & 0x80, val & 1),
            6 => (val.rotate_left(4), 0),
            _ => (val >> 1, val & 1),
        };
        self.set_flags(result == 0, false, false, shifted_out != 0);
        result
    }

    /// DAA
    fn adjust(&mut self) {
        let a = self.regs.a;
        let is_subtraction = self.flag(N);
        let mut carry = self.flag(C);
        let mut correction = 0;
        if self.flag(H) || !is_subtraction && a & 15 > 9 {
            correction |= 0x06;
        }
        if carry || !is_subtraction && a > 0x99 {
            correction |= 0x60;
            carry = true;
        }
        self.regs.a = if is_subtraction {
            a.wrapping_sub(correction)
        } else {
            a.wrapping_add(correction)
        };
        self.set_flags(self.regs.a == 0, is_subtraction, false, carry);
    }

    /// SP plus a signed operand. The flags are those of the lower bytes.
    fn add_to_sp(&mut self) -> u16 {
        let offset = self.fetch();
        let sp = self.regs.sp;
        let half = (sp & 0x0F) + (offset & 0x0F) as u16 > 0x0F;
        let carry = (sp & 0xFF) + offset as u16 > 0xFF;
        self.set_flags(false, false, half, carry);
        sp.wrapping_add_signed(offset as i8 as i16)
    }

    fn halt(&mut self) {
        if self.memory.pending_interrupts() == 0 {
            self.regs.mode = Mode::Halted;
        } else if self.regs.ime {
            // The interrupt returns to HALT.
            self.regs.pc = self.regs.pc.wrapping_sub(1);
        } else {
            self.regs.is_pc_stuck = true;
        }
    }

    fn stop(&mut self) {
        // The byte after it is skipped, unless an interrupt waits.
        if self.memory.pending_interrupts() == 0 {
            self.fetch();
        }
        if !self.memory.stop() {
            self.regs.mode = Mode::Stopped;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// 64 KB of RAM that notes the accesses
    struct Ram {
        bytes: Vec<u8>,
        cycles: usize,
        enabled: u8,
        requested: u8,
    }

    impl MemoryLr35902 for Ram {
        fn read(&mut self, addr: u16) -> u8 {
            self.cycles += 1;
            self.bytes[addr as usize]
        }

        fn write(&mut self, addr: u16, val: u8) {
            self.cycles += 1;
            self.bytes[addr as usize] = val;
        }

        fn idle(&mut self) {
            self.cycles += 1;
        }

        fn enabled_interrupts(&self) -> u8 {
            self.enabled
        }

        fn requested_interrupts(&self) -> u8 {
            self.requested
        }

        fn acknowledge_interrupt(&mut self, number: u8) {
            self.requested &= !(1 << number);
        }
    }

    fn cpu(program: &[u8]) -> CpuLr35902<Ram> {
        let mut bytes = vec![0; 0x10000];
        bytes[0x100..][..program.len()].copy_from_slice(program);
        let mut cpu = CpuLr35902::new(Ram {
            bytes,
            cycles: 0,
            enabled: 0,
            requested: 0,
        });
        cpu.regs.pc = 0x100;
        cpu.regs.sp = 0xD000;
        cpu.regs.set_hl(0xC000);
        cpu
    }

    fn cycles(cpu: &mut CpuLr35902<Ram>) -> usize {
        let before = cpu.memory.cycles;
        cpu.step();
        cpu.memory.cycles - before
    }

    #[test]
    fn length_of_every_instruction() {
        // Machine cycles with conditions that fail. 0: does not exist, stops
        // or waits
        #[rustfmt::skip]
        const CYCLES: [u8; 256] = [
            1,3,2,2,1,1,2,1, 5,2,2,2,1,1,2,1,
            0,3,2,2,1,1,2,1, 3,2,2,2,1,1,2,1,
            3,3,2,2,1,1,2,1, 2,2,2,2,1,1,2,1,
            3,3,2,2,3,3,3,1, 2,2,2,2,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            2,2,2,2,2,2,0,2, 1,1,1,1,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            1,1,1,1,1,1,2,1, 1,1,1,1,1,1,2,1,
            5,3,4,4,6,4,2,4, 2,4,3,0,3,6,2,4,
            5,3,4,0,6,4,2,4, 2,4,3,0,3,0,2,4,
            3,3,2,0,0,4,2,4, 4,1,4,0,0,0,2,4,
            3,3,2,1,0,4,2,4, 3,2,4,1,0,0,2,4,
        ];
        // The flags are clear, so NZ and NC are true.
        for opcode in 0..=255u8 {
            let expected = CYCLES[opcode as usize];
            if expected != 0 {
                let mut cpu = cpu(&[opcode]);
                assert_eq!(cycles(&mut cpu), expected as usize, "{opcode:02X}");
            }
        }
        for opcode in 0..=255u8 {
            let expected = match (opcode & 7, opcode >> 6) {
                (6, 1) => 3,
                (6, _) => 4,
                _ => 2,
            };
            let mut cpu = cpu(&[0xCB, opcode]);
            assert_eq!(cycles(&mut cpu), expected, "CB {opcode:02X}");
        }
    }

    #[test]
    fn arithmetic_flags() {
        // (operation, A, operand, carry, result, flags)
        for (opcode, a, val, carry, result, f) in [
            (0xC6, 0x3A, 0xC6, false, 0x00, Z | H | C),
            (0xCE, 0xE1, 0x0F, true, 0xF1, H),
            (0xD6, 0x3E, 0x3E, true, 0x00, Z | N),
            (0xDE, 0x3B, 0x4F, true, 0xEB, N | H | C),
            (0xE6, 0x5A, 0x38, true, 0x18, H),
            (0xEE, 0xFF, 0xFF, true, 0x00, Z),
            (0xF6, 0x5A, 0x03, true, 0x5B, 0),
            (0xFE, 0x3C, 0x40, false, 0x3C, N | C),
        ] {
            let mut cpu = cpu(&[opcode, val]);
            cpu.regs.a = a;
            cpu.regs.f = if carry { C } else { 0 };
            cpu.step();
            assert_eq!((cpu.regs.a, cpu.regs.f), (result, f), "{opcode:02X}");
        }
    }

    #[test]
    fn decimal_adjustment() {
        // 45 + 38 = 83, 83 - 38 = 45
        let mut cpu = cpu(&[0xC6, 0x38, 0x27, 0xD6, 0x38, 0x27]);
        cpu.regs.a = 0x45;
        cpu.step();
        cpu.step();
        assert_eq!(cpu.regs.a, 0x83);
        cpu.step();
        cpu.step();
        assert_eq!(cpu.regs.a, 0x45);
    }

    #[test]
    fn stack_and_calls() {
        // CALL $0110 ... PUSH HL, POP AF, RET
        let mut cpu = cpu(&[0xCD, 0x10, 0x01]);
        cpu.memory.bytes[0x110..0x113].copy_from_slice(&[0xE5, 0xF1, 0xC9]);
        cpu.regs.set_hl(0x12FF);
        cpu.step();
        assert_eq!(cpu.memory.bytes[0xCFFE..0xD000], [0x03, 0x01]);
        cpu.step();
        cpu.step();
        assert_eq!(cpu.regs.af(), 0x12F0);
        cpu.step();
        assert_eq!((cpu.regs.pc, cpu.regs.sp), (0x103, 0xD000));
    }

    #[test]
    fn interrupt_comes_after_the_instruction_that_follows_ei() {
        let mut cpu = cpu(&[0xFB, 0x00, 0x00]);
        cpu.memory.enabled = 0x14;
        cpu.memory.requested = 0x1C;
        cpu.step();
        cpu.step();
        assert_eq!(cpu.regs.pc, 0x102);
        assert_eq!(cycles(&mut cpu), 5);
        assert_eq!(cpu.regs.pc, 0x50);
        assert_eq!(cpu.memory.requested, 0x18);
        assert!(!cpu.regs.ime);
    }

    #[test]
    fn ei_and_di_in_a_row_do_nothing() {
        let mut cpu = cpu(&[0xFB, 0xF3, 0x00]);
        cpu.memory.enabled = 1;
        cpu.memory.requested = 1;
        for _ in 0..3 {
            cpu.step();
        }
        assert_eq!(cpu.regs.pc, 0x103);
    }

    #[test]
    fn halt_waits_and_has_a_bug() {
        let mut cpu = cpu(&[0x76, 0x3C, 0x00]);
        cpu.memory.enabled = 1;
        cpu.step();
        cpu.step();
        assert_eq!(cpu.regs.mode, Mode::Halted);
        cpu.memory.requested = 1;
        // Waking up is a step of its own. It has read the opcode already, so
        // the instruction takes no more time.
        assert_eq!(cycles(&mut cpu), 1);
        assert_eq!((cpu.regs.a, cpu.regs.pc), (0, 0x101));
        assert!(!cpu.regs.is_waiting());
        assert_eq!(cycles(&mut cpu), 0);
        assert_eq!((cpu.regs.a, cpu.regs.pc), (1, 0x102));

        // With an interrupt that waits already, INC A is executed twice.
        cpu.regs = Registers {
            pc: 0x100,
            ..Registers::default()
        };
        for _ in 0..3 {
            cpu.step();
        }
        assert_eq!((cpu.regs.a, cpu.regs.pc), (2, 0x102));
    }

    #[test]
    fn opcode_that_does_not_exist_locks_up() {
        let mut cpu = cpu(&[0xD3]);
        for _ in 0..3 {
            cpu.step();
        }
        assert_eq!((cpu.regs.mode, cpu.regs.pc), (Mode::Locked, 0x101));
    }
}

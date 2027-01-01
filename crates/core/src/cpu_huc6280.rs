//! Hudson HuC6280: the processor of the PC Engine / TurboGrafx-16
//!
//! A 65C02 with more instructions, among them block transfers, and a memory
//! management unit that maps eight pages of 8 KB into 2 MB of physical memory.
//! The timer, the interrupt controller and the sound generator are on the same
//! chip, but they are devices on the bus here: see [`Interrupts`], [`Timer`] and
//! [`crate::apu::huc6280_psg`].
//!
//! Every cycle of the processor is one call to the bus, [`BusHuc6280::read`],
//! [`BusHuc6280::write`] or [`BusHuc6280::idle`], so the rest of the machine can
//! run from there.
//!
//! See `docs/src/references/huc6280.md` for a reference of the chip.

use crate::data_watch::{impl_watched, Watched};
use serde::{Deserialize, Serialize};

/// What the processor is connected to. Addresses are physical, with 21 bits.
pub trait BusHuc6280 {
    /// Read a byte, in one cycle.
    fn read(&mut self, address: u32) -> u8;

    /// Write a byte, in one cycle.
    fn write(&mut self, address: u32, val: u8);

    /// Let one cycle without an access pass.
    fn idle(&mut self);

    /// Write a byte with `ST0`, `ST1` or `ST2` (`port` 0, 2 or 3), in one cycle. It goes
    /// to the video chip, unless the machine has more than one to choose from.
    fn write_video(&mut self, port: u8, val: u8) {
        self.write(VIDEO | port as u32, val);
    }

    /// Read without side effects, and without time passing.
    fn peek(&self, address: u32) -> u8;

    /// Interrupts that are requested and not disabled, see [`interrupt`]
    fn interrupts(&self) -> u8;

    /// Run at 7.16 MHz, or at a quarter of that
    fn set_high_speed(&mut self, high: bool);

    /// An instruction reads or writes data at the logical `address`. The access
    /// itself is a call of its own. Only for breakpoints: see
    /// [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _address: u16, _is_write: bool) {}
}

impl<B: BusHuc6280 + ?Sized> BusHuc6280 for Watched<'_, B> {
    fn read(&mut self, address: u32) -> u8 {
        self.memory.read(address)
    }

    fn write(&mut self, address: u32, val: u8) {
        self.memory.write(address, val);
    }

    fn idle(&mut self) {
        self.memory.idle();
    }

    fn write_video(&mut self, port: u8, val: u8) {
        self.memory.write_video(port, val);
    }

    fn peek(&self, address: u32) -> u8 {
        self.memory.peek(address)
    }

    fn interrupts(&self) -> u8 {
        self.memory.interrupts()
    }

    fn set_high_speed(&mut self, high: bool) {
        self.memory.set_high_speed(high);
    }

    fn on_access(&self, address: u16, is_write: bool) {
        self.compare(address as u32, 1, 0xFFFF, is_write);
    }
}

/// Bits of the interrupt lines, as in the registers of the interrupt controller
pub mod interrupt {
    /// Second line, and the vector of `BRK`
    pub const IRQ2: u8 = 1;
    /// First line, where the video chip is
    pub const IRQ1: u8 = 2;
    pub const TIMER: u8 = 4;
}

/// Bits of the status register
pub mod flag {
    pub const C: u8 = 0x01;
    pub const Z: u8 = 0x02;
    pub const I: u8 = 0x04;
    pub const D: u8 = 0x08;
    pub const B: u8 = 0x10;
    /// The next instruction works on memory at X in place of A
    pub const T: u8 = 0x20;
    pub const V: u8 = 0x40;
    pub const N: u8 = 0x80;
}

/// Where the zero page and the stack are
const ZERO_PAGE: u16 = 0x2000;
const STACK: u16 = 0x2100;

const RESET_VECTOR: u16 = 0xFFFE;
const TIMER_VECTOR: u16 = 0xFFFA;
const IRQ1_VECTOR: u16 = 0xFFF8;
const IRQ2_VECTOR: u16 = 0xFFF6;

/// Physical address of the registers that `ST0`, `ST1` and `ST2` write to
const VIDEO: u32 = 0x1F_E000;

/// Registers, all that a save state needs
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registers {
    pub a: u8,
    pub x: u8,
    pub y: u8,
    pub sp: u8,
    pub status: u8,
    pub pc: u16,
    /// Page registers: bits 13 to 20 of the physical address of each 8 KB
    pub mpr: [u8; 8],
    /// Last value of a page register that was read or written
    pub mpr_buffer: u8,
    /// An interrupt was requested in the last two cycles: the older one decides
    /// if it is taken after this instruction
    irq: [bool; 2],
}

/// HuC6280 processor
#[derive(Debug, Clone)]
pub struct CpuHuc6280<B: BusHuc6280> {
    pub regs: Registers,
    pub bus: B,
}

impl_watched!(CpuHuc6280<BusHuc6280>, dyn BusHuc6280 + '_, bus, [regs]);

/// What a read-modify-write instruction does
#[derive(Clone, Copy)]
enum Modify {
    Asl,
    Rol,
    Lsr,
    Ror,
    Dec,
    Inc,
    /// Set the bits of A
    Tsb,
    /// Clear the bits of A
    Trb,
}

/// Which addresses of a block transfer move, and how
#[derive(Clone, Copy)]
enum Step {
    Up,
    Down,
    Fixed,
    /// Between an address and the next
    Alternate,
}

impl Step {
    fn after(self, address: u16, count: u32) -> u16 {
        match self {
            Step::Up => address.wrapping_add(1),
            Step::Down => address.wrapping_sub(1),
            Step::Fixed => address,
            Step::Alternate if count & 1 == 0 => address.wrapping_add(1),
            Step::Alternate => address.wrapping_sub(1),
        }
    }
}

impl<B: BusHuc6280> CpuHuc6280<B> {
    pub fn new(bus: B) -> Self {
        Self {
            regs: Registers::default(),
            bus,
        }
    }

    /// Low level on the reset pin. The registers other than these keep their
    /// values.
    pub fn reset(&mut self) {
        self.regs.mpr[7] = 0;
        self.regs.status = (self.regs.status | flag::I) & !(flag::D | flag::T);
        self.regs.irq = [false; 2];
        self.bus.set_high_speed(false);
        self.regs.pc = self.read_word(RESET_VECTOR);
    }

    /// Physical address of a logical one
    #[inline]
    pub fn physical(&self, address: u16) -> u32 {
        let page = self.regs.mpr[(address >> 13) as usize];
        (page as u32) << 13 | (address & 0x1FFF) as u32
    }

    // --- Cycles ---

    #[inline]
    fn sample_interrupts(&mut self) {
        let masked = self.regs.status & flag::I != 0;
        self.regs.irq = [self.regs.irq[1], !masked && self.bus.interrupts() != 0];
    }

    #[inline]
    fn read(&mut self, address: u16) -> u8 {
        self.bus.on_access(address, false);
        self.read_bus(address)
    }

    #[inline]
    fn read_bus(&mut self, address: u16) -> u8 {
        let val = self.bus.read(self.physical(address));
        self.sample_interrupts();
        val
    }

    #[inline]
    fn write(&mut self, address: u16, val: u8) {
        self.bus.on_access(address, true);
        self.bus.write(self.physical(address), val);
        self.sample_interrupts();
    }

    #[inline]
    fn idle(&mut self) {
        self.bus.idle();
        self.sample_interrupts();
    }

    fn idles(&mut self, count: u32) {
        for _ in 0..count {
            self.idle();
        }
    }

    fn read_word(&mut self, address: u16) -> u16 {
        let low = self.read(address);
        u16::from_le_bytes([low, self.read(address.wrapping_add(1))])
    }

    #[inline]
    fn fetch(&mut self) -> u8 {
        let val = self.read_bus(self.regs.pc);
        self.regs.pc = self.regs.pc.wrapping_add(1);
        val
    }

    fn fetch_word(&mut self) -> u16 {
        let low = self.fetch();
        u16::from_le_bytes([low, self.fetch()])
    }

    fn push(&mut self, val: u8) {
        self.write(STACK | self.regs.sp as u16, val);
        self.regs.sp = self.regs.sp.wrapping_sub(1);
    }

    fn pop(&mut self) -> u8 {
        self.regs.sp = self.regs.sp.wrapping_add(1);
        self.read(STACK | self.regs.sp as u16)
    }

    fn push_word(&mut self, val: u16) {
        let [low, high] = val.to_le_bytes();
        self.push(high);
        self.push(low);
    }

    fn pop_word(&mut self) -> u16 {
        let low = self.pop();
        u16::from_le_bytes([low, self.pop()])
    }

    // --- Addressing modes. All end with the cycle before the access. ---

    fn zero_page(&mut self, index: u8) -> u16 {
        let address = self.fetch().wrapping_add(index);
        self.idle();
        ZERO_PAGE | address as u16
    }

    fn absolute(&mut self, index: u8) -> u16 {
        let address = self.fetch_word();
        self.idle();
        address.wrapping_add(index as u16)
    }

    /// Address in the zero page at `index`. Its high byte does not leave the page.
    fn indirect(&mut self, index: u8) -> u16 {
        let at = self.zero_page(index);
        let low = self.read(at);
        let high = self.read(ZERO_PAGE | (at.wrapping_add(1) & 0xFF));
        self.idle();
        u16::from_le_bytes([low, high])
    }

    /// Address of the instructions for the accumulator, by the way they are laid
    /// out in the table of opcodes
    fn operand_address(&mut self, opcode: u8) -> u16 {
        let Registers { x, y, .. } = self.regs;
        match opcode & 0x1F {
            0x01 => self.indirect(x),
            0x11 => self.indirect(0).wrapping_add(y as u16),
            0x12 => self.indirect(0),
            0x04..=0x07 => self.zero_page(0),
            0x14..=0x17 => self.zero_page(x),
            0x0C..=0x0F => self.absolute(0),
            0x19 => self.absolute(y),
            _ => self.absolute(x),
        }
    }

    /// Operand of those instructions
    fn operand(&mut self, opcode: u8) -> u8 {
        if opcode & 0x1F == 0x09 {
            return self.fetch();
        }
        let address = self.operand_address(opcode);
        self.read(address)
    }

    // --- Flags ---

    fn set_flag(&mut self, flag: u8, on: bool) {
        if on {
            self.regs.status |= flag;
        } else {
            self.regs.status &= !flag;
        }
    }

    fn carry(&self) -> u8 {
        self.regs.status & flag::C
    }

    fn set_nz(&mut self, val: u8) -> u8 {
        self.set_flag(flag::N, val & 0x80 != 0);
        self.set_flag(flag::Z, val == 0);
        val
    }

    /// N and V are copies of bits of the operand, and Z tells about a result.
    fn set_nvz(&mut self, operand: u8, result: u8) {
        self.set_flag(flag::N, operand & 0x80 != 0);
        self.set_flag(flag::V, operand & 0x40 != 0);
        self.set_flag(flag::Z, result == 0);
    }

    // --- Operations ---

    fn add(&mut self, a: u8, b: u8) -> u8 {
        let carry = self.carry();
        if self.regs.status & flag::D == 0 {
            let sum = a as u16 + b as u16 + carry as u16;
            let result = sum as u8;
            self.set_flag(flag::C, sum > 0xFF);
            self.set_flag(flag::V, !(a ^ b) & (a ^ result) & 0x80 != 0);
            return self.set_nz(result);
        }
        // Decimal: one more cycle, and V stays
        self.idle();
        let mut low = (a & 0x0F) + (b & 0x0F) + carry;
        if low > 9 {
            low += 6;
        }
        let mut sum = (a & 0xF0) as u16 + (b & 0xF0) as u16 + low as u16;
        if low > 0x1F {
            sum -= 0x10;
        }
        if sum > 0x9F {
            sum += 0x60;
        }
        self.set_flag(flag::C, sum > 0xFF);
        self.set_nz(sum as u8)
    }

    fn subtract(&mut self, a: u8, b: u8) -> u8 {
        if self.regs.status & flag::D == 0 {
            return self.add(a, !b);
        }
        self.idle();
        let borrow = 1 - self.carry() as i16;
        let mut low = (a & 0x0F) as i16 - (b & 0x0F) as i16 - borrow;
        if low < 0 {
            low = ((low - 6) & 0x0F) - 0x10;
        }
        let mut result = (a & 0xF0) as i16 - (b & 0xF0) as i16 + low;
        if result < 0 {
            result -= 0x60;
        }
        self.set_flag(flag::C, a as i16 - b as i16 - borrow >= 0);
        self.set_nz(result as u8)
    }

    fn compare(&mut self, register: u8, operand: u8) {
        self.set_flag(flag::C, register >= operand);
        self.set_nz(register.wrapping_sub(operand));
    }

    /// `ORA`, `AND`, `EOR` and `ADC` work on A, or on memory at X after `SET`.
    fn accumulate(&mut self, opcode: u8, memory: bool) {
        let operand = self.operand(opcode);
        let address = ZERO_PAGE | self.regs.x as u16;
        let a = if memory {
            self.read(address)
        } else {
            self.regs.a
        };
        let result = match opcode >> 5 {
            0 => self.set_nz(a | operand),
            1 => self.set_nz(a & operand),
            2 => self.set_nz(a ^ operand),
            _ => self.add(a, operand),
        };
        if memory {
            self.idle();
            self.write(address, result);
        } else {
            self.regs.a = result;
        }
    }

    fn modified(&mut self, operation: Modify, val: u8) -> u8 {
        let carry = self.carry();
        let (result, out) = match operation {
            Modify::Asl => (val << 1, val >> 7),
            Modify::Rol => (val << 1 | carry, val >> 7),
            Modify::Lsr => (val >> 1, val & 1),
            Modify::Ror => (val >> 1 | carry << 7, val & 1),
            Modify::Dec => (val.wrapping_sub(1), carry),
            Modify::Inc => (val.wrapping_add(1), carry),
            Modify::Tsb | Modify::Trb => {
                let result = match operation {
                    Modify::Tsb => val | self.regs.a,
                    _ => val & !self.regs.a,
                };
                self.set_nvz(val, val & self.regs.a);
                return result;
            }
        };
        self.set_flag(flag::C, out != 0);
        self.set_nz(result)
    }

    fn modify(&mut self, operation: Modify, address: u16) {
        let val = self.read(address);
        self.idle();
        let result = self.modified(operation, val);
        self.write(address, result);
    }

    fn jump_relative(&mut self, offset: u8) {
        self.regs.pc = self.regs.pc.wrapping_add_signed(offset as i8 as i16);
    }

    fn branch(&mut self, offset: u8, taken: bool) {
        if taken {
            self.idles(2);
            self.jump_relative(offset);
        }
    }

    fn transfer(&mut self, source: Step, target: Step) {
        let Registers { a, x, y, .. } = self.regs;
        self.idles(2);
        self.push(y);
        self.push(a);
        self.push(x);
        let mut from = self.fetch_word();
        let mut to = self.fetch_word();
        let length = self.fetch_word();
        self.idles(2);
        // Nothing interrupts it, and a length of zero is 64 KB.
        for n in 0..=length.wrapping_sub(1) as u32 {
            let val = self.read(from);
            self.idle();
            self.write(to, val);
            self.idles(3);
            from = source.after(from, n);
            to = target.after(to, n);
        }
        for _ in 0..3 {
            self.pop();
        }
    }

    /// Start of an interrupt or `BRK`, after its first two cycles
    fn interrupt(&mut self, vector: u16, status: u8) {
        self.push_word(self.regs.pc);
        self.push(status);
        self.regs.status = (self.regs.status | flag::I) & !(flag::D | flag::T);
        self.regs.pc = self.read_word(vector);
        self.idle();
    }

    /// Execute one instruction, and the start of an interrupt after it if one is
    /// requested.
    pub fn step(&mut self) {
        let opcode = self.fetch();
        let on_memory = self.regs.status & flag::T != 0;
        self.regs.status &= !flag::T;
        self.execute(opcode, on_memory);
        if self.regs.irq[0] {
            self.idles(2);
            let lines = self.bus.interrupts();
            let vector = if lines & interrupt::TIMER != 0 {
                TIMER_VECTOR
            } else if lines & interrupt::IRQ1 != 0 {
                IRQ1_VECTOR
            } else {
                IRQ2_VECTOR
            };
            self.interrupt(vector, self.regs.status & !flag::B);
        }
    }

    fn execute(&mut self, opcode: u8, on_memory: bool) {
        let Registers { a, x, y, .. } = self.regs;
        match opcode {
            0x00 => {
                self.fetch();
                self.interrupt(IRQ2_VECTOR, self.regs.status | flag::B);
            }

            // Accumulator and memory. $x2 is (zp).
            0x01 | 0x05 | 0x09 | 0x0D | 0x11 | 0x12 | 0x15 | 0x19 | 0x1D => {
                self.accumulate(opcode, on_memory)
            }
            0x21 | 0x25 | 0x29 | 0x2D | 0x31 | 0x32 | 0x35 | 0x39 | 0x3D => {
                self.accumulate(opcode, on_memory)
            }
            0x41 | 0x45 | 0x49 | 0x4D | 0x51 | 0x52 | 0x55 | 0x59 | 0x5D => {
                self.accumulate(opcode, on_memory)
            }
            0x61 | 0x65 | 0x69 | 0x6D | 0x71 | 0x72 | 0x75 | 0x79 | 0x7D => {
                self.accumulate(opcode, on_memory)
            }
            0x81 | 0x85 | 0x8D | 0x91 | 0x92 | 0x95 | 0x99 | 0x9D => {
                let address = self.operand_address(opcode);
                self.write(address, a);
            }
            0xA1 | 0xA5 | 0xA9 | 0xAD | 0xB1 | 0xB2 | 0xB5 | 0xB9 | 0xBD => {
                let val = self.operand(opcode);
                self.regs.a = self.set_nz(val);
            }
            0xC1 | 0xC5 | 0xC9 | 0xCD | 0xD1 | 0xD2 | 0xD5 | 0xD9 | 0xDD => {
                let val = self.operand(opcode);
                self.compare(a, val);
            }
            0xE1 | 0xE5 | 0xE9 | 0xED | 0xF1 | 0xF2 | 0xF5 | 0xF9 | 0xFD => {
                let val = self.operand(opcode);
                self.regs.a = self.subtract(a, val);
            }

            // Index registers and memory
            0xA0 | 0xA4 | 0xAC | 0xB4 | 0xBC => {
                let val = if opcode == 0xA0 {
                    self.fetch()
                } else {
                    self.operand(opcode)
                };
                self.regs.y = self.set_nz(val);
            }
            0xA2 | 0xA6 | 0xAE | 0xB6 | 0xBE => {
                let val = match opcode {
                    0xA2 => self.fetch(),
                    0xB6 => {
                        let address = self.zero_page(y);
                        self.read(address)
                    }
                    0xBE => {
                        let address = self.absolute(y);
                        self.read(address)
                    }
                    _ => self.operand(opcode),
                };
                self.regs.x = self.set_nz(val);
            }
            0x84 | 0x8C | 0x94 => {
                let address = self.operand_address(opcode);
                self.write(address, y);
            }
            0x86 | 0x8E => {
                let address = self.operand_address(opcode);
                self.write(address, x);
            }
            0x96 => {
                let address = self.zero_page(y);
                self.write(address, x);
            }
            0x64 | 0x74 => {
                let address = self.operand_address(opcode);
                self.write(address, 0);
            }
            0x9C | 0x9E => {
                let address = self.absolute(if opcode == 0x9E { x } else { 0 });
                self.write(address, 0);
            }
            0xC0 | 0xC4 | 0xCC => {
                let val = if opcode == 0xC0 {
                    self.fetch()
                } else {
                    self.operand(opcode)
                };
                self.compare(y, val);
            }
            0xE0 | 0xE4 | 0xEC => {
                let val = if opcode == 0xE0 {
                    self.fetch()
                } else {
                    self.operand(opcode)
                };
                self.compare(x, val);
            }
            0x24 | 0x2C | 0x34 | 0x3C | 0x89 => {
                let val = self.operand(opcode);
                self.set_nvz(val, val & a);
            }

            // Read, modify, write
            0x06 | 0x0E | 0x16 | 0x1E => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Asl, address);
            }
            0x26 | 0x2E | 0x36 | 0x3E => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Rol, address);
            }
            0x46 | 0x4E | 0x56 | 0x5E => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Lsr, address);
            }
            0x66 | 0x6E | 0x76 | 0x7E => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Ror, address);
            }
            0xC6 | 0xCE | 0xD6 | 0xDE => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Dec, address);
            }
            0xE6 | 0xEE | 0xF6 | 0xFE => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Inc, address);
            }
            0x04 | 0x0C => {
                let address = self.operand_address(opcode);
                self.modify(Modify::Tsb, address);
            }
            0x14 | 0x1C => {
                let address = if opcode == 0x14 {
                    self.zero_page(0)
                } else {
                    self.absolute(0)
                };
                self.modify(Modify::Trb, address);
            }
            0x0A | 0x2A | 0x4A | 0x6A | 0x1A | 0x3A => {
                self.idle();
                let operation = match opcode {
                    0x0A => Modify::Asl,
                    0x2A => Modify::Rol,
                    0x4A => Modify::Lsr,
                    0x6A => Modify::Ror,
                    0x1A => Modify::Inc,
                    _ => Modify::Dec,
                };
                self.regs.a = self.modified(operation, a);
            }

            // Single bits in the zero page: RMB, SMB, BBR, BBS
            _ if opcode & 0x0F == 0x07 => {
                let address = self.zero_page(0);
                let val = self.read(address);
                self.idles(2);
                let bit = 1 << (opcode >> 4 & 7);
                let result = if opcode & 0x80 != 0 {
                    val | bit
                } else {
                    val & !bit
                };
                self.write(address, result);
            }
            _ if opcode & 0x0F == 0x0F => {
                let address = self.zero_page(0);
                let offset = self.fetch();
                self.idle();
                let val = self.read(address);
                let is_set = val >> (opcode >> 4 & 7) & 1 != 0;
                self.branch(offset, is_set == (opcode & 0x80 != 0));
            }

            // Test bits of memory with a constant
            0x83 | 0x93 | 0xA3 | 0xB3 => {
                let mask = self.fetch();
                let index = if opcode & 0x20 != 0 { x } else { 0 };
                let address = if opcode & 0x10 != 0 {
                    self.absolute(index)
                } else {
                    self.zero_page(index)
                };
                self.idle();
                let val = self.read(address);
                self.idle();
                self.set_nvz(val, val & mask);
            }

            // Registers
            0x88 | 0xC8 | 0xCA | 0xE8 => {
                self.idle();
                match opcode {
                    0x88 => self.regs.y = self.set_nz(y.wrapping_sub(1)),
                    0xC8 => self.regs.y = self.set_nz(y.wrapping_add(1)),
                    0xCA => self.regs.x = self.set_nz(x.wrapping_sub(1)),
                    _ => self.regs.x = self.set_nz(x.wrapping_add(1)),
                }
            }
            0x8A | 0x98 | 0xA8 | 0xAA | 0xBA => {
                self.idle();
                match opcode {
                    0x8A => self.regs.a = self.set_nz(x),
                    0x98 => self.regs.a = self.set_nz(y),
                    0xA8 => self.regs.y = self.set_nz(a),
                    0xAA => self.regs.x = self.set_nz(a),
                    _ => self.regs.x = self.set_nz(self.regs.sp),
                }
            }
            0x9A => {
                self.idle();
                self.regs.sp = x;
            }
            0x62 | 0x82 | 0xC2 => {
                self.idle();
                match opcode {
                    0x62 => self.regs.a = 0,
                    0x82 => self.regs.x = 0,
                    _ => self.regs.y = 0,
                }
            }
            0x02 | 0x22 | 0x42 => {
                self.idles(2);
                let regs = &mut self.regs;
                match opcode {
                    0x02 => std::mem::swap(&mut regs.x, &mut regs.y),
                    0x22 => std::mem::swap(&mut regs.a, &mut regs.x),
                    _ => std::mem::swap(&mut regs.a, &mut regs.y),
                }
            }

            // Stack
            0x08 | 0x48 | 0x5A | 0xDA => {
                self.idle();
                let val = match opcode {
                    0x08 => self.regs.status | flag::B,
                    0x48 => a,
                    0x5A => y,
                    _ => x,
                };
                self.push(val);
            }
            0x28 | 0x68 | 0x7A | 0xFA => {
                self.idles(2);
                let val = self.pop();
                match opcode {
                    0x28 => self.regs.status = val & !flag::B,
                    0x68 => self.regs.a = self.set_nz(val),
                    0x7A => self.regs.y = self.set_nz(val),
                    _ => self.regs.x = self.set_nz(val),
                }
            }

            // Jumps
            0x10 | 0x30 | 0x50 | 0x70 | 0x90 | 0xB0 | 0xD0 | 0xF0 => {
                let flag = [flag::N, flag::V, flag::C, flag::Z][(opcode >> 6) as usize];
                let is_set = self.regs.status & flag != 0;
                let offset = self.fetch();
                self.branch(offset, is_set == (opcode & 0x20 != 0));
            }
            0x80 => {
                let offset = self.fetch();
                self.branch(offset, true);
            }
            0x4C => {
                self.regs.pc = self.fetch_word();
                self.idle();
            }
            0x6C | 0x7C => {
                let at = self.absolute(if opcode == 0x7C { x } else { 0 });
                self.regs.pc = self.read_word(at);
                self.idle();
            }
            0x20 => {
                // It saves the address of its last byte before it reads that byte.
                let low = self.fetch();
                self.idle();
                self.push_word(self.regs.pc);
                self.regs.pc = u16::from_le_bytes([low, self.fetch()]);
                self.idle();
            }
            0x44 => {
                let offset = self.fetch();
                self.idle();
                self.push_word(self.regs.pc.wrapping_sub(1));
                self.idles(3);
                self.jump_relative(offset);
            }
            0x60 => {
                self.idles(2);
                self.regs.pc = self.pop_word().wrapping_add(1);
                self.idles(2);
            }
            0x40 => {
                self.idles(2);
                self.regs.status = self.pop() & !flag::B;
                self.regs.pc = self.pop_word();
                self.idle();
            }

            // Flags
            0x18 | 0x38 | 0x58 | 0x78 | 0xB8 | 0xD8 | 0xF8 | 0xF4 => {
                self.idle();
                match opcode {
                    0x18 => self.set_flag(flag::C, false),
                    0x38 => self.set_flag(flag::C, true),
                    0x58 => self.set_flag(flag::I, false),
                    0x78 => self.set_flag(flag::I, true),
                    0xB8 => self.set_flag(flag::V, false),
                    0xD8 => self.set_flag(flag::D, false),
                    0xF8 => self.set_flag(flag::D, true),
                    _ => self.set_flag(flag::T, true),
                }
            }

            // Page registers
            0x43 => {
                let pages = self.fetch();
                self.idles(2);
                if pages != 0 {
                    let selected = self.regs.mpr.iter().enumerate();
                    self.regs.mpr_buffer = selected
                        .filter(|(n, _)| pages >> n & 1 != 0)
                        .fold(0, |val, (_, mpr)| val | mpr);
                }
                self.regs.a = self.regs.mpr_buffer;
            }
            0x53 => {
                let pages = self.fetch();
                self.idles(3);
                if pages != 0 {
                    self.regs.mpr_buffer = a;
                }
                for (n, mpr) in self.regs.mpr.iter_mut().enumerate() {
                    if pages >> n & 1 != 0 {
                        *mpr = a;
                    }
                }
            }

            // Registers of the video chip, wherever its page is
            0x03 | 0x13 | 0x23 => {
                let val = self.fetch();
                self.idle();
                let register = [0, 2, 3][(opcode >> 4) as usize];
                self.bus.write_video(register, val);
                self.sample_interrupts();
            }

            // Speed
            0x54 | 0xD4 => {
                self.idles(2);
                self.bus.set_high_speed(opcode == 0xD4);
            }

            // Block transfers
            0x73 => self.transfer(Step::Up, Step::Up),
            0xC3 => self.transfer(Step::Down, Step::Down),
            0xD3 => self.transfer(Step::Up, Step::Fixed),
            0xE3 => self.transfer(Step::Up, Step::Alternate),
            0xF3 => self.transfer(Step::Alternate, Step::Up),

            // NOP, and opcodes without a meaning
            _ => self.idle(),
        }
    }
}

/// The interrupt controller of the chip: $1402 and $1403
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Interrupts {
    /// Disabled interrupts
    disabled: u8,
    /// Requests, see [`interrupt`]
    lines: u8,
}

impl Interrupts {
    /// Set the level of one or more lines (true = interrupt requested).
    #[inline]
    pub fn set(&mut self, lines: u8, requested: bool) {
        if requested {
            self.lines |= lines;
        } else {
            self.lines &= !lines;
        }
    }

    /// Requests that are not disabled
    #[inline]
    pub fn active(&self) -> u8 {
        self.lines & !self.disabled
    }

    /// Read one of the four registers. Bits 3 to 7 are not driven.
    pub fn read(&self, address: u8) -> Option<u8> {
        match address & 3 {
            2 => Some(self.disabled),
            3 => Some(self.lines),
            _ => None,
        }
    }

    /// Write one of the four registers. Any value to the last one ends the
    /// request of the timer.
    pub fn write(&mut self, address: u8, val: u8) {
        match address & 3 {
            2 => self.disabled = val & 7,
            3 => self.set(interrupt::TIMER, false),
            _ => {}
        }
    }
}

/// Cycles at 7.16 MHz for each step of the timer
const TIMER_STEP: u32 = 1024;

/// Cycles between the step of the timer below 0 and the reload. The exact time
/// has not been measured on a real chip.
const TIMER_RELOAD_DELAY: u32 = 5;

/// The timer of the chip: $0C00 and $0C01
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Timer {
    reload: u8,
    counter: u8,
    running: bool,
    /// Cycles until the next step
    prescaler: u32,
}

impl Default for Timer {
    fn default() -> Self {
        Self {
            reload: 0,
            counter: 0,
            running: false,
            prescaler: TIMER_STEP,
        }
    }
}

impl Timer {
    /// Let `cycles` at 7.16 MHz pass, at most 1024. Returns true when the timer
    /// requests an interrupt.
    #[inline]
    pub fn run(&mut self, cycles: u32) -> bool {
        if !self.running {
            return false;
        }
        if self.prescaler > cycles {
            self.prescaler -= cycles;
            return false;
        }
        self.prescaler += TIMER_STEP - cycles;
        if self.counter == 0 {
            self.counter = self.reload;
            return true;
        }
        self.counter -= 1;
        false
    }

    /// The value of the counter, in either register. Bit 7 is not driven.
    ///
    /// The counter steps from 0 to $7F and is then loaded, so a program can see
    /// $7F for a moment. With 0 as the reload value that is the only other value.
    pub fn read(&self) -> u8 {
        if self.running && self.counter == 0 && self.prescaler <= TIMER_RELOAD_DELAY {
            0x7F
        } else {
            self.counter
        }
    }

    pub fn write(&mut self, address: u8, val: u8) {
        if address & 1 == 0 {
            self.reload = val & 0x7F;
            return;
        }
        let run = val & 1 != 0;
        if run && !self.running {
            self.counter = self.reload;
            self.prescaler = TIMER_STEP;
        }
        self.running = run;
    }
}

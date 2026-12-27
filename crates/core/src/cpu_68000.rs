//! Motorola 68000
//!
//! Every bus cycle and every internal delay goes through the bus in the order
//! of the real chip, so a system can run its other chips in step with them:
//!
//! - the prefetch queue of two words
//! - address errors, with the state of the registers and the stack frame that
//!   they leave
//! - undocumented flags of the decimal, division and CHK instructions
//! - times of multiplications and divisions that depend on the operands
//!
//! The core agrees with the SingleStepTests suite for the 68000 (registers,
//! memory, order and times of all bus cycles); see `examples/m68000_tests.rs`.

use crate::data_watch::{impl_watched, Watched};
use serde::{Deserialize, Serialize};

/// Function codes: what an access is for
pub const USER_DATA: u8 = 1;
pub const USER_PROGRAM: u8 = 2;
pub const SUPERVISOR_DATA: u8 = 5;
pub const SUPERVISOR_PROGRAM: u8 = 6;
/// Interrupt acknowledge
pub const CPU_SPACE: u8 = 7;

/// The bus of the CPU. It has 24 address lines, which carry the lower bits of
/// `addr`. An access takes four clock cycles and however many the bus adds.
pub trait Bus68000 {
    /// Read a word. `addr` is even.
    fn read_word(&mut self, addr: u32, function: u8) -> u16;
    fn read_byte(&mut self, addr: u32, function: u8) -> u8;
    /// Write a word. `addr` is even.
    fn write_word(&mut self, addr: u32, val: u16, function: u8);
    /// Write a byte. The CPU drives it on both halves of the data bus.
    fn write_byte(&mut self, addr: u32, val: u8, function: u8);

    /// The CPU does not use the bus for some clock cycles.
    fn idle(&mut self, clocks: u32);

    /// The indivisible cycle of TAS, which takes ten clock cycles: read a byte
    /// and write it back with bit 7 set.
    fn test_and_set(&mut self, addr: u32, function: u8) -> u8 {
        let val = self.read_byte(addr, function);
        self.idle(2);
        self.write_byte(addr, val | 0x80, function);
        val
    }

    /// Level on the interrupt lines (0 to 7)
    fn interrupt_level(&mut self) -> u8;

    /// Interrupt acknowledge cycle: the number of the vector. The default is an
    /// autovector.
    fn acknowledge_interrupt(&mut self, level: u8) -> u8 {
        self.idle(4);
        24 + level
    }

    /// The RESET instruction drives the reset line.
    fn reset_devices(&mut self) {}

    /// An instruction reads or writes `size` bytes of data at `addr`, the address that the
    /// program uses. The access itself is a call of its own. Only for
    /// breakpoints: see [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _addr: u32, _size: u32, _is_write: bool) {}
}

impl<B: Bus68000 + ?Sized> Bus68000 for Watched<'_, B> {
    fn read_word(&mut self, addr: u32, function: u8) -> u16 {
        self.memory.read_word(addr, function)
    }

    fn read_byte(&mut self, addr: u32, function: u8) -> u8 {
        self.memory.read_byte(addr, function)
    }

    fn write_word(&mut self, addr: u32, val: u16, function: u8) {
        self.memory.write_word(addr, val, function);
    }

    fn write_byte(&mut self, addr: u32, val: u8, function: u8) {
        self.memory.write_byte(addr, val, function);
    }

    fn idle(&mut self, clocks: u32) {
        self.memory.idle(clocks);
    }

    fn test_and_set(&mut self, addr: u32, function: u8) -> u8 {
        self.memory.test_and_set(addr, function)
    }

    fn interrupt_level(&mut self) -> u8 {
        self.memory.interrupt_level()
    }

    fn acknowledge_interrupt(&mut self, level: u8) -> u8 {
        self.memory.acknowledge_interrupt(level)
    }

    fn reset_devices(&mut self) {
        self.memory.reset_devices();
    }

    fn on_access(&self, addr: u32, size: u32, is_write: bool) {
        self.compare(addr, size, 0xFF_FFFF, is_write);
    }
}

pub const CARRY: u16 = 0x01;
pub const OVERFLOW: u16 = 0x02;
pub const ZERO: u16 = 0x04;
pub const NEGATIVE: u16 = 0x08;
pub const EXTEND: u16 = 0x10;
pub const SUPERVISOR: u16 = 0x2000;
pub const TRACE: u16 = 0x8000;
const SR_MASK: u16 = 0xA71F;

mod vector {
    pub const ADDRESS_ERROR: u8 = 3;
    pub const ILLEGAL: u8 = 4;
    pub const ZERO_DIVIDE: u8 = 5;
    pub const CHK: u8 = 6;
    pub const TRAPV: u8 = 7;
    pub const PRIVILEGE: u8 = 8;
    pub const TRACE: u8 = 9;
    pub const LINE_A: u8 = 10;
    pub const LINE_F: u8 = 11;
    pub const TRAP: u8 = 32;
}

/// Registers and the other state between two instructions
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Registers {
    pub d: [u32; 8],
    /// A7 is the active stack pointer.
    pub a: [u32; 8],
    /// The stack pointer that is not active
    pub other_sp: u32,
    pub sr: u16,
    /// Address of the word after those in the prefetch queue
    pub pc: u32,
    /// The next instruction and the word after it
    pub prefetch: [u16; 2],
    /// STOP waits for an interrupt.
    pub stopped: bool,
    /// Only a reset helps after a second error while the first was handled.
    pub halted: bool,
    /// Interrupt level as last looked at
    interrupt_level: u8,
    /// Level 7 has been taken; it interrupts again only after it was lower.
    nmi_taken: bool,
}

impl Registers {
    /// Address of the next instruction
    pub fn instruction_address(&self) -> u32 {
        self.pc.wrapping_sub(4) & 0xFF_FFFF
    }

    pub fn is_supervisor(&self) -> bool {
        self.sr & SUPERVISOR != 0
    }

    pub fn usp(&self) -> u32 {
        if self.is_supervisor() {
            self.other_sp
        } else {
            self.a[7]
        }
    }

    pub fn ssp(&self) -> u32 {
        if self.is_supervisor() {
            self.a[7]
        } else {
            self.other_sp
        }
    }
}

/// An access to a word at an odd address
#[derive(Debug, Clone, Copy)]
struct Fault {
    addr: u32,
    function: u8,
    is_read: bool,
    /// How far PC in the stack frame is behind the prefetch queue
    pc_lag: u32,
}

type Access<T> = Result<T, Fault>;

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Size {
    Byte,
    Word,
    Long,
}
use Size::{Byte, Long, Word};

impl Size {
    /// The usual coding in bits 6 and 7 of an instruction
    fn from_bits(bits: u16) -> Option<Self> {
        [Some(Byte), Some(Word), Some(Long), None][bits as usize & 3]
    }

    fn bytes(self) -> u32 {
        match self {
            Byte => 1,
            Word => 2,
            Long => 4,
        }
    }

    fn mask(self) -> u32 {
        match self {
            Byte => 0xFF,
            Word => 0xFFFF,
            Long => 0xFFFF_FFFF,
        }
    }

    fn sign(self) -> u32 {
        self.mask() ^ self.mask() >> 1
    }

    fn sign_extend(self, val: u32) -> u32 {
        match self {
            Byte => val as i8 as u32,
            Word => val as i16 as u32,
            Long => val,
        }
    }
}

/// Where an operand is
#[derive(Debug, Clone, Copy)]
enum Place {
    Data(usize),
    Address(usize),
    Memory { addr: u32, function: u8 },
    Immediate(u32),
}

/// Addressing modes as one number: the mode field, or 7 plus the register
/// field for mode 7
type Mode = u16;
const DATA: Mode = 0;
const ADDRESS: Mode = 1;
const INDIRECT: Mode = 2;
const POSTINCREMENT: Mode = 3;
const PREDECREMENT: Mode = 4;
const DISPLACEMENT: Mode = 5;
const INDEX: Mode = 6;
const ABSOLUTE_SHORT: Mode = 7;
const ABSOLUTE_LONG: Mode = 8;
const PC_DISPLACEMENT: Mode = 9;
const PC_INDEX: Mode = 10;
const IMMEDIATE: Mode = 11;

fn mode_of(mode: u16, reg: u16) -> Mode {
    match mode & 7 {
        7 => 7 + (reg & 7),
        mode => mode,
    }
}

fn is_data(mode: Mode) -> bool {
    mode != ADDRESS && mode <= IMMEDIATE
}

fn is_alterable(mode: Mode) -> bool {
    mode <= ABSOLUTE_LONG
}

fn is_data_alterable(mode: Mode) -> bool {
    mode != ADDRESS && is_alterable(mode)
}

fn is_memory_alterable(mode: Mode) -> bool {
    (INDIRECT..=ABSOLUTE_LONG).contains(&mode)
}

fn is_control(mode: Mode) -> bool {
    matches!(mode, INDIRECT | DISPLACEMENT..=PC_INDEX)
}

/// Operations with two operands
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Alu {
    Or,
    And,
    Sub,
    Add,
    Eor,
    Cmp,
}

#[derive(Debug)]
pub struct Cpu68000<B: Bus68000> {
    pub regs: Registers,
    pub bus: B,
}

impl_watched!(Cpu68000<Bus68000>, dyn Bus68000 + '_, bus, [regs]);

impl<B: Bus68000> Cpu68000<B> {
    pub fn new(bus: B) -> Self {
        Self {
            regs: Registers {
                sr: 0x2700,
                ..Registers::default()
            },
            bus,
        }
    }

    /// The RESET line: load the stack pointer and the program counter.
    pub fn reset(&mut self) {
        self.regs = Registers {
            d: self.regs.d,
            a: self.regs.a,
            other_sp: self.regs.usp(),
            sr: 0x2700,
            ..Registers::default()
        };
        self.bus.idle(16);
        let mut words = [0; 4];
        for (n, word) in words.iter_mut().enumerate() {
            *word = self.bus.read_word(n as u32 * 2, SUPERVISOR_PROGRAM) as u32;
        }
        self.regs.a[7] = words[0] << 16 | words[1];
        self.regs.pc = words[2] << 16 | words[3];
        if self.refill().is_err() {
            self.regs.halted = true;
        }
    }

    /// Run one instruction, or take an exception that is due before it.
    pub fn step(&mut self) {
        if self.regs.halted {
            self.bus.idle(4);
            return;
        }
        let level = self.regs.interrupt_level;
        let mask = (self.regs.sr >> 8 & 7) as u8;
        self.regs.nmi_taken &= level == 7;
        if level > mask || level == 7 && !self.regs.nmi_taken {
            self.regs.nmi_taken = level == 7;
            if self.regs.stopped {
                self.leave_stop();
            }
            if self.interrupt(level).is_err() {
                self.regs.halted = true;
            }
            return;
        }
        if self.regs.stopped {
            self.bus.idle(4);
            self.look_at_interrupts();
            return;
        }

        let trace = self.regs.sr & TRACE != 0;
        self.run_instruction();
        if trace && self.regs.stopped {
            // STOP ends at once.
            self.leave_stop();
        }
        if trace && !self.regs.halted && self.exception(vector::TRACE, 4).is_err() {
            self.regs.halted = true;
        }
    }

    /// STOP leaves PC at the next instruction. Bring it back to its usual place.
    fn leave_stop(&mut self) {
        self.regs.stopped = false;
        self.regs.pc = self.regs.pc.wrapping_add(4);
    }

    /// Run the instruction in the prefetch queue, whatever interrupts and the
    /// trace flag say.
    pub fn run_instruction(&mut self) {
        if let Err(fault) = self.execute(self.regs.prefetch[0]) {
            if self.address_error(fault).is_err() {
                self.regs.halted = true;
            }
        }
    }

    // --- Bus cycles ---

    fn data_function(&self) -> u8 {
        if self.regs.is_supervisor() {
            SUPERVISOR_DATA
        } else {
            USER_DATA
        }
    }

    fn program_function(&self) -> u8 {
        self.data_function() + 1
    }

    #[inline]
    fn read_word(&mut self, addr: u32, function: u8) -> Access<u16> {
        if addr & 1 != 0 {
            return Err(Fault {
                addr,
                function,
                is_read: true,
                pc_lag: 0,
            });
        }
        Ok(self.bus.read_word(addr & 0xFF_FFFF, function))
    }

    #[inline]
    fn write_word(&mut self, addr: u32, val: u16, function: u8) -> Access<()> {
        self.bus.on_access(addr, 2, true);
        if addr & 1 != 0 {
            return Err(Fault {
                addr,
                function,
                is_read: false,
                pc_lag: 0,
            });
        }
        self.bus.write_word(addr & 0xFF_FFFF, val, function);
        Ok(())
    }

    /// Read data.
    fn read(&mut self, addr: u32, size: Size, function: u8) -> Access<u32> {
        self.bus.on_access(addr, size.bytes(), false);
        Ok(match size {
            Byte => self.bus.read_byte(addr & 0xFF_FFFF, function) as u32,
            Word => self.read_word(addr, function)? as u32,
            Long => {
                let high = self.read_word(addr, function)? as u32;
                high << 16 | self.read_word(addr.wrapping_add(2), function)? as u32
            }
        })
    }

    fn write(&mut self, addr: u32, val: u32, size: Size, function: u8) -> Access<()> {
        match size {
            Byte => {
                self.bus.on_access(addr, 1, true);
                self.bus.write_byte(addr & 0xFF_FFFF, val as u8, function);
                Ok(())
            }
            Word => self.write_word(addr, val as u16, function),
            Long => {
                self.write_word(addr, (val >> 16) as u16, function)?;
                self.write_word(addr.wrapping_add(2), val as u16, function)
            }
        }
    }

    /// Write a result back. The lower word of a long goes first.
    fn write_back(&mut self, addr: u32, val: u32, size: Size, function: u8) -> Access<()> {
        if size == Long {
            self.write_word(addr.wrapping_add(2), val as u16, function)?;
            return self.write_word(addr, (val >> 16) as u16, function);
        }
        self.write(addr, val, size, function)
    }

    /// Push a long, high word first.
    fn push_long(&mut self, val: u32) -> Access<()> {
        let sp = self.regs.a[7].wrapping_sub(4);
        self.regs.a[7] = sp;
        self.write(sp, val, Long, self.data_function())
    }

    fn pop(&mut self, size: Size) -> Access<u32> {
        let sp = self.regs.a[7];
        let val = self.read(sp, size, self.data_function())?;
        self.regs.a[7] = sp.wrapping_add(size.bytes());
        Ok(val)
    }

    #[inline]
    fn look_at_interrupts(&mut self) {
        self.regs.interrupt_level = self.bus.interrupt_level();
    }

    /// Fetch the word at PC.
    #[inline]
    fn fetch(&mut self) -> Access<u16> {
        let word = self.read_word(self.regs.pc, self.program_function())?;
        self.regs.pc = self.regs.pc.wrapping_add(2);
        Ok(word)
    }

    /// Take a word of the instruction out of the queue, and fetch another.
    #[inline]
    fn extension(&mut self) -> Access<u16> {
        let word = self.regs.prefetch[1];
        self.regs.prefetch[1] = self.fetch()?;
        Ok(word)
    }

    fn immediate(&mut self, size: Size) -> Access<u32> {
        Ok(match size {
            Byte => self.extension()? as u32 & 0xFF,
            Word => self.extension()? as u32,
            Long => {
                let high = self.extension()? as u32;
                high << 16 | self.extension()? as u32
            }
        })
    }

    /// Move the next instruction into place. All instructions do this once.
    #[inline]
    fn next(&mut self) -> Access<()> {
        self.look_at_interrupts();
        self.regs.prefetch[0] = self.regs.prefetch[1];
        self.regs.prefetch[1] = self.fetch()?;
        Ok(())
    }

    /// Fill the queue after a jump to PC.
    fn refill(&mut self) -> Access<()> {
        self.regs.prefetch[1] = self.fetch()?;
        self.next()
    }

    fn jump(&mut self, target: u32) -> Access<()> {
        self.check_target(target, 2)?;
        self.regs.pc = target;
        self.refill()
    }

    /// Fail a jump to an odd address while PC still is at the old place.
    fn check_target(&self, target: u32, pc_lag: u32) -> Access<()> {
        if target & 1 == 0 {
            return Ok(());
        }
        Err(Fault {
            addr: target,
            function: self.program_function(),
            is_read: true,
            pc_lag,
        })
    }

    // --- Exceptions ---

    fn set_sr(&mut self, sr: u16) {
        let sr = sr & SR_MASK;
        if (sr ^ self.regs.sr) & SUPERVISOR != 0 {
            std::mem::swap(&mut self.regs.a[7], &mut self.regs.other_sp);
        }
        self.regs.sr = sr;
    }

    /// Enter supervisor mode. Returns the status register from before.
    fn begin_exception(&mut self) -> u16 {
        let sr = self.regs.sr;
        self.set_sr((sr | SUPERVISOR) & !TRACE);
        sr
    }

    fn jump_to_vector(&mut self, number: u8) -> Access<()> {
        let target = self.read(number as u32 * 4, Long, SUPERVISOR_DATA)?;
        self.regs.pc = target;
        self.regs.prefetch[1] = self.fetch()?;
        self.bus.idle(2);
        self.next()
    }

    /// Push the frame of three words, in the chip's order.
    fn push_frame(&mut self, pc: u32, sr: u16) -> Access<()> {
        let sp = self.regs.a[7].wrapping_sub(6);
        self.regs.a[7] = sp;
        self.write_word(sp.wrapping_add(4), pc as u16, SUPERVISOR_DATA)?;
        self.write_word(sp, sr, SUPERVISOR_DATA)?;
        self.write_word(sp.wrapping_add(2), (pc >> 16) as u16, SUPERVISOR_DATA)
    }

    /// An exception that returns to the next instruction
    fn exception(&mut self, number: u8, idle: u32) -> Access<()> {
        let pc = self.regs.pc.wrapping_sub(4);
        self.exception_at(number, idle, pc)
    }

    fn exception_at(&mut self, number: u8, idle: u32, pc: u32) -> Access<()> {
        if idle > 0 {
            self.bus.idle(idle);
        }
        let sr = self.begin_exception();
        self.push_frame(pc, sr)?;
        self.jump_to_vector(number)
    }

    /// An instruction that cannot be executed: the frame points to it.
    fn reject(&mut self, number: u8) -> Access<()> {
        self.exception(number, 4)
    }

    fn interrupt(&mut self, level: u8) -> Access<()> {
        self.bus.idle(6);
        let pc = self.regs.pc.wrapping_sub(4);
        let sr = self.begin_exception();
        self.regs.sr = self.regs.sr & !0x700 | (level as u16) << 8;
        let sp = self.regs.a[7].wrapping_sub(6);
        self.regs.a[7] = sp;
        self.write_word(sp.wrapping_add(4), pc as u16, SUPERVISOR_DATA)?;
        let number = self.bus.acknowledge_interrupt(level);
        self.bus.idle(4);
        self.write_word(sp, sr, SUPERVISOR_DATA)?;
        self.write_word(sp.wrapping_add(2), (pc >> 16) as u16, SUPERVISOR_DATA)?;
        self.jump_to_vector(number)
    }

    fn address_error(&mut self, fault: Fault) -> Access<()> {
        // The access itself takes its time, without address strobe.
        self.bus.idle(4);
        let pc = self.regs.pc.wrapping_sub(fault.pc_lag);
        // The instruction register may hold the next instruction already.
        let opcode = self.regs.prefetch[0];
        let status = opcode & 0xFFE0 | (fault.is_read as u16) << 4 | fault.function as u16 & 7;
        self.bus.idle(8);
        let sr = self.begin_exception();
        self.push_frame(pc, sr)?;
        let sp = self.regs.a[7].wrapping_sub(8);
        self.regs.a[7] = sp;
        let function = SUPERVISOR_DATA;
        self.write_word(sp.wrapping_add(6), opcode, function)?;
        self.write_word(sp.wrapping_add(4), fault.addr as u16, function)?;
        self.write_word(sp, status, function)?;
        self.write_word(sp.wrapping_add(2), (fault.addr >> 16) as u16, function)?;
        self.jump_to_vector(vector::ADDRESS_ERROR)
    }

    // --- Operands ---

    fn set_d(&mut self, reg: usize, val: u32, size: Size) {
        let d = &mut self.regs.d[reg];
        *d = *d & !size.mask() | val & size.mask();
    }

    /// The stack pointer stays even.
    fn step_of(reg: usize, size: Size) -> u32 {
        match size {
            Byte if reg == 7 => 2,
            _ => size.bytes(),
        }
    }

    /// Take back a postincrement after a fault: the chip writes the register
    /// after the access.
    fn undo_increment(&mut self, mode: Mode, reg: u16, size: Size) {
        if mode == POSTINCREMENT {
            let reg = reg as usize & 7;
            self.regs.a[reg] = self.regs.a[reg].wrapping_sub(Self::step_of(reg, size));
        }
    }

    fn index(&self, word: u16) -> u32 {
        let reg = word as usize >> 12 & 7;
        let val = if word & 0x8000 != 0 {
            self.regs.a[reg]
        } else {
            self.regs.d[reg]
        };
        let val = if word & 0x800 != 0 {
            val
        } else {
            Word.sign_extend(val)
        };
        val.wrapping_add(Byte.sign_extend(word as u32))
    }

    /// Work out where an operand is. This fetches the words that belong to it.
    /// The delay of the predecrement mode is left to the caller.
    fn locate(&mut self, mode: Mode, reg: u16, size: Size) -> Access<Place> {
        let reg = reg as usize & 7;
        let mut function = self.data_function();
        let addr = match mode {
            DATA => return Ok(Place::Data(reg)),
            ADDRESS => return Ok(Place::Address(reg)),
            IMMEDIATE => return Ok(Place::Immediate(self.immediate(size)?)),
            INDIRECT => self.regs.a[reg],
            POSTINCREMENT => {
                let addr = self.regs.a[reg];
                self.regs.a[reg] = addr.wrapping_add(Self::step_of(reg, size));
                addr
            }
            PREDECREMENT => {
                let addr = self.regs.a[reg].wrapping_sub(Self::step_of(reg, size));
                self.regs.a[reg] = addr;
                addr
            }
            DISPLACEMENT => {
                let base = self.regs.a[reg];
                base.wrapping_add(self.immediate(Word)? as i16 as u32)
            }
            INDEX => {
                self.bus.idle(2);
                let offset = self.index(self.regs.prefetch[1]);
                let addr = self.regs.a[reg].wrapping_add(offset);
                self.extension()?;
                addr
            }
            ABSOLUTE_SHORT => self.immediate(Word)? as i16 as u32,
            ABSOLUTE_LONG => self.immediate(Long)?,
            _ => {
                function = self.program_function();
                let base = self.regs.pc.wrapping_sub(2);
                if mode == PC_DISPLACEMENT {
                    base.wrapping_add(self.immediate(Word)? as i16 as u32)
                } else {
                    self.bus.idle(2);
                    let offset = self.index(self.regs.prefetch[1]);
                    self.extension()?;
                    base.wrapping_add(offset)
                }
            }
        };
        Ok(Place::Memory { addr, function })
    }

    fn load(&mut self, place: Place, size: Size) -> Access<u32> {
        Ok(match place {
            Place::Data(reg) => self.regs.d[reg] & size.mask(),
            Place::Address(reg) => self.regs.a[reg] & size.mask(),
            Place::Immediate(val) => val,
            Place::Memory { addr, function } => self.read(addr, size, function)?,
        })
    }

    /// Write a result to where the operand was read.
    fn store(&mut self, place: Place, val: u32, size: Size) -> Access<()> {
        match place {
            Place::Data(reg) => self.set_d(reg, val, size),
            Place::Memory { addr, function } => self.write_back(addr, val, size, function)?,
            Place::Address(_) | Place::Immediate(_) => unreachable!("not alterable"),
        }
        Ok(())
    }

    /// Locate and read a source operand.
    fn operand(&mut self, mode: Mode, reg: u16, size: Size) -> Access<(Place, u32)> {
        if mode == PREDECREMENT {
            self.bus.idle(2);
        }
        let place = self.locate(mode, reg, size)?;
        let val = self.load(place, size).map_err(|fault| {
            if size == Long {
                self.undo_increment(mode, reg, size);
            }
            let pc_lag = match mode {
                PREDECREMENT if size == Word => 0,
                DISPLACEMENT | INDEX | PC_DISPLACEMENT | PC_INDEX => 4,
                _ => 2,
            };
            Fault { pc_lag, ..fault }
        })?;
        Ok((place, val))
    }

    // --- Flags ---

    fn set_ccr(&mut self, mask: u16, flags: u16) {
        self.regs.sr = self.regs.sr & !mask | flags & mask;
    }

    fn flag(&self, flag: u16) -> bool {
        self.regs.sr & flag != 0
    }

    fn nz(val: u32, size: Size) -> u16 {
        (if val & size.mask() == 0 { ZERO } else { 0 })
            | (if val & size.sign() != 0 { NEGATIVE } else { 0 })
    }

    /// N and Z from a value; V and C are cleared.
    fn set_logic_flags(&mut self, val: u32, size: Size) {
        self.set_ccr(NEGATIVE | ZERO | OVERFLOW | CARRY, Self::nz(val, size));
    }

    fn add(&mut self, a: u32, b: u32, carry: bool, size: Size) -> (u32, u16) {
        let sum = a.wrapping_add(b).wrapping_add(carry as u32) & size.mask();
        let carries = a & b | (a | b) & !sum;
        let overflow = (a ^ sum) & (b ^ sum);
        let mut flags = Self::nz(sum, size);
        if carries & size.sign() != 0 {
            flags |= CARRY | EXTEND;
        }
        if overflow & size.sign() != 0 {
            flags |= OVERFLOW;
        }
        (sum, flags)
    }

    /// `a - b`
    fn sub(&mut self, a: u32, b: u32, borrow: bool, size: Size) -> (u32, u16) {
        let difference = a.wrapping_sub(b).wrapping_sub(borrow as u32) & size.mask();
        let borrows = !a & b | (!a | b) & difference;
        let overflow = (a ^ b) & (a ^ difference);
        let mut flags = Self::nz(difference, size);
        if borrows & size.sign() != 0 {
            flags |= CARRY | EXTEND;
        }
        if overflow & size.sign() != 0 {
            flags |= OVERFLOW;
        }
        (difference, flags)
    }

    /// Calculate `a op b` and set the flags.
    fn alu(&mut self, op: Alu, a: u32, b: u32, size: Size) -> u32 {
        const ALL: u16 = 0x1F;
        match op {
            Alu::Or | Alu::And | Alu::Eor => {
                let val = match op {
                    Alu::Or => a | b,
                    Alu::And => a & b,
                    _ => a ^ b,
                };
                self.set_logic_flags(val, size);
                val
            }
            Alu::Add => {
                let (val, flags) = self.add(a, b, false, size);
                self.set_ccr(ALL, flags);
                val
            }
            Alu::Sub => {
                let (val, flags) = self.sub(a, b, false, size);
                self.set_ccr(ALL, flags);
                val
            }
            Alu::Cmp => {
                let (val, flags) = self.sub(a, b, false, size);
                self.set_ccr(ALL & !EXTEND, flags);
                val
            }
        }
    }

    fn condition(&self, code: u16) -> bool {
        let (c, v) = (self.flag(CARRY), self.flag(OVERFLOW));
        let (z, n) = (self.flag(ZERO), self.flag(NEGATIVE));
        let holds = match code >> 1 & 7 {
            0 => true,
            1 => !c && !z,
            2 => !c,
            3 => !z,
            4 => !v,
            5 => !n,
            6 => n == v,
            _ => n == v && !z,
        };
        holds == (code & 1 == 0)
    }

    // --- Instructions ---

    fn execute(&mut self, op: u16) -> Access<()> {
        let reg = op & 7;
        let mode = mode_of(op >> 3, reg);
        let size = Size::from_bits(op >> 6);
        let upper = op as usize >> 9 & 7;
        match op >> 12 {
            0x0 => self.execute_0(op, mode, reg),
            0x1 => self.move_data(op, Byte),
            0x2 => self.move_data(op, Long),
            0x3 => self.move_data(op, Word),
            0x4 => self.execute_4(op, mode, reg),
            0x5 => match size {
                Some(size) => self.quick(op, mode, reg, size),
                None if mode == ADDRESS => self.decrement_and_branch(op),
                None => self.set_conditionally(op, mode, reg),
            },
            0x6 => self.branch(op),
            0x7 if op & 0x100 == 0 => {
                let val = op as i8 as u32;
                self.regs.d[upper] = val;
                self.set_logic_flags(val, Long);
                self.next()
            }
            0x8 => match size {
                None => self.divide(op, mode, reg),
                Some(Byte) if op & 0x130 == 0x100 => self.decimal(op, false),
                Some(size) => self.arithmetic(op, Alu::Or, mode, reg, size),
            },
            0x9 | 0xD => {
                let kind = if op >> 12 == 9 { Alu::Sub } else { Alu::Add };
                match size {
                    None => self.address_arithmetic(op, kind, mode, reg),
                    Some(size) if op & 0x130 == 0x100 => self.extended(op, kind, size),
                    Some(size) => self.arithmetic(op, kind, mode, reg, size),
                }
            }
            0xB => match size {
                None => self.address_arithmetic(op, Alu::Cmp, mode, reg),
                Some(size) if op & 0x138 == 0x108 => self.compare_memory(op, size),
                Some(size) if op & 0x100 != 0 => self.arithmetic(op, Alu::Eor, mode, reg, size),
                Some(size) => self.arithmetic(op, Alu::Cmp, mode, reg, size),
            },
            0xC => match size {
                None => self.multiply(op, mode, reg),
                Some(Byte) if op & 0x130 == 0x100 => self.decimal(op, true),
                Some(_) if op & 0x130 == 0x100 => self.exchange(op),
                Some(size) => self.arithmetic(op, Alu::And, mode, reg, size),
            },
            0xE => match size {
                Some(size) => self.shift_register(op, size),
                None => self.shift_memory(op, mode, reg),
            },
            0xA => self.reject(vector::LINE_A),
            0xF => self.reject(vector::LINE_F),
            _ => self.reject(vector::ILLEGAL),
        }
    }

    /// Immediate operands, bit operations and MOVEP
    fn execute_0(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if op & 0x138 == 0x108 {
            return self.move_peripheral(op);
        }
        if op & 0x100 != 0 {
            let bit = self.regs.d[op as usize >> 9 & 7];
            return self.bit_operation(op, bit, mode, reg);
        }
        let kind = match op >> 9 & 7 {
            0 => Alu::Or,
            1 => Alu::And,
            2 => Alu::Sub,
            3 => Alu::Add,
            4 => {
                if !is_data(mode) || mode == IMMEDIATE {
                    return self.reject(vector::ILLEGAL);
                }
                let bit = self.immediate(Word)?;
                return self.bit_operation(op, bit, mode, reg);
            }
            5 => Alu::Eor,
            6 => Alu::Cmp,
            _ => return self.reject(vector::ILLEGAL),
        };
        let Some(size) = Size::from_bits(op >> 6) else {
            return self.reject(vector::ILLEGAL);
        };
        if mode == IMMEDIATE && size != Long && matches!(kind, Alu::Or | Alu::And | Alu::Eor) {
            return self.status_operation(kind, size);
        }
        if !is_data_alterable(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let source = self.immediate(size)?;
        let (place, val) = self.operand(mode, reg, size)?;
        let result = self.alu(kind, val, source, size);
        self.next()?;
        if let Place::Data(_) = place {
            if size == Long {
                self.bus.idle(if kind == Alu::Cmp { 2 } else { 4 });
            }
        }
        if kind != Alu::Cmp {
            self.store(place, result, size)?;
        }
        Ok(())
    }

    /// ORI, ANDI and EORI to CCR and SR
    fn status_operation(&mut self, kind: Alu, size: Size) -> Access<()> {
        if size == Word && !self.regs.is_supervisor() {
            return self.reject(vector::PRIVILEGE);
        }
        let val = self.immediate(Word)? as u16;
        self.bus.idle(8);
        let mask = if size == Byte { 0xFF } else { 0xFFFF };
        let sr = self.regs.sr;
        let result = match kind {
            Alu::Or => sr | val & mask,
            Alu::And => sr & (val | !mask),
            _ => sr ^ val & mask,
        };
        self.set_sr(result);
        self.refetch()
    }

    /// Fetch the word in the queue again: its function code may have changed.
    fn refetch(&mut self) -> Access<()> {
        self.regs.pc = self.regs.pc.wrapping_sub(2);
        self.refill()
    }

    /// BTST, BCHG, BCLR and BSET
    fn bit_operation(&mut self, op: u16, bit: u32, mode: Mode, reg: u16) -> Access<()> {
        let kind = op >> 6 & 3;
        if !(if kind == 0 {
            is_data(mode)
        } else {
            is_data_alterable(mode)
        }) {
            return self.reject(vector::ILLEGAL);
        }
        let size = if mode == DATA { Long } else { Byte };
        let (place, val) = self.operand(mode, reg, size)?;
        let bit = bit & (size.bytes() * 8 - 1);
        let mask = 1 << bit;
        self.set_ccr(ZERO, if val & mask == 0 { ZERO } else { 0 });
        self.next()?;
        let result = match kind {
            0 => {
                if mode == DATA || mode == IMMEDIATE {
                    self.bus.idle(2);
                }
                return Ok(());
            }
            1 => val ^ mask,
            2 => val & !mask,
            _ => val | mask,
        };
        if mode == DATA {
            let clear = if kind == 2 { 2 } else { 0 };
            self.bus.idle(2 + clear + if bit > 15 { 2 } else { 0 });
        }
        self.store(place, result, size)
    }

    fn move_peripheral(&mut self, op: u16) -> Access<()> {
        let reg = op as usize >> 9 & 7;
        let base = self.regs.a[op as usize & 7];
        let addr = base.wrapping_add(self.immediate(Word)? as i16 as u32);
        let count = if op & 0x40 != 0 { 4 } else { 2 };
        let function = self.data_function();
        let mut val = self.regs.d[reg];
        for n in 0..count {
            let addr = addr.wrapping_add(n * 2);
            if op & 0x80 != 0 {
                let byte = val >> (8 * (count - 1 - n));
                self.write(addr, byte, Byte, function)?;
            } else {
                val = val << 8 | self.read(addr, Byte, function)?;
            }
        }
        if op & 0x80 == 0 {
            let size = if count == 4 { Long } else { Word };
            self.set_d(reg, val, size);
        }
        self.next()
    }

    fn move_data(&mut self, op: u16, size: Size) -> Access<()> {
        let (reg, target) = (op & 7, op >> 9 & 7);
        let mode = mode_of(op >> 3, reg);
        let target_mode = mode_of(op >> 6, target);
        if mode > IMMEDIATE
            || !is_alterable(target_mode)
            || size == Byte && (mode == ADDRESS || target_mode == ADDRESS)
        {
            return self.reject(vector::ILLEGAL);
        }
        let (place, val) = self.operand(mode, reg, size)?;
        let from_memory = matches!(place, Place::Memory { .. });
        match target_mode {
            DATA => {
                self.set_logic_flags(val, size);
                self.set_d(target as usize, val, size);
                self.next()
            }
            ADDRESS => {
                self.regs.a[target as usize] = size.sign_extend(val);
                self.next()
            }
            PREDECREMENT => {
                self.set_logic_flags(val, size);
                let ir = self.regs.prefetch[0];
                self.next()?;
                let place = self.locate(target_mode, target, size)?;
                self.store(place, val, size).map_err(|fault| {
                    if size == Long {
                        // This is before the register and the next instruction
                        // are written.
                        let a = &mut self.regs.a[target as usize];
                        *a = a.wrapping_add(4);
                        self.regs.prefetch[0] = ir;
                    }
                    Fault { pc_lag: 2, ..fault }
                })
            }
            ABSOLUTE_LONG if from_memory => {
                self.set_logic_flags(val, size);
                // The lower half of the address is still in the queue.
                let high = self.extension()? as u32;
                let addr = high << 16 | self.regs.prefetch[1] as u32;
                self.write(addr, val, size, self.data_function())
                    .map_err(|fault| {
                        if size == Long {
                            self.set_logic_flags(val, Word);
                        }
                        Fault { pc_lag: 2, ..fault }
                    })?;
                self.extension()?;
                self.next()
            }
            _ => {
                let before = self.regs.sr;
                self.set_logic_flags(val, size);
                if let Place::Memory { addr, function } = self.locate(target_mode, target, size)? {
                    self.write(addr, val, size, function).map_err(|fault| {
                        self.undo_increment(target_mode, target, size);
                        let pc_lag = match target_mode {
                            INDIRECT | POSTINCREMENT => 0,
                            _ => 2,
                        };
                        if size == Long {
                            // The flags of a long are not ready yet.
                            match target_mode {
                                INDIRECT | POSTINCREMENT if from_memory => {
                                    self.set_logic_flags(val, Word);
                                }
                                INDIRECT | POSTINCREMENT => self.set_ccr(0x1F, before),
                                DISPLACEMENT | INDEX if !from_memory => {
                                    self.set_ccr(OVERFLOW | CARRY, before);
                                }
                                _ => {}
                            }
                        }
                        Fault { pc_lag, ..fault }
                    })?;
                }
                self.next()
            }
        }
    }

    fn execute_4(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        let size = Size::from_bits(op >> 6);
        if op & 0x1C0 == 0x1C0 {
            return self.load_address(op, mode, reg);
        }
        if op & 0x1C0 == 0x180 {
            return self.check_bounds(op, mode, reg);
        }
        if op & 0x100 != 0 {
            return self.reject(vector::ILLEGAL);
        }
        match (op >> 9 & 7, size) {
            (0, None) => self.move_from_sr(mode, reg),
            (2, None) => self.move_to_status(Byte, mode, reg),
            (3, None) => self.move_to_status(Word, mode, reg),
            (0..=3, Some(size)) => self.unary(op, mode, reg, size),
            (4, Some(Byte)) => self.negate_decimal(mode, reg),
            (4, Some(Word)) if mode == DATA => {
                let val = self.regs.d[reg as usize].rotate_left(16);
                self.regs.d[reg as usize] = val;
                self.set_logic_flags(val, Long);
                self.next()
            }
            (4, Some(Word)) => self.push_address(mode, reg),
            (4, _) if mode == DATA => {
                let size = if op & 0x40 == 0 { Word } else { Long };
                let from = if size == Word { Byte } else { Word };
                let val = from.sign_extend(self.regs.d[reg as usize]);
                self.set_d(reg as usize, val, size);
                self.set_logic_flags(val, size);
                self.next()
            }
            (4, _) => self.store_multiple(op, mode, reg),
            (5, Some(size)) if is_data_alterable(mode) => {
                let (_, val) = self.operand(mode, reg, size)?;
                self.set_logic_flags(val, size);
                self.next()
            }
            (5, None) if is_data_alterable(mode) => self.test_and_set(mode, reg),
            (6, Some(Long) | None) => self.load_multiple(op, mode, reg),
            (7, Some(Long)) if is_control(mode) => {
                let target = self.jump_target(mode, reg)?;
                let back = self.return_address(mode);
                self.check_target(target, if mode == INDIRECT { 2 } else { 0 })?;
                self.jump_and_push(target, back)
            }
            (7, None) if is_control(mode) => {
                let target = self.jump_target(mode, reg)?;
                self.check_target(target, if mode == ABSOLUTE_LONG { 4 } else { 2 })?;
                self.jump(target)
            }
            (7, Some(Word)) => self.execute_4e(op, reg),
            _ => self.reject(vector::ILLEGAL),
        }
    }

    fn move_from_sr(&mut self, mode: Mode, reg: u16) -> Access<()> {
        if !is_data_alterable(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (place, _) = self.operand(mode, reg, Word)?;
        self.next()?;
        if mode == DATA {
            self.bus.idle(2);
        }
        self.store(place, self.regs.sr as u32, Word)
    }

    /// MOVE to CCR (`Byte`) and SR (`Word`)
    fn move_to_status(&mut self, size: Size, mode: Mode, reg: u16) -> Access<()> {
        if !is_data(mode) {
            return self.reject(vector::ILLEGAL);
        }
        if size == Word && !self.regs.is_supervisor() {
            return self.reject(vector::PRIVILEGE);
        }
        let (_, val) = self.operand(mode, reg, Word)?;
        self.bus.idle(4);
        let val = val as u16;
        self.set_sr(if size == Byte {
            self.regs.sr & 0xFF00 | val & 0xFF
        } else {
            val
        });
        self.refetch()
    }

    /// NEGX, CLR, NEG and NOT
    fn unary(&mut self, op: u16, mode: Mode, reg: u16, size: Size) -> Access<()> {
        if !is_data_alterable(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (place, val) = self.operand(mode, reg, size)?;
        let result = match op >> 9 & 7 {
            0 => {
                let (result, flags) = self.sub(0, val, self.flag(EXTEND), size);
                self.set_extended_flags(flags);
                result
            }
            1 => {
                self.set_logic_flags(0, size);
                0
            }
            2 => self.alu(Alu::Sub, 0, val, size),
            _ => self.alu(Alu::Eor, val, size.mask(), size),
        };
        self.next()?;
        if mode == DATA && size == Long {
            self.bus.idle(2);
        }
        self.store(place, result, size)
    }

    /// Flags of operations with X: Z is only ever cleared.
    fn set_extended_flags(&mut self, flags: u16) {
        let zero = flags & self.regs.sr & ZERO;
        self.set_ccr(0x1F, flags & !ZERO | zero);
    }

    fn test_and_set(&mut self, mode: Mode, reg: u16) -> Access<()> {
        if mode == PREDECREMENT {
            self.bus.idle(2);
        }
        let place = self.locate(mode, reg, Byte)?;
        let val = match place {
            Place::Memory { addr, function } => {
                self.bus.on_access(addr, 1, false);
                self.bus.on_access(addr, 1, true);
                self.bus.test_and_set(addr & 0xFF_FFFF, function) as u32
            }
            _ => {
                let val = self.load(place, Byte)?;
                self.store(place, val | 0x80, Byte)?;
                val
            }
        };
        self.set_logic_flags(val, Byte);
        self.next()
    }

    fn load_address(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !is_control(mode) {
            return self.reject(vector::ILLEGAL);
        }
        if let Place::Memory { addr, .. } = self.locate(mode, reg, Long)? {
            if matches!(mode, INDEX | PC_INDEX) {
                self.bus.idle(2);
            }
            self.regs.a[op as usize >> 9 & 7] = addr;
        }
        self.next()
    }

    fn push_address(&mut self, mode: Mode, reg: u16) -> Access<()> {
        if !is_control(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let Place::Memory { addr, .. } = self.locate(mode, reg, Long)? else {
            unreachable!("control modes are in memory");
        };
        if matches!(mode, INDEX | PC_INDEX) {
            self.bus.idle(2);
        }
        if matches!(mode, ABSOLUTE_SHORT | ABSOLUTE_LONG) {
            self.push_long(addr)?;
            self.next()
        } else {
            self.next()?;
            self.push_long(addr)
        }
    }

    fn check_bounds(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !is_data(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (_, bound) = self.operand(mode, reg, Word)?;
        let val = self.regs.d[op as usize >> 9 & 7] as i16;
        let bound = bound as i16;
        let zero = if val == 0 { ZERO } else { 0 };
        let negative = if val < 0 { NEGATIVE } else { 0 };
        self.set_ccr(NEGATIVE | ZERO | OVERFLOW | CARRY, negative | zero);
        self.bus.idle(4);
        // The chip looks at N and V of this difference.
        let (difference, overflow) = bound.overflowing_sub(val);
        let is_outside = difference < 0 || overflow || {
            self.bus.idle(2);
            val < 0
        };
        if is_outside {
            let pc = self.regs.pc.wrapping_sub(2);
            return self.exception_at(vector::CHK, 4, pc);
        }
        self.next()
    }

    /// Target of JMP and JSR. The words of the instruction are not replaced in
    /// the queue, except for the first one of a long address.
    fn jump_target(&mut self, mode: Mode, reg: u16) -> Access<u32> {
        let word = self.regs.prefetch[1];
        let base = match mode {
            PC_DISPLACEMENT | PC_INDEX => self.regs.pc.wrapping_sub(2),
            _ => self.regs.a[reg as usize & 7],
        };
        Ok(match mode {
            INDIRECT => base,
            DISPLACEMENT | PC_DISPLACEMENT => {
                self.bus.idle(2);
                base.wrapping_add(word as i16 as u32)
            }
            INDEX | PC_INDEX => {
                self.bus.idle(6);
                base.wrapping_add(self.index(word))
            }
            ABSOLUTE_SHORT => {
                self.bus.idle(2);
                word as i16 as u32
            }
            _ => {
                let high = self.extension()? as u32;
                high << 16 | self.regs.prefetch[1] as u32
            }
        })
    }

    /// Address after a JSR once its target is known
    fn return_address(&self, mode: Mode) -> u32 {
        match mode {
            INDIRECT => self.regs.pc.wrapping_sub(2),
            _ => self.regs.pc,
        }
    }

    /// Jump, and push an address between the two fetches.
    fn jump_and_push(&mut self, target: u32, back: u32) -> Access<()> {
        self.regs.pc = target;
        self.regs.prefetch[1] = self.fetch()?;
        self.push_long(back)?;
        self.next()
    }

    fn execute_4e(&mut self, op: u16, reg: u16) -> Access<()> {
        let is_privileged = matches!(op, 0x4E70 | 0x4E72 | 0x4E73 | 0x4E60..=0x4E6F);
        if is_privileged && !self.regs.is_supervisor() {
            return self.reject(vector::PRIVILEGE);
        }
        let reg = reg as usize;
        match op {
            0x4E40..=0x4E4F => {
                let pc = self.regs.pc.wrapping_sub(2);
                self.exception_at(vector::TRAP + (op & 15) as u8, 4, pc)
            }
            0x4E50..=0x4E57 => {
                let offset = self.immediate(Word)? as i16 as u32;
                let sp = self.regs.a[7].wrapping_sub(4);
                let val = self.regs.a[reg];
                self.push_long(val)?;
                self.regs.a[reg] = sp;
                self.regs.a[7] = sp.wrapping_add(offset);
                self.next()
            }
            0x4E58..=0x4E5F => {
                let addr = self.regs.a[reg];
                let val = self.read(addr, Long, self.data_function())?;
                self.regs.a[7] = addr.wrapping_add(4);
                self.regs.a[reg] = val;
                self.next()
            }
            0x4E60..=0x4E67 => {
                self.regs.other_sp = self.regs.a[reg];
                self.next()
            }
            0x4E68..=0x4E6F => {
                self.regs.a[reg] = self.regs.other_sp;
                self.next()
            }
            0x4E70 => {
                self.bus.reset_devices();
                self.bus.idle(128);
                self.next()
            }
            0x4E71 => self.next(),
            0x4E72 => {
                let sr = self.regs.prefetch[1];
                self.set_sr(sr);
                // PC and the queue stay. This is where STOP differs from others:
                // the address of the next instruction is PC, not PC - 4.
                self.regs.stopped = true;
                self.bus.idle(4);
                self.look_at_interrupts();
                Ok(())
            }
            0x4E73 => {
                let sr = self.pop(Word)? as u16;
                let pc = self.pop(Long)?;
                self.set_sr(sr);
                self.jump(pc)
            }
            0x4E75 => {
                let pc = self.pop(Long)?;
                self.jump(pc)
            }
            0x4E76 => {
                self.next()?;
                if self.flag(OVERFLOW) {
                    return self.exception(vector::TRAPV, 0);
                }
                Ok(())
            }
            0x4E77 => {
                let ccr = self.pop(Word)? as u16;
                let pc = self.pop(Long)?;
                self.set_ccr(0x1F, ccr);
                self.jump(pc)
            }
            _ => self.reject(vector::ILLEGAL),
        }
    }

    fn store_multiple(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !(is_control(mode) && is_alterable(mode) || mode == PREDECREMENT) {
            return self.reject(vector::ILLEGAL);
        }
        let size = if op & 0x40 == 0 { Word } else { Long };
        let list = self.extension()?;
        let register = |regs: &Registers, n: usize| match n {
            0..=7 => regs.d[n],
            _ => regs.a[n - 8],
        };
        if mode == PREDECREMENT {
            // The list is reversed, and the longs are written lower word first.
            let function = self.data_function();
            let reg = reg as usize;
            let mut addr = self.regs.a[reg];
            for n in (0..16).filter(|n| list >> n & 1 != 0) {
                let val = register(&self.regs, 15 - n);
                addr = addr.wrapping_sub(size.bytes());
                self.write_back(addr, val, size, function)?;
            }
            self.regs.a[reg] = addr;
        } else if let Place::Memory { mut addr, function } = self.locate(mode, reg, size)? {
            for n in (0..16).filter(|n| list >> n & 1 != 0) {
                let val = register(&self.regs, n);
                self.write(addr, val, size, function)?;
                addr = addr.wrapping_add(size.bytes());
            }
        }
        self.next()
    }

    fn load_multiple(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !(is_control(mode) || mode == POSTINCREMENT) {
            return self.reject(vector::ILLEGAL);
        }
        let size = if op & 0x40 == 0 { Word } else { Long };
        let list = self.extension()?;
        let place = if mode == POSTINCREMENT {
            Place::Memory {
                addr: self.regs.a[reg as usize],
                function: self.data_function(),
            }
        } else {
            self.locate(mode, reg, size)?
        };
        if let Place::Memory { mut addr, function } = place {
            for n in (0..16).filter(|n| list >> n & 1 != 0) {
                let val = size.sign_extend(self.read(addr, size, function)?);
                match n {
                    0..=7 => self.regs.d[n] = val,
                    _ => self.regs.a[n - 8] = val,
                }
                addr = addr.wrapping_add(size.bytes());
            }
            // The chip reads one word too many.
            self.read_word(addr, function)?;
            if mode == POSTINCREMENT {
                self.regs.a[reg as usize] = addr;
            }
        }
        self.next()
    }

    /// ADDQ and SUBQ
    fn quick(&mut self, op: u16, mode: Mode, reg: u16, size: Size) -> Access<()> {
        if !is_alterable(mode) || mode == ADDRESS && size == Byte {
            return self.reject(vector::ILLEGAL);
        }
        let val = match op >> 9 & 7 {
            0 => 8,
            n => n as u32,
        };
        let is_sub = op & 0x100 != 0;
        if mode == ADDRESS {
            let a = &mut self.regs.a[reg as usize];
            *a = if is_sub {
                a.wrapping_sub(val)
            } else {
                a.wrapping_add(val)
            };
            self.next()?;
            self.bus.idle(4);
            return Ok(());
        }
        let (place, old) = self.operand(mode, reg, size)?;
        let kind = if is_sub { Alu::Sub } else { Alu::Add };
        let result = self.alu(kind, old, val, size);
        self.next()?;
        if mode == DATA && size == Long {
            self.bus.idle(4);
        }
        self.store(place, result, size)
    }

    fn set_conditionally(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !is_data_alterable(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let holds = self.condition(op >> 8);
        let (place, _) = self.operand(mode, reg, Byte)?;
        self.next()?;
        if mode == DATA && holds {
            self.bus.idle(2);
        }
        self.store(place, if holds { 0xFF } else { 0 }, Byte)
    }

    fn decrement_and_branch(&mut self, op: u16) -> Access<()> {
        let target = self
            .regs
            .pc
            .wrapping_sub(2)
            .wrapping_add(self.regs.prefetch[1] as i16 as u32);
        if self.condition(op >> 8) {
            self.bus.idle(4);
            self.extension()?;
            return self.next();
        }
        self.bus.idle(2);
        let reg = op as usize & 7;
        let count = (self.regs.d[reg] as u16).wrapping_sub(1);
        if count != 0xFFFF {
            self.check_target(target, 0)?;
            self.set_d(reg, count as u32, Word);
            return self.jump(target);
        }
        // The chip has already begun to fetch at the target.
        self.read_word(target, self.program_function())?;
        self.set_d(reg, count as u32, Word);
        self.extension()?;
        self.next()
    }

    /// Bcc, BRA and BSR
    fn branch(&mut self, op: u16) -> Access<()> {
        let is_long = op & 0xFF == 0;
        let offset = if is_long {
            self.regs.prefetch[1] as i16 as u32
        } else {
            op as i8 as u32
        };
        let base = self.regs.pc.wrapping_sub(2);
        let target = base.wrapping_add(offset);
        if op >> 8 & 15 == 1 {
            let back = if is_long { base.wrapping_add(2) } else { base };
            self.bus.idle(2);
            self.push_long(back)?;
            self.regs.pc = target;
            return self.refill();
        }
        if self.condition(op >> 8) {
            self.bus.idle(2);
            return self.jump(target);
        }
        self.bus.idle(4);
        if is_long {
            self.extension()?;
        }
        self.next()
    }

    /// ADD, SUB, AND, OR, EOR and CMP between a data register and an operand
    fn arithmetic(&mut self, op: u16, kind: Alu, mode: Mode, reg: u16, size: Size) -> Access<()> {
        let data = op as usize >> 9 & 7;
        if kind == Alu::Eor || op & 0x100 != 0 {
            let is_valid = if kind == Alu::Eor {
                is_data_alterable(mode)
            } else {
                is_memory_alterable(mode)
            };
            if !is_valid {
                return self.reject(vector::ILLEGAL);
            }
            let (place, val) = self.operand(mode, reg, size)?;
            let result = self.alu(kind, val, self.regs.d[data] & size.mask(), size);
            self.next()?;
            if mode == DATA && size == Long {
                self.bus.idle(4);
            }
            return self.store(place, result, size);
        }
        let is_valid = match kind {
            Alu::Or | Alu::And => is_data(mode),
            _ => mode <= IMMEDIATE && !(mode == ADDRESS && size == Byte),
        };
        if !is_valid {
            return self.reject(vector::ILLEGAL);
        }
        let (place, val) = self.operand(mode, reg, size)?;
        let result = self.alu(kind, self.regs.d[data] & size.mask(), val, size);
        self.next()?;
        if size == Long {
            let in_memory = matches!(place, Place::Memory { .. });
            let is_short = in_memory || kind == Alu::Cmp;
            self.bus.idle(if is_short { 2 } else { 4 });
        }
        if kind != Alu::Cmp {
            self.set_d(data, result, size);
        }
        Ok(())
    }

    /// ADDA, SUBA and CMPA
    fn address_arithmetic(&mut self, op: u16, kind: Alu, mode: Mode, reg: u16) -> Access<()> {
        if mode > IMMEDIATE {
            return self.reject(vector::ILLEGAL);
        }
        let size = if op & 0x100 == 0 { Word } else { Long };
        let (place, val) = self.operand(mode, reg, size)?;
        let val = size.sign_extend(val);
        let target = op as usize >> 9 & 7;
        let old = self.regs.a[target];
        self.next()?;
        match kind {
            Alu::Cmp => {
                self.alu(kind, old, val, Long);
                self.bus.idle(2);
                return Ok(());
            }
            Alu::Add => self.regs.a[target] = old.wrapping_add(val),
            _ => self.regs.a[target] = old.wrapping_sub(val),
        }
        let is_short = size == Long && matches!(place, Place::Memory { .. });
        self.bus.idle(if is_short { 2 } else { 4 });
        Ok(())
    }

    /// ADDX and SUBX
    fn extended(&mut self, op: u16, kind: Alu, size: Size) -> Access<()> {
        let (source, target) = (op as usize & 7, op as usize >> 9 & 7);
        let calculate = |cpu: &mut Self, a: u32, b: u32| {
            let x = cpu.flag(EXTEND);
            let (val, flags) = match kind {
                Alu::Add => cpu.add(a, b, x, size),
                _ => cpu.sub(a, b, x, size),
            };
            cpu.set_extended_flags(flags);
            val
        };
        if op & 8 == 0 {
            let (a, b) = (self.regs.d[target], self.regs.d[source]);
            let val = calculate(self, a & size.mask(), b & size.mask());
            self.next()?;
            if size == Long {
                self.bus.idle(4);
            }
            self.set_d(target, val, size);
            return Ok(());
        }
        self.bus.idle(2);
        let b = self.read_down(source, size)?;
        let a = self.read_down(target, size)?;
        let val = calculate(self, a, b);
        let (addr, function) = (self.regs.a[target], self.data_function());
        if size == Long {
            self.write_word(addr.wrapping_add(2), val as u16, function)?;
            self.next()?;
            return self.write_word(addr, (val >> 16) as u16, function);
        }
        self.next()?;
        self.write(addr, val, size, function)
    }

    /// Read with predecrement, the lower word of a long first.
    fn read_down(&mut self, reg: usize, size: Size) -> Access<u32> {
        let function = self.data_function();
        if size != Long {
            let addr = self.regs.a[reg].wrapping_sub(Self::step_of(reg, size));
            self.regs.a[reg] = addr;
            return self.read(addr, size, function);
        }
        // The register is only written after both words.
        let addr = self.regs.a[reg].wrapping_sub(4);
        self.bus.on_access(addr, 4, false);
        let low = self.read_word(addr.wrapping_add(2), function)? as u32;
        let high = self.read_word(addr, function)? as u32;
        self.regs.a[reg] = addr;
        Ok(high << 16 | low)
    }

    /// CMPM
    fn compare_memory(&mut self, op: u16, size: Size) -> Access<()> {
        let (_, b) = self.operand(POSTINCREMENT, op, size).map_err(|fault| {
            if size == Long {
                let a = &mut self.regs.a[op as usize & 7];
                *a = a.wrapping_add(2);
            }
            Fault { pc_lag: 0, ..fault }
        })?;
        let target = op >> 9;
        let (_, a) = self.operand(POSTINCREMENT, target, size).map_err(|fault| {
            if size == Word {
                self.undo_increment(POSTINCREMENT, target, size);
            }
            Fault { pc_lag: 0, ..fault }
        })?;
        self.alu(Alu::Cmp, a, b, size);
        self.next()
    }

    fn exchange(&mut self, op: u16) -> Access<()> {
        let (x, y) = (op as usize >> 9 & 7, op as usize & 7);
        let regs = &mut self.regs;
        match op >> 3 & 0x1F {
            0b01000 => regs.d.swap(x, y),
            0b01001 => regs.a.swap(x, y),
            0b10001 => std::mem::swap(&mut regs.d[x], &mut regs.a[y]),
            _ => return self.reject(vector::ILLEGAL),
        }
        self.next()?;
        self.bus.idle(2);
        Ok(())
    }

    // --- Decimal arithmetic ---

    /// ABCD and SBCD
    fn decimal(&mut self, op: u16, is_add: bool) -> Access<()> {
        let (source, target) = (op as usize & 7, op as usize >> 9 & 7);
        if op & 8 == 0 {
            let (a, b) = (self.regs.d[target] & 0xFF, self.regs.d[source] & 0xFF);
            let val = self.add_or_subtract_decimal(a, b, is_add);
            self.next()?;
            self.bus.idle(2);
            self.set_d(target, val, Byte);
            return Ok(());
        }
        self.bus.idle(2);
        let b = self.read_down(source, Byte)?;
        let a = self.read_down(target, Byte)?;
        let val = self.add_or_subtract_decimal(a, b, is_add);
        self.next()?;
        self.write(self.regs.a[target], val, Byte, self.data_function())
    }

    fn negate_decimal(&mut self, mode: Mode, reg: u16) -> Access<()> {
        if !is_data_alterable(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (place, val) = self.operand(mode, reg, Byte)?;
        let val = self.add_or_subtract_decimal(0, val, false);
        self.next()?;
        if mode == DATA {
            self.bus.idle(2);
        }
        self.store(place, val, Byte)
    }

    /// Calculate in binary and correct both digits. V tells that the correction
    /// changed the sign.
    fn add_or_subtract_decimal(&mut self, a: u32, b: u32, is_add: bool) -> u32 {
        let x = self.flag(EXTEND) as u32;
        let (binary, result, carry);
        if is_add {
            binary = a + b + x;
            let half = (a & 15) + (b & 15) + x > 9;
            let low = binary + if half { 6 } else { 0 };
            carry = low > 0x9F;
            result = low + if carry { 0x60 } else { 0 };
        } else {
            binary = a.wrapping_sub(b).wrapping_sub(x);
            let half = (a & 15) < (b & 15) + x;
            let low = binary.wrapping_sub(if half { 6 } else { 0 });
            let borrow = a < b + x;
            carry = low & 0x300 != 0;
            result = low.wrapping_sub(if borrow { 0x60 } else { 0 });
        }
        let result = result & 0xFF;
        let changed = if is_add {
            !binary & result
        } else {
            binary & !result
        };
        let mut flags = Self::nz(result, Byte);
        if carry {
            flags |= CARRY | EXTEND;
        }
        if changed & 0x80 != 0 {
            flags |= OVERFLOW;
        }
        self.set_extended_flags(flags);
        result
    }

    // --- Multiplication and division ---

    fn multiply(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !is_data(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (_, val) = self.operand(mode, reg, Word)?;
        let target = op as usize >> 9 & 7;
        let other = self.regs.d[target];
        // A step takes longer when it has to add (MULU) or when the bit differs
        // from the one before (MULS, Booth's algorithm).
        let (result, additions) = if op & 0x100 == 0 {
            (val * (other & 0xFFFF), val.count_ones())
        } else {
            let product = (val as i16 as i32) * (other as i16 as i32);
            (product as u32, ((val << 1 ^ val) & 0xFFFF).count_ones())
        };
        self.next()?;
        self.bus.idle(34 + 2 * additions);
        self.regs.d[target] = result;
        self.set_logic_flags(result, Long);
        Ok(())
    }

    fn divide(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if !is_data(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (_, divisor) = self.operand(mode, reg, Word)?;
        let target = op as usize >> 9 & 7;
        let dividend = self.regs.d[target];
        if divisor == 0 {
            self.set_ccr(NEGATIVE | ZERO | OVERFLOW | CARRY, 0);
            self.bus.idle(4);
            let pc = self.regs.pc.wrapping_sub(2);
            return self.exception_at(vector::ZERO_DIVIDE, 4, pc);
        }
        let (result, clocks) = if op & 0x100 == 0 {
            divide_unsigned(dividend, divisor)
        } else {
            divide_signed(dividend as i32, divisor as i16)
        };
        self.bus.idle(clocks);
        match result {
            Some((quotient, remainder)) => {
                self.regs.d[target] = (remainder as u32) << 16 | quotient as u32;
                self.set_logic_flags(quotient as u32, Word);
            }
            None => self.set_ccr(NEGATIVE | ZERO | OVERFLOW | CARRY, NEGATIVE | OVERFLOW),
        }
        self.next()
    }

    // --- Shifts ---

    fn shift_register(&mut self, op: u16, size: Size) -> Access<()> {
        let field = op as usize >> 9 & 7;
        let count = if op & 0x20 != 0 {
            self.regs.d[field] & 63
        } else if field == 0 {
            8
        } else {
            field as u32
        };
        let reg = op as usize & 7;
        let val = self.shift(op >> 3 & 3, op & 0x100 != 0, self.regs.d[reg], count, size);
        self.next()?;
        self.bus.idle(2 * count + if size == Long { 4 } else { 2 });
        self.set_d(reg, val, size);
        Ok(())
    }

    fn shift_memory(&mut self, op: u16, mode: Mode, reg: u16) -> Access<()> {
        if op & 0x800 != 0 || !is_memory_alterable(mode) {
            return self.reject(vector::ILLEGAL);
        }
        let (place, val) = self.operand(mode, reg, Word)?;
        let val = self.shift(op >> 9 & 3, op & 0x100 != 0, val, 1, Word);
        self.next()?;
        self.store(place, val, Word)
    }

    /// ASx (0), LSx (1), ROXx (2) and ROx (3), and their flags
    fn shift(&mut self, kind: u16, left: bool, val: u32, count: u32, size: Size) -> u32 {
        let (mask, sign) = (size.mask(), size.sign());
        let mut val = val & mask;
        let mut extend = self.flag(EXTEND);
        // Without a step, C is clear, but ROXx copies X.
        let mut carry = kind == 2 && extend;
        let mut overflow = false;
        for _ in 0..count {
            let old = val;
            carry = val & if left { sign } else { 1 } != 0;
            val = if left { val << 1 & mask } else { val >> 1 };
            let fill = match kind {
                0 => !left && old & sign != 0,
                1 => false,
                2 => extend,
                _ => carry,
            };
            if fill {
                val |= if left { 1 } else { sign };
            }
            if kind != 3 {
                extend = carry;
            }
            overflow |= kind == 0 && (old ^ val) & sign != 0;
        }
        let mut flags = Self::nz(val, size);
        for (is_set, flag) in [(carry, CARRY), (extend, EXTEND), (overflow, OVERFLOW)] {
            if is_set {
                flags |= flag;
            }
        }
        self.set_ccr(0x1F, flags);
        val
    }
}

/// Quotient and remainder, unless the quotient does not fit
type Quotient = Option<(u16, u16)>;

/// The chip divides bit by bit. Returns the clock cycles without the fetch.
fn divide_unsigned(dividend: u32, divisor: u32) -> (Quotient, u32) {
    if dividend >> 16 >= divisor {
        return (None, 6);
    }
    let mut clocks = 6;
    let mut rest = dividend;
    let shifted = divisor << 16;
    for step in 0..16 {
        let carry = rest & 0x8000_0000 != 0;
        rest <<= 1;
        let last = step == 15;
        if carry {
            rest = rest.wrapping_sub(shifted);
            clocks += if last { 6 } else { 4 };
        } else if rest >= shifted {
            rest -= shifted;
            clocks += 6;
        } else {
            clocks += if last { 6 } else { 8 };
        }
    }
    let quotient = (dividend / divisor) as u16;
    let remainder = (dividend % divisor) as u16;
    (Some((quotient, remainder)), clocks)
}

fn divide_signed(dividend: i32, divisor: i16) -> (Quotient, u32) {
    let (a, b) = (dividend.unsigned_abs(), divisor.unsigned_abs() as u32);
    let mut clocks = if dividend < 0 { 14 } else { 12 };
    if a >> 16 >= b {
        return (None, clocks);
    }
    let quotient = a / b;
    // Clear bits of the quotient take longer, except for the last one.
    clocks += 104 + 2 * (!quotient >> 1 & 0x7FFF).count_ones();
    clocks += match (dividend < 0, divisor < 0) {
        (_, true) => 2,
        (false, false) => 0,
        (true, false) => 4,
    };
    let result = dividend.wrapping_div(divisor as i32);
    if result as i16 as i32 != result {
        return (None, clocks);
    }
    let remainder = dividend.wrapping_rem(divisor as i32);
    (Some((result as u16, remainder as u16)), clocks)
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory {
        words: Vec<u16>,
        clocks: u32,
        level: u8,
        acknowledged: Vec<u8>,
    }

    impl Bus68000 for Memory {
        fn read_word(&mut self, addr: u32, _function: u8) -> u16 {
            self.clocks += 4;
            self.words[addr as usize >> 1 & 0x7FFF]
        }

        fn read_byte(&mut self, addr: u32, function: u8) -> u8 {
            let word = self.read_word(addr, function);
            word.to_be_bytes()[addr as usize & 1]
        }

        fn write_word(&mut self, addr: u32, val: u16, _function: u8) {
            self.clocks += 4;
            self.words[addr as usize >> 1 & 0x7FFF] = val;
        }

        fn write_byte(&mut self, addr: u32, val: u8, _function: u8) {
            self.clocks += 4;
            let word = &mut self.words[addr as usize >> 1 & 0x7FFF];
            let mut bytes = word.to_be_bytes();
            bytes[addr as usize & 1] = val;
            *word = u16::from_be_bytes(bytes);
        }

        fn idle(&mut self, clocks: u32) {
            self.clocks += clocks;
        }

        fn interrupt_level(&mut self) -> u8 {
            self.level
        }

        fn acknowledge_interrupt(&mut self, level: u8) -> u8 {
            self.clocks += 4;
            self.acknowledged.push(level);
            24 + level
        }
    }

    /// A processor that has been reset, with a program at $1000. Each vector
    /// points to a NOP at $2000 + 16 * its number.
    fn cpu(program: &[u16]) -> Cpu68000<Memory> {
        let mut words = vec![0x4E71; 0x8000];
        for number in 0..256 {
            words[number * 2] = 0;
            words[number * 2 + 1] = 0x2000 + number as u16 * 16;
        }
        words[..4].copy_from_slice(&[0, 0x8000, 0, 0x1000]);
        words[0x800..][..program.len()].copy_from_slice(program);
        let mut cpu = Cpu68000::new(Memory {
            words,
            clocks: 0,
            level: 0,
            acknowledged: Vec::new(),
        });
        cpu.reset();
        cpu.bus.clocks = 0;
        cpu
    }

    /// Run instructions and return the clock cycles.
    fn run(cpu: &mut Cpu68000<Memory>, count: usize) -> u32 {
        let start = cpu.bus.clocks;
        for _ in 0..count {
            cpu.step();
        }
        cpu.bus.clocks - start
    }

    #[test]
    fn reset_loads_the_vectors() {
        let cpu = cpu(&[0x4E71]);
        assert_eq!(cpu.regs.a[7], 0x8000);
        assert_eq!(cpu.regs.instruction_address(), 0x1000);
        assert_eq!(cpu.regs.sr, 0x2700);
    }

    #[test]
    fn documented_times() {
        for (program, clocks) in [
            (&[0x7001][..], 4),              // MOVEQ #1,D0
            (&[0xD080], 8),                  // ADD.L D0,D0
            (&[0x23C0, 0x0000, 0x4000], 20), // MOVE.L D0,($4000).L
            (&[0x4EB9, 0x0000, 0x3000], 20), // JSR ($3000).L
            (&[0xC0FC, 0x0000], 42),         // MULU #0,D0
            (&[0xE188], 24),                 // LSL.L #8,D0
            (&[0x48E7, 0xFFFE], 8 + 15 * 8), // MOVEM.L D0-A6,-(SP)
            (&[0x4E40], 34),                 // TRAP #0
            (&[0x4AFC], 34),                 // ILLEGAL
        ] {
            assert_eq!(run(&mut cpu(program), 1), clocks, "{program:04X?}");
        }
    }

    #[test]
    fn interrupts_obey_the_mask() {
        // MOVE #$2300,SR; NOP...
        let mut cpu = cpu(&[0x46FC, 0x2300]);
        cpu.bus.level = 3;
        run(&mut cpu, 3);
        assert!(cpu.bus.acknowledged.is_empty());
        cpu.bus.level = 4;
        run(&mut cpu, 1);
        assert_eq!(run(&mut cpu, 1), 44);
        assert_eq!(cpu.bus.acknowledged, [4]);
        assert_eq!(cpu.regs.sr, 0x2400);
        assert_eq!(cpu.regs.instruction_address(), 0x2000 + 28 * 16);
        // Status register and return address
        let sp = cpu.regs.a[7] as usize / 2;
        assert_eq!(cpu.bus.words[sp..][..3], [0x2300, 0, 0x100A]);
    }

    #[test]
    fn level_7_is_taken_once() {
        let mut cpu = cpu(&[0x4E71]);
        cpu.bus.level = 7;
        run(&mut cpu, 5);
        assert_eq!(cpu.bus.acknowledged, [7]);
        cpu.bus.level = 0;
        run(&mut cpu, 1);
        cpu.bus.level = 7;
        run(&mut cpu, 2);
        assert_eq!(cpu.bus.acknowledged, [7, 7]);
    }

    #[test]
    fn stop_waits_for_an_interrupt() {
        // STOP #$2000; MOVEQ #5,D0
        let mut cpu = cpu(&[0x4E72, 0x2000, 0x7005]);
        run(&mut cpu, 10);
        assert!(cpu.regs.stopped);
        cpu.bus.words[0x2000 / 2 + 30 * 8] = 0x4E73; // RTE
        cpu.bus.level = 6;
        run(&mut cpu, 2);
        cpu.bus.level = 0;
        run(&mut cpu, 2);
        assert_eq!(cpu.regs.d[0], 5);
        assert_eq!(cpu.regs.instruction_address(), 0x1006);
    }

    #[test]
    fn trace_follows_each_instruction() {
        // MOVE #$A700,SR; MOVEQ #5,D0
        let mut cpu = cpu(&[0x46FC, 0xA700, 0x7005]);
        run(&mut cpu, 1);
        assert_eq!(cpu.regs.instruction_address(), 0x1004);
        run(&mut cpu, 1);
        assert_eq!(cpu.regs.d[0], 5);
        assert_eq!(cpu.regs.instruction_address(), 0x2000 + 9 * 16);
        assert_eq!(cpu.regs.sr, 0x2700);
    }

    #[test]
    fn a_fault_in_an_address_error_halts() {
        // MOVE.W ($1).W,D0
        let mut first = cpu(&[0x3038, 0x0001]);
        run(&mut first, 1);
        assert_eq!(first.regs.instruction_address(), 0x2000 + 3 * 16);
        assert_eq!(first.regs.a[7], 0x8000 - 14);
        let mut second = cpu(&[0x3038, 0x0001]);
        second.regs.a[7] = 0x7FFF;
        run(&mut second, 1);
        assert!(second.regs.halted);
    }

    #[test]
    fn user_mode_has_its_own_stack() {
        // MOVE A0,USP; MOVE #0,SR; STOP #0
        let mut cpu = cpu(&[0x4E60, 0x46FC, 0x0000, 0x4E72, 0x0000]);
        cpu.regs.a[0] = 0x6000;
        run(&mut cpu, 2);
        assert_eq!(cpu.regs.a[7], 0x6000);
        assert_eq!(cpu.regs.ssp(), 0x8000);
        run(&mut cpu, 1);
        // Privilege violation, on the supervisor's stack
        assert_eq!(cpu.regs.a[7], 0x8000 - 6);
        assert_eq!(cpu.regs.instruction_address(), 0x2000 + 8 * 16);
    }
}

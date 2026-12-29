//! SVP: the processor on the cartridge of Virtua Racing, which draws the scenery
//!
//! It is a Samsung SSP1601, a processor for signals with words of 16 bits, and a
//! controller for memory: 128 KB of RAM that the 68000 sees too, and 2 KB for
//! programs. The 68000 copies the finished picture from the RAM to the VDP.
//!
//! All addresses of the SVP count words.
//!
//! # References
//!
//! - "notaz's SVP doc" by Gražvydas Ignotas (notaz), with the pioneering work of
//!   Tasco Deluxe: <https://notaz.gp2x.de/docs/svpdoc.txt>
//!
//! What the document leaves open comes from the program of the game: it shows an
//! error, or draws wrong, if the chip does not do what the program expects. With all
//! buttons held at the start the game tests the chip.
//!
//! # Not emulated
//!
//! Interrupts, and the flags for overflow and carry. The game does not use them.

use serde::{Deserialize, Serialize};

/// Master clocks for an instruction. The speed of the chip is not known; the game
/// does not mind, as long as it is fast enough.
const CLOCKS: u64 = 4;
/// After a pause, such as a loaded state, no more than this is made up for.
const LONGEST_RUN: u64 = 0x1_0000;

/// Master clocks until the SVP sees a message. The 68000 sends some of them with a
/// long write, which is two for the SVP. It must not take the first as the message.
const MESSAGE_DELAY: u64 = 40;

/// First instruction, in the ROM
const START: u16 = 0x0400;
/// Words of the memory for programs that come from the IRAM
const IRAM_SIZE: usize = 0x400;
const DRAM_BYTES: usize = 0x2_0000;

/// Numbers of the registers
mod register {
    /// Always 0xFFFF
    pub const NONE: usize = 0;
    pub const X: usize = 1;
    pub const Y: usize = 2;
    pub const A: usize = 3;
    pub const STATUS: usize = 4;
    pub const STACK: usize = 5;
    pub const PC: usize = 6;
    pub const P: usize = 7;
    pub const PM0: usize = 8;
    pub const XST: usize = 11;
    pub const PM4: usize = 12;
    pub const PMC: usize = 14;
    pub const AL: usize = 15;
}
use register::*;

mod status {
    /// Bits of a pointer that count, if not 0
    pub const LOOP_SIZE: u16 = 7;
    /// The registers 8 and 11 give access to memory.
    pub const EXTERNAL: u16 = 0x60;
    pub const ZERO: u16 = 0x2000;
    pub const NEGATIVE: u16 = 0x8000;
}

/// Place in the external memory, and how it goes on after an access
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Pointer {
    address: u32,
    mode: u16,
}

impl Pointer {
    /// Only nibbles that are not 0 get written.
    fn is_transparent(self) -> bool {
        self.mode & 0x0400 != 0
    }

    /// The address, which moves on
    fn take(&mut self) -> u32 {
        let address = self.address;
        let step = match self.mode >> 11 & 7 {
            _ if self.mode & 0x4000 != 0 => {
                if address & 1 == 0 {
                    1
                } else {
                    31
                }
            }
            0 => 0,
            7 => 128,
            n => 1 << (n - 1),
        };
        self.address = if self.mode & 0x8000 != 0 {
            address.wrapping_sub(step)
        } else {
            address + step
        } & 0x1F_FFFF;
        address
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Svp {
    /// Master clock up to which it has run
    clock: u64,
    /// The 68000 needs the RAM for itself.
    is_halted: bool,

    x: u16,
    y: u16,
    a: u32,
    status: u16,
    pc: u16,
    stack: [u16; 6],
    stack_top: u8,
    /// Places in the banks of `ram`: four for each
    pointers: [u8; 8],
    /// Two banks of 256 words
    ram: Vec<u16>,

    /// Pointers of the external registers, for reading and for writing
    external: [[Pointer; 5]; 2],
    /// Address and mode for the next external register
    control: Pointer,
    /// The register for `control` has got the address, and waits for the mode.
    has_address: bool,
    /// `control` is complete and waits for the register it is for.
    is_complete: bool,

    /// Word that both processors use to talk
    message: u16,
    /// Bit 0: `message` is from here; bit 1: it is from the 68000
    news: u16,
    /// Time from which on the SVP can see that the 68000 has sent a message
    arrival: Option<u64>,

    #[serde(with = "emu_core::serde_state::blob")]
    dram: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    iram: Vec<u8>,
}

fn word(memory: &[u8], index: usize) -> u16 {
    match memory.get(index * 2..index * 2 + 2) {
        Some(bytes) => u16::from_be_bytes([bytes[0], bytes[1]]),
        None => 0xFFFF,
    }
}

fn set_word(memory: &mut [u8], index: usize, val: u16) {
    memory[index * 2..index * 2 + 2].copy_from_slice(&val.to_be_bytes());
}

impl Svp {
    /// Find out whether the cartridge has one.
    pub fn detect(rom: &[u8]) -> Option<Self> {
        (rom.get(0x1C8..0x1CA) == Some(b"SV".as_slice())).then(Self::new)
    }

    fn new() -> Self {
        Self {
            clock: 0,
            is_halted: false,
            x: 0,
            y: 0,
            a: 0,
            status: 0,
            pc: START,
            stack: [0; 6],
            stack_top: 0,
            pointers: [0; 8],
            ram: vec![0; 0x200],
            external: Default::default(),
            control: Pointer::default(),
            has_address: false,
            is_complete: false,
            message: 0,
            news: 0,
            arrival: None,
            dram: vec![0; DRAM_BYTES],
            iram: vec![0; IRAM_SIZE * 2],
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    // --- The side of the 68000 ---

    /// Read a word from $200000 on.
    pub fn read_main(&self, addr: u32) -> u16 {
        let index = (addr as usize & (DRAM_BYTES - 1)) / 2;
        match addr >> 16 {
            0x30..=0x37 => word(&self.dram, index),
            // "Cell arrange": a picture of 512 dots in width, in the order of columns
            // with 32 or 16 lines. The memory test of the game shows the order.
            0x39 => word(
                &self.dram,
                index & 0x7001 | (index & 0x3E) << 6 | (index & 0xFC0) >> 5,
            ),
            0x3A => word(
                &self.dram,
                index & 0x7801 | (index & 0x1E) << 6 | (index & 0x7E0) >> 4,
            ),
            _ => 0xFFFF,
        }
    }

    pub fn write_main(&mut self, addr: u32, val: u8) {
        if let 0x30..=0x37 = addr >> 16 {
            self.dram[addr as usize & (DRAM_BYTES - 1)] = val;
        }
    }

    /// Read a word at $A15000 to $A150FF.
    pub fn read_register(&mut self, addr: u32) -> u16 {
        match addr & 0xE {
            0 | 2 => self.message,
            4 => self.take_news(1),
            _ => 0xFFFF,
        }
    }

    pub fn write_register(&mut self, addr: u32, val: u16) {
        match addr & 0xE {
            0 | 2 => {
                self.message = val;
                self.arrival = Some(self.clock + MESSAGE_DELAY);
            }
            6 => self.is_halted = val == 0x0A,
            _ => {}
        }
    }

    /// Look whether there are messages, and forget about one of them.
    fn take_news(&mut self, bit: u16) -> u16 {
        if self.arrival.is_some_and(|arrival| arrival <= self.clock) {
            self.arrival = None;
            self.news |= 2;
        }
        let news = self.news;
        self.news &= !bit;
        news
    }

    // --- External memory ---

    fn read_external(&self, address: u32, rom: &[u8]) -> u16 {
        let index = address as usize;
        match address {
            0x00_0000..=0x0F_FFFF => word(rom, index),
            0x18_0000..=0x18_FFFF => word(&self.dram, index & 0xFFFF),
            0x1C_8000..=0x1C_83FF => word(&self.iram, index & (IRAM_SIZE - 1)),
            _ => 0xFFFF,
        }
    }

    fn write_external(&mut self, address: u32, val: u16, is_transparent: bool) {
        let index = address as usize;
        let (memory, index) = match address {
            0x18_0000..=0x18_FFFF => (&mut self.dram, index & 0xFFFF),
            0x1C_8000..=0x1C_83FF => (&mut self.iram, index & (IRAM_SIZE - 1)),
            _ => return,
        };
        let val = if is_transparent {
            let drawn = (0..4)
                .map(|n| 0xF << (4 * n))
                .filter(|nibble| val & nibble != 0)
                .fold(0, |mask, nibble| mask | nibble);
            word(memory, index) & !drawn | val
        } else {
            val
        };
        set_word(memory, index, val);
    }

    // --- Registers ---

    /// The product register follows its two factors.
    fn product(&self) -> u32 {
        (self.x as i16 as i32 * self.y as i16 as i32 * 2) as u32
    }

    /// Whether an external register gives access to memory
    fn is_memory(&self, register: usize) -> bool {
        match register {
            PM0 | XST => self.status & status::EXTERNAL != 0,
            _ => register <= PM4,
        }
    }

    /// Give an external register the address and mode that wait for it.
    fn connect(&mut self, register: usize, is_write: bool) {
        self.external[is_write as usize][register - PM0] = self.control;
        self.is_complete = false;
    }

    fn read(&mut self, register: usize, rom: &[u8]) -> u16 {
        match register {
            X => self.x,
            Y => self.y,
            A => (self.a >> 16) as u16,
            STATUS => self.status,
            STACK => {
                self.stack_top = (self.stack_top + 5) % 6;
                self.stack[self.stack_top as usize]
            }
            PC => self.pc,
            P => (self.product() >> 16) as u16,
            PM0..=PM4 if self.is_memory(register) => {
                let pointer = &mut self.external[0][register - PM0];
                let address = pointer.take();
                self.control = *pointer;
                self.read_external(address, rom)
            }
            PM0 => self.take_news(2),
            XST => self.message,
            PMC => {
                // A read counts as a write of the value that is there: the program
                // writes only an address this way, and keeps the mode.
                self.is_complete = self.has_address;
                self.has_address = !self.has_address;
                let address = self.control.address as u16;
                if self.has_address {
                    address
                } else {
                    address.rotate_left(4)
                }
            }
            AL => self.a as u16,
            _ => 0xFFFF,
        }
    }

    fn write(&mut self, register: usize, val: u16) {
        match register {
            X => self.x = val,
            Y => self.y = val,
            A => self.a = self.a & 0xFFFF | (val as u32) << 16,
            STATUS => self.status = val,
            STACK => {
                self.stack[self.stack_top as usize] = val;
                self.stack_top = (self.stack_top + 1) % 6;
            }
            PC => self.pc = val,
            PM0..=PM4 if self.is_memory(register) => {
                let pointer = &mut self.external[1][register - PM0];
                let is_transparent = pointer.is_transparent();
                let address = pointer.take();
                self.control = *pointer;
                self.write_external(address, val, is_transparent);
            }
            XST => {
                self.message = val;
                self.news |= 1;
            }
            PMC => {
                if self.has_address {
                    self.control.mode = val;
                    self.control.address =
                        self.control.address & 0xFFFF | (val as u32 & 0x1F) << 16;
                } else {
                    self.control.address = self.control.address & 0x1F_0000 | val as u32;
                }
                self.is_complete = self.has_address;
                self.has_address = !self.has_address;
            }
            AL => self.a = self.a & 0xFFFF_0000 | val as u32,
            _ => {}
        }
    }

    /// `ld d, s`
    fn copy(&mut self, target: usize, source: usize, rom: &[u8]) {
        // An access that moves no data chooses an address for the register.
        let (external, is_write) = match (target, source) {
            (NONE, _) => (source, false),
            (_, NONE) => (target, true),
            _ => (NONE, false),
        };
        match external {
            PM0..=PM4 if self.is_complete => self.connect(external, is_write),
            AL => {
                self.has_address = false;
                self.is_complete = false;
            }
            _ if (target, source) == (A, P) => self.a = self.product(),
            _ => {
                let val = self.read(source, rom);
                self.write(target, val);
            }
        }
    }

    // --- Pointers ---

    /// Place in the RAM that a pointer with its modifier stands for
    fn place(&mut self, pointer: usize, modifier: u16) -> usize {
        let bank = (pointer & 4) << 6;
        if pointer & 3 == 3 {
            // These two have one of the first four words instead.
            return bank | modifier as usize;
        }
        let place = self.pointers[pointer];
        let mask = match self.status & status::LOOP_SIZE {
            0 => 0xFF,
            bits => (1u8 << bits) - 1,
        };
        let next = match modifier {
            0 => place,
            1 => place.wrapping_add(1),
            2 => place & !mask | place.wrapping_sub(1) & mask,
            _ => place & !mask | place.wrapping_add(1) & mask,
        };
        self.pointers[pointer] = next;
        bank | place as usize
    }

    /// The same, from the bits of an instruction
    fn place_of(&mut self, op: u16) -> usize {
        self.place(pointer_of(op), op >> 2 & 3)
    }

    /// Read the program memory at the address in the RAM, which counts up.
    fn read_indirect(&mut self, op: u16, rom: &[u8]) -> u16 {
        let place = self.place_of(op);
        let address = self.ram[place];
        self.ram[place] = address.wrapping_add(1);
        self.read_program(address, rom)
    }

    // --- Instructions ---

    fn read_program(&self, address: u16, rom: &[u8]) -> u16 {
        let index = address as usize;
        if index < IRAM_SIZE {
            word(&self.iram, index)
        } else {
            word(rom, index)
        }
    }

    fn fetch(&mut self, rom: &[u8]) -> u16 {
        let val = self.read_program(self.pc, rom);
        self.pc = self.pc.wrapping_add(1);
        val
    }

    fn set_flags(&mut self, result: u32) {
        self.status &= !(status::ZERO | status::NEGATIVE);
        if result == 0 {
            self.status |= status::ZERO;
        }
        if result >> 31 != 0 {
            self.status |= status::NEGATIVE;
        }
    }

    fn holds(&self, op: u16) -> bool {
        let flag = match op >> 4 & 15 {
            0 => return true,
            5 => status::ZERO,
            7 => status::NEGATIVE,
            _ => return false,
        };
        (self.status & flag != 0) == (op & 0x100 != 0)
    }

    fn calculate(&mut self, op: u16, val: u32) {
        let result = match op >> 13 {
            1 | 3 => self.a.wrapping_sub(val),
            4 => self.a.wrapping_add(val),
            5 => self.a & val,
            6 => self.a | val,
            _ => self.a ^ val,
        };
        self.set_flags(result);
        if op >> 13 != 3 {
            self.a = result;
        }
    }

    /// Load both factors after the accumulator got the last product.
    fn multiply(&mut self, op: u16, sum: u32) {
        self.a = sum;
        self.set_flags(sum);
        let place = self.place(op as usize & 3, op >> 2 & 3);
        self.x = self.ram[place];
        let place = self.place(op as usize >> 4 & 3 | 4, op >> 6 & 3);
        self.y = self.ram[place];
    }

    fn step(&mut self, rom: &[u8]) {
        let op = self.fetch(rom);
        let (high, low) = (op as usize >> 4 & 15, op as usize & 15);
        match op >> 9 {
            0x00 => self.copy(high, low, rom),
            0x01 => {
                let place = self.place_of(op);
                self.write(high, self.ram[place]);
            }
            0x02 => {
                let val = self.read(high, rom);
                let place = self.place_of(op);
                self.ram[place] = val;
            }
            // Not in the document. The program uses it to read what 0x07 wrote, in
            // front of its jump tables.
            0x03 => self.write(A, self.ram[op as usize & 0x1FF]),
            0x04 => {
                let val = self.fetch(rom);
                self.write(high, val);
            }
            0x05 => {
                let val = self.read_indirect(op, rom);
                self.write(high, val);
            }
            0x06 => {
                let val = self.fetch(rom);
                let place = self.place_of(op);
                self.ram[place] = val;
            }
            0x07 => self.ram[op as usize & 0x1FF] = (self.a >> 16) as u16,
            0x09 => self.write(high, self.pointers[pointer_of(op)] as u16),
            0x0A => {
                let val = self.read(high, rom);
                self.pointers[pointer_of(op)] = val as u8;
            }
            0x0C..=0x0F => self.pointers[op as usize >> 8 & 7] = op as u8,
            0x24 | 0x26 => {
                let address = self.fetch(rom);
                if self.holds(op) {
                    if op >> 9 == 0x24 {
                        self.write(STACK, self.pc);
                    }
                    self.pc = address;
                }
            }
            0x25 => {
                let val = self.read_program((self.a >> 16) as u16, rom);
                self.write(high, val);
            }
            0x48 => {
                if self.holds(op) {
                    self.a = match op & 7 {
                        2 => (self.a as i32 >> 1) as u32,
                        3 => self.a << 1,
                        6 => self.a.wrapping_neg(),
                        7 => (self.a as i32).unsigned_abs(),
                        _ => self.a,
                    };
                    self.set_flags(self.a);
                }
            }
            0x1B => self.multiply(op, self.a.wrapping_sub(self.product())),
            0x4B => self.multiply(op, self.a.wrapping_add(self.product())),
            0x5B => self.multiply(op, 0),
            _ if matches!(op >> 13, 1 | 3..) => {
                let val = match op >> 9 & 15 {
                    0x0 => match low {
                        A => return self.calculate(op, self.a),
                        P => return self.calculate(op, self.product()),
                        _ => self.read(low, rom),
                    },
                    0x1 => {
                        let place = self.place_of(op);
                        self.ram[place]
                    }
                    0x3 => self.ram[op as usize & 0x1FF],
                    0x4 => self.fetch(rom),
                    0x5 => self.read_indirect(op, rom),
                    0x9 => self.pointers[pointer_of(op)] as u16,
                    0xC => op & 0xFF,
                    _ => return,
                };
                self.calculate(op, (val as u32) << 16);
            }
            _ => {}
        }
    }

    /// Catch up with the master clock.
    pub fn run(&mut self, now: u64, rom: &[u8]) {
        if self.is_halted || now.saturating_sub(self.clock) > LONGEST_RUN {
            self.clock = now;
        }
        while self.clock < now {
            self.step(rom);
            self.clock += CLOCKS;
        }
    }
}

/// Number of the pointer in an instruction: the bank is in bit 8.
fn pointer_of(op: u16) -> usize {
    (op >> 6 & 4 | op & 3) as usize
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::cartridge::Cartridge;

    /// ROM with a program for the SVP, which ends in an endless loop
    fn rom(program: &[u16]) -> Vec<u8> {
        let end = START + program.len() as u16;
        let mut rom = vec![0; START as usize * 2];
        rom[0x1C8..0x1CA].copy_from_slice(b"SV");
        for val in program.iter().chain(&[0x4C00, end]) {
            rom.extend_from_slice(&val.to_be_bytes());
        }
        rom.resize(0x2_0000, 0);
        rom
    }

    fn run(program: &[u16]) -> Svp {
        let mut svp = Svp::new();
        svp.run(1000, &rom(program));
        svp
    }

    #[test]
    fn the_chip_is_recognized() {
        assert!(Cartridge::new(&rom(&[])).has_svp());
        assert!(!Cartridge::new(&[0; 0x400]).has_svp());
    }

    #[test]
    fn a_long_write_is_one_message() {
        // Wait for a message, load it to X, and answer with it.
        let rom = rom(&[0x0038, 0xB802, 0x4D50, 0x0400, 0x001B, 0x00B1]);
        // Whenever the message comes, in relation to the loop
        for start in 1000..1040 {
            let mut svp = Svp::new();
            svp.run(start, &rom);
            svp.write_register(0xA1_5000, 0);
            svp.run(start + 28, &rom);
            svp.write_register(0xA1_5002, 0x4F48);
            svp.run(start + 1000, &rom);
            assert_eq!(svp.x, 0x4F48);
            assert_eq!(svp.read_register(0xA1_5004), 1);
            assert_eq!(svp.read_register(0xA1_5000), 0x4F48);
            assert_eq!(svp.read_register(0xA1_5004), 0);
        }
        let mut svp = Svp::new();
        svp.write_register(0xA1_5000, 0x5356);
        svp.run(1000, &rom);
        assert_eq!(svp.x, 0x5356, "a word");
    }

    #[test]
    fn products_are_added() {
        // X = 0x4000, Y = -2; A = 0; A += P; A -= 1 << 16
        let svp = run(&[
            0x0810, 0x4000, 0x0820, 0xFFFE, 0xA000, 0x8007, 0x3801, 0x1812,
        ]);
        assert_eq!(svp.a, 0xFFFE_0000);
        assert_eq!(svp.status, status::NEGATIVE);
        assert_eq!(svp.pointers[0], 0x12);
        // Shift to the right, load a word of the RAM, compare with itself
        let svp = run(&[0x0830, 0x8000, 0x9002, 0x0E34, 0xB800, 0x0634, 0x6634]);
        assert_eq!(svp.a, 0xC000_0000);
        assert_eq!(svp.status, status::ZERO);
    }

    #[test]
    fn pointers_stay_in_a_loop() {
        // Status: loops of 8 words. r0 = 0x17, r4 = 0x20, r1 = 0x17
        let start = [0x0840, 0x0003, 0x1817, 0x1C20, 0x1917];
        // Write 1 at (r0+), 2 at (r4-), and 3 at (r1+!)
        let writes = [0x0C0C, 1, 0x0D08, 2, 0x0C05, 3];
        let svp = run(&[&start[..], &writes].concat());
        assert_eq!(svp.pointers[0], 0x10);
        assert_eq!(svp.pointers[4], 0x27);
        assert_eq!(svp.pointers[1], 0x18);
        assert_eq!((svp.ram[0x17], svp.ram[0x120]), (3, 2));
    }

    #[test]
    fn calls_and_jump_tables() {
        // Call 0x406, which loads the program's word at 0x40A to PC.
        let program = [
            0x4800, 0x0406, 0x1901, 0x4C00, 0x040C, 0, // 0x400
            0x0C00, 0x040A, 0x0A10, 0x0065, // 0x406
            0xABCD, 0,
        ];
        let svp = run(&program);
        assert_eq!(svp.x, 0xABCD);
        assert_eq!(svp.ram[0], 0x040B, "the address counts up");
        assert_eq!(svp.pointers[1], 1, "back from the call");
    }

    #[test]
    fn external_memory() {
        // Address 0x180011: +1 from even places, else to the next line of 32 words
        let connect = [0x08E0, 0x0011, 0x08E0, 0x4018, 0x00C0];
        let writes = [0x08C0, 0x1111, 0x08C0, 0x2222, 0x08C0, 0x3333];
        // The same address again, without a new mode
        let again = [0x08E0, 0x0011, 0x000E, 0x000C, 0x001C, 0x002C];
        let svp = run(&[&connect[..], &writes, &again].concat());
        assert_eq!(svp.read_main(0x30_0022), 0x1111);
        assert_eq!(svp.read_main(0x30_0060), 0x2222);
        assert_eq!(svp.read_main(0x30_0062), 0x3333);
        assert_eq!((svp.x, svp.y), (0x1111, 0x2222));

        // Nibbles that are 0 leave what is there.
        let mode = [0x08E0, 0x0000, 0x08E0, 0x0418, 0x00C0];
        let svp = run(&[&mode[..], &[0x08C0, 0x1234, 0x08C0, 0x5060]].concat());
        assert_eq!(svp.read_main(0x30_0000), 0x5264);
    }

    #[test]
    fn a_picture_in_the_order_of_columns() {
        let mut svp = Svp::new();
        for index in 0..0x8000 {
            set_word(&mut svp.dram, index, index as u16);
        }
        // Each line has 128 words, and a column is 2 words wide.
        for (start, height) in [(0x39_0000, 32), (0x3A_0000, 16)] {
            assert_eq!(svp.read_main(start + 2), 1);
            assert_eq!(svp.read_main(start + 4), 128);
            assert_eq!(svp.read_main(start + 4 * height), 2);
            assert_eq!(svp.read_main(start + 4 * height * 64), 128 * height as u16);
        }
    }

    #[test]
    fn a_state_keeps_the_chip() {
        let mut cartridge = Cartridge::new(&rom(&[0x0810, 0x1234]));
        let start = cartridge.state();
        cartridge.write_word(0x30_0000, 0xCAFE);
        cartridge.run(100);
        let state = cartridge.state();
        cartridge.set_state(start);
        assert_eq!(cartridge.read_word(0x30_0000), 0);
        cartridge.set_state(state);
        assert_eq!(cartridge.read_word(0x30_0000), 0xCAFE);
        assert_eq!(cartridge.svp_mut().unwrap().x, 0x1234);
        // The VDP gets the word before the one that it asks for.
        assert_eq!(cartridge.read_dma(0x30_0002), 0xCAFE);
    }
}

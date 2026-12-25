//! Loader for programs in the binary format of Atari DOS (`.xex`, `.com`,
//! `.exe`, `.obx`)
//!
//! A program has segments with the address of the first and the last byte. The
//! loader does what DOS does: after a segment that sets INITAD it calls that
//! address, and at the end it goes to RUNAD. It takes no memory of the computer
//! but four bytes at the bottom of the stack.

use emu_core::cpu_6502::Cpu6502;
use serde::{Deserialize, Serialize};

use crate::bus::Bus;

/// Zero page and variables of the OS
const BOOT: u16 = 0x0009;
const DOSVEC: u16 = 0x000A;
const DOSINI: u16 = 0x000C;
const COLDST: u16 = 0x0244;
const RUNAD: u16 = 0x02E0;
const INITAD: u16 = 0x02E2;

/// Where the routines of the program return to: `JMP *`, and an `RTS`
pub const RETURN: u16 = 0x0100;
const RETURN_CODE: [u8; 4] = [0x4C, 0x00, 0x01, 0x60];

/// Whether a file is a program: its first segment ends after it starts.
pub fn is_program(file: &[u8]) -> bool {
    let &[0xFF, 0xFF, a, b, c, d, ..] = file else {
        return false;
    };
    let (first, last) = (u16::from_le_bytes([a, b]), u16::from_le_bytes([c, d]));
    (first != 0xFFFF) && last >= first
}

/// A program on its way into the memory
#[derive(Debug, Clone, Default)]
pub struct Loader {
    file: Vec<u8>,
    position: Position,
}

/// How far a [`Loader`] has got
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Position {
    offset: usize,
    /// Address of the first segment, in case that there is no other to start
    first: Option<u16>,
    has_init: bool,
    active: bool,
}

impl Loader {
    pub fn new(file: Vec<u8>) -> Self {
        Self {
            file,
            ..Self::default()
        }
    }

    pub fn has_file(&self) -> bool {
        !self.file.is_empty()
    }

    /// Start from the beginning the next time that the OS wants a disk.
    pub fn rewind(&mut self) {
        self.position = Position::default();
    }

    pub fn position(&self) -> &Position {
        &self.position
    }

    pub fn set_position(&mut self, position: Position) {
        self.position = position;
    }

    /// The program has not begun yet.
    pub fn is_waiting(&self) -> bool {
        self.has_file() && !self.position.active && self.position.offset == 0
    }

    /// An initialization routine of the program runs.
    pub fn is_active(&self) -> bool {
        self.position.active
    }

    /// Take the place of the disk that the OS starts from.
    pub fn start(&mut self, cpu: &mut Cpu6502<Bus>) {
        self.position.active = true;
        for (i, byte) in RETURN_CODE.into_iter().enumerate() {
            poke(cpu, RETURN + i as u16, byte);
        }
        poke(cpu, BOOT, 1);
        poke_word(cpu, DOSVEC, RETURN);
        poke_word(cpu, DOSINI, RETURN + 3);
        poke(cpu, COLDST, 0);
        poke_word(cpu, RUNAD, 0);
        self.go_on(cpu);
    }

    /// Load until the program has to do something.
    pub fn go_on(&mut self, cpu: &mut Cpu6502<Bus>) {
        poke_word(cpu, INITAD, 0);
        while let Some((start, end)) = self.next_header() {
            self.position.first.get_or_insert(start);
            for addr in start..=end {
                let Some(&byte) = self.file.get(self.position.offset) else {
                    break;
                };
                self.position.offset += 1;
                poke(cpu, addr, byte);
            }
            let init = peek_word(cpu, INITAD);
            if init != 0 {
                self.position.has_init = true;
                call(cpu, init);
                return;
            }
        }
        self.position.active = false;
        self.position.offset = self.file.len();
        let start = match peek_word(cpu, RUNAD) {
            0 if self.position.has_init => RETURN,
            0 => self.position.first.unwrap_or(RETURN),
            start => start,
        };
        call(cpu, start);
    }

    fn next_word(&mut self) -> Option<u16> {
        let bytes = self
            .file
            .get(self.position.offset..self.position.offset + 2)?;
        self.position.offset += 2;
        Some(u16::from_le_bytes([bytes[0], bytes[1]]))
    }

    fn next_header(&mut self) -> Option<(u16, u16)> {
        let mut start = self.next_word()?;
        while start == 0xFFFF {
            start = self.next_word()?;
        }
        let end = self.next_word()?;
        // What follows is not a program
        (end >= start).then_some((start, end))
    }
}

/// Go to a routine that returns to [`RETURN`].
fn call(cpu: &mut Cpu6502<Bus>, addr: u16) {
    const IRQ_DISABLE: u8 = 0x04;
    let [low, high] = (RETURN - 1).to_le_bytes();
    poke(cpu, 0x01FF, high);
    poke(cpu, 0x01FE, low);
    cpu.sp = 0xFD;
    cpu.status &= !IRQ_DISABLE;
    cpu.pc = addr;
}

/// Write as the CPU does, but without time passing.
pub fn poke(cpu: &mut Cpu6502<Bus>, addr: u16, val: u8) {
    use emu_core::atari8::machine::Board;
    let hardware = cpu.memory.hardware_mut();
    hardware.board.write(&mut hardware.chips, addr, val);
}

fn poke_word(cpu: &mut Cpu6502<Bus>, addr: u16, val: u16) {
    let [low, high] = val.to_le_bytes();
    poke(cpu, addr, low);
    poke(cpu, addr + 1, high);
}

pub fn peek(cpu: &Cpu6502<Bus>, addr: u16) -> u8 {
    cpu.memory.hardware().peek(addr)
}

pub fn peek_word(cpu: &Cpu6502<Bus>, addr: u16) -> u16 {
    u16::from_le_bytes([peek(cpu, addr), peek(cpu, addr.wrapping_add(1))])
}

/// Return from the routine that the CPU is at the start of.
pub fn return_from_call(cpu: &mut Cpu6502<Bus>) {
    let at = |offset: u8| 0x0100 | cpu.sp.wrapping_add(offset) as u16;
    let (low, high) = (peek(cpu, at(1)), peek(cpu, at(2)));
    cpu.sp = cpu.sp.wrapping_add(2);
    cpu.pc = u16::from_le_bytes([low, high]).wrapping_add(1);
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn programs_are_recognized() {
        assert!(is_program(&[0xFF, 0xFF, 0, 0x20, 0, 0x20, 1]));
        assert!(!is_program(&[0xFF, 0xFF, 0, 0x20, 0xFF, 0x1F, 1]));
        assert!(!is_program(&[0xFF; 64]));
        assert!(!is_program(&[0xFF, 0xFF]));
    }

    #[test]
    fn headers_of_segments() {
        let file = [
            0xFF, 0xFF, 0, 0x20, 1, 0x20, 0xAA, 0xBB, 0xFF, 0xFF, 5, 6, 5, 6,
        ];
        let mut loader = Loader::new(file.to_vec());
        assert!(loader.is_waiting());
        assert_eq!(loader.next_header(), Some((0x2000, 0x2001)));
        loader.position.offset += 2;
        assert_eq!(loader.next_header(), Some((0x0605, 0x0605)));
        assert_eq!(loader.next_header(), None);
        loader.rewind();
        assert!(loader.is_waiting() && !loader.is_active());
    }
}

//! MOS 8726 RAM expansion controller (REC)
//!
//! The controller of Commodore's RAM Expansion Units 1700, 1750 and 1764 for
//! the C64 and C128, together with their memory. It takes over the bus and
//! moves a byte per clock cycle between the computer and its own memory.
//!
//! - [`Mos8726::read`] and [`Mos8726::write`] access the registers (address
//!   lines A0-A4);
//! - call [`Mos8726::ff00_written`] when the CPU writes to $FF00, which can
//!   start a transfer;
//! - while [`Mos8726::is_active`], call [`Mos8726::cycle`] in every clock
//!   cycle, in place of an access by the CPU. It returns whether the cycle was
//!   used.
//!
//! # Details
//!
//! - The addresses and the length count in the registers themselves. The
//!   values written are kept as well and reloaded after an "autoload"
//!   transfer. Writing one byte of a 16-bit register reloads the other one.
//! - The controller stops for the video chip when BA is low, but it notices
//!   that a cycle late after a write.
//! - Memory above 512 KB is a modification: a latch beside the controller
//!   holds the upper bits, so addresses wrap within 512 KB.
//!
//! # References
//!
//! - "The Commodore RAM Expansion Unit Controllers" by Richard Hable
//! - 1764 RAM Expansion Module User's Guide
//! - Test programs and descriptions by Wolfgang Moser

use crate::serde_state::blob;
use serde::{Deserialize, Serialize};

const INTERRUPT: u8 = 0x80;
const END_OF_BLOCK: u8 = 0x40;
const FAULT: u8 = 0x20;
const LARGE_CHIPS: u8 = 0x10;

const EXECUTE: u8 = 0x80;
const AUTOLOAD: u8 = 0x20;
const START_NOW: u8 = 0x10;

/// The controller counts within this range
const BLOCK: u32 = 0x8_0000;

/// The computer's side of a transfer
pub trait DmaHost {
    fn dma_read(&mut self, addr: u16) -> u8;
    fn dma_write(&mut self, addr: u16, val: u8);
}

/// Direction of a transfer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Operation {
    Stash,
    Fetch,
    Swap,
    Verify,
}

/// Registers that count during a transfer
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Counters {
    host: u16,
    address: u16,
    bank: u8,
    length: u16,
}

/// What a transfer has to do before the next byte
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Wait {
    #[default]
    Nothing,
    /// The bus must be free after a read
    AfterRead,
    /// It may be taken for one cycle after a write
    AfterWrite,
    /// The transfer has ended while the bus was taken
    Finish,
    /// The transfer has ended
    Idle,
}

/// Controller and memory
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Mos8726 {
    #[serde(with = "blob")]
    ram: Vec<u8>,
    status: u8,
    command: u8,
    counters: Counters,
    written: Counters,
    interrupt_mask: u8,
    address_control: u8,
    /// A transfer waits for a write to $FF00
    armed: bool,
    active: bool,
    wait: Wait,
    /// The bus was taken in the cycle after a write
    late: bool,
    /// Byte for the second half of a swap
    swapping: Option<u8>,
    /// All bytes are transferred
    ended: bool,
    /// Last byte on the memory's data lines
    latch: u8,
}

impl Mos8726 {
    /// Sizes in KB that exist: the first three are Commodore's.
    pub const SIZES: [usize; 8] = [128, 256, 512, 1024, 2048, 4096, 8192, 16384];

    /// Controller with memory of the size given in KB, which must be one of
    /// [`Mos8726::SIZES`]
    pub fn new(size: usize) -> Self {
        assert!(Self::SIZES.contains(&size), "unsupported size");
        let mut unit = Self {
            // Contents after switching on: FF 00 00 FF, inverted in every
            // other 128 KB
            ram: (0..size * 1024)
                .map(|at| {
                    if (at + 1) >> 1 & 1 == at >> 17 & 1 {
                        0xFF
                    } else {
                        0x00
                    }
                })
                .collect(),
            status: 0,
            command: 0,
            counters: Counters::default(),
            written: Counters::default(),
            interrupt_mask: 0,
            address_control: 0,
            armed: false,
            active: false,
            wait: Wait::Nothing,
            late: false,
            swapping: None,
            ended: false,
            latch: 0xFF,
        };
        unit.reset();
        unit
    }

    /// Size of the memory in KB
    pub fn size(&self) -> usize {
        self.ram.len() / 1024
    }

    /// The reset pin; the memory keeps its contents.
    pub fn reset(&mut self) {
        self.status = if self.ram.len() > 0x2_0000 {
            LARGE_CHIPS
        } else {
            0
        };
        self.command = START_NOW;
        self.written = Counters {
            length: 0xFFFF,
            ..Counters::default()
        };
        self.counters = self.written;
        self.interrupt_mask = 0;
        self.address_control = 0;
        self.armed = false;
        self.active = false;
    }

    pub fn irq_line(&self) -> bool {
        self.status & INTERRUPT != 0
    }

    /// Whether a transfer is going on
    #[inline]
    pub fn is_active(&self) -> bool {
        self.active
    }

    // --- Registers ---

    /// Read without side effects.
    pub fn peek(&self, addr: u8) -> u8 {
        let c = &self.counters;
        match addr & 0x1F {
            0x0 => self.status,
            0x1 => self.command,
            0x2 => c.host as u8,
            0x3 => (c.host >> 8) as u8,
            0x4 => c.address as u8,
            0x5 => (c.address >> 8) as u8,
            // The latch for more memory cannot be read
            0x6 => c.bank | 0xF8,
            0x7 => c.length as u8,
            0x8 => (c.length >> 8) as u8,
            0x9 => self.interrupt_mask | 0x1F,
            0xA => self.address_control | 0x3F,
            _ => 0xFF,
        }
    }

    pub fn read(&mut self, addr: u8) -> u8 {
        let val = self.peek(addr);
        if addr & 0x1F == 0 {
            self.status &= !(INTERRUPT | END_OF_BLOCK | FAULT);
        }
        val
    }

    pub fn write(&mut self, addr: u8, val: u8) {
        if self.active {
            return;
        }
        let low = |old: u16| old & 0xFF00 | val as u16;
        let high = |old: u16| old & 0x00FF | (val as u16) << 8;
        let (w, c) = (&mut self.written, &mut self.counters);
        match addr & 0x1F {
            0x1 => {
                self.command = val;
                self.armed = val & EXECUTE != 0;
                if self.armed && val & START_NOW != 0 {
                    self.start();
                }
            }
            0x2 => {
                w.host = low(w.host);
                c.host = w.host;
            }
            0x3 => {
                w.host = high(w.host);
                c.host = w.host;
            }
            0x4 => {
                w.address = low(w.address);
                c.address = w.address;
            }
            0x5 => {
                w.address = high(w.address);
                c.address = w.address;
            }
            0x6 => {
                w.bank = if self.ram.len() > BLOCK as usize {
                    val
                } else {
                    val & 0x07
                };
                c.bank = w.bank;
            }
            0x7 => {
                w.length = low(w.length);
                c.length = w.length;
            }
            0x8 => {
                w.length = high(w.length);
                c.length = w.length;
            }
            0x9 => {
                self.interrupt_mask = val & 0xE0;
                self.update_interrupt();
            }
            0xA => self.address_control = val & 0xC0,
            _ => {}
        }
    }

    /// The CPU has written to $FF00.
    #[inline]
    pub fn ff00_written(&mut self) {
        if self.armed && !self.active {
            self.start();
        }
    }

    fn update_interrupt(&mut self) {
        let flags = self.status & self.interrupt_mask & (END_OF_BLOCK | FAULT);
        if self.interrupt_mask & INTERRUPT != 0 && flags != 0 {
            self.status |= INTERRUPT;
        }
    }

    // --- Transfers ---

    fn start(&mut self) {
        self.armed = false;
        self.active = true;
        self.ended = false;
        self.late = false;
        self.swapping = None;
        self.wait = Wait::AfterRead;
    }

    fn operation(&self) -> Operation {
        match self.command & 3 {
            0 => Operation::Stash,
            1 => Operation::Fetch,
            2 => Operation::Swap,
            _ => Operation::Verify,
        }
    }

    /// Location in the memory, if there is a chip
    fn location(&self) -> Option<usize> {
        let addr = (self.counters.bank as usize) << 16 | self.counters.address as usize;
        // Two banks of chips are missing in a unit with 256 KB, but units with
        // 128 KB ignore the upper lines
        let addr = match self.ram.len() {
            0x4_0000 => addr,
            size => addr & (size - 1),
        };
        (addr < self.ram.len()).then_some(addr)
    }

    fn load(&mut self) -> u8 {
        if let Some(at) = self.location() {
            self.latch = self.ram[at];
        }
        self.latch
    }

    fn store(&mut self, val: u8) {
        self.latch = val;
        if let Some(at) = self.location() {
            self.ram[at] = val;
        }
    }

    /// Count the addresses and the length. Returns whether bytes are left.
    fn advance(&mut self) -> bool {
        let c = &mut self.counters;
        if self.address_control & 0x80 == 0 {
            c.host = c.host.wrapping_add(1);
        }
        if self.address_control & 0x40 == 0 {
            let old = (c.bank as u32) << 16 | c.address as u32;
            let range = BLOCK.min(self.ram.len() as u32);
            // Units with 256 KB have the counter of the larger one
            let range = if range == 0x4_0000 { BLOCK } else { range };
            let new = old & !(range - 1) | (old + 1) & (range - 1);
            c.address = new as u16;
            c.bank = (new >> 16) as u8;
        }
        if c.length == 1 {
            false
        } else {
            c.length = c.length.wrapping_sub(1);
            true
        }
    }

    fn end(&mut self, status: u8) {
        self.ended = true;
        self.status |= status;
        self.command = self.command & !EXECUTE | START_NOW;
        if self.command & AUTOLOAD != 0 {
            self.counters = self.written;
        }
        self.update_interrupt();
    }

    /// One clock cycle, with the bus taken by the video chip or not. Returns
    /// `false` if the transfer has ended and the cycle belongs to the CPU.
    pub fn cycle(&mut self, ba_low: bool, host: &mut impl DmaHost) -> bool {
        match self.wait {
            Wait::Nothing => {}
            Wait::AfterRead => {
                if ba_low {
                    return true;
                }
            }
            Wait::AfterWrite => {
                if !ba_low {
                    self.late = false;
                } else if self.late {
                    self.late = false;
                    self.wait = if self.ended {
                        Wait::Finish
                    } else {
                        Wait::AfterRead
                    };
                    return true;
                } else {
                    self.late = true;
                }
            }
            Wait::Finish => {
                if !ba_low {
                    self.wait = Wait::Idle;
                }
                return true;
            }
            Wait::Idle => {}
        }
        if self.ended {
            self.active = false;
            return false;
        }

        if let Some(val) = self.swapping.take() {
            host.dma_write(self.counters.host, val);
            self.wait = Wait::AfterWrite;
            if !self.advance() {
                self.end(END_OF_BLOCK);
            }
            return true;
        }
        let addr = self.counters.host;
        match self.operation() {
            Operation::Stash => {
                let val = host.dma_read(addr);
                self.store(val);
                self.wait = Wait::Nothing;
                if self.advance() {
                    self.wait = Wait::AfterRead;
                } else {
                    self.end(END_OF_BLOCK);
                }
            }
            Operation::Fetch => {
                let val = self.load();
                host.dma_write(addr, val);
                self.wait = Wait::AfterWrite;
                let more = self.advance();
                // The next byte is fetched early
                self.load();
                if !more {
                    self.end(END_OF_BLOCK);
                }
            }
            Operation::Swap => {
                let val = host.dma_read(addr);
                self.swapping = Some(self.load());
                self.store(val);
                self.wait = Wait::AfterRead;
            }
            Operation::Verify => self.verify(host),
        }
        true
    }

    fn verify(&mut self, host: &mut impl DmaHost) {
        let expected = self.load();
        let same = host.dma_read(self.counters.host) == expected;
        let more = self.advance();
        self.wait = Wait::Nothing;
        match (same, more) {
            (true, true) => self.wait = Wait::AfterRead,
            (_, false) => {
                let fault = if same { 0 } else { FAULT };
                self.end(END_OF_BLOCK | fault);
            }
            (false, true) => {
                // The next byte is compared already, which takes a cycle and
                // reports the end if it is the last one, and the same
                let mut status = FAULT;
                if self.counters.length == 1 && self.load() == host.dma_read(self.counters.host) {
                    status |= END_OF_BLOCK;
                }
                self.end(status);
                self.wait = Wait::Finish;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Ram(Vec<u8>);

    impl DmaHost for Ram {
        fn dma_read(&mut self, addr: u16) -> u8 {
            self.0[addr as usize]
        }
        fn dma_write(&mut self, addr: u16, val: u8) {
            self.0[addr as usize] = val;
        }
    }

    fn setup(size: usize) -> (Mos8726, Ram) {
        let ram = (0..0x1_0000).map(|i| i as u8).collect();
        (Mos8726::new(size), Ram(ram))
    }

    /// Run a transfer and return the number of cycles.
    fn transfer(
        unit: &mut Mos8726,
        ram: &mut Ram,
        host: u16,
        address: u32,
        length: u16,
        command: u8,
    ) -> usize {
        let [a, b, c, _] = address.to_le_bytes();
        let values = [
            host as u8,
            (host >> 8) as u8,
            a,
            b,
            c,
            length as u8,
            (length >> 8) as u8,
        ];
        for (i, val) in values.into_iter().enumerate() {
            unit.write(2 + i as u8, val);
        }
        unit.write(1, command);
        let mut cycles = 0;
        while unit.is_active() {
            if unit.cycle(false, ram) {
                cycles += 1;
            }
        }
        cycles
    }

    #[test]
    fn stash_and_fetch() {
        let (mut unit, mut ram) = setup(512);
        assert_eq!(
            transfer(&mut unit, &mut ram, 0x1000, 0x2_FFF0, 0x20, 0x90),
            0x20
        );
        assert_eq!(unit.peek(0), 0x50);
        assert_eq!((unit.peek(2), unit.peek(3)), (0x20, 0x10));
        assert_eq!((unit.peek(4), unit.peek(5), unit.peek(6)), (0x10, 0, 0xFB));
        assert_eq!((unit.peek(7), unit.peek(8)), (1, 0));
        assert_eq!(
            transfer(&mut unit, &mut ram, 0x2005, 0x2_FFF0, 0x20, 0xB1),
            0x20
        );
        assert_eq!(ram.0[0x2005..0x2025], (0..0x20).collect::<Vec<u8>>()[..]);
        // Autoload
        assert_eq!((unit.peek(2), unit.peek(3), unit.peek(7)), (5, 0x20, 0x20));
        unit.read(0);
        assert_eq!(unit.peek(0), 0x10);
    }

    #[test]
    fn swap_takes_two_cycles() {
        let (mut unit, mut ram) = setup(128);
        assert_eq!(transfer(&mut unit, &mut ram, 0x1000, 0, 4, 0x92), 8);
        assert_eq!(ram.0[0x1000..0x1005], [0xFF, 0, 0, 0xFF, 4]);
        transfer(&mut unit, &mut ram, 0x2000, 0, 4, 0x91);
        assert_eq!(ram.0[0x2000..0x2004], [0, 1, 2, 3]);
    }

    #[test]
    fn verify_and_interrupt() {
        let (mut unit, mut ram) = setup(256);
        transfer(&mut unit, &mut ram, 0x1000, 0, 0x10, 0x90);
        unit.read(0);
        ram.0[0x1004] ^= 1;
        unit.write(9, 0xA0);
        assert_eq!(transfer(&mut unit, &mut ram, 0x1000, 0, 0x10, 0x93), 6);
        assert!(unit.irq_line());
        assert_eq!(unit.peek(2), 5);
        assert_eq!(unit.read(0), 0xB0);
        assert!(!unit.irq_line());
    }

    #[test]
    fn delayed_start() {
        let (mut unit, _) = setup(512);
        unit.ff00_written();
        assert!(!unit.is_active());
        unit.write(1, 0x81);
        assert!(!unit.is_active());
        unit.ff00_written();
        assert!(unit.is_active());
    }
}

//! Memory Base 128: 128 KB with batteries, between the console and its pads
//!
//! Some later CD games save there, since the backup memory is small. All of them share it.
//! NEC sold it, and Koei a copy with the name Save-kun.
//!
//! It takes one bit from the line SEL each time that CLR rises, the lowest bit of a number
//! first. The byte $A8 wakes it up, and until the end of the transfer the pads are not
//! heard:
//!
//! | Bits | |
//! | --- | --- |
//! | 2 | Come back in bit 2 of the port, which is how a program finds the memory |
//! | 1 | 1 to read, 0 to write |
//! | 10 | Address, in steps of 128 bytes |
//! | 20 | Length in bits |
//! | Length | Data. What is read comes in bit 0 of the port |
//! | 3, or 5 after writing | Nothing |

use serde::{Deserialize, Serialize};

pub const SIZE: usize = 0x2_0000;
/// Addresses are bits.
const ADDRESS_MASK: u32 = SIZE as u32 * 8 - 1;

/// What wakes it up
const WAKE_UP: u8 = 0xA8;

/// Bits in the port
const DATA: u8 = 1;
const IDENTITY: u8 = 4;

/// Bits of the request: kind, address and length
const REQUEST_BITS: u32 = 31;

/// The first entry of the directory in an empty memory: a sum of what follows in the
/// directory, the number of used sectors, and a name
const FORMATTED: [u8; 15] = [
    0x30, 0x06, 0, 0, 0xD2, 0xD3, 0xD8, 0xCD, 0xDE, 0xB0, 0xBD, b'1', b'2', b'8', 0,
];

/// What the next bit is
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
enum Phase {
    /// For the pads, but perhaps part of [`WAKE_UP`]
    #[default]
    Asleep,
    Identity,
    Request,
    Read,
    Write,
    End,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct MemoryBase {
    /// Empty until the memory is connected for the first time. A state does not have it,
    /// since other games save there too.
    #[serde(skip)]
    data: Vec<u8>,
    #[serde(skip)]
    is_connected: bool,
    #[serde(skip)]
    modified: bool,
    phase: Phase,
    /// The last eight bits while asleep
    last_bits: u8,
    /// Bits left of the phase
    left: u32,
    /// The request, as far as it has come
    request: u32,
    /// Next bit in the memory
    address: u32,
    /// What the port gives
    output: u8,
}

impl MemoryBase {
    /// The contents of a new memory, ready for saves
    pub fn formatted() -> Vec<u8> {
        let mut data = vec![0; SIZE];
        data[..FORMATTED.len()].copy_from_slice(&FORMATTED);
        data
    }

    /// Connect it or not. It keeps its contents.
    pub fn connect(&mut self, is_connected: bool) {
        if is_connected && self.data.is_empty() {
            self.data = Self::formatted();
        }
        self.is_connected = is_connected;
        self.reset();
    }

    pub fn is_connected(&self) -> bool {
        self.is_connected
    }

    /// Turn the console off and on.
    pub fn reset(&mut self) {
        self.restore(Self::default());
    }

    /// Continue from a state, with the contents of now.
    pub fn restore(&mut self, state: Self) {
        *self = Self {
            data: std::mem::take(&mut self.data),
            is_connected: self.is_connected,
            modified: self.modified,
            ..state
        };
    }

    /// CLR has risen while SEL had this level.
    pub fn clock(&mut self, bit: bool) {
        if !self.is_connected {
            return;
        }
        self.output = 0;
        self.left = self.left.saturating_sub(1);
        match self.phase {
            Phase::Asleep => {
                self.last_bits = self.last_bits >> 1 | (bit as u8) << 7;
                if self.last_bits == WAKE_UP {
                    self.last_bits = 0;
                    self.start(Phase::Identity, 2);
                }
            }
            Phase::Identity => {
                self.output = if bit { IDENTITY } else { 0 };
                if self.left == 0 {
                    self.start(Phase::Request, REQUEST_BITS);
                }
            }
            Phase::Request => {
                self.request = self.request >> 1 | (bit as u32) << (REQUEST_BITS - 1);
                if self.left == 0 {
                    self.start_transfer();
                }
            }
            Phase::Read => {
                let byte = self.data[self.address as usize / 8];
                self.output = byte >> (self.address & 7) & DATA;
                self.next_address();
                if self.left == 0 {
                    self.start(Phase::End, 3);
                }
            }
            Phase::Write => {
                let byte = &mut self.data[self.address as usize / 8];
                let mask = 1 << (self.address & 7);
                let new = if bit { *byte | mask } else { *byte & !mask };
                self.modified |= new != *byte;
                *byte = new;
                self.next_address();
                if self.left == 0 {
                    self.start(Phase::End, 5);
                }
            }
            Phase::End => {
                if self.left == 0 {
                    self.start(Phase::Asleep, 0);
                }
            }
        }
    }

    fn start(&mut self, phase: Phase, bits: u32) {
        self.phase = phase;
        self.left = bits;
    }

    fn start_transfer(&mut self) {
        let is_read = self.request & 1 != 0;
        self.address = (self.request >> 1 & 0x3FF) * 128 * 8;
        let length = self.request >> 11;
        match (is_read, length) {
            (true, 0) => self.start(Phase::End, 3),
            (false, 0) => self.start(Phase::End, 5),
            (true, _) => self.start(Phase::Read, length),
            (false, _) => self.start(Phase::Write, length),
        }
    }

    fn next_address(&mut self) {
        self.address = (self.address + 1) & ADDRESS_MASK;
    }

    /// The lower four bits of the port, or `None` if they come from the pads
    pub fn read(&self) -> Option<u8> {
        (self.is_connected && self.phase != Phase::Asleep).then_some(self.output)
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Put in another memory with these contents, and connect it. `None` if the size is
    /// not that of a memory.
    #[must_use]
    pub fn load(&mut self, data: &[u8]) -> Option<()> {
        if data.len() != SIZE {
            return None;
        }
        self.data = data.to_vec();
        self.modified = false;
        self.connect(true);
        Some(())
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn send(memory: &mut MemoryBase, val: u32, bits: u32) {
        for n in 0..bits {
            memory.clock(val >> n & 1 != 0);
        }
    }

    /// What programs do to find it
    fn wake_up(memory: &mut MemoryBase) -> [Option<u8>; 2] {
        send(memory, 0xA8, 8);
        [0, 1].map(|bit| {
            send(memory, bit, 1);
            memory.read()
        })
    }

    fn request(memory: &mut MemoryBase, is_read: bool, address: u32, bits: u32) {
        assert_eq!(wake_up(memory), [Some(0), Some(IDENTITY)]);
        send(memory, is_read as u32, 1);
        send(memory, address, 10);
        send(memory, bits, 20);
    }

    fn write(memory: &mut MemoryBase, address: u32, data: &[u8]) {
        request(memory, false, address, data.len() as u32 * 8);
        for &byte in data {
            send(memory, byte as u32, 8);
        }
        send(memory, 0, 4);
        assert_eq!(memory.read(), Some(0));
        send(memory, 0, 1);
        assert_eq!(memory.read(), None);
    }

    fn read_bits(memory: &mut MemoryBase, bits: u32) -> u8 {
        (0..bits).fold(0, |byte, n| {
            send(memory, 0, 1);
            byte | memory.read().unwrap() << n
        })
    }

    fn read(memory: &mut MemoryBase, address: u32, count: u32) -> Vec<u8> {
        request(memory, true, address, count * 8);
        let data = (0..count).map(|_| read_bits(memory, 8)).collect();
        send(memory, 0, 3);
        assert_eq!(memory.read(), None);
        data
    }

    fn connected() -> MemoryBase {
        let mut memory = MemoryBase::default();
        memory.connect(true);
        memory
    }

    #[test]
    fn reads_what_was_written() {
        let mut memory = connected();
        assert_eq!(read(&mut memory, 0, 15), FORMATTED);
        assert!(!memory.is_modified());
        let data: Vec<u8> = (0..512).map(|n| (n * 7 + n / 256) as u8).collect();
        write(&mut memory, 5 * 4, &data);
        assert!(memory.is_modified());
        assert_eq!(memory.data()[5 * 512..6 * 512], data);
        assert_eq!(read(&mut memory, 5 * 4, 512), data);
        // The end is followed by the start.
        write(&mut memory, 1023, &data[..130]);
        assert_eq!(memory.data()[..2], data[128..130]);
        assert_eq!(read(&mut memory, 1023, 130), data[..130]);
    }

    #[test]
    fn the_length_is_in_bits() {
        let mut memory = connected();
        request(&mut memory, false, 8, 3);
        send(&mut memory, 0b101, 3);
        send(&mut memory, 0b11111, 5);
        assert_eq!(memory.data()[1024], 0b101);
        request(&mut memory, true, 8, 1);
        assert_eq!(read_bits(&mut memory, 1), 1);
        send(&mut memory, 0, 3);
        for is_read in [true, false] {
            request(&mut memory, is_read, 0, 0);
            send(&mut memory, 0, if is_read { 3 } else { 5 });
            assert_eq!(memory.read(), None);
        }
    }

    #[test]
    fn reading_pads_does_not_wake_it_up() {
        let mut memory = connected();
        // CLR rises while SEL is high.
        send(&mut memory, 0xFF, 8);
        assert_eq!(memory.read(), None);
        // Bits before the ones that wake it up do not matter.
        send(&mut memory, 0b010, 3);
        assert_eq!(wake_up(&mut memory), [Some(0), Some(IDENTITY)]);
        memory.reset();
        assert_eq!(memory.read(), None);
        memory.connect(false);
        assert_eq!(wake_up(&mut memory), [None, None]);
    }

    #[test]
    fn other_contents() {
        let mut memory = MemoryBase::default();
        assert!(memory.load(&[0; 100]).is_none());
        assert!(!memory.is_connected());
        let formatted = MemoryBase::formatted();
        // The first two bytes are the sum of the rest of the directory.
        let sum: u16 = formatted[2..0x400].iter().map(|&byte| byte as u16).sum();
        assert_eq!(formatted[..2], sum.to_le_bytes());
        memory.load(&vec![0x55; SIZE]).unwrap();
        assert!(memory.is_connected() && !memory.is_modified());
        assert_eq!(read(&mut memory, 300, 2), [0x55; 2]);
    }
}

//! The Arcade Card: 2 MB of RAM behind four ports that count through it on their own,
//! and a register that shifts
//!
//! | Address | |
//! | --- | --- |
//! | `$1A00`-`$1A3F` | Registers of the ports, 16 bytes each |
//! | `$1AE0`-`$1AE5` | The register with 32 bits, and by how much to shift and rotate it |
//! | `$1AFE`-`$1AFF` | What the card is recognised by |
//!
//! The data of the ports is also in the pages `$40`-`$43`, one for each.

use serde::{Deserialize, Serialize};

pub const RAM_SIZE: usize = 0x20_0000;

/// Bits of the control register of a port
mod control {
    pub const INCREMENT: u8 = 0x01;
    /// The offset is added to the base for every access.
    pub const USE_OFFSET: u8 = 0x02;
    pub const SIGNED_INCREMENT: u8 = 0x04;
    pub const SIGNED_OFFSET: u8 = 0x08;
    /// The increment goes to the base, not to the offset.
    pub const INCREMENT_BASE: u8 = 0x10;
    /// Which write adds the offset to the base
    pub const TRIGGER: u8 = 0x60;
    pub const TRIGGER_LOW: u8 = 0x20;
    pub const TRIGGER_HIGH: u8 = 0x40;
    pub const TRIGGER_REGISTER: u8 = 0x60;
}

const VERSION: u8 = 0x10;
const ID: u8 = 0x51;

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Port {
    /// 24 bits
    base: u32,
    offset: u16,
    increment: u16,
    control: u8,
}

impl Port {
    fn has(&self, bit: u8) -> bool {
        self.control & bit != 0
    }

    fn add_to_base(&mut self, val: u32) {
        self.base = self.base.wrapping_add(val) & 0xFF_FFFF;
    }

    fn signed_offset(&self) -> u32 {
        // The sign does not depend on the offset: programs use the bit when it is
        // negative.
        match self.has(control::SIGNED_OFFSET) {
            true => u32::from(self.offset) | 0xFF_0000,
            false => self.offset.into(),
        }
    }

    fn address(&self) -> usize {
        let offset = match self.has(control::USE_OFFSET) {
            true => self.signed_offset(),
            false => 0,
        };
        self.base.wrapping_add(offset) as usize & (RAM_SIZE - 1)
    }

    /// After an access to the data
    fn count(&mut self) {
        if !self.has(control::INCREMENT) {
            return;
        }
        if self.has(control::INCREMENT_BASE) {
            let increment = self.increment;
            self.add_to_base(match self.has(control::SIGNED_INCREMENT) {
                true => i32::from(increment as i16) as u32,
                false => increment.into(),
            });
        } else {
            self.offset = self.offset.wrapping_add(self.increment);
        }
    }

    /// A write that may add the offset to the base
    fn trigger(&mut self, trigger: u8) {
        if self.control & control::TRIGGER == trigger {
            self.add_to_base(self.signed_offset());
        }
    }

    fn read(&self, register: u8) -> u8 {
        let base = self.base.to_le_bytes();
        match register {
            2..=4 => base[usize::from(register - 2)],
            5..=6 => self.offset.to_le_bytes()[usize::from(register - 5)],
            7..=8 => self.increment.to_le_bytes()[usize::from(register - 7)],
            9 => self.control,
            _ => 0xFF,
        }
    }

    fn write(&mut self, register: u8, val: u8) {
        let replace = |word: u16, n: u8| {
            let mut bytes = word.to_le_bytes();
            bytes[usize::from(n)] = val;
            u16::from_le_bytes(bytes)
        };
        match register {
            2..=4 => {
                let mut base = self.base.to_le_bytes();
                base[usize::from(register - 2)] = val;
                self.base = u32::from_le_bytes(base);
            }
            5 | 6 => {
                self.offset = replace(self.offset, register - 5);
                self.trigger(match register {
                    5 => control::TRIGGER_LOW,
                    _ => control::TRIGGER_HIGH,
                });
            }
            7 | 8 => self.increment = replace(self.increment, register - 7),
            9 => self.control = val & 0x7F,
            10 => self.trigger(control::TRIGGER_REGISTER),
            _ => {}
        }
    }
}

/// The card
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ArcadeCard {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    ports: [Port; 4],
    shifter: u32,
    shift: u8,
    rotate: u8,
}

impl Default for ArcadeCard {
    fn default() -> Self {
        Self {
            ram: vec![0; RAM_SIZE],
            ports: Default::default(),
            shifter: 0,
            shift: 0,
            rotate: 0,
        }
    }
}

/// The low four bits as a signed number
fn signed_nibble(val: u8) -> i32 {
    i32::from((val << 4) as i8 >> 4)
}

impl ArcadeCard {
    /// Whether the memory has its size, for a state from a file
    pub fn is_valid(&self) -> bool {
        self.ram.len() == RAM_SIZE
    }

    pub fn peek_data(&self, port: usize) -> u8 {
        self.ram[self.ports[port & 3].address()]
    }

    pub fn read_data(&mut self, port: usize) -> u8 {
        let val = self.peek_data(port);
        self.ports[port & 3].count();
        val
    }

    pub fn write_data(&mut self, port: usize, val: u8) {
        let port = &mut self.ports[port & 3];
        self.ram[port.address()] = val;
        port.count();
    }

    /// The port and its register at an address, or `None` for the other registers
    fn port_at(address: u8) -> Option<(usize, u8)> {
        (address & 0xE0 != 0xE0).then_some((usize::from(address >> 4 & 3), address & 0x8F))
    }

    pub fn peek(&self, address: u8) -> u8 {
        match Self::port_at(address) {
            Some((port, 0 | 1)) => self.peek_data(port),
            Some((port, register)) => self.ports[port].read(register),
            None => match address & 0x1F {
                n @ 0..=3 => self.shifter.to_le_bytes()[usize::from(n)],
                4 => self.shift,
                5 => self.rotate,
                0x1C | 0x1D => 0,
                0x1E => VERSION,
                0x1F => ID,
                _ => 0xFF,
            },
        }
    }

    pub fn read(&mut self, address: u8) -> u8 {
        match Self::port_at(address) {
            Some((port, 0 | 1)) => self.read_data(port),
            _ => self.peek(address),
        }
    }

    pub fn write(&mut self, address: u8, val: u8) {
        match Self::port_at(address) {
            Some((port, 0 | 1)) => self.write_data(port, val),
            Some((port, register)) => self.ports[port].write(register, val),
            None => match address & 0x1F {
                n @ 0..=3 => {
                    let mut bytes = self.shifter.to_le_bytes();
                    bytes[usize::from(n)] = val;
                    self.shifter = u32::from_le_bytes(bytes);
                }
                4 => {
                    self.shift = val;
                    self.shifter = match signed_nibble(val) {
                        n @ 0.. => self.shifter << n,
                        n => self.shifter >> -n,
                    };
                }
                5 => {
                    self.rotate = val;
                    self.shifter = self.shifter.rotate_left(signed_nibble(val) as u32 & 31);
                }
                _ => {}
            },
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Write the registers of port 1: base, offset, increment, control
    fn set_up(card: &mut ArcadeCard, base: u32, offset: u16, increment: u16, control: u8) {
        card.write(0x19, 0);
        let values = [&base.to_le_bytes()[..3], &offset.to_le_bytes()].concat();
        for (n, val) in values
            .into_iter()
            .chain(increment.to_le_bytes())
            .enumerate()
        {
            card.write(0x12 + n as u8, val);
        }
        card.write(0x19, control);
    }

    #[test]
    fn ports_count() {
        let mut card = ArcadeCard::default();
        set_up(&mut card, 0x1F_FFFE, 0, 1, 0x11);
        for val in 1..=4 {
            card.write(0x10, val);
        }
        // The memory repeats, and the base has 24 bits.
        assert_eq!(
            [card.peek(0x12), card.peek(0x13), card.peek(0x14)],
            [2, 0, 0x20]
        );
        set_up(&mut card, 0x1F_FFFE, 0, 1, 0x03);
        let read: Vec<u8> = (0..4).map(|_| card.read_data(1)).collect();
        assert_eq!(read, [1, 2, 3, 4]);
        assert_eq!([card.peek(0x15), card.peek(0x12)], [4, 0xFE]);
        // Another port sees the same memory.
        assert_eq!(card.read(0x00), 3);
        assert_eq!(card.read(0x01), 3);
    }

    #[test]
    fn signed_values() {
        let mut card = ArcadeCard::default();
        card.ram[0x0F_FFFF] = 7;
        card.ram[0x10_FFFF] = 8;
        set_up(&mut card, 0x10_0000, 0xFFFF, 0xFFFF, 0x0A);
        assert_eq!(card.read_data(1), 7);
        card.write(0x19, 0x02);
        assert_eq!(card.read_data(1), 8);
        card.write(0x19, 0x15);
        card.read_data(1);
        assert_eq!([card.peek(0x12), card.peek(0x14)], [0xFF, 0x0F]);
    }

    #[test]
    fn triggers() {
        for (control, register) in [(0x20, 0x15), (0x40, 0x16), (0x60, 0x1A)] {
            let mut card = ArcadeCard::default();
            set_up(&mut card, 0, 0x0101, 0, control);
            for n in [0x15, 0x16, 0x1A] {
                card.write(n, 1);
                let sum = u8::from(n >= register);
                assert_eq!([card.peek(0x12), card.peek(0x13)], [sum; 2]);
            }
        }
    }

    #[test]
    fn shifter_and_signature() {
        let mut card = ArcadeCard::default();
        for (n, val) in [0x78, 0x56, 0x34, 0x12].into_iter().enumerate() {
            card.write(0xE0 + n as u8, val);
        }
        for (register, val, wanted) in [
            (0xE5, 4, 0x2345_6781),
            (0xE5, 0xC, 0x1234_5678),
            (0xE4, 4, 0x2345_6780),
            (0xE4, 0xF, 0x11A2_B3C0),
        ] {
            card.write(register, val);
            assert_eq!(card.shifter, wanted);
        }
        assert_eq!([card.peek(0xFE), card.peek(0xFF)], [0x10, 0x51]);
    }
}

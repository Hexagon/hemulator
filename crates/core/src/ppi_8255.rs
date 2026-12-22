//! Intel 8255 (NEC µPD9255) programmable peripheral interface
//!
//! Three 8-bit ports (A, B and C, the latter split in two halves) whose
//! direction is set through a control register. Only mode 0 (plain input and
//! output) is implemented, as that is the only mode used by the systems here.
//!
//! The chip does not know what is connected to it: the owner passes the levels
//! on the input pins when a port is read, and reads the output pins with
//! [`Ppi8255::output`].

use serde::{Deserialize, Serialize};

/// One of the three ports
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    A = 0,
    B = 1,
    C = 2,
}

/// 8255 state
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ppi8255 {
    latches: [u8; 3],
    /// Pins configured as inputs, per port
    input_masks: [u8; 3],
}

impl Default for Ppi8255 {
    fn default() -> Self {
        Self {
            latches: [0; 3],
            input_masks: [0xFF; 3],
        }
    }
}

impl Ppi8255 {
    /// A chip in its reset state: all ports are inputs
    pub fn new() -> Self {
        Self::default()
    }

    /// Write register 0-3 (ports A, B, C and control)
    pub fn write(&mut self, register: u8, value: u8) {
        match register & 3 {
            3 if value & 0x80 != 0 => {
                // Mode set: the output latches are cleared
                // TODO: Implement the strobed modes 1 and 2 (see TODO.md)
                let mask = |bit: u8, pins: u8| if value & bit != 0 { pins } else { 0 };
                self.latches = [0; 3];
                self.input_masks = [
                    mask(0x10, 0xFF),
                    mask(0x02, 0xFF),
                    mask(0x08, 0xF0) | mask(0x01, 0x0F),
                ];
            }
            3 => {
                // Set or reset a single bit of port C
                let bit = 1 << ((value >> 1) & 7);
                if value & 1 != 0 {
                    self.latches[2] |= bit;
                } else {
                    self.latches[2] &= !bit;
                }
            }
            port => self.latches[port as usize] = value,
        }
    }

    /// Read a port, given the levels on its input pins. Output pins read back
    /// the latch.
    pub fn read(&self, port: Port, pins: u8) -> u8 {
        let inputs = self.input_masks[port as usize];
        (pins & inputs) | (self.latches[port as usize] & !inputs)
    }

    /// Levels on the pins of a port; pins configured as inputs float high
    pub fn output(&self, port: Port) -> u8 {
        self.read(port, 0xFF)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn directions_follow_the_control_word() {
        let mut ppi = Ppi8255::new();
        ppi.write(2, 0x07);
        assert_eq!(ppi.output(Port::C), 0xFF, "input after reset");
        ppi.write(3, 0x92); // A and B in, C out
        assert_eq!(ppi.output(Port::C), 0x00);
        ppi.write(2, 0x07);
        assert_eq!(ppi.output(Port::C), 0x07);
        assert_eq!(ppi.read(Port::A, 0x5A), 0x5A);
        assert_eq!(ppi.read(Port::C, 0x00), 0x07);
    }

    #[test]
    fn port_c_halves_are_independent() {
        let mut ppi = Ppi8255::new();
        ppi.write(3, 0x81); // lower half of C in, the rest out
        ppi.write(2, 0xA5);
        assert_eq!(ppi.read(Port::C, 0x3C), 0xAC);
    }

    #[test]
    fn port_c_bit_set_and_reset() {
        let mut ppi = Ppi8255::new();
        ppi.write(3, 0x80);
        ppi.write(3, 0x09); // set bit 4
        assert_eq!(ppi.output(Port::C), 0x10);
        ppi.write(3, 0x08); // reset bit 4
        assert_eq!(ppi.output(Port::C), 0x00);
    }
}

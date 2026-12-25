//! Intel 8255 (NEC µPD9255) programmable peripheral interface
//!
//! Three 8-bit ports (A, B and C, the latter split in two halves) whose
//! direction and mode are set through a control register:
//!
//! - Mode 0: plain input and output
//! - Mode 1 (ports A and B): input or output with a handshake on pins of
//!   port C
//! - Mode 2 (port A): both directions at once, with two handshakes
//!
//! The chip does not know what is connected to it: the owner passes the levels
//! on the input pins when the CPU reads a port, and reads the output pins with
//! [`Ppi8255::output`]. In modes 1 and 2 the device gives a byte with
//! [`Ppi8255::strobe`] and takes one with [`Ppi8255::acknowledge`], and
//! [`Ppi8255::interrupt`] is the request to the CPU.
//!
//! Reference: Intel *8255A/8255A-5 Programmable Peripheral Interface* data sheet

use serde::{Deserialize, Serialize};

/// One of the three ports
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Port {
    A = 0,
    B = 1,
    C = 2,
}

/// Pins of port C that a port uses in modes 1 and 2
struct Handshake {
    /// The device gives a byte (input, active low). The latch behind this pin
    /// enables the interrupt for input.
    strobe: u8,
    /// Input buffer full
    input_full: u8,
    /// Output buffer full (active low)
    output_full: u8,
    /// The device takes a byte (input, active low). The latch behind this pin
    /// enables the interrupt for output.
    acknowledge: u8,
    interrupt: u8,
}

const HANDSHAKES: [Handshake; 2] = [
    Handshake {
        strobe: 0x10,
        input_full: 0x20,
        output_full: 0x80,
        acknowledge: 0x40,
        interrupt: 0x08,
    },
    Handshake {
        strobe: 0x04,
        input_full: 0x02,
        output_full: 0x02,
        acknowledge: 0x04,
        interrupt: 0x01,
    },
];

/// 8255 state
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct Ppi8255 {
    latches: [u8; 3],
    /// Pins configured as inputs, per port
    input_masks: [u8; 3],
    /// Modes of ports A (0-2) and B (0-1)
    #[serde(default)]
    modes: [u8; 2],
    /// Bytes that devices have given to ports A and B in modes 1 and 2
    #[serde(default)]
    inputs: [u8; 2],
    /// The CPU has not yet read the input
    #[serde(default)]
    input_full: [bool; 2],
    /// The device has not yet taken the output
    #[serde(default)]
    output_full: [bool; 2],
}

impl Default for Ppi8255 {
    fn default() -> Self {
        Self {
            latches: [0; 3],
            input_masks: [0xFF; 3],
            modes: [0; 2],
            inputs: [0; 2],
            input_full: [false; 2],
            output_full: [false; 2],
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
                // Mode set: the output latches and handshakes are cleared
                let mask = |bit: u8, pins: u8| if value & bit != 0 { pins } else { 0 };
                *self = Self {
                    input_masks: [
                        mask(0x10, 0xFF),
                        mask(0x02, 0xFF),
                        mask(0x08, 0xF0) | mask(0x01, 0x0F),
                    ],
                    modes: [(value >> 5 & 3).min(2), value >> 2 & 1],
                    ..Self::default()
                };
            }
            3 => {
                // Set or reset one bit of port C
                let bit = 1 << ((value >> 1) & 7);
                if value & 1 != 0 {
                    self.latches[2] |= bit;
                } else {
                    self.latches[2] &= !bit;
                }
            }
            2 => {
                // Only a bit command reaches the latches of the handshakes
                let handshake = self.handshake_pins();
                self.latches[2] = (self.latches[2] & handshake) | (value & !handshake);
            }
            port => {
                let port = port as usize;
                self.latches[port] = value;
                self.output_full[port] = self.has_output(port);
            }
        }
    }

    /// The CPU reads a port, given the levels on its input pins. Output pins
    /// read back the latch, and pins of port C with a handshake its state.
    pub fn read(&mut self, port: Port, pins: u8) -> u8 {
        let index = port as usize;
        if port != Port::C && self.has_strobed_input(index) {
            self.input_full[index] = false;
            return self.inputs[index];
        }
        self.level(port, pins)
    }

    /// What [`Self::read`] returns, without its effect on a handshake
    pub fn level(&self, port: Port, pins: u8) -> u8 {
        let index = port as usize;
        if port != Port::C {
            if self.has_strobed_input(index) {
                return self.inputs[index];
            }
            let inputs = self.input_masks[index];
            return (pins & inputs) | (self.latches[index] & !inputs);
        }
        let inputs = self.input_masks[2];
        let plain = (pins & inputs) | (self.latches[2] & !inputs);
        let handshake = self.handshake_pins();
        // The pins from the device read as the interrupt enables behind them
        let enables = self.latches[2] & self.device_pins();
        (plain & !handshake) | enables | self.handshake_outputs()
    }

    /// Levels on the pins of a port; pins configured as inputs float high. Port A
    /// in mode 2 only drives its pins while the device acknowledges.
    pub fn output(&self, port: Port) -> u8 {
        match port {
            Port::C => {
                let plain = self.latches[2] | self.input_masks[2];
                let handshake = self.handshake_pins();
                (plain & !handshake) | self.device_pins() | self.handshake_outputs()
            }
            Port::A if self.modes[0] == 2 => 0xFF,
            _ => self.latches[port as usize] | self.input_masks[port as usize],
        }
    }

    /// The device puts a byte in port A or B, in mode 1 or 2
    pub fn strobe(&mut self, port: Port, value: u8) {
        let port = port as usize;
        if port < 2 && self.has_strobed_input(port) {
            self.inputs[port] = value;
            self.input_full[port] = true;
        }
    }

    /// The device takes the byte in port A or B, in mode 1 or 2. `None` if the
    /// port has no output.
    pub fn acknowledge(&mut self, port: Port) -> Option<u8> {
        let port = port as usize;
        (port < 2 && self.has_output(port)).then(|| {
            self.output_full[port] = false;
            self.latches[port]
        })
    }

    /// Interrupt request of port A or B: the CPU should read or write it
    pub fn interrupt(&self, port: Port) -> bool {
        let port = port as usize;
        if port > 1 {
            return false;
        }
        let pins = &HANDSHAKES[port];
        let enabled = |pin: u8| self.latches[2] & pin != 0;
        self.has_strobed_input(port) && self.input_full[port] && enabled(pins.strobe)
            || self.has_output(port) && !self.output_full[port] && enabled(pins.acknowledge)
    }

    /// The port gets bytes with a handshake
    fn has_strobed_input(&self, port: usize) -> bool {
        self.modes[port] == 2 || self.modes[port] == 1 && self.input_masks[port] != 0
    }

    /// The port gives bytes with a handshake
    fn has_output(&self, port: usize) -> bool {
        self.modes[port] == 2 || self.modes[port] == 1 && self.input_masks[port] == 0
    }

    /// Pins of port C that the devices drive in the handshakes
    fn device_pins(&self) -> u8 {
        let mut mask = 0;
        for (port, pins) in HANDSHAKES.iter().enumerate() {
            if self.has_strobed_input(port) {
                mask |= pins.strobe;
            }
            if self.has_output(port) {
                mask |= pins.acknowledge;
            }
        }
        mask
    }

    /// All pins of port C that belong to handshakes
    fn handshake_pins(&self) -> u8 {
        let mut mask = self.device_pins();
        for (port, pins) in HANDSHAKES.iter().enumerate() {
            if self.has_strobed_input(port) {
                mask |= pins.input_full | pins.interrupt;
            }
            if self.has_output(port) {
                mask |= pins.output_full | pins.interrupt;
            }
        }
        mask
    }

    /// Levels on the pins of port C that the chip drives in the handshakes
    fn handshake_outputs(&self) -> u8 {
        let mut levels = 0;
        for (port, pins) in HANDSHAKES.iter().enumerate() {
            if self.has_strobed_input(port) && self.input_full[port] {
                levels |= pins.input_full;
            }
            if self.has_output(port) && !self.output_full[port] {
                levels |= pins.output_full;
            }
            if self.interrupt([Port::A, Port::B][port]) {
                levels |= pins.interrupt;
            }
        }
        levels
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

    #[test]
    fn strobed_input_and_output() {
        let mut ppi = Ppi8255::new();
        // Mode 1: A in, B out, PC6 and PC7 out
        ppi.write(3, 0xB4);
        assert_eq!(ppi.read(Port::C, 0), 0x02, "both buffers are empty");
        ppi.strobe(Port::A, 0x5A);
        assert_eq!(ppi.read(Port::C, 0), 0x22);
        assert!(!ppi.interrupt(Port::A), "not enabled");
        ppi.write(3, 0x09); // Bit 4: enable it
        ppi.write(3, 0x05); // Bit 2: the same for port B
        assert!(ppi.interrupt(Port::A) && ppi.interrupt(Port::B));
        assert_eq!(ppi.read(Port::C, 0), 0x3F);
        // A write to port C leaves the handshakes alone
        ppi.write(2, 0x80);
        assert_eq!(ppi.read(Port::C, 0), 0xBF);
        assert_eq!(ppi.read(Port::A, 0xFF), 0x5A);
        assert!(!ppi.interrupt(Port::A));
        ppi.write(1, 0xC3);
        assert_eq!(ppi.output(Port::B), 0xC3);
        assert!(!ppi.interrupt(Port::B));
        assert_eq!(ppi.read(Port::C, 0), 0x94);
        assert_eq!(ppi.acknowledge(Port::B), Some(0xC3));
        assert!(ppi.interrupt(Port::B));
        assert_eq!(ppi.acknowledge(Port::A), None, "an input");
    }

    #[test]
    fn port_a_in_both_directions() {
        let mut ppi = Ppi8255::new();
        ppi.write(3, 0xC2); // A in mode 2, B in, PC0-PC2 out
        ppi.write(2, 0x05);
        assert_eq!(ppi.read(Port::C, 0), 0x85);
        ppi.write(0, 0x12);
        ppi.strobe(Port::A, 0x34);
        assert_eq!(ppi.read(Port::C, 0), 0x25);
        assert_eq!(ppi.level(Port::A, 0), 0x34);
        assert_eq!(ppi.read(Port::A, 0), 0x34);
        assert_eq!(ppi.acknowledge(Port::A), Some(0x12));
        ppi.write(3, 0x0D); // Bit 6: interrupt when the output is empty
        assert!(ppi.interrupt(Port::A));
        assert_eq!(ppi.read(Port::C, 0), 0xCD);
        assert_eq!(ppi.read(Port::B, 0x77), 0x77, "mode 0");
    }
}

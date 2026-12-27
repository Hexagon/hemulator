//! Standard parallel port (SPP) of the IBM PC family
//!
//! The port of the IBM Printer Adapter, with three registers: data, status and
//! control. The program does the handshake with the printer itself: it puts a
//! byte on the data lines, waits until the device is not busy, and pulses
//! STROBE. The device answers with a pulse on ACK, which can raise an
//! interrupt.
//!
//! # Features
//! - Data latch, which reads back what was written
//! - Status: BUSY, ACK, paper end, select and error, with the inverted levels
//!   of the connector
//! - Control: STROBE, AUTO FEED, INIT, SELECT IN and the interrupt enable
//! - Interrupt at the end of the ACK pulse. The line stays up until the status
//!   is read, the next byte is sent or the interrupt is turned off, as in the
//!   PS/2, so a slow program cannot miss it
//!
//! Devices on the other end of the cable implement [`ParallelDevice`]. They see
//! the lines and not whole bytes, so a device without a handshake, such as a
//! sound converter, fits too.
//!
//! # Not implemented
//! - Bidirectional data lines (PS/2), EPP and ECP
//!
//! # References
//! - IBM PC Technical Reference, "IBM Printer Adapter"
//! - IEEE 1284-1994, compatibility mode

use serde::{Deserialize, Serialize};

/// Status register bits (base + 1)
pub const STATUS_NOT_ERROR: u8 = 0x08;
pub const STATUS_SELECT: u8 = 0x10;
pub const STATUS_PAPER_END: u8 = 0x20;
pub const STATUS_NOT_ACK: u8 = 0x40;
pub const STATUS_NOT_BUSY: u8 = 0x80;
/// The three lowest bits are not connected
const STATUS_UNUSED: u8 = 0x07;

/// Control register bits (base + 2)
pub const CONTROL_STROBE: u8 = 0x01;
pub const CONTROL_AUTO_FEED: u8 = 0x02;
pub const CONTROL_NOT_INIT: u8 = 0x04;
pub const CONTROL_SELECT_IN: u8 = 0x08;
pub const CONTROL_IRQ_ENABLE: u8 = 0x10;
/// The three highest bits are not connected
const CONTROL_UNUSED: u8 = 0xE0;

/// What the host puts on the cable. All fields are true when the function is
/// active, whatever the level on the wire is.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct HostLines {
    pub data: u8,
    pub strobe: bool,
    pub auto_feed: bool,
    pub init: bool,
    pub select_in: bool,
}

/// What the device puts on the cable, true when the function is active
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub struct DeviceLines {
    pub ack: bool,
    pub busy: bool,
    pub paper_end: bool,
    pub select: bool,
    pub error: bool,
}

/// A device connected to a parallel port
pub trait ParallelDevice {
    /// The host wrote to the data or the control register
    fn host_lines(&mut self, lines: HostLines);
    fn lines(&self) -> DeviceLines;
    /// Whether a pulse on ACK has ended since the last call
    fn take_acknowledge(&mut self) -> bool;
    /// Let time pass
    fn advance(&mut self, ns: u64);
}

/// The registers of one port. The caller owns the device and passes it in.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct ParallelPort {
    data: u8,
    control: u8,
    interrupt: bool,
}

impl ParallelPort {
    pub fn new() -> Self {
        Self::default()
    }

    /// The machine was reset. This holds INIT, which resets the device too.
    pub fn reset(&mut self, device: &mut dyn ParallelDevice) {
        *self = Self::default();
        device.host_lines(self.host_lines());
    }

    /// The interrupt line of the port
    pub fn interrupt(&self) -> bool {
        self.interrupt
    }

    /// Read a register: 0 data, 1 status, 2 control
    pub fn read(&mut self, register: u8, device: &dyn ParallelDevice) -> u8 {
        match register {
            0 => self.data,
            1 => {
                self.interrupt = false;
                let lines = device.lines();
                let bit = |on: bool, bit: u8| if on { bit } else { 0 };
                STATUS_UNUSED
                    | bit(!lines.error, STATUS_NOT_ERROR)
                    | bit(lines.select, STATUS_SELECT)
                    | bit(lines.paper_end, STATUS_PAPER_END)
                    | bit(!lines.ack, STATUS_NOT_ACK)
                    | bit(!lines.busy, STATUS_NOT_BUSY)
            }
            2 => self.control | CONTROL_UNUSED,
            _ => 0xFF,
        }
    }

    /// Write a register: 0 data, 2 control. The status is read only.
    pub fn write(&mut self, register: u8, value: u8, device: &mut dyn ParallelDevice) {
        match register {
            0 => self.data = value,
            2 => {
                self.control = value & !CONTROL_UNUSED;
                if value & CONTROL_STROBE != 0 || value & CONTROL_IRQ_ENABLE == 0 {
                    self.interrupt = false;
                }
            }
            _ => return,
        }
        device.host_lines(self.host_lines());
        self.look_for_acknowledge(device);
    }

    /// Let `ns` nanoseconds pass
    pub fn advance(&mut self, ns: u64, device: &mut dyn ParallelDevice) {
        device.advance(ns);
        self.look_for_acknowledge(device);
    }

    fn look_for_acknowledge(&mut self, device: &mut dyn ParallelDevice) {
        if device.take_acknowledge() && self.control & CONTROL_IRQ_ENABLE != 0 {
            self.interrupt = true;
        }
    }

    fn host_lines(&self) -> HostLines {
        HostLines {
            data: self.data,
            strobe: self.control & CONTROL_STROBE != 0,
            auto_feed: self.control & CONTROL_AUTO_FEED != 0,
            init: self.control & CONTROL_NOT_INIT == 0,
            select_in: self.control & CONTROL_SELECT_IN != 0,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::printer::Printer;

    const READY: u8 = CONTROL_NOT_INIT | CONTROL_SELECT_IN;

    fn port() -> (ParallelPort, Printer) {
        let (mut port, mut printer) = (ParallelPort::new(), Printer::new());
        port.write(2, READY, &mut printer);
        (port, printer)
    }

    #[test]
    fn registers_read_back() {
        let (mut port, mut printer) = port();
        port.write(0, 0xA5, &mut printer);
        assert_eq!(port.read(0, &printer), 0xA5);
        assert_eq!(port.read(2, &printer), 0xE0 | READY);
        port.write(1, 0x00, &mut printer);
        assert_eq!(port.read(1, &printer), 0xDF, "selected, ready, no error");
    }

    #[test]
    fn a_byte_is_acknowledged_with_an_interrupt() {
        let (mut port, mut printer) = port();
        port.write(0, b'A', &mut printer);
        port.write(2, READY | CONTROL_STROBE, &mut printer);
        port.write(2, READY | CONTROL_IRQ_ENABLE, &mut printer);
        assert_eq!(port.read(1, &printer) & STATUS_NOT_BUSY, 0);
        assert!(!port.interrupt());
        port.advance(1_000_000, &mut printer);
        assert!(port.interrupt());
        assert_ne!(port.read(1, &printer) & STATUS_NOT_BUSY, 0);
        assert!(!port.interrupt(), "reading the status ends it");
    }

    #[test]
    fn no_interrupt_unless_it_is_on() {
        let (mut port, mut printer) = port();
        port.write(2, READY | CONTROL_STROBE, &mut printer);
        port.write(2, READY, &mut printer);
        port.advance(1_000_000, &mut printer);
        port.write(2, READY | CONTROL_IRQ_ENABLE, &mut printer);
        assert!(!port.interrupt());
    }
}

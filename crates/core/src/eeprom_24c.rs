//! Serial EEPROMs of the 24C family with an I2C bus: 24C02 to 24C16, 24C65 and
//! 24C256, and the older X24C01
//!
//! The bus has a line for the clock and one for data, which both sides can pull
//! low. Data changes while the clock is low. A change while it is high is a start
//! (falling) or a stop (rising). After a start the program sends a control byte
//! with the kind of chip and the direction, then the address and the data. The
//! receiver confirms each byte by pulling the data line low during a ninth clock.
//!
//! The X24C01 has no control byte: the first byte has the address and the
//! direction. Which bit of a byte comes first is up to the program: the direction is
//! the last one, and the contents only have to come back as they were.
//!
//! What is written is kept from the stop on. That takes no time here, so the chip
//! always answers.
//!
//! # References
//!
//! - Microchip, "24AA256/24LC256/24FC256 256K I2C Serial EEPROM" (DS21203)
//! - Atmel, "AT24C01A/02/04/08A/16A Two-wire Serial EEPROM" (0180)
//! - Xicor, "X24C01 Serial E2PROM"
//! - Mesen 2, for the order of the bits in the X24C01

use serde::{Deserialize, Serialize};

/// The upper half of the control byte
const CONTROL: u8 = 0xA0;

/// The kinds of chips
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Kind {
    /// 128 bytes, without a control byte, for programs that send the lowest bit first
    X24c01,
    /// The same chip for programs that send the highest bit first
    X24c01HighFirst,
    /// 256 bytes. The pins that number several chips are not looked at.
    C02,
    /// 512 bytes. This and the next two have the upper bits of the address in the
    /// control byte.
    C04,
    /// 1 KB
    C08,
    /// 2 KB
    C16,
    /// 8 KB, as chip number 0
    C65,
    /// 32 KB, as chip number 0
    C256,
}

impl Kind {
    pub fn size(self) -> usize {
        match self {
            Self::X24c01 | Self::X24c01HighFirst => 0x80,
            Self::C02 => 0x100,
            Self::C04 => 0x200,
            Self::C08 => 0x400,
            Self::C16 => 0x800,
            Self::C65 => 0x2000,
            Self::C256 => 0x8000,
        }
    }

    /// Bytes that can be written at once. The address stays within them.
    fn page(self) -> usize {
        match self {
            Self::X24c01 | Self::X24c01HighFirst => 4,
            Self::C02 => 8,
            Self::C04 | Self::C08 | Self::C16 => 16,
            Self::C65 | Self::C256 => 64,
        }
    }

    /// The chip has no control byte
    fn is_simple(self) -> bool {
        matches!(self, Self::X24c01 | Self::X24c01HighFirst)
    }

    /// The address has two bytes
    fn is_large(self) -> bool {
        matches!(self, Self::C65 | Self::C256)
    }

    fn accepts(self, control: u8) -> bool {
        let mask = if self.is_large() { 0xFE } else { 0xF0 };
        control & mask == CONTROL
    }
}

/// What the next byte is
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    /// Waits for a start
    Idle,
    Control,
    AddressHigh,
    AddressLow,
    Write,
    /// The chip sends
    Read,
}

/// An EEPROM chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Eeprom24c {
    kind: Kind,
    #[serde(with = "crate::serde_state::blob")]
    data: Vec<u8>,
    /// Levels of the lines
    clock: bool,
    line: bool,
    /// The chip lets go of the data line
    output: bool,
    phase: Phase,
    shift: u8,
    /// Clocks of the current byte, of which the ninth confirms it
    count: u8,
    /// The program wants another byte
    confirmed: bool,
    address: u16,
    /// Written bytes that wait for the stop, with their addresses
    pending: Vec<(u16, u8)>,
}

impl Eeprom24c {
    /// An erased chip
    pub fn new(kind: Kind) -> Self {
        Self {
            kind,
            data: vec![0xFF; kind.size()],
            clock: true,
            line: true,
            output: true,
            phase: Phase::Idle,
            shift: 0,
            count: 0,
            confirmed: false,
            address: 0,
            pending: Vec::new(),
        }
    }

    pub fn kind(&self) -> Kind {
        self.kind
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    pub fn data_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }

    /// Whether the chip lets go of the data line. Otherwise it pulls it low.
    pub fn output(&self) -> bool {
        self.output
    }

    /// Level of the data line when the program holds it with a driver that the chip
    /// cannot pull against, as latches in cartridges do: what the chip sends, or else
    /// what the program sends
    pub fn driven_line(&self, data: bool) -> bool {
        let sends = self.phase == Phase::Read && self.count < 8 + self.clock as u8;
        self.output && (data || sends)
    }

    /// The program is talking to a chip of this kind, which has answered.
    pub fn is_selected(&self) -> bool {
        !self.output || !matches!(self.phase, Phase::Idle | Phase::Control)
    }

    /// End what is going on. The contents stay.
    pub fn power_cycle(&mut self) {
        let data = std::mem::take(&mut self.data);
        *self = Self {
            data,
            ..Self::new(self.kind)
        };
    }

    /// The transfer that goes on, for a save state that is not to have the contents.
    /// It needs [`Self::take_data`] before it can be used again.
    pub fn without_data(&self) -> Self {
        Self {
            data: Vec::new(),
            pending: self.pending.clone(),
            ..*self
        }
    }

    /// Take the contents of a chip of the same kind.
    pub fn take_data(&mut self, old: &mut Self) {
        self.data = std::mem::take(&mut old.data);
    }

    /// Whether this can come from a save state of a chip of the kind
    pub fn is_valid(&self, kind: Kind) -> bool {
        self.kind == kind && self.data.len() == kind.size()
    }

    /// Set the levels that the program gives the lines. A line that it only listens
    /// to is high.
    pub fn set_lines(&mut self, clock: bool, data: bool) {
        let line = data && self.output;
        let (old_clock, old_line) = (self.clock, self.line);
        (self.clock, self.line) = (clock, line);
        match (old_clock, clock) {
            (true, true) if old_line && !line => self.start(),
            (true, true) if !old_line && line => self.stop(),
            (false, true) => self.clock_rises(line),
            (true, false) => self.clock_falls(),
            _ => {}
        }
    }

    fn start(&mut self) {
        self.pending.clear();
        self.phase = Phase::Control;
        self.count = 0;
        self.output = true;
    }

    fn stop(&mut self) {
        for (address, value) in self.pending.drain(..) {
            self.data[address as usize % self.kind.size()] = value;
        }
        self.phase = Phase::Idle;
        self.output = true;
    }

    fn clock_rises(&mut self, line: bool) {
        if self.phase == Phase::Idle || self.count >= 9 {
            return;
        }
        if self.count == 8 {
            self.confirmed = !line;
        } else if self.phase != Phase::Read {
            let place = self.place(self.count);
            self.shift = self.shift & !(1 << place) | (line as u8) << place;
        }
        self.count += 1;
    }

    /// The bit of a byte that is sent with a clock
    fn place(&self, count: u8) -> u8 {
        match self.kind {
            Kind::X24c01 => count,
            _ => 7 - count,
        }
    }

    fn clock_falls(&mut self) {
        match (self.phase, self.count) {
            (Phase::Idle, _) => {}
            (Phase::Read, 8) => self.output = true,
            (Phase::Read, 9) if self.confirmed => {
                self.address = self.address.wrapping_add(1);
                self.send();
            }
            (Phase::Read, 9) => {
                self.address = self.address.wrapping_add(1);
                self.phase = Phase::Idle;
            }
            (Phase::Read, count) => self.output = self.shift >> self.place(count) & 1 != 0,
            (_, 8) => self.output = !self.receive(self.shift),
            (_, 9) => {
                self.output = true;
                self.count = 0;
                let is_read = match self.kind {
                    Kind::X24c01 => self.shift & 0x80 != 0,
                    _ => self.shift & 1 != 0,
                };
                if self.phase == Phase::Control && is_read {
                    self.phase = Phase::Read;
                    self.send();
                } else {
                    self.phase = self.next_phase();
                }
            }
            _ => {}
        }
    }

    /// The phase after a confirmed byte
    fn next_phase(&self) -> Phase {
        match (self.phase, self.kind) {
            (Phase::Control, kind) if kind.is_large() => Phase::AddressHigh,
            (Phase::Control, kind) if !kind.is_simple() => Phase::AddressLow,
            (Phase::AddressHigh, _) => Phase::AddressLow,
            _ => Phase::Write,
        }
    }

    /// Take a byte. False if it is not for this chip.
    fn receive(&mut self, value: u8) -> bool {
        match self.phase {
            Phase::Control if self.kind == Kind::X24c01 => self.address = value as u16 & 0x7F,
            Phase::Control if self.kind.is_simple() => self.address = value as u16 >> 1,
            Phase::Control if !self.kind.accepts(value) => {
                self.phase = Phase::Idle;
                return false;
            }
            Phase::Control if !self.kind.is_large() => {
                self.address = self.address & 0xFF | (value as u16 & 0x0E) << 7;
            }
            Phase::AddressHigh => self.address = (value as u16) << 8,
            Phase::AddressLow if self.kind.is_large() => self.address |= value as u16,
            Phase::AddressLow => self.address = self.address & 0x700 | value as u16,
            Phase::Write => {
                let page = self.kind.page();
                if self.pending.len() == page {
                    // The page starts over
                    self.pending.remove(0);
                }
                self.pending.push((self.address, value));
                let mask = page as u16 - 1;
                self.address = self.address & !mask | self.address.wrapping_add(1) & mask;
            }
            _ => {}
        }
        true
    }

    /// Begin to send the byte at the address
    fn send(&mut self) {
        self.count = 0;
        self.shift = self.data[self.address as usize % self.kind.size()];
        self.output = self.shift >> self.place(0) & 1 != 0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A program that drives the lines
    struct Bus(Eeprom24c);

    impl Bus {
        fn new(kind: Kind) -> Self {
            Self(Eeprom24c::new(kind))
        }

        fn set(&mut self, levels: &[(u8, u8)]) {
            for &(clock, data) in levels {
                self.0.set_lines(clock != 0, data != 0);
            }
        }

        fn start(&mut self) {
            self.set(&[(0, 1), (1, 1), (1, 0), (0, 0)]);
        }

        fn stop(&mut self) {
            self.set(&[(0, 0), (1, 0), (1, 1)]);
        }

        fn bits(&self) -> [u8; 8] {
            std::array::from_fn(|i| self.0.place(i as u8))
        }

        /// Send a byte. True if it is confirmed.
        fn send(&mut self, value: u8) -> bool {
            for place in self.bits() {
                let bit = value >> place & 1;
                self.set(&[(0, bit), (1, bit), (0, bit)]);
            }
            self.set(&[(0, 1), (1, 1)]);
            let confirmed = !self.0.output();
            self.set(&[(0, 1)]);
            confirmed
        }

        fn read(&mut self, more: bool) -> u8 {
            let mut value = 0;
            for place in self.bits() {
                self.set(&[(0, 1), (1, 1)]);
                value |= (self.0.output() as u8) << place;
                self.set(&[(0, 1)]);
            }
            let line = !more as u8;
            self.set(&[(0, line), (1, line), (0, line), (0, 1)]);
            value
        }

        fn send_all(&mut self, bytes: &[u8]) {
            self.start();
            for &byte in bytes {
                assert!(self.send(byte), "{byte:02X}");
            }
        }
    }

    #[test]
    fn writes_and_reads() {
        for (kind, address) in [(Kind::C02, &[0x12][..]), (Kind::C256, &[0x52, 0x10])] {
            let mut bus = Bus::new(kind);
            let begin = [&[0xA0], address].concat();
            bus.send_all(&[&begin[..], &[0x81, 0x7E, 0x33]].concat());
            assert!(bus.0.data().iter().all(|&byte| byte == 0xFF), "no stop yet");
            assert!(bus.0.is_selected());
            bus.stop();
            assert!(!bus.0.is_selected());

            bus.send_all(&begin);
            bus.send_all(&[0xA1]);
            let read = [true, true, true, false].map(|more| bus.read(more));
            bus.stop();
            assert_eq!(read, [0x81, 0x7E, 0x33, 0xFF], "{kind:?}");
            // The address goes on from there
            let at = u16::from_be_bytes([*address.first().unwrap(), 0x10]) as usize + 4;
            let at = if kind == Kind::C02 { 0x16 } else { at };
            bus.0.data_mut()[at] = 0x5A;
            bus.send_all(&[0xA1]);
            assert_eq!(bus.read(false), 0x5A);
        }
    }

    #[test]
    fn a_page_starts_over() {
        let mut bus = Bus::new(Kind::C02);
        bus.send_all(&[0xA0, 0x0E, 1, 2, 3, 4, 5, 6, 7, 8, 9]);
        bus.stop();
        assert_eq!(bus.0.data()[8..17], [3, 4, 5, 6, 7, 8, 9, 2, 0xFF]);
        assert!(bus.0.is_valid(Kind::C02) && !bus.0.is_valid(Kind::X24c01));
    }

    #[test]
    fn other_chips_are_not_answered() {
        let mut bus = Bus::new(Kind::C256);
        for control in [0x50, 0xA2, 0x00] {
            bus.start();
            assert!(!bus.send(control));
            assert!(!bus.send(0xA0), "without a start");
            assert!(!bus.0.is_selected());
            bus.stop();
        }
        // A start in the middle of a write forgets it
        bus.send_all(&[0xA0, 0, 0, 0x12]);
        bus.start();
        bus.stop();
        assert_eq!(bus.0.data()[0], 0xFF);
    }

    #[test]
    fn x24c01_has_the_address_in_the_first_byte() {
        let mut bus = Bus::new(Kind::X24c01);
        bus.send_all(&[0x15, 0xC1, 0x02]);
        bus.stop();
        assert_eq!(bus.0.data()[0x15..0x17], [0xC1, 0x02]);
        bus.send_all(&[0x15 | 0x80]);
        assert_eq!([bus.read(true), bus.read(false)], [0xC1, 0x02]);
        bus.stop();
    }

    #[test]
    fn x24c01_with_the_highest_bit_first() {
        let mut bus = Bus::new(Kind::X24c01HighFirst);
        // The page of four bytes starts over
        bus.send_all(&[0x16 << 1, 1, 2, 3]);
        bus.stop();
        assert_eq!(bus.0.data()[0x14..0x18], [3, 0xFF, 1, 2]);
        bus.send_all(&[0x16 << 1 | 1]);
        assert_eq!([bus.read(true), bus.read(false)], [1, 2]);
    }

    #[test]
    fn upper_address_bits_in_the_control_byte() {
        for (kind, control, page) in [(Kind::C04, 0x02, 1), (Kind::C16, 0x0E, 7)] {
            let mut bus = Bus::new(kind);
            bus.send_all(&[0xA0 | control, 0x34, 0x5A]);
            bus.stop();
            assert_eq!(bus.0.data()[page << 8 | 0x34], 0x5A, "{kind:?}");
            assert_eq!(bus.0.data()[0x34], 0xFF);
            bus.send_all(&[0xA0 | control, 0x34]);
            bus.send_all(&[0xA1 | control]);
            assert_eq!(bus.read(false), 0x5A);
        }
    }

    #[test]
    fn line_against_a_driver() {
        let mut bus = Bus::new(Kind::C02);
        assert!(bus.0.driven_line(true) && !bus.0.driven_line(false));
        bus.0.data_mut()[0] = 0x80;
        bus.send_all(&[0xA0, 0]);
        bus.send_all(&[0xA1]);
        bus.set(&[(0, 0), (1, 0)]);
        assert!(bus.0.driven_line(false), "the chip sends a 1");
        bus.set(&[(0, 0)]);
        assert!(!bus.0.driven_line(true), "the chip sends a 0");
    }

    #[test]
    fn a_state_in_the_middle_of_a_transfer() {
        let mut bus = Bus::new(Kind::C02);
        bus.send_all(&[0xA0, 0x20, 0x77]);
        let state = serde_json::to_value(&bus.0).unwrap();
        let mut other = Bus(serde_json::from_value(state).unwrap());
        assert!(other.0.is_valid(Kind::C02));
        other.stop();
        assert_eq!(other.0.data()[0x20], 0x77);
    }
}

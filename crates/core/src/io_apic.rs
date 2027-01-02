//! Intel 82093AA I/O APIC, the interrupt controller for devices in a PC with several
//! processors
//!
//! It has 24 input lines. For each, software chooses a vector and the processors that get
//! the interrupt. They have a local APIC each, and the I/O APIC sends them a [`Message`]: a
//! write to an address that belongs to the local APICs. Here the machine sends it, for
//! example to the hypervisor that has the local APICs.
//!
//! # Features
//! - Edge and level triggered lines, each with its mask
//! - Level triggered lines wait for the end of the interrupt (remote IRR), and are sent
//!   again if the line is still up then
//! - The EOI register of later versions (20h), and the version that says so
//!
//! # What is different here
//! - A line is up or not, as the device means it. The polarity that software chooses is
//!   stored and has no effect.
//! - Messages arrive at once, so the delivery status is always idle, and the arbitration
//!   register is only the number of the chip.
//!
//! # References
//! - Intel 82093AA I/O Advanced Programmable Interrupt Controller datasheet (290566-001)
//! - Intel I/O Controller Hub 9 datasheet (316972), section 13.5: the EOI register
//! - Intel 64 and IA-32 SDM volume 3, section 11.11: the format of the messages

use serde::{Deserialize, Serialize};

/// Number of input lines
pub const LINES: usize = 24;

/// Offsets of the registers from the address of the chip, FEC0_0000h in a PC
mod offset {
    /// Chooses the register behind [`WINDOW`]
    pub const SELECT: u32 = 0;
    pub const WINDOW: u32 = 0x10;
    pub const END: u32 = 0x40;
}

// The bits in the entry of a line
const VECTOR: u64 = 0xFF;
const LOGICAL: u64 = 1 << 11;
const STATUS: u64 = 1 << 12;
/// Remote IRR: a processor has the interrupt and is not done.
const IN_SERVICE: u64 = 1 << 14;
const LEVEL: u64 = 1 << 15;
const MASKED: u64 = 1 << 16;
const DESTINATION: u32 = 56;
const WRITABLE: u64 = 0xFF00_0000_0001_FFFF & !(STATUS | IN_SERVICE);

/// An interrupt on its way to the processors: what is written, and where
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Message {
    pub address: u64,
    pub data: u32,
}

/// A single I/O APIC
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct IoApic {
    id: u8,
    select: u8,
    entries: [u64; LINES],
    /// The lines that are up, a bit for each
    lines: u32,
}

impl Default for IoApic {
    fn default() -> Self {
        Self::new()
    }
}

impl IoApic {
    /// After power-on: all lines are masked.
    pub fn new() -> Self {
        Self {
            id: 0,
            select: 0,
            entries: [MASKED; LINES],
            lines: 0,
        }
    }

    /// Read a register of 32 bits.
    pub fn read(&self, offset: u32) -> u32 {
        const VERSION: u32 = 0x20;
        match (offset, self.select) {
            (offset::SELECT, select) => select.into(),
            (offset::WINDOW, 0 | 2) => u32::from(self.id) << 24,
            (offset::WINDOW, 1) => VERSION | (LINES as u32 - 1) << 16,
            (offset::WINDOW, select) => match self.entry_at(select) {
                Some((line, shift)) => (self.entries[line] >> shift) as u32,
                None => 0,
            },
            _ => 0,
        }
    }

    /// Write a register of 32 bits. `send` gets the messages that come of it.
    pub fn write(&mut self, offset: u32, value: u32, mut send: impl FnMut(Message)) {
        match (offset, self.select) {
            (offset::SELECT, _) => self.select = value as u8,
            (offset::WINDOW, 0) => self.id = (value >> 24) as u8 & 15,
            (offset::WINDOW, select) => {
                if let Some((line, shift)) = self.entry_at(select) {
                    let mask = WRITABLE & 0xFFFF_FFFF << shift;
                    let entry = &mut self.entries[line];
                    *entry = *entry & !mask | (value as u64) << shift & mask;
                    // Software of the first chips ends an interrupt like this.
                    if *entry & LEVEL == 0 {
                        *entry &= !IN_SERVICE;
                    }
                    self.send_level(line, &mut send);
                }
            }
            (offset::END, _) => self.end_of_interrupt(value as u8, send),
            _ => {}
        }
    }

    /// The line and the half of its entry behind a register
    fn entry_at(&self, select: u8) -> Option<(usize, u32)> {
        let index = usize::from(select.checked_sub(0x10)?);
        (index / 2 < LINES).then_some((index / 2, index as u32 % 2 * 32))
    }

    /// A device holds its line up, or lets go of it.
    pub fn set_line(&mut self, line: usize, is_up: bool, mut send: impl FnMut(Message)) {
        let bit = 1 << line;
        let was_up = self.lines & bit != 0;
        self.lines = self.lines & !bit | if is_up { bit } else { 0 };
        let entry = self.entries[line];
        if entry & LEVEL != 0 {
            self.send_level(line, &mut send);
        } else if is_up && !was_up && entry & MASKED == 0 {
            send(message(entry));
        }
    }

    /// A processor is done with the interrupt that has this vector.
    pub fn end_of_interrupt(&mut self, vector: u8, mut send: impl FnMut(Message)) {
        for line in 0..LINES {
            let entry = &mut self.entries[line];
            if *entry & VECTOR == u64::from(vector) && *entry & IN_SERVICE != 0 {
                *entry &= !IN_SERVICE;
                self.send_level(line, &mut send);
            }
        }
    }

    /// What each line sends, if it is not masked. For a hypervisor that has to know which
    /// interrupts to report the end of.
    pub fn messages(&self) -> [Option<Message>; LINES] {
        self.entries
            .map(|entry| (entry & MASKED == 0).then(|| message(entry)))
    }

    /// A level triggered line that is up interrupts, unless a processor has that already.
    fn send_level(&mut self, line: usize, send: &mut impl FnMut(Message)) {
        let is_up = self.lines >> line & 1 != 0;
        let entry = &mut self.entries[line];
        if is_up && *entry & (LEVEL | MASKED | IN_SERVICE) == LEVEL {
            *entry |= IN_SERVICE;
            send(message(*entry));
        }
    }
}

fn message(entry: u64) -> Message {
    const LOCAL_APICS: u64 = 0xFEE0_0000;
    /// The level of a level triggered interrupt: up
    const ASSERT: u64 = 1 << 14;
    let is_logical = (entry & LOGICAL != 0) as u64;
    Message {
        address: LOCAL_APICS | entry >> DESTINATION << 12 | is_logical << 2,
        // The vector, the kind and the trigger are at the same places.
        data: (entry & (0x7FF | LEVEL) | ASSERT) as u32,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const UNUSED: fn(Message) = |message| panic!("{message:?}");

    fn set(chip: &mut IoApic, register: u8, value: u32) -> Vec<Message> {
        let mut sent = Vec::new();
        chip.write(offset::SELECT, register.into(), UNUSED);
        chip.write(offset::WINDOW, value, |message| sent.push(message));
        sent
    }

    fn get(chip: &mut IoApic, register: u8) -> u32 {
        chip.write(offset::SELECT, register.into(), UNUSED);
        chip.read(offset::WINDOW)
    }

    fn line(chip: &mut IoApic, number: usize, is_up: bool) -> Vec<Message> {
        let mut sent = Vec::new();
        chip.set_line(number, is_up, |message| sent.push(message));
        sent
    }

    #[test]
    fn registers() {
        let mut chip = IoApic::new();
        assert_eq!(get(&mut chip, 1), 0x0017_0020);
        set(&mut chip, 0, 0xFF00_0000);
        assert_eq!(get(&mut chip, 0), 0x0F00_0000);
        assert_eq!(get(&mut chip, 0x10), 0x1_0000, "masked from the start");
        // The bits that only the chip changes stay, and so do those that do not exist.
        set(&mut chip, 0x3E, 0xFFFF_FFFF);
        set(&mut chip, 0x3F, 0xFFFF_FFFF);
        assert_eq!(get(&mut chip, 0x3E), 0x0001_AFFF);
        assert_eq!(get(&mut chip, 0x3F), 0xFF00_0000);
        set(&mut chip, 0x40, 0xFFFF_FFFF);
        assert_eq!(get(&mut chip, 0x40), 0);
    }

    #[test]
    fn an_edge_is_sent_once() {
        let mut chip = IoApic::new();
        assert!(line(&mut chip, 4, true).is_empty(), "masked");
        // For processor 3. The line is up already, and that is no edge.
        set(&mut chip, 0x19, 3 << 24);
        assert!(set(&mut chip, 0x18, 0x41).is_empty());
        assert!(line(&mut chip, 4, true).is_empty());
        assert!(line(&mut chip, 4, false).is_empty());
        let message = Message {
            address: 0xFEE0_3000,
            data: 0x4041,
        };
        assert_eq!(line(&mut chip, 4, true), [message]);
        assert_eq!(chip.messages()[4], Some(message));
        assert_eq!(chip.messages()[5], None);
        // The set of processors 1 and 2, and the one of them with the lowest priority
        set(&mut chip, 0x19, 3 << 24);
        set(&mut chip, 0x18, 0x941);
        line(&mut chip, 4, false);
        let expected = Message {
            address: 0xFEE0_3004,
            data: 0x4141,
        };
        assert_eq!(line(&mut chip, 4, true), [expected]);
    }

    #[test]
    fn a_level_is_sent_until_the_device_is_served() {
        let mut chip = IoApic::new();
        assert!(line(&mut chip, 10, true).is_empty(), "masked");
        let message = Message {
            address: 0xFEE0_0000,
            data: 0xC050,
        };
        assert_eq!(set(&mut chip, 0x24, 0x8050), [message]);
        assert_eq!(get(&mut chip, 0x24), 0xC050, "in service");
        // A second device on the line changes nothing.
        assert!(line(&mut chip, 10, true).is_empty());

        let mut sent = Vec::new();
        chip.end_of_interrupt(0x51, UNUSED);
        chip.end_of_interrupt(0x50, |message| sent.push(message));
        assert_eq!(sent, [message], "the line is still up");
        assert!(line(&mut chip, 10, false).is_empty());
        chip.write(offset::END, 0x50, UNUSED);
        assert_eq!(get(&mut chip, 0x24), 0x8050);
        assert_eq!(line(&mut chip, 10, true), [message]);

        // Masked and edge triggered for a moment: the other way to end it
        assert!(set(&mut chip, 0x24, 0x1_0050).is_empty());
        assert_eq!(set(&mut chip, 0x24, 0x8050), [message]);
    }
}

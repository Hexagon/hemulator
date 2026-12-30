//! SMBus of the PIIX4 (82371AB), with the memory chips that are on it
//!
//! | offset | register |
//! |--------|----------|
//! | 00h | status: bit 0 = busy, bit 1 = done, bit 2 = no answer, bit 4 = stopped. A written 1 clears a bit |
//! | 02h | control: bit 0 = interrupt at the end, bit 1 = stop, bits 2-4 = protocol, bit 6 = start |
//! | 03h | command byte |
//! | 04h | address of the device, and bit 0 = read |
//! | 05h, 06h | data |
//! | 07h | block data, one byte after the other. Reading 02h goes back to the first |
//! | 01h, 08h-0Dh | the PIIX4 as a device, which nothing here talks to |
//!
//! The only devices are EEPROMs of 256 bytes that are write protected, as those on
//! memory modules (serial presence detect). They do not know the block protocol.
//!
//! # References
//! - Intel, 82371AB PCI-TO-ISA / IDE XCELERATOR (PIIX4) data sheet (290562),
//!   sections 7.3 and 11.5.4
//! - System Management Bus Specification, revision 1.0

/// Size of the area with the registers
pub const PORTS: u16 = 0x10;

const BUSY: u8 = 0x01;
const DONE: u8 = 0x02;
const NO_ANSWER: u8 = 0x04;
const STOPPED: u8 = 0x10;
const STATUS_BITS: u8 = 0x1E;

const INTERRUPT: u8 = 0x01;
const STOP: u8 = 0x02;
const START: u8 = 0x40;

/// One bit at 16 kHz or more; the standard allows 10 to 100 kHz
const BIT_NS: u64 = 60_000;

/// A write protected memory of 256 bytes with a serial bus
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Eeprom {
    /// Seven bits
    address: u8,
    data: Vec<u8>,
    /// The byte after the last one that was read
    next: u8,
}

impl Eeprom {
    fn read(&mut self) -> u8 {
        let byte = self.data.get(self.next as usize).copied();
        self.next = self.next.wrapping_add(1);
        byte.unwrap_or(0xFF)
    }
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct SmBus {
    eeproms: Vec<Eeprom>,
    status: u8,
    control: u8,
    command: u8,
    address: u8,
    data: [u8; 2],
    block: Vec<u8>,
    block_at: usize,
    /// How the transfer that goes on ends, and when
    result: u8,
    done_ns: u64,
    /// Time since the machine was turned on
    now_ns: u64,
}

impl SmBus {
    /// Connect a memory with `data` at `address` (seven bits).
    pub fn add_eeprom(&mut self, address: u8, data: Vec<u8>) {
        self.eeproms.push(Eeprom {
            address,
            data,
            next: 0,
        });
    }

    /// The machine was reset. The devices stay.
    pub fn reset(&mut self) {
        *self = Self {
            eeproms: std::mem::take(&mut self.eeproms),
            now_ns: self.now_ns,
            ..Self::default()
        };
    }

    /// The clock of the machine, in nanoseconds since it was turned on
    pub fn set_time(&mut self, now_ns: u64) {
        self.now_ns = now_ns;
        if self.status & BUSY != 0 && now_ns >= self.done_ns {
            self.status = self.status & !BUSY | self.result;
        }
    }

    pub fn irq(&self) -> bool {
        self.control & INTERRUPT != 0 && self.status & STATUS_BITS != 0
    }

    pub fn read(&mut self, offset: u16) -> u8 {
        match offset {
            0x00 => self.status,
            0x02 => {
                self.block_at = 0;
                self.control
            }
            0x03 => self.command,
            0x04 => self.address,
            0x05 | 0x06 => self.data[offset as usize - 5],
            0x07 => {
                let byte = self.block.get(self.block_at).copied();
                self.block_at = (self.block_at + 1) % 32;
                byte.unwrap_or(0)
            }
            _ => 0,
        }
    }

    pub fn write(&mut self, offset: u16, v: u8) {
        match offset {
            0x00 => self.status &= !(v & STATUS_BITS),
            0x02 => {
                // The bits for start and stop do not stay.
                self.control = v & 0x1D;
                if v & STOP != 0 && self.status & BUSY != 0 {
                    self.status = STOPPED;
                } else if v & START != 0 && self.status == 0 {
                    self.start();
                }
            }
            0x03 => self.command = v,
            0x04 => self.address = v,
            0x05 | 0x06 => self.data[offset as usize - 5] = v,
            0x07 => {
                self.block.resize(32, 0);
                self.block[self.block_at] = v;
                self.block_at = (self.block_at + 1) % 32;
            }
            _ => {}
        }
    }

    fn start(&mut self) {
        let (address, is_read) = (self.address >> 1, self.address & 1 != 0);
        let device = self.eeproms.iter_mut().find(|e| e.address == address);
        // Bytes on the bus, or nothing if there was no answer
        let bytes = device.and_then(|device| match (self.control >> 2 & 7, is_read) {
            // Quick: only the address
            (0, _) => Some(1),
            // Send byte sets the address in the memory, and receive byte goes on there.
            (1, false) => {
                device.next = self.command;
                Some(2)
            }
            (1, true) => {
                self.data[0] = device.read();
                Some(2)
            }
            // Byte and word: the command is the address in the memory.
            (protocol @ (2 | 3), true) => {
                device.next = self.command;
                for byte in &mut self.data[..protocol as usize - 1] {
                    *byte = device.read();
                }
                Some(protocol as u64 + 2)
            }
            _ => None,
        });
        self.result = if bytes.is_some() { DONE } else { NO_ANSWER };
        // A start, a stop, and nine bits for each byte
        self.done_ns = self.now_ns + (bytes.unwrap_or(1) * 9 + 2) * BIT_NS;
        self.status = BUSY;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus() -> SmBus {
        let mut bus = SmBus::default();
        bus.add_eeprom(0x50, (0..=255).map(|i| i ^ 0x80).collect());
        bus
    }

    /// Run a transfer to the end and return the status.
    fn transfer(bus: &mut SmBus, protocol: u8, address: u8, command: u8) -> u8 {
        bus.write(0, 0xFF);
        bus.write(3, command);
        bus.write(4, address);
        bus.write(2, START | protocol << 2);
        assert_eq!(bus.read(0), BUSY);
        bus.set_time(bus.now_ns + 100_000);
        assert_eq!(bus.read(0), BUSY);
        bus.set_time(bus.now_ns + 5_000_000);
        bus.read(0)
    }

    #[test]
    fn memory_is_read() {
        let mut bus = bus();
        assert_eq!(transfer(&mut bus, 0, 0xA0, 0), DONE);
        assert_eq!(transfer(&mut bus, 2, 0xA1, 5), DONE);
        assert_eq!(bus.read(5), 0x85);
        assert_eq!(transfer(&mut bus, 3, 0xA1, 0x7F), DONE);
        assert_eq!([bus.read(5), bus.read(6)], [0xFF, 0x00]);
        // It goes on after the last byte, or where a sent byte says.
        assert_eq!(transfer(&mut bus, 1, 0xA1, 0), DONE);
        assert_eq!(bus.read(5), 0x01);
        transfer(&mut bus, 1, 0xA0, 0x10);
        transfer(&mut bus, 1, 0xA1, 0);
        assert_eq!(bus.read(5), 0x90);
    }

    #[test]
    fn nothing_answers_elsewhere() {
        let mut bus = bus();
        assert_eq!(transfer(&mut bus, 0, 0xA2, 0), NO_ANSWER);
        // Writing, and the block protocol
        assert_eq!(transfer(&mut bus, 2, 0xA0, 0), NO_ANSWER);
        assert_eq!(transfer(&mut bus, 5, 0xA1, 0), NO_ANSWER);
    }

    #[test]
    fn it_waits_until_the_status_is_clear_and_interrupts() {
        let mut bus = bus();
        transfer(&mut bus, 2, 0xA1, 5);
        assert!(!bus.irq());
        bus.write(3, 6);
        bus.write(2, START | 2 << 2 | INTERRUPT);
        assert_eq!(bus.read(0), DONE);
        assert!(bus.irq());
        bus.write(0, DONE);
        assert!(!bus.irq());
        bus.write(2, START | 2 << 2 | INTERRUPT);
        assert_eq!(bus.read(0), BUSY);
        bus.write(2, STOP | INTERRUPT);
        assert_eq!(bus.read(0), STOPPED);
        assert!(bus.irq());
        bus.reset();
        assert_eq!(bus.read(0), 0);
        assert_eq!(transfer(&mut bus, 2, 0xA1, 5), DONE);
    }

    #[test]
    fn block_data_is_a_ring() {
        let mut bus = bus();
        for v in 0..33 {
            bus.write(7, v);
        }
        bus.read(2);
        assert_eq!([bus.read(7), bus.read(7)], [32, 1]);
    }
}

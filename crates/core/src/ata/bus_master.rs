//! Bus master for an IDE channel: it moves the data of DMA commands between the
//! drives and the memory, without the CPU
//!
//! Software makes a table of physical memory areas, writes its address to the
//! [`BusMaster`], gives the drive a DMA command and sets the start bit. The
//! interrupt of the drive tells that the command has ended.
//!
//! A channel has eight registers. The second channel follows the first.
//!
//! The data moves at once when the drive has it. How long the drive takes is
//! part of [`AtaChannel`].
//!
//! Reference: Intel, Programming Interface for Bus Master IDE Controller,
//! revision 1.0; 82371SB PIIX3 data sheet (290550), section 2.7.

use super::AtaChannel;

/// Ports of a channel
pub const PORTS: u16 = 8;

const REG_COMMAND: u16 = 0;
const REG_STATUS: u16 = 2;
const REG_TABLE: u16 = 4;

const START: u8 = 0x01;
const TO_MEMORY: u8 = 0x08;

const ACTIVE: u8 = 0x01;
const ERROR: u8 = 0x02;
const INTERRUPT: u8 = 0x04;
/// Notes of the BIOS for the operating system: drive 0 and 1 are set up for DMA
const DRIVES_READY: u8 = 0x60;

const END_OF_TABLE: u8 = 0x80;

/// The memory of the system
pub trait DmaMemory {
    fn dma_read(&mut self, address: u32) -> u8;
    fn dma_write(&mut self, address: u32, v: u8);
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
pub struct BusMaster {
    command: u8,
    status: u8,
    table: u32,
    /// The next entry of the table
    entry: u32,
    /// The area that is being used
    address: u32,
    left: u32,
    is_last: bool,
    /// The interrupt line as it was
    line: bool,
}

impl BusMaster {
    /// As the BIOS leaves it
    pub fn set_up() -> Self {
        Self {
            status: DRIVES_READY,
            ..Self::default()
        }
    }

    pub fn read(&self, register: u16) -> u8 {
        match register {
            REG_COMMAND => self.command,
            REG_STATUS => self.status,
            REG_TABLE..=7 => self.table.to_le_bytes()[(register - REG_TABLE) as usize],
            _ => 0,
        }
    }

    pub fn write(&mut self, register: u16, v: u8) {
        match register {
            REG_COMMAND => {
                let was_started = self.command & START != 0;
                self.command = v & (START | TO_MEMORY);
                if v & START == 0 {
                    self.status &= !ACTIVE;
                } else if !was_started {
                    self.status |= ACTIVE;
                    self.entry = self.table;
                    self.left = 0;
                    self.is_last = false;
                }
            }
            REG_STATUS => {
                self.status &= !(v & (ERROR | INTERRUPT));
                self.status = self.status & !DRIVES_READY | v & DRIVES_READY;
            }
            REG_TABLE..=7 => {
                let mut bytes = self.table.to_le_bytes();
                bytes[(register - REG_TABLE) as usize] = v;
                self.table = u32::from_le_bytes(bytes) & !3;
            }
            _ => {}
        }
    }

    pub fn is_active(&self) -> bool {
        self.status & ACTIVE != 0
    }

    /// Move what the drive has or wants, and note its interrupt
    pub fn run(&mut self, channel: &mut AtaChannel, memory: &mut dyn DmaMemory) {
        while self.is_active() && channel.dma_request() == Some(self.command & TO_MEMORY != 0) {
            if self.left == 0 {
                self.next_area(memory);
            }
            let address = self.address;
            let n = if self.command & TO_MEMORY != 0 {
                let data = channel.dma_data(self.left as usize);
                for (address, byte) in (address..).zip(data.iter()) {
                    memory.dma_write(address, *byte);
                }
                data.len()
            } else {
                let data = channel.dma_data(self.left as usize);
                for (address, byte) in (address..).zip(data.iter_mut()) {
                    *byte = memory.dma_read(address);
                }
                data.len()
            };
            channel.dma_moved(n);
            self.address = self.address.wrapping_add(n as u32);
            self.left -= n as u32;
            if self.left == 0 && self.is_last {
                self.status &= !ACTIVE;
            }
        }
        let line = channel.irq();
        if line && !self.line {
            self.status |= INTERRUPT;
        }
        self.line = line;
    }

    /// An entry of the table has the address, the number of bytes (0 = 64 KB), and
    /// the mark of the last one in bit 63.
    fn next_area(&mut self, memory: &mut dyn DmaMemory) {
        let entry: [u8; 8] =
            std::array::from_fn(|i| memory.dma_read(self.entry.wrapping_add(i as u32)));
        self.entry = self.entry.wrapping_add(8);
        self.address = u32::from_le_bytes([entry[0] & !1, entry[1], entry[2], entry[3]]);
        self.left = match u16::from_le_bytes([entry[4] & !1, entry[5]]) {
            0 => 0x1_0000,
            n => n as u32,
        };
        self.is_last = entry[7] & END_OF_TABLE != 0;
    }
}

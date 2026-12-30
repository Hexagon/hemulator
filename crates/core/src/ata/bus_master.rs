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
use crate::pci_device::{DeviceMemory, Master, PciDevice};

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

    /// Whether [`Self::run`] would find something new
    pub fn has_work(&self, channel: &AtaChannel) -> bool {
        self.is_active() || channel.irq() != self.line
    }

    /// Move what the drive has or wants, and note its interrupt
    pub fn run(&mut self, channel: &mut AtaChannel, memory: Master) {
        if let Some(memory) = memory {
            self.transfer(channel, memory);
        }
        let line = channel.irq();
        if line && !self.line {
            self.status |= INTERRUPT;
        }
        self.line = line;
    }

    fn transfer(&mut self, channel: &mut AtaChannel, memory: &mut dyn DeviceMemory) {
        while self.is_active() && channel.dma_request() == Some(self.command & TO_MEMORY != 0) {
            if self.left == 0 {
                self.next_area(memory);
            }
            let address = self.address as u64;
            let n = if self.command & TO_MEMORY != 0 {
                let data = channel.dma_data(self.left as usize);
                memory.write_memory(address, data);
                data.len()
            } else {
                let data = channel.dma_data(self.left as usize);
                memory.read_memory(address, data);
                data.len()
            };
            channel.dma_moved(n);
            self.address = self.address.wrapping_add(n as u32);
            self.left -= n as u32;
            if self.left == 0 && self.is_last {
                self.status &= !ACTIVE;
            }
        }
    }

    /// An entry of the table has the address, the number of bytes (0 = 64 KB), and
    /// the mark of the last one in bit 63.
    fn next_area(&mut self, memory: &mut dyn DeviceMemory) {
        let mut entry = [0; 8];
        memory.read_memory(self.entry as u64, &mut entry);
        self.entry = self.entry.wrapping_add(8);
        self.address = u32::from_le_bytes([entry[0] & !1, entry[1], entry[2], entry[3]]);
        self.left = match u16::from_le_bytes([entry[4] & !1, entry[5]]) {
            0 => 0x1_0000,
            n => n as u32,
        };
        self.is_last = entry[7] & END_OF_TABLE != 0;
    }
}

/// A PCI IDE controller with the drives of both channels. The drives answer at the ports
/// that they have in every AT and use IRQ 14 and 15, not the pins of the slot, so only
/// the bus master is behind the base address registers.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct IdeController {
    // The names are those of save states.
    #[serde(rename = "ata")]
    pub channels: [AtaChannel; 2],
    #[serde(rename = "ide_dma")]
    pub masters: [BusMaster; 2],
}

/// The base address register for the ports of [`BusMaster`]
const MASTER_REGION: usize = 4;

impl IdeController {
    /// Whether data or an interrupt waits for [`PciDevice::advance`]
    pub fn has_work(&self) -> bool {
        let mut both = self.masters.iter().zip(&self.channels);
        both.any(|(master, channel)| master.has_work(channel))
    }

    /// The channel of a port of the region, and its register
    fn register(offset: u32) -> (usize, u16) {
        let offset = offset as u16;
        ((offset / PORTS) as usize % 2, offset % PORTS)
    }
}

impl PciDevice for IdeController {
    fn read_ports(&mut self, region: usize, offset: u32, data: &mut [u8]) {
        for (offset, byte) in (offset..).zip(data) {
            let (channel, register) = Self::register(offset);
            *byte = match region {
                MASTER_REGION => self.masters[channel].read(register),
                _ => 0xFF,
            };
        }
    }

    fn write_ports(&mut self, region: usize, offset: u32, data: &[u8], memory: Master) {
        if region != MASTER_REGION {
            return;
        }
        for (offset, byte) in (offset..).zip(data) {
            let (channel, register) = Self::register(offset);
            self.masters[channel].write(register, *byte);
        }
        self.advance(0, memory);
    }

    /// Move the data that is ready. The time of the drives themselves passes in
    /// [`AtaChannel::advance`], which needs their disks.
    fn advance(&mut self, _ns: u64, mut memory: Master) {
        for (master, channel) in self.masters.iter_mut().zip(&mut self.channels) {
            // Not `as_deref_mut`, which would keep the memory for both
            let memory = memory.as_mut().map(|memory| &mut **memory as _);
            master.run(channel, memory);
        }
    }
}

//! Realtek RTL8029AS, an NE2000 compatible Ethernet card for the PCI bus
//!
//! The chip holds a DP8390 with the memory and the ports of an NE2000, and a
//! PCI function in front of them: [`card`] is an [`Ne2000`] that names itself
//! as this chip, and [`pci_function`] its configuration space. The system
//! maps the 32 ports where base address register 0 says, and connects
//! interrupt pin A of the slot, see [`PciDevice`]. The chip does not use the
//! memory of the machine: the processor moves the data through a port.
//!
//! Windows 95 and later, Linux (`ne2k-pci`) and the BSDs have drivers for it;
//! DOS uses the packet driver, NDIS or ODI driver of Realtek.
//!
//! # Not implemented
//! - The serial EEPROM behind the 9346CR register, and the effect of the
//!   configuration registers (full duplex, LEDs): they keep their values
//! - A boot ROM
//!
//! # References
//! - Realtek: RTL8029AS, Realtek PCI Full-Duplex Ethernet Controller with
//!   built-in SRAM, data sheet (1997)

use crate::ne2000::Ne2000;
use crate::net::MacAddress;
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{Master, PciDevice};

const REALTEK: u16 = 0x10EC;
const DEVICE: u16 = 0x8029;

/// The card, with the address `address` and no cable
pub fn card(address: MacAddress) -> Ne2000 {
    // "PC" for the remote byte count, and 8029h in the page of the
    // configuration
    Ne2000::new(address).with_chip_identity([0x50, 0x43], [0x29, 0x80])
}

/// The configuration space of the card as it is after a reset: no ports yet,
/// and interrupt pin A
pub fn pci_function() -> Function {
    let identity = Identity {
        vendor: REALTEK,
        device: DEVICE,
        // An Ethernet controller
        class: 0x02_0000,
        revision: 0,
    };
    let mut function = Function::new(identity).with_bar(0, Region::Io { size: 32 });
    // Medium speed of address decoding
    function.set(0x06, &[0x00, 0x02]);
    // The subsystem is the chip itself
    function.set(0x2C, &REALTEK.to_le_bytes());
    function.set(0x2E, &DEVICE.to_le_bytes());
    function.set(0x3D, &[1]);
    function
}

/// Whether two bytes at the port are one word: only the data port is that wide
fn is_word(offset: u32, length: usize) -> bool {
    length == 2 && (0x10..0x18).contains(&offset)
}

impl PciDevice for Ne2000 {
    fn read_ports(&mut self, _region: usize, offset: u32, data: &mut [u8]) {
        for (offset, part) in (offset..).step_by(2).zip(data.chunks_mut(2)) {
            if is_word(offset, part.len()) {
                part.copy_from_slice(&self.read_word(0x10).to_le_bytes());
            } else {
                for (port, byte) in (offset as u8..).zip(part) {
                    *byte = self.read(port);
                }
            }
        }
    }

    fn write_ports(&mut self, _region: usize, offset: u32, data: &[u8], _memory: Master) {
        for (offset, part) in (offset..).step_by(2).zip(data.chunks(2)) {
            if is_word(offset, part.len()) {
                self.write_word(0x10, u16::from_le_bytes([part[0], part[1]]));
            } else {
                for (port, byte) in (offset as u8..).zip(part) {
                    self.write(port, *byte);
                }
            }
        }
    }

    fn advance(&mut self, ns: u64, _memory: Master) {
        Ne2000::advance(self, ns);
    }

    fn interrupts(&self) -> u8 {
        self.irq() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_chip_names_itself() {
        let mut card = card(MacAddress([2, 0x48, 0x4D, 1, 2, 3]));
        assert_eq!([card.read(0x0A), card.read(0x0B)], [0x50, 0x43]);
        // Page 3
        card.write(0x00, 0xE1);
        assert_eq!([card.read(0x0E), card.read(0x0F)], [0x29, 0x80]);
        card.write(0x06, 0x40);
        assert_eq!(card.read(0x06), 0x40);
        // An NE2000 has nothing there
        let mut plain = Ne2000::new(MacAddress([2, 0x48, 0x4D, 1, 2, 3]));
        assert_eq!(plain.read(0x0A), 0xFF);
        plain.write(0x00, 0xE1);
        assert_eq!(plain.read(0x0E), 0xFF);
    }

    #[test]
    fn a_driver_for_pci_reads_the_address_in_bytes_from_words() {
        // As `ne2k-pci` of Linux: word mode first, then 32 single bytes
        let address = MacAddress([2, 0x48, 0x4D, 1, 2, 3]);
        let mut card = card(address);
        for (port, value) in [
            (0x00, 0x21),
            (0x0E, 0x49),
            (0x0A, 32),
            (0x0B, 0),
            (0x08, 0),
            (0x09, 0),
            (0x00, 0x0A),
        ] {
            card.write(port, value);
        }
        let read: Vec<u8> = (0..16).map(|_| card.read(0x10)).collect();
        assert_eq!(read[..6], address.0);
        assert_eq!(read[14..], [0x57, 0x57]);
    }

    #[test]
    fn accesses_of_any_width_reach_the_card() {
        let device = |card: &mut Ne2000, offset, width: usize| {
            let mut data = vec![0; width];
            PciDevice::read_ports(card, 0, offset, &mut data);
            data
        };
        let address = MacAddress([2, 0x48, 0x4D, 1, 2, 3]);
        let mut card = card(address);
        assert_eq!(device(&mut card, 0x0A, 2), [0x50, 0x43], "two registers");
        for (port, value) in [
            (0x00, 0x21),
            (0x0E, 0x49),
            (0x0A, 12),
            (0x0B, 0),
            (0x08, 0),
            (0x09, 0),
            (0x00, 0x0A),
        ] {
            PciDevice::write_ports(&mut card, 0, port, &[value], None);
        }
        // The words of the data port have each byte of the address twice.
        assert_eq!(device(&mut card, 0x10, 4), [2, 2, 0x48, 0x48]);
        assert_eq!(device(&mut card, 0x10, 2), [0x4D, 0x4D]);
        assert_eq!(PciDevice::interrupts(&card), 0);
        // The end of the remote DMA
        device(&mut card, 0x10, 4);
        device(&mut card, 0x10, 2);
        PciDevice::write_ports(&mut card, 0, 0x0F, &[0x40], None);
        assert_eq!(PciDevice::interrupts(&card), 1);
    }

    #[test]
    fn the_function_asks_for_32_ports_and_an_interrupt() {
        let mut function = pci_function();
        assert_eq!(function.read_dword(0x00), 0x8029_10EC);
        assert_eq!(function.read_dword(0x08) >> 8, 0x02_0000);
        for register in 0x10..0x14 {
            function.write(register, 0xFF);
        }
        assert_eq!(function.read_dword(0x10), 0xFFFF_FFE1);
        assert_eq!(function.read(0x3D), 1);
        assert_eq!(function.bar(0), None, "not turned on yet");
    }
}

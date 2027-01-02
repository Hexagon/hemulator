//! The ACPI tables of the machine types that have them, and the way to the registers
//! that they tell about
//!
//! The BIOS puts the tables at the end of the memory, in an area of 64 KB that the
//! memory map (INT 15h AX=E820h) marks, and a pointer to them in its ROM. The
//! description of the motherboard is in `acpi_dsdt.asl`; `acpi_dsdt.aml` and, for the
//! 440BX, `acpi_dsdt_440bx.aml` are compiled from it.
//!
//! There are no APIC tables: the interrupts are those of the two 8259.
//!
//! # References
//! - Intel, Microsoft, Toshiba: ACPI Specification, revision 1.0b, chapter 5

use crate::bus::{MouseType, PcBus, SoundCardType};
use crate::cpu::PcCpu;
use crate::machine::Hardware;

/// Memory that the BIOS keeps at the end
pub const RESERVED_KB: u32 = 64;
/// The last 4 KB of it, which the operating system has to leave alone
pub const NVS_SIZE: u32 = 0x1000;

/// Where the BIOS puts the registers of the PIIX4
pub const POWER_PORT: u16 = 0x4000;
/// The interrupt of the PIIX4 for ACPI, which cannot be changed
pub const SCI_IRQ: u8 = 9;

/// Values for port B2h: hand the registers to the operating system, or take them
/// back
pub const ENABLE: u8 = 0xA1;
pub const DISABLE: u8 = 0xA0;

const DSDT: &[u8] = include_bytes!("acpi_dsdt.aml");
const DSDT_440BX: &[u8] = include_bytes!("acpi_dsdt_440bx.aml");
const OEM: &[u8; 6] = b"HEMU  ";

/// Where the BIOS puts what is in memory that ends at `end`: the tables, and the FACS
fn addresses(end: u32) -> (u32, u32) {
    (end - RESERVED_KB * 1024, end - NVS_SIZE)
}

/// A table with its header
fn table(name: &[u8; 4], revision: u8, data: &[u8]) -> Vec<u8> {
    let mut table = name.to_vec();
    table.extend((36 + data.len() as u32).to_le_bytes());
    table.extend([revision, 0]);
    table.extend(OEM);
    table.extend(b"HEMUPC  ");
    table.extend(1u32.to_le_bytes());
    table.extend(b"HEMU");
    table.extend(1u32.to_le_bytes());
    table.extend(data);
    crate::bios_tables::set_checksum(&mut table, 9);
    table
}

/// What the interrupts of the PCI slots can be in the DSDT: IRQ 10 or 11, in a
/// descriptor that says so as a set of bits
const SLOT_IRQS: [u8; 4] = [0x23, 0x00, 0x0C, 0x18];

/// The DSDT, with the interrupts that the PCI slots can have: `pci_irqs`, a set
/// of bits, of which the table can name IRQ 10 and 11
pub(crate) fn description(hardware: &Hardware, pci_irqs: u16) -> Vec<u8> {
    let table = if hardware.is_440bx { DSDT_440BX } else { DSDT };
    let mut table = table.to_vec();
    let [_, high] = pci_irqs.to_le_bytes();
    if high & SLOT_IRQS[2] == SLOT_IRQS[2] {
        return table;
    }
    for at in 0..table.len() - SLOT_IRQS.len() {
        if table[at..at + SLOT_IRQS.len()] == SLOT_IRQS {
            table[at + 2] &= high;
        }
    }
    table[9] = 0;
    crate::bios_tables::set_checksum(&mut table, 9);
    table
}

/// The pointer to the tables, for the ROM
pub fn root_pointer(memory_end: u32) -> Vec<u8> {
    let mut pointer = b"RSD PTR \0".to_vec();
    pointer.extend(OEM);
    pointer.push(0);
    pointer.extend(addresses(memory_end).0.to_le_bytes());
    crate::bios_tables::set_checksum(&mut pointer, 8);
    pointer
}

/// The FADT: where the registers are, and which there are
fn fixed_table(facs: u32, dsdt: u32) -> Vec<u8> {
    let mut data = Vec::new();
    let port = POWER_PORT as u32;
    data.extend(facs.to_le_bytes());
    data.extend(dsdt.to_le_bytes());
    // Two 8259
    data.extend([0, 0]);
    data.extend((SCI_IRQ as u16).to_le_bytes());
    data.extend(0xB2u32.to_le_bytes());
    data.extend([ENABLE, DISABLE, 0, 0]);
    // Events, control, control 2, timer and general events, the first five in pairs
    for port in [port, 0, port + 4, 0, 0, port + 8, port + 0x0C, 0] {
        data.extend(port.to_le_bytes());
    }
    // The size of each
    data.extend([4, 2, 0, 4, 4, 0, 0, 0]);
    // No C2 and C3 (the times are too long), no slower clock
    data.extend([0xFF, 0xFF, 0xFF, 0xFF, 0, 0, 0, 0, 0, 0]);
    // The alarm has no day and month; the century is in the CMOS memory.
    data.extend([0, 0, 0x32, 0, 0, 0]);
    // WBINVD and HLT work, the power button is in the registers, and there is no
    // sleep button. The alarm of the clock cannot wake the machine.
    let flags = 1 << 0 | 1 << 2 | 1 << 5 | 1 << 6;
    data.extend((flags as u32).to_le_bytes());
    table(b"FACP", 1, &data)
}

impl PcBus {
    /// The motherboard tells the operating system about parts through these.
    fn board_inputs(&self) -> u32 {
        let has_mouse = self.mouse_type() == MouseType::Ps2;
        let has_sound = self.sound_card() == SoundCardType::SoundBlaster16;
        has_mouse as u32 | (has_sound as u32) << 1
    }

    /// Offset in the registers for power management, if they answer at the port
    fn power_register(&self, port: u16) -> Option<u16> {
        let offset = port.checked_sub(POWER_PORT)?;
        (self.hardware().acpi && offset < emu_core::piix4_power::PORTS).then_some(offset)
    }

    pub(crate) fn read_power(&mut self, port: u16) -> Option<u8> {
        let offset = self.power_register(port)?;
        Some(self.power.read(offset, self.board_inputs()))
    }

    pub(crate) fn hears_power_button(&self) -> bool {
        self.hardware().acpi && self.power.hears_power_button()
    }

    pub(crate) fn press_power_button(&mut self) {
        self.power.press_power_button();
        self.update_irq_lines();
    }

    /// Returns false if the port is another device
    pub(crate) fn write_power(&mut self, port: u16, v: u8) -> bool {
        let Some(offset) = self.power_register(port) else {
            return false;
        };
        self.power.write(offset, v);
        if self.power.is_off() {
            self.turn_off();
        }
        self.update_irq_lines();
        true
    }
}

impl PcBus {
    /// A program wrote a command to port B2h.
    pub(crate) fn acpi_command(&mut self) {
        let command = self.io_read(0xB2);
        if self.hardware().acpi && matches!(command, ENABLE | DISABLE) {
            self.power.set_enabled(command == ENABLE);
            self.update_irq_lines();
        }
    }
}

impl PcCpu {
    /// Put the tables in the memory.
    pub(crate) fn write_acpi_tables(&mut self) {
        if !self.cpu.memory.hardware().acpi {
            return;
        }
        let (tables, facs) = addresses(self.cpu.memory.memory_end());
        let description = description(self.cpu.memory.hardware(), self.cpu.memory.pci_irqs());
        // The root table comes first, with the address of the fixed one.
        let fixed = tables + 0x40;
        let dsdt = tables + 0x100;
        let mut firmware = b"FACS".to_vec();
        firmware.extend(64u32.to_le_bytes());
        firmware.resize(64, 0);
        // Address line 20 is still off, and some memory sizes put the tables where it
        // matters.
        let a20 = self.cpu.memory.xms.is_a20_enabled();
        self.cpu.memory.xms.set_a20_enabled(true);
        for (at, table) in [
            (tables, table(b"RSDT", 1, &fixed.to_le_bytes())),
            (fixed, fixed_table(facs, dsdt)),
            (dsdt, description),
            (facs, firmware),
        ] {
            for (address, byte) in (at..).zip(table) {
                self.mem_write(address, byte);
            }
        }
        self.cpu.memory.xms.set_a20_enabled(a20);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn tables_add_up_to_zero() {
        let sum = |table: &[u8]| table.iter().fold(0u8, |sum, b| sum.wrapping_add(*b));
        let fixed = fixed_table(0x0FFF_F000, 0x0FFF_0100);
        assert_eq!((fixed.len(), sum(&fixed)), (116, 0));
        for table in [DSDT, DSDT_440BX] {
            assert_eq!((sum(table), &table[..4]), (0, &b"DSDT"[..]));
            let size = u32::from_le_bytes(table[4..8].try_into().unwrap());
            assert_eq!(table.len(), size as usize);
            assert!(table.len() < 0x8000);
        }
        let pointer = root_pointer(0x0406_0000);
        assert_eq!((pointer.len(), sum(&pointer)), (20, 0));
        assert_eq!(pointer[16..], 0x0405_0000u32.to_le_bytes());
    }
}

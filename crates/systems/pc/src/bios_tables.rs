//! What systems from the late 1990s look for in the BIOS ROM
//!
//! - `$PIR`: which interrupts the slots of the PCI bus can have
//! - `_32_`: the BIOS32 service directory, which tells where the PCI BIOS is for
//!   programs in protected mode
//! - `_SM_`: SMBIOS, a description of the machine, not in the BIOS of a 486
//! - `RSD PTR `: where the ACPI tables are, see [`crate::acpi`]
//! - A ROM of the video adapter at C000h, which INT 10h goes through. X servers
//!   that use the VESA BIOS only call it there. Older machines have it too, with
//!   an EGA or later.
//!
//! The services themselves are in Rust. In real and virtual-8086 mode the CPU
//! gets there with a trap opcode; that cannot work in protected mode, where the
//! operating system chooses the segments. So the entries for protected mode write to
//! port B2h, which on real machines makes the chipset interrupt the CPU and run
//! the BIOS (system management mode). Here [`PcCpu::management_interrupt`] looks
//! at which entry it was.
//!
//! # References
//! - Microsoft PCI IRQ Routing Table Specification, version 1.0
//! - Phoenix, Standard BIOS 32-bit Service Directory Proposal, revision 0.4
//! - DMTF, System Management BIOS Reference Specification, version 2.1

use crate::cpu::PcCpu;
use crate::machine::Hardware;
use crate::memory_modules::{modules, LARGEST_MB, SLOTS};
use crate::pci::{places, Places, AGP_BUS};
use emu_core::cpu_8086::CpuModel;

const ROM: u32 = 0xF_0000;
const ROUTING_TABLE: usize = 0x8000;
const SERVICE_DIRECTORY: usize = 0x8100;
const SMBIOS_ENTRY: usize = 0x8120;
const ACPI_POINTER: usize = 0x8140;
const SMBIOS_TABLES: usize = 0x8200;

/// The entries for protected mode: `OUT B2h,AL` and a far return
const DIRECTORY_ENTRY: u16 = 0x9000;
const PCI_ENTRY: u16 = 0x9010;
pub const APM_ENTRY: u16 = 0x9020;
const ENTRY_CODE: [u8; 3] = [0xE6, 0xB2, 0xCB];

/// Segment of the ROM of the video adapter, and its size
pub const VIDEO_ROM_SEGMENT: u16 = 0xC000;
pub const VIDEO_ROM_SIZE: usize = 0x8000;
/// INT 10h in it
pub const VIDEO_ENTRY: u16 = 0x0100;

/// The ROM of the video adapter. The BIOS ROM has the functions; this jumps there.
/// With `for_interpreters`, programs can also interpret it, see [`crate::video_call`].
pub fn video_rom(video: crate::VideoAdapterType, for_interpreters: bool) -> Vec<u8> {
    let mut rom = vec![0; VIDEO_ROM_SIZE];
    // The signature, the size in units of 512 bytes, and the entry for the
    // self-test: a far return
    rom[..4].copy_from_slice(&[0x55, 0xAA, (VIDEO_ROM_SIZE / 512) as u8, 0xCB]);
    // Programs look for "IBM" here to tell a VGA from other adapters.
    rom[0x1E..0x30].copy_from_slice(b"IBM VGA Compatible");
    let service = crate::bios::service_stub(0x10);
    let code = if for_interpreters {
        crate::video_call::entry(service)
    } else {
        let [low, high] = service.to_le_bytes();
        vec![0xEA, low, high, 0x00, 0xF0]
    };
    let entry = VIDEO_ENTRY as usize;
    rom[entry..entry + code.len()].copy_from_slice(&code);
    if video == crate::VideoAdapterType::GeForce3 {
        crate::external_bios::write_pci_data(&mut rom, video);
        crate::geforce_bios::write_driver_tables(&mut rom);
    }
    if video == crate::VideoAdapterType::Voodoo3 {
        crate::external_bios::write_pci_data(&mut rom, video);
    }
    set_checksum(&mut rom, VIDEO_ROM_SIZE - 1);
    rom
}

/// Set the byte at `at` so that all of them add up to zero.
pub fn set_checksum(table: &mut [u8], at: usize) {
    table[at] = 0;
    let sum = table.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
    table[at] = sum.wrapping_neg();
}

/// Add the tables of the machine to its ROM of 64 KB.
/// `pci_irqs` are the interrupts that the PCI slots can have, as a set of bits.
/// `has_usb` tells whether there is a USB controller.
pub fn write(
    bios: &mut [u8],
    hardware: &Hardware,
    cpu: CpuModel,
    memory_kb: u32,
    pci_irqs: u16,
    has_usb: bool,
) {
    if !hardware.modern_bios {
        return;
    }
    for entry in [DIRECTORY_ENTRY, PCI_ENTRY, APM_ENTRY] {
        let entry = entry as usize;
        bios[entry..entry + ENTRY_CODE.len()].copy_from_slice(&ENTRY_CODE);
    }
    let mut put = |at: usize, table: &[u8]| {
        let place = &mut bios[at..at + table.len()];
        debug_assert!(place.iter().all(|byte| *byte == 0));
        place.copy_from_slice(table);
    };
    put(
        ROUTING_TABLE,
        &routing_table(pci_irqs, places(hardware), has_usb),
    );

    let mut directory = b"_32_".to_vec();
    directory.extend((ROM + DIRECTORY_ENTRY as u32).to_le_bytes());
    // Revision 0, one paragraph
    directory.extend([0, 1, 0, 0, 0, 0, 0, 0]);
    set_checksum(&mut directory, 10);
    put(SERVICE_DIRECTORY, &directory);
    if hardware.acpi {
        put(
            ACPI_POINTER,
            &crate::acpi::root_pointer(hardware.memory_end(memory_kb)),
        );
    }

    if !hardware.has_smbios() {
        return;
    }
    let (count, longest, tables) = smbios_tables(hardware, cpu, memory_kb);
    put(SMBIOS_TABLES, &tables);
    let mut entry = b"_SM_\0\x1F\x02\x01".to_vec();
    entry.extend(longest.to_le_bytes());
    entry.extend([0; 6]);
    let mut second = b"_DMI_\0".to_vec();
    second.extend((tables.len() as u16).to_le_bytes());
    second.extend((ROM + SMBIOS_TABLES as u32).to_le_bytes());
    second.extend(count.to_le_bytes());
    second.push(0x21);
    set_checksum(&mut second, 5);
    entry.extend(second);
    set_checksum(&mut entry, 4);
    put(SMBIOS_ENTRY, &entry);
}

/// The slots and the interrupts that the PIIX can give them, a set of bits
pub fn routing_entries(pci_irqs: u16, places: &Places, has_usb: bool) -> Vec<u8> {
    let mut table: Vec<u8> = places
        .irq_slots
        .iter()
        .enumerate()
        .flat_map(|(slot, device)| {
            let mut entry = vec![0, device << 3];
            for pin in 0..4 {
                // The pins are shifted by one from slot to slot, so that cards
                // which all use pin A get different interrupts.
                entry.push(places.irq_register(slot, pin));
                entry.extend(pci_irqs.to_le_bytes());
            }
            // The first is on the motherboard
            entry.extend([slot as u8, 0]);
            entry
        })
        .collect();
    if places.has_agp {
        // The slot on its own bus
        table.extend([AGP_BUS, 0]);
        for register in 0x60..0x64 {
            table.push(register);
            table.extend(pci_irqs.to_le_bytes());
        }
        table.extend([places.irq_slots.len() as u8, 0]);
    }
    if let Some(usb) = places.usb.filter(|_| has_usb) {
        // On the motherboard: the chip leads its own pins to the four lines.
        table.extend([0, usb & !7]);
        for register in 0x60..0x64 {
            table.push(register);
            table.extend(pci_irqs.to_le_bytes());
        }
        table.extend([0, 0]);
    }
    table
}

fn routing_table(pci_irqs: u16, places: &Places, has_usb: bool) -> Vec<u8> {
    let entries = routing_entries(pci_irqs, places, has_usb);
    let mut table = b"$PIR\x00\x01".to_vec();
    table.extend((32 + entries.len() as u16).to_le_bytes());
    // Bus and function of the interrupt router, no interrupts for PCI alone, and
    // the chip that it is compatible with
    table.extend([0, places.isa_bridge, 0, 0, 0x86, 0x80, 0x00, 0x70]);
    table.resize(32, 0);
    table.extend(entries);
    set_checksum(&mut table, 31);
    table
}

/// How many tables there are, the size of the longest, and the tables
fn smbios_tables(hardware: &Hardware, cpu: CpuModel, memory_kb: u32) -> (u16, u16, Vec<u8>) {
    const NAME: &str = "Hemulator";
    let version = env!("CARGO_PKG_VERSION");
    let (mut count, mut longest, mut tables) = (0u16, 0, Vec::new());
    let mut add = |kind: u8, data: &[u8], texts: &[&str]| {
        let start = tables.len();
        tables.extend([kind, data.len() as u8 + 4]);
        tables.extend(count.to_le_bytes());
        tables.extend(data);
        for text in texts {
            tables.extend(text.bytes().chain([0]));
        }
        if texts.is_empty() {
            tables.push(0);
        }
        tables.push(0);
        longest = longest.max((tables.len() - start) as u16);
        count += 1;
    };
    // BIOS: segment F000h, 64 KB, with PCI, APM, start from CD, a choice of what
    // to start, and extended disk functions
    let features = 1u64 << 7 | 1 << 10 | 1 << 15 | 1 << 16 | 1 << 19;
    let mut bios = vec![1, 2, 0x00, 0xF0, 3, 0];
    bios.extend(features.to_le_bytes());
    bios.push(0);
    add(0, &bios, &[NAME, version, "12/15/25"]);
    // System, with a number that says nothing, woken by the power switch
    let mut system = vec![1, 2, 0, 0];
    system.extend([0; 16]);
    system.push(6);
    add(1, &system, &[NAME, "PC"]);
    // Board and desktop case
    add(2, &[1, 2, 0, 0], &[NAME, "PC"]);
    add(3, &[1, 3, 0, 0, 0, 3, 3, 3, 3], &[NAME]);
    // Processor
    let mhz = (crate::PcSystem::cpu_speed_for_model(cpu) as u16).to_le_bytes();
    let pentium = cpu.supports_pentium_instructions();
    let p6 = cpu.supports_p6_instructions();
    let is_amd = cpu.supports_3dnow_instructions();
    let family = match pentium {
        _ if cpu.supports_sse_instructions() => 0x11,
        _ if p6 => 0x0D,
        _ if is_amd => 0x1B,
        true => 0x0B,
        false => 0x06,
    };
    let mut processor = vec![1, 3, family, 2];
    processor.extend([0; 8]);
    processor.extend([3, 0, 0, 0, mhz[0], mhz[1], mhz[0], mhz[1], 0x41]);
    // Slot 1, a ZIF socket or another one
    processor.push(match pentium {
        _ if p6 => 0x08,
        true => 0x04,
        false => 0x03,
    });
    processor.extend([0xFF; 6]);
    add(
        4,
        &processor,
        &["CPU", if is_amd { "AMD" } else { "Intel" }, cpu.name()],
    );
    // Memory: the board, its modules, and the addresses they are at. The motherboards
    // before the 440BX say that they have one slot, whatever is in it.
    let (slots, most_mb) = match hardware.is_440bx {
        true => (SLOTS, SLOTS as u32 * LARGEST_MB),
        false => (1, 128),
    };
    let mut array = vec![3, 3, 3];
    array.extend((most_mb * 1024).to_le_bytes());
    array.extend([0xFE, 0xFF, slots as u8, 0]);
    let array_handle = 5u16.to_le_bytes();
    add(16, &array, &[]);
    let modules = modules(memory_kb);
    for (slot, name) in ["DIMM 0", "DIMM 1", "DIMM 2", "DIMM 3"][..slots]
        .iter()
        .enumerate()
    {
        let mb = match hardware.is_440bx {
            true => modules.get(slot).map_or(0, |module| module.mb()),
            false => memory_kb.div_ceil(1024),
        };
        let mb = (mb as u16).to_le_bytes();
        let mut module = array_handle.to_vec();
        module.extend([0xFE, 0xFF, 64, 0, 64, 0, mb[0], mb[1], 5, 0, 1, 0, 2, 2, 0]);
        add(17, &module, &[name]);
    }
    let mut place = vec![0; 4];
    place.extend((memory_kb - 1).to_le_bytes());
    place.extend(array_handle);
    place.push(modules.len().clamp(1, slots) as u8);
    add(19, &place, &[]);
    add(32, &[0, 0, 0, 0, 0, 0, 0], &[]);
    add(127, &[], &[]);
    (count, longest, tables)
}

impl PcCpu {
    /// A program wrote to port B2h. If it was one of the entries in the ROM, do
    /// what it stands for. The far return after it keeps the registers and flags. ACPI
    /// has commands for other programs.
    pub(crate) fn management_interrupt(&mut self) {
        let next = self.cpu.debug_translate(self.cpu.code_linear_address());
        let at = next.and_then(|at| at.checked_sub(ROM + 2));
        match at.and_then(|at| u16::try_from(at).ok()) {
            Some(DIRECTORY_ENTRY) => self.find_service(),
            Some(PCI_ENTRY) => self.pci_bios(),
            Some(APM_ENTRY) => {
                self.apm_bios();
            }
            _ => {
                let command = self.cpu.memory.io_read(0xB2);
                if !self.video_rom_command(command) {
                    self.cpu.memory.acpi_command();
                }
            }
        }
    }

    /// The BIOS32 service directory: EAX = name of the service, BL = 0
    fn find_service(&mut self) {
        let status = match (self.cpu.bx as u8, self.cpu.ax) {
            (0, name) if name == u32::from_le_bytes(*b"$PCI") => {
                self.cpu.bx = ROM;
                self.cpu.cx = 0x1_0000;
                self.cpu.dx = PCI_ENTRY as u32;
                0x00
            }
            (0, _) => 0x80, // No such service
            _ => 0x81,      // No such function
        };
        self.cpu.ax = self.cpu.ax & !0xFF | status;
    }
}

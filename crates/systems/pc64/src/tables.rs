//! The ACPI tables of the machine, and the script for the firmware to load them
//!
//! References: ACPI specification 6.5, chapters 5, 6, 19 and 20; PCI Firmware
//! Specification 3.0, section 4.1.2.

use crate::board::*;
use emu_core::fw_cfg::{FwCfg, TableLoader, Zone};

const TABLES: &str = "etc/acpi/tables";
const FIRST: &str = "etc/acpi/rsdp";
const HEADER: usize = 36;

fn numbers<const N: usize>(values: [u32; N]) -> Vec<u8> {
    values.iter().flat_map(|v| v.to_le_bytes()).collect()
}

/// The length of a part of the machine language, with itself
fn with_length(content: &[u8]) -> Vec<u8> {
    let length = content.len();
    let mut all = match length {
        ..0x3F => vec![length as u8 + 1],
        _ => vec![0x40 | (length + 2) as u8 & 15, ((length + 2) >> 4) as u8],
    };
    all.extend(content);
    all
}

fn block(start: &[u8], content: &[&[u8]]) -> Vec<u8> {
    [start, &with_length(&content.concat())].concat()
}

/// Ports, interrupts and memory of a device (_CRS)
fn resources(parts: &[&[u8]]) -> Vec<u8> {
    let parts = [&parts.concat()[..], &[0x79, 0]].concat();
    let buffer = block(&[0x11], &[&[0x0A, parts.len() as u8], &parts]);
    [b"\x08_CRS", &buffer[..]].concat()
}

/// A device with the identifier "PNP" and four digits
fn device(name: &[u8; 4], id: u16, rest: &[&[u8]]) -> Vec<u8> {
    let id = [b"\x08_HID\x0C\x41\xD0", &id.to_be_bytes()[..]].concat();
    block(&[0x5B, 0x82], &[name, &id, &rest.concat()])
}

fn ports(first: u16, count: u8) -> Vec<u8> {
    let [low, high] = first.to_le_bytes();
    vec![0x47, 1, low, high, low, high, 1, count]
}

/// An edge on a line, for this device alone
fn line(number: u8) -> Vec<u8> {
    vec![0x89, 6, 0, 3, 1, number, 0, 0, 0]
}

/// The bus for PCI Express, and that nothing else uses the memory of its configuration
fn bus() -> Vec<u8> {
    // Bus 0, and the memory and the ports for devices
    let number = [0x88, 13, 0, 2, 0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0];
    let size = EXPRESS as u32 - DEVICES;
    let memory = numbers([0, DEVICES, EXPRESS as u32 - 1, 0, size]);
    let memory = [&[0x87, 23, 0, 0, 0x0C, 1], &memory[..]].concat();
    let [low, high] = DEVICE_PORTS.to_le_bytes();
    let [size_low, size_high] = (0u16.wrapping_sub(DEVICE_PORTS)).to_le_bytes();
    let io = [
        0x88, 13, 0, 1, 0x0C, 3, 0, 0, low, high, 0xFF, 0xFF, 0, 0, size_low, size_high,
    ];
    // PNP0A08, which is also PNP0A03
    let compatible = b"\x08_CID\x0C\x41\xD0\x0A\x03";
    let parts = resources(&[&number, &ports(0xCF8, 8), &io, &memory]);
    let bus = device(b"PCI0", 0x0A08, &[compatible, &parts]);
    let fixed = numbers([EXPRESS as u32, EXPRESS_SIZE as u32]);
    let fixed = [&[0x86, 9, 0, 1][..], &fixed].concat();
    let used = device(
        b"USED",
        0x0C02,
        &[&resources(&[&fixed, &ports(POWER, 0x80)])],
    );
    [bus, used].concat()
}

/// The description of the devices that the guest cannot find by itself
fn devices() -> Vec<u8> {
    let serial_port = device(
        b"COM1",
        0x0501,
        &[b"\x08_UID\x01", &resources(&[&ports(SERIAL, 8), &line(4)])],
    );
    let clock = device(b"RTC_", 0x0B00, &[&resources(&[&ports(0x70, 2), &line(8)])]);
    let board = block(&[0x10], &[b"\\_SB_", &bus(), &serial_port, &clock]);
    // How to turn it off: sleep type 0
    let off = block(b"\x08_S5_\x12", &[&[4, 0, 0, 0, 0]]);
    [board, off].concat()
}

/// The firmware puts in the checksums.
fn table(name: &[u8; 4], revision: u8, content: &[u8]) -> Vec<u8> {
    let mut table = name.to_vec();
    table.extend(((HEADER + content.len()) as u32).to_le_bytes());
    table.extend([revision, 0]);
    table.extend(b"HEMU  HEMULATE\x01\0\0\0HEMU\x01\0\0\0");
    table.extend(content);
    table
}

/// Fixed hardware. The addresses of the other two tables are offsets that the firmware
/// changes.
fn fixed(facs: u32, dsdt: u32) -> Vec<u8> {
    let mut content = vec![0; 276 - HEADER];
    let mut put =
        |at: usize, data: &[u8]| content[at - HEADER..][..data.len()].copy_from_slice(data);
    put(36, &numbers([facs, dsdt]));
    put(140, &numbers([dsdt, 0]));
    put(46, &[POWER_LINE, 0]);
    let port = |offset: u16| numbers([(POWER + offset).into()]);
    put(56, &port(0));
    put(64, &port(4));
    put(76, &port(8));
    // Lengths: events, control, timer
    put(88, &[4, 2, 0, 4]);
    // No states of rest but HLT
    put(96, &[0xFF, 0xFF, 0xFF, 0xFF]);
    // The clock has the century here.
    put(108, &[CENTURY]);
    // No VGA and no keyboard controller
    put(109, &[0x04, 0]);
    // WBINVD and HLT work, there is a power button but none for sleep, and a register
    // starts the machine over.
    put(112, &numbers([1 | 1 << 2 | 1 << 5 | 1 << 10]));
    put(116, &[1, 8, 0, 1]);
    put(120, &u64::from(RESET).to_le_bytes());
    put(128, &[RESET_VALUE]);
    // The same registers in the newer form, as Windows reads no other: where, its size in
    // bits and how much to read at a time (2: 16 bits, 3: 32 bits)
    let register = |offset: u16, bits: u8, access: u8| {
        let address = u64::from(POWER + offset).to_le_bytes();
        [&[1, bits, 0, access], &address[..]].concat()
    };
    put(148, &register(0, 32, 2));
    put(172, &register(4, 16, 2));
    put(208, &register(8, 32, 3));
    table(b"FACP", 5, &content)
}

fn interrupts(processors: u32) -> Vec<u8> {
    // There are also the two interrupt controllers of old PCs.
    let mut content = numbers([0xFEE0_0000, 1]);
    for id in 0..processors as u8 {
        content.extend([0, 8, id, id, 1, 0, 0, 0]);
    }
    content.extend([1, 12, 0, 0]);
    content.extend(numbers([IO_APIC as u32, 0]));
    // The timer is on line 2, and the interrupt of ACPI is level triggered.
    content.extend([2, 10, 0, 0, 2, 0, 0, 0, 0, 0]);
    content.extend([2, 10, 0, POWER_LINE, POWER_LINE, 0, 0, 0, 0x0D, 0]);
    table(b"APIC", 4, &content)
}

/// Where the configuration of PCI Express is
fn express() -> Vec<u8> {
    let mut content = numbers([0, 0, EXPRESS as u32, 0]);
    // Segment 0, and the first and the last bus
    content.extend([0, 0, 0, 0, 0, 0, 0, 0]);
    table(b"MCFG", 1, &content)
}

/// Give the firmware all tables, and the script to put them in the memory.
pub fn add_to(device: &mut FwCfg, processors: u32) {
    let mut all = Vec::new();
    let mut loader = TableLoader::default();
    loader.load(FIRST, 16, Zone::Low);
    loader.load(TABLES, 64, Zone::High);
    let add = |all: &mut Vec<u8>, data: &[u8]| {
        all.resize(all.len().next_multiple_of(64), 0);
        let at = all.len() as u32;
        all.extend(data);
        at
    };
    let mut facs = b"FACS\x40".to_vec();
    facs.resize(64, 0);
    let facs = add(&mut all, &facs);
    let dsdt = add(&mut all, &table(b"DSDT", 2, &devices()));
    let fixed = add(&mut all, &fixed(facs, dsdt));
    loader.pointer(TABLES, fixed + 36, 4, TABLES);
    loader.pointer(TABLES, fixed + 40, 4, TABLES);
    loader.pointer(TABLES, fixed + 140, 8, TABLES);
    let interrupts = add(&mut all, &interrupts(processors));
    let listed = [fixed, interrupts, add(&mut all, &express())];
    let content = listed.map(|at| u64::from(at).to_le_bytes()).concat();
    let list = add(&mut all, &table(b"XSDT", 1, &content));
    for i in 0..listed.len() as u32 {
        loader.pointer(TABLES, list + HEADER as u32 + 8 * i, 8, TABLES);
    }
    for at in [dsdt, list].into_iter().chain(listed) {
        let length: [u8; 4] = std::array::from_fn(|i| all[at as usize + 4 + i]);
        loader.checksum(TABLES, at + 9, at..at + u32::from_le_bytes(length));
    }

    let mut first = b"RSD PTR \0HEMU  \x02\0\0\0\0\x24\0\0\0".to_vec();
    first.extend(u64::from(list).to_le_bytes());
    first.resize(36, 0);
    loader.pointer(FIRST, 24, 8, TABLES);
    loader.checksum(FIRST, 8, 0..20);
    loader.checksum(FIRST, 32, 0..36);

    device.add_file(FIRST, first);
    device.add_file(TABLES, all);
    device.add_file("etc/table-loader", loader.into_script());
}

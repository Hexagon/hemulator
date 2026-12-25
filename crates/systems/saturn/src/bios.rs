//! Replacement for the BIOS, for when there is none
//!
//! It starts the program of a disc directly, and has the services that programs
//! call: interrupt handlers, interrupt mask, semaphores, clock change and files
//! in the backup memory. A program finds their addresses in a table at
//! 0x06000200, as with the real BIOS. Here they are opcodes in the ROM that the
//! CPU does not have, which come to [`call`].

use crate::backup::{Backup, BackupError, FileInfo, BLOCKS, BLOCK_SIZE, SIZE};
use crate::bus::Hardware;
use crate::smpc::{date_from_days, days_from_date};
use crate::ROM_SIZE;
use emu_core::cpu_sh2::{Sh2, Sh2Bus};

/// An opcode that the SH-2 does not have, for the services
const SERVICE: u16 = 0xFFFF;
/// Addresses of the services
const SERVICES: std::ops::Range<u32> = 0x200..0x500;
/// First program code on a disc, where the BIOS also puts it
const BOOT_ADDRESS: u32 = 0x0600_2000;
/// Its part after the system code, which it does not need here
const BOOT_START: u32 = 0x0600_2E00;
const BOOT_SECTORS: u32 = 16;

/// Variables of the BIOS
mod variable {
    /// Entry point and stack for the slave CPU
    pub const SLAVE_ENTRY: u32 = 0x0600_0250;
    pub const SLAVE_STACK: u32 = 0x0600_02AC;
    pub const CLOCK: u32 = 0x0600_0324;
    pub const INTERRUPT_MASK: u32 = 0x0600_0348;
    pub const BACKUP_SERVICES: u32 = 0x0600_0354;
    /// Handlers for the vectors of the SCU, from vector 0
    pub const HANDLERS: u32 = 0x0600_0900;
    pub const SEMAPHORES: u32 = 0x0600_0B00;
    /// What is blocked while an interrupt of the SCU is handled, for each of
    /// them: the status register, and a mask for the SCU
    pub const PRIORITIES: u32 = 0x0600_0980;
}

/// Code in the memory: return from an exception, stop, and return
const IGNORE: u32 = 0x0600_0600;
const STOP: u32 = 0x0600_0604;
const RETURN: u32 = 0x0600_0610;

/// Where an interrupt of the SCU goes, which calls the handler
const INTERRUPT_ENTRY: u32 = 0x400;
const INTERRUPT_EXIT: u32 = 0x480;
const VECTORS: [u32; 2] = [0x0600_0000, 0x0600_0400];

/// Errors of the backup services
mod backup_error {
    pub const NO_DEVICE: u32 = 1;
    pub const NOT_FORMATTED: u32 = 2;
    pub const FULL: u32 = 4;
    pub const NOT_FOUND: u32 = 5;
    pub const EXISTS: u32 = 6;
    pub const NO_MATCH: u32 = 7;
    pub const BROKEN: u32 = 8;
}

/// The ROM, with the services
pub fn rom() -> Vec<u8> {
    let mut rom = vec![0; ROM_SIZE];
    for addr in SERVICES.step_by(2) {
        rom[addr as usize..addr as usize + 2].copy_from_slice(&SERVICE.to_be_bytes());
    }
    rom
}

/// Start the program on the disc. Returns false if there is none.
pub fn boot(hw: &mut Hardware, cpu: &mut Sh2) -> bool {
    let Some(program) = load_program(hw) else {
        return false;
    };
    prepare_memory(hw);
    hw.cd.prepare_for_program();
    hw.vdp2.write_register(0, 0x8000);
    cpu.r = [0; 16];
    cpu.r[15] = program;
    cpu.set_sr(0);
    cpu.gbr = 0;
    cpu.vbr = VECTORS[0];
    cpu.pc = BOOT_START;
    true
}

/// Copy the first code and the first file. Returns the stack pointer.
fn load_program(hw: &mut Hardware) -> Option<u32> {
    let mut boot_code = Vec::new();
    let mut file = Vec::new();
    {
        let disc = hw.cd.disc()?;
        for lba in 0..BOOT_SECTORS {
            boot_code.extend(disc.read_data(lba).ok()?);
        }
        if !boot_code.starts_with(b"SEGA SEGASATURN") {
            return None;
        }
        use emu_core::optical::iso9660::Iso9660;
        if let Ok(volume) = Iso9660::open(disc) {
            let files = volume.read_dir(volume.root()).ok()?;
            if let Some(entry) = files.iter().find(|entry| !entry.is_dir) {
                file = volume.read(entry).ok()?;
            }
        }
    }
    let number = |at: usize| {
        u32::from_be_bytes([
            boot_code[at],
            boot_code[at + 1],
            boot_code[at + 2],
            boot_code[at + 3],
        ])
    };
    // The BIOS loads the whole file, also when the header has a size at 0xF4.
    let (stack, slave_stack, start) = (number(0xE8), number(0xEC), number(0xF0));
    write_bytes(hw, BOOT_ADDRESS, &boot_code);
    write_bytes(hw, start, &file);
    hw.write32(variable::SLAVE_STACK, slave_stack);
    Some(if stack == 0 { BOOT_ADDRESS } else { stack })
}

fn write_bytes(hw: &mut Hardware, addr: u32, data: &[u8]) {
    for (i, &byte) in data.iter().enumerate() {
        hw.write8(addr.wrapping_add(i as u32) & 0x07FF_FFFF, byte);
    }
}

fn prepare_memory(hw: &mut Hardware) {
    // RTE and its delay slot
    hw.write32(IGNORE, 0x002B_0009);
    // Block interrupts and stay here
    hw.write32(STOP, 0xE0F0_600C);
    hw.write32(STOP + 4, 0x400E_AFFE);
    hw.write32(STOP + 8, 0x0009_0009);
    // RTS and its delay slot
    hw.write32(RETURN, 0x000B_0009);
    for (is_slave, table) in VECTORS.into_iter().enumerate() {
        for vector in 0..0x80 {
            hw.write32(table + vector * 4, default_vector(is_slave != 0, vector));
        }
    }
    for i in 0x40..0x80 {
        hw.write32(variable::HANDLERS + i * 4, RETURN);
    }
    for service in [
        0x210, 0x26C, 0x274, 0x280, 0x29C, 0x2DC, 0x300, 0x304, 0x310, 0x314, 0x320, 0x330, 0x334,
        0x340, 0x344, 0x358,
    ] {
        hw.write32(0x0600_0000 + service, service);
    }
    for source in 0..32 {
        hw.write32(variable::PRIORITIES + source * 4, default_priority(source));
    }
    hw.write32(variable::CLOCK, 0);
    hw.write32(variable::INTERRUPT_MASK, u32::MAX);
    hw.write32(variable::BACKUP_SERVICES, 0);
}

fn default_vector(is_slave: bool, vector: u32) -> u32 {
    match vector {
        // Illegal instructions and address errors
        4 | 6 | 9 | 10 => STOP,
        0x40..=0x4D | 0x50..=0x5F if !is_slave => INTERRUPT_ENTRY + (vector - 0x40) * 4,
        _ => IGNORE,
    }
}

/// An interrupt blocks those that are not more important than itself.
fn default_priority(source: u32) -> u32 {
    match source {
        0..=7 => (0xF0 - source * 0x10) << 16 | 0xFFFF << source & 0xFFFF,
        8 => 0x0080_FF80,
        9..=19 => 0x0070_FE00,
        20..=23 => 0x0040_F000,
        _ => 0x0010_8000,
    }
}

/// The slave CPU starts at the address that the program has stored.
pub fn start_slave(hw: &mut Hardware, cpu: &mut Sh2) {
    cpu.pc = hw.read32(variable::SLAVE_ENTRY);
    let stack = hw.read32(variable::SLAVE_STACK);
    cpu.r[15] = if stack == 0 { 0x0600_1000 } else { stack };
    cpu.vbr = VECTORS[1];
    cpu.set_sr(0);
}

/// A service has been called. Returns false if the opcode is not one.
pub fn call(hw: &mut Hardware, cpu: &mut Sh2, opcode: u16) -> bool {
    let addr = cpu.pc.wrapping_sub(2) & 0x07FF_FFFF;
    if opcode != SERVICE || !SERVICES.contains(&addr) {
        return false;
    }
    match addr {
        INTERRUPT_ENTRY..INTERRUPT_EXIT => {
            enter_interrupt(hw, cpu, (addr - INTERRUPT_ENTRY) / 4);
            return true;
        }
        INTERRUPT_EXIT => {
            leave_interrupt(hw, cpu);
            return true;
        }
        _ => {}
    }
    cpu.cycles += 20;
    // Arguments, and the result
    let (a, b) = (cpu.r[4], cpu.r[5]);
    match addr {
        0x280 => {
            for i in 0..32 {
                let val = hw.read32(a.wrapping_add(i * 4));
                hw.write32(variable::PRIORITIES + i * 4, val);
            }
        }
        0x300 => {
            let handler = if b == 0 { RETURN } else { b };
            hw.write32(variable::HANDLERS + (a & 0x7F) * 4, handler);
        }
        0x304 => cpu.r[0] = hw.read32(variable::HANDLERS + (a & 0x7F) * 4),
        0x310 => {
            let handler = if b == 0 {
                default_vector(cpu.is_slave, a)
            } else {
                b
            };
            let vbr = cpu.vbr;
            cpu.store32(hw, vbr.wrapping_add(a * 4), handler);
        }
        0x314 => {
            let vbr = cpu.vbr;
            cpu.r[0] = cpu.load32(hw, vbr.wrapping_add(a * 4));
        }
        0x320 => {
            hw.write32(variable::CLOCK, a);
            hw.change_clock(a != 0);
            let mask = hw.read32(variable::INTERRUPT_MASK);
            hw.scu.write_register(0xA0, mask);
        }
        0x330 => {
            let semaphore = variable::SEMAPHORES + (a & 0xFF);
            let val = hw.read8(semaphore);
            cpu.r[0] = (val == 0) as u32;
            hw.write8(semaphore, val | 0x80);
        }
        0x334 => hw.write8(variable::SEMAPHORES + (a & 0xFF), 0),
        0x340 => set_mask(hw, cpu, a),
        0x344 => {
            let mask = hw.read32(variable::INTERRUPT_MASK) & a | b;
            if !cpu.is_slave {
                // Also forget requests
                hw.scu.write_register(0xA4, a as i16 as u32);
            }
            set_mask(hw, cpu, mask);
        }
        0x358 => {
            // The table of the backup services goes where the program wants it
            hw.write32(variable::BACKUP_SERVICES, b);
            for i in 0..12 {
                hw.write32(b + i * 4, 0x380 + i * 4);
            }
            // One device with one partition
            hw.write16(cpu.r[6], 1);
            hw.write16(cpu.r[6] + 2, 1);
            for i in 1..3 {
                hw.write32(cpu.r[6] + i * 4, 0);
            }
        }
        0x384..0x3B0 => cpu.r[0] = call_backup(hw, cpu, addr),
        // The CD services and others do nothing
        _ => {}
    }
    cpu.pc = cpu.pr;
    true
}

fn set_mask(hw: &mut Hardware, cpu: &mut Sh2, mask: u32) {
    hw.write32(variable::INTERRUPT_MASK, mask);
    if !cpu.is_slave {
        hw.scu.write_register(0xA0, mask);
        cpu.check_interrupts();
    }
}

// --- Interrupts ---

/// An interrupt of the SCU: save registers and call the handler, with the less
/// important interrupts masked.
fn enter_interrupt(hw: &mut Hardware, cpu: &mut Sh2, source: u32) {
    let mask = hw.read32(variable::INTERRUPT_MASK);
    let saved = [
        cpu.r[0], cpu.r[1], cpu.r[2], cpu.r[3], mask, cpu.r[4], cpu.r[5], cpu.r[6], cpu.r[7],
        cpu.pr, cpu.gbr,
    ];
    for val in saved {
        cpu.r[15] = cpu.r[15].wrapping_sub(4);
        let stack = cpu.r[15];
        cpu.store32(hw, stack, val);
    }
    let priority = hw.read32(variable::PRIORITIES + source * 4);
    let mask = mask | priority as i16 as u32;
    hw.write32(variable::INTERRUPT_MASK, mask);
    hw.scu.write_register(0xA0, mask);
    cpu.pr = INTERRUPT_EXIT;
    cpu.pc = hw.read32(variable::HANDLERS + (0x40 + source) * 4);
    cpu.set_sr(priority >> 16);
    cpu.cycles += 33;
}

fn leave_interrupt(hw: &mut Hardware, cpu: &mut Sh2) {
    let mut pop = || {
        let val = cpu.load32(hw, cpu.r[15]);
        cpu.r[15] = cpu.r[15].wrapping_add(4);
        val
    };
    let saved: [u32; 11] = std::array::from_fn(|_| pop());
    let (pc, sr) = (pop(), pop());
    let [gbr, pr, r7, r6, r5, r4, mask, r3, r2, r1, r0] = saved;
    cpu.r[..8].copy_from_slice(&[r0, r1, r2, r3, r4, r5, r6, r7]);
    cpu.gbr = gbr;
    cpu.pr = pr;
    hw.write32(variable::INTERRUPT_MASK, mask);
    hw.scu.write_register(0xA0, mask);
    cpu.pc = pc;
    cpu.set_sr(sr);
    cpu.cycles += 24;
}

// --- Backup memory ---

fn call_backup(hw: &mut Hardware, cpu: &mut Sh2, addr: u32) -> u32 {
    let [a, b, c, d] = [cpu.r[4], cpu.r[5], cpu.r[6], cpu.r[7]];
    // The date services have no device
    if addr < 0x3A4 && a != 0 {
        return backup_error::NO_DEVICE;
    }
    let result = match addr {
        // Select a partition
        0x384 => Ok(()),
        0x388 => {
            hw.backup.format();
            Ok(())
        }
        0x38C => {
            if !hw.backup.is_formatted() {
                return backup_error::NOT_FORMATTED;
            }
            let free = hw.backup.free_blocks();
            let free_bytes = (free * (BLOCK_SIZE - 6)).saturating_sub(30);
            let status = [
                SIZE as u32,
                BLOCKS as u32,
                BLOCK_SIZE as u32,
                free_bytes as u32,
                free as u32,
                (free / Backup::blocks_for(b)) as u32,
            ];
            for (i, val) in status.into_iter().enumerate() {
                hw.write32(c + i as u32 * 4, val);
            }
            Ok(())
        }
        0x390 => {
            let info = read_info(hw, b);
            let size = info.size.min(SIZE as u32);
            let data = read_bytes(hw, c, size as usize);
            hw.backup.write_file(&info, &data, d == 0)
        }
        0x394 => {
            let name = read_bytes(hw, b, 11);
            hw.backup
                .read_file(&name)
                .map(|data| write_bytes(hw, c, &data))
        }
        0x398 => {
            let name = read_bytes(hw, b, 11);
            hw.backup.delete_file(&name)
        }
        0x39C => {
            let prefix = read_bytes(hw, b, 11);
            let files = hw.backup.list(&prefix);
            for (i, info) in files.iter().take(c as usize).enumerate() {
                write_info(hw, d + i as u32 * 0x24, info);
            }
            let count = files.len() as i32;
            // Negative when they do not fit
            return if count > c as i32 { -count } else { count } as u32;
        }
        0x3A0 => {
            let name = read_bytes(hw, b, 11);
            match hw.backup.read_file(&name) {
                Ok(data) if data == read_bytes(hw, c, data.len()) => Ok(()),
                Ok(_) => return backup_error::NO_MATCH,
                Err(error) => Err(error),
            }
        }
        0x3A4 => {
            // Minutes to year, month, day, hour, minute and day of the week
            let days = a as i64 / 1440 + days_from_date(1980, 1, 1);
            let (year, month, day) = date_from_days(days);
            let weekday = (days + 4).rem_euclid(7);
            let time = a as i64 % 1440;
            let date = [year - 1980, month, day, time / 60, time % 60, weekday];
            write_bytes(hw, b, &date.map(|val| val as u8));
            Ok(())
        }
        0x3A8 => {
            let date = read_bytes(hw, a, 5);
            let [year, month, day, hour, minute] = std::array::from_fn(|i| date[i] as i64);
            let days = days_from_date(1980 + year, month, day) - days_from_date(1980, 1, 1);
            return (days * 1440 + hour * 60 + minute) as u32;
        }
        _ => Ok(()),
    };
    match result {
        Ok(()) => 0,
        Err(BackupError::NotFormatted) => backup_error::NOT_FORMATTED,
        Err(BackupError::Full) => backup_error::FULL,
        Err(BackupError::NotFound) => backup_error::NOT_FOUND,
        Err(BackupError::Exists) => backup_error::EXISTS,
        Err(BackupError::Broken) => backup_error::BROKEN,
    }
}

fn read_bytes(hw: &mut Hardware, addr: u32, count: usize) -> Vec<u8> {
    let addr = |i: usize| addr.wrapping_add(i as u32) & 0x07FF_FFFF;
    (0..count).map(|i| hw.read8(addr(i))).collect()
}

fn read_info(hw: &mut Hardware, addr: u32) -> FileInfo {
    let bytes = read_bytes(hw, addr, 0x20);
    let number =
        |at: usize| u32::from_be_bytes([bytes[at], bytes[at + 1], bytes[at + 2], bytes[at + 3]]);
    let mut info = FileInfo {
        language: bytes[23],
        date: number(24),
        size: number(28),
        ..Default::default()
    };
    info.name.copy_from_slice(&bytes[..11]);
    info.comment.copy_from_slice(&bytes[12..22]);
    info
}

fn write_info(hw: &mut Hardware, addr: u32, info: &FileInfo) {
    let mut bytes = [0; 0x24];
    bytes[..11].copy_from_slice(&info.name);
    bytes[12..22].copy_from_slice(&info.comment);
    bytes[23] = info.language;
    bytes[24..28].copy_from_slice(&info.date.to_be_bytes());
    bytes[28..32].copy_from_slice(&info.size.to_be_bytes());
    let blocks = Backup::blocks_for(info.size) as u16;
    bytes[32..34].copy_from_slice(&blocks.to_be_bytes());
    write_bytes(hw, addr, &bytes);
}

#[cfg(test)]
mod tests {
    use super::*;

    fn service(hw: &mut Hardware, cpu: &mut Sh2, addr: u32, arguments: [u32; 4]) -> u32 {
        cpu.r[4..8].copy_from_slice(&arguments);
        cpu.pc = addr + 2;
        assert!(call(hw, cpu, SERVICE));
        cpu.r[0]
    }

    #[test]
    fn program_sets_the_interrupt_priorities() {
        let mut hw = Hardware::new(0);
        let mut cpu = Sh2::new(false);
        prepare_memory(&mut hw);
        cpu.r[15] = 0x0600_2000;
        let table = 0x0601_0000;
        for source in 0..32 {
            hw.write32(table + source * 4, 0x00F0_FFFF);
        }
        hw.write32(table + 4, 0x0030_0002);
        service(&mut hw, &mut cpu, 0x280, [table, 0, 0, 0]);
        hw.write32(variable::INTERRUPT_MASK, 0);
        enter_interrupt(&mut hw, &mut cpu, 1);
        assert_eq!(cpu.sr & 0xF0, 0x30);
        assert_eq!(hw.read32(variable::INTERRUPT_MASK), 2);
        leave_interrupt(&mut hw, &mut cpu);
        assert_eq!(hw.read32(variable::INTERRUPT_MASK), 0);
    }

    #[test]
    fn backup_errors() {
        let mut hw = Hardware::new(0);
        let mut cpu = Sh2::new(false);
        let status = [0, 0, 0x0601_0000, 0];
        cpu.r[4..8].copy_from_slice(&[1, 0, 0x0601_0000, 0]);
        assert_eq!(
            call_backup(&mut hw, &mut cpu, 0x38C),
            backup_error::NO_DEVICE
        );
        cpu.r[4..8].copy_from_slice(&status);
        for i in 0..BLOCK_SIZE {
            hw.backup.write(i, 0);
        }
        assert_eq!(
            call_backup(&mut hw, &mut cpu, 0x38C),
            backup_error::NOT_FORMATTED
        );
        call_backup(&mut hw, &mut cpu, 0x388);
        assert_eq!(call_backup(&mut hw, &mut cpu, 0x38C), 0);
        assert_eq!(hw.read32(0x0601_0000), SIZE as u32);
    }

    /// Some discs have a smaller number in the header.
    #[test]
    fn whole_first_file_is_loaded() {
        let mut image = include_bytes!("../../../../test_roms/saturn/test.iso").to_vec();
        image[0xF4..0xF8].copy_from_slice(&16u32.to_be_bytes());
        let start = u32::from_be_bytes(image[0xF0..0xF4].try_into().unwrap());
        let disc = emu_core::optical::Disc::from_iso(Box::new(image)).unwrap();
        let mut hw = Hardware::new(0);
        hw.cd.set_disc(Some(disc));
        load_program(&mut hw).unwrap();
        let later = (16..1024).any(|i| hw.read8(start + i) != 0);
        assert!(later);
    }
}

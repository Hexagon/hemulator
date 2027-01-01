//! The Voodoo3 in the computer: its places on the bus, its interrupt, its BIOS and its
//! settings. What the chip does is tested in `emu_core::voodoo::avenger` and
//! `emu_core::vga::avenger`.

use crate::{MachineType, PcSystem, VideoAdapterType};
use emu_core::cpu_8086::{CpuModel, Memory8086};
use emu_core::pci::{CONFIG_ADDRESS, CONFIG_DATA};
use emu_core::state_check::check_save_state;
use emu_core::System;

const DISPLAY: u32 = 2 << 3;
const REGISTERS: u32 = 0xE400_0000;
const MEMORY: u32 = 0xE800_0000;
const PORTS: u16 = 0xD000;
/// The registers of the 2D engine
const BLITTER: u32 = REGISTERS + 0x10_0000;

fn machine() -> PcSystem {
    let (kind, cpu) = (MachineType::Pentium440Fx, CpuModel::IntelPentiumII);
    let mut pc = PcSystem::with_machine(kind, cpu, 16 * 1024, VideoAdapterType::Voodoo3);
    // Address line 20
    pc.cpu.bus_mut().io_write(0x92, 0x02);
    pc
}

fn config(pc: &mut PcSystem, register: u32) -> u32 {
    let bus = pc.cpu.bus_mut();
    bus.io_write_dword(CONFIG_ADDRESS, 0x8000_0000 | DISPLAY << 8 | register);
    bus.io_read_dword(CONFIG_DATA)
}

fn set_config(pc: &mut PcSystem, register: u32, v: u32) {
    config(pc, register);
    pc.cpu.bus_mut().io_write_dword(CONFIG_DATA, v);
}

fn write(pc: &mut PcSystem, address: u32, v: u32) {
    for (address, byte) in (address..).zip(v.to_le_bytes()) {
        pc.cpu.bus_mut().write(address, byte);
    }
}

fn read(pc: &PcSystem, address: u32) -> u32 {
    let bus = pc.cpu.bus();
    u32::from_le_bytes([0, 1, 2, 3].map(|i| bus.read(address + i)))
}

/// A video mode through the BIOS
fn set_mode(pc: &mut PcSystem, mode: u16) {
    pc.cpu.cpu.ax = 0x4F02;
    pc.cpu.cpu.bx = mode.into();
    assert!(pc.cpu.vga_int10h());
    assert_eq!(pc.cpu.cpu.ax, 0x4F);
}

#[test]
fn it_is_on_the_bus_with_its_registers_memory_and_ports() {
    let mut pc = machine();
    assert_eq!(config(&mut pc, 0), 0x0005_121A);
    assert_eq!(config(&mut pc, 8) >> 8, 0x03_0000);
    assert_eq!(config(&mut pc, 0x2C), 0x0036_121A);
    assert_eq!(config(&mut pc, 0x3C) & 0xFFFF, 0x010B);
    for (register, size) in [
        (0x10, 0xFE00_0000),
        (0x14, 0xFE00_0008),
        (0x18, 0xFFFF_FF01),
    ] {
        let place = config(&mut pc, register);
        set_config(&mut pc, register, !0);
        assert_eq!(config(&mut pc, register), size);
        set_config(&mut pc, register, place);
    }
    write(&mut pc, MEMORY + 0xFF_0000, 0x1234_5678);
    assert_eq!(read(&pc, MEMORY + 0xFF_0000), 0x1234_5678);
    // A register in the memory and at the ports, whole and in parts
    write(&mut pc, REGISTERS + 0x98, 0x0030_0400);
    let bus = pc.cpu.bus_mut();
    assert_eq!(bus.io_read_dword(PORTS + 0x98), 0x0030_0400);
    assert_eq!(bus.io_read(PORTS + 0x9A), 0x30);
    bus.io_write_dword(PORTS + 0x98, 0x0025_8320);
    assert_eq!(read(&pc, REGISTERS + 0x98), 0x0025_8320);
    // A port of the VGA in both places
    pc.cpu.bus_mut().io_write(PORTS + 0xC8, 9);
    assert_eq!(pc.cpu.bus_mut().io_read(0x3C8), 9);
    // The status in the configuration space is that of the chip.
    let status = read(&pc, REGISTERS + 0x20_0000);
    assert_eq!(config(&mut pc, 0x4C) & 0x3F, status & 0x3F);
    set_config(&mut pc, 4, 0);
    assert_eq!(read(&pc, MEMORY + 0xFF_0000), !0);
    assert_eq!(pc.cpu.bus_mut().io_read(PORTS + 0x98), 0xFF);
}

#[test]
fn the_bios_finds_the_ports_where_software_has_moved_them() {
    let mut pc = machine();
    set_config(&mut pc, 0x18, 0x6100);
    set_mode(&mut pc, 0x118);
    assert_eq!(pc.cpu.bus().resolution(), (1024, 768));
    let size = 768 << 12 | 1024;
    assert_eq!(pc.cpu.bus_mut().io_read_dword(0x6198), size);
    // What a monitor for V86 mode sees
    let op = crate::bios_io::IoOp::Out32(PORTS + 0x28, 0);
    let moved = op.with_card_at(pc.cpu.bus().voodoo3_port());
    assert_eq!(moved.port_access(), Some((0x6128, 4)));
}

#[test]
fn the_bios_leaves_the_address_of_the_ports_in_the_first_scratch_register() {
    let mut pc = machine();
    for (ports, expected) in [(PORTS, 0xD0), (0xC400, 0xC4)] {
        set_config(&mut pc, 0x18, ports.into());
        for mode in [3u16, 0x13] {
            pc.cpu.cpu.ax = mode.into();
            assert!(pc.cpu.vga_int10h());
            let bus = pc.cpu.bus_mut();
            bus.io_write(ports + 0xD4, 0x1C);
            assert_eq!(bus.io_read(ports + 0xD5), expected, "mode {mode:X}h");
        }
    }
}

#[test]
fn the_expansion_rom_is_that_of_the_card() {
    const ROM: u32 = 0xD000_0000;
    let mut pc = machine();
    set_config(&mut pc, 0x30, ROM | 1);
    let size = crate::external_bios::VIDEO_ROM_SIZE as u32;
    let bus = pc.cpu.bus();
    let rom: Vec<u8> = (ROM..ROM + size).map(|at| bus.read(at)).collect();
    assert_eq!(rom[..2], [0x55, 0xAA]);
    let data = u16::from_le_bytes([rom[0x18], rom[0x19]]) as usize;
    assert_eq!(&rom[data..data + 8], b"PCIR\x1A\x12\x05\x00");
    assert_eq!(rom.iter().fold(0u8, |sum, v| sum.wrapping_add(*v)), 0);
}

#[test]
fn its_retrace_interrupt_reaches_the_controller() {
    let mut pc = machine();
    set_mode(&mut pc, 0x118);
    let line = config(&mut pc, 0x3C) as u8;
    let held = |pc: &mut PcSystem| {
        let bus = pc.cpu.bus_mut();
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0) & 1 << (line - 8) != 0
    };
    let init = read(&pc, REGISTERS + 4);
    write(&mut pc, REGISTERS + 4, init | 1 << 18);
    write(&mut pc, BLITTER + 4, 1 << 2);
    assert!(!held(&mut pc));
    for _ in 0..20 {
        pc.cpu.bus_mut().tick(1_000_000, 1_000_000_000);
    }
    assert!(held(&mut pc));
    write(&mut pc, BLITTER, 0);
    assert!(!held(&mut pc));
}

/// A filled rectangle in the desktop of a mode of the BIOS
#[test]
fn the_engine_draws_on_the_desktop() {
    let mut pc = machine();
    set_mode(&mut pc, 0x118);
    for (register, value) in [
        // The destination, 1024 pixels of 32 bits, and all of it to be drawn in
        (0x10, 0),
        (0x14, 5 << 16 | 4096),
        (0x08, 0),
        (0x0C, 0x0FFF_0FFF),
        (0x64, 0x0011_2233),
        (0x68, 100 << 16 | 200),
        (0x6C, 50 << 16 | 40),
        // Fill with the foreground color, now
        (0x70, 0xCC << 24 | 1 << 8 | 5),
    ] {
        write(&mut pc, BLITTER + register, value);
    }
    assert_eq!(read(&pc, MEMORY + (50 * 1024 + 40) * 4), 0x11_2233);
    assert_eq!(read(&pc, MEMORY + (149 * 1024 + 239) * 4), 0x11_2233);
    assert_eq!(read(&pc, MEMORY + (150 * 1024 + 40) * 4), 0);
}

#[test]
fn another_3d_card_has_no_effect_beside_it() {
    let mut pc = machine();
    let card = |pc: &PcSystem| {
        let options = pc.machine_options();
        let option = options.into_iter().find(|o| o.id == "accelerator").unwrap();
        (option.value.clone(), option.unused)
    };
    pc.set_machine_option("video_mode", "SVGA").unwrap();
    pc.set_machine_option("accelerator", "Voodoo2").unwrap();
    assert_eq!(card(&pc).1, "");
    pc.set_machine_option("video_mode", "Voodoo3").unwrap();
    let (value, unused) = card(&pc);
    assert_eq!(value, crate::AcceleratorType::None.name());
    assert_ne!(unused, "");
    // As a project from a later version could have it
    pc.set_machine_option("accelerator", "Voodoo2").unwrap();
    assert_eq!(card(&pc).0, value);
}

#[test]
fn it_goes_on_the_same_from_a_save_state() {
    let mut pc = machine();
    set_mode(&mut pc, 0x118);
    write(&mut pc, MEMORY + 0x12_3450, 0xAABB_CCDD);
    let mut other = machine();
    check_save_state(&mut pc, &mut other, 2, |_, _| ()).unwrap();
    assert_eq!(read(&other, MEMORY + 0x12_3450), 0xAABB_CCDD);
    assert_eq!(other.cpu.bus().resolution(), (1024, 768));
}

//! The GeForce 3 in the computer: its places on the bus, its interrupt, and commands
//! that it gets from the RAM by itself. What the card does with them is tested in
//! `emu_core::vga::nv20`.

use crate::{MachineType, PcSystem, VideoAdapterType};
use emu_core::cpu_8086::{CpuModel, Memory8086};
use emu_core::pci::{CONFIG_ADDRESS, CONFIG_DATA};
use emu_core::state_check::check_save_state;
use emu_core::System;

const DISPLAY: u32 = 2 << 3;
const REGISTERS: u32 = 0xE400_0000;
const MEMORY: u32 = 0xE800_0000;
/// The push buffer, in extended memory
const COMMANDS: u32 = 0x20_0000;

fn machine() -> PcSystem {
    let (kind, cpu) = (MachineType::Pentium440Fx, CpuModel::IntelPentiumII);
    let mut pc = PcSystem::with_machine(kind, cpu, 16 * 1024, VideoAdapterType::GeForce3);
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

fn register(pc: &mut PcSystem, register: u32, v: u32) {
    write(pc, REGISTERS + register, v);
}

/// Let channel 0 get its commands from [`COMMANDS`]
fn open_channel(pc: &mut PcSystem) {
    const CONTEXT: u32 = 0x1_8000;
    let instance = |pc: &mut PcSystem, at: u32, v: u32| register(pc, 0x70_0000 + at, v);
    // An object for all of the RAM
    for (i, v) in [0x0002_3002, 0x00FF_FFFF, 2, 2].into_iter().enumerate() {
        instance(pc, 0x2_0000 + i as u32 * 4, v);
    }
    instance(pc, CONTEXT, COMMANDS);
    instance(pc, CONTEXT + 4, COMMANDS);
    instance(pc, CONTEXT + 0xC, 0x2000);
    for (at, v) in [
        (0x2210, 3 << 16 | 0x100),
        (0x2214, 1 << 16 | CONTEXT >> 8),
        (0x2504, 1),
        (0x3200, 1),
        (0x3220, 1),
        (0x3250, 1),
        (0x2500, 1),
    ] {
        register(pc, at, v);
    }
}

#[test]
fn debug_dump_exposes_geforce_device_state() {
    use emu_core::debug::Debugger;

    let mut pc = machine();
    register(&mut pc, 0x60_0800, 0x1000);
    let summary = pc.device_debug_summary().unwrap();
    assert!(summary.contains("GeForce 3 (NV20)"));
    assert!(summary.contains("PCRTC_START: 0x00001000"));
    assert!(PcSystem::new().device_debug_summary().is_none());
}

#[test]
fn it_is_on_the_bus_with_its_registers_and_memory() {
    let mut pc = machine();
    assert_eq!(config(&mut pc, 0), 0x0200_10DE);
    assert_eq!(config(&mut pc, 8), 0x0300_00A3);
    assert_eq!(config(&mut pc, 0x3C) & 0xFFFF, 0x010B);
    set_config(&mut pc, 0x10, !0);
    set_config(&mut pc, 0x14, !0);
    assert_eq!(config(&mut pc, 0x10), 0xFF00_0000);
    assert_eq!(config(&mut pc, 0x14), 0xFC00_0008);
    set_config(&mut pc, 0x10, 0xD000_0000);
    set_config(&mut pc, 0x14, MEMORY);
    assert_eq!(read(&pc, 0xD000_0000), 0x0200_00A3);
    assert_eq!(read(&pc, REGISTERS), !0);
    // The configuration space is in the registers too.
    assert_eq!(read(&pc, 0xD000_1810), 0xD000_0000);
    // The ROM, and its tables for drivers in the copy for programs
    assert_eq!(read(&pc, 0xD030_0000) & 0xFFFF, 0xAA55);
    for rom in [0xD030_0000, 0xC_0000] {
        let bytes: Vec<u8> = (rom..rom + 0x8000)
            .map(|at| pc.cpu.bus().read(at))
            .collect();
        assert!(bytes.windows(5).any(|bytes| bytes == b"\xFF\x7FNV\0"));
        assert_eq!(bytes.iter().fold(0u8, |sum, v| sum.wrapping_add(*v)), 0);
    }
    write(&mut pc, MEMORY + 0x3FF_0000, 0x1234_5678);
    assert_eq!(read(&pc, MEMORY + 0x3FF_0000), 0x1234_5678);
    set_config(&mut pc, 4, 0);
    assert_eq!(read(&pc, MEMORY + 0x3FF_0000), !0);
}

#[test]
fn the_expansion_rom_is_available_with_the_built_in_bios() {
    const ROM: u32 = 0xD000_0000;
    let mut pc = machine();
    let size = crate::external_bios::VIDEO_ROM_SIZE as u32;
    assert_eq!(config(&mut pc, 0x30), 0);
    set_config(&mut pc, 0x30, !0);
    assert_eq!(config(&mut pc, 0x30), !(size - 1) | 1);
    set_config(&mut pc, 0x30, ROM | 1);
    let bus = pc.cpu.bus();
    let rom: Vec<u8> = (ROM..ROM + size).map(|at| bus.read(at)).collect();
    let prom: Vec<u8> = (REGISTERS + 0x30_0000..REGISTERS + 0x30_0000 + size)
        .map(|at| bus.read(at))
        .collect();
    assert_eq!(rom, prom);
    assert_eq!(rom[..2], [0x55, 0xAA]);
    let data = u16::from_le_bytes([rom[0x18], rom[0x19]]) as usize;
    assert_eq!(&rom[data..data + 8], b"PCIR\xDE\x10\x00\x02");
    assert_eq!(rom.iter().fold(0u8, |sum, v| sum.wrapping_add(*v)), 0);
    assert_eq!(pc.cpu.bus().read(ROM + size), 0xFF);

    // Writes do not change the ROM. Both address decoding enables are required.
    write(&mut pc, ROM, 0);
    assert_eq!(pc.cpu.bus().read(ROM), 0x55);
    set_config(&mut pc, 4, 0x0005);
    assert_eq!(pc.cpu.bus().read(ROM), 0xFF);
    set_config(&mut pc, 4, 0x0007);
    assert_eq!(pc.cpu.bus().read(ROM), 0x55);
    set_config(&mut pc, 0x30, ROM);
    assert_eq!(pc.cpu.bus().read(ROM), 0xFF);
    set_config(&mut pc, 0x30, ROM + size + 1);
    assert_eq!(pc.cpu.bus().read(ROM), 0xFF);
    assert_eq!(pc.cpu.bus().read(ROM + size), 0x55);
}

#[test]
fn it_gets_commands_from_the_ram_if_it_may() {
    let mut pc = machine();
    open_channel(&mut pc);
    // Set the reference counter
    write(&mut pc, COMMANDS, 1 << 18 | 0x50);
    write(&mut pc, COMMANDS + 4, 42);
    set_config(&mut pc, 4, 0x0003);
    register(&mut pc, 0x80_0040, COMMANDS + 8);
    assert_ne!(read(&pc, REGISTERS + 0x80_0048), 42);

    let mut pc = machine();
    open_channel(&mut pc);
    write(&mut pc, COMMANDS, 1 << 18 | 0x50);
    write(&mut pc, COMMANDS + 4, 42);
    register(&mut pc, 0x80_0040, COMMANDS + 8);
    assert_eq!(read(&pc, REGISTERS + 0x80_0048), 42);
}

#[test]
fn its_interrupt_is_on_the_line_of_the_slot() {
    let mut pc = machine();
    let line = config(&mut pc, 0x3C) as u8;
    let held = |pc: &mut PcSystem| {
        let bus = pc.cpu.bus_mut();
        bus.update_irq_lines();
        // The request register of the second controller
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0) & 1 << (line - 8) != 0
    };
    assert!(!held(&mut pc));
    // One that software asks for
    register(&mut pc, 0x140, 2);
    register(&mut pc, 0x100, 1 << 31);
    assert!(held(&mut pc));
    register(&mut pc, 0x100, 0);
    assert!(!held(&mut pc));
}

#[test]
fn it_goes_on_the_same_from_a_save_state() {
    let new = || {
        let mut pc = machine();
        open_channel(&mut pc);
        pc
    };
    let mut pc = new();
    write(&mut pc, MEMORY + 0x123_4560, 0xAABB_CCDD);
    set_config(&mut pc, 0x30, 0xD000_0001);
    let mut other = new();
    let sound = |pc: &mut PcSystem, _| pc.get_audio_samples(735);
    check_save_state(&mut pc, &mut other, 2, sound).unwrap();
    assert_eq!(read(&other, MEMORY + 0x123_4560), 0xAABB_CCDD);
    assert_eq!(read(&other, REGISTERS + 0x30_0000) & 0xFFFF, 0xAA55);
    assert_eq!(read(&other, 0xD000_0000) & 0xFFFF, 0xAA55);
}

/// Versions before this card did not save where the adapter is.
#[test]
fn an_older_state_of_the_svga_adapter_keeps_its_linear_memory() {
    let new = || {
        let cpu = CpuModel::IntelPentiumMMX;
        PcSystem::with_machine(
            MachineType::PciPentium,
            cpu,
            16 * 1024,
            VideoAdapterType::Svga,
        )
    };
    let mut pc = new();
    let address = pc.cpu.bus().linear_display().unwrap();
    pc.cpu.bus_mut().display_address = None;
    let state = pc.save_state();
    let mut other = new();
    other.load_state(&state).unwrap();
    assert_eq!(other.cpu.bus().linear_display(), Some(address));
}

/// The 440BX has more memory than the others, and an aperture of its own. The card is
/// in a slot of the first bus.
#[test]
fn it_fits_on_the_440bx_with_1_gb() {
    let mut pc = PcSystem::with_machine(
        MachineType::Pentium440Bx,
        CpuModel::IntelPentiumIII,
        1 << 20,
        VideoAdapterType::GeForce3,
    );
    let display = 0x8000_0000 | (8 << 3) << 8;
    let bus = pc.cpu.bus_mut();
    bus.io_write(0x92, 0x02);
    let [id, registers, memory] = [0, 0x10, 0x14].map(|register| {
        bus.io_write_dword(CONFIG_ADDRESS, display | register);
        bus.io_read_dword(CONFIG_DATA)
    });
    assert_eq!(id, 0x0200_10DE);
    assert_eq!([registers, memory], [REGISTERS, MEMORY | 8]);
    assert_eq!(read(&pc, REGISTERS), 0x0200_00A3);
    // The last bytes of both memories
    write(&mut pc, 0x3FFF_FFFC, 0x1234_5678);
    write(&mut pc, MEMORY + 0x3FF_FFFC, 0x9ABC_DEF0);
    assert_eq!(read(&pc, 0x3FFF_FFFC), 0x1234_5678);
    assert_eq!(read(&pc, MEMORY + 0x3FF_FFFC), 0x9ABC_DEF0);

    open_channel(&mut pc);
    write(&mut pc, COMMANDS, 1 << 18 | 0x50);
    write(&mut pc, COMMANDS + 4, 42);
    register(&mut pc, 0x80_0040, COMMANDS + 8);
    assert_eq!(read(&pc, REGISTERS + 0x80_0048), 42);
}

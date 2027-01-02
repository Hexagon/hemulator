use super::*;
use crate::bios_tables::{video_rom, VIDEO_ENTRY, VIDEO_ROM_SEGMENT};
use crate::bus::VideoAdapterType;
use crate::{MachineType, PcSystem};
use emu_core::cpu_8086::{Cpu8086, CpuModel, CpuState, Memory8086};
use emu_core::System;

/// What an interpreter in the kernel has: a memory of its own, and the ports of the machine
struct Interpreter {
    memory: Vec<u8>,
    machine: PcSystem,
}

impl Memory8086 for Interpreter {
    fn read(&self, address: u32) -> u8 {
        self.memory[address as usize & 0xF_FFFF]
    }

    fn write(&mut self, address: u32, value: u8) {
        self.memory[address as usize & 0xF_FFFF] = value;
    }

    fn io_read(&mut self, port: u16) -> u8 {
        self.machine.cpu.bus_mut().io_read(port)
    }

    fn io_write(&mut self, port: u16, value: u8) {
        self.machine.cpu.bus_mut().io_write(port, value);
        if self.machine.cpu.bus_mut().take_management_request() {
            self.machine.cpu.management_interrupt();
        }
    }
}

const BUFFER: u16 = 0x2000;
const STACK: u16 = 0x3000;
const AFTER: u16 = 0x1234;

fn machine() -> PcSystem {
    let (kind, cpu) = (MachineType::Pentium440Bx, CpuModel::IntelPentiumIII);
    let mut machine = PcSystem::with_machine(kind, cpu, 65_536, VideoAdapterType::Svga);
    for _ in 0..60 {
        machine.step_frame().unwrap();
    }
    machine
}

fn set_mode(machine: &mut PcSystem, cr0: u32, flags: u32) {
    let processor = &mut machine.cpu.cpu;
    let state = processor.state();
    processor.set_state(&CpuState {
        cr0,
        flags,
        ..state
    });
}

fn interpreter() -> Cpu8086<Interpreter> {
    let mut machine = machine();
    // The mode that the kernel runs in
    set_mode(&mut machine, 1, 0);
    let mut memory = vec![0; 0x10_0000];
    let rom = video_rom(VideoAdapterType::Svga, true);
    memory[(VIDEO_ROM_SEGMENT as usize) << 4..][..rom.len()].copy_from_slice(&rom);
    Cpu8086::with_model(Interpreter { memory, machine }, CpuModel::Intel8086)
}

/// INT 10h with AX, BX, CX, DX and the buffer at ES:DI
fn call(cpu: &mut Cpu8086<Interpreter>, registers: [u32; 4]) -> u16 {
    [cpu.ax, cpu.bx, cpu.cx, cpu.dx] = registers;
    (cpu.es, cpu.di, cpu.ds, cpu.si, cpu.bp) = (BUFFER, 0x10, 0x1111, 0x2222, 0x3333);
    (cpu.ss, cpu.sp) = (STACK, 0x1000 - 6);
    for (i, word) in [AFTER, 0x0500, 0x0602].into_iter().enumerate() {
        let at = ((STACK as u32) << 4) + 0x1000 - 6 + i as u32 * 2;
        let [low, high] = u16::to_le_bytes(word);
        cpu.memory.write(at, low);
        cpu.memory.write(at + 1, high);
    }
    (cpu.cs, cpu.ip) = (VIDEO_ROM_SEGMENT, VIDEO_ENTRY as u32);
    for _ in 0..20_000 {
        cpu.step();
        if (cpu.cs, cpu.ip) == (0x0500, AFTER as u32) {
            assert_eq!(cpu.sp, 0x1000);
            assert_eq!(cpu.flags & 0x0FFF, 0x0602);
            assert_eq!((cpu.ds, cpu.si, cpu.bp), (0x1111, 0x2222, 0x3333));
            assert_eq!((cpu.es, cpu.di), (BUFFER, 0x10));
            return cpu.ax as u16;
        }
    }
    panic!("it does not return, at {:04X}:{:04X}", cpu.cs, cpu.ip);
}

fn buffer(cpu: &Cpu8086<Interpreter>, at: usize, size: usize) -> &[u8] {
    &cpu.memory.memory[((BUFFER as usize) << 4) + 0x10 + at..][..size]
}

#[test]
fn an_interpreter_can_set_modes_and_read_about_them() {
    let mut cpu = interpreter();
    let scratch = (SCRATCH_SEGMENT as u32) << 4;
    cpu.memory.machine.cpu.mem_write(scratch, 0xA7);

    assert_eq!(call(&mut cpu, [0x4F00, 0, 0, 0]), 0x004F);
    assert_eq!(buffer(&cpu, 0, 6), b"VESA\x00\x02");
    assert_eq!(buffer(&cpu, 0x14, 4), [0; 4], "the short form");
    let at = ((BUFFER as usize) << 4) + 0x10;
    cpu.memory.memory[at + 300] = 0x77;
    call(&mut cpu, [0x4F00, 0, 0, 0]);
    assert_eq!(buffer(&cpu, 300, 1), [0x77]);
    cpu.memory.memory[at..at + 4].copy_from_slice(b"VBE2");
    assert_eq!(call(&mut cpu, [0x4F00, 0, 0, 0]), 0x004F);
    assert_eq!(buffer(&cpu, 0x14, 2), [0x00, 0x01]);
    assert_eq!(buffer(&cpu, 300, 1), [0]);

    assert_eq!(call(&mut cpu, [0x4F01, 0, 0x117, 0]), 0x004F);
    assert_eq!(buffer(&cpu, 0x12, 4), [0x00, 0x04, 0x00, 0x03]);
    assert_eq!(call(&mut cpu, [0x4F02, 0x4117, 0, 0]), 0x004F);
    assert_eq!(call(&mut cpu, [0x4F03, 0, 0, 0]), 0x004F);
    assert_eq!(cpu.bx, 0x117);

    // A mode that there is not leaves the buffer as it is.
    cpu.memory.memory[at] = 0x55;
    assert_ne!(call(&mut cpu, [0x4F01, 0, 0x1FF, 0]), 0x004F);
    assert_eq!(buffer(&cpu, 0, 1), [0x55]);

    let pc = &mut cpu.memory.machine;
    let picture = pc.step_frame().unwrap();
    assert_eq!((picture.width, picture.height), (1024, 768));
    assert_eq!(pc.cpu.mem_read(scratch), 0xA7, "the memory is as it was");
}

#[test]
fn an_interpreter_can_set_the_palette() {
    let mut cpu = interpreter();
    call(&mut cpu, [0x13, 0, 0, 0]);
    let at = ((BUFFER as usize) << 4) + 0x40;
    cpu.memory.memory[at..at + 6].copy_from_slice(&[1, 2, 3, 61, 62, 63]);
    call(&mut cpu, [0x1012, 7, 2, 0x40]);
    assert_eq!(cpu.dx, 0x40);
    call(&mut cpu, [0x1017, 7, 2, 0x80]);
    assert_eq!(buffer(&cpu, 0x70, 6), [1, 2, 3, 61, 62, 63]);
    call(&mut cpu, [0x1015, 8, 0, 0]);
    assert_eq!((cpu.dx >> 8, cpu.cx), (61, 62 << 8 | 63));
}

/// DOS, and programs in virtual-8086 mode, go on with the services of the BIOS.
#[test]
fn the_others_take_the_short_way() {
    let mut cpu = interpreter();
    for is_v86 in [false, true] {
        set_mode(
            &mut cpu.memory.machine,
            is_v86 as u32,
            (is_v86 as u32) << 17,
        );
        // What an earlier call leaves
        cpu.memory.io_write(0xB3, INTERPRETER);
        cpu.ax = 0x0E41;
        (cpu.ss, cpu.sp) = (STACK, 0x1000);
        (cpu.cs, cpu.ip) = (VIDEO_ROM_SEGMENT, VIDEO_ENTRY as u32);
        for _ in 0..10 {
            cpu.step();
        }
        let service = crate::bios::service_stub(0x10) as u32;
        assert_eq!((cpu.cs, cpu.ip), (0xF000, service), "{is_v86}");
        assert_eq!((cpu.ax, cpu.sp), (0x0E41, 0x1000));
    }
}

#[test]
fn states_from_before_the_entry_go_on() {
    let mut older = machine();
    let rom = video_rom(VideoAdapterType::Svga, false);
    let start = older.cpu.bus().rom.len() - 0x4_0000;
    older.cpu.bus_mut().rom[start..start + rom.len()].copy_from_slice(&rom);
    let state = older.save_state();
    machine().load_state(&state).unwrap();
}

//! Sound and controls of the whole console. The picture is `smoke_graphics` in `lib.rs`.

use crate::bus::buttons;
use crate::ColecoVisionSystem;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::cpu_z80::MemoryZ80;
use emu_core::sound_check::assert_tone;
use emu_core::System;

/// Plays 440 Hz and keeps the port of controller 1 at $6000
#[rustfmt::skip]
const PROGRAM: [u8; 22] = [
    0xF3,             // DI
    0x3E, 0x8E, 0xD3, 0xFF, // period $0FE for channel 0
    0x3E, 0x0F, 0xD3, 0xFF,
    0x3E, 0x90, 0xD3, 0xFF, // full volume
    0xD3, 0xC0,       // read the joystick, not the keypad
    // loop:
    0xDB, 0xFC,       // IN A,($FC)
    0x32, 0x00, 0x60, // LD ($6000),A
    0x18, 0xF9,       // JR loop
];

fn system() -> ColecoVisionSystem {
    let mut bios = vec![0; 0x2000];
    bios[..3].copy_from_slice(&[0xC3, 0x00, 0x80]); // JP $8000
    let mut cartridge = vec![0; 0x8000];
    cartridge[..PROGRAM.len()].copy_from_slice(&PROGRAM);
    let mut system = ColecoVisionSystem::new();
    system.load_bios(bios);
    system.load_cartridge(cartridge);
    system
}

#[test]
fn smoke_sound() {
    let mut system = system();
    let mut samples = Vec::new();
    for _ in 0..30 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    // 3579545 / 32 / $FE, after the start
    assert_tone(&samples[10 * 735..], 1, 44_100, 440.4);
}

#[test]
fn super_game_module() {
    let mut system = system();
    system.step_frame().unwrap();
    let memory = &mut system.cpu.memory;
    // Nothing is there before the program turns it on
    memory.write(0x2000, 0x12);
    assert_eq!(memory.read(0x2000), 0xFF);
    memory.io_write(0x53, 1);
    for (addr, value) in [(0x2000, 0x12), (0x6000, 0x34), (0x6400, 0x56)] {
        memory.write(addr, value);
    }
    let read = |memory: &mut crate::bus::ColecoVisionMemory| {
        [0x2000, 0x6000, 0x6400].map(|addr| memory.read(addr))
    };
    assert_eq!(read(memory), [0x12, 0x34, 0x56]);
    assert_eq!(memory.read(0), 0xC3, "the BIOS");
    memory.io_write(0x7F, 0x0D);
    memory.write(0, 0x99);
    assert_eq!(memory.read(0), 0x99);
    memory.io_write(0x7F, 0x0F);
    assert_eq!(memory.read(0), 0xC3);

    // Silence from the console's chip, and 440 Hz from the module
    memory.io_write(0xFF, 0x9F);
    for (register, value) in [(0, 0xFE), (1, 0), (7, 0x3E), (8, 0x0F)] {
        memory.io_write(0x50, register);
        memory.io_write(0x51, value);
    }
    memory.io_write(0x50, 7);
    assert_eq!(memory.io_read(0x52), 0x3E);
    let state = system.save_state();
    let mut other = self::system();
    other.load_state(&state).unwrap();
    assert_eq!(read(&mut other.cpu.memory), [0x12, 0x34, 0x56]);

    let mut samples = Vec::new();
    for _ in 0..30 {
        system.step_frame().unwrap();
        samples.extend(system.get_audio_samples(735));
    }
    assert_tone(&samples[10 * 735..], 1, 44_100, 440.4);
    system.reset();
    assert_ne!(system.cpu.memory.read(0x2000), 0x12);
}

#[test]
fn smoke_controls() {
    let mut system = system();
    // Lines of the port, 0 = pressed: up, right, down, left, and the left fire button
    for (pressed, line) in [
        (0, 0),
        (buttons::UP, 1 << 0),
        (buttons::RIGHT, 1 << 1),
        (buttons::DOWN | buttons::FIRE_LEFT, 1 << 2 | 1 << 6),
    ] {
        system.set_controller(1, pressed);
        system.step_frame().unwrap();
        assert_eq!(!system.cpu.memory.read(0x6000) & 0x4F, line);
    }
}

#[test]
fn stops_at_breakpoints() {
    // LD ($6000),A in the loop
    let stop = ColecoVisionSystem::breakpoint_manager_mut;
    check_breakpoint(system, stop, 0x8011, 5).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0x6000), 5).unwrap();
}

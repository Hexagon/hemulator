//! Sound and controls of the whole console. The picture is `smoke_graphics` in
//! `system.rs`.

use crate::SmsSystem;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::cpu_z80::MemoryZ80;
use emu_core::sound_check::assert_tone;
use emu_core::System;

/// Plays 440 Hz and keeps the port of controller 1 at $C000
#[rustfmt::skip]
const PROGRAM: [u8; 20] = [
    0xF3,             // DI
    0x3E, 0x8E, 0xD3, 0x7F, // period $0FE for channel 0
    0x3E, 0x0F, 0xD3, 0x7F,
    0x3E, 0x90, 0xD3, 0x7F, // full volume
    // loop:
    0xDB, 0xDC,       // IN A,($DC)
    0x32, 0x00, 0xC0, // LD ($C000),A
    0x18, 0xF9,       // JR loop
];

fn system() -> SmsSystem {
    let mut rom = vec![0; 0x8000];
    rom[..PROGRAM.len()].copy_from_slice(&PROGRAM);
    let mut system = SmsSystem::new();
    system.load_rom(rom);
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
fn smoke_controls() {
    let mut system = system();
    // Active low, from bit 0: up, down, left, right, 1, 2
    for buttons in [0u8, 1 << 0, 1 << 3, 1 << 4 | 1 << 1] {
        system.set_controller_1(!buttons);
        system.step_frame().unwrap();
        assert_eq!(system.cpu.memory.read(0xC000), !buttons);
    }
}

#[test]
fn stops_at_breakpoints() {
    // LD ($C000),A in the loop
    let stop = SmsSystem::breakpoint_manager_mut;
    check_breakpoint(system, stop, 0x000F, 5).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0xC000), 5).unwrap();
}

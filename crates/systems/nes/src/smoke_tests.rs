//! Sound and controls of the whole console. The picture is `smoke_graphics` in `lib.rs`.

use crate::NesSystem;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::sound_check::assert_tone;
use emu_core::System;

/// Plays 440 Hz and keeps the buttons of controller 1 in $01, the first one in bit 7
#[rustfmt::skip]
const PROGRAM: [u8; 59] = [
    0x78,                         // sei
    0xA2, 0x40, 0x8E, 0x17, 0x40, // ldx #$40, stx $4017: no frame interrupt
    0xA9, 0x01, 0x8D, 0x15, 0x40, // pulse channel 1 on
    0xA9, 0xBF, 0x8D, 0x00, 0x40, // square wave at full volume
    0xA9, 0x08, 0x8D, 0x01, 0x40, // no sweep
    0xA9, 0xFD, 0x8D, 0x02, 0x40, // period 253
    0xA9, 0x00, 0x8D, 0x03, 0x40,
    // loop:
    0xA9, 0x01, 0x8D, 0x16, 0x40, // strobe
    0xA9, 0x00, 0x8D, 0x16, 0x40,
    0xA2, 0x08,                   // ldx #8
    // bit:
    0xAD, 0x16, 0x40, 0x4A,       // lda $4016, lsr a
    0x26, 0x00,                   // rol $00
    0xCA, 0xD0, 0xF7,             // dex, bne bit
    0xA5, 0x00, 0x85, 0x01,       // lda $00, sta $01
    0x4C, 0x1F, 0x80,             // jmp loop
];

fn system() -> NesSystem {
    let mut rom = vec![0u8; 16 + 0x8000 + 0x2000];
    rom[..6].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 2, 1]);
    rom[16..][..PROGRAM.len()].copy_from_slice(&PROGRAM);
    // Reset vector: $8000
    rom[16 + 0x7FFC..][..2].copy_from_slice(&[0x00, 0x80]);
    let mut system = NesSystem::default();
    system.mount("Cartridge", &rom).unwrap();
    system
}

fn run(system: &mut NesSystem, frames: usize) {
    for _ in 0..frames {
        system.step_frame().unwrap();
    }
}

#[test]
fn smoke_sound() {
    let mut system = system();
    let mut samples = Vec::new();
    for _ in 0..30 {
        run(&mut system, 1);
        samples.extend(system.get_audio_samples(735));
    }
    // 1789773 / 16 / 254, after the start
    assert_tone(&samples[10 * 735..], 1, 44_100, 440.4);
}

#[test]
fn smoke_controls() {
    let mut system = system();
    // From bit 0: A, B, Select, Start, Up, Down, Left, Right
    for buttons in [0, 1 << 0, 1 << 3, 1 << 7, 0b0101_0010] {
        system.set_controller(0, buttons);
        run(&mut system, 2);
        assert_eq!(system.read_memory(1, 1).unwrap(), [buttons.reverse_bits()]);
    }
}

#[test]
fn stops_at_breakpoints() {
    // lda $4016 in the loop over the bits
    let stop = NesSystem::breakpoint_manager_mut;
    check_breakpoint(system, stop, 0x802B, 8).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_read(0x4016), 8).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0x4016), 8).unwrap();
}

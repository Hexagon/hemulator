//! Sound and controls of the whole console. The picture is `smoke_graphics` in `lib.rs`.

use crate::{controller, SnesSystem};
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::sound_check::assert_tone;
use emu_core::System;

/// Sends [`SOUND`] to $0200 of the sound CPU through its boot ROM and starts it at $020D.
/// Then keeps the buttons of controller 1 in $0100.
#[rustfmt::skip]
const PROGRAM: &[u8] = &[
    0x78, 0x18, 0xFB, 0xE2, 0x30,       // sei, clc, xce, sep #$30
    // ready:
    0xAD, 0x40, 0x21, 0xC9, 0xAA,       // lda $2140, cmp #$AA
    0xD0, 0xF9,                         // bne ready
    0xA9, 0x02, 0x8D, 0x43, 0x21,       // address $0200
    0x9C, 0x42, 0x21,
    0xA9, 0x01, 0x8D, 0x41, 0x21,       // data follows
    0xA9, 0xCC, 0x8D, 0x40, 0x21,
    0xCD, 0x40, 0x21, 0xD0, 0xFB,       // cmp $2140, bne to itself
    0xA2, 0x00,                         // ldx #0
    // byte:
    0xBD, 0x00, 0x90, 0x8D, 0x41, 0x21, // lda $9000,x, sta $2141
    0x8E, 0x40, 0x21,                   // stx $2140
    0xEC, 0x40, 0x21, 0xD0, 0xFB,       // cpx $2140, bne to itself
    0xE8, 0xE0, SOUND.len() as u8,      // inx, cpx #length
    0xD0, 0xED,                         // bne byte
    0xA9, 0x0D, 0x8D, 0x42, 0x21,       // start at $020D
    0x9C, 0x41, 0x21,
    0xE8, 0x8E, 0x40, 0x21,             // inx, stx $2140
    0xA9, 0x01, 0x8D, 0x00, 0x42,       // read the controllers in each picture
    // loop:
    0xAD, 0x12, 0x42, 0x29, 0x01,       // lda $4212, and #1
    0xD0, 0xF9,                         // bne loop
    0xC2, 0x20,                         // rep #$20
    0xAD, 0x18, 0x42, 0x8D, 0x00, 0x01, // lda $4218, sta $0100
    0xE2, 0x20,                         // sep #$20
    0x80, 0xED,                         // bra loop
];

/// Plays a square wave of 16 samples at 440 Hz
#[rustfmt::skip]
const SOUND: &[u8] = &[
    0x04, 0x02, 0x04, 0x02,             // $0200: directory with sample and loop
    0xB3, 0x77, 0x77, 0x77, 0x77, 0x99, 0x99, 0x99, 0x99, // $0204: the sample
    0xCD, 0x00,                         // $020D: mov x,#0
    // next:
    0xF5, 0x21, 0x02, 0xC4, 0xF2, 0x3D, // mov a,!table+x, mov $F2,a, inc x
    0xF5, 0x21, 0x02, 0xC4, 0xF3, 0x3D, // mov a,!table+x, mov $F3,a, inc x
    0xC8, 28, 0xD0, 0xF0,               // cmp x,#28, bne next
    0x2F, 0xFE,                         // bra to itself
    // $0221: registers of the DSP and their values
    0x6C, 0x20, 0x5D, 0x02,             // sound on, no echo; directory
    0x0C, 0x7F, 0x1C, 0x7F,             // main volume
    0x00, 0x7F, 0x01, 0x7F,             // volume of voice 0
    0x02, 0x85, 0x03, 0x03,             // pitch $385
    0x04, 0x00, 0x05, 0x00, 0x07, 0x7F, // sample 0, fixed level
    0x5C, 0x00, 0x4C, 0x01,             // start voice 0
    0x3D, 0x00,                         // no noise
];

fn system() -> SnesSystem {
    let mut rom = vec![0u8; 0x8000];
    rom[..PROGRAM.len()].copy_from_slice(PROGRAM);
    rom[0x1000..][..SOUND.len()].copy_from_slice(SOUND);
    rom[0x7FD5..0x7FD9].copy_from_slice(&[0x20, 0, 5, 0]);
    // Reset vector: $8000
    rom[0x7FFC..0x7FFE].copy_from_slice(&[0x00, 0x80]);
    let mut system = SnesSystem::new();
    system.mount("Cartridge", &rom).unwrap();
    system
}

fn run(system: &mut SnesSystem, frames: usize) {
    for _ in 0..frames {
        system.step_frame().unwrap();
    }
}

#[test]
fn smoke_sound() {
    let mut system = system();
    let mut samples = Vec::new();
    for _ in 0..40 {
        run(&mut system, 1);
        samples.extend(system.get_audio_samples(735));
    }
    // 32000 Hz / 16 samples * $385 / $1000, after the start
    assert_tone(&samples[20 * 2 * 735..], 2, 44_100, 440.0);
}

#[test]
fn smoke_controls() {
    let mut system = system();
    run(&mut system, 10);
    for buttons in [
        0,
        controller::B,
        controller::RIGHT,
        controller::A | controller::R,
    ] {
        system.set_controller(0, buttons);
        run(&mut system, 2);
        assert_eq!(system.read_memory(0x100, 2).unwrap(), buttons.to_le_bytes());
    }
}

#[test]
fn stops_at_breakpoints() {
    // and #1 in the last loop
    let stop = SnesSystem::breakpoint_manager_mut;
    check_breakpoint(system, stop, 0x8000 + PROGRAM.len() as u32 - 16, 14).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_read(0x4212), 14).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0x0101), 14).unwrap();
}

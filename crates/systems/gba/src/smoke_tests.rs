//! Picture, sound and controls of the whole console

use crate::GbaSystem;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::sound_check::assert_tone;
use emu_core::types::Frame;
use emu_core::System;

/// Plays 440 Hz and fills the screen in mode 3: red, or green while A is pressed
const PROGRAM: [u32; 26] = [
    0xE3A0_0301, // mov r0, #0x04000000
    0xE28F_2040, // add r2, pc, #0x40: table
    0xE492_1004, // next: ldr r1, [r2], #4
    0xE351_0000, // cmp r1, #0
    0x0A00_0002, // beq screen
    0xE1A0_3821, // mov r3, r1, lsr #16
    0xE180_10B3, // strh r1, [r0, r3]
    0xEAFF_FFF9, // b next
    0xE280_5E13, // screen: add r5, r0, #0x130
    0xE1D5_40B0, // loop: ldrh r4, [r5]: KEYINPUT
    0xE3A0_6406, // mov r6, #0x06000000
    0xE314_0001, // tst r4, #1
    0x03A0_7FF8, // moveq r7, #0x3E0
    0x13A0_701F, // movne r7, #0x1F
    0xE3A0_8C96, // mov r8, #0x9600: 240 x 160 dots
    0xE0C6_70B2, // dot: strh r7, [r6], #2
    0xE258_8001, // subs r8, r8, #1
    0x1AFF_FFFC, // bne dot
    0xEAFF_FFF5, // b loop
    // table: register and value
    0x0000_0403, // mode 3 with background 2
    0x0084_0080, // sound on
    0x0080_2277, // channel 2 on both sides
    0x0082_0002, // at full volume
    0x0068_F080, // square wave
    0x006C_86D6, // 131072 / (2048 - 1750) Hz, start
    0,
];

const RED: u32 = 0xFFFF_0000;
const GREEN: u32 = 0xFF00_FF00;

fn system() -> GbaSystem {
    let mut rom: Vec<u8> = PROGRAM.iter().flat_map(|word| word.to_le_bytes()).collect();
    rom.resize(0x200, 0);
    let mut system = GbaSystem::new();
    system.mount("Cartridge", &rom).unwrap();
    system
}

fn run(system: &mut GbaSystem, frames: usize) -> Frame {
    for _ in 1..frames {
        system.step_frame().unwrap();
    }
    system.step_frame().unwrap()
}

#[test]
fn smoke_graphics() {
    let frame = run(&mut system(), 20);
    assert_eq!((frame.width, frame.height), (240, 160));
    assert!(
        frame.pixels.iter().all(|&p| p == RED),
        "{:X}",
        frame.pixels[0]
    );
}

#[test]
fn smoke_sound() {
    let mut system = system();
    let mut samples = Vec::new();
    for _ in 0..30 {
        run(&mut system, 1);
        samples.extend(system.get_audio_samples(735));
    }
    assert_tone(&samples[10 * 2 * 735..], 2, 44_100, 439.8);
}

#[test]
fn smoke_controls() {
    let mut system = system();
    run(&mut system, 20);
    system.set_controller(1 << 0); // A
    let frame = run(&mut system, 20);
    assert!(frame.pixels.iter().all(|&p| p == GREEN));
    system.set_controller(!1 & 0x3FF); // everything else
    let frame = run(&mut system, 20);
    assert!(frame.pixels.iter().all(|&p| p == RED));
}

#[test]
fn stops_at_breakpoints() {
    // subs in the loop over the dots
    let stop = GbaSystem::breakpoint_manager_mut;
    check_breakpoint(system, stop, 0x0800_0040, 10).unwrap();
    // The upper half of KEYINPUT, and the first dot. The loop over the dots
    // takes more than four frames
    check_data_breakpoint(system, stop, Breakpoint::new_read(0x0400_0131), 5).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0x0600_0000), 5).unwrap();
}

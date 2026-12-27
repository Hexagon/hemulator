//! Sound and controls of the whole console. The picture is `smoke_graphics` in `lib.rs`.

use crate::pad::{buttons, PadInput};
use crate::Ps1System;
use emu_core::breakpoint_check::{check_breakpoint, check_data_breakpoint};
use emu_core::breakpoints::Breakpoint;
use emu_core::debug::Debugger;
use emu_core::sound_check::assert_tone;
use emu_core::state_check::check_save_state;
use emu_core::System;

const START: u32 = 0x8001_0000;
/// Where the program keeps the last answer of the controller
const ANSWER: u32 = 0x8002_0000;

/// Writes [`REGISTERS`], which follow it, and then reads the controller in port 1
/// all the time
const PROGRAM: [u32; 34] = [
    0x3C08_8001, // lui   t0, 0x8001
    0x3508_0088, // ori   t0, t0, 0x88: REGISTERS
    0x3C09_1F80, // lui   t1, 0x1F80
    0x950A_0000, // next: lhu t2, 0(t0)
    0x950B_0002, // lhu   t3, 2(t0)
    0x2508_0004, // addiu t0, t0, 4
    0x1140_0004, // beq   t2, zero, poll
    0x012A_6021, // addu  t4, t1, t2
    0xA58B_0000, // sh    t3, 0(t4)
    0x1000_FFF9, // b     next
    0x0000_0000, // nop
    0x3C0D_8002, // poll: lui t5, 0x8002: ANSWER
    0xA520_104A, // sh    zero, 0x104A(t1)
    0x240B_1003, // addiu t3, zero, 0x1003
    0xA52B_104A, // sh    t3, 0x104A(t1): select port 1
    0x240E_4201, // addiu t6, zero, 0x4201: send 01, 42, 00, 00, 00
    0x240F_0005, // addiu t7, zero, 5
    0x240C_0100, // byte: addiu t4, zero, 256
    0x1580_FFFF, // bne   t4, zero, to itself: until the controller is ready
    0x258C_FFFF, // addiu t4, t4, -1
    0xA12E_1040, // sb    t6, 0x1040(t1)
    0x8D2B_1044, // wait: lw t3, 0x1044(t1)
    0x0000_0000, // nop
    0x316B_0002, // andi  t3, t3, 2: byte received
    0x1160_FFFC, // beq   t3, zero, wait
    0x0000_0000, // nop
    0x912B_1040, // lbu   t3, 0x1040(t1)
    0x000E_7202, // srl   t6, t6, 8
    0xA1AB_0000, // sb    t3, 0(t5)
    0x25EF_FFFF, // addiu t7, t7, -1
    0x15E0_FFF2, // bne   t7, zero, byte
    0x25AD_0001, // addiu t5, t5, 1
    0x1000_FFEA, // b     poll
    0x0000_0000, // nop
];

/// Registers from 0x1F800000 up and their values
const REGISTERS: [[u16; 2]; 24] = [
    [0x1DAA, 0xC000], // SPU on
    [0x1DAC, 0x0004],
    [0x1DA6, 0x0200], // to 0x1000 in the sound memory:
    [0x1DA8, 0x0700], // a block that repeats itself,
    [0x1DA8, 0x7777], // 14 samples high
    [0x1DA8, 0x7777],
    [0x1DA8, 0x7777],
    [0x1DA8, 0x9977],
    [0x1DA8, 0x9999], // and 14 low
    [0x1DA8, 0x9999],
    [0x1DA8, 0x9999],
    [0x1DAA, 0xC010], // write it
    [0x1D80, 0x3FFF], // main volume
    [0x1D82, 0x3FFF],
    [0x1C00, 0x3FFF], // volume of voice 0
    [0x1C02, 0x3FFF],
    [0x1C04, 0x0480], // pitch
    [0x1C06, 0x0200], // address
    [0x1C08, 0x000F], // full level at once
    [0x1C0A, 0x0000],
    [0x1D88, 0x0001], // start voice 0
    [0x1048, 0x000D], // controller port: 8 bits
    [0x104E, 0x0088], // 250 kHz
    [0, 0],
];

fn system() -> Ps1System {
    let mut exe = vec![0; 0x1000];
    exe[..8].copy_from_slice(b"PS-X EXE");
    let header = [
        (0x10, START),
        (0x18, START),
        (0x1C, 0x800),
        (0x30, 0x801F_FF00),
    ];
    for (at, val) in header {
        exe[at..at + 4].copy_from_slice(&val.to_le_bytes());
    }
    let program = PROGRAM.iter().flat_map(|word| word.to_le_bytes());
    let registers = REGISTERS.iter().flatten().flat_map(|val| val.to_le_bytes());
    for (at, byte) in exe[0x800..].iter_mut().zip(program.chain(registers)) {
        *at = byte;
    }
    let mut system = Ps1System::new();
    system.mount("disc", &exe).unwrap();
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
    // 44100 Hz / 28 samples * $480 / $1000, after the start
    assert_tone(&samples[10 * 2 * 735..], 2, 44_100, 443.0);
}

#[test]
fn sound_goes_on_after_loading_a_state() {
    let listen = |system: &mut Ps1System, _| system.get_audio_samples(735);
    let mut original = system();
    for _ in 0..10 {
        original.step_frame().unwrap();
    }
    // Some samples are left for the next frame
    original.get_audio_samples(7000);
    assert!(original.audio_buffered_frames() > 0);
    check_save_state(&mut original, &mut system(), 10, listen).unwrap();
}

#[test]
fn smoke_controls() {
    let mut system = system();
    for pressed in [
        0,
        buttons::CROSS,
        buttons::START | buttons::LEFT,
        buttons::R1,
    ] {
        let input = PadInput {
            buttons: pressed,
            ..Default::default()
        };
        system.set_pad_input(0, input);
        for _ in 0..2 {
            system.step_frame().unwrap();
        }
        // The digital pad says 41, 5A and the buttons, 0 = pressed
        let [low, high] = (!pressed).to_le_bytes();
        let answer = system.read_memory(ANSWER + 1, 4).unwrap();
        assert_eq!(answer, [0x41, 0x5A, low, high]);
    }
}

#[test]
fn stops_at_breakpoints() {
    // The loop that waits for a byte
    let stop = Ps1System::breakpoint_manager_mut;
    check_breakpoint(system, stop, START + 4 * 21, 5).unwrap();
    // The status and data registers of the controller port, the first by its
    // address without the cache
    check_data_breakpoint(system, stop, Breakpoint::new_read(0xBF80_1044), 5).unwrap();
    check_data_breakpoint(system, stop, Breakpoint::new_write(0x1F80_1040), 5).unwrap();
}

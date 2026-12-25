//! Picture, sound and controls of the whole console

use crate::pif::ControllerState;
use crate::N64System;
use emu_core::sound_check::assert_tone;
use emu_core::types::Frame;
use emu_core::System;

// Registers of the CPU
const ZERO: u32 = 0;
const T0: u32 = 8;
const T1: u32 = 9;
const T2: u32 = 10;
const T3: u32 = 11;

const FRAMEBUFFER: u32 = 0x0010_0000;
const SOUND: u32 = 0x0020_0000;
/// Commands for the controllers, and after them the answer
const JOYBUS: u32 = 0x0030_0000;
/// Addresses for the CPU, without the cache
const UNCACHED: u32 = 0xA000_0000;
const PIF_RAM: u32 = 0x1FC0_07C0;
/// Number of periods in the sound, for one second and a half
const PERIODS: u32 = 650;

/// The machine code of a small program
#[derive(Default)]
struct Program(Vec<u32>);

impl Program {
    /// Load a constant (lui, ori).
    fn load(&mut self, register: u32, val: u32) {
        self.0.push(0x3C00_0000 | register << 16 | val >> 16);
        self.0
            .push(0x3400_0000 | register << 21 | register << 16 | val & 0xFFFF);
    }

    /// Store a constant (sw) by way of T0 and T1.
    fn store(&mut self, address: u32, val: u32) {
        self.load(T0, address);
        self.load(T1, val);
        self.0.push(0xAD09_0000);
    }

    /// Write `val` to `count` words from T0 up, with T1 and T2. T0 is then behind them.
    fn fill(&mut self, val: u32, count: u32) {
        self.load(T1, val);
        self.load(T2, count);
        let start = self.0.len();
        self.0.push(0xAD09_0000); // sw t1, 0(t0)
        self.0.push(0x254A_FFFF); // addiu t2, t2, -1
        self.branch_if_not_zero(T2, start);
        self.0.push(0x2508_0004); // addiu t0, t0, 4, in the delay slot
    }

    fn branch_if_not_zero(&mut self, register: u32, target: usize) {
        let offset = target as i32 - (self.0.len() as i32 + 1);
        self.0
            .push(0x1400_0000 | register << 21 | ZERO << 16 | offset as u32 & 0xFFFF);
    }

    /// Wait until the serial interface has nothing to do.
    fn wait_for_serial(&mut self) {
        self.load(T0, 0xA480_0018);
        let start = self.0.len();
        self.0.push(0x8D09_0000); // lw t1, 0(t0)
        self.0.push(0x3129_0003); // andi t1, t1, 3
        self.branch_if_not_zero(T1, start);
        self.0.push(0);
    }
}

/// Shows a red and a blue half, plays 441 Hz, and reads controller 1 all the time
fn program() -> Program {
    let mut program = Program::default();
    program.load(T0, UNCACHED | FRAMEBUFFER);
    program.fill(0xF801_F801, 320 * 120 / 2);
    program.fill(0x003F_003F, 320 * 120 / 2);
    for (register, val) in [
        (0x00, 0x0000_0302), // 16 bits per dot, no filters
        (0x04, FRAMEBUFFER),
        (0x08, 320),
        (0x18, 0x0000_020D), // NTSC
        (0x1C, 0x0000_0C15),
        (0x24, 0x006C_02EC),
        (0x28, 0x0025_01FF),
        (0x30, 0x0000_0200), // twice as wide and high
        (0x34, 0x0000_0400),
    ] {
        program.store(0xA440_0000 | register, val);
    }

    program.load(T3, PERIODS);
    program.load(T0, UNCACHED | SOUND);
    let period = program.0.len();
    program.fill(0x2000_2000, 50);
    program.fill(0xE000_E000, 50);
    program.0.push(0x256B_FFFF); // addiu t3, t3, -1
    program.branch_if_not_zero(T3, period);
    program.0.push(0);
    for (register, val) in [
        (0x10, 48_681_812 / 44_100 - 1), // samples per second
        (0x14, 15),
        (0x08, 1),
        (0x00, SOUND),
        (0x04, PERIODS * 100 * 4),
    ] {
        program.store(0xA450_0000 | register, val);
    }

    // Send 1 byte, the command 1, and receive 4
    program.store(UNCACHED | JOYBUS, 0xFF01_0401);
    program.store(UNCACHED | JOYBUS | 4, 0xFFFF_FFFF);
    program.store(UNCACHED | JOYBUS | 8, 0xFE00_0000);
    program.store(UNCACHED | JOYBUS | 0x3C, 1);
    let read = program.0.len();
    program.store(0xA480_0000, JOYBUS);
    program.store(0xA480_0010, PIF_RAM);
    program.wait_for_serial();
    program.store(0xA480_0000, JOYBUS | 0x40);
    program.store(0xA480_0004, PIF_RAM);
    program.wait_for_serial();
    program.load(T1, 1);
    program.branch_if_not_zero(T1, read);
    program.0.push(0);
    program
}

fn system() -> N64System {
    let mut rom = vec![0u8; 0x1000];
    rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
    for (at, word) in rom[0x40..].as_chunks_mut().0.iter_mut().zip(program().0) {
        *at = word.to_be_bytes();
    }
    let mut system = N64System::new_for_test();
    system.mount("Cartridge", &rom).unwrap();
    system.cpu.bus_mut().configure_rdram();
    system
}

fn run(system: &mut N64System, frames: usize) -> Frame {
    for _ in 1..frames {
        system.step_frame().unwrap();
    }
    system.step_frame().unwrap()
}

#[test]
fn smoke_graphics() {
    let frame = run(&mut system(), 10);
    assert_eq!((frame.width, frame.height), (640, 480));
    let at = |x: usize, y: usize| frame.pixels[y * 640 + x] & 0xF8_F8F8;
    for x in [20, 320, 620] {
        for (y, color) in [(20, 0xF8_0000), (220, 0xF8_0000), (260, 0xF8), (460, 0xF8)] {
            assert_eq!(at(x, y), color, "{x}, {y}: {:X}", at(x, y));
        }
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
    assert_tone(&samples[20 * 2 * 735..], 2, 44_100, 441.0);
}

#[test]
fn smoke_controls() {
    let mut system = system();
    run(&mut system, 10);
    let mut state = ControllerState::default();
    let answer = |system: &N64System| system.rdram()[JOYBUS as usize + 0x44..][..4].to_vec();
    assert_eq!(answer(&system), [0, 0, 0, 0]);
    state.buttons.a = true;
    state.buttons.start = true;
    state.stick_x = 64;
    state.stick_y = -32;
    system.set_controller1(state);
    run(&mut system, 2);
    assert_eq!(answer(&system), [0x90, 0, 64, -32i8 as u8]);
}

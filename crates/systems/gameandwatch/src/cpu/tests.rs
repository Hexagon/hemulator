//! Tests with small hand-assembled programs.

use super::*;
use crate::input::{buttons, key, HeldButtons, Matrix, NC};

/// ROM with instructions placed along the shift register's path.
struct Rom {
    bytes: Vec<u8>,
}

impl Rom {
    fn new(model: Model) -> Self {
        Self {
            bytes: vec![0; model.program_size()],
        }
    }

    /// Place code at `start`; returns the address after it.
    fn at(&mut self, start: u16, code: &[u8]) -> u16 {
        code.iter().fold(start, |pc, byte| {
            self.bytes[usize::from(pc)] = *byte;
            Sm5xx::next_pc(pc)
        })
    }

    fn chip(self, model: Model) -> Sm5xx {
        Sm5xx::new(model, BuzzerSource::Direct, self.bytes, vec![0; 256])
    }
}

/// Reset address of the SM510 family.
const RESET: u16 = 0xDC0;
/// Wake-up address of the SM510 family.
const WAKE: u16 = 0x400;

struct Idle;

impl Pins for Idle {
    fn read_k(&self, _: u8) -> u8 {
        0
    }
    fn read_ba(&self) -> bool {
        true
    }
    fn read_b(&self) -> bool {
        true
    }
}

fn run(cpu: &mut Sm5xx, instructions: usize) {
    for _ in 0..instructions {
        for _ in 0..cpu.step(&Idle) {
            cpu.tick();
        }
    }
}

/// Run a program from reset, one instruction per count.
fn sm510(code: &[u8], instructions: usize) -> Sm5xx {
    let mut rom = Rom::new(Model::Sm510);
    rom.at(RESET, code);
    let mut cpu = rom.chip(Model::Sm510);
    run(&mut cpu, instructions);
    cpu
}

#[test]
fn program_counter_visits_63_steps() {
    let mut pc = 0x100;
    let mut seen = std::collections::HashSet::new();
    while seen.insert(pc) {
        pc = Sm5xx::next_pc(pc);
        assert_eq!(pc & !0x3F, 0x100);
    }
    assert_eq!(seen.len(), 63);
    // All ones is the state the counter never reaches
    assert_eq!(Sm5xx::next_pc(0x13F), 0x13F);
}

#[test]
fn repeated_lax_is_ignored() {
    assert_eq!(sm510(&[0x25, 0x27], 2).acc, 5);
    assert_eq!(sm510(&[0x25, 0x00, 0x27], 3).acc, 7);
}

#[test]
fn adx_skips_on_carry_except_for_decimal_correction() {
    // LAX 9, ADX 8, LAX 3 (skipped)
    let cpu = sm510(&[0x29, 0x38, 0x23], 3);
    assert_eq!(cpu.acc, 1);
    // LAX 9, ADX 10, COMA
    let cpu = sm510(&[0x29, 0x3A, 0x0A], 3);
    assert_eq!(cpu.acc, 3 ^ 0xF);
}

#[test]
fn skipped_instruction_consumes_its_argument() {
    // RC, TC: skips the two-byte LBL
    let cpu = sm510(&[0x66, 0x52, 0x5F, 0x35, 0x28], 4);
    assert_eq!((cpu.bm, cpu.bl, cpu.acc), (0, 0, 8));
}

#[test]
fn exchange_moves_through_ram() {
    // LBL 25, LAX 6, EXC 1: RAM[25] = 6 and BM = 3
    let cpu = sm510(&[0x5F, 0x25, 0x26, 0x11], 3);
    assert_eq!((cpu.ram[0x25], cpu.acc, cpu.bm), (6, 0, 3));
}

#[test]
fn sbm_selects_display_ram_for_one_instruction() {
    // LBL 21, LAX 9, SBM, EXC 0, LAX 4, EXC 0
    let cpu = sm510(&[0x5F, 0x21, 0x29, 0x02, 0x10, 0x24, 0x10], 6);
    assert_eq!((cpu.ram[0x61], cpu.ram[0x21]), (9, 4));
}

#[test]
fn calls_nest_two_levels() {
    let model = Model::Sm510;
    let mut rom = Rom::new(model);
    // TM 5, LAX 7
    rom.at(RESET, &[0xC5, 0x27]);
    // The pointer table sends TM 5 to 0x100 + 8
    rom.at(0x005, &[0x08]);
    // TML 000, RTN0
    rom.at(0x108, &[0x7C, 0x00, 0x6E]);
    // Page 0 of bank 0, step 0 is free: ADX 1, RTN0
    rom.at(0x000, &[0x31, 0x6E]);
    let mut cpu = rom.chip(model);
    run(&mut cpu, 2);
    assert_eq!(cpu.pc(), 0x000);
    run(&mut cpu, 4);
    assert_eq!(cpu.acc, 7);
    assert_eq!(
        cpu.pc(),
        Sm5xx::next_pc(Sm5xx::next_pc(RESET)),
        "back in the main program"
    );
}

#[test]
fn halted_chip_wakes_after_a_second() {
    let mut rom = Rom::new(Model::Sm510);
    rom.at(RESET, &[0x65, 0x5D]); // IDIV, CEND
    rom.at(WAKE, &[0x2C]);
    let mut cpu = rom.chip(Model::Sm510);
    run(&mut cpu, 2);
    assert!(cpu.is_halted());
    let start = cpu.cycles();
    while cpu.is_halted() {
        run(&mut cpu, 1);
    }
    let slept = cpu.cycles() - start;
    assert!((32_760..=32_770).contains(&slept), "{slept}");
    run(&mut cpu, 1);
    assert_eq!(cpu.acc, 0xC);
}

#[test]
fn halted_chip_wakes_on_a_selected_key() {
    let matrix = Matrix {
        rows: vec![[NC; 4], [NC, key(buttons::TIME), NC, NC]],
        ..Matrix::default()
    };
    // WS, WR, CEND: S2 is high
    let mut rom = Rom::new(Model::Sm510);
    rom.at(RESET, &[0x63, 0x62, 0x5D]);
    rom.at(WAKE, &[0x6A]); // KTA
    let mut cpu = rom.chip(Model::Sm510);
    let mut step = |held| {
        cpu.step(&HeldButtons {
            matrix: &matrix,
            held,
        });
        (cpu.is_halted(), cpu.acc)
    };
    for _ in 0..10 {
        step(0);
    }
    assert!(step(buttons::LEFT).0, "other keys do nothing");
    assert!(!step(buttons::TIME).0);
    assert_eq!(step(buttons::TIME).1, 0b0010);
}

#[test]
fn display_ram_maps_to_segments() {
    let mut cpu = sm510(&[], 0);
    cpu.ram[0x60] = 0b0010;
    cpu.ram[0x7F] = 0b1000;
    cpu.l = 0b0001;
    assert_eq!(cpu.segments(), [1 << 1, 1 << 63, 1, 0]);
    cpu.bc = true;
    assert_eq!(cpu.segments(), [0; 4]);
}

#[test]
fn sm510_buzzer_is_gated_by_r() {
    let mut rom = Rom::new(Model::Sm510);
    rom.at(RESET, &[0x21, 0x61]); // LAX 1, ATR
    let mut cpu = Sm5xx::new(
        Model::Sm510,
        BuzzerSource::Divider(2),
        rom.bytes,
        Vec::new(),
    );
    run(&mut cpu, 2);
    let mut edges = 0;
    let mut level = cpu.r_pins() & 1;
    for _ in 0..800 {
        cpu.tick();
        if cpu.r_pins() & 1 != level {
            level ^= 1;
            edges += 1;
        }
    }
    assert_eq!(edges, 200, "4096 Hz");
}

#[test]
fn sm511_plays_the_melody_rom() {
    let mut rom = Rom::new(Model::Sm511);
    rom.at(RESET, &[0x60, 0x31]); // SME
    let mut melody = vec![0x01; 256];
    melody[0] = 0x12; // one short note, then stop
    let mut cpu = Sm5xx::new(Model::Sm511, BuzzerSource::Direct, rom.bytes, melody);
    let mut high = [0; 4];
    for part in &mut high {
        for _ in 0..1000 {
            for _ in 0..cpu.step(&Idle) {
                cpu.tick();
                *part += u32::from(cpu.r_pins());
            }
        }
    }
    assert!(high[0] > 500, "{high:?}");
    assert_eq!(high[3], 0, "the end mark silences the output");
}

#[test]
fn sm5a_shows_latch_and_shift_register() {
    let mut cpu = Rom::new(Model::Sm5a).chip(Model::Sm5a);
    cpu.o[8] = 0b1000;
    cpu.ox[0] = 0b0001;
    assert_eq!(cpu.segments(), [1 << 1, 1 << (8 * 8 + 2 * 3 - 64), 0, 0]);
}

#[test]
fn state_survives_serialization() {
    let mut cpu = sm510(&[0x5F, 0x25, 0x26, 0x11], 3);
    let saved = serde_json::to_value(&cpu).unwrap();
    let rom = cpu.rom.clone();
    cpu.power_cycle();
    assert_eq!(cpu.ram[0x25], 0);
    cpu.restore(serde_json::from_value(saved).unwrap());
    assert_eq!((cpu.ram[0x25], cpu.bm), (6, 3));
    assert_eq!(cpu.rom, rom);
    assert!(cpu.is_consistent());
}

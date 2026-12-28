//! The VRC chips by Konami

use super::banks::Banks;
use super::{mirroring_of, Low};
use crate::cartridge::Mirroring;
use crate::ppu::Ppu;
use emu_core::apu::ym2413::{Variant, Ym2413};

/// The interrupt timer of VRC4, VRC6 and VRC7: counts CPU cycles or lines
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct VrcTimer {
    latch: u8,
    counter: u8,
    /// Dots until the next line
    prescaler: i16,
    on: bool,
    on_after_acknowledge: bool,
    counts_cycles: bool,
    pub irq: bool,
}

const DOTS_PER_LINE: i16 = 341;

impl VrcTimer {
    pub fn set_latch(&mut self, latch: u8) {
        self.latch = latch;
    }

    pub fn set_control(&mut self, value: u8) {
        self.on_after_acknowledge = value & 1 != 0;
        self.on = value & 2 != 0;
        self.counts_cycles = value & 4 != 0;
        self.irq = false;
        if self.on {
            self.counter = self.latch;
            self.prescaler = DOTS_PER_LINE;
        }
    }

    pub fn acknowledge(&mut self) {
        self.irq = false;
        self.on = self.on_after_acknowledge;
    }

    pub fn clock(&mut self, cycles: u32) {
        if !self.on {
            return;
        }
        for _ in 0..cycles {
            if !self.counts_cycles {
                self.prescaler -= 3;
                if self.prescaler > 0 {
                    continue;
                }
                self.prescaler += DOTS_PER_LINE;
            }
            (self.counter, self.irq) = match self.counter {
                0xFF => (self.latch, true),
                counter => (counter + 1, self.irq),
            };
        }
    }
}

/// VRC1 (75)
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Vrc1 {
    chr: [u8; 2],
}

impl Vrc1 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let bank = value as i32 & 0xF;
        match address & 0xF000 {
            0x8000 => banks.set_prg(0x8000, 8, bank),
            0xA000 => banks.set_prg(0xA000, 8, bank),
            0xC000 => banks.set_prg(0xC000, 8, bank),
            0x9000 => {
                self.chr[0] = self.chr[0] & 0xF | (value & 2) << 3;
                self.chr[1] = self.chr[1] & 0xF | (value & 4) << 2;
                if banks.header_mirroring != Mirroring::FourScreen {
                    ppu.set_mirroring(mirroring_of(value & 1));
                }
            }
            0xE000 => self.chr[0] = self.chr[0] & 0x10 | value & 0xF,
            0xF000 => self.chr[1] = self.chr[1] & 0x10 | value & 0xF,
            _ => {}
        }
        for (table, &bank) in self.chr.iter().enumerate() {
            banks.set_chr(ppu, table * 0x1000, 4, bank as i32);
        }
    }
}

/// VRC3 (73), with a timer of 16 bits
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Vrc3 {
    latch: u16,
    counter: u16,
    on: bool,
    on_after_acknowledge: bool,
    only_low_byte: bool,
    pub irq: bool,
}

impl Vrc3 {
    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xC000, 16, -1);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks) {
        match address & 0xF000 {
            0x8000..=0xB000 => {
                let shift = (address >> 12 & 3) * 4;
                self.latch = self.latch & !(0xF << shift) | (value as u16 & 0xF) << shift;
            }
            0xC000 => {
                self.on_after_acknowledge = value & 1 != 0;
                self.on = value & 2 != 0;
                self.only_low_byte = value & 4 != 0;
                self.irq = false;
                if self.on {
                    self.counter = self.latch;
                }
            }
            0xD000 => {
                self.irq = false;
                self.on = self.on_after_acknowledge;
            }
            0xF000 => banks.set_prg(0x8000, 16, value as i32 & 7),
            _ => {}
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        if !self.on {
            return;
        }
        let counting = if self.only_low_byte { 0xFF } else { 0xFFFF };
        for _ in 0..cycles {
            let end = self.counter & counting == counting;
            let next = if end {
                self.latch
            } else {
                self.counter.wrapping_add(1)
            };
            self.counter = self.counter & !counting | next & counting;
            self.irq |= end;
        }
    }
}

/// VRC2 and VRC4 (21, 22, 23, 25). The boards differ in which address lines
/// select a register.
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Vrc4 {
    prg: [u8; 2],
    chr: [u16; 8],
    swapped: bool,
    timer: VrcTimer,
}

impl Vrc4 {
    pub fn irq(&self) -> bool {
        self.timer.irq
    }

    pub fn clock(&mut self, cycles: u32) {
        self.timer.clock(cycles);
    }

    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xC000, 16, -1);
    }

    /// Which of four registers an address is for
    fn register((number, submapper): (u16, u8), address: u16) -> u16 {
        // The lines for bit 0 and bit 1. A header without a submapper leaves two
        // boards, which do not use each other's lines.
        let boards: &[(u16, u16)] = match (number, submapper) {
            (21, 1) => &[(1, 2)],
            (21, 2) => &[(6, 7)],
            (21, _) => &[(1, 2), (6, 7)],
            (22, _) | (25, 1 | 3) => &[(1, 0)],
            (23, 1 | 3) => &[(0, 1)],
            (23, 2) => &[(2, 3)],
            (23, _) => &[(0, 1), (2, 3)],
            (25, 2) => &[(3, 2)],
            _ => &[(1, 0), (3, 2)],
        };
        boards.iter().fold(0, |register, (bit0, bit1)| {
            register | address >> bit0 & 1 | (address >> bit1 & 1) << 1
        })
    }

    pub fn write(
        &mut self,
        board: (u16, u8),
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let is_vrc2 = matches!(board, (22, _) | (23 | 25, 3));
        let register = Self::register(board, address);
        match address & 0xF000 {
            0x8000 => self.prg[0] = value & 0x1F,
            0xA000 => self.prg[1] = value & 0x1F,
            0x9000 if is_vrc2 || register < 2 => {
                // VRC2 has only one bit. A header may not tell which chip it is,
                // but no game for VRC4 writes more than two.
                let one_bit = is_vrc2 || value > 3;
                ppu.set_mirroring(mirroring_of(if one_bit { value & 1 } else { value }));
            }
            0x9000 => self.swapped = value & 2 != 0,
            0xB000..=0xE000 => {
                let index = ((address >> 12) - 0xB) * 2 + (register >> 1);
                let chr = &mut self.chr[index as usize];
                *chr = if register & 1 == 0 {
                    *chr & 0x1F0 | value as u16 & 0xF
                } else {
                    *chr & 0xF | (value as u16 & 0x1F) << 4
                };
                // The lowest line of VRC2a is not connected
                let bank = if board.0 == 22 { *chr >> 1 } else { *chr };
                banks.set_chr(ppu, index as usize * 0x400, 1, bank as i32);
            }
            0xF000 if !is_vrc2 => match register {
                0 => self.timer.latch = self.timer.latch & 0xF0 | value & 0xF,
                1 => self.timer.latch = self.timer.latch & 0xF | value << 4,
                2 => self.timer.set_control(value),
                _ => self.timer.acknowledge(),
            },
            _ => {}
        }
        let (moving, fixed) = if self.swapped {
            (0xC000, 0x8000)
        } else {
            (0x8000, 0xC000)
        };
        banks.set_prg(moving, 8, self.prg[0] as i32);
        banks.set_prg(fixed, 8, -2);
        banks.set_prg(0xA000, 8, self.prg[1] as i32);
    }
}

/// VRC6 (24, 26)
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Vrc6 {
    timer: VrcTimer,
    sound: Vrc6Sound,
}

impl Vrc6 {
    pub fn irq(&self) -> bool {
        self.timer.irq
    }

    pub fn clock(&mut self, cycles: u32) {
        self.timer.clock(cycles);
    }

    pub fn sound(&mut self, cycles: u32) -> f64 {
        self.sound.level(cycles)
    }

    pub fn power_on(&self, banks: &mut Banks) {
        banks.set_prg(0xE000, 8, -1);
    }

    pub fn write(
        &mut self,
        number: u16,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let register = match number {
            26 => address >> 1 & 1 | (address & 1) << 1,
            _ => address & 3,
        };
        match (address & 0xF000, register) {
            (0x8000, _) => banks.set_prg(0x8000, 16, value as i32 & 0xF),
            (0xC000, _) => banks.set_prg(0xC000, 8, value as i32 & 0x1F),
            // Games use only one of the other ways to arrange the picture banks
            (0xB000, 3) => ppu.set_mirroring(mirroring_of(value >> 2)),
            (0x9000..=0xB000, _) => self.sound.write(address & 0xF000 | register, value),
            (0xD000 | 0xE000, _) => {
                let window = ((address >> 12) - 0xD) * 4 + register;
                banks.set_chr(ppu, window as usize * 0x400, 1, value as i32);
            }
            (0xF000, 0) => self.timer.set_latch(value),
            (0xF000, 1) => self.timer.set_control(value),
            (0xF000, 2) => self.timer.acknowledge(),
            _ => {}
        }
    }
}

/// Two pulse waves and a sawtooth
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Vrc6Sound {
    /// Volume and duty, period, period and on, for the pulses and the sawtooth
    registers: [[u8; 3]; 3],
    halted: bool,
    /// How many bits of the periods are ignored
    period_shift: u8,
    dividers: [u16; 3],
    steps: [u8; 3],
    accumulator: u8,
}

/// Volume of one step, where the loudest pulse is as loud as one of the console's
const STEP_LEVEL: f64 = 0.01;

impl Vrc6Sound {
    fn write(&mut self, address: u16, value: u8) {
        let channel = (address >> 12) as usize - 9;
        match address & 0xFFF {
            3 => {
                self.halted = value & 1 != 0;
                self.period_shift = match value & 6 {
                    0 => 0,
                    2 => 4,
                    _ => 8,
                };
            }
            register => {
                self.registers[channel][register as usize] = value;
                if register == 2 && value & 0x80 == 0 {
                    self.steps[channel] = 0;
                    if channel == 2 {
                        self.accumulator = 0;
                    }
                }
            }
        }
    }

    fn clock(&mut self) {
        for channel in 0..3 {
            let [volume, low, high] = self.registers[channel];
            if high & 0x80 == 0 {
                continue;
            }
            if self.dividers[channel] > 0 {
                self.dividers[channel] -= 1;
                continue;
            }
            self.dividers[channel] = u16::from_be_bytes([high & 0xF, low]) >> self.period_shift;
            let step = &mut self.steps[channel];
            if channel < 2 {
                *step = (*step + 1) & 0xF;
                continue;
            }
            // Adds six times, every second step, then starts again
            *step = (*step + 1) % 14;
            if *step == 0 {
                self.accumulator = 0;
            } else if (*step).is_multiple_of(2) {
                self.accumulator = self.accumulator.wrapping_add(volume & 0x3F);
            }
        }
    }

    fn output(&self) -> u32 {
        let pulse = |channel: usize| {
            let [control, _, high] = self.registers[channel];
            let is_high = control & 0x80 != 0 || self.steps[channel] <= control >> 4 & 7;
            if high & 0x80 != 0 && is_high {
                control & 0xF
            } else {
                0
            }
        };
        pulse(0) as u32 + pulse(1) as u32 + (self.accumulator >> 3) as u32
    }

    /// The mean level during a number of CPU cycles
    fn level(&mut self, cycles: u32) -> f64 {
        let mut sum = 0;
        for _ in 0..cycles {
            if !self.halted {
                self.clock();
            }
            sum += self.output();
        }
        sum as f64 / cycles.max(1) as f64 * STEP_LEVEL
    }
}

/// VRC7 (85), with the FM chip DS1001 (Lagrange Point)
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Vrc7 {
    timer: VrcTimer,
    control: u8,
    sound: Ym2413,
    /// The last sample
    level: i16,
}

impl Default for Vrc7 {
    fn default() -> Self {
        Self {
            timer: VrcTimer::default(),
            control: 0,
            sound: Ym2413::new(Variant::Ds1001),
            level: 0,
        }
    }
}

/// The sound chip has its own clock, twice as fast as the CPU.
const FM_CLOCKS_PER_CYCLE: u32 = 2;
/// Volume of one step. A channel at its loudest is 15 dB above a pulse wave of the
/// console.
const FM_LEVEL: f64 = 0.0016;

impl Vrc7 {
    pub fn irq(&self) -> bool {
        self.timer.irq
    }

    pub fn clock(&mut self, cycles: u32) {
        self.timer.clock(cycles);
    }

    pub fn power_on(&self, banks: &mut Banks, ppu: &mut Ppu) {
        banks.set_prg(0xE000, 8, -1);
        ppu.set_mirroring(mirroring_of(self.control));
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        let is_silent = self.control & 0x40 != 0;
        match address & 0xF030 {
            0x9010 if !is_silent => return self.sound.write(0, value),
            0x9030 if !is_silent => return self.sound.write(1, value),
            0x9010 | 0x9030 => return,
            _ => {}
        }
        // The two games use different lines for the second register.
        let is_second = address & 0x18 != 0;
        let bank = value as i32;
        match (address & 0xF000, is_second) {
            (0x8000, _) => banks.set_prg(0x8000 + is_second as u16 * 0x2000, 8, bank & 0x3F),
            (0x9000, false) => banks.set_prg(0xC000, 8, bank & 0x3F),
            (0xA000..=0xD000, _) => {
                let window = ((address as usize >> 12) - 0xA) * 2 + is_second as usize;
                banks.set_chr(ppu, window * 0x400, 1, bank);
            }
            (0xE000, false) => {
                self.control = value;
                ppu.set_mirroring(mirroring_of(value));
                if value & 0x40 != 0 {
                    self.sound.reset();
                    self.level = 0;
                }
            }
            (0xE000, true) => self.timer.set_latch(value),
            (0xF000, false) => self.timer.set_control(value),
            (0xF000, true) => self.timer.acknowledge(),
            _ => {}
        }
    }

    pub fn low(&self) -> Low {
        if self.control & 0x80 != 0 {
            Low::Ram(0)
        } else {
            Low::Nothing
        }
    }

    /// The mean level during a number of CPU cycles
    pub fn sound(&mut self, cycles: u32) -> f64 {
        let mut sum = 0;
        for _ in 0..cycles {
            let level = &mut self.level;
            self.sound
                .run(FM_CLOCKS_PER_CYCLE, |sample| *level = sample.melody);
            sum += self.level as i32;
        }
        sum as f64 / cycles.max(1) as f64 * FM_LEVEL
    }
}

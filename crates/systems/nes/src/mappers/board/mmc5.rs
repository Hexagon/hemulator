//! MMC5 by Nintendo (5)
//!
//! It watches the bus of the PPU, so it knows which line is drawn, and it can
//! answer in place of the PPU's memory (see [`crate::expansion`]). It also has
//! RAM for the program area, a multiplier, 1 KB of memory of its own and sound.

use super::banks::Banks;
use super::Low;
use crate::cartridge::Mirroring;
use crate::expansion::{self, Split, CARTRIDGE_RAM, EMPTY};
use crate::ppu::Ppu;
use emu_core::apu::{Envelope, LengthCounter};

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Mmc5 {
    prg_mode: u8,
    /// $5113 to $5117
    prg: [u8; 5],
    chr_mode: u8,
    /// Eight banks for sprites, and four that the background repeats
    chr: [u16; 12],
    chr_high: u8,
    /// The banks of the background were written last
    background_last: bool,
    /// $5102 and $5103, which must have the right values for the RAM to change
    unlock: [u8; 2],
    ram_mode: u8,
    tables: u8,
    fill: [u8; 2],
    /// $5200 to $5202
    split: [u8; 3],
    irq_line: u8,
    irq_on: bool,
    irq_pending: bool,
    in_frame: bool,
    line: u8,
    factors: [u8; 2],
    sound: Sound,
}

impl Default for Mmc5 {
    fn default() -> Self {
        Self {
            prg_mode: 3,
            prg: [0, 0xFF, 0xFF, 0xFF, 0xFF],
            chr_mode: 0,
            chr: [0; 12],
            chr_high: 0,
            background_last: false,
            unlock: [0; 2],
            ram_mode: 0,
            tables: 0,
            fill: [0; 2],
            split: [0; 3],
            irq_line: 0,
            irq_on: false,
            irq_pending: false,
            in_frame: false,
            line: 0,
            factors: [0xFF; 2],
            sound: Sound::default(),
        }
    }
}

impl Mmc5 {
    pub fn power_on(&self, banks: &mut Banks, ppu: &mut Ppu) {
        self.select_prg(banks);
        self.select_chr(banks, ppu);
        self.connect(banks, ppu);
    }

    /// Tell the PPU how the cartridge answers, all of it
    pub fn connect(&self, banks: &Banks, ppu: &mut Ppu) {
        ppu.expand(banks.chr_rom.as_slice().into());
        self.show_background(banks, ppu);
        self.select_tables(ppu);
        expansion::set_fill(&mut ppu.vram, self.fill[0], self.fill[1]);
    }

    pub fn write(&mut self, address: u16, value: u8, banks: &mut Banks, ppu: &mut Ppu) {
        match address {
            0x5000..=0x5015 => self.sound.write(address, value),
            0x5100 => self.prg_mode = value & 3,
            0x5101 => self.chr_mode = value & 3,
            0x5102 | 0x5103 => self.unlock[address as usize & 1] = value & 3,
            0x5104 => self.ram_mode = value & 3,
            0x5105 => self.tables = value,
            0x5106 | 0x5107 => {
                self.fill[address as usize & 1] = value;
                expansion::set_fill(&mut ppu.vram, self.fill[0], self.fill[1]);
            }
            0x5113..=0x5117 => self.prg[address as usize - 0x5113] = value,
            0x5120..=0x512B => {
                let bank = (self.chr_high as u16) << 8 | value as u16;
                self.chr[address as usize - 0x5120] = bank;
                self.background_last = address >= 0x5128;
            }
            0x5130 => self.chr_high = value & 3,
            0x5200..=0x5202 => self.split[address as usize - 0x5200] = value,
            0x5203 => self.irq_line = value,
            0x5204 => self.irq_on = value & 0x80 != 0,
            0x5205 | 0x5206 => self.factors[address as usize - 0x5205] = value,
            // In the first two modes the chip takes a write only while a picture
            // is drawn. Games write it then, and this does not check it.
            0x5C00..=0x5FFF if self.ram_mode != 3 => {
                ppu.vram[expansion::RAM_START + address as usize % 0x400] = value;
            }
            _ => {}
        }
        match address {
            0x5100 | 0x5113..=0x5117 => self.select_prg(banks),
            0x5101 | 0x5120..=0x512B => {
                self.select_chr(banks, ppu);
                self.show_background(banks, ppu);
            }
            0x5104 | 0x5105 | 0x5130 | 0x5200..=0x5202 => self.select_tables(ppu),
            _ => {}
        }
    }

    pub fn read(&mut self, address: u16, ppu: &Ppu) -> Option<u8> {
        let product = || (self.factors[0] as u16 * self.factors[1] as u16).to_le_bytes();
        match address {
            0x5015 => Some(self.sound.status()),
            0x5204 => {
                let pending = std::mem::take(&mut self.irq_pending);
                Some((pending as u8) << 7 | (self.in_frame as u8) << 6)
            }
            0x5205 => Some(product()[0]),
            0x5206 => Some(product()[1]),
            0x5C00..=0x5FFF if self.ram_mode >= 2 => {
                Some(ppu.vram[expansion::RAM_START + address as usize % 0x400])
            }
            _ => None,
        }
    }

    /// The register that chooses what is at an address, and the size in windows
    /// of 8 KB of what it chooses
    fn prg_register(&self, address: u16) -> (usize, u8) {
        let window = address as usize / 0x2000 - 3;
        match (self.prg_mode, window) {
            (_, 0) => (0, 1),
            (0, _) => (4, 4),
            (1, 1 | 2) | (2, 1 | 2) => (2, 2),
            (1, _) => (4, 2),
            _ => (window, 1),
        }
    }

    fn select_prg(&self, banks: &mut Banks) {
        for address in [0x8000, 0xA000, 0xC000, 0xE000] {
            let (register, windows) = self.prg_register(address);
            // The lowest bits of a large bank come from the address
            let within = (address >> 13) as u8 & (windows - 1);
            let bank = self.prg[register] & 0x7F & !(windows - 1) | within;
            banks.set_prg(address, 8, bank as i32);
        }
    }

    /// The RAM at an address from $6000, if there is RAM and not ROM
    pub fn ram(&self, address: u16) -> Option<Low> {
        let (register, windows) = self.prg_register(address);
        let value = self.prg[register];
        if register == 4 || register > 0 && value & 0x80 != 0 {
            return None;
        }
        let within = (address >> 13) as u8 & (windows - 1);
        let bank = value & 7 & !(windows - 1) | within;
        Some(match self.unlock {
            [2, 1] => Low::Ram(bank),
            _ => Low::ReadOnlyRam(bank),
        })
    }

    /// The banks that eight windows show, where the last of `registers` is for
    /// the last window and larger banks use fewer of them
    fn chr_banks(&self, registers: &[u16]) -> [(usize, u16); 8] {
        let size = 8 >> self.chr_mode;
        std::array::from_fn(|window| {
            let register = window / size * size + size - 1;
            let bank = registers[register % registers.len()];
            (window % size, bank * size as u16)
        })
    }

    fn select_chr(&self, banks: &mut Banks, ppu: &mut Ppu) {
        for (window, (within, first)) in self.chr_banks(&self.chr[..8]).into_iter().enumerate() {
            banks.set_chr(ppu, window * 0x400, 1, first as i32 + within as i32);
        }
    }

    fn show_background(&self, banks: &Banks, ppu: &mut Ppu) {
        let Some(expansion) = &mut ppu.expansion else {
            return;
        };
        expansion.data_from_background = self.background_last;
        expansion.background.clear();
        // Banks of RAM are the same for both
        if banks.chr_rom.is_empty() {
            return;
        }
        let count = banks.chr_rom.len() / 0x400;
        for (within, first) in self.chr_banks(&self.chr[8..]) {
            let bank = (first as usize + within) % count;
            let shown = &banks.chr_rom[bank * 0x400..][..0x400];
            expansion.background.extend_from_slice(shown);
        }
    }

    fn select_tables(&self, ppu: &mut Ppu) {
        ppu.set_mirroring(Mirroring::PerTable(std::array::from_fn(|table| {
            match self.tables >> (table * 2) & 3 {
                // It is not a nametable when it is used as ordinary memory
                CARTRIDGE_RAM if self.ram_mode >= 2 => EMPTY,
                screen => screen,
            }
        })));
        if let Some(expansion) = &mut ppu.expansion {
            let [control, scroll, bank] = self.split;
            expansion.tile_attributes = self.ram_mode == 1;
            expansion.tile_bank_high = self.chr_high as usize;
            expansion.split = (control & 0x80 != 0 && self.ram_mode < 2).then_some(Split {
                on_right: control & 0x40 != 0,
                column: control as usize & 0x1F,
                scroll,
                bank: bank as usize,
            });
        }
    }

    /// The PPU begins a line of the picture, or has stopped drawing
    pub fn line(&mut self, drawing: bool) {
        if !drawing {
            self.in_frame = false;
        } else if !self.in_frame {
            self.in_frame = true;
            self.line = 0;
            self.irq_pending = false;
        } else {
            self.line = self.line.wrapping_add(1);
            self.irq_pending |= self.line == self.irq_line && self.irq_line != 0;
        }
    }

    pub fn irq(&self) -> bool {
        self.irq_on && self.irq_pending
    }

    pub fn sound(&mut self, cycles: u32) -> f64 {
        self.sound.level(cycles)
    }
}

/// Two pulse waves like those of the console but without its sweeps, and a level
/// that the program sets
#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
struct Sound {
    pulses: [Pulse; 2],
    level: u8,
    /// CPU cycles until the envelopes and the lengths step
    until_step: u16,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Pulse {
    control: u8,
    period: u16,
    divider: u16,
    step: u8,
    envelope: Envelope,
    length: LengthCounter,
}

impl Default for Pulse {
    fn default() -> Self {
        Self {
            control: 0,
            period: 0,
            divider: 0,
            step: 0,
            envelope: {
                let mut envelope = Envelope::new();
                envelope.set_params(15, false, 0);
                envelope
            },
            length: LengthCounter::new(),
        }
    }
}

/// A 240th of a second
const CYCLES_PER_STEP: u16 = 7457;
/// The pulses are as loud as those of the console
const PULSE_LEVEL: f64 = 0.01;
/// The full range of the level is that of the console's own
const PCM_LEVEL: f64 = 0.5 / 255.0;
/// Which eighths of its period a pulse is high in
const DUTIES: [u8; 4] = [0b0100_0000, 0b0110_0000, 0b0111_1000, 0b1001_1111];

impl Sound {
    fn write(&mut self, address: u16, value: u8) {
        match address {
            0x5000..=0x5007 => {
                self.pulses[address as usize >> 2 & 1].write(address & 3, value);
            }
            // A zero is not a level, but asks for an interrupt that no game uses
            0x5011 if value != 0 => self.level = value,
            0x5015 => {
                for (channel, pulse) in self.pulses.iter_mut().enumerate() {
                    pulse.length.set_enabled(value & (1 << channel) != 0);
                }
            }
            _ => {}
        }
    }

    fn status(&self) -> u8 {
        let on = |channel: usize| self.pulses[channel].length.is_active() as u8;
        on(0) | on(1) << 1
    }

    /// The mean level during a number of CPU cycles
    fn level(&mut self, cycles: u32) -> f64 {
        let mut sum = 0;
        for _ in 0..cycles {
            if self.until_step == 0 {
                self.until_step = CYCLES_PER_STEP;
                for pulse in &mut self.pulses {
                    pulse.envelope.clock();
                    pulse.length.clock();
                }
            }
            self.until_step -= 1;
            for pulse in &mut self.pulses {
                sum += pulse.clock() as u32;
            }
        }
        sum as f64 / cycles.max(1) as f64 * PULSE_LEVEL + self.level as f64 * PCM_LEVEL
    }
}

impl Pulse {
    fn write(&mut self, register: u16, value: u8) {
        match register {
            0 => {
                self.control = value;
                self.length.set_halt(value & 0x20 != 0);
                self.envelope.set_loop(value & 0x20 != 0);
                self.envelope.set_period(value & 0xF);
            }
            2 => self.period = self.period & 0x700 | value as u16,
            3 => {
                self.period = self.period & 0xFF | (value as u16 & 7) << 8;
                self.length.load(value >> 3);
                self.envelope.restart();
                self.step = 0;
            }
            _ => {}
        }
    }

    /// One CPU cycle, which is half a step of the divider
    fn clock(&mut self) -> u8 {
        if self.divider == 0 {
            self.divider = (self.period + 1) * 2;
            self.step = (self.step + 1) & 7;
        }
        self.divider -= 1;
        let high = DUTIES[self.control as usize >> 6] << self.step & 0x80 != 0;
        if !high || !self.length.is_active() {
            0
        } else if self.control & 0x10 != 0 {
            self.control & 0xF
        } else {
            self.envelope.level()
        }
    }
}

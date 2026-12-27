//! Namco 129 and 163 (19): nametables in the pattern ROM, a timer, and sound with
//! up to eight waves. The waves are in 128 bytes of RAM in the chip, which a
//! battery can keep.
//!
//! # References
//! - <https://www.nesdev.org/wiki/INES_Mapper_019>
//! - <https://www.nesdev.org/wiki/Namco_163_audio>

use super::banks::Banks;
use super::Low;
use crate::ppu::{Ppu, Table};

/// Banks from here on are the two screens of the console
const FIRST_SCREEN: u8 = 0xE0;
const LAST_COUNT: u16 = 0x7FFF;

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Namco163 {
    /// Banks of 1 KB: eight of patterns and the four nametables
    chr: [u8; 12],
    /// Halves of the pattern memory that show ROM for all banks
    only_rom: [bool; 2],
    /// Which 2 KB of the RAM at $6000 the program can write to
    unlocked: u8,
    counter: u16,
    counting: bool,
    pub irq: bool,
    sound: Sound,
}

impl Default for Namco163 {
    fn default() -> Self {
        let mut chr = std::array::from_fn(|window| window as u8);
        for (table, bank) in chr[8..].iter_mut().enumerate() {
            *bank = FIRST_SCREEN + (table as u8 & 1);
        }
        Self {
            chr,
            only_rom: [false; 2],
            unlocked: 0,
            counter: 0,
            counting: false,
            irq: false,
            sound: Sound::default(),
        }
    }
}

impl Namco163 {
    pub fn power_on(&self, banks: &mut Banks, ppu: &mut Ppu) {
        banks.set_prg(0xE000, 8, -1);
        self.connect(banks, ppu);
    }

    pub fn write(
        &mut self,
        submapper: u8,
        address: u16,
        value: u8,
        banks: &mut Banks,
        ppu: &mut Ppu,
    ) {
        let bank = value as i32 & 0x3F;
        match address & 0xF800 {
            0x4800 => self.sound.write(value),
            0x5000 => {
                self.counter = self.counter & 0x7F00 | value as u16;
                self.irq = false;
            }
            0x5800 => {
                self.counter = self.counter & 0xFF | (value as u16 & 0x7F) << 8;
                self.counting = value & 0x80 != 0;
                self.irq = false;
            }
            0x8000..=0xD800 => {
                self.chr[(address as usize - 0x8000) >> 11] = value;
                self.select_chr(banks, ppu);
            }
            0xE000 => {
                banks.set_prg(0x8000, 8, bank);
                // The boards of submapper 2 do not connect the sound
                self.sound.is_off = value & 0x40 != 0 || submapper == 2;
            }
            0xE800 => {
                banks.set_prg(0xA000, 8, bank);
                self.only_rom = [value & 0x40 != 0, value & 0x80 != 0];
                self.select_chr(banks, ppu);
            }
            0xF000 => banks.set_prg(0xC000, 8, bank),
            0xF800 => {
                self.unlocked = if value >> 4 == 4 { !value & 0xF } else { 0 };
                self.sound.address = value & 0x7F;
                self.sound.steps_address = value & 0x80 != 0;
            }
            _ => {}
        }
    }

    pub fn read(&mut self, address: u16) -> Option<u8> {
        match address & 0xF800 {
            0x4800 => Some(self.sound.read()),
            0x5000 => Some(self.counter as u8),
            0x5800 => Some((self.counting as u8) << 7 | (self.counter >> 8) as u8),
            _ => None,
        }
    }

    pub fn low(&self, address: u16) -> Low {
        if self.unlocked >> (address >> 11 & 3) & 1 != 0 {
            Low::Ram(0)
        } else {
            Low::ReadOnlyRam(0)
        }
    }

    /// The screen of the console that a window of the patterns shows, if any
    fn screen(&self, window: usize) -> Option<u8> {
        let bank = self.chr[window];
        let is_screen = bank >= FIRST_SCREEN && !self.only_rom[window / 4];
        is_screen.then_some(bank & 1)
    }

    fn select_chr(&self, banks: &mut Banks, ppu: &mut Ppu) {
        for window in (0..8).filter(|&window| self.screen(window).is_none()) {
            banks.set_chr(ppu, window * 0x400, 1, self.chr[window] as i32);
        }
        self.connect(banks, ppu);
    }

    /// Give the PPU pattern ROM in place of nametables, and the other way round
    pub fn connect(&self, banks: &Banks, ppu: &mut Ppu) {
        let tables = std::array::from_fn(|table| match self.chr[8 + table] {
            bank @ FIRST_SCREEN.. => Table::Screen(bank & 1),
            bank => Table::Rom(banks.chr_bank(bank as usize)),
        });
        ppu.connect_tables(tables, std::array::from_fn(|window| self.screen(window)));
    }

    pub fn clock(&mut self, cycles: u32) {
        if self.counting && self.counter < LAST_COUNT {
            let count = self.counter as u32 + cycles;
            self.counter = count.min(LAST_COUNT as u32) as u16;
            self.irq = self.counter == LAST_COUNT;
        }
    }

    pub fn sound(&mut self, submapper: u8, cycles: u32) -> f64 {
        self.sound.level(cycles) * step_level(submapper)
    }

    /// The RAM in the chip, without what it changes by itself while it plays
    pub fn ram(&self) -> [u8; RAM_SIZE] {
        let mut ram = self.sound.ram;
        for channel in self.sound.channels() {
            if !self.sound.is_off && self.sound.frequency(channel) != 0 {
                for register in PHASE {
                    ram[channel + register] = 0;
                }
            }
        }
        ram
    }

    pub fn load_ram(&mut self, contents: &[u8]) {
        for (byte, &saved) in self.sound.ram.iter_mut().zip(contents) {
            *byte = saved;
        }
    }
}

pub const RAM_SIZE: usize = 0x80;
/// CPU cycles that the chip needs for a channel. It does one after the other.
const CYCLES_PER_CHANNEL: u8 = 15;
/// The registers of a channel that have its position in the wave
const PHASE: [usize; 3] = [1, 3, 5];

/// Volume of one step. The boards differ in how loud a wave is beside one of the
/// console's: 12, 16.5 or 18.75 dB louder.
fn step_level(submapper: u8) -> f64 {
    let louder = match submapper {
        4 => 6.7,
        5 => 8.7,
        _ => 4.0,
    };
    // A square wave goes from -8 to 7 at volume 15, and one of the console's from
    // 0 to 0.15
    louder * 0.15 / 225.0
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
struct Sound {
    /// Samples of 4 bits, and from $40 on 8 bytes of registers for each channel
    #[serde(with = "emu_core::serde_state::blob_inline")]
    ram: [u8; RAM_SIZE],
    address: u8,
    steps_address: bool,
    is_off: bool,
    /// CPU cycles until the next channel
    wait: u8,
    /// How many channels before the last one it is at
    turn: u8,
    /// What each channel gives, the last one first
    outputs: [i16; 8],
}

impl Default for Sound {
    fn default() -> Self {
        Self {
            ram: [0; RAM_SIZE],
            address: 0,
            steps_address: false,
            is_off: false,
            wait: 0,
            turn: 0,
            outputs: [0; 8],
        }
    }
}

impl Sound {
    fn step_address(&mut self) -> usize {
        let address = self.address;
        if self.steps_address {
            self.address = (address + 1) & 0x7F;
        }
        address as usize & 0x7F
    }

    fn write(&mut self, value: u8) {
        let address = self.step_address();
        self.ram[address] = value;
    }

    fn read(&mut self) -> u8 {
        let address = self.step_address();
        self.ram[address]
    }

    /// Where the registers of the channels that play are, the last one first
    fn channels(&self) -> impl Iterator<Item = usize> {
        let count = (self.ram[0x7F] as usize >> 4 & 7) + 1;
        (0..count).map(|turn| 0x78 - turn * 8)
    }

    fn frequency(&self, channel: usize) -> u32 {
        let register = |index: usize| self.ram[channel + index] as u32;
        register(0) | register(2) << 8 | (register(4) & 3) << 16
    }

    fn clock_channel(&mut self, channel: usize) -> i16 {
        let phase = PHASE.map(|register| self.ram[channel + register]);
        let phase = u32::from_le_bytes([phase[0], phase[1], phase[2], 0]);
        let length = 0x100 - (self.ram[channel + 4] as u32 & 0xFC);
        let phase = (phase + self.frequency(channel)) % (length << 16);
        for (register, byte) in PHASE.into_iter().zip(phase.to_le_bytes()) {
            self.ram[channel + register] = byte;
        }
        let position = (phase >> 16) as u8;
        let position = position.wrapping_add(self.ram[channel + 6]) as usize;
        let sample = self.ram[position / 2] >> (position % 2 * 4) & 0xF;
        (sample as i16 - 8) * (self.ram[channel + 7] as i16 & 0xF)
    }

    /// The mean level during a number of CPU cycles. The chip gives the channels
    /// one after the other, too fast to hear, which is the mean of them.
    fn level(&mut self, cycles: u32) -> f64 {
        if self.is_off {
            return 0.0;
        }
        let mut sum = 0.0;
        for _ in 0..cycles {
            let count = self.channels().count();
            if self.wait == 0 {
                self.wait = CYCLES_PER_CHANNEL;
                self.turn = (self.turn + 1) % count as u8;
                let turn = self.turn as usize;
                self.outputs[turn] = self.clock_channel(0x78 - turn * 8);
            }
            self.wait -= 1;
            let total: i16 = self.outputs[..count].iter().sum();
            sum += total as f64 / count as f64;
        }
        sum / cycles.max(1) as f64
    }
}

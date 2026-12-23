//! DPC+: Pitfall II's display processor chip as homebrew games would have
//! liked it.
//!
//! The image has a 3 KB driver, six 4 KB banks, 4 KB of display data and 1 KB
//! of note frequencies. The driver copies the last two to RAM, where eight
//! data fetchers read the display data. Unlike those of the original chip they
//! count up, can write, and have a second pointer that moves by fractions of a
//! byte. There are three music voices with waveforms, a 32 bit random number
//! generator, and calls to ARM code.
//!
//! Registers are read at $1000-$1027 and written at $1028-$107F. Bits 0-2
//! select the fetcher. In fast fetch mode, `LDA #n` reads register n in two
//! cycles instead of four.
//!
//! # References
//!
//! - `DPCplus.h`, the register definitions for programmers (batari Basic)
//! - Stella, for the behaviour of the drivers' versions

use super::harmony::{word, Entry, Microcontroller, RAM_BASE};
use serde::{Deserialize, Serialize};

const LDA_IMMEDIATE: u8 = 0xA9;

pub const IMAGE_SIZE: usize = 0x8000;
/// Offsets in the image
const DRIVER_SIZE: usize = 0x0C00;
const BANKS: usize = DRIVER_SIZE;
const DATA: usize = BANKS + 6 * 0x1000;
/// Offset of the display data and the note frequencies in RAM
const DISPLAY: usize = 0x0C00;
const NOTES: usize = DISPLAY + 0x1000;
const RAM_SIZE: usize = 0x2000;

const FIRST_BANK_HOTSPOT: u16 = 0xFF6;
const LAST_BANK_HOTSPOT: u16 = 0xFFB;
const START_BANK: usize = 5;

const ENTRY: Entry = Entry {
    start: DRIVER_SIZE as u32 + 8,
    stack: RAM_BASE + 0x1FFC,
    link: DRIVER_SIZE as u32,
};

/// ARM clocks per byte of the driver's functions to copy and to fill
const COPY_CLOCKS: u32 = 9;
const FILL_CLOCKS: u32 = 6;

/// "DPC+"
const RANDOM_SEED: u32 = 0x2B43_5044;
const RANDOM_TAPS: u32 = 0x10AD_AB1E;

/// Drivers that clear the fraction of a pointer when its low byte is written
/// (MD5). The others leave it, so that a picture jitters if the game does not
/// write the increment for every frame.
const CLEARING_DRIVERS: [[u8; 16]; 2] = [
    0x5f80b5a5adbe483addc3f6e6f1b472f8_u128.to_be_bytes(),
    0x8dd73b44fd11c488326ce507cbeb19d1_u128.to_be_bytes(),
];

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Fetcher {
    /// 12 bit pointer into the display data
    pointer: u16,
    top: u8,
    bottom: u8,
    /// The second pointer, with 8 more bits of fraction
    fractional: u32,
    increment: u8,
}

impl Fetcher {
    fn advance(&mut self) -> usize {
        let pointer = self.pointer;
        self.pointer = (pointer + 1) & 0xFFF;
        pointer as usize
    }

    fn step_back(&mut self) -> usize {
        self.pointer = self.pointer.wrapping_sub(1) & 0xFFF;
        self.pointer as usize
    }

    fn advance_fractional(&mut self) -> usize {
        let pointer = self.fractional >> 8;
        self.fractional = (self.fractional + self.increment as u32) & 0xF_FFFF;
        pointer as usize
    }

    /// $FF between the top and the bottom of the window, otherwise 0
    fn window(&self) -> u8 {
        let height = self.top.wrapping_sub(self.bottom);
        let position = self.top.wrapping_sub(self.pointer as u8);
        if position > height {
            0xFF
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Voice {
    counter: u32,
    frequency: u32,
    waveform: u8,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct DpcPlus {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    bank: usize,
    fetchers: [Fetcher; 8],
    clears_fraction: bool,
    voices: [Voice; 3],
    random: u32,
    fast_fetch: bool,
    /// Address of the operand if the last byte read was an LDA #
    operand: Option<u16>,
    parameters: [u8; 8],
    parameter_count: usize,
    arm: Microcontroller,
}

/// Images can lack the start of the driver.
pub fn pad(rom: &mut Vec<u8>) {
    let missing = IMAGE_SIZE.saturating_sub(rom.len());
    rom.splice(..0, std::iter::repeat_n(0, missing));
    rom.truncate(IMAGE_SIZE);
}

impl DpcPlus {
    /// `rom` must have been [padded](pad).
    pub fn new(rom: &[u8]) -> Self {
        use md5::{Digest, Md5};
        let driver: [u8; 16] = Md5::digest(&rom[..DRIVER_SIZE]).into();
        let mut ram = vec![0; RAM_SIZE];
        ram[DISPLAY..].copy_from_slice(&rom[DATA..]);
        Self {
            ram,
            bank: START_BANK,
            fetchers: Default::default(),
            clears_fraction: CLEARING_DRIVERS.contains(&driver),
            voices: Default::default(),
            random: RANDOM_SEED,
            fast_fetch: false,
            operand: None,
            parameters: [0; 8],
            parameter_count: 0,
            arm: Default::default(),
        }
    }

    pub fn bank(&self) -> usize {
        self.bank
    }

    /// One CPU cycle. During a call of ARM code, returns the volume that the
    /// driver has the 6507 write to AUDV0, if it does.
    #[inline]
    pub fn tick(&mut self, cpu_clock: u32) -> Option<u8> {
        let tick = self.arm.tick(cpu_clock);
        for _ in 0..tick.steps {
            for voice in &mut self.voices {
                voice.counter = voice.counter.wrapping_add(voice.frequency);
            }
        }
        tick.writes_volume.then(|| self.amplitude())
    }

    /// Whether the 6507 waits for ARM code
    pub fn is_busy(&self) -> bool {
        self.arm.is_busy()
    }

    pub fn peek(&self, addr: u16, rom: &[u8]) -> u8 {
        rom[BANKS + self.bank * 0x1000 + (addr as usize & 0xFFF)]
    }

    pub fn read(&mut self, addr: u16, rom: &[u8]) -> u8 {
        let addr = addr & 0xFFF;
        let val = self.peek(addr, rom);
        let is_operand = self.operand.take() == Some(addr);
        if addr < 0x28 {
            return self.read_register(addr as u8);
        }
        if is_operand && val < 0x28 {
            return self.read_register(val);
        }
        self.switch_bank(addr);
        if self.fast_fetch && val == LDA_IMMEDIATE {
            self.operand = Some(addr + 1);
        }
        val
    }

    fn switch_bank(&mut self, addr: u16) {
        if let FIRST_BANK_HOTSPOT..=LAST_BANK_HOTSPOT = addr {
            self.bank = (addr - FIRST_BANK_HOTSPOT) as usize;
        }
    }

    fn read_register(&mut self, register: u8) -> u8 {
        let index = register as usize & 7;
        let fetcher = &mut self.fetchers[index];
        match register >> 3 {
            0 => match index {
                0 => {
                    let taps = if self.random >> 10 & 1 != 0 {
                        RANDOM_TAPS
                    } else {
                        0
                    };
                    self.random = self.random.rotate_right(11) ^ taps;
                    self.random as u8
                }
                1 => {
                    let taps = if self.random >> 31 != 0 {
                        RANDOM_TAPS
                    } else {
                        0
                    };
                    self.random = (self.random ^ taps).rotate_left(11);
                    self.random as u8
                }
                2..=4 => (self.random >> (8 * (index - 1))) as u8,
                5 => self.amplitude(),
                _ => 0,
            },
            1 => self.ram[DISPLAY + fetcher.advance()],
            2 => {
                let mask = fetcher.window();
                self.ram[DISPLAY + fetcher.advance()] & mask
            }
            3 => self.ram[DISPLAY + fetcher.advance_fractional()],
            4 if index < 4 => fetcher.window(),
            _ => 0,
        }
    }

    /// Sum of the music voices
    fn amplitude(&self) -> u8 {
        self.voices.iter().fold(0, |sum, voice| {
            let sample = voice.waveform as usize * 32 + (voice.counter >> 27) as usize;
            sum.wrapping_add(self.ram[DISPLAY + sample])
        })
    }

    pub fn write(&mut self, addr: u16, val: u8, rom: &[u8]) {
        let addr = addr & 0xFFF;
        self.operand = None;
        if !(0x28..0x80).contains(&addr) {
            self.switch_bank(addr);
            return;
        }
        let index = addr as usize & 7;
        let fetcher = &mut self.fetchers[index];
        match addr >> 3 {
            0x05 => {
                let fraction = if self.clears_fraction { 0 } else { 0xFF };
                fetcher.fractional = fetcher.fractional & (0xF_0000 | fraction) | (val as u32) << 8;
            }
            0x06 => {
                fetcher.fractional = fetcher.fractional & 0xFFFF | (val as u32 & 0x0F) << 16;
            }
            0x07 => {
                fetcher.increment = val;
                fetcher.fractional &= !0xFF;
            }
            0x08 => fetcher.top = val,
            0x09 => fetcher.bottom = val,
            0x0A => fetcher.pointer = fetcher.pointer & 0xF00 | val as u16,
            0x0B => match index {
                0 => self.fast_fetch = val == 0,
                1 => {
                    if let Some(parameter) = self.parameters.get_mut(self.parameter_count) {
                        *parameter = val;
                        self.parameter_count += 1;
                    }
                }
                2 => self.call_function(val, rom),
                5..=7 => self.voices[index - 5].waveform = val & 0x7F,
                _ => {}
            },
            0x0C => self.ram[DISPLAY + fetcher.step_back()] = val,
            0x0D => fetcher.pointer = fetcher.pointer & 0xFF | (val as u16 & 0x0F) << 8,
            0x0E => match index {
                0 => self.random = RANDOM_SEED,
                1..=4 => {
                    let shift = 8 * (index - 1);
                    self.random = self.random & !(0xFF << shift) | (val as u32) << shift;
                }
                _ => {
                    self.voices[index - 5].frequency = word(&self.ram, NOTES + val as usize * 4);
                }
            },
            _ => self.ram[DISPLAY + fetcher.advance()] = val,
        }
    }

    fn call_function(&mut self, function: u8, rom: &[u8]) {
        let [low, high, fetcher, count, ..] = self.parameters;
        let start = self.fetchers[fetcher as usize & 7].pointer as usize;
        let source = u16::from_le_bytes([low, high]) as usize;
        match function {
            0 => {
                self.parameter_count = 0;
                self.arm.wait(0, false);
            }
            // Copy from ROM, or fill, at the pointer of a fetcher
            1 | 2 => {
                for i in 0..count as usize {
                    self.ram[DISPLAY + ((start + i) & 0xFFF)] = match function {
                        1 => rom.get(BANKS + source + i).copied().unwrap_or(0),
                        _ => low,
                    };
                }
                self.parameter_count = 0;
                let clocks = [COPY_CLOCKS, FILL_CLOCKS][function as usize - 1];
                self.arm.wait(count as u32 * clocks, false);
            }
            // ARM code; with 254 the music goes on during the call
            254 | 255 => {
                let sound = function == 254;
                self.arm.call(rom, &mut self.ram, ENTRY, sound, |_, _| None)
            }
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const CYCLES_PER_SECOND: u32 = 1_193_182;
    const RANDOM_NEXT: u16 = 0x00;
    const RANDOM_PRIOR: u16 = 0x01;
    const AMPLITUDE: u16 = 0x05;
    const DATA0: u16 = 0x08;
    const WINDOWED0: u16 = 0x10;
    const FRACTIONAL0: u16 = 0x18;
    const FLAG0: u16 = 0x20;
    const FRACTION_LOW: u16 = 0x28;
    const FRACTION_HIGH: u16 = 0x30;
    const INCREMENT: u16 = 0x38;
    const TOP: u16 = 0x40;
    const BOTTOM: u16 = 0x48;
    const LOW: u16 = 0x50;
    const FAST_FETCH: u16 = 0x58;
    const PARAMETER: u16 = 0x59;
    const CALL: u16 = 0x5A;
    const WAVEFORM: u16 = 0x5D;
    const PUSH: u16 = 0x60;
    const HIGH: u16 = 0x68;
    const NOTE: u16 = 0x75;
    const WRITE: u16 = 0x78;

    fn image() -> Vec<u8> {
        let mut rom = vec![0; IMAGE_SIZE];
        for (i, val) in rom[DATA..].iter_mut().enumerate() {
            *val = (i % 251) as u8;
        }
        rom
    }

    #[test]
    fn random_numbers_go_both_ways() {
        let rom = image();
        let mut dpc = DpcPlus::new(&rom);
        let first: Vec<u8> = (0..20).map(|_| dpc.read(RANDOM_NEXT, &rom)).collect();
        let mut back: Vec<u8> = (0..19).map(|_| dpc.read(RANDOM_PRIOR, &rom)).collect();
        back.reverse();
        assert_eq!(first[..19], back);
        assert_eq!(dpc.read(RANDOM_PRIOR, &rom), RANDOM_SEED as u8);
    }

    #[test]
    fn fetchers_count_up_and_write() {
        let rom = image();
        let mut dpc = DpcPlus::new(&rom);
        dpc.write(LOW | 3, 0xFF, &rom);
        dpc.write(HIGH | 3, 0xF1, &rom);
        assert_eq!(dpc.read(DATA0 | 3, &rom), (0x1FF % 251) as u8);
        dpc.write(WRITE | 3, 0xAA, &rom);
        dpc.write(PUSH | 3, 0xBB, &rom);
        dpc.write(PUSH | 3, 0xCC, &rom);
        assert_eq!(dpc.read(DATA0 | 3, &rom), 0xCC);
        assert_eq!(dpc.read(DATA0 | 3, &rom), 0xBB);
    }

    #[test]
    fn window_masks_data() {
        let mut rom = image();
        rom[DATA..DATA + 0x100].fill(0x55);
        let mut dpc = DpcPlus::new(&rom);
        dpc.write(TOP, 3, &rom);
        dpc.write(BOTTOM, 6, &rom);
        let read: Vec<u8> = (0..9).map(|_| dpc.read(WINDOWED0, &rom)).collect();
        assert_eq!(read, [0, 0, 0, 0, 0x55, 0x55, 0, 0, 0]);
        assert_eq!(dpc.read(FLAG0, &rom), 0);
    }

    #[test]
    fn fractional_pointer() {
        let rom = image();
        let mut dpc = DpcPlus::new(&rom);
        dpc.write(FRACTION_LOW, 0x10, &rom);
        dpc.write(FRACTION_HIGH, 0, &rom);
        dpc.write(INCREMENT, 0x80, &rom);
        let mut read = || dpc.read(FRACTIONAL0, &rom);
        assert_eq!([read(), read(), read(), read()], [0x10, 0x10, 0x11, 0x11]);
        read();
        // Only some drivers clear the fraction
        for (clears, next) in [(false, 0x11), (true, 0x10)] {
            let mut dpc = dpc.clone();
            dpc.clears_fraction = clears;
            dpc.write(FRACTION_LOW, 0x10, &rom);
            dpc.read(FRACTIONAL0, &rom);
            assert_eq!(dpc.read(FRACTIONAL0, &rom), next);
        }
    }

    #[test]
    fn fast_fetch_replaces_immediate_operands() {
        let mut rom = image();
        let bank = BANKS + START_BANK * 0x1000;
        rom[bank + 0x100..][..4].copy_from_slice(&[0xA9, DATA0 as u8, 0xA9, 0x28]);
        rom[DATA] = 0x77;
        let mut dpc = DpcPlus::new(&rom);
        let fetch = |dpc: &mut DpcPlus, addr| [dpc.read(addr, &rom), dpc.read(addr + 1, &rom)];
        assert_eq!(fetch(&mut dpc, 0x100), [0xA9, DATA0 as u8]);
        dpc.write(FAST_FETCH, 0, &rom);
        assert_eq!(fetch(&mut dpc, 0x100), [0xA9, 0x77]);
        assert_eq!(fetch(&mut dpc, 0x102), [0xA9, 0x28]);
        dpc.write(FAST_FETCH, 1, &rom);
        assert_eq!(fetch(&mut dpc, 0x100), [0xA9, DATA0 as u8]);
    }

    #[test]
    fn functions_copy_and_fill() {
        let mut rom = image();
        rom[BANKS + 0x1234..][..3].copy_from_slice(&[1, 2, 3]);
        let mut dpc = DpcPlus::new(&rom);
        dpc.write(LOW | 2, 0x40, &rom);
        for (function, expected) in [(1, [1, 2, 3, 0x43]), (2, [0x34, 0x34, 0x34, 0x43])] {
            for parameter in [0x34, 0x12, 2, 3] {
                dpc.write(PARAMETER, parameter, &rom);
            }
            dpc.write(CALL, function, &rom);
            assert_eq!(dpc.ram[DISPLAY + 0x40..][..4], expected);
        }
    }

    #[test]
    fn music_follows_the_note() {
        let mut rom = image();
        // Waveform 1 is a square wave, and note 2 has a period of 20 samples
        rom[DATA + 32..][..32].fill(0);
        rom[DATA + 48..][..16].fill(5);
        rom[DATA..][..32].fill(0);
        rom[DATA + 0x1000 + 8..][..4].copy_from_slice(&(u32::MAX / 20).to_le_bytes());
        let mut dpc = DpcPlus::new(&rom);
        dpc.write(WAVEFORM, 1, &rom);
        dpc.write(NOTE, 2, &rom);
        let mut edges = 0;
        let mut last = 0;
        for _ in 0..CYCLES_PER_SECOND / 10 {
            dpc.tick(CYCLES_PER_SECOND);
            let level = dpc.read(AMPLITUDE, &rom);
            edges += (level != last) as u32;
            last = level;
        }
        // 1 kHz for a tenth of a second
        assert!((198..=201).contains(&edges), "{edges}");
    }

    #[test]
    fn short_images_lack_the_driver() {
        let mut rom = vec![7; 0x7400];
        pad(&mut rom);
        assert_eq!(rom.len(), IMAGE_SIZE);
        assert_eq!(rom[DRIVER_SIZE - 1..=DRIVER_SIZE], [0, 7]);
    }
}

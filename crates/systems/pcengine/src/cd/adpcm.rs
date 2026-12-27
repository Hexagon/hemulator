//! Sampled sound of the CD-ROM unit: 64 KB of RAM and an MSM5205
//!
//! The registers from `$1808` set the addresses for reading and writing and a length. A
//! program reads and writes the RAM byte by byte, the drive can write to it on its own,
//! and playing takes a byte for two samples. Reads and samples count the length down,
//! writes count it up.

use emu_core::apu::Msm5205;
use serde::{Deserialize, Serialize};

const RAM_SIZE: usize = 0x1_0000;
/// The length has 17 bits.
const MAX_LENGTH: u32 = 0x1_FFFF;
/// Below this, the flag for the half is set.
const HALF: u32 = 0x8000;

/// Bits of the control register `$180D`
pub mod control {
    pub const WRITE_CLOCK: u8 = 0x01;
    pub const SET_WRITE: u8 = 0x02;
    pub const READ_CLOCK: u8 = 0x04;
    pub const SET_READ: u8 = 0x08;
    pub const SET_LENGTH: u8 = 0x10;
    pub const PLAY: u8 = 0x20;
    /// Stop at the end.
    pub const STOP: u8 = 0x40;
    pub const RESET: u8 = 0x80;
}

/// Bits of the status register `$180C`
pub mod status {
    pub const END: u8 = 0x01;
    pub const WRITING: u8 = 0x04;
    pub const PLAYING: u8 = 0x08;
    pub const READING: u8 = 0x80;
}

/// Master clocks that the RAM needs for a byte. Programs that count cycles leave 30 of the
/// processor for reading and 22 for writing.
const READ_CLOCKS: u64 = 28 * 3;
const WRITE_CLOCKS: u64 = 20 * 3;

/// The part of the unit for sampled sound
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Adpcm {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    /// What the program wrote to `$1808` and `$1809`
    address: u16,
    read_address: u16,
    write_address: u16,
    length: u32,
    control: u8,
    /// Register `$180E`
    rate: u8,
    /// The byte that the next read gets
    buffer: u8,
    /// Until when the RAM is busy
    read_end: u64,
    write_end: u64,
    is_at_end: bool,
    is_below_half: bool,
    is_playing: bool,
    /// The byte that plays, if its second half is left
    second: Option<u8>,
    chip: Msm5205,
}

impl Default for Adpcm {
    fn default() -> Self {
        Self {
            ram: vec![0; RAM_SIZE],
            address: 0,
            read_address: 0,
            write_address: 0,
            length: 0,
            control: 0,
            rate: 0,
            buffer: 0,
            read_end: 0,
            write_end: 0,
            is_at_end: false,
            is_below_half: false,
            is_playing: false,
            second: None,
            chip: Msm5205::default(),
        }
    }
}

impl Adpcm {
    /// Whether the memory has its size, for a state from a file
    pub fn is_valid(&self) -> bool {
        self.ram.len() == RAM_SIZE
    }

    fn has(&self, bit: u8) -> bool {
        self.control & bit != 0
    }

    pub fn is_at_end(&self) -> bool {
        self.is_at_end
    }

    pub fn is_below_half(&self) -> bool {
        self.is_below_half
    }

    /// The output, with 12 bits
    pub fn signal(&self) -> i16 {
        self.chip.signal()
    }

    /// The sample rate is 32 kHz divided by this.
    pub fn divider(&self) -> u32 {
        16 - u32::from(self.rate & 0xF)
    }

    pub fn set_rate(&mut self, val: u8) {
        self.rate = val;
    }

    pub fn control(&self) -> u8 {
        self.control
    }

    pub fn status(&self, now: u64) -> u8 {
        let mut val = 0;
        for (is_set, bit) in [
            (self.is_at_end, status::END),
            (now < self.write_end, status::WRITING),
            (self.is_playing, status::PLAYING),
            (now < self.read_end, status::READING),
        ] {
            if is_set {
                val |= bit;
            }
        }
        val
    }

    pub fn set_address_low(&mut self, val: u8) {
        self.address = self.address & 0xFF00 | u16::from(val);
        self.load_length();
    }

    pub fn set_address_high(&mut self, val: u8) {
        self.address = self.address & 0xFF | u16::from(val) << 8;
        self.load_length();
    }

    fn load_length(&mut self) {
        if self.has(control::SET_LENGTH) {
            self.length = self.address.into();
            self.is_at_end = false;
        }
    }

    pub fn set_control(&mut self, val: u8) {
        let rising = val & !self.control;
        self.control = val;
        // The address counters load on a clock: the program gives one with the bit for
        // it, or by the next access.
        if self.has(control::SET_WRITE) && rising & (control::SET_WRITE | control::WRITE_CLOCK) != 0
        {
            self.write_address = self.loaded(control::WRITE_CLOCK);
        }
        if self.has(control::SET_READ) && rising & (control::SET_READ | control::READ_CLOCK) != 0 {
            self.read_address = self.loaded(control::READ_CLOCK);
        }
        self.load_length();
        if self.has(control::RESET) {
            *self = Self {
                ram: std::mem::take(&mut self.ram),
                address: self.address,
                control: self.control,
                rate: self.rate,
                ..Self::empty()
            };
        }
    }

    /// Everything at 0, without the RAM
    fn empty() -> Self {
        Self {
            ram: Vec::new(),
            ..Self::default()
        }
    }

    fn loaded(&self, clock: u8) -> u16 {
        self.address.wrapping_sub(u16::from(!self.has(clock)))
    }

    // --- The RAM ---

    fn fetch(&mut self) -> u8 {
        let val = self.ram[usize::from(self.read_address)];
        self.read_address = self.read_address.wrapping_add(1);
        val
    }

    /// What the next read gets
    pub fn peek(&self) -> u8 {
        self.buffer
    }

    /// The program reads the byte from the last time, and the next one follows.
    pub fn read(&mut self, now: u64) -> u8 {
        let val = self.buffer;
        self.buffer = self.fetch();
        self.read_end = now + READ_CLOCKS;
        if self.length == 0 {
            self.is_at_end = !self.has(control::SET_LENGTH);
            self.is_below_half = false;
        } else {
            self.is_below_half = self.length < HALF;
            self.length -= 1;
        }
        val
    }

    pub fn write(&mut self, val: u8, now: u64) {
        self.ram[usize::from(self.write_address)] = val;
        self.write_address = self.write_address.wrapping_add(1);
        self.write_end = now + WRITE_CLOCKS;
        self.is_below_half = self.length < HALF;
        self.length = (self.length + 1).min(MAX_LENGTH);
    }

    /// When the RAM can take the next byte
    pub fn write_end(&self) -> u64 {
        self.write_end
    }

    // --- Playing ---

    /// The time of one sample is over.
    pub fn next_sample(&mut self) {
        if self.is_playing && !self.has(control::PLAY) {
            self.is_playing = false;
            self.second = None;
            self.chip.reset();
        }
        if !self.is_playing {
            let stays_at_end = self.has(control::STOP) && self.is_at_end;
            self.is_playing = self.has(control::PLAY) && !stays_at_end;
        }
        if !self.is_playing {
            return;
        }
        if let Some(val) = self.second.take() {
            self.chip.decode(val);
            return;
        }
        if self.length == 0 {
            self.is_at_end = !self.has(control::SET_LENGTH);
            if self.has(control::STOP) {
                self.is_playing = false;
                self.chip.reset();
                return;
            }
            self.is_below_half = false;
        } else {
            self.is_below_half = self.length < HALF;
            self.length -= 1;
        }
        let val = self.fetch();
        self.chip.decode(val >> 4);
        self.second = Some(val);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(adpcm: &mut Adpcm, address: u16, bits: u8) {
        let [low, high] = address.to_le_bytes();
        adpcm.set_address_low(low);
        adpcm.set_address_high(high);
        adpcm.set_control(bits);
        adpcm.set_control(0);
    }

    fn with_data(data: &[u8]) -> Adpcm {
        let mut adpcm = Adpcm::default();
        set(
            &mut adpcm,
            0x1234,
            control::SET_WRITE | control::WRITE_CLOCK,
        );
        data.iter().for_each(|&val| adpcm.write(val, 0));
        adpcm
    }

    #[test]
    fn bytes_are_read_with_a_delay() {
        let mut adpcm = with_data(&[1, 2, 3]);
        assert_eq!(adpcm.ram[0x1233..0x1237], [0, 1, 2, 3]);
        // With the clock the first byte is the second that is read, without it the third.
        for (clock, skipped) in [(control::READ_CLOCK, 1), (0, 2)] {
            set(&mut adpcm, 0x1234, control::SET_READ | clock);
            (0..skipped).for_each(|_| {
                adpcm.read(0);
            });
            let read: Vec<u8> = (0..3).map(|_| adpcm.read(0)).collect();
            assert_eq!(read, [1, 2, 3]);
        }
    }

    #[test]
    fn accesses_take_time() {
        let mut adpcm = Adpcm::default();
        adpcm.write(1, 1000);
        adpcm.read(1010);
        assert_eq!(adpcm.status(1000 + WRITE_CLOCKS - 1), 0x84);
        assert_eq!(adpcm.status(1000 + WRITE_CLOCKS), 0x80);
        assert_eq!(adpcm.status(1010 + READ_CLOCKS), 0);
    }

    #[test]
    fn length_and_flags() {
        let mut adpcm = Adpcm::default();
        set(&mut adpcm, 2, control::SET_LENGTH);
        for (is_at_end, is_below_half) in [(false, true), (false, true), (true, false)] {
            adpcm.read(0);
            assert_eq!(adpcm.is_at_end(), is_at_end);
            assert_eq!(adpcm.is_below_half(), is_below_half);
        }
        // The flag follows the length before the access.
        set(&mut adpcm, 0x7FFF, control::SET_LENGTH);
        assert!(!adpcm.is_at_end());
        for is_below_half in [true, false] {
            adpcm.write(0, 0);
            assert_eq!(adpcm.is_below_half(), is_below_half);
        }
        // More than 16 bits
        set(&mut adpcm, 0xFFFF, control::SET_LENGTH);
        adpcm.write(0, 0);
        assert_eq!(adpcm.length, 0x1_0000);
    }

    #[test]
    fn plays_until_the_length_is_over() {
        let mut adpcm = with_data(&[0x77, 0x80]);
        set(&mut adpcm, 0x1234, control::SET_READ | control::READ_CLOCK);
        set(&mut adpcm, 2, control::SET_LENGTH);
        adpcm.set_control(control::PLAY | control::STOP);
        assert_eq!(adpcm.status(100), 0);
        let mut wanted = Msm5205::default();
        for val in [7, 7, 8, 0] {
            adpcm.next_sample();
            assert_eq!(adpcm.signal(), wanted.decode(val));
            assert_eq!(adpcm.status(100), status::PLAYING);
        }
        adpcm.next_sample();
        assert_eq!((adpcm.signal(), adpcm.status(100)), (0, status::END));
        assert!(adpcm.is_below_half());
        // It does not start again before there is a new length.
        adpcm.next_sample();
        assert_eq!(adpcm.status(100), status::END);

        // Without the bit to stop it plays on.
        adpcm.set_control(control::PLAY);
        (0..3).for_each(|_| adpcm.next_sample());
        assert_eq!(adpcm.status(100), status::PLAYING | status::END);
        assert!(!adpcm.is_below_half());

        adpcm.set_control(control::RESET);
        assert_eq!((adpcm.status(100), adpcm.read_address), (0, 0));
        assert_eq!(adpcm.ram[0x1234], 0x77);
    }
}

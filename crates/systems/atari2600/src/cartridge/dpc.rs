//! Display processor chip (DPC) of Pitfall II.
//!
//! Eight data fetchers count through 2 KB of display data. Each has a window
//! (top and bottom) that masks its data, and the last three can instead make
//! square waves for music, clocked by an oscillator in the cartridge. A shift
//! register supplies random numbers.
//!
//! Reads are at $1000-$103F, writes at $1040-$107F: bits 3-5 select the
//! function, bits 0-2 the fetcher.

use serde::{Deserialize, Serialize};

/// Offset of the display data in the image, and size of image without the
/// table of random numbers that some dumps add
pub const DISPLAY_DATA: usize = 0x2000;
pub const IMAGE_SIZE: usize = 0x2800;

/// The oscillator is an RC circuit of about 20 kHz
const OSCILLATOR: u32 = 20_000;
const CPU_CLOCK: u32 = 1_193_182;

/// Volume for the combinations of the three music voices
const MUSIC_LEVELS: [u8; 8] = [0, 4, 5, 9, 6, 10, 11, 15];

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Fetcher {
    counter: u16,
    top: u8,
    bottom: u8,
    flag: bool,
    music: bool,
}

impl Fetcher {
    fn update_flag(&mut self) {
        let low = self.counter as u8;
        if low == self.top {
            self.flag = true;
        } else if low == self.bottom {
            self.flag = false;
        }
    }

    fn clock(&mut self) {
        self.counter = self.counter.wrapping_sub(1) & 0x7FF;
        self.update_flag();
    }

    /// The oscillator drives the low byte, which restarts at `top`.
    fn clock_music(&mut self) {
        let low = match self.counter as u8 {
            0 => self.top,
            low => low - 1,
        };
        self.counter = self.counter & 0x700 | low as u16;
        self.update_flag();
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Dpc {
    fetchers: [Fetcher; 8],
    random: u8,
    oscillator: u32,
}

impl Dpc {
    pub fn new() -> Self {
        Self::default()
    }

    /// One CPU cycle
    pub fn tick(&mut self) {
        self.oscillator += OSCILLATOR;
        if self.oscillator >= CPU_CLOCK {
            self.oscillator -= CPU_CLOCK;
            for fetcher in self.fetchers[5..].iter_mut().filter(|f| f.music) {
                fetcher.clock_music();
            }
        }
    }

    pub fn access(&mut self, addr: u8, bus: u8, data: &[u8]) -> Option<u8> {
        if addr < 0x40 {
            Some(self.read(addr, data))
        } else {
            self.write(addr, bus);
            None
        }
    }

    fn next_random(&mut self) -> u8 {
        // Shift register with the inverted parity of bits 3, 4, 5 and 7
        let feedback = (self.random & 0xB8).count_ones() & 1 == 0;
        self.random = self.random << 1 | feedback as u8;
        self.random
    }

    fn read(&mut self, addr: u8, data: &[u8]) -> u8 {
        let index = addr as usize & 7;
        let function = addr >> 3 & 7;
        if function == 0 {
            if index < 4 {
                return self.next_random();
            }
            let voices = (5..8)
                .filter(|&i| self.fetchers[i].music && self.fetchers[i].flag)
                .map(|i| 1 << (i - 5))
                .sum::<usize>();
            return MUSIC_LEVELS[voices];
        }
        let fetcher = &mut self.fetchers[index];
        // The display data is stored backwards
        let val = data[0x7FF - fetcher.counter as usize];
        let mask = if fetcher.flag { 0xFF } else { 0 };
        let val = match function {
            1 => val,
            2 => val & mask,
            3 => val.rotate_left(4) & mask,
            4 => val.reverse_bits() & mask,
            5 => val.rotate_right(1) & mask,
            6 => val.rotate_left(1) & mask,
            _ => mask,
        };
        if !fetcher.music {
            fetcher.clock();
        }
        val
    }

    fn write(&mut self, addr: u8, val: u8) {
        let index = addr as usize & 7;
        let fetcher = &mut self.fetchers[index];
        match addr >> 3 & 7 {
            0 => {
                fetcher.top = val;
                fetcher.flag = false;
                fetcher.update_flag();
            }
            1 => {
                fetcher.bottom = val;
                fetcher.update_flag();
            }
            2 => {
                let low = if fetcher.music { fetcher.top } else { val };
                fetcher.counter = fetcher.counter & 0x700 | low as u16;
                fetcher.update_flag();
            }
            3 => {
                fetcher.counter = fetcher.counter & 0xFF | (val as u16 & 7) << 8;
                fetcher.music = index >= 5 && val & 0x10 != 0;
            }
            6 => self.random = 0,
            _ => {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const READ: u8 = 1 << 3;
    const READ_MASKED: u8 = 2 << 3;
    const TOP: u8 = 0x40;
    const BOTTOM: u8 = 0x48;
    const LOW: u8 = 0x50;
    const HIGH: u8 = 0x58;
    const RESET_RANDOM: u8 = 0x70;

    fn data() -> Vec<u8> {
        (0..0x800u32).rev().map(|i| (i % 251) as u8).collect()
    }

    #[test]
    fn random_sequence() {
        let mut dpc = Dpc::new();
        dpc.write(RESET_RANDOM, 0);
        let expected = [
            0x01, 0x03, 0x07, 0x0F, 0x1E, 0x3D, 0x7A, 0xF4, 0xE8, 0xD0, 0xA1, 0x43, 0x87, 0x0E,
            0x1C,
        ];
        for val in expected {
            assert_eq!(dpc.read(0, &[]), val);
        }
    }

    #[test]
    fn fetchers_count_down_through_the_data() {
        let data = data();
        let mut dpc = Dpc::new();
        dpc.write(LOW | 2, 0x01);
        dpc.write(HIGH | 2, 0x01);
        assert_eq!(dpc.read(READ | 2, &data), (0x101 % 251) as u8);
        assert_eq!(dpc.read(READ | 2, &data), (0x100 % 251) as u8);
        assert_eq!(dpc.read(READ | 2, &data), (0x0FF % 251) as u8);
    }

    #[test]
    fn window_masks_data() {
        let data = vec![0xAA; 0x800];
        let mut dpc = Dpc::new();
        dpc.write(TOP, 8);
        dpc.write(BOTTOM, 5);
        dpc.write(LOW, 10);
        let read: Vec<u8> = (0..7).map(|_| dpc.read(READ_MASKED, &data)).collect();
        assert_eq!(read, [0, 0, 0xAA, 0xAA, 0xAA, 0, 0]);
    }

    #[test]
    fn music_is_a_square_wave() {
        let mut dpc = Dpc::new();
        dpc.write(TOP | 5, 9);
        dpc.write(BOTTOM | 5, 4);
        dpc.write(HIGH | 5, 0x10);
        dpc.write(LOW | 5, 0);
        let mut changes = Vec::new();
        let mut last = dpc.read(4, &[]);
        for cycle in 0..CPU_CLOCK / 100 {
            dpc.tick();
            let level = dpc.read(4, &[]);
            assert!(level == 0 || level == 4);
            if level != last {
                changes.push(cycle);
                last = level;
            }
        }
        // 10 oscillator periods per wave: 2 kHz
        let period = (changes[10] - changes[0]) / 5;
        assert!((590..=603).contains(&period), "{period}");
    }
}

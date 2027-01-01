//! ICS5342 GENDAC: the clock generator of the card. The colors do not pass
//! its palette in the modes that the cards use.

/// Reference clock
const CRYSTAL: u64 = 14_318_180;

/// Clock settings after power up: M and N of f0 to f7, then fA and fB
const DEFAULTS: [[u8; 2]; 16] = {
    let mut values = [[0; 2]; 16];
    values[0] = [0x7D, 0x50];
    values[1] = [0x55, 0x49];
    values[2] = [0x2A, 0x43];
    values[3] = [0x77, 0x4A];
    values[4] = [0x79, 0x49];
    values[5] = [0x6F, 0x47];
    values[6] = [0x74, 0x2B];
    values[7] = [0x71, 0x29];
    values[0x0A] = [0x4F, 0x2B];
    values[0x0B] = [0x79, 0x2E];
    values
};

/// Index of the control register, which has a single byte
const CONTROL: u8 = 0x0E;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Dac {
    clocks: [[u8; 2]; 16],
    #[serde(with = "crate::serde_state::big_array")]
    palette: [[u8; 3]; 256],
    palette_index: u8,
    palette_part: usize,
    pixel_mask: u8,
    command: u8,
    clock_index: u8,
    clock_part: usize,
}

impl Dac {
    pub fn new() -> Self {
        Self {
            clocks: DEFAULTS,
            palette: [[0; 3]; 256],
            palette_index: 0,
            palette_part: 0,
            pixel_mask: 0xFF,
            command: 0,
            clock_index: 0,
            clock_part: 0,
        }
    }

    pub fn write(&mut self, register: u32, value: u8) {
        match register & 7 {
            0 | 3 => {
                self.palette_index = value;
                self.palette_part = 0;
            }
            1 => {
                self.palette[usize::from(self.palette_index)][self.palette_part] = value;
                self.next_color();
            }
            2 => self.pixel_mask = value,
            4 | 7 => {
                self.clock_index = value & 15;
                self.clock_part = 0;
            }
            5 => {
                self.clocks[usize::from(self.clock_index)][self.clock_part] = value;
                self.next_clock();
            }
            _ => self.command = value,
        }
    }

    pub fn read(&mut self, register: u32) -> u8 {
        match register & 7 {
            0 | 3 => self.palette_index,
            1 => {
                let value = self.palette[usize::from(self.palette_index)][self.palette_part];
                self.next_color();
                value
            }
            2 => self.pixel_mask,
            4 | 7 => self.clock_index,
            5 => {
                let value = self.clocks[usize::from(self.clock_index)][self.clock_part];
                self.next_clock();
                value
            }
            _ => self.command,
        }
    }

    fn next_color(&mut self) {
        self.palette_part += 1;
        if self.palette_part == 3 {
            self.palette_part = 0;
            self.palette_index = self.palette_index.wrapping_add(1);
        }
    }

    fn next_clock(&mut self) {
        self.clock_part += 1;
        if self.clock_part == 2 || self.clock_index == CONTROL {
            self.clock_part = 0;
            self.clock_index = (self.clock_index + 1) & 15;
        }
    }

    /// Frequency of the video clock in Hz
    pub fn video_clock(&self) -> u64 {
        // The control register can choose one of the eight clocks instead of
        // the pins, which are 0 on the cards
        let control = self.clocks[usize::from(CONTROL)][0];
        let index = if control & 0x20 != 0 { control & 7 } else { 0 };
        let [m, n] = self.clocks[usize::from(index)].map(u64::from);
        let divider = ((n & 31) + 2) << (n >> 5 & 3);
        CRYSTAL * ((m & 0x7F) + 2) / divider
    }
}

//! Game Boy Camera: banks and the image sensor M64282FP
//!
//! There is no real picture for the sensor, so it sees a pattern. What the
//! registers for exposure, gain, edges and dithering do is applied to it.

use serde::{Deserialize, Serialize};

const WIDTH: usize = 128;
const HEIGHT: usize = 112;
/// Bytes of the picture as tiles
pub const PICTURE_SIZE: usize = WIDTH * HEIGHT / 4;

/// Place of the values for dithering in the registers
const DITHER: usize = 6;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Camera {
    pub bank: u8,
    /// Bit 4 chooses the registers.
    pub ram_bank: u8,
    #[serde(with = "emu_core::serde_state::blob")]
    registers: Vec<u8>,
    /// Dots until the picture is finished
    dots_left: u32,
}

impl Camera {
    pub fn new() -> Self {
        Self {
            bank: 1,
            ram_bank: 0,
            registers: vec![0; 0x36],
            dots_left: 0,
        }
    }

    pub fn is_busy(&self) -> bool {
        self.dots_left > 0
    }

    /// Only the first register can be read.
    pub fn read(&self, address: u16) -> u8 {
        if address & 0x7F == 0 {
            self.registers[0] & 6 | self.is_busy() as u8
        } else {
            0
        }
    }

    pub fn write(&mut self, address: u16, val: u8) {
        let index = address as usize & 0x7F;
        if let Some(register) = self.registers.get_mut(index) {
            *register = val;
        }
        if index == 0 {
            self.dots_left = if val & 1 == 0 {
                0
            } else {
                // The time for the readout, with 512 clocks less if the edges
                // are not enhanced, and 16 clocks for a step of the exposure
                let edges = if self.registers[1] & 0x80 != 0 {
                    0
                } else {
                    512
                };
                4 * (32446 + edges + 16 * self.exposure())
            };
        }
    }

    fn exposure(&self) -> u32 {
        u16::from_be_bytes([self.registers[2], self.registers[3]]) as u32
    }

    /// Run for a number of dots. Returns the picture when it is finished.
    pub fn run(&mut self, dots: u32) -> Option<Vec<u8>> {
        if self.dots_left == 0 {
            return None;
        }
        self.dots_left = self.dots_left.saturating_sub(dots);
        (self.dots_left == 0).then(|| self.take_picture())
    }

    /// Light at a place, 0 to 255: rings on a slope
    fn light(x: usize, y: usize) -> u32 {
        let (dx, dy) = (x as i32 - 64, y as i32 - 56);
        let is_ring = (dx * dx + dy * dy) >> 9 & 1 != 0;
        (x + y) as u32 / 2 + if is_ring { 96 } else { 0 }
    }

    fn take_picture(&self) -> Vec<u8> {
        let exposure = self.exposure();
        let mut picture = vec![0; PICTURE_SIZE];
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let val = (Self::light(x, y) * exposure / 0x1000).min(255) as u8;
                let place = DITHER + ((y & 3) * 4 + (x & 3)) * 3;
                let limits = &self.registers[place..place + 3];
                let color = 3 - limits.iter().filter(|&&limit| val >= limit).count() as u8;
                let index = ((y >> 3) * WIDTH / 8 + (x >> 3)) * 16 + (y & 7) * 2;
                picture[index] |= (color & 1) << (7 - (x & 7));
                picture[index + 1] |= (color >> 1) << (7 - (x & 7));
            }
        }
        picture
    }
}

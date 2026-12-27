//! ADPCM of the Sound Blaster: 8-bit sound in 4, 2.6 or 2 bits
//!
//! Each code has a sign and a magnitude. The sample moves by the magnitude and
//! a half, times the step. The largest magnitudes double the step for the next
//! code and 0 halves it.
//!
//! Reference: disassembled firmware of DSP version 2.02,
//! <https://github.com/schlae/sb-firmware>. Its short gaps between blocks are
//! not here.

/// How many bits a sample has
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Format {
    /// Two samples in a byte
    Bits4,
    /// Three samples in a byte, with 3, 3 and 2 bits
    Bits2_6,
    /// Four samples in a byte
    Bits2,
}

impl Format {
    pub fn samples_in_byte(self) -> u32 {
        match self {
            Self::Bits4 => 2,
            Self::Bits2_6 => 3,
            Self::Bits2 => 4,
        }
    }
}

/// Goes from block to block
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Decoder {
    sample: u8,
    step: u8,
}

impl Default for Decoder {
    fn default() -> Self {
        Self::new(0x80)
    }
}

impl Decoder {
    /// Start at a sample, the reference byte
    pub fn new(sample: u8) -> Self {
        Self { sample, step: 1 }
    }

    /// Sample `index` of a byte, from 0. They have to be decoded in order.
    pub fn decode(&mut self, format: Format, byte: u8, index: u32) -> u8 {
        // The magnitude that doubles the step, and the largest step
        let (code, bits, double, largest) = match format {
            Format::Bits4 => (byte << (index * 4) >> 4, 4, 5, 8),
            Format::Bits2_6 if index == 2 => (byte & 3, 2, 3, 16),
            Format::Bits2_6 => (byte << (index * 3) >> 5, 3, 3, 16),
            Format::Bits2 => (byte << (index * 2) >> 6, 2, 1, 32),
        };
        let sign = 1 << (bits - 1);
        let magnitude = code & (sign - 1);
        let change = magnitude * self.step + self.step / 2;
        self.sample = if code & sign == 0 {
            self.sample.saturating_add(change)
        } else {
            self.sample.saturating_sub(change)
        };
        if magnitude == 0 {
            self.step = (self.step / 2).max(1);
        } else if magnitude >= double {
            self.step = (self.step * 2).min(largest);
        }
        self.sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn decode(format: Format, bytes: &[u8]) -> Vec<u8> {
        let mut decoder = Decoder::new(0x80);
        let mut samples = Vec::new();
        for &byte in bytes {
            for index in 0..format.samples_in_byte() {
                samples.push(decoder.decode(format, byte, index));
            }
        }
        samples
    }

    // The values are worked out by hand from the firmware
    #[test]
    fn four_bits() {
        // +7*1, +7*2+1, +7*4+2, -5*8-4, then -0*8-4 and +1*4+2
        assert_eq!(
            decode(Format::Bits4, &[0x77, 0x7D, 0x81]),
            [135, 150, 180, 136, 132, 138]
        );
        // The step stays at 8, and the sample does not wrap
        assert_eq!(
            decode(Format::Bits4, &[0x77, 0x77, 0x77])[3..],
            [240, 255, 255]
        );
        assert_eq!(decode(Format::Bits4, &[0xFF, 0xFF, 0xFF])[3..], [16, 0, 0]);
    }

    #[test]
    fn two_point_six_bits() {
        // 011 011 01: +3*1, +3*2+1, +1*4+2; 111 000 10: -3*4-2, +0*8+4, -0*4-2
        assert_eq!(
            decode(Format::Bits2_6, &[0b0110_1101, 0b1110_0010]),
            [131, 138, 144, 130, 134, 132]
        );
    }

    #[test]
    fn two_bits() {
        // +1, +2+1, +4+2, +8+4; then -16-8, -0-16, +0+8, +4+2
        assert_eq!(
            decode(Format::Bits2, &[0b0101_0101, 0b1110_0001]),
            [129, 132, 138, 150, 126, 110, 118, 130]
        );
    }
}

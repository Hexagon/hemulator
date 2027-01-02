//! IMA ADPCM: samples of 16 bits as differences of 4 bits. The decoder of one
//! value, for sound chips and file formats that pack the values in their own ways.

/// Sizes of the steps
#[rustfmt::skip]
const STEPS: [i32; 89] = [
    7, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66,
    73, 80, 88, 97, 107, 118, 130, 143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408,
    449, 494, 544, 598, 658, 724, 796, 876, 963, 1060, 1166, 1282, 1411, 1552, 1707, 1878, 2066,
    2272, 2499, 2749, 3024, 3327, 3660, 4026, 4428, 4871, 5358, 5894, 6484, 7132, 7845, 8630,
    9493, 10442, 11487, 12635, 13899, 15289, 16818, 18500, 20350, 22385, 24623, 27086, 29794,
    32767,
];

/// How a value changes the step for the next one, from its low three bits
const STEP_CHANGES: [i8; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// State of a decoder
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct ImaAdpcm {
    /// The last sample
    pub sample: i16,
    /// Number of the step, 0 to 88
    step: u8,
}

impl ImaAdpcm {
    pub fn new(sample: i16, step: u8) -> Self {
        Self {
            sample,
            step: step.min(STEPS.len() as u8 - 1),
        }
    }

    /// Current step-table index, for an exact snapshot of the decoder.
    pub fn step_index(&self) -> u8 {
        self.step
    }

    /// Decode the low four bits of `value` to the next sample
    pub fn decode(&mut self, value: u8) -> i16 {
        let step = STEPS[usize::from(self.step)];
        let mut change = step >> 3;
        for (bit, part) in [(4, step), (2, step >> 1), (1, step >> 2)] {
            if value & bit != 0 {
                change += part;
            }
        }
        if value & 8 != 0 {
            change = -change;
        }
        // The lowest value is -32767, as in the DS
        self.sample = (i32::from(self.sample) + change).clamp(-0x7FFF, 0x7FFF) as i16;
        let change = STEP_CHANGES[usize::from(value & 7)];
        self.step = self
            .step
            .saturating_add_signed(change)
            .min(STEPS.len() as u8 - 1);
        self.sample
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn follows_the_values() {
        let mut adpcm = ImaAdpcm::new(0, 0);
        // 7/8 + 1 of the step 7, then of the step 16 (8 steps up)
        assert_eq!(adpcm.decode(7), 11);
        assert_eq!(adpcm.decode(7), 11 + 30);
        assert_eq!(adpcm.decode(0xF), 41 - 63);
        assert_eq!(adpcm.step, 24);
        assert_eq!(adpcm.decode(0), -22 + 9);
        assert_eq!(adpcm.step, 23);
    }

    #[test]
    fn stays_in_range() {
        let mut adpcm = ImaAdpcm::new(0x7FF0, 127);
        assert_eq!(adpcm.decode(7), 0x7FFF);
        assert_eq!(adpcm.decode(0xF), -28669);
        assert_eq!(adpcm.decode(0xF), -0x7FFF);
    }
}

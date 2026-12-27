//! OKI MSM5205: ADPCM decoder of arcade machines and of the CD-ROM units of the PC Engine
//!
//! Every value of 4 bits changes the output, which has 12 bits, by a step whose size
//! follows how large the changes are. The chip itself only decodes: what feeds it with
//! values, and how fast, is up to the machine around it.
//!
//! Reference: OKI MSM5205 data sheet, <https://hemulator.56k.guru/references/msm5205/>

use serde::{Deserialize, Serialize};

/// Number of sizes that a step can have
const STEPS: usize = 49;

/// Sizes of the steps: 16 × 1.1ⁿ
const STEP_SIZES: [i16; STEPS] = [
    16, 17, 19, 21, 23, 25, 28, 31, 34, 37, 41, 45, 50, 55, 60, 66, 73, 80, 88, 97, 107, 118, 130,
    143, 157, 173, 190, 209, 230, 253, 279, 307, 337, 371, 408, 449, 494, 544, 598, 658, 724, 796,
    876, 963, 1060, 1166, 1282, 1411, 1552,
];

/// How a value changes the step for the next one, from its low three bits
const STEP_CHANGES: [i8; 8] = [-1, -1, -1, -1, 2, 4, 6, 8];

/// Largest output, and the smallest is one below its negative
pub const MAX_SIGNAL: i16 = 0x7FF;

/// The decoder
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Msm5205 {
    signal: i16,
    /// Number of the step, below [`STEPS`]
    step: u8,
}

impl Msm5205 {
    /// The reset input: silence, and the smallest step
    pub fn reset(&mut self) {
        *self = Self::default();
    }

    /// The output, -2048 to 2047
    pub fn signal(&self) -> i16 {
        self.signal
    }

    /// Decode the low four bits of `value`, and return the new output.
    pub fn decode(&mut self, value: u8) -> i16 {
        let step = usize::from(self.step).min(STEPS - 1);
        let size = STEP_SIZES[step];
        let mut change = size >> 3;
        for (bit, part) in [(4, size), (2, size >> 1), (1, size >> 2)] {
            if value & bit != 0 {
                change += part;
            }
        }
        if value & 8 != 0 {
            change = -change;
        }
        self.signal = (self.signal + change).clamp(-MAX_SIGNAL - 1, MAX_SIGNAL);
        let step = step.saturating_add_signed(STEP_CHANGES[usize::from(value & 7)].into());
        self.step = step.min(STEPS - 1) as u8;
        self.signal
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn steps_grow_by_a_tenth() {
        for (n, size) in STEP_SIZES.into_iter().enumerate() {
            assert_eq!(size, (16.0 * 1.1f64.powi(n as i32)) as i16, "step {n}");
        }
    }

    #[test]
    fn values() {
        let mut chip = Msm5205::default();
        // The step of 16, and an eighth of it for every value
        assert_eq!(chip.decode(0), 2);
        assert_eq!(chip.decode(8), 0);
        assert_eq!(chip.decode(7), 16 + 8 + 4 + 2);
        // Eight steps up: 34
        assert_eq!(chip.decode(0xC), 30 - (34 + 4));
        chip.reset();
        assert_eq!(chip, Msm5205::default());
    }

    #[test]
    fn output_has_12_bits() {
        let mut chip = Msm5205::default();
        for (value, limit) in [(7, 2047), (0xF, -2048)] {
            (0..100).for_each(|_| {
                chip.decode(value);
            });
            assert_eq!(chip.signal(), limit);
        }
    }

    #[test]
    fn a_wave_survives() {
        // Encode with the decoder: the value that comes closest
        let wave = |n: usize| (n as f64 / 16_000.0 * 440.0 * std::f64::consts::TAU).sin() * 1500.0;
        let mut chip = Msm5205::default();
        for n in 0..2000 {
            let wanted = wave(n) as i16;
            let value = (0..16)
                .min_by_key(|&value| (chip.clone().decode(value) - wanted).abs())
                .unwrap();
            let got = chip.decode(value);
            assert!(n < 50 || (got - wanted).abs() < 150, "{n}: {got} {wanted}");
        }
    }
}

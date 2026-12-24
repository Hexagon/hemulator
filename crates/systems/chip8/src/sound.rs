//! Sound: a beep, or the 128 one-bit samples of XO-CHIP

use serde::{Deserialize, Serialize};

const SAMPLE_RATE: f64 = 44_100.0;
const VOLUME: i16 = 3000;
/// Frequency of the beep. The interpreters left it to the machine.
const BEEP: f64 = 440.0;

#[derive(Clone, Serialize, Deserialize)]
pub(crate) struct Sound {
    /// What F002 loaded; without it, the beep is heard
    pattern: Option<[u8; 16]>,
    pitch: u8,
    /// Position in the pattern (in bits) or in the beep (in periods)
    position: f64,
    /// Whether the sound timer ran during the last frame
    on: bool,
}

impl Sound {
    pub fn new() -> Self {
        Self {
            pattern: None,
            pitch: 64,
            position: 0.0,
            on: false,
        }
    }

    pub fn set_pattern(&mut self, pattern: [u8; 16]) {
        self.pattern = Some(pattern);
    }

    pub fn set_pitch(&mut self, pitch: u8) {
        self.pitch = pitch;
    }

    pub fn set_on(&mut self, on: bool) {
        self.on = on;
    }

    pub fn is_on(&self) -> bool {
        self.on
    }

    pub fn is_valid(&self) -> bool {
        (0.0..128.0).contains(&self.position)
    }

    pub fn samples(&mut self, count: usize) -> Vec<i16> {
        if !self.on {
            self.position = 0.0;
            return vec![0; count];
        }
        let (speed, length) = match self.pattern {
            Some(_) => (4000.0 * 2f64.powf((self.pitch as f64 - 64.0) / 48.0), 128.0),
            None => (BEEP, 1.0),
        };
        let step = speed / SAMPLE_RATE;
        (0..count)
            .map(|_| {
                let position = self.position % length;
                self.position = (position + step) % length;
                let high = match self.pattern {
                    Some(pattern) => {
                        let bit = position as usize;
                        pattern[bit / 8] & (0x80 >> (bit % 8)) != 0
                    }
                    None => position < 0.5,
                };
                if high {
                    VOLUME
                } else {
                    -VOLUME
                }
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn periods(samples: &[i16]) -> usize {
        samples.windows(2).filter(|w| w[0] < 0 && w[1] > 0).count()
    }

    #[test]
    fn beep_goes_on_across_frames() {
        let mut sound = Sound::new();
        assert_eq!(sound.samples(3), [0; 3]);
        sound.set_on(true);
        let samples: Vec<_> = (0..60).flat_map(|_| sound.samples(735)).collect();
        assert!(periods(&samples).abs_diff(440) <= 1);
    }

    #[test]
    fn patterns_have_a_pitch() {
        let mut sound = Sound::new();
        sound.set_on(true);
        sound.set_pattern([0xF0; 16]); // One period per 8 bits
        assert!(periods(&sound.samples(44_100)).abs_diff(500) <= 1);
        sound.set_pitch(64 + 48); // An octave up
        assert!(periods(&sound.samples(44_100)).abs_diff(1000) <= 1);
    }
}

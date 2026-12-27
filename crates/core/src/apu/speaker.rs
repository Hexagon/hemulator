//! A speaker on an output pin that is on or off, as in the PC and the Game & Watch.

/// Peak amplitude of the output.
const VOLUME: f32 = 9000.0;

/// Factor per sample of the filter that removes the DC offset, about 20 Hz.
const DC_DECAY: f32 = 0.997;

/// Records the level of the pin over time and makes samples of it.
///
/// The pin can change much faster than the samples, for tones and for pulses whose
/// width makes a voice, so picking single values would alias badly. Each sample is
/// the average of the pin over its time span instead.
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Speaker {
    /// Levels and how many clocks they lasted since the last call to
    /// [`samples`](Self::samples).
    levels: Vec<(bool, u32)>,
    last_input: f32,
    last_output: f32,
}

impl Speaker {
    /// Drop audio that nobody fetched.
    pub fn start_frame(&mut self) {
        self.levels.clear();
    }

    /// The pin had this level for some clocks, whatever clock the machine uses.
    pub fn push(&mut self, level: bool, clocks: u32) {
        match self.levels.last_mut() {
            Some((last, duration)) if *last == level => *duration += clocks,
            _ => self.levels.push((level, clocks)),
        }
    }

    /// Spread the recorded levels over `count` samples.
    pub fn samples(&mut self, count: usize) -> Vec<i16> {
        let clocks: f64 = self.levels.iter().map(|&(_, n)| n as f64).sum();
        let step = clocks / count.max(1) as f64;
        let mut levels = self.levels.drain(..);
        let (mut level, mut left) = (false, 0.0);
        let mut average = || {
            let mut missing = step;
            let mut on = 0.0;
            while missing > 0.0 {
                if left <= 0.0 {
                    let Some((next, duration)) = levels.next() else {
                        break;
                    };
                    (level, left) = (next, duration as f64);
                }
                let part = missing.min(left);
                if level {
                    on += part;
                }
                left -= part;
                missing -= part;
            }
            (on / step) as f32
        };
        (0..count)
            .map(|_| {
                let input = if step > 0.0 {
                    average()
                } else {
                    self.last_input
                };
                self.last_output = input - self.last_input + DC_DECAY * self.last_output;
                self.last_input = input;
                (self.last_output * VOLUME) as i16
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn averages_and_removes_dc() {
        let mut speaker = Speaker::default();
        // 4096 Hz square wave
        for i in 0..32_768 {
            speaker.push(i / 4 % 2 == 0, 1);
        }
        let out = speaker.samples(44_100);
        let crossings = out[1000..]
            .windows(2)
            .filter(|w| w[0] < 0 && w[1] >= 0)
            .count();
        assert!((3990..=4010).contains(&crossings), "{crossings}");
        let mean = out[22_050..].iter().map(|s| f32::from(*s)).sum::<f32>() / 22_050.0;
        assert!(mean.abs() < 50.0, "{mean}");
    }

    #[test]
    fn silence_without_input() {
        let mut speaker = Speaker::default();
        assert_eq!(speaker.samples(5), vec![0; 5]);
    }

    #[test]
    fn pulse_width_is_the_level() {
        let mut speaker = Speaker::default();
        // 16 kHz carrier of 74 clocks; a slow wave in the width of its pulses
        for i in 0..16_000 {
            let wave = (i as f32 / 16_000.0 * 400.0 * std::f32::consts::TAU).sin();
            let on = (37.0 + 30.0 * wave) as u32;
            speaker.push(true, on);
            speaker.push(false, 74 - on);
        }
        let out = speaker.samples(44_100);
        // Averaged over the carrier, a 400 Hz wave
        let smooth: Vec<i32> = out[2000..]
            .windows(11)
            .map(|w| w.iter().map(|&s| s as i32).sum::<i32>() / 11)
            .collect();
        let peak = smooth.iter().max().unwrap();
        assert!((3000..4500).contains(peak), "{peak}");
    }
}

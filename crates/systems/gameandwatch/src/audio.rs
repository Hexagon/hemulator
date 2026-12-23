//! Resampling of the buzzer pin to audio samples.

/// Peak amplitude of the output.
const VOLUME: f32 = 9000.0;

/// Factor per sample of the filter that removes the DC offset, about 20 Hz.
const DC_DECAY: f32 = 0.997;

/// Records the buzzer pin on every crystal clock.
///
/// The pin toggles at up to 16 kHz, so picking single values would alias
/// badly. Each sample is the average of the pin over its time span instead.
#[derive(Default)]
pub struct Speaker {
    /// Pin levels since the last call to [`samples`](Self::samples).
    levels: Vec<bool>,
    last_input: f32,
    last_output: f32,
}

impl Speaker {
    /// Drop audio that nobody fetched.
    pub fn start_frame(&mut self) {
        self.levels.clear();
    }

    pub fn push(&mut self, level: bool) {
        self.levels.push(level);
    }

    /// Spread the recorded levels over `count` samples.
    pub fn samples(&mut self, count: usize) -> Vec<i16> {
        let step = self.levels.len() as f32 / count.max(1) as f32;
        let out = (0..count)
            .map(|i| {
                let start = i as f32 * step;
                let input = if step > 0.0 {
                    self.average(start, start + step)
                } else {
                    self.last_input
                };
                self.last_output = input - self.last_input + DC_DECAY * self.last_output;
                self.last_input = input;
                (self.last_output * VOLUME) as i16
            })
            .collect();
        self.levels.clear();
        out
    }

    /// Average level between two fractional positions.
    fn average(&self, start: f32, end: f32) -> f32 {
        let last = self.levels.len() - 1;
        let (first, stop) = (start as usize, (end.ceil() as usize).min(last + 1));
        let mut sum = 0.0;
        for i in first.min(last)..stop {
            if self.levels[i] {
                let i = i as f32;
                sum += (end.min(i + 1.0) - start.max(i)).max(0.0);
            }
        }
        sum / (end - start)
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
            speaker.push(i / 4 % 2 == 0);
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
}

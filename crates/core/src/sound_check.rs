//! Check that a system plays the tone a test program asks for.
//!
//! Used by the smoke tests of the system crates, see "Smoke tests" in `AGENTS.md`.

/// Quietest tone that counts, from the lowest to the highest sample
const MIN_SWING: i32 = 500;

/// Frequency in Hz of the tone in `samples`, which hold `channels` samples (1 or 2)
/// for each of the `rate` moments per second. `None` when the first channel is silent.
///
/// It counts how often the sound rises through its middle, so the samples must hold one
/// steady tone. A tenth of a second or more gives a useful result.
pub fn tone_hz(samples: &[i16], channels: usize, rate: u32) -> Option<f64> {
    let samples: Vec<i32> = samples
        .iter()
        .step_by(channels)
        .map(|&s| s.into())
        .collect();
    let (min, max) = (*samples.iter().min()?, *samples.iter().max()?);
    if max - min < MIN_SWING {
        return None;
    }
    // Ripples around the middle are not periods
    let middle = (min + max) / 2;
    let margin = (max - min) / 8;
    let mut is_high = true;
    let mut rises = Vec::new();
    for (i, &sample) in samples.iter().enumerate() {
        if !is_high && sample > middle + margin {
            is_high = true;
            rises.push(i);
        } else if sample < middle - margin {
            is_high = false;
        }
    }
    let periods = rises.len().checked_sub(1).filter(|&n| n > 0)?;
    let length = rises[periods] - rises[0];
    Some(periods as f64 * f64::from(rate) / length as f64)
}

/// Assert that `samples` hold a tone within 1 % of `expected` Hz. The arguments are as
/// for [`tone_hz`].
#[track_caller]
pub fn assert_tone(samples: &[i16], channels: usize, rate: u32, expected: f64) {
    let hz = tone_hz(samples, channels, rate).expect("silence");
    assert!(
        (hz - expected).abs() < expected / 100.0,
        "{hz:.1} Hz instead of {expected:.1} Hz"
    );
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(period: usize, level: i16, count: usize) -> Vec<i16> {
        let high = |i: usize| i % period < period / 2;
        (0..count)
            .map(|i| if high(i) { level } else { 0 })
            .collect()
    }

    #[test]
    fn finds_the_frequency() {
        let mono = square(100, 1000, 4410);
        assert_eq!(tone_hz(&mono, 1, 44_100), Some(441.0));
        let stereo: Vec<i16> = mono.iter().flat_map(|&s| [s, 0]).collect();
        assert_eq!(tone_hz(&stereo, 2, 44_100), Some(441.0));
    }

    #[test]
    fn silence_has_none() {
        assert_eq!(tone_hz(&[], 1, 44_100), None);
        assert_eq!(tone_hz(&[7; 1000], 1, 44_100), None);
        assert_eq!(tone_hz(&square(100, 100, 4410), 1, 44_100), None);
    }
}

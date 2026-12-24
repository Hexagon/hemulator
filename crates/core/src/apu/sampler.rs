//! Conversion of the output of a sound chip to samples at 44.1 kHz
//!
//! Every sample is the average of the output during the time of the sample, so
//! the chip can run at its own clock and change its output at any moment.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Output sample rate of [`Sampler`]
pub const SAMPLE_HZ: f64 = 44_100.0;

/// Longest time of audio kept while nobody asks for samples
const MAX_BUFFERED: usize = SAMPLE_HZ as usize / 5;

/// Collects the output level of a chip. The owner fills one sample at a time:
/// [`Self::add`] at most [`Self::clocks_left`] clocks, then [`Self::finish_sample`].
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Sampler {
    // Sample being produced: output level × cycles, and cycles so far
    level_sum: f32,
    level_cycles: u32,
    /// Cycles left of the current sample (fractional)
    sample_remaining: f64,

    // The output is unipolar. The DC part is removed like by the capacitor in the
    // audio path of the real machines.
    dc: f32,
    samples: VecDeque<i16>,
}

impl Sampler {
    /// Whole clocks left of the current sample. When it is 0, the next sample
    /// has to be started.
    pub fn clocks_left(&self) -> u32 {
        self.sample_remaining as u32
    }

    /// Finished samples
    pub fn len(&self) -> usize {
        self.samples.len()
    }

    pub fn is_empty(&self) -> bool {
        self.samples.is_empty()
    }

    /// The output had this level for a number of clocks
    pub fn add(&mut self, level: f32, clocks: u32) {
        self.add_sum(level * clocks as f32, clocks);
    }

    /// The levels during a number of clocks have this sum
    pub fn add_sum(&mut self, sum: f32, clocks: u32) {
        self.level_sum += sum;
        self.level_cycles += clocks;
        self.sample_remaining -= clocks as f64;
    }

    /// Store the current sample, if any, and begin the next one
    pub fn finish_sample(&mut self, cycles_per_sample: f64) {
        self.sample_remaining += cycles_per_sample;
        if self.level_cycles == 0 {
            return;
        }
        let level = self.level_sum / self.level_cycles as f32;
        self.level_sum = 0.0;
        self.level_cycles = 0;
        self.dc += (level - self.dc) * 0.002;
        // Each channel swings over a quarter of the output range
        let sample = (level - self.dc) * 0.5 * 32767.0;
        if self.samples.len() >= MAX_BUFFERED {
            self.samples.pop_front();
        }
        self.samples.push_back(sample as i16);
    }

    /// Take all samples, resampled to `count`. There must be as many at least.
    pub fn take(&mut self, count: usize) -> Vec<i16> {
        // More than one eighth extra is not jitter: the caller skipped audio
        let excess = self.samples.len().saturating_sub(count + count / 8);
        self.samples.drain(..excess);
        let available = self.samples.len();
        if available == count {
            return self.samples.drain(..).collect();
        }
        let step = available as f64 / count.max(1) as f64;
        let resampled = (0..count)
            .map(|i| {
                let position = i as f64 * step;
                let index = position as usize;
                let a = self.samples[index] as f64;
                let b = self.samples[(index + 1).min(available - 1)] as f64;
                (a + (b - a) * position.fract()) as i16
            })
            .collect();
        self.samples.clear();
        resampled
    }
}

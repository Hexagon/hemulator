//! TIA sound: two channels of polynomial counters and dividers.
//!
//! Each channel has a 5-bit frequency divider, a 5-bit noise counter and a
//! 4-bit pulse counter whose feedback AUDC selects. The channels are clocked
//! twice per scanline (about 31.4 kHz) by a two-phase clock: phase 1 looks at
//! the state and prepares the next step, phase 2 takes it.
//!
//! This is the sound half of the chip, used by the Atari 2600 and 7800. Call
//! [`Audio::tick`] for every color clock, and [`Audio::advance`] to produce
//! samples for the clocks that have passed.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Color clocks of the line in which the phases occur
const PHASE_1: [u8; 2] = [9, 81];
const PHASE_2: [u8; 2] = [37, 149];

/// Color clocks per scanline
pub const LINE_CLOCKS: u8 = 228;

/// Upper limit of buffered audio (about a quarter of a second)
const MAX_SAMPLES: usize = 11025;
const SAMPLE_RATE: f64 = 44_100.0;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Channel {
    audc: u8,
    audf: u8,
    audv: u8,

    divider: u8,
    /// The divider let this step through
    clocked: bool,
    noise: u8,
    noise_feedback: bool,
    /// Last bit of the noise counter before the step
    noise_out: bool,
    pulse: u8,
    pulse_hold: bool,
}

impl Channel {
    fn phase_1(&mut self) {
        if self.clocked {
            let n = self.noise;
            let p = self.pulse;
            self.noise_out = n & 1 != 0;
            // AUDC bits 0-1: clock of the pulse counter
            self.pulse_hold = match self.audc & 3 {
                0 | 1 => false,
                2 => n & 0x1E != 0x02,
                _ => n & 1 == 0,
            };
            // Bits 0-1 clear joins the counters to one of 9 bits
            self.noise_feedback = if self.audc & 3 == 0 {
                (p ^ n) & 1 != 0 || (n == 0 && p == 0x0A) || self.audc & 0x0C == 0
            } else {
                (n >> 2 ^ n) & 1 != 0 || n == 0
            };
        }
        self.clocked = self.divider == self.audf;
        self.divider = if self.clocked || self.divider == 0x1F {
            0
        } else {
            self.divider + 1
        };
    }

    fn phase_2(&mut self) {
        if !self.clocked {
            return;
        }
        let p = self.pulse;
        // AUDC bits 2-3: feedback of the pulse counter
        let feedback = match self.audc >> 2 {
            0 => (p >> 1 ^ p) & 1 != 0 && p != 0x0A && self.audc & 3 != 0,
            1 => p & 8 == 0,
            2 => !self.noise_out,
            _ => p & 2 == 0 && p & 0x0E != 0,
        };
        self.noise = self.noise >> 1 | (self.noise_feedback as u8) << 4;
        if !self.pulse_hold {
            // The counter's stages are inverting
            self.pulse = !(p >> 1) & 7 | (feedback as u8) << 3;
        }
    }

    pub fn output(&self) -> u8 {
        if self.pulse & 1 != 0 {
            self.audv
        } else {
            0
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Audio {
    pub channels: [Channel; 2],
    color_clock_rate: f64,

    /// Mixed output, summed up over the current sample
    level: f32,
    sum: f32,
    clocks: u32,
    position: f64,
    dc: f32,
    // Not in states of version 0.0.44 and older
    #[serde(default)]
    samples: VecDeque<i16>,
    #[serde(default)]
    last_sample: i16,
}

impl Audio {
    pub fn new(color_clock_rate: f64) -> Self {
        Self {
            channels: Default::default(),
            color_clock_rate,
            level: 0.0,
            sum: 0.0,
            clocks: 0,
            position: 0.0,
            dc: 0.0,
            samples: VecDeque::new(),
            last_sample: 0,
        }
    }

    pub fn set_color_clock_rate(&mut self, rate: f64) {
        self.color_clock_rate = rate;
    }

    pub fn write_control(&mut self, channel: usize, val: u8) {
        self.channels[channel].audc = val & 0x0F;
    }

    pub fn write_frequency(&mut self, channel: usize, val: u8) {
        self.channels[channel].audf = val & 0x1F;
    }

    pub fn write_volume(&mut self, channel: usize, val: u8) {
        self.channels[channel].audv = val & 0x0F;
        self.update_level();
    }

    fn update_level(&mut self) {
        // Both volume converters pull current through one load resistor, so
        // the sum of the volumes saturates.
        let sum = (self.channels[0].output() + self.channels[1].output()) as f32;
        self.level = 2.0 * sum / (sum + 30.0);
    }

    /// One color clock, `clock` = 0-227 within the line.
    #[inline]
    pub fn tick(&mut self, clock: u8) {
        if PHASE_1.contains(&clock) {
            self.channels.iter_mut().for_each(Channel::phase_1);
        } else if PHASE_2.contains(&clock) {
            self.channels.iter_mut().for_each(Channel::phase_2);
            self.update_level();
        }
    }

    /// Account for color clocks that have passed at the current level.
    #[inline]
    pub fn advance(&mut self, clocks: u32) {
        self.sum += self.level * clocks as f32;
        self.clocks += clocks;
        self.position += SAMPLE_RATE * clocks as f64;
        if self.position >= self.color_clock_rate {
            self.position -= self.color_clock_rate;
            self.finish_sample();
        }
    }

    fn finish_sample(&mut self) {
        let mixed = self.sum / self.clocks as f32;
        self.sum = 0.0;
        self.clocks = 0;
        // The output is unipolar; remove the DC offset like the coupling
        // capacitor in the real audio path.
        self.dc += (mixed - self.dc) * 0.001;
        let sample = ((mixed - self.dc) * 24000.0).clamp(-32768.0, 32767.0) as i16;
        if self.samples.len() >= MAX_SAMPLES {
            self.samples.pop_front();
        }
        self.samples.push_back(sample);
    }

    /// Number of samples waiting to be taken
    pub fn buffered(&self) -> usize {
        self.samples.len()
    }

    /// Take `count` samples (44.1 kHz) of the audio produced so far. If fewer
    /// are available the last one is held. If there are many more, the caller
    /// has skipped audio, and the oldest are dropped.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        super::sampler::drop_skipped(&mut self.samples, count);
        (0..count)
            .map(|_| {
                if let Some(s) = self.samples.pop_front() {
                    self.last_sample = s;
                }
                self.last_sample
            })
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Runs of equal output, starting with a high one, over one period
    fn runs(audc: u8, period: usize) -> Vec<usize> {
        let mut channel = Channel {
            audc,
            audv: 1,
            ..Default::default()
        };
        let mut bits = Vec::new();
        for _ in 0..4 * 511 + 2 * period + 1 {
            channel.phase_1();
            channel.phase_2();
            bits.push(channel.output());
        }
        let bits = &bits[bits.len() - 2 * period - 1..];
        let edge = |i: &usize| bits[*i] == 0 && bits[*i + 1] == 1;
        let start = (0..period).find(edge).expect("no edge") + 1;
        let wave: Vec<u8> = (0..period).map(|i| bits[(start + i) % period]).collect();
        assert_eq!(bits[..period], bits[period..2 * period], "period of {audc}");
        let mut runs = vec![0];
        for (i, &bit) in wave.iter().enumerate() {
            if i > 0 && bit != wave[i - 1] {
                runs.push(0);
            }
            *runs.last_mut().unwrap() += 1;
        }
        runs
    }

    fn rotations_contain(runs: &[usize], expected: &[usize]) -> bool {
        (0..runs.len())
            .step_by(2)
            .any(|i| [&runs[i..], &runs[..i]].concat() == expected)
    }

    #[test]
    fn pure_tones() {
        for (audc, high, low) in [
            (0x4, 1, 1),
            (0x5, 1, 1),
            (0x6, 18, 13),
            (0xA, 18, 13),
            (0xC, 3, 3),
            (0xD, 3, 3),
        ] {
            let runs = runs(audc, high + low);
            assert!(
                runs == [high, low] || runs == [low, high],
                "AUDC {audc:X}: {runs:?}"
            );
        }
    }

    /// Patterns from <https://problemkaputt.de/2k6specs.htm>
    #[test]
    fn noise_patterns() {
        let poly4 = [4, 3, 1, 2, 2, 1, 1, 1];
        let poly5 = [5, 3, 1, 2, 1, 1, 1, 1, 1, 4, 2, 1, 2, 2, 1, 3];
        assert!(rotations_contain(&runs(0x1, 15), &poly4));
        let r = runs(0x9, 31);
        assert_eq!(r.iter().sum::<usize>(), 31);
        assert_eq!(r.iter().max(), poly5.iter().max());
        assert_eq!(runs(0x8, 511).iter().max(), Some(&9));
        assert_eq!(runs(0x2, 465).iter().sum::<usize>(), 465);
        assert_eq!(runs(0x3, 465).iter().sum::<usize>(), 465);
        assert_eq!(runs(0xE, 93).iter().sum::<usize>(), 93);
        assert_eq!(runs(0xF, 93).iter().sum::<usize>(), 93);
    }

    #[test]
    fn constant_output_follows_the_volume() {
        let mut audio = Audio::new(3_579_545.0);
        for clock in (0..228).cycle().take(228 * 40) {
            audio.tick(clock as u8);
        }
        audio.write_volume(0, 15);
        assert_eq!(audio.channels[0].output(), 15);
        audio.write_volume(0, 3);
        assert_eq!(audio.channels[0].output(), 3);
    }

    #[test]
    fn frequency_divider() {
        let mut channel = Channel {
            audc: 4,
            audf: 9,
            audv: 1,
            ..Default::default()
        };
        let mut edges = Vec::new();
        let mut last = 0;
        for i in 0..200 {
            channel.phase_1();
            channel.phase_2();
            if channel.output() != last {
                last = channel.output();
                edges.push(i);
            }
        }
        assert!(edges.windows(2).all(|e| e[1] - e[0] == 10), "{edges:?}");
    }

    #[test]
    fn sample_rate() {
        let mut audio = Audio::new(3_579_545.0);
        for _ in 0..3_579_545 / 3 {
            audio.advance(3);
        }
        assert_eq!(audio.samples.len(), MAX_SAMPLES);
    }

    #[test]
    fn audio_that_was_skipped_is_dropped() {
        let mut audio = Audio::new(SAMPLE_RATE);
        audio.samples.extend(0..1000);
        assert_eq!(audio.take_samples(80)[0], 910);
        // A few extra stay for the next call
        assert_eq!(audio.take_samples(10), (990..1000).collect::<Vec<_>>());
    }
}

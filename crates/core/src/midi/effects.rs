//! Reverb and chorus, which all voices share

use super::voice::BLOCK;
use super::SAMPLE_RATE;

type Mono = [f32; BLOCK];
type Stereo = [[f32; 2]; BLOCK];

/// A delay whose length is the one of its buffer
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Delay {
    #[serde(with = "crate::serde_state::f32_blob")]
    buffer: Vec<f32>,
    at: usize,
    /// The low-pass filter in the loop of a comb
    low: f32,
}

impl Delay {
    fn new(length: usize) -> Self {
        Self {
            buffer: vec![0.0; length],
            at: 0,
            low: 0.0,
        }
    }

    fn exchange(&mut self, v: f32) {
        self.buffer[self.at] = v;
        self.at += 1;
        if self.at == self.buffer.len() {
            self.at = 0;
        }
    }

    fn comb(&mut self, v: f32) -> f32 {
        const FEEDBACK: f32 = 0.8;
        const DAMPING: f32 = 0.3;
        let out = self.buffer[self.at];
        self.low = out * (1.0 - DAMPING) + self.low * DAMPING;
        self.exchange(v + self.low * FEEDBACK);
        out
    }

    fn all_pass(&mut self, v: f32) -> f32 {
        let out = self.buffer[self.at];
        self.exchange(v + out * 0.5);
        out - v
    }
}

/// The reverb of Schroeder and Moorer with the lengths of Jezar's Freeverb,
/// which is in the public domain: eight combs side by side, then four all-pass
/// filters after each other, for each side
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Reverb {
    combs: [Vec<Delay>; 2],
    all_passes: [Vec<Delay>; 2],
}

impl Reverb {
    const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
    const ALL_PASSES: [usize; 4] = [556, 441, 341, 225];
    const GAIN: f32 = 0.045;

    pub fn new() -> Self {
        // The right side is a little longer
        let delays = |lengths: &[usize]| {
            [0, 23].map(|more| lengths.iter().map(|&v| Delay::new(v + more)).collect())
        };
        Self {
            combs: delays(&Self::COMBS),
            all_passes: delays(&Self::ALL_PASSES),
        }
    }

    pub fn add(&mut self, input: &Mono, out: &mut Stereo) {
        for (&v, frame) in input.iter().zip(out) {
            for (side, out) in frame.iter_mut().enumerate() {
                let combs = self.combs[side].iter_mut();
                let sum = combs.map(|comb| comb.comb(v)).sum();
                let all_passes = self.all_passes[side].iter_mut();
                *out += all_passes.fold(sum, |v, filter| filter.all_pass(v)) * Self::GAIN;
            }
        }
    }
}

/// Delays that slowly get longer and shorter
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Chorus {
    #[serde(with = "crate::serde_state::f32_blob")]
    buffer: Vec<f32>,
    at: usize,
    /// 0 to 1
    phase: f32,
}

impl Chorus {
    const LENGTH: usize = 2048;
    const TAPS: usize = 4;
    const FREQUENCY: f32 = 0.4;
    /// Samples
    const MIDDLE: f32 = 700.0;
    const DEPTH: f32 = 130.0;

    pub fn new() -> Self {
        Self {
            buffer: vec![0.0; Self::LENGTH],
            at: 0,
            phase: 0.0,
        }
    }

    pub fn add(&mut self, input: &Mono, out: &mut Stereo) {
        for (&v, frame) in input.iter().zip(out) {
            self.at = (self.at + 1) % Self::LENGTH;
            self.buffer[self.at] = v;
            self.phase = (self.phase + Self::FREQUENCY / SAMPLE_RATE as f32).fract();
            for tap in 0..Self::TAPS {
                let phase = (self.phase + tap as f32 / Self::TAPS as f32).fract();
                let wave = 1.0 - 4.0 * (phase - 0.5).abs();
                let delay = Self::MIDDLE + Self::DEPTH * wave;
                let (whole, part) = (delay as usize, delay.fract());
                let read = |back| self.buffer[(self.at + Self::LENGTH - back) % Self::LENGTH];
                let v = read(whole) * (1.0 - part) + read(whole + 1) * part;
                frame[tap & 1] += v;
            }
        }
    }
}

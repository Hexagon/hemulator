//! Reverb and chorus, which all voices share
//!
//! Both have the settings of Roland's GS, with its defaults. Roland gives their
//! names and ranges, but neither units nor what the types ("macros") are made of.
//! Those are our own choice, such that the defaults sound as without GS.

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

    fn comb(&mut self, v: f32, feedback: f32, damping: f32) -> f32 {
        let out = self.buffer[self.at];
        self.low = out * (1.0 - damping) + self.low * damping;
        self.exchange(v + self.low * feedback);
        out
    }

    fn all_pass(&mut self, v: f32) -> f32 {
        let out = self.buffer[self.at];
        self.exchange(v + out * 0.5);
        out - v
    }
}

/// The low-pass filter before an effect: off at 0, and darker up to 7
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Darker {
    setting: u8,
    low: f32,
}

impl Darker {
    fn filter(&mut self, input: &Mono) -> Mono {
        if self.setting == 0 {
            return *input;
        }
        // 8 kHz to 1 kHz
        let frequency = 8000.0 * 2f32.powf((1.0 - self.setting as f32) / 2.0);
        let part = 1.0 - (-std::f32::consts::TAU * frequency / SAMPLE_RATE as f32).exp();
        input.map(|v| {
            self.low += (v - self.low) * part;
            self.low
        })
    }
}

/// As the values come: 0 to 127
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ReverbSettings {
    /// Three rooms, two halls, a plate, an echo, and one that changes sides
    character: u8,
    level: u8,
    time: u8,
    echo_feedback: u8,
}

impl Default for ReverbSettings {
    fn default() -> Self {
        Self {
            character: 4,
            level: 64,
            time: 64,
            echo_feedback: 0,
        }
    }
}

/// The reverb of Schroeder and Moorer with the lengths of Jezar's Freeverb,
/// which is in the public domain: eight combs side by side, then four all-pass
/// filters after each other, for each side
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Reverb {
    combs: [Vec<Delay>; 2],
    all_passes: [Vec<Delay>; 2],
    #[serde(default)]
    settings: ReverbSettings,
    #[serde(default)]
    darker: Darker,
    /// Empty until an echo is chosen
    #[serde(default, with = "crate::serde_state::f32_blob")]
    echo: Vec<f32>,
    #[serde(default)]
    echo_at: usize,
}

impl Reverb {
    const COMBS: [usize; 8] = [1116, 1188, 1277, 1356, 1422, 1491, 1557, 1617];
    const ALL_PASSES: [usize; 4] = [556, 441, 341, 225];
    const GAIN: f32 = 0.045;
    /// The first type that is an echo
    const ECHO: u8 = 6;
    /// Samples for a step of the time of an echo: 4 ms
    const ECHO_STEP: usize = SAMPLE_RATE as usize / 250;
    /// Both sides of the longest
    const ECHO_LENGTH: usize = 2 * 127 * Self::ECHO_STEP + 1;
    const ECHO_GAIN: f32 = 2.0;
    /// How long each type lasts beside the second hall, and how fast high tones
    /// fade
    const TYPES: [(f32, f32); 6] = [
        (0.4, 0.5),
        (0.55, 0.4),
        (0.7, 0.3),
        (0.85, 0.3),
        (1.0, 0.3),
        (0.9, 0.1),
    ];

    pub fn new() -> Self {
        // The right side is a little longer
        let delays = |lengths: &[usize]| {
            [0, 23].map(|more| lengths.iter().map(|&v| Delay::new(v + more)).collect())
        };
        Self {
            combs: delays(&Self::COMBS),
            all_passes: delays(&Self::ALL_PASSES),
            settings: ReverbSettings::default(),
            darker: Darker::default(),
            echo: Vec::new(),
            echo_at: 0,
        }
    }

    /// The settings as after power on
    pub fn reset(&mut self) {
        self.choose(4);
        self.settings = ReverbSettings::default();
        self.darker.setting = 0;
    }

    /// Change a setting: type, character, filter, level, time and feedback
    pub fn set(&mut self, setting: u8, v: u8) {
        match setting {
            0 => {
                self.reset();
                self.choose(v);
                if self.is_echo() {
                    self.settings.echo_feedback = 64;
                }
            }
            1 => self.choose(v),
            2 => self.darker.setting = v.min(7),
            3 => self.settings.level = v,
            4 => self.settings.time = v,
            5 => self.settings.echo_feedback = v,
            _ => {}
        }
    }

    fn is_echo(&self) -> bool {
        self.settings.character >= Self::ECHO
    }

    fn choose(&mut self, character: u8) {
        let was_echo = self.is_echo();
        self.settings.character = character.min(7);
        if self.is_echo() == was_echo {
            return;
        }
        // What is left in the other one would come back later
        for delay in self.combs.iter_mut().chain(&mut self.all_passes).flatten() {
            delay.buffer.fill(0.0);
            delay.low = 0.0;
        }
        self.echo.clear();
        if self.is_echo() {
            self.echo.resize(Self::ECHO_LENGTH, 0.0);
        }
        self.echo_at = 0;
    }

    /// How long it lasts beside the default. The time doubles with 32 steps
    fn length(&self) -> f32 {
        let time = 2f32.powf((self.settings.time as f32 - 64.0) / 32.0);
        Self::TYPES[self.settings.character as usize].0 * time
    }

    fn echo_feedback(&self) -> f32 {
        self.settings.echo_feedback as f32 / 127.0 * 0.9
    }

    /// Seconds until nothing is heard any more
    pub fn tail(&self) -> f32 {
        if !self.is_echo() {
            return 5.0 * self.length().max(1.0);
        }
        // Times until it is weaker by 80 dB
        let times = 1e-4f32.ln() / self.echo_feedback().max(1e-4).ln();
        1.0 + (times + 1.0) * 2.0 * self.settings.time as f32 * 0.004
    }

    fn add_echo(&mut self, input: &Mono, out: &mut Stereo) {
        let time = self.settings.time.max(1) as usize * Self::ECHO_STEP;
        let changes_side = self.settings.character > Self::ECHO;
        let feedback = self.echo_feedback();
        let gain = Self::ECHO_GAIN * self.settings.level as f32 / 64.0;
        let length = self.echo.len();
        for (&v, frame) in input.iter().zip(out) {
            let read = |back| self.echo[(self.echo_at + length - back) % length];
            let first = read(time);
            let second = if changes_side { read(2 * time) } else { first };
            self.echo[self.echo_at] = v + second * feedback;
            self.echo_at = (self.echo_at + 1) % length;
            frame[0] += first * gain;
            frame[1] += second * gain;
        }
    }

    pub fn add(&mut self, input: &Mono, out: &mut Stereo) {
        let input = self.darker.filter(input);
        if self.is_echo() {
            self.add_echo(&input, out);
            return;
        }
        let feedback = 0.8f32.powf(1.0 / self.length());
        let damping = Self::TYPES[self.settings.character as usize].1;
        let gain = Self::GAIN * self.settings.level as f32 / 64.0;
        for (&v, frame) in input.iter().zip(out) {
            for (side, out) in frame.iter_mut().enumerate() {
                let combs = self.combs[side].iter_mut();
                let sum = combs.map(|comb| comb.comb(v, feedback, damping)).sum();
                let all_passes = self.all_passes[side].iter_mut();
                *out += all_passes.fold(sum, |v, filter| filter.all_pass(v)) * gain;
            }
        }
    }
}

/// As the values come: 0 to 127
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct ChorusSettings {
    level: u8,
    feedback: u8,
    delay: u8,
    rate: u8,
    depth: u8,
    to_reverb: u8,
}

impl Default for ChorusSettings {
    fn default() -> Self {
        Self {
            level: 64,
            feedback: 8,
            delay: 80,
            rate: 3,
            depth: 19,
            to_reverb: 0,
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
    #[serde(default)]
    settings: ChorusSettings,
    #[serde(default)]
    darker: Darker,
}

impl Chorus {
    const LENGTH: usize = 2048;
    const TAPS: usize = 4;
    /// For a step of the rate
    const FREQUENCY: f32 = 0.4 / 3.0;
    /// Samples for a step of the delay and of the depth
    const MIDDLE: f32 = 700.0 / 80.0;
    const DEPTH: f32 = 130.0 / 19.0;
    /// Feedback, delay, rate and depth of each type: four of chorus, one with
    /// feedback, a flanger, and two short delays. The third is the default.
    const TYPES: [[u8; 4]; 8] = [
        [0, 60, 2, 10],
        [4, 70, 3, 15],
        [8, 80, 3, 19],
        [8, 90, 4, 26],
        [64, 80, 2, 24],
        [100, 10, 2, 5],
        [0, 127, 0, 0],
        [80, 127, 0, 0],
    ];

    pub fn new() -> Self {
        Self {
            buffer: vec![0.0; Self::LENGTH],
            at: 0,
            phase: 0.0,
            settings: ChorusSettings::default(),
            darker: Darker::default(),
        }
    }

    /// The settings as after power on
    pub fn reset(&mut self) {
        self.settings = ChorusSettings::default();
        self.darker.setting = 0;
    }

    /// Change a setting: type, filter, level, feedback, delay, rate, depth, and
    /// how much goes to the reverb
    pub fn set(&mut self, setting: u8, v: u8) {
        let settings = &mut self.settings;
        match setting {
            0 => {
                let [feedback, delay, rate, depth] = Self::TYPES[v.min(7) as usize];
                *settings = ChorusSettings {
                    feedback,
                    delay,
                    rate,
                    depth,
                    ..ChorusSettings::default()
                };
                self.darker.setting = 0;
            }
            1 => self.darker.setting = v.min(7),
            2 => settings.level = v,
            3 => settings.feedback = v,
            4 => settings.delay = v,
            5 => settings.rate = v,
            6 => settings.depth = v,
            7 => settings.to_reverb = v,
            _ => {}
        }
    }

    /// `reverb` is what goes to the reverb
    pub fn add(&mut self, input: &Mono, out: &mut Stereo, reverb: &mut Mono) {
        let input = self.darker.filter(input);
        let gain = self.settings.level as f32 / 64.0;
        let feedback = self.settings.feedback as f32 / 127.0 * 0.9;
        let middle = Self::MIDDLE * self.settings.delay as f32;
        let depth = Self::DEPTH * self.settings.depth as f32;
        let step = Self::FREQUENCY * self.settings.rate as f32 / SAMPLE_RATE as f32;
        let to_reverb = self.settings.to_reverb as f32 / 127.0 * 0.5;
        for ((&v, frame), reverb) in input.iter().zip(out).zip(reverb) {
            self.at = (self.at + 1) % Self::LENGTH;
            self.buffer[self.at] = v;
            self.phase = (self.phase + step).fract();
            for tap in 0..Self::TAPS {
                let phase = (self.phase + tap as f32 / Self::TAPS as f32).fract();
                let wave = 1.0 - 4.0 * (phase - 0.5).abs();
                let delay = (middle + depth * wave).clamp(1.0, (Self::LENGTH - 2) as f32);
                let (whole, part) = (delay as usize, delay.fract());
                let read = |back| self.buffer[(self.at + Self::LENGTH - back) % Self::LENGTH];
                let v = read(whole) * (1.0 - part) + read(whole + 1) * part;
                if tap == 0 {
                    self.buffer[self.at] += v * feedback;
                }
                frame[tap & 1] += v * gain;
                *reverb += v * gain * to_reverb;
            }
        }
    }
}

//! Texas Instruments SN76489 Programmable Sound Generator
//!
//! Used as a discrete chip (SN76489AN) in the SG-1000, SC-3000 and ColecoVision,
//! and integrated in the video chip of the Master System and Game Gear.
//!
//! # Architecture
//! - 3 square wave tone channels with 10-bit half periods
//! - 1 noise channel: a linear feedback shift register (LFSR) clocked at one of
//!   three fixed rates or by the third tone channel
//! - 4-bit attenuation per channel in steps of 2 dB
//!
//! # Clocking
//! The input clock is divided by 16. A tone register value of `N` gives the
//! frequency `CLK / (32 × N)`. The noise shift register moves once per full
//! period of its counter, so noise rate 0 is `CLK / 512`.
//!
//! # Variants
//! The discrete chip and Sega's integrated version differ in the noise shift
//! register and in what a tone register value of 0 means, see [`Sn76489Variant`].

use crate::apu::sampler::{Sampler, SAMPLE_HZ};
use crate::apu::{AudioChip, TimingMode};
use serde::{Deserialize, Serialize};

/// Input clocks that the chip takes to load a byte, with its READY output low
pub const WRITE_CLOCKS: u32 = 32;

/// Input clocks per step of the tone and noise counters
const PRESCALER: u32 = 16;

/// Level of a channel in the samples of [`Sn76489Adapter`]. All four at full volume
/// add up to 2, which is the whole range of a [`Sampler`].
const CHANNEL_LEVEL: f32 = 0.5;

/// Which version of the chip to emulate
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Sn76489Variant {
    /// Discrete SN76489AN: 15-bit LFSR tapped at bits 0 and 1; tone value 0
    /// counts as 1024
    Discrete,
    /// Sega's integrated version (SMS, Game Gear, Mega Drive): 16-bit LFSR tapped
    /// at bits 0 and 3; tone values 0 and 1 give a constant high output, which
    /// games use to play samples through the volume register
    #[default]
    Sega,
}

impl Sn76489Variant {
    /// LFSR contents after a write to the noise register
    fn lfsr_reset(self) -> u16 {
        match self {
            Self::Discrete => 0x4000,
            Self::Sega => 0x8000,
        }
    }

    /// LFSR bits that are combined to make white noise
    fn white_noise_taps(self) -> u16 {
        match self {
            Self::Discrete => 0x0003,
            Self::Sega => 0x0009,
        }
    }
}

/// SN76489 PSG state
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(default)]
pub struct Sn76489Psg {
    variant: Sn76489Variant,

    // Tone generators
    tone_freq: [u16; 3],    // 10-bit half periods
    tone_counter: [u16; 3], // Current counter values
    tone_output: [bool; 3], // Current output state

    // Noise generator
    noise_control: u8,    // Noise control register
    noise_lfsr: u16,      // Linear feedback shift register; bit 0 is the output
    noise_counter: u16,   // Noise counter
    noise_flipflop: bool, // Divides the counter by 2; clocks the LFSR when it rises

    // Volume control (4-bit, 0=max, 15=min/mute)
    volume: [u8; 4],

    /// Which channels are heard on the left (bits 4-7) and right side (bits 0-3).
    /// Only the Game Gear can change it, see [`Self::set_stereo`].
    stereo: u8,

    // Latched register: (channel << 1) | is_volume
    latched_reg: u8,

    #[serde(skip)]
    timing_mode: TimingMode,

    // Input clocks since the counters last moved
    prescaler: u8,

    /// Input clocks until the READY output is high again
    busy: u8,
}

impl Default for Sn76489Psg {
    fn default() -> Self {
        Self::new(TimingMode::Ntsc)
    }
}

impl Sn76489Psg {
    /// Create the Sega variant of the chip
    pub fn new(timing_mode: TimingMode) -> Self {
        Self::with_variant(Sn76489Variant::Sega, timing_mode)
    }

    /// Create a given variant of the chip
    pub fn with_variant(variant: Sn76489Variant, timing_mode: TimingMode) -> Self {
        Self {
            variant,
            tone_freq: [0; 3],
            tone_counter: [0; 3],
            tone_output: [false; 3],
            noise_control: 0,
            noise_lfsr: variant.lfsr_reset(),
            noise_counter: 0,
            noise_flipflop: false,
            volume: [0x0F; 4], // All channels muted
            stereo: 0xFF,
            latched_reg: 0,
            timing_mode,
            prescaler: 0,
            busy: 0,
        }
    }

    /// Write a byte to the PSG, which the chip needs [`WRITE_CLOCKS`] for
    pub fn write(&mut self, data: u8) {
        self.busy = WRITE_CLOCKS as u8;
        let latch = data & 0x80 != 0;
        if latch {
            self.latched_reg = (data >> 4) & 0x07;
        }
        let channel = (self.latched_reg >> 1) as usize;
        if self.latched_reg & 1 != 0 {
            self.volume[channel] = data & 0x0F;
        } else if channel == 3 {
            self.noise_control = data & 0x07;
            self.noise_lfsr = self.variant.lfsr_reset();
        } else if latch {
            self.tone_freq[channel] = (self.tone_freq[channel] & 0x3F0) | (data & 0x0F) as u16;
        } else {
            self.tone_freq[channel] =
                (self.tone_freq[channel] & 0x00F) | ((data & 0x3F) as u16) << 4;
        }
    }

    /// Half period of a tone channel in counter steps
    fn tone_period(&self, channel: usize) -> u16 {
        match (self.tone_freq[channel], self.variant) {
            (0, Sn76489Variant::Discrete) => 0x400,
            (n, _) => n.max(1),
        }
    }

    /// Move the tone and noise counters one step (16 input clocks)
    fn step_counters(&mut self) {
        for i in 0..3 {
            self.tone_counter[i] = self.tone_counter[i].saturating_sub(1);
            if self.tone_counter[i] == 0 {
                self.tone_counter[i] = self.tone_period(i);
                let constant = self.variant == Sn76489Variant::Sega && self.tone_freq[i] <= 1;
                self.tone_output[i] = constant || !self.tone_output[i];
            }
        }

        self.noise_counter = self.noise_counter.saturating_sub(1);
        if self.noise_counter == 0 {
            self.noise_counter = match self.noise_control & 0x03 {
                3 => self.tone_period(2),
                rate => 0x10 << rate,
            };
            self.noise_flipflop = !self.noise_flipflop;
            if self.noise_flipflop {
                self.shift_noise();
            }
        }
    }

    fn shift_noise(&mut self) {
        let taps = if self.noise_control & 0x04 != 0 {
            self.variant.white_noise_taps()
        } else {
            0x0001 // "Periodic noise": the output is fed back
        };
        let feedback = (self.noise_lfsr & taps).count_ones() % 2 == 1;
        self.noise_lfsr >>= 1;
        if feedback {
            self.noise_lfsr |= self.variant.lfsr_reset();
        }
    }

    /// Stereo register of the Game Gear: bits 4-7 let channels 0-3 through to the
    /// left side, and bits 0-3 to the right side
    pub fn set_stereo(&mut self, channels: u8) {
        self.stereo = channels;
    }

    /// Current output level: 0.0 to 1.0 per channel, summed
    pub fn level(&self) -> f32 {
        self.level_of(0x0F)
    }

    /// Current output level on the left and right side
    pub fn stereo_level(&self) -> [f32; 2] {
        [self.stereo >> 4, self.stereo & 0x0F].map(|channels| self.level_of(channels))
    }

    /// Output level of the channels whose bits are set
    fn level_of(&self, channels: u8) -> f32 {
        let [a, b, c] = self.tone_output;
        [a, b, c, self.noise_lfsr & 1 != 0]
            .into_iter()
            .enumerate()
            .filter(|&(i, high)| high && channels & 1 << i != 0)
            .map(|(i, _)| Self::volume_to_amplitude(self.volume[i]))
            .sum()
    }

    /// Input clocks until the READY output is high: the chip still loads the last
    /// write. Some machines connect it to the WAIT input of the CPU.
    pub fn clocks_to_ready(&self) -> u32 {
        self.busy as u32
    }

    /// Input clocks until the output level can change
    pub fn clocks_to_step(&self) -> u32 {
        PRESCALER - self.prescaler as u32
    }

    /// Advance at most [`Self::clocks_to_step`] input clocks
    pub fn advance(&mut self, clocks: u32) {
        self.busy = self.busy.saturating_sub(clocks as u8);
        self.prescaler += clocks as u8;
        if self.prescaler as u32 >= PRESCALER {
            self.prescaler = 0;
            self.step_counters();
        }
    }

    /// Convert 4-bit attenuation to amplitude (0=max, 2 dB per step, 15=mute)
    fn volume_to_amplitude(volume: u8) -> f32 {
        const AMPLITUDES: [f32; 16] = [
            1.0, 0.794_328, 0.630_957, 0.501_187, 0.398_107, 0.316_228, 0.251_189, 0.199_526,
            0.158_489, 0.125_893, 0.1, 0.079_433, 0.063_096, 0.050_119, 0.039_811, 0.0,
        ];
        AMPLITUDES[(volume & 0x0F) as usize]
    }

    /// Reset the PSG to initial state
    pub fn reset_state(&mut self) {
        *self = Self::with_variant(self.variant, self.timing_mode);
    }

    /// Get PSG state for save state
    pub fn get_state(&self) -> serde_json::Value {
        serde_json::to_value(self).unwrap_or_default()
    }

    /// Set PSG state from save state. The variant stays as it is.
    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        let mut psg = Self::deserialize(state)?;
        psg.variant = self.variant;
        psg.timing_mode = self.timing_mode;
        // Keep a corrupted or hand-edited state within the hardware's ranges
        psg.prescaler = psg.prescaler.min(PRESCALER as u8 - 1);
        psg.latched_reg &= 0x07;
        psg.busy = psg.busy.min(WRITE_CLOCKS as u8);
        *self = psg;
        Ok(())
    }
}

impl AudioChip for Sn76489Psg {
    fn write_register(&mut self, _addr: u16, val: u8) {
        // The chip has a single write port
        self.write(val);
    }

    fn clock(&mut self) -> i16 {
        self.advance(1);
        (self.level() / 4.0 * 32767.0) as i16
    }

    fn timing(&self) -> TimingMode {
        self.timing_mode
    }

    fn reset(&mut self) {
        self.reset_state();
    }
}

/// An [`Sn76489Psg`] with conversion to 44.1 kHz audio.
///
/// The owner calls [`Self::run`] with the elapsed CPU cycles while it emulates, so
/// register writes take effect at the right moment within a frame, and collects
/// the audio with [`Self::generate_samples`].
///
/// Used by the SMS (`SmsPsg`), SG-1000 (`Sg1000Psg`), and ColecoVision
/// (`ColecoVisionPsg`).
pub struct Sn76489Adapter {
    psg: Sn76489Psg,
    timing: TimingMode,
    cpu_hz_ntsc: f64,
    cpu_hz_pal: f64,
    /// Left side, or everything on systems without stereo
    output: Sampler,
    right: Option<Sampler>,
}

impl Sn76489Adapter {
    /// Create an adapter for the Sega variant with the given initial timing mode
    /// and CPU clock rates.
    pub fn new(timing: TimingMode, cpu_hz_ntsc: f64, cpu_hz_pal: f64) -> Self {
        Self::with_variant(Sn76489Variant::Sega, timing, cpu_hz_ntsc, cpu_hz_pal)
    }

    /// Create an adapter for a given variant of the chip.
    pub fn with_variant(
        variant: Sn76489Variant,
        timing: TimingMode,
        cpu_hz_ntsc: f64,
        cpu_hz_pal: f64,
    ) -> Self {
        Self {
            psg: Sn76489Psg::with_variant(variant, timing),
            timing,
            cpu_hz_ntsc,
            cpu_hz_pal,
            output: Sampler::default(),
            right: None,
        }
    }

    /// Produce two channels, for a machine with the stereo register of the Game Gear
    pub fn into_stereo(self) -> Self {
        Self {
            right: Some(self.output.clone()),
            ..self
        }
    }

    /// See [`Sn76489Psg::set_stereo`]
    pub fn set_stereo(&mut self, channels: u8) {
        self.psg.set_stereo(channels);
    }

    /// Write a byte to the PSG.
    pub fn write(&mut self, data: u8) {
        self.psg.write(data);
    }

    /// See [`Sn76489Psg::clocks_to_ready`]
    pub fn clocks_to_ready(&self) -> u32 {
        self.psg.clocks_to_ready()
    }

    /// Set timing mode (NTSC/PAL).
    pub fn set_timing(&mut self, timing: TimingMode) {
        self.timing = timing;
        self.psg.timing_mode = timing;
    }

    /// Reset the PSG and drop the audio produced so far.
    pub fn reset(&mut self) {
        self.psg.reset();
        self.clear_output();
    }

    fn clear_output(&mut self) {
        self.output = Sampler::default();
        self.right = self.right.is_some().then(Sampler::default);
    }

    fn cycles_per_sample(&self) -> f64 {
        let cpu_hz = match self.timing {
            TimingMode::Ntsc | TimingMode::Gba => self.cpu_hz_ntsc,
            TimingMode::Pal => self.cpu_hz_pal,
        };
        cpu_hz / SAMPLE_HZ
    }

    /// Advance the chip by a number of CPU cycles.
    pub fn run(&mut self, cycles: u32) {
        self.run_mixed(cycles, 1.0, |_| 0.0);
    }

    /// The same at a volume, together with another chip. `other` runs that chip
    /// for a number of cycles and returns the sum of its level over them.
    pub fn run_mixed(&mut self, mut cycles: u32, volume: f32, mut other: impl FnMut(u32) -> f32) {
        while cycles > 0 {
            if self.output.clocks_left() == 0 {
                let cycles_per_sample = self.cycles_per_sample();
                self.output.finish_sample(cycles_per_sample);
                if let Some(right) = &mut self.right {
                    right.finish_sample(cycles_per_sample);
                }
            }
            let clocks = cycles
                .min(self.psg.clocks_to_step())
                .min(self.output.clocks_left());
            let other = other(clocks);
            let sum = |level: f32| (level * volume * clocks as f32 + other) * CHANNEL_LEVEL;
            if let Some(right) = &mut self.right {
                let levels = self.psg.stereo_level();
                self.output.add_sum(sum(levels[0]), clocks);
                right.add_sum(sum(levels[1]), clocks);
            } else {
                self.output.add_sum(sum(self.psg.level()), clocks);
            }
            self.psg.advance(clocks);
            cycles -= clocks;
        }
    }

    /// CPU cycles to run before the next sample is there, if there are fewer than
    /// `count`
    pub fn cycles_short_of(&self, count: usize) -> Option<u32> {
        (self.output.len() < count).then(|| self.output.clocks_left() + 1)
    }

    /// Take `count` samples of the audio produced by [`Self::run`], for a stereo
    /// chip left and right in turns.
    ///
    /// The emulated time between two calls rarely is exactly `count` samples long.
    /// A small surplus is evened out by resampling. If too little time has been
    /// emulated the chip is run for the rest.
    pub fn generate_samples(&mut self, count: usize) -> Vec<i16> {
        while let Some(cycles) = self.cycles_short_of(count) {
            self.run(cycles);
        }
        let left = self.output.take(count);
        match &mut self.right {
            Some(right) => left
                .into_iter()
                .zip(right.take(count))
                .flat_map(|(l, r)| [l, r])
                .collect(),
            None => left,
        }
    }

    /// Serialise PSG state for save states.
    pub fn get_state(&self) -> serde_json::Value {
        serde_json::json!({
            "psg": self.psg.get_state(),
            "timing": match self.timing {
                TimingMode::Ntsc | TimingMode::Gba => "ntsc",
                TimingMode::Pal => "pal",
            },
            "output": self.output,
            "right": self.right,
        })
    }

    /// Restore PSG state from a save state.
    ///
    /// The chip variant and the CPU clock rates are constants of the system and
    /// keep their values.
    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        // States from before December 2026 have no output
        let output = match state.get("output") {
            Some(output) => Sampler::deserialize(output)?,
            None => Sampler::default(),
        };
        let right = match state.get("right").filter(|right| !right.is_null()) {
            Some(right) => Sampler::deserialize(right)?,
            // Both sides were the same before the stereo register was emulated
            None => output.clone(),
        };
        if right.len() != output.len() {
            return Err(serde::de::Error::custom("sound of unequal length"));
        }
        if let Some(psg_state) = state.get("psg") {
            self.psg.set_state(psg_state)?;
        }
        if let Some(timing_str) = state.get("timing").and_then(|v| v.as_str()) {
            self.set_timing(match timing_str {
                "pal" => TimingMode::Pal,
                _ => TimingMode::Ntsc,
            });
        }
        self.output = output;
        self.right = self.right.is_some().then_some(right);
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_psg_creation() {
        let psg = Sn76489Psg::new(TimingMode::Ntsc);
        assert_eq!(psg.volume, [0x0F; 4]); // All muted
    }

    #[test]
    fn test_psg_volume_write() {
        let mut psg = Sn76489Psg::new(TimingMode::Ntsc);

        // Latch tone 0, volume
        psg.write(0x90); // Channel 0, volume, value 0 (max)
        assert_eq!(psg.volume[0], 0x00);

        // Latch tone 1, volume 5
        psg.write(0xB5); // Channel 1, volume, value 5
        assert_eq!(psg.volume[1], 0x05);

        // Latch tone 2, volume F (mute)
        psg.write(0xDF); // Channel 2, volume, value F
        assert_eq!(psg.volume[2], 0x0F);
    }

    #[test]
    fn test_psg_tone_frequency() {
        let mut psg = Sn76489Psg::new(TimingMode::Ntsc);

        // Set channel 0 frequency to 0x1A4
        psg.write(0x84); // Latch tone 0, data, low 4 bits = 0x4
        psg.write(0x1A); // High 6 bits = 0x1A

        assert_eq!(psg.tone_freq[0], 0x1A4);
    }

    #[test]
    fn test_psg_noise_control() {
        let mut psg = Sn76489Psg::new(TimingMode::Ntsc);

        // Set noise to white noise, rate 3 (uses tone 2)
        psg.write(0xE7); // Latch noise, control = 0x7

        assert_eq!(psg.noise_control, 0x07);
    }

    // -------------------------------------------------------------------------
    // Sn76489Adapter tests
    // -------------------------------------------------------------------------

    #[test]
    fn a_write_takes_32_clocks() {
        let mut psg = Sn76489Psg::new(TimingMode::Ntsc);
        assert_eq!(psg.clocks_to_ready(), 0);
        psg.write(0x9F);
        psg.advance(10);
        assert_eq!(psg.clocks_to_ready(), WRITE_CLOCKS - 10);
        for _ in 0..3 {
            psg.advance(psg.clocks_to_step());
        }
        assert_eq!(psg.clocks_to_ready(), 0);
    }

    #[test]
    fn test_adapter_generate_samples_length() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        let samples = adapter.generate_samples(100);
        assert_eq!(samples.len(), 100);
    }

    #[test]
    fn test_adapter_generate_samples_silent_by_default() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        let samples = adapter.generate_samples(100);
        assert!(
            samples.iter().all(|&s| s == 0),
            "Expected silent output from a freshly created adapter (all channels muted)"
        );
    }

    #[test]
    fn test_adapter_set_timing_keeps_psg_in_sync() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        adapter.set_timing(TimingMode::Pal);
        assert_eq!(adapter.timing, TimingMode::Pal);
        assert_eq!(adapter.psg.timing_mode, TimingMode::Pal);
    }

    /// Verify that the ÷16 prescaler correctly gates the tone counters.
    ///
    /// With a non-zero frequency register, the tone output must not toggle
    /// before 16 `clock()` calls have been made (prescaler has not fired
    /// yet), and must toggle exactly on the 16th call (first prescaler fire
    /// hits a zero-initialized counter → reload + toggle).
    #[test]
    fn test_prescaler_tone_advances_every_16_clocks() {
        let mut psg = Sn76489Psg::new(TimingMode::Ntsc);

        // Set tone 0 to frequency register = 1, unmute channel 0.
        psg.write(0x81); // latch tone 0, low 4 bits = 1
        psg.write(0x00); // high bits = 0 → freq register = 1
        psg.write(0x90); // channel 0 volume = 0 (max)

        let initial_output = psg.tone_output[0];

        // Clocks 1–15: prescaler counter advances from 0 to 15 but has not
        // wrapped back to 0, so tone counters are never decremented and the
        // output must stay unchanged.
        for i in 0..15 {
            psg.clock();
            assert_eq!(
                psg.tone_output[0],
                initial_output,
                "output must not toggle before the prescaler fires (call {})",
                i + 1
            );
        }

        // Clock 16: prescaler fires (counter wraps to 0). tone_counter[0] == 0
        // → reload to 1 and toggle the output.
        psg.clock();
        assert_ne!(
            psg.tone_output[0], initial_output,
            "output must toggle on the 16th clock() call (first prescaler fire)"
        );
    }

    #[test]
    fn test_volume_steps_are_2_db() {
        for volume in 0..15u8 {
            let expected = 10f32.powf(-2.0 * volume as f32 / 20.0);
            let actual = Sn76489Psg::volume_to_amplitude(volume);
            assert!((actual - expected).abs() < 1e-5);
        }
        assert_eq!(Sn76489Psg::volume_to_amplitude(15), 0.0);
    }

    /// Input clocks between rising edges of the output, with one channel audible
    fn output_period(psg: &mut Sn76489Psg) -> u32 {
        let rising_edge = |psg: &mut Sn76489Psg| {
            let mut previous = psg.level() > 0.0;
            for clocks in 1..1_000_000 {
                psg.clock();
                let high = psg.level() > 0.0;
                if high && !previous {
                    return clocks;
                }
                previous = high;
            }
            panic!("no edge");
        };
        rising_edge(psg);
        rising_edge(psg)
    }

    #[test]
    fn test_tone_period_is_32_n() {
        for n in [2u16, 0x0FE, 0x3FF] {
            let mut psg = Sn76489Psg::new(TimingMode::Ntsc);
            psg.write(0x80 | (n & 0x0F) as u8);
            psg.write((n >> 4) as u8);
            psg.write(0x90);
            assert_eq!(output_period(&mut psg), 32 * n as u32);
        }
    }

    #[test]
    fn test_tone_zero_depends_on_variant() {
        let mut psg = Sn76489Psg::with_variant(Sn76489Variant::Discrete, TimingMode::Ntsc);
        psg.write(0x90);
        assert_eq!(output_period(&mut psg), 32 * 0x400);

        let mut psg = Sn76489Psg::with_variant(Sn76489Variant::Sega, TimingMode::Ntsc);
        psg.write(0x90);
        for _ in 0..16 {
            psg.clock();
        }
        for _ in 0..1000 {
            assert!(psg.clock() > 0);
        }
    }

    #[test]
    fn test_periodic_noise_repeats_with_shift_register_length() {
        for (variant, length) in [(Sn76489Variant::Discrete, 15), (Sn76489Variant::Sega, 16)] {
            let mut psg = Sn76489Psg::with_variant(variant, TimingMode::Ntsc);
            psg.write(0xE0); // Periodic, CLK/512
            psg.write(0xF0);
            assert_eq!(output_period(&mut psg), 512 * length);
        }
    }

    #[test]
    fn test_white_noise_sequence_length() {
        for (variant, length) in [
            (Sn76489Variant::Discrete, 32767),
            (Sn76489Variant::Sega, 57337),
        ] {
            let mut psg = Sn76489Psg::with_variant(variant, TimingMode::Ntsc);
            psg.write(0xE4);
            let start = psg.noise_lfsr;
            let mut steps = 0;
            loop {
                psg.shift_noise();
                steps += 1;
                if psg.noise_lfsr == start {
                    break;
                }
            }
            assert_eq!(steps, length);
        }
    }

    #[test]
    fn test_adapter_does_not_clip_with_all_channels_at_full_volume() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        for channel in 0..3 {
            adapter.write(0x80 | channel << 5 | 0x0F);
            adapter.write(0x20); // 218 Hz
        }
        adapter.write(0xE4);
        for channel in 0..4 {
            adapter.write(0x90 | channel << 5);
        }
        // The clipped part of a wave would be flat at the end of the range.
        adapter.run(3_579_545 / 10);
        let samples = adapter.generate_samples(4_410);
        let range = i16::MIN + 1..i16::MAX;
        assert!(samples.iter().all(|sample| range.contains(sample)));
        assert!(samples.iter().any(|&sample| sample > 15_000));
    }

    #[test]
    fn test_adapter_writes_take_effect_within_a_frame() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        adapter.write(0x8F);
        adapter.write(0x00); // Tone 0: 7.5 kHz
        adapter.run(30_000);
        adapter.write(0x90);
        adapter.run(30_000);
        let samples = adapter.generate_samples(735);
        assert!(samples[..360].iter().all(|&s| s == 0));
        assert!(samples[375..].iter().any(|&s| s != 0));
    }

    #[test]
    fn test_adapter_evens_out_sample_counts() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        for _ in 0..100 {
            adapter.run(59_736); // 736 samples
            assert_eq!(adapter.generate_samples(733).len(), 733);
            assert!(adapter.output.len() < 2);
        }
        adapter.run(10_000_000);
        assert_eq!(adapter.generate_samples(735).len(), 735);
        assert_eq!(adapter.generate_samples(0).len(), 0);
    }

    #[test]
    fn test_adapter_state_roundtrip() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        adapter.write(0x90);
        adapter.write(0x84);
        adapter.write(0x01);
        adapter.write(0xE5);
        adapter.set_timing(TimingMode::Pal);
        adapter.run(12_345);

        let mut restored = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        restored.set_state(&adapter.get_state()).unwrap();
        assert_eq!(restored.timing, TimingMode::Pal);
        assert_eq!(restored.psg, adapter.psg);
    }

    #[test]
    fn test_state_from_older_version_or_damaged() {
        let mut adapter = Sn76489Adapter::new(TimingMode::Ntsc, 3_579_545.0, 3_546_894.0);
        let mut state = adapter.get_state();
        let psg = state["psg"].as_object_mut().unwrap();
        psg.remove("variant");
        psg.remove("noise_flipflop");
        psg.insert("prescaler".into(), 200.into());
        psg.insert("timing_mode".into(), "ntsc".into());
        adapter.set_state(&state).unwrap();
        assert_eq!(adapter.psg.prescaler, 15);
        adapter.generate_samples(5);
    }
}

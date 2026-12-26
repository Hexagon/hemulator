//! Mix of the two sound chips

use emu_core::apu::sn76489::{Sn76489Psg, Sn76489Variant};
use emu_core::apu::ym2612::{Variant, Ym2612, CLOCKS_PER_SAMPLE};
use emu_core::apu::TimingMode;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

/// Master clocks for a clock of the YM2612 and of the PSG
const FM_DIVIDER: u32 = 7;
const PSG_DIVIDER: u32 = 15;
/// Master clocks of a sample of the YM2612, which is also one of the mix
const SAMPLE_CLOCKS: u32 = CLOCKS_PER_SAMPLE * FM_DIVIDER;

/// Rate of the samples that the frontend asks for
const OUTPUT_HZ: f64 = 44_100.0;
/// Longest time of audio kept while nobody asks for samples
const MAX_BUFFERED: usize = 12_000;

/// Level of the chips in the output
const FM_GAIN: f32 = 5.6;
const PSG_GAIN: f32 = 3500.0;
/// The amplifier of the first model lets the lower tones through: the part of
/// the difference that the output follows in a sample, for 3.39 kHz.
const LOW_PASS: f32 = 0.33;
/// The same for the capacitor that removes the constant part
const HIGH_PASS: f32 = 0.0006;

/// Both sound chips and their output
#[derive(Serialize, Deserialize)]
pub struct Audio {
    fm: Ym2612,
    psg: Sn76489Psg,
    master_hz: f64,
    /// Master clocks into the current sample, as far as it is calculated
    position: u32,
    psg_position: u32,
    psg_sum: f32,
    /// Last sample of the YM2612. A reset moves its samples against the mix.
    fm_level: [i16; 2],

    // Not in states of version 0.0.44 and older
    #[serde(default)]
    low: [f32; 2],
    #[serde(default)]
    constant: [f32; 2],
    #[serde(skip)]
    samples: VecDeque<[f32; 2]>,
}

impl Audio {
    pub fn new(master_hz: f64) -> Self {
        Self {
            fm: Ym2612::new(Variant::Ym2612),
            psg: Sn76489Psg::with_variant(Sn76489Variant::Sega, TimingMode::Ntsc),
            master_hz,
            position: 0,
            psg_position: 0,
            psg_sum: 0.0,
            fm_level: [0; 2],
            low: [0.0; 2],
            constant: [0.0; 2],
            samples: VecDeque::new(),
        }
    }

    /// Run for a number of master clocks.
    pub fn run(&mut self, mut clocks: u32) {
        while clocks > 0 {
            let part = clocks.min(SAMPLE_CLOCKS - self.position);
            clocks -= part;
            self.run_part(part);
        }
    }

    fn run_part(&mut self, clocks: u32) {
        // The PSG first, because the end of the sample mixes both.
        self.psg_position += clocks;
        while self.psg_position >= PSG_DIVIDER {
            let count = (self.psg_position / PSG_DIVIDER).min(self.psg.clocks_to_step());
            self.psg_sum += self.psg.level() * (count * PSG_DIVIDER) as f32;
            self.psg.advance(count);
            self.psg_position -= count * PSG_DIVIDER;
        }

        let before = self.position / FM_DIVIDER;
        self.position += clocks;
        let fm_level = &mut self.fm_level;
        self.fm.run(self.position / FM_DIVIDER - before, |sample| {
            *fm_level = sample
        });
        if self.position == SAMPLE_CLOCKS {
            self.position = 0;
            let psg = std::mem::take(&mut self.psg_sum) / SAMPLE_CLOCKS as f32 * PSG_GAIN;
            self.mix(self.fm_level.map(|val| val as f32 * FM_GAIN + psg));
        }
    }

    fn mix(&mut self, input: [f32; 2]) {
        let mut output = [0.0; 2];
        for (side, &val) in input.iter().enumerate() {
            self.low[side] += (val - self.low[side]) * LOW_PASS;
            self.constant[side] += (self.low[side] - self.constant[side]) * HIGH_PASS;
            output[side] = self.low[side] - self.constant[side];
        }
        if self.samples.len() >= MAX_BUFFERED {
            self.samples.pop_front();
        }
        self.samples.push_back(output);
    }

    pub fn write_fm(&mut self, port: u8, val: u8) {
        self.fm.write(port, val);
    }

    pub fn fm_status(&self) -> u8 {
        self.fm.status()
    }

    pub fn reset_fm(&mut self) {
        self.fm.reset();
    }

    pub fn write_psg(&mut self, val: u8) {
        self.psg.write(val);
    }

    /// Take `count` samples for each side, one after the other. The rate is
    /// changed a little so that they fill the time that was emulated.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        let own_rate = self.master_hz / SAMPLE_CLOCKS as f64;
        let expected = count as f64 * own_rate / OUTPUT_HZ;
        // Much more than that is left from a time without output.
        let excess = self.samples.len().saturating_sub((expected * 1.2) as usize);
        self.samples.drain(..excess);
        if self.samples.is_empty() {
            return vec![0; count * 2];
        }
        let samples = self.samples.make_contiguous();
        let last = samples.len() - 1;
        let step = samples.len() as f64 / count.max(1) as f64;
        let mut output = Vec::with_capacity(count * 2);
        for n in 0..count {
            let position = n as f64 * step;
            let index = position as usize;
            let part = position.fract() as f32;
            for side in 0..2 {
                let (a, b) = (
                    samples[index.min(last)][side],
                    samples[(index + 1).min(last)][side],
                );
                output.push((a + (b - a) * part) as i16);
            }
        }
        self.samples.clear();
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn reset_of_the_fm_chip_between_two_samples_loses_nothing() {
        let mut audio = Audio::new(53_693_175.0);
        audio.run(SAMPLE_CLOCKS / 2);
        audio.reset_fm();
        for (address, val) in [(0x2B, 0x80), (0x2A, 0xFF)] {
            audio.write_fm(0, address);
            audio.write_fm(1, val);
        }
        audio.run(SAMPLE_CLOCKS * 20);
        // The DAC is constant, so each sample of the mix is higher.
        let last = audio.samples.make_contiguous().last_chunk::<10>().unwrap();
        assert!(last.iter().all(|sample| sample[0] > 1000.0));
    }
}

//! The sound generator of the Hudson HuC6280, the processor of the PC Engine
//!
//! Six channels repeat a waveform of 32 samples of 5 bits. Each can also play
//! samples that the program writes one at a time, the last two can make noise, and
//! the second can modulate the frequency of the first. There are three volumes in
//! series, all in steps of 1.5 or 3 dB: of a channel, of its left and right side,
//! and of everything on the left and right.
//!
//! The clock is half of the processor's fast one: 3.58 MHz.
//!
//! # References
//! - Hudson HuC6280 CMOS Programmable Sound Generator Manual
//! - Comments of the emulators Mednafen and Mesen about what the manual leaves out

use crate::apu::sampler::{Sampler, SAMPLE_HZ};
use serde::{Deserialize, Serialize};

const CHANNELS: usize = 6;
const WAVE_LENGTH: usize = 32;

/// Highest level of one channel in the samples of [`Sampler`]
const CHANNEL_LEVEL: f32 = 0.55;

/// Bits of the control register of a channel
const ON: u8 = 0x80;
const DIRECT: u8 = 0x40;

/// Bit of the noise register that turns it on
const NOISE_ON: u8 = 0x80;

/// The two versions of the chip
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Revision {
    /// In the first consoles. A channel moves between 0 and its volume.
    #[default]
    HuC6280,
    /// In the SuperGrafx and the CoreGrafx. A channel moves around 0, so there are
    /// no clicks when the volume changes.
    HuC6280A,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Channel {
    /// Period in clocks for each sample of the waveform, 12 bits
    period: u16,
    control: u8,
    balance: u8,
    wave: [u8; WAVE_LENGTH],
    position: u8,
    /// What is heard, except for noise
    sample: u8,
    /// Clocks until the next sample
    remaining: u32,

    noise: u8,
    noise_register: u32,
    noise_remaining: u32,

    /// Output on the left and right
    level: [f32; 2],
}

impl Channel {
    fn is_on(&self) -> bool {
        self.control & ON != 0
    }

    /// The waveform runs.
    fn repeats(&self) -> bool {
        self.control & (ON | DIRECT) == ON
    }

    fn makes_noise(&self) -> bool {
        self.noise & NOISE_ON != 0
    }

    fn noise_period(&self) -> u32 {
        match !self.noise & 0x1F {
            0 => 32,
            n => n as u32 * 64,
        }
    }

    fn next_sample(&mut self) {
        self.position = (self.position + 1) % WAVE_LENGTH as u8;
        self.sample = self.wave[self.position as usize];
    }

    fn next_noise(&mut self) {
        let val = self.noise_register;
        let bit = (val ^ val >> 1 ^ val >> 11 ^ val >> 12 ^ val >> 17) & 1;
        self.noise_register = val >> 1 | bit << 17;
    }

    fn write_control(&mut self, val: u8) {
        let old = self.control;
        self.control = val;
        if old & DIRECT != 0 && val & DIRECT == 0 {
            self.position = 0;
            self.sample = self.wave[0];
        }
        if old & ON == 0 && self.repeats() {
            self.next_sample();
        }
    }

    fn write_wave(&mut self, val: u8) {
        let val = val & 0x1F;
        if self.control & DIRECT == 0 {
            self.wave[self.position as usize] = val;
        }
        if self.control & (ON | DIRECT) == 0 {
            self.position = (self.position + 1) % WAVE_LENGTH as u8;
        }
        if self.control & (ON | DIRECT) != 0 {
            self.sample = val;
        }
    }
}

/// Sound generator state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Huc6280Psg {
    revision: Revision,
    clocks_per_sample: f64,
    channels: [Channel; CHANNELS],
    selected: u8,
    balance: u8,
    lfo_frequency: u8,
    lfo_control: u8,
    output: [Sampler; 2],
}

impl Huc6280Psg {
    /// The clock is 3.58 MHz in all machines with the chip.
    pub fn new(revision: Revision, clock_hz: f64) -> Self {
        let mut channels: [Channel; CHANNELS] = Default::default();
        for channel in &mut channels {
            channel.noise_register = 1;
        }
        Self {
            revision,
            clocks_per_sample: clock_hz / SAMPLE_HZ,
            channels,
            selected: 0,
            balance: 0,
            lfo_frequency: 0,
            lfo_control: 0,
            output: Default::default(),
        }
    }

    /// Volume of a side, by the steps of 1.5 dB below the highest. Below 45 dB there
    /// is nothing.
    fn volume(steps: u32) -> f32 {
        if steps >= 0x1F {
            0.0
        } else {
            CHANNEL_LEVEL * 10f32.powf(steps as f32 * -1.5 / 20.0)
        }
    }

    fn modulates(&self) -> bool {
        self.lfo_control & 3 != 0
    }

    fn update_level(&mut self, n: usize) {
        let channel = &mut self.channels[n];
        channel.level = [0.0; 2];
        if !channel.is_on() {
            return;
        }
        let sample = if channel.control & DIRECT == 0 && channel.makes_noise() {
            (channel.noise_register & 1) as f32 * 31.0
        } else {
            channel.sample as f32
        };
        let middle = match self.revision {
            Revision::HuC6280 => 0.0,
            Revision::HuC6280A => 16.0,
        };
        for (side, shift) in [4, 0].into_iter().enumerate() {
            let steps = (0x1F - (channel.control & 0x1F) as u32)
                + 2 * (0xF - (channel.balance >> shift & 0xF) as u32)
                + 2 * (0xF - (self.balance >> shift & 0xF) as u32);
            channel.level[side] = (sample - middle) / 31.0 * Self::volume(steps);
        }
    }

    fn update_levels(&mut self) {
        (0..CHANNELS).for_each(|n| self.update_level(n));
    }

    /// Clocks for each sample of the waveform of a channel
    fn period(&self, n: usize) -> u32 {
        let long = |period: u16| if period == 0 { 0x1000 } else { period as u32 };
        let period = self.channels[n].period;
        match (n, self.lfo_control & 3) {
            (_, 0) => long(period),
            (0, depth) => {
                let modulation = self.channels[1].sample as i16 - 0x10;
                let period = period.wrapping_add_signed(modulation << (2 * (depth - 1)));
                long(period & 0xFFF)
            }
            (1, _) => {
                let factor = match self.lfo_frequency {
                    0 => 0x100,
                    factor => factor as u32,
                };
                long(period) * factor
            }
            _ => long(period),
        }
    }

    /// Whether the waveform of a channel runs
    fn repeats(&self, n: usize) -> bool {
        self.channels[n].repeats() && !(n == 1 && self.modulates() && self.lfo_control & 0x80 != 0)
    }

    fn has_noise(&self, n: usize) -> bool {
        n >= 4 && self.channels[n].makes_noise()
    }

    /// Write one of the registers 0 to 9.
    pub fn write(&mut self, register: u8, val: u8) {
        let n = self.selected as usize;
        match register & 0xF {
            0 => self.selected = val & 7,
            1 => {
                self.balance = val;
                self.update_levels();
            }
            8 => self.lfo_frequency = val,
            9 => {
                self.lfo_control = val;
                if val & 0x80 != 0 {
                    let channel = &mut self.channels[1];
                    channel.position = 0;
                    channel.sample = channel.wave[0];
                    self.channels[1].remaining = self.period(1);
                }
                self.update_levels();
            }
            _ if n >= CHANNELS => {}
            2 => {
                let channel = &mut self.channels[n];
                channel.period = channel.period & 0xF00 | val as u16;
            }
            3 => {
                let channel = &mut self.channels[n];
                channel.period = channel.period & 0xFF | (val as u16 & 0xF) << 8;
            }
            4 => {
                let was_running = self.channels[n].repeats();
                self.channels[n].write_control(val);
                if !was_running {
                    self.channels[n].remaining = self.period(n);
                }
                self.update_level(n);
            }
            5 => {
                self.channels[n].balance = val;
                self.update_level(n);
            }
            6 => {
                self.channels[n].write_wave(val);
                self.update_level(n);
            }
            7 if n >= 4 => {
                let was_on = self.channels[n].makes_noise();
                self.channels[n].noise = val;
                if !was_on {
                    self.channels[n].noise_remaining = self.channels[n].noise_period();
                }
                self.update_level(n);
            }
            _ => {}
        }
    }

    /// Run for a number of clocks.
    pub fn run(&mut self, mut clocks: u32) {
        while clocks > 0 {
            if self.output[0].clocks_left() == 0 {
                for side in &mut self.output {
                    side.finish_sample(self.clocks_per_sample);
                }
            }
            // Until something changes
            let mut part = clocks.min(self.output[0].clocks_left());
            for n in 0..CHANNELS {
                if self.repeats(n) {
                    part = part.min(self.channels[n].remaining);
                }
                if self.has_noise(n) {
                    part = part.min(self.channels[n].noise_remaining);
                }
            }
            for (side, output) in self.output.iter_mut().enumerate() {
                let level = self.channels.iter().map(|channel| channel.level[side]);
                output.add(level.sum(), part);
            }
            clocks -= part;
            self.advance(part);
        }
    }

    fn advance(&mut self, clocks: u32) {
        // The second channel first, since it modulates the first one.
        for n in [1, 0, 2, 3, 4, 5] {
            if self.repeats(n) {
                self.channels[n].remaining -= clocks;
                if self.channels[n].remaining == 0 {
                    self.channels[n].next_sample();
                    self.channels[n].remaining = self.period(n);
                    self.update_level(n);
                }
            }
            if self.has_noise(n) {
                self.channels[n].noise_remaining -= clocks;
                if self.channels[n].noise_remaining == 0 {
                    self.channels[n].next_noise();
                    self.channels[n].noise_remaining = self.channels[n].noise_period();
                    self.update_level(n);
                }
            }
        }
    }

    /// Take `count` samples at 44.1 kHz, left and right in turns.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        let [left, right] = &mut self.output;
        let sides = left.take_buffered(count).into_iter();
        sides
            .zip(right.take_buffered(count))
            .flat_map(|(left, right)| [left, right])
            .collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::sound_check::{assert_tone, tone_hz};

    const CLOCK: f64 = 3_579_545.0;

    /// A square wave on `channel`
    fn with_tone(revision: Revision, channel: u8, period: u16) -> Huc6280Psg {
        let mut psg = Huc6280Psg::new(revision, CLOCK);
        psg.write(1, 0xFF);
        psg.write(0, channel);
        psg.write(4, 0);
        for n in 0..32 {
            psg.write(6, if n < 16 { 31 } else { 0 });
        }
        let [low, high] = period.to_le_bytes();
        for (register, val) in [(2, low), (3, high), (5, 0xFF), (4, 0x9F)] {
            psg.write(register, val);
        }
        psg
    }

    fn samples(psg: &mut Huc6280Psg, count: usize) -> Vec<i16> {
        psg.run((count as f64 * CLOCK / SAMPLE_HZ) as u32 + 100);
        psg.take_samples(count)
    }

    fn loudness(samples: &[i16], side: usize) -> i32 {
        let side = || samples.iter().skip(side).step_by(2).map(|&val| val as i32);
        side().max().unwrap() - side().min().unwrap()
    }

    #[test]
    fn frequency() {
        for channel in 0..6 {
            for (period, hz) in [(254, 440.4), (0x3F8, 110.1)] {
                let mut psg = with_tone(Revision::HuC6280A, channel, period);
                assert_tone(&samples(&mut psg, 8000), 2, 44_100, hz);
            }
        }
    }

    #[test]
    fn volumes_add_up() {
        let level = |writes: &[(u8, u8)]| {
            let mut psg = with_tone(Revision::HuC6280A, 0, 254);
            writes.iter().for_each(|&(at, val)| psg.write(at, val));
            let samples = samples(&mut psg, 4000);
            [loudness(&samples, 0), loudness(&samples, 1)].map(f64::from)
        };
        let [loud, right] = level(&[]);
        assert_eq!(loud, right);
        let close = |val: f64, db: f64| {
            let wanted = loud * 10f64.powf(db / 20.0);
            assert!((val - wanted).abs() < loud * 0.01, "{val} is not {wanted}");
        };
        // 1.5 dB for the channel, 3 dB for its left side and 3 dB for all on the left
        close(level(&[(4, 0x9E)])[0], -1.5);
        let [left, right] = level(&[(5, 0xEF), (1, 0xEF)]);
        close(left, -6.0);
        close(right, 0.0);
        assert_eq!(level(&[(4, 0x80)])[0], 0.0);
        assert_eq!(level(&[(4, 0x1F)])[0], 0.0);
    }

    #[test]
    fn direct_samples_and_revisions() {
        for (revision, wanted) in [(Revision::HuC6280, 31.0), (Revision::HuC6280A, 15.0)] {
            let mut psg = Huc6280Psg::new(revision, CLOCK);
            for (register, val) in [(1, 0xFF), (5, 0xFF), (4, 0xDF), (6, 0x1F)] {
                psg.write(register, val);
            }
            let level = psg.channels[0].level[0] / CHANNEL_LEVEL * 31.0;
            assert!((level - wanted).abs() < 0.001, "{level}");
            assert_eq!(psg.channels[0].wave[0], 0, "the waveform stays");
        }
    }

    #[test]
    fn noise() {
        let mut psg = with_tone(Revision::HuC6280A, 4, 254);
        psg.write(7, 0x80 | 0x1E);
        // One bit in 64 clocks, half of them ones
        let mut ones = 0;
        for _ in 0..10_000 {
            psg.run(64);
            ones += psg.channels[4].noise_register & 1;
        }
        assert!((4_800..5_200).contains(&ones), "{ones}");
        // The first four channels have none.
        let mut psg = with_tone(Revision::HuC6280A, 3, 254);
        psg.write(7, 0x9E);
        assert_tone(&samples(&mut psg, 4000), 2, 44_100, 440.4);
    }

    #[test]
    fn second_channel_modulates_the_first() {
        let mut psg = with_tone(Revision::HuC6280A, 0, 254);
        // A constant waveform of 31: 15 is added to the period, four times.
        psg.write(0, 1);
        psg.write(4, 0);
        for _ in 0..32 {
            psg.write(6, 31);
        }
        psg.write(5, 0xFF);
        psg.write(4, 0x9F);
        psg.write(8, 1);
        psg.write(9, 2);
        let hz = CLOCK / 32.0 / (254.0 + 60.0);
        assert_tone(&samples(&mut psg, 8000), 2, 44_100, hz);
        // It is still heard itself, much slower: here as a constant level.
        assert_ne!(psg.channels[1].level, [0.0; 2]);
    }

    #[test]
    fn a_waveform_is_only_written_while_the_channel_is_off() {
        let mut psg = with_tone(Revision::HuC6280A, 0, 254);
        psg.write(4, 0x9F);
        psg.write(4, 0x40);
        psg.write(4, 0x00);
        assert_eq!(psg.channels[0].position, 0);
        assert_eq!(
            psg.channels[0].wave[..17],
            [[31; 16].as_slice(), &[0]].concat()
        );
        // Channels 6 and 7 do not exist.
        psg.write(0, 7);
        psg.write(4, 0x9F);
        psg.write(0, 0);
        assert_eq!(tone_hz(&samples(&mut psg, 100), 2, 44_100), None);
    }
}

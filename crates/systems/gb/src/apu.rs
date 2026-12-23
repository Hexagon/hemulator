//! Sound: two pulse channels, one for waves and one for noise
//!
//! The channels run when something reads or changes them, up to that dot. Their
//! length, volume and frequency changes follow the divider of the timer.

use crate::Model;
use serde::{Deserialize, Serialize};

/// Dots for a sample of the mix
const SAMPLE_DOTS: u32 = 32;
const SAMPLE_HZ: f64 = (1 << 22) as f64 / SAMPLE_DOTS as f64;
/// Rate of the samples that the frontend asks for
const OUTPUT_HZ: f64 = 44_100.0;
/// Longest time of audio kept while nobody asks for samples
const MAX_BUFFERED: usize = 32_768;
/// Level of the mix in the output
const GAIN: f32 = 28_000.0;

/// Counts a channel out.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Length {
    left: u16,
    is_enabled: bool,
}

/// What NRx4 did to a channel
struct Trigger {
    is_triggered: bool,
    /// The length has run out just now.
    is_expired: bool,
}

impl Length {
    /// True if the channel ends.
    fn clock(&mut self) -> bool {
        if !self.is_enabled || self.left == 0 {
            return false;
        }
        self.left -= 1;
        self.left == 0
    }

    /// Write to NRx4. `is_between` tells that the next step of the sequencer does
    /// not clock the length.
    fn control(&mut self, val: u8, max: u16, is_between: bool) -> Trigger {
        let is_triggered = val & 0x80 != 0;
        let was_enabled = std::mem::replace(&mut self.is_enabled, val & 0x40 != 0);
        let is_expired = !was_enabled && is_between && self.clock();
        if is_triggered && self.left == 0 {
            self.left = max - (self.is_enabled && is_between) as u16;
        }
        Trigger {
            is_triggered,
            is_expired,
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Envelope {
    /// NRx2
    register: u8,
    volume: u8,
    timer: u8,
    /// The volume has not reached its end.
    is_running: bool,
}

impl Envelope {
    fn is_dac_on(&self) -> bool {
        self.register & 0xF8 != 0
    }

    fn period(&self) -> u8 {
        match self.register & 7 {
            0 => 8,
            period => period,
        }
    }

    fn trigger(&mut self) {
        self.volume = self.register >> 4;
        self.timer = self.period();
        self.is_running = true;
    }

    fn step(&mut self) {
        let volume = if self.register & 8 != 0 {
            self.volume + 1
        } else {
            self.volume.wrapping_sub(1)
        };
        if volume < 16 {
            self.volume = volume;
        } else {
            self.is_running = false;
        }
    }

    fn clock(&mut self) {
        self.timer = self.timer.saturating_sub(1);
        if self.timer == 0 {
            self.timer = self.period();
            if self.register & 7 != 0 && self.is_running {
                self.step();
            }
        }
    }

    /// Write to NRx2. In an active channel that changes the volume at once.
    fn write(&mut self, val: u8, is_active: bool) {
        if is_active {
            if self.register & 7 == 0 && self.is_running {
                self.volume += 1;
            } else if self.register & 8 == 0 {
                self.volume += 2;
            }
            if (self.register ^ val) & 8 != 0 {
                self.volume = 16u8.wrapping_sub(self.volume);
            }
            self.volume &= 15;
        }
        self.register = val;
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Sweep {
    /// NR10
    register: u8,
    timer: u8,
    frequency: u16,
    is_enabled: bool,
    /// A lower frequency was calculated since the trigger.
    was_negative: bool,
}

impl Sweep {
    fn period(&self) -> u8 {
        self.register >> 4 & 7
    }

    fn shift(&self) -> u8 {
        self.register & 7
    }

    fn next_frequency(&mut self) -> u16 {
        let change = self.frequency >> self.shift();
        if self.register & 8 != 0 {
            self.was_negative = true;
            self.frequency - change
        } else {
            self.frequency + change
        }
    }

    fn restart_timer(&mut self) {
        self.timer = if self.period() == 0 { 8 } else { self.period() };
    }
}

const MAX_FREQUENCY: u16 = 0x7FF;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Pulse {
    is_active: bool,
    length: Length,
    envelope: Envelope,
    sweep: Sweep,
    duty: u8,
    frequency: u16,
    timer: u32,
    position: u8,
}

/// Levels of the four duties, the first one in bit 0
const DUTIES: [u8; 4] = [0x80, 0x81, 0xE1, 0x7E];

impl Pulse {
    fn period(&self) -> u32 {
        (2048 - self.frequency as u32) * 4
    }

    fn level(&self) -> u8 {
        let is_high = DUTIES[self.duty as usize] >> self.position & 1 != 0;
        if self.is_active && is_high {
            self.envelope.volume
        } else {
            0
        }
    }

    /// Run for a number of dots. Returns the sum of the levels.
    fn run(&mut self, mut dots: u32) -> u32 {
        if !self.is_active {
            return 0;
        }
        let mut sum = 0;
        while self.timer <= dots {
            sum += self.level() as u32 * self.timer;
            dots -= self.timer;
            self.timer = self.period();
            self.position = (self.position + 1) & 7;
        }
        self.timer -= dots;
        sum + self.level() as u32 * dots
    }

    fn write(&mut self, number: u16, val: u8, is_between: bool) {
        match number {
            0 => {
                // Too late for a lower frequency to become a higher one
                if self.sweep.was_negative && val & 8 == 0 {
                    self.is_active = false;
                }
                self.sweep.register = val & 0x7F;
            }
            1 => {
                self.duty = val >> 6;
                self.length.left = 64 - (val & 63) as u16;
            }
            2 => {
                self.envelope.write(val, self.is_active);
                self.is_active &= self.envelope.is_dac_on();
            }
            3 => self.frequency = self.frequency & 0x700 | val as u16,
            _ => {
                self.frequency = self.frequency & 0xFF | (val as u16 & 7) << 8;
                let trigger = self.length.control(val, 64, is_between);
                self.is_active &= !trigger.is_expired;
                if trigger.is_triggered {
                    self.trigger();
                }
            }
        }
    }

    fn trigger(&mut self) {
        // The lowest bits of the timer go on.
        self.timer = self.period() + if self.is_active { 0 } else { 8 };
        self.is_active = self.envelope.is_dac_on();
        self.envelope.trigger();
        self.sweep.frequency = self.frequency;
        self.sweep.was_negative = false;
        self.sweep.restart_timer();
        self.sweep.is_enabled = self.sweep.register & 0x77 != 0;
        if self.sweep.shift() != 0 && self.sweep.next_frequency() > MAX_FREQUENCY {
            self.is_active = false;
        }
    }

    fn clock_sweep(&mut self) {
        self.sweep.timer = self.sweep.timer.saturating_sub(1);
        if self.sweep.timer > 0 {
            return;
        }
        self.sweep.restart_timer();
        if !self.sweep.is_enabled || self.sweep.period() == 0 {
            return;
        }
        let mut next = self.sweep.next_frequency();
        if next <= MAX_FREQUENCY && self.sweep.shift() != 0 {
            self.sweep.frequency = next;
            self.frequency = next;
            next = self.sweep.next_frequency();
        }
        if next > MAX_FREQUENCY {
            self.is_active = false;
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Wave {
    is_active: bool,
    is_dac_on: bool,
    length: Length,
    /// NR32
    volume: u8,
    frequency: u16,
    timer: u32,
    position: u8,
    ram: [u8; 16],
    /// Byte that was read last, and the dots since then
    byte: u8,
    dots_since_read: u32,
}

/// Dots after a trigger until the first period begins
const WAVE_DELAY: u32 = 6;

impl Wave {
    fn period(&self) -> u32 {
        (2048 - self.frequency as u32) * 2
    }

    fn level(&self) -> u8 {
        let shift = if self.position & 1 == 0 { 4 } else { 0 };
        let val = self.byte >> shift & 15;
        match self.volume >> 5 & 3 {
            _ if !self.is_active => 0,
            0 => 0,
            volume => val >> (volume - 1),
        }
    }

    fn run(&mut self, mut dots: u32) -> u32 {
        if !self.is_active {
            return 0;
        }
        let mut sum = 0;
        while self.timer <= dots {
            sum += self.level() as u32 * self.timer;
            dots -= self.timer;
            self.timer = self.period();
            self.position = (self.position + 1) & 31;
            self.byte = self.ram[self.position as usize / 2];
            self.dots_since_read = 0;
        }
        self.timer -= dots;
        self.dots_since_read += dots;
        sum + self.level() as u32 * dots
    }

    fn write(&mut self, number: u16, val: u8, is_between: bool, model: Model) {
        match number {
            0 => {
                self.is_dac_on = val & 0x80 != 0;
                self.is_active &= self.is_dac_on;
            }
            1 => self.length.left = 256 - val as u16,
            2 => self.volume = val & 0x60,
            3 => self.frequency = self.frequency & 0x700 | val as u16,
            _ => {
                self.frequency = self.frequency & 0xFF | (val as u16 & 7) << 8;
                let trigger = self.length.control(val, 256, is_between);
                self.is_active &= !trigger.is_expired;
                if trigger.is_triggered {
                    self.trigger(model);
                }
            }
        }
    }

    fn trigger(&mut self, model: Model) {
        // A trigger at the moment of a read damages the first bytes.
        if self.is_active && model != Model::Cgb && self.timer == 2 {
            let index = (self.position as usize + 1) / 2 & 15;
            if index < 4 {
                self.ram[0] = self.ram[index];
            } else {
                self.ram.copy_within(index & !3..(index & !3) + 4, 0);
            }
        }
        self.is_active = self.is_dac_on;
        self.position = 0;
        self.timer = self.period() + WAVE_DELAY;
        self.dots_since_read = WAVE_DELAY;
    }

    /// Place that the CPU reaches in the RAM. An active channel has its own
    /// address on it, on the first Game Boy only while it reads.
    fn ram_index(&self, address: u16, model: Model) -> Option<usize> {
        if !self.is_active {
            Some(address as usize & 15)
        } else {
            (model == Model::Cgb || self.dots_since_read < 2).then_some(self.position as usize / 2)
        }
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Noise {
    is_active: bool,
    length: Length,
    envelope: Envelope,
    /// NR43
    register: u8,
    timer: u32,
    shifted: u16,
}

impl Noise {
    fn period(&self) -> u32 {
        let divider = match self.register & 7 {
            0 => 8,
            divider => divider as u32 * 16,
        };
        divider << (self.register >> 4)
    }

    fn level(&self) -> u8 {
        if self.is_active && self.shifted & 1 == 0 {
            self.envelope.volume
        } else {
            0
        }
    }

    fn run(&mut self, mut dots: u32) -> u32 {
        // The two slowest rates have no clock.
        if !self.is_active || self.register >= 0xE0 {
            return self.level() as u32 * dots;
        }
        let mut sum = 0;
        while self.timer <= dots {
            sum += self.level() as u32 * self.timer;
            dots -= self.timer;
            self.timer = self.period();
            let bit = (self.shifted ^ self.shifted >> 1) & 1;
            self.shifted = self.shifted >> 1 | bit << 14;
            if self.register & 8 != 0 {
                self.shifted = self.shifted & !0x40 | bit << 6;
            }
        }
        self.timer -= dots;
        sum + self.level() as u32 * dots
    }

    fn write(&mut self, number: u16, val: u8, is_between: bool) {
        match number {
            1 => self.length.left = 64 - (val & 63) as u16,
            2 => {
                self.envelope.write(val, self.is_active);
                self.is_active &= self.envelope.is_dac_on();
            }
            3 => self.register = val,
            4 => {
                let trigger = self.length.control(val, 64, is_between);
                self.is_active &= !trigger.is_expired;
                if trigger.is_triggered {
                    self.is_active = self.envelope.is_dac_on();
                    self.envelope.trigger();
                    self.shifted = 0x7FFF;
                    self.timer = self.period();
                }
            }
            _ => {}
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Apu {
    model: Model,
    is_on: bool,
    pulses: [Pulse; 2],
    wave: Wave,
    noise: Noise,
    /// NR50 and NR51
    volume: u8,
    panning: u8,
    /// Next step of the sequencer, 0 to 7
    step: u8,
    /// The first edge of the divider does not count.
    is_edge_skipped: bool,
    /// Dots that the channels are behind
    behind: u32,
    /// Dots into the current sample, and the sums of the levels
    position: u32,
    sums: [u32; 4],

    #[serde(skip, default = "all_channels")]
    mask: [bool; 4],
    /// Charge of the capacitors at the output
    #[serde(skip)]
    charge: [f32; 2],
    #[serde(skip)]
    samples: Vec<[f32; 2]>,
}

fn all_channels() -> [bool; 4] {
    [true; 4]
}

/// Bits that read as ones, from NR10 to NR51
const UNREADABLE: [u8; 22] = [
    0x80, 0x3F, 0x00, 0xFF, 0xBF, // First pulse
    0xFF, 0x3F, 0x00, 0xFF, 0xBF, // Second pulse
    0x7F, 0xFF, 0x9F, 0xFF, 0xBF, // Wave
    0xFF, 0xFF, 0x00, 0x00, 0xBF, // Noise
    0x00, 0x00,
];

impl Apu {
    pub fn new(model: Model) -> Self {
        Self {
            model,
            is_on: false,
            pulses: Default::default(),
            wave: Wave::default(),
            noise: Noise::default(),
            volume: 0,
            panning: 0,
            step: 0,
            is_edge_skipped: false,
            behind: 0,
            position: 0,
            sums: [0; 4],
            mask: all_channels(),
            charge: [0.0; 2],
            samples: Vec::new(),
        }
    }

    /// Choose the channels that can be heard.
    pub fn set_mask(&mut self, mask: [bool; 4]) {
        self.mask = mask;
    }

    // --- Time ---

    #[inline]
    pub fn tick(&mut self, dots: u32) {
        self.behind += dots;
    }

    fn catch_up(&mut self) {
        let mut dots = std::mem::take(&mut self.behind);
        while dots > 0 {
            let part = dots.min(SAMPLE_DOTS - self.position);
            dots -= part;
            let [first, second] = &mut self.pulses;
            self.sums[0] += first.run(part);
            self.sums[1] += second.run(part);
            self.sums[2] += self.wave.run(part);
            self.sums[3] += self.noise.run(part);
            self.position += part;
            if self.position == SAMPLE_DOTS {
                self.position = 0;
                self.mix();
            }
        }
    }

    /// Mix a sample. The converters turn a level of 0 into the highest voltage.
    fn mix(&mut self) {
        const FULL: f32 = (15 * SAMPLE_DOTS) as f32;
        let sums = std::mem::take(&mut self.sums);
        let converters = [
            self.pulses[0].envelope.is_dac_on(),
            self.pulses[1].envelope.is_dac_on(),
            self.wave.is_dac_on,
            self.noise.envelope.is_dac_on(),
        ];
        // What the capacitors keep in the time of a sample
        let decay = if self.model == Model::Cgb {
            0.9667
        } else {
            0.998_66
        };
        let mut output = [0.0; 2];
        if converters.contains(&true) {
            for (side, output) in output.iter_mut().enumerate() {
                // The left side is in the upper halves of the registers.
                let shift = 4 * (1 - side);
                let mut sum = 0.0;
                for n in 0..4 {
                    if self.panning >> shift >> n & 1 != 0 && converters[n] && self.mask[n] {
                        sum += 1.0 - 2.0 * sums[n] as f32 / FULL;
                    }
                }
                let volume = (self.volume >> shift & 7) + 1;
                let input = sum * volume as f32 / 32.0;
                *output = input - self.charge[side];
                self.charge[side] = input - *output * decay;
            }
        }
        if self.samples.len() >= MAX_BUFFERED {
            self.samples.drain(..MAX_BUFFERED / 2);
        }
        self.samples.push(output);
    }

    /// The divider has reached the next step of the sequencer.
    pub fn clock_sequencer(&mut self) {
        if !self.is_on || std::mem::take(&mut self.is_edge_skipped) {
            return;
        }
        self.catch_up();
        let step = self.step;
        self.step = (step + 1) & 7;
        if step & 1 == 0 {
            for pulse in &mut self.pulses {
                pulse.is_active &= !pulse.length.clock();
            }
            self.wave.is_active &= !self.wave.length.clock();
            self.noise.is_active &= !self.noise.length.clock();
        }
        if step & 3 == 2 {
            self.pulses[0].clock_sweep();
        }
        if step == 7 {
            self.pulses[0].envelope.clock();
            self.pulses[1].envelope.clock();
            self.noise.envelope.clock();
        }
    }

    // --- Registers ---

    pub fn read(&mut self, address: u16) -> u8 {
        self.catch_up();
        self.peek(address)
    }

    /// Read a register as it was at the last access.
    pub fn peek(&self, address: u16) -> u8 {
        let number = address & 0x3F;
        match number {
            0x26 => {
                let active = [
                    self.pulses[0].is_active,
                    self.pulses[1].is_active,
                    self.wave.is_active,
                    self.noise.is_active,
                ];
                let bits = (0..4).fold(0, |bits, n| bits | (active[n] as u8) << n);
                0x70 | (self.is_on as u8) << 7 | bits
            }
            0x30..=0x3F => {
                let index = self.wave.ram_index(address, self.model);
                index.map_or(0xFF, |index| self.wave.ram[index])
            }
            0x10..=0x25 => self.register(number) | UNREADABLE[number as usize - 0x10],
            _ => 0xFF,
        }
    }

    fn register(&self, number: u16) -> u8 {
        let length = |length: &Length| (length.is_enabled as u8) << 6;
        let pulse = &self.pulses[(number >= 0x15) as usize];
        match number {
            0x10 => pulse.sweep.register,
            0x11 | 0x16 => pulse.duty << 6,
            0x12 | 0x17 => pulse.envelope.register,
            0x14 | 0x19 => length(&pulse.length),
            0x1A => (self.wave.is_dac_on as u8) << 7,
            0x1C => self.wave.volume,
            0x1E => length(&self.wave.length),
            0x21 => self.noise.envelope.register,
            0x22 => self.noise.register,
            0x23 => length(&self.noise.length),
            0x24 => self.volume,
            0x25 => self.panning,
            _ => 0,
        }
    }

    /// Write to a register. `is_divider_high` is the level of the bit of the
    /// divider that drives the sequencer.
    pub fn write(&mut self, address: u16, val: u8, is_divider_high: bool) {
        self.catch_up();
        let number = address & 0x3F;
        match number {
            0x26 => {
                self.set_power(val & 0x80 != 0, is_divider_high);
                return;
            }
            0x30..=0x3F => {
                if let Some(index) = self.wave.ram_index(address, self.model) {
                    self.wave.ram[index] = val;
                }
                return;
            }
            _ => {}
        }
        if !self.is_on {
            // The first Game Boy can still change the lengths.
            if self.model != Model::Cgb {
                let short = 64 - (val & 63) as u16;
                match number {
                    0x11 => self.pulses[0].length.left = short,
                    0x16 => self.pulses[1].length.left = short,
                    0x1B => self.wave.length.left = 256 - val as u16,
                    0x20 => self.noise.length.left = short,
                    _ => {}
                }
            }
            return;
        }
        let is_between = self.step & 1 != 0;
        match number {
            0x10..=0x14 => self.pulses[0].write(number - 0x10, val, is_between),
            0x16..=0x19 => self.pulses[1].write(number - 0x15, val, is_between),
            0x1A..=0x1E => self.wave.write(number - 0x1A, val, is_between, self.model),
            0x20..=0x23 => self.noise.write(number - 0x1F, val, is_between),
            0x24 => self.volume = val,
            0x25 => self.panning = val,
            _ => {}
        }
    }

    fn set_power(&mut self, is_on: bool, is_divider_high: bool) {
        if is_on == self.is_on {
            return;
        }
        self.is_on = is_on;
        if is_on {
            self.step = 0;
            self.is_edge_skipped = is_divider_high;
            return;
        }
        let lengths = [
            self.pulses[0].length.left,
            self.pulses[1].length.left,
            self.wave.length.left,
            self.noise.length.left,
        ];
        self.pulses = Default::default();
        self.noise = Noise::default();
        self.wave = Wave {
            ram: self.wave.ram,
            ..Wave::default()
        };
        self.volume = 0;
        self.panning = 0;
        if self.model != Model::Cgb {
            self.pulses[0].length.left = lengths[0];
            self.pulses[1].length.left = lengths[1];
            self.wave.length.left = lengths[2];
            self.noise.length.left = lengths[3];
        }
    }

    /// Levels of two channels, for PCM12 and PCM34 of the Game Boy Color
    pub fn read_levels(&mut self, address: u16) -> u8 {
        self.catch_up();
        if address & 1 == 0 {
            self.pulses[0].level() | self.pulses[1].level() << 4
        } else {
            self.wave.level() | self.noise.level() << 4
        }
    }

    // --- Output ---

    /// Take `count` samples for each side, one after the other. The rate is
    /// changed a little so that they fill the time that was emulated.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.catch_up();
        let expected = count as f64 * SAMPLE_HZ / OUTPUT_HZ;
        // Much more than that is left from a time without output.
        let excess = self.samples.len().saturating_sub((expected * 1.2) as usize);
        self.samples.drain(..excess);
        if self.samples.is_empty() {
            return vec![0; count * 2];
        }
        let step = self.samples.len() as f32 / count.max(1) as f32;
        let mut output = Vec::with_capacity(count * 2);
        for n in 0..count {
            // The average over the time of the output sample
            let (start, end) = (n as f32 * step, (n + 1) as f32 * step);
            let mut sum = [0.0; 2];
            let mut position = start;
            while position < end {
                let index = position as usize;
                let part = end.min((index + 1) as f32) - position;
                let sample = self.samples[index.min(self.samples.len() - 1)];
                sum[0] += sample[0] * part;
                sum[1] += sample[1] * part;
                position = (index + 1) as f32;
            }
            output.extend(sum.map(|sum| (sum / (end - start) * GAIN) as i16));
        }
        self.samples.clear();
        output
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn playing() -> Apu {
        let mut apu = Apu::new(Model::Dmg);
        for (address, val) in [
            (0xFF26, 0x80),
            (0xFF24, 0x77),
            (0xFF25, 0x11),
            (0xFF11, 0x80),
            (0xFF12, 0xF0),
            (0xFF13, 0x00),
            (0xFF14, 0x87),
        ] {
            apu.write(address, val, false);
        }
        apu
    }

    #[test]
    fn pulse_has_its_frequency() {
        // 131072 / 256 Hz
        let mut apu = playing();
        apu.tick(1 << 22);
        apu.catch_up();
        apu.samples.drain(..apu.samples.len() - 1000);
        apu.tick(1 << 19);
        let samples = apu.take_samples(5512);
        let left: Vec<i16> = samples.iter().step_by(2).copied().collect();
        let rises = left.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count();
        assert!((62..=66).contains(&rises), "{rises}");
        assert!(left.iter().any(|&val| val > 3000));
        assert_eq!(
            left,
            samples
                .iter()
                .skip(1)
                .step_by(2)
                .copied()
                .collect::<Vec<_>>()
        );
    }

    #[test]
    fn length_ends_the_channel() {
        let mut apu = playing();
        apu.write(0xFF11, 0xBF, false);
        apu.write(0xFF14, 0x47, false);
        assert_eq!(apu.read(0xFF26), 0xF1);
        apu.clock_sequencer();
        assert_eq!(apu.read(0xFF26), 0xF0);
    }

    #[test]
    fn registers_are_cleared_without_power() {
        let mut apu = playing();
        apu.write(0xFF26, 0, false);
        apu.write(0xFF12, 0xF0, false);
        assert_eq!((apu.read(0xFF12), apu.read(0xFF26)), (0, 0x70));
    }
}

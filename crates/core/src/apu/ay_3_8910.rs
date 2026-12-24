//! General Instrument AY-3-8910 and Yamaha YM2149 programmable sound generators
//!
//! Found in the MSX, ZX Spectrum 128, Amstrad CPC, Atari ST and many arcade
//! machines. It has:
//! - 3 square wave channels with 12-bit periods
//! - 1 noise generator: a 17-bit shift register
//! - a mixer that lets tone and noise through per channel
//! - 4-bit volumes in steps of 3 dB, or the volume of the common envelope
//! - two 8-bit I/O ports that have nothing to do with sound
//!
//! # Clocking
//! With `clock_divider` 8 the counters follow the data sheet: a tone has the
//! frequency `clock / (16 × period)`. A machine that feeds the chip a divided
//! CPU clock can pass a larger divider and count in CPU cycles instead.
//!
//! # References
//! - General Instrument, *AY-3-8910/8912 Programmable Sound Generator Data Manual*
//! - Yamaha, *YM2149 Software-Controlled Sound Generator*

use serde::{Deserialize, Serialize};

/// Which version of the chip to emulate
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum AyVariant {
    /// AY-3-8910: the envelope has 16 levels, unused register bits read as 0
    #[default]
    Ay38910,
    /// YM2149, also inside Yamaha's MSX chip sets: the envelope has 32 levels,
    /// registers read back as they were written
    Ym2149,
}

/// I/O port of the chip
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AyPort {
    A = 0,
    B = 1,
}

const PERIOD_NOISE: usize = 6;
const MIXER: usize = 7;
const VOLUME: usize = 8;
const ENVELOPE_LOW: usize = 11;
const ENVELOPE_HIGH: usize = 12;
const ENVELOPE_SHAPE: usize = 13;
const PORT_A: usize = 14;

/// Bits that exist in each register
const REGISTER_MASKS: [u8; 16] = [
    0xFF, 0x0F, 0xFF, 0x0F, 0xFF, 0x0F, 0x1F, 0xFF, 0x1F, 0x1F, 0x1F, 0xFF, 0xFF, 0x0F, 0xFF, 0xFF,
];

/// Output level by volume in steps of 1.5 dB. A volume register selects every
/// second one of them.
const LEVELS: [f32; 32] = [
    0.0,
    0.005_524,
    0.006_570,
    0.007_813,
    0.009_291,
    0.011_049,
    0.013_139,
    0.015_625,
    0.018_581,
    0.022_097,
    0.026_278,
    0.031_25,
    0.037_163,
    0.044_194,
    0.052_556,
    0.0625,
    0.074_325,
    0.088_388,
    0.105_112,
    0.125,
    0.148_651,
    0.176_777,
    0.210_224,
    0.25,
    0.297_302,
    0.353_553,
    0.420_448,
    0.5,
    0.594_604,
    std::f32::consts::FRAC_1_SQRT_2,
    0.840_896,
    1.0,
];

/// AY-3-8910 state
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Ay38910 {
    variant: AyVariant,
    /// Input clocks per step of the counters
    clock_divider: u32,
    prescaler: u32,
    registers: [u8; 16],

    tone_counters: [u16; 3],
    tone_outputs: [bool; 3],
    /// The noise counter moves at half the speed of the tone counters
    noise_half: bool,
    noise_counter: u8,
    noise_lfsr: u32,

    envelope_counter: u32,
    /// Position in the shape, 0-31 in the first slope. Later slopes only have
    /// the lower 5 bits and bit 5 for every second one.
    envelope_step: u8,
    /// The envelope has reached its last level
    envelope_done: bool,
}

impl Ay38910 {
    /// Create a chip that moves its counters every `clock_divider` input clocks
    /// (8 for the clock on the pin of the chip)
    pub fn new(variant: AyVariant, clock_divider: u32) -> Self {
        Self {
            variant,
            clock_divider: clock_divider.max(1),
            prescaler: 0,
            registers: [0; 16],
            tone_counters: [0; 3],
            tone_outputs: [false; 3],
            noise_half: false,
            noise_counter: 0,
            noise_lfsr: 1,
            envelope_counter: 0,
            envelope_step: 0,
            envelope_done: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.variant, self.clock_divider);
    }

    pub fn variant(&self) -> AyVariant {
        self.variant
    }

    /// Write one of the 16 registers
    pub fn write(&mut self, register: u8, value: u8) {
        let register = register as usize & 0x0F;
        self.registers[register] = value;
        if register == ENVELOPE_SHAPE {
            self.envelope_counter = 0;
            self.envelope_step = 0;
            self.envelope_done = false;
        }
    }

    /// Read one of the 16 registers. `pins` are the levels that the outside puts
    /// on the pins of the ports; unconnected pins are high.
    pub fn read(&self, register: u8, pins: [u8; 2]) -> u8 {
        let register = register as usize & 0x0F;
        let value = self.registers[register];
        if register >= PORT_A {
            let port = register - PORT_A;
            return match (self.is_output(port), self.variant) {
                (false, _) => pins[port],
                (true, AyVariant::Ay38910) => pins[port] & value,
                (true, AyVariant::Ym2149) => value,
            };
        }
        match self.variant {
            AyVariant::Ay38910 => value & REGISTER_MASKS[register],
            AyVariant::Ym2149 => value,
        }
    }

    fn is_output(&self, port: usize) -> bool {
        self.registers[MIXER] & 0x40 << port != 0
    }

    /// Levels that the chip puts on the pins of a port; as an input they float high
    pub fn port_output(&self, port: AyPort) -> u8 {
        if self.is_output(port as usize) {
            self.registers[PORT_A + port as usize]
        } else {
            0xFF
        }
    }

    /// Last value written to a port, whatever its direction
    pub fn port_latch(&self, port: AyPort) -> u8 {
        self.registers[PORT_A + port as usize]
    }

    fn step_counters(&mut self) {
        for channel in 0..3 {
            let period = u16::from_le_bytes([
                self.registers[channel * 2],
                self.registers[channel * 2 + 1] & 0x0F,
            ]);
            self.tone_counters[channel] += 1;
            if self.tone_counters[channel] >= period {
                self.tone_counters[channel] = 0;
                self.tone_outputs[channel] = !self.tone_outputs[channel];
            }
        }

        self.noise_half = !self.noise_half;
        if self.noise_half {
            self.noise_counter += 1;
            if self.noise_counter >= self.registers[PERIOD_NOISE] & 0x1F {
                self.noise_counter = 0;
                let feedback = (self.noise_lfsr ^ self.noise_lfsr >> 3) & 1;
                self.noise_lfsr = self.noise_lfsr >> 1 | feedback << 16;
            }
        }

        self.envelope_counter += 1;
        let period =
            u16::from_le_bytes([self.registers[ENVELOPE_LOW], self.registers[ENVELOPE_HIGH]]);
        if self.envelope_counter >= period as u32 {
            self.envelope_counter = 0;
            self.step_envelope();
        }
    }

    fn step_envelope(&mut self) {
        if self.envelope_done {
            return;
        }
        self.envelope_step += 1;
        if self.envelope_step & 0x1F == 0 {
            let shape = self.registers[ENVELOPE_SHAPE];
            let (continues, hold) = (shape & 0x08 != 0, shape & 0x01 != 0);
            self.envelope_done = !continues || hold;
            self.envelope_step &= 0x3F;
        }
    }

    /// Current level of the envelope, 0-31
    fn envelope_level(&self) -> u8 {
        let shape = self.registers[ENVELOPE_SHAPE];
        let attack = shape & 0x04 != 0;
        let alternate = shape & 0x02 != 0;
        let rising = if self.envelope_done {
            // Without "continue" the end is silence
            if shape & 0x08 == 0 {
                return 0;
            }
            // Holds the last level, or the other end with "alternate"
            return if attack != alternate { 31 } else { 0 };
        } else {
            attack != (alternate && self.envelope_step & 0x20 != 0)
        };
        let position = self.envelope_step & 0x1F;
        let level = if rising { position } else { 31 - position };
        match self.variant {
            AyVariant::Ym2149 => level,
            // Every second level: 0, 3, 5, ... 31
            AyVariant::Ay38910 if level < 2 => 0,
            AyVariant::Ay38910 => level | 1,
        }
    }

    /// Current output level of each channel, 0.0 to 1.0
    pub fn channel_levels(&self) -> [f32; 3] {
        let mixer = self.registers[MIXER];
        let noise = self.noise_lfsr & 1 != 0;
        [0, 1, 2].map(|channel| {
            let tone = self.tone_outputs[channel] || mixer & 0x01 << channel != 0;
            let noise = noise || mixer & 0x08 << channel != 0;
            if !(tone && noise) {
                return 0.0;
            }
            let volume = self.registers[VOLUME + channel];
            LEVELS[if volume & 0x10 != 0 {
                self.envelope_level() as usize
            } else if volume & 0x0F == 0 {
                0
            } else {
                (volume & 0x0F) as usize * 2 + 1
            }]
        })
    }

    /// Run for a number of input clocks. Returns the sum of the output (the
    /// channels added together) over those clocks.
    pub fn run(&mut self, mut clocks: u32) -> f32 {
        let mut sum = 0.0;
        while clocks > 0 {
            let step = clocks.min(self.clock_divider - self.prescaler);
            sum += self.channel_levels().iter().sum::<f32>() * step as f32;
            self.prescaler += step;
            if self.prescaler == self.clock_divider {
                self.prescaler = 0;
                self.step_counters();
            }
            clocks -= step;
        }
        sum
    }

    /// Replace the state with a saved one. The variant and the clock stay.
    pub fn restore(&mut self, state: Self) {
        *self = Self {
            variant: self.variant,
            clock_divider: self.clock_divider,
            // Keep a damaged state within the hardware's ranges
            prescaler: state.prescaler % self.clock_divider,
            tone_counters: state.tone_counters.map(|c| c & 0x0FFF),
            noise_counter: state.noise_counter & 0x1F,
            noise_lfsr: (state.noise_lfsr & 0x1_FFFF).max(1),
            envelope_counter: state.envelope_counter & 0xFFFF,
            envelope_step: state.envelope_step & 0x3F,
            ..state
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn chip(variant: AyVariant, registers: &[(u8, u8)]) -> Ay38910 {
        let mut chip = Ay38910::new(variant, 8);
        for &(register, value) in registers {
            chip.write(register, value);
        }
        chip
    }

    /// Envelope levels over a number of steps
    fn envelope(variant: AyVariant, shape: u8, steps: usize) -> Vec<u8> {
        let mut chip = chip(variant, &[(11, 1), (13, shape)]);
        (0..steps)
            .map(|_| {
                let level = chip.envelope_level();
                chip.run(8);
                level
            })
            .collect()
    }

    #[test]
    fn tone_frequency() {
        // Clock / (16 × 100)
        let mut chip = chip(AyVariant::Ay38910, &[(0, 100), (7, 0x3E), (8, 15)]);
        let mut rises = 0;
        let mut high = false;
        for _ in 0..16_000 {
            let now = chip.run(1) > 0.0;
            rises += (now && !high) as u32;
            high = now;
        }
        assert_eq!(rises, 10);
    }

    #[test]
    fn a_silenced_generator_is_a_constant_level() {
        // Neither tone nor noise: programs play samples through the volume
        let mut chip = chip(AyVariant::Ay38910, &[(7, 0x3F), (8, 15)]);
        assert_eq!(chip.run(1000), 1000.0);
        chip.write(8, 13);
        assert_eq!(chip.run(1000), 500.0);
        chip.write(8, 0);
        assert_eq!(chip.run(1000), 0.0);
    }

    #[test]
    fn noise_has_the_length_of_a_17_bit_register() {
        let mut chip = chip(AyVariant::Ay38910, &[(6, 1)]);
        let start = chip.noise_lfsr;
        let mut steps = 0;
        loop {
            chip.run(16);
            steps += 1;
            if chip.noise_lfsr == start {
                break;
            }
        }
        assert_eq!(steps, 0x1_FFFF);
    }

    #[test]
    fn envelope_shapes() {
        let up: Vec<u8> = (0..32).collect();
        let down: Vec<u8> = (0..32).rev().collect();
        let low = vec![0; 32];
        let high = vec![31; 32];
        let shapes: [(u8, [&Vec<u8>; 3]); 16] = [
            (0, [&down, &low, &low]),
            (1, [&down, &low, &low]),
            (2, [&down, &low, &low]),
            (3, [&down, &low, &low]),
            (4, [&up, &low, &low]),
            (5, [&up, &low, &low]),
            (6, [&up, &low, &low]),
            (7, [&up, &low, &low]),
            (8, [&down, &down, &down]),
            (9, [&down, &low, &low]),
            (10, [&down, &up, &down]),
            (11, [&down, &high, &high]),
            (12, [&up, &up, &up]),
            (13, [&up, &high, &high]),
            (14, [&up, &down, &up]),
            (15, [&up, &low, &low]),
        ];
        for (shape, slopes) in shapes {
            let expected: Vec<u8> = slopes.into_iter().flatten().copied().collect();
            assert_eq!(
                envelope(AyVariant::Ym2149, shape, 96),
                expected,
                "shape {shape}"
            );
        }
    }

    #[test]
    fn envelope_of_the_original_has_16_levels() {
        let mut levels = envelope(AyVariant::Ay38910, 12, 32);
        levels.dedup();
        assert_eq!(levels.len(), 16);
        assert_eq!((levels[0], levels[15]), (0, 31));
    }

    #[test]
    fn reading_registers() {
        let writes = [(1, 0xFF), (7, 0x80), (14, 0x12), (15, 0x34)];
        let ay = chip(AyVariant::Ay38910, &writes);
        let ym = chip(AyVariant::Ym2149, &writes);
        let pins = [0x5A, 0xF0];
        assert_eq!(ay.read(1, pins), 0x0F);
        assert_eq!(ym.read(1, pins), 0xFF);
        // Port A is an input, port B an output
        assert_eq!(ay.read(14, pins), 0x5A);
        assert_eq!(ay.read(15, pins), 0x30);
        assert_eq!(ym.read(15, pins), 0x34);
        assert_eq!(ay.port_output(AyPort::A), 0xFF);
        assert_eq!(ay.port_output(AyPort::B), 0x34);
    }

    #[test]
    fn running_in_parts_gives_the_same_output() {
        let registers = [(0, 3), (2, 7), (6, 2), (7, 0x28), (8, 16), (9, 9), (11, 5)];
        let mut whole = chip(AyVariant::Ay38910, &registers);
        let mut parts = whole.clone();
        let sum: f32 = (0..700).map(|_| parts.run(3)).sum();
        assert!((whole.run(2100) - sum).abs() < 0.1);
        assert_eq!(whole, parts);
    }
}

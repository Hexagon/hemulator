//! Yamaha YM2612 (OPN2), the FM synthesizer of the Mega Drive
//!
//! Six channels with four operators each. The chip calculates one sample in 144
//! clocks, and so does this. The numbers are those of the chip: its sine and
//! exponent tables, bit widths, truncations and the order in which it takes the
//! operators, which decides whether a modulator is one sample late.
//!
//! The output converter of the YM2612 is a coarse one: 9 bits, channel after
//! channel, with a step around zero. The later YM3438 does without that step; it
//! is a [`Variant`] here.

use super::yamaha_fm::{LOG_SINE, POWER};
use serde::{Deserialize, Serialize};

/// Clocks for one sample
pub const CLOCKS_PER_SAMPLE: u32 = 144;

/// Clocks in which the chip cannot take another write
const BUSY_CLOCKS: u32 = 32 * 6;

/// Steps in a sample, one for each operator
const STEPS: u32 = 24;

// Bits of the test register $21. Bits 0, 6 and 7 let a program read what the
// chip calculates in each step, which is not emulated.
/// The LFO counts every step instead of every sample.
const TEST_LFO: u8 = 0x02;
/// The timers count every step, also if they are off.
const TEST_TIMERS: u8 = 0x04;
/// The phases stay at their beginning.
const TEST_PHASE: u8 = 0x08;
/// The top bit of the output of the operators is turned over.
const TEST_OUTPUT: u8 = 0x10;
/// The envelopes count nothing, and all operators are at full level.
const TEST_ENVELOPE: u8 = 0x20;

/// Version of the chip
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Variant {
    /// The original, with the coarse converter
    Ym2612,
    /// The CMOS version, also in the custom chips of later consoles
    Ym3438,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Operator {
    // Registers
    detune: u8,
    multiple: u8,
    total_level: u8,
    rate_scaling: u8,
    attack: u8,
    has_tremolo: bool,
    decay: u8,
    sustain: u8,
    sustain_level: u8,
    release: u8,
    /// SSG-EG: enable, attack, alternate and hold from bit 3 down
    ssg: u8,

    phase: u32,
    state: Phase,
    /// Attenuation, 10 bits
    level: u16,
    /// Key from register $28
    key: bool,
    /// The operator is on, from the register or timer A
    is_on: bool,
    /// SSG-EG has turned the envelope over
    is_flipped: bool,
    /// The level is heard upside down
    is_inverted: bool,
    /// Attenuation from the total level
    volume: u16,
    /// The last two samples, the newest first
    output: [i16; 2],
}

impl Default for Operator {
    fn default() -> Self {
        Self {
            detune: 0,
            multiple: 0,
            total_level: 0,
            rate_scaling: 0,
            attack: 0,
            has_tremolo: false,
            decay: 0,
            sustain: 0,
            sustain_level: 0,
            release: 0,
            ssg: 0,
            phase: 0,
            state: Phase::Release,
            level: 0x3FF,
            key: false,
            is_on: false,
            is_flipped: false,
            is_inverted: false,
            volume: 0,
            output: [0; 2],
        }
    }
}

/// Pitch: number within the octave (11 bits) and octave
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Pitch {
    number: u16,
    block: u8,
}

impl Pitch {
    /// Octave and quarter of it, for detune and rate scaling
    fn key_code(self) -> u8 {
        let n = self.number;
        let bit = |bit: u16| n >> bit & 1;
        let low = if bit(10) != 0 {
            bit(9) | bit(8) | bit(7)
        } else {
            bit(9) & bit(8) & bit(7)
        };
        self.block << 2 | (bit(10) << 1 | low) as u8
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Channel {
    pitch: Pitch,
    algorithm: u8,
    feedback: u8,
    left: bool,
    right: bool,
    tremolo: u8,
    vibrato: u8,
    /// In the order 1, 2, 3, 4
    operators: [Operator; 4],
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Timer {
    period: u16,
    count: u16,
    is_running: bool,
    is_flag_enabled: bool,
    flag: bool,
    has_started: bool,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ym2612 {
    variant: Variant,
    channels: [Channel; 6],
    /// Register number for each half of the chip, last written
    address: u8,
    is_upper_half: bool,
    /// Upper bits of the pitch, for the write that follows
    pitch_latch: u8,
    special_latch: u8,
    /// Pitches of operators 3, 1 and 2 of the third channel
    special_pitch: [Pitch; 3],
    /// Mode of the third channel: 0 is normal, 2 is CSM.
    special_mode: u8,

    is_lfo_on: bool,
    lfo_rate: u8,
    lfo_divider: u8,
    lfo_count: u8,

    /// Envelopes advance every third sample.
    envelope_divider: u8,
    envelope_count: u16,
    /// The count, in a sample in which envelopes advance
    envelope_tick: Option<u16>,
    /// Timer A turns on the third channel.
    csm_key: bool,

    timer_a: Timer,
    timer_b: Timer,
    timer_b_divider: u8,

    is_dac_on: bool,
    dac: u8,
    /// Test bits: the lowest bit of the DAC, and the DAC takes the place of all
    /// channels all the time, which some programs use for louder samples.
    dac_low_bit: bool,
    is_dac_everywhere: bool,
    /// Register $21, which tests the chip: see the constants `TEST_`
    #[serde(default)]
    test: u8,

    /// Clocks into the current sample
    clocks: u32,
    busy: u32,
}

/// Detune by key code, in the smallest steps of the phase
static DETUNE: [[u8; 32]; 4] = [
    [0; 32],
    [
        0, 0, 0, 0, 1, 1, 1, 1, 1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 8,
        8, 8,
    ],
    [
        1, 1, 1, 1, 2, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 8, 9, 10, 11, 12, 13, 14,
        16, 16, 16, 16,
    ],
    [
        2, 2, 2, 2, 2, 3, 3, 3, 4, 4, 4, 5, 5, 6, 6, 7, 8, 8, 9, 10, 11, 12, 13, 14, 16, 17, 19,
        20, 22, 22, 22, 22,
    ],
];

/// Samples for each of the 128 steps of the LFO
const LFO_PERIODS: [u8; 8] = [108, 77, 71, 67, 62, 44, 8, 5];

/// Vibrato in a quarter of its period, by setting. The change is the sum of two
/// shifted copies of the pitch; a bit here is a copy, not shifted for bit 2,
/// and by one and two places for bits 1 and 0.
const VIBRATO: [[u8; 8]; 6] = [
    [0, 0, 0, 0, 0, 0, 0, 0],
    [0, 0, 0, 0, 1, 1, 1, 1],
    [0, 0, 0, 1, 1, 1, 2, 2],
    [0, 0, 1, 1, 2, 2, 3, 3],
    [0, 0, 1, 2, 2, 2, 3, 4],
    [0, 0, 2, 3, 4, 4, 5, 6],
];

/// Steps of slow envelopes in 8 ticks, by the lower bits of the rate
const SLOW_STEPS: [u8; 4] = [0b1010_1010, 0b1011_1010, 0b1110_1110, 0b1111_1110];
/// Ticks in which fast envelopes take twice the step
const FAST_STEPS: [u8; 4] = [0, 0b0001_0001, 0b0101_0101, 0b0111_0111];

impl Operator {
    /// Level of the envelope with the inversion of SSG-EG
    fn audible_level(&self) -> u16 {
        if self.is_inverted {
            0x200u16.wrapping_sub(self.level) & 0x3FF
        } else {
            self.level
        }
    }

    /// Step of the envelope in this sample. Most ticks have none.
    fn envelope_step(&self, tick: Option<u16>, setting: u8, key_code: u8) -> u16 {
        let (Some(count), 1..) = (tick, setting) else {
            return 0;
        };
        let rate = (setting + (key_code >> (3 - self.rate_scaling))).min(63);
        let row = rate as usize & 3;
        let shift = 11u8.saturating_sub(rate >> 2);
        if count & ((1 << shift) - 1) != 0 {
            return 0;
        }
        let part = count >> shift & 7;
        match rate {
            0..=47 => SLOW_STEPS[row] as u16 >> part & 1,
            48..=59 => 1 << ((rate >> 2) - 12) << (FAST_STEPS[row] >> part & 1),
            _ => 8,
        }
    }

    /// Advance the envelope by a sample. `tick` is the count of the envelope
    /// clock when it ticks, `csm_key` the key that timer A holds.
    fn advance_envelope(&mut self, tick: Option<u16>, csm_key: bool, key_code: u8) {
        let was_on = self.is_on;
        let is_on = self.key || csm_key;
        let has_ssg = self.ssg & 8 != 0;
        let [holds, alternates, begins_inverted] = [1, 2, 4].map(|bit| self.ssg & bit != 0);
        let is_at_end = has_ssg && self.level & 0x200 != 0;

        // SSG-EG begins again, or holds, in the middle of the range.
        let holds_loud = has_ssg && is_on && holds && alternates != begins_inverted;

        let is_key_on = is_on && !was_on;
        let begins = is_key_on || was_on && is_at_end && !holds;
        if is_key_on || is_at_end && !holds && !alternates {
            self.phase = 0;
        }

        let setting = match self.state {
            _ if begins => self.attack << 1,
            Phase::Attack => self.attack << 1,
            Phase::Decay => self.decay << 1,
            Phase::Sustain => self.sustain << 1,
            Phase::Release => self.release << 2 | 2,
        };
        let step = self.envelope_step(tick, setting, key_code);
        let is_instant = setting > 0 && setting + (key_code >> (3 - self.rate_scaling)) >= 62;

        if was_on && !is_on {
            // What was heard is where the release begins.
            self.level = self.audible_level();
        }
        let is_off = if has_ssg {
            self.level & 0x200 != 0
        } else {
            self.level >= 0x3F0
        };
        let old_state = self.state;
        let mut change = 0;
        // Going to the next state takes a sample of its own.
        if old_state == Phase::Attack {
            if self.level == 0 {
                self.state = Phase::Decay;
            } else if is_on && !is_instant {
                change = -(((self.level as i32 + 1) * step as i32 + 15) >> 4);
            }
        } else if begins {
            // The first step comes a sample later.
        } else if old_state == Phase::Decay && self.level >> 5 == self.sustain_target() {
            self.state = Phase::Sustain;
        } else if !is_off {
            change = step as i32 * if has_ssg { 4 } else { 1 };
        }
        if begins {
            self.state = Phase::Attack;
            if is_instant {
                self.level = 0;
                change = 0;
            }
        } else if !is_on {
            self.state = Phase::Release;
        }
        if csm_key {
            self.level |= (self.total_level as u16) << 3;
        }
        if !begins && !holds_loud && old_state != Phase::Attack && is_off {
            self.state = Phase::Release;
            self.level = 0x3FF;
        }
        self.level = (self.level as i32 + change) as u16 & 0x3FF;
        self.is_on = is_on;

        // A flip that is due is heard a sample after the inversion so far.
        self.is_inverted = has_ssg && is_on && self.is_flipped != begins_inverted;
        self.is_flipped = has_ssg
            && is_on
            && match (self.level & 0x200 != 0, holds, alternates) {
                (true, false, true) => !self.is_flipped,
                (true, true, true) => true,
                _ => self.is_flipped,
            };
    }

    fn sustain_target(&self) -> u16 {
        match self.sustain_level {
            15 => 31,
            level => level as u16,
        }
    }

    fn advance_phase(&mut self, pitch: Pitch, vibrato: i32, test: u8) {
        if test & TEST_PHASE != 0 {
            self.phase = 0;
        }
        let number = (pitch.number as i32 * 2 + vibrato) as u32 & 0xFFF;
        let base = number << pitch.block >> 2;
        let detune = DETUNE[self.detune as usize & 3][pitch.key_code() as usize] as u32;
        let base = if self.detune & 4 != 0 {
            base.wrapping_sub(detune)
        } else {
            base + detune
        } & 0x1_FFFF;
        let step = match self.multiple {
            0 => base >> 1,
            n => base * n as u32,
        };
        self.phase = (self.phase + step) & 0xF_FFFF;
    }

    /// Calculate a sample from the phase and the output of modulators.
    fn calculate(&mut self, modulation: i32, tremolo: u16, test: u8) {
        let tremolo = if self.has_tremolo { tremolo } else { 0 };
        let envelope = if test & TEST_ENVELOPE != 0 {
            0
        } else {
            self.audible_level()
        };
        let level = envelope + self.volume + tremolo;
        let phase = (self.phase >> 10) as i32 + modulation;
        let quarter = if phase & 0x100 != 0 { !phase } else { phase } & 0xFF;
        let attenuation = (LOG_SINE[quarter as usize] + (level.min(0x3FF) << 2)).min(0x1FFF);
        let power = (POWER[attenuation as usize & 0xFF] as u32 | 0x400) << 2;
        let val = (power >> (attenuation >> 8)) as i16;
        let val = if phase & 0x200 != 0 { -val } else { val };
        let val = if test & TEST_OUTPUT != 0 {
            // Bit 13 is the sign
            (val ^ 0x2000) << 2 >> 2
        } else {
            val
        };
        self.output = [val, self.output[0]];
    }
}

impl Channel {
    /// Calculate all operators. Returns the output, 9 bits signed.
    ///
    /// The chip takes the operators in the order 3, 2, 4, 1, and a result is only
    /// ready after the next operator has begun. So 3 gets the results of the
    /// sample before, and 2 is too late for 4. `tremolo` is for operator 1 and
    /// for the others.
    fn calculate(&mut self, tremolo: [u16; 2], test: u8) -> i16 {
        let [first, second, third, fourth] = &mut self.operators;
        let [one, older_one] = first.output.map(i32::from);
        let old_two = second.output[0] as i32;
        let input = match self.algorithm {
            0 | 2 => old_two,
            1 => older_one + old_two,
            5 => older_one,
            _ => 0,
        };
        third.calculate(input >> 1, tremolo[1], test);
        let input = match self.algorithm {
            0 | 3 | 4 | 5 | 6 => one,
            _ => 0,
        };
        second.calculate(input >> 1, tremolo[1], test);
        let (two, three) = (second.output[0] as i32, third.output[0] as i32);
        let input = match self.algorithm {
            0 | 1 | 4 => three,
            2 => one + three,
            3 => old_two + three,
            5 => one,
            _ => 0,
        };
        fourth.calculate(input >> 1, tremolo[1], test);
        let feedback = match self.feedback {
            0 => 0,
            n => (one + older_one) >> (10 - n),
        };
        first.calculate(feedback, tremolo[0], test);
        // Every operator is cut to 9 bits before the sum.
        let four = fourth.output[0] as i32;
        let sum = match self.algorithm {
            0..=3 => four >> 5,
            4 => (two >> 5) + (four >> 5),
            5 | 6 => (two >> 5) + (three >> 5) + (four >> 5),
            _ => (one >> 5) + (two >> 5) + (three >> 5) + (four >> 5),
        };
        sum.clamp(-256, 255) as i16
    }
}

impl Timer {
    /// Count once. Returns whether the timer has run out.
    fn advance(&mut self, limit: u16, is_test: bool) -> bool {
        if !self.is_running && !is_test {
            return false;
        }
        // A start takes a sample and works as a run-out, but sets no flag.
        if std::mem::take(&mut self.has_started) {
            return true;
        }
        self.count += 1;
        if self.count < limit {
            return false;
        }
        self.count = self.period;
        self.flag |= self.is_flag_enabled;
        true
    }

    fn set_running(&mut self, is_running: bool) {
        if is_running && !self.is_running {
            self.count = self.period;
            self.has_started = true;
        }
        self.is_running = is_running;
    }
}

impl Ym2612 {
    pub fn new(variant: Variant) -> Self {
        let channel = Channel {
            left: true,
            right: true,
            ..Channel::default()
        };
        Self {
            variant,
            channels: std::array::from_fn(|_| channel.clone()),
            address: 0,
            is_upper_half: false,
            pitch_latch: 0,
            special_latch: 0,
            special_pitch: [Pitch::default(); 3],
            special_mode: 0,
            is_lfo_on: false,
            lfo_rate: 0,
            lfo_divider: 1,
            lfo_count: 0,
            envelope_divider: 0,
            envelope_count: 0,
            envelope_tick: None,
            csm_key: false,
            timer_a: Timer::default(),
            timer_b: Timer::default(),
            timer_b_divider: 0,
            is_dac_on: false,
            dac: 0x80,
            dac_low_bit: false,
            is_dac_everywhere: false,
            test: 0,
            clocks: 0,
            busy: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.variant);
    }

    // --- Registers ---

    /// Write to one of the four ports: address and data for each half.
    pub fn write(&mut self, port: u8, val: u8) {
        if port & 1 == 0 {
            self.address = val;
            self.is_upper_half = port & 2 != 0;
            return;
        }
        self.busy = BUSY_CLOCKS;
        match self.address {
            0x20..=0x2F if !self.is_upper_half => self.write_global(self.address, val),
            0x30..=0xBF => self.write_channel(self.address, val),
            _ => {}
        }
    }

    /// Status: busy in bit 7 and the flags of timer B and A
    pub fn status(&self) -> u8 {
        ((self.busy > 0) as u8) << 7 | (self.timer_b.flag as u8) << 1 | self.timer_a.flag as u8
    }

    /// The IRQ output, which the Mega Drive does not connect: one of the timers
    /// has set its flag.
    pub fn irq(&self) -> bool {
        self.timer_a.flag || self.timer_b.flag
    }

    fn write_global(&mut self, address: u8, val: u8) {
        match address {
            0x21 => self.test = val,
            0x22 => {
                self.is_lfo_on = val & 8 != 0;
                self.lfo_rate = val & 7;
                self.check_lfo();
            }
            0x24 => self.timer_a.period = self.timer_a.period & 3 | (val as u16) << 2,
            0x25 => self.timer_a.period = self.timer_a.period & 0x3FC | val as u16 & 3,
            0x26 => self.timer_b.period = val as u16,
            0x27 => {
                self.timer_a.set_running(val & 1 != 0);
                self.timer_b.set_running(val & 2 != 0);
                self.timer_a.is_flag_enabled = val & 4 != 0;
                self.timer_b.is_flag_enabled = val & 8 != 0;
                self.timer_a.flag &= val & 0x10 == 0;
                self.timer_b.flag &= val & 0x20 == 0;
                self.special_mode = val >> 6;
            }
            0x28 => {
                let channel = val as usize & 3;
                if channel < 3 {
                    let channel = &mut self.channels[channel + if val & 4 != 0 { 3 } else { 0 }];
                    for (n, operator) in channel.operators.iter_mut().enumerate() {
                        operator.key = val >> (4 + n) & 1 != 0;
                    }
                }
            }
            0x2A => self.dac = val,
            0x2B => self.is_dac_on = val & 0x80 != 0,
            0x2C => {
                self.dac_low_bit = val & 0x08 != 0;
                self.is_dac_everywhere = val & 0x20 != 0;
            }
            _ => {}
        }
    }

    fn write_channel(&mut self, address: u8, val: u8) {
        let number = address as usize & 3;
        if number == 3 {
            return;
        }
        let half = if self.is_upper_half { 3 } else { 0 };
        let channel = &mut self.channels[number + half];
        // The registers have the operators in the order 1, 3, 2, 4.
        let operator = &mut channel.operators[[0, 2, 1, 3][address as usize >> 2 & 3]];
        match address >> 4 {
            0x3 => {
                operator.multiple = val & 15;
                operator.detune = val >> 4 & 7;
            }
            0x4 => operator.total_level = val & 0x7F,
            0x5 => {
                operator.attack = val & 31;
                operator.rate_scaling = val >> 6;
            }
            0x6 => {
                operator.decay = val & 31;
                operator.has_tremolo = val & 0x80 != 0;
            }
            0x7 => operator.sustain = val & 31,
            0x8 => {
                operator.release = val & 15;
                operator.sustain_level = val >> 4;
            }
            0x9 => operator.ssg = val & 15,
            _ => match address & 0xFC {
                0xA0 => channel.pitch = Self::pitch(self.pitch_latch, val),
                0xA4 => self.pitch_latch = val,
                0xA8 => self.special_pitch[number] = Self::pitch(self.special_latch, val),
                0xAC => self.special_latch = val,
                0xB0 => {
                    channel.algorithm = val & 7;
                    channel.feedback = val >> 3 & 7;
                }
                0xB4 => {
                    channel.left = val & 0x80 != 0;
                    channel.right = val & 0x40 != 0;
                    channel.tremolo = val >> 4 & 3;
                    channel.vibrato = val & 7;
                }
                _ => {}
            },
        }
    }

    fn pitch(upper: u8, lower: u8) -> Pitch {
        Pitch {
            number: (upper as u16 & 7) << 8 | lower as u16,
            block: upper >> 3 & 7,
        }
    }

    // --- Samples ---

    /// Run for a number of clocks. `output` gets each sample, left and right.
    pub fn run(&mut self, mut clocks: u32, mut output: impl FnMut([i16; 2])) {
        while clocks > 0 {
            let part = clocks.min(CLOCKS_PER_SAMPLE - self.clocks);
            clocks -= part;
            self.clocks += part;
            self.busy = self.busy.saturating_sub(part);
            if self.clocks == CLOCKS_PER_SAMPLE {
                self.clocks = 0;
                output(self.sample());
            }
        }
    }

    /// Clocks until the next sample is ready
    pub fn clocks_to_sample(&self) -> u32 {
        CLOCKS_PER_SAMPLE - self.clocks
    }

    /// Advance the clocks that all operators share.
    fn advance_clocks(&mut self) {
        self.csm_key = self.advance_timers();
        self.advance_lfo();
        self.envelope_divider = (self.envelope_divider + 1) % 3;
        self.envelope_tick = (self.envelope_divider == 0).then(|| {
            self.envelope_count = if self.test & TEST_ENVELOPE != 0 {
                0
            } else {
                self.envelope_count % 0xFFF + 1
            };
            self.envelope_count
        });
    }

    /// Calculate a sample.
    fn sample(&mut self) -> [i16; 2] {
        // Operator 1 comes last, when the clocks have already gone on.
        let clocks = |chip: &Self| (chip.envelope_tick, chip.csm_key, chip.lfo_count);
        let others = clocks(self);
        self.advance_clocks();
        let clocks = [clocks(self), others, others, others];
        let triangle = [0, 1].map(|n| {
            let count = clocks[n].2;
            let rising = if count & 0x40 != 0 { count } else { !count };
            (rising as u16 & 0x3F) * 2
        });

        let mut result = [0; 2];
        for number in 0..6 {
            let channel = &mut self.channels[number];
            let pitches = if number == 2 && self.special_mode != 0 {
                // Operator 4 keeps the usual registers.
                let [third, first, second] = self.special_pitch;
                [first, second, third, channel.pitch]
            } else {
                [channel.pitch; 4]
            };
            let settings = pitches.into_iter().zip(clocks);
            for (operator, (pitch, (tick, csm_key, _))) in
                channel.operators.iter_mut().zip(settings.clone())
            {
                operator.advance_envelope(tick, number == 2 && csm_key, pitch.key_code());
                // In CSM mode the total level only counts at the key.
                operator.volume = if number == 2 && self.special_mode == 2 {
                    0
                } else {
                    (operator.total_level as u16) << 3
                };
            }
            let shift = [8, 3, 1, 0][channel.tremolo as usize];
            let mut val = channel.calculate(triangle.map(|level| level >> shift), self.test);
            let vibrato = channel.vibrato;
            for (operator, (pitch, (_, _, lfo))) in channel.operators.iter_mut().zip(settings) {
                operator.advance_phase(pitch, Self::vibrato(lfo, vibrato, pitch.number), self.test);
            }
            if number == 5 && self.is_dac_on || self.is_dac_everywhere {
                val = (self.dac as i16 - 0x80) << 1 | self.dac_low_bit as i16;
            }
            for (sum, is_on) in result.iter_mut().zip([channel.left, channel.right]) {
                *sum += if self.is_dac_everywhere && is_on {
                    self.variant.convert_all_slots(val)
                } else {
                    self.variant.convert(val, is_on)
                };
            }
        }
        result
    }

    /// Change of the pitch, in half steps of its number
    fn vibrato(count: u8, setting: u8, number: u16) -> i32 {
        let position = count >> 2;
        let step = position & 7;
        let step = if position & 8 != 0 { 7 - step } else { step };
        let copies = VIBRATO[setting.min(5) as usize][step as usize];
        let upper = (number >> 4) as i32;
        let sum: i32 = (0..3)
            .filter(|bit| copies >> bit & 1 != 0)
            .map(|bit| upper >> (2 - bit))
            .sum();
        // The two strongest settings are doubled ones.
        let change = sum << setting.saturating_sub(5) >> 2;
        if position & 16 != 0 {
            -change
        } else {
            change
        }
    }

    /// Returns whether timer A turns on the third channel.
    fn advance_timers(&mut self) -> bool {
        let is_test = self.test & TEST_TIMERS != 0;
        let mut is_over = self.timer_a.advance(1024, is_test);
        if is_test {
            for _ in 1..STEPS {
                is_over |= self.timer_a.advance(1024, true);
                self.timer_b.advance(256, true);
            }
        }
        self.timer_b_divider = (self.timer_b_divider + 1) & 15;
        if self.timer_b_divider == 0 {
            self.timer_b.has_started = false;
            self.timer_b.advance(256, is_test);
        }
        is_over && self.special_mode == 2
    }

    fn advance_lfo(&mut self) {
        // The divider runs on while the LFO is off.
        let steps = if self.test & TEST_LFO != 0 { STEPS } else { 1 };
        for _ in 0..steps {
            self.lfo_divider = self.lfo_divider.wrapping_add(1);
            self.check_lfo();
        }
    }

    /// Take a step when the divider has all bits of the period, which may be at
    /// once after a new rate.
    fn check_lfo(&mut self) {
        let period = LFO_PERIODS[self.lfo_rate as usize];
        if self.lfo_divider & period == period {
            self.lfo_divider = 0;
            self.lfo_count = (self.lfo_count + 1) & 0x7F;
        }
        if !self.is_lfo_on {
            self.lfo_count = 0;
        }
    }
}

impl Variant {
    /// Output of a channel in the time slots it has, of 24 in a sample
    fn convert(self, val: i16, is_on: bool) -> i16 {
        match self {
            Variant::Ym3438 => val * is_on as i16 * 3,
            Variant::Ym2612 => {
                // The converter has a gap around zero. In the three quarters of
                // its time in which a channel is not out, or all of it when the
                // channel is off, the sign of the value still is.
                let step = if val >= 0 { 1 } else { -1 };
                let val = if val >= 0 { val + 1 } else { val };
                (if is_on { val } else { step } + step * 3) * 3
            }
        }
    }

    /// The same for a value that is out in all four time slots of a channel
    fn convert_all_slots(self, val: i16) -> i16 {
        match self {
            Variant::Ym3438 => val * 4,
            Variant::Ym2612 => (val + (val >= 0) as i16) * 4 * 3,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Player {
        chip: Ym2612,
    }

    impl Player {
        fn new(variant: Variant) -> Self {
            let mut player = Self {
                chip: Ym2612::new(variant),
            };
            // Operator 1 of the first channel alone: a sine at full level
            for (register, val) in [
                (0x30, 0x01),
                (0x50, 0x1F),
                (0x80, 0x0F),
                (0x44, 0x7F),
                (0x48, 0x7F),
                (0x4C, 0x7F),
                (0xB0, 0x07),
                (0xB4, 0xC0),
                (0xA4, 0x22),
                (0xA0, 0x69),
            ] {
                player.set(register, val);
            }
            player
        }

        fn set(&mut self, register: u8, val: u8) {
            self.chip.write(0, register);
            self.chip.write(1, val);
        }

        fn samples(&mut self, count: u32) -> Vec<i16> {
            let mut samples = Vec::new();
            self.chip
                .run(count * CLOCKS_PER_SAMPLE, |[left, _]| samples.push(left));
            samples
        }
    }

    #[test]
    fn sine_has_the_steps_of_the_chip() {
        let mut player = Player::new(Variant::Ym3438);
        player.set(0x28, 0x10);
        let samples = player.samples(60);
        let start = samples.iter().position(|&val| val > 3).unwrap();
        assert_eq!(
            samples[start..start + 8],
            [21, 42, 66, 90, 114, 132, 156, 177]
        );
        assert_eq!(samples.iter().max(), Some(&765));
    }

    #[test]
    fn key_off_releases_and_silences() {
        let mut player = Player::new(Variant::Ym3438);
        player.set(0x28, 0x10);
        player.samples(200);
        player.set(0x28, 0x00);
        let samples = player.samples(2000);
        assert!(samples[..100].iter().any(|&val| val != 0));
        assert!(samples[1900..].iter().all(|&val| val == 0));
    }

    #[test]
    fn dac_takes_the_place_of_the_sixth_channel() {
        let mut player = Player::new(Variant::Ym3438);
        player.set(0x2B, 0x80);
        for (val, expected) in [(0x00, -768), (0x80, 0), (0xFF, 762)] {
            player.set(0x2A, val);
            assert_eq!(player.samples(1), [expected]);
        }
        player.set(0x2B, 0x00);
        assert_eq!(player.samples(1), [0]);
    }

    #[test]
    fn test_bits_make_the_dac_louder() {
        let mut player = Player::new(Variant::Ym3438);
        player.set(0x2A, 0xC0);
        player.set(0x2C, 0x28);
        assert_eq!(player.samples(1), [129 * 4 * 6]);
        player.set(0x2C, 0x00);
        assert_eq!(player.samples(1), [0]);
    }

    #[test]
    fn older_chip_has_a_step_around_zero() {
        let mut player = Player::new(Variant::Ym2612);
        player.set(0x2B, 0x80);
        for (val, expected) in [(0x7F, 45), (0x80, 72), (0xFF, 834)] {
            player.set(0x2A, val);
            assert_eq!(player.samples(1), [expected]);
        }
    }

    #[test]
    fn timers_run_out_and_set_their_flags() {
        let mut player = Player::new(Variant::Ym3438);
        // 1024 - 1000 = 24 samples, and 16 * (256 - 254) = 32 samples
        player.set(0x24, 250);
        player.set(0x25, 0);
        player.set(0x26, 254);
        player.set(0x27, 0x0F);
        player.samples(1);
        assert_eq!(player.chip.status() & 3, 0);
        player.samples(25);
        assert_eq!(player.chip.status() & 3, 1);
        player.samples(32);
        assert_eq!(player.chip.status() & 3, 3);
        player.set(0x27, 0x3F);
        assert_eq!(player.chip.status() & 3, 0);
    }

    #[test]
    fn busy_after_data_only() {
        let mut chip = Ym2612::new(Variant::Ym3438);
        chip.write(0, 0x2A);
        assert_eq!(chip.status() & 0x80, 0);
        chip.write(1, 0);
        assert_eq!(chip.status() & 0x80, 0x80);
        chip.run(BUSY_CLOCKS, |_| {});
        assert_eq!(chip.status() & 0x80, 0);
    }

    #[test]
    fn looping_ssg_envelope_goes_on() {
        let mut player = Player::new(Variant::Ym3438);
        player.set(0x60, 28);
        player.set(0x80, 0xFF);
        player.set(0x28, 0x10);
        assert!(player.samples(4000)[3000..].iter().all(|&val| val == 0));
        player.set(0x90, 0x08);
        player.set(0x28, 0x00);
        player.samples(200);
        player.set(0x28, 0x10);
        assert!(player.samples(4000)[3000..].iter().any(|&val| val != 0));
    }

    #[test]
    fn csm_mode_keys_with_timer_a() {
        let mut player = Player::new(Variant::Ym3438);
        for offset in [0x02, 0x06, 0x0A, 0x0E] {
            player.set(0x30 + offset, 1);
            player.set(0x50 + offset, 0x1F);
            player.set(0x80 + offset, 0x0F);
        }
        player.set(0xB2, 0x07);
        for register in [0xA6, 0xAC, 0xAD, 0xAE] {
            player.set(register, 0x22);
            player.set(register - 4, 0x69);
        }
        player.set(0x24, 206);
        player.set(0x27, 0x01);
        assert!(player.samples(1000).iter().all(|&val| val == 0));
        player.set(0x27, 0x81);
        assert!(player.samples(1000)[500..].iter().any(|&val| val > 100));
    }

    #[test]
    fn timers_reach_the_irq_output() {
        let mut chip = Ym2612::new(Variant::Ym2612);
        let set = |chip: &mut Ym2612, register: u8, val: u8| {
            chip.write(0, register);
            chip.write(1, val);
        };
        let samples = |chip: &mut Ym2612, count: u32| {
            chip.run(count * CLOCKS_PER_SAMPLE, |_| ());
            chip.irq()
        };
        // Timer A runs out after 100 samples
        set(&mut chip, 0x24, (924u16 >> 2) as u8);
        set(&mut chip, 0x25, (924u16 & 3) as u8);
        set(&mut chip, 0x27, 0x01);
        assert!(!samples(&mut chip, 300), "the flag is not enabled");
        set(&mut chip, 0x27, 0x05);
        assert!(samples(&mut chip, 101));
        set(&mut chip, 0x27, 0x15);
        assert!(!chip.irq());
        // Test bit 2 makes it 24 times as fast
        set(&mut chip, 0x27, 0x00);
        set(&mut chip, 0x21, 0x04);
        set(&mut chip, 0x27, 0x15);
        assert!(samples(&mut chip, 6));
    }

    #[test]
    fn test_bits_change_phase_level_and_sign() {
        let heard = |test: u8, level: u8| {
            let mut player = Player::new(Variant::Ym3438);
            player.set(0x40, level);
            player.set(0x21, test);
            player.set(0x28, 0xF0);
            let mut samples = Vec::new();
            player
                .chip
                .run(400 * CLOCKS_PER_SAMPLE, |s| samples.push(s[0]));
            samples
        };
        let range = |samples: &[i16]| {
            let heard = &samples[200..];
            heard.iter().max().unwrap() - heard.iter().min().unwrap()
        };
        let normal = heard(0, 0);
        assert!(range(&normal) > 1000);
        assert_eq!(range(&heard(TEST_PHASE, 0)), 0);
        // The operator is heard without a key, but the total level counts
        let mut player = Player::new(Variant::Ym3438);
        player.set(0x21, TEST_ENVELOPE);
        let mut samples = Vec::new();
        player
            .chip
            .run(400 * CLOCKS_PER_SAMPLE, |s| samples.push(s[0]));
        assert!(range(&samples) > 1000);
        assert!(range(&heard(TEST_ENVELOPE, 0x40)) < 100);
        // Turned over, silence is the lowest level
        let turned = heard(TEST_OUTPUT, 0x7F);
        assert!(turned[200..].iter().all(|&s| s < -700));
    }
}

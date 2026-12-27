//! Yamaha YMF262 (OPL3): FM synthesis with 36 operators
//!
//! The sound chip of the Sound Blaster 16 and most sound cards of its time. It
//! starts as two YM3812 (OPL2) whose voices are the same, which programs for
//! the AdLib card use.
//!
//! - 18 voices of two operators, or up to six of them joined to voices of
//!   four operators
//! - Eight waveforms, vibrato, tremolo, feedback and four envelope phases
//! - Rhythm mode with five percussion instruments
//! - Stereo, and the two timers that programs find the chip with
//!
//! A sample is computed with [`Ymf262::sample`] at [`SAMPLE_RATE`].
//!
//! Not implemented: the third and fourth output channel, the CSM mode of the
//! OPL2, and the delay by a sample between some operators.
//!
//! References: Yamaha YMF262 application manual (1994); M. Gambrell and
//! O. Niemitalo, "OPLx decapsulated" (2008) for the sine and exponent tables
//! and the phases of the percussion.

use std::f64::consts::PI;
use std::sync::OnceLock;

/// The chip computes a sample every 288 periods of a 14.318 MHz clock
pub const SAMPLE_RATE: f64 = 14_318_180.0 / 288.0;

/// Attenuation of a silent envelope, in steps of 0.1875 dB
const SILENT: u16 = 0x1FF;

/// Logarithm of a quarter sine and the exponents that undo it
struct Tables {
    log_sin: [u16; 256],
    exponent: [u16; 256],
}

fn tables() -> &'static Tables {
    static TABLES: OnceLock<Tables> = OnceLock::new();
    TABLES.get_or_init(|| Tables {
        log_sin: std::array::from_fn(|i| {
            let sine = ((i as f64 + 0.5) * PI / 512.0).sin();
            (-sine.log2() * 256.0).round() as u16
        }),
        exponent: std::array::from_fn(|i| {
            (((255 - i) as f64 / 256.0).exp2() * 1024.0).round() as u16
        }),
    })
}

/// Phase of an envelope
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
enum Stage {
    Attack,
    Decay,
    Sustain,
    #[default]
    Release,
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Operator {
    tremolo: bool,
    vibrato: bool,
    /// The envelope waits at the sustain level while the key is down
    sustained: bool,
    /// Envelopes of high notes are faster
    scale_rate: bool,
    multiple: u8,
    scale_level: u8,
    level: u8,
    attack: u8,
    decay: u8,
    sustain: u8,
    release: u8,
    waveform: u8,
    stage: Stage,
    /// Attenuation, 0 to 511
    envelope: u16,
    /// The upper ten bits are the position in the wave
    phase: u32,
    /// Keyed by the voice, or by the rhythm register
    key: bool,
    rhythm_key: bool,
    /// The last two samples
    output: [i16; 2],
}

impl Default for Operator {
    fn default() -> Self {
        Self {
            tremolo: false,
            vibrato: false,
            sustained: false,
            scale_rate: false,
            multiple: 0,
            scale_level: 0,
            level: 0,
            attack: 0,
            decay: 0,
            sustain: 0,
            release: 0,
            waveform: 0,
            stage: Stage::Release,
            envelope: SILENT,
            phase: 0,
            key: false,
            rhythm_key: false,
            output: [0; 2],
        }
    }
}

#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Voice {
    frequency: u16,
    block: u8,
    key: bool,
    feedback: u8,
    /// The first operator is heard instead of changing the second
    additive: bool,
    left: bool,
    right: bool,
}

/// What all operators share for a sample
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Clocks {
    count: u32,
    tremolo: u16,
    vibrato: u8,
    deep_vibrato: bool,
}

/// How much the envelope moves at each of eight steps
const STEPS: [[u8; 8]; 4] = [
    [0, 1, 0, 1, 0, 1, 0, 1],
    [0, 1, 0, 1, 1, 1, 0, 1],
    [0, 1, 1, 1, 0, 1, 1, 1],
    [0, 1, 1, 1, 1, 1, 1, 1],
];

impl Operator {
    fn set_key(&mut self, key: bool, rhythm: bool) {
        let before = self.key || self.rhythm_key;
        if rhythm {
            self.rhythm_key = key;
        } else {
            self.key = key;
        }
        let now = self.key || self.rhythm_key;
        if now && !before {
            self.stage = Stage::Attack;
            self.phase = 0;
        } else if !now && before {
            self.stage = Stage::Release;
        }
    }

    /// Number of the note for rate and level scaling
    fn note(voice: &Voice, split: bool) -> u8 {
        voice.block << 1 | (voice.frequency >> if split { 8 } else { 9 }) as u8 & 1
    }

    fn advance_envelope(&mut self, voice: &Voice, split: bool, count: u32) {
        let rate = match self.stage {
            Stage::Attack => self.attack,
            Stage::Decay => self.decay,
            Stage::Sustain if self.sustained => 0,
            Stage::Sustain | Stage::Release => self.release,
        };
        if rate == 0 {
            return;
        }
        let note = Self::note(voice, split) >> if self.scale_rate { 0 } else { 2 };
        let rate = (rate * 4 + note).min(63);
        let (high, low) = ((rate >> 2) as u32, (rate & 3) as usize);
        let shift = 12u32.saturating_sub(high);
        if count & ((1 << shift) - 1) != 0 {
            return;
        }
        let step = STEPS[low][(count >> shift & 7) as usize] as u16;
        let step = match high {
            0..=12 => step,
            15 => 4,
            _ => (step + 1) << (high - 13),
        };
        match self.stage {
            Stage::Attack => {
                if high == 15 {
                    self.envelope = 0;
                } else if step != 0 {
                    // Fast at first, and slower as it gets louder
                    self.envelope -= (self.envelope * step).div_ceil(8);
                }
                if self.envelope == 0 {
                    self.stage = Stage::Decay;
                }
            }
            Stage::Decay => {
                self.envelope = (self.envelope + step).min(SILENT);
                // The lowest level is 93 dB instead of 45
                let level = if self.sustain == 15 { 31 } else { self.sustain };
                if self.envelope >= (level as u16) << 4 {
                    self.stage = Stage::Sustain;
                }
            }
            Stage::Sustain | Stage::Release => {
                self.envelope = (self.envelope + step).min(SILENT);
            }
        }
    }

    fn advance_phase(&mut self, voice: &Voice, clocks: Clocks) {
        let mut frequency = voice.frequency as i32;
        if self.vibrato {
            let mut range = frequency >> 7 & 7;
            match clocks.vibrato & 3 {
                0 => range = 0,
                1 | 3 => range >>= 1,
                _ => {}
            }
            if !clocks.deep_vibrato {
                range >>= 1;
            }
            frequency += if clocks.vibrato & 4 != 0 {
                -range
            } else {
                range
            };
        }
        // Twice the factor, as the lowest is a half
        let multiple = match self.multiple {
            0 => 1,
            11 => 20,
            13 => 24,
            14 => 30,
            m => m as u32 * 2,
        };
        let base = ((frequency as u32) << voice.block) >> 1;
        let step = (base * multiple) >> 1;
        self.phase = (self.phase + step) & 0x7_FFFF;
    }

    /// Attenuation of the envelope and the levels
    fn attenuation(&self, voice: &Voice, clocks: Clocks) -> u16 {
        const SCALE: [i32; 16] = [
            0, 32, 40, 45, 48, 51, 53, 55, 56, 58, 59, 60, 61, 62, 63, 64,
        ];
        const SHIFT: [u32; 4] = [8, 1, 2, 0];
        let scale = SCALE[voice.frequency as usize >> 6] * 4 - (8 - voice.block as i32) * 32;
        let scale = scale.max(0) as u16 >> SHIFT[self.scale_level as usize];
        let tremolo = if self.tremolo { clocks.tremolo } else { 0 };
        self.envelope + self.level as u16 * 4 + scale + tremolo
    }

    /// Compute the next sample at a place in the wave (10 bits)
    fn wave(&mut self, position: u32, attenuation: u16) -> i16 {
        let v = wave(self.waveform, position & 0x3FF, attenuation);
        self.output = [v, self.output[0]];
        v
    }

    fn is_silent(&self) -> bool {
        self.stage == Stage::Release && self.envelope >= SILENT
    }
}

fn wave(waveform: u8, position: u32, attenuation: u16) -> i16 {
    if attenuation >= SILENT {
        return 0;
    }
    let tables = tables();
    let quarter = |position: u32| {
        let i = position & 0xFF;
        let i = if position & 0x100 != 0 { 0xFF - i } else { i };
        tables.log_sin[i as usize]
    };
    let second_half = position & 0x200 != 0;
    let (level, negative) = match waveform {
        0 => (quarter(position), second_half),
        1 if second_half => return 0,
        1 | 2 => (quarter(position), false),
        3 if position & 0x100 != 0 => return 0,
        3 => (quarter(position), false),
        // Two waves in the first half
        4 | 5 if second_half => return 0,
        4 => (quarter(position * 2), position & 0x100 != 0),
        5 => (quarter(position * 2), false),
        6 => (0, second_half),
        // A sawtooth in the logarithm
        _ => {
            let position = if second_half {
                position & 0x1FF ^ 0x1FF
            } else {
                position
            };
            ((position << 3) as u16, second_half)
        }
    };
    let level = level + (attenuation << 3);
    if level >= 0x1000 {
        return if negative { -1 } else { 0 };
    }
    let v = (tables.exponent[(level & 0xFF) as usize] << 1 >> (level >> 8)) as i16;
    if negative {
        !v
    } else {
        v
    }
}

/// A timer that counts up from a preset
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Timer {
    preset: u8,
    count: u8,
    running: bool,
    masked: bool,
    expired: bool,
    ns: u64,
}

impl Timer {
    fn advance(&mut self, ns: u64, period: u64) {
        if !self.running {
            return;
        }
        self.ns += ns;
        while self.ns >= period {
            self.ns -= period;
            (self.count, self.expired) = match self.count.checked_add(1) {
                Some(count) => (count, self.expired),
                None => (self.preset, self.expired || !self.masked),
            };
        }
    }

    fn start(&mut self, running: bool) {
        if running && !self.running {
            self.count = self.preset;
            self.ns = 0;
        }
        self.running = running;
    }
}

/// The chip
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Ymf262 {
    #[serde(with = "crate::serde_state::big_array")]
    operators: [Operator; 36],
    voices: [Voice; 18],
    /// Bank and index of the selected register
    address: u16,
    /// The registers of the OPL3 work
    extended: bool,
    /// Voices of four operators: bits 0-2 for voices 0-2, 3-5 for 9-11
    joined: u8,
    keyboard_split: bool,
    deep_tremolo: bool,
    deep_vibrato: bool,
    /// Rhythm mode
    rhythm: bool,
    timers: [Timer; 2],
    count: u32,
    noise: u32,
}

impl Default for Ymf262 {
    fn default() -> Self {
        Self::new()
    }
}

/// The operators of voice 0 to 17
fn operators_of(voice: usize) -> (usize, usize) {
    let (bank, voice) = (voice / 9, voice % 9);
    let first = bank * 18 + voice / 3 * 6 + voice % 3;
    (first, first + 3)
}

impl Ymf262 {
    pub fn new() -> Self {
        Self {
            operators: [Operator::default(); 36],
            voices: [Voice {
                left: true,
                right: true,
                ..Voice::default()
            }; 18],
            address: 0,
            extended: false,
            joined: 0,
            keyboard_split: false,
            deep_tremolo: false,
            deep_vibrato: false,
            rhythm: false,
            timers: [Timer::default(); 2],
            count: 0,
            noise: 1,
        }
    }

    /// Select a register of bank 0 or 1
    pub fn write_address(&mut self, bank: u8, index: u8) {
        self.address = (bank as u16 & 1) << 8 | index as u16;
        // Without the OPL3 mode both banks are the first, except for the
        // register that turns the mode on
        if !self.extended && self.address != 0x105 {
            self.address &= 0xFF;
        }
    }

    /// Write the selected register
    pub fn write_data(&mut self, v: u8) {
        self.write(self.address, v);
    }

    /// Status: the timers that expired
    pub fn status(&self) -> u8 {
        let [first, second] = self.timers.map(|t| t.expired as u8);
        (first | second) << 7 | first << 6 | second << 5
    }

    /// The interrupt output
    pub fn irq(&self) -> bool {
        self.status() & 0x80 != 0
    }

    /// Let time pass for the timers
    pub fn advance(&mut self, ns: u64) {
        self.timers[0].advance(ns, 80_458);
        self.timers[1].advance(ns, 321_831);
    }

    /// Write a register; those of the second bank from 100h
    pub fn write(&mut self, register: u16, v: u8) {
        let bank = (register >> 8) as usize & 1;
        let index = register as u8;
        match index {
            0x02 | 0x03 if bank == 0 => self.timers[index as usize - 2].preset = v,
            0x04 if bank == 0 => {
                if v & 0x80 != 0 {
                    for timer in &mut self.timers {
                        timer.expired = false;
                    }
                    return;
                }
                for (i, timer) in self.timers.iter_mut().enumerate() {
                    timer.masked = v & 0x40 >> i != 0;
                    timer.start(v >> i & 1 != 0);
                }
            }
            0x04 => self.joined = v & 0x3F,
            0x05 if bank == 1 => self.extended = v & 1 != 0,
            0x08 if bank == 0 => self.keyboard_split = v & 0x40 != 0,
            0x20..=0x95 | 0xE0..=0xF5 => self.write_operator(bank, index, v),
            0xA0..=0xA8 => {
                let voice = &mut self.voices[bank * 9 + (index & 0xF) as usize];
                voice.frequency = voice.frequency & 0x300 | v as u16;
                self.copy_joined(bank * 9 + (index & 0xF) as usize);
            }
            0xB0..=0xB8 => {
                let number = bank * 9 + (index & 0xF) as usize;
                let voice = &mut self.voices[number];
                voice.frequency = voice.frequency & 0xFF | (v as u16 & 3) << 8;
                voice.block = v >> 2 & 7;
                voice.key = v & 0x20 != 0;
                self.copy_joined(number);
                self.set_voice_key(number, v & 0x20 != 0);
            }
            0xBD if bank == 0 => {
                self.deep_tremolo = v & 0x80 != 0;
                self.deep_vibrato = v & 0x40 != 0;
                self.rhythm = v & 0x20 != 0;
                // Bass drum (both), snare, tom, cymbal, hi-hat
                for (operator, bit) in [(12, 0x10), (15, 0x10), (16, 8), (14, 4), (17, 2), (13, 1)]
                {
                    self.operators[operator].set_key(self.rhythm && v & bit != 0, true);
                }
            }
            0xC0..=0xC8 => {
                let extended = self.extended;
                let voice = &mut self.voices[bank * 9 + (index & 0xF) as usize];
                voice.additive = v & 1 != 0;
                voice.feedback = v >> 1 & 7;
                voice.left = !extended || v & 0x10 != 0;
                voice.right = !extended || v & 0x20 != 0;
            }
            _ => {}
        }
    }

    fn write_operator(&mut self, bank: usize, index: u8, v: u8) {
        let (group, slot) = ((index & 0x1F) as usize / 8, (index & 7) as usize);
        if group > 2 || slot > 5 {
            return;
        }
        let extended = self.extended;
        let operator = &mut self.operators[bank * 18 + group * 6 + slot];
        match index & 0xE0 {
            0x20 => {
                operator.tremolo = v & 0x80 != 0;
                operator.vibrato = v & 0x40 != 0;
                operator.sustained = v & 0x20 != 0;
                operator.scale_rate = v & 0x10 != 0;
                operator.multiple = v & 0xF;
            }
            0x40 => {
                operator.scale_level = v >> 6;
                operator.level = v & 0x3F;
            }
            0x60 => {
                operator.attack = v >> 4;
                operator.decay = v & 0xF;
            }
            0x80 => {
                operator.sustain = v >> 4;
                operator.release = v & 0xF;
            }
            _ => operator.waveform = v & if extended { 7 } else { 3 },
        }
    }

    /// The first voice of the four operators that a voice belongs to
    fn joined_voice(&self, voice: usize) -> Option<usize> {
        let (bank, in_bank) = (voice / 9, voice % 9);
        if !self.extended || in_bank > 5 {
            return None;
        }
        let bit = bank * 3 + in_bank % 3;
        (self.joined >> bit & 1 != 0).then_some(bank * 9 + in_bank % 3)
    }

    /// Four operators have the frequency of the first voice
    fn copy_joined(&mut self, voice: usize) {
        if self.joined_voice(voice) == Some(voice) {
            let Voice {
                frequency, block, ..
            } = self.voices[voice];
            self.voices[voice + 3].frequency = frequency;
            self.voices[voice + 3].block = block;
        }
    }

    fn set_voice_key(&mut self, voice: usize, key: bool) {
        let mut voices = vec![voice];
        match self.joined_voice(voice) {
            Some(first) if first == voice => voices.push(voice + 3),
            Some(_) => return,
            None => {}
        }
        for voice in voices {
            let (first, second) = operators_of(voice);
            self.operators[first].set_key(key, false);
            self.operators[second].set_key(key, false);
        }
    }

    /// Whether nothing sounds
    pub fn is_silent(&self) -> bool {
        self.operators.iter().all(Operator::is_silent)
    }

    /// The next sample, left and right
    pub fn sample(&mut self) -> [i16; 2] {
        let clocks = self.advance_clocks();
        let mut sum = [0i32; 2];
        for number in 0..18 {
            let voice = self.voices[number];
            let (first, second) = operators_of(number);
            for i in [first, second] {
                let operator = &mut self.operators[i];
                operator.advance_envelope(&voice, self.keyboard_split, clocks.count);
            }
            let value = if self.rhythm && (6..9).contains(&number) {
                self.percussion(number, clocks)
            } else {
                match self.joined_voice(number) {
                    Some(voice) if voice == number => continue, // with the second half
                    Some(voice) => self.four_operators(voice, clocks),
                    None => self.two_operators(number, clocks),
                }
            };
            for i in [first, second] {
                self.operators[i].advance_phase(&voice, clocks);
            }
            if self.joined_voice(number).is_some() {
                let (first, second) = operators_of(number - 3);
                for i in [first, second] {
                    let voice = self.voices[number - 3];
                    self.operators[i].advance_phase(&voice, clocks);
                }
            }
            let output = &self.voices[self.joined_voice(number).unwrap_or(number)];
            sum[0] += if output.left { value } else { 0 };
            sum[1] += if output.right { value } else { 0 };
        }
        sum.map(|v| v.clamp(i16::MIN as i32, i16::MAX as i32) as i16)
    }

    fn advance_clocks(&mut self) -> Clocks {
        self.count = self.count.wrapping_add(1);
        let bit = (self.noise >> 14 ^ self.noise) & 1;
        self.noise = self.noise >> 1 | bit << 22;
        // 3.7 Hz, up and down 4.8 or 1 dB
        let position = (self.count / 64 % 210) as u16;
        let triangle = position.min(210 - position);
        Clocks {
            count: self.count,
            tremolo: triangle >> if self.deep_tremolo { 2 } else { 4 },
            vibrato: (self.count >> 10 & 7) as u8,
            deep_vibrato: self.deep_vibrato,
        }
    }

    /// Output of an operator whose place in the wave another one changes
    fn operator(&mut self, index: usize, voice: usize, change: i32, clocks: Clocks) -> i32 {
        let operator = &mut self.operators[index];
        let attenuation = operator.attenuation(&self.voices[voice], clocks);
        let position = (operator.phase >> 9).wrapping_add_signed(change);
        operator.wave(position, attenuation) as i32
    }

    /// The first operator of a voice, which changes itself
    fn first_operator(&mut self, voice: usize, clocks: Clocks) -> i32 {
        let (first, _) = operators_of(voice);
        let [last, before] = self.operators[first].output;
        let change = match self.voices[voice].feedback {
            0 => 0,
            feedback => (last as i32 + before as i32) >> (9 - feedback),
        };
        self.operator(first, voice, change, clocks)
    }

    fn two_operators(&mut self, voice: usize, clocks: Clocks) -> i32 {
        let (_, second) = operators_of(voice);
        let first = self.first_operator(voice, clocks);
        if self.voices[voice].additive {
            first + self.operator(second, voice, 0, clocks)
        } else {
            self.operator(second, voice, first, clocks)
        }
    }

    fn four_operators(&mut self, voice: usize, clocks: Clocks) -> i32 {
        let (_, second) = operators_of(voice);
        let (third, fourth) = operators_of(voice + 3);
        let additive = (self.voices[voice].additive, self.voices[voice + 3].additive);
        let first = self.first_operator(voice, clocks);
        match additive {
            (false, false) => {
                let v = self.operator(second, voice, first, clocks);
                let v = self.operator(third, voice + 3, v, clocks);
                self.operator(fourth, voice + 3, v, clocks)
            }
            (false, true) => {
                let v = self.operator(third, voice + 3, 0, clocks);
                self.operator(second, voice, first, clocks)
                    + self.operator(fourth, voice + 3, v, clocks)
            }
            (true, false) => {
                let v = self.operator(second, voice, 0, clocks);
                let v = self.operator(third, voice + 3, v, clocks);
                first + self.operator(fourth, voice + 3, v, clocks)
            }
            (true, true) => {
                let v = self.operator(second, voice, 0, clocks);
                first
                    + self.operator(third, voice + 3, v, clocks)
                    + self.operator(fourth, voice + 3, 0, clocks)
            }
        }
    }

    /// The instruments of voices 6 to 8 in rhythm mode, twice as loud
    fn percussion(&mut self, voice: usize, clocks: Clocks) -> i32 {
        let (first, second) = operators_of(voice);
        if voice == 6 {
            // The first operator of the bass drum is never heard by itself
            let change = self.first_operator(voice, clocks);
            let change = if self.voices[voice].additive {
                0
            } else {
                change
            };
            return self.operator(second, voice, change, clocks) * 2;
        }
        // Hi-hat, snare and cymbal mix the phases of two operators with noise
        let hi_hat = self.operators[13].phase >> 9;
        let cymbal = self.operators[17].phase >> 9;
        let bit = |phase: u32, bit: u32| phase >> bit & 1;
        let mixed = (bit(hi_hat, 2) ^ bit(hi_hat, 7))
            | (bit(hi_hat, 3) ^ bit(cymbal, 5))
            | (bit(cymbal, 3) ^ bit(cymbal, 5));
        let tom = self.operators[14].phase >> 9;
        let noise = self.noise & 1;
        let mut instrument = |index: usize, position: u32| {
            let operator = &mut self.operators[index];
            let attenuation = operator.attenuation(&self.voices[voice], clocks);
            operator.wave(position, attenuation) as i32
        };
        let sum = if voice == 7 {
            let low = if mixed ^ noise != 0 { 0xD0 } else { 0x34 };
            let snare = bit(hi_hat, 8);
            instrument(first, mixed << 9 | low)
                + instrument(second, snare << 9 | (snare ^ noise) << 8)
        } else {
            instrument(first, tom) + instrument(second, mixed << 9 | 0x80)
        };
        sum * 2
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A voice with both operators at full level that is held
    fn play(chip: &mut Ymf262, frequency: u16, block: u8) {
        for (register, v) in [
            (0x20, 0x21),
            (0x23, 0x21),
            (0x40, 0x3F), // the first operator is silent
            (0x43, 0x00),
            (0x60, 0xF0),
            (0x63, 0xF0),
            (0x80, 0x0F),
            (0x83, 0x0F),
            (0xA0, frequency as u8),
            (0xB0, 0x20 | block << 2 | (frequency >> 8) as u8),
        ] {
            chip.write(register, v);
        }
    }

    fn samples(chip: &mut Ymf262, count: usize) -> Vec<[i16; 2]> {
        (0..count).map(|_| chip.sample()).collect()
    }

    fn peak(samples: &[[i16; 2]]) -> i16 {
        samples.iter().map(|s| s[0].abs()).max().unwrap()
    }

    #[test]
    fn plays_a_tone_of_the_right_frequency() {
        let mut chip = Ymf262::new();
        assert!(chip.is_silent());
        // 440 Hz: 577 * 49716 / 2^(20 - 4)
        play(&mut chip, 580, 4);
        let sound = samples(&mut chip, 49716);
        let rises = sound
            .windows(2)
            .filter(|s| s[0][0] < 0 && s[1][0] >= 0)
            .count();
        assert!((438..=442).contains(&rises), "{rises} Hz");
        assert!((4000..=4100).contains(&peak(&sound)));
        assert!(sound.iter().all(|s| s[0] == s[1]));
    }

    #[test]
    fn a_released_note_fades() {
        let mut chip = Ymf262::new();
        play(&mut chip, 580, 4);
        chip.write(0x83, 0x05);
        samples(&mut chip, 1000);
        chip.write(0xB0, 4 << 2 | 2);
        let loud = peak(&samples(&mut chip, 500));
        let quiet = peak(&samples(&mut chip, 49716)[40000..]);
        assert!(quiet < loud / 8, "{loud} to {quiet}");
        samples(&mut chip, 200_000);
        assert!(chip.is_silent());
    }

    #[test]
    fn decay_takes_the_time_of_the_manual() {
        // From 0 to 96 dB with rate 6: 1.23 s
        let mut chip = Ymf262::new();
        play(&mut chip, 0, 0);
        chip.write(0x63, 0xF6);
        chip.write(0x83, 0xFF);
        chip.sample();
        let mut count = 0;
        while chip.operators[3].envelope < 31 << 4 {
            chip.sample();
            count += 1;
        }
        let seconds = count as f64 / SAMPLE_RATE;
        assert!((1.1..1.4).contains(&seconds), "{seconds}");
    }

    #[test]
    fn the_second_bank_needs_the_opl3_mode() {
        let mut chip = Ymf262::new();
        chip.write_address(1, 0xA0);
        chip.write_data(0x55);
        assert_eq!(chip.voices[0].frequency, 0x55);
        chip.write_address(1, 0x05);
        chip.write_data(1);
        chip.write_address(1, 0xA0);
        chip.write_data(0x66);
        assert_eq!(chip.voices[9].frequency, 0x66);
        // Left only
        play(&mut chip, 580, 4);
        chip.write(0xC0, 0x10);
        let sound = samples(&mut chip, 1000);
        assert!(peak(&sound) > 1000);
        assert!(sound.iter().all(|s| s[1] == 0));
    }

    #[test]
    fn four_operators_follow_the_first_voice() {
        let mut chip = Ymf262::new();
        chip.write(0x105, 1);
        chip.write(0x104, 1);
        for operator in [0x08, 0x0B] {
            chip.write(0x20 + operator, 0x21);
            chip.write(0x60 + operator, 0xF0);
            chip.write(0x80 + operator, 0x0F);
        }
        chip.write(0x48, 0x3F);
        play(&mut chip, 580, 4);
        // Only the last operator is heard
        chip.write(0x43, 0x3F);
        chip.write(0xC0, 0x30);
        assert!(peak(&samples(&mut chip, 1000)) > 3000);
        chip.write(0x4B, 0x3F);
        assert!(peak(&samples(&mut chip, 1000)) < 100);
        // The key of the second voice does nothing
        chip.write(0xB3, 0x20);
        assert_eq!(chip.operators[9].stage, chip.operators[0].stage);
    }

    #[test]
    fn percussion_has_its_own_keys() {
        for (bit, operator) in [(0x10, 0x13), (8, 0x14), (4, 0x12), (2, 0x15), (1, 0x11)] {
            let mut chip = Ymf262::new();
            for voice in 6..9 {
                chip.write(0xA0 + voice, 0x44);
                chip.write(0xB0 + voice, 0x0E);
            }
            chip.write(0x60 + operator, 0xF0);
            chip.write(0x80 + operator, 0x0F);
            chip.write(0xBD, 0x20);
            assert_eq!(peak(&samples(&mut chip, 2000)), 0);
            chip.write(0xBD, 0x20 | bit);
            assert!(peak(&samples(&mut chip, 2000)) > 4000, "{bit:X}");
        }
    }

    #[test]
    fn programs_find_the_chip_with_the_timers() {
        let mut chip = Ymf262::new();
        chip.write(0x04, 0x60);
        chip.write(0x04, 0x80);
        assert_eq!(chip.status(), 0);
        chip.write(0x02, 0xFF);
        chip.write(0x04, 0x21);
        chip.advance(100_000);
        assert_eq!(chip.status(), 0xC0);
        assert!(chip.irq());
        chip.write(0x04, 0x60);
        chip.write(0x04, 0x80);
        assert_eq!(chip.status(), 0);
    }
}

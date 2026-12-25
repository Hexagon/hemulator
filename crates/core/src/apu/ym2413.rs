//! Yamaha YM2413 (OPLL), the FM synthesizer of MSX-MUSIC
//!
//! Nine channels with two operators each, a modulator and a carrier. There are 15
//! instruments in ROM and one that the program defines. In rhythm mode the last
//! three channels become five drums.
//!
//! The chip calculates one sample in 72 clocks, in 18 slots of an operator each,
//! and so does this. The numbers are those of the chip: its tables, bit widths,
//! truncations and the order of the operators.
//!
//! | Register | Bits |
//! |----------|------|
//! | 00h, 01h | Modulator, carrier: tremolo, vibrato, sustained, rate scaling, multiple |
//! | 02h | Level scaling and total level of the modulator |
//! | 03h | Level scaling of the carrier, half sines of the carrier and modulator, feedback |
//! | 04h, 05h | Attack and decay |
//! | 06h, 07h | Sustain level and release |
//! | 0Eh | Rhythm mode, keys of the drums |
//! | 0Fh | Test |
//! | 10h-18h | Low bits of the pitch |
//! | 20h-28h | Sustain, key, octave, high bit of the pitch |
//! | 30h-38h | Instrument and volume |
//!
//! # References
//! - <https://github.com/digital-sound-antiques/emu2413>, with measurements of the chip
//! - <https://github.com/nukeykt/Nuked-OPLL>, made from a photo of the chip, for the
//!   order of the operators, the instruments and the clocks of the envelopes

use super::yamaha_fm::{LOG_SINE, POWER};
use serde::{Deserialize, Serialize};

/// Clocks for one sample
pub const CLOCKS_PER_SAMPLE: u32 = 72;

const SLOTS: usize = 18;
const CHANNELS: usize = 9;

/// Attenuation of silence
const SILENT: u8 = 0x7F;

/// Version of the chip
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Variant {
    /// The original. Its converter has a step around zero.
    Ym2413,
    /// The later version without that step
    Ym2413B,
    /// The one in Konami's VRC7 cartridges for the NES: six channels, no drums and
    /// other instruments
    Ds1001,
}

/// Output of a sample. The chip has a pin for each.
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
pub struct Sample {
    /// Sum of the channels, 9 bits signed each
    pub melody: i16,
    /// Sum of the drums, which come twice as loud
    pub rhythm: i16,
}

/// The first eight registers: the settings of a modulator and a carrier
type Instrument = [u8; 8];

static INSTRUMENTS: [Instrument; 15] = [
    [0x71, 0x61, 0x1E, 0x17, 0xD0, 0x78, 0x00, 0x17], // Violin
    [0x13, 0x41, 0x1A, 0x0D, 0xD8, 0xF7, 0x23, 0x13], // Guitar
    [0x13, 0x01, 0x99, 0x00, 0xF2, 0xC4, 0x11, 0x23], // Piano
    [0x31, 0x61, 0x0E, 0x07, 0xA8, 0x64, 0x70, 0x27], // Flute
    [0x32, 0x21, 0x1E, 0x06, 0xE0, 0x76, 0x00, 0x28], // Clarinet
    [0x31, 0x22, 0x16, 0x05, 0xE0, 0x71, 0x00, 0x18], // Oboe
    [0x21, 0x61, 0x1D, 0x07, 0x82, 0x81, 0x10, 0x07], // Trumpet
    [0x23, 0x21, 0x2D, 0x14, 0xA2, 0x72, 0x00, 0x07], // Organ
    [0x61, 0x61, 0x1B, 0x06, 0x64, 0x65, 0x10, 0x17], // Horn
    [0x41, 0x61, 0x0B, 0x18, 0x85, 0xF7, 0x71, 0x07], // Synthesizer
    [0x13, 0x01, 0x83, 0x11, 0xFA, 0xE4, 0x10, 0x04], // Harpsichord
    [0x17, 0xC1, 0x24, 0x07, 0xF8, 0xF8, 0x22, 0x12], // Vibraphone
    [0x61, 0x50, 0x0C, 0x05, 0xC2, 0xF5, 0x20, 0x42], // Synthesizer bass
    [0x01, 0x01, 0x55, 0x03, 0xC9, 0x95, 0x03, 0x02], // Acoustic bass
    [0x61, 0x41, 0x89, 0x03, 0xF1, 0xE4, 0x40, 0x13], // Electric guitar
];

static DS1001_INSTRUMENTS: [Instrument; 15] = [
    [0x03, 0x21, 0x05, 0x06, 0xE8, 0x81, 0x42, 0x27],
    [0x13, 0x41, 0x14, 0x0D, 0xD8, 0xF6, 0x23, 0x12],
    [0x11, 0x11, 0x08, 0x08, 0xFA, 0xB2, 0x20, 0x12],
    [0x31, 0x61, 0x0C, 0x07, 0xA8, 0x64, 0x61, 0x27],
    [0x32, 0x21, 0x1E, 0x06, 0xE1, 0x76, 0x01, 0x28],
    [0x02, 0x01, 0x06, 0x00, 0xA3, 0xE2, 0xF4, 0xF4],
    [0x21, 0x61, 0x1D, 0x07, 0x82, 0x81, 0x11, 0x07],
    [0x23, 0x21, 0x22, 0x17, 0xA2, 0x72, 0x01, 0x17],
    [0x35, 0x11, 0x25, 0x00, 0x40, 0x73, 0x72, 0x01],
    [0xB5, 0x01, 0x0F, 0x0F, 0xA8, 0xA5, 0x51, 0x02],
    [0x17, 0xC1, 0x24, 0x07, 0xF8, 0xF8, 0x22, 0x12],
    [0x71, 0x23, 0x11, 0x06, 0x65, 0x74, 0x18, 0x16],
    [0x01, 0x02, 0xD3, 0x05, 0xC9, 0x95, 0x03, 0x02],
    [0x61, 0x63, 0x0C, 0x00, 0x94, 0xC0, 0x33, 0xF6],
    [0x21, 0x72, 0x0D, 0x00, 0xC1, 0xD5, 0x56, 0x06],
];

/// Settings of the last three channels in rhythm mode: bass drum, hi-hat and
/// snare drum, tom-tom and cymbal
static DRUMS: [Instrument; 3] = [
    [0x01, 0x01, 0x18, 0x0F, 0xDF, 0xF8, 0x6A, 0x6D],
    [0x01, 0x01, 0x00, 0x00, 0xC8, 0xD8, 0xA7, 0x48],
    [0x05, 0x01, 0x00, 0x00, 0xF8, 0xAA, 0x59, 0x55],
];

// Slots of the drums that are not made like other sounds
const HI_HAT: usize = 13;
const TOM_TOM: usize = 14;
const BASS_DRUM: usize = 15;
const SNARE_DRUM: usize = 16;
const CYMBAL: usize = 17;

/// Twice the factor of the pitch
const MULTIPLES: [u32; 16] = [1, 2, 4, 6, 8, 10, 12, 14, 16, 18, 20, 20, 24, 24, 30, 30];

/// Attenuation of high notes, by the upper bits of the pitch
const LEVEL_SCALING: [i32; 16] = [
    0, 32, 40, 45, 48, 51, 53, 55, 56, 58, 59, 60, 61, 62, 63, 64,
];

/// Steps of 64 samples in which the tremolo rises
const TREMOLO_STEPS: u8 = 105;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Attack,
    Decay,
    Sustain,
    Release,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Operator {
    phase: u32,
    state: Phase,
    /// Attenuation of the envelope, 7 bits
    level: u8,
    /// A note began in this sample
    begins: bool,
    /// The last two samples, for the feedback
    output: [i16; 2],
}

impl Default for Operator {
    fn default() -> Self {
        Self {
            phase: 0,
            state: Phase::Release,
            level: SILENT,
            begins: false,
            output: [0; 2],
        }
    }
}

/// What the registers say about an operator
struct Settings {
    is_carrier: bool,
    /// A sound of its own: a carrier, or a drum in the place of a modulator
    is_heard: bool,
    has_tremolo: bool,
    has_vibrato: bool,
    /// The sound stays at the sustain level until the key is released
    is_sustained: bool,
    /// The negative half of the sine is silent
    is_half_sine: bool,
    feedback: u8,
    multiple: u32,
    attack: u8,
    decay: u8,
    sustain_level: u8,
    release: u8,
    /// Attenuation of the volume and of high notes
    attenuation: i32,
    /// Added to all rates
    rate_scaling: u8,
    number: u32,
    octave: u8,
    key: bool,
    /// The sound fades slowly after the key
    fades_slowly: bool,
}

/// The clock of the envelopes, the same for all operators
#[derive(Debug, Clone, Copy)]
struct Tick {
    /// Samples
    count: u32,
    /// Ticks, one in 4 samples
    ticks: u32,
}

impl Tick {
    /// Slower envelopes move when enough low bits of the ticks are zero.
    fn moves(self, rate: u8) -> bool {
        // The chip only looks at 13 bits of its counter.
        let zeros = self.ticks.trailing_zeros() as u8 + 1;
        if zeros > 13 {
            return false;
        }
        match zeros + (rate >> 2) {
            12 => true,
            13 => rate & 2 != 0,
            14 => rate & 1 != 0,
            _ => false,
        }
    }

    /// Fast envelopes go twice as fast in some of the ticks.
    fn is_double(self, rate: u8) -> bool {
        match self.ticks & 3 {
            0 => rate & 3 != 0,
            1 => rate & 3 == 3,
            2 => rate & 2 != 0,
            _ => false,
        }
    }

    /// Step of a falling envelope
    fn decay(self, rate: u8) -> u8 {
        let is_last = self.count & 3 == 3;
        let is_odd = self.count & 1 == 1;
        match (rate >> 2, self.is_double(rate)) {
            (0..=11, _) => (self.moves(rate) && is_last) as u8,
            (12, false) => is_last as u8,
            (12, true) | (13, false) => is_odd as u8,
            (13, true) | (14, false) => 1,
            _ => 2,
        }
    }

    /// Change of a rising envelope
    fn attack(self, rate: u8, level: u8) -> i32 {
        let speed = match rate >> 2 {
            0..=11 => self.moves(rate) as u8,
            15 => 0,
            fast => fast - 11 + self.is_double(rate) as u8,
        };
        match speed {
            0 => 0,
            speed => !(level as i32) >> (5 - speed),
        }
    }
}

impl Operator {
    /// Advance the envelope by a sample.
    fn advance_envelope(&mut self, settings: &Settings, tick: Tick) {
        let key = settings.key;
        let is_off = self.level >= SILENT - 3;
        // What still sounds fades quickly before the next note begins.
        let is_waiting = key && self.state == Phase::Release;
        self.begins = is_waiting && is_off;
        let setting = match self.state {
            _ if self.begins => settings.attack,
            _ if is_waiting => 12,
            _ if !key && !settings.is_heard => 0,
            _ if !key
                && settings.is_carrier
                && !settings.fades_slowly
                && !settings.is_sustained =>
            {
                7
            }
            Phase::Attack => settings.attack,
            Phase::Decay => settings.decay,
            Phase::Sustain if settings.is_sustained => 0,
            Phase::Release if settings.fades_slowly => 5,
            Phase::Sustain | Phase::Release => settings.release,
        };
        let scaling = settings.rate_scaling;
        let rate = match setting * 4 + scaling {
            _ if setting == 0 => None,
            rate @ 0..=63 => Some(rate),
            _ => Some(60 | scaling & 3),
        };
        let has_reached_sustain = self.level >> 3 == settings.sustain_level;

        let (level, state) = (self.level, self.state);
        self.state = match state {
            _ if self.begins => Phase::Attack,
            _ if !key => Phase::Release,
            Phase::Attack if level == 0 => Phase::Decay,
            Phase::Decay if has_reached_sustain => Phase::Sustain,
            state => state,
        };
        if self.begins {
            if rate >= Some(60) {
                self.level = 0;
            }
            return;
        }
        let step = match (state, rate) {
            (Phase::Attack, Some(rate)) if key && level != 0 => tick.attack(rate, level),
            (Phase::Attack, _) | (_, None) => 0,
            _ if is_off => (SILENT - level) as i32,
            (Phase::Decay, _) if has_reached_sustain => 0,
            (_, Some(rate)) => tick.decay(rate) as i32,
        };
        self.level = (level as i32 + step) as u8;
    }

    /// Advance the phase. Returns what it was, 10 bits.
    fn advance_phase(&mut self, settings: &Settings, vibrato: u8, is_reset: bool) -> u32 {
        let phase = self.phase;
        let mut number = settings.number * 2;
        if settings.has_vibrato {
            let change = match vibrato & 3 {
                0 => 0,
                2 => number >> 7,
                _ => number >> 8,
            };
            number = if vibrato & 4 == 0 {
                number + change
            } else {
                number - change
            };
        }
        let step = (((number << settings.octave) >> 1) * settings.multiple) >> 1;
        let start = if is_reset { 0 } else { phase };
        self.phase = (start + step) & 0x7_FFFF;
        phase >> 9
    }
}

/// Calculate the output of an operator, 12 bits signed.
fn wave(phase: u32, attenuation: i32, is_half_sine: bool) -> i16 {
    let quarter = if phase & 0x100 != 0 { !phase } else { phase } & 0xFF;
    let is_negative = phase & 0x200 != 0;
    let sum = LOG_SINE[quarter as usize] + ((attenuation as u16) << 4);
    let sum = sum.min(0xFFF);
    let value = match sum >> 8 {
        _ if is_negative && is_half_sine => 0,
        octaves => (POWER[sum as usize & 0xFF] | 0x400) >> octaves,
    } as i16;
    if is_negative {
        !value
    } else {
        value
    }
}

/// The chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Ym2413 {
    variant: Variant,
    address: u8,
    /// Registers 00h-07h
    instrument: Instrument,
    /// Register 0Eh: rhythm mode and the keys of the drums
    rhythm: u8,
    /// Register 0Fh
    test: u8,
    /// Registers 10h-18h, 20h-28h and 30h-38h
    pitches: [u8; CHANNELS],
    controls: [u8; CHANNELS],
    voices: [u8; CHANNELS],

    operators: [Operator; SLOTS],
    /// Samples, the clock of the envelopes
    count: u32,
    /// Samples since the reset of the tremolo and vibrato
    lfo_count: u16,
    /// Position in the 8 steps of the vibrato
    vibrato: u8,
    /// Eight times the attenuation of the tremolo
    tremolo: u8,
    is_tremolo_falling: bool,
    is_tremolo_due: bool,
    noise: u32,
    /// Bits of the phase of the cymbal, for the hi-hat
    cymbal_phase: u32,
    /// Clocks into the current sample
    clocks: u32,
}

impl Ym2413 {
    pub fn new(variant: Variant) -> Self {
        Self {
            variant,
            address: 0,
            instrument: [0; 8],
            rhythm: 0,
            test: 0,
            pitches: [0; CHANNELS],
            controls: [0; CHANNELS],
            voices: [0; CHANNELS],
            operators: Default::default(),
            count: 0,
            lfo_count: 0,
            vibrato: 0,
            tremolo: 0,
            is_tremolo_falling: false,
            is_tremolo_due: false,
            noise: 0,
            cymbal_phase: 0,
            clocks: 0,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new(self.variant);
    }

    /// Write to the address port (0) or the data port (1).
    pub fn write(&mut self, port: u8, val: u8) {
        if port & 1 == 0 {
            self.address = val;
            return;
        }
        let low = self.address as usize & 0x0F;
        let channel = low % CHANNELS;
        match (self.address >> 4, low) {
            (0, 0..=7) => self.instrument[low] = val,
            (0, 0x0E) => self.rhythm = val & 0x3F,
            (0, 0x0F) => self.test = val & 0x0F,
            (1, _) => self.pitches[channel] = val,
            (2, _) => self.controls[channel] = val & 0x3F,
            (3, _) => self.voices[channel] = val,
            _ => {}
        }
    }

    /// Run for a number of clocks. `output` gets each sample.
    pub fn run(&mut self, mut clocks: u32, mut output: impl FnMut(Sample)) {
        while clocks > 0 {
            let part = clocks.min(self.clocks_to_sample());
            clocks -= part;
            self.clocks += part;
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

    /// The last three channels are drums.
    fn has_rhythm(&self) -> bool {
        self.rhythm & 0x20 != 0 || self.variant == Variant::Ds1001
    }

    fn settings(&self, slot: usize) -> Settings {
        // The operators of three channels come together, modulators first.
        let channel = slot / 6 * 3 + slot % 3;
        let is_carrier = slot / 3 % 2 == 1;
        let voice = self.voices[channel];
        let has_rhythm = self.has_rhythm();
        let instrument = match (channel, voice >> 4) {
            (6.., _) if has_rhythm => &DRUMS[channel - 6],
            (_, 0) => &self.instrument,
            (_, number) if self.variant == Variant::Ds1001 => {
                &DS1001_INSTRUMENTS[number as usize - 1]
            }
            (_, number) => &INSTRUMENTS[number as usize - 1],
        };
        let is_drum = has_rhythm && matches!(slot, HI_HAT | TOM_TOM);
        // The key of the last three channels works in rhythm mode too.
        let drum_key = match slot {
            _ if !has_rhythm => 0,
            12 | BASS_DRUM => 0x10,
            HI_HAT => 0x01,
            TOM_TOM => 0x04,
            SNARE_DRUM => 0x08,
            CYMBAL => 0x02,
            _ => 0,
        };

        let side = is_carrier as usize;
        let [flags, rates, levels] = [0, 4, 6].map(|at| instrument[at + side]);
        let volume = match (is_carrier, is_drum) {
            (true, _) => (voice & 0x0F) << 2,
            (_, true) => voice >> 4 << 2,
            _ => instrument[2] & 0x3F,
        };
        let control = self.controls[channel];
        let number = (control as u32 & 1) << 8 | self.pitches[channel] as u32;
        let octave = control >> 1 & 7;
        let key_code = octave << 1 | control & 1;
        let scaling = match instrument[2 + side] >> 6 {
            0 => 0,
            setting => {
                let full = LEVEL_SCALING[number as usize >> 5] - (8 - octave as i32) * 8;
                (full.max(0) * 2) >> (3 - setting)
            }
        };
        Settings {
            is_carrier,
            is_heard: is_carrier || is_drum,
            has_tremolo: flags & 0x80 != 0,
            has_vibrato: flags & 0x40 != 0,
            is_sustained: flags & 0x20 != 0,
            is_half_sine: instrument[3] & (0x08 << side) != 0,
            feedback: instrument[3] & 7,
            multiple: MULTIPLES[flags as usize & 0x0F],
            attack: rates >> 4,
            decay: rates & 0x0F,
            sustain_level: levels >> 4,
            release: levels & 0x0F,
            attenuation: scaling + volume as i32 * 2,
            rate_scaling: if flags & 0x10 != 0 {
                key_code
            } else {
                key_code >> 2
            },
            number,
            octave,
            key: control & 0x10 != 0 || self.rhythm & drum_key != 0,
            fades_slowly: control & 0x20 != 0,
        }
    }

    /// Calculate a sample.
    fn sample(&mut self) -> Sample {
        let has_rhythm = self.has_rhythm();
        let mut tick = Tick {
            count: self.count,
            ticks: self.count >> 2,
        };
        let tremolo = self.tremolo as i32 >> 3;
        let mut result = Sample::default();
        let mut hi_hat_phase = 0;
        for slot in 0..SLOTS {
            let settings = self.settings(slot);
            let is_drum = has_rhythm && slot >= HI_HAT;
            let is_modulator = !settings.is_heard;
            if slot == CYMBAL {
                // The last operator is done when the next sample has begun.
                tick.count += 1;
            }
            let level = self.operators[slot].level;
            // A modulator only sees that its carrier begins a sample later.
            let carrier_begins = is_modulator && self.operators[slot + 3].begins;
            let operator = &mut self.operators[slot];
            operator.advance_envelope(&settings, tick);
            let is_reset = self.test & 4 != 0
                || if is_modulator {
                    carrier_begins
                } else {
                    operator.begins
                };
            let mut phase = operator.advance_phase(&settings, self.vibrato, is_reset);
            match slot {
                HI_HAT => hi_hat_phase = phase,
                CYMBAL if is_drum => self.cymbal_phase = phase,
                _ => {}
            }
            if is_drum {
                phase = self.drum_phase(slot, phase, hi_hat_phase);
            }

            let modulation = if is_modulator {
                match settings.feedback {
                    0 => 0,
                    setting => {
                        let [one, two] = self.operators[slot].output;
                        (one + two) >> (8 - setting)
                    }
                }
            } else if is_drum && slot != BASS_DRUM {
                0
            } else {
                self.operators[slot - 3].output[0] * 2
            };
            let mut attenuation = level as i32 + settings.attenuation;
            if settings.has_tremolo {
                attenuation += tremolo;
            }
            if self.test & 1 != 0 {
                attenuation = 0;
            }
            let output = if level == SILENT {
                0
            } else {
                let phase = phase.wrapping_add(modulation as u32) & 0x3FF;
                wave(phase, attenuation.min(0x7F), settings.is_half_sine)
            };
            if is_modulator {
                let old = &mut self.operators[slot].output;
                *old = [output, old[0]];
            } else if is_drum {
                result.rhythm += 2 * self.variant.convert(output >> 3);
            } else {
                result.melody += self.variant.convert(output >> 3);
            }
            self.advance_noise();
        }
        self.advance_lfo();
        self.count = self.count.wrapping_add(1);
        if self.variant == Variant::Ds1001 {
            result.rhythm = 0;
        }
        result
    }

    /// The hi-hat, snare drum and cymbal are made of noise and of bits of the
    /// phases of the hi-hat and cymbal.
    fn drum_phase(&self, slot: usize, phase: u32, hi_hat: u32) -> u32 {
        let bit = |value: u32, bit: u32| value >> bit & 1;
        let cymbal = self.cymbal_phase;
        let metal = bit(hi_hat, 2) ^ bit(hi_hat, 7)
            | bit(hi_hat, 3) ^ bit(cymbal, 5)
            | bit(cymbal, 3) ^ bit(cymbal, 5);
        let noise = self.noise & 1;
        match slot {
            HI_HAT if metal != noise => metal << 9 | 0xD0,
            HI_HAT => metal << 9 | 0x34,
            SNARE_DRUM => bit(hi_hat, 8) << 9 | (bit(hi_hat, 8) ^ noise) << 8,
            CYMBAL => metal << 9 | 0x100,
            _ => phase,
        }
    }

    fn advance_noise(&mut self) {
        let is_set = (self.noise ^ self.noise >> 14) & 1 != 0;
        let bit = is_set || self.noise == 0 || self.test & 2 != 0;
        self.noise = self.noise >> 1 | (bit as u32) << 22;
    }

    /// Advance the tremolo and the vibrato by a sample.
    fn advance_lfo(&mut self) {
        let is_fast = self.test & 8 != 0;
        if self.is_tremolo_due || is_fast {
            if self.is_tremolo_falling {
                self.tremolo -= 1;
            } else {
                self.tremolo += 1;
            }
            match self.tremolo {
                0 => self.is_tremolo_falling = false,
                TREMOLO_STEPS => self.is_tremolo_falling = true,
                _ => {}
            }
        }
        // The new step is seen a sample later.
        self.is_tremolo_due = self.lfo_count & 0x3F == 0x3F;
        if self.lfo_count & 0x3FF == 0x3FF || is_fast {
            self.vibrato = (self.vibrato + 1) & 7;
        }
        self.lfo_count = (self.lfo_count + 1) & 0x3FF;
        if self.test & 2 != 0 {
            self.lfo_count = 0;
            self.vibrato = 0;
            self.tremolo = 0;
            self.is_tremolo_falling = false;
        }
    }
}

impl Variant {
    /// The converter, relative to its output in silence
    fn convert(self, val: i16) -> i16 {
        match self {
            Self::Ym2413 | Self::Ds1001 if val < 0 => val - 1,
            _ => val,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn set(chip: &mut Ym2413, registers: &[(u8, u8)]) {
        for &(register, val) in registers {
            chip.write(0, register);
            chip.write(1, val);
        }
    }

    /// A channel plays a sine: no modulation, instant attack, no decay
    fn sine(variant: Variant) -> Ym2413 {
        let mut chip = Ym2413::new(variant);
        set(
            &mut chip,
            &[
                (0x00, 0x20),
                (0x01, 0x21),
                (0x02, 0x3F),
                (0x04, 0x00),
                (0x05, 0xF0),
                (0x07, 0x0F),
                (0x10, 0x00),
                (0x30, 0x00),
                (0x20, 0x19),
            ],
        );
        chip
    }

    fn samples(chip: &mut Ym2413, count: u32) -> Vec<Sample> {
        let mut samples = Vec::new();
        chip.run(count * CLOCKS_PER_SAMPLE, |sample| samples.push(sample));
        samples
    }

    fn peak(chip: &mut Ym2413, count: u32) -> i16 {
        let samples = samples(chip, count);
        samples
            .iter()
            .map(|s| s.melody.max(s.rhythm))
            .max()
            .unwrap()
    }

    #[test]
    fn plays_the_pitch() {
        let mut chip = sine(Variant::Ym2413B);
        let samples = samples(&mut chip, 2048 + 8);
        let melody: Vec<i16> = samples[8..].iter().map(|s| s.melody).collect();
        assert_eq!(melody.iter().max(), Some(&255));
        assert_eq!(melody.iter().min(), Some(&-256));
        // 256 * 2^(4-1) of 2^18 is a period of 128 samples.
        let starts = melody.windows(2).filter(|w| w[0] < 0 && w[1] >= 0);
        assert_eq!(starts.count(), 16);
        assert!(samples.iter().all(|s| s.rhythm == 0));
    }

    #[test]
    fn older_chip_has_a_step_around_zero() {
        let old = samples(&mut sine(Variant::Ym2413), 500);
        let new = samples(&mut sine(Variant::Ym2413B), 500);
        for (old, new) in old.iter().zip(new) {
            assert_eq!(old.melody, new.melody - (new.melody < 0) as i16);
        }
    }

    #[test]
    fn volume_has_steps_of_three_decibels() {
        let mut chip = sine(Variant::Ym2413B);
        samples(&mut chip, 8);
        let peaks = [0, 2, 4, 8].map(|volume| {
            set(&mut chip, &[(0x30, volume)]);
            peak(&mut chip, 256)
        });
        assert_eq!(peaks, [255, 127, 63, 15]);
    }

    #[test]
    fn release_depends_on_the_kind_of_sound() {
        let time_to_silence = |flags: u8, control: u8| {
            let mut chip = sine(Variant::Ym2413B);
            samples(&mut chip, 100);
            set(&mut chip, &[(0x01, flags), (0x20, control)]);
            (0..2000).find(|_| peak(&mut chip, 128) == 0).unwrap()
        };
        let own_rate = time_to_silence(0x21, 0x09);
        let percussive = time_to_silence(0x01, 0x09);
        let sustained = time_to_silence(0x21, 0x29);
        assert!(own_rate < 3, "{own_rate}");
        // The rates 7 and 5 are 4 times apart.
        assert!(percussive > 20 && percussive < 120, "{percussive}");
        let ratio = sustained as f64 / percussive as f64;
        assert!((3.5..4.5).contains(&ratio), "{ratio}");
    }

    /// The slowest decay takes a step in 8192 samples, and the next ones half of it.
    #[test]
    fn each_decay_rate_is_twice_as_fast() {
        for rate in 4..12 {
            let mut chip = sine(Variant::Ym2413B);
            // The lowest octave adds nothing to the rates.
            set(
                &mut chip,
                &[(0x05, 0xF0 | rate), (0x07, 0xF0), (0x20, 0x11)],
            );
            samples(&mut chip, 40);
            let step = 8192 >> (rate - 1);
            let level = |chip: &Ym2413| chip.operators[3].level as i32;
            let before = level(&chip);
            samples(&mut chip, step * 50);
            let steps = level(&chip) - before;
            assert!((49..=51).contains(&steps), "{rate}: {steps}");
        }
    }

    #[test]
    fn a_second_note_starts_its_wave_again() {
        let mut chip = sine(Variant::Ym2413B);
        samples(&mut chip, 170);
        set(&mut chip, &[(0x20, 0x09)]);
        samples(&mut chip, 1);
        set(&mut chip, &[(0x20, 0x19)]);
        // The rest of the first note fades quickly, but not at once.
        assert!(peak(&mut chip, 100) > 50);
        samples(&mut chip, 600);
        assert_eq!(peak(&mut chip, 200), 255);
    }

    #[test]
    fn drums_need_rhythm_mode() {
        let play = |variant, rhythm: u8| {
            let mut chip = Ym2413::new(variant);
            set(&mut chip, &[(0x16, 0x20), (0x17, 0x50), (0x18, 0xC0)]);
            set(&mut chip, &[(0x26, 0x05), (0x27, 0x05), (0x28, 0x01)]);
            set(&mut chip, &[(0x36, 0), (0x37, 0), (0x38, 0)]);
            set(&mut chip, &[(0x0E, rhythm)]);
            let samples = samples(&mut chip, 3000);
            assert!(samples.iter().all(|s| s.melody == 0));
            samples.iter().map(|s| s.rhythm).max().unwrap()
        };
        for drum in 0..5 {
            assert_eq!(play(Variant::Ym2413B, 1 << drum), 0);
            let loudest = play(Variant::Ym2413B, 0x20 | 1 << drum);
            assert!(loudest > 200, "drum {drum}: {loudest}");
            assert_eq!(play(Variant::Ds1001, 0x20 | 1 << drum), 0);
        }
        assert_eq!(play(Variant::Ym2413B, 0x20), 0);
    }

    #[test]
    fn every_instrument_is_heard() {
        for variant in [Variant::Ym2413B, Variant::Ds1001] {
            for number in 1..16 {
                let mut chip = Ym2413::new(variant);
                let voice = number << 4;
                set(&mut chip, &[(0x11, 0x80), (0x31, voice), (0x21, 0x18)]);
                let loudest = peak(&mut chip, 20_000);
                assert!(loudest > 100, "{variant:?} {number}: {loudest}");
            }
        }
    }

    #[test]
    fn random_writes_do_not_overflow() {
        let mut chip = Ym2413::new(Variant::Ym2413);
        let mut random = 1u32;
        for _ in 0..20_000 {
            random = random.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            let [_, register, val, count] = random.to_le_bytes();
            set(&mut chip, &[(register & 0x3F, val)]);
            chip.run(count as u32 * 4, |_| {});
        }
    }
}

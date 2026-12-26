//! MOS 6581 / 8580 SID: three voices with envelopes, a filter and two
//! potentiometer inputs.
//!
//! The chip is used in the Commodore 64, 128 and CBM-II computers and on many
//! sound cards. The digital half (oscillators, noise registers, envelope
//! generators) follows the real chip clock by clock, including its quirks:
//! combined waveforms, the noise register that is destroyed by them, the
//! envelope delay bug, and the waveform and data bus levels that fade away.
//! The analog half (converters, filter, output stage) is a model of the
//! typical chip of each generation, since no two real ones sound the same.
//!
//! - call [`Sid::tick`] once per clock cycle, before the access of that cycle;
//! - access the registers with [`Sid::read`] and [`Sid::write`];
//! - feed the potentiometers with [`Sid::set_pot`];
//! - collect the sound with [`Sid::take_samples`].
//!
//! # References
//!
//! - Commodore 6581 data sheet
//! - Bob Yannes' interview on the SID's internals
//! - Test programs and chip recordings of the VICE project (`testprogs/SID`)

use crate::serde_state::big_array;
use serde::{Deserialize, Serialize};

/// Sample rate of the output
pub const SAMPLE_RATE: u32 = 44_100;

/// Chip generation
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Model {
    #[default]
    Mos6581,
    Mos8580,
}

const GATE: u8 = 0x01;
const SYNC: u8 = 0x02;
const RING: u8 = 0x04;
const TEST: u8 = 0x08;
const SAWTOOTH: u8 = 0x20;

const MSB: u32 = 0x80_0000;
const NOISE_MASK: u32 = 0x7F_FFFF;
/// Bits of the noise register that reach the waveform output, for output bits
/// 11 to 4
const NOISE_TAPS: [u8; 8] = [20, 18, 14, 11, 9, 5, 2, 0];

/// Cycles between envelope steps for the sixteen rates, less one. Decay and
/// release use the same counter and are divided further as the level falls.
const RATE_PERIODS: [u16; 16] = [
    8, 31, 62, 94, 148, 219, 266, 312, 391, 976, 1953, 3125, 3906, 11719, 19531, 31250,
];

/// Oscillator and waveform generator
#[derive(Debug, Clone, Serialize, Deserialize)]
struct Oscillator {
    accumulator: u32,
    frequency: u16,
    pulse_width: u16,
    control: u8,
    msb_rising: bool,
    /// Noise shift register, and the clock pulse on its way to it
    noise: u32,
    noise_pipe: u8,
    /// Cycles until ones spread in the register while TEST is set
    noise_reset: u32,
    /// Output of the pulse comparator, one cycle late
    pulse: u16,
    /// 12-bit waveform, and the value that OSC3 shows
    output: u16,
    osc3: u16,
    /// Triangle and sawtooth pass a latch in the 8580
    latched: u16,
    /// Cycles until the output fades when no waveform is selected
    fade: u32,
}

/// Envelope generator
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Attack,
    DecaySustain,
    Release,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
struct Envelope {
    phase: Phase,
    next_phase: Phase,
    /// Cycles until a changed gate takes effect
    phase_pipe: u8,
    gate: bool,
    attack_decay: u8,
    sustain_release: u8,

    rate_counter: u16,
    rate_period: u16,
    /// The rate counter matched in the last cycle
    rate_reset: bool,
    exponential_counter: u8,
    exponential_period: u8,
    /// Cycles until the counter steps
    exponential_pipe: u8,
    exponential_match: bool,
    envelope_pipe: u8,
    hold_zero: bool,
    counter: u8,
    /// Value that ENV3 shows
    env3: u8,
}

impl Oscillator {
    fn new() -> Self {
        Self {
            accumulator: 0x55_5555,
            frequency: 0,
            pulse_width: 0,
            control: 0,
            msb_rising: false,
            // The register shifts once when the reset ends
            noise: NOISE_MASK - 1,
            noise_pipe: 0,
            noise_reset: 0,
            pulse: 0xFFF,
            output: 0,
            osc3: 0,
            latched: 0,
            fade: 0,
        }
    }

    #[inline]
    fn clock(&mut self, model: Model) {
        if self.control & TEST != 0 {
            if self.noise_reset > 0 {
                self.noise_reset -= 1;
                if self.noise_reset == 0 {
                    self.noise |= self.noise << 1 & NOISE_MASK | 1;
                    if self.noise != NOISE_MASK {
                        self.noise_reset = match model {
                            Model::Mos6581 => 1_000,
                            Model::Mos8580 => 315_000,
                        };
                    }
                }
            }
            self.pulse = 0xFFF;
            self.msb_rising = false;
            return;
        }
        let before = self.accumulator;
        self.accumulator = (before + self.frequency as u32) & 0xFF_FFFF;
        let rising = !before & self.accumulator;
        self.msb_rising = rising & MSB != 0;
        // The noise register shifts two cycles after bit 19 has risen
        if rising & 0x08_0000 != 0 {
            self.noise_pipe = 2;
        } else if self.noise_pipe > 0 {
            self.noise_pipe -= 1;
            if self.noise_pipe == 0 {
                self.shift_noise();
            }
        }
    }

    fn shift_noise(&mut self) {
        let bit = self.noise >> 22 ^ self.noise >> 17;
        self.noise = (self.noise << 1 | bit & 1) & NOISE_MASK;
    }

    fn write_control(&mut self, val: u8, ring: bool, model: Model, mixes: &Mixes) {
        let before = self.control;
        self.control = val;
        if val & TEST != 0 && before & TEST == 0 {
            self.accumulator = 0;
            self.noise_pipe = 0;
            self.noise_reset = match model {
                Model::Mos6581 => 35_000,
                Model::Mos8580 => 2_520_000,
            };
        } else if val & TEST == 0 && before & TEST != 0 {
            // Releasing TEST completes a shift, with an inverted bit 17
            if Self::writes_back_on_release(before >> 4, val >> 4, model) {
                self.write_back();
            }
            let bit = !self.noise >> 17 & 1;
            self.noise = (self.noise << 1 | bit) & NOISE_MASK;
        }
        if val & 0xF0 != 0 {
            self.update_output(ring, model, mixes);
        } else if before & 0xF0 != 0 {
            self.fade = match model {
                Model::Mos6581 => 182_000,
                Model::Mos8580 => 4_400_000,
            };
        }
    }

    /// Whether the shift that ends with TEST takes over the output of the
    /// waveforms selected before. Observed on chips for each combination.
    fn writes_back_on_release(before: u8, after: u8, model: Model) -> bool {
        if before <= 8 {
            return false;
        }
        let swapped = matches!((before & 3, after & 3), (1, 2) | (2, 1));
        match model {
            Model::Mos6581 => before != 0xC && !swapped,
            Model::Mos8580 => before != 0xC || matches!(after, 0x9 | 0xE),
        }
    }

    /// Noise combined with other waveforms: the output pulls bits of the
    /// register low.
    fn write_back(&mut self) {
        for (i, &tap) in NOISE_TAPS.iter().enumerate() {
            if self.output >> (11 - i) & 1 == 0 {
                self.noise &= !(1 << tap);
            }
        }
    }

    fn noise_output(&self) -> u16 {
        NOISE_TAPS
            .iter()
            .fold(0, |out, &tap| out << 1 | (self.noise >> tap) as u16 & 1)
            << 4
    }

    /// Compute the waveform output. `ring` is the MSB of the voice that
    /// modulates this one.
    #[inline]
    fn update_output(&mut self, ring: bool, model: Model, mixes: &Mixes) {
        let selected = self.control >> 4;
        if selected == 0 {
            if self.fade > 0 {
                self.fade -= 1;
                if self.fade == 0 {
                    // The bits leak away one after another
                    self.output &= self.output >> 1;
                    if self.output != 0 {
                        self.fade = match model {
                            Model::Mos6581 => 1_500,
                            Model::Mos8580 => 50_000,
                        };
                    }
                }
            }
            self.osc3 = self.output;
            return;
        }
        let mut position = (self.accumulator >> 12) as u16;
        if self.control & (RING | SAWTOOTH) == RING && !ring {
            position ^= 0x800;
        }
        let pulse = if selected & 4 != 0 { self.pulse } else { 0xFFF };
        let noise = if selected & 8 != 0 {
            self.noise_output()
        } else {
            0xFFF
        };
        let shaped = match selected & 7 {
            0 | 4 => 0xFFF,
            1 => triangle(position),
            2 => position,
            _ => mixes.output(selected & 7, position),
        };
        let mut output = shaped & pulse & noise;
        if selected & 0xC == 0xC {
            // The pulse line pulls the noise bits down
            output = match model {
                Model::Mos6581 if output < 0xF00 => 0,
                Model::Mos6581 => output & output << 1 & output << 2,
                Model::Mos8580 if output < 0xFC0 => output & output << 1,
                Model::Mos8580 => 0xFC0,
            };
        }
        self.output = output;
        if selected & 3 != 0 && model == Model::Mos8580 {
            self.osc3 = self.latched & pulse & noise;
            self.latched = shaped;
        } else {
            self.osc3 = output;
        }
        // In the 6581 the output can pull the oscillator's top bit low
        if model == Model::Mos6581 && selected & 2 != 0 && selected != 2 && output & 0x800 == 0 {
            self.accumulator &= !MSB;
        }
        if selected > 8 && self.control & TEST == 0 && self.noise_pipe != 1 {
            self.write_back();
        }
        self.compare_pulse();
    }

    /// The comparator's result reaches the output one cycle later.
    #[inline]
    fn compare_pulse(&mut self) {
        self.pulse = if (self.accumulator >> 12) as u16 >= self.pulse_width {
            0xFFF
        } else {
            0
        };
    }
}

/// Triangle for the upper 12 bits of the accumulator
#[inline]
fn triangle(position: u16) -> u16 {
    let folded = if position & 0x800 != 0 {
        !position
    } else {
        position
    };
    folded << 1 & 0xFFF
}

/// Output of several waveforms that are selected at once, for each position of
/// the accumulator.
///
/// The waveform switches connect the selected generators to the same twelve
/// wires. A generator pulls a wire low more strongly than high, and the wires
/// are linked with their neighbours: triangle and sawtooth share the bits of
/// the accumulator with an offset of one, and the pulse is a single line across
/// all of them. A bit is high if the average over the wires around it, weighted
/// by distance, passes a threshold.
///
/// The parameters were fitted to recordings of OSC3 (`resid-test` in the VICE
/// project's test programs). The model gives 97 to 99.9 % of the recorded bits;
/// two chips of the same type differ as well.
#[derive(Debug, Clone, Default)]
struct Mixes {
    /// Triangle and sawtooth, pulse and triangle, pulse and sawtooth, all
    tables: [Vec<u16>; 4],
}

struct MixParameters {
    threshold: f32,
    /// How fast the influence of lower and higher bits falls with distance
    lower: f32,
    higher: f32,
    /// Pull of the pulse line
    pulse: f32,
    /// Strength of the top bit
    top: f32,
    /// Share of the triangle where the sawtooth is selected as well
    triangle: f32,
}

impl MixParameters {
    const fn new(p: [f32; 6]) -> Self {
        Self {
            threshold: p[0],
            lower: p[1],
            higher: p[2],
            pulse: p[3],
            top: p[4],
            triangle: p[5],
        }
    }

    fn output(&self, position: u16, waveform: u8) -> u16 {
        let bit = |value: u16, n: usize| (value >> n & 1) as f32;
        let value = if waveform & 2 != 0 {
            position
        } else {
            triangle(position)
        };
        let share = if waveform & 3 == 3 {
            self.triangle
        } else {
            0.0
        };
        let mut wires: [f32; 12] =
            std::array::from_fn(|n| bit(value, n) * (1.0 - share) + bit(value << 1, n) * share);
        wires[11] *= self.top;
        let mut output = 0;
        for n in 0..12 {
            let (mut sum, mut weights) = (self.pulse, 0.0);
            for (other, wire) in wires.iter().enumerate() {
                let distance = other as f32 - n as f32;
                let falloff = if distance < 0.0 {
                    self.lower
                } else {
                    self.higher
                };
                let weight = 1.0 / (1.0 + distance * distance * falloff);
                sum += wire * weight;
                weights += weight;
            }
            if value >> n & 1 != 0 && sum / weights > self.threshold {
                output |= 1 << n;
            }
        }
        output
    }
}

impl Mixes {
    const MOS_6581: [MixParameters; 4] = [
        MixParameters::new([0.8647, 0.9427, 0.507, 0.0, 0.2134, 0.8611]),
        MixParameters::new([0.6318, 0.0023, 0.018, -1.2592, 1.8569, 0.0]),
        MixParameters::new([0.5417, 0.0018, 0.0149, -2.0857, -0.2443, 0.0]),
        MixParameters::new([0.517, 0.0068, 0.4095, -4.2634, -0.0044, -0.9792]),
    ];
    const MOS_8580: [MixParameters; 4] = [
        MixParameters::new([0.9047, 3.265, 0.2437, 0.0, 0.9933, 0.5783]),
        MixParameters::new([0.7124, 0.2369, 0.0848, -0.5895, 2.144, 0.0]),
        MixParameters::new([0.6072, 0.1894, 0.1469, -1.0459, 2.1611, 0.0]),
        MixParameters::new([0.6238, 0.7669, 0.1213, -1.6979, 2.2628, 0.6901]),
    ];

    fn new(model: Model) -> Self {
        let parameters = match model {
            Model::Mos6581 => &Self::MOS_6581,
            Model::Mos8580 => &Self::MOS_8580,
        };
        Self {
            tables: std::array::from_fn(|i| {
                let waveform = [3, 5, 6, 7][i];
                (0..0x1000)
                    .map(|position| parameters[i].output(position, waveform))
                    .collect()
            }),
        }
    }

    #[inline]
    fn output(&self, waveform: u8, position: u16) -> u16 {
        let table = match waveform {
            3 => 0,
            5 => 1,
            6 => 2,
            _ => 3,
        };
        self.tables[table][position as usize & 0xFFF]
    }
}

impl Envelope {
    fn new() -> Self {
        Self {
            phase: Phase::Release,
            next_phase: Phase::Release,
            phase_pipe: 0,
            gate: false,
            attack_decay: 0,
            sustain_release: 0,
            rate_counter: 0,
            rate_period: RATE_PERIODS[0],
            rate_reset: false,
            exponential_counter: 0,
            exponential_period: 1,
            exponential_pipe: 0,
            exponential_match: false,
            envelope_pipe: 0,
            hold_zero: false,
            counter: 0xAA,
            env3: 0,
        }
    }

    fn update_rate(&mut self) {
        self.rate_period = RATE_PERIODS[match self.phase {
            Phase::Attack => self.attack_decay >> 4,
            Phase::DecaySustain => self.attack_decay & 0x0F,
            Phase::Release => self.sustain_release & 0x0F,
        } as usize];
    }

    fn write_gate(&mut self, gate: bool) {
        if gate == self.gate {
            return;
        }
        self.gate = gate;
        if gate {
            self.next_phase = Phase::Attack;
            // The attack starts at the decay rate for a cycle
            self.phase = Phase::DecaySustain;
            self.update_rate();
            self.phase_pipe = 2;
            if self.rate_reset || self.exponential_pipe == 2 {
                self.envelope_pipe = if self.exponential_period == 1 || self.exponential_pipe == 2 {
                    2
                } else {
                    4
                };
            } else if self.exponential_pipe == 1 {
                self.phase_pipe = 3;
            }
        } else {
            self.next_phase = Phase::Release;
            self.phase_pipe = if self.envelope_pipe > 0 { 3 } else { 2 };
        }
    }

    #[inline]
    fn clock(&mut self) {
        self.env3 = self.counter;
        let waiting = self.phase_pipe | self.envelope_pipe | self.exponential_pipe != 0;
        if waiting || self.exponential_match || self.rate_reset {
            self.advance_pipes();
        }

        // The rate counter wraps around at 15 bits, so a period that has been
        // passed is only met after a full round (the "ADSR delay bug").
        if self.rate_counter != self.rate_period {
            self.rate_counter += 1;
            if self.rate_counter & 0x8000 != 0 {
                self.rate_counter = 1;
            }
        } else {
            self.rate_reset = true;
        }
    }

    /// Work that is left from the last cycles
    fn advance_pipes(&mut self) {
        if self.phase_pipe > 0 {
            self.change_phase();
        }

        if self.envelope_pipe > 0 {
            self.envelope_pipe -= 1;
            if self.envelope_pipe == 0 && !self.hold_zero {
                self.step();
            }
        }
        if self.exponential_pipe > 0 {
            self.exponential_pipe -= 1;
        }
        if self.exponential_pipe == 0 && self.exponential_match {
            self.exponential_match = false;
            self.exponential_counter = 0;
            let sustain = (self.sustain_release >> 4) * 0x11;
            if self.phase == Phase::DecaySustain && self.counter != sustain
                || self.phase == Phase::Release
            {
                self.envelope_pipe = 1;
            }
        } else if self.rate_reset {
            self.rate_counter = 0;
            self.rate_reset = false;
            if self.phase == Phase::Attack {
                self.exponential_counter = 0;
                self.envelope_pipe = 2;
            } else if !self.hold_zero {
                self.exponential_counter = self.exponential_counter.wrapping_add(1);
                if self.exponential_counter == self.exponential_period {
                    self.exponential_match = true;
                    self.exponential_pipe = if self.exponential_period != 1 { 2 } else { 1 };
                }
            }
        }
    }

    /// The counter counts up or down.
    fn step(&mut self) {
        if self.phase == Phase::Attack {
            self.counter = self.counter.wrapping_add(1);
            if self.counter == 0xFF {
                self.phase = Phase::DecaySustain;
                self.update_rate();
            }
        } else {
            self.counter = self.counter.wrapping_sub(1);
        }
        self.set_exponential_period();
    }

    fn change_phase(&mut self) {
        self.phase_pipe -= 1;
        let ready = match (self.next_phase, self.phase) {
            (Phase::Attack, _) | (Phase::Release, Phase::Attack) => self.phase_pipe == 0,
            (Phase::Release, Phase::DecaySustain) => self.phase_pipe == 1,
            _ => false,
        };
        if ready {
            self.phase = self.next_phase;
            self.update_rate();
            if self.phase == Phase::Attack {
                self.hold_zero = false;
            }
        }
    }

    /// Decay and release slow down as the level falls.
    fn set_exponential_period(&mut self) {
        self.exponential_period = match self.counter {
            0xFF => 1,
            0x5D => 2,
            0x36 => 4,
            0x1A => 8,
            0x0E => 16,
            0x06 => 30,
            0x00 => {
                // The counter stops until the next attack
                self.hold_zero = true;
                1
            }
            _ => return,
        };
    }
}

/// Output levels of an R-2R ladder. The 6581's resistors are not exactly in
/// the ratio 1:2, and its ladder lacks the termination, so its steps are
/// uneven and some even go down.
fn ladder(bits: u32, ratio: f64, terminated: bool) -> Vec<f32> {
    // Voltage that each bit alone causes at the output
    let contribution: Vec<f64> = (0..bits)
        .map(|set| {
            // Thevenin equivalent from the lowest bit upwards
            let (mut voltage, mut resistance) = if terminated {
                (0.0, ratio)
            } else {
                (0.0, f64::INFINITY)
            };
            for bit in 0..bits {
                let source = (bit == set) as u32 as f64;
                if resistance.is_infinite() {
                    voltage = source;
                    resistance = ratio;
                } else {
                    let total = resistance + ratio;
                    voltage = (voltage * ratio + source * resistance) / total;
                    resistance = resistance * ratio / total;
                }
                if bit + 1 < bits {
                    resistance += 1.0;
                }
            }
            voltage
        })
        .collect();
    let level = |value: u32| -> f64 {
        (0..bits)
            .filter(|bit| value >> bit & 1 != 0)
            .map(|bit| contribution[bit as usize])
            .sum()
    };
    let full = level((1 << bits) - 1);
    (0..1u32 << bits)
        .map(|v| (level(v) / full) as f32)
        .collect()
}

/// Tables that depend on the chip model and clock only
#[derive(Debug, Clone, Default)]
struct Tables {
    mixes: Mixes,
    wave: Vec<f32>,
    envelope: Vec<f32>,
    /// Filter coefficient for every cutoff value
    cutoff: Vec<f32>,
    /// Decimation filter
    kernel: Vec<f32>,
}

impl Tables {
    fn new(model: Model, clock: f64) -> Self {
        let (ratio, terminated) = match model {
            Model::Mos6581 => (2.2, false),
            Model::Mos8580 => (2.0, true),
        };
        let cutoff = match model {
            Model::Mos6581 => {
                let dac = ladder(11, ratio, terminated);
                dac.iter()
                    .map(|&level| {
                        // The FET resistors conduct a little even when closed
                        // and saturate in the upper half
                        let x = level as f64;
                        let hz = 220.0 + 17_800.0 / (1.0 + (-(x - 0.62) * 11.0).exp());
                        Self::coefficient(hz, clock)
                    })
                    .collect()
            }
            Model::Mos8580 => (0..2048)
                .map(|v| Self::coefficient(12_500.0 * v as f64 / 2047.0 + 5.0, clock))
                .collect(),
        };
        Self {
            mixes: Mixes::new(model),
            wave: ladder(12, ratio, terminated),
            envelope: ladder(8, ratio, terminated),
            cutoff,
            kernel: Self::kernel(clock),
        }
    }

    fn coefficient(hz: f64, clock: f64) -> f32 {
        (2.0 * std::f64::consts::PI * hz / clock) as f32
    }

    /// Windowed sinc low pass at 18 kHz
    fn kernel(clock: f64) -> Vec<f32> {
        let half = (KERNEL / 2) as f64;
        let cutoff = 18_000.0 / clock;
        let taps: Vec<f64> = (0..KERNEL)
            .map(|i| {
                let x = i as f64 - half + 0.5;
                let t = 2.0 * std::f64::consts::PI * cutoff * x;
                let window = 0.42
                    + 0.5 * (std::f64::consts::PI * x / half).cos()
                    + 0.08 * (2.0 * std::f64::consts::PI * x / half).cos();
                t.sin() / t * window
            })
            .collect();
        let sum: f64 = taps.iter().sum();
        taps.iter().map(|t| (t / sum) as f32).collect()
    }
}

/// Length of the decimation filter in clock cycles
const KERNEL: usize = 256;
/// Added to signals that would fade to numbers so small that they are slow to
/// compute with
const INAUDIBLE: f32 = 1e-20;

/// What the filter and volume registers mean
#[derive(Debug, Clone, Default)]
struct Mixer {
    wave_zero: f32,
    voice_offset: f32,
    mixer_offset: f32,
    damping: f32,
    /// Way of every voice: 0 or 1
    filtered: [f32; 3],
    /// The external input goes through the filter (1) or past it (0)
    external_filtered: f32,
    direct: [f32; 3],
    cutoff: f32,
    low: f32,
    band: f32,
    high: f32,
    volume: f32,
}

/// Samples kept if nobody collects them
const MAX_SAMPLES: usize = SAMPLE_RATE as usize / 2;
const POT_PERIOD: u16 = 512;

/// SID chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Sid {
    model: Model,
    clock: u32,
    oscillators: [Oscillator; 3],
    envelopes: [Envelope; 3],
    #[serde(with = "big_array")]
    regs: [u8; 32],

    /// Last byte on the data bus, and cycles until it has faded away
    bus: u8,
    bus_ttl: u32,

    pot_input: [u8; 2],
    pots: [u8; 2],
    pot_counter: u16,
    /// Results of the measurement that is going on
    #[serde(default)]
    pot_results: [Option<u8>; 2],
    /// Level at the audio input
    #[serde(default)]
    external: f32,

    // Filter state
    low: f32,
    band: f32,
    // Output stage state
    ext_low: f32,
    ext_high: f32,

    #[serde(skip)]
    mixer: Mixer,
    #[serde(skip)]
    tables: Tables,
    // Not in states of version 0.0.44 and older
    #[serde(default)]
    history: History,
    sample_phase: u32,
    #[serde(default)]
    samples: Vec<i16>,
}

/// The last [`KERNEL`] levels, for the conversion to the output rate. States have
/// them from the oldest to the newest.
#[derive(Debug, Clone, Serialize, Deserialize)]
#[serde(from = "Vec<f32>", into = "Vec<f32>")]
struct History {
    /// Every level is there twice, so that they are always in one piece
    levels: Vec<f32>,
    /// Place of the oldest level
    position: usize,
}

impl Default for History {
    fn default() -> Self {
        Self {
            levels: vec![0.0; 2 * KERNEL],
            position: 0,
        }
    }
}

impl History {
    #[inline]
    fn push(&mut self, level: f32) {
        self.levels[self.position] = level;
        self.levels[self.position + KERNEL] = level;
        self.position = (self.position + 1) % KERNEL;
    }

    #[inline]
    fn window(&self) -> &[f32] {
        &self.levels[self.position..self.position + KERNEL]
    }
}

impl From<Vec<f32>> for History {
    fn from(levels: Vec<f32>) -> Self {
        let mut history = Self::default();
        for level in levels {
            history.push(level);
        }
        history
    }
}

impl From<History> for Vec<f32> {
    fn from(history: History) -> Self {
        history.window().to_vec()
    }
}

impl Sid {
    /// `clock` is the chip's clock frequency in Hz.
    pub fn new(model: Model, clock: u32) -> Self {
        let mut sid = Self {
            model,
            clock,
            oscillators: std::array::from_fn(|_| Oscillator::new()),
            envelopes: std::array::from_fn(|_| Envelope::new()),
            regs: [0; 32],
            bus: 0,
            bus_ttl: 0,
            pot_input: [0xFF; 2],
            pots: [0xFF; 2],
            pot_counter: 0,
            pot_results: [None; 2],
            external: 0.0,
            low: 0.0,
            band: 0.0,
            ext_low: 0.0,
            ext_high: 0.0,
            mixer: Mixer::default(),
            tables: Tables::default(),
            history: History::default(),
            sample_phase: 0,
            samples: Vec::new(),
        };
        sid.restore();
        sid
    }

    /// Rebuild what save states leave out.
    pub fn restore(&mut self) {
        self.tables = Tables::new(self.model, self.clock as f64);
        self.update_mixer();
    }

    pub fn model(&self) -> Model {
        self.model
    }

    /// The RES pin. The oscillators keep their values.
    pub fn reset(&mut self) {
        for reg in 0..=0x18 {
            self.write(reg, 0);
        }
        for envelope in &mut self.envelopes {
            *envelope = Envelope::new();
        }
        self.bus = 0;
        self.bus_ttl = 0;
        self.samples.clear();
        self.update_mixer();
    }

    /// Position of a potentiometer (0 X, 1 Y)
    pub fn set_pot(&mut self, pot: usize, val: u8) {
        self.pot_input[pot & 1] = val;
    }

    /// Level at the audio input EXT IN, which is mixed with the voices. A voice
    /// at full volume goes from -0.5 to 0.5.
    pub fn set_external_input(&mut self, level: f32) {
        self.external = level;
    }

    /// One clock cycle.
    #[inline]
    pub fn tick(&mut self) {
        for envelope in &mut self.envelopes {
            envelope.clock();
        }
        for oscillator in &mut self.oscillators {
            oscillator.clock(self.model);
        }
        self.synchronize();
        for n in 0..3 {
            let ring = self.ring_source(n);
            self.oscillators[n].update_output(ring, self.model, &self.tables.mixes);
        }

        if self.bus_ttl > 0 {
            self.bus_ttl -= 1;
            if self.bus_ttl == 0 {
                self.bus = 0;
            }
        }
        self.pot_counter += 1;
        if self.pot_counter > POT_PERIOD / 2 {
            self.measure_pots();
        }

        let level = self.mix();
        self.output(level);
    }

    /// The capacitors at the inputs are discharged for 256 cycles. Then they
    /// charge through the potentiometers, and the counter tells how long it
    /// takes. An input that is connected to another potentiometer meanwhile
    /// gives something in between.
    fn measure_pots(&mut self) {
        let time = (self.pot_counter - 1 - POT_PERIOD / 2) as u8;
        for (result, input) in self.pot_results.iter_mut().zip(self.pot_input) {
            if result.is_none() && input <= time {
                *result = Some(time);
            }
        }
        if self.pot_counter == POT_PERIOD {
            self.pot_counter = 0;
            self.pots = self.pot_results.map(|result| result.unwrap_or(0xFF));
            self.pot_results = [None; 2];
        }
    }

    /// Top bit of the voice that modulates voice `n`
    #[inline]
    fn ring_source(&self, n: usize) -> bool {
        self.oscillators[(n + 2) % 3].accumulator & MSB != 0
    }

    /// Hard sync: a voice restarts when the one before it wraps around, unless
    /// that one is itself restarted in the same cycle.
    #[inline]
    fn synchronize(&mut self) {
        let rising: [bool; 3] = std::array::from_fn(|n| self.oscillators[n].msb_rising);
        if rising == [false; 3] {
            return;
        }
        let sync: [bool; 3] = std::array::from_fn(|n| self.oscillators[n].control & SYNC != 0);
        for n in 0..3 {
            let (target, source) = ((n + 1) % 3, (n + 2) % 3);
            if rising[n] && sync[target] && !(sync[n] && rising[source]) {
                self.oscillators[target].accumulator = 0;
            }
        }
    }

    /// Voices, filter and volume
    #[inline]
    fn mix(&mut self) -> f32 {
        let mixer = &self.mixer;
        let mut filtered = self.external * mixer.external_filtered;
        let mut direct = self.external * (1.0 - mixer.external_filtered);
        for n in 0..3 {
            let wave = self.tables.wave[self.oscillators[n].output as usize & 0xFFF];
            let envelope = self.tables.envelope[self.envelopes[n].counter as usize];
            let level = (wave - mixer.wave_zero) * envelope + mixer.voice_offset;
            filtered += level * mixer.filtered[n];
            direct += level * mixer.direct[n];
        }

        // Inverting integrators clip softly in the 6581
        let band = match self.model {
            Model::Mos6581 => soft_clip(self.band),
            Model::Mos8580 => self.band,
        };
        let high = filtered + INAUDIBLE - self.low - mixer.damping * band;
        self.band += mixer.cutoff * high;
        self.low += mixer.cutoff * self.band;

        let out = direct
            + self.low * mixer.low
            + self.band * mixer.band
            + high * mixer.high
            + mixer.mixer_offset;
        out * mixer.volume + INAUDIBLE
    }

    /// Take over the filter and volume registers.
    fn update_mixer(&mut self) {
        let (routing, mode) = (self.regs[0x17], self.regs[0x18]);
        let cutoff = (self.regs[0x15] as usize & 7) | (self.regs[0x16] as usize) << 3;
        let resonance = (routing >> 4) as f32 / 15.0;
        // The 6581's converters and mixer have large offsets
        let (wave_zero, voice_offset, mixer_offset, damping) = match self.model {
            Model::Mos6581 => (0.22, 0.1, 0.35, 1.41 - 0.85 * resonance),
            Model::Mos8580 => (0.5, 0.0, 0.02, 1.41 - 1.18 * resonance),
        };
        let gain = |on: bool| on as u8 as f32;
        self.mixer = Mixer {
            wave_zero,
            voice_offset,
            mixer_offset,
            damping,
            filtered: std::array::from_fn(|n| gain(routing >> n & 1 != 0)),
            external_filtered: gain(routing & 8 != 0),
            direct: std::array::from_fn(|n| {
                let silent = n == 2 && mode & 0x80 != 0;
                gain(routing >> n & 1 == 0 && !silent)
            }),
            cutoff: self.tables.cutoff[cutoff],
            low: gain(mode & 0x10 != 0),
            band: gain(mode & 0x20 != 0),
            high: gain(mode & 0x40 != 0),
            volume: (mode & 0x0F) as f32 / 15.0,
        };
    }

    /// RC filters on the board (16 kHz low pass, 1.6 Hz high pass), and
    /// conversion to the output rate
    #[inline]
    fn output(&mut self, level: f32) {
        self.ext_low += (level - self.ext_low) * 0.1;
        self.ext_high += (self.ext_low - self.ext_high) * 0.000_01;
        let value = self.ext_low - self.ext_high;

        self.history.push(value);

        self.sample_phase += SAMPLE_RATE;
        if self.sample_phase >= self.clock {
            self.sample_phase -= self.clock;
            let sum: f32 = self
                .history
                .window()
                .iter()
                .zip(&self.tables.kernel)
                .map(|(a, b)| a * b)
                .sum();
            if self.samples.len() < MAX_SAMPLES {
                self.samples
                    .push((sum * 11_000.0).clamp(-32_768.0, 32_767.0) as i16);
            }
        }
    }

    /// Collect up to `count` mono samples; missing ones are not made up.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        let count = count.min(self.samples.len());
        self.samples.drain(..count).collect()
    }

    // --- Registers ---

    fn drive_bus(&mut self, val: u8) {
        self.bus = val;
        self.bus_ttl = match self.model {
            Model::Mos6581 => 0x1D00,
            Model::Mos8580 => 0xA_2000,
        };
    }

    pub fn read(&mut self, reg: u8) -> u8 {
        let val = self.peek(reg);
        if matches!(reg & 0x1F, 0x19..=0x1C) {
            self.drive_bus(val);
        }
        val
    }

    /// Read a register without side effects.
    pub fn peek(&self, reg: u8) -> u8 {
        match reg & 0x1F {
            0x19 => self.pots[0],
            0x1A => self.pots[1],
            0x1B => (self.oscillators[2].osc3 >> 4) as u8,
            0x1C => self.envelopes[2].env3,
            // Write-only registers show what was last on the bus
            _ => self.bus,
        }
    }

    pub fn write(&mut self, reg: u8, val: u8) {
        let reg = reg & 0x1F;
        self.drive_bus(val);
        if reg > 0x18 {
            return;
        }
        self.regs[reg as usize] = val;
        if reg > 0x14 {
            self.update_mixer();
            return;
        }
        let (voice, offset) = (reg as usize / 7, reg % 7);
        let ring = self.ring_source(voice);
        let oscillator = &mut self.oscillators[voice];
        let envelope = &mut self.envelopes[voice];
        match offset {
            0 => oscillator.frequency = oscillator.frequency & 0xFF00 | val as u16,
            1 => oscillator.frequency = oscillator.frequency & 0x00FF | (val as u16) << 8,
            2 => {
                oscillator.pulse_width = oscillator.pulse_width & 0x0F00 | val as u16;
                oscillator.compare_pulse();
            }
            3 => {
                oscillator.pulse_width = oscillator.pulse_width & 0x00FF | (val as u16 & 0x0F) << 8;
                oscillator.compare_pulse();
            }
            4 => {
                oscillator.write_control(val, ring, self.model, &self.tables.mixes);
                envelope.write_gate(val & GATE != 0);
            }
            5 => {
                envelope.attack_decay = val;
                envelope.update_rate();
            }
            _ => {
                envelope.sustain_release = val;
                envelope.update_rate();
            }
        }
    }

    /// Registers as last written, with the four readable ones, for debuggers
    pub fn registers(&self) -> [u8; 32] {
        let mut regs = self.regs;
        for reg in 0x19..=0x1C {
            regs[reg as usize] = self.peek(reg);
        }
        regs
    }
}

/// Smooth saturation around the working range of the 6581's filter
#[inline]
fn soft_clip(x: f32) -> f32 {
    x / (1.0 + x.abs() * 0.15)
}

#[cfg(test)]
mod tests {
    use super::*;

    const CLOCK: u32 = 985_248;

    fn ticks(sid: &mut Sid, count: u32) {
        for _ in 0..count {
            sid.tick();
        }
    }

    /// Cycles until ENV3 has a value
    fn cycles_until(sid: &mut Sid, value: u8) -> u32 {
        (1..2_000_000)
            .find(|_| {
                sid.tick();
                sid.peek(0x1C) == value
            })
            .unwrap()
    }

    #[test]
    fn envelope_has_the_times_of_the_data_sheet() {
        for model in [Model::Mos6581, Model::Mos8580] {
            let mut sid = Sid::new(model, CLOCK);
            ticks(&mut sid, 50_000); // the envelopes power up at $AA
            sid.write(0x13, 0x80); // attack 100 ms, decay 6 ms
            sid.write(0x14, 0x80); // sustain level 8, release 6 ms
            sid.write(0x12, 0x01);
            let attack = cycles_until(&mut sid, 0xFF) as f32 / CLOCK as f32;
            assert!((0.09..0.11).contains(&attack), "{attack} s");
            cycles_until(&mut sid, 0x88);
            ticks(&mut sid, 100_000);
            assert_eq!(sid.peek(0x1C), 0x88);
            sid.write(0x12, 0x00);
            let release = cycles_until(&mut sid, 0) as f32 / CLOCK as f32;
            assert!((0.004..0.008).contains(&release), "{release} s");
        }
    }

    #[test]
    fn oscillator_3_can_be_read() {
        let mut sid = Sid::new(Model::Mos8580, CLOCK);
        sid.write(0x0F, 0x10); // 4096 per cycle: the top byte moves every 16
        sid.write(0x12, 0x20);
        ticks(&mut sid, 100);
        let start = sid.peek(0x1B);
        ticks(&mut sid, 160);
        assert_eq!(sid.peek(0x1B).wrapping_sub(start), 10);
        // The test bit holds it at zero
        sid.write(0x12, 0x28);
        ticks(&mut sid, 10);
        assert_eq!(sid.peek(0x1B), 0);
    }

    #[test]
    fn filter_removes_what_it_should() {
        let level = |mode: u8| {
            let mut sid = Sid::new(Model::Mos8580, CLOCK);
            sid.write(0x01, 0x80); // about 1.9 kHz
            sid.write(0x06, 0xF0);
            sid.write(0x04, 0x11);
            sid.write(0x16, 0x04); // a low cutoff frequency
            sid.write(0x17, 0x01);
            sid.write(0x18, mode | 0x0F);
            ticks(&mut sid, CLOCK / 5);
            sid.take_samples(usize::MAX);
            ticks(&mut sid, CLOCK / 10);
            let samples = sid.take_samples(usize::MAX);
            samples.iter().max().unwrap() - samples.iter().min().unwrap()
        };
        let (low_pass, high_pass) = (level(0x10), level(0x40));
        assert!(low_pass * 5 < high_pass, "{low_pass}, {high_pass}");
    }

    #[test]
    fn external_input_is_mixed_and_filtered() {
        // Loudness of a square wave of 4 kHz at the input
        let loudness = |routing: u8, mode: u8| {
            let mut sid = Sid::new(Model::Mos8580, 985_248);
            sid.write(0x17, routing);
            sid.write(0x18, mode);
            for cycle in 0..40_000u32 {
                let high = cycle / 123 % 2 == 0;
                sid.set_external_input(if high { 0.5 } else { -0.5 });
                sid.tick();
            }
            let samples = sid.take_samples(usize::MAX);
            let heard = &samples[samples.len() / 2..];
            heard.iter().map(|&s| (s as i32).abs()).sum::<i32>() / heard.len() as i32
        };
        let direct = loudness(0x00, 0x0F);
        assert!(direct > 2000, "{direct}");
        let silent = loudness(0x00, 0x00);
        assert!(silent < 100, "volume 0: {silent}");
        // The low-pass filter at its lowest frequency
        let filtered = loudness(0x08, 0x1F);
        assert!(filtered < direct / 10, "{filtered} of {direct}");
        let voices_filtered = loudness(0x07, 0x1F);
        assert!(voices_filtered.abs_diff(direct) < 20, "{voices_filtered}");
    }
}

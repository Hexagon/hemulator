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
const TRIANGLE: u8 = 0x10;
const SAWTOOTH: u8 = 0x20;
const PULSE: u8 = 0x40;
const NOISE: u8 = 0x80;

const MSB: u32 = 0x80_0000;
const NOISE_MASK: u32 = 0x7F_FFFF;
/// Bits of the noise register that reach the waveform output, for output bits
/// 11 to 4
const NOISE_TAPS: [u8; 8] = [20, 18, 14, 11, 9, 5, 2, 0];

/// Cycles between envelope steps for the sixteen attack rates. Decay and
/// release use the same counter and are three times slower.
const RATE_PERIODS: [u16; 16] = [
    9, 32, 63, 95, 149, 220, 267, 313, 392, 977, 1954, 3126, 3907, 11720, 19532, 31251,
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
    /// Cycles until the register is filled with ones while TEST is set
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
    new_period: u8,
    /// Cycles until the counter steps
    exponential_pipe: u8,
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
            noise: NOISE_MASK,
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
    fn clock(&mut self) {
        if self.control & TEST != 0 {
            if self.noise_reset > 0 {
                self.noise_reset -= 1;
                if self.noise_reset == 0 {
                    self.noise = NOISE_MASK;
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
        let bit = (self.noise >> 22 | (self.control & TEST != 0) as u32) ^ self.noise >> 17;
        self.noise = (self.noise << 1 | bit & 1) & NOISE_MASK;
    }

    fn write_control(&mut self, val: u8, model: Model) {
        let before = self.control;
        self.control = val;
        if val & TEST != 0 && before & TEST == 0 {
            self.accumulator = 0;
            self.noise_pipe = 0;
            self.noise_reset = match model {
                Model::Mos6581 => 50_000,
                Model::Mos8580 => 986_000,
            };
        } else if val & TEST == 0 && before & TEST != 0 {
            // Releasing TEST completes a shift, with an inverted bit 17
            self.write_back(before, model);
            let bit = !self.noise >> 17 & 1;
            self.noise = (self.noise << 1 | bit) & NOISE_MASK;
        }
        if val & 0xF0 == 0 && before & 0xF0 != 0 {
            self.fade = match model {
                Model::Mos6581 => 54_000,
                Model::Mos8580 => 800_000,
            };
        }
    }

    /// Noise combined with other waveforms: the output pulls bits of the
    /// register low while it shifts.
    fn write_back(&mut self, control: u8, _model: Model) {
        if control & 0xF0 <= NOISE {
            return;
        }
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
    fn update_output(&mut self, ring: bool, model: Model) {
        let selected = self.control >> 4;
        if selected == 0 {
            if self.fade > 0 {
                self.fade -= 1;
                if self.fade == 0 {
                    // The bits leak away one after another
                    self.output &= self.output >> 1;
                    if self.output != 0 {
                        self.fade = 1500;
                    }
                }
            }
            self.osc3 = self.output;
            return;
        }
        let saw = (self.accumulator >> 12) as u16;
        let invert = (self.accumulator & MSB != 0)
            ^ (self.control & (RING | SAWTOOTH) == RING && ring);
        let triangle = ((if invert {
            !self.accumulator
        } else {
            self.accumulator
        }) >> 11) as u16
            & 0xFFF;

        let shaped = match selected & 3 {
            0 => 0xFFF,
            1 => triangle,
            2 => saw,
            _ => combine(saw, Mix::TriangleSaw, model),
        };
        let shaped = if selected & 4 != 0 {
            let mixed = match selected & 3 {
                0 => 0xFFF,
                1 => combine(triangle, Mix::PulseTriangle, model),
                2 => combine(saw, Mix::PulseSaw, model),
                _ => combine(saw, Mix::PulseTriangleSaw, model),
            };
            mixed & self.pulse
        } else {
            shaped
        };
        let digital = if selected & 8 != 0 {
            let noise = self.noise_output();
            if selected == 8 {
                noise
            } else {
                shaped & noise
            }
        } else {
            shaped
        };

        if selected & 3 != 0 && model == Model::Mos8580 {
            self.osc3 = self.latched & if selected & 4 != 0 { self.pulse } else { 0xFFF };
            self.latched = digital;
        } else {
            self.osc3 = digital;
        }
        self.output = digital;
        // In the 6581 the output can pull the oscillator's top bit low
        if model == Model::Mos6581 && selected & 2 != 0 && selected & !2 != 0 && digital & 0x800 == 0
        {
            self.accumulator &= !MSB;
        }
        if selected > 8 && self.control & TEST == 0 && self.noise_pipe != 1 {
            self.write_back(self.control, model);
        }
        self.pulse = if self.control & TEST != 0
            || (self.accumulator >> 12) as u16 >= self.pulse_width
        {
            0xFFF
        } else {
            0
        };
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Mix {
    TriangleSaw,
    PulseTriangle,
    PulseSaw,
    PulseTriangleSaw,
}

/// Several waveforms selected at once are connected to the same wires, and
/// bits that are low pull their neighbours down.
fn combine(wave: u16, mix: Mix, model: Model) -> u16 {
    let _ = (mix, model);
    match mix {
        Mix::TriangleSaw => wave & wave << 1,
        _ => wave & wave << 1 & wave >> 1,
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
            new_period: 0,
            exponential_pipe: 0,
            envelope_pipe: 0,
            hold_zero: true,
            counter: 0,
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
                self.envelope_pipe = if self.exponential_period == 1
                    || self.exponential_pipe == 2
                {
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

        if self.new_period != 0 {
            self.exponential_period = self.new_period;
            self.new_period = 0;
        }
        if self.phase_pipe > 0 {
            self.change_phase();
        }

        if self.envelope_pipe > 0 {
            self.envelope_pipe -= 1;
            if self.envelope_pipe == 0 && !self.hold_zero {
                match self.phase {
                    Phase::Attack => {
                        self.counter = self.counter.wrapping_add(1);
                        if self.counter == 0xFF {
                            self.next_phase = Phase::DecaySustain;
                            self.phase_pipe = 3;
                        }
                    }
                    Phase::DecaySustain | Phase::Release => {
                        self.counter = self.counter.wrapping_sub(1);
                        if self.counter == 0 {
                            self.hold_zero = true;
                        }
                    }
                }
                self.set_exponential_period();
            }
        } else if self.exponential_pipe > 0 {
            self.exponential_pipe -= 1;
            if self.exponential_pipe == 0 {
                self.exponential_counter = 0;
                let sustain = (self.sustain_release >> 4) * 0x11;
                if self.phase == Phase::DecaySustain && self.counter != sustain
                    || self.phase == Phase::Release
                {
                    self.envelope_pipe = 1;
                }
            }
        } else if self.rate_reset {
            self.rate_counter = 0;
            self.rate_reset = false;
            if self.phase == Phase::Attack {
                self.exponential_counter = 0;
                self.envelope_pipe = 2;
            } else if !self.hold_zero {
                self.exponential_counter += 1;
                if self.exponential_counter == self.exponential_period {
                    self.exponential_pipe = if self.exponential_period != 1 { 2 } else { 1 };
                }
            }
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

    fn change_phase(&mut self) {
        self.phase_pipe -= 1;
        match self.next_phase {
            Phase::Attack => {
                if self.phase_pipe == 1 {
                    self.rate_period = RATE_PERIODS[(self.attack_decay & 0x0F) as usize];
                } else if self.phase_pipe == 0 {
                    self.phase = Phase::Attack;
                    self.update_rate();
                    self.hold_zero = false;
                }
            }
            Phase::DecaySustain => {
                if self.phase_pipe == 0 {
                    self.phase = Phase::DecaySustain;
                    self.update_rate();
                }
            }
            Phase::Release => {
                if (self.phase == Phase::Attack && self.phase_pipe == 0)
                    || (self.phase == Phase::DecaySustain && self.phase_pipe == 1)
                {
                    self.phase = Phase::Release;
                    self.update_rate();
                }
            }
        }
    }

    /// Decay and release slow down as the level falls.
    fn set_exponential_period(&mut self) {
        self.new_period = match self.counter {
            0xFF => 1,
            0x5D => 2,
            0x36 => 4,
            0x1A => 8,
            0x0E => 16,
            0x06 => 30,
            0x00 => 1,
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
    (0..1u32 << bits).map(|v| (level(v) / full) as f32).collect()
}

/// Tables that depend on the chip model only
#[derive(Debug, Clone, Default)]
struct Analog {
    wave: Vec<f32>,
    envelope: Vec<f32>,
    /// Filter coefficient for every cutoff value
    cutoff: Vec<f32>,
    /// Decimation filter
    kernel: Vec<f32>,
}

impl Analog {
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

    // Filter state
    low: f32,
    band: f32,
    // Output stage state
    ext_low: f32,
    ext_high: f32,

    #[serde(skip)]
    analog: Analog,
    #[serde(skip)]
    history: Vec<f32>,
    #[serde(skip)]
    position: usize,
    sample_phase: u32,
    #[serde(skip)]
    samples: Vec<i16>,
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
            low: 0.0,
            band: 0.0,
            ext_low: 0.0,
            ext_high: 0.0,
            analog: Analog::default(),
            history: Vec::new(),
            position: 0,
            sample_phase: 0,
            samples: Vec::new(),
        };
        sid.restore();
        sid
    }

    /// Rebuild what save states leave out.
    pub fn restore(&mut self) {
        self.analog = Analog::new(self.model, self.clock as f64);
        self.history = vec![0.0; 2 * KERNEL];
        self.position = 0;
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
    }

    /// Position of a potentiometer (0 X, 1 Y)
    pub fn set_pot(&mut self, pot: usize, val: u8) {
        self.pot_input[pot & 1] = val;
    }

    /// One clock cycle.
    #[inline]
    pub fn tick(&mut self) {
        for envelope in &mut self.envelopes {
            envelope.clock();
        }
        for oscillator in &mut self.oscillators {
            oscillator.clock();
        }
        self.synchronize();
        for n in 0..3 {
            let ring = self.oscillators[(n + 2) % 3].accumulator & MSB != 0;
            self.oscillators[n].update_output(ring, self.model);
        }

        if self.bus_ttl > 0 {
            self.bus_ttl -= 1;
            if self.bus_ttl == 0 {
                self.bus = 0;
            }
        }
        self.pot_counter += 1;
        if self.pot_counter == POT_PERIOD {
            self.pot_counter = 0;
            self.pots = self.pot_input;
        }

        let level = self.mix();
        self.output(level);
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
        let routing = self.regs[0x17];
        let mode = self.regs[0x18];
        // The 6581's converters and mixer have large offsets
        let (wave_zero, voice_offset, mixer_offset) = match self.model {
            Model::Mos6581 => (0.22, 0.5, 0.35),
            Model::Mos8580 => (0.5, 0.0, 0.02),
        };
        let (mut filtered, mut direct) = (0.0f32, 0.0f32);
        for n in 0..3 {
            let wave = self.analog.wave[self.oscillators[n].output as usize];
            let envelope = self.analog.envelope[self.envelopes[n].counter as usize];
            let level = (wave - wave_zero) * envelope + voice_offset * 0.2;
            if routing >> n & 1 != 0 {
                filtered += level;
            } else if n != 2 || mode & 0x80 == 0 {
                direct += level;
            }
        }

        let cutoff = (self.regs[0x15] as usize & 7) | (self.regs[0x16] as usize) << 3;
        let w = self.analog.cutoff[cutoff];
        let resonance = (routing >> 4) as f32;
        let damping = match self.model {
            Model::Mos6581 => 1.41 - 0.85 * resonance / 15.0,
            Model::Mos8580 => 1.41 - 1.18 * resonance / 15.0,
        };
        // Inverting integrators clip softly in the 6581
        let band = match self.model {
            Model::Mos6581 => soft_clip(self.band),
            Model::Mos8580 => self.band,
        };
        let high = filtered - self.low - damping * band;
        self.band += w * high;
        self.low += w * self.band;

        let mut out = direct;
        if mode & 0x10 != 0 {
            out += self.low;
        }
        if mode & 0x20 != 0 {
            out += self.band;
        }
        if mode & 0x40 != 0 {
            out += high;
        }
        (out + mixer_offset) * (mode & 0x0F) as f32 / 15.0
    }

    /// RC filters on the board (16 kHz low pass, 1.6 Hz high pass), and
    /// conversion to the output rate
    #[inline]
    fn output(&mut self, level: f32) {
        self.ext_low += (level - self.ext_low) * 0.1;
        self.ext_high += (self.ext_low - self.ext_high) * 0.000_01;
        let value = self.ext_low - self.ext_high;

        self.history[self.position] = value;
        self.history[self.position + KERNEL] = value;
        self.position = (self.position + 1) % KERNEL;

        self.sample_phase += SAMPLE_RATE;
        if self.sample_phase >= self.clock {
            self.sample_phase -= self.clock;
            let window = &self.history[self.position..self.position + KERNEL];
            let sum: f32 = window
                .iter()
                .zip(&self.analog.kernel)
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
            return;
        }
        let (voice, offset) = (reg as usize / 7, reg % 7);
        let oscillator = &mut self.oscillators[voice];
        let envelope = &mut self.envelopes[voice];
        match offset {
            0 => oscillator.frequency = oscillator.frequency & 0xFF00 | val as u16,
            1 => oscillator.frequency = oscillator.frequency & 0x00FF | (val as u16) << 8,
            2 => oscillator.pulse_width = oscillator.pulse_width & 0x0F00 | val as u16,
            3 => {
                oscillator.pulse_width =
                    oscillator.pulse_width & 0x00FF | (val as u16 & 0x0F) << 8
            }
            4 => {
                oscillator.write_control(val, self.model);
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

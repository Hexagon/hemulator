//! Yamaha YMF292-F, the Saturn Custom Sound Processor (SCSP)
//!
//! 32 slots that play samples from the sound memory (or noise), with envelopes,
//! two low-frequency oscillators and frequency modulation of each other, a DSP
//! for effects, three timers and an interrupt controller for the sound CPU.
//!
//! The chip owns the sound memory. Call [`Scsp::run_sample`] 44 100 times per
//! second, and [`Scsp::interrupt_level`] for the lines to the sound CPU.
//!
//! # Not modelled
//! - Slots are computed all at once for a sample, not one after the other while
//!   the CPU runs.
//! - MIDI output only accepts bytes.
//!
//! # References
//! - Saturn Custom Sound Processor User's Manual (Sega, ST-077)
//! - MAME `scsp.cpp` and `scspdsp.cpp` (register behavior, times, DSP formats)

use crate::serde_state::{big_array, blob};
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::sync::LazyLock;

pub const RAM_SIZE: usize = 0x8_0000;
/// Samples per second
pub const SAMPLE_RATE: u32 = 44_100;

const SLOTS: usize = 32;
/// Fraction bits of a position in the sample
const POSITION_SHIFT: u32 = 14;
/// Fraction bits of an attenuation
const EG_SHIFT: u32 = 16;
/// Attenuation at which a slot is silent, in steps of 3/32 dB
const EG_MAX: u32 = 0x3FF;
/// Attenuation when a note starts
const EG_START: u32 = 0x280;

/// Interrupts, as bits of SCIPD and MCIPD
pub mod interrupt {
    pub const MIDI_IN: u16 = 1 << 3;
    pub const DMA_END: u16 = 1 << 4;
    pub const CPU: u16 = 1 << 5;
    pub const TIMER_A: u16 = 1 << 6;
    pub const SAMPLE: u16 = 1 << 10;
}

/// Factors for attenuations in steps of 3/32 dB, with 15 fraction bits
static GAIN: LazyLock<Vec<i32>> = LazyLock::new(|| {
    let gain = |i: u32| (10f64.powf(-(i as f64) * 3.0 / 32.0 / 20.0) * 32768.0) as i32;
    (0..0x400)
        .map(|i| if i == EG_MAX { 0 } else { gain(i) })
        .collect()
});

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
enum Phase {
    Attack,
    Decay1,
    Decay2,
    #[default]
    Release,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Slot {
    regs: [u16; 16],
    active: bool,
    backwards: bool,
    position: u32,
    phase: Phase,
    /// Attenuation with [`EG_SHIFT`] fraction bits
    attenuation: u32,
    lfo_clock: u16,
    lfo_phase: u8,
}

impl Slot {
    fn bits(&self, reg: usize, shift: u32, bits: u32) -> u32 {
        self.regs[reg] as u32 >> shift & ((1 << bits) - 1)
    }

    fn octave(&self) -> i32 {
        (self.bits(8, 11, 4) as i32 ^ 8) - 8
    }

    fn start(&mut self) {
        self.active = true;
        self.backwards = false;
        self.position = 0;
        self.phase = Phase::Attack;
        self.attenuation = EG_START << EG_SHIFT;
        if self.rate(0) >= 62 {
            self.attenuation = 0;
        }
    }

    /// Effective rate of the current phase, 0 to 63
    fn rate(&self, scaling: u32) -> u32 {
        let rate = match self.phase {
            Phase::Attack => self.bits(4, 0, 5),
            Phase::Decay1 => self.bits(4, 6, 5),
            Phase::Decay2 => self.bits(4, 11, 5),
            Phase::Release => self.bits(5, 0, 5),
        };
        if rate == 0 {
            0
        } else {
            (rate * 2 + scaling).min(63)
        }
    }

    fn key_scaling(&self) -> u32 {
        match self.bits(5, 10, 4) {
            15 => 0,
            scaling => {
                let scaling = (scaling as i32 + self.octave()).clamp(0, 15) as u32;
                scaling * 2 + self.bits(8, 9, 1)
            }
        }
    }

    fn step_envelope(&mut self) {
        let rate = self.rate(self.key_scaling());
        // Decay by 4 to 7 parts that double every fourth rate. The factor gives
        // the times of the manual.
        let step = if rate < 2 {
            0
        } else {
            (((4 + (rate & 3)) << (rate >> 2)) * 550) >> 8
        };
        let max = EG_MAX << EG_SHIFT;
        if self.phase == Phase::Attack {
            if rate >= 62 {
                self.attenuation = 0;
            } else if step != 0 {
                // Goes to 0 like a capacitor
                let part = (self.attenuation as u64 * step as u64 / 20) >> EG_SHIFT;
                self.attenuation = self.attenuation.saturating_sub(part as u32 + step);
            }
            let loop_link = self.bits(5, 14, 1) != 0;
            if self.attenuation == 0 && !loop_link {
                self.phase = Phase::Decay1;
            }
            return;
        }
        self.attenuation = (self.attenuation + step).min(max);
        match self.phase {
            Phase::Decay1 if self.attenuation >> (EG_SHIFT + 5) >= self.bits(5, 5, 5) => {
                self.phase = Phase::Decay2;
            }
            Phase::Release if self.attenuation >= max => self.active = false,
            _ => {}
        }
    }

    fn step_lfo(&mut self) {
        if self.bits(9, 15, 1) != 0 {
            self.lfo_clock = 0;
            self.lfo_phase = 0;
            return;
        }
        let frequency = self.bits(9, 10, 5);
        let period = ((8 - (frequency & 3)) << (7 - (frequency >> 2))) - 4;
        self.lfo_clock += 1;
        if self.lfo_clock as u32 >= period {
            self.lfo_clock = 0;
            self.lfo_phase = self.lfo_phase.wrapping_add(1);
        }
    }

    /// Low-frequency change of the amplitude, as attenuation
    fn tremolo(&self, noise: u8) -> u32 {
        let depth = self.bits(9, 0, 3);
        if depth == 0 {
            return 0;
        }
        let phase = self.lfo_phase as u32;
        let wave = match self.bits(9, 3, 2) {
            0 => phase,
            1 => (phase >> 7) * 255,
            2 if phase < 128 => phase * 2,
            2 => (255 - phase) * 2,
            _ => noise as u32,
        };
        wave >> (7 - depth)
    }

    /// Low-frequency change of the pitch, -128 to 127
    fn vibrato(&self, noise: u8) -> i32 {
        let phase = self.lfo_phase as i32;
        match self.bits(9, 8, 2) {
            0 => self.lfo_phase as i8 as i32,
            1 if phase < 128 => 127,
            1 => -128,
            2 => match phase {
                0..64 => phase * 2,
                64..192 => 255 - phase * 2,
                _ => phase * 2 - 511,
            },
            _ => noise as i8 as i32,
        }
    }

    /// Position change per sample
    fn step(&self, noise: u8) -> u32 {
        let frequency = 0x400 + self.bits(8, 0, 10);
        // 10 fraction bits, 8 octaves down
        let step = frequency << (self.octave() + 8) << (POSITION_SHIFT - 10) >> 8;
        let depth = self.bits(9, 5, 3);
        if depth == 0 {
            return step;
        }
        let change = (step as i64 * self.vibrato(noise) as i64 / 128) >> (9 - depth);
        (step as i64 + change) as u32
    }

    /// Go to the next sample, by the rules of the loop.
    fn advance(&mut self, step: u32) {
        let loop_start = self.regs[2] as u32;
        let loop_end = self.regs[3] as u32;
        let (start, end) = (loop_start << POSITION_SHIFT, loop_end << POSITION_SHIFT);
        let mut position = self.position as i64;
        position += if self.backwards {
            -(step as i64)
        } else {
            step as i64
        };
        let length = end.saturating_sub(start).max(1) as i64;
        let (start, end) = (start as i64, end as i64);
        if position >= start && self.bits(5, 14, 1) != 0 && self.phase == Phase::Attack {
            self.phase = Phase::Decay1;
        }
        match self.bits(0, 5, 2) {
            0 if position >= end => {
                self.active = false;
                self.attenuation = EG_MAX << EG_SHIFT;
            }
            1 if position >= end => position = start + (position - end) % length,
            // Jumps to the end at the loop start, and then plays backwards
            2 if !self.backwards && position >= start => {
                self.backwards = true;
                position = end - (position - start) % length;
            }
            2 if self.backwards && position < start => {
                position = end - (start - position) % length;
            }
            3 if !self.backwards && position >= end => {
                self.backwards = true;
                position = end - (position - end) % length;
            }
            3 if self.backwards && position < start => {
                self.backwards = false;
                position = start + (start - position) % length;
            }
            _ => {}
        }
        self.position = position.max(0) as u32;
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Timer {
    control: u8,
    counter: u8,
    prescaler: u16,
}

impl Timer {
    /// Count a sample. Returns true for an overflow.
    fn step(&mut self) -> bool {
        self.prescaler += 1;
        if self.prescaler >> self.control == 0 {
            return false;
        }
        self.prescaler = 0;
        self.counter = self.counter.wrapping_add(1);
        self.counter == 0
    }
}

/// Memory access of the DSP. It takes place one step after the instruction.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
enum Access {
    #[default]
    None,
    /// Address, and whether the word is linear
    Read(usize, bool),
    Write(usize, u16),
}

/// The effect processor: 128 steps per sample
#[derive(Clone, Serialize, Deserialize)]
struct Dsp {
    #[serde(with = "big_array")]
    coefficients: [u16; 64],
    addresses: [u16; 32],
    #[serde(with = "blob")]
    program: Vec<u16>,
    /// Steps up to the last one that does something
    length: usize,
    #[serde(with = "big_array")]
    temp: [i32; 128],
    memory: [i32; 32],
    mix: [i32; 16],
    external: [i16; 2],
    effect: [i16; 16],
    /// Counts down with every sample
    ring_position: u16,
    /// Registers that keep their values from step to step
    accumulator: i32,
    input: i32,
    fraction: i32,
    y_register: i32,
    address_register: u32,
    read: i32,
    access: Access,
}

impl Dsp {
    fn new() -> Self {
        Self {
            coefficients: [0; 64],
            addresses: [0; 32],
            program: vec![0; 0x200],
            length: 0,
            temp: [0; 128],
            memory: [0; 32],
            mix: [0; 16],
            external: [0; 2],
            effect: [0; 16],
            ring_position: 0,
            accumulator: 0,
            input: 0,
            fraction: 0,
            y_register: 0,
            address_register: 0,
            read: 0,
            access: Access::None,
        }
    }

    fn update_length(&mut self) {
        let last = self.program.iter().rposition(|&word| word != 0);
        self.length = last.map_or(0, |word| word / 4 + 1);
    }

    /// 24 bits to the floating-point format of the memory
    fn pack(val: i32) -> u16 {
        let sign = val as u32 >> 23 & 1;
        let mut changes = (val ^ (val << 1)) as u32 & 0xFF_FFFF;
        let mut exponent = 0;
        while exponent < 12 && changes & 0x80_0000 == 0 {
            changes <<= 1;
            exponent += 1;
        }
        let mantissa = if exponent < 12 {
            (val as u32) << exponent & 0x3F_FFFF
        } else {
            (val as u32) << 11
        };
        (mantissa >> 11 & 0x7FF | sign << 15 | exponent << 11) as u16
    }

    fn unpack(val: u16) -> i32 {
        let sign = val as u32 >> 15;
        let exponent = val as u32 >> 11 & 15;
        let mut result = (val as u32 & 0x7FF) << 11;
        result |= if exponent > 11 { sign } else { sign ^ 1 } << 22;
        result |= sign << 23;
        sign_extend(result as i32, 24) >> exponent.min(11)
    }

    /// Run the program for a sample.
    fn run(&mut self, ram: &mut [u8], ring_base: u32, ring_words: u32) {
        // The step after the last one ends its memory access. The empty steps
        // that follow give the same as the last of them alone.
        let end = (self.length + 1).min(127);
        for step in 0..end {
            self.step(step, ram, ring_base, ring_words);
        }
        self.step(127, ram, ring_base, ring_words);

        if self.ring_position == 0 {
            self.ring_position = ring_words as u16;
        }
        self.ring_position = self.ring_position.wrapping_sub(1);
        self.mix = [0; 16];
    }

    #[inline]
    fn step(&mut self, step: usize, ram: &mut [u8], ring_base: u32, ring_words: u32) {
        let op: [u16; 4] = std::array::from_fn(|i| self.program[step * 4 + i]);
        let bits =
            |word: usize, shift: u32, bits: u32| op[word] as usize >> shift & ((1 << bits) - 1);
        let flag = |word: usize, shift: u32| op[word] >> shift & 1 != 0;
        let ring = self.ring_position as usize;

        let source = bits(1, 6, 6);
        match source {
            0x00..=0x1F => self.input = self.memory[source],
            0x20..=0x2F => self.input = self.mix[source - 0x20] << 4,
            0x30 | 0x31 => self.input = (self.external[source - 0x30] as i32) << 8,
            // Keeps the last value
            _ => {}
        }
        let input = sign_extend(self.input, 24);
        let y = match bits(1, 13, 2) {
            0 => self.fraction,
            1 => self.coefficients[bits(3, 9, 6)] as i32 >> 3,
            // The register before this step changes it
            2 => self.y_register >> 11 & 0x1FFF,
            _ => self.y_register >> 4 & 0xFFF,
        };
        if flag(2, 3) {
            self.y_register = input;
        }

        let shift = bits(2, 4, 2);
        let accumulator = self.accumulator;
        let shifted = match shift {
            0 => accumulator.clamp(-0x80_0000, 0x7F_FFFF),
            1 => (accumulator * 2).clamp(-0x80_0000, 0x7F_FFFF),
            2 => sign_extend(accumulator * 2, 24),
            _ => sign_extend(accumulator, 24),
        };
        if flag(2, 6) {
            self.fraction = if shift == 3 {
                shifted & 0xFFF
            } else {
                shifted >> 11 & 0x1FFF
            };
        }

        let temp = self.temp[(bits(0, 8, 7) + ring) & 0x7F];
        let mut b = if flag(2, 0) { accumulator } else { temp };
        if flag(2, 2) {
            b = -b;
        }
        if flag(2, 1) {
            b = 0;
        }
        let x = if flag(1, 15) { input } else { temp };
        let product = (x as i64 * sign_extend(y, 13) as i64) >> 12;
        self.accumulator = sign_extend((product as i32).wrapping_add(b), 26);

        if flag(2, 12) {
            self.effect[bits(2, 8, 4)] = (shifted >> 8) as i16;
        }
        if flag(0, 7) {
            self.temp[(bits(0, 0, 7) + ring) & 0x7F] = shifted;
        }
        if flag(1, 5) {
            self.memory[bits(1, 0, 5)] = self.read;
        }

        match std::mem::take(&mut self.access) {
            Access::None => {}
            Access::Read(addr, linear) => {
                let val = u16::from_be_bytes([ram[addr], ram[addr + 1]]);
                self.read = if linear {
                    (val as i16 as i32) << 8
                } else {
                    Self::unpack(val)
                };
            }
            Access::Write(addr, val) => ram[addr..addr + 2].copy_from_slice(&val.to_be_bytes()),
        }
        let (write_memory, read_memory) = (flag(2, 14), flag(2, 13));
        if write_memory || read_memory {
            let mut addr = self.addresses[bits(3, 2, 5)].wrapping_add(op[3] & 1) as u32;
            if flag(3, 1) {
                addr = addr.wrapping_add(sign_extend(self.address_register as i32, 12) as u32);
            }
            let table = flag(2, 15);
            if !table {
                addr = addr.wrapping_add(ring as u32);
            }
            addr &= if table { 0xFFFF } else { ring_words - 1 };
            let addr = ((addr + ring_base) as usize * 2) & (RAM_SIZE - 2);
            let linear = flag(3, 8);
            self.access = if read_memory {
                Access::Read(addr, linear)
            } else if linear {
                Access::Write(addr, (shifted >> 8) as u16)
            } else {
                Access::Write(addr, Self::pack(shifted))
            };
        }
        if flag(2, 7) {
            self.address_register = if shift == 3 {
                shifted >> 12
            } else {
                input >> 16
            } as u32
                & 0xFFF;
        }
    }
}

#[inline(always)]
fn sign_extend(val: i32, bits: u32) -> i32 {
    val << (32 - bits) >> (32 - bits)
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Scsp {
    #[serde(with = "blob")]
    pub ram: Vec<u8>,
    slots: Vec<Slot>,
    /// Registers from 0x400
    common: [u16; 24],
    /// Last outputs of the slots, for the modulation
    #[serde(with = "big_array")]
    stack: [i16; 64],
    stack_position: usize,
    timers: [Timer; 3],
    dsp: Dsp,
    noise: u32,
    midi_in: VecDeque<u8>,
}

impl Default for Scsp {
    fn default() -> Self {
        Self::new()
    }
}

/// Numbers of the common registers
mod reg {
    pub const VOLUME: usize = 0;
    pub const RING: usize = 1;
    pub const MIDI_IN: usize = 0x04 / 2;
    pub const MONITOR: usize = 0x08 / 2;
    pub const DMA_MEMORY: usize = 0x12 / 2;
    pub const DMA_REGISTER: usize = 0x14 / 2;
    pub const DMA_CONTROL: usize = 0x16 / 2;
    pub const TIMER_A: usize = 0x18 / 2;
    pub const TIMER_C: usize = 0x1C / 2;
    pub const SOUND_ENABLE: usize = 0x1E / 2;
    pub const SOUND_PENDING: usize = 0x20 / 2;
    pub const SOUND_RESET: usize = 0x22 / 2;
    pub const LEVEL_0: usize = 0x24 / 2;
    pub const MAIN_ENABLE: usize = 0x2A / 2;
    pub const MAIN_PENDING: usize = 0x2C / 2;
    pub const MAIN_RESET: usize = 0x2E / 2;
}

impl Scsp {
    pub fn new() -> Self {
        Self {
            ram: vec![0; RAM_SIZE],
            slots: vec![Slot::default(); SLOTS],
            common: [0; 24],
            stack: [0; 64],
            stack_position: 0,
            timers: Default::default(),
            dsp: Dsp::new(),
            noise: 1,
            midi_in: VecDeque::new(),
        }
    }

    /// Reset the chip. The memory keeps its contents.
    pub fn reset(&mut self) {
        let ram = std::mem::take(&mut self.ram);
        *self = Self { ram, ..Self::new() };
    }

    /// A byte arrives at the MIDI input.
    pub fn receive_midi(&mut self, byte: u8) {
        if self.midi_in.len() < 4 {
            self.midi_in.push_back(byte);
        }
        self.request(interrupt::MIDI_IN);
    }

    fn request(&mut self, sources: u16) {
        self.common[reg::SOUND_PENDING] |= sources;
        self.common[reg::MAIN_PENDING] |= sources;
    }

    /// Level for the sound CPU, 0 to 7
    pub fn interrupt_level(&self) -> u8 {
        let active = self.common[reg::SOUND_PENDING] & self.common[reg::SOUND_ENABLE];
        let level = |source: u32| {
            // Sources from 7 on share a level
            let source = source.min(7);
            let bit = |i: usize| (self.common[reg::LEVEL_0 + i] >> source & 1) as u8;
            bit(0) | bit(1) << 1 | bit(2) << 2
        };
        let sources = (0..11).filter(|&i| active >> i & 1 != 0);
        sources.map(level).max().unwrap_or(0)
    }

    /// Line to the main CPU
    pub fn main_interrupt(&self) -> bool {
        self.common[reg::MAIN_PENDING] & self.common[reg::MAIN_ENABLE] != 0
    }

    // --- Registers ---

    pub fn read8(&mut self, offset: u32) -> u8 {
        self.read16(offset & !1).to_be_bytes()[offset as usize & 1]
    }

    pub fn read16(&mut self, offset: u32) -> u16 {
        let word = offset as usize >> 1;
        // Values of 24 and 20 bits in two words, the low bits first
        let split = |val: i32, low_bits: u32| {
            if word & 1 == 0 {
                val as u16 & ((1 << low_bits) - 1)
            } else {
                (val >> low_bits) as u16
            }
        };
        match offset & 0xFFE {
            0x000..=0x3FE => self.slots[word >> 4].regs[word & 15],
            0x400..=0x42E => self.read_common(word & 0x1F),
            0x600..=0x67E => self.stack[word & 0x3F] as u16,
            0x700..=0x77E => self.dsp.coefficients[word & 0x3F] & !7,
            0x780..=0x7BE => self.dsp.addresses[word & 0x1F],
            0x800..=0xBFE => self.dsp.program[word & 0x1FF],
            0xC00..=0xDFE => split(self.dsp.temp[word >> 1 & 0x7F], 8),
            0xE00..=0xE7E => split(self.dsp.memory[word >> 1 & 0x1F], 8),
            0xE80..=0xEBE => split(self.dsp.mix[word >> 1 & 0xF], 4),
            0xEC0..=0xEDE => self.dsp.effect[word & 0xF] as u16,
            0xEE0 | 0xEE2 => self.dsp.external[word & 1] as u16,
            _ => 0,
        }
    }

    fn read_common(&mut self, index: usize) -> u16 {
        match index {
            reg::MIDI_IN => {
                let val = self.midi_in.pop_front();
                let empty = if self.midi_in.is_empty() { 0x100 } else { 0 };
                // Output buffer is always empty
                0x800 | empty | val.unwrap_or(0xFF) as u16
            }
            reg::MONITOR => {
                let slot = &self.slots[self.common[index] as usize >> 11];
                let position = (slot.position >> (POSITION_SHIFT + 12)) as u16 & 15;
                let level = (slot.attenuation >> (EG_SHIFT + 5)) as u16;
                position << 7 | (slot.phase as u16) << 5 | level
            }
            reg::TIMER_A..=reg::TIMER_C => 0,
            reg::SOUND_RESET | reg::MAIN_RESET => 0,
            _ => self.common[index],
        }
    }

    pub fn write8(&mut self, offset: u32, val: u8) {
        let word = offset as usize >> 1;
        // The other half keeps its value
        let old = match offset & 0xFFE {
            0x000..=0x3FE => self.slots[word >> 4].regs[word & 15] & !0x1000,
            0x400..=0x42E => match word & 0x1F {
                // Writing ones has an effect
                reg::SOUND_RESET | reg::MAIN_RESET | reg::MAIN_PENDING => 0,
                index @ reg::TIMER_A..=reg::TIMER_C => {
                    let timer = &self.timers[index - reg::TIMER_A];
                    (timer.control as u16) << 8 | timer.counter as u16
                }
                index => self.common[index],
            },
            offset => self.read16(offset),
        };
        let mut bytes = old.to_be_bytes();
        bytes[offset as usize & 1] = val;
        self.write16(offset & !1, u16::from_be_bytes(bytes));
    }

    pub fn write16(&mut self, offset: u32, val: u16) {
        let word = offset as usize >> 1;
        // The low bits of a value with 24 or 20 bits come first
        let join = |target: &mut i32, bits: u32, low_bits: u32| {
            let low_mask = (1 << low_bits) - 1;
            let joined = if word & 1 == 0 {
                *target & !low_mask | val as i32 & low_mask
            } else {
                *target & low_mask | (val as i32) << low_bits
            };
            *target = sign_extend(joined, bits);
        };
        match offset & 0xFFE {
            0x000..=0x3FE => {
                self.slots[word >> 4].regs[word & 15] = val;
                if word & 15 == 0 && val & 0x1000 != 0 {
                    self.slots[word >> 4].regs[0] &= !0x1000;
                    self.execute_keys();
                }
            }
            0x400..=0x42E => self.write_common(word & 0x1F, val),
            0x600..=0x67E => self.stack[word & 0x3F] = val as i16,
            0x700..=0x77E => self.dsp.coefficients[word & 0x3F] = val,
            0x780..=0x7BE => self.dsp.addresses[word & 0x1F] = val,
            0x800..=0xBFE => {
                self.dsp.program[word & 0x1FF] = val;
                self.dsp.update_length();
            }
            0xC00..=0xDFE => join(&mut self.dsp.temp[word >> 1 & 0x7F], 24, 8),
            0xE00..=0xE7E => join(&mut self.dsp.memory[word >> 1 & 0x1F], 24, 8),
            0xE80..=0xEBE => join(&mut self.dsp.mix[word >> 1 & 0xF], 20, 4),
            0xEC0..=0xEDE => self.dsp.effect[word & 0xF] = val as i16,
            _ => {}
        }
    }

    /// KYONEX: start and stop all slots by their KYONB.
    fn execute_keys(&mut self) {
        for slot in &mut self.slots {
            let on = slot.regs[0] & 0x800 != 0;
            if on && slot.phase == Phase::Release {
                slot.start();
            } else if !on {
                slot.phase = Phase::Release;
            }
        }
    }

    fn write_common(&mut self, index: usize, val: u16) {
        match index {
            reg::SOUND_PENDING => {
                // Only the interrupt for the program itself
                self.common[index] |= val & interrupt::CPU;
            }
            reg::MAIN_PENDING => self.common[index] |= val & interrupt::CPU,
            reg::SOUND_RESET => self.common[reg::SOUND_PENDING] &= !val,
            reg::MAIN_RESET => self.common[reg::MAIN_PENDING] &= !val,
            reg::TIMER_A..=reg::TIMER_C => {
                let timer = &mut self.timers[index - reg::TIMER_A];
                timer.control = (val >> 8) as u8 & 7;
                timer.counter = val as u8;
                timer.prescaler = 0;
            }
            _ => {
                self.common[index] = val;
                if index == reg::DMA_CONTROL && val & 0x1000 != 0 {
                    self.run_dma();
                    self.common[index] &= !0x1000;
                    self.request(interrupt::DMA_END);
                }
            }
        }
    }

    /// Copy between the memory and the registers.
    fn run_dma(&mut self) {
        let control = self.common[reg::DMA_CONTROL];
        let high = self.common[reg::DMA_REGISTER] as usize >> 12 << 16;
        let memory = high | self.common[reg::DMA_MEMORY] as usize & 0xFFFE;
        let register = self.common[reg::DMA_REGISTER] as u32 & 0xFFE;
        let (to_memory, clear) = (control & 0x2000 != 0, control & 0x4000 != 0);
        for offset in (0..control as usize & 0xFFE).step_by(2) {
            let memory = (memory + offset) & (RAM_SIZE - 2);
            let register = (register + offset as u32) & 0xFFE;
            if to_memory {
                let val = if clear { 0 } else { self.read16(register) };
                self.ram[memory..memory + 2].copy_from_slice(&val.to_be_bytes());
            } else {
                let val = [self.ram[memory], self.ram[memory + 1]];
                // The transfer cannot change its own registers
                if !(0x412..=0x416).contains(&register) {
                    self.write16(register, if clear { 0 } else { u16::from_be_bytes(val) });
                }
            }
        }
    }

    // --- Sound ---

    /// Produce a sample for the left and right side, with the sound at the
    /// external input (from the CD).
    pub fn run_sample(&mut self, external: [i16; 2]) -> [i16; 2] {
        let mut out = [0i32; 2];
        for i in 0..SLOTS {
            // Linear feedback shift register of 17 bits
            let bit = (self.noise ^ self.noise >> 5) & 1;
            self.noise = self.noise >> 1 | bit << 16;
            if self.slots[i].active {
                self.run_slot(i, &mut out);
            } else {
                self.stack[self.stack_position] = 0;
            }
            self.stack_position = (self.stack_position + 1) & 63;
        }

        self.dsp.external = external;
        let ring = self.common[reg::RING] as u32;
        let ring_words = 0x2000 << (ring >> 7 & 3);
        self.dsp.run(&mut self.ram, (ring & 0x7F) << 12, ring_words);
        // The first 16 slots mix the effects, the next two the external input
        let effects = self.dsp.effect.iter().chain(&external);
        for (slot, &val) in self.slots.iter().zip(effects) {
            let (level, pan) = (slot.bits(11, 5, 3), slot.bits(11, 0, 5));
            mix(&mut out, val as i32, level, pan);
        }

        let mut pending = interrupt::SAMPLE;
        for (i, timer) in self.timers.iter_mut().enumerate() {
            if timer.step() {
                pending |= interrupt::TIMER_A << i;
            }
        }
        self.request(pending);

        // Steps of 3 dB
        let volume = self.common[reg::VOLUME] as usize & 15;
        let gain = if volume == 0 {
            0
        } else {
            GAIN[(15 - volume) * 32]
        };
        out.map(|val| {
            let val = val.clamp(-0x2_0000, 0x1_FFFF);
            ((val * gain) >> 15).clamp(-0x8000, 0x7FFF) as i16
        })
    }

    fn run_slot(&mut self, index: usize, out: &mut [i32; 2]) {
        let noise = self.noise;
        let slot = &mut self.slots[index];
        slot.step_lfo();

        // Modulation by two outputs of slots
        let mut offset = 0;
        let level = slot.bits(7, 12, 4);
        if level != 0 || slot.bits(7, 0, 12) != 0 {
            let output =
                |distance: u32| self.stack[(self.stack_position + distance as usize) & 63] as i32;
            offset = (output(slot.bits(7, 6, 6)) + output(slot.bits(7, 0, 6))) >> (16 - level);
        }

        let mut sample = match slot.bits(0, 7, 2) {
            0 => {
                let start = slot.bits(0, 0, 4) << 16 | slot.regs[1] as u32;
                let index = (slot.position >> POSITION_SHIFT) as i32 + offset;
                let read = |index: i32| {
                    if slot.bits(0, 4, 1) != 0 {
                        let addr = start.wrapping_add(index as u32) as usize;
                        (self.ram[addr & (RAM_SIZE - 1)] as i8 as i32) << 8
                    } else {
                        let addr = (start & !1).wrapping_add(index as u32 * 2) as usize;
                        let addr = addr & (RAM_SIZE - 2);
                        i16::from_be_bytes([self.ram[addr], self.ram[addr + 1]]) as i32
                    }
                };
                let next = if slot.backwards { index - 1 } else { index + 1 };
                let (a, b) = (read(index), read(next));
                let mut fraction = (slot.position & ((1 << POSITION_SHIFT) - 1)) as i32;
                if slot.backwards {
                    fraction = (1 << POSITION_SHIFT) - 1 - fraction;
                }
                a + (((b - a) * fraction) >> POSITION_SHIFT)
            }
            1 => noise as i16 as i32,
            _ => 0,
        };
        // SBCTL inverts the value bits and the sign
        if slot.bits(0, 9, 1) != 0 {
            sample ^= 0x7FFF;
        }
        if slot.bits(0, 10, 1) != 0 {
            sample = (sample ^ 0x8000) as i16 as i32;
        }

        slot.step_envelope();
        if slot.bits(6, 8, 1) == 0 {
            // EGHOLD keeps the full volume during the attack
            let hold = slot.phase == Phase::Attack && slot.bits(4, 5, 1) != 0;
            let envelope = if hold {
                0
            } else {
                slot.attenuation >> EG_SHIFT
            };
            let total = envelope + slot.bits(6, 0, 8) * 4 + slot.tremolo(noise as u8);
            sample = (sample * GAIN[total.min(EG_MAX) as usize]) >> 15;
        }
        slot.advance(slot.step(noise as u8));

        if slot.bits(6, 9, 1) == 0 {
            self.stack[self.stack_position] = sample as i16;
        }
        let effect_level = slot.bits(10, 0, 3);
        if effect_level != 0 {
            let input = &mut self.dsp.mix[slot.bits(10, 3, 4) as usize];
            let sum = *input + ((sample * 16) >> (7 - effect_level));
            *input = sum.clamp(-0x8_0000, 0x7_FFFF);
        }
        mix(out, sample, slot.bits(11, 13, 3), slot.bits(11, 8, 5));
    }
}

/// Add a sample with a level (steps of 6 dB, 0 is off) and a position between
/// left and right.
fn mix(out: &mut [i32; 2], sample: i32, level: u32, pan: u32) {
    if level == 0 {
        return;
    }
    let sample = sample >> (7 - level);
    // One side gets quieter in steps of 3 dB
    let quiet = match pan & 15 {
        15 => 0,
        steps => (sample * GAIN[steps as usize * 32]) >> 15,
    };
    let (left, right) = if pan & 16 == 0 {
        (quiet, sample)
    } else {
        (sample, quiet)
    };
    out[0] += left;
    out[1] += right;
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A chip that plays the square wave in the memory from slot 0.
    fn playing(loop_control: u16) -> Scsp {
        let mut chip = Scsp::new();
        for i in 0..64 {
            let val: i16 = if i < 32 { 0x4000 } else { -0x4000 };
            chip.ram[i * 2..i * 2 + 2].copy_from_slice(&val.to_be_bytes());
        }
        chip.write16(0x400, 0x000F);
        chip.write16(0x04, 0); // loop start
        chip.write16(0x06, 64); // loop end
        chip.write16(0x08, 0x001F); // attack at once
        chip.write16(0x0A, 0x001F); // release at once
        chip.write16(0x16, 0xE000); // full level, center
        chip.write16(0x00, 0x1800 | loop_control << 5);
        chip
    }

    #[test]
    fn plays_a_loop() {
        let mut chip = playing(1);
        let samples: Vec<_> = (0..128).map(|_| chip.run_sample([0; 2])[0]).collect();
        assert!(samples[5] > 0x3F00 && samples[40] < -0x3F00, "{samples:?}");
        assert!(samples[70] > 0x3F00 && samples[100] < -0x3F00);
        // Key off
        chip.write16(0x00, 0x1020);
        for _ in 0..200 {
            chip.run_sample([0; 2]);
        }
        assert_eq!(chip.run_sample([0; 2]), [0; 2]);
        assert!(!chip.slots[0].active);
    }

    #[test]
    fn stops_without_a_loop() {
        let mut chip = playing(0);
        for _ in 0..65 {
            chip.run_sample([0; 2]);
        }
        assert!(!chip.slots[0].active);
    }

    #[test]
    fn pan_and_level() {
        let mut chip = playing(1);
        chip.write16(0x16, 0xCF00); // 6 dB less, only right
        chip.run_sample([0; 2]);
        let [left, right] = chip.run_sample([0; 2]);
        assert_eq!(left, 0);
        assert!((0x1F00..=0x2000).contains(&right), "{right}");
    }

    #[test]
    fn envelope_times() {
        // Times of the manual, in ms
        for (rate, time) in [(6, 1500.0), (10, 380.0), (18, 24.0), (20, 12.0)] {
            let mut slot = Slot::default();
            slot.regs[4] = rate;
            slot.regs[5] = 15 << 10;
            slot.start();
            let samples = (0..).take_while(|_| {
                slot.step_envelope();
                slot.phase == Phase::Attack
            });
            let ms = samples.count() as f64 / 44.1;
            assert!((ms / time - 1.0).abs() < 0.1, "attack {rate}: {ms} ms");
        }
        for (rate, time) in [(10, 5500.0), (14, 1400.0), (18, 340.0), (20, 170.0)] {
            let mut slot = Slot::default();
            slot.regs[5] = 15 << 10 | rate;
            slot.active = true;
            let mut samples = 0;
            while slot.active {
                slot.step_envelope();
                samples += 1;
            }
            let ms = samples as f64 / 44.1;
            assert!((ms / time - 1.0).abs() < 0.1, "release {rate}: {ms} ms");
        }
    }

    #[test]
    fn timer_interrupt() {
        let mut chip = Scsp::new();
        chip.write16(0x424, 0x40); // level 5 for timer A
        chip.write16(0x428, 0x40);
        chip.write16(0x41E, interrupt::TIMER_A);
        chip.write16(0x418, 0x01FE); // every second sample, two steps
        for _ in 0..3 {
            chip.run_sample([0; 2]);
            assert_eq!(chip.interrupt_level(), 0);
        }
        chip.run_sample([0; 2]);
        assert_eq!(chip.interrupt_level(), 5);
        chip.write16(0x422, interrupt::TIMER_A);
        assert_eq!(chip.interrupt_level(), 0);
    }

    #[test]
    fn interrupt_for_the_main_cpu() {
        let mut chip = Scsp::new();
        chip.write16(0x42A, interrupt::CPU);
        assert!(!chip.main_interrupt());
        chip.write16(0x42C, interrupt::CPU);
        assert!(chip.main_interrupt());
        chip.write16(0x42E, interrupt::CPU);
        assert!(!chip.main_interrupt());
    }

    #[test]
    fn external_input() {
        let mut chip = Scsp::new();
        chip.write16(0x400, 0x000F);
        chip.write16(16 * 0x20 + 0x16, 0xFF); // left input: 0 dB, left
        chip.write16(17 * 0x20 + 0x16, 0xEF); // right input: 0 dB, right
        assert_eq!(chip.run_sample([1000, -2000]), [1000, -2000]);
    }

    #[test]
    fn dsp_number_format() {
        for val in [0, 1, -1, 0x1234, -0x1234, 0x7F_FFFF, -0x80_0000, 0x40_0000] {
            let result = Dsp::unpack(Dsp::pack(val));
            assert!(
                (result - val).abs() <= val.abs() >> 10,
                "{val:X} {result:X}"
            );
        }
    }

    #[test]
    fn dsp_passes_the_mix_through() {
        let mut chip = playing(1);
        chip.write16(0x16, 0x00FF); // no direct sound; effect 0 left
        chip.write16(0x14, 0x0007); // to MIXS 0 with full level
        chip.write16(0x700, 0x7FF8); // coefficient 0: almost 1
                                     // Step 0: accumulator = MIXS 0 * coefficient 0
        chip.write16(0x802, 0x8000 | 1 << 13 | 0x20 << 6);
        chip.write16(0x804, 0x0002);
        // Step 1: write it to the effect output 0
        chip.write16(0x80C, 0x1002);
        chip.run_sample([0; 2]);
        let [left, right] = chip.run_sample([0; 2]);
        assert!(left > 0x3E00, "{left:X}");
        assert_eq!(right, 0);
    }

    /// Values of 24 bits are in two words, the low bits in the first.
    #[test]
    fn dsp_registers_can_be_written() {
        let mut chip = Scsp::new();
        chip.write16(0xC04, 0x12); // TEMP 1
        chip.write16(0xC06, 0x8034);
        assert_eq!(chip.dsp.temp[1], 0x80_3412u32 as i32 | !0xFF_FFFF);
        assert_eq!(chip.read16(0xC04), 0x12);
        assert_eq!(chip.read16(0xC06), 0x8034);
        chip.write16(0xE08, 0x56); // MEMS 2
        chip.write16(0xE0A, 0x1234);
        assert_eq!(chip.dsp.memory[2], 0x12_3456);
        chip.write16(0xEC6, 0x4321); // EFREG 3
        assert_eq!(chip.read16(0xEC6), 0x4321);
    }

    /// A step starts an access to the memory, and the next one ends it.
    #[test]
    fn dsp_memory_access_takes_a_step() {
        let mut chip = Scsp::new();
        chip.ram[0x100..0x102].copy_from_slice(&0x1234u16.to_be_bytes());
        chip.write16(0x780, 0x80); // address 0
                                   // Step 1: read the table without conversion
        chip.write16(0x80C, 0xA000);
        chip.write16(0x80E, 0x0100);
        // Steps 2 and 3: store what has been read in MEMS 0 and 1
        chip.write16(0x812, 0x0020);
        chip.write16(0x81A, 0x0021);
        chip.run_sample([0; 2]);
        assert_eq!(chip.dsp.memory[..2], [0, 0x12_3400]);
    }

    #[test]
    fn dma_fills_registers() {
        let mut chip = Scsp::new();
        chip.ram[0x1000..0x1004].copy_from_slice(&[0x12, 0x34, 0x56, 0x78]);
        chip.write16(0x412, 0x1000);
        chip.write16(0x414, 0x0700);
        chip.write16(0x416, 0x1004);
        // Coefficients have 13 bits.
        assert_eq!(chip.read16(0x700), 0x1230);
        assert_eq!(chip.read16(0x702), 0x5678);
        assert_eq!(chip.read16(0x416) & 0x1000, 0);
        assert_ne!(chip.read16(0x420) & interrupt::DMA_END, 0);
    }
}

//! Advanced Gravis UltraSound: a sound card that plays samples from its own memory
//!
//! [`Ultrasound`] is the whole card with 1 MB of memory. The system connects its
//! two groups of registers to ports ([`Ultrasound::read`] is for the ports from
//! 2X0h, [`Ultrasound::read_synth`] for those from 3X0h), gives it DMA cycles
//! through [`UltrasoundHost`] and interrupt lines, and collects sound at
//! [`OUTPUT_RATE`].
//!
//! - The GF1 chip with 14 to 32 voices of 8 or 16 bits. The more voices, the
//!   lower the rate at which it makes sound: 44,100 Hz with 14 of them, 19,294
//!   Hz with 32.
//! - Loops in one direction or both, interpolation, 16 places from left to right
//! - Ramps of the volume, with the same kinds of loops
//! - Interrupts of voices, ramps, the end of a DMA transfer and both timers
//! - The latches that choose the interrupts and the DMA channels
//! - The MIDI port, with nothing connected but its own loop for tests
//!
//! Not implemented: sound input; the registers with which a driver in memory
//! imitates a Sound Blaster; and the AdLib ports at 388h, which would be in the
//! way of a Sound Blaster.
//!
//! References:
//! - Advanced Gravis and Forte Technologies, UltraSound Low Level Toolkit,
//!   revision 2.01 (1993), chapters 1 and 2, and revision 2.10
//! - US patent 5,659,466 (1997) for a chip that is compatible with the GF1: the
//!   steps of the volume, the pan positions, when a boundary counts as crossed,
//!   and how interrupts are cleared

use crate::serde_state::blob;
use std::collections::VecDeque;

pub use crate::sound_blaster::OUTPUT_RATE;

/// Bytes of memory on the card
pub const MEMORY: usize = 1 << 20;

const ADDRESS_MASK: u32 = MEMORY as u32 - 1;

/// Voices that the chip works on in a second: 14 voices give 44,100 Hz
const VOICES_PER_SECOND: u64 = 14 * OUTPUT_RATE as u64;

/// Fewer voices do not make it faster
const FEWEST_VOICES: u8 = 14;

/// Frames that wait for the host at most
const QUEUE: usize = OUTPUT_RATE as usize / 4;

/// Interrupts and DMA channels by the number in the latches. 0 is none.
const IRQS: [u8; 8] = [0, 9, 5, 3, 7, 11, 12, 15];
const DMA_CHANNELS: [u8; 8] = [0, 1, 3, 5, 6, 7, 0, 0];

/// How much of a voice a side gets by its distance from the other one, in
/// 1/65536. The power of both sides together is the same everywhere: the square
/// root of the distance / 15.
const PAN: [u32; 16] = [
    0, 16921, 23930, 29309, 33843, 37837, 41449, 44770, 47861, 50764, 53510, 56122, 58617, 61011,
    63314, 65536,
];

/// Offsets from the lower base address, 220h or 240h
pub mod port {
    pub const MIX_CONTROL: u8 = 0x0;
    pub const IRQ_STATUS: u8 = 0x6;
    pub const TIMER_CONTROL: u8 = 0x8;
    pub const TIMER_DATA: u8 = 0x9;
    pub const LATCH: u8 = 0xB;
}

/// Offsets from the upper base address, 100h above the lower one
pub mod synth_port {
    pub const MIDI_CONTROL: u8 = 0;
    pub const MIDI_DATA: u8 = 1;
    pub const VOICE: u8 = 2;
    pub const REGISTER: u8 = 3;
    pub const DATA_LOW: u8 = 4;
    pub const DATA_HIGH: u8 = 5;
    pub const MEMORY: u8 = 7;
}

/// Registers of the GF1. Those of a voice are read at 80h above.
mod register {
    pub const CONTROL: u8 = 0x00;
    pub const FREQUENCY: u8 = 0x01;
    pub const START_HIGH: u8 = 0x02;
    pub const START_LOW: u8 = 0x03;
    pub const END_HIGH: u8 = 0x04;
    pub const END_LOW: u8 = 0x05;
    pub const RAMP_RATE: u8 = 0x06;
    pub const RAMP_START: u8 = 0x07;
    pub const RAMP_END: u8 = 0x08;
    pub const VOLUME: u8 = 0x09;
    pub const POSITION_HIGH: u8 = 0x0A;
    pub const POSITION_LOW: u8 = 0x0B;
    pub const PAN: u8 = 0x0C;
    pub const RAMP_CONTROL: u8 = 0x0D;
    pub const ACTIVE_VOICES: u8 = 0x0E;
    pub const IRQ_SOURCE: u8 = 0x0F;
    pub const READ: u8 = 0x80;
    pub const DMA_CONTROL: u8 = 0x41;
    pub const DMA_ADDRESS: u8 = 0x42;
    pub const MEMORY_LOW: u8 = 0x43;
    pub const MEMORY_HIGH: u8 = 0x44;
    pub const TIMER_CONTROL: u8 = 0x45;
    pub const TIMER_1: u8 = 0x46;
    pub const TIMER_2: u8 = 0x47;
    pub const RESET: u8 = 0x4C;
}

/// Bits of the control register of a voice and of its ramp
mod control {
    pub const STOPPED: u8 = 0x01;
    pub const STOP: u8 = 0x02;
    /// Of a voice
    pub const WIDE: u8 = 0x04;
    /// In the control register of the ramp, but for the voice
    pub const ROLLOVER: u8 = 0x04;
    pub const LOOP: u8 = 0x08;
    pub const BOTH_WAYS: u8 = 0x10;
    pub const IRQ_ENABLE: u8 = 0x20;
    pub const DOWN: u8 = 0x40;
    pub const IRQ: u8 = 0x80;
}

mod mix {
    pub const LINE_OUT_OFF: u8 = 0x02;
    pub const LATCHES: u8 = 0x08;
    pub const MIDI_LOOP: u8 = 0x20;
    pub const IRQ_LATCH: u8 = 0x40;
    pub const LINE_IN_OFF: u8 = 0x01;
}

/// In both latches: the second channel is the same as the first
const COMBINE: u8 = 0x40;

mod reset {
    pub const RUN: u8 = 0x01;
    pub const DAC: u8 = 0x02;
    pub const IRQ_ENABLE: u8 = 0x04;
}

mod dma {
    pub const ENABLE: u8 = 0x01;
    pub const FROM_CARD: u8 = 0x02;
    pub const WIDE_CHANNEL: u8 = 0x04;
    pub const IRQ_ENABLE: u8 = 0x20;
    /// Written: the samples have 16 bits. Read: the transfer has ended.
    pub const WIDE_SAMPLES: u8 = 0x40;
    pub const ENDED: u8 = 0x40;
    pub const INVERT: u8 = 0x80;
    /// Cycles per second at the highest rate
    pub const RATE: u64 = 650_000;
}

/// DMA cycles of the system. Both give whether this was the last one of the
/// transfer, and `None` if the channel is not set up.
pub trait UltrasoundHost {
    /// A byte, or a word with channels 5 to 7, from memory
    fn dma_read(&mut self, channel: u8) -> Option<(u16, bool)>;
    fn dma_write(&mut self, channel: u8, v: u16) -> Option<bool>;
}

/// Where a voice or a ramp that is `at` a place goes next, `by` further in the
/// direction that the bits of [`control`] say. The bits change when it passes
/// one of the `boundaries`. The result can be outside of the range that there
/// is if the boundaries are in the wrong order.
fn step(at: u32, by: u32, boundaries: [u32; 2], bits: &mut u8, rollover: bool) -> i64 {
    let down = *bits & control::DOWN != 0;
    let (at, by) = (at as i64, by as i64);
    let [start, end] = boundaries.map(i64::from);
    let next = if down { at - by } else { at + by };
    let beyond = if down { start - next } else { next - end };
    if beyond <= 0 {
        return next;
    }
    if *bits & control::IRQ_ENABLE != 0 {
        *bits |= control::IRQ;
    }
    if rollover {
        next
    } else if *bits & control::LOOP == 0 {
        *bits |= control::STOPPED;
        at
    } else if *bits & control::BOTH_WAYS != 0 {
        *bits ^= control::DOWN;
        if down {
            start + beyond
        } else {
            end - beyond
        }
    } else if down {
        end - beyond
    } else {
        start + beyond
    }
}

/// What a write to a control register leaves in it
fn written_control(v: u8) -> u8 {
    let mut v = v;
    if v & control::STOP != 0 {
        v |= control::STOPPED;
    }
    if v & control::IRQ_ENABLE == 0 {
        v &= !control::IRQ;
    }
    v
}

fn set_half(word: u32, shift: u32, high: bool, v: u8) -> u32 {
    let shift = shift + if high { 8 } else { 0 };
    word & !(0xFF << shift) | (v as u32) << shift
}

#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Voice {
    control: u8,
    frequency: u16,
    /// Places in the memory: 20 bits and a fraction of 9
    start: u32,
    end: u32,
    position: u32,
    /// 4 bits of exponent and 8 of mantissa
    volume: u16,
    ramp_control: u8,
    ramp_rate: u8,
    /// The upper 8 bits of a volume
    ramp_start: u8,
    ramp_end: u8,
    pan: u8,
}

impl Default for Voice {
    fn default() -> Self {
        Self {
            control: control::STOPPED,
            frequency: 0x0400,
            start: 0,
            end: 0,
            position: 0,
            volume: 0,
            ramp_control: control::STOPPED,
            ramp_rate: 0,
            ramp_start: 0,
            ramp_end: 0,
            pan: 7,
        }
    }
}

impl Voice {
    const POSITION_MASK: u32 = (1 << 29) - 1;

    fn sample(&self, memory: &[u8]) -> i32 {
        let at = |offset| {
            let address = ((self.position >> 9) + offset) & ADDRESS_MASK;
            if self.control & control::WIDE == 0 {
                return (memory[address as usize] as i8 as i32) << 8;
            }
            // Words are counted within 256 KB
            let low = (address & 0xC_0000 | (address & 0x1_FFFF) << 1) as usize;
            i16::from_le_bytes([memory[low], memory[low + 1]]) as i32
        };
        let (from, to) = (at(0), at(1));
        from + (((to - from) * (self.position & 0x1FF) as i32) >> 9)
    }

    /// Both sides, in 1/256 of a step of the converter
    fn output(&self, memory: &[u8]) -> [i64; 2] {
        let gain = (256 + (self.volume & 0xFF) as i64) << (self.volume >> 8);
        let v = (self.sample(memory) as i64 * gain) >> 16;
        let pan = self.pan as usize;
        [15 - pan, pan].map(|place| (v * PAN[place] as i64) >> 16)
    }

    /// Go on to the next frame, number `frame`
    fn advance(&mut self, frame: u32) {
        if self.control & (control::STOPPED | control::STOP) == 0 {
            let next = step(
                self.position,
                self.frequency as u32 >> 1,
                [self.start, self.end],
                &mut self.control,
                self.ramp_control & control::ROLLOVER != 0,
            );
            self.position = next as u32 & Self::POSITION_MASK;
        }
        let ramp_period = 1 << (3 * (self.ramp_rate >> 6));
        if self.ramp_control & (control::STOPPED | control::STOP) == 0
            && frame.is_multiple_of(ramp_period)
        {
            let next = step(
                self.volume as u32,
                self.ramp_rate as u32 & 0x3F,
                [self.ramp_start, self.ramp_end].map(|v| (v as u32) << 4),
                &mut self.ramp_control,
                false,
            );
            self.volume = next.clamp(0, 0xFFF) as u16;
        }
    }

    /// The registers with 16 bits
    fn word(&self, register: u8) -> Option<u16> {
        Some(match register {
            register::FREQUENCY => self.frequency,
            register::START_HIGH => (self.start >> 16) as u16,
            register::START_LOW => self.start as u16,
            register::END_HIGH => (self.end >> 16) as u16,
            register::END_LOW => self.end as u16,
            register::VOLUME => self.volume << 4,
            register::POSITION_HIGH => (self.position >> 16) as u16,
            register::POSITION_LOW => self.position as u16,
            _ => return None,
        })
    }

    fn write_word(&mut self, register: u8, high: bool, v: u8) {
        const HIGH: u32 = 16;
        // The boundaries have fewer bits of the fraction
        const BOUNDARY: u32 = Voice::POSITION_MASK & !0x1F;
        match register {
            register::FREQUENCY => {
                self.frequency = set_half(self.frequency as u32, 0, high, v) as u16;
            }
            register::START_HIGH => self.start = set_half(self.start, HIGH, high, v) & BOUNDARY,
            register::START_LOW => self.start = set_half(self.start, 0, high, v) & BOUNDARY,
            register::END_HIGH => self.end = set_half(self.end, HIGH, high, v) & BOUNDARY,
            register::END_LOW => self.end = set_half(self.end, 0, high, v) & BOUNDARY,
            register::VOLUME => {
                self.volume = (set_half((self.volume as u32) << 4, 0, high, v) >> 4) as u16;
            }
            register::POSITION_HIGH => {
                self.position = set_half(self.position, HIGH, high, v) & Self::POSITION_MASK;
            }
            register::POSITION_LOW => self.position = set_half(self.position, 0, high, v),
            _ => {}
        }
    }
}

/// One of the two timers, which count up to FFh
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Timer {
    load: u8,
    count: u8,
    running: bool,
    /// Hides `expired`, but not the interrupt
    masked: bool,
    /// Seen at the timer port
    expired: bool,
    irq: bool,
}

impl Timer {
    fn clock(&mut self, irq_enabled: bool) {
        if !self.running {
            self.count = self.load;
        } else if self.count == 0xFF {
            self.count = self.load;
            self.expired |= !self.masked;
            self.irq |= irq_enabled;
        } else {
            self.count += 1;
        }
    }
}

/// The serial port for MIDI, a 6850
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct MidiPort {
    control: u8,
    received: Option<u8>,
    last: u8,
    /// Until the byte is out, in ns
    sending: u64,
}

impl MidiPort {
    const RESET: u8 = 0x03;
    const RECEIVE_IRQ: u8 = 0x80;
    const TRANSMIT_IRQ: u8 = 0x60;
    /// 10 bits at 31,250 bits per second
    const BYTE_NS: u64 = 320_000;

    fn in_reset(&self) -> bool {
        self.control & Self::RESET == Self::RESET
    }

    fn is_empty(&self) -> bool {
        self.sending == 0 && !self.in_reset()
    }

    fn receive_irq(&self) -> bool {
        self.received.is_some() && self.control & Self::RECEIVE_IRQ != 0
    }

    fn transmit_irq(&self) -> bool {
        self.is_empty() && self.control & Self::TRANSMIT_IRQ == 0x20
    }

    fn status(&self) -> u8 {
        let irq = self.receive_irq() || self.transmit_irq();
        self.received.is_some() as u8 | (self.is_empty() as u8) << 1 | (irq as u8) << 7
    }

    fn write_control(&mut self, v: u8) {
        self.control = v;
        if self.in_reset() {
            self.received = None;
            self.sending = 0;
        }
    }

    fn write(&mut self, v: u8, connected: bool) {
        if !self.in_reset() {
            self.sending = Self::BYTE_NS;
            if connected {
                self.received = Some(v);
            }
        }
    }
}

/// The card
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Ultrasound {
    #[serde(with = "blob")]
    memory: Vec<u8>,
    voices: [Voice; 32],
    active_voices: u8,
    /// The registers that the ports for data are connected to
    voice: u8,
    register: u8,
    /// The last byte that the chip was sent, which the port that chooses the
    /// register gives back. The manual does not say so: the driver of One Must
    /// Fall 2097 takes it for the sign that there is a card.
    last_written: u8,
    reset: u8,
    mix: u8,
    irq_latch: u8,
    dma_latch: u8,
    /// The last access was to the mix control register
    latch_open: bool,
    /// The voice and the reasons that the register for interrupts shows, until
    /// they have been read
    irq_source: Option<u8>,
    last_source: u8,
    /// For reads and writes by the processor
    address: u32,
    dma_control: u8,
    dma_address: u16,
    dma_position: u32,
    dma_ended: bool,
    timer_register: u8,
    timer_control: u8,
    timers: [Timer; 2],
    midi: MidiPort,
    /// Time that is not a whole frame, DMA cycle or tick of a timer yet, in
    /// billionths of one
    frame_time: u64,
    dma_time: u64,
    timer_time: u64,
    /// Ticks of the first timer; the second one is four times slower
    ticks: u8,
    frames: u32,
    /// The last two frames, and how far the output is between them, in voices
    previous: [i16; 2],
    frame: [i16; 2],
    phase: u8,
    queue: VecDeque<[i16; 2]>,
}

impl Ultrasound {
    /// A card that has been switched on, with the interrupt and the DMA channel
    /// that the program from its driver disk would have chosen for it. A line
    /// that the card does not have is none.
    pub fn new(irq: u8, dma_channel: u8) -> Self {
        let find = |values: &[u8], v| values.iter().position(|x| *x == v).unwrap_or(0) as u8;
        Self {
            memory: vec![0; MEMORY],
            voices: [Voice::default(); 32],
            active_voices: FEWEST_VOICES,
            voice: 0,
            register: 0,
            last_written: 0,
            reset: 0,
            mix: mix::LATCHES | mix::LINE_IN_OFF,
            irq_latch: find(&IRQS, irq) | COMBINE,
            dma_latch: find(&DMA_CHANNELS, dma_channel) | COMBINE,
            latch_open: false,
            irq_source: None,
            last_source: FEWEST_VOICES - 1,
            address: 0,
            dma_control: 0,
            dma_address: 0,
            dma_position: 0,
            dma_ended: false,
            timer_register: 0,
            timer_control: 0,
            timers: [Timer::default(); 2],
            midi: MidiPort::default(),
            frame_time: 0,
            dma_time: 0,
            timer_time: 0,
            ticks: 0,
            frames: 0,
            previous: [0; 2],
            frame: [0; 2],
            phase: 0,
            queue: VecDeque::new(),
        }
    }

    /// The interrupt lines that the card holds up, as a set of bits
    pub fn irqs(&self) -> u16 {
        if self.mix & mix::LATCHES == 0 {
            return 0;
        }
        let status = self.irq_status();
        let line = |raised: bool, latch: u8| match IRQS[latch as usize & 7] {
            0 => 0,
            irq => (raised as u16) << irq,
        };
        let midi = status & 0x03 != 0;
        let combined = self.irq_latch & COMBINE != 0;
        line(status & !0x03 != 0 || midi && combined, self.irq_latch)
            | line(midi && !combined, self.irq_latch >> 3)
    }

    fn irq_status(&self) -> u8 {
        let (mut voice, mut ramp) = (false, false);
        if self.reset & reset::IRQ_ENABLE != 0 {
            for v in &self.voices[..self.active_voices as usize] {
                voice |= v.control & control::IRQ != 0;
                ramp |= v.ramp_control & control::IRQ != 0;
            }
        }
        let dma = self.dma_ended && self.dma_control & dma::IRQ_ENABLE != 0;
        self.midi.transmit_irq() as u8
            | (self.midi.receive_irq() as u8) << 1
            | (self.timers[0].irq as u8) << 2
            | (self.timers[1].irq as u8) << 3
            | (voice as u8) << 5
            | (ramp as u8) << 6
            | (dma as u8) << 7
    }

    /// The next voice with an interrupt, which has no interrupt after this
    fn take_irq_source(&mut self) -> u8 {
        let count = self.active_voices;
        for i in 1..=count {
            // Each has its turn, also if one has interrupts all the time
            let number = (self.last_source + i) % count;
            let voice = &mut self.voices[number as usize];
            let irq = [voice.control, voice.ramp_control].map(|bits| bits & control::IRQ != 0);
            if irq != [false; 2] {
                voice.control &= !control::IRQ;
                voice.ramp_control &= !control::IRQ;
                self.last_source = number;
                return 0x20 | number | (!irq[0] as u8) << 7 | (!irq[1] as u8) << 6;
            }
        }
        0xE0
    }

    /// Read a port of the lower group, by the lowest 4 bits of its address
    pub fn read(&mut self, port: u8) -> u8 {
        match port & 0xF {
            port::IRQ_STATUS => self.irq_status(),
            port::TIMER_CONTROL => {
                let [first, second] = self.timers;
                (first.irq as u8) << 2
                    | (second.irq as u8) << 1
                    | (first.expired as u8) << 6
                    | (second.expired as u8) << 5
                    | ((first.expired || second.expired) as u8) << 7
            }
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, port: u8, v: u8) {
        let open = std::mem::take(&mut self.latch_open);
        match port & 0xF {
            port::MIX_CONTROL => {
                self.mix = v;
                self.latch_open = true;
            }
            port::TIMER_CONTROL => self.timer_register = v,
            port::TIMER_DATA if self.timer_register == 4 => self.write_timers(v),
            port::LATCH if open => {
                if self.mix & mix::IRQ_LATCH != 0 {
                    self.irq_latch = v;
                } else {
                    self.dma_latch = v;
                }
            }
            _ => {}
        }
    }

    fn write_timers(&mut self, v: u8) {
        if v & 0x80 != 0 {
            for timer in &mut self.timers {
                timer.expired = false;
            }
            return;
        }
        for (i, timer) in self.timers.iter_mut().enumerate() {
            let running = v & 1 << i != 0;
            if running && !timer.running {
                timer.count = timer.load;
            }
            timer.running = running;
            timer.masked = v & 0x40 >> i != 0;
        }
    }

    /// Read a port of the upper group, by the lowest 4 bits of its address
    pub fn read_synth(&mut self, port: u8) -> u8 {
        match port & 0xF {
            synth_port::MIDI_CONTROL => self.midi.status(),
            synth_port::MIDI_DATA => {
                self.midi.last = self.midi.received.take().unwrap_or(self.midi.last);
                self.midi.last
            }
            synth_port::VOICE => self.voice,
            synth_port::REGISTER => self.last_written,
            synth_port::DATA_LOW => self.read_register(false),
            synth_port::DATA_HIGH => self.read_register(true),
            // The memory does not answer while the chip is held in reset
            synth_port::MEMORY if self.runs() => self.memory[self.address as usize],
            _ => 0xFF,
        }
    }

    pub fn write_synth(&mut self, port: u8, v: u8) {
        if (synth_port::VOICE..=synth_port::MEMORY).contains(&(port & 0xF)) {
            self.last_written = v;
        }
        match port & 0xF {
            synth_port::MIDI_CONTROL => self.midi.write_control(v),
            synth_port::MIDI_DATA => self.midi.write(v, self.mix & mix::MIDI_LOOP != 0),
            synth_port::VOICE => self.voice = v & 0x1F,
            synth_port::REGISTER => {
                self.register = v;
                if v == register::IRQ_SOURCE | register::READ {
                    let source = self.take_irq_source();
                    self.irq_source = Some(source);
                }
            }
            synth_port::DATA_LOW => self.write_register(false, v),
            synth_port::DATA_HIGH => self.write_register(true, v),
            synth_port::MEMORY if self.runs() => self.memory[self.address as usize] = v,
            _ => {}
        }
    }

    fn runs(&self) -> bool {
        self.reset & reset::RUN != 0
    }

    /// Registers with 8 bits are the high half
    fn read_register(&mut self, high: bool) -> u8 {
        let voice = &self.voices[self.voice as usize];
        let own = self.register.wrapping_sub(register::READ);
        if let Some(word) = voice.word(own) {
            return word.to_le_bytes()[high as usize];
        }
        if !high {
            return 0;
        }
        match own {
            register::CONTROL => return voice.control,
            register::RAMP_RATE => return voice.ramp_rate,
            register::RAMP_START => return voice.ramp_start,
            register::RAMP_END => return voice.ramp_end,
            register::PAN => return voice.pan,
            register::RAMP_CONTROL => return voice.ramp_control,
            register::ACTIVE_VOICES => return 0xC0 | (self.active_voices - 1),
            register::IRQ_SOURCE => {
                // One that is read again tells of the next voice
                let source = self.irq_source.take();
                return source.unwrap_or_else(|| self.take_irq_source());
            }
            _ => {}
        }
        match self.register {
            register::DMA_CONTROL => {
                let ended = std::mem::take(&mut self.dma_ended);
                let ended = if ended { dma::ENDED } else { 0 };
                self.dma_control & !(dma::INVERT | dma::WIDE_SAMPLES) | ended
            }
            register::TIMER_CONTROL => self.timer_control,
            register::RESET => self.reset,
            _ => 0,
        }
    }

    fn write_register(&mut self, high: bool, v: u8) {
        let voice = &mut self.voices[self.voice as usize];
        match self.register {
            register::DMA_ADDRESS => {
                self.dma_address = set_half(self.dma_address as u32, 0, high, v) as u16;
                return;
            }
            register::MEMORY_LOW => {
                self.address = set_half(self.address, 0, high, v);
                return;
            }
            register if voice.word(register).is_some() => {
                voice.write_word(register, high, v);
                return;
            }
            _ if !high => return,
            _ => {}
        }
        match self.register {
            register::CONTROL => voice.control = written_control(v),
            register::RAMP_RATE => voice.ramp_rate = v,
            register::RAMP_START => voice.ramp_start = v,
            register::RAMP_END => voice.ramp_end = v,
            register::PAN => voice.pan = v & 0xF,
            register::RAMP_CONTROL => voice.ramp_control = written_control(v),
            register::ACTIVE_VOICES => {
                self.active_voices = ((v & 0x1F) + 1).max(FEWEST_VOICES);
                self.last_source %= self.active_voices;
                self.phase = 0;
            }
            register::DMA_CONTROL => self.write_dma_control(v),
            register::MEMORY_HIGH => {
                self.address = self.address & 0xFFFF | (v as u32 & 0xF) << 16;
            }
            register::TIMER_CONTROL => {
                self.timer_control = v;
                for (i, timer) in self.timers.iter_mut().enumerate() {
                    timer.irq &= v & 4 << i != 0;
                }
            }
            register::TIMER_1 => self.timers[0].load = v,
            register::TIMER_2 => self.timers[1].load = v,
            register::RESET => {
                self.reset = v & 0x07;
                if !self.runs() {
                    self.reset_chip();
                }
            }
            _ => {}
        }
    }

    /// What the reset register stops. The registers of the voices and the
    /// memory stay as they are.
    fn reset_chip(&mut self) {
        self.reset = 0;
        self.dma_control = 0;
        self.dma_ended = false;
        self.timer_control = 0;
        self.midi = MidiPort::default();
        self.irq_source = None;
        for timer in &mut self.timers {
            *timer = Timer {
                load: timer.load,
                ..Timer::default()
            };
        }
        for voice in &mut self.voices {
            voice.control &= !control::IRQ;
            voice.ramp_control &= !control::IRQ;
        }
    }

    fn write_dma_control(&mut self, v: u8) {
        let started = v & dma::ENABLE != 0 && self.dma_control & dma::ENABLE == 0;
        self.dma_control = v;
        if !started {
            return;
        }
        let address = (self.dma_address as u32) << 4;
        self.dma_position = if v & dma::WIDE_CHANNEL != 0 {
            address & 0xC_0000 | (address & 0x1_FFFF) << 1
        } else {
            address
        };
        self.dma_time = 0;
    }

    fn advance_dma(&mut self, ns: u64, host: &mut dyn UltrasoundHost) {
        let channel = DMA_CHANNELS[self.dma_latch as usize & 7];
        if self.dma_control & dma::ENABLE == 0 || channel == 0 || self.mix & mix::LATCHES == 0 {
            return;
        }
        let divider = 1 + (self.dma_control as u64 >> 3 & 3);
        let period = 1_000_000_000 * divider;
        self.dma_time += ns * dma::RATE;
        while self.dma_time >= period {
            let Some(ended) = self.dma_cycle(channel, host) else {
                // The system has not set up its side yet
                self.dma_time = 0;
                return;
            };
            self.dma_time -= period;
            if ended {
                self.dma_control &= !dma::ENABLE;
                self.dma_ended = true;
                return;
            }
        }
    }

    /// One cycle; whether it was the last one
    fn dma_cycle(&mut self, channel: u8, host: &mut dyn UltrasoundHost) -> Option<bool> {
        let bytes = if channel > 3 { 2 } else { 1 };
        let at = |i| ((self.dma_position + i) & ADDRESS_MASK) as usize;
        let ended = if self.dma_control & dma::FROM_CARD != 0 {
            let mut word = [0; 2];
            for (i, byte) in word.iter_mut().enumerate().take(bytes) {
                *byte = self.memory[at(i as u32)];
            }
            host.dma_write(channel, u16::from_le_bytes(word))?
        } else {
            let (word, ended) = host.dma_read(channel)?;
            for (i, mut byte) in word.to_le_bytes().into_iter().enumerate().take(bytes) {
                let at = at(i as u32);
                let has_sign = self.dma_control & dma::WIDE_SAMPLES == 0 || at & 1 == 1;
                if self.dma_control & dma::INVERT != 0 && has_sign {
                    byte ^= 0x80;
                }
                self.memory[at] = byte;
            }
            ended
        };
        self.dma_position = (self.dma_position + bytes as u32) & ADDRESS_MASK;
        Some(ended)
    }

    fn advance_timers(&mut self, ns: u64) {
        const PERIOD: u64 = 80_000;
        self.timer_time += ns;
        while self.timer_time >= PERIOD {
            self.timer_time -= PERIOD;
            self.ticks = self.ticks.wrapping_add(1);
            self.timers[0].clock(self.timer_control & 0x04 != 0);
            if self.ticks.is_multiple_of(4) {
                self.timers[1].clock(self.timer_control & 0x08 != 0);
            }
        }
    }

    /// Time has passed
    pub fn advance(&mut self, ns: u64, host: &mut dyn UltrasoundHost) {
        self.advance_dma(ns, host);
        self.advance_timers(ns);
        self.midi.sending = self.midi.sending.saturating_sub(ns);
        self.frame_time += ns * VOICES_PER_SECOND;
        // The number of voices is also the time that a frame takes.
        let period = self.active_voices as u64 * 1_000_000_000;
        while self.frame_time >= period {
            self.frame_time -= period;
            let frame = if self.runs() {
                self.next_frame()
            } else {
                [0; 2]
            };
            self.previous = std::mem::replace(&mut self.frame, frame);
            self.queue_output();
        }
    }

    fn next_frame(&mut self) -> [i16; 2] {
        self.frames = self.frames.wrapping_add(1);
        let mut sum = [0; 2];
        for voice in &mut self.voices[..self.active_voices as usize] {
            // One that is stopped still holds its sample
            let out = voice.output(&self.memory);
            sum = [sum[0] + out[0], sum[1] + out[1]];
            voice.advance(self.frames);
        }
        let heard = self.reset & reset::DAC != 0 && self.mix & mix::LINE_OUT_OFF == 0;
        if !heard {
            return [0; 2];
        }
        sum.map(|v| (v >> 8).clamp(i16::MIN as i64, i16::MAX as i64) as i16)
    }

    /// Frames of the output between the last two of the card
    fn queue_output(&mut self) {
        let length = self.active_voices;
        while self.phase < length {
            let frame = std::array::from_fn(|side| {
                let [from, to] = [self.previous[side], self.frame[side]].map(i32::from);
                (from + (to - from) * self.phase as i32 / length as i32) as i16
            });
            if self.queue.len() == QUEUE {
                self.queue.pop_front();
            }
            self.queue.push_back(frame);
            self.phase += FEWEST_VOICES;
        }
        self.phase -= length;
    }

    /// The next frame at [`OUTPUT_RATE`], if there is one
    pub fn output(&mut self) -> [i16; 2] {
        self.queue.pop_front().unwrap_or_default()
    }

    /// Drop the oldest frames that wait for [`output`](Self::output) if there
    /// are more than `count`, which would only be a delay
    pub fn limit_waiting(&mut self, count: usize) {
        let excess = self.queue.len().saturating_sub(count);
        self.queue.drain(..excess);
    }

    /// Whether the memory has the size that the card needs, for a saved state
    pub fn is_valid(&self) -> bool {
        self.memory.len() == MEMORY
            && (FEWEST_VOICES..=32).contains(&self.active_voices)
            && self.voice < 32
            && self.address <= ADDRESS_MASK
            && self.voices.iter().all(|v| v.volume < 0x1000 && v.pan < 16)
    }
}

#[cfg(test)]
#[path = "ultrasound_tests.rs"]
mod tests;

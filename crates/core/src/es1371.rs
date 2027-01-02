//! Ensoniq ES1371 (AudioPCI 97), a sound controller for the PCI bus with an
//! [AC '97 codec](crate::ac97)
//!
//! Two outputs and one input move samples between the memory and the codec by
//! themselves (bus master), each with its own rate. The system maps the 64 ports where
//! the base address register of [`pci_function`] says, and connects interrupt pin A of
//! the slot, see [`PciDevice`].
//!
//! - Each channel has an address and a length in the memory, where it goes round, and 64
//!   bytes of its own that are filled up by 32 at a time.
//! - Each channel counts the samples that it has played or recorded. After as many as
//!   software wants it raises the interrupt, and goes on or stops. Software clears the
//!   interrupt by turning it off and on again in the serial control register.
//! - The converter of the rates is set up through words of its memory. An output steps
//!   through its samples 16 times finer than they are, at 48 kHz, so the step in 1/32768
//!   is the rate / 3000. The input divides the other way round.
//!
//! The sound comes out with [`OUTPUT_RATE`] and straight lines between the samples,
//! where the chip has a filter.
//!
//! Windows XP and Linux (`snd-ens1371`) have a driver for it.
//!
//! # Not implemented
//! - Recording gives silence.
//! - What is sent to the MIDI port goes nowhere, and nothing comes in.
//! - The events that let a driver imitate a Sound Blaster, the digital input, the
//!   joystick port, and offsets into a sample at the start and the end of a loop
//!
//! # References
//! - Ensoniq: AudioPCI 97 ES1371 specification, revision 1.1 (1997)
//! - FreeBSD: `sys/dev/sound/pci/es137x.c` (BSD license), for the numbers that the
//!   converter gets for a rate, and for the state in its register that software waits
//!   for. The specification leaves both open. None of the code is here.

use crate::ac97::Ac97;
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{Master, PciDevice};
use std::collections::VecDeque;

/// Frames per second of [`Es1371::output`]
pub const OUTPUT_RATE: u64 = 44_100;

const ENSONIQ: u16 = 0x1274;
const DEVICE: u16 = 0x1371;
/// Where the registers for the power level are in the configuration space
const POWER: usize = 0xDC;

/// Registers of 32 bits, by their offset
mod register {
    pub const CONTROL: usize = 0x00;
    pub const STATUS: usize = 0x04;
    pub const UART: usize = 0x08;
    pub const PAGE: usize = 0x0C;
    pub const CONVERTER: usize = 0x10;
    pub const CODEC: usize = 0x14;
    pub const LEGACY: usize = 0x18;
    pub const SERIAL: usize = 0x20;
    /// The first of three
    pub const COUNT: usize = 0x24;
    /// The first of four that show a page of the memory
    pub const MEMORY: usize = 0x30;
}

/// Bits of the control register
mod control {
    pub const UART: u32 = 1 << 3;
    pub const POWER_INTERRUPT: u32 = 1 << 12;
    /// The input does not write to the memory
    pub const NO_RECORDING: u32 = 1 << 13;
    /// Those that software can change
    pub const WRITABLE: u32 = 0x030F_FFFF;
}

/// Bits of the serial control register. The channels are 0 and 1, the outputs, and 2.
mod serial {
    pub const WRITABLE: u32 = 0x007F_FFFF;
    pub const RELOAD: u32 = 1 << 7;
    pub fn has_16_bits(channel: usize) -> u32 {
        2 << (channel * 2)
    }
    pub fn is_stereo(channel: usize) -> u32 {
        1 << (channel * 2)
    }
    pub fn interrupt(channel: usize) -> u32 {
        1 << (8 + channel)
    }
    /// An output holds its last sample
    pub fn pause(channel: usize) -> u32 {
        1 << (11 + channel)
    }
    pub fn stops(channel: usize) -> u32 {
        1 << (13 + channel)
    }
}

/// Bits of the register of the converter
mod converter {
    pub const WRITE: u32 = 1 << 24;
    pub const OFF: u32 = 1 << 22;
    /// Everything that stays: also which channels stand still
    pub const KEPT: u32 = 0x0078_0000;
    pub fn freeze(channel: usize) -> u32 {
        1 << (21 - channel)
    }
}

/// In the legacy register: software raises the interrupt itself
const FORCE_INTERRUPT: u32 = 1 << 24;

const CODEC_READ: u32 = 1 << 23;
const CODEC_READY: u32 = 1 << 31;

const INPUT: usize = 2;
/// Where the registers of the channels are in the memory of the converter
const CONVERTER_REGISTERS: [usize; 3] = [0x70, 0x74, 0x78];
/// Volumes of the outputs, left and right: 1.0 is this
const CONVERTER_VOLUMES: usize = 0x7C;
const VOLUME_ONE: f32 = 4096.0;

/// Bytes that a channel moves at once, and that it has room for
const BURST: usize = 32;
const FIFO: usize = 64;
/// Frames that wait for [`Es1371::output`]: a quarter of a second
const QUEUE: usize = 11_025;

/// Where a channel is in the memory
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Buffer {
    address: u32,
    /// The upper half: 32 bit words that have been moved, the lower half: how many there
    /// are, less one
    size: u32,
}

impl Buffer {
    /// The address of the next word, and go on to the one after it
    fn step(&mut self) -> u64 {
        let (done, last) = (self.size >> 16, self.size & 0xFFFF);
        let address = self.address.wrapping_add(done * 4);
        let next = if done >= last { 0 } else { done + 1 };
        self.size = next << 16 | last;
        address as u64
    }
}

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Channel {
    buffer: Buffer,
    /// Samples for each interrupt, less one
    count: u16,
    /// Samples that are left, less one
    left: u16,
    /// Bytes from the memory, or on their way to it
    fifo: VecDeque<u8>,
    /// All samples are played and the channel does not go round.
    has_ended: bool,
    /// Its interrupt is waiting
    interrupt: bool,
    /// Time since the last sample, in parts that depend on the rate
    phase: u64,
    /// The last two samples, left and right
    before: [i16; 2],
    now: [i16; 2],
}

/// The chip and its codec
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Es1371 {
    codec: Ac97,
    control: u32,
    serial: u32,
    page: u32,
    legacy: u32,
    /// The bits of the register that stay, and the address
    converter: u32,
    /// The memory of the converter, in words of 16 bits
    converter_memory: Vec<u16>,
    /// Counts the reads of the register: the converter goes through its states
    converter_state: u8,
    /// What the last access to the codec has read
    codec_answer: u32,
    channels: [Channel; 3],
    /// Bytes that have come in from MIDI: none, but software may write here
    uart_memory: [u32; 10],
    uart_control: u8,
    /// The power level in the configuration space
    power: u8,
    /// Time since the last frame, in 1/OUTPUT_RATE ns
    time: u64,
    /// Volumes of the codec for the outputs together, and for the CD-ROM drive
    gains: [[f32; 2]; 2],
    /// Frames that nobody has taken yet
    queue: VecDeque<[i16; 2]>,
}

/// The configuration space of the card as it is after a reset
pub fn pci_function() -> Function {
    let identity = Identity {
        vendor: ENSONIQ,
        device: DEVICE,
        // Sound
        class: 0x04_0100,
        revision: 0x02,
    };
    let mut function = Function::new(identity).with_bar(0, Region::Io { size: 64 });
    // Its ports and its access to the memory can be turned on, and system errors.
    function.set_writable(0x04, &[0x05, 0x01]);
    // Slow address decoding, and a list of capabilities
    function.set(0x06, &[0x10, 0x04]);
    function.set(0x2C, &ENSONIQ.to_le_bytes());
    function.set(0x2E, &DEVICE.to_le_bytes());
    function.set(0x34, &[POWER as u8]);
    // Interrupt pin A, and the times that it wants the bus for and waits for it at most
    function.set(0x3D, &[1, 0x0C, 0x80]);
    // Power management: the last in the list, what it can, and level 0
    function.set(POWER, &[0x01, 0x00, 0x31, 0x6C, 0x00]);
    function.set_writable(POWER + 4, &[0x03, 0x01]);
    function
}

impl Default for Es1371 {
    fn default() -> Self {
        Self::new()
    }
}

impl Es1371 {
    pub fn new() -> Self {
        Self {
            codec: Ac97::new(),
            control: 0,
            serial: 0,
            page: 0,
            legacy: 0,
            converter: 0,
            converter_memory: vec![0; 128],
            converter_state: 0,
            codec_answer: 0,
            channels: Default::default(),
            uart_memory: [0; 10],
            uart_control: 0,
            power: 0,
            time: 0,
            gains: [[0.0; 2]; 2],
            queue: VecDeque::new(),
        }
    }

    /// Whether a loaded state makes sense
    pub fn is_valid(&self) -> bool {
        let has_room = self
            .channels
            .iter()
            .all(|channel| channel.fifo.len() <= FIFO);
        self.codec.is_valid() && self.converter_memory.len() == 128 && has_room
    }

    fn is_on(&self, channel: usize) -> bool {
        self.control & 1 << (6 - channel) != 0
    }

    /// The bits of the status register for what is waiting
    fn waiting(&self) -> u32 {
        let has_uart = self.control & control::UART != 0 && self.uart_control & 0x60 == 0x20;
        let level = self.control >> 8 & 3;
        let has_power = self.control & control::POWER_INTERRUPT != 0 && level != self.power as u32;
        let [first, second, input] = &self.channels;
        input.interrupt as u32
            | (second.interrupt as u32) << 1
            | (first.interrupt as u32) << 2
            | (has_uart as u32) << 3
            | (has_power as u32) << 5
    }

    /// The interrupt pin
    pub fn irq(&self) -> bool {
        self.waiting() != 0 || self.legacy & FORCE_INTERRUPT != 0
    }

    // --------------------------------------------------------------
    // Registers
    // --------------------------------------------------------------

    fn read(&mut self, register: usize) -> u32 {
        match register {
            // The pins for general use are pulled up, or low where software says so.
            register::CONTROL => self.control | 0xFC00_0000 | (self.control & 0x000F_0000) << 4,
            register::STATUS => {
                let waiting = self.waiting();
                0x7FFF_FEC0 | waiting | ((waiting != 0) as u32) << 31
            }
            register::UART => {
                let sends = self.uart_control & 0x60 == 0x20;
                // It is always ready to send.
                0x0200 | (sends as u32) << 10
            }
            register::PAGE => self.page,
            register::CONVERTER => {
                self.converter_state = (self.converter_state + 1) & 7;
                let data = self.converter_memory[self.converter as usize >> 25];
                self.converter | (self.converter_state as u32) << 16 | data as u32
            }
            register::CODEC => self.codec_answer,
            // Nothing was caught.
            register::LEGACY => self.legacy & 0xFFFF_0000 | 0xF801,
            register::SERIAL => self.serial | 0xFF80_0000,
            0x24 | 0x28 | 0x2C => {
                let channel = &self.channels[(register - register::COUNT) / 4];
                (channel.left as u32) << 16 | channel.count as u32
            }
            register::MEMORY.. => self.memory_word(register).map_or(0, |word| *word),
            _ => u32::MAX,
        }
    }

    /// A word of the memory of the chip that software sees at the register
    fn memory_word(&mut self, register: usize) -> Option<&mut u32> {
        let at = register >> 2 & 3;
        let [first, second, input] = &mut self.channels;
        match (self.page & 15, at) {
            (0x0C, 0) => Some(&mut first.buffer.address),
            (0x0C, 1) => Some(&mut first.buffer.size),
            (0x0C, 2) => Some(&mut second.buffer.address),
            (0x0C, 3) => Some(&mut second.buffer.size),
            (0x0D, 0) => Some(&mut input.buffer.address),
            (0x0D, 1) => Some(&mut input.buffer.size),
            (0x0D, _) => Some(&mut self.uart_memory[at - 2]),
            (0x0E, _) => Some(&mut self.uart_memory[2 + at]),
            (0x0F, _) => Some(&mut self.uart_memory[6 + at]),
            // The samples that are on their way
            _ => None,
        }
    }

    /// Write some bytes of a register, those that `mask` has.
    fn write(&mut self, register: usize, value: u32, mask: u32) {
        let merge = |old: u32| old & !mask | value & mask;
        let is_whole = mask == u32::MAX;
        match register {
            register::CONTROL => {
                let before = self.control;
                self.control = merge(before) & control::WRITABLE;
                for (i, channel) in self.channels.iter_mut().enumerate() {
                    let enable = 1 << (6 - i);
                    if self.control & !before & enable != 0 {
                        channel.left = channel.count;
                        channel.has_ended = false;
                        channel.fifo.clear();
                        channel.phase = 0;
                    }
                }
            }
            register::UART => {
                if mask & 0xFF00 != 0 {
                    self.uart_control = (value >> 8) as u8;
                }
            }
            register::PAGE => self.page = merge(self.page) & 15,
            register::CONVERTER if is_whole => {
                let address = value & 0xFE00_0000;
                self.converter = address | value & converter::KEPT;
                if value & converter::WRITE != 0 {
                    self.converter_memory[address as usize >> 25] = value as u16;
                }
            }
            register::CODEC if is_whole => {
                let number = (value >> 16) as u8 & 0x7F;
                self.codec_answer = value & 0x00FF_0000;
                if value & CODEC_READ != 0 {
                    self.codec_answer |= CODEC_READY | self.codec.read(number) as u32;
                } else {
                    self.codec.write(number, value as u16);
                    self.gains = self.codec.output_gains();
                }
            }
            register::LEGACY => self.legacy = merge(self.legacy),
            register::SERIAL => {
                let before = self.serial;
                self.serial = merge(before) & serial::WRITABLE;
                for (i, channel) in self.channels.iter_mut().enumerate() {
                    channel.interrupt &= self.serial & serial::interrupt(i) != 0;
                }
                if self.serial & !before & serial::RELOAD != 0 {
                    self.channels[0].left = self.channels[0].count;
                }
            }
            0x24 | 0x28 | 0x2C => {
                let channel = &mut self.channels[(register - register::COUNT) / 4];
                channel.count = merge(channel.count as u32) as u16;
            }
            register::MEMORY.. if is_whole => {
                if let Some(word) = self.memory_word(register) {
                    *word = value;
                }
            }
            _ => {}
        }
    }

    // --------------------------------------------------------------
    // Sound
    // --------------------------------------------------------------

    /// How much `phase` of the channel grows for each frame of the output, and how much
    /// it is from one sample to the next. None if it stands still.
    fn speed(&self, channel: usize) -> Option<(u64, u64)> {
        let stops = converter::OFF | converter::freeze(channel);
        if self.converter & stops != 0 {
            return None;
        }
        let words = &self.converter_memory[CONVERTER_REGISTERS[channel]..][..4];
        let step = (words[1] as u64 >> 10) << 15 | words[3] as u64 & 0x7FFF;
        if step == 0 {
            return None;
        }
        if channel == INPUT {
            let parts = words[0] as u64 >> 4 & 31;
            return (parts != 0).then_some(((48_000 * parts) << 15, step * OUTPUT_RATE));
        }
        Some((step * 3000, OUTPUT_RATE << 15))
    }

    /// Bytes of a sample, for both sides together
    fn frame_bytes(&self, channel: usize) -> usize {
        let has_16_bits = self.serial & serial::has_16_bits(channel) != 0;
        let is_stereo = self.serial & serial::is_stereo(channel) != 0;
        1 << (has_16_bits as usize + is_stereo as usize)
    }

    /// One sample of a channel has gone by.
    fn count_sample(&mut self, channel: usize) {
        let has_interrupt = self.serial & serial::interrupt(channel) != 0;
        let stops = self.serial & serial::stops(channel) != 0;
        let channel = &mut self.channels[channel];
        if channel.left != 0 {
            channel.left -= 1;
            return;
        }
        channel.interrupt |= has_interrupt;
        channel.has_ended = stops;
        if !stops {
            channel.left = channel.count;
        }
    }

    /// Take the next sample of an output. False if the memory is not there.
    fn play(&mut self, number: usize, memory: &mut Master) -> bool {
        let bytes = self.frame_bytes(number);
        let has_16_bits = self.serial & serial::has_16_bits(number) != 0;
        let channel = &mut self.channels[number];
        if channel.fifo.len() <= FIFO - BURST {
            if let Some(memory) = memory {
                for _ in 0..BURST / 4 {
                    let mut word = [0; 4];
                    memory.read_memory(channel.buffer.step(), &mut word);
                    channel.fifo.extend(word);
                }
            }
        }
        if channel.fifo.len() < bytes {
            return false;
        }
        let mut data = [0; 4];
        for byte in &mut data[..bytes] {
            *byte = channel.fifo.pop_front().unwrap_or(0);
        }
        let size = 1 + has_16_bits as usize;
        let side = |at: usize| match has_16_bits {
            true => i16::from_le_bytes([data[at], data[at + 1]]),
            false => ((data[at] ^ 0x80) as i8 as i16) << 8,
        };
        let right = if bytes > size { size } else { 0 };
        channel.before = channel.now;
        channel.now = [side(0), side(right)];
        self.count_sample(number);
        true
    }

    /// Record a sample: silence. False if the memory is not there.
    fn record(&mut self, memory: &mut Master) -> bool {
        let has_16_bits = self.serial & serial::has_16_bits(INPUT) != 0;
        let bytes = self.frame_bytes(INPUT);
        let channel = &mut self.channels[INPUT];
        if channel.fifo.len() >= BURST {
            if self.control & control::NO_RECORDING == 0 {
                let Some(memory) = memory else {
                    return false;
                };
                for word in channel.fifo.make_contiguous()[..BURST].chunks(4) {
                    memory.write_memory(channel.buffer.step(), word);
                }
            }
            channel.fifo.drain(..BURST);
        }
        let silence = if has_16_bits { 0 } else { 0x80 };
        channel.fifo.extend(std::iter::repeat_n(silence, bytes));
        self.count_sample(INPUT);
        true
    }

    /// Let a channel go on for the time of a frame of the output.
    fn step(&mut self, number: usize, memory: &mut Master) {
        let is_paused = number != INPUT && self.serial & serial::pause(number) != 0;
        if !self.is_on(number) || is_paused || self.channels[number].has_ended {
            return;
        }
        let Some((step, sample)) = self.speed(number) else {
            return;
        };
        self.channels[number].phase += step;
        while self.channels[number].phase >= sample {
            let goes_on = match number {
                INPUT => self.record(memory),
                _ => self.play(number, memory),
            };
            if !goes_on || self.channels[number].has_ended {
                self.channels[number].phase = 0;
                self.channels[number].before = self.channels[number].now;
                return;
            }
            self.channels[number].phase -= sample;
        }
    }

    /// What an output sounds like now
    fn level(&self, number: usize) -> [f32; 2] {
        // The second can hold its last sample when it is switched off.
        let channel = &self.channels[number];
        let holds = number == 1 && self.serial & 1 << 6 != 0 && channel.has_ended;
        if !self.is_on(number) && !holds {
            return [0.0; 2];
        }
        let part = match self.speed(number) {
            Some((_, sample)) => (channel.phase as f32 / sample as f32).min(1.0),
            None => 1.0,
        };
        std::array::from_fn(|side| {
            let (before, now) = (channel.before[side] as f32, channel.now[side] as f32);
            let volume = self.converter_memory[CONVERTER_VOLUMES + number * 2 + side] as i16;
            (before + (now - before) * part) * volume as f32 / VOLUME_ONE
        })
    }

    fn make_frame(&mut self, memory: &mut Master) {
        for channel in 0..3 {
            self.step(channel, memory);
        }
        let (first, second) = (self.level(0), self.level(1));
        if self.queue.len() == QUEUE {
            self.queue.pop_front();
        }
        let limit = |v: f32| v.clamp(i16::MIN as f32, i16::MAX as f32);
        self.queue.push_back(std::array::from_fn(|side| {
            limit(limit(first[side] + second[side]) * self.gains[0][side]) as i16
        }));
    }

    /// The next frame at [`OUTPUT_RATE`], if there is one, with the sound of the CD-ROM
    /// drive that is connected to the codec
    pub fn output(&mut self, cd: [i16; 2]) -> [i16; 2] {
        let frame = self.queue.pop_front().unwrap_or_default();
        std::array::from_fn(|side| {
            // A cast stays in the range.
            (frame[side] as f32 + cd[side] as f32 * self.gains[1][side]) as i16
        })
    }

    /// Drop the oldest frames that wait for [`output`](Self::output) if there are more
    /// than `count`, which would only be a delay.
    pub fn limit_waiting(&mut self, count: usize) {
        let excess = self.queue.len().saturating_sub(count);
        self.queue.drain(..excess);
    }
}

impl PciDevice for Es1371 {
    fn configured(&mut self, function: &Function) {
        self.power = function.read(POWER as u8 + 4) & 3;
    }

    fn read_ports(&mut self, _region: usize, offset: u32, data: &mut [u8]) {
        let offset = offset as usize;
        let mut value = [0xFF; 4];
        let mut register = usize::MAX;
        for (at, byte) in (offset..).zip(data) {
            if at & 0x3C != register {
                register = at & 0x3C;
                value = self.read(register).to_le_bytes();
            }
            *byte = value[at & 3];
        }
    }

    fn write_ports(&mut self, _region: usize, offset: u32, data: &[u8], _memory: Master) {
        let (mut at, end) = (offset as usize, offset as usize + data.len());
        while at < end {
            let register = at & 0x3C;
            let (mut value, mut mask) = (0, 0);
            while at < end && at & 0x3C == register {
                let shift = 8 * (at as u32 & 3);
                value |= (data[at - offset as usize] as u32) << shift;
                mask |= 0xFF << shift;
                at += 1;
            }
            self.write(register, value, mask);
        }
    }

    fn advance(&mut self, ns: u64, mut memory: Master) {
        self.time += ns * OUTPUT_RATE;
        while self.time >= 1_000_000_000 {
            self.time -= 1_000_000_000;
            self.make_frame(&mut memory);
        }
    }

    fn interrupts(&self) -> u8 {
        self.irq() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pci_device::DeviceMemory;
    use crate::sound_check::assert_tone;

    struct Memory(Vec<u8>);

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            data.copy_from_slice(&self.0[address as usize..][..data.len()]);
        }
        fn write_memory(&mut self, address: u64, data: &[u8]) {
            self.0[address as usize..][..data.len()].copy_from_slice(data);
        }
    }

    struct Machine {
        chip: Es1371,
        memory: Memory,
    }

    const SECOND_NS: u64 = 1_000_000_000;

    impl Machine {
        /// With all volumes open and the outputs at 48 kHz
        fn new() -> Self {
            let mut machine = Self {
                chip: Es1371::new(),
                memory: Memory(vec![0; 0x1_0000]),
            };
            machine.write(0x14, 0x0002_0000);
            machine.write(0x14, 0x0018_0808);
            for volume in 0x7C..0x80 {
                machine.convert(volume, 0x1000);
            }
            machine.set_rate(0, 48_000);
            machine.set_rate(1, 48_000);
            machine
        }

        fn write(&mut self, offset: u32, value: u32) {
            self.chip
                .write_ports(0, offset, &value.to_le_bytes(), Some(&mut self.memory));
        }

        fn read(&mut self, offset: u32) -> u32 {
            let mut data = [0; 4];
            self.chip.read_ports(0, offset, &mut data);
            u32::from_le_bytes(data)
        }

        /// Write to the memory of the converter.
        fn convert(&mut self, address: u32, value: u32) {
            self.write(0x10, address << 25 | 1 << 24 | value);
        }

        fn set_rate(&mut self, channel: u32, rate: u32) {
            let step = (rate << 15) / 3000;
            self.convert(0x71 + channel * 4, step >> 5 & 0xFC00);
            self.convert(0x73 + channel * 4, step & 0x7FFF);
        }

        /// Give a channel its place in the memory.
        fn set_buffer(&mut self, channel: u32, address: u32, bytes: u32) {
            self.write(0x0C, 0x0C + channel / 2);
            self.write(0x30 + channel % 2 * 8, address);
            self.write(0x34 + channel % 2 * 8, bytes / 4 - 1);
        }

        fn pass(&mut self, ns: u64) {
            self.chip.advance(ns, Some(&mut self.memory));
        }

        fn frames(&mut self, count: usize) -> Vec<[i16; 2]> {
            (0..count).map(|_| self.chip.output([0; 2])).collect()
        }
    }

    #[test]
    fn an_output_plays_from_the_memory_and_goes_round() {
        let mut machine = Machine::new();
        // 1 kHz: 48 samples with 16 bits and two sides, the right one half as loud
        for i in 0..48 {
            let v = (i as f32 / 48.0 * std::f32::consts::TAU).sin() * 16_000.0;
            let at = 0x1000 + i * 4;
            machine.memory.0[at..at + 2].copy_from_slice(&(v as i16).to_le_bytes());
            machine.memory.0[at + 2..at + 4].copy_from_slice(&(v as i16 / 2).to_le_bytes());
        }
        machine.set_buffer(1, 0x1000, 48 * 4);
        machine.write(0x28, 23);
        machine.write(0x20, 0x0C | 1 << 9);
        machine.write(0x00, 1 << 5);
        machine.pass(SECOND_NS / 10);
        let frames = machine.frames(4410);
        let loudest = |side: usize| frames.iter().map(|frame| frame[side]).max().unwrap();
        assert!((15_800..=16_000).contains(&loudest(0)), "{}", loudest(0));
        assert!((7_900..=8_000).contains(&loudest(1)), "{}", loudest(1));
        // As many waves as there should be in a tenth of a second
        let rises = frames.windows(2).filter(|w| w[0][0] < 0 && w[1][0] >= 0);
        assert!((99..=100).contains(&rises.count()));
        // Its interrupt waits
        assert_eq!(machine.read(0x04), 0xFFFF_FEC2);
        assert!(machine.chip.irq());
        machine.write(0x20, 0x0C);
        assert_eq!(machine.read(0x04), 0x7FFF_FEC0);
        machine.write(0x20, 0x0C | 1 << 9);
        assert!(!machine.chip.irq());
        machine.pass(SECOND_NS / 1000);
        assert!(machine.chip.irq());
    }

    /// The driver of Creative for Windows 98 tries it so, and turns the card off if nothing
    /// comes.
    #[test]
    fn software_can_raise_the_interrupt() {
        let mut machine = Machine::new();
        machine.chip.write_ports(0, 0x1B, &[1], None);
        assert!(machine.chip.irq());
        // No part of the chip has asked for it.
        assert_eq!(machine.read(0x04), 0x7FFF_FEC0);
        machine.chip.write_ports(0, 0x1B, &[0], None);
        assert!(!machine.chip.irq());
    }

    #[test]
    fn interrupts_come_after_the_samples_that_software_wants() {
        for (rate, format, bytes) in [(8000, 0, 1), (22_050, 1, 2), (44_100, 3, 4)] {
            let mut machine = Machine::new();
            machine.set_rate(0, rate);
            machine.set_buffer(0, 0x2000, 0x800);
            machine.write(0x24, 99);
            machine.write(0x20, format | 1 << 8);
            machine.write(0x00, 1 << 6);
            assert_eq!(machine.read(0x24), 99 << 16 | 99);
            let period = SECOND_NS * 100 / rate as u64;
            machine.pass(period - 100_000);
            assert!(!machine.chip.irq(), "{rate}");
            machine.pass(200_000);
            assert!(machine.chip.irq(), "{rate}");
            assert_eq!(machine.read(0x04) & 7, 4);
            // What it has moved is up to 64 bytes ahead.
            let moved = (machine.read(0x34) >> 16) * 4;
            let played = 100 * bytes;
            assert!((played..=played + 72).contains(&moved), "{moved} {played}");
        }
    }

    #[test]
    fn a_channel_can_stop_and_pause() {
        let mut machine = Machine::new();
        machine.memory.0[0x1000..0x1100].fill(0xC0);
        machine.set_buffer(0, 0x1000, 0x100);
        machine.write(0x24, 9);
        // Stops at the end, 8 bits, one side
        machine.write(0x20, 1 << 13 | 1 << 8);
        machine.write(0x00, 1 << 6);
        machine.pass(SECOND_NS / 100);
        // It holds the last sample.
        assert_eq!(*machine.frames(441).last().unwrap(), [0x4000; 2]);
        assert_eq!(machine.read(0x24), 9);
        machine.write(0x20, 0);
        machine.write(0x20, 1 << 13 | 1 << 8);
        machine.pass(SECOND_NS / 100);
        assert!(!machine.chip.irq());
        // Off and on again
        machine.write(0x00, 0);
        machine.pass(SECOND_NS / 1000);
        assert_eq!(*machine.frames(441 + 44).last().unwrap(), [0; 2]);
        machine.write(0x00, 1 << 6);
        machine.write(0x20, 1 << 11 | 1 << 8);
        machine.pass(SECOND_NS / 100);
        assert!(!machine.chip.irq());
        machine.write(0x20, 1 << 8);
        machine.pass(SECOND_NS / 100);
        assert!(machine.chip.irq());
    }

    #[test]
    fn both_outputs_are_heard_together() {
        let mut machine = Machine::new();
        machine.memory.0[0x1000..0x1100].fill(0x10);
        machine.memory.0[0x2000..0x2100].fill(0x20);
        machine.set_buffer(0, 0x1000, 0x100);
        machine.set_buffer(1, 0x2000, 0x100);
        machine.write(0x20, 0x0F);
        machine.write(0x00, 3 << 5);
        machine.pass(SECOND_NS / 100);
        assert_eq!(machine.frames(441)[400], [0x3030; 2]);
        // The first at half its volume
        machine.convert(0x7C, 0x0800);
        machine.convert(0x7D, 0x0800);
        machine.pass(SECOND_NS / 100);
        assert_eq!(machine.frames(441)[400], [0x2828; 2]);
        // The drive goes through the codec.
        assert_eq!(machine.chip.output([1000, -1000]), [0; 2]);
        machine.write(0x14, 0x0012_0808);
        assert_eq!(machine.chip.output([1000, -1000]), [1000, -1000]);
    }

    /// Two tones with a rate, a format and interrupts of their own. Together they are the
    /// sum of what each is alone.
    #[test]
    fn both_outputs_play_their_own_tones() {
        // Interrupts that came from each, when software clears only the one that it has
        // served, and the sound
        let play = |outputs: u32| {
            let mut machine = Machine::new();
            // 8 bits, one side, 22,050 Hz: 50 samples for each wave, 441 Hz
            for (i, byte) in machine.memory.0[0x1000..0x1064].iter_mut().enumerate() {
                *byte = if i % 50 < 25 { 0x90 } else { 0x70 };
            }
            // 16 bits, two sides, 44,100 Hz: 40 samples for each wave, 1102.5 Hz
            for (i, sample) in machine.memory.0[0x2000..0x20A0].chunks_mut(2).enumerate() {
                let value: i16 = if i < 40 { 6144 } else { -6144 };
                sample.copy_from_slice(&value.to_le_bytes());
            }
            machine.set_rate(0, 22_050);
            machine.set_rate(1, 44_100);
            machine.convert(0x7F, 0x0800);
            machine.set_buffer(0, 0x1000, 0x64);
            machine.set_buffer(1, 0x2000, 0xA0);
            machine.write(0x24, 1103 - 1);
            machine.write(0x28, 441 - 1);
            const SERIAL: u32 = 0x0C | 3 << 8;
            machine.write(0x20, SERIAL);
            machine.write(0x00, outputs);
            let mut interrupts = [0; 2];
            let mut samples = Vec::new();
            for _ in 0..500 {
                machine.pass(SECOND_NS / 1000);
                samples.extend(machine.frames(machine.chip.queue.len()).concat());
                for (channel, count) in interrupts.iter_mut().enumerate() {
                    let waiting = machine.read(0x04) & 7;
                    if waiting & 4 >> channel != 0 {
                        *count += 1;
                        machine.write(0x20, SERIAL & !(1 << (8 + channel)));
                        machine.write(0x20, SERIAL);
                        // The other one still waits.
                        assert_eq!(machine.read(0x04) & 7, waiting & !(4 >> channel));
                    }
                }
            }
            (samples, interrupts)
        };
        let side = |samples: &[i16], side: usize| -> Vec<i16> {
            samples.iter().skip(side).step_by(2).copied().collect()
        };
        let range = |samples: Vec<i16>| {
            let (low, high) = (samples.iter().min(), samples.iter().max());
            (*low.unwrap(), *high.unwrap())
        };
        let (first, interrupts) = play(1 << 6);
        assert_tone(&first, 2, OUTPUT_RATE as u32, 441.0);
        assert_eq!(range(first.clone()), (-4096, 4096));
        // 22,050 / 1103 and 44,100 / 441 in a second, here in half of one
        assert!((9..=10).contains(&interrupts[0]), "{interrupts:?}");
        assert_eq!(interrupts[1], 0);
        let (second, interrupts) = play(1 << 5);
        assert_tone(&second, 2, OUTPUT_RATE as u32, 1102.5);
        assert_eq!(range(side(&second, 0)), (-6144, 6144));
        assert_eq!(range(side(&second, 1)), (-3072, 3072));
        assert_eq!(interrupts[0], 0);
        assert!((49..=50).contains(&interrupts[1]), "{interrupts:?}");
        let (both, interrupts) = play(3 << 5);
        assert!((9..=10).contains(&interrupts[0]), "{interrupts:?}");
        assert!((49..=50).contains(&interrupts[1]), "{interrupts:?}");
        assert_eq!(both.len(), first.len());
        for ((both, first), second) in both.iter().zip(&first).zip(&second) {
            // Each is rounded by itself.
            assert!((both - (first + second)).abs() <= 2);
        }
    }

    #[test]
    fn a_channel_waits_until_the_chip_may_use_the_memory() {
        let mut machine = Machine::new();
        machine.memory.0[0x1000..0x1100].fill(0x11);
        machine.set_buffer(1, 0x1000, 0x100);
        machine.write(0x28, 9);
        machine.write(0x20, 0x0C | 1 << 9);
        machine.write(0x00, 1 << 5);
        machine.chip.advance(SECOND_NS / 100, None);
        assert!(!machine.chip.irq());
        assert_eq!(machine.read(0x3C) >> 16, 0);
        machine.pass(SECOND_NS / 100);
        assert!(machine.chip.irq());
    }

    #[test]
    fn recording_gives_silence_at_its_rate() {
        let mut machine = Machine::new();
        machine.memory.0[0x1000..0x1200].fill(0x55);
        machine.set_buffer(2, 0x1000, 0x100);
        // 8 kHz: two parts for each sample
        machine.convert(0x78, 2 << 4);
        let step = (48_000u32 << 15) / 8000 * 2;
        machine.convert(0x79, step >> 5 & 0xFC00);
        machine.convert(0x7B, step & 0x7FFF);
        machine.write(0x2C, 79);
        machine.write(0x20, 1 << 10);
        machine.write(0x00, 1 << 4);
        machine.pass(SECOND_NS / 100 - 200_000);
        assert!(!machine.chip.irq());
        machine.pass(400_000);
        assert_eq!(machine.read(0x04) & 7, 1);
        machine.pass(SECOND_NS / 10);
        assert!(machine.memory.0[0x1000..0x1100].iter().all(|v| *v == 0x80));
        assert_eq!(machine.memory.0[0x1100], 0x55);
    }

    #[test]
    fn software_talks_to_the_codec_and_the_converter() {
        let mut machine = Machine::new();
        machine.write(0x14, 0x0002_0A05);
        assert_eq!(machine.read(0x14) & 0x4000_0000, 0, "nothing is on its way");
        machine.write(0x14, 0x0082_0000);
        assert_eq!(machine.read(0x14), 0x8082_0A05);
        machine.convert(0x15, 0xABCD);
        machine.write(0x10, 0x15 << 25 | 1 << 20);
        assert_eq!(
            machine.read(0x10) & !0x0007_0000,
            0x15 << 25 | 1 << 20 | 0xABCD
        );
        // Drivers wait until its state is 0, and then until it is 1.
        let states: Vec<u32> = (0..8).map(|_| machine.read(0x10) >> 16 & 7).collect();
        let zero = states.iter().position(|state| *state == 0).unwrap();
        assert_eq!(states[(zero + 1) % 8], 1);
        // The upper bits are not there.
        machine.write(0x00, u32::MAX);
        assert_eq!(machine.read(0x00), u32::MAX);
        machine.chip.write_ports(0, 0, &[0], None);
        assert_eq!(machine.read(0x00), 0xFFFF_FF00);
        assert_eq!(machine.read(0x18), 0xF801);
    }

    #[test]
    fn midi_is_ready_and_goes_nowhere() {
        let mut machine = Machine::new();
        machine.write(0x00, 1 << 3);
        let mut status = [0];
        machine.chip.read_ports(0, 9, &mut status);
        assert_eq!(status, [0x02]);
        machine.chip.write_ports(0, 9, &[0x20], None);
        assert_eq!(machine.read(0x04) & 0x3F, 8);
        machine.chip.write_ports(0, 9, &[0x00], None);
        assert!(!machine.chip.irq());
    }

    #[test]
    fn the_function_tells_of_its_power_levels() {
        let mut function = pci_function();
        assert_eq!(function.read_dword(0x00), 0x1371_1274);
        assert_eq!(function.read_dword(0x08), 0x0401_0002);
        assert_eq!(function.read(0x34), 0xDC);
        assert_eq!(function.read_dword(0xDC), 0x6C31_0001);
        function.write(0x04, 0xFF);
        assert!(function.is_bus_master());
        assert_eq!(function.read(0x04), 0x05);
        let mut machine = Machine::new();
        machine.write(0x00, 1 << 12);
        function.write(0xE0, 0xFF);
        assert_eq!(function.read(0xE0), 3);
        machine.chip.configured(&function);
        assert_eq!(machine.read(0x04) & 0x3F, 0x20);
        machine.write(0x00, 1 << 12 | 3 << 8);
        assert!(!machine.chip.irq());
    }

    #[test]
    fn a_state_goes_on_the_same() {
        let mut machine = Machine::new();
        for (i, byte) in machine.memory.0.iter_mut().enumerate() {
            *byte = (i * 7) as u8;
        }
        machine.set_rate(1, 11_025);
        machine.set_buffer(1, 0x1000, 0x400);
        machine.write(0x20, 0x08);
        machine.write(0x00, 1 << 5);
        machine.pass(12_345_678);
        let state = serde_json::to_value(&machine.chip).unwrap();
        let copy: Es1371 = serde_json::from_value(state).unwrap();
        assert!(copy.is_valid());
        machine.pass(SECOND_NS / 100);
        let first = machine.frames(980);
        machine.chip = copy;
        machine.pass(SECOND_NS / 100);
        assert_eq!(machine.frames(980), first);
    }
}

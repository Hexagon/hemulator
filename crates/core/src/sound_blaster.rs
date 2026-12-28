//! Creative Sound Blaster 16: digital sound, OPL3 music, mixer and MPU-401
//!
//! [`SoundBlaster`] is the whole card. The system connects its registers to
//! ports, gives it DMA cycles through [`SoundHost`] and the interrupt line, and
//! collects sound at [`OUTPUT_RATE`].
//!
//! - DSP version 4.05: 8 and 16 bits, mono and stereo, single and automatic
//!   DMA, at rates from the time constant or in Hz
//! - Commands of the Sound Blaster and the Sound Blaster Pro, also direct
//!   output without DMA
//! - The CT1745 mixer with volumes for each source, and which interrupt and DMA
//!   channels the card uses
//! - The YMF262 at its own ports and at those of the first bank
//! - ADPCM with 4, 2.6 and 2 bits
//! - The MPU-401 in UART mode and the MIDI commands of the DSP, with a
//!   synthesizer on the connector of the card (Wave Blaster) if the system puts
//!   one there
//!
//! Not implemented: sound input, which is silent; tone controls; the signal
//! processor (ASP); and MIDI input.
//!
//! References: Creative Labs, Sound Blaster Series Hardware Programming Guide,
//! second edition (1996).

use crate::apu::creative_adpcm::{Decoder, Format};
use crate::apu::ymf262::{self, Ymf262};
use crate::midi::{self, Synth};
use std::collections::VecDeque;

/// Stereo frames per second of the output
pub const OUTPUT_RATE: u32 = 44_100;

/// Frames that wait for the host at most
const QUEUE: usize = OUTPUT_RATE as usize / 4;

const VERSION: [u8; 2] = [4, 5];
const COPYRIGHT: &[u8] = b"COPYRIGHT (C) CREATIVE TECHNOLOGY LTD, 1992.\0";

/// Offsets from the base address of the card, 220h if nothing else is chosen
pub mod port {
    pub const FM_ADDRESS: u8 = 0x0;
    pub const FM_DATA_1: u8 = 0x3;
    pub const MIXER_ADDRESS: u8 = 0x4;
    pub const MIXER_DATA: u8 = 0x5;
    pub const RESET: u8 = 0x6;
    pub const FM_ADDRESS_MONO: u8 = 0x8;
    pub const FM_DATA_MONO: u8 = 0x9;
    pub const READ_DATA: u8 = 0xA;
    pub const WRITE: u8 = 0xC;
    pub const READ_STATUS: u8 = 0xE;
    pub const ACKNOWLEDGE_16: u8 = 0xF;
}

/// DMA cycles of the system
pub trait SoundHost {
    /// A byte, or a word with channels 5 to 7, from memory. `None` if the
    /// channel is not set up.
    fn dma_read(&mut self, channel: u8) -> Option<u16>;
    /// The other direction; false if the channel is not set up
    fn dma_write(&mut self, channel: u8, v: u16) -> bool;
}

/// A transfer of the DSP
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
struct Transfer {
    kind: Kind,
    stereo: bool,
    /// Samples in a block, and those that are left of this one
    length: u32,
    left: u32,
    /// Another block follows
    automatic: bool,
    paused: bool,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Kind {
    Output {
        wide: bool,
        signed: bool,
    },
    Input {
        wide: bool,
        signed: bool,
    },
    /// ADPCM
    Packed(Format),
    /// Silence without DMA
    Silence,
}

impl Kind {
    fn is_wide(self) -> bool {
        matches!(
            self,
            Kind::Output { wide: true, .. } | Kind::Input { wide: true, .. }
        )
    }
}

/// The digital sound processor
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Dsp {
    resetting: bool,
    command: Option<u8>,
    parameters: Vec<u8>,
    output: VecDeque<u8>,
    last_output: u8,
    /// Frames per second
    rate: u32,
    block: u32,
    transfer: Option<Transfer>,
    speaker: bool,
    test: u8,
    /// What comes out of the converter now, and before
    frame: [i16; 2],
    previous: [i16; 2],
    /// Time since the last frame, as a part of [`OUTPUT_RATE`]
    phase: u32,
    adpcm: Decoder,
    /// The next byte of packed sound is a sample as it is
    reference: bool,
    /// The byte of packed sound that is played, and the samples left in it
    packed: (u8, u32),
    /// All bytes go to the MIDI connector until the reset
    midi: bool,
    /// A byte for the connector
    midi_output: Option<u8>,
    irq_8: bool,
    irq_16: bool,
    #[serde(default = "chip_registers")]
    chip_registers: Vec<u8>,
}

/// Registers that commands 0Eh and 0Fh reach, as the card starts. Drivers look
/// at two of them when they search for the signal processor, and the one of
/// Windows 98 does not start if register 9 is 0.
fn chip_registers() -> Vec<u8> {
    let mut registers = vec![0; 0x100];
    registers[0x05] = 0x01;
    registers[0x09] = 0xF8;
    registers
}

impl Dsp {
    fn new() -> Self {
        Self {
            resetting: false,
            command: None,
            parameters: Vec::new(),
            output: VecDeque::new(),
            last_output: 0xFF,
            rate: 22_050,
            block: 0x800,
            transfer: None,
            speaker: false,
            test: 0,
            frame: [0; 2],
            previous: [0; 2],
            phase: 0,
            adpcm: Decoder::default(),
            reference: false,
            packed: (0, 0),
            midi: false,
            midi_output: None,
            irq_8: false,
            irq_16: false,
            chip_registers: chip_registers(),
        }
    }

    fn write_reset(&mut self, v: u8) {
        if v & 1 != 0 {
            self.resetting = true;
        } else if self.resetting {
            if self.midi {
                // This only ends the MIDI mode
                self.midi = false;
                self.resetting = false;
            } else {
                *self = Self {
                    test: self.test,
                    chip_registers: std::mem::take(&mut self.chip_registers),
                    ..Self::new()
                };
            }
            self.output.push_back(0xAA);
        }
    }

    fn read_data(&mut self) -> u8 {
        if let Some(v) = self.output.pop_front() {
            self.last_output = v;
        }
        self.last_output
    }

    /// Bytes that follow a command
    fn parameters_of(command: u8) -> usize {
        match command {
            0x04 | 0x0F | 0x10 | 0x38 | 0x40 | 0xE0 | 0xE2 | 0xE4 | 0xF9 => 1,
            0x05 | 0x0E | 0x14..=0x17 | 0x24 | 0x41 | 0x42 | 0x48 | 0x74..=0x77 | 0x80 | 0xFA => 2,
            0xB0..=0xCF => 3,
            _ => 0,
        }
    }

    fn write_command(&mut self, v: u8) {
        if self.resetting {
            return;
        }
        if self.midi {
            self.midi_output = Some(v);
            return;
        }
        let command = match self.command {
            Some(command) => {
                self.parameters.push(v);
                command
            }
            None => {
                self.command = Some(v);
                self.parameters.clear();
                v
            }
        };
        if self.parameters.len() == Self::parameters_of(command) {
            self.command = None;
            let mut parameters = [0; 3];
            parameters[..self.parameters.len()].copy_from_slice(&self.parameters);
            self.run(command, parameters);
        }
    }

    fn run(&mut self, command: u8, parameters: [u8; 3]) {
        let [first, second, third] = parameters;
        let word = u16::from_le_bytes([first, second]) as u32 + 1;
        let plain = Kind::Output {
            wide: false,
            signed: false,
        };
        let input = Kind::Input {
            wide: false,
            signed: false,
        };
        let block = self.block;
        match command {
            0x10 => {
                self.transfer = None;
                self.set_byte(first);
            }
            0x14 | 0x15 => self.start(plain, false, word, false),
            0x16 | 0x17 => {
                self.start(Kind::Packed(Format::Bits2), false, word, false);
                self.reference = command & 1 != 0;
            }
            0x74 | 0x75 => {
                self.start(Kind::Packed(Format::Bits4), false, word, false);
                self.reference = command & 1 != 0;
            }
            0x76 | 0x77 => {
                self.start(Kind::Packed(Format::Bits2_6), false, word, false);
                self.reference = command & 1 != 0;
            }
            0x1C | 0x90 => self.start(plain, false, block, true),
            0x1F => {
                self.start(Kind::Packed(Format::Bits2), false, block, true);
                self.reference = true;
            }
            0x7D => {
                self.start(Kind::Packed(Format::Bits4), false, block, true);
                self.reference = true;
            }
            0x7F => {
                self.start(Kind::Packed(Format::Bits2_6), false, block, true);
                self.reference = true;
            }
            0x91 => self.start(plain, false, block, false),
            0x20 => self.output.push_back(0x80),
            0x24 => self.start(input, false, word, false),
            0x2C | 0x98 => self.start(input, false, block, true),
            0x99 => self.start(input, false, block, false),
            0x34..=0x37 => self.midi = true,
            0x38 => self.midi_output = Some(first),
            0x40 => self.rate = (1_000_000 / (256 - first as u32)).clamp(4000, 45_454),
            0x41 | 0x42 => {
                self.rate = (u16::from_be_bytes([first, second]) as u32).clamp(4000, 45_454);
            }
            0x48 => self.block = word,
            0x80 => self.start(Kind::Silence, false, word, false),
            // B0-BF have 16 bits, C0-CF 8 bits. Bit 3 is input, bit 2
            // automatic.
            0xB0..=0xCF => {
                let (wide, signed) = (command < 0xC0, first & 0x10 != 0);
                let kind = if command & 8 != 0 {
                    Kind::Input { wide, signed }
                } else {
                    Kind::Output { wide, signed }
                };
                let length = u16::from_le_bytes([second, third]) as u32 + 1;
                self.start(kind, first & 0x20 != 0, length, command & 4 != 0);
            }
            0xD0 => self.pause(false, true),
            0xD4 => self.pause(false, false),
            0xD5 => self.pause(true, true),
            0xD6 => self.pause(true, false),
            0xD1 => self.speaker = true,
            0xD3 => self.speaker = false,
            0xD8 => self.output.push_back(if self.speaker { 0xFF } else { 0 }),
            // Stop after this block
            0xD9 | 0xDA => {
                if let Some(transfer) = &mut self.transfer {
                    if transfer.kind.is_wide() == (command == 0xD9) {
                        transfer.automatic = false;
                    }
                }
            }
            0xE0 => self.output.push_back(!first),
            0xE1 => self.output.extend(VERSION),
            0xE3 => self.output.extend(COPYRIGHT),
            0xE4 => self.test = first,
            0xE8 => self.output.push_back(self.test),
            0x0E => self.chip_registers[first as usize] = second,
            0x0F => self.output.push_back(self.chip_registers[first as usize]),
            0xF8 => self.output.push_back(0),
            // Memory of the controller. The driver of Windows 98 wants to see
            // what the program of a real one leaves there.
            0xF9 => self.output.push_back(match first {
                0x0E => 0xFF,
                0x0F => 0x07,
                0x37 => 0x38,
                _ => 0,
            }),
            0xF2 => self.irq_8 = true,
            0xF3 => self.irq_16 = true,
            _ => {}
        }
    }

    fn start(&mut self, kind: Kind, stereo: bool, length: u32, automatic: bool) {
        self.packed.1 = 0;
        self.reference = false;
        self.transfer = Some(Transfer {
            kind,
            stereo,
            length,
            left: length,
            automatic,
            paused: false,
        });
    }

    fn pause(&mut self, wide: bool, paused: bool) {
        if let Some(transfer) = &mut self.transfer {
            if transfer.kind.is_wide() == wide {
                transfer.paused = paused;
            }
        }
    }

    /// An unsigned sample for both sides
    fn set_byte(&mut self, v: u8) {
        self.set_frame([(v as i16 - 0x80) << 8; 2]);
    }

    fn set_frame(&mut self, frame: [i16; 2]) {
        self.previous = std::mem::replace(&mut self.frame, frame);
    }

    /// Transfer what the converter needs for a frame
    fn next_frame(&mut self, host: &mut dyn SoundHost, channels: [u8; 2]) {
        let Some(mut transfer) = self.transfer.filter(|t| !t.paused) else {
            self.previous = self.frame;
            return;
        };
        let channel = channels[transfer.kind.is_wide() as usize];
        if let Kind::Packed(format) = transfer.kind {
            self.next_packed(format, transfer, host, channel);
            return;
        }
        let count = if transfer.stereo { 2 } else { 1 };
        let mut frame = [0; 2];
        for sample in frame.iter_mut().take(count) {
            match transfer.kind {
                Kind::Output { wide, signed } => {
                    let Some(mut v) = host.dma_read(channel) else {
                        self.previous = self.frame;
                        return;
                    };
                    if !wide {
                        v <<= 8;
                    } else if channel < 4 {
                        // Words as two bytes
                        v |= host.dma_read(channel).unwrap_or(0) << 8;
                    }
                    *sample = if signed { v } else { v ^ 0x8000 } as i16;
                }
                Kind::Input { wide, signed } => {
                    let silence = match (wide, signed) {
                        (_, true) => 0,
                        (true, false) => 0x8000,
                        (false, false) => 0x80,
                    };
                    if !host.dma_write(channel, silence) {
                        return;
                    }
                }
                Kind::Packed(_) | Kind::Silence => {}
            }
            transfer.left -= 1;
            if transfer.left == 0 {
                if transfer.kind.is_wide() {
                    self.irq_16 = true;
                } else {
                    self.irq_8 = true;
                }
                transfer.left = transfer.length;
                if !transfer.automatic {
                    self.transfer = None;
                    break;
                }
            }
        }
        if count == 1 {
            frame[1] = frame[0];
        }
        self.set_frame(frame);
        if self.transfer.is_some() {
            self.transfer = Some(transfer);
        }
    }

    /// The next sample of ADPCM. The block ends when the last one in its last
    /// byte has been played.
    fn next_packed(
        &mut self,
        format: Format,
        mut transfer: Transfer,
        host: &mut dyn SoundHost,
        channel: u8,
    ) {
        if self.packed.1 == 0 {
            if transfer.left == 0 {
                self.irq_8 = true;
                transfer.left = transfer.length;
                self.transfer = transfer.automatic.then_some(transfer);
                if !transfer.automatic {
                    self.previous = self.frame;
                    return;
                }
            }
            let Some(byte) = host.dma_read(channel) else {
                self.previous = self.frame;
                return;
            };
            transfer.left -= 1;
            self.transfer = Some(transfer);
            if std::mem::take(&mut self.reference) {
                self.adpcm = Decoder::new(byte as u8);
                self.set_byte(byte as u8);
                return;
            }
            self.packed = (byte as u8, format.samples_in_byte());
        }
        let (byte, left) = self.packed;
        self.packed.1 -= 1;
        let index = format.samples_in_byte() - left;
        let sample = self.adpcm.decode(format, byte, index);
        self.set_byte(sample);
    }

    /// The sound for the next output frame
    fn advance(&mut self, host: &mut dyn SoundHost, channels: [u8; 2]) -> [i32; 2] {
        self.phase += self.rate;
        while self.phase >= OUTPUT_RATE {
            self.phase -= OUTPUT_RATE;
            self.next_frame(host, channels);
        }
        if self.transfer.is_none() {
            return self.frame.map(i32::from);
        }
        interpolate(self.previous, self.frame, self.phase, OUTPUT_RATE)
    }
}

/// Between two frames, `phase` of `length` from the first
fn interpolate(from: [i16; 2], to: [i16; 2], phase: u32, length: u32) -> [i32; 2] {
    std::array::from_fn(|i| {
        let (from, to) = (from[i] as i32, to[i] as i32);
        from + ((to - from) as i64 * phase as i64 / length as i64) as i32
    })
}

// Registers of the mixer
const MASTER: usize = 0x30;
const VOICE: usize = 0x32;
const FM: usize = 0x34;
const CD: usize = 0x36;
const LINE: usize = 0x38;
const MICROPHONE: usize = 0x3A;
const OUTPUT_SWITCHES: usize = 0x3C;
const OUTPUT_GAIN: usize = 0x41;
const INTERRUPT: usize = 0x80;
const DMA: usize = 0x81;
const INTERRUPT_STATUS: usize = 0x82;

/// The CT1745 mixer
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Mixer {
    index: u8,
    registers: Vec<u8>,
    /// Factors for voice, FM and MIDI, and CD, with the master volume: 65536 is 1
    gains: [[i32; 2]; 3],
}

impl Mixer {
    fn new() -> Self {
        let mut mixer = Self {
            index: 0,
            registers: vec![0; 0x100],
            gains: Default::default(),
        };
        // IRQ 5, DMA 1 and 5
        mixer.registers[INTERRUPT] = 0x02;
        mixer.registers[DMA] = 0x22;
        mixer.reset();
        mixer
    }

    fn reset(&mut self) {
        self.registers[..INTERRUPT].fill(0);
        // A real card starts at -14 dB for each of these, and the CD at silence.
        // Its drivers turn them up when the computer starts, and few programs do
        // it themselves, so this starts where the drivers leave it: the sources
        // at their loudest, and 6 dB of room for their sum.
        self.registers[MASTER..MASTER + 2].fill(0xE0);
        for volume in [VOICE, FM, CD] {
            self.registers[volume..volume + 2].fill(0xF8);
        }
        self.registers[OUTPUT_SWITCHES] = 0x1F;
        self.registers[0x3D] = 0x15;
        self.registers[0x3E] = 0x0B;
        self.registers[0x44..0x48].fill(0x80);
        self.update_gains();
    }

    /// The registers that a register of the Sound Blaster Pro has the upper
    /// halves of
    fn pro_register(index: u8) -> Option<usize> {
        Some(match index {
            0x04 => VOICE,
            0x22 => MASTER,
            0x26 => FM,
            0x28 => CD,
            0x2E => LINE,
            _ => return None,
        })
    }

    fn read(&self, interrupts: u8) -> u8 {
        if let Some(volume) = Self::pro_register(self.index) {
            return self.registers[volume] & 0xF0 | self.registers[volume + 1] >> 4;
        }
        match self.index {
            0x0A => self.registers[MICROPHONE] >> 5,
            0x82 => interrupts,
            index => self.registers[index as usize],
        }
    }

    fn write(&mut self, v: u8) {
        if let Some(volume) = Self::pro_register(self.index) {
            self.registers[volume] = v & 0xF0 | 0x08;
            self.registers[volume + 1] = v << 4 | 0x08;
        } else {
            match self.index as usize {
                0x00 => self.reset(),
                0x0A => self.registers[MICROPHONE] = v << 5 | 0x18,
                INTERRUPT_STATUS => {}
                index => self.registers[index] = v,
            }
        }
        self.update_gains();
    }

    fn update_gains(&mut self) {
        // 2 dB for each of 32 steps
        let gain = |register: usize| match self.registers[register] >> 3 {
            0 => 0.0,
            v => 10f64.powf((v as f64 - 31.0) / 10.0),
        };
        let amplifier = |side: usize| (1 << (self.registers[OUTPUT_GAIN + side] >> 6)) as f64;
        let gains = [VOICE, FM, CD].map(|source| {
            [0, 1].map(|side| {
                let on = source != CD || self.registers[OUTPUT_SWITCHES] & 4 >> side != 0;
                let v = gain(source + side) * gain(MASTER + side) * amplifier(side);
                (v * on as u8 as f64 * 65536.0) as i32
            })
        });
        self.gains = gains;
    }

    fn irq_line(&self) -> Option<u8> {
        let v = self.registers[INTERRUPT];
        [9, 5, 7, 10]
            .into_iter()
            .enumerate()
            .find_map(|(bit, line)| (v >> bit & 1 != 0).then_some(line))
    }

    /// DMA channels for 8 and 16 bits
    fn dma_channels(&self) -> [u8; 2] {
        let v = self.registers[DMA];
        let find = |channels: [u8; 3]| channels.into_iter().find(|c| v >> c & 1 != 0);
        let low = find([0, 1, 3]).unwrap_or(1);
        // Without a 16-bit channel both share the other one
        [low, find([5, 6, 7]).unwrap_or(low)]
    }
}

/// The MPU-401 without its intelligent mode
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Mpu401 {
    uart: bool,
    input: VecDeque<u8>,
    irq: bool,
}

impl Mpu401 {
    fn command(&mut self, v: u8) {
        // No answer to the reset that ends the UART mode
        let answer = !self.uart;
        match v {
            0xFF => self.uart = false,
            0x3F if !self.uart => self.uart = true,
            _ if self.uart => return,
            _ => {}
        }
        if answer {
            self.input.push_back(0xFE);
            self.irq = true;
        }
    }

    fn read_data(&mut self) -> u8 {
        let v = self.input.pop_front().unwrap_or(0xFF);
        self.irq = !self.input.is_empty();
        v
    }

    /// Bit 7 is 0 if there is data to read, bit 6 if a byte can be written
    fn status(&self) -> u8 {
        if self.input.is_empty() {
            0xBF
        } else {
            0x3F
        }
    }
}

/// The card
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SoundBlaster {
    dsp: Dsp,
    mixer: Mixer,
    fm: Ymf262,
    mpu: Mpu401,
    /// What plays the MIDI
    synth: Option<Box<Synth>>,
    /// The last two samples of the FM chip and the time since the second
    fm_frames: [[i16; 2]; 2],
    fm_phase: f64,
    /// Nanoseconds times [`OUTPUT_RATE`] since the last output frame
    time: u64,
    queue: VecDeque<[i16; 2]>,
}

impl Default for SoundBlaster {
    fn default() -> Self {
        Self::new()
    }
}

impl SoundBlaster {
    pub fn new() -> Self {
        Self {
            dsp: Dsp::new(),
            mixer: Mixer::new(),
            fm: Ymf262::new(),
            mpu: Mpu401::default(),
            synth: None,
            fm_frames: [[0; 2]; 2],
            fm_phase: 0.0,
            time: 0,
            queue: VecDeque::new(),
        }
    }

    /// Put a synthesizer on the MIDI connector of the card. Its volume is that
    /// of the FM chip.
    pub fn connect_synth(&mut self, synth: Synth) {
        const { assert!(midi::SAMPLE_RATE == OUTPUT_RATE) };
        self.synth = Some(Box::new(synth));
    }

    /// Give the synthesizer of a card from a save state its bank, which is not
    /// saved
    pub fn restore_synth(&mut self, font: std::sync::Arc<midi::SoundFont>) {
        if let Some(synth) = &mut self.synth {
            synth.restore(font);
        }
    }

    fn write_midi(&mut self, v: u8) {
        if let Some(synth) = &mut self.synth {
            synth.write(v);
        }
    }

    /// Read a port, by offset from the base address
    pub fn read(&mut self, offset: u8) -> u8 {
        match offset & 0xF {
            port::FM_ADDRESS | port::FM_ADDRESS_MONO => self.fm.status(),
            port::MIXER_ADDRESS => self.mixer.index,
            port::MIXER_DATA => {
                let interrupts =
                    self.dsp.irq_8 as u8 | (self.dsp.irq_16 as u8) << 1 | (self.mpu.irq as u8) << 2;
                self.mixer.read(interrupts)
            }
            port::READ_DATA => self.dsp.read_data(),
            // Always ready for a command
            port::WRITE => 0x7F,
            port::READ_STATUS => {
                self.dsp.irq_8 = false;
                (!self.dsp.output.is_empty() as u8) << 7 | 0x7F
            }
            port::ACKNOWLEDGE_16 => {
                self.dsp.irq_16 = false;
                0xFF
            }
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, offset: u8, v: u8) {
        match offset & 0xF {
            port::FM_ADDRESS..=port::FM_DATA_1 => self.write_fm(offset, v),
            port::MIXER_ADDRESS => self.mixer.index = v,
            port::MIXER_DATA => self.mixer.write(v),
            port::RESET => self.dsp.write_reset(v),
            port::FM_ADDRESS_MONO | port::FM_DATA_MONO => self.write_fm(offset & 1, v),
            port::WRITE => {
                self.dsp.write_command(v);
                if let Some(v) = self.dsp.midi_output.take() {
                    self.write_midi(v);
                }
            }
            _ => {}
        }
    }

    /// Status of the FM chip, for the ports of the AdLib card (388h)
    pub fn read_fm(&self) -> u8 {
        self.fm.status()
    }

    /// Write one of its four ports: address and data for both banks
    pub fn write_fm(&mut self, offset: u8, v: u8) {
        if offset & 1 == 0 {
            self.fm.write_address(offset >> 1 & 1, v);
        } else {
            self.fm.write_data(v);
        }
    }

    /// Read the data (0) or status (1) port of the MPU-401
    pub fn read_mpu(&mut self, offset: u8) -> u8 {
        if offset & 1 == 0 {
            self.mpu.read_data()
        } else {
            self.mpu.status()
        }
    }

    pub fn write_mpu(&mut self, offset: u8, v: u8) {
        if offset & 1 != 0 {
            self.mpu.command(v);
        } else if self.mpu.uart {
            self.write_midi(v);
        }
    }

    /// The interrupt line that the card pulls now
    pub fn irq(&self) -> Option<u8> {
        if self.dsp.irq_8 || self.dsp.irq_16 || self.mpu.irq {
            self.mixer.irq_line()
        } else {
            None
        }
    }

    /// Let time pass
    pub fn advance(&mut self, ns: u64, host: &mut dyn SoundHost) {
        self.fm.advance(ns);
        self.time += ns * OUTPUT_RATE as u64;
        while self.time >= 1_000_000_000 {
            self.time -= 1_000_000_000;
            let voice = self.dsp.advance(host, self.mixer.dma_channels());
            let mut music = self.fm_frame();
            if let Some(synth) = &mut self.synth {
                let frame = synth.sample();
                music = [0, 1].map(|side| music[side] + (frame[side] * 32_768.0) as i32);
            }
            let frame = std::array::from_fn(|side| {
                let v = voice[side] as i64 * self.mixer.gains[0][side] as i64
                    + music[side] as i64 * self.mixer.gains[1][side] as i64;
                (v >> 16).clamp(i16::MIN as i64, i16::MAX as i64) as i16
            });
            if self.queue.len() == QUEUE {
                self.queue.pop_front();
            }
            self.queue.push_back(frame);
        }
    }

    fn fm_frame(&mut self) -> [i32; 2] {
        if self.fm.is_silent() && self.fm_frames == [[0; 2]; 2] {
            return [0; 2];
        }
        self.fm_phase += ymf262::SAMPLE_RATE / OUTPUT_RATE as f64;
        while self.fm_phase >= 1.0 {
            self.fm_phase -= 1.0;
            self.fm_frames = [self.fm_frames[1], self.fm.sample()];
        }
        let phase = (self.fm_phase * 65536.0) as u32;
        interpolate(self.fm_frames[0], self.fm_frames[1], phase, 65536)
    }

    /// The next frame at [`OUTPUT_RATE`], if there is one, with the sound of the
    /// CD-ROM drive that is connected to the card
    pub fn output(&mut self, cd: [i16; 2]) -> [i16; 2] {
        let frame = self.queue.pop_front().unwrap_or_default();
        std::array::from_fn(|side| {
            let cd = (cd[side] as i64 * self.mixer.gains[2][side] as i64) >> 16;
            (frame[side] as i64 + cd).clamp(i16::MIN as i64, i16::MAX as i64) as i16
        })
    }

    /// Drop the oldest frames that wait for [`output`](Self::output) if there
    /// are more than `count`, which would only be a delay
    pub fn limit_waiting(&mut self, count: usize) {
        let excess = self.queue.len().saturating_sub(count);
        self.queue.drain(..excess);
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::midi::soundfont::{build, generator};
    use crate::midi::SoundFont;
    use std::sync::Arc;

    /// Memory that both channels read in order
    #[derive(Default)]
    struct Memory {
        bytes: Vec<u8>,
        at: usize,
        channels: Vec<u8>,
        ready: bool,
    }

    impl Memory {
        fn new(bytes: Vec<u8>) -> Self {
            Self {
                bytes,
                ready: true,
                ..Self::default()
            }
        }
    }

    impl SoundHost for Memory {
        fn dma_read(&mut self, channel: u8) -> Option<u16> {
            if !self.ready {
                return None;
            }
            self.channels.push(channel);
            let size = if channel > 3 { 2 } else { 1 };
            let at = self.at;
            self.at = (self.at + size) % self.bytes.len();
            Some(match size {
                1 => self.bytes[at] as u16,
                _ => u16::from_le_bytes([self.bytes[at], self.bytes[at + 1]]),
            })
        }

        fn dma_write(&mut self, _: u8, v: u16) -> bool {
            self.bytes.push(v as u8);
            true
        }
    }

    fn card() -> SoundBlaster {
        let mut card = SoundBlaster::new();
        card.write(port::RESET, 1);
        card.write(port::RESET, 0);
        assert_eq!(card.read(port::READ_STATUS), 0xFF);
        assert_eq!(card.read(port::READ_DATA), 0xAA);
        // No attenuation
        for register in 0x30..0x36 {
            mixer(&mut card, register, 0xF8);
        }
        card
    }

    fn mixer(card: &mut SoundBlaster, register: u8, v: u8) {
        card.write(port::MIXER_ADDRESS, register);
        card.write(port::MIXER_DATA, v);
    }

    fn command(card: &mut SoundBlaster, bytes: &[u8]) {
        for &byte in bytes {
            card.write(port::WRITE, byte);
        }
    }

    fn frames(card: &mut SoundBlaster, count: usize) -> Vec<[i16; 2]> {
        (0..count).map(|_| card.output([0; 2])).collect()
    }

    const MS: u64 = 1_000_000;
    /// A frame of the output, a little more than its time
    const FRAME: u64 = 22_676;

    #[test]
    fn the_dsp_answers() {
        let mut card = card();
        command(&mut card, &[0xE1]);
        assert_eq!(card.read(port::READ_DATA), 4);
        assert_eq!(card.read(port::READ_DATA), 5);
        assert_eq!(card.read(port::READ_STATUS), 0x7F);
        command(&mut card, &[0xE0, 0x55]);
        assert_eq!(card.read(port::READ_DATA), 0xAA);
        command(&mut card, &[0xE4, 0x12, 0xE8]);
        assert_eq!(card.read(port::READ_DATA), 0x12);
    }

    /// The driver of Windows 98 stops with an error at other answers
    #[test]
    fn the_registers_that_drivers_check() {
        let mut card = card();
        let mut read = |bytes: &[u8]| {
            command(&mut card, bytes);
            assert_eq!(card.read(port::READ_STATUS), 0xFF);
            card.read(port::READ_DATA)
        };
        assert_eq!(read(&[0x0F, 0x05]), 0x01);
        assert_eq!(read(&[0x0E, 0x05, 0x03, 0x0F, 0x05]), 0x03);
        assert_eq!(read(&[0x0F, 0x09]), 0xF8);
        for (address, v) in [(0x0E, 0xFF), (0x0F, 0x07), (0x2D, 0), (0x37, 0x38)] {
            assert_eq!(read(&[0xF9, address]), v, "{address:02X}");
        }
    }

    #[test]
    fn plays_a_block_of_bytes_and_interrupts() {
        let mut card = card();
        let mut memory = Memory::new(vec![0xC0; 100]);
        // 10 kHz, 50 bytes: 5 ms
        command(&mut card, &[0x40, 156, 0x14, 49, 0]);
        card.advance(4 * MS, &mut memory);
        assert_eq!(card.irq(), None);
        assert!(memory.channels.iter().all(|&c| c == 1));
        card.advance(2 * MS, &mut memory);
        assert_eq!(memory.at, 50);
        assert_eq!(card.irq(), Some(5));
        let sound = frames(&mut card, 100);
        assert_eq!(sound[50], [0x4000; 2]);
        // The status names the interrupt until it is acknowledged
        card.write(port::MIXER_ADDRESS, 0x82);
        assert_eq!(card.read(port::MIXER_DATA), 1);
        card.read(port::READ_STATUS);
        assert_eq!(card.irq(), None);
    }

    #[test]
    fn repeats_stereo_words_until_told_to_stop() {
        let mut card = card();
        let mut bytes = Vec::new();
        for _ in 0..441 {
            bytes.extend(1000i16.to_le_bytes());
            bytes.extend((-2000i16).to_le_bytes());
        }
        let mut memory = Memory::new(bytes);
        // 44.1 kHz, automatic, signed stereo, blocks of 441 samples: 5 ms
        command(&mut card, &[0x41, 0xAC, 0x44, 0xB6, 0x30, 0xB8, 0x01]);
        let mut interrupts = 0;
        for _ in 0..20 {
            card.advance(MS, &mut memory);
            if card.irq().is_some() {
                interrupts += 1;
                assert_eq!(card.read(port::ACKNOWLEDGE_16), 0xFF);
            }
        }
        assert!((3..=4).contains(&interrupts), "{interrupts}");
        assert!(memory.channels.iter().all(|&c| c == 5));
        assert_eq!(frames(&mut card, 500)[400], [1000, -2000]);
        command(&mut card, &[0xD9]);
        card.advance(20 * MS, &mut memory);
        assert_eq!(memory.at % 882, 0);
        assert!(card.dsp.transfer.is_none());
    }

    #[test]
    fn waits_for_the_dma_and_pauses() {
        let mut card = card();
        let mut memory = Memory::new(vec![0; 1000]);
        memory.ready = false;
        command(&mut card, &[0x40, 156, 0x14, 0xFF, 0]);
        card.advance(5 * MS, &mut memory);
        memory.ready = true;
        card.advance(5 * MS, &mut memory);
        assert!((49..=51).contains(&memory.at));
        command(&mut card, &[0xD0]);
        let at = memory.at;
        card.advance(5 * MS, &mut memory);
        assert_eq!(memory.at, at);
        command(&mut card, &[0xD4]);
        card.advance(5 * MS, &mut memory);
        assert!(memory.at > at + 40);
    }

    #[test]
    fn mixer_sets_volumes_and_resources() {
        let mut card = card();
        mixer(&mut card, 0x80, 0x08);
        mixer(&mut card, 0x81, 0x88);
        command(&mut card, &[0xF2]);
        assert_eq!(card.irq(), Some(10));
        assert_eq!(card.mixer.dma_channels(), [3, 7]);
        // The register of the Sound Blaster Pro: both sides of the voice
        mixer(&mut card, 0x04, 0xF7);
        card.write(port::MIXER_ADDRESS, 0x32);
        assert_eq!(card.read(port::MIXER_DATA), 0xF8);
        card.write(port::MIXER_ADDRESS, 0x33);
        assert_eq!(card.read(port::MIXER_DATA), 0x78);
        // 32 dB between the sides
        command(&mut card, &[0x10, 0xFF]);
        card.advance(MS, &mut Memory::default());
        let [left, right] = frames(&mut card, 20)[10];
        assert_eq!(left, 0x7F00);
        assert!((800..=830).contains(&right), "{right}");
    }

    #[test]
    fn music_is_in_the_mix() {
        let mut card = card();
        for (register, v) in [
            (0x20, 0x21),
            (0x23, 0x21),
            (0x43, 0),
            (0x63, 0xF0),
            (0x83, 0x0F),
            (0xA0, 0x44),
            (0xB0, 0x32),
        ] {
            card.write_fm(0, register);
            card.write_fm(1, v);
        }
        card.advance(20 * MS, &mut Memory::default());
        let peak = frames(&mut card, 800).iter().map(|f| f[0]).max().unwrap();
        assert!(peak > 3000);
        // And the CD
        let mut card = SoundBlaster::new();
        mixer(&mut card, 0x30, 0xF8);
        mixer(&mut card, 0x36, 0xF8);
        assert_eq!(card.output([1234, 0])[0], 1234);
    }

    #[test]
    fn unpacks_adpcm_and_goes_on_in_the_next_block() {
        let mut card = card();
        // The reference byte, then two samples in a byte at the output rate
        let mut memory = Memory::new(vec![0x80, 0x77, 0x7D, 0x81, 0x10]);
        command(&mut card, &[0x41, 0xAC, 0x44, 0x75, 2, 0]);
        // The interrupt comes after the last sample, not with the last byte
        card.advance(FRAME * 5, &mut memory);
        assert_eq!((memory.at, card.irq()), (3, None));
        card.advance(FRAME, &mut memory);
        assert_eq!((memory.at, card.irq()), (3, Some(5)));
        card.read(port::READ_STATUS);
        command(&mut card, &[0x74, 1, 0]);
        card.advance(FRAME * 6, &mut memory);
        assert_eq!(card.irq(), Some(5));
        let expected = [128, 135, 150, 180, 136, 136, 132, 138, 144, 146, 146];
        let samples: Vec<_> = frames(&mut card, 12)
            .iter()
            .map(|f| (f[0] >> 8) + 128)
            .collect();
        assert_eq!(samples[1..], expected);
    }

    #[test]
    fn repeats_blocks_of_adpcm() {
        for (start, stop, in_byte) in [(0x7D, 0xDA, 2), (0x7F, 0xDA, 3), (0x1F, 0xDA, 4)] {
            let mut card = card();
            let mut memory = Memory::new(vec![0x80; 1000]);
            command(&mut card, &[0x41, 0xAC, 0x44, 0x48, 9, 0, start]);
            let mut interrupts = 0;
            for _ in 0..1 + in_byte * 40 {
                card.advance(FRAME, &mut memory);
                interrupts += card.irq().is_some() as u32;
                card.read(port::READ_STATUS);
            }
            assert_eq!((interrupts, memory.at), (4, 41));
            command(&mut card, &[stop]);
            card.advance(FRAME * 100, &mut memory);
            assert_eq!(memory.at, 50);
            assert!(card.dsp.transfer.is_none());
        }
    }

    #[test]
    fn midi_reaches_the_synthesizer() {
        let wave = build::Wave {
            pcm: &[20_000; 100],
            loops: (10, 90),
            key: 60,
        };
        let zone = [(generator::SAMPLE_MODES, 1), (generator::SAMPLE, 0)];
        let file = build::bank(&[(0, 0)], &[], &[&zone], &[wave]);
        let synth = Synth::new(Arc::new(SoundFont::new(file, None).unwrap()));
        let mut card = card();
        card.connect_synth(synth);
        let play = |card: &mut SoundBlaster| {
            card.advance(10 * MS, &mut Memory::default());
            frames(card, 441)[400][0]
        };
        const NOTE: [u8; 3] = [0x90, 60, 127];
        // Not before the UART mode
        NOTE.iter().for_each(|&v| card.write_mpu(0, v));
        assert_eq!(play(&mut card), 0);
        card.write_mpu(1, 0x3F);
        // No reverb, which would go on
        [0xB0, 91, 0].iter().for_each(|&v| card.write_mpu(0, v));
        NOTE.iter().for_each(|&v| card.write_mpu(0, v));
        assert!(play(&mut card) > 1000);
        // System reset
        card.write_mpu(0, 0xFF);
        play(&mut card);
        play(&mut card);
        assert!(play(&mut card).abs() < 10);
        // The DSP has a command for a byte, and a mode
        for v in NOTE {
            command(&mut card, &[0x38, v]);
        }
        assert!(play(&mut card) > 1000);
        command(&mut card, &[0x35, 0x80, 60, 0]);
        card.write(port::RESET, 1);
        card.write(port::RESET, 0);
        assert_eq!(card.read(port::READ_DATA), 0xAA);
        command(&mut card, &[0xE1]);
        assert_eq!(card.read(port::READ_DATA), 4);
    }

    #[test]
    fn mpu_enters_uart_mode() {
        let mut card = card();
        card.write_mpu(1, 0xFF);
        assert_eq!(card.read_mpu(1), 0x3F);
        assert_eq!(card.irq(), Some(5));
        assert_eq!(card.read_mpu(0), 0xFE);
        assert_eq!(card.read_mpu(1), 0xBF);
        assert_eq!(card.irq(), None);
        card.write_mpu(1, 0x3F);
        assert_eq!(card.read_mpu(0), 0xFE);
        assert!(card.mpu.uart);
    }
}

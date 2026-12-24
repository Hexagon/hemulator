//! Konami SCC (K051649) and SCC+ (K052539) wavetable sound chips
//!
//! They sit on MSX cartridges (the SCC also in arcade machines) and have 5
//! channels that repeat a waveform of 32 signed 8-bit samples, each with a
//! 12-bit period and a 4-bit volume. On the SCC, channels 4 and 5 share their
//! waveform; the SCC+ gives them one each once it is in its own mode.
//!
//! This is the sound part with its 256 bytes of registers. Where they appear in
//! memory, and the bank switching of the same chips, is up to the cartridge.
//!
//! # References
//! - [Konami SCC notes](https://bifi.msxnet.org/msxnet/tech/scc) and
//!   [SCC+ notes](https://bifi.msxnet.org/msxnet/tech/soundcartridge) by Sean
//!   Young and others
//! - openMSX, for the behaviour of the test register

use serde::{Deserialize, Serialize};

const CHANNELS: usize = 5;
const WAVE_LENGTH: usize = 32;

/// How the registers are laid out
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum SccMode {
    /// SCC
    #[default]
    Scc,
    /// SCC+ that behaves like an SCC
    Compatible,
    /// SCC+ with five waveforms
    Plus,
}

/// What an address in the register area belongs to
enum Area {
    Wave(usize),
    /// Waveform of channel 5 in the compatible mode, which can only be read
    SharedWave,
    Control,
    Test,
    Nothing,
}

#[derive(Debug, Clone, Copy, PartialEq, Serialize, Deserialize)]
struct Channel {
    wave: [i8; WAVE_LENGTH],
    /// As written; the test register can shorten it
    period: u16,
    volume: u8,
    /// Clocks until the next sample
    remaining: u16,
    position: u8,
    /// Level that is heard. It follows the waveform when the position moves.
    output: i16,
}

/// SCC state
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct Scc {
    mode: SccMode,
    channels: [Channel; CHANNELS],
    enabled: u8,
    test: u8,
    /// Clocks since the test register or a period was written, for the waveforms
    /// that the test register makes rotate
    rotation_clocks: u64,
}

impl Channel {
    fn level(&self) -> i16 {
        (self.wave[self.position as usize] as i16 * self.volume as i16) >> 4
    }
}

impl Default for Scc {
    fn default() -> Self {
        Self::new(SccMode::Scc)
    }
}

impl Scc {
    /// [`SccMode::Scc`] makes an SCC, the other modes an SCC+
    pub fn new(mode: SccMode) -> Self {
        let channel = Channel {
            wave: [-1; WAVE_LENGTH],
            period: 0,
            volume: 15,
            remaining: 1,
            position: 0,
            output: 0,
        };
        Self {
            mode,
            channels: [channel; CHANNELS],
            enabled: 0,
            test: 0,
            rotation_clocks: 0,
        }
    }

    /// The reset line silences the chip but keeps the waveforms
    pub fn reset(&mut self) {
        self.enabled = 0;
        self.test = 0;
        if self.mode == SccMode::Plus {
            self.mode = SccMode::Compatible;
        }
    }

    pub fn mode(&self) -> SccMode {
        self.mode
    }

    /// Switch an SCC+ between its modes. An SCC stays as it is.
    pub fn set_plus(&mut self, plus: bool) {
        self.mode = match self.mode {
            SccMode::Scc => SccMode::Scc,
            _ if plus => SccMode::Plus,
            _ => SccMode::Compatible,
        };
    }

    fn area(&self, address: u8) -> Area {
        match (self.mode, address) {
            (SccMode::Plus, 0x00..=0x9F) => Area::Wave((address >> 5) as usize),
            (SccMode::Plus, 0xA0..=0xBF) => Area::Control,
            (_, 0x00..=0x7F) => Area::Wave((address >> 5) as usize),
            (_, 0x80..=0x9F) => Area::Control,
            (SccMode::Compatible, 0xA0..=0xBF) => Area::SharedWave,
            (SccMode::Scc, 0xE0..=0xFF) => Area::Test,
            (SccMode::Compatible | SccMode::Plus, 0xC0..=0xDF) => Area::Test,
            _ => Area::Nothing,
        }
    }

    /// Read a register (the low 8 bits of the address). Reading the test register
    /// also changes it.
    pub fn read(&mut self, address: u8) -> u8 {
        if let Area::Test = self.area(address) {
            self.write_test(0xFF);
        }
        self.peek(address)
    }

    /// What [`Self::read`] would return, without its effect
    pub fn peek(&self, address: u8) -> u8 {
        let channel = match self.area(address) {
            Area::Wave(channel) => channel,
            Area::SharedWave => 4,
            _ => return 0xFF,
        };
        let shift = if self.rotates(channel) {
            // On the SCC, channel 5 moves the waveform that it shares
            let shared = self.mode != SccMode::Plus && channel == 3 && self.test & 0xC0 == 0x40;
            let period = self.period(if shared { 4 } else { channel });
            self.rotation_clocks / (period as u64 + 1)
        } else {
            0
        };
        self.channels[channel].wave[(address as usize + shift as usize) % WAVE_LENGTH] as u8
    }

    pub fn write(&mut self, address: u8, value: u8) {
        match self.area(address) {
            Area::Wave(channel) => self.write_wave(channel, address, value),
            Area::Control => self.write_control(address & 0x0F, value),
            Area::Test => self.write_test(value),
            Area::SharedWave | Area::Nothing => {}
        }
    }

    fn write_wave(&mut self, channel: usize, address: u8, value: u8) {
        if self.is_read_only(channel) {
            return;
        }
        let index = address as usize % WAVE_LENGTH;
        self.channels[channel].wave[index] = value as i8;
        if channel == 3 && self.mode != SccMode::Plus {
            self.channels[4].wave[index] = value as i8;
        }
    }

    fn write_control(&mut self, register: u8, value: u8) {
        match register {
            0..=9 => {
                let index = register as usize / 2;
                let channel = &mut self.channels[index];
                let [mut high, mut low] = channel.period.to_be_bytes();
                if register & 1 == 0 {
                    low = value;
                } else {
                    high = value & 0x0F;
                }
                channel.period = u16::from_be_bytes([high, low]);
                if self.test & 0x20 != 0 {
                    channel.position = 0;
                    self.rotation_clocks = 0;
                }
                let period = self.period(index);
                let channel = &mut self.channels[index];
                channel.remaining = period + 1;
                channel.output = channel.level();
            }
            10..=14 => self.channels[register as usize - 10].volume = value & 0x0F,
            _ => self.enabled = value,
        }
    }

    fn write_test(&mut self, value: u8) {
        if value != self.test {
            self.test = value;
            self.rotation_clocks = 0;
        }
    }

    /// The test bits that make waveforms rotate; the SCC+ lacks bit 7
    fn rotation_bits(&self) -> u8 {
        match self.mode {
            SccMode::Scc => self.test & 0xC0,
            _ => self.test & 0x40,
        }
    }

    fn rotates(&self, channel: usize) -> bool {
        match self.rotation_bits() {
            0x40 => true,
            0x80 => channel >= 3,
            0xC0 => channel < 3,
            _ => false,
        }
    }

    fn is_read_only(&self, channel: usize) -> bool {
        match self.rotation_bits() {
            0x00 => false,
            0x80 => channel >= 3,
            _ => true,
        }
    }

    /// Period in use, after the test bits that split the counter
    fn period(&self, channel: usize) -> u16 {
        let period = self.channels[channel].period;
        match self.test & 0x03 {
            0 => period,
            1 => period >> 8,
            _ => period & 0xFF,
        }
    }

    /// Run for a number of input clocks. Returns the sum of the output over
    /// those clocks; each channel goes from -1.0 to 1.0.
    pub fn run(&mut self, clocks: u32) -> f32 {
        let mut sum = 0;
        for index in 0..CHANNELS {
            let period = self.period(index);
            let enabled = self.enabled & 1 << index != 0;
            let channel = &mut self.channels[index];
            // The counter stands still for very short periods
            if period <= 8 {
                if enabled {
                    sum += channel.output as i64 * clocks as i64;
                }
                continue;
            }
            let mut left = clocks;
            while left > 0 {
                let step = left.min(channel.remaining as u32);
                if enabled {
                    sum += channel.output as i64 * step as i64;
                }
                left -= step;
                channel.remaining -= step as u16;
                if channel.remaining == 0 {
                    channel.remaining = period + 1;
                    channel.position = (channel.position + 1) % WAVE_LENGTH as u8;
                    // A disabled channel is heard again from its next sample on
                    channel.output = if enabled { channel.level() } else { 0 };
                }
            }
        }
        self.rotation_clocks += clocks as u64;
        sum as f32 / 128.0
    }

    /// Replace the state with a saved one
    pub fn restore(&mut self, mut state: Self) {
        // An SCC does not become an SCC+
        if (self.mode == SccMode::Scc) != (state.mode == SccMode::Scc) {
            state.mode = self.mode;
        }
        for channel in &mut state.channels {
            // Keep a damaged state within the hardware's ranges
            channel.period &= 0x0FFF;
            channel.volume &= 0x0F;
            channel.position %= WAVE_LENGTH as u8;
            channel.remaining = channel.remaining.clamp(1, 0x1000);
        }
        *self = state;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn square(scc: &mut Scc) {
        for i in 0..32 {
            scc.write(i, if i < 16 { 0x7F } else { 0x80 });
        }
        scc.write(0x8A, 15);
        scc.write(0x8F, 1);
    }

    #[test]
    fn frequency_is_clock_by_32_periods() {
        let mut scc = Scc::default();
        square(&mut scc);
        scc.write(0x80, 99);
        let mut rises = 0;
        let mut high = true;
        for _ in 0..=32_000 {
            let now = scc.run(1) > 0.0;
            rises += (now && !high) as u32;
            high = now;
        }
        assert_eq!(rises, 10);
    }

    #[test]
    fn running_in_parts_gives_the_same_output() {
        let mut whole = Scc::default();
        square(&mut whole);
        whole.write(0x80, 57);
        let mut parts = whole.clone();
        let sum: f32 = (0..500).map(|_| parts.run(7)).sum();
        assert!((whole.run(3500) - sum).abs() < 0.1);
        assert_eq!(whole, parts);
    }

    #[test]
    fn channels_4_and_5_share_a_waveform_only_on_the_scc() {
        let mut scc = Scc::default();
        scc.write(0x60, 0x12);
        assert_eq!(scc.channels[4].wave[0], 0x12);

        let mut plus = Scc::new(SccMode::Compatible);
        plus.write(0x60, 0x12);
        assert_eq!(plus.read(0xA0), 0x12);
        plus.write(0xA0, 0x34);
        assert_eq!(plus.read(0xA0), 0x12, "read-only");
        plus.set_plus(true);
        plus.write(0x80, 0x56);
        assert_eq!((plus.read(0x60), plus.read(0x80)), (0x12, 0x56));
        plus.write(0xAF, 0x1F);
        assert_eq!(plus.enabled, 0x1F);
    }

    #[test]
    fn control_registers_cannot_be_read() {
        let mut scc = Scc::default();
        scc.write(0x80, 0x12);
        assert_eq!(scc.read(0x80), 0xFF);
        assert_eq!(scc.read(0xA0), 0xFF);
    }

    #[test]
    fn test_register_rotates_and_protects_the_waveforms() {
        let mut scc = Scc::default();
        for i in 0..32 {
            scc.write(i, i);
        }
        scc.write(0x80, 9);
        scc.write(0xE0, 0x40);
        scc.run(30);
        assert_eq!(scc.peek(0), 3);
        scc.write(0, 0x55);
        assert_eq!(scc.channels[0].wave[0], 0);
        // Reading it sets all bits
        scc.read(0xE0);
        assert_eq!(scc.test, 0xFF);
    }
}

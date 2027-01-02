//! The sound of the ARM7 ($04000400-$0400051F): 16 channels that play samples
//! from memory, square waves (channels 8 to 13) or noise (14 and 15), and the
//! mixer.
//!
//! The mixer makes 32768 samples a second, and takes the value that each
//! channel has at that moment, without a filter, like the hardware. The
//! result is turned into 44.1 kHz for the host.
//!
//! Not there: sound capture, which writes the mixer's output back to memory.

use emu_core::apu::ima_adpcm::ImaAdpcm;
use std::collections::VecDeque;

/// First register, as an offset from $04000000
pub const FIRST: u32 = 0x400;
const CHANNELS: usize = 16;
const SOUNDCNT: usize = 0x500;

/// ARM7 cycles per sample of the mixer
const CYCLES_PER_SAMPLE: u64 = 1024;
/// The channels' timers count at half the ARM7's clock
const TICKS_PER_SAMPLE: u32 = (CYCLES_PER_SAMPLE / 2) as u32;
/// Sample rates of the mixer and the host
const MIXER_HZ: f64 = crate::ARM7_CLOCK_HZ / CYCLES_PER_SAMPLE as f64;
const HOST_HZ: f64 = 44_100.0;
/// Most samples kept while nobody asks for them: a fifth of a second
const MAX_BUFFERED: usize = 44_100 / 5;

/// Values of a sample before the first one of ADPCM: its header
const ADPCM_HEADER: u32 = 8;

#[derive(Debug, Clone, Copy, PartialEq)]
enum Format {
    Pcm8,
    Pcm16,
    Adpcm,
    Square,
    Noise,
    /// Channels 0 to 7 have no wave of their own
    None,
}

/// The registers of a channel
struct Registers {
    control: u32,
    address: u32,
    timer: u16,
    /// In words
    loop_start: u32,
    length: u32,
}

impl Registers {
    fn new(regs: &[u8], ch: usize) -> Self {
        let at = FIRST as usize + 16 * ch;
        let word = |at: usize| u32::from_le_bytes(regs[at..at + 4].try_into().unwrap());
        Self {
            control: word(at),
            address: word(at + 4) & 0x07FF_FFFC,
            timer: word(at + 8) as u16,
            loop_start: word(at + 8) >> 16,
            length: word(at + 12) & 0x3F_FFFF,
        }
    }

    fn format(&self, ch: usize) -> Format {
        match (self.control >> 29 & 3, ch) {
            (0, _) => Format::Pcm8,
            (1, _) => Format::Pcm16,
            (2, _) => Format::Adpcm,
            (_, 8..=13) => Format::Square,
            (_, 14..) => Format::Noise,
            _ => Format::None,
        }
    }

    /// Volume with its divider, 1 = full
    fn volume(&self) -> f32 {
        let divider = [1.0, 2.0, 4.0, 16.0][self.control as usize >> 8 & 3];
        level(self.control) / divider
    }
}

/// A 7-bit level, where 127 counts as 128
fn level(val: u32) -> f32 {
    match val & 0x7F {
        127 => 1.0,
        val => val as f32 / 128.0,
    }
}

#[derive(Debug, Default, Clone, serde::Serialize, serde::Deserialize)]
struct Channel {
    is_on: bool,
    /// Ticks since the timer's last overflow
    ticks: u32,
    /// Number of the next value, from the start of the sample
    position: u32,
    /// The value that is heard
    value: i16,
    #[serde(with = "adpcm_state")]
    adpcm: ImaAdpcm,
    /// The decoder where the loop starts
    #[serde(with = "adpcm_state")]
    adpcm_loop: ImaAdpcm,
    noise: u16,
}

impl Channel {
    fn start(&mut self) {
        *self = Self {
            is_on: true,
            noise: 0x7FFF,
            ..Self::default()
        };
    }

    /// Go on for one sample of the mixer
    fn run(&mut self, ch: usize, regs: &Registers, read: &impl Fn(u32) -> u32) {
        let period = 0x1_0000 - u32::from(regs.timer);
        self.ticks += TICKS_PER_SAMPLE;
        while self.ticks >= period && self.is_on {
            self.ticks -= period;
            self.step(ch, regs, read);
        }
    }

    /// Take the next value
    fn step(&mut self, ch: usize, regs: &Registers, read: &impl Fn(u32) -> u32) {
        let format = regs.format(ch);
        let per_word = match format {
            Format::Pcm8 => 4,
            Format::Pcm16 => 2,
            Format::Adpcm => 8,
            Format::Square => {
                // Low, then high for the last part of eight steps
                let duty = regs.control >> 24 & 7;
                let is_high = duty != 7 && self.position & 7 >= 7 - duty;
                self.value = if is_high { 0x7FFF } else { -0x7FFF };
                self.position = self.position.wrapping_add(1);
                return;
            }
            Format::Noise => {
                let carry = self.noise & 1 != 0;
                self.noise >>= 1;
                if carry {
                    self.noise ^= 0x6000;
                }
                self.value = if carry { -0x7FFF } else { 0x7FFF };
                return;
            }
            Format::None => return,
        };

        if format == Format::Adpcm && self.position < ADPCM_HEADER {
            let header = read(regs.address);
            self.adpcm = ImaAdpcm::new(header as i16, (header >> 16) as u8 & 0x7F);
            self.position = ADPCM_HEADER;
        }
        let loop_start = regs.loop_start * per_word;
        let end = loop_start + regs.length * per_word;
        if self.position >= end {
            match regs.control >> 27 & 3 {
                1 | 3 if end > loop_start => {
                    self.position = loop_start;
                    self.adpcm = self.adpcm_loop;
                }
                0 => {}
                _ => {
                    self.is_on = false;
                    let holds = regs.control & 0x8000 != 0;
                    if !holds {
                        self.value = 0;
                    }
                    return;
                }
            }
        }
        if self.position == loop_start {
            self.adpcm_loop = self.adpcm;
        }
        let word = read(regs.address.wrapping_add(self.position / per_word * 4));
        let bits = word >> (self.position % per_word * (32 / per_word));
        self.value = match format {
            Format::Pcm8 => i16::from(bits as u8 as i8) << 8,
            Format::Pcm16 => bits as i16,
            _ => self.adpcm.decode(bits as u8 & 0xF),
        };
        self.position = self.position.wrapping_add(1);
    }
}

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Sound {
    channels: [Channel; CHANNELS],
    /// ARM7 cycles not yet turned into a sample
    cycles: u64,
    /// The mixer's last two samples, left and right
    #[serde(with = "emu_core::serde_state::f32_bits2")]
    last: [[f32; 2]; 2],
    /// Where the host's next sample is between them, 0 to 1
    #[serde(with = "emu_core::serde_state::f64_bit")]
    host_position: f64,
    samples: VecDeque<[i16; 2]>,
    /// The last sample that the host took
    taken: [i16; 2],
}

mod adpcm_state {
    use super::ImaAdpcm;
    use serde::{de::Error, Deserialize, Deserializer, Serialize, Serializer};

    pub fn serialize<S: Serializer>(decoder: &ImaAdpcm, s: S) -> Result<S::Ok, S::Error> {
        (decoder.sample, decoder.step_index()).serialize(s)
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<ImaAdpcm, D::Error> {
        let (sample, step) = <(i16, u8)>::deserialize(d)?;
        if step > 88 {
            return Err(D::Error::custom("invalid ADPCM step"));
        }
        Ok(ImaAdpcm::new(sample, step))
    }
}

impl Sound {
    pub(crate) fn is_valid(&self) -> bool {
        self.cycles < CYCLES_PER_SAMPLE
            && self.host_position.is_finite()
            && (0.0..1.0).contains(&self.host_position)
            && self.last.iter().flatten().all(|x| x.is_finite())
            && self.samples.len() <= MAX_BUFFERED
            // A channel that ends partway through a mixer tick can retain more
            // than one timer period (for example just after a timer write).
            // Restarting it resets that remainder.
            && self.channels.iter().all(|ch| !ch.is_on || ch.ticks < 0x10000)
    }

    /// Channel `ch`'s start bit went from 0 to 1
    pub fn start(&mut self, ch: usize) {
        self.channels[ch].start();
    }

    /// Channel `ch`'s start bit was cleared
    pub fn stop(&mut self, ch: usize) {
        self.channels[ch] = Channel::default();
    }

    /// Run for a number of ARM7 cycles, with the registers and a function
    /// that reads a word of the ARM7's memory. Returns the channels that came
    /// to their end, one bit each.
    pub fn run(&mut self, cycles: u64, regs: &[u8], read: impl Fn(u32) -> u32) -> u16 {
        self.cycles += cycles;
        let mut ended = 0;
        while self.cycles >= CYCLES_PER_SAMPLE {
            self.cycles -= CYCLES_PER_SAMPLE;
            let mixed = self.mix(regs, &read, &mut ended);
            self.last = [self.last[1], mixed];
            while self.host_position < 1.0 {
                let t = self.host_position as f32;
                let between = |side: usize| {
                    let (a, b) = (self.last[0][side], self.last[1][side]);
                    (a + (b - a) * t) as i16
                };
                if self.samples.len() >= MAX_BUFFERED {
                    self.samples.pop_front();
                }
                self.samples.push_back([between(0), between(1)]);
                self.host_position += MIXER_HZ / HOST_HZ;
            }
            self.host_position -= 1.0;
        }
        ended
    }

    /// One sample of the mixer, left and right
    fn mix(&mut self, regs: &[u8], read: &impl Fn(u32) -> u32, ended: &mut u16) -> [f32; 2] {
        let master = u16::from_le_bytes([regs[SOUNDCNT], regs[SOUNDCNT + 1]]);
        let mut mixer = [0.0; 2];
        // Channels 1 and 3 can go around the mixer
        let mut direct = [[0.0; 2]; 2];
        for (ch, channel) in self.channels.iter_mut().enumerate() {
            if !channel.is_on && channel.value == 0 {
                continue;
            }
            let regs = Registers::new(regs, ch);
            if channel.is_on {
                channel.run(ch, &regs, read);
                if !channel.is_on {
                    *ended |= 1 << ch;
                }
            }
            let value = f32::from(channel.value) * regs.volume();
            let right = level(regs.control >> 16);
            let sides = [value * (1.0 - right), value * right];
            let skips_mixer = match ch {
                1 => master & 1 << 12 != 0,
                3 => master & 1 << 13 != 0,
                _ => false,
            };
            for side in 0..2 {
                if !skips_mixer {
                    mixer[side] += sides[side];
                }
                if ch == 1 || ch == 3 {
                    direct[ch / 2][side] = sides[side];
                }
            }
        }
        if master & 0x8000 == 0 {
            return [0.0; 2];
        }
        std::array::from_fn(|side| {
            let source = match master >> (8 + 2 * side) & 3 {
                0 => mixer[side],
                1 => direct[0][side],
                2 => direct[1][side],
                _ => direct[0][side] + direct[1][side],
            };
            (source * level(master.into())).clamp(-32768.0, 32767.0)
        })
    }

    /// Forget what the host has not taken, and be silent after it
    pub fn silence(&mut self) {
        self.samples.clear();
        self.taken = [0; 2];
    }

    /// Take `count` stereo samples at 44.1 kHz, left and right after each
    /// other. The last one is repeated if there are too few.
    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        let mut out = Vec::with_capacity(2 * count);
        for _ in 0..count {
            self.taken = self.samples.pop_front().unwrap_or(self.taken);
            out.extend(self.taken);
        }
        out
    }
}

/// GetSineTable of the BIOS: a quarter of a wave in 64 steps
pub fn sine(index: u32) -> u16 {
    let angle = f64::from(index & 0x3F) * std::f64::consts::FRAC_PI_2 / 64.0;
    (angle.sin() * 32767.0) as u16
}

/// GetPitchTable: how much faster a tone is that is `index` steps higher, of
/// 768 in an octave, in 65536ths
pub fn pitch(index: u32) -> u16 {
    let ratio = 2f64.powf(f64::from(index.min(767)) / 768.0);
    ((ratio - 1.0) * 65536.0).round() as u16
}

/// GetVolumeTable: the volume (0 to 127) of a channel for a level in tenths of
/// a decibel, where 723 is full. The games set the channel's divider for low
/// levels, which the table makes up for: 2 below -6 dB, 4 below -12 dB and 16
/// below -24 dB (measured in what games write to SOUNDxCNT for each level).
pub fn volume(index: u32) -> u16 {
    let below = 723 - index.min(723);
    let divider = match below {
        0..=60 => 1.0,
        61..=120 => 2.0,
        121..=240 => 4.0,
        _ => 16.0,
    };
    (127.0 * divider * 10f64.powf(f64::from(below) / -200.0)).round() as u16
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Registers with the mixer on, and channel `ch` with these values
    fn registers(ch: usize, control: u32, timer: u16, loop_start: u16, length: u32) -> Vec<u8> {
        let mut regs = vec![0; 0x600];
        regs[SOUNDCNT..SOUNDCNT + 2].copy_from_slice(&0x807Fu16.to_le_bytes());
        let at = FIRST as usize + 16 * ch;
        regs[at..at + 4].copy_from_slice(&control.to_le_bytes());
        regs[at + 8..at + 10].copy_from_slice(&timer.to_le_bytes());
        regs[at + 10..at + 12].copy_from_slice(&loop_start.to_le_bytes());
        regs[at + 12..at + 16].copy_from_slice(&length.to_le_bytes());
        regs
    }

    /// One new value for each sample of the mixer
    const EACH_SAMPLE: u16 = 0u16.wrapping_sub(TICKS_PER_SAMPLE as u16);
    const LOOP: u32 = 1 << 27;
    const ONCE: u32 = 2 << 27;
    const PCM16: u32 = 1 << 29;
    const ADPCM: u32 = 2 << 29;
    const HOLD: u32 = 1 << 15;

    /// The channel's values, and the sample at which it ended
    fn play(ch: usize, regs: &[u8], words: &[u32], count: usize) -> (Vec<i16>, Option<usize>) {
        let mut sound = Sound::default();
        sound.start(ch);
        let mut end = None;
        let values = (0..count).map(|i| {
            if sound.run(CYCLES_PER_SAMPLE, regs, |addr| words[addr as usize / 4]) != 0 {
                end = Some(i);
            }
            sound.channels[ch].value
        });
        (values.collect(), end)
    }

    #[test]
    fn stopped_channel_with_large_timer_remainder_can_be_saved() {
        let mut sound = Sound::default();
        sound.start(0);
        // The channel was waiting for a long-period timer; the guest has
        // shortened the period and now the non-looping sample ends.
        sound.channels[0].ticks = 0xFFFF;
        let regs = registers(0, ONCE, 0xFFFF, 0, 0);
        assert_eq!(sound.run(CYCLES_PER_SAMPLE, &regs, |_| 0), 1);
        assert!(!sound.channels[0].is_on);
        assert!(sound.channels[0].ticks > 0x10000);
        assert!(sound.is_valid());
        let state = serde_json::to_value(&sound).unwrap();
        let restored: Sound = serde_json::from_value(state.clone()).unwrap();
        assert!(restored.is_valid());
        assert_eq!(serde_json::to_value(restored).unwrap(), state);
    }

    #[test]
    fn samples_loop_or_end() {
        let words = [0x0002_0001, 0x0004_0003];
        let regs = registers(0, PCM16 | LOOP, EACH_SAMPLE, 1, 1);
        assert_eq!(play(0, &regs, &words, 7).0, [1, 2, 3, 4, 3, 4, 3]);
        let regs = registers(0, PCM16 | ONCE, EACH_SAMPLE, 0, 2);
        assert_eq!(play(0, &regs, &words, 6), (vec![1, 2, 3, 4, 0, 0], Some(4)));
        let regs = registers(0, PCM16 | ONCE | HOLD, EACH_SAMPLE, 0, 2);
        assert_eq!(play(0, &regs, &words, 6).0, [1, 2, 3, 4, 4, 4]);
        let regs = registers(0, ONCE, EACH_SAMPLE, 0, 1);
        assert_eq!(
            play(0, &regs, &[0x80FF_0201], 4).0,
            [256, 512, -256, -32768]
        );
    }

    #[test]
    fn adpcm_loop_restores_the_decoder() {
        // The header: sample 100, step 0. Then sixteen values.
        let words = [100, 0x7777_7777, 0x7777_7777];
        let regs = registers(0, ADPCM | LOOP, EACH_SAMPLE, 2, 1);
        let (values, _) = play(0, &regs, &words, 24);
        assert_eq!(values[..2], [111, 141]);
        assert_eq!(values[8..16], values[16..24]);
    }

    #[test]
    fn square_wave_duty() {
        let regs = |duty: u32| registers(8, 3 << 29 | duty << 24, EACH_SAMPLE, 0, 0);
        let high = |duty| {
            let (values, _) = play(8, &regs(duty), &[], 8);
            values.iter().filter(|&&v| v > 0).count()
        };
        assert_eq!([0, 3, 6, 7].map(high), [1, 4, 7, 0]);
        // Channels 0 to 7 have none
        let regs = registers(0, 3 << 29, EACH_SAMPLE, 0, 0);
        assert_eq!(play(0, &regs, &[], 8).0, [0; 8]);
    }

    #[test]
    fn volume_and_sides() {
        // Volume 64 divided by 2, all to the right
        let regs = registers(0, PCM16 | LOOP | 127 << 16 | 1 << 8 | 64, EACH_SAMPLE, 0, 1);
        let mut sound = Sound::default();
        sound.start(0);
        sound.run(100 * CYCLES_PER_SAMPLE, &regs, |_| 0x4000_4000);
        let samples = sound.take_samples(100);
        assert_eq!(samples[198..], [0, 0x1000]);
        // About 44.1 samples for the host in the time of 32.7 of the mixer
        assert_eq!(sound.samples.len() + 100, 135);
    }

    #[test]
    fn channel_1_can_go_around_the_mixer() {
        let mut regs = registers(1, PCM16 | LOOP | 127, EACH_SAMPLE, 0, 1);
        let mut left = |master: u16| {
            regs[SOUNDCNT..SOUNDCNT + 2].copy_from_slice(&master.to_le_bytes());
            let mut sound = Sound::default();
            sound.start(1);
            sound.run(100 * CYCLES_PER_SAMPLE, &regs, |_| 0x1000_1000);
            *sound
                .take_samples(100)
                .iter()
                .step_by(2)
                .next_back()
                .unwrap()
        };
        assert_eq!(left(0x807F), 0x1000);
        assert_eq!(left(0x907F), 0);
        assert_eq!(left(0x917F), 0x1000);
        assert_eq!(left(0x007F), 0);
    }

    #[test]
    fn bios_tables() {
        assert_eq!([0, 1, 63].map(sine), [0, 0x324, 0x7FF5]);
        // Half an octave is the square root of 2
        assert_eq!([0, 384, 767].map(pitch), [0, 0x6A0A, 0xFF8A]);
        // The loudest, and each side of the steps of the divider
        assert_eq!(
            [723, 663, 662, 603, 602].map(volume),
            [127, 64, 126, 64, 126]
        );
        assert_eq!([483, 482, 0].map(volume), [32, 127, 0]);
        // Any number is safe
        for table in [sine, pitch, volume] {
            table(u32::MAX);
        }
    }
}

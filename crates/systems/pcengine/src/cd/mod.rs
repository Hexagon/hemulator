//! The CD-ROM² units: a CD-ROM drive, sampled sound, and more RAM
//!
//! | Address | Read | Write |
//! | --- | --- | --- |
//! | `$1800` | Lines of the bus to the drive | Take the bus |
//! | `$1801` | Data lines | The same |
//! | `$1802` | Acknowledge, and which interrupts are on | The same |
//! | `$1803` | What asks for an interrupt | |
//! | `$1804` | Reset of the drive | The same |
//! | `$1805`-`$1806` | The sample that the CD plays, left and right in turns | |
//! | `$1807` | Subchannels | Unlocks the backup memory |
//! | `$1808` | Data, with acknowledge | Address for sampled sound, low |
//! | `$1809` | | High |
//! | `$180A`-`$180E` | Sampled sound, see [`adpcm`] | The same |
//! | `$180B` | The drive writes to the RAM for sampled sound | The same |
//! | `$180F` | | Fader |
//! | `$18C0`-`$18C7` | What the Super CD-ROM² is recognised by | |
//! | `$1A00`-`$1AFF` | [`arcade`] | The same |
//!
//! The unit runs only when something happens: [`CdUnit::run`] tells when it wants to run
//! next.
//!
//! Hardware notes and test programs: <https://github.com/pce-devel/huc> (examples/asm/elmer)

pub mod adpcm;
pub mod arcade;
pub mod drive;
#[cfg(test)]
pub(crate) mod tests;

use adpcm::Adpcm;
use arcade::ArcadeCard;
use drive::{Drive, Phase};
use emu_core::apu::SAMPLE_HZ;
use emu_core::huc6260::MASTER_HZ;
use emu_core::optical::Disc;
use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};
use std::collections::VecDeque;
use std::ops::RangeInclusive;
use std::sync::Arc;

const RAM_SIZE: usize = 0x1_0000;
const SUPER_RAM_SIZE: usize = 0x3_0000;
pub const RAM_PAGES: RangeInclusive<u32> = 0x80..=0x87;
pub const SUPER_RAM_PAGES: RangeInclusive<u32> = 0x68..=0x7F;
pub const ARCADE_PAGES: RangeInclusive<u32> = 0x40..=0x43;

/// `$18C0`-`$18C7`: the last byte is the version, in the high bit where it was sold.
const SUPER_SIGNATURE: [u8; 8] = [0x00, 0xAA, 0x55, 0x00, 0x00, 0xAA, 0x55, 0x03];

/// Bits of the interrupt registers
mod irq {
    /// The sampled sound is below half of its length.
    pub const HALF: u8 = 0x04;
    pub const END: u8 = 0x08;
    /// The drive has a status or a message.
    pub const DONE: u8 = 0x20;
    pub const DATA: u8 = 0x40;
    pub const ALL: u8 = HALF | END | DONE | DATA;
}
/// Which side the sample of the CD at `$1805` is from
const SIDE: u8 = 0x02;
const ACKNOWLEDGE: u8 = 0x80;
const RESET: u8 = 0x02;
/// Either bit makes the drive write to the RAM for sampled sound.
const DMA: u8 = 0x03;
/// The one that ends with the data
const DMA_ONCE: u8 = 0x01;

/// Bits of the fader
mod fader {
    pub const ON: u8 = 0x08;
    pub const FAST: u8 = 0x04;
    /// Sampled sound instead of the CD
    pub const ADPCM: u8 = 0x02;
}
const SLOW_FADE: u32 = 6 * SAMPLE_HZ as u32;
const FAST_FADE: u32 = 5 * SAMPLE_HZ as u32 / 2;

/// Loudness beside the sound generator of the console, for samples of 16 bits
const CD_GAIN: f32 = 0.63;
const ADPCM_GAIN: f32 = 8.6;

/// Times are in parts of a master clock, so that no frequency drifts.
const PARTS: f64 = 65536.0;
const SAMPLE_TIME: u64 = (MASTER_HZ / SAMPLE_HZ * PARTS) as u64;
/// The fastest sample rate of the sampled sound is 32 kHz.
const ADPCM_TIME: u64 = (MASTER_HZ / 32_000.0 * PARTS) as u64;

/// The samples of a fifth of a second wait at most.
const MAX_BUFFERED: usize = SAMPLE_HZ as usize / 5;

/// RAM of the unit
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum CdMemory {
    /// 64 KB, as in the first unit
    CdRom,
    /// 256 KB, as in the Super CD-ROM² and the Duo
    SuperCdRom,
    /// And the 2 MB of the Arcade Card
    #[default]
    ArcadeCard,
}

impl OptionValue for CdMemory {
    fn choices() -> Vec<Self> {
        vec![Self::ArcadeCard, Self::SuperCdRom, Self::CdRom]
    }

    fn label(self) -> String {
        match self {
            Self::ArcadeCard => "Arcade Card (256 KB + 2 MB)",
            Self::SuperCdRom => "Super CD-ROM² (256 KB)",
            Self::CdRom => "CD-ROM² (64 KB)",
        }
        .into()
    }
}

/// A CD-ROM² unit
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct CdUnit {
    pub drive: Drive,
    adpcm: Adpcm,
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    /// Empty in the first unit
    #[serde(with = "emu_core::serde_state::blob")]
    super_ram: Vec<u8>,
    arcade: Option<ArcadeCard>,

    /// What the console puts on the data lines
    bus: u8,
    /// Register `$1802`
    irq_mask: u8,
    reset: u8,
    dma: u8,
    is_right: bool,
    /// The sample that the CD plays
    sample: [i16; 2],
    fader: u8,
    /// Samples since the fader was turned on
    faded: u32,

    /// When the next samples are due, in [`PARTS`]
    next_sample: u64,
    next_adpcm: u64,
    /// Output of the sampled sound × time since the last sample, and until when
    level_sum: i64,
    level_end: u64,
    samples: VecDeque<[i16; 2]>,
    /// The last sample that was taken
    last: [i16; 2],
}

impl CdUnit {
    /// A unit that is turned on at a time in master clocks
    pub fn new(memory: CdMemory, disc: Option<Arc<Disc>>, now: u64) -> Self {
        let super_size = match memory {
            CdMemory::CdRom => 0,
            _ => SUPER_RAM_SIZE,
        };
        let mut drive = Drive::default();
        drive.set_disc(disc);
        let now = now * PARTS as u64;
        Self {
            drive,
            adpcm: Adpcm::default(),
            ram: vec![0; RAM_SIZE],
            super_ram: vec![0; super_size],
            arcade: (memory == CdMemory::ArcadeCard).then(ArcadeCard::default),
            bus: 0,
            irq_mask: 0,
            reset: 0,
            dma: 0,
            is_right: false,
            sample: [0; 2],
            fader: 0,
            faded: 0,
            next_sample: now + SAMPLE_TIME,
            next_adpcm: now + ADPCM_TIME,
            level_sum: 0,
            level_end: now,
            samples: VecDeque::new(),
            last: [0; 2],
        }
    }

    /// Put another disc in the drive, or none, while the unit is on.
    pub fn change_disc(&mut self, disc: Option<Arc<Disc>>) {
        self.drive.set_disc(disc);
    }

    /// Continue from a state, if it is one of a unit with the same memory.
    pub fn restore(&mut self, state: Self) -> bool {
        let is_valid = state.ram.len() == self.ram.len()
            && state.super_ram.len() == self.super_ram.len()
            && state.adpcm.is_valid()
            && state.arcade.is_some() == self.arcade.is_some()
            && state.arcade.as_ref().is_none_or(ArcadeCard::is_valid);
        if is_valid {
            let mut drive = std::mem::take(&mut self.drive);
            drive.restore(state.drive);
            *self = Self { drive, ..state };
        }
        is_valid
    }

    // --- Time ---

    /// Run until a time in master clocks. Returns when to run next, at the latest.
    pub fn run(&mut self, now: u64) -> u64 {
        loop {
            let next = self.next_sample.min(self.next_adpcm) / PARTS as u64;
            let transfer = self.next_transfer();
            if transfer.is_some_and(|time| time <= now.min(next)) {
                let time = transfer.unwrap_or(now);
                self.transfer(time);
            } else if next > now {
                return transfer.map_or(next, |time| time.min(next));
            } else if self.next_sample <= self.next_adpcm {
                self.finish_sample();
            } else {
                self.add_level(self.next_adpcm);
                self.adpcm.next_sample();
                self.next_adpcm += ADPCM_TIME * u64::from(self.adpcm.divider());
            }
        }
    }

    /// When the drive can write a byte to the RAM for sampled sound
    fn next_transfer(&self) -> Option<u64> {
        (self.dma & DMA != 0 && self.drive.has_data()).then(|| self.adpcm.write_end())
    }

    fn transfer(&mut self, time: u64) {
        let val = self.drive.output().unwrap_or(0);
        self.drive.skip_byte();
        // The byte came while nobody looked: not earlier than the last sample
        let start = self.next_sample.saturating_sub(SAMPLE_TIME) / PARTS as u64;
        self.adpcm.write(val, time.max(start));
        self.check_transfer();
    }

    /// The transfer is over when the drive goes on to the status.
    fn check_transfer(&mut self) {
        if self.drive.phase() == Phase::Status {
            self.dma &= !DMA_ONCE;
        }
    }

    fn add_level(&mut self, until: u64) {
        self.level_sum +=
            i64::from(self.adpcm.signal()) * until.saturating_sub(self.level_end) as i64;
        self.level_end = until;
    }

    fn finish_sample(&mut self) {
        self.add_level(self.next_sample);
        self.next_sample += SAMPLE_TIME;
        self.sample = self.drive.sample();
        let adpcm = self.level_sum as f32 / SAMPLE_TIME as f32 * ADPCM_GAIN;
        self.level_sum = 0;

        let (mut cd_gain, mut adpcm_gain) = (CD_GAIN, 1.0);
        if self.fader & fader::ON != 0 {
            let length = match self.fader & fader::FAST {
                0 => SLOW_FADE,
                _ => FAST_FADE,
            };
            self.faded = (self.faded + 1).min(length);
            let gain = 1.0 - self.faded as f32 / length as f32;
            match self.fader & fader::ADPCM {
                0 => cd_gain *= gain,
                _ => adpcm_gain *= gain,
            }
        }
        let mix = |cd: i16| (f32::from(cd) * cd_gain + adpcm * adpcm_gain) as i16;
        if self.samples.len() >= MAX_BUFFERED {
            self.samples.pop_front();
        }
        self.samples.push_back(self.sample.map(mix));
    }

    /// Add the sound of the unit to samples of the console.
    pub fn mix_into(&mut self, output: &mut [i16]) {
        let frames = output.as_chunks_mut::<2>().0;
        // Much more than is asked for was skipped.
        let excess = self.samples.len().saturating_sub(frames.len() * 9 / 8);
        self.samples.drain(..excess);
        for frame in frames {
            self.last = self.samples.pop_front().unwrap_or(self.last);
            for (output, sample) in frame.iter_mut().zip(self.last) {
                *output = output.saturating_add(sample);
            }
        }
    }

    // --- Registers ---

    fn irq_flags(&self) -> u8 {
        let mut flags = 0;
        for (is_set, bit) in [
            (self.adpcm.is_below_half(), irq::HALF),
            (self.adpcm.is_at_end(), irq::END),
            (self.drive.phase() == Phase::DataIn, irq::DATA),
            (
                matches!(self.drive.phase(), Phase::Status | Phase::MessageIn),
                irq::DONE,
            ),
        ] {
            if is_set {
                flags |= bit;
            }
        }
        flags
    }

    pub fn irq(&self) -> bool {
        self.irq_flags() & self.irq_mask & irq::ALL != 0
    }

    /// Read a register without what the read does, at a time in master clocks.
    pub fn peek(&self, address: u32, now: u64) -> u8 {
        let has_super_ram = !self.super_ram.is_empty();
        if address & 0x200 != 0 {
            return match &self.arcade {
                Some(card) => card.peek(address as u8),
                None => 0xFF,
            };
        }
        if address & 0xC8 == 0xC0 && has_super_ram {
            return SUPER_SIGNATURE[address as usize & 7];
        }
        let sample = self.sample[usize::from(self.is_right)].to_le_bytes();
        match address & 0xF {
            0x0 => self.drive.lines(),
            0x1 | 0x8 => self.drive.output().unwrap_or(self.bus),
            0x2 => self.irq_mask,
            0x3 => self.irq_flags() | if self.is_right { SIDE } else { 0 },
            0x4 => self.reset,
            n @ 0x5..=0x6 => sample[n as usize - 5],
            // TODO: The subchannels with text and pictures (CD+G)
            0x7 => 0,
            0xA => self.adpcm.peek(),
            0xB => self.dma,
            0xC => self.adpcm.status(now),
            0xD => self.adpcm.control(),
            _ => 0,
        }
    }

    pub fn read(&mut self, address: u32, now: u64) -> u8 {
        let val = self.peek(address, now);
        if address & 0x200 != 0 {
            return match &mut self.arcade {
                Some(card) => card.read(address as u8),
                None => val,
            };
        }
        if address & 0xC0 == 0xC0 {
            return val;
        }
        match address & 0xF {
            0x3 => self.is_right = !self.is_right,
            0x8 => {
                self.drive.skip_byte();
                self.check_transfer();
            }
            0xA => {
                self.adpcm.read(now);
            }
            _ => {}
        }
        val
    }

    pub fn write(&mut self, address: u32, val: u8, now: u64) {
        if address & 0x200 != 0 {
            if let Some(card) = &mut self.arcade {
                card.write(address as u8, val);
            }
            return;
        }
        match address & 0xF {
            0x0 => self.drive.select(),
            0x1 => self.bus = val,
            0x2 => {
                self.irq_mask = val;
                self.drive.set_acknowledge(val & ACKNOWLEDGE != 0, self.bus);
                self.check_transfer();
            }
            0x4 => {
                self.reset = val;
                if val & RESET != 0 {
                    self.drive.reset();
                    self.irq_mask &= !ACKNOWLEDGE;
                }
            }
            0x8 => self.adpcm.set_address_low(val),
            0x9 => self.adpcm.set_address_high(val),
            0xA => self.adpcm.write(val, now),
            0xB => self.dma = val,
            0xD => self.adpcm.set_control(val),
            0xE => self.adpcm.set_rate(val),
            0xF => {
                self.fader = val;
                self.faded = 0;
            }
            _ => {}
        }
    }

    // --- Memory ---

    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// RAM and ports in the pages of a card, which are there with a system card
    pub fn peek_card(&self, address: u32) -> Option<u8> {
        let page = address >> 13;
        if SUPER_RAM_PAGES.contains(&page) {
            let at = address - (SUPER_RAM_PAGES.start() << 13);
            return self.super_ram.get(at as usize).copied();
        }
        let card = self.arcade.as_ref()?;
        ARCADE_PAGES
            .contains(&page)
            .then(|| card.peek_data(page as usize))
    }

    pub fn read_card(&mut self, address: u32) -> Option<u8> {
        let page = address >> 13;
        match &mut self.arcade {
            Some(card) if ARCADE_PAGES.contains(&page) => Some(card.read_data(page as usize)),
            _ => self.peek_card(address),
        }
    }

    pub fn write_card(&mut self, address: u32, val: u8) {
        let page = address >> 13;
        if SUPER_RAM_PAGES.contains(&page) {
            let at = address - (SUPER_RAM_PAGES.start() << 13);
            if let Some(cell) = self.super_ram.get_mut(at as usize) {
                *cell = val;
            }
        } else if let Some(card) = &mut self.arcade {
            if ARCADE_PAGES.contains(&page) {
                card.write_data(page as usize, val);
            }
        }
    }

    pub fn read_ram(&self, address: u32) -> u8 {
        self.ram[address as usize & (RAM_SIZE - 1)]
    }

    pub fn write_ram(&mut self, address: u32, val: u8) {
        self.ram[address as usize & (RAM_SIZE - 1)] = val;
    }
}

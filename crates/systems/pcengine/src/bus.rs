//! Memory map and time
//!
//! The processor sees 2 MB in 256 pages of 8 KB:
//!
//! | Pages | |
//! | --- | --- |
//! | `$00`-`$7F` | HuCard |
//! | `$F7` | Backup memory |
//! | `$F8`-`$FB` | RAM: 8 KB four times, or 32 KB in the SuperGrafx |
//! | `$FF` | Chips |
//!
//! All chips run while the processor does an access, so that a program sees them as they
//! are in that moment.

use crate::backup::Backup;
use crate::card::HuCard;
use crate::pad::Port;
use crate::vce::{Picture, Vce, MASTER_HZ};
use crate::vdc::Vdc;
use crate::vpc::Vpc;
use emu_core::apu::huc6280_psg::Revision;
use emu_core::apu::Huc6280Psg;
use emu_core::cpu_huc6280::{interrupt, BusHuc6280, Interrupts, Timer};
use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

/// Master clocks for a cycle of the processor, fast and slow
const FAST_CLOCKS: u32 = 3;
const SLOW_CLOCKS: u32 = 12;
/// Master clocks for a clock of the sound generator
const PSG_CLOCKS: u64 = 6;

const RAM_SIZE: usize = 0x2000;

/// Bits that the pad port always has: no CD-ROM unit, and two that are not connected
const PORT_BITS: u8 = 0xB0;
/// And one that only the consoles from Japan have
const PORT_JAPAN: u8 = 0x40;

/// The console
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Model {
    #[default]
    PcEngine,
    /// With two video controllers and more RAM
    SuperGrafx,
}

impl OptionValue for Model {
    fn choices() -> Vec<Self> {
        vec![Self::PcEngine, Self::SuperGrafx]
    }

    fn label(self) -> String {
        match self {
            Self::PcEngine => "PC Engine / TurboGrafx-16",
            Self::SuperGrafx => "SuperGrafx",
        }
        .into()
    }
}

/// Where the console was sold. Some American games do not start on a console from
/// Japan, but nothing is known to need one from there.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Region {
    #[default]
    America,
    Japan,
}

impl OptionValue for Region {
    fn choices() -> Vec<Self> {
        vec![Self::America, Self::Japan]
    }

    fn label(self) -> String {
        match self {
            Self::America => "America (TurboGrafx-16)",
            Self::Japan => "Japan (PC Engine)",
        }
        .into()
    }
}

/// Everything but the processor
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Hardware {
    pub model: Model,
    pub region: Region,
    #[serde(skip)]
    pub card: Option<HuCard>,
    #[serde(with = "emu_core::serde_state::blob")]
    pub ram: Vec<u8>,
    pub backup: Backup,
    /// The backup memory is connected.
    pub has_backup: bool,
    pub port: Port,
    /// One, or two in the SuperGrafx
    pub vdcs: Vec<Vdc>,
    vpc: Vpc,
    pub vce: Vce,
    #[serde(skip)]
    pub picture: Picture,
    psg: Huc6280Psg,
    /// Clocks that the sound generator has run
    psg_clock: u64,
    interrupts: Interrupts,
    timer: Timer,
    /// Last value on the lines between the processor and its own chips
    io_buffer: u8,
    clocks_per_cycle: u32,
    /// Master clocks since the console was turned on
    pub clock: u64,
}

impl Hardware {
    pub fn new(model: Model) -> Self {
        let (ram_size, vdcs, revision) = match model {
            Model::PcEngine => (RAM_SIZE, 1, Revision::HuC6280),
            Model::SuperGrafx => (RAM_SIZE * 4, 2, Revision::HuC6280A),
        };
        Self {
            model,
            region: Region::default(),
            card: None,
            ram: vec![0; ram_size],
            backup: Backup::default(),
            has_backup: true,
            port: Port::default(),
            vdcs: vec![Vdc::new(); vdcs],
            vpc: Vpc::default(),
            vce: Vce::new(),
            picture: Picture::default(),
            psg: Huc6280Psg::new(revision, MASTER_HZ / PSG_CLOCKS as f64),
            psg_clock: 0,
            interrupts: Interrupts::default(),
            timer: Timer::default(),
            io_buffer: 0,
            clocks_per_cycle: SLOW_CLOCKS,
            clock: 0,
        }
    }

    /// Turn the console off and on, perhaps as another model. What is connected to it
    /// stays, and what has a battery keeps its contents.
    pub fn power_on(&mut self, model: Model) {
        let old = std::mem::replace(self, Self::new(model));
        self.region = old.region;
        self.card = old.card;
        self.backup = old.backup;
        self.has_backup = old.has_backup;
        self.port = old.port;
        self.port.reset();
        self.backup.reset();
        if let Some(card) = &mut self.card {
            card.reset();
        }
    }

    /// Continue from a state, if it is one of a console with a card like this.
    pub fn restore(&mut self, state: Self) -> bool {
        let new = Self::new(state.model);
        if state.ram.len() != new.ram.len() || state.vdcs.len() != new.vdcs.len() {
            return false;
        }
        let mut backup = self.backup.clone();
        if !backup.set_state(state.backup) {
            return false;
        }
        let mut picture = std::mem::take(&mut self.picture);
        picture.resume(&state.vce);
        // The user's settings stay as they are.
        let mut port = state.port;
        port.kind = self.port.kind;
        port.has_multitap = self.port.has_multitap;
        port.buttons = self.port.buttons;
        *self = Self {
            card: self.card.take(),
            region: self.region,
            has_backup: self.has_backup,
            backup,
            picture,
            port,
            ..state
        };
        true
    }

    /// Whether the backup memory is there. A card with its own takes its place, since
    /// there is one save file.
    pub fn uses_backup(&self) -> bool {
        self.has_backup && !self.card.as_ref().is_some_and(HuCard::has_ram)
    }

    // --- Time ---

    fn run(&mut self, clocks: u32) {
        self.clock += clocks as u64;
        let vpc = self.vpc;
        let mix = |x, dots| vpc.choose(x, dots);
        let picture = &mut self.picture;
        self.vce.run(clocks, &mut self.vdcs, picture, mix);
        let irq = self.vdcs.iter().any(Vdc::irq);
        self.interrupts.set(interrupt::IRQ1, irq);
        if self.timer.run(clocks / FAST_CLOCKS) {
            self.interrupts.set(interrupt::TIMER, true);
        }
    }

    #[inline]
    fn cycle(&mut self) {
        self.run(self.clocks_per_cycle);
    }

    /// Let the sound generator catch up.
    fn run_psg(&mut self) {
        let now = self.clock / PSG_CLOCKS;
        self.psg.run((now - self.psg_clock) as u32);
        self.psg_clock = now;
    }

    pub fn take_samples(&mut self, count: usize) -> Vec<i16> {
        self.run_psg();
        self.psg.take_samples(count)
    }

    // --- Chips ---

    /// The video controller at an address, if there is one
    fn video_at(&self, address: u32) -> Option<usize> {
        match (self.model, address & 0x18) {
            (Model::PcEngine, _) | (_, 0) => Some(0),
            (_, 0x10) => Some(1),
            _ => None,
        }
    }

    fn write_video(&mut self, n: usize, address: u32, val: u8) {
        self.wait_for_video(n, address);
        self.vdcs[n].write(address as u8 & 3, val);
        self.update_video_irq();
    }

    /// An access to the video controller takes one cycle more, and longer if it is
    /// still busy with the last one.
    fn wait_for_video(&mut self, n: usize, address: u32) {
        self.cycle();
        while self.vdcs[n].must_wait(address as u8 & 3) {
            self.cycle();
        }
    }

    fn update_video_irq(&mut self) {
        let irq = self.vdcs.iter().any(Vdc::irq);
        self.interrupts.set(interrupt::IRQ1, irq);
    }

    fn port_value(&self) -> u8 {
        let region = match self.region {
            Region::America => 0,
            Region::Japan => PORT_JAPAN,
        };
        PORT_BITS | region | self.port.read()
    }

    /// What a chip of the processor gives, without the video chips
    fn peek_io(&self, address: u32) -> u8 {
        let buffer = self.io_buffer;
        match address >> 10 & 7 {
            3 => self.timer.read() | buffer & 0x80,
            4 => self.port_value(),
            5 => {
                let val = self.interrupts.read(address as u8);
                val.map_or(buffer, |val| val | buffer & 0xF8)
            }
            2 => buffer,
            _ => 0xFF,
        }
    }

    fn read_io(&mut self, address: u32) -> u8 {
        match address >> 10 & 7 {
            0 => {
                self.cycle();
                match self.video_at(address) {
                    Some(n) => {
                        while self.vdcs[n].must_wait(address as u8 & 3) {
                            self.cycle();
                        }
                        let val = self.vdcs[n].read(address as u8 & 3);
                        self.update_video_irq();
                        val
                    }
                    None if address & 0x18 == 8 => self.vpc.read(address as u8),
                    None => 0xFF,
                }
            }
            1 => {
                self.cycle();
                self.vce.read(address as u8)
            }
            2..=5 => {
                self.io_buffer = self.peek_io(address);
                self.io_buffer
            }
            6 => {
                // TODO: The CD-ROM² units
                self.backup.read_register(address);
                0xFF
            }
            _ => 0xFF,
        }
    }

    fn write_io(&mut self, address: u32, val: u8) {
        let area = address >> 10 & 7;
        if let 2..=5 = area {
            self.io_buffer = val;
        }
        match area {
            0 => match self.video_at(address) {
                Some(n) => self.write_video(n, address, val),
                None => {
                    self.cycle();
                    if address & 0x18 == 8 {
                        self.vpc.write(address as u8, val);
                    }
                }
            },
            1 => {
                self.cycle();
                self.vce.write(address as u8, val);
            }
            2 => {
                self.run_psg();
                self.psg.write(address as u8, val);
            }
            3 => self.timer.write(address as u8, val),
            4 => self.port.write(val),
            5 => self.interrupts.write(address as u8, val),
            6 => self.backup.write_register(address, val),
            _ => {}
        }
    }

    fn ram_at(&self, address: u32) -> usize {
        address as usize & (self.ram.len() - 1)
    }

    /// Read all but the chips.
    fn read_memory(&self, address: u32) -> u8 {
        match address >> 13 {
            0..=0x7F => self.card.as_ref().map_or(0xFF, |card| card.read(address)),
            0xF7 if self.uses_backup() => self.backup.read(address),
            0xF8..=0xFB => self.ram[self.ram_at(address)],
            _ => 0xFF,
        }
    }
}

impl BusHuc6280 for Hardware {
    #[inline]
    fn read(&mut self, address: u32) -> u8 {
        self.cycle();
        match address >> 13 {
            0xFF => self.read_io(address),
            _ => self.read_memory(address),
        }
    }

    #[inline]
    fn write(&mut self, address: u32, val: u8) {
        self.cycle();
        match address >> 13 {
            0..=0x7F => {
                if let Some(card) = &mut self.card {
                    card.write(address, val);
                }
            }
            0xF7 if self.uses_backup() => self.backup.write(address, val),
            0xF8..=0xFB => {
                let at = self.ram_at(address);
                self.ram[at] = val;
            }
            0xFF => self.write_io(address, val),
            _ => {}
        }
    }

    #[inline]
    fn idle(&mut self) {
        self.cycle();
    }

    fn write_video(&mut self, port: u8, val: u8) {
        self.cycle();
        let n = match self.model {
            Model::PcEngine => 0,
            Model::SuperGrafx => self.vpc.target(),
        };
        self.write_video(n, port as u32, val);
    }

    fn peek(&self, address: u32) -> u8 {
        if address >> 13 != 0xFF {
            return self.read_memory(address);
        }
        match address >> 10 & 7 {
            0 => match self.video_at(address) {
                Some(n) => self.vdcs[n].peek(address as u8 & 3),
                None if address & 0x18 == 8 => self.vpc.read(address as u8),
                None => 0xFF,
            },
            1 => self.vce.peek(address as u8),
            _ => self.peek_io(address),
        }
    }

    #[inline]
    fn interrupts(&self) -> u8 {
        self.interrupts.active()
    }

    fn set_high_speed(&mut self, high: bool) {
        self.clocks_per_cycle = if high { FAST_CLOCKS } else { SLOW_CLOCKS };
    }
}

//! Atari 2600 cartridges.
//!
//! The console gives a cartridge 4 KB of address space ($1000-$1FFF) and no
//! read/write or clock signal, so everything beyond a plain 4 KB ROM is
//! triggered by addresses. A cartridge sees every bus access of the CPU, not
//! only its own, and several boards make use of that.
//!
//! The 4 KB window is modelled as 32 pages of 128 bytes that point into ROM or
//! RAM. Cartridge RAM has separate addresses for reading and writing. A read
//! from the write addresses stores whatever is on the data bus.
//!
//! The boards are listed in [`Scheme`]; [`detect`] finds out which one an
//! image needs.
//!
//! # References
//!
//! - Kevin Horton, "Mostly Inclusive Atari 2600 Mapper / Selected Hardware
//!   Document"
//! - <https://problemkaputt.de/2k6specs.htm>
//! - US patent 4,644,495 (Pitfall II's display processor chip)

mod cdf;
mod detect;
mod dpc;
mod dpc_plus;
mod flash;
mod harmony;
mod score_flash;
mod supercharger;

use crate::controller::ControllerKind;
use cdf::Cdf;
use dpc::Dpc;
use dpc_plus::DpcPlus;
use score_flash::BUSY;
use serde::{Deserialize, Serialize};
use supercharger::Supercharger;
use thiserror::Error;

pub use cdf::Version as CdfVersion;
pub use score_flash::ScoreFlash;

/// Largest supported image: 512 KB
const MAX_SIZE: usize = 0x80000;

const PAGE_SIZE: usize = 0x80;
const PAGES: usize = 0x1000 / PAGE_SIZE;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CartridgeError {
    #[error("Unsupported cartridge size: {0} bytes")]
    InvalidSize(usize),
}

/// Bank switching scheme
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Scheme {
    /// Up to 4 KB, mirrored to fill the window
    Plain,
    /// 4 KB with 128 bytes of RAM
    PlainRam,
    /// CommaVid: 2 KB ROM, 1 KB RAM
    CommaVid,
    /// Atari 8 KB: $1FF8-$1FF9
    F8,
    /// Atari 16 KB: $1FF6-$1FF9
    F6,
    /// Atari 32 KB: $1FF4-$1FFB
    F4,
    /// The same with 128 bytes of RAM ("Superchip")
    F8Ram,
    F6Ram,
    F4Ram,
    /// CBS RAM Plus: 12 KB at $1FF8-$1FFA, 256 bytes of RAM
    Fa,
    /// Harmony/Melody 24-28 KB at $1FF5-$1FFB, 256 bytes of RAM. With 28 KB,
    /// $1FF4 copies the RAM to and from [flash memory](score_flash).
    Fa2,
    /// Activision 8 KB, switched by JSR and RTS
    Fe,
    /// Parker Bros. 8 KB: three 1 KB slices, $1FE0-$1FF7
    E0,
    /// Parker Bros. boards made in Brazil: slices switched at $0380-$03FF
    E0Brazil,
    /// M Network 8-16 KB with 2 KB RAM
    E7,
    /// Dynacom Megaboy: $1FF0 steps through 16 banks
    F0,
    /// Homebrew 64 KB: $1FE0-$1FEF
    Ef,
    EfRam,
    /// CPUWIZ 128 KB: $1FC0-$1FDF
    Df,
    DfRam,
    /// CPUWIZ 256 KB: $1F80-$1FBF
    Bf,
    BfRam,
    /// Tigervision: 2 KB banks, writes to $00-$3F
    Tigervision,
    /// The same with up to 32 KB of RAM through writes to $3E
    TigervisionRam,
    /// 3E+: four 1 KB slices of ROM or RAM
    TigervisionPlus,
    /// UA Limited 8 KB: $0220/$0240
    Ua,
    /// The same with the banks swapped (Brazil)
    UaSwapped,
    /// Econobanking 8 KB: $0800/$0840
    Econobanking,
    /// Fotomania 8 KB: $06A0/$06C0
    Fotomania,
    /// Superbanking up to 256 KB: $0800-$0FFF
    Superbanking,
    /// AtariAge X07 64 KB
    X07,
    /// Tarzan prototype 16 KB: $1FF0/$1FF1/$1FF8/$1FF9
    Jane,
    /// Wickstead Design 8 KB with 64 bytes of RAM
    Wickstead,
    /// Menu Driven Megacart: $0800-$0BFF
    Megacart,
    /// Several games, one after the other each time the power is turned on
    Multicart {
        games: u8,
    },
    /// Pitfall II with its display processor chip
    Dpc,
    /// Starpath Supercharger tape images
    Supercharger,
    /// Harmony/Melody with ARM code: DPC extended for homebrew games
    DpcPlus,
    /// Harmony/Melody with ARM code: data streams
    Cdf {
        version: CdfVersion,
    },
}

impl Scheme {
    pub fn name(self) -> String {
        match self {
            Scheme::Plain => "ROM".into(),
            Scheme::PlainRam => "ROM + 128 bytes RAM".into(),
            Scheme::CommaVid => "CommaVid".into(),
            Scheme::F8Ram => "F8 + RAM".into(),
            Scheme::F6Ram => "F6 + RAM".into(),
            Scheme::F4Ram => "F4 + RAM".into(),
            Scheme::EfRam => "EF + RAM".into(),
            Scheme::DfRam => "DF + RAM".into(),
            Scheme::BfRam => "BF + RAM".into(),
            Scheme::Tigervision => "3F (Tigervision)".into(),
            Scheme::TigervisionRam => "3E".into(),
            Scheme::TigervisionPlus => "3E+".into(),
            Scheme::Econobanking => "0840 (Econobanking)".into(),
            Scheme::Multicart { games } => format!("{games}-in-1"),
            Scheme::Dpc => "DPC".into(),
            Scheme::DpcPlus => "DPC+".into(),
            Scheme::Cdf { version } => version.name().into(),
            other => format!("{other:?}").to_uppercase(),
        }
    }

    /// Range of addresses that select 4 KB banks 0, 1, 2, ...
    fn hotspots(self) -> Option<std::ops::RangeInclusive<u16>> {
        Some(match self {
            Scheme::F8 | Scheme::F8Ram | Scheme::Dpc => 0x1FF8..=0x1FF9,
            Scheme::F6 | Scheme::F6Ram => 0x1FF6..=0x1FF9,
            Scheme::F4 | Scheme::F4Ram => 0x1FF4..=0x1FFB,
            Scheme::Fa => 0x1FF8..=0x1FFA,
            Scheme::Fa2 => 0x1FF5..=0x1FFB,
            Scheme::Ef | Scheme::EfRam => 0x1FE0..=0x1FEF,
            Scheme::Df | Scheme::DfRam => 0x1FC0..=0x1FDF,
            Scheme::Bf | Scheme::BfRam => 0x1F80..=0x1FBF,
            _ => return None,
        })
    }

    fn ram_size(self) -> usize {
        match self {
            Scheme::PlainRam
            | Scheme::F8Ram
            | Scheme::F6Ram
            | Scheme::F4Ram
            | Scheme::EfRam
            | Scheme::DfRam
            | Scheme::BfRam => 0x80,
            Scheme::Fa | Scheme::Fa2 => 0x100,
            Scheme::CommaVid => 0x400,
            Scheme::E7 => 0x800,
            Scheme::Wickstead => 0x40,
            Scheme::TigervisionRam | Scheme::TigervisionPlus => 0x8000,
            _ => 0,
        }
    }
}

/// What a page of the window shows; offsets are within ROM and RAM
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Page {
    Rom(u32),
    RamRead(u32),
    RamWrite(u32),
}

/// Wickstead Design: ROM banks of the four slices per selection
const WICKSTEAD_BANKS: [[usize; 4]; 8] = [
    [0, 0, 1, 3],
    [0, 1, 2, 3],
    [4, 5, 6, 7],
    [7, 4, 2, 3],
    [0, 0, 6, 7],
    [0, 1, 7, 6],
    [2, 3, 4, 5],
    [6, 0, 5, 1],
];
/// Cycles until a Wickstead selection takes effect
const WICKSTEAD_DELAY: u8 = 3;

/// An inserted cartridge
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cartridge {
    scheme: Scheme,
    #[serde(skip)]
    rom: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    pages: [Page; PAGES],
    /// Selected 4 KB bank, or game of a multicart
    bank: usize,
    /// The last access was to $01FE (Activision's FE)
    fe_armed: bool,
    /// Wickstead: next selection and cycles until it is made
    delayed_bank: usize,
    delay: u8,
    dpc: Option<Dpc>,
    supercharger: Option<Supercharger>,
    dpc_plus: Option<DpcPlus>,
    cdf: Option<Cdf>,
    /// FA2 with 28 KB. Like a disk, it is not part of save states: an old one
    /// must not take away later scores.
    #[serde(skip)]
    score_flash: Option<ScoreFlash>,
    /// Cycles until the flash memory is ready
    #[serde(default)]
    flash_wait: u32,
    /// The game has not been told yet that the flash memory is ready
    #[serde(default)]
    flash_started: bool,
}

/// Whether an image says that it is for a cartridge of this console
pub fn has_signature(image: &[u8]) -> bool {
    detect::detect_harmony(image).is_some()
}

/// Whether images of this console often have this size. That is about all
/// there is to recognize them by, as they have no header.
pub fn is_common_size(len: usize) -> bool {
    matches!(
        len,
        0x800 | 0x1000 | 0x1800 | 0x2000 | 0x2800 | 0x28FF | 0x3000 | 0x4000 | 0x8000
    ) || (len > 0
        && len <= 32 * supercharger::LOAD_SIZE
        && len.is_multiple_of(supercharger::LOAD_SIZE))
}

impl Cartridge {
    /// Insert a cartridge, choosing the board by the contents of the image.
    pub fn new(image: &[u8]) -> Result<Self, CartridgeError> {
        if image.is_empty() || image.len() > MAX_SIZE {
            return Err(CartridgeError::InvalidSize(image.len()));
        }
        Ok(Self::with_scheme(image, detect::detect(image)))
    }

    pub fn with_scheme(image: &[u8], scheme: Scheme) -> Self {
        let mut rom = image.to_vec();
        match scheme {
            Scheme::Supercharger => {}
            Scheme::Dpc => rom.resize(dpc::IMAGE_SIZE, 0),
            Scheme::DpcPlus => dpc_plus::pad(&mut rom),
            _ => pad(&mut rom),
        }
        let has_score_flash = scheme == Scheme::Fa2 && rom.len() == 0x7000;
        let mut cartridge = Self {
            scheme,
            rom,
            ram: vec![0; scheme.ram_size()],
            pages: [Page::Rom(0); PAGES],
            bank: 0,
            fe_armed: false,
            delayed_bank: 0,
            delay: 0,
            dpc: None,
            supercharger: None,
            dpc_plus: None,
            cdf: None,
            score_flash: has_score_flash.then(ScoreFlash::default),
            flash_wait: 0,
            flash_started: false,
        };
        cartridge.power_on();
        cartridge
    }

    pub fn scheme(&self) -> Scheme {
        self.scheme
    }

    /// Controller that the program needs in a port, as far as its code tells
    pub fn controller(&self, port: usize) -> Option<ControllerKind> {
        if detect::wants_quadtari(&self.rom, port) {
            return Some(ControllerKind::QuadTari);
        }
        detect::reads_light_gun(&self.rom, port).then_some(ControllerKind::LightGun)
    }

    pub fn size(&self) -> usize {
        self.rom.len()
    }

    /// The 4 KB bank at the end of the window
    pub fn current_bank(&self) -> usize {
        if let Some(dpc_plus) = &self.dpc_plus {
            return dpc_plus.bank();
        }
        if let Some(cdf) = &self.cdf {
            return cdf.bank();
        }
        match self.pages[PAGES - 1] {
            Page::Rom(offset) => offset as usize / 0x1000,
            _ => 0,
        }
    }

    pub fn score_flash(&self) -> Option<&ScoreFlash> {
        self.score_flash.as_ref()
    }

    pub fn score_flash_mut(&mut self) -> Option<&mut ScoreFlash> {
        self.score_flash.as_mut()
    }

    /// Take the ROM and flash memory from the cartridge that is inserted,
    /// after loading a saved state.
    pub fn restore_rom(&mut self, inserted: &mut Cartridge) {
        self.rom = std::mem::take(&mut inserted.rom);
        self.score_flash = inserted.score_flash.take();
    }

    /// Whether a saved state belongs to a cartridge like this one
    pub fn matches(&self, inserted: &Cartridge) -> bool {
        self.scheme == inserted.scheme && self.ram.len() == inserted.ram.len()
    }

    /// Turning the power off and on. Multicarts go on to the next game.
    pub fn power_cycle(&mut self) {
        if let Scheme::Multicart { games } = self.scheme {
            self.bank = (self.bank + 1) % games as usize;
        }
        self.power_on();
    }

    fn power_on(&mut self) {
        self.ram.fill(0);
        self.fe_armed = false;
        self.delay = 0;
        self.flash_wait = 0;
        self.flash_started = false;
        match self.scheme {
            Scheme::Dpc => self.dpc = Some(Dpc::new()),
            Scheme::Supercharger => self.supercharger = Some(Supercharger::new()),
            Scheme::DpcPlus => self.dpc_plus = Some(DpcPlus::new(&self.rom)),
            Scheme::Cdf { version } => self.cdf = Some(Cdf::new(version, &self.rom)),
            _ => {}
        }
        let last = self.rom.len() / 0x1000;
        match self.scheme {
            // Most boards start in any bank, and their games can handle that.
            // The last one works for the few that cannot, except where the
            // first one is known to be needed.
            Scheme::Plain
            | Scheme::PlainRam
            | Scheme::Fe
            | Scheme::Ua
            | Scheme::UaSwapped
            | Scheme::Econobanking
            | Scheme::Fotomania
            | Scheme::X07
            | Scheme::Jane
            | Scheme::Megacart => self.select_bank(0),
            Scheme::Dpc => self.select_bank(1),
            Scheme::F8
            | Scheme::F8Ram
            | Scheme::Fa
            | Scheme::Fa2
            | Scheme::F6
            | Scheme::F6Ram
            | Scheme::F4
            | Scheme::F4Ram
            | Scheme::Ef
            | Scheme::EfRam
            | Scheme::Df
            | Scheme::DfRam
            | Scheme::Bf
            | Scheme::BfRam => self.select_bank(self.start_bank()),
            Scheme::F0 | Scheme::Superbanking => self.select_bank(last.saturating_sub(1)),
            Scheme::Multicart { games } => {
                let size = self.rom.len() / games as usize;
                let start = self.bank * size;
                for i in 0..PAGES {
                    self.pages[i] = Page::Rom((start + i * PAGE_SIZE % size) as u32);
                }
            }
            Scheme::CommaVid => {
                self.map_ram(0x000, 0x400, 0, false);
                self.map_ram(0x400, 0x400, 0, true);
                self.map_rom(0x800, 0x800, 0);
            }
            Scheme::E0 | Scheme::E0Brazil => {
                for slice in 0..4 {
                    self.map_rom(slice * 0x400, 0x400, (slice + 4) * 0x400);
                }
            }
            Scheme::E7 => {
                self.map_rom(0x000, 0x800, 0);
                self.map_rom(0x800, 0x800, self.rom.len() - 0x800);
                self.select_e7_ram(0);
            }
            Scheme::Tigervision | Scheme::TigervisionRam => {
                self.map_rom(0x000, 0x800, 0);
                self.map_rom(0x800, 0x800, self.rom.len() - 0x800);
            }
            Scheme::TigervisionPlus => {
                // Only the last slice is defined at power on
                for slice in 0..4 {
                    self.map_rom(slice * 0x400, 0x400, 0);
                }
            }
            Scheme::Wickstead => self.select_wickstead(0),
            // These map their memory themselves
            Scheme::Supercharger | Scheme::DpcPlus | Scheme::Cdf { .. } => {}
        }
    }

    /// Bank to start in: the first one with a reset vector into the window
    /// that leads to code. Atari's 8 KB boards start with their second one.
    fn start_bank(&self) -> usize {
        let banks = self.rom.len() / 0x1000;
        let first = matches!(self.scheme, Scheme::F8 | Scheme::F8Ram) as usize;
        let has_entry = |bank: &usize| {
            let bank = &self.rom[bank * 0x1000..][..0x1000];
            let vector = u16::from_le_bytes([bank[0xFFC], bank[0xFFD]]);
            let entry = &bank[(vector & 0xFFF) as usize..];
            vector & 0x1000 != 0
                && vector != 0xFFFF
                && entry.len() > 4
                && entry[..4].iter().any(|&b| b != entry[0])
                // No program starts with one of the undocumented opcodes
                && entry[0] & 3 != 3
        };
        (first..banks)
            .chain(0..first)
            .find(has_entry)
            .unwrap_or(first)
    }

    fn map(&mut self, start: usize, len: usize, page: impl Fn(u32) -> Page) {
        for i in 0..len / PAGE_SIZE {
            self.pages[start / PAGE_SIZE + i] = page((i * PAGE_SIZE) as u32);
        }
    }

    /// Show ROM from `offset` (wrapped to the ROM's size) in the window.
    fn map_rom(&mut self, start: usize, len: usize, offset: usize) {
        let offset = offset % self.rom.len();
        self.map(start, len, |i| Page::Rom(offset as u32 + i));
    }

    fn map_ram(&mut self, start: usize, len: usize, offset: usize, write: bool) {
        let offset = (offset % self.ram.len()) as u32;
        self.map(start, len, |i| {
            if write {
                Page::RamWrite(offset + i)
            } else {
                Page::RamRead(offset + i)
            }
        });
    }

    fn select_bank(&mut self, bank: usize) {
        self.bank = bank;
        self.map_rom(0, 0x1000, bank * 0x1000);
        let ram = self.scheme.ram_size();
        if matches!(ram, 0x80 | 0x100) {
            self.map_ram(0, ram, 0, true);
            self.map_ram(ram, ram, 0, false);
        }
    }

    fn select_e7_ram(&mut self, bank: usize) {
        self.map_ram(0x800, 0x100, 0x400 + bank * 0x100, true);
        self.map_ram(0x900, 0x100, 0x400 + bank * 0x100, false);
    }

    fn select_wickstead(&mut self, bank: usize) {
        self.bank = bank;
        for (slice, rom_bank) in WICKSTEAD_BANKS[bank].iter().enumerate() {
            self.map_rom(slice * 0x400, 0x400, rom_bank * 0x400);
        }
    }

    /// Read without side effects. `None` where the cartridge does not drive
    /// the bus.
    pub fn peek(&self, addr: u16) -> Option<u8> {
        if let Some(supercharger) = &self.supercharger {
            return Some(supercharger.peek(addr));
        }
        if let Some(dpc_plus) = &self.dpc_plus {
            return Some(dpc_plus.peek(addr, &self.rom));
        }
        if let Some(cdf) = &self.cdf {
            return Some(cdf.peek(addr, &self.rom));
        }
        let offset = addr as usize & 0xFFF;
        if self.scheme == Scheme::Wickstead && offset < 0x80 {
            return (offset < 0x40).then(|| self.ram[offset]);
        }
        let in_page = offset % PAGE_SIZE;
        match self.pages[offset / PAGE_SIZE] {
            Page::Rom(start) => Some(self.rom[start as usize + in_page]),
            Page::RamRead(start) => Some(self.ram[start as usize + in_page]),
            Page::RamWrite(_) => None,
        }
    }

    /// CPU access of the window. `bus` is the value on the data bus: the one
    /// written, or for reads the one left there. Returns the value read.
    pub fn access(&mut self, addr: u16, bus: u8, write: bool) -> Option<u8> {
        let offset = addr as usize & 0xFFF;
        if let Some(supercharger) = &mut self.supercharger {
            return supercharger.access(addr, write.then_some(bus), &self.rom);
        }
        if let Some(dpc_plus) = &mut self.dpc_plus {
            if write {
                dpc_plus.write(addr, bus, &self.rom);
                return None;
            }
            return Some(dpc_plus.read(addr, &self.rom));
        }
        if let Some(cdf) = &mut self.cdf {
            if write {
                cdf.write(addr, bus, &self.rom);
                return None;
            }
            return Some(cdf.read(addr, &self.rom));
        }
        if let Some(dpc) = &mut self.dpc {
            if offset < 0x80 {
                return dpc.access(offset as u8, bus, &self.rom[dpc::DISPLAY_DATA..]);
            }
        }
        if self.scheme == Scheme::Wickstead && offset < 0x80 {
            if offset >= 0x40 {
                self.ram[offset - 0x40] = bus;
            }
            return self.peek(addr);
        }
        if let Page::RamWrite(start) = self.pages[offset / PAGE_SIZE] {
            self.ram[start as usize + offset % PAGE_SIZE] = bus;
        }
        let value = self.peek(addr);
        if offset == 0xFF4 && self.score_flash.is_some() {
            let busy = self.access_score_flash();
            return value.map(|v| if busy { v | BUSY } else { v & !BUSY });
        }
        value
    }

    /// An access to $1FF4: start an operation of the flash memory, or ask for
    /// the one that runs. Returns whether it is busy.
    fn access_score_flash(&mut self) -> bool {
        if !self.flash_started {
            if let Some(flash) = &mut self.score_flash {
                self.flash_wait = flash.start(&mut self.ram);
                self.flash_started = self.flash_wait > 0;
            }
        } else if self.flash_wait == 0 {
            self.flash_started = false;
            ScoreFlash::finish(&mut self.ram);
        }
        self.flash_started
    }

    /// Let the time of a CPU cycle pass, also while the CPU is stopped, for
    /// the boards with a clock of their own. Returns a value that the
    /// cartridge makes the CPU write to AUDV0 while it is [busy](Self::is_busy).
    #[inline]
    pub fn tick(&mut self, cpu_clock: u32) -> Option<u8> {
        match self.scheme {
            Scheme::Dpc => {
                self.dpc.as_mut()?.tick(cpu_clock);
                None
            }
            Scheme::DpcPlus => self.dpc_plus.as_mut()?.tick(cpu_clock),
            Scheme::Cdf { .. } => self.cdf.as_mut()?.tick(cpu_clock, &self.rom),
            Scheme::Fa2 => {
                self.flash_wait = self.flash_wait.saturating_sub(1);
                None
            }
            _ => None,
        }
    }

    /// Whether the cartridge keeps the CPU waiting
    #[inline]
    pub fn is_busy(&self) -> bool {
        match self.scheme {
            Scheme::DpcPlus => self.dpc_plus.as_ref().is_some_and(DpcPlus::is_busy),
            Scheme::Cdf { .. } => self.cdf.as_ref().is_some_and(Cdf::is_busy),
            _ => false,
        }
    }

    /// Called at the end of every bus access of the CPU, with the address and
    /// data bus: switches banks.
    #[inline]
    pub fn snoop(&mut self, addr: u16, data: u8, write: bool) {
        let addr = addr & 0x1FFF;
        if let Some(range) = self.scheme.hotspots() {
            if range.contains(&addr) {
                let bank = (addr - range.start()) as usize;
                if bank * 0x1000 < self.rom.len() {
                    self.select_bank(bank);
                }
            }
            return;
        }
        match self.scheme {
            Scheme::Plain | Scheme::PlainRam | Scheme::CommaVid | Scheme::Multicart { .. } => {}
            Scheme::Supercharger => {
                if let Some(supercharger) = &mut self.supercharger {
                    supercharger.snoop(addr);
                }
            }
            Scheme::Fe => {
                // The high byte of a JSR or RTS address is the next thing on
                // the bus after the stack access
                if self.fe_armed {
                    self.select_bank((data & 0x20 == 0) as usize);
                }
                self.fe_armed = addr == 0x01FE;
            }
            Scheme::E0 => {
                if let 0x1FE0..=0x1FF7 = addr {
                    let slice = (addr as usize - 0x1FE0) / 8;
                    self.map_rom(slice * 0x400, 0x400, (addr as usize & 7) * 0x400);
                }
            }
            Scheme::E0Brazil => {
                if let 0x0380..=0x03FF = addr {
                    let bank = addr as usize & 7;
                    for slice in 0..3 {
                        if addr & 0x10 << slice == 0 {
                            self.map_rom(slice * 0x400, 0x400, bank * 0x400);
                        }
                    }
                }
            }
            Scheme::E7 => self.snoop_e7(addr),
            Scheme::F0 => {
                if addr == 0x1FF0 {
                    self.select_bank((self.bank + 1) % (self.rom.len() / 0x1000));
                }
            }
            Scheme::Tigervision => {
                if write && addr <= 0x3F {
                    self.map_rom(0, 0x800, data as usize * 0x800);
                }
            }
            Scheme::TigervisionRam => {
                if write && addr == 0x3E {
                    self.map_ram(0, 0x400, data as usize * 0x400, false);
                    self.map_ram(0x400, 0x400, data as usize * 0x400, true);
                } else if write && addr == 0x3F {
                    self.map_rom(0, 0x800, data as usize * 0x800);
                }
            }
            Scheme::TigervisionPlus => {
                let slice = (data >> 6) as usize * 0x400;
                let bank = data as usize & 0x3F;
                if write && addr == 0x3F {
                    self.map_rom(slice, 0x400, bank * 0x400);
                } else if write && addr == 0x3E {
                    self.map_ram(slice, 0x200, bank * 0x200, false);
                    self.map_ram(slice + 0x200, 0x200, bank * 0x200, true);
                }
            }
            Scheme::Ua | Scheme::UaSwapped => {
                let swapped = (self.scheme == Scheme::UaSwapped) as usize;
                match addr & 0x1260 {
                    0x0220 => self.select_bank(swapped),
                    0x0240 => self.select_bank(1 - swapped),
                    _ => {}
                }
            }
            Scheme::Econobanking => match addr & 0x1840 {
                0x0800 => self.select_bank(0),
                0x0840 => self.select_bank(1),
                _ => {}
            },
            Scheme::Fotomania => match addr & 0x16E0 {
                0x06A0 => self.select_bank(0),
                0x06C0 => self.select_bank(1),
                _ => {}
            },
            Scheme::Superbanking => {
                if addr & 0x1800 == 0x0800 {
                    self.select_bank(addr as usize & (self.rom.len() / 0x1000 - 1));
                }
            }
            Scheme::X07 => {
                if addr & 0x180F == 0x080D {
                    self.select_bank(addr as usize >> 4 & 0x0F);
                } else if addr & 0x1880 == 0 && self.bank >= 14 {
                    self.select_bank(14 | addr as usize >> 6 & 1);
                }
            }
            Scheme::Jane => match addr {
                0x1FF0 | 0x1FF1 => self.select_bank(addr as usize & 1),
                0x1FF8 | 0x1FF9 => self.select_bank(2 + (addr as usize & 1)),
                _ => {}
            },
            Scheme::Wickstead => {
                if self.delay != 0 {
                    self.delay -= 1;
                    if self.delay == 0 {
                        self.select_wickstead(self.delayed_bank);
                    }
                }
                if let 0x30..=0x3F = addr {
                    self.delayed_bank = addr as usize & 7;
                    self.delay = WICKSTEAD_DELAY;
                }
            }
            Scheme::Megacart if addr & 0x1C00 == 0x0800 => {
                self.select_bank(addr as usize & (self.rom.len() / 0x1000 - 1));
            }
            // Handled by the hotspot ranges above
            _ => {}
        }
    }

    fn snoop_e7(&mut self, addr: u16) {
        // Smaller ROMs use the upper hotspots
        let first = 8usize.saturating_sub(self.rom.len() / 0x800);
        match addr {
            0x1FE0..=0x1FE6 => {
                let bank = (addr as usize - 0x1FE0).saturating_sub(first);
                self.map_rom(0, 0x800, bank * 0x800);
            }
            0x1FE7 => {
                self.map_ram(0, 0x400, 0, true);
                self.map_ram(0x400, 0x400, 0, false);
            }
            0x1FE8..=0x1FEB => self.select_e7_ram(addr as usize & 3),
            _ => {}
        }
    }
}

/// Repeat small images to 4 KB and fill larger ones up to whole banks.
fn pad(rom: &mut Vec<u8>) {
    if rom.len() <= 0x1000 {
        let size = rom.len().next_power_of_two().max(PAGE_SIZE);
        rom.resize(size, 0xFF);
        while rom.len() < 0x1000 {
            rom.extend_from_within(..);
        }
    } else {
        rom.resize(rom.len().next_multiple_of(0x1000), 0xFF);
    }
}

#[cfg(test)]
mod tests;

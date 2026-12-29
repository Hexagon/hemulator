//! Cartridges
//!
//! A slot has 64 KB. A cartridge with more ROM than fits has a mapper: it shows
//! banks of the ROM in parts of the slot, selected by writes to the ROM. There is
//! no standard for it, and nothing in the file tells which one the cartridge has.
//! [`Mapper::detect`] finds out from the program, which is mostly right; for the
//! rest the user can choose. RAM with a battery is found when the program writes to
//! it, see [`Cartridge::guessed`].
//!
//! # References
//! - <https://www.msx.org/wiki/MegaROM_Mappers>
//! - <http://bifi.msxnet.org/msxnet/tech/scc>
//! - openMSX, for the details of the rare ones

use emu_core::apu::ym2413::{Variant, Ym2413};
use emu_core::apu::{Scc, SccMode};
use emu_core::media::SaveFile;
use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

/// Banks are 8 KB. Mappers with banks of 16 KB switch two at a time.
const BANK: usize = 0x2000;

/// Most RAM that a cartridge with a guessed mapper has: one bank for each window
const GUESSED_RAM: usize = 4 * BANK;

/// ROM of the FM-PAC, by C-BIOS
static MUSIC_ROM: &[u8] = include_bytes!("../assets/cbios_music_cart.rom");

/// What a program writes to 5FFEh and 5FFFh to see the RAM of the FM-PAC
const FM_PAC_KEY: [u8; 2] = [0x4D, 0x69];

/// Hardware of a cartridge
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Mapper {
    /// ROM of up to 64 KB, at the place that its header asks for
    Plain,
    /// Plain ROM in 8000h-BFFFh only, for programs in BASIC
    PlainBasic,
    /// Four banks of 8 KB, each selected by a write to itself
    Simple8,
    /// Two banks of 16 KB, each selected by a write to itself
    Simple16,
    /// Konami without SCC
    Konami,
    /// Konami with the SCC sound chip
    KonamiScc,
    Ascii8,
    /// With RAM and a battery
    Ascii8Sram2,
    Ascii8Sram8,
    /// Koei
    Ascii8Sram32,
    Ascii16,
    Ascii16Sram2,
    Ascii16Sram8,
    /// Konami Game Master 2
    GameMaster2,
    /// Irem R-Type
    RType,
    /// dB-Soft Cross Blaim
    CrossBlaim,
    /// Micronet Harry Fox - Yki no Maoh
    HarryFox,
    /// Konami Hai no Majutsushi: with a D/A converter
    KonamiDac,
    /// Konami Synthesizer: plain ROM with a D/A converter
    Synthesizer,
    /// Konami Sound Cartridge: 128 KB of RAM and the SCC-I
    SoundCartridge,
    /// Panasonic FM-PAC: MSX-MUSIC and RAM for the saves of games. Also the ROM of
    /// a built-in MSX-MUSIC, without the RAM.
    FmPac,
}

impl OptionValue for Mapper {
    fn choices() -> Vec<Self> {
        vec![
            Self::Plain,
            Self::PlainBasic,
            Self::Simple8,
            Self::Simple16,
            Self::Konami,
            Self::KonamiScc,
            Self::KonamiDac,
            Self::Ascii8,
            Self::Ascii8Sram2,
            Self::Ascii8Sram8,
            Self::Ascii8Sram32,
            Self::Ascii16,
            Self::Ascii16Sram2,
            Self::Ascii16Sram8,
            Self::GameMaster2,
            Self::RType,
            Self::CrossBlaim,
            Self::HarryFox,
            Self::Synthesizer,
            Self::FmPac,
        ]
    }

    fn label(self) -> String {
        match self {
            Self::Plain => "No mapper",
            Self::PlainBasic => "No mapper, BASIC program",
            Self::Simple8 => "Simple, 8 KB banks",
            Self::Simple16 => "Simple, 16 KB banks",
            Self::Konami => "Konami",
            Self::KonamiScc => "Konami SCC",
            Self::KonamiDac => "Konami with D/A converter",
            Self::Ascii8 => "ASCII 8 KB",
            Self::Ascii8Sram2 => "ASCII 8 KB, 2 KB save RAM",
            Self::Ascii8Sram8 => "ASCII 8 KB, 8 KB save RAM",
            Self::Ascii8Sram32 => "ASCII 8 KB, 32 KB save RAM (Koei)",
            Self::Ascii16 => "ASCII 16 KB",
            Self::Ascii16Sram2 => "ASCII 16 KB, 2 KB save RAM",
            Self::Ascii16Sram8 => "ASCII 16 KB, 8 KB save RAM",
            Self::GameMaster2 => "Konami Game Master 2",
            Self::RType => "Irem R-Type",
            Self::CrossBlaim => "Cross Blaim",
            Self::HarryFox => "Harry Fox",
            Self::Synthesizer => "Konami Synthesizer",
            Self::SoundCartridge => "Konami Sound Cartridge",
            Self::FmPac => "MSX-MUSIC (FM-PAC)",
        }
        .into()
    }
}

/// Little-endian word of the ROM
fn word(rom: &[u8], at: usize) -> u16 {
    match rom.get(at..at + 2) {
        Some(bytes) => u16::from_le_bytes([bytes[0], bytes[1]]),
        None => 0,
    }
}

/// The header that the BIOS looks for at the beginning of a page
fn has_header(rom: &[u8], at: usize) -> bool {
    rom.get(at..at + 16).is_some_and(|h| h.starts_with(b"AB"))
}

impl Mapper {
    /// Guess the mapper from the program
    pub fn detect(rom: &[u8]) -> Self {
        if has_header(rom, 0) && rom.get(0x1C..0x20) == Some(b"OPLL") {
            return Self::FmPac;
        }
        if rom.len() <= 0x1_0000 && (rom.len() < 0x1_0000 || !has_header(rom, 0)) {
            return if Self::is_basic(rom) {
                Self::PlainBasic
            } else {
                Self::Plain
            };
        }

        // Only Cross Blaim has its register at 4045h, among the ROM that programs run
        // from. It is the size that others leave plain.
        let is_register = |bytes: &[u8]| *bytes == [0x32, 0x45, 0x40];
        if rom.len() == 0x1_0000 && rom.windows(3).filter(|b| is_register(b)).count() >= 2 {
            return Self::CrossBlaim;
        }

        // A program selects its banks with LD (nn),A, where nn is an address that
        // the mapper listens to. Count those that each mapper has.
        let (mut ascii8, mut ascii16, mut konami, mut scc) = (0, 0, 0, 0);
        for at in (0..rom.len()).filter(|&at| rom[at] == 0x32) {
            match word(rom, at + 1) {
                0x5000 | 0x9000 | 0xB000 => scc += 1,
                0x4000 | 0x8000 | 0xA000 => konami += 1,
                0x6800 | 0x7800 => ascii8 += 1,
                0x77FF => ascii16 += 1,
                0x6000 => {
                    konami += 1;
                    ascii8 += 1;
                    ascii16 += 1;
                }
                0x7000 => {
                    scc += 1;
                    ascii8 += 1;
                    ascii16 += 1;
                }
                _ => {}
            }
        }
        // Without an address that only the mapper with 8 KB has, it is the other
        ascii8 -= i32::from(ascii8 > 0);
        let mut best = (0, Self::Simple8);
        for (count, mapper) in [
            (ascii8, Self::Ascii8),
            (ascii16, Self::Ascii16),
            (konami, Self::Konami),
            (scc, Self::KonamiScc),
        ] {
            if count > 0 && count >= best.0 {
                best = (count, mapper);
            }
        }
        best.1
    }

    /// The ROM has a program in BASIC, and nothing that starts by itself
    fn is_basic(rom: &[u8]) -> bool {
        if rom.len() > 0x4000 || !has_header(rom, 0) {
            return false;
        }
        let (init, basic) = (word(rom, 2), word(rom, 8));
        const RET: u8 = 0xC9;
        basic >> 14 == 2 && (init == 0 || init >> 14 == 2 && rom[init as usize % rom.len()] == RET)
    }

    /// Size of the RAM
    fn ram_size(self) -> usize {
        match self {
            Self::Ascii8Sram2 | Self::Ascii16Sram2 => 0x800,
            Self::Ascii8Sram8 | Self::Ascii16Sram8 | Self::GameMaster2 | Self::FmPac => 0x2000,
            Self::Ascii8Sram32 => 0x8000,
            Self::SoundCartridge => 0x2_0000,
            _ => 0,
        }
    }

    fn has_battery(self) -> bool {
        self.ram_size() > 0 && self != Self::SoundCartridge
    }

    fn has_scc(self) -> bool {
        matches!(self, Self::KonamiScc | Self::SoundCartridge)
    }
}

/// Address of the first byte of a plain ROM: the pointers in the header tell in
/// which page the ROM wants to be.
fn plain_start(rom: &[u8]) -> usize {
    let mut pages = [0; 3];
    for header in [0, 0x4000] {
        if has_header(rom, header) {
            for pointer in 0..4 {
                let address = word(rom, header + 2 + pointer * 2) as usize;
                let page = (address >> 14).wrapping_sub(header >> 14);
                if address != 0 && page <= 2 {
                    pages[page] += 1;
                }
            }
        }
    }
    let [first, second, third] = pages;
    if second > 0 && second >= first && second >= third {
        0x4000
    } else if first > 0 && first >= third {
        0x0000
    } else if third > 0 {
        0x8000
    } else {
        0x0000
    }
}

/// What is in 8 KB of the slot
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Bank {
    Nothing,
    Rom(u16),
    /// RAM, from an address in it on
    Ram(u32),
}

/// The parts that change
#[derive(Clone, Serialize, Deserialize)]
pub struct State {
    mapper: Mapper,
    banks: [Bank; 8],
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    scc: Option<Scc>,
    fm: Option<Ym2413>,
    /// Output of the FM chip since its last sample
    fm_level: f32,
    /// Sound Cartridge: values of the bank registers. FM-PAC: the switches at 7FF6h
    /// and 7FF7h, and what was written to 5FFEh and 5FFFh.
    registers: [u8; 4],
    /// Sound Cartridge
    mode: u8,
    /// Where the registers of the SCC are, as the upper byte of the address
    scc_window: Option<u8>,
    dac: u8,
    /// Guessed ASCII mappers: the bank of RAM in each window, if the program has
    /// selected a bank beyond the ROM
    #[serde(default)]
    beyond: [Option<u8>; 8],
}

/// An inserted cartridge
pub struct Cartridge {
    rom: Vec<u8>,
    state: State,
    save_file: SaveFile,
    /// The mapper is a guess, so there can be RAM that is not found yet
    finds_ram: bool,
}

impl Cartridge {
    /// A cartridge with the mapper that [`Mapper::detect`] finds.
    ///
    /// Nothing in the ROM tells whether there is RAM. With the ASCII mappers a
    /// program reaches it through bank numbers beyond the ROM, which show the ROM
    /// again on cartridges without RAM. Writing there has no effect on those, so
    /// a program that does it has RAM. Until then nothing is different, and the
    /// RAM begins with the ROM that was seen there. So a program without RAM
    /// that writes there all the same still finds what it has not written to.
    pub fn guessed(rom: Vec<u8>) -> Self {
        let mapper = Mapper::detect(&rom);
        let mut cartridge = Self::new(rom, mapper);
        cartridge.finds_ram = matches!(mapper, Mapper::Ascii8 | Mapper::Ascii16);
        cartridge
    }

    pub fn new(rom: Vec<u8>, mapper: Mapper) -> Self {
        let mut cartridge = Self {
            rom,
            state: State {
                mapper,
                banks: [Bank::Nothing; 8],
                ram: vec![0xFF; mapper.ram_size()],
                scc: None,
                fm: None,
                fm_level: 0.0,
                registers: [0; 4],
                mode: 0,
                scc_window: None,
                dac: 0x80,
                beyond: [None; 8],
            },
            save_file: SaveFile::default(),
            finds_ram: false,
        };
        if mapper == Mapper::FmPac {
            // The two switches are seen at the end of the RAM
            cartridge.state.ram[BANK - 2..].copy_from_slice(&FM_PAC_KEY);
        }
        cartridge.reset();
        cartridge
    }

    /// Konami Sound Cartridge
    pub fn sound_cartridge() -> Self {
        Self::new(Vec::new(), Mapper::SoundCartridge)
    }

    /// FM-PAC
    pub fn fm_pac() -> Self {
        Self::new(MUSIC_ROM.to_vec(), Mapper::FmPac)
    }

    pub fn mapper(&self) -> Mapper {
        self.state.mapper
    }

    /// Contents of the ROM, as in the file
    pub fn rom(&self) -> &[u8] {
        &self.rom
    }

    pub fn reset(&mut self) {
        let mapper = self.state.mapper;
        self.state.scc = mapper.has_scc().then(|| {
            Scc::new(if mapper == Mapper::SoundCartridge {
                SccMode::Compatible
            } else {
                SccMode::Scc
            })
        });
        self.state.fm = (mapper == Mapper::FmPac).then(|| Ym2413::new(Variant::Ym2413));
        self.state.fm_level = 0.0;
        self.state.registers = [0; 4];
        self.state.scc_window = None;
        self.state.dac = 0x80;
        self.state.beyond = [None; 8];
        if !mapper.has_battery() && !self.finds_ram {
            self.state.ram.fill(0xFF);
        }
        let rom = |banks: [u16; 4]| {
            let [a, b, c, d] = banks.map(Bank::Rom);
            let no = Bank::Nothing;
            [no, no, a, b, c, d, no, no]
        };
        self.state.banks = match mapper {
            Mapper::Plain | Mapper::Synthesizer => self.plain_banks(),
            Mapper::PlainBasic => {
                let mut banks = rom([0, 0, 0, self.mask() & 1]);
                banks[2..4].fill(Bank::Nothing);
                banks
            }
            Mapper::Simple8 | Mapper::Simple16 | Mapper::GameMaster2 | Mapper::HarryFox => {
                rom([0, 1, 2, 3])
            }
            Mapper::Konami | Mapper::KonamiDac | Mapper::KonamiScc => rom([0, 1, 2, 3]),
            Mapper::Ascii8 | Mapper::Ascii8Sram2 | Mapper::Ascii8Sram8 | Mapper::Ascii8Sram32 => {
                rom([0, 0, 0, 0])
            }
            Mapper::Ascii16 | Mapper::Ascii16Sram2 | Mapper::Ascii16Sram8 => rom([0, 1, 0, 1]),
            Mapper::RType => rom([0x2E, 0x2F, 0, 1]),
            Mapper::CrossBlaim => {
                self.select_cross_blaim(0);
                self.state.banks
            }
            Mapper::SoundCartridge => rom([0; 4]),
            Mapper::FmPac => {
                self.update_fm_pac();
                self.state.banks
            }
        };
        match mapper {
            Mapper::Konami | Mapper::KonamiDac | Mapper::KonamiScc => self.mirror_konami(),
            Mapper::SoundCartridge => {
                self.set_sound_cartridge_mode(0);
                for (bank, value) in (0..4).zip(0..) {
                    self.select_sound_cartridge(bank, value);
                }
            }
            _ => {}
        }
    }

    fn plain_banks(&self) -> [Bank; 8] {
        let count = self.rom.len().div_ceil(BANK).max(1);
        let start = plain_start(&self.rom) / BANK;
        // The ROM repeats in the rest of the slot
        std::array::from_fn(|bank| {
            let bank = bank.wrapping_sub(start);
            let bank = if bank < count {
                bank
            } else {
                bank & (count - 1)
            };
            Bank::Rom(bank as u16)
        })
    }

    /// Bits of a bank number that the ROM has
    fn mask(&self) -> u16 {
        let banks = self.rom.len().div_ceil(BANK).max(1);
        (banks.next_power_of_two() - 1) as u16
    }

    fn select(&mut self, at: usize, bank: u16) {
        self.state.banks[at] = Bank::Rom(bank & self.mask());
    }

    /// Select a bank of 16 KB
    fn select_16(&mut self, page: usize, bank: u8) {
        self.select(page * 2, bank as u16 * 2);
        self.select(page * 2 + 1, bank as u16 * 2 + 1);
    }

    pub fn read(&mut self, address: u16) -> u8 {
        if self.state.scc_window == Some((address >> 8) as u8 & 0xF8) {
            if let Some(scc) = &mut self.state.scc {
                return scc.read(address as u8);
            }
        }
        self.peek(address)
    }

    /// What a read would give, without its effects
    pub fn peek(&self, address: u16) -> u8 {
        if self.state.scc_window == Some((address >> 8) as u8 & 0xF8) {
            if let Some(scc) = &self.state.scc {
                return scc.peek(address as u8);
            }
        }
        if self.state.mapper == Mapper::FmPac {
            match address {
                0x7FF6 => return self.state.registers[0],
                0x7FF7 => return self.state.registers[1],
                _ => {}
            }
        }
        let offset = address as usize % BANK;
        match self.state.banks[address as usize / BANK] {
            Bank::Nothing => 0xFF,
            Bank::Rom(bank) => {
                let at = bank as usize * BANK + offset;
                self.rom.get(at).copied().unwrap_or(0xFF)
            }
            Bank::Ram(start) => {
                let offset = match self.state.mapper {
                    Mapper::GameMaster2 => offset & 0x0FFF,
                    _ => offset,
                };
                self.state.ram[(start as usize + offset) % self.state.ram.len()]
            }
        }
    }

    /// Whether a write can change the sound, so the output until now has to be
    /// computed before
    pub fn is_sound(&self, address: u16) -> bool {
        self.state.scc_window == Some((address >> 8) as u8 & 0xF8)
            || matches!(
                self.state.mapper,
                Mapper::KonamiDac | Mapper::Synthesizer | Mapper::SoundCartridge | Mapper::FmPac
            )
    }

    pub fn write(&mut self, address: u16, value: u8) {
        let place = address as usize / BANK;
        match self.state.mapper {
            Mapper::Plain | Mapper::PlainBasic => {}
            Mapper::Synthesizer => {
                if address & 0xC010 == 0x4000 {
                    self.state.dac = value;
                }
            }
            Mapper::Simple8 => {
                if let 0x4000..=0xBFFF = address {
                    self.select(place, value as u16);
                }
            }
            Mapper::Simple16 => {
                if let 0x4000..=0xBFFF = address {
                    self.select_16(place / 2, value);
                }
            }
            Mapper::Konami | Mapper::KonamiDac => {
                if self.state.mapper == Mapper::KonamiDac && address >> 12 == 5 {
                    self.state.dac = value;
                } else if let 0x6000..=0xBFFF = address {
                    self.select(place, value as u16 & 31);
                    self.mirror_konami();
                }
            }
            Mapper::KonamiScc => self.write_konami_scc(address, value),
            Mapper::Ascii8 | Mapper::Ascii8Sram2 | Mapper::Ascii8Sram8 | Mapper::Ascii8Sram32 => {
                if let 0x6000..=0x7FFF = address {
                    self.select_ascii8(2 + (address as usize >> 11 & 3), value);
                } else if let 0x8000..=0xBFFF = address {
                    self.write_ram(address, value);
                } else if self.state.mapper == Mapper::Ascii8Sram32 && address >> 14 == 1 {
                    self.write_ram(address, value);
                }
            }
            Mapper::Ascii16 | Mapper::Ascii16Sram2 | Mapper::Ascii16Sram8 => {
                if address & 0xE800 == 0x6000 {
                    let page = 1 + (address as usize >> 12 & 1);
                    if self.finds_ram {
                        for half in 0..2 {
                            let bank = value as u16 * 2 + half;
                            self.select_guessed(page * 2 + half as usize, bank, half as u8);
                        }
                    } else if value == 0x10 && self.state.mapper != Mapper::Ascii16 {
                        self.state.banks[page * 2] = Bank::Ram(0);
                        self.state.banks[page * 2 + 1] = Bank::Ram(BANK as u32);
                    } else {
                        self.select_16(page, value);
                    }
                } else if let 0x8000..=0xBFFF = address {
                    self.write_ram(address, value);
                }
            }
            Mapper::GameMaster2 => self.write_game_master(address, value),
            Mapper::RType => {
                if address >> 14 == 1 {
                    let mask = if value & 0x10 != 0 { 0x17 } else { 0x1F };
                    self.select_16(2, value & mask);
                }
            }
            Mapper::CrossBlaim => self.select_cross_blaim(value),
            Mapper::HarryFox => match address >> 12 {
                6 => self.select_16(1, 2 * (value & 1)),
                7 => self.select_16(2, 2 * (value & 1) + 1),
                _ => {}
            },
            Mapper::SoundCartridge => self.write_sound_cartridge(address, value),
            Mapper::FmPac => self.write_fm_pac(address, value),
        }
    }

    fn write_ram(&mut self, address: u16, value: u8) {
        let beyond = self.state.beyond[address as usize / BANK];
        if self.finds_ram && beyond.is_some() && self.state.ram.is_empty() {
            if self.peek(address) == value {
                return;
            }
            self.find_ram();
        }
        if let Bank::Ram(start) = self.state.banks[address as usize / BANK] {
            let at = (start as usize + address as usize % BANK) % self.state.ram.len();
            self.state.ram[at] = value;
        }
    }

    /// Select 8 KB with a guessed mapper: the RAM, if it is known to be there and
    /// the number is beyond the ROM
    fn select_guessed(&mut self, place: usize, bank: u16, ram_bank: u8) {
        self.select(place, bank);
        self.state.beyond[place] = (bank > self.mask()).then_some(ram_bank);
        self.show_found_ram();
    }

    /// The program writes beyond the ROM, so there is RAM
    fn find_ram(&mut self) {
        let mut ram = vec![0xFF; GUESSED_RAM];
        for (bank, beyond) in self.state.banks.iter().zip(self.state.beyond) {
            if let (Bank::Rom(bank), Some(ram_bank)) = (bank, beyond) {
                let seen = self.rom.get(*bank as usize * BANK..).unwrap_or_default();
                let length = seen.len().min(BANK);
                ram[ram_bank as usize * BANK..][..length].copy_from_slice(&seen[..length]);
            }
        }
        self.state.ram = ram;
        self.show_found_ram();
    }

    fn show_found_ram(&mut self) {
        if self.state.ram.is_empty() {
            return;
        }
        for (bank, beyond) in self.state.banks.iter_mut().zip(self.state.beyond) {
            if let Some(ram_bank) = beyond {
                *bank = Bank::Ram((ram_bank as usize * BANK) as u32);
            }
        }
    }

    /// The Konami cartridges do not look at A15 and A14 together, so the upper
    /// half of the slot repeats the ROM
    fn mirror_konami(&mut self) {
        let banks = &mut self.state.banks;
        let (low, high) = match self.state.mapper {
            Mapper::KonamiScc => (4, 2),
            _ => (2, 4),
        };
        banks.copy_within(low..low + 2, 0);
        banks.copy_within(high..high + 2, 6);
    }

    fn write_konami_scc(&mut self, address: u16, value: u8) {
        if !(0x5000..0xC000).contains(&address) {
            return;
        }
        if self.state.scc_window == Some((address >> 8) as u8 & 0xF8) {
            if let Some(scc) = &mut self.state.scc {
                scc.write(address as u8, value);
            }
            return;
        }
        if address & 0xF800 == 0x9000 {
            self.state.scc_window = (value & 0x3F == 0x3F).then_some(0x98);
        }
        if address & 0x1800 == 0x1000 {
            self.select(address as usize / BANK, value as u16);
            self.mirror_konami();
        }
    }

    fn select_ascii8(&mut self, place: usize, value: u8) {
        if self.finds_ram {
            return self.select_guessed(place, value as u16, value & 3);
        }
        let blocks = self.state.ram.len().div_ceil(BANK);
        // The bit above those for the ROM selects the RAM
        let ram_bit = match self.state.mapper {
            Mapper::Ascii8 => 0,
            _ => (self.mask() + 1) as u8,
        };
        if value & ram_bit != 0 {
            let block = value as usize & (blocks - 1);
            self.state.banks[place] = Bank::Ram((block * BANK) as u32);
        } else {
            self.select(place, value as u16);
        }
    }

    /// 4 KB are switched as two halves of the 8 KB of RAM
    fn write_game_master(&mut self, address: u16, value: u8) {
        match address {
            0x6000..=0xAFFF if address & 0x1000 == 0 => {
                let place = address as usize / BANK;
                if value & 0x10 != 0 {
                    let half = if value & 0x20 != 0 { 0x1000 } else { 0 };
                    self.state.banks[place] = Bank::Ram(half);
                } else {
                    self.select(place, value as u16 & 0x0F);
                }
            }
            0xB000..=0xBFFF => {
                if let Bank::Ram(half) = self.state.banks[5] {
                    self.state.ram[half as usize + (address as usize & 0x0FFF)] = value;
                }
            }
            _ => {}
        }
    }

    fn select_cross_blaim(&mut self, value: u8) {
        self.select_16(1, 0);
        if value & 2 == 0 {
            for page in [0, 2, 3] {
                self.select_16(page, 1);
            }
        } else {
            self.state.banks[..2].fill(Bank::Nothing);
            self.state.banks[6..].fill(Bank::Nothing);
            self.select_16(2, value & 3);
        }
    }

    // ── Sound Cartridge ───────────────────────────────────────────────────────

    fn write_sound_cartridge(&mut self, address: u16, value: u8) {
        if !(0x4000..0xC000).contains(&address) {
            return;
        }
        if address | 1 == 0xBFFF {
            self.set_sound_cartridge_mode(value);
            return;
        }
        let bank = address as usize / BANK - 2;
        let mode = self.state.mode;
        let writable = mode & 0x10 != 0
            || match bank {
                0 => mode & 0x01 != 0,
                1 => mode & 0x02 != 0,
                2 => mode & 0x24 == 0x24,
                _ => false,
            };
        if writable {
            self.write_ram(address, value);
        } else if address & 0x1800 == 0x1000 {
            self.select_sound_cartridge(bank, value);
        } else if self.state.scc_window == Some((address >> 8) as u8 & 0xF8) {
            if let Some(scc) = &mut self.state.scc {
                scc.write(address as u8, value);
            }
        }
    }

    fn set_sound_cartridge_mode(&mut self, mode: u8) {
        self.state.mode = mode;
        if let Some(scc) = &mut self.state.scc {
            scc.set_plus(mode & 0x20 != 0);
        }
        self.update_scc_window();
    }

    fn select_sound_cartridge(&mut self, bank: usize, value: u8) {
        self.state.registers[bank] = value;
        self.state.banks[bank + 2] = Bank::Ram((value as u32 & 0x0F) * BANK as u32);
        self.update_scc_window();
    }

    fn update_scc_window(&mut self) {
        let [_, _, third, fourth] = self.state.registers;
        self.state.scc_window = if self.state.mode & 0x20 != 0 {
            (fourth & 0x80 != 0).then_some(0xB8)
        } else {
            (third & 0x3F == 0x3F).then_some(0x98)
        };
    }

    // ── FM-PAC ────────────────────────────────────────────────────────────────

    fn write_fm_pac(&mut self, address: u16, value: u8) {
        const PORTS_ON: u8 = 0x01;
        const RAM_OFF: u8 = 0x10;
        let registers = &mut self.state.registers;
        match address {
            0x5FFE | 0x5FFF if registers[0] & RAM_OFF == 0 => {
                registers[2 + (address as usize & 1)] = value;
            }
            0x4000..=0x5FFD => self.write_ram(address, value),
            0x7FF4 | 0x7FF5 => self.write_fm(address as u8, value),
            0x7FF6 => {
                registers[0] = value & (PORTS_ON | RAM_OFF);
                if value & RAM_OFF != 0 {
                    registers[2..].fill(0);
                }
            }
            0x7FF7 => registers[1] = value & 3,
            _ => return,
        }
        self.update_fm_pac();
    }

    /// The RAM takes the place of all of the ROM
    fn update_fm_pac(&mut self) {
        let [_, bank, key @ ..] = self.state.registers;
        self.state.banks = [Bank::Nothing; 8];
        if key == FM_PAC_KEY {
            self.state.banks[2] = Bank::Ram(0);
        } else {
            self.select_16(1, bank);
        }
    }

    fn write_fm(&mut self, port: u8, value: u8) {
        if let Some(fm) = &mut self.state.fm {
            fm.write(port & 1, value);
        }
    }

    /// Write to the I/O ports of MSX-MUSIC, 7Ch and 7Dh. A program has to connect
    /// those of the FM-PAC first, so that it can live with a built-in one.
    pub fn write_music_port(&mut self, port: u8, value: u8) {
        let has_switch = self.rom.get(0x18..0x1C) == Some(b"PAC2");
        if !has_switch || self.state.registers[0] & 1 != 0 {
            self.write_fm(port, value);
        }
    }

    // ── Sound ─────────────────────────────────────────────────────────────────

    pub fn has_sound(&self) -> bool {
        self.state.scc.is_some()
            || self.state.fm.is_some()
            || matches!(self.state.mapper, Mapper::KonamiDac | Mapper::Synthesizer)
    }

    /// Run the sound for a number of CPU cycles. Returns the sum of the level
    /// (within -1 and 1 for each channel) over the cycles.
    pub fn run_sound(&mut self, mut cycles: u32) -> f32 {
        if let Some(scc) = &mut self.state.scc {
            scc.run(cycles)
        } else if let Some(fm) = &mut self.state.fm {
            let level = &mut self.state.fm_level;
            let mut sum = 0.0;
            while cycles > 0 {
                let part = cycles.min(fm.clocks_to_sample());
                sum += *level * part as f32;
                fm.run(part, |sample| {
                    *level = (sample.melody + sample.rhythm) as f32 / 256.0;
                });
                cycles -= part;
            }
            sum
        } else if self.has_sound() {
            (self.state.dac as f32 / 128.0 - 1.0) * cycles as f32
        } else {
            0.0
        }
    }

    // ── Saving ────────────────────────────────────────────────────────────────

    pub fn has_battery(&self) -> bool {
        self.state.mapper.has_battery()
    }

    /// Has a battery, or can turn out to have one
    pub fn can_save(&self) -> bool {
        self.has_battery() || self.finds_ram
    }

    pub fn attach_save(&mut self, data: &[u8]) {
        if self.finds_ram && !data.is_empty() {
            // Smaller RAM repeats
            let ram = data.iter().copied().cycle().take(GUESSED_RAM).collect();
            self.state.ram = ram;
            self.show_found_ram();
        }
        self.save_file.attach(&mut self.state.ram, data);
    }

    pub fn detach_save(&mut self) {
        self.save_file.detach();
    }

    pub fn is_save_attached(&self) -> bool {
        self.save_file.is_attached()
    }

    /// Contents of the RAM, if the save file does not have them
    pub fn unsaved(&self) -> Option<&[u8]> {
        self.save_file
            .is_outdated(&self.state.ram)
            .then_some(&self.state.ram)
    }

    pub fn mark_saved(&mut self) {
        self.save_file.mark_saved(&self.state.ram);
    }

    pub fn state(&self) -> &State {
        &self.state
    }

    /// Replace the state with a saved one, if it is from the same hardware
    pub fn restore(&mut self, mut state: State) -> Result<(), &'static str> {
        let sizes = [state.ram.len(), self.state.ram.len()];
        if self.finds_ram && sizes == [0, GUESSED_RAM] {
            // From before the RAM was found: it stays as it is
            state.ram.clone_from(&self.state.ram);
        }
        let found_ram = self.finds_ram && sizes == [GUESSED_RAM, 0];
        let fits = |bank: &Bank| match bank {
            Bank::Ram(start) => (*start as usize) < state.ram.len().max(BANK),
            _ => true,
        };
        if state.mapper != self.state.mapper
            || state.ram.len() != self.state.ram.len() && !found_ram
            || state.beyond.iter().flatten().any(|bank| *bank > 3)
            || state.scc.is_some() != self.state.scc.is_some()
            || state.fm.is_some() != self.state.fm.is_some()
            || !state.banks.iter().all(fits)
        {
            return Err("the state is from another cartridge");
        }
        let scc = state.scc.clone();
        self.state = state;
        if let (Some(chip), Some(scc)) = (&mut self.state.scc, scc) {
            chip.restore(scc);
        }
        self.show_found_ram();
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn fm_pac_has_ram_behind_a_key() {
        let mut pac = Cartridge::fm_pac();
        pac.attach_save(&[]);
        assert_eq!(Mapper::detect(pac.rom()), Mapper::FmPac);
        assert_eq!((pac.read(0x4000), pac.read(0x8000)), (b'A', 0xFF));
        pac.write(0x4000, 0x12);
        assert_eq!(pac.read(0x4000), b'A');
        pac.write(0x5FFE, 0x4D);
        pac.write(0x5FFF, 0x69);
        pac.write(0x4000, 0x12);
        assert_eq!(
            [0x4000, 0x5FFE, 0x5FFF, 0x6000].map(|a| pac.read(a)),
            [0x12, 0x4D, 0x69, 0xFF]
        );
        pac.write(0x7FF6, 0x10);
        assert_eq!(pac.read(0x4000), b'A');
        assert_eq!(pac.unsaved().map(|ram| ram[0]), Some(0x12));
        // The key does not work any more
        pac.write(0x5FFE, 0x4D);
        pac.write(0x5FFF, 0x69);
        assert_eq!(pac.read(0x4000), b'A');
    }

    #[test]
    fn fm_pac_plays_when_its_ports_are_connected() {
        let play = |switch: u8| {
            let mut pac = Cartridge::fm_pac();
            pac.write(0x7FF6, switch);
            assert_eq!(pac.read(0x7FF6), switch);
            for (register, value) in [(0x10, 0x80), (0x30, 0x30), (0x20, 0x18)] {
                pac.write_music_port(0x7C, register);
                pac.write_music_port(0x7D, value);
            }
            (0..2000).map(|_| pac.run_sound(100).abs()).sum::<f32>()
        };
        assert_eq!(play(0), 0.0);
        assert!(play(1) > 1000.0);
    }

    /// Every bank of 8 KB is filled with its number
    fn rom(banks: usize) -> Vec<u8> {
        let mut rom: Vec<u8> = (0..banks * BANK).map(|i| (i / BANK) as u8).collect();
        rom[..2].copy_from_slice(b"AB");
        rom
    }

    /// The banks as seen in the slot
    fn seen(cartridge: &Cartridge) -> [u8; 8] {
        std::array::from_fn(|i| cartridge.peek((i * BANK + 0x700) as u16))
    }

    #[test]
    fn plain_rom_goes_where_its_header_points() {
        let place = |size: usize, pointer: u16| {
            let mut rom = rom(size / BANK);
            rom[2..4].copy_from_slice(&pointer.to_le_bytes());
            rom[4..10].fill(0);
            assert_eq!(Mapper::detect(&rom), Mapper::Plain);
            seen(&Cartridge::new(rom, Mapper::Plain))
        };
        assert_eq!(place(0x8000, 0x4010), [2, 3, 0, 1, 2, 3, 0, 1]);
        assert_eq!(place(0x4000, 0x4010), [0, 1, 0, 1, 0, 1, 0, 1]);
        assert_eq!(place(0x2000, 0x4010), [0; 8]);
        assert_eq!(place(0xC000, 0x4010), [4, 5, 0, 1, 2, 3, 4, 5]);
    }

    #[test]
    fn basic_program_is_only_in_its_page() {
        let mut rom = rom(2);
        rom[2..10].fill(0);
        rom[8..10].copy_from_slice(&0x8010u16.to_le_bytes());
        assert_eq!(Mapper::detect(&rom), Mapper::PlainBasic);
        let cartridge = Cartridge::new(rom, Mapper::PlainBasic);
        assert_eq!(seen(&cartridge), [255, 255, 255, 255, 0, 1, 255, 255]);
    }

    #[test]
    fn detection_knows_the_register_of_cross_blaim() {
        let mut rom = vec![0; 0x1_0000];
        rom[..4].copy_from_slice(&[b'A', b'B', 0x84, 0x40]);
        for at in [0x3A, 0x45] {
            assert_ne!(Mapper::detect(&rom), Mapper::CrossBlaim);
            rom[at..at + 3].copy_from_slice(&[0x32, 0x45, 0x40]);
        }
        assert_eq!(Mapper::detect(&rom), Mapper::CrossBlaim);
        rom.extend([0; 0x1_0000]);
        assert_ne!(Mapper::detect(&rom), Mapper::CrossBlaim);
    }

    #[test]
    fn detection_counts_the_bank_registers() {
        let with_writes = |addresses: &[u16]| {
            let mut rom = rom(16);
            for (i, address) in addresses.iter().enumerate() {
                let [low, high] = address.to_le_bytes();
                rom[0x100 + i * 3..][..3].copy_from_slice(&[0x32, low, high]);
            }
            Mapper::detect(&rom)
        };
        assert_eq!(with_writes(&[0x5000, 0x7000, 0x9000]), Mapper::KonamiScc);
        assert_eq!(with_writes(&[0x6000, 0x8000, 0xA000]), Mapper::Konami);
        assert_eq!(
            with_writes(&[0x6000, 0x6800, 0x7000, 0x7800]),
            Mapper::Ascii8
        );
        assert_eq!(with_writes(&[0x6000, 0x7000]), Mapper::Ascii16);
        assert_eq!(with_writes(&[]), Mapper::Simple8);
    }

    #[test]
    fn banks_of_the_mappers() {
        let select = |mapper, writes: &[(u16, u8)]| {
            let mut cartridge = Cartridge::new(rom(32), mapper);
            for &(address, value) in writes {
                cartridge.write(address, value);
            }
            seen(&cartridge)
        };
        const NO: u8 = 0xFF;
        assert_eq!(
            select(
                Mapper::Konami,
                &[(0x4000, 9), (0x6000, 5), (0x8000, 6), (0xA000, 39)]
            ),
            [0, 5, 0, 5, 6, 7, 6, 7]
        );
        assert_eq!(
            select(
                Mapper::KonamiScc,
                &[
                    (0x5000, 4),
                    (0x7000, 5),
                    (0x9000, 6),
                    (0xB000, 7),
                    (0x6000, 9)
                ]
            ),
            [6, 7, 4, 5, 6, 7, 4, 5]
        );
        assert_eq!(
            select(
                Mapper::Ascii8,
                &[
                    (0x6000, 4),
                    (0x6800, 5),
                    (0x7000, 6),
                    (0x7800, 7),
                    (0x8000, 9)
                ]
            ),
            [NO, NO, 4, 5, 6, 7, NO, NO]
        );
        assert_eq!(
            select(Mapper::Ascii16, &[(0x6000, 2), (0x77FF, 3), (0x6800, 9)]),
            [NO, NO, 4, 5, 6, 7, NO, NO]
        );
        assert_eq!(select(Mapper::RType, &[(0x4000, 3)])[4..6], [6, 7]);
        assert_eq!(select(Mapper::CrossBlaim, &[]), [2, 3, 0, 1, 2, 3, 2, 3]);
        assert_eq!(
            select(Mapper::CrossBlaim, &[(0x4045, 3)]),
            [NO, NO, 0, 1, 6, 7, NO, NO]
        );
        assert_eq!(
            select(Mapper::HarryFox, &[(0x6000, 1), (0x7000, 1)]),
            [NO, NO, 4, 5, 6, 7, NO, NO]
        );
    }

    #[test]
    fn ascii_ram_is_written_in_the_upper_half_only() {
        for (mapper, enable) in [(Mapper::Ascii8Sram2, 0x20), (Mapper::Ascii16Sram2, 0x10)] {
            let mut cartridge = Cartridge::new(rom(32), mapper);
            cartridge.write(0x7000, enable);
            cartridge.write(0x8001, 0x5A);
            assert_eq!(cartridge.peek(0x8801), 0x5A, "2 KB repeat");
            cartridge.write(0x7000, 1);
            assert_ne!(cartridge.peek(0x8001), 0x5A);
            cartridge.write(0x8001, 0x11);
            cartridge.write(0x6000, enable);
            assert_eq!(cartridge.peek(0x4001), 0x5A);
            cartridge.write(0x4001, 0x22);
            assert_eq!(cartridge.peek(0x4001), 0x5A);
        }
    }

    /// A program that selects its banks as the ASCII mappers want it
    fn ascii_rom(banks: usize, addresses: &[u16]) -> Vec<u8> {
        let mut rom = rom(banks);
        for (i, address) in addresses.iter().enumerate() {
            let [low, high] = address.to_le_bytes();
            rom[0x100 + i * 3..][..3].copy_from_slice(&[0x32, low, high]);
        }
        rom
    }

    const ASCII8: &[u16] = &[0x6000, 0x6800, 0x7000, 0x7800];
    const ASCII16: &[u16] = &[0x6000, 0x7000];

    #[test]
    fn ram_is_found_when_it_is_written() {
        for (registers, mapper, select) in [
            (ASCII8, Mapper::Ascii8, 0x20),
            (ASCII16, Mapper::Ascii16, 0x10),
        ] {
            let new = || Cartridge::guessed(ascii_rom(32, registers));
            let mut cartridge = new();
            assert_eq!(cartridge.mapper(), mapper);
            assert!(cartridge.can_save() && !cartridge.has_battery());
            cartridge.attach_save(&[]);
            // A write to the ROM, and one that changes nothing
            cartridge.write(0x7000, 1);
            cartridge.write(0x8001, 0x5A);
            cartridge.write(0x7000, select);
            let seen_before = cartridge.peek(0x8700);
            cartridge.write(0x8700, seen_before);
            assert!(cartridge.unsaved().is_none());

            cartridge.write(0x8001, 0x5A);
            assert_eq!(cartridge.peek(0x8001), 0x5A);
            assert_eq!(cartridge.peek(0x8700), seen_before, "the rest is the ROM");
            let saved = cartridge.unsaved().unwrap().to_vec();
            cartridge.mark_saved();
            cartridge.write(0x7000, 1);
            assert_ne!(cartridge.peek(0x8001), 0x5A);
            // The lower half shows it, but cannot be written
            cartridge.write(0x6000, select);
            cartridge.write(0x4001, 0x22);
            assert_eq!(cartridge.peek(0x4001), 0x5A);
            cartridge.reset();
            cartridge.write(0x7000, select);
            assert_eq!(cartridge.peek(0x8001), 0x5A, "the battery keeps it");
            assert!(cartridge.unsaved().is_none());

            // The next time it is there before the first write. A file for 2 KB
            // of RAM repeats, as such RAM does.
            for (file, at) in [(&saved[..], 0x8001), (&saved[..0x800], 0x9801)] {
                let mut next = new();
                next.attach_save(file);
                assert!(next.unsaved().is_none());
                next.write(0x7000, select);
                assert_eq!(next.peek(at), 0x5A);
            }
        }
    }

    #[test]
    fn a_chosen_mapper_without_ram_has_none() {
        let mut cartridge = Cartridge::new(ascii_rom(32, ASCII8), Mapper::Ascii8);
        cartridge.write(0x7000, 0x21);
        cartridge.write(0x8001, 0x5A);
        assert_eq!(cartridge.peek(0x8001), 1);
        assert!(!cartridge.can_save());
    }

    #[test]
    fn four_banks_of_ram_are_found() {
        let mut cartridge = Cartridge::guessed(ascii_rom(32, ASCII8));
        for bank in 0..4 {
            cartridge.write(0x7000, 0x20 + bank);
            cartridge.write(0x8000, 0xA0 + bank);
        }
        for bank in 0..4 {
            cartridge.write(0x7800, 0x20 + bank);
            assert_eq!(cartridge.peek(0xA000), 0xA0 + bank);
        }
    }

    #[test]
    fn states_from_before_and_after_the_ram_is_found() {
        let new = || {
            let mut cartridge = Cartridge::guessed(ascii_rom(32, ASCII8));
            cartridge.attach_save(&[]);
            cartridge.write(0x7000, 0x20);
            cartridge
        };
        let mut cartridge = new();
        let before = cartridge.state().clone();
        cartridge.write(0x8000, 0x5A);
        let after = cartridge.state().clone();
        cartridge.mark_saved();
        // An old state does not take the saves away
        cartridge.write(0x7000, 0);
        cartridge.restore(before).unwrap();
        assert_eq!(cartridge.peek(0x8000), 0x5A);
        assert!(cartridge.unsaved().is_none());
        let mut other = new();
        other.restore(after.clone()).unwrap();
        assert_eq!(other.peek(0x8000), 0x5A);
        assert!(other.unsaved().is_some());
        let mut chosen = Cartridge::new(ascii_rom(32, ASCII8), Mapper::Ascii8);
        assert!(chosen.restore(after).is_err());
    }

    #[test]
    fn game_master_has_two_halves_of_ram() {
        let mut cartridge = Cartridge::new(rom(16), Mapper::GameMaster2);
        cartridge.write(0xA000, 0x10);
        cartridge.write(0xB000, 1);
        cartridge.write(0xA000, 0x30);
        cartridge.write(0xB000, 2);
        assert_eq!(cartridge.peek(0xA000), 2);
        cartridge.write(0xA000, 0x10);
        assert_eq!(cartridge.peek(0xA000), 1);
        assert_eq!(cartridge.peek(0xB000), 1);
        cartridge.write(0xA000, 7);
        cartridge.write(0xB000, 3);
        assert_eq!(cartridge.peek(0xB700), 7);
    }

    #[test]
    fn scc_appears_with_its_bank() {
        let mut cartridge = Cartridge::new(rom(32), Mapper::KonamiScc);
        cartridge.write(0x9800, 0x12);
        assert_eq!(cartridge.peek(0x9800), 2);
        cartridge.write(0x9000, 0x3F);
        cartridge.write(0x9800, 0x12);
        assert_eq!(cartridge.peek(0x9800), 0x12);
        assert_eq!(cartridge.peek(0x8000), 31);
    }

    #[test]
    fn sound_cartridge_has_ram_and_two_sound_chips() {
        let mut cartridge = Cartridge::sound_cartridge();
        cartridge.write(0xBFFE, 0x10);
        cartridge.write(0x5000, 0x77);
        assert_eq!(cartridge.peek(0x5000), 0x77);
        cartridge.write(0xBFFE, 0x00);
        cartridge.write(0x5000, 3);
        assert_eq!(cartridge.peek(0x5000), 0xFF);
        cartridge.write(0x5000, 0);
        assert_eq!(cartridge.peek(0x5000), 0x77);

        cartridge.write(0x9000, 0x3F);
        cartridge.write(0x9800, 0x12);
        assert_eq!(cartridge.peek(0x9800), 0x12);
        cartridge.write(0xBFFE, 0x20);
        cartridge.write(0xB000, 0x80);
        cartridge.write(0xB800, 0x34);
        assert_eq!(cartridge.peek(0xB800), 0x34);
        assert_eq!(cartridge.peek(0x9800), 0xFF);
    }
}

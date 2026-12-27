//! Cartridges in the expansion port, from CRT files
//!
//! A cartridge pulls the GAME and EXROM lines to place its ROM in the memory
//! map (see [`crate::memory`]), and most have registers in the I/O areas
//! $DE00-$DEFF and $DF00-$DFFF that select a bank. Every kind of board is a
//! [`Board`]:
//!
//! - [`banked`]: ROM with a bank register
//! - [`freezer`]: with a button that stops the running program
//! - [`plain_freezer`]: the same, but simpler
//! - [`writable`]: flash memory or RAM
//!
//! # References
//!
//! - "CRT cartridge image format", VICE manual
//! - Expansion port chapter of the Commodore 64 Programmer's Reference Guide

mod banked;
mod freezer;
mod plain_freezer;
mod writable;

use banked::{Banked, Kind};
use freezer::{FinalCartridge, Freezer, Model};
use plain_freezer::PlainFreezer;
use serde::{Deserialize, Serialize};
use thiserror::Error;
use writable::{EasyFlash, Gmod2, Pagefox};

const BANK_SIZE: usize = 0x2000;

#[derive(Debug, Error, PartialEq, Eq)]
pub enum CrtError {
    #[error("Not a CRT file")]
    NotCrt,
    #[error("The CRT file is damaged")]
    Damaged,
    #[error("Unsupported cartridge type {0} ({1})")]
    Unsupported(u16, String),
}

/// Levels on the GAME and EXROM lines, `true` is high (inactive)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub struct Mapping {
    pub game: bool,
    pub exrom: bool,
}

impl Mapping {
    const OFF: Self = Self {
        game: true,
        exrom: true,
    };
    const ROM_8K: Self = Self {
        game: true,
        exrom: false,
    };
    const ROM_16K: Self = Self {
        game: false,
        exrom: false,
    };
    const ULTIMAX: Self = Self {
        game: false,
        exrom: true,
    };
}

/// ROM banks of 8 KB from a file, for the address ranges ROML and ROMH
#[derive(Debug, Clone, Default)]
struct Images {
    low: Vec<u8>,
    high: Vec<u8>,
}

/// Hardware on the board
///
/// `now` is the current clock cycle. Reads are split into the value and the
/// side effects, so that debuggers can look without disturbing anything.
trait Board {
    /// Lines that the cartridge drives now
    fn mapping(&self) -> Mapping;

    /// The reset line
    fn reset(&mut self, now: u64);

    /// Value of the ROM at $8000, if anything answers
    fn low(&self, addr: u16) -> Option<u8>;

    /// Value of the ROM at $A000 or $E000
    fn high(&self, addr: u16) -> Option<u8>;

    /// The computer's RAM answers together with the ROM at $8000.
    fn conflicts_with_ram(&self) -> bool {
        false
    }

    /// The VIC gets the ROM in Ultimax mode. Otherwise the board notices the
    /// VIC's accesses and stays off the bus.
    fn is_seen_by_vic(&self) -> bool {
        true
    }

    fn low_accessed(&mut self, _addr: u16, _now: u64) {}
    fn high_accessed(&mut self, _addr: u16, _now: u64) {}

    /// A write where the ROM is. Returns whether the computer's RAM does not
    /// receive it.
    fn low_write(&mut self, _addr: u16, _val: u8, _now: u64) -> bool {
        false
    }
    fn high_write(&mut self, _addr: u16, _val: u8, _now: u64) -> bool {
        false
    }

    /// The board decodes the addresses of writes itself, so that it gets those
    /// to $8000-$BFFF in every memory map.
    fn sees_all_writes(&self) -> bool {
        false
    }

    /// Value at $DE00-$DFFF, if the cartridge answers
    fn io_peek(&self, _addr: u16) -> Option<u8> {
        None
    }

    /// Side effects of a read at $DE00-$DFFF. `open_bus` is what the lines
    /// carry if nothing drives them.
    fn io_accessed(&mut self, _addr: u16, _open_bus: u8, _now: u64) {}

    fn io_write(&mut self, _addr: u16, _val: u8, _now: u64) {}

    /// Whether [`Board::tick`] has something to do
    fn needs_ticks(&self) -> bool {
        false
    }

    /// One clock cycle
    fn tick(&mut self, _now: u64) {}

    fn has_freeze_button(&self) -> bool {
        false
    }

    /// The CPU has started to handle the NMI from the button.
    fn freeze(&mut self) {}

    fn nmi_line(&self) -> bool {
        false
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
enum AnyBoard {
    Banked(Banked),
    Freezer(Freezer),
    FinalCartridge(FinalCartridge),
    EasyFlash(Box<EasyFlash>),
    Pagefox(Pagefox),
    PlainFreezer(PlainFreezer),
    Gmod2(Gmod2),
}

/// Call a method of whatever board there is.
macro_rules! board {
    ($cartridge:expr, $board:ident => $call:expr) => {
        match $cartridge {
            AnyBoard::Banked($board) => $call,
            AnyBoard::Freezer($board) => $call,
            AnyBoard::FinalCartridge($board) => $call,
            AnyBoard::EasyFlash($board) => $call,
            AnyBoard::Pagefox($board) => $call,
            AnyBoard::PlainFreezer($board) => $call,
            AnyBoard::Gmod2($board) => $call,
        }
    };
}

/// What happens after the freeze button was pressed
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum Button {
    Released,
    /// NMI is low, and the cartridge counts consecutive writes. Three are the
    /// CPU's sequence for an interrupt.
    Pressed(u8),
}

/// A cartridge in the expansion port
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Cartridge {
    name: String,
    board: AnyBoard,
    button: Button,
}

impl Cartridge {
    /// Read a CRT file.
    pub fn from_crt(data: &[u8]) -> Result<Self, CrtError> {
        if !data.starts_with(b"C64 CARTRIDGE   ") || data.len() < 0x40 {
            return Err(CrtError::NotCrt);
        }
        let word = |at: usize| u16::from_be_bytes([data[at], data[at + 1]]);
        let long = |at: usize| (word(at) as usize) << 16 | word(at + 2) as usize;
        let name = data[0x20..0x40]
            .iter()
            .take_while(|&&c| c != 0)
            .map(|&c| c as char)
            .collect::<String>();
        let name = name.trim().to_string();

        let id = word(0x16);
        let mut images = Images::default();
        let mut at = long(0x10);
        while at + 0x10 <= data.len() {
            if &data[at..at + 4] != b"CHIP" {
                return Err(CrtError::Damaged);
            }
            let bank = word(at + 0x0A) as usize;
            let address = word(at + 0x0C);
            let size = word(at + 0x0E) as usize;
            let rom = data
                .get(at + 0x10..at + 0x10 + size)
                .ok_or(CrtError::Damaged)?;
            match banked::socket_banks(id, bank, size) {
                Some(banks) => images.place_in_socket(banks, rom)?,
                None => images.place(bank, address, rom)?,
            }
            // Some tools do not count the header
            at += long(at + 4).max(size + 0x10);
        }

        let revision = data[0x1A];
        let freezer = |model, images| AnyBoard::Freezer(Freezer::new(model, images));
        let plain = |kind, images| AnyBoard::PlainFreezer(PlainFreezer::new(kind, images));
        let board = match id {
            1 => freezer(Model::ActionReplay, images),
            2 => plain(plain_freezer::Kind::KcsPower, images),
            3 => AnyBoard::FinalCartridge(FinalCartridge::new(images)),
            9 => freezer(Model::AtomicPower, images),
            20 => plain(plain_freezer::Kind::SuperSnapshot5, images),
            30 => plain(plain_freezer::Kind::ActionReplay4, images),
            32 => AnyBoard::EasyFlash(Box::new(EasyFlash::new(images))),
            35 => plain(plain_freezer::Kind::ActionReplay3, images),
            36 if revision == 1 => freezer(Model::NordicReplay, images),
            36 => freezer(Model::RetroReplay, images),
            53 => AnyBoard::Pagefox(Pagefox::new(images)),
            60 => AnyBoard::Gmod2(Gmod2::new(images)),
            _ => {
                let kind = Kind::from_id(id, revision)
                    .ok_or_else(|| CrtError::Unsupported(id, name.clone()))?;
                let lines = Mapping {
                    exrom: data[0x18] != 0,
                    game: data[0x19] != 0,
                };
                if images.low.is_empty() && images.high.is_empty() {
                    return Err(CrtError::Damaged);
                }
                AnyBoard::Banked(Banked::new(kind, images, lines))
            }
        };
        Ok(Self::new(name, board))
    }

    /// A plain ROM image: 4 or 8 KB at $8000, 16 KB from $8000 on.
    pub fn from_rom(data: &[u8]) -> Result<Self, CrtError> {
        let lines = match data.len() {
            0x1000 | 0x2000 => Mapping::ROM_8K,
            0x4000 => Mapping::ROM_16K,
            _ => return Err(CrtError::NotCrt),
        };
        let mut images = Images::default();
        images.place(0, 0x8000, data)?;
        let board = AnyBoard::Banked(Banked::new(Kind::Normal, images, lines));
        Ok(Self::new(String::new(), board))
    }

    fn new(name: String, board: AnyBoard) -> Self {
        Self {
            name,
            board,
            button: Button::Released,
        }
    }

    /// Kind of the board
    pub fn kind(&self) -> &'static str {
        match &self.board {
            AnyBoard::Banked(board) => board.name(),
            AnyBoard::Freezer(board) => board.name(),
            AnyBoard::FinalCartridge(_) => "Final Cartridge III",
            AnyBoard::EasyFlash(_) => "EasyFlash",
            AnyBoard::Pagefox(_) => "Pagefox",
            AnyBoard::PlainFreezer(board) => board.name(),
            AnyBoard::Gmod2(_) => "GMod2",
        }
    }

    /// Title from the file
    pub fn name(&self) -> &str {
        &self.name
    }

    /// What a game has saved on the cartridge, if it can
    pub fn save_data(&self) -> Option<Vec<u8>> {
        match &self.board {
            AnyBoard::Gmod2(board) => Some(board.save_data()),
            AnyBoard::EasyFlash(board) => Some(board.save_data()),
            _ => None,
        }
    }

    /// A game can save on the cartridge
    pub fn can_save(&self) -> bool {
        matches!(self.board, AnyBoard::Gmod2(_) | AnyBoard::EasyFlash(_))
    }

    pub fn load_save_data(&mut self, data: &[u8]) {
        match &mut self.board {
            AnyBoard::Gmod2(board) => board.load_save_data(data),
            AnyBoard::EasyFlash(board) => board.load_save_data(data),
            _ => {}
        }
    }

    /// Lines that the cartridge drives now
    pub fn mapping(&self) -> Mapping {
        board!(&self.board, b => b.mapping())
    }

    pub fn reset(&mut self, now: u64) {
        self.button = Button::Released;
        board!(&mut self.board, b => b.reset(now))
    }

    #[inline]
    pub fn low(&self, addr: u16) -> Option<u8> {
        board!(&self.board, b => b.low(addr))
    }

    pub fn is_seen_by_vic(&self) -> bool {
        board!(&self.board, b => b.is_seen_by_vic())
    }

    pub fn conflicts_with_ram(&self) -> bool {
        board!(&self.board, b => b.conflicts_with_ram())
    }

    #[inline]
    pub fn high(&self, addr: u16) -> Option<u8> {
        board!(&self.board, b => b.high(addr))
    }

    #[inline]
    pub fn low_accessed(&mut self, addr: u16, now: u64) {
        board!(&mut self.board, b => b.low_accessed(addr, now))
    }

    #[inline]
    pub fn high_accessed(&mut self, addr: u16, now: u64) {
        board!(&mut self.board, b => b.high_accessed(addr, now))
    }

    pub fn low_write(&mut self, addr: u16, val: u8, now: u64) -> bool {
        board!(&mut self.board, b => b.low_write(addr, val, now))
    }

    pub fn high_write(&mut self, addr: u16, val: u8, now: u64) -> bool {
        board!(&mut self.board, b => b.high_write(addr, val, now))
    }

    pub fn sees_all_writes(&self) -> bool {
        board!(&self.board, b => b.sees_all_writes())
    }

    pub fn io_peek(&self, addr: u16) -> Option<u8> {
        board!(&self.board, b => b.io_peek(addr))
    }

    pub fn io_accessed(&mut self, addr: u16, open_bus: u8, now: u64) {
        board!(&mut self.board, b => b.io_accessed(addr, open_bus, now))
    }

    pub fn io_write(&mut self, addr: u16, val: u8, now: u64) {
        board!(&mut self.board, b => b.io_write(addr, val, now))
    }

    #[inline]
    pub fn needs_ticks(&self) -> bool {
        board!(&self.board, b => b.needs_ticks())
    }

    pub fn tick(&mut self, now: u64) {
        board!(&mut self.board, b => b.tick(now))
    }

    pub fn has_freeze_button(&self) -> bool {
        board!(&self.board, b => b.has_freeze_button())
    }

    /// Press the freeze button.
    pub fn press_freeze(&mut self) {
        if self.has_freeze_button() {
            self.button = Button::Pressed(0);
        }
    }

    /// Tell the freeze logic about an access of the CPU.
    #[inline]
    pub fn watch(&mut self, write: bool) {
        if let Button::Pressed(writes) = &mut self.button {
            *writes = if write { *writes + 1 } else { 0 };
            if *writes == 3 {
                self.button = Button::Released;
                board!(&mut self.board, b => b.freeze());
            }
        }
    }

    pub fn nmi_line(&self) -> bool {
        self.button != Button::Released || board!(&self.board, b => b.nmi_line())
    }
}

/// Banks repeat if there are fewer than the register can select.
#[inline]
fn read_bank(rom: &[u8], bank: usize, addr: u16) -> u8 {
    if rom.is_empty() {
        return 0xFF;
    }
    let banks = rom.len() / BANK_SIZE;
    let bank = if bank < banks { bank } else { bank % banks };
    rom[(bank * BANK_SIZE) | (addr as usize & (BANK_SIZE - 1))]
}

fn put(target: &mut Vec<u8>, at: usize, data: &[u8]) {
    let end = (at + data.len()).next_multiple_of(BANK_SIZE);
    if target.len() < end {
        target.resize(end, 0xFF);
    }
    target[at..at + data.len()].copy_from_slice(data);
}

impl Images {
    /// Put a chip into the `count` banks from `first` on, repeating it.
    fn place_in_socket(
        &mut self,
        (first, count): (usize, usize),
        rom: &[u8],
    ) -> Result<(), CrtError> {
        let is_whole = rom.len().is_multiple_of(BANK_SIZE) && !rom.is_empty();
        if !is_whole || rom.len() > count * BANK_SIZE || first + count > 0x100 {
            return Err(CrtError::Damaged);
        }
        for (i, bank) in rom.chunks(BANK_SIZE).cycle().take(count).enumerate() {
            put(&mut self.low, (first + i) * BANK_SIZE, bank);
        }
        Ok(())
    }

    /// Put a chip of a CRT file into the banks.
    fn place(&mut self, bank: usize, address: u16, rom: &[u8]) -> Result<(), CrtError> {
        let Self { low, high } = self;
        if rom.is_empty() || rom.len() > 0x4000 || bank >= 0x100 {
            return Err(CrtError::Damaged);
        }
        let offset = address as usize & (BANK_SIZE - 1);
        if offset + rom.len() > 0x4000 {
            return Err(CrtError::Damaged);
        }
        let base = bank * BANK_SIZE;
        match address {
            0x8000..=0x9FFF => {
                let split = rom.len().min(BANK_SIZE - offset);
                put(low, base + offset, &rom[..split]);
                if rom.len() == 0x1000 && offset == 0 {
                    // Half a bank appears twice
                    put(low, base + 0x1000, rom);
                }
                if split < rom.len() {
                    put(high, base, &rom[split..]);
                }
            }
            0xA000..=0xBFFF | 0xE000..=0xFFFF => {
                let split = rom.len().min(BANK_SIZE - offset);
                put(high, base + offset, &rom[..split]);
            }
            _ => return Err(CrtError::Damaged),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn crt(id: u16, exrom: u8, game: u8, chips: &[(u16, u16, Vec<u8>)]) -> Vec<u8> {
        let mut file = b"C64 CARTRIDGE   \0\0\0\x40\x01\x00".to_vec();
        file.extend(id.to_be_bytes());
        file.extend([exrom, game]);
        file.resize(0x20, 0);
        file.extend(b"TEST");
        file.resize(0x40, 0);
        for (bank, address, rom) in chips {
            file.extend(b"CHIP");
            file.extend((rom.len() as u32 + 0x10).to_be_bytes());
            file.extend([0, 0]);
            file.extend(bank.to_be_bytes());
            file.extend(address.to_be_bytes());
            file.extend((rom.len() as u16).to_be_bytes());
            file.extend(rom);
        }
        file
    }

    #[test]
    fn standard_16k() {
        let mut rom = vec![1; 0x2000];
        rom.extend(vec![2; 0x2000]);
        let cartridge = Cartridge::from_crt(&crt(0, 0, 0, &[(0, 0x8000, rom.clone())])).unwrap();
        assert_eq!(cartridge.mapping(), Mapping::ROM_16K);
        assert_eq!(
            (cartridge.low(0x8000), cartridge.high(0xBFFF)),
            (Some(1), Some(2))
        );
        assert_eq!(cartridge.name(), "TEST");
        let plain = Cartridge::from_rom(&rom).unwrap();
        assert_eq!((plain.low(0x9000), plain.high(0xA000)), (Some(1), Some(2)));
    }

    #[test]
    fn banks() {
        let chips: Vec<_> = (0..16u16)
            .map(|b| (b, 0x8000, vec![b as u8; 0x2000]))
            .collect();
        let mut ocean = Cartridge::from_crt(&crt(5, 0, 0, &chips)).unwrap();
        ocean.io_write(0xDE00, 0x80 | 11, 0);
        assert_eq!(
            (ocean.low(0x8000), ocean.high(0xA000)),
            (Some(11), Some(11))
        );

        let mut desk = Cartridge::from_crt(&crt(19, 0, 1, &chips)).unwrap();
        desk.io_write(0xDE00, 3, 0);
        assert_eq!(
            (desk.low(0x8000), desk.mapping()),
            (Some(3), Mapping::ROM_8K)
        );
        desk.io_write(0xDE00, 0x80, 0);
        assert_eq!(desk.mapping(), Mapping::OFF);

        let mut console = Cartridge::from_crt(&crt(15, 0, 1, &chips)).unwrap();
        console.io_write(0xDE07, 0, 0);
        assert_eq!(console.low(0x8000), Some(7));
        console.reset(0);
        assert_eq!(console.low(0x8000), Some(0));
    }

    #[test]
    fn boards_with_other_registers() {
        use Mapping as M;
        let bytes = |b: u16| [vec![b as u8; 0x2000], vec![b as u8 | 0x80; 0x2000]].concat();
        let large: Vec<_> = (0..4).map(|b| (b, 0x8000, bytes(b))).collect();
        let small: Vec<_> = (0..33u16)
            .map(|b| (b, 0x8000, vec![b as u8; 0x2000]))
            .collect();
        // Type and revision, chips, accesses (with a value for writes), then
        // the bank and the lines
        type Access = (u16, Option<u8>);
        type Chip = (u16, u16, Vec<u8>);
        type Case<'a> = (u16, u8, &'a [Chip], &'a [Access], u8, M);
        let cases: [Case; 22] = [
            (11, 0, &large[..1], &[(0xDF00, None)], 0, M::ROM_8K),
            (12, 0, &small[..1], &[(0xDF80, None)], 0, M::OFF),
            (
                12,
                0,
                &small[..1],
                &[(0xDF80, None), (0xDFC0, None)],
                0,
                M::ROM_8K,
            ),
            (13, 0, &large[..1], &[(0xDE00, Some(0))], 0, M::OFF),
            (
                13,
                0,
                &large[..1],
                &[(0xDE00, None), (0xDF00, None)],
                0,
                M::ROM_16K,
            ),
            (21, 0, &large, &[(0xDE00, Some(0x02))], 2, M::ROM_16K),
            (21, 0, &large, &[(0xDE00, Some(0x43))], 3, M::OFF),
            (21, 1, &large, &[(0xDE00, Some(0x41))], 1, M::ROM_8K),
            (21, 1, &large, &[(0xDE00, Some(0x21))], 1, M::ULTIMAX),
            (22, 0, &small[..2], &[(0xDE02, None)], 1, M::ROM_8K),
            (23, 0, &large[..2], &[(0xDE00, None)], 1, M::ROM_16K),
            (25, 0, &small[..8], &[(0xDE00, Some(0xF7))], 3, M::ROM_8K),
            (26, 0, &small, &[(0xDE00, Some(0x38))], 1, M::ROM_8K),
            (26, 0, &small, &[(0xDE00, Some(0x0F))], 32, M::ROM_8K),
            (43, 0, &small[..32], &[(0xDF00, Some(0x11))], 17, M::ROM_8K),
            (51, 0, &small[..1], &[(0xDF00, Some(0))], 0, M::OFF),
            (64, 0, &large, &[], 3, M::ROM_16K),
            (64, 0, &large, &[(0xDF09, Some(0))], 1, M::ROM_8K),
            (65, 0, &small[..1], &[(0xDE00, Some(0))], 0, M::OFF),
            (74, 0, &small[..4], &[(0xDFFF, Some(2))], 2, M::ROM_8K),
            (76, 0, &small[..2], &[(0xDE00, None)], 1, M::ROM_8K),
            (85, 0, &large, &[(0xDE00, Some(3))], 3, M::ROM_16K),
        ];
        for (id, revision, chips, accesses, bank, lines) in cases {
            let mut file = crt(id, 0, 0, chips);
            file[0x1A] = revision;
            let mut cartridge = Cartridge::from_crt(&file).unwrap();
            for &(addr, val) in accesses {
                match val {
                    Some(val) => cartridge.io_write(addr, val, 0),
                    None => cartridge.io_accessed(addr, 0xFF, 0),
                }
            }
            let name = cartridge.kind();
            assert_eq!(cartridge.low(0x8000), Some(bank), "{name} {accesses:X?}");
            assert_eq!(cartridge.mapping(), lines, "{name} {accesses:X?}");
        }
    }

    #[test]
    fn boards_with_sockets() {
        // Chips whose banks count up
        let chip = |first: u8, banks: u8| {
            (first..first + banks)
                .flat_map(|bank| vec![bank; 0x2000])
                .collect::<Vec<_>>()
        };
        let low = |cartridge: &mut Cartridge, addr, val| {
            cartridge.io_write(addr, val, 0);
            cartridge.low(0x8000).unwrap()
        };

        let chips = [
            (0, 0x8000, chip(0, 1)),
            (1, 0x8000, chip(1, 4)),
            (2, 0x8000, chip(5, 4)),
        ];
        let mut dela = Cartridge::from_crt(&crt(24, 0, 1, &chips)).unwrap();
        for (val, bank) in [(0x01, 1), (0x31, 4), (0x32, 8), (0x33, 0), (0, 0)] {
            assert_eq!(low(&mut dela, 0xDE00, val), bank);
        }
        dela.io_accessed(0xDE00, 0x91, 0);
        assert_eq!(dela.mapping(), Mapping::OFF);

        let chips = [
            (0, 0x8000, chip(0, 1)),
            (1, 0x8000, chip(1, 1)),
            (3, 0x8000, chip(2, 2)),
        ];
        let mut rex = Cartridge::from_crt(&crt(27, 0, 1, &chips)).unwrap();
        assert_eq!(rex.low(0x8000), Some(0));
        for (val, bank) in [(0x20, 1), (0x02, 2), (0x12, 3), (0x22, 2), (0x01, 0xFF)] {
            assert_eq!(low(&mut rex, 0xDFA0, val), bank);
        }
        rex.io_accessed(0xDFC0, 0, 0);
        assert_eq!(rex.mapping(), Mapping::OFF);
        rex.io_accessed(0xDFE0, 0, 0);
        assert_eq!(rex.mapping(), Mapping::ROM_8K);
        let huge = [(0, 0x8000, chip(0, 5))];
        assert!(Cartridge::from_crt(&crt(27, 0, 1, &huge)).is_err());
    }

    #[test]
    fn silverrock_has_two_boards() {
        let chips: Vec<_> = (0..16u16)
            .map(|b| (b, 0x8000, vec![b as u8; 0x2000]))
            .collect();
        let mut hugo = Cartridge::from_crt(&crt(55, 0, 1, &chips)).unwrap();
        for (addr, val, bank) in [(0xDE00, 0x80, 1), (0xDE00, 0x70, 14), (0xDE0B, 0, 11)] {
            hugo.io_write(addr, val, 0);
            assert_eq!(hugo.low(0x8000), Some(bank));
        }
        assert_eq!(hugo.mapping(), Mapping::ROM_8K);
    }

    #[test]
    fn epyx_disappears() {
        let file = crt(10, 0, 1, &[(0, 0x8000, vec![5; 0x2000])]);
        let mut epyx = Cartridge::from_crt(&file).unwrap();
        epyx.tick(512);
        assert_eq!(epyx.mapping(), Mapping::OFF);
        epyx.io_accessed(0xDE00, 0, 1000);
        epyx.tick(1001);
        assert_eq!(epyx.mapping(), Mapping::ROM_8K);
        assert_eq!(epyx.io_peek(0xDF10), Some(5));
    }

    /// What flash tools do before each byte
    fn program(cartridge: &mut Cartridge, commands: &[(u8, u16, u8)], register: u8) {
        for &(bank, address, value) in commands {
            cartridge.io_write(0xDE00, register | bank, 0);
            cartridge.high_write(0xE000 | address, value, 0);
        }
    }

    #[test]
    fn gmod2_flash_is_written_and_saved() {
        let file = crt(60, 0, 1, &[(0, 0x8000, vec![0xFF; 0x2000])]);
        let mut gmod2 = Cartridge::from_crt(&file).unwrap();
        assert!(gmod2.can_save());
        let new = gmod2.save_data().unwrap();
        assert_eq!(new.len(), 0x800, "the EEPROM");
        let unlock = [(2, 0x1555, 0xAA), (1, 0x0AAA, 0x55), (2, 0x1555, 0xA0)];
        program(&mut gmod2, &unlock, 0xC0);
        assert_eq!(gmod2.mapping(), Mapping::ULTIMAX);
        program(&mut gmod2, &[(5, 0x0123, 0x42)], 0xC0);
        gmod2.io_write(0xDE00, 5, 0);
        assert_eq!(gmod2.low(0x8123), Some(0x42));
        // Without the bit nothing is written
        program(&mut gmod2, &unlock, 0);
        program(&mut gmod2, &[(5, 0x0123, 0)], 0);
        assert_eq!(gmod2.low(0x8123), Some(0x42));

        let saves = gmod2.save_data().unwrap();
        let mut other = Cartridge::from_crt(&file).unwrap();
        other.load_save_data(&new);
        assert_eq!(other.save_data().unwrap().len(), 0x800);
        other.load_save_data(&saves);
        other.io_write(0xDE00, 5, 0);
        assert_eq!(other.low(0x8123), Some(0x42));
        assert_eq!(other.save_data().unwrap(), saves);
    }

    #[test]
    fn easyflash_keeps_saves() {
        let file = crt(32, 1, 0, &[(0, 0x8000, vec![0xFF; 0x2000])]);
        let mut easyflash = Cartridge::from_crt(&file).unwrap();
        assert!(easyflash.can_save());
        assert!(easyflash.save_data().unwrap().is_empty());
        easyflash.io_write(0xDE02, 5, 0);
        assert_eq!(easyflash.mapping(), Mapping::ULTIMAX);
        let unlock = [(0, 0x0555, 0xAA), (0, 0x02AA, 0x55), (0, 0x0555, 0xA0)];
        program(&mut easyflash, &unlock, 0);
        program(&mut easyflash, &[(3, 0x0010, 0x42)], 0);
        let saves = easyflash.save_data().unwrap();
        assert_eq!(saves.len(), 0x10_0000);
        assert_eq!(saves[0x8_0000 + 3 * BANK_SIZE + 0x10], 0x42);

        let mut other = Cartridge::from_crt(&file).unwrap();
        other.load_save_data(&saves);
        other.io_write(0xDE00, 3, 0);
        assert_eq!(other.high(0xA010), Some(0x42));
    }

    #[test]
    fn damaged_files() {
        assert_eq!(
            Cartridge::from_crt(b"nothing").unwrap_err(),
            CrtError::NotCrt
        );
        let mut file = crt(0, 0, 1, &[(0, 0x8000, vec![0; 0x2000])]);
        file.truncate(0x1000);
        assert_eq!(Cartridge::from_crt(&file).unwrap_err(), CrtError::Damaged);
        let file = crt(99, 0, 1, &[]);
        assert!(matches!(
            Cartridge::from_crt(&file),
            Err(CrtError::Unsupported(99, _))
        ));
    }

    #[test]
    fn plain_freezers() {
        let chips: Vec<_> = (0..4u16)
            .map(|b| {
                let banks = [vec![b as u8; 0x2000], vec![b as u8 | 0x80; 0x2000]];
                (b, 0x8000, banks.concat())
            })
            .collect();
        let press = |cartridge: &mut Cartridge| {
            cartridge.press_freeze();
            assert!(cartridge.nmi_line());
            for _ in 0..3 {
                cartridge.watch(true);
            }
            assert_eq!(cartridge.mapping(), Mapping::ULTIMAX);
        };

        let mut snapshot = Cartridge::from_crt(&crt(20, 1, 0, &chips)).unwrap();
        // RAM at $8000 and ROM at $E000 from the start
        assert_eq!(snapshot.mapping(), Mapping::ULTIMAX);
        snapshot.low_write(0x8123, 0x55, 0);
        assert_eq!(snapshot.low(0x8123), Some(0x55));
        snapshot.io_write(0xDE00, 0x16, 0);
        assert_eq!(snapshot.mapping(), Mapping::ROM_16K);
        let read = |c: &Cartridge| (c.low(0x8123), c.high(0xA000), c.io_peek(0xDE00));
        assert_eq!(read(&snapshot), (Some(3), Some(0x83), Some(3)));
        snapshot.io_write(0xDE00, 0x09, 0);
        assert_eq!(
            (snapshot.mapping(), snapshot.io_peek(0xDE00)),
            (Mapping::OFF, None)
        );
        snapshot.io_write(0xDE00, 0x02, 0);
        assert_eq!(snapshot.mapping(), Mapping::OFF);
        press(&mut snapshot);
        assert!(snapshot.nmi_line());
        snapshot.io_write(0xDE00, 0x03, 0);
        assert!(!snapshot.nmi_line());

        let mut power = Cartridge::from_crt(&crt(2, 0, 0, &chips[..1])).unwrap();
        for (addr, write, lines, status) in [
            (0xDE00, false, Mapping::ROM_8K, 0x40),
            (0xDE02, false, Mapping::OFF, 0xC0),
            (0xDE80, true, Mapping::ROM_16K, 0),
            (0xDE02, true, Mapping::ULTIMAX, 0x80),
        ] {
            if write {
                power.io_write(addr, 0, 0);
            } else {
                power.io_accessed(addr, 0, 0);
            }
            assert_eq!(power.mapping(), lines);
            assert_eq!(power.io_peek(0xDF80), Some(status));
        }
        power.io_write(0xDF7F, 0x33, 0);
        assert_eq!(power.io_peek(0xDF7F), Some(0x33));
        press(&mut power);

        let mut replay = Cartridge::from_crt(&crt(30, 0, 1, &chips)).unwrap();
        assert_eq!(replay.low(0x8000), Some(1));
        replay.io_write(0xDE00, 0x18, 0);
        assert_eq!(replay.mapping(), Mapping::ROM_16K);
        assert_eq!(
            (replay.high(0xA000), replay.io_peek(0xDF00)),
            (Some(2), Some(2))
        );
        replay.io_write(0xDE00, 0x06, 0);
        replay.io_write(0xDE00, 0x08, 0);
        assert_eq!(replay.mapping(), Mapping::OFF);
        press(&mut replay);
    }

    #[test]
    fn freezer() {
        let chips: Vec<_> = (0..4u16)
            .map(|b| (b, 0x8000, vec![b as u8; 0x2000]))
            .collect();
        let mut replay = Cartridge::from_crt(&crt(1, 0, 1, &chips)).unwrap();
        assert_eq!(replay.mapping(), Mapping::ROM_8K);
        replay.io_write(0xDE00, 0x04, 0);
        assert_eq!(replay.mapping(), Mapping::OFF);
        replay.press_freeze();
        assert!(replay.nmi_line());
        for write in [true, true, false, true, true] {
            replay.watch(write);
        }
        assert_eq!(replay.mapping(), Mapping::OFF);
        replay.watch(true);
        assert_eq!(replay.mapping(), Mapping::ULTIMAX);
        // RAM at $8000 and in the I/O window, ROM at $E000
        replay.low_write(0x9F10, 0x55, 0);
        assert_eq!(replay.io_peek(0xDF10), Some(0x55));
        assert_eq!(replay.high(0xE000), Some(0));
        replay.io_write(0xDE00, 0x58, 0);
        assert!(!replay.nmi_line());
        assert_eq!(replay.low(0x8000), Some(3));
    }
}

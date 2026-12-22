//! Cartridges and the memory on them
//!
//! An SG-1000 cartridge decides itself what is found at $0000-$BFFF and may also
//! replace the console's work RAM at $C000-$FFFF. There is no header that tells
//! what a cartridge contains, so the hardware is derived from the size of the ROM
//! and from the addresses its program uses.

use serde::{Deserialize, Serialize};

const BANK_SIZE: usize = 0x4000;

/// Hardware on the cartridge
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum CartridgeKind {
    /// ROM from $0000. If it leaves $8000-$BFFF free there is RAM. Real cartridges
    /// have 2 KB (Othello), 8 KB (The Castle) or 16 KB (BASIC Level IIIA) there, or
    /// nothing, which programs do not notice.
    Standard,
    /// 32 KB ROM and 32 KB RAM that replaces the work RAM (BASIC Level IIIB)
    Ram32K,
    /// ROM with 8 KB RAM at $2000-$3FFF (MSX games on the Taiwanese adapter)
    RamAt2000,
    /// More than 48 KB ROM in three 16 KB slots, selected at $FFFD-$FFFF as on the
    /// Master System
    Banked,
    /// ROM with the connector for the Terebi Oekaki graphic board
    GraphicBoard,
}

/// Terebi Oekaki graphic board: a surface that senses the position of a pen
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct GraphicBoard {
    /// Pen position (0-255, 0-191) while it touches the surface
    pen: Option<(u8, u8)>,
    /// Axis selected by the program: true = X
    x_axis: bool,
}

/// An inserted cartridge
#[derive(Debug, Clone)]
pub struct Cartridge {
    rom: Vec<u8>,
    ram: Vec<u8>,
    kind: CartridgeKind,
    /// ROM bank per slot (only [`CartridgeKind::Banked`])
    banks: [u8; 3],
    board: GraphicBoard,
}

/// The parts of a cartridge that change while it is used
#[derive(Serialize, Deserialize)]
pub struct CartridgeState {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    banks: [u8; 3],
    board: GraphicBoard,
}

impl Cartridge {
    /// Insert a cartridge. `computer` tells if it is for the SC-3000.
    pub fn new(rom: Vec<u8>, computer: bool) -> Self {
        let kind = detect_kind(&rom, computer);
        let ram_size = match kind {
            CartridgeKind::Standard if rom.len() <= 0x8000 => 0x4000,
            CartridgeKind::Ram32K => 0x8000,
            CartridgeKind::RamAt2000 => 0x2000,
            _ => 0,
        };
        Self {
            rom,
            ram: vec![0; ram_size],
            kind,
            banks: [0, 1, 2],
            board: GraphicBoard::default(),
        }
    }

    pub fn kind(&self) -> CartridgeKind {
        self.kind
    }

    /// Put the cartridge in its power-on state
    pub fn reset(&mut self) {
        self.ram.fill(0);
        self.banks = [0, 1, 2];
        self.board.x_axis = false;
    }

    /// Put the pen of the graphic board on a position, or lift it
    pub fn set_pen(&mut self, pen: Option<(u8, u8)>) {
        self.board.pen = pen.map(|(x, y)| (x, y.min(191)));
    }

    /// Read a byte, or `None` if the cartridge does not respond to the address
    pub fn read(&self, addr: u16) -> Option<u8> {
        let addr = addr as usize;
        match (self.kind, addr) {
            (CartridgeKind::Ram32K, 0x8000..) => Some(self.ram[addr & 0x7FFF]),
            (_, 0xC000..) => None,
            (CartridgeKind::Standard, 0x8000..) if !self.ram.is_empty() => {
                Some(self.ram[addr & 0x3FFF])
            }
            (CartridgeKind::RamAt2000, 0x2000..=0x3FFF) => Some(self.ram[addr & 0x1FFF]),
            (CartridgeKind::Banked, 0x0000..=0x03FF) => self.rom.get(addr).copied(),
            (CartridgeKind::Banked, _) => {
                let bank = self.banks[addr / BANK_SIZE] as usize;
                let offset = bank * BANK_SIZE + addr % BANK_SIZE;
                Some(self.rom[offset % self.rom.len()])
            }
            // The board is never busy
            (CartridgeKind::GraphicBoard, 0x8000..=0x9FFF) => Some(self.board.pen.is_none() as u8),
            (CartridgeKind::GraphicBoard, 0xA000..) => Some(match self.board.pen {
                Some((x, _)) if self.board.x_axis => x,
                Some((_, y)) => y,
                None => 0,
            }),
            // Small ROMs repeat, as their upper address lines are not decoded
            _ if addr < 0x8000 && matches!(self.rom.len(), 0x2000 | 0x4000) => {
                Some(self.rom[addr % self.rom.len()])
            }
            _ => self.rom.get(addr).copied(),
        }
    }

    /// Write a byte. Returns true if the cartridge took it, so that it does not
    /// also reach the work RAM.
    pub fn write(&mut self, addr: u16, value: u8) -> bool {
        let addr = addr as usize;
        match (self.kind, addr) {
            (CartridgeKind::Ram32K, 0x8000..) => {
                self.ram[addr & 0x7FFF] = value;
                true
            }
            // The bank registers lie on top of the work RAM
            (CartridgeKind::Banked, 0xFFFD..) => {
                self.banks[addr - 0xFFFD] = value;
                false
            }
            (_, 0xC000..) => false,
            (CartridgeKind::Standard, 0x8000..) if !self.ram.is_empty() => {
                self.ram[addr & 0x3FFF] = value;
                true
            }
            (CartridgeKind::RamAt2000, 0x2000..=0x3FFF) => {
                self.ram[addr & 0x1FFF] = value;
                true
            }
            (CartridgeKind::GraphicBoard, 0x6000..=0x7FFF) => {
                self.board.x_axis = value & 1 != 0;
                true
            }
            _ => true,
        }
    }

    pub fn state(&self) -> CartridgeState {
        CartridgeState {
            ram: self.ram.clone(),
            banks: self.banks,
            board: self.board,
        }
    }

    pub fn set_state(&mut self, state: CartridgeState) {
        // The size belongs to the cartridge, not to the state
        for (cell, value) in self.ram.iter_mut().zip(state.ram) {
            *cell = value;
        }
        self.banks = state.banks;
        self.board = state.board;
    }
}

fn detect_kind(rom: &[u8], computer: bool) -> CartridgeKind {
    if rom.len() > 0xC000 {
        return CartridgeKind::Banked;
    }
    if rom.len() <= 0x2000 {
        // LD ($6000),A selects the axis; LD A,($8000) and LD A,($A000) read the board
        let uses = |code: [u8; 3]| rom.windows(3).any(|w| w == code);
        if uses([0x32, 0x00, 0x60]) && uses([0x3A, 0x00, 0x80]) && uses([0x3A, 0x00, 0xA0]) {
            return CartridgeKind::GraphicBoard;
        }
    }
    if let Some(hidden) = rom.get(0x2000..0x4000) {
        // The adapter's RAM hides this part of the ROM, so it is blank, and the
        // program stores variables there
        let blank = hidden.iter().all(|&b| b == hidden[0]);
        let stores = direct_accesses(rom)
            .filter(|&(addr, store)| store && (0x2000..0x4000).contains(&addr))
            .count();
        if rom.len() >= 0x8000 && blank && stores >= 4 {
            return CartridgeKind::RamAt2000;
        }
    }
    if computer && rom.len() <= 0x8000 {
        return CartridgeKind::Ram32K;
    }
    CartridgeKind::Standard
}

/// Work RAM the program expects at $C000, given what the machine has.
///
/// MSX conversions, and homebrew made for a Master System in SG-1000 mode, need
/// the 8 KB of their adapter or console. Such programs spread their variables over
/// several kilobytes, while programs for a plain console keep to the first one, or
/// they have them at $E000, where an MSX with 8 KB has its RAM.
pub fn work_ram_size(rom: &[u8], built_in: usize) -> usize {
    const EXTENDED: usize = 0x2000;
    let mut accesses = [0usize; EXTENDED / 0x400];
    let mut above_e000 = 0;
    for (addr, _) in direct_accesses(rom).filter(|&(addr, _)| addr >= 0xC000) {
        accesses[(addr as usize % EXTENDED) / 0x400] += 1;
        above_e000 += (addr >= 0xE000) as usize;
    }
    let total: usize = accesses.iter().sum();
    // A few hits are data that looks like instructions
    let used = |count: usize| count >= 16 && count * 10 >= total;
    let first_page = accesses.iter().position(|&n| used(n)).unwrap_or(0);
    let last_page = accesses.iter().rposition(|&n| used(n)).unwrap_or(0);
    let spread = (last_page - first_page + 1) * 0x400;
    let msx = used(above_e000) && above_e000 * 2 > total;
    if spread > built_in || msx {
        EXTENDED
    } else {
        built_in
    }
}

/// Addresses of the instructions that load or store A, HL, BC, DE or SP directly
/// (`LD A,(nn)`, `LD (nn),A` and so on), and if it is a store
fn direct_accesses(rom: &[u8]) -> impl Iterator<Item = (u16, bool)> + '_ {
    rom.windows(4).filter_map(|w| match *w {
        [op @ (0x22 | 0x2A | 0x32 | 0x3A), low, high, _] => {
            Some((u16::from_le_bytes([low, high]), op & 0x08 == 0))
        }
        [0xED, op @ (0x43 | 0x4B | 0x53 | 0x5B | 0x73 | 0x7B), low, high] => {
            Some((u16::from_le_bytes([low, high]), op & 0x08 == 0))
        }
        _ => None,
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    /// A ROM that starts with `LD (nn),A` for each address
    fn rom_with_stores(size: usize, addrs: impl Iterator<Item = u16>) -> Vec<u8> {
        let mut rom = vec![0; size];
        for (i, addr) in addrs.enumerate() {
            let [low, high] = addr.to_le_bytes();
            rom[i * 3..i * 3 + 3].copy_from_slice(&[0x32, low, high]);
        }
        rom
    }

    #[test]
    fn standard_cartridge_has_ram_above_a_32k_rom() {
        let mut cart = Cartridge::new(vec![0x11; 0x8000], false);
        assert_eq!(cart.kind(), CartridgeKind::Standard);
        assert!(cart.write(0x8123, 0xAB));
        assert_eq!(cart.read(0x8123), Some(0xAB));
        assert!(cart.write(0x0000, 0xAB));
        assert_eq!(cart.read(0x0000), Some(0x11));
        assert_eq!(cart.read(0xC000), None);
        assert!(!cart.write(0xC000, 1));
    }

    #[test]
    fn rom_of_40k_has_no_ram() {
        let mut cart = Cartridge::new(vec![0x11; 0xA000], false);
        cart.write(0x8000, 0xAB);
        assert_eq!(cart.read(0x9FFF), Some(0x11));
        assert_eq!(cart.read(0xA000), None);
    }

    #[test]
    fn small_roms_repeat_below_8000() {
        let mut rom = vec![0; 0x2000];
        rom[5] = 0x77;
        let cart = Cartridge::new(rom, false);
        assert_eq!(cart.read(0x6005), Some(0x77));
    }

    #[test]
    fn computer_cartridge_replaces_work_ram() {
        let mut cart = Cartridge::new(vec![0; 0x8000], true);
        assert!(cart.write(0xFFFF, 0x42));
        assert_eq!(cart.read(0xFFFF), Some(0x42));
        assert_eq!(cart.read(0x8000), Some(0));
    }

    #[test]
    fn taiwanese_adapter_is_detected_by_its_blank_area() {
        let rom = rom_with_stores(0x8000, (0..8).map(|i| 0x2000 + i));
        let mut cart = Cartridge::new(rom.clone(), false);
        assert_eq!(cart.kind(), CartridgeKind::RamAt2000);
        cart.write(0x3FFF, 9);
        assert_eq!(cart.read(0x3FFF), Some(9));

        let mut full = rom;
        full[0x2345] = 1;
        assert_eq!(Cartridge::new(full, false).kind(), CartridgeKind::Standard);
        let blank = Cartridge::new(vec![0; 0x8000], false);
        assert_eq!(blank.kind(), CartridgeKind::Standard);
    }

    #[test]
    fn large_roms_are_banked() {
        let rom: Vec<u8> = (0..0x20000).map(|i| (i / BANK_SIZE) as u8).collect();
        let mut cart = Cartridge::new(rom, false);
        assert_eq!(cart.kind(), CartridgeKind::Banked);
        assert_eq!(cart.read(0x8000), Some(2));
        assert!(!cart.write(0xFFFF, 7), "also written to work RAM");
        cart.write(0xFFFD, 5);
        assert_eq!(cart.read(0xBFFF), Some(7));
        assert_eq!(cart.read(0x0400), Some(5));
        assert_eq!(cart.read(0x03FF), Some(0), "first kilobyte is fixed");
        cart.write(0xFFFE, 0xFF);
        assert_eq!(cart.read(0x4000), Some(7), "bank number wraps");
    }

    #[test]
    fn graphic_board_reports_the_pen() {
        let mut rom = vec![0; 0x2000];
        rom[..9].copy_from_slice(&[0x32, 0x00, 0x60, 0x3A, 0x00, 0x80, 0x3A, 0x00, 0xA0]);
        let mut cart = Cartridge::new(rom, false);
        assert_eq!(cart.kind(), CartridgeKind::GraphicBoard);
        assert_eq!(cart.read(0x8000), Some(1));
        assert_eq!(cart.read(0xA000), Some(0));
        cart.set_pen(Some((200, 100)));
        assert_eq!(cart.read(0x8000), Some(0));
        cart.write(0x6000, 1);
        assert_eq!(cart.read(0xA000), Some(200));
        cart.write(0x6000, 0);
        assert_eq!(cart.read(0xA000), Some(100));
    }

    #[test]
    fn work_ram_follows_the_variables() {
        let one_page = rom_with_stores(0x4000, (0..200).map(|i| 0xC000 + i));
        assert_eq!(work_ram_size(&one_page, 0x400), 0x400);
        let msx = rom_with_stores(0x4000, (0..200).map(|i| 0xE000 + i));
        assert_eq!(work_ram_size(&msx, 0x400), 0x2000);
        let spread = rom_with_stores(0x4000, (0..200).map(|i| 0xE000 + i * 8));
        assert_eq!(work_ram_size(&spread, 0x400), 0x2000);
        let two_pages = rom_with_stores(0x4000, (0..200).map(|i| 0xC000 + i * 8));
        assert_eq!(work_ram_size(&two_pages, 0x800), 0x800);
        assert_eq!(work_ram_size(&[], 0x400), 0x400);
    }
}

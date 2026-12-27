//! What a cartridge can add to how the PPU makes the background. MMC5 sits on the
//! bus of the PPU and answers in place of its memory.

use std::sync::Arc;

/// The screens of nametable memory: the two of the console, and those of the
/// cartridge
pub const CARTRIDGE_RAM: u8 = 2;
/// Every tile is the same one
pub const FILL: u8 = 3;
pub const EMPTY: u8 = 4;
/// The size of nametable memory with the screens of a cartridge
pub const TABLE_MEMORY: usize = 0x2000;

const SCREEN: usize = 0x400;
/// Where the RAM of the cartridge is in nametable memory
pub const RAM_START: usize = CARTRIDGE_RAM as usize * SCREEN;
const FILL_START: usize = FILL as usize * SCREEN;
/// Where the palettes of a screen begin
const ATTRIBUTES: usize = 0x3C0;

/// Follows from the registers of the cartridge, so it is not in save states
#[derive(Debug, Default)]
pub struct Expansion {
    pub chr_rom: Arc<[u8]>,
    /// The patterns of the background when sprites are 8x16, if they have others
    pub background: Vec<u8>,
    /// Reads through $2007 see the patterns of the background
    pub data_from_background: bool,
    /// The cartridge RAM has a bank and a palette for each tile, not a nametable
    pub tile_attributes: bool,
    /// The upper bits of the banks of tiles
    pub tile_bank_high: usize,
    pub split: Option<Split>,
}

/// A part of the screen, from the left or right edge, with its own scrolling
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Split {
    pub on_right: bool,
    /// The first column on the right side
    pub column: usize,
    pub scroll: u8,
    /// Of 4 KB
    pub bank: usize,
}

/// A line of a tile: its two bit planes and its palette
pub type TileLine = (u8, u8, u8);

impl Expansion {
    /// A line of the tile in a column of the screen, if it does not come from
    /// where it usually does. `address` is that of the tile in its nametable.
    pub fn tile(
        &self,
        tables: &[u8],
        (column, line): (usize, usize),
        (address, tile, fine_y): (usize, u8, usize),
    ) -> Option<TileLine> {
        let ram = &tables[RAM_START..][..SCREEN];
        if let Some(split) = self.split {
            if (column >= split.column) == split.on_right {
                let y = (split.scroll as usize + line) % 240;
                let (row, column) = (y / 8, column % 32);
                let attributes = ram[ATTRIBUTES + row / 4 * 8 + column / 4];
                let shift = (row & 2) << 1 | column & 2;
                let tile = ram[row * 32 + column];
                return self.line(split.bank, tile, y % 8, attributes >> shift & 3);
            }
        }
        if !self.tile_attributes {
            return None;
        }
        let attributes = ram[address % SCREEN];
        let bank = self.tile_bank_high << 6 | attributes as usize & 0x3F;
        self.line(bank, tile, fine_y, attributes >> 6)
    }

    fn line(&self, bank: usize, tile: u8, fine_y: usize, palette: u8) -> Option<TileLine> {
        let banks = self.chr_rom.len() / 0x1000;
        let start = bank.checked_rem(banks)? * 0x1000 + tile as usize * 16 + fine_y;
        Some((self.chr_rom[start], self.chr_rom[start + 8], palette))
    }
}

/// Set the tile and the palette that fill the screen [`FILL`]
pub fn set_fill(tables: &mut [u8], tile: u8, palette: u8) {
    let (tiles, attributes) = tables[FILL_START..][..SCREEN].split_at_mut(ATTRIBUTES);
    tiles.fill(tile);
    attributes.fill((palette & 3) * 0x55);
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Each byte of the patterns has the number of its 4 KB bank, and the second
    /// plane that of the tile
    fn expansion() -> Expansion {
        let chr_rom = (0..0x8000)
            .map(|i: usize| if i & 8 == 0 { i >> 12 } else { i >> 4 } as u8)
            .collect();
        Expansion {
            chr_rom,
            ..Default::default()
        }
    }

    #[test]
    fn each_tile_can_have_a_bank_and_a_palette() {
        let mut tables = vec![0; TABLE_MEMORY];
        tables[RAM_START + 0x21] = 0xC5;
        let mut expansion = expansion();
        let tile = (0x2421, 0x42, 3);
        assert_eq!(expansion.tile(&tables, (1, 11), tile), None);
        expansion.tile_attributes = true;
        assert_eq!(expansion.tile(&tables, (1, 11), tile), Some((5, 0x42, 3)));
    }

    #[test]
    fn a_split_shows_the_ram_with_its_own_scrolling() {
        let mut tables = vec![0; TABLE_MEMORY];
        // Column 30 of row 3, and the palette 2 for it
        tables[RAM_START + 3 * 32 + 30] = 0x99;
        tables[RAM_START + 0x3C0 + 7] = 0b1000_0000;
        let mut expansion = expansion();
        expansion.split = Some(Split {
            on_right: true,
            column: 20,
            scroll: 230,
            bank: 6,
        });
        // Line 35 is 25 after the end of the screen at 240
        let tile = (0x2000, 1, 0);
        assert_eq!(expansion.tile(&tables, (30, 35), tile), Some((6, 0x99, 2)));
        assert_eq!(expansion.tile(&tables, (19, 35), tile), None);
        expansion.split.as_mut().unwrap().on_right = false;
        assert_eq!(expansion.tile(&tables, (30, 35), tile), None);
    }
}

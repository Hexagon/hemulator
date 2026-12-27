//! Boards that are made of the same parts: windows into the ROMs ([`Banks`]), and
//! a chip that moves them

mod bandai;
mod banks;
mod flash;
mod fme7;
mod latch;
mod mmc1;
mod mmc2;
mod mmc5;
mod namco108;
mod namco163;
#[cfg(test)]
mod tests;
mod vrc;

use crate::cartridge::{Cartridge, Mirroring};
use crate::ppu::Ppu;
use banks::Banks;
pub use namco163::RAM_SIZE as CHIP_RAM_SIZE;

/// What the cartridge does at $6000-$7FFF
#[derive(Debug, PartialEq, Eq)]
pub enum Low {
    /// A bank of 8 KB of RAM, if there is any
    Ram(u8),
    ReadOnlyRam(u8),
    Rom(u8),
    /// Some bits of a byte. Nothing drives the others.
    Bits {
        value: u8,
        mask: u8,
    },
    Nothing,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Board {
    number: u16,
    submapper: u8,
    banks: Banks,
    chip: Chip,
}

#[derive(Debug, serde::Serialize, serde::Deserialize)]
enum Chip {
    Bandai(bandai::Bandai),
    Latch(latch::Latch),
    Fme7(fme7::Fme7),
    Mmc1(mmc1::Mmc1),
    Mmc2(mmc2::Mmc2),
    Mmc5(Box<mmc5::Mmc5>),
    Namco108(namco108::Namco108),
    Namco163(Box<namco163::Namco163>),
    Vrc1(vrc::Vrc1),
    Vrc3(vrc::Vrc3),
    Vrc4(vrc::Vrc4),
    Vrc6(vrc::Vrc6),
}

/// The four ways that most chips can connect the nametables
fn mirroring_of(value: u8) -> Mirroring {
    match value & 3 {
        0 => Mirroring::Vertical,
        1 => Mirroring::Horizontal,
        2 => Mirroring::SingleScreenLower,
        _ => Mirroring::SingleScreenUpper,
    }
}

impl Board {
    /// Gives the cartridge back if its board is not known here
    pub fn new(cart: Cartridge, ppu: &mut Ppu) -> Result<Self, Cartridge> {
        let (number, submapper) = (cart.mapper, cart.submapper);
        let mut chip = match number {
            1 | 155 => Chip::Mmc1(Default::default()),
            5 => Chip::Mmc5(Default::default()),
            9 | 10 => Chip::Mmc2(Default::default()),
            16 | 153 | 159 => Chip::Bandai(bandai::Bandai::new(
                (number, submapper),
                cart.prg_rom.len(),
                submapper != 0,
                cart.has_battery,
            )),
            19 => Chip::Namco163(Default::default()),
            21 | 22 | 23 | 25 => Chip::Vrc4(Default::default()),
            24 | 26 => Chip::Vrc6(Default::default()),
            69 => Chip::Fme7(Default::default()),
            73 => Chip::Vrc3(Default::default()),
            75 => Chip::Vrc1(Default::default()),
            76 | 88 | 95 | 154 | 206 => Chip::Namco108(Default::default()),
            _ if latch::NUMBERS.contains(&number) => Chip::Latch(Default::default()),
            _ => return Err(cart),
        };
        let chr_ram = cart.chr_ram_size.unwrap_or(latch::Latch::chr_ram(number));
        let mut banks = Banks::new(cart, chr_ram);
        ppu.set_mirroring(banks.header_mirroring);
        match &mut chip {
            Chip::Bandai(chip) => chip.power_on(&mut banks),
            Chip::Latch(chip) => chip.power_on(number, &mut banks, ppu),
            Chip::Mmc1(chip) => chip.power_on(submapper, &mut banks, ppu),
            Chip::Mmc2(chip) => chip.power_on(number, &mut banks, ppu),
            Chip::Mmc5(chip) => chip.power_on(&mut banks, ppu),
            Chip::Namco108(chip) => chip.power_on((number, submapper), &mut banks, ppu),
            Chip::Namco163(chip) => chip.power_on(&mut banks, ppu),
            Chip::Fme7(chip) => chip.power_on(&mut banks),
            Chip::Vrc1(chip) => chip.power_on(&mut banks),
            Chip::Vrc3(chip) => chip.power_on(&mut banks),
            Chip::Vrc4(chip) => chip.power_on(&mut banks),
            Chip::Vrc6(chip) => chip.power_on(&mut banks),
        }
        banks.show_chr(ppu);
        Ok(Self {
            number,
            submapper,
            banks,
            chip,
        })
    }

    pub fn number(&self) -> u16 {
        self.number
    }

    /// Take the ROM of the board that this one, from a save state, replaces.
    /// Returns false, and changes nothing, if it is another kind.
    pub fn adopt_rom(&mut self, old: &mut Board) -> bool {
        let kind = |board: &Board| {
            let has_flash = board.banks.flash.is_some();
            (board.number, board.submapper, has_flash)
        };
        let is_flash_valid = self
            .banks
            .flash
            .as_ref()
            .is_none_or(|flash| flash.is_valid());
        let chip_fits = match (&self.chip, &old.chip) {
            (Chip::Bandai(new), Chip::Bandai(old)) => new.fits(old),
            _ => true,
        };
        if kind(self) != kind(old) || !is_flash_valid || !chip_fits {
            return false;
        }
        let old_program = std::mem::take(&mut old.banks.prg_rom);
        self.banks.prg_rom = match (&mut self.banks.flash, &mut old.banks.flash) {
            (Some(new), Some(old)) => new.adopt(old),
            _ => old_program,
        };
        self.banks.chr_rom = std::mem::take(&mut old.banks.chr_rom);
        true
    }

    pub fn show_chr(&self, ppu: &mut Ppu) {
        self.banks.show_chr(ppu);
        match &self.chip {
            Chip::Mmc5(chip) => chip.connect(&self.banks, ppu),
            Chip::Namco163(chip) => chip.connect(&self.banks, ppu),
            _ => {}
        }
    }

    pub fn store_chr_ram(&mut self, ppu: &Ppu) {
        self.banks.store_chr_ram(ppu);
    }

    pub fn prg_rom(&self) -> &[u8] {
        &self.banks.prg_rom
    }

    /// The contents of the program memory, if the program can write to it
    pub fn flash(&self) -> Option<&[u8]> {
        self.banks.flash.as_ref().map(|_| &self.banks.prg_rom[..])
    }

    /// Continue with the contents from a save file, which has to be of the same
    /// size.
    pub fn load_flash(&mut self, contents: &[u8]) {
        if let Some(flash) = &mut self.banks.flash {
            flash.load(contents, &mut self.banks.prg_rom);
        }
    }

    /// The contents of the EEPROM that the game saves in, if the board has one
    pub fn eeprom(&self) -> Option<&[u8]> {
        match &self.chip {
            Chip::Bandai(chip) => chip.eeprom().map(|eeprom| eeprom.data()),
            _ => None,
        }
    }

    pub fn load_eeprom(&mut self, contents: &[u8]) {
        if let Chip::Bandai(chip) = &mut self.chip {
            if let Some(eeprom) = chip.eeprom_mut() {
                eeprom.data_mut().copy_from_slice(contents);
            }
        }
    }

    /// RAM in the chip that the battery keeps with that at $6000
    pub fn chip_ram(&self) -> Option<[u8; CHIP_RAM_SIZE]> {
        match &self.chip {
            Chip::Namco163(chip) => Some(chip.ram()),
            _ => None,
        }
    }

    pub fn load_chip_ram(&mut self, contents: &[u8]) {
        if let Chip::Namco163(chip) = &mut self.chip {
            chip.load_ram(contents);
        }
    }

    pub fn read_prg(&self, address: u16) -> u8 {
        self.banks.read_prg(address)
    }

    pub fn low(&self, address: u16) -> Low {
        match &self.chip {
            Chip::Bandai(chip) => chip.low(),
            Chip::Namco163(chip) => chip.low(address),
            Chip::Fme7(chip) => chip.low(address, &self.banks),
            Chip::Mmc1(chip) => chip.low(self.number, &self.banks),
            Chip::Mmc5(chip) => chip.ram(address).unwrap_or(Low::Nothing),
            _ => Low::Ram(0),
        }
    }

    /// The RAM that is at an address in the program area, if any
    pub fn ram_in_program(&self, address: u16) -> Option<Low> {
        match &self.chip {
            Chip::Mmc5(chip) => chip.ram(address),
            _ => None,
        }
    }

    /// A read below $6000
    pub fn read_register(&mut self, address: u16, ppu: &Ppu) -> Option<u8> {
        match &mut self.chip {
            Chip::Mmc5(chip) => chip.read(address, ppu),
            Chip::Namco163(chip) => chip.read(address),
            _ => None,
        }
    }

    /// The PPU begins a line of the picture, or has stopped drawing
    pub fn line(&mut self, drawing: bool) {
        if let Chip::Mmc5(chip) = &mut self.chip {
            chip.line(drawing);
        }
    }

    /// Whether there is RAM at $6000 although the header does not say so
    pub fn has_wram(&self) -> bool {
        // The one bit of memory that VRC2 has instead is covered by it
        !matches!(
            self.chip,
            Chip::Latch(_) | Chip::Mmc2(_) | Chip::Namco108(_) | Chip::Vrc1(_)
        )
    }

    /// `instruction` is the same for all writes of one instruction
    pub fn write(&mut self, address: u16, value: u8, instruction: u64, ppu: &mut Ppu) {
        let banks = &mut self.banks;
        let board = (self.number, self.submapper);
        match &mut self.chip {
            Chip::Latch(chip) => chip.write(board, address, value, banks, ppu),
            Chip::Mmc5(chip) => chip.write(address, value, banks, ppu),
            Chip::Bandai(chip) => chip.write(self.submapper, address, value, banks, ppu),
            Chip::Namco163(chip) => chip.write(self.submapper, address, value, banks, ppu),
            _ if address < 0x8000 => {}
            Chip::Fme7(chip) => chip.write(address, value, banks, ppu),
            Chip::Mmc1(chip) => chip.write(self.submapper, address, value, instruction, banks, ppu),
            Chip::Mmc2(chip) => chip.write(self.number, address, value, banks, ppu),
            Chip::Namco108(chip) => chip.write(board, address, value, banks, ppu),
            Chip::Vrc1(chip) => chip.write(address, value, banks, ppu),
            Chip::Vrc3(chip) => chip.write(address, value, banks),
            Chip::Vrc4(chip) => chip.write(board, address, value, banks, ppu),
            Chip::Vrc6(chip) => chip.write(self.number, address, value, banks, ppu),
        }
    }

    pub fn clock(&mut self, cycles: u32) {
        match &mut self.chip {
            Chip::Bandai(chip) => chip.clock(cycles),
            Chip::Namco163(chip) => chip.clock(cycles),
            Chip::Fme7(chip) => chip.clock(cycles),
            Chip::Vrc3(chip) => chip.clock(cycles),
            Chip::Vrc4(chip) => chip.clock(cycles),
            Chip::Vrc6(chip) => chip.clock(cycles),
            _ => {}
        }
    }

    /// The PPU reads a byte of the pattern memory. Gives the byte if the chip can
    /// change banks between two reads, else the PPU has it already.
    pub fn chr_read(&mut self, address: u16) -> Option<u8> {
        match &mut self.chip {
            Chip::Mmc2(chip) if !self.banks.has_chr_ram() => {
                Some(chip.chr_read(self.number, address, &self.banks))
            }
            _ => None,
        }
    }

    /// Show the banks that [`Self::chr_read`] has chosen
    pub fn update_chr(&mut self, ppu: &mut Ppu) {
        if let Chip::Mmc2(chip) = &mut self.chip {
            chip.update(&mut self.banks, ppu);
        }
    }

    pub fn irq(&self) -> bool {
        match &self.chip {
            Chip::Bandai(chip) => chip.irq,
            Chip::Namco163(chip) => chip.irq,
            Chip::Fme7(chip) => chip.irq,
            Chip::Mmc5(chip) => chip.irq(),
            Chip::Vrc3(chip) => chip.irq,
            Chip::Vrc4(chip) => chip.irq(),
            Chip::Vrc6(chip) => chip.irq(),
            _ => false,
        }
    }

    /// The mean level of the chip's own sound during a number of CPU cycles
    pub fn sound(&mut self, cycles: u32) -> f64 {
        match &mut self.chip {
            Chip::Mmc5(chip) => chip.sound(cycles),
            Chip::Vrc6(chip) => chip.sound(cycles),
            Chip::Fme7(chip) => chip.sound(cycles),
            Chip::Namco163(chip) => chip.sound(self.submapper, cycles),
            _ => 0.0,
        }
    }
}

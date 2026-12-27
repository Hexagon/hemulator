//! High Score Cart: goes between the console and a game, and keeps the scores of
//! 65 games in 2 KB of RAM with a battery at $1000. Games look for its ROM at
//! $3000 and call it.

use emu_core::media::SaveFile;

pub const ROM_SIZE: usize = 0x1000;
pub const RAM_SIZE: usize = 0x800;

#[derive(Debug, Clone)]
pub struct HighScoreCart {
    rom: Vec<u8>,
    ram: Vec<u8>,
    file: SaveFile,
}

impl HighScoreCart {
    /// `None` if the ROM has another size
    pub fn new(rom: &[u8]) -> Option<Self> {
        let mut cart = Self {
            rom: rom.to_vec(),
            ram: vec![0; RAM_SIZE],
            file: SaveFile::default(),
        };
        // The battery is there without a file
        cart.attach_file(&[]);
        (rom.len() == ROM_SIZE).then_some(cart)
    }

    /// Put another ROM in, and keep the scores.
    pub fn with_scores_of(mut self, old: Option<Self>) -> Self {
        if let Some(old) = old {
            (self.ram, self.file) = (old.ram, old.file);
        }
        self
    }

    /// `None` where the cartridge drives nothing
    pub fn read(&self, addr: u16) -> Option<u8> {
        match addr {
            0x1000..=0x17FF => Some(self.ram[addr as usize - 0x1000]),
            0x3000..=0x3FFF => Some(self.rom[addr as usize - 0x3000]),
            _ => None,
        }
    }

    pub fn write(&mut self, addr: u16, value: u8) {
        if let 0x1000..=0x17FF = addr {
            self.ram[addr as usize - 0x1000] = value;
        }
    }

    pub fn attach_file(&mut self, data: &[u8]) {
        self.file.attach(&mut self.ram, data);
    }

    pub fn detach_file(&mut self) {
        self.file.detach();
    }

    pub fn has_file(&self) -> bool {
        self.file.is_attached()
    }

    /// The scores, if the file does not have them
    pub fn unsaved(&self) -> Option<&[u8]> {
        self.file.is_outdated(&self.ram).then_some(&self.ram)
    }

    pub fn mark_saved(&mut self) {
        self.file.mark_saved(&self.ram);
    }
}

//! Flash memory of FA2 cartridges with 28 KB, where games keep high scores.
//!
//! The last byte of the 256 bytes of RAM holds an operation. An access to
//! $1FF4 starts it: the microcontroller copies all of the RAM to flash memory
//! or back. The game then reads $1FF4 until bit 6 is clear.

use emu_core::media::SaveFile;

pub const SIZE: usize = 0x100;
/// Where the RAM holds the operation; 0 when it has succeeded
const OPERATION: usize = SIZE - 1;
const LOAD: u8 = 1;
const STORE: u8 = 2;

/// Bit of the value at $1FF4 that is set during an operation
pub const BUSY: u8 = 0x40;

/// CPU cycles of an operation: 0.5 ms and 101 ms
const LOAD_CYCLES: u32 = 600;
const STORE_CYCLES: u32 = 120_500;

#[derive(Debug, Clone)]
pub struct ScoreFlash {
    data: [u8; SIZE],
    file: SaveFile,
}

impl Default for ScoreFlash {
    fn default() -> Self {
        Self {
            data: [0; SIZE],
            file: SaveFile::default(),
        }
    }
}

impl ScoreFlash {
    /// Start the operation in the RAM. Returns the cycles it takes, or 0 if
    /// there is none.
    pub fn start(&mut self, ram: &mut [u8]) -> u32 {
        match ram[OPERATION] {
            LOAD => {
                ram.copy_from_slice(&self.data);
                LOAD_CYCLES
            }
            STORE => {
                self.data.copy_from_slice(ram);
                STORE_CYCLES
            }
            _ => 0,
        }
    }

    /// Tell the game that its operation has succeeded.
    pub fn finish(ram: &mut [u8]) {
        ram[OPERATION] = 0;
    }

    pub fn attach_file(&mut self, data: &[u8]) {
        self.file.attach(&mut self.data, data);
    }

    pub fn detach_file(&mut self) {
        self.file.detach();
    }

    pub fn has_file(&self) -> bool {
        self.file.is_attached()
    }

    /// The contents, if the save file does not have them
    pub fn unsaved(&self) -> Option<&[u8]> {
        self.file.is_outdated(&self.data).then_some(&self.data)
    }

    pub fn mark_saved(&mut self) {
        self.file.mark_saved(&self.data);
    }
}

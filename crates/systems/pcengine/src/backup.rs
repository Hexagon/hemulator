//! Backup memory: 2 KB with a battery, for the saves of many games
//!
//! It was not in the console, but in the CD-ROM units and in accessories such as the
//! Tennokoe 2. Games share it, but here each game has its own.

use serde::{Deserialize, Serialize};

const SIZE: usize = 0x800;

/// What the memory holds after it has been formatted, without any saves: a name, and the
/// addresses of its end and of the first free byte
const FORMATTED: [u8; 8] = *b"HUBM\0\x88\x10\x80";

/// Backup memory
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Backup {
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
    is_unlocked: bool,
    #[serde(skip)]
    modified: bool,
}

impl Default for Backup {
    fn default() -> Self {
        let mut data = vec![0; SIZE];
        data[..FORMATTED.len()].copy_from_slice(&FORMATTED);
        Self {
            data,
            is_unlocked: false,
            modified: false,
        }
    }
}

impl Backup {
    /// Turn the console off and on.
    pub fn reset(&mut self) {
        self.is_unlocked = false;
    }

    pub fn read(&self, address: u32) -> u8 {
        let at = address as usize & 0x1FFF;
        self.data.get(at).copied().unwrap_or(0xFF)
    }

    pub fn write(&mut self, address: u32, val: u8) {
        let cell = self.data.get_mut(address as usize & 0x1FFF);
        if let Some(cell) = cell.filter(|_| self.is_unlocked) {
            self.modified |= *cell != val;
            *cell = val;
        }
    }

    /// The registers at $1800, of which two are for this memory
    pub fn read_register(&mut self, address: u32) {
        if address & 0xF == 3 {
            self.is_unlocked = false;
        }
    }

    pub fn write_register(&mut self, address: u32, val: u8) {
        if address & 0xF == 7 && val & 0x80 != 0 {
            self.is_unlocked = true;
        }
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Load a save file. Without one the memory is formatted.
    pub fn load(&mut self, data: &[u8]) {
        *self = Self::default();
        if data.len() >= FORMATTED.len() {
            let count = data.len().min(SIZE);
            self.data[..count].copy_from_slice(&data[..count]);
        }
    }

    pub fn is_modified(&self) -> bool {
        self.modified
    }

    pub fn mark_saved(&mut self) {
        self.modified = false;
    }

    /// Continue from a state.
    pub fn set_state(&mut self, state: Self) -> bool {
        let is_valid = state.data.len() == SIZE;
        if is_valid {
            let modified = self.modified || self.data != state.data;
            *self = Self { modified, ..state };
        }
        is_valid
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_program_has_to_unlock_it() {
        let mut backup = Backup::default();
        assert_eq!([backup.read(0), backup.read(0x800)], [b'H', 0xFF]);
        backup.write(0x20, 1);
        assert_eq!(backup.read(0x20), 0);
        backup.write_register(7, 0x80);
        backup.write(0x20, 1);
        backup.write(0x900, 1);
        assert_eq!(backup.read(0x20), 1);
        assert!(backup.is_modified());
        backup.read_register(3);
        backup.write(0x20, 2);
        assert_eq!(backup.read(0x20), 1);

        let mut other = Backup::default();
        other.load(backup.data());
        assert_eq!(other.read(0x20), 1);
        assert!(!other.is_modified());
        other.load(&[]);
        assert_eq!([other.read(1), other.read(0x20)], [b'U', 0]);
    }
}

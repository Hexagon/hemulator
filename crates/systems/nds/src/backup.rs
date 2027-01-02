//! The save chip on the cartridge, on the AUXSPI bus ($040001A0 and
//! $040001A2): an EEPROM, FRAM or FLASH chip.
//!
//! Which kind a game has is not in its header. A save file tells it by its
//! size; without one the chip reads as blank ($FF) until the game's first
//! write, and the length of that write tells how many address bytes the chip
//! takes: a page of 16 bytes after 1 (512-byte EEPROM), 32 or 128 after 2
//! (8 or 64 KB EEPROM), 256 after 3 (FLASH).

/// AUXSPICNT bits
pub mod control {
    /// Keep the chip selected after this byte
    pub const HOLD: u16 = 1 << 6;
    /// The bus talks to the save chip, not the ROM
    pub const SPI_MODE: u16 = 1 << 13;
    pub const ENABLE: u16 = 1 << 15;
}

/// Status register bits
const WRITE_ENABLE: u8 = 1 << 1;

#[derive(Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct Backup {
    /// The chip's contents; empty while its size is not known (blank)
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
    /// Address bytes after a command: 1, 2 or 3; 0 while not known
    address_bytes: usize,
    /// What was last saved to the save file, if there is one
    #[serde(skip)]
    saved: Option<Vec<u8>>,
    status: u8,
    /// The command of the transfer going on, and its bytes so far
    command: Option<u8>,
    count: usize,
    address: u32,
    /// Bytes of the first write while the chip's kind is not known
    #[serde(with = "emu_core::serde_state::blob")]
    pending: Vec<u8>,
    /// The answer to the last byte, read from $040001A2
    pub output: u8,
}

impl Backup {
    /// The mounted file belongs to the running machine, not the snapshot.
    /// Restored chip contents must be compared against that file on the next flush.
    pub(crate) fn keep_save_file(&mut self, current: &mut Self) {
        self.saved = current.saved.take();
    }

    pub(crate) fn is_valid(&self) -> bool {
        self.address_bytes <= 3
            && self.count < usize::MAX
            && (self.address_bytes != 0 || self.data.is_empty())
    }

    /// Take a save file's contents; none for a new one
    pub fn attach(&mut self, file: &[u8]) {
        self.address_bytes = match file.len() {
            0 => 0,
            1..=512 => 1,
            513..=0x1_0000 => 2,
            _ => 3,
        };
        self.data = file.to_vec();
        self.saved = Some(self.data.clone());
    }

    /// The console restarted: no transfer going on
    pub fn deselect(&mut self) {
        self.command = None;
        self.count = 0;
        self.pending.clear();
    }

    pub fn detach(&mut self) {
        *self = Self::default();
    }

    pub fn is_attached(&self) -> bool {
        self.saved.is_some()
    }

    /// The contents, if they differ from the save file
    pub fn modified(&self) -> Option<&[u8]> {
        let saved = self.saved.as_deref()?;
        (saved != self.data.as_slice()).then_some(self.data.as_slice())
    }

    pub fn mark_saved(&mut self) {
        if self.saved.is_some() {
            self.saved = Some(self.data.clone());
        }
    }

    /// The chip deselected: the transfer is over
    fn end(&mut self) {
        match self.command.take() {
            Some(0x02 | 0x0A) => {
                if self.address_bytes == 0 && !self.pending.is_empty() {
                    self.detect();
                }
                self.status &= !WRITE_ENABLE;
            }
            Some(0xDB | 0xD8) => self.status &= !WRITE_ENABLE,
            _ => {}
        }
        self.count = 0;
    }

    /// Learn the chip's kind from the first write, then make it
    fn detect(&mut self) {
        let after_command = self.pending.len().saturating_sub(1);
        let (address_bytes, size) = match after_command {
            17 => (1, 512),
            34 => (2, 8 * 1024),
            130 => (2, 64 * 1024),
            n if n % 16 == 3 || n > 130 => (3, 512 * 1024),
            n if n % 16 == 1 => (1, 512),
            _ => (2, 64 * 1024),
        };
        self.address_bytes = address_bytes;
        self.data = vec![0xFF; size];
        let pending = std::mem::take(&mut self.pending);
        let command = pending[0];
        let Some(address) = pending.get(1..=address_bytes) else {
            return;
        };
        let mut address = address.iter().fold(0u32, |a, &b| a << 8 | u32::from(b));
        if address_bytes == 1 && command & 8 != 0 {
            address |= 0x100;
        }
        for &byte in &pending[1 + address_bytes..] {
            self.store(address, byte);
            address = address.wrapping_add(1);
        }
    }

    fn store(&mut self, address: u32, byte: u8) {
        if !self.data.is_empty() {
            let len = self.data.len();
            self.data[address as usize % len] = byte;
        }
    }

    fn load(&self, address: u32) -> u8 {
        if self.data.is_empty() {
            0xFF
        } else {
            self.data[address as usize % self.data.len()]
        }
    }

    /// A byte written to $040001A2 with AUXSPICNT `control`
    pub fn transfer(&mut self, byte: u8, control: u16) {
        if control & (control::ENABLE | control::SPI_MODE) != control::ENABLE | control::SPI_MODE {
            return;
        }
        self.output = match self.command {
            None => {
                self.start(byte);
                0xFF
            }
            Some(command) => {
                self.count += 1;
                self.byte(command, byte)
            }
        };
        if control & control::HOLD == 0 {
            self.end();
        }
    }

    fn start(&mut self, command: u8) {
        self.count = 0;
        self.address = 0;
        match command {
            0x06 => self.status |= WRITE_ENABLE,
            0x04 => self.status &= !WRITE_ENABLE,
            _ => {}
        }
        if self.address_bytes == 0 && (command == 0x02 || command == 0x0A) {
            self.pending = vec![command];
        }
        self.command = Some(command);
    }

    /// The `count`th byte after the command
    fn byte(&mut self, command: u8, byte: u8) -> u8 {
        match command {
            0x05 => self.status,
            0x01 => {
                self.status = self.status & 3 | byte & 0x0C;
                0xFF
            }
            // JEDEC ID of a FLASH chip
            0x9F => 0xFF,
            0x03 | 0x0B | 0x02 | 0x0A | 0xDB | 0xD8 => {
                if self.address_bytes == 0 {
                    if !self.pending.is_empty() {
                        self.pending.push(byte);
                    }
                    return 0xFF;
                }
                let n = self.address_bytes;
                if self.count <= n {
                    self.address = self.address << 8 | u32::from(byte);
                    if self.count == n {
                        if n == 1 && command & 8 != 0 {
                            self.address |= 0x100;
                        }
                        self.erase(command);
                    }
                    return 0xFF;
                }
                // FLASH fast read: a dummy byte after the address
                if command == 0x0B && n == 3 && self.count == n + 1 {
                    return 0xFF;
                }
                let address = self.address;
                self.address = self.address.wrapping_add(1);
                match command {
                    0x03 | 0x0B => self.load(address),
                    _ => {
                        if self.status & WRITE_ENABLE != 0 {
                            self.store(address, byte);
                        }
                        0xFF
                    }
                }
            }
            _ => 0xFF,
        }
    }

    /// FLASH erases: a page (256 bytes) or a sector (64 KB) at the address
    fn erase(&mut self, command: u8) {
        if self.address_bytes != 3 || self.status & WRITE_ENABLE == 0 {
            return;
        }
        let size = match command {
            0xDB => 0x100,
            0xD8 => 0x1_0000,
            _ => return,
        };
        let start = self.address & !(size - 1);
        for i in 0..size {
            self.store(start + i, 0xFF);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const ON: u16 = control::ENABLE | control::SPI_MODE;

    fn send(chip: &mut Backup, bytes: &[u8]) -> Vec<u8> {
        let mut out = Vec::new();
        for (i, &b) in bytes.iter().enumerate() {
            let hold = if i + 1 < bytes.len() {
                control::HOLD
            } else {
                0
            };
            chip.transfer(b, ON | hold);
            out.push(chip.output);
        }
        out
    }

    #[test]
    fn eeprom_is_found_by_its_first_write() {
        let mut chip = Backup::default();
        chip.attach(&[]);
        // Blank before anything is written
        assert_eq!(send(&mut chip, &[0x03, 0x00, 0x10, 0, 0]), [0xFF; 5]);
        send(&mut chip, &[0x06]);
        assert_eq!(send(&mut chip, &[0x05, 0])[1] & WRITE_ENABLE, WRITE_ENABLE);
        let mut write = vec![0x02, 0x01, 0x00];
        write.extend((0..32).map(|i| i as u8));
        send(&mut chip, &write);
        assert_eq!(chip.data.len(), 8 * 1024);
        assert_eq!(send(&mut chip, &[0x05, 0])[1] & WRITE_ENABLE, 0);
        assert_eq!(
            send(&mut chip, &[0x03, 0x01, 0x01, 0, 0]),
            [0xFF, 0xFF, 0xFF, 1, 2]
        );
        // Without write enable nothing changes
        send(&mut chip, &[0x02, 0x01, 0x00, 0x55]);
        assert_eq!(send(&mut chip, &[0x03, 0x01, 0x00, 0])[3], 0);
        assert_eq!(chip.modified().map(<[u8]>::len), Some(8 * 1024));
        chip.mark_saved();
        assert!(chip.modified().is_none());
    }

    #[test]
    fn flash_from_a_save_file() {
        let mut chip = Backup::default();
        chip.attach(&vec![0x11; 512 * 1024]);
        assert_eq!(send(&mut chip, &[0x0B, 0x07, 0xFF, 0xFF, 0, 0])[5], 0x11);
        send(&mut chip, &[0x06]);
        send(&mut chip, &[0xDB, 0x00, 0x01, 0x00]);
        assert_eq!(send(&mut chip, &[0x03, 0x00, 0x01, 0x80, 0])[4], 0xFF);
        assert_eq!(send(&mut chip, &[0x03, 0x00, 0x02, 0x00, 0])[4], 0x11);
    }
}

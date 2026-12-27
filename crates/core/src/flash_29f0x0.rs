//! Flash memories of the 29F010/29F040 family (AMD and compatible)
//!
//! Writes are commands: a sequence of magic bytes at magic addresses, defined
//! by JEDEC, precedes every operation. Programming can only clear bits, and
//! erasing sets a whole sector or the chip to $FF.
//!
//! Programming a byte takes microseconds and is done at once here. Erasing
//! takes longer than a second, so the caller passes the current time.
//!
//! # References
//!
//! - AMD Am29F040B and Am29F010B data sheets

use crate::serde_state::blob;
use serde::{Deserialize, Serialize};

/// Members of the family
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Model {
    /// 128 KB in sectors of 16 KB
    Am29F010,
    /// 512 KB in sectors of 64 KB
    Am29F040,
    /// Like the Am29F040, but decodes fewer address lines in commands
    Am29F040B,
}

impl Model {
    const fn size(self) -> usize {
        match self {
            Self::Am29F010 => 0x2_0000,
            _ => 0x8_0000,
        }
    }

    const fn sector_size(self) -> usize {
        self.size() / 8
    }

    const fn device_id(self) -> u8 {
        match self {
            Self::Am29F010 => 0x20,
            _ => 0xA4,
        }
    }

    /// Address lines that count in commands
    const fn command_mask(self) -> usize {
        match self {
            Self::Am29F040B => 0x7FF,
            _ => 0x7FFF,
        }
    }
}

const MANUFACTURER: u8 = 0x01;
/// Times in microseconds
const SECTOR_WINDOW: u64 = 80;
const SECTOR_ERASE: u64 = 1_000_000;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
enum State {
    /// Nothing, or the ID with `identify`
    Idle,
    Unlock1,
    Unlock2,
    Program,
    EraseUnlock1,
    EraseUnlock2,
    EraseUnlock3,
    /// More sectors can be added until the time given
    EraseWindow(u64),
    /// Until the time given
    Erasing(u64),
    /// Stopped, with the remaining time
    Suspended(u64),
    /// A bit should have been programmed from 0 to 1
    Failed(u8),
}

/// A flash memory chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Flash {
    model: Model,
    #[serde(with = "blob")]
    data: Vec<u8>,
    state: State,
    /// Reads return the IDs of the chip
    identify: bool,
    /// Sectors to erase, one bit each
    sectors: u8,
    /// Status bit that changes with every read
    toggle: bool,
    modified: bool,
}

impl Flash {
    /// Chip with the contents given, and the rest erased
    pub fn new(model: Model, contents: &[u8]) -> Self {
        let mut data = contents.to_vec();
        data.resize(model.size(), 0xFF);
        Self {
            model,
            data,
            state: State::Idle,
            identify: false,
            sectors: 0,
            toggle: false,
            modified: false,
        }
    }

    /// Replace the first bytes with those of a save file.
    pub fn load(&mut self, contents: &[u8]) {
        for (target, &byte) in self.data.iter_mut().zip(contents) {
            self.modified |= *target != byte;
            *target = byte;
        }
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// Whether the contents have changed since [`Flash::new`]
    pub fn is_modified(&self) -> bool {
        self.modified
    }

    /// The reset pin, or switching the power on
    pub fn reset(&mut self) {
        self.state = State::Idle;
        self.identify = false;
        self.sectors = 0;
    }

    /// Read without side effects.
    #[inline]
    pub fn peek(&self, addr: usize) -> u8 {
        let addr = addr & (self.model.size() - 1);
        let toggle = (self.toggle as u8) << 6;
        match self.state {
            State::EraseWindow(_) => toggle,
            State::Erasing(_) | State::Suspended(_) => toggle | 0x08,
            // The time limit is exceeded
            State::Failed(val) => !val & 0x80 | toggle | 0x20,
            _ if self.identify => match addr & 0xFF {
                0 => MANUFACTURER,
                1 => self.model.device_id(),
                // Sectors are not protected
                2 => 0,
                _ => self.data[addr],
            },
            _ => self.data[addr],
        }
    }

    /// Side effects of a read. `now` is the time in microseconds.
    #[inline]
    pub fn accessed(&mut self, now: u64) {
        if self.is_busy() {
            self.update(now);
            self.toggle = !self.toggle;
        }
    }

    fn is_busy(&self) -> bool {
        matches!(
            self.state,
            State::EraseWindow(_) | State::Erasing(_) | State::Suspended(_) | State::Failed(_)
        )
    }

    /// Finish what has ended by now.
    fn update(&mut self, now: u64) {
        if let State::EraseWindow(end) = self.state {
            if now >= end {
                let time = self.sectors.count_ones() as u64 * SECTOR_ERASE;
                self.state = State::Erasing(end + time);
            }
        }
        if let State::Erasing(end) = self.state {
            if now >= end {
                let size = self.model.sector_size();
                for (i, sector) in self.data.chunks_mut(size).enumerate() {
                    if self.sectors & 1 << i != 0 {
                        sector.fill(0xFF);
                    }
                }
                self.modified = true;
                self.sectors = 0;
                self.state = State::Idle;
            }
        }
    }

    /// Write a byte. `now` is the time in microseconds.
    pub fn write(&mut self, addr: usize, val: u8, now: u64) {
        self.update(now);
        let addr = addr & (self.model.size() - 1);
        let command = addr & self.model.command_mask();
        let first = command == 0x5555 & self.model.command_mask();
        let second = command == 0x2AAA & self.model.command_mask();
        let sector = 1 << (addr / self.model.sector_size());
        self.state = match self.state {
            State::Idle | State::Failed(_) => {
                if val == 0xF0 {
                    self.identify = false;
                    State::Idle
                } else if first && val == 0xAA {
                    State::Unlock1
                } else {
                    self.state
                }
            }
            State::Unlock1 if second && val == 0x55 => State::Unlock2,
            State::Unlock2 if first => match val {
                0x80 => State::EraseUnlock1,
                0xA0 => State::Program,
                0x90 | 0xF0 => {
                    self.identify = val == 0x90;
                    State::Idle
                }
                _ => State::Idle,
            },
            State::Program => {
                self.data[addr] &= val;
                self.modified = true;
                if self.data[addr] == val {
                    State::Idle
                } else {
                    State::Failed(val)
                }
            }
            State::EraseUnlock1 if first && val == 0xAA => State::EraseUnlock2,
            State::EraseUnlock2 if second && val == 0x55 => State::EraseUnlock3,
            State::EraseUnlock3 if first && val == 0x10 => {
                self.sectors = 0xFF;
                State::Erasing(now + 8 * SECTOR_ERASE)
            }
            State::EraseUnlock3 if val == 0x30 => {
                self.sectors = sector;
                State::EraseWindow(now + SECTOR_WINDOW)
            }
            State::EraseWindow(_) if val == 0x30 => {
                self.sectors |= sector;
                State::EraseWindow(now + SECTOR_WINDOW)
            }
            State::Erasing(end) => {
                // Erasing the whole chip cannot be suspended
                if val == 0xB0 && self.sectors != 0xFF {
                    State::Suspended(end - now)
                } else {
                    self.state
                }
            }
            State::Suspended(rest) => {
                if val == 0x30 {
                    State::Erasing(now + rest)
                } else {
                    self.state
                }
            }
            _ => State::Idle,
        };
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn command(flash: &mut Flash, val: u8, now: u64) {
        flash.write(0x5555, 0xAA, now);
        flash.write(0x2AAA, 0x55, now);
        flash.write(0x5555, val, now);
    }

    #[test]
    fn identify() {
        let mut flash = Flash::new(Model::Am29F040B, &[1, 2, 3]);
        assert_eq!(flash.peek(1), 2);
        command(&mut flash, 0x90, 0);
        assert_eq!((flash.peek(0), flash.peek(1)), (0x01, 0xA4));
        flash.write(0, 0xF0, 0);
        assert_eq!(flash.peek(1), 2);
        assert!(!flash.is_modified());
    }

    #[test]
    fn program_clears_bits() {
        let mut flash = Flash::new(Model::Am29F010, &[]);
        command(&mut flash, 0xA0, 0);
        flash.write(0x123, 0x5A, 0);
        assert_eq!(flash.peek(0x123), 0x5A);
        command(&mut flash, 0xA0, 0);
        flash.write(0x123, 0xFF, 0);
        // Failed: inverted bit 7 and the time limit
        assert_eq!(flash.peek(0x123) & 0xA0, 0x20);
        flash.write(0, 0xF0, 0);
        assert_eq!(flash.peek(0x123), 0x5A);
    }

    #[test]
    fn erase_sector() {
        let mut flash = Flash::new(Model::Am29F040, &[0; 0x8_0000]);
        command(&mut flash, 0x80, 0);
        flash.write(0x5555, 0xAA, 0);
        flash.write(0x2AAA, 0x55, 0);
        flash.write(0x1_0000, 0x30, 0);
        flash.accessed(10);
        let before = flash.peek(0x1_0000);
        flash.accessed(20);
        assert_eq!(before ^ flash.peek(0x1_0000), 0x40);
        flash.accessed(2 * SECTOR_ERASE);
        assert_eq!(flash.peek(0x1_0000), 0xFF);
        assert_eq!(flash.peek(0x1_FFFF), 0xFF);
        assert_eq!((flash.peek(0xFFFF), flash.peek(0x2_0000)), (0, 0));
    }
}

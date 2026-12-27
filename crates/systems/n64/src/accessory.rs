//! Controller accessory ("pak") slot devices.
//!
//! Every N64 controller has an expansion slot on its back. The PIF reaches it
//! with two joybus commands on the controller's channel:
//!
//! - `0x02` read 32 bytes: `[0x02, addr_hi, addr_lo|crc5]` -> `data[32], data_crc`
//! - `0x03` write 32 bytes: `[0x03, addr_hi, addr_lo|crc5, data[32]]` -> `data_crc`
//!
//! The 16-bit address is 32-byte aligned; its low 5 bits carry a CRC of the
//! address ([`address_crc`]). The controller answers every transfer with a
//! CRC-8 of the data ([`data_crc`]), inverted when no accessory answered, which
//! is how libultra detects a missing or unplugged pak.
//!
//! Each accessory decodes the 64 KB address space itself (the Controller Pak
//! uses 0x0000-0x7FFF for SRAM and 0x8000 for bank select; the Rumble Pak
//! answers 0x80 at 0x8000 and has the motor at 0xC000). New accessories are
//! added as variants of [`Accessory`].
//!
//! Behaviour follows ares (`n64/controller/gamepad`).

use emu_core::options::OptionValue;
use serde::{Deserialize, Serialize};

/// Size of one Controller Pak bank (the standard Nintendo pak has one bank).
pub const CONTROLLER_PAK_SIZE: usize = 32 * 1024;

/// CRC-5 of a pak address (polynomial 0x15), compared against the low 5 bits
/// of the address bytes. `address` must already be 32-byte aligned.
pub fn address_crc(address: u16) -> u8 {
    let mut addr = address;
    let mut crc: u8 = 0;
    for _ in 0..16 {
        let xor = if crc & 0x10 != 0 { 0x15 } else { 0x00 };
        crc <<= 1;
        if addr & 0x8000 != 0 {
            crc |= 1;
        }
        addr <<= 1;
        crc ^= xor;
        crc &= 0x1F;
    }
    crc
}

/// CRC-8 (polynomial 0x85) of a 32-byte pak data block, as computed by the
/// controller and checked by libultra (`__osContDataCrc`).
pub fn data_crc(data: &[u8]) -> u8 {
    let mut crc: u8 = 0;
    for i in 0..=32 {
        for bit in (0..8).rev() {
            let xor = if crc & 0x80 != 0 { 0x85 } else { 0x00 };
            crc <<= 1;
            if i < 32 && i < data.len() && data[i] & (1 << bit) != 0 {
                crc |= 1;
            }
            crc ^= xor;
        }
    }
    crc
}

/// A device plugged into a controller's accessory slot.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub enum Accessory {
    /// Controller Pak (memory card, 32 KB battery-backed SRAM).
    ControllerPak(ControllerPak),
    /// Rumble Pak, a motor
    RumblePak(RumblePak),
    // TODO: TransferPak (see TODO.md)
}

impl Accessory {
    /// Display name of the accessory.
    pub fn name(&self) -> &'static str {
        match self {
            Accessory::ControllerPak(_) => "Controller Pak",
            Accessory::RumblePak(_) => "Rumble Pak",
        }
    }

    /// Read `out.len()` (at most 32) bytes starting at the aligned `address`.
    pub fn read(&mut self, address: u16, out: &mut [u8]) {
        match self {
            Accessory::ControllerPak(pak) => pak.read(address, out),
            Accessory::RumblePak(pak) => pak.read(address, out),
        }
    }

    /// Write `data` (at most 32 bytes) starting at the aligned `address`.
    pub fn write(&mut self, address: u16, data: &[u8]) {
        match self {
            Accessory::ControllerPak(pak) => pak.write(address, data),
            Accessory::RumblePak(pak) => pak.write(address, data),
        }
    }
}

/// What the user plugs into a controller
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum AccessoryKind {
    ControllerPak,
    RumblePak,
}

impl OptionValue for AccessoryKind {
    fn choices() -> Vec<Self> {
        vec![Self::ControllerPak, Self::RumblePak]
    }

    fn label(self) -> String {
        match self {
            Self::ControllerPak => "Controller Pak (saves)",
            Self::RumblePak => "Rumble Pak",
        }
        .to_string()
    }
}

/// Rumble Pak: a motor that is on or off.
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct RumblePak {
    is_on: bool,
}

impl RumblePak {
    pub fn is_on(&self) -> bool {
        self.is_on
    }

    /// Games find the pak by the 0x80 at 0x8000.
    fn read(&self, address: u16, out: &mut [u8]) {
        out.fill(if address >> 12 == 8 { 0x80 } else { 0 });
    }

    fn write(&mut self, address: u16, data: &[u8]) {
        if address >> 12 == 0xC {
            self.is_on = data.last().is_some_and(|byte| byte & 1 != 0);
        }
    }
}

/// Controller Pak: 32 KB SRAM organised as 128 pages of 256 bytes.
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct ControllerPak {
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
    /// Set when the game wrote to the pak since the last [`Self::mark_saved`].
    dirty: bool,
}

impl Default for ControllerPak {
    fn default() -> Self {
        Self::formatted()
    }
}

impl ControllerPak {
    /// A freshly formatted, empty pak (what a new pak from the store holds,
    /// as written by libultra's `osPfsReFormat`).
    pub fn formatted() -> Self {
        let mut pak = Self {
            data: vec![0u8; CONTROLLER_PAK_SIZE],
            dirty: false,
        };
        pak.format();
        pak
    }

    /// Load a pak image. Accepts a 32 KB raw image (`.mpk`); anything else is
    /// rejected so a wrong file cannot be silently truncated.
    pub fn from_image(data: &[u8]) -> Result<Self, String> {
        if data.len() != CONTROLLER_PAK_SIZE {
            return Err(format!(
                "Controller Pak image must be {} bytes, got {}",
                CONTROLLER_PAK_SIZE,
                data.len()
            ));
        }
        Ok(Self {
            data: data.to_vec(),
            dirty: false,
        })
    }

    /// Raw 32 KB image.
    pub fn image(&self) -> &[u8] {
        &self.data
    }

    /// Whether the game wrote to the pak since it was loaded or last saved.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    /// Clear the dirty flag after the image was persisted.
    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    /// The contents were replaced and are not saved yet.
    pub fn mark_changed(&mut self) {
        self.dirty = true;
    }

    /// This pak takes the place of `old`: it is unsaved if that one was, or
    /// if the contents differ.
    pub fn replaces(&mut self, old: &Self) {
        self.dirty = old.dirty || self.data != old.data;
    }

    fn read(&self, address: u16, out: &mut [u8]) {
        for (i, byte) in out.iter_mut().enumerate() {
            let a = address as usize + i;
            *byte = if a < CONTROLLER_PAK_SIZE {
                self.data[a]
            } else {
                0x00
            };
        }
    }

    fn write(&mut self, address: u16, data: &[u8]) {
        // 0x8000 is the bank-select register on multi-bank paks; a standard
        // pak has only bank 0, so the write is accepted and ignored. Writes
        // above 0x7FFF (e.g. libultra's rumble probe) never reach the SRAM.
        for (i, &byte) in data.iter().enumerate() {
            let a = address as usize + i;
            if a < CONTROLLER_PAK_SIZE && self.data[a] != byte {
                self.data[a] = byte;
                self.dirty = true;
            }
        }
    }

    /// Write an empty file system: ID block (+3 backups) in page 0, inode
    /// table in page 1 and its copy in page 2, empty note table in pages 3-4.
    fn format(&mut self) {
        self.data.fill(0);
        let put16 =
            |d: &mut [u8], at: usize, v: u16| d[at..at + 2].copy_from_slice(&v.to_be_bytes());
        let put32 =
            |d: &mut [u8], at: usize, v: u32| d[at..at + 4].copy_from_slice(&v.to_be_bytes());

        // Fixed "serial number" so formatting is deterministic.
        const FIELD_A: u8 = 0x15;
        const SERIAL_HI: u32 = 0x0004_8D15;
        const SERIAL_LO: u32 = 0x0153_2C89;
        for area in [1usize, 3, 4, 6] {
            let base = area * 0x20;
            self.data[base + 0x01] = FIELD_A;
            put32(&mut self.data, base + 0x04, SERIAL_HI);
            put32(&mut self.data, base + 0x08, SERIAL_LO);
            put16(&mut self.data, base + 0x18, 0x0001); // device ID
            self.data[base + 0x1A] = 0x01; // banks
            self.data[base + 0x1B] = 0x00; // version
            let mut sum: u16 = 0;
            let mut inv: u16 = 0;
            for half in 0..14 {
                let v = u16::from_be_bytes([
                    self.data[base + half * 2],
                    self.data[base + half * 2 + 1],
                ]);
                sum = sum.wrapping_add(v);
                inv = inv.wrapping_add(!v);
            }
            put16(&mut self.data, base + 0x1C, sum);
            put16(&mut self.data, base + 0x1E, inv);
        }

        // Inode table (page 1) and backup (page 2): pages 0-4 are system
        // pages, 5-127 are free (0x0003 = empty).
        const FIRST_DATA_PAGE: usize = 5;
        for page in [1usize, 2] {
            let base = page * 0x100;
            for slot in FIRST_DATA_PAGE..128 {
                self.data[base + slot * 2 + 1] = 0x03;
            }
            let checksum = self.data[base + 2..base + 0x100]
                .iter()
                .fold(0u8, |a, &b| a.wrapping_add(b));
            self.data[base + 1] = checksum;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Direct (non-augmented) CRC-8 with polynomial 0x85: the PIF's
    /// "shift in data, then 8 zero bits" form must equal it.
    fn direct_crc8(data: &[u8]) -> u8 {
        let mut crc = 0u8;
        for &byte in data {
            for bit in (0..8).rev() {
                let fb = (crc >> 7) ^ ((byte >> bit) & 1);
                crc <<= 1;
                if fb != 0 {
                    crc ^= 0x85;
                }
            }
        }
        crc
    }

    #[test]
    fn data_crc_matches_libultra() {
        assert_eq!(data_crc(&[0u8; 32]), 0x00);
        let mut x = 0x1234_5678u32;
        for _ in 0..64 {
            let mut block = [0u8; 32];
            for b in block.iter_mut() {
                x ^= x << 13;
                x ^= x >> 17;
                x ^= x << 5;
                *b = x as u8;
            }
            assert_eq!(data_crc(&block), direct_crc8(&block));
        }
    }

    #[test]
    fn address_crc_known_values() {
        assert_eq!(address_crc(0x0000), 0x00);
        // libultra encodes the rumble probe address 0x8000 as 0x8001
        assert_eq!(address_crc(0x8000), 0x01);
        // and the rumble motor address 0xC000 as 0xC01B
        assert_eq!(address_crc(0xC000), 0x1B);
    }

    #[test]
    fn formatted_pak_has_valid_id_block() {
        let pak = ControllerPak::formatted();
        let d = pak.image();
        for area in [1usize, 3, 4, 6] {
            let base = area * 0x20;
            let mut sum: u16 = 0;
            for half in 0..14 {
                sum = sum.wrapping_add(u16::from_be_bytes([
                    d[base + half * 2],
                    d[base + half * 2 + 1],
                ]));
            }
            let stored = u16::from_be_bytes([d[base + 0x1C], d[base + 0x1D]]);
            let inv = u16::from_be_bytes([d[base + 0x1E], d[base + 0x1F]]);
            assert_eq!(stored, sum);
            assert_eq!(inv, 0xFFF2u16.wrapping_sub(sum));
        }
        // inode checksum: 123 free pages * 3
        assert_eq!(d[0x101], (123u32 * 3) as u8);
        assert_eq!(d[0x201], d[0x101]);
        assert!(!pak.is_dirty());
    }

    #[test]
    fn writes_above_sram_are_ignored() {
        let mut pak = ControllerPak::formatted();
        let before = pak.image().to_vec();
        pak.write(0x8000, &[0xFE; 32]);
        assert_eq!(pak.image(), &before[..]);
        let mut out = [0xAA; 32];
        pak.read(0x8000, &mut out);
        assert_eq!(out, [0u8; 32]);
        pak.write(0x0300, &[1; 32]);
        assert!(pak.is_dirty());
    }
}

//! Cartridge FlashRAM (128 KiB, Macronix MX29L1101 / Matsushita MN63F81).
//!
//! The chip sits on PI domain 2 at 0x0800_0000. Software talks to it with
//! 32-bit commands written to the command register at 0x0801_0000 (two
//! halfword bus cycles), reads the status register or silicon ID in the
//! corresponding modes, fills a 128-byte page buffer by PI DMA in
//! "load page" mode and programs it with a separate command. Reads in array
//! mode return the stored data. Erase and program take time, during which
//! the status register reports busy.
//!
//! References:
//! - n64brew wiki: "Flash RAM"
//! - Macronix MX29L1100 data sheet
//! - ares N64 core, `n64/cartridge/flash.cpp` (ISC licence): command set,
//!   status stale-read quirk and timings.

use serde::{Deserialize, Serialize};

/// FlashRAM size in bytes.
pub const FLASH_SIZE: usize = 128 * 1024;

/// Chip model (identifies the silicon ID and timing).
#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
pub struct FlashModel {
    pub manufacturer: u16,
    pub device: u16,
    /// Erase of a 16 KiB sector, in PClocks.
    pub sector_erase: u32,
    pub chip_erase: u32,
    pub program: u32,
}

/// 1 ms in PClocks (93.75 MHz).
const MS: u32 = 93_750;

/// MX29L1101 (the most common chip; ares default).
pub const MX29L1101: FlashModel = FlashModel {
    manufacturer: 0x00C2,
    device: 0x001D,
    sector_erase: 85 * MS,
    chip_erase: 85 * MS,
    program: 3 * MS + MS / 2,
};

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum Mode {
    ReadArray,
    Status,
    SiliconId,
    LoadPage,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq, Serialize, Deserialize)]
enum EraseSetup {
    None,
    Chip,
    Sector,
}

// Status register bits.
const ST_WSM_READY: u8 = 1 << 7;
const ST_ERASE_BUSY: u8 = 1 << 1;
const ST_PROGRAM_BUSY: u8 = 1 << 0;

/// FlashRAM chip state and contents.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct FlashRam {
    #[serde(with = "emu_core::serde_state::blob")]
    data: Vec<u8>,
    /// The game changed the contents since they were last saved.
    dirty: bool,
    model: FlashModel,
    mode: Mode,
    status: u8,
    erase_setup: EraseSetup,
    erase_sector: u32,
    /// Remaining PClocks of an erase/program operation.
    busy: u32,
    #[serde(with = "emu_core::serde_state::big_array")]
    page: [u8; 128],
    offset: u32,
    burst: u32,
    cmd_high: Option<u16>,
    open_bus: bool,
    status_stale: bool,
    status_stale_value: u16,
    pending_d2: bool,
}

impl FlashRam {
    /// A chip holding `data`.
    pub fn new(model: FlashModel, data: Vec<u8>) -> Self {
        debug_assert_eq!(data.len(), FLASH_SIZE);
        let mut f = Self {
            data,
            dirty: false,
            model,
            mode: Mode::ReadArray,
            status: 0,
            erase_setup: EraseSetup::None,
            erase_sector: 0,
            busy: 0,
            page: [0xFF; 128],
            offset: 0,
            burst: 0,
            cmd_high: None,
            open_bus: false,
            status_stale: false,
            status_stale_value: 0,
            pending_d2: false,
        };
        f.power();
        f
    }

    /// A blank chip.
    pub fn blank(model: FlashModel) -> Self {
        Self::new(model, vec![0xFF; FLASH_SIZE])
    }

    pub fn data(&self) -> &[u8] {
        &self.data
    }

    /// The game changed the contents since they were last saved.
    pub fn is_dirty(&self) -> bool {
        self.dirty
    }

    pub fn mark_saved(&mut self) {
        self.dirty = false;
    }

    /// The contents were replaced and are not saved yet.
    pub fn mark_changed(&mut self) {
        self.dirty = true;
    }

    fn macronix(&self) -> bool {
        self.model.manufacturer == 0x00C2
    }

    /// Power-on state (contents are kept).
    pub fn power(&mut self) {
        self.mode = Mode::ReadArray;
        self.status = ST_WSM_READY;
        if self.macronix() {
            self.status |= 0b1100; // erase/program OK
        }
        self.erase_setup = EraseSetup::None;
        self.erase_sector = 0;
        self.busy = 0;
        self.page = [0xFF; 128];
        self.offset = 0;
        self.burst = 0;
        self.cmd_high = None;
        self.open_bus = false;
        self.status_stale = false;
        self.status_stale_value = 0;
        self.pending_d2 = false;
    }

    /// PI address cycle. `address` is the physical PBUS address.
    pub fn pi_address(&mut self, address: u32) -> bool {
        if !(0x0800_0000..=0x0FFF_FFFF).contains(&address) {
            return false;
        }
        self.offset = address - 0x0800_0000;
        self.cmd_high = None;
        self.burst = 0;
        true
    }

    fn silicon_half(&self, index: u32) -> u16 {
        let id = [0x1111, 0x8001, self.model.manufacturer, self.model.device];
        id[(index & 3) as usize]
    }

    pub fn pi_read_half(&mut self) -> Option<u16> {
        if self.open_bus {
            return None;
        }
        let data = match self.mode {
            Mode::Status => {
                if self.offset & 0x2_0000 != 0 {
                    self.open_bus = true;
                    return None;
                }
                let d = if self.status_stale {
                    self.status_stale = false;
                    self.status_stale_value
                } else {
                    self.status as u16
                };
                self.status_stale_value = d;
                self.offset += 2;
                self.burst += 1;
                return Some(d);
            }
            Mode::SiliconId => {
                let d = self.silicon_half(self.burst);
                self.offset += 2;
                self.burst += 1;
                d
            }
            Mode::LoadPage => {
                let i = (self.offset & 0x7E) as usize;
                self.offset += 2;
                u16::from_be_bytes([self.page[i], self.page[i + 1]])
            }
            Mode::ReadArray => {
                let o = (self.offset & 0x1_FFFE) as usize;
                self.offset = (self.offset & !0x1_FFFF) | ((self.offset + 2) & 0x1_FFFF);
                u16::from_be_bytes([self.data[o], self.data[o + 1]])
            }
        };
        self.status_stale_value = data;
        Some(data)
    }

    pub fn pi_write_half(&mut self, data: u16) {
        let offset = self.offset & !1;
        self.offset += 2;
        if offset == 0x1_0000 || offset == 0x1_0002 {
            match self.cmd_high.take() {
                None => self.cmd_high = Some(data),
                Some(hi) => self.command((hi as u32) << 16 | data as u32),
            }
            return;
        }
        match self.mode {
            Mode::Status => {
                if self.macronix() && offset == 0 && data == 0 {
                    self.status |= 0b1100;
                }
            }
            Mode::LoadPage => {
                let i = (offset & 0x7E) as usize;
                self.page[i] = (data >> 8) as u8;
                self.page[i + 1] = data as u8;
            }
            _ => {}
        }
    }

    fn command(&mut self, data: u32) {
        let cmd = (data >> 24) as u8;
        self.open_bus = false;
        if self.busy > 0 {
            return;
        }
        // Macronix chips need the status command twice in a row.
        if self.macronix() && cmd == 0xD2 && !self.pending_d2 {
            self.pending_d2 = true;
            return;
        }
        self.pending_d2 = false;
        match cmd {
            0x3C => self.erase_setup = EraseSetup::Chip,
            0x4B => {
                self.erase_setup = EraseSetup::Sector;
                self.erase_sector = (data & 0x3FF) >> 7;
            }
            0x78 => {
                let duration = match self.erase_setup {
                    EraseSetup::None => return,
                    EraseSetup::Chip => {
                        self.data.fill(0xFF);
                        self.model.chip_erase
                    }
                    EraseSetup::Sector => {
                        let base = (self.erase_sector as usize) << 14;
                        self.data[base..base + 0x4000].fill(0xFF);
                        self.model.sector_erase
                    }
                };
                self.dirty = true;
                self.erase_setup = EraseSetup::None;
                self.start_busy(ST_ERASE_BUSY, duration);
            }
            0xA5 => {
                let base = ((data & 0x3FF) as usize) << 7;
                for i in 0..128 {
                    self.data[base + i] &= self.page[i];
                }
                self.dirty = true;
                self.page = [0xFF; 128];
                self.start_busy(ST_PROGRAM_BUSY, self.model.program);
            }
            0xB4 => self.mode = Mode::LoadPage,
            0xD2 => {
                self.mode = Mode::Status;
                self.status_stale = self.macronix();
            }
            0xE1 => self.mode = Mode::SiliconId,
            0xF0 => self.mode = Mode::ReadArray,
            _ => {}
        }
    }

    fn start_busy(&mut self, bit: u8, duration: u32) {
        self.mode = Mode::Status;
        self.status = (self.status & !ST_WSM_READY) | bit;
        self.status_stale = self.macronix();
        self.busy = duration.max(1);
    }

    /// Advance time for erase/program operations.
    pub fn tick(&mut self, pclocks: u32) {
        if self.busy > 0 {
            if pclocks >= self.busy {
                self.busy = 0;
                self.status = (self.status | ST_WSM_READY) & !(ST_ERASE_BUSY | ST_PROGRAM_BUSY);
            } else {
                self.busy -= pclocks;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn cmd(f: &mut FlashRam, c: u32) {
        f.pi_address(0x0801_0000);
        f.pi_write_half((c >> 16) as u16);
        f.pi_write_half(c as u16);
    }

    #[test]
    fn silicon_id() {
        let mut f = FlashRam::blank(MX29L1101);
        cmd(&mut f, 0xE100_0000);
        f.pi_address(0x0800_0000);
        let id: Vec<u16> = (0..4).map(|_| f.pi_read_half().unwrap()).collect();
        assert_eq!(id, vec![0x1111, 0x8001, 0x00C2, 0x001D]);
    }

    #[test]
    fn program_page_and_read_back() {
        let mut f = FlashRam::blank(MX29L1101);
        cmd(&mut f, 0xB400_0000);
        f.pi_address(0x0800_0000);
        for i in 0..64u16 {
            f.pi_write_half(i);
        }
        cmd(&mut f, 0xA500_0002); // page 2
        f.tick(10 * MS);
        cmd(&mut f, 0xF000_0000);
        f.pi_address(0x0800_0100);
        assert_eq!(f.pi_read_half(), Some(0));
        assert_eq!(f.pi_read_half(), Some(1));
        assert_eq!(f.data[0x100 + 127], 63);
    }

    #[test]
    fn sector_erase_sets_busy_then_ready() {
        let mut f = FlashRam::blank(MX29L1101);
        f.data[0x4000] = 0;
        cmd(&mut f, 0x4B00_0080); // sector 1
        cmd(&mut f, 0x7800_0000);
        assert_eq!(f.data[0x4000], 0xFF);
        f.pi_address(0x0800_0000);
        let _stale = f.pi_read_half();
        assert_eq!(
            f.pi_read_half().unwrap() as u8 & ST_ERASE_BUSY,
            ST_ERASE_BUSY
        );
        f.tick(100 * MS);
        f.pi_address(0x0800_0000);
        assert_eq!(f.pi_read_half().unwrap() as u8 & ST_WSM_READY, ST_WSM_READY);
    }
}

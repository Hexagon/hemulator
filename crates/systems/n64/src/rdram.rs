//! RDRAM Interface (RI) and RDRAM chip register model.
//!
//! The N64 main memory is made of Rambus RDRAM chips (two 2 MiB chips on a
//! stock console, four with the Expansion Pak) behind the RDRAM Interface.
//! After a cold reset the chips are unconfigured: every chip has device ID 0,
//! is disabled, and the RI does not talk to them until it has been calibrated
//! and `RI_SELECT` enables RX/TX. Boot code (Nintendo's IPL3 and libdragon's
//! open source IPL3) then walks the chips through the RDRAM register space at
//! `0x03F0_0000`, assigns each a device ID (which selects its address range),
//! and calibrates the output current until reads become reliable.
//!
//! This module models that procedure so any boot code that sizes memory by
//! probing the chips gets the same answer as on hardware. Once every chip is
//! mapped at its natural address with enough current, [`RdramInterface::is_identity`]
//! is true and the bus can use the flat RDRAM array directly.
//!
//! References: n64brew wiki "RDRAM" / "RDRAM Interface", Rambus RDRAM datasheets.

use serde::{Deserialize, Serialize};

/// Size of one RDRAM chip (2 MiB).
pub const CHIP_SIZE: usize = 2 * 1024 * 1024;

/// RI register indices (word offsets in 0x0470_0000).
const RI_MODE: u32 = 0;
const RI_CONFIG: u32 = 1;
const RI_CURRENT_LOAD: u32 = 2;
const RI_SELECT: u32 = 3;
const RI_REFRESH: u32 = 4;
const RI_LATENCY: u32 = 5;
const RI_ERROR: u32 = 6;
const RI_BANK_STATUS: u32 = 7;

/// Value of RI_SELECT that enables RX and TX to the chips.
const RI_SELECT_RX_TX: u32 = 0x14;

#[derive(Clone, Default, Serialize, Deserialize)]
struct Chip {
    enable: bool,
    auto_current: bool,
    device_id: u16,
    write_delay: u32,
    /// Current control value currently in effect.
    cci: u8,
    /// Current value measured by the chip in auto-calibration mode.
    cc_internal: u8,
    /// Below this current reads return nothing.
    cc_low: u8,
    /// At or above this current reads are fully reliable.
    cc_high: u8,
    device_type: u32,
    device_id_reg: u32,
    delay: u32,
    mode: u32,
    refresh_interval: u32,
    refresh_row: u32,
    ras_interval: u32,
    min_interval: u32,
    address_select: u32,
    manufacturer: u32,
    row: u32,
}

/// RDRAM Interface plus the register files of the RDRAM chips.
#[derive(Clone, Serialize, Deserialize)]
pub struct RdramInterface {
    // RI registers
    mode: u32,
    config: u32,
    current_loaded: bool,
    select: u32,
    refresh: u32,
    latency: u32,
    error: u32,
    bank_status: u32,
    chips: Vec<Chip>,
    /// True when all chips are enabled, mapped at their natural address and
    /// calibrated: RDRAM then behaves as one flat array.
    identity: bool,
}

impl RdramInterface {
    /// Create the interface for `ram_size` bytes of RDRAM, in power-on state.
    pub fn new(ram_size: usize) -> Self {
        let mut ri = Self {
            mode: 0,
            config: 0,
            current_loaded: false,
            select: 0,
            refresh: 0,
            latency: 0,
            error: 0,
            bank_status: 0,
            chips: Vec::new(),
            identity: false,
        };
        ri.power_on(ram_size);
        ri
    }

    /// Whether a loaded state is for `ram_size` bytes of RDRAM.
    pub fn is_consistent(&self, ram_size: usize) -> bool {
        self.chips.len() == (ram_size / CHIP_SIZE).max(1)
    }

    /// Cold reset: RI unconfigured, chips unconfigured.
    pub fn power_on(&mut self, ram_size: usize) {
        let count = (ram_size / CHIP_SIZE).max(1);
        self.mode = 0;
        self.config = 0;
        self.current_loaded = false;
        self.select = 0;
        self.refresh = 0;
        self.latency = 0;
        self.error = 0;
        self.bank_status = 0;
        self.chips = (0..count)
            .map(|n| Chip {
                // 2 MiB, 9 row bits, 1 bank bit, 11 column bits, 9th bit present
                device_type: 0xB419_0010,
                manufacturer: 0x0000_0500, // NEC
                delay: 0x0000_0023,
                write_delay: 4,
                // Deterministic per-chip calibration window (hardware varies a little
                // from chip to chip; boot code searches for the working range).
                cc_low: 8 + (n as u8 & 3),
                cc_high: 14 + ((n as u8 + 1) & 3),
                ..Default::default()
            })
            .collect();
        self.identity = false;
    }

    /// State left behind by a completed boot (used by tests that start
    /// directly in game code).
    #[cfg(test)]
    pub fn configure_as_booted(&mut self) {
        self.mode = 0x0E;
        self.config = 0x40;
        self.current_loaded = true;
        self.select = RI_SELECT_RX_TX;
        self.refresh = 0x0006_3634;
        for (n, chip) in self.chips.iter_mut().enumerate() {
            chip.enable = true;
            chip.device_id = (n * 2) as u16;
            chip.device_id_reg = encode_device_id(chip.device_id);
            chip.cci = 0x3F;
            chip.mode = 0x4000_0000 | (1 << 25);
        }
        self.update_mapping();
    }

    /// True when RDRAM can be accessed as a flat array.
    #[inline(always)]
    pub fn is_identity(&self) -> bool {
        self.identity
    }

    /// RI is calibrated and talking to the chips.
    fn active(&self) -> bool {
        self.current_loaded && self.select == RI_SELECT_RX_TX
    }

    // ------------------------------------------------------------------
    // RI registers (0x0470_0000)
    // ------------------------------------------------------------------

    pub fn read_ri(&self, offset: u32) -> u32 {
        match (offset & 0x1F) >> 2 {
            RI_MODE => self.mode,
            RI_CONFIG => self.config,
            // Write-only; an unintended read returns a mix of internal bits.
            RI_CURRENT_LOAD => (self.error & 1) | 0b110 | (self.mode & 0x8) | (self.select & 0x10),
            RI_SELECT => self.select,
            RI_REFRESH => self.refresh,
            RI_LATENCY => self.latency,
            RI_ERROR => self.error,
            RI_BANK_STATUS => self.bank_status,
            _ => 0,
        }
    }

    pub fn write_ri(&mut self, offset: u32, val: u32) {
        match (offset & 0x1F) >> 2 {
            RI_MODE => self.mode = val & 0xF,
            RI_CONFIG => self.config = val & 0x7F,
            RI_CURRENT_LOAD => self.current_loaded = true,
            RI_SELECT => self.select = val & 0x3F,
            RI_REFRESH => self.refresh = val & 0x7F_FFFF,
            RI_LATENCY => self.latency = val & 0xF,
            RI_ERROR => self.error = 0,
            RI_BANK_STATUS => self.bank_status = 0xFF,
            _ => {}
        }
        self.update_mapping();
    }

    // ------------------------------------------------------------------
    // RDRAM chip registers (0x03F0_0000 - 0x03FF_FFFF)
    // ------------------------------------------------------------------

    /// Read an RDRAM register word. `upper_select` is MI's RDRAM register
    /// select mode: without it, odd register words read as 0.
    pub fn read_reg(&self, phys_addr: u32, upper_select: bool) -> u32 {
        let broadcast = (phys_addr >> 19) & 1 != 0;
        let select = (phys_addr >> 10) & 0x1FF;
        let offset = phys_addr & 0x3FF;
        if broadcast || !self.active() {
            return 0;
        }
        if !upper_select && (phys_addr & 4) != 0 {
            return 0;
        }
        let Some(idx) = self.select_chip(select) else {
            return 0;
        };
        let chip = &self.chips[idx];
        if offset >= 0x200 {
            return chip.row;
        }
        if !chip.enable {
            return 0;
        }
        match (offset >> 2) & 0xF {
            0 => chip.device_type,
            1 => chip.device_id_reg,
            2 => chip.delay | (3 << 24) | (3 << 16) | (2 << 8) | 3,
            3 => {
                let cci = if chip.auto_current {
                    chip.cc_internal
                } else {
                    decode_cci(chip.mode)
                };
                ((chip.mode & !0x00C0_C0C0) | encode_cci(cci)) ^ 0xC0C0_C0C0
            }
            4 => chip.refresh_interval,
            5 => chip.refresh_row,
            6 => chip.ras_interval,
            7 => chip.min_interval,
            8 => chip.address_select,
            9 => chip.manufacturer,
            _ => 0,
        }
    }

    /// Write an RDRAM register word. `repeat_len` is the MI repeat-mode
    /// length in bytes when the write was issued in repeat mode.
    pub fn write_reg(&mut self, phys_addr: u32, val: u32, repeat_len: Option<u32>) {
        if !self.active() {
            return;
        }
        let broadcast = (phys_addr >> 19) & 1 != 0;
        let select = (phys_addr >> 10) & 0x1FF;
        let offset = phys_addr & 0x3FF;

        let targets: Vec<usize> = if broadcast {
            (0..self.chips.len()).collect()
        } else {
            self.select_chip(select).into_iter().collect()
        };

        for idx in targets {
            let chip = &mut self.chips[idx];
            if offset >= 0x200 {
                chip.row = val;
                continue;
            }
            let index = (offset >> 2) & 0xF;
            if index >= 10 {
                continue;
            }
            let mut data = val;
            // Until the write delay is programmed to 1, the chip samples the
            // bus late and only a repeated (16-byte) write lands, with the
            // halfwords swapped.
            if chip.write_delay != 1 {
                match repeat_len {
                    Some(len) if len >= 16 => data = data.rotate_left(16),
                    _ => continue,
                }
            }
            match index {
                1 => {
                    chip.device_id_reg = data;
                    chip.device_id = decode_device_id(data);
                }
                2 => {
                    chip.delay = data & 0x3838_1838;
                    chip.write_delay = (chip.delay >> 3) & 7;
                }
                3 => {
                    chip.mode = data;
                    chip.enable = data & (1 << 25) != 0;
                    chip.auto_current = data & (1 << 31) != 0;
                    chip.cci = decode_cci(data);
                    if chip.auto_current {
                        chip.cc_internal = chip.cci;
                    }
                }
                4 => chip.refresh_interval = data,
                5 => chip.refresh_row = data,
                6 => chip.ras_interval = data,
                7 => chip.min_interval = data,
                8 => chip.address_select = data,
                _ => {} // 0 (device type) and 9 (manufacturer) are read-only
            }
        }
        self.update_mapping();
    }

    /// Find the chip answering to `select`. Disabled chips only listen while
    /// they are the first unconfigured chip in the daisy chain.
    fn select_chip(&self, select: u32) -> Option<usize> {
        if !self.active() {
            return None;
        }
        let mut seen_disabled = false;
        for (i, chip) in self.chips.iter().enumerate() {
            let matches = (chip.device_id as u32 & !1) == (select & !1);
            if chip.enable {
                if matches {
                    return Some(i);
                }
            } else if !seen_disabled {
                seen_disabled = true;
                if matches {
                    return Some(i);
                }
            }
        }
        None
    }

    fn update_mapping(&mut self) {
        let active = self.active();
        self.identity = active
            && self
                .chips
                .iter()
                .enumerate()
                .all(|(n, c)| c.enable && c.device_id as usize == n * 2 && c.cci >= c.cc_high);
    }

    // ------------------------------------------------------------------
    // Memory mapping (slow path while not identity mapped)
    // ------------------------------------------------------------------

    /// Translate a physical RDRAM address to an offset in the RAM array,
    /// following the chips' device IDs. `None` means no chip answers.
    pub fn translate(&self, phys_addr: u32) -> Option<usize> {
        if !self.active() {
            return None;
        }
        for (n, chip) in self.chips.iter().enumerate() {
            if !chip.enable {
                continue;
            }
            if (chip.device_id as u32 >> 1) != (phys_addr >> 21) {
                continue;
            }
            return Some(n * CHIP_SIZE + (phys_addr as usize & (CHIP_SIZE - 1)));
        }
        None
    }

    /// Apply read degradation for a chip whose output current is too low:
    /// each set bit survives with a probability that grows with the current.
    /// Deterministic (hash of address and bit) so runs are reproducible.
    pub fn degrade(&self, ram_offset: usize, value: u32) -> u32 {
        let chip = &self.chips[ram_offset / CHIP_SIZE];
        if chip.cci >= chip.cc_high {
            return value;
        }
        if chip.cci <= chip.cc_low {
            return 0;
        }
        let span = (chip.cc_high - chip.cc_low) as u32;
        let progress = (chip.cci - chip.cc_low) as u32 * 256 / span;
        let mut out = 0;
        for bit in 0..32 {
            if value & (1 << bit) == 0 {
                continue;
            }
            let h = (ram_offset as u32 ^ (bit << 24) ^ chip.cci as u32)
                .wrapping_mul(0x9E37_79B1)
                .rotate_right(13)
                .wrapping_mul(0x85EB_CA6B);
            if (h >> 24) < progress {
                out |= 1 << bit;
            }
        }
        out
    }
}

/// Device ID register layout: ID bits are scattered over the register.
fn decode_device_id(value: u32) -> u16 {
    ((value >> 26) & 0x3F) as u16
        | (((value >> 23) & 1) << 6) as u16
        | (((value >> 8) & 0xFF) << 7) as u16
        | (((value >> 7) & 1) << 15) as u16
}

#[cfg(test)]
fn encode_device_id(id: u16) -> u32 {
    let id = id as u32;
    ((id & 0x3F) << 26) | (((id >> 6) & 1) << 23) | (((id >> 7) & 0xFF) << 8) | ((id >> 15) << 7)
}

/// Current control value bits in the mode register (stored inverted).
fn decode_cci(mode: u32) -> u8 {
    let bit = |n: u32| ((mode >> n) & 1) as u8;
    let cci = bit(6) | bit(14) << 1 | bit(22) << 2 | bit(7) << 3 | bit(15) << 4 | bit(23) << 5;
    cci ^ 0x3F
}

fn encode_cci(cci: u8) -> u32 {
    let c = (cci ^ 0x3F) as u32;
    (c & 1) << 6
        | ((c >> 1) & 1) << 14
        | ((c >> 2) & 1) << 22
        | ((c >> 3) & 1) << 7
        | ((c >> 4) & 1) << 15
        | ((c >> 5) & 1) << 23
}

#[cfg(test)]
mod tests {
    use super::*;

    const REGS: u32 = 0x03F0_0000;
    const BROADCAST: u32 = 0x03F8_0000;

    fn reg(chip: u32, index: u32) -> u32 {
        REGS + (chip << 10) + index * 4
    }

    fn init_ri(ri: &mut RdramInterface) {
        ri.write_ri(0x04, 0x40);
        ri.write_ri(0x08, 0);
        ri.write_ri(0x0C, 0x14);
    }

    #[test]
    fn power_on_is_not_mapped() {
        let ri = RdramInterface::new(4 * 1024 * 1024);
        assert!(!ri.is_identity());
        assert_eq!(ri.translate(0), None);
    }

    #[test]
    fn device_id_round_trip() {
        for id in [0u16, 2, 4, 6, 509, 511] {
            assert_eq!(decode_device_id(encode_device_id(id)), id);
        }
    }

    #[test]
    fn cci_round_trip() {
        for c in 0..64u8 {
            assert_eq!(decode_cci(encode_cci(c)), c);
        }
    }

    #[test]
    fn writes_need_repeat_mode_until_delay_is_set() {
        let mut ri = RdramInterface::new(4 * 1024 * 1024);
        init_ri(&mut ri);
        // Plain write ignored (write delay is 4 after reset)
        ri.write_reg(BROADCAST + 4, encode_device_id(511), None);
        assert_eq!(ri.chips[0].device_id, 0);
        // Program delay with a 16-byte repeated write. IPL3 writes
        // 0x18082838; the chip sees the halfwords swapped (WriteDelay=1).
        ri.write_reg(BROADCAST + 8, 0x1808_2838, Some(16));
        assert_eq!(ri.chips[0].write_delay, 1);
        ri.write_reg(BROADCAST + 4, encode_device_id(511), None);
        assert_eq!(ri.chips[0].device_id, 511);
        assert_eq!(ri.chips[1].device_id, 511);
    }

    #[test]
    fn daisy_chain_configuration_maps_memory() {
        let mut ri = RdramInterface::new(4 * 1024 * 1024);
        init_ri(&mut ri);
        ri.write_reg(BROADCAST + 8, 0x1808_2838, Some(16));
        ri.write_reg(BROADCAST + 4, encode_device_id(511), None);
        let mut found = 0;
        for chip_id in [0u32, 2, 4] {
            // Only the first still-unconfigured chip catches this
            ri.write_reg(reg(511, 1), encode_device_id(chip_id as u16), None);
            // Enable with full current (cci = 63 -> raw bits 0)
            ri.write_reg(reg(chip_id, 3), (1 << 25) | (1 << 30), None);
            let mode = ri.read_reg(reg(chip_id, 3), true);
            if mode & (1 << 1) == 0 && ri.read_reg(reg(chip_id, 3), true) == 0 {
                break;
            }
            if ri.translate(chip_id << 20).is_none() {
                break;
            }
            found += 1;
        }
        assert_eq!(found, 2);
        assert!(ri.is_identity());
        assert_eq!(ri.translate(0x0020_0010), Some(CHIP_SIZE + 0x10));
    }

    #[test]
    fn low_current_degrades_reads() {
        let mut ri = RdramInterface::new(4 * 1024 * 1024);
        ri.configure_as_booted();
        assert_eq!(ri.degrade(0, 0xFFFF_FFFF), 0xFFFF_FFFF);
        ri.chips[0].cci = 0;
        assert_eq!(ri.degrade(0, 0xFFFF_FFFF), 0);
    }
}

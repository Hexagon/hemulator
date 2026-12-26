//! Peripheral Interface (PI): the RCP's bridge to the cartridge bus.
//!
//! The PI drives a 16-bit multiplexed parallel bus ("PBUS") shared by the
//! cartridge ROM, cartridge SRAM/FlashRAM, the IS-Viewer debug window and
//! (on development hardware) the 64DD. It offers:
//!
//! - CPU access: 32-bit reads/writes are split into two 16-bit bus cycles.
//!   Writes are posted (the PI is "IO busy" for a while) and the last value
//!   on the bus is kept in a latch that is returned by reads while busy or
//!   from addresses no device answers (open bus).
//! - DMA in both directions with the hardware's quirks: lengths are rounded
//!   to halfwords, RDRAM-bound transfers are done in 128-byte blocks with
//!   special handling of misaligned first blocks, and the address registers
//!   advance while transferring.
//! - BSD domain timing registers which define the transfer duration.
//!
//! The PI does not own the devices. They are reached through [`PiHost`],
//! which the system bus implements.
//!
//! References:
//! - n64brew wiki: "Peripheral Interface"
//! - ares N64 core, `n64/pi` (ISC licence): DMA block algorithm, register
//!   behaviour and transfer timing, verified by n64-systemtest
//!   (`cart_memory`, `cart-writing` tests).

use serde::{Deserialize, Serialize};

/// Devices on the PI bus and RDRAM, as seen by the PI.
pub trait PiHost {
    /// Put `address` on the bus. Returns true if a device claimed it; the
    /// device then auto-increments with each half transferred.
    fn pi_address(&mut self, address: u32) -> bool;
    /// Read the next halfword from the selected device (`None`: open bus).
    fn pi_read_half(&mut self) -> Option<u16>;
    /// Write the next halfword to the selected device. Returns true if the
    /// device completes the write immediately (no IO busy period).
    fn pi_write_half(&mut self, data: u16) -> bool;
    /// RDRAM access for DMA.
    fn rdram_read_byte(&self, address: u32) -> u8;
    fn rdram_write_byte(&mut self, address: u32, data: u8);
}

/// BSD domain timing.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct Bsd {
    pub latency: u8,
    pub pulse_width: u8,
    pub page_size: u8,
    pub release: u8,
}

/// PClocks the PI stays "IO busy" after a CPU write (ares: 400 half-PClocks).
const IO_WRITE_BUSY_PCLOCKS: u32 = 200;

/// Peripheral Interface state.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub struct PeripheralInterface {
    pub dram_address: u32,
    pub pbus_address: u32,
    pub read_length: u32,
    pub write_length: u32,
    pub dma_busy: bool,
    pub io_busy: bool,
    pub error: bool,
    pub interrupt: bool,
    pub bus_latch: u32,
    pub bsd1: Bsd,
    pub bsd2: Bsd,
    /// Remaining PClocks of the running DMA.
    dma_remaining: u32,
    /// Remaining PClocks of the posted CPU write.
    io_remaining: u32,
    /// The device selected by the last bus address cycle.
    device_selected: bool,
}

impl PeripheralInterface {
    pub fn new() -> Self {
        Self::default()
    }

    fn bsd_for(&self, address: u32) -> Bsd {
        match address >> 24 {
            0x05 | 0x08..=0x0F => self.bsd2,
            _ => self.bsd1,
        }
    }

    fn bus_address(&mut self, address: u32, host: &mut dyn PiHost) {
        let address = address & !1;
        self.bus_latch = (address & 0xFFFF) << 16 | (address & 0xFFFF);
        self.device_selected = host.pi_address(address);
    }

    fn bus_read_half(&mut self, host: &mut dyn PiHost) -> u16 {
        if self.device_selected {
            if let Some(d) = host.pi_read_half() {
                self.bus_latch = (d as u32) << 16 | d as u32;
            }
        }
        self.bus_latch as u16
    }

    /// Returns true if the device finished the write immediately.
    fn bus_write_half(&mut self, data: u16, host: &mut dyn PiHost) -> bool {
        if !self.io_busy {
            self.bus_latch = (data as u32) << 16 | data as u32;
        }
        self.device_selected && host.pi_write_half(data)
    }

    // ------------------------------------------------------------------
    // Registers (0x0460_0000..)
    // ------------------------------------------------------------------

    pub fn read_reg(&self, address: u32) -> u32 {
        match (address & 0x3F) >> 2 {
            0 => self.dram_address,
            1 => self.pbus_address,
            2 => self.read_length,
            3 => self.write_length,
            4 => {
                self.dma_busy as u32
                    | (self.io_busy as u32) << 1
                    | (self.error as u32) << 2
                    | (self.interrupt as u32) << 3
            }
            5 => self.bsd1.latency as u32,
            6 => self.bsd1.pulse_width as u32,
            7 => self.bsd1.page_size as u32,
            8 => self.bsd1.release as u32,
            9 => self.bsd2.latency as u32,
            10 => self.bsd2.pulse_width as u32,
            11 => self.bsd2.page_size as u32,
            12 => self.bsd2.release as u32,
            13 | 14 => self.bus_latch,
            _ => 0,
        }
    }

    /// Register write. Returns `Some(level)` when the PI interrupt line
    /// changes (`false` = acknowledged).
    pub fn write_reg(&mut self, address: u32, data: u32, host: &mut dyn PiHost) -> Option<bool> {
        let reg = (address & 0x3F) >> 2;
        // Only PI_STATUS can be written while the PI is busy.
        if reg != 4 && (self.dma_busy || self.io_busy) {
            self.error = true;
            return None;
        }
        match reg {
            0 => self.dram_address = data & 0x00FF_FFFE,
            1 => self.pbus_address = data & !1,
            2 => {
                self.read_length = data & 0x00FF_FFFF;
                self.dma_busy = true;
                self.dma_remaining = self.dma_duration(true).max(1);
                self.dma_read(host);
            }
            3 => {
                self.write_length = data & 0x00FF_FFFF;
                self.dma_busy = true;
                self.dma_remaining = self.dma_duration(false).max(1);
                self.dma_write(host);
            }
            4 => {
                if data & 1 != 0 {
                    self.dma_busy = false;
                    self.error = false;
                    self.dma_remaining = 0;
                }
                if data & 2 != 0 {
                    self.interrupt = false;
                    return Some(false);
                }
            }
            5 => self.bsd1.latency = data as u8,
            6 => self.bsd1.pulse_width = data as u8,
            7 => self.bsd1.page_size = (data & 0xF) as u8,
            8 => self.bsd1.release = (data & 3) as u8,
            9 => self.bsd2.latency = data as u8,
            10 => self.bsd2.pulse_width = data as u8,
            11 => self.bsd2.page_size = (data & 0xF) as u8,
            12 => self.bsd2.release = (data & 3) as u8,
            _ => {}
        }
        None
    }

    /// PClocks until the running DMA completes.
    pub fn cycles_until_interrupt(&self) -> Option<u32> {
        (self.dma_remaining != 0).then_some(self.dma_remaining)
    }

    /// Advance time. Returns true when a DMA completes (PI interrupt).
    pub fn tick(&mut self, pclocks: u32) -> bool {
        if self.io_remaining > 0 {
            if pclocks >= self.io_remaining {
                self.io_remaining = 0;
                self.io_busy = false;
            } else {
                self.io_remaining -= pclocks;
            }
        }
        if self.dma_remaining > 0 {
            if pclocks >= self.dma_remaining {
                self.dma_remaining = 0;
                self.dma_busy = false;
                self.interrupt = true;
                return true;
            }
            self.dma_remaining -= pclocks;
        }
        false
    }

    // ------------------------------------------------------------------
    // CPU access to the PBUS (0x0500_0000..0x1FBF_FFFF, 0x1FD0_0000..)
    // ------------------------------------------------------------------

    /// 32-bit CPU read. `address` may be unaligned to 4 (byte and half
    /// accesses read the word containing them starting at `address & !1`).
    pub fn read_word(&mut self, address: u32, host: &mut dyn PiHost) -> u32 {
        if self.io_busy {
            // The read waits for the posted write and returns the latch.
            self.io_busy = false;
            self.io_remaining = 0;
            return self.bus_latch;
        }
        self.bus_address(address, host);
        let hi = (self.bus_read_half(host) as u32) << 16;
        let lo = self.bus_read_half(host) as u32;
        self.bus_latch = hi | lo;
        self.pbus_address = (address + 4) & !1;
        self.bus_latch
    }

    /// 32-bit CPU write (posted).
    pub fn write_word(&mut self, address: u32, data: u32, host: &mut dyn PiHost) {
        if self.io_busy {
            return;
        }
        self.io_busy = true;
        self.io_remaining = IO_WRITE_BUSY_PCLOCKS;
        self.pbus_address = (address + 4) & !1;
        self.bus_address(address, host);
        self.bus_latch = data;
        let a = self.bus_write_half((data >> 16) as u16, host);
        let b = self.bus_write_half(data as u16, host);
        if a || b {
            self.io_busy = false;
            self.io_remaining = 0;
        }
    }

    // ------------------------------------------------------------------
    // DMA
    // ------------------------------------------------------------------

    /// RDRAM -> PBUS (PI_RD_LEN).
    fn dma_read(&mut self, host: &mut dyn PiHost) {
        self.read_length = (self.read_length | 1) + 1;
        let bsd = self.bsd_for(self.pbus_address);
        let page_mask = (1u32 << (bsd.page_size + 2)) - 1;
        self.bus_address(self.pbus_address, host);
        let mut address = 0;
        while address < self.read_length {
            let cursor = self.pbus_address.wrapping_add(address);
            if address != 0 && cursor & page_mask == 0 {
                self.bus_address(cursor, host);
            }
            let d = self.dram_address.wrapping_add(address) & 0x00FF_FFFE;
            let data = u16::from_be_bytes([host.rdram_read_byte(d), host.rdram_read_byte(d + 1)]);
            self.bus_write_half(data, host);
            address += 2;
        }
    }

    /// PBUS -> RDRAM (PI_WR_LEN).
    fn dma_write(&mut self, host: &mut dyn PiHost) {
        let mut mem = [0u8; 128];
        let mut length = self.write_length as i32 + 1;
        let mut max_block = 128i32;
        let mut first_block = true;
        let bsd = self.bsd_for(self.pbus_address);
        let page_mask = (1u32 << (bsd.page_size + 2)) - 1;
        let mut selected = false;

        while length > 0 {
            let misalign = (self.dram_address & 7) as i32;
            let dist_end_of_row = 0x800 - (self.dram_address & 0x7FF) as i32;
            let block_len = (max_block - misalign).min(dist_end_of_row);
            let cur_len = length.min(block_len);

            let mut i = 0;
            while i < cur_len {
                if !selected || self.pbus_address & page_mask == 0 {
                    self.bus_address(self.pbus_address, host);
                    selected = true;
                }
                let data = self.bus_read_half(host);
                mem[i as usize] = (data >> 8) as u8;
                mem[i as usize + 1] = data as u8;
                self.pbus_address = self.pbus_address.wrapping_add(2);
                length -= 2;
                i += 2;
            }

            if first_block && cur_len < 127 - misalign {
                for &b in mem.iter().take((cur_len - misalign).max(0) as usize) {
                    host.rdram_write_byte(self.dram_address, b);
                    self.dram_address += 1;
                }
            } else {
                let mut i = 0;
                while i < cur_len - misalign {
                    host.rdram_write_byte(self.dram_address, mem[i as usize]);
                    host.rdram_write_byte(self.dram_address + 1, mem[i as usize + 1]);
                    self.dram_address += 2;
                    i += 2;
                }
            }

            self.dram_address = ((self.dram_address + 7) & !7) & 0x00FF_FFFF;
            self.write_length = if cur_len <= 8 {
                (127 - misalign) as u32
            } else {
                127
            };
            first_block = false;
            max_block = if dist_end_of_row < 8 {
                128 - misalign
            } else {
                128
            };
        }
    }

    /// DMA duration in PClocks (port of ares `PI::dmaDuration`, which counts
    /// RCP clocks at 62.5 MHz).
    fn dma_duration(&self, read: bool) -> u32 {
        let len = if read {
            self.read_length
        } else {
            self.write_length
        };
        let len = (len | 1) + 1;
        let bsd = self.bsd_for(self.pbus_address);
        let page_shift = bsd.page_size as u32 + 2;
        let page_size = 1u32 << page_shift;
        let page_mask = page_size - 1;
        let first = self.pbus_address;
        let last = self.pbus_address.wrapping_add(len - 2);
        let first_page = first >> page_shift;
        let last_page = last >> page_shift;
        let pages = last_page.wrapping_sub(first_page).wrapping_add(1);
        let mut buffers = 0;
        let mut partial = 0;
        if first_page == last_page {
            if len == 128 {
                buffers = 1;
            } else {
                partial = len;
            }
        } else {
            if first & page_mask == 0 {
                buffers += 1;
            } else {
                partial += page_size - (first & page_mask);
            }
            if (last + 2) & page_mask == 0 {
                buffers += 1;
            } else {
                partial += (last & page_mask) + 2;
            }
            if first_page + 1 < last_page {
                buffers += (pages - 2) * page_size / 128;
            }
        }
        let mut rcp = 0u64;
        rcp += (14 + bsd.latency as u64 + 1) * pages as u64;
        rcp += (bsd.pulse_width as u64 + 1 + bsd.release as u64 + 1) * len as u64 / 2;
        rcp += buffers as u64 * 28;
        rcp += partial as u64;
        // 62.5 MHz RCP clocks -> 93.75 MHz PClocks.
        (rcp * 3 / 2).min(u32::MAX as u64) as u32
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// ROM at 0x1000_0000 with byte value = offset & 0xFF, plus 8 MiB RDRAM.
    struct Host {
        rom_len: u32,
        cursor: Option<u32>,
        ram: Vec<u8>,
        written: Vec<(u32, u16)>,
    }

    impl Host {
        fn new() -> Self {
            Host {
                rom_len: 0x10000,
                cursor: None,
                ram: vec![0xAA; 8 << 20],
                written: Vec::new(),
            }
        }
    }

    impl PiHost for Host {
        fn pi_address(&mut self, address: u32) -> bool {
            if (0x1000_0000..0x1000_0000 + self.rom_len).contains(&address) {
                self.cursor = Some(address - 0x1000_0000);
                true
            } else {
                self.cursor = None;
                false
            }
        }
        fn pi_read_half(&mut self) -> Option<u16> {
            let c = self.cursor?;
            self.cursor = Some(c + 2);
            Some(u16::from_be_bytes([c as u8, (c + 1) as u8]))
        }
        fn pi_write_half(&mut self, data: u16) -> bool {
            if let Some(c) = self.cursor {
                self.written.push((c, data));
                self.cursor = Some(c + 2);
            }
            false
        }
        fn rdram_read_byte(&self, a: u32) -> u8 {
            self.ram[a as usize]
        }
        fn rdram_write_byte(&mut self, a: u32, d: u8) {
            self.ram[a as usize] = d;
        }
    }

    #[test]
    fn dma_write_copies_and_advances_addresses() {
        let mut pi = PeripheralInterface::new();
        let mut h = Host::new();
        pi.write_reg(0x00, 0x1000, &mut h);
        pi.write_reg(0x04, 0x1000_0000, &mut h);
        pi.write_reg(0x0C, 0x0F, &mut h);
        assert_eq!(&h.ram[0x1000..0x1010], &(0u8..16).collect::<Vec<_>>()[..]);
        assert_eq!(h.ram[0x1010], 0xAA);
        assert_eq!(pi.pbus_address, 0x1000_0010);
        assert_eq!(pi.dram_address, 0x1010);
        assert!(pi.read_reg(0x10) & 1 != 0, "DMA busy");
        assert!(pi.tick(1_000_000));
        assert_eq!(pi.read_reg(0x10), 8, "interrupt pending, idle");
    }

    #[test]
    fn odd_length_rounds_to_halfwords_for_small_first_block() {
        let mut pi = PeripheralInterface::new();
        let mut h = Host::new();
        pi.write_reg(0x00, 0x2000, &mut h);
        pi.write_reg(0x04, 0x1000_0000, &mut h);
        pi.write_reg(0x0C, 2, &mut h); // 3 bytes
                                       // Small first block: the bus transfers whole halves but only the
                                       // requested number of bytes reach RDRAM.
        assert_eq!(&h.ram[0x2000..0x2003], &[0, 1, 2]);
        assert_eq!(h.ram[0x2003], 0xAA);
    }

    #[test]
    fn register_writes_while_busy_set_error() {
        let mut pi = PeripheralInterface::new();
        let mut h = Host::new();
        pi.write_reg(0x04, 0x1000_0000, &mut h);
        pi.write_reg(0x0C, 0x7F, &mut h);
        pi.write_reg(0x00, 0x1234, &mut h);
        assert!(pi.read_reg(0x10) & 4 != 0);
        pi.write_reg(0x10, 1, &mut h); // reset
        assert_eq!(pi.read_reg(0x10) & 5, 0);
    }

    #[test]
    fn cpu_read_and_open_bus() {
        let mut pi = PeripheralInterface::new();
        let mut h = Host::new();
        assert_eq!(pi.read_word(0x1000_0004, &mut h), 0x0405_0607);
        // Unaligned (by 2) word read starts at the halfword.
        assert_eq!(pi.read_word(0x1000_0002, &mut h), 0x0203_0405);
        // No device: the latch holds the address halves.
        assert_eq!(pi.read_word(0x1800_1234, &mut h), 0x1234_1234);
    }

    #[test]
    fn posted_write_is_returned_by_next_read() {
        let mut pi = PeripheralInterface::new();
        let mut h = Host::new();
        pi.write_word(0x1000_0000, 0xBADC_0FFE, &mut h);
        assert!(pi.read_reg(0x10) & 2 != 0, "IO busy");
        assert_eq!(pi.read_word(0x1000_0000, &mut h), 0xBADC_0FFE);
        assert_eq!(pi.read_word(0x1000_0000, &mut h), 0x0001_0203);
        assert_eq!(h.written, vec![(0, 0xBADC), (2, 0x0FFE)]);
    }
}

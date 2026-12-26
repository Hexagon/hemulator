//! DMA of the SA-1: copies, and conversion of bitmaps to SNES tiles
//!
//! A copy is done at once, and the SA-1 waits as long as it takes. There are
//! two kinds of conversion. In type 1 the bitmap is in BW-RAM, and the SNES CPU
//! reads finished tiles from there with its own DMA. In type 2 the SA-1 writes
//! the pixels of one line at a time to registers, and gets tiles in I-RAM.

use super::memory::Sa1Memory;

const ENABLE: u8 = 0x80;
const CONVERT: u8 = 0x20;
const CONVERT_FOR_SNES: u8 = 0x10;
const TO_BW_RAM: u8 = 0x04;

const FROM_ROM: u8 = 0;
const FROM_BW_RAM: u8 = 1;
const FROM_IRAM: u8 = 2;

impl Sa1Memory {
    /// Some DMA registers start a transfer when they are written
    pub(super) fn dma_register_written(&mut self, register: u16) {
        let is_enabled = self.dcnt & ENABLE != 0;
        let converts = self.dcnt & CONVERT != 0;
        let to_bw_ram = self.dcnt & TO_BW_RAM != 0;
        match register {
            0x2230 if !is_enabled => self.conversion_line = 0,
            0x2231 if self.cdma & 0x80 != 0 => self.converts_for_snes = false,
            0x2236 if is_enabled && converts && self.dcnt & CONVERT_FOR_SNES != 0 => {
                self.converts_for_snes = true;
                self.raise_character_irq();
            }
            0x2236 if is_enabled && !converts && !to_bw_ram => self.copy(),
            0x2237 if is_enabled && !converts && to_bw_ram => self.copy(),
            0x2247 | 0x224F if is_enabled && converts && self.dcnt & CONVERT_FOR_SNES == 0 => {
                self.convert_line();
            }
            _ => {}
        }
    }

    fn copy(&mut self) {
        let to_bw_ram = self.dcnt & TO_BW_RAM != 0;
        let source = self.dcnt & 3;
        // A memory cannot be copied to itself
        let is_possible = match source {
            FROM_ROM => true,
            FROM_BW_RAM => !to_bw_ram,
            FROM_IRAM => to_bw_ram,
            _ => false,
        };
        let count = u32::from(std::mem::take(&mut self.dma_count));
        if is_possible {
            for _ in 0..count {
                let value = match source {
                    FROM_ROM => self.read_rom_for_dma(self.dma_source),
                    FROM_BW_RAM => self.read_bw_ram(self.dma_source),
                    _ => self.iram[self.dma_source as usize & 0x7FF],
                };
                if to_bw_ram {
                    let mask = self.bw_ram.len() - 1;
                    self.bw_ram[self.dma_destination as usize & mask] = value;
                } else {
                    self.iram[self.dma_destination as usize & 0x7FF] = value;
                }
                self.dma_source = self.dma_source.wrapping_add(1) & 0xFF_FFFF;
                self.dma_destination = self.dma_destination.wrapping_add(1) & 0xFF_FFFF;
            }
            // The BW-RAM is half as fast as the other memories
            let uses_bw_ram = to_bw_ram || source == FROM_BW_RAM;
            let cycles = if uses_bw_ram { count * 2 } else { count };
            self.wait_cycles.set(self.wait_cycles.get() + cycles);
        }
        self.raise_dma_irq();
    }

    /// Bits per pixel of the conversion: 8, 4 or 2
    fn conversion_bits(&self) -> u32 {
        8 >> (self.cdma & 3).min(2)
    }

    /// The SNES CPU reads the BW-RAM during a type 1 conversion. A tile is
    /// converted to a buffer in I-RAM when its first byte is read.
    pub(super) fn read_converted(&mut self, offset: u32) -> u8 {
        let bits = self.conversion_bits();
        let tile_size = bits * 8;
        if offset & (tile_size - 1) == 0 {
            let width_shift = u32::from(self.cdma >> 2 & 7).min(5);
            let bw_ram_mask = self.bw_ram.len() as u32 - 1;
            let tile = (offset.wrapping_sub(self.dma_source) & bw_ram_mask) / tile_size;
            let (x, y) = (tile & ((1 << width_shift) - 1), tile >> width_shift);
            // The bitmap has one line of the whole picture after the other
            let bytes_per_line = bits << width_shift;
            let first = self.dma_source + y * 8 * bytes_per_line + x * bits;
            for line in 0..8 {
                let start = first + line * bytes_per_line;
                let row = (0..bits).fold(0u64, |row, byte| {
                    row | u64::from(self.read_bw_ram(start + byte)) << (byte * 8)
                });
                let pixels = std::array::from_fn(|x| (row >> (x as u32 * bits)) as u8);
                self.write_tile_line(self.dma_destination + line * 2, bits, &pixels);
            }
        }
        self.iram[(self.dma_destination + (offset & (tile_size - 1))) as usize & 0x7FF]
    }

    /// Type 2: the SA-1 has written the pixels of a line
    fn convert_line(&mut self) {
        let bits = self.conversion_bits();
        let line = u32::from(self.conversion_line);
        let half = (line as usize & 1) * 8;
        let pixels = std::array::from_fn(|x| self.bitmap_registers[half + x]);
        // The buffer has room for two tiles
        let buffer = self.dma_destination & 0x7FF & !(bits * 16 - 1);
        self.write_tile_line(
            buffer + (line >> 3) * bits * 8 + (line & 7) * 2,
            bits,
            &pixels,
        );
        self.conversion_line = (self.conversion_line + 1) & 15;
    }

    /// Write eight pixels to I-RAM as bit planes. They are in pairs, 16 bytes apart.
    fn write_tile_line(&mut self, addr: u32, bits: u32, pixels: &[u8; 8]) {
        for plane in 0..bits {
            let byte = pixels
                .iter()
                .fold(0, |byte, pixel| byte << 1 | pixel >> plane & 1);
            let addr = addr + (plane >> 1) * 16 + (plane & 1);
            self.iram[addr as usize & 0x7FF] = byte;
        }
    }
}

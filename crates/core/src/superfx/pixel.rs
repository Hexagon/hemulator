//! PLOT / RPIX / COLOR: the GSU's bitmap-to-character conversion.
//!
//! Plots are collected in two 8-pixel caches (primary and secondary) and
//! written to game pak RAM as SNES planar character data when a row is
//! complete or a different row is addressed.

use super::SuperFx;

impl SuperFx {
    /// Apply POR high-nibble / freeze-high to a colour source (COLOR, GETC).
    pub(super) fn color(&self, source: u8) -> u8 {
        if self.regs.por.high_nibble {
            return (self.regs.colr & 0xF0) | (source >> 4);
        }
        if self.regs.por.freeze_high {
            return (self.regs.colr & 0xF0) | (source & 0x0F);
        }
        source
    }

    /// Address in game pak RAM of the first bitplane byte of the character
    /// row containing pixel (x, y).
    fn char_row_address(&self, x: u8, y: u8) -> u32 {
        let (x, y) = (x as u32, y as u32);
        let mode = if self.regs.por.obj {
            3
        } else {
            self.regs.scmr.ht
        };
        let cn = match mode {
            0 => ((x & 0xF8) << 1) + ((y & 0xF8) >> 3),
            1 => ((x & 0xF8) << 1) + ((x & 0xF8) >> 1) + ((y & 0xF8) >> 3),
            2 => ((x & 0xF8) << 1) + (x & 0xF8) + ((y & 0xF8) >> 3),
            _ => ((y & 0x80) << 2) + ((x & 0x80) << 1) + ((y & 0x78) << 1) + ((x & 0x78) >> 3),
        };
        let bpp = self.regs.scmr.bpp();
        0x70_0000 + cn * (bpp << 3) + ((self.regs.scbr as u32) << 10) + (y & 0x07) * 2
    }

    pub(super) fn plot(&mut self, x: u8, y: u8) {
        let por = self.regs.por;
        if !por.transparent {
            let invisible = if self.regs.scmr.md == 3 {
                if por.freeze_high {
                    self.regs.colr & 0x0F == 0
                } else {
                    self.regs.colr == 0
                }
            } else {
                self.regs.colr & 0x0F == 0
            };
            if invisible {
                return;
            }
        }

        let mut color = self.regs.colr;
        if por.dither && self.regs.scmr.md != 3 {
            if (x ^ y) & 1 != 0 {
                color >>= 4;
            }
            color &= 0x0F;
        }

        let offset = ((y as u16) << 5) + ((x as u16) >> 3);
        if offset != self.pixelcache[0].offset {
            self.flush_pixel_cache(1);
            self.pixelcache[1] = self.pixelcache[0];
            self.pixelcache[0].bitpend = 0;
            self.pixelcache[0].offset = offset;
        }

        let bit = ((x & 7) ^ 7) as usize;
        self.pixelcache[0].data[bit] = color;
        self.pixelcache[0].bitpend |= 1 << bit;
        if self.pixelcache[0].bitpend == 0xFF {
            self.flush_pixel_cache(1);
            self.pixelcache[1] = self.pixelcache[0];
            self.pixelcache[0].bitpend = 0;
        }
    }

    pub(super) fn rpix(&mut self, x: u8, y: u8) -> u8 {
        self.flush_pixel_cache(1);
        self.flush_pixel_cache(0);

        let addr = self.char_row_address(x, y);
        let bit = (x & 7) ^ 7;
        let mut data = 0u8;
        for n in 0..self.regs.scmr.bpp() {
            let byte = ((n >> 1) << 4) + (n & 1);
            self.step(self.regs.bus_cycle());
            data |= ((self.bus_read(addr + byte) >> bit) & 1) << n;
        }
        data
    }

    pub(super) fn flush_pixel_cache(&mut self, index: usize) {
        let cache = self.pixelcache[index];
        if cache.bitpend == 0 {
            return;
        }

        let x = (cache.offset << 3) as u8;
        let y = (cache.offset >> 5) as u8;
        let addr = self.char_row_address(x, y);

        for n in 0..self.regs.scmr.bpp() {
            let byte = ((n >> 1) << 4) + (n & 1);
            let mut data = 0u8;
            for (px, &value) in cache.data.iter().enumerate() {
                data |= ((value >> n) & 1) << px;
            }
            if cache.bitpend != 0xFF {
                self.step(self.regs.bus_cycle());
                data &= cache.bitpend;
                data |= self.bus_read(addr + byte) & !cache.bitpend;
            }
            self.step(self.regs.bus_cycle());
            self.bus_write(addr + byte, data);
        }
        self.pixelcache[index].bitpend = 0;
    }
}

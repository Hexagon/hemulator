//! GSU timing, game pak bus access, instruction cache and prefetch pipeline.

use super::registers::sfr;
use super::SuperFx;

impl SuperFx {
    /// Advance the GSU by `clocks` (21.47 MHz units), completing pending
    /// ROM-buffer fetches and RAM-buffer writes whose latency has elapsed.
    pub(super) fn step(&mut self, clocks: u32) {
        if self.regs.romcl > 0 {
            self.regs.romcl -= clocks.min(self.regs.romcl);
            if self.regs.romcl == 0 {
                if self.regs.scmr.ron {
                    self.regs.set_flag(sfr::R, false);
                    let addr = ((self.regs.rombr as u32) << 16) + self.regs.r[14] as u32;
                    self.regs.romdr = self.bus_read(addr);
                } else {
                    // The fetch stays pending until the GSU owns the ROM bus
                    self.regs.romcl = 1;
                    self.bus_denied.set(true);
                }
            }
        }
        if self.regs.ramcl > 0 {
            self.regs.ramcl -= clocks.min(self.regs.ramcl);
            if self.regs.ramcl == 0 {
                if self.regs.scmr.ran {
                    let addr =
                        0x70_0000 + ((self.regs.rambr as u32) << 16) + self.regs.ramar as u32;
                    self.bus_write(addr, self.regs.ramdr);
                } else {
                    // The write stays pending until the GSU owns the RAM bus
                    self.regs.ramcl = 1;
                    self.bus_denied.set(true);
                }
            }
        }
        self.budget -= clocks as i64;
    }

    /// Read from the game pak bus as seen by the GSU.
    ///
    /// - `$00-3F:0000-FFFF`: ROM, LoROM layout (A15 ignored)
    /// - `$40-5F:0000-FFFF`: ROM, linear
    /// - `$70-71:0000-FFFF`: game pak RAM
    ///
    /// The GSU only owns the ROM bus while SCMR.RON is set and the RAM bus
    /// while SCMR.RAN is set. An access to a bus that belongs to the SNES CPU
    /// does not take place: it raises `bus_denied`, and [`SuperFx::run`] then
    /// rewinds the instruction and waits for the CPU to hand the bus back.
    pub(super) fn bus_read(&self, addr: u32) -> u8 {
        if addr & 0xC0_0000 == 0 {
            if !self.regs.scmr.ron {
                self.bus_denied.set(true);
                return 0;
            }
            self.rom_byte((((addr & 0x3F_0000) >> 1) | (addr & 0x7FFF)) as usize)
        } else if addr & 0xE0_0000 == 0x40_0000 {
            if !self.regs.scmr.ron {
                self.bus_denied.set(true);
                return 0;
            }
            self.rom_byte((addr & 0x1F_FFFF) as usize)
        } else if addr & 0xFE_0000 == 0x70_0000 {
            if !self.regs.scmr.ran {
                self.bus_denied.set(true);
                return 0;
            }
            self.ram_byte((addr & 0x1_FFFF) as usize)
        } else {
            0
        }
    }

    /// Write to the game pak bus as seen by the GSU (only RAM is writable).
    /// Subject to the same bus ownership as [`SuperFx::bus_read`].
    pub(super) fn bus_write(&mut self, addr: u32, data: u8) {
        if addr & 0xFE_0000 == 0x70_0000 && !self.regs.scmr.ran {
            self.bus_denied.set(true);
            return;
        }
        if addr & 0xFE_0000 == 0x70_0000 && !self.ram.is_empty() {
            let mask = self.ram.len() - 1;
            self.ram[(addr as usize) & mask] = data;
        }
    }

    #[inline]
    pub(super) fn rom_byte(&self, offset: usize) -> u8 {
        if self.rom.is_empty() {
            return 0;
        }
        let offset = offset & self.rom_mask;
        if offset < self.rom.len() {
            self.rom[offset]
        } else {
            self.rom[offset % self.rom.len()]
        }
    }

    #[inline]
    pub(super) fn ram_byte(&self, offset: usize) -> u8 {
        if self.ram.is_empty() {
            0
        } else {
            self.ram[offset & (self.ram.len() - 1)]
        }
    }

    /// Fetch an instruction byte at `addr` in bank PBR, through the cache
    /// when the address lies inside the 512-byte window at CBR.
    pub(super) fn read_opcode(&mut self, addr: u16) -> u8 {
        let offset = addr.wrapping_sub(self.regs.cbr);
        if offset < 512 {
            let line = (offset >> 4) as usize;
            if !self.cache_valid[line] {
                let line_start = (offset & 0xFFF0) as usize;
                let source = ((self.regs.pbr as u32) << 16)
                    + (self.regs.cbr.wrapping_add(line_start as u16) & 0xFFF0) as u32;
                for i in 0..16 {
                    self.step(self.regs.bus_cycle());
                    self.cache[line_start + i] = self.bus_read(source + i as u32);
                }
                self.cache_valid[line] = true;
            } else {
                self.step(self.regs.cycle());
            }
            return self.cache[offset as usize];
        }
        if self.regs.pbr <= 0x5F {
            self.sync_rom_buffer();
        } else {
            self.sync_ram_buffer();
        }
        self.step(self.regs.bus_cycle());
        self.bus_read(((self.regs.pbr as u32) << 16) | addr as u32)
    }

    /// Return the prefetched opcode and refill the pipeline from R15.
    #[inline]
    pub(super) fn peekpipe(&mut self) -> u8 {
        let result = self.regs.pipeline;
        self.regs.pipeline = self.read_opcode(self.regs.r[15]);
        self.regs.r15_modified = false;
        result
    }

    /// Return the prefetched byte, advance R15 and refill the pipeline
    /// (used for instruction operands).
    #[inline]
    pub(super) fn pipe(&mut self) -> u8 {
        let result = self.regs.pipeline;
        self.regs.r[15] = self.regs.r[15].wrapping_add(1);
        self.regs.pipeline = self.read_opcode(self.regs.r[15]);
        self.regs.r15_modified = false;
        result
    }

    pub(super) fn flush_cache(&mut self) {
        self.cache_valid = [false; 32];
    }

    /// SNES CPU read of the cache window ($3100-$32FF).
    pub(super) fn read_cache(&self, addr: u16) -> u8 {
        self.cache[(addr.wrapping_add(self.regs.cbr) & 511) as usize]
    }

    /// SNES CPU write to the cache window; writing the last byte of a
    /// 16-byte line marks the line valid.
    pub(super) fn write_cache(&mut self, addr: u16, data: u8) {
        let addr = (addr.wrapping_add(self.regs.cbr) & 511) as usize;
        self.cache[addr] = data;
        if addr & 15 == 15 {
            self.cache_valid[addr >> 4] = true;
        }
    }

    pub(super) fn sync_rom_buffer(&mut self) {
        if self.regs.romcl > 0 {
            self.step(self.regs.romcl);
        }
    }

    pub(super) fn read_rom_buffer(&mut self) -> u8 {
        self.sync_rom_buffer();
        self.regs.romdr
    }

    /// Start a ROM buffer fetch from [ROMBR:R14].
    pub(super) fn update_rom_buffer(&mut self) {
        self.regs.set_flag(sfr::R, true);
        self.regs.romcl = self.regs.bus_cycle();
    }

    pub(super) fn sync_ram_buffer(&mut self) {
        if self.regs.ramcl > 0 {
            self.step(self.regs.ramcl);
        }
    }

    pub(super) fn read_ram_buffer(&mut self, addr: u16) -> u8 {
        self.sync_ram_buffer();
        self.bus_read(0x70_0000 + ((self.regs.rambr as u32) << 16) + addr as u32)
    }

    pub(super) fn write_ram_buffer(&mut self, addr: u16, data: u8) {
        self.sync_ram_buffer();
        self.regs.ramcl = self.regs.bus_cycle();
        self.regs.ramar = addr;
        self.regs.ramdr = data;
    }
}

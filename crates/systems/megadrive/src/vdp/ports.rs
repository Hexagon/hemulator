//! Ports, FIFO and DMA of the VDP

use super::{reg, DmaSource, FifoEntry, Vdp};

// Kinds of access in the lower bits of the code
const VRAM_READ: u8 = 0;
const VRAM_WRITE: u8 = 1;
const CRAM_WRITE: u8 = 3;
const VSRAM_READ: u8 = 4;
const VSRAM_WRITE: u8 = 5;
const CRAM_READ: u8 = 8;
const VRAM_READ_BYTE: u8 = 12;
/// Bit of the code that asks for DMA
const DMA: u8 = 0x20;

/// Accesses a word needs to get through the FIFO
const FIFO_LATENCY: u64 = 3;

impl Vdp {
    // --- DMA ---

    /// DMA from the bus of the 68000, not fill or copy
    pub(super) fn is_bus_dma(&self) -> bool {
        self.regs[reg::DMA_SOURCE + 2] & 0x80 == 0
    }

    fn is_fill(&self) -> bool {
        self.regs[reg::DMA_SOURCE + 2] & 0xC0 == 0x80
    }

    /// The 68000 is stopped, because the chip reads from its bus.
    pub fn holds_bus(&self) -> bool {
        self.is_dma_running && self.is_bus_dma()
    }

    fn dma_source(&self) -> u32 {
        let [low, middle, high] = [0, 1, 2].map(|n| self.regs[reg::DMA_SOURCE + n] as u32);
        high << 16 | middle << 8 | low
    }

    pub(super) fn fetch_dma_word(&mut self, source: &impl DmaSource) {
        let val = source.read_dma((self.dma_source() & 0x7F_FFFF) << 1);
        self.push_fifo(val);
        self.advance_dma();
    }

    fn advance_dma(&mut self) {
        // Only the lower 16 bits of the source count.
        let source = (self.dma_source() as u16).wrapping_add(1).to_le_bytes();
        self.regs[reg::DMA_SOURCE..][..2].copy_from_slice(&source);
        self.advance_address();
        let length = [self.regs[reg::DMA_LENGTH], self.regs[reg::DMA_LENGTH + 1]];
        let length = u16::from_le_bytes(length).wrapping_sub(1);
        self.regs[reg::DMA_LENGTH..][..2].copy_from_slice(&length.to_le_bytes());
        if length == 0 {
            self.is_dma_running = false;
            self.code &= !DMA;
        }
    }

    // --- FIFO and external accesses ---

    fn advance_address(&mut self) {
        let step = self.regs[reg::INCREMENT] as u32;
        self.address = self.address.wrapping_add(step) & 0x1_FFFF;
    }

    fn slot_clocks(&self) -> u64 {
        if self.layout().width == 320 {
            16
        } else {
            20
        }
    }

    fn push_fifo(&mut self, val: u16) {
        self.fifo[self.fifo_next] = FifoEntry {
            ready: self.clock + FIFO_LATENCY * self.slot_clocks(),
            address: self.address,
            val,
            code: self.code & 0x0F,
            is_half_done: false,
        };
        self.fifo_next = (self.fifo_next + 1) % 4;
        self.fifo_count += 1;
    }

    pub(super) fn external_access(&mut self) {
        if self.fifo_count > 0 {
            let index = (self.fifo_next + 4 - self.fifo_count) % 4;
            if self.fifo[index].ready <= self.clock {
                self.write_fifo_entry(index);
            }
            return;
        }
        if self.is_dma_running && !self.is_bus_dma() {
            if self.is_fill() {
                self.fill();
            } else {
                self.copy();
            }
            return;
        }
        if self.code & 1 == 0 && !self.is_read_ready {
            self.read_ahead();
        }
    }

    fn write_fifo_entry(&mut self, index: usize) {
        let entry = self.fifo[index];
        match entry.code {
            VRAM_WRITE if self.regs[reg::MODE_2] & 0x80 != 0 => {
                // The mode for twice the memory writes words, of which this
                // console only has room for one byte.
                self.update_sprite_cache(entry.address, (entry.val >> 8) as u8);
                self.update_sprite_cache(entry.address ^ 1, entry.val as u8);
                let addr = entry.address;
                let addr = addr & 0x3FC | addr >> 1 & 0xFC01 | addr >> 9 & 2;
                self.vram[addr as usize ^ 1] = entry.val as u8;
            }
            VRAM_WRITE => {
                // VRAM is a byte wide. The byte that belongs to an odd address
                // goes first.
                let [high, low] = entry.val.to_be_bytes();
                if !entry.is_half_done {
                    self.write_vram(entry.address ^ 1, low);
                    self.fifo[index].is_half_done = true;
                    return;
                }
                self.write_vram(entry.address, high);
            }
            CRAM_WRITE => self.write_cram(entry.address, entry.val),
            VSRAM_WRITE => self.write_vsram(entry.address, entry.val),
            _ => {}
        }
        self.fifo_count -= 1;
        if self.fifo_count == 0 && self.code & DMA != 0 && self.is_fill() {
            self.is_dma_running = true;
        }
    }

    fn write_vram(&mut self, address: u32, val: u8) {
        self.update_sprite_cache(address, val);
        self.vram[address as usize & 0xFFFF] = val;
    }

    /// The chip copies what is written to the sprite table, but not again when
    /// the table is moved.
    fn update_sprite_cache(&mut self, address: u32, val: u8) {
        let offset = (address as usize).wrapping_sub(self.sprite_table_address());
        if offset & 4 == 0 && offset < 80 * 8 {
            self.sprite_cache[offset / 8][offset & 3] = val;
        }
    }

    fn write_cram(&mut self, address: u32, val: u16) {
        self.cram[address as usize >> 1 & 63] = val & 0x0EEE;
        self.cram_dot = Some(val);
    }

    fn write_vsram(&mut self, address: u32, val: u16) {
        if let Some(word) = self.vsram.get_mut(address as usize >> 1 & 63) {
            *word = val & 0x07FF;
        }
    }

    /// One byte of a fill, or one word outside of VRAM
    fn fill(&mut self) {
        let last = self.fifo[(self.fifo_next + 3) % 4].val;
        // CRAM and VSRAM get the word that is next in line in the FIFO.
        let next = self.fifo[self.fifo_next].val;
        match self.code & 0x0F {
            VRAM_WRITE => self.write_vram(self.address ^ 1, (last >> 8) as u8),
            CRAM_WRITE => self.write_cram(self.address, next),
            VSRAM_WRITE => self.write_vsram(self.address, next),
            _ => {}
        }
        self.advance_dma();
    }

    /// Read or write one byte of a copy.
    fn copy(&mut self) {
        if self.is_read_ready {
            self.write_vram(self.address ^ 1, self.read_buffer as u8);
            self.advance_dma();
        } else {
            let addr = (self.dma_source() ^ 1) as usize & 0xFFFF;
            self.read_buffer = self.vram[addr] as u16;
        }
        self.is_read_ready = !self.is_read_ready;
    }

    /// Read the next word before the program asks for it.
    fn read_ahead(&mut self) {
        // Bits without memory come from the FIFO.
        let other = self.fifo[self.fifo_next].val;
        let index = self.address as usize >> 1 & 63;
        self.read_buffer = match self.code & 0x0F {
            VRAM_READ => {
                self.is_read_half_done = !self.is_read_half_done;
                if self.is_read_half_done {
                    return;
                }
                self.vram_word(self.address as usize)
            }
            VRAM_READ_BYTE => {
                let addr = self.address as usize & 0xFFFF ^ 1;
                other & 0xFF00 | self.vram[addr] as u16
            }
            CRAM_READ => other & !0x0EEE | self.cram[index],
            VSRAM_READ => {
                let word = self.vsram.get(index).unwrap_or(&self.vsram[0]);
                other & 0xF800 | word
            }
            _ => return,
        };
        self.is_read_ready = true;
        self.advance_address();
    }

    // --- Ports ---

    fn use_command(&mut self) {
        self.is_command_pending = false;
        self.address = self.address_latch;
        // The bit in register 1 protects the DMA bit of the code.
        self.code = if self.regs[reg::MODE_2] & 0x10 != 0 {
            self.code_latch
        } else {
            self.code & DMA | self.code_latch & !DMA
        };
        self.is_read_ready = false;
        self.is_read_half_done = false;
    }

    fn wait(&mut self, source: &impl DmaSource, is_done: impl Fn(&Self) -> bool) {
        while !is_done(self) {
            self.step(source);
        }
    }

    /// Write to the control port. The chip has to be up to date, and its clock
    /// afterwards tells how long the bus had to wait.
    pub fn write_control(&mut self, val: u16, source: &impl DmaSource) {
        self.wait(source, |vdp| !vdp.is_dma_running);
        if self.is_command_pending {
            let val = val as u32;
            self.address_latch = self.address_latch & 0x3FFF | val << 14 & 0x1_C000;
            self.code_latch = self.code_latch & 3 | (val >> 2) as u8 & 0x3C;
            self.use_command();
            if self.code & DMA != 0 && !self.is_fill() {
                self.is_dma_running = true;
                if self.is_bus_dma() {
                    // It takes the bus at once, but some time to begin.
                    self.is_dma_running = false;
                    let start = self.clock + 3 * self.slot_clocks();
                    self.run_to(start, source);
                    self.is_dma_running = true;
                }
            }
            return;
        }
        self.address_latch = self.address_latch & 0x1_C000 | val as u32 & 0x3FFF;
        self.code_latch = self.code_latch & 0x3C | (val >> 14) as u8;
        if val & 0xC000 != 0x8000 {
            if self.is_mode_5() {
                self.is_command_pending = true;
            } else {
                self.use_command();
            }
            return;
        }
        self.address = self.address & 0x1_C000 | val as u32 & 0x3FFF;
        self.code = self.code & 0x3C | (val >> 14) as u8;
        self.write_register((val >> 8) as usize & 0x1F, val as u8);
    }

    fn write_register(&mut self, number: usize, val: u8) {
        let count = if self.is_mode_5() { 24 } else { 11 };
        if number >= count {
            return;
        }
        if number == reg::MODE_1 && val & 2 != 0 && self.regs[number] & 2 == 0 {
            self.hv_latch = self.counters();
        }
        self.regs[number] = val;
        if number == reg::MODE_4 && self.slot >= self.layout().count {
            // The line is shorter now.
            self.slot = self.layout().count - 1;
        }
        self.update_level();
    }

    pub fn write_data(&mut self, val: u16, source: &impl DmaSource) {
        self.wait(source, |vdp| !vdp.is_dma_running || vdp.is_fill());
        if self.is_command_pending {
            self.use_command();
        }
        // A write in the middle of a fill gets in between.
        self.is_dma_running = false;
        self.wait(source, |vdp| vdp.fifo_count < 4);
        self.push_fifo(val);
        if !self.is_mode_5() {
            let entry = &mut self.fifo[(self.fifo_next + 3) % 4];
            entry.code = entry.code & 2 | 1;
        }
        self.advance_address();
    }

    pub fn read_data(&mut self, source: &impl DmaSource) -> u16 {
        if self.is_command_pending {
            self.use_command();
        }
        let is_readable = matches!(
            self.code,
            VRAM_READ | CRAM_READ | VSRAM_READ | VRAM_READ_BYTE
        );
        if is_readable {
            self.wait(source, |vdp| vdp.is_read_ready);
        }
        // Otherwise the real console hangs.
        self.is_read_ready = false;
        self.read_buffer
    }

    /// Read the status. The chip does not drive the upper bits.
    pub fn read_control(&mut self) -> u16 {
        if self.is_command_pending {
            self.is_command_pending = false;
            self.address = self.address_latch;
            self.code = self.code & DMA | self.code_latch & !DMA;
        }
        let status = self.status();
        self.is_sprite_overflow = false;
        self.is_sprite_collision = false;
        status
    }

    pub fn status(&self) -> u16 {
        [
            self.is_pal,
            self.code & DMA != 0,
            self.slot > self.layout().h_blank,
            !self.is_drawing() && !self.is_blank_flag_late(),
            self.is_odd_field,
            self.is_sprite_collision,
            self.is_sprite_overflow,
            self.is_frame_interrupt_pending,
            self.fifo_count == 4,
            self.fifo_count == 0,
        ]
        .iter()
        .enumerate()
        .fold(0, |status, (bit, &is_set)| status | (is_set as u16) << bit)
    }

    /// The flag for the vertical blank rises a little after the V counter
    /// counts. Programs that wait for it see the horizontal interrupt first.
    fn is_blank_flag_late(&self) -> bool {
        const DELAY: usize = 2;
        let start = self.layout().line_change;
        self.regs[reg::MODE_2] & 0x40 != 0
            && self.v_counter == self.height()
            && (start..start + DELAY).contains(&self.slot)
    }

    /// H and V counters as they are now
    fn counters(&self) -> u16 {
        let mut line = self.v_counter;
        if self.regs[reg::MODE_4] & 0x02 != 0 {
            line = if self.is_double_height() {
                line << 1
            } else {
                line & 0x1FE
            };
            line |= line >> 8 & 1;
        }
        line << 8 | self.layout().h_counter[self.slot] as u16
    }

    pub fn read_counters(&self) -> u16 {
        if self.regs[reg::MODE_1] & 2 != 0 {
            self.hv_latch
        } else {
            self.counters()
        }
    }

    /// Write the register that is meant for tests of the chip.
    pub fn write_test(&mut self, val: u16) {
        self.test = val;
    }
}

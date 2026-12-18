//! Memory bus: RAM, BIOS, scratchpad and I/O dispatch.

use crate::cdrom::CdRom;
use crate::dma::{Dma, DmaChannel};
use crate::gpu::Gpu;
use crate::irq::*;
use crate::spu::Spu;
use crate::timers::Timer;
use crate::{Ps1Error, BIOS_SIZE, RAM_SIZE, SCRATCHPAD_SIZE};
use emu_core::cpu_mips_r3000a::MemoryR3000A;

/// PS1 memory bus — connects CPU to RAM, BIOS, GPU, SPU, DMA, etc.
pub struct Ps1Bus {
    /// Main RAM (2 MB)
    pub(crate) ram: Vec<u8>,
    /// BIOS ROM (512 KB)
    pub(crate) bios: Vec<u8>,
    /// Scratchpad / D-Cache (1 KB)
    pub(crate) scratchpad: Vec<u8>,
    /// GPU
    pub gpu: Gpu,
    /// SPU
    pub spu: Spu,
    /// DMA controller
    pub(crate) dma: Dma,
    /// Interrupt controller
    pub(crate) irq: InterruptController,
    /// Timers (3)
    pub(crate) timers: [Timer; 3],
    /// BIOS loaded flag
    pub(crate) bios_loaded: bool,
    /// CD-ROM controller
    pub(crate) cdrom: CdRom,
    /// Joypad state
    pub(crate) joy_data: u16,
    /// Joypad status
    pub(crate) joy_stat: u32,
    /// Joypad control
    pub(crate) joy_ctrl: u16,
    /// Memory control registers
    pub(crate) mem_ctrl: [u32; 9],
    /// RAM size register
    pub(crate) ram_size_reg: u32,
    /// Cache control register
    pub(crate) cache_ctrl: u32,
}

impl Default for Ps1Bus {
    fn default() -> Self {
        Self::new()
    }
}

impl Ps1Bus {
    pub fn new() -> Self {
        Self {
            ram: vec![0; RAM_SIZE],
            bios: vec![0; BIOS_SIZE],
            scratchpad: vec![0; SCRATCHPAD_SIZE],
            gpu: Gpu::new(),
            spu: Spu::new(),
            dma: Dma::new(),
            irq: InterruptController::new(),
            timers: Default::default(),
            bios_loaded: false,
            cdrom: CdRom::new(),
            joy_data: 0xFFFF,
            joy_stat: 0x05, // TX Ready 1 + TX Ready 2
            joy_ctrl: 0,
            mem_ctrl: [0; 9],
            ram_size_reg: 0,
            cache_ctrl: 0,
        }
    }

    pub fn reset(&mut self) {
        self.ram.fill(0);
        self.scratchpad.fill(0);
        self.gpu.reset();
        self.spu.reset();
        self.dma.reset();
        self.irq.reset();
        self.timers = Default::default();
        self.cdrom.reset();
        // Don't clear bios or disc_data
    }

    pub fn load_bios(&mut self, data: &[u8]) -> Result<(), Ps1Error> {
        if data.len() != BIOS_SIZE {
            return Err(Ps1Error::InvalidBiosSize(data.len()));
        }
        self.bios[..BIOS_SIZE].copy_from_slice(data);
        self.bios_loaded = true;
        Ok(())
    }

    pub fn load_exe(&mut self, data: &[u8]) -> Result<(), Ps1Error> {
        // PS-X EXE format: 0x800 byte header + code
        if data.len() < 0x800 || &data[0..8] != b"PS-X EXE" {
            return Err(Ps1Error::InvalidImage);
        }

        let pc = u32::from_le_bytes([data[0x10], data[0x11], data[0x12], data[0x13]]);
        let _gp = u32::from_le_bytes([data[0x14], data[0x15], data[0x16], data[0x17]]);
        let dest = u32::from_le_bytes([data[0x18], data[0x19], data[0x1A], data[0x1B]]);
        let size = u32::from_le_bytes([data[0x1C], data[0x1D], data[0x1E], data[0x1F]]);
        let _sp = u32::from_le_bytes([data[0x30], data[0x31], data[0x32], data[0x33]]);

        // Copy code to RAM
        let code = &data[0x800..];
        let dest_phys = dest & 0x1FFF_FFFF;
        let end = (dest_phys as usize) + (size as usize).min(code.len());
        if end <= self.ram.len() {
            self.ram[dest_phys as usize..end].copy_from_slice(&code[..(end - dest_phys as usize)]);
        }

        // Store initial PC for the CPU to use after BIOS boot
        // (In practice, this is called after BIOS has initialized, or we patch the BIOS)
        let _ = pc; // The system will set PC after BIOS boot

        Ok(())
    }

    // ========================================================================
    // I/O read dispatch
    // ========================================================================

    pub(crate) fn io_read_byte(&self, addr: u32) -> u8 {
        match addr {
            // CD-ROM registers (0x1F801800-0x1F801803)
            0x1F80_1800 => self.cdrom.read_status(),
            0x1F80_1801 => self.cdrom.read_response(),
            0x1F80_1802 => self.cdrom.read_data(),
            0x1F80_1803 => {
                let index = self.cdrom.index;
                match index & 1 {
                    0 => self.cdrom.irq_enable | 0xE0,
                    1 => self.cdrom.irq_flag | 0xE0,
                    _ => unreachable!(),
                }
            }
            // Expansion Region 2 (0x1F802000-0x1F802FFF) — return 0xFF (no expansion hw)
            0x1F80_2000..=0x1F80_2FFF => 0xFF,
            _ => 0,
        }
    }

    pub(crate) fn io_read_halfword(&self, addr: u32) -> u16 {
        match addr {
            // Interrupt controller
            0x1F80_1070 => self.irq.status,
            0x1F80_1074 => self.irq.mask,

            // SPU registers (0x1F801C00-0x1F801FFF)
            0x1F80_1C00..=0x1F80_1FFF => {
                let offset = addr - 0x1F80_1C00;
                self.spu.read_register(offset)
            }

            // Timer registers
            0x1F80_1100 => self.timers[0].counter,
            0x1F80_1104 => self.timers[0].read_mode(),
            0x1F80_1108 => self.timers[0].target,
            0x1F80_1110 => self.timers[1].counter,
            0x1F80_1114 => self.timers[1].read_mode(),
            0x1F80_1118 => self.timers[1].target,
            0x1F80_1120 => self.timers[2].counter,
            0x1F80_1124 => self.timers[2].read_mode(),
            0x1F80_1128 => self.timers[2].target,

            // Joypad
            0x1F80_1040 => self.joy_data,
            0x1F80_1044 => (self.joy_stat | 0x05) as u16, // Always report TX Ready
            0x1F80_104A => self.joy_ctrl,

            // Expansion Region 2 — no expansion hardware
            0x1F80_2000..=0x1F80_2FFF => 0xFFFF,

            _ => 0,
        }
    }

    pub(crate) fn io_read_word(&self, addr: u32) -> u32 {
        match addr {
            // Interrupt controller
            0x1F80_1070 => self.irq.status as u32,
            0x1F80_1074 => self.irq.mask as u32,

            // DMA registers
            0x1F80_1080..=0x1F80_10EF => {
                let ch = ((addr - 0x1F80_1080) >> 4) as usize;
                let reg = (addr & 0xF) as usize;
                if ch < 7 {
                    match reg {
                        0 => self.dma.channels[ch].base,
                        4 => self.dma.channels[ch].block_control,
                        8 => self.dma.channels[ch].control,
                        _ => 0,
                    }
                } else {
                    0
                }
            }
            0x1F80_10F0 => self.dma.control,
            0x1F80_10F4 => self.dma.interrupt,

            // GPU
            0x1F80_1810 => self.gpu.gpuread(),
            0x1F80_1814 => self.gpu.gpustat(),

            // MDEC (Motion Decoder) — stub
            0x1F80_1820 => 0,           // MDEC data/response
            0x1F80_1824 => 0x8000_0000, // MDEC status: ready, no DMA

            // Timer registers
            0x1F80_1100 => self.timers[0].counter as u32,
            0x1F80_1104 => self.timers[0].read_mode() as u32,
            0x1F80_1108 => self.timers[0].target as u32,
            0x1F80_1110 => self.timers[1].counter as u32,
            0x1F80_1114 => self.timers[1].read_mode() as u32,
            0x1F80_1118 => self.timers[1].target as u32,
            0x1F80_1120 => self.timers[2].counter as u32,
            0x1F80_1124 => self.timers[2].read_mode() as u32,
            0x1F80_1128 => self.timers[2].target as u32,

            // Joypad
            0x1F80_1040 => self.joy_data as u32,
            0x1F80_1044 => self.joy_stat | 0x05, // Always report TX Ready
            0x1F80_104E => 0,                    // JOY_BAUD

            // Memory control
            0x1F80_1000..=0x1F80_1020 => {
                let idx = ((addr - 0x1F80_1000) / 4) as usize;
                self.mem_ctrl.get(idx).copied().unwrap_or(0)
            }
            0x1F80_1060 => self.ram_size_reg,

            // SPU
            0x1F80_1C00..=0x1F80_1FFF => {
                let offset = addr - 0x1F80_1C00;
                let lo = self.spu.read_register(offset) as u32;
                let hi = self.spu.read_register(offset + 2) as u32;
                lo | (hi << 16)
            }

            // Expansion Region 2 — no expansion hardware
            0x1F80_2000..=0x1F80_2FFF => 0xFFFF_FFFF,

            _ => 0,
        }
    }

    // ========================================================================
    // I/O write dispatch
    // ========================================================================

    pub(crate) fn io_write_byte(&mut self, addr: u32, val: u8) {
        match addr {
            // CD-ROM registers
            0x1F80_1800 => {
                // Index register (bits 0-1)
                self.cdrom.index = val & 3;
            }
            0x1F80_1801 => {
                let index = self.cdrom.index;
                match index {
                    0 => {
                        // Command register
                        self.cdrom.execute_command(val);
                        // Raise CD-ROM IRQ immediately if flag matches enable
                        if (self.cdrom.irq_flag & self.cdrom.irq_enable) != 0 {
                            self.irq.raise(IRQ_CDROM);
                        }
                    }
                    1 => {
                        // Sound Map Data Out (stub)
                    }
                    2 => {
                        // Sound Map Coding Info (stub)
                    }
                    3 => {
                        // Audio Volume Apply (stub)
                    }
                    _ => {}
                }
            }
            0x1F80_1802 => {
                let index = self.cdrom.index;
                match index {
                    0 => self.cdrom.params.push(val), // Parameter FIFO
                    1 => self.cdrom.irq_enable = val & 0x1F,
                    2 => {
                        // Audio Volume Left->Left (stub)
                    }
                    3 => {
                        // Audio Volume Right->Left (stub)
                    }
                    _ => {}
                }
            }
            0x1F80_1803 => {
                let index = self.cdrom.index;
                match index {
                    0 => {
                        // Request register
                        if val & 0x80 != 0 {
                            // Want data — load sector into data FIFO if available
                            self.cdrom.load_data_fifo();
                        } else {
                            // Clear data FIFO
                            self.cdrom.data_fifo.clear();
                            self.cdrom.data_fifo_pos.set(0);
                        }
                    }
                    1 => {
                        // Interrupt flag acknowledge
                        let was_data_irq = self.cdrom.irq_flag == 1 && self.cdrom.read_active;
                        self.cdrom.irq_flag &= !(val & 0x1F);
                        if val & 0x40 != 0 {
                            self.cdrom.params.clear();
                        }
                        // DON'T deliver pending 2nd responses here — they must be
                        // delivered via step() with proper timing. Immediate delivery
                        // causes the BIOS to lose the INT2/INT5 when it acknowledges
                        // I_STAT in the same interrupt handler that processed INT3.
                        // Instead, ensure step() will deliver soon by setting a
                        // minimal delivery delay if it hasn't been set or has expired.
                        if self.cdrom.irq_flag == 0
                            && self.cdrom.pending_irq != 0
                            && self.cdrom.delivery_delay == 0
                        {
                            self.cdrom.delivery_delay = 1;
                        }
                        // If we just acknowledged a sector data INT1, advance to next sector
                        if was_data_irq && self.cdrom.irq_flag == 0 {
                            self.cdrom.advance_read();
                        }
                    }
                    2 => {
                        // Audio Volume Left->Right (stub)
                    }
                    3 => {
                        // Audio Volume Apply Changes (stub)
                    }
                    _ => {}
                }
            }
            _ => {}
        }
    }

    pub(crate) fn io_write_halfword(&mut self, addr: u32, val: u16) {
        match addr {
            // Interrupt controller
            0x1F80_1070 => self.irq.status &= val, // Write 0 to acknowledge
            0x1F80_1074 => self.irq.mask = val,

            // SPU registers
            0x1F80_1C00..=0x1F80_1FFF => {
                let offset = addr - 0x1F80_1C00;
                self.spu.write_register(offset, val);
            }

            // Timer registers
            0x1F80_1100 => self.timers[0].counter = val,
            0x1F80_1104 => self.timers[0].write_mode(val),
            0x1F80_1108 => self.timers[0].target = val,
            0x1F80_1110 => self.timers[1].counter = val,
            0x1F80_1114 => self.timers[1].write_mode(val),
            0x1F80_1118 => self.timers[1].target = val,
            0x1F80_1120 => self.timers[2].counter = val,
            0x1F80_1124 => self.timers[2].write_mode(val),
            0x1F80_1128 => self.timers[2].target = val,

            // Joypad
            0x1F80_104A => self.joy_ctrl = val,

            _ => {}
        }
    }

    pub(crate) fn io_write_word(&mut self, addr: u32, val: u32) {
        match addr {
            // Interrupt controller
            0x1F80_1070 => self.irq.status &= val as u16,
            0x1F80_1074 => self.irq.mask = val as u16,

            // DMA registers
            0x1F80_1080..=0x1F80_10EF => {
                let ch = ((addr - 0x1F80_1080) >> 4) as usize;
                let reg = (addr & 0xF) as usize;
                if ch < 7 {
                    match reg {
                        0 => self.dma.channels[ch].base = val & 0x00FF_FFFC,
                        4 => self.dma.channels[ch].block_control = val,
                        8 => {
                            self.dma.channels[ch].control = val;
                            if self.dma.channels[ch].active() && self.dma.channel_enabled(ch) {
                                self.execute_dma(ch);
                            }
                        }
                        _ => {}
                    }
                }
            }
            0x1F80_10F0 => self.dma.control = val,
            0x1F80_10F4 => {
                // DICR: bits 24-30 are acknowledged by writing 1
                let ack = (val >> 24) & 0x7F;
                let prev = self.dma.interrupt;
                self.dma.interrupt = (val & 0x00FF_803F) | ((prev & !(ack << 24)) & 0x7F00_0000);
            }

            // GPU
            0x1F80_1810 => self.gpu.gp0_write(val),
            0x1F80_1814 => self.gpu.gp1_write(val),

            // MDEC (Motion Decoder) — stub
            0x1F80_1820 => {} // MDEC command/parameter
            0x1F80_1824 => {} // MDEC control/reset

            // Timer registers (word access)
            0x1F80_1100 => self.timers[0].counter = val as u16,
            0x1F80_1104 => self.timers[0].write_mode(val as u16),
            0x1F80_1108 => self.timers[0].target = val as u16,
            0x1F80_1110 => self.timers[1].counter = val as u16,
            0x1F80_1114 => self.timers[1].write_mode(val as u16),
            0x1F80_1118 => self.timers[1].target = val as u16,
            0x1F80_1120 => self.timers[2].counter = val as u16,
            0x1F80_1124 => self.timers[2].write_mode(val as u16),
            0x1F80_1128 => self.timers[2].target = val as u16,

            // Joypad
            0x1F80_1040 => self.joy_data = val as u16,
            0x1F80_1044 => {} // Read-only status
            0x1F80_104A => self.joy_ctrl = val as u16,

            // Memory control
            0x1F80_1000..=0x1F80_1020 => {
                let idx = ((addr - 0x1F80_1000) / 4) as usize;
                if idx < self.mem_ctrl.len() {
                    self.mem_ctrl[idx] = val;
                }
            }
            0x1F80_1060 => self.ram_size_reg = val,

            // SPU
            0x1F80_1C00..=0x1F80_1FFF => {
                let offset = addr - 0x1F80_1C00;
                self.spu.write_register(offset, val as u16);
                self.spu.write_register(offset + 2, (val >> 16) as u16);
            }

            // Cache control (FFFE0130)
            0x1FFE_0130 => self.cache_ctrl = val,

            _ => {}
        }
    }

    // ========================================================================
    // DMA execution
    // ========================================================================

    pub(crate) fn execute_dma(&mut self, ch: usize) {
        let channel = self.dma.channels[ch].clone();
        match channel.sync_mode() {
            0 => self.dma_block_transfer(ch, &channel),
            1 => self.dma_block_transfer(ch, &channel),
            2 => self.dma_linked_list(ch, &channel),
            _ => {}
        }

        // Mark transfer complete
        self.dma.channels[ch].control &= !(1 << 24); // Clear enable bit
        self.dma.channels[ch].control &= !(1 << 28); // Clear trigger

        // Set channel interrupt flag
        self.dma.interrupt |= 1 << (24 + ch);
        if self.dma.irq_active() {
            self.irq.raise(IRQ_DMA);
        }
    }

    pub(crate) fn dma_block_transfer(&mut self, ch: usize, channel: &DmaChannel) {
        let mut addr = channel.base & 0x1F_FFFC;
        let word_count = match channel.sync_mode() {
            0 => {
                let n = channel.block_control & 0xFFFF;
                if n == 0 {
                    0x10000
                } else {
                    n
                }
            }
            1 => {
                let block_size = channel.block_control & 0xFFFF;
                let block_count = (channel.block_control >> 16) & 0xFFFF;
                block_size * block_count
            }
            _ => return,
        };

        let step: i32 = if channel.step_backward() { -4 } else { 4 };

        // OTC (channel 6): Ordering Table Clear — writes reverse linked-list into RAM
        if ch == 6 {
            for i in 0..word_count {
                let phys = (addr & 0x1F_FFFF) as usize;
                let data = if i == word_count - 1 {
                    0x00FF_FFFFu32 // End-of-list marker
                } else {
                    (addr.wrapping_sub(4)) & 0x1F_FFFF // Pointer to previous entry
                };
                if phys + 3 < self.ram.len() {
                    self.ram[phys] = data as u8;
                    self.ram[phys + 1] = (data >> 8) as u8;
                    self.ram[phys + 2] = (data >> 16) as u8;
                    self.ram[phys + 3] = (data >> 24) as u8;
                }
                addr = addr.wrapping_sub(4); // OTC always steps backward
            }
            return;
        }

        if channel.direction_to_ram() {
            // Device → RAM
            for _ in 0..word_count {
                let data = match ch {
                    2 => self.gpu.gpuread(),          // GPU read
                    3 => self.cdrom.read_data_word(), // CD-ROM
                    _ => 0,
                };
                let phys = (addr & 0x1F_FFFF) as usize;
                if phys + 3 < self.ram.len() {
                    self.ram[phys] = data as u8;
                    self.ram[phys + 1] = (data >> 8) as u8;
                    self.ram[phys + 2] = (data >> 16) as u8;
                    self.ram[phys + 3] = (data >> 24) as u8;
                }
                addr = (addr as i32 + step) as u32;
            }
        } else {
            // RAM → Device
            for _ in 0..word_count {
                let phys = (addr & 0x1F_FFFF) as usize;
                let data = if phys + 3 < self.ram.len() {
                    self.ram[phys] as u32
                        | (self.ram[phys + 1] as u32) << 8
                        | (self.ram[phys + 2] as u32) << 16
                        | (self.ram[phys + 3] as u32) << 24
                } else {
                    0
                };
                match ch {
                    2 => self.gpu.gp0_write(data), // GPU write
                    4 => {
                        // SPU DMA write
                        self.spu.write_register(0x1A8, data as u16);
                        self.spu.write_register(0x1A8, (data >> 16) as u16);
                    }
                    _ => {}
                }
                addr = (addr as i32 + step) as u32;
            }
        }
    }

    pub(crate) fn dma_linked_list(&mut self, ch: usize, channel: &DmaChannel) {
        // Only GPU (channel 2) uses linked list mode
        if ch != 2 {
            return;
        }
        if channel.direction_to_ram() {
            return; // Linked list is RAM → GPU only
        }

        let mut addr = channel.base & 0x1F_FFFC;
        let mut safety = 0u32;

        loop {
            let phys = (addr & 0x1F_FFFF) as usize;
            let header = if phys + 3 < self.ram.len() {
                self.ram[phys] as u32
                    | (self.ram[phys + 1] as u32) << 8
                    | (self.ram[phys + 2] as u32) << 16
                    | (self.ram[phys + 3] as u32) << 24
            } else {
                0x00FF_FFFF // Terminate
            };

            let word_count = header >> 24;
            for i in 1..=word_count {
                let data_addr = ((addr + i * 4) & 0x1F_FFFF) as usize;
                let data = if data_addr + 3 < self.ram.len() {
                    self.ram[data_addr] as u32
                        | (self.ram[data_addr + 1] as u32) << 8
                        | (self.ram[data_addr + 2] as u32) << 16
                        | (self.ram[data_addr + 3] as u32) << 24
                } else {
                    0
                };
                self.gpu.gp0_write(data);
            }

            // Next node
            if header & 0x00FF_FFFF == 0x00FF_FFFF {
                break; // End marker
            }
            addr = header & 0x1F_FFFC;

            safety += 1;
            if safety > 0x10_0000 {
                break; // Safety limit
            }
        }
    }
}

impl MemoryR3000A for Ps1Bus {
    fn read_byte(&self, addr: u32) -> u8 {
        match addr {
            // Main RAM (2 MB, mirrored 4× across first 8 MB)
            0x0000_0000..=0x007F_FFFF => self.ram[(addr & 0x1F_FFFF) as usize],

            // Scratchpad (1 KB)
            0x1F80_0000..=0x1F80_03FF => self.scratchpad[(addr & 0x3FF) as usize],

            // I/O ports
            0x1F80_1000..=0x1F80_2FFF => self.io_read_byte(addr),

            // BIOS ROM (512 KB)
            0x1FC0_0000..=0x1FC7_FFFF => self.bios[(addr & 0x7_FFFF) as usize],

            // Expansion Region 1 (return 0xFF for unmapped)
            0x1F00_0000..=0x1F7F_FFFF => 0xFF,

            // Cache control
            0x1FFE_0000..=0x1FFE_FFFF => 0,

            _ => 0,
        }
    }

    fn read_halfword(&self, addr: u32) -> u16 {
        match addr {
            0x0000_0000..=0x007F_FFFF => {
                let a = (addr & 0x1F_FFFE) as usize;
                self.ram[a] as u16 | (self.ram[a + 1] as u16) << 8
            }
            0x1F80_0000..=0x1F80_03FF => {
                let a = (addr & 0x3FE) as usize;
                self.scratchpad[a] as u16 | (self.scratchpad[a + 1] as u16) << 8
            }
            0x1F80_1000..=0x1F80_2FFF => self.io_read_halfword(addr),
            0x1FC0_0000..=0x1FC7_FFFF => {
                let a = (addr & 0x7_FFFE) as usize;
                self.bios[a] as u16 | (self.bios[a + 1] as u16) << 8
            }
            0x1F00_0000..=0x1F7F_FFFF => 0xFFFF,
            _ => 0,
        }
    }

    fn read_word(&self, addr: u32) -> u32 {
        match addr {
            0x0000_0000..=0x007F_FFFF => {
                let a = (addr & 0x1F_FFFC) as usize;
                self.ram[a] as u32
                    | (self.ram[a + 1] as u32) << 8
                    | (self.ram[a + 2] as u32) << 16
                    | (self.ram[a + 3] as u32) << 24
            }
            0x1F80_0000..=0x1F80_03FF => {
                let a = (addr & 0x3FC) as usize;
                self.scratchpad[a] as u32
                    | (self.scratchpad[a + 1] as u32) << 8
                    | (self.scratchpad[a + 2] as u32) << 16
                    | (self.scratchpad[a + 3] as u32) << 24
            }
            0x1F80_1000..=0x1F80_2FFF => self.io_read_word(addr),
            0x1FC0_0000..=0x1FC7_FFFF => {
                let a = (addr & 0x7_FFFC) as usize;
                self.bios[a] as u32
                    | (self.bios[a + 1] as u32) << 8
                    | (self.bios[a + 2] as u32) << 16
                    | (self.bios[a + 3] as u32) << 24
            }
            0x1FFE_0130 => self.cache_ctrl,
            0x1F00_0000..=0x1F7F_FFFF => 0xFFFF_FFFF,
            _ => 0,
        }
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        match addr {
            0x0000_0000..=0x007F_FFFF => self.ram[(addr & 0x1F_FFFF) as usize] = val,
            0x1F80_0000..=0x1F80_03FF => self.scratchpad[(addr & 0x3FF) as usize] = val,
            0x1F80_1000..=0x1F80_2FFF => self.io_write_byte(addr, val),
            _ => {}
        }
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        match addr {
            0x0000_0000..=0x007F_FFFF => {
                let a = (addr & 0x1F_FFFE) as usize;
                self.ram[a] = val as u8;
                self.ram[a + 1] = (val >> 8) as u8;
            }
            0x1F80_0000..=0x1F80_03FF => {
                let a = (addr & 0x3FE) as usize;
                self.scratchpad[a] = val as u8;
                self.scratchpad[a + 1] = (val >> 8) as u8;
            }
            0x1F80_1000..=0x1F80_2FFF => self.io_write_halfword(addr, val),
            _ => {}
        }
    }

    fn write_word(&mut self, addr: u32, val: u32) {
        match addr {
            0x0000_0000..=0x007F_FFFF => {
                let a = (addr & 0x1F_FFFC) as usize;
                self.ram[a] = val as u8;
                self.ram[a + 1] = (val >> 8) as u8;
                self.ram[a + 2] = (val >> 16) as u8;
                self.ram[a + 3] = (val >> 24) as u8;
            }
            0x1F80_0000..=0x1F80_03FF => {
                let a = (addr & 0x3FC) as usize;
                self.scratchpad[a] = val as u8;
                self.scratchpad[a + 1] = (val >> 8) as u8;
                self.scratchpad[a + 2] = (val >> 16) as u8;
                self.scratchpad[a + 3] = (val >> 24) as u8;
            }
            0x1F80_1000..=0x1F80_2FFF => self.io_write_word(addr, val),
            0x1FFE_0130 => self.cache_ctrl = val,
            _ => {}
        }
    }

    fn irq_pending(&self) -> bool {
        self.irq.pending()
    }
}

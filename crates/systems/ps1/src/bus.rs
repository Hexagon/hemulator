//! Memory bus: RAM, BIOS, scratchpad and I/O dispatch.

use crate::cdrom::CdRom;
use crate::dma::{Dma, DmaChannel};
use crate::gpu::Gpu;
use crate::irq::*;
use crate::spu::Spu;
use crate::timers::{RootCounters, VideoTicks};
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
    pub(crate) timers: RootCounters,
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
    /// Captured debug TTY output
    pub(crate) tty: String,
    /// CPU cycles accumulated towards the next SPU sample (768 per sample)
    pub(crate) spu_cycles: u32,
    /// CPU cycles the bus was held by DMA, charged to the CPU on the next tick
    pub(crate) dma_stall: u32,
    /// CPU cycles not yet applied to the peripherals (see [`Ps1Bus::sync`])
    pub(crate) pending_cycles: u32,
    /// VBlank started since the frame loop last checked
    pub(crate) frame_done: bool,
}

/// Peripherals are brought up to date at least every this many CPU cycles,
/// and always before an I/O register access.
pub const SYNC_INTERVAL: u32 = 32;

/// System clocks per SPU sample (33.8688 MHz / 44100 Hz).
pub const CYCLES_PER_SPU_SAMPLE: u32 = 768;

/// What happened during [`Ps1Bus::tick`].
#[derive(Debug, Default, Clone, Copy)]
pub struct TickResult {
    /// VBlank started: a frame is complete.
    pub vblank_started: bool,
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
            timers: RootCounters::new(),
            spu_cycles: 0,
            dma_stall: 0,
            pending_cycles: 0,
            frame_done: false,
            bios_loaded: false,
            cdrom: CdRom::new(),
            joy_data: 0xFFFF,
            joy_stat: 0x05, // TX Ready 1 + TX Ready 2
            joy_ctrl: 0,
            mem_ctrl: [0; 9],
            ram_size_reg: 0,
            cache_ctrl: 0,
            tty: String::new(),
        }
    }

    pub fn reset(&mut self) {
        self.ram.fill(0);
        self.scratchpad.fill(0);
        self.gpu.reset();
        self.spu.reset();
        self.dma.reset();
        self.irq.reset();
        self.timers.reset();
        self.spu_cycles = 0;
        self.dma_stall = 0;
        self.pending_cycles = 0;
        self.frame_done = false;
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

    /// Account for `cycles` CPU cycles; peripherals catch up in batches.
    #[inline]
    pub fn add_cycles(&mut self, cycles: u32) {
        self.pending_cycles += cycles;
        if self.pending_cycles >= SYNC_INTERVAL {
            self.sync();
        }
    }

    /// Bring all peripherals up to the current CPU time.
    pub fn sync(&mut self) {
        let cycles = std::mem::take(&mut self.pending_cycles);
        if cycles > 0 && self.tick(cycles).vblank_started {
            self.frame_done = true;
        }
    }

    /// Advance all peripherals by `cycles` system clocks.
    pub fn tick(&mut self, cycles: u32) -> TickResult {
        let mut result = TickResult::default();
        let video = self.gpu.advance(cycles);

        if video.hblank_started {
            self.timers.hblank(true);
        }
        let irqs = self.timers.advance(
            cycles,
            VideoTicks {
                dots: video.dots,
                hblanks: video.hblanks,
            },
        );
        if video.hblank_ended {
            self.timers.hblank(false);
        }
        for (n, bit) in [IRQ_TIMER0, IRQ_TIMER1, IRQ_TIMER2].into_iter().enumerate() {
            if irqs & (1 << n) != 0 {
                self.irq.raise(bit);
            }
        }

        if video.vblank_started {
            self.timers.vblank(true);
            self.irq.raise(IRQ_VBLANK);
            result.vblank_started = true;
        }
        if video.vblank_ended {
            self.timers.vblank(false);
        }

        // TODO: Clock the CD-ROM controller in system cycles instead of scanlines.
        if video.hblank_ended {
            self.cdrom.step();
        }
        if (self.cdrom.irq_flag & self.cdrom.irq_enable) != 0 {
            self.irq.raise(IRQ_CDROM);
        }

        // SPU: one stereo sample every 768 system clocks
        self.spu_cycles += cycles;
        while self.spu_cycles >= CYCLES_PER_SPU_SAMPLE {
            self.spu_cycles -= CYCLES_PER_SPU_SAMPLE;
            self.spu.tick_samples(1);
        }

        result
    }

    /// Copy an executable image into RAM and clear its BSS area.
    pub(crate) fn load_exe_image(&mut self, exe: &crate::exe::PsxExe) {
        let dest = (exe.dest & 0x1F_FFFF) as usize;
        let end = (dest + exe.image.len()).min(self.ram.len());
        self.ram[dest..end].copy_from_slice(&exe.image[..end - dest]);
        if exe.bss_size != 0 {
            let start = (exe.bss_addr & 0x1F_FFFF) as usize;
            let end = (start + exe.bss_size as usize).min(self.ram.len());
            self.ram[start..end].fill(0);
        }
    }

    /// Text written to the debug TTY (BIOS putchar and the expansion-2 DUART).
    pub fn take_tty_output(&mut self) -> String {
        std::mem::take(&mut self.tty)
    }

    // ========================================================================
    // I/O read dispatch
    // ========================================================================

    pub(crate) fn io_read_byte(&mut self, addr: u32) -> u8 {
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

    pub(crate) fn io_read_halfword(&mut self, addr: u32) -> u16 {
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
            0x1F80_1100..=0x1F80_112F => self.timers.read(addr - 0x1F80_1100),

            // Joypad
            0x1F80_1040 => self.joy_data,
            0x1F80_1044 => (self.joy_stat | 0x05) as u16, // Always report TX Ready
            0x1F80_104A => self.joy_ctrl,

            // Expansion Region 2 — no expansion hardware
            0x1F80_2000..=0x1F80_2FFF => 0xFFFF,

            _ => 0,
        }
    }

    pub(crate) fn io_read_word(&mut self, addr: u32) -> u32 {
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
            0x1F80_10F4 => self.dma.interrupt | ((self.dma.irq_active() as u32) << 31),

            // GPU
            0x1F80_1810 => self.gpu.gpuread(),
            0x1F80_1814 => self.gpu.gpustat(),

            // MDEC (Motion Decoder) — stub
            0x1F80_1820 => 0,           // MDEC data/response
            0x1F80_1824 => 0x8000_0000, // MDEC status: ready, no DMA

            // Timer registers
            0x1F80_1100..=0x1F80_112F => self.timers.read(addr - 0x1F80_1100) as u32,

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
            // Expansion 2 DUART channel A TX (debug TTY used by dev kits and test suites)
            0x1F80_2023 | 0x1F80_2080 => self.tty.push(val as char),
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
            0x1F80_1100..=0x1F80_112F => self.timers.write(addr - 0x1F80_1100, val),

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
            0x1F80_1100..=0x1F80_112F => self.timers.write(addr - 0x1F80_1100, val as u16),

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
        let words = match channel.sync_mode() {
            0 | 1 => self.dma_block_transfer(ch, &channel),
            2 => self.dma_linked_list(ch, &channel),
            _ => 0,
        };
        // TODO: Run DMA transfers over time (per-channel timing, chopping and
        // device request lines) instead of completing them at once.
        // The CPU is held off the bus while the DMA runs (about one cycle per word).
        self.dma_stall += words;

        // Mark transfer complete
        self.dma.channels[ch].control &= !(1 << 24); // Clear enable bit
        self.dma.channels[ch].control &= !(1 << 28); // Clear trigger

        // Set the channel's interrupt flag if its IRQ is enabled; the CPU
        // interrupt fires on the rising edge of the DICR master flag.
        let was_active = self.dma.irq_active();
        if self.dma.interrupt & (1 << (16 + ch)) != 0 {
            self.dma.interrupt |= 1 << (24 + ch);
        }
        if !was_active && self.dma.irq_active() {
            self.irq.raise(IRQ_DMA);
        }
    }

    pub(crate) fn dma_block_transfer(&mut self, ch: usize, channel: &DmaChannel) -> u32 {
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
            _ => return 0,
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
            return word_count;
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
        word_count
    }

    pub(crate) fn dma_linked_list(&mut self, ch: usize, channel: &DmaChannel) -> u32 {
        // Only GPU (channel 2) uses linked list mode
        if ch != 2 {
            return 0;
        }
        if channel.direction_to_ram() {
            return 0; // Linked list is RAM → GPU only
        }

        let mut addr = channel.base & 0x1F_FFFC;
        let mut safety = 0u32;
        let mut words = 0u32;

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
            words += word_count + 1;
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
        words
    }
}

impl MemoryR3000A for Ps1Bus {
    // Access times in CPU cycles. Approximations of the default memory
    // control settings the BIOS programs (psx-spx "Memory Control").
    // TODO: Derive BIOS/expansion/CD-ROM/SPU delays from the MEMCTRL delay
    // registers (1F801008h..1F801020h) instead of fixed defaults.
    fn fetch_cycles(&self, phys: u32) -> u32 {
        match phys {
            0x0000_0000..=0x007F_FFFF => 5,  // main RAM
            0x1FC0_0000..=0x1FC7_FFFF => 22, // BIOS ROM (8-bit bus)
            0x1F80_0000..=0x1F80_03FF => 1,  // scratchpad (no fetch on hardware)
            _ => 5,
        }
    }

    fn load_cycles(&self, phys: u32, width: u32) -> u32 {
        match phys {
            0x0000_0000..=0x007F_FFFF => 4,
            0x1F80_0000..=0x1F80_03FF => 0,
            0x1FC0_0000..=0x1FC7_FFFF => match width {
                1 => 6,
                2 => 12,
                _ => 24,
            },
            // CD-ROM controller (8-bit bus)
            0x1F80_1800..=0x1F80_180F => 8 * width.min(4),
            // SPU (16-bit bus, slow)
            0x1F80_1C00..=0x1F80_1FFF => 16 * width.div_ceil(2),
            0x1F80_1000..=0x1F80_17FF | 0x1F80_1810..=0x1F80_1BFF => 2,
            // Expansion regions (8-bit)
            0x1F00_0000..=0x1F7F_FFFF | 0x1F80_2000..=0x1F80_2FFF => 6 * width,
            _ => 2,
        }
    }

    fn icache_enabled(&self) -> bool {
        // Cache control register (FFFE0130h) bit 11: code cache enable
        self.cache_ctrl & (1 << 11) != 0
    }

    fn peek_byte(&self, addr: u32) -> u8 {
        match addr {
            0x0000_0000..=0x007F_FFFF => self.ram[(addr & 0x1F_FFFF) as usize],
            0x1F80_0000..=0x1F80_03FF => self.scratchpad[(addr & 0x3FF) as usize],
            0x1FC0_0000..=0x1FC7_FFFF => self.bios[(addr & 0x7_FFFF) as usize],
            // I/O registers have read side effects; not shown
            _ => 0,
        }
    }

    fn read_byte(&mut self, addr: u32) -> u8 {
        match addr {
            // Main RAM (2 MB, mirrored 4× across first 8 MB)
            0x0000_0000..=0x007F_FFFF => self.ram[(addr & 0x1F_FFFF) as usize],

            // Scratchpad (1 KB)
            0x1F80_0000..=0x1F80_03FF => self.scratchpad[(addr & 0x3FF) as usize],

            // I/O ports
            0x1F80_1000..=0x1F80_2FFF => {
                self.sync();
                self.io_read_byte(addr)
            }

            // BIOS ROM (512 KB)
            0x1FC0_0000..=0x1FC7_FFFF => self.bios[(addr & 0x7_FFFF) as usize],

            // Expansion Region 1 (return 0xFF for unmapped)
            0x1F00_0000..=0x1F7F_FFFF => 0xFF,

            // Cache control
            0x1FFE_0000..=0x1FFE_FFFF => 0,

            _ => 0,
        }
    }

    fn read_halfword(&mut self, addr: u32) -> u16 {
        match addr {
            0x0000_0000..=0x007F_FFFF => {
                let a = (addr & 0x1F_FFFE) as usize;
                self.ram[a] as u16 | (self.ram[a + 1] as u16) << 8
            }
            0x1F80_0000..=0x1F80_03FF => {
                let a = (addr & 0x3FE) as usize;
                self.scratchpad[a] as u16 | (self.scratchpad[a + 1] as u16) << 8
            }
            0x1F80_1000..=0x1F80_2FFF => {
                self.sync();
                self.io_read_halfword(addr)
            }
            0x1FC0_0000..=0x1FC7_FFFF => {
                let a = (addr & 0x7_FFFE) as usize;
                self.bios[a] as u16 | (self.bios[a + 1] as u16) << 8
            }
            0x1F00_0000..=0x1F7F_FFFF => 0xFFFF,
            _ => 0,
        }
    }

    fn read_word(&mut self, addr: u32) -> u32 {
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
            0x1F80_1000..=0x1F80_2FFF => {
                self.sync();
                self.io_read_word(addr)
            }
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
            0x1F80_1000..=0x1F80_2FFF => {
                self.sync();
                self.io_write_byte(addr, val)
            }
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
            0x1F80_1000..=0x1F80_2FFF => {
                self.sync();
                self.io_write_halfword(addr, val)
            }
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
            0x1F80_1000..=0x1F80_2FFF => {
                self.sync();
                self.io_write_word(addr, val)
            }
            0x1FFE_0130 => self.cache_ctrl = val,
            _ => {}
        }
    }

    fn irq_pending(&self) -> bool {
        self.irq.pending()
    }
}

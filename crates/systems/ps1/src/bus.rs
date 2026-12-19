//! Memory bus: RAM, BIOS, scratchpad and I/O dispatch.

use crate::cdrom::CdRom;
use crate::dma::{Dma, DmaChannel};
use crate::gpu::Gpu;
use crate::irq::*;
use crate::mdec::Mdec;
use crate::sio::Sio0;
use crate::spu::Spu;
use crate::timers::{RootCounters, VideoTicks};
use crate::{Ps1Error, BIOS_SIZE, RAM_SIZE, SCRATCHPAD_SIZE};
use emu_core::cpu_mips_r3000a::MemoryR3000A;

/// Average cost of one SPU DMA word in request-synchronised mode.
const SPU_DMA_CYCLES_PER_WORD: u32 = 32;

/// PS1 memory bus — connects CPU to RAM, BIOS, GPU, SPU, DMA, etc.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Ps1Bus {
    /// Main RAM (2 MB)
    #[serde(with = "emu_core::serde_state::blob")]
    pub(crate) ram: Vec<u8>,
    /// BIOS ROM (512 KB)
    #[serde(skip)]
    pub(crate) bios: Vec<u8>,
    /// Scratchpad / D-Cache (1 KB)
    #[serde(with = "emu_core::serde_state::blob")]
    pub(crate) scratchpad: Vec<u8>,
    /// GPU
    pub gpu: Gpu,
    /// SPU
    pub spu: Spu,
    pub mdec: Mdec,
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
    /// SIO0: controllers and memory cards
    pub(crate) sio0: Sio0,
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
    /// Cycles until a running request-synchronised (mode 1) transfer
    /// completes, per channel. The data moves at once; the CPU keeps running
    /// between blocks and sees the channel busy until then.
    dma_busy: [u32; 7],
    /// MDEC channels (0 = in, 1 = out) waiting on the MDEC's data request:
    /// (current address, words left).
    mdec_dma: [Option<(u32, u32)>; 2],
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
    /// Replace this bus with `state` (deserialized from a save state),
    /// keeping what save states do not contain: the BIOS, the disc and the
    /// memory card contents. Controllers and cards stay as currently
    /// inserted; their protocol state comes from the save state when the
    /// same kind of device is present in both.
    pub(crate) fn restore_state(&mut self, mut state: Ps1Bus) {
        state.bios = std::mem::take(&mut self.bios);
        state.bios_loaded = self.bios_loaded;
        state.cdrom.adopt_disc(&mut self.cdrom);
        for (new, old) in state.sio0.slots.iter_mut().zip(self.sio0.slots.iter_mut()) {
            new.pad = match (old.pad.take(), new.pad.take()) {
                (Some(o), Some(mut n)) if o.kind == n.kind => {
                    n.input = o.input;
                    Some(n)
                }
                (o, _) => o,
            };
            new.card = match (old.card.take(), new.card.take()) {
                (Some(o), Some(mut n)) => {
                    n.adopt_media(o);
                    Some(n)
                }
                (o, _) => o,
            };
        }
        *self = state;
    }

    pub fn new() -> Self {
        Self {
            ram: vec![0; RAM_SIZE],
            bios: vec![0; BIOS_SIZE],
            scratchpad: vec![0; SCRATCHPAD_SIZE],
            gpu: Gpu::new(),
            spu: Spu::new(),
            mdec: Mdec::new(),
            dma: Dma::new(),
            irq: InterruptController::new(),
            timers: RootCounters::new(),
            spu_cycles: 0,
            dma_stall: 0,
            dma_busy: [0; 7],
            mdec_dma: [None; 2],
            pending_cycles: 0,
            frame_done: false,
            bios_loaded: false,
            cdrom: CdRom::new(),
            sio0: Sio0::new(),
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
        self.mdec.reset();
        self.dma.reset();
        self.irq.reset();
        self.timers.reset();
        self.spu_cycles = 0;
        self.dma_stall = 0;
        self.dma_busy = [0; 7];
        self.mdec_dma = [None; 2];
        self.pending_cycles = 0;
        self.frame_done = false;
        self.cdrom.reset(); // keeps the disc
        self.sio0.reset(); // keeps controllers and cards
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

        if self.sio0.advance(cycles) {
            self.irq.raise(IRQ_PAD);
        }

        for ch in 0..7 {
            if self.dma_busy[ch] > 0 {
                self.dma_busy[ch] = self.dma_busy[ch].saturating_sub(cycles);
                if self.dma_busy[ch] == 0 {
                    self.finish_dma(ch);
                }
            }
        }

        self.cdrom.advance(cycles);
        if self.cdrom.update_irq() {
            self.irq.raise(IRQ_CDROM);
        }

        // SPU: one stereo sample every 768 system clocks
        self.spu_cycles += cycles;
        while self.spu_cycles >= CYCLES_PER_SPU_SAMPLE {
            self.spu_cycles -= CYCLES_PER_SPU_SAMPLE;
            let cd = self.cdrom.audio_sample();
            self.spu.tick(cd);
        }
        if self.spu.take_irq() {
            self.irq.raise(IRQ_SPU);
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

    fn sio0_read(&mut self, addr: u32) -> u32 {
        match addr & 0xF {
            0x0 => self.sio0.read_data() as u32,
            0x4 => self.sio0.stat(),
            0x8 => self.sio0.mode() as u32,
            0xA => self.sio0.ctrl() as u32,
            0xE => self.sio0.baud() as u32,
            _ => 0,
        }
    }

    fn sio0_write(&mut self, addr: u32, val: u32) {
        match addr & 0xF {
            0x0 => self.sio0.write_data(val as u8),
            0x8 => self.sio0.write_mode(val as u16),
            0xA => self.sio0.write_ctrl(val as u16),
            0xE => self.sio0.write_baud(val as u16),
            _ => {}
        }
    }

    // ========================================================================
    // I/O read dispatch
    // ========================================================================

    pub(crate) fn io_read_byte(&mut self, addr: u32) -> u8 {
        match addr {
            0x1F80_1040..=0x1F80_104F => self.sio0_read(addr) as u8,
            0x1F80_1800..=0x1F80_1803 => self.cdrom.read(addr & 3),
            // Expansion Region 2 (0x1F802000-0x1F802FFF) — return 0xFF (no expansion hw)
            0x1F80_2000..=0x1F80_2FFF => 0xFF,
            _ => 0,
        }
    }

    pub(crate) fn io_read_halfword(&mut self, addr: u32) -> u16 {
        match addr {
            0x1F80_1040..=0x1F80_104F => self.sio0_read(addr) as u16,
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

            // Expansion Region 2 — no expansion hardware
            0x1F80_2000..=0x1F80_2FFF => 0xFFFF,

            _ => 0,
        }
    }

    pub(crate) fn io_read_word(&mut self, addr: u32) -> u32 {
        match addr {
            0x1F80_1040..=0x1F80_104F => self.sio0_read(addr),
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

            // MDEC (Motion Decoder)
            0x1F80_1820 => self.mdec.read_data(),
            0x1F80_1824 => self.mdec.status(),

            // Timer registers
            0x1F80_1100..=0x1F80_112F => self.timers.read(addr - 0x1F80_1100) as u32,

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
            0x1F80_1040..=0x1F80_104F => self.sio0_write(addr, val as u32),
            // Expansion 2 DUART channel A TX (debug TTY used by dev kits and test suites)
            0x1F80_2023 | 0x1F80_2080 => self.tty.push(val as char),
            0x1F80_1800..=0x1F80_1803 => {
                self.cdrom.write(addr & 3, val);
                if self.cdrom.update_irq() {
                    self.irq.raise(IRQ_CDROM);
                }
            }
            _ => {}
        }
    }

    pub(crate) fn io_write_halfword(&mut self, addr: u32, val: u16) {
        match addr {
            0x1F80_1040..=0x1F80_104F => self.sio0_write(addr, val as u32),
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

            _ => {}
        }
    }

    pub(crate) fn io_write_word(&mut self, addr: u32, val: u32) {
        match addr {
            0x1F80_1040..=0x1F80_104F => self.sio0_write(addr, val),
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
                            if ch < 2 && val & (1 << 24) == 0 {
                                // Stopping an MDEC channel drops its request.
                                self.mdec_dma[ch] = None;
                            }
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

            // MDEC (Motion Decoder)
            0x1F80_1820 => {
                self.mdec.write_command(val);
                self.service_mdec_dma();
            }
            0x1F80_1824 => self.mdec.write_control(val),

            // Timer registers (word access)
            0x1F80_1100..=0x1F80_112F => self.timers.write(addr - 0x1F80_1100, val as u16),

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
        if ch < 2 {
            // MDEC in/out move data while the MDEC requests it, so DMA0 and
            // DMA1 can be started in either order.
            let words = match channel.sync_mode() {
                0 => match channel.block_control & 0xFFFF {
                    0 => 0x10000,
                    n => n,
                },
                _ => {
                    // A block count of 0 runs until stopped (as 0x10000).
                    let blocks = match (channel.block_control >> 16) & 0xFFFF {
                        0 => 0x10000,
                        n => n,
                    };
                    (channel.block_control & 0xFFFF) * blocks
                }
            };
            self.mdec_dma[ch] = Some((channel.base & 0x1F_FFFC, words));
            self.service_mdec_dma();
            return;
        }
        let words = match channel.sync_mode() {
            0 | 1 => self.dma_block_transfer(ch, &channel),
            2 => self.dma_linked_list(ch, &channel),
            _ => 0,
        };
        // TODO: Run all DMA transfers over time (per-channel timing, chopping
        // and device request lines) instead of completing them at once.
        if ch == 4 && channel.sync_mode() == 1 {
            // SPU block transfers are paced by the SPU's data request; the
            // CPU runs in between (Jakub spu/memory-transfer timing).
            self.dma_busy[ch] = words.max(1) * SPU_DMA_CYCLES_PER_WORD;
            return;
        }
        // The CPU is held off the bus while the DMA runs (about one cycle per word).
        self.dma_stall += words;
        self.finish_dma(ch);
    }

    /// Move words for pending MDEC DMA channels while the MDEC accepts or
    /// provides data; complete a channel when its count is done.
    fn service_mdec_dma(&mut self) {
        loop {
            let mut moved = false;
            if let Some((addr, left)) = self.mdec_dma[0] {
                let mut addr = addr;
                let mut left = left;
                while left > 0 && self.mdec.wants_input() {
                    let w = self.ram_word(addr);
                    self.mdec.dma_write(w);
                    addr = addr.wrapping_add(4) & 0x1F_FFFC;
                    left -= 1;
                    moved = true;
                    self.dma_stall += 1;
                }
                if left == 0 {
                    self.mdec_dma[0] = None;
                    self.dma.channels[0].base = addr;
                    self.finish_dma(0);
                } else {
                    self.mdec_dma[0] = Some((addr, left));
                }
            }
            if let Some((addr, left)) = self.mdec_dma[1] {
                let mut addr = addr;
                let mut left = left;
                while left > 0 && self.mdec.output_words() > 0 {
                    let w = self.mdec.dma_read();
                    self.set_ram_word(addr, w);
                    addr = addr.wrapping_add(4) & 0x1F_FFFC;
                    left -= 1;
                    moved = true;
                    self.dma_stall += 1;
                }
                if left == 0 {
                    self.mdec_dma[1] = None;
                    self.dma.channels[1].base = addr;
                    self.finish_dma(1);
                } else {
                    self.mdec_dma[1] = Some((addr, left));
                }
            }
            if !moved {
                break;
            }
        }
    }

    fn ram_word(&self, addr: u32) -> u32 {
        let a = (addr & 0x1F_FFFC) as usize;
        u32::from_le_bytes([
            self.ram[a],
            self.ram[a + 1],
            self.ram[a + 2],
            self.ram[a + 3],
        ])
    }

    fn set_ram_word(&mut self, addr: u32, val: u32) {
        let a = (addr & 0x1F_FFFC) as usize;
        self.ram[a..a + 4].copy_from_slice(&val.to_le_bytes());
    }

    fn finish_dma(&mut self, ch: usize) {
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
                    4 => self.spu.dma_read(),         // SPU RAM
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
                        self.spu.dma_write(data);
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

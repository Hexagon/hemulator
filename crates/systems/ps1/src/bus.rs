//! Memory bus: RAM, BIOS, scratchpad and I/O dispatch.

use crate::cdrom::CdRom;
use crate::dma::{Dma, DmaChannel, CHCR_MASK, CHCR_MASK_OTC};
use crate::gpu::{Gpu, VideoClock};
use crate::irq::*;
use crate::mdec::Mdec;
use crate::sio::Sio0;
use crate::spu::Spu;
use crate::timers::{RootCounters, VideoTicks};
use crate::{Ps1Error, BIOS_SIZE, RAM_SIZE, SCRATCHPAD_SIZE};
use emu_core::cpu_mips_r3000a::MemoryR3000A;

/// Average cost of one SPU DMA word in request-synchronised mode.
const SPU_DMA_CYCLES_PER_WORD: u32 = 32;
/// Bus cycles of a CPU store to main RAM (same as a RAM load).
const RAM_WRITE_CYCLES: u32 = 5;
/// Cycles before a store in the write queue can start on the bus. Together
/// with [`RAM_WRITE_CYCLES`] fitted to Jakub dma/chain-looping, where a load
/// right after a store waits for it (16 cycles per loop iteration).
const STORE_LATENCY: u32 = 3;

/// CPU cycles between SyncMode 1 blocks until the device requests the next
/// one (Jakub dma/chopping: about 10 cycles per block).
const DMA_BLOCK_GAP: u64 = 10;
/// Extra cycles per chopping window on top of the CPU window
/// (Jakub dma/chopping: window period = DMA words + CPU cycles + 6).
const DMA_CHOP_GAP: u64 = 6;
/// Bus cycles of a linked-list node on top of its data words (header fetch).
const DMA_LIST_NODE_COST: u64 = 5;
/// CPU cycles between linked-list nodes.
const DMA_LIST_GAP: u64 = 8;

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

/// The console's video crystal, from the region letter that ends the BIOS
/// version text ("System ROM Version 2.2 12/04/95 E" is a European console).
/// The first Japanese models have no letter.
fn bios_video_clock(bios: &[u8]) -> VideoClock {
    const VERSION: &[u8] = b"System ROM Version";
    let version = bios
        .windows(VERSION.len())
        .rposition(|text| text == VERSION)
        .map(|start| &bios[start..])
        .and_then(|text| text.split(|&c| c == 0).next());
    match version.and_then(|text| text.trim_ascii_end().last()) {
        Some(b'E') => VideoClock::Pal,
        _ => VideoClock::Ntsc,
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
        self.gpu.set_video_clock(bios_video_clock(data));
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

        if self.gpu.take_irq() {
            self.irq.raise(IRQ_GPU);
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

        self.dma.run.now += cycles as u64;
        self.service_dma();

        if self.mdec.advance(cycles) && self.mdec_dma.iter().any(Option::is_some) {
            self.service_mdec_dma();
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
            // DMA registers are 32-bit: a narrow read sees its byte lane.
            0x1F80_1080..=0x1F80_10FF => (self.io_read_word(addr & !3) >> ((addr & 3) * 8)) as u8,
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

            // DMA registers (32-bit)
            0x1F80_1080..=0x1F80_10FF => (self.io_read_word(addr & !3) >> ((addr & 2) * 8)) as u16,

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
            // DMA registers are 32-bit: a narrow store writes the whole
            // register with the value in its byte lane (as Mednafen does).
            // libcd clears its DICR channel 3 enable with LBU/SB on
            // 1F8010F6h; dropping that store made every CD sector look like
            // the end of a movie frame (Tetris Plus FMV crash).
            0x1F80_1080..=0x1F80_10FF => {
                self.io_write_word(addr & !3, (val as u32) << ((addr & 3) * 8))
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

            // DMA registers (32-bit), see io_write_byte
            0x1F80_1080..=0x1F80_10FF => {
                self.io_write_word(addr & !3, (val as u32) << ((addr & 2) * 8))
            }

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
                        8 => self.write_chcr(ch, val),
                        _ => {}
                    }
                }
            }
            0x1F80_10F0 => self.write_dpcr(val),
            0x1F80_10F4 => {
                // DICR: bits 24-30 are acknowledged by writing 1
                let ack = (val >> 24) & 0x7F;
                let prev = self.dma.interrupt;
                let was_active = self.dma.irq_active();
                self.dma.interrupt = (val & 0x00FF_807F) | ((prev & !(ack << 24)) & 0x7F00_0000);
                // Bit 31 going 0 -> 1 raises IRQ3 whatever the cause, also a
                // write (force bit 15, or enabling a channel whose flag is
                // still set).
                if !was_active && self.dma.irq_active() {
                    self.irq.raise(IRQ_DMA);
                }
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
            0xFFFE_0130 => self.cache_ctrl = val,

            _ => {}
        }
    }

    // ========================================================================
    // DMA execution
    // ========================================================================

    /// Start the MDEC channels (0/1); they move data whenever the MDEC
    /// requests it, so DMA0 and DMA1 can be started in either order.
    fn start_mdec_dma(&mut self, ch: usize) {
        let channel = &self.dma.channels[ch];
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
                // `addr` is the start of the current macroblock; DMA1 places
                // each word at its offset in the 16x16 bitmap.
                while left > 0 && self.mdec.output_words() > 0 {
                    let w = self.mdec.dma_read();
                    self.set_ram_word(addr.wrapping_add(w.offset * 4) & 0x1F_FFFC, w.data);
                    if let Some(mb_words) = w.mb_end {
                        addr = addr.wrapping_add(mb_words * 4) & 0x1F_FFFC;
                    }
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

        self.dma_flag(ch);
    }

    /// Set a channel's DICR flag (slice/list interrupts when DICR bits 0-6
    /// ask for them, completion otherwise); the CPU interrupt fires on the
    /// rising edge of the DICR master flag.
    fn dma_flag(&mut self, ch: usize) {
        let was_active = self.dma.irq_active();
        // The flag is gated by the channel's own enable only (bit 23 gates
        // the master flag, not the channel flags).
        if self.dma.interrupt & (1 << (16 + ch)) != 0 {
            self.dma.interrupt |= 1 << (24 + ch);
        }
        if !was_active && self.dma.irq_active() {
            self.irq.raise(IRQ_DMA);
        }
    }

    // ------------------------------------------------------------------
    // DMA engine
    //
    // Transfers run over time in bursts: a whole SyncMode 0 transfer (or one
    // chopping window), one SyncMode 1 block, or one linked-list node. The
    // CPU is held off the bus for the duration of a burst and runs in
    // between (chopping CPU window, until the device requests the next block,
    // between list nodes). Bursts start when the channel is enabled in DPCR,
    // its gap has elapsed, the bus is free and the device requests data;
    // channels are served by DPCR priority.
    // ------------------------------------------------------------------

    /// GP0/CHCR write: store the control register and start the channel if
    /// its start conditions are met.
    pub(crate) fn write_chcr(&mut self, ch: usize, val: u32) {
        self.dma.channels[ch].control = if ch == 6 {
            (val & CHCR_MASK_OTC) | 2
        } else {
            val & CHCR_MASK
        };
        if val & (1 << 24) == 0 {
            // Stopping a channel abandons its transfer.
            self.dma.run.next_at[ch] = None;
            if ch < 2 {
                self.mdec_dma[ch] = None;
            }
            return;
        }
        self.try_start_dma(ch);
    }

    /// DPCR write: channels may have been enabled.
    pub(crate) fn write_dpcr(&mut self, val: u32) {
        self.dma.control = val;
        for ch in 0..7 {
            self.try_start_dma(ch);
        }
        self.service_dma();
    }

    fn try_start_dma(&mut self, ch: usize) {
        let control = self.dma.channels[ch].control;
        if control & (1 << 24) == 0 || !self.dma.channel_enabled(ch) {
            return;
        }
        if ch < 2 {
            if self.mdec_dma[ch].is_none() {
                self.start_mdec_dma(ch);
            }
            return;
        }
        if self.dma.run.next_at[ch].is_some() {
            return;
        }
        let mode = self.dma_mode(ch);
        // SyncMode 0 waits for the trigger bit or the device's request;
        // SyncModes 1 and 2 run on requests, a set trigger forces the first
        // block.
        if mode == 0 && control & (1 << 28) == 0 && !self.dma_request(ch) {
            return;
        }
        let bc = self.dma.channels[ch].block_control & 0xFFFF;
        self.dma.run.words_left[ch] = if bc == 0 { 0x10000 } else { bc };
        self.dma.run.next_at[ch] = Some(self.dma.run.now);
        self.service_dma();
    }

    /// OTC ignores the sync mode.
    fn dma_mode(&self, ch: usize) -> u32 {
        if ch == 6 {
            0
        } else {
            self.dma.channels[ch].sync_mode()
        }
    }

    /// Device data request (DREQ) for a channel.
    fn dma_request(&self, ch: usize) -> bool {
        match ch {
            2 => self.gpu.dma_request(),
            3 => self.cdrom.data_ready(),
            // PIO has nothing attached; OTC has no request line (it only
            // runs when triggered).
            5 | 6 => false,
            _ => true,
        }
    }

    /// Run every burst that is due by the current DMA clock.
    pub(crate) fn service_dma(&mut self) {
        'outer: loop {
            if self.dma.run.next_at.iter().all(Option::is_none) {
                return;
            }
            for ch in self.dma.priority_order() {
                let Some(next) = self.dma.run.next_at[ch] else {
                    continue;
                };
                if !self.dma.channel_enabled(ch) {
                    continue;
                }
                let start = next.max(self.dma.run.bus_free_at);
                if start > self.dma.run.now {
                    continue;
                }
                let forced = self.dma.channels[ch].control & (1 << 28) != 0;
                if !forced && self.dma_mode(ch) != 0 && !self.dma_request(ch) {
                    continue;
                }
                self.dma_burst(ch, start);
                continue 'outer;
            }
            return;
        }
    }

    /// Transfer one burst of channel `ch` starting at DMA time `start`.
    fn dma_burst(&mut self, ch: usize, start: u64) {
        // The trigger bit clears when a transfer (or forced block) begins.
        self.dma.channels[ch].control &= !(1 << 28);
        let channel = self.dma.channels[ch].clone();
        let (cost, gap, done) = match self.dma_mode(ch) {
            0 => {
                let left = self.dma.run.words_left[ch];
                let chopped = channel.chopping() && ch != 6;
                let n = if chopped {
                    channel.chop_dma_words().min(left)
                } else {
                    left
                };
                let end = self.dma_move(ch, &channel, channel.base, n);
                let left = left - n;
                self.dma.run.words_left[ch] = left;
                let mut gap = 0;
                if chopped {
                    // Chopping updates MADR and BC as it goes.
                    self.dma.channels[ch].base = end;
                    let c = &mut self.dma.channels[ch].block_control;
                    *c = (*c & 0xFFFF_0000) | (left & 0xFFFF);
                    gap = channel.chop_cpu_cycles() as u64 + DMA_CHOP_GAP;
                }
                (n as u64, gap, left == 0)
            }
            1 => {
                let bs = match channel.block_control & 0xFFFF {
                    0 => 0x10000,
                    n => n,
                };
                let end = self.dma_move(ch, &channel, channel.base, bs);
                let blocks = (channel.block_control >> 16).wrapping_sub(1) & 0xFFFF;
                self.dma.channels[ch].base = end;
                self.dma.channels[ch].block_control = (blocks << 16) | (bs & 0xFFFF);
                let bs64 = bs as u64;
                let gap = match ch {
                    // The SPU drains its FIFO into sound RAM at about one
                    // word per 32 cycles before requesting the next block.
                    4 => (SPU_DMA_CYCLES_PER_WORD - 1) as u64 * bs64,
                    // The GPU accepts a block a little slower the larger it
                    // is, and reads VRAM at about 1.5 cycles per word
                    // (Jakub dma/chopping, gpu/bandwidth).
                    2 if channel.direction_to_ram() => DMA_BLOCK_GAP + bs64 / 8 + bs64 / 2,
                    2 => DMA_BLOCK_GAP + bs64 / 8,
                    _ => DMA_BLOCK_GAP,
                };
                (bs as u64, gap, blocks == 0)
            }
            2 => {
                // One linked-list node: header, then its words to the GPU.
                let addr = channel.base & 0x1F_FFFC;
                let header = self.ram_word(addr);
                let n = header >> 24;
                if ch == 2 && !channel.direction_to_ram() {
                    for i in 1..=n {
                        let w = self.ram_word(addr.wrapping_add(i * 4));
                        self.gpu.gp0_write(w);
                    }
                }
                let end = header & 0x80_0000 != 0;
                self.dma.channels[ch].base = header & 0xFF_FFFF;
                (n as u64 + DMA_LIST_NODE_COST, DMA_LIST_GAP, end)
            }
            _ => (0, 0, true),
        };
        self.dma_stall += cost as u32;
        self.dma.run.bus_free_at = start + cost;
        if done {
            self.dma.run.next_at[ch] = None;
            self.finish_dma(ch);
        } else {
            self.dma.run.next_at[ch] = Some(start + cost + gap);
            if self.dma.interrupt & (1 << ch) != 0 {
                self.dma_flag(ch);
            }
        }
    }

    /// Move `n` words between RAM at `addr` and the channel's device;
    /// returns the address after the last word.
    fn dma_move(&mut self, ch: usize, channel: &DmaChannel, addr: u32, n: u32) -> u32 {
        let backward = ch == 6 || channel.step_backward();
        let step = |a: u32| {
            if backward {
                a.wrapping_sub(4) & 0xFF_FFFC
            } else {
                a.wrapping_add(4) & 0xFF_FFFC
            }
        };
        let mut addr = addr & 0xFF_FFFC;
        for i in 0..n {
            if ch == 6 {
                // OTC: each entry points to the previous one; the last is
                // the end marker.
                let w = if i == n - 1 {
                    0x00FF_FFFF
                } else {
                    addr.wrapping_sub(4) & 0x1F_FFFF
                };
                self.dma_ram_write(addr, w);
            } else if channel.direction_to_ram() {
                let w = match ch {
                    2 => self.gpu.gpuread(),
                    3 => self.cdrom.read_data_word(),
                    4 => self.spu.dma_read(),
                    _ => 0xFFFF_FFFF,
                };
                self.dma_ram_write(addr, w);
            } else {
                let w = self.ram_word(addr & 0x1F_FFFC);
                match ch {
                    2 => self.gpu.gp0_write(w),
                    4 => self.spu.dma_write(w),
                    _ => {}
                }
            }
            addr = step(addr);
        }
        addr
    }

    /// DMA write to RAM; addresses past the 2 MB (mirrored to 8 MB) RAM are
    /// dropped.
    fn dma_ram_write(&mut self, addr: u32, w: u32) {
        if addr < 0x80_0000 {
            self.set_ram_word(addr, w);
        }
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

    fn store_cycles(&self, phys: u32, width: u32) -> u32 {
        match phys {
            0x0000_0000..=0x007F_FFFF => RAM_WRITE_CYCLES,
            // Scratchpad is the data cache: no bus access
            0x1F80_0000..=0x1F80_03FF => 0,
            // Cache control (KSEG2) does not use the main bus
            0x1FFE_0000..=0x1FFE_FFFF => 0,
            // Everything else costs what a load of the same width does
            _ => self.load_cycles(phys, width).max(1),
        }
    }

    fn store_latency(&self) -> u32 {
        STORE_LATENCY
    }

    fn cache_control(&self) -> u32 {
        self.cache_ctrl
    }

    fn is_bus_error(&self, phys: u32, is_fetch: bool) -> bool {
        match phys {
            ..0x0080_0000 => false,
            // The scratchpad is part of the CPU's data side: no code runs there.
            0x1F80_0000..0x1F80_0400 => is_fetch,
            0x1F80_0400..0x1F80_1000 => true,
            // The last range is the BIOS chip select.
            0x1F00_0000..0x1FA0_0004 | 0x1FC0_0000..0x1FC8_0000 => false,
            0xFFFE_0000..0xFFFE_0200 => is_fetch,
            _ => true,
        }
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
            0xFFFE_0130 => self.cache_ctrl,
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
            0xFFFE_0130 => self.cache_ctrl = val,
            _ => {}
        }
    }

    fn irq_pending(&self) -> bool {
        self.irq.pending()
    }
}

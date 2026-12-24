//! SNES memory bus implementation

use crate::cartridge::{Cartridge, CartridgeState};
use crate::ppu::Ppu;
use crate::SnesError;
use emu_core::apu::Spc700;
use emu_core::cpu_65c816::Memory65c816;
use emu_core::logging::{log, LogCategory, LogLevel};
use std::cell::{Cell, RefCell};

/// DMA channel configuration (one per channel, 8 total)
#[derive(Clone, Copy, serde::Serialize, serde::Deserialize)]
struct DmaChannel {
    /// $43x0 - DMA control (direction, increment, mode)
    control: u8,
    /// $43x1 - B-bus address (PPU register)
    b_addr: u8,
    /// $43x2-$43x4 - A-bus address (24-bit)
    a_addr: u32,
    /// $43x5-$43x6 - Transfer size (0 = 65536)
    size: u16,
    /// $43x7 - HDMA indirect address bank (HDMA only)
    hdma_bank: u8,
    /// $43x8-$43x9 - HDMA table address (HDMA only)
    hdma_table: u16,
    /// $43xA - HDMA line counter (HDMA only)
    hdma_line: u8,
}

/// HDMA channel state (runtime state, not registers)
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct HdmaState {
    /// Current table address
    table_addr: u32,
    /// Current line counter
    line_counter: u8,
    /// Repeat mode flag
    repeat: bool,
    /// Channel is active
    active: bool,
    /// Do transfer flag: true = perform transfer this scanline
    /// Set to true when a new entry is read, then set to the repeat flag value
    /// after each scanline. In non-repeat mode, only the first scanline transfers.
    do_transfer: bool,
}

/// APU state machine for handling multi-session upload protocol
#[derive(Clone, Copy, Debug, PartialEq, Default, serde::Serialize, serde::Deserialize)]
enum ApuState {
    /// Idle state - waiting for initial boot or new session
    #[default]
    Idle,
    /// Boot ready - just returned $BBAA signature
    BootReady,
    /// Uploading data - echoing bytes and counting
    Uploading,
    /// Ready - ready for next command after processing
    Ready,
}

impl Default for DmaChannel {
    fn default() -> Self {
        Self {
            control: 0xFF,
            b_addr: 0xFF,
            a_addr: 0xFFFFFF,
            size: 0xFFFF,
            hdma_bank: 0xFF,
            hdma_table: 0xFFFF,
            hdma_line: 0xFF,
        }
    }
}

/// SNES memory bus
#[derive(serde::Serialize, serde::Deserialize)]
pub struct SnesBus {
    /// 128KB WRAM (work RAM)
    #[serde(with = "emu_core::serde_state::blob_array")]
    wram: Box<[u8; 0x20000]>,
    /// Cartridge (optional). Saved separately, since it holds the ROM.
    #[serde(skip)]
    cartridge: Option<Cartridge>,
    /// PPU (Picture Processing Unit)
    ppu: Ppu,
    /// Frame counter for VBlank emulation
    frame_counter: u64,
    /// Cycle counter within current frame for VBlank timing
    /// NTSC SNES: ~89,342 cycles/frame, VBlank starts around cycle 75,000
    frame_cycle: u32,
    /// Cached VBlank state (updated when frame_cycle changes)
    cached_in_vblank: Cell<bool>,
    /// Cached HBlank state (updated when frame_cycle changes)
    cached_in_hblank: Cell<bool>,
    /// Last frame_cycle value when cache was updated
    last_cached_cycle: Cell<u32>,

    /// Last main CPU PC (PBR:PC as u32) observed at an instruction boundary.
    /// Used for targeted debug logging inside the bus.
    last_cpu_pc: u32,
    /// Controller state (16 bits per controller)
    /// Button mapping: B Y Select Start Up Down Left Right A X L R 0 0 0 0
    pub controller_state: [u16; 2],
    /// Controller shift registers for serial readout
    controller_shift: [Cell<u16>; 2],
    /// Controller strobe state
    controller_strobe: bool,
    /// Auto-joypad read enable ($4200 bit 0)
    auto_joypad_enable: bool,
    /// Auto-joypad latched states (JOY1/JOY2)
    auto_joypad_latch: [u16; 2],
    /// Remaining cycles for auto-joypad read busy flag
    auto_joypad_busy_cycles: u32,
    /// DMA channels (8 channels)
    dma_channels: [DmaChannel; 8],
    /// HDMA enable register ($420C)
    hdma_enable: u8,
    /// HDMA State for each channel
    hdma_state: [HdmaState; 8],
    /// APU communication ports ($2140-$2143)
    ///
    /// On real SNES hardware, reads and writes go to separate latches:
    /// - Writes: S-CPU -> SPC700 (input ports)
    /// - Reads:  SPC700 -> S-CPU (output ports)
    ///
    /// The stub needs to model this separation. If writes update the readback values,
    /// games can fail early APU handshake checks (notably the $BBAA signature).
    apu_in_ports: [u8; 4],
    apu_out_ports: [u8; 4],
    /// APU communication state tracker (tracks S-CPU writes into input ports)
    apu_last_written: [u8; 4],
    /// Cycle counter for simulating APU response delay
    apu_response_delay: u32,
    /// Counter for data transfer sequences to detect completion
    apu_transfer_counter: u8,
    /// Expected next counter value for SPC700 IPL upload protocol
    /// The real SPC700 IPL detects end-of-block when port 0 value != expected counter
    apu_expected_counter: u8,
    /// Current APU state machine state
    apu_state: ApuState,
    /// Session identifier to track different upload sequences
    apu_session_id: u8,
    /// Hardware-accurate SPC700 APU (always enabled for audio output)
    spc700: Option<RefCell<Spc700>>,
    /// Fractional accumulator for SPC700 cycle conversion to prevent rounding error drift
    /// Stores the remainder from integer division (in units of 1/3580)
    spc700_cycle_accumulator: Cell<u64>,

    /// Main CPU data bus open-bus value (best-effort).
    /// Used for undefined hardware register reads.
    open_bus: Cell<u8>,

    /// $4201/$4213 - WRIO/RDIO (I/O port) latch
    wrio: u8,

    /// $4202/$4203 -> $4216/$4217 multiplication registers/result
    wrmpya: u8,
    wrmpyb: u8,
    math_4216: u16,

    /// $4204-$4206 -> $4214-$4217 division registers/results
    wrdiv: u16,
    wrdivb: u8,
    div_quotient: u16,

    /// Hardware math delay counters (in master cycles)
    /// Multiply takes 8 CPU cycles ≈ 48-96 master cycles
    /// Divide takes 16 CPU cycles ≈ 96-192 master cycles
    /// While > 0, results at $4214-$4217 are not yet valid
    math_timer: u32,
    /// Pending math result (multiply product or divide remainder+quotient)
    /// Stored as: [quotient, product_or_remainder]
    math_pending_quotient: u16,
    math_pending_product: u16,

    /// $4207-$420A - H/V timer registers
    htime: u16,
    vtime: u16,

    /// IRQ flag (set when H/V timer matches)
    irq_flag: Cell<bool>,
    /// Beam position (scanline * 340 + dot) at the last H/V timer check.
    #[serde(default)]
    hv_irq_last_pos: Cell<u32>,

    /// H/V timer IRQ enable mode from $4200 bits 4-5
    /// 00 = disabled, 01 = H only, 10 = V only, 11 = HV
    hv_irq_mode: u8,

    /// $420D - MEMSEL (FastROM)
    memsel: u8,

    /// $2180-$2183 - WRAM access port (WMDATA/WMADD)
    ///
    /// Allows reading/writing the full 128KB WRAM via a 17-bit address register.
    /// Writes/reads to $2180 auto-increment the address.
    wram_port_addr: Cell<u32>,

    /// Pending DMA cycles that halt the CPU
    /// When non-zero, the CPU should not execute and these cycles should be consumed
    pending_dma_cycles: Cell<u32>,

    /// Master clock cycle accumulator for accurate CPU timing.
    /// Each memory read/write adds the appropriate number of master cycles (6, 8, or 12)
    /// based on the accessed memory region. Read and reset after each CPU step.
    master_cycles_accumulated: Cell<u32>,

    /// Count of bus accesses since last take_master_cycles().
    /// Used to compute IO cycles: io_cycles = cpu_cycles - bus_access_count.
    bus_access_count: Cell<u32>,

    /// WRAM refresh tracking: master cycle within scanline when refresh occurs
    /// On real hardware, ~40 master cycles are stolen at H≈538 every scanline
    wram_refresh_done: Cell<bool>,
}

impl SnesBus {
    // Timing constants in master clock cycles
    // Reference: https://wiki.superfamicom.org/timing
    // - Master Clock: 21.477272 MHz
    // - Scanline: 1364 master cycles (340 dots × 4 master cycles/dot, with +4 for long dots)
    // - Frame: 262 scanlines × 1364 = 357,368 master cycles
    // - H-Blank: ~66 dots = ~268 master cycles (H=274 to H=339)
    // - WRAM refresh: 40 master cycles stolen at H≈538 each scanline
    //
    // Memory access speeds (master cycles per bus access):
    // - 6 mc: CPU internal ops (IO), FastROM ($80-$FF upper when MEMSEL=1)
    // - 8 mc: Slow regions (WRAM $0000-$1FFF, PPU $2100-$21FF, I/O $4000-$437F)
    // - 12 mc: XSlow regions (ROM when MEMSEL=0)
    const MASTER_CYCLES_PER_SCANLINE: u32 = 1364;
    #[allow(dead_code)]
    const HBLANK_START_DOT: u32 = 274;
    const HBLANK_MASTER_CYCLES: u32 = 268; // ~66 dots × 4 mc
    const WRAM_REFRESH_HPOS: u32 = 538; // Master cycle within scanline where WRAM refresh occurs
    const WRAM_REFRESH_CYCLES: u32 = 40; // Master cycles stolen for WRAM refresh
    pub fn new() -> Self {
        log(LogCategory::Bus, LogLevel::Info, || {
            "SNES Bus: Initializing with stub APU (audio disabled)".to_string()
        });

        Self {
            wram: Box::new([0; 0x20000]),
            cartridge: None,
            ppu: Ppu::new(),
            frame_counter: 0,
            frame_cycle: 0,
            cached_in_vblank: Cell::new(false),
            cached_in_hblank: Cell::new(false),
            last_cached_cycle: Cell::new(0),
            last_cpu_pc: 0,
            controller_state: [0; 2],
            controller_shift: [Cell::new(0), Cell::new(0)],
            controller_strobe: false,
            auto_joypad_enable: true, // Default to enabled
            auto_joypad_latch: [0; 2],
            auto_joypad_busy_cycles: 0,
            dma_channels: [DmaChannel::default(); 8],
            hdma_enable: 0,
            hdma_state: [HdmaState::default(); 8],
            apu_in_ports: [0x00, 0x00, 0x00, 0x00],
            apu_out_ports: [0xAA, 0xBB, 0x00, 0x00], // Initial values for APU ready state (SPC700 IPL sets ports to $BBAA when read as 16-bit)
            apu_last_written: [0; 4],
            apu_response_delay: 0,
            apu_transfer_counter: 0,
            apu_expected_counter: 0,
            apu_state: ApuState::BootReady, // Start in BootReady state with $BBAA signature
            apu_session_id: 0,
            spc700: None,
            spc700_cycle_accumulator: Cell::new(0),

            open_bus: Cell::new(0),
            wrio: 0,
            wrmpya: 0,
            wrmpyb: 0,
            math_4216: 0,
            wrdiv: 0,
            wrdivb: 0,
            div_quotient: 0,
            math_timer: 0,
            math_pending_quotient: 0,
            math_pending_product: 0,
            htime: 0,
            vtime: 0,
            irq_flag: Cell::new(false),
            hv_irq_last_pos: Cell::new(u32::MAX),
            hv_irq_mode: 0,
            memsel: 0,

            wram_port_addr: Cell::new(0),
            pending_dma_cycles: Cell::new(0),
            master_cycles_accumulated: Cell::new(0),
            bus_access_count: Cell::new(0),
            wram_refresh_done: Cell::new(false),
        }
    }

    /// Continue from `state`, read from a save state, with the cartridge that
    /// is in this bus. Nothing changes unless the state fits.
    pub fn restore(
        &mut self,
        mut state: SnesBus,
        cartridge: Option<CartridgeState>,
    ) -> Result<(), String> {
        state.ppu.check()?;
        match (&mut self.cartridge, cartridge) {
            (Some(current), Some(saved)) => current.load_state(saved)?,
            (None, None) => {}
            _ => return Err("the state is from a different cartridge".to_string()),
        }
        state.cartridge = self.cartridge.take();
        *self = state;
        self.follow_cartridge();
        Ok(())
    }

    /// The cartridge's RAM and chip (not its ROM) for a save state.
    pub fn save_cartridge(&self) -> Result<Option<CartridgeState>, serde_json::Error> {
        self.cartridge
            .as_ref()
            .map(Cartridge::save_state)
            .transpose()
    }

    pub fn set_last_cpu_pc(&mut self, pc: u32) {
        self.last_cpu_pc = pc;
    }

    /// Determine the memory access speed in master clock cycles for a given address.
    ///
    /// Reference: https://wiki.superfamicom.org/timing
    /// - 6 mc (3.58 MHz): CPU internal ops, FastROM upper half ($80-$FF:$8000-$FFFF when MEMSEL=1)
    /// - 8 mc (2.68 MHz): WRAM, PPU, APU, I/O registers, DMA registers
    /// - 12 mc (1.79 MHz): SlowROM ($00-$3F/$80-$BF:$8000-$FFFF when MEMSEL=0)
    ///
    /// Note: Banks $40-$7D and $C0-$FF upper half are always 8 mc (slow) for LoROM,
    /// or follow MEMSEL for HiROM. We simplify to: fast if MEMSEL=1 and bank >= $80.
    #[inline]
    fn access_speed(&self, addr: u32) -> u32 {
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        match bank {
            // Banks $00-$3F: System area
            0x00..=0x3F => match offset {
                0x0000..=0x1FFF => 8,  // WRAM mirror - slow
                0x2000..=0x20FF => 6,  // Unused - fast
                0x2100..=0x21FF => 6,  // PPU registers - fast (3.58 MHz)
                0x2200..=0x3FFF => 6,  // Unused/expansion - fast (3.58 MHz)
                0x4000..=0x41FF => 12, // Joypad/internal - xslow
                0x4200..=0x5FFF => 6,  // CPU I/O, DMA - fast (3.58 MHz)
                0x6000..=0x7FFF => 8,  // Expansion RAM - slow
                0x8000..=0xFFFF => 8,  // SlowROM (banks $00-$3F always slow)
            },
            // Banks $40-$7D: Cartridge area (always slow for LoROM)
            0x40..=0x7D => 8,
            // Bank $7E-$7F: WRAM (128KB)
            0x7E..=0x7F => 8,
            // Banks $80-$BF: Mirror of $00-$3F but ROM area can be fast
            0x80..=0xBF => match offset {
                0x0000..=0x1FFF => 8,  // WRAM mirror - slow
                0x2000..=0x20FF => 6,  // Unused - fast
                0x2100..=0x21FF => 6,  // PPU registers - fast (3.58 MHz)
                0x2200..=0x3FFF => 6,  // Unused/expansion - fast (3.58 MHz)
                0x4000..=0x41FF => 12, // Joypad/internal - xslow
                0x4200..=0x5FFF => 6,  // CPU I/O, DMA - fast (3.58 MHz)
                0x6000..=0x7FFF => 8,  // Expansion RAM - slow
                0x8000..=0xFFFF => {
                    // FastROM: 6 mc when MEMSEL bit 0 is set, otherwise 8 mc
                    if self.memsel & 0x01 != 0 {
                        6
                    } else {
                        8
                    }
                }
            },
            // Banks $C0-$FF: Cartridge ROM (fast if MEMSEL enabled)
            0xC0..=0xFF => {
                if self.memsel & 0x01 != 0 {
                    6
                } else {
                    8
                }
            }
        }
    }

    /// Add master clock cycles for a memory access at the given address.
    /// Called from read/write to track accurate timing.
    #[inline]
    fn accumulate_access_cycles(&self, addr: u32) {
        let speed = self.access_speed(addr);
        self.master_cycles_accumulated
            .set(self.master_cycles_accumulated.get() + speed);
        self.bus_access_count.set(self.bus_access_count.get() + 1);
    }

    /// Take the accumulated master cycles and reset the counters.
    /// `cpu_cycles` is the WDC datasheet cycle count from the CPU step.
    /// IO cycles (cpu_cycles - bus_accesses) are added at 6 mc each.
    /// Returns the total master cycle cost of the instruction.
    #[inline]
    pub fn take_master_cycles(&self, cpu_cycles: u32) -> u32 {
        let bus_mc = self.master_cycles_accumulated.get();
        let bus_accesses = self.bus_access_count.get();
        self.master_cycles_accumulated.set(0);
        self.bus_access_count.set(0);

        // IO cycles = total WDC cycles - bus accesses actually performed
        let io_cycles = cpu_cycles.saturating_sub(bus_accesses);
        bus_mc + io_cycles * 6
    }

    /// Reset WRAM refresh tracking for a new scanline
    #[inline]
    pub fn reset_wram_refresh(&mut self) {
        self.wram_refresh_done.set(false);
    }

    /// Check and apply WRAM refresh cycle steal.
    /// Returns the number of master cycles stolen (0 or WRAM_REFRESH_CYCLES).
    /// Should be called with the current master cycle position within the scanline.
    #[inline]
    pub fn check_wram_refresh(&self, scanline_master_cycle: u32) -> u32 {
        if !self.wram_refresh_done.get() && scanline_master_cycle >= Self::WRAM_REFRESH_HPOS {
            self.wram_refresh_done.set(true);
            Self::WRAM_REFRESH_CYCLES
        } else {
            0
        }
    }

    /// Re-initialize the SPC700 APU (creates a new instance)
    /// Note: SPC700 is enabled by default, this can be used to reset it
    #[allow(dead_code)]
    pub fn enable_spc700(&mut self) {
        log(LogCategory::Bus, LogLevel::Info, || {
            "SNES Bus: (Re)initializing SPC700 APU".to_string()
        });
        self.spc700 = Some(RefCell::new(Spc700::new()));
    }

    /// Disable the SPC700 APU and use stub protocol for testing
    #[allow(dead_code)]
    pub fn disable_spc700(&mut self) {
        log(LogCategory::Bus, LogLevel::Info, || {
            "SNES Bus: Disabling SPC700 APU (using stub protocol)".to_string()
        });
        self.spc700 = None;
    }

    pub fn load_cartridge(&mut self, data: &[u8]) -> Result<(), SnesError> {
        log(LogCategory::Bus, LogLevel::Info, || {
            format!("SNES Bus: Loading cartridge ({} bytes)", data.len())
        });
        self.cartridge = Some(Cartridge::load(data)?);
        self.follow_cartridge();
        Ok(())
    }

    /// Switch the power off and on. The cartridge with its saved data stays, and
    /// so do the buttons that are held.
    pub fn power_on(&mut self) {
        let mut bus = Self::new();
        if self.spc700.is_some() {
            bus.enable_spc700();
        }
        bus.controller_state = self.controller_state;
        bus.cartridge = self.cartridge.take();
        if let Some(cartridge) = &mut bus.cartridge {
            cartridge.power_on();
        }
        bus.follow_cartridge();
        *self = bus;
    }

    /// The console is one from where the cartridge was sold
    fn follow_cartridge(&mut self) {
        self.ppu.pal = self.cartridge.as_ref().is_some_and(Cartridge::is_pal);
    }

    pub fn unload_cartridge(&mut self) {
        log(LogCategory::Bus, LogLevel::Info, || {
            "SNES Bus: Unloading cartridge".to_string()
        });
        self.cartridge = None;
    }

    pub fn cartridge(&self) -> Option<&Cartridge> {
        self.cartridge.as_ref()
    }

    pub fn cartridge_mut(&mut self) -> Option<&mut Cartridge> {
        self.cartridge.as_mut()
    }

    pub fn has_cartridge(&self) -> bool {
        self.cartridge.is_some()
    }

    pub fn ppu(&self) -> &Ppu {
        &self.ppu
    }

    pub fn ppu_mut(&mut self) -> &mut Ppu {
        &mut self.ppu
    }

    /// Trigger H/V timer IRQ (sets IRQ flag)
    pub fn trigger_hv_irq(&self) {
        self.irq_flag.set(true);
    }

    /// Get H/V IRQ mode for debugging/logging
    pub fn get_hv_irq_mode(&self) -> u8 {
        self.hv_irq_mode
    }

    /// Check if there are pending DMA cycles that should halt the CPU
    pub fn has_pending_dma(&self) -> bool {
        self.pending_dma_cycles.get() > 0
    }

    /// Get the number of pending DMA cycles
    #[allow(dead_code)]
    pub fn get_pending_dma_cycles(&self) -> u32 {
        self.pending_dma_cycles.get()
    }

    /// Consume pending DMA cycles
    /// Returns the actual number of cycles consumed
    pub fn consume_dma_cycles(&self, cycles: u32) -> u32 {
        let pending = self.pending_dma_cycles.get();
        let consumed = cycles.min(pending);
        self.pending_dma_cycles.set(pending - consumed);
        consumed
    }

    /// Get mutable reference to SPC700 APU if enabled
    pub fn spc700_mut(&mut self) -> Option<std::cell::RefMut<'_, Spc700>> {
        self.spc700.as_ref().map(|rc| rc.borrow_mut())
    }

    pub fn tick_frame(&mut self) {
        self.frame_counter += 1;
        self.frame_cycle = 0; // Reset cycle counter at frame start
    }

    pub fn start_auto_joypad_read(&mut self) {
        if !self.auto_joypad_enable {
            return;
        }

        self.auto_joypad_latch = self.controller_state;
        // The automatic read latches the pads and clocks out all 16 bits, so
        // a manual read of $4016/$4017 afterwards sees the bits that follow.
        for shift in &self.controller_shift {
            shift.set(0xFFFF);
        }
        // Auto-joypad read takes ~4224 master cycles
        self.auto_joypad_busy_cycles = 4224;
    }

    /// Update cycle counter within frame (called after each CPU step)
    /// `master_cycles` is the number of master clock cycles elapsed
    pub fn tick_cycles(&mut self, master_cycles: u32) {
        self.frame_cycle += master_cycles;

        if self.auto_joypad_busy_cycles > 0 {
            self.auto_joypad_busy_cycles =
                self.auto_joypad_busy_cycles.saturating_sub(master_cycles);
        }

        // Tick hardware math timer (multiply/divide completion delay)
        if self.math_timer > 0 {
            self.math_timer = self.math_timer.saturating_sub(master_cycles);
            if self.math_timer == 0 {
                // Math operation complete — latch results
                self.div_quotient = self.math_pending_quotient;
                self.math_4216 = self.math_pending_product;
            }
        }

        // Tick cartridge enhancement chip (e.g., SuperFX) with master cycles
        // SuperFX runs at the master clock frequency (21.48 MHz)
        if let Some(ref mut cart) = self.cartridge {
            cart.tick_chip(master_cycles);
        }

        // Convert master cycles to SPC700 cycles.
        // SPC700 runs at 1.024 MHz on its own clock. The master clock is
        // 21.477272 MHz, or 21.28137 MHz with PAL: 1024 / 21477 or 1024 / 21281.
        let master_khz = if self.ppu.pal { 21281 } else { 21477 };
        // We use integer math with fractional accumulator to prevent drift.
        let numerator = master_cycles as u64 * 1024;
        let accumulator = self.spc700_cycle_accumulator.get();
        let total = numerator + accumulator;
        let spc700_cycles = total / master_khz;
        let remainder = total % master_khz;

        // Store remainder for next calculation to prevent drift
        self.spc700_cycle_accumulator.set(remainder);

        // Run SPC700 for the computed cycles
        if spc700_cycles > 0 {
            if let Some(ref spc700_cell) = self.spc700 {
                spc700_cell.borrow_mut().run_cycles(spc700_cycles as u32);
            }
        }

        // Decrement APU response delay for simulating processing time
        if self.apu_response_delay > 0 {
            self.apu_response_delay = self.apu_response_delay.saturating_sub(master_cycles);
        }
    }

    /// Check if currently in VBlank period
    ///
    /// Hardware behavior (https://wiki.superfamicom.org/timing):
    /// - VBlank starts at scanline $E1 (225) or $F0 (240) depending on $2133 bit 2
    /// - VBlank ends at scanline 0 (V=0 H=0)
    /// - Total of 262 scanlines per frame (312 with PAL), non-interlace
    ///
    /// Cached to avoid expensive division in hot path
    fn is_in_vblank(&self) -> bool {
        // Update cache if frame_cycle changed
        if self.last_cached_cycle.get() != self.frame_cycle {
            self.update_blanking_cache();
        }
        self.cached_in_vblank.get()
    }

    /// Check if currently in HBlank period (approximate).
    ///
    /// Hardware behavior (https://wiki.superfamicom.org/timing):
    /// - H-Blank begins at H=274 of every scanline
    /// - H-Blank ends at H=1 (next scanline)
    /// - This gives roughly 66-67 dots (264-268 master cycles) for H-Blank
    /// - HDMA transfers occur during H-Blank starting at dot 278
    ///
    /// Implementation:
    /// - We model H-Blank as the last ~40 CPU cycles of each scanline
    /// - This is an approximation since CPU cycle timing varies by operation
    /// - Cached to avoid expensive modulo in hot path
    ///
    /// We model HBlank as the last ~40 cycles of each scanline.
    fn is_in_hblank(&self) -> bool {
        // Update cache if frame_cycle changed
        if self.last_cached_cycle.get() != self.frame_cycle {
            self.update_blanking_cache();
        }
        self.cached_in_hblank.get()
    }

    /// Update the cached VBlank/HBlank state based on current frame_cycle.
    /// Called only when frame_cycle changes, avoiding expensive division/modulo in hot path.
    #[inline]
    fn update_blanking_cache(&self) {
        let current_scanline = self.frame_cycle / Self::MASTER_CYCLES_PER_SCANLINE;
        let cycle_in_scanline = self.frame_cycle % Self::MASTER_CYCLES_PER_SCANLINE;

        self.cached_in_vblank
            .set(current_scanline >= self.vblank_line());

        // HBlank is the last ~268 master cycles of each scanline (~66 dots)
        self.cached_in_hblank.set(
            cycle_in_scanline >= (Self::MASTER_CYCLES_PER_SCANLINE - Self::HBLANK_MASTER_CYCLES),
        );

        // Update the cached cycle value
        self.last_cached_cycle.set(self.frame_cycle);
    }

    /// Scanlines in a frame
    pub fn lines_per_frame(&self) -> u32 {
        if self.ppu.pal {
            312
        } else {
            262
        }
    }

    /// The scanline where vertical blanking starts
    pub fn vblank_line(&self) -> u32 {
        self.ppu.visible_lines() as u32 + 1
    }

    /// Check whether the H/V timer reached its target since the last check.
    ///
    /// Hardware behavior (https://sneslab.net/wiki/H/V_Count_Timer):
    /// - Mode 00 (hv_irq_mode=0): Timer off, never triggers
    /// - Mode 01 (hv_irq_mode=1): H-IRQ only - triggers every scanline at H = HTIME
    /// - Mode 10 (hv_irq_mode=2): V-IRQ only - triggers at V = VTIME, H ≈ dot 2
    /// - Mode 11 (hv_irq_mode=3): HV-IRQ - triggers at V=VTIME and H=HTIME
    ///
    /// `h_dot` is the current dot position (0-339) within the scanline. The
    /// caller samples the beam position once per CPU instruction (or DMA
    /// burst), which advances it by several dots, so the target matches when
    /// it lies anywhere in the span covered since the previous call, not only
    /// on the exact dot. Returns true if the IRQ should be raised.
    /// Only fires when TIMEUP ($4211 bit 7) is not already set, preventing
    /// duplicate IRQ triggers for the same timer event.
    pub fn check_hv_timer_irq(&self, scanline: u32, h_dot: u32) -> bool {
        const DOTS_PER_LINE: u32 = 340;
        let now = scanline * DOTS_PER_LINE + h_dot;
        let previous = self.hv_irq_last_pos.replace(now);
        if self.irq_flag.get() || previous == now {
            return false;
        }
        // Span (previous, now]; a new frame starts over from dot 0.
        let start = if previous < now { previous + 1 } else { 0 };
        let reached = |target: u32| (start..=now).contains(&target);
        let htime = self.htime as u32;
        let vtime = self.vtime as u32;
        match self.hv_irq_mode {
            1 => {
                htime < DOTS_PER_LINE
                    && (start / DOTS_PER_LINE..=scanline)
                        .any(|line| reached(line * DOTS_PER_LINE + htime))
            }
            2 => reached(vtime * DOTS_PER_LINE + 2),
            3 => htime < DOTS_PER_LINE && reached(vtime * DOTS_PER_LINE + htime),
            _ => false,
        }
    }

    /// Set controller state (16 buttons) for controller `idx` (0 or 1).
    /// Button layout: B Y Select Start Up Down Left Right A X L R 0 0 0 0
    pub fn set_controller(&mut self, idx: usize, state: u16) {
        if idx < 2 {
            log(LogCategory::Bus, LogLevel::Debug, || {
                format!(
                    "SNES Bus: Controller {} state set to 0x{:04X}",
                    idx + 1,
                    state
                )
            });
            self.controller_state[idx] = state;
        }
    }

    pub fn get_rom_size(&self) -> usize {
        if let Some(ref cart) = self.cartridge {
            cart.rom_size()
        } else {
            0
        }
    }

    pub fn has_smc_header(&self) -> bool {
        if let Some(ref cart) = self.cartridge {
            cart.has_smc_header()
        } else {
            false
        }
    }

    pub fn get_mapping_mode(&self) -> String {
        if let Some(ref cart) = self.cartridge {
            if cart.is_exhirom() {
                "ExHiROM".to_string()
            } else if cart.is_hirom() {
                "HiROM".to_string()
            } else {
                "LoROM".to_string()
            }
        } else {
            "Unknown".to_string()
        }
    }

    /// Level of the cartridge enhancement chip's IRQ output (e.g. Super FX STOP).
    pub fn cartridge_irq(&self) -> bool {
        self.cartridge.as_ref().is_some_and(|cart| cart.chip_irq())
    }

    /// Level of the CPU's /IRQ input: the H/V timer flag (TIMEUP, held until
    /// $4211 is read or the timer is disabled) or a cartridge chip's IRQ.
    pub fn irq_line(&self) -> bool {
        self.irq_flag.get() || self.cartridge_irq()
    }

    pub fn get_chip_type(&self) -> String {
        if let Some(ref cart) = self.cartridge {
            cart.chip_type().name().to_string()
        } else {
            "Unknown".to_string()
        }
    }

    /// Perform DMA transfer for specified channels
    /// Returns number of cycles consumed
    ///
    /// # DMA Transfer Modes (bits 0-2 of $43x0)
    ///
    /// According to https://wiki.superfamicom.org/dma-and-hdma:
    ///
    /// - Mode 0 (000): 1 byte to 1 register (write once)
    ///   - Pattern: b_addr
    ///   - Used for: Single register updates
    ///
    /// - Mode 1 (001): 2 bytes to 2 registers (write once)
    ///   - Pattern: b_addr, b_addr+1
    ///   - Used for: Paired register updates (e.g., VMDATAL/VMDATAH)
    ///
    /// - Mode 2 (010): 2 bytes to 1 register (write twice)
    ///   - Pattern: b_addr, b_addr
    ///   - Used for: Writing 16-bit values to 8-bit registers
    ///
    /// - Mode 3 (011): 4 bytes to 2 registers (write twice each)
    ///   - Pattern: b_addr, b_addr, b_addr+1, b_addr+1
    ///   - Used for: Two paired register updates
    ///
    /// - Mode 4 (100): 4 bytes to 4 registers (write once)
    ///   - Pattern: b_addr, b_addr+1, b_addr+2, b_addr+3
    ///   - Used for: Consecutive register updates
    ///
    /// Modes 5-7 are mirrors/combinations of the above modes.
    ///
    /// # Timing
    ///
    /// - 8 master cycles per byte transferred
    /// - 8 master cycles overhead per channel
    /// - 12-24 cycles overhead for the whole transfer
    ///
    /// # Direction and Addressing
    ///
    /// - Bit 7 of $43x0: 0 = A-bus → B-bus, 1 = B-bus → A-bus
    /// - Bits 3-4 of $43x0: Address adjustment mode
    ///   - 00: Increment A-bus address after each byte
    ///   - 01: Fixed (no change)
    ///   - 10/11: Decrement A-bus address after each byte
    pub fn do_dma(&mut self, channels: u8) -> u32 {
        // The transfer's own bus accesses are timed by the DMA (8 master
        // cycles per byte, returned below), not by the CPU instruction that
        // started it.
        let cpu_access_timing = self.save_access_timing();
        let cycles = self.do_dma_transfer(channels);
        self.restore_access_timing(cpu_access_timing);
        cycles
    }

    /// CPU bus-access timing accumulated for the instruction in progress.
    fn save_access_timing(&self) -> (u32, u32) {
        (
            self.master_cycles_accumulated.get(),
            self.bus_access_count.get(),
        )
    }

    fn restore_access_timing(&self, saved: (u32, u32)) {
        self.master_cycles_accumulated.set(saved.0);
        self.bus_access_count.set(saved.1);
    }

    fn do_dma_transfer(&mut self, channels: u8) -> u32 {
        let mut cycles = 0u32;

        // Process each enabled channel
        for ch in 0..8 {
            if (channels & (1 << ch)) == 0 {
                continue;
            }

            let dma = self.dma_channels[ch];
            let direction = (dma.control & 0x80) != 0; // 0 = A->B, 1 = B->A
            let increment_mode = (dma.control >> 3) & 0x03; // 00=inc, 01=fixed, 10/11=dec
            let transfer_mode = dma.control & 0x07;

            let mut size = if dma.size == 0 {
                0x10000
            } else {
                dma.size as usize
            };
            let mut a_addr = dma.a_addr;

            log(LogCategory::Bus, LogLevel::Debug, || {
                format!(
                    "DMA Channel {}: {} {} bytes from ${:06X} to ${:02X}, mode={}, inc={}",
                    ch,
                    if direction { "B->A" } else { "A->B" },
                    size,
                    a_addr,
                    dma.b_addr,
                    transfer_mode,
                    increment_mode
                )
            });
            // 8 cycles overhead per channel
            cycles += 8;

            // HDMA takes its channel over: a general-purpose transfer on a
            // channel that is also enabled for HDMA ends at the next HDMA
            // event (the per-line transfer, or the setup at the top of the
            // frame), leaving the rest of its byte count untransferred.
            let mut remaining = 0;
            if (self.hdma_enable & (1 << ch)) != 0 {
                let allowed = (self.cycles_until_hdma_event(cycles) / 8) as usize;
                if size > allowed {
                    remaining = size - allowed;
                    size = allowed;
                }
            }

            // Pre-compute transfer parameters outside the loop for performance
            let bytes_per_transfer = match transfer_mode {
                0 => 1,     // Mode 0: 1 byte to 1 register
                1 | 5 => 2, // Mode 1/5: 2 bytes to 2 registers
                2 | 6 => 2, // Mode 2/6: 2 bytes to 1 register (write twice)
                3 | 7 => 4, // Mode 3/7: 4 bytes to 2 registers (write twice each)
                4 => 4,     // Mode 4: 4 bytes to 4 registers
                _ => 1,
            };

            // Transfer loop - optimized by hoisting bytes_per_transfer out of the inner loop
            while size > 0 {
                let count = bytes_per_transfer.min(size);

                for i in 0..count {
                    // Calculate B-bus register address based on transfer mode for each byte.
                    // B-bus address wraps within 8-bit range ($2100-$21FF)
                    let b_reg = match transfer_mode {
                        0 => 0x2100 | (dma.b_addr as u16),
                        1 | 5 => {
                            // Alternate: b_addr, b_addr+1
                            0x2100 | ((dma.b_addr as u16 + (i as u16 & 1)) & 0xFF)
                        }
                        2 | 6 => {
                            // Write twice to same register: b_addr, b_addr
                            0x2100 | (dma.b_addr as u16)
                        }
                        3 | 7 => {
                            // Pattern: b_addr, b_addr, b_addr+1, b_addr+1
                            0x2100 | ((dma.b_addr as u16 + ((i as u16 >> 1) & 1)) & 0xFF)
                        }
                        4 => {
                            // Four consecutive registers: b_addr, b_addr+1, b_addr+2, b_addr+3
                            0x2100 | ((dma.b_addr as u16 + (i as u16 & 3)) & 0xFF)
                        }
                        _ => 0x2100 | (dma.b_addr as u16),
                    };

                    if direction {
                        // B-bus to A-bus (rare, mostly for reading from PPU)
                        let val = self.read(b_reg as u32);
                        self.write(a_addr, val);
                    } else {
                        // A-bus to B-bus (common, writing to VRAM/CGRAM/OAM)
                        let val = self.read(a_addr);
                        self.write(b_reg as u32, val);
                    }

                    // Update A-bus address based on increment mode
                    // DMA only modifies the low 16 bits; bank byte stays fixed
                    let bank = a_addr & 0xFF0000;
                    match increment_mode {
                        0 => a_addr = bank | ((a_addr.wrapping_add(1)) & 0xFFFF), // Increment within bank
                        1 => {}                                                   // Fixed
                        2 | 3 => a_addr = bank | ((a_addr.wrapping_sub(1)) & 0xFFFF), // Decrement within bank
                        _ => {}
                    }

                    size -= 1;
                    cycles += 8; // 8 master cycles per byte
                }
            }

            // The channel's registers count along with the transfer: the
            // A-bus address ends just past the last byte and the byte
            // counter at zero, so a game can continue from there by only
            // reloading the counter.
            self.dma_channels[ch].a_addr = a_addr;
            self.dma_channels[ch].size = remaining as u16;
        }

        cycles
    }

    /// Master cycles from `elapsed` cycles past the current frame position
    /// until HDMA next services its channels: at the start of horizontal
    /// blanking on the scanlines before vertical blanking and at the top of the following frame.
    fn cycles_until_hdma_event(&self, elapsed: u32) -> u32 {
        let hdma_lines = self.vblank_line();
        let line_len = Self::MASTER_CYCLES_PER_SCANLINE;
        let hblank_start = line_len - Self::HBLANK_MASTER_CYCLES;
        let frame_len = self.lines_per_frame() * line_len;
        let now = self.frame_cycle + elapsed;
        if now >= frame_len {
            // The transfer has run past the top of the frame already
            return 0;
        }
        let line = now / line_len;
        let in_line = now % line_len;
        if line < hdma_lines && in_line < hblank_start {
            hblank_start - in_line
        } else if line + 1 < hdma_lines {
            line_len - in_line + hblank_start
        } else {
            frame_len - now
        }
    }

    /// Initialize HDMA channels at start of frame (V=0, H≈6)
    ///
    /// According to https://wiki.superfamicom.org/dma-and-hdma:
    ///
    /// 1. Copy AAddress ($43x2-4) into internal Address register
    /// 2. Load $43xA (Line Counter and Repeat flag) from the table
    /// 3. Load Indirect Address if using indirect mode
    /// 4. Set Do Transfer flag to true
    ///
    /// # Timing
    ///
    /// - ~18 master cycles overhead
    /// - 8 master cycles per channel (direct mode)
    /// - 24 master cycles per channel (indirect mode)
    pub fn init_hdma(&mut self) {
        for ch in 0..8 {
            if (self.hdma_enable & (1 << ch)) != 0 {
                let dma = self.dma_channels[ch];

                // Initialize HDMA table address from $43x2-$43x4 (a_addr)
                // NOT from $43x8-$43x9 (those are internal mirrors updated during HDMA)
                // Reference: bsnes hdmaInitialize() uses channel.sourceAddress
                self.hdma_state[ch].table_addr = dma.a_addr;
                self.hdma_state[ch].line_counter = 0;
                self.hdma_state[ch].repeat = false;
                self.hdma_state[ch].active = true;
                self.hdma_state[ch].do_transfer = true;

                log(LogCategory::Bus, LogLevel::Debug, || {
                    format!(
                        "HDMA Channel {} initialized: table=${:06X}",
                        ch, self.hdma_state[ch].table_addr
                    )
                });
            } else {
                self.hdma_state[ch].active = false;
            }
        }
    }

    /// Execute HDMA for all active channels (called during H-blank of each scanline)
    ///
    /// According to https://wiki.superfamicom.org/dma-and-hdma:
    ///
    /// Per-scanline process (V=0 to V=$E0, H≈$116):
    ///
    /// 1. If Do Transfer is false, skip to step 3
    /// 2. Transfer the appropriate number of bytes for the transfer mode
    /// 3. Decrement Line Counter
    /// 4. Set Do Transfer to the Repeat flag value
    /// 5. If Line Counter is zero:
    ///    - Read next byte from Address into Line Counter and Repeat
    ///    - If indirect mode, read 2-byte indirect address
    ///    - If new Line Counter is 0, terminate channel for this frame
    ///    - Set Do Transfer to true
    ///
    /// # Timing
    ///
    /// - ~18 master cycles overhead per scanline (if any channel active)
    /// - 8 master cycles per active channel
    /// - 16 master cycles for indirect address load (when needed)
    /// - 8 master cycles per byte transferred
    ///
    /// Maximum: 466 master cycles per scanline (all 8 channels active with indirect addressing)
    pub fn do_hdma(&mut self) -> u32 {
        // HDMA accesses are timed by the returned cycle count, not charged
        // to the next CPU instruction.
        let cpu_access_timing = self.save_access_timing();
        let cycles = self.do_hdma_transfer();
        self.restore_access_timing(cpu_access_timing);
        cycles
    }

    fn do_hdma_transfer(&mut self) -> u32 {
        let mut cycles = 0u32;

        for ch in 0..8 {
            if !self.hdma_state[ch].active {
                continue;
            }

            let dma = self.dma_channels[ch];

            // Step 1: Check if we need to fetch a new line count (line_counter == 0)
            if self.hdma_state[ch].line_counter == 0 {
                // Read line count byte from table
                let line_byte = self.read(self.hdma_state[ch].table_addr);
                // HDMA table address wraps within bank (only low 16 bits change)
                let bank = self.hdma_state[ch].table_addr & 0xFF0000;
                self.hdma_state[ch].table_addr =
                    bank | ((self.hdma_state[ch].table_addr + 1) & 0xFFFF);

                // Check for termination (line count = 0)
                if line_byte == 0 {
                    self.hdma_state[ch].active = false;
                    log(LogCategory::Bus, LogLevel::Debug, || {
                        format!("HDMA Channel {} terminated", ch)
                    });
                    continue;
                }

                // Extract repeat flag and line count
                self.hdma_state[ch].repeat = (line_byte & 0x80) != 0;
                self.hdma_state[ch].line_counter = line_byte & 0x7F;

                // For indirect mode, read the indirect address
                let indirect = (dma.control & 0x40) != 0;
                if indirect {
                    // Read 2-byte indirect address
                    let addr_low = self.read(self.hdma_state[ch].table_addr) as u32;
                    let addr_high =
                        self.read(bank | ((self.hdma_state[ch].table_addr + 1) & 0xFFFF)) as u32;
                    self.hdma_state[ch].table_addr =
                        bank | ((self.hdma_state[ch].table_addr + 2) & 0xFFFF);

                    // Store indirect address for data fetch
                    self.dma_channels[ch].a_addr =
                        addr_low | (addr_high << 8) | ((dma.hdma_bank as u32) << 16);
                }

                // New entry always triggers a transfer
                self.hdma_state[ch].do_transfer = true;
            }

            // Step 2: Only transfer if do_transfer is set
            if self.hdma_state[ch].do_transfer {
                let transfer_mode = dma.control & 0x07;
                let bytes_to_transfer: u32 = match transfer_mode {
                    0 => 1,     // Mode 0: 1 byte
                    1 | 5 => 2, // Mode 1/5: 2 bytes
                    2 | 6 => 2, // Mode 2/6: 2 bytes
                    3 | 7 => 4, // Mode 3/7: 4 bytes
                    4 => 4,     // Mode 4: 4 bytes
                    _ => 1,
                };

                let indirect = (dma.control & 0x40) != 0;
                let source_addr = if indirect {
                    dma.a_addr
                } else {
                    self.hdma_state[ch].table_addr
                };

                // Transfer the bytes (source address wraps within bank)
                let source_bank = source_addr & 0xFF0000;
                for i in 0..bytes_to_transfer {
                    // B-bus address wraps within 8-bit range ($2100-$21FF)
                    let b_reg = match transfer_mode {
                        0 => 0x2100 | (dma.b_addr as u16),
                        1 | 5 => 0x2100 | ((dma.b_addr as u16 + (i as u16 & 1)) & 0xFF),
                        2 | 6 => 0x2100 | (dma.b_addr as u16),
                        3 | 7 => 0x2100 | ((dma.b_addr as u16 + ((i as u16 >> 1) & 1)) & 0xFF),
                        4 => 0x2100 | ((dma.b_addr as u16 + (i as u16 & 3)) & 0xFF),
                        _ => 0x2100 | (dma.b_addr as u16),
                    };

                    let effective_addr = source_bank | ((source_addr + i) & 0xFFFF);
                    let val = self.read(effective_addr);
                    self.write(b_reg as u32, val);
                    cycles += 8; // 8 cycles per byte
                }

                // Advance source address after transfer (wraps within bank)
                if indirect {
                    let a_bank = self.dma_channels[ch].a_addr & 0xFF0000;
                    self.dma_channels[ch].a_addr =
                        a_bank | ((self.dma_channels[ch].a_addr + bytes_to_transfer) & 0xFFFF);
                } else {
                    // In direct mode: ALWAYS advance table_addr past the data bytes.
                    let t_bank = self.hdma_state[ch].table_addr & 0xFF0000;
                    self.hdma_state[ch].table_addr =
                        t_bank | ((self.hdma_state[ch].table_addr + bytes_to_transfer) & 0xFFFF);
                }
            }

            // Step 3: Decrement line counter
            self.hdma_state[ch].line_counter -= 1;

            // Step 4: Set do_transfer to the repeat flag value
            // In non-repeat mode (repeat=false), subsequent scanlines won't transfer
            // In repeat mode (repeat=true), every scanline transfers
            self.hdma_state[ch].do_transfer = self.hdma_state[ch].repeat;
        }

        cycles
    }
}

impl Default for SnesBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory65c816 for SnesBus {
    fn read(&self, addr: u32) -> u8 {
        self.accumulate_access_cycles(addr);
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        match bank {
            // Banks $00-$3F and $80-$BF: System area
            0x00..=0x3F | 0x80..=0xBF => {
                match offset {
                    // WRAM (shadow at $0000-$1FFF)
                    0x0000..=0x1FFF => self.wram[offset as usize],

                    // $2180-$2183 - WRAM access port
                    0x2180 => {
                        let cur = self.wram_port_addr.get();
                        let a = (cur as usize) & 0x1FFFF;
                        let v = self.wram[a];
                        self.open_bus.set(v);
                        // Auto-increment (wrap at 128KB)
                        let next = (cur + 1) & 0x1FFFF;
                        self.wram_port_addr.set(next);
                        v
                    }
                    0x2181 => {
                        let v = (self.wram_port_addr.get() & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x2182 => {
                        let v = ((self.wram_port_addr.get() >> 8) & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x2183 => {
                        let v = ((self.wram_port_addr.get() >> 16) & 0x01) as u8;
                        self.open_bus.set(v);
                        v
                    }

                    // $2140-$2143 - APUIO0-3 - APU Communication Ports
                    // Main CPU reads what SPC700 has written (apu_out ports)
                    0x2140..=0x2143 => {
                        let port = (offset - 0x2140) as u8;

                        // Simply read the current port value - no latching needed
                        // Real SNES hardware has no latching for APU port reads
                        let val = if let Some(ref spc700_cell) = self.spc700 {
                            spc700_cell.borrow().read_port(port)
                        } else {
                            let port_idx = port as usize;
                            // Defensive bounds check: the match range 0x2140..=0x2143 guarantees port is 0-3,
                            // but we verify explicitly before array indexing for clarity and safety
                            debug_assert!(
                                port_idx < 4,
                                "APU port index must be 0-3, got {}",
                                port_idx
                            );
                            self.apu_out_ports[port_idx]
                        };

                        val
                    }
                    // Hardware registers (PPU: $2100-$213F, excluding APU ports above)
                    // Note: $2140-$2143 are handled by the APU case above
                    0x2100..=0x213F => self.ppu.read_register(offset),
                    // $4200 - NMITIMEN - Interrupt Enable and Joypad Request
                    0x4200 => {
                        // Bit 7: NMI enable
                        // Bits 5-4: H/V timer IRQ enable mode
                        // Bit 0: Auto-joypad read enable
                        let v = (if self.ppu.nmi_enable { 0x80 } else { 0x00 })
                            | ((self.hv_irq_mode & 0x03) << 4)
                            | (if self.auto_joypad_enable { 0x01 } else { 0x00 });
                        self.open_bus.set(v);
                        v
                    }
                    // $4201 - WRIO (readback)
                    0x4201 => {
                        let v = self.wrio;
                        self.open_bus.set(v);
                        v
                    }
                    // $4202/$4203 - WRMPYA/WRMPYB (readback)
                    0x4202 => {
                        let v = self.wrmpya;
                        self.open_bus.set(v);
                        v
                    }
                    0x4203 => {
                        let v = self.wrmpyb;
                        self.open_bus.set(v);
                        v
                    }
                    // $4204-$4206 - WRDIVL/WRDIVH/WRDIVB (readback)
                    0x4204 => {
                        let v = (self.wrdiv & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x4205 => {
                        let v = ((self.wrdiv >> 8) & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x4206 => {
                        let v = self.wrdivb;
                        self.open_bus.set(v);
                        v
                    }
                    // $4207-$420A - HTIMEL/HTIMEH/VTIMEL/VTIMEH
                    0x4207 => {
                        let v = (self.htime & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x4208 => {
                        let v = ((self.htime >> 8) & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x4209 => {
                        let v = (self.vtime & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x420A => {
                        let v = ((self.vtime >> 8) & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    // $420D - MEMSEL
                    0x420D => {
                        let v = self.memsel;
                        self.open_bus.set(v);
                        v
                    }
                    // $4210 - RDNMI - NMI Flag (read and clear)
                    0x4210 => {
                        // Bit 7: NMI flag (set at start of VBlank if NMI enabled)
                        // Bits 0-3: CPU version (return 2 for 65C816)
                        // Reading this register clears the NMI flag
                        let nmi_flag = if self.ppu.nmi_flag.get() { 0x80 } else { 0x00 };
                        self.ppu.clear_nmi_flag();
                        // Hot path optimization: Remove trace logging from RDNMI reads
                        // This register is read frequently during NMI handling
                        nmi_flag | 0x02 // CPU version 2
                    }
                    // $4211 - TIMEUP - IRQ Flag (read and clear)
                    0x4211 => {
                        // Bit 7: IRQ flag
                        // Reading this register clears the IRQ flag
                        let irq = if self.irq_flag.get() { 0x80 } else { 0x00 };
                        self.irq_flag.set(false); // Clear IRQ flag on read
                        log(LogCategory::Interrupts, LogLevel::Debug, || {
                            format!("SNES Bus: Read $4211 TIMEUP = ${:02X}", irq)
                        });
                        irq
                    }
                    // $4212 - HVBJOY - H/V Blank and Joypad Status
                    0x4212 => {
                        // Bit 7: VBlank flag (set during VBlank period)
                        // Bit 6: HBlank flag
                        // Bit 0: Auto-joypad read in progress (0 = finished)
                        let mut val = 0u8;
                        if self.is_in_vblank() {
                            val |= 0x80;
                        }
                        if self.is_in_hblank() {
                            val |= 0x40;
                        }

                        if self.auto_joypad_busy_cycles > 0 {
                            val |= 0x01;
                        }

                        // Hot path optimization: Remove trace logging from HVBJOY reads
                        // This register is polled frequently (every frame) to detect VBlank

                        val
                    }
                    // $4213 - RDIO - Programmable I/O port (read)
                    0x4213 => {
                        let v = self.wrio;
                        self.open_bus.set(v);
                        v
                    }
                    // $4214-$4215 - RDDIVL/RDDIVH - Division quotient (read)
                    0x4214 => {
                        let v = (self.div_quotient & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x4215 => {
                        let v = ((self.div_quotient >> 8) & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    // $4216-$4217 - RDMPYL/RDMPYH (product) / RDMPY (remainder) low/high
                    0x4216 => {
                        let v = (self.math_4216 & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    0x4217 => {
                        let v = ((self.math_4216 >> 8) & 0xFF) as u8;
                        self.open_bus.set(v);
                        v
                    }
                    // $4016 - JOYSER0 - Controller 1 Serial Data
                    0x4016 => {
                        // Bit 0: Serial data for controller 1
                        // Bits 1-7: Open bus (typically 0)
                        // Button order: B, Y, Select, Start, Up, Down, Left, Right, A, X, L, R
                        // B is at bit 15 (MSB), read MSB first per hardware serial protocol
                        let v = if self.controller_strobe {
                            // While strobed, return current button B state (bit 15)
                            ((self.controller_state[0] >> 15) & 1) as u8
                        } else {
                            // Shift out the latched state, MSB first
                            // A connected pad shifts in 1s behind its 16 bits;
                            // games read the 17th bit to detect a controller.
                            let cur = self.controller_shift[0].get();
                            let bit = ((cur >> 15) & 1) as u8;
                            self.controller_shift[0].set((cur << 1) | 1);
                            bit
                        };
                        self.open_bus.set(v);
                        v
                    }
                    // $4017 - JOYSER1 - Controller 2 Serial Data
                    0x4017 => {
                        // Bit 0: Serial data for controller 2
                        // Bits 1-4: Not used (0x1E if nothing connected)
                        // Button order: B, Y, Select, Start, Up, Down, Left, Right, A, X, L, R
                        let v = if self.controller_strobe {
                            ((self.controller_state[1] >> 15) & 1) as u8
                        } else {
                            // A connected pad shifts in 1s behind its 16 bits;
                            // games read the 17th bit to detect a controller.
                            let cur = self.controller_shift[1].get();
                            let bit = ((cur >> 15) & 1) as u8;
                            self.controller_shift[1].set((cur << 1) | 1);
                            bit
                        };
                        self.open_bus.set(v);
                        v
                    }
                    // $4218-$421F - JOYxL/JOYxH - Auto-joypad read (only valid when auto-read enabled)
                    0x4218 => {
                        if self.auto_joypad_enable {
                            (self.auto_joypad_latch[0] & 0xFF) as u8 // JOY1L
                        } else {
                            0 // Return 0 when auto-read disabled
                        }
                    }
                    0x4219 => {
                        if self.auto_joypad_enable {
                            ((self.auto_joypad_latch[0] >> 8) & 0xFF) as u8 // JOY1H
                        } else {
                            0
                        }
                    }
                    0x421A => {
                        if self.auto_joypad_enable {
                            (self.auto_joypad_latch[1] & 0xFF) as u8 // JOY2L
                        } else {
                            0
                        }
                    }
                    0x421B => {
                        if self.auto_joypad_enable {
                            ((self.auto_joypad_latch[1] >> 8) & 0xFF) as u8 // JOY2H
                        } else {
                            0
                        }
                    }
                    // JOY3/JOY4 - Controllers 3 and 4 (multitap support not implemented)
                    // Low priority: Most games only use 2 controllers
                    // Would require full multitap implementation for 3-4 player games
                    0x421C => 0, // JOY3L
                    0x421D => 0, // JOY3H
                    0x421E => 0, // JOY4L
                    0x421F => 0, // JOY4H
                    // $420C - HDMAEN - HDMA Enable (read)
                    0x420C => {
                        let v = self.hdma_enable;
                        self.open_bus.set(v);
                        v
                    }
                    // $43x0-$43xA - DMA channel registers (read)
                    0x4300..=0x437F => {
                        let ch = ((offset - 0x4300) >> 4) as usize & 7;
                        let reg = (offset & 0x0F) as usize;
                        let v = match reg {
                            0x0 => self.dma_channels[ch].control,
                            0x1 => self.dma_channels[ch].b_addr,
                            0x2 => (self.dma_channels[ch].a_addr & 0xFF) as u8,
                            0x3 => ((self.dma_channels[ch].a_addr >> 8) & 0xFF) as u8,
                            0x4 => ((self.dma_channels[ch].a_addr >> 16) & 0xFF) as u8,
                            0x5 => (self.dma_channels[ch].size & 0xFF) as u8,
                            0x6 => ((self.dma_channels[ch].size >> 8) & 0xFF) as u8,
                            0x7 => self.dma_channels[ch].hdma_bank,
                            0x8 => (self.dma_channels[ch].hdma_table & 0xFF) as u8,
                            0x9 => ((self.dma_channels[ch].hdma_table >> 8) & 0xFF) as u8,
                            0xA => self.dma_channels[ch].hdma_line,
                            _ => 0xFF, // Open bus for unused registers
                        };
                        self.open_bus.set(v);
                        v
                    }
                    // Expansion area claimed by a cartridge chip (Super FX $3000-$34FF)
                    0x2000..=0x5FFF
                        if self
                            .cartridge
                            .as_ref()
                            .is_some_and(|cart| cart.chip_maps_address(addr)) =>
                    {
                        let v = self.cartridge.as_ref().map_or(0, |cart| cart.read(addr));
                        self.open_bus.set(v);
                        v
                    }
                    // Other hardware registers
                    0x2000..=0x5FFF => {
                        log(LogCategory::Bus, LogLevel::Trace, || {
                            format!("SNES: Read from stubbed hardware register 0x{:04X} (bank 0x{:02X})", addr, bank)
                        });
                        // Best-effort open bus behavior: return last data bus value.
                        self.open_bus.get()
                    }
                    // $6000-$7FFF: Expansion / cartridge-mapped region (SRAM on HiROM)
                    0x6000..=0x7FFF => {
                        if let Some(ref cart) = self.cartridge {
                            cart.read(addr)
                        } else {
                            self.open_bus.get()
                        }
                    }
                    // Cartridge ROM
                    0x8000..=0xFFFF => {
                        if let Some(ref cart) = self.cartridge {
                            cart.read(addr)
                        } else {
                            0
                        }
                    }
                }
            }
            // Banks $7E-$7F: Full WRAM mirror
            0x7E..=0x7F => {
                let wram_addr = ((bank as usize - 0x7E) << 16) | offset as usize;
                self.wram[wram_addr]
            }
            // Banks $40-$6F and $C0-$FF: Cartridge ROM
            _ => {
                if let Some(ref cart) = self.cartridge {
                    cart.read(addr)
                } else {
                    0
                }
            }
        }
    }

    fn write(&mut self, addr: u32, val: u8) {
        self.accumulate_access_cycles(addr);
        let bank = (addr >> 16) as u8;
        let offset = (addr & 0xFFFF) as u16;

        match bank {
            // Banks $00-$3F and $80-$BF: System area
            0x00..=0x3F | 0x80..=0xBF => {
                match offset {
                    // WRAM (shadow at $0000-$1FFF)
                    0x0000..=0x1FFF => {
                        if offset == 0x003F {
                            log(LogCategory::Interrupts, LogLevel::Debug, || {
                                format!(
                                    "SNES WRAM: write $003F = ${:02X} (PC=${:06X})",
                                    val, self.last_cpu_pc
                                )
                            });
                        }
                        self.wram[offset as usize] = val;
                    }

                    // $2180-$2183 - WRAM access port
                    0x2180 => {
                        self.open_bus.set(val);
                        let cur = self.wram_port_addr.get();
                        let a = (cur as usize) & 0x1FFFF;
                        self.wram[a] = val;
                        self.wram_port_addr.set((cur + 1) & 0x1FFFF);
                    }
                    0x2181 => {
                        self.open_bus.set(val);
                        let cur = self.wram_port_addr.get();
                        self.wram_port_addr.set((cur & !0xFF) | (val as u32));
                    }
                    0x2182 => {
                        self.open_bus.set(val);
                        let cur = self.wram_port_addr.get();
                        self.wram_port_addr
                            .set((cur & !(0xFF << 8)) | ((val as u32) << 8));
                    }
                    0x2183 => {
                        self.open_bus.set(val);
                        let cur = self.wram_port_addr.get();
                        self.wram_port_addr
                            .set((cur & !(1 << 16)) | (((val as u32) & 1) << 16));
                    }

                    // $2140-$2143 - APUIO0-3 - APU Communication Ports
                    0x2140..=0x2143 => {
                        let port = (offset - 0x2140) as u8;

                        // Use real SPC700 if available
                        if let Some(ref spc700_cell) = self.spc700 {
                            spc700_cell.borrow_mut().write_port(port, val);
                        } else {
                            // Use stub protocol
                            let port = port as usize;

                            // Defensive bounds check: the match range 0x2140..=0x2143 guarantees port is 0-3,
                            // but we verify explicitly before array indexing for clarity and safety
                            debug_assert!(port < 4, "APU port index must be 0-3, got {}", port);

                            // Enhanced APU communication protocol stub with state machine
                            // The SPC700 boot ROM implements a multi-round handshake protocol
                            // We simulate this with a proper state machine to handle multiple upload sessions

                            // Record S-CPU write into input port latch
                            self.apu_in_ports[port] = val;

                            // Check for boot handshake pattern (all ports cleared to $00)
                            // Must check BEFORE updating apu_last_written
                            let boot_handshake_pattern = port == 3 && {
                                let mut temp = self.apu_last_written;
                                temp[port] = val;
                                temp == [0x00, 0x00, 0x00, 0x00]
                            };

                            // Track what was written for protocol detection (after pattern check)
                            self.apu_last_written[port] = val;

                            // Handle boot handshake
                            if boot_handshake_pattern {
                                log(LogCategory::Bus, LogLevel::Debug, || {
                                    "SNES Bus: APU boot handshake - setting ready signature"
                                        .to_string()
                                });
                                // SPC700 IPL ready signature
                                self.apu_out_ports[0] = 0xAA; // Low byte of $BBAA
                                self.apu_out_ports[1] = 0xBB; // High byte of $BBAA
                                self.apu_out_ports[2] = 0x00;
                                self.apu_out_ports[3] = 0x00;
                                self.apu_response_delay = 10;
                                self.apu_transfer_counter = 0;
                                self.apu_expected_counter = 0;
                                self.apu_state = ApuState::BootReady;
                                return;
                            }

                            // Detect new session starts based on write patterns
                            // Writes to ports 2-3 (address/control) when in Ready state indicate new session
                            if (port == 2 || port == 3) && self.apu_state == ApuState::Ready {
                                log(LogCategory::Bus, LogLevel::Debug, || {
                                    format!(
                                        "SNES Bus: APU new session detected (port {} write)",
                                        port
                                    )
                                });
                                self.apu_session_id = self.apu_session_id.wrapping_add(1);
                                self.apu_state = ApuState::Idle;
                                // Some games read back ports 2/3; mirror them on the output side.
                                self.apu_out_ports[port] = val;
                                return;
                            }

                            log(LogCategory::Bus, LogLevel::Debug, || {
                                format!(
                                    "SNES Bus: APU write handler - state: {:?}, port: {}, val: 0x{:02X}, current port 0: 0x{:02X}",
                                    self.apu_state, port, val, self.apu_out_ports[0]
                                )
                            });

                            match self.apu_state {
                                ApuState::Idle | ApuState::BootReady | ApuState::Ready => {
                                    // Check for upload command byte (port 0 with non-zero, non-AA value)
                                    // This typically starts a data upload sequence
                                    if port == 0 && val != 0x00 && val != 0xAA {
                                        log(LogCategory::Bus, LogLevel::Debug, || {
                                            format!(
                                            "SNES Bus: APU starting upload session {} with command 0x{:02X}",
                                            self.apu_session_id, val
                                        )
                                        });
                                        // Echo the command byte to acknowledge
                                        self.apu_out_ports[0] = val;
                                        self.apu_transfer_counter = 1;
                                        // First data byte will have counter = 0
                                        self.apu_expected_counter = 0;
                                        self.apu_state = ApuState::Uploading;
                                        self.apu_response_delay = 5;
                                    }
                                    // Port 0 write with 0x00 or 0xAA - acknowledge directly (helps early boot code)
                                    else if port == 0 {
                                        self.apu_out_ports[0] = val;
                                    } else {
                                        // Ports 2/3 are often treated as address/control; mirror them to output.
                                        // Do not mirror port 1 (data) to avoid corrupting 16-bit reads.
                                        if port == 2 || port == 3 {
                                            self.apu_out_ports[port] = val;
                                        }
                                    }
                                }

                                ApuState::Uploading => {
                                    // SPC700 IPL upload protocol:
                                    // - CPU writes data byte to port 1, counter to port 0
                                    // - SPC echoes counter on port 0 to acknowledge
                                    // - Counter increments by 1 each byte (wraps 0xFF → 0x00)
                                    // - End of block: CPU writes counter value != expected_counter
                                    //   (deliberately skips a value to signal termination)
                                    if port == 0 {
                                        // Always echo port 0 writes immediately.
                                        // Many commercial boot loaders poll $2140 right after writing.
                                        self.apu_out_ports[0] = val;
                                        self.apu_response_delay = 1;

                                        // Check if this matches the expected counter
                                        if val == self.apu_expected_counter {
                                            // Normal data transfer - advance expected counter
                                            self.apu_expected_counter =
                                                self.apu_expected_counter.wrapping_add(1);
                                        } else {
                                            // Counter mismatch = end-of-block signal
                                            // The uploaded code would now execute on real hardware.
                                            // Simulate by transitioning to BootReady so the game
                                            // can proceed to the next upload block or continue.
                                            log(LogCategory::Bus, LogLevel::Debug, || {
                                                format!(
                                                    "SNES Bus: APU end-of-block detected (expected counter 0x{:02X}, got 0x{:02X}), {} bytes transferred",
                                                    self.apu_expected_counter, val, self.apu_transfer_counter
                                                )
                                            });
                                            self.apu_out_ports[0] = val; // Echo the termination value
                                            self.apu_out_ports[1] = 0xBB;
                                            self.apu_out_ports[2] = 0x00;
                                            self.apu_out_ports[3] = 0x00;
                                            self.apu_transfer_counter = 0;
                                            self.apu_state = ApuState::BootReady;
                                            self.apu_response_delay = 10;
                                        }
                                    } else if port == 1 {
                                        self.apu_transfer_counter =
                                            self.apu_transfer_counter.wrapping_add(1);

                                        // Hot path optimization: Remove trace logging from APU upload loop
                                        // This is called for every byte uploaded to APU (potentially thousands)

                                        // Acknowledge index/counter
                                        self.apu_out_ports[0] = self.apu_in_ports[0];
                                        self.apu_response_delay = 5;
                                    } else {
                                        // Mirror ports 2/3 on output side for robustness.
                                        if port == 2 || port == 3 {
                                            self.apu_out_ports[port] = val;
                                        }
                                    }
                                }
                            }
                        } // End of stub else block
                    }
                    // $2100-$213F - PPU registers (excluding APU ports above)
                    // Note: $2140-$2143 are handled by the APU case above
                    0x2100 => {
                        log(LogCategory::PPU, LogLevel::Info, || {
                            format!(
                                "SNES Bus: [PC=${:06X}] write $2100 (INIDISP) = 0x{:02X}",
                                self.last_cpu_pc, val
                            )
                        });
                        self.ppu.write_register(offset, val)
                    }
                    0x2101..=0x213F => self.ppu.write_register(offset, val),
                    // $4200 - NMITIMEN - Interrupt Enable and Joypad Request
                    0x4200 => {
                        self.open_bus.set(val);
                        log(LogCategory::Interrupts, LogLevel::Trace, || {
                            format!(
                                "SNES Bus: [PC=${:06X}] write $4200 (NMITIMEN) = 0x{:02X}",
                                self.last_cpu_pc, val
                            )
                        });
                        // Bit 7: NMI enable
                        // Bits 5-4: H/V timer IRQ enable (00=off, 01=H, 10=V, 11=HV)
                        // Bit 0: Joypad auto-read enable
                        let old_nmi_enable = self.ppu.nmi_enable;
                        self.ppu.nmi_enable = (val & 0x80) != 0;
                        if !old_nmi_enable && self.ppu.nmi_enable {
                            self.ppu.notify_nmi_enable(true);
                        }

                        // H/V timer IRQ mode (bits 5-4)
                        let old_hv_irq_mode = self.hv_irq_mode;
                        self.hv_irq_mode = (val >> 4) & 0x03;
                        if old_hv_irq_mode != self.hv_irq_mode {
                            log(LogCategory::Interrupts, LogLevel::Debug, || {
                                let mode_str = match self.hv_irq_mode {
                                    0 => "disabled",
                                    1 => "H-timer only",
                                    2 => "V-timer only",
                                    3 => "H+V timer",
                                    _ => "unknown",
                                };
                                format!("SNES Bus: H/V timer IRQ mode = {}", mode_str)
                            });
                        }
                        // Disabling the timer releases the IRQ line (TIMEUP).
                        if self.hv_irq_mode == 0 {
                            self.irq_flag.set(false);
                        }

                        if old_nmi_enable != self.ppu.nmi_enable {
                            log(LogCategory::Interrupts, LogLevel::Debug, || {
                                format!(
                                    "SNES Bus: NMI {}",
                                    if self.ppu.nmi_enable {
                                        "enabled"
                                    } else {
                                        "disabled"
                                    }
                                )
                            });
                        }

                        // Bit 0: Auto-joypad read enable
                        let old_auto_joypad = self.auto_joypad_enable;
                        self.auto_joypad_enable = (val & 0x01) != 0;
                        if old_auto_joypad != self.auto_joypad_enable {
                            log(LogCategory::Bus, LogLevel::Debug, || {
                                format!(
                                    "SNES Bus: Auto-joypad read {}",
                                    if self.auto_joypad_enable {
                                        "enabled"
                                    } else {
                                        "disabled"
                                    }
                                )
                            });
                        }
                    }
                    // $4201 - WRIO - Programmable I/O port
                    0x4201 => {
                        self.open_bus.set(val);
                        self.wrio = val;
                    }
                    // $4202 - WRMPYA - Multiplicand A
                    0x4202 => {
                        self.open_bus.set(val);
                        self.wrmpya = val;
                    }
                    // $4203 - WRMPYB - Multiplicand B (write triggers multiplication)
                    0x4203 => {
                        self.open_bus.set(val);
                        self.wrmpyb = val;
                        // Hardware multiply takes 8 CPU cycles.
                        // CPU cycle = 6-12 master cycles depending on speed.
                        // Use 8 * 8 = 64 master cycles as a reasonable average.
                        let product = (self.wrmpya as u16).wrapping_mul(self.wrmpyb as u16);
                        self.math_pending_quotient = self.div_quotient; // unchanged
                        self.math_pending_product = product;
                        self.math_timer = 64;
                    }
                    // $4204-$4205 - WRDIVL/WRDIVH - Dividend
                    0x4204 => {
                        self.open_bus.set(val);
                        self.wrdiv = (self.wrdiv & 0xFF00) | (val as u16);
                    }
                    0x4205 => {
                        self.open_bus.set(val);
                        self.wrdiv = (self.wrdiv & 0x00FF) | ((val as u16) << 8);
                    }
                    // $4206 - WRDIVB - Divisor (write triggers division)
                    0x4206 => {
                        self.open_bus.set(val);
                        self.wrdivb = val;
                        // Hardware divide takes 16 CPU cycles.
                        // Use 16 * 8 = 128 master cycles as a reasonable average.
                        let (quotient, remainder) = if self.wrdivb == 0 {
                            (0xFFFF, self.wrdiv)
                        } else {
                            let divisor = self.wrdivb as u16;
                            (self.wrdiv / divisor, self.wrdiv % divisor)
                        };
                        self.math_pending_quotient = quotient;
                        self.math_pending_product = remainder;
                        self.math_timer = 128;
                    }
                    // $4207-$420A - H/V timer registers
                    0x4207 => {
                        self.open_bus.set(val);
                        self.htime = (self.htime & 0xFF00) | (val as u16);
                    }
                    0x4208 => {
                        self.open_bus.set(val);
                        self.htime = (self.htime & 0x00FF) | ((val as u16) << 8);
                    }
                    0x4209 => {
                        self.open_bus.set(val);
                        self.vtime = (self.vtime & 0xFF00) | (val as u16);
                    }
                    0x420A => {
                        self.open_bus.set(val);
                        self.vtime = (self.vtime & 0x00FF) | ((val as u16) << 8);
                    }
                    // $420D - MEMSEL
                    0x420D => {
                        self.open_bus.set(val);
                        self.memsel = val;
                    }
                    // $4016 - JOYWR - Controller Strobe
                    0x4016 => {
                        self.open_bus.set(val);
                        // Bit 0: Controller strobe (1 = latch, 0 = shift)
                        let old_strobe = self.controller_strobe;
                        self.controller_strobe = (val & 1) != 0;

                        // On falling edge (1 -> 0), latch the controller state
                        if old_strobe && !self.controller_strobe {
                            log(LogCategory::Bus, LogLevel::Trace, || {
                                format!(
                                    "SNES Bus: Controller latch - P1: 0x{:04X}, P2: 0x{:04X}",
                                    self.controller_state[0], self.controller_state[1]
                                )
                            });
                            self.controller_shift[0].set(self.controller_state[0]);
                            self.controller_shift[1].set(self.controller_state[1]);
                        }
                    }
                    // $420B - MDMAEN - DMA Enable
                    0x420B => {
                        self.open_bus.set(val);
                        // Each bit enables a DMA channel
                        if val != 0 {
                            log(LogCategory::Bus, LogLevel::Info, || {
                                format!("SNES Bus: Starting DMA on channels 0b{:08b}", val)
                            });
                            // Execute DMA transfer and set pending cycles to halt the CPU
                            let cycles = self.do_dma(val);
                            self.pending_dma_cycles.set(cycles);
                            log(LogCategory::Bus, LogLevel::Debug, || {
                                format!("SNES Bus: DMA halting CPU for {} cycles", cycles)
                            });
                        }
                    }
                    // $420C - HDMAEN - HDMA Enable
                    0x420C => {
                        self.open_bus.set(val);
                        self.hdma_enable = val;
                        if val != 0 {
                            log(LogCategory::Bus, LogLevel::Info, || {
                                format!("SNES Bus: HDMA enabled for channels 0b{:08b}", val)
                            });
                        }
                    }
                    // $43x0-$43xA - DMA channel registers (write)
                    0x4300..=0x437F => {
                        let ch = ((offset - 0x4300) >> 4) as usize & 7;
                        let reg = (offset & 0x0F) as usize;
                        match reg {
                            0x0 => self.dma_channels[ch].control = val,
                            0x1 => self.dma_channels[ch].b_addr = val,
                            0x2 => {
                                self.dma_channels[ch].a_addr =
                                    (self.dma_channels[ch].a_addr & 0xFFFF00) | (val as u32);
                            }
                            0x3 => {
                                self.dma_channels[ch].a_addr =
                                    (self.dma_channels[ch].a_addr & 0xFF00FF) | ((val as u32) << 8);
                            }
                            0x4 => {
                                self.dma_channels[ch].a_addr = (self.dma_channels[ch].a_addr
                                    & 0x00FFFF)
                                    | ((val as u32) << 16);
                            }
                            0x5 => {
                                self.dma_channels[ch].size =
                                    (self.dma_channels[ch].size & 0xFF00) | (val as u16);
                            }
                            0x6 => {
                                self.dma_channels[ch].size =
                                    (self.dma_channels[ch].size & 0x00FF) | ((val as u16) << 8);
                            }
                            0x7 => self.dma_channels[ch].hdma_bank = val,
                            0x8 => {
                                self.dma_channels[ch].hdma_table =
                                    (self.dma_channels[ch].hdma_table & 0xFF00) | (val as u16);
                            }
                            0x9 => {
                                self.dma_channels[ch].hdma_table =
                                    (self.dma_channels[ch].hdma_table & 0x00FF)
                                        | ((val as u16) << 8);
                            }
                            0xA => self.dma_channels[ch].hdma_line = val,
                            _ => {} // Unused registers, ignore writes
                        }
                    }
                    // Expansion area claimed by a cartridge chip (Super FX $3000-$34FF)
                    0x2000..=0x5FFF => {
                        if let Some(ref mut cart) = self.cartridge {
                            if cart.chip_maps_address(addr) {
                                cart.write(addr, val);
                            }
                        }
                    }
                    // $6000-$7FFF: Expansion / cartridge-mapped region (SRAM on HiROM)
                    0x6000..=0x7FFF => {
                        if let Some(ref mut cart) = self.cartridge {
                            cart.write(addr, val);
                        }
                    }
                    // Cartridge ROM/RAM
                    0x8000..=0xFFFF => {
                        if let Some(ref mut cart) = self.cartridge {
                            cart.write(addr, val);
                        }
                    }
                }
            }
            // Banks $7E-$7F: Full WRAM mirror
            0x7E..=0x7F => {
                let wram_addr = ((bank as usize - 0x7E) << 16) | offset as usize;
                self.wram[wram_addr] = val;
            }
            // Banks $40-$6F and $C0-$FF: Cartridge ROM/RAM
            _ => {
                if let Some(ref mut cart) = self.cartridge {
                    cart.write(addr, val);
                }
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_controller_registers() {
        let mut bus = SnesBus::new();

        // Set controller 1 state: B button (bit 15)
        bus.set_controller(0, 0x8000);

        // Simulate VBlank auto-joypad latch (normally triggered by PPU)
        bus.start_auto_joypad_read();

        // Read auto-joypad registers
        let joy1l = bus.read(0x4218);
        let joy1h = bus.read(0x4219);
        assert_eq!(joy1l, 0x00);
        assert_eq!(joy1h, 0x80); // B button
    }

    #[test]
    fn test_controller_serial_read() {
        let mut bus = SnesBus::new();

        // Set controller state: A button (bit 7)
        bus.set_controller(0, 0x0080);

        // Latch state
        bus.write(0x4016, 1);
        bus.write(0x4016, 0);

        // Read bits serially (SNES sends MSB first: B, Y, Select, Start, ...)
        let mut bits_read = 0u16;
        for i in 0..16 {
            let bit = bus.read(0x4016) & 1;
            bits_read |= (bit as u16) << (15 - i);
        }

        assert_eq!(bits_read, 0x0080); // Should match the A button state
    }

    #[test]
    fn test_controller_reads_ones_after_sixteen_bits() {
        let mut bus = SnesBus::new();
        bus.set_controller(0, 0x0000);
        bus.write(0x4016, 1);
        bus.write(0x4016, 0);
        for _ in 0..16 {
            assert_eq!(bus.read(0x4016) & 1, 0);
        }
        // Games detect a connected pad by the 17th bit reading 1
        assert_eq!(bus.read(0x4016) & 1, 1);
        assert_eq!(bus.read(0x4016) & 1, 1);
    }

    #[test]
    fn test_hv_timer_matches_within_sampled_span() {
        let mut bus = SnesBus::new();
        bus.write(0x4207, 100); // HTIME = 100
        bus.write(0x4208, 0);
        bus.write(0x4209, 10); // VTIME = 10
        bus.write(0x420A, 0);
        bus.write(0x4200, 0x30); // H+V timer

        // The beam is sampled every few dots: the target is hit when it
        // lies between two samples, and only once.
        assert!(!bus.check_hv_timer_irq(10, 95));
        assert!(bus.check_hv_timer_irq(10, 103));
        assert!(!bus.check_hv_timer_irq(10, 110));

        // TIMEUP holds the IRQ line until $4211 is read
        bus.trigger_hv_irq();
        assert!(bus.irq_line());
        assert!(bus.irq_line());
        assert_eq!(bus.read(0x4211) & 0x80, 0x80);
        assert!(!bus.irq_line());

        // Disabling the timer releases the line as well
        bus.trigger_hv_irq();
        bus.write(0x4200, 0x00);
        assert!(!bus.irq_line());
    }

    #[test]
    fn test_controller_strobe() {
        let mut bus = SnesBus::new();

        // Set controller state
        bus.set_controller(0, 0x1234);

        // Strobe on - should read current button B (bit 15)
        bus.write(0x4016, 1);
        let bit_strobed = bus.read(0x4016) & 1;
        assert_eq!(bit_strobed, 0); // bit 15 of 0x1234 is 0

        // Strobe off - latch and shift
        bus.write(0x4016, 0);

        // Read first bit (bit 15 = MSB)
        let bit0 = bus.read(0x4016) & 1;
        assert_eq!(bit0, 0); // MSB of 0x1234 is 0
    }

    #[test]
    fn test_dual_controllers() {
        let mut bus = SnesBus::new();

        // Set different states for both controllers
        bus.set_controller(0, 0xAAAA);
        bus.set_controller(1, 0x5555);

        // Simulate VBlank auto-joypad latch (normally triggered by PPU)
        bus.start_auto_joypad_read();

        // Read auto-joypad registers
        assert_eq!(bus.read(0x4218), 0xAA); // JOY1L
        assert_eq!(bus.read(0x4219), 0xAA); // JOY1H
        assert_eq!(bus.read(0x421A), 0x55); // JOY2L
        assert_eq!(bus.read(0x421B), 0x55); // JOY2H

        // Latch both controllers
        bus.write(0x4016, 1);
        bus.write(0x4016, 0);

        // Read first bits from both controllers (MSB first = bit 15)
        let bit1_0 = bus.read(0x4016) & 1;
        let bit2_0 = bus.read(0x4017) & 1;

        assert_eq!(bit1_0, 1); // MSB of 0xAAAA is 1
        assert_eq!(bit2_0, 0); // MSB of 0x5555 is 0
    }

    #[test]
    fn test_dma_registers() {
        let mut bus = SnesBus::new();

        // Write to DMA channel 0 registers
        bus.write(0x4300, 0x01); // Control
        bus.write(0x4301, 0x18); // B-bus address ($2118 = VRAM data low)
        bus.write(0x4302, 0x00); // A-bus address low
        bus.write(0x4303, 0x80); // A-bus address mid
        bus.write(0x4304, 0x7E); // A-bus address high (bank)
        bus.write(0x4305, 0x00); // Size low (256 bytes)
        bus.write(0x4306, 0x01); // Size high

        // Read back registers
        assert_eq!(bus.read(0x4300), 0x01);
        assert_eq!(bus.read(0x4301), 0x18);
        assert_eq!(bus.read(0x4302), 0x00);
        assert_eq!(bus.read(0x4303), 0x80);
        assert_eq!(bus.read(0x4304), 0x7E);
        assert_eq!(bus.read(0x4305), 0x00);
        assert_eq!(bus.read(0x4306), 0x01);
    }

    #[test]
    fn test_apu_ports_echo() {
        let mut bus = SnesBus::new();

        // This test targets the real SPC700 + IPL ROM behavior.
        bus.enable_spc700();

        // With real SPC700, we need to wait for it to boot and write $BBAA signature
        // tick_cycles now takes master cycles. SPC700 ratio: 1024/21477.
        // IPL boot needs ~4000 SPC cycles ≈ 90000 master cycles.
        bus.tick_cycles(100000);

        // Verify SPC700 is ready (wrote $BBAA)
        assert_eq!(
            bus.read(0x2140),
            0xAA,
            "SPC700 should signal ready with $AA"
        );
        assert_eq!(
            bus.read(0x2141),
            0xBB,
            "SPC700 should signal ready with $BB"
        );

        // Send start command with entry point
        bus.write(0x2142, 0x00); // Entry point low byte
        bus.write(0x2143, 0x02); // Entry point high byte
        bus.write(0x2141, 0x01); // Non-zero (upload mode)
        bus.write(0x2140, 0xCC); // Start signal

        bus.tick_cycles(5000);

        // SPC700 should echo $CC back
        assert_eq!(bus.read(0x2140), 0xCC, "SPC700 should acknowledge with $CC");

        // CRITICAL: Write 0 to port 0 to signal ready for upload
        // The IPL ROM at $FFD6-$FFD8 waits for port 0 to become 0 before proceeding
        bus.write(0x2140, 0x00);
        bus.tick_cycles(500); // Give SPC700 time to see the 0

        // Now upload a byte (index 1, data $DE)
        // Note: IPL ROM waits for port 0 = 0 at $FFD6-$FFD8, then proceeds to upload loop
        // Write index first, then data (matches IPL ROM read order)
        bus.write(0x2140, 0x01); // Index 1
        bus.write(0x2141, 0xDE); // Data

        bus.tick_cycles(5000);

        // SPC700 should echo index 1
        assert_eq!(bus.read(0x2140), 0x01, "SPC700 should echo index 1");
    }

    #[test]
    fn test_apu_ports_initial_values() {
        let mut bus = SnesBus::new();

        // This test verifies the real SPC700 IPL signature behavior.
        bus.enable_spc700();

        // With real SPC700, we need to run it for enough cycles to complete boot
        // and write the $BBAA ready signature
        // tick_cycles now takes master cycles. IPL boot needs ~90000+ master cycles.
        bus.tick_cycles(100000);

        // APU ports should now have ready values from SPC700 IPL ROM
        // SPC700 IPL sets ports to $BBAA when read as 16-bit little-endian value
        // This means: $2140 (port 0) = 0xAA (low byte), $2141 (port 1) = 0xBB (high byte)
        assert_eq!(bus.read(0x2140), 0xAA, "Port 0 should be $AA after boot");
        assert_eq!(bus.read(0x2141), 0xBB, "Port 1 should be $BB after boot");
        assert_eq!(bus.read(0x2142), 0x00, "Port 2 should be $00");
        assert_eq!(bus.read(0x2143), 0x00, "Port 3 should be $00");
    }

    #[test]
    fn test_dma_transfer_simple() {
        let mut bus = SnesBus::new();

        // Set up WRAM with test data
        for i in 0..16 {
            bus.wram[i] = (i as u8) * 0x11;
        }

        // Configure DMA channel 0: WRAM -> VRAM
        bus.write(0x4300, 0x01); // Mode 1: 2 registers write once
        bus.write(0x4301, 0x18); // B-bus: $2118 (VMDATAL)
        bus.write(0x4302, 0x00); // A-bus: $7E0000 (WRAM start)
        bus.write(0x4303, 0x00);
        bus.write(0x4304, 0x7E);
        bus.write(0x4305, 0x10); // Size: 16 bytes
        bus.write(0x4306, 0x00);

        // Trigger DMA
        bus.write(0x420B, 0x01); // Enable channel 0

        // Verify data was transferred to VRAM (through PPU)
        // The DMA should have written to VMDATAL, which updates VRAM
        // Note: This is a basic test - actual VRAM verification would require
        // checking the PPU's internal state
    }

    #[test]
    fn test_dma_multiple_channels() {
        let mut bus = SnesBus::new();

        // Configure two channels
        bus.write(0x4300, 0x00); // Channel 0: mode 0
        bus.write(0x4301, 0x18); // B-bus: VRAM
        bus.write(0x4302, 0x00); // A-bus: $7E0000
        bus.write(0x4303, 0x00);
        bus.write(0x4304, 0x7E);
        bus.write(0x4305, 0x08); // 8 bytes
        bus.write(0x4306, 0x00);

        bus.write(0x4310, 0x00); // Channel 1: mode 0
        bus.write(0x4311, 0x22); // B-bus: CGRAM
        bus.write(0x4312, 0x10); // A-bus: $7E0010
        bus.write(0x4313, 0x00);
        bus.write(0x4314, 0x7E);
        bus.write(0x4315, 0x08); // 8 bytes
        bus.write(0x4316, 0x00);

        // Trigger both channels
        bus.write(0x420B, 0x03); // Enable channels 0 and 1

        // Both channels should complete
    }

    #[test]
    fn test_hdma_enable_register() {
        let mut bus = SnesBus::new();

        // Write to HDMA enable register
        bus.write(0x420C, 0x05); // Enable channels 0 and 2

        // Read back
        assert_eq!(bus.read(0x420C), 0x05);
        assert_eq!(bus.hdma_enable, 0x05);
    }

    #[test]
    fn test_hdma_initialization() {
        let mut bus = SnesBus::new();

        // Configure HDMA channel 0
        bus.write(0x4300, 0x00); // Mode 0, direct
        bus.write(0x4301, 0x00); // B-bus: $2100 (INIDISP - brightness)
        bus.write(0x4302, 0x00); // HDMA table address low ($43x2)
        bus.write(0x4303, 0x10); // HDMA table address high ($43x3)
        bus.write(0x4304, 0x7E); // HDMA table bank ($43x4)

        // Set up a simple HDMA table in WRAM
        // Format: [line_count, data, line_count, data, ..., 0]
        bus.wram[0x1000] = 0x01; // 1 scanline
        bus.wram[0x1001] = 0x0F; // Full brightness
        bus.wram[0x1002] = 0x00; // Terminate

        // Enable HDMA
        bus.write(0x420C, 0x01); // Enable channel 0

        // Initialize HDMA
        bus.init_hdma();

        // Verify state was initialized
        assert!(bus.hdma_state[0].active);
        assert_eq!(bus.hdma_state[0].table_addr, 0x7E1000);
    }

    #[test]
    fn test_hdma_execution_simple() {
        let mut bus = SnesBus::new();

        // Configure HDMA channel 0 for brightness control
        bus.write(0x4300, 0x00); // Mode 0: 1 byte transfer, direct
        bus.write(0x4301, 0x00); // B-bus: $2100 (INIDISP)
        bus.write(0x4302, 0x00); // HDMA table address low ($43x2)
        bus.write(0x4303, 0x20); // HDMA table address high ($43x3)
        bus.write(0x4304, 0x7E); // HDMA table bank ($43x4)

        // Set up HDMA table: 2 scanlines of 0x0F brightness, then terminate
        bus.wram[0x2000] = 0x02; // 2 scanlines
        bus.wram[0x2001] = 0x0F; // Brightness value
        bus.wram[0x2002] = 0x00; // Terminate

        // Enable and initialize HDMA
        bus.write(0x420C, 0x01);
        bus.init_hdma();

        // Execute HDMA for first scanline
        let _cycles = bus.do_hdma();

        // Verify the HDMA executed (line counter should be decremented)
        assert_eq!(bus.hdma_state[0].line_counter, 1);

        // Execute HDMA for second scanline
        let _cycles = bus.do_hdma();

        // Line counter should be 0, ready to fetch next entry
        assert_eq!(bus.hdma_state[0].line_counter, 0);

        // Execute HDMA again - should terminate
        let _cycles = bus.do_hdma();

        // Channel should be inactive now
        assert!(!bus.hdma_state[0].active);
    }

    #[test]
    fn test_hdma_repeat_mode() {
        let mut bus = SnesBus::new();

        // Configure HDMA
        bus.write(0x4300, 0x00); // Mode 0
        bus.write(0x4301, 0x00); // $2100
        bus.write(0x4302, 0x00); // Table address low
        bus.write(0x4303, 0x30); // Table address high
        bus.write(0x4304, 0x7E); // Table bank

        // HDMA table with repeat flag set (0x80 | line_count)
        bus.wram[0x3000] = 0x83; // Repeat for 3 scanlines
        bus.wram[0x3001] = 0x07; // Value
        bus.wram[0x3002] = 0x00; // Terminate

        bus.write(0x420C, 0x01);
        bus.init_hdma();

        // Execute HDMA 3 times
        for _ in 0..3 {
            let _cycles = bus.do_hdma();
        }

        // Should still be at same table position (repeat mode)
        // and line counter should be 0
        assert_eq!(bus.hdma_state[0].line_counter, 0);
    }

    #[test]
    fn test_dma_mode_2_write_twice() {
        let mut bus = SnesBus::new();

        // Set up WRAM with test data
        bus.wram[0] = 0xAA;
        bus.wram[1] = 0xBB;

        // Configure DMA channel 0: Mode 2 (2 bytes to 1 register, write twice)
        bus.write(0x4300, 0x02); // Mode 2
        bus.write(0x4301, 0x18); // B-bus: $2118 (VMDATAL)
        bus.write(0x4302, 0x00); // A-bus: $7E0000 (WRAM start)
        bus.write(0x4303, 0x00);
        bus.write(0x4304, 0x7E);
        bus.write(0x4305, 0x02); // Size: 2 bytes
        bus.write(0x4306, 0x00);

        // Trigger DMA
        let cycles = bus.do_dma(0x01);

        // Verify timing: 8 cycles overhead + 2 bytes * 8 cycles = 24 cycles
        assert_eq!(cycles, 24, "Mode 2 should transfer 2 bytes");
    }

    #[test]
    fn test_dma_registers_count_with_transfer() {
        let mut bus = SnesBus::new();
        bus.write(0x4300, 0x00); // Mode 0, increment
        bus.write(0x4301, 0x80); // B-bus: $2180 (WRAM data port)
        bus.write(0x4302, 0x00); // A-bus: $7E1000
        bus.write(0x4303, 0x10);
        bus.write(0x4304, 0x7E);
        bus.write(0x4305, 0x10); // Size: 16 bytes
        bus.write(0x4306, 0x00);
        bus.do_dma(0x01);

        // The address has moved past the data and the counter reads zero
        assert_eq!(bus.read(0x4302), 0x10);
        assert_eq!(bus.read(0x4303), 0x10);
        assert_eq!(bus.read(0x4305), 0x00);
        assert_eq!(bus.read(0x4306), 0x00);
    }

    #[test]
    fn test_dma_on_hdma_channel_ends_at_hdma_event() {
        let mut bus = SnesBus::new();
        for ch in 0..2u32 {
            let base = 0x4300 + ch * 0x10;
            bus.write(base, 0x00); // Mode 0, increment
            bus.write(base + 1, 0x80); // B-bus: $2180
            bus.write(base + 2, 0x00); // A-bus: $7E1000
            bus.write(base + 3, 0x10);
            bus.write(base + 4, 0x7E);
            bus.write(base + 5, 0x00); // Size: $200 bytes
            bus.write(base + 6, 0x02);
        }
        bus.write(0x420C, 0x02); // Channel 1 is an HDMA channel

        // At the top of line 0 the next HDMA transfer is 1096 master cycles
        // away: after the 8-cycle channel overhead, 136 bytes fit.
        bus.frame_cycle = 0;
        let cycles = bus.do_dma(0x02);
        assert_eq!(cycles, 8 + 136 * 8);
        assert_eq!(bus.read(0x4312), 136);
        assert_eq!(bus.read(0x4315), ((0x200 - 136) & 0xFF) as u8);
        assert_eq!(bus.read(0x4316), 0x01);

        // An ordinary channel is not cut short, even late in vblank; the
        // HDMA channel queued behind it has lost its turn by the time the
        // frame wraps.
        bus.write(0x4315, 0x00);
        bus.write(0x4316, 0x02);
        bus.frame_cycle = 261 * 1364;
        let cycles = bus.do_dma(0x03);
        assert_eq!(cycles, 8 + 0x200 * 8 + 8);
        assert_eq!(bus.read(0x4305), 0x00);
        assert_eq!(bus.read(0x4306), 0x00);
        assert_eq!(bus.read(0x4316), 0x02);
    }

    #[test]
    fn test_dma_mode_4_four_registers() {
        let mut bus = SnesBus::new();

        // Set up WRAM with test data
        for i in 0..8 {
            bus.wram[i] = i as u8;
        }

        // Configure DMA channel 0: Mode 4 (4 bytes to 4 registers)
        bus.write(0x4300, 0x04); // Mode 4
        bus.write(0x4301, 0x18); // B-bus: $2118-$211B
        bus.write(0x4302, 0x00); // A-bus: $7E0000 (WRAM start)
        bus.write(0x4303, 0x00);
        bus.write(0x4304, 0x7E);
        bus.write(0x4305, 0x08); // Size: 8 bytes (2 complete cycles)
        bus.write(0x4306, 0x00);

        // Trigger DMA
        let cycles = bus.do_dma(0x01);

        // Verify timing: 8 cycles overhead + 8 bytes * 8 cycles = 72 cycles
        assert_eq!(cycles, 72, "Mode 4 should transfer 8 bytes to 4 registers");
    }

    #[test]
    fn test_hdma_mode_2() {
        let mut bus = SnesBus::new();

        // Configure HDMA: Mode 2 (2 bytes to 1 register)
        bus.write(0x4300, 0x02); // Mode 2, direct
        bus.write(0x4301, 0x18); // B-bus: $2118
        bus.write(0x4302, 0x00); // Table address low
        bus.write(0x4303, 0x30); // Table address high
        bus.write(0x4304, 0x7E); // Table bank

        // HDMA table: 1 scanline, 2 bytes
        bus.wram[0x3000] = 0x01; // 1 scanline
        bus.wram[0x3001] = 0xAA; // Byte 1
        bus.wram[0x3002] = 0xBB; // Byte 2
        bus.wram[0x3003] = 0x00; // Terminate

        bus.write(0x420C, 0x01); // Enable channel 0
        bus.init_hdma();

        // Execute HDMA
        let cycles = bus.do_hdma();

        // Verify timing: 2 bytes * 8 cycles = 16 cycles
        assert_eq!(cycles, 16, "Mode 2 HDMA should transfer 2 bytes");
    }

    #[test]
    fn test_hdma_mode_4() {
        let mut bus = SnesBus::new();

        // Configure HDMA: Mode 4 (4 bytes to 4 registers)
        bus.write(0x4300, 0x04); // Mode 4, direct
        bus.write(0x4301, 0x18); // B-bus: $2118-$211B
        bus.write(0x4302, 0x00); // Table address low
        bus.write(0x4303, 0x30); // Table address high
        bus.write(0x4304, 0x7E); // Table bank

        // HDMA table: 1 scanline, 4 bytes
        bus.wram[0x3000] = 0x01; // 1 scanline
        bus.wram[0x3001] = 0xAA; // Byte 1 -> $2118
        bus.wram[0x3002] = 0xBB; // Byte 2 -> $2119
        bus.wram[0x3003] = 0xCC; // Byte 3 -> $211A
        bus.wram[0x3004] = 0xDD; // Byte 4 -> $211B
        bus.wram[0x3005] = 0x00; // Terminate

        bus.write(0x420C, 0x01); // Enable channel 0
        bus.init_hdma();

        // Execute HDMA
        let cycles = bus.do_hdma();

        // Verify timing: 4 bytes * 8 cycles = 32 cycles
        assert_eq!(
            cycles, 32,
            "Mode 4 HDMA should transfer 4 bytes to 4 registers"
        );
    }

    #[test]
    fn test_hardware_multiply() {
        let mut bus = SnesBus::new();

        // Test basic multiplication: 10 * 20 = 200
        bus.write(0x4202, 10); // WRMPYA
        bus.write(0x4203, 20); // WRMPYB (triggers multiplication)

        // Tick enough cycles for multiply to complete (8 CPU cycles ≈ 64 master cycles)
        bus.tick_cycles(64);

        // Read result from $4216-$4217
        let result_low = bus.read(0x4216);
        let result_high = bus.read(0x4217);
        let result = (result_high as u16) << 8 | result_low as u16;
        assert_eq!(result, 200, "10 * 20 should equal 200");

        // Test maximum values: 255 * 255 = 65025
        bus.write(0x4202, 255);
        bus.write(0x4203, 255);
        bus.tick_cycles(64);
        let result_low = bus.read(0x4216);
        let result_high = bus.read(0x4217);
        let result = (result_high as u16) << 8 | result_low as u16;
        assert_eq!(result, 65025, "255 * 255 should equal 65025");

        // Test zero multiplication
        bus.write(0x4202, 100);
        bus.write(0x4203, 0);
        bus.tick_cycles(64);
        let result_low = bus.read(0x4216);
        let result_high = bus.read(0x4217);
        let result = (result_high as u16) << 8 | result_low as u16;
        assert_eq!(result, 0, "100 * 0 should equal 0");
    }

    #[test]
    fn test_hardware_divide() {
        let mut bus = SnesBus::new();

        // Test basic division: 100 / 5 = 20 remainder 0
        bus.write(0x4204, 100); // WRDIVL
        bus.write(0x4205, 0); // WRDIVH
        bus.write(0x4206, 5); // WRDIVB (triggers division)

        // Tick enough cycles for divide to complete (16 CPU cycles ≈ 128 master cycles)
        bus.tick_cycles(128);

        // Read quotient from $4214-$4215
        let quotient_low = bus.read(0x4214);
        let quotient_high = bus.read(0x4215);
        let quotient = (quotient_high as u16) << 8 | quotient_low as u16;
        assert_eq!(quotient, 20, "100 / 5 should equal 20");

        // Read remainder from $4216-$4217
        let remainder_low = bus.read(0x4216);
        let remainder_high = bus.read(0x4217);
        let remainder = (remainder_high as u16) << 8 | remainder_low as u16;
        assert_eq!(remainder, 0, "100 % 5 should equal 0");

        // Test division with remainder: 107 / 10 = 10 remainder 7
        bus.write(0x4204, 107);
        bus.write(0x4205, 0);
        bus.write(0x4206, 10);
        bus.tick_cycles(128);
        let quotient_low = bus.read(0x4214);
        let quotient_high = bus.read(0x4215);
        let quotient = (quotient_high as u16) << 8 | quotient_low as u16;
        let remainder_low = bus.read(0x4216);
        let remainder_high = bus.read(0x4217);
        let remainder = (remainder_high as u16) << 8 | remainder_low as u16;
        assert_eq!(quotient, 10, "107 / 10 should equal 10");
        assert_eq!(remainder, 7, "107 % 10 should equal 7");

        // Test division by zero: should return 0xFFFF quotient and dividend as remainder
        bus.write(0x4204, 123);
        bus.write(0x4205, 0);
        bus.write(0x4206, 0); // Divide by zero
        bus.tick_cycles(128);
        let quotient_low = bus.read(0x4214);
        let quotient_high = bus.read(0x4215);
        let quotient = (quotient_high as u16) << 8 | quotient_low as u16;
        let remainder_low = bus.read(0x4216);
        let remainder_high = bus.read(0x4217);
        let remainder = (remainder_high as u16) << 8 | remainder_low as u16;
        assert_eq!(quotient, 0xFFFF, "Division by zero should return 0xFFFF");
        assert_eq!(
            remainder, 123,
            "Division by zero should return dividend as remainder"
        );

        // Test 16-bit dividend: 50000 / 100 = 500
        bus.write(0x4204, 0x50); // Low byte (50000 = 0xC350)
        bus.write(0x4205, 0xC3); // High byte
        bus.write(0x4206, 100);
        bus.tick_cycles(128);
        let quotient_low = bus.read(0x4214);
        let quotient_high = bus.read(0x4215);
        let quotient = (quotient_high as u16) << 8 | quotient_low as u16;
        assert_eq!(quotient, 500, "50000 / 100 should equal 500");
    }
}

//! PC memory bus implementation
//!
//! This module implements the memory bus for an IBM PC/XT-compatible system.
//! Memory layout:
//! - 0x00000-0x9FFFF: Conventional memory (640KB)
//! - 0xA0000-0xBFFFF: Video memory (128KB)
//! - 0xC0000-0xFFFFF: ROM area (256KB)
//! - 0xF0000-0xFFFFF: BIOS ROM (64KB)

use crate::bios::BootPriority;
use crate::disk::DiskController;
use crate::dpmi::DpmiDriver;
use crate::keyboard::Keyboard;
use crate::mouse::Mouse;
use crate::pit::Pit;
use crate::serial::SerialPort;
use crate::xms::XmsDriver;
use emu_core::cpu_8086::Memory8086;
use emu_core::dma_8237::{Dma8237, DmaTransfer};
use emu_core::fdc_82077::{Fdc82077, FdcHost, FloppyGeometry};
use emu_core::kbc_8042::Kbc8042;
use emu_core::logging::{log, LogCategory, LogLevel};
use emu_core::media::MediaChanges;
use emu_core::pic_8259::DualPic8259;
use emu_core::rtc_mc146818::{Mc146818, RtcDateTime};
use emu_core::serial_mouse::SerialMouseModel;
use emu_core::vga::Vga;
use std::cell::Cell;

/// Video adapter type for equipment configuration
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum VideoAdapterType {
    /// No video adapter
    None,
    /// Monochrome Display Adapter (MDA)
    Mda,
    /// Color Graphics Adapter (CGA)
    Cga,
    /// Enhanced Graphics Adapter (EGA)
    Ega,
    /// Video Graphics Array (VGA)
    Vga,
}

/// PC memory bus
pub struct PcBus {
    /// Main RAM (640KB)
    ram: Vec<u8>,
    /// Extended RAM (above 1MB) - for systems with >640KB total memory
    extended_ram: Vec<u8>,
    /// Video RAM (128KB)
    vram: Vec<u8>,
    /// ROM area (256KB) - includes BIOS
    rom: Vec<u8>,
    /// Loaded executable data (deprecated, kept for backward compatibility)
    executable: Option<Vec<u8>>,
    /// Keyboard controller
    pub keyboard: Keyboard,
    /// Floppy A disk image
    floppy_a: Option<Vec<u8>>,
    /// Floppy B disk image
    floppy_b: Option<Vec<u8>>,
    /// Diskette change line per floppy drive as seen by the INT 13h BIOS
    /// (set on insert/eject, cleared once AH=16h has reported it)
    floppy_changed: [bool; 2],
    /// Media written since mount/last save: [A:, B:, C:]
    media_changes: [MediaChanges; 3],
    /// Hard drive image
    hard_drive: Option<Vec<u8>>,
    /// CD-ROM drive image (ISO 9660)
    cdrom: Option<Vec<u8>>,
    /// Disk controller
    disk_controller: DiskController,
    /// Boot priority order
    boot_priority: BootPriority,
    /// Flag to track if boot sector has been loaded
    boot_sector_loaded: bool,
    /// BIOS drive number the boot sector was read from
    boot_drive: u8,
    /// Programmable Interval Timer (8253/8254)
    pub pit: Pit,
    /// PC speaker gate (bit 0 of port 0x61)
    speaker_gate: bool,
    /// Microsoft Mouse Driver
    pub mouse: Mouse,
    /// XMS (Extended Memory Specification) driver
    pub xms: XmsDriver,
    /// DPMI (DOS Protected Mode Interface) driver
    pub dpmi: DpmiDriver,
    /// Video adapter type for equipment configuration
    video_adapter_type: VideoAdapterType,
    /// Interrupt controllers (8259A master at 0x20, slave at 0xA0)
    pub pic: DualPic8259,
    /// Real-time clock and CMOS RAM (ports 0x70/0x71, IRQ 8)
    pub rtc: Mc146818,
    /// 8042 keyboard controller (ports 0x60/0x64, IRQ 1/12, A20, reset)
    pub kbc: Kbc8042,
    /// IBM VGA chip (used when the video adapter type is VGA): planar
    /// display memory at A0000-BFFFF and ports 3B4-3DA
    pub vga: Vga,
    /// Serial ports: COM1 (3F8, IRQ 4) and COM2 (2F8, IRQ 3), 16550A UARTs
    pub serial: [SerialPort; 2],
    /// DMA controllers: 8-bit channels 0-3 (ports 00-0F) and 16-bit
    /// channels 4-7 (ports C0-DF, word addresses)
    pub dma: [Dma8237; 2],
    /// DMA page registers (ports 80-8F)
    dma_page: [u8; 16],
    /// Floppy disk controller (ports 3F0-3F7, IRQ 6, DMA channel 2)
    pub fdc: Fdc82077,
    /// System control port A (0x92): bit 1 = fast A20
    port92: u8,
    /// CPU reset requested by the keyboard controller or port 0x92
    reset_request: bool,
    /// Sub-nanosecond remainder when converting CPU cycles to RTC time
    rtc_ns_remainder: u64,
    /// Emulated time since power-on in nanoseconds (drives the port 61h
    /// refresh toggle)
    elapsed_ns: u64,
    /// VGA status register state (Cell for interior mutability during io_read)
    /// Bit 0: Display enable (0 = display, 1 = retrace/blanking)
    /// Bit 3: Vertical retrace (0 = no retrace, 1 = vertical retrace)
    vga_status: Cell<u8>,
    /// Cycle counter for VGA status timing (Cell for interior mutability)
    vga_status_cycles: Cell<u64>,
    /// CRTC (CRT Controller) index register - selects which CRTC register to access
    crtc_index: Cell<u8>,
    /// CRTC data registers (25 registers total for VGA)
    /// Controls display timing, resolution, cursor position, and scrolling
    /// - Reg 0-5: Horizontal timing (total, display end, blank start/end, retrace)
    /// - Reg 6-7: Vertical total (9-bit value split across two registers)
    /// - Reg 8: Preset Row Scan (vertical fine scrolling)
    /// - Reg 9: Maximum Scan Line (character height - 1 in text mode)
    /// - Reg 10-11: Cursor Start/End (cursor shape, bits 0-4 = scanline, bit 5 = cursor off)
    /// - Reg 12-13: Start Address High/Low (video memory offset for display, enables scrolling)
    /// - Reg 14-15: Cursor Location High/Low (cursor position in video memory)
    /// - Reg 16-17: Vertical Retrace Start/End
    /// - Reg 18: Vertical Display End (9-bit value)
    /// - Reg 19: Offset (logical line width in words)
    /// - Reg 20: Underline Location
    /// - Reg 21-22: Vertical Blank Start/End
    /// - Reg 23: Mode Control (CRT mode bits)
    /// - Reg 24: Line Compare (split screen scanline)
    ///
    /// Reference: VGA CRTC Registers (IBM VGA Technical Reference Manual)
    crtc_data: [Cell<u8>; 25],
    /// Sequencer index register (selects which sequencer register to access)
    sequencer_index: Cell<u8>,
    /// Sequencer data registers (5 registers total)
    /// - Reg 0: Reset control (bit 0 = async reset, bit 1 = sync reset)
    /// - Reg 1: Clocking mode (bit 0 = 8/9 dot mode, bit 3 = half dot clock)
    /// - Reg 2: Map mask (bits 0-3 enable writing to memory planes 0-3)
    /// - Reg 3: Character map select (selects font in text mode)
    /// - Reg 4: Memory mode (bit 1 = extended memory, bit 2 = odd/even mode, bit 3 = chain 4)
    ///
    /// Reference: VGA Sequencer Registers (IBM VGA Technical Reference)
    sequencer_data: [Cell<u8>; 5],
    /// Graphics Controller index register
    graphics_index: Cell<u8>,
    /// Graphics Controller data registers (9 registers total)
    /// - Reg 0: Set/Reset (4 bits for planes 0-3, used when Reg 1 enables)
    /// - Reg 1: Enable Set/Reset (4 bits to enable set/reset per plane)
    /// - Reg 2: Color Compare (compared against read data when Reg 7 masks)
    /// - Reg 3: Data Rotate (bits 0-2 = rotate count, bits 3-4 = function select)
    /// - Reg 4: Read Map Select (selects which plane to read in read mode 0)
    /// - Reg 5: Graphics Mode (bits 0-1 = write mode, bits 2-3 = test, bits 5-6 = read mode)
    /// - Reg 6: Miscellaneous (bit 0 = graphics mode, bits 2-3 = memory map select)
    /// - Reg 7: Color Don't Care (4 bits to mask color compare per plane)
    /// - Reg 8: Bit Mask (8 bits to mask individual bits during write)
    ///
    /// Reference: VGA Graphics Controller Registers (IBM VGA Technical Reference)
    graphics_data: [Cell<u8>; 9],
    /// Attribute Controller index register (also used as data for some operations)
    attribute_index: Cell<u8>,
    /// Attribute Controller flip-flop state (false = index mode, true = data mode)
    attribute_flipflop: Cell<bool>,
    /// Attribute Controller data registers (21 registers total)
    /// - Reg 0-15: Palette registers (map color index to palette entry)
    /// - Reg 16: Mode Control (bit 0 = graphics, bit 3 = enable blink, bit 5 = pixel panning)
    /// - Reg 17: Overscan Color (border color in text modes)
    /// - Reg 18: Color Plane Enable (4 bits enable display of planes 0-3)
    /// - Reg 19: Horizontal Pixel Panning (smooth horizontal scrolling)
    /// - Reg 20: Color Select (selects upper color bits for 256-color mode)
    ///
    /// Reference: VGA Attribute Controller Registers (IBM VGA Technical Reference)
    attribute_data: [Cell<u8>; 21],
    /// DAC (Digital-to-Analog Converter) pixel mask
    /// All 8 bits set = all pixels visible; cleared bits mask corresponding palette entries
    dac_mask: Cell<u8>,
    /// DAC read index (current palette entry being read)
    dac_read_index: Cell<u8>,
    /// DAC write index (current palette entry being written)
    dac_write_index: Cell<u8>,
    /// DAC color data (3 bytes per color: R, G, B for 256 colors = 768 bytes)
    /// Each color component is 6 bits (0-63), stored in lower 6 bits of each byte
    dac_data: [Cell<u8>; 768],
    /// DAC state machine (0 = ready for red, 1 = ready for green, 2 = ready for blue)
    /// After writing blue, state resets to 0 and write index auto-increments
    dac_state: Cell<u8>,
    /// CGA Mode Control Register (port 0x3D8)
    cga_mode_control: Cell<u8>,
    /// CGA Color Select Register (port 0x3D9)
    cga_color_select: Cell<u8>,
}

impl PcBus {
    /// Create a new PC bus with default 640KB memory
    pub fn new() -> Self {
        Self::with_memory_kb(640)
    }

    /// Create a new PC bus with a specific memory size in KB
    ///
    /// The memory_kb parameter specifies total system memory:
    /// - If memory_kb <= 640: All memory is conventional (640KB max)
    /// - If memory_kb > 640: 640KB conventional + rest as extended memory
    ///
    /// Valid range: 256KB minimum, no maximum (extended memory can be very large)
    pub fn with_memory_kb(kb: u32) -> Self {
        // Conventional memory is clamped to 256-640KB range
        let conventional_kb = kb.clamp(256, 640);
        let ram_size = (conventional_kb as usize) * 1024;

        // Extended memory is any memory beyond 640KB
        // Real PCs have extended memory starting at 1MB, but we calculate it from the total
        let extended_kb = kb.saturating_sub(640);
        let extended_ram_size = (extended_kb as usize) * 1024;

        let mut pit = Pit::new();
        pit.reset(); // Initialize with default system timer

        // Initialize XMS with calculated extended memory
        let mut xms = XmsDriver::new(extended_kb);
        xms.install();
        xms.init_umbs(); // Initialize Upper Memory Blocks

        // Initialize DPMI driver
        let mut dpmi = DpmiDriver::new();
        dpmi.install();

        let ram = vec![0; ram_size];
        let extended_ram = vec![0; extended_ram_size]; // Initialize with 0x00 (was 0xFF - potential bug!)
        let vram = vec![0; 0x20000]; // 128KB
        let rom = vec![0; 0x40000]; // 256KB

        let mut bus = Self {
            ram,
            extended_ram,
            vram,
            rom,
            executable: None,
            keyboard: Keyboard::new(),
            floppy_a: None,
            floppy_b: None,
            floppy_changed: [false; 2],
            media_changes: Default::default(),
            hard_drive: None,
            cdrom: None,
            disk_controller: DiskController::new(),
            boot_priority: BootPriority::default(),
            boot_sector_loaded: false,
            boot_drive: 0,
            pit,
            speaker_gate: false,
            mouse: Mouse::new(),
            xms,
            dpmi,
            video_adapter_type: VideoAdapterType::Cga, // Default to CGA
            pic: DualPic8259::new(),
            rtc: Mc146818::new(RtcDateTime::now()),
            kbc: Kbc8042::new(),
            vga: Self::initial_vga(),
            serial: [SerialPort::new(0x3F8, 4), SerialPort::new(0x2F8, 3)],
            dma: [Dma8237::new(), Dma8237::new()],
            dma_page: [0; 16],
            fdc: Fdc82077::new(),
            port92: 0,
            reset_request: false,
            rtc_ns_remainder: 0,
            elapsed_ns: 0,
            vga_status: Cell::new(0x00), // Start with display active (not in retrace)
            vga_status_cycles: Cell::new(0),
            crtc_index: Cell::new(0),
            crtc_data: std::array::from_fn(|_| Cell::new(0)),
            sequencer_index: Cell::new(0),
            sequencer_data: std::array::from_fn(|_| Cell::new(0)),
            graphics_index: Cell::new(0),
            graphics_data: std::array::from_fn(|_| Cell::new(0)),
            attribute_index: Cell::new(0),
            attribute_flipflop: Cell::new(false),
            attribute_data: std::array::from_fn(|_| Cell::new(0)),
            dac_mask: Cell::new(0xFF), // All bits enabled by default
            dac_read_index: Cell::new(0),
            dac_write_index: Cell::new(0),
            dac_data: std::array::from_fn(|_| Cell::new(0)),
            dac_state: Cell::new(0),
            cga_mode_control: Cell::new(0),
            cga_color_select: Cell::new(0),
        };

        // Initialize Interrupt Vector Table (IVT) in low RAM
        // The IVT is at 0x0000:0x0000 and contains 256 interrupt vectors
        // Each vector is 4 bytes: offset (2 bytes) + segment (2 bytes)
        // For now, point all vectors to a simple IRET handler in BIOS
        // This prevents crashes when interrupts are triggered

        // Set INT 0 (divide error) to F000:0050 (BIOS IRET handler)
        // Note: x86 is little-endian, so low byte first
        bus.ram[0x0000] = 0x50; // offset low byte
        bus.ram[0x0001] = 0x00; // offset high byte
        bus.ram[0x0002] = 0x00; // segment low byte
        bus.ram[0x0003] = 0xF0; // segment high byte (F000)

        // A Microsoft serial mouse on COM1, as Windows 3.1 setup expects
        bus.serial[0].attach_mouse(SerialMouseModel::Microsoft);

        bus
    }

    /// Get the total system memory in KB (conventional + extended)
    pub fn memory_kb(&self) -> u32 {
        let conventional_kb = (self.ram.len() / 1024) as u32;
        let extended_kb = self.xms.total_extended_memory_kb();
        conventional_kb + extended_kb
    }

    /// Get the size of conventional memory in KB (max 640KB)
    pub fn conventional_memory_kb(&self) -> u32 {
        (self.ram.len() / 1024) as u32
    }

    /// Get the size of extended memory in KB (above 1MB)
    #[allow(dead_code)] // Public API for external use
    pub fn extended_memory_kb(&self) -> u32 {
        self.xms.total_extended_memory_kb()
    }

    /// Set the video adapter type for equipment configuration
    pub fn set_video_adapter_type(&mut self, adapter_type: VideoAdapterType) {
        self.video_adapter_type = adapter_type;
    }

    /// VGA in the BIOS default text mode (80x25, mode 03h)
    fn initial_vga() -> Vga {
        let mut vga = Vga::new();
        crate::vga_bios::set_mode(&mut vga, 0x03, true);
        vga
    }

    /// Whether the VGA chip decodes display memory and video ports
    // TODO: an EGA mode of the planar chip for the EGA adapter type
    pub fn vga_active(&self) -> bool {
        self.video_adapter_type == VideoAdapterType::Vga
    }

    /// Get the video adapter type
    pub fn video_adapter_type(&self) -> VideoAdapterType {
        self.video_adapter_type
    }

    /// Update VGA status register based on elapsed cycles
    ///
    /// This simulates the vertical retrace timing. At 60 Hz, a frame is ~16.67ms.
    /// Assuming 4.77 MHz (original PC), that's about 79,583 cycles per frame.
    /// We'll simulate vertical retrace for about 5% of the frame time.
    pub fn update_vga_status(&self, cycles: u64) {
        let current_cycles = self.vga_status_cycles.get() + cycles;
        self.vga_status_cycles.set(current_cycles);

        // Cycles per frame at various speeds (at 60 Hz):
        // 4.77 MHz (PC/XT): 79,583 cycles/frame
        // We'll use a generic approach: retrace happens for ~5% of frame
        // Frame period: ~80,000 cycles (approximate for 4.77 MHz)
        const CYCLES_PER_FRAME: u64 = 80000;
        const RETRACE_CYCLES: u64 = CYCLES_PER_FRAME / 20; // 5% of frame

        let frame_position = current_cycles % CYCLES_PER_FRAME;

        if frame_position < RETRACE_CYCLES {
            // In vertical retrace (bit 3 set, bit 0 set for blanking)
            self.vga_status.set(0x09); // Bits 0 and 3 set
        } else {
            // Not in retrace (bits clear for active display)
            self.vga_status.set(0x00);
        }
    }

    /// Get the number of floppy drives installed
    pub fn floppy_count(&self) -> u8 {
        let mut count = 0;
        if self.floppy_a.is_some() {
            count += 1;
        }
        if self.floppy_b.is_some() {
            count += 1;
        }
        count
    }

    /// Propagate device interrupt outputs to the PIC inputs
    pub fn update_irq_lines(&mut self) {
        self.pic.set_irq(1, self.kbc.irq1());
        self.pic.set_irq(8, self.rtc.irq());
        self.pic.set_irq(12, self.kbc.irq12());
        for port in &self.serial {
            self.pic.set_irq(port.irq, port.irq_line());
        }
        self.pic.set_irq(6, self.fdc.irq());
    }

    fn sync_a20_from_kbc(&mut self) {
        let enabled = self.kbc.a20();
        self.xms.set_a20_enabled(enabled);
        log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "A20 gate set to: {}",
                if enabled { "enabled" } else { "disabled" }
            )
        });
    }

    fn take_kbc_reset(&mut self) {
        if self.kbc.take_reset_request() {
            self.reset_request = true;
        }
    }

    /// Request a CPU reset (Ctrl+Alt+Del in the BIOS keyboard handler)
    pub fn request_reset(&mut self) {
        self.reset_request = true;
    }

    /// Take a pending CPU reset request (8042 pulse or port 0x92)
    pub fn take_reset_request(&mut self) -> bool {
        std::mem::take(&mut self.reset_request)
    }

    /// Advance the timer devices by `cycles` CPU cycles at `cpu_hz`.
    /// Raises IRQ 0 when PIT channel 0 fires.
    pub fn tick(&mut self, cycles: u32, cpu_hz: u64) {
        if self.pit.clock_at(cycles, cpu_hz) {
            self.pic.pulse_irq(0);
        }
        let total = cycles as u64 * 1_000_000_000 + self.rtc_ns_remainder;
        if let Some(ns) = total.checked_div(cpu_hz) {
            self.rtc_ns_remainder = total - ns * cpu_hz;
            self.elapsed_ns += ns;
            self.rtc.advance(ns);
            self.vga.advance(ns);
            self.kbc.advance(ns);
            for port in &mut self.serial {
                port.advance(ns);
            }
            if self.fdc.busy() {
                let mut fdc = std::mem::take(&mut self.fdc);
                fdc.advance(ns, self);
                self.fdc = fdc;
            }
        }
        self.kbc.refill();
        self.update_irq_lines();
    }

    /// Fill the CMOS configuration bytes the way an AT BIOS setup would
    pub fn init_cmos(&mut self) {
        let base_kb = (self.ram.len() / 1024).min(640) as u16;
        let ext_kb = (self.extended_ram.len() / 1024).min(0xFFFF) as u16;
        // 0x10: floppy types (high nibble A:, low nibble B:): 4 = 1.44MB
        self.rtc.poke(0x10, 0x44);
        // 0x12: hard disk types (F = see 0x19/0x1A)
        let hd = if self.hard_drive.is_some() {
            0xF0
        } else {
            0x00
        };
        self.rtc.poke(0x12, hd);
        self.rtc.poke(0x19, if hd != 0 { 47 } else { 0 });
        if let Some(img) = self.hard_drive.as_deref() {
            // User-defined drive type 47 parameters
            let (cyl, spt, heads) = crate::disk::disk_geometry(0x80, img);
            self.rtc.poke(0x1B, cyl as u8);
            self.rtc.poke(0x1C, (cyl >> 8) as u8);
            self.rtc.poke(0x1D, heads);
            self.rtc.poke(0x1E, 0xFF); // no write precompensation
            self.rtc.poke(0x1F, 0xFF);
            self.rtc.poke(0x20, if heads > 8 { 0x08 } else { 0x00 });
            self.rtc.poke(0x21, cyl as u8); // landing zone
            self.rtc.poke(0x22, (cyl >> 8) as u8);
            self.rtc.poke(0x23, spt);
        }
        // 0x14: equipment byte: 2 floppies present? bit0 = floppy installed,
        // bits 4-5 = primary display (00 = EGA/VGA), bits 6-7 = floppies - 1
        self.rtc.poke(0x14, 0x41);
        self.rtc.poke(0x15, base_kb as u8);
        self.rtc.poke(0x16, (base_kb >> 8) as u8);
        self.rtc.poke(0x17, ext_kb as u8);
        self.rtc.poke(0x18, (ext_kb >> 8) as u8);
        self.rtc.poke(0x30, ext_kb as u8);
        self.rtc.poke(0x31, (ext_kb >> 8) as u8);
        self.rtc.update_pc_checksum();
    }

    /// Check if a hard drive is installed
    #[allow(dead_code)] // Part of public API, may be used in the future
    pub fn has_hard_drive(&self) -> bool {
        self.hard_drive.is_some()
    }

    /// Reset the bus to initial state
    pub fn reset(&mut self) {
        // Clear RAM but preserve ROM and executable
        self.ram.fill(0);
        self.vram.fill(0);
        self.vga = Self::initial_vga();
        self.keyboard.clear();
        self.kbc.reset();
        self.pic.reset();
        for port in &mut self.serial {
            port.reset();
        }
        self.port92 = 0;
        self.reset_request = false;
        self.disk_controller.reset();
        self.pit.reset();
        self.speaker_gate = false;
        self.mouse = Mouse::new(); // Reset mouse state
                                   // XMS driver state is preserved across resets (like hardware)
        self.boot_sector_loaded = false;
        // Reset VGA status
        self.vga_status.set(0x00);
        self.vga_status_cycles.set(0);
        // Reset CRTC registers
        self.crtc_index.set(0);
        for reg in &self.crtc_data {
            reg.set(0);
        }
        // Reset Sequencer registers
        self.sequencer_index.set(0);
        for reg in &self.sequencer_data {
            reg.set(0);
        }
        // Reset Graphics Controller registers
        self.graphics_index.set(0);
        for reg in &self.graphics_data {
            reg.set(0);
        }
        // Reset Attribute Controller registers
        self.attribute_index.set(0);
        self.attribute_flipflop.set(false);
        for reg in &self.attribute_data {
            reg.set(0);
        }
        // Reset DAC registers
        self.dac_mask.set(0xFF);
        self.dac_read_index.set(0);
        self.dac_write_index.set(0);
        for reg in &self.dac_data {
            reg.set(0);
        }
        self.dac_state.set(0);
        // Reset CGA registers
        self.cga_mode_control.set(0);
        self.cga_color_select.set(0);
    }

    /// Set boot priority
    pub fn set_boot_priority(&mut self, priority: BootPriority) {
        self.boot_priority = priority;
    }

    /// Get boot priority
    pub fn boot_priority(&self) -> BootPriority {
        self.boot_priority
    }

    /// Read the boot sector of the first bootable drive (boot priority) to
    /// 0000:7C00, as INT 19h does on every boot. Returns the BIOS drive.
    pub fn bootstrap(&mut self) -> Option<u8> {
        self.boot_sector_loaded = false;
        if !self.load_boot_sector() {
            return None;
        }
        Some(self.boot_drive)
    }

    /// Load boot sector from the appropriate disk based on boot priority
    ///
    /// This method attempts to load the boot sector (sector 0, 512 bytes) from
    /// the configured boot disk to memory address 0x7C00. It verifies the boot
    /// signature (0xAA55) at the end of the sector.
    ///
    /// Returns: true if boot sector was loaded successfully, false otherwise
    pub fn load_boot_sector(&mut self) -> bool {
        // Prevent loading boot sector multiple times
        if self.boot_sector_loaded {
            return true;
        }

        // Determine which disk(s) to try based on boot priority
        let boot_devices: Vec<(u8, Option<&[u8]>)> = match self.boot_priority {
            BootPriority::FloppyFirst => vec![
                (0x00, self.floppy_a.as_deref()),
                (0x80, self.hard_drive.as_deref()),
            ],
            BootPriority::HardDriveFirst => vec![
                (0x80, self.hard_drive.as_deref()),
                (0x00, self.floppy_a.as_deref()),
            ],
            BootPriority::FloppyOnly => vec![(0x00, self.floppy_a.as_deref())],
            BootPriority::HardDriveOnly => vec![(0x80, self.hard_drive.as_deref())],
        };

        // Try each device in order
        for (drive, disk_image) in boot_devices {
            if let Some(image) = disk_image {
                // Check if disk image is large enough for boot sector
                if image.len() < 512 {
                    continue;
                }

                // Read boot sector (first 512 bytes)
                let boot_sector = &image[0..512];

                // Check for boot signature 0xAA55 at offset 510-511
                if boot_sector[510] != 0x55 || boot_sector[511] != 0xAA {
                    println!("Boot sector on drive 0x{:02X} has invalid signature", drive);
                    continue;
                }

                // Load boot sector to 0x0000:0x7C00 (physical address 0x7C00)
                self.ram[0x7C00..0x7C00 + 512].copy_from_slice(boot_sector);

                // Debug: Check boot sector signature and first few bytes
                eprintln!(
                    "Boot sector loaded: signature={:02X}{:02X}, OEM={}",
                    self.ram[0x7C00 + 510],
                    self.ram[0x7C00 + 511],
                    String::from_utf8_lossy(&self.ram[0x7C00 + 3..0x7C00 + 11])
                );

                self.boot_sector_loaded = true;
                self.boot_drive = drive;
                println!("Loaded boot sector from drive 0x{:02X}", drive);
                return true;
            }
        }

        println!("No bootable disk found");
        false
    }

    /// Load an executable at a specific address
    #[allow(dead_code)]
    pub fn load_executable(&mut self, data: Vec<u8>) {
        self.executable = Some(data);
    }

    /// Load BIOS ROM
    ///
    /// For non-empty input, any BIOS size up to 256 KB is accepted. If the input
    /// is larger than 256 KB, only the last 256 KB are used. The data is placed
    /// at the highest possible ROM offset so that the image is end-aligned in
    /// the ROM area, ensuring its last 16 bytes map to physical addresses
    /// 0xFFFF0..=0xFFFFF (where the CPU fetches the reset entry at 0xFFFF0).
    ///
    /// ROM bytes in the prefix region (below the loaded image) are filled with
    /// `0xFF` so that a previously-loaded larger image cannot leave stale bytes.
    ///
    /// If an empty slice is provided, this function leaves the existing ROM
    /// contents unchanged. At the system level, `PcSystem::mount("BIOS", …)`
    /// currently rejects empty BIOS images.
    pub fn load_bios(&mut self, data: &[u8]) {
        let rom_size = self.rom.len(); // 256KB = 0x40000
        let len = data.len().min(rom_size);
        // End-align: last byte of BIOS image maps to physical 0xFFFFF
        let dst_offset = rom_size - len;
        // Fill the prefix with 0xFF (unprogrammed ROM state) so a previously-loaded
        // larger BIOS cannot leave stale bytes in the region that the new image does
        // not cover.
        self.rom[..dst_offset].fill(0xFF);
        // Take the last `len` bytes of the supplied data (handles oversized images)
        let src_start = data.len() - len;
        self.rom[dst_offset..dst_offset + len].copy_from_slice(&data[src_start..]);
    }

    /// Get a reference to the executable data
    #[allow(dead_code)]
    pub fn executable(&self) -> Option<&[u8]> {
        self.executable.as_deref()
    }

    /// Get a reference to the video RAM (for rendering)
    pub fn vram(&self) -> &[u8] {
        &self.vram
    }

    /// Get a mutable reference to the video RAM (for BIOS initialization)
    pub fn vram_mut(&mut self) -> &mut [u8] {
        &mut self.vram
    }

    /// Read a byte from RAM at the given offset (for testing)
    #[cfg(test)]
    pub fn read_ram(&self, offset: usize) -> u8 {
        if offset < self.ram.len() {
            self.ram[offset]
        } else {
            0xFF
        }
    }

    /// Move the inserted media, their unsaved-change flags and the boot
    /// priority to `other` (used when the machine is rebuilt)
    pub fn move_media_to(&mut self, other: &mut PcBus) {
        other.floppy_a = self.floppy_a.take();
        other.floppy_b = self.floppy_b.take();
        other.hard_drive = self.hard_drive.take();
        other.cdrom = self.cdrom.take();
        other.media_changes = std::mem::take(&mut self.media_changes);
        other.boot_priority = self.boot_priority;
        for drive in 0..2u8 {
            if other.disk_image(drive).is_some() {
                other.fdc.media_changed(drive);
            }
        }
    }

    /// Mount floppy A disk image
    pub fn mount_floppy_a(&mut self, data: Vec<u8>) {
        self.floppy_a = Some(data);
        self.fdc.media_changed(0);
        self.floppy_changed[0] = true;
        self.media_changes[0].clear();
    }

    /// Unmount floppy A
    pub fn unmount_floppy_a(&mut self) {
        self.floppy_a = None;
        self.fdc.media_changed(0);
        self.floppy_changed[0] = true;
        self.media_changes[0].clear();
    }

    /// Get reference to floppy A
    pub fn floppy_a(&self) -> Option<&[u8]> {
        self.floppy_a.as_deref()
    }

    /// Mount floppy B disk image
    pub fn mount_floppy_b(&mut self, data: Vec<u8>) {
        self.floppy_b = Some(data);
        self.fdc.media_changed(1);
        self.floppy_changed[1] = true;
        self.media_changes[1].clear();
    }

    /// Unmount floppy B
    pub fn unmount_floppy_b(&mut self) {
        self.floppy_b = None;
        self.fdc.media_changed(1);
        self.floppy_changed[1] = true;
        self.media_changes[1].clear();
    }

    /// Get reference to floppy B
    pub fn floppy_b(&self) -> Option<&[u8]> {
        self.floppy_b.as_deref()
    }

    /// Mount hard drive image
    pub fn mount_hard_drive(&mut self, data: Vec<u8>) {
        self.hard_drive = Some(data);
        self.media_changes[2].clear();
    }

    /// Unmount hard drive
    pub fn unmount_hard_drive(&mut self) {
        self.hard_drive = None;
        self.media_changes[2].clear();
    }

    /// Get reference to hard drive
    /// Image behind a BIOS drive number (00h/01h floppies, 80h hard disk)
    pub fn disk_image(&self, drive: u8) -> Option<&[u8]> {
        match drive {
            0x00 => self.floppy_a(),
            0x01 => self.floppy_b(),
            0x80 => self.hard_drive(),
            _ => None,
        }
    }

    pub fn hard_drive(&self) -> Option<&[u8]> {
        self.hard_drive.as_deref()
    }

    /// Mount CD-ROM drive image (ISO 9660 format)
    pub fn mount_cdrom(&mut self, data: Vec<u8>) {
        self.cdrom = Some(data);
    }

    /// Unmount CD-ROM drive
    pub fn unmount_cdrom(&mut self) {
        self.cdrom = None;
    }

    /// Get reference to CD-ROM
    #[allow(dead_code)]
    pub fn cdrom(&self) -> Option<&[u8]> {
        self.cdrom.as_deref()
    }

    /// Check if CD-ROM is mounted
    pub fn has_cdrom(&self) -> bool {
        self.cdrom.is_some()
    }

    /// Get mutable reference to hard drive (for write operations)
    #[allow(dead_code)]
    pub fn hard_drive_mut(&mut self) -> Option<&mut Vec<u8>> {
        self.mark_media_changed(0x80, None);
        self.hard_drive.as_mut()
    }

    /// Get mutable reference to floppy A (for write operations)
    #[allow(dead_code)]
    pub fn floppy_a_mut(&mut self) -> Option<&mut Vec<u8>> {
        self.mark_media_changed(0x00, None);
        self.floppy_a.as_mut()
    }

    /// Get mutable reference to floppy B (for write operations)
    #[allow(dead_code)]
    pub fn floppy_b_mut(&mut self) -> Option<&mut Vec<u8>> {
        self.mark_media_changed(0x01, None);
        self.floppy_b.as_mut()
    }

    /// Get reference to disk controller
    #[allow(dead_code)]
    pub fn disk_controller(&self) -> &DiskController {
        &self.disk_controller
    }

    /// Get mutable reference to disk controller
    #[allow(dead_code)]
    pub fn disk_controller_mut(&mut self) -> &mut DiskController {
        &mut self.disk_controller
    }

    /// Check if the PC speaker gate is enabled
    ///
    /// The speaker gate is controlled by bit 0 of port 0x61.
    /// When the gate is enabled and PIT channel 2 is running,
    /// the speaker produces audio.
    pub fn speaker_gate_enabled(&self) -> bool {
        self.speaker_gate
    }

    /// Check if a floppy drive has a disk mounted
    /// Slot in `media_changes` for a BIOS drive number (0 = A:, 1 = B:, 0x80 = C:)
    fn media_slot(drive: u8) -> Option<usize> {
        match drive {
            0x00 => Some(0),
            0x01 => Some(1),
            0x80 => Some(2),
            _ => None,
        }
    }

    /// Bytes of the disk in `drive` were written; without a range any of them.
    fn mark_media_changed(&mut self, drive: u8, written: Option<std::ops::Range<usize>>) {
        if let Some(i) = Self::media_slot(drive) {
            match written {
                Some(range) => self.media_changes[i].mark(range),
                None => self.media_changes[i].mark_all(),
            }
        }
    }

    /// Image for a BIOS drive number if it has been written since mount/last save
    pub fn modified_disk_image(&self, drive: u8) -> Option<&[u8]> {
        let i = Self::media_slot(drive)?;
        self.disk_image(drive)
            .filter(|_| !self.media_changes[i].is_empty())
    }

    /// Parts of a BIOS drive's image written since mount or the last save
    pub fn modified_disk_ranges(&self, drive: u8) -> Option<Vec<std::ops::Range<usize>>> {
        let i = Self::media_slot(drive)?;
        let image = self.disk_image(drive)?;
        Some(self.media_changes[i].ranges(image.len()))
    }

    /// Mark a BIOS drive's image as saved
    pub fn mark_disk_saved(&mut self, drive: u8) {
        if let Some(i) = Self::media_slot(drive) {
            self.media_changes[i].clear();
        }
    }

    /// Report and clear the BIOS diskette change line for `drive` (0 = A:, 1 = B:).
    /// With no diskette inserted the line stays active, as on real hardware.
    pub fn take_floppy_changed(&mut self, drive: u8) -> bool {
        if drive > 1 {
            return false;
        }
        let present = self.has_floppy(drive);
        let flag = &mut self.floppy_changed[drive as usize];
        let changed = *flag || !present;
        if present {
            *flag = false;
        }
        changed
    }

    pub fn has_floppy(&self, drive: u8) -> bool {
        match drive {
            0 => self.floppy_a.is_some(),
            1 => self.floppy_b.is_some(),
            _ => false,
        }
    }

    /// Perform a disk read operation
    pub fn disk_read(&mut self, request: &crate::disk::DiskRequest, buffer: &mut [u8]) -> u8 {
        let disk_image = if request.drive < 0x80 {
            // Floppy drive (0x00-0x7F)
            if request.drive == 0x00 {
                self.floppy_a.as_deref()
            } else if request.drive == 0x01 {
                self.floppy_b.as_deref()
            } else {
                None
            }
        } else if request.drive >= 0xE0 {
            // CD-ROM drive (0xE0-0xFF)
            // Drive 0xE0 is the first CD-ROM drive
            if request.drive == 0xE0 {
                self.cdrom.as_deref()
            } else {
                None
            }
        } else {
            // Hard drive (0x80-0xDF)
            if request.drive == 0x80 {
                self.hard_drive.as_deref()
            } else {
                None
            }
        };

        self.disk_controller
            .read_sectors(request, buffer, disk_image)
    }

    /// Perform a disk write operation
    pub fn disk_write(&mut self, request: &crate::disk::DiskRequest, buffer: &[u8]) -> u8 {
        let disk_mut = if request.drive < 0x80 {
            // Floppy drive (0x00-0x7F)
            if request.drive == 0x00 {
                self.floppy_a.as_mut()
            } else if request.drive == 0x01 {
                self.floppy_b.as_mut()
            } else {
                None
            }
        } else if request.drive >= 0xE0 {
            // CD-ROM drive (0xE0-0xFF) - read-only, return error
            // CD-ROMs cannot be written to
            return 0x03; // Write protect error
        } else {
            // Hard drive (0x80-0xDF)
            if request.drive == 0x80 {
                self.hard_drive.as_mut()
            } else {
                None
            }
        };

        let status = self
            .disk_controller
            .write_sectors(request, buffer, disk_mut);
        if status == 0 {
            let written = self.disk_controller.last_write();
            self.mark_media_changed(request.drive, Some(written));
        }
        status
    }

    /// Perform a disk read operation using LBA
    pub fn disk_read_lba(&mut self, drive: u8, lba: u32, count: u8, buffer: &mut [u8]) -> u8 {
        let disk_image = if drive < 0x80 {
            // Floppy drive (0x00-0x7F)
            if drive == 0x00 {
                self.floppy_a.as_deref()
            } else if drive == 0x01 {
                self.floppy_b.as_deref()
            } else {
                None
            }
        } else if drive >= 0xE0 {
            // CD-ROM drive (0xE0-0xFF)
            if drive == 0xE0 {
                self.cdrom.as_deref()
            } else {
                None
            }
        } else {
            // Hard drive (0x80-0xDF)
            if drive == 0x80 {
                self.hard_drive.as_deref()
            } else {
                None
            }
        };

        self.disk_controller
            .read_sectors_lba(lba, count, buffer, disk_image)
    }

    /// Perform a disk write operation using LBA
    pub fn disk_write_lba(&mut self, drive: u8, lba: u32, count: u8, buffer: &[u8]) -> u8 {
        let disk_mut = if drive < 0x80 {
            // Floppy drive (0x00-0x7F)
            if drive == 0x00 {
                self.floppy_a.as_mut()
            } else if drive == 0x01 {
                self.floppy_b.as_mut()
            } else {
                None
            }
        } else if drive >= 0xE0 {
            // CD-ROM drive (0xE0-0xFF) - read-only, return error
            return 0x03; // Write protect error
        } else {
            // Hard drive (0x80-0xDF)
            if drive == 0x80 {
                self.hard_drive.as_mut()
            } else {
                None
            }
        };

        let status = self
            .disk_controller
            .write_sectors_lba(lba, count, buffer, disk_mut);
        if status == 0 {
            let written = self.disk_controller.last_write();
            self.mark_media_changed(drive, Some(written));
        }
        status
    }

    /// Read from an I/O port
    ///
    /// # I/O Port Map
    ///
    /// ## Timer/Speaker (Intel 8253/8254 PIT)
    /// - **0x40**: PIT Channel 0 (system timer, IRQ 0 at ~18.2 Hz)
    /// - **0x41**: PIT Channel 1 (DRAM refresh, legacy on modern systems)
    /// - **0x42**: PIT Channel 2 (PC speaker tone generation)
    /// - **0x43**: PIT Mode/Command register (write-only)
    /// - **0x61**: PC speaker control (bit 0 = gate, bit 1 = speaker enable)
    ///
    /// ## Keyboard Controller (Intel 8042)
    /// - **0x60**: Data port (keyboard scancodes, controller responses)
    /// - **0x64**: Status (read) / Command (write) register
    ///
    /// ## System Control
    /// - **0x92**: PS/2 system control port (bit 1 = A20 gate)
    ///
    /// ## VGA Registers
    /// - **0x3B4/0x3D4**: CRTC Index register (select register 0-24)
    /// - **0x3B5/0x3D5**: CRTC Data register (access selected register)
    /// - **0x3BA/0x3DA**: Input Status Register 1 (VGA status, vertical retrace)
    /// - **0x3C0**: Attribute Controller Index/Data (palette, mode control)
    /// - **0x3C1**: Attribute Controller Data Read
    /// - **0x3C2**: Input Status Register 0 (read) / Miscellaneous Output (write)
    /// - **0x3C4**: Sequencer Index register
    /// - **0x3C5**: Sequencer Data register
    /// - **0x3C6**: DAC Pixel Mask
    /// - **0x3C7**: DAC State Register (read)
    /// - **0x3C8**: DAC Write Index
    /// - **0x3C9**: DAC Data (RGB values)
    /// - **0x3CC**: Miscellaneous Output Register (read)
    /// - **0x3CE**: Graphics Controller Index
    /// - **0x3CF**: Graphics Controller Data
    /// - **0x3D8**: CGA Mode Control Register
    /// - **0x3D9**: CGA Color Select Register
    ///
    /// # References
    /// - Intel 8253/8254 Programmable Interval Timer Datasheet
    /// - Intel 8042 Keyboard Controller Datasheet
    /// - IBM VGA Technical Reference Manual
    /// - IBM PC/XT Technical Reference Manual
    pub fn io_read(&mut self, port: u16) -> u8 {
        if self.vga_active() && self.vga.handles_port(port) {
            return self.vga.io_read(port);
        }
        if let Some(i) = self.serial.iter().position(|s| s.handles_port(port)) {
            let v = self.serial[i].io_read(port);
            self.update_irq_lines();
            return v;
        }
        let value = match port {
            // DMA controllers and page registers
            0x00..=0x0F => self.dma[0].read(port as u8),
            0xC0..=0xDF => self.dma[1].read(((port - 0xC0) >> 1) as u8),
            0x80..=0x8F => self.dma_page[(port - 0x80) as usize],
            // Floppy disk controller
            0x3F0..=0x3F5 | 0x3F7 => {
                let v = self.fdc.read((port - 0x3F0) as u8);
                self.update_irq_lines();
                v
            }
            // PIT counters (latched/live count, honoring the access mode)
            0x40 => self.pit.read_channel(0),
            0x41 => self.pit.read_channel(1),
            0x42 => self.pit.read_channel(2),
            // PIT Mode/Command register
            0x43 => {
                // Write-only register
                0xFF
            }
            // Port B (speaker control, etc.)
            0x61 => {
                let mut value = 0x00;
                if self.speaker_gate {
                    value |= 0x01; // Speaker gate enabled
                }
                // Bit 4: DRAM refresh request toggle. On the AT, PIT
                // channel 1 (mode 2, count 18) requests a refresh every
                // 15.085 us and the bit flips on each one; BIOS and DOS
                // delay loops (e.g. IO.SYS) count these flips.
                if (self.elapsed_ns / 15_085) & 1 != 0 {
                    value |= 0x10;
                }
                // Bit 5: PIT channel 2 output
                if self.pit.speaker_output() {
                    value |= 0x20;
                }
                value
            }
            // Port 0x60 - Keyboard controller output buffer
            0x60 => {
                let v = self.kbc.read_data();
                self.update_irq_lines();
                v
            }
            // Port 0x64 - Keyboard controller status register
            0x64 => self.kbc.read_status(),
            // 8259A interrupt controllers
            0x20 | 0x21 | 0xA0 | 0xA1 => self.pic.io_read(port),
            // RTC / CMOS RAM
            0x70 => self.rtc.index(),
            0x71 => {
                let v = self.rtc.read_data();
                self.update_irq_lines();
                v
            }
            // Port 0x92 - System Control Port A (PS/2)
            // Bit 0: Alternate hot reset (0 = normal, 1 = reset)
            // Bit 1: A20 gate (0 = disabled, 1 = enabled)
            // Bits 2-3: Reserved
            // Bits 4-7: Manufacturer specific
            0x92 => {
                // Bit 1 reflects the effective A20 state
                (self.port92 & !0x03) | if self.xms.is_a20_enabled() { 0x02 } else { 0 }
            }
            // Port 0x03BA - MDA/EGA Input Status Register 1 (monochrome)
            // Port 0x03DA - CGA/VGA Input Status Register 1 (color)
            // Bit 0: Display enable (0 = display time, 1 = retrace/blanking)
            // Bit 3: Vertical retrace (0 = no retrace, 1 = vertical retrace active)
            // Reading this port resets the 3C0h index flip-flop to address mode
            0x03BA | 0x03DA => {
                // Return current VGA status and reset attribute controller flip-flop
                self.attribute_flipflop.set(false);
                self.vga_status.get()
            }
            // Port 0x3C0 - Attribute Controller Index/Data (write only, but allow reads for debugging)
            0x3C0 => self.attribute_index.get(),
            // Port 0x3C1 - Attribute Controller Data Read
            0x3C1 => {
                let index = self.attribute_index.get() as usize;
                if index < self.attribute_data.len() {
                    self.attribute_data[index].get()
                } else {
                    0xFF
                }
            }
            // Port 0x3C2 - Input Status Register 0 (read only)
            // Bit 4: Switch sense (0/1 based on adapter type)
            // Bit 5: Reserved
            // Bit 6: Reserved
            // Bit 7: CRT interrupt (0 = not pending, 1 = pending)
            // Most programs don't poll this, but return a reasonable value
            0x3C2 => {
                // Return 0x10 (bit 4 set) to indicate CGA/EGA mode
                // Bits 5-7 clear (no special conditions)
                0x10
            }
            // Port 0x3C4 - Sequencer Index Register
            0x3C4 => self.sequencer_index.get(),
            // Port 0x3C5 - Sequencer Data Register
            0x3C5 => {
                let index = self.sequencer_index.get() as usize;
                if index < self.sequencer_data.len() {
                    self.sequencer_data[index].get()
                } else {
                    0xFF
                }
            }
            // Port 0x3C6 - DAC Pixel Mask
            0x3C6 => self.dac_mask.get(),
            // Port 0x3C7 - DAC State Register (read only)
            // Bit 0-1: DAC state (0 = write mode, 3 = read mode)
            0x3C7 => {
                if self.dac_state.get() == 0 {
                    0x00 // Write mode
                } else {
                    0x03 // Read mode
                }
            }
            // Port 0x3C8 - DAC Write Index (write only, return current write index on read)
            0x3C8 => self.dac_write_index.get(),
            // Port 0x3C9 - DAC Data Register (read returns RGB data sequentially)
            0x3C9 => {
                let base_index = (self.dac_read_index.get() as usize) * 3;
                let state = self.dac_state.get() as usize;
                let data_index = base_index + state;

                let value = if data_index < self.dac_data.len() {
                    self.dac_data[data_index].get()
                } else {
                    0xFF
                };

                // Advance to next component (R -> G -> B)
                let next_state = (state + 1) % 3;
                self.dac_state.set(next_state as u8);

                // If we completed a color (back to R), advance to next color
                if next_state == 0 {
                    let next_index = self.dac_read_index.get().wrapping_add(1);
                    self.dac_read_index.set(next_index);
                }

                value
            }
            // Port 0x3CC - Miscellaneous Output Register (read only, write is at 0x3C2)
            0x3CC => {
                // Return typical VGA value: I/O address select, enable RAM, clock select
                0x23 // Bit 0: I/O select (color), Bit 1: enable RAM, Bit 5: page select
            }
            // Port 0x3CE - Graphics Controller Index Register
            0x3CE => self.graphics_index.get(),
            // Port 0x3CF - Graphics Controller Data Register
            0x3CF => {
                let index = self.graphics_index.get() as usize;
                if index < self.graphics_data.len() {
                    self.graphics_data[index].get()
                } else {
                    0xFF
                }
            }
            // Port 0x3D4/0x3B4 - CRTC Index Register (read returns current index)
            0x3D4 | 0x3B4 => self.crtc_index.get(),
            // Port 0x3D5/0x3B5 - CRTC Data Register (read returns data at current index)
            0x3D5 | 0x3B5 => {
                let index = self.crtc_index.get() as usize;
                if index < self.crtc_data.len() {
                    self.crtc_data[index].get()
                } else {
                    0xFF
                }
            }
            // Port 0x3D8 - CGA Mode Control Register
            0x3D8 => self.cga_mode_control.get(),
            // Port 0x3D9 - CGA Color Select Register
            0x3D9 => self.cga_color_select.get(),
            _ => 0xFF, // Default for unimplemented ports
        };

        // Log I/O reads for debugging
        log(LogCategory::Bus, LogLevel::Trace, || {
            format!("I/O read port 0x{:04X} = 0x{:02X}", port, value)
        });

        value
    }

    /// Write to an I/O port
    pub fn io_write(&mut self, port: u16, val: u8) {
        if self.vga_active() && self.vga.handles_port(port) {
            self.vga.io_write(port, val);
            return;
        }
        if let Some(i) = self.serial.iter().position(|s| s.handles_port(port)) {
            self.serial[i].io_write(port, val);
            self.update_irq_lines();
            return;
        }
        match port {
            // DMA controllers and page registers
            0x00..=0x0F => self.dma[0].write(port as u8, val),
            0xC0..=0xDF => self.dma[1].write(((port - 0xC0) >> 1) as u8, val),
            0x80..=0x8F => self.dma_page[(port - 0x80) as usize] = val,
            // Floppy disk controller
            0x3F0..=0x3F5 | 0x3F7 => {
                self.fdc.write((port - 0x3F0) as u8, val);
                self.update_irq_lines();
            }
            // PIT Channel 0 (system timer)
            0x40 => {
                self.pit.write_channel(0, val);
            }
            // PIT Channel 1 (DRAM refresh)
            0x41 => {
                self.pit.write_channel(1, val);
            }
            // PIT Channel 2 (PC speaker)
            0x42 => {
                self.pit.write_channel(2, val);
            }
            // PIT Mode/Command register
            0x43 => {
                self.pit.write_control(val);
            }
            // Port B (speaker control, keyboard acknowledge, etc.)
            0x61 => {
                self.speaker_gate = (val & 0x01) != 0;
                self.pit.set_speaker_gate(self.speaker_gate);
                // Bit 1: speaker data (directly drives speaker)
                // We'll use this in combination with PIT channel 2
            }
            // Port 0x60 - Keyboard controller data (keyboard command or
            // parameter of a controller command)
            0x60 => {
                self.kbc.set_a20(self.xms.is_a20_enabled());
                let a20_before = self.kbc.a20();
                self.kbc.write_data(val);
                if self.kbc.a20() != a20_before {
                    self.sync_a20_from_kbc();
                }
                self.take_kbc_reset();
                self.update_irq_lines();
            }
            // Port 0x64 - Keyboard controller command
            0x64 => {
                log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!("KB controller command: 0x{:02X}", val)
                });
                // Output port reads (D0h) must show the current A20 state
                self.kbc.set_a20(self.xms.is_a20_enabled());
                let a20_before = self.kbc.a20();
                self.kbc.write_command(val);
                if self.kbc.a20() != a20_before {
                    self.sync_a20_from_kbc();
                }
                self.take_kbc_reset();
                self.update_irq_lines();
            }
            // 8259A interrupt controllers
            0x20 | 0x21 | 0xA0 | 0xA1 => self.pic.io_write(port, val),
            // RTC / CMOS RAM (bit 7 of 0x70 is the NMI mask)
            0x70 => self.rtc.write_index(val),
            0x71 => {
                self.rtc.write_data(val);
                self.update_irq_lines();
            }
            // Port 0x92 - System Control Port A (PS/2)
            0x92 => {
                // Bit 0: fast reset (on a 0 -> 1 transition)
                if val & 0x01 != 0 && self.port92 & 0x01 == 0 {
                    self.reset_request = true;
                }
                self.port92 = val;
                // Bit 1: fast A20 gate
                self.xms.set_a20_enabled(val & 0x02 != 0);
            }
            // Port 0x3C0 - Attribute Controller Index/Data (flip-flop controlled)
            0x3C0 => {
                if !self.attribute_flipflop.get() {
                    // First write: set index
                    self.attribute_index.set(val & 0x1F); // Only low 5 bits are index
                    self.attribute_flipflop.set(true);
                } else {
                    // Second write: set data
                    let index = self.attribute_index.get() as usize;
                    if index < self.attribute_data.len() {
                        self.attribute_data[index].set(val);
                    }
                    self.attribute_flipflop.set(false);
                }
            }
            // Port 0x3C2 - Miscellaneous Output Register (write only)
            0x3C2 => {
                // Store for later reads via 0x3CC
                // This controls clock select, I/O address select, etc.
                // We don't need to implement the logic, just store it
            }
            // Port 0x3C4 - Sequencer Index Register
            0x3C4 => {
                self.sequencer_index.set(val);
            }
            // Port 0x3C5 - Sequencer Data Register
            0x3C5 => {
                let index = self.sequencer_index.get() as usize;
                if index < self.sequencer_data.len() {
                    self.sequencer_data[index].set(val);
                }
            }
            // Port 0x3C6 - DAC Pixel Mask
            0x3C6 => {
                self.dac_mask.set(val);
            }
            // Port 0x3C7 - DAC Read Index (write sets read mode and index)
            0x3C7 => {
                self.dac_read_index.set(val);
                self.dac_state.set(0); // Reset to read red component first
            }
            // Port 0x3C8 - DAC Write Index (write sets write mode and index)
            0x3C8 => {
                self.dac_write_index.set(val);
                self.dac_state.set(0); // Reset to write red component first
            }
            // Port 0x3C9 - DAC Data Register (write RGB data sequentially)
            0x3C9 => {
                let base_index = (self.dac_write_index.get() as usize) * 3;
                let state = self.dac_state.get() as usize;
                let data_index = base_index + state;

                if data_index < self.dac_data.len() {
                    self.dac_data[data_index].set(val);
                }

                // Advance to next component (R -> G -> B)
                let next_state = (state + 1) % 3;
                self.dac_state.set(next_state as u8);

                // If we completed a color (back to R), advance to next color
                if next_state == 0 {
                    let next_index = self.dac_write_index.get().wrapping_add(1);
                    self.dac_write_index.set(next_index);
                }
            }
            // Port 0x3CE - Graphics Controller Index Register
            0x3CE => {
                self.graphics_index.set(val);
            }
            // Port 0x3CF - Graphics Controller Data Register
            0x3CF => {
                let index = self.graphics_index.get() as usize;
                if index < self.graphics_data.len() {
                    self.graphics_data[index].set(val);
                }
            }
            // Port 0x3D4/0x3B4 - CRTC Index Register (selects which CRTC register)
            0x3D4 | 0x3B4 => {
                self.crtc_index.set(val);
            }
            // Port 0x3D5/0x3B5 - CRTC Data Register (writes to selected register)
            0x3D5 | 0x3B5 => {
                let index = self.crtc_index.get() as usize;
                if index < self.crtc_data.len() {
                    self.crtc_data[index].set(val);
                }
            }
            // Port 0x3D8 - CGA Mode Control Register
            0x3D8 => {
                self.cga_mode_control.set(val);
            }
            // Port 0x3D9 - CGA Color Select Register
            0x3D9 => {
                self.cga_color_select.set(val);
            }
            _ => {} // Ignore writes to unimplemented ports
        }
    }
}

impl Default for PcBus {
    fn default() -> Self {
        Self::new()
    }
}

impl Memory8086 for PcBus {
    fn io_read(&mut self, port: u16) -> u8 {
        PcBus::io_read(self, port)
    }

    fn io_write(&mut self, port: u16, val: u8) {
        PcBus::io_write(self, port, val)
    }

    fn read(&self, addr: u32) -> u8 {
        // Apply A20 gate masking if A20 is disabled
        // When A20 is disabled, bit 20 of address is forced to 0
        // This causes addresses 0x100000-0x10FFFF to wrap to 0x000000-0x00FFFF
        let effective_addr = if !self.xms.is_a20_enabled() {
            addr & !0x100000 // Mask off bit 20 when A20 disabled
        } else {
            addr
        };

        match effective_addr {
            // Conventional memory (640KB)
            0x00000..=0x9FFFF => {
                let offset = effective_addr as usize;
                if offset < self.ram.len() {
                    self.ram[offset]
                } else {
                    0xFF
                }
            }
            // Video memory (128KB)
            0xA0000..=0xBFFFF if self.vga_active() => {
                self.vga.mem_read(effective_addr).unwrap_or(0xFF)
            }
            0xA0000..=0xBFFFF => {
                let offset = (effective_addr - 0xA0000) as usize;
                if offset < self.vram.len() {
                    self.vram[offset]
                } else {
                    0xFF
                }
            }
            // ROM area (256KB) - includes BIOS
            0xC0000..=0xFFFFF => {
                let offset = (effective_addr - 0xC0000) as usize;
                if offset < self.rom.len() {
                    self.rom[offset]
                } else {
                    0xFF
                }
            }
            // Extended memory (starts at 1MB = 0x100000)
            0x100000..=0xFFFFFFFF => {
                let offset = (effective_addr - 0x100000) as usize;
                if offset < self.extended_ram.len() {
                    self.extended_ram[offset]
                } else {
                    // Beyond allocated extended memory, wrap to low memory
                    let wrapped = effective_addr & 0xFFFFF;
                    self.read(wrapped)
                }
            }
        }
    }

    fn write(&mut self, addr: u32, val: u8) {
        // Apply A20 gate masking if A20 is disabled
        let effective_addr = if !self.xms.is_a20_enabled() {
            addr & !0x100000 // Mask off bit 20 when A20 disabled
        } else {
            addr
        };

        match effective_addr {
            // Conventional memory (640KB) - writable
            0x00000..=0x9FFFF => {
                let offset = effective_addr as usize;
                if offset < self.ram.len() {
                    self.ram[offset] = val;
                } else {
                    // Debug: log when write is out of bounds
                    log(LogCategory::Bus, LogLevel::Debug, || {
                        format!(
                            "!!! RAM write out of bounds: addr=0x{:08X}, offset={}, ram.len()={}",
                            addr,
                            offset,
                            self.ram.len()
                        )
                    });
                }
            }
            // Video memory (128KB) - writable
            0xA0000..=0xBFFFF => {
                if self.vga_active() {
                    self.vga.mem_write(effective_addr, val);
                }
                // The flat buffer mirrors CPU writes for the CGA/EGA
                // adapters and for tools that read text from B8000
                let offset = (effective_addr - 0xA0000) as usize;
                if offset < self.vram.len() {
                    self.vram[offset] = val;
                }
            }
            // ROM area - read-only, writes are ignored
            0xC0000..=0xFFFFF => {
                // ROM writes are ignored
            }
            // Extended memory (starts at 1MB = 0x100000)
            0x100000..=0xFFFFFFFF => {
                let offset = (effective_addr - 0x100000) as usize;
                if offset < self.extended_ram.len() {
                    self.extended_ram[offset] = val;
                } else {
                    // Beyond allocated extended memory, wrap to low memory
                    let wrapped = effective_addr & 0xFFFFF;
                    self.write(wrapped, val);
                }
            }
        }
    }
}

/// Physical geometry of a floppy medium from its image size
fn floppy_media_geometry(len: usize) -> FloppyGeometry {
    let (cylinders, sectors) = match len {
        163_840 => (40, 8),
        184_320 => (40, 9),
        327_680 => (40, 8),
        368_640 => (40, 9),
        737_280 => (80, 9),
        1_228_800 => (80, 15),
        2_949_120 => (80, 36),
        _ => (80, 18),
    };
    let heads = if matches!(len, 163_840 | 184_320) {
        1
    } else {
        2
    };
    FloppyGeometry {
        cylinders,
        heads,
        sectors,
    }
}

impl PcBus {
    fn floppy_image(&mut self, drive: u8) -> Option<&mut Vec<u8>> {
        match drive {
            0 => self.floppy_a.as_mut(),
            1 => self.floppy_b.as_mut(),
            _ => None,
        }
    }

    fn floppy_offset(&self, drive: u8, c: u8, h: u8, s: u8) -> Option<usize> {
        let img = match drive {
            0 => self.floppy_a.as_ref()?,
            1 => self.floppy_b.as_ref()?,
            _ => return None,
        };
        let g = floppy_media_geometry(img.len());
        if c >= g.cylinders || h >= g.heads || s == 0 || s > g.sectors {
            return None;
        }
        let lba =
            (c as usize * g.heads as usize + h as usize) * g.sectors as usize + s as usize - 1;
        let off = lba * 512;
        (off + 512 <= img.len()).then_some(off)
    }

    /// Physical address of a DMA cycle on `channel` (0-7)
    fn dma_physical(&self, channel: usize, addr: u16) -> u32 {
        const PAGE_PORT: [usize; 8] = [0x7, 0x3, 0x1, 0x2, 0xF, 0xB, 0x9, 0xA];
        let page = self.dma_page[PAGE_PORT[channel]] as u32;
        if channel < 4 {
            page << 16 | addr as u32
        } else {
            (page & 0xFE) << 16 | (addr as u32) << 1
        }
    }
}

impl FdcHost for PcBus {
    fn geometry(&self, drive: u8) -> Option<FloppyGeometry> {
        let img = match drive {
            0 => self.floppy_a.as_ref()?,
            1 => self.floppy_b.as_ref()?,
            _ => return None,
        };
        Some(floppy_media_geometry(img.len()))
    }

    fn read_sector(&mut self, drive: u8, c: u8, h: u8, s: u8, buf: &mut [u8]) -> bool {
        let Some(off) = self.floppy_offset(drive, c, h, s) else {
            return false;
        };
        let img = self.floppy_image(drive).unwrap();
        buf.copy_from_slice(&img[off..off + 512]);
        true
    }

    fn write_sector(&mut self, drive: u8, c: u8, h: u8, s: u8, data: &[u8]) -> bool {
        let Some(off) = self.floppy_offset(drive, c, h, s) else {
            return false;
        };
        let img = self.floppy_image(drive).unwrap();
        img[off..off + 512].copy_from_slice(data);
        self.mark_media_changed(drive, Some(off..off + 512));
        true
    }

    fn dma_transfer(&mut self, buf: &mut [u8], to_memory: bool) -> Option<(usize, bool)> {
        // The floppy controller uses 8-bit channel 2
        if !self.dma[0].channel_ready(2) {
            return None;
        }
        let kind = self.dma[0].transfer_type(2);
        let mut moved = 0;
        let mut tc = false;
        for b in buf.iter_mut() {
            let Some((addr, last)) = self.dma[0].next_address(2) else {
                break;
            };
            let phys = self.dma_physical(2, addr);
            match (kind, to_memory) {
                (DmaTransfer::Write, true) => Memory8086::write(self, phys, *b),
                (DmaTransfer::Read, false) => *b = Memory8086::read(self, phys),
                _ => {}
            }
            moved += 1;
            if last {
                tc = true;
                break;
            }
        }
        Some((moved, tc))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Floppy controller + DMA channel 2 read a sector into memory and
    /// raise IRQ 6, the way a protected-mode driver uses them
    #[test]
    fn fdc_reads_sector_over_dma_channel_2() {
        let mut bus = PcBus::new();
        let mut img = vec![0u8; 1_474_560];
        // C0 H1 S3 = LBA 20
        img[20 * 512..21 * 512].fill(0x5A);
        bus.mount_floppy_a(img);
        bus.pic.init_pc_at(0x00, 0x00);
        // Reset the controller, motor A on, DMA/IRQ gate
        bus.io_write(0x3F2, 0x00);
        bus.io_write(0x3F2, 0x1C);
        for _ in 0..4 {
            bus.io_write(0x3F5, 0x08);
            bus.io_read(0x3F5);
            bus.io_read(0x3F5);
        }
        // DMA channel 2: write to memory, 512 bytes at 0x12000
        bus.io_write(0x0A, 0x06);
        bus.io_write(0x0C, 0);
        bus.io_write(0x0B, 0x46);
        bus.io_write(0x04, 0x00);
        bus.io_write(0x04, 0x20);
        bus.io_write(0x81, 0x01);
        bus.io_write(0x05, 0xFF);
        bus.io_write(0x05, 0x01);
        bus.io_write(0x0A, 0x02);
        // READ DATA C0 H1 S3
        for b in [0xE6, 0x04, 0, 1, 3, 2, 18, 0x1B, 0xFF] {
            bus.io_write(0x3F5, b);
        }
        for _ in 0..50 {
            bus.tick(10_000, 10_000_000);
        }
        assert_ne!(bus.pic.master.irr() & 0x40, 0, "IRQ 6 raised");
        assert_eq!(Memory8086::read(&bus, 0x12000), 0x5A);
        assert_eq!(Memory8086::read(&bus, 0x121FF), 0x5A);
        let st0 = bus.io_read(0x3F5);
        assert_eq!(st0 & 0xC0, 0, "normal termination");
        assert_eq!(
            bus.io_read(0x08) & 0x04,
            0x04,
            "DMA channel 2 terminal count"
        );
    }

    #[test]
    fn test_port61_refresh_bit_toggles() {
        // BIOS/IO.SYS delay loops wait for port 61h bit 4 to change
        let mut bus = PcBus::new();
        let first = bus.io_read(0x61) & 0x10;
        bus.tick(16, 1_000_000); // 16 us > one 15.085 us refresh period
        let second = bus.io_read(0x61) & 0x10;
        assert_ne!(first, second);
    }

    #[test]
    fn test_bus_creation() {
        let bus = PcBus::new();
        assert_eq!(bus.ram.len(), 0xA0000);
        assert_eq!(bus.vram.len(), 0x20000);
        assert_eq!(bus.rom.len(), 0x40000);
    }

    #[test]
    fn test_ram_initialized_to_zero() {
        let bus = PcBus::new();

        // Test specific addresses mentioned in Windows 95 boot bug
        assert_eq!(bus.read(0x7BFA), 0x00, "Address 0x7BFA should be zero");
        assert_eq!(bus.read(0x7BFB), 0x00, "Address 0x7BFB should be zero");
        assert_eq!(bus.read(0x7BFC), 0x00, "Address 0x7BFC should be zero");
        assert_eq!(bus.read(0x7BFD), 0x00, "Address 0x7BFD should be zero");

        // Test a sample of RAM locations to ensure they're all zero
        // Skip IVT area (0x0000-0x03FF) which is initialized by the bus constructor
        // Test at 64KB intervals for efficiency (vec![0; n] should initialize all memory
        // uniformly, so sampling is sufficient to detect initialization bugs)
        for addr in (0x0400..0xA0000).step_by(0x10000) {
            assert_eq!(
                bus.read(addr),
                0x00,
                "Address 0x{:05X} should be zero",
                addr
            );
        }

        // Test key addresses in the stack area before boot sector
        // Test first, middle, and last addresses, plus some strategic points
        let stack_test_addrs = [
            0x7000, 0x7001, 0x7100, 0x7200, 0x7400, 0x7800, 0x7BF0, 0x7BF8, 0x7BFC, 0x7BFE, 0x7BFF,
        ];
        for &addr in &stack_test_addrs {
            assert_eq!(
                bus.read(addr),
                0x00,
                "Stack area address 0x{:04X} should be zero",
                addr
            );
        }
    }

    #[test]
    fn test_ram_read_write() {
        let mut bus = PcBus::new();

        // Write to RAM
        bus.write(0x1000, 0x42);
        assert_eq!(bus.read(0x1000), 0x42);

        // Write to high RAM
        bus.write(0x9FFFF, 0xAB);
        assert_eq!(bus.read(0x9FFFF), 0xAB);
    }

    #[test]
    fn test_vram_read_write() {
        let mut bus = PcBus::new();

        // Write to video RAM
        bus.write(0xA0000, 0x55);
        assert_eq!(bus.read(0xA0000), 0x55);

        bus.write(0xBFFFF, 0xAA);
        assert_eq!(bus.read(0xBFFFF), 0xAA);
    }

    #[test]
    fn test_rom_read_only() {
        let mut bus = PcBus::new();

        // Load some data into ROM
        bus.rom[0] = 0x12;
        assert_eq!(bus.read(0xC0000), 0x12);

        // Try to write to ROM (should be ignored)
        bus.write(0xC0000, 0xFF);
        assert_eq!(bus.read(0xC0000), 0x12); // Should still be 0x12
    }

    #[test]
    fn test_bios_loading() {
        let mut bus = PcBus::new();

        // A 5-byte BIOS stub: end-aligned, last byte at 0xFFFFF
        let bios = vec![0xEA, 0x5B, 0xE0, 0x00, 0xF0]; // Simple BIOS stub
        bus.load_bios(&bios);

        // BIOS is end-aligned: last byte lands at 0xFFFFF
        let start = 0x100000 - bios.len();
        assert_eq!(bus.read(start as u32), 0xEA);
        assert_eq!(bus.read((start + 1) as u32), 0x5B);
    }

    #[test]
    fn test_bios_loading_64kb() {
        let mut bus = PcBus::new();

        // A 64KB BIOS: should occupy F0000-FFFFF (same as before)
        let mut bios = vec![0u8; 0x10000];
        bios[0] = 0xAB; // first byte at F0000
        bios[0xFFF0] = 0xEA; // entry point at FFFF0
        bus.load_bios(&bios);

        assert_eq!(bus.read(0xF0000), 0xAB);
        assert_eq!(bus.read(0xFFFF0), 0xEA);
    }

    #[test]
    fn test_address_wrapping() {
        let mut bus = PcBus::new();

        // Write beyond 1MB should wrap
        bus.write(0x100000, 0x99);
        assert_eq!(bus.read(0x00000), 0x99);
    }

    #[test]
    fn test_reset() {
        let mut bus = PcBus::new();

        bus.write(0x1000, 0x42);
        bus.reset();
        assert_eq!(bus.read(0x1000), 0x00);
    }

    #[test]
    fn test_executable_loading() {
        let mut bus = PcBus::new();

        let exe = vec![0x4D, 0x5A]; // MZ header
        bus.load_executable(exe.clone());

        assert!(bus.executable().is_some());
        assert_eq!(bus.executable().unwrap(), &exe);
    }

    #[test]
    fn test_floppy_mount_unmount() {
        let mut bus = PcBus::new();

        assert!(bus.floppy_a().is_none());

        let floppy = vec![0xF6; 1440 * 1024]; // 1.44MB floppy
        bus.mount_floppy_a(floppy.clone());

        assert!(bus.floppy_a().is_some());
        assert_eq!(bus.floppy_a().unwrap().len(), 1440 * 1024);

        bus.unmount_floppy_a();
        assert!(bus.floppy_a().is_none());
    }

    #[test]
    fn test_hard_drive_mount() {
        let mut bus = PcBus::new();

        assert!(bus.hard_drive().is_none());

        let hd = vec![0; 10 * 1024 * 1024]; // 10MB hard drive
        bus.mount_hard_drive(hd.clone());

        assert!(bus.hard_drive().is_some());
        assert_eq!(bus.hard_drive().unwrap().len(), 10 * 1024 * 1024);
    }

    #[test]
    fn test_vga_status_register() {
        let mut bus = PcBus::new();

        // Initial state should be 0x00 (not in retrace)
        assert_eq!(bus.io_read(0x03DA), 0x00);

        // Simulate ~2000 cycles (should be in retrace - first 4000 cycles)
        bus.update_vga_status(2000);
        assert_eq!(bus.io_read(0x03DA), 0x09); // Bits 0 and 3 set (in retrace)

        // Simulate more cycles to exit retrace period
        // Frame is ~80,000 cycles, retrace is first 4,000 cycles
        bus.update_vga_status(3000); // Total: 5000 cycles (past retrace)
        assert_eq!(bus.io_read(0x03DA), 0x00); // Back to display time

        // Continue well into display time
        bus.update_vga_status(10000); // Total: 15000 cycles
        assert_eq!(bus.io_read(0x03DA), 0x00); // Still in display

        // Test MDA port (0x03BA) - should behave identically
        let mut bus2 = PcBus::new();
        bus2.update_vga_status(2000);
        assert_eq!(bus2.io_read(0x03BA), 0x09); // In retrace
    }

    #[test]
    fn test_vga_status_wraps_around() {
        let mut bus = PcBus::new();

        // Simulate a full frame and then some
        bus.update_vga_status(80000); // One full frame
        assert_eq!(bus.io_read(0x03DA), 0x09); // Should wrap to retrace again

        // Advance past retrace in the new frame
        bus.update_vga_status(5000);
        assert_eq!(bus.io_read(0x03DA), 0x00); // Back to display
    }

    #[test]
    fn test_crtc_registers() {
        let mut bus = PcBus::new();

        // Test CGA CRTC ports (0x3D4/0x3D5)
        // Write index
        bus.io_write(0x3D4, 0x0E); // Cursor Location High register
        assert_eq!(bus.io_read(0x3D4), 0x0E); // Read back index

        // Write data
        bus.io_write(0x3D5, 0x12);
        assert_eq!(bus.io_read(0x3D5), 0x12); // Read back data

        // Write different index and data
        bus.io_write(0x3D4, 0x0F); // Cursor Location Low register
        bus.io_write(0x3D5, 0x34);
        assert_eq!(bus.io_read(0x3D5), 0x34);

        // Verify previous register is unchanged
        bus.io_write(0x3D4, 0x0E);
        assert_eq!(bus.io_read(0x3D5), 0x12); // Still has old value

        // Test MDA CRTC ports (0x3B4/0x3B5) - should work identically
        bus.io_write(0x3B4, 0x0A); // Cursor Start register
        bus.io_write(0x3B5, 0x56);
        assert_eq!(bus.io_read(0x3B5), 0x56);
    }

    #[test]
    fn test_input_status_register_0() {
        let mut bus = PcBus::new();

        // Port 0x3C2 should return 0x10 (bit 4 set for CGA/EGA mode)
        assert_eq!(bus.io_read(0x3C2), 0x10);
    }

    #[test]
    fn test_sequencer_registers() {
        let mut bus = PcBus::new();

        // Write index
        bus.io_write(0x3C4, 0x02); // Map Mask register
        assert_eq!(bus.io_read(0x3C4), 0x02);

        // Write data
        bus.io_write(0x3C5, 0x0F);
        assert_eq!(bus.io_read(0x3C5), 0x0F);

        // Write different register
        bus.io_write(0x3C4, 0x04); // Memory Mode register
        bus.io_write(0x3C5, 0x06);
        assert_eq!(bus.io_read(0x3C5), 0x06);

        // Verify previous register unchanged
        bus.io_write(0x3C4, 0x02);
        assert_eq!(bus.io_read(0x3C5), 0x0F);
    }

    #[test]
    fn test_graphics_controller_registers() {
        let mut bus = PcBus::new();

        // Write index
        bus.io_write(0x3CE, 0x05); // Graphics Mode register
        assert_eq!(bus.io_read(0x3CE), 0x05);

        // Write data
        bus.io_write(0x3CF, 0x40);
        assert_eq!(bus.io_read(0x3CF), 0x40);

        // Write different register
        bus.io_write(0x3CE, 0x08); // Bit Mask register
        bus.io_write(0x3CF, 0xFF);
        assert_eq!(bus.io_read(0x3CF), 0xFF);
    }

    #[test]
    fn test_attribute_controller_registers() {
        let mut bus = PcBus::new();

        // Reset flip-flop by reading status register
        bus.io_read(0x03DA);

        // Write index (first write after flip-flop reset)
        bus.io_write(0x3C0, 0x00); // Palette register 0
                                   // Write data (second write)
        bus.io_write(0x3C0, 0x3F);

        // Read back via 0x3C1
        assert_eq!(bus.io_read(0x3C1), 0x3F);

        // Reset flip-flop again
        bus.io_read(0x03DA);
        assert!(!bus.attribute_flipflop.get());

        // Write another register
        bus.io_write(0x3C0, 0x10); // Mode Control register
        bus.io_write(0x3C0, 0x01);
        assert_eq!(bus.attribute_data[0x10].get(), 0x01);
    }

    #[test]
    fn test_dac_registers() {
        let mut bus = PcBus::new();

        // Test pixel mask
        bus.io_write(0x3C6, 0xAA);
        assert_eq!(bus.io_read(0x3C6), 0xAA);

        // Test DAC write sequence (write RGB for color index 0)
        bus.io_write(0x3C8, 0x00); // Set write index to 0
        bus.io_write(0x3C9, 0x3F); // Red
        bus.io_write(0x3C9, 0x20); // Green
        bus.io_write(0x3C9, 0x10); // Blue

        // Read back via DAC read
        bus.io_write(0x3C7, 0x00); // Set read index to 0
        assert_eq!(bus.io_read(0x3C9), 0x3F); // Red
        assert_eq!(bus.io_read(0x3C9), 0x20); // Green
        assert_eq!(bus.io_read(0x3C9), 0x10); // Blue

        // Verify auto-increment to next color
        assert_eq!(bus.dac_read_index.get(), 0x01);
    }

    #[test]
    fn test_cga_mode_registers() {
        let mut bus = PcBus::new();

        // Test CGA Mode Control Register
        bus.io_write(0x3D8, 0x29); // Typical text mode value
        assert_eq!(bus.io_read(0x3D8), 0x29);

        // Test CGA Color Select Register
        bus.io_write(0x3D9, 0x30); // Background/foreground color
        assert_eq!(bus.io_read(0x3D9), 0x30);
    }

    #[test]
    fn test_vga_status_resets_attribute_flipflop() {
        let mut bus = PcBus::new();

        // Set flip-flop to data mode
        bus.attribute_flipflop.set(true);

        // Reading VGA status should reset it
        bus.io_read(0x03DA);
        assert!(!bus.attribute_flipflop.get());

        // Test with MDA port too
        bus.attribute_flipflop.set(true);
        bus.io_read(0x03BA);
        assert!(!bus.attribute_flipflop.get());
    }
}

//! PC CPU wrapper
//!
//! This module wraps the core 8086 CPU with PC-specific initialization and state.

use crate::bus::PcBus;
use emu_core::cpu_8086::{Cpu8086, CpuModel, Memory8086};
use emu_core::logging::{log, LogCategory, LogConfig, LogLevel};

/// BIOS video interrupt (INT 10h) - excluded from interrupt logging to reduce noise
#[allow(dead_code)]
const VIDEO_INTERRUPT: u8 = 0x10;

/// DOS error code: invalid file handle
const DOS_ERROR_INVALID_HANDLE: u16 = 0x0006;

/// BIOS Data Area: Hard drive count at 0x0040:0x0075
const BDA_HARD_DRIVE_COUNT: u32 = 0x475;

/// Interrupt handler priority behavior
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum InterruptPriority {
    /// Hardware/BIOS interrupt - always use emulated handler, cannot be overridden
    /// These are CPU exceptions and hardware IRQs that must be handled by the emulator
    Hardware,

    /// BIOS service - always use emulated handler, cannot be overridden
    /// These are BIOS services that must be handled by the emulator for proper operation
    Bios,

    /// OS service - check for OS handler first, use emulated fallback if not present
    /// These are typically DOS/Windows services with minimal BIOS fallback
    Os,
}

/// Determine the interrupt priority behavior based on interrupt number
fn get_interrupt_priority(int_num: u8) -> InterruptPriority {
    match int_num {
        // CPU Exceptions (INT 00h-07h) - Always hardware first
        // These are CPU-generated exceptions that cannot be overridden by DOS
        0x00..=0x07 => InterruptPriority::Hardware,

        // Hardware IRQs (INT 08h-0Fh) - Always hardware first
        // IRQ0-7: Timer, keyboard, cascade, serial, parallel, floppy
        // These must be handled by the emulator to maintain hardware state
        0x08..=0x0F => InterruptPriority::Hardware,

        // BIOS Services (INT 10h-1Fh) - BIOS first
        // Core BIOS services: video, equipment, memory, disk, keyboard, etc.
        // DOS can override some of these (e.g., INT 1Ah for timekeeping)
        0x10..=0x1F => InterruptPriority::Bios,

        // DOS/OS Services (INT 20h-2Fh) - OS first
        // INT 20h: Program terminate
        // INT 21h: DOS API
        // INT 22h-24h: DOS internal vectors
        // INT 25h-26h: Absolute disk I/O
        // INT 27h: TSR
        // INT 28h: DOS idle
        // INT 29h: Fast console output
        // INT 2Ah: Network API
        // INT 2Fh: Multiplex
        0x20..=0x2F => InterruptPriority::Os,

        // Extended Services (INT 30h-3Fh) - OS first
        // INT 31h: DPMI
        // INT 33h: Mouse driver
        // Others are mostly Windows/DOS extender services
        0x30..=0x3F => InterruptPriority::Os,

        // User/Application (INT 40h-5Fh) - BIOS first
        // INT 40h: Floppy disk (redirected INT 13h)
        // INT 41h, 46h: Hard disk parameter tables
        // INT 4Ah: RTC alarm
        // INT 4Bh-4Fh: Reserved
        // INT 5Ch: NetBIOS
        0x40..=0x5F => InterruptPriority::Bios,

        // Reserved/Extended (INT 60h-6Fh) - OS first
        // User interrupts and DOS extenders
        0x60..=0x6F => InterruptPriority::Os,

        // Hardware IRQs (INT 70h-77h) - Always hardware first
        // IRQ8-15 (AT+ systems): RTC, redirected IRQ2, mouse, math coprocessor, HDD
        // These are hardware interrupts that must be handled by the emulator
        0x70..=0x77 => InterruptPriority::Hardware,

        // Extended BIOS (INT 78h-FFh) - BIOS first
        // Various manufacturer-specific and extended BIOS services
        0x78..=0xFF => InterruptPriority::Bios,
    }
}

/// PC CPU wrapper
pub struct PcCpu {
    pub(crate) cpu: Cpu8086<PcBus>,
    /// True while a BIOS service runs from its ROM stub (interrupts may be
    /// re-enabled while it waits, as a real BIOS does)
    hle_from_stub: bool,
    /// INT 14h wait while polling a UART: last BDA tick count seen and
    /// tick changes left before the timeout
    serial_deadline: Option<(u32, u32)>,
    /// VGA port accesses of the running INT 10h call while it is recorded
    /// for a CPU replay (called from virtual-8086 mode)
    pub(crate) vga_port_log: Option<Vec<crate::bios_io::IoOp>>,
    /// Accesses the service stub must perform as CPU IN/OUT
    /// instructions before returning (see [`crate::bios_io`])
    pending_port_program: Option<Vec<crate::bios_io::IoOp>>,
}

impl PcCpu {
    // BIOS Data Area (BDA) constants
    // The BDA is a 256-byte region at segment 0x0040 (physical address 0x00400-0x004FF)
    // containing system state like keyboard buffer, video mode, cursor positions, etc.
    // Reference: IBM PC Technical Reference Manual - BIOS Data Area

    // BDA keyboard buffer field addresses (linear addresses in segment 0x0040)
    // These locations each contain a 16-bit offset within the BDA segment,
    // not absolute physical addresses. The actual buffer data is accessed
    // by computing linear address as 0x400 + offset_value.
    const BDA_KB_BUFFER_HEAD_ADDR: u32 = 0x041A; // Linear address of word holding buffer head offset
    const BDA_KB_BUFFER_TAIL_ADDR: u32 = 0x041C; // Linear address of word holding buffer tail offset
    const BDA_KB_BUFFER_START_ADDR: u32 = 0x0480; // Linear address of word holding buffer start offset
    const BDA_KB_BUFFER_END_ADDR: u32 = 0x0482; // Linear address of word holding buffer end offset

    // Default BDA keyboard buffer offsets within segment 0x0040
    const BDA_KB_BUFFER_START_OFFSET: u16 = 0x001E; // Default buffer start offset
    const BDA_KB_BUFFER_END_OFFSET: u16 = 0x003E; // Default buffer end offset (exclusive)

    // Video memory and BDA video state constants
    // These are defined but not yet used throughout the codebase
    #[allow(dead_code)]
    const VIDEO_BUFFER_ADDR: u32 = 0xB8000; // CGA/VGA text mode buffer (segment 0xB800)
    #[allow(dead_code)]
    const BDA_ACTIVE_PAGE_ADDR: u32 = 0x462; // BIOS Data Area (0x40:0x62) - active video page
    #[allow(dead_code)]
    const BDA_CURSOR_POS_BASE: u32 = 0x450; // Base address for cursor positions (2 bytes per page)

    /// Create a new PC CPU with the given bus (defaults to 8086)
    #[allow(dead_code)] // Public API, used in tests
    pub fn new(bus: PcBus) -> Self {
        Self::with_model(bus, CpuModel::Intel8086)
    }

    /// Create a new PC CPU with a specific CPU model
    pub fn with_model(bus: PcBus, model: CpuModel) -> Self {
        let mut cpu = Cpu8086::with_model(bus, model);

        // IBM PC/XT boots at CS:IP = 0xFFFF:0x0000 (physical address 0xFFFF0)
        // This is the BIOS entry point
        cpu.cs = 0xFFFF;
        cpu.ip = 0x0000;

        // Initialize stack pointer
        cpu.ss = 0x0000;
        cpu.sp = 0xFFFE;

        // Initialize data segments
        cpu.ds = 0x0000;
        cpu.es = 0x0000;

        Self {
            cpu,
            hle_from_stub: false,
            vga_port_log: None,
            pending_port_program: None,
            serial_deadline: None,
        }
    }

    /// Get the CPU model
    pub fn model(&self) -> CpuModel {
        self.cpu.model()
    }

    /// Set the CPU model
    pub fn set_model(&mut self, model: CpuModel) {
        self.cpu.set_model(model);
    }

    /// Set CS register
    #[allow(dead_code)]
    pub fn set_cs(&mut self, value: u16) {
        self.cpu.cs = value;
    }

    /// Set IP register
    #[allow(dead_code)]
    pub fn set_ip(&mut self, value: u16) {
        self.cpu.ip = value as u32;
    }

    /// Reset the CPU to initial state
    pub fn reset(&mut self) {
        self.cpu.reset();

        // Restore PC boot state
        self.cpu.cs = 0xFFFF;
        self.cpu.ip = 0x0000u32;
        self.cpu.ss = 0x0000;
        self.cpu.sp = 0xFFFEu32;
        self.cpu.ds = 0x0000;
        self.cpu.es = 0x0000;
    }

    /// Check if the CPU is halted (e.g., waiting for keyboard input in INT 16h)
    pub fn is_halted(&self) -> bool {
        self.cpu.is_halted()
    }

    /// Check if the CPU is halted by a HLT instruction (wakes on hardware interrupt)
    pub fn is_halted_by_hlt(&self) -> bool {
        self.cpu.is_halted_by_hlt()
    }

    /// Trigger a hardware interrupt (e.g., from PIT, keyboard controller, etc.)
    ///
    /// For emulated hardware interrupts (INT 0x08 timer, INT 0x09 keyboard),
    /// this calls our emulated handler directly instead of using the IVT.
    ///
    /// # Arguments
    /// * `int_num` - The interrupt vector number (0x08 for timer, 0x09 for keyboard, etc.)
    ///
    /// # Returns
    /// * `true` if the interrupt was triggered (IF flag is set)
    /// * `false` if interrupts are disabled (IF flag is clear)
    #[allow(dead_code)]
    pub fn trigger_hardware_interrupt(&mut self, int_num: u8) -> bool {
        // Delivered through the IVT (real mode) or IDT (protected mode), so
        // programs that hook IRQ vectors see the interrupt. The BIOS default
        // handlers live in ROM (see bios::write_hle_code).
        self.cpu.trigger_hardware_interrupt(int_num)
    }

    /// Accept a pending PIC interrupt if the CPU allows it.
    /// Returns true if an interrupt was delivered.
    pub fn service_interrupts(&mut self) -> bool {
        if !self.cpu.memory.pic.interrupt_pending() || !self.cpu.interrupts_enabled() {
            return false;
        }
        let vector = self.cpu.memory.pic.acknowledge();
        self.cpu.memory.update_irq_lines();
        self.cpu.trigger_hardware_interrupt(vector)
    }

    /// Whether the CPU needs a reset (8042 / port 92h reset line, or a
    /// triple fault in protected mode)
    pub fn reset_pending(&mut self) -> bool {
        let requested = self.cpu.memory.take_reset_request();
        requested || self.cpu.is_shutdown()
    }

    /// Reset the processor only (memory and devices keep their state), as
    /// the 8042 reset line does. Execution restarts at the reset vector,
    /// where the BIOS checks the CMOS shutdown code.
    pub fn cpu_reset(&mut self) {
        let model = self.cpu.model();
        self.cpu.reset();
        self.cpu.set_model(model);
        self.cpu.cs = 0xFFFF;
        self.cpu.ip = 0;
        self.cpu.reset_segment_caches();
        log(LogCategory::CPU, LogLevel::Info, || {
            format!(
                "CPU reset (shutdown code 0x{:02X})",
                self.cpu.memory.rtc.peek(0x0F)
            )
        });
    }

    /// Execute one instruction
    pub fn step(&mut self) -> u32 {
        // Check if the next instruction is a BIOS/DOS interrupt we need to handle
        // Opcode 0xCD (INT) followed by interrupt number
        // In protected mode the BIOS traps and INT interception do not apply
        if self.cpu.in_protected_mode() {
            // BIOS services called from virtual-8086 mode (a V86 monitor
            // such as EMM386 or Windows reflecting INT nn into the IVT)
            // reach the same ROM traps; no INT interception here, the
            // monitor owns INT n
            if self.cpu.in_v86_mode() && self.cpu.cs == 0xF000 && !self.cpu.is_halted() {
                let lin = self.cpu.code_linear_address();
                if self.mem_read(lin) == crate::bios::HLE_TRAP_OPCODE {
                    let trap = self.mem_read(lin.wrapping_add(1));
                    let ip = self.cpu.ip as u16;
                    return self.hle_trap(trap, ip);
                }
            }
            return self.cpu.step();
        }
        let cs = self.cpu.cs;
        let ip = self.cpu.ip;
        let physical_addr = self.cpu.code_linear_address();

        // Peek at the instruction without advancing IP
        let opcode = self.mem_read(physical_addr);

        // BIOS HLE trap (F1 nn) inside the ROM
        if cs == 0xF000 && opcode == crate::bios::HLE_TRAP_OPCODE && !self.cpu.is_halted() {
            let trap = self.mem_read(physical_addr + 1);
            return self.hle_trap(trap, ip as u16);
        }

        // Enable PC tracing - only compute logging conditions if trace logging is enabled
        if LogConfig::global().should_log(LogCategory::CPU, LogLevel::Trace) {
            // Only log if we're in the boot sector region or low memory (not ROM)
            // BUT: Always log F000 and FFFF segments to see BIOS execution
            let in_bios = cs == 0xF000 || cs == 0xFFFF;
            if physical_addr < 0xF0000 || in_bios {
                // Extra logging for suspicious addresses
                if physical_addr < 0x100 || (0x7D70..=0x7D80).contains(&physical_addr) || in_bios {
                    log(LogCategory::CPU, LogLevel::Trace, || {
                        format!(
                            "[PC] {:04X}:{:04X} -> {:08X} opcode={:02X} SP={:04X}",
                            cs, ip, physical_addr, opcode, self.cpu.sp
                        )
                    });
                } else {
                    log(LogCategory::CPU, LogLevel::Trace, || {
                        format!(
                            "[PC] {:04X}:{:04X} -> {:08X} opcode={:02X}",
                            cs, ip, physical_addr, opcode
                        )
                    });
                }
            }
        }

        // Handle INT instructions
        // We intercept INTs and handle them in Rust, but we must properly simulate
        // the CPU's INT behavior: push FLAGS/CS/IP, clear IF/TF
        if opcode == 0xCD {
            // This is an INT instruction, check the interrupt number
            let int_num = self.mem_read(physical_addr + 1);

            // Log interrupts for debugging (skip VIDEO_INTERRUPT to reduce noise)
            // Some frequently-called interrupts are only logged at trace level
            let cs = self.cpu.cs;
            let ip = self.cpu.ip;
            let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

            // Determine appropriate log level for this interrupt
            let is_high_frequency = (int_num == 0x28 && ah == 0x02) // DOS idle
                || (int_num == 0x16 && ah == 0x01); // Keyboard check (non-blocking)

            if is_high_frequency {
                // Only log these at trace level to avoid spam
                log(LogCategory::Interrupts, LogLevel::Trace, || {
                    format!(
                        "INT 0x{:02X} AH=0x{:02X} called from {:04X}:{:04X}",
                        int_num, ah, cs, ip
                    )
                });
            } else {
                // Log all other interrupts at debug level
                log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!(
                        "INT 0x{:02X} AH=0x{:02X} called from {:04X}:{:04X}",
                        int_num, ah, cs, ip
                    )
                });
            }

            // Determine interrupt handling priority based on interrupt range
            let priority = get_interrupt_priority(int_num);

            // BIOS and hardware vectors point at ROM stubs after POST, so the
            // INT instruction simply goes through the IVT and programs can
            // hook them. The inline path is only a fallback for a vector that
            // was never set up (standalone programs without POST) and for the
            // DOS-level services the emulator provides when no OS is loaded.
            let use_emulated_handler = match priority {
                InterruptPriority::Hardware | InterruptPriority::Bios => {
                    self.interrupt_vector(int_num) == (0, 0)
                }
                InterruptPriority::Os => !self.is_interrupt_overridden(int_num),
            };

            if use_emulated_handler {
                if let Some(cycles) = self.dispatch_hle(int_num) {
                    return cycles;
                }
            }
        }

        // Execute normally
        self.cpu.step()
    }

    /// Run the Rust implementation of interrupt service `int_num`.
    /// Handlers expect CS:IP at a two-byte `INT nn` (or `F1 nn` trap) and
    /// advance IP past it.
    fn dispatch_hle(&mut self, int_num: u8) -> Option<u32> {
        Some(match int_num {
            0x05 => self.handle_int05h(), // Print Screen / BOUND
            0x08 => self.handle_int08h(), // Timer tick
            0x09 => self.handle_int09h(), // Keyboard hardware interrupt
            0x10 => self.handle_int10h(), // Video BIOS
            0x11 => self.handle_int11h(), // Equipment list
            0x12 => self.handle_int12h(), // Get memory size
            0x13 => self.handle_int13h(), // Disk services
            0x14 => self.handle_int14h(), // Serial port services
            0x15 => self.handle_int15h(), // Extended services
            0x16 => self.handle_int16h(), // Keyboard services
            0x17 => self.handle_int17h(), // Printer services
            0x18 => self.handle_int18h(), // Cassette BASIC / Boot failure
            0x19 => self.handle_int19h(), // Bootstrap loader
            0x1A => self.handle_int1ah(), // Time/Date services
            0x21 => self.handle_int21h(), // DOS API (fallback for standalone programs)
            0x28 => self.handle_int28h(), // DOS idle
            0x29 => self.handle_int29h(), // Fast console output
            0x2A => self.handle_int2ah(), // Network Installation API
            0x2F => self.handle_int2fh(), // Multiplex
            0x31 => self.handle_int31h(), // DPMI
            0x33 => self.handle_int33h(), // Mouse driver
            0x4A => self.handle_int4ah(), // RTC Alarm
            _ => return None,
        })
    }

    /// Read a byte at a linear address as the running code sees it: in
    /// virtual-8086 mode through the page tables of the V86 monitor, so
    /// BIOS services work on the caller's memory. Unmapped pages read 0xFF.
    pub(crate) fn mem_read(&self, addr: u32) -> u8 {
        if !self.cpu.in_v86_mode() {
            return self.cpu.memory.read(addr);
        }
        match self.cpu.debug_translate(addr) {
            Some(p) => self.cpu.memory.read(p),
            None => 0xFF,
        }
    }

    /// Write a byte at a linear address as the running code sees it (see
    /// [`Self::mem_read`]). Writes to unmapped pages are dropped.
    pub(crate) fn mem_write(&mut self, addr: u32, val: u8) {
        if !self.cpu.in_v86_mode() {
            self.cpu.memory.write(addr, val);
            return;
        }
        if let Some(p) = self.cpu.firmware_write_address(addr) {
            self.cpu.memory.write(p, val);
        }
    }

    /// Read IVT entry `n` as (segment, offset)
    fn interrupt_vector(&self, n: u8) -> (u16, u16) {
        let addr = (n as u32) * 4;
        let off = self.mem_read(addr) as u16 | (self.mem_read(addr + 1) as u16) << 8;
        let seg = self.mem_read(addr + 2) as u16 | (self.mem_read(addr + 3) as u16) << 8;
        (seg, off)
    }

    fn set_interrupt_vector(&mut self, n: u8, seg: u16, off: u16) {
        let addr = (n as u32) * 4;
        self.mem_write(addr, off as u8);
        self.mem_write(addr + 1, (off >> 8) as u8);
        self.mem_write(addr + 2, seg as u8);
        self.mem_write(addr + 3, (seg >> 8) as u8);
    }

    fn read_word_linear(&self, addr: u32) -> u16 {
        self.mem_read(addr) as u16 | (self.mem_read(addr + 1) as u16) << 8
    }

    /// Execute a BIOS ROM trap (`F1 nn` at F000:ip)
    fn hle_trap(&mut self, trap: u8, ip: u16) -> u32 {
        use crate::bios::*;
        match trap {
            TRAP_POST => {
                self.cpu.ip = ip.wrapping_add(2) as u32;
                self.bios_post();
                100
            }
            TRAP_SHUTDOWN_CHECK => {
                self.cpu.ip = ip.wrapping_add(2) as u32;
                self.bios_shutdown_check();
                20
            }
            TRAP_TIMER_TICK if ip == IRQ0_HANDLER => {
                self.cpu.ip = ip.wrapping_add(2) as u32;
                self.do_timer_tick();
                self.floppy_motor_tick();
                40
            }
            TRAP_KEYBOARD_IRQ if (IRQ1_HANDLER..IRQ1_HANDLER + 0x20).contains(&ip) => {
                self.cpu.ip = ip.wrapping_add(2) as u32;
                let scancode = self.cpu.ax as u8;
                self.bios_keyboard_irq(scancode);
                60
            }
            TRAP_RTC_IRQ if (IRQ8_HANDLER..IRQ8_HANDLER + 0x10).contains(&ip) => {
                self.cpu.ip = ip.wrapping_add(2) as u32;
                // Reading register C acknowledges the RTC interrupt
                self.cpu.memory.rtc.write_index(0x0C);
                let _ = self.cpu.memory.rtc.read_data();
                self.cpu.memory.update_irq_lines();
                20
            }
            n if ip == service_stub(n) => {
                self.hle_from_stub = true;
                let cycles = self.dispatch_hle(n).unwrap_or_else(|| {
                    self.cpu.ip = ip.wrapping_add(2) as u32;
                    2
                });
                self.hle_from_stub = false;
                if self.cpu.cs == 0xF000 && self.cpu.ip == ip.wrapping_add(2) as u32 {
                    // Return the service's status flags through the caller's
                    // FLAGS image; the stub's IRET restores IF/TF/DF.
                    const STATUS: u16 = 0x08D5; // OF SF ZF AF PF CF
                    let frame = self
                        .cpu
                        .linear_address(self.cpu.ss, (self.cpu.sp as u16).wrapping_add(4));
                    let stacked = self.read_word_linear(frame);
                    let merged = (stacked & !STATUS) | (self.cpu.flags as u16 & STATUS);
                    self.mem_write(frame, merged as u8);
                    self.mem_write(frame + 1, (merged >> 8) as u8);
                    if let Some(ops) = self.pending_port_program.take() {
                        self.start_port_program(&ops);
                    }
                }
                self.pending_port_program = None;
                cycles
            }
            _ => {
                log(LogCategory::Stubs, LogLevel::Warn, || {
                    format!("Unknown BIOS trap {:02X} at F000:{:04X}", trap, ip)
                });
                self.cpu.ip = ip.wrapping_add(2) as u32;
                2
            }
        }
    }

    /// Leave a service stub through the ROM port program runner: the
    /// encoded `ops` and the registers the runner uses are placed below the
    /// stub's IRET frame at SS:SP (layout in [`crate::bios_io`]) and
    /// execution continues at the runner, which performs the accesses as
    /// IN/OUT instructions (trappable by a V86 monitor) and then IRETs.
    pub(crate) fn start_port_program(&mut self, ops: &[crate::bios_io::IoOp]) {
        use crate::bios_io::{encode, RUNNER_OFFSET, SAVED_REGS_SIZE};
        let program = encode(ops);
        let ss = self.cpu.ss;
        let frame = self.cpu.sp as u16;
        let saved = frame.wrapping_sub(SAVED_REGS_SIZE);
        let start = saved.wrapping_sub(program.len() as u16);
        let regs = [
            self.cpu.es,
            self.cpu.di as u16,
            self.cpu.ds,
            self.cpu.si as u16,
            self.cpu.dx as u16,
            self.cpu.cx as u16,
            self.cpu.bx as u16,
            self.cpu.ax as u16,
        ];
        for (i, r) in regs.iter().enumerate() {
            let a = self
                .cpu
                .linear_address(ss, saved.wrapping_add(i as u16 * 2));
            self.mem_write(a, *r as u8);
            self.mem_write(a + 1, (*r >> 8) as u8);
        }
        for (i, b) in program.iter().enumerate() {
            let a = self.cpu.linear_address(ss, start.wrapping_add(i as u16));
            self.mem_write(a, *b);
        }
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | start as u32;
        self.cpu.si = (self.cpu.si & 0xFFFF_0000) | start as u32;
        self.cpu.ds = ss;
        self.cpu.ip = RUNNER_OFFSET as u32;
    }

    /// Perform recorded accesses directly (the caller may access every
    /// port involved): ports through the bus, memory through the caller's
    /// address space (page tables in V86 mode)
    fn execute_io_ops(&mut self, ops: &[crate::bios_io::IoOp]) {
        use crate::bios_io::IoOp;
        let lin = |seg: u16, off: u16| ((seg as u32) << 4) + off as u32;
        for op in ops {
            match *op {
                IoOp::Out8(p, v) => self.cpu.memory.io_write(p, v),
                IoOp::Out16(p, v) => {
                    self.cpu.memory.io_write(p, v as u8);
                    self.cpu.memory.io_write(p.wrapping_add(1), (v >> 8) as u8);
                }
                IoOp::In8(p) => {
                    self.cpu.memory.io_read(p);
                }
                IoOp::OutBytes {
                    port,
                    seg,
                    off,
                    count,
                } => {
                    for i in 0..count {
                        let v = self.mem_read(lin(seg, off.wrapping_add(i)));
                        self.cpu.memory.io_write(port, v);
                    }
                }
                IoOp::OutWords {
                    port,
                    seg,
                    off,
                    count,
                } => {
                    for i in 0..count {
                        let o = off.wrapping_add(i * 2);
                        let lo = self.mem_read(lin(seg, o));
                        let hi = self.mem_read(lin(seg, o.wrapping_add(1)));
                        self.cpu.memory.io_write(port, lo);
                        self.cpu.memory.io_write(port.wrapping_add(1), hi);
                    }
                }
                IoOp::Fill {
                    seg,
                    off,
                    count,
                    value,
                } => {
                    for i in 0..count {
                        let o = off.wrapping_add(i * 2);
                        self.mem_write(lin(seg, o), value as u8);
                        self.mem_write(lin(seg, o.wrapping_add(1)), (value >> 8) as u8);
                    }
                }
                IoOp::Copy {
                    src_seg,
                    src_off,
                    dst_seg,
                    dst_off,
                    row_len,
                    dst_stride,
                    rows,
                } => {
                    let mut src = src_off;
                    for r in 0..rows {
                        let dst = dst_off.wrapping_add(r.wrapping_mul(dst_stride));
                        for i in 0..row_len {
                            let v = self.mem_read(lin(src_seg, src));
                            self.mem_write(lin(dst_seg, dst.wrapping_add(i)), v);
                            src = src.wrapping_add(1);
                        }
                    }
                }
            }
        }
    }

    /// POST work done in Rust: interrupt vectors, interrupt controllers,
    /// BIOS data area and CMOS configuration
    pub(crate) fn bios_post(&mut self) {
        use crate::bios::*;
        const BIOS_SEG: u16 = 0xF000;
        const IRET_STUB: u16 = IRET_INSTRUCTION;
        for v in 0..0x20u8 {
            self.set_interrupt_vector(v, BIOS_SEG, IRET_STUB);
        }
        for &n in HLE_SERVICES {
            self.set_interrupt_vector(n, BIOS_SEG, service_stub(n));
        }
        self.set_interrupt_vector(0x08, BIOS_SEG, IRQ0_HANDLER);
        self.set_interrupt_vector(0x09, BIOS_SEG, IRQ1_HANDLER);
        for v in 0x0A..=0x0F {
            self.set_interrupt_vector(v, BIOS_SEG, MASTER_EOI_HANDLER);
        }
        self.set_interrupt_vector(0x70, BIOS_SEG, IRQ8_HANDLER);
        for v in 0x71..=0x77 {
            self.set_interrupt_vector(v, BIOS_SEG, SLAVE_EOI_HANDLER);
        }
        // Data pointers rather than code
        self.set_interrupt_vector(0x1D, 0, 0);
        self.set_interrupt_vector(0x1E, BIOS_SEG, crate::bios::DISK_PARAMETER_TABLE_OFFSET);
        // 8x8 graphics font: INT 1Fh = characters 80h-FFh, INT 43h = all
        use crate::vga_int10::FONT_8X8_OFFSET;
        self.set_interrupt_vector(0x1F, BIOS_SEG, FONT_8X8_OFFSET + 0x400);
        self.set_interrupt_vector(0x43, BIOS_SEG, FONT_8X8_OFFSET);

        // Interrupt controllers: vectors 08h/70h; IRQ 0, 1, 2 (cascade) and
        // 6 enabled on the master, IRQ 8 on the slave
        self.cpu.memory.pic.init_pc_at(0xB8, 0xFE);

        self.cpu.memory.init_cmos();
        self.cpu.memory.rtc.poke(0x0F, 0);
        self.init_bda();
        if self.cpu.memory.vga_active() {
            self.vga_set_mode(0x03);
        }
    }

    /// Initialize the BIOS Data Area and the Extended BIOS Data Area
    /// Reference: https://wiki.osdev.org/BIOS_Data_Area
    pub fn init_bda(&mut self) {
        // Initialize BIOS Data Area (BDA) at 0x0040:0x0000
        // DOS expects this to be properly initialized
        // Reference: https://wiki.osdev.org/BIOS_Data_Area
        //
        // Standard BDA Layout (partial):
        // 0x0400 (4 words)  - IO ports for COM1-COM4 serial
        // 0x0408 (3 words)  - IO ports for LPT1-LPT3 parallel
        // 0x040E (word)     - EBDA base address >> 4
        // 0x0410 (word)     - Equipment list flags
        // 0x0413 (word)     - Conventional memory size in KB
        // 0x0417 (word)     - Keyboard state flags
        // 0x041E (32 bytes) - Keyboard buffer
        // 0x0449 (byte)     - Display mode
        // 0x044A (word)     - Number of columns in text mode
        // 0x0463 (word)     - Base IO port for video
        // 0x046C (dword)    - Timer ticks since boot (IRQ0 count)
        // 0x0475 (byte)     - Number of hard disk drives
        // 0x0480 (word)     - Keyboard buffer start offset
        // 0x0482 (word)     - Keyboard buffer end offset
        // 0x0497 (byte)     - Last keyboard LED/Shift key state

        // COM port base addresses at 0x0040:0x0000 (4 words)
        // COM1 = 0x03F8, COM2 = 0x02F8, COM3/4 not installed (0)
        self.mem_write(0x400, 0xF8);
        self.mem_write(0x401, 0x03); // COM1
        self.mem_write(0x402, 0xF8);
        self.mem_write(0x403, 0x02); // COM2
        self.mem_write(0x404, 0x00);
        self.mem_write(0x405, 0x00); // COM3 (not installed)
        self.mem_write(0x406, 0x00);
        self.mem_write(0x407, 0x00); // COM4 (not installed)

        // LPT port base addresses at 0x0040:0x0008 (4 words)
        // LPT1 = 0x0378, LPT2/3/4 not installed
        self.mem_write(0x408, 0x78);
        self.mem_write(0x409, 0x03); // LPT1
        self.mem_write(0x40A, 0x00);
        self.mem_write(0x40B, 0x00); // LPT2 (not installed)
        self.mem_write(0x40C, 0x00);
        self.mem_write(0x40D, 0x00); // LPT3 (not installed)
                                     // Note: 0x40E-0x40F is overwritten below with EBDA pointer

        // Extended BIOS Data Area (EBDA) segment pointer at 0x0040:0x000E
        // Points to segment where EBDA starts (typically 0x9FC0 for 1KB EBDA)
        // Critical for Windows, Linux, and some DOS programs
        // We'll place it at top of conventional memory minus 1KB
        let ebda_segment = 0x9FC0u16; // Standard location: 639KB mark
        self.mem_write(0x40E, (ebda_segment & 0xFF) as u8);
        self.mem_write(0x40F, ((ebda_segment >> 8) & 0xFF) as u8);

        // Equipment list word at 0x0040:0x0010
        // Bit 0: Floppy drives installed
        // Bits 4-5: Initial video mode (10=CGA 80x25)
        // Bits 6-7: Number of floppy drives - 1
        // Bits 9-11: Number of serial ports (2)
        // Bits 14-15: Number of parallel printers (1)
        let equipment_word: u16 = 0b0100_0100_0010_0001; // LPT1, COM1+2, Floppy, CGA
        self.mem_write(0x410, (equipment_word & 0xFF) as u8);
        self.mem_write(0x411, ((equipment_word >> 8) & 0xFF) as u8);

        // Memory size in KB at 0x0040:0x0013 (conventional memory, max 640KB)
        let memory_kb = self.cpu.memory.memory_kb().min(640);
        self.mem_write(0x413, (memory_kb & 0xFF) as u8);
        self.mem_write(0x414, ((memory_kb >> 8) & 0xFF) as u8);

        // Keyboard flags at 0x0040:0x0017 (shift states, etc.)
        self.mem_write(0x417, 0x00); // No keys pressed
        self.mem_write(0x418, 0x00); // Extended keyboard flags

        // Keyboard buffer area at 0x0040:0x001E (32 bytes) is already zeroed
        // by RAM initialization (vec![0; ram_size] in bus.rs)
        // The buffer is dynamically filled by sync_bda_keyboard_buffer() in cpu.rs

        // Keyboard buffer head/tail pointers at 0x0040:0x001A and 0x001C
        self.mem_write(0x41A, 0x1E); // Buffer head offset
        self.mem_write(0x41B, 0x00);
        self.mem_write(0x41C, 0x1E); // Buffer tail offset (empty)
        self.mem_write(0x41D, 0x00);

        // Keyboard buffer start/end at 0x0040:0x0080 and 0x0082
        self.mem_write(0x480, 0x1E); // Buffer start = 0x001E
        self.mem_write(0x481, 0x00);
        self.mem_write(0x482, 0x3E); // Buffer end = 0x003E (32 bytes)
        self.mem_write(0x483, 0x00);

        // Video mode at 0x0040:0x0049 (03h = CGA 80x25 color text)
        self.mem_write(0x449, 0x03);

        // Screen columns at 0x0040:0x004A (80 columns)
        self.mem_write(0x44A, 80);
        self.mem_write(0x44B, 0);

        // Video buffer size at 0x0040:0x004C (4000 bytes for 80x25)
        self.mem_write(0x44C, 0xA0); // 4000 low byte
        self.mem_write(0x44D, 0x0F); // 4000 high byte

        // Video buffer offset at 0x0040:0x004E (current page offset)
        self.mem_write(0x44E, 0x00);
        self.mem_write(0x44F, 0x00);

        // Cursor positions for 8 pages at 0x0040:0x0050 (16 bytes)
        for i in 0..16 {
            self.mem_write(0x450 + i, 0); // All cursors at (0,0)
        }

        // Cursor shape at 0x0040:0x0060 (start/end scan lines)
        self.mem_write(0x460, 0x0D); // Start line 13
        self.mem_write(0x461, 0x0E); // End line 14

        // Active video page at 0x0040:0x0062
        self.mem_write(0x462, 0x00); // Page 0

        // Video adapter base port at 0x0040:0x0063 (0x3D4 for CGA)
        self.mem_write(0x463, 0xD4);
        self.mem_write(0x464, 0x03); // 0x03D4

        // CGA mode register value at 0x0040:0x0065
        self.mem_write(0x465, 0x29); // Text mode, enable video

        // CGA color palette at 0x0040:0x0066
        self.mem_write(0x466, 0x30); // Default palette

        // Timer tick count at 0x0040:0x006C (4 bytes, updated by INT 08h),
        // seeded from the RTC time of day like an AT BIOS POST
        let t = self.cpu.memory.rtc.time();
        let secs = t.hour as u64 * 3600 + t.minute as u64 * 60 + t.second as u64;
        let ticks = (secs * 1_193_180 / 65_536) as u32;
        for i in 0..4 {
            self.mem_write(0x46C + i, (ticks >> (8 * i)) as u8);
        }
        self.mem_write(0x470, 0);

        // Serial port timeouts at 0x0040:0x007C (seconds, COM1-COM4)
        for i in 0..4 {
            self.mem_write(0x47C + i, 0x01);
        }

        // Midnight flag at 0x0040:0x0070
        self.mem_write(0x470, 0x00);

        // Break flag at 0x0040:0x0071 (Ctrl+Break pressed)
        self.mem_write(0x471, 0x00);

        // Reset flag at 0x0040:0x0072 (warm boot indicator)
        self.mem_write(0x472, 0x00);
        self.mem_write(0x473, 0x00);

        // Number of hard drives at 0x0040:0x0075
        let hard_drive_count = if self.cpu.memory.hard_drive().is_some() {
            1u8
        } else {
            0u8
        };
        self.mem_write(0x475, hard_drive_count);

        // Disk-related BDA fields for INT 13h
        // Last disk operation status at 0x0040:0x0074
        self.mem_write(0x474, 0x00); // Success (no error)

        // Floppy disk controller state at 0x0040:0x008B-0x008F
        self.mem_write(0x48B, 0x00); // Diskette data state
        self.mem_write(0x48C, 0x00); // Diskette motor status (off)
        self.mem_write(0x48D, 0x00); // Diskette motor timeout
        self.mem_write(0x48E, 0x00); // Disk status return code
        self.mem_write(0x48F, 0x00); // Diskette controller status

        // Last keyboard LED/Shift key state at 0x0040:0x0097
        self.mem_write(0x497, 0x00); // No LEDs/shift keys active

        // Initialize Extended BIOS Data Area (EBDA) at 0x9FC0:0x0000
        // This is critical for Windows and Linux boot
        let ebda_base = 0x9FC00u32; // Physical address (segment 0x9FC0)

        // First word of EBDA should contain its size in KB (1KB = 0x0001)
        self.mem_write(ebda_base, 0x01);
        self.mem_write(ebda_base + 1, 0x00);

        // Clear rest of EBDA (1KB total)
        for offset in 2..1024 {
            self.mem_write(ebda_base + offset, 0x00);
        }
    }

    /// Resume after a CPU reset according to the CMOS shutdown code
    /// (IBM AT BIOS convention used by 286 protected-mode software)
    fn bios_shutdown_check(&mut self) {
        let code = self.cpu.memory.rtc.peek(0x0F);
        if !matches!(code, 0x05 | 0x0A | 0x0B | 0x0C) {
            return; // Normal POST
        }
        self.cpu.memory.rtc.poke(0x0F, 0);
        let resume_ip = self.read_word_linear(0x467);
        let resume_seg = self.read_word_linear(0x469);
        match code {
            0x05 => {
                // EOI both PICs, then jump via 40:67
                self.cpu.memory.pic.io_write(0xA0, 0x20);
                self.cpu.memory.pic.io_write(0x20, 0x20);
                self.cpu.cs = resume_seg;
                self.cpu.ip = resume_ip as u32;
            }
            0x0A => {
                self.cpu.cs = resume_seg;
                self.cpu.ip = resume_ip as u32;
            }
            _ => {
                // 0Bh: IRET, 0Ch: RETF with SS:SP taken from 40:67
                self.cpu.ss = resume_seg;
                self.cpu.sp = resume_ip as u32;
                self.cpu.cs = 0xF000;
                self.cpu.ip = if code == 0x0B {
                    crate::bios::IRET_INSTRUCTION
                } else {
                    crate::bios::RETF_INSTRUCTION
                } as u32;
            }
        }
        self.cpu.reset_segment_caches();
    }

    /// Diskette motor timeout handling done by the BIOS timer interrupt
    fn floppy_motor_tick(&mut self) {
        let count = self.mem_read(0x440);
        if count > 0 {
            let count = count - 1;
            self.mem_write(0x440, count);
            if count == 0 {
                let status = self.mem_read(0x43F);
                self.mem_write(0x43F, status & 0xF0);
            }
        }
    }

    /// INT 09h body: translate the scan code read from port 60h into BIOS
    /// keyboard state and the BDA keyboard buffer
    fn bios_keyboard_irq(&mut self, scancode: u8) {
        use crate::keyboard::{SCANCODE_RIGHT_ALT, SCANCODE_RIGHT_CTRL};
        const BDA_KB_STATUS3: u32 = 0x496; // bit 1: last code was E0
        let status3 = self.mem_read(BDA_KB_STATUS3);
        match scancode {
            0xE0 => {
                self.mem_write(BDA_KB_STATUS3, status3 | 0x02);
                return;
            }
            0xE1 | 0x00 | 0xFA | 0xFE | 0xAA | 0xEE | 0xFF => {
                // Pause prefix, overrun, controller/keyboard responses
                return;
            }
            _ => {}
        }
        let extended = status3 & 0x02 != 0;
        self.mem_write(BDA_KB_STATUS3, status3 & !0x02);
        let make = scancode & 0x80 == 0;
        let code = scancode & 0x7F;
        let key = if extended {
            match code {
                0x1D => SCANCODE_RIGHT_CTRL,
                0x38 => SCANCODE_RIGHT_ALT,
                0x2A | 0x36 => return, // fake shifts around extended keys
                c => c,
            }
        } else {
            code
        };
        if make {
            self.cpu.memory.keyboard.key_press(key);
        } else {
            self.cpu.memory.keyboard.key_release(key);
        }
        self.sync_bda_keyboard_buffer();
    }

    /// Handle INT 10h - BIOS Video Services
    ///
    /// Provides video hardware abstraction for DOS and applications through BIOS interrupt 0x10.
    /// This implementation supports CGA, EGA, and VGA video modes and text operations.
    ///
    /// # Supported Subfunctions (AH register)
    /// - **0x00**: Set video mode (text/graphics modes 0x00-0x13)
    /// - **0x01**: Set cursor shape (start/end scanlines)
    /// - **0x02**: Set cursor position (row/column)
    /// - **0x03**: Get cursor position and shape
    /// - **0x05**: Select active display page
    /// - **0x06**: Scroll window up
    /// - **0x07**: Scroll window down
    /// - **0x08**: Read character and attribute at cursor
    /// - **0x09**: Write character and attribute N times
    /// - **0x0A**: Write character only (keep attribute)
    /// - **0x0B**: Set color palette or border color
    /// - **0x0C**: Write graphics pixel
    /// - **0x0D**: Read graphics pixel
    /// - **0x0E**: Teletype output (TTY mode with auto-advance)
    /// - **0x0F**: Get current video mode and page
    /// - **0x10**: Palette functions (set/get individual colors)
    /// - **0x11**: Character generator functions (load fonts)
    /// - **0x12**: Video subsystem configuration (get/set)
    /// - **0x13**: Write string (with attribute)
    /// - **0x1A**: Display combination code (VGA/MCGA detection)
    /// - **0x1B**: Get video state information
    ///
    /// # References
    /// - IBM PC BIOS Interface Technical Reference (INT 10h services)
    /// - VGA BIOS Programmer's Reference Guide
    /// - Ralf Brown's Interrupt List (INT 10h)
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int10h(&mut self) -> u32 {
        // Simulate INT instruction: push FLAGS, CS, IP and advance past INT opcode
        self.simulate_int_call();

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        // The VGA chip has its own BIOS (modes, planes, DAC)
        if self.cpu.memory.vga_active() {
            // Called from V86 mode through the ROM stub: record the port
            // accesses so a monitor that traps VGA ports sees them
            let record = self.hle_from_stub && self.cpu.in_v86_mode();
            let snapshot = record.then(|| self.cpu.memory.vga.registers());
            if record {
                self.vga_port_log = Some(Vec::new());
            }
            let handled = self.vga_int10h();
            let log = self.vga_port_log.take().unwrap_or_default();
            if let Some(snapshot) = snapshot {
                // The service changed registers directly (later steps may
                // read them); undo that and perform the recorded accesses
                // in order, as CPU instructions when the monitor traps any
                // of the ports
                self.cpu.memory.vga.set_registers(&snapshot);
                let trapped = log.iter().any(|op| {
                    op.port_access()
                        .is_some_and(|(port, size)| !self.cpu.io_access_allowed(port, size))
                });
                if trapped {
                    self.pending_port_program = Some(log);
                } else {
                    self.execute_io_ops(&log);
                }
            }
            if handled {
                self.simulate_iret();
                return 51;
            }
        }

        let cycles = match ah {
            0x00 => self.int10h_set_video_mode(),
            0x01 => self.int10h_set_cursor_shape(),
            0x02 => self.int10h_set_cursor_position(),
            0x03 => self.int10h_get_cursor_position(),
            0x05 => self.int10h_select_active_page(),
            0x06 => self.int10h_scroll_up(),
            0x07 => self.int10h_scroll_down(),
            0x08 => self.int10h_read_char_attr(),
            0x09 => self.int10h_write_char_attr(),
            0x0A => self.int10h_write_char_only(),
            0x0B => self.int10h_set_color_palette(),
            0x0C => self.int10h_write_pixel(),
            0x0D => self.int10h_read_pixel(),
            0x0E => self.int10h_teletype_output(),
            0x0F => self.int10h_get_video_mode(),
            0x10 => self.int10h_palette_functions(),
            0x11 => self.int10h_character_generator(),
            0x12 => self.int10h_video_subsystem_config(),
            0x13 => self.int10h_write_string(),
            0x1A => self.int10h_display_combination(),
            0x1B => self.int10h_get_video_state(),
            0xEF => self.int10h_stub_vga_function(0xEF),
            0xFA => self.int10h_stub_vga_function(0xFA),
            _ => {
                // Unsupported function - log and return
                self.log_stub_interrupt(0x10, Some(ah), "Video BIOS (unsupported subfunction)");
                51 // Approximate INT instruction timing
            }
        };

        // Simulate IRET to return from interrupt
        self.simulate_iret();

        cycles
    }

    /// INT 10h, AH=00h: Set video mode
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_set_video_mode(&mut self) -> u32 {
        // AL contains the mode number
        // For now, we just acknowledge the mode change
        // Actual mode switching would be done via the video adapter
        // Common modes: 0x00-0x03 (text), 0x04-0x06 (CGA graphics), 0x0D-0x13 (VGA)
        51
    }

    /// INT 10h, AH=01h: Set cursor shape
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_set_cursor_shape(&mut self) -> u32 {
        // CH = start scan line, CL = end scan line
        // We don't render cursor, but acknowledge the call
        51
    }

    /// INT 10h, AH=02h: Set cursor position
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_set_cursor_position(&mut self) -> u32 {
        // BH = page number, DH = row, DL = column
        // Store cursor position in BIOS data area at 0x40:0x50 + (page * 2)
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let row = ((self.cpu.dx >> 8) & 0xFF) as u8;
        let col = (self.cpu.dx & 0xFF) as u8;

        // BIOS data area cursor position storage
        let cursor_addr = 0x450 + (page as u32 * 2);
        self.mem_write(cursor_addr, col);
        self.mem_write(cursor_addr + 1, row);
        51
    }

    /// INT 10h, AH=03h: Get cursor position
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_get_cursor_position(&mut self) -> u32 {
        // BH = page number
        // Returns: DH = row, DL = column, CH/CL = cursor shape
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;

        // Read cursor position from BIOS data area
        let cursor_addr = 0x450 + (page as u32 * 2);
        let col = self.mem_read(cursor_addr);
        let row = self.mem_read(cursor_addr + 1);

        self.cpu.dx = ((row as u32) << 8) | (col as u32);
        self.cpu.cx = 0x0607u32; // Default cursor shape
        51
    }

    /// INT 10h, AH=06h: Scroll up window
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_scroll_up(&mut self) -> u32 {
        // AL = lines to scroll (0 = clear), BH = attribute for blank lines
        // CH,CL = row,col of upper left, DH,DL = row,col of lower right
        let lines = (self.cpu.ax & 0xFF) as u8;
        let attr = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let top = (self.cpu.cx >> 8) & 0xFF;
        let left = self.cpu.cx & 0xFF;
        let bottom = (self.cpu.dx >> 8) & 0xFF;
        let right = self.cpu.dx & 0xFF;

        if lines == 0 {
            // Clear window
            for row in top..=bottom {
                for col in left..=right {
                    let offset = (row * 80 + col) * 2;
                    let video_addr = 0xB8000 + offset;
                    self.mem_write(video_addr, b' ');
                    self.mem_write(video_addr + 1, attr);
                }
            }
        } else {
            // Scroll up by N lines
            for row in top..=bottom {
                for col in left..=right {
                    let offset = (row * 80 + col) * 2;
                    let video_addr = 0xB8000 + offset;

                    if row + (lines as u32) <= bottom {
                        // Copy from below
                        let src_offset = ((row + (lines as u32)) * 80 + col) * 2;
                        let src_addr = 0xB8000 + src_offset;
                        let ch = self.mem_read(src_addr);
                        let at = self.mem_read(src_addr + 1);
                        self.mem_write(video_addr, ch);
                        self.mem_write(video_addr + 1, at);
                    } else {
                        // Fill with blanks
                        self.mem_write(video_addr, b' ');
                        self.mem_write(video_addr + 1, attr);
                    }
                }
            }
        }
        51
    }

    /// INT 10h, AH=07h: Scroll down window
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_scroll_down(&mut self) -> u32 {
        // AL = lines to scroll (0 = clear), BH = attribute for blank lines
        // CH,CL = row,col of upper left, DH,DL = row,col of lower right
        let lines = (self.cpu.ax & 0xFF) as u8;
        let attr = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let top = (self.cpu.cx >> 8) & 0xFF;
        let left = self.cpu.cx & 0xFF;
        let bottom = (self.cpu.dx >> 8) & 0xFF;
        let right = self.cpu.dx & 0xFF;

        if lines == 0 {
            // Clear window
            for row in top..=bottom {
                for col in left..=right {
                    let offset = (row * 80 + col) * 2;
                    let video_addr = 0xB8000 + offset;
                    self.mem_write(video_addr, b' ');
                    self.mem_write(video_addr + 1, attr);
                }
            }
        } else {
            // Scroll down by N lines (iterate in reverse to avoid overwriting)
            for row in (top..=bottom).rev() {
                for col in left..=right {
                    let offset = (row * 80 + col) * 2;
                    let video_addr = 0xB8000 + offset;

                    if row >= top + (lines as u32) {
                        // Copy from above
                        let src_offset = ((row - (lines as u32)) * 80 + col) * 2;
                        let src_addr = 0xB8000 + src_offset;
                        let ch = self.mem_read(src_addr);
                        let at = self.mem_read(src_addr + 1);
                        self.mem_write(video_addr, ch);
                        self.mem_write(video_addr + 1, at);
                    } else {
                        // Fill with blanks
                        self.mem_write(video_addr, b' ');
                        self.mem_write(video_addr + 1, attr);
                    }
                }
            }
        }
        51
    }

    /// INT 10h, AH=08h: Read character and attribute at cursor
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_read_char_attr(&mut self) -> u32 {
        // BH = page number
        // Returns: AL = character, AH = attribute
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;

        // Get cursor position
        let cursor_addr = 0x450 + (page as u32 * 2);
        let col = self.mem_read(cursor_addr) as u32;
        let row = self.mem_read(cursor_addr + 1) as u32;

        // Calculate offset in text mode video memory (0xB8000)
        // Each character is 2 bytes: char + attribute
        let offset = (row * 80 + col) * 2;
        let video_addr = 0xB8000 + offset;

        let ch = self.mem_read(video_addr);
        let attr = self.mem_read(video_addr + 1);

        self.cpu.ax = ((attr as u32) << 8) | (ch as u32);
        51
    }

    /// INT 10h, AH=09h: Write character and attribute at cursor
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_write_char_attr(&mut self) -> u32 {
        // AL = character, BL = attribute, BH = page, CX = count
        let ch = (self.cpu.ax & 0xFF) as u8;
        let attr = (self.cpu.bx & 0xFF) as u8;
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let count = self.cpu.cx;

        // Get cursor position
        let cursor_addr = 0x450 + (page as u32 * 2);
        let mut col = self.mem_read(cursor_addr) as u32;
        let row = self.mem_read(cursor_addr + 1) as u32;

        // Write character(s) to video memory
        for _ in 0..count {
            let offset = (row * 80 + col) * 2;
            let video_addr = 0xB8000 + offset;

            self.mem_write(video_addr, ch);
            self.mem_write(video_addr + 1, attr);

            col += 1;
            if col >= 80 {
                break; // Don't wrap to next line
            }
        }

        51
    }

    /// Helper function to scroll the entire screen up by N lines
    fn scroll_screen_up(&mut self, lines: u32, attr: u8) {
        // Scroll entire screen (0,0) to (24,79)
        for row in 0..25 {
            for col in 0..80 {
                let offset = (row * 80 + col) * 2;
                let video_addr = 0xB8000 + offset;

                if row + lines < 25 {
                    // Copy from below
                    let src_offset = ((row + lines) * 80 + col) * 2;
                    let src_addr = 0xB8000 + src_offset;
                    let ch = self.mem_read(src_addr);
                    let at = self.mem_read(src_addr + 1);
                    self.mem_write(video_addr, ch);
                    self.mem_write(video_addr + 1, at);
                } else {
                    // Fill bottom lines with blanks
                    self.mem_write(video_addr, b' ');
                    self.mem_write(video_addr + 1, attr);
                }
            }
        }
    }

    /// INT 10h, AH=0Eh: Teletype output
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_teletype_output(&mut self) -> u32 {
        // AL = character, BH = page number, BL = foreground color (graphics mode)
        let ch = (self.cpu.ax & 0xFF) as u8;
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;

        // Log printable characters
        if (0x20..0x7F).contains(&ch) {
            eprint!("{}", ch as char);
        } else if ch == 0x0D {
            eprintln!(); // Carriage return + line feed for stderr
        }

        // Get cursor position
        let cursor_addr = 0x450 + (page as u32 * 2);
        let mut col = self.mem_read(cursor_addr) as u32;
        let mut row = self.mem_read(cursor_addr + 1) as u32;

        // Handle special characters
        match ch {
            0x08 => {
                // Backspace - ONLY move cursor back, do NOT erase character
                // DOS/applications handle erasure by outputting: backspace, space, backspace
                if col > 0 {
                    col = col.saturating_sub(1);
                }
            }
            0x0A => {
                // Line feed
                row += 1;
                if row >= 25 {
                    // Scroll screen up by 1 line
                    self.scroll_screen_up(1, 0x07);
                    row = 24; // Stay at bottom after scroll
                }
            }
            0x0D => {
                // Carriage return
                col = 0;
            }
            _ => {
                // Normal character - write to video memory
                let offset = (row * 80 + col) * 2;
                let video_addr = 0xB8000 + offset;

                self.mem_write(video_addr, ch);
                // Use default attribute (white on black)
                self.mem_write(video_addr + 1, 0x07);

                col += 1;
                if col >= 80 {
                    col = 0;
                    row += 1;
                    if row >= 25 {
                        // Scroll screen up by 1 line
                        self.scroll_screen_up(1, 0x07);
                        row = 24; // Stay at bottom after scroll
                    }
                }
            }
        }

        // Update cursor position
        self.mem_write(cursor_addr, col as u8);
        self.mem_write(cursor_addr + 1, row as u8);

        51
    }

    /// INT 10h, AH=0Fh: Get video mode
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_get_video_mode(&mut self) -> u32 {
        // Returns: AL = mode, AH = columns, BH = page
        // Default to mode 3 (80x25 color text)
        self.cpu.ax = 0x5003u32; // AH=80 columns, AL=mode 3
        self.cpu.bx &= 0x00FF; // BH=0 (page 0)
        51
    }

    /// INT 10h, AH=13h: Write string
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_write_string(&mut self) -> u32 {
        // AL = write mode, BH = page, BL = attribute
        // CX = string length, DH/DL = row/column
        // ES:BP = pointer to string
        let mode = (self.cpu.ax & 0xFF) as u8;
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let attr = (self.cpu.bx & 0xFF) as u8;
        let length = self.cpu.cx;
        let row = (self.cpu.dx >> 8) & 0xFF;
        let mut col = self.cpu.dx & 0xFF;

        // String address: ES:BP
        let string_seg = self.cpu.es as u32;
        let string_off = self.cpu.bp;
        let string_addr = (string_seg << 4) + string_off;

        // Write string to video memory
        for i in 0..length {
            let ch = self.mem_read(string_addr + i);

            let offset = (row * 80 + col) * 2;
            let video_addr = 0xB8000 + offset;

            self.mem_write(video_addr, ch);
            self.mem_write(video_addr + 1, attr);

            col += 1;
            if col >= 80 {
                break;
            }
        }

        // Update cursor position if mode bit 1 is set
        if mode & 0x02 != 0 {
            let cursor_addr = 0x450 + (page as u32 * 2);
            self.mem_write(cursor_addr, col as u8);
            self.mem_write(cursor_addr + 1, row as u8);
        }

        51
    }

    /// INT 10h, AH=05h: Select active video page
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_select_active_page(&mut self) -> u32 {
        // AL = new page number (0..7 for text mode)
        // Store active page in BIOS data area at 0x40:0x62
        let page = (self.cpu.ax & 0xFF) as u8;
        self.mem_write(0x462, page & 0x07); // Limit to 8 pages
        51
    }

    /// INT 10h, AH=0Ah: Write character only at cursor
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_write_char_only(&mut self) -> u32 {
        // AL = character, BH = page, CX = count
        // Note: Does NOT write attribute, does NOT advance cursor
        let ch = (self.cpu.ax & 0xFF) as u8;
        let page = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let count = self.cpu.cx;

        // Get cursor position
        let cursor_addr = 0x450 + (page as u32 * 2);
        let mut col = self.mem_read(cursor_addr) as u32;
        let row = self.mem_read(cursor_addr + 1) as u32;

        // Write character(s) to video memory (character bytes only)
        for _ in 0..count {
            let offset = (row * 80 + col) * 2;
            let video_addr = 0xB8000 + offset;

            // Write character only, preserve existing attribute
            self.mem_write(video_addr, ch);

            col += 1;
            if col >= 80 {
                break; // Don't wrap to next line
            }
        }

        51
    }

    /// INT 10h, AH=0Bh: Set color palette (CGA)
    /// This function controls the CGA color palette and border/background color
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_set_color_palette(&mut self) -> u32 {
        let bh = ((self.cpu.bx >> 8) & 0xFF) as u8;
        let bl = (self.cpu.bx & 0xFF) as u8;

        match bh {
            0x00 => {
                // Set background/border color (text mode)
                // BL = color (0-15)
                // In text mode, this sets the border color
                // We acknowledge but don't implement actual border color change
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!(
                        "INT 10h AH=0Bh BH=00h: Set background/border color to 0x{:02X}",
                        bl
                    )
                });
            }
            0x01 => {
                // Set palette (graphics mode)
                // BL = palette ID (0 or 1 for CGA 4-color modes)
                // We acknowledge but don't implement actual palette switching
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!("INT 10h AH=0Bh BH=01h: Set CGA palette to 0x{:02X}", bl)
                });
            }
            _ => {
                // Unknown subfunction
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!("INT 10h AH=0Bh: Unknown BH=0x{:02X}, BL=0x{:02X}", bh, bl)
                });
            }
        }

        51
    }

    /// INT 10h, AH=0Ch: Write pixel (graphics mode)
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_write_pixel(&mut self) -> u32 {
        // AL = pixel color, CX = column, DX = row
        // BH = page number (graphics mode)
        let color = (self.cpu.ax & 0xFF) as u8;
        let x = self.cpu.cx;
        let y = self.cpu.dx;
        let _page = ((self.cpu.bx >> 8) & 0xFF) as u8;

        // Mode 13h (320x200 256-color): Linear addressing
        // Each pixel is 1 byte at 0xA0000 + (y * 320 + x)
        // For other modes, this would require mode-specific calculations
        if x < 320 && y < 200 {
            let offset = y * 320 + x;
            let video_addr = 0xA0000 + offset;
            self.mem_write(video_addr, color);
        }

        51
    }

    /// INT 10h, AH=0Dh: Read pixel (graphics mode)
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_read_pixel(&mut self) -> u32 {
        // CX = column, DX = row, BH = page number
        // Returns: AL = pixel color
        let x = self.cpu.cx;
        let y = self.cpu.dx;
        let _page = ((self.cpu.bx >> 8) & 0xFF) as u8;

        // Mode 13h (320x200 256-color): Linear addressing
        let color = if x < 320 && y < 200 {
            let offset = y * 320 + x;
            let video_addr = 0xA0000 + offset;
            self.mem_read(video_addr)
        } else {
            0
        };

        // Return color in AL
        self.cpu.ax = (self.cpu.ax & 0xFF00) | (color as u32);
        51
    }

    /// INT 10h, AH=10h: Palette/DAC functions
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_palette_functions(&mut self) -> u32 {
        // AL = subfunction
        // 00h = Set individual palette register
        // 01h = Set overscan register
        // 02h = Set all palette registers
        // 03h = Toggle intensity/blinking
        // 10h-13h = DAC color registers
        let al = (self.cpu.ax & 0xFF) as u8;

        match al {
            0x03 => {
                // Toggle intensity/blinking
                // BL = 0: enable intensive colors
                // BL = 1: enable blinking
                // For now, just acknowledge
                51
            }
            _ => {
                // Other palette functions - stub
                51
            }
        }
    }

    /// INT 10h, AH=11h: Character generator functions
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_character_generator(&mut self) -> u32 {
        // AL = subfunction
        // 00h-04h = Load font
        // 10h-14h = Load font and program
        // 20h-24h = Load font and set block
        // 30h = Get font information
        // For now, just acknowledge
        51
    }

    /// INT 10h, AH=12h: Video subsystem configuration
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_video_subsystem_config(&mut self) -> u32 {
        // BL = subfunction
        // 10h = Get EGA info
        // 20h = Select alternate print screen
        // 30h = Select scan lines for text modes
        // 31h = Enable/disable default palette loading
        // 32h = Enable/disable video addressing
        // 33h = Enable/disable gray-scale summing
        // 34h = Enable/disable cursor emulation
        // 36h = Enable/disable video refresh
        // For now, just acknowledge
        51
    }

    /// INT 10h, AH=1Ah: Display combination code
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_display_combination(&mut self) -> u32 {
        // AL = subfunction
        // 00h = Get display combination code
        // 01h = Set display combination code
        let al = (self.cpu.ax & 0xFF) as u8;

        match al {
            0x00 => {
                // Get display combination code
                // Return: AL = 1Ah (function supported)
                //         BL = active display code
                //         BH = alternate display code
                self.cpu.ax = (self.cpu.ax & 0xFF00) | 0x1A;
                self.cpu.bx = 0x0008u32; // VGA with color display
                51
            }
            _ => {
                // Set display combination - stub
                51
            }
        }
    }

    /// INT 10h, AH=1Bh: Get video state (VGA BIOS extension)
    /// Returns a pointer to a video state table
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_get_video_state(&mut self) -> u32 {
        // ES:DI = pointer to video state table
        // The table should contain video state information
        // For simplicity, we return a stub table with basic info

        // Return AL = 0x1B (function supported)
        self.cpu.ax = (self.cpu.ax & 0xFF00) | 0x1B;

        // Set ES:DI to point to a placeholder in BIOS data area
        // We'll use a location in conventional RAM that won't interfere
        self.cpu.es = 0x0040; // BIOS data area
        self.cpu.di = 0x0100u32; // Offset within BIOS data area

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            "INT 10h AH=1Bh: Get video state (returning stub table)".to_string()
        });

        51
    }

    /// INT 10h, AH=EFh or FAh: Undocumented VGA functions
    /// These are used by QBasic and some other applications
    #[allow(dead_code)] // Called from handle_int10h
    fn int10h_stub_vga_function(&mut self, ah: u8) -> u32 {
        // Just acknowledge and return
        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!("INT 10h AH=0x{:02X}: Undocumented VGA function (stub)", ah)
        });

        51
    }

    /// Handle INT 16h - Keyboard BIOS services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int16h(&mut self) -> u32 {
        // Skip the INT 16h instruction (2 bytes: 0xCD 0x16)
        // We intercept before CPU executes it, so just advance IP past it
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Synchronize BDA keyboard buffer with internal buffer before processing
        self.sync_bda_keyboard_buffer();

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        // Enhanced keyboard functions 10h-12h behave like 00h-02h here
        match ah {
            0x00 | 0x10 => self.int16h_read_keystroke(),
            0x01 | 0x11 => self.int16h_check_keystroke(),
            0x02 | 0x12 => self.int16h_get_shift_flags(),
            _ => {
                // Unsupported function
                51
            }
        }
    }

    /// Synchronize BIOS Data Area keyboard buffer with internal keyboard buffer
    /// This allows programs to read the keyboard buffer directly from memory (BDA at 0040:001Eh)
    /// instead of only using INT 16h services
    fn sync_bda_keyboard_buffer(&mut self) {
        // BDA keyboard buffer structure:
        // 0040:001Ah - Buffer head (offset to next character to read)
        // 0040:001Ch - Buffer tail (offset to next free slot)
        // 0040:001Eh-003Dh - Circular buffer (16 entries, 2 bytes each: scancode + ASCII)
        // 0040:0080h - Buffer start pointer (offset value, typically 0x001E)
        // 0040:0082h - Buffer end pointer (offset value, typically 0x003E)

        // Synchronize keyboard shift flags to BDA
        // 0040:0017h - Keyboard shift flags (shift/ctrl/alt/lock keys state)
        // 0040:0097h - Keyboard LED/shift state (dual purpose: mirrors shift flags
        //              and is also used for LED state management on AT+ keyboards)
        let shift_flags = self.cpu.memory.keyboard.get_shift_flags();
        self.mem_write(0x417, shift_flags);
        self.mem_write(0x497, shift_flags); // Mirror shift flags to 0x497

        // Read current head and tail pointers
        let mut head_offset = self.mem_read(Self::BDA_KB_BUFFER_HEAD_ADDR) as u16
            | ((self.mem_read(Self::BDA_KB_BUFFER_HEAD_ADDR + 1) as u16) << 8);
        let mut tail_offset = self.mem_read(Self::BDA_KB_BUFFER_TAIL_ADDR) as u16
            | ((self.mem_read(Self::BDA_KB_BUFFER_TAIL_ADDR + 1) as u16) << 8);

        // Read buffer boundaries (or use defaults if not initialized)
        let buffer_start = {
            let val = self.mem_read(Self::BDA_KB_BUFFER_START_ADDR) as u16
                | ((self.mem_read(Self::BDA_KB_BUFFER_START_ADDR + 1) as u16) << 8);
            if val == 0 {
                Self::BDA_KB_BUFFER_START_OFFSET
            } else {
                val
            }
        };
        let buffer_end = {
            let val = self.mem_read(Self::BDA_KB_BUFFER_END_ADDR) as u16
                | ((self.mem_read(Self::BDA_KB_BUFFER_END_ADDR + 1) as u16) << 8);
            if val == 0 {
                Self::BDA_KB_BUFFER_END_OFFSET
            } else {
                val
            }
        };

        // Validate and initialize head/tail if invalid
        let head_invalid =
            head_offset < buffer_start || head_offset >= buffer_end || (head_offset & 0x1) != 0;
        let tail_invalid =
            tail_offset < buffer_start || tail_offset >= buffer_end || (tail_offset & 0x1) != 0;

        if head_invalid || tail_invalid {
            // Initialize empty buffer: head = tail = buffer_start
            head_offset = buffer_start;
            tail_offset = buffer_start;

            // Write head and tail pointers back to BDA
            self.mem_write(Self::BDA_KB_BUFFER_HEAD_ADDR, (head_offset & 0xFF) as u8);
            self.mem_write(
                Self::BDA_KB_BUFFER_HEAD_ADDR + 1,
                ((head_offset >> 8) & 0xFF) as u8,
            );
            self.mem_write(Self::BDA_KB_BUFFER_TAIL_ADDR, (tail_offset & 0xFF) as u8);
            self.mem_write(
                Self::BDA_KB_BUFFER_TAIL_ADDR + 1,
                ((tail_offset >> 8) & 0xFF) as u8,
            );

            // Initialize buffer start/end pointers if not set
            if buffer_start == Self::BDA_KB_BUFFER_START_OFFSET
                && buffer_end == Self::BDA_KB_BUFFER_END_OFFSET
            {
                self.mem_write(Self::BDA_KB_BUFFER_START_ADDR, (buffer_start & 0xFF) as u8);
                self.mem_write(
                    Self::BDA_KB_BUFFER_START_ADDR + 1,
                    ((buffer_start >> 8) & 0xFF) as u8,
                );
                self.mem_write(Self::BDA_KB_BUFFER_END_ADDR, (buffer_end & 0xFF) as u8);
                self.mem_write(
                    Self::BDA_KB_BUFFER_END_ADDR + 1,
                    ((buffer_end >> 8) & 0xFF) as u8,
                );
            }
        }

        // Transfer all available keys from internal buffer to BDA buffer
        // We peek and remove from internal buffer, adding to BDA buffer
        while let Some(scancode) = self.cpu.memory.keyboard.peek_make_code() {
            let ascii = self.scancode_to_ascii(scancode);

            // Calculate next tail position
            let mut new_tail = tail_offset + 2;
            if new_tail >= buffer_end {
                new_tail = buffer_start; // Wrap around
            }

            // Check if buffer is full
            if new_tail == head_offset {
                // Buffer full - don't add more keys
                // In a real BIOS, this might beep
                break;
            }

            // Write scancode and ASCII to BDA buffer
            let addr = 0x400 + tail_offset as u32;
            self.mem_write(addr, ascii);
            self.mem_write(addr + 1, scancode);

            // Update tail pointer
            tail_offset = new_tail;
            self.mem_write(Self::BDA_KB_BUFFER_TAIL_ADDR, (tail_offset & 0xFF) as u8);
            self.mem_write(
                Self::BDA_KB_BUFFER_TAIL_ADDR + 1,
                ((tail_offset >> 8) & 0xFF) as u8,
            );

            // Remove from internal buffer now that it's in BDA
            self.cpu.memory.keyboard.read_scancode();

            emu_core::logging::log(LogCategory::Interrupts, LogLevel::Trace, || {
                format!(
                    "BDA KB Buffer: Added scancode=0x{:02X} ascii=0x{:02X} at offset 0x{:04X}",
                    scancode,
                    ascii,
                    tail_offset.wrapping_sub(2)
                )
            });
        }
    }

    /// INT 16h, AH=00h: Read keystroke (blocking)
    fn int16h_read_keystroke(&mut self) -> u32 {
        // Returns: AH = scan code, AL = ASCII character
        // Note: In a real BIOS, this would block until a key is available
        // We emulate blocking by halting the CPU until keyboard input arrives

        // Read from BDA keyboard buffer
        // Read current head and tail pointers
        let head_offset = self.mem_read(Self::BDA_KB_BUFFER_HEAD_ADDR) as u16
            | ((self.mem_read(Self::BDA_KB_BUFFER_HEAD_ADDR + 1) as u16) << 8);
        let tail_offset = self.mem_read(Self::BDA_KB_BUFFER_TAIL_ADDR) as u16
            | ((self.mem_read(Self::BDA_KB_BUFFER_TAIL_ADDR + 1) as u16) << 8);

        // Read buffer boundaries
        let buffer_start = {
            let val = self.mem_read(Self::BDA_KB_BUFFER_START_ADDR) as u16
                | ((self.mem_read(Self::BDA_KB_BUFFER_START_ADDR + 1) as u16) << 8);
            if val == 0 {
                Self::BDA_KB_BUFFER_START_OFFSET
            } else {
                val
            }
        };
        let buffer_end = {
            let val = self.mem_read(Self::BDA_KB_BUFFER_END_ADDR) as u16
                | ((self.mem_read(Self::BDA_KB_BUFFER_END_ADDR + 1) as u16) << 8);
            if val == 0 {
                Self::BDA_KB_BUFFER_END_OFFSET
            } else {
                val
            }
        };

        // Check if buffer is empty
        if head_offset == tail_offset {
            // No key yet: re-execute the call after waking up. From the
            // ROM stub the BIOS waits like a real one (STI; HLT) so IRQ 1
            // can fill the buffer; the inline fallback waits for the host.
            self.cpu.ip = self.cpu.ip.wrapping_sub(2);
            if self.hle_from_stub {
                self.cpu.flags |= 0x0200;
                self.cpu.halt_until_interrupt();
            } else {
                self.cpu.set_halted(true);
            }
            return 51;
        }

        // Read scancode and ASCII from buffer
        let addr = 0x400 + head_offset as u32;
        let ascii = self.mem_read(addr);
        let scancode = self.mem_read(addr + 1);

        // Advance head pointer
        let mut new_head = head_offset + 2;
        if new_head >= buffer_end {
            new_head = buffer_start; // Wrap around
        }
        self.mem_write(Self::BDA_KB_BUFFER_HEAD_ADDR, (new_head & 0xFF) as u8);
        self.mem_write(
            Self::BDA_KB_BUFFER_HEAD_ADDR + 1,
            ((new_head >> 8) & 0xFF) as u8,
        );

        // Log at trace level for debugging
        log(LogCategory::Interrupts, LogLevel::Trace, || {
            format!(
                "INT 16h AH=00h: Read scancode=0x{:02X} ascii=0x{:02X} '{}'",
                scancode,
                ascii,
                if (0x20..0x7F).contains(&ascii) {
                    ascii as char
                } else {
                    '?'
                }
            )
        });

        // AH = scan code, AL = ASCII character
        self.cpu.ax = ((scancode as u32) << 8) | (ascii as u32);

        // Ensure CPU is not halted when we return a key
        self.cpu.set_halted(false);
        51
    }

    /// INT 16h, AH=01h: Check for keystroke (non-blocking)
    fn int16h_check_keystroke(&mut self) -> u32 {
        // Returns: ZF = 1 if no key available, ZF = 0 if key available
        // If key available: AH = scan code, AL = ASCII character

        // Read from BDA keyboard buffer
        // Read current head and tail pointers
        let head_offset = self.mem_read(Self::BDA_KB_BUFFER_HEAD_ADDR) as u16
            | ((self.mem_read(Self::BDA_KB_BUFFER_HEAD_ADDR + 1) as u16) << 8);
        let tail_offset = self.mem_read(Self::BDA_KB_BUFFER_TAIL_ADDR) as u16
            | ((self.mem_read(Self::BDA_KB_BUFFER_TAIL_ADDR + 1) as u16) << 8);

        // Check if buffer is empty
        if head_offset == tail_offset {
            // No keys available
            self.set_zero_flag(true); // ZF = 1 (no key)
            self.cpu.ax = 0x0000u32;
        } else {
            // Key available - peek at it (don't remove from buffer)
            let addr = 0x400 + head_offset as u32;
            let ascii = self.mem_read(addr);
            let scancode = self.mem_read(addr + 1);

            // Set ZF = 0 (key available)
            self.set_zero_flag(false);

            // AH = scan code, AL = ASCII character
            self.cpu.ax = ((scancode as u32) << 8) | (ascii as u32);
        }

        51
    }

    /// INT 16h, AH=02h: Get shift flags
    fn int16h_get_shift_flags(&mut self) -> u32 {
        // Returns: AL = shift flags
        // Bit 0 = right shift, Bit 1 = left shift
        // Bit 2 = Ctrl, Bit 3 = Alt
        // Bit 4 = Scroll Lock, Bit 5 = Num Lock, Bit 6 = Caps Lock, Bit 7 = Insert
        let flags = self.cpu.memory.keyboard.get_shift_flags();
        self.cpu.ax = (self.cpu.ax & 0xFF00) | (flags as u32);
        51
    }

    /// Handle INT 20h - DOS: Program terminate
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int20h(&mut self) -> u32 {
        // Skip the INT 20h instruction (2 bytes: 0xCD 0x20)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Program terminate - for now, just halt
        // In a real DOS environment, this would return to COMMAND.COM
        // We could set a flag here to indicate program termination
        51
    }

    /// Handle INT 21h - DOS API
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int21h(&mut self) -> u32 {
        // Skip the INT 21h instruction (2 bytes: 0xCD 0x21)
        // We intercept before CPU executes it, so just advance IP past it
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        match ah {
            0x00 => self.int21h_terminate(),            // Program terminate
            0x01 => self.int21h_read_char_stdin(),      // Read character from stdin
            0x02 => self.int21h_write_char_stdout(),    // Write character to stdout
            0x06 => self.int21h_direct_console_io(),    // Direct console I/O
            0x07 => self.int21h_direct_stdin(),         // Direct stdin input (no echo)
            0x08 => self.int21h_stdin_no_echo(),        // Read stdin without echo
            0x09 => self.int21h_write_string(),         // Write string to stdout
            0x0A => self.int21h_buffered_input(),       // Buffered input
            0x0B => self.int21h_check_stdin(),          // Check stdin status
            0x25 => self.int21h_set_interrupt_vector(), // Set interrupt vector
            0x30 => self.int21h_get_dos_version(),      // Get DOS version
            0x35 => self.int21h_get_interrupt_vector(), // Get interrupt vector
            0x3C => self.int21h_create_file(),          // Create or truncate file
            0x3D => self.int21h_open_file(),            // Open existing file
            0x3E => self.int21h_close_file(),           // Close file handle
            0x3F => self.int21h_read_file(),            // Read from file or device
            0x40 => self.int21h_write_file(),           // Write to file or device
            0x48 => self.int21h_allocate_memory(),      // Allocate memory
            0x49 => self.int21h_free_memory(),          // Free memory
            0x4A => self.int21h_resize_memory(),        // Resize memory block
            0x4C => self.int21h_terminate_with_code(),  // Terminate with return code
            _ => {
                // Unsupported function - log and return
                self.log_stub_interrupt(0x21, Some(ah), "DOS API (unsupported subfunction)");
                51
            }
        }
    }

    /// INT 21h, AH=00h: Program terminate
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_terminate(&mut self) -> u32 {
        // Same as INT 20h
        51
    }

    /// INT 21h, AH=01h: Read character from stdin with echo
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_read_char_stdin(&mut self) -> u32 {
        // Returns: AL = character read
        // This function should block until a character is available
        // Use INT 16h AH=00h to get keyboard input

        // Save current AX
        let saved_ax = self.cpu.ax;

        // Call INT 16h AH=00h (read keystroke) to get character
        self.cpu.ax = 0x0000u32; // AH=00h
        self.int16h_read_keystroke();

        // Get the ASCII character from AL (INT 16h returns scancode in AH, ASCII in AL)
        let ascii = (self.cpu.ax & 0xFF) as u8;

        // Restore AH, keep AL with the character
        self.cpu.ax = (saved_ax & 0xFF00) | (ascii as u32);

        51
    }

    /// INT 21h, AH=02h: Write character to stdout
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_write_char_stdout(&mut self) -> u32 {
        // DL = character to write
        let ch = (self.cpu.dx & 0xFF) as u8;

        // Use INT 10h teletype output to display character
        // Save current AX
        let saved_ax = self.cpu.ax;
        self.cpu.ax = (self.cpu.ax & 0xFF00) | (ch as u32);
        self.int10h_teletype_output();
        self.cpu.ax = saved_ax;

        51
    }

    /// INT 21h, AH=06h: Direct console I/O
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_direct_console_io(&mut self) -> u32 {
        // DL = 0xFF: read character, else: write character
        let dl = (self.cpu.dx & 0xFF) as u8;

        if dl == 0xFF {
            // Read character - use INT 16h AH=01h to check for keystroke
            let saved_ax = self.cpu.ax;
            self.cpu.ax = 0x0100u32; // AH=01h (check keystroke)
            self.int16h_check_keystroke();

            // Check zero flag to see if key is available
            let key_available = (self.cpu.flags & 0x0040) == 0; // ZF=0 means key available

            if key_available {
                // Key is available - read it with INT 16h AH=00h
                self.cpu.ax = 0x0000u32; // AH=00h (read keystroke)
                self.int16h_read_keystroke();

                // Get ASCII character from AL
                let ascii = (self.cpu.ax & 0xFF) as u8;

                // Restore AH, keep AL with the character, set ZF=0
                self.cpu.ax = (saved_ax & 0xFF00) | (ascii as u32);
                self.set_zero_flag(false);
            } else {
                // No key available - return 0 and set ZF=1
                self.cpu.ax = saved_ax & 0xFF00;
                self.set_zero_flag(true);
            }
        } else {
            // Write character
            let saved_ax = self.cpu.ax;
            self.cpu.ax = (self.cpu.ax & 0xFF00) | (dl as u32);
            self.int10h_teletype_output();
            self.cpu.ax = saved_ax;
        }

        51
    }

    /// INT 21h, AH=07h: Direct stdin input without echo
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_direct_stdin(&mut self) -> u32 {
        // Returns: AL = character read (no echo)
        // This function should block until a character is available
        // Use INT 16h AH=00h to get keyboard input

        // Save current AX
        let saved_ax = self.cpu.ax;

        // Call INT 16h AH=00h (read keystroke) to get character
        self.cpu.ax = 0x0000u32; // AH=00h
        self.int16h_read_keystroke();

        // Get the ASCII character from AL
        let ascii = (self.cpu.ax & 0xFF) as u8;

        // Restore AH, keep AL with the character
        self.cpu.ax = (saved_ax & 0xFF00) | (ascii as u32);

        51
    }

    /// INT 21h, AH=08h: Read stdin without echo
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_stdin_no_echo(&mut self) -> u32 {
        // Returns: AL = character read (no echo)
        // This function should block until a character is available
        // Use INT 16h AH=00h to get keyboard input

        // Save current AX
        let saved_ax = self.cpu.ax;

        // Call INT 16h AH=00h (read keystroke) to get character
        self.cpu.ax = 0x0000u32; // AH=00h
        self.int16h_read_keystroke();

        // Get the ASCII character from AL
        let ascii = (self.cpu.ax & 0xFF) as u8;

        // Restore AH, keep AL with the character
        self.cpu.ax = (saved_ax & 0xFF00) | (ascii as u32);

        51
    }

    /// INT 21h, AH=09h: Write string to stdout
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_write_string(&mut self) -> u32 {
        // DS:DX = pointer to string (terminated by '$')
        let ds = self.cpu.ds as u32;
        let dx = self.cpu.dx;
        let string_addr = (ds << 4) + dx;

        // Read and display characters until '$'
        let mut offset = 0;
        loop {
            let ch = self.mem_read(string_addr + offset);
            if ch == b'$' {
                break;
            }

            // Use INT 10h teletype output
            let saved_ax = self.cpu.ax;
            self.cpu.ax = (self.cpu.ax & 0xFF00) | (ch as u32);
            self.int10h_teletype_output();
            self.cpu.ax = saved_ax;

            offset += 1;
            if offset > 1000 {
                // Safety limit to prevent infinite loops
                break;
            }
        }

        51
    }

    /// INT 21h, AH=0Ah: Buffered input
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_buffered_input(&mut self) -> u32 {
        // DS:DX = pointer to input buffer
        // Buffer format: [max_length, actual_length, ...characters...]
        // For now, just return empty input
        let ds = self.cpu.ds as u32;
        let dx = self.cpu.dx;
        let buffer_addr = (ds << 4) + dx;

        // Set actual length to 0
        self.mem_write(buffer_addr + 1, 0);

        51
    }

    /// INT 21h, AH=0Bh: Check stdin status
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_check_stdin(&mut self) -> u32 {
        // Returns: AL = 0xFF if character available, 0x00 if not
        // Use INT 16h AH=01h to check for keystroke

        // Save current AX
        let saved_ax = self.cpu.ax;

        // Call INT 16h AH=01h (check keystroke)
        self.cpu.ax = 0x0100u32; // AH=01h
        self.int16h_check_keystroke();

        // Check zero flag to see if key is available
        let key_available = (self.cpu.flags & 0x0040) == 0; // ZF=0 means key available

        // Set AL based on availability
        if key_available {
            self.cpu.ax = (saved_ax & 0xFF00) | 0xFF; // AL = 0xFF (character available)
        } else {
            self.cpu.ax = saved_ax & 0xFF00; // AL = 0x00 (no character)
        }

        51
    }

    /// INT 21h, AH=25h: Set interrupt vector
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_set_interrupt_vector(&mut self) -> u32 {
        // AL = interrupt number, DS:DX = new vector
        // For now, just acknowledge (interrupt vectors not fully emulated)
        51
    }

    /// INT 21h, AH=35h: Get interrupt vector
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_get_interrupt_vector(&mut self) -> u32 {
        // AL = interrupt number
        // Returns: ES:BX = interrupt vector
        // For now, return a dummy value
        self.cpu.es = 0x0000;
        self.cpu.bx = 0x0000u32;
        51
    }

    /// INT 21h, AH=30h: Get DOS version
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_get_dos_version(&mut self) -> u32 {
        // Returns: AL = major version, AH = minor version
        //          BH = OEM serial number (0xFF = MS-DOS)
        //          BL:CX = 24-bit user serial number (usually 0)

        // Report DOS 5.0 (most compatible version for older software)
        // MS-DOS 5.0 was released in 1991 and has excellent compatibility
        let major = 5u8;
        let minor = 0u8;

        self.cpu.ax = (major as u32) | ((minor as u32) << 8);
        self.cpu.bx = 0xFF00u32; // BH = 0xFF (MS-DOS), BL = 0x00
        self.cpu.cx = 0x0000u32; // User serial number = 0

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "INT 0x21 AH=0x30: Get DOS version - returning {}.{}",
                major, minor
            )
        });

        51
    }

    /// INT 21h, AH=48h: Allocate memory
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_allocate_memory(&mut self) -> u32 {
        // BX = number of paragraphs (16-byte blocks) to allocate
        // Returns: CF clear if success, AX = segment of allocated block
        //          CF set if error, AX = error code (07h = memory control blocks destroyed,
        //                                            08h = insufficient memory)
        //          BX = size of largest available block

        let requested_paragraphs = self.cpu.bx;

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "INT 0x21 AH=0x48: Allocate {} paragraphs ({} bytes)",
                requested_paragraphs,
                requested_paragraphs * 16
            )
        });

        // Simple allocation strategy: allocate memory above the program's data segment
        // This is a minimal fallback implementation for standalone programs (no DOS loaded).
        // When DOS is loaded, DOS handles INT 21h and this code is not executed.
        //
        // Note: This allocator never reclaims freed memory. Once NEXT_ALLOC_SEGMENT
        // reaches 0xA000, allocations fail even if memory was freed. This is acceptable
        // for the fallback use case, as programs running without DOS typically don't
        // perform complex memory management. For full DOS compatibility, boot real DOS.

        use std::sync::atomic::{AtomicU32, Ordering};
        static NEXT_ALLOC_SEGMENT: AtomicU32 = AtomicU32::new(0);

        // Lazily initialize allocation start on first use
        let mut allocated_segment = NEXT_ALLOC_SEGMENT.load(Ordering::Relaxed);
        if allocated_segment == 0 {
            // Start allocations above the program's data segment (DS) with a margin
            // to avoid colliding with the program's code and data.
            let program_segment = self.cpu.ds as u32;
            let mut start_segment = program_segment.saturating_add(0x100); // 4KB margin

            // Enforce bounds: stay clear of IVT/BDA/DOS structures (below 0x1000)
            // and below conventional memory limit (0xA000)
            if start_segment < 0x1000 {
                start_segment = 0x1000;
            }
            if start_segment >= 0xA000 {
                start_segment = 0x9F00; // Leave some room
            }

            // Atomically set the initial segment (only first caller wins)
            let _ = NEXT_ALLOC_SEGMENT.compare_exchange(
                0,
                start_segment,
                Ordering::Relaxed,
                Ordering::Relaxed,
            );
            allocated_segment = NEXT_ALLOC_SEGMENT.load(Ordering::Relaxed);
        }

        // Check if we have enough memory (conventional memory ends at 0xA000)
        // Use saturating_add to avoid overflow
        if allocated_segment >= 0xA000
            || allocated_segment.saturating_add(requested_paragraphs) > 0xA000
        {
            // Insufficient memory
            self.cpu.ax = 0x08; // Error code: insufficient memory
            self.cpu.bx = 0xA000u32.saturating_sub(allocated_segment); // Largest available block
            self.set_carry_flag(true);

            emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                "INT 0x21 AH=0x48: Insufficient memory".to_string()
            });
        } else {
            // Success
            self.cpu.ax = allocated_segment;
            self.set_carry_flag(false);

            // Advance allocation pointer
            NEXT_ALLOC_SEGMENT.store(
                allocated_segment.saturating_add(requested_paragraphs),
                Ordering::Relaxed,
            );

            emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                format!(
                    "INT 0x21 AH=0x48: Allocated segment 0x{:04X}",
                    allocated_segment
                )
            });
        }

        51
    }

    /// INT 21h, AH=49h: Free memory
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_free_memory(&mut self) -> u32 {
        // ES = segment of block to free
        // Returns: CF clear if success
        //          CF set if error, AX = error code (07h = memory control blocks destroyed,
        //                                            09h = invalid block address)

        let segment = self.cpu.es;

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!("INT 0x21 AH=0x49: Free memory at segment 0x{:04X}", segment)
        });

        // For our simple allocator, we don't actually track freed blocks
        // Just return success
        // A real implementation would maintain a linked list of free blocks
        self.set_carry_flag(false);

        51
    }

    /// INT 21h, AH=4Ah: Resize memory block
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_resize_memory(&mut self) -> u32 {
        // ES = segment of block to resize
        // BX = new size in paragraphs
        // Returns: CF clear if success
        //          CF set if error, AX = error code (07h = memory control blocks destroyed,
        //                                            08h = insufficient memory,
        //                                            09h = invalid block address)
        //          BX = maximum size available

        let segment = self.cpu.es;
        let new_size = self.cpu.bx;

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "INT 0x21 AH=0x4A: Resize memory at segment 0x{:04X} to {} paragraphs",
                segment, new_size
            )
        });

        // For our simple allocator, we always succeed
        // In reality, we would need to check if the new size fits and potentially move the block
        // Most programs use this to shrink their initial PSP allocation to make room for
        // child processes, which we don't need to worry about in this simple implementation
        self.set_carry_flag(false);

        51
    }

    /// INT 21h, AH=4Ch: Terminate with return code
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_terminate_with_code(&mut self) -> u32 {
        // AL = return code
        // For now, just halt like INT 20h
        51
    }

    /// INT 21h, AH=3Ch: Create or truncate file
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_create_file(&mut self) -> u32 {
        // DS:DX = pointer to ASCIIZ filename
        // CX = file attributes
        // Returns: CF clear if success, AX = file handle
        //          CF set if error, AX = error code (03h = path not found, 04h = no handles, 05h = access denied)

        // For now, return "path not found" error
        // In a real implementation, we would create the file on the mounted disk
        self.cpu.ax = (self.cpu.ax & 0xFF00) | 0x03; // Path not found
        self.set_carry_flag(true);
        51
    }

    /// INT 21h, AH=3Dh: Open existing file
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_open_file(&mut self) -> u32 {
        // DS:DX = pointer to ASCIIZ filename
        // AL = access mode (0 = read, 1 = write, 2 = read/write)
        // Returns: CF clear if success, AX = file handle
        //          CF set if error, AX = error code (02h = file not found, 03h = path not found, 04h = no handles, 05h = access denied, 0Ch = invalid access)

        // Read the filename from memory
        let ds = self.cpu.ds;
        let dx = self.cpu.dx;
        let mut filename = String::new();
        let mut offset = 0u16;
        loop {
            let addr = ((ds as u32) << 4) + (dx.wrapping_add(offset as u32));
            let byte = self.mem_read(addr);
            if byte == 0 {
                break;
            }
            filename.push(byte as char);
            offset = offset.wrapping_add(1);
            if offset > 255 {
                break; // Safety limit
            }
        }

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!("INT 0x21 AH=0x3D: Attempting to open file: '{}'", filename)
        });

        // Check if this is a DOS device name (case-insensitive)
        // Standard DOS devices: CON, PRN, AUX, NUL, COM1-4, LPT1-3, CLOCK$
        let filename_upper = filename.to_uppercase();
        let device_name = filename_upper
            .split(':')
            .next()
            .unwrap_or(&filename_upper)
            .trim();

        match device_name {
            "CON" => {
                // Console device - bidirectional (read and write)
                // Access mode: 0=read, 1=write, 2=read/write
                let access_mode = (self.cpu.ax & 0xFF) as u8;
                let handle = match access_mode {
                    0 => 0, // Read mode - stdin
                    1 => 1, // Write mode - stdout
                    2 => 1, // Read/Write mode - stdout (CON is bidirectional, use stdout as primary)
                    _ => 1, // Default to stdout
                };
                self.cpu.ax = handle;
                self.set_carry_flag(false); // Success

                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!(
                        "INT 0x21 AH=0x3D: Opened CON device, returning handle {} (access mode {})",
                        handle, access_mode
                    )
                });
            }
            "NUL" => {
                // Null device - all reads return EOF, all writes are discarded
                // Use handle 3 (stdaux) as a dummy handle for null device
                // Note: In this fallback implementation, handle 3 serves multiple purposes
                // Real DOS would use internal device driver chain for proper device handling
                self.cpu.ax = 3;
                self.set_carry_flag(false); // Success

                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    "INT 0x21 AH=0x3D: Opened NUL device, returning handle 3 (dummy)".to_string()
                });
            }
            "PRN" | "LPT1" | "LPT2" | "LPT3" => {
                // Printer device - use handle 4 (stdprn)
                self.cpu.ax = 4;
                self.set_carry_flag(false); // Success

                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!(
                        "INT 0x21 AH=0x3D: Opened printer device {}, returning handle 4",
                        device_name
                    )
                });
            }
            "AUX" | "COM1" | "COM2" | "COM3" | "COM4" => {
                // Serial/Auxiliary device - use handle 3 (stdaux)
                // Note: All serial devices map to the same handle in this simple fallback
                // Real DOS would use internal device driver chain for proper device handling
                self.cpu.ax = 3;
                self.set_carry_flag(false); // Success

                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!(
                        "INT 0x21 AH=0x3D: Opened serial device {}, returning handle 3",
                        device_name
                    )
                });
            }
            "CLOCK$" => {
                // Clock device (special) - treat as NUL for simplicity
                // Maps to handle 3 in this fallback implementation
                self.cpu.ax = 3;
                self.set_carry_flag(false); // Success

                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    "INT 0x21 AH=0x3D: Opened CLOCK$ device, returning handle 3 (dummy)".to_string()
                });
            }
            _ => {
                // Not a recognized device - treat as file (not supported)
                // Return "file not found" error
                self.cpu.ax = (self.cpu.ax & 0xFF00) | 0x02; // File not found
                self.set_carry_flag(true);

                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!("INT 0x21 AH=0x3D: File '{}' not found (not a device, file I/O not supported)", filename)
                });
            }
        }

        51
    }

    /// INT 21h, AH=3Eh: Close file handle
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_close_file(&mut self) -> u32 {
        // BX = file handle
        // Returns: CF clear if success
        //          CF set if error, AX = error code (06h = invalid handle)

        let handle = self.cpu.bx;

        // Standard handles (0-4) cannot be closed
        // File handles >= 5 are user files, but not supported yet
        if handle >= 5 {
            // Return "invalid handle" error since we don't support file I/O
            self.cpu.ax = DOS_ERROR_INVALID_HANDLE as u32;
            self.set_carry_flag(true);
        } else {
            // Standard handles: succeed but do nothing (can't close stdin/stdout/stderr)
            self.set_carry_flag(false);
        }
        51
    }

    /// INT 21h, AH=3Fh: Read from file or device
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_read_file(&mut self) -> u32 {
        // BX = file handle
        // CX = number of bytes to read
        // DS:DX = pointer to buffer
        // Returns: CF clear if success, AX = number of bytes read
        //          CF set if error, AX = error code (05h = access denied, 06h = invalid handle)

        let handle = self.cpu.bx;

        // Standard DOS file handles:
        // 0 = stdin, 1 = stdout, 2 = stderr, 3 = stdaux, 4 = stdprn
        // Handles >= 5 are user-opened files

        if handle >= 5 {
            // File handles >= 5 are not supported (no file system implementation yet)
            // Return "invalid handle" error
            self.cpu.ax = DOS_ERROR_INVALID_HANDLE as u32;
            self.set_carry_flag(true);
        } else {
            // Standard handles: return 0 bytes read (EOF)
            // This is correct behavior for stdin when no input is available
            self.cpu.ax = 0x0000u32; // 0 bytes read
            self.set_carry_flag(false);
        }
        51
    }

    /// INT 21h, AH=40h: Write to file or device
    #[allow(dead_code)] // Called from handle_int21h
    fn int21h_write_file(&mut self) -> u32 {
        // BX = file handle
        // CX = number of bytes to write
        // DS:DX = pointer to buffer
        // Returns: CF clear if success, AX = number of bytes written
        //          CF set if error, AX = error code (05h = access denied, 06h = invalid handle)

        let handle = self.cpu.bx;
        let cx = self.cpu.cx;

        // Standard DOS file handles:
        // 0 = stdin, 1 = stdout, 2 = stderr, 3 = stdaux, 4 = stdprn
        // Handles >= 5 are user-opened files

        if handle >= 5 {
            // File handles >= 5 are not supported (no file system implementation yet)
            // Return "invalid handle" error
            self.cpu.ax = DOS_ERROR_INVALID_HANDLE as u32;
            self.set_carry_flag(true);
        } else {
            // Standard handles: report all bytes written (but don't actually write)
            // Real implementation would write to console/device
            self.cpu.ax = cx; // Report all bytes written
            self.set_carry_flag(false);
        }
        51
    }

    /// Handle INT 05h - Print Screen / BOUND Exception
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int05h(&mut self) -> u32 {
        // Skip the INT 05h instruction (2 bytes: 0xCD 0x05)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Log stub call
        self.log_stub_interrupt(0x05, None, "Print Screen/BOUND Exception");

        // INT 05h is used for:
        // 1. Print Screen (Shift+PrtSc) - not implemented in emulator
        // 2. BOUND instruction exception - array bounds check failure
        // For now, just return (ignore the exception)
        51
    }

    /// Perform timer tick logic (increment BIOS timer counter)
    /// This is called by both software INT 08h and hardware timer interrupts
    fn do_timer_tick(&mut self) {
        // Increment the timer tick counter in BIOS data area
        // Timer ticks stored at 0x0040:0x006C (4 bytes, little-endian)
        let tick_addr = 0x046C;
        let mut ticks = self.mem_read(tick_addr) as u32;
        ticks |= (self.mem_read(tick_addr + 1) as u32) << 8;
        ticks |= (self.mem_read(tick_addr + 2) as u32) << 16;
        ticks |= (self.mem_read(tick_addr + 3) as u32) << 24;

        ticks = ticks.wrapping_add(1);

        // Check for midnight rollover (1573040 ticks = 24 hours at 18.2065 ticks/sec)
        if ticks >= 0x001800B0 {
            // 1573040 decimal = 0x1800B0
            ticks = 0;
            // Set midnight flag at 0x0040:0x0070
            self.mem_write(0x0470, 1);
        }

        // Write back the updated tick count
        self.mem_write(tick_addr, (ticks & 0xFF) as u8);
        self.mem_write(tick_addr + 1, ((ticks >> 8) & 0xFF) as u8);
        self.mem_write(tick_addr + 2, ((ticks >> 16) & 0xFF) as u8);
        self.mem_write(tick_addr + 3, ((ticks >> 24) & 0xFF) as u8);
    }

    /// Handle INT 08h - Timer Tick (System Timer) - SOFTWARE interrupt version
    /// Called when CPU executes INT 08h instruction
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int08h(&mut self) -> u32 {
        // Skip the INT 08h instruction (2 bytes: 0xCD 0x08)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Timer tick logic. INT 1Ch is chained by the ROM IRQ 0 handler
        // (bios::write_hle_code), which runs a real INT 1Ch instruction.
        self.do_timer_tick();

        51
    }

    /// Handle INT 09h - Keyboard Hardware Interrupt
    /// Called by keyboard hardware when a key is pressed or released
    #[allow(dead_code)] // Called dynamically based on interrupt number
                        // TODO: after exiting Windows 3.1 the shift flags at 0040:0017 stay set
                        // until Shift is pressed again (see TODO.md)
    fn handle_int09h(&mut self) -> u32 {
        // Skip the INT 09h instruction (2 bytes: 0xCD 0x09)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Log stub call (partial implementation)
        self.log_stub_interrupt(0x09, None, "Keyboard Hardware Interrupt (partial stub)");

        // Hardware keyboard interrupt
        // This is typically triggered by keyboard controller when a key is pressed
        // The BIOS interrupt handler would:
        // 1. Read scancode from keyboard port (60h)
        // 2. Convert to ASCII if printable
        // 3. Store in keyboard buffer at 0040:001Eh
        // 4. Update buffer pointers
        // 5. Send EOI to interrupt controller

        // For emulator, keyboard input is handled by INT 16h services
        // We just acknowledge the interrupt
        51
    }

    /// Handle INT 11h - Equipment List
    /// Returns equipment flags in AX
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int11h(&mut self) -> u32 {
        // Skip the INT 11h instruction (2 bytes: 0xCD 0x11)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Equipment list word format:
        // Bit 0: Floppy drive(s) installed
        // Bit 1: Math coprocessor installed
        // Bits 2-3: System RAM (00=16K, 01=32K, 10=48K, 11=64K+) - obsolete
        // Bits 4-5: Initial video mode (00=EGA/VGA, 01=CGA 40x25, 10=CGA 80x25, 11=MDA 80x25)
        // Bits 6-7: Number of floppy drives (00=1, 01=2, etc.) if bit 0 set
        // Bit 8: DMA installed (0=yes on PC/XT)
        // Bits 9-11: Number of serial ports
        // Bit 12: Game adapter installed
        // Bit 13: Serial printer installed (PCjr)
        // Bits 14-15: Number of parallel printers

        // Query actual system configuration
        let floppy_count = self.cpu.memory.floppy_count();
        let video_type = self.cpu.memory.video_adapter_type();

        // Build equipment flags dynamically
        let mut equipment_flags: u16 = 0;

        // Bit 0: Floppy drive(s) installed
        if floppy_count > 0 {
            equipment_flags |= 0b0000_0000_0000_0001;
        }

        // Bit 1: Math coprocessor - not emulated
        // equipment_flags |= 0b0000_0000_0000_0010; // Not set

        // Bits 2-3: System RAM (always 11 for 64K+)
        equipment_flags |= 0b0000_0000_0000_1100;

        // Bits 4-5: Initial video mode
        use crate::bus::VideoAdapterType;
        let video_mode_bits = match video_type {
            VideoAdapterType::None => 0b00, // Treat as EGA/VGA
            VideoAdapterType::Mda => 0b11,  // MDA 80x25
            VideoAdapterType::Cga => 0b10,  // CGA 80x25 color
            VideoAdapterType::Ega => 0b00,  // EGA
            VideoAdapterType::Vga => 0b00,  // VGA
        };
        equipment_flags |= (video_mode_bits << 4) as u16;

        // Bits 6-7: Number of floppy drives if bit 0 is set
        if floppy_count > 0 {
            let floppy_bits = ((floppy_count - 1) & 0b11) as u16;
            equipment_flags |= floppy_bits << 6;
        }

        // Bit 8: DMA installed (0 = yes, 1 = no) - we say no
        // equipment_flags |= 0b0000_0001_0000_0000; // Not set (DMA present)

        // Bits 9-11: Number of serial ports (COM1 and COM2)
        equipment_flags |= 0b0000_0100_0000_0000;

        // Bit 12: Game adapter - not installed
        // equipment_flags |= 0b0001_0000_0000_0000; // Not set

        // Bit 13: Serial printer - not installed
        // equipment_flags |= 0b0010_0000_0000_0000; // Not set

        // Bits 14-15: Number of parallel printers (1 printer)
        equipment_flags |= 0b0100_0000_0000_0000;

        self.cpu.ax = equipment_flags as u32;

        log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "INT 11h: Returning equipment word 0x{:04X} (floppy={}, video={:?})",
                equipment_flags, floppy_count, video_type
            )
        });

        51
    }

    /// Handle INT 12h - Get Memory Size
    /// Returns the amount of conventional memory in KB in AX
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int12h(&mut self) -> u32 {
        // Skip the INT 12h instruction (2 bytes: 0xCD 0x12)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get conventional memory size from bus (max 640KB)
        let memory_kb = self.cpu.memory.conventional_memory_kb() as u16;

        // Return conventional memory size in AX
        self.cpu.ax = memory_kb as u32;

        // Clear carry flag (success)
        self.set_carry_flag(false);

        51
    }

    /// Simulate INT instruction: push FLAGS, CS, IP and clear IF
    fn simulate_int_call(&mut self) {
        // Calculate return address (IP points to INT opcode, return is INT+2)
        let return_ip = self.cpu.ip.wrapping_add(2);

        // Push FLAGS
        let sp = self.cpu.sp.wrapping_sub(2);
        let ss = self.cpu.ss;
        let flags_addr = ((ss as u32) << 4) + sp;
        self.mem_write(flags_addr, (self.cpu.flags & 0xFF) as u8);
        self.mem_write(flags_addr + 1, ((self.cpu.flags >> 8) & 0xFF) as u8);
        self.cpu.sp = sp;

        // Clear IF flag to prevent nested interrupts (standard x86 INT behavior)
        const FLAG_IF: u32 = 0x0200;
        self.cpu.flags &= !FLAG_IF;

        // Push CS
        let sp = self.cpu.sp.wrapping_sub(2);
        let cs_addr = ((ss as u32) << 4) + sp;
        self.mem_write(cs_addr, (self.cpu.cs & 0xFF) as u8);
        self.mem_write(cs_addr + 1, ((self.cpu.cs >> 8) & 0xFF) as u8);
        self.cpu.sp = sp;

        // Push return IP
        let sp = self.cpu.sp.wrapping_sub(2);
        let ip_addr = ((ss as u32) << 4) + sp;
        self.mem_write(ip_addr, (return_ip & 0xFF) as u8);
        self.mem_write(ip_addr + 1, ((return_ip >> 8) & 0xFF) as u8);
        self.cpu.sp = sp;

        // Update IP to point past the INT instruction
        self.cpu.ip = return_ip;
    }

    /// Simulate IRET: pop IP, CS, FLAGS from stack
    fn simulate_iret(&mut self) {
        // Pop IP
        let sp = self.cpu.sp;
        let ss = self.cpu.ss;
        let ip_addr = ((ss as u32) << 4) + sp;
        let new_ip = self.mem_read(ip_addr) as u16 | ((self.mem_read(ip_addr + 1) as u16) << 8);
        self.cpu.sp = sp.wrapping_add(2);

        // Pop CS
        let sp = self.cpu.sp;
        let cs_addr = ((ss as u32) << 4) + sp;
        let new_cs = self.mem_read(cs_addr) as u16 | ((self.mem_read(cs_addr + 1) as u16) << 8);
        self.cpu.sp = sp.wrapping_add(2);

        // Pop FLAGS
        let sp = self.cpu.sp;
        let flags_addr = ((ss as u32) << 4) + sp;
        let new_flags =
            self.mem_read(flags_addr) as u16 | ((self.mem_read(flags_addr + 1) as u16) << 8);
        self.cpu.sp = sp.wrapping_add(2);

        // Update CPU state
        self.cpu.ip = new_ip as u32;
        self.cpu.cs = new_cs;
        // A 16-bit IRET leaves the upper EFLAGS (VM in virtual-8086 mode)
        self.cpu.flags = (self.cpu.flags & 0xFFFF_0000) | new_flags as u32;
    }

    /// Update FLAGS value on stack (for BIOS interrupts that need to return modified flags)
    /// This should be called after simulate_int_call() and before simulate_iret()
    /// to ensure the modified flags are returned to the caller.
    fn update_flags_on_stack(&mut self) {
        // FLAGS are at SP+4 (after IP and CS which are 2 bytes each)
        let ss = self.cpu.ss;
        let sp = self.cpu.sp.wrapping_add(4);
        let flags_addr = ((ss as u32) << 4) + sp;

        // Write current FLAGS to stack
        self.mem_write(flags_addr, (self.cpu.flags & 0xFF) as u8);
        self.mem_write(flags_addr + 1, ((self.cpu.flags >> 8) & 0xFF) as u8);
    }

    /// Handle INT 13h BIOS disk services
    fn handle_int13h(&mut self) -> u32 {
        // Simulate INT instruction: push FLAGS, CS, IP and advance past INT opcode
        self.simulate_int_call();

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        log(LogCategory::Bus, LogLevel::Trace, || {
            format!("INT 13h AH=0x{:02X}", ah)
        });

        // Execute the appropriate INT 13h function
        // These functions will set AX (status in AH) and carry flag
        let cycles = match ah {
            0x00 => self.int13h_reset(),
            0x01 => self.int13h_get_status(),
            0x02 => self.int13h_read_sectors(),
            0x03 => self.int13h_write_sectors(),
            0x04 => self.int13h_verify_sectors(),
            0x05 => self.int13h_format_track(),
            0x08 => self.int13h_get_drive_params(),
            0x15 => self.int13h_get_disk_type(),
            0x16 => self.int13h_get_disk_change_status(),
            0x17 => self.int13h_set_disk_type(),
            0x18 => self.int13h_set_media_type(),
            0x41 => self.int13h_check_extensions(),
            0x42 => self.int13h_extended_read(),
            0x43 => self.int13h_extended_write(),
            0x44 => self.int13h_extended_verify(),
            0x45 => self.int13h_lock_unlock(), // CD-ROM: Lock/unlock drive
            0x46 => self.int13h_eject_media(), // CD-ROM: Eject media
            0x47 => self.int13h_extended_seek(), // CD-ROM: Extended seek
            0x48 => self.int13h_get_extended_params(),
            0x4E => self.int13h_get_media_status(), // CD-ROM: Get media status
            _ => {
                log(LogCategory::Stubs, LogLevel::Warn, || {
                    format!("!!! UNSUPPORTED INT 13h function: AH=0x{:02X} !!!", ah)
                });
                // Unsupported function - set error in AH
                self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
                self.set_carry_flag(true);
                51 // Approximate INT instruction timing
            }
        };

        // Update FLAGS on stack to ensure modified flags are returned to caller
        // (INT 13h functions modify the carry flag to indicate success/error)
        self.update_flags_on_stack();

        // Simulate IRET to return from interrupt
        self.simulate_iret();

        cycles
    }

    /// INT 13h, AH=00h: Reset disk system
    fn int13h_reset(&mut self) -> u32 {
        // Get drive number from DL
        let _dl = (self.cpu.dx & 0xFF) as u8;

        // Reset the disk controller
        self.cpu.memory.disk_controller_mut().reset();

        // Clear AH (status = success)
        self.cpu.ax &= 0x00FF;

        // Clear carry flag (success)
        self.set_carry_flag(false);

        51 // Approximate INT instruction timing
    }

    /// INT 13h, AH=02h: Read sectors
    fn int13h_read_sectors(&mut self) -> u32 {
        use crate::disk::DiskRequest;

        // AL = number of sectors to read
        let count = (self.cpu.ax & 0xFF) as u8;

        // Validate count: must be < 128
        // NOTE: count=0 is valid and means "do nothing successfully" (used by DOS to test disk readiness)
        if count >= 128 {
            log(LogCategory::Bus, LogLevel::Debug, || {
                format!("INT 13h AH=02h: Invalid sector count={}", count)
            });
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid parameter
            self.set_carry_flag(true);
            return 51;
        }

        // Handle count=0 as a successful no-op (DOS uses this to check disk readiness)
        if count == 0 {
            self.cpu.ax &= 0x00FF; // AH=0 (success), AL=0 (sectors read)
            self.set_carry_flag(false);
            return 51;
        }

        // CH = cylinder (low 8 bits)
        // CL = sector number (bits 0-5), high 2 bits of cylinder (bits 6-7)
        let ch = ((self.cpu.cx >> 8) & 0xFF) as u8;
        let cl = (self.cpu.cx & 0xFF) as u8;
        let cylinder = ((cl as u16 & 0xC0) << 2) | (ch as u16);
        let sector = cl & 0x3F;

        // DH = head number
        let head = ((self.cpu.dx >> 8) & 0xFF) as u8;

        // DL = drive number
        let drive = (self.cpu.dx & 0xFF) as u8;

        // ES:BX = buffer address
        let buffer_seg = self.cpu.es;
        let buffer_offset = self.cpu.bx;

        // Check for 64KB boundary crossing and handle it by splitting the read
        let bytes_needed = (count as u32) * 512;
        if buffer_offset + bytes_needed > 0x10000 {
            log(LogCategory::Bus, LogLevel::Debug, || {
                format!(
                    "INT 13h AH=02h: Handling 64KB boundary crossing at ES:BX={:04X}:{:04X}, count={}",
                    buffer_seg, buffer_offset, count
                )
            });

            // Read data to temporary buffer
            let request = DiskRequest {
                drive,
                cylinder,
                head,
                sector,
                count,
            };

            let buffer_size = (count as usize) * 512;
            let mut buffer = vec![0u8; buffer_size];

            let status = self.cpu.memory.disk_read(&request, &mut buffer);
            if status != 0x00 {
                self.cpu.ax = (self.cpu.ax & 0x00FF) | ((status as u32) << 8);
                self.set_carry_flag(true);
                return 51;
            }

            // Write to memory with wrapping at 64KB boundary
            for (i, &byte) in buffer.iter().enumerate() {
                let offset = (buffer_offset as u16).wrapping_add(i as u16);
                self.cpu.write_byte(buffer_seg, offset, byte);
            }

            // Success - return sectors read in AL, AH=0
            self.cpu.ax = count as u32; // AH=0, AL=count
            self.set_carry_flag(false);
            return 51;
        }

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 13h AH=02h: count={}, C={}, H={}, S={}, drive=0x{:02X}, ES:BX={:04X}:{:04X}",
                count, cylinder, head, sector, drive, buffer_seg, buffer_offset
            )
        });

        // Create disk request
        let request = DiskRequest {
            drive,
            cylinder,
            head,
            sector,
            count,
        };

        // Prepare buffer
        let buffer_size = (count as usize) * 512;
        let mut buffer = vec![0u8; buffer_size];

        // Perform read using bus helper method
        let status = self.cpu.memory.disk_read(&request, &mut buffer);

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 13h AH=02h: Status=0x{:02X}, C={}, H={}, S={}, count={}, drive=0x{:02X}",
                status, cylinder, head, sector, count, drive
            )
        });
        // Copy buffer to memory at ES:BX
        if status == 0x00 {
            log(LogCategory::Bus, LogLevel::Debug, || {
                format!(
                    "INT 13h AH=02h: Starting to write {} bytes to memory...",
                    buffer.len()
                )
            });
            for (i, &byte) in buffer.iter().enumerate() {
                if i % 128 == 0 {
                    log(LogCategory::Bus, LogLevel::Debug, || {
                        format!("  Written {} / {} bytes...", i, buffer.len())
                    });
                }
                let offset = (buffer_offset as u16).wrapping_add(i as u16);
                self.cpu.write_byte(buffer_seg, offset, byte);
            }
            log(LogCategory::Bus, LogLevel::Debug, || {
                let mut result = format!(
                    "INT 13h AH=02h: Finished writing all {} bytes\n",
                    buffer.len()
                );

                // Verify the write by reading back the first 32 bytes
                result.push_str(&format!(
                    "INT 13h AH=02h: Verifying first 32 bytes at {:04X}:{:04X}:",
                    buffer_seg, buffer_offset
                ));
                for i in 0..32.min(buffer.len()) {
                    if i % 16 == 0 {
                        result.push_str(&format!("\n  {:04X}:", i));
                    }
                    let offset = (buffer_offset as u16).wrapping_add(i as u16);
                    let byte = self.cpu.read_byte(buffer_seg, offset);
                    result.push_str(&format!(" {:02X}", byte));
                }
                result
            });
        }

        // Set AH = status
        self.cpu.ax = (self.cpu.ax & 0x00FF) | ((status as u32) << 8);

        // Set carry flag based on status
        self.set_carry_flag(status != 0x00);

        // AL = number of sectors read (on success)
        if status == 0x00 {
            self.cpu.ax = (self.cpu.ax & 0xFF00) | (count as u32);

            // Note: INT 13h AH=02h does NOT modify ES:BX
            // The buffer pointer remains unchanged after the read
            // (unlike some other BIOS calls that advance pointers)
        }

        51 // Approximate INT instruction timing
    }

    /// INT 13h, AH=03h: Write sectors
    fn int13h_write_sectors(&mut self) -> u32 {
        use crate::disk::DiskRequest;

        // AL = number of sectors to write
        let count = (self.cpu.ax & 0xFF) as u8;

        // Validate count: must be < 128
        // NOTE: count=0 is valid and means "do nothing successfully"
        if count >= 128 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid parameter
            self.set_carry_flag(true);
            return 51;
        }

        // Handle count=0 as a successful no-op
        if count == 0 {
            self.cpu.ax &= 0x00FF; // AH=0 (success), AL=0 (sectors written)
            self.set_carry_flag(false);
            return 51;
        }

        // CH = cylinder (low 8 bits)
        // CL = sector number (bits 0-5), high 2 bits of cylinder (bits 6-7)
        let ch = ((self.cpu.cx >> 8) & 0xFF) as u8;
        let cl = (self.cpu.cx & 0xFF) as u8;
        let cylinder = ((cl as u16 & 0xC0) << 2) | (ch as u16);
        let sector = cl & 0x3F;

        // DH = head number
        let head = ((self.cpu.dx >> 8) & 0xFF) as u8;

        // DL = drive number
        let drive = (self.cpu.dx & 0xFF) as u8;

        // ES:BX = buffer address
        let buffer_seg = self.cpu.es;
        let buffer_offset = self.cpu.bx;

        // Read data from memory at ES:BX
        let buffer_size = (count as usize) * 512;
        let mut buffer = vec![0u8; buffer_size];
        for (i, byte) in buffer.iter_mut().enumerate() {
            let offset = (buffer_offset as u16).wrapping_add(i as u16);
            *byte = self.cpu.read_byte(buffer_seg, offset);
        }

        // Create disk request
        let request = DiskRequest {
            drive,
            cylinder,
            head,
            sector,
            count,
        };

        // Perform write using bus helper method
        let status = self.cpu.memory.disk_write(&request, &buffer);

        // Set AH = status
        self.cpu.ax = (self.cpu.ax & 0x00FF) | ((status as u32) << 8);

        // Set carry flag based on status
        self.set_carry_flag(status != 0x00);

        // AL = number of sectors written (on success)
        if status == 0x00 {
            self.cpu.ax = (self.cpu.ax & 0xFF00) | (count as u32);

            // Note: INT 13h AH=03h does NOT modify ES:BX
            // The buffer pointer remains unchanged after the write
            // (just like AH=02h read sectors)
        }

        51 // Approximate INT instruction timing
    }

    /// INT 13h, AH=08h: Get drive parameters
    fn int13h_get_drive_params(&mut self) -> u32 {
        use crate::disk::DiskController;

        // DL = drive number
        let drive = (self.cpu.dx & 0xFF) as u8;

        eprintln!(
            "INT 13h AH=08h: Get drive parameters for drive 0x{:02X}",
            drive
        );

        // Check if drive exists
        let drive_exists = if drive < 0x80 {
            // Floppy drive - check if floppy is mounted
            self.cpu.memory.has_floppy(drive)
        } else if drive == 0x80 {
            // Hard drive C: - check if hard drive is mounted
            self.cpu.memory.has_hard_drive()
        } else {
            // Hard drive D: or higher - not supported
            false
        };

        if !drive_exists {
            eprintln!("INT 13h AH=08h: Drive 0x{:02X} does not exist", drive);
            // Invalid drive - return error
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Get drive parameters
        if let Some((cylinders, sectors_per_track, heads)) =
            DiskController::get_drive_params(drive, self.cpu.memory.disk_image(drive))
        {
            eprintln!(
                "INT 13h AH=08h: Returning C={}, H={}, S={}",
                cylinders, heads, sectors_per_track
            );

            // BL = drive type (for floppies)
            if drive < 0x80 {
                self.cpu.bx = (self.cpu.bx & 0xFF00) | 0x04; // 1.44MB floppy
            } else {
                self.cpu.bx &= 0xFF00; // Hard drive
            }

            // CH = low 8 bits of maximum cylinder number
            // CL = sectors per track (bits 0-5), high 2 bits of cylinders (bits 6-7)
            let max_cylinder = cylinders - 1; // 0-based
            let ch = (max_cylinder & 0xFF) as u8;
            let cl_high = (((max_cylinder >> 8) & 0x03) << 6) as u8;
            let cl = cl_high | sectors_per_track;

            self.cpu.cx = ((ch as u32) << 8) | (cl as u32);

            // DH = maximum head number (0-based)
            // DL = number of drives of this type
            let num_drives = if drive < 0x80 {
                // Floppy drives: count floppy A and floppy B
                let mut count = 0u8;
                if self.cpu.memory.has_floppy(0x00) {
                    count += 1;
                }
                if self.cpu.memory.has_floppy(0x01) {
                    count += 1;
                }
                count
            } else {
                // Hard drives: read from BIOS Data Area at 0x0040:0x0075
                // If BDA is not initialized (0), count directly
                let bda_count = self.mem_read(BDA_HARD_DRIVE_COUNT);
                if bda_count > 0 {
                    bda_count
                } else if self.cpu.memory.has_hard_drive() {
                    1u8
                } else {
                    0u8
                }
            };
            self.cpu.dx = (((heads - 1) as u32) << 8) | (num_drives as u32);

            // ES:DI = pointer to the diskette parameter table in BIOS ROM
            // (F000:0250). Floppies only: for fixed disks the BIOS leaves
            // ES:DI alone and DOS (IO.SYS) relies on that.
            if drive < 0x80 {
                self.cpu.es = 0xF000;
                self.cpu.di = 0x0250u32;
            }

            // AH = 0 (success)
            self.cpu.ax &= 0x00FF;

            // Clear carry flag (success)
            self.set_carry_flag(false);
        } else {
            // Invalid drive
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
        }

        51 // Approximate INT instruction timing
    }

    /// INT 13h, AH=01h: Get disk status
    fn int13h_get_status(&mut self) -> u32 {
        // DL = drive number
        let _drive = (self.cpu.dx & 0xFF) as u8;

        // Return last status from disk controller
        let status = self.cpu.memory.disk_controller().status();

        // AH = status
        self.cpu.ax = (self.cpu.ax & 0x00FF) | ((status as u32) << 8);

        // Clear carry flag if status is 0, set if error
        self.set_carry_flag(status != 0x00);

        51
    }

    /// INT 13h, AH=04h: Verify sectors
    fn int13h_verify_sectors(&mut self) -> u32 {
        // AL = number of sectors to verify
        let count = (self.cpu.ax & 0xFF) as u8;

        // Parse CHS parameters (same as read/write)
        let ch = ((self.cpu.cx >> 8) & 0xFF) as u8;
        let cl = (self.cpu.cx & 0xFF) as u8;
        let _cylinder = ((cl as u16 & 0xC0) << 2) | (ch as u16);
        let _sector = cl & 0x3F;
        let _head = ((self.cpu.dx >> 8) & 0xFF) as u8;
        let _drive = (self.cpu.dx & 0xFF) as u8;

        // For now, always succeed (verification is implicit in read operations)
        // In a real system, this would read sectors and verify ECC/checksums

        // AH = 0 (success)
        self.cpu.ax &= 0x00FF;

        // AL = number of sectors verified
        self.cpu.ax = (self.cpu.ax & 0xFF00) | (count as u32);

        // Clear carry flag (success)
        self.set_carry_flag(false);

        51
    }

    /// INT 13h, AH=05h: Format track
    fn int13h_format_track(&mut self) -> u32 {
        // AL = number of sectors to format
        let _count = (self.cpu.ax & 0xFF) as u8;

        // Parse CHS parameters
        let ch = ((self.cpu.cx >> 8) & 0xFF) as u8;
        let cl = (self.cpu.cx & 0xFF) as u8;
        let _cylinder = ((cl as u16 & 0xC0) << 2) | (ch as u16);
        let _head = ((self.cpu.dx >> 8) & 0xFF) as u8;
        let drive = (self.cpu.dx & 0xFF) as u8;

        // ES:BX = pointer to address field buffer
        // Each entry is 4 bytes: C, H, S, N (cylinder, head, sector, sector size code)

        // For now, just mark track as formatted (fill with zeros in a real implementation)
        // This is a destructive operation that would write sector headers

        if drive < 0x80 {
            // Floppy: format succeeds
            self.cpu.ax &= 0x00FF; // AH = 0 (success)
            self.set_carry_flag(false);
        } else {
            // Hard drive: format not typically supported via this function
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Error
            self.set_carry_flag(true);
        }

        51
    }

    /// INT 13h, AH=15h: Get disk type
    fn int13h_get_disk_type(&mut self) -> u32 {
        use crate::disk::DiskController;

        // DL = drive number
        let drive = (self.cpu.dx & 0xFF) as u8;

        if drive < 0x80 {
            // Floppy drive: A: and B: exist whether or not a diskette is inserted
            if drive < 2 {
                // AH = 02h: diskette drive with change-line support (see AH=16h)
                self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x02 << 8);
                self.set_carry_flag(false);
            } else {
                // AH = 00h (no such drive)
                self.cpu.ax &= 0x00FF;
                self.set_carry_flag(false);
            }
        } else {
            // Hard drive
            // Check if hard drive exists (only drive 0x80 supported)
            if drive != 0x80 || !self.cpu.memory.has_hard_drive() {
                // No such drive
                self.cpu.ax &= 0x00FF; // AH = 00h (no such drive)
                self.set_carry_flag(false);
                return 51;
            }

            if let Some((cylinders, sectors_per_track, heads)) =
                DiskController::get_drive_params(drive, self.cpu.memory.disk_image(drive))
            {
                // AH = 03h (fixed disk)
                self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x03 << 8);

                // CX:DX = number of sectors
                let total_sectors = cylinders as u32 * sectors_per_track as u32 * heads as u32;
                self.cpu.cx = (total_sectors >> 16) & 0xFFFF;
                self.cpu.dx = total_sectors & 0xFFFF;

                self.set_carry_flag(false);
            } else {
                // No such drive
                self.cpu.ax &= 0x00FF;
                self.set_carry_flag(false);
            }
        }

        51
    }

    /// INT 13h, AH=16h: Get disk change status (floppies only)
    fn int13h_get_disk_change_status(&mut self) -> u32 {
        // DL = drive number
        let drive = (self.cpu.dx & 0xFF) as u8;

        if drive < 0x80 {
            // Floppy drive: AH=06h/CF=1 if the diskette was changed (or none is
            // inserted), otherwise AH=00h/CF=0.
            if self.cpu.memory.take_floppy_changed(drive) {
                self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x06 << 8);
                self.set_carry_flag(true);
            } else {
                self.cpu.ax &= 0x00FF;
                self.set_carry_flag(false);
            }
        } else {
            // Function not valid for hard drives
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
        }

        51
    }

    /// INT 13h, AH=17h: Set Disk Type (PS/2)
    /// This function sets the disk type for a floppy drive
    fn int13h_set_disk_type(&mut self) -> u32 {
        // DL = drive number (00h-7Fh for floppies)
        let drive = (self.cpu.dx & 0xFF) as u8;

        // AL = disk type:
        //   00h = no disk in drive
        //   01h = floppy disk, no change detection
        //   02h = floppy disk, change detection supported
        //   03h = high-capacity floppy (2.88MB)
        let al = (self.cpu.ax & 0xFF) as u8;

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 13h AH=17h: Set disk type for drive 0x{:02X}, type=0x{:02X}",
                drive, al
            )
        });

        // Only valid for floppy drives (0x00-0x7F)
        if drive >= 0x80 {
            // Not valid for hard drives
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Check if floppy drive exists
        if !self.cpu.memory.has_floppy(drive) {
            // Drive not ready
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x80 << 8); // Timeout/not ready
            self.set_carry_flag(true);
            return 51;
        }

        // Validate disk type
        if al > 0x03 {
            // Invalid disk type
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x0C << 8); // Media type not found
            self.set_carry_flag(true);
            return 51;
        }

        // Success - disk type set (we don't actually change anything internally)
        // AH = 0 (success)
        self.cpu.ax &= 0x00FF;

        // Clear carry flag (success)
        self.set_carry_flag(false);

        log(LogCategory::Bus, LogLevel::Debug, || {
            "INT 13h AH=17h: Success - disk type set".to_string()
        });

        51
    }

    /// INT 13h, AH=18h: Set Media Type for Format (PS/2 and later)
    /// This function is used by DOS FORMAT to prepare a floppy drive for formatting
    fn int13h_set_media_type(&mut self) -> u32 {
        use crate::bios::DISK_PARAMETER_TABLE_OFFSET;

        // DL = drive number (00h-7Fh for floppies)
        let drive = (self.cpu.dx & 0xFF) as u8;

        // CH = lower 8 bits of track number (usually number of tracks)
        let ch = ((self.cpu.cx >> 8) & 0xFF) as u8;

        // CL = sectors per track
        let cl = (self.cpu.cx & 0xFF) as u8;

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 13h AH=18h: Set media type for drive 0x{:02X}, tracks={}, sectors={}",
                drive, ch, cl
            )
        });

        // Only valid for floppy drives (0x00-0x7F)
        if drive >= 0x80 {
            // Not valid for hard drives
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Check if floppy drive exists
        if !self.cpu.memory.has_floppy(drive) {
            // Drive not ready
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x80 << 8); // Timeout/not ready
            self.set_carry_flag(true);
            return 51;
        }

        // Validate media type based on tracks and sectors
        // Common formats:
        // - 40 tracks, 9 sectors = 360K (5.25" DD)
        // - 80 tracks, 9 sectors = 720K (3.5" DD)
        // - 80 tracks, 15 sectors = 1.2M (5.25" HD)
        // - 80 tracks, 18 sectors = 1.44M (3.5" HD)
        let is_valid_format =
            matches!((ch, cl), (40, 9) | (80, 9) | (80, 15) | (80, 18) | (80, 36));

        if !is_valid_format {
            // Media type not supported
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x0C << 8); // Media type not found
            self.set_carry_flag(true);
            return 51;
        }

        // Success - return pointer to Disk Base Table (DBT) in ES:DI
        // The DBT is the same as the Disk Parameter Table (DPT) in BIOS ROM at F000:0250
        // This table contains format parameters (step rate, head settle time, etc.)

        // Set ES:DI to point to the DPT in BIOS ROM
        self.cpu.es = 0xF000; // BIOS segment
        self.cpu.di = DISK_PARAMETER_TABLE_OFFSET as u32; // DPT offset (0x0250)

        // Clear AH (status = success)
        self.cpu.ax &= 0x00FF;

        // Clear carry flag (success)
        self.set_carry_flag(false);

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 13h AH=18h: Success - returning DBT pointer ES:DI = {:04X}:{:04X}",
                self.cpu.es, self.cpu.di
            )
        });

        51
    }

    /// INT 13h, AH=41h: Check extensions present (Extended INT 13h)
    fn int13h_check_extensions(&mut self) -> u32 {
        // BX = 0x55AA (signature)
        // DL = drive number

        let bx = self.cpu.bx;
        let _drive = (self.cpu.dx & 0xFF) as u8;

        if bx == 0x55AA {
            // Extended INT 13h supported for all drives (floppy and hard disk)
            // Modern BIOS implementations support extensions for both drive types
            // BX = 0xAA55 (signature)
            self.cpu.bx = 0xAA55u32;

            // AH = major version (01h = 1.x, 20h = 2.0, 21h = 2.1, 30h = 3.0)
            // Let's report version 3.0 (full EDD 3.0 support)
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x30 << 8);

            // CX = API subset support bitmap
            // Bit 0 = extended disk access functions (AH=42h-44h, 47h, 48h)
            // Bit 1 = removable drive controller functions (AH=45h, 46h, 48h, 49h, INT 15h AH=52h)
            // Bit 2 = enhanced disk drive (EDD) support (AH=48h)
            // We support bits 0 and 2
            self.cpu.cx = 0x0001 | 0x0004; // Bit 0 (extended access) + Bit 2 (EDD)

            self.set_carry_flag(false);
        } else {
            // Extensions not supported or invalid parameters (invalid BX signature)
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Error
            self.set_carry_flag(true);
        }

        51
    }

    /// INT 13h, AH=42h: Extended Read (LBA)
    fn int13h_extended_read(&mut self) -> u32 {
        // DS:SI = pointer to Disk Address Packet (DAP)
        // DL = drive number

        let drive = (self.cpu.dx & 0xFF) as u8;
        let ds = self.cpu.ds;
        let si = self.cpu.si;

        // Read DAP structure from memory
        let dap_addr = ((ds as u32) << 4) + si;

        // DAP structure:
        // Offset 0: Size of DAP (10h or 18h)
        // Offset 1: Reserved (0)
        // Offset 2-3: Number of blocks to transfer (word)
        // Offset 4-7: Transfer buffer (segment:offset)
        // Offset 8-15: Starting absolute block number (LBA, qword)

        let dap_size = self.mem_read(dap_addr);
        if dap_size < 0x10 {
            // Invalid DAP size
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Error
            self.set_carry_flag(true);
            return 51;
        }

        let num_sectors =
            u16::from_le_bytes([self.mem_read(dap_addr + 2), self.mem_read(dap_addr + 3)]);

        let buffer_offset =
            u16::from_le_bytes([self.mem_read(dap_addr + 4), self.mem_read(dap_addr + 5)]);

        let buffer_segment =
            u16::from_le_bytes([self.mem_read(dap_addr + 6), self.mem_read(dap_addr + 7)]);

        // Read LBA (64-bit, but we only support 32-bit LBA for now)
        let lba = u32::from_le_bytes([
            self.mem_read(dap_addr + 8),
            self.mem_read(dap_addr + 9),
            self.mem_read(dap_addr + 10),
            self.mem_read(dap_addr + 11),
        ]);

        // Read sectors using LBA
        let buffer_size = (num_sectors as usize) * 512;
        let mut buffer = vec![0u8; buffer_size];

        // Perform LBA read
        let status = self
            .cpu
            .memory
            .disk_read_lba(drive, lba, num_sectors as u8, &mut buffer);

        // Copy to memory at buffer_segment:buffer_offset
        if status == 0x00 {
            for (i, &byte) in buffer.iter().enumerate() {
                let offset = buffer_offset.wrapping_add(i as u16);
                self.cpu.write_byte(buffer_segment, offset, byte);
            }

            // Update DAP with actual number of sectors transferred
            self.mem_write(dap_addr + 2, (num_sectors & 0xFF) as u8);
            self.mem_write(dap_addr + 3, ((num_sectors >> 8) & 0xFF) as u8);
        }

        // Set return values according to INT 13h Extensions specification
        // On success: AH = 0x00, AL = number of sectors transferred, CF = 0
        // On error: AH = error code, AL = undefined, CF = 1
        if status == 0x00 {
            // Success: Set AX = (AH=0x00, AL=sectors_transferred)
            // Clear high bits and set only the low 16 bits
            self.cpu.ax = (self.cpu.ax & 0xFFFF0000) | (num_sectors as u32 & 0xFFFF);
            self.set_carry_flag(false);
        } else {
            // Error: AH = status code, preserve AL, set CF
            eprintln!("INT 13h AH=0x42: ERROR status=0x{:02X}", status);
            self.cpu.ax = (self.cpu.ax & 0x00FF) | ((status as u32) << 8);
            self.set_carry_flag(true);
        }

        51
    }

    /// INT 13h, AH=43h: Extended Write (LBA)
    fn int13h_extended_write(&mut self) -> u32 {
        // AL = write flags (bit 0: verify after write)
        // DS:SI = pointer to Disk Address Packet (DAP)
        // DL = drive number

        let drive = (self.cpu.dx & 0xFF) as u8;
        let ds = self.cpu.ds;
        let si = self.cpu.si;
        let _verify = (self.cpu.ax & 0x01) != 0;

        // Read DAP structure
        let dap_addr = ((ds as u32) << 4) + si;

        let dap_size = self.mem_read(dap_addr);
        if dap_size < 0x10 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8);
            self.set_carry_flag(true);
            return 51;
        }

        let num_sectors =
            u16::from_le_bytes([self.mem_read(dap_addr + 2), self.mem_read(dap_addr + 3)]);

        let buffer_offset =
            u16::from_le_bytes([self.mem_read(dap_addr + 4), self.mem_read(dap_addr + 5)]);

        let buffer_segment =
            u16::from_le_bytes([self.mem_read(dap_addr + 6), self.mem_read(dap_addr + 7)]);

        let lba = u32::from_le_bytes([
            self.mem_read(dap_addr + 8),
            self.mem_read(dap_addr + 9),
            self.mem_read(dap_addr + 10),
            self.mem_read(dap_addr + 11),
        ]);

        // Read data from memory
        let buffer_size = (num_sectors as usize) * 512;
        let mut buffer = vec![0u8; buffer_size];
        for (i, byte) in buffer.iter_mut().enumerate() {
            let offset = buffer_offset.wrapping_add(i as u16);
            *byte = self.cpu.read_byte(buffer_segment, offset);
        }

        // Perform LBA write
        let status = self
            .cpu
            .memory
            .disk_write_lba(drive, lba, num_sectors as u8, &buffer);

        // Set return values
        // AH = status, AL = sectors transferred
        if status == 0x00 {
            // Success: AL = sectors transferred, AH = 0
            self.cpu.ax = (num_sectors & 0xFF) as u32;
        } else {
            // Error: AH = status code, AL preserved
            self.cpu.ax = (self.cpu.ax & 0x00FF) | ((status as u32) << 8);
        }
        self.set_carry_flag(status != 0x00);

        51
    }

    /// INT 13h, AH=44h: Extended Verify (LBA)
    fn int13h_extended_verify(&mut self) -> u32 {
        // DS:SI = pointer to Disk Address Packet
        // DL = drive number

        let ds = self.cpu.ds;
        let si = self.cpu.si;

        let dap_addr = ((ds as u32) << 4) + si;

        let dap_size = self.mem_read(dap_addr);
        if dap_size < 0x10 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8);
            self.set_carry_flag(true);
            return 51;
        }

        let num_sectors =
            u16::from_le_bytes([self.mem_read(dap_addr + 2), self.mem_read(dap_addr + 3)]);

        // For verify, we just report success without actually reading
        // In a real system, this would read and verify sectors

        // AH = 0 (success), AL = number of sectors verified (low byte)
        self.cpu.ax = (num_sectors & 0xFF) as u32;
        self.set_carry_flag(false);

        51
    }

    /// INT 13h, AH=48h: Get Extended Drive Parameters
    fn int13h_get_extended_params(&mut self) -> u32 {
        use crate::disk::DiskController;

        // DS:SI = pointer to result buffer
        // DL = drive number

        let drive = (self.cpu.dx & 0xFF) as u8;
        let ds = self.cpu.ds;
        let si = self.cpu.si;

        // Get drive parameters
        if let Some((cylinders, sectors_per_track, heads)) =
            DiskController::get_drive_params(drive, self.cpu.memory.disk_image(drive))
        {
            let buffer_addr = ((ds as u32) << 4) + si;

            // Read buffer size from first word
            let buffer_size =
                u16::from_le_bytes([self.mem_read(buffer_addr), self.mem_read(buffer_addr + 1)]);

            if buffer_size < 0x1A {
                // Buffer too small
                self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8);
                self.set_carry_flag(true);
                return 51;
            }

            // Fill in EDD 1.x structure (26 bytes minimum)
            // Offset 0-1: Buffer size (word)
            self.mem_write(buffer_addr, 0x1A); // Size = 26 bytes
            self.mem_write(buffer_addr + 1, 0x00);

            // Offset 2-3: Information flags (word)
            // Bit 0: DMA boundary errors handled transparently
            // Bit 1: geometry is valid (CHS)
            // Bit 2: removable media
            self.mem_write(buffer_addr + 2, 0x02); // Geometry valid
            self.mem_write(buffer_addr + 3, 0x00);

            // Offset 4-7: Number of physical cylinders (dword)
            let cyl_bytes = (cylinders as u32).to_le_bytes();
            self.mem_write(buffer_addr + 4, cyl_bytes[0]);
            self.mem_write(buffer_addr + 5, cyl_bytes[1]);
            self.mem_write(buffer_addr + 6, cyl_bytes[2]);
            self.mem_write(buffer_addr + 7, cyl_bytes[3]);

            // Offset 8-11: Number of physical heads (dword)
            let head_bytes = (heads as u32).to_le_bytes();
            self.mem_write(buffer_addr + 8, head_bytes[0]);
            self.mem_write(buffer_addr + 9, head_bytes[1]);
            self.mem_write(buffer_addr + 10, head_bytes[2]);
            self.mem_write(buffer_addr + 11, head_bytes[3]);

            // Offset 12-15: Number of physical sectors per track (dword)
            let spt_bytes = (sectors_per_track as u32).to_le_bytes();
            self.mem_write(buffer_addr + 12, spt_bytes[0]);
            self.mem_write(buffer_addr + 13, spt_bytes[1]);
            self.mem_write(buffer_addr + 14, spt_bytes[2]);
            self.mem_write(buffer_addr + 15, spt_bytes[3]);

            // Offset 16-23: Total number of sectors (qword)
            let total_sectors = cylinders as u64 * heads as u64 * sectors_per_track as u64;
            let total_bytes = total_sectors.to_le_bytes();
            for i in 0..8 {
                self.mem_write(buffer_addr + 16 + i, total_bytes[i as usize]);
            }

            // Offset 24-25: Bytes per sector (word)
            self.mem_write(buffer_addr + 24, 0x00); // 512 bytes
            self.mem_write(buffer_addr + 25, 0x02);

            // AH = 0 (success)
            self.cpu.ax &= 0x00FF;
            self.set_carry_flag(false);
        } else {
            // Invalid drive
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8);
            self.set_carry_flag(true);
        }

        51
    }

    /// INT 13h, AH=45h: Lock/unlock drive (CD-ROM)
    fn int13h_lock_unlock(&mut self) -> u32 {
        // AL = 0: unlock drive, 1: lock drive
        // DL = drive number
        let al = (self.cpu.ax & 0xFF) as u8;
        let drive = (self.cpu.dx & 0xFF) as u8;

        // Only valid for CD-ROM drives (0xE0+)
        if drive < 0xE0 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Check if CD-ROM is mounted
        if !self.cpu.memory.has_cdrom() {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0xAA << 8); // Drive not ready
            self.set_carry_flag(true);
            return 51;
        }

        // Lock/unlock operation - we always succeed (emulator doesn't prevent ejection)
        // AL = 0 (unlock) or 1 (lock)
        if al <= 1 {
            // Success
            self.cpu.ax &= 0x00FF; // AH = 0 (success)
            self.set_carry_flag(false);

            // Return lock status in AL (reflect requested state)
            self.cpu.ax = (self.cpu.ax & 0xFF00) | (al as u32);
        } else {
            // Invalid subfunction
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8);
            self.set_carry_flag(true);
        }

        51
    }

    /// INT 13h, AH=46h: Eject media (CD-ROM)
    fn int13h_eject_media(&mut self) -> u32 {
        // AL = 0: eject media, 1: load media
        // DL = drive number
        let al = (self.cpu.ax & 0xFF) as u8;
        let drive = (self.cpu.dx & 0xFF) as u8;

        // Only valid for CD-ROM drives (0xE0+)
        if drive < 0xE0 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // For emulator, we don't physically eject
        // This is a stub that returns success
        match al {
            0x00 => {
                // Eject media - report success
                self.cpu.ax &= 0x00FF; // AH = 0 (success)
                self.set_carry_flag(false);
            }
            0x01 => {
                // Load media - report success
                self.cpu.ax &= 0x00FF; // AH = 0 (success)
                self.set_carry_flag(false);
            }
            _ => {
                // Invalid subfunction
                self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8);
                self.set_carry_flag(true);
            }
        }

        51
    }

    /// INT 13h, AH=47h: Extended seek (CD-ROM)
    fn int13h_extended_seek(&mut self) -> u32 {
        // DS:SI = pointer to disk address packet
        // DL = drive number

        let drive = (self.cpu.dx & 0xFF) as u8;

        // Only valid for CD-ROM drives (0xE0+)
        if drive < 0xE0 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Check if CD-ROM is mounted
        if !self.cpu.memory.has_cdrom() {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0xAA << 8); // Drive not ready
            self.set_carry_flag(true);
            return 51;
        }

        // Read disk address packet
        let ds = self.cpu.ds;
        let si = self.cpu.si;
        let packet_addr = ((ds as u32) << 4) + si;

        // Packet structure:
        // Offset 0: Packet size (1 byte)
        // Offset 1: Reserved (1 byte)
        // Offset 2-3: Number of blocks to transfer (2 bytes) - unused for seek
        // Offset 4-7: Transfer buffer address (4 bytes) - unused for seek
        // Offset 8-15: Starting absolute block number (8 bytes)

        let _packet_size = self.mem_read(packet_addr);

        // For seek operation, we just validate the request and return success
        // The actual seek is implicit in the next read operation
        self.cpu.ax &= 0x00FF; // AH = 0 (success)
        self.set_carry_flag(false);

        51
    }

    /// INT 13h, AH=4Eh: Get media status (CD-ROM)
    fn int13h_get_media_status(&mut self) -> u32 {
        // DL = drive number
        // Returns: AL = media status

        let drive = (self.cpu.dx & 0xFF) as u8;

        // Only valid for CD-ROM drives (0xE0+)
        if drive < 0xE0 {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Check if CD-ROM is mounted
        let media_status = if self.cpu.memory.has_cdrom() {
            // Media present, door closed, no change
            0x02 // Door closed, media present
        } else {
            // No media
            0x00 // Door open or no media
        };

        // Return status in AL
        self.cpu.ax = (self.cpu.ax & 0xFF00) | (media_status as u32);

        // AH = 0 (success) - already set by the operation above clearing the high byte
        self.set_carry_flag(false);

        51
    }

    /// Set or clear the carry flag
    fn set_carry_flag(&mut self, value: bool) {
        const FLAG_CF: u32 = 0x0001;
        if value {
            self.cpu.flags |= FLAG_CF;
        } else {
            self.cpu.flags &= !FLAG_CF;
        }
    }

    /// Get the carry flag value
    #[allow(dead_code)] // Used in tests
    fn get_carry_flag(&self) -> bool {
        const FLAG_CF: u32 = 0x0001;
        (self.cpu.flags & FLAG_CF) != 0
    }

    /// Set or clear the zero flag
    fn set_zero_flag(&mut self, value: bool) {
        const FLAG_ZF: u32 = 0x0040;
        if value {
            self.cpu.flags |= FLAG_ZF;
        } else {
            self.cpu.flags &= !FLAG_ZF;
        }
    }

    /// Check if an interrupt vector has been overridden by DOS/OS
    ///
    /// Returns true if the OS has installed its own handler (vector doesn't point to BIOS ROM).
    /// Returns false if the vector still points to BIOS ROM (F000:xxxx) or is uninitialized (0000:0000).
    ///
    /// # Arguments
    /// * `int_num` - The interrupt number (0x00-0xFF)
    fn is_interrupt_overridden(&self, int_num: u8) -> bool {
        // Calculate vector table offset (int_num * 4)
        let vector_offset = (int_num as u32) * 4;

        // Read offset (low word) and segment (high word) from interrupt vector table
        let offset =
            self.mem_read(vector_offset) as u16 | ((self.mem_read(vector_offset + 1) as u16) << 8);
        let segment = self.mem_read(vector_offset + 2) as u16
            | ((self.mem_read(vector_offset + 3) as u16) << 8);

        // Vector is overridden if:
        // 1. It's not null (0000:0000) AND
        // 2. It doesn't point to BIOS ROM (F000:xxxx)
        (segment != 0 || offset != 0) && segment != 0xF000
    }

    /// Handle INT 1Ah - Time and Date services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int1ah(&mut self) -> u32 {
        // Skip the INT 1Ah instruction (2 bytes: 0xCD 0x1A)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        match ah {
            0x00 => self.int1ah_read_system_clock(),
            0x01 => self.int1ah_set_system_clock(),
            0x02 => self.int1ah_read_real_time_clock(),
            0x03 => self.int1ah_set_real_time_clock(),
            0x04 => self.int1ah_read_date(),
            0x05 => self.int1ah_set_date(),
            0xB1 => self.int1ah_pci_bios(),
            _ => {
                // Unsupported function - log and do nothing
                self.log_stub_interrupt(
                    0x1A,
                    Some(ah),
                    "Time/Date Services (unsupported subfunction)",
                );
                51
            }
        }
    }

    /// INT 1Ah, AH=00h - Read system clock counter: CX:DX = BDA tick count
    /// (0040:006C, advanced by the INT 08h handler), AL = midnight flag
    /// (0040:0070, cleared by the read)
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_read_system_clock(&mut self) -> u32 {
        let bus = &mut self.cpu.memory;
        let ticks = (0..4).fold(0u32, |acc, i| acc | (bus.read(0x46C + i) as u32) << (8 * i));
        let midnight = bus.read(0x470);
        bus.write(0x470, 0);
        self.cpu.cx = (self.cpu.cx & 0xFFFF_0000) | (ticks >> 16);
        self.cpu.dx = (self.cpu.dx & 0xFFFF_0000) | (ticks & 0xFFFF);
        self.cpu.ax = (self.cpu.ax & 0xFFFF_FF00) | midnight as u32;
        51
    }

    /// INT 1Ah, AH=01h - Set system clock counter from CX:DX
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_set_system_clock(&mut self) -> u32 {
        let ticks = ((self.cpu.cx & 0xFFFF) << 16) | (self.cpu.dx & 0xFFFF);
        let bus = &mut self.cpu.memory;
        for i in 0..4 {
            bus.write(0x46C + i, (ticks >> (8 * i)) as u8);
        }
        bus.write(0x470, 0);
        51
    }

    /// INT 1Ah, AH=02h - Read RTC time from the MC146818: CH=hours,
    /// CL=minutes, DH=seconds (BCD as stored by the BIOS), DL=DST flag
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_read_real_time_clock(&mut self) -> u32 {
        let rtc = &self.cpu.memory.rtc;
        let (h, m, sec, b) = (rtc.peek(4), rtc.peek(2), rtc.peek(0), rtc.peek(0x0B));
        self.cpu.cx = (self.cpu.cx & 0xFFFF_0000) | ((h as u32) << 8) | m as u32;
        self.cpu.dx = (self.cpu.dx & 0xFFFF_0000) | ((sec as u32) << 8) | (b & 1) as u32;
        self.set_carry_flag(false);
        51
    }

    /// INT 1Ah, AH=03h - Set RTC time (CH/CL/DH BCD, DL bit 0 = DST)
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_set_real_time_clock(&mut self) -> u32 {
        let (cx, dx) = (self.cpu.cx, self.cpu.dx);
        let rtc = &mut self.cpu.memory.rtc;
        rtc.poke(4, (cx >> 8) as u8);
        rtc.poke(2, cx as u8);
        rtc.poke(0, (dx >> 8) as u8);
        let b = rtc.peek(0x0B);
        rtc.poke(0x0B, (b & !1) | (dx as u8 & 1));
        self.set_carry_flag(false);
        51
    }

    /// INT 1Ah, AH=04h - Read RTC date: CH=century, CL=year, DH=month,
    /// DL=day (BCD)
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_read_date(&mut self) -> u32 {
        let rtc = &self.cpu.memory.rtc;
        let (c, y, mo, d) = (rtc.peek(0x32), rtc.peek(9), rtc.peek(8), rtc.peek(7));
        self.cpu.cx = (self.cpu.cx & 0xFFFF_0000) | ((c as u32) << 8) | y as u32;
        self.cpu.dx = (self.cpu.dx & 0xFFFF_0000) | ((mo as u32) << 8) | d as u32;
        self.set_carry_flag(false);
        51
    }

    /// INT 1Ah, AH=05h - Set RTC date (CH century, CL year, DH month, DL day)
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_set_date(&mut self) -> u32 {
        let (cx, dx) = (self.cpu.cx, self.cpu.dx);
        let rtc = &mut self.cpu.memory.rtc;
        rtc.poke(0x32, (cx >> 8) as u8);
        rtc.poke(9, cx as u8);
        rtc.poke(8, (dx >> 8) as u8);
        rtc.poke(7, dx as u8);
        rtc.update_pc_checksum();
        self.set_carry_flag(false);
        51
    }

    /// INT 1Ah, AH=B1h - PCI BIOS Services
    #[allow(dead_code)] // Called from handle_int1ah
    fn int1ah_pci_bios(&mut self) -> u32 {
        // Get subfunction from AL register
        let al = (self.cpu.ax & 0xFF) as u8;

        match al {
            0x01 => self.int1ah_pci_installation_check(),
            0x02 => self.int1ah_pci_find_device(),
            0x03 => self.int1ah_pci_find_class_code(),
            0x08 => self.int1ah_pci_read_config_byte(),
            0x09 => self.int1ah_pci_read_config_word(),
            0x0A => self.int1ah_pci_read_config_dword(),
            0x0B => self.int1ah_pci_write_config_byte(),
            0x0C => self.int1ah_pci_write_config_word(),
            0x0D => self.int1ah_pci_write_config_dword(),
            _ => {
                // Unsupported PCI BIOS function - log and return error
                self.log_stub_interrupt(
                    0x1A,
                    Some(0xB1),
                    &format!("PCI BIOS (unsupported subfunction AL=0x{:02X})", al),
                );
                // Set carry flag to indicate error
                self.set_carry_flag(true);
                // AH = error code (0x81 = function not supported)
                self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8100;
                51
            }
        }
    }

    /// INT 1Ah, AH=B1h, AL=01h - PCI BIOS Installation Check
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_installation_check(&mut self) -> u32 {
        // Return "PCI BIOS not present" to indicate no PCI bus
        // This is the correct response for a PC/XT which doesn't have PCI

        // Clear carry flag (function supported)
        self.set_carry_flag(false);

        // AH = 0x00 (function completed successfully)
        // But we set specific values to indicate "not present"
        self.cpu.ax &= 0x00FF;

        // DX should contain "PCI " signature (lower 16 bits of EDX) if present
        // We return 0 to indicate no PCI BIOS
        self.cpu.dx = 0x0000u32;

        // BX = PCI BIOS version (0x0000 = not present)
        self.cpu.bx = 0x0000u32;

        // CX = last PCI bus number (0 = no PCI)
        self.cpu.cx = 0x0000u32;

        51
    }

    /// INT 1Ah, AH=B1h, AL=02h - PCI Find Device
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_find_device(&mut self) -> u32 {
        // Return "device not found" since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x86 (device not found)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8600;
        51
    }

    /// INT 1Ah, AH=B1h, AL=03h - PCI Find Class Code
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_find_class_code(&mut self) -> u32 {
        // Return "device not found" since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x86 (device not found)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8600;
        51
    }

    /// INT 1Ah, AH=B1h, AL=08h - PCI Read Configuration Byte
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_read_config_byte(&mut self) -> u32 {
        // Return error since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x87 (bad register number)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8700;
        51
    }

    /// INT 1Ah, AH=B1h, AL=09h - PCI Read Configuration Word
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_read_config_word(&mut self) -> u32 {
        // Return error since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x87 (bad register number)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8700;
        51
    }

    /// INT 1Ah, AH=B1h, AL=0Ah - PCI Read Configuration Dword
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_read_config_dword(&mut self) -> u32 {
        // Return error since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x87 (bad register number)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8700;
        51
    }

    /// INT 1Ah, AH=B1h, AL=0Bh - PCI Write Configuration Byte
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_write_config_byte(&mut self) -> u32 {
        // Return error since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x87 (bad register number)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8700;
        51
    }

    /// INT 1Ah, AH=B1h, AL=0Ch - PCI Write Configuration Word
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_write_config_word(&mut self) -> u32 {
        // Return error since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x87 (bad register number)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8700;
        51
    }

    /// INT 1Ah, AH=B1h, AL=0Dh - PCI Write Configuration Dword
    #[allow(dead_code)] // Called from int1ah_pci_bios
    fn int1ah_pci_write_config_dword(&mut self) -> u32 {
        // Return error since we have no PCI bus
        self.set_carry_flag(true);
        // AH = 0x87 (bad register number)
        self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8700;
        51
    }

    /// Handle INT 33h - Microsoft Mouse Driver services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int33h(&mut self) -> u32 {
        // Skip the INT 33h instruction (2 bytes: 0xCD 0x33)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AX register
        let ax = self.cpu.ax;

        match ax {
            0x0000 => self.int33h_reset(),
            0x0001 => self.int33h_show_cursor(),
            0x0002 => self.int33h_hide_cursor(),
            0x0003 => self.int33h_get_position_and_buttons(),
            0x0004 => self.int33h_set_position(),
            0x0005 => self.int33h_get_button_press_info(),
            0x0006 => self.int33h_get_button_release_info(),
            0x0007 => self.int33h_set_horizontal_limits(),
            0x0008 => self.int33h_set_vertical_limits(),
            0x000F => self.int33h_set_mickey_ratio(),
            0x0024 => self.int33h_get_driver_version(),
            _ => {
                // Unsupported function - do nothing
                51
            }
        }
    }

    /// INT 33h, AX=0000h - Reset mouse driver
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_reset(&mut self) -> u32 {
        let (ax, bx) = self.cpu.memory.mouse.reset();
        self.cpu.ax = ax as u32;
        self.cpu.bx = bx as u32;
        51
    }

    /// INT 33h, AX=0001h - Show mouse cursor
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_show_cursor(&mut self) -> u32 {
        self.cpu.memory.mouse.show_cursor();
        51
    }

    /// INT 33h, AX=0002h - Hide mouse cursor
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_hide_cursor(&mut self) -> u32 {
        self.cpu.memory.mouse.hide_cursor();
        51
    }

    /// INT 33h, AX=0003h - Get mouse position and button status
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_get_position_and_buttons(&mut self) -> u32 {
        let (buttons, x, y) = self.cpu.memory.mouse.get_position_and_buttons();
        self.cpu.bx = buttons as u32;
        self.cpu.cx = x as u32;
        self.cpu.dx = y as u32;
        51
    }

    /// INT 33h, AX=0004h - Set mouse cursor position
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_set_position(&mut self) -> u32 {
        let x = self.cpu.cx as i16;
        let y = self.cpu.dx as i16;
        self.cpu.memory.mouse.set_position(x, y);
        51
    }

    /// INT 33h, AX=0005h - Get button press information
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_get_button_press_info(&mut self) -> u32 {
        let button = self.cpu.bx;
        let (buttons, count, x, y) = self.cpu.memory.mouse.get_button_press_info(button as u16);
        self.cpu.ax = buttons as u32;
        self.cpu.bx = count as u32;
        self.cpu.cx = x as u32;
        self.cpu.dx = y as u32;
        51
    }

    /// INT 33h, AX=0006h - Get button release information
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_get_button_release_info(&mut self) -> u32 {
        let button = self.cpu.bx;
        let (buttons, count, x, y) = self.cpu.memory.mouse.get_button_release_info(button as u16);
        self.cpu.ax = buttons as u32;
        self.cpu.bx = count as u32;
        self.cpu.cx = x as u32;
        self.cpu.dx = y as u32;
        51
    }

    /// INT 33h, AX=0007h - Set horizontal min/max position
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_set_horizontal_limits(&mut self) -> u32 {
        let min = self.cpu.cx as i16;
        let max = self.cpu.dx as i16;
        self.cpu.memory.mouse.set_horizontal_limits(min, max);
        51
    }

    /// INT 33h, AX=0008h - Set vertical min/max position
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_set_vertical_limits(&mut self) -> u32 {
        let min = self.cpu.cx as i16;
        let max = self.cpu.dx as i16;
        self.cpu.memory.mouse.set_vertical_limits(min, max);
        51
    }

    /// INT 33h, AX=000Fh - Set mickey to pixel ratio
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_set_mickey_ratio(&mut self) -> u32 {
        let horiz = self.cpu.cx;
        let vert = self.cpu.dx;
        self.cpu
            .memory
            .mouse
            .set_mickey_ratio(horiz as u16, vert as u16);
        51
    }

    /// INT 33h, AX=0024h - Get mouse driver version
    #[allow(dead_code)] // Called from handle_int33h
    fn int33h_get_driver_version(&mut self) -> u32 {
        let (version, mtype, irq) = self.cpu.memory.mouse.get_driver_version();
        self.cpu.bx = version as u32;
        self.cpu.cx = ((mtype as u32) << 8) | (irq as u32);
        51
    }

    /// Handle INT 15h - Extended BIOS services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int15h(&mut self) -> u32 {
        // Skip the INT 15h instruction (2 bytes: 0xCD 0x15)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        match ah {
            0x24 => self.int15h_a20_gate_control(),
            0x41 => self.int15h_wait_on_external_event(),
            0x4F => self.int15h_keyboard_intercept(),
            0x86 => self.int15h_wait(),
            0x87 => self.int15h_extended_memory_block_move(),
            0x88 => self.int15h_get_extended_memory_size(),
            0xC0 => self.int15h_get_system_configuration(),
            0xC1 => self.int15h_get_extended_bios_data_area(),
            0xC2 => self.int15h_pointing_device(),
            0xD8 => self.int15h_eisa_functions(),
            0xE8 => {
                // Get Extended Memory Size (32-bit)
                let al = (self.cpu.ax & 0xFF) as u8;
                match al {
                    0x01 => self.int15h_get_extended_memory_size_e801(),
                    0x20 => self.int15h_query_system_address_map(),
                    _ => {
                        // Unsupported function
                        self.log_stub_interrupt(
                            0x15,
                            Some(ah),
                            &format!("Extended Services, AL=0x{:02X} (unsupported)", al),
                        );
                        self.set_carry_flag(true);
                        51
                    }
                }
            }
            _ => {
                // Unsupported function - log, set carry flag to indicate error
                self.log_stub_interrupt(
                    0x15,
                    Some(ah),
                    "Extended Services (unsupported subfunction)",
                );
                self.set_carry_flag(true);
                51
            }
        }
    }

    /// INT 15h, AH=87h - Move Extended Memory Block
    /// Copies data between conventional and extended memory
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_extended_memory_block_move(&mut self) -> u32 {
        // CX = number of words to move
        // ES:SI = descriptor table built by the caller (RBIL INT 15/AH=87h):
        // 00h-0Fh: zero (BIOS use: dummy and GDT descriptors)
        // 10h-17h: source descriptor (base 23:0 at 12h, base 31:24 at 17h)
        // 18h-1Fh: target descriptor (base 23:0 at 1Ah, base 31:24 at 1Fh)
        // 20h-2Fh: zero (BIOS use: CS and SS descriptors)
        let cx = self.cpu.cx & 0xFFFF;
        let gdt_addr = self.cpu.linear_address(self.cpu.es, self.cpu.si as u16);
        let base = |cpu: &Self, desc: u32| -> u32 {
            let d = gdt_addr + desc;
            cpu.mem_read(d + 2) as u32
                | (cpu.mem_read(d + 3) as u32) << 8
                | (cpu.mem_read(d + 4) as u32) << 16
                | (cpu.mem_read(d + 7) as u32) << 24
        };
        let src_addr = base(self, 0x10);
        let dst_addr = base(self, 0x18);

        // Copy CX words (CX * 2 bytes)
        let byte_count = cx * 2;

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 15h AH=87h: Move {} words ({} bytes) from 0x{:08X} to 0x{:08X}",
                cx, byte_count, src_addr, dst_addr
            )
        });

        // The descriptors hold physical addresses: the BIOS copies in
        // protected mode with paging off and the A20 gate open, then
        // restores the gate
        let a20 = self.cpu.memory.xms.is_a20_enabled();
        self.cpu.memory.xms.set_a20_enabled(true);
        for i in 0..byte_count {
            let byte = self.cpu.memory.read(src_addr.wrapping_add(i));
            self.cpu.memory.write(dst_addr.wrapping_add(i), byte);
        }
        self.cpu.memory.xms.set_a20_enabled(a20);

        // Clear carry flag (success)
        self.set_carry_flag(false);

        // AH = 0 (success)
        self.cpu.ax &= 0x00FF;

        51
    }

    /// INT 15h, AH=41h - Wait on External Event (PS/2)
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_wait_on_external_event(&mut self) -> u32 {
        // AL = event type
        // This is a PS/2 BIOS function for event waiting
        // We don't support this, so just return with carry set (not supported)
        self.set_carry_flag(true);
        self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x86 << 8); // AH = 0x86 (function not supported)
        51
    }

    /// INT 15h, AH=24h - A20 Gate Control (PS/2 and later)
    /// Critical for HIMEM.SYS and extended memory access
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_a20_gate_control(&mut self) -> u32 {
        let al = (self.cpu.ax & 0xFF) as u8;

        match al {
            0x00 => {
                // Disable A20 gate
                self.cpu.memory.xms.set_a20_enabled(false);
                self.cpu.ax &= 0xFF00; // AH = 0x00 (success)
                self.set_carry_flag(false);
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    "INT 15h AH=24h AL=00h: Disable A20 gate (acknowledged)".to_string()
                });
            }
            0x01 => {
                // Enable A20 gate
                self.cpu.memory.xms.set_a20_enabled(true);
                self.cpu.ax &= 0xFF00; // AH = 0x00 (success)
                self.set_carry_flag(false);
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    "INT 15h AH=24h AL=01h: Enable A20 gate (acknowledged)".to_string()
                });
            }
            0x02 => {
                // Get A20 gate status
                // Return current A20 state from XMS driver
                let a20_enabled = if self.cpu.memory.xms.is_a20_enabled() {
                    1
                } else {
                    0
                };
                self.cpu.ax = a20_enabled; // AH = 0x00 (success), AL = status
                self.set_carry_flag(false);
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    format!(
                        "INT 15h AH=24h AL=02h: Get A20 status (returning {})",
                        if a20_enabled == 1 {
                            "enabled"
                        } else {
                            "disabled"
                        }
                    )
                });
            }
            0x03 => {
                // Get A20 gate support
                // Return: BX = 0x0001 (supported via keyboard controller or port 92h)
                self.cpu.bx = 0x0001u32; // Supported
                self.cpu.ax &= 0xFF00; // AH = 0x00 (success)
                self.set_carry_flag(false);
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    "INT 15h AH=24h AL=03h: Get A20 support (returning supported)".to_string()
                });
            }
            _ => {
                // Unsupported subfunction
                self.log_stub_interrupt(
                    0x15,
                    Some(0x24),
                    &format!("A20 Gate Control, AL=0x{:02X} (unsupported)", al),
                );
                self.set_carry_flag(true);
                self.cpu.ax = (self.cpu.ax & 0xFF00) | 0x86; // AH = 0x86 (function not supported)
            }
        }

        51 // Return cycles
    }

    /// INT 15h, AH=C0h - Get System Configuration
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_get_system_configuration(&mut self) -> u32 {
        // Return pointer to system configuration table in ES:BX
        // The table is located in BIOS ROM at F000:E000
        let table_seg = 0xF000; // BIOS ROM segment
        let table_offset = 0xE000; // Offset in ROM

        // The table is pre-populated in the BIOS ROM by generate_minimal_bios()
        // System configuration table format (10 bytes total):
        // 00h-01h: WORD - Number of bytes following (8)
        // 02h: BYTE - Model (0xFC = AT, 0xFE = XT, 0xFF = PC)
        // 03h: BYTE - Submodel
        // 04h: BYTE - BIOS revision level
        // 05h: BYTE - Feature information byte 1
        // 06h: BYTE - Feature information byte 2
        // 07h: BYTE - Feature information byte 3
        // 08h: BYTE - Feature information byte 4
        // 09h: BYTE - Feature information byte 5

        // Return ES:BX pointing to the table in ROM
        self.cpu.es = table_seg;
        self.cpu.bx = table_offset;

        // Clear carry flag (success)
        self.set_carry_flag(false);

        // AH = 0 (success)
        self.cpu.ax &= 0x00FF;

        log(LogCategory::Interrupts, LogLevel::Debug, || {
            // Read and display the actual table contents
            let table_addr = ((table_seg as u32) << 4) + table_offset;
            let byte_count =
                self.mem_read(table_addr) as u16 | ((self.mem_read(table_addr + 1) as u16) << 8);
            format!(
                "INT 15h AH=C0h: Returning ES={:04X} BX={:04X} (table at {:08X})\n\
                  Table contents:\n\
                    Byte count: {} (0x{:04X})\n\
                    Model: 0x{:02X}\n\
                    Submodel: 0x{:02X}\n\
                    BIOS rev: 0x{:02X}\n\
                    Feature 1: 0x{:02X}\n\
                    Feature 2: 0x{:02X}\n\
                    Feature 3: 0x{:02X}\n\
                    Feature 4: 0x{:02X}\n\
                    Feature 5: 0x{:02X}",
                self.cpu.es,
                self.cpu.bx,
                table_addr,
                byte_count,
                byte_count,
                self.mem_read(table_addr + 2),
                self.mem_read(table_addr + 3),
                self.mem_read(table_addr + 4),
                self.mem_read(table_addr + 5),
                self.mem_read(table_addr + 6),
                self.mem_read(table_addr + 7),
                self.mem_read(table_addr + 8),
                self.mem_read(table_addr + 9)
            )
        });

        51
    }

    /// INT 15h, AH=88h - Get Extended Memory Size
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_get_extended_memory_size(&mut self) -> u32 {
        // Return extended memory size in KB (above 1MB)
        let extended_kb = self.cpu.memory.xms.total_extended_memory_kb();
        self.cpu.ax = extended_kb.min(0xFFFF);
        self.set_carry_flag(false);
        emu_core::logging::log(
            emu_core::logging::LogCategory::Interrupts,
            emu_core::logging::LogLevel::Trace,
            || {
                format!(
                    "INT 15h AH=88h: Returning extended memory size = {}KB",
                    extended_kb
                )
            },
        );
        51
    }

    /// INT 15h, AX=E801h - Get Extended Memory Size (alternate)
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_get_extended_memory_size_e801(&mut self) -> u32 {
        let extended_kb = self.cpu.memory.xms.total_extended_memory_kb();

        // AX/CX = extended memory between 1MB and 16MB in KB
        let mem_1_16mb = extended_kb.min(15 * 1024);
        // BX/DX = extended memory above 16MB in 64KB blocks
        let mem_above_16mb = if extended_kb > 15 * 1024 {
            (extended_kb - 15 * 1024) / 64
        } else {
            0
        };

        self.cpu.ax = mem_1_16mb;
        self.cpu.bx = mem_above_16mb;
        self.cpu.cx = mem_1_16mb;
        self.cpu.dx = mem_above_16mb;
        self.set_carry_flag(false);
        51
    }

    /// INT 15h, AX=E820h - Query System Address Map
    /// Returns memory map entries (CRITICAL for Linux boot)
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_query_system_address_map(&mut self) -> u32 {
        // Input: EAX = 0xE820, EBX = continuation value (0 for first call)
        //        ES:DI = buffer pointer (20 bytes minimum)
        //        ECX = buffer size (should be >= 20)
        //        EDX = signature 'SMAP' (0x534D4150)
        // Output: EAX = 'SMAP' (0x534D4150) on success
        //         EBX = continuation value (0 if last entry)
        //         ECX = bytes written (20 or 24)
        //         ES:DI = filled with entry
        //         CF = clear on success, set on error

        // Note: In 16-bit real mode BIOS, we can't verify the full 32-bit EDX signature (0x534D4150)
        // The caller (boot loader) is responsible for setting up the full 32-bit registers
        // We'll trust that if they called E820h, they set EDX correctly

        // Get continuation index from BX (lower 16 bits of EBX)
        let entry_index = self.cpu.bx;

        // Get memory sizes from bus
        let conventional_kb = self.cpu.memory.conventional_memory_kb();
        let extended_kb = self.cpu.memory.extended_memory_kb();

        // Define memory map entries
        // Entry format: base_low (4), base_high (4), length_low (4), length_high (4), type (4) = 20 bytes
        // Type 1 = Available RAM, Type 2 = Reserved/In use

        let entries: Vec<(u64, u64, u32)> = vec![
            // Entry 0: Conventional memory (0x00000000 - 0x0009FFFF) - 640KB max
            (0x00000000, (conventional_kb as u64) * 1024, 1), // Type 1 (available)
            // Entry 1: VGA/BIOS reserved (0x000A0000 - 0x000FFFFF) - 384KB
            (0x000A0000, 0x00060000, 2), // Type 2 (reserved)
            // Entry 2: Extended memory (1MB+)
            // Only include if we have extended memory
            (0x00100000, (extended_kb as u64) * 1024, 1), // Type 1 (available)
        ];

        // Filter out entries with zero length (if no extended memory)
        let valid_entry_index = if entry_index == 0 {
            0
        } else if entry_index == 1 {
            1
        } else if entry_index == 2 && extended_kb > 0 {
            2
        } else {
            // No more entries
            self.cpu.bx = 0;
            self.set_carry_flag(true);
            return 51;
        };

        // Check if this is the last valid entry
        let is_last = if extended_kb > 0 {
            valid_entry_index >= 2
        } else {
            valid_entry_index >= 1
        };

        if valid_entry_index >= entries.len() as u32 {
            // No more entries
            self.cpu.bx = 0;
            self.set_carry_flag(true);
            return 51;
        }

        let (base, length, entry_type) = entries[valid_entry_index as usize];

        // Write entry to ES:DI
        let buffer_addr = ((self.cpu.es as u32) << 4) + self.cpu.di;

        // Write base address (64-bit, little-endian)
        self.mem_write(buffer_addr, (base & 0xFF) as u8);
        self.mem_write(buffer_addr + 1, ((base >> 8) & 0xFF) as u8);
        self.mem_write(buffer_addr + 2, ((base >> 16) & 0xFF) as u8);
        self.mem_write(buffer_addr + 3, ((base >> 24) & 0xFF) as u8);
        self.mem_write(buffer_addr + 4, ((base >> 32) & 0xFF) as u8);
        self.mem_write(buffer_addr + 5, ((base >> 40) & 0xFF) as u8);
        self.mem_write(buffer_addr + 6, ((base >> 48) & 0xFF) as u8);
        self.mem_write(buffer_addr + 7, ((base >> 56) & 0xFF) as u8);

        // Write length (64-bit, little-endian)
        self.mem_write(buffer_addr + 8, (length & 0xFF) as u8);
        self.mem_write(buffer_addr + 9, ((length >> 8) & 0xFF) as u8);
        self.mem_write(buffer_addr + 10, ((length >> 16) & 0xFF) as u8);
        self.mem_write(buffer_addr + 11, ((length >> 24) & 0xFF) as u8);
        self.mem_write(buffer_addr + 12, ((length >> 32) & 0xFF) as u8);
        self.mem_write(buffer_addr + 13, ((length >> 40) & 0xFF) as u8);
        self.mem_write(buffer_addr + 14, ((length >> 48) & 0xFF) as u8);
        self.mem_write(buffer_addr + 15, ((length >> 56) & 0xFF) as u8);

        // Write type (32-bit, little-endian)
        self.mem_write(buffer_addr + 16, (entry_type & 0xFF) as u8);
        self.mem_write(buffer_addr + 17, ((entry_type >> 8) & 0xFF) as u8);
        self.mem_write(buffer_addr + 18, ((entry_type >> 16) & 0xFF) as u8);
        self.mem_write(buffer_addr + 19, ((entry_type >> 24) & 0xFF) as u8);

        // Set return values (16-bit registers, caller manages 32-bit EAX/ECX)
        // EAX should be 0x534D4150 ('SMAP'), we set lower 16 bits
        self.cpu.ax = 0x4150u32; // Lower 16 bits of 'SMAP' (0x534D4150)
        self.cpu.cx = 20; // Bytes written (basic 20-byte format)

        // Set continuation value (0 if last entry, next index otherwise)
        if is_last {
            self.cpu.bx = 0; // No more entries
        } else {
            self.cpu.bx = entry_index + 1; // Next entry index
        }

        self.set_carry_flag(false); // Success

        emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!(
                "INT 15h E820h: Entry {} - base=0x{:016X} len=0x{:016X} type={}",
                valid_entry_index, base, length, entry_type
            )
        });

        51
    }

    /// INT 15h, AH=4Fh - Keyboard Intercept
    /// Called by INT 09h to allow programs to intercept keystrokes
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_keyboard_intercept(&mut self) -> u32 {
        // AL = scan code, called by the INT 09h handler with CF set.
        // Return CF set to process AL (possibly modified), CF clear to
        // discard the keystroke. Default: process unchanged.
        self.set_carry_flag(true);
        51
    }

    /// INT 15h, AH=86h - Wait (Delay)
    /// Used by programs to create precise delays
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_wait(&mut self) -> u32 {
        // CX:DX = interval in microseconds
        // This should delay for the specified time
        // For now, we just return success immediately
        // A proper implementation would track cycles or use a timer

        self.set_carry_flag(false); // CF=0 means success
        51
    }

    /// INT 15h, AH=C1h - Get Extended BIOS Data Area Segment
    /// Returns the segment address of the Extended BIOS Data Area (EBDA)
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_get_extended_bios_data_area(&mut self) -> u32 {
        // Returns: ES = segment of EBDA
        // The EBDA is typically located at the top of conventional memory
        // For compatibility, we return "not supported"

        self.set_carry_flag(true); // CF=1 means function not supported
        self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x86 << 8); // AH = 0x86 (function not supported)
        51
    }

    /// INT 15h, AH=C2h - Pointing Device (PS/2 Mouse) Functions
    /// Provides access to PS/2 mouse operations
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_pointing_device(&mut self) -> u32 {
        // AL = subfunction
        // Various subfunctions for mouse initialization, status, etc.
        // For compatibility, we return "not supported"

        self.set_carry_flag(true); // CF=1 means function not supported
        self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x86 << 8); // AH = 0x86 (function not supported)
        51
    }

    /// INT 15h, AH=D8h - EISA System Functions
    /// EISA (Extended Industry Standard Architecture) specific functions
    /// These are hardware-specific and not applicable to most systems
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_eisa_functions(&mut self) -> u32 {
        // AL = subfunction
        // EISA-specific operations for system configuration
        // These functions are only present on EISA systems
        // Return "not supported" without logging spam

        self.set_carry_flag(true); // CF=1 means function not supported
        self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x86 << 8); // AH = 0x86 (function not supported)
        51
    }

    /// Handle INT 14h - Serial Port Services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int14h(&mut self) -> u32 {
        // Skip the INT 14h instruction / HLE trap (2 bytes)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;
        let al = self.cpu.ax as u8;
        let index = self.cpu.dx as u16;
        let base = if index < 4 {
            self.read_word_linear(0x400 + index as u32 * 2)
        } else {
            0
        };
        if base == 0 {
            // Port not installed: report a timeout
            self.cpu.ax = (self.cpu.ax & 0xFFFF_00FF) | 0x8000;
            return 51;
        }
        let set_ax = |cpu: &mut Self, ah: u8, al: u8| {
            cpu.cpu.ax = (cpu.cpu.ax & 0xFFFF_0000) | ((ah as u32) << 8) | al as u32;
        };

        match ah {
            0x00 => {
                // Initialize: AL bits 7-5 baud, 4-3 parity, 2 stop, 1-0 length
                const DIVISORS: [u16; 8] = [1047, 768, 384, 192, 96, 48, 24, 12];
                let divisor = DIVISORS[(al >> 5) as usize];
                self.io_out(base + 3, 0x80);
                self.io_out(base, divisor as u8);
                self.io_out(base + 1, (divisor >> 8) as u8);
                self.io_out(base + 3, al & 0x1F);
                self.io_out(base + 1, 0x00);
                let (lsr, msr) = (self.io_in(base + 5), self.io_in(base + 6));
                set_ax(self, lsr, msr);
                51
            }
            0x01 => {
                // Transmit AL: raise DTR+RTS, wait for DSR+CTS, then THRE
                self.io_out(base + 4, 0x03);
                let msr = self.io_in(base + 6);
                let lsr = self.io_in(base + 5);
                let ready = msr & 0x30 == 0x30 && lsr & 0x20 != 0;
                if let Some(cycles) = self.serial_wait(index, ready) {
                    return cycles;
                }
                if ready {
                    self.io_out(base, al);
                    set_ax(self, lsr & 0x7F, al);
                } else {
                    set_ax(self, lsr | 0x80, al);
                }
                51
            }
            0x02 => {
                // Receive: raise DTR, wait for DSR, then data ready
                self.io_out(base + 4, 0x01);
                let msr = self.io_in(base + 6);
                let lsr = self.io_in(base + 5);
                let ready = msr & 0x20 != 0 && lsr & 0x01 != 0;
                if let Some(cycles) = self.serial_wait(index, ready) {
                    return cycles;
                }
                if ready {
                    let byte = self.io_in(base);
                    set_ax(self, lsr & 0x1E, byte);
                } else {
                    set_ax(self, lsr | 0x80, al);
                }
                51
            }
            0x03 => {
                let (lsr, msr) = (self.io_in(base + 5), self.io_in(base + 6));
                set_ax(self, lsr, msr);
                51
            }
            _ => {
                self.log_stub_interrupt(0x14, Some(ah), "Serial Port Services (unsupported)");
                51
            }
        }
    }

    fn io_in(&mut self, port: u16) -> u8 {
        self.cpu.memory.io_read(port)
    }

    fn io_out(&mut self, port: u16, value: u8) {
        self.cpu.memory.io_write(port, value);
    }

    /// Poll-with-timeout helper for INT 14h. Returns `Some(cycles)` when the
    /// call must be re-executed (still waiting) and `None` when the caller
    /// should finish, ready or timed out. Like the AT BIOS the wait runs
    /// with interrupts enabled; the timeout is the BDA byte at 0x47C+port in
    /// seconds (approximated with timer ticks). The inline fallback (no ROM
    /// stub) cannot wait and times out at once.
    fn serial_wait(&mut self, index: u16, ready: bool) -> Option<u32> {
        // TODO: the inline fallback (no ROM stub) times out at once
        if ready || !self.hle_from_stub {
            self.serial_deadline = None;
            return None;
        }
        let ticks =
            self.read_word_linear(0x46C) as u32 | (self.read_word_linear(0x46E) as u32) << 16;
        // Count tick changes rather than comparing against an absolute
        // deadline, so a wait across midnight (tick count reset) still ends
        let secs = self.mem_read(0x47C + index as u32).max(1) as u32;
        let (last, left) = *self.serial_deadline.get_or_insert((ticks, secs * 18 + 1));
        let left = if ticks != last { left - 1 } else { left };
        if left == 0 {
            self.serial_deadline = None;
            return None;
        }
        self.serial_deadline = Some((ticks, left));
        self.cpu.ip = self.cpu.ip.wrapping_sub(2);
        self.cpu.flags |= 0x0200;
        Some(51)
    }

    /// Handle INT 17h - Printer Services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int17h(&mut self) -> u32 {
        // Skip the INT 17h instruction (2 bytes: 0xCD 0x17)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        // Log stub call
        self.log_stub_interrupt(0x17, Some(ah), "Printer Services (stub)");

        match ah {
            0x00 => {
                // Print character
                // AL = character to print, DX = printer number (0-2)
                // Returns: AH = printer status
                self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x9000; // AH = 0x90 (ready, no errors)
                51
            }
            0x01 => {
                // Initialize printer
                // DX = printer number
                // Returns: AH = printer status
                self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x9000; // AH = 0x90 (ready)
                51
            }
            0x02 => {
                // Get printer status
                // DX = printer number
                // Returns: AH = printer status
                self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x9000; // AH = 0x90 (ready)
                51
            }
            _ => {
                // Unsupported function
                51
            }
        }
    }

    /// Handle INT 18h - Cassette BASIC / Boot Failure
    /// On modern systems, this indicates boot failure
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int18h(&mut self) -> u32 {
        // Skip the INT 18h instruction (2 bytes: 0xCD 0x18)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Log stub call
        self.log_stub_interrupt(0x18, None, "Cassette BASIC / Boot Failure (stub)");

        // On IBM PC/XT/AT, this would start ROM BASIC
        // On clones and modern systems, this indicates no bootable disk
        // We'll just halt the system
        // The BIOS or bootloader calls this when boot fails

        // In a real implementation, this might:
        // 1. Display "No ROM BASIC" message
        // 2. Attempt network boot
        // 3. Halt the system

        // For emulator, just return (let the system continue)
        51
    }

    /// Handle INT 19h - Bootstrap Loader / System Reboot
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int19h(&mut self) -> u32 {
        // Skip the INT 19h instruction (2 bytes: 0xCD 0x19)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Bootstrap loader (called by POST and by programs for a warm
        // boot): read the boot sector of the first bootable drive to
        // 0000:7C00 and jump to it with DL = drive. Returns to the caller
        // when nothing is bootable.
        if let Some(drive) = self.cpu.memory.bootstrap() {
            self.cpu.dx = drive as u32;
            self.cpu.cs = 0x0000;
            self.cpu.ip = 0x7C00;
            self.cpu.reset_segment_caches();
        } else {
            self.log_stub_interrupt(0x19, None, "Bootstrap: no bootable disk");
        }
        200
    }

    /// Handle INT 1Bh - Ctrl-Break Handler
    /// Called by INT 09h (keyboard interrupt) when Ctrl-Break is pressed
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int1bh(&mut self) -> u32 {
        // Skip the INT 1Bh instruction (2 bytes: 0xCD 0x1B)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Log stub call
        self.log_stub_interrupt(0x1B, None, "Ctrl-Break Handler (stub)");

        // Ctrl-Break handler
        // Default BIOS handler does nothing and returns
        // Programs can hook this interrupt to handle Ctrl-Break
        51
    }

    /// Handle INT 1Ch - Timer Tick Handler
    /// Called by INT 08h (timer interrupt) on every tick (18.2 Hz)
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int1ch(&mut self) -> u32 {
        // Skip the INT 1Ch instruction (2 bytes: 0xCD 0x1C)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Log stub call (this is called frequently, so maybe don't log by default)
        // Only log if EMU_TRACE_INTERRUPTS is set
        if LogConfig::global().should_log(LogCategory::Interrupts, LogLevel::Debug) {
            self.log_stub_interrupt(0x1C, None, "Timer Tick User Handler (stub)");
        }

        // User timer tick handler
        // Called 18.2065 times per second by INT 08h
        // Default BIOS handler is just IRET
        // Programs can hook this to execute code on every timer tick
        51
    }

    /// Handle INT 4Ah - Real-Time Clock Alarm
    /// Called when RTC alarm fires
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int4ah(&mut self) -> u32 {
        // Skip the INT 4Ah instruction (2 bytes: 0xCD 0x4A)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Log stub call
        self.log_stub_interrupt(0x4A, None, "Real-Time Clock Alarm (stub)");

        // RTC Alarm handler
        // Called by RTC hardware when alarm time is reached
        // Default handler does nothing
        51
    }

    /// Handle INT 28h - DOS Idle Interrupt
    /// Called by DOS when waiting for keyboard input
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int28h(&mut self) -> u32 {
        // Skip the INT 28h instruction (2 bytes: 0xCD 0x28)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // DOS idle hook - TSRs and background programs can hook this
        // For emulator, just return immediately (noop)
        // DOS calls this in a loop while waiting for input
        51
    }

    /// Handle INT 29h - Fast Console Output
    /// Used by DOS for fast character output (bypasses normal INT 21h)
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int29h(&mut self) -> u32 {
        // Skip the INT 29h instruction (2 bytes: 0xCD 0x29)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // AL = character to output
        let character = (self.cpu.ax & 0xFF) as u8;

        // Use INT 10h teletype output to display the character
        // This is a fast path that DOS uses for console output
        // We directly call int10h_teletype_output() which reads AH=0Eh and AL=character
        // Save current AX to preserve it across the call
        let saved_ax = self.cpu.ax;

        // Set up AX for INT 10h AH=0Eh (teletype output), AL=character
        self.cpu.ax = 0x0E00 | (character as u32);
        self.int10h_teletype_output();

        // Restore original AX value
        self.cpu.ax = saved_ax;

        51
    }

    /// Handle INT 2Ah - Network Installation API
    /// This is a DOS network function used during initialization
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int2ah(&mut self) -> u32 {
        // Skip the INT 2Ah instruction (2 bytes: 0xCD 0x2A)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        // Log the call for debugging
        log(LogCategory::Stubs, LogLevel::Debug, || {
            format!(
                "INT 0x2A AH=0x{:02X} called from {:04X}:{:04X}",
                ah,
                self.cpu.cs,
                self.cpu.ip.wrapping_sub(2)
            )
        });

        // Network Installation API stub
        // All functions return AL=0 (not installed/not supported)
        self.cpu.ax &= 0xFF00; // AL = 0 (not installed)
        self.set_carry_flag(true); // CF = 1 (error/not installed)

        51
    }

    /// Handle INT 2Fh - Multiplex interrupt
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int2fh(&mut self) -> u32 {
        // Skip the INT 2Fh instruction (2 bytes: 0xCD 0x2F)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        match ah {
            0x11 => self.int2fh_network_installation_check(),
            0x16 => self.int2fh_dpmi_installation_check(),
            0x43 => self.int2fh_xms_installation_check(),
            _ => {
                // Unsupported function - log and return
                self.log_stub_interrupt(
                    0x2F,
                    Some(ah),
                    "Multiplex Interrupt (unsupported subfunction)",
                );
                51
            }
        }
    }

    /// INT 2Fh, AH=11h - Network Redirector / Installation Check
    #[allow(dead_code)] // Called from handle_int2fh
    fn int2fh_network_installation_check(&mut self) -> u32 {
        // AL contains subfunction
        // This is used by DOS to check for network redirector
        // We don't support networking, so return "not installed"
        // AL = 0xFF means "not installed"
        self.cpu.ax = (self.cpu.ax & 0xFF00) | 0xFFu32;
        51
    }

    /// INT 2Fh, AH=43h - XMS Installation Check
    #[allow(dead_code)] // Called from handle_int2fh
    fn int2fh_xms_installation_check(&mut self) -> u32 {
        let al = (self.cpu.ax & 0xFF) as u8;

        match al {
            0x00 => {
                // XMS installation check
                if self.cpu.memory.xms.is_installed() {
                    self.cpu.ax = 0x80 << 8; // AL = 0x80 = installed
                } else {
                    self.cpu.ax = 0x00u32; // Not installed
                }
                51
            }
            0x10 => {
                // Get XMS driver address
                // Return ES:BX pointing to XMS driver entry point in BIOS ROM
                // The entry point is at F000:E010 in the BIOS ROM
                self.cpu.es = 0xF000; // BIOS segment
                self.cpu.bx = 0xE010u32; // Offset of XMS entry point
                51
            }
            _ => 51,
        }
    }

    /// INT 2Fh, AH=16h - DPMI Installation Check
    #[allow(dead_code)] // Called from handle_int2fh
    fn int2fh_dpmi_installation_check(&mut self) -> u32 {
        let al = (self.cpu.ax & 0xFF) as u8;

        match al {
            0x00 => {
                // DPMI installation check
                if self.cpu.memory.dpmi.is_installed() {
                    // DPMI is installed
                    self.cpu.ax = 0x0000u32; // AX = 0 (supported)
                    self.cpu.bx = 0x0001u32; // BX = flags (bit 0 = 32-bit support)
                    self.cpu.cx = self.cpu.memory.dpmi.processor_type() as u32; // Processor type
                    self.cpu.dx = self.cpu.memory.dpmi.version() as u32; // DPMI version (BCD)

                    // Entry point in ES:DI
                    self.cpu.es = self.cpu.memory.dpmi.entry_segment();
                    self.cpu.di = self.cpu.memory.dpmi.entry_offset() as u32;
                } else {
                    self.cpu.ax = 0x8001u32; // Not supported
                }
                51
            }
            _ => 51,
        }
    }

    /// Handle INT 31h - DPMI services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int31h(&mut self) -> u32 {
        // Skip the INT 31h instruction (2 bytes: 0xCD 0x31)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Get function code from AX register
        let ax = self.cpu.ax;

        match ax {
            0x0000 => self.int31h_allocate_descriptors(),
            0x0001 => self.int31h_free_descriptor(),
            0x0006 => self.int31h_get_segment_base(),
            0x0007 => self.int31h_set_segment_base(),
            0x0008 => self.int31h_get_segment_limit(),
            0x0009 => self.int31h_set_segment_limit(),
            0x0500 => self.int31h_get_free_memory_info(),
            0x0501 => self.int31h_allocate_memory(),
            0x0502 => self.int31h_free_memory(),
            _ => {
                // Unsupported function - set carry flag to indicate error
                self.set_carry_flag(true);
                self.cpu.ax = 0x8001u32; // Function not supported
                51
            }
        }
    }

    /// INT 31h, AX=0000h - Allocate LDT Descriptors
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_allocate_descriptors(&mut self) -> u32 {
        let count = self.cpu.cx;

        match self.cpu.memory.dpmi.allocate_descriptor(count as u16) {
            Ok(selector) => {
                self.cpu.ax = selector as u32; // Base selector
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0001h - Free LDT Descriptor
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_free_descriptor(&mut self) -> u32 {
        let selector = self.cpu.bx;

        match self.cpu.memory.dpmi.free_descriptor(selector as u16) {
            Ok(()) => {
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0006h - Get Segment Base Address
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_get_segment_base(&mut self) -> u32 {
        let selector = self.cpu.bx;

        match self.cpu.memory.dpmi.get_segment_base(selector as u16) {
            Ok(base) => {
                self.cpu.cx = (base >> 16) & 0xFFFF; // High word
                self.cpu.dx = base & 0xFFFF; // Low word
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0007h - Set Segment Base Address
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_set_segment_base(&mut self) -> u32 {
        let selector = self.cpu.bx;
        let base = (self.cpu.cx << 16) | self.cpu.dx;

        match self.cpu.memory.dpmi.set_segment_base(selector as u16, base) {
            Ok(()) => {
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0008h - Get Segment Limit
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_get_segment_limit(&mut self) -> u32 {
        let selector = self.cpu.bx;

        match self.cpu.memory.dpmi.get_segment_limit(selector as u16) {
            Ok(limit) => {
                self.cpu.cx = (limit >> 16) & 0xFFFF; // High word
                self.cpu.dx = limit & 0xFFFF; // Low word
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0009h - Set Segment Limit
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_set_segment_limit(&mut self) -> u32 {
        let selector = self.cpu.bx;
        let limit = (self.cpu.cx << 16) | self.cpu.dx;

        match self
            .cpu
            .memory
            .dpmi
            .set_segment_limit(selector as u16, limit)
        {
            Ok(()) => {
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0500h - Get Free Memory Information
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_get_free_memory_info(&mut self) -> u32 {
        let (largest, max_unlocked, _lockable) = self.cpu.memory.dpmi.get_free_memory_info();

        // ES:DI points to buffer that receives memory info structure
        // For simplicity, we'll just set registers
        self.cpu.bx = largest & 0xFFFF;
        self.cpu.cx = (largest >> 16) & 0xFFFF;
        self.cpu.dx = max_unlocked & 0xFFFF;
        self.set_carry_flag(false);
        51
    }

    /// INT 31h, AX=0501h - Allocate Memory Block
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_allocate_memory(&mut self) -> u32 {
        let size = (self.cpu.bx << 16) | self.cpu.cx;

        match self.cpu.memory.dpmi.allocate_memory(size) {
            Ok((linear_addr, handle)) => {
                self.cpu.bx = (linear_addr >> 16) & 0xFFFF; // Linear address high
                self.cpu.cx = linear_addr & 0xFFFF; // Linear address low
                self.cpu.si = (handle >> 16) & 0xFFFF; // Handle high
                self.cpu.di = handle & 0xFFFF; // Handle low
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// INT 31h, AX=0502h - Free Memory Block
    #[allow(dead_code)] // Called from handle_int31h
    fn int31h_free_memory(&mut self) -> u32 {
        let handle = (self.cpu.si << 16) | self.cpu.di;

        match self.cpu.memory.dpmi.free_memory(handle) {
            Ok(()) => {
                self.set_carry_flag(false);
            }
            Err(err_code) => {
                self.cpu.ax = err_code as u32;
                self.set_carry_flag(true);
            }
        }
        51
    }

    /// Get a reference to the bus
    pub fn bus(&self) -> &PcBus {
        &self.cpu.memory
    }

    /// Get a mutable reference to the bus
    pub fn bus_mut(&mut self) -> &mut PcBus {
        &mut self.cpu.memory
    }

    /// Whether the ROM BIOS has been installed (POST ran), so hardware
    /// events go through the emulated chips and the interrupt vectors
    pub fn bios_installed(&self) -> bool {
        self.interrupt_vector(0x09) != (0, 0)
    }

    /// Unhalt the CPU (used when keyboard input arrives)
    /// This wakes up the CPU from a halted state caused by INT 16h AH=00h waiting for input
    pub fn unhalt(&mut self) {
        self.cpu.set_halted(false);
    }

    /// Get CPU register state for debugging/save states
    pub fn get_registers(&self) -> CpuRegisters {
        CpuRegisters {
            ax: self.cpu.ax,
            bx: self.cpu.bx,
            cx: self.cpu.cx,
            dx: self.cpu.dx,
            si: self.cpu.si,
            di: self.cpu.di,
            bp: self.cpu.bp,
            sp: self.cpu.sp,
            cs: self.cpu.cs,
            ds: self.cpu.ds,
            es: self.cpu.es,
            ss: self.cpu.ss,
            ip: self.cpu.ip,
            flags: self.cpu.flags,
            model: self.cpu.model(),
        }
    }

    /// Set CPU register state (for loading save states)
    ///
    /// Note: PC systems don't use save states, but this is kept for API compatibility
    #[allow(dead_code)]
    pub fn set_registers(&mut self, regs: &CpuRegisters) {
        self.cpu.ax = regs.ax;
        self.cpu.bx = regs.bx;
        self.cpu.cx = regs.cx;
        self.cpu.dx = regs.dx;
        self.cpu.si = regs.si;
        self.cpu.di = regs.di;
        self.cpu.bp = regs.bp;
        self.cpu.sp = regs.sp;
        self.cpu.cs = regs.cs;
        self.cpu.ds = regs.ds;
        self.cpu.es = regs.es;
        self.cpu.ss = regs.ss;
        self.cpu.ip = regs.ip;
        self.cpu.flags = regs.flags;
        self.cpu.set_model(regs.model);
    }

    /// Get total cycles executed
    #[allow(dead_code)]
    pub fn cycles(&self) -> u64 {
        self.cpu.cycles
    }

    /// Log a notice that a stub interrupt handler was called
    /// This helps identify which interrupts are not fully implemented
    fn log_stub_interrupt(&self, int_num: u8, ah: Option<u8>, description: &str) {
        if let Some(ah_val) = ah {
            eprintln!(
                "NOTICE: Stub interrupt handler called: INT 0x{:02X}, AH=0x{:02X} ({}) at {:04X}:{:04X}",
                int_num, ah_val, description, self.cpu.cs, self.cpu.ip
            );
        } else {
            eprintln!(
                "NOTICE: Stub interrupt handler called: INT 0x{:02X} ({}) at {:04X}:{:04X}",
                int_num, description, self.cpu.cs, self.cpu.ip
            );
        }
    }

    /// Convert PC scancode to ASCII character
    /// Handles Ctrl, Shift, and Alt modifiers
    fn scancode_to_ascii(&self, scancode: u8) -> u8 {
        use crate::keyboard::*;

        // Extended ASCII character constants for AltGr combinations
        const SECTION_SIGN: u8 = 0xA7; // §
        const CENT_SIGN: u8 = 0xA2; // ¢
        const AE_LIGATURE: u8 = 0xE6; // æ

        // Skip break codes (high bit set)
        if scancode & 0x80 != 0 {
            return 0;
        }

        // Check modifier states
        let ctrl_pressed = self.cpu.memory.keyboard.is_ctrl_pressed();
        let shift_pressed = self.cpu.memory.keyboard.is_shift_pressed();
        let altgr_pressed = self.cpu.memory.keyboard.is_altgr_pressed();

        // Handle Ctrl+key combinations for letters (generate control characters)
        if ctrl_pressed {
            match scancode {
                SCANCODE_A => return 0x01, // Ctrl+A
                SCANCODE_B => return 0x02, // Ctrl+B
                SCANCODE_C => return 0x03, // Ctrl+C (break)
                SCANCODE_D => return 0x04, // Ctrl+D
                SCANCODE_E => return 0x05, // Ctrl+E
                SCANCODE_F => return 0x06, // Ctrl+F
                SCANCODE_G => return 0x07, // Ctrl+G (bell)
                SCANCODE_H => return 0x08, // Ctrl+H (backspace)
                SCANCODE_I => return 0x09, // Ctrl+I (tab)
                SCANCODE_J => return 0x0A, // Ctrl+J (line feed)
                SCANCODE_K => return 0x0B, // Ctrl+K
                SCANCODE_L => return 0x0C, // Ctrl+L (form feed)
                SCANCODE_M => return 0x0D, // Ctrl+M (carriage return)
                SCANCODE_N => return 0x0E, // Ctrl+N
                SCANCODE_O => return 0x0F, // Ctrl+O
                SCANCODE_P => return 0x10, // Ctrl+P
                SCANCODE_Q => return 0x11, // Ctrl+Q
                SCANCODE_R => return 0x12, // Ctrl+R
                SCANCODE_S => return 0x13, // Ctrl+S
                SCANCODE_T => return 0x14, // Ctrl+T
                SCANCODE_U => return 0x15, // Ctrl+U
                SCANCODE_V => return 0x16, // Ctrl+V
                SCANCODE_W => return 0x17, // Ctrl+W
                SCANCODE_X => return 0x18, // Ctrl+X
                SCANCODE_Y => return 0x19, // Ctrl+Y
                SCANCODE_Z => return 0x1A, // Ctrl+Z (suspend)
                _ => {}
            }
        }

        // Handle AltGr combinations (for international characters)
        // Common US International keyboard layout
        if altgr_pressed {
            match scancode {
                SCANCODE_2 => return b'@',
                SCANCODE_3 => return b'#',
                SCANCODE_4 => return b'$',
                SCANCODE_5 => return SECTION_SIGN, // § (section sign)
                SCANCODE_7 => return b'{',
                SCANCODE_8 => return b'[',
                SCANCODE_9 => return b']',
                SCANCODE_0 => return b'}',
                SCANCODE_EQUALS => return b'\\',
                SCANCODE_Q => return AE_LIGATURE, // æ (ae ligature)
                SCANCODE_E => return CENT_SIGN,   // ¢ (cent sign)
                SCANCODE_BACKSLASH => return b'|',
                _ => {}
            }
        }

        // Handle letters with Shift modifier
        if shift_pressed {
            match scancode {
                SCANCODE_A => return b'A',
                SCANCODE_B => return b'B',
                SCANCODE_C => return b'C',
                SCANCODE_D => return b'D',
                SCANCODE_E => return b'E',
                SCANCODE_F => return b'F',
                SCANCODE_G => return b'G',
                SCANCODE_H => return b'H',
                SCANCODE_I => return b'I',
                SCANCODE_J => return b'J',
                SCANCODE_K => return b'K',
                SCANCODE_L => return b'L',
                SCANCODE_M => return b'M',
                SCANCODE_N => return b'N',
                SCANCODE_O => return b'O',
                SCANCODE_P => return b'P',
                SCANCODE_Q => return b'Q',
                SCANCODE_R => return b'R',
                SCANCODE_S => return b'S',
                SCANCODE_T => return b'T',
                SCANCODE_U => return b'U',
                SCANCODE_V => return b'V',
                SCANCODE_W => return b'W',
                SCANCODE_X => return b'X',
                SCANCODE_Y => return b'Y',
                SCANCODE_Z => return b'Z',
                // Shifted number keys
                SCANCODE_0 => return b')',
                SCANCODE_1 => return b'!',
                SCANCODE_2 => return b'@',
                SCANCODE_3 => return b'#',
                SCANCODE_4 => return b'$',
                SCANCODE_5 => return b'%',
                SCANCODE_6 => return b'^',
                SCANCODE_7 => return b'&',
                SCANCODE_8 => return b'*',
                SCANCODE_9 => return b'(',
                // Shifted punctuation
                SCANCODE_COMMA => return b'<',
                SCANCODE_PERIOD => return b'>',
                SCANCODE_SLASH => return b'?',
                SCANCODE_SEMICOLON => return b':',
                SCANCODE_APOSTROPHE => return b'"',
                SCANCODE_LEFT_BRACKET => return b'{',
                SCANCODE_RIGHT_BRACKET => return b'}',
                SCANCODE_BACKSLASH => return b'|',
                SCANCODE_MINUS => return b'_',
                SCANCODE_EQUALS => return b'+',
                SCANCODE_BACKTICK => return b'~',
                _ => {}
            }
        }

        // Normal character mapping (without modifiers)
        match scancode {
            SCANCODE_A => b'a',
            SCANCODE_B => b'b',
            SCANCODE_C => b'c',
            SCANCODE_D => b'd',
            SCANCODE_E => b'e',
            SCANCODE_F => b'f',
            SCANCODE_G => b'g',
            SCANCODE_H => b'h',
            SCANCODE_I => b'i',
            SCANCODE_J => b'j',
            SCANCODE_K => b'k',
            SCANCODE_L => b'l',
            SCANCODE_M => b'm',
            SCANCODE_N => b'n',
            SCANCODE_O => b'o',
            SCANCODE_P => b'p',
            SCANCODE_Q => b'q',
            SCANCODE_R => b'r',
            SCANCODE_S => b's',
            SCANCODE_T => b't',
            SCANCODE_U => b'u',
            SCANCODE_V => b'v',
            SCANCODE_W => b'w',
            SCANCODE_X => b'x',
            SCANCODE_Y => b'y',
            SCANCODE_Z => b'z',
            SCANCODE_0 => b'0',
            SCANCODE_1 => b'1',
            SCANCODE_2 => b'2',
            SCANCODE_3 => b'3',
            SCANCODE_4 => b'4',
            SCANCODE_5 => b'5',
            SCANCODE_6 => b'6',
            SCANCODE_7 => b'7',
            SCANCODE_8 => b'8',
            SCANCODE_9 => b'9',
            SCANCODE_SPACE => b' ',
            SCANCODE_ENTER => b'\r', // Carriage return (0x0D) - DOS expects CR not LF
            SCANCODE_BACKSPACE => 0x08,
            SCANCODE_TAB => b'\t',
            SCANCODE_ESC => 0x1B,
            SCANCODE_COMMA => b',',
            SCANCODE_PERIOD => b'.',
            SCANCODE_SLASH => b'/',
            SCANCODE_SEMICOLON => b';',
            SCANCODE_APOSTROPHE => b'\'',
            SCANCODE_LEFT_BRACKET => b'[',
            SCANCODE_RIGHT_BRACKET => b']',
            SCANCODE_BACKSLASH => b'\\',
            SCANCODE_MINUS => b'-',
            SCANCODE_EQUALS => b'=',
            SCANCODE_BACKTICK => b'`',
            _ => 0, // No ASCII equivalent
        }
    }
}

/// Convert PC scancode to ASCII character (simplified mapping)
/// This is kept for compatibility but should not be used internally
#[allow(dead_code)]
fn scancode_to_ascii(scancode: u8) -> u8 {
    use crate::keyboard::*;

    // Skip break codes (high bit set)
    if scancode & 0x80 != 0 {
        return 0;
    }

    match scancode {
        SCANCODE_A => b'a',
        SCANCODE_B => b'b',
        SCANCODE_C => b'c',
        SCANCODE_D => b'd',
        SCANCODE_E => b'e',
        SCANCODE_F => b'f',
        SCANCODE_G => b'g',
        SCANCODE_H => b'h',
        SCANCODE_I => b'i',
        SCANCODE_J => b'j',
        SCANCODE_K => b'k',
        SCANCODE_L => b'l',
        SCANCODE_M => b'm',
        SCANCODE_N => b'n',
        SCANCODE_O => b'o',
        SCANCODE_P => b'p',
        SCANCODE_Q => b'q',
        SCANCODE_R => b'r',
        SCANCODE_S => b's',
        SCANCODE_T => b't',
        SCANCODE_U => b'u',
        SCANCODE_V => b'v',
        SCANCODE_W => b'w',
        SCANCODE_X => b'x',
        SCANCODE_Y => b'y',
        SCANCODE_Z => b'z',
        SCANCODE_0 => b'0',
        SCANCODE_1 => b'1',
        SCANCODE_2 => b'2',
        SCANCODE_3 => b'3',
        SCANCODE_4 => b'4',
        SCANCODE_5 => b'5',
        SCANCODE_6 => b'6',
        SCANCODE_7 => b'7',
        SCANCODE_8 => b'8',
        SCANCODE_9 => b'9',
        SCANCODE_SPACE => b' ',
        SCANCODE_ENTER => b'\r', // Carriage return (0x0D) - DOS expects CR not LF
        SCANCODE_BACKSPACE => 0x08,
        SCANCODE_TAB => b'\t',
        SCANCODE_ESC => 0x1B,
        SCANCODE_COMMA => b',',
        SCANCODE_PERIOD => b'.',
        SCANCODE_SLASH => b'/',
        SCANCODE_SEMICOLON => b';',
        SCANCODE_APOSTROPHE => b'\'',
        SCANCODE_LEFT_BRACKET => b'[',
        SCANCODE_RIGHT_BRACKET => b']',
        SCANCODE_BACKSLASH => b'\\',
        SCANCODE_MINUS => b'-',
        SCANCODE_EQUALS => b'=',
        SCANCODE_BACKTICK => b'`',
        _ => 0, // No ASCII equivalent
    }
}

/// CPU register state for save/load
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CpuRegisters {
    pub ax: u32,
    pub bx: u32,
    pub cx: u32,
    pub dx: u32,
    pub si: u32,
    pub di: u32,
    pub bp: u32,
    pub sp: u32,
    pub cs: u16,
    pub ds: u16,
    pub es: u16,
    pub ss: u16,
    pub ip: u32,
    pub flags: u32,
    #[serde(default)]
    pub model: CpuModel,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn test_cpu_initialization() {
        let bus = PcBus::new();
        let cpu = PcCpu::new(bus);

        // Check PC boot state
        assert_eq!(cpu.cpu.cs, 0xFFFF);
        assert_eq!(cpu.cpu.ip, 0x0000u32);
        assert_eq!(cpu.cpu.ss, 0x0000);
        assert_eq!(cpu.cpu.sp, 0xFFFEu32);
    }

    #[test]
    fn test_cpu_reset() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Modify some registers
        cpu.cpu.ax = 0x1234;
        cpu.cpu.cs = 0x0100;

        cpu.reset();

        // Should be back to boot state
        assert_eq!(cpu.cpu.ax, 0x0000u32);
        assert_eq!(cpu.cpu.cs, 0xFFFF);
        assert_eq!(cpu.cpu.ip, 0x0000u32);
    }

    #[test]
    fn test_register_save_load() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        cpu.cpu.ax = 0x1234;
        cpu.cpu.bx = 0x5678;
        cpu.cpu.cs = 0xABCD;

        let regs = cpu.get_registers();
        assert_eq!(regs.ax, 0x1234);
        assert_eq!(regs.bx, 0x5678);
        assert_eq!(regs.cs, 0xABCD);

        cpu.reset();
        assert_eq!(cpu.cpu.ax, 0x0000u32);

        cpu.set_registers(&regs);
        assert_eq!(cpu.cpu.ax, 0x1234u32);
        assert_eq!(cpu.cpu.bx, 0x5678u32);
        assert_eq!(cpu.cpu.cs, 0xABCD);
    }

    #[test]
    fn test_int13h_reset() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to a RAM location where we can write test code
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction at current IP
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=00h (reset)
        cpu.cpu.ax = 0x0000; // AH=00h (reset)
        cpu.cpu.dx = 0x0080; // DL=80h (hard drive)

        // Execute INT 13h
        let cycles = cpu.step();

        // Should have executed and advanced IP by 2
        assert_eq!(cpu.cpu.ip, ip.wrapping_add(2));

        // AH should be 0 (success)
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00);

        // Carry flag should be clear
        assert_eq!(cpu.cpu.flags & 0x0001, 0);

        // Should have taken cycles
        assert!(cycles > 0);
    }

    #[test]
    fn test_int13h_read_sectors_no_disk() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read sectors)
        cpu.cpu.ax = 0x0201; // AH=02h (read), AL=01 (1 sector)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer at 0x0000:0x7C00

        // Execute INT 13h
        cpu.step();

        // Should fail with timeout (no disk mounted)
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x80); // Status = timeout

        // Carry flag should be set (error)
        assert_eq!(cpu.cpu.flags & 0x0001, 1);
    }

    #[test]
    fn test_int13h_read_sectors_success() {
        let mut bus = PcBus::new();

        // Create a floppy image with test data
        let mut floppy = vec![0; 1474560]; // 1.44MB

        // Fill first sector with test pattern
        for (i, byte) in floppy.iter_mut().enumerate().take(512) {
            *byte = (i % 256) as u8;
        }

        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read sectors)
        cpu.cpu.ax = 0x0201; // AH=02h (read), AL=01 (1 sector)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer at 0x0000:0x7C00

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x01); // AL = sectors read

        // Carry flag should be clear
        assert_eq!(cpu.cpu.flags & 0x0001, 0);

        // Verify data was copied to buffer
        let buffer_addr = 0x7C00;
        assert_eq!(cpu.cpu.memory.read(buffer_addr), 0);
        assert_eq!(cpu.cpu.memory.read(buffer_addr + 255), 255);
        assert_eq!(cpu.cpu.memory.read(buffer_addr + 256), 0);
    }

    #[test]
    fn test_int13h_write_sectors() {
        let mut bus = PcBus::new();

        // Create a blank floppy image
        let floppy = vec![0; 1474560]; // 1.44MB
        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write test data to memory at 0x0000:0x7C00
        let buffer_addr = 0x7C00;
        for i in 0..512 {
            cpu.cpu.memory.write(buffer_addr + i, (i % 256) as u8);
        }

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=03h (write sectors)
        cpu.cpu.ax = 0x0301; // AH=03h (write), AL=01 (1 sector)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer at 0x0000:0x7C00

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x01); // AL = sectors written

        // Carry flag should be clear
        assert_eq!(cpu.cpu.flags & 0x0001, 0);

        // Verify data was written to floppy
        let floppy = cpu.cpu.memory.floppy_a().unwrap();
        assert_eq!(floppy[0], 0);
        assert_eq!(floppy[255], 255);
        assert_eq!(floppy[256], 0);
    }

    #[test]
    fn test_int13h_get_drive_params_floppy() {
        let mut bus = PcBus::new();
        // Mount a floppy disk so the drive exists
        bus.mount_floppy_a(vec![0u8; 1474560]); // 1.44MB floppy
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=08h (get drive params)
        cpu.cpu.ax = 0x0800; // AH=08h (get drive params)
        cpu.cpu.dx = 0x0000; // DL=00 (floppy A)

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success

        // Carry flag should be clear
        assert_eq!(cpu.cpu.flags & 0x0001, 0);

        // Check returned parameters (1.44MB floppy: 80 cylinders, 18 sectors, 2 heads)
        let ch = (cpu.cpu.cx >> 8) & 0xFF;
        let cl = cpu.cpu.cx & 0xFF;
        let sectors = cl & 0x3F;
        let cylinder_high = (cl & 0xC0) >> 6;
        let cylinder = (cylinder_high << 8) | ch;

        assert_eq!(cylinder, 79); // Max cylinder (0-based)
        assert_eq!(sectors, 18); // Sectors per track

        let dh = (cpu.cpu.dx >> 8) & 0xFF;
        assert_eq!(dh, 1); // Max head (0-based, so 2 heads = 0-1)

        // BL should indicate floppy type
        let bl = cpu.cpu.bx & 0xFF;
        assert_eq!(bl, 0x04); // 1.44MB floppy
    }

    #[test]
    fn test_int13h_get_drive_params_hard_drive() {
        let mut bus = PcBus::new();
        // Mount a hard drive so it exists
        bus.mount_hard_drive(vec![0u8; 10 * 1024 * 1024]); // 10MB hard drive
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=08h (get drive params)
        cpu.cpu.ax = 0x0800; // AH=08h (get drive params)
        cpu.cpu.dx = 0x0080; // DL=80h (hard drive C)
        cpu.cpu.es = 0x1234;
        cpu.cpu.di = 0x5678;

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success

        // Carry flag should be clear
        assert_eq!(cpu.cpu.flags & 0x0001, 0);

        // Blank 10MB image: translated geometry, 16 heads, 63 sectors, 20 cylinders
        let ch = (cpu.cpu.cx >> 8) & 0xFF;
        let cl = cpu.cpu.cx & 0xFF;
        let sectors = cl & 0x3F;
        let cylinder_high = (cl & 0xC0) >> 6;
        let cylinder = (cylinder_high << 8) | ch;

        assert_eq!(cylinder, 19); // Max cylinder (0-based)
        assert_eq!(sectors, 63); // Sectors per track

        let dh = (cpu.cpu.dx >> 8) & 0xFF;
        assert_eq!(dh, 15); // Max head (0-based)

        // Check DL = number of hard drives (should be 1)
        let dl = cpu.cpu.dx & 0xFF;
        assert_eq!(dl, 1); // 1 hard drive installed

        // ES:DI is left alone for fixed disks (IO.SYS keeps a pointer there)
        assert_eq!((cpu.cpu.es, cpu.cpu.di), (0x1234, 0x5678));
    }

    #[test]
    fn test_int13h_get_drive_params_returns_correct_drive_count() {
        // Test that INT 13h AH=08h returns correct drive count in DL
        let mut bus = PcBus::new();

        // Mount a hard drive
        bus.mount_hard_drive(vec![0u8; 10 * 1024 * 1024]);

        // Manually set the hard drive count in BDA
        // The system should read this value
        bus.write(BDA_HARD_DRIVE_COUNT, 1); // 1 hard drive

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=08h (get drive params), DL=80h (hard drive)
        cpu.cpu.ax = 0x0800;
        cpu.cpu.dx = 0x0080;

        // Execute INT 13h
        cpu.step();

        // Check that DL contains the number of hard drives
        let dl = cpu.cpu.dx & 0xFF;
        assert_eq!(dl, 1, "DL should contain number of hard drives (1)");

        // Test with floppy drives
        let mut bus2 = PcBus::new();
        bus2.mount_floppy_a(vec![0u8; 1474560]); // Mount floppy A
        let mut cpu2 = PcCpu::new(bus2);

        // Move CPU to RAM
        cpu2.cpu.cs = 0x0000;
        cpu2.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr2 = 0x1000;
        cpu2.cpu.memory.write(addr2, 0xCD); // INT
        cpu2.cpu.memory.write(addr2 + 1, 0x13); // 13h

        // Setup registers for AH=08h (get drive params), DL=00h (floppy A)
        cpu2.cpu.ax = 0x0800;
        cpu2.cpu.dx = 0x0000;

        // Execute INT 13h
        cpu2.step();

        // Check that DL contains the number of floppy drives (should be 1)
        let dl_floppy = cpu2.cpu.dx & 0xFF;
        assert_eq!(
            dl_floppy, 1,
            "DL should contain number of floppy drives (1)"
        );
    }

    #[test]
    fn test_int13h_unsupported_function() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for unsupported function (AH=FFh)
        cpu.cpu.ax = 0xFF00; // AH=FFh (unsupported)

        // Execute INT 13h
        cpu.step();

        // Should fail with invalid function
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x01); // Status = invalid function

        // Carry flag should be set (error)
        assert_eq!(cpu.cpu.flags & 0x0001, 1);
    }

    #[test]
    fn test_int13h_set_media_type() {
        use crate::bios::DISK_PARAMETER_TABLE_OFFSET;

        let mut bus = PcBus::new();

        // Mount a floppy drive
        bus.mount_floppy_a(vec![0u8; 1474560]); // 1.44MB floppy

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=18h (set media type)
        // CH = 80 tracks, CL = 18 sectors (1.44MB format)
        cpu.cpu.ax = 0x1800; // AH=18h
        cpu.cpu.cx = 0x5012; // CH=80, CL=18
        cpu.cpu.dx = 0x0000; // DL=00h (drive A:)

        // Execute INT 13h
        cpu.step();

        // Check success
        let ah = (cpu.cpu.ax >> 8) & 0xFF;
        assert_eq!(ah, 0x00, "AH should be 0 (success)");

        // Carry flag should be clear (success)
        assert_eq!(cpu.cpu.flags & 0x0001, 0, "Carry flag should be clear");

        // ES:DI should point to the Disk Base Table in BIOS ROM (F000:0250)
        assert_eq!(cpu.cpu.es, 0xF000, "ES should be 0xF000 (BIOS segment)");
        assert_eq!(
            cpu.cpu.di, DISK_PARAMETER_TABLE_OFFSET as u32,
            "DI should point to DPT offset"
        );
    }

    #[test]
    fn test_int13h_set_media_type_invalid_drive() {
        let bus = PcBus::new(); // No floppy mounted

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=18h with no drive mounted
        cpu.cpu.ax = 0x1800; // AH=18h
        cpu.cpu.cx = 0x5012; // CH=80, CL=18
        cpu.cpu.dx = 0x0000; // DL=00h (drive A:)

        // Execute INT 13h
        cpu.step();

        // Should fail with "drive not ready" error
        let ah = (cpu.cpu.ax >> 8) & 0xFF;
        assert_eq!(ah, 0x80, "AH should be 0x80 (drive not ready)");

        // Carry flag should be set (error)
        assert_eq!(cpu.cpu.flags & 0x0001, 1, "Carry flag should be set");
    }

    #[test]
    fn test_int13h_set_media_type_hard_drive() {
        let mut bus = PcBus::new();

        // Mount a hard drive
        bus.mount_hard_drive(vec![0u8; 10 * 1024 * 1024]);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=18h with hard drive (should fail)
        cpu.cpu.ax = 0x1800; // AH=18h
        cpu.cpu.cx = 0x5012; // CH=80, CL=18
        cpu.cpu.dx = 0x0080; // DL=80h (hard drive C:)

        // Execute INT 13h
        cpu.step();

        // Should fail with "invalid function" error (not valid for hard drives)
        let ah = (cpu.cpu.ax >> 8) & 0xFF;
        assert_eq!(ah, 0x01, "AH should be 0x01 (invalid function)");

        // Carry flag should be set (error)
        assert_eq!(cpu.cpu.flags & 0x0001, 1, "Carry flag should be set");
    }

    #[test]
    fn test_int13h_set_disk_type() {
        let mut bus = PcBus::new();

        // Mount a floppy drive
        bus.mount_floppy_a(vec![0u8; 1474560]); // 1.44MB floppy

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=17h (set disk type)
        // AL = 02h (floppy with change detection)
        cpu.cpu.ax = 0x1702; // AH=17h, AL=02h
        cpu.cpu.dx = 0x0000; // DL=00h (drive A:)

        // Execute INT 13h
        cpu.step();

        // Check success
        let ah = (cpu.cpu.ax >> 8) & 0xFF;
        assert_eq!(ah, 0x00, "AH should be 0 (success)");

        // Carry flag should be clear (success)
        assert_eq!(cpu.cpu.flags & 0x0001, 0, "Carry flag should be clear");
    }

    #[test]
    fn test_int13h_set_disk_type_invalid_drive() {
        let bus = PcBus::new(); // No floppy mounted

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=17h with no drive mounted
        cpu.cpu.ax = 0x1702; // AH=17h, AL=02h
        cpu.cpu.dx = 0x0000; // DL=00h (drive A:)

        // Execute INT 13h
        cpu.step();

        // Should fail with "drive not ready" error
        let ah = (cpu.cpu.ax >> 8) & 0xFF;
        assert_eq!(ah, 0x80, "AH should be 0x80 (drive not ready)");

        // Carry flag should be set (error)
        assert_eq!(cpu.cpu.flags & 0x0001, 1, "Carry flag should be set");
    }

    #[test]
    fn test_int13h_set_disk_type_hard_drive() {
        let mut bus = PcBus::new();

        // Mount a hard drive
        bus.mount_hard_drive(vec![0u8; 10 * 1024 * 1024]);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let addr = 0x1000;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=17h with hard drive (should fail)
        cpu.cpu.ax = 0x1702; // AH=17h, AL=02h
        cpu.cpu.dx = 0x0080; // DL=80h (hard drive C:)

        // Execute INT 13h
        cpu.step();

        // Should fail with "invalid function" error (not valid for hard drives)
        let ah = (cpu.cpu.ax >> 8) & 0xFF;
        assert_eq!(ah, 0x01, "AH should be 0x01 (invalid function)");

        // Carry flag should be set (error)
        assert_eq!(cpu.cpu.flags & 0x0001, 1, "Carry flag should be set");
    }

    #[test]
    fn test_int13h_read_multiple_sectors() {
        let mut bus = PcBus::new();

        // Create a floppy image with test data
        let mut floppy = vec![0; 1474560]; // 1.44MB

        // Fill first 3 sectors with different patterns
        for sector in 0..3 {
            for i in 0..512 {
                floppy[sector * 512 + i] = ((sector * 100 + i) % 256) as u8;
            }
        }

        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read 3 sectors)
        cpu.cpu.ax = 0x0203; // AH=02h (read), AL=03 (3 sectors)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer at 0x0000:0x7C00

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x03); // AL = 3 sectors read

        // Verify all 3 sectors were read
        let buffer_addr = 0x7C00;
        assert_eq!(cpu.cpu.memory.read(buffer_addr), 0); // Sector 0, byte 0
        assert_eq!(cpu.cpu.memory.read(buffer_addr + 512), 100); // Sector 1, byte 0
        assert_eq!(cpu.cpu.memory.read(buffer_addr + 1024), 200); // Sector 2, byte 0
    }

    #[test]
    fn test_int16h_read_keystroke() {
        use crate::keyboard::SCANCODE_A;

        let mut bus = PcBus::new();

        // Add a key to the keyboard buffer
        bus.keyboard.key_press(SCANCODE_A);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 16h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x16); // 16h

        // Setup registers for AH=00h (read keystroke)
        cpu.cpu.ax = 0x0000; // AH=00h

        // Execute INT 16h
        cpu.step();

        // Should return scancode in AH, ASCII in AL
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, SCANCODE_A as u32); // AH = scancode
        assert_eq!(cpu.cpu.ax & 0xFF, b'a' as u32); // AL = ASCII 'a'
    }

    #[test]
    fn test_int16h_check_keystroke_available() {
        use crate::keyboard::SCANCODE_B;

        let mut bus = PcBus::new();

        // Add a key to the keyboard buffer
        bus.keyboard.key_press(SCANCODE_B);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 16h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x16); // 16h

        // Setup registers for AH=01h (check keystroke)
        cpu.cpu.ax = 0x0100; // AH=01h

        // Execute INT 16h
        cpu.step();

        // Should return scancode in AH, ASCII in AL, and ZF=0
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, SCANCODE_B as u32); // AH = scancode
        assert_eq!(cpu.cpu.ax & 0xFF, b'b' as u32); // AL = ASCII 'b'
        assert_eq!(cpu.cpu.flags & 0x0040, 0); // ZF = 0 (key available)

        // Key should still be in BDA buffer (check doesn't consume)
        // Read BDA buffer head and tail to verify key is still there
        let head = cpu.cpu.memory.read(0x041A) as u16 | ((cpu.cpu.memory.read(0x041B) as u16) << 8);
        let tail = cpu.cpu.memory.read(0x041C) as u16 | ((cpu.cpu.memory.read(0x041D) as u16) << 8);
        assert_ne!(head, tail, "BDA buffer should not be empty after check");
    }

    #[test]
    fn test_int16h_check_keystroke_not_available() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 16h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x16); // 16h

        // Setup registers for AH=01h (check keystroke)
        cpu.cpu.ax = 0x0100; // AH=01h

        // Execute INT 16h
        cpu.step();

        // Should return 0 and ZF=1 (no key)
        assert_eq!(cpu.cpu.ax, 0x0000u32);
        assert_eq!(cpu.cpu.flags & 0x0040, 0x0040); // ZF = 1 (no key available)
    }

    #[test]
    fn test_int16h_multiple_keystrokes() {
        use crate::keyboard::{SCANCODE_E, SCANCODE_H, SCANCODE_L, SCANCODE_O};

        let mut bus = PcBus::new();

        // Add multiple keys to simulate typing "HELLO"
        bus.keyboard.key_press(SCANCODE_H);
        bus.keyboard.key_press(SCANCODE_E);
        bus.keyboard.key_press(SCANCODE_L);
        bus.keyboard.key_press(SCANCODE_L);
        bus.keyboard.key_press(SCANCODE_O);

        let mut cpu = PcCpu::new(bus);

        // Read each keystroke
        let expected = vec![
            (SCANCODE_H, b'h'),
            (SCANCODE_E, b'e'),
            (SCANCODE_L, b'l'),
            (SCANCODE_L, b'l'),
            (SCANCODE_O, b'o'),
        ];

        for (expected_scan, expected_ascii) in expected {
            // Move CPU to RAM
            cpu.cpu.cs = 0x0000;
            cpu.cpu.ip = 0x1000;

            // Setup: Write INT 16h instruction
            let cs = cpu.cpu.cs;
            let ip = cpu.cpu.ip;
            let addr = ((cs as u32) << 4) + ip;

            cpu.cpu.memory.write(addr, 0xCD); // INT
            cpu.cpu.memory.write(addr + 1, 0x16); // 16h

            // Setup registers for AH=00h (read keystroke)
            cpu.cpu.ax = 0x0000;

            // Execute INT 16h
            cpu.step();

            // Verify scancode and ASCII
            assert_eq!((cpu.cpu.ax >> 8) & 0xFF, expected_scan as u32);
            assert_eq!(cpu.cpu.ax & 0xFF, expected_ascii as u32);
        }

        // Buffer should now be empty
        assert!(!cpu.cpu.memory.keyboard.has_data());
    }

    #[test]
    fn test_int10h_select_active_page() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=05h, AL=3 (select page 3)
        cpu.cpu.ax = 0x0503;

        // Execute INT 10h
        cpu.step();

        // Verify page was stored in BIOS data area
        assert_eq!(cpu.cpu.memory.read(0x462), 3);
    }

    #[test]
    fn test_int10h_write_char_only() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // Set cursor to known position (row 5, col 10)
        cpu.cpu.memory.write(0x450, 10); // Column
        cpu.cpu.memory.write(0x451, 5); // Row

        // Preset some data at position with attributes
        let video_offset = (5 * 80 + 10) * 2;
        let video_addr = 0xB8000 + video_offset;
        cpu.cpu.memory.write(video_addr, b'A'); // Preset char
        cpu.cpu.memory.write(video_addr + 1, 0x1F); // Preset attribute
        cpu.cpu.memory.write(video_addr + 2, b'B');
        cpu.cpu.memory.write(video_addr + 3, 0x2E);
        cpu.cpu.memory.write(video_addr + 4, b'C');
        cpu.cpu.memory.write(video_addr + 5, 0x3D);

        // AH=0Ah, AL='X', BH=0 (page), CX=3 (count)
        cpu.cpu.ax = 0x0A58; // 'X'
        cpu.cpu.bx = 0x0000;
        cpu.cpu.cx = 3;

        // Execute INT 10h
        cpu.step();

        // Verify characters were written without changing attributes
        assert_eq!(cpu.cpu.memory.read(video_addr), b'X');
        assert_eq!(cpu.cpu.memory.read(video_addr + 1), 0x1F); // Attribute unchanged
        assert_eq!(cpu.cpu.memory.read(video_addr + 2), b'X');
        assert_eq!(cpu.cpu.memory.read(video_addr + 3), 0x2E); // Attribute unchanged
        assert_eq!(cpu.cpu.memory.read(video_addr + 4), b'X');
        assert_eq!(cpu.cpu.memory.read(video_addr + 5), 0x3D); // Attribute unchanged
    }

    #[test]
    fn test_int10h_write_pixel() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=0Ch, AL=14 (color yellow in mode 13h), CX=100 (x), DX=50 (y)
        cpu.cpu.ax = 0x0C0E; // Color 14
        cpu.cpu.cx = 100; // X
        cpu.cpu.dx = 50; // Y

        // Execute INT 10h
        cpu.step();

        // Verify pixel was written (Mode 13h: 0xA0000 + y*320 + x)
        let offset = 50 * 320 + 100;
        let pixel_addr = 0xA0000 + offset;
        assert_eq!(cpu.cpu.memory.read(pixel_addr), 14);
    }

    #[test]
    fn test_int10h_read_pixel() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write test pixel first
        let offset = 75 * 320 + 150;
        let pixel_addr = 0xA0000 + offset;
        cpu.cpu.memory.write(pixel_addr, 42); // Write color 42

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=0Dh, CX=150 (x), DX=75 (y)
        cpu.cpu.ax = 0x0D00;
        cpu.cpu.cx = 150; // X
        cpu.cpu.dx = 75; // Y

        // Execute INT 10h
        cpu.step();

        // Verify color was returned in AL
        assert_eq!(cpu.cpu.ax & 0xFF, 42);
    }

    #[test]
    fn test_int10h_scroll_up_clear() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Fill window with test data
        for row in 5..=10 {
            for col in 10..=20 {
                let offset = (row * 80 + col) * 2;
                let video_addr = 0xB8000 + offset;
                cpu.cpu.memory.write(video_addr, b'X');
                cpu.cpu.memory.write(video_addr + 1, 0x07);
            }
        }

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=06h, AL=0 (clear), BH=0x1F (attribute), CH,CL=5,10 (top), DH,DL=10,20 (bottom)
        cpu.cpu.ax = 0x0600; // Clear
        cpu.cpu.bx = 0x1F00; // Attribute
        cpu.cpu.cx = 0x050A; // Row 5, Col 10
        cpu.cpu.dx = 0x0A14; // Row 10, Col 20

        // Execute INT 10h
        cpu.step();

        // Verify window was cleared with new attribute
        for row in 5..=10 {
            for col in 10..=20 {
                let offset = (row * 80 + col) * 2;
                let video_addr = 0xB8000 + offset;
                assert_eq!(cpu.cpu.memory.read(video_addr), b' ');
                assert_eq!(cpu.cpu.memory.read(video_addr + 1), 0x1F);
            }
        }
    }

    #[test]
    fn test_int10h_scroll_up_lines() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Fill window with identifiable data (row number as character)
        for row in 0..=5 {
            for col in 0..=10 {
                let offset = (row * 80 + col) * 2;
                let video_addr = 0xB8000 + offset;
                cpu.cpu.memory.write(video_addr, b'0' + (row as u8));
                cpu.cpu.memory.write(video_addr + 1, 0x07);
            }
        }

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=06h, AL=2 (scroll 2 lines), BH=0x07, CH,CL=0,0, DH,DL=5,10
        cpu.cpu.ax = 0x0602; // Scroll 2 lines
        cpu.cpu.bx = 0x0700;
        cpu.cpu.cx = 0x0000; // Top-left: 0,0
        cpu.cpu.dx = 0x050A; // Bottom-right: 5,10

        // Execute INT 10h
        cpu.step();

        // Verify lines were scrolled up by 2
        // Row 0 should now contain what was in row 2 ('2')
        let video_addr = 0xB8000;
        assert_eq!(cpu.cpu.memory.read(video_addr), b'2');

        // Row 1 should now contain what was in row 3 ('3')
        let video_addr = 0xB8000 + 80 * 2;
        assert_eq!(cpu.cpu.memory.read(video_addr), b'3');

        // Rows 4-5 should be filled with spaces
        let video_addr = 0xB8000 + (4 * 80) * 2;
        assert_eq!(cpu.cpu.memory.read(video_addr), b' ');
        let video_addr = 0xB8000 + (5 * 80) * 2;
        assert_eq!(cpu.cpu.memory.read(video_addr), b' ');
    }

    #[test]
    fn test_int10h_scroll_down_lines() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Fill window with identifiable data (row number as character)
        for row in 0..=5 {
            for col in 0..=10 {
                let offset = (row * 80 + col) * 2;
                let video_addr = 0xB8000 + offset;
                cpu.cpu.memory.write(video_addr, b'0' + (row as u8));
                cpu.cpu.memory.write(video_addr + 1, 0x07);
            }
        }

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=07h, AL=2 (scroll 2 lines), BH=0x07, CH,CL=0,0, DH,DL=5,10
        cpu.cpu.ax = 0x0702; // Scroll down 2 lines
        cpu.cpu.bx = 0x0700;
        cpu.cpu.cx = 0x0000; // Top-left: 0,0
        cpu.cpu.dx = 0x050A; // Bottom-right: 5,10

        // Execute INT 10h
        cpu.step();

        // Verify lines were scrolled down by 2
        // Rows 0-1 should be filled with spaces
        let video_addr = 0xB8000;
        assert_eq!(cpu.cpu.memory.read(video_addr), b' ');
        let video_addr = 0xB8000 + 80 * 2;
        assert_eq!(cpu.cpu.memory.read(video_addr), b' ');

        // Row 2 should now contain what was in row 0 ('0')
        let video_addr = 0xB8000 + (2 * 80) * 2;
        assert_eq!(cpu.cpu.memory.read(video_addr), b'0');

        // Row 3 should now contain what was in row 1 ('1')
        let video_addr = 0xB8000 + (3 * 80) * 2;
        assert_eq!(cpu.cpu.memory.read(video_addr), b'1');
    }

    #[test]
    fn test_int10h_display_combination() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 10h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x10); // 10h

        // AH=1Ah, AL=00h (get display combination)
        cpu.cpu.ax = 0x1A00;

        // Execute INT 10h
        cpu.step();

        // Verify function supported (AL=1Ah) and VGA returned
        assert_eq!(cpu.cpu.ax & 0xFF, 0x1A);
        assert_eq!(cpu.cpu.bx, 0x0008u32); // VGA with color display
    }

    #[test]
    fn test_int21h_open_file() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // Write filename at DS:DX
        let filename_addr = 0x2000u32;
        let filename = b"IO.SYS\0";
        for (i, &byte) in filename.iter().enumerate() {
            cpu.cpu.memory.write(filename_addr + i as u32, byte);
        }

        // AH=3Dh (open file), AL=00h (read only)
        cpu.cpu.ax = 0x3D00;
        cpu.cpu.ds = 0x0000;
        cpu.cpu.dx = 0x2000;

        // Execute INT 21h
        cpu.step();

        // Verify carry flag is set (file not found)
        assert!(cpu.get_carry_flag());
        // Verify error code is 02h (file not found)
        assert_eq!(cpu.cpu.ax & 0xFF, 0x02);
    }

    #[test]
    fn test_int21h_create_file() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // Write filename at DS:DX
        let filename_addr = 0x2000u32;
        let filename = b"TEST.TXT\0";
        for (i, &byte) in filename.iter().enumerate() {
            cpu.cpu.memory.write(filename_addr + i as u32, byte);
        }

        // AH=3Ch (create file), CX=0 (normal attributes)
        cpu.cpu.ax = 0x3C00;
        cpu.cpu.cx = 0x0000;
        cpu.cpu.ds = 0x0000;
        cpu.cpu.dx = 0x2000;

        // Execute INT 21h
        cpu.step();

        // Verify carry flag is set (not implemented, returns error)
        assert!(cpu.get_carry_flag());
    }

    #[test]
    fn test_int21h_read_file_invalid_handle() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // AH=3Fh (read file), BX=file handle >= 5, CX=bytes to read
        cpu.cpu.ax = 0x3F00;
        cpu.cpu.bx = 0x0005; // file handle (user file, not supported)
        cpu.cpu.cx = 0x0040; // 64 bytes
        cpu.cpu.ds = 0x0000;
        cpu.cpu.dx = 0x3000; // buffer address

        // Execute INT 21h
        cpu.step();

        // Verify error (CF set) since file handles >= 5 are not supported
        assert!(cpu.get_carry_flag());
        // Verify error code (invalid handle)
        assert_eq!(cpu.cpu.ax, DOS_ERROR_INVALID_HANDLE as u32);
    }

    #[test]
    fn test_int21h_read_file_stdin() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // AH=3Fh (read file), BX=0 (stdin), CX=bytes to read
        cpu.cpu.ax = 0x3F00;
        cpu.cpu.bx = 0x0000; // stdin
        cpu.cpu.cx = 0x0040; // 64 bytes
        cpu.cpu.ds = 0x0000;
        cpu.cpu.dx = 0x3000; // buffer address

        // Execute INT 21h
        cpu.step();

        // Verify no error (CF clear) for stdin
        assert!(!cpu.get_carry_flag());
        // Verify 0 bytes read (EOF/no input available)
        assert_eq!(cpu.cpu.ax, 0x0000u32);
    }

    #[test]
    fn test_int21h_write_file_invalid_handle() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // AH=40h (write file), BX=file handle >= 5, CX=bytes to write
        cpu.cpu.ax = 0x4000;
        cpu.cpu.bx = 0x0005; // file handle (user file, not supported)
        cpu.cpu.cx = 0x0020; // 32 bytes
        cpu.cpu.ds = 0x0000;
        cpu.cpu.dx = 0x3000; // buffer address

        // Execute INT 21h
        cpu.step();

        // Verify error (CF set) since file handles >= 5 are not supported
        assert!(cpu.get_carry_flag());
        // Verify error code (invalid handle)
        assert_eq!(cpu.cpu.ax, DOS_ERROR_INVALID_HANDLE as u32);
    }

    #[test]
    fn test_int21h_write_file_stdout() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // AH=40h (write file), BX=1 (stdout), CX=bytes to write
        cpu.cpu.ax = 0x4000;
        cpu.cpu.bx = 0x0001; // stdout
        cpu.cpu.cx = 0x0020; // 32 bytes
        cpu.cpu.ds = 0x0000;
        cpu.cpu.dx = 0x3000; // buffer address

        // Execute INT 21h
        cpu.step();

        // Verify no error (CF clear) for stdout
        assert!(!cpu.get_carry_flag());
        // Verify all bytes reported as written
        assert_eq!(cpu.cpu.ax, 0x0020u32);
    }

    #[test]
    fn test_int21h_close_file_invalid_handle() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // AH=3Eh (close file), BX=file handle >= 5
        cpu.cpu.ax = 0x3E00;
        cpu.cpu.bx = 0x0005; // file handle (user file, not supported)

        // Execute INT 21h
        cpu.step();

        // Verify error (CF set) since file handles >= 5 are not supported
        assert!(cpu.get_carry_flag());
        // Verify error code (invalid handle)
        assert_eq!(cpu.cpu.ax, DOS_ERROR_INVALID_HANDLE as u32);
    }

    #[test]
    fn test_int21h_close_file_stdout() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 21h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x21); // 21h

        // AH=3Eh (close file), BX=1 (stdout)
        cpu.cpu.ax = 0x3E00;
        cpu.cpu.bx = 0x0001; // stdout (standard handle, cannot be closed but no error)

        // Execute INT 21h
        cpu.step();

        // Verify no error (CF clear) for standard handles
        assert!(!cpu.get_carry_flag());
    }

    #[test]
    fn test_int11h_equipment_list() {
        use crate::bus::VideoAdapterType;

        // Test with default configuration (CGA, no floppies)
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 11h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x11); // 11h

        // Execute INT 11h
        cpu.step();

        // Equipment flags should reflect no floppy drives (bit 0 = 0)
        // CGA 80x25 (bits 4-5 = 10)
        let equipment = cpu.cpu.ax;
        assert_eq!(equipment & 0x01, 0x00); // No floppy drives
        assert_eq!((equipment >> 4) & 0x03, 0b10); // CGA 80x25

        // Test with floppy drives mounted
        let mut bus = PcBus::new();
        bus.mount_floppy_a(vec![0; 1440 * 1024]); // 1.44MB floppy
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 11h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x11); // 11h

        // Execute INT 11h
        cpu.step();

        // Equipment flags should reflect one floppy drive
        let equipment = cpu.cpu.ax;
        assert_eq!(equipment & 0x01, 0x01); // Floppy drive installed
        assert_eq!((equipment >> 6) & 0x03, 0b00); // 1 floppy drive (0b00 = 1 drive)

        // Test with VGA adapter
        let mut bus = PcBus::new();
        bus.set_video_adapter_type(VideoAdapterType::Vga);
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 11h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x11); // 11h

        // Execute INT 11h
        cpu.step();

        // Equipment flags should reflect VGA (bits 4-5 = 00)
        let equipment = cpu.cpu.ax;
        assert_eq!((equipment >> 4) & 0x03, 0b00); // VGA
    }

    #[test]
    fn test_int13h_read_zero_sectors() {
        // Test that reading 0 sectors succeeds without error (DOS 6.21 compatibility)
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 13h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read), AL=00h (0 sectors)
        cpu.cpu.ax = 0x0200; // AH=02h (read), AL=00 (0 sectors)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00;

        // Execute INT 13h
        cpu.step();

        // Should succeed with AH=0, AL=0
        assert_eq!(cpu.cpu.ax, 0x0000u32);

        // Carry flag should be clear (success)
        assert!(!cpu.get_carry_flag());
    }

    #[test]
    fn test_int13h_write_zero_sectors() {
        // Test that writing 0 sectors succeeds without error
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 13h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=03h (write), AL=00h (0 sectors)
        cpu.cpu.ax = 0x0300; // AH=03h (write), AL=00 (0 sectors)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00;

        // Execute INT 13h
        cpu.step();

        // Should succeed with AH=0, AL=0
        assert_eq!(cpu.cpu.ax, 0x0000u32);

        // Carry flag should be clear (success)
        assert!(!cpu.get_carry_flag());
    }

    #[test]
    fn test_int15h_get_system_configuration() {
        // Test INT 15h AH=C0h (Get System Configuration)
        let mut bus = PcBus::new();

        // Load BIOS so the configuration table exists at F000:E000
        let bios = crate::bios::generate_minimal_bios(CpuModel::Intel8086);
        bus.load_bios(&bios);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 15h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x15); // 15h

        // Setup registers for AH=C0h
        cpu.cpu.ax = 0xC000; // AH=C0h

        // Execute INT 15h
        cpu.step();

        // Should succeed (CF clear, AH=0)
        assert!(!cpu.get_carry_flag());
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00);

        // ES:BX should point to configuration table (in BIOS ROM at F000:E000)
        assert_eq!(cpu.cpu.es, 0xF000);
        assert_eq!(cpu.cpu.bx, 0xE000u32);

        // Verify configuration table in memory
        let table_addr = ((cpu.cpu.es as u32) << 4) + cpu.cpu.bx;

        // First word should be 8 (number of bytes following)
        let size = cpu.cpu.memory.read(table_addr) as u16
            | ((cpu.cpu.memory.read(table_addr + 1) as u16) << 8);
        assert_eq!(size, 8);

        // Model byte should be 0xFE (PC/XT) - the default when using Intel8086
        let model = cpu.cpu.memory.read(table_addr + 2);
        assert_eq!(model, 0xFE);
    }

    #[test]
    fn test_int15h_wait_on_external_event() {
        // Test INT 15h AH=41h (Wait on External Event) - should return not supported
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 15h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x15); // 15h

        // Setup registers for AH=41h
        cpu.cpu.ax = 0x4100; // AH=41h, AL=00

        // Execute INT 15h
        cpu.step();

        // Should fail (CF set, AH=86h = function not supported)
        assert!(cpu.get_carry_flag());
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x86);
    }

    #[test]
    fn test_int15h_eisa_functions() {
        // Test INT 15h AH=D8h (EISA Functions) - should return not supported
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 15h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x15); // 15h

        // Setup registers for AH=D8h (EISA functions)
        cpu.cpu.ax = 0xD800; // AH=D8h, AL=00

        // Execute INT 15h
        cpu.step();

        // Should fail gracefully (CF set, AH=86h = function not supported)
        assert!(cpu.get_carry_flag());
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x86);
    }

    #[test]
    fn test_int15h_keyboard_intercept() {
        // Test INT 15h AH=4Fh (Keyboard Intercept) - should return success
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 15h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x15); // 15h

        // Setup registers for AH=4Fh (keyboard intercept)
        cpu.cpu.ax = 0x4F1C; // AH=4Fh, AL=1Ch (scan code)

        // Execute INT 15h
        cpu.step();

        // CF set = process the scan code (IBM convention), AL unchanged
        assert!(cpu.get_carry_flag());
        assert_eq!(cpu.cpu.ax & 0xFF, 0x1C); // AL should be unchanged
    }

    #[test]
    fn test_int15h_wait() {
        // Test INT 15h AH=86h (Wait) - should return success
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 15h instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x15); // 15h

        // Setup registers for AH=86h (wait)
        cpu.cpu.ax = 0x8600; // AH=86h
        cpu.cpu.cx = 0x0001; // CX:DX = microseconds to wait
        cpu.cpu.dx = 0x0000;

        // Execute INT 15h
        cpu.step();

        // Should succeed (CF clear)
        assert!(!cpu.get_carry_flag());
    }

    #[test]
    fn test_int2fh_network_installation_check() {
        // Test INT 2Fh AH=11h (Network Installation Check)
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 2Fh instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x2F); // 2Fh

        // Setup registers for AH=11h
        cpu.cpu.ax = 0x1100; // AH=11h, AL=00

        // Execute INT 2Fh
        cpu.step();

        // AL should be 0xFF (not installed)
        assert_eq!(cpu.cpu.ax & 0xFF, 0xFF);
    }

    #[test]
    fn test_interrupt_override() {
        // Test that OS-installed interrupt handlers are respected
        // This tests INT 2Ah, but the same logic applies to INT 21h, 28h, 29h, 2Fh, 31h, 33h
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Create a custom handler in RAM at 0x2000:0x0100
        // Handler will increment AX and return
        let handler_segment = 0x2000u16;
        let handler_offset = 0x0100u16;
        let handler_addr = ((handler_segment as u32) << 4) + (handler_offset as u32);

        // Write custom handler code:
        // INC AX (40)
        cpu.cpu.memory.write(handler_addr, 0x40); // INC AX
                                                  // IRET (CF)
        cpu.cpu.memory.write(handler_addr + 1, 0xCF); // IRET

        // Install custom handler for INT 2Ah (vector at 0x00A8)
        // NOTE: We manually install this vector since we're not running BIOS init
        let vector_addr = 0x2A * 4;
        cpu.cpu
            .memory
            .write(vector_addr, (handler_offset & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 1, ((handler_offset >> 8) & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 2, (handler_segment & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 3, ((handler_segment >> 8) & 0xFF) as u8);

        // Verify the vector was set correctly
        let read_offset = cpu.cpu.memory.read(vector_addr) as u16
            | ((cpu.cpu.memory.read(vector_addr + 1) as u16) << 8);
        let read_segment = cpu.cpu.memory.read(vector_addr + 2) as u16
            | ((cpu.cpu.memory.read(vector_addr + 3) as u16) << 8);
        assert_eq!(
            read_offset, handler_offset,
            "Vector offset should be correctly set"
        );
        assert_eq!(
            read_segment, handler_segment,
            "Vector segment should be correctly set"
        );

        // Verify is_interrupt_overridden returns true
        assert!(
            cpu.is_interrupt_overridden(0x2A),
            "INT 2Ah should be detected as overridden"
        );

        // Set up code to call INT 2Ah
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        let call_addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;

        // Write INT 2Ah instruction
        cpu.cpu.memory.write(call_addr, 0xCD); // INT
        cpu.cpu.memory.write(call_addr + 1, 0x2A); // 2Ah

        // Set AX to 0x1234 before calling
        cpu.cpu.ax = 0x1234;

        // Execute INT 2Ah - should call our custom handler, not the BIOS stub
        cpu.step(); // Execute INT (jumps to handler)
        cpu.step(); // Execute INC AX in handler
        cpu.step(); // Execute IRET (return from handler)

        // Our custom handler should have incremented AX to 0x1235
        assert_eq!(
            cpu.cpu.ax, 0x1235,
            "Custom INT 2Ah handler should have been called and incremented AX"
        );

        // Should have returned to the instruction after INT
        assert_eq!(cpu.cpu.cs, 0x0000, "Should return to original CS");
        assert_eq!(cpu.cpu.ip, 0x1002, "Should return to instruction after INT");
    }

    #[test]
    fn test_interrupt_override_bios_default() {
        // Test that BIOS handlers are used when no OS handler is installed
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Write INT 2Ah instruction
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x2A); // 2Ah

        // Setup registers for a network API call
        cpu.cpu.ax = 0x0100; // AH=01h (some function)

        // Execute INT 2Ah - should use BIOS stub (since vector points to F000:0040)
        cpu.step();

        // BIOS stub returns AL=0 (not installed) and sets CF
        assert_eq!(cpu.cpu.ax & 0xFF, 0x00, "AL should be 0 (not installed)");
        assert!(
            cpu.get_carry_flag(),
            "CF should be set (error/not installed)"
        );
    }

    #[test]
    fn test_core_cpu_interrupt_vector() {
        // Test that the core CPU correctly executes custom interrupt handlers
        // This bypasses the PC wrapper to isolate the issue
        use emu_core::cpu_8086::Cpu8086;

        let bus = PcBus::new();
        let mut cpu = Cpu8086::new(bus);

        // Set up stack
        cpu.ss = 0x0000;
        cpu.sp = 0xFFFE;

        // Create custom handler at 0x2000:0x0100
        let handler_addr = 0x20100u32; // Physical address
        cpu.memory.write(handler_addr, 0x40); // INC AX
        cpu.memory.write(handler_addr + 1, 0xCF); // IRET

        // Install vector for INT 2Ah
        let vector_addr = 0x2A * 4;
        cpu.memory.write(vector_addr, 0x00); // Offset low: 0x0100
        cpu.memory.write(vector_addr + 1, 0x01); // Offset high
        cpu.memory.write(vector_addr + 2, 0x00); // Segment low: 0x2000
        cpu.memory.write(vector_addr + 3, 0x20); // Segment high

        // Write INT 2Ah at 0x0000:0x1000
        cpu.cs = 0x0000;
        cpu.ip = 0x1000;
        cpu.memory.write(0x1000, 0xCD); // INT
        cpu.memory.write(0x1001, 0x2A); // 2Ah

        cpu.ax = 0x1234;

        // Execute INT (this will jump to the handler)
        cpu.step();

        // Now we're at the handler - execute INC AX
        cpu.step();

        // Execute IRET to return
        cpu.step();

        // Now we should be back and AX should be incremented
        assert_eq!(
            cpu.ax, 0x1235,
            "Core CPU should execute custom handler and increment AX"
        );
        assert_eq!(cpu.cs, 0x0000, "Should return to original CS");
        assert_eq!(cpu.ip, 0x1002, "Should return to instruction after INT");
    }

    #[test]
    fn test_int13h_read_sectors_advances_esbx() {
        // Test that INT 13h AH=02h advances ES:BX pointer after reading
        let mut bus = PcBus::new();

        // Create a floppy image with test data
        let mut floppy = vec![0; 1474560]; // 1.44MB

        // Fill first two sectors with test patterns
        for (i, byte) in floppy.iter_mut().enumerate().take(512) {
            *byte = (i % 256) as u8; // First sector
        }
        for (i, byte) in floppy.iter_mut().enumerate().skip(512).take(512) {
            *byte = (i % 256) as u8; // Second sector
        }

        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read 1 sector)
        cpu.cpu.ax = 0x0201; // AH=02h (read), AL=01 (1 sector)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer at 0x0000:0x7C00

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x01); // AL = sectors read

        // ES:BX should NOT be modified (INT 13h AH=02h leaves pointer unchanged)
        assert_eq!(cpu.cpu.es, 0x0000, "ES should remain unchanged");
        assert_eq!(cpu.cpu.bx, 0x7C00, "BX should remain unchanged");

        // Verify data was copied to buffer
        let buffer_addr = 0x7C00;
        assert_eq!(cpu.cpu.memory.read(buffer_addr), 0);
        assert_eq!(cpu.cpu.memory.read(buffer_addr + 255), 255);
    }

    #[test]
    fn test_int13h_read_multiple_sectors_does_not_modify_esbx() {
        // Test that INT 13h AH=02h advances ES:BX correctly for multiple sectors
        let mut bus = PcBus::new();

        // Create a floppy image with test data
        let floppy = vec![0xAA; 1474560]; // 1.44MB, all 0xAA

        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read 5 sectors)
        cpu.cpu.ax = 0x0205; // AH=02h (read), AL=05 (5 sectors)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x8000; // Buffer at 0x0000:0x8000

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x05); // AL = 5 sectors read

        // ES:BX should NOT be modified (INT 13h AH=02h leaves pointer unchanged)
        assert_eq!(cpu.cpu.es, 0x0000, "ES should remain unchanged");
        assert_eq!(cpu.cpu.bx, 0x8000, "BX should remain unchanged");
    }

    #[test]
    fn test_int13h_read_large_buffer_does_not_modify_esbx() {
        // Test that INT 13h AH=02h handles ES:BX advancement past segment boundary
        let mut bus = PcBus::new();

        // Create a floppy image
        let floppy = vec![0xBB; 1474560]; // 1.44MB, all 0xBB

        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=02h (read 4 sectors)
        // Start at offset where reading won't cross 64KB within the read itself,
        // but the final BX will be > 0xFFFF (demonstrating BX wrapping)
        cpu.cpu.ax = 0x0204; // AH=02h (read), AL=04 (4 sectors = 2048 bytes)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x1000;
        cpu.cpu.bx = 0xF800; // Buffer at 0x1000:0xF800
                             // 0xF800 + 2048 = 0xF800 + 0x800 = 0x10000 (exactly at boundary)

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x04); // AL = 4 sectors read

        // ES:BX should NOT be modified (INT 13h AH=02h leaves pointer unchanged)
        assert_eq!(cpu.cpu.es, 0x1000, "ES should remain unchanged");
        assert_eq!(cpu.cpu.bx, 0xF800, "BX should remain unchanged");
    }

    #[test]
    fn test_int13h_write_sectors_does_not_modify_esbx() {
        // Test that INT 13h AH=03h advances ES:BX pointer after writing
        let mut bus = PcBus::new();

        // Create a blank floppy image
        let floppy = vec![0; 1474560]; // 1.44MB
        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write test data to memory at 0x0000:0x7C00
        let buffer_addr = 0x7C00;
        for i in 0..512 {
            cpu.cpu.memory.write(buffer_addr + i, (i % 256) as u8);
        }

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=03h (write 1 sector)
        cpu.cpu.ax = 0x0301; // AH=03h (write), AL=01 (1 sector)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer at 0x0000:0x7C00

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x01); // AL = sectors written

        // ES:BX should NOT be modified (INT 13h AH=03h leaves pointer unchanged)
        assert_eq!(cpu.cpu.es, 0x0000, "ES should remain unchanged");
        assert_eq!(cpu.cpu.bx, 0x7C00, "BX should remain unchanged");
    }

    #[test]
    fn test_int13h_disk_change_line() {
        let mut cpu = PcCpu::new(PcBus::new());
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        let int13 = |cpu: &mut PcCpu, ax: u16| {
            cpu.cpu.ip = 0x1000;
            cpu.cpu.memory.write(0x1000, 0xCD);
            cpu.cpu.memory.write(0x1001, 0x13);
            cpu.cpu.ax = ax as u32;
            cpu.cpu.dx = 0x0000; // drive A:
            cpu.step();
            ((cpu.cpu.ax >> 8) & 0xFF, cpu.get_carry_flag())
        };

        // AH=15h: A: is a diskette drive with change-line support, even when empty
        assert_eq!(int13(&mut cpu, 0x1500), (0x02, false));
        // Empty drive: change line stays active
        assert_eq!(int13(&mut cpu, 0x1600), (0x06, true));
        assert_eq!(int13(&mut cpu, 0x1600), (0x06, true));

        // Insert a diskette: reported once, then cleared
        cpu.cpu.memory.mount_floppy_a(vec![0; 1474560]);
        assert_eq!(int13(&mut cpu, 0x1600), (0x06, true));
        assert_eq!(int13(&mut cpu, 0x1600), (0x00, false));

        // Swapping the diskette raises it again
        cpu.cpu.memory.mount_floppy_a(vec![0; 1474560]);
        assert_eq!(int13(&mut cpu, 0x1600), (0x06, true));
        assert_eq!(int13(&mut cpu, 0x1600), (0x00, false));
    }

    #[test]
    fn test_int13h_read_file_from_disk_image() {
        // Test reading a simulated file from a disk image
        // This simulates what happens when DOS reads a file using INT 13h
        let mut bus = PcBus::new();

        // Create a floppy image with simulated file content
        let mut floppy = vec![0; 1474560]; // 1.44MB

        // Simulate a file in sectors 10-12 (CHS sector numbers, 1-based)
        // These correspond to LBA 9-11 (0-based)
        // Fill these sectors with recognizable test data
        let file_start_lba = 9; // LBA for CHS sector 10
        let file_sectors = 3;

        for lba in 0..file_sectors {
            let offset = (file_start_lba + lba) * 512;
            for i in 0..512 {
                // Simple pattern: just use byte offset within sector
                floppy[offset + i] = (i % 256) as u8;
            }
        }

        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Test 1: Read first sector of the "file" (CHS sector 10 = LBA 9)
        let addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        cpu.cpu.ax = 0x0201; // AH=02h (read), AL=01 (1 sector)
        cpu.cpu.cx = 0x000A; // CH=00, CL=10 (cylinder 0, sector 10)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x7C00; // Buffer

        cpu.step();

        // Should succeed
        assert!(!cpu.get_carry_flag(), "Read should succeed");
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00, "Status should be success");

        // Verify data pattern from first sector
        let buffer = 0x7C00;
        assert_eq!(cpu.cpu.memory.read(buffer), 0); // offset 0
        assert_eq!(cpu.cpu.memory.read(buffer + 15), 15); // offset 15
        assert_eq!(cpu.cpu.memory.read(buffer + 255), 255); // offset 255

        // Test 2: Read all file sectors at once (CHS sectors 10-12 = LBA 9-11)
        cpu.cpu.ip = 0x1000; // Reset IP
        cpu.cpu.ax = 0x0203; // AH=02h (read), AL=03 (3 sectors)
        cpu.cpu.cx = 0x000A; // CH=00, CL=10 (cylinder 0, sector 10)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x8000; // Different buffer

        cpu.step();

        // Should succeed
        assert!(!cpu.get_carry_flag(), "Multi-sector read should succeed");
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00, "Status should be success");

        // Verify data from all three sectors
        let buffer2 = 0x8000;
        // First sector
        assert_eq!(cpu.cpu.memory.read(buffer2), 0);
        assert_eq!(cpu.cpu.memory.read(buffer2 + 255), 255);
        // Second sector (same pattern repeats)
        assert_eq!(cpu.cpu.memory.read(buffer2 + 512), 0);
        assert_eq!(cpu.cpu.memory.read(buffer2 + 512 + 255), 255);
        // Third sector
        assert_eq!(cpu.cpu.memory.read(buffer2 + 1024), 0);
        assert_eq!(cpu.cpu.memory.read(buffer2 + 1024 + 255), 255);

        // Test 3: Try to read beyond the "file" (CHS sector 13 = LBA 12, empty)
        cpu.cpu.ip = 0x1000; // Reset IP
        cpu.cpu.ax = 0x0201; // AH=02h (read), AL=01 (1 sector)
        cpu.cpu.cx = 0x000D; // CH=00, CL=13 (cylinder 0, sector 13) - past the file
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x9000; // Another buffer

        cpu.step();

        // Should succeed (sector exists on disk)
        assert!(
            !cpu.get_carry_flag(),
            "Read beyond file should succeed if sector exists"
        );
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00, "Status should be success");

        // Verify data is zero (empty sector)
        let buffer3 = 0x9000;
        assert_eq!(cpu.cpu.memory.read(buffer3), 0x00);
        assert_eq!(cpu.cpu.memory.read(buffer3 + 511), 0x00);
    }

    #[test]
    fn test_int13h_write_multiple_sectors_does_not_modify_esbx() {
        // Test that INT 13h AH=03h advances ES:BX correctly for multiple sectors
        let mut bus = PcBus::new();

        // Create a blank floppy image
        let floppy = vec![0; 1474560]; // 1.44MB
        bus.mount_floppy_a(floppy);

        let mut cpu = PcCpu::new(bus);

        // Move CPU to RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;

        // Setup: Write test data to memory
        let buffer_addr = 0x8000;
        for i in 0..(3 * 512) {
            cpu.cpu.memory.write(buffer_addr + i, 0xCC);
        }

        // Setup: Write INT 13h instruction
        let cs = cpu.cpu.cs;
        let ip = cpu.cpu.ip;
        let addr = ((cs as u32) << 4) + ip;

        cpu.cpu.memory.write(addr, 0xCD); // INT
        cpu.cpu.memory.write(addr + 1, 0x13); // 13h

        // Setup registers for AH=03h (write 3 sectors)
        cpu.cpu.ax = 0x0303; // AH=03h (write), AL=03 (3 sectors)
        cpu.cpu.cx = 0x0001; // CH=00, CL=01 (cylinder 0, sector 1)
        cpu.cpu.dx = 0x0000; // DH=00 (head 0), DL=00 (floppy A)
        cpu.cpu.es = 0x0000;
        cpu.cpu.bx = 0x8000; // Buffer at 0x0000:0x8000

        // Execute INT 13h
        cpu.step();

        // Should succeed
        assert_eq!((cpu.cpu.ax >> 8) & 0xFF, 0x00); // Status = success
        assert_eq!(cpu.cpu.ax & 0xFF, 0x03); // AL = 3 sectors written

        // ES:BX should NOT be modified (INT 13h AH=03h leaves pointer unchanged)
        assert_eq!(cpu.cpu.es, 0x0000, "ES should remain unchanged");
        assert_eq!(cpu.cpu.bx, 0x8000, "BX should remain unchanged");
    }

    #[test]
    fn test_keyboard_shift_modifier() {
        use crate::keyboard::*;

        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Test lowercase 'a' without shift
        cpu.cpu.memory.keyboard.key_press(SCANCODE_A);
        let ascii = cpu.scancode_to_ascii(SCANCODE_A);
        assert_eq!(ascii, b'a', "Without shift, 'a' should be lowercase");

        // Test uppercase 'A' with shift
        cpu.cpu.memory.keyboard.key_press(SCANCODE_LEFT_SHIFT);
        cpu.cpu.memory.keyboard.key_press(SCANCODE_A);
        let ascii = cpu.scancode_to_ascii(SCANCODE_A);
        assert_eq!(ascii, b'A', "With shift, 'a' should be uppercase 'A'");
        cpu.cpu.memory.keyboard.key_release(SCANCODE_A);
        cpu.cpu.memory.keyboard.key_release(SCANCODE_LEFT_SHIFT);

        // Test Shift+1 = !
        cpu.cpu.memory.keyboard.key_press(SCANCODE_LEFT_SHIFT);
        cpu.cpu.memory.keyboard.key_press(SCANCODE_1);
        let ascii = cpu.scancode_to_ascii(SCANCODE_1);
        assert_eq!(ascii, b'!', "Shift+1 should produce '!'");
        cpu.cpu.memory.keyboard.key_release(SCANCODE_1);
        cpu.cpu.memory.keyboard.key_release(SCANCODE_LEFT_SHIFT);

        // Test plain '1' without shift
        cpu.cpu.memory.keyboard.key_press(SCANCODE_1);
        let ascii = cpu.scancode_to_ascii(SCANCODE_1);
        assert_eq!(ascii, b'1', "Without shift, '1' should be '1'");
    }

    #[test]
    fn test_keyboard_shift_symbols() {
        use crate::keyboard::*;

        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Test all shifted number keys
        cpu.cpu.memory.keyboard.key_press(SCANCODE_LEFT_SHIFT);

        assert_eq!(cpu.scancode_to_ascii(SCANCODE_1), b'!');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_2), b'@');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_3), b'#');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_4), b'$');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_5), b'%');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_6), b'^');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_7), b'&');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_8), b'*');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_9), b'(');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_0), b')');

        // Test shifted punctuation
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_MINUS), b'_');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_EQUALS), b'+');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_SEMICOLON), b':');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_APOSTROPHE), b'"');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_COMMA), b'<');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_PERIOD), b'>');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_SLASH), b'?');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_BACKTICK), b'~');

        cpu.cpu.memory.keyboard.key_release(SCANCODE_LEFT_SHIFT);
    }

    #[test]
    fn test_keyboard_altgr_modifier() {
        use crate::keyboard::*;

        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Test AltGr+2 = @
        cpu.cpu.memory.keyboard.key_press(SCANCODE_RIGHT_ALT);
        cpu.cpu.memory.keyboard.key_press(SCANCODE_2);
        let ascii = cpu.scancode_to_ascii(SCANCODE_2);
        assert_eq!(ascii, b'@', "AltGr+2 should produce '@'");
        cpu.cpu.memory.keyboard.key_release(SCANCODE_2);
        cpu.cpu.memory.keyboard.key_release(SCANCODE_RIGHT_ALT);

        // Test AltGr+7 = {
        cpu.cpu.memory.keyboard.key_press(SCANCODE_RIGHT_ALT);
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_7), b'{');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_8), b'[');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_9), b']');
        assert_eq!(cpu.scancode_to_ascii(SCANCODE_0), b'}');
        cpu.cpu.memory.keyboard.key_release(SCANCODE_RIGHT_ALT);
    }

    #[test]
    fn test_interrupt_priority_hardware_first() {
        // Test that hardware interrupts (INT 08h-0Fh, 70h-77h) always use emulated handler
        // even if OS has installed a custom handler
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Install a custom handler for INT 08h (timer) - OS should NOT be able to override this
        let handler_segment = 0x2000u16;
        let handler_offset = 0x0100u16;
        let handler_addr = ((handler_segment as u32) << 4) + (handler_offset as u32);

        // Write custom handler: INC AX, IRET
        cpu.cpu.memory.write(handler_addr, 0x40); // INC AX
        cpu.cpu.memory.write(handler_addr + 1, 0xCF); // IRET

        // Install handler for INT 08h
        let vector_addr = 0x08 * 4;
        cpu.cpu
            .memory
            .write(vector_addr, (handler_offset & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 1, ((handler_offset >> 8) & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 2, (handler_segment & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 3, ((handler_segment >> 8) & 0xFF) as u8);

        // Verify vector is overridden
        assert!(
            cpu.is_interrupt_overridden(0x08),
            "INT 08h vector should be overridden"
        );

        // Set up code to call INT 08h
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        let call_addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(call_addr, 0xCD); // INT
        cpu.cpu.memory.write(call_addr + 1, 0x08); // 08h

        cpu.cpu.ax = 0x1234;

        // Execute INT 08h - should use emulated handler, NOT the custom handler
        // The emulated handler increments the tick counter, not AX
        cpu.step();

        // AX should NOT be incremented (custom handler was not called)
        assert_eq!(
            cpu.cpu.ax, 0x1234,
            "Hardware interrupt INT 08h should use emulated handler, not custom handler"
        );
    }

    #[test]
    fn test_interrupt_priority_bios_first() {
        // Test that BIOS services (INT 10h-1Fh) use emulated handler unless overridden
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Test 1: Without override, should use emulated handler
        // Set up INT 11h (equipment list) call - BIOS service
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        let call_addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(call_addr, 0xCD); // INT
        cpu.cpu.memory.write(call_addr + 1, 0x11); // 11h

        // Execute INT 11h - should use emulated handler (returns equipment flags in AX)
        cpu.step();

        // AX should contain equipment flags (non-zero)
        assert_ne!(
            cpu.cpu.ax, 0,
            "INT 11h should return equipment flags from emulated handler"
        );
    }

    #[test]
    fn test_interrupt_priority_bios_first_cannot_override() {
        // Test that BIOS services CANNOT be overridden by OS (always use emulated handler)
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Try to install custom handler for INT 1Ah (Time/Date service) - BIOS service
        let handler_segment = 0x2000u16;
        let handler_offset = 0x0100u16;
        let handler_addr = ((handler_segment as u32) << 4) + (handler_offset as u32);

        // Write custom handler: MOV AX, 0xBEEF; IRET
        cpu.cpu.memory.write(handler_addr, 0xB8); // MOV AX, imm16
        cpu.cpu.memory.write(handler_addr + 1, 0xEF); // 0xBEEF (low byte)
        cpu.cpu.memory.write(handler_addr + 2, 0xBE); // 0xBEEF (high byte)
        cpu.cpu.memory.write(handler_addr + 3, 0xCF); // IRET

        // Install handler for INT 1Ah
        let vector_addr = 0x1A * 4;
        cpu.cpu
            .memory
            .write(vector_addr, (handler_offset & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 1, ((handler_offset >> 8) & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 2, (handler_segment & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 3, ((handler_segment >> 8) & 0xFF) as u8);

        // Set up code to call INT 1Ah, AH=00h (read system clock)
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        let call_addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(call_addr, 0xCD); // INT
        cpu.cpu.memory.write(call_addr + 1, 0x1A); // 1Ah

        cpu.cpu.ax = 0x0000; // AH=00h (read system clock)

        // Execute INT 1Ah - should use emulated handler, NOT the custom handler
        cpu.step();

        // AX should NOT be 0xBEEF (custom handler was not called)
        // The emulated handler should have been used instead
        assert_ne!(
            cpu.cpu.ax, 0xBEEF,
            "BIOS service INT 1Ah should use emulated handler, not custom handler"
        );
    }

    #[test]
    fn test_interrupt_priority_os_first() {
        // Test that OS services (INT 20h-2Fh) prefer OS handler, fall back to emulated
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Install custom handler for INT 21h (DOS API)
        let handler_segment = 0x2000u16;
        let handler_offset = 0x0100u16;
        let handler_addr = ((handler_segment as u32) << 4) + (handler_offset as u32);

        // Write custom handler: MOV AX, 0xDEAD; IRET
        cpu.cpu.memory.write(handler_addr, 0xB8); // MOV AX, imm16
        cpu.cpu.memory.write(handler_addr + 1, 0xAD); // 0xDEAD (low byte)
        cpu.cpu.memory.write(handler_addr + 2, 0xDE); // 0xDEAD (high byte)
        cpu.cpu.memory.write(handler_addr + 3, 0xCF); // IRET

        // Install handler for INT 21h
        let vector_addr = 0x21 * 4;
        cpu.cpu
            .memory
            .write(vector_addr, (handler_offset & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 1, ((handler_offset >> 8) & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 2, (handler_segment & 0xFF) as u8);
        cpu.cpu
            .memory
            .write(vector_addr + 3, ((handler_segment >> 8) & 0xFF) as u8);

        // Set up code to call INT 21h
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        let call_addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(call_addr, 0xCD); // INT
        cpu.cpu.memory.write(call_addr + 1, 0x21); // 21h

        cpu.cpu.ax = 0x0000;

        // Execute INT 21h - should call custom DOS handler
        cpu.step(); // Execute INT (jumps to handler)
        cpu.step(); // Execute MOV AX, 0xDEAD
        cpu.step(); // Execute IRET

        // AX should be 0xDEAD from custom DOS handler
        assert_eq!(
            cpu.cpu.ax, 0xDEAD,
            "OS service INT 21h should use custom DOS handler when present"
        );
    }

    #[test]
    fn test_interrupt_priority_ranges() {
        // Test the interrupt priority classification for various ranges

        // CPU Exceptions (00h-07h) - HardwareFirst
        assert_eq!(get_interrupt_priority(0x00), InterruptPriority::Hardware);
        assert_eq!(get_interrupt_priority(0x05), InterruptPriority::Hardware);
        assert_eq!(get_interrupt_priority(0x07), InterruptPriority::Hardware);

        // Hardware IRQs master PIC (08h-0Fh) - HardwareFirst
        assert_eq!(get_interrupt_priority(0x08), InterruptPriority::Hardware);
        assert_eq!(get_interrupt_priority(0x09), InterruptPriority::Hardware);
        assert_eq!(get_interrupt_priority(0x0F), InterruptPriority::Hardware);

        // BIOS Services (10h-1Fh) - BiosFirst
        assert_eq!(get_interrupt_priority(0x10), InterruptPriority::Bios);
        assert_eq!(get_interrupt_priority(0x13), InterruptPriority::Bios);
        assert_eq!(get_interrupt_priority(0x1A), InterruptPriority::Bios);
        assert_eq!(get_interrupt_priority(0x1F), InterruptPriority::Bios);

        // DOS/OS Services (20h-2Fh) - OsFirst
        assert_eq!(get_interrupt_priority(0x20), InterruptPriority::Os);
        assert_eq!(get_interrupt_priority(0x21), InterruptPriority::Os);
        assert_eq!(get_interrupt_priority(0x2A), InterruptPriority::Os);
        assert_eq!(get_interrupt_priority(0x2F), InterruptPriority::Os);

        // Extended Services (30h-3Fh) - OsFirst
        assert_eq!(get_interrupt_priority(0x31), InterruptPriority::Os);
        assert_eq!(get_interrupt_priority(0x33), InterruptPriority::Os);

        // User/Application (40h-5Fh) - BiosFirst
        assert_eq!(get_interrupt_priority(0x40), InterruptPriority::Bios);
        assert_eq!(get_interrupt_priority(0x4A), InterruptPriority::Bios);

        // Reserved/Extended (60h-6Fh) - OsFirst
        assert_eq!(get_interrupt_priority(0x60), InterruptPriority::Os);
        assert_eq!(get_interrupt_priority(0x6F), InterruptPriority::Os);

        // Hardware IRQs slave PIC (70h-77h) - HardwareFirst
        assert_eq!(get_interrupt_priority(0x70), InterruptPriority::Hardware);
        assert_eq!(get_interrupt_priority(0x74), InterruptPriority::Hardware);
        assert_eq!(get_interrupt_priority(0x77), InterruptPriority::Hardware);

        // Extended BIOS (78h-FFh) - BiosFirst
        assert_eq!(get_interrupt_priority(0x78), InterruptPriority::Bios);
        assert_eq!(get_interrupt_priority(0xFF), InterruptPriority::Bios);
    }

    #[test]
    fn test_int08h_chains_to_int1ch() {
        // The ROM IRQ 0 handler updates the tick count and chains to a
        // user INT 1Ch hook with a real INT instruction
        let mut bus = PcBus::new();
        bus.load_bios(&crate::bios::generate_minimal_bios(CpuModel::Intel8086));
        let mut cpu = PcCpu::new(bus);

        // Install custom handler for INT 1Ch: INC BX, IRET
        let handler_addr = 0x2000u32 << 4 | 0x0100;
        cpu.cpu.memory.write(handler_addr, 0x43);
        cpu.cpu.memory.write(handler_addr + 1, 0xCF);
        cpu.set_interrupt_vector(0x1C, 0x2000, 0x0100);
        cpu.set_interrupt_vector(0x08, 0xF000, crate::bios::IRQ0_HANDLER);

        // INT 08h from RAM
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        cpu.cpu.memory.write(0x1000, 0xCD);
        cpu.cpu.memory.write(0x1001, 0x08);
        cpu.cpu.bx = 0;

        for _ in 0..20 {
            cpu.step();
            if cpu.cpu.cs == 0 && cpu.cpu.ip == 0x1002 {
                break;
            }
        }
        assert_eq!(cpu.cpu.bx, 1, "INT 1Ch hook should run once");
        assert_eq!(cpu.cpu.memory.read(0x46C), 1, "tick count incremented");
        assert_eq!((cpu.cpu.cs, cpu.cpu.ip), (0, 0x1002));
        assert_eq!(cpu.cpu.sp, 0xFFFE, "stack balanced");
    }

    #[test]
    fn test_int08h_does_not_chain_to_default_int1ch() {
        // Test that INT 08h does NOT chain to INT 1Ch if it's the default BIOS stub
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);

        // Set INT 1Ch vector to default BIOS stub (F000:0040)
        let vector_addr = 0x1C * 4;
        cpu.cpu.memory.write(vector_addr, 0x40); // Offset low
        cpu.cpu.memory.write(vector_addr + 1, 0x00); // Offset high (0x0040)
        cpu.cpu.memory.write(vector_addr + 2, 0x00); // Segment low
        cpu.cpu.memory.write(vector_addr + 3, 0xF0); // Segment high (0xF000)

        // Set up code to call INT 08h
        cpu.cpu.cs = 0x0000;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.ss = 0x0000;
        cpu.cpu.sp = 0xFFFE;
        let call_addr = ((cpu.cpu.cs as u32) << 4) + cpu.cpu.ip;
        cpu.cpu.memory.write(call_addr, 0xCD); // INT
        cpu.cpu.memory.write(call_addr + 1, 0x08); // 08h

        // Execute INT 08h - should NOT call default stub (optimization)
        cpu.step(); // Execute INT 08h

        // CPU should return directly without calling the stub
        assert_eq!(cpu.cpu.cs, 0x0000, "Should return to original CS");
        assert_eq!(
            cpu.cpu.ip, 0x1002,
            "Should return to instruction after INT 08h"
        );

        // Stack should not have been modified (no FAR CALL was made)
        assert_eq!(cpu.cpu.sp, 0xFFFE, "Stack pointer should be unchanged");
    }
}

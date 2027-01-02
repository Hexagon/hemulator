//! PC CPU wrapper
//!
//! This module wraps the core 8086 CPU with PC-specific initialization and state.

use crate::bus::{PcBus, VideoAdapterType};
use crate::machine::MachineType;
use emu_core::cpu_8086::{Cpu8086, CpuModel, Memory8086};
use emu_core::logging::{log, LogCategory, LogConfig, LogLevel};
use emu_core::parallel_port::{
    CONTROL_NOT_INIT, CONTROL_SELECT_IN, CONTROL_STROBE, STATUS_NOT_ACK, STATUS_NOT_BUSY,
    STATUS_NOT_ERROR,
};

/// BIOS video interrupt (INT 10h) - excluded from interrupt logging to reduce noise
#[allow(dead_code)]
const VIDEO_INTERRUPT: u8 = 0x10;

/// DOS error code: invalid file handle
const DOS_ERROR_INVALID_HANDLE: u16 = 0x0006;

/// BIOS Data Area: Hard drive count at 0x0040:0x0075
pub(crate) const BDA_HARD_DRIVE_COUNT: u32 = 0x475;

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
#[derive(serde::Serialize, serde::Deserialize)]
pub struct PcCpu {
    pub(crate) cpu: Cpu8086<PcBus>,
    /// True while a BIOS service runs from its ROM stub (interrupts may be
    /// re-enabled while it waits, as a real BIOS does)
    hle_from_stub: bool,
    /// INT 14h wait while polling a UART: last BDA tick count seen and
    /// tick changes left before the timeout
    port_deadline: Option<(u32, u32)>,
    /// VGA port accesses of the running INT 10h call while it is recorded
    /// for a CPU replay (called from virtual-8086 mode)
    pub(crate) vga_port_log: Option<Vec<crate::bios_io::IoOp>>,
    /// Accesses the service stub must perform as CPU IN/OUT
    /// instructions before returning (see [`crate::bios_io`])
    pending_port_program: Option<Vec<crate::bios_io::IoOp>>,
    /// First address a service called from virtual-8086 mode used in a page
    /// that is not present, and if it wrote there
    missing_page: std::cell::Cell<Option<(u32, bool)>>,
    /// Physical address and old value of the bytes that service has written
    written_bytes: Vec<(u32, u8)>,
    /// True while [`Self::firmware_call`] runs: writes are kept in
    /// `written_bytes`
    undo_writes: bool,
    /// A BIOS or DOS service ran in Rust ([`Self::take_used_bios`])
    used_bios: bool,
    /// When INT 15h AH=86h returns, while a program waits in it
    wait_until: Option<u64>,
    pub(crate) apm: crate::apm::Apm,
}

/// Extended BIOS data area: 1 KB below 640 KB
const EBDA_SEGMENT: u16 = 0x9FC0;
/// Where [`PcCpu::set_drive_table`] puts its tables of 16 bytes in it
const DRIVE_TABLES: u16 = 0x60;

/// What the functions of INT 13h with block numbers are to transfer
struct DiskPacket {
    sectors: u16,
    lba: u32,
    buffer: DiskBuffer,
}

#[derive(Clone, Copy)]
enum DiskBuffer {
    Flat(u32),
    /// Offset and segment
    Segmented(u16, u16),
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
        Self::with_machine(bus, model, MachineType::Unrestricted)
    }

    /// Put a processor and a bus on a motherboard
    pub fn with_machine(mut bus: PcBus, model: CpuModel, machine: MachineType) -> Self {
        bus.set_address_lines(model.address_lines());
        bus.set_machine(machine, model);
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
            missing_page: std::cell::Cell::new(None),
            written_bytes: Vec::new(),
            undo_writes: false,
            vga_port_log: None,
            pending_port_program: None,
            port_deadline: None,
            used_bios: false,
            wait_until: None,
            apm: Default::default(),
        }
    }

    /// Get the CPU model
    pub fn model(&self) -> CpuModel {
        self.cpu.model()
    }

    /// Whether code that runs often is recompiled to native code
    pub fn recompiles(&self) -> bool {
        self.cpu.recompiles()
    }

    /// Set the CPU model
    pub fn set_model(&mut self, model: CpuModel) {
        self.cpu.set_model(model);
        self.cpu.memory.set_address_lines(model.address_lines());
        let machine = self.cpu.memory.machine();
        self.cpu.memory.set_machine(machine, model);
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

    /// Linear address of the next instruction
    pub fn linear_pc(&self) -> u32 {
        self.cpu.code_linear_address()
    }

    /// Check if the CPU is halted (e.g., waiting for keyboard input in INT 16h)
    pub fn is_halted(&self) -> bool {
        self.cpu.is_halted()
    }

    /// The time stamp counter of the Pentium
    pub fn time_stamp(&self) -> u64 {
        self.cpu.time_stamp()
    }

    /// Bring the counter in step with the clock of the machine. The time of BIOS
    /// services, faults and slow devices is not in it by itself.
    pub fn set_time_stamp(&mut self, cycles: u64) {
        self.cpu.set_time_stamp(cycles);
    }

    /// Let time pass in which the CPU executes nothing
    pub fn idle(&mut self, cycles: u32) {
        self.cpu.idle(cycles);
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

    /// Whether [`Self::step`] ran a BIOS or DOS service in Rust since the
    /// last call. These work on the devices directly, so the machine
    /// brings them up to date afterwards.
    pub fn take_used_bios(&mut self) -> bool {
        std::mem::take(&mut self.used_bios)
    }

    /// Execute instructions for about `budget` clock cycles. Returns the
    /// cycles used, 0 when the next instruction needs [`Self::step`].
    pub fn run(&mut self, budget: u32) -> u32 {
        self.cpu.run(budget)
    }

    /// Whether the processor of the host can go on with the program, see [`crate::vm`]
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn can_leave(&self) -> bool {
        self.cpu.can_leave() && self.cpu.memory.is_memory_plain()
    }

    /// The processor of the host has used ports for the program: do what [`Self::step`] does
    /// after that.
    #[cfg(all(any(windows, target_os = "linux"), target_arch = "x86_64"))]
    pub(crate) fn after_ports(&mut self) {
        if self.cpu.memory.take_management_request() {
            self.management_interrupt();
        }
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
            if self.cpu.in_v86_mode() && self.cpu.cs == self.trap_segment() && !self.cpu.is_halted()
            {
                let lin = self.cpu.code_linear_address();
                if self.mem_read(lin) == crate::bios::HLE_TRAP_OPCODE {
                    let trap = self.mem_read(lin.wrapping_add(1));
                    let ip = self.cpu.ip as u16;
                    return self.hle_trap(trap, ip);
                }
            }
            let cycles = self.cpu.step();
            if self.cpu.memory.take_management_request() {
                self.management_interrupt();
            }
            return cycles;
        }
        let cs = self.cpu.cs;
        let ip = self.cpu.ip;
        let physical_addr = self.cpu.code_linear_address();

        // Peek at the instruction without advancing IP
        let opcode = self.mem_read(physical_addr);

        // BIOS HLE trap (F1 nn) inside the ROM
        if cs == self.trap_segment()
            && opcode == crate::bios::HLE_TRAP_OPCODE
            && !self.cpu.is_halted()
        {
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
        // A BIOS from a file does all of it by itself.
        if opcode == 0xCD && self.cpu.memory.external_bios.is_none() {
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
                self.used_bios = true;
                if let Some(cycles) = self.dispatch_hle(int_num) {
                    return cycles;
                }
            }
        }

        // Execute normally
        self.cpu.step()
    }

    /// The segment of the ROM that calls into the emulator: the built-in BIOS,
    /// or the ROM of the video adapter when the BIOS is from a file
    fn trap_segment(&self) -> u16 {
        if self.cpu.memory.external_bios.is_some() {
            crate::external_bios::VIDEO_ROM_SEGMENT
        } else {
            0xF000
        }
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
    /// BIOS services work on the caller's memory. Pages that are not present
    /// read 0xFF, and the routine gets a page fault when it is done
    /// ([`Self::firmware_call`]).
    pub(crate) fn mem_read(&self, addr: u32) -> u8 {
        if !self.cpu.in_v86_mode() {
            return self.cpu.memory.read(addr);
        }
        match self.cpu.debug_translate(addr) {
            Some(p) => self.cpu.memory.read(p),
            None => {
                self.note_missing_page(addr, false);
                0xFF
            }
        }
    }

    fn note_missing_page(&self, addr: u32, write: bool) {
        if self.missing_page.get().is_none() {
            self.missing_page.set(Some((addr, write)));
        }
    }

    /// Run a part of the BIOS that is written in Rust, in place of the trap
    /// instruction at CS:IP. Called from virtual-8086 mode it may use a page
    /// that is not present. Then everything it did to the memory and the
    /// registers is undone and the page fault a real BIOS would get is
    /// raised, so the routine runs again when the page is there; the result
    /// is `None`. Windows gives every DOS window its own copy of some pages
    /// this way, and other systems allocate the memory of a virtual-8086
    /// task when it is first used.
    fn firmware_call<R>(&mut self, routine: impl FnOnce(&mut Self) -> R) -> Option<R> {
        self.missing_page.set(None);
        self.written_bytes.clear();
        self.undo_writes = true;
        let call = self.cpu.begin_firmware_call();
        let result = routine(self);
        self.undo_writes = false;
        let Some((addr, write)) = self.missing_page.take() else {
            return Some(result);
        };
        for (p, old) in std::mem::take(&mut self.written_bytes).into_iter().rev() {
            self.cpu.memory.write(p, old);
        }
        self.pending_port_program = None;
        self.cpu.firmware_page_fault(call, addr, write);
        None
    }

    /// Note a page fault if the stack of a service stub is not all there:
    /// the frame of the INT instruction, and the room below it that every
    /// service uses. Looking first keeps a service from running twice.
    fn stack_is_missing(&self) -> bool {
        if !self.cpu.in_v86_mode() {
            return false;
        }
        let sp = self.cpu.sp as u16;
        for offset in [-6i16, -1, 0, 5] {
            let addr = self
                .cpu
                .linear_address(self.cpu.ss, sp.wrapping_add_signed(offset));
            if self.cpu.debug_translate(addr).is_none() {
                self.note_missing_page(addr, offset < 0);
                return true;
            }
        }
        false
    }

    /// Read a byte at segment:offset as the running code sees it
    pub(crate) fn read_far_byte(&self, segment: u16, offset: u16) -> u8 {
        self.mem_read(self.cpu.linear_address(segment, offset))
    }

    /// Write a byte at segment:offset as the running code sees it
    fn write_far_byte(&mut self, segment: u16, offset: u16, val: u8) {
        self.mem_write(self.cpu.linear_address(segment, offset), val);
    }

    /// Write a byte at a linear address as the running code sees it (see
    /// [`Self::mem_read`]). Writes to pages that are not present are dropped;
    /// the routine gets a page fault when it is done.
    pub(crate) fn mem_write(&mut self, addr: u32, val: u8) {
        if !self.cpu.in_v86_mode() {
            self.cpu.memory.write(addr, val);
            return;
        }
        let Some(p) = self.cpu.firmware_write_address(addr) else {
            self.note_missing_page(addr, true);
            return;
        };
        // Reading the display memory would change the latches of the VGA
        if self.undo_writes && !(0xA_0000..0xC_0000).contains(&p) {
            self.written_bytes.push((p, self.cpu.memory.read(p)));
        }
        self.cpu.memory.write(p, val);
    }

    /// Read IVT entry `n` as (segment, offset)
    fn interrupt_vector(&self, n: u8) -> (u16, u16) {
        let addr = (n as u32) * 4;
        let off = self.mem_read(addr) as u16 | (self.mem_read(addr + 1) as u16) << 8;
        let seg = self.mem_read(addr + 2) as u16 | (self.mem_read(addr + 3) as u16) << 8;
        (seg, off)
    }

    pub(crate) fn set_interrupt_vector(&mut self, n: u8, seg: u16, off: u16) {
        let addr = (n as u32) * 4;
        self.mem_write(addr, off as u8);
        self.mem_write(addr + 1, (off >> 8) as u8);
        self.mem_write(addr + 2, seg as u8);
        self.mem_write(addr + 3, (seg >> 8) as u8);
    }

    pub(crate) fn read_word_linear(&self, addr: u32) -> u16 {
        self.mem_read(addr) as u16 | (self.mem_read(addr + 1) as u16) << 8
    }

    /// Whether the routine of [`Self::firmware_call`] met a page that is not
    /// there, and will run again
    pub(crate) fn is_page_missing(&self) -> bool {
        self.missing_page.get().is_some()
    }

    /// Execute a BIOS ROM trap (`F1 nn` at F000:ip)
    fn hle_trap(&mut self, trap: u8, ip: u16) -> u32 {
        use crate::bios::*;
        self.used_bios = true;
        let has_external_bios = self.cpu.memory.external_bios.is_some();
        match trap {
            crate::external_bios::TRAP_VIDEO_START if has_external_bios => {
                self.cpu.ip = ip.wrapping_add(2) as u32;
                self.start_video_rom();
                100
            }
            // An INT1 in an adapter ROM of a file
            _ if has_external_bios && (trap, ip) != (0x10, crate::external_bios::VIDEO_ENTRY) => {
                self.cpu.step()
            }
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
                self.firmware_call(|bios| {
                    bios.cpu.ip = ip.wrapping_add(2) as u32;
                    bios.do_timer_tick();
                    bios.floppy_motor_tick();
                });
                40
            }
            TRAP_KEYBOARD_IRQ if (IRQ1_HANDLER..IRQ1_HANDLER + 0x20).contains(&ip) => {
                self.firmware_call(|bios| {
                    bios.cpu.ip = ip.wrapping_add(2) as u32;
                    let scancode = bios.cpu.ax as u8;
                    let action = bios.bios_keyboard_irq(scancode);
                    bios.cpu.ax = (bios.cpu.ax & 0xFFFF_00FF) | (action as u32) << 8;
                });
                60
            }
            crate::bios_mouse::TRAP_MOUSE_IRQ if crate::bios_mouse::is_irq_handler(ip) => {
                self.firmware_call(|bios| {
                    bios.cpu.ip = ip.wrapping_add(2) as u32;
                    bios.bios_mouse_irq();
                });
                60
            }
            TRAP_RTC_IRQ if (IRQ8_HANDLER..IRQ8_HANDLER + 0x10).contains(&ip) => {
                self.firmware_call(|bios| {
                    bios.cpu.ip = ip.wrapping_add(2) as u32;
                    let is_alarm = bios.bios_clock_irq();
                    bios.set_carry_flag(is_alarm);
                });
                20
            }
            n if has_external_bios
                || ip == service_stub(n)
                || (n == 0x13 && ip == MOTOR_ON_STUB) =>
            {
                self.hle_from_stub = true;
                let cycles = self.firmware_call(|bios| {
                    if bios.stack_is_missing() {
                        return 2;
                    }
                    let cycles = bios.dispatch_hle(n).unwrap_or_else(|| {
                        bios.cpu.ip = ip.wrapping_add(2) as u32;
                        2
                    });
                    if bios.cpu.cs == bios.trap_segment()
                        && bios.cpu.ip == ip.wrapping_add(2) as u32
                    {
                        // Return the service's status flags through the caller's
                        // FLAGS image; the stub's IRET restores IF/TF/DF.
                        const STATUS: u16 = 0x08D5; // OF SF ZF AF PF CF
                        let frame = bios
                            .cpu
                            .linear_address(bios.cpu.ss, (bios.cpu.sp as u16).wrapping_add(4));
                        let stacked = bios.read_word_linear(frame);
                        let merged = (stacked & !STATUS) | (bios.cpu.flags as u16 & STATUS);
                        bios.mem_write(frame, merged as u8);
                        bios.mem_write(frame + 1, (merged >> 8) as u8);
                        if let Some(ops) = bios.pending_port_program.take() {
                            bios.start_port_program(&ops);
                        }
                    }
                    cycles
                });
                self.hle_from_stub = false;
                self.pending_port_program = None;
                cycles.unwrap_or(2)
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
                IoOp::Out32(p, v) => self.cpu.memory.io_write_dword(p, v),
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
        self.cpu.memory.refresh_shared_folder();
        self.cpu.memory.end_cd_emulation();
        // Every vector starts at a dummy IRET, as on real BIOSes: software
        // probes unused vectors with INT nn (Windows 95 issues INT 68h to
        // look for a debugger) and expects a plain return
        for v in 0..=0xFFu8 {
            self.set_interrupt_vector(v, BIOS_SEG, IRET_STUB);
        }
        for &n in HLE_SERVICES {
            self.set_interrupt_vector(n, BIOS_SEG, service_stub(n));
        }
        if self.cpu.memory.has_video_rom() {
            use crate::bios_tables::{VIDEO_ENTRY, VIDEO_ROM_SEGMENT};
            self.set_interrupt_vector(0x10, VIDEO_ROM_SEGMENT, VIDEO_ENTRY);
        }
        self.set_interrupt_vector(0x08, BIOS_SEG, IRQ0_HANDLER);
        self.set_interrupt_vector(0x09, BIOS_SEG, IRQ1_HANDLER);
        for v in 0x0A..=0x0F {
            self.set_interrupt_vector(v, BIOS_SEG, MASTER_EOI_HANDLER);
        }
        let at_chips = self.cpu.memory.hardware().at_chips;
        if at_chips {
            self.set_interrupt_vector(0x70, BIOS_SEG, IRQ8_HANDLER);
            for v in 0x71..=0x77 {
                self.set_interrupt_vector(v, BIOS_SEG, SLAVE_EOI_HANDLER);
            }
            self.set_interrupt_vector(0x75, BIOS_SEG, IRQ13_HANDLER);
            if self.cpu.memory.midi_card.is_some() {
                self.set_interrupt_vector(0x71, BIOS_SEG, crate::bios::IRQ9_HANDLER);
            }
            if self.cpu.memory.hardware().modern_bios {
                self.set_interrupt_vector(0x74, BIOS_SEG, crate::bios_mouse::IRQ12_HANDLER);
            }
        }
        // Data pointers rather than code
        self.set_interrupt_vector(0x1D, 0, 0);
        // INT 79h stays zero: copy-protection schemes test it (SeaBIOS
        // does the same)
        self.set_interrupt_vector(0x79, 0, 0);
        self.set_interrupt_vector(0x1E, BIOS_SEG, crate::bios::DISK_PARAMETER_TABLE_OFFSET);
        // 8x8 graphics font: INT 1Fh = characters 80h-FFh, INT 43h = all
        use crate::vga_int10::FONT_8X8_OFFSET;
        self.set_interrupt_vector(0x1F, BIOS_SEG, FONT_8X8_OFFSET + 0x400);
        self.set_interrupt_vector(0x43, BIOS_SEG, FONT_8X8_OFFSET);

        // A program that restarts the PC with a jump to the BIOS, as KEYB does for
        // Ctrl+Alt+Delete, can leave the keyboard off with scan codes waiting.
        self.cpu.memory.kbc.reset();
        self.cpu.memory.update_irq_lines();

        // Interrupt controllers: vectors 08h/70h; IRQ 0, 1, 2 (cascade) and
        // 6 enabled on the master, IRQ 8, 13 and 14 on the slave
        if at_chips {
            // And IRQ 9 for a card that programs look for at IRQ 2
            let second = match self.cpu.memory.midi_card {
                Some(_) => 0x9C,
                None => 0x9E,
            };
            self.cpu.memory.pic.init_pc_at(0xB8, second);
        } else {
            self.cpu.memory.pic.init_pc_xt(0xBC);
            // The keyboard runs, and DMA channel 0 refreshes the memory: read,
            // with automatic start over after 64 KB
            for (port, value) in [(0x61, 0x48), (0x0B, 0x58), (0x01, 0xFF), (0x01, 0xFF)] {
                self.cpu.memory.io_write(port, value);
            }
            self.cpu.memory.io_write(0x0A, 0x00);
        }

        self.cpu.memory.init_cmos(self.cpu.has_fpu());
        self.cpu.memory.rtc.poke(0x0F, 0);
        self.init_bda();
        // The printer is selected and not in its reset. This also turns a Disney Sound
        // Source off.
        let ready = CONTROL_NOT_INIT | CONTROL_SELECT_IN;
        self.cpu.memory.io_write(crate::bus::LPT1 + 2, ready);
        self.set_hard_disk_tables();
        self.vga_set_mode(0x03);
        let ram = self.cpu.memory.memory_kb() * 1024;
        self.cpu.set_up_memory_types(ram);
    }

    /// How to reach a hard disk without the BIOS, for INT 13h AH=48h (the device
    /// parameter table extension of EDD-1.1)
    fn set_drive_table(&mut self, drive: u8) {
        if !self.cpu.memory.hardware().modern_bios {
            return;
        }
        const LBA: u8 = 0x10;
        const TRANSLATED: u8 = 0x08;
        const REVISION: u8 = 0x11;
        // A disk on the CD is not on these ports
        let Some(index) = self.cpu.memory.hard_drive_index(drive) else {
            return;
        };
        let translated = self.cpu.memory.disk_image(drive).is_some_and(|image| {
            let shape = crate::bus::ide_geometry(&*image);
            crate::disk::disk_geometry(drive, &*image).2 != shape.heads || shape.cylinders > 1024
        });
        let options = LBA | if translated { TRANSLATED } else { 0 };
        // Ports 1F0h and 3F6h, the drive with LBA, IRQ 14, one sector per
        // interrupt, no DMA, PIO mode 0 timing
        let mut table = [
            0xF0,
            0x01,
            0xF6,
            0x03,
            0xE0 | (index as u8) << 4,
            0,
            14,
            1,
            0,
            0,
            options,
            0,
            0,
            0,
            REVISION,
            0,
        ];
        let sum = table.iter().fold(0u8, |sum, byte| sum.wrapping_add(*byte));
        table[15] = sum.wrapping_neg();
        let base = ((EBDA_SEGMENT as u32) << 4) + (DRIVE_TABLES + 16 * index as u16) as u32;
        for (address, byte) in (base..).zip(table) {
            self.mem_write(address, byte);
        }
    }

    /// The parameter tables of the hard disks, which INT 41h and INT 46h point
    /// at. They are in the extended BIOS data area, as on real machines. An XT has
    /// none, and gets them in the vectors above BFh, which BASIC in ROM used.
    fn set_hard_disk_tables(&mut self) {
        let (segment, tables) = if self.cpu.memory.hardware().at_chips {
            (EBDA_SEGMENT, [(0x80, 0x41, 0x3D), (0x81, 0x46, 0x4D)])
        } else {
            (0x0030, [(0x80, 0x41, 0x00), (0x81, 0x46, 0x10)])
        };
        for (drive, vector, offset) in tables {
            let Some(image) = self.cpu.memory.disk_image(drive) else {
                continue;
            };
            let (cylinders, sectors, heads) = crate::disk::disk_geometry(drive, &*image);
            let [low, high] = cylinders.to_le_bytes();
            let control = if heads > 8 { 0x08 } else { 0 };
            // No write precompensation; the landing zone is the last cylinder
            let table = [
                low, high, heads, 0, 0, 0xFF, 0xFF, 0, control, 0, 0, 0, low, high, sectors, 0,
            ];
            let base = ((segment as u32) << 4) + offset as u32;
            for (address, byte) in (base..).zip(table) {
                self.mem_write(address, byte);
            }
            self.set_drive_table(drive);
            self.set_interrupt_vector(vector, segment, offset);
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
        // An XT has none; the word is the port of a fourth printer there.
        let at_chips = self.cpu.memory.hardware().at_chips;
        let ebda_segment = if at_chips { EBDA_SEGMENT } else { 0 }; // Standard location: 639KB mark
        self.mem_write(0x40E, (ebda_segment & 0xFF) as u8);
        self.mem_write(0x40F, ((ebda_segment >> 8) & 0xFF) as u8);

        // Equipment list word at 0x0040:0x0010
        // Bit 0: Floppy drives installed
        // Bits 4-5: Initial video mode (10=CGA 80x25)
        // Bits 6-7: Number of floppy drives - 1
        // Bits 9-11: Number of serial ports (2)
        // Bits 14-15: Number of parallel printers (1)
        // Bit 12: Game port
        // Bit 1: Math coprocessor
        let equipment_word: u16 = 0b0101_0100_0010_0001 // LPT1, game port, COM1+2, Floppy, CGA
            | if self.cpu.memory.mda.is_some() { 0x30 } else { 0 } // Monochrome
            | (self.cpu.has_fpu() as u16) << 1
            | self.pointing_device_flag();
        self.mem_write(0x410, (equipment_word & 0xFF) as u8);
        self.mem_write(0x411, ((equipment_word >> 8) & 0xFF) as u8);

        // Memory size in KB at 0x0040:0x0013 (conventional memory, max 640KB)
        let memory_kb = self.base_memory_kb();
        self.mem_write(0x413, (memory_kb & 0xFF) as u8);
        self.mem_write(0x414, ((memory_kb >> 8) & 0xFF) as u8);

        // Keyboard flags at 0x0040:0x0017 (shift states, etc.)
        self.mem_write(0x417, 0x00); // No keys pressed
        self.mem_write(0x418, 0x00); // Extended keyboard flags
        self.mem_write(0x419, 0x00); // Alt+keypad character
        if at_chips {
            // Keyboard status 3: 101/102-key enhanced keyboard installed
            self.mem_write(0x496, crate::bios_keyboard::flags3::KBD_101);
        }

        // Keyboard buffer area at 0x0040:0x001E (32 bytes) is already zeroed
        // by RAM initialization (vec![0; ram_size] in bus.rs)
        // INT 09h (bios_keyboard_irq) fills it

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
        // seeded from the RTC time of day like an AT BIOS POST. An XT starts at
        // midnight.
        let t = self.cpu.memory.rtc.time();
        let secs = match at_chips {
            true => t.hour as u64 * 3600 + t.minute as u64 * 60 + t.second as u64,
            false => 0,
        };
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
        self.mem_write(BDA_HARD_DRIVE_COUNT, self.cpu.memory.hard_drive_count());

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

        if !at_chips {
            return;
        }

        // Initialize Extended BIOS Data Area (EBDA) at 0x9FC0:0x0000
        // This is critical for Windows and Linux boot
        let ebda_base = (EBDA_SEGMENT as u32) << 4;

        // First word of EBDA should contain its size in KB (1KB = 0x0001)
        self.mem_write(ebda_base, 0x01);
        self.mem_write(ebda_base + 1, 0x00);

        // Clear rest of EBDA (1KB total)
        for offset in 2..1024 {
            self.mem_write(ebda_base + offset, 0x00);
        }
        self.start_mouse();
        self.write_acpi_tables();
    }

    /// Resume after a CPU reset according to the CMOS shutdown code
    /// (IBM AT BIOS convention used by 286 protected-mode software)
    fn bios_shutdown_check(&mut self) {
        if !self.cpu.memory.hardware().at_chips {
            return; // No CMOS memory for the code
        }
        let code = self.cpu.memory.rtc.peek(0x0F);
        if !matches!(code, 0x05 | 0x09 | 0x0A | 0x0B | 0x0C) {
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
            0x09 => {
                self.finish_block_move(resume_seg, resume_ip);
                self.cpu.cs = 0xF000;
                self.cpu.ip = crate::bios::IRET_INSTRUCTION as u32;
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

    /// The end of INT 15h AH=87h as the BIOS of the AT does it, after the reset that
    /// takes the 80286 out of protected mode. Windows 3.1 resumes this way too. The
    /// stack has DS, ES, the registers of PUSHA and the frame of the interrupt.
    fn finish_block_move(&mut self, ss: u16, sp: u16) {
        self.cpu.memory.xms.set_a20_enabled(false);
        let stack = |i: u16| ((ss as u32) << 4) + sp.wrapping_add(2 * i) as u32;
        let saved: [u16; 10] = std::array::from_fn(|i| self.read_word_linear(stack(i as u16)));
        let [ds, es, registers @ ..] = saved;
        // The fourth is SP, which POPA leaves alone.
        let [di, si, bp, _, bx, dx, cx, ax] = registers.map(u32::from);
        let cpu = &mut self.cpu;
        (cpu.ds, cpu.es, cpu.ss) = (ds, es, ss);
        (cpu.di, cpu.si, cpu.bp, cpu.bx) = (di, si, bp, bx);
        (cpu.dx, cpu.cx) = (dx, cx);
        // AH = 0, CF = 0 and ZF = 1: no error
        cpu.ax = ax & 0x00FF;
        cpu.sp = sp.wrapping_add(20).into();
        let flags = stack(12);
        let low = self.mem_read(flags) & !0x01 | 0x40;
        self.mem_write(flags, low);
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

    /// INT 09h body: process the byte read from port 60h. Returns what the
    /// ROM handler has to do next (see `bios::write_hle_code`): 0 nothing,
    /// 1 INT 1Bh (Ctrl+Break), 2 INT 05h (Print Screen), 3 wait for the end
    /// of the pause, 4 and 5 INT 15h AH=85h (SysReq pressed, released).
    fn bios_keyboard_irq(&mut self, byte: u8) -> u8 {
        use crate::bios_keyboard::*;
        let mut st = self.kb_state();
        let action = st.process(byte);
        self.set_kb_state(&st);
        match action {
            KbAction::None => 0,
            KbAction::Store(key) => {
                // A full buffer drops the key (a real BIOS beeps)
                let _ = self.kb_buffer_push(key);
                0
            }
            KbAction::CtrlBreak => {
                let (start, _) = self.kb_buffer_bounds();
                self.write_word_linear(Self::BDA_KB_BUFFER_HEAD_ADDR, start);
                self.write_word_linear(Self::BDA_KB_BUFFER_TAIL_ADDR, start);
                let _ = self.kb_buffer_push(0x0000);
                let flag = self.mem_read(BDA_BREAK_FLAG);
                self.mem_write(BDA_BREAK_FLAG, flag | 0x80);
                1
            }
            KbAction::PrintScreen => 2,
            KbAction::Reboot => {
                // Warm boot: POST skips the memory test when 0040:0072h = 1234h
                self.write_word_linear(0x472, 0x1234);
                self.cpu.memory.request_reset();
                0
            }
            KbAction::Pause => 3,
            KbAction::SysReq(true) => 4,
            KbAction::SysReq(false) => 5,
        }
    }

    /// Keyboard state from the BIOS Data Area
    fn kb_state(&self) -> crate::bios_keyboard::KbState {
        use crate::bios_keyboard::*;
        KbState {
            flags1: self.mem_read(BDA_FLAGS1),
            flags2: self.mem_read(BDA_FLAGS2),
            flags3: self.mem_read(BDA_FLAGS3),
            alt_input: self.mem_read(BDA_ALT_INPUT),
            leds: self.mem_read(BDA_LEDS),
        }
    }

    fn set_kb_state(&mut self, st: &crate::bios_keyboard::KbState) {
        use crate::bios_keyboard::*;
        self.mem_write(BDA_FLAGS1, st.flags1);
        self.mem_write(BDA_FLAGS2, st.flags2);
        self.mem_write(BDA_FLAGS3, st.flags3);
        self.mem_write(BDA_ALT_INPUT, st.alt_input);
        self.mem_write(BDA_LEDS, st.leds);
    }

    pub(crate) fn write_word_linear(&mut self, addr: u32, value: u16) {
        self.mem_write(addr, value as u8);
        self.mem_write(addr + 1, (value >> 8) as u8);
    }

    /// Type-ahead buffer start and end offsets (0040:0080h/0082h), with the
    /// defaults when they are unset or invalid
    fn kb_buffer_bounds(&self) -> (u16, u16) {
        let start = self.read_word_linear(Self::BDA_KB_BUFFER_START_ADDR);
        let end = self.read_word_linear(Self::BDA_KB_BUFFER_END_ADDR);
        if start == 0 || end <= start + 2 || start & 1 != 0 || end & 1 != 0 {
            (
                Self::BDA_KB_BUFFER_START_OFFSET,
                Self::BDA_KB_BUFFER_END_OFFSET,
            )
        } else {
            (start, end)
        }
    }

    /// Head and tail of the type-ahead buffer, reset to empty if invalid
    fn kb_buffer_pointers(&mut self) -> (u16, u16) {
        let (start, end) = self.kb_buffer_bounds();
        let head = self.read_word_linear(Self::BDA_KB_BUFFER_HEAD_ADDR);
        let tail = self.read_word_linear(Self::BDA_KB_BUFFER_TAIL_ADDR);
        let valid = |p: u16| p >= start && p < end && p & 1 == 0;
        if valid(head) && valid(tail) {
            (head, tail)
        } else {
            self.write_word_linear(Self::BDA_KB_BUFFER_HEAD_ADDR, start);
            self.write_word_linear(Self::BDA_KB_BUFFER_TAIL_ADDR, start);
            (start, start)
        }
    }

    /// Append a keystroke to the type-ahead buffer. False if it is full.
    fn kb_buffer_push(&mut self, key: u16) -> bool {
        let (_, end) = self.kb_buffer_bounds();
        let (start, _) = self.kb_buffer_bounds();
        let (head, tail) = self.kb_buffer_pointers();
        let mut next = tail + 2;
        if next >= end {
            next = start;
        }
        if next == head {
            return false;
        }
        self.write_word_linear(0x400 + tail as u32, key);
        self.write_word_linear(Self::BDA_KB_BUFFER_TAIL_ADDR, next);
        true
    }

    /// First keystroke in the type-ahead buffer
    fn kb_buffer_peek(&mut self) -> Option<u16> {
        let (head, tail) = self.kb_buffer_pointers();
        (head != tail).then(|| self.read_word_linear(0x400 + head as u32))
    }

    /// Remove the first keystroke from the type-ahead buffer
    fn kb_buffer_pop(&mut self) {
        let (start, end) = self.kb_buffer_bounds();
        let (head, tail) = self.kb_buffer_pointers();
        if head != tail {
            let mut next = head + 2;
            if next >= end {
                next = start;
            }
            self.write_word_linear(Self::BDA_KB_BUFFER_HEAD_ADDR, next);
        }
    }

    /// Handle INT 10h - BIOS Video Services
    ///
    /// Provides video hardware abstraction for DOS and applications through BIOS interrupt 0x10.
    /// This implementation supports MDA, Hercules, CGA, EGA, and VGA video modes and text operations.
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
    /// - **0x4F**: VESA functions of the SVGA adapter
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

        // TODO: replay for the EGA too, from tables of its modes in the ROM
        // Called from V86 mode through the ROM stub: record the port
        // accesses so a monitor that traps VGA ports sees them
        let record = matches!(
            self.cpu.memory.video_adapter_type(),
            VideoAdapterType::Vga
                | VideoAdapterType::Svga
                | VideoAdapterType::GeForce3
                | VideoAdapterType::Voodoo3
        ) && self.hle_from_stub
            && self.cpu.in_v86_mode();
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
        if !handled {
            self.log_stub_interrupt(0x10, Some(ah), "Video BIOS (unsupported subfunction)");
        }
        self.simulate_iret();
        51
    }

    /// Handle INT 16h - Keyboard BIOS services
    ///
    /// The type-ahead buffer and shift flags live in the BIOS Data Area, so
    /// programs and keyboard drivers (KEYB) that use them directly see the
    /// same state as these services.
    ///
    /// # Supported Subfunctions (AH register)
    /// - **00h/10h**: Read keystroke (XT / enhanced form)
    /// - **01h/11h**: Check for keystroke (XT / enhanced form)
    /// - **02h/12h**: Get shift flags (/ extended shift flags)
    /// - **03h**: Set typematic rate (accepted, the host repeats keys)
    /// - **05h**: Store keystroke in buffer (used by KEYB and macro tools)
    /// - **09h**: Get keyboard functionality
    /// - **0Ah**: Get keyboard ID
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int16h(&mut self) -> u32 {
        // Skip the INT 16h instruction (2 bytes: 0xCD 0x16)
        // We intercept before CPU executes it, so just advance IP past it
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // Keys typed before the keyboard interrupt was available
        self.drain_host_keyboard_queue();

        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;
        if ah > 0x02 && !self.cpu.memory.hardware().at_chips {
            return 51; // The BIOS of the XT returns with nothing changed.
        }
        match ah {
            0x00 => self.int16h_read_keystroke(false),
            0x10 => self.int16h_read_keystroke(true),
            0x01 => self.int16h_check_keystroke(false),
            0x11 => self.int16h_check_keystroke(true),
            0x02 => {
                let flags = self.mem_read(crate::bios_keyboard::BDA_FLAGS1);
                self.cpu.ax = (self.cpu.ax & 0xFFFF_FF00) | flags as u32;
                51
            }
            0x12 => {
                let st = self.kb_state();
                let ah = crate::bios_keyboard::extended_shift_flags(&st);
                self.cpu.ax = (self.cpu.ax & 0xFFFF_0000) | (ah as u32) << 8 | st.flags1 as u32;
                51
            }
            0x03 => 51,
            0x05 => {
                let ok = self.kb_buffer_push(self.cpu.cx as u16);
                self.cpu.ax = (self.cpu.ax & 0xFFFF_FF00) | (!ok) as u32;
                self.set_carry_flag(!ok);
                51
            }
            0x09 => {
                // Functions 0Ah and 10h-12h are supported
                self.cpu.ax = (self.cpu.ax & 0xFFFF_FF00) | 0x30;
                51
            }
            0x0A => {
                // MF-II keyboard with translation
                self.cpu.bx = (self.cpu.bx & 0xFFFF_0000) | 0x41AB;
                51
            }
            _ => 51,
        }
    }

    /// Run scan code bytes queued while no keyboard interrupt could be
    /// delivered (before boot) through the INT 09h translation
    fn drain_host_keyboard_queue(&mut self) {
        while let Some(byte) = self.cpu.memory.keyboard.pop() {
            // Ctrl+Break / Print Screen need the ROM handler; dropped here
            let _ = self.bios_keyboard_irq(byte);
        }
    }

    /// Next keystroke as INT 16h function `enhanced` (10h/11h) or 00h/01h
    /// sees it, discarding keystrokes that function cannot return
    fn int16h_next_keystroke(&mut self, enhanced: bool) -> Option<u16> {
        use crate::bios_keyboard::{int16h_view, KeystrokeView};
        self.drain_host_keyboard_queue();
        while let Some(key) = self.kb_buffer_peek() {
            match int16h_view(key, enhanced) {
                KeystrokeView::Return(k) => return Some(k),
                KeystrokeView::Discard => self.kb_buffer_pop(),
            }
        }
        None
    }

    /// INT 16h, AH=00h/10h: Read keystroke (blocking)
    fn int16h_read_keystroke(&mut self, enhanced: bool) -> u32 {
        let Some(key) = self.int16h_next_keystroke(enhanced) else {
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
        };
        self.kb_buffer_pop();
        log(LogCategory::Interrupts, LogLevel::Trace, || {
            format!("INT 16h: read keystroke {:04X}", key)
        });
        // AH = scan code, AL = character
        self.cpu.ax = (self.cpu.ax & 0xFFFF_0000) | key as u32;
        self.cpu.set_halted(false);
        51
    }

    /// INT 16h, AH=01h/11h: Check for keystroke (non-blocking)
    fn int16h_check_keystroke(&mut self, enhanced: bool) -> u32 {
        // ZF = 1 if no key is available, else ZF = 0 and AX = keystroke
        match self.int16h_next_keystroke(enhanced) {
            Some(key) => {
                self.set_zero_flag(false);
                self.cpu.ax = (self.cpu.ax & 0xFFFF_0000) | key as u32;
            }
            None => {
                self.set_zero_flag(true);
                self.cpu.ax &= 0xFFFF_0000;
            }
        }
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
        self.int16h_read_keystroke(false);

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
        self.vga_teletype(ch, 0x07);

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
            self.int16h_check_keystroke(false);

            // Check zero flag to see if key is available
            let key_available = (self.cpu.flags & 0x0040) == 0; // ZF=0 means key available

            if key_available {
                // Key is available - read it with INT 16h AH=00h
                self.cpu.ax = 0x0000u32; // AH=00h (read keystroke)
                self.int16h_read_keystroke(false);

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
            self.vga_teletype(dl, 0x07);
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
        self.int16h_read_keystroke(false);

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
        self.int16h_read_keystroke(false);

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
            self.vga_teletype(ch, 0x07);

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
        self.int16h_check_keystroke(false);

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
        // Bits 2-3: PC/XT: RAM on the system board (00=16K, 01=32K, 10=48K, 11=64K+)
        //           AT and later: bit 2 = PS/2 mouse installed, bit 3 unused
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

        // Bit 1: Math coprocessor
        if self.cpu.has_fpu() {
            equipment_flags |= 0b0000_0000_0000_0010;
        }

        // Bits 2-3: 64K+ on a PC/XT. From the AT on, bit 2 is for a PS/2 mouse. It
        // stays clear with a mouse on COM1: the mouse driver of Windows 95 Setup
        // looks no further once this bit promises a PS/2 mouse.
        if matches!(
            self.cpu.model(),
            CpuModel::Intel8086 | CpuModel::Intel8088 | CpuModel::Intel80186 | CpuModel::Intel80188
        ) {
            equipment_flags |= 0b0000_0000_0000_1100;
        }
        equipment_flags |= self.pointing_device_flag();

        // Bits 4-5: Initial video mode
        let video_mode_bits = match video_type {
            VideoAdapterType::Mda | VideoAdapterType::Hercules => 0b11, // 80x25 monochrome
            VideoAdapterType::Cga => 0b10,                              // 80x25 color
            _ => 0b00, // By the BIOS of the adapter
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

        // Bit 12: Game port
        equipment_flags |= 0b0001_0000_0000_0000;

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

    /// Conventional memory that programs can use. The extended BIOS data area is
    /// not part of it, except on the machines that always counted it.
    fn base_memory_kb(&self) -> u32 {
        let bus = &self.cpu.memory;
        let kb = bus.conventional_memory_kb();
        if bus.hardware().modern_bios {
            kb.min(EBDA_SEGMENT as u32 / 64)
        } else {
            kb
        }
    }

    /// Handle INT 12h - Get Memory Size
    /// Returns the amount of conventional memory in KB in AX
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int12h(&mut self) -> u32 {
        // Skip the INT 12h instruction (2 bytes: 0xCD 0x12)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        // The BIOS data area has the size. Programs that stay below 640 KB, such as
        // the RAM disk that starts floppy images, make it smaller.
        let memory_kb = match self.read_word_linear(0x413) {
            0 => self.base_memory_kb(), // No self-test has run
            kb => kb as u32,
        };

        // Return conventional memory size in AX
        self.cpu.ax = memory_kb;

        // Clear carry flag (success)
        self.set_carry_flag(false);

        51
    }

    /// Simulate INT instruction: push FLAGS, CS, IP and clear IF
    fn simulate_int_call(&mut self) {
        // Calculate return address (IP points to INT opcode, return is INT+2)
        let return_ip = self.cpu.ip.wrapping_add(2);

        // Push FLAGS
        let sp = (self.cpu.sp as u16).wrapping_sub(2) as u32;
        let ss = self.cpu.ss;
        let flags_addr = ((ss as u32) << 4) + sp;
        self.mem_write(flags_addr, (self.cpu.flags & 0xFF) as u8);
        self.mem_write(flags_addr + 1, ((self.cpu.flags >> 8) & 0xFF) as u8);
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | sp;

        // Clear IF and TF, as INT does: no nested interrupts or single steps
        const FLAG_IF: u32 = 0x0200;
        const FLAG_TF: u32 = 0x0100;
        self.cpu.flags &= !(FLAG_IF | FLAG_TF);

        // Push CS
        let sp = (self.cpu.sp as u16).wrapping_sub(2) as u32;
        let cs_addr = ((ss as u32) << 4) + sp;
        self.mem_write(cs_addr, (self.cpu.cs & 0xFF) as u8);
        self.mem_write(cs_addr + 1, ((self.cpu.cs >> 8) & 0xFF) as u8);
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | sp;

        // Push return IP
        let sp = (self.cpu.sp as u16).wrapping_sub(2) as u32;
        let ip_addr = ((ss as u32) << 4) + sp;
        self.mem_write(ip_addr, (return_ip & 0xFF) as u8);
        self.mem_write(ip_addr + 1, ((return_ip >> 8) & 0xFF) as u8);
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | sp;

        // Update IP to point past the INT instruction
        self.cpu.ip = return_ip;
    }

    /// Simulate IRET: pop IP, CS, FLAGS from stack
    fn simulate_iret(&mut self) {
        // Pop IP
        let sp = self.cpu.sp & 0xFFFF;
        let ss = self.cpu.ss;
        let ip_addr = ((ss as u32) << 4) + sp;
        let new_ip = self.mem_read(ip_addr) as u16 | ((self.mem_read(ip_addr + 1) as u16) << 8);
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | (sp as u16).wrapping_add(2) as u32;

        // Pop CS
        let sp = self.cpu.sp & 0xFFFF;
        let cs_addr = ((ss as u32) << 4) + sp;
        let new_cs = self.mem_read(cs_addr) as u16 | ((self.mem_read(cs_addr + 1) as u16) << 8);
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | (sp as u16).wrapping_add(2) as u32;

        // Pop FLAGS
        let sp = self.cpu.sp & 0xFFFF;
        let flags_addr = ((ss as u32) << 4) + sp;
        let new_flags =
            self.mem_read(flags_addr) as u16 | ((self.mem_read(flags_addr + 1) as u16) << 8);
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | (sp as u16).wrapping_add(2) as u32;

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
        let sp = (self.cpu.sp as u16).wrapping_add(4) as u32;
        let flags_addr = ((ss as u32) << 4) + sp;

        // Write current FLAGS to stack
        self.mem_write(flags_addr, (self.cpu.flags & 0xFF) as u8);
        self.mem_write(flags_addr + 1, ((self.cpu.flags >> 8) & 0xFF) as u8);
    }

    /// Handle INT 13h BIOS disk services
    fn handle_int13h(&mut self) -> u32 {
        if self.show_floppy_motor() {
            return 51;
        }

        // Simulate INT instruction: push FLAGS, CS, IP and advance past INT opcode
        self.simulate_int_call();

        // Get function code from AH register
        let ah = ((self.cpu.ax >> 8) & 0xFF) as u8;

        log(LogCategory::Bus, LogLevel::Trace, || {
            format!("INT 13h AH=0x{:02X}", ah)
        });

        // The BIOS uses the lower halves of the registers
        let before = [
            self.cpu.ax,
            self.cpu.bx,
            self.cpu.cx,
            self.cpu.dx,
            self.cpu.di,
        ];
        let drive = self.cpu.dx as u8;

        // Execute the appropriate INT 13h function
        // These functions will set AX (status in AH) and carry flag
        let extensions = self.cpu.memory.hardware().bios_extensions;
        let cycles = match ah {
            0x41..=0x4F if !extensions => self.int13h_unsupported(ah),
            0x00 => self.int13h_reset(),
            0x01 => self.int13h_get_status(),
            0x02 => self.int13h_read_sectors(),
            0x03 => self.int13h_write_sectors(),
            0x04 => self.int13h_verify_sectors(),
            0x05 => self.int13h_format_track(),
            0x08 => self.int13h_get_drive_params(),
            0x09 | 0x0C | 0x0D | 0x10 | 0x11 | 0x14 => self.int13h_hard_disk_command(ah),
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
            0x4B => self.int13h_cd_boot(),
            0x4E => self.int13h_get_media_status(), // CD-ROM: Get media status
            _ => self.int13h_unsupported(ah),
        };

        let cpu = &mut self.cpu;
        let results = [
            &mut cpu.ax,
            &mut cpu.bx,
            &mut cpu.cx,
            &mut cpu.dx,
            &mut cpu.di,
        ];
        for (register, before) in results.into_iter().zip(before) {
            *register = before & 0xFFFF_0000 | *register & 0xFFFF;
        }
        // AH=15h returns a kind of drive in AH, and AH=41h a version
        if !matches!(ah, 0x01 | 0x15 | 0x41) {
            self.note_disk_status(drive);
        }

        if ah == 0x02 && self.cpu.flags & 1 == 0 {
            self.show_disk_ports();
        }

        // Update FLAGS on stack to ensure modified flags are returned to caller
        // (INT 13h functions modify the carry flag to indicate success/error)
        self.update_flags_on_stack();

        // Simulate IRET to return from interrupt
        self.simulate_iret();

        cycles
    }

    fn int13h_unsupported(&mut self, ah: u8) -> u32 {
        log(LogCategory::Stubs, LogLevel::Warn, || {
            format!("!!! UNSUPPORTED INT 13h function: AH=0x{:02X} !!!", ah)
        });
        // Unsupported function - set error in AH
        self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
        self.set_carry_flag(true);
        51 // Approximate INT instruction timing
    }

    /// Before the BIOS uses a floppy disk, turn on the motor of the drive with
    /// OUT instructions, if a monitor traps the port. Then the service starts
    /// again at [`MOTOR_ON_STUB`]. Returns whether that is under way.
    ///
    /// Windows 95 and 98 write a sector with INT 13h and watch the port to learn
    /// which drive of the controller a BIOS drive is. They end the call there,
    /// so it must not have written anything yet. If the BIOS never uses the port,
    /// they leave the floppy drives to it ("MS-DOS compatibility mode").
    fn show_floppy_motor(&mut self) -> bool {
        use crate::bios::MOTOR_ON_STUB;
        const DIGITAL_OUTPUT_PORT: u16 = 0x3F2;
        let function = (self.cpu.ax >> 8) as u8;
        let drive = self.cpu.dx as u8;
        if !matches!(function, 0x02..=0x05)
            || !self.hle_from_stub
            || self.cpu.ip as u16 == MOTOR_ON_STUB
            || !self.cpu.in_v86_mode()
            || self.cpu.io_access_allowed(DIGITAL_OUTPUT_PORT, 1)
            || !self.cpu.memory.is_floppy_drive(drive)
        {
            return false;
        }
        // The motor and the drive, with DMA and interrupts on and no reset
        let value = 0x10 << drive | 0x0C | drive;
        let frame = [MOTOR_ON_STUB, self.cpu.cs, self.cpu.flags as u16];
        let sp = (self.cpu.sp as u16).wrapping_sub(frame.len() as u16 * 2);
        for (offset, word) in (0..).step_by(2).zip(frame) {
            let address = self
                .cpu
                .linear_address(self.cpu.ss, sp.wrapping_add(offset));
            self.write_word_linear(address, word);
        }
        self.cpu.sp = (self.cpu.sp & 0xFFFF_0000) | sp as u32;
        self.start_port_program(&[crate::bios_io::IoOp::Out8(DIGITAL_OUTPUT_PORT, value)]);
        true
    }

    /// Write the address of the sector that was read to the ports of the hard
    /// disk, if a monitor traps them. Windows 95 and 98 read sectors with INT
    /// 13h and watch the ports to learn which IDE drive a BIOS drive is, and how
    /// the BIOS translates addresses. If that does not match, they leave the disk
    /// to the BIOS ("MS-DOS compatibility mode").
    fn show_disk_ports(&mut self) {
        const SECTOR_PORT: u16 = 0x1F3;
        if !self.hle_from_stub
            || !self.cpu.in_v86_mode()
            || self.cpu.io_access_allowed(SECTOR_PORT, 1)
        {
            return;
        }
        let [drive, head, ..] = self.cpu.dx.to_le_bytes();
        let [sector, cylinder, ..] = self.cpu.cx.to_le_bytes();
        let memory = &self.cpu.memory;
        let (Some(disk), Some(image)) = (memory.hard_drive_index(drive), memory.disk_image(drive))
        else {
            return;
        };
        let (_, sectors, heads) = crate::disk::disk_geometry(drive, &*image);
        let cylinder = (sector as u32 & 0xC0) << 2 | cylinder as u32;
        let track = cylinder * heads as u32 + head as u32;
        let lba = track * sectors as u32 + (sector as u32 & 0x3F) - 1;
        let [low, mid, high, top] = lba.to_le_bytes();
        let device = 0xE0 | (disk as u8) << 4 | top & 0x0F;
        let registers = [low, mid, high, device];
        let writes = (SECTOR_PORT..).zip(registers);
        self.pending_port_program = Some(
            writes
                .map(|(port, value)| crate::bios_io::IoOp::Out8(port, value))
                .collect(),
        );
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

        // Validate count: 80h sectors fill a segment
        // NOTE: count=0 is valid and means "do nothing successfully" (used by DOS to test disk readiness)
        if count > 128 {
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
        let buffer_offset = self.cpu.bx & 0xFFFF;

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
                self.write_far_byte(buffer_seg, offset, byte);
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
                self.write_far_byte(buffer_seg, offset, byte);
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
                    let byte = self.read_far_byte(buffer_seg, offset);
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

        // Validate count: 80h sectors fill a segment
        // NOTE: count=0 is valid and means "do nothing successfully"
        if count > 128 {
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
        let buffer_offset = self.cpu.bx & 0xFFFF;

        // Read data from memory at ES:BX
        let buffer_size = (count as usize) * 512;
        let mut buffer = vec![0u8; buffer_size];
        for (i, byte) in buffer.iter_mut().enumerate() {
            let offset = (buffer_offset as u16).wrapping_add(i as u16);
            *byte = self.read_far_byte(buffer_seg, offset);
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

        // Check if drive exists
        let drive_exists = if drive < 0x80 {
            // With or without a disk
            drive < self.cpu.memory.floppy_count()
        } else {
            self.cpu.memory.disk_image(drive).is_some()
        };

        if !drive_exists {
            // Invalid drive - return error
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        }

        // Get drive parameters
        if let Some((cylinders, sectors_per_track, heads)) =
            DiskController::get_drive_params(drive, self.cpu.memory.disk_image(drive).as_deref())
        {
            // BL = drive type (for floppies)
            if drive < 0x80 {
                let drive_type = match (cylinders, sectors_per_track) {
                    (..=42, _) => 0x01, // 360 KB
                    (_, 15) => 0x02,    // 1.2 MB
                    (_, ..=9) => 0x03,  // 720 KB
                    (_, 22..) => 0x06,  // 2.88 MB
                    _ => 0x04,          // 1.44 MB
                };
                self.cpu.bx = (self.cpu.bx & 0xFF00) | drive_type;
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
                self.cpu.memory.floppy_count()
            } else {
                // Hard drives: read from BIOS Data Area at 0x0040:0x0075
                // If BDA is not initialized (0), count directly
                let bda_count = self.mem_read(BDA_HARD_DRIVE_COUNT);
                if bda_count > 0 {
                    bda_count
                } else {
                    self.cpu.memory.hard_drive_count()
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
            if self.cpu.memory.disk_image(drive).is_none() {
                // No such drive
                self.cpu.ax &= 0x00FF; // AH = 00h (no such drive)
                self.set_carry_flag(false);
                return 51;
            }

            if let Some((cylinders, sectors_per_track, heads)) = DiskController::get_drive_params(
                drive,
                self.cpu.memory.disk_image(drive).as_deref(),
            ) {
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

        // CH = lower 8 bits of the last track number
        let ch = ((self.cpu.cx >> 8) & 0xFF) as u8;

        // CL = sectors per track
        let cl = (self.cpu.cx & 0xFF) as u8;

        log(LogCategory::Bus, LogLevel::Debug, || {
            format!(
                "INT 13h AH=18h: Set media type for drive 0x{:02X}, last track={}, sectors={}",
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
        // - 80 tracks, 36 sectors = 2.88M (3.5" ED)
        let is_valid_format =
            matches!((ch, cl), (39, 9) | (79, 9) | (79, 15) | (79, 18) | (79, 36));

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

        let bx = self.cpu.bx as u16;
        let drive = self.cpu.dx as u8;
        let is_missing_disk =
            (0x80..0xE0).contains(&drive) && self.cpu.memory.disk_image(drive).is_none();

        if bx == 0x55AA && !is_missing_disk {
            // Extended INT 13h supported for all drives (floppy and hard disk)
            // Modern BIOS implementations support extensions for both drive types
            // BX = 0xAA55 (signature)
            self.cpu.bx = 0xAA55u32;

            // AH = version: 21h = EDD-1.1, 30h = EDD-3.0. The older machines have
            // always said the latter, without its longer answers from AH=48h.
            let modern = self.cpu.memory.hardware().modern_bios;
            let version = if modern { 0x21 } else { 0x30 };
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (version << 8);

            // CX = API subset support bitmap
            // Bit 0 = extended disk access functions (AH=42h-44h, 47h, 48h)
            // Bit 1 = removable drive controller functions (AH=45h, 46h, 48h, 49h, INT 15h AH=52h)
            // Bit 2 = enhanced disk drive (EDD) support (AH=48h)
            // We support bits 0 and 2
            self.cpu.cx = 0x0001 | 0x0004; // Bit 0 (extended access) + Bit 2 (EDD)

            self.set_carry_flag(false);
        } else {
            // No such hard disk, or invalid BX signature
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Error
            self.set_carry_flag(true);
        }

        51
    }

    /// Address that DS:SI points at. The upper half of ESI is not part of it, and
    /// 32-bit programs leave anything there.
    fn ds_si(&self) -> u32 {
        ((self.cpu.ds as u32) << 4) + (self.cpu.si & 0xFFFF)
    }

    /// The packet at DS:SI that the functions with block numbers take
    fn disk_packet(&self) -> Option<DiskPacket> {
        const SIZE: u8 = 0x10;
        const SIZE_WITH_FLAT_ADDRESS: u8 = 0x18;
        let at = self.ds_si();
        let number = |offset: u32, bytes: u32| {
            let byte = |i| (self.mem_read(at + offset + i) as u64) << (8 * i);
            (0..bytes).map(byte).sum::<u64>()
        };
        let size = self.mem_read(at);
        if size < SIZE {
            return None;
        }
        let pointer = number(4, 4) as u32;
        let buffer = if pointer == !0 && size >= SIZE_WITH_FLAT_ADDRESS {
            DiskBuffer::Flat(u32::try_from(number(16, 8)).ok()?)
        } else {
            DiskBuffer::Segmented(pointer as u16, (pointer >> 16) as u16)
        };
        Some(DiskPacket {
            sectors: number(2, 2) as u16,
            lba: u32::try_from(number(8, 8)).ok()?,
            buffer,
        })
    }

    /// Finish a function that took a [`DiskPacket`]: status in AH, and in the
    /// packet how many sectors were transferred
    fn end_disk_packet(&mut self, status: u8, sectors: u16) -> u32 {
        if status == 0 {
            self.cpu.ax = self.cpu.ax & 0xFFFF_0000 | sectors as u32 & 0xFF;
        } else {
            log(LogCategory::Interrupts, LogLevel::Debug, || {
                format!("INT 13h: status {status:02X}h for a block address")
            });
            self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | (status as u32) << 8;
        }
        self.set_carry_flag(status != 0);
        51
    }

    /// INT 13h, AH=42h: Extended Read (LBA)
    fn int13h_extended_read(&mut self) -> u32 {
        let drive = self.cpu.dx as u8;
        let Some(packet) = self.disk_packet() else {
            return self.end_disk_packet(0x01, 0);
        };
        // The sectors of a CD-ROM have 2048 bytes.
        let sector_size = if drive >= 0xE0 { 2048 } else { 512 };
        let (sectors, memory) = (packet.sectors, &mut self.cpu.memory);
        let mut data = vec![0u8; sectors as usize * sector_size];
        let status = memory.disk_read_lba(drive, packet.lba, sectors, &mut data);
        if status == 0 {
            for (i, byte) in data.into_iter().enumerate() {
                match packet.buffer {
                    DiskBuffer::Flat(at) => self.mem_write(at.wrapping_add(i as u32), byte),
                    DiskBuffer::Segmented(offset, segment) => {
                        let offset = offset.wrapping_add(i as u16);
                        self.write_far_byte(segment, offset, byte)
                    }
                }
            }
        }
        self.end_disk_packet(status, sectors)
    }

    /// INT 13h, AH=43h: Extended Write (LBA)
    fn int13h_extended_write(&mut self) -> u32 {
        let drive = self.cpu.dx as u8;
        let Some(packet) = self.disk_packet() else {
            return self.end_disk_packet(0x01, 0);
        };
        let bytes = 0..packet.sectors as u32 * 512;
        let data: Vec<u8> = bytes
            .map(|i| match packet.buffer {
                DiskBuffer::Flat(at) => self.mem_read(at.wrapping_add(i)),
                DiskBuffer::Segmented(offset, segment) => {
                    self.read_far_byte(segment, offset.wrapping_add(i as u16))
                }
            })
            .collect();
        let (sectors, memory) = (packet.sectors, &mut self.cpu.memory);
        let status = memory.disk_write_lba(drive, packet.lba, sectors, &data);
        self.end_disk_packet(status, sectors)
    }

    /// INT 13h, AH=44h: Extended Verify (LBA). A sector that exists is good.
    fn int13h_extended_verify(&mut self) -> u32 {
        let drive = self.cpu.dx as u8;
        let Some(packet) = self.disk_packet() else {
            return self.end_disk_packet(0x01, 0);
        };
        let bus = &self.cpu.memory;
        let total = match drive {
            crate::cd_boot::CD_DRIVE => bus.cd_sectors().map(|sectors| sectors as u64),
            _ => bus.disk_image(drive).map(|image| image.size() / 512),
        };
        let end = packet.lba as u64 + packet.sectors as u64;
        let status = match total {
            None => 0x80,                       // Not ready
            Some(total) if end > total => 0x04, // Sector not found
            Some(_) => 0,
        };
        self.end_disk_packet(status, packet.sectors)
    }

    /// INT 13h, AH=48h: Get Extended Drive Parameters. These are of the drive
    /// itself: its real size, and the geometry without translation.
    fn int13h_get_extended_params(&mut self) -> u32 {
        use crate::cd_boot::CD_DRIVE;
        const SIZE: u16 = 0x1A;
        /// With a pointer to the table of [`Self::set_drive_table`]
        const SIZE_WITH_TABLE: u16 = 0x1E;
        const GEOMETRY_VALID: u16 = 2;
        const REMOVABLE: u16 = 4;

        // DS:SI = pointer to result buffer
        // DL = drive number
        let drive = self.cpu.dx as u8;
        let buffer = self.ds_si();
        let bus = &self.cpu.memory;
        let parameters = match (drive, bus.disk_image(drive)) {
            (CD_DRIVE, _) => {
                let sectors = bus.cd_sectors().ok_or(0x80); // Not ready
                sectors.map(|sectors| (REMOVABLE, [0; 3], sectors as u64, 2048))
            }
            (0x80.., Some(image)) => {
                let shape = crate::bus::ide_geometry(&*image);
                let geometry = [
                    shape.cylinders as u32,
                    shape.heads as u32,
                    shape.sectors as u32,
                ];
                Ok((GEOMETRY_VALID, geometry, shape.total as u64, 512))
            }
            (_, Some(image)) => {
                let (cylinders, sectors, heads) = crate::disk::disk_geometry(drive, &*image);
                let geometry = [cylinders as u32, heads as u32, sectors as u32];
                let total = geometry.iter().map(|&n| n as u64).product();
                Ok((GEOMETRY_VALID, geometry, total, 512))
            }
            _ => Err(0x01),
        };
        // Of the disks with an IDE drive
        let table = bus.hard_drive_index(drive);
        let table = table.filter(|_| bus.hardware().modern_bios);
        // The caller gives the size of its buffer in the first word
        let space = u16::from_le_bytes([self.mem_read(buffer), self.mem_read(buffer + 1)]);
        let parameters = parameters.and_then(|p| if space < SIZE { Err(0x01) } else { Ok(p) });
        match parameters {
            Ok((flags, geometry, total, bytes_per_sector)) => {
                let table = table.filter(|_| space >= SIZE_WITH_TABLE);
                let size = if table.is_some() {
                    SIZE_WITH_TABLE
                } else {
                    SIZE
                };
                let mut result = Vec::with_capacity(size as usize);
                result.extend(size.to_le_bytes());
                result.extend(flags.to_le_bytes());
                result.extend(geometry.iter().flat_map(|n| n.to_le_bytes()));
                result.extend(u64::to_le_bytes(total));
                result.extend(u16::to_le_bytes(bytes_per_sector));
                if let Some(index) = table {
                    let offset = DRIVE_TABLES + 16 * index as u16;
                    result.extend(offset.to_le_bytes());
                    result.extend(self.ebda_segment().to_le_bytes());
                }
                for (address, byte) in (buffer..).zip(result) {
                    self.mem_write(address, byte);
                }
                self.cpu.ax &= 0xFFFF_00FF; // Success
                self.set_carry_flag(false);
            }
            Err(status) => {
                self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | (status << 8);
                self.set_carry_flag(true);
            }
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
        let packet_addr = self.ds_si();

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

    /// INT 13h, AH=4Bh: how the PC started from the CD. AL=0 also ends the
    /// emulation of a disk, AL=1 does not.
    fn int13h_cd_boot(&mut self) -> u32 {
        let function = self.cpu.ax as u8;
        let packet = self.cpu.memory.cd_specification();
        let (Some(packet), 0..=1) = (packet, function) else {
            self.cpu.ax = (self.cpu.ax & 0x00FF) | (0x01 << 8); // Invalid function
            self.set_carry_flag(true);
            return 51;
        };
        if function == 0 {
            let renumbered = self.cpu.memory.has_cd_hard_disk();
            self.cpu.memory.end_cd_emulation();
            if renumbered {
                self.set_hard_disk_tables();
            }
        }
        for (i, byte) in (0..).zip(packet) {
            let offset = (self.cpu.si as u16).wrapping_add(i);
            self.write_far_byte(self.cpu.ds, offset, byte);
        }
        self.cpu.ax &= 0x00FF;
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
    pub(crate) fn set_carry_flag(&mut self, value: bool) {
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

        let hardware = *self.cpu.memory.hardware();
        if ah > 0x01 && !hardware.at_chips {
            return 51; // The BIOS of the XT returns with nothing changed.
        }

        match ah {
            0x00 => self.int1ah_read_system_clock(),
            0x01 => self.int1ah_set_system_clock(),
            0x02 => self.int1ah_read_real_time_clock(),
            0x03 => self.int1ah_set_real_time_clock(),
            0x04 => self.int1ah_read_date(),
            0x05 => self.int1ah_set_date(),
            0x06 => self.int1ah_set_alarm(),
            0x07 => self.int1ah_reset_alarm(),
            0xB1 => {
                self.pci_bios();
                51
            }
            _ => {
                // Unsupported function - log and do nothing
                self.log_stub_interrupt(
                    0x1A,
                    Some(ah),
                    "Time/Date Services (unsupported subfunction)",
                );
                self.set_carry_flag(true);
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

        let hardware = *self.cpu.memory.hardware();
        if !hardware.at_chips || ah == 0xE8 && !hardware.bios_extensions {
            self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | 0x8600;
            self.set_carry_flag(true);
            return 51;
        }

        match ah {
            0x24 => self.int15h_a20_gate_control(),
            0x41 => self.int15h_wait_on_external_event(),
            0x4F => self.int15h_keyboard_intercept(),
            // For the operating system: a device is opened, closed or ends its
            // program, SysReq, a device is busy or done
            0x80..=0x82 | 0x85 | 0x90 | 0x91 => {
                self.cpu.ax &= 0xFFFF_00FF;
                self.set_carry_flag(false);
                51
            }
            0x83 => self.int15h_event_wait(),
            0x84 => self.int15h_joystick(),
            0x53 if hardware.modern_bios => self.apm_bios(),
            0x86 => self.int15h_wait(),
            0x87 => self.int15h_extended_memory_block_move(),
            0x88 => self.int15h_get_extended_memory_size(),
            0xC0 => self.int15h_get_system_configuration(),
            0xC1 => self.int15h_get_extended_bios_data_area(),
            0xC2 if self.cpu.memory.kbc.has_aux() => self.mouse_bios(),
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
                self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | 0x8600;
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

    /// INT 15h, AH=84h - Joystick Support
    fn int15h_joystick(&mut self) -> u32 {
        let port = &self.cpu.memory.game_port;
        match self.cpu.dx as u16 {
            // Buttons, bits 4-7 as on the port
            0 => {
                let buttons = !port.buttons() << 4;
                self.cpu.ax = self.cpu.ax & 0xFFFF_FF00 | buttons as u32;
                self.set_carry_flag(false);
            }
            // Positions: the BIOS measures with timer 0, which counts down by
            // two, and divides by 16. 0 = no joystick
            1 => {
                let position = |axis| {
                    let ns = port.axis_time(axis).unwrap_or(0);
                    (ns * 1_193_182 * 2 / 16 / 1_000_000_000) as u32
                };
                let [ax, bx, cx, dx] = [0, 1, 2, 3].map(position);
                let cpu = &mut self.cpu;
                for (register, value) in [
                    (&mut cpu.ax, ax),
                    (&mut cpu.bx, bx),
                    (&mut cpu.cx, cx),
                    (&mut cpu.dx, dx),
                ] {
                    *register = *register & 0xFFFF_0000 | value;
                }
                self.set_carry_flag(false);
            }
            _ => {
                self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | 0x8600;
                self.set_carry_flag(true);
            }
        }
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
                self.cpu.ax &= 0x00FF; // AH = 0x00 (success)
                self.set_carry_flag(false);
                emu_core::logging::log(LogCategory::Interrupts, LogLevel::Debug, || {
                    "INT 15h AH=24h AL=00h: Disable A20 gate (acknowledged)".to_string()
                });
            }
            0x01 => {
                // Enable A20 gate
                self.cpu.memory.xms.set_a20_enabled(true);
                self.cpu.ax &= 0x00FF; // AH = 0x00 (success)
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
                // BX bit 0: with the keyboard controller, bit 1: with port 92h.
                // HIMEM.SYS chooses its A20 handler from this.
                let ways = 0x01 | (self.cpu.memory.hardware().port_92 as u32) << 1;
                self.cpu.bx = (self.cpu.bx & 0xFFFF_0000) | ways;
                self.cpu.ax &= 0x00FF; // AH = 0x00 (success)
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
                self.cpu.ax = (self.cpu.ax & 0x00FF) | 0x8600; // AH = 0x86 (function not supported)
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
        let extended_kb = self.cpu.memory.free_extended_kb();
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
        let extended_kb = self.cpu.memory.free_extended_kb();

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

    /// The memory map of INT 15h AX=E820h: start, length and type of each area
    fn memory_map(&self) -> Vec<(u64, u64, u32)> {
        const RAM: u32 = 1;
        const RESERVED: u32 = 2;
        const ACPI_TABLES: u32 = 3;
        const ACPI_NVS: u32 = 4;
        const ROM: u64 = 0xF_0000;
        let bus = &self.cpu.memory;
        let base = self.base_memory_kb() as u64 * 1024;
        let mut map = vec![(0, base, RAM)];
        if bus.hardware().modern_bios {
            map.push((base, 0xA_0000 - base, RESERVED));
            map.push((ROM, 0x1_0000, RESERVED));
        } else {
            map.push((0xA_0000, 0x6_0000, RESERVED));
        }
        let extended = bus.free_extended_kb() as u64 * 1024;
        if extended > 0 {
            map.push((0x10_0000, extended, RAM));
        }
        if bus.hardware().acpi {
            use crate::acpi::{NVS_SIZE, RESERVED_KB};
            let tables = 0x10_0000 + extended;
            let size = (RESERVED_KB * 1024 - NVS_SIZE) as u64;
            map.push((tables, size, ACPI_TABLES));
            map.push((tables + size, NVS_SIZE as u64, ACPI_NVS));
        }
        map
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

        const SMAP: u32 = 0x534D_4150;
        const ENTRY_SIZE: u32 = 20;
        // The call needs the 32-bit registers of a 386
        if !self.cpu.model().supports_80386_instructions()
            || self.cpu.dx != SMAP
            || self.cpu.cx < ENTRY_SIZE
        {
            self.cpu.ax = (self.cpu.ax & 0xFFFF_00FF) | 0x8600; // AH = 86h (not supported)
            self.set_carry_flag(true);
            return 51;
        }

        let entry_index = self.cpu.bx;
        let entries = self.memory_map();
        let Some(&(base, length, entry_type)) = entries.get(entry_index as usize) else {
            self.cpu.bx = 0;
            self.set_carry_flag(true);
            return 51;
        };
        let is_last = entry_index as usize + 1 == entries.len();

        // Write entry to ES:DI
        let buffer_addr = ((self.cpu.es as u32) << 4) + (self.cpu.di & 0xFFFF);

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

        self.cpu.ax = SMAP;
        self.cpu.cx = ENTRY_SIZE; // Bytes written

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
                entry_index, base, length, entry_type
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
        let now = self.cpu.memory.elapsed_ns();
        let interval = (self.cpu.cx as u64 & 0xFFFF) << 16 | self.cpu.dx as u64 & 0xFFFF;
        let end = *self.wait_until.get_or_insert(now + interval * 1000);
        if self.hle_from_stub && now < end {
            // Again, with interrupts on. Each round takes as long as the
            // devices and interrupts wait at most, or what is left: a
            // program that sleeps between its pictures would otherwise
            // come here hundreds of thousands of times a second.
            self.cpu.ip = self.cpu.ip.wrapping_sub(2);
            self.cpu.flags |= 0x0200;
            const ROUND_NS: u64 = 10_000;
            let cycles = (end - now).min(ROUND_NS) * self.cpu.memory.cpu_hz() / 1_000_000_000;
            return (cycles as u32).max(51);
        }
        self.wait_until = None;
        self.set_carry_flag(false);
        51
    }

    /// Where the extended BIOS data area is now. DOS moves it down to free the
    /// end of the conventional memory, and leaves the new place in 0040:000Eh.
    pub(crate) fn ebda_segment(&self) -> u16 {
        match self.read_word_linear(0x40E) {
            0 => EBDA_SEGMENT,
            segment => segment,
        }
    }

    /// INT 15h, AH=C1h - Get Extended BIOS Data Area Segment, in ES
    #[allow(dead_code)] // Called from handle_int15h
    fn int15h_get_extended_bios_data_area(&mut self) -> u32 {
        let has_area = self.cpu.memory.hardware().modern_bios;
        if has_area {
            self.cpu.es = self.ebda_segment();
            self.cpu.ax &= 0xFFFF_00FF;
        } else {
            self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | 0x8600; // Not supported
        }
        self.set_carry_flag(!has_area);
        51
    }

    /// INT 15h, AH=C2h - Pointing Device (PS/2 Mouse) Functions
    /// without such a mouse, see [`crate::bios_mouse`]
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
                if let Some(cycles) = self.wait_for_port(0x47C + index as u32, ready) {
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
                if let Some(cycles) = self.wait_for_port(0x47C + index as u32, ready) {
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

    /// Poll-with-timeout helper for INT 14h and INT 17h. Returns `Some(cycles)` when the
    /// call must be re-executed (still waiting) and `None` when the caller
    /// should finish, ready or timed out. Like the AT BIOS the wait runs
    /// with interrupts enabled; the timeout is the BDA byte at `seconds`
    /// (0x478 for printers, 0x47C for serial ports), in seconds (approximated with timer ticks). The inline fallback (no ROM
    /// stub) cannot wait and times out at once.
    fn wait_for_port(&mut self, seconds: u32, ready: bool) -> Option<u32> {
        // TODO: the inline fallback (no ROM stub) times out at once
        if ready || !self.hle_from_stub {
            self.port_deadline = None;
            return None;
        }
        let ticks =
            self.read_word_linear(0x46C) as u32 | (self.read_word_linear(0x46E) as u32) << 16;
        // Count tick changes rather than comparing against an absolute
        // deadline, so a wait across midnight (tick count reset) still ends
        let secs = self.mem_read(seconds).max(1) as u32;
        let (last, left) = *self.port_deadline.get_or_insert((ticks, secs * 18 + 1));
        let left = if ticks != last { left - 1 } else { left };
        if left == 0 {
            self.port_deadline = None;
            return None;
        }
        self.port_deadline = Some((ticks, left));
        self.cpu.ip = self.cpu.ip.wrapping_sub(2);
        self.cpu.flags |= 0x0200;
        Some(51)
    }

    /// Handle INT 17h - Printer Services
    #[allow(dead_code)] // Called dynamically based on interrupt number
    fn handle_int17h(&mut self) -> u32 {
        // Skip the INT 17h instruction (2 bytes: 0xCD 0x17)
        self.cpu.ip = self.cpu.ip.wrapping_add(2);

        const READY: u8 = CONTROL_NOT_INIT | CONTROL_SELECT_IN;
        const TIMEOUT: u8 = 0x01;
        let ah = (self.cpu.ax >> 8) as u8;
        let index = self.cpu.dx as u16;
        let base = if index < 3 {
            self.read_word_linear(0x408 + index as u32 * 2)
        } else {
            0
        };
        if base == 0 {
            // The BIOS leaves AH as it is when there is no such port
            return 51;
        }
        let mut timeout = 0;
        match ah {
            0x00 => {
                // Print AL, when the printer is not busy
                let ready = self.io_in(base + 1) & STATUS_NOT_BUSY != 0;
                if let Some(cycles) = self.wait_for_port(0x478 + index as u32, ready) {
                    return cycles;
                }
                if ready {
                    self.io_out(base, self.cpu.ax as u8);
                    self.io_out(base + 2, READY | CONTROL_STROBE);
                    self.io_out(base + 2, READY);
                } else {
                    timeout = TIMEOUT;
                }
            }
            0x01 => {
                // Initialize: a pulse on INIT
                self.io_out(base + 2, CONTROL_SELECT_IN);
                self.io_out(base + 2, READY);
            }
            0x02 => {}
            _ => {
                self.log_stub_interrupt(0x17, Some(ah), "Printer Services (unsupported)");
                return 51;
            }
        }
        // The status, with ACK and error as they are on the cable
        let status = self.io_in(base + 1) ^ (STATUS_NOT_ACK | STATUS_NOT_ERROR);
        let ah = (status & 0xF8) | timeout;
        self.cpu.ax = (self.cpu.ax & 0xFFFF_00FF) | (ah as u32) << 8;
        51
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
        // 0000:7C00 and jump to it with DL = drive. A CD can have another
        // place. Returns to the caller when nothing is bootable.
        let renumbered = self.cpu.memory.has_cd_hard_disk();
        let program = self.cpu.memory.bootstrap();
        if renumbered || self.cpu.memory.has_cd_hard_disk() {
            self.set_hard_disk_tables();
        }
        if let Some((drive, segment)) = program {
            self.cpu.dx = drive as u32;
            (self.cpu.cs, self.cpu.ip) = match segment {
                0x07C0 => (0x0000, 0x7C00),
                segment => (segment, 0),
            };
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
        self.vga_teletype(character, 0x07);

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

        // Without an operating system there is nobody who answers, and then the
        // registers stay as they are. For the checks of the network redirector
        // (1100h), Windows (1600h), DPMI (1687h) and XMS (4300h) that means "not
        // there". The BIOS must not claim otherwise: it has no code for programs
        // to call at the entry point of a DPMI host or an XMS driver.
        let function = ((self.cpu.ax >> 8) & 0xFF) as u8;
        self.log_stub_interrupt(0x2F, Some(function), "Multiplex Interrupt (no handler)");
        51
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
        log(LogCategory::Stubs, LogLevel::Info, || {
            let ah = ah.map_or(String::new(), |ah| format!(", AH={ah:02X}h"));
            let (cs, ip) = (self.cpu.cs, self.cpu.ip);
            format!("INT {int_num:02X}h{ah} is a stub ({description}) at {cs:04X}:{ip:04X}")
        });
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
    fn post_points_unused_vectors_at_iret() {
        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);
        cpu.bios_post();
        // Software probes unused vectors (Windows 95: INT 68h)
        for v in [0x22u8, 0x33, 0x60, 0x68, 0x80, 0xFF] {
            let (seg, off) = cpu.interrupt_vector(v);
            assert_eq!(
                (seg, off),
                (0xF000, crate::bios::IRET_INSTRUCTION),
                "INT {v:02X}h"
            );
        }
        assert_eq!(cpu.interrupt_vector(0x79), (0, 0));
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

    /// A virtual-8086 task that is about to run the BIOS service `stub`
    /// with its stack at `stack` (segment, offset) and ES = `es`. The first
    /// megabyte is mapped to itself, but for the page at `missing`. Page
    /// faults go to 0008:6000.
    fn v86_task_at_service(missing: u32, stub: u16, stack: (u32, u32), es: u32) -> PcCpu {
        let mut bus = PcBus::new();
        bus.load_bios(&crate::bios::bios_for(CpuModel::Intel80386));
        let mut cpu = PcCpu::with_model(bus, CpuModel::Intel80386);
        let entry = |frame: u32| (frame | 7).to_le_bytes();
        // Page directory at 1000h, page table at 2000h
        put(&mut cpu, 0x1000, &entry(0x2000));
        for page in (0..0x100).filter(|&page| page != missing >> 12) {
            put(&mut cpu, 0x2000 + page * 4, &entry(page << 12));
        }
        // GDT at 3000h: flat code and data, and a TSS at 5000h. The IDT at
        // 4000h has an interrupt gate for page faults to 0008:6000.
        put(&mut cpu, 0x3008, &[0xFF, 0xFF, 0, 0, 0, 0x9B, 0xCF, 0]);
        put(&mut cpu, 0x3010, &[0xFF, 0xFF, 0, 0, 0, 0x93, 0xCF, 0]);
        put(&mut cpu, 0x3018, &[0x67, 0, 0, 0x50, 0, 0x89, 0, 0]);
        put(&mut cpu, 0x4070, &[0, 0x60, 8, 0, 0, 0x8E, 0, 0]);
        put(&mut cpu, 0x5004, &[0, 0x80, 0, 0, 0x10, 0]);
        put(&mut cpu, 0x7000, &[0xFF, 0, 0, 0x30, 0, 0]);
        put(&mut cpu, 0x7008, &[0xFF, 0, 0, 0x40, 0, 0]);
        let program = [
            0x0F, 0x01, 0x16, 0x00, 0x70, // LGDT [7000h]
            0x0F, 0x01, 0x1E, 0x08, 0x70, // LIDT [7008h]
            0x0F, 0x22, 0xD8, // MOV CR3, EAX
            0x0F, 0x22, 0xC3, // MOV CR0, EBX
            0x0F, 0x00, 0xD9, // LTR CX
            0x66, 0xCF, // IRETD to the BIOS service
        ];
        put(&mut cpu, 0x7100, &program);
        (cpu.cpu.cs, cpu.cpu.ds, cpu.cpu.ip) = (0, 0, 0x7100);
        (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx) = (0x1000, 0x8000_0001, 0x18);
        let flags = 1 << 17 | 0x3002; // Virtual-8086 mode, IOPL 3
        let frame = [stub as u32, 0xF000, flags, stack.1, stack.0, es, 0, 0, 0];
        put(&mut cpu, 0x7200, &frame.map(u32::to_le_bytes).concat());
        (cpu.cpu.ss, cpu.cpu.sp) = (0, 0x7200);
        for _ in 0..6 {
            cpu.step();
        }
        assert!(cpu.cpu.in_v86_mode());
        cpu
    }

    fn put(cpu: &mut PcCpu, address: u32, bytes: &[u8]) {
        for (address, &byte) in (address..).zip(bytes) {
            cpu.cpu.memory.write(address, byte);
        }
    }

    /// The double word at `at` above the stack pointer
    fn stacked(cpu: &PcCpu, at: u32) -> u32 {
        u32::from_le_bytes([0, 1, 2, 3].map(|i| cpu.cpu.memory.read(cpu.cpu.sp + at + i)))
    }

    /// Page fault handler: the address to EBP, and back to the task
    const RETRY: [u8; 7] = [
        0x0F, 0x20, 0xD5, // MOV EBP, CR2
        0x83, 0xC4, 0x04, // ADD ESP, 4
        0xCF, // IRETD
    ];

    /// Windows gives each DOS window its own copy of some pages of DOS, by
    /// taking them away when it changes window. The stack of DOS is in one.
    /// A service that found its stack gone returned to FFFF:FFFF, or after
    /// the page fault ran on in the wrong segment: a copy of many files in a
    /// DOS window stopped at some file.
    #[test]
    fn a_service_faults_when_its_stack_is_not_present() {
        const STACK: u32 = 0x2_0000;
        let stub = crate::bios::service_stub(0x1A);
        let mut cpu = v86_task_at_service(STACK, stub, (STACK >> 4, 0x100), 0);
        // The task has done INT 1Ah to read the clock; its frame is on the
        // page (the system stored it there through another address)
        put(
            &mut cpu,
            STACK + 0x100,
            &[0x34, 0x12, 0x00, 0x30, 0x02, 0x02],
        );
        let registers = (0, 1, 2, 3);
        (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx, cpu.cpu.dx) = registers;
        cpu.step();
        assert_eq!((cpu.cpu.cs, cpu.cpu.ip), (8, 0x6000));
        assert_eq!((cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx, cpu.cpu.dx), registers);
        assert_eq!(stacked(&cpu, 0) & 5, 4); // Not present, user
        assert_eq!(stacked(&cpu, 4), stub as u32);
        assert_eq!(stacked(&cpu, 8), 0xF000);
        assert_eq!(stacked(&cpu, 16), 0x100);

        // The handler maps the page and the service runs again
        put(
            &mut cpu,
            0x2000 + (STACK >> 12) * 4,
            &(STACK | 7).to_le_bytes(),
        );
        put(&mut cpu, 0x6000, &RETRY);
        for _ in 0..5 {
            cpu.step();
        }
        assert_eq!(cpu.cpu.bp & !0xFFF, STACK);
        assert_eq!((cpu.cpu.cs, cpu.cpu.ip), (0x3000, 0x1234));
        assert_eq!(cpu.cpu.sp as u16, 0x106);
    }

    /// Systems like Windows NT give a virtual-8086 task its memory when the
    /// task first uses it, also when a BIOS service does
    #[test]
    fn a_service_faults_on_a_page_that_is_not_present() {
        const BUFFER: u32 = 0x2_0000;
        // A virtual-8086 task asks for the memory map (INT 15h AX=E820h)
        let stub = crate::bios::service_stub(0x15);
        let mut cpu = v86_task_at_service(BUFFER, stub, (0, 0x7C00), BUFFER >> 4);
        let registers = (0xE820, 0, 20, 0x534D_4150);
        (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx, cpu.cpu.dx) = registers;
        cpu.cpu.di = 0;
        cpu.step();
        assert_eq!((cpu.cpu.cs, cpu.cpu.ip), (8, 0x6000));
        assert_eq!((cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx, cpu.cpu.dx), registers);
        assert_eq!(stacked(&cpu, 0), 6); // Not present, write, user
        assert_eq!(stacked(&cpu, 4), stub as u32);
        assert_eq!(stacked(&cpu, 8), 0xF000);

        // The handler maps the page and the service runs again
        put(
            &mut cpu,
            0x2000 + (BUFFER >> 12) * 4,
            &(BUFFER | 7).to_le_bytes(),
        );
        put(&mut cpu, 0x6000, &RETRY);
        for _ in 0..4 {
            cpu.step();
        }
        assert_eq!(cpu.cpu.bp, BUFFER);
        assert_eq!(cpu.cpu.ax, 0x534D_4150);
        assert_eq!(cpu.cpu.memory.read(BUFFER + 10), 0x0A); // A0000h bytes
    }

    /// A monitor that traps the ports of the disk sees which sector the BIOS reads
    #[test]
    fn int13h_shows_the_sector_on_the_disk_ports() {
        use crate::bios_io::IoOp;
        let mut bus = PcBus::new();
        // 63 sectors and 16 heads; the only disk is the second one
        bus.mount_hard_drive(1, vec![0; 20 << 20]);
        let mut cpu = PcCpu::with_model(bus, CpuModel::Intel80386);
        cpu.cpu.ax = 0x0201;
        cpu.cpu.cx = 0x0203; // Cylinder 2, sector 3
        cpu.cpu.dx = 0x0580; // Head 5
        cpu.hle_from_stub = true;
        cpu.show_disk_ports();
        assert_eq!(cpu.pending_port_program, None);

        let registers = (cpu.cpu.ax, cpu.cpu.dx);
        (cpu.cpu.cs, cpu.cpu.ip, cpu.cpu.ax) = (0, 0x1000, 1);
        for (address, byte) in (0x1000..).zip([0x0F, 0x01, 0xF0]) {
            cpu.cpu.memory.write(address, byte); // LMSW AX: protected mode
        }
        cpu.step();
        assert!(cpu.cpu.in_protected_mode());
        (cpu.cpu.ax, cpu.cpu.dx) = registers;
        cpu.cpu.flags |= 1 << 17; // Virtual-8086 mode
        cpu.show_disk_ports();
        let lba = (2 * 16 + 5) * 63 + 2;
        let ports = [
            IoOp::Out8(0x1F3, lba as u8),
            IoOp::Out8(0x1F4, (lba >> 8) as u8),
            IoOp::Out8(0x1F5, 0),
            IoOp::Out8(0x1F6, 0xF0),
        ];
        assert_eq!(cpu.pending_port_program, Some(ports.to_vec()));
        // Not for a floppy
        cpu.pending_port_program = None;
        cpu.cpu.dx = 0;
        cpu.show_disk_ports();
        assert_eq!(cpu.pending_port_program, None);
    }

    #[test]
    fn int15h_tells_how_a20_is_switched() {
        for (machine, model, ways) in [
            (crate::MachineType::At, CpuModel::Intel80286, 0x01),
            (crate::MachineType::Intel420, CpuModel::Intel80486, 0x03),
        ] {
            let vga = crate::VideoAdapterType::Vga;
            let mut cpu = crate::PcSystem::with_machine(machine, model, 4096, vga).cpu;
            cpu.cpu.ax = 0x2403;
            cpu.int15h_a20_gate_control();
            assert_eq!((cpu.cpu.ax >> 8, cpu.cpu.bx & 0xFFFF), (0, ways));
        }
    }

    #[test]
    fn int13h_knows_the_cd() {
        let mut bus = PcBus::new();
        // A 1.44 MB floppy image on a CD of 1460 sectors
        let mut boot_sector = vec![0; 512];
        boot_sector[0] = 0xFA;
        boot_sector[510..].copy_from_slice(&[0x55, 0xAA]);
        let cd = crate::cd_boot::test_cd(2, 1, &boot_sector);
        let disc = emu_core::optical::Disc::from_image(Box::new(cd)).unwrap();
        bus.insert_disc(disc);
        bus.mount_floppy_b(vec![0; 1440 * 1024]);
        bus.set_boot_priority(crate::BootPriority::CdOnly);
        assert!(bus.bootstrap().is_some());

        let mut cpu = PcCpu::with_model(bus, CpuModel::Intel80386);
        let format = |cpu: &mut PcCpu, drive| {
            (cpu.cpu.ax, cpu.cpu.dx) = (0x0512, drive);
            cpu.int13h_format_track();
            (cpu.cpu.ax >> 8, cpu.cpu.flags & 1)
        };
        assert_eq!(format(&mut cpu, 0x00), (0x03, 1), "write protected");
        assert_eq!(format(&mut cpu, 0xE0), (0x03, 1));

        let parameters = |cpu: &mut PcCpu, space: u8| {
            (cpu.cpu.ax, cpu.cpu.dx) = (0x4800, 0xE0);
            (cpu.cpu.ds, cpu.cpu.si) = (0x100, 0x20);
            cpu.mem_write(0x1020, space);
            cpu.mem_write(0x1021, 0);
            cpu.int13h_get_extended_params();
            (cpu.cpu.ax >> 8, cpu.cpu.flags & 1)
        };
        assert_eq!(parameters(&mut cpu, 0x19), (0x01, 1), "too small");
        assert_eq!(parameters(&mut cpu, 0x1E), (0, 0));
        let result: Vec<u8> = (0x1020..0x103A).map(|a| cpu.mem_read(a)).collect();
        assert_eq!(result[..4], [0x1A, 0, 4, 0], "removable");
        assert_eq!(result[16..], [0xB4, 5, 0, 0, 0, 0, 0, 0, 0, 8]);

        cpu.cpu.memory.end_cd_emulation();
        assert_eq!(format(&mut cpu, 0x00), (0x80, 1), "the real drive is empty");
        cpu.cpu.memory.eject_disc();
        assert_eq!(parameters(&mut cpu, 0x1E), (0x80, 1), "no disc");
    }

    /// What the BIOS says about the disks while the first is on the CD, and after
    #[test]
    fn int13h_knows_the_hard_disk_on_the_cd() {
        let (machine, model) = (crate::MachineType::Pci486, CpuModel::Intel80486);
        let svga = crate::VideoAdapterType::Svga;
        let mut sys = crate::PcSystem::with_machine(machine, model, 8192, svga);
        let bus = sys.cpu.bus_mut();
        let disk = crate::cd_boot::test_hard_disk(&[0xFA, 0xF4]);
        let cd = crate::cd_boot::test_cd(4, 1, &disk);
        bus.insert_disc(emu_core::optical::Disc::from_iso(Box::new(cd)).unwrap());
        bus.mount_hard_drive(0, vec![0; 100 * 16 * 63 * 512]);
        bus.set_boot_priority(crate::BootPriority::CdOnly);
        let mut cpu = sys.cpu;
        cpu.bios_post();
        cpu.handle_int19h();
        assert_eq!(cpu.cpu.dx, 0x80);
        assert_eq!((cpu.cpu.cs, cpu.cpu.ip), (0, 0x7C00));

        // Last cylinder and sector, last head and number of disks
        let shape = |cpu: &mut PcCpu, drive| {
            (cpu.cpu.ax, cpu.cpu.dx) = (0x0800, drive);
            cpu.int13h_get_drive_params();
            (cpu.cpu.flags & 1 == 0).then_some((cpu.cpu.cx, cpu.cpu.dx))
        };
        // Sectors on the disk, and the drive byte of its table of ports
        let ports = |cpu: &mut PcCpu, drive| {
            (cpu.cpu.ax, cpu.cpu.dx) = (0x4800, drive);
            (cpu.cpu.ds, cpu.cpu.si) = (0x100, 0);
            cpu.mem_write(0x1000, 0x1E);
            cpu.mem_write(0x1001, 0);
            cpu.int13h_get_extended_params();
            let word = |at| cpu.read_word_linear(at) as u32;
            let table = (word(0x1000) == 0x1E).then(|| (word(0x101C) << 4) + word(0x101A));
            let sectors = word(0x1012) << 16 | word(0x1010);
            (sectors, table.map(|table| cpu.mem_read(table + 4)))
        };
        // Cylinders in the table that INT 41h or 46h points at
        let cylinders = |cpu: &PcCpu, vector: u32| {
            let word = |at| cpu.read_word_linear(at) as u32;
            word((word(vector * 4 + 2) << 4) + word(vector * 4))
        };
        assert_eq!(shape(&mut cpu, 0x80), Some((0x0911, 0x0302)));
        assert_eq!(shape(&mut cpu, 0x81), Some((0x633F, 0x0F02)));
        assert_eq!(ports(&mut cpu, 0x80), (680, None));
        assert_eq!(ports(&mut cpu, 0x81), (100_800, Some(0xE0)));
        assert_eq!([0x41, 0x46].map(|v| cylinders(&cpu, v)), [10, 100]);

        (cpu.cpu.ax, cpu.cpu.dx) = (0x4B00, 0x80);
        cpu.int13h_cd_boot();
        assert_eq!(cpu.cpu.flags & 1, 0);
        assert_eq!(cpu.mem_read(0x1002), 0x80, "the drive until now");
        cpu.cpu.ax = 0x4B01;
        cpu.int13h_cd_boot();
        assert_eq!(cpu.mem_read(0x1002), 0xE0, "no disk image");
        assert_eq!(shape(&mut cpu, 0x80), Some((0x633F, 0x0F01)));
        assert_eq!(shape(&mut cpu, 0x81), None);
        assert_eq!(ports(&mut cpu, 0x80), (100_800, Some(0xE0)));
        assert_eq!(cylinders(&cpu, 0x41), 100);

        // A new start of the computer begins with the real disks
        cpu.handle_int19h();
        assert_eq!(cpu.cpu.memory.hard_drive_count(), 2);
        cpu.bios_post();
        assert_eq!(cpu.mem_read(BDA_HARD_DRIVE_COUNT), 1);
        assert_eq!(cylinders(&cpu, 0x41), 100);
    }

    /// A monitor that traps the port of the floppy motor sees it before the BIOS
    /// writes to the disk
    #[test]
    fn int13h_turns_the_floppy_motor_on_first() {
        use crate::bios::{service_stub, MOTOR_ON_STUB};
        let mut bus = PcBus::new();
        let model = CpuModel::Intel80386;
        bus.load_bios(&crate::bios::bios_for(model));
        bus.mount_floppy_b(vec![0; 1_474_560]);
        let mut cpu = PcCpu::with_model(bus, model);
        (cpu.cpu.cs, cpu.cpu.ip, cpu.cpu.ax) = (0, 0x1000, 1);
        for (address, byte) in (0x1000..).zip([0x0F, 0x01, 0xF0]) {
            cpu.cpu.memory.write(address, byte); // LMSW AX: protected mode
        }
        cpu.step();
        cpu.cpu.flags |= 1 << 17; // Virtual-8086 mode
        (cpu.cpu.ss, cpu.cpu.sp, cpu.cpu.es) = (0x2000, 0x1000, 0x3000);
        cpu.cpu.memory.write(0x3_0000, 0x5A);
        (cpu.cpu.ax, cpu.cpu.bx) = (0x0301, 0);
        (cpu.cpu.cx, cpu.cpu.dx) = (0x0001, 0x0001); // Drive B:, first sector
        cpu.hle_from_stub = true;
        (cpu.cpu.cs, cpu.cpu.ip) = (0xF000, service_stub(0x13) as u32);
        let first = |cpu: &PcCpu| {
            let disk = cpu.cpu.memory.disk_image(1).unwrap();
            let mut sector = [0; 512];
            disk.read_at(0, &mut sector);
            sector[0]
        };

        cpu.handle_int13h();
        assert_eq!(cpu.cpu.ip, crate::bios_io::RUNNER_OFFSET as u32);
        assert_eq!(first(&cpu), 0);
        // The runner ends with IRET to the second stub, above its registers
        let program = [1, 0xF2, 0x03, 0x2D, 0];
        let start = 0x2_0000 + cpu.cpu.sp;
        let bytes = [0, 1, 2, 3, 4].map(|i| cpu.mem_read(start + i));
        assert_eq!(bytes, program);
        let frame = 0x2_0000 + 0x1000 - 6;
        assert_eq!(cpu.read_word_linear(frame), MOTOR_ON_STUB);
        assert_eq!(cpu.read_word_linear(frame + 2), 0xF000);

        (cpu.cpu.sp, cpu.cpu.ds) = (0x1000, 0);
        cpu.cpu.ip = MOTOR_ON_STUB as u32;
        cpu.handle_int13h();
        assert_eq!(cpu.cpu.flags & 1, 0);
        assert_eq!(first(&cpu), 0x5A);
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
        bus.mount_hard_drive(0, vec![0u8; 10 * 1024 * 1024]); // 10MB hard drive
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
        bus.mount_hard_drive(0, vec![0u8; 10 * 1024 * 1024]);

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

        // AH=08h (get drive params) for A: and for B:, which is empty
        for drive in 0..2 {
            cpu2.cpu.ip = 0x1000;
            cpu2.cpu.ax = 0x0800;
            cpu2.cpu.dx = drive;
            cpu2.step();
            assert_eq!(cpu2.cpu.flags & 1, 0, "drive {drive} exists");
            assert_eq!(cpu2.cpu.dx & 0xFF, 2, "number of floppy drives");
        }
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
    fn int13h_formats_and_verifies_a_floppy() {
        let mut bus = PcBus::new();
        bus.mount_floppy_a(vec![0x11; 1_474_560]);
        let mut cpu = PcCpu::new(bus);
        // The parameter table: sectors are filled with F6h
        for (at, byte) in [
            (0x78, 0x00),
            (0x79, 0x05),
            (0x7A, 0),
            (0x7B, 0),
            (0x508, 0xF6),
        ] {
            cpu.mem_write(at, byte);
        }
        // Cylinder 3, head 1: sectors 1 to 18
        for n in 0..18 {
            for (i, byte) in (0..).zip([3, 1, n as u8 + 1, 2]) {
                cpu.mem_write(0x2000 + 4 * n + i, byte);
            }
        }
        let call = |cpu: &mut PcCpu, ax: u32, cx: u32, dx: u32| {
            (cpu.cpu.cs, cpu.cpu.ip) = (0, 0x1000);
            (cpu.cpu.es, cpu.cpu.bx) = (0x200, 0xABCD_0000);
            cpu.mem_write(0x1000, 0xCD);
            cpu.mem_write(0x1001, 0x13);
            (cpu.cpu.ax, cpu.cpu.cx, cpu.cpu.dx) = (0x1234_0000 | ax, cx, dx);
            cpu.step();
            assert_eq!(cpu.cpu.ax >> 16, 0x1234);
            assert_eq!(cpu.cpu.flags & 1 != 0, cpu.cpu.ax & 0xFF00 != 0);
            cpu.cpu.ax >> 8 & 0xFF
        };
        assert_eq!(call(&mut cpu, 0x0512, 0x0301, 0x0100), 0);
        let track = (3 * 2 + 1) * 18 * 512;
        let mut data = vec![0; 20 * 512];
        let disk = cpu.cpu.memory.disk_image(0).unwrap();
        assert!(disk.read_at(track as u64 - 512, &mut data));
        assert!(data[..512].iter().all(|&b| b == 0x11));
        assert!(data[512..19 * 512].iter().all(|&b| b == 0xF6));
        assert!(data[19 * 512..].iter().all(|&b| b == 0x11));
        // The fields are for another cylinder; no disk in B:; a hard disk
        assert_eq!(call(&mut cpu, 0x0512, 0x0401, 0x0100), 0x20);
        assert_eq!(call(&mut cpu, 0x0512, 0x0301, 0x0101), 0x80);
        assert_eq!(call(&mut cpu, 0x0512, 0x0301, 0x0180), 0x01);

        assert_eq!(call(&mut cpu, 0x0412, 0x0301, 0x0100), 0);
        assert_eq!(call(&mut cpu, 0x0401, 0x0013, 0x0000), 0x04, "sector 19");
        assert_eq!(call(&mut cpu, 0x0100, 0, 0), 0x04, "the last status");
        assert_eq!(call(&mut cpu, 0x0401, 0x0001, 0x0001), 0x80);
        assert_eq!(call(&mut cpu, 0x0C00, 0x0001, 0x0000), 0x01);
    }

    #[test]
    fn int13h_hard_disk_commands() {
        let mut bus = PcBus::new();
        bus.mount_hard_drive(0, vec![0x5A; 20 * 1024 * 1024]);
        let mut cpu = PcCpu::new(bus);
        let call = |cpu: &mut PcCpu, ax: u32, cx: u32, dx: u32| {
            (cpu.cpu.cs, cpu.cpu.ip) = (0, 0x1000);
            (cpu.cpu.es, cpu.cpu.bx) = (0x2000, 0);
            cpu.mem_write(0x1000, 0xCD);
            cpu.mem_write(0x1001, 0x13);
            (cpu.cpu.ax, cpu.cpu.cx, cpu.cpu.dx) = (ax, cx, dx);
            cpu.step();
            assert_eq!(cpu.cpu.flags & 1 != 0, cpu.cpu.ax & 0xFF00 != 0);
            cpu.cpu.ax >> 8 & 0xFF
        };
        for function in [0x09, 0x0C, 0x0D, 0x10, 0x11, 0x14] {
            assert_eq!(call(&mut cpu, function << 8, 1, 0x80), 0, "{function:X}");
            assert_eq!(call(&mut cpu, function << 8, 1, 0x81), 1, "{function:X}");
        }
        assert_eq!(call(&mut cpu, 0x0C00, 0xFFC1, 0x80), 0x40);
        for (drive, is_there) in [(0x80, true), (0x81, false)] {
            (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.dx) = (0x4100, 0x55AA, drive);
            cpu.int13h_check_extensions();
            assert_eq!(cpu.cpu.flags & 1 == 0, is_there, "{drive:X}");
        }
        // AH=41h returns a version in AH, which is no status
        assert_eq!(call(&mut cpu, 0x0D00, 1, 0x80), 0);
        (cpu.cpu.cs, cpu.cpu.ip) = (0, 0x1000);
        (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.dx) = (0x4100, 0x55AA, 0x80);
        cpu.step();
        assert_ne!(cpu.cpu.ax >> 8 & 0xFF, 0);
        assert_eq!(call(&mut cpu, 0x0100, 0, 0x80), 0, "the last status");
        // 80h sectors fill a segment
        assert_eq!(call(&mut cpu, 0x0280, 1, 0x80), 0);
        assert_eq!([0x2_0000, 0x2_FFFF].map(|at| cpu.mem_read(at)), [0x5A; 2]);
        assert_eq!(call(&mut cpu, 0x0281, 1, 0x80), 1);
    }

    #[test]
    fn extended_int13h_ignores_the_upper_half_of_the_registers() {
        // INT 13h with a 32-bit program's leftovers above BX and SI
        let run = |ax: u32, packet: &[u8]| {
            let mut disk = vec![0; 20 * 1024 * 1024];
            disk[3 * 512..4 * 512].fill(0x5A);
            let mut bus = PcBus::new();
            bus.mount_hard_drive(0, disk);
            let mut cpu = PcCpu::new(bus);
            cpu.cpu.cs = 0;
            cpu.cpu.ip = 0x1000;
            cpu.cpu.ds = 0x0200;
            cpu.cpu.si = 0xFFFF_0100;
            cpu.cpu.bx = 0x0003_55AA;
            cpu.cpu.dx = 0x80;
            cpu.cpu.ax = ax;
            for (at, &byte) in (0x1000..).zip(&[0xCD, 0x13]) {
                cpu.cpu.memory.write(at, byte);
            }
            for (at, &byte) in (0x2100..).zip(packet) {
                cpu.cpu.memory.write(at, byte);
            }
            cpu.step();
            assert_eq!(cpu.cpu.flags & 1, 0, "AX={ax:04X}");
            cpu
        };
        // Sector 3 to 0000:3000
        let address = [0x10, 0, 1, 0, 0x00, 0x30, 0, 0, 3, 0, 0, 0, 0, 0, 0, 0];
        let cpu = run(0x4200, &address);
        assert_eq!(cpu.cpu.memory.read(0x3000), 0x5A);
        assert_eq!(cpu.cpu.memory.read(0x31FF), 0x5A);
        run(0x4100, &[]);
        run(0x4400, &address);
        run(0x4300, &address);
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
        // CH = last track, CL = 18 sectors (1.44MB format)
        cpu.cpu.ax = 0x1800; // AH=18h
        cpu.cpu.cx = 0x4F12; // CH=79, CL=18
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
        cpu.cpu.cx = 0x4F12; // CH=79, CL=18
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
        bus.mount_hard_drive(0, vec![0u8; 10 * 1024 * 1024]);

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
        cpu.cpu.cx = 0x4F12; // CH=79, CL=18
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
        bus.mount_hard_drive(0, vec![0u8; 10 * 1024 * 1024]);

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

        // Two floppy drives (bit 0, bits 6-7 = 01), also without a disk
        // CGA 80x25 (bits 4-5 = 10)
        let equipment = cpu.cpu.ax;
        assert_eq!(equipment & 0xC1, 0x41);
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

        // A disk does not change the number of drives
        let equipment = cpu.cpu.ax;
        assert_eq!(equipment & 0xC1, 0x41);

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

    /// Bits 2-3 are the memory on the system board of a PC/XT. On an AT,
    /// bit 2 says that there is a PS/2 mouse.
    #[test]
    fn int11h_reports_no_ps2_mouse_on_an_at() {
        for (model, bits) in [
            (CpuModel::Intel8088, 0b11),
            (CpuModel::Intel80286, 0b00),
            (CpuModel::Intel80486DX2, 0b00),
        ] {
            let mut cpu = PcCpu::with_model(PcBus::new(), model);
            cpu.cpu.cs = 0x0000;
            cpu.cpu.ip = 0x1000;
            cpu.cpu.memory.write(0x1000, 0xCD); // INT 11h
            cpu.cpu.memory.write(0x1001, 0x11);
            cpu.step();
            assert_eq!((cpu.cpu.ax >> 2) & 0b11, bits, "{model:?}");
        }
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
        let bios = crate::bios::bios_for(CpuModel::Intel8086);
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

    /// Run one INT instruction in RAM
    fn run_int(cpu: &mut PcCpu, number: u8) {
        cpu.cpu.cs = 0;
        cpu.cpu.ip = 0x1000;
        cpu.cpu.memory.write(0x1000, 0xCD);
        cpu.cpu.memory.write(0x1001, number);
        cpu.step();
        assert_eq!(cpu.cpu.ip, 0x1002);
    }

    #[test]
    fn int2fh_finds_nothing_without_an_operating_system() {
        let mut cpu = PcCpu::new(PcBus::new());
        for function in [0x1100, 0x1600, 0x1687, 0x4300] {
            (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.di) = (function, 0x1234, 0x5678);
            run_int(&mut cpu, 0x2F);
            let after = (cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.di);
            assert_eq!(after, (function, 0x1234, 0x5678));
        }
    }

    #[test]
    fn int15h_e820_gives_the_memory_map_to_32_bit_programs() {
        const SMAP: u32 = 0x534D_4150;
        let ask = |cpu: &mut PcCpu, entry, signature, size| {
            cpu.cpu.ax = 0xE820;
            cpu.cpu.bx = entry;
            cpu.cpu.cx = size;
            cpu.cpu.dx = signature;
            cpu.cpu.es = 0;
            cpu.cpu.di = 0x2000;
            run_int(cpu, 0x15);
            !cpu.get_carry_flag()
        };
        let mut cpu = PcCpu::with_model(PcBus::new(), CpuModel::Intel80386);
        let (mut entry, mut kinds) = (0, vec![]);
        loop {
            assert!(ask(&mut cpu, entry, SMAP, 20));
            assert_eq!((cpu.cpu.ax, cpu.cpu.cx), (SMAP, 20));
            kinds.push(cpu.cpu.memory.read(0x2010));
            entry = cpu.cpu.bx;
            if entry == 0 {
                break;
            }
        }
        assert!(kinds.starts_with(&[1, 2]), "{kinds:?}");
        // Wrong signature, too small a buffer, and a CPU without 32-bit registers
        assert!(!ask(&mut cpu, 0, 0x4150, 20));
        assert_eq!(cpu.cpu.ax, 0x8620);
        assert!(!ask(&mut cpu, 0, SMAP, 19));
        let mut old = PcCpu::with_model(PcBus::new(), CpuModel::Intel80286);
        assert!(!ask(&mut old, 0, SMAP, 20));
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

    /// Type keys into the host queue and collect what INT 16h AH=10h returns
    fn typed_keystrokes(cpu: &mut PcCpu, keys: &[(u8, bool)]) -> Vec<u16> {
        for &(code, pressed) in keys {
            if pressed {
                cpu.cpu.memory.keyboard.key_press(code);
            } else {
                cpu.cpu.memory.keyboard.key_release(code);
            }
        }
        let mut out = Vec::new();
        while let Some(k) = cpu.int16h_next_keystroke(true) {
            cpu.kb_buffer_pop();
            out.push(k);
        }
        out
    }

    #[test]
    fn test_keyboard_shift_modifier() {
        use crate::keyboard::*;

        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);
        cpu.init_bda();

        let keys = typed_keystrokes(
            &mut cpu,
            &[
                (SCANCODE_A, true),
                (SCANCODE_A, false),
                (SCANCODE_LEFT_SHIFT, true),
                (SCANCODE_A, true),
                (SCANCODE_A, false),
                (SCANCODE_1, true),
                (SCANCODE_1, false),
                (SCANCODE_LEFT_SHIFT, false),
                (SCANCODE_1, true),
            ],
        );
        assert_eq!(keys, [0x1E61, 0x1E41, 0x0221, 0x0231]);
        assert_eq!(cpu.mem_read(0x417) & 0x03, 0, "Shift must be released");
    }

    #[test]
    fn test_keyboard_shift_symbols() {
        use crate::keyboard::*;

        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);
        cpu.init_bda();

        let codes = [
            SCANCODE_1,
            SCANCODE_2,
            SCANCODE_3,
            SCANCODE_4,
            SCANCODE_5,
            SCANCODE_6,
            SCANCODE_7,
            SCANCODE_8,
            SCANCODE_9,
            SCANCODE_0,
            SCANCODE_MINUS,
            SCANCODE_EQUALS,
            SCANCODE_SEMICOLON,
            SCANCODE_APOSTROPHE,
            SCANCODE_COMMA,
            SCANCODE_PERIOD,
            SCANCODE_SLASH,
            SCANCODE_BACKTICK,
        ];
        let mut seq = vec![(SCANCODE_LEFT_SHIFT, true)];
        for &c in &codes {
            seq.push((c, true));
            seq.push((c, false));
        }
        // The type-ahead buffer holds 15 keystrokes: read it in two halves
        let mut keys = typed_keystrokes(&mut cpu, &seq[..19]);
        keys.extend(typed_keystrokes(&mut cpu, &seq[19..]));
        let chars: Vec<u8> = keys.iter().map(|k| *k as u8).collect();
        assert_eq!(chars, b"!@#$%^&*()_+:\"<>?~");
    }

    #[test]
    fn test_keyboard_int16h_store_and_extended_keys() {
        use crate::keyboard::*;

        let bus = PcBus::new();
        let mut cpu = PcCpu::new(bus);
        cpu.init_bda();

        // INT 16h AH=05h stores keystrokes, as KEYB does for national characters
        assert!(cpu.kb_buffer_push(0x1A86)); // a-ring on the Swedish [ key
                                             // Right Alt is Alt for the BIOS (national AltGr is KEYB's business)
        cpu.cpu.memory.keyboard.key_press(SCANCODE_RIGHT_ALT);
        cpu.cpu.memory.keyboard.key_press(SCANCODE_2);
        assert_eq!(cpu.int16h_next_keystroke(false), Some(0x1A86));
        cpu.kb_buffer_pop();
        assert_eq!(cpu.int16h_next_keystroke(false), Some(0x7900));
        cpu.kb_buffer_pop();
        assert_eq!(cpu.mem_read(0x417) & 0x08, 0x08);
        assert_eq!(cpu.mem_read(0x496) & 0x08, 0x08, "Right Alt flag");
        // F11 is invisible to AH=00h/01h and visible to AH=10h/11h
        cpu.cpu.memory.keyboard.key_release(SCANCODE_RIGHT_ALT);
        cpu.cpu.memory.keyboard.push(0x57);
        cpu.cpu.memory.keyboard.push(0x1E);
        assert_eq!(cpu.int16h_next_keystroke(false), Some(0x1E61));
        // Fill the buffer: 15 keystrokes fit in the 16-entry ring
        cpu.kb_buffer_pop();
        for i in 0..15 {
            assert!(cpu.kb_buffer_push(0x1E61 + i), "slot {}", i);
        }
        assert!(!cpu.kb_buffer_push(0x1E61));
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
        bus.load_bios(&crate::bios::bios_for(CpuModel::Intel8086));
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
    fn int_41h_points_at_the_hard_disk_parameters() {
        let mut bus = PcBus::new();
        bus.mount_hard_drive(0, vec![0; 1008 * 512 * 100]);
        let mut cpu = PcCpu::with_model(bus, CpuModel::Intel80386);
        cpu.bios_post();
        let table = cpu.read_word_linear(0x41 * 4) as u32
            + ((cpu.read_word_linear(0x41 * 4 + 2) as u32) << 4);
        assert_eq!(cpu.read_word_linear(table), 100);
        assert_eq!(cpu.mem_read(table + 2), 16);
        assert_eq!(cpu.mem_read(table + 14), 63);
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

    #[test]
    fn joystick_services() {
        use crate::Joystick;
        let mut sys = crate::PcSystem::new();
        let right = Joystick {
            x: 1.0,
            y: 0.0,
            buttons: [true, false, true, true],
        };
        let up = Joystick {
            x: 0.0,
            y: -1.0,
            buttons: [false, true, false, false],
        };
        sys.set_joystick(0, Some(right));
        assert_eq!(sys.cpu.bus_mut().io_read(0x201), 0x20);
        sys.set_joystick(1, Some(up));
        let cpu = &mut sys.cpu;
        cpu.cpu.dx = 0;
        cpu.int15h_joystick();
        assert_eq!(cpu.cpu.ax & 0xFF, 0x60);
        cpu.cpu.dx = 1;
        cpu.int15h_joystick();
        let regs = [cpu.cpu.ax, cpu.cpu.bx, cpu.cpu.cx, cpu.cpu.dx];
        assert_eq!(regs.map(|r| r as u16), [167, 85, 85, 3]);
    }

    #[test]
    fn game_port_measures_time() {
        let mut sys = crate::PcSystem::new();
        sys.set_joystick(0, Some(Default::default()));
        let bus = sys.cpu.bus_mut();
        bus.io_write(0x201, 0);
        assert_eq!(bus.io_read(0x201), 0xFF);
        bus.tick(560, 1_000_000);
        assert_eq!(bus.io_read(0x201), 0xFF);
        bus.tick(30, 1_000_000);
        assert_eq!(bus.io_read(0x201), 0xFC);
    }
}

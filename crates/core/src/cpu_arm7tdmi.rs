//! ARM7TDMI CPU core implementation
//!
//! The ARM7TDMI is a 32-bit RISC processor used in the Game Boy Advance.
//! It supports two instruction sets:
//! - **ARM** (32-bit): Full instruction set, all features
//! - **Thumb** (16-bit): Compact subset, higher code density
//!
//! ## Architecture Overview
//!
//! - 16 general-purpose 32-bit registers (R0-R15)
//!   - R13: Stack Pointer (SP) by convention
//!   - R14: Link Register (LR) - stores return address
//!   - R15: Program Counter (PC)
//! - Current Program Status Register (CPSR)
//! - Saved Program Status Registers (SPSR) per privileged mode
//! - 7 processor modes with banked registers
//! - 3-stage pipeline (Fetch → Decode → Execute)
//!
//! ## Processor Modes
//!
//! | Mode       | CPSR[4:0] | Description                   |
//! |------------|-----------|-------------------------------|
//! | User       | 0x10      | Normal execution              |
//! | FIQ        | 0x11      | Fast interrupt                |
//! | IRQ        | 0x12      | Normal interrupt              |
//! | Supervisor | 0x13      | Software interrupt (SWI)      |
//! | Abort      | 0x17      | Memory fault                  |
//! | Undefined  | 0x1B      | Undefined instruction         |
//! | System     | 0x1F      | Privileged user mode          |
//!
//! ## CPSR Flags
//!
//! | Bit  | Flag | Description                            |
//! |------|------|----------------------------------------|
//! | 31   | N    | Negative / Less than                   |
//! | 30   | Z    | Zero                                   |
//! | 29   | C    | Carry / Borrow / Extend                |
//! | 28   | V    | Overflow                               |
//! | 7    | I    | IRQ disable                            |
//! | 6    | F    | FIQ disable                            |
//! | 5    | T    | Thumb state (0=ARM, 1=Thumb)           |
//! | 4:0  | M    | Processor mode                         |
//!
//! ## References
//!
//! - ARM7TDMI Technical Reference Manual (ARM DDI 0029G)
//! - ARM Architecture Reference Manual (ARM DDI 0100E)
//! - GBATEK (https://problemkaputt.de/gbatek.htm)

use crate::breakpoints::BreakpointManager;
use crate::data_watch::{impl_watched, Watched};
use crate::logging::{log, LogCategory, LogConfig, LogLevel};

// =============================================================================
// Data structures
// =============================================================================

/// Complete CPU state for save state serialization
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct CpuState {
    pub gpr: [u32; 16],
    pub cpsr: u32,
    pub fiq_r8_r12: [u32; 5],
    pub usr_r8_r12: [u32; 5],
    pub fiq_r13_r14: [u32; 2],
    pub irq_r13_r14: [u32; 2],
    pub svc_r13_r14: [u32; 2],
    pub abt_r13_r14: [u32; 2],
    pub und_r13_r14: [u32; 2],
    pub usr_r13_r14: [u32; 2],
    pub spsr_fiq: u32,
    pub spsr_irq: u32,
    pub spsr_svc: u32,
    pub spsr_abt: u32,
    pub spsr_und: u32,
    pub pipeline_flushed: bool,
    /// The fetched instructions, unless `pipeline_flushed`. Not in older states.
    #[serde(default)]
    pub pipeline: Option<[u32; 2]>,
    /// The memory has refused these fetches
    #[serde(default)]
    pub pipeline_aborts: [bool; 2],
    pub halted: bool,
    pub intr_wait_flags: u16,
    /// Where the wait goes on. Not in older states.
    #[serde(default)]
    pub intr_wait_pc: Option<u32>,
    pub cycles: u64,
}

// =============================================================================
// Constants
// =============================================================================

// CPSR flag bit positions
const FLAG_N: u32 = 1 << 31; // Negative
const FLAG_Z: u32 = 1 << 30; // Zero
const FLAG_C: u32 = 1 << 29; // Carry
const FLAG_V: u32 = 1 << 28; // Overflow
const FLAG_I: u32 = 1 << 7; // IRQ disable
const FLAG_F: u32 = 1 << 6; // FIQ disable
const FLAG_T: u32 = 1 << 5; // Thumb state
const FLAG_Q: u32 = 1 << 27; // Sticky overflow (ARMv5TE)

// Processor modes (CPSR bits 4:0)
const MODE_USER: u32 = 0x10;
const MODE_FIQ: u32 = 0x11;
const MODE_IRQ: u32 = 0x12;
const MODE_SUPERVISOR: u32 = 0x13;
const MODE_ABORT: u32 = 0x17;
const MODE_UNDEFINED: u32 = 0x1B;
const MODE_SYSTEM: u32 = 0x1F;
const MODE_MASK: u32 = 0x1F;

// Exception vector addresses
const VECTOR_RESET: u32 = 0x00000000;
const VECTOR_UNDEFINED: u32 = 0x00000004;
const VECTOR_SWI: u32 = 0x00000008;
const VECTOR_PREFETCH_ABORT: u32 = 0x0000000C;
const VECTOR_DATA_ABORT: u32 = 0x00000010;
const VECTOR_IRQ: u32 = 0x00000018;
const VECTOR_FIQ: u32 = 0x0000001C;

// ARM condition codes (bits 31:28 of instruction)
const COND_EQ: u32 = 0x0; // Z set
const COND_NE: u32 = 0x1; // Z clear
const COND_CS: u32 = 0x2; // C set (HS)
const COND_CC: u32 = 0x3; // C clear (LO)
const COND_MI: u32 = 0x4; // N set
const COND_PL: u32 = 0x5; // N clear
const COND_VS: u32 = 0x6; // V set
const COND_VC: u32 = 0x7; // V clear
const COND_HI: u32 = 0x8; // C set and Z clear
const COND_LS: u32 = 0x9; // C clear or Z set
const COND_GE: u32 = 0xA; // N == V
const COND_LT: u32 = 0xB; // N != V
const COND_GT: u32 = 0xC; // Z clear and N == V
const COND_LE: u32 = 0xD; // Z set or N != V
const COND_AL: u32 = 0xE; // Always

// =============================================================================
// Memory Interface
// =============================================================================

/// Purpose of a bus cycle, for [`MemoryArm7::wait_states`]
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Access {
    /// Instruction fetch right after the last one in memory (S cycle)
    Sequential,
    /// Instruction fetch after a branch, or after a store used the bus (N cycle)
    NonSequential,
    /// Load or store
    Data,
    /// Load or store of the word after the last one, by one instruction
    SequentialData,
}

/// Memory interface trait for the ARM7TDMI CPU
///
/// Systems using the ARM7TDMI must implement this trait to provide memory access.
/// The GBA memory map is implemented in the system crate, not here.
pub trait MemoryArm7 {
    /// Whether the CPU is an ARMv5TE, the ARM946E-S of the Nintendo DS,
    /// instead of an ARMv4T: BLX, CLZ, saturating arithmetic, DSP multiplies,
    /// LDRD/STRD, PLD, loads to PC that can switch to Thumb, and coprocessor
    /// transfers (MCR/MRC). Off for the GBA.
    const ARMV5: bool = false;

    /// MRC: read a coprocessor register. `None` makes the instruction
    /// undefined. Only asked on ARMv5.
    fn coprocessor_read(
        &mut self,
        _cp: u32,
        _op1: u32,
        _crn: u32,
        _crm: u32,
        _op2: u32,
    ) -> Option<u32> {
        None
    }

    /// MCR: write a coprocessor register. `false` makes the instruction
    /// undefined. Only asked on ARMv5.
    fn coprocessor_write(
        &mut self,
        _cp: u32,
        _op1: u32,
        _crn: u32,
        _crm: u32,
        _op2: u32,
        _val: u32,
    ) -> bool {
        false
    }

    /// Address of the exception vectors: 0, or $FFFF0000 for high vectors
    fn vector_base(&self) -> u32 {
        0
    }

    /// Read a byte from memory
    fn read_byte(&self, addr: u32) -> u8;

    /// Read a halfword (16-bit) from memory. The lowest bit of the address is
    /// what the program gave; most memory ignores it.
    fn read_halfword(&self, addr: u32) -> u16;

    /// Read a word (32-bit) from memory, like a halfword with two lowest bits
    fn read_word(&self, addr: u32) -> u32;

    /// Read an instruction in Thumb state
    #[inline]
    fn fetch_halfword(&mut self, addr: u32) -> u16 {
        self.read_halfword(addr)
    }

    /// Read an instruction in ARM state
    #[inline]
    fn fetch_word(&mut self, addr: u32) -> u32 {
        self.read_word(addr)
    }

    /// Write a byte to memory
    fn write_byte(&mut self, addr: u32, val: u8);

    /// Write a halfword (16-bit) to memory
    fn write_halfword(&mut self, addr: u32, val: u16);

    /// Write a word (32-bit) to memory
    fn write_word(&mut self, addr: u32, val: u32);

    /// The memory can refuse an access, see [`Self::take_abort`]
    const ABORTS: bool = false;

    /// Whether the memory has refused an access (the ABORT input) since the last
    /// call. Only asked with [`Self::ABORTS`]. What a refused read returns does
    /// not matter, and a refused write must not change anything.
    fn take_abort(&mut self) -> bool {
        false
    }

    /// Whether the program has changed something since the last call that can request an
    /// interrupt or a halt, such as an I/O register. See [`Arm7Tdmi::run_until`].
    fn take_changed(&mut self) -> bool {
        true
    }

    /// Whether a fast interrupt (the FIQ input) is requested
    fn fiq_pending(&self) -> bool {
        false
    }

    /// Check if an IRQ is pending (active and not masked by hardware)
    fn irq_pending(&self) -> bool {
        false
    }

    /// Check if IE & IF match (for HALT wakeup, independent of IME/CPSR I flag)
    /// On real hardware, HALT exits when (IE & IF) != 0 regardless of IME.
    fn halt_irq_pending(&self) -> bool {
        self.irq_pending()
    }

    /// Called before the CPU enters an IRQ exception.
    ///
    /// On the GBA, the real BIOS IRQ handler acknowledges IF and updates
    /// BIOS IF at 0x03007FF8 before calling the game's ISR. Since we use
    /// an HLE BIOS stub, this method allows the memory bus to perform
    /// those critical bookkeeping steps.
    fn pre_irq_acknowledge(&mut self) {}

    /// Carry out a software interrupt (SWI) without the system's own code, for
    /// systems whose BIOS is emulated. Returns false to let it go to the
    /// exception vector.
    fn software_interrupt(_cpu: &mut Arm7Tdmi<Self>, _number: u32) -> bool
    where
        Self: Sized,
    {
        false
    }

    /// Whether one of the interrupts given to [`Arm7Tdmi::wait_for_interrupts`]
    /// has been handled, so that the wait is over. Forgets those interrupts.
    fn take_awaited_interrupts(&mut self, _flags: u16) -> bool {
        true
    }

    /// Check if the bus has requested a CPU halt (e.g., via HALTCNT register).
    /// Returns true once and clears the request.
    fn take_halt_request(&mut self) -> bool {
        false
    }

    /// Cycles that the CPU waits for an access of `size` bytes that starts at
    /// cycle `now`.
    /// Called for every bus cycle, instructions in the order they enter the
    /// pipeline. An access without wait states takes one cycle.
    #[inline]
    fn wait_states(&mut self, _addr: u32, _size: u32, _access: Access, _now: u64) -> u32 {
        0
    }

    /// An instruction reads or writes `size` bytes of data at `addr`, the address that the
    /// program uses. The access itself is a call of its own. Only for
    /// breakpoints: see [`crate::data_watch`].
    #[inline(always)]
    fn on_access(&self, _addr: u32, _size: u32, _is_write: bool) {}
}

impl<M: MemoryArm7> MemoryArm7 for Watched<'_, M> {
    const ARMV5: bool = M::ARMV5;
    const ABORTS: bool = M::ABORTS;

    fn coprocessor_read(&mut self, cp: u32, op1: u32, crn: u32, crm: u32, op2: u32) -> Option<u32> {
        self.memory.coprocessor_read(cp, op1, crn, crm, op2)
    }

    fn coprocessor_write(
        &mut self,
        cp: u32,
        op1: u32,
        crn: u32,
        crm: u32,
        op2: u32,
        val: u32,
    ) -> bool {
        self.memory.coprocessor_write(cp, op1, crn, crm, op2, val)
    }

    fn vector_base(&self) -> u32 {
        self.memory.vector_base()
    }

    fn read_byte(&self, addr: u32) -> u8 {
        self.memory.read_byte(addr)
    }

    fn read_halfword(&self, addr: u32) -> u16 {
        self.memory.read_halfword(addr)
    }

    fn read_word(&self, addr: u32) -> u32 {
        self.memory.read_word(addr)
    }

    fn fetch_halfword(&mut self, addr: u32) -> u16 {
        self.memory.fetch_halfword(addr)
    }

    fn fetch_word(&mut self, addr: u32) -> u32 {
        self.memory.fetch_word(addr)
    }

    fn write_byte(&mut self, addr: u32, val: u8) {
        self.memory.write_byte(addr, val);
    }

    fn write_halfword(&mut self, addr: u32, val: u16) {
        self.memory.write_halfword(addr, val);
    }

    fn write_word(&mut self, addr: u32, val: u32) {
        self.memory.write_word(addr, val);
    }

    fn take_abort(&mut self) -> bool {
        self.memory.take_abort()
    }

    fn fiq_pending(&self) -> bool {
        self.memory.fiq_pending()
    }

    fn irq_pending(&self) -> bool {
        self.memory.irq_pending()
    }

    fn halt_irq_pending(&self) -> bool {
        self.memory.halt_irq_pending()
    }

    fn pre_irq_acknowledge(&mut self) {
        self.memory.pre_irq_acknowledge();
    }

    // `software_interrupt` needs the CPU with its own memory, so
    // [`Arm7Tdmi::step_watched`] does not come here with one.

    fn take_awaited_interrupts(&mut self, flags: u16) -> bool {
        self.memory.take_awaited_interrupts(flags)
    }

    fn take_halt_request(&mut self) -> bool {
        self.memory.take_halt_request()
    }

    fn wait_states(&mut self, addr: u32, size: u32, access: Access, now: u64) -> u32 {
        self.memory.wait_states(addr, size, access, now)
    }

    fn on_access(&self, addr: u32, size: u32, is_write: bool) {
        self.compare(addr, size, u32::MAX, is_write);
    }
}

// =============================================================================
// CPU State
// =============================================================================

/// Internal cycles of a multiplication. The multiplier takes 8 bits per cycle
/// and stops when the rest are zeros, or ones if `signed`.
fn multiply_cycles(multiplier: u32, signed: bool) -> u64 {
    let rest = if signed && multiplier >> 31 != 0 {
        !multiplier
    } else {
        multiplier
    };
    match rest {
        0..=0xFF => 1,
        0x100..=0xFFFF => 2,
        0x1_0000..=0xFF_FFFF => 3,
        _ => 4,
    }
}

/// ARM7TDMI processor modes
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum ProcessorMode {
    User,
    Fiq,
    Irq,
    Supervisor,
    Abort,
    Undefined,
    System,
}

impl ProcessorMode {
    /// Convert mode bits (CPSR[4:0]) to ProcessorMode
    pub fn from_bits(bits: u32) -> Option<Self> {
        match bits & MODE_MASK {
            MODE_USER => Some(Self::User),
            MODE_FIQ => Some(Self::Fiq),
            MODE_IRQ => Some(Self::Irq),
            MODE_SUPERVISOR => Some(Self::Supervisor),
            MODE_ABORT => Some(Self::Abort),
            MODE_UNDEFINED => Some(Self::Undefined),
            MODE_SYSTEM => Some(Self::System),
            _ => None,
        }
    }

    /// Convert ProcessorMode to mode bits
    pub fn to_bits(self) -> u32 {
        match self {
            Self::User => MODE_USER,
            Self::Fiq => MODE_FIQ,
            Self::Irq => MODE_IRQ,
            Self::Supervisor => MODE_SUPERVISOR,
            Self::Abort => MODE_ABORT,
            Self::Undefined => MODE_UNDEFINED,
            Self::System => MODE_SYSTEM,
        }
    }
}

/// ARM7TDMI CPU state and execution engine
///
/// Generic over the memory interface `M`, following the same pattern as
/// other CPU cores in this project (Cpu6502, CpuZ80, CpuMips).
#[derive(Debug)]
pub struct Arm7Tdmi<M: MemoryArm7> {
    // ---- General-purpose registers ----
    /// Registers R0-R15 for current mode
    /// R13 = SP, R14 = LR, R15 = PC
    pub gpr: [u32; 16],

    // ---- Banked registers ----
    // FIQ mode has banked R8-R14 + SPSR
    /// FIQ banked R8-R12
    fiq_r8_r12: [u32; 5],
    /// User/System R8-R12 (saved when switching to FIQ)
    usr_r8_r12: [u32; 5],
    /// FIQ banked R13 (SP) and R14 (LR)
    fiq_r13_r14: [u32; 2],
    /// IRQ banked R13 (SP) and R14 (LR)
    irq_r13_r14: [u32; 2],
    /// Supervisor banked R13 (SP) and R14 (LR)
    svc_r13_r14: [u32; 2],
    /// Abort banked R13 (SP) and R14 (LR)
    abt_r13_r14: [u32; 2],
    /// Undefined banked R13 (SP) and R14 (LR)
    und_r13_r14: [u32; 2],
    /// User/System R13 (SP) and R14 (LR)
    usr_r13_r14: [u32; 2],

    // ---- Status registers ----
    /// Current Program Status Register
    pub cpsr: u32,
    /// Saved PSRs (one per exception mode)
    spsr_fiq: u32,
    spsr_irq: u32,
    spsr_svc: u32,
    spsr_abt: u32,
    spsr_und: u32,

    // ---- Pipeline state ----
    /// Whether the pipeline was flushed (branch, exception, etc.) and has to be
    /// filled before the next instruction
    pipeline_flushed: bool,
    /// The next two instructions. They are fetched before the current one is
    /// executed, so it is too late for that one to change them.
    pipeline: [u32; 2],
    /// The memory has refused these fetches
    pipeline_aborts: [bool; 2],
    /// Whether the last bus cycle was a store, so that the next instruction
    /// fetch is not a sequential one
    after_store: bool,

    // ---- CPU halt state ----
    /// Whether the CPU is halted (e.g., by SWI Halt/IntrWait/VBlankIntrWait).
    /// When halted, instruction execution is skipped until an IRQ fires.
    pub halted: bool,

    /// IntrWait interrupt mask — when non-zero, the CPU is waiting for specific
    /// interrupts (BIOS IF & mask != 0). The CPU stays halted until the
    /// requested interrupts fire, matching real BIOS IntrWait loop behavior.
    intr_wait_flags: u16,
    /// The instruction after the wait, to which the interrupt handler returns.
    /// `None` until the wait has begun.
    intr_wait_pc: Option<u32>,

    // ---- Cycle counting ----
    /// Total cycles executed
    pub cycles: u64,

    // ---- Memory interface ----
    /// Memory bus (owned, like other CPU cores in this project)
    pub memory: M,
}

impl_watched!(
    Arm7Tdmi<MemoryArm7>,
    M,
    memory,
    [
        gpr,
        fiq_r8_r12,
        usr_r8_r12,
        fiq_r13_r14,
        irq_r13_r14,
        svc_r13_r14,
        abt_r13_r14,
        und_r13_r14,
        usr_r13_r14,
        cpsr,
        spsr_fiq,
        spsr_irq,
        spsr_svc,
        spsr_abt,
        spsr_und,
        pipeline_flushed,
        pipeline,
        pipeline_aborts,
        after_store,
        halted,
        intr_wait_flags,
        intr_wait_pc,
        cycles,
    ]
);

/// Chooses between the functions that the compiler makes of a generic one for some numbers.
macro_rules! handlers {
    ($bits:expr, $function:ident: $($number:literal)+) => {
        match $bits {
            $($number => Self::$function::<$number>,)+
            _ => panic!("no function for these bits"),
        }
    };
}

/// Which of bits 27-20 and 7-4 of an ARM instruction tell what it does, and not with what.
/// None for the ones that are rare, or that only ARMv5 has.
const fn arm_kind(bits: u32) -> u32 {
    let is_compare_without_flags = bits >> 4 & 0x19 == 0x10;
    match bits >> 9 {
        0b000 | 0b001 if is_compare_without_flags => 0,
        0b000 if bits & 1 == 0 => 0xFF7,
        0b000 if bits & 8 == 0 => 0xFF9,
        0b001 | 0b010 => 0xFF0,
        0b011 if bits & 1 == 0 => 0xFF1,
        0b100 => 0xE00,
        0b101 => 0xF00,
        _ => 0,
    }
}

/// Which of the top 10 bits of a Thumb instruction tell what it does, and not with what
const fn thumb_kind(top: u32) -> u32 {
    match top >> 2 {
        0x40..=0x47 => 0x3FF,
        0x18..=0x1F | 0x50..=0x5F => 0x3F8,
        0xB0..=0xBF | 0xD0..=0xDF => 0x3FC,
        _ => 0x3E0,
    }
}

impl<M: MemoryArm7> Arm7Tdmi<M> {
    /// Create a new ARM7TDMI CPU in Supervisor mode (post-reset state).
    ///
    /// After reset:
    /// - PC = 0x00000000 (reset vector)
    /// - CPSR = Supervisor mode, ARM state, IRQ+FIQ disabled
    /// - All registers are undefined (we zero them)
    pub fn new(memory: M) -> Self {
        Self {
            gpr: [0; 16],
            fiq_r8_r12: [0; 5],
            usr_r8_r12: [0; 5],
            fiq_r13_r14: [0; 2],
            irq_r13_r14: [0; 2],
            svc_r13_r14: [0; 2],
            abt_r13_r14: [0; 2],
            und_r13_r14: [0; 2],
            usr_r13_r14: [0; 2],
            cpsr: MODE_SUPERVISOR | FLAG_I | FLAG_F, // Supervisor, ARM, IRQ+FIQ disabled
            spsr_fiq: 0,
            spsr_irq: 0,
            spsr_svc: 0,
            spsr_abt: 0,
            spsr_und: 0,
            pipeline_flushed: true,
            pipeline: [0; 2],
            pipeline_aborts: [false; 2],
            after_store: false,
            halted: false,
            intr_wait_flags: 0,
            intr_wait_pc: None,
            cycles: 0,
            memory,
        }
    }

    /// Reset the CPU to initial power-on state
    pub fn reset(&mut self) {
        self.gpr = [0; 16];
        self.fiq_r8_r12 = [0; 5];
        self.usr_r8_r12 = [0; 5];
        self.fiq_r13_r14 = [0; 2];
        self.irq_r13_r14 = [0; 2];
        self.svc_r13_r14 = [0; 2];
        self.abt_r13_r14 = [0; 2];
        self.und_r13_r14 = [0; 2];
        self.usr_r13_r14 = [0; 2];
        self.cpsr = MODE_SUPERVISOR | FLAG_I | FLAG_F;
        self.spsr_fiq = 0;
        self.spsr_irq = 0;
        self.spsr_svc = 0;
        self.spsr_abt = 0;
        self.spsr_und = 0;
        self.pipeline_flushed = true;
        self.halted = false;
        self.intr_wait_flags = 0;
        self.cycles = 0;
        // PC = reset vector
        self.gpr[15] = VECTOR_RESET;
    }

    // =========================================================================
    // Register access helpers
    // =========================================================================

    /// Get the current processor mode
    #[inline]
    pub fn current_mode(&self) -> ProcessorMode {
        ProcessorMode::from_bits(self.cpsr).unwrap_or(ProcessorMode::System)
    }

    /// Check if CPU is in Thumb state
    #[inline]
    pub fn is_thumb(&self) -> bool {
        self.cpsr & FLAG_T != 0
    }

    /// Get the current PC value.
    /// In ARM state, PC reads as current instruction + 8.
    /// In Thumb state, PC reads as current instruction + 4.
    /// But we track the actual address of the instruction being executed.
    #[inline]
    pub fn pc(&self) -> u32 {
        self.gpr[15]
    }

    /// Set a banked stack pointer for a given mode.
    /// This is used during initialization to set up SP values
    /// that the real BIOS would configure during boot.
    pub fn set_banked_sp(&mut self, mode: ProcessorMode, sp: u32) {
        match mode {
            ProcessorMode::Irq => self.irq_r13_r14[0] = sp,
            ProcessorMode::Supervisor => self.svc_r13_r14[0] = sp,
            ProcessorMode::Fiq => self.fiq_r13_r14[0] = sp,
            ProcessorMode::Abort => self.abt_r13_r14[0] = sp,
            ProcessorMode::Undefined => self.und_r13_r14[0] = sp,
            ProcessorMode::User | ProcessorMode::System => self.usr_r13_r14[0] = sp,
        }
    }

    // =========================================================================
    // Save state serialization helpers
    // =========================================================================

    /// Get all CPU state for serialization (all registers, flags, modes)
    pub fn get_state(&self) -> CpuState {
        CpuState {
            gpr: self.gpr,
            cpsr: self.cpsr,
            fiq_r8_r12: self.fiq_r8_r12,
            usr_r8_r12: self.usr_r8_r12,
            fiq_r13_r14: self.fiq_r13_r14,
            irq_r13_r14: self.irq_r13_r14,
            svc_r13_r14: self.svc_r13_r14,
            abt_r13_r14: self.abt_r13_r14,
            und_r13_r14: self.und_r13_r14,
            usr_r13_r14: self.usr_r13_r14,
            spsr_fiq: self.spsr_fiq,
            spsr_irq: self.spsr_irq,
            spsr_svc: self.spsr_svc,
            spsr_abt: self.spsr_abt,
            spsr_und: self.spsr_und,
            pipeline_flushed: self.pipeline_flushed,
            pipeline: Some(self.pipeline),
            pipeline_aborts: self.pipeline_aborts,
            halted: self.halted,
            intr_wait_flags: self.intr_wait_flags,
            intr_wait_pc: self.intr_wait_pc,
            cycles: self.cycles,
        }
    }

    /// Restore CPU state from serialization
    pub fn set_state(&mut self, state: &CpuState) {
        self.gpr = state.gpr;
        self.cpsr = state.cpsr;
        self.fiq_r8_r12 = state.fiq_r8_r12;
        self.usr_r8_r12 = state.usr_r8_r12;
        self.fiq_r13_r14 = state.fiq_r13_r14;
        self.irq_r13_r14 = state.irq_r13_r14;
        self.svc_r13_r14 = state.svc_r13_r14;
        self.abt_r13_r14 = state.abt_r13_r14;
        self.und_r13_r14 = state.und_r13_r14;
        self.usr_r13_r14 = state.usr_r13_r14;
        self.spsr_fiq = state.spsr_fiq;
        self.spsr_irq = state.spsr_irq;
        self.spsr_svc = state.spsr_svc;
        self.spsr_abt = state.spsr_abt;
        self.spsr_und = state.spsr_und;
        self.pipeline_flushed = state.pipeline_flushed || state.pipeline.is_none();
        self.pipeline = state.pipeline.unwrap_or_default();
        self.pipeline_aborts = state.pipeline_aborts;
        self.after_store = false;
        self.halted = state.halted;
        self.intr_wait_flags = state.intr_wait_flags;
        self.intr_wait_pc = state.intr_wait_pc;
        self.cycles = state.cycles;
    }

    /// Halt until one of the interrupts in `flags` has been handled, as told by
    /// [`MemoryArm7::take_awaited_interrupts`]
    pub fn wait_for_interrupts(&mut self, flags: u16) {
        self.cpsr &= !FLAG_I;
        self.intr_wait_flags = flags;
        self.intr_wait_pc = None;
        self.halted = true;
    }

    /// Set PC and flush the pipeline
    #[inline]
    pub fn set_pc(&mut self, addr: u32) {
        self.gpr[15] = addr;
        self.pipeline_flushed = true;
    }

    /// Jump to an address whose bit 0 chooses Thumb (1) or ARM (0)
    fn interwork(&mut self, addr: u32) {
        if addr & 1 != 0 {
            self.cpsr |= FLAG_T;
            self.set_pc(addr & !1);
        } else {
            self.cpsr &= !FLAG_T;
            self.set_pc(addr & !3);
        }
    }

    /// A value loaded into PC: ARMv5 switches state by bit 0, ARMv4 does not
    fn load_pc(&mut self, val: u32) {
        if M::ARMV5 {
            self.interwork(val);
        } else {
            self.set_pc(val & !3);
        }
    }

    // ---- Flag accessors ----

    #[inline]
    fn flag_n(&self) -> bool {
        self.cpsr & FLAG_N != 0
    }

    #[inline]
    fn flag_z(&self) -> bool {
        self.cpsr & FLAG_Z != 0
    }

    #[inline]
    fn flag_c(&self) -> bool {
        self.cpsr & FLAG_C != 0
    }

    #[inline]
    fn flag_v(&self) -> bool {
        self.cpsr & FLAG_V != 0
    }

    #[inline]
    fn set_flag(&mut self, flag: u32, val: bool) {
        self.cpsr = self.cpsr & !flag | if val { flag } else { 0 };
    }

    /// Set N and Z flags based on a 32-bit result
    #[inline]
    fn set_nz(&mut self, result: u32) {
        let zero = if result == 0 { FLAG_Z } else { 0 };
        self.cpsr = self.cpsr & !(FLAG_N | FLAG_Z) | result & FLAG_N | zero;
    }

    // ---- SPSR access ----

    /// Get the SPSR for the current mode
    fn get_spsr(&self) -> u32 {
        match self.current_mode() {
            ProcessorMode::Fiq => self.spsr_fiq,
            ProcessorMode::Irq => self.spsr_irq,
            ProcessorMode::Supervisor => self.spsr_svc,
            ProcessorMode::Abort => self.spsr_abt,
            ProcessorMode::Undefined => self.spsr_und,
            // User and System modes don't have SPSR
            _ => self.cpsr,
        }
    }

    /// Set the SPSR for the current mode
    fn set_spsr(&mut self, val: u32) {
        match self.current_mode() {
            ProcessorMode::Fiq => self.spsr_fiq = val,
            ProcessorMode::Irq => self.spsr_irq = val,
            ProcessorMode::Supervisor => self.spsr_svc = val,
            ProcessorMode::Abort => self.spsr_abt = val,
            ProcessorMode::Undefined => self.spsr_und = val,
            // User and System modes - writes to SPSR are ignored
            _ => {}
        }
    }

    // ---- Mode switching ----

    /// Switch processor mode, banking/restoring registers as needed.
    ///
    /// The ARM7TDMI has banked registers per mode:
    /// - FIQ: R8-R14 banked
    /// - IRQ/SVC/ABT/UND: R13-R14 banked
    /// - User/System: share registers
    fn switch_mode(&mut self, new_mode: ProcessorMode) {
        let old_mode = self.current_mode();
        if old_mode == new_mode {
            return;
        }

        // Save current R13/R14 to old mode bank
        match old_mode {
            ProcessorMode::User | ProcessorMode::System => {
                self.usr_r13_r14 = [self.gpr[13], self.gpr[14]];
            }
            ProcessorMode::Fiq => {
                self.fiq_r13_r14 = [self.gpr[13], self.gpr[14]];
                // Also save FIQ's R8-R12
                self.fiq_r8_r12.copy_from_slice(&self.gpr[8..13]);
            }
            ProcessorMode::Irq => {
                self.irq_r13_r14 = [self.gpr[13], self.gpr[14]];
            }
            ProcessorMode::Supervisor => {
                self.svc_r13_r14 = [self.gpr[13], self.gpr[14]];
            }
            ProcessorMode::Abort => {
                self.abt_r13_r14 = [self.gpr[13], self.gpr[14]];
            }
            ProcessorMode::Undefined => {
                self.und_r13_r14 = [self.gpr[13], self.gpr[14]];
            }
        }

        // If leaving FIQ, restore user R8-R12; if entering, save them
        if old_mode == ProcessorMode::Fiq && new_mode != ProcessorMode::Fiq {
            // Restore user R8-R12
            self.gpr[8..13].copy_from_slice(&self.usr_r8_r12);
        } else if old_mode != ProcessorMode::Fiq && new_mode == ProcessorMode::Fiq {
            // Save user R8-R12 and load FIQ R8-R12
            self.usr_r8_r12.copy_from_slice(&self.gpr[8..13]);
            self.gpr[8..13].copy_from_slice(&self.fiq_r8_r12);
        }

        // Load new mode's R13/R14
        match new_mode {
            ProcessorMode::User | ProcessorMode::System => {
                [self.gpr[13], self.gpr[14]] = self.usr_r13_r14;
            }
            ProcessorMode::Fiq => {
                [self.gpr[13], self.gpr[14]] = self.fiq_r13_r14;
            }
            ProcessorMode::Irq => {
                [self.gpr[13], self.gpr[14]] = self.irq_r13_r14;
            }
            ProcessorMode::Supervisor => {
                [self.gpr[13], self.gpr[14]] = self.svc_r13_r14;
            }
            ProcessorMode::Abort => {
                [self.gpr[13], self.gpr[14]] = self.abt_r13_r14;
            }
            ProcessorMode::Undefined => {
                [self.gpr[13], self.gpr[14]] = self.und_r13_r14;
            }
        }

        // Update CPSR mode bits
        self.cpsr = (self.cpsr & !MODE_MASK) | new_mode.to_bits();
    }

    // =========================================================================
    // Condition evaluation
    // =========================================================================

    /// Evaluate an ARM condition code (bits 31:28 of instruction).
    /// Returns true if the condition is met.
    #[inline]
    fn check_condition(&self, cond: u32) -> bool {
        match cond {
            COND_EQ => self.flag_z(),
            COND_NE => !self.flag_z(),
            COND_CS => self.flag_c(),
            COND_CC => !self.flag_c(),
            COND_MI => self.flag_n(),
            COND_PL => !self.flag_n(),
            COND_VS => self.flag_v(),
            COND_VC => !self.flag_v(),
            COND_HI => self.flag_c() && !self.flag_z(),
            COND_LS => !self.flag_c() || self.flag_z(),
            COND_GE => self.flag_n() == self.flag_v(),
            COND_LT => self.flag_n() != self.flag_v(),
            COND_GT => !self.flag_z() && (self.flag_n() == self.flag_v()),
            COND_LE => self.flag_z() || (self.flag_n() != self.flag_v()),
            COND_AL => true,
            0xF => false, // NV (ARMv4T: Never execute - condition always fails)
            _ => unreachable!(),
        }
    }

    // =========================================================================
    // Exception handling
    // =========================================================================

    /// Enter an exception (IRQ, FIQ, SWI, etc.)
    ///
    /// Common sequence for all exceptions:
    /// 1. Save CPSR to SPSR of new mode
    /// 2. Switch to new mode
    /// 3. Set LR to return address
    /// 4. Disable IRQs (and FIQs for FIQ/Reset)
    /// 5. Switch to ARM state
    /// 6. Jump to exception vector
    fn enter_exception(&mut self, vector: u32, new_mode: ProcessorMode, lr_offset: u32) {
        let old_cpsr = self.cpsr;
        let return_addr = self.gpr[15].wrapping_sub(lr_offset);

        // Switch to new mode (this banks registers)
        self.switch_mode(new_mode);

        // Save old CPSR to SPSR of new mode
        self.set_spsr(old_cpsr);

        // Set LR to return address
        self.gpr[14] = return_addr;

        // Disable IRQs
        self.cpsr |= FLAG_I;

        // FIQ and Reset also disable FIQs
        if new_mode == ProcessorMode::Fiq || vector == VECTOR_RESET {
            self.cpsr |= FLAG_F;
        }

        // Switch to ARM state
        self.cpsr &= !FLAG_T;

        // Jump to vector
        self.set_pc(self.memory.vector_base().wrapping_add(vector));
    }

    /// Handle a Software Interrupt (SWI)
    fn handle_swi(&mut self, number: u32) {
        if M::software_interrupt(self, number) {
            self.cycles += 2;
            return;
        }
        // SWI: LR_svc = address of next instruction after the SWI
        // gpr[15] already points to next instruction (advanced in step_arm/step_thumb)
        // So lr_offset = 0 (no adjustment needed)
        self.enter_exception(VECTOR_SWI, ProcessorMode::Supervisor, 0);
    }

    /// Handle an IRQ
    fn handle_irq(&mut self) {
        // Acknowledge IF and update BIOS IF before entering the exception.
        // On real hardware, the BIOS IRQ handler does this before calling
        // the game's ISR. Since our BIOS stub is minimal, we do it here.
        self.memory.pre_irq_acknowledge();

        // In our emulator, PC = address of next instruction to execute.
        // ARM7TDMI convention: LR_irq = next_instruction_addr + 4
        // The BIOS returns with SUBS PC, LR, #4 → PC = LR - 4 = next_instruction_addr
        // enter_exception computes: LR = PC.wrapping_sub(lr_offset)
        // We need LR = PC + 4, so lr_offset = -4 (wrapping)
        log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!("ARM7: IRQ handler: PC={:08X}", self.gpr[15])
        });
        self.enter_exception(VECTOR_IRQ, ProcessorMode::Irq, (-4i32) as u32);
    }

    /// Handle an undefined instruction exception
    fn handle_undefined(&mut self) {
        // Undefined: LR_und = address of next instruction after the undefined one
        // gpr[15] already points to next instruction (advanced in step_arm/step_thumb)
        // So lr_offset = 0 (no adjustment needed)
        self.enter_exception(VECTOR_UNDEFINED, ProcessorMode::Undefined, 0);
    }

    /// Handle a Fast Interrupt Request (FIQ)
    fn handle_fiq(&mut self) {
        // FIQ uses same return address convention as IRQ
        // LR_fiq = next_instruction_addr + 4
        let lr_offset = (-4i32) as u32;
        log(LogCategory::Interrupts, LogLevel::Debug, || {
            format!("ARM7: FIQ handler: PC={:08X}", self.gpr[15])
        });
        self.enter_exception(VECTOR_FIQ, ProcessorMode::Fiq, lr_offset);
    }

    /// Handle a Prefetch Abort exception
    fn handle_prefetch_abort(&mut self) {
        // Prefetch Abort: LR_abt = aborted_instruction_addr + 4
        // gpr[15] is the address of the instruction
        // Return with SUBS PC, LR, #4 to retry the aborted instruction
        log(LogCategory::CPU, LogLevel::Debug, || {
            format!("ARM7: Prefetch Abort at PC={:08X}", self.gpr[15])
        });
        self.enter_exception(VECTOR_PREFETCH_ABORT, ProcessorMode::Abort, (-4i32) as u32);
    }

    /// Handle a Data Abort exception of `instr`. `before` is the state when it
    /// began.
    ///
    /// The instruction loads nothing, but the base register keeps its write-back,
    /// which the handler has to undo to run the instruction again.
    // The chip can have loaded some registers of an LDM before the abort.
    fn handle_data_abort(&mut self, instr: u32, before: &CpuState) {
        let base = self.written_back_base(instr, before);
        let cycles = self.cycles;
        self.set_state(before);
        self.cycles = cycles;
        if let Some((register, value)) = base {
            self.gpr[register] = value;
        }
        // Data Abort: LR_abt = faulting_instruction_addr + 8
        // gpr[15] is the address of the instruction
        // Return with SUBS PC, LR, #8 to retry the faulting instruction
        log(LogCategory::CPU, LogLevel::Debug, || {
            format!("ARM7: Data Abort at PC={:08X}", self.gpr[15])
        });
        self.enter_exception(VECTOR_DATA_ABORT, ProcessorMode::Abort, (-8i32) as u32);
    }

    /// The base register that `instr`, a load or store, has changed, and its value
    fn written_back_base(&self, instr: u32, before: &CpuState) -> Option<(usize, u32)> {
        let is_thumb = before.cpsr & FLAG_T != 0;
        let (register, list) = if is_thumb {
            match instr >> 12 {
                0b1011 => (13, (instr & 0x1FF).count_ones()),
                0b1100 => (instr as usize >> 8 & 7, (instr & 0xFF).count_ones()),
                _ => return None,
            }
        } else {
            let is_block = instr >> 25 & 7 == 0b100;
            let is_single = instr >> 26 & 3 == 0b01;
            let is_halfword = instr >> 25 & 7 == 0 && instr & 0x90 == 0x90 && instr & 0x60 != 0;
            // Bit 21 is write-back, which a transfer before the offset always has
            let is_written = instr & 1 << 21 != 0 || !is_block && instr & 1 << 24 == 0;
            if !(is_block || is_single || is_halfword) || !is_written {
                return None;
            }
            let list = if is_block { instr & 0xFFFF } else { 0 };
            (instr as usize >> 16 & 15, list.count_ones())
        };
        let is_load = instr & if is_thumb { 1 << 11 } else { 1 << 20 } != 0;
        let value = if is_load && list > 0 {
            // The load may have replaced the base. POP and LDMIA go up.
            let size = 4 * list;
            if is_thumb || instr & 1 << 23 != 0 {
                before.gpr[register].wrapping_add(size)
            } else {
                before.gpr[register].wrapping_sub(size)
            }
        } else if is_load && instr as usize >> 12 & 15 == register {
            before.gpr[register]
        } else {
            self.gpr[register]
        };
        Some((register, value))
    }

    /// Check and handle pending interrupts
    fn check_interrupts(&mut self) -> bool {
        if self.cpsr & FLAG_F == 0 && self.memory.fiq_pending() {
            self.handle_fiq();
            return true;
        }
        // Check IRQ: must be enabled (I flag clear) and pending from hardware
        if self.cpsr & FLAG_I == 0 && self.memory.irq_pending() {
            log(LogCategory::Interrupts, LogLevel::Debug, || {
                "ARM7: IRQ taken".to_string()
            });
            self.handle_irq();
            return true;
        }
        false
    }

    // =========================================================================
    // Barrel shifter
    // =========================================================================

    /// Perform a barrel shift operation, returning (result, carry_out).
    ///
    /// Immediate barrel shift (used for immediate-specified shift amounts in ARM instructions).
    /// Handles special encodings: LSR #0 → LSR #32, ASR #0 → ASR #32, ROR #0 → RRX.
    #[inline(always)]
    fn barrel_shift_immediate(
        &self,
        value: u32,
        shift_type: u32,
        amount: u32,
        carry_in: bool,
    ) -> (u32, bool) {
        match shift_type {
            0b00 => {
                // LSL
                if amount == 0 {
                    (value, carry_in)
                } else if amount < 32 {
                    let carry = (value >> (32 - amount)) & 1 != 0;
                    (value << amount, carry)
                } else if amount == 32 {
                    (0, value & 1 != 0)
                } else {
                    (0, false)
                }
            }
            0b01 => {
                // LSR #0 encodes as LSR #32
                if amount == 0 {
                    (0, value >> 31 != 0)
                } else if amount < 32 {
                    let carry = (value >> (amount - 1)) & 1 != 0;
                    (value >> amount, carry)
                } else if amount == 32 {
                    (0, value >> 31 != 0)
                } else {
                    (0, false)
                }
            }
            0b10 => {
                // ASR #0 encodes as ASR #32
                if amount == 0 {
                    let sign = value as i32 >> 31;
                    (sign as u32, value >> 31 != 0)
                } else if amount < 32 {
                    let carry = (value >> (amount - 1)) & 1 != 0;
                    ((value as i32 >> amount) as u32, carry)
                } else {
                    let sign = value as i32 >> 31;
                    (sign as u32, value >> 31 != 0)
                }
            }
            0b11 => {
                // ROR #0 encodes as RRX (33-bit rotate through carry)
                if amount == 0 {
                    let carry = value & 1 != 0;
                    let result = (value >> 1) | if carry_in { 0x80000000 } else { 0 };
                    (result, carry)
                } else {
                    let amount = amount & 31;
                    if amount == 0 {
                        (value, value >> 31 != 0)
                    } else {
                        let result = value.rotate_right(amount);
                        let carry = result >> 31 != 0;
                        (result, carry)
                    }
                }
            }
            _ => unreachable!(),
        }
    }

    /// Register-specified barrel shift (used for register-specified shift amounts in ARM/Thumb).
    /// Amount=0 always means "no shift" — value passes through unchanged with carry_in preserved.
    fn barrel_shift(
        &self,
        value: u32,
        shift_type: u32,
        amount: u32,
        carry_in: bool,
    ) -> (u32, bool) {
        if amount == 0 {
            return (value, carry_in);
        }
        match shift_type {
            0b00 => {
                // LSL
                if amount < 32 {
                    let carry = (value >> (32 - amount)) & 1 != 0;
                    (value << amount, carry)
                } else if amount == 32 {
                    (0, value & 1 != 0)
                } else {
                    (0, false)
                }
            }
            0b01 => {
                // LSR
                if amount < 32 {
                    let carry = (value >> (amount - 1)) & 1 != 0;
                    (value >> amount, carry)
                } else if amount == 32 {
                    (0, value >> 31 != 0)
                } else {
                    (0, false)
                }
            }
            0b10 => {
                // ASR
                if amount < 32 {
                    let carry = (value >> (amount - 1)) & 1 != 0;
                    ((value as i32 >> amount) as u32, carry)
                } else {
                    let sign = value as i32 >> 31;
                    (sign as u32, value >> 31 != 0)
                }
            }
            0b11 => {
                // ROR
                let amount = amount & 31;
                if amount == 0 {
                    (value, value >> 31 != 0)
                } else {
                    let result = value.rotate_right(amount);
                    let carry = result >> 31 != 0;
                    (result, carry)
                }
            }
            _ => unreachable!(),
        }
    }

    /// Calculate the shifter operand for a data processing instruction.
    /// Returns (value, carry_out).
    #[inline(always)]
    fn shifter_operand(&self, instr: u32) -> (u32, bool) {
        let carry_in = self.flag_c();

        if instr & (1 << 25) != 0 {
            // Immediate operand: 8-bit value rotated right by 2 * rotate
            let imm = instr & 0xFF;
            let rotate = (instr >> 8) & 0xF;
            if rotate == 0 {
                (imm, carry_in)
            } else {
                let result = imm.rotate_right(rotate * 2);
                let carry = result >> 31 != 0;
                (result, carry)
            }
        } else {
            // Register operand with shift
            let rm = (instr & 0xF) as usize;
            let shift_type = (instr >> 5) & 0x3;

            if instr & (1 << 4) != 0 {
                // Register-specified shift amount (Rs)
                // When Rm=R15 with register shift, value is PC+12
                let rm_val = self.register_late(rm);
                let rs = ((instr >> 8) & 0xF) as usize;
                let shift_amount = self.gpr[rs] & 0xFF;
                self.barrel_shift(rm_val, shift_type, shift_amount, carry_in)
            } else {
                // Immediate shift amount
                // When Rm=R15 with immediate shift, value is PC+8
                let rm_val = self.register(rm);
                let shift_amount = (instr >> 7) & 0x1F;
                self.barrel_shift_immediate(rm_val, shift_type, shift_amount, carry_in)
            }
        }
    }

    // =========================================================================
    // Bus cycles
    // =========================================================================

    /// Count the time of one access.
    #[inline]
    fn bus_cycle(&mut self, addr: u32, size: u32, access: Access) {
        let wait = self.memory.wait_states(addr, size, access, self.cycles);
        self.cycles += 1 + wait as u64;
    }

    /// Fetch the instruction at `addr`.
    #[inline]
    fn fetch(&mut self, addr: u32, access: Access) -> u32 {
        let instruction = if self.is_thumb() {
            self.bus_cycle(addr, 2, access);
            self.memory.fetch_halfword(addr & !1).into()
        } else {
            self.bus_cycle(addr, 4, access);
            self.memory.fetch_word(addr & !3)
        };
        if M::ABORTS {
            // The abort only counts if the instruction is executed
            let abort = self.memory.take_abort();
            self.pipeline_aborts = [self.pipeline_aborts[1], abort];
        }
        instruction
    }

    /// Take the next instruction out of the pipeline, and fetch the one at
    /// `addr` into it.
    #[inline]
    fn next_instruction(&mut self, addr: u32) -> u32 {
        let access = if self.after_store {
            Access::NonSequential
        } else {
            Access::Sequential
        };
        self.after_store = false;
        let fetched = self.fetch(addr, access);
        let [instruction, next] = self.pipeline;
        self.pipeline = [next, fetched];
        instruction
    }

    /// Fetch the instructions at R15 now, if a branch emptied the pipeline.
    /// [`Self::step`] does this before the next instruction.
    pub fn fill_pipeline(&mut self) {
        if self.pipeline_flushed {
            self.refill_pipeline();
        }
    }

    /// Fetch the two instructions that precede the execution of the first one
    /// after a branch.
    fn refill_pipeline(&mut self) {
        self.pipeline_flushed = false;
        self.after_store = false;
        let size = if self.is_thumb() { 2 } else { 4 };
        self.gpr[15] &= !(size - 1);
        let pc = self.gpr[15];
        self.pipeline = [
            self.fetch(pc, Access::NonSequential),
            self.fetch(pc.wrapping_add(size), Access::Sequential),
        ];
    }

    /// A register as an ARM instruction sees it: R15 is two instructions ahead.
    #[inline]
    fn register(&self, register: usize) -> u32 {
        if register == 15 {
            self.gpr[15].wrapping_add(4)
        } else {
            self.gpr[register]
        }
    }

    /// A register as the instruction sees it from its second cycle on, when R15
    /// is three instructions ahead of it.
    #[inline]
    fn register_late(&self, register: usize) -> u32 {
        if register == 15 {
            let ahead = if self.is_thumb() { 4 } else { 8 };
            self.gpr[15].wrapping_add(ahead)
        } else {
            self.gpr[register]
        }
    }

    /// Load a word from any address: an unaligned one gives the word around it,
    /// with the addressed byte lowest
    #[inline]
    fn load_word_rotated(&mut self, addr: u32) -> u32 {
        self.load_word(addr).rotate_right((addr & 3) * 8)
    }

    /// Load a halfword like [`Self::load_word_rotated`]. ARMv5 ignores the
    /// lowest bit of the address.
    #[inline]
    fn load_halfword_rotated(&mut self, addr: u32) -> u32 {
        if M::ARMV5 {
            return self.load_halfword(addr & !1).into();
        }
        u32::from(self.load_halfword(addr)).rotate_right((addr & 1) * 8)
    }

    /// Load a signed halfword. An odd address gives the signed byte there, but
    /// not on ARMv5.
    #[inline]
    fn load_signed_halfword(&mut self, addr: u32) -> u32 {
        let addr = if M::ARMV5 { addr & !1 } else { addr };
        let value = self.load_halfword(addr) as i16;
        (i32::from(value) >> ((addr & 1) * 8)) as u32
    }

    #[inline]
    fn load_byte(&mut self, addr: u32) -> u8 {
        self.bus_cycle(addr, 1, Access::Data);
        self.memory.on_access(addr, 1, false);
        self.memory.read_byte(addr)
    }

    #[inline]
    fn load_halfword(&mut self, addr: u32) -> u16 {
        self.bus_cycle(addr, 2, Access::Data);
        self.memory.on_access(addr & !1, 2, false);
        self.memory.read_halfword(addr)
    }

    #[inline]
    fn load_word(&mut self, addr: u32) -> u32 {
        self.load_words(addr, Access::Data)
    }

    /// Load one of several words
    #[inline]
    fn load_words(&mut self, addr: u32, access: Access) -> u32 {
        self.bus_cycle(addr, 4, access);
        self.memory.on_access(addr & !3, 4, false);
        self.memory.read_word(addr)
    }

    #[inline]
    fn store_byte(&mut self, addr: u32, val: u8) {
        self.bus_cycle(addr, 1, Access::Data);
        self.memory.on_access(addr, 1, true);
        self.memory.write_byte(addr, val);
        self.after_store = true;
    }

    #[inline]
    fn store_halfword(&mut self, addr: u32, val: u16) {
        self.bus_cycle(addr, 2, Access::Data);
        self.memory.on_access(addr & !1, 2, true);
        self.memory.write_halfword(addr, val);
        self.after_store = true;
    }

    #[inline]
    fn store_word(&mut self, addr: u32, val: u32) {
        self.store_words(addr, val, Access::Data);
    }

    /// Store one of several words
    #[inline]
    fn store_words(&mut self, addr: u32, val: u32, access: Access) {
        self.bus_cycle(addr, 4, access);
        self.memory.on_access(addr & !3, 4, true);
        self.memory.write_word(addr, val);
        self.after_store = true;
    }

    // =========================================================================
    // Main execution
    // =========================================================================

    /// Execute a single instruction and return cycles consumed.
    ///
    /// Between instructions, R15 is the address of the next one. The hardware
    /// is two instructions ahead: those are in `pipeline`.
    pub fn step(&mut self) -> u32 {
        let start_cycles = self.cycles;

        if self.intr_wait_flags != 0 && self.halted && self.intr_wait_pc.is_none() {
            self.intr_wait_pc = Some(self.gpr[15]);
        }

        // Wake from halt when (IE & IF) != 0 — independent of IME and CPSR I flag
        // On real hardware, HALT exits on this condition; the IRQ vector only fires
        // if IME=1 and I=0 (checked separately by check_interrupts).
        if self.halted && (self.memory.halt_irq_pending() || self.memory.fiq_pending()) {
            self.halted = false;
        }

        // Check for pending interrupts (requires CPSR I=0 and hardware irq_pending)
        if self.check_interrupts() {
            self.cycles += 1; // And two to fill the pipeline
            self.refill_pipeline();
            return (self.cycles - start_cycles) as u32;
        }

        // After an interrupt handler has returned to the program, see if it was
        // one that the program waits for. If not, halt again. Handlers often
        // run in System mode too, so the mode alone does not tell a return.
        if self.intr_wait_flags != 0
            && !self.halted
            && matches!(self.cpsr & MODE_MASK, MODE_USER | MODE_SYSTEM)
            && self.intr_wait_pc.is_none_or(|pc| pc == self.gpr[15])
        {
            if self.memory.take_awaited_interrupts(self.intr_wait_flags) {
                self.intr_wait_flags = 0;
            } else {
                self.halted = true;
            }
        }

        // When halted, skip instruction execution but advance time
        if self.halted {
            self.cycles += 1;
            return 1;
        }

        // Check if bus requested a halt (e.g., HALTCNT register write)
        if self.memory.take_halt_request() {
            self.halted = true;
            self.cycles += 1;
            return 1;
        }

        self.fill_pipeline();
        if M::ABORTS {
            self.step_with_aborts();
        } else {
            self.execute::<true>();
        }

        (self.cycles - start_cycles) as u32
    }

    /// Waiting for an interrupt
    #[inline]
    pub fn is_halted(&self) -> bool {
        self.halted
    }

    /// Run until `cycles`, the same as calls of [`Self::step`] but faster. Interrupts may
    /// only come from what the program itself does until then, and the memory has to tell it
    /// with [`MemoryArm7::take_changed`].
    #[inline(always)]
    pub fn run_until(&mut self, cycles: u64) {
        const { assert!(!M::ABORTS) };
        let is_logged = LogConfig::global().should_log(LogCategory::CPU, LogLevel::Trace);
        while self.cycles < cycles {
            self.memory.take_changed();
            self.step();
            let interrupt = self.memory.halt_irq_pending() || self.memory.fiq_pending();
            if interrupt || self.memory.take_changed() {
                continue;
            }
            if self.halted {
                // Nothing wakes it
                self.cycles = self.cycles.max(cycles);
                return;
            }
            // Without interrupts and waits only the instructions are left.
            while self.cycles < cycles && !self.halted && self.intr_wait_flags == 0 {
                self.fill_pipeline();
                if is_logged {
                    self.execute::<true>();
                } else {
                    self.execute::<false>();
                }
                if self.memory.take_changed() {
                    break;
                }
            }
        }
    }

    /// [`Self::step`] with a look at the breakpoints on data, see
    /// [`crate::data_watch`]. Use it in place of [`Self::watched`].
    pub fn step_watched(&mut self, breakpoints: &mut BreakpointManager) -> u32 {
        if self.is_software_interrupt_next() {
            // It uses no data itself, and the memory may carry it out
            self.step()
        } else {
            self.watched(breakpoints, |cpu| cpu.step())
        }
    }

    /// Whether the next instruction is one that [`Self::watched`] cannot run, see
    /// [`Self::step_watched`]
    pub fn is_software_interrupt_next(&self) -> bool {
        let pc = self.gpr[15];
        let next = (!self.pipeline_flushed).then_some(self.pipeline[0]);
        if self.is_thumb() {
            let read = || self.memory.read_halfword(pc & !1).into();
            next.unwrap_or_else(read) >> 8 & 0xFF == 0xDF
        } else {
            next.unwrap_or_else(|| self.memory.read_word(pc & !3)) >> 24 & 0xF == 0xF
        }
    }

    #[inline(always)]
    fn execute<const LOGGED: bool>(&mut self) {
        if self.is_thumb() {
            self.step_thumb::<LOGGED>();
        } else {
            self.step_arm::<LOGGED>();
        }
    }

    /// Execute an instruction with a memory that can refuse its accesses
    fn step_with_aborts(&mut self) {
        if self.pipeline_aborts[0] {
            self.handle_prefetch_abort();
            self.cycles += 1; // And two to fill the pipeline
            return;
        }
        let before = self.get_state();
        let instr = self.pipeline[0];
        self.execute::<true>();
        if self.memory.take_abort() {
            self.handle_data_abort(instr, &before);
            self.cycles += 1;
        }
    }

    // =========================================================================
    // ARM mode execution (32-bit instructions)
    // =========================================================================

    /// Execute one ARM (32-bit) instruction
    fn step_arm<const LOGGED: bool>(&mut self) {
        let pc = self.gpr[15];
        let instr = self.next_instruction(pc.wrapping_add(8));

        if LOGGED {
            log(LogCategory::CPU, LogLevel::Trace, || {
                format!("ARM: PC={:08X} instr={:08X}", pc, instr)
            });
        }

        // Advance PC past this instruction (pipeline)
        self.gpr[15] = pc.wrapping_add(4);

        // Check condition code (bits 31:28)
        let cond = (instr >> 28) & 0xF;
        if M::ARMV5 && cond == 0xF {
            self.arm_unconditional(instr);
            return;
        }
        if !self.check_condition(cond) {
            return;
        }
        Self::ARM[(instr >> 16 & 0xFF0 | instr >> 4 & 0xF) as usize](self, instr);
    }

    /// What to call for bits 27-20 and 7-4 of every ARM instruction
    const ARM: [fn(&mut Self, u32); 4096] = {
        let mut table: [fn(&mut Self, u32); 4096] = [Self::arm_other; 4096];
        let mut bits = 0;
        while bits < 4096 {
            let kind = arm_kind(bits);
            if kind != 0 {
                table[bits as usize] = Self::arm_handler(bits & kind);
            }
            bits += 1;
        }
        table
    };

    /// The function for the bits in [`arm_kind`] of an ARM instruction.
    /// The compiler stops if one is missing.
    const fn arm_handler(bits: u32) -> fn(&mut Self, u32) {
        handlers!(
            bits, arm_decoded:
            0x000 0x001 0x002 0x004 0x006 0x010 0x011 0x012 0x014 0x016 0x020 0x021
            0x022 0x024 0x026 0x030 0x031 0x032 0x034 0x036 0x040 0x041 0x042 0x044
            0x046 0x050 0x051 0x052 0x054 0x056 0x060 0x061 0x062 0x064 0x066 0x070
            0x071 0x072 0x074 0x076 0x080 0x081 0x082 0x084 0x086 0x090 0x091 0x092
            0x094 0x096 0x0A0 0x0A1 0x0A2 0x0A4 0x0A6 0x0B0 0x0B1 0x0B2 0x0B4 0x0B6
            0x0C0 0x0C1 0x0C2 0x0C4 0x0C6 0x0D0 0x0D1 0x0D2 0x0D4 0x0D6 0x0E0 0x0E1
            0x0E2 0x0E4 0x0E6 0x0F0 0x0F1 0x0F2 0x0F4 0x0F6 0x110 0x111 0x112 0x114
            0x116 0x130 0x131 0x132 0x134 0x136 0x150 0x151 0x152 0x154 0x156 0x170
            0x171 0x172 0x174 0x176 0x180 0x181 0x182 0x184 0x186 0x190 0x191 0x192
            0x194 0x196 0x1A0 0x1A1 0x1A2 0x1A4 0x1A6 0x1B0 0x1B1 0x1B2 0x1B4 0x1B6
            0x1C0 0x1C1 0x1C2 0x1C4 0x1C6 0x1D0 0x1D1 0x1D2 0x1D4 0x1D6 0x1E0 0x1E1
            0x1E2 0x1E4 0x1E6 0x1F0 0x1F1 0x1F2 0x1F4 0x1F6 0x200 0x210 0x220 0x230
            0x240 0x250 0x260 0x270 0x280 0x290 0x2A0 0x2B0 0x2C0 0x2D0 0x2E0 0x2F0
            0x310 0x330 0x350 0x370 0x380 0x390 0x3A0 0x3B0 0x3C0 0x3D0 0x3E0 0x3F0
            0x400 0x410 0x420 0x430 0x440 0x450 0x460 0x470 0x480 0x490 0x4A0 0x4B0
            0x4C0 0x4D0 0x4E0 0x4F0 0x500 0x510 0x520 0x530 0x540 0x550 0x560 0x570
            0x580 0x590 0x5A0 0x5B0 0x5C0 0x5D0 0x5E0 0x5F0 0x600 0x610 0x620 0x630
            0x640 0x650 0x660 0x670 0x680 0x690 0x6A0 0x6B0 0x6C0 0x6D0 0x6E0 0x6F0
            0x700 0x710 0x720 0x730 0x740 0x750 0x760 0x770 0x780 0x790 0x7A0 0x7B0
            0x7C0 0x7D0 0x7E0 0x7F0 0x800 0xA00 0xB00
        )
    }

    /// Execute an instruction whose bits in [`arm_kind`] are those of `BITS`, so that the
    /// compiler decodes them.
    fn arm_decoded<const BITS: u32>(&mut self, instr: u32) {
        let place = |bits: u32| (bits & 0xFF0) << 16 | (bits & 0xF) << 4;
        self.execute_arm(place(BITS) | instr & !place(arm_kind(BITS)));
    }

    /// Execute one of the instructions that are not worth a function of their own.
    fn arm_other(&mut self, instr: u32) {
        self.execute_arm(instr);
    }

    /// Execute an ARM instruction that is out of the pipeline, and whose condition is true.
    #[inline(always)]
    fn execute_arm(&mut self, instr: u32) {
        let pc = self.gpr[15].wrapping_sub(4);
        if M::ARMV5 && self.step_armv5(instr) {
            return;
        }

        // Decode instruction format based on bits 27:20 and 7:4
        let bits_27_20 = (instr >> 20) & 0xFF;
        let bits_7_4 = (instr >> 4) & 0xF;

        match (bits_27_20 >> 5, bits_7_4) {
            // Branch and exchange (BX)
            (0b000, 0b0001) if bits_27_20 & 0x1F == 0x12 => {
                self.arm_branch_exchange(instr);
            }

            // Multiply instructions (bits[7:4] must be exactly 1001)
            (0b000, 0b1001) if bits_27_20 & 0xFC == 0x00 => {
                self.arm_multiply(instr);
            }

            // Multiply long (bits[7:4] must be exactly 1001)
            (0b000, 0b1001) if bits_27_20 & 0xF8 == 0x08 => {
                self.arm_multiply_long(instr);
            }

            // Single data swap (SWP)
            (0b000, 0b1001) if bits_27_20 & 0xFB == 0x10 => {
                self.arm_swap(instr);
            }

            // Halfword data transfer (register offset)
            (0b000, bits)
                if bits & 0b1001 == 0b1001 && bits & 0b0110 != 0 && bits_27_20 & 0xE4 == 0x00 =>
            {
                self.arm_halfword_transfer(instr);
            }

            // Halfword data transfer (immediate offset)
            (0b000, bits)
                if bits & 0b1001 == 0b1001 && bits & 0b0110 != 0 && bits_27_20 & 0xE4 == 0x04 =>
            {
                self.arm_halfword_transfer(instr);
            }

            // MRS (transfer PSR to register) — matches both CPSR (R=0) and SPSR (R=1)
            // R bit is bit 22 which is bit 2 of bits_27_20, so mask with 0x1B to ignore it
            (0b000, 0b0000) if bits_27_20 & 0x1B == 0x10 => {
                self.arm_mrs(instr);
            }

            // MSR (transfer register/immediate to PSR)
            (0b000, 0b0000) if bits_27_20 & 0x1B == 0x12 => {
                self.arm_msr(instr);
            }
            (0b001, _) if bits_27_20 & 0x1B == 0x12 => {
                self.arm_msr(instr);
            }

            // Data processing (register shift by immediate or register)
            (0b000, _) | (0b001, _) => {
                self.arm_data_processing(instr);
            }

            // Single data transfer (LDR/STR) — immediate offset or register offset
            // Note: bits 27:25 = 011 with bit 4 = 1 is UNDEFINED on ARM7TDMI
            (0b010, _) => {
                self.arm_single_data_transfer(instr);
            }
            (0b011, _) if bits_7_4 & 1 == 0 => {
                self.arm_single_data_transfer(instr);
            }

            // Block data transfer (LDM/STM)
            (0b100, _) => {
                self.arm_block_data_transfer(instr);
            }

            // Branch / Branch with Link
            (0b101, _) => {
                self.arm_branch(instr);
            }

            // Software Interrupt (SWI)
            (0b111, _) if bits_27_20 & 0x10 != 0 => {
                // GBA convention: SWI number is in bits 23-16 of 24-bit comment field
                let imm = (instr >> 16) & 0xFF;
                self.handle_swi(imm);
            }

            _ => {
                // Undefined instruction
                log(LogCategory::CPU, LogLevel::Warn, || {
                    format!("ARM: Undefined instruction {:08X} at PC={:08X}", instr, pc)
                });
                self.handle_undefined();
                self.cycles += 1;
            }
        }
    }

    // ---- ARM: Data Processing ----

    /// ARM data-processing instructions (AND, EOR, SUB, RSB, ADD, ADC, SBC, RSC,
    /// TST, TEQ, CMP, CMN, ORR, MOV, BIC, MVN)
    #[inline(always)]
    fn arm_data_processing(&mut self, instr: u32) {
        let opcode = (instr >> 21) & 0xF;
        let set_flags = instr & (1 << 20) != 0;
        let rn = ((instr >> 16) & 0xF) as usize;
        let rd = ((instr >> 12) & 0xF) as usize;

        let shift_by_register = instr & (1 << 25 | 1 << 4) == 1 << 4;
        let rn_val = if rn == 15 {
            // PC + 8 from the address of the instruction, and 4 more when it
            // is read after the cycle that shifts by a register
            self.gpr[15].wrapping_add(if shift_by_register { 8 } else { 4 })
        } else {
            self.gpr[rn]
        };

        let (op2, shifter_carry) = self.shifter_operand(instr);
        if shift_by_register {
            self.cycles += 1;
        }

        let (result, carry, overflow) = match opcode {
            0x0 => {
                // AND
                (rn_val & op2, shifter_carry, self.flag_v())
            }
            0x1 => {
                // EOR
                (rn_val ^ op2, shifter_carry, self.flag_v())
            }
            0x2 => {
                // SUB
                let (result, borrow) = rn_val.overflowing_sub(op2);
                let v = ((rn_val ^ op2) & (rn_val ^ result)) >> 31 != 0;
                (result, !borrow, v)
            }
            0x3 => {
                // RSB (Reverse Subtract)
                let (result, borrow) = op2.overflowing_sub(rn_val);
                let v = ((op2 ^ rn_val) & (op2 ^ result)) >> 31 != 0;
                (result, !borrow, v)
            }
            0x4 => {
                // ADD
                let (result, carry) = rn_val.overflowing_add(op2);
                let v = (!(rn_val ^ op2) & (rn_val ^ result)) >> 31 != 0;
                (result, carry, v)
            }
            0x5 => {
                // ADC (Add with Carry)
                let c_in = if self.flag_c() { 1u32 } else { 0 };
                let (r1, c1) = rn_val.overflowing_add(op2);
                let (result, c2) = r1.overflowing_add(c_in);
                let v = (!(rn_val ^ op2) & (rn_val ^ result)) >> 31 != 0;
                (result, c1 || c2, v)
            }
            0x6 => {
                // SBC (Subtract with Carry)
                let c_in = if self.flag_c() { 0u32 } else { 1 };
                let (r1, b1) = rn_val.overflowing_sub(op2);
                let (result, b2) = r1.overflowing_sub(c_in);
                let v = ((rn_val ^ op2) & (rn_val ^ result)) >> 31 != 0;
                (result, !(b1 || b2), v)
            }
            0x7 => {
                // RSC (Reverse Subtract with Carry)
                let c_in = if self.flag_c() { 0u32 } else { 1 };
                let (r1, b1) = op2.overflowing_sub(rn_val);
                let (result, b2) = r1.overflowing_sub(c_in);
                let v = ((op2 ^ rn_val) & (op2 ^ result)) >> 31 != 0;
                (result, !(b1 || b2), v)
            }
            0x8 => (rn_val & op2, shifter_carry, self.flag_v()), // TST
            0x9 => (rn_val ^ op2, shifter_carry, self.flag_v()), // TEQ
            0xA => {
                // CMP
                let (result, borrow) = rn_val.overflowing_sub(op2);
                let v = ((rn_val ^ op2) & (rn_val ^ result)) >> 31 != 0;
                (result, !borrow, v)
            }
            0xB => {
                // CMN
                let (result, carry) = rn_val.overflowing_add(op2);
                let v = (!(rn_val ^ op2) & (rn_val ^ result)) >> 31 != 0;
                (result, carry, v)
            }
            0xC => {
                // ORR
                (rn_val | op2, shifter_carry, self.flag_v())
            }
            0xD => {
                // MOV
                (op2, shifter_carry, self.flag_v())
            }
            0xE => {
                // BIC (Bit Clear)
                (rn_val & !op2, shifter_carry, self.flag_v())
            }
            0xF => {
                // MVN (Move Not)
                (!op2, shifter_carry, self.flag_v())
            }
            _ => unreachable!(),
        };

        if set_flags {
            self.set_nz(result);
            self.set_flag(FLAG_C, carry);
            self.set_flag(FLAG_V, overflow);
            if rd == 15 {
                // Return from an exception, also with TST, TEQ, CMP and CMN
                self.restore_cpsr();
            }
        }
        if !matches!(opcode, 0x8..=0xB) {
            if rd == 15 {
                self.set_pc(result);
            } else {
                self.gpr[rd] = result;
            }
        }
    }

    /// Go back to the mode and the flags in the SPSR. User and System mode have
    /// none, and stay as they are.
    fn restore_cpsr(&mut self) {
        let spsr = self.get_spsr();
        // Keep the mode valid even if the program has put something else there
        let new_mode = ProcessorMode::from_bits(spsr).unwrap_or(ProcessorMode::System);
        self.switch_mode(new_mode);
        self.cpsr = (spsr & !MODE_MASK) | new_mode.to_bits();
    }

    // ---- ARM: Branch ----

    /// ARM branch (B) and branch with link (BL)
    #[inline(always)]
    fn arm_branch(&mut self, instr: u32) {
        let link = instr & (1 << 24) != 0;
        // 24-bit signed offset, shifted left 2
        let offset = ((instr & 0x00FFFFFF) as i32) << 8 >> 6; // sign-extend and shift

        if link {
            // BL: save return address in LR
            self.gpr[14] = self.gpr[15]; // PC already advanced by 4
        }

        let target = (self.gpr[15] as i32).wrapping_add(offset).wrapping_add(4) as u32;
        self.set_pc(target);
    }

    /// ARM branch and exchange (BX)
    fn arm_branch_exchange(&mut self, instr: u32) {
        let rm = (instr & 0xF) as usize;
        // Bit 0 determines ARM/Thumb state
        self.interwork(self.register(rm));
    }

    // ---- ARMv5TE ----

    /// Instructions with condition $F: BLX to an offset and PLD
    fn arm_unconditional(&mut self, instr: u32) {
        if instr & 0x0E00_0000 == 0x0A00_0000 {
            // BLX: branch with link to Thumb code, H (bit 24) is offset bit 1
            let offset = ((instr & 0x00FF_FFFF) as i32) << 8 >> 6;
            let half = (instr >> 23) & 2;
            self.gpr[14] = self.gpr[15];
            let target = (self.gpr[15] as i32).wrapping_add(offset).wrapping_add(4) as u32;
            self.cpsr |= FLAG_T;
            self.set_pc(target.wrapping_add(half));
        } else if instr & 0x0D70_F000 != 0x0550_F000 {
            // Not PLD, which is a hint with nothing to do
            self.handle_undefined();
        }
    }

    /// ARMv5TE instructions that the ARMv4T decoder does not know. Returns
    /// whether `instr` was one.
    #[inline(always)]
    fn step_armv5(&mut self, instr: u32) -> bool {
        let rd = ((instr >> 12) & 0xF) as usize;
        let rn = ((instr >> 16) & 0xF) as usize;
        let rm = (instr & 0xF) as usize;
        let rs = ((instr >> 8) & 0xF) as usize;
        if instr & 0x0FFF_FFF0 == 0x012F_FF30 {
            // BLX register
            let target = self.gpr[rm];
            self.gpr[14] = self.gpr[15];
            self.interwork(target);
        } else if instr & 0x0FFF_0FF0 == 0x016F_0F10 {
            // CLZ
            self.gpr[rd] = self.gpr[rm].leading_zeros();
        } else if instr & 0x0F90_0FF0 == 0x0100_0050 {
            // QADD, QSUB, QDADD, QDSUB
            let op = (instr >> 21) & 3;
            let mut n = self.gpr[rn] as i32;
            if op & 2 != 0 {
                n = self.saturate(i64::from(n) * 2);
            }
            let m = i64::from(self.gpr[rm] as i32);
            let result = if op & 1 == 0 {
                m + i64::from(n)
            } else {
                m - i64::from(n)
            };
            self.gpr[rd] = self.saturate(result) as u32;
        } else if instr & 0x0F90_0090 == 0x0100_0080 {
            // SMLAxy, SMLAWy, SMULWy, SMLALxy, SMULxy
            let half = |v: u32, top: bool| i64::from(if top { (v >> 16) as i16 } else { v as i16 });
            let x = instr & (1 << 5) != 0;
            let y = instr & (1 << 6) != 0;
            let (m, s) = (self.gpr[rm], self.gpr[rs]);
            let (dest, acc) = (rn, rd);
            match (instr >> 21) & 3 {
                0 => {
                    let product = half(m, x) * half(s, y);
                    let sum = product + i64::from(self.gpr[acc] as i32);
                    if sum != i64::from(sum as i32) {
                        self.cpsr |= FLAG_Q;
                    }
                    self.gpr[dest] = sum as u32;
                }
                1 => {
                    let product = (i64::from(m as i32) * half(s, y)) >> 16;
                    if x {
                        self.gpr[dest] = product as u32;
                    } else {
                        let sum = product + i64::from(self.gpr[acc] as i32);
                        if sum != i64::from(sum as i32) {
                            self.cpsr |= FLAG_Q;
                        }
                        self.gpr[dest] = sum as u32;
                    }
                }
                2 => {
                    let (hi, lo) = (rn, rd);
                    let acc = (u64::from(self.gpr[hi]) << 32 | u64::from(self.gpr[lo])) as i64;
                    let sum = acc.wrapping_add(half(m, x) * half(s, y));
                    self.gpr[lo] = sum as u32;
                    self.gpr[hi] = (sum >> 32) as u32;
                }
                _ => self.gpr[dest] = (half(m, x) * half(s, y)) as u32,
            }
            self.cycles += 1; // Internal
        } else if instr & 0x0E10_00D0 == 0x0000_00D0 {
            self.arm_doubleword_transfer(instr);
        } else if instr & 0x0F00_0010 == 0x0E00_0010 {
            // MRC, MCR
            let cp = (instr >> 8) & 0xF;
            let op1 = (instr >> 21) & 7;
            let op2 = (instr >> 5) & 7;
            let (crn, crm) = (rn as u32, rm as u32);
            let ok = if instr & (1 << 20) != 0 {
                match self.memory.coprocessor_read(cp, op1, crn, crm, op2) {
                    Some(val) if rd == 15 => {
                        self.cpsr = (self.cpsr & 0x0FFF_FFFF) | (val & 0xF000_0000);
                        true
                    }
                    Some(val) => {
                        self.gpr[rd] = val;
                        true
                    }
                    None => false,
                }
            } else {
                let val = if rd == 15 {
                    self.gpr[15].wrapping_add(4)
                } else {
                    self.gpr[rd]
                };
                self.memory.coprocessor_write(cp, op1, crn, crm, op2, val)
            };
            if !ok {
                self.handle_undefined();
            }
            self.cycles += 1; // Internal
        } else {
            return false;
        }
        true
    }

    /// Clamp to a signed 32-bit value, setting Q if that changes it
    fn saturate(&mut self, v: i64) -> i32 {
        let clamped = v.clamp(i64::from(i32::MIN), i64::from(i32::MAX));
        if clamped != v {
            self.cpsr |= FLAG_Q;
        }
        clamped as i32
    }

    /// LDRD and STRD: two words with an even register and the next one
    fn arm_doubleword_transfer(&mut self, instr: u32) {
        let pre_index = instr & (1 << 24) != 0;
        let add_offset = instr & (1 << 23) != 0;
        let immediate_offset = instr & (1 << 22) != 0;
        let write_back = instr & (1 << 21) != 0;
        let store = instr & (1 << 5) != 0;
        let rn = ((instr >> 16) & 0xF) as usize;
        let rd = ((instr >> 12) & 0xE) as usize;
        let base = if rn == 15 {
            self.gpr[15].wrapping_add(4)
        } else {
            self.gpr[rn]
        };
        let offset = if immediate_offset {
            ((instr >> 4) & 0xF0) | (instr & 0xF)
        } else {
            self.gpr[(instr & 0xF) as usize]
        };
        let moved = if add_offset {
            base.wrapping_add(offset)
        } else {
            base.wrapping_sub(offset)
        };
        let addr = if pre_index { moved } else { base };
        if store {
            self.store_word(addr & !3, self.gpr[rd]);
            self.store_word(addr.wrapping_add(4) & !3, self.gpr[rd + 1]);
        } else {
            self.gpr[rd] = self.load_word(addr & !3);
            let high = self.load_word(addr.wrapping_add(4) & !3);
            self.cycles += 1; // Internal
            if rd + 1 == 15 {
                self.load_pc(high);
            } else {
                self.gpr[rd + 1] = high;
            }
        }
        if (!pre_index || write_back) && rn != 15 {
            self.gpr[rn] = moved;
        }
    }

    // ---- ARM: Multiply ----

    /// ARM multiply (MUL, MLA)
    fn arm_multiply(&mut self, instr: u32) {
        let accumulate = instr & (1 << 21) != 0;
        let set_flags = instr & (1 << 20) != 0;
        let rd = ((instr >> 16) & 0xF) as usize;
        let rn = ((instr >> 12) & 0xF) as usize;
        let rs = ((instr >> 8) & 0xF) as usize;
        let rm = (instr & 0xF) as usize;

        let result = if accumulate {
            // MLA: Rd = Rm * Rs + Rn
            self.gpr[rm]
                .wrapping_mul(self.gpr[rs])
                .wrapping_add(self.register_late(rn))
        } else {
            // MUL: Rd = Rm * Rs
            self.gpr[rm].wrapping_mul(self.gpr[rs])
        };

        let multiplier = self.gpr[rs];
        self.gpr[rd] = result;

        if set_flags {
            self.set_nz(result);
            // C is destroyed (unpredictable on ARMv4)
        }

        self.cycles += multiply_cycles(multiplier, true) + accumulate as u64;
    }

    /// ARM multiply long (UMULL, UMLAL, SMULL, SMLAL)
    fn arm_multiply_long(&mut self, instr: u32) {
        let signed = instr & (1 << 22) != 0;
        let accumulate = instr & (1 << 21) != 0;
        let set_flags = instr & (1 << 20) != 0;
        let rd_hi = ((instr >> 16) & 0xF) as usize;
        let rd_lo = ((instr >> 12) & 0xF) as usize;
        let rs = ((instr >> 8) & 0xF) as usize;
        let rm = (instr & 0xF) as usize;

        let result: u64 = if signed {
            let a = self.gpr[rm] as i32 as i64;
            let b = self.gpr[rs] as i32 as i64;
            if accumulate {
                let acc = ((self.gpr[rd_hi] as u64) << 32) | (self.gpr[rd_lo] as u64);
                (a.wrapping_mul(b) as u64).wrapping_add(acc)
            } else {
                a.wrapping_mul(b) as u64
            }
        } else {
            let a = self.gpr[rm] as u64;
            let b = self.gpr[rs] as u64;
            if accumulate {
                let acc = ((self.gpr[rd_hi] as u64) << 32) | (self.gpr[rd_lo] as u64);
                a.wrapping_mul(b).wrapping_add(acc)
            } else {
                a.wrapping_mul(b)
            }
        };

        let multiplier = self.gpr[rs];
        self.gpr[rd_lo] = result as u32;
        self.gpr[rd_hi] = (result >> 32) as u32;

        if set_flags {
            self.set_flag(FLAG_N, result >> 63 != 0);
            self.set_flag(FLAG_Z, result == 0);
        }

        self.cycles += multiply_cycles(multiplier, signed) + 1 + accumulate as u64;
    }

    // ---- ARM: Single Data Transfer (LDR/STR) ----

    /// ARM single data transfer (LDR, STR, LDRB, STRB)
    #[inline(always)]
    fn arm_single_data_transfer(&mut self, instr: u32) {
        let immediate = instr & (1 << 25) == 0; // Bit 25=0 means immediate offset
        let pre_index = instr & (1 << 24) != 0;
        let add_offset = instr & (1 << 23) != 0;
        let byte_transfer = instr & (1 << 22) != 0;
        let write_back = instr & (1 << 21) != 0;
        let is_load = instr & (1 << 20) != 0;
        let rn = ((instr >> 16) & 0xF) as usize;
        let rd = ((instr >> 12) & 0xF) as usize;

        let base = self.register(rn);

        // Calculate offset
        let offset = if immediate {
            instr & 0xFFF
        } else {
            let rm = (instr & 0xF) as usize;
            let shift_type = (instr >> 5) & 0x3;
            let shift_amount = (instr >> 7) & 0x1F;
            let (shifted, _) =
                self.barrel_shift_immediate(self.gpr[rm], shift_type, shift_amount, self.flag_c());
            shifted
        };

        let addr = if pre_index {
            if add_offset {
                base.wrapping_add(offset)
            } else {
                base.wrapping_sub(offset)
            }
        } else {
            base
        };

        let written_back = if add_offset {
            base.wrapping_add(offset)
        } else {
            base.wrapping_sub(offset)
        };
        if is_load {
            let val = if byte_transfer {
                self.load_byte(addr) as u32
            } else {
                self.load_word_rotated(addr)
            };
            if !pre_index || write_back {
                self.write_back(rn, written_back);
            }
            // Last, as it wins over the write-back to the same register
            if rd == 15 {
                self.load_pc(val);
            } else {
                self.gpr[rd] = val;
            }
            self.cycles += 1; // Internal
        } else {
            let val = self.register_late(rd);
            if byte_transfer {
                self.store_byte(addr, val as u8);
            } else {
                self.store_word(addr, val);
            }
            if !pre_index || write_back {
                self.write_back(rn, written_back);
            }
        }
    }

    /// Change the base register of a load or store. R15 can't be one.
    #[inline]
    fn write_back(&mut self, rn: usize, addr: u32) {
        if rn != 15 {
            self.gpr[rn] = addr;
        }
    }

    // ---- ARM: Halfword/Signed Data Transfer ----

    /// ARM halfword and signed data transfer (LDRH, STRH, LDRSB, LDRSH)
    fn arm_halfword_transfer(&mut self, instr: u32) {
        let pre_index = instr & (1 << 24) != 0;
        let add_offset = instr & (1 << 23) != 0;
        let immediate_offset = instr & (1 << 22) != 0;
        let write_back = instr & (1 << 21) != 0;
        let is_load = instr & (1 << 20) != 0;
        let rn = ((instr >> 16) & 0xF) as usize;
        let rd = ((instr >> 12) & 0xF) as usize;
        let op = (instr >> 5) & 0x3;

        let base = self.register(rn);

        let offset = if immediate_offset {
            ((instr >> 4) & 0xF0) | (instr & 0xF)
        } else {
            let rm = (instr & 0xF) as usize;
            self.gpr[rm]
        };

        let addr = if pre_index {
            if add_offset {
                base.wrapping_add(offset)
            } else {
                base.wrapping_sub(offset)
            }
        } else {
            base
        };

        let written_back = if add_offset {
            base.wrapping_add(offset)
        } else {
            base.wrapping_sub(offset)
        };
        if is_load {
            let val = match op {
                0b01 => self.load_halfword_rotated(addr),         // LDRH
                0b10 => self.load_byte(addr) as i8 as i32 as u32, // LDRSB
                _ => self.load_signed_halfword(addr),             // LDRSH
            };
            if !pre_index || write_back {
                self.write_back(rn, written_back);
            }
            // Last, as it wins over the write-back to the same register
            if rd == 15 {
                self.set_pc(val);
            } else {
                self.gpr[rd] = val;
            }
            self.cycles += 1; // Internal
        } else {
            // STRH
            let val = self.register_late(rd);
            self.store_halfword(addr, val as u16);
            if !pre_index || write_back {
                self.write_back(rn, written_back);
            }
        }
    }

    // ---- ARM: Block Data Transfer (LDM/STM) ----

    /// ARM block data transfer (LDM, STM)
    fn arm_block_data_transfer(&mut self, instr: u32) {
        let pre_index = instr & (1 << 24) != 0;
        let add_offset = instr & (1 << 23) != 0;
        let psr_force_user = instr & (1 << 22) != 0;
        let write_back = instr & (1 << 21) != 0;
        let is_load = instr & (1 << 20) != 0;
        let rn = ((instr >> 16) & 0xF) as usize;
        // An empty list transfers R15, and moves the base as if all were there
        let (reg_list, reg_count) = match instr & 0xFFFF {
            0 => (1 << 15, 16),
            list => (list, list.count_ones()),
        };

        let base = self.register(rn);
        let total_size = reg_count * 4;
        let written_back = if add_offset {
            base.wrapping_add(total_size)
        } else {
            base.wrapping_sub(total_size)
        };

        // Calculate starting address
        let mut addr = if add_offset {
            if pre_index {
                base.wrapping_add(4)
            } else {
                base
            }
        } else if pre_index {
            base.wrapping_sub(total_size)
        } else {
            base.wrapping_sub(total_size).wrapping_add(4)
        };

        // S bit (bit 22): force user bank for register access.
        // - LDM with R15 in list + S bit: restore CPSR from SPSR (handled below)
        // - LDM without R15 + S bit: load to user-mode registers
        // - STM with S bit: store user-mode registers
        // For user bank access, temporarily switch to System mode (shares user regs).
        let use_user_bank = psr_force_user && !(is_load && (reg_list & (1 << 15)) != 0);
        let saved_mode = if use_user_bank {
            let mode = ProcessorMode::from_bits(self.cpsr).unwrap_or(ProcessorMode::System);
            if mode != ProcessorMode::User && mode != ProcessorMode::System {
                self.switch_mode(ProcessorMode::System);
                Some(mode)
            } else {
                None
            }
        } else {
            None
        };

        // Transfer registers
        let mut first = true;
        for i in 0..16usize {
            if reg_list & (1 << i) == 0 {
                continue;
            }
            let access = if first {
                Access::Data
            } else {
                Access::SequentialData
            };
            if is_load {
                let val = self.load_words(addr, access);
                if i == 15 && !psr_force_user {
                    self.load_pc(val);
                } else if i == 15 {
                    // The status register below tells the state
                    self.set_pc(val);
                } else {
                    self.gpr[i] = val;
                }
            } else {
                // The base changes after the first store, on ARMv5 after all
                let val = if i == rn && write_back && !first && !M::ARMV5 {
                    written_back
                } else {
                    self.register_late(i)
                };
                self.store_words(addr, val, access);
            }
            first = false;
            addr = addr.wrapping_add(4);
        }

        // Restore original mode after user-bank access
        if let Some(mode) = saved_mode {
            self.switch_mode(mode);
        }

        // Write-back (skip if LDM and Rn is in register list - loaded value wins)
        if write_back && !(is_load && (reg_list & (1 << rn)) != 0) {
            self.write_back(rn, written_back);
        }
        if is_load && psr_force_user && !use_user_bank {
            // Return from an exception
            self.restore_cpsr();
        }

        self.cycles += is_load as u64; // Internal
    }

    // ---- ARM: Single Data Swap ----

    /// ARM single data swap (SWP, SWPB)
    fn arm_swap(&mut self, instr: u32) {
        let byte = instr & (1 << 22) != 0;
        let rn = ((instr >> 16) & 0xF) as usize;
        let rd = ((instr >> 12) & 0xF) as usize;
        let rm = (instr & 0xF) as usize;

        let addr = self.gpr[rn];

        if byte {
            let old = self.load_byte(addr) as u32;
            self.store_byte(addr, self.register_late(rm) as u8);
            self.gpr[rd] = old;
        } else {
            let old = self.load_word_rotated(addr);
            self.store_word(addr, self.register_late(rm));
            self.gpr[rd] = old;
        }

        self.cycles += 1; // Internal
        self.after_store = false;
    }

    // ---- ARM: PSR Transfer ----

    /// ARM MRS (transfer PSR to register)
    fn arm_mrs(&mut self, instr: u32) {
        let use_spsr = instr & (1 << 22) != 0;
        let rd = ((instr >> 12) & 0xF) as usize;

        self.gpr[rd] = if use_spsr { self.get_spsr() } else { self.cpsr };
    }

    /// ARM MSR (transfer register/immediate to PSR)
    fn arm_msr(&mut self, instr: u32) {
        let use_spsr = instr & (1 << 22) != 0;
        let immediate = instr & (1 << 25) != 0;

        let value = if immediate {
            let imm = instr & 0xFF;
            let rotate = (instr >> 8) & 0xF;
            imm.rotate_right(rotate * 2)
        } else {
            let rm = (instr & 0xF) as usize;
            self.register(rm)
        };

        // Field mask (bits 19:16)
        let field_mask = (instr >> 16) & 0xF;
        let mut mask = 0u32;
        if field_mask & 1 != 0 {
            mask |= 0x000000FF;
        } // Control (mode, flags I/F/T)
        if field_mask & 2 != 0 {
            mask |= 0x0000FF00;
        } // Extension
        if field_mask & 4 != 0 {
            mask |= 0x00FF0000;
        } // Status
        if field_mask & 8 != 0 {
            mask |= 0xFF000000;
        } // Flags (N/Z/C/V)

        // In User mode, only flag bits can be changed
        if self.current_mode() == ProcessorMode::User {
            mask &= 0xFF000000;
        }

        if use_spsr {
            let spsr = self.get_spsr();
            self.set_spsr((spsr & !mask) | (value & mask));
        } else {
            let old_cpsr = self.cpsr;
            // The highest mode bit is always set
            let mut new_cpsr = (old_cpsr & !mask) | (value & mask) | 0x10;

            // If mode bits changed, switch modes
            if (old_cpsr & MODE_MASK) != (new_cpsr & MODE_MASK) {
                if let Some(new_mode) = ProcessorMode::from_bits(new_cpsr) {
                    self.switch_mode(new_mode);
                } else {
                    // Invalid mode bits: force System mode to prevent corruption
                    new_cpsr = (new_cpsr & !MODE_MASK) | MODE_SYSTEM;
                    self.switch_mode(ProcessorMode::System);
                }
            }
            self.cpsr = new_cpsr;
        }
    }

    // =========================================================================
    // Thumb mode execution (16-bit instructions)
    // =========================================================================

    /// Execute one Thumb (16-bit) instruction
    #[inline(always)]
    fn step_thumb<const LOGGED: bool>(&mut self) {
        let pc = self.gpr[15];
        let instr = self.next_instruction(pc.wrapping_add(4));

        if LOGGED {
            log(LogCategory::CPU, LogLevel::Trace, || {
                format!("THUMB: PC={:08X} instr={:04X}", pc, instr)
            });
        }

        // Advance PC
        self.gpr[15] = pc.wrapping_add(2);
        // MSR can leave a fetched ARM instruction here, of which the low half counts.
        Self::THUMB[(instr >> 6 & 0x3FF) as usize](self, instr);
    }

    /// What to call for the top 10 bits of every Thumb instruction
    const THUMB: [fn(&mut Self, u32); 1024] = {
        let mut table: [fn(&mut Self, u32); 1024] = [Self::thumb_decoded::<0>; 1024];
        let mut top = 0;
        while top < 1024 {
            table[top as usize] = Self::thumb_handler(top & thumb_kind(top));
            top += 1;
        }
        table
    };

    /// The function for the bits in [`thumb_kind`] of a Thumb instruction.
    /// The compiler stops if one is missing.
    const fn thumb_handler(bits: u32) -> fn(&mut Self, u32) {
        handlers!(
            bits, thumb_decoded:
            0x000 0x020 0x040 0x060 0x068 0x070 0x078 0x080 0x0A0 0x0C0 0x0E0 0x100
            0x101 0x102 0x103 0x104 0x105 0x106 0x107 0x108 0x109 0x10A 0x10B 0x10C
            0x10D 0x10E 0x10F 0x110 0x111 0x112 0x113 0x114 0x115 0x116 0x117 0x118
            0x119 0x11A 0x11B 0x11C 0x11D 0x11E 0x11F 0x120 0x140 0x148 0x150 0x158
            0x160 0x168 0x170 0x178 0x180 0x1A0 0x1C0 0x1E0 0x200 0x220 0x240 0x260
            0x280 0x2A0 0x2C0 0x2C4 0x2C8 0x2CC 0x2D0 0x2D4 0x2D8 0x2DC 0x2E0 0x2E4
            0x2E8 0x2EC 0x2F0 0x2F4 0x2F8 0x2FC 0x300 0x320 0x340 0x344 0x348 0x34C
            0x350 0x354 0x358 0x35C 0x360 0x364 0x368 0x36C 0x370 0x374 0x378 0x37C
            0x380 0x3A0 0x3C0 0x3E0
        )
    }

    /// Execute an instruction whose bits in [`thumb_kind`] are those of `TOP`, so that the
    /// compiler decodes them.
    fn thumb_decoded<const TOP: u32>(&mut self, instr: u32) {
        self.execute_thumb(TOP << 6 | instr & !(thumb_kind(TOP) << 6));
    }

    /// Execute a Thumb instruction that is out of the pipeline.
    #[inline(always)]
    fn execute_thumb(&mut self, instr: u32) {
        let pc = self.gpr[15].wrapping_sub(2);
        // Decode based on bits 15:8
        let bits_15_8 = (instr >> 8) & 0xFF;

        match bits_15_8 >> 5 {
            0b000 => {
                if (bits_15_8 >> 3) == 0b00011 {
                    // Format 2: Add/Subtract
                    self.thumb_add_sub(instr);
                } else {
                    // Format 1: Move shifted register
                    self.thumb_move_shifted(instr);
                }
            }
            0b001 => {
                // Format 3: Move/Compare/Add/Subtract immediate
                self.thumb_imm_ops(instr);
            }
            0b010 => {
                if bits_15_8 >> 2 == 0b010000 {
                    // Format 4: ALU operations
                    self.thumb_alu(instr);
                } else if bits_15_8 >> 2 == 0b010001 {
                    // Format 5: Hi register operations / Branch exchange
                    self.thumb_hi_reg_bx(instr);
                } else if bits_15_8 >> 3 == 0b01001 {
                    // Format 6: PC-relative load
                    self.thumb_pc_relative_load(instr);
                } else {
                    // Format 7/8: Load/Store with register offset
                    self.thumb_load_store_reg(instr);
                }
            }
            0b011 => {
                // Format 9: Load/Store with immediate offset
                self.thumb_load_store_imm(instr);
            }
            0b100 => {
                if bits_15_8 >> 4 == 0b1000 {
                    // Format 10: Load/Store halfword
                    self.thumb_load_store_halfword(instr);
                } else {
                    // Format 11: SP-relative Load/Store
                    self.thumb_sp_relative_load_store(instr);
                }
            }
            0b101 => {
                if bits_15_8 >> 4 == 0b1010 {
                    // Format 12: Load address
                    self.thumb_load_address(instr);
                } else if bits_15_8 == 0b10110000 {
                    // Format 13: Add offset to SP
                    self.thumb_add_offset_sp(instr);
                } else if (bits_15_8 & 0b11110110) == 0b10110100 {
                    // Format 14: Push/Pop registers
                    self.thumb_push_pop(instr);
                } else {
                    log(LogCategory::CPU, LogLevel::Warn, || {
                        format!(
                            "THUMB: Undefined instruction {:04X} at PC={:08X}",
                            instr, pc
                        )
                    });
                    self.handle_undefined();
                    self.cycles += 1;
                }
            }
            0b110 => {
                if bits_15_8 >> 4 == 0b1100 {
                    // Format 15: Multiple Load/Store
                    self.thumb_multiple_load_store(instr);
                } else if bits_15_8 == 0b11011111 {
                    // Format 17: Software Interrupt
                    let imm = instr & 0xFF;
                    self.handle_swi(imm);
                } else if bits_15_8 >> 4 == 0b1101 {
                    // Format 16: Conditional branch
                    self.thumb_conditional_branch(instr);
                } else {
                    log(LogCategory::CPU, LogLevel::Warn, || {
                        format!(
                            "THUMB: Undefined instruction {:04X} at PC={:08X}",
                            instr, pc
                        )
                    });
                    self.handle_undefined();
                    self.cycles += 1;
                }
            }
            0b111 => {
                if bits_15_8 >> 3 == 0b11100 {
                    // Format 18: Unconditional branch
                    self.thumb_unconditional_branch(instr);
                } else {
                    // Format 19: Long branch with link
                    self.thumb_long_branch_link(instr);
                }
            }
            _ => unreachable!(),
        }
    }

    // ---- Thumb Format 1: Move shifted register ----
    #[inline(always)]
    fn thumb_move_shifted(&mut self, instr: u32) {
        let op = (instr >> 11) & 0x3;
        let offset = (instr >> 6) & 0x1F;
        let rs = ((instr >> 3) & 0x7) as usize;
        let rd = (instr & 0x7) as usize;

        let (result, carry) = self.barrel_shift_immediate(self.gpr[rs], op, offset, self.flag_c());

        self.gpr[rd] = result;
        self.set_nz(result);
        self.set_flag(FLAG_C, carry);
    }

    // ---- Thumb Format 2: Add/Subtract ----
    #[inline(always)]
    fn thumb_add_sub(&mut self, instr: u32) {
        let is_immediate = instr & (1 << 10) != 0;
        let is_sub = instr & (1 << 9) != 0;
        let rn_or_imm = ((instr >> 6) & 0x7) as usize;
        let rs = ((instr >> 3) & 0x7) as usize;
        let rd = (instr & 0x7) as usize;

        let op2 = if is_immediate {
            rn_or_imm as u32
        } else {
            self.gpr[rn_or_imm]
        };

        let rs_val = self.gpr[rs];

        let (result, carry, overflow) = if is_sub {
            let (r, b) = rs_val.overflowing_sub(op2);
            let v = ((rs_val ^ op2) & (rs_val ^ r)) >> 31 != 0;
            (r, !b, v)
        } else {
            let (r, c) = rs_val.overflowing_add(op2);
            let v = (!(rs_val ^ op2) & (rs_val ^ r)) >> 31 != 0;
            (r, c, v)
        };

        self.gpr[rd] = result;
        self.set_nz(result);
        self.set_flag(FLAG_C, carry);
        self.set_flag(FLAG_V, overflow);
    }

    // ---- Thumb Format 3: Move/Compare/Add/Subtract immediate ----
    #[inline(always)]
    fn thumb_imm_ops(&mut self, instr: u32) {
        let op = (instr >> 11) & 0x3;
        let rd = ((instr >> 8) & 0x7) as usize;
        let imm = instr & 0xFF;

        match op {
            0b00 => {
                // MOV
                self.gpr[rd] = imm;
                self.set_nz(imm);
            }
            0b01 => {
                // CMP
                let (result, borrow) = self.gpr[rd].overflowing_sub(imm);
                self.set_nz(result);
                self.set_flag(FLAG_C, !borrow);
                let v = ((self.gpr[rd] ^ imm) & (self.gpr[rd] ^ result)) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0b10 => {
                // ADD
                let (result, carry) = self.gpr[rd].overflowing_add(imm);
                let v = (!(self.gpr[rd] ^ imm) & (self.gpr[rd] ^ result)) >> 31 != 0;
                self.gpr[rd] = result;
                self.set_nz(result);
                self.set_flag(FLAG_C, carry);
                self.set_flag(FLAG_V, v);
            }
            0b11 => {
                // SUB
                let (result, borrow) = self.gpr[rd].overflowing_sub(imm);
                let v = ((self.gpr[rd] ^ imm) & (self.gpr[rd] ^ result)) >> 31 != 0;
                self.gpr[rd] = result;
                self.set_nz(result);
                self.set_flag(FLAG_C, !borrow);
                self.set_flag(FLAG_V, v);
            }
            _ => unreachable!(),
        }
    }

    // ---- Thumb Format 4: ALU operations ----
    #[inline(always)]
    fn thumb_alu(&mut self, instr: u32) {
        let op = (instr >> 6) & 0xF;
        let rs = ((instr >> 3) & 0x7) as usize;
        let rd = (instr & 0x7) as usize;

        let a = self.gpr[rd];
        let b = self.gpr[rs];

        match op {
            0x0 => {
                // AND
                let r = a & b;
                self.gpr[rd] = r;
                self.set_nz(r);
            }
            0x1 => {
                // EOR
                let r = a ^ b;
                self.gpr[rd] = r;
                self.set_nz(r);
            }
            0x2 => {
                // LSL
                let (r, c) = self.barrel_shift(a, 0b00, b & 0xFF, self.flag_c());
                self.cycles += 1; // Internal
                self.gpr[rd] = r;
                self.set_nz(r);
                if b & 0xFF != 0 {
                    self.set_flag(FLAG_C, c);
                }
            }
            0x3 => {
                // LSR
                let (r, c) = self.barrel_shift(a, 0b01, b & 0xFF, self.flag_c());
                self.cycles += 1; // Internal
                self.gpr[rd] = r;
                self.set_nz(r);
                if b & 0xFF != 0 {
                    self.set_flag(FLAG_C, c);
                }
            }
            0x4 => {
                // ASR
                let (r, c) = self.barrel_shift(a, 0b10, b & 0xFF, self.flag_c());
                self.cycles += 1; // Internal
                self.gpr[rd] = r;
                self.set_nz(r);
                if b & 0xFF != 0 {
                    self.set_flag(FLAG_C, c);
                }
            }
            0x5 => {
                // ADC
                let c_in = if self.flag_c() { 1u32 } else { 0 };
                let (r1, c1) = a.overflowing_add(b);
                let (r, c2) = r1.overflowing_add(c_in);
                self.gpr[rd] = r;
                self.set_nz(r);
                self.set_flag(FLAG_C, c1 || c2);
                let v = (!(a ^ b) & (a ^ r)) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0x6 => {
                // SBC
                let c_in = if self.flag_c() { 0u32 } else { 1 };
                let (r1, b1) = a.overflowing_sub(b);
                let (r, b2) = r1.overflowing_sub(c_in);
                self.gpr[rd] = r;
                self.set_nz(r);
                self.set_flag(FLAG_C, !(b1 || b2));
                let v = ((a ^ b) & (a ^ r)) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0x7 => {
                // ROR
                let (r, c) = self.barrel_shift(a, 0b11, b & 0xFF, self.flag_c());
                self.cycles += 1; // Internal
                self.gpr[rd] = r;
                self.set_nz(r);
                if b & 0xFF != 0 {
                    self.set_flag(FLAG_C, c);
                }
            }
            0x8 => {
                // TST
                let r = a & b;
                self.set_nz(r);
            }
            0x9 => {
                // NEG
                let (r, borrow) = 0u32.overflowing_sub(b);
                self.gpr[rd] = r;
                self.set_nz(r);
                self.set_flag(FLAG_C, !borrow);
                let v = (b & r) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0xA => {
                // CMP
                let (r, borrow) = a.overflowing_sub(b);
                self.set_nz(r);
                self.set_flag(FLAG_C, !borrow);
                let v = ((a ^ b) & (a ^ r)) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0xB => {
                // CMN
                let (r, carry) = a.overflowing_add(b);
                self.set_nz(r);
                self.set_flag(FLAG_C, carry);
                let v = (!(a ^ b) & (a ^ r)) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0xC => {
                // ORR
                let r = a | b;
                self.gpr[rd] = r;
                self.set_nz(r);
            }
            0xD => {
                // MUL
                let r = a.wrapping_mul(b);
                self.gpr[rd] = r;
                self.set_nz(r);
                self.cycles += multiply_cycles(a, true);
            }
            0xE => {
                // BIC
                let r = a & !b;
                self.gpr[rd] = r;
                self.set_nz(r);
            }
            0xF => {
                // MVN
                let r = !b;
                self.gpr[rd] = r;
                self.set_nz(r);
            }
            _ => unreachable!(),
        }
    }

    // ---- Thumb Format 5: Hi register operations / Branch exchange ----
    #[inline(always)]
    fn thumb_hi_reg_bx(&mut self, instr: u32) {
        let op = (instr >> 8) & 0x3;
        let h1 = (instr >> 7) & 1; // High bit of Rd
        let h2 = (instr >> 6) & 1; // High bit of Rs
        let rs = (((h2 << 3) | ((instr >> 3) & 0x7)) as usize) & 0xF;
        let rd = (((h1 << 3) | (instr & 0x7)) as usize) & 0xF;

        let rs_val = if rs == 15 {
            self.gpr[15].wrapping_add(2) // PC + 4 (Thumb pipeline)
        } else {
            self.gpr[rs]
        };

        let rd_val = if rd == 15 {
            self.gpr[15].wrapping_add(2)
        } else {
            self.gpr[rd]
        };

        match op {
            0b00 => {
                // ADD (no flags)
                let result = rd_val.wrapping_add(rs_val);
                if rd == 15 {
                    self.set_pc(result & !1);
                } else {
                    self.gpr[rd] = result;
                }
            }
            0b01 => {
                // CMP
                let (result, borrow) = rd_val.overflowing_sub(rs_val);
                self.set_nz(result);
                self.set_flag(FLAG_C, !borrow);
                let v = ((rd_val ^ rs_val) & (rd_val ^ result)) >> 31 != 0;
                self.set_flag(FLAG_V, v);
            }
            0b10 => {
                // MOV (no flags)
                if rd == 15 {
                    self.set_pc(rs_val & !1);
                } else {
                    self.gpr[rd] = rs_val;
                }
            }
            0b11 => {
                // BX, or BLX with H1 on ARMv5
                if M::ARMV5 && h1 != 0 {
                    self.gpr[14] = self.gpr[15] | 1;
                }
                self.interwork(rs_val);
            }
            _ => unreachable!(),
        }
    }

    // ---- Thumb Format 6: PC-relative load ----
    #[inline(always)]
    fn thumb_pc_relative_load(&mut self, instr: u32) {
        let rd = ((instr >> 8) & 0x7) as usize;
        let imm = (instr & 0xFF) << 2;
        // PC is word-aligned for this operation
        let addr = (self.gpr[15].wrapping_add(2) & !3).wrapping_add(imm);
        self.gpr[rd] = self.load_word(addr);
        self.cycles += 1; // Internal
    }

    // ---- Thumb Format 7/8: Load/Store with register offset ----
    #[inline(always)]
    fn thumb_load_store_reg(&mut self, instr: u32) {
        let op = (instr >> 10) & 0x3;
        let byte_or_sign = (instr >> 10) & 1;
        let ro = ((instr >> 6) & 0x7) as usize;
        let rb = ((instr >> 3) & 0x7) as usize;
        let rd = (instr & 0x7) as usize;

        let addr = self.gpr[rb].wrapping_add(self.gpr[ro]);

        if instr & (1 << 9) != 0 {
            // Format 8: Sign-extended / halfword
            match (byte_or_sign, instr & (1 << 11) != 0) {
                (0, false) => {
                    // STRH
                    self.store_halfword(addr, self.gpr[rd] as u16);
                }
                (0, true) => {
                    // LDRH
                    self.gpr[rd] = self.load_halfword_rotated(addr);
                    self.cycles += 1; // Internal
                }
                (1, false) => {
                    // LDSB
                    self.gpr[rd] = self.load_byte(addr) as i8 as i32 as u32;
                    self.cycles += 1; // Internal
                }
                (1, true) => {
                    // LDSH
                    self.gpr[rd] = self.load_signed_halfword(addr);
                    self.cycles += 1; // Internal
                }
                _ => unreachable!(),
            }
        } else {
            // Format 7: byte/word
            match op {
                0b00 => {
                    // STR
                    self.store_word(addr, self.gpr[rd]);
                }
                0b01 => {
                    // STRB
                    self.store_byte(addr, self.gpr[rd] as u8);
                }
                0b10 => {
                    // LDR
                    self.gpr[rd] = self.load_word_rotated(addr);
                    self.cycles += 1; // Internal
                }
                0b11 => {
                    // LDRB
                    self.gpr[rd] = self.load_byte(addr) as u32;
                    self.cycles += 1; // Internal
                }
                _ => unreachable!(),
            }
        }
    }

    // ---- Thumb Format 9: Load/Store with immediate offset ----
    #[inline(always)]
    fn thumb_load_store_imm(&mut self, instr: u32) {
        let byte = instr & (1 << 12) != 0;
        let is_load = instr & (1 << 11) != 0;
        let offset = (instr >> 6) & 0x1F;
        let rb = ((instr >> 3) & 0x7) as usize;
        let rd = (instr & 0x7) as usize;

        let addr = if byte {
            self.gpr[rb].wrapping_add(offset)
        } else {
            self.gpr[rb].wrapping_add(offset << 2)
        };

        if is_load {
            if byte {
                self.gpr[rd] = self.load_byte(addr) as u32;
            } else {
                self.gpr[rd] = self.load_word_rotated(addr);
            }
            self.cycles += 1; // Internal
        } else {
            if byte {
                self.store_byte(addr, self.gpr[rd] as u8);
            } else {
                self.store_word(addr, self.gpr[rd]);
            }
        }
    }

    // ---- Thumb Format 10: Load/Store halfword ----
    #[inline(always)]
    fn thumb_load_store_halfword(&mut self, instr: u32) {
        let is_load = instr & (1 << 11) != 0;
        let offset = ((instr >> 6) & 0x1F) << 1;
        let rb = ((instr >> 3) & 0x7) as usize;
        let rd = (instr & 0x7) as usize;

        let addr = self.gpr[rb].wrapping_add(offset);

        if is_load {
            self.gpr[rd] = self.load_halfword_rotated(addr);
            self.cycles += 1; // Internal
        } else {
            self.store_halfword(addr, self.gpr[rd] as u16);
        }
    }

    // ---- Thumb Format 11: SP-relative Load/Store ----
    #[inline(always)]
    fn thumb_sp_relative_load_store(&mut self, instr: u32) {
        let is_load = instr & (1 << 11) != 0;
        let rd = ((instr >> 8) & 0x7) as usize;
        let imm = (instr & 0xFF) << 2;

        let addr = self.gpr[13].wrapping_add(imm); // SP + offset

        if is_load {
            self.gpr[rd] = self.load_word_rotated(addr);
            self.cycles += 1; // Internal
        } else {
            self.store_word(addr, self.gpr[rd]);
        }
    }

    // ---- Thumb Format 12: Load address ----
    #[inline(always)]
    fn thumb_load_address(&mut self, instr: u32) {
        let use_sp = instr & (1 << 11) != 0;
        let rd = ((instr >> 8) & 0x7) as usize;
        let imm = (instr & 0xFF) << 2;

        if use_sp {
            self.gpr[rd] = self.gpr[13].wrapping_add(imm);
        } else {
            // PC-relative: PC is word-aligned
            self.gpr[rd] = (self.gpr[15].wrapping_add(2) & !3).wrapping_add(imm);
        }
    }

    // ---- Thumb Format 13: Add offset to SP ----
    #[inline(always)]
    fn thumb_add_offset_sp(&mut self, instr: u32) {
        let negative = instr & (1 << 7) != 0;
        let imm = (instr & 0x7F) << 2;

        if negative {
            self.gpr[13] = self.gpr[13].wrapping_sub(imm);
        } else {
            self.gpr[13] = self.gpr[13].wrapping_add(imm);
        }
    }

    // ---- Thumb Format 14: Push/Pop registers ----
    fn thumb_push_pop(&mut self, instr: u32) {
        let is_pop = instr & (1 << 11) != 0;
        let listed = instr & 0xFF;
        // Bit 8: also push LR, or pop PC
        let list = match (listed, instr & (1 << 8) != 0, is_pop) {
            // An empty list transfers R15, and moves SP as if all were there
            (0, false, _) => 1 << 15,
            (_, false, _) => listed,
            (_, true, false) => listed | 1 << 14,
            (_, true, true) => listed | 1 << 15,
        };
        let size = if listed == 0 && list == 1 << 15 && instr & (1 << 8) == 0 {
            0x40
        } else {
            list.count_ones() * 4
        };

        if is_pop {
            let base = self.gpr[13];
            self.gpr[13] = base.wrapping_add(size);
            self.thumb_load_list(base, list);
        } else {
            let base = self.gpr[13].wrapping_sub(size);
            self.gpr[13] = base;
            self.thumb_store_list(base, list);
        }
    }

    // ---- Thumb Format 15: Multiple Load/Store ----
    fn thumb_multiple_load_store(&mut self, instr: u32) {
        let is_load = instr & (1 << 11) != 0;
        let rb = ((instr >> 8) & 0x7) as usize;
        // An empty list transfers R15, and moves the base as if all were there
        let (list, count) = match instr & 0xFF {
            0 => (1 << 15, 16),
            list => (list, list.count_ones()),
        };
        let base = self.gpr[rb];
        let written_back = base.wrapping_add(count * 4);
        if is_load {
            // A loaded value wins over the write-back
            self.gpr[rb] = written_back;
            self.thumb_load_list(base, list);
        } else {
            // The base changes after the first store, on ARMv5 after all
            if list.trailing_zeros() as usize != rb && !M::ARMV5 {
                self.gpr[rb] = written_back;
            }
            self.thumb_store_list(base, list);
            self.gpr[rb] = written_back;
        }
    }

    /// Load the registers in `list` from `addr` on
    fn thumb_load_list(&mut self, mut addr: u32, list: u32) {
        let mut access = Access::Data;
        for register in (0..16).filter(|register| list & (1 << register) != 0) {
            let value = self.load_words(addr, access);
            access = Access::SequentialData;
            if register == 15 {
                // Stays in Thumb state, but not on ARMv5
                if M::ARMV5 {
                    self.interwork(value);
                } else {
                    self.set_pc(value & !1);
                }
            } else {
                self.gpr[register] = value;
            }
            addr = addr.wrapping_add(4);
        }
        self.cycles += 1; // Internal
    }

    /// Store the registers in `list` from `addr` on
    fn thumb_store_list(&mut self, mut addr: u32, list: u32) {
        let mut access = Access::Data;
        for register in (0..16).filter(|register| list & (1 << register) != 0) {
            let value = self.register_late(register);
            self.store_words(addr, value, access);
            access = Access::SequentialData;
            addr = addr.wrapping_add(4);
        }
    }

    // ---- Thumb Format 16: Conditional branch ----
    #[inline(always)]
    fn thumb_conditional_branch(&mut self, instr: u32) {
        let cond = (instr >> 8) & 0xF;

        if !self.check_condition(cond) {
            return;
        }

        let offset = ((instr & 0xFF) as i8 as i32) << 1;
        let target = (self.gpr[15] as i32).wrapping_add(offset).wrapping_add(2) as u32;
        self.set_pc(target);
    }

    // ---- Thumb Format 18: Unconditional branch ----
    #[inline(always)]
    fn thumb_unconditional_branch(&mut self, instr: u32) {
        // 11-bit signed offset, shifted left 1
        let offset = ((instr & 0x7FF) << 21) as i32 >> 20;
        let target = (self.gpr[15] as i32).wrapping_add(offset).wrapping_add(2) as u32;
        self.set_pc(target);
    }

    // ---- Thumb Format 19: Long branch with link (two-instruction sequence) ----
    #[inline(always)]
    fn thumb_long_branch_link(&mut self, instr: u32) {
        let h = (instr >> 11) & 0x1;

        if M::ARMV5 && (instr >> 11) & 0x1F == 0b11101 {
            // BLX: the second half, to ARM code
            let offset = (instr & 0x7FF) << 1;
            let next_instr_addr = self.gpr[15];
            let target = self.gpr[14].wrapping_add(offset) & !3;
            self.gpr[14] = next_instr_addr | 1;
            self.cpsr &= !FLAG_T;
            self.set_pc(target);
        } else if h == 0 {
            // First instruction: LR = PC + (offset << 12)
            let offset = ((instr & 0x7FF) << 21) as i32 >> 9; // sign-extend and shift left 12
            self.gpr[14] = (self.gpr[15] as i32).wrapping_add(offset).wrapping_add(2) as u32;
        } else {
            // Second instruction: temp = next instruction address; PC = LR + (offset << 1); LR = temp | 1
            let offset = (instr & 0x7FF) << 1;
            let next_instr_addr = self.gpr[15]; // Already advanced by 2
            let target = self.gpr[14].wrapping_add(offset);
            self.gpr[14] = next_instr_addr | 1; // Set bit 0 to indicate Thumb
            self.set_pc(target & !1);
        }
    }
}

// =============================================================================
// Tests
// =============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple test memory: 64KB flat space
    struct TestMemory {
        data: Vec<u8>,
    }

    impl TestMemory {
        fn new() -> Self {
            Self {
                data: vec![0; 0x10000],
            }
        }

        /// A few bytes, for a test that makes many of them
        fn small() -> Self {
            Self { data: vec![0; 256] }
        }

        fn write_word_at(&mut self, addr: u32, val: u32) {
            let a = addr as usize;
            if a + 3 < self.data.len() {
                self.data[a] = val as u8;
                self.data[a + 1] = (val >> 8) as u8;
                self.data[a + 2] = (val >> 16) as u8;
                self.data[a + 3] = (val >> 24) as u8;
            }
        }

        fn write_halfword_at(&mut self, addr: u32, val: u16) {
            let a = addr as usize;
            if a + 1 < self.data.len() {
                self.data[a] = val as u8;
                self.data[a + 1] = (val >> 8) as u8;
            }
        }
    }

    impl MemoryArm7 for TestMemory {
        fn read_byte(&self, addr: u32) -> u8 {
            let a = (addr as usize) % self.data.len();
            self.data[a]
        }

        fn read_halfword(&self, addr: u32) -> u16 {
            let a = ((addr & !1) as usize) % self.data.len();
            u16::from_le_bytes([self.data[a], self.data[a + 1]])
        }

        fn read_word(&self, addr: u32) -> u32 {
            let a = ((addr & !3) as usize) % self.data.len();
            u32::from_le_bytes([
                self.data[a],
                self.data[a + 1],
                self.data[a + 2],
                self.data[a + 3],
            ])
        }

        fn write_byte(&mut self, addr: u32, val: u8) {
            let a = (addr as usize) % self.data.len();
            self.data[a] = val;
        }

        fn write_halfword(&mut self, addr: u32, val: u16) {
            let a = ((addr & !1) as usize) % self.data.len();
            let bytes = val.to_le_bytes();
            self.data[a] = bytes[0];
            self.data[a + 1] = bytes[1];
        }

        fn write_word(&mut self, addr: u32, val: u32) {
            let a = ((addr & !3) as usize) % self.data.len();
            let bytes = val.to_le_bytes();
            self.data[a] = bytes[0];
            self.data[a + 1] = bytes[1];
            self.data[a + 2] = bytes[2];
            self.data[a + 3] = bytes[3];
        }
    }

    fn make_cpu() -> Arm7Tdmi<TestMemory> {
        Arm7Tdmi::new(TestMemory::new())
    }

    /// Execute the instruction at the PC, which has been written just now and
    /// is not in the pipeline
    fn step_written(cpu: &mut Arm7Tdmi<TestMemory>) {
        cpu.set_pc(cpu.pc());
        cpu.step();
    }

    /// The same memory for an ARMv5TE with a coprocessor register
    struct V5Memory {
        mem: TestMemory,
        cp15: u32,
    }

    impl MemoryArm7 for V5Memory {
        const ARMV5: bool = true;

        fn coprocessor_read(&mut self, cp: u32, _: u32, crn: u32, _: u32, _: u32) -> Option<u32> {
            (cp == 15 && crn == 1).then_some(self.cp15)
        }

        fn coprocessor_write(&mut self, cp: u32, _: u32, crn: u32, _: u32, _: u32, v: u32) -> bool {
            if cp == 15 && crn == 1 {
                self.cp15 = v;
            }
            cp == 15
        }

        fn read_byte(&self, addr: u32) -> u8 {
            self.mem.read_byte(addr)
        }
        fn read_halfword(&self, addr: u32) -> u16 {
            self.mem.read_halfword(addr)
        }
        fn read_word(&self, addr: u32) -> u32 {
            self.mem.read_word(addr)
        }
        fn write_byte(&mut self, addr: u32, val: u8) {
            self.mem.write_byte(addr, val)
        }
        fn write_halfword(&mut self, addr: u32, val: u16) {
            self.mem.write_halfword(addr, val)
        }
        fn write_word(&mut self, addr: u32, val: u32) {
            self.mem.write_word(addr, val)
        }
    }

    /// An ARMv5 CPU that runs `program` from $100 in ARM state
    fn v5_cpu(program: &[u32]) -> Arm7Tdmi<V5Memory> {
        let mut mem = TestMemory::new();
        for (i, &word) in program.iter().enumerate() {
            mem.write_word_at(0x100 + 4 * i as u32, word);
        }
        let mut cpu = Arm7Tdmi::new(V5Memory { mem, cp15: 0 });
        cpu.gpr[15] = 0x100;
        cpu
    }

    #[test]
    fn armv5_clz_qadd_and_dsp_multiply() {
        let mut cpu = v5_cpu(&[
            0xE16F_1F12, // clz r1, r2
            0xE103_4055, // qadd r4, r5, r3
            0xE166_0088, // smulbb r6, r8, r0
            0xE1A0_0000, // nop
        ]);
        cpu.gpr[2] = 0x0000_8000;
        cpu.gpr[3] = 1;
        cpu.gpr[5] = 0x7FFF_FFFF;
        cpu.gpr[0] = 0xFFFF_FFFE; // -2 in the low half
        cpu.gpr[8] = 0x0001_0003; // 3 in the low half
        for _ in 0..3 {
            cpu.step();
        }
        assert_eq!(cpu.gpr[1], 16);
        assert_eq!(cpu.gpr[4], 0x7FFF_FFFF);
        assert_ne!(cpu.cpsr & FLAG_Q, 0);
        assert_eq!(cpu.gpr[6] as i32, -6);
    }

    #[test]
    fn armv5_blx_and_loads_to_pc_switch_state() {
        // blx +8 (to $10C, Thumb), with H set: $10A + 2
        let mut cpu = v5_cpu(&[0xFB00_0000]);
        cpu.step();
        assert!(cpu.is_thumb());
        assert_eq!(cpu.gpr[15], 0x10A);
        assert_eq!(cpu.gpr[14], 0x104);

        // ldr pc, [r0] with bit 0 set goes to Thumb; ARMv4 would not
        let mut cpu = v5_cpu(&[0xE590_F000]);
        cpu.gpr[0] = 0x200;
        cpu.memory.mem.write_word_at(0x200, 0x301);
        cpu.step();
        assert!(cpu.is_thumb());
        assert_eq!(cpu.gpr[15], 0x300);

        // Thumb blx r1 back to ARM
        cpu.memory.mem.write_halfword_at(0x300, 0x4788);
        cpu.gpr[1] = 0x400;
        cpu.step();
        assert!(!cpu.is_thumb());
        assert_eq!(cpu.gpr[15], 0x400);
        assert_eq!(cpu.gpr[14], 0x303);
    }

    #[test]
    fn armv5_halfwords_and_stored_base_differ_from_armv4() {
        let mut cpu = v5_cpu(&[
            0xE1D0_10B1, // ldrh r1, [r0, #1]
            0xE8A9_0201, // stmia r9!, {r0, r9}
        ]);
        cpu.gpr[0] = 0x800;
        cpu.gpr[9] = 0x900;
        cpu.memory.mem.write_word_at(0x800, 0x1234);
        cpu.step();
        cpu.step();
        assert_eq!(cpu.gpr[1], 0x1234);
        assert_eq!(cpu.memory.read_word(0x904), 0x900);
        assert_eq!(cpu.gpr[9], 0x908);
    }

    #[test]
    fn armv5_ldrd_strd_and_coprocessor() {
        let mut cpu = v5_cpu(&[
            0xE1C0_20F0, // strd r2, r3, [r0]
            0xE1C0_40D0, // ldrd r4, r5, [r0]
            0xEE01_6F10, // mcr p15, 0, r6, c1, c0, 0
            0xEE11_7F10, // mrc p15, 0, r7, c1, c0, 0
        ]);
        cpu.gpr[0] = 0x800;
        cpu.gpr[2] = 0x1111_1111;
        cpu.gpr[3] = 0x2222_2222;
        cpu.gpr[6] = 0x0005_2078;
        for _ in 0..4 {
            cpu.step();
        }
        assert_eq!((cpu.gpr[4], cpu.gpr[5]), (0x1111_1111, 0x2222_2222));
        assert_eq!(cpu.gpr[7], 0x0005_2078);

        // On the GBA's ARMv4, a load to PC stays in ARM state
        let mut cpu = make_cpu();
        cpu.memory.write_word_at(0, 0xE590_F000); // ldr pc, [r0]
        cpu.gpr[0] = 0x200;
        cpu.memory.write_word_at(0x200, 0x301);
        cpu.step();
        assert!(!cpu.is_thumb());
        assert_eq!(cpu.gpr[15], 0x300);
    }

    // Helper to encode ARM instructions
    fn arm_encode_dp(cond: u32, opcode: u32, s: bool, rn: u32, rd: u32, op2: u32) -> u32 {
        (cond << 28)
            | (opcode << 21)
            | (if s { 1 << 20 } else { 0 })
            | (rn << 16)
            | (rd << 12)
            | op2
    }

    fn arm_encode_imm(
        cond: u32,
        opcode: u32,
        s: bool,
        rn: u32,
        rd: u32,
        rotate: u32,
        imm: u32,
    ) -> u32 {
        (cond << 28)
            | (0b001 << 25)
            | (opcode << 21)
            | (if s { 1 << 20 } else { 0 })
            | (rn << 16)
            | (rd << 12)
            | (rotate << 8)
            | (imm & 0xFF)
    }

    #[test]
    fn test_initial_state() {
        let cpu = make_cpu();
        assert_eq!(cpu.cpsr & MODE_MASK, MODE_SUPERVISOR);
        assert!(cpu.cpsr & FLAG_I != 0); // IRQ disabled
        assert!(cpu.cpsr & FLAG_F != 0); // FIQ disabled
        assert!(cpu.cpsr & FLAG_T == 0); // ARM mode
        assert_eq!(cpu.gpr[15], 0); // PC at reset vector
    }

    #[test]
    fn test_reset() {
        let mut cpu = make_cpu();
        cpu.gpr[0] = 0x42;
        cpu.gpr[15] = 0x1000;
        cpu.cycles = 999;
        cpu.reset();
        assert_eq!(cpu.gpr[0], 0);
        assert_eq!(cpu.gpr[15], 0);
        assert_eq!(cpu.cycles, 0);
        assert_eq!(cpu.cpsr & MODE_MASK, MODE_SUPERVISOR);
    }

    #[test]
    fn test_condition_codes() {
        let cpu = make_cpu();

        // AL always passes
        assert!(cpu.check_condition(COND_AL));

        // EQ requires Z
        assert!(!cpu.check_condition(COND_EQ));
        assert!(!cpu.check_condition(COND_MI));
    }

    #[test]
    fn test_arm_mov_immediate() {
        let mut cpu = make_cpu();
        // MOV R0, #42 (AL condition)
        let instr = arm_encode_imm(COND_AL, 0xD, false, 0, 0, 0, 42);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 42);
    }

    #[test]
    fn test_arm_movs_sets_flags() {
        let mut cpu = make_cpu();
        // MOVS R0, #0 (should set Z flag)
        let instr = arm_encode_imm(COND_AL, 0xD, true, 0, 0, 0, 0);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0);
        assert!(cpu.flag_z());
        assert!(!cpu.flag_n());
    }

    #[test]
    fn test_arm_add() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 10;
        cpu.gpr[2] = 20;
        // ADD R0, R1, R2
        let instr = arm_encode_dp(COND_AL, 0x4, false, 1, 0, 2);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 30);
    }

    #[test]
    fn test_arm_adds_overflow() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0x7FFFFFFF; // Max positive i32
                                 // ADDS R0, R1, #1
        let instr = arm_encode_imm(COND_AL, 0x4, true, 1, 0, 0, 1);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0x80000000);
        assert!(cpu.flag_n()); // Result is negative
        assert!(cpu.flag_v()); // Overflow occurred
        assert!(!cpu.flag_z());
    }

    #[test]
    fn test_arm_sub() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 50;
        // SUB R0, R1, #20
        let instr = arm_encode_imm(COND_AL, 0x2, false, 1, 0, 0, 20);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 30);
    }

    #[test]
    fn test_arm_and() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0xFF;
        cpu.gpr[2] = 0x0F;
        // AND R0, R1, R2
        let instr = arm_encode_dp(COND_AL, 0x0, false, 1, 0, 2);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0x0F);
    }

    #[test]
    fn test_arm_orr() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0xF0;
        cpu.gpr[2] = 0x0F;
        // ORR R0, R1, R2
        let instr = arm_encode_dp(COND_AL, 0xC, false, 1, 0, 2);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0xFF);
    }

    #[test]
    fn test_arm_cmp() {
        let mut cpu = make_cpu();
        cpu.gpr[0] = 42;
        // CMP R0, #42 (should set Z)
        let instr = arm_encode_imm(COND_AL, 0xA, true, 0, 0, 0, 42);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert!(cpu.flag_z());
        assert!(!cpu.flag_n());
        assert!(cpu.flag_c()); // No borrow
    }

    #[test]
    fn test_arm_branch() {
        let mut cpu = make_cpu();
        // B +8 (PC-relative, offset in words: 0x000002 → jumps forward 8 bytes from PC+8)
        // B instruction: cond=AL, 101, L=0, offset=0x000000
        // Target = PC+8 + offset*4 = 0+8+0 = 8 (but we need to encode the offset)
        // Let's jump to address 0x10: offset = (0x10 - (0+8)) / 4 = 2
        let instr: u32 = 0xEA000002; // B PC+8+8 = B to 0x10
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[15], 0x10);
    }

    #[test]
    fn test_arm_branch_link() {
        let mut cpu = make_cpu();
        // BL to +16: offset = (16 - 8) / 4 = 2
        let instr: u32 = 0xEB000002; // BL to 0x10
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[15], 0x10);
        assert_eq!(cpu.gpr[14], 4); // LR = next instruction after BL
    }

    #[test]
    fn test_arm_bx_to_thumb() {
        let mut cpu = make_cpu();
        cpu.gpr[0] = 0x101; // Bit 0 set = switch to Thumb
                            // BX R0: 0xE12FFF10
        let instr: u32 = 0xE12FFF10;
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert!(cpu.is_thumb());
        assert_eq!(cpu.gpr[15], 0x100);
    }

    #[test]
    fn test_arm_ldr_str() {
        let mut cpu = make_cpu();

        // First store a value: MOV R0, #0x42
        let mov = arm_encode_imm(COND_AL, 0xD, false, 0, 0, 0, 0x42);
        cpu.memory.write_word_at(0, mov);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[0], 0x42);

        // MOV R1, #0x80 (base address)
        let mov2 = arm_encode_imm(COND_AL, 0xD, false, 0, 1, 0, 0x80);
        cpu.memory.write_word_at(4, mov2);
        step_written(&mut cpu);

        // STR R0, [R1] (store R0 at addr in R1)
        // STR: cond=AL, 01, I=0, P=1, U=1, B=0, W=0, L=0, Rn=1, Rd=0, offset=0
        let str_instr: u32 = 0xE5810000;
        cpu.memory.write_word_at(8, str_instr);
        step_written(&mut cpu);

        // Verify memory
        assert_eq!(cpu.memory.read_word(0x80), 0x42);

        // LDR R2, [R1] (load from addr in R1 to R2)
        let ldr_instr: u32 = 0xE5912000;
        cpu.memory.write_word_at(12, ldr_instr);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[2], 0x42);
    }

    #[test]
    fn test_arm_multiply() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 6;
        cpu.gpr[2] = 7;
        // MUL R0, R1, R2: 0xE0000291
        let instr: u32 = 0xE0000291;
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 42);
    }

    #[test]
    fn test_arm_conditional_skip() {
        let mut cpu = make_cpu();
        // Ensure Z flag is clear
        cpu.cpsr &= !FLAG_Z;
        // MOVEQ R0, #99 (should be skipped because Z is clear)
        let instr = arm_encode_imm(COND_EQ, 0xD, false, 0, 0, 0, 99);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0); // Should not have changed
    }

    #[test]
    fn test_mode_switch() {
        let mut cpu = make_cpu();
        // Start in Supervisor
        assert_eq!(cpu.current_mode(), ProcessorMode::Supervisor);

        // Set SP in Supervisor mode
        cpu.gpr[13] = 0x1000;

        // Switch to IRQ mode
        cpu.switch_mode(ProcessorMode::Irq);
        assert_eq!(cpu.current_mode(), ProcessorMode::Irq);

        // Set SP in IRQ mode
        cpu.gpr[13] = 0x2000;

        // Switch back to Supervisor
        cpu.switch_mode(ProcessorMode::Supervisor);
        assert_eq!(cpu.gpr[13], 0x1000); // SP should be restored

        // Switch to IRQ again
        cpu.switch_mode(ProcessorMode::Irq);
        assert_eq!(cpu.gpr[13], 0x2000); // IRQ SP should be restored
    }

    #[test]
    fn test_barrel_shift_lsl() {
        let cpu = make_cpu();
        let (result, carry) = cpu.barrel_shift(0x80000001, 0b00, 1, false);
        assert_eq!(result, 0x00000002);
        assert!(carry); // Bit 31 shifted out
    }

    #[test]
    fn test_barrel_shift_lsr() {
        let cpu = make_cpu();
        let (result, carry) = cpu.barrel_shift(0x80000002, 0b01, 1, false);
        assert_eq!(result, 0x40000001);
        assert!(!carry); // Bit 0 shifted out was 0
    }

    #[test]
    fn test_barrel_shift_asr() {
        let cpu = make_cpu();
        // ASR preserves sign
        let (result, _) = cpu.barrel_shift(0x80000000, 0b10, 1, false);
        assert_eq!(result, 0xC0000000); // Sign bit preserved
    }

    #[test]
    fn test_barrel_shift_ror() {
        let cpu = make_cpu();
        let (result, _) = cpu.barrel_shift(0x00000001, 0b11, 1, false);
        assert_eq!(result, 0x80000000);
    }

    #[test]
    fn test_thumb_mov_immediate() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T; // Switch to Thumb mode

        // MOV R0, #42 → 0x202A
        let instr: u16 = 0x202A;
        cpu.memory.write_halfword_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 42);
    }

    #[test]
    fn test_thumb_add_registers() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;
        cpu.gpr[1] = 10;
        cpu.gpr[2] = 20;

        // ADD R0, R1, R2 (Format 2) → 0x1888
        let instr: u16 = 0x1888;
        cpu.memory.write_halfword_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 30);
    }

    #[test]
    fn test_thumb_push_pop() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;
        cpu.gpr[13] = 0x100; // SP

        cpu.gpr[0] = 0xAA;
        cpu.gpr[1] = 0xBB;

        // PUSH {R0, R1} → 0xB403
        let push: u16 = 0xB403;
        cpu.memory.write_halfword_at(0, push);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[13], 0xF8); // SP decremented by 8

        cpu.gpr[0] = 0;
        cpu.gpr[1] = 0;

        // POP {R0, R1} → 0xBC03
        let pop: u16 = 0xBC03;
        cpu.memory.write_halfword_at(2, pop);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[0], 0xAA);
        assert_eq!(cpu.gpr[1], 0xBB);
        assert_eq!(cpu.gpr[13], 0x100); // SP restored
    }

    #[test]
    fn test_thumb_conditional_branch() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;

        // Set Z flag
        cpu.cpsr |= FLAG_Z;

        // BEQ +4 → 0xD002 (cond=0, offset=2 → target = PC+4+4 = PC+8)
        let instr: u16 = 0xD002;
        cpu.memory.write_halfword_at(0, instr);
        cpu.step();
        // Should have branched: target = (PC+2) + signed_offset*2 + 2
        // PC was 0, after advance = 2, offset = 2*2=4, + 2 = 8
        assert_eq!(cpu.gpr[15], 8);
    }

    #[test]
    fn test_thumb_unconditional_branch() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;

        // B +16 → offset = (16 - 4) / 2 = 6 → 0xE006
        let instr: u16 = 0xE006;
        cpu.memory.write_halfword_at(0, instr);
        cpu.step();
        // target = PC(2) + 6*2 + 2 = 16
        assert_eq!(cpu.gpr[15], 16);
    }

    #[test]
    fn test_arm_ldm_stm() {
        let mut cpu = make_cpu();
        cpu.gpr[0] = 0x11;
        cpu.gpr[1] = 0x22;
        cpu.gpr[2] = 0x33;
        cpu.gpr[4] = 0x200; // Base address

        // STMIA R4!, {R0, R1, R2} → 0xE8A40007
        let stm: u32 = 0xE8A40007;
        cpu.memory.write_word_at(0, stm);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[4], 0x20C); // Write-back
        assert_eq!(cpu.memory.read_word(0x200), 0x11);
        assert_eq!(cpu.memory.read_word(0x204), 0x22);
        assert_eq!(cpu.memory.read_word(0x208), 0x33);

        // Clear registers
        cpu.gpr[0] = 0;
        cpu.gpr[1] = 0;
        cpu.gpr[2] = 0;
        cpu.gpr[4] = 0x200;

        // LDMIA R4!, {R0, R1, R2} → 0xE8B40007
        let ldm: u32 = 0xE8B40007;
        cpu.memory.write_word_at(4, ldm);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[0], 0x11);
        assert_eq!(cpu.gpr[1], 0x22);
        assert_eq!(cpu.gpr[2], 0x33);
    }

    #[test]
    fn test_arm_mvn() {
        let mut cpu = make_cpu();
        // MVN R0, #0 → R0 = 0xFFFFFFFF
        let instr = arm_encode_imm(COND_AL, 0xF, false, 0, 0, 0, 0);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0xFFFFFFFF);
    }

    #[test]
    fn test_arm_bic() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0xFF;
        // BIC R0, R1, #0x0F → R0 = 0xF0
        let instr = arm_encode_imm(COND_AL, 0xE, false, 1, 0, 0, 0x0F);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0xF0);
    }

    #[test]
    fn test_arm_eor() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0xFF;
        cpu.gpr[2] = 0x0F;
        // EOR R0, R1, R2
        let instr = arm_encode_dp(COND_AL, 0x1, false, 1, 0, 2);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0xF0);
    }

    #[test]
    fn test_arm_rsb() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 10;
        // RSB R0, R1, #30 → R0 = 30 - 10 = 20
        let instr = arm_encode_imm(COND_AL, 0x3, false, 1, 0, 0, 30);
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 20);
    }

    #[test]
    fn test_arm_swap() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0x100; // address
        cpu.gpr[2] = 0xAA; // value to write
        cpu.memory.write_word_at(0x100, 0xBB); // existing value

        // SWP R0, R2, [R1]: 0xE1010092
        let instr: u32 = 0xE1010092;
        cpu.memory.write_word_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 0xBB); // Old value read
        assert_eq!(cpu.memory.read_word(0x100), 0xAA); // New value written
    }

    #[test]
    fn test_arm_mrs_msr() {
        let mut cpu = make_cpu();

        // MRS R0, CPSR: 0xE10F0000
        let mrs: u32 = 0xE10F0000;
        cpu.memory.write_word_at(0, mrs);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[0], cpu.cpsr);

        // Set some flags via MSR
        cpu.gpr[1] = cpu.cpsr | FLAG_Z | FLAG_C;
        // MSR CPSR_f, R1 (flags only): 0xE128F001
        let msr: u32 = 0xE128F001;
        cpu.memory.write_word_at(4, msr);
        step_written(&mut cpu);
        assert!(cpu.flag_z());
        assert!(cpu.flag_c());
    }

    #[test]
    fn test_arm_halfword_load_store() {
        let mut cpu = make_cpu();
        cpu.gpr[1] = 0x100;
        cpu.gpr[0] = 0x1234;

        // STRH R0, [R1]: 0xE1C100B0
        let strh: u32 = 0xE1C100B0;
        cpu.memory.write_word_at(0, strh);
        step_written(&mut cpu);
        assert_eq!(cpu.memory.read_halfword(0x100), 0x1234);

        // LDRH R2, [R1]: 0xE1D120B0
        let ldrh: u32 = 0xE1D120B0;
        cpu.memory.write_word_at(4, ldrh);
        step_written(&mut cpu);
        assert_eq!(cpu.gpr[2], 0x1234);
    }

    #[test]
    fn test_thumb_cycles() {
        // Instructions at $1000 with r0 = $100 and r1 = $12345, and cycles
        // from the ARM7TDMI data sheet
        for (instr, cycles) in [
            (0x1840u16, 1), // ADD r0,r0,r1
            (0x4088, 2),    // LSL r0,r1
            (0x4348, 3),    // MUL r0,r1: the multiplier is r0
            (0x4341, 4),    // MUL r1,r0
            (0x6802, 3),    // LDR r2,[r0]
            (0x6002, 2),    // STR r2,[r0]
            (0xC80E, 5),    // LDMIA r0!,{r1-r3}
            (0xC00E, 4),    // STMIA r0!,{r1-r3}
            (0xE000, 3),    // B
            (0x4708, 3),    // BX r1
            (0x4687, 3),    // MOV pc,r0
        ] {
            let mut cpu = make_cpu();
            cpu.cpsr |= FLAG_T;
            cpu.gpr[0] = 0x100;
            cpu.gpr[1] = 0x12345;
            cpu.memory.write_halfword_at(0x1000, instr);
            cpu.set_pc(0x1000);
            cpu.fill_pipeline();
            cpu.cycles = 0;
            cpu.step();
            cpu.fill_pipeline();
            assert_eq!(cpu.cycles, cycles, "{instr:04X}");
        }
    }

    #[test]
    fn test_thumb_add_to_pc() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;
        cpu.gpr[0] = 0x20;
        cpu.gpr[15] = 0x1000;
        cpu.memory.write_halfword_at(0x1000, 0x4487); // ADD pc,r0
        cpu.step();
        assert_eq!(cpu.gpr[15], 0x1024);
    }

    #[test]
    fn test_thumb_lsl() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;
        cpu.gpr[1] = 1;

        // LSL R0, R1, #4 → 0x0108
        let instr: u16 = 0x0108;
        cpu.memory.write_halfword_at(0, instr);
        cpu.step();
        assert_eq!(cpu.gpr[0], 16);
    }

    #[test]
    fn test_thumb_cmp() {
        let mut cpu = make_cpu();
        cpu.cpsr |= FLAG_T;
        cpu.gpr[0] = 42;

        // CMP R0, #42 → 0x282A
        let instr: u16 = 0x282A;
        cpu.memory.write_halfword_at(0, instr);
        cpu.step();
        assert!(cpu.flag_z());
    }

    #[test]
    fn test_fiq_handler() {
        let mut cpu = make_cpu();
        cpu.gpr[15] = 0x1000;
        cpu.cpsr = 0x10; // User mode, ARM state

        cpu.handle_fiq();

        // Should have switched to FIQ mode
        assert_eq!(cpu.current_mode(), ProcessorMode::Fiq);
        // Should have jumped to FIQ vector
        assert_eq!(cpu.gpr[15], VECTOR_FIQ);
        // IRQ and FIQ should be disabled
        assert!(cpu.cpsr & FLAG_I != 0);
        assert!(cpu.cpsr & FLAG_F != 0);
        // Should be in ARM state
        assert!(cpu.cpsr & FLAG_T == 0);
    }

    #[test]
    fn test_prefetch_abort_handler() {
        let mut cpu = make_cpu();
        cpu.gpr[15] = 0x2000;
        cpu.cpsr = 0x10; // User mode, ARM state
        let old_cpsr = cpu.cpsr;

        cpu.handle_prefetch_abort();

        // Should have switched to Abort mode
        assert_eq!(cpu.current_mode(), ProcessorMode::Abort);
        // Should have jumped to Prefetch Abort vector
        assert_eq!(cpu.gpr[15], VECTOR_PREFETCH_ABORT);
        // SPSR should save old CPSR
        assert_eq!(cpu.get_spsr(), old_cpsr);
        // LR should be the address of the instruction + 4
        assert_eq!(cpu.gpr[14], 0x2000 + 4);
        // IRQ should be disabled
        assert!(cpu.cpsr & FLAG_I != 0);
        // Should be in ARM state
        assert!(cpu.cpsr & FLAG_T == 0);
    }

    #[test]
    fn test_data_abort_handler() {
        let mut cpu = make_cpu();
        cpu.gpr[15] = 0x3000;
        cpu.cpsr = 0x10; // User mode, ARM state
        let old_cpsr = cpu.cpsr;

        let before = cpu.get_state();
        cpu.handle_data_abort(0xE1A0_0000, &before);

        // Should have switched to Abort mode
        assert_eq!(cpu.current_mode(), ProcessorMode::Abort);
        // Should have jumped to Data Abort vector
        assert_eq!(cpu.gpr[15], VECTOR_DATA_ABORT);
        // SPSR should save old CPSR
        assert_eq!(cpu.get_spsr(), old_cpsr);
        // LR should be the address of the instruction + 8
        assert_eq!(cpu.gpr[14], 0x3000 + 8);
        // IRQ should be disabled
        assert!(cpu.cpsr & FLAG_I != 0);
        // Should be in ARM state
        assert!(cpu.cpsr & FLAG_T == 0);
    }

    #[test]
    fn test_exception_handlers_preserve_banked_registers() {
        let mut cpu = make_cpu();

        // Start in User mode
        cpu.cpsr = 0x10; // User mode
        cpu.switch_mode(ProcessorMode::User);

        // Set up user mode registers
        cpu.gpr[13] = 0x1000; // User SP
        cpu.gpr[14] = 0x2000; // User LR
        cpu.gpr[0] = 0xAAAA; // General register for testing

        // Take a FIQ exception (this will modify R14 with return address)
        cpu.handle_fiq();

        // Verify we're in FIQ mode
        assert_eq!(cpu.current_mode(), ProcessorMode::Fiq);

        // Set FIQ mode banked registers
        cpu.gpr[13] = 0x3000; // FIQ SP
        cpu.gpr[14] = 0x4000; // FIQ LR (override exception handler's value)
        cpu.gpr[8] = 0xBBBB; // FIQ has banked R8-R14

        // Switch back to user mode using proper API
        cpu.switch_mode(ProcessorMode::User);

        // User mode registers should be preserved
        assert_eq!(cpu.gpr[13], 0x1000);
        assert_eq!(cpu.gpr[14], 0x2000);
        assert_eq!(cpu.gpr[0], 0xAAAA);

        // R8 should be different from what we set in FIQ mode
        assert_ne!(cpu.gpr[8], 0xBBBB);

        // Switch back to FIQ to verify its registers are preserved
        cpu.switch_mode(ProcessorMode::Fiq);
        assert_eq!(cpu.gpr[13], 0x3000);
        assert_eq!(cpu.gpr[14], 0x4000);
        assert_eq!(cpu.gpr[8], 0xBBBB);
    }

    /// Memory that refuses accesses from $8000 on, and can request an FIQ
    struct GuardedMemory {
        mem: TestMemory,
        abort: std::cell::Cell<bool>,
        fiq: bool,
    }

    impl GuardedMemory {
        fn allows(&self, addr: u32) -> bool {
            let allowed = addr < 0x8000;
            self.abort.set(self.abort.get() || !allowed);
            allowed
        }
    }

    impl MemoryArm7 for GuardedMemory {
        const ABORTS: bool = true;

        fn take_abort(&mut self) -> bool {
            self.abort.take()
        }
        fn fiq_pending(&self) -> bool {
            self.fiq
        }
        fn read_byte(&self, addr: u32) -> u8 {
            self.allows(addr);
            self.mem.read_byte(addr)
        }
        fn read_halfword(&self, addr: u32) -> u16 {
            self.allows(addr);
            self.mem.read_halfword(addr)
        }
        fn read_word(&self, addr: u32) -> u32 {
            self.allows(addr);
            self.mem.read_word(addr)
        }
        fn write_byte(&mut self, addr: u32, val: u8) {
            if self.allows(addr) {
                self.mem.write_byte(addr, val);
            }
        }
        fn write_halfword(&mut self, addr: u32, val: u16) {
            if self.allows(addr) {
                self.mem.write_halfword(addr, val);
            }
        }
        fn write_word(&mut self, addr: u32, val: u32) {
            if self.allows(addr) {
                self.mem.write_word(addr, val);
            }
        }
    }

    /// A CPU in user mode at $1000 with these instructions, and with 1 to 7 in
    /// R1 to R7
    fn guarded(code: &[u32]) -> Arm7Tdmi<GuardedMemory> {
        let mut mem = TestMemory::new();
        for (i, &instruction) in code.iter().enumerate() {
            mem.write_word(0x1000 + 4 * i as u32, instruction);
        }
        let mut cpu = Arm7Tdmi::new(GuardedMemory {
            mem,
            abort: Default::default(),
            fiq: false,
        });
        cpu.switch_mode(ProcessorMode::User);
        cpu.cpsr = MODE_USER;
        for i in 1..8 {
            cpu.gpr[i] = i as u32;
        }
        cpu.set_pc(0x1000);
        cpu
    }

    #[test]
    fn fiq_comes_before_irq_and_can_be_masked() {
        let mut cpu = guarded(&[0xE1A0_0000; 4]);
        cpu.step();
        cpu.memory.fiq = true;
        cpu.step();
        assert_eq!(cpu.current_mode(), ProcessorMode::Fiq);
        assert_eq!((cpu.gpr[14], cpu.pc()), (0x1008, VECTOR_FIQ));
        assert_eq!(cpu.cpsr & (FLAG_I | FLAG_F), FLAG_I | FLAG_F);
        cpu.step();
        assert_eq!(cpu.pc(), VECTOR_FIQ + 4, "masked now");
    }

    #[test]
    fn refused_loads_and_stores_keep_the_registers() {
        // The base is R1 or SP. (instruction, its value after the abort)
        let base = 0x7FF8;
        for (instruction, written_back) in [
            (0xE591_2010, base),        // LDR R2,[R1,#16]
            (0xE5B1_2010, base + 16),   // LDR R2,[R1,#16]!
            (0xE5A1_2010, base + 16),   // STR R2,[R1,#16]!
            (0xE1F1_21B0, base + 0x10), // LDRH R2,[R1,#16]!
            (0xE8B1_00FC, base + 24),   // LDMIA R1!,{R2-R7}
            (0xE8B1_00FE, base + 28),   // LDMIA R1!,{R1-R7}
            (0xE8B1_80FC, base + 28),   // LDMIA R1!,{R2-R7,PC}
            (0xE8A1_00FC, base + 24),   // STMIA R1!,{R2-R7}
            (0xE1C1_21D0, base),        // LDRSB R2,[R1,#16]
        ] {
            let mut cpu = guarded(&[instruction]);
            cpu.gpr[1] = base;
            cpu.step();
            let name = format!("{instruction:08X}");
            assert_eq!(cpu.current_mode(), ProcessorMode::Abort, "{name}");
            assert_eq!((cpu.gpr[14], cpu.pc()), (0x1008, 0x10), "{name}");
            assert_eq!(cpu.spsr_abt, MODE_USER, "{name}");
            assert_eq!(cpu.gpr[1], written_back, "{name}");
            assert_eq!(cpu.gpr[2..8], [2, 3, 4, 5, 6, 7], "{name}");
            assert_eq!(cpu.memory.mem.read_word(0x8008), 0, "{name}");
        }
        // The same in Thumb state: POP {R2-R5}
        let mut cpu = guarded(&[0xBC3C]);
        cpu.cpsr |= FLAG_T;
        cpu.gpr[13] = base;
        cpu.step();
        assert_eq!((cpu.gpr[14], cpu.pc()), (0x1008, 0x10));
        assert_eq!(cpu.gpr[2..6], [2, 3, 4, 5]);
        assert_eq!(cpu.usr_r13_r14[0], base + 16);
    }

    #[test]
    fn a_refused_instruction_only_aborts_if_it_is_reached() {
        // At $7FFC: B $1000, so that $8000 is fetched but not executed
        let mut cpu = guarded(&[0xE1A0_0000; 4]);
        cpu.memory.mem.write_word(0x7FFC, 0xEAFF_E3FF);
        cpu.set_pc(0x7FFC);
        cpu.step();
        assert_eq!(
            (cpu.pc(), cpu.current_mode()),
            (0x1000, ProcessorMode::User)
        );
        cpu.step();
        assert_eq!(cpu.pc(), 0x1004);
        // And with a NOP there
        cpu.memory.mem.write_word(0x7FFC, 0xE1A0_0000);
        cpu.set_pc(0x7FFC);
        cpu.step();
        assert_eq!(cpu.pc(), 0x8000);
        cpu.step();
        assert_eq!(cpu.current_mode(), ProcessorMode::Abort);
        assert_eq!((cpu.gpr[14], cpu.pc()), (0x8004, VECTOR_PREFETCH_ABORT));
    }

    /// Memory with an interrupt line and the BIOS's note of what it was
    struct WaitedMemory {
        mem: TestMemory,
        irq: bool,
        awaited: bool,
    }

    impl MemoryArm7 for WaitedMemory {
        fn irq_pending(&self) -> bool {
            self.irq
        }
        fn pre_irq_acknowledge(&mut self) {
            self.irq = false;
        }
        fn take_awaited_interrupts(&mut self, _flags: u16) -> bool {
            std::mem::take(&mut self.awaited)
        }
        fn read_byte(&self, addr: u32) -> u8 {
            self.mem.read_byte(addr)
        }
        fn read_halfword(&self, addr: u32) -> u16 {
            self.mem.read_halfword(addr)
        }
        fn read_word(&self, addr: u32) -> u32 {
            self.mem.read_word(addr)
        }
        fn write_byte(&mut self, addr: u32, val: u8) {
            self.mem.write_byte(addr, val);
        }
        fn write_halfword(&mut self, addr: u32, val: u16) {
            self.mem.write_halfword(addr, val);
        }
        fn write_word(&mut self, addr: u32, val: u32) {
            self.mem.write_word(addr, val);
        }
    }

    #[test]
    fn a_wait_lets_a_handler_in_system_mode_finish() {
        let mut mem = TestMemory::new();
        for (addr, instruction) in [
            (VECTOR_IRQ, 0xE321_F01F),      // MSR CPSR_c,#$1F: System mode
            (VECTOR_IRQ + 4, 0xE285_5001),  // ADD R5,R5,#1
            (VECTOR_IRQ + 8, 0xE321_F092),  // MSR CPSR_c,#$92: IRQ mode
            (VECTOR_IRQ + 12, 0xE25E_F004), // SUBS PC,LR,#4
            (0x1000, 0xE286_6001),          // ADD R6,R6,#1
        ] {
            mem.write_word(addr, instruction);
        }
        let mut cpu = Arm7Tdmi::new(WaitedMemory {
            mem,
            irq: false,
            awaited: false,
        });
        cpu.cpsr = MODE_SYSTEM;
        cpu.set_pc(0x1000);
        cpu.wait_for_interrupts(1);
        cpu.step();
        // An interrupt that is not waited for, then the one that is
        for (awaited, after) in [(false, 0), (true, 1)] {
            assert_eq!(cpu.gpr[6], 0);
            cpu.memory.irq = true;
            for _ in 0..5 {
                cpu.step();
            }
            assert_eq!(cpu.pc(), 0x1000);
            cpu.memory.awaited = awaited;
            cpu.step();
            assert_eq!(cpu.gpr[6], after);
        }
        assert_eq!(cpu.gpr[5], 2);
    }

    /// The functions in the tables do the same as decoding each instruction on its own.
    fn check_tables<M: MemoryArm7>(new_memory: fn() -> M) {
        let mut random = 1u32;
        let mut next = || {
            random ^= random << 13;
            random ^= random >> 17;
            random ^= random << 5;
            random
        };
        for n in 0..0x40000u32 {
            // Both CPUs start with the same registers
            let is_thumb = n % 2 == 0;
            let mut cpus = [(); 2].map(|_| Arm7Tdmi::new(new_memory()));
            let mut state = cpus[0].get_state();
            state.gpr = std::array::from_fn(|_| next());
            state.cpsr = next() & 0xF000_0000 | MODE_SYSTEM;
            if is_thumb {
                state.cpsr |= FLAG_T;
            }
            state.gpr[15] &= !3;
            cpus.iter_mut().for_each(|cpu| cpu.set_state(&state));
            let [table, direct] = &mut cpus;
            let instr = if is_thumb {
                let instr = (n / 2) & 0xFFFF;
                Arm7Tdmi::<M>::THUMB[(instr >> 6) as usize](table, instr);
                direct.execute_thumb(instr);
                instr
            } else {
                let bits = (n / 2) & 0xFFF;
                let instr = next() & 0x000F_FF0F | (bits & 0xFF0) << 16 | (bits & 0xF) << 4;
                Arm7Tdmi::<M>::ARM[bits as usize](table, instr);
                direct.execute_arm(instr);
                instr
            };
            let [table, direct] = cpus.map(|cpu| format!("{:?}", cpu.get_state()));
            assert_eq!(table, direct, "{instr:08X}, Thumb: {is_thumb}");
        }
    }

    #[test]
    fn tables_do_what_the_decoder_does() {
        check_tables(TestMemory::small);
    }

    #[test]
    fn tables_do_what_the_decoder_does_on_armv5() {
        check_tables(|| V5Memory {
            mem: TestMemory::small(),
            cp15: 0,
        });
    }

    #[test]
    fn msr_to_thumb_leaves_a_fetched_arm_instruction() {
        let mut cpu = Arm7Tdmi::new(TestMemory::new());
        cpu.cpsr = MODE_SYSTEM;
        cpu.gpr[0] = MODE_SYSTEM | FLAG_T;
        cpu.memory.write_word_at(0, 0xE121_F000); // MSR CPSR_c, R0
        cpu.memory.write_word_at(4, 0xFFFF_2155); // Low half: MOV R1, #$55
        cpu.step();
        cpu.step();
        assert_eq!(cpu.gpr[1], 0x55);
    }
}

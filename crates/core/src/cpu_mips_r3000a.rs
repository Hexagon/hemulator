//! MIPS R3000A CPU — PlayStation 1
//!
//! 32-bit MIPS I processor running at 33.8688 MHz.
//!
//! ## Features
//! - 32 × 32-bit general purpose registers
//! - HI/LO multiply/divide result registers
//! - COP0 system control coprocessor (exception handling, status)
//! - COP2 GTE (Geometry Transform Engine) — 3D math coprocessor
//! - 4 KB instruction cache, 1 KB data cache (scratchpad)
//! - Branch delay slots
//! - No FPU (COP1)
//! - No TLB (fixed KSEG segments)
//!
//! ## Memory Segments
//! | Segment  | Address Range         | Description              |
//! |----------|-----------------------|--------------------------|
//! | KUSEG    | 0x00000000-0x7FFFFFFF | User, cached             |
//! | KSEG0    | 0x80000000-0x9FFFFFFF | Kernel, cached           |
//! | KSEG1    | 0xA0000000-0xBFFFFFFF | Kernel, uncached         |
//! | KSEG2    | 0xC0000000-0xFFFFFFFF | Kernel, virtual          |
//!
//! ## References
//! - IDT R30xx Family Software Reference Manual
//! - nocash PSX specifications (https://problemkaputt.de/psx-spx.htm)

use crate::data_watch::DataAccess;
use crate::gte::Gte;

/// Memory interface for the R3000A CPU.
///
/// Reads take `&mut self` because many devices have read side effects
/// (FIFOs, acknowledge-on-read flags). Debuggers use [`MemoryR3000A::peek_byte`].
pub trait MemoryR3000A {
    fn read_byte(&mut self, addr: u32) -> u8;
    fn read_halfword(&mut self, addr: u32) -> u16;
    fn read_word(&mut self, addr: u32) -> u32;
    /// Read a byte without side effects (for debuggers). Defaults to 0.
    fn peek_byte(&self, _addr: u32) -> u8 {
        0
    }

    /// CPU cycles for an instruction fetch of one word from physical address
    /// `phys` that does not come from the instruction cache. Default: 1.
    fn fetch_cycles(&self, _phys: u32) -> u32 {
        1
    }

    /// Extra CPU cycles a data load of `width` bytes from `phys` stalls the
    /// pipeline. Default: 0.
    fn load_cycles(&self, _phys: u32, _width: u32) -> u32 {
        0
    }

    /// Bus cycles a store of `width` bytes to `phys` occupies once it leaves
    /// the CPU's write queue. 0 means the store bypasses the queue (no bus
    /// access, e.g. scratchpad). Default: 0 (stores are free).
    fn store_cycles(&self, _phys: u32, _width: u32) -> u32 {
        0
    }

    /// CPU cycles between a store entering the write queue and the earliest
    /// time its bus access can start. Default: 0.
    fn store_latency(&self) -> u32 {
        0
    }

    /// The register that controls the caches (`FFFE0130h` on the PS1, see
    /// [`cache_control`]). Default: caches off, every fetch goes to memory.
    fn cache_control(&self) -> u32 {
        0
    }

    /// Whether nothing answers at this address, so that the access ends in a bus
    /// error exception. Default: every address answers.
    fn is_bus_error(&self, _phys: u32, _is_fetch: bool) -> bool {
        false
    }

    fn write_byte(&mut self, addr: u32, val: u8);
    fn write_halfword(&mut self, addr: u32, val: u16);
    fn write_word(&mut self, addr: u32, val: u32);

    /// Check if an IRQ is pending (active and unmasked).
    fn irq_pending(&self) -> bool {
        false
    }
}

// ============================================================================
// COP0 register indices
// ============================================================================

/// COP0 register 3: BPC — Breakpoint on execute
pub const COP0_BPC: usize = 3;
/// COP0 register 5: BDA — Breakpoint on data access
pub const COP0_BDA: usize = 5;
/// COP0 register 6: JUMPDEST — Target address on jump
pub const COP0_JUMPDEST: usize = 6;
/// COP0 register 7: DCIC — Debug and cache invalidate control
pub const COP0_DCIC: usize = 7;
/// COP0 register 8: BadVaddr — Bad virtual address
pub const COP0_BADVADDR: usize = 8;
/// COP0 register 9: BDAM — Data access breakpoint mask
pub const COP0_BDAM: usize = 9;
/// COP0 register 11: BPCM — Execute breakpoint mask
pub const COP0_BPCM: usize = 11;
/// COP0 register 12: SR — Status Register
pub const COP0_SR: usize = 12;
/// COP0 register 13: Cause — Exception cause
pub const COP0_CAUSE: usize = 13;
/// COP0 register 14: EPC — Exception Program Counter
pub const COP0_EPC: usize = 14;
/// COP0 register 15: PRId — Processor Revision Identifier
pub const COP0_PRID: usize = 15;

// ============================================================================
// Status Register (SR) bits
// ============================================================================

/// IEc — Current interrupt enable
const SR_IEC: u32 = 1 << 0;
/// KUc — Current kernel/user mode (0=kernel)
const SR_KUC: u32 = 1 << 1;
/// IEp — Previous interrupt enable
#[allow(dead_code)]
const SR_IEP: u32 = 1 << 2;
/// KUp — Previous kernel/user mode
#[allow(dead_code)]
const SR_KUP: u32 = 1 << 3;
/// IEo — Old interrupt enable
#[allow(dead_code)]
const SR_IEO: u32 = 1 << 4;
/// KUo — Old kernel/user mode
#[allow(dead_code)]
const SR_KUO: u32 = 1 << 5;
/// Interrupt mask bits (bits 8-15)
const SR_IM_MASK: u32 = 0xFF << 8;
/// IsC — Isolate cache (writes go to cache only)
const SR_ISC: u32 = 1 << 16;
/// BEV — Boot exception vectors (0=normal, 1=ROM)
const SR_BEV: u32 = 1 << 22;

// ============================================================================
// Cause register bits
// ============================================================================

/// Exception code field (bits 2-6)
const CAUSE_EXCODE_MASK: u32 = 0x1F << 2;
/// Pending interrupt bits (bits 8-15)
const CAUSE_IP_MASK: u32 = 0xFF << 8;
/// Branch delay flag (bit 31)
const CAUSE_BD: u32 = 1 << 31;
/// Cause: the branch before the delay slot is taken.
const CAUSE_BT: u32 = 1 << 30;
/// Cause: number of the coprocessor that is not usable
const CAUSE_CE_SHIFT: u32 = 28;
/// SR: coprocessor 2 (GTE) is usable.
const SR_CU2: u32 = 1 << 30;
/// SR: coprocessor 0 is usable in user mode too.
const SR_CU0: u32 = 1 << 28;

/// Bits of the debug control register
mod dcic {
    pub const HIT: u32 = 1 << 0;
    pub const HIT_PC: u32 = 1 << 1;
    pub const HIT_DATA: u32 = 1 << 2;
    pub const HIT_READ: u32 = 1 << 3;
    pub const HIT_WRITE: u32 = 1 << 4;
    pub const ENABLE: u32 = 1 << 23;
    pub const ENABLE_PC: u32 = 1 << 24;
    pub const ENABLE_DATA: u32 = 1 << 25;
    pub const ON_READ: u32 = 1 << 26;
    pub const ON_WRITE: u32 = 1 << 27;
    /// Match addresses from 80000000h.
    pub const IN_KERNEL: u32 = 1 << 29;
    /// Match addresses below 80000000h.
    pub const IN_USER: u32 = 1 << 30;
    /// A hit raises an exception.
    pub const TRAP: u32 = 1 << 31;
}

/// Bits of the register in [`MemoryR3000A::cache_control`]
pub mod cache_control {
    /// Stores with the cache isolated go to the tags, not to the words.
    pub const TAG_TEST: u32 = 1 << 2;
    /// The instruction cache is on.
    pub const INSTRUCTION_CACHE: u32 = 1 << 11;
}

// ============================================================================
// Exception codes
// ============================================================================

const EXCODE_INT: u32 = 0x00; // Interrupt
const EXCODE_ADEL: u32 = 0x04; // Address error (load/fetch)
const EXCODE_ADES: u32 = 0x05; // Address error (store)
const EXCODE_IBE: u32 = 0x06; // Bus error (fetch)
const EXCODE_DBE: u32 = 0x07; // Bus error (load)
/// A breakpoint in the debug registers: code 9 like BREAK, with its own vector
const EXCODE_DEBUG: u32 = 0x29;
const EXCODE_SYS: u32 = 0x08; // Syscall
const EXCODE_BP: u32 = 0x09; // Breakpoint
const EXCODE_RI: u32 = 0x0A; // Reserved instruction
const EXCODE_CPU: u32 = 0x0B; // Coprocessor unusable
const EXCODE_OVF: u32 = 0x0C; // Arithmetic overflow

// ============================================================================
// Opcode constants
// ============================================================================

const OP_SPECIAL: u32 = 0x00;
const OP_BCOND: u32 = 0x01;
const OP_J: u32 = 0x02;
const OP_JAL: u32 = 0x03;
const OP_BEQ: u32 = 0x04;
const OP_BNE: u32 = 0x05;
const OP_BLEZ: u32 = 0x06;
const OP_BGTZ: u32 = 0x07;
const OP_ADDI: u32 = 0x08;
const OP_ADDIU: u32 = 0x09;
const OP_SLTI: u32 = 0x0A;
const OP_SLTIU: u32 = 0x0B;
const OP_ANDI: u32 = 0x0C;
const OP_ORI: u32 = 0x0D;
const OP_XORI: u32 = 0x0E;
const OP_LUI: u32 = 0x0F;
const OP_COP0: u32 = 0x10;
const OP_COP1: u32 = 0x11; // PS1 has no FPU
const OP_COP2: u32 = 0x12; // GTE
const OP_COP3: u32 = 0x13;
const OP_LB: u32 = 0x20;
const OP_LH: u32 = 0x21;
const OP_LWL: u32 = 0x22;
const OP_LW: u32 = 0x23;
const OP_LBU: u32 = 0x24;
const OP_LHU: u32 = 0x25;
const OP_LWR: u32 = 0x26;
const OP_SB: u32 = 0x28;
const OP_SH: u32 = 0x29;
const OP_SWL: u32 = 0x2A;
const OP_SW: u32 = 0x2B;
const OP_SWR: u32 = 0x2E;
/// Upper seven bits of a GTE command
const GTE_COMMAND: u32 = 0x25;
/// First of the load and store instructions of the coprocessors
const OP_LWC0: u32 = 0x30;
const OP_LWC2: u32 = 0x32; // Load word to GTE
const OP_SWC2: u32 = 0x3A; // Store word from GTE

// SPECIAL function codes
const FUNCT_SLL: u32 = 0x00;
const FUNCT_SRL: u32 = 0x02;
const FUNCT_SRA: u32 = 0x03;
const FUNCT_SLLV: u32 = 0x04;
const FUNCT_SRLV: u32 = 0x06;
const FUNCT_SRAV: u32 = 0x07;
const FUNCT_JR: u32 = 0x08;
const FUNCT_JALR: u32 = 0x09;
const FUNCT_SYSCALL: u32 = 0x0C;
const FUNCT_BREAK: u32 = 0x0D;
const FUNCT_MFHI: u32 = 0x10;
const FUNCT_MTHI: u32 = 0x11;
const FUNCT_MFLO: u32 = 0x12;
const FUNCT_MTLO: u32 = 0x13;
const FUNCT_MULT: u32 = 0x18;
const FUNCT_MULTU: u32 = 0x19;
const FUNCT_DIV: u32 = 0x1A;
const FUNCT_DIVU: u32 = 0x1B;
const FUNCT_ADD: u32 = 0x20;
const FUNCT_ADDU: u32 = 0x21;
const FUNCT_SUB: u32 = 0x22;
const FUNCT_SUBU: u32 = 0x23;
const FUNCT_AND: u32 = 0x24;
const FUNCT_OR: u32 = 0x25;
const FUNCT_XOR: u32 = 0x26;
const FUNCT_NOR: u32 = 0x27;
const FUNCT_SLT: u32 = 0x2A;
const FUNCT_SLTU: u32 = 0x2B;

// ============================================================================
// MIPS R3000A CPU
// ============================================================================

/// Words in a line of the instruction cache
const LINE_WORDS: usize = 4;
const CACHE_LINES: usize = 256;

/// R3000A instruction cache: 4 KB direct mapped, 256 lines of four words.
///
/// A miss fills the line from the requested word to its end. The cache does not
/// notice writes to memory: programs clear it with stores while SR.IsC is set.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ICache {
    /// Per line: physical address bits 31 to 12
    #[serde(with = "crate::serde_state::big_array")]
    tags: [u32; CACHE_LINES],
    /// Per line: valid bit for each of the four words
    #[serde(with = "crate::serde_state::big_array")]
    valid: [u8; CACHE_LINES],
    #[serde(with = "crate::serde_state::big_array")]
    words: [u32; CACHE_LINES * LINE_WORDS],
}

impl Default for ICache {
    fn default() -> Self {
        Self {
            tags: [0; CACHE_LINES],
            valid: [0; CACHE_LINES],
            words: [0; CACHE_LINES * LINE_WORDS],
        }
    }
}

impl ICache {
    /// Index of the word that an address goes to
    fn place(addr: u32) -> usize {
        (addr >> 2) as usize % (CACHE_LINES * LINE_WORDS)
    }

    /// The word at this address, if it is in the cache
    #[inline]
    fn lookup(&self, phys: u32) -> Option<u32> {
        let place = Self::place(phys);
        let line = place / LINE_WORDS;
        let is_hit = self.tags[line] == phys >> 12 && self.valid[line] >> (place % 4) & 1 != 0;
        is_hit.then(|| self.words[place])
    }

    /// Fill the line from this address to its end. Returns the number of words.
    fn fill(&mut self, phys: u32, mut read: impl FnMut(u32) -> u32) -> u32 {
        let place = Self::place(phys);
        let line = place / LINE_WORDS;
        if self.tags[line] != phys >> 12 {
            self.tags[line] = phys >> 12;
            self.valid[line] = 0;
        }
        let first = place % LINE_WORDS;
        for n in 0..LINE_WORDS - first {
            self.words[place + n] = read((phys & !3) + 4 * n as u32);
            self.valid[line] |= 1 << (first + n);
        }
        (LINE_WORDS - first) as u32
    }

    /// Invalidate the line holding `addr`.
    fn invalidate(&mut self, addr: u32) {
        self.valid[Self::place(addr) / LINE_WORDS] = 0;
    }

    pub fn reset(&mut self) {
        *self = Self::default();
    }
}

/// MIPS R3000A CPU for PlayStation 1.
pub struct CpuR3000A<M: MemoryR3000A> {
    /// General Purpose Registers (32 × 32-bit). R0 is always zero.
    pub gpr: [u32; 32],
    /// Program Counter
    pub pc: u32,
    /// Next PC (for branch delay slot handling)
    next_pc: u32,
    /// Currently in a branch delay slot
    in_delay_slot: bool,
    /// Multiply/divide result high
    pub hi: u32,
    /// Multiply/divide result low
    pub lo: u32,
    /// COP0 system control registers (32 × 32-bit)
    pub cop0: [u32; 32],
    /// GTE (COP2) registers
    pub gte: Gte,
    /// Cycle counter
    pub cycles: u64,
    /// Memory bus
    pub memory: M,
    /// Load issued by the current instruction, visible after the next one: (register, value)
    load_delay: (usize, u32),
    /// Load issued by the previous instruction, completing during this one
    pending_load: (usize, u32),
    /// Register written by the current instruction (0 = none)
    written_reg: usize,
    /// Instruction cache (timing)
    pub icache: ICache,
    /// Extra cycles accumulated by the current instruction (memory wait states)
    stall: u32,
    /// Cycle count at which a running MULT/DIV result becomes available
    muldiv_ready: u64,
    /// Cycle count at which a running GTE command is finished
    gte_ready: u64,
    /// SR when the last instruction began
    previous_sr: u32,
    /// The last instruction was a branch that is taken.
    is_branch_taken: bool,
    /// The same for the instruction before the current one
    is_delay_slot_of_taken: bool,
    /// Write queue (bus timing of buffered stores)
    write_queue: WriteQueue,
    /// Note the address of loads and stores in [`Self::accessed`], for the
    /// breakpoints of the emulator. The cache takes too long to copy for
    /// [`crate::data_watch::Watched`].
    pub watching: bool,
    /// What the last load or store used, while [`Self::watching`]
    pub accessed: Option<DataAccess>,
}

/// Depth of the R3000A write queue (psx-spx "Write queue").
pub const WRITE_QUEUE_DEPTH: usize = 4;

/// Timing model of the R3000A's 4-entry pass-through write queue.
///
/// Stores are applied to memory immediately (the queue never reorders
/// accesses from the CPU's point of view), but their bus time is spent in
/// the background: the CPU only stalls when the queue is full, or when it
/// needs the bus itself (a load or an uncached/missed instruction fetch),
/// in which case the queue drains first.
#[derive(Clone, Debug, Default, serde::Serialize, serde::Deserialize)]
pub struct WriteQueue {
    /// Completion times (CPU cycles) of queued stores, oldest first
    done: [u64; WRITE_QUEUE_DEPTH],
    /// Number of valid entries in `done`
    len: usize,
}

impl WriteQueue {
    /// Drop stores that have completed by `now`.
    fn retire(&mut self, now: u64) {
        let n = self.done[..self.len]
            .iter()
            .take_while(|&&d| d <= now)
            .count();
        self.done.copy_within(n..self.len, 0);
        self.len -= n;
    }

    /// Queue a store issued at `now` that occupies the bus for `cost` cycles,
    /// starting no earlier than `latency` cycles after it was issued.
    /// Returns the cycles the CPU stalls because the queue is full.
    pub fn push(&mut self, now: u64, latency: u32, cost: u32) -> u32 {
        self.retire(now);
        let mut stall = 0;
        if self.len == WRITE_QUEUE_DEPTH {
            stall = (self.done[0] - now) as u32;
            self.retire(self.done[0]);
        }
        let issue = now + stall as u64 + latency as u64;
        let start = if self.len > 0 {
            self.done[self.len - 1].max(issue)
        } else {
            issue
        };
        self.done[self.len] = start + cost as u64;
        self.len += 1;
        stall
    }

    /// Cycles the CPU must wait at `now` until every queued store is done.
    pub fn drain(&mut self, now: u64) -> u32 {
        let wait = if self.len > 0 {
            self.done[self.len - 1].saturating_sub(now) as u32
        } else {
            0
        };
        self.len = 0;
        wait
    }

    /// Whether the queue holds no pending stores.
    pub fn is_empty(&self) -> bool {
        self.len == 0
    }
}

/// Serializable CPU state (everything except the memory bus).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct R3000AState {
    pub gpr: [u32; 32],
    pub pc: u32,
    pub next_pc: u32,
    pub in_delay_slot: bool,
    pub hi: u32,
    pub lo: u32,
    pub cop0: [u32; 32],
    pub gte: Gte,
    pub cycles: u64,
    pub load_delay: (usize, u32),
    pub pending_load: (usize, u32),
    pub written_reg: usize,
    pub icache: ICache,
    pub stall: u32,
    pub muldiv_ready: u64,
    pub gte_ready: u64,
    pub is_branch_taken: bool,
    pub previous_sr: u32,
    #[serde(default)]
    pub write_queue: WriteQueue,
}

impl<M: MemoryR3000A> CpuR3000A<M> {
    /// Snapshot the CPU registers, pipeline and cache for a save state.
    pub fn save_state(&self) -> R3000AState {
        R3000AState {
            gpr: self.gpr,
            pc: self.pc,
            next_pc: self.next_pc,
            in_delay_slot: self.in_delay_slot,
            hi: self.hi,
            lo: self.lo,
            cop0: self.cop0,
            gte: self.gte.clone(),
            cycles: self.cycles,
            load_delay: self.load_delay,
            pending_load: self.pending_load,
            written_reg: self.written_reg,
            icache: self.icache.clone(),
            stall: self.stall,
            muldiv_ready: self.muldiv_ready,
            gte_ready: self.gte_ready,
            is_branch_taken: self.is_branch_taken,
            previous_sr: self.previous_sr,
            write_queue: self.write_queue.clone(),
        }
    }

    /// Restore a snapshot taken with [`CpuR3000A::save_state`].
    pub fn load_state(&mut self, st: R3000AState) {
        self.gpr = st.gpr;
        self.pc = st.pc;
        self.next_pc = st.next_pc;
        self.in_delay_slot = st.in_delay_slot;
        self.hi = st.hi;
        self.lo = st.lo;
        self.cop0 = st.cop0;
        self.gte = st.gte;
        self.cycles = st.cycles;
        self.load_delay = st.load_delay;
        self.pending_load = st.pending_load;
        self.written_reg = st.written_reg;
        self.icache = st.icache;
        self.stall = st.stall;
        self.muldiv_ready = st.muldiv_ready;
        self.gte_ready = st.gte_ready;
        self.is_branch_taken = st.is_branch_taken;
        self.previous_sr = st.previous_sr;
        self.write_queue = st.write_queue;
    }

    /// Create a new R3000A with the given memory bus.
    pub fn new(memory: M) -> Self {
        let mut cpu = Self {
            gpr: [0; 32],
            pc: 0xBFC0_0000, // Reset vector (BIOS entry)
            next_pc: 0xBFC0_0004,
            in_delay_slot: false,
            hi: 0,
            lo: 0,
            cop0: [0; 32],
            gte: Gte::new(),
            cycles: 0,
            memory,
            load_delay: (0, 0), // No pending load (reg 0 = zero, discarded)
            pending_load: (0, 0),
            written_reg: 0,
            icache: ICache::default(),
            stall: 0,
            muldiv_ready: 0,
            gte_ready: 0,
            is_branch_taken: false,
            previous_sr: 0,
            is_delay_slot_of_taken: false,
            write_queue: WriteQueue::default(),
            watching: false,
            accessed: None,
        };

        // PRId: R3000A processor identification
        cpu.cop0[COP0_PRID] = 0x0000_0002;
        // BEV=1 on reset: use ROM exception vectors at 0xBFC00180
        cpu.cop0[COP0_SR] = SR_BEV;

        cpu
    }

    /// Reset the CPU.
    pub fn reset(&mut self) {
        self.gpr = [0; 32];
        self.pc = 0xBFC0_0000;
        self.next_pc = 0xBFC0_0004;
        self.in_delay_slot = false;
        self.hi = 0;
        self.lo = 0;
        self.cop0 = [0; 32];
        self.cop0[COP0_PRID] = 0x0000_0002;
        // BEV=1 on reset: use ROM exception vectors at 0xBFC00180
        self.cop0[COP0_SR] = SR_BEV;
        self.cycles = 0;
        self.load_delay = (0, 0);
        self.pending_load = (0, 0);
        self.written_reg = 0;
        self.icache.reset();
        self.stall = 0;
        self.muldiv_ready = 0;
        self.gte_ready = 0;
        self.is_branch_taken = false;
        self.write_queue = WriteQueue::default();
    }

    /// Continue execution at `addr` (used to start side-loaded programs).
    pub fn jump_to(&mut self, addr: u32) {
        self.pc = addr;
        self.next_pc = addr.wrapping_add(4);
        self.in_delay_slot = false;
        self.is_branch_taken = false;
        self.load_delay = (0, 0);
        self.pending_load = (0, 0);
        self.icache.reset();
    }

    /// Get current PC.
    pub fn pc(&self) -> u32 {
        self.pc
    }

    // ========================================================================
    // Register access (R0 is hardwired to 0)
    // ========================================================================

    fn reg(&self, idx: u32) -> u32 {
        self.gpr[idx as usize]
    }

    fn set_reg(&mut self, idx: u32, val: u32) {
        self.gpr[idx as usize] = val;
        self.gpr[0] = 0; // R0 is always zero
        self.written_reg = idx as usize;
    }

    /// Value of `idx` as seen by LWL/LWR, which merge with a load still in
    /// flight to the same register (this is what makes LWL+LWR pairs work).
    fn reg_for_merge(&self, idx: u32) -> u32 {
        if idx != 0 && self.pending_load.0 == idx as usize {
            self.pending_load.1
        } else {
            self.reg(idx)
        }
    }

    // ========================================================================
    // Load delay slot
    // ========================================================================

    /// Complete all loads in flight immediately (used on exception entry).
    fn flush_loads(&mut self) {
        for (reg, val) in [self.pending_load, self.load_delay] {
            if reg != 0 {
                self.gpr[reg] = val;
            }
        }
        self.pending_load = (0, 0);
        self.load_delay = (0, 0);
    }

    /// Finish the load issued by the previous instruction. The instruction in
    /// the load delay slot saw the old value. If it wrote the same register
    /// itself, or issued a new load to it, the delayed load is discarded.
    fn retire_pending_load(&mut self) {
        let (reg, val) = self.pending_load;
        self.pending_load = (0, 0);
        if reg != 0 && reg != self.written_reg && reg != self.load_delay.0 {
            self.gpr[reg] = val;
        }
    }

    /// Schedule a load for the delay slot.
    fn set_load(&mut self, reg: u32, val: u32) {
        self.load_delay = (reg as usize, val);
    }

    // ========================================================================
    // Memory access (with segment translation)
    // ========================================================================

    /// Translate virtual address to physical by masking off the top 3 bits
    /// for KSEG0/KSEG1, or passing through for KUSEG.
    /// KSEG2 addresses are also masked for PS1 (only 0xFFFE0130 is used).
    fn translate_addr(&self, vaddr: u32) -> u32 {
        // KSEG0 (0x80000000-0x9FFFFFFF) and KSEG1 (0xA0000000-0xBFFFFFFF)
        // both map to physical 0x00000000-0x1FFFFFFF
        // KUSEG and KSEG2 (from 0xC0000000) come out unchanged
        match vaddr >> 29 {
            0b100 | 0b101 => vaddr & 0x1FFF_FFFF, // KSEG0 / KSEG1
            _ => vaddr,                           // KUSEG / KSEG2
        }
    }

    fn load8(&mut self, addr: u32) -> u8 {
        let phys = self.translate_addr(addr);
        self.data_load_timing(phys, 1);
        self.memory.read_byte(phys)
    }

    fn load16(&mut self, addr: u32) -> u16 {
        let phys = self.translate_addr(addr);
        self.data_load_timing(phys, 2);
        self.memory.read_halfword(phys)
    }

    fn load32(&mut self, addr: u32) -> u32 {
        let phys = self.translate_addr(addr);
        self.data_load_timing(phys, 4);
        self.memory.read_word(phys)
    }

    /// Current time within the executing instruction, in CPU cycles.
    fn now(&self) -> u64 {
        self.cycles + self.stall as u64
    }

    /// Charge a data load: a bus access first waits for the write queue.
    fn data_load_timing(&mut self, phys: u32, width: u32) {
        let cost = self.memory.load_cycles(phys, width);
        if cost > 0 && !self.write_queue.is_empty() {
            self.stall += self.write_queue.drain(self.now());
        }
        self.stall += cost;
    }

    /// Charge a store: bus stores go through the write queue.
    fn store_timing(&mut self, phys: u32, width: u32) {
        let cost = self.memory.store_cycles(phys, width);
        if cost > 0 {
            let latency = self.memory.store_latency();
            self.stall += self.write_queue.push(self.now(), latency, cost);
        }
    }

    /// The bus is needed for an instruction fetch: drain the write queue.
    fn fetch_drain(&mut self) {
        if !self.write_queue.is_empty() {
            self.stall += self.write_queue.drain(self.now());
        }
    }

    /// Fetch the instruction word at `pc`, charging cache/memory time.
    /// `None` is a bus error.
    fn fetch(&mut self, pc: u32) -> Option<u32> {
        let phys = self.translate_addr(pc);
        // KUSEG and KSEG0 are cached, KSEG1 is not
        let is_cached =
            pc < 0xA000_0000 && self.memory.cache_control() & cache_control::INSTRUCTION_CACHE != 0;
        if is_cached {
            if let Some(word) = self.icache.lookup(phys) {
                return Some(word);
            }
        }
        if self.memory.is_bus_error(phys, true) {
            return None;
        }
        self.fetch_drain();
        if !is_cached {
            self.stall += self.memory.fetch_cycles(phys).saturating_sub(1);
            return Some(self.memory.read_word(phys));
        }
        let memory = &mut self.memory;
        let words = self.icache.fill(phys, |addr| memory.read_word(addr));
        // First word at memory speed, the rest one cycle each
        self.stall += self.memory.fetch_cycles(phys) + words - 1;
        Some(self.icache.words[ICache::place(phys)])
    }

    fn is_user_mode(&self) -> bool {
        self.cop0[COP0_SR] & SR_KUC != 0
    }

    /// Compare an address with a breakpoint. `kind` holds the enable bits that all
    /// must be set.
    fn is_breakpoint(&self, addr: u32, at: u32, mask: u32, kind: u32) -> bool {
        let segment = if addr >> 31 == 0 {
            dcic::IN_USER
        } else {
            dcic::IN_KERNEL
        };
        let needed = dcic::ENABLE | kind | segment;
        self.cop0[COP0_DCIC] & needed == needed && (addr ^ at) & mask == 0
    }

    /// Note a breakpoint in the status bits `hit`, and trap if that is enabled.
    fn hit_breakpoint(&mut self, hit: u32) -> Result<(), u32> {
        self.cop0[COP0_DCIC] |= dcic::HIT | hit;
        if self.cop0[COP0_DCIC] & dcic::TRAP != 0 {
            return Err(EXCODE_DEBUG);
        }
        Ok(())
    }

    /// Check a data access. `at` is the address that breakpoints see. Returns the
    /// exception that the access ends in.
    fn check_data(&mut self, addr: u32, at: u32, align: u32, is_store: bool) -> Result<(), u32> {
        let (kind, hit) = if is_store {
            (dcic::ON_WRITE, dcic::HIT_WRITE)
        } else {
            (dcic::ON_READ, dcic::HIT_READ)
        };
        let hit = hit | dcic::HIT_DATA;
        let is_hit = self.cop0[COP0_DCIC] & dcic::ENABLE != 0
            && self.is_breakpoint(
                at,
                self.cop0[COP0_BDA],
                self.cop0[COP0_BDAM],
                kind | dcic::ENABLE_DATA,
            );

        if addr & align != 0 || (addr >> 31 != 0 && self.is_user_mode()) {
            if is_hit {
                // The address error comes before the trap.
                let _ = self.hit_breakpoint(hit);
            }
            self.cop0[COP0_BADVADDR] = addr;
            return Err(if is_store { EXCODE_ADES } else { EXCODE_ADEL });
        }
        if is_hit {
            self.hit_breakpoint(hit)?;
        }
        let is_isolated = is_store && self.cop0[COP0_SR] & SR_ISC != 0;
        if !is_isolated && self.memory.is_bus_error(self.translate_addr(addr), false) {
            return Err(EXCODE_DBE);
        }
        Ok(())
    }

    /// Whether a coprocessor can be used. The system control coprocessor always
    /// can in kernel mode.
    fn is_usable(&self, coprocessor: u32) -> bool {
        self.cop0[COP0_SR] & SR_CU0 << coprocessor != 0 || coprocessor == 0 && !self.is_user_mode()
    }

    /// For breakpoints of the emulator, not those of the program.
    #[cold]
    fn note_access(&mut self, opcode: u32, addr: u32) {
        let is_write = opcode & 8 != 0;
        if is_write && self.cop0[COP0_SR] & SR_ISC != 0 {
            // To the cache only
            return;
        }
        let (address, size) = match opcode {
            OP_LB | OP_LBU | OP_SB => (addr, 1),
            OP_LH | OP_LHU | OP_SH => (addr, 2),
            OP_LWL | OP_SWL => (addr & !3, (addr & 3) + 1),
            OP_LWR | OP_SWR => (addr, 4 - (addr & 3)),
            _ => (addr, 4),
        };
        // KUSEG, KSEG0 and KSEG1 have the same memory
        let mask = if matches!(addr >> 29, 0 | 4 | 5) {
            0x1FFF_FFFF
        } else {
            u32::MAX
        };
        self.accessed = Some(DataAccess {
            address,
            size,
            mask,
            is_write,
        });
    }

    /// Run a load or store instruction. Returns the exception that it ends in.
    fn load_store(&mut self, opcode: u32, rt: u32, addr: u32) -> Result<(), u32> {
        if opcode >= OP_LWC0 && !self.is_usable(opcode & 3) {
            return Err(EXCODE_CPU);
        }
        let align = match opcode {
            OP_LH | OP_LHU | OP_SH => 1,
            OP_LW | OP_SW | OP_LWC0.. => 3,
            _ => 0,
        };
        let aligned = addr & !3;
        let at = match opcode {
            OP_LWL | OP_SWL => aligned,
            _ => addr,
        };
        self.check_data(addr, at, align, opcode & 8 != 0)?;
        if self.watching {
            self.note_access(opcode, addr);
        }

        let shift = (addr & 3) * 8;
        match opcode {
            OP_LB => {
                let val = self.load8(addr) as i8 as i32 as u32;
                self.set_load(rt, val);
            }
            OP_LBU => {
                let val = self.load8(addr).into();
                self.set_load(rt, val);
            }
            OP_LH => {
                let val = self.load16(addr) as i16 as i32 as u32;
                self.set_load(rt, val);
            }
            OP_LHU => {
                let val = self.load16(addr).into();
                self.set_load(rt, val);
            }
            OP_LW => {
                let val = self.load32(addr);
                self.set_load(rt, val);
            }
            OP_LWL => {
                let mem = self.load32(aligned) << (24 - shift);
                let kept = !(u32::MAX << (24 - shift));
                self.set_load(rt, self.reg_for_merge(rt) & kept | mem);
            }
            OP_LWR => {
                let mem = self.load32(aligned) >> shift;
                let kept = !(u32::MAX >> shift);
                self.set_load(rt, self.reg_for_merge(rt) & kept | mem);
            }
            OP_SB => self.store8(addr, self.reg(rt) as u8),
            OP_SH => self.store16(addr, self.reg(rt) as u16),
            OP_SW => self.store32(addr, self.reg(rt)),
            // The bytes from the start of the word up to the address
            OP_SWL => {
                let val = self.reg(rt) >> (24 - shift);
                self.store_part(aligned, val, 0..=addr & 3);
            }
            // The bytes from the address to the end of the word
            OP_SWR => {
                let val = self.reg(rt) << shift;
                self.store_part(aligned, val, addr & 3..=3);
            }
            OP_LWC2 => {
                let val = self.load32(addr);
                self.wait_gte();
                self.gte.write_data(rt as usize, val);
            }
            OP_SWC2 => {
                self.wait_gte();
                let val = self.gte.read_data(rt as usize);
                self.store32(addr, val);
            }
            // Coprocessors 0, 1 and 3 take part in the bus access only.
            OP_LWC0.. if opcode & 8 == 0 => {
                self.load32(addr);
            }
            _ => self.store32(addr, 0),
        }
        Ok(())
    }

    /// Store some of the bytes of a word in one bus access.
    fn store_part(&mut self, addr: u32, val: u32, bytes: std::ops::RangeInclusive<u32>) {
        if self.isolated_store(addr, val) {
            return;
        }
        let phys = self.translate_addr(addr);
        self.store_timing(phys, 4);
        let part = |n: u32| val >> (8 * n);
        match (*bytes.start(), *bytes.end()) {
            (0, 3) => self.memory.write_word(phys, val),
            (0, 2) => {
                self.memory.write_halfword(phys, val as u16);
                self.memory.write_byte(phys + 2, part(2) as u8);
            }
            (1, 3) => {
                self.memory.write_byte(phys + 1, part(1) as u8);
                self.memory.write_halfword(phys + 2, part(2) as u16);
            }
            (first, last) if last > first => {
                self.memory.write_halfword(phys + first, part(first) as u16);
            }
            (byte, _) => self.memory.write_byte(phys + byte, part(byte) as u8),
        }
    }

    /// Stall until a running MULT/DIV has finished.
    fn wait_muldiv(&mut self) {
        let now = self.cycles + self.stall as u64 + 1;
        if self.muldiv_ready > now {
            self.stall += (self.muldiv_ready - now) as u32;
        }
    }

    /// Start a MULT/DIV that takes `latency` cycles.
    fn start_muldiv(&mut self, latency: u32) {
        self.muldiv_ready = self.cycles + self.stall as u64 + 1 + latency as u64;
    }

    /// MULT latency depends on the magnitude of the first operand.
    fn mult_latency(rs: u32, signed: bool) -> u32 {
        let v = if signed && (rs as i32) < 0 { !rs } else { rs };
        if v < 0x800 {
            6
        } else if v < 0x10_0000 {
            9
        } else {
            13
        }
    }

    /// Wait for the GTE. Every access to it waits until its command is finished,
    /// unless only a single cycle is missing.
    fn wait_gte(&mut self) {
        let missing = self.gte_ready.saturating_sub(self.now());
        if missing > 1 {
            self.stall += missing as u32;
        }
    }

    fn run_gte(&mut self, instruction: u32) {
        self.wait_gte();
        let cycles = self.gte.execute(instruction & 0x01FF_FFFF);
        self.gte_ready = self.now() + 1 + u64::from(cycles);
    }

    /// A store with the cache isolated goes to the instruction cache only.
    fn isolated_store(&mut self, addr: u32, val: u32) -> bool {
        if self.cop0[COP0_SR] & SR_ISC == 0 {
            return false;
        }
        if self.memory.cache_control() & cache_control::TAG_TEST != 0 {
            self.icache.invalidate(addr);
        } else {
            self.icache.words[ICache::place(addr)] = val;
        }
        true
    }

    fn store8(&mut self, addr: u32, val: u8) {
        if self.isolated_store(addr, val.into()) {
            return;
        }
        let phys = self.translate_addr(addr);
        self.store_timing(phys, 1);
        self.memory.write_byte(phys, val);
    }

    fn store16(&mut self, addr: u32, val: u16) {
        if self.isolated_store(addr, val.into()) {
            return;
        }
        let phys = self.translate_addr(addr);
        self.store_timing(phys, 2);
        self.memory.write_halfword(phys, val);
    }

    fn store32(&mut self, addr: u32, val: u32) {
        if self.isolated_store(addr, val) {
            return;
        }
        let phys = self.translate_addr(addr);
        self.store_timing(phys, 4);
        self.memory.write_word(phys, val);
    }

    // ========================================================================
    // Branch helper
    // ========================================================================

    fn branch(&mut self, offset: u32) {
        let offset = (offset as i16 as i32 as u32) << 2;
        self.next_pc = self.pc.wrapping_add(offset);
        self.is_branch_taken = true;
        // Note: self.pc already advanced past the branch instruction
        // so offset is relative to (branch instruction address + 4)
    }

    // ========================================================================
    // Exception handling
    // ========================================================================

    /// The current instruction, at `pc`, ends in an exception.
    fn fault(&mut self, pc: u32, in_delay_slot: bool, opcode: u32, excode: u32) {
        self.next_pc = self.pc;
        self.pc = pc;
        self.in_delay_slot = in_delay_slot;
        self.exception(excode);
        if !matches!(excode, EXCODE_DBE | EXCODE_DEBUG) {
            // These bits hold the coprocessor number of any instruction.
            self.cop0[COP0_CAUSE] |= (opcode & 3) << CAUSE_CE_SHIFT;
        }
    }

    /// Enter the exception handler instead of the instruction at `pc`.
    fn exception(&mut self, excode: u32) {
        // Push the KU/IE stack (fields 0-5 of SR shifted left by 2)
        let sr = self.cop0[COP0_SR];
        self.cop0[COP0_SR] = (sr & !0x3F) | ((sr & 0x0F) << 2);

        let mut cause = self.cop0[COP0_CAUSE] & CAUSE_IP_MASK | (excode << 2) & CAUSE_EXCODE_MASK;
        if self.in_delay_slot {
            // EPC points to the branch instruction, not the delay slot
            cause |= CAUSE_BD;
            if self.is_delay_slot_of_taken {
                cause |= CAUSE_BT;
            }
            self.cop0[COP0_EPC] = self.pc.wrapping_sub(4);
            self.cop0[COP0_JUMPDEST] = self.next_pc;
        } else {
            self.cop0[COP0_EPC] = self.pc;
        }
        self.cop0[COP0_CAUSE] = cause;

        // Jump to exception vector
        let is_debug = excode == EXCODE_DEBUG;
        let vector = match (sr & SR_BEV != 0, is_debug) {
            (false, false) => 0x8000_0080,
            (false, true) => 0x8000_0040,
            (true, false) => 0xBFC0_0180,
            (true, true) => 0xBFC0_0140,
        };

        self.pc = vector;
        self.next_pc = vector.wrapping_add(4);
        self.in_delay_slot = false;
    }

    // ========================================================================
    // Main execution step
    // ========================================================================

    /// Execute one instruction. Returns the number of cycles consumed.
    pub fn step(&mut self) -> u32 {
        self.stall = 0;
        self.is_delay_slot_of_taken = std::mem::take(&mut self.is_branch_taken);

        // The hardware interrupt comes in as IP2.
        if self.memory.irq_pending() {
            self.cop0[COP0_CAUSE] |= 1 << 10;
        } else {
            self.cop0[COP0_CAUSE] &= !(1 << 10);
        }
        let sr = self.cop0[COP0_SR];
        // One more instruction runs after interrupts are enabled in SR.
        let enabled = sr & std::mem::replace(&mut self.previous_sr, sr);
        if enabled & SR_IEC != 0 && self.cop0[COP0_CAUSE] & enabled & SR_IM_MASK != 0 {
            if self.pc & 3 == 0 {
                // A GTE command still runs. Handlers know that and skip it.
                if let Some(instruction) = self.fetch(self.pc) {
                    if instruction >> 25 == GTE_COMMAND && sr & SR_CU2 != 0 {
                        self.run_gte(instruction);
                    }
                }
            }
            return self.exception_before(EXCODE_INT);
        }

        let mut breakpoint = Ok(());
        if self.cop0[COP0_DCIC] & dcic::ENABLE != 0 {
            let (at, mask) = (self.cop0[COP0_BPC], self.cop0[COP0_BPCM]);
            if self.is_breakpoint(self.pc, at, mask, dcic::ENABLE_PC) {
                breakpoint = self.hit_breakpoint(dcic::HIT_PC);
            }
        }
        // Fetching from a misaligned address, or as a user from the kernel's
        if self.pc & 3 != 0 || (self.pc >> 31 != 0 && sr & SR_KUC != 0) {
            self.cop0[COP0_BADVADDR] = self.pc;
            return self.exception_before(EXCODE_ADEL);
        }
        if let Err(excode) = breakpoint {
            return self.exception_before(excode);
        }
        let Some(instruction) = self.fetch(self.pc) else {
            return self.exception_before(EXCODE_IBE);
        };

        // Advance PC (delay slot handling)
        let current_pc = self.pc;
        self.pc = self.next_pc;
        self.next_pc = self.next_pc.wrapping_add(4);

        let was_in_delay = self.in_delay_slot;
        self.in_delay_slot = false;

        // The load issued by the previous instruction lands after this one
        // has read its operands.
        self.pending_load = std::mem::take(&mut self.load_delay);
        self.written_reg = 0;

        // Decode
        let opcode = instruction >> 26;
        let rs = (instruction >> 21) & 0x1F;
        let rt = (instruction >> 16) & 0x1F;
        let rd = (instruction >> 11) & 0x1F;
        let sa = (instruction >> 6) & 0x1F;
        let funct = instruction & 0x3F;
        let imm16 = instruction & 0xFFFF;
        let imm_se = imm16 as i16 as i32 as u32; // Sign-extended
        let target = instruction & 0x03FF_FFFF;

        match opcode {
            OP_SPECIAL => match funct {
                FUNCT_SLL => {
                    let val = self.reg(rt) << sa;
                    self.set_reg(rd, val);
                }
                FUNCT_SRL => {
                    let val = self.reg(rt) >> sa;
                    self.set_reg(rd, val);
                }
                FUNCT_SRA => {
                    let val = (self.reg(rt) as i32 >> sa) as u32;
                    self.set_reg(rd, val);
                }
                FUNCT_SLLV => {
                    let val = self.reg(rt) << (self.reg(rs) & 0x1F);
                    self.set_reg(rd, val);
                }
                FUNCT_SRLV => {
                    let val = self.reg(rt) >> (self.reg(rs) & 0x1F);
                    self.set_reg(rd, val);
                }
                FUNCT_SRAV => {
                    let val = (self.reg(rt) as i32 >> (self.reg(rs) & 0x1F)) as u32;
                    self.set_reg(rd, val);
                }
                FUNCT_JR => {
                    self.next_pc = self.reg(rs);
                    self.is_branch_taken = true;
                    self.in_delay_slot = true;
                }
                FUNCT_JALR => {
                    let return_addr = self.next_pc; // Address after delay slot
                    self.next_pc = self.reg(rs);
                    self.set_reg(rd, return_addr);
                    self.is_branch_taken = true;
                    self.in_delay_slot = true;
                }
                FUNCT_SYSCALL => {
                    self.fault(current_pc, was_in_delay, opcode, EXCODE_SYS);
                }
                FUNCT_BREAK => {
                    self.fault(current_pc, was_in_delay, opcode, EXCODE_BP);
                }
                FUNCT_MFHI => {
                    self.wait_muldiv();
                    self.set_reg(rd, self.hi);
                }
                FUNCT_MTHI => {
                    self.hi = self.reg(rs);
                }
                FUNCT_MFLO => {
                    self.wait_muldiv();
                    self.set_reg(rd, self.lo);
                }
                FUNCT_MTLO => {
                    self.lo = self.reg(rs);
                }
                FUNCT_MULT => {
                    self.start_muldiv(Self::mult_latency(self.reg(rs), true));
                    let a = self.reg(rs) as i32 as i64;
                    let b = self.reg(rt) as i32 as i64;
                    let result = a * b;
                    self.lo = result as u32;
                    self.hi = (result >> 32) as u32;
                }
                FUNCT_MULTU => {
                    self.start_muldiv(Self::mult_latency(self.reg(rs), false));
                    let a = self.reg(rs) as u64;
                    let b = self.reg(rt) as u64;
                    let result = a * b;
                    self.lo = result as u32;
                    self.hi = (result >> 32) as u32;
                }
                FUNCT_DIV => {
                    self.start_muldiv(36);
                    let n = self.reg(rs) as i32;
                    let d = self.reg(rt) as i32;
                    if d == 0 {
                        // Division by zero: defined behavior on R3000A
                        self.lo = if n >= 0 { 0xFFFF_FFFF } else { 1 };
                        self.hi = n as u32;
                    } else if n as u32 == 0x8000_0000 && d == -1 {
                        // Overflow
                        self.lo = 0x8000_0000;
                        self.hi = 0;
                    } else {
                        self.lo = (n / d) as u32;
                        self.hi = (n % d) as u32;
                    }
                }
                FUNCT_DIVU => {
                    self.start_muldiv(36);
                    let n = self.reg(rs);
                    let d = self.reg(rt);
                    // Division by zero: LO = 0xFFFFFFFF, HI = dividend
                    self.lo = n.checked_div(d).unwrap_or(0xFFFF_FFFF);
                    self.hi = n.checked_rem(d).unwrap_or(n);
                }
                FUNCT_ADD => {
                    let a = self.reg(rs) as i32;
                    let b = self.reg(rt) as i32;
                    match a.checked_add(b) {
                        Some(result) => self.set_reg(rd, result as u32),
                        None => {
                            self.fault(current_pc, was_in_delay, opcode, EXCODE_OVF);
                        }
                    }
                }
                FUNCT_ADDU => {
                    let val = self.reg(rs).wrapping_add(self.reg(rt));
                    self.set_reg(rd, val);
                }
                FUNCT_SUB => {
                    let a = self.reg(rs) as i32;
                    let b = self.reg(rt) as i32;
                    match a.checked_sub(b) {
                        Some(result) => self.set_reg(rd, result as u32),
                        None => {
                            self.fault(current_pc, was_in_delay, opcode, EXCODE_OVF);
                        }
                    }
                }
                FUNCT_SUBU => {
                    let val = self.reg(rs).wrapping_sub(self.reg(rt));
                    self.set_reg(rd, val);
                }
                FUNCT_AND => {
                    self.set_reg(rd, self.reg(rs) & self.reg(rt));
                }
                FUNCT_OR => {
                    self.set_reg(rd, self.reg(rs) | self.reg(rt));
                }
                FUNCT_XOR => {
                    self.set_reg(rd, self.reg(rs) ^ self.reg(rt));
                }
                FUNCT_NOR => {
                    self.set_reg(rd, !(self.reg(rs) | self.reg(rt)));
                }
                FUNCT_SLT => {
                    let val = if (self.reg(rs) as i32) < (self.reg(rt) as i32) {
                        1
                    } else {
                        0
                    };
                    self.set_reg(rd, val);
                }
                FUNCT_SLTU => {
                    let val = if self.reg(rs) < self.reg(rt) { 1 } else { 0 };
                    self.set_reg(rd, val);
                }
                _ => {
                    // Reserved instruction
                    self.fault(current_pc, was_in_delay, opcode, EXCODE_RI);
                }
            },

            OP_BCOND => {
                // BLTZ, BGEZ, BLTZAL, BGEZAL
                let test = (self.reg(rs) as i32) < 0;
                // Link only for rt = 0x10/0x11 (BLTZAL/BGEZAL); other rt values
                // with bit 4 set behave as plain BLTZ/BGEZ on the R3000A.
                let link = rt & 0x1E == 0x10;
                let branch_if = rt & 0x01 != 0; // Bit 0: 0=LTZ, 1=GEZ

                let cond = if branch_if { !test } else { test };

                if link {
                    self.set_reg(31, self.next_pc);
                }

                if cond {
                    self.branch(imm16);
                }
                self.in_delay_slot = true;
            }

            OP_J => {
                self.next_pc = (self.pc & 0xF000_0000) | (target << 2);
                self.is_branch_taken = true;
                self.in_delay_slot = true;
            }
            OP_JAL => {
                self.set_reg(31, self.next_pc);
                self.next_pc = (self.pc & 0xF000_0000) | (target << 2);
                self.is_branch_taken = true;
                self.in_delay_slot = true;
            }
            OP_BEQ => {
                if self.reg(rs) == self.reg(rt) {
                    self.branch(imm16);
                }
                self.in_delay_slot = true;
            }
            OP_BNE => {
                if self.reg(rs) != self.reg(rt) {
                    self.branch(imm16);
                }
                self.in_delay_slot = true;
            }
            OP_BLEZ => {
                if (self.reg(rs) as i32) <= 0 {
                    self.branch(imm16);
                }
                self.in_delay_slot = true;
            }
            OP_BGTZ => {
                if (self.reg(rs) as i32) > 0 {
                    self.branch(imm16);
                }
                self.in_delay_slot = true;
            }

            OP_ADDI => {
                let a = self.reg(rs) as i32;
                let b = imm_se as i32;
                match a.checked_add(b) {
                    Some(result) => self.set_reg(rt, result as u32),
                    None => {
                        self.fault(current_pc, was_in_delay, opcode, EXCODE_OVF);
                    }
                }
            }
            OP_ADDIU => {
                self.set_reg(rt, self.reg(rs).wrapping_add(imm_se));
            }
            OP_SLTI => {
                let val = if (self.reg(rs) as i32) < (imm_se as i32) {
                    1
                } else {
                    0
                };
                self.set_reg(rt, val);
            }
            OP_SLTIU => {
                let val = if self.reg(rs) < imm_se { 1 } else { 0 };
                self.set_reg(rt, val);
            }
            OP_ANDI => {
                self.set_reg(rt, self.reg(rs) & imm16);
            }
            OP_ORI => {
                self.set_reg(rt, self.reg(rs) | imm16);
            }
            OP_XORI => {
                self.set_reg(rt, self.reg(rs) ^ imm16);
            }
            OP_LUI => {
                self.set_reg(rt, imm16 << 16);
            }

            // ================================================================
            // COP0 — System Control Coprocessor
            // ================================================================
            OP_COP0 => {
                match rs {
                    _ if !self.is_usable(0) => {
                        self.fault(current_pc, was_in_delay, opcode, EXCODE_CPU);
                    }
                    0x00 => {
                        // MFC0 rt, rd — Move from COP0
                        if matches!(rd, 0..=2 | 4 | 10) {
                            self.fault(current_pc, was_in_delay, opcode, EXCODE_RI);
                        } else {
                            let val = self.cop0[rd as usize];
                            self.set_load(rt, val);
                        }
                    }
                    0x04 => {
                        // MTC0 rt, rd — Move to COP0
                        let val = self.reg(rt);
                        match rd as usize {
                            // Cause: only the software interrupt bits are writable
                            COP0_CAUSE => {
                                self.cop0[COP0_CAUSE] =
                                    (self.cop0[COP0_CAUSE] & !0x300) | (val & 0x300);
                            }
                            // Read-only: BadVaddr, PRId, EPC
                            COP0_BADVADDR | COP0_PRID | COP0_EPC | COP0_JUMPDEST => {}
                            r => self.cop0[r] = val,
                        }
                    }
                    0x10 => {
                        // RFE — Return from exception
                        // Restore KU/IE stack (right-shift bits 0-5 by 2)
                        let sr = self.cop0[COP0_SR];
                        self.cop0[COP0_SR] = (sr & !0x0F) | ((sr >> 2) & 0x0F);
                    }
                    _ => {
                        // Unknown COP0 sub-op
                    }
                }
            }

            // ================================================================
            // COP1 / COP3 — Not present on PS1 (trigger CopUnusable)
            // ================================================================
            OP_COP1 | OP_COP3 => {
                if !self.is_usable(opcode & 3) {
                    self.fault(current_pc, was_in_delay, opcode, EXCODE_CPU);
                }
            }

            // ================================================================
            // COP2 — GTE (Geometry Transform Engine)
            // ================================================================
            OP_COP2 => {
                if self.cop0[COP0_SR] & SR_CU2 == 0 {
                    self.fault(current_pc, was_in_delay, opcode, EXCODE_CPU);
                } else if rs & 0x10 != 0 {
                    // COP2 command (bit 25 set): execute GTE operation
                    self.run_gte(instruction);
                } else {
                    self.wait_gte();
                    match rs {
                        0x00 => {
                            // MFC2 rt, rd — Move from GTE data register
                            let val = self.gte.read_data(rd as usize);
                            self.set_load(rt, val);
                        }
                        0x02 => {
                            // CFC2 rt, rd — Move from GTE control register
                            let val = self.gte.read_control(rd as usize);
                            self.set_load(rt, val);
                        }
                        0x04 => {
                            // MTC2 rt, rd — Move to GTE data register
                            self.gte.write_data(rd as usize, self.reg(rt));
                        }
                        0x06 => {
                            // CTC2 rt, rd — Move to GTE control register
                            self.gte.write_control(rd as usize, self.reg(rt));
                        }
                        _ => {}
                    }
                }
            }

            // ================================================================
            // Load instructions
            // ================================================================
            // Loads and stores: 20h to 2Eh for the CPU, 30h and 38h on for coprocessors
            0x20..=0x26 | 0x28..=0x2B | 0x2E | 0x30..=0x33 | 0x38..=0x3B => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                if let Err(excode) = self.load_store(opcode, rt, addr) {
                    self.fault(current_pc, was_in_delay, opcode, excode);
                }
            }

            _ => {
                // Reserved / unimplemented opcode
                self.fault(current_pc, was_in_delay, opcode, EXCODE_RI);
            }
        }

        self.retire_pending_load();

        self.finish_step()
    }

    /// End the step in an exception instead of an instruction.
    fn exception_before(&mut self, excode: u32) -> u32 {
        self.flush_loads();
        self.exception(excode);
        self.finish_step()
    }

    fn finish_step(&mut self) -> u32 {
        let cycles = 1 + self.stall;
        self.cycles += u64::from(cycles);
        cycles
    }
}

// ============================================================================
// Tests
// ============================================================================

#[cfg(test)]
mod tests {
    use super::*;

    /// Simple test memory: 4MB flat address space.
    struct TestMemory {
        data: Vec<u8>,
        is_irq: bool,
    }

    impl TestMemory {
        fn new() -> Self {
            Self {
                data: vec![0; 4 * 1024 * 1024],
                is_irq: false,
            }
        }
    }

    impl MemoryR3000A for TestMemory {
        fn irq_pending(&self) -> bool {
            self.is_irq
        }

        fn is_bus_error(&self, phys: u32, _is_fetch: bool) -> bool {
            (0x1000_0000..0x1100_0000).contains(&phys)
        }

        fn read_byte(&mut self, addr: u32) -> u8 {
            let addr = (addr & 0x1FFF_FFFF) as usize % self.data.len();
            self.data.get(addr).copied().unwrap_or(0)
        }

        fn read_halfword(&mut self, addr: u32) -> u16 {
            let addr = (addr & 0x1FFF_FFFF) as usize % self.data.len();
            let lo = self.data.get(addr).copied().unwrap_or(0) as u16;
            let hi = self.data.get(addr + 1).copied().unwrap_or(0) as u16;
            lo | (hi << 8)
        }

        fn read_word(&mut self, addr: u32) -> u32 {
            let addr = (addr & 0x1FFF_FFFF) as usize % self.data.len();
            let b0 = self.data.get(addr).copied().unwrap_or(0) as u32;
            let b1 = self.data.get(addr + 1).copied().unwrap_or(0) as u32;
            let b2 = self.data.get(addr + 2).copied().unwrap_or(0) as u32;
            let b3 = self.data.get(addr + 3).copied().unwrap_or(0) as u32;
            b0 | (b1 << 8) | (b2 << 16) | (b3 << 24)
        }

        fn write_byte(&mut self, addr: u32, val: u8) {
            let addr = (addr & 0x1FFF_FFFF) as usize % self.data.len();
            if addr < self.data.len() {
                self.data[addr] = val;
            }
        }

        fn write_halfword(&mut self, addr: u32, val: u16) {
            let addr = (addr & 0x1FFF_FFFF) as usize % self.data.len();
            if addr + 1 < self.data.len() {
                self.data[addr] = val as u8;
                self.data[addr + 1] = (val >> 8) as u8;
            }
        }

        fn write_word(&mut self, addr: u32, val: u32) {
            let addr = (addr & 0x1FFF_FFFF) as usize % self.data.len();
            if addr + 3 < self.data.len() {
                self.data[addr] = val as u8;
                self.data[addr + 1] = (val >> 8) as u8;
                self.data[addr + 2] = (val >> 16) as u8;
                self.data[addr + 3] = (val >> 24) as u8;
            }
        }
    }

    fn write_instr(mem: &mut TestMemory, addr: u32, instr: u32) {
        let phys = (addr & 0x1FFF_FFFF) as usize % mem.data.len();
        mem.data[phys] = instr as u8;
        mem.data[phys + 1] = (instr >> 8) as u8;
        mem.data[phys + 2] = (instr >> 16) as u8;
        mem.data[phys + 3] = (instr >> 24) as u8;
    }

    fn make_cpu() -> CpuR3000A<TestMemory> {
        CpuR3000A::new(TestMemory::new())
    }

    // Instruction encoding helpers
    fn encode_r(funct: u32, rs: u32, rt: u32, rd: u32, sa: u32) -> u32 {
        (rs << 21) | (rt << 16) | (rd << 11) | (sa << 6) | funct
    }

    fn encode_i(op: u32, rs: u32, rt: u32, imm: u16) -> u32 {
        (op << 26) | (rs << 21) | (rt << 16) | imm as u32
    }

    fn encode_j(op: u32, target: u32) -> u32 {
        (op << 26) | (target & 0x03FF_FFFF)
    }

    #[test]
    fn test_reset_vector() {
        let cpu = make_cpu();
        assert_eq!(cpu.pc, 0xBFC0_0000);
    }

    #[test]
    fn test_r0_always_zero() {
        let mut cpu = make_cpu();
        cpu.set_reg(0, 0xDEAD_BEEF);
        assert_eq!(cpu.gpr[0], 0);
    }

    #[test]
    fn test_lui() {
        let mut cpu = make_cpu();
        // LUI r1, 0x1234
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_LUI, 0, 1, 0x1234));
        // NOP (so load delay resolves)
        write_instr(&mut cpu.memory, 0xBFC0_0004, 0);
        cpu.step();
        cpu.step();
        assert_eq!(cpu.gpr[1], 0x1234_0000);
    }

    #[test]
    fn test_ori() {
        let mut cpu = make_cpu();
        // LUI r1, 0x8000
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_LUI, 0, 1, 0x8000));
        // ORI r1, r1, 0x0001
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_ORI, 1, 1, 0x0001));
        // NOP
        write_instr(&mut cpu.memory, 0xBFC0_0008, 0);
        cpu.step();
        cpu.step();
        cpu.step();
        assert_eq!(cpu.gpr[1], 0x8000_0001);
    }

    #[test]
    fn test_addiu() {
        let mut cpu = make_cpu();
        // ADDIU r2, r0, 42
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 2, 42));
        write_instr(&mut cpu.memory, 0xBFC0_0004, 0);
        cpu.step();
        cpu.step();
        assert_eq!(cpu.gpr[2], 42);
    }

    #[test]
    fn test_addu() {
        let mut cpu = make_cpu();
        // ADDIU r1, r0, 10
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 1, 10));
        // ADDIU r2, r0, 20
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_ADDIU, 0, 2, 20));
        // ADDU r3, r1, r2
        write_instr(
            &mut cpu.memory,
            0xBFC0_0008,
            encode_r(FUNCT_ADDU, 1, 2, 3, 0),
        );
        // NOP
        write_instr(&mut cpu.memory, 0xBFC0_000C, 0);
        cpu.step(); // ADDIU r1
        cpu.step(); // ADDIU r2 (r1 resolved)
        cpu.step(); // ADDU r3 (r2 resolved)
        cpu.step(); // NOP
        assert_eq!(cpu.gpr[3], 30);
    }

    #[test]
    fn test_subu() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 1, 100));
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_ADDIU, 0, 2, 30));
        write_instr(
            &mut cpu.memory,
            0xBFC0_0008,
            encode_r(FUNCT_SUBU, 1, 2, 3, 0),
        );
        write_instr(&mut cpu.memory, 0xBFC0_000C, 0);
        cpu.step();
        cpu.step();
        cpu.step();
        cpu.step();
        assert_eq!(cpu.gpr[3], 70);
    }

    #[test]
    fn test_and_or_xor() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 1, 0xFF));
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_ADDIU, 0, 2, 0x0F));
        // AND r3, r1, r2
        write_instr(
            &mut cpu.memory,
            0xBFC0_0008,
            encode_r(FUNCT_AND, 1, 2, 3, 0),
        );
        write_instr(&mut cpu.memory, 0xBFC0_000C, 0);
        for _ in 0..4 {
            cpu.step();
        }
        assert_eq!(cpu.gpr[3], 0x0F);
    }

    #[test]
    fn test_slt() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 1, 5));
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_ADDIU, 0, 2, 10));
        // SLT r3, r1, r2 (5 < 10 = 1)
        write_instr(
            &mut cpu.memory,
            0xBFC0_0008,
            encode_r(FUNCT_SLT, 1, 2, 3, 0),
        );
        write_instr(&mut cpu.memory, 0xBFC0_000C, 0);
        for _ in 0..4 {
            cpu.step();
        }
        assert_eq!(cpu.gpr[3], 1);
    }

    #[test]
    fn test_shift() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 1, 1));
        // SLL r2, r1, 4 (1 << 4 = 16)
        write_instr(
            &mut cpu.memory,
            0xBFC0_0004,
            encode_r(FUNCT_SLL, 0, 1, 2, 4),
        );
        write_instr(&mut cpu.memory, 0xBFC0_0008, 0);
        for _ in 0..3 {
            cpu.step();
        }
        assert_eq!(cpu.gpr[2], 16);
    }

    #[test]
    fn test_mult_div() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_ADDIU, 0, 1, 7));
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_ADDIU, 0, 2, 3));
        // MULTU r1, r2
        write_instr(
            &mut cpu.memory,
            0xBFC0_0008,
            encode_r(FUNCT_MULTU, 1, 2, 0, 0),
        );
        // MFLO r3
        write_instr(
            &mut cpu.memory,
            0xBFC0_000C,
            encode_r(FUNCT_MFLO, 0, 0, 3, 0),
        );
        write_instr(&mut cpu.memory, 0xBFC0_0010, 0);
        for _ in 0..5 {
            cpu.step();
        }
        assert_eq!(cpu.gpr[3], 21); // 7 * 3 = 21
    }

    #[test]
    fn test_sw_lw() {
        let mut cpu = make_cpu();
        // ADDIU r1, r0, 0x1234  (value to store)
        write_instr(
            &mut cpu.memory,
            0xBFC0_0000,
            encode_i(OP_ADDIU, 0, 1, 0x1234),
        );
        // LUI r2, 0x8000 (base address)
        write_instr(&mut cpu.memory, 0xBFC0_0004, encode_i(OP_LUI, 0, 2, 0x8000));
        // SW r1, 0(r2) (store to 0x80000000)
        write_instr(&mut cpu.memory, 0xBFC0_0008, encode_i(OP_SW, 2, 1, 0));
        // LW r3, 0(r2) (load back)
        write_instr(&mut cpu.memory, 0xBFC0_000C, encode_i(OP_LW, 2, 3, 0));
        // NOP (let load delay resolve)
        write_instr(&mut cpu.memory, 0xBFC0_0010, 0);
        for _ in 0..5 {
            cpu.step();
        }
        assert_eq!(cpu.gpr[3], 0x1234);
    }

    #[test]
    fn test_j_jump() {
        let mut cpu = make_cpu();
        // J 0x1FC00010 (maps to 0xBFC00010 in upper segment)
        // target field = 0x1FC00010 >> 2 = 0x07F00004
        write_instr(
            &mut cpu.memory,
            0xBFC0_0000,
            encode_j(OP_J, 0xBFC0_0010 >> 2),
        );
        // NOP (delay slot)
        write_instr(&mut cpu.memory, 0xBFC0_0004, 0);
        // ADDIU r1, r0, 0x42 (at target)
        write_instr(&mut cpu.memory, 0xBFC0_0010, encode_i(OP_ADDIU, 0, 1, 0x42));
        write_instr(&mut cpu.memory, 0xBFC0_0014, 0);
        cpu.step(); // J
        cpu.step(); // delay slot NOP
        cpu.step(); // ADDIU at target
        cpu.step(); // resolve
        assert_eq!(cpu.gpr[1], 0x42);
    }

    #[test]
    fn test_beq_taken() {
        let mut cpu = make_cpu();
        // BEQ r0, r0, +2 (always taken, skip 2 instructions)
        write_instr(&mut cpu.memory, 0xBFC0_0000, encode_i(OP_BEQ, 0, 0, 2));
        // NOP (delay slot, executed)
        write_instr(&mut cpu.memory, 0xBFC0_0004, 0);
        // ADDIU r1, r0, 0xBB (skipped)
        write_instr(&mut cpu.memory, 0xBFC0_0008, encode_i(OP_ADDIU, 0, 1, 0xBB));
        // ADDIU r2, r0, 0xCC (branch target)
        write_instr(&mut cpu.memory, 0xBFC0_000C, encode_i(OP_ADDIU, 0, 2, 0xCC));
        write_instr(&mut cpu.memory, 0xBFC0_0010, 0);
        cpu.step(); // BEQ
        cpu.step(); // delay slot
        cpu.step(); // at target: ADDIU r2
        cpu.step(); // resolve
        assert_eq!(cpu.gpr[1], 0); // Skipped
        assert_eq!(cpu.gpr[2], 0xCC); // Target executed
    }

    #[test]
    fn test_jal_link() {
        let mut cpu = make_cpu();
        // JAL target
        write_instr(
            &mut cpu.memory,
            0xBFC0_0000,
            encode_j(OP_JAL, 0xBFC0_0020 >> 2),
        );
        // NOP (delay slot)
        write_instr(&mut cpu.memory, 0xBFC0_0004, 0);
        cpu.step(); // JAL
        cpu.step(); // delay slot
                    // RA should be address after delay slot = 0xBFC00008
        assert_eq!(cpu.gpr[31], 0xBFC0_0008);
        assert_eq!(cpu.pc, 0xBFC0_0020);
    }

    #[test]
    fn test_syscall_exception() {
        let mut cpu = make_cpu();
        write_instr(
            &mut cpu.memory,
            0xBFC0_0000,
            encode_r(FUNCT_SYSCALL, 0, 0, 0, 0),
        );
        cpu.step();
        // Should jump to boot exception vector (BEV=1 on reset => 0xBFC00180)
        assert_eq!(cpu.pc, 0xBFC0_0180);
        // EPC should point to the syscall instruction
        assert_eq!(cpu.cop0[COP0_EPC], 0xBFC0_0000);
        // Cause exception code should be SYSCALL (8)
        assert_eq!((cpu.cop0[COP0_CAUSE] & CAUSE_EXCODE_MASK) >> 2, EXCODE_SYS);
    }

    // ========================================================================
    // GTE FLAG register tests
    // ========================================================================

    /// Run a short program placed at 0x1000 and return the CPU.
    fn run_program(prog: &[u32], data: &[(u32, u32)], steps: usize) -> CpuR3000A<TestMemory> {
        let mut cpu = make_cpu();
        for (i, &ins) in prog.iter().enumerate() {
            write_instr(&mut cpu.memory, 0x1000 + i as u32 * 4, ins);
        }
        for &(addr, val) in data {
            write_instr(&mut cpu.memory, addr, val);
        }
        cpu.jump_to(0x1000);
        for _ in 0..steps {
            cpu.step();
        }
        cpu
    }

    const LW: u32 = 0x23;
    const ADDIU: u32 = 0x09;

    #[test]
    fn load_delay_slot_sees_old_value() {
        // r1 = 7; LW r1,0x100(r0); ADDU r2,r1,r0 (delay slot); ADDU r3,r1,r0
        let cpu = run_program(
            &[
                encode_i(ADDIU, 0, 1, 7),
                encode_i(LW, 0, 1, 0x100),
                0x0020_1021, // addu r2, r1, r0
                0x0020_1821, // addu r3, r1, r0
            ],
            &[(0x100, 0xDEAD_BEEF)],
            4,
        );
        assert_eq!(cpu.gpr[2], 7, "delay slot must see the old value");
        assert_eq!(cpu.gpr[3], 0xDEAD_BEEF);
        assert_eq!(cpu.gpr[1], 0xDEAD_BEEF);
    }

    #[test]
    fn write_in_delay_slot_wins_over_load() {
        let cpu = run_program(
            &[
                encode_i(LW, 0, 1, 0x100),
                encode_i(ADDIU, 0, 1, 5), // writes r1 in the load delay slot
                0,
            ],
            &[(0x100, 0x1234)],
            3,
        );
        assert_eq!(cpu.gpr[1], 5);
    }

    #[test]
    fn back_to_back_loads_to_same_register() {
        let cpu = run_program(
            &[
                encode_i(LW, 0, 1, 0x100),
                encode_i(LW, 0, 1, 0x104),
                0x0020_1021, // addu r2, r1, r0 (sees neither load's value... first is cancelled)
                0,
            ],
            &[(0x100, 0x1111), (0x104, 0x2222)],
            4,
        );
        assert_eq!(cpu.gpr[2], 0, "first load is discarded by the second");
        assert_eq!(cpu.gpr[1], 0x2222);
    }

    #[test]
    fn lwl_lwr_pair_merges_in_flight_load() {
        // Unaligned load of the word at 0x101 using LWR 0x101 / LWL 0x104.
        let cpu = run_program(
            &[
                encode_i(0x26, 0, 1, 0x101), // lwr r1, 0x101(r0)
                encode_i(0x22, 0, 1, 0x104), // lwl r1, 0x104(r0)
                0,
                0,
            ],
            &[(0x100, 0x4433_2211), (0x104, 0x8877_6655)],
            4,
        );
        assert_eq!(cpu.gpr[1], 0x5544_3322);
    }

    #[test]
    fn mtc0_cause_only_writes_software_interrupt_bits() {
        let mut cpu = make_cpu();
        cpu.cop0[COP0_CAUSE] = 0x0000_007C; // excode field must survive
        write_instr(&mut cpu.memory, 0x1000, encode_i(ADDIU, 0, 1, 0x7FFF));
        write_instr(&mut cpu.memory, 0x1004, 0x4081_6800); // mtc0 r1, cause
        cpu.jump_to(0x1000);
        cpu.step();
        cpu.step();
        assert_eq!(cpu.cop0[COP0_CAUSE], 0x0000_037C);
    }

    #[test]
    fn misaligned_fetch_raises_address_error() {
        let mut cpu = make_cpu();
        cpu.cop0[COP0_SR] = 0;
        cpu.jump_to(0x1002);
        cpu.step();
        assert_eq!((cpu.cop0[COP0_CAUSE] & CAUSE_EXCODE_MASK) >> 2, EXCODE_ADEL);
        assert_eq!(cpu.cop0[COP0_BADVADDR], 0x1002);
        assert_eq!(cpu.pc, 0x8000_0080);
    }

    #[test]
    fn write_queue_buffers_four_stores() {
        let mut q = WriteQueue::default();
        // Four stores of 8 cycles each fit without stalling
        for _ in 0..4 {
            assert_eq!(q.push(0, 3, 5), 0);
        }
        // Bus busy 3..23; the fifth waits for the oldest (done at 8)
        assert_eq!(q.push(0, 3, 5), 8);
        // Draining at 10 waits for the last one: 3 + 5 * 5 = 28
        assert_eq!(q.drain(10), 18);
        assert!(q.is_empty());
        // Completed stores leave the queue on their own
        assert_eq!(q.push(100, 3, 5), 0);
        assert_eq!(q.drain(200), 0);
    }

    #[test]
    fn icache_line_fill_and_hits() {
        let mut cache = ICache::default();
        let read = |addr| addr + 0x100;
        assert_eq!(cache.fill(0x1004, read), 3);
        let words = [0x1000, 0x1004, 0x1008, 0x100C, 0x1010].map(|a| cache.lookup(a));
        assert_eq!(
            words,
            [None, Some(0x1104), Some(0x1108), Some(0x110C), None]
        );
        assert_eq!(cache.fill(0x1000, read), 4);
        assert_eq!(cache.lookup(0x1000), Some(0x1100));
        assert_eq!(cache.lookup(0x2004), None, "same line, different tag");
        assert_eq!(cache.fill(0x2000, read), 4);
        cache.invalidate(0x2000);
        assert_eq!(cache.lookup(0x2004), None);
    }

    #[test]
    fn mflo_waits_for_div() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0x1000, encode_i(ADDIU, 0, 1, 100));
        write_instr(&mut cpu.memory, 0x1004, encode_i(ADDIU, 0, 2, 7));
        write_instr(&mut cpu.memory, 0x1008, 0x0022_001A); // div r1, r2
        write_instr(&mut cpu.memory, 0x100C, 0x0000_1812); // mflo r3
        cpu.jump_to(0x1000);
        let total: u32 = (0..4).map(|_| cpu.step()).sum();
        assert_eq!(cpu.gpr[3], 14);
        assert!(total >= 36, "DIV latency must stall MFLO (took {total})");
    }

    fn exception_code(cpu: &CpuR3000A<TestMemory>) -> u32 {
        (cpu.cop0[COP0_CAUSE] & CAUSE_EXCODE_MASK) >> 2
    }

    #[test]
    fn unmapped_addresses_raise_bus_errors() {
        // LUI r1, 0x1000; LW r2, 0(r1)
        let program = [encode_i(0x0F, 0, 1, 0x1000), encode_i(LW, 1, 2, 0)];
        let cpu = run_program(&program, &[], 2);
        assert_eq!(exception_code(&cpu), EXCODE_DBE);
        assert_eq!(cpu.cop0[COP0_EPC], 0x1004);

        let mut cpu = make_cpu();
        cpu.jump_to(0x1000_0000);
        cpu.step();
        assert_eq!(exception_code(&cpu), EXCODE_IBE);
    }

    #[test]
    fn an_interrupt_waits_one_instruction_after_mtc0_enables_it() {
        let mut cpu = make_cpu();
        write_instr(&mut cpu.memory, 0x1000, encode_i(ADDIU, 0, 1, 0x0401));
        write_instr(&mut cpu.memory, 0x1004, 0x4081_6000); // mtc0 r1, sr
        write_instr(&mut cpu.memory, 0x1008, encode_i(ADDIU, 0, 2, 1));
        write_instr(&mut cpu.memory, 0x100C, encode_i(ADDIU, 0, 3, 1));
        cpu.cop0[COP0_SR] = 0;
        cpu.memory.is_irq = true;
        cpu.jump_to(0x1000);
        for _ in 0..4 {
            cpu.step();
        }
        assert_eq!((cpu.gpr[2], cpu.gpr[3]), (1, 0));
        assert_eq!(cpu.cop0[COP0_EPC], 0x100C);
        assert_eq!(exception_code(&cpu), EXCODE_INT);
        assert_eq!(cpu.pc, 0x8000_0080);
    }

    #[test]
    fn a_pc_breakpoint_uses_the_debug_vector() {
        let mut cpu = make_cpu();
        cpu.cop0[COP0_SR] = 0;
        cpu.cop0[COP0_BPC] = 0x1004;
        cpu.cop0[COP0_BPCM] = 0xFFFF_FFFF;
        cpu.cop0[COP0_DCIC] = dcic::TRAP | dcic::IN_USER | dcic::ENABLE | dcic::ENABLE_PC;
        cpu.jump_to(0x1000);
        cpu.step();
        assert_eq!(cpu.pc, 0x1004);
        cpu.step();
        assert_eq!(cpu.pc, 0x8000_0040);
        assert_eq!(cpu.cop0[COP0_EPC], 0x1004);
        assert_eq!(exception_code(&cpu), EXCODE_BP);
        assert_eq!(cpu.cop0[COP0_DCIC] & 3, dcic::HIT | dcic::HIT_PC);
    }
}

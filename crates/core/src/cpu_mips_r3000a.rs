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

    /// Whether the instruction cache is enabled (PS1: cache control register
    /// bit 11). Default: false (every fetch goes to memory).
    fn icache_enabled(&self) -> bool {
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
#[allow(dead_code)]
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

// ============================================================================
// Exception codes
// ============================================================================

const EXCODE_INT: u32 = 0x00; // Interrupt
const EXCODE_ADEL: u32 = 0x04; // Address error (load/fetch)
const EXCODE_ADES: u32 = 0x05; // Address error (store)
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
// GTE (Geometry Transform Engine) — COP2
// ============================================================================

/// UNR reciprocal approximation table (257 bytes).
/// Kept for future hardware-accurate perspective divide implementation.
/// The hardware uses this table for Newton-Raphson 1/D approximation;
/// `unr_divide` currently uses exact integer division instead.
/// Reference: nocash PSX-SPX "GTE Division Inaccuracy"
#[allow(dead_code)]
const UNR_TABLE: [u8; 257] = [
    0xFF, 0xFD, 0xFB, 0xF9, 0xF7, 0xF5, 0xF3, 0xF1, 0xEF, 0xEE, 0xEC, 0xEA, 0xE8, 0xE6, 0xE4, 0xE3,
    0xE1, 0xDF, 0xDD, 0xDC, 0xDA, 0xD8, 0xD6, 0xD5, 0xD3, 0xD1, 0xD0, 0xCE, 0xCC, 0xCB, 0xC9, 0xC7,
    0xC6, 0xC4, 0xC3, 0xC1, 0xBF, 0xBE, 0xBC, 0xBB, 0xB9, 0xB8, 0xB6, 0xB4, 0xB3, 0xB1, 0xB0, 0xAE,
    0xAD, 0xAB, 0xAA, 0xA8, 0xA7, 0xA5, 0xA4, 0xA2, 0xA1, 0x9F, 0x9E, 0x9C, 0x9B, 0x99, 0x98, 0x97,
    0x95, 0x94, 0x92, 0x91, 0x90, 0x8E, 0x8D, 0x8C, 0x8A, 0x89, 0x87, 0x86, 0x85, 0x83, 0x82, 0x81,
    0x7F, 0x7E, 0x7D, 0x7B, 0x7A, 0x79, 0x77, 0x76, 0x75, 0x74, 0x72, 0x71, 0x70, 0x6E, 0x6D, 0x6C,
    0x6B, 0x69, 0x68, 0x67, 0x66, 0x64, 0x63, 0x62, 0x61, 0x5F, 0x5E, 0x5D, 0x5C, 0x5A, 0x59, 0x58,
    0x57, 0x56, 0x54, 0x53, 0x52, 0x51, 0x50, 0x4E, 0x4D, 0x4C, 0x4B, 0x4A, 0x48, 0x47, 0x46, 0x45,
    0x44, 0x43, 0x41, 0x40, 0x3F, 0x3E, 0x3D, 0x3C, 0x3A, 0x39, 0x38, 0x37, 0x36, 0x35, 0x34, 0x32,
    0x31, 0x30, 0x2F, 0x2E, 0x2D, 0x2C, 0x2B, 0x29, 0x28, 0x27, 0x26, 0x25, 0x24, 0x23, 0x22, 0x21,
    0x20, 0x1F, 0x1E, 0x1D, 0x1C, 0x1B, 0x1A, 0x19, 0x18, 0x17, 0x16, 0x15, 0x14, 0x13, 0x12, 0x11,
    0x10, 0x0F, 0x0E, 0x0D, 0x0C, 0x0B, 0x0A, 0x09, 0x08, 0x07, 0x06, 0x05, 0x04, 0x03, 0x02, 0x01,
    0x00, // index 192
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
    0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
];

/// GTE data registers (32 × 32-bit)
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct GteRegisters {
    /// Data registers (COP2 data, accessed via MFC2/MTC2/LWC2/SWC2)
    pub data: [u32; 32],
    /// Control registers (COP2 control, accessed via CFC2/CTC2)
    pub control: [u32; 32],
}

impl GteRegisters {
    pub fn new() -> Self {
        Self::default()
    }

    // ========================================================================
    // Helper: perspective divide H/SZ3 → quotient in [0, 0x1FFFF]
    // Sets FLAG bit 17 (divide overflow) when SZ3*2 ≤ H.
    // Uses exact integer division (mathematically equivalent to the hardware
    // UNR approximation for correctly-set-up geometry).
    // ========================================================================
    fn unr_divide(&mut self, lhs: u32, rhs: u32) -> u32 {
        // Use saturating_mul to avoid u32 overflow in the 2× comparison
        if rhs.saturating_mul(2) <= lhs {
            self.control[31] |= 1 << 17;
            return 0x1FFFF;
        }
        let result = ((lhs as u64) << 16) / (rhs as u64);
        result.min(0x1FFFF) as u32
    }

    // ========================================================================
    // Helper: set MAC1/MAC2/MAC3 (44-bit arithmetic)
    //   i   = 1, 2, or 3
    //   val = raw 44-bit signed accumulator value (i64)
    //   sf  = shift amount: 0 or 12  (extracted from command as sf_bit * 12)
    // Sets overflow flags in FLAG (control[31]) and stores the shifted i32.
    // ========================================================================
    fn set_mac(&mut self, i: usize, val: i64, sf: u32) {
        const MAC_MAX: i64 = (1i64 << 43) - 1;
        const MAC_MIN: i64 = -(1i64 << 43);
        if val > MAC_MAX {
            self.control[31] |= 1 << (31 - i); // bits 30/29/28 for MAC1/2/3
        }
        if val < MAC_MIN {
            self.control[31] |= 1 << (28 - i); // bits 27/26/25
        }
        self.data[24 + i] = (val >> sf) as i32 as u32;
    }

    // ========================================================================
    // Helper: set MAC0 (32-bit accumulator for MAC0-specific ops)
    // MAC0 has no dedicated FLAG overflow bits on the PS1 GTE; the value is
    // simply truncated to 32 bits.  Overflow detection for SZ3/OTZ saturation
    // (FLAG bit 16) and divide overflow (FLAG bit 17) is handled separately
    // by push_sz, cmd_avsz3/4, and unr_divide respectively.
    // ========================================================================
    fn set_mac0(&mut self, val: i64) {
        self.data[24] = val as i32 as u32;
    }

    // ========================================================================
    // Helper: set IR1/IR2/IR3 with saturation
    //   i   = 1, 2, or 3  →  stored in data[8+i]
    //   lm  = 1 → clamp to [0, 0x7FFF];  0 → clamp to [-0x8000, 0x7FFF]
    // Sets FLAG bit 24/23/22 for IR1/2/3.
    // ========================================================================
    fn set_ir(&mut self, i: usize, val: i32, lm: u32) {
        let (lo, hi) = if lm != 0 {
            (0i32, 0x7FFF)
        } else {
            (-0x8000i32, 0x7FFF)
        };
        let clamped = val.clamp(lo, hi);
        if clamped != val {
            self.control[31] |= 1 << (25 - i); // bits 24/23/22 for IR1/2/3
        }
        // Store only the lower 16 bits; upper bits are zero per register spec
        self.data[8 + i] = (clamped as u16) as u32;
    }

    // ========================================================================
    // Helper: set IR0 (depth-cue factor), clamped to [0, 0x1000]
    // Sets FLAG bit 18 (IR0 saturated) and bit 13 (copy of bit 18) on saturation.
    // ========================================================================
    fn set_ir0(&mut self, val: i32) {
        let clamped = val.clamp(0, 0x1000);
        if clamped != val {
            self.control[31] |= (1 << 18) | (1 << 13);
        }
        self.data[8] = clamped as u32;
    }

    // ========================================================================
    // Helper: push to the SZ (screen Z) FIFO: [SZ0,SZ1,SZ2,SZ3] ← [SZ1,SZ2,SZ3,new]
    // New value is clamped to [0, 0xFFFF]; sets FLAG bit 16 (SZ3 saturated) if clamped.
    // ========================================================================
    fn push_sz(&mut self, val: i32) {
        self.data[16] = self.data[17];
        self.data[17] = self.data[18];
        self.data[18] = self.data[19];
        let clamped = val.clamp(0, 0xFFFF);
        if clamped != val {
            self.control[31] |= 1 << 16; // SZ3 saturated
        }
        self.data[19] = clamped as u32;
    }

    // ========================================================================
    // Helper: push to the SXY (screen XY) FIFO: [SXY0,SXY1,SXY2] ← [SXY1,SXY2,new]
    // x and y are saturated to [-0x400, 0x3FF]; flags bits 15 (SX2) / 14 (SY2).
    // ========================================================================
    fn push_sxy(&mut self, x: i64, y: i64) {
        let sx = if !(-0x400..=0x3FF).contains(&x) {
            self.control[31] |= 1 << 15;
            x.clamp(-0x400, 0x3FF) as i32
        } else {
            x as i32
        };
        let sy = if !(-0x400..=0x3FF).contains(&y) {
            self.control[31] |= 1 << 14;
            y.clamp(-0x400, 0x3FF) as i32
        } else {
            y as i32
        };
        self.data[12] = self.data[13];
        self.data[13] = self.data[14];
        // Pack: SY in upper 16 bits, SX in lower 16 bits (each treated as i16)
        self.data[14] = ((sy as u16 as u32) << 16) | (sx as u16 as u32);
    }

    // ========================================================================
    // Helper: push to the RGB FIFO: [RGB0,RGB1,RGB2] ← [RGB1,RGB2,new]
    // R/G/B are saturated to [0, 255]; flag bits 21/20/19.
    // ========================================================================
    fn push_rgb(&mut self, r: i32, g: i32, b: i32, code: u32) {
        let mut sat = |v: i32, bit: u32| -> u32 {
            if !(0..=0xFF).contains(&v) {
                self.control[31] |= 1 << bit;
                v.clamp(0, 0xFF) as u32
            } else {
                v as u32
            }
        };
        let r = sat(r, 21);
        let g = sat(g, 20);
        let b = sat(b, 19);
        self.data[20] = self.data[21];
        self.data[21] = self.data[22];
        self.data[22] = ((code & 0xFF) << 24) | (b << 16) | (g << 8) | r;
    }

    // ========================================================================
    // Execute a GTE command.
    // `command` is bits 0–24 of the COP2 instruction word.
    // ========================================================================
    pub fn execute(&mut self, command: u32) {
        let opcode = command & 0x3F;

        // Clear all FLAG error bits before each new command (bits 31..12 reset to 0).
        // Bits 11..0 are always zero (reserved) so a full reset to 0 is correct.
        self.control[31] = 0;

        match opcode {
            0x01 => self.cmd_rtps(command),
            0x06 => self.cmd_nclip(),
            0x0C => self.cmd_op(command),
            0x10 => self.cmd_dpcs(command),
            0x11 => self.cmd_intpl(command),
            0x12 => self.cmd_mvmva(command),
            0x13 => self.cmd_ncds(command),
            0x14 => self.cmd_cdp(command),
            0x16 => self.cmd_ncdt(command),
            0x1B => self.cmd_nccs(command),
            0x1C => self.cmd_cc(command),
            0x1E => self.cmd_ncs(command),
            0x20 => self.cmd_nct(command),
            0x28 => self.cmd_sqr(command),
            0x29 => self.cmd_dcpl(command),
            0x2A => self.cmd_dpct(command),
            0x2D => self.cmd_avsz3(),
            0x2E => self.cmd_avsz4(),
            0x30 => self.cmd_rtpt(command),
            0x3D => self.cmd_gpf(command),
            0x3E => self.cmd_gpl(command),
            0x3F => self.cmd_ncct(command),
            _ => {}
        }

        // Update FLAG bit 31: error summary (OR of bits 30..13)
        let flag = self.control[31];
        if flag & 0x7F87E000 != 0 {
            self.control[31] = flag | (1 << 31);
        }
    }

    // ========================================================================
    // Internal helpers shared by multiple commands
    // ========================================================================

    /// Extract sf shift amount (0 or 12) and lm flag from command word.
    #[inline(always)]
    fn sf_lm(command: u32) -> (u32, u32) {
        (((command >> 19) & 1) * 12, (command >> 10) & 1)
    }

    /// Read vertex n (0/1/2): returns (vx, vy, vz) as i64.
    fn read_vertex(&self, n: usize) -> (i64, i64, i64) {
        let vxy = self.data[n * 2];
        let vx = vxy as i16 as i64;
        let vy = (vxy >> 16) as i16 as i64;
        let vz = self.data[n * 2 + 1] as i16 as i64;
        (vx, vy, vz)
    }

    /// Apply the rotation matrix to vertex n and store MAC1/2/3 + IR1/2/3.
    /// Returns the raw (pre-sf) MAC3 value for the SZ push.
    fn rtps_vertex(&mut self, command: u32, n: usize) {
        let (sf, lm) = Self::sf_lm(command);
        let (vx, vy, vz) = self.read_vertex(n);

        let rt11 = self.control[0] as i16 as i64;
        let rt12 = (self.control[0] >> 16) as i16 as i64;
        let rt13 = self.control[1] as i16 as i64;
        let rt21 = (self.control[1] >> 16) as i16 as i64;
        let rt22 = self.control[2] as i16 as i64;
        let rt23 = (self.control[2] >> 16) as i16 as i64;
        let rt31 = self.control[3] as i16 as i64;
        let rt32 = (self.control[3] >> 16) as i16 as i64;
        let rt33 = self.control[4] as i16 as i64;

        let trx = self.control[5] as i32 as i64;
        let try_ = self.control[6] as i32 as i64;
        let trz = self.control[7] as i32 as i64;

        // Multiply translation by 0x1000 to align with the 12-bit fractional format
        let mac1 = trx * 0x1000 + rt11 * vx + rt12 * vy + rt13 * vz;
        let mac2 = try_ * 0x1000 + rt21 * vx + rt22 * vy + rt23 * vz;
        let mac3 = trz * 0x1000 + rt31 * vx + rt32 * vy + rt33 * vz;

        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);

        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);

        // SZ FIFO uses MAC3 >> 12 (always 12, independent of sf)
        let sz = (mac3 >> 12) as i32;
        self.push_sz(sz);

        // Perspective divide
        let h = self.control[26] & 0xFFFF;
        let sz3 = self.data[19] & 0xFFFF;
        let div = self.unr_divide(h, sz3);

        let ofx = self.control[24] as i32 as i64;
        let ofy = self.control[25] as i32 as i64;
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;

        let sx = ofx + ir1 * div as i64;
        let sy = ofy + ir2 * div as i64;
        self.push_sxy(sx >> 16, sy >> 16);

        // Depth cueing: MAC0 = DQB + DQA * div
        let dqa = self.control[27] as i16 as i64;
        let dqb = self.control[28] as i32 as i64;
        let mac0 = dqb + dqa * div as i64;
        self.set_mac0(mac0);
        let ir0 = self.data[24] as i32 >> 12;
        self.set_ir0(ir0);
    }

    /// Apply light matrix (LLM) to vertex n → MAC1/2/3 + IR1/2/3.
    fn apply_llm(&mut self, n: usize, sf: u32, lm: u32) {
        let (vx, vy, vz) = self.read_vertex(n);

        let l11 = self.control[8] as i16 as i64;
        let l12 = (self.control[8] >> 16) as i16 as i64;
        let l13 = self.control[9] as i16 as i64;
        let l21 = (self.control[9] >> 16) as i16 as i64;
        let l22 = self.control[10] as i16 as i64;
        let l23 = (self.control[10] >> 16) as i16 as i64;
        let l31 = self.control[11] as i16 as i64;
        let l32 = (self.control[11] >> 16) as i16 as i64;
        let l33 = self.control[12] as i16 as i64;

        let mac1 = l11 * vx + l12 * vy + l13 * vz;
        let mac2 = l21 * vx + l22 * vy + l23 * vz;
        let mac3 = l31 * vx + l32 * vy + l33 * vz;

        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
    }

    /// Apply color matrix (LCM) with background color → MAC1/2/3 + IR1/2/3.
    fn apply_lcm(&mut self, sf: u32, lm: u32) {
        let lr1 = self.control[16] as i16 as i64;
        let lr2 = (self.control[16] >> 16) as i16 as i64;
        let lr3 = self.control[17] as i16 as i64;
        let lg1 = (self.control[17] >> 16) as i16 as i64;
        let lg2 = self.control[18] as i16 as i64;
        let lg3 = (self.control[18] >> 16) as i16 as i64;
        let lb1 = self.control[19] as i16 as i64;
        let lb2 = (self.control[19] >> 16) as i16 as i64;
        let lb3 = self.control[20] as i16 as i64;

        let rbk = self.control[13] as i32 as i64;
        let gbk = self.control[14] as i32 as i64;
        let bbk = self.control[15] as i32 as i64;

        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;

        let mac1 = rbk * 0x1000 + lr1 * ir1 + lr2 * ir2 + lr3 * ir3;
        let mac2 = gbk * 0x1000 + lg1 * ir1 + lg2 * ir2 + lg3 * ir3;
        let mac3 = bbk * 0x1000 + lb1 * ir1 + lb2 * ir2 + lb3 * ir3;

        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
    }

    /// Multiply RGBC color by current IR1/2/3 and accumulate into MAC1/2/3.
    /// Per nocash: [MAC] = [R,G,B]*256 * [IR1,IR2,IR3]  SAR (sf*12).
    /// Returns raw (pre-sf) MAC values for optional subsequent depth-cue use.
    fn color_multiply(&mut self, sf: u32, lm: u32) -> (i64, i64, i64) {
        let r = (self.data[6] & 0xFF) as i64;
        let g = ((self.data[6] >> 8) & 0xFF) as i64;
        let b = ((self.data[6] >> 16) & 0xFF) as i64;
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        let mac1 = (r << 8) * ir1;
        let mac2 = (g << 8) * ir2;
        let mac3 = (b << 8) * ir3;
        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
        (mac1, mac2, mac3)
    }

    /// Depth-cue interpolation: MAC += IR0 * (FC − IR)
    /// Adds far-color contribution to existing raw MAC values (mac1/2/3).
    fn depth_cue_mac(&mut self, mac1: i64, mac2: i64, mac3: i64, sf: u32, lm: u32) {
        let ir0 = self.data[8] as i16 as i64;
        let rfc = self.control[21] as i32 as i64;
        let gfc = self.control[22] as i32 as i64;
        let bfc = self.control[23] as i32 as i64;
        // IR1/2/3 were set by the preceding color_multiply / set_ir call
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        let m1 = mac1 + ir0 * (rfc - ir1);
        let m2 = mac2 + ir0 * (gfc - ir2);
        let m3 = mac3 + ir0 * (bfc - ir3);
        self.set_mac(1, m1, sf);
        self.set_mac(2, m2, sf);
        self.set_mac(3, m3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
    }

    /// Push current MAC1/2/3 (data[25-27]) to the RGB FIFO.
    /// Output color = MAC >> 4, clamped to [0, 255].
    fn push_color_from_mac(&mut self) {
        let code = (self.data[6] >> 24) & 0xFF;
        let r = self.data[25] as i32 >> 4;
        let g = self.data[26] as i32 >> 4;
        let b = self.data[27] as i32 >> 4;
        self.push_rgb(r, g, b, code);
    }

    // ========================================================================
    // DPCS helper: single depth-cue-from-RGBC operation (used by DPCS & DPCT)
    // ========================================================================
    fn dpcs_color(&mut self, r_in: i64, g_in: i64, b_in: i64, sf: u32, lm: u32) {
        let ir0 = self.data[8] as i16 as i64;
        let rfc = self.control[21] as i32 as i64;
        let gfc = self.control[22] as i32 as i64;
        let bfc = self.control[23] as i32 as i64;
        // Formula (nocash): MAC = (FC − R×16) × IR0 + R × 65536
        let mac1 = (rfc - r_in * 0x10) * ir0 + r_in * 0x10000;
        let mac2 = (gfc - g_in * 0x10) * ir0 + g_in * 0x10000;
        let mac3 = (bfc - b_in * 0x10) * ir0 + b_in * 0x10000;
        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
        self.push_color_from_mac();
    }

    // ========================================================================
    // GTE commands
    // ========================================================================

    /// RTPS (0x01): Rotate, Translate, Perspective-transform — single vertex V0.
    fn cmd_rtps(&mut self, command: u32) {
        self.rtps_vertex(command, 0);
    }

    /// RTPT (0x30): Rotate/Translate/Perspective — all three vertices V0/V1/V2.
    fn cmd_rtpt(&mut self, command: u32) {
        self.rtps_vertex(command, 0);
        self.rtps_vertex(command, 1);
        self.rtps_vertex(command, 2);
    }

    /// NCLIP (0x06): Normal clipping — 2D cross product to detect face orientation.
    /// MAC0 = SX0*(SY1−SY2) + SX1*(SY2−SY0) + SX2*(SY0−SY1)
    /// No FLAG bits are set for MAC0 overflow (MAC0 has no dedicated overflow flags).
    fn cmd_nclip(&mut self) {
        let sx0 = self.data[12] as i16 as i64;
        let sy0 = (self.data[12] >> 16) as i16 as i64;
        let sx1 = self.data[13] as i16 as i64;
        let sy1 = (self.data[13] >> 16) as i16 as i64;
        let sx2 = self.data[14] as i16 as i64;
        let sy2 = (self.data[14] >> 16) as i16 as i64;
        let mac0 = sx0 * (sy1 - sy2) + sx1 * (sy2 - sy0) + sx2 * (sy0 - sy1);
        self.set_mac0(mac0);
    }

    /// OP (0x0C): Outer product of IR vectors vs rotation matrix diagonal.
    /// [MAC1,MAC2,MAC3] = [IR3×D2 − IR2×D3,  IR1×D3 − IR3×D1,  IR2×D1 − IR1×D2]
    fn cmd_op(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let d1 = self.control[0] as i16 as i64; // RT11
        let d2 = self.control[2] as i16 as i64; // RT22
        let d3 = self.control[4] as i16 as i64; // RT33
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        self.set_mac(1, ir3 * d2 - ir2 * d3, sf);
        self.set_mac(2, ir1 * d3 - ir3 * d1, sf);
        self.set_mac(3, ir2 * d1 - ir1 * d2, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
    }

    /// DPCS (0x10): Depth Cue Single — interpolate RGBC toward far color via IR0.
    fn cmd_dpcs(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let r = (self.data[6] & 0xFF) as i64;
        let g = ((self.data[6] >> 8) & 0xFF) as i64;
        let b = ((self.data[6] >> 16) & 0xFF) as i64;
        self.dpcs_color(r, g, b, sf, lm);
    }

    /// INTPL (0x11): Interpolate IR1/2/3 toward far color via IR0.
    fn cmd_intpl(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let ir0 = self.data[8] as i16 as i64;
        let rfc = self.control[21] as i32 as i64;
        let gfc = self.control[22] as i32 as i64;
        let bfc = self.control[23] as i32 as i64;
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        // MAC = IR * 0x1000 + IR0 * (FC − IR)
        let mac1 = ir1 * 0x1000 + ir0 * (rfc - ir1);
        let mac2 = ir2 * 0x1000 + ir0 * (gfc - ir2);
        let mac3 = ir3 * 0x1000 + ir0 * (bfc - ir3);
        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
        self.push_color_from_mac();
    }

    /// MVMVA (0x12): Multiply Vector by Matrix and Vector Add.
    /// Selects matrix (mx), input vector (v), and translation (cv) from command.
    fn cmd_mvmva(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let mx = (command >> 17) & 3;
        let v = (command >> 15) & 3;
        let cv = (command >> 13) & 3;

        // Select matrix elements
        let (m11, m12, m13, m21, m22, m23, m31, m32, m33) = match mx {
            0 => (
                self.control[0] as i16 as i64,
                (self.control[0] >> 16) as i16 as i64,
                self.control[1] as i16 as i64,
                (self.control[1] >> 16) as i16 as i64,
                self.control[2] as i16 as i64,
                (self.control[2] >> 16) as i16 as i64,
                self.control[3] as i16 as i64,
                (self.control[3] >> 16) as i16 as i64,
                self.control[4] as i16 as i64,
            ),
            1 => (
                self.control[8] as i16 as i64,
                (self.control[8] >> 16) as i16 as i64,
                self.control[9] as i16 as i64,
                (self.control[9] >> 16) as i16 as i64,
                self.control[10] as i16 as i64,
                (self.control[10] >> 16) as i16 as i64,
                self.control[11] as i16 as i64,
                (self.control[11] >> 16) as i16 as i64,
                self.control[12] as i16 as i64,
            ),
            2 => (
                self.control[16] as i16 as i64,
                (self.control[16] >> 16) as i16 as i64,
                self.control[17] as i16 as i64,
                (self.control[17] >> 16) as i16 as i64,
                self.control[18] as i16 as i64,
                (self.control[18] >> 16) as i16 as i64,
                self.control[19] as i16 as i64,
                (self.control[19] >> 16) as i16 as i64,
                self.control[20] as i16 as i64,
            ),
            _ => (0i64, 0, 0, 0, 0, 0, 0, 0, 0), // reserved / garbage
        };

        // Select input vector
        let (v1, v2, v3) = match v {
            0 => self.read_vertex(0),
            1 => self.read_vertex(1),
            2 => self.read_vertex(2),
            _ => (
                self.data[9] as i16 as i64,
                self.data[10] as i16 as i64,
                self.data[11] as i16 as i64,
            ),
        };

        // Select translation vector
        let (cv1, cv2, cv3) = match cv {
            0 => (
                self.control[5] as i32 as i64,
                self.control[6] as i32 as i64,
                self.control[7] as i32 as i64,
            ),
            1 => (
                self.control[13] as i32 as i64,
                self.control[14] as i32 as i64,
                self.control[15] as i32 as i64,
            ),
            2 => (
                self.control[21] as i32 as i64,
                self.control[22] as i32 as i64,
                self.control[23] as i32 as i64,
            ),
            _ => (0i64, 0, 0),
        };

        let mac1 = cv1 * 0x1000 + m11 * v1 + m12 * v2 + m13 * v3;
        let mac2 = cv2 * 0x1000 + m21 * v1 + m22 * v2 + m23 * v3;
        let mac3 = cv3 * 0x1000 + m31 * v1 + m32 * v2 + m33 * v3;
        self.set_mac(1, mac1, sf);
        self.set_mac(2, mac2, sf);
        self.set_mac(3, mac3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
    }

    /// NCS (0x1E): Normal Color Single — light + color matrices, V0.
    fn cmd_ncs(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        self.apply_llm(0, sf, lm);
        self.apply_lcm(sf, lm);
        self.push_color_from_mac();
    }

    /// NCT (0x20): Normal Color Triple — NCS applied to V0, V1, V2.
    fn cmd_nct(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        for v in 0..3 {
            self.apply_llm(v, sf, lm);
            self.apply_lcm(sf, lm);
            self.push_color_from_mac();
        }
    }

    /// NCCS (0x1B): Normal Color Color Single — light + color matrices + RGBC multiply, V0.
    fn cmd_nccs(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        self.apply_llm(0, sf, lm);
        self.apply_lcm(sf, lm);
        self.color_multiply(sf, lm);
        self.push_color_from_mac();
    }

    /// NCCT (0x3F): Normal Color Color Triple — NCCS applied to V0, V1, V2.
    fn cmd_ncct(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        for v in 0..3 {
            self.apply_llm(v, sf, lm);
            self.apply_lcm(sf, lm);
            self.color_multiply(sf, lm);
            self.push_color_from_mac();
        }
    }

    /// NCDS (0x13): Normal Color Depth Single — NCCS + far-color depth cue, V0.
    fn cmd_ncds(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        self.apply_llm(0, sf, lm);
        self.apply_lcm(sf, lm);
        let (mac1, mac2, mac3) = self.color_multiply(sf, lm);
        self.depth_cue_mac(mac1, mac2, mac3, sf, lm);
        self.push_color_from_mac();
    }

    /// NCDT (0x16): Normal Color Depth Triple — NCDS applied to V0, V1, V2.
    fn cmd_ncdt(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        for v in 0..3 {
            self.apply_llm(v, sf, lm);
            self.apply_lcm(sf, lm);
            let (mac1, mac2, mac3) = self.color_multiply(sf, lm);
            self.depth_cue_mac(mac1, mac2, mac3, sf, lm);
            self.push_color_from_mac();
        }
    }

    /// CDP (0x14): Color Depth cue Primitive — LCM on current IR + RGBC multiply + depth cue.
    fn cmd_cdp(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        self.apply_lcm(sf, lm);
        let (mac1, mac2, mac3) = self.color_multiply(sf, lm);
        self.depth_cue_mac(mac1, mac2, mac3, sf, lm);
        self.push_color_from_mac();
    }

    /// CC (0x1C): Color Color — apply LCM to current IR, then RGBC multiply.
    fn cmd_cc(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        self.apply_lcm(sf, lm);
        self.color_multiply(sf, lm);
        self.push_color_from_mac();
    }

    /// DCPL (0x29): Depth Cue Color Light — RGBC×IR depth-cued toward far color.
    fn cmd_dcpl(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let (mac1, mac2, mac3) = self.color_multiply(sf, lm);
        self.depth_cue_mac(mac1, mac2, mac3, sf, lm);
        self.push_color_from_mac();
    }

    /// DPCT (0x2A): Depth Cue Triple — DPCS applied to RGB0, RGB1, RGB2 in the FIFO.
    fn cmd_dpct(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        for i in 0..3 {
            let rgb = self.data[20 + i];
            let r = (rgb & 0xFF) as i64;
            let g = ((rgb >> 8) & 0xFF) as i64;
            let b = ((rgb >> 16) & 0xFF) as i64;
            self.dpcs_color(r, g, b, sf, lm);
        }
    }

    /// SQR (0x28): Square of IR vector — [MAC1,MAC2,MAC3] = [IR1²,IR2²,IR3²].
    fn cmd_sqr(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        self.set_mac(1, ir1 * ir1, sf);
        self.set_mac(2, ir2 * ir2, sf);
        self.set_mac(3, ir3 * ir3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
    }

    /// GPF (0x3D): General Purpose interpolation — [MAC] = IR0 × [IR1,IR2,IR3].
    fn cmd_gpf(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let ir0 = self.data[8] as i16 as i64;
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        self.set_mac(1, ir0 * ir1, sf);
        self.set_mac(2, ir0 * ir2, sf);
        self.set_mac(3, ir0 * ir3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
        self.push_color_from_mac();
    }

    /// GPL (0x3E): General Purpose interpolation with base — [MAC] += IR0 × [IR1,IR2,IR3].
    fn cmd_gpl(&mut self, command: u32) {
        let (sf, lm) = Self::sf_lm(command);
        let ir0 = self.data[8] as i16 as i64;
        let ir1 = self.data[9] as i16 as i64;
        let ir2 = self.data[10] as i16 as i64;
        let ir3 = self.data[11] as i16 as i64;
        // Use existing MAC values as base (shift back up by sf to get raw, then add)
        let mac1_base = (self.data[25] as i32 as i64) << sf;
        let mac2_base = (self.data[26] as i32 as i64) << sf;
        let mac3_base = (self.data[27] as i32 as i64) << sf;
        self.set_mac(1, mac1_base + ir0 * ir1, sf);
        self.set_mac(2, mac2_base + ir0 * ir2, sf);
        self.set_mac(3, mac3_base + ir0 * ir3, sf);
        self.set_ir(1, self.data[25] as i32, lm);
        self.set_ir(2, self.data[26] as i32, lm);
        self.set_ir(3, self.data[27] as i32, lm);
        self.push_color_from_mac();
    }

    /// AVSZ3 (0x2D): Average of SZ1, SZ2, SZ3 → OTZ.
    fn cmd_avsz3(&mut self) {
        let zsf3 = self.control[29] as i16 as i64;
        let sz1 = (self.data[17] & 0xFFFF) as i64;
        let sz2 = (self.data[18] & 0xFFFF) as i64;
        let sz3 = (self.data[19] & 0xFFFF) as i64;
        let mac0 = zsf3 * (sz1 + sz2 + sz3);
        self.set_mac0(mac0);
        let otz = mac0 >> 12;
        let otz_clamped = otz.clamp(0, 0xFFFF);
        if otz_clamped != otz {
            self.control[31] |= 1 << 16; // OTZ saturated
        }
        self.data[7] = otz_clamped as u32;
    }

    /// AVSZ4 (0x2E): Average of SZ0, SZ1, SZ2, SZ3 → OTZ.
    fn cmd_avsz4(&mut self) {
        let zsf4 = self.control[30] as i16 as i64;
        let sz0 = (self.data[16] & 0xFFFF) as i64;
        let sz1 = (self.data[17] & 0xFFFF) as i64;
        let sz2 = (self.data[18] & 0xFFFF) as i64;
        let sz3 = (self.data[19] & 0xFFFF) as i64;
        let mac0 = zsf4 * (sz0 + sz1 + sz2 + sz3);
        self.set_mac0(mac0);
        let otz = mac0 >> 12;
        let otz_clamped = otz.clamp(0, 0xFFFF);
        if otz_clamped != otz {
            self.control[31] |= 1 << 16; // OTZ saturated
        }
        self.data[7] = otz_clamped as u32;
    }
}

// ============================================================================
// MIPS R3000A CPU
// ============================================================================

/// R3000A instruction cache: 4 KB direct mapped, 256 lines of four words.
///
/// Only tags and valid bits are kept (the data always comes from memory);
/// the cache decides how long a fetch takes. A miss fills the line from the
/// requested word to the end of the line. Stores with SR.IsC set go to the
/// cache instead of memory and invalidate the addressed line (this is how
/// the BIOS flushes the cache).
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub struct ICache {
    /// Per line: tag (physical address bits 31..12) or `u32::MAX` if never filled.
    #[serde(with = "crate::serde_state::big_array")]
    tags: [u32; 256],
    /// Per line: valid bit for each of the four words.
    #[serde(with = "crate::serde_state::big_array")]
    valid: [u8; 256],
}

impl Default for ICache {
    fn default() -> Self {
        Self {
            tags: [u32::MAX; 256],
            valid: [0; 256],
        }
    }
}

impl ICache {
    fn line(addr: u32) -> usize {
        ((addr >> 4) & 0xFF) as usize
    }

    /// Look up `phys`; on a miss the line is filled. Returns the number of
    /// words fetched from memory (0 on a hit).
    fn access(&mut self, phys: u32) -> u32 {
        let line = Self::line(phys);
        let tag = phys >> 12;
        let word = (phys >> 2) & 3;
        if self.tags[line] == tag && self.valid[line] & (1 << word) != 0 {
            return 0;
        }
        if self.tags[line] != tag {
            self.tags[line] = tag;
            self.valid[line] = 0;
        }
        // Fill from the requested word to the end of the line
        self.valid[line] |= 0xF & !((1u8 << word) - 1);
        4 - word
    }

    /// Invalidate the line holding `addr` (isolated-cache store).
    fn invalidate(&mut self, addr: u32) {
        self.valid[Self::line(addr)] = 0;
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
    pub gte: GteRegisters,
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
    /// Write queue (bus timing of buffered stores)
    write_queue: WriteQueue,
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
    pub gte: GteRegisters,
    pub cycles: u64,
    pub load_delay: (usize, u32),
    pub pending_load: (usize, u32),
    pub written_reg: usize,
    pub icache: ICache,
    pub stall: u32,
    pub muldiv_ready: u64,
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
            gte: GteRegisters::new(),
            cycles: 0,
            memory,
            load_delay: (0, 0), // No pending load (reg 0 = zero, discarded)
            pending_load: (0, 0),
            written_reg: 0,
            icache: ICache::default(),
            stall: 0,
            muldiv_ready: 0,
            write_queue: WriteQueue::default(),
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
        self.write_queue = WriteQueue::default();
    }

    /// Continue execution at `addr` (used to start side-loaded programs).
    pub fn jump_to(&mut self, addr: u32) {
        self.pc = addr;
        self.next_pc = addr.wrapping_add(4);
        self.in_delay_slot = false;
        self.load_delay = (0, 0);
        self.pending_load = (0, 0);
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
        // KSEG2 (0xC0000000-0xFFFFFFFF): On PS1, only 0xFFFE0130 is used
        match vaddr >> 29 {
            0b100 | 0b101 => vaddr & 0x1FFF_FFFF, // KSEG0 / KSEG1
            0b110 | 0b111 => vaddr & 0x1FFF_FFFF, // KSEG2 (cache control region)
            _ => vaddr,                           // KUSEG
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
    fn fetch(&mut self, pc: u32) -> u32 {
        let phys = self.translate_addr(pc);
        // KUSEG and KSEG0 are cached, KSEG1 is not
        let cached = pc < 0xA000_0000 && self.memory.icache_enabled();
        if cached {
            let words = self.icache.access(phys);
            if words > 0 {
                self.fetch_drain();
                // Line fill: first word at memory speed, the rest one cycle each
                self.stall += self.memory.fetch_cycles(phys) + words - 1;
            }
        } else {
            self.fetch_drain();
            self.stall += self.memory.fetch_cycles(phys).saturating_sub(1);
        }
        self.memory.read_word(phys)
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

    /// A store with the cache isolated goes to the instruction cache only.
    fn isolated_store(&mut self, addr: u32) -> bool {
        if self.cop0[COP0_SR] & SR_ISC != 0 {
            self.icache.invalidate(self.translate_addr(addr));
            return true;
        }
        false
    }

    fn store8(&mut self, addr: u32, val: u8) {
        if self.isolated_store(addr) {
            return;
        }
        let phys = self.translate_addr(addr);
        self.store_timing(phys, 1);
        self.memory.write_byte(phys, val);
    }

    fn store16(&mut self, addr: u32, val: u16) {
        if self.isolated_store(addr) {
            return;
        }
        let phys = self.translate_addr(addr);
        self.store_timing(phys, 2);
        self.memory.write_halfword(phys, val);
    }

    fn store32(&mut self, addr: u32, val: u32) {
        if self.isolated_store(addr) {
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
        // Note: self.pc already advanced past the branch instruction
        // so offset is relative to (branch instruction address + 4)
    }

    // ========================================================================
    // Exception handling
    // ========================================================================

    fn exception(&mut self, excode: u32) {
        // Push the KU/IE stack (fields 0-5 of SR shifted left by 2)
        let sr = self.cop0[COP0_SR];
        self.cop0[COP0_SR] = (sr & !0x3F) | ((sr & 0x0F) << 2);

        // Set exception code in Cause register
        self.cop0[COP0_CAUSE] =
            (self.cop0[COP0_CAUSE] & !CAUSE_EXCODE_MASK) | ((excode << 2) & CAUSE_EXCODE_MASK);

        // Set BD bit if we're in a delay slot
        if self.in_delay_slot {
            self.cop0[COP0_CAUSE] |= CAUSE_BD;
            // EPC points to the branch instruction, not the delay slot
            self.cop0[COP0_EPC] = self.pc.wrapping_sub(4);
        } else {
            self.cop0[COP0_CAUSE] &= !CAUSE_BD;
            self.cop0[COP0_EPC] = self.pc;
        }

        // Jump to exception vector
        let vector = if sr & SR_BEV != 0 {
            0xBFC0_0180 // ROM exception vector
        } else {
            0x8000_0080 // RAM exception vector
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
        // Check for pending interrupts
        let sr = self.cop0[COP0_SR];
        let _cause = self.cop0[COP0_CAUSE];

        // Set hardware IRQ bit in Cause if bus signals an interrupt
        if self.memory.irq_pending() {
            self.cop0[COP0_CAUSE] |= 1 << 10; // IP2 (hardware IRQ)
        } else {
            self.cop0[COP0_CAUSE] &= !(1 << 10);
        }

        // Fire interrupt if enabled and pending
        if sr & SR_IEC != 0 {
            let pending = self.cop0[COP0_CAUSE] & CAUSE_IP_MASK;
            let enabled = sr & SR_IM_MASK;
            if pending & enabled != 0 {
                self.flush_loads();
                self.exception(EXCODE_INT);
                return 1;
            }
        }

        // Instruction fetch from a misaligned address raises AdEL.
        if self.pc & 3 != 0 {
            self.flush_loads();
            self.cop0[COP0_BADVADDR] = self.pc;
            self.exception(EXCODE_ADEL);
            return 1;
        }

        // Fetch instruction
        self.stall = 0;
        let instruction = self.fetch(self.pc);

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
                    self.in_delay_slot = true;
                }
                FUNCT_JALR => {
                    let return_addr = self.next_pc; // Address after delay slot
                    self.next_pc = self.reg(rs);
                    self.set_reg(rd, return_addr);
                    self.in_delay_slot = true;
                }
                FUNCT_SYSCALL => {
                    self.pc = current_pc; // Exception at current instruction
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_SYS);
                }
                FUNCT_BREAK => {
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_BP);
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
                            self.pc = current_pc;
                            self.in_delay_slot = was_in_delay;
                            self.exception(EXCODE_OVF);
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
                            self.pc = current_pc;
                            self.in_delay_slot = was_in_delay;
                            self.exception(EXCODE_OVF);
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
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_RI);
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
                self.in_delay_slot = true;
            }
            OP_JAL => {
                self.set_reg(31, self.next_pc);
                self.next_pc = (self.pc & 0xF000_0000) | (target << 2);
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
                        self.pc = current_pc;
                        self.in_delay_slot = was_in_delay;
                        self.exception(EXCODE_OVF);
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
                    0x00 => {
                        // MFC0 rt, rd — Move from COP0
                        let val = self.cop0[rd as usize];
                        self.set_load(rt, val);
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
                            COP0_BADVADDR | COP0_PRID | COP0_EPC => {}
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
                self.pc = current_pc;
                self.in_delay_slot = was_in_delay;
                self.exception(EXCODE_CPU);
            }

            // ================================================================
            // COP2 — GTE (Geometry Transform Engine)
            // ================================================================
            OP_COP2 => {
                // Check if COP2 is accessible (CU2 bit in SR, bit 30)
                // PS1 BIOS usually sets this early. Some games access without it.
                // For compatibility, allow access regardless.
                if rs & 0x10 != 0 {
                    // COP2 command (bit 25 set): execute GTE operation
                    self.gte.execute(instruction & 0x01FF_FFFF);
                } else {
                    match rs {
                        0x00 => {
                            // MFC2 rt, rd — Move from GTE data register
                            let val = self.gte.data[rd as usize];
                            self.set_load(rt, val);
                        }
                        0x02 => {
                            // CFC2 rt, rd — Move from GTE control register
                            let val = self.gte.control[rd as usize];
                            self.set_load(rt, val);
                        }
                        0x04 => {
                            // MTC2 rt, rd — Move to GTE data register
                            self.gte.data[rd as usize] = self.reg(rt);
                        }
                        0x06 => {
                            // CTC2 rt, rd — Move to GTE control register
                            self.gte.control[rd as usize] = self.reg(rt);
                        }
                        _ => {}
                    }
                }
            }

            // ================================================================
            // Load instructions
            // ================================================================
            OP_LB => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                let val = self.load8(addr) as i8 as i32 as u32;
                self.set_load(rt, val);
            }
            OP_LH => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 1 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADEL);
                } else {
                    let val = self.load16(addr) as i16 as i32 as u32;
                    self.set_load(rt, val);
                }
            }
            OP_LW => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 3 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADEL);
                } else {
                    let val = self.load32(addr);
                    self.set_load(rt, val);
                }
            }
            OP_LBU => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                let val = self.load8(addr) as u32;
                self.set_load(rt, val);
            }
            OP_LHU => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 1 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADEL);
                } else {
                    let val = self.load16(addr) as u32;
                    self.set_load(rt, val);
                }
            }
            OP_LWL => {
                // Load word left (unaligned load helper)
                let addr = self.reg(rs).wrapping_add(imm_se);
                let aligned = addr & !3;
                let mem = self.load32(aligned);
                let cur = self.reg_for_merge(rt);
                let val = match addr & 3 {
                    0 => (cur & 0x00FF_FFFF) | (mem << 24),
                    1 => (cur & 0x0000_FFFF) | (mem << 16),
                    2 => (cur & 0x0000_00FF) | (mem << 8),
                    3 => mem,
                    _ => unreachable!(),
                };
                self.set_load(rt, val);
            }
            OP_LWR => {
                // Load word right (unaligned load helper)
                let addr = self.reg(rs).wrapping_add(imm_se);
                let aligned = addr & !3;
                let mem = self.load32(aligned);
                let cur = self.reg_for_merge(rt);
                let val = match addr & 3 {
                    0 => mem,
                    1 => (cur & 0xFF00_0000) | (mem >> 8),
                    2 => (cur & 0xFFFF_0000) | (mem >> 16),
                    3 => (cur & 0xFFFF_FF00) | (mem >> 24),
                    _ => unreachable!(),
                };
                self.set_load(rt, val);
            }
            OP_LWC2 => {
                // Load word to GTE data register
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 3 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADEL);
                } else {
                    let val = self.load32(addr);
                    self.gte.data[rt as usize] = val;
                }
            }

            // ================================================================
            // Store instructions
            // ================================================================
            OP_SB => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                self.store8(addr, self.reg(rt) as u8);
            }
            OP_SH => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 1 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADES);
                } else {
                    self.store16(addr, self.reg(rt) as u16);
                }
            }
            OP_SW => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 3 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADES);
                } else {
                    self.store32(addr, self.reg(rt));
                }
            }
            OP_SWL => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                let aligned = addr & !3;
                let mem = self.load32(aligned);
                let val = match addr & 3 {
                    0 => (mem & 0xFFFF_FF00) | (self.reg(rt) >> 24),
                    1 => (mem & 0xFFFF_0000) | (self.reg(rt) >> 16),
                    2 => (mem & 0xFF00_0000) | (self.reg(rt) >> 8),
                    3 => self.reg(rt),
                    _ => unreachable!(),
                };
                self.store32(aligned, val);
            }
            OP_SWR => {
                let addr = self.reg(rs).wrapping_add(imm_se);
                let aligned = addr & !3;
                let mem = self.load32(aligned);
                let val = match addr & 3 {
                    0 => self.reg(rt),
                    1 => (mem & 0x0000_00FF) | (self.reg(rt) << 8),
                    2 => (mem & 0x0000_FFFF) | (self.reg(rt) << 16),
                    3 => (mem & 0x00FF_FFFF) | (self.reg(rt) << 24),
                    _ => unreachable!(),
                };
                self.store32(aligned, val);
            }
            OP_SWC2 => {
                // Store word from GTE data register
                let addr = self.reg(rs).wrapping_add(imm_se);
                if addr & 3 != 0 {
                    self.cop0[COP0_BADVADDR] = addr;
                    self.pc = current_pc;
                    self.in_delay_slot = was_in_delay;
                    self.exception(EXCODE_ADES);
                } else {
                    let val = self.gte.data[rt as usize];
                    self.store32(addr, val);
                }
            }

            // LWC0/SWC0/LWC1/SWC1/LWC3/SWC3 — coprocessor not present
            0x30 | 0x31 | 0x33 | 0x38 | 0x39 | 0x3B => {
                self.pc = current_pc;
                self.in_delay_slot = was_in_delay;
                self.exception(EXCODE_CPU);
            }

            _ => {
                // Reserved / unimplemented opcode
                self.pc = current_pc;
                self.in_delay_slot = was_in_delay;
                self.exception(EXCODE_RI);
            }
        }

        self.retire_pending_load();

        // TODO: Model GTE command latency and
        // load-use interlocks; memory delays come from MemoryR3000A.
        let cycles = 1 + self.stall;
        self.cycles += cycles as u64;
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
    }

    impl TestMemory {
        fn new() -> Self {
            Self {
                data: vec![0; 4 * 1024 * 1024],
            }
        }
    }

    impl MemoryR3000A for TestMemory {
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

    /// FLAG is fully cleared at the start of each GTE command.
    /// Previously the mask `0x7FFFF000` kept bits 30..12, causing error flags
    /// to accumulate across commands.
    #[test]
    fn test_gte_flag_cleared_between_commands() {
        let mut gte = GteRegisters::new();

        // Set up a rotation that produces MAC overflow: set rotation matrix to
        // large values so the product exceeds the 44-bit MAC range.
        // RT11..RT33 = 0x7FFF (max positive i16), TR = 0.
        gte.control[..5].fill(0x7FFF_7FFF);
        // Vertex V0 = (0x7FFF, 0x7FFF, 0x7FFF)
        gte.data[0] = 0x7FFF_7FFF;
        gte.data[1] = 0x7FFF;
        // H = 0x1000, OFX/OFY = 0
        gte.control[26] = 0x1000;

        // RTPS — should set MAC overflow bits (30, 29, 28 or 27, 26, 25)
        gte.execute(0x01); // RTPS
        let flag_after_rtps = gte.control[31];
        assert_ne!(
            flag_after_rtps & 0x7F87E000,
            0,
            "RTPS should set error bits"
        );
        assert_ne!(
            flag_after_rtps & (1 << 31),
            0,
            "Error summary bit 31 should be set"
        );

        // Running a clean NCLIP (SXY inputs = 0) should clear ALL error bits.
        gte.execute(0x06); // NCLIP with SXY = 0
        let flag_after_nclip = gte.control[31];
        assert_eq!(
            flag_after_nclip, 0,
            "FLAG should be fully zero after NCLIP with no overflow (was 0x{:08X})",
            flag_after_nclip
        );
    }

    /// MAC0 overflow from NCLIP must NOT set FLAG bits 17 or 16.
    /// Those bits belong to "divide overflow" and "SZ3/OTZ saturated" respectively.
    #[test]
    fn test_gte_nclip_mac0_overflow_no_flag() {
        let mut gte = GteRegisters::new();

        // Set up SXY FIFO with large signed values so the NCLIP cross product
        // overflows the 32-bit range (but remains within the 44-bit MAC0 range).
        // SX0=0x7FFF, SY0=-0x8000, SX1=-0x8000, SY1=0x7FFF, SX2=0x7FFF, SY2=0x7FFF
        gte.data[12] = 0x8000_7FFF_u32; // SXY0: SX0=0x7FFF, SY0=-0x8000
        gte.data[13] = 0x7FFF_8000_u32; // SXY1: SX1=-0x8000, SY1=0x7FFF
        gte.data[14] = 0x7FFF_7FFF_u32; // SXY2: SX2=0x7FFF, SY2=0x7FFF

        gte.execute(0x06); // NCLIP

        let flag = gte.control[31];
        // Bits 17 (divide overflow) and 16 (SZ3 saturation) must stay clear.
        assert_eq!(
            flag & (1 << 17),
            0,
            "NCLIP must not set divide-overflow bit 17"
        );
        assert_eq!(
            flag & (1 << 16),
            0,
            "NCLIP must not set SZ3-saturation bit 16"
        );
        // Error summary (bit 31) must also be clear since no real GTE error occurred.
        assert_eq!(
            flag & (1 << 31),
            0,
            "NCLIP must not set error-summary bit 31"
        );
    }

    /// Perspective divide overflow (H >= SZ3*2) must set FLAG bit 17 only.
    #[test]
    fn test_gte_divide_overflow_sets_bit17() {
        let mut gte = GteRegisters::new();

        // SZ3 = 1, H = 4 → H >= SZ3*2 → divide overflow
        gte.data[16] = 0; // SZ0
        gte.data[17] = 0; // SZ1
        gte.data[18] = 0; // SZ2
        gte.data[19] = 1; // SZ3 = 1
        gte.control[26] = 4; // H = 4

        // Use UNR divide directly through RTPS with zeroed rotation matrix:
        // TR = (0,0,1) so MAC3 → SZ push = 1, then divide H/SZ3 = 4/1 ≥ 2 → overflow.
        gte.control[7] = 1 << 12; // TRZ = 1 (fixed-point: value >> 12 = 0, but as raw i32)
                                  // Actually set TRZ so that MAC3>>12 = 1 after RTPS. TRZ is in control[7] as i32.
                                  // MAC3 = TRZ*0x1000 + 0 = TRZ*4096. With sf=1 (bit 19 of command), MAC3>>12 = TRZ.
                                  // Set command sf=1: bit 19 set.
        gte.control[7] = 1; // TRZ = 1 → MAC3 = 4096, with sf=12: MAC3>>12 = 1 → SZ3=1
                            // Set H=4 so H >= SZ3*2 = 2.
        gte.control[26] = 4;
        // sf=1 (bit 19), lm=0: command = 0x0008_0001
        gte.execute(0x0008_0001); // RTPS with sf=1

        let flag = gte.control[31];
        assert_ne!(
            flag & (1 << 17),
            0,
            "Divide overflow should set FLAG bit 17"
        );
    }

    /// SZ3 saturation (push_sz clamping) must set FLAG bit 16.
    #[test]
    fn test_gte_sz3_saturation_sets_bit16() {
        let mut gte = GteRegisters::new();

        // Use RTPS with TRZ < 0 so that MAC3>>12 is negative → push_sz clamps to 0.
        gte.control[7] = (-1i32) as u32; // TRZ = -1
        gte.control[26] = 0x1000; // H = 0x1000
                                  // sf=1 (bit 19), so MAC3 = TRZ*4096 = -4096, MAC3>>12 = -1 → push_sz(-1) → clamp to 0.
        gte.execute(0x0008_0001); // RTPS with sf=1

        let flag = gte.control[31];
        assert_ne!(
            flag & (1 << 16),
            0,
            "SZ3 negative value should set FLAG bit 16"
        );
    }

    /// OTZ saturation (cmd_avsz3 clamp) must set FLAG bit 16.
    #[test]
    fn test_gte_otz_saturation_sets_bit16() {
        let mut gte = GteRegisters::new();

        // AVSZ3: OTZ = (ZSF3 * (SZ1+SZ2+SZ3)) >> 12
        // Set ZSF3 = -1 and SZ1..SZ3 = 1 → mac0 = -3, mac0>>12 < 0 → clamp to 0.
        gte.control[29] = (-1i32) as u32; // ZSF3 = -1
        gte.data[17] = 1; // SZ1 = 1
        gte.data[18] = 1; // SZ2 = 1
        gte.data[19] = 1; // SZ3 = 1

        gte.execute(0x2D); // AVSZ3

        let flag = gte.control[31];
        assert_ne!(flag & (1 << 16), 0, "Negative OTZ should set FLAG bit 16");
        assert_eq!(gte.data[7], 0, "OTZ should be clamped to 0");
    }

    /// AVSZ4 OTZ saturation (overflow above 0xFFFF) must set FLAG bit 16.
    #[test]
    fn test_gte_avsz4_otz_overflow_sets_bit16() {
        let mut gte = GteRegisters::new();

        // ZSF4=0x4000, SZ0..SZ3=0xFFFF → mac0 = 0x4000*(4*0xFFFF) = very large → >>12 > 0xFFFF
        gte.control[30] = 0x4000; // ZSF4 = 0x4000
        gte.data[16] = 0xFFFF; // SZ0
        gte.data[17] = 0xFFFF; // SZ1
        gte.data[18] = 0xFFFF; // SZ2
        gte.data[19] = 0xFFFF; // SZ3

        gte.execute(0x2E); // AVSZ4

        let flag = gte.control[31];
        assert_ne!(
            flag & (1 << 16),
            0,
            "OTZ overflow above 0xFFFF should set FLAG bit 16"
        );
        assert_eq!(gte.data[7], 0xFFFF, "OTZ should be clamped to 0xFFFF");
    }

    /// IR0 saturation must set both FLAG bit 18 and its copy in bit 13.
    #[test]
    fn test_gte_ir0_saturation_sets_bits_18_and_13() {
        let mut gte = GteRegisters::new();

        // RTPS depth-cue: MAC0 = DQB + DQA * (H / SZ3).
        // Choose H=1, SZ3=1 so that the depth-cue term is effectively DQB + DQA.
        // With TRZ=1, DQA=0x3FFF and DQB=0x0100_0000, MAC0 is large enough that
        // the IR0 result saturates at its upper limit, setting the IR0 saturation flags.
        gte.control[7] = 1; // TRZ=1 → push_sz(1)
        gte.control[26] = 1; // H=1
        gte.control[27] = 0x3FFF; // DQA
        gte.control[28] = 0x0100_0000; // DQB: large positive → causes IR0 saturation
        gte.execute(0x0008_0001); // RTPS sf=1

        let flag = gte.control[31];
        assert_ne!(flag & (1 << 18), 0, "IR0 saturation should set FLAG bit 18");
        assert_ne!(
            flag & (1 << 13),
            0,
            "IR0 saturation should set FLAG bit 13 (copy)"
        );
    }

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
        let mut c = ICache::default();
        assert_eq!(c.access(0x1004), 3, "miss at word 1 fills words 1-3");
        assert_eq!(c.access(0x1008), 0);
        assert_eq!(
            c.access(0x1000),
            4,
            "word 0 was not filled: refill from word 0"
        );
        assert_eq!(c.access(0x2000), 4, "same line, different tag");
        c.invalidate(0x2000);
        assert_eq!(c.access(0x2004), 3);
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
}

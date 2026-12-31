//! The x87 and MMX instructions: operand access and exceptions around the
//! FPU itself, which is [`crate::x87::X87`].
//!
//! References: Intel 64 and IA-32 SDM volume 1, sections 8.7 (exception
//! handling, CR0.NE and the FERR#/IGNNE# pins) and 9 (MMX); Pentium Processor
//! Family Developer's Manual, volume 3, chapter 11 and appendix E (timings).

use super::*;
use crate::x87::{Access, Layout, Outcome, MAX_OPERAND, X87};

/// Math fault vector (CR0.NE = 1)
pub(crate) const EXC_MF: u8 = 16;

const CR0_MP: u16 = 0x02;
const CR0_EM: u16 = 0x04;
const CR0_TS: u16 = 0x08;
const CR0_NE: u16 = 0x20;

impl<M: Memory8086> Cpu8086<M> {
    /// Whether the machine has a floating point unit
    pub fn has_fpu(&self) -> bool {
        self.fpu_fitted
    }

    /// Put in or take out the coprocessor (8086 to 486SX)
    pub fn set_fpu_fitted(&mut self, fitted: bool) {
        self.fpu_fitted = fitted;
    }

    /// The floating point unit, for debuggers
    pub fn fpu(&self) -> &X87 {
        &self.fpu
    }

    /// Look for a waiting floating point exception and report it. Returns
    /// false when the instruction must not run now.
    #[inline]
    pub(super) fn fpu_ready(&mut self) -> bool {
        if self.fpu.exception_pending() {
            return self.fpu_exception();
        }
        self.fpu_error_told = false;
        true
    }

    #[cold]
    fn fpu_exception(&mut self) -> bool {
        if self.model.supports_80486_instructions() && self.protected_mode.msw & CR0_NE != 0 {
            self.raise(EXC_MF, None);
            return false;
        }
        // The PC way: FERR# is an interrupt request, and the processor waits
        // for the interrupt unless IGNNE# is active
        let new = !std::mem::replace(&mut self.fpu_error_told, true);
        if self.memory.fpu_error(new) {
            return true;
        }
        self.ip = self.instruction_start_ip;
        false
    }

    /// WAIT
    pub(crate) fn exec_wait(&mut self) {
        if self.model.supports_80286_instructions()
            && self.protected_mode.msw & (CR0_MP | CR0_TS) == CR0_MP | CR0_TS
        {
            self.raise(pmode::EXC_NM, None);
        } else if self.fpu_fitted {
            self.fpu_ready();
        }
    }

    /// Effective address of a ModR/M memory operand
    pub(crate) fn operand_address(&mut self, modbits: u8, rm: u8) -> (usize, u32) {
        let (segment, offset, _) =
            if self.address_size_override && self.model.supports_80386_instructions() {
                self.calc_effective_address_32(modbits, rm)
            } else {
                self.calc_effective_address(modbits, rm)
            };
        (segment, offset)
    }

    /// ESC (D8h-DFh). Returns the clock cycles.
    pub(crate) fn exec_esc(&mut self, opcode: u8) -> u32 {
        // With CR0.EM or CR0.TS set the operating system emulates the FPU or
        // switches its context
        if self.model.supports_80286_instructions()
            && self.protected_mode.msw & (CR0_EM | CR0_TS) != 0
        {
            self.raise(pmode::EXC_NM, None);
            return 2;
        }
        let modrm = self.fetch_u8();
        let (modbits, _, rm) = Self::decode_modrm(modrm);
        if !self.fpu_fitted {
            // An empty socket: reads are lost and nothing is written, which is
            // how programs find out
            if modbits != 0b11 {
                self.operand_address(modbits, rm);
            }
            return if modbits == 0b11 { 2 } else { 8 };
        }
        let control = X87::is_control(opcode, modrm);
        if self.fpu.exception_pending() && !X87::is_no_wait(opcode, modrm) && !self.fpu_exception()
        {
            return 2;
        }
        if !control {
            let full = (opcode as u16 & 7) << 8 | modrm as u16;
            self.fpu
                .note_instruction(full, (self.cs, self.instruction_start_ip));
        }
        if modbits == 0b11 {
            if self.model.supports_p6_instructions() && X87::is_p6(opcode, modrm) {
                return self.exec_esc_p6(opcode, modrm);
            }
            match self.fpu.execute_register(opcode, modrm) {
                Outcome::Done => {}
                Outcome::StatusToAx(v) => self.ax = (self.ax & 0xFFFF_0000) | v as u32,
                Outcome::Invalid => self.raise_ud(),
            }
            return Self::esc_cycles(opcode, modrm);
        }
        let (segment, offset) = self.operand_address(modbits, rm);
        let layout = Layout {
            op32: self.operand_size_override && self.model.supports_80386_instructions(),
            protected: self.in_protected_mode() && !self.in_v86_mode(),
        };
        match X87::memory_access(opcode, modrm, layout) {
            Access::Load(size) => {
                let mut data = [0u8; MAX_OPERAND];
                self.read_block(segment, offset, &mut data[..size as usize]);
                if self.pending_fault.is_some() {
                    return 2;
                }
                if !control {
                    self.fpu.note_operand((self.seg_value(segment), offset));
                }
                self.fpu.load(opcode, modrm, &data[..size as usize], layout);
            }
            Access::Store(size) => {
                let before = self.fpu.clone();
                if !control {
                    self.fpu.note_operand((self.seg_value(segment), offset));
                }
                let mut data = [0u8; MAX_OPERAND];
                if self.fpu.store(opcode, modrm, &mut data, layout) {
                    self.write_block(segment, offset, &data[..size as usize]);
                    if self.pending_fault.is_some() {
                        self.fpu = before;
                    }
                }
            }
            Access::Invalid => self.raise_ud(),
        }
        Self::esc_cycles(opcode, modrm)
    }

    /// Read bytes of one operand
    pub(super) fn read_block(&mut self, segment: usize, offset: u32, data: &mut [u8]) {
        if data.len() == 2 {
            data.copy_from_slice(&self.read_u16(segment, offset).to_le_bytes());
            return;
        }
        let mut at = 0;
        for part in data.chunks_mut(4) {
            let from = self.offset_add(offset, at);
            if part.len() == 4 {
                part.copy_from_slice(&self.read_u32(segment, from).to_le_bytes());
            } else {
                part.copy_from_slice(&self.read_u16(segment, from).to_le_bytes());
            }
            at += 4;
        }
    }

    pub(super) fn write_block(&mut self, segment: usize, offset: u32, data: &[u8]) {
        let mut at = 0;
        for part in data.chunks(4) {
            let to = self.offset_add(offset, at);
            if let Ok(dword) = part.try_into() {
                self.write_u32(segment, to, u32::from_le_bytes(dword));
            } else {
                self.write_u16(segment, to, u16::from_le_bytes([part[0], part[1]]));
            }
            at += 4;
        }
    }

    /// Whether floating point and MMX instructions are executed, and not left
    /// to the operating system
    #[inline]
    pub(super) fn fpu_available(&self) -> bool {
        self.fpu_fitted && self.protected_mode.msw & (CR0_EM | CR0_TS) == 0
    }

    /// Typical clock cycles on a Pentium
    pub(super) fn esc_cycles(opcode: u8, modrm: u8) -> u32 {
        let reg = modrm >> 3 & 7;
        if modrm < 0xC0 {
            return match (opcode, reg) {
                (0xD8 | 0xDC, 6 | 7) => 39,
                (0xDA | 0xDE, 6 | 7) => 42,
                (0xD8 | 0xDC, _) => 3,
                (0xDA | 0xDE, _) => 7,
                (0xD9 | 0xDD, 0) => 1,
                (0xD9 | 0xDD, 2 | 3) => 2,
                (0xD9, 4) => 32,
                (0xD9, 5) => 7,
                (0xD9, 6) => 48,
                (0xD9 | 0xDD, 7) => 2,
                (0xDD, 4) => 70,
                (0xDD, _) => 127,
                (0xDB, 5 | 7) => 3,
                (0xDF, 4) => 48,
                (0xDF, 6) => 148,
                (0xDB | 0xDF, 2 | 3 | 7) => 6,
                _ => 3,
            };
        }
        match (opcode, modrm) {
            (0xD8 | 0xDC | 0xDE, _) if reg >= 6 => 39,
            (0xD8 | 0xDC | 0xDE, _) => 3,
            (0xD9, 0xE5) => 21,
            (0xD9, 0xE8..=0xEE) => 4,
            (0xD9, 0xF0) => 57,
            (0xD9, 0xF1..=0xF3 | 0xF9 | 0xFB | 0xFE | 0xFF) => 100,
            (0xD9, 0xF5 | 0xF8) => 40,
            (0xD9, 0xFA) => 70,
            (0xD9, 0xF4 | 0xFC | 0xFD) => 20,
            _ => 1,
        }
    }

    /// The second bytes of MMX instructions after 0Fh
    pub(crate) fn is_mmx_opcode(op: u8) -> bool {
        matches!(op,
            0x60..=0x6B | 0x6E | 0x6F | 0x71..=0x77 | 0x7E | 0x7F
            | 0xD1..=0xD3 | 0xD5 | 0xD8 | 0xD9 | 0xDB..=0xDD | 0xDF
            | 0xE1 | 0xE2 | 0xE5 | 0xE8 | 0xE9 | 0xEB..=0xED | 0xEF
            | 0xF1..=0xF3 | 0xF5 | 0xF8..=0xFA | 0xFC..=0xFE)
    }

    /// Whether instructions on MMX registers can be executed
    pub(super) fn mmx_ready(&mut self) -> bool {
        if self.protected_mode.msw & CR0_EM != 0 {
            self.raise_ud();
            return false;
        }
        if self.protected_mode.msw & CR0_TS != 0 {
            self.raise(pmode::EXC_NM, None);
            return false;
        }
        self.fpu_ready()
    }

    /// Execute an MMX instruction; `op` is the byte after 0Fh
    pub(crate) fn exec_mmx(&mut self, op: u8) -> u32 {
        if !self.mmx_ready() {
            return 1;
        }
        if op == 0x77 {
            self.fpu.end_mmx();
            return 1;
        }
        let modrm = self.fetch_u8();
        let (modbits, reg, rm) = Self::decode_modrm(modrm);
        // Stores
        if op == 0x7E || op == 0x7F {
            let v = self.fpu.mmx(reg);
            if modbits == 0b11 {
                if op == 0x7E {
                    self.set_reg32(rm, v as u32);
                } else {
                    self.fpu.set_mmx(rm, v);
                }
            } else {
                let (segment, offset) = self.operand_address(modbits, rm);
                let bytes = v.to_le_bytes();
                self.write_block(segment, offset, &bytes[..if op == 0x7E { 4 } else { 8 }]);
                if self.pending_fault.is_some() {
                    return 1;
                }
            }
            self.fpu.start_mmx();
            return 1;
        }
        // Shifts by an immediate count: the destination is in the r/m field
        if (0x71..=0x73).contains(&op) {
            let count = self.fetch_u8() as u64;
            let shift = match (op, reg) {
                (0x71..=0x73, 2) => 0xD0,
                (0x71 | 0x72, 4) => 0xE0,
                (0x71..=0x73, 6) => 0xF0,
                _ => 0,
            };
            if modbits != 0b11 || shift == 0 {
                self.raise_ud();
                return 1;
            }
            let v = mmx::operate(shift | (op & 3), self.fpu.mmx(rm), count);
            self.fpu.set_mmx(rm, v);
            self.fpu.start_mmx();
            return 1;
        }
        // PUNPCKLxx reads 32 bits from memory, like MOVD
        let narrow = matches!(op, 0x60..=0x62 | 0x6E);
        let src = if modbits != 0b11 {
            let (segment, offset) = self.operand_address(modbits, rm);
            let mut bytes = [0u8; 8];
            let size = if narrow { 4 } else { 8 };
            self.read_block(segment, offset, &mut bytes[..size]);
            if self.pending_fault.is_some() {
                return 1;
            }
            u64::from_le_bytes(bytes)
        } else if op == 0x6E {
            self.get_reg32(rm) as u64
        } else {
            self.fpu.mmx(rm)
        };
        let v = match op {
            0x6E | 0x6F => src,
            _ => mmx::operate(op, self.fpu.mmx(reg), src),
        };
        self.fpu.set_mmx(reg, v);
        self.fpu.start_mmx();
        1
    }
}

//! Memory operands: segment bases, limits and access rights
//!
//! An operand is named by the index of its segment register and an offset, so
//! that the descriptor cache of that register decides. From the 80286 on, an
//! operand that is not wholly inside its segment raises #GP(0), or #SS(0) in
//! the stack segment; in real mode this is a word at offset FFFFh. The
//! processors before it have no limits, and offsets wrap at 64 KB.
//!
//! After a fault the rest of the instruction reads zeros and writes nothing,
//! and `step` takes the registers back.
//!
//! References: Intel 80386 Programmer's Reference Manual, sections 6.3.1 and
//! 14.4, and Intel 80286 Programmer's Reference Manual, chapter 7.

use super::pmode::{EXC_GP, EXC_SS, SEG_CS, SEG_SS};
use super::{paging, Cpu8086, Memory8086};

/// Bits of the access rights byte
const RIGHT_CODE: u8 = 0x08;
/// Data that grows down: the offsets above the limit are the valid ones
const RIGHT_EXPAND_DOWN: u8 = 0x04;
/// Writable data, or readable code
const RIGHT_WRITE_OR_READ: u8 = 0x02;

const REAL_MODE_END: u64 = 0x1_0000;

/// The offsets of a segment that may be accessed
#[derive(Clone, Copy, PartialEq, Eq)]
pub(super) struct Extent {
    pub start: u32,
    /// The offset after the last one, 0 when nothing may be accessed
    pub end: u64,
}

impl Extent {
    fn contains(self, offset: u32, size: u32) -> bool {
        offset >= self.start && offset as u64 + size as u64 <= self.end
    }
}

impl<M: Memory8086> Cpu8086<M> {
    /// Linear address of an offset in the segment of register `idx`
    #[inline]
    pub(super) fn linear(&self, idx: usize, offset: u32) -> u32 {
        self.segment_base(idx).wrapping_add(offset) & self.address_mask()
    }

    #[inline]
    pub(super) fn segment_base(&self, idx: usize) -> u32 {
        let selector = self.seg_value(idx);
        let cache = &self.seg_cache[idx];
        if !self.cache_dirty || self.in_v86_mode() {
            (selector as u32) << 4
        } else if cache.selector == selector {
            cache.base
        } else {
            self.seg_base(selector)
        }
    }

    /// What may be read or written in the segment of register `idx`
    pub(super) fn extent(&self, idx: usize, is_write: bool) -> Extent {
        let cache = &self.seg_cache[idx];
        if self.in_v86_mode() || cache.selector != self.seg_value(idx) {
            // The second is a register that firmware emulation has set
            return Extent {
                start: 0,
                end: REAL_MODE_END,
            };
        }
        let after_limit = cache.limit as u64 + 1;
        // Real mode keeps the limit of the last load in protected mode, but
        // there are no access rights
        if self.in_protected_mode() && !cache.real_mode {
            let is_code = cache.access & RIGHT_CODE != 0;
            let is_allowed = if is_write {
                !is_code && cache.access & RIGHT_WRITE_OR_READ != 0
            } else {
                !is_code || cache.access & RIGHT_WRITE_OR_READ != 0
            };
            if !cache.valid || !is_allowed {
                return Extent { start: 0, end: 0 };
            }
            if !is_code && cache.access & RIGHT_EXPAND_DOWN != 0 {
                let is_32_bit = cache.flags & 0x04 != 0;
                let end = if is_32_bit { 1 << 32 } else { REAL_MODE_END };
                return match u32::try_from(after_limit) {
                    Ok(start) => Extent { start, end },
                    Err(_) => Extent { start: 0, end: 0 },
                };
            }
        }
        Extent {
            start: 0,
            end: after_limit,
        }
    }

    /// Whether the operand may be accessed. Raises the fault if not.
    #[inline]
    pub(super) fn check_operand(
        &mut self,
        idx: usize,
        offset: u32,
        size: u32,
        is_write: bool,
    ) -> bool {
        if !self.model.supports_80286_instructions() {
            return true;
        }
        if self.pending_fault.is_some() {
            return false;
        }
        if self.extent(idx, is_write).contains(offset, size) {
            return true;
        }
        self.raise(if idx == SEG_SS { EXC_SS } else { EXC_GP }, Some(0));
        false
    }

    /// Whether CS allows a fetch at IP. Raises the fault if not.
    #[inline]
    pub(super) fn may_fetch(&mut self) -> bool {
        if !self.model.supports_80286_instructions() {
            return true;
        }
        if self.pending_fault.is_some() {
            return false;
        }
        // An instruction does not go on at the start of the segment
        if self.ip <= self.code_limit() && self.ip >= self.instruction_start_ip {
            return true;
        }
        self.raise(EXC_GP, Some(0));
        false
    }

    /// Raise #GP(0) if a jump has gone outside the code segment
    #[inline]
    pub(super) fn check_jump_target(&mut self) {
        if self.model.supports_80286_instructions() && self.ip > self.code_limit() {
            self.raise(EXC_GP, Some(0));
        }
    }

    /// The same after any instruction. The offset after the last one is no
    /// fault until something is fetched from it.
    #[inline]
    pub(super) fn check_next_ip(&mut self) {
        if self.model.supports_80286_instructions() && self.ip.saturating_sub(1) > self.code_limit()
        {
            self.raise(EXC_GP, Some(0));
        }
    }

    /// The last offset of the code segment
    #[inline]
    pub(super) fn code_limit(&self) -> u32 {
        let cache = &self.seg_cache[SEG_CS];
        if self.in_v86_mode() || cache.selector != self.cs {
            0xFFFF
        } else {
            cache.limit
        }
    }

    /// The offset `n` bytes further into an operand
    #[inline]
    pub(super) fn offset_add(&self, offset: u32, n: u32) -> u32 {
        let next = offset.wrapping_add(n);
        if self.model.supports_80286_instructions() {
            next
        } else {
            next & 0xFFFF
        }
    }

    /// Read an operand of `size` bytes, 1 to 4
    #[inline]
    pub(super) fn read_operand(&mut self, idx: usize, offset: u32, size: u32) -> u32 {
        if !self.check_operand(idx, offset, size, false) {
            return 0;
        }
        let is_paged = self.cr0_high & paging::CR0_PG != 0;
        let mut value = 0;
        let is_watched = self.is_data_watched();
        for i in 0..size {
            let at = self.linear(idx, self.offset_add(offset, i));
            if is_watched {
                self.check_data_breakpoints(at, false);
            }
            let byte = if is_paged {
                self.paged_read8(at, false)
            } else {
                self.memory.read(at)
            };
            value |= (byte as u32) << (8 * i);
        }
        value
    }

    /// Write an operand of `size` bytes, 1 to 4
    #[inline]
    pub(super) fn write_operand(&mut self, idx: usize, offset: u32, size: u32, value: u32) {
        if !self.check_operand(idx, offset, size, true) {
            return;
        }
        let is_paged = self.cr0_high & paging::CR0_PG != 0;
        if is_paged && size > 1 {
            // Nothing is written if the second page is missing
            let at = self.linear(idx, offset);
            if (at & 0xFFF) + size > 0x1000
                && (self.translate(at, paging::Access::Write, false).is_none()
                    || self
                        .translate(at.wrapping_add(size - 1), paging::Access::Write, false)
                        .is_none())
            {
                return;
            }
        }
        let is_watched = self.is_data_watched();
        for i in 0..size {
            let at = self.linear(idx, self.offset_add(offset, i));
            if is_watched {
                self.check_data_breakpoints(at, true);
            }
            let byte = (value >> (8 * i)) as u8;
            if is_paged {
                self.paged_write8(at, byte, false);
            } else {
                self.memory.write(at, byte);
            }
        }
    }

    #[inline]
    pub(super) fn read(&mut self, idx: usize, offset: impl Into<u32>) -> u8 {
        self.read_operand(idx, offset.into(), 1) as u8
    }

    #[inline]
    pub(super) fn read_u16(&mut self, idx: usize, offset: impl Into<u32>) -> u16 {
        self.read_operand(idx, offset.into(), 2) as u16
    }

    #[inline]
    pub(super) fn read_u32(&mut self, idx: usize, offset: impl Into<u32>) -> u32 {
        self.read_operand(idx, offset.into(), 4)
    }

    #[inline]
    pub(super) fn write(&mut self, idx: usize, offset: impl Into<u32>, value: u8) {
        self.write_operand(idx, offset.into(), 1, value as u32);
    }

    #[inline]
    pub(super) fn write_u16(&mut self, idx: usize, offset: impl Into<u32>, value: u16) {
        self.write_operand(idx, offset.into(), 2, value as u32);
    }

    #[inline]
    pub(super) fn write_u32(&mut self, idx: usize, offset: impl Into<u32>, value: u32) {
        self.write_operand(idx, offset.into(), 4, value);
    }
}

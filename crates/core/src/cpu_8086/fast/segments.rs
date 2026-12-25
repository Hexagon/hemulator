//! Segment registers and far transfers without a change of privilege
//!
//! Whatever needs a check that fails, a gate, a task or another privilege
//! level is left to `step`.

use super::*;
use pmode::{Descriptor, SegmentCache};

/// The descriptor's accessed bit
const ACCESSED: u8 = 1;

impl<M: Memory8086> Cpu8086<M> {
    /// Read with supervisor rights, as the processor reads its tables
    fn load_system(&mut self, lin: u32) -> Option<u32> {
        let user = std::mem::take(&mut self.fast.user);
        let v = self.load_linear::<4>(lin);
        self.fast.user = user;
        v
    }

    /// The descriptor for `sel`, if it is present and marked accessed
    fn fast_descriptor(&mut self, sel: u16) -> Option<Descriptor> {
        let index = (sel & !7) as u32;
        let (base, limit) = if sel & 4 != 0 {
            if !self.ldt_cache.valid {
                return None;
            }
            (self.ldt_cache.base, self.ldt_cache.limit)
        } else {
            let gdtr = &self.protected_mode.gdtr;
            (gdtr.base, gdtr.limit as u32)
        };
        if index + 7 > limit {
            return None;
        }
        let at = base.wrapping_add(index);
        let d = Descriptor {
            raw_lo: self.load_system(at)?,
            raw_hi: self.load_system(at.wrapping_add(4))?,
        };
        (d.present() && d.is_segment() && d.access() & ACCESSED != 0).then_some(d)
    }

    /// Whether segments are paragraphs: real mode (never having left it
    /// with other bases) and virtual-8086 mode
    fn paragraphs(&self) -> bool {
        self.in_v86_mode() || !(self.cache_dirty || self.in_protected_mode())
    }

    /// The descriptor cache for `sel` in register `idx` (not CS)
    fn data_segment(&mut self, idx: usize, sel: u16) -> Option<SegmentCache> {
        if self.in_v86_mode() {
            return Some(SegmentCache::v86(sel, false));
        }
        if self.paragraphs() {
            return Some(SegmentCache {
                selector: sel,
                base: (sel as u32) << 4,
                valid: true,
                real_mode: true,
                ..self.seg_cache[idx]
            });
        }
        if !self.in_protected_mode() {
            return None;
        }
        if sel & !3 == 0 {
            return (idx != SEG_SS).then(|| SegmentCache {
                selector: sel,
                ..SegmentCache::default()
            });
        }
        let d = self.fast_descriptor(sel)?;
        let (cpl, rpl) = (self.cpl(), (sel & 3) as u8);
        let allowed = if idx == SEG_SS {
            rpl == cpl && d.writable() && d.dpl() == cpl
        } else {
            d.readable() && (d.conforming() || cpl.max(rpl) <= d.dpl())
        };
        allowed.then(|| d.to_cache(sel))
    }

    /// Load register `idx` (not CS). The result is NEXT, or EXIT when the
    /// size of the stack changed.
    fn set_segment(&mut self, idx: usize, cache: SegmentCache) -> Flow {
        self.set_seg_value(idx, cache.selector);
        self.seg_cache[idx] = cache;
        self.fast.seg[idx] = cache.base;
        self.fast_enter_limits(idx);
        if idx != SEG_SS {
            return NEXT;
        }
        self.irq_inhibit = true;
        let mask = self.sp_mask();
        if mask == self.fast.stack_mask {
            return NEXT;
        }
        self.fast.stack_mask = mask;
        self.fast.mode ^= MODE_STACK32;
        EXIT
    }

    /// MOV Sreg, r/m16
    pub(super) fn mov_seg_reg(&mut self, op: &Op) -> Flow {
        let sel = self.reg::<2>(op.rm) as u16;
        match self.data_segment(op.reg as usize, sel) {
            Some(cache) => self.set_segment(op.reg as usize, cache),
            None => BAIL,
        }
    }

    pub(super) fn mov_seg_mem(&mut self, op: &Op) -> Flow {
        let Some(sel) = self.load::<2>(self.address(op)) else {
            return BAIL;
        };
        match self.data_segment(op.reg as usize, sel as u16) {
            Some(cache) => self.set_segment(op.reg as usize, cache),
            None => BAIL,
        }
    }

    /// POP Sreg
    pub(super) fn pop_seg<const W: u32>(&mut self, op: &Op) -> Flow {
        let Some(sel) = self.load::<2>(self.stack_top(0)) else {
            return BAIL;
        };
        let Some(cache) = self.data_segment(op.reg as usize, sel as u16) else {
            return BAIL;
        };
        self.fast.r[4] = self.moved_sp(W);
        self.set_segment(op.reg as usize, cache)
    }

    /// LES, LDS, LSS, LFS, LGS: the segment register is in `rm`
    pub(super) fn load_far_pointer<const W: u32>(&mut self, op: &Op) -> Flow {
        let at = self.address(op);
        let (Some(offset), Some(sel)) = (self.load::<W>(at), self.load::<2>(at.plus(W))) else {
            return BAIL;
        };
        let Some(cache) = self.data_segment(op.rm as usize, sel as u16) else {
            return BAIL;
        };
        self.set_reg::<W>(op.reg, offset);
        self.set_segment(op.rm as usize, cache)
    }

    /// The cache of CS for a transfer to `sel` at the same privilege level
    fn code_segment(&mut self, sel: u16, ip: u32, returning: bool) -> Option<SegmentCache> {
        let cache = self.find_code_segment(sel, returning)?;
        (ip <= cache.limit).then_some(cache)
    }

    fn find_code_segment(&mut self, sel: u16, returning: bool) -> Option<SegmentCache> {
        if self.in_v86_mode() {
            return Some(SegmentCache::v86(sel, true));
        }
        if self.paragraphs() {
            return Some(SegmentCache {
                selector: sel,
                base: (sel as u32) << 4,
                valid: true,
                real_mode: true,
                ..self.seg_cache[SEG_CS]
            });
        }
        if !self.in_protected_mode() || sel & !3 == 0 {
            return None;
        }
        let d = self.fast_descriptor(sel)?;
        let (cpl, rpl) = (self.cpl(), (sel & 3) as u8);
        let allowed = d.is_code()
            && (!returning || rpl == cpl)
            && if d.conforming() {
                d.dpl() <= cpl
            } else {
                rpl <= cpl && d.dpl() == cpl
            };
        allowed.then(|| d.to_cache(sel & !3 | cpl as u16))
    }

    fn enter_code(&mut self, cache: SegmentCache, ip: u32) -> Flow {
        self.cs = cache.selector;
        self.seg_cache[SEG_CS] = cache;
        self.fast.seg[SEG_CS] = cache.base;
        self.fast_enter_limits(SEG_CS);
        self.fast.mode =
            self.fast.mode & !MODE_CODE32 | if self.code32() { MODE_CODE32 } else { 0 };
        self.ip = ip;
        self.fast.link = 2;
        JUMP
    }

    fn far_transfer<const W: u32, const CALL: bool>(&mut self, op: &Op, sel: u16, ip: u32) -> Flow {
        let Some(cache) = self.code_segment(sel, ip, false) else {
            return BAIL;
        };
        if CALL {
            let back = self.ip.wrapping_add(op.next as u32);
            // The lower address first: it is the one more likely to fail
            let (low, high) = (self.stack_top(0u32.wrapping_sub(2 * W)), self.cs as u32);
            if !self.may_write::<W>(low) {
                return BAIL;
            }
            if self.push_value::<W>(high) == BAIL {
                return BAIL;
            }
            self.push_value::<W>(back);
        }
        self.enter_code(cache, ip)
    }

    /// JMP or CALL ptr16:16 and ptr16:32; the selector is in `disp`
    pub(super) fn far_direct<const W: u32, const CALL: bool>(&mut self, op: &Op) -> Flow {
        self.far_transfer::<W, CALL>(op, op.disp as u16, op.imm)
    }

    /// JMP or CALL m16:16 and m16:32
    pub(super) fn far_indirect<const W: u32, const CALL: bool>(&mut self, op: &Op) -> Flow {
        let at = self.address(op);
        match (self.load::<W>(at), self.load::<2>(at.plus(W))) {
            (Some(ip), Some(sel)) => self.far_transfer::<W, CALL>(op, sel as u16, ip),
            _ => BAIL,
        }
    }

    /// RETF
    pub(super) fn far_ret<const W: u32>(&mut self, op: &Op) -> Flow {
        let (Some(ip), Some(sel)) = (
            self.load::<W>(self.stack_top(0)),
            self.load::<2>(self.stack_top(W)),
        ) else {
            return BAIL;
        };
        let Some(cache) = self.code_segment(sel as u16, ip, true) else {
            return BAIL;
        };
        self.fast.r[4] = self.moved_sp(2 * W + op.imm);
        self.enter_code(cache, ip)
    }

    /// INT n. In protected mode it goes through the IDT; in real mode and
    /// virtual-8086 mode the machine may provide the service.
    pub(super) fn interrupt(&mut self, op: &Op) -> Flow {
        if self.in_protected_mode() && !self.in_v86_mode() {
            self.slow(op)
        } else {
            BAIL
        }
    }
}

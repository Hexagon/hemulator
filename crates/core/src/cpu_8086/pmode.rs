//! Protected mode execution for the 80286/80386 core.
//!
//! This module contains the parts of [`Cpu8086`] that depend on the processor
//! mode: segment descriptor caches, selector loading with protection checks,
//! interrupt and exception delivery through the IVT (real mode) or IDT
//! (protected mode), far control transfers (JMP/CALL/RET/IRET) including call
//! gates and privilege level changes, and the system instructions that
//! inspect descriptors (LAR, LSL, VERR, VERW, ARPL, LLDT, LTR).
//!
//! # Model
//! Every segment register has a hidden descriptor cache. In real mode the
//! base is `selector << 4`; in protected mode it is loaded from the GDT/LDT.
//! Memory accesses in the core are expressed as `segment value : offset`, so
//! the base for a segment value is found by matching it against the cached
//! selectors (see [`Cpu8086::seg_base`]). After a return to real mode the
//! caches keep their protected-mode bases until each register is reloaded,
//! exactly like the hardware (this is what makes the `MOV CR0` / far jump
//! sequence work).
//!
//! Faults raised while executing an instruction are latched in
//! `pending_fault` and delivered by [`Cpu8086::step`] after the instruction
//! returns, with CS:IP and SP rolled back to the start of the faulting
//! instruction. Instructions that can fault validate their operands before
//! changing visible state.
//!
//! Hardware task switching lives in `task.rs`, paging in `paging.rs`. The
//! D/B bit of CS selects the default operand/address size, the B bit of SS
//! the stack pointer size.
//!
//! # Virtual-8086 mode
//! EFLAGS.VM (set by IRETD at CPL 0 or by a task switch) runs real-mode
//! code at CPL 3 under paging: segments are `selector << 4` with 64KB
//! limits. CLI/STI/PUSHF/POPF/INT n/IRET fault with #GP(0) unless IOPL is 3,
//! I/O instructions are checked against the TSS I/O permission bitmap
//! (whatever IOPL is), and LAR/LSL/VERR/VERW/ARPL/SLDT/STR/LLDT/LTR are #UD.
//! Interrupts and exceptions leave V86 through a ring 0 interrupt or trap
//! gate: GS, FS, DS and ES are pushed above the usual SS:ESP, EFLAGS, CS,
//! EIP frame and loaded with null selectors (80386 PRM chapter 15).
//!
//! # Not implemented yet
//! - Pentium virtual mode extensions (CR4.VME/PVI)
//!
//! # References
//! - Intel 80286 Programmer's Reference Manual (1987), chapters 6-9
//! - Intel 80386 Programmer's Reference Manual (1986), chapters 5-9 and
//!   the instruction pages for CALL, JMP, RET, IRET, INT, LAR, LSL, VERR
//! - OSDev Wiki: Global Descriptor Table, Interrupt Descriptor Table
//! - [LOADALL](https://en.wikipedia.org/wiki/LOADALL): the table of the 80286

use super::{debug, Cpu8086, Memory8086, FLAG_IF, FLAG_TF};
use crate::cpu_8086::CpuModel;

/// Segment register indices (x86 encoding)
pub(crate) const SEG_ES: usize = 0;
pub(crate) const SEG_CS: usize = 1;
pub(crate) const SEG_SS: usize = 2;
pub(crate) const SEG_DS: usize = 3;
pub(crate) const SEG_FS: usize = 4;
pub(crate) const SEG_GS: usize = 5;

/// Exception vectors
pub(crate) const EXC_UD: u8 = 6;
pub(crate) const EXC_NM: u8 = 7;
pub(crate) const EXC_DF: u8 = 8;
pub(crate) const EXC_TS: u8 = 10;
pub(crate) const EXC_NP: u8 = 11;
pub(crate) const EXC_SS: u8 = 12;
pub(crate) const EXC_GP: u8 = 13;

const FLAG_NT: u32 = 0x4000;
const FLAG_IOPL: u32 = 0x3000;
const FLAG_RF: u32 = 0x0001_0000;
pub(super) const FLAG_VM: u32 = 0x0002_0000;

/// Hidden part of a segment register
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub struct SegmentCache {
    /// Selector the cache was loaded from
    pub selector: u16,
    /// Linear base address
    pub base: u32,
    /// Byte-granular limit
    pub limit: u32,
    /// Access rights byte (P, DPL, S, type)
    pub access: u8,
    /// Upper flag nibble (G, D/B, AVL) of a 386 descriptor
    pub flags: u8,
    /// False for a null selector loaded in protected mode
    pub valid: bool,
    /// Loaded in real mode (selector * 16). A CS cache still holding a
    /// real-mode load after CR0.PE is set runs at CPL 0 until the first
    /// far transfer, whatever the low bits of CS are.
    pub real_mode: bool,
}

impl SegmentCache {
    /// Real mode segment: base = selector * 16, 64KB limit
    pub fn real_mode(selector: u16, code: bool) -> Self {
        Self {
            selector,
            base: (selector as u32) << 4,
            limit: 0xFFFF,
            access: if code { 0x9B } else { 0x93 },
            flags: 0,
            valid: true,
            real_mode: true,
        }
    }

    /// Virtual-8086 segment: base = selector * 16, 64KB limit, DPL 3
    pub fn v86(selector: u16, code: bool) -> Self {
        Self {
            access: if code { 0xFB } else { 0xF3 },
            real_mode: false,
            ..Self::real_mode(selector, code)
        }
    }

    /// A null selector has been loaded in protected mode: nothing may be accessed. The limit
    /// stays, and counts again after a load in real mode. (AMD's processors since Zen 2
    /// clear it, so programs in the virtual machine may not rely on that there.)
    pub(super) fn without_segment(self, selector: u16) -> Self {
        Self {
            selector,
            limit: self.limit,
            ..Self::default()
        }
    }

    /// A load in real mode changes the base only, and makes the segment valid.
    pub(super) fn with_paragraph(self, selector: u16) -> Self {
        Self {
            selector,
            base: (selector as u32) << 4,
            access: if self.valid { self.access } else { 0x93 },
            valid: true,
            real_mode: true,
            ..self
        }
    }
}

/// A decoded 8-byte descriptor
#[derive(Debug, Clone, Copy)]
pub(crate) struct Descriptor {
    pub raw_lo: u32,
    pub raw_hi: u32,
}

impl Descriptor {
    pub fn access(&self) -> u8 {
        (self.raw_hi >> 8) as u8
    }
    pub fn present(&self) -> bool {
        self.access() & 0x80 != 0
    }
    pub fn dpl(&self) -> u8 {
        (self.access() >> 5) & 3
    }
    /// Code or data (S = 1)
    pub fn is_segment(&self) -> bool {
        self.access() & 0x10 != 0
    }
    pub fn is_code(&self) -> bool {
        self.is_segment() && self.access() & 0x08 != 0
    }
    pub fn is_data(&self) -> bool {
        self.is_segment() && self.access() & 0x08 == 0
    }
    pub fn conforming(&self) -> bool {
        self.is_code() && self.access() & 0x04 != 0
    }
    pub fn readable(&self) -> bool {
        // Data segments are always readable; code needs R
        self.is_data() || self.access() & 0x02 != 0
    }
    pub fn writable(&self) -> bool {
        self.is_data() && self.access() & 0x02 != 0
    }
    /// System descriptor type (S = 0)
    pub fn system_type(&self) -> u8 {
        self.access() & 0x0F
    }
    pub fn flags(&self) -> u8 {
        ((self.raw_hi >> 20) & 0x0F) as u8
    }
    pub fn base(&self) -> u32 {
        (self.raw_lo >> 16) | ((self.raw_hi & 0xFF) << 16) | (self.raw_hi & 0xFF00_0000)
    }
    pub fn limit(&self) -> u32 {
        let raw = (self.raw_lo & 0xFFFF) | (self.raw_hi & 0x000F_0000);
        if self.flags() & 0x08 != 0 {
            (raw << 12) | 0xFFF
        } else {
            raw
        }
    }
    /// Gate fields
    pub fn gate_selector(&self) -> u16 {
        (self.raw_lo >> 16) as u16
    }
    pub fn gate_offset(&self) -> u32 {
        let lo = self.raw_lo & 0xFFFF;
        if self.system_type() & 0x08 != 0 {
            lo | (self.raw_hi & 0xFFFF_0000)
        } else {
            lo
        }
    }
    pub fn gate_param_count(&self) -> u8 {
        (self.raw_hi & 0x1F) as u8
    }
    /// 386 gate (32-bit pushes)
    pub fn gate_is_32(&self) -> bool {
        self.system_type() & 0x08 != 0
    }
    pub fn to_cache(self, selector: u16) -> SegmentCache {
        SegmentCache {
            selector,
            base: self.base(),
            limit: self.limit(),
            access: self.access(),
            flags: self.flags(),
            valid: true,
            real_mode: false,
        }
    }
}

/// Why an interrupt is being delivered
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum IntSource {
    /// INT n: gate DPL is checked against CPL, and virtual-8086 mode needs IOPL 3
    Software,
    /// INT3 and INTO: the same, but at any IOPL
    Trap,
    /// External interrupt from a PIC
    Hardware,
    /// CPU exception (may carry an error code)
    Exception,
}

/// A fault raised during an instruction
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) struct Fault {
    pub vector: u8,
    pub error: Option<u16>,
}

impl<M: Memory8086> Cpu8086<M> {
    // ------------------------------------------------------------------
    // Mode and register helpers
    // ------------------------------------------------------------------

    /// Protection enabled (CR0.PE)
    #[inline]
    pub fn in_protected_mode(&self) -> bool {
        self.protected_mode.msw & 1 != 0
    }

    /// Current privilege level
    #[inline]
    pub fn cpl(&self) -> u8 {
        if self.in_v86_mode() {
            3
        } else if self.in_protected_mode() && !self.seg_cache[SEG_CS].real_mode {
            (self.cs & 3) as u8
        } else {
            0
        }
    }

    /// Virtual-8086 mode (EFLAGS.VM; only ever set in protected mode)
    #[inline]
    pub fn in_v86_mode(&self) -> bool {
        self.flags & FLAG_VM != 0
    }

    /// Protected mode with descriptor-based segmentation (not V86)
    #[inline]
    pub(crate) fn protected_segmentation(&self) -> bool {
        self.in_protected_mode() && !self.in_v86_mode()
    }

    #[inline]
    pub(crate) fn iopl(&self) -> u8 {
        ((self.flags & FLAG_IOPL) >> 12) as u8
    }

    /// Mask applied to linear addresses (address bus width)
    #[inline]
    pub(crate) fn address_mask(&self) -> u32 {
        match self.model {
            CpuModel::Intel8086
            | CpuModel::Intel8088
            | CpuModel::Intel80186
            | CpuModel::Intel80188 => 0x000F_FFFF,
            CpuModel::Intel80286 => 0x00FF_FFFF,
            _ => 0xFFFF_FFFF,
        }
    }

    pub(crate) fn seg_value(&self, idx: usize) -> u16 {
        match idx {
            SEG_ES => self.es,
            SEG_CS => self.cs,
            SEG_SS => self.ss,
            SEG_DS => self.ds,
            SEG_FS => self.fs,
            _ => self.gs,
        }
    }

    pub(crate) fn set_seg_value(&mut self, idx: usize, v: u16) {
        match idx {
            SEG_ES => self.es = v,
            SEG_CS => self.cs = v,
            SEG_SS => self.ss = v,
            SEG_DS => self.ds = v,
            SEG_FS => self.fs = v,
            _ => self.gs = v,
        }
    }

    /// Linear address of segment:offset as the CPU would compute it now
    pub fn linear_address(&self, segment: u16, offset: u16) -> u32 {
        self.seg_base(segment).wrapping_add(offset as u32) & self.address_mask()
    }

    /// Linear address of CS:IP
    pub fn code_linear_address(&self) -> u32 {
        self.seg_base(self.cs).wrapping_add(self.ip) & self.address_mask()
    }

    /// Halt as if by HLT: execution resumes with the next external interrupt
    pub fn halt_until_interrupt(&mut self) {
        self.halted = true;
        self.halted_by_hlt = true;
    }

    /// Descriptor cache of segment register `idx` (ES, CS, SS, DS, FS, GS)
    pub fn segment_cache(&self, idx: usize) -> SegmentCache {
        self.seg_cache[idx]
    }

    /// Linear base of the segment currently identified by `sel`.
    ///
    /// Real mode with clean caches: `sel << 4`. Otherwise the cache of the
    /// segment register holding `sel` is used; selectors not held by any
    /// register are looked up in the descriptor tables (protected mode) or
    /// treated as real-mode paragraphs.
    #[inline]
    pub(crate) fn seg_base(&self, sel: u16) -> u32 {
        if !self.cache_dirty || self.in_v86_mode() {
            return (sel as u32) << 4;
        }
        self.seg_base_slow(sel)
    }

    fn seg_base_slow(&self, sel: u16) -> u32 {
        const ORDER: [usize; 6] = [SEG_DS, SEG_SS, SEG_ES, SEG_CS, SEG_FS, SEG_GS];
        for idx in ORDER {
            let c = &self.seg_cache[idx];
            if self.seg_value(idx) == sel && c.selector == sel {
                return c.base;
            }
        }
        if self.in_protected_mode() {
            if let Some(d) = self.peek_descriptor(sel) {
                return d.base();
            }
            0
        } else {
            (sel as u32) << 4
        }
    }

    /// Recompute whether any cache differs from real-mode semantics
    fn refresh_dirty(&mut self) {
        if self.in_protected_mode() {
            self.cache_dirty = true;
            return;
        }
        self.cache_dirty = (0..6).any(|i| {
            let c = &self.seg_cache[i];
            let v = self.seg_value(i);
            c.selector == v && c.base != (v as u32) << 4
        });
    }

    /// Rebuild all caches from the visible selectors as real-mode segments
    pub fn reset_segment_caches(&mut self) {
        for i in 0..6 {
            let v = self.seg_value(i);
            self.seg_cache[i] = SegmentCache::real_mode(v, i == SEG_CS);
        }
        self.ldt_cache = SegmentCache::default();
        self.tr_cache = SegmentCache::default();
        self.refresh_dirty();
    }

    /// Called when CR0/MSW changes
    pub(crate) fn on_cr0_written(&mut self, old_pe: bool) {
        let new_pe = self.in_protected_mode();
        if new_pe && !old_pe {
            // Entering protected mode: caches keep their real-mode contents
            // (refresh them from the visible selectors in case system code
            // assigned registers directly).
            for i in 0..6 {
                let v = self.seg_value(i);
                if self.seg_cache[i].selector != v {
                    self.seg_cache[i] = SegmentCache::real_mode(v, i == SEG_CS);
                }
            }
        }
        self.refresh_dirty();
    }

    // ------------------------------------------------------------------
    // Linear memory helpers (no segmentation)
    // ------------------------------------------------------------------

    #[inline]
    pub(crate) fn lin_read8(&mut self, addr: u32) -> u8 {
        if self.paging() {
            return self.paged_read8(addr, true);
        }
        self.memory.read(addr & self.address_mask())
    }

    #[inline]
    pub(crate) fn lin_write8(&mut self, addr: u32, v: u8) {
        if self.paging() {
            self.paged_write8(addr, v, true);
            return;
        }
        let a = addr & self.address_mask();
        self.memory.write(a, v);
    }

    pub(crate) fn lin_read16(&mut self, addr: u32) -> u16 {
        self.lin_read8(addr) as u16 | (self.lin_read8(addr.wrapping_add(1)) as u16) << 8
    }

    pub(crate) fn lin_read32(&mut self, addr: u32) -> u32 {
        self.lin_read16(addr) as u32 | (self.lin_read16(addr.wrapping_add(2)) as u32) << 16
    }

    pub(crate) fn lin_write16(&mut self, addr: u32, v: u16) {
        self.lin_write8(addr, v as u8);
        self.lin_write8(addr.wrapping_add(1), (v >> 8) as u8);
    }

    // ------------------------------------------------------------------
    // Faults
    // ------------------------------------------------------------------

    /// Latch a fault; the first one raised during an instruction wins
    pub(crate) fn raise(&mut self, vector: u8, error: Option<u16>) {
        if self.pending_fault.is_none() {
            self.pending_fault = Some(Fault { vector, error });
        }
    }

    pub(crate) fn raise_gp(&mut self, error: u16) {
        self.raise(EXC_GP, Some(error));
    }

    pub(crate) fn raise_ud(&mut self) {
        self.raise(EXC_UD, None);
    }

    /// Deliver a pending fault (called by `step` after the instruction).
    /// Rolls CS:IP/SP back to the faulting instruction first.
    pub(crate) fn deliver_pending_fault(&mut self) {
        let Some(first) = self.pending_fault.take() else {
            return;
        };
        // Until the 80188, a divide error returns to the next instruction
        if first.vector != 0 || self.model.supports_80286_instructions() {
            self.ip = self.instruction_start_ip;
        }
        self.sp = self.instruction_start_sp;
        // A divide error has changed no registers, but AAM 0 the flags
        if !self.keep_string_progress && first.vector != 0 {
            // Faults restart the instruction with its original register state
            let s = self.fault_snapshot;
            self.ax = s[0];
            self.bx = s[1];
            self.cx = s[2];
            self.dx = s[3];
            self.si = s[4];
            self.di = s[5];
            self.bp = s[6];
            self.flags = s[7];
        }
        self.keep_string_progress = false;
        self.segment_override = None;
        self.operand_size_override = false;
        self.address_size_override = false;

        self.deliver_interrupt(first.vector, first.error, IntSource::Exception);
        if let Some(second) = self.pending_fault.take() {
            // Fault while delivering a fault
            let contributory = |v: u8| matches!(v, 0 | 10 | 11 | 12 | 13);
            if first.vector == EXC_DF {
                self.shutdown = true;
                return;
            }
            if contributory(first.vector) && contributory(second.vector) {
                self.deliver_interrupt(EXC_DF, Some(0), IntSource::Exception);
            } else {
                self.deliver_interrupt(second.vector, second.error, IntSource::Exception);
            }
            if self.pending_fault.take().is_some() {
                self.shutdown = true;
            }
        }
    }

    /// True after a triple fault; the system should reset the CPU
    pub fn is_shutdown(&self) -> bool {
        self.shutdown
    }

    // ------------------------------------------------------------------
    // Descriptor tables
    // ------------------------------------------------------------------

    /// Read the descriptor for `sel` without side effects (no accessed
    /// bits, no page faults). `None` if outside the table or not mapped.
    fn peek_descriptor(&self, sel: u16) -> Option<Descriptor> {
        let index = (sel & !7) as u32;
        let (base, limit) = if sel & 4 != 0 {
            if !self.ldt_cache.valid {
                return None;
            }
            (self.ldt_cache.base, self.ldt_cache.limit)
        } else {
            (
                self.protected_mode.gdtr.base,
                self.protected_mode.gdtr.limit as u32,
            )
        };
        if index + 7 > limit {
            return None;
        }
        let addr = base.wrapping_add(index);
        let rd = |a: u32| -> Option<u32> {
            let mut v = 0;
            for i in 0..4 {
                let p = self.debug_translate(a.wrapping_add(i))?;
                v |= (self.memory.read(p) as u32) << (8 * i);
            }
            Some(v)
        };
        Some(Descriptor {
            raw_lo: rd(addr)?,
            raw_hi: rd(addr.wrapping_add(4))?,
        })
    }

    /// Read the descriptor for `sel` from the GDT or LDT. `None` if the
    /// selector is outside the table limit.
    pub(crate) fn read_descriptor(&mut self, sel: u16) -> Option<Descriptor> {
        let index = (sel & !7) as u32;
        let (base, limit) = if sel & 4 != 0 {
            if !self.ldt_cache.valid {
                return None;
            }
            (self.ldt_cache.base, self.ldt_cache.limit)
        } else {
            (
                self.protected_mode.gdtr.base,
                self.protected_mode.gdtr.limit as u32,
            )
        };
        if index + 7 > limit {
            return None;
        }
        let addr = base.wrapping_add(index);
        Some(Descriptor {
            raw_lo: self.lin_read32(addr),
            raw_hi: self.lin_read32(addr.wrapping_add(4)),
        })
    }

    pub(crate) fn descriptor_address(&self, sel: u16) -> u32 {
        let base = if sel & 4 != 0 {
            self.ldt_cache.base
        } else {
            self.protected_mode.gdtr.base
        };
        base.wrapping_add((sel & !7) as u32)
    }

    /// Set the accessed bit of a code/data descriptor
    fn set_accessed(&mut self, sel: u16) {
        let addr = self.descriptor_address(sel).wrapping_add(5);
        let a = self.lin_read8(addr);
        if a & 0x10 != 0 && a & 0x01 == 0 {
            self.lin_write8(addr, a | 1);
        }
    }

    // ------------------------------------------------------------------
    // Segment register loads
    // ------------------------------------------------------------------

    /// Load segment register `idx` with `sel` (MOV/POP/LDS... semantics).
    /// Returns false and raises a fault if the load is not allowed. CS is
    /// loaded only through far transfers.
    pub(crate) fn load_segment(&mut self, idx: usize, sel: u16) -> bool {
        if self.pending_fault.is_some() {
            // The selector could not be read
            return false;
        }
        if idx == SEG_SS {
            self.irq_inhibit = true;
            // Nor does a single step come between the loads of SS and SP
            self.debug_trap &= !debug::DR6_SINGLE_STEP;
        }
        if self.in_v86_mode() {
            self.set_seg_value(idx, sel);
            self.seg_cache[idx] = SegmentCache::v86(sel, idx == SEG_CS);
            return true;
        }
        if !self.in_protected_mode() {
            self.set_seg_value(idx, sel);
            self.seg_cache[idx] = self.seg_cache[idx].with_paragraph(sel);
            if self.cache_dirty {
                self.refresh_dirty();
            }
            return true;
        }
        let cpl = self.cpl();
        let rpl = (sel & 3) as u8;
        if sel & !3 == 0 {
            if idx == SEG_SS {
                self.raise_gp(0);
                return false;
            }
            self.set_seg_value(idx, sel);
            self.seg_cache[idx] = self.seg_cache[idx].without_segment(sel);
            return true;
        }
        let Some(d) = self.read_descriptor(sel) else {
            self.raise_gp(sel & !3);
            return false;
        };
        if idx == SEG_SS {
            if rpl != cpl || !d.writable() || d.dpl() != cpl {
                self.raise_gp(sel & !3);
                return false;
            }
            if !d.present() {
                self.raise(EXC_SS, Some(sel & !3));
                return false;
            }
        } else {
            if !d.readable() || !d.is_segment() {
                self.raise_gp(sel & !3);
                return false;
            }
            if (d.is_data() || !d.conforming()) && cpl.max(rpl) > d.dpl() {
                self.raise_gp(sel & !3);
                return false;
            }
            if !d.present() {
                self.raise(EXC_NP, Some(sel & !3));
                return false;
            }
        }
        self.set_accessed(sel);
        self.set_seg_value(idx, sel);
        self.seg_cache[idx] = d.to_cache(sel);
        if idx == SEG_SS {
            self.irq_inhibit = true;
            // Nor does a single step come between the loads of SS and SP
            self.debug_trap &= !debug::DR6_SINGLE_STEP;
        }
        true
    }

    /// Load CS for a control transfer after the checks were done
    fn commit_cs(&mut self, sel: u16, d: Descriptor, new_cpl: u8) {
        let sel = (sel & !3) | new_cpl as u16;
        self.set_accessed(sel);
        self.cs = sel;
        self.seg_cache[SEG_CS] = d.to_cache(sel);
    }

    /// Load CS in real mode
    fn commit_cs_real(&mut self, sel: u16) {
        if self.in_v86_mode() {
            self.cs = sel;
            self.seg_cache[SEG_CS] = SegmentCache::v86(sel, true);
            return;
        }
        self.cs = sel;
        self.seg_cache[SEG_CS].selector = sel;
        self.seg_cache[SEG_CS].base = (sel as u32) << 4;
        self.seg_cache[SEG_CS].valid = true;
        self.seg_cache[SEG_CS].real_mode = true;
        if self.cache_dirty {
            self.refresh_dirty();
        }
    }

    /// Validate a code segment selector as a control transfer target
    /// (direct JMP/CALL/RET). Returns the descriptor.
    fn check_code_target(&mut self, sel: u16, d: &Descriptor) -> bool {
        if !d.is_code() {
            self.raise_gp(sel & !3);
            return false;
        }
        if !d.present() {
            self.raise(EXC_NP, Some(sel & !3));
            return false;
        }
        true
    }

    // ------------------------------------------------------------------
    // Stack helpers for privilege changes
    // ------------------------------------------------------------------

    fn push16_raw(&mut self, v: u16) {
        self.sp = self.merge_sp(self.sp.wrapping_sub(2));
        if self.check_operand(SEG_SS, self.sp_off(), 2, true) {
            self.lin_write16(self.linear(SEG_SS, self.sp_off()), v);
        }
    }

    fn push32_raw(&mut self, v: u32) {
        self.sp = self.merge_sp(self.sp.wrapping_sub(4));
        if self.check_operand(SEG_SS, self.sp_off(), 4, true) {
            let addr = self.linear(SEG_SS, self.sp_off());
            self.lin_write16(addr, v as u16);
            self.lin_write16(addr.wrapping_add(2), (v >> 16) as u16);
        }
    }

    fn push_sized(&mut self, v: u32, op32: bool) {
        if op32 {
            self.push32_raw(v);
        } else {
            self.push16_raw(v as u16);
        }
    }

    /// Read a value from the current stack at SP + `offset` without popping
    fn stack_peek(&mut self, offset: u32, op32: bool) -> u32 {
        let offset = self.sp.wrapping_add(offset) & self.sp_mask();
        if !self.check_operand(SEG_SS, offset, if op32 { 4 } else { 2 }, false) {
            return 0;
        }
        let addr = self.linear(SEG_SS, offset);
        if op32 {
            self.lin_read32(addr)
        } else {
            self.lin_read16(addr) as u32
        }
    }

    /// Inner-level stack pointer for privilege level `dpl` from the TSS
    fn tss_stack(&mut self, dpl: u8) -> Option<(u16, u32)> {
        if !self.tr_cache.valid {
            self.raise(EXC_TS, Some(self.protected_mode.tr & !3));
            return None;
        }
        let base = self.tr_cache.base;
        let is32 = self.tr_cache.access & 0x08 != 0;
        let (sp_off, ss_off, need) = if is32 {
            (
                4 + dpl as u32 * 8,
                8 + dpl as u32 * 8,
                8 + dpl as u32 * 8 + 1,
            )
        } else {
            (
                2 + dpl as u32 * 4,
                4 + dpl as u32 * 4,
                4 + dpl as u32 * 4 + 1,
            )
        };
        if need > self.tr_cache.limit {
            self.raise(EXC_TS, Some(self.protected_mode.tr & !3));
            return None;
        }
        let sp = if is32 {
            self.lin_read32(base + sp_off)
        } else {
            self.lin_read16(base + sp_off) as u32
        };
        let ss = self.lin_read16(base + ss_off);
        Some((ss, sp))
    }

    /// Validate an inner stack selector for privilege `dpl`
    fn check_inner_ss(&mut self, ss: u16, dpl: u8) -> Option<Descriptor> {
        if ss & !3 == 0 {
            self.raise(EXC_TS, Some(0));
            return None;
        }
        let Some(d) = self.read_descriptor(ss) else {
            self.raise(EXC_TS, Some(ss & !3));
            return None;
        };
        if (ss & 3) as u8 != dpl || d.dpl() != dpl || !d.writable() {
            self.raise(EXC_TS, Some(ss & !3));
            return None;
        }
        if !d.present() {
            self.raise(EXC_SS, Some(ss & !3));
            return None;
        }
        Some(d)
    }

    fn switch_stack(&mut self, ss: u16, sp: u32, d: Descriptor) {
        self.set_accessed(ss);
        self.ss = ss;
        self.seg_cache[SEG_SS] = d.to_cache(ss);
        self.sp = self.merge_sp(sp);
    }

    /// Do a transfer of control as a whole or not at all: after a fault at
    /// any step (such as a page fault when the return address is pushed) the
    /// registers are those from before, so that the instruction can be
    /// restarted. A task switch is the exception, it may fault in the new task.
    fn transfer(&mut self, steps: impl FnOnce(&mut Self)) {
        let segments: [u16; 6] = std::array::from_fn(|i| self.seg_value(i));
        let (caches, dirty, task) = (self.seg_cache, self.cache_dirty, self.tr_cache);
        let (ip, sp, flags) = (self.ip, self.sp, self.flags);
        if self.pending_fault.is_some() {
            // The target could not be read
            return;
        }
        steps(self);
        self.check_jump_target();
        if self.pending_fault.is_none() || self.tr_cache.base != task.base {
            return;
        }
        for (idx, v) in segments.into_iter().enumerate() {
            self.set_seg_value(idx, v);
        }
        (self.seg_cache, self.cache_dirty) = (caches, dirty);
        (self.ip, self.sp, self.flags) = (ip, sp, flags);
    }

    /// After returning to an outer level, null data segment registers the
    /// new level may not use
    fn invalidate_outer_segments(&mut self) {
        let cpl = self.cpl();
        for idx in [SEG_ES, SEG_DS, SEG_FS, SEG_GS] {
            let c = self.seg_cache[idx];
            if !c.valid {
                continue;
            }
            let dpl = (c.access >> 5) & 3;
            let is_code = c.access & 0x08 != 0;
            let conforming = is_code && c.access & 0x04 != 0;
            if dpl < cpl && !conforming {
                self.set_seg_value(idx, 0);
                self.seg_cache[idx] = self.seg_cache[idx].without_segment(0);
            }
        }
    }

    // ------------------------------------------------------------------
    // Interrupts and exceptions
    // ------------------------------------------------------------------

    /// Deliver interrupt `vector` through the IVT or IDT.
    ///
    /// For software interrupts and hardware interrupts the return address is
    /// the current IP; for exceptions the caller has already rolled IP back to
    /// the faulting instruction.
    pub(crate) fn deliver_interrupt(&mut self, vector: u8, error: Option<u16>, src: IntSource) {
        // The handler is not single-stepped
        self.debug_trap &= !debug::DR6_SINGLE_STEP;
        self.transfer(|cpu| cpu.deliver_interrupt_steps(vector, error, src));
    }

    fn deliver_interrupt_steps(&mut self, vector: u8, error: Option<u16>, src: IntSource) {
        if !self.in_protected_mode() {
            self.deliver_real_mode(vector);
            return;
        }
        let from_v86 = self.in_v86_mode();
        if from_v86 && src == IntSource::Software && self.iopl() < 3 {
            // INT n is IOPL-sensitive in V86: the monitor emulates it
            self.raise_gp(0);
            return;
        }
        let by_program = matches!(src, IntSource::Software | IntSource::Trap);
        let ext = if by_program { 0 } else { 1 };
        let idt_sel = (vector as u16) * 8 + 2 + ext;
        let idt = self.protected_mode.idtr;
        let off = (vector as u32) * 8;
        if off + 7 > idt.limit as u32 {
            self.raise_gp(idt_sel);
            return;
        }
        let addr = idt.base.wrapping_add(off);
        let gate = Descriptor {
            raw_lo: self.lin_read32(addr),
            raw_hi: self.lin_read32(addr.wrapping_add(4)),
        };
        let gtype = gate.system_type();
        if gate.is_segment() || !matches!(gtype, 0x5 | 0x6 | 0x7 | 0xE | 0xF) {
            self.raise_gp(idt_sel);
            return;
        }
        if by_program && gate.dpl() < self.cpl() {
            self.raise_gp(idt_sel);
            return;
        }
        if !gate.present() {
            self.raise(EXC_NP, Some(idt_sel));
            return;
        }
        if gtype == 0x5 {
            // Task gate: switch tasks, then push any error code on the new
            // task's stack
            self.task_gate_switch(&gate, super::task::SwitchKind::Call);
            if let (Some(e), None) = (error, self.pending_fault) {
                let op32 = self.tr_cache.access & 0x08 != 0;
                self.push_sized(e as u32, op32);
            }
            return;
        }
        let target = gate.gate_selector();
        if target & !3 == 0 {
            self.raise_gp(ext);
            return;
        }
        let Some(cd) = self.read_descriptor(target) else {
            self.raise_gp((target & !3) + ext);
            return;
        };
        if !cd.is_code() || cd.dpl() > self.cpl() {
            self.raise_gp((target & !3) + ext);
            return;
        }
        if !cd.present() {
            self.raise(EXC_NP, Some((target & !3) + ext));
            return;
        }
        let gate32 = gate.gate_is_32();
        let old_flags = self.flags;
        let old_cs = self.cs;
        let old_ip = self.ip;
        let new_cpl = if cd.conforming() {
            self.cpl()
        } else {
            cd.dpl()
        };
        if from_v86 && new_cpl != 0 {
            // V86 interrupts must go to a ring 0 non-conforming handler
            self.raise_gp((target & !3) + ext);
            return;
        }
        if new_cpl < self.cpl() {
            let Some((ss, sp)) = self.tss_stack(new_cpl) else {
                return;
            };
            let Some(ssd) = self.check_inner_ss(ss, new_cpl) else {
                return;
            };
            let old_ss = self.ss;
            let old_sp = self.sp;
            if from_v86 {
                // Leave V86 before the ring 0 stack is used
                self.flags &= !FLAG_VM;
                self.cache_dirty = true;
            }
            self.switch_stack(ss, sp, ssd);
            if from_v86 {
                for idx in [SEG_GS, SEG_FS, SEG_DS, SEG_ES] {
                    let v = self.seg_value(idx);
                    self.push_sized(v as u32, gate32);
                }
            }
            self.push_sized(old_ss as u32, gate32);
            self.push_sized(old_sp, gate32);
            if from_v86 {
                for idx in [SEG_GS, SEG_FS, SEG_DS, SEG_ES] {
                    self.set_seg_value(idx, 0);
                    self.seg_cache[idx] = self.seg_cache[idx].without_segment(0);
                }
            }
        }
        self.push_sized(old_flags, gate32);
        self.push_sized(old_cs as u32, gate32);
        self.push_sized(old_ip, gate32);
        if let Some(code) = error {
            self.push_sized(code as u32, gate32);
        }
        self.commit_cs(target, cd, new_cpl);
        self.ip = if gate32 {
            gate.gate_offset()
        } else {
            gate.gate_offset() & 0xFFFF
        };
        self.flags &= !(FLAG_TF | FLAG_NT | FLAG_RF | FLAG_VM);
        if gtype & 1 == 0 {
            // Interrupt gate
            self.flags &= !FLAG_IF;
        }
        self.halted = false;
        self.halted_by_hlt = false;
    }

    fn deliver_real_mode(&mut self, vector: u8) {
        let flags = self.flags as u16;
        let cs = self.cs;
        let ip = self.ip as u16;
        self.push(flags);
        self.push(cs);
        self.push(ip);
        self.flags &= !(FLAG_IF | FLAG_TF);
        let base = self.protected_mode.idtr.base;
        let entry = base.wrapping_add(vector as u32 * 4);
        let new_ip = self.lin_read16(entry);
        let new_cs = self.lin_read16(entry.wrapping_add(2));
        self.ip = new_ip as u32;
        self.commit_cs_real(new_cs);
    }

    // ------------------------------------------------------------------
    // Far control transfers
    // ------------------------------------------------------------------

    /// JMP far
    pub(crate) fn far_jump(&mut self, sel: u16, offset: u32) {
        self.transfer(|cpu| cpu.far_jump_steps(sel, offset));
    }

    fn far_jump_steps(&mut self, sel: u16, offset: u32) {
        if !self.protected_segmentation() {
            self.ip = offset;
            self.commit_cs_real(sel);
            return;
        }
        if sel & !3 == 0 {
            self.raise_gp(0);
            return;
        }
        let Some(d) = self.read_descriptor(sel) else {
            self.raise_gp(sel & !3);
            return;
        };
        let cpl = self.cpl();
        if d.is_code() {
            let rpl = (sel & 3) as u8;
            let ok = if d.conforming() {
                d.dpl() <= cpl
            } else {
                rpl <= cpl && d.dpl() == cpl
            };
            if !ok {
                self.raise_gp(sel & !3);
                return;
            }
            if !self.check_code_target(sel, &d) {
                return;
            }
            self.commit_cs(sel, d, cpl);
            self.ip = offset;
            return;
        }
        match d.system_type() {
            0x4 | 0xC => {
                // Call gate
                let rpl = (sel & 3) as u8;
                if d.dpl() < cpl || d.dpl() < rpl {
                    self.raise_gp(sel & !3);
                    return;
                }
                if !d.present() {
                    self.raise(EXC_NP, Some(sel & !3));
                    return;
                }
                let target = d.gate_selector();
                if target & !3 == 0 {
                    self.raise_gp(0);
                    return;
                }
                let Some(cd) = self.read_descriptor(target) else {
                    self.raise_gp(target & !3);
                    return;
                };
                let ok = cd.is_code()
                    && if cd.conforming() {
                        cd.dpl() <= cpl
                    } else {
                        cd.dpl() == cpl
                    };
                if !ok {
                    self.raise_gp(target & !3);
                    return;
                }
                if !self.check_code_target(target, &cd) {
                    return;
                }
                self.commit_cs(target, cd, cpl);
                self.ip = d.gate_offset();
            }
            0x1 | 0x9 | 0x5 => {
                // TSS or task gate: task switch
                let rpl = (sel & 3) as u8;
                if d.dpl() < cpl || d.dpl() < rpl {
                    self.raise_gp(sel & !3);
                    return;
                }
                if !d.present() {
                    self.raise(EXC_NP, Some(sel & !3));
                    return;
                }
                if d.system_type() == 0x5 {
                    self.task_gate_switch(&d, super::task::SwitchKind::Jump);
                } else {
                    self.task_switch(sel, d, super::task::SwitchKind::Jump);
                }
            }
            _ => {
                self.raise_gp(sel & !3);
            }
        }
    }

    /// CALL far. Return address is the current IP.
    pub(crate) fn far_call(&mut self, sel: u16, offset: u32, op32: bool) {
        self.transfer(|cpu| cpu.far_call_steps(sel, offset, op32));
    }

    fn far_call_steps(&mut self, sel: u16, offset: u32, op32: bool) {
        if !self.protected_segmentation() {
            let cs = self.cs;
            let ip = self.ip;
            if op32 {
                self.push32_real(cs as u32);
                self.push32_real(ip);
            } else {
                self.push(cs);
                self.push(ip as u16);
            }
            self.ip = offset;
            self.commit_cs_real(sel);
            return;
        }
        if sel & !3 == 0 {
            self.raise_gp(0);
            return;
        }
        let Some(d) = self.read_descriptor(sel) else {
            self.raise_gp(sel & !3);
            return;
        };
        let cpl = self.cpl();
        let ret_cs = self.cs;
        let ret_ip = self.ip;
        if d.is_code() {
            let rpl = (sel & 3) as u8;
            let ok = if d.conforming() {
                d.dpl() <= cpl
            } else {
                rpl <= cpl && d.dpl() == cpl
            };
            if !ok {
                self.raise_gp(sel & !3);
                return;
            }
            if !self.check_code_target(sel, &d) {
                return;
            }
            self.push_sized(ret_cs as u32, op32);
            self.push_sized(ret_ip, op32);
            self.commit_cs(sel, d, cpl);
            self.ip = offset;
            return;
        }
        match d.system_type() {
            0x4 | 0xC => {
                let rpl = (sel & 3) as u8;
                if d.dpl() < cpl || d.dpl() < rpl {
                    self.raise_gp(sel & !3);
                    return;
                }
                if !d.present() {
                    self.raise(EXC_NP, Some(sel & !3));
                    return;
                }
                let target = d.gate_selector();
                if target & !3 == 0 {
                    self.raise_gp(0);
                    return;
                }
                let Some(cd) = self.read_descriptor(target) else {
                    self.raise_gp(target & !3);
                    return;
                };
                if !cd.is_code() || cd.dpl() > cpl {
                    self.raise_gp(target & !3);
                    return;
                }
                if !cd.present() {
                    self.raise(EXC_NP, Some(target & !3));
                    return;
                }
                let gate32 = d.gate_is_32();
                if !cd.conforming() && cd.dpl() < cpl {
                    // Call to a more privileged level: switch stacks and copy
                    // the parameters
                    let new_cpl = cd.dpl();
                    let Some((ss, sp)) = self.tss_stack(new_cpl) else {
                        return;
                    };
                    let Some(ssd) = self.check_inner_ss(ss, new_cpl) else {
                        return;
                    };
                    let count = d.gate_param_count() as u32;
                    let size = if gate32 { 4 } else { 2 };
                    let params: Vec<u32> = (0..count)
                        .map(|i| self.stack_peek(i * size, gate32))
                        .collect();
                    let old_ss = self.ss;
                    let old_sp = self.sp;
                    self.switch_stack(ss, sp, ssd);
                    self.push_sized(old_ss as u32, gate32);
                    self.push_sized(old_sp, gate32);
                    for p in params.iter().rev() {
                        self.push_sized(*p, gate32);
                    }
                    self.push_sized(ret_cs as u32, gate32);
                    self.push_sized(ret_ip, gate32);
                    self.commit_cs(target, cd, new_cpl);
                } else {
                    self.push_sized(ret_cs as u32, gate32);
                    self.push_sized(ret_ip, gate32);
                    self.commit_cs(target, cd, cpl);
                }
                self.ip = if gate32 {
                    d.gate_offset()
                } else {
                    d.gate_offset() & 0xFFFF
                };
            }
            0x1 | 0x9 | 0x5 => {
                // TSS or task gate: task switch with back link
                let rpl = (sel & 3) as u8;
                if d.dpl() < cpl || d.dpl() < rpl {
                    self.raise_gp(sel & !3);
                    return;
                }
                if !d.present() {
                    self.raise(EXC_NP, Some(sel & !3));
                    return;
                }
                if d.system_type() == 0x5 {
                    self.task_gate_switch(&d, super::task::SwitchKind::Call);
                } else {
                    self.task_switch(sel, d, super::task::SwitchKind::Call);
                }
            }
            _ => {
                self.raise_gp(sel & !3);
            }
        }
    }

    fn push32_real(&mut self, v: u32) {
        self.push((v >> 16) as u16);
        self.push(v as u16);
    }

    /// RETF [imm16]
    pub(crate) fn far_return(&mut self, imm: u16, op32: bool) {
        self.transfer(|cpu| cpu.far_return_steps(imm, op32));
    }

    fn far_return_steps(&mut self, imm: u16, op32: bool) {
        let size = if op32 { 4 } else { 2 };
        let new_ip = self.stack_peek(0, op32);
        let new_cs = self.stack_peek(size, op32) as u16;
        if !self.protected_segmentation() {
            self.sp = self.merge_sp(self.sp.wrapping_add(size * 2 + imm as u32));
            self.ip = if op32 { new_ip } else { new_ip & 0xFFFF };
            self.commit_cs_real(new_cs);
            return;
        }
        let cpl = self.cpl();
        let rpl = (new_cs & 3) as u8;
        if new_cs & !3 == 0 {
            self.raise_gp(0);
            return;
        }
        let Some(d) = self.read_descriptor(new_cs) else {
            self.raise_gp(new_cs & !3);
            return;
        };
        if rpl < cpl
            || !d.is_code()
            || (d.conforming() && d.dpl() > rpl)
            || (!d.conforming() && d.dpl() != rpl)
        {
            self.raise_gp(new_cs & !3);
            return;
        }
        if !d.present() {
            self.raise(EXC_NP, Some(new_cs & !3));
            return;
        }
        if rpl == cpl {
            self.sp = self.merge_sp(self.sp.wrapping_add(size * 2 + imm as u32));
            self.commit_cs(new_cs, d, cpl);
            self.ip = new_ip;
            return;
        }
        // Return to an outer privilege level
        let new_sp = self.stack_peek(size * 2 + imm as u32, op32);
        let new_ss = self.stack_peek(size * 3 + imm as u32, op32) as u16;
        if new_ss & !3 == 0 {
            self.raise_gp(0);
            return;
        }
        let Some(ssd) = self.read_descriptor(new_ss) else {
            self.raise_gp(new_ss & !3);
            return;
        };
        if (new_ss & 3) as u8 != rpl || ssd.dpl() != rpl || !ssd.writable() {
            self.raise_gp(new_ss & !3);
            return;
        }
        if !ssd.present() {
            self.raise(EXC_SS, Some(new_ss & !3));
            return;
        }
        self.commit_cs(new_cs, d, rpl);
        self.ip = new_ip;
        self.switch_stack(new_ss, new_sp, ssd);
        self.sp = self.merge_sp(self.sp.wrapping_add(imm as u32));
        self.invalidate_outer_segments();
    }

    /// IRET / IRETD
    pub(crate) fn interrupt_return(&mut self, op32: bool) {
        self.transfer(|cpu| cpu.interrupt_return_steps(op32));
    }

    fn interrupt_return_steps(&mut self, op32: bool) {
        let size = if op32 { 4 } else { 2 };
        let new_ip = self.stack_peek(0, op32);
        let new_cs = self.stack_peek(size, op32) as u16;
        let new_flags = self.stack_peek(size * 2, op32);
        if self.in_v86_mode() {
            if self.iopl() < 3 {
                self.raise_gp(0);
                return;
            }
            self.sp = self.merge_sp(self.sp.wrapping_add(size * 3));
            self.ip = new_ip & 0xFFFF;
            self.commit_cs_real(new_cs);
            // IOPL and VM cannot be changed from V86
            let mut mask: u32 = if op32 { 0x0024_7FD5 } else { 0x7FD5 };
            mask &= !(FLAG_IOPL | FLAG_VM);
            self.flags = (self.flags & !mask) | (new_flags & mask) | 0x0002;
            return;
        }
        if !self.in_protected_mode() {
            self.sp = self.merge_sp(self.sp.wrapping_add(size * 3));
            self.ip = if op32 { new_ip } else { new_ip & 0xFFFF };
            self.commit_cs_real(new_cs);
            self.write_flags_popf(new_flags, op32);
            self.flags |= new_flags & FLAG_RF & if op32 { u32::MAX } else { 0 };
            return;
        }
        if self.flags & FLAG_NT != 0 {
            // Return from a nested task to the TSS in the back link
            let back = self.lin_read16(self.tr_cache.base);
            if back & 4 != 0 || back & !3 == 0 {
                self.raise(super::pmode::EXC_TS, Some(back & !3));
                return;
            }
            let Some(d) = self.read_descriptor(back) else {
                self.raise(super::pmode::EXC_TS, Some(back & !3));
                return;
            };
            self.task_switch(back, d, super::task::SwitchKind::Iret);
            return;
        }
        let cpl = self.cpl();
        if op32 && cpl == 0 && new_flags & FLAG_VM != 0 {
            self.return_to_v86(new_ip, new_cs, new_flags);
            return;
        }
        let rpl = (new_cs & 3) as u8;
        if new_cs & !3 == 0 {
            self.raise_gp(0);
            return;
        }
        let Some(d) = self.read_descriptor(new_cs) else {
            self.raise_gp(new_cs & !3);
            return;
        };
        if rpl < cpl
            || !d.is_code()
            || (d.conforming() && d.dpl() > rpl)
            || (!d.conforming() && d.dpl() != rpl)
        {
            self.raise_gp(new_cs & !3);
            return;
        }
        if !d.present() {
            self.raise(EXC_NP, Some(new_cs & !3));
            return;
        }
        let outer = rpl > cpl;
        let (new_sp, new_ss, ssd) = if outer {
            let new_sp = self.stack_peek(size * 3, op32);
            let new_ss = self.stack_peek(size * 4, op32) as u16;
            if new_ss & !3 == 0 {
                self.raise_gp(0);
                return;
            }
            let Some(ssd) = self.read_descriptor(new_ss) else {
                self.raise_gp(new_ss & !3);
                return;
            };
            if (new_ss & 3) as u8 != rpl || ssd.dpl() != rpl || !ssd.writable() {
                self.raise_gp(new_ss & !3);
                return;
            }
            if !ssd.present() {
                self.raise(EXC_SS, Some(new_ss & !3));
                return;
            }
            (new_sp, new_ss, Some(ssd))
        } else {
            (0, 0, None)
        };

        // Flags: IOPL only at CPL 0, IF only when CPL <= IOPL
        let mut mask: u32 = if op32 { 0x0024_7FD5 } else { 0x7FD5 };
        // VM is only set by the IRETD path above (CPL 0)
        if op32 {
            mask |= FLAG_RF;
        }
        if cpl > 0 {
            mask &= !FLAG_IOPL;
        }
        if cpl > self.iopl() {
            mask &= !FLAG_IF;
        }
        self.flags = (self.flags & !mask) | (new_flags & mask) | 0x0002;

        self.commit_cs(new_cs, d, rpl);
        self.ip = if op32 { new_ip } else { new_ip & 0xFFFF };
        if let Some(ssd) = ssd {
            self.switch_stack(new_ss, new_sp, ssd);
            self.invalidate_outer_segments();
        } else {
            self.sp = self.merge_sp(self.sp.wrapping_add(size * 3));
        }
    }

    /// IRETD at CPL 0 with VM set in the popped EFLAGS: the frame continues
    /// with ESP, SS, ES, DS, FS and GS, all loaded as V86 segments
    fn return_to_v86(&mut self, new_ip: u32, new_cs: u16, new_flags: u32) {
        let new_sp = self.stack_peek(12, true);
        let segs: [u16; 5] = [16, 20, 24, 28, 32].map(|o| self.stack_peek(o, true) as u16);
        if self.pending_fault.is_some() {
            return;
        }
        let [ss, es, ds, fs, gs] = segs;
        self.flags = (new_flags & 0x0027_7FD5) | 0x0002;
        self.cache_dirty = true;
        for (idx, sel) in [
            (SEG_CS, new_cs),
            (SEG_SS, ss),
            (SEG_ES, es),
            (SEG_DS, ds),
            (SEG_FS, fs),
            (SEG_GS, gs),
        ] {
            self.set_seg_value(idx, sel);
            self.seg_cache[idx] = SegmentCache::v86(sel, idx == SEG_CS);
        }
        self.ip = new_ip & 0xFFFF;
        self.sp = new_sp;
    }

    /// Load the segment registers for a task whose EFLAGS has VM set
    pub(crate) fn load_v86_segments(&mut self, segs: [u16; 6]) {
        self.cache_dirty = true;
        for (idx, sel) in segs.into_iter().enumerate() {
            self.set_seg_value(idx, sel);
            self.seg_cache[idx] = SegmentCache::v86(sel, idx == SEG_CS);
        }
    }

    /// POPF semantics for the new FLAGS value
    pub(crate) fn write_flags_popf(&mut self, value: u32, op32: bool) {
        if !self.model.supports_80286_instructions() {
            self.flags = value & 0x0FD5 | 0xF002;
            return;
        }
        let mut mask: u32 = if op32 { 0x0024_7FD5 } else { 0x7FD5 };
        if !self.model.supports_80386_instructions() && !self.in_protected_mode() {
            // The 80286 keeps IOPL and NT clear in real mode, which programs use to
            // tell it from the 80386
            mask &= !(FLAG_IOPL | FLAG_NT);
        }
        // AC exists from the 486, ID (CPUID present) from the Pentium; the
        // bits stay clear on older CPUs, which is how software tells them apart
        if !self.model.supports_80486_instructions() {
            mask &= !0x0004_0000;
        }
        if !self.model.supports_pentium_instructions() {
            mask &= !0x0020_0000;
        }
        if self.in_protected_mode() {
            if self.cpl() > 0 {
                mask &= !FLAG_IOPL;
            }
            if self.cpl() > self.iopl() {
                mask &= !FLAG_IF;
            }
        }
        self.flags = (self.flags & !mask) | (value & mask) | 0x0002;
    }

    /// True when an I/O access of `size` bytes at `port` is allowed; raises
    /// #GP(0) otherwise. Protected mode allows it when CPL <= IOPL; V86
    /// mode and code above IOPL fall back to the I/O permission bitmap of a
    /// 386 TSS (a set bit for any of the bytes denies the access).
    pub(crate) fn check_io_access(&mut self, port: u16, size: u32) -> bool {
        if self.pending_fault.is_some() {
            // The rest of the instruction could not be fetched
            return false;
        }
        if self.io_access_allowed(port, size) {
            return true;
        }
        self.raise_gp(0);
        false
    }

    /// True when the running code may access `size` bytes at `port`
    /// without a fault (the test of [`Self::check_io_access`], without
    /// raising #GP). Firmware emulation uses it to decide whether port
    /// I/O it performs for a virtual-8086 task must run as real IN/OUT
    /// instructions that the V86 monitor can trap.
    pub fn io_access_allowed(&mut self, port: u16, size: u32) -> bool {
        if !self.in_protected_mode() || (!self.in_v86_mode() && self.cpl() <= self.iopl()) {
            return true;
        }
        self.io_bitmap_allows(port, size)
    }

    fn io_bitmap_allows(&mut self, port: u16, size: u32) -> bool {
        let tr = self.tr_cache;
        // Only a 386 TSS (type 9/B) has a bitmap
        if !tr.valid || tr.access & 0x08 == 0 || tr.limit < 0x67 {
            return false;
        }
        let map = self.lin_read16(tr.base.wrapping_add(0x66)) as u32;
        let off = map + (port as u32 >> 3);
        if off + 1 > tr.limit {
            return false;
        }
        let bits = self.lin_read16(tr.base.wrapping_add(off)) as u32;
        let mask = ((1u32 << size) - 1) << (port & 7);
        bits & mask == 0
    }

    /// True when CLI/STI are allowed (CPL <= IOPL); raises #GP(0) otherwise
    pub(crate) fn check_io_privilege(&mut self) -> bool {
        if self.in_protected_mode() && self.cpl() > self.iopl() {
            self.raise_gp(0);
            return false;
        }
        true
    }

    /// True when CPL is 0 (or real mode); raises #GP(0) otherwise
    pub(crate) fn check_cpl0(&mut self) -> bool {
        if self.in_protected_mode() && self.cpl() != 0 {
            self.raise_gp(0);
            return false;
        }
        true
    }

    // ------------------------------------------------------------------
    // System instructions
    // ------------------------------------------------------------------

    /// LLDT
    pub(crate) fn load_ldtr(&mut self, sel: u16) {
        if !self.protected_segmentation() {
            self.raise_ud();
            return;
        }
        if !self.check_cpl0() || self.pending_fault.is_some() {
            // Not allowed, or the selector could not be read
            return;
        }
        if sel & !3 == 0 {
            self.protected_mode.load_ldtr(sel);
            self.ldt_cache = SegmentCache::default();
            return;
        }
        if sel & 4 != 0 {
            self.raise_gp(sel & !3);
            return;
        }
        let Some(d) = self.read_descriptor(sel) else {
            self.raise_gp(sel & !3);
            return;
        };
        if d.is_segment() || d.system_type() != 0x2 {
            self.raise_gp(sel & !3);
            return;
        }
        if !d.present() {
            self.raise(EXC_NP, Some(sel & !3));
            return;
        }
        self.protected_mode.load_ldtr(sel);
        self.ldt_cache = d.to_cache(sel);
    }

    /// LOADALL of the 80286, which Intel never documented: every register from a
    /// table at 800h, the hidden parts of the segment registers included. DOS
    /// drivers reach extended memory from real mode with it.
    pub(crate) fn loadall_286(&mut self) {
        const TABLE: u32 = 0x800;
        let table: [u8; 0x66] = std::array::from_fn(|i| self.lin_read8(TABLE + i as u32));
        let word = |at: usize| u16::from_le_bytes([table[at], table[at + 1]]);

        // It cannot leave protected mode.
        let was_protected = self.in_protected_mode();
        self.protected_mode.set_msw(word(0x06));
        if was_protected {
            self.protected_mode.enable_protected_mode();
        }
        let real_mode = !self.in_protected_mode();

        // A base of 24 bits, the access rights and a limit
        let cache = |at: usize, selector: u16| SegmentCache {
            selector,
            base: u32::from_le_bytes([table[at], table[at + 1], table[at + 2], 0]),
            limit: word(at + 4).into(),
            access: table[at + 3],
            flags: 0,
            valid: table[at + 3] & 0x80 != 0,
            real_mode,
        };
        for (segment, selector, at) in [
            (SEG_ES, 0x24, 0x36),
            (SEG_CS, 0x22, 0x3C),
            (SEG_SS, 0x20, 0x42),
            (SEG_DS, 0x1E, 0x48),
        ] {
            self.set_seg_value(segment, word(selector));
            self.seg_cache[segment] = cache(at, word(selector));
        }
        let gdt = cache(0x4E, 0);
        self.protected_mode.load_gdtr(gdt.base, gdt.limit as u16);
        let idt = cache(0x5A, 0);
        self.protected_mode.load_idtr(idt.base, idt.limit as u16);
        self.protected_mode.load_ldtr(word(0x1C));
        self.ldt_cache = cache(0x54, word(0x1C));
        self.protected_mode.load_tr(word(0x16));
        self.tr_cache = cache(0x60, word(0x16));

        self.flags = u32::from(word(0x18)) & 0x7FD5 | 2;
        self.ip = word(0x1A).into();
        for (register, at) in [
            (&mut self.di, 0x26),
            (&mut self.si, 0x28),
            (&mut self.bp, 0x2A),
            (&mut self.sp, 0x2C),
            (&mut self.bx, 0x2E),
            (&mut self.dx, 0x30),
            (&mut self.cx, 0x32),
            (&mut self.ax, 0x34),
        ] {
            *register = word(at).into();
        }
        self.refresh_dirty();
    }

    /// LTR
    pub(crate) fn load_tr(&mut self, sel: u16) {
        if !self.protected_segmentation() {
            self.raise_ud();
            return;
        }
        if !self.check_cpl0() {
            return;
        }
        if sel & !3 == 0 || sel & 4 != 0 {
            self.raise_gp(sel & !3);
            return;
        }
        let Some(d) = self.read_descriptor(sel) else {
            self.raise_gp(sel & !3);
            return;
        };
        // Available 286 TSS (1) or available 386 TSS (9)
        if d.is_segment() || !matches!(d.system_type(), 0x1 | 0x9) {
            self.raise_gp(sel & !3);
            return;
        }
        if !d.present() {
            self.raise(EXC_NP, Some(sel & !3));
            return;
        }
        // Mark busy
        let addr = self.descriptor_address(sel).wrapping_add(5);
        let a = self.lin_read8(addr);
        self.lin_write8(addr, a | 0x02);
        self.protected_mode.load_tr(sel);
        let mut cache = d.to_cache(sel);
        cache.access |= 0x02;
        self.tr_cache = cache;
    }

    /// Whether `sel` is visible at the current privilege for LAR/LSL/VERR/VERW
    fn descriptor_visible(&self, sel: u16, d: &Descriptor) -> bool {
        let cpl = self.cpl();
        let rpl = (sel & 3) as u8;
        if d.conforming() {
            return true;
        }
        d.dpl() >= cpl && d.dpl() >= rpl
    }

    /// LAR: returns the access rights word if valid
    pub(crate) fn lar(&mut self, sel: u16) -> Option<u32> {
        if !self.protected_segmentation() {
            self.raise_ud();
            return None;
        }
        if sel & !3 == 0 {
            return None;
        }
        let d = self.read_descriptor(sel)?;
        if !d.is_segment() {
            // Valid system types for LAR
            let ok = matches!(
                d.system_type(),
                0x1 | 0x2 | 0x3 | 0x4 | 0x5 | 0x9 | 0xB | 0xC
            );
            if !ok {
                return None;
            }
        }
        if !self.descriptor_visible(sel, &d) {
            return None;
        }
        // Intel calls bits 16-19 undefined. The chips leave bits 16-19 of the limit
        // there, and Windows 95 writes them back to the descriptor.
        Some(d.raw_hi & 0x00FF_FF00)
    }

    /// LSL: returns the segment limit if valid
    pub(crate) fn lsl(&mut self, sel: u16) -> Option<u32> {
        if !self.protected_segmentation() {
            self.raise_ud();
            return None;
        }
        if sel & !3 == 0 {
            return None;
        }
        let d = self.read_descriptor(sel)?;
        if !d.is_segment() && !matches!(d.system_type(), 0x1 | 0x2 | 0x3 | 0x9 | 0xB) {
            return None;
        }
        if !self.descriptor_visible(sel, &d) {
            return None;
        }
        Some(d.limit())
    }

    /// VERR / VERW
    pub(crate) fn verify_segment(&mut self, sel: u16, write: bool) -> bool {
        if !self.protected_segmentation() {
            self.raise_ud();
            return false;
        }
        if sel & !3 == 0 {
            return false;
        }
        let Some(d) = self.read_descriptor(sel) else {
            return false;
        };
        if !d.is_segment() || !self.descriptor_visible(sel, &d) {
            return false;
        }
        if write {
            d.writable()
        } else {
            d.readable()
        }
    }
}

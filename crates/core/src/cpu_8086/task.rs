//! Hardware task switching (80286 and 80386 TSS)
//!
//! A JMP or CALL to a TSS descriptor or task gate, an interrupt through a
//! task gate, and IRET with NT set switch tasks: the current register state
//! is saved into the current TSS, the new TSS's busy bit and back link are
//! updated, and every register (including CR3 and the LDT for a 386 TSS) is
//! loaded from the new TSS. CR0.TS is set after every switch.
//!
//! 386 TSS layout (type 9/B, at least 0x68 bytes): back link 00, ESP0-2/SS0-2
//! 04-18, CR3 1C, EIP 20, EFLAGS 24, EAX..EDI 28-44, ES CS SS DS FS GS 48-5C,
//! LDT 60, T bit 64. 286 TSS (type 1/3, at least 0x2C bytes): back link 00,
//! SP0-2/SS0-2 02-0C, IP 0E, FLAGS 10, AX..DI 12-20, ES CS SS DS 22-28,
//! LDT 2A.

use super::pmode::{Descriptor, EXC_GP, EXC_NP, EXC_TS, SEG_DS, SEG_ES, SEG_FS, SEG_GS, SEG_SS};
use super::{Cpu8086, Memory8086};

const FLAG_NT: u32 = 0x4000;
/// CR0.TS (bit 3 of the MSW)
const MSW_TS: u16 = 0x0008;

/// What started the task switch
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum SwitchKind {
    /// JMP far: the old task is no longer busy
    Jump,
    /// CALL far or an interrupt/exception: the new task links back
    Call,
    /// IRET with NT: return to the task in the back link
    Iret,
}

impl<M: Memory8086> Cpu8086<M> {
    /// Resolve a task gate (type 5) to its TSS and switch to it
    pub(crate) fn task_gate_switch(&mut self, gate: &Descriptor, kind: SwitchKind) {
        let sel = gate.gate_selector();
        if sel & 4 != 0 {
            self.raise_gp(sel & !3);
            return;
        }
        let Some(d) = self.read_descriptor(sel) else {
            self.raise_gp(sel & !3);
            return;
        };
        self.task_switch(sel, d, kind);
    }

    /// Switch to the task whose TSS descriptor `d` is selected by `sel`
    pub(crate) fn task_switch(&mut self, sel: u16, d: Descriptor, kind: SwitchKind) {
        let ty = d.system_type();
        if d.is_segment() || !matches!(ty, 0x1 | 0x3 | 0x9 | 0xB) || sel & 4 != 0 {
            self.raise_gp(sel & !3);
            return;
        }
        let busy = ty & 0x2 != 0;
        if kind == SwitchKind::Iret {
            if !busy {
                self.raise(EXC_TS, Some(sel & !3));
                return;
            }
        } else if busy {
            self.raise_gp(sel & !3);
            return;
        }
        if !d.present() {
            self.raise(EXC_NP, Some(sel & !3));
            return;
        }
        let new386 = ty & 0x8 != 0;
        let min_limit = if new386 { 0x67 } else { 0x2B };
        if d.limit() < min_limit {
            self.raise(EXC_TS, Some(sel & !3));
            return;
        }

        // Save the outgoing task
        let old_sel = self.protected_mode.tr;
        let old = self.tr_cache;
        let mut flags = self.flags;
        if kind == SwitchKind::Iret {
            flags &= !FLAG_NT;
        }
        let ob = old.base;
        if old.access & 0x08 != 0 {
            let regs = [
                self.ip, flags, self.ax, self.cx, self.dx, self.bx, self.sp, self.bp, self.si,
                self.di,
            ];
            for (i, v) in regs.iter().enumerate() {
                self.lin_write32(ob.wrapping_add(0x20 + 4 * i as u32), *v);
            }
            let segs = [self.es, self.cs, self.ss, self.ds, self.fs, self.gs];
            for (i, v) in segs.iter().enumerate() {
                self.lin_write16(ob.wrapping_add(0x48 + 4 * i as u32), *v);
            }
        } else {
            let regs = [
                self.ip, flags, self.ax, self.cx, self.dx, self.bx, self.sp, self.bp, self.si,
                self.di,
            ];
            for (i, v) in regs.iter().enumerate() {
                self.lin_write16(ob.wrapping_add(0x0E + 2 * i as u32), *v as u16);
            }
            let segs = [self.es, self.cs, self.ss, self.ds];
            for (i, v) in segs.iter().enumerate() {
                self.lin_write16(ob.wrapping_add(0x22 + 2 * i as u32), *v);
            }
        }
        if matches!(kind, SwitchKind::Jump | SwitchKind::Iret) && old_sel & !3 != 0 {
            self.set_tss_busy(old_sel, false);
        }

        // Read the incoming task
        let nb = d.base();
        if kind == SwitchKind::Call {
            self.lin_write16(nb, old_sel);
        }
        if kind != SwitchKind::Iret {
            self.set_tss_busy(sel, true);
        }
        let (regs, segs, ldt, cr3) = if new386 {
            let mut r = [0u32; 10];
            for (i, v) in r.iter_mut().enumerate() {
                *v = self.lin_read32(nb.wrapping_add(0x20 + 4 * i as u32));
            }
            let mut s = [0u16; 6];
            for (i, v) in s.iter_mut().enumerate() {
                *v = self.lin_read16(nb.wrapping_add(0x48 + 4 * i as u32));
            }
            let ldt = self.lin_read16(nb.wrapping_add(0x60));
            let cr3 = self.lin_read32(nb.wrapping_add(0x1C));
            (r, s, ldt, Some(cr3))
        } else {
            let mut r = [0u32; 10];
            for (i, v) in r.iter_mut().enumerate() {
                *v = self.lin_read16(nb.wrapping_add(0x0E + 2 * i as u32)) as u32;
            }
            let mut s = [0u16; 6];
            for (i, v) in s.iter_mut().take(4).enumerate() {
                *v = self.lin_read16(nb.wrapping_add(0x22 + 2 * i as u32));
            }
            let ldt = self.lin_read16(nb.wrapping_add(0x2A));
            (r, s, ldt, None)
        };
        if self.pending_fault.is_some() {
            return;
        }

        // Commit: TR, CR3, registers
        self.protected_mode.load_tr(sel);
        let mut cache = d.to_cache(sel);
        cache.access |= 0x02;
        self.tr_cache = cache;
        self.protected_mode.msw |= MSW_TS;
        if let Some(cr3) = cr3 {
            if self.paging() {
                self.load_page_directory_pointers(cr3, self.cr4);
                self.cr3 = cr3;
                self.flush_local_tlb();
            }
        }
        self.ip = regs[0];
        let mut new_flags = if new386 {
            regs[1]
        } else {
            // A 286 TSS has no VM bit: the new task never runs in V86
            (self.flags & 0xFFFD_0000) | (regs[1] & 0xFFFF)
        };
        if kind == SwitchKind::Call {
            new_flags |= FLAG_NT;
        }
        self.flags = new_flags | 0x0002;
        // The local breakpoints belong to the old task
        self.debug_regs[7] &= !0x155;
        self.ax = regs[2];
        self.cx = regs[3];
        self.dx = regs[4];
        self.bx = regs[5];
        self.sp = regs[6];
        self.bp = regs[7];
        self.si = regs[8];
        self.di = regs[9];

        // LDT, then CS (sets CPL), then the data segments
        self.task_load_ldt(ldt);
        if self.pending_fault.is_some() {
            return;
        }
        if self.in_v86_mode() {
            // The new task runs in virtual-8086 mode: no descriptor checks
            self.load_v86_segments(segs);
            self.irq_inhibit = false;
            return;
        }
        let cs = segs[1];
        let Some(cd) = (if cs & !3 == 0 {
            None
        } else {
            self.read_descriptor(cs)
        }) else {
            self.raise(EXC_TS, Some(cs & !3));
            return;
        };
        let rpl = (cs & 3) as u8;
        let ok = cd.is_code()
            && if cd.conforming() {
                cd.dpl() <= rpl
            } else {
                cd.dpl() == rpl
            };
        if !ok {
            self.raise(EXC_TS, Some(cs & !3));
            return;
        }
        if !cd.present() {
            self.raise(EXC_NP, Some(cs & !3));
            return;
        }
        self.cs = cs;
        self.seg_cache[super::pmode::SEG_CS] = cd.to_cache(cs);
        self.cache_dirty = true;
        for (idx, sel) in [
            (SEG_SS, segs[2]),
            (SEG_ES, segs[0]),
            (SEG_DS, segs[3]),
            (SEG_FS, segs[4]),
            (SEG_GS, segs[5]),
        ] {
            if !self.load_segment(idx, sel) {
                // Faults while loading the new task's segments are #TS
                if let Some(f) = self.pending_fault.as_mut() {
                    if f.vector == EXC_GP {
                        f.vector = EXC_TS;
                    }
                }
                return;
            }
        }
        self.irq_inhibit = false;
    }

    fn task_load_ldt(&mut self, sel: u16) {
        if sel & !3 == 0 {
            self.protected_mode.load_ldtr(sel);
            self.ldt_cache = Default::default();
            return;
        }
        let d = if sel & 4 != 0 {
            None
        } else {
            self.read_descriptor(sel)
        };
        match d {
            Some(d) if !d.is_segment() && d.system_type() == 0x2 && d.present() => {
                self.protected_mode.load_ldtr(sel);
                self.ldt_cache = d.to_cache(sel);
            }
            _ => self.raise(EXC_TS, Some(sel & !3)),
        }
    }

    fn set_tss_busy(&mut self, sel: u16, busy: bool) {
        let addr = self.descriptor_address(sel).wrapping_add(5);
        let a = self.lin_read8(addr);
        let a = if busy { a | 0x02 } else { a & !0x02 };
        self.lin_write8(addr, a);
    }

    pub(crate) fn lin_write32(&mut self, addr: u32, v: u32) {
        self.lin_write16(addr, v as u16);
        self.lin_write16(addr.wrapping_add(2), (v >> 16) as u16);
    }
}

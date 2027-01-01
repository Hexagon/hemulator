//! The whole state of the processor in one piece, for when something else runs the program
//! for a while: the processor of the host, in a virtual machine.

use super::pmode::IntSource;
use super::*;

/// The bits of CR0 that switch the cache off. They mean nothing here, and a processor that
/// is virtualized does not take all of their combinations.
const CR0_CACHE: u32 = 0x6000_0000;
const FLAG_RESERVED_ONE: u32 = 2;

/// What a program can see of the processor, except the FPU and SSE
#[derive(Debug, Clone, Copy, Default, PartialEq)]
pub struct CpuState {
    /// EAX, ECX, EDX, EBX, ESP, EBP, ESI, EDI
    pub regs: [u32; 8],
    pub ip: u32,
    pub flags: u32,
    /// ES, CS, SS, DS, FS, GS
    pub segments: [SegmentCache; 6],
    pub ldt: SegmentCache,
    pub task: SegmentCache,
    pub cr0: u32,
    pub cr2: u32,
    pub cr3: u32,
    pub cr4: u32,
    /// Base and limit of the tables of descriptors and interrupts
    pub gdt: (u32, u16),
    pub idt: (u32, u16),
    pub time_stamp: u64,
    /// The code segment, the stack and the address for SYSENTER
    pub sysenter: [u32; 3],
}

/// The FPU, MMX and SSE
#[derive(Debug, Clone, Copy, PartialEq)]
pub struct FpuState {
    /// As FXSAVE writes it
    pub image: [u8; 160],
    pub mxcsr: u32,
    pub xmm: [[u32; 4]; 8],
}

impl<M: Memory8086> Cpu8086<M> {
    /// Whether the program is at a place where something else can go on with it. Not in real
    /// mode, where the system answers software interrupts.
    pub fn can_leave(&self) -> bool {
        self.model.supports_pentium_instructions()
            && self.in_protected_mode()
            && !self.halted
            && !self.shutdown
            && !self.irq_inhibit
            && self.pending_fault.is_none()
            && self.debug_trap == 0
            && self.debug_regs[7] & 0xFF == 0
            // Not between the switch to protected mode and the first far jump
            && (self.in_v86_mode()
                || !self.seg_cache[SEG_CS].real_mode && !self.seg_cache[SEG_SS].real_mode)
            && !self.is_debugging()
    }

    /// What CPUID gives in EAX, EBX, ECX and EDX. 0 for functions that it does not have
    pub fn cpuid(&self, function: u32) -> [u32; 4] {
        let p6 = self.model.supports_p6_instructions();
        match function {
            _ if self.model.supports_3dnow_instructions() => Self::k6_cpuid(function),
            // Maximum supported function and vendor ID, "GenuineIntel" in EBX, EDX, ECX
            0 => [1 + p6 as u32, 0x756E_6547, 0x6C65_746E, 0x4965_6E69],
            // Processor info and feature bits
            1 if self.model.supports_sse_instructions() => {
                [p3::SIGNATURE, 0, 0, p6::FEATURES | p3::FEATURE_SSE]
            }
            1 if p6 => [p6::SIGNATURE, 0, 0, p6::FEATURES],
            1 => {
                // Family 5: model 4 is the MMX one, 2 the first with 3.3 V
                let mmx = self.model.supports_mmx_instructions();
                let signature = if mmx { 0x0543 } else { 0x052C };
                // FPU, TSC, MSR, CMPXCHG8B and MMX
                [signature, 0, 0, 0x0000_0131 | (mmx as u32) << 23]
            }
            // Caches and TLBs
            2 if p6 => [p6::CACHES.0, 0, 0, p6::CACHES.1],
            _ => [0; 4],
        }
    }

    pub fn state(&self) -> CpuState {
        let segment = |i: usize| SegmentCache {
            selector: self.seg_value(i),
            ..self.seg_cache[i]
        };
        let tables = &self.protected_mode;
        let msr = |index| self.msrs.get(&index).map_or(0, |v| *v as u32);
        CpuState {
            regs: [
                self.ax, self.cx, self.dx, self.bx, self.sp, self.bp, self.si, self.di,
            ],
            ip: self.ip,
            flags: self.flags | FLAG_RESERVED_ONE,
            segments: std::array::from_fn(segment),
            ldt: SegmentCache {
                selector: tables.ldtr,
                ..self.ldt_cache
            },
            task: SegmentCache {
                selector: tables.tr,
                ..self.tr_cache
            },
            cr0: (tables.get_cr0() as u32 | self.cr0_high | 0x10) & !CR0_CACHE,
            cr2: self.cr2,
            cr3: self.cr3,
            cr4: self.cr4,
            gdt: (tables.gdtr.base, tables.gdtr.limit),
            idt: (tables.idtr.base, tables.idtr.limit),
            time_stamp: self.tsc,
            sysenter: [msr(0x174), msr(0x175), msr(0x176)],
        }
    }

    /// Go on where something else has stopped.
    pub fn set_state(&mut self, state: &CpuState) {
        [
            self.ax, self.cx, self.dx, self.bx, self.sp, self.bp, self.si, self.di,
        ] = state.regs;
        self.ip = state.ip;
        self.flags = state.flags;
        let is_v86 = state.flags & pmode::FLAG_VM != 0;
        for (i, segment) in state.segments.iter().enumerate() {
            let selector = segment.selector;
            self.seg_cache[i] = if is_v86 {
                SegmentCache::v86(selector, i == SEG_CS)
            } else {
                SegmentCache {
                    real_mode: state.cr0 & 1 == 0,
                    ..*segment
                }
            };
            self.set_seg_value(i, selector);
        }
        self.cache_dirty = true;
        let tables = &mut self.protected_mode;
        (tables.ldtr, tables.tr) = (state.ldt.selector, state.task.selector);
        (tables.gdtr.base, tables.gdtr.limit) = state.gdt;
        (tables.idtr.base, tables.idtr.limit) = state.idt;
        tables.msw = tables.msw & 0xFFC0 | state.cr0 as u16 & 0x3F;
        self.cr0_high = self.cr0_high & CR0_CACHE | state.cr0 & 0xFFFF_0000 & !CR0_CACHE;
        (self.ldt_cache, self.tr_cache) = (state.ldt, state.task);
        (self.cr2, self.cr3, self.cr4) = (state.cr2, state.cr3, state.cr4);
        if self.paging() && !self.load_page_directory_pointers(self.cr3, self.cr4) {
            // Whoever ran the program would have stopped at them.
            self.pending_fault = None;
        }
        self.tsc = self.tsc.max(state.time_stamp);
        for (index, value) in (0x174..).zip(state.sysenter) {
            // Processors without SYSENTER do not have them.
            if value != 0 || self.msrs.contains_key(&index) {
                self.msrs.insert(index, value as u64);
            }
        }
        self.flush_tlb();
    }

    pub fn fpu_state(&self) -> FpuState {
        let mut image = [0; 160];
        self.fpu.fxsave(&mut image);
        FpuState {
            image,
            mxcsr: self.mxcsr,
            xmm: self.xmm,
        }
    }

    pub fn set_fpu_state(&mut self, state: &FpuState) {
        self.fpu.fxrstor(&state.image);
        self.mxcsr = state.mxcsr;
        self.xmm = state.xmm;
    }

    /// What ran the program has come to a HLT.
    pub fn stop_at_hlt(&mut self) {
        self.halted = true;
        self.halted_by_hlt = true;
    }

    /// What ran the program has come to a fault that the processor cannot report: it stops
    /// until a reset.
    pub fn shut_down(&mut self) {
        self.shutdown = true;
    }

    /// What ran the program has stopped with a debug exception. `reasons` are bits of DR6.
    pub fn debug_exception(&mut self, reasons: u32) {
        self.debug_regs[6] |= reasons;
        self.deliver_interrupt(1, None, IntSource::Exception);
        if self.pending_fault.is_some() {
            self.deliver_pending_fault();
        }
    }

    /// Something else has written to the memory: forget the code that was decoded.
    pub fn memory_was_written(&mut self) {
        if let Some(watch) = self.memory.code_watch() {
            watch.all_written();
        }
        self.flush_tlb();
    }
}

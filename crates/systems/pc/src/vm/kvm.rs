//! A processor from Linux KVM.
use super::{Port, Stop};
use emu_core::cpu_8086::{CpuState, FpuState, SegmentCache};
use kvm_bindings::{kvm_dtable, kvm_fpu, kvm_segment, kvm_userspace_memory_region};
use kvm_ioctls::{Cap, Kvm, VcpuExit, VcpuFd, VmFd};
use std::time::Instant;

#[repr(align(4096))]
pub struct Page {
    _bytes: [u8; 4096],
}
impl Default for Page {
    fn default() -> Self {
        Self { _bytes: [0; 4096] }
    }
}

pub fn available() -> Result<(), String> {
    let kvm = Kvm::new().map_err(|e| format!("KVM is unavailable: {e}"))?;
    if kvm.check_extension(Cap::UserMemory) {
        Ok(())
    } else {
        Err("KVM does not support user memory".into())
    }
}

pub fn thread_cycles() -> u64 {
    0
}

fn error(what: &str, e: impl std::fmt::Display) -> String {
    format!("{what}: {e}")
}

fn segment(s: &SegmentCache, v86: bool) -> kvm_segment {
    let access = if v86 {
        if s.access & 8 != 0 {
            0xFB
        } else {
            0xF3
        }
    } else {
        s.access
    };
    kvm_segment {
        base: s.base as u64,
        limit: s.limit,
        selector: s.selector,
        type_: access & 0xF,
        present: ((access >> 7) & 1),
        dpl: (access >> 5) & 3,
        db: (s.flags >> 2) & 1,
        s: ((access >> 4) & 1),
        l: 0,
        g: (s.flags >> 3) & 1,
        avl: (s.flags >> 1) & 1,
        unusable: (!s.valid) as u8,
        padding: 0,
    }
}

fn cache(s: kvm_segment) -> SegmentCache {
    let access = s.type_ | s.s << 4 | s.dpl << 5 | s.present << 7;
    SegmentCache {
        selector: s.selector,
        base: s.base as u32,
        limit: s.limit,
        access,
        flags: s.db << 2 | s.g << 3 | s.avl << 1,
        valid: s.unusable == 0,
        real_mode: false,
    }
}

fn table(t: (u32, u16)) -> kvm_dtable {
    kvm_dtable {
        base: t.0 as u64,
        limit: t.1,
        padding: [0; 3],
    }
}

pub struct Processor {
    _kvm: Kvm,
    vm: VmFd,
    vcpu: VcpuFd,
    started: Instant,
    last_run: Instant,
    slot: u32,
}

unsafe impl Send for Processor {}

impl Processor {
    pub fn new() -> Result<Self, String> {
        available()?;
        let kvm = Kvm::new().map_err(|e| error("opening KVM", e))?;
        let vm = kvm
            .create_vm()
            .map_err(|e| error("creating KVM machine", e))?;
        let vcpu = vm
            .create_vcpu(0)
            .map_err(|e| error("creating KVM processor", e))?;
        let now = Instant::now();
        Ok(Self {
            _kvm: kvm,
            vm,
            vcpu,
            started: now,
            last_run: now,
            slot: 0,
        })
    }

    pub unsafe fn claim_memory(&self, _page: *mut Page) -> Result<(), String> {
        Ok(())
    }

    pub unsafe fn map(&mut self, memory: *mut u8, address: u64, length: u64) -> Result<(), String> {
        if length == 0 {
            return Ok(());
        }
        let region = kvm_userspace_memory_region {
            slot: self.slot,
            flags: 0,
            guest_phys_addr: address,
            memory_size: length,
            userspace_addr: memory as u64,
        };
        // SAFETY: the caller keeps the allocation alive until this processor is dropped.
        unsafe { self.vm.set_user_memory_region(region) }
            .map_err(|e| error("mapping KVM memory", e))?;
        self.slot += 1;
        Ok(())
    }

    pub fn set_state(&mut self, state: &CpuState, _notify: bool) -> Result<(), String> {
        let v86 = state.flags & 0x2_0000 != 0;
        let mut s = self
            .vcpu
            .get_sregs()
            .map_err(|e| error("reading KVM segments", e))?;
        s.es = segment(&state.segments[0], v86);
        s.cs = segment(&state.segments[1], v86);
        s.ss = segment(&state.segments[2], v86);
        s.ds = segment(&state.segments[3], v86);
        s.fs = segment(&state.segments[4], v86);
        s.gs = segment(&state.segments[5], v86);
        s.ldt = segment(&state.ldt, false);
        s.tr = segment(&state.task, false);
        s.gdt = table(state.gdt);
        s.idt = table(state.idt);
        s.cr0 = state.cr0 as u64;
        s.cr2 = state.cr2 as u64;
        s.cr3 = state.cr3 as u64;
        s.cr4 = state.cr4 as u64;
        self.vcpu
            .set_sregs(&s)
            .map_err(|e| error("setting KVM segments", e))?;

        let mut r = self
            .vcpu
            .get_regs()
            .map_err(|e| error("reading KVM registers", e))?;
        [r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi] =
            state.regs.map(u64::from);
        r.rip = state.ip as u64;
        r.rflags = state.flags as u64;
        self.vcpu
            .set_regs(&r)
            .map_err(|e| error("setting KVM registers", e))?;
        Ok(())
    }

    pub fn state(&self, state: &mut CpuState) -> Result<(), String> {
        let r = self
            .vcpu
            .get_regs()
            .map_err(|e| error("reading KVM registers", e))?;
        state.regs = [r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi].map(|v| v as u32);
        state.ip = r.rip as u32;
        state.flags = r.rflags as u32;
        let s = self
            .vcpu
            .get_sregs()
            .map_err(|e| error("reading KVM segments", e))?;
        state.segments = [s.es, s.cs, s.ss, s.ds, s.fs, s.gs].map(cache);
        state.ldt = cache(s.ldt);
        state.task = cache(s.tr);
        state.cr0 = s.cr0 as u32;
        state.cr2 = s.cr2 as u32;
        state.cr3 = s.cr3 as u32;
        state.cr4 = s.cr4 as u32;
        state.gdt = (s.gdt.base as u32, s.gdt.limit);
        state.idt = (s.idt.base as u32, s.idt.limit);
        Ok(())
    }

    pub fn set_fpu_state(&self, state: &FpuState) -> Result<(), String> {
        let mut f = kvm_fpu::default();
        for (i, xmm) in state.xmm.iter().enumerate() {
            for (n, part) in xmm.iter().enumerate() {
                f.xmm[i][n * 4..n * 4 + 4].copy_from_slice(&part.to_le_bytes());
            }
        }
        f.mxcsr = state.mxcsr;
        self.vcpu
            .set_fpu(&f)
            .map_err(|e| error("setting KVM FPU", e))
    }

    pub fn fpu_state(&self) -> Result<FpuState, String> {
        let f = self
            .vcpu
            .get_fpu()
            .map_err(|e| error("reading KVM FPU", e))?;
        let mut state = FpuState {
            image: [0; 160],
            mxcsr: f.mxcsr,
            xmm: [[0; 4]; 8],
        };
        for (i, xmm) in state.xmm.iter_mut().enumerate() {
            for (n, part) in xmm.iter_mut().enumerate() {
                *part = u32::from_le_bytes(f.xmm[i][n * 4..n * 4 + 4].try_into().unwrap());
            }
        }
        Ok(state)
    }

    pub fn set_memory_types(&self, _types: &[u64; 29]) -> Result<(), String> {
        Ok(())
    }
    pub fn memory_types(&self) -> Result<[u64; 29], String> {
        Ok([0; 29])
    }
    pub fn notify(&self) -> Result<(), String> {
        Ok(())
    }

    pub fn after_port(&mut self, ip: u32, value: Option<u32>) -> Result<(), String> {
        let mut r = self
            .vcpu
            .get_regs()
            .map_err(|e| error("reading KVM registers", e))?;
        r.rip = ip as u64;
        if let Some(value) = value {
            r.rax = value as u64;
        }
        self.vcpu
            .set_regs(&r)
            .map_err(|e| error("continuing KVM after port", e))
    }

    pub fn run_time_since_last(&mut self) -> u64 {
        let now = Instant::now();
        let elapsed = now.duration_since(self.last_run).as_nanos() / 100;
        self.last_run = now;
        elapsed as u64
    }

    pub fn run(&mut self) -> Result<Stop, String> {
        let exit = self.vcpu.run().map_err(|e| error("running KVM", e))?;
        match exit {
            VcpuExit::IoIn(port, data) => {
                let r = self
                    .vcpu
                    .get_regs()
                    .map_err(|e| error("reading KVM registers", e))?;
                Ok(Stop::Port(Port {
                    number: port,
                    size: data.len() as u8,
                    is_write: false,
                    eax: r.rax as u32,
                    ip: r.rip as u32,
                    length: 0,
                    can_interrupt: r.rflags & 0x200 != 0,
                }))
            }
            VcpuExit::IoOut(port, data) => {
                let r = self
                    .vcpu
                    .get_regs()
                    .map_err(|e| error("reading KVM registers", e))?;
                let eax = data
                    .iter()
                    .enumerate()
                    .fold(0, |v, (i, b)| v | (*b as u32) << (i * 8));
                Ok(Stop::Port(Port {
                    number: port,
                    size: data.len() as u8,
                    is_write: true,
                    eax,
                    ip: r.rip as u32,
                    length: 0,
                    can_interrupt: r.rflags & 0x200 != 0,
                }))
            }
            VcpuExit::MmioRead(..) | VcpuExit::MmioWrite(..) => Ok(Stop::Memory),
            VcpuExit::Hlt => Ok(Stop::Halt),
            VcpuExit::Shutdown => Ok(Stop::Shutdown),
            VcpuExit::Debug(..) => Ok(Stop::Debug(0)),
            VcpuExit::Intr | VcpuExit::IrqWindowOpen => Ok(Stop::CanInterrupt),
            other => Err(format!("KVM stopped with {other:?}")),
        }
    }
}

//! A processor from KVM, the part of Linux that runs virtual machines.
//!
//! KVM executes an instruction that uses a port or the memory of a device itself, and asks
//! for the data. It finishes the instruction when it runs the next time, so the emulator can
//! have the state only after [`Processor::finish_access`]. The ROMs are not in its memory:
//! the emulator executes the code there, with the calls into the built-in BIOS.
//!
//! Reference: "The Definitive KVM API Documentation", docs.kernel.org.

use super::timer::Timer;
use super::{host_mhz, now, Access, Port, Stop};
use emu_core::cpu_8086::{CpuState, FpuState, SegmentCache, MEMORY_TYPE_REGISTERS};
use kvm_bindings::*;
use kvm_ioctls::{
    Kvm, MsrFilterDefaultAction, MsrFilterRange, MsrFilterRangeFlags, VcpuExit, VcpuFd, VmFd,
};
use std::io::ErrorKind;
use std::os::fd::AsRawFd;
use std::sync::atomic::{AtomicI32, AtomicU8, Ordering};
use std::sync::{Arc, OnceLock};

/// KVM has begun with the instruction: it has to end there too.
pub const CAN_REFUSE_PORTS: bool = false;

/// Registers of the time stamp counter and SYSENTER
const TIME_STAMP: u32 = 0x10;
const SYSENTER: [u32; 3] = [0x174, 0x175, 0x176];
/// Number of model-specific registers that the filter knows, from 0. All others are for the
/// emulator.
const FILTERED: usize = 0x300;
/// The ioctl KVM_SET_DEVICE_ATTR, which kvm-ioctls does not have for a processor
const SET_DEVICE_ATTRIBUTE: libc::c_ulong = 0x4018_AEE1;
/// Offsets in the area of XSAVE: the XMM registers, and which parts there are
const XMM: usize = 160;
const PARTS: usize = 512;

/// Clock cycles that this thread has had a processor of the host
pub fn thread_cycles() -> u64 {
    let mut time = libc::timespec {
        tv_sec: 0,
        tv_nsec: 0,
    };
    // SAFETY: as documented
    unsafe { libc::clock_gettime(libc::CLOCK_THREAD_CPUTIME_ID, &mut time) };
    let us = time.tv_sec as f64 * 1e6 + time.tv_nsec as f64 / 1e3;
    (us * host_mhz()) as u64
}

fn open() -> Result<Kvm, String> {
    Kvm::new().map_err(|error| {
        let advice = match std::io::Error::from(error).kind() {
            ErrorKind::PermissionDenied => {
                "Your user may not use /dev/kvm. Run \"sudo usermod -aG kvm $USER\" in a \
                 terminal, log out and log in again."
            }
            _ => {
                "Turn on virtualization (Intel VT-x or AMD-V) in the BIOS of your computer, \
                 and load the module of Linux: \"sudo modprobe kvm_intel\" or \
                 \"sudo modprobe kvm_amd\"."
            }
        };
        format!("KVM is unavailable ({error}). {advice}")
    })
}

/// Whether Linux has what is needed, and what the user can do if not
pub fn available() -> Result<(), String> {
    open().map(|_| ())
}

fn failed(what: &str) -> impl Fn(kvm_ioctls::Error) -> String + '_ {
    move |error| format!("{what}: {error}")
}

/// The signal that takes a thread out of KVM. It does nothing else.
fn signal() -> Result<i32, String> {
    extern "C" fn nothing(_: i32) {}
    static SIGNAL: OnceLock<Option<i32>> = OnceLock::new();
    let signal = SIGNAL.get_or_init(|| {
        (libc::SIGRTMIN()..=libc::SIGRTMAX()).rev().find(|signal| {
            // SAFETY: all zeros is a valid value, and the functions are used as documented.
            // The handler does nothing, so it can come at any place.
            unsafe {
                let mut action: libc::sigaction = std::mem::zeroed();
                let is_free = libc::sigaction(*signal, std::ptr::null(), &mut action) == 0
                    && action.sa_sigaction == libc::SIG_DFL;
                action.sa_sigaction = nothing as extern "C" fn(i32) as usize;
                action.sa_flags = libc::SA_RESTART;
                is_free && libc::sigaction(*signal, &action, std::ptr::null_mut()) == 0
            }
        })
    });
    signal.ok_or_else(|| "no signal is free".into())
}

/// An access to a port by an instruction that may have several, such as REP INSW
#[derive(Debug, Clone, Copy)]
struct PortAccess {
    number: u16,
    size: usize,
    is_write: bool,
    /// Where the data is, from the start of [`kvm_run`]
    at: usize,
    left: u32,
}

pub struct Processor {
    /// Ends before the processor does, whose flag it sets
    timer: Option<Timer>,
    vcpu: VcpuFd,
    machine: VmFd,
    /// The thread that runs the program
    thread: Arc<AtomicI32>,
    slots: u32,
    /// What the registers that the emulator does not have were at the start
    first: kvm_sregs,
    sysenter: Msrs,
    /// KVM has not finished the last instruction.
    is_unfinished: bool,
    ports: Option<PortAccess>,
    /// A reason to stop that came up when an instruction was finished
    next: Option<Stop>,
}

impl Processor {
    /// A machine with one processor and no memory
    pub fn new() -> Result<Self, String> {
        let machine = open()?.create_vm().map_err(|error| match error.errno() {
            libc::EBUSY => "Another program, such as VirtualBox, has the virtualization of your \
                            processor. Close its machines, and then choose the virtual CPU again."
                .into(),
            _ => format!("new machine: {error}"),
        })?;
        // Older processors from Intel need memory for real mode. This is right below the
        // BIOS, where no PC has anything. Others do not have this.
        let _ = machine.set_identity_map_address(0xFFFB_C000);
        let _ = machine.set_tss_address(0xFFFB_D000);
        for (cap, value) in [
            // The emulator answers model-specific registers, and executes what KVM cannot.
            (KVM_CAP_X86_USER_SPACE_MSR, KVM_MSR_EXIT_REASON_FILTER),
            (KVM_CAP_EXIT_ON_EMULATION_FAILURE, 1),
        ] {
            let mut enable = kvm_enable_cap {
                cap,
                ..Default::default()
            };
            enable.args[0] = value as u64;
            machine.enable_cap(&enable).map_err(|_| too_old())?;
        }
        let mut own = [0u8; FILTERED / 8];
        for register in [TIME_STAMP]
            .into_iter()
            .chain(SYSENTER)
            .chain(MEMORY_TYPE_REGISTERS)
        {
            own[register as usize / 8] |= 1 << (register % 8);
        }
        let range = MsrFilterRange {
            flags: MsrFilterRangeFlags::READ | MsrFilterRangeFlags::WRITE,
            base: 0,
            msr_count: FILTERED as u32,
            bitmap: &own,
        };
        machine
            .set_msr_filter(MsrFilterDefaultAction::DENY, &[range])
            .map_err(|_| too_old())?;
        let mut vcpu = machine.create_vcpu(0).map_err(failed("processor"))?;
        // KVM comes back at once when this is set. So it does not matter whether the signal
        // comes before the program starts.
        let flag = &raw mut vcpu.get_kvm_run().immediate_exit as usize;
        let thread = Arc::new(AtomicI32::new(0));
        let (signal, runner) = (signal()?, thread.clone());
        let stop = move || {
            // SAFETY: the flag is there until the processor is dropped, and the thread of the
            // timer has ended then. The signal does nothing but end system calls, and nothing
            // at all when the thread is gone.
            unsafe {
                AtomicU8::from_ptr(flag as *mut u8).store(1, Ordering::SeqCst);
                let thread = runner.load(Ordering::SeqCst);
                libc::syscall(libc::SYS_tgkill, libc::getpid(), thread, signal);
            }
        };
        Ok(Self {
            timer: Some(Timer::new(stop).map_err(|e| e.to_string())?),
            first: vcpu.get_sregs().map_err(failed("registers"))?,
            vcpu,
            machine,
            thread,
            slots: 0,
            sysenter: registers(&SYSENTER.map(|register| (register, 0)))?,
            is_unfinished: false,
            ports: None,
            next: None,
        })
    }

    /// Linux has room for more than one machine.
    pub fn claim_memory(&mut self) -> Result<(), String> {
        Ok(())
    }

    /// Let the program use memory of the host at an address.
    ///
    /// # Safety
    /// The memory must be there until the processor is dropped, or never used by the program
    /// after it is gone. Nothing may borrow it during [`Self::run`].
    pub unsafe fn map(&mut self, memory: *mut u8, address: u64, length: u64) -> Result<(), String> {
        if length == 0 {
            return Ok(());
        }
        let region = kvm_userspace_memory_region {
            slot: self.slots,
            flags: 0,
            guest_phys_addr: address,
            memory_size: length,
            userspace_addr: memory as u64,
        };
        self.slots += 1;
        let result = self.machine.set_user_memory_region(region);
        result.map_err(failed("memory"))
    }

    /// What CPUID gives for the functions from 0. KVM takes it once, before the first run.
    pub fn set_cpuid(&self, answers: &[[u32; 4]]) -> Result<(), String> {
        // There are no extended functions.
        let none = (0x8000_0000, [0; 4]);
        let entries: Vec<_> = (0..)
            .zip(answers.iter().copied())
            .chain([none])
            .map(|(function, [eax, ebx, ecx, edx])| kvm_cpuid_entry2 {
                function,
                eax,
                ebx,
                ecx,
                edx,
                ..Default::default()
            })
            .collect();
        let entries = CpuId::from_entries(&entries).map_err(|_| "CPUID: too long")?;
        let result = self.vcpu.set_cpuid2(&entries);
        result.map_err(failed("CPUID"))
    }

    /// `notify`: stop when the program can take an interrupt.
    pub fn set_state(&mut self, state: &CpuState, notify: bool) -> Result<(), String> {
        let wrong = failed("registers");
        let [rax, rcx, rdx, rbx, rsp, rbp, rsi, rdi] = state.regs.map(u64::from);
        let regs = kvm_regs {
            rax,
            rbx,
            rcx,
            rdx,
            rsi,
            rdi,
            rsp,
            rbp,
            rip: state.ip as u64,
            rflags: state.flags as u64,
            ..Default::default()
        };
        self.vcpu.set_regs(&regs).map_err(&wrong)?;

        let is_v86 = state.flags & 0x2_0000 != 0;
        let [es, cs, ss, ds, fs, gs] = state.segments.map(|s| segment(&s, is_v86));
        let table = |(base, limit): (u32, u16)| kvm_dtable {
            base: base as u64,
            limit,
            ..Default::default()
        };
        // All that a processor of this time has
        const CR0_BITS: u32 = 0xE005_003F;
        const PAGING: u64 = 1 << 31;
        const APIC_ON: u64 = 1 << 11;
        let mut system = kvm_sregs {
            es,
            cs,
            ss,
            ds,
            fs,
            gs,
            ldt: segment(&state.ldt, false),
            tr: task(&state.task),
            idt: table(state.idt),
            gdt: table(state.gdt),
            cr0: (state.cr0 & CR0_BITS) as u64,
            cr2: state.cr2 as u64,
            cr3: state.cr3 as u64,
            cr4: state.cr4 as u64,
            efer: 0,
            interrupt_bitmap: [0; 4],
            // KVM adds the local APIC to the answers of CPUID while it is on.
            apic_base: self.first.apic_base & !APIC_ON,
            ..self.first
        };
        if system.cr0 & PAGING != 0 {
            // The emulator may have executed an INVLPG. KVM forgets the old pages only when
            // it sees a change.
            system.cr0 &= !PAGING;
            self.vcpu.set_sregs(&system).map_err(&wrong)?;
            system.cr0 |= PAGING;
        }
        self.vcpu.set_sregs(&system).map_err(&wrong)?;

        let sysenter = registers(&std::array::from_fn::<_, 3, _>(|i| {
            (SYSENTER[i], state.sysenter[i] as u64)
        }))?;
        if sysenter.as_slice() != self.sysenter.as_slice() {
            self.set_registers(&sysenter)?;
            self.sysenter = sysenter;
        }
        // KVM takes a new time of less than a second away for an attempt to say the same
        // again, and ignores it. So it gets the difference to the time of the host.
        let offset = state.time_stamp.wrapping_sub(now());
        let time = kvm_device_attr {
            group: KVM_VCPU_TSC_CTRL,
            attr: KVM_VCPU_TSC_OFFSET as u64,
            addr: &raw const offset as u64,
            flags: 0,
        };
        // SAFETY: as documented. `time` leads to the offset, which is there until the end.
        if unsafe { libc::ioctl(self.vcpu.as_raw_fd(), SET_DEVICE_ATTRIBUTE, &time) } != 0 {
            return Err(too_old());
        }

        // The emulator may have executed what came after an STI, and no exception waits.
        let events = kvm_vcpu_events {
            flags: KVM_VCPUEVENT_VALID_SHADOW,
            ..Default::default()
        };
        self.vcpu.set_vcpu_events(&events).map_err(&wrong)?;
        self.vcpu.get_kvm_run().request_interrupt_window = notify as u8;
        Ok(())
    }

    /// The registers into `state`, but for the time stamp
    pub fn state(&mut self, state: &mut CpuState) -> Result<(), String> {
        let wrong = failed("registers");
        let r = self.vcpu.get_regs().map_err(&wrong)?;
        state.regs =
            [r.rax, r.rcx, r.rdx, r.rbx, r.rsp, r.rbp, r.rsi, r.rdi].map(|value| value as u32);
        (state.ip, state.flags) = (r.rip as u32, r.rflags as u32);
        let s = self.vcpu.get_sregs().map_err(&wrong)?;
        state.segments = [s.es, s.cs, s.ss, s.ds, s.fs, s.gs].map(|s| segment_cache(&s));
        state.ldt = segment_cache(&s.ldt);
        if state.task.valid || s.tr.selector != 0 {
            state.task = segment_cache(&s.tr);
        }
        let table = |table: kvm_dtable| (table.base as u32, table.limit);
        (state.idt, state.gdt) = (table(s.idt), table(s.gdt));
        [state.cr0, state.cr2, state.cr3, state.cr4] =
            [s.cr0, s.cr2, s.cr3, s.cr4].map(|value| value as u32);
        // Programs write those of SYSENTER without a stop.
        get_registers(&self.vcpu, &mut self.sysenter)?;
        for (to, from) in state.sysenter.iter_mut().zip(self.sysenter.as_slice()) {
            *to = from.data as u32;
        }
        Ok(())
    }

    pub fn set_fpu_state(&self, state: &FpuState) -> Result<(), String> {
        let mut area = kvm_xsave::default();
        let mut put = |at: usize, value: u32| area.region[at / 4] = value;
        for (i, bytes) in state.image.as_chunks().0.iter().enumerate() {
            put(4 * i, u32::from_le_bytes(*bytes));
        }
        put(24, state.mxcsr);
        put(28, 0);
        for (i, value) in state.xmm.iter().flatten().enumerate() {
            put(XMM + 4 * i, *value);
        }
        // The FPU and SSE
        put(PARTS, 3);
        // SAFETY: the area is as large as KVM wants it, as no larger parts were turned on.
        unsafe { self.vcpu.set_xsave(&area) }.map_err(failed("FPU"))
    }

    pub fn fpu_state(&self) -> Result<FpuState, String> {
        let area = self.vcpu.get_xsave().map_err(failed("FPU"))?.region;
        let mut state = FpuState {
            image: [0; 160],
            mxcsr: area[24 / 4],
            xmm: std::array::from_fn(|i| std::array::from_fn(|n| area[XMM / 4 + 4 * i + n])),
        };
        for (i, bytes) in state.image.as_chunks_mut().0.iter_mut().enumerate() {
            if !(24..32).contains(&(4 * i)) {
                *bytes = area[i].to_le_bytes();
            }
        }
        Ok(state)
    }

    fn set_registers(&self, registers: &Msrs) -> Result<(), String> {
        let set = self.vcpu.set_msrs(registers).map_err(failed("registers"))?;
        // It stops at the first one that it refuses.
        match registers.as_slice().get(set) {
            Some(refused) => Err(format!("register {:X}h was refused", refused.index)),
            None => Ok(()),
        }
    }

    pub fn set_memory_types(&self, types: &[u64; 29]) -> Result<(), String> {
        let all: Vec<_> = MEMORY_TYPE_REGISTERS.into_iter().zip(*types).collect();
        self.set_registers(&registers(&all)?)
    }

    pub fn memory_types(&self) -> Result<[u64; 29], String> {
        let mut all = registers(&MEMORY_TYPE_REGISTERS.map(|register| (register, 0)))?;
        get_registers(&self.vcpu, &mut all)?;
        Ok(std::array::from_fn(|i| all.as_slice()[i].data))
    }

    /// Stop when the program can take an interrupt.
    pub fn notify(&mut self) -> Result<(), String> {
        self.vcpu.get_kvm_run().request_interrupt_window = 1;
        Ok(())
    }

    /// Go on after an access to a port. `value` is the new EAX. KVM knows itself where the
    /// next instruction is.
    pub fn after_port(&mut self, _ip: u32, value: Option<u32>) -> Result<(), String> {
        let ports = self.ports.as_mut().ok_or("no port was used")?;
        let (at, size) = (ports.at, ports.size);
        ports.at += size;
        ports.left -= 1;
        if let Some(value) = value {
            let run: *mut kvm_run = self.vcpu.get_kvm_run();
            // SAFETY: KVM has room for the data there, in the memory that begins with `run`.
            let data = unsafe { std::slice::from_raw_parts_mut(run.cast::<u8>().add(at), size) };
            data.copy_from_slice(&value.to_le_bytes()[..size]);
        }
        Ok(())
    }

    /// The next access to a port of the same instruction
    fn next_port(&mut self) -> Option<Stop> {
        let ports = self.ports.filter(|ports| ports.left > 0)?;
        let run: *mut kvm_run = self.vcpu.get_kvm_run();
        let mut eax = [0; 4];
        if ports.is_write {
            // SAFETY: KVM has put the data there, in the memory that begins with `run`.
            let data =
                unsafe { std::slice::from_raw_parts(run.cast::<u8>().add(ports.at), ports.size) };
            eax[..ports.size].copy_from_slice(data);
        }
        Some(Stop::Port(Port {
            number: ports.number,
            size: ports.size as u8,
            is_write: ports.is_write,
            eax: u32::from_le_bytes(eax),
            ip: 0,
            length: 0,
            can_interrupt: self.vcpu.get_kvm_run().ready_for_interrupt_injection != 0,
        }))
    }

    /// Go on after an access to memory. `data` is what was read.
    pub fn after_access(&mut self, data: [u8; 8]) {
        self.vcpu.get_kvm_run().__bindgen_anon_1.mmio.data = data;
    }

    /// Let KVM finish the instruction whose access was answered, so that the emulator can
    /// take the state. Returns false if the program has to run first, because the
    /// instruction has another access or an exception.
    pub fn finish_access(&mut self) -> Result<bool, String> {
        if self.ports.is_some_and(|ports| ports.left > 0) {
            return Ok(false);
        }
        if self.is_unfinished {
            self.vcpu.set_kvm_immediate_exit(1);
            let stop = self.run_once()?;
            if !matches!(stop, Stop::Timer) {
                self.next = Some(stop);
                return Ok(false);
            }
        }
        self.can_leave()
    }

    /// Whether nothing is on its way to the program that the emulator would not know of: an
    /// exception, or the instruction after an STI or a load of SS
    fn can_leave(&self) -> Result<bool, String> {
        let events = self.vcpu.get_vcpu_events().map_err(failed("events"))?;
        let (exception, interrupt) = (events.exception, events.interrupt);
        Ok([
            exception.injected,
            exception.pending,
            interrupt.injected,
            interrupt.shadow,
            events.nmi.injected,
        ] == [0; 5])
    }

    /// Not known: [`thread_cycles`] has the time of the program in it.
    pub fn run_time_since_last(&mut self) -> u64 {
        0
    }

    /// Run the program until something has to be done for it.
    pub fn run(&mut self) -> Result<Stop, String> {
        if let Some(stop) = self.next_port().or_else(|| self.next.take()) {
            return Ok(stop);
        }
        // SAFETY: as documented
        self.thread
            .store(unsafe { libc::gettid() }, Ordering::SeqCst);
        self.run_timer(true);
        let result = loop {
            self.vcpu.set_kvm_immediate_exit(0);
            match self.run_once() {
                Ok(stop @ (Stop::Timer | Stop::CanInterrupt)) => match self.can_leave() {
                    Ok(true) => break Ok(stop),
                    Ok(false) => {}
                    Err(error) => break Err(error),
                },
                other => break other,
            }
        };
        self.run_timer(false);
        result
    }

    fn run_timer(&self, is_running: bool) {
        if let Some(timer) = &self.timer {
            timer.run(is_running);
        }
    }

    fn run_once(&mut self) -> Result<Stop, String> {
        self.is_unfinished = false;
        self.ports = None;
        let stop = match self.vcpu.run() {
            Ok(VcpuExit::IoIn(..) | VcpuExit::IoOut(..)) => {
                // SAFETY: KVM has filled in this part for these two.
                let io = unsafe { self.vcpu.get_kvm_run().__bindgen_anon_1.io };
                self.ports = Some(PortAccess {
                    number: io.port,
                    size: io.size as usize,
                    is_write: io.direction as u32 == KVM_EXIT_IO_OUT,
                    at: io.data_offset as usize,
                    left: io.count,
                });
                self.is_unfinished = true;
                return self.next_port().ok_or("no data for a port".into());
            }
            Ok(VcpuExit::MmioRead(address, data)) => Stop::Access(Access {
                address: address as u32,
                size: data.len(),
                data: None,
            }),
            Ok(VcpuExit::MmioWrite(address, data)) => {
                let mut all = [0; 8];
                all[..data.len()].copy_from_slice(data);
                Stop::Access(Access {
                    address: address as u32,
                    size: data.len(),
                    data: Some(all),
                })
            }
            Ok(VcpuExit::X86Rdmsr(_) | VcpuExit::X86Wrmsr(_)) => {
                self.take_back_instruction()?;
                return Ok(Stop::Instruction);
            }
            Ok(VcpuExit::Hlt) => return Ok(Stop::Halt),
            Ok(VcpuExit::IrqWindowOpen) => return Ok(Stop::CanInterrupt),
            Ok(VcpuExit::Shutdown) => return Ok(Stop::Shutdown),
            Ok(VcpuExit::Intr) => return Ok(Stop::Timer),
            Ok(VcpuExit::InternalError) => {
                // SAFETY: KVM has filled in this part.
                let reason = unsafe { self.vcpu.get_kvm_run().__bindgen_anon_1.internal.suberror };
                // Code in a ROM, or an access to a device that KVM does not know, such as
                // one of the FPU
                return match reason {
                    KVM_INTERNAL_ERROR_EMULATION => Ok(Stop::Memory),
                    _ => Err(format!("the processor stopped with error {reason}")),
                };
            }
            Ok(other) => return Err(format!("the processor stopped with {other:?}")),
            Err(error) if matches!(error.errno(), libc::EINTR | libc::EAGAIN) => {
                return Ok(Stop::Timer);
            }
            Err(error) => return Err(format!("run: {error}")),
        };
        self.is_unfinished = true;
        Ok(stop)
    }

    /// The emulator executes the instruction for a model-specific register. KVM has begun
    /// with it: it finishes it with any value, and then the registers are as before.
    fn take_back_instruction(&mut self) -> Result<(), String> {
        let wrong = failed("registers");
        let regs = self.vcpu.get_regs().map_err(&wrong)?;
        self.vcpu.set_kvm_immediate_exit(1);
        match self.vcpu.run() {
            Err(error) if error.errno() == libc::EINTR => {}
            other => return Err(format!("the processor went on with {other:?}")),
        }
        self.vcpu.set_regs(&regs).map_err(&wrong)
    }
}

fn too_old() -> String {
    "The virtual CPU needs Linux 5.16 or later.".into()
}

fn registers(all: &[(u32, u64)]) -> Result<Msrs, String> {
    let entries: Vec<_> = all
        .iter()
        .map(|(index, data)| kvm_msr_entry {
            index: *index,
            data: *data,
            ..Default::default()
        })
        .collect();
    Msrs::from_entries(&entries).map_err(|e| format!("registers: {e:?}"))
}

fn get_registers(vcpu: &VcpuFd, registers: &mut Msrs) -> Result<(), String> {
    let got = vcpu.get_msrs(registers).map_err(failed("registers"))?;
    match registers.as_slice().get(got) {
        Some(unknown) => Err(format!("there is no register {:X}h", unknown.index)),
        None => Ok(()),
    }
}

fn segment(s: &SegmentCache, is_v86: bool) -> kvm_segment {
    let (base, limit, access, flags) = match s {
        // The processor does not start with anything else.
        s if is_v86 => ((s.selector as u32) << 4, 0xFFFF, 0xF3, 0),
        s if !s.valid => (s.base, s.limit, 0, 0),
        // It has been used. Without this bit the processor does not start.
        s => (s.base, s.limit, s.access | (s.access >> 4 & 1), s.flags),
    };
    kvm_segment {
        base: base as u64,
        limit,
        selector: s.selector,
        type_: access & 15,
        s: access >> 4 & 1,
        dpl: access >> 5 & 3,
        present: access >> 7,
        avl: flags & 1,
        l: 0,
        db: flags >> 2 & 1,
        g: flags >> 3 & 1,
        unusable: (access & 0x80 == 0) as u8,
        padding: 0,
    }
}

/// The task state segment. There is always one in use, also when the program has not loaded
/// it.
fn task(s: &SegmentCache) -> kvm_segment {
    const IN_USE: u8 = 2;
    let none = SegmentCache {
        selector: 0,
        base: 0,
        limit: 0x67,
        access: 0x8B,
        flags: 0,
        valid: true,
        real_mode: false,
    };
    let mut task = segment(if s.valid { s } else { &none }, false);
    task.type_ |= IN_USE;
    task
}

fn segment_cache(s: &kvm_segment) -> SegmentCache {
    let is_valid = s.present != 0 && s.unusable == 0;
    let access = s.type_ | s.s << 4 | s.dpl << 5 | 0x80;
    SegmentCache {
        selector: s.selector,
        base: s.base as u32,
        limit: s.limit,
        access: if is_valid { access } else { 0 },
        flags: s.avl | s.db << 2 | s.g << 3,
        valid: is_valid,
        real_mode: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn segments_there_and_back() {
        let code = SegmentCache {
            selector: 0x1B,
            base: 0x1_2340,
            limit: 0xF_FFFF,
            access: 0xFA,
            flags: 5,
            valid: true,
            real_mode: false,
        };
        let seen = segment_cache(&segment(&code, false));
        assert_eq!(
            seen,
            SegmentCache {
                access: 0xFB,
                ..code
            }
        );
        let none = SegmentCache {
            valid: false,
            ..code
        };
        assert!(!segment_cache(&segment(&none, false)).valid);
        assert_eq!(task(&none).limit, 0x67);
    }

    /// The processor refuses segments in virtual 8086 mode that are not exactly like this.
    #[test]
    fn segments_of_virtual_8086_mode() {
        let left_over = SegmentCache {
            selector: 0x881E,
            base: 0,
            limit: 0xF_FFFF,
            access: 0x9B,
            flags: 4,
            valid: false,
            real_mode: true,
        };
        let seen = segment_cache(&segment(&left_over, true));
        assert_eq!((seen.selector, seen.base), (0x881E, 0x8_81E0));
        assert_eq!((seen.limit, seen.access, seen.flags), (0xFFFF, 0xF3, 0));
    }
}

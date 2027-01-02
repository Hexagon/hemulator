//! Machines from KVM, the part of Linux that runs virtual machines.
//!
//! Each processor has its local APIC in the kernel. The I/O APIC and the devices are ours, so
//! interrupts reach KVM as messages.
//!
//! Reference: "The Definitive KVM API Documentation", docs.kernel.org.

use crate::memory::Memory;
use crate::{cpuid, Devices, Message, Stop, LINES, MAX_PROCESSORS};
use kvm_bindings::*;
use kvm_ioctls::{Cap, Kvm, VcpuExit, VcpuFd, VmFd};
use std::io::ErrorKind;
use std::sync::atomic::{AtomicU8, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, OnceLock, PoisonError};

fn failed(what: &str) -> impl Fn(kvm_ioctls::Error) -> String + '_ {
    move |error| format!("{what}: {error}")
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

/// The memory of this computer in bytes, if that is known
pub fn installed_memory() -> Option<u64> {
    let text = std::fs::read_to_string("/proc/meminfo").ok()?;
    let total = text
        .lines()
        .find_map(|line| line.strip_prefix("MemTotal:"))?;
    let kilobytes: u64 = total.split_whitespace().next()?.parse().ok()?;
    Some(kilobytes * 1024)
}

/// Whether this computer can run machines, and what the user can do if not
pub fn available() -> Result<(), String> {
    open().map(|_| ())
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

/// Where the functions of CPUID about the hypervisor begin
const HYPERVISOR: u32 = 0x4000_0000;

/// Say that this is Hyper-V, and where KVM itself is. Windows knows only Hyper-V. Without it,
/// it asks for the time at a port all the time, and has a clock that interrupts often. Linux
/// finds both, and uses KVM.
///
/// Reference: "Hypervisor Top Level Functional Specification", learn.microsoft.com.
fn add_hyper_v(all: &mut Vec<kvm_cpuid_entry2>) {
    const KVM: u32 = 0x100;
    for entry in all.iter_mut() {
        if entry.function & !0xFF == HYPERVISOR {
            if entry.function == HYPERVISOR {
                // The last function
                entry.eax = HYPERVISOR + KVM + 1;
            }
            entry.function += KVM;
        }
    }
    let features = {
        const COUNTER: u32 = 1 << 1;
        const MESSAGES: u32 = 1 << 2;
        const TIMERS: u32 = 1 << 3;
        const HYPERCALLS: u32 = 1 << 5;
        const PROCESSOR_NUMBER: u32 = 1 << 6;
        const CLOCK_PAGE: u32 = 1 << 9;
        const SPEEDS: u32 = 1 << 11;
        COUNTER | MESSAGES | TIMERS | HYPERCALLS | PROCESSOR_NUMBER | CLOCK_PAGE | SPEEDS
    };
    const HAS_SPEEDS: u32 = 1 << 8;
    // Do not expect interrupts to be on time, and say when they are done.
    const ADVICE: u32 = 1 << 5 | 1 << 9;
    let name = |text: &[u8; 4]| u32::from_le_bytes(*text);
    let functions = [
        [HYPERVISOR + 5, name(b"Micr"), name(b"osof"), name(b"t Hv")],
        [name(b"Hv#1"), 0, 0, 0],
        // The version of Windows 10 and Windows Server 2016
        [14393, 10 << 16, 0, 0],
        [features, 0, 0, HAS_SPEEDS],
        // No limit for how long to wait for a lock
        [ADVICE, u32::MAX, 0, 0],
        [MAX_PROCESSORS, MAX_PROCESSORS, 0, 0],
    ];
    all.extend((HYPERVISOR..).zip(functions).map(|(function, answer)| {
        let [eax, ebx, ecx, edx] = answer;
        kvm_cpuid_entry2 {
            function,
            eax,
            ebx,
            ecx,
            edx,
            ..Default::default()
        }
    }));
}

/// What CPUID gives for processor `id` of `cores`
fn answers(
    host: &[kvm_cpuid_entry2],
    id: u32,
    cores: u32,
    deadline: bool,
    hyper_v: bool,
) -> Vec<kvm_cpuid_entry2> {
    const DEADLINE: u32 = 1 << 24;
    let mut all: Vec<_> = (host.iter().copied())
        .filter(|entry| !matches!(entry.function, 0xB | 0x1F))
        .collect();
    if host
        .iter()
        .any(|entry| entry.function == 0 && entry.eax >= 0xB)
    {
        all.extend((0..3).map(|index| kvm_cpuid_entry2 {
            function: 0xB,
            index,
            flags: KVM_CPUID_FLAG_SIGNIFCANT_INDEX,
            ..Default::default()
        }));
    }
    if hyper_v {
        add_hyper_v(&mut all);
    }
    for entry in &mut all {
        let host = [entry.eax, entry.ebx, entry.ecx, entry.edx];
        [entry.eax, entry.ebx, entry.ecx, entry.edx] =
            cpuid::answer(entry.function, entry.index, host, id, cores);
        // KVM does not say by itself that its local APIC has this.
        if entry.function == 1 && deadline {
            entry.ecx |= DEADLINE;
        }
    }
    all
}

/// A machine: its memory, and the way for interrupts. The processors have a part in it each.
#[derive(Clone)]
pub struct Machine {
    machine: Arc<VmFd>,
    memory: Arc<Memory>,
}

impl Machine {
    /// A machine with its processors, which share the memory. `memory` has the address and
    /// the length of each piece. The first processor waits for [`Processor::start_at`], and
    /// the others for the first one to start them.
    pub fn new(processors: u32, memory: &[(u64, u64)]) -> Result<(Self, Vec<Processor>), String> {
        if !(1..=MAX_PROCESSORS).contains(&processors) {
            return Err(format!("a machine has 1 to {MAX_PROCESSORS} processors"));
        }
        let kvm = open()?;
        let signal = signal()?;
        let machine = kvm.create_vm().map_err(|error| match error.errno() {
            libc::EBUSY => "Another program, such as VirtualBox, has the virtualization of your \
                            processor. Close its machines, and try again."
                .into(),
            _ => format!("new machine: {error}"),
        })?;
        // Older processors from Intel need memory for real mode. This is between
        // the local APICs and the firmware, where no PC has anything. Others do not have this.
        let _ = machine.set_identity_map_address(0xFEFF_C000);
        let _ = machine.set_tss_address(0xFEFF_D000);
        // The local APICs are in the kernel, and the rest is ours.
        let mut split = kvm_enable_cap {
            cap: KVM_CAP_SPLIT_IRQCHIP,
            ..Default::default()
        };
        split.args[0] = LINES as u64;
        machine.enable_cap(&split).map_err(failed("local APIC"))?;

        let memory = Arc::new(Memory::new(memory)?);
        for (slot, piece) in (0..).zip(memory.pieces()) {
            let region = kvm_userspace_memory_region {
                slot,
                flags: 0,
                guest_phys_addr: piece.address,
                memory_size: piece.length,
                userspace_addr: piece.start.as_ptr() as u64,
            };
            // SAFETY: the memory is there until the last processor and the machine are gone,
            // as they all have a part in it. Nothing borrows it.
            unsafe { machine.set_user_memory_region(region) }.map_err(failed("memory"))?;
        }

        let host = kvm
            .get_supported_cpuid(KVM_MAX_CPUID_ENTRIES)
            .map_err(failed("CPUID"))?;
        let deadline = kvm.check_extension(Cap::TscDeadlineTimer);
        let hyper_v =
            [Cap::HypervTime, Cap::HypervSynic2].map(|part| kvm.check_extension(part)) == [true; 2];
        let all = Self {
            machine: Arc::new(machine),
            memory,
        };
        let processors = (0..processors)
            .map(|id| {
                let answers = answers(host.as_slice(), id, processors, deadline, hyper_v);
                Processor::new(&all, id, &answers, hyper_v, signal)
            })
            .collect::<Result<_, _>>()?;
        Ok((all, processors))
    }

    pub fn memory(&self) -> &Memory {
        &self.memory
    }

    /// Send an interrupt to the processors that the message names.
    pub fn interrupt(&self, message: Message) -> Result<(), String> {
        let message = kvm_msi {
            address_lo: message.address as u32,
            address_hi: (message.address >> 32) as u32,
            data: message.data,
            ..Default::default()
        };
        // The answer says how many took it. None does while their APICs are off.
        let sent = self.machine.signal_msi(message);
        sent.map(|_| ()).map_err(failed("interrupt"))
    }

    /// The messages that the lines of an I/O APIC send. The end of those that are level
    /// triggered is reported with [`Devices::interrupt_done`].
    pub fn set_lines(&self, messages: &[Option<Message>; LINES]) -> Result<(), String> {
        let entries: Vec<_> = (0..)
            .zip(messages)
            .filter_map(|(line, message)| {
                let message = (*message)?;
                let mut entry = kvm_irq_routing_entry {
                    gsi: line,
                    type_: KVM_IRQ_ROUTING_MSI,
                    ..Default::default()
                };
                entry.u.msi = kvm_irq_routing_msi {
                    address_lo: message.address as u32,
                    address_hi: (message.address >> 32) as u32,
                    data: message.data,
                    ..Default::default()
                };
                Some(entry)
            })
            .collect();
        let routing = KvmIrqRouting::from_entries(&entries).map_err(|_| "too many lines")?;
        let set = self.machine.set_gsi_routing(&routing);
        set.map_err(failed("interrupt lines"))
    }
}

/// How to get a processor out of its run
struct Control {
    /// Where KVM looks before it starts, until the processor is dropped
    flag: Option<usize>,
    /// The thread that runs the processor now
    thread: Option<i32>,
}

/// Ends [`Processor::run`], from any thread
#[derive(Clone)]
pub struct Stopper {
    control: Arc<Mutex<Control>>,
    signal: i32,
}

impl Stopper {
    fn control(&self) -> MutexGuard<'_, Control> {
        // Nothing can fail halfway while it is locked.
        self.control.lock().unwrap_or_else(PoisonError::into_inner)
    }

    /// The run ends, or the next one if there is none now.
    pub fn stop(&self) {
        let control = self.control();
        let Some(flag) = control.flag else {
            return;
        };
        // SAFETY: the flag is there as long as `control` says so, and it is locked. The
        // thread is in its run, and the signal does nothing but end system calls.
        unsafe {
            AtomicU8::from_ptr(flag as *mut u8).store(1, Ordering::SeqCst);
            if let Some(thread) = control.thread {
                libc::syscall(libc::SYS_tgkill, libc::getpid(), thread, self.signal);
            }
        }
    }

    /// Whether a stop was asked for. It is done with that.
    fn take(&self) -> bool {
        let flag = self.control().flag;
        // SAFETY: only the processor calls this, and it has the flag.
        flag.is_some_and(|flag| unsafe {
            AtomicU8::from_ptr(flag as *mut u8).swap(0, Ordering::SeqCst) != 0
        })
    }
}

/// One of the processors of a machine, for a thread of its own
pub struct Processor {
    vcpu: VcpuFd,
    stopper: Stopper,
    /// Goes after the processor
    _machine: Machine,
}

impl Drop for Processor {
    fn drop(&mut self) {
        self.stopper.control().flag = None;
    }
}

impl Processor {
    fn new(
        machine: &Machine,
        id: u32,
        answers: &[kvm_cpuid_entry2],
        hyper_v: bool,
        signal: i32,
    ) -> Result<Self, String> {
        let created = machine.machine.create_vcpu(id.into());
        let mut vcpu = created.map_err(failed("processor"))?;
        let answers = CpuId::from_entries(answers).map_err(|_| "CPUID: too long")?;
        vcpu.set_cpuid2(&answers).map_err(failed("CPUID"))?;
        if hyper_v {
            let messages = kvm_enable_cap {
                cap: KVM_CAP_HYPERV_SYNIC2,
                ..Default::default()
            };
            vcpu.enable_cap(&messages).map_err(failed("Hyper-V"))?;
        }
        let flag = &raw mut vcpu.get_kvm_run().immediate_exit as usize;
        let control = Control {
            flag: Some(flag),
            thread: None,
        };
        Ok(Self {
            vcpu,
            stopper: Stopper {
                control: Arc::new(Mutex::new(control)),
                signal,
            },
            _machine: machine.clone(),
        })
    }

    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    /// Start in real mode at the beginning of a page below 1 MB, as processors do that
    /// another one starts. Without it, the first one starts at the end of the first 4 GB,
    /// where the firmware of a PC is.
    pub fn start_at(&mut self, page: u8) -> Result<(), String> {
        let wrong = failed("registers");
        let mut system = self.vcpu.get_sregs().map_err(&wrong)?;
        system.cs.selector = (page as u16) << 8;
        system.cs.base = (page as u64) << 12;
        self.vcpu.set_sregs(&system).map_err(&wrong)?;
        let regs = kvm_regs {
            // Always set
            rflags: 2,
            ..Default::default()
        };
        self.vcpu.set_regs(&regs).map_err(&wrong)
    }

    /// Run the programs until there is a reason to stop. A processor that waits for an
    /// interrupt, or to be started, waits here and uses no time of the host.
    pub fn run(&mut self, devices: &dyn Devices) -> Result<Stop, String> {
        // SAFETY: as documented
        self.stopper.control().thread = Some(unsafe { libc::gettid() });
        let result = loop {
            match self.run_once(devices) {
                Ok(None) => {}
                Ok(Some(stop)) => break Ok(stop),
                Err(error) => break Err(error),
            }
        };
        self.stopper.control().thread = None;
        result
    }

    /// Until KVM wants something. `None`: go on
    fn run_once(&mut self, devices: &dyn Devices) -> Result<Option<Stop>, String> {
        let (port, data, is_write) = match self.vcpu.run() {
            Ok(VcpuExit::IoIn(port, data)) => (port, data as *mut [u8], false),
            Ok(VcpuExit::IoOut(port, data)) => (port, data as *const [u8] as *mut [u8], true),
            Ok(VcpuExit::MmioRead(address, data)) => {
                devices.read_memory(address, data);
                return Ok(None);
            }
            Ok(VcpuExit::MmioWrite(address, data)) => {
                devices.write_memory(address, data);
                return Ok(None);
            }
            Ok(VcpuExit::Shutdown) => return Ok(Some(Stop::Reset)),
            Ok(VcpuExit::IoapicEoi(vector)) => {
                devices.interrupt_done(vector);
                return Ok(None);
            }
            // The guest has set up where messages go. KVM keeps that by itself.
            Ok(VcpuExit::Hyperv) => return Ok(None),
            Ok(VcpuExit::Intr) => return Ok(None),
            Ok(other) => return Err(format!("the processor stopped with {other:?}")),
            // EAGAIN: another processor has started this one
            Err(error) if matches!(error.errno(), libc::EINTR | libc::EAGAIN) => {
                return Ok(self.stopper.take().then_some(Stop::Asked));
            }
            Err(error) => return Err(format!("run: {error}")),
        };
        // An instruction such as REP INSW has several accesses at once.
        // SAFETY: KVM has filled in this part for an access to a port.
        let size = unsafe { self.vcpu.get_kvm_run().__bindgen_anon_1.io.size };
        // SAFETY: the data is in the memory that the processor shares with KVM, as long as
        // `self` is there, and KVM uses it again in the next run.
        let data = unsafe { &mut *data };
        for data in data.chunks_mut(usize::from(size).max(1)) {
            if is_write {
                devices.write_port(port, data);
            } else {
                devices.read_port(port, data);
            }
        }
        Ok(None)
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn windows_finds_hyper_v_and_linux_finds_kvm() {
        let host = [(HYPERVISOR, HYPERVISOR + 1), (HYPERVISOR + 1, 0xFF)];
        let host = host.map(|(function, eax)| kvm_cpuid_entry2 {
            function,
            eax,
            ebx: u32::from_le_bytes(*b"KVMK"),
            ..Default::default()
        });
        let all = answers(&host, 0, 1, false, true);
        let get = |function| {
            let mut found = all.iter().filter(|entry| entry.function == function);
            let entry = found.next().unwrap();
            assert!(found.next().is_none());
            (entry.eax, entry.ebx.to_le_bytes())
        };
        assert_eq!(get(HYPERVISOR), (HYPERVISOR + 5, *b"Micr"));
        assert_eq!(get(HYPERVISOR + 1).0.to_le_bytes(), *b"Hv#1");
        assert_eq!(get(HYPERVISOR + 0x100), (HYPERVISOR + 0x101, *b"KVMK"));
        assert_eq!(get(HYPERVISOR + 0x101).0, 0xFF);
        assert_eq!(answers(&host, 0, 1, false, false).len(), 2);
    }
}

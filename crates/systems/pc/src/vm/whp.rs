//! A processor from the Windows Hypervisor Platform. The library is loaded when it is
//! needed: it is only there when the user has turned the Windows feature on.
//!
//! Reference: "Windows Hypervisor Platform API", Microsoft Learn.

use super::{Port, Stop};
use emu_core::cpu_8086::{CpuState, FpuState, SegmentCache};
use std::ffi::{c_void, CStr};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock};
use std::thread::{self, JoinHandle};
use std::time::Duration;

type Partition = *mut c_void;
type Status = i32;

/// How long the program runs at most before the devices get their time
const SLICE: Duration = Duration::from_millis(1);

#[link(name = "kernel32")]
extern "system" {
    fn LoadLibraryExW(name: *const u16, file: *mut c_void, flags: u32) -> *mut c_void;
    fn GetProcAddress(library: *mut c_void, name: *const u8) -> *mut c_void;
    fn GetCurrentThread() -> *mut c_void;
    fn QueryThreadCycleTime(thread: *mut c_void, cycles: *mut u64) -> i32;
}

/// The functions of the library
struct Api {
    get_capability: unsafe extern "system" fn(u32, *mut c_void, u32, *mut u32) -> Status,
    create: unsafe extern "system" fn(*mut Partition) -> Status,
    set_property: unsafe extern "system" fn(Partition, u32, *const c_void, u32) -> Status,
    setup: unsafe extern "system" fn(Partition) -> Status,
    delete: unsafe extern "system" fn(Partition) -> Status,
    map: unsafe extern "system" fn(Partition, *mut c_void, u64, u64, u32) -> Status,
    create_processor: unsafe extern "system" fn(Partition, u32, u32) -> Status,
    delete_processor: unsafe extern "system" fn(Partition, u32) -> Status,
    run: unsafe extern "system" fn(Partition, u32, *mut c_void, u32) -> Status,
    cancel: unsafe extern "system" fn(Partition, u32, u32) -> Status,
    get: unsafe extern "system" fn(Partition, u32, *const u32, u32, *mut u128) -> Status,
    set: unsafe extern "system" fn(Partition, u32, *const u32, u32, *const u128) -> Status,
    /// From Windows 10 1809
    counters: Option<Counters>,
}

type Counters =
    unsafe extern "system" fn(Partition, u32, u32, *mut c_void, u32, *mut u32) -> Status;

/// Clock cycles that this thread has had a processor of the host
pub fn thread_cycles() -> u64 {
    let mut cycles = 0;
    // SAFETY: as documented
    unsafe { QueryThreadCycleTime(GetCurrentThread(), &mut cycles) };
    cycles
}

fn api() -> Option<&'static Api> {
    static API: OnceLock<Option<Api>> = OnceLock::new();
    API.get_or_init(|| {
        const SYSTEM_FOLDER_ONLY: u32 = 0x800;
        let name: Vec<u16> = "WinHvPlatform.dll\0".encode_utf16().collect();
        // SAFETY: a library of Windows, from its own folder. The name ends with a zero.
        let library = unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), SYSTEM_FOLDER_ONLY) };
        if library.is_null() {
            return None;
        }
        // SAFETY: the fields have the types of the functions in the documentation
        Some(unsafe {
            Api {
                get_capability: function(library, c"WHvGetCapability")?,
                create: function(library, c"WHvCreatePartition")?,
                set_property: function(library, c"WHvSetPartitionProperty")?,
                setup: function(library, c"WHvSetupPartition")?,
                delete: function(library, c"WHvDeletePartition")?,
                map: function(library, c"WHvMapGpaRange")?,
                create_processor: function(library, c"WHvCreateVirtualProcessor")?,
                delete_processor: function(library, c"WHvDeleteVirtualProcessor")?,
                run: function(library, c"WHvRunVirtualProcessor")?,
                cancel: function(library, c"WHvCancelRunVirtualProcessor")?,
                get: function(library, c"WHvGetVirtualProcessorRegisters")?,
                set: function(library, c"WHvSetVirtualProcessorRegisters")?,
                counters: function(library, c"WHvGetVirtualProcessorCounters"),
            }
        })
    })
    .as_ref()
}

/// # Safety
/// `F` is the type of the function in the documentation.
unsafe fn function<F: Copy>(library: *mut c_void, name: &CStr) -> Option<F> {
    const { assert!(size_of::<F>() == size_of::<*mut c_void>()) };
    let found = GetProcAddress(library, name.as_ptr().cast());
    (!found.is_null()).then(|| std::mem::transmute_copy(&found))
}

/// A page of memory
#[repr(align(4096))]
pub struct Page {
    _bytes: [u8; 4096],
}

impl Default for Page {
    fn default() -> Self {
        Self { _bytes: [0; 4096] }
    }
}

fn check(status: Status, what: &str) -> Result<(), String> {
    match status {
        0.. => Ok(()),
        _ => Err(format!("{what}: error {status:08X}")),
    }
}

/// Whether Windows has what is needed, and what the user can do if not
pub fn available() -> Result<(), String> {
    let mut present = 0u32;
    let found = api().is_some_and(|api| {
        let place = (&raw mut present).cast();
        // SAFETY: the capability "hypervisor present" is a BOOL
        unsafe { (api.get_capability)(0, place, 4, null_mut()) >= 0 }
    });
    if found && present != 0 {
        return Ok(());
    }
    Err(
        "Windows virtualization is unavailable. Turn on \"Windows Hypervisor Platform\" under \
         \"Turn Windows features on or off\", and restart the computer. Virtualization must be \
         on in its BIOS too."
            .into(),
    )
}

mod property {
    pub const EXTENDED_STOPS: u32 = 1;
    pub const EXCEPTIONS: u32 = 2;
    pub const PROCESSORS: u32 = 0x1FFF;
}

mod register {
    pub const EAX: u32 = 0;
    pub const EIP: u32 = 0x10;
    pub const TIME_STAMP: u32 = 0x2000;
    pub const SYSENTER: [u32; 3] = [0x2005, 0x2007, 0x2006];
    /// Those of [`emu_core::cpu_8086::MEMORY_TYPE_REGISTERS`], in the same order
    pub const MEMORY_TYPES: [u32; 29] = [
        0x200E, 0x2010, 0x2040, 0x2011, 0x2041, 0x2012, 0x2042, 0x2013, 0x2043, 0x2014, 0x2044,
        0x2015, 0x2045, 0x2016, 0x2046, 0x2017, 0x2047, 0x2070, 0x2071, 0x2072, 0x2073, 0x2074,
        0x2075, 0x2076, 0x2077, 0x2078, 0x2079, 0x207A, 0x2004,
    ];
    /// Bit 0: no interrupts until the next instruction is done, as after STI
    pub const INTERRUPT_STATE: u32 = 0x8000_0001;
    pub const NOTIFY: u32 = 0x8000_0004;
    /// EAX to EDI, EIP, EFLAGS, ES, CS, SS, DS, FS, GS, LDTR, TR, IDTR, GDTR, CR0, CR2,
    /// CR3 and CR4: they follow each other.
    pub const CORE: [(u32, u32); 2] = [(0, 8), (0x10, 16)];
    /// XMM0 to 7; the FPU registers, the control words of the FPU and of SSE
    pub const FPU: [(u32, u32); 2] = [(0x1000, 8), (0x1010, 10)];
}

/// Offsets in the WHV_RUN_VP_EXIT_CONTEXT
mod exit {
    pub const EXECUTION_STATE: usize = 8;
    pub const LENGTH: usize = 10;
    pub const EIP: usize = 32;
    pub const EFLAGS: usize = 40;
    /// The number of bytes of the instruction is the first of them.
    pub const ACCESS: usize = 48 + 20;
    pub const PORT: usize = 48 + 24;
    pub const EAX: usize = 48 + 32;
    pub const EXCEPTION: usize = 48 + 24;
    pub const PARAMETER: usize = 48 + 32;
}

#[repr(C, align(16))]
struct Aligned<const N: usize>([u8; N]);

#[repr(C, align(16))]
struct Values([u128; 40]);

fn names(ranges: [(u32, u32); 2]) -> impl Iterator<Item = u32> {
    ranges.into_iter().flat_map(|(first, n)| first..first + n)
}

/// Stops the processor when it has run for a while
struct Timer {
    shared: Arc<TimerShared>,
    thread: Option<JoinHandle<()>>,
}

struct TimerShared {
    partition: usize,
    is_running: AtomicBool,
    is_asleep: AtomicBool,
    ends: AtomicBool,
}

impl Timer {
    fn new(api: &'static Api, partition: Partition) -> std::io::Result<Self> {
        let shared = Arc::new(TimerShared {
            partition: partition as usize,
            is_running: AtomicBool::new(false),
            is_asleep: AtomicBool::new(false),
            ends: AtomicBool::new(false),
        });
        let own = shared.clone();
        let work = move || {
            let mut unused = 0;
            while !own.ends.load(Ordering::Acquire) {
                if own.is_running.load(Ordering::SeqCst) {
                    unused = 0;
                } else {
                    unused += 1;
                }
                // Without work, such as in a pause, it does not wake the host.
                if unused > 100 {
                    own.is_asleep.store(true, Ordering::SeqCst);
                    if !own.is_running.load(Ordering::SeqCst) && !own.ends.load(Ordering::Acquire) {
                        thread::park();
                    }
                    own.is_asleep.store(false, Ordering::SeqCst);
                    unused = 0;
                }
                thread::sleep(SLICE);
                if own.is_running.load(Ordering::SeqCst) {
                    // SAFETY: the partition is deleted after this thread has ended.
                    unsafe { (api.cancel)(own.partition as Partition, 0, 0) };
                }
            }
        };
        let thread = thread::Builder::new().name("pc-vm-timer".into());
        Ok(Self {
            shared,
            thread: Some(thread.spawn(work)?),
        })
    }

    fn run(&self, is_running: bool) {
        self.shared.is_running.store(is_running, Ordering::SeqCst);
        if is_running && self.shared.is_asleep.load(Ordering::SeqCst) {
            if let Some(thread) = &self.thread {
                thread.thread().unpark();
            }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.shared.ends.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

pub struct Processor {
    api: &'static Api,
    partition: Partition,
    timer: Option<Timer>,
    context: Aligned<256>,
    /// At the last call of [`Self::run_time_since_last`]
    run_time: u64,
}

// SAFETY: the partition belongs to the process, not to a thread, and only `self` uses it.
unsafe impl Send for Processor {}

impl Drop for Processor {
    fn drop(&mut self) {
        self.timer = None;
        // SAFETY: nothing else has the partition
        unsafe {
            (self.api.delete_processor)(self.partition, 0);
            (self.api.delete)(self.partition);
        }
    }
}

impl Processor {
    /// A machine with one processor and no memory
    pub fn new() -> Result<Self, String> {
        available()?;
        let api = api().ok_or("the library is missing")?;
        let mut partition = null_mut();
        // SAFETY: as documented, also below
        check(unsafe { (api.create)(&mut partition) }, "new machine")?;
        let mut processor = Self {
            api,
            partition,
            timer: None,
            context: Aligned([0; 256]),
            run_time: 0,
        };
        processor.set_property(property::PROCESSORS, &1u32.to_le_bytes())?;
        // CPUID, the model-specific registers and exceptions, and of those the debug
        // exception: that is what the calls into the built-in BIOS (F1) are.
        processor.set_property(property::EXTENDED_STOPS, &7u64.to_le_bytes())?;
        processor.set_property(property::EXCEPTIONS, &2u64.to_le_bytes())?;
        check(unsafe { (api.setup)(partition) }, "machine")?;
        check(
            unsafe { (api.create_processor)(partition, 0, 0) },
            "processor",
        )?;
        processor.timer = Some(Timer::new(api, partition).map_err(|e| e.to_string())?);
        Ok(processor)
    }

    fn set_property(&self, code: u32, value: &[u8]) -> Result<(), String> {
        let (place, length) = (value.as_ptr().cast(), value.len() as u32);
        // SAFETY: the value has the size that the property has
        let status = unsafe { (self.api.set_property)(self.partition, code, place, length) };
        check(status, "setting")
    }

    /// Windows lets a program have one machine with memory at a time. Find out whether this
    /// can be it before the PC starts, with a page where no PC has anything.
    ///
    /// # Safety
    /// As for [`Self::map`]
    pub unsafe fn claim_memory(&self, page: *mut Page) -> Result<(), String> {
        const OUT_OF_THE_WAY: u64 = 32 << 30;
        let length = size_of::<Page>() as u64;
        self.map(page.cast(), OUT_OF_THE_WAY, length).map_err(|e| {
            if e.ends_with("C0370008") {
                "Another PC has the virtual CPU, and Windows has only one for each program. \
                 Close that PC, and then choose the virtual CPU again."
                    .into()
            } else {
                e
            }
        })
    }

    /// Let the program use memory of the host at an address.
    ///
    /// # Safety
    /// The memory must be there until the processor is dropped, or never used by the program
    /// after it is gone. Nothing may borrow it during [`Self::run`].
    pub unsafe fn map(&self, memory: *mut u8, address: u64, length: u64) -> Result<(), String> {
        const READ_WRITE_EXECUTE: u32 = 7;
        let (map, memory) = (self.api.map, memory.cast());
        let status = map(self.partition, memory, address, length, READ_WRITE_EXECUTE);
        check(status, "memory")
    }

    fn set(&self, registers: &[u32], values: &Values) -> Result<(), String> {
        assert!(registers.len() <= values.0.len());
        let (names, count) = (registers.as_ptr(), registers.len() as u32);
        // SAFETY: there are as many values as names
        let status = unsafe { (self.api.set)(self.partition, 0, names, count, values.0.as_ptr()) };
        check(status, "registers")
    }

    fn get(&self, registers: &[u32], values: &mut Values) -> Result<(), String> {
        assert!(registers.len() <= values.0.len());
        let (names, count) = (registers.as_ptr(), registers.len() as u32);
        let place = values.0.as_mut_ptr();
        // SAFETY: there is room for as many values as names
        let status = unsafe { (self.api.get)(self.partition, 0, names, count, place) };
        check(status, "registers")
    }

    /// `notify`: stop when the program can take an interrupt.
    pub fn set_state(&self, state: &CpuState, notify: bool) -> Result<(), String> {
        let mut values = Values([0; 40]);
        let is_v86 = state.flags & 0x2_0000 != 0;
        let segments = state.segments.iter().map(|s| segment(s, is_v86));
        let table = |(base, limit): (u32, u16)| (base as u128) << 64 | (limit as u128) << 48;
        let task = match state.task.valid {
            true => segment(&state.task, false),
            // There is always one, also when the program has not loaded it.
            false => 0x67 << 64 | 0x8B << 112,
        };
        let all = (state.regs.iter().map(|v| *v as u128))
            .chain([state.ip as u128, state.flags as u128])
            .chain(segments)
            .chain([segment(&state.ldt, false), task])
            .chain([table(state.idt), table(state.gdt)])
            .chain([state.cr0, state.cr2, state.cr3, state.cr4].map(u128::from))
            .chain([state.time_stamp as u128])
            .chain(state.sysenter.map(u128::from))
            .chain([0, (notify as u128) << 1]);
        values.0.iter_mut().zip(all).for_each(|(to, v)| *to = v);
        let registers: Vec<u32> = names(register::CORE)
            .chain([register::TIME_STAMP])
            .chain(register::SYSENTER)
            // The emulator may have executed what came after an STI. The processor does not
            // start when that still counts, and interrupts are off by now.
            .chain([register::INTERRUPT_STATE, register::NOTIFY])
            .collect();
        self.set(&registers, &values)
    }

    /// The registers into `state`, but for the time stamp
    pub fn state(&self, state: &mut CpuState) -> Result<(), String> {
        let mut values = Values([0; 40]);
        // Programs write those of SYSENTER without a stop.
        let registers: Vec<u32> = names(register::CORE).chain(register::SYSENTER).collect();
        self.get(&registers, &mut values)?;
        let v = &values.0;
        state.regs = std::array::from_fn(|i| v[i] as u32);
        (state.ip, state.flags) = (v[8] as u32, v[9] as u32);
        state.segments = std::array::from_fn(|i| segment_cache(v[10 + i]));
        state.ldt = segment_cache(v[16]);
        let task = segment_cache(v[17]);
        if state.task.valid || task.selector != 0 {
            state.task = task;
        }
        let table = |v: u128| ((v >> 64) as u32, (v >> 48) as u16);
        (state.idt, state.gdt) = (table(v[18]), table(v[19]));
        [state.cr0, state.cr2, state.cr3, state.cr4] = std::array::from_fn(|i| v[20 + i] as u32);
        state.sysenter = std::array::from_fn(|i| v[24 + i] as u32);
        Ok(())
    }

    pub fn set_fpu_state(&self, state: &FpuState) -> Result<(), String> {
        let mut values = Values([0; 40]);
        for (i, xmm) in state.xmm.iter().enumerate() {
            values.0[i] = xmm.iter().rev().fold(0, |v, part| v << 32 | *part as u128);
        }
        let part = |at: usize| {
            let bytes: [u8; 16] = state.image[at..at + 16].try_into().expect("16 bytes");
            u128::from_le_bytes(bytes)
        };
        for i in 0..8 {
            values.0[8 + i] = part(32 + 16 * i);
        }
        values.0[16] = part(0);
        const MXCSR_BITS: u128 = 0xFFFF << 96;
        let mxcsr = (state.mxcsr as u128) << 64;
        values.0[17] = part(16) & u64::MAX as u128 | mxcsr | MXCSR_BITS;
        self.set(&names(register::FPU).collect::<Vec<_>>(), &values)
    }

    pub fn fpu_state(&self) -> Result<FpuState, String> {
        let mut values = Values([0; 40]);
        self.get(&names(register::FPU).collect::<Vec<_>>(), &mut values)?;
        let mut state = FpuState {
            image: [0; 160],
            mxcsr: (values.0[17] >> 64) as u32,
            xmm: std::array::from_fn(|i| std::array::from_fn(|n| (values.0[i] >> (32 * n)) as u32)),
        };
        let mut part = |at: usize, v: u128| {
            state.image[at..at + 16].copy_from_slice(&v.to_le_bytes());
        };
        part(0, values.0[16]);
        part(16, values.0[17] & u64::MAX as u128);
        for i in 0..8 {
            part(32 + 16 * i, values.0[8 + i]);
        }
        Ok(state)
    }

    pub fn set_memory_types(&self, types: &[u64; 29]) -> Result<(), String> {
        let mut values = Values([0; 40]);
        let all = types.iter().map(|v| *v as u128);
        values.0.iter_mut().zip(all).for_each(|(to, v)| *to = v);
        self.set(&register::MEMORY_TYPES, &values)
    }

    pub fn memory_types(&self) -> Result<[u64; 29], String> {
        let mut values = Values([0; 40]);
        self.get(&register::MEMORY_TYPES, &mut values)?;
        Ok(std::array::from_fn(|i| values.0[i] as u64))
    }

    /// Stop when the program can take an interrupt.
    pub fn notify(&self) -> Result<(), String> {
        let mut values = Values([0; 40]);
        values.0[0] = 2;
        self.set(&[register::NOTIFY], &values)
    }

    /// Go on after an access to a port. `value` is the new EAX.
    pub fn after_port(&self, ip: u32, value: Option<u32>) -> Result<(), String> {
        let mut values = Values([0; 40]);
        values.0[0] = ip as u128;
        values.0[2] = value.unwrap_or(0) as u128;
        let registers = [register::EIP, register::INTERRUPT_STATE, register::EAX];
        self.set(&registers[..2 + value.is_some() as usize], &values)
    }

    fn u32_at(&self, at: usize) -> u32 {
        let bytes = &self.context.0[at..at + 4];
        u32::from_le_bytes(bytes.try_into().expect("4 bytes"))
    }

    fn is_in_exception(&self) -> bool {
        self.u32_at(exit::EXECUTION_STATE) & 0x40 != 0
    }

    /// Whether the last instruction was an STI or a load of SS
    fn holds_interrupts(&self) -> bool {
        self.u32_at(exit::EXECUTION_STATE) & 0x1000 != 0
    }

    /// How long the program has run since the last call, in units of 100 ns. The time in
    /// which the host gave its processor to other programs is not in it. 0 in old Windows
    pub fn run_time_since_last(&mut self) -> u64 {
        const RUN_TIME: u32 = 0;
        // All of it, and how much of that was for the hypervisor
        let mut times = [0u64; 2];
        if let Some(counters) = self.api.counters {
            let place = (&raw mut times).cast();
            // SAFETY: these counters are two numbers of 64 bits
            unsafe { counters(self.partition, 0, RUN_TIME, place, 16, null_mut()) };
        }
        let before = std::mem::replace(&mut self.run_time, times[0]);
        times[0].saturating_sub(before)
    }

    /// Run the program until something has to be done for it.
    pub fn run(&mut self) -> Result<Stop, String> {
        let timer = self.timer.as_ref().ok_or("there is no timer")?;
        timer.run(true);
        let status = loop {
            let place = self.context.0.as_mut_ptr().cast();
            // SAFETY: the context has room for all that the function writes
            let status = unsafe { (self.api.run)(self.partition, 0, place, 256) };
            // The timer can come while an exception is on its way to the program, or between
            // the loads of SS and SP. The emulator would not know of it.
            if status < 0
                || self.u32_at(0) != 0x2001
                || !(self.is_in_exception() || self.holds_interrupts())
            {
                break status;
            }
        };
        timer.run(false);
        check(status, "run")?;
        Ok(match self.u32_at(0) {
            1 => Stop::Memory,
            2 => {
                let access = self.u32_at(exit::ACCESS);
                // INS and OUTS, also repeated
                if access & 0x30 != 0 {
                    return Ok(Stop::Instruction);
                }
                Stop::Port(Port {
                    number: self.u32_at(exit::PORT) as u16,
                    size: (access >> 1 & 7) as u8,
                    is_write: access & 1 != 0,
                    eax: self.u32_at(exit::EAX),
                    ip: self.u32_at(exit::EIP),
                    length: self.context.0[exit::LENGTH] & 15,
                    can_interrupt: self.u32_at(exit::EFLAGS) & 0x200 != 0
                        && !self.holds_interrupts(),
                })
            }
            4 => Stop::Shutdown,
            7 => Stop::CanInterrupt,
            8 => Stop::Halt,
            // The model-specific registers and CPUID
            0x1000 | 0x1001 => Stop::Instruction,
            0x1002 => match self.context.0[exit::EXCEPTION] {
                // Bit 1 of the exception information: from an instruction
                1 if self.u32_at(exit::ACCESS) & 2 == 0 => {
                    Stop::Debug(self.u32_at(exit::PARAMETER) & 0xE00F)
                }
                _ => Stop::Instruction,
            },
            0x2001 => Stop::Timer,
            reason => return Err(format!("the processor stopped with {reason:X}")),
        })
    }
}

fn segment(s: &SegmentCache, is_v86: bool) -> u128 {
    if is_v86 {
        // The processor does not start with anything else.
        let selector = s.selector as u128;
        return selector << 4 | 0xFFFF << 64 | selector << 96 | 0xF3 << 112;
    }
    let kind = match s {
        s if !s.valid => 0,
        // It has been used. Without this bit the processor does not start.
        s if s.access & 0x10 != 0 => s.access | 1,
        s => s.access,
    };
    let kind = kind as u128 | (s.flags as u128 & 0xF) << 12;
    s.base as u128 | (s.limit as u128) << 64 | (s.selector as u128) << 96 | kind << 112
}

fn segment_cache(v: u128) -> SegmentCache {
    let kind = (v >> 112) as u16;
    SegmentCache {
        selector: (v >> 96) as u16,
        base: v as u32,
        limit: (v >> 64) as u32,
        access: kind as u8,
        flags: (kind >> 12) as u8,
        valid: kind & 0x80 != 0,
        real_mode: false,
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The processor refuses segments in virtual 8086 mode that are not exactly like this.
    /// The emulator has others at times, and Windows 98 did not start.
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
        let seen = segment_cache(segment(&left_over, true));
        assert_eq!((seen.selector, seen.base), (0x881E, 0x8_81E0));
        assert_eq!((seen.limit, seen.access, seen.flags), (0xFFFF, 0xF3, 0));
    }
}

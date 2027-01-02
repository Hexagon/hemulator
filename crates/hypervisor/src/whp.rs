//! Machines from the Windows Hypervisor Platform. Its libraries are loaded when they are
//! needed: they are only there when the user has turned the Windows feature on.
//!
//! Each processor has its local APIC in the hypervisor. A second library of Windows executes
//! the instructions that reach the memory of a device, with the callbacks at the end.
//!
//! References: "Windows Hypervisor Platform API", Microsoft Learn; for the bits of
//! [`ENLIGHTENMENTS`], OpenVMM (MIT), vm/whp/src/abi.rs.

use crate::memory::Memory;
use crate::{cpuid, Devices, Message, Stop, LINES, MAX_PROCESSORS};
use std::ffi::{c_void, CStr};
use std::ptr::null_mut;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, OnceLock, Weak};
use windows_sys::Win32::System::Hypervisor::*;
use windows_sys::Win32::System::LibraryLoader::{
    GetProcAddress, LoadLibraryExW, LOAD_LIBRARY_SEARCH_SYSTEM32,
};

type Partition = WHV_PARTITION_HANDLE;
type Status = i32;
/// What the emulator of Windows gives its callbacks: a [`Work`]
type Context = *const c_void;

/// Functions of a library, with the names that they have there
macro_rules! library {
    ($name:ident, $file:literal, $($field:ident = $function:literal($($type:ty),*);)+) => {
        struct $name {
            $($field: unsafe extern "system" fn($($type),*) -> Status,)+
        }

        impl $name {
            fn get() -> Option<&'static Self> {
                static LIBRARY: OnceLock<Option<$name>> = OnceLock::new();
                let load = || {
                    let name: Vec<u16> = concat!($file, "\0").encode_utf16().collect();
                    let flags = LOAD_LIBRARY_SEARCH_SYSTEM32;
                    // SAFETY: a library of Windows, from its own folder. The name ends with
                    // a zero.
                    let library = unsafe { LoadLibraryExW(name.as_ptr(), null_mut(), flags) };
                    if library.is_null() {
                        return None;
                    }
                    let find = |name: &CStr| {
                        // SAFETY: the library stays, and the name ends with a zero.
                        unsafe { GetProcAddress(library, name.as_ptr().cast()) }
                    };
                    Some(Self {
                        $($field: {
                            let found = find($function)?;
                            // SAFETY: the type is that of the function in the documentation.
                            unsafe {
                                std::mem::transmute::<
                                    unsafe extern "system" fn() -> isize,
                                    unsafe extern "system" fn($($type),*) -> Status,
                                >(found)
                            }
                        },)+
                    })
                };
                LIBRARY.get_or_init(load).as_ref()
            }
        }
    };
}

library! {
    Platform, "WinHvPlatform.dll",
    capability = c"WHvGetCapability"(WHV_CAPABILITY_CODE, *mut c_void, u32, *mut u32);
    create = c"WHvCreatePartition"(*mut Partition);
    set_property = c"WHvSetPartitionProperty"
        (Partition, WHV_PARTITION_PROPERTY_CODE, *const c_void, u32);
    setup = c"WHvSetupPartition"(Partition);
    delete = c"WHvDeletePartition"(Partition);
    map = c"WHvMapGpaRange"(Partition, *const c_void, u64, u64, WHV_MAP_GPA_RANGE_FLAGS);
    create_processor = c"WHvCreateVirtualProcessor"(Partition, u32, u32);
    delete_processor = c"WHvDeleteVirtualProcessor"(Partition, u32);
    run = c"WHvRunVirtualProcessor"(Partition, u32, *mut c_void, u32);
    cancel = c"WHvCancelRunVirtualProcessor"(Partition, u32, u32);
    registers = c"WHvGetVirtualProcessorRegisters"
        (Partition, u32, *const WHV_REGISTER_NAME, u32, *mut WHV_REGISTER_VALUE);
    set_registers = c"WHvSetVirtualProcessorRegisters"
        (Partition, u32, *const WHV_REGISTER_NAME, u32, *const WHV_REGISTER_VALUE);
    translate = c"WHvTranslateGva"
        (Partition, u32, u64, WHV_TRANSLATE_GVA_FLAGS, *mut WHV_TRANSLATE_GVA_RESULT, *mut u64);
    interrupt = c"WHvRequestInterrupt"(Partition, *const WHV_INTERRUPT_CONTROL, u32);
}

library! {
    Emulation, "WinHvEmulation.dll",
    create = c"WHvEmulatorCreateEmulator"(*const WHV_EMULATOR_CALLBACKS, *mut *mut c_void);
    delete = c"WHvEmulatorDestroyEmulator"(*const c_void);
    port = c"WHvEmulatorTryIoEmulation"(
        *const c_void, Context, *const WHV_VP_EXIT_CONTEXT,
        *const WHV_X64_IO_PORT_ACCESS_CONTEXT, *mut WHV_EMULATOR_STATUS
    );
    memory = c"WHvEmulatorTryMmioEmulation"(
        *const c_void, Context, *const WHV_VP_EXIT_CONTEXT,
        *const WHV_MEMORY_ACCESS_CONTEXT, *mut WHV_EMULATOR_STATUS
    );
}

fn check(status: Status, what: &str) -> Result<(), String> {
    match status {
        0.. => Ok(()),
        _ => Err(format!("{what}: error {status:08X}")),
    }
}

fn libraries() -> Result<(&'static Platform, &'static Emulation), String> {
    let both = Platform::get()
        .zip(Emulation::get())
        .filter(|(platform, _)| {
            let mut present = 0i32;
            let (code, place) = (WHvCapabilityCodeHypervisorPresent, &raw mut present);
            // SAFETY: this capability is a BOOL
            let status = unsafe { (platform.capability)(code, place.cast(), 4, null_mut()) };
            status >= 0 && present != 0
        });
    both.ok_or_else(|| {
        "Windows virtualization is unavailable. Turn on \"Windows Hypervisor Platform\" under \
         \"Turn Windows features on or off\", and restart the computer. Virtualization must be \
         on in its BIOS too."
            .into()
    })
}

/// The memory of this computer in bytes, if that is known
pub fn installed_memory() -> Option<u64> {
    use windows_sys::Win32::System::SystemInformation::{GlobalMemoryStatusEx, MEMORYSTATUSEX};
    let mut status = MEMORYSTATUSEX {
        dwLength: size_of::<MEMORYSTATUSEX>() as u32,
        ..Default::default()
    };
    // SAFETY: the structure is writable and says its size.
    let is_known = unsafe { GlobalMemoryStatusEx(&mut status) } != 0;
    is_known.then_some(status.ullTotalPhys)
}

/// Whether this computer can run machines, and what the user can do if not
pub fn available() -> Result<(), String> {
    libraries().map(|_| ())
}

/// The functions that [`cpuid::answer`] changes
const FUNCTIONS: [u32; 9] = [
    0,
    1,
    4,
    0xB,
    0x1F,
    0x8000_0001,
    0x8000_0008,
    0x8000_001D,
    0x8000_001E,
];

/// What guests that know Hyper-V may use of it: bits of `WHV_SYNTHETIC_PROCESSOR_FEATURES`.
/// Without the speed of the processor, which only Windows knows, Linux does not trust its
/// clock, and asks for the time at a port at each use. Windows as a guest stops with an error
/// when it may not rest, and without the timers it has a clock that interrupts often.
const ENLIGHTENMENTS: u64 = {
    const HYPERVISOR: u64 = 1;
    const INTERFACE: u64 = 1 << 1;
    const COUNTER: u64 = 1 << 3;
    const MESSAGES: u64 = 1 << 4;
    const TIMERS: u64 = 1 << 5;
    const HYPERCALLS: u64 = 1 << 7;
    const PROCESSOR_NUMBER: u64 = 1 << 8;
    const CLOCK_PAGE: u64 = 1 << 9;
    const REST: u64 = 1 << 10;
    const SPEEDS: u64 = 1 << 11;
    let clocks = COUNTER | MESSAGES | TIMERS | CLOCK_PAGE | SPEEDS;
    HYPERVISOR | INTERFACE | HYPERCALLS | PROCESSOR_NUMBER | REST | clocks
};

/// Those that this Windows has. Older ones have none, and guests do without.
fn enlightenments(platform: &Platform) -> Option<WHV_SYNTHETIC_PROCESSOR_FEATURES_BANKS> {
    let mut features = WHV_SYNTHETIC_PROCESSOR_FEATURES_BANKS {
        BanksCount: 1,
        ..Default::default()
    };
    let (place, size) = ((&raw mut features).cast(), size_of_val(&features) as u32);
    let code = WHvCapabilityCodeSyntheticProcessorFeaturesBanks;
    // SAFETY: this capability has that type, and all its bits are numbers.
    let has_all = unsafe {
        (platform.capability)(code, place, size, null_mut()) >= 0
            && features.Anonymous.AsUINT64[0] & ENLIGHTENMENTS == ENLIGHTENMENTS
    };
    features.BanksCount = 1;
    features.Anonymous.AsUINT64 = [ENLIGHTENMENTS];
    has_all.then_some(features)
}

/// The machine in Windows
struct Inner {
    platform: &'static Platform,
    partition: Partition,
    /// Goes after the partition
    memory: Memory,
}

impl Drop for Inner {
    fn drop(&mut self) {
        // SAFETY: the processors have a part in `self`, so they are gone.
        unsafe { (self.platform.delete)(self.partition) };
    }
}

impl Inner {
    /// # Safety
    /// `T` is the type that the property has.
    unsafe fn set<T>(
        &self,
        code: WHV_PARTITION_PROPERTY_CODE,
        value: &T,
        what: &str,
    ) -> Result<(), String> {
        let (place, size) = ((&raw const *value).cast(), size_of::<T>() as u32);
        check(
            (self.platform.set_property)(self.partition, code, place, size),
            what,
        )
    }
}

/// A machine: its memory, and the way for interrupts. The processors have a part in it each.
#[derive(Clone)]
pub struct Machine(Arc<Inner>);

impl Machine {
    /// A machine with its processors, which share the memory. `memory` has the address and
    /// the length of each piece. The first processor waits for [`Processor::start_at`], and
    /// the others for the first one to start them.
    pub fn new(processors: u32, memory: &[(u64, u64)]) -> Result<(Self, Vec<Processor>), String> {
        if !(1..=MAX_PROCESSORS).contains(&processors) {
            return Err(format!("a machine has 1 to {MAX_PROCESSORS} processors"));
        }
        let (platform, emulation) = libraries()?;
        let memory = Memory::new(memory)?;
        let mut partition = 0;
        // SAFETY: as documented, also below
        check(unsafe { (platform.create)(&mut partition) }, "new machine")?;
        let inner = Inner {
            platform,
            partition,
            memory,
        };
        // Stop for CPUID, and only for the functions that we change
        const STOP_FOR_CPUID: u64 = 1;
        // SAFETY: the values have the types of the properties.
        unsafe {
            inner.set(
                WHvPartitionPropertyCodeProcessorCount,
                &processors,
                "processors",
            )?;
            inner.set(
                WHvPartitionPropertyCodeExtendedVmExits,
                &STOP_FOR_CPUID,
                "CPUID",
            )?;
            inner.set(WHvPartitionPropertyCodeCpuidExitList, &FUNCTIONS, "CPUID")?;
            inner.set(
                WHvPartitionPropertyCodeLocalApicEmulationMode,
                &WHvX64LocalApicEmulationModeX2Apic,
                "local APIC",
            )?;
            if let Some(features) = enlightenments(platform) {
                inner.set(
                    WHvPartitionPropertyCodeSyntheticProcessorFeaturesBanks,
                    &features,
                    "clocks",
                )?;
            }
        }
        check(unsafe { (platform.setup)(partition) }, "machine")?;
        for piece in inner.memory.pieces() {
            let (start, flags) = (piece.start.as_ptr().cast(), 7);
            // SAFETY: the memory is there until the partition is gone, and nothing borrows it.
            let status =
                unsafe { (platform.map)(partition, start, piece.address, piece.length, flags) };
            const ONLY_ONE: Status = 0xC037_0008_u32 as i32;
            if status == ONLY_ONE {
                return Err(
                    "Another PC has the virtualization, and Windows has only one \
                            machine for each program. Close that PC, and try again."
                        .into(),
                );
            }
            check(status, "memory")?;
        }
        let machine = Self(Arc::new(inner));
        let mut processors = (0..processors)
            .map(|id| Processor::new(&machine, id, processors, emulation))
            .collect::<Result<Vec<_>, _>>()?;
        // The segment of a processor after a reset is at the end of the first 4 GB. Windows
        // puts it at the end of the first megabyte.
        processors[0].start(0xF000, 0xFFFF_0000, 0xFFF0)?;
        Ok((machine, processors))
    }

    pub fn memory(&self) -> &Memory {
        &self.0.memory
    }

    /// Send an interrupt to the processors that the message names.
    pub fn interrupt(&self, message: Message) -> Result<(), String> {
        let Message { address, data } = message;
        let bit = |value: u64, at: u32| value >> at & 1;
        // The kind, whether the destination is a set, and whether it is level triggered
        let kind = (data >> 8 & 7) as u64;
        let bits = kind | bit(address, 2) << 8 | bit(data.into(), 15) << 12;
        let control = WHV_INTERRUPT_CONTROL {
            _bitfield: bits,
            Destination: (address >> 12 & 0xFF) as u32,
            Vector: data & 0xFF,
        };
        let size = size_of_val(&control) as u32;
        // SAFETY: as documented
        let status = unsafe { (self.0.platform.interrupt)(self.0.partition, &control, size) };
        check(status, "interrupt")
    }

    /// The messages that the lines of an I/O APIC send. The end of those that are level
    /// triggered is reported with [`Devices::interrupt_done`]. Windows reports it for all
    /// that are, so there is nothing to do.
    pub fn set_lines(&self, _messages: &[Option<Message>; LINES]) -> Result<(), String> {
        Ok(())
    }
}

/// Ends [`Processor::run`], from any thread
#[derive(Clone)]
pub struct Stopper {
    machine: Weak<Inner>,
    id: u32,
    asked: Arc<AtomicBool>,
}

impl Stopper {
    /// The run ends, or the next one if there is none now.
    pub fn stop(&self) {
        if let Some(machine) = self.machine.upgrade() {
            self.asked.store(true, Ordering::SeqCst);
            // When the processor does not run, Windows ends its next run.
            // SAFETY: the partition is there as long as `machine`. A processor that is gone
            // is only an error.
            unsafe { (machine.platform.cancel)(machine.partition, self.id, 0) };
        }
    }
}

/// As Windows wants them
#[repr(C, align(16))]
struct Registers<const N: usize>([WHV_REGISTER_VALUE; N]);

fn value(value: u64) -> WHV_REGISTER_VALUE {
    let mut all = WHV_REGISTER_VALUE::default();
    all.Reg64 = value;
    all
}

/// One of the processors of a machine, for a thread of its own
pub struct Processor {
    machine: Arc<Inner>,
    id: u32,
    cores: u32,
    stopper: Stopper,
    emulation: &'static Emulation,
    emulator: *mut c_void,
}

// SAFETY: the emulator and the processor belong to the process, not to a thread, and only
// `self` uses them.
unsafe impl Send for Processor {}

impl Drop for Processor {
    fn drop(&mut self) {
        // SAFETY: nothing runs, as that borrows `self`.
        unsafe {
            (self.emulation.delete)(self.emulator);
            (self.machine.platform.delete_processor)(self.machine.partition, self.id);
        }
    }
}

impl Processor {
    fn new(
        machine: &Machine,
        id: u32,
        cores: u32,
        emulation: &'static Emulation,
    ) -> Result<Self, String> {
        let callbacks = WHV_EMULATOR_CALLBACKS {
            Size: size_of::<WHV_EMULATOR_CALLBACKS>() as u32,
            Reserved: 0,
            WHvEmulatorIoPortCallback: Some(access_port),
            WHvEmulatorMemoryCallback: Some(access_memory),
            WHvEmulatorGetVirtualProcessorRegisters: Some(get_registers),
            WHvEmulatorSetVirtualProcessorRegisters: Some(set_registers),
            WHvEmulatorTranslateGvaPage: Some(translate),
        };
        let machine = machine.0.clone();
        let (platform, partition) = (machine.platform, machine.partition);
        // SAFETY: as documented
        let status = unsafe { (platform.create_processor)(partition, id, 0) };
        check(status, "processor")?;
        let mut processor = Self {
            id,
            cores,
            stopper: Stopper {
                machine: Arc::downgrade(&machine),
                id,
                asked: Arc::default(),
            },
            machine,
            emulation,
            emulator: null_mut(),
        };
        // SAFETY: the callbacks have the types that Windows calls.
        let status = unsafe { (emulation.create)(&callbacks, &mut processor.emulator) };
        check(status, "instructions")?;
        Ok(processor)
    }

    pub fn stopper(&self) -> Stopper {
        self.stopper.clone()
    }

    fn set<const N: usize>(
        &self,
        names: [WHV_REGISTER_NAME; N],
        values: [WHV_REGISTER_VALUE; N],
    ) -> Result<(), String> {
        let (set, partition) = (self.machine.platform.set_registers, self.machine.partition);
        let values = Registers(values);
        // SAFETY: there are as many values as names
        let status = unsafe {
            set(
                partition,
                self.id,
                names.as_ptr(),
                N as u32,
                values.0.as_ptr(),
            )
        };
        check(status, "registers")
    }

    /// Start in real mode at the beginning of a page below 1 MB, as processors do that
    /// another one starts. Without it, the first one starts at the end of the first 4 GB,
    /// where the firmware of a PC is.
    pub fn start_at(&mut self, page: u8) -> Result<(), String> {
        self.start((page as u16) << 8, (page as u64) << 12, 0)
    }

    /// Real mode, at a place in a segment
    fn start(&mut self, selector: u16, base: u64, ip: u64) -> Result<(), String> {
        let (get, partition) = (self.machine.platform.registers, self.machine.partition);
        let mut code = Registers([value(0)]);
        let (name, place) = (WHvX64RegisterCs, code.0.as_mut_ptr());
        // SAFETY: there is room for the one register
        let status = unsafe { get(partition, self.id, &name, 1, place) };
        check(status, "registers")?;
        let mut code = code.0[0];
        code.Segment.Selector = selector;
        code.Segment.Base = base;
        let names = [
            WHvX64RegisterCs,
            WHvX64RegisterRip,
            WHvX64RegisterRflags,
            WHvX64RegisterRax,
            WHvX64RegisterRbx,
            WHvX64RegisterRcx,
            WHvX64RegisterRdx,
        ];
        // Bit 1 of the flags is always set.
        let [zero, ip, flags] = [0, ip, 2].map(value);
        self.set(names, [code, ip, flags, zero, zero, zero, zero])
    }

    /// Run the programs until there is a reason to stop. A processor that waits for an
    /// interrupt, or to be started, waits here and uses no time of the host.
    pub fn run(&mut self, devices: &dyn Devices) -> Result<Stop, String> {
        let mut exit = WHV_RUN_VP_EXIT_CONTEXT::default();
        let size = size_of_val(&exit) as u32;
        loop {
            if self.stopper.asked.swap(false, Ordering::SeqCst) {
                return Ok(Stop::Asked);
            }
            let (run, partition) = (self.machine.platform.run, self.machine.partition);
            // SAFETY: there is room for what the function writes
            let status = unsafe { run(partition, self.id, (&raw mut exit).cast(), size) };
            check(status, "run")?;
            #[allow(non_upper_case_globals)] // the names of Windows
            match exit.ExitReason {
                // When nobody has asked, it is left from a run that ended by itself.
                WHvRunVpExitReasonCanceled => {}
                WHvRunVpExitReasonX64ApicEoi => {
                    // SAFETY: the reason says that this is there.
                    let vector = unsafe { exit.Anonymous.ApicEoi.InterruptVector };
                    devices.interrupt_done(vector as u8);
                }
                WHvRunVpExitReasonMemoryAccess | WHvRunVpExitReasonX64IoPortAccess => {
                    self.emulate(&exit, devices)?
                }
                WHvRunVpExitReasonX64Cpuid => self.answer_cpuid(&exit)?,
                WHvRunVpExitReasonUnrecoverableException => return Ok(Stop::Reset),
                reason => {
                    let (code, ip) = (exit.VpContext.Cs.Base, exit.VpContext.Rip);
                    return Err(format!(
                        "the processor stopped with {reason:X} at {code:X}:{ip:X}"
                    ));
                }
            }
        }
    }

    /// Execute the instruction that reaches a device.
    fn emulate(&self, exit: &WHV_RUN_VP_EXIT_CONTEXT, devices: &dyn Devices) -> Result<(), String> {
        let work = Work {
            machine: &self.machine,
            id: self.id,
            devices,
        };
        let context = (&raw const work).cast();
        let mut result = WHV_EMULATOR_STATUS::default();
        let (emulator, place) = (self.emulator, &raw const exit.VpContext);
        // SAFETY: the reason says which part of the union is there. `work` is there during
        // the calls, and the callbacks use it as what it is.
        let (status, result) = unsafe {
            let status = if exit.ExitReason == WHvRunVpExitReasonMemoryAccess {
                let access = &raw const exit.Anonymous.MemoryAccess;
                (self.emulation.memory)(emulator, context, place, access, &mut result)
            } else {
                let access = &raw const exit.Anonymous.IoPortAccess;
                (self.emulation.port)(emulator, context, place, access, &mut result)
            };
            (status, result.AsUINT32)
        };
        check(status, "instruction")?;
        const DONE: u32 = 1;
        if result & DONE != 0 {
            return Ok(());
        }
        let (code, ip) = (exit.VpContext.Cs.Base, exit.VpContext.Rip);
        Err(format!(
            "Windows cannot execute the instruction at {code:X}:{ip:X} ({result:X})"
        ))
    }

    fn answer_cpuid(&self, exit: &WHV_RUN_VP_EXIT_CONTEXT) -> Result<(), String> {
        // SAFETY: the reason for the stop says that this is there.
        let access = unsafe { exit.Anonymous.CpuidAccess };
        let host = [
            access.DefaultResultRax,
            access.DefaultResultRbx,
            access.DefaultResultRcx,
            access.DefaultResultRdx,
        ];
        let (function, index) = (access.Rax as u32, access.Rcx as u32);
        let answer = cpuid::answer(function, index, host.map(|v| v as u32), self.id, self.cores);
        let [a, b, c, d] = answer.map(|v| value(v.into()));
        let length = exit.VpContext._bitfield & 15;
        let next = exit.VpContext.Rip.wrapping_add(length.into());
        let names = [
            WHvX64RegisterRax,
            WHvX64RegisterRbx,
            WHvX64RegisterRcx,
            WHvX64RegisterRdx,
            WHvX64RegisterRip,
        ];
        self.set(names, [a, b, c, d, value(next)])
    }
}

/// What the callbacks need, for one instruction
struct Work<'a> {
    machine: &'a Inner,
    id: u32,
    devices: &'a dyn Devices,
}

/// # Safety
/// Only for the callbacks, during [`Processor::emulate`].
unsafe fn work<'a>(context: Context) -> &'a Work<'a> {
    &*context.cast()
}

/// Both kinds of access have this for a write.
const WRITE: u8 = 1;

unsafe extern "system" fn access_port(
    context: Context,
    access: *mut WHV_EMULATOR_IO_ACCESS_INFO,
) -> Status {
    let access = &mut *access;
    let size = usize::from(access.AccessSize).min(4);
    let mut data = access.Data.to_le_bytes();
    let devices = work(context).devices;
    if access.Direction == WRITE {
        devices.write_port(access.Port, &data[..size]);
    } else {
        data = [0; 4];
        devices.read_port(access.Port, &mut data[..size]);
        access.Data = u32::from_le_bytes(data);
    }
    0
}

/// Any memory that the instruction uses, not only that of a device
unsafe extern "system" fn access_memory(
    context: Context,
    access: *mut WHV_EMULATOR_MEMORY_ACCESS_INFO,
) -> Status {
    let access = &mut *access;
    let size = usize::from(access.AccessSize).min(8);
    let (address, data) = (access.GpaAddress, &mut access.Data[..size]);
    let Work {
        machine, devices, ..
    } = work(context);
    if access.Direction == WRITE {
        if !machine.memory.write(address, data) {
            devices.write_memory(address, data);
        }
    } else if !machine.memory.read(address, data) {
        devices.read_memory(address, data);
    }
    0
}

unsafe extern "system" fn get_registers(
    context: Context,
    names: *const WHV_REGISTER_NAME,
    count: u32,
    values: *mut WHV_REGISTER_VALUE,
) -> Status {
    let Work { machine, id, .. } = work(context);
    (machine.platform.registers)(machine.partition, *id, names, count, values)
}

unsafe extern "system" fn set_registers(
    context: Context,
    names: *const WHV_REGISTER_NAME,
    count: u32,
    values: *const WHV_REGISTER_VALUE,
) -> Status {
    let Work { machine, id, .. } = work(context);
    (machine.platform.set_registers)(machine.partition, *id, names, count, values)
}

unsafe extern "system" fn translate(
    context: Context,
    address: u64,
    flags: WHV_TRANSLATE_GVA_FLAGS,
    code: *mut WHV_TRANSLATE_GVA_RESULT_CODE,
    physical: *mut u64,
) -> Status {
    let Work { machine, id, .. } = work(context);
    let mut result = WHV_TRANSLATE_GVA_RESULT::default();
    let translate = machine.platform.translate;
    let status = translate(
        machine.partition,
        *id,
        address,
        flags,
        &mut result,
        physical,
    );
    *code = result.ResultCode;
    status
}

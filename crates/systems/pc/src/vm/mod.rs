//! The processor of the host runs the programs of the PC, in a virtual machine.
//!
//! [`PcCpu`] stays in charge. A program in protected mode or virtual 8086 mode gets the
//! processor of the host for a millisecond at a time, with the same memory. When it needs
//! something of the machine, such as a port, the display memory or the BIOS, its state
//! comes back, and [`PcCpu`] executes that instruction as always. So the devices, the BIOS
//! and the save states know nothing of it, and the user can change between the two while
//! the PC runs. Programs in real mode are emulated: the built-in BIOS answers their
//! software interrupts itself.
//!
//! Time is that of the host here, not the number of clock cycles of the instructions.

use crate::cpu::PcCpu;
use emu_core::cpu_8086::{CpuState, FpuState, Memory8086};
use std::arch::x86_64::_rdtsc;
use std::sync::OnceLock;
use std::time::{Duration, Instant};

#[cfg(target_os = "linux")]
#[path = "kvm.rs"]
mod host;
#[cfg(windows)]
#[path = "whp.rs"]
mod host;
mod timer;

pub use host::available;
use host::Processor;

/// So much faster than the host does time go by for the PC while its processor works. The
/// rest of the time of a frame is for everything else: the devices, the picture, and the
/// parts that are emulated.
const HEAD_START: f64 = 1.5;

/// The time stamp counter of the host
fn now() -> u64 {
    // SAFETY: every 64-bit processor has it
    unsafe { _rdtsc() }
}

/// Clock cycles of the host in a microsecond
fn host_mhz() -> f64 {
    static MHZ: OnceLock<f64> = OnceLock::new();
    *MHZ.get_or_init(|| {
        let (begin, time) = (now(), Instant::now());
        std::thread::sleep(Duration::from_millis(20));
        (now() - begin) as f64 / time.elapsed().as_nanos() as f64 * 1000.0
    })
}

/// Clock speed of the processor that the PC sees: its time stamp counter is that of the host.
pub fn mhz() -> f64 {
    host_mhz() / HEAD_START
}

/// An instruction that uses a port
#[derive(Debug, Clone, Copy)]
struct Port {
    number: u16,
    size: u8,
    is_write: bool,
    eax: u32,
    ip: u32,
    length: u8,
    /// Whether the program takes an interrupt after it
    can_interrupt: bool,
}

/// An access to memory that is not RAM, when the emulator cannot execute its instruction
#[cfg(target_os = "linux")]
#[derive(Debug, Clone, Copy)]
struct Access {
    address: u32,
    size: usize,
    /// What the program writes
    data: Option<[u8; 8]>,
}

/// Why the processor of the host has stopped
#[derive(Debug, Clone, Copy)]
enum Stop {
    /// It has run for a while.
    Timer,
    Port(Port),
    /// Another instruction that the emulator has to execute
    Instruction,
    /// An access to memory that is not RAM, which the emulator has to execute
    Memory,
    /// Such an access that needs an answer first
    #[cfg(target_os = "linux")]
    Access(Access),
    Halt,
    CanInterrupt,
    /// A debug exception, with bits of DR6
    #[cfg(windows)]
    Debug(u32),
    /// A triple fault
    Shutdown,
}

/// The time since a start, and how much of it the devices know
struct Clock {
    start: u64,
    told: u32,
    /// Time stamp counter of the PC at the start
    first: u64,
    thread: ThreadTime,
}

/// Which part of the time was for the PC, and not for other programs of the host.
///
/// The host can take its processor away as soon as a run begins, and each stop takes it many
/// times longer when it is busy. If all of that counted, the next interrupt of the timer
/// would be there before the handler of the last one is done, and programs would never have
/// a turn: Windows 98 stood still while other programs kept the host busy.
struct ThreadTime {
    /// Clock cycles of the thread when they were last looked at
    at: u64,
    /// Time that was counted without a look since then
    unseen: u64,
}

impl ThreadTime {
    /// Shorter times count as they are: each look takes a while too. Longer ones have this
    /// much for the stop itself.
    const STOP_US: f64 = 50.0;

    /// The part of `passed` cycles that counts, when the thread has had a processor for
    /// `thread` cycles in all, and the program for `program` of them since the last look. 0
    /// if that is not known: only the time without the thread is left out then.
    fn part(&mut self, passed: u64, thread: u64, program: u64, stop: u64) -> u64 {
        let own = thread.saturating_sub(self.at + self.unseen);
        *self = Self {
            at: thread,
            unseen: 0,
        };
        let own = if program > 0 { program + stop } else { own };
        own.min(passed)
    }
}

impl Clock {
    fn passed(&self) -> u32 {
        // It can go back a little on another core.
        let passed = now().saturating_sub(self.start);
        passed.min(1 << 30) as u32
    }

    /// Tell the devices of the time since the last call, but at most `most_us`
    /// microseconds. When it was longer, the host has given its processor to another
    /// program. The PC stands still meanwhile, or drivers would find that their time is up.
    fn tell(&mut self, cpu: &mut PcCpu, most_us: f64) {
        self.tell_run(cpu, most_us, || 0);
    }

    /// The same after the program ran. `program_cycles` is asked how long, if need be.
    fn tell_run(&mut self, cpu: &mut PcCpu, most_us: f64, program_cycles: impl FnOnce() -> u64) {
        let most = (host_mhz() * most_us) as u32;
        let passed = self.passed().saturating_sub(self.told);
        let stop = (host_mhz() * ThreadTime::STOP_US) as u32;
        let own = if passed > stop {
            let (thread, program) = (host::thread_cycles(), program_cycles());
            self.thread
                .part(passed as u64, thread, program, stop as u64) as u32
        } else {
            self.thread.unseen += passed as u64;
            passed
        };
        let more = own.min(most);
        self.start += (passed - more) as u64;
        cpu.bus_mut().add_host_cycles(more);
        self.told += more;
        let stamp = self.first.wrapping_add(self.told as u64);
        cpu.set_time_stamp(cpu.time_stamp().max(stamp));
    }
}

/// The longest time that the program runs before the devices learn of it
const LONGEST_RUN_US: f64 = 2000.0;
/// The same for a few instructions in the emulator
const LONGEST_STEP_US: f64 = 20.0;

/// The devices learn of the time this often while the program uses their memory. Drivers
/// measure short delays with a timer there, and would wait for the next picture otherwise.
const DEVICE_STEP_US: f64 = 10.0;

/// Let the time that has passed reach the devices, if it is enough.
fn advance_devices(cpu: &mut PcCpu) {
    let bus = cpu.bus_mut();
    if bus.tick_due((mhz() * DEVICE_STEP_US) as u32) {
        bus.tick(0, (mhz() * 1_000_000.0) as u64);
    }
}

/// Going to the emulator and back takes about as long as this many instructions, which it
/// decodes one by one. So it waits this long for another access to the memory of a device.
const STEPS_WITHOUT_ACCESS: u32 = 400;
/// The same in clock cycles, when the code has been decoded in blocks
const CYCLES_WITHOUT_ACCESS: u32 = 3000;
/// Bytes that a program reads or writes there before the code is decoded in blocks
const ACCESSES_BEFORE_BLOCKS: u32 = 16;
/// Clock cycles of the emulator between two looks at the time
const BLOCK_CYCLES: u32 = 1000;
/// Instructions in real mode before the code of the program is decoded in blocks
const REAL_MODE_START: u32 = 2000;

/// So many reads of a port of the sound card with the same answer, and the program waits for
/// it to change.
const READS_BEFORE_WAITING: u32 = 16;
/// What one access to the ISA bus takes, in microseconds
const ISA_ACCESS_US: f64 = 1.0;

/// A program that reads a port of the sound card again and again. Some drivers wait for a
/// certain number of reads, such as that of Windows XP for the MIDI port: 65,536 times.
#[derive(Default)]
struct Waiting {
    port: u16,
    answer: u32,
    reads: u32,
}

impl Waiting {
    /// The sound card gave this answer. Whether the program waits
    fn read(&mut self, port: u16, answer: u32) -> bool {
        if (self.port, self.answer) != (port, answer) {
            *self = Self {
                port,
                answer,
                reads: 0,
            };
        }
        self.reads += 1;
        self.reads >= READS_BEFORE_WAITING
    }
}

pub struct Vm {
    processor: Processor,
    /// The memory that the processor has
    ram: u64,
    /// The FPU as the processor of the host last got it or gave it
    fpu: Option<FpuState>,
    /// The registers for the types of memory, in the same way. A program changes them without
    /// a stop.
    memory_types: Option<[u64; 29]>,
    /// The FPU registers of the program are in the processor of the host.
    has_fpu: bool,
    /// The program has written to memory, and the emulator does not know where.
    has_written: bool,
    /// Instructions emulated since the last time in protected mode
    in_real_mode: u32,
    /// The program uses the memory of devices so much that the emulator goes on with it in
    /// the next run: the clock cycles since the last time
    unused_cycles: Option<u32>,
    waiting: Waiting,
}

impl Vm {
    /// The error is for the user.
    pub fn new() -> Result<Self, String> {
        host_mhz();
        let mut processor = Processor::new()?;
        processor.claim_memory()?;
        Ok(Self {
            processor,
            ram: u64::MAX,
            fpu: None,
            memory_types: None,
            has_fpu: false,
            has_written: true,
            in_real_mode: 0,
            unused_cycles: None,
            waiting: Waiting::default(),
        })
    }

    /// Run the program for about `budget` cycles of [`mhz`], and tell the devices of the
    /// time. Returns the cycles that went by. After an error the program can go on in the
    /// emulator.
    pub fn run(&mut self, cpu: &mut PcCpu, budget: u32) -> (u32, Result<(), String>) {
        let mut clock = Clock {
            start: now(),
            told: 0,
            first: cpu.time_stamp(),
            thread: ThreadTime {
                at: host::thread_cycles(),
                unseen: 0,
            },
        };
        let result = if cpu.can_leave() {
            match self.unused_cycles.take() {
                None => self.run_outside(cpu, budget, &mut clock),
                unused => {
                    self.emulate_accesses(cpu, budget, &mut clock, unused);
                    Ok(())
                }
            }
        } else {
            self.emulate(cpu, &clock);
            Ok(())
        };
        clock.tell(cpu, LONGEST_RUN_US);
        (clock.told, result)
    }

    /// Everything that is still in the processor of the host goes to the emulator, which can
    /// then go on alone.
    pub fn leave(&mut self, cpu: &mut PcCpu) {
        self.fetch_fpu(cpu);
        if std::mem::take(&mut self.has_written) {
            cpu.cpu.memory_was_written();
        }
    }

    /// Bring the FPU registers to the emulator, and the types of memory.
    pub fn fetch_fpu(&mut self, cpu: &mut PcCpu) {
        if std::mem::take(&mut self.has_fpu) {
            match self.processor.fpu_state() {
                Ok(state) => {
                    cpu.cpu.set_fpu_state(&state);
                    self.fpu = Some(state);
                }
                Err(_) => self.fpu = None,
            }
            if self.memory_types.is_some() {
                self.memory_types = self.processor.memory_types().ok();
                if let Some(types) = &self.memory_types {
                    cpu.cpu.set_memory_types(types);
                }
            }
        }
    }

    fn enter(&mut self, cpu: &mut PcCpu, state: &mut CpuState) -> Result<(), String> {
        let ram = cpu.bus().ram_id();
        if ram != self.ram {
            // A new machine, so that nothing is left of the memory from before
            if self.ram != u64::MAX {
                self.fetch_fpu(cpu);
                self.processor = Processor::new()?;
                self.fpu = None;
                self.memory_types = None;
            }
            for (memory, address, length) in cpu.bus_mut().ram_for_vm() {
                // SAFETY: the memory of another machine has another id, and this one does
                // not run then. The emulator does nothing during `Processor::run`.
                unsafe { self.processor.map(memory, address, length)? };
            }
            // Another model is in another machine.
            self.processor
                .set_cpuid(&[0, 1, 2].map(|function| cpu.cpu.cpuid(function)))?;
            self.ram = ram;
        }
        *state = cpu.cpu.state();
        let has_interrupt = cpu.bus().pic.interrupt_pending();
        self.processor.set_state(state, has_interrupt)?;
        if !self.has_fpu {
            let fpu = cpu.cpu.fpu_state();
            if self.fpu != Some(fpu) {
                self.processor.set_fpu_state(&fpu)?;
                self.fpu = Some(fpu);
            }
            let types = cpu.cpu.memory_types();
            if let Some(types) = types.filter(|_| self.memory_types != types) {
                // The processor of another computer may refuse those of a save state. The
                // emulator keeps them then.
                let is_set = self.processor.set_memory_types(&types).is_ok();
                self.memory_types = is_set.then_some(types);
            }
            self.has_fpu = true;
        }
        self.has_written = true;
        self.in_real_mode = 0;
        Ok(())
    }

    fn run_outside(
        &mut self,
        cpu: &mut PcCpu,
        budget: u32,
        clock: &mut Clock,
    ) -> Result<(), String> {
        let mut state = CpuState::default();
        loop {
            self.enter(cpu, &mut state)?;
            let stop = self.run_until_stop(cpu, budget, clock);
            self.processor.state(&mut state)?;
            cpu.cpu.set_state(&state);
            let stop = stop?;
            cpu.after_ports();
            if matches!(stop, Stop::Port(_)) && self.waiting.reads >= READS_BEFORE_WAITING {
                // The emulator does such a loop too, and it gets the code in blocks at once.
                self.waiting.reads = 0;
                self.leave(cpu);
                self.emulate_accesses(cpu, budget, clock, Some(0));
                return Ok(());
            }
            match stop {
                Stop::Timer | Stop::CanInterrupt | Stop::Port(_) => return Ok(()),
                Stop::Halt => {
                    cpu.cpu.stop_at_hlt();
                    return Ok(());
                }
                Stop::Shutdown => {
                    cpu.cpu.shut_down();
                    return Ok(());
                }
                #[cfg(windows)]
                Stop::Debug(reasons) => cpu.cpu.debug_exception(reasons),
                Stop::Instruction => {
                    cpu.step();
                }
                // Those have been answered already.
                #[cfg(target_os = "linux")]
                Stop::Access(_) => {}
                Stop::Memory => self.emulate_accesses(cpu, budget, clock, None),
            }
            clock.tell(cpu, LONGEST_RUN_US);
            advance_devices(cpu);
            if clock.told >= budget || !cpu.can_leave() || cpu.bus().wants_attention() {
                return Ok(());
            }
        }
    }

    /// Emulate the program for as long as it uses the memory of devices often, or the ports
    /// of the sound card. Drivers do so in loops, and each stop of the processor of the host
    /// takes much longer.
    ///
    /// Such a loop lasts longer than a run does, which ends with the next interrupt. The
    /// next one goes on with the loop, and with the code that has been decoded. It gets the
    /// clock cycles since the last access.
    fn emulate_accesses(
        &mut self,
        cpu: &mut PcCpu,
        budget: u32,
        clock: &mut Clock,
        unused_cycles: Option<u32>,
    ) {
        self.fetch_fpu(cpu);
        let first = cpu.bus().device_accesses();
        let mut last = first;
        let mut in_blocks = unused_cycles.is_some();
        let mut unused = unused_cycles.unwrap_or(0);
        let mut isa_free = 0;
        loop {
            let start = now();
            let mut cycles = 0;
            if in_blocks {
                cycles = cpu.run(BLOCK_CYCLES);
            }
            if cycles == 0 {
                cpu.step();
                cycles = 1;
            }
            // Drivers use the time of the bus for short waits.
            let sound = cpu.bus_mut().take_sound_accesses();
            if sound != 0 {
                let time = (host_mhz() * ISA_ACCESS_US) as u64 * sound as u64;
                isa_free = start.max(isa_free) + time;
                while now() < isa_free {
                    std::hint::spin_loop();
                }
            }
            clock.tell(cpu, LONGEST_STEP_US);
            advance_devices(cpu);
            let accesses = cpu.bus().device_accesses();
            unused = if accesses == last { unused + cycles } else { 0 };
            last = accesses;
            if clock.told >= budget || !cpu.can_leave() || cpu.bus().wants_attention() {
                self.unused_cycles = in_blocks.then_some(unused);
                return;
            }
            if !in_blocks && accesses.wrapping_sub(first) >= ACCESSES_BEFORE_BLOCKS {
                // The code that was decoded before is worth nothing now.
                self.leave(cpu);
                in_blocks = true;
            }
            let limit = match in_blocks {
                true => CYCLES_WITHOUT_ACCESS,
                false => STEPS_WITHOUT_ACCESS,
            };
            if unused >= limit {
                return;
            }
        }
    }

    /// Run the program, and answer accesses to ports meanwhile.
    fn run_until_stop(
        &mut self,
        cpu: &mut PcCpu,
        budget: u32,
        clock: &mut Clock,
    ) -> Result<Stop, String> {
        let slice = budget.min((host_mhz() * 200.0) as u32);
        let mut notifies = cpu.bus().pic.interrupt_pending();
        loop {
            let stop = self.processor.run()?;
            clock.tell_run(cpu, LONGEST_RUN_US, || {
                (self.processor.run_time_since_last() as f64 * host_mhz() / 10.0) as u64
            });
            let port = match stop {
                // Meant for the time before
                Stop::Timer if clock.told < slice => continue,
                Stop::Port(port) if host::CAN_REFUSE_PORTS && port.changes_machine() => {
                    return Ok(Stop::Instruction);
                }
                Stop::Port(port) => port,
                #[cfg(target_os = "linux")]
                Stop::Access(access) => {
                    self.processor.after_access(access.answer(cpu));
                    if self.processor.finish_access()? {
                        return Ok(Stop::Memory);
                    }
                    continue;
                }
                other => return Ok(other),
            };
            let bus = cpu.bus_mut();
            let Port { number, eax, .. } = port;
            let accesses = bus.device_accesses();
            let value = match (port.is_write, port.size) {
                (false, 1) => Some(eax & !0xFF | bus.io_read(number) as u32),
                (false, 2) => Some(eax & !0xFFFF | bus.io_read_word(number) as u32),
                (false, _) => Some(bus.io_read_dword(number)),
                (true, size) => {
                    match size {
                        1 => bus.io_write(number, eax as u8),
                        2 => bus.io_write_word(number, eax as u16),
                        _ => bus.io_write_dword(number, eax),
                    }
                    None
                }
            };
            let next = port.ip.wrapping_add(port.length as u32);
            self.processor.after_port(next, value)?;
            if bus.device_accesses() != accesses {
                match value.filter(|_| port.size == 1) {
                    Some(value) if self.waiting.read(number, value & 0xFF) => {
                        if self.processor.finish_access()? {
                            return Ok(stop);
                        }
                        continue;
                    }
                    Some(_) => {}
                    None => self.waiting.reads = 0,
                }
            }
            if clock.told >= budget || port.changes_machine() {
                if self.processor.finish_access()? {
                    return Ok(stop);
                }
                continue;
            }
            if cpu.bus().pic.interrupt_pending() {
                if port.can_interrupt && self.processor.finish_access()? {
                    return Ok(stop);
                }
                if !notifies {
                    self.processor.notify()?;
                    notifies = true;
                }
            }
        }
    }

    /// Real mode, and the few instructions that need the emulator
    fn emulate(&mut self, cpu: &mut PcCpu, clock: &Clock) {
        self.fetch_fpu(cpu);
        let limit = (host_mhz() * 50.0) as u32;
        while clock.passed() < limit {
            let mut cycles = 0;
            if self.has_written {
                // The code that was decoded before is worth nothing now. Programs that go
                // to real mode for a moment do not need new.
                if self.in_real_mode >= REAL_MODE_START {
                    self.leave(cpu);
                }
                self.in_real_mode += 1;
            } else {
                cycles = cpu.run(10_000);
            }
            if cycles == 0 {
                cpu.step();
            }
            if cpu.can_leave() || cpu.is_halted() || cpu.bus().wants_attention() {
                return;
            }
        }
    }
}

#[cfg(target_os = "linux")]
impl Access {
    /// Do it byte by byte, as the emulator does. Returns what was read.
    fn answer(&self, cpu: &mut PcCpu) -> [u8; 8] {
        let bus = cpu.bus_mut();
        let mut read = [0; 8];
        for (i, byte) in read.iter_mut().enumerate().take(self.size) {
            let address = self.address.wrapping_add(i as u32);
            match self.data {
                Some(data) => bus.write(address, data[i]),
                None => *byte = bus.read(address),
            }
        }
        read
    }
}

impl Port {
    /// The keyboard controller, port 92h, the power management and the reset register can
    /// change the memory map, stop the processor or start its system management mode.
    fn changes_machine(&self) -> bool {
        self.is_write
            && matches!(
                self.number,
                0x60 | 0x64 | 0x92 | 0xB2 | 0xB3 | 0xCF8..=0xCFF
            )
    }
}

#[cfg(test)]
mod tests;

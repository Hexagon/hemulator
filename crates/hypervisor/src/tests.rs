//! Small programs on the processors of the host. Where it has no virtual machines
//! they are left out, and say so.

use super::*;
use std::sync::{Mutex, MutexGuard, PoisonError};
use std::thread;
use std::time::{Duration, Instant};

/// Where the programs are: the page that they start at
const PAGE: u8 = 8;
/// Programs write here when they are ready for what the test does next, or done.
const SIGNAL: u16 = 0x90;
/// Two variables of the programs
const COUNTER: u64 = 0x1000;
const ARRIVED: u64 = 0x1004;

// The code is from real mode, at the beginning of a segment.
macro_rules! program {
    ($name:ident, $($line:literal)+) => {{
        mod code {
        std::arch::global_asm!(
            ".pushsection .rodata",
            concat!(".globl ", stringify!($name)),
            concat!(".globl ", stringify!($name), "_end"),
            concat!(stringify!($name), ":"),
            ".code16",
            $($line,)+
            ".code64",
            concat!(stringify!($name), "_end:"),
            ".popsection",
        );
        }
        extern "C" {
            #[link_name = stringify!($name)]
            static FIRST: u8;
            #[link_name = concat!(stringify!($name), "_end")]
            static END: u8;
        }
        // SAFETY: the two are the beginning and the end of the same code.
        unsafe {
            let (first, end) = (&raw const FIRST, &raw const END);
            std::slice::from_raw_parts(first, end.offset_from(first) as usize)
        }
    }};
}

#[derive(Debug, Clone, PartialEq, Eq)]
enum Event {
    Port(u16, Vec<u8>),
    Memory(u64, Vec<u8>),
    Done(u8),
}

/// Notes what the programs write. Reading gives the lowest bits of the address, and what
/// was read before counts too.
#[derive(Default)]
struct Recorder {
    events: Mutex<Vec<Event>>,
    reads: Mutex<u8>,
}

impl Recorder {
    fn events(&self) -> Vec<Event> {
        self.events.lock().unwrap().clone()
    }

    /// How often programs have given the signal
    fn signals(&self) -> usize {
        let is_signal = |e: &&Event| matches!(e, Event::Port(SIGNAL, _));
        self.events.lock().unwrap().iter().filter(is_signal).count()
    }

    fn answer(&self, address: u8, data: &mut [u8]) {
        let mut reads = self.reads.lock().unwrap();
        for (i, byte) in data.iter_mut().enumerate() {
            *byte = address + i as u8 + 0x10 * *reads;
        }
        *reads += 1;
    }
}

impl Devices for Recorder {
    fn read_port(&self, port: u16, data: &mut [u8]) {
        self.answer(port as u8, data);
    }

    fn write_port(&self, port: u16, data: &[u8]) {
        let event = Event::Port(port, data.to_vec());
        self.events.lock().unwrap().push(event);
    }

    fn read_memory(&self, address: u64, data: &mut [u8]) {
        self.answer(address as u8, data);
    }

    fn write_memory(&self, address: u64, data: &[u8]) {
        let event = Event::Memory(address, data.to_vec());
        self.events.lock().unwrap().push(event);
    }

    fn interrupt_done(&self, vector: u8) {
        self.events.lock().unwrap().push(Event::Done(vector));
    }
}

/// Windows lets a program have one machine at a time.
fn only_one() -> MutexGuard<'static, ()> {
    static ONE: Mutex<()> = Mutex::new(());
    ONE.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A machine with a program, and `work` beside it. Then all processors are stopped. None if
/// this computer has no virtual machines.
fn run(program: &[u8], processors: u32, work: impl FnOnce(&Machine, &Recorder)) -> Option<Machine> {
    if let Err(problem) = available() {
        eprintln!("left out: {problem}");
        return None;
    }
    // Below the display memory, and a piece above 4 GB
    let memory = [(0, 0xA_0000), (1 << 32, 1 << 20)];
    let _one = only_one();
    let (machine, mut all) = Machine::new(processors, &memory).unwrap();
    assert!(machine.memory().write((PAGE as u64) << 12, program));
    all[0].start_at(PAGE).unwrap();
    let stoppers: Vec<_> = all.iter().map(Processor::stopper).collect();
    let recorder = Recorder::default();
    thread::scope(|scope| {
        let runs: Vec<_> = all
            .iter_mut()
            .map(|processor| scope.spawn(|| processor.run(&recorder)))
            .collect();
        work(&machine, &recorder);
        stoppers.iter().for_each(Stopper::stop);
        for run in runs {
            assert_eq!(run.join().unwrap(), Ok(Stop::Asked));
        }
    });
    Some(machine)
}

/// Wait until programs have given the signal `count` times.
fn wait_for(recorder: &Recorder, count: usize) {
    wait_until(recorder, || recorder.signals() >= count);
}

fn wait_until(recorder: &Recorder, is_done: impl Fn() -> bool) {
    let start = Instant::now();
    while !is_done() {
        let waited = start.elapsed();
        assert!(waited < Duration::from_secs(20), "{:X?}", recorder.events());
        thread::sleep(Duration::from_millis(1));
    }
}

fn read(machine: &Machine, address: u64) -> u32 {
    let mut data = [0; 4];
    assert!(machine.memory().read(address, &mut data));
    u32::from_le_bytes(data)
}

#[test]
fn ports_and_memory_of_devices() {
    let program = program!(
        hypervisor_ports,
        "xor ax, ax"
        "mov es, ax"
        "mov ax, 0xC000"
        "mov ds, ax"
        "mov al, 0x12"
        "out 0x40, al"
        "mov ax, 0x3456"
        "out 0x42, ax"
        "in eax, 0x44"
        "mov es:[0x1000], eax"
        // Three words at once
        "mov di, 0x1004"
        "mov cx, 3"
        "mov dx, 0x46"
        "cld"
        "rep insw"
        "mov eax, [0x18]"
        "mov [0x20], eax"
        "mov byte ptr [0x24], 0x99"
        "out 0x90, al"
        "2: hlt"
        "jmp 2b"
    );
    let machine = run(program, 1, |_, recorder| {
        wait_for(recorder, 1);
        let port = |port, data: &[u8]| Event::Port(port, data.to_vec());
        let memory = |address, data: &[u8]| Event::Memory(address, data.to_vec());
        let expected = [
            port(0x40, &[0x12]),
            port(0x42, &[0x56, 0x34]),
            memory(0xC_0020, &[0x58, 0x59, 0x5A, 0x5B]),
            memory(0xC_0024, &[0x99]),
            port(SIGNAL, &[0x58]),
        ];
        assert_eq!(recorder.events(), expected);
    });
    if let Some(machine) = machine {
        assert_eq!(read(&machine, 0x1000), 0x4746_4544);
        assert_eq!(read(&machine, 0x1004), 0x6766_5756);
        assert_eq!(read(&machine, 0x1008), 0x7776);
    }
}

/// The first processor starts the others, and all add to the same number.
#[test]
fn processors_start_each_other() {
    let program = program!(
        hypervisor_start,
        "xor ax, ax"
        "mov ds, ax"
        // x2APIC mode, where the registers of the local APIC are model-specific ones
        "mov ecx, 0x1B"
        "rdmsr"
        "or eax, 0xC00"
        "wrmsr"
        // Bit 8: this is the first processor.
        "test ah, 1"
        "jz 2f"
        // To all others: wait for a start (INIT), and start at the page of this code
        "mov ecx, 0x830"
        "xor edx, edx"
        "mov eax, 0xC4500"
        "wrmsr"
        "mov eax, 0xC4600"
        "mov bx, cs"
        "mov al, bh"
        "wrmsr"
        "2: mov cx, 50000"
        "3: lock inc dword ptr [0x1000]"
        "loop 3b"
        "lock inc dword ptr [0x1004]"
        // Its number, as CPUID has it
        "mov eax, 1"
        "cpuid"
        "shr ebx, 24"
        "mov al, bl"
        "out 0x90, al"
        "4: hlt"
        "jmp 4b"
    );
    const PROCESSORS: u32 = 4;
    let machine = run(program, PROCESSORS, |_, recorder| {
        wait_for(recorder, PROCESSORS as usize);
        let mut numbers = recorder.events();
        numbers.sort_by_key(|event| format!("{event:?}"));
        let expected: Vec<_> = (0..4).map(|id| Event::Port(SIGNAL, vec![id])).collect();
        assert_eq!(numbers, expected);
    });
    if let Some(machine) = machine {
        assert_eq!(read(&machine, COUNTER), PROCESSORS * 50_000);
        assert_eq!(read(&machine, ARRIVED), PROCESSORS);
    }
}

/// A message takes the processor that it names out of its wait.
#[test]
fn messages_become_interrupts() {
    let program = program!(
        hypervisor_messages,
        "xor ax, ax"
        "mov ds, ax"
        "mov ss, ax"
        "mov sp, 0x7000"
        "mov ecx, 0x1B"
        "rdmsr"
        "or eax, 0xC00"
        "wrmsr"
        "test ah, 1"
        "jz 2f"
        "mov ecx, 0x830"
        "xor edx, edx"
        "mov eax, 0xC4500"
        "wrmsr"
        "mov eax, 0xC4600"
        "mov bx, cs"
        "mov al, bh"
        "wrmsr"
        // A stack of its own
        "mov sp, 0x6000"
        // Vector 40h gets the address after the call. Then turn the local APIC on.
        "2: call 3f"
        // The interrupt: tell which processor has it, and that it is done
        "mov ecx, 0x802"
        "rdmsr"
        "out 0x91, al"
        "mov ecx, 0x80B"
        "xor eax, eax"
        "xor edx, edx"
        "wrmsr"
        "iret"
        "3: pop ax"
        "mov [0x100], ax"
        "mov [0x102], cs"
        "mov ecx, 0x80F"
        "xor edx, edx"
        "mov eax, 0x1FF"
        "wrmsr"
        "out 0x90, al"
        "sti"
        "4: hlt"
        "jmp 4b"
    );
    run(program, 2, |machine, recorder| {
        wait_for(recorder, 2);
        for (i, processor) in [1, 0, 1, 1].into_iter().enumerate() {
            let message = Message {
                address: 0xFEE0_0000 | processor << 12,
                data: 0x40,
            };
            machine.interrupt(message).unwrap();
            wait_until(recorder, || recorder.events().len() >= 3 + i);
            let last = recorder.events().pop();
            assert_eq!(last, Some(Event::Port(0x91, vec![processor as u8])));
        }

        // Level triggered, as an I/O APIC sends it: its end is reported. An edge is not.
        let message = Message {
            address: 0xFEE0_1000,
            data: 0xC040,
        };
        let mut lines = [None; LINES];
        lines[10] = Some(message);
        machine.set_lines(&lines).unwrap();
        for _ in 0..2 {
            let before = recorder.events().len();
            machine.interrupt(message).unwrap();
            wait_until(recorder, || recorder.events().len() >= before + 2);
            let expected = [Event::Port(0x91, vec![1]), Event::Done(0x40)];
            assert_eq!(recorder.events()[before..], expected);
        }
    });
}

#[test]
fn a_stop_is_not_lost() {
    let program = program!(hypervisor_forever, "2: jmp 2b");
    // All the work is to stop it, so it comes before, at or after the start.
    for _ in 0..50 {
        run(program, 2, |_, _| {});
    }
}

/// Without interrupts, and with an exception that has no handler, the processor gives up.
#[test]
fn giving_up_is_a_reset() {
    let program = program!(
        hypervisor_fault,
        "push 0"
        "push 0"
        "mov bp, sp"
        "lidt [bp]"
        "ud2"
    );
    if let Err(problem) = available() {
        eprintln!("left out: {problem}");
        return;
    }
    let _one = only_one();
    let (machine, mut all) = Machine::new(1, &[(0, 0x1_0000)]).unwrap();
    assert!(machine.memory().write((PAGE as u64) << 12, program));
    all[0].start_at(PAGE).unwrap();
    assert_eq!(all[0].run(&Recorder::default()), Ok(Stop::Reset));
}

#[test]
fn wrong_machines_are_refused() {
    for processors in [0, MAX_PROCESSORS + 1] {
        assert!(Machine::new(processors, &[(0, 0x1000)]).is_err());
    }
}

//! Start a Linux kernel with two processors, as far as its first program.
//!
//! The kernel is not here: `HEMU_TEST_KERNEL` is the path of one, such as `/boot/vmlinuz` of
//! a computer with Linux. Without it, the test is left out.
//!
//! The machine is the least that Linux wants: a serial port, the interrupt controller, the
//! timers that it measures its clock with, and ACPI tables that say so.
//!
//! References: "The Linux/x86 Boot Protocol", docs.kernel.org; ACPI specification 6.5,
//! chapters 5 and 20.

#![cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]

use emu_core::io_apic::{self, IoApic};
use emu_core::piix4_power::PowerManagement;
use emu_core::pit_8254::Pit8254;
use emu_core::uart_8250::{Uart8250, UartModel};
use emu_hypervisor::{available, Devices, Machine, Memory, Message, Processor, Stop, Stopper};
use std::sync::{Arc, Mutex};
use std::thread;
use std::time::{Duration, Instant};

const PROCESSORS: u32 = 2;
const MEMORY: u64 = 512 << 20;

// Where things are in the memory
const DESCRIPTORS: u64 = 0x7000;
const START: u64 = 0x8000;
const PARAMETERS: u64 = 0x1_0000;
const COMMAND_LINE: u64 = 0x2_0000;
const TABLES: u64 = 0xE_0000;
const KERNEL: u64 = 0x10_0000;
const FILES: u64 = 256 << 20;

const IO_APIC: u64 = 0xFEC0_0000;
const POWER: u16 = 0x600;
const POWER_INTERRUPT: u8 = 9;

// To protected mode, and into the kernel
std::arch::global_asm!(
    ".pushsection .rodata",
    ".globl linux_start, linux_start_end",
    "linux_start:",
    ".code16",
    "cli",
    "xorw %ax, %ax",
    "movw %ax, %ds",
    "lgdtl 0x7000",
    "movl %cr0, %eax",
    "orb $1, %al",
    "movl %eax, %cr0",
    "ljmpl $0x10, $0x8020",
    ".org linux_start + 0x20",
    ".code32",
    "movl $0x18, %eax",
    "movl %eax, %ds",
    "movl %eax, %es",
    "movl %eax, %ss",
    "movl $0x10000, %esi",
    "xorl %ebp, %ebp",
    "xorl %edi, %edi",
    "xorl %ebx, %ebx",
    "movl $0x100000, %eax",
    "jmpl *%eax",
    ".code64",
    "linux_start_end:",
    ".popsection",
    options(att_syntax)
);

// The first program of Linux: say hello from each processor, and turn the computer off.
std::arch::global_asm!(
    ".pushsection .rodata",
    ".globl linux_init, linux_init_end",
    "linux_init:",
    "xor ebx, ebx",
    "2:",
    // sched_setaffinity(0, 8, a set with this processor)
    "mov ecx, ebx",
    "mov eax, 1",
    "shl rax, cl",
    "push rax",
    "xor edi, edi",
    "mov esi, 8",
    "mov rdx, rsp",
    "mov eax, 203",
    "syscall",
    "pop rcx",
    "test rax, rax",
    "js 3f",
    // getcpu(where, 0, 0)
    "push 0",
    "mov rdi, rsp",
    "xor esi, esi",
    "xor edx, edx",
    "mov eax, 309",
    "syscall",
    "pop rax",
    // write(1, text, 13)
    "add al, 48",
    "sub rsp, 16",
    "lea rsi, [rip + 4f]",
    "mov rcx, [rsi]",
    "mov [rsp], rcx",
    "mov ecx, [rsi + 8]",
    "mov [rsp + 8], ecx",
    "mov byte ptr [rsp + 12], 10",
    "mov [rsp + 11], al",
    "mov rsi, rsp",
    "mov edi, 1",
    "mov edx, 13",
    "mov eax, 1",
    "syscall",
    "add rsp, 16",
    "inc ebx",
    "cmp ebx, 8",
    "jb 2b",
    // Give the text a second: nanosleep
    "3: push 0",
    "push 1",
    "mov rdi, rsp",
    "xor esi, esi",
    "mov eax, 35",
    "syscall",
    // reboot(..., power off)
    "mov edi, 0xFEE1DEAD",
    "mov esi, 672274793",
    "mov edx, 0x4321FEDC",
    "mov eax, 169",
    "syscall",
    "5: jmp 5b",
    "4: .ascii \"hello from 0\"",
    "linux_init_end:",
    ".popsection",
);

extern "C" {
    static linux_start: u8;
    static linux_start_end: u8;
    static linux_init: u8;
    static linux_init_end: u8;
}

/// The code between two labels
macro_rules! code {
    ($first:ident, $end:ident) => {
        // SAFETY: the two are the beginning and the end of the same code.
        unsafe {
            let (first, end) = (&raw const $first, &raw const $end);
            std::slice::from_raw_parts(first, end.offset_from(first) as usize)
        }
    };
}

/// Little-endian numbers after each other
fn numbers<const N: usize>(values: [u32; N]) -> Vec<u8> {
    values
        .iter()
        .flat_map(|value| value.to_le_bytes())
        .collect()
}

/// A program for Linux, as an ELF file with one segment
fn program(code: &[u8]) -> Vec<u8> {
    const ADDRESS: u64 = 0x40_0000;
    const HEADERS: u64 = 0x78;
    let mut file = b"\x7FELF\x02\x01\x01".to_vec();
    file.resize(16, 0);
    // A program for x86-64
    file.extend([2, 0, 62, 0, 1, 0, 0, 0]);
    for value in [ADDRESS + HEADERS, 64, 0] {
        file.extend(value.to_le_bytes());
    }
    file.extend([0, 0, 0, 0, 64, 0, 56, 0, 1, 0, 0, 0, 0, 0, 0, 0]);
    // Load it, to read and execute
    file.extend(numbers([1, 5]));
    let length = HEADERS + code.len() as u64;
    for value in [0, ADDRESS, ADDRESS, length, length, 0x1000] {
        file.extend(value.to_le_bytes());
    }
    assert_eq!(file.len() as u64, HEADERS);
    file.extend(code);
    file
}

/// An archive with the program as `/init`, in the format "newc" of cpio
fn files(init: &[u8]) -> Vec<u8> {
    let mut archive = Vec::new();
    for (name, mode, data) in [("init", 0o100755, init), ("TRAILER!!!", 0, &[])] {
        archive.extend(b"070701");
        let (size, name_size) = (data.len() as u32, name.len() as u32 + 1);
        for value in [1, mode, 0, 0, 1, 0, size, 0, 0, 0, 0, name_size, 0] {
            archive.extend(format!("{value:08X}").into_bytes());
        }
        for part in [name.as_bytes(), &[0], &[], data] {
            // The name and the data end at a multiple of 4.
            if part.is_empty() || part == data {
                archive.resize(archive.len().next_multiple_of(4), 0);
            }
            archive.extend(part);
        }
        archive.resize(archive.len().next_multiple_of(4), 0);
    }
    archive
}

/// ACPI tables, and what is in them
mod acpi {
    use super::*;

    /// The length of a part of the machine language, with itself
    fn with_length(content: &[u8]) -> Vec<u8> {
        let length = content.len();
        let mut all = match length {
            ..0x3F => vec![length as u8 + 1],
            _ => vec![0x40 | (length + 2) as u8 & 15, ((length + 2) >> 4) as u8],
        };
        all.extend(content);
        all
    }

    fn block(start: &[u8], content: &[&[u8]]) -> Vec<u8> {
        [start, &with_length(&content.concat())].concat()
    }

    /// The serial port, and how to turn the machine off
    fn devices() -> Vec<u8> {
        let ports = [0x47, 1, 0xF8, 3, 0xF8, 3, 1, 8];
        // An edge on line 4, for this device alone
        let interrupt = [0x89, 6, 0, 3, 1, 4, 0, 0, 0];
        let resources = [&ports[..], &interrupt, &[0x79, 0]].concat();
        let buffer = block(&[0x11], &[&[0x0A, resources.len() as u8], &resources]);
        let serial_port = block(
            &[0x5B, 0x82],
            &[
                b"COM1",
                // PNP0501
                b"\x08_HID\x0C\x41\xD0\x05\x01",
                b"\x08_UID\x01",
                b"\x08_CRS",
                &buffer,
            ],
        );
        let board = block(&[0x10], &[b"\\_SB_", &serial_port]);
        let off = block(b"\x08_S5_\x12", &[&[4, 0, 0, 0, 0]]);
        [board, off].concat()
    }

    fn sum(data: &[u8]) -> u8 {
        data.iter().fold(0u8, |sum, byte| sum.wrapping_sub(*byte))
    }

    fn table(name: &[u8; 4], revision: u8, content: &[u8]) -> Vec<u8> {
        let mut table = name.to_vec();
        table.extend((36 + content.len() as u32).to_le_bytes());
        table.extend([revision, 0]);
        table.extend(b"HEMU  HEMULATE\x01\0\0\0HEMU\x01\0\0\0");
        table.extend(content);
        table[9] = sum(&table);
        table
    }

    fn fixed(facs: u64, dsdt: u64) -> Vec<u8> {
        let mut content = vec![0; 276 - 36];
        let mut put =
            |at: usize, data: &[u8]| content[at - 36..][..data.len()].copy_from_slice(data);
        put(36, &numbers([facs as u32, dsdt as u32]));
        put(46, &[POWER_INTERRUPT, 0]);
        let port = |offset: u16| numbers([(POWER + offset).into()]);
        put(56, &port(0));
        put(64, &port(4));
        put(76, &port(8));
        // Lengths: events, control, timer
        put(88, &[4, 2, 0, 4]);
        // No states of rest but HLT
        put(96, &[0xFF, 0xFF, 0xFF, 0xFF]);
        // No display adapter and no clock with a battery
        put(109, &[0x24, 0]);
        // WBINVD and HLT work, and there are no buttons.
        put(112, &numbers([0x35]));
        table(b"FACP", 5, &content)
    }

    fn interrupts() -> Vec<u8> {
        let mut content = numbers([0xFEE0_0000, 0]);
        for id in 0..PROCESSORS as u8 {
            content.extend([0, 8, id, id, 1, 0, 0, 0]);
        }
        content.extend([1, 12, 0, 0]);
        content.extend(numbers([IO_APIC as u32, 0]));
        // The timer is on line 2, and the interrupt of ACPI is level triggered.
        content.extend([2, 10, 0, 0, 2, 0, 0, 0, 0, 0]);
        content.extend([2, 10, 0, POWER_INTERRUPT, POWER_INTERRUPT, 0, 0, 0, 0x0D, 0]);
        table(b"APIC", 4, &content)
    }

    /// Put all tables in the memory, from [`TABLES`], where systems look for the first.
    pub fn write(memory: &Memory) {
        let mut next = TABLES + 64;
        let mut add = |data: &[u8]| {
            let address = next;
            assert!(memory.write(address, data));
            next = (next + data.len() as u64).next_multiple_of(64);
            address
        };
        let mut facs = b"FACS\x40".to_vec();
        facs.resize(64, 0);
        let (facs, dsdt) = (add(&facs), add(&table(b"DSDT", 2, &devices())));
        let all = [add(&fixed(facs, dsdt)), add(&interrupts())];
        let list = add(&table(b"XSDT", 1, &all.map(u64::to_le_bytes).concat()));
        let mut first = b"RSD PTR \0HEMU  \x02\0\0\0\0\x24\0\0\0".to_vec();
        first.extend(list.to_le_bytes());
        first.resize(36, 0);
        first[8] = sum(&first[..20]);
        first[32] = sum(&first);
        assert!(memory.write(TABLES, &first));
    }
}

/// The chips, and the text from the serial port
struct Board {
    serial: Uart8250,
    io_apic: IoApic,
    timer: Pit8254,
    power: PowerManagement,
    /// What the clocks have counted so far
    time: Duration,
    ticks: u64,
    text: String,
}

struct Computer {
    start: Instant,
    machine: Machine,
    board: Mutex<Board>,
}

impl Computer {
    /// Use the chips, and then pass their interrupts on.
    fn with<T>(&self, work: impl FnOnce(&mut Board) -> T) -> T {
        let mut guard = self.board.lock().unwrap();
        let board = &mut *guard;
        let now = self.start.elapsed();
        let passed = now - std::mem::replace(&mut board.time, now);
        board.serial.advance(passed.as_nanos() as u64);
        board.power.set_time(now.as_nanos() as u64);
        let ticks = (now.as_nanos() * 1_193_182 / 1_000_000_000) as u64;
        let passed = ticks - std::mem::replace(&mut board.ticks, ticks);
        let [timer, ..] = board.timer.tick(passed as u32);
        let result = work(board);
        while let Some(byte) = board.serial.take_transmitted() {
            board.text.push(byte as char);
        }
        if timer > 0 {
            board.io_apic.set_line(2, true, |m| self.send(m));
            board.io_apic.set_line(2, false, |m| self.send(m));
        }
        let serial = board.serial.interrupt();
        board.io_apic.set_line(4, serial, |m| self.send(m));
        let power = board.power.irq();
        let line = POWER_INTERRUPT.into();
        board.io_apic.set_line(line, power, |m| self.send(m));
        result
    }

    fn send(&self, message: io_apic::Message) {
        self.machine.interrupt(convert(message)).unwrap();
    }
}

fn convert(message: io_apic::Message) -> Message {
    let io_apic::Message { address, data } = message;
    Message { address, data }
}

impl Devices for Computer {
    fn read_port(&self, port: u16, data: &mut [u8]) {
        self.with(|board| {
            for (port, byte) in (port..).zip(data) {
                *byte = match port {
                    0x40..0x44 => board.timer.read(port as u8 & 3),
                    0x61 => (board.timer.gate(2) as u8) | (board.timer.out(2) as u8) << 5,
                    0x3F8..0x400 => board.serial.read(port as u8 & 7),
                    POWER..0x640 => board.power.read(port - POWER, u32::MAX),
                    _ => 0xFF,
                };
            }
        });
    }

    fn write_port(&self, port: u16, data: &[u8]) {
        self.with(|board| {
            for (port, byte) in (port..).zip(data) {
                match port {
                    0x40..0x44 => board.timer.write(port as u8 & 3, *byte),
                    0x61 => board.timer.set_gate(2, byte & 1 != 0),
                    0x3F8..0x400 => board.serial.write(port as u8 & 7, *byte),
                    POWER..0x640 => board.power.write(port - POWER, *byte),
                    _ => {}
                }
            }
        });
    }

    fn read_memory(&self, address: u64, data: &mut [u8]) {
        data.fill(0xFF);
        if let (IO_APIC..0xFEC0_1000, 4) = (address, data.len()) {
            let value = self.with(|board| board.io_apic.read((address - IO_APIC) as u32));
            data.copy_from_slice(&value.to_le_bytes());
        }
    }

    fn write_memory(&self, address: u64, data: &[u8]) {
        if let (IO_APIC..0xFEC0_1000, Ok(value)) = (address, data.try_into()) {
            self.with(|board| {
                let before = board.io_apic.messages();
                let (offset, value) = ((address - IO_APIC) as u32, u32::from_le_bytes(value));
                let mut sent = Vec::new();
                board
                    .io_apic
                    .write(offset, value, |message| sent.push(message));
                // The hypervisor has to know the line before its first interrupt.
                let messages = board.io_apic.messages();
                if messages != before {
                    let messages = messages.map(|message| message.map(convert));
                    self.machine.set_lines(&messages).unwrap();
                }
                sent.into_iter().for_each(|message| self.send(message));
            });
        }
    }

    fn interrupt_done(&self, vector: u8) {
        self.with(|board| {
            board
                .io_apic
                .end_of_interrupt(vector, |message| self.send(message));
        });
    }
}

/// Put the kernel, its parameters and the first program in the memory.
fn load(memory: &Memory, kernel: &[u8], command_line: &str) {
    let write = |address, data: &[u8]| assert!(memory.write(address, data), "{address:X}");
    // Flat segments for code and data, at 10h and 18h. The first is not used, and has the
    // length and the address of the table.
    let table = 31 | DESCRIPTORS << 16;
    for (i, segment) in (0..).zip([table, 0, 0x00CF_9B00_0000_FFFF, 0x00CF_9300_0000_FFFF]) {
        write(DESCRIPTORS + 8 * i, &segment.to_le_bytes());
    }
    write(START, code!(linux_start, linux_start_end));

    assert_eq!(&kernel[0x202..0x206], b"HdrS", "this is not a kernel");
    let sectors = match kernel[0x1F1] {
        0 => 4,
        sectors => usize::from(sectors),
    };
    write(KERNEL, &kernel[(sectors + 1) * 512..]);
    let init = files(&program(code!(linux_init, linux_init_end)));
    write(FILES, &init);
    write(COMMAND_LINE, format!("{command_line}\0").as_bytes());

    let mut parameters = vec![0; 4096];
    let mut put = |at: usize, data: &[u8]| parameters[at..][..data.len()].copy_from_slice(data);
    put(0x1F1, &kernel[0x1F1..0x202 + usize::from(kernel[0x201])]);
    // An unknown loader, which has loaded the kernel to where it is
    put(0x210, &[0xFF]);
    put(0x211, &[kernel[0x211] | 1]);
    put(0x218, &numbers([FILES as u32, init.len() as u32]));
    put(0x228, &numbers([COMMAND_LINE as u32]));
    // The memory
    let ranges = [(0, 0xA_0000), (KERNEL, MEMORY - KERNEL)];
    put(0x1E8, &[ranges.len() as u8]);
    for (i, (address, length)) in ranges.into_iter().enumerate() {
        put(0x2D0 + 20 * i, &u64::to_le_bytes(address));
        put(0x2D8 + 20 * i, &u64::to_le_bytes(length));
        put(0x2E0 + 20 * i, &numbers([1]));
    }
    write(PARAMETERS, &parameters);
}

#[test]
fn linux_starts_with_two_processors() {
    let Some(kernel) = std::env::var_os("HEMU_TEST_KERNEL") else {
        eprintln!("left out: HEMU_TEST_KERNEL is not the path of a kernel");
        return;
    };
    if let Err(problem) = available() {
        eprintln!("left out: {problem}");
        return;
    }
    let kernel = std::fs::read(kernel).unwrap();
    let (machine, mut processors) = Machine::new(PROCESSORS, &[(0, MEMORY)]).unwrap();
    let command_line = "console=ttyS0,115200 earlycon=uart8250,io,0x3f8,115200 panic=-1";
    load(machine.memory(), &kernel, command_line);
    acpi::write(machine.memory());
    processors[0].start_at((START >> 12) as u8).unwrap();

    let mut timer = Pit8254::new();
    timer.set_gate(0, true);
    timer.set_gate(2, false);
    let mut power = PowerManagement::default();
    power.set_enabled(true);
    let computer = Arc::new(Computer {
        start: Instant::now(),
        machine,
        board: Mutex::new(Board {
            serial: Uart8250::new(UartModel::Ns16550A),
            io_apic: IoApic::new(),
            timer,
            power,
            time: Duration::ZERO,
            ticks: 0,
            text: String::new(),
        }),
    });
    let stoppers: Vec<_> = processors.iter().map(Processor::stopper).collect();
    thread::scope(|scope| {
        let runs: Vec<_> = processors
            .iter_mut()
            .map(|processor| scope.spawn(|| processor.run(&*computer)))
            .collect();
        // The chips go on while no processor asks for them.
        let is_running = || !runs.iter().any(|run| run.is_finished());
        while is_running() && computer.start.elapsed() < Duration::from_secs(120) {
            if computer.with(|board| board.power.is_off()) {
                break;
            }
            thread::sleep(Duration::from_micros(200));
        }
        stoppers.iter().for_each(Stopper::stop);
        let ends: Vec<_> = runs.into_iter().map(|run| run.join().unwrap()).collect();
        let board = computer.board.lock().unwrap();
        println!("{}", board.text);
        println!("{ends:?} after {:?}", computer.start.elapsed());
        assert!(ends.iter().all(|end| *end == Ok(Stop::Asked)), "{ends:?}");
        for id in 0..PROCESSORS {
            let hello = format!("hello from {id}");
            assert!(board.text.contains(&hello), "no {hello}");
        }
        assert!(board.power.is_off(), "it did not turn itself off");
    });
}

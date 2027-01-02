//! Start a Linux kernel with two processors, as far as its first program.
//!
//! The kernel is not here: `HEMU_TEST_KERNEL` is the path of one, such as `/boot/vmlinuz` of
//! a computer with Linux. Without it, the test is left out.
//!
//! The machine is the least that Linux wants: a serial port, the interrupt controller, the
//! timers that it measures its clock with, a disk and a mouse on PCI Express, and ACPI tables
//! that say so. The program copies data on the disk with the help of each processor, and asks
//! the mouse for its buttons.
//!
//! References: "The Linux/x86 Boot Protocol", docs.kernel.org; ACPI specification 6.5,
//! chapters 5, 6.4 and 20; PCI Firmware Specification 3.0, section 4.1.2.

#![cfg(all(target_arch = "x86_64", any(target_os = "linux", windows)))]

use emu_core::io_apic::{self, IoApic};
use emu_core::nvme::Nvme;
use emu_core::pci::{self, function_number, Function, Identity, PciBus};
use emu_core::pci_device::{DeviceMemory, PciDevice, Windows};
use emu_core::piix4_power::PowerManagement;
use emu_core::pit_8254::Pit8254;
use emu_core::uart_8250::{Uart8250, UartModel};
use emu_core::usb::mouse::UsbMouse;
use emu_core::usb::xhci::{self, Xhci};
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
/// The configuration of PCI Express in the memory, of one bus, and where its devices go
const EXPRESS: u64 = 0xE000_0000;
const EXPRESS_SIZE: u64 = 1 << 20;
const DEVICES: u32 = 0xC000_0000;
const DEVICES_SIZE: u32 = 0x1000_0000;
/// Messages to the processors
const MESSAGES: std::ops::Range<u64> = 0xFEE0_0000..0xFEF0_0000;

const DISK: u8 = function_number(1, 0);
const USB: u8 = function_number(2, 0);
const DISK_SIZE: usize = 16 << 20;
/// What each processor copies, and how far apart the copies are
const COPY: usize = 1 << 20;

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

// The first program of Linux: with each processor, copy the first MB of the disk to the MB
// after its number and say hello. Then ask the mouse, and turn the computer off.
std::arch::global_asm!(
    ".pushsection .rodata",
    ".globl linux_init, linux_init_end",
    "linux_init:",
    // mount("none", "/dev", "devtmpfs", 0, 0)
    "lea rdi, [rip + 6f]",
    "lea rsi, [rip + 7f]",
    "lea rdx, [rip + 8f]",
    "xor r10d, r10d",
    "xor r8d, r8d",
    "mov eax, 165",
    "syscall",
    // open("/dev/nvme0n1", read and write, and not through the cache)
    "lea rdi, [rip + 9f]",
    "mov esi, 0x4002",
    "xor edx, edx",
    "mov eax, 2",
    "syscall",
    "mov r12, rax",
    // mmap(0, 1 MB, read and write, private and anonymous, -1, 0)
    "xor edi, edi",
    "mov esi, 0x100000",
    "mov edx, 3",
    "mov r10d, 0x22",
    "mov r8, -1",
    "xor r9d, r9d",
    "mov eax, 9",
    "syscall",
    "mov r13, rax",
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
    // pread64(disk, memory, 1 MB, 0)
    "mov rdi, r12",
    "mov rsi, r13",
    "mov edx, 0x100000",
    "xor r10d, r10d",
    "mov eax, 17",
    "syscall",
    // pwrite64(disk, memory, what was read, (processor + 1) MB)
    "mov rdi, r12",
    "mov rsi, r13",
    "mov rdx, rax",
    "lea r10, [rbx + 1]",
    "shl r10, 20",
    "mov eax, 18",
    "syscall",
    // fsync(disk)
    "mov rdi, r12",
    "mov eax, 74",
    "syscall",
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
    // Up to 100 times, 50 ms apart
    "3: mov ebx, 100",
    "2: push 50000000",
    "push 0",
    "mov rdi, rsp",
    "xor esi, esi",
    "mov eax, 35",
    "syscall",
    "add rsp, 16",
    "dec ebx",
    "jz 3f",
    // open("/dev/bus/usb/001/002", read and write): the first device after the hub
    "lea rdi, [rip + 10f]",
    "mov esi, 2",
    "xor edx, edx",
    "mov eax, 2",
    "syscall",
    "test rax, rax",
    "js 2b",
    "mov r12, rax",
    // ioctl(mouse, USBDEVFS_CLAIMINTERFACE, 0)
    "push 0",
    "mov rdi, r12",
    "mov esi, 0x8004550F",
    "mov rdx, rsp",
    "mov eax, 16",
    "syscall",
    // ioctl(mouse, USBDEVFS_BULK, endpoint 81h, 8 bytes, 5 seconds, memory)
    "push r13",
    "push 5000",
    "mov rax, 0x800000081",
    "push rax",
    "mov rdi, r12",
    "mov esi, 0xC0185502",
    "mov rdx, rsp",
    "mov eax, 16",
    "syscall",
    // Linux may still be setting the device up.
    "test rax, rax",
    "js 2b",
    // write(1, text with the first byte, 14)
    "mov al, [r13]",
    "add al, 48",
    "mov rcx, [rip + 11f]",
    "mov [r13], rcx",
    "mov ecx, [rip + 11f + 8]",
    "mov [r13 + 8], ecx",
    "mov [r13 + 12], al",
    "mov byte ptr [r13 + 13], 10",
    "mov rsi, r13",
    "mov edi, 1",
    "mov edx, 14",
    "mov eax, 1",
    "syscall",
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
    "6: .asciz \"none\"",
    "7: .asciz \"/dev\"",
    "8: .asciz \"devtmpfs\"",
    "9: .asciz \"/dev/nvme0n1\"",
    "10: .asciz \"/dev/bus/usb/001/002\"",
    "11: .ascii \"buttons are \"",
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

    /// The bus for PCI Express, and that nothing else uses the memory of its configuration
    fn bus() -> Vec<u8> {
        // Its number is 0, and this is the memory for devices.
        let number = [0x88, 13, 0, 2, 0x0C, 0, 0, 0, 0, 0, 0, 0, 0, 0, 1, 0];
        let last = DEVICES + DEVICES_SIZE - 1;
        let memory = numbers([0, DEVICES, last, 0, DEVICES_SIZE]);
        let resources = [&number[..], &[0x87, 23, 0, 0, 0x0C, 1], &memory, &[0x79, 0]].concat();
        let buffer = block(&[0x11], &[&[0x0A, resources.len() as u8], &resources]);
        let bus = block(
            &[0x5B, 0x82],
            &[
                b"PCI0",
                // PNP0A08, which is also PNP0A03
                b"\x08_HID\x0C\x41\xD0\x0A\x08",
                b"\x08_CID\x0C\x41\xD0\x0A\x03",
                b"\x08_CRS",
                &buffer,
            ],
        );
        let fixed = numbers([EXPRESS as u32, EXPRESS_SIZE as u32]);
        let resources = [&[0x86, 9, 0, 1][..], &fixed, &[0x79, 0]].concat();
        let buffer = block(&[0x11], &[&[0x0A, resources.len() as u8], &resources]);
        // PNP0C02
        let id = b"\x08_HID\x0C\x41\xD0\x0C\x02";
        let used = block(&[0x5B, 0x82], &[b"USED", id, b"\x08_CRS", &buffer]);
        [bus, used].concat()
    }

    /// Where the configuration of PCI Express is
    fn express() -> Vec<u8> {
        let mut content = numbers([0, 0, EXPRESS as u32, 0]);
        // Segment 0, and bus 0 as the first and the last one
        content.extend([0; 8]);
        table(b"MCFG", 1, &content)
    }

    /// The serial port, the bus, and how to turn the machine off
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
        let board = block(&[0x10], &[b"\\_SB_", &serial_port, &bus()]);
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
        let all = [add(&fixed(facs, dsdt)), add(&interrupts()), add(&express())];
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
    pci: PciBus,
    windows: Windows<u8>,
    disk: Nvme,
    usb: Usb,
    /// Interrupts from the disk and from the USB controller
    messages: [usize; 2],
    /// What the clocks have counted so far
    time: Duration,
    ticks: u64,
    text: String,
}

impl Board {
    /// What is behind a function on the bus
    fn device(&mut self, function: u8) -> (&mut dyn PciDevice, &mut usize) {
        let [disk, usb] = &mut self.messages;
        match function {
            DISK => (&mut self.disk, disk),
            _ => (&mut self.usb, usb),
        }
    }
}

/// The USB controller with a mouse in its first socket
struct Usb {
    controller: Xhci,
    mouse: UsbMouse,
}

impl PciDevice for Usb {
    fn configured(&mut self, function: &Function) {
        self.controller.configured(function);
    }

    fn read_region(&self, _region: usize, offset: u32, data: &mut [u8]) {
        self.controller.read(offset, data);
    }

    fn write_region(
        &mut self,
        _region: usize,
        offset: u32,
        data: &[u8],
        memory: Option<&mut dyn DeviceMemory>,
    ) {
        let mut sockets = [Some(&mut self.mouse as _), None, None, None];
        self.controller.write(offset, data, memory, &mut sockets);
    }

    fn advance(&mut self, ns: u64, memory: Option<&mut dyn DeviceMemory>) {
        let mut sockets = [Some(&mut self.mouse as _), None, None, None];
        self.controller.advance(ns, memory, &mut sockets);
    }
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
        self.with_device(board, USB, |usb, memory| {
            usb.advance(passed.as_nanos() as u64, memory);
        });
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

    /// Let a device work, with the memory if it may use it.
    fn with_device<T>(
        &self,
        board: &mut Board,
        number: u8,
        work: impl FnOnce(&mut dyn PciDevice, Option<&mut dyn DeviceMemory>) -> T,
    ) -> T {
        let is_master = board.pci.function(number).unwrap().is_bus_master();
        let mut memory = BoardMemory(self, 0);
        let (device, messages) = board.device(number);
        let result = work(device, is_master.then_some(&mut memory));
        *messages += memory.1;
        result
    }

    /// Software has written to the configuration of a device.
    fn configured(&self, board: &mut Board) {
        let devices = [DISK, USB];
        let names = devices.iter().map(|number| (0, *number, *number));
        board.windows = Windows::new(&board.pci, names);
        for number in devices {
            let function = board.pci.function(number).unwrap().clone();
            self.with_device(board, number, |device, memory| {
                device.configured(&function);
                device.advance(0, memory);
            });
        }
    }
}

/// The memory as a device sees it, and how many messages it has sent
struct BoardMemory<'a>(&'a Computer, usize);

impl DeviceMemory for BoardMemory<'_> {
    fn read_memory(&mut self, address: u64, data: &mut [u8]) {
        if !self.0.machine.memory().read(address, data) {
            data.fill(0xFF);
        }
    }

    fn write_memory(&mut self, address: u64, data: &[u8]) {
        match data.try_into() {
            Ok(data) if MESSAGES.contains(&address) => {
                let data = u32::from_le_bytes(data);
                self.1 += 1;
                let message = Message { address, data };
                self.0.machine.interrupt(message).unwrap();
            }
            _ => {
                // Where there is no memory, it is lost.
                let _ = self.0.machine.memory().write(address, data);
            }
        }
    }
}

fn convert(message: io_apic::Message) -> Message {
    let io_apic::Message { address, data } = message;
    Message { address, data }
}

impl Devices for Computer {
    fn read_port(&self, port: u16, data: &mut [u8]) {
        self.with(|board| {
            if (port, data.len()) == (pci::CONFIG_ADDRESS, 4) {
                return data.copy_from_slice(&board.pci.address().to_le_bytes());
            }
            for (port, byte) in (port..).zip(data) {
                *byte = match port {
                    0x40..0x44 => board.timer.read(port as u8 & 3),
                    0x61 => (board.timer.gate(2) as u8) | (board.timer.out(2) as u8) << 5,
                    0x3F8..0x400 => board.serial.read(port as u8 & 7),
                    pci::CONFIG_DATA..0xD00 => board.pci.read_data(port),
                    POWER..0x640 => board.power.read(port - POWER, u32::MAX),
                    _ => 0xFF,
                };
            }
        });
    }

    fn write_port(&self, port: u16, data: &[u8]) {
        self.with(|board| {
            if let (pci::CONFIG_ADDRESS, Ok(address)) = (port, data.try_into()) {
                return board.pci.set_address(u32::from_le_bytes(address));
            }
            for (port, byte) in (port..).zip(data) {
                match port {
                    0x40..0x44 => board.timer.write(port as u8 & 3, *byte),
                    0x61 => board.timer.set_gate(2, byte & 1 != 0),
                    0x3F8..0x400 => board.serial.write(port as u8 & 7, *byte),
                    POWER..0x640 => board.power.write(port - POWER, *byte),
                    pci::CONFIG_DATA..0xD00 => board.pci.write_data(port, *byte),
                    _ => {}
                }
            }
            if (pci::CONFIG_DATA..0xD00).contains(&port) {
                self.configured(board);
            }
        });
    }

    fn read_memory(&self, address: u64, data: &mut [u8]) {
        data.fill(0xFF);
        if let (IO_APIC..0xFEC0_1000, 4) = (address, data.len()) {
            let value = self.with(|board| board.io_apic.read((address - IO_APIC) as u32));
            data.copy_from_slice(&value.to_le_bytes());
            return;
        }
        self.with(|board| {
            if let Some(offset) = express(address) {
                board.pci.read_express(offset, data);
            } else if let Some((number, region, offset)) =
                board.windows.at_memory(address, data.len())
            {
                board.device(number).0.read_region(region, offset, data);
            }
        });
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
            return;
        }
        self.with(|board| {
            if let Some(offset) = express(address) {
                board.pci.write_express(offset, data);
                self.configured(board);
            } else if let Some((number, region, offset)) =
                board.windows.at_memory(address, data.len())
            {
                self.with_device(board, number, |device, memory| {
                    device.write_region(region, offset, data, memory);
                });
            }
        });
    }

    fn interrupt_done(&self, vector: u8) {
        self.with(|board| {
            board
                .io_apic
                .end_of_interrupt(vector, |message| self.send(message));
        });
    }
}

/// The offset in the configuration of PCI Express
fn express(address: u64) -> Option<u32> {
    let offset = address.checked_sub(EXPRESS)?;
    (offset < EXPRESS_SIZE).then_some(offset as u32)
}

/// The bus, with what connects it to the processors, a disk and the USB controller
fn bus(disk: &Nvme) -> PciBus {
    let bridge = Identity {
        vendor: 0x1234,
        device: 1,
        class: 0x06_0000,
        revision: 0,
    };
    PciBus::new(vec![
        (0, Function::new(bridge)),
        (DISK, disk.function(2)),
        (USB, xhci::pci_function(0x1234, 3)),
    ])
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

/// How fast the time stamp counter of the host runs, which is also that of the machine. Linux
/// measures it with the timers otherwise, and gives up if a stop of the processor sometimes
/// takes much longer than usual, as on a busy Windows computer.
fn time_stamp_khz() -> u64 {
    // SAFETY: every 64-bit processor has this counter.
    let count = || unsafe { std::arch::x86_64::_rdtsc() };
    let (start, first) = (Instant::now(), count());
    thread::sleep(Duration::from_millis(100));
    let (last, passed) = (count(), start.elapsed());
    (last - first) * 1000 / passed.as_micros() as u64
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
    let khz = time_stamp_khz();
    let command_line = format!(
        "console=ttyS0,115200 earlycon=uart8250,io,0x3f8,115200 panic=-1 tsc_early_khz={khz}"
    );
    load(machine.memory(), &kernel, &command_line);
    acpi::write(machine.memory());
    processors[0].start_at((START >> 12) as u8).unwrap();

    let mut timer = Pit8254::new();
    timer.set_gate(0, true);
    timer.set_gate(2, false);
    // Each sector of the disk is different.
    let content: Vec<u8> = (0..DISK_SIZE / 4)
        .flat_map(|i| (i as u32).wrapping_mul(0x9E37_79B9).to_le_bytes())
        .collect();
    let original = content[..COPY].to_vec();
    let disk = Nvme::new(0x1234, "TEST1", Box::new(content));
    let mut mouse = UsbMouse::default();
    mouse.class.buttons(true, false, true);
    let usb = Usb {
        controller: Xhci::new(),
        mouse,
    };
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
            pci: bus(&disk),
            windows: Windows::default(),
            disk,
            usb,
            messages: [0; 2],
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
        println!(
            "Interrupts from the disk and the mouse: {:?}",
            board.messages
        );
        assert!(ends.iter().all(|end| *end == Ok(Stop::Asked)), "{ends:?}");
        for id in 0..PROCESSORS {
            let hello = format!("hello from {id}");
            assert!(board.text.contains(&hello), "no {hello}");
            let mut copy = vec![0; COPY];
            let at = (id as usize + 1) * COPY;
            assert!(board.disk.disk().read_at(at as u64, &mut copy));
            assert!(copy == original, "processor {id} has not copied the data");
        }
        // The left and the middle button
        assert!(board.text.contains("buttons are 5"), "no buttons");
        let messages = board.messages;
        assert!(!messages.contains(&0), "a device sent no interrupt");
        assert!(board.power.is_off(), "it did not turn itself off");
    });
}

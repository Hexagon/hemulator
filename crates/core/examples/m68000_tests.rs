//! Runs the SingleStepTests suite for the 68000 against the core.
//!
//! The tests are not part of this repository:
//! <https://github.com/SingleStepTests/m68000>
//!
//! All pass except the TRAPV tests that start in user mode. Those expect the
//! prefetch before the exception with the supervisor function code; the suite
//! says itself that its TRAPV tests are in doubt.
//!
//! ```text
//! cargo run --release -p emu_core --example m68000_tests -- <dir>/v1 [filter]
//! ```

use emu_core::cpu_68000::{Bus68000, Cpu68000, Registers};
use std::collections::HashMap;

/// A bus cycle: address, function code, data and whether it is a write or a
/// byte, or a delay
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Cycle {
    Idle(u32),
    Read(u32, u8, u16),
    ReadByte(u32, u8, u8),
    Write(u32, u8, u16),
    WriteByte(u32, u8, u8),
    TestAndSet(u32, u8),
}

#[derive(Default)]
struct Bus {
    ram: HashMap<u32, u8>,
    log: Vec<Cycle>,
}

impl Bus {
    fn byte(&self, addr: u32) -> u8 {
        self.ram.get(&addr).copied().unwrap_or(0)
    }
}

impl Bus68000 for Bus {
    fn read_word(&mut self, addr: u32, function: u8) -> u16 {
        let val = u16::from_be_bytes([self.byte(addr), self.byte(addr | 1)]);
        self.log.push(Cycle::Read(addr, function, val));
        val
    }

    fn read_byte(&mut self, addr: u32, function: u8) -> u8 {
        let val = self.byte(addr);
        self.log.push(Cycle::ReadByte(addr, function, val));
        val
    }

    fn write_word(&mut self, addr: u32, val: u16, function: u8) {
        let [high, low] = val.to_be_bytes();
        self.ram.insert(addr, high);
        self.ram.insert(addr | 1, low);
        self.log.push(Cycle::Write(addr, function, val));
    }

    fn write_byte(&mut self, addr: u32, val: u8, function: u8) {
        self.ram.insert(addr, val);
        self.log.push(Cycle::WriteByte(addr, function, val));
    }

    fn idle(&mut self, clocks: u32) {
        match self.log.last_mut() {
            Some(Cycle::Idle(before)) => *before += clocks,
            _ => self.log.push(Cycle::Idle(clocks)),
        }
    }

    fn test_and_set(&mut self, addr: u32, function: u8) -> u8 {
        let val = self.byte(addr);
        self.ram.insert(addr, val | 0x80);
        self.log.push(Cycle::TestAndSet(addr, function));
        val
    }

    fn interrupt_level(&mut self) -> u8 {
        0
    }
}

/// Reads the binary format of the tests
struct Reader<'a> {
    data: &'a [u8],
}

impl Reader<'_> {
    fn take<const N: usize>(&mut self) -> [u8; N] {
        let (head, rest) = self.data.split_first_chunk().expect("truncated file");
        self.data = rest;
        *head
    }

    fn u32(&mut self) -> u32 {
        u32::from_le_bytes(self.take())
    }

    fn header(&mut self, magic: u32) {
        self.u32();
        assert_eq!(self.u32(), magic, "not a test file");
    }

    fn name(&mut self) -> String {
        self.header(0x89AB_CDEF);
        let length = self.u32() as usize;
        let (name, rest) = self.data.split_at(length);
        self.data = rest;
        String::from_utf8_lossy(name).into_owned()
    }

    fn state(&mut self) -> (Registers, Vec<(u32, u8)>) {
        self.header(0x0123_4567);
        let mut regs = Registers::default();
        regs.d = std::array::from_fn(|_| self.u32());
        let a: [u32; 7] = std::array::from_fn(|_| self.u32());
        regs.a[..7].copy_from_slice(&a);
        let (usp, ssp) = (self.u32(), self.u32());
        regs.sr = self.u32() as u16;
        (regs.a[7], regs.other_sp) = if regs.sr & 0x2000 != 0 {
            (ssp, usp)
        } else {
            (usp, ssp)
        };
        regs.pc = self.u32();
        regs.prefetch = std::array::from_fn(|_| self.u32() as u16);
        let mut ram = Vec::new();
        for _ in 0..self.u32() {
            let addr = self.u32();
            let [low, high] = self.take();
            ram.extend([(addr, high), (addr | 1, low)]);
        }
        (regs, ram)
    }

    fn cycles(&mut self, name: &str) -> Vec<Cycle> {
        self.header(0x4567_89AB);
        self.u32();
        let count = self.u32();
        let mut log = Vec::new();
        for _ in 0..count {
            let [kind] = self.take();
            let clocks = self.u32();
            if kind == 0 {
                match log.last_mut() {
                    Some(Cycle::Idle(before)) => *before += clocks,
                    _ => log.push(Cycle::Idle(clocks)),
                }
                continue;
            }
            let [function, addr, data, upper, lower] = std::array::from_fn(|_| self.u32());
            let (function, data) = (function as u8, data as u16);
            let odd = addr & !1 | (upper == 0) as u32;
            let byte = if upper != 0 { data >> 8 } else { data } as u8;
            let is_word = upper != 0 && lower != 0;
            if kind == 1 && !is_word && name.contains(" TAS ") {
                // The suite has the cycle of TAS as two, with a pause.
                log.truncate(log.len() - 2);
                log.push(Cycle::TestAndSet(odd, function));
                continue;
            }
            log.push(match (kind, is_word) {
                (1, true) => Cycle::Write(addr, function, data),
                (1, false) => Cycle::WriteByte(odd, function, byte),
                (2, true) => Cycle::Read(addr, function, data),
                (2, false) => Cycle::ReadByte(odd, function, byte),
                (3, _) => Cycle::TestAndSet(odd, function),
                // An access that ends in an address error only takes time.
                _ => {
                    match log.last_mut() {
                        Some(Cycle::Idle(before)) => *before += clocks,
                        _ => log.push(Cycle::Idle(clocks)),
                    }
                    continue;
                }
            });
        }
        log
    }
}

/// Run the tests of a file. Returns how many passed and how many there are.
fn run(data: &[u8], details: usize) -> (usize, usize) {
    let mut reader = Reader { data };
    assert_eq!(reader.u32(), 0x1A3F_5D71, "not a test file");
    let count = reader.u32() as usize;
    let mut passed = 0;
    for _ in 0..count {
        reader.header(0xABC1_2367);
        let name = reader.name();
        let (initial, ram) = reader.state();
        let (expected, expected_ram) = reader.state();
        let cycles = reader.cycles(&name);

        let mut cpu = Cpu68000::new(Bus::default());
        cpu.regs = initial.clone();
        cpu.bus.ram.extend(ram);
        cpu.run_instruction();

        let mut result = cpu.regs.clone();
        result.stopped = false;
        let wrong_ram: Vec<_> = expected_ram
            .iter()
            .filter(|&&(addr, val)| cpu.bus.byte(addr) != val)
            .map(|&(addr, val)| (addr, cpu.bus.byte(addr), val))
            .collect();
        if result == expected && wrong_ram.is_empty() && cpu.bus.log == cycles {
            passed += 1;
        } else if count - passed > 0 && details > 0 && {
            static SHOWN: std::sync::atomic::AtomicUsize = std::sync::atomic::AtomicUsize::new(0);
            SHOWN.fetch_add(1, std::sync::atomic::Ordering::Relaxed) < details
        } {
            println!("{name}\n  before {initial:x?}");
            if result != expected {
                println!("  got    {result:x?}\n  want   {expected:x?}");
            }
            if !wrong_ram.is_empty() {
                println!("  memory (address, got, want) {wrong_ram:x?}");
            }
            if cpu.bus.log != cycles {
                println!("  got    {:x?}\n  want   {cycles:x?}", cpu.bus.log);
            }
        }
    }
    (passed, count)
}

fn main() {
    let mut args = std::env::args().skip(1);
    let dir = args.next().expect("directory with the tests");
    let filter = args.next().unwrap_or_default();
    let details = args.next().map_or(0, |n| n.parse().expect("number"));
    let mut files: Vec<_> = std::fs::read_dir(dir)
        .expect("directory with the tests")
        .flatten()
        .map(|entry| entry.path())
        .filter(|path| {
            let name = path.file_name().unwrap_or_default().to_string_lossy();
            name.ends_with(".json.bin") && name.starts_with(&filter)
        })
        .collect();
    files.sort();
    let mut total = (0, 0);
    for path in files {
        let (passed, count) = run(&std::fs::read(&path).expect("test file"), details);
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        if passed < count {
            println!("{name}: {passed} of {count}");
        }
        total = (total.0 + passed, total.1 + count);
    }
    println!("{} of {} passed", total.0, total.1);
}

//! Runs the HuC6280 against the SingleStepTests suite, which gives the registers,
//! the memory and every bus cycle of single instructions. The suite was made with
//! the Mesen emulator, not with a real chip.
//!
//! The suite is not part of the repository. Download it from
//! <https://github.com/SingleStepTests/huc6280> and run
//! `HUC6280_SST_DIR=/path/to/v1 cargo test --release -p emu_core --test huc6280_single_step -- --ignored --nocapture`

use emu_core::cpu_huc6280::{BusHuc6280, CpuHuc6280};
use std::collections::BTreeMap;
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

/// Where the suite says that the video chip is written to with `ST0` to `ST2`: nowhere
const VDC: std::ops::Range<u32> = 0x1F_E000..0x1F_E004;

/// Cycles that the suite keeps of an instruction. Of longer block transfers only the
/// start and the duration can be compared.
const RECORDED: usize = 500;

/// Reads the binary files of the suite
struct Reader<'a>(&'a [u8]);

impl Reader<'_> {
    fn bytes(&mut self, count: usize) -> &[u8] {
        let (taken, rest) = self.0.split_at(count);
        self.0 = rest;
        taken
    }
    fn byte(&mut self) -> u8 {
        self.bytes(1)[0]
    }
    fn half(&mut self) -> u16 {
        u16::from_le_bytes(self.bytes(2).try_into().unwrap())
    }
    fn word(&mut self) -> u32 {
        u32::from_le_bytes(self.bytes(4).try_into().unwrap())
    }
}

struct State {
    /// A, X, Y, S, P
    registers: [u8; 5],
    pc: u16,
    mpr: [u8; 8],
    ram: Vec<(u32, u8)>,
}

impl State {
    fn read(reader: &mut Reader) -> Self {
        reader.word();
        let registers = reader.bytes(5).try_into().unwrap();
        let pc = reader.half();
        let mpr = reader.bytes(8).try_into().unwrap();
        let count = reader.word();
        let ram = (0..count).map(|_| (reader.word(), reader.byte()));
        Self {
            registers,
            pc,
            mpr,
            ram: ram.collect(),
        }
    }
}

#[derive(Debug, Clone, Copy, PartialEq)]
enum Cycle {
    Read(u32, u8),
    Write(u32, u8),
    Idle,
}

struct Test {
    before: State,
    after: State,
    cycle_count: usize,
    cycles: Vec<Cycle>,
}

impl Test {
    fn read(reader: &mut Reader) -> Self {
        // Length, name and opcode
        reader.bytes(4 + 50 + 4);
        let before = State::read(reader);
        let after = State::read(reader);
        let cycle_count = reader.word() as usize;
        let count = reader.word();
        let cycles = (0..count).map(|_| {
            let word = reader.word();
            let (address, val) = (word >> 3 & 0x1F_FFFF, (word >> 24) as u8);
            match word & 7 {
                1 => Cycle::Read(address, val),
                2 => Cycle::Write(address, val),
                // Reads that are thrown away are internal cycles here
                _ => Cycle::Idle,
            }
        });
        Self {
            before,
            after,
            cycle_count,
            cycles: cycles.collect(),
        }
    }
}

#[derive(Default)]
struct TestBus {
    ram: BTreeMap<u32, u8>,
    cycles: Vec<Cycle>,
}

impl BusHuc6280 for TestBus {
    fn read(&mut self, address: u32) -> u8 {
        let val = self.peek(address);
        self.cycles.push(Cycle::Read(address, val));
        val
    }
    fn write(&mut self, address: u32, val: u8) {
        self.ram.insert(address, val);
        self.cycles.push(Cycle::Write(address, val));
    }
    fn idle(&mut self) {
        self.cycles.push(Cycle::Idle);
    }
    fn peek(&self, address: u32) -> u8 {
        self.ram.get(&address).copied().unwrap_or(0)
    }
    fn interrupts(&self) -> u8 {
        0
    }
    fn set_high_speed(&mut self, _high: bool) {}
}

/// What differs after the instruction
fn differences(opcode: u8, test: &Test) -> String {
    let mut cpu = CpuHuc6280::new(TestBus::default());
    cpu.bus.ram.extend(test.before.ram.iter().copied());
    let [a, x, y, sp, status] = test.before.registers;
    (cpu.regs.a, cpu.regs.x, cpu.regs.y) = (a, x, y);
    (cpu.regs.sp, cpu.regs.status) = (sp, status);
    cpu.regs.pc = test.before.pc;
    cpu.regs.mpr = test.before.mpr;
    cpu.step();

    let mut wrong = String::new();
    let regs = cpu.regs;
    let registers = [regs.a, regs.x, regs.y, regs.sp, regs.status];
    let is_complete = test.cycle_count <= RECORDED;
    if is_complete && registers != test.after.registers {
        wrong += &format!("{registers:X?} is not {:X?}; ", test.after.registers);
    }
    if regs.pc != test.after.pc {
        wrong += &format!("PC {:04X} is not {:04X}; ", regs.pc, test.after.pc);
    }
    if regs.mpr != test.after.mpr {
        wrong += &format!("pages {:X?} are not {:X?}; ", regs.mpr, test.after.mpr);
    }
    let bus = &mut cpu.bus;
    let mut ram = test.after.ram.iter();
    if is_complete && ram.any(|&(at, val)| bus.peek(at) != val) {
        wrong += "memory; ";
    }
    if bus.cycles.len() != test.cycle_count {
        wrong += &format!("{} cycles, not {}; ", bus.cycles.len(), test.cycle_count);
    }
    if matches!(opcode, 0x03 | 0x13 | 0x23) {
        for cycle in &mut bus.cycles {
            if matches!(cycle, Cycle::Write(address, _) if VDC.contains(address)) {
                *cycle = Cycle::Idle;
            }
        }
    }
    let mut cycles = bus.cycles.iter().zip(&test.cycles);
    if let Some((is, wanted)) = cycles.find(|(is, wanted)| is != wanted) {
        wrong += &format!("{is:X?} is not {wanted:X?}");
    }
    wrong
}

#[test]
#[ignore = "needs the external SingleStepTests HuC6280 suite (HUC6280_SST_DIR)"]
fn single_step_tests() {
    let dir = std::env::var("HUC6280_SST_DIR").expect("HUC6280_SST_DIR is not set");
    let files: Vec<PathBuf> = std::fs::read_dir(dir)
        .expect("HUC6280_SST_DIR cannot be read")
        .map(|entry| entry.expect("directory entry").path())
        .filter(|path| path.extension().is_some_and(|e| e == "bin"))
        .collect();
    let (next, count) = (AtomicUsize::new(0), AtomicUsize::new(0));
    let failures = Mutex::new(BTreeMap::new());
    let run_file = |path: &Path| {
        let name = path.file_name().unwrap().to_string_lossy();
        let opcode = u8::from_str_radix(&name[..2], 16).expect("file name");
        let file = std::fs::read(path).expect("test file");
        let mut reader = Reader(&file);
        for _ in 0..reader.word() {
            let test = Test::read(&mut reader);
            // `TMA` without a page gives what the last `TMA` or `TAM` left in the
            // chip, which the suite does not tell.
            if opcode == 0x43 && matches!(test.cycles[1], Cycle::Read(_, 0)) {
                continue;
            }
            count.fetch_add(1, Ordering::Relaxed);
            let wrong = differences(opcode, &test);
            if !wrong.is_empty() {
                let mut failures = failures.lock().unwrap();
                let entry = failures.entry(name.to_string()).or_insert((0, wrong));
                entry.0 += 1;
            }
        }
    };
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                while let Some(path) = files.get(next.fetch_add(1, Ordering::Relaxed)) {
                    run_file(path);
                }
            });
        }
    });
    let failures = failures.into_inner().unwrap();
    println!("{count:?} cases, {} opcodes with failures", failures.len());
    assert!(!files.is_empty(), "no tests found");
    assert!(failures.is_empty(), "{failures:#?}");
}

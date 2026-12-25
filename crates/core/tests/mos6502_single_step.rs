//! Runs the 6502 against the SingleStepTests suites: registers, memory and
//! every bus access of every opcode, for the NMOS 6502 and the 2A03 of the NES.
//!
//! The suites are not part of the repository. Download the directories
//! `6502/v1` and `nes6502/v1` from <https://github.com/SingleStepTests/65x02>
//! and run
//! `MOS6502_SST_DIR=/path/to/6502/v1 NES6502_SST_DIR=/path/to/nes6502/v1 cargo test --release -p emu_core --test mos6502_single_step -- --ignored --nocapture`

mod single_step;

use emu_core::cpu_6502::{Cpu6502, Memory6502};
use serde_json::Value;
use single_step::{cells, number, run_suite, Differences};
use std::cell::RefCell;

/// 64 KB of RAM that remembers all accesses
struct TestMemory<const DECIMAL: bool> {
    ram: Vec<u8>,
    accesses: RefCell<Vec<(u16, u8, bool)>>,
}

impl<const DECIMAL: bool> Memory6502 for TestMemory<DECIMAL> {
    const DUMMY_READS: bool = true;
    const DUMMY_WRITES: bool = true;
    const CYCLE_EXACT: bool = true;
    const DECIMAL_MODE: bool = DECIMAL;
    const JAM: bool = true;

    fn read(&self, addr: u16) -> u8 {
        let value = self.ram[addr as usize];
        self.accesses.borrow_mut().push((addr, value, false));
        value
    }
    fn write(&mut self, addr: u16, val: u8) {
        self.accesses.borrow_mut().push((addr, val, true));
        self.ram[addr as usize] = val;
    }
    fn peek(&self, addr: u16) -> u8 {
        self.ram[addr as usize]
    }
}

/// Opcodes that stop the CPU
const JAM: [&str; 12] = [
    "02", "12", "22", "32", "42", "52", "62", "72", "92", "B2", "D2", "F2",
];

fn check<const DECIMAL: bool>(opcode: &str, case: &Value) -> Option<String> {
    // The result of LXA depends on the chip, see docs/src/references/6502.md.
    // The suites have their own way to count the cycles of a CPU that has stopped.
    if opcode == "AB" || JAM.contains(&opcode) {
        return None;
    }
    let (before, after) = (&case["initial"], &case["final"]);
    let mut memory = TestMemory::<DECIMAL> {
        ram: vec![0; 0x10000],
        accesses: RefCell::default(),
    };
    for (addr, value) in cells(before) {
        memory.ram[addr] = value;
    }
    let mut cpu = Cpu6502::new(memory);
    let byte = |name: &str| number(&before[name]) as u8;
    (cpu.a, cpu.x, cpu.y) = (byte("a"), byte("x"), byte("y"));
    (cpu.sp, cpu.status) = (byte("s"), byte("p"));
    cpu.pc = number(&before["pc"]) as u16;
    cpu.memory.accesses.borrow_mut().clear();

    let cycles = cpu.step();

    let mut wrong = Differences::new(after);
    wrong.register("a", cpu.a);
    wrong.register("x", cpu.x);
    wrong.register("y", cpu.y);
    wrong.register("s", cpu.sp);
    wrong.register("p", cpu.status);
    wrong.register("pc", cpu.pc);
    for (addr, value) in cells(after) {
        wrong.value("ram", cpu.memory.ram[addr] as u64, value as u64);
    }
    let expected = case["cycles"].as_array().expect("cycles");
    wrong.value("cycles", cycles as u64, expected.len() as u64);
    let accesses = cpu.memory.accesses.borrow();
    wrong.value("accesses", accesses.len() as u64, expected.len() as u64);
    for (&(addr, value, is_write), want) in accesses.iter().zip(expected) {
        wrong.value("address", addr as u64, number(&want[0]));
        wrong.value("data", value as u64, number(&want[1]));
        wrong.value("write", is_write as u64, (want[2] == "write") as u64);
    }
    Some(wrong.finish())
}

#[test]
#[ignore = "needs the external SingleStepTests 6502 suite (MOS6502_SST_DIR)"]
fn single_step_tests_6502() {
    run_suite("MOS6502_SST_DIR", check::<true>);
}

#[test]
#[ignore = "needs the external SingleStepTests nes6502 suite (NES6502_SST_DIR)"]
fn single_step_tests_2a03() {
    run_suite("NES6502_SST_DIR", check::<false>);
}

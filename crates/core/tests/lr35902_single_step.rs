//! Runs the LR35902 (SM83) against the SingleStepTests suite: registers, memory
//! and duration of every opcode.
//!
//! The suite is not part of the repository. Download the directory `v1` from
//! <https://github.com/SingleStepTests/sm83> and run
//! `SM83_SST_DIR=/path/to/v1 cargo test --release -p emu_core --test lr35902_single_step -- --ignored --nocapture`

mod single_step;

use emu_core::cpu_lr35902::{CpuLr35902, MemoryLr35902};
use serde_json::Value;
use single_step::{cells, number, run_suite, Differences};

struct TestMemory {
    ram: Vec<u8>,
    cycles: u64,
}

impl MemoryLr35902 for TestMemory {
    fn read(&mut self, addr: u16) -> u8 {
        self.cycles += 1;
        self.ram[addr as usize]
    }
    fn write(&mut self, addr: u16, val: u8) {
        self.cycles += 1;
        self.ram[addr as usize] = val;
    }
    fn idle(&mut self) {
        self.cycles += 1;
    }
    fn enabled_interrupts(&self) -> u8 {
        0
    }
    fn requested_interrupts(&self) -> u8 {
        0
    }
    fn acknowledge_interrupt(&mut self, _number: u8) {}
}

fn check(opcode: &str, case: &Value) -> Option<String> {
    // What STOP does depends on the rest of the console
    if opcode == "10" {
        return None;
    }
    let (before, after) = (&case["initial"], &case["final"]);
    let mut memory = TestMemory {
        ram: vec![0; 0x10000],
        cycles: 0,
    };
    for (addr, value) in cells(before) {
        memory.ram[addr] = value;
    }
    let mut cpu = CpuLr35902::new(memory);
    let byte = |name: &str| number(&before[name]) as u8;
    let regs = &mut cpu.regs;
    (regs.a, regs.f, regs.b, regs.c) = (byte("a"), byte("f"), byte("b"), byte("c"));
    (regs.d, regs.e, regs.h, regs.l) = (byte("d"), byte("e"), byte("h"), byte("l"));
    regs.pc = number(&before["pc"]) as u16;
    regs.sp = number(&before["sp"]) as u16;
    regs.ime = byte("ime") != 0;

    cpu.step();

    let mut wrong = Differences::new(after);
    let regs = &cpu.regs;
    wrong.register("a", regs.a);
    wrong.register("f", regs.f);
    wrong.register("b", regs.b);
    wrong.register("c", regs.c);
    wrong.register("d", regs.d);
    wrong.register("e", regs.e);
    wrong.register("h", regs.h);
    wrong.register("l", regs.l);
    wrong.register("pc", regs.pc);
    wrong.register("sp", regs.sp);
    // EI has a value of its own in the suite, as it takes effect later
    if opcode == "FB" {
        wrong.value("ei", (regs.ime || regs.is_ime_next) as u64, 1);
    } else {
        wrong.register("ime", regs.ime as u8);
    }
    for (addr, value) in cells(after) {
        wrong.value("ram", cpu.memory.ram[addr] as u64, value as u64);
    }
    // The suite counts the cycles of HALT in another way
    if opcode != "76" {
        let expected = case["cycles"].as_array().expect("cycles").len();
        wrong.value("cycles", cpu.memory.cycles, expected as u64);
    }
    Some(wrong.finish())
}

#[test]
#[ignore = "needs the external SingleStepTests sm83 suite (SM83_SST_DIR)"]
fn single_step_tests() {
    run_suite("SM83_SST_DIR", check);
}

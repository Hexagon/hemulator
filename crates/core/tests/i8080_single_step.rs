//! Runs the 8080 against the SingleStepTests suite: registers, memory, ports,
//! interrupt state and duration of every opcode.
//!
//! The suite is not part of the repository. Download the directory
//! `v1/full/core` from <https://github.com/SingleStepTests/8080> and run
//! `I8080_SST_DIR=/path/to/core cargo test --release -p emu_core --test i8080_single_step -- --ignored --nocapture`

mod single_step;

use emu_core::cpu_8080::{Cpu8080, Memory8080};
use serde_json::Value;
use single_step::{cells, number, run_suite, Differences};

struct TestMemory {
    ram: Vec<u8>,
    /// What `IN` reads
    input: u8,
    output: Option<(u8, u8)>,
}

impl Memory8080 for TestMemory {
    fn read(&self, addr: u16) -> u8 {
        self.ram[addr as usize]
    }
    fn write(&mut self, addr: u16, val: u8) {
        self.ram[addr as usize] = val;
    }
    fn io_read(&mut self, _port: u8) -> u8 {
        self.input
    }
    fn io_write(&mut self, port: u8, val: u8) {
        self.output = Some((port, val));
    }
}

fn check(opcode: &str, case: &Value) -> Option<String> {
    let port = &case["ports"][0];
    let (before, after) = (&case["initial"], &case["final"]);
    let mut memory = TestMemory {
        ram: vec![0; 0x10000],
        input: port[1].as_u64().unwrap_or(0xFF) as u8,
        output: None,
    };
    for (addr, value) in cells(before) {
        memory.ram[addr] = value;
    }
    let mut cpu = Cpu8080::new(memory);
    let byte = |name: &str| number(&before["regs"][name]) as u8;
    (cpu.a, cpu.flags) = (byte("a"), byte("flags"));
    (cpu.b, cpu.c, cpu.d, cpu.e) = (byte("b"), byte("c"), byte("d"), byte("e"));
    (cpu.h, cpu.l) = (byte("h"), byte("l"));
    cpu.pc = number(&before["regs"]["pc"]) as u16;
    cpu.sp = number(&before["regs"]["sp"]) as u16;
    cpu.inte = number(&before["control"]["inte"]) != 0;
    cpu.ei_pending = number(&before["control"]["ei_pending"]) != 0;

    let cycles = cpu.step();

    let mut wrong = Differences::new(&after["regs"]);
    wrong.register("a", cpu.a);
    wrong.register("flags", cpu.flags);
    wrong.register("b", cpu.b);
    wrong.register("c", cpu.c);
    wrong.register("d", cpu.d);
    wrong.register("e", cpu.e);
    wrong.register("h", cpu.h);
    wrong.register("l", cpu.l);
    wrong.register("pc", cpu.pc);
    wrong.register("sp", cpu.sp);
    let control = |name: &str| number(&after["control"][name]);
    wrong.value("inte", cpu.inte as u64, control("inte"));
    wrong.value("ei_pending", cpu.ei_pending as u64, control("ei_pending"));
    wrong.value("halted", cpu.halted as u64, control("halted"));
    for (addr, value) in cells(after) {
        wrong.value("ram", cpu.memory.ram[addr] as u64, value as u64);
    }
    if let Some((number, value)) = cpu.memory.output {
        wrong.value("port", number as u64, single_step::number(&port[0]));
        wrong.value("output", value as u64, single_step::number(&port[1]));
    }
    // After HLT the suite goes on into the state of the halted CPU
    if opcode != "76" {
        let expected = case["cycles"].as_array().expect("cycles").len();
        wrong.value("cycles", cycles as u64, expected as u64);
    }
    Some(wrong.finish())
}

#[test]
#[ignore = "needs the external SingleStepTests 8080 suite (I8080_SST_DIR)"]
fn single_step_tests() {
    run_suite("I8080_SST_DIR", check);
}

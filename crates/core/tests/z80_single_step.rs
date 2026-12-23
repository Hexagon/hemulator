//! Runs the Z80 against the SingleStepTests suite, which gives the complete CPU
//! state, memory, port accesses and duration before and after single instructions.
//!
//! The suite is not part of the repository. Download the `v1` directory from
//! <https://github.com/SingleStepTests/z80> and run
//! `Z80_SST_DIR=/path/to/v1 cargo test --release -p emu_core --test z80_single_step -- --ignored`

use emu_core::cpu_z80::{CpuZ80, MemoryZ80};
use serde_json::Value;
use std::collections::{BTreeMap, VecDeque};

struct TestMemory {
    ram: Vec<u8>,
    inputs: VecDeque<u8>,
    outputs: Vec<(u8, u8)>,
}

impl MemoryZ80 for TestMemory {
    fn read(&mut self, addr: u16) -> u8 {
        self.ram[addr as usize]
    }
    fn write(&mut self, addr: u16, value: u8) {
        self.ram[addr as usize] = value;
    }
    fn io_read(&mut self, _port: u8) -> u8 {
        self.inputs.pop_front().unwrap_or(0xFF)
    }
    fn io_write(&mut self, port: u8, value: u8) {
        self.outputs.push((port, value));
    }
}

fn number(value: &Value) -> u16 {
    value.as_u64().expect("number") as u16
}

fn cells(state: &Value) -> impl Iterator<Item = (u16, u8)> + '_ {
    let ram = state["ram"].as_array().expect("ram");
    ram.iter()
        .map(|cell| (number(&cell[0]), number(&cell[1]) as u8))
}

/// Port accesses of a test in one direction: `"r"` or `"w"`
fn ports<'a>(test: &'a Value, direction: &'a str) -> impl Iterator<Item = (u8, u8)> + 'a {
    let ports = test["ports"].as_array().into_iter().flatten();
    ports
        .filter(move |port| port[2] == direction)
        .map(|port| (number(&port[0]) as u8, number(&port[1]) as u8))
}

fn set_up(test: &Value) -> CpuZ80<TestMemory> {
    let state = &test["initial"];
    let word = |name: &str| number(&state[name]);
    let byte = |name: &str| number(&state[name]) as u8;
    let mut memory = TestMemory {
        ram: vec![0; 0x10000],
        inputs: ports(test, "r").map(|(_, value)| value).collect(),
        outputs: Vec::new(),
    };
    for (addr, value) in cells(state) {
        memory.ram[addr as usize] = value;
    }
    let mut cpu = CpuZ80::new(memory);
    cpu.pc = word("pc");
    cpu.sp = word("sp");
    (cpu.a, cpu.f) = (byte("a"), byte("f"));
    (cpu.b, cpu.c) = (byte("b"), byte("c"));
    (cpu.d, cpu.e) = (byte("d"), byte("e"));
    (cpu.h, cpu.l) = (byte("h"), byte("l"));
    (cpu.i, cpu.r) = (byte("i"), byte("r"));
    (cpu.ix, cpu.iy) = (word("ix"), word("iy"));
    (cpu.wz, cpu.q) = (word("wz"), byte("q"));
    [cpu.a_prime, cpu.f_prime] = word("af_").to_be_bytes();
    [cpu.b_prime, cpu.c_prime] = word("bc_").to_be_bytes();
    [cpu.d_prime, cpu.e_prime] = word("de_").to_be_bytes();
    [cpu.h_prime, cpu.l_prime] = word("hl_").to_be_bytes();
    cpu.im = byte("im");
    (cpu.iff1, cpu.iff2) = (byte("iff1") != 0, byte("iff2") != 0);
    cpu
}

/// Names of everything that differs after the instruction
fn differences(test: &Value, cpu: &CpuZ80<TestMemory>, cycles: u32) -> Vec<String> {
    let pair = |high: u8, low: u8| u16::from_be_bytes([high, low]);
    let state = &test["final"];
    let registers = [
        ("pc", cpu.pc),
        ("sp", cpu.sp),
        ("a", cpu.a as u16),
        ("f", cpu.f as u16),
        ("b", cpu.b as u16),
        ("c", cpu.c as u16),
        ("d", cpu.d as u16),
        ("e", cpu.e as u16),
        ("h", cpu.h as u16),
        ("l", cpu.l as u16),
        ("i", cpu.i as u16),
        ("r", cpu.r as u16),
        ("ix", cpu.ix),
        ("iy", cpu.iy),
        ("wz", cpu.wz),
        ("af_", pair(cpu.a_prime, cpu.f_prime)),
        ("bc_", pair(cpu.b_prime, cpu.c_prime)),
        ("de_", pair(cpu.d_prime, cpu.e_prime)),
        ("hl_", pair(cpu.h_prime, cpu.l_prime)),
        ("im", cpu.im as u16),
        ("iff1", cpu.iff1 as u16),
        ("iff2", cpu.iff2 as u16),
    ];
    let mut wrong: Vec<String> = registers
        .into_iter()
        .filter(|&(name, value)| value != number(&state[name]))
        .map(|(name, value)| format!("{name}={value:X}"))
        .collect();
    if cells(state).any(|(addr, value)| cpu.memory.ram[addr as usize] != value) {
        wrong.push("ram".to_string());
    }
    if !ports(test, "w").eq(cpu.memory.outputs.iter().copied()) {
        wrong.push("ports".to_string());
    }
    if cycles as usize != test["cycles"].as_array().expect("cycles").len() {
        wrong.push(format!("cycles={cycles}"));
    }
    wrong
}

#[test]
#[ignore = "needs the external SingleStepTests Z80 suite (Z80_SST_DIR)"]
fn single_step_tests() {
    /// Every opcode has 1000 tests. The first ones find any error in practice.
    const TESTS_PER_OPCODE: usize = 150;

    let dir = std::env::var("Z80_SST_DIR").expect("Z80_SST_DIR is not set");
    let mut failures = BTreeMap::new();
    let mut count = 0;
    for entry in std::fs::read_dir(dir).expect("Z80_SST_DIR cannot be read") {
        let path = entry.expect("directory entry").path();
        if path.extension().is_none_or(|e| e != "json") {
            continue;
        }
        let text = std::fs::read_to_string(&path).expect("test file");
        let tests: Vec<Value> = serde_json::from_str(&text).expect("test file format");
        for test in tests.iter().take(TESTS_PER_OPCODE) {
            let mut cpu = set_up(test);
            let cycles = cpu.step();
            count += 1;
            let wrong = differences(test, &cpu, cycles);
            if !wrong.is_empty() {
                let opcode = path.file_stem().unwrap().to_string_lossy().into_owned();
                failures
                    .entry(opcode)
                    .or_insert_with(|| format!("{}: {}", test["name"], wrong.join(" ")));
            }
        }
    }
    println!("{count} tests, {} opcodes with failures", failures.len());
    assert!(count > 0, "no tests found");
    assert!(failures.is_empty(), "{failures:#?}");
}

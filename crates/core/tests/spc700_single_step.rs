//! SPC700 single-step conformance tests.
//!
//! Runs the CPU core against the SingleStepTests SPC700 suite
//! (<https://github.com/SingleStepTests/spc700>, 1000 cases per opcode with
//! register, memory and cycle-count checks). The data is ~100 MB and is not
//! part of this repository; point `SPC700_SST_DIR` at the suite's `v1`
//! directory to run it:
//!
//! ```text
//! git clone --depth 1 https://github.com/SingleStepTests/spc700
//! SPC700_SST_DIR=spc700/v1 cargo test -p emu_core --test spc700_single_step -- --nocapture
//! ```
//!
//! Without the variable the test passes without doing anything.

use emu_core::cpu_spc700::{CpuSpc700, MemorySpc700};
use serde_json::Value;

struct Ram(Box<[u8; 0x10000]>);

impl MemorySpc700 for Ram {
    fn read(&self, addr: u16) -> u8 {
        self.0[addr as usize]
    }
    fn write(&mut self, addr: u16, val: u8) {
        self.0[addr as usize] = val;
    }
}

fn reg(state: &Value, name: &str) -> u64 {
    state[name].as_u64().unwrap()
}

/// Run every case of one opcode file; returns (failures, first failure text).
fn run_opcode(path: &std::path::Path) -> (usize, Option<String>) {
    let text = std::fs::read_to_string(path).expect("read test file");
    let cases: Vec<Value> = serde_json::from_str(&text).expect("parse test file");
    let mut cpu = CpuSpc700::new(Ram(Box::new([0; 0x10000])));
    let mut failures = 0;
    let mut first = None;
    for case in &cases {
        let (initial, expected) = (&case["initial"], &case["final"]);
        cpu.pc = reg(initial, "pc") as u16;
        cpu.a = reg(initial, "a") as u8;
        cpu.x = reg(initial, "x") as u8;
        cpu.y = reg(initial, "y") as u8;
        cpu.sp = reg(initial, "sp") as u8;
        cpu.psw = reg(initial, "psw") as u8;
        for cell in initial["ram"].as_array().unwrap() {
            cpu.memory.0[cell[0].as_u64().unwrap() as usize] = cell[1].as_u64().unwrap() as u8;
        }
        let cycles = cpu.step() as usize;

        let mut errors = Vec::new();
        let mut check = |name: &str, got: u64| {
            let want = reg(expected, name);
            if got != want {
                errors.push(format!("{name}: got {got:#X}, want {want:#X}"));
            }
        };
        check("pc", cpu.pc as u64);
        check("a", cpu.a as u64);
        check("x", cpu.x as u64);
        check("y", cpu.y as u64);
        check("sp", cpu.sp as u64);
        check("psw", cpu.psw as u64);
        for cell in expected["ram"].as_array().unwrap() {
            let addr = cell[0].as_u64().unwrap() as usize;
            let want = cell[1].as_u64().unwrap() as u8;
            let got = cpu.memory.0[addr];
            if got != want {
                errors.push(format!("ram[{addr:#06X}]: got {got:#X}, want {want:#X}"));
            }
        }
        let want_cycles = case["cycles"].as_array().unwrap().len();
        if cycles != want_cycles {
            errors.push(format!("cycles: got {cycles}, want {want_cycles}"));
        }
        if !errors.is_empty() {
            failures += 1;
            first.get_or_insert_with(|| format!("{}: {}", case["name"], errors.join(", ")));
        }
        // Clear every cell the case touched so the next one starts clean.
        for cell in initial["ram"]
            .as_array()
            .unwrap()
            .iter()
            .chain(expected["ram"].as_array().unwrap())
        {
            cpu.memory.0[cell[0].as_u64().unwrap() as usize] = 0;
        }
    }
    (failures, first)
}

#[test]
fn spc700_single_step_suite() {
    let Ok(dir) = std::env::var("SPC700_SST_DIR") else {
        return;
    };
    let mut failed = Vec::new();
    for opcode in 0..=0xFFu32 {
        // SLEEP and STOP halt the CPU; the suite has no meaningful cases.
        if opcode == 0xEF || opcode == 0xFF {
            continue;
        }
        let path = std::path::Path::new(&dir).join(format!("{opcode:02x}.json"));
        let (failures, first) = run_opcode(&path);
        if failures > 0 {
            println!("{opcode:02X}: {failures} failed, e.g. {}", first.unwrap());
            failed.push(opcode);
        }
    }
    assert!(failed.is_empty(), "{} opcodes failed", failed.len());
}

//! Runs the 8088 against the SingleStepTests suite, captured from a real chip:
//! registers and memory of every opcode, undocumented ones included. Durations
//! are not compared, as the core has no prefetch queue.
//!
//! The suite is not part of the repository. Download the directory `v2` with
//! its `metadata.json` from <https://github.com/SingleStepTests/8088> and run
//! `I8088_SST_DIR=/path/to/v2 cargo test --release -p emu_core --test i8088_single_step -- --ignored --nocapture`

mod single_step;

use emu_core::cpu_8086::{Cpu8086, CpuModel, Memory8086};
use serde_json::Value;
use single_step::{cells, number, run_suite, Differences};
use std::cell::RefCell;

thread_local! {
    /// 1 MB for each thread, all zero between the cases
    static RAM: RefCell<Vec<u8>> = RefCell::new(vec![0; 0x10_0000]);
}

struct TestMemory(Vec<u8>);

impl Memory8086 for TestMemory {
    fn read(&self, addr: u32) -> u8 {
        self.0[addr as usize & 0xF_FFFF]
    }
    fn write(&mut self, addr: u32, val: u8) {
        self.0[addr as usize & 0xF_FFFF] = val;
    }
}

/// The flags that the metadata of the suite calls defined after an opcode such
/// as `01` or `D0.4`
fn defined_flags(metadata: &Value, opcode: &str) -> u16 {
    let mut entry = &metadata["opcodes"][&opcode[..2]];
    if let Some((_, extension)) = opcode.split_once('.') {
        entry = &entry["reg"][extension];
    }
    entry["flags-mask"].as_u64().unwrap_or(0xFFFF) as u16
}

fn check(metadata: &Value, opcode: &str, case: &Value) -> Option<String> {
    let (before, after) = (&case["initial"], &case["final"]);
    let mut memory = TestMemory(RAM.take());
    for (addr, value) in cells(before) {
        memory.0[addr] = value;
    }
    let mut cpu = Cpu8086::with_model(memory, CpuModel::Intel8088);
    let word = |name: &str| number(&before["regs"][name]) as u16;
    (cpu.ax, cpu.bx) = (word("ax") as u32, word("bx") as u32);
    (cpu.cx, cpu.dx) = (word("cx") as u32, word("dx") as u32);
    (cpu.si, cpu.di) = (word("si") as u32, word("di") as u32);
    (cpu.bp, cpu.sp) = (word("bp") as u32, word("sp") as u32);
    (cpu.cs, cpu.ds) = (word("cs"), word("ds"));
    (cpu.es, cpu.ss) = (word("es"), word("ss"));
    (cpu.ip, cpu.flags) = (word("ip") as u32, word("flags") as u32);
    cpu.reset_segment_caches();

    cpu.step();
    // A step is one round of a repeated string instruction
    let is_string = matches!(opcode.as_bytes(), [b'A', b'4'..=b'7' | b'A'..=b'F']);
    while is_string && cpu.ip as u16 == word("ip") {
        cpu.step();
    }

    let expected = |name: &str| after["regs"][name].as_u64().unwrap_or(word(name) as u64);
    let mut wrong = Differences::new(after);
    for (name, value) in [
        ("ax", cpu.ax),
        ("bx", cpu.bx),
        ("cx", cpu.cx),
        ("dx", cpu.dx),
        ("si", cpu.si),
        ("di", cpu.di),
        ("bp", cpu.bp),
        ("sp", cpu.sp),
        ("ip", cpu.ip),
        ("cs", cpu.cs as u32),
        ("ds", cpu.ds as u32),
        ("es", cpu.es as u32),
        ("ss", cpu.ss as u32),
    ] {
        wrong.value(name, value as u64, expected(name));
    }
    let defined = defined_flags(metadata, opcode);
    let flags = expected("flags") as u16;
    wrong.value(
        "flags",
        (cpu.flags as u16 & defined) as u64,
        (flags & defined) as u64,
    );
    // A divide error pushes flags that are undefined
    let pushed_flags = if matches!(opcode, "D4" | "F6.6" | "F6.7" | "F7.6" | "F7.7") {
        [4u16, 5].map(|n| {
            let offset = (cpu.sp as u16).wrapping_add(n) as usize;
            (((cpu.ss as usize) << 4) + offset) & 0xF_FFFF
        })
    } else {
        [usize::MAX; 2]
    };
    for (addr, value) in cells(after) {
        if !pushed_flags.contains(&addr) {
            wrong.value("ram", cpu.memory.0[addr] as u64, value as u64);
        }
    }

    let mut ram = std::mem::take(&mut cpu.memory.0);
    if wrong.is_empty() {
        for (addr, _) in cells(before).chain(cells(after)) {
            ram[addr] = 0;
        }
    } else {
        ram.fill(0);
    }
    RAM.set(ram);
    Some(wrong.finish())
}

#[test]
#[ignore = "needs the external SingleStepTests 8088 suite (I8088_SST_DIR)"]
fn single_step_tests() {
    let dir = std::env::var("I8088_SST_DIR").expect("I8088_SST_DIR is not set");
    let path = std::path::Path::new(&dir).join("metadata.json");
    let text = std::fs::read_to_string(path).expect("metadata.json");
    let metadata = serde_json::from_str(&text).expect("metadata format");
    run_suite("I8088_SST_DIR", |opcode, case| {
        check(&metadata, opcode, case)
    });
}

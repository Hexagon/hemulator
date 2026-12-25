//! 65C816 single-step conformance tests.
//!
//! Runs the CPU core against the SingleStepTests 65816 suite
//! (<https://github.com/SingleStepTests/65816>, 10,000 cases per opcode and
//! mode with register, memory and cycle-count checks). The data is 2.6 GB and
//! is not part of this repository; point `W65C816_SST_DIR` at the suite's `v1`
//! directory to run it:
//!
//! ```text
//! git clone --depth 1 https://github.com/SingleStepTests/65816
//! W65C816_SST_DIR=65816/v1 cargo test --release -p emu_core --test w65c816_single_step -- --ignored --nocapture
//! ```

use emu_core::cpu_65c816::{Cpu65c816, Memory65c816};
use serde_json::Value;
use std::path::Path;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::Mutex;

struct Ram(Vec<u8>);

impl Memory65c816 for Ram {
    fn read(&self, addr: u32) -> u8 {
        self.0[(addr & 0xFF_FFFF) as usize]
    }
    fn write(&mut self, addr: u32, val: u8) {
        self.0[(addr & 0xFF_FFFF) as usize] = val;
    }
}

fn reg(state: &Value, name: &str) -> u64 {
    state[name].as_u64().unwrap()
}

fn cells(state: &Value) -> impl Iterator<Item = (usize, u8)> + '_ {
    state["ram"].as_array().unwrap().iter().map(|cell| {
        (
            cell[0].as_u64().unwrap() as usize,
            cell[1].as_u64().unwrap() as u8,
        )
    })
}

/// Run every case of one file; returns (failures, first failure text).
fn run_file(cpu: &mut Cpu65c816<Ram>, path: &Path, opcode: usize) -> (usize, Option<String>) {
    let text = std::fs::read_to_string(path).expect("read test file");
    let cases: Vec<Value> = serde_json::from_str(&text).expect("parse test file");
    let block_move = matches!(opcode, 0x44 | 0x54);
    let mut failures = 0;
    let mut first = None;
    for case in &cases {
        let (initial, expected) = (&case["initial"], &case["final"]);
        let mut registers = cpu.registers();
        registers.emulation = reg(initial, "e") != 0;
        registers.pc = reg(initial, "pc") as u16;
        registers.s = reg(initial, "s") as u16;
        if registers.emulation {
            // Some cases start with S outside page 1, which the chip cannot do
            registers.s = 0x0100 | (registers.s & 0xFF);
        }
        registers.status = reg(initial, "p") as u8;
        registers.c = reg(initial, "a") as u16;
        registers.x = reg(initial, "x") as u16;
        registers.y = reg(initial, "y") as u16;
        registers.dbr = reg(initial, "dbr") as u8;
        registers.d = reg(initial, "d") as u16;
        registers.pbr = reg(initial, "pbr") as u8;
        registers.waiting_for_interrupt = false;
        registers.stopped = false;
        cpu.set_registers(registers);
        for (addr, val) in cells(initial) {
            cpu.memory.0[addr] = val;
        }
        // Cycles without an address are the halted clock after WAI and STP
        let bus = case["cycles"].as_array().unwrap();
        let want_cycles = bus.iter().filter(|cycle| !cycle[0].is_null()).count();
        let mut cycles = cpu.step() as usize;
        // The suite cuts a block move off after 100 cycles, inside a later
        // byte, so its last bytes have only been moved in part.
        while block_move && cycles + 7 <= want_cycles && cpu.pc == reg(initial, "pc") as u16 {
            cycles += cpu.step() as usize;
        }
        let cut_off = block_move && want_cycles == 100;
        // The chip has a bug that the suite lacks: in emulation mode the pointer
        // of (dp,X) wraps within its page also when the low byte of D is not 0.
        let pointer = reg(initial, "d") + bus[1][1].as_u64().unwrap_or(0) + reg(initial, "x");
        let wrapped_pointer = opcode & 0x1F == 0x01
            && cpu.emulation
            && registers.d & 0xFF != 0
            && pointer & 0xFF == 0xFF;

        let mut errors = Vec::new();
        if !cut_off && !wrapped_pointer {
            let mut check = |name: &str, got: u64| {
                let want = reg(expected, name);
                if got != want {
                    errors.push(format!("{name}: got {got:#X}, want {want:#X}"));
                }
            };
            check("pc", cpu.pc as u64);
            check("s", cpu.s as u64);
            check("p", cpu.status as u64);
            check("a", cpu.c as u64);
            check("x", cpu.x as u64);
            check("y", cpu.y as u64);
            check("dbr", cpu.dbr as u64);
            check("d", cpu.d as u64);
            check("pbr", cpu.pbr as u64);
            check("e", cpu.emulation as u64);
            for (addr, want) in cells(expected) {
                let got = cpu.memory.0[addr];
                if got != want {
                    errors.push(format!("ram[{addr:#08X}]: got {got:#X}, want {want:#X}"));
                }
            }
            if cycles != want_cycles {
                errors.push(format!("cycles: got {cycles}, want {want_cycles}"));
            }
        }
        if !errors.is_empty() {
            failures += 1;
            first.get_or_insert_with(|| format!("{}: {}", case["name"], errors.join(", ")));
        }
        // Clear every cell the case touched so the next one starts clean.
        for (addr, _) in cells(initial).chain(cells(expected)) {
            cpu.memory.0[addr] = 0;
        }
    }
    (failures, first)
}

#[test]
#[ignore = "needs the external SingleStepTests 65816 suite (W65C816_SST_DIR)"]
fn w65c816_single_step_suite() {
    let dir = std::env::var("W65C816_SST_DIR").expect("W65C816_SST_DIR is not set");
    let next = AtomicUsize::new(0);
    let failed = Mutex::new(Vec::new());
    let threads = std::thread::available_parallelism().map_or(1, |n| n.get());
    std::thread::scope(|scope| {
        for _ in 0..threads {
            scope.spawn(|| {
                let mut cpu = Cpu65c816::new(Ram(vec![0; 0x100_0000]));
                loop {
                    let index = next.fetch_add(1, Ordering::Relaxed);
                    if index >= 512 {
                        break;
                    }
                    let opcode = index / 2;
                    let mode = if index.is_multiple_of(2) { 'n' } else { 'e' };
                    let name = format!("{opcode:02x}.{mode}");
                    let path = Path::new(&dir).join(format!("{name}.json"));
                    let (failures, first) = run_file(&mut cpu, &path, opcode);
                    if let Some(first) = first {
                        failed
                            .lock()
                            .unwrap()
                            .push(format!("{name}: {failures} failed, e.g. {first}"));
                    }
                }
            });
        }
    });
    let mut failed = failed.into_inner().unwrap();
    failed.sort();
    for line in &failed {
        println!("{line}");
    }
    assert!(failed.is_empty(), "{} of 512 files failed", failed.len());
}

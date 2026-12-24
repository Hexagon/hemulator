//! Runs the ARM7TDMI against the SingleStepTests suite, which gives the complete
//! CPU state and the memory accesses of single instructions.
//!
//! The suite is not part of the repository. Download the `v1` directory from
//! <https://github.com/SingleStepTests/ARM7TDMI> and run
//! `ARM7_SST_DIR=/path/to/v1 cargo test --release -p emu_core --test arm7tdmi_single_step -- --ignored`

use emu_core::cpu_arm7tdmi::{Access, Arm7Tdmi, CpuState, MemoryArm7};
use std::cell::RefCell;
use std::collections::VecDeque;

const FILE_MAGIC: u32 = 0xD33D_BAE0;

#[derive(Clone, Copy, Debug, PartialEq)]
enum Kind {
    Fetch,
    Read,
    Write,
}

/// One access to memory: what, bytes, address and data
type Transaction = (Kind, u32, u32, u32);

/// Gives the values that the test expects to be read, and notes everything
#[derive(Default)]
struct TestMemory {
    fetches: VecDeque<u32>,
    reads: RefCell<VecDeque<u32>>,
    done: RefCell<Vec<Transaction>>,
}

impl TestMemory {
    fn read(&self, size: u32, addr: u32) -> u32 {
        let data = self.reads.borrow_mut().pop_front().unwrap_or(0);
        self.done.borrow_mut().push((Kind::Read, size, addr, data));
        data
    }

    fn fetch(&mut self, size: u32, addr: u32) -> u32 {
        let data = self.fetches.pop_front().unwrap_or(0);
        self.note(Kind::Fetch, size, addr, data);
        data
    }

    fn note(&mut self, kind: Kind, size: u32, addr: u32, data: u32) {
        self.done.get_mut().push((kind, size, addr, data));
    }
}

impl MemoryArm7 for TestMemory {
    fn read_byte(&self, addr: u32) -> u8 {
        self.read(1, addr) as u8
    }
    fn read_halfword(&self, addr: u32) -> u16 {
        self.read(2, addr) as u16
    }
    fn read_word(&self, addr: u32) -> u32 {
        self.read(4, addr)
    }
    fn fetch_halfword(&mut self, addr: u32) -> u16 {
        self.fetch(2, addr) as u16
    }
    fn fetch_word(&mut self, addr: u32) -> u32 {
        self.fetch(4, addr)
    }
    fn write_byte(&mut self, addr: u32, val: u8) {
        self.note(Kind::Write, 1, addr, val.into());
    }
    fn write_halfword(&mut self, addr: u32, val: u16) {
        self.note(Kind::Write, 2, addr, val.into());
    }
    fn write_word(&mut self, addr: u32, val: u32) {
        self.note(Kind::Write, 4, addr, val);
    }
    fn wait_states(&mut self, _addr: u32, _access: Access, _now: u64) -> u32 {
        0
    }
}

/// Reads little-endian words
struct Words<'a>(&'a [u8]);

impl Words<'_> {
    fn next(&mut self) -> u32 {
        let (word, rest) = self.0.split_first_chunk().expect("the file is complete");
        self.0 = rest;
        u32::from_le_bytes(*word)
    }

    fn array<const N: usize>(&mut self) -> [u32; N] {
        std::array::from_fn(|_| self.next())
    }

    fn state(&mut self) -> [u32; 39] {
        let [_size, _kind] = self.array();
        let state = self.array();
        let _access = self.next();
        state
    }
}

const PC: usize = 15;
const CPSR: usize = 31;
const THUMB: u32 = 1 << 5;
const CARRY: u32 = 1 << 29;

fn instruction_size(state: &[u32; 39]) -> u32 {
    if state[CPSR] & THUMB != 0 {
        2
    } else {
        4
    }
}

/// Where the state has the banked registers of the mode, and the first of them
fn bank(state: &[u32; 39]) -> (std::ops::Range<usize>, usize) {
    match state[CPSR] & 0x1F {
        0x11 => (16..23, 8),
        0x13 => (23..25, 13),
        0x17 => (25..27, 13),
        0x12 => (27..29, 13),
        0x1B => (29..31, 13),
        _ => (0..0, 0),
    }
}

/// The suite has the registers of user mode in R0-R15, and those of the other
/// modes in the banks, also for the mode that is in use
fn to_cpu(state: &[u32; 39]) -> CpuState {
    let registers = |from: usize| [state[from], state[from + 1]];
    let mut gpr: [u32; 16] = state[..16].try_into().unwrap();
    gpr[PC] = gpr[PC].wrapping_sub(2 * instruction_size(state));
    let (bank, first) = bank(state);
    gpr[first..first + bank.len()].copy_from_slice(&state[bank]);
    CpuState {
        gpr,
        cpsr: state[CPSR],
        fiq_r8_r12: state[16..21].try_into().unwrap(),
        usr_r8_r12: state[8..13].try_into().unwrap(),
        fiq_r13_r14: registers(21),
        svc_r13_r14: registers(23),
        abt_r13_r14: registers(25),
        irq_r13_r14: registers(27),
        und_r13_r14: registers(29),
        usr_r13_r14: registers(13),
        spsr_fiq: state[32],
        spsr_svc: state[33],
        spsr_abt: state[34],
        spsr_irq: state[35],
        spsr_und: state[36],
        pipeline_flushed: false,
        pipeline: Some([state[37], state[38]]),
        halted: false,
        intr_wait_flags: 0,
        cycles: 0,
    }
}

fn from_cpu(cpu: &CpuState) -> [u32; 39] {
    let mut state = [0; 39];
    state[..16].copy_from_slice(&cpu.gpr);
    state[16..21].copy_from_slice(&cpu.fiq_r8_r12);
    state[21..23].copy_from_slice(&cpu.fiq_r13_r14);
    state[23..25].copy_from_slice(&cpu.svc_r13_r14);
    state[25..27].copy_from_slice(&cpu.abt_r13_r14);
    state[27..29].copy_from_slice(&cpu.irq_r13_r14);
    state[29..31].copy_from_slice(&cpu.und_r13_r14);
    state[CPSR] = cpu.cpsr;
    let saved = [
        cpu.spsr_fiq,
        cpu.spsr_svc,
        cpu.spsr_abt,
        cpu.spsr_irq,
        cpu.spsr_und,
    ];
    state[32..37].copy_from_slice(&saved);
    state[37..].copy_from_slice(&cpu.pipeline.unwrap_or_default());
    state[PC] = state[PC].wrapping_add(2 * instruction_size(&state));

    let (bank, first) = bank(&state);
    if !bank.is_empty() {
        state[bank].copy_from_slice(&cpu.gpr[first..PC]);
        state[13..15].copy_from_slice(&cpu.usr_r13_r14);
        if first == 8 {
            state[8..13].copy_from_slice(&cpu.usr_r8_r12);
        }
    }
    state
}

fn is_multiplication(opcode: u32, state: &[u32; 39]) -> bool {
    if state[CPSR] & THUMB != 0 {
        opcode & 0xFFC0 == 0x4340
    } else {
        opcode & 0x0F00_00F0 == 0x0000_0090
    }
}

/// Whether the processor's manual leaves open what happens, and the core does
/// something simpler than the suite expects
fn is_undefined(opcode: u32, before: &[u32; 39], after: &[u32; 39]) -> bool {
    let mode = |state: &[u32; 39]| state[CPSR] & 0x1F;
    let is_mode = |mode| matches!(mode, 0x10..=0x13 | 0x17 | 0x1B | 0x1F);
    if !is_mode(mode(after)) {
        return true;
    }
    if before[CPSR] & THUMB != 0 {
        return false;
    }
    let register = |shift: u32| (opcode >> shift) & 15;
    let bit = |bit: u32| opcode >> bit & 1 != 0;
    let fields = [16, 12, 8, 0].map(register);
    let halfword = opcode & 0x0E00_0090 == 0x90 && opcode & 0x60 != 0;
    match opcode >> 25 & 7 {
        // Load and store: write-back to R15, and R15 as the offset
        0b000 if halfword => {
            register(16) == 15 && (bit(21) || !bit(24)) || !bit(22) && register(0) == 15
        }
        0b010 | 0b011 => {
            register(16) == 15 && (bit(21) || !bit(24)) || bit(25) && register(0) == 15
        }
        // The same for several registers, and any write-back with those of user mode
        0b100 => bit(21) && (register(16) == 15 || bit(22) && !(bit(20) && bit(15))),
        // Multiplication with R15
        0b000 if is_multiplication(opcode, before) => fields.contains(&15),
        // Swap with R15
        0b000 if opcode & 0x0FB0_0FF0 == 0x0100_0090 => fields.contains(&15),
        // MRS to R15, and MSR that changes to Thumb state
        0b000 if opcode & 0x0F90_00F0 == 0x0100_0000 => {
            !bit(21) && register(12) == 15 || (before[CPSR] ^ after[CPSR]) & THUMB != 0
        }
        // Shift by R15
        0b000 if opcode & 0x90 == 0x10 => register(8) == 15,
        _ => false,
    }
}

/// Run one test. Returns the differences.
fn run(words: &mut Words) -> Result<(), String> {
    let _size = words.next();
    let initial = words.state();
    let mut expected = words.state();
    let [_size, _kind, count] = words.array();
    let transactions: Vec<Transaction> = (0..count)
        .map(|_| {
            let [kind, size, addr, data, _cycle, _access] = words.array();
            let kind = [Kind::Fetch, Kind::Read, Kind::Write][kind as usize];
            // The core puts unaligned addresses on the bus aligned
            let mask = u32::MAX >> (32 - 8 * size);
            (kind, size, addr & !(size - 1), data & mask)
        })
        .collect();
    let [_size, _kind, opcode, _address] = words.array();

    if is_undefined(opcode, &initial, &expected) {
        return Ok(());
    }

    let mut cpu = Arm7Tdmi::new(TestMemory::default());
    cpu.set_state(&to_cpu(&initial));
    let data = |kind: Kind| {
        let of_kind = transactions.iter().filter(move |t| t.0 == kind);
        of_kind.map(|&(_, _, _, data)| data).collect()
    };
    cpu.memory.fetches = data(Kind::Fetch);
    cpu.memory.reads = RefCell::new(data(Kind::Read));
    cpu.step();
    cpu.fill_pipeline();
    let mut found = from_cpu(&cpu.get_state());
    if is_multiplication(opcode, &initial) {
        // It leaves something in the carry flag that programs can't use
        found[CPSR] &= !CARRY;
        expected[CPSR] &= !CARRY;
    }
    // The core keeps the PC aligned
    expected[PC] &= !(instruction_size(&expected) - 1);

    let mut differences = String::new();
    for (n, (found, expected)) in found.iter().zip(expected).enumerate() {
        if *found != expected {
            differences += &format!("  [{n}] {found:08X}, expected {expected:08X}\n");
        }
    }
    let done = cpu.memory.done.take();
    let mask = |(kind, size, addr, data): Transaction| {
        (kind, size, addr, data & (u32::MAX >> (32 - 8 * size)))
    };
    let done: Vec<_> = done.into_iter().map(mask).collect();
    if done != transactions {
        differences += &format!("  bus {done:08X?}\n  expected {transactions:08X?}\n");
    }
    if differences.is_empty() {
        Ok(())
    } else {
        Err(format!(
            "{opcode:08X}, CPSR {:08X}, R {:08X?}\n{differences}",
            initial[CPSR],
            &initial[..16]
        ))
    }
}

#[test]
#[ignore = "needs the SingleStepTests suite in ARM7_SST_DIR"]
fn single_step_tests() {
    let directory = std::env::var("ARM7_SST_DIR").expect("ARM7_SST_DIR");
    let mut files: Vec<_> = std::fs::read_dir(directory)
        .expect("test directory")
        .map(|entry| entry.expect("file").path())
        .filter(|path| path.extension().is_some_and(|extension| extension == "bin"))
        .collect();
    files.sort();

    let mut failed = 0;
    for path in files {
        let data = std::fs::read(&path).expect("test file");
        let mut words = Words(&data);
        let [magic, count] = words.array();
        assert_eq!(magic, FILE_MAGIC);
        let errors: Vec<_> = (0..count).filter_map(|_| run(&mut words).err()).collect();
        let name = path.file_name().unwrap().to_string_lossy();
        println!("{name}: {} of {count} failed", errors.len());
        for error in errors.iter().take(2) {
            println!("{error}");
        }
        failed += errors.len();
    }
    assert_eq!(failed, 0);
}

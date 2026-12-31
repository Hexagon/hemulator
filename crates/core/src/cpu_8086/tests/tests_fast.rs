//! `run` against `step`: the same code from the same state must give the
//! same registers, flags and memory

use crate::code_watch::CodeWatch;
use crate::cpu_8086::{k6, Cpu8086, CpuModel, Memory8086};
use crate::x87::{Layout, MAX_OPERAND, X87};

const SIZE: usize = 1 << 20;

/// Where a device is instead of RAM: `run` has to use `read` and `write`
const DEVICE: std::ops::Range<u32> = 0xA0000..0xC0000;

/// 1 MB of RAM; `fast` decides whether `run` may use it
struct Ram {
    data: Vec<u8>,
    watch: CodeWatch,
    fast: bool,
    /// The writes to [`DEVICE`]
    device: Vec<(u32, u8)>,
    /// Ports read through `io_read_in_run`, with the time
    read_in_run: Vec<(u16, u32)>,
    /// Calls of `write_block` that were taken
    blocks: u32,
}

impl Memory8086 for Ram {
    fn read(&self, addr: u32) -> u8 {
        self.data[addr as usize % SIZE]
    }
    fn write(&mut self, addr: u32, val: u8) {
        self.data[addr as usize % SIZE] = val;
        self.watch.written(addr as usize % SIZE);
        if DEVICE.contains(&addr) {
            self.device.push((addr, val));
        }
    }
    /// The upper half of the device takes blocks
    fn write_block(&mut self, addr: u32, data: &[u8]) -> bool {
        let last = addr + data.len() as u32 - 1;
        if addr < 0xB0000 || !DEVICE.contains(&last) {
            return false;
        }
        self.blocks += 1;
        for (i, &v) in data.iter().enumerate() {
            self.write(addr + i as u32, v);
        }
        true
    }
    fn ram(&self) -> &[u8] {
        if self.fast {
            &self.data
        } else {
            &[]
        }
    }
    fn ram_mut(&mut self) -> &mut [u8] {
        &mut self.data
    }
    fn ram_page(&self, addr: u32) -> Option<u32> {
        (!DEVICE.contains(&addr)).then_some(addr % SIZE as u32)
    }
    fn code_watch(&mut self) -> Option<&mut CodeWatch> {
        Some(&mut self.watch)
    }
    /// Ports 10h-1Fh answer during a run, the others only to `step`
    fn io_read_in_run(&mut self, port: u16, cycles: u32) -> Option<u8> {
        if !(0x10..0x20).contains(&port) {
            return None;
        }
        self.read_in_run.push((port, cycles));
        Some(0xA0 | port as u8 & 0x0F)
    }
    fn io_read(&mut self, port: u16) -> u8 {
        port as u8
    }
}

type Cpu = Cpu8086<Ram>;

/// xorshift
struct Random(u64);

impl Random {
    fn next(&mut self) -> u32 {
        self.0 ^= self.0 << 13;
        self.0 ^= self.0 >> 7;
        self.0 ^= self.0 << 17;
        (self.0 >> 16) as u32
    }
    /// Values around the interesting limits as well as any others
    fn value(&mut self) -> u32 {
        let v = self.next();
        match self.next() % 8 {
            0 => v & 0xFF,
            1 => 0xFFFF_FFFF - (v & 3),
            2 => 0x8000_0000u32.wrapping_add(v & 3).wrapping_sub(2),
            3 => 0x7FFF + (v & 3),
            4 => v & 3,
            _ => v,
        }
    }
}

fn cpu(fast: bool, model: CpuModel) -> Cpu {
    Cpu8086::with_model(
        Ram {
            data: vec![0; SIZE],
            watch: CodeWatch::new(SIZE),
            fast,
            device: Vec::new(),
            read_in_run: Vec::new(),
            blocks: 0,
        },
        model,
    )
}

/// Flat 32-bit code, or 16-bit code with 64 KB segments, both in protected
/// mode
fn protect(cpu: &mut Cpu, code32: bool) {
    let gdt: [[u8; 8]; 3] = if code32 {
        [
            [0; 8],
            [0xFF, 0xFF, 0, 0, 0, 0x9B, 0xCF, 0],
            [0xFF, 0xFF, 0, 0, 0, 0x93, 0xCF, 0],
        ]
    } else {
        [
            [0; 8],
            [0xFF, 0xFF, 0, 0, 1, 0x9B, 0, 0],
            [0xFF, 0xFF, 0, 0, 2, 0x93, 0, 0],
        ]
    };
    for (i, byte) in gdt.concat().iter().enumerate() {
        cpu.memory.write(0x500 + i as u32, *byte);
    }
    cpu.protected_mode_mut().gdtr.base = 0x500;
    cpu.protected_mode_mut().gdtr.limit = 0x17;
    cpu.protected_mode_mut().msw |= 1;
    cpu.on_cr0_written(false);
    let d = cpu.read_descriptor(8).unwrap();
    cpu.cs = 8;
    cpu.seg_cache[1] = d.to_cache(8);
    for i in [0, 2, 3, 4, 5] {
        assert!(cpu.load_segment(i, 16));
    }
}

fn registers(cpu: &Cpu) -> [u32; 10] {
    [
        cpu.ax, cpu.cx, cpu.dx, cpu.bx, cpu.sp, cpu.bp, cpu.si, cpu.di, cpu.ip, cpu.flags,
    ]
}

/// Flags left undefined, and set in another way by `step`
fn undefined(code: &[u8]) -> u32 {
    let mut code = code;
    while matches!(code[0], 0x66 | 0x67) {
        code = &code[1..];
    }
    let next = code.get(1).copied().unwrap_or(0);
    let reg = next >> 3 & 7;
    match (code[0], next) {
        // OR, AND, XOR, TEST: AF
        (0x08..=0x0D | 0x20..=0x25 | 0x30..=0x35 | 0x84 | 0x85 | 0xA8 | 0xA9, _) => 0x10,
        (0x80..=0x83, _) if matches!(reg, 1 | 4 | 6) => 0x10,
        (0xF6 | 0xF7, _) if reg < 2 => 0x10,
        // Shifts: OF beyond a count of 1, AF
        (0xC0 | 0xC1 | 0xD0..=0xD3, _) => 0x810,
        (0x0F, 0xA4 | 0xA5 | 0xAC | 0xAD) => 0x810,
        // MUL and IMUL: only CF and OF
        (0xF6 | 0xF7, _) if reg == 4 || reg == 5 => 0xD4,
        (0x69 | 0x6B, _) | (0x0F, 0xAF) => 0xD4,
        // Bit tests: only CF. Bit scans: only ZF.
        (0x0F, 0xA3 | 0xAB | 0xB3 | 0xBB | 0xBA) => 0x8D4,
        (0x0F, 0xBC | 0xBD) => 0x895,
        _ => 0,
    }
}

/// Machine code of a random instruction. Memory operands stay in the data
/// area through the registers that `compare` sets.
fn instruction(random: &mut Random, code32: bool, p6: bool) -> Vec<u8> {
    let mut code = Vec::new();
    let mut w = if code32 { 4 } else { 2 };
    if random.next().is_multiple_of(4) {
        code.push(0x66);
        w = 6 - w;
    }
    let mut a32 = code32;
    if random.next().is_multiple_of(8) {
        code.push(0x67);
        a32 = !a32;
    }
    const PLAIN: [u8; 24] = [
        0x98, 0x99, 0x9C, 0x9E, 0x9F, 0xF5, 0xF8, 0xF9, 0xFC, 0xFD, 0x60, 0x61, 0xC9, 0xA4, 0xA5,
        0xAA, 0xAB, 0xAC, 0xAD, 0xA6, 0xA7, 0xAE, 0xAF, 0x90,
    ];
    const WITH_MOD_RM: [u8; 28] = [
        0x84, 0x85, 0x86, 0x87, 0x88, 0x89, 0x8A, 0x8B, 0x8D, 0x69, 0x6B, 0x80, 0x81, 0x83, 0xC0,
        0xC1, 0xD0, 0xD1, 0xD2, 0xD3, 0xF6, 0xF7, 0xFE, 0xFF, 0xC6, 0xC7, 0x8F, 0x8C,
    ];
    const TWO_BYTES: [u8; 28] = [
        0xA3, 0xAB, 0xB3, 0xBB, 0xBA, 0xA4, 0xA5, 0xAC, 0xAD, 0xAF, 0xB6, 0xB7, 0xBE, 0xBF, 0xBC,
        0xBD, 0x90, 0x92, 0x94, 0x96, 0x98, 0x9A, 0x9C, 0x9F, 0xB0, 0xB1, 0xC0, 0xC1,
    ];
    let pick = |random: &mut Random, list: &[u8]| list[random.next() as usize % list.len()];
    let mut immediate = 0;
    let opcode;
    match random.next() % 8 {
        0 => {
            let repeat = random.next() % 8;
            let op = pick(random, &PLAIN);
            if repeat < 2 && op >= 0xA4 {
                code.push(0xF2 + repeat as u8);
            }
            code.push(op);
            return code;
        }
        1 => {
            // One register in the opcode
            let op = match random.next() % 5 {
                0 => 0x40,
                1 => 0x50,
                2 => 0x90,
                3 => 0xB0,
                _ => 0xB8,
            } + random.next() as u8 % 16;
            let op = if op >= 0xC0 { op - 8 } else { op };
            let op = if (0x98..0xA0).contains(&op) { 0x91 } else { op };
            code.push(op);
            let n = match op {
                0xB0..=0xB7 => 1,
                0xB8..=0xBF => w,
                _ => 0,
            };
            code.extend(&random.value().to_le_bytes()[..n]);
            return code;
        }
        2 => {
            // Accumulator and immediate, PUSH immediate
            let op = match random.next() % 10 {
                n @ 0..=7 => (n * 8 + 4 + random.next() % 2) as u8,
                8 => 0xA8 + random.next() as u8 % 2,
                _ => [0x68, 0x6A][random.next() as usize % 2],
            };
            code.push(op);
            let n = if op == 0x68 || (op & 1 == 1) { w } else { 1 };
            code.extend(&random.value().to_le_bytes()[..n]);
            return code;
        }
        3 => {
            // Short conditional jump over nothing
            code.push(0x70 + random.next() as u8 % 16);
            code.push(0);
            return code;
        }
        4 => {
            code.push(0x0F);
            // CMOVcc
            opcode = if p6 && random.next() & 1 == 0 {
                0x40 + random.next() as u8 % 16
            } else {
                pick(random, &TWO_BYTES)
            };
            code.push(opcode);
            if matches!(opcode, 0xBA | 0xA4 | 0xAC) {
                immediate = 1;
            }
        }
        5 => {
            opcode = (random.next() % 8 * 8 + random.next() % 4) as u8;
            code.push(opcode);
        }
        _ => {
            opcode = pick(random, &WITH_MOD_RM);
            code.push(opcode);
            immediate = match opcode {
                0x69 | 0x81 | 0xC7 => w,
                0x6B | 0x80 | 0x83 | 0xC0 | 0xC1 | 0xC6 => 1,
                _ => 0,
            };
        }
    }
    let two = code.len() > 1 && code[code.len() - 2] == 0x0F;
    let mut reg = random.next() as u8 % 8;
    match opcode {
        _ if two && opcode == 0xBA => reg |= 4,
        _ if two => {}
        0xFF if reg > 1 => reg = 6,
        0xFE => reg &= 1,
        0xC6 | 0xC7 | 0x8F => reg = 0,
        0x8C => reg %= 6,
        0xF6 | 0xF7 if reg < 2 => {
            reg = 0;
            immediate = if opcode == 0xF6 { 1 } else { w };
        }
        // SAL is another opcode for SHL
        0xC0 | 0xC1 | 0xD0..=0xD3 if reg == 6 => reg = 4,
        _ => {}
    }
    let kind = random.next() % 5;
    if kind < 3 && opcode != 0x8D {
        code.push(0xC0 | reg << 3 | (random.next() as u8 % 8));
    } else if a32 {
        // [EBX+disp8], [ESI+disp32], [EBP+ESI*n+disp8]
        match random.next() % 3 {
            0 => code.extend([0x43 | reg << 3, random.next() as u8]),
            1 => {
                code.push(0x86 | reg << 3);
                code.extend((random.next() & 0xFFF).to_le_bytes());
            }
            _ => code.extend([
                0x44 | reg << 3,
                ((random.next() % 4) << 6) as u8 | 0x35,
                random.next() as u8,
            ]),
        }
    } else {
        code.push([0x40, 0x42, 0x47, 0x44, 0x04, 0x07][random.next() as usize % 6] | reg << 3);
        if code[code.len() - 1] & 0x40 != 0 {
            code.push(random.next() as u8 & 0x7F);
        }
    }
    code.extend(&random.value().to_le_bytes()[..immediate]);
    code
}

/// Machine code of a random x87 or MMX instruction
fn float_instruction(random: &mut Random, code32: bool) -> Vec<u8> {
    let mut code = Vec::new();
    if random.next().is_multiple_of(16) {
        code.push(0x66);
    }
    let kind = random.next() % 32;
    if kind == 0 {
        code.push(0x9B);
        return code;
    }
    if kind == 1 {
        code.extend([0x0F, 0x77]);
        return code;
    }
    let mut shift = false;
    if kind < 10 {
        code.push(0x0F);
        loop {
            let op = random.next() as u8;
            if op != 0x77 && Cpu::is_mmx_opcode(op) {
                shift = (0x71..=0x73).contains(&op);
                code.push(op);
                break;
            }
        }
    } else {
        code.push(0xD8 + random.next() as u8 % 8);
    }
    let mod_rm = random.next() as u8;
    if shift || random.next() & 1 == 0 {
        code.push(0xC0 | mod_rm);
        if shift {
            code.push(random.next() as u8 % 80);
        }
    } else if code32 {
        // [EBX+disp8]
        code.extend([0x43 | mod_rm & 0x38, random.next() as u8]);
    } else {
        // [BX+disp8]
        code.extend([0x47 | mod_rm & 0x38, random.next() as u8 & 0x7F]);
    }
    code
}

/// Machine code of a random instruction that came with the Pentium III. Most
/// addresses are multiples of 16.
fn sse_instruction(random: &mut Random) -> Vec<u8> {
    let mut code = Vec::new();
    let mut op;
    loop {
        op = random.next() as u8;
        if Cpu::is_sse_opcode(op) || Cpu::is_new_mmx_opcode(op) {
            break;
        }
    }
    if Cpu::is_sse_opcode(op) && random.next() & 1 == 0 {
        code.push(0xF3);
    }
    code.extend([0x0F, op]);
    let reg = random.next() as u8 & 0x38;
    if random.next() & 1 == 0 {
        code.push(0xC0 | reg | (random.next() as u8 % 8));
    } else {
        let at = random.next() as u8;
        let aligned = !random.next().is_multiple_of(8);
        code.extend([0x43 | reg, if aligned { at & 0xF0 } else { at }]);
    }
    if matches!(op, 0x70 | 0xC2 | 0xC4..=0xC6) {
        code.push(random.next() as u8);
    }
    code
}

/// Numbers that programs use
fn float(random: &mut Random) -> f64 {
    let v = (random.next() as i32 >> (random.next() % 28)) as f64;
    match random.next() % 4 {
        0 => v,
        1 => v / 256.0,
        2 => v / 3.0,
        _ => 1.0 / v,
    }
}

/// Machine code of a random instruction of the K6-2
fn now_instruction(random: &mut Random) -> Vec<u8> {
    let reg = random.next() as u8 & 0x38;
    let operand = if random.next() & 1 == 0 {
        vec![0xC0 | reg | (random.next() as u8 % 8)]
    } else {
        vec![0x43 | reg, random.next() as u8]
    };
    match random.next() % 32 {
        0 => return vec![0x0F, 0x0E],
        1 => return [&[0x0F, 0x0D][..], &operand].concat(),
        _ => {}
    }
    let op = loop {
        let op = random.next() as u8;
        // Sometimes one that is not there
        if k6::is_operation(op) || random.next().is_multiple_of(512) {
            break op;
        }
    };
    [&[0x0F, 0x0F][..], &operand, &[op]].concat()
}

fn compare(seed: u64, model: CpuModel, mode: u32, rounds: u32) {
    compare_with(seed, model, mode, rounds, false);
}

fn compare_with(seed: u64, model: CpuModel, mode: u32, rounds: u32, floats: bool) {
    let mut random = Random(seed);
    let mut slow = cpu(false, model);
    let mut fast = cpu(true, model);
    let code32 = mode >= 2;
    let sse = floats && model.supports_sse_instructions();
    let now = floats && model.supports_3dnow_instructions();
    for i in 0x20000..0x40000 {
        let v = random.next() as u8;
        slow.memory.data[i] = v;
        fast.memory.data[i] = v;
    }
    if floats {
        for i in (0x20000..0x40000).step_by(8) {
            let bytes = if random.next() & 1 == 0 {
                float(&mut random).to_le_bytes()
            } else {
                let [a, b] = [0; 2].map(|_| (float(&mut random) as f32).to_le_bytes());
                [a, b].concat().try_into().unwrap()
            };
            slow.memory.data[i..i + 8].copy_from_slice(&bytes);
            fast.memory.data[i..i + 8].copy_from_slice(&bytes);
        }
    }
    for cpu in [&mut slow, &mut fast] {
        match mode {
            0 => {
                cpu.cs = 0x1000;
                cpu.ds = 0x2000;
                cpu.es = 0x2000;
                cpu.ss = 0x2000;
                cpu.reset_segment_caches();
            }
            _ => protect(cpu, code32),
        }
        if mode == 3 {
            // Data and stack from 22000h up, in a segment that grows down
            for (i, byte) in [0xFF, 0x1F, 0, 0, 0, 0x97, 0x42, 0].iter().enumerate() {
                cpu.memory.write(0x510 + i as u32, *byte);
            }
            for i in [0, 2, 3, 4, 5] {
                assert!(cpu.load_segment(i, 16));
            }
        }
    }
    let mut failures = Vec::new();
    let mut failed = std::collections::BTreeSet::new();
    let mut executed = 0;
    let (cs, segment) = (slow.cs, slow.seg_cache[1]);
    let (code_base, data) = if code32 { (0x10000, 0x20000) } else { (0, 0) };
    for round in 0..rounds {
        // A new block every time, over the old ones
        let start = 0x100 + (round % 64) * 0x40;
        let mut code = if sse && random.next() & 3 != 0 {
            sse_instruction(&mut random)
        } else if now && random.next() & 1 == 0 {
            now_instruction(&mut random)
        } else if floats {
            float_instruction(&mut random, code32)
        } else {
            instruction(&mut random, code32, model.supports_p6_instructions())
        };
        let ignored = undefined(&code);
        let shown = code.clone();
        code.push(0xF4);
        for (i, byte) in code.iter().enumerate() {
            slow.memory.write(0x10000 + start + i as u32, *byte);
            fast.memory.write(0x10000 + start + i as u32, *byte);
        }
        let mut r: [u32; 8] = std::array::from_fn(|_| random.value());
        r[1] = (random.next() % 12) | (random.next() & 0x60);
        let near = |random: &mut Random| data + 0x4000 + (random.next() & 0x1FFF);
        for i in [3, 4, 5, 6, 7] {
            r[i] = near(&mut random);
        }
        r[6] = data + 0x1000 + (random.next() & 0x1FFF);
        r[5] = data + 0x2000 + (random.next() & 0xFFF);
        if code32 {
            // Scaled by up to 8
            r[6] -= data;
        }
        let flags = random.next() & 0xCD5 | 2;
        for cpu in [&mut slow, &mut fast] {
            [
                cpu.ax, cpu.cx, cpu.dx, cpu.bx, cpu.sp, cpu.bp, cpu.si, cpu.di,
            ] = r;
            cpu.ip = code_base + start;
            // An exception without a handler stopped it
            cpu.shutdown = false;
            cpu.halted = false;
            cpu.cs = cs;
            cpu.seg_cache[1] = segment;
            cpu.flags = flags;
        }
        if floats && round % 16 == 0 {
            // Without the invalid numbers and exceptions that pile up
            let mut fpu = X87::new();
            let layout = Layout {
                op32: true,
                protected: true,
            };
            let control = [0x007Fu16, 0x027F, 0x037F, 0x0C7F][random.next() as usize % 4];
            fpu.load(0xD9, 0x28, &control.to_le_bytes(), layout);
            for _ in 0..5 {
                let v = float(&mut random).to_le_bytes();
                fpu.load(0xDD, 0x00, &v, layout);
            }
            slow.fpu = fpu.clone();
            fast.fpu = fpu;
        }
        if sse && round % 16 == 0 {
            // Any rounding, and sometimes an exception that is not masked
            let mut mxcsr = 0x1F80 | random.next() & 0xE03F;
            if round % 64 == 0 {
                mxcsr &= !(0x80 << (random.next() % 6));
            }
            for register in 0..8 {
                let v = std::array::from_fn(|_| (float(&mut random) as f32).to_bits());
                (slow.xmm[register], fast.xmm[register]) = (v, v);
            }
            for cpu in [&mut slow, &mut fast] {
                (cpu.cr4, cpu.mxcsr) = (0x600, mxcsr);
            }
        }
        if floats {
            // Aligned in most cases
            for cpu in [&mut slow, &mut fast] {
                let aligned = if sse { 15 } else { 7 };
                cpu.bx = cpu.bx & !aligned | (round % 8 == 0) as u32;
            }
        }
        slow.step();
        if slow.cs != cs || slow.shutdown {
            // An exception
            if fast.run(1) == 0 {
                fast.step();
            }
        } else {
            let mut n = 0;
            while fast.ip != slow.ip {
                if fast.run(1) == 0 {
                    fast.step();
                } else {
                    executed += 1;
                }
                n += 1;
                assert!(n < 1000, "{shown:02X?} does not end");
            }
        }
        let (mut a, mut b) = (registers(&slow), registers(&fast));
        a[9] &= !ignored;
        b[9] &= !ignored;
        // Comparing all memory every time takes too long
        let same = round % 64 != 63 || slow.memory.data == fast.memory.data;
        let same_sse = (slow.xmm, slow.mxcsr) == (fast.xmm, fast.mxcsr);
        let same_fpu = !floats || same_sse && fpu_state(&slow.fpu) == fpu_state(&fast.fpu);
        if a != b || !same || !same_fpu {
            failed.insert(shown[..shown.len().min(2)].to_vec());
            failures.push(format!(
                "{shown:02X?} from {r:08X?} {flags:X}, equal: memory {same}, FPU {same_fpu}\n{a:08X?}\n{b:08X?}"
            ));
            if floats {
                failures.push(format!("{:X?}\n{:X?}", slow.fpu, fast.fpu));
                fast.fpu = slow.fpu.clone();
                (fast.xmm, fast.mxcsr) = (slow.xmm, slow.mxcsr);
            }
            fast.memory.data.copy_from_slice(&slow.memory.data);
            fast.memory.watch.all_written();
        }
    }
    assert!(executed > rounds / 2, "only {executed}");
    if !failed.is_empty() {
        eprintln!("Failed: {failed:02X?}");
    }
    let shown = &failures[..failures.len().min(12)];
    assert!(
        shown.is_empty(),
        "{} failures:\n{}",
        failures.len(),
        shown.join("\n")
    );
}

/// All registers and words of an FPU, as FNSAVE stores them
fn fpu_state(fpu: &X87) -> [u8; MAX_OPERAND] {
    let mut image = [0; MAX_OPERAND];
    let layout = Layout {
        op32: true,
        protected: true,
    };
    fpu.clone().store(0xDD, 0x30, &mut image, layout);
    image
}

#[test]
fn run_is_step_floating_point_and_mmx() {
    compare_with(4, CpuModel::IntelPentiumMMX, 1, 40_000, true);
    compare_with(5, CpuModel::IntelPentiumMMX, 2, 100_000, true);
    compare_with(7, CpuModel::IntelPentiumII, 2, 60_000, true);
}

#[test]
fn run_is_step_sse() {
    compare_with(10, CpuModel::IntelPentiumIII, 2, 150_000, true);
}

#[test]
fn run_is_step_3dnow() {
    compare_with(11, CpuModel::AmdK62, 2, 100_000, true);
}

#[test]
fn run_is_step_segments_that_grow_down() {
    compare(6, CpuModel::IntelPentium, 3, 60_000);
}

#[test]
fn run_is_step_real_mode() {
    compare(1, CpuModel::Intel80486, 0, 60_000);
}

#[test]
fn run_is_step_16_bit_segments() {
    compare(2, CpuModel::Intel80386, 1, 60_000);
}

#[test]
fn run_is_step_32_bit_segments() {
    compare(3, CpuModel::IntelPentiumMMX, 2, 60_000);
    compare(8, CpuModel::IntelPentiumII, 2, 60_000);
    compare(9, CpuModel::IntelPentiumII, 0, 20_000);
}

/// Put `code` at `at` and execute from there until HLT
fn execute(code: &[u8], at: u32) -> Cpu {
    let mut cpu = cpu(true, CpuModel::IntelPentium);
    protect(&mut cpu, true);
    for (i, byte) in code.iter().enumerate() {
        cpu.memory.write(at + i as u32, *byte);
    }
    cpu.ip = at;
    cpu.sp = 0x9000;
    for _ in 0..10_000 {
        if cpu.halted {
            return cpu;
        }
        if cpu.run(50) == 0 {
            cpu.step();
        }
    }
    panic!("does not end");
}

#[test]
fn ports_are_read_during_a_run_when_the_machine_offers_it() {
    // mov edx, 0x12 / in al, dx / mov bl, al / in al, 0x15 / mov bh, al /
    // in al, 0x80 / hlt
    let code = [
        0xBA, 0x12, 0, 0, 0, 0xEC, 0x88, 0xC3, 0xE4, 0x15, 0x88, 0xC7, 0xE4, 0x80, 0xF4,
    ];
    let cpu = execute(&code, 0x10000);
    assert_eq!(cpu.bx & 0xFFFF, 0xA5A2);
    // Port 80h was left to `step`
    assert_eq!(cpu.ax & 0xFF, 0x80);
    let reads = &cpu.memory.read_in_run;
    assert_eq!((reads[0].0, reads[1].0, reads.len()), (0x12, 0x15, 2));
    // The time is that of the start of each IN: the second one comes after
    // IN (8 clocks) and MOV BL
    assert_eq!(reads[1].1 - reads[0].1, 9);
}

#[test]
fn ports_are_not_read_during_a_run_without_the_right() {
    // Ring 3 with IOPL 0 and no I/O bitmap: in al, 0x15 / hlt
    let mut cpu = cpu(true, CpuModel::IntelPentium);
    protect(&mut cpu, true);
    cpu.memory.write(0x10000, 0xE4);
    cpu.memory.write(0x10001, 0x15);
    cpu.ip = 0x10000;
    cpu.cs |= 3;
    assert_eq!(cpu.run(50), 0);
    assert!(cpu.memory.read_in_run.is_empty());
    assert_eq!(cpu.ip, 0x10000);
}

#[test]
fn changed_code_is_decoded_again() {
    // mov ecx, 100 / next: add eax, 1 / inc dword [operand of add] / loop next
    let code = [
        0xB9, 100, 0, 0, 0, 0x05, 1, 0, 0, 0, 0xFF, 0x05, 0x06, 0x00, 0x01, 0, 0xE2, 0xF3, 0xF4,
    ];
    assert_eq!(execute(&code, 0x10000).ax, 5050);
}

#[test]
fn blocks_continue_over_page_boundaries() {
    // mov ecx, 50 / next: inc eax ... / dec ecx / jnz next, wherever the
    // boundary falls
    let mut code = vec![0xB9, 50, 0, 0, 0];
    code.extend([0x40; 60]);
    code.extend([0x49, 0x0F, 0x85, 0xBD, 0xFF, 0xFF, 0xFF, 0xF4]);
    for at in 0x10FB0..0x11001 {
        let cpu = execute(&code, at);
        assert_eq!((cpu.ax, cpu.cx), (3000, 0), "{at:X}");
    }
}

#[test]
fn blocks_make_room_for_new_ones() {
    // inc eax / jmp short to the next one, more often than there are blocks
    let mut code = [0x40, 0xEB, 0].repeat(140_000);
    code.push(0xF4);
    assert_eq!(execute(&code, 0x10000).ax, 140_000);
}

#[test]
fn repeated_strings_stop_at_the_count() {
    // mov edi, 0x20ffe / mov ecx, 3000 / mov al, 0x55 / rep stosb /
    // mov esi, 0x20ffe / mov edi, 0x30001 / mov ecx, 700 / rep movsd / hlt
    let code = [
        0xBF, 0xFE, 0x0F, 2, 0, 0xB9, 0xB8, 0x0B, 0, 0, 0xB0, 0x55, 0xF3, 0xAA, 0xBE, 0xFE, 0x0F,
        2, 0, 0xBF, 1, 0, 3, 0, 0xB9, 0xBC, 2, 0, 0, 0xF3, 0xA5, 0xF4,
    ];
    let cpu = execute(&code, 0x10000);
    assert_eq!((cpu.cx, cpu.si, cpu.di), (0, 0x21AEE, 0x30AF1));
    let filled = |range: std::ops::Range<usize>| cpu.memory.data[range].iter().all(|b| *b == 0x55);
    assert!(filled(0x20FFE..0x21BB6) && filled(0x30001..0x30AF1));
    assert_eq!((cpu.memory.data[0x21BB6], cpu.memory.data[0x30AF1]), (0, 0));
}

/// A waiting interrupt gets in even if the program only allows it for the
/// length of one instruction
#[test]
fn interrupts_are_accepted_between_sti_and_cli() {
    // next: sti / nop / cli / jmp next
    let code = [0xFB, 0x90, 0xFA, 0xEB, 0xFB];
    let mut cpu = cpu(true, CpuModel::Intel80486);
    protect(&mut cpu, true);
    cpu.memory.data[0x10000..0x10005].copy_from_slice(&code);
    cpu.ip = 0x10000;
    for _ in 0..100 {
        if cpu.run(50) == 0 {
            cpu.step();
        }
        if cpu.interrupts_enabled() {
            assert_eq!(cpu.ip, 0x10002);
            return;
        }
    }
    panic!("no chance for an interrupt");
}

/// The handler of interrupt 1 counts in CX. Both ways to turn it on stand in
/// the middle of a block.
#[test]
fn a_run_ends_when_single_stepping_or_a_breakpoint_starts() {
    // POPF / INC BX, three times / PUSH 2 / POPF / HLT
    let trap_flag = [0x90, 0x9D, 0x43, 0x43, 0x43, 0x6A, 2, 0x9D, 0xF4];
    // MOV DR7,EDX / INC BX, twice / HLT
    let breakpoint = [0x90, 0x0F, 0x23, 0xFA, 0x43, 0x43, 0xF4];
    for (code, traps) in [(&trap_flag[..], 5), (&breakpoint[..], 1)] {
        for is_fast in [false, true] {
            let mut cpu = cpu(is_fast, CpuModel::Intel80486);
            cpu.memory.data[0x1000..0x1000 + code.len()].copy_from_slice(code);
            // INC CX / IRET
            cpu.memory.data[0x600..0x602].copy_from_slice(&[0x41, 0xCF]);
            cpu.memory.data[4..8].copy_from_slice(&[0, 6, 0, 0]);
            cpu.memory.data[0x2100..0x2102].copy_from_slice(&[0x02, 0x01]);
            (cpu.cs, cpu.ip) = (0x100, 0);
            (cpu.ss, cpu.sp) = (0x200, 0x100);
            (cpu.cx, cpu.bx) = (0, 0);
            // On the second INC BX
            cpu.debug_regs[0] = 0x1005;
            cpu.dx = 1;
            for _ in 0..100 {
                if cpu.halted {
                    break;
                }
                // Before the IRET of the handler: the breakpoint is done
                if cpu.cs == 0 && cpu.ip == 0x601 {
                    cpu.debug_regs[7] = 0;
                }
                if cpu.run(1000) == 0 {
                    cpu.step();
                }
            }
            assert!(cpu.halted);
            assert_eq!(cpu.cx, traps, "{code:02X?} {is_fast}");
        }
    }
}

#[test]
fn a_full_store_of_blocks_starts_over() {
    // More jumps to the next instruction than there is room for blocks
    const JUMPS: u32 = 140_000;
    let mut cpu = cpu(true, CpuModel::Intel80386);
    protect(&mut cpu, true);
    for i in 0..JUMPS {
        cpu.memory.write(0x10000 + i * 2, 0xEB);
    }
    let end = 0x10000 + JUMPS * 2;
    cpu.memory.write(end, 0xF4);
    cpu.ip = 0x10000;
    while cpu.ip != end {
        if cpu.run(1_000_000) == 0 {
            cpu.step();
        }
    }
}

/// Execute `code` at `at` until HLT or a shutdown, with `step` alone and with
/// `run`, from the state that `prepare` makes. Both must end in the same
/// state. Returns the one of `run`.
fn both(code: &[u8], at: u32, prepare: impl Fn(&mut Cpu)) -> Cpu {
    both_but(code, at, 0, prepare)
}

/// The same, but the flags `ignored` may differ
fn both_but(code: &[u8], at: u32, ignored: u32, prepare: impl Fn(&mut Cpu)) -> Cpu {
    let [slow, fast] = [false, true].map(|is_fast| {
        let mut cpu = cpu(is_fast, CpuModel::IntelPentium);
        protect(&mut cpu, true);
        for (i, byte) in code.iter().enumerate() {
            cpu.memory.write(at + i as u32, *byte);
        }
        cpu.ip = at;
        cpu.sp = 0x9000;
        prepare(&mut cpu);
        for _ in 0..10_000 {
            if cpu.halted || cpu.shutdown {
                return cpu;
            }
            if cpu.run(50) == 0 {
                cpu.step();
            }
        }
        panic!("{code:02X?} does not end");
    });
    let (mut a, mut b) = (registers(&slow), registers(&fast));
    a[9] &= !ignored;
    b[9] &= !ignored;
    assert_eq!(a, b, "{code:02X?}");
    assert_eq!(
        (slow.halted, slow.shutdown),
        (fast.halted, fast.shutdown),
        "{code:02X?}"
    );
    assert!(slow.memory.data == fast.memory.data, "{code:02X?}");
    assert_eq!(slow.memory.device, fast.memory.device, "{code:02X?}");
    fast
}

/// A comparison of 32-bit registers and the conditional jump after it are
/// one operation in `run`. Other arithmetic is not joined: measured on a
/// loop of DEC and JNZ it gave nothing.
#[test]
fn arithmetic_followed_by_a_jump_is_step() {
    let mut random = Random(0x1132);
    // INC EAX, DEC EBX in both encodings; TEST EAX, EBX
    let mut firsts: Vec<(Vec<u8>, usize)> = [
        vec![0x40],
        vec![0x4B],
        vec![0xFF, 0xC0],
        vec![0xFF, 0xCB],
        vec![0x85, 0xD8],
    ]
    .map(|code| (code, 0))
    .to_vec();
    // TEST with an immediate
    firsts.push((vec![0xA9], 4));
    firsts.push((vec![0xF7, 0xC3], 4));
    for kind in 0..8 {
        // ADD to CMP: EAX with EBX both ways, and with immediates
        firsts.push((vec![kind * 8 + 1, 0xD8], 0));
        firsts.push((vec![kind * 8 + 3, 0xD8], 0));
        firsts.push((vec![kind * 8 + 5], 4));
        firsts.push((vec![0x81, 0xC3 | kind << 3], 4));
        firsts.push((vec![0x83, 0xC0 | kind << 3], 1));
    }
    for (first, immediate) in &firsts {
        let ignored = undefined(first);
        for condition in 0..16 {
            for round in 0..4 {
                let (a, b) = (random.value(), random.value());
                let flags = random.next() & 0xCD5 | 2;
                let operand = if round == 0 { a } else { random.value() };
                // `run` leaves the first instruction after a load of SS to
                // `step`, so a NOP comes first
                let mut code = vec![0x90];
                code.extend(first);
                code.extend(&operand.to_le_bytes()[..*immediate]);
                // Jcc over MOV DL, 1, short or near, then HLT
                if round % 2 == 0 {
                    code.extend([0x70 + condition, 2]);
                } else {
                    code.extend([0x0F, 0x80 + condition, 2, 0, 0, 0]);
                }
                code.extend([0xB2, 1, 0xF4]);
                let set = |cpu: &mut Cpu| {
                    cpu.ax = a;
                    cpu.bx = if round == 3 { a } else { b };
                    cpu.dx = 0;
                    cpu.flags = flags;
                };
                let mut expected = cpu(false, CpuModel::IntelPentium);
                protect(&mut expected, true);
                set(&mut expected);
                // The same flags as after the first instruction alone
                for (i, byte) in first
                    .iter()
                    .chain(&operand.to_le_bytes()[..*immediate])
                    .enumerate()
                {
                    expected.memory.write(0x10000 + i as u32, *byte);
                }
                expected.ip = 0x10000;
                expected.step();
                let cpu = both_but(&code, 0x10000, ignored, set);
                assert_eq!(
                    cpu.flags & !ignored,
                    expected.flags & !ignored,
                    "{code:02X?}"
                );
                assert_eq!((cpu.ax, cpu.bx), (expected.ax, expected.bx), "{code:02X?}");
            }
        }
    }
}

/// Memory that is not RAM is reached through `read` and `write`, in the
/// same order as by `step`
#[test]
fn a_device_gets_its_reads_and_writes() {
    // mov edi, 0xA0FFC / mov byte [edi], 0x11 / mov word [edi+1], 0x3322 /
    // mov dword [edi+2], 0x77665544 (into the next page) /
    // add dword [edi+2], 0x01010101 / inc byte [edi] / mov eax, [edi+2] /
    // movzx ebx, byte [edi] / mov ecx, [0xA0FFC] / hlt
    let code = [
        0xBF, 0xFC, 0x0F, 0x0A, 0, 0xC6, 7, 0x11, 0x66, 0xC7, 0x47, 1, 0x22, 0x33, 0xC7, 0x47, 2,
        0x44, 0x55, 0x66, 0x77, 0x81, 0x47, 2, 1, 1, 1, 1, 0xFE, 7, 0x8B, 0x47, 2, 0x0F, 0xB6,
        0x1F, 0x8B, 0x0D, 0xFC, 0x0F, 0x0A, 0, 0xF4,
    ];
    let cpu = both(&code, 0x10000, |_| {});
    assert_eq!((cpu.ax, cpu.bx, cpu.cx), (0x78675645, 0x12, 0x56452212));
    assert_eq!(cpu.memory.device.len(), 1 + 2 + 4 + 4 + 1);
    assert_eq!(cpu.memory.device[3], (0xA0FFE, 0x44));
}

/// `REP MOVS` and `REP STOS` hand a device that takes blocks its bytes in
/// blocks, with the same bytes in the same order as one at a time
#[test]
fn a_device_gets_repeated_writes_in_blocks() {
    // nop / cld / mov esi, 0x20000 / mov edi, 0xAFFF0 (the lower half takes
    // no blocks) / mov ecx, 0x20 / rep movsd / mov eax, 0x11223344 /
    // mov ecx, 0x403 / rep stosd (into the next page) / mov ecx, 5 /
    // rep stosb / mov ecx, 7 / rep movsw / mov ecx, 0x10 / rep movsd / hlt
    let code = [
        0x90, 0xFC, 0xBE, 0, 0, 2, 0, 0xBF, 0xF0, 0xFF, 0x0A, 0, 0xB9, 0x20, 0, 0, 0, 0xF3, 0xA5,
        0xB8, 0x44, 0x33, 0x22, 0x11, 0xB9, 3, 4, 0, 0, 0xF3, 0xAB, 0xB9, 5, 0, 0, 0, 0xF3, 0xAA,
        0xB9, 7, 0, 0, 0, 0x66, 0xF3, 0xA5, 0xB9, 0x10, 0, 0, 0, 0xF3, 0xA5, 0xF4,
    ];
    let cpu = both(&code, 0x10000, |cpu| {
        for i in 0..0x200 {
            cpu.memory.write(0x20000 + i, (i * 7 + 3) as u8);
        }
    });
    let bytes = 0x80 + 0x100C + 5 + 14 + 0x40;
    assert_eq!(cpu.memory.device.len(), bytes);
    assert_eq!(cpu.di, 0xAFFF0 + bytes as u32);
    assert_eq!(cpu.memory.device[0x80], (0xB0070, 0x44));
    assert_eq!(
        cpu.memory.device[bytes - 1],
        (0xB10CE, (0xCD * 7 + 3) as u8)
    );
    assert!(cpu.memory.blocks >= 3, "{}", cpu.memory.blocks);
}

/// What is remembered of a device page is forgotten with the page tables
#[test]
fn a_device_page_follows_the_page_tables() {
    // mov eax, 0x50000 / mov cr3, eax / mov eax, cr0 / or eax, 0x80000000 /
    // mov cr0, eax / mov byte [0x400000], 0x11 /
    // mov dword [0x400004], 0x55443322 / mov ebx, [0x400004] /
    // add byte [0x400000], 1 / and dword [0x52000], ~1 (page not present) /
    // mov eax, cr3 / mov cr3, eax / mov edx, 1 / mov byte [0x400000], 0x22 /
    // mov edx, 2 / hlt
    let code = [
        0xB8, 0, 0, 5, 0, 0x0F, 0x22, 0xD8, 0x0F, 0x20, 0xC0, 0x0D, 0, 0, 0, 0x80, 0x0F, 0x22,
        0xC0, 0xC6, 5, 0, 0, 0x40, 0, 0x11, 0xC7, 5, 4, 0, 0x40, 0, 0x22, 0x33, 0x44, 0x55, 0x8B,
        0x1D, 4, 0, 0x40, 0, 0x80, 5, 0, 0, 0x40, 0, 1, 0x83, 0x25, 0, 0x20, 5, 0, 0xFE, 0x0F,
        0x20, 0xD8, 0x0F, 0x22, 0xD8, 0xBA, 1, 0, 0, 0, 0xC6, 5, 0, 0, 0x40, 0, 0x22, 0xBA, 2, 0,
        0, 0, 0xF4,
    ];
    let cpu = both(&code, 0x10000, |cpu| {
        let mut entry = |at: u32, v: u32| {
            for (i, byte) in v.to_le_bytes().iter().enumerate() {
                cpu.memory.write(at + i as u32, *byte);
            }
        };
        // The first 4 MB as they are, and 400000h is the device at A0000h
        entry(0x50000, 0x51003);
        entry(0x50004, 0x52003);
        for page in 0..256 {
            entry(0x51000 + page * 4, page << 12 | 3);
        }
        entry(0x52000, 0xA0003);
    });
    // The last write met a page fault that nothing handles
    assert!(cpu.shutdown);
    assert_eq!((cpu.bx, cpu.dx), (0x55443322, 1));
    assert_eq!(cpu.memory.device.len(), 1 + 4 + 1);
    assert_eq!(cpu.memory.device[5], (0xA0000, 0x12));
}

/// Data in the same page as instructions is written without leaving `run`,
/// and the instructions next to it stay as they are
#[test]
fn data_next_to_code_is_written() {
    // mov ecx, 1000 / next: add [0x10800], ecx / inc byte [0x10FFF] /
    // mov [0x10804], eax / loop next / hlt
    let code = [
        0xB9, 0xE8, 3, 0, 0, 1, 0x0D, 0, 8, 1, 0, 0xFE, 5, 0xFF, 0x0F, 1, 0, 0xA3, 4, 8, 1, 0,
        0xE2, 0xED, 0xF4,
    ];
    let cpu = both(&code, 0x10000, |cpu| cpu.ax = 0x1234_5678);
    let dword = |at: usize| u32::from_le_bytes(cpu.memory.data[at..at + 4].try_into().unwrap());
    assert_eq!((dword(0x10800), dword(0x10804)), (500_500, 0x1234_5678));
    assert_eq!(cpu.memory.data[0x10FFF], 1000u32 as u8);
}

/// Execute `code` at 10000h until HLT in runs of `budget` clock cycles (0:
/// with `step` alone). Returns where each run ended and how long it took,
/// the registers at the end, and the time in all.
fn in_runs(code: &[u8], budget: u32) -> (Vec<(u32, u32)>, [u32; 10], u64) {
    let mut cpu = cpu(true, CpuModel::IntelPentium);
    protect(&mut cpu, true);
    for (i, byte) in code.iter().enumerate() {
        cpu.memory.write(0x10000 + i as u32, *byte);
    }
    cpu.ip = 0x10000;
    cpu.sp = 0x9000;
    let (mut cycles, mut runs) = (0u64, Vec::new());
    while !cpu.halted {
        let mut spent = if budget == 0 { 0 } else { cpu.run(budget) };
        assert!(spent < budget + 20, "{spent} of {budget}");
        if spent == 0 {
            spent = cpu.step();
        }
        cycles += spent as u64;
        runs.push((cpu.ip, spent));
        assert!(runs.len() < 100_000, "does not end");
    }
    (runs, registers(&cpu), cycles)
}

/// The result of `code` is that of `step`, and with native code every run
/// ends where it does without, whatever its budget is
fn same_runs(code: &[u8]) -> [u32; 10] {
    same_runs_but(code, None)
}

/// The same, with a register that `step` may leave different, because it
/// counts flags that an instruction leaves undefined
fn same_runs_but(code: &[u8], undefined: Option<usize>) -> [u32; 10] {
    let (_, mut stepped, _) = in_runs(code, 0);
    let mut time = None;
    let mut last = stepped;
    for budget in [1, 7, 50, 333, 100_000] {
        crate::cpu_8086::fast::compile_blocks(0);
        let plain = in_runs(code, budget);
        crate::cpu_8086::fast::compile_blocks(1);
        let native = in_runs(code, budget);
        assert_eq!(plain, native, "budget {budget}");
        last = native.1;
        if let Some(n) = undefined {
            stepped[n] = last[n];
        }
        assert_eq!(last, stepped, "budget {budget}");
        assert_eq!(*time.get_or_insert(native.2), native.2, "budget {budget}");
    }
    last
}

/// Loops that stay in one block, which native code goes around by itself
#[test]
fn a_loop_in_one_block_is_step() {
    // nop, then eight times: mov ecx, n / next: add eax, ecx / dec ecx /
    // jnz next, every other one as cmp ecx, 0 / jne; then hlt
    let mut code = vec![0x90];
    for i in 0..8u32 {
        code.push(0xB9);
        code.extend((300 + 37 * i).to_le_bytes());
        code.extend([0x01, 0xC8, 0x49]);
        if i % 2 == 0 {
            code.extend([0x75, 0xFB]);
        } else {
            code.extend([0x83, 0xF9, 0x00, 0x75, 0xF8]);
        }
    }
    code.push(0xF4);
    let sum: u32 = (0..8).map(|i| (300 + 37 * i) * (301 + 37 * i) / 2).sum();
    assert_eq!(same_runs(&code)[0], sum);
}

/// Arithmetic with its result in memory, in native code as in `step`
#[test]
fn native_code_changes_memory_as_step() {
    // nop / mov ecx, 200 / mov dword [0x8000], 0x7FFFFFF0 /
    // mov dword [0x8004], 0x12345678 / mov dword [0x8008], 0 /
    // next: add [0x8000], ecx / adc dword [0x8008], 0 /
    // sub word [0x8004], 0x1234 / sbb [0x8006], cl / inc byte [0x8005] /
    // jns plus / inc edi / plus: jo over / neg dword [0x8004] /
    // over: dec word [0x8002] / jns more / add edi, 3 / more: jz zero /
    // xor [0x8008], ecx / zero: not byte [0x8009] /
    // and dword [0x8004], 0xFFF0FFFF / or [0x800A], ch / add esi, [0x8004] /
    // dec ecx / jnz next / mov eax, [0x8000] / mov ebx, [0x8004] /
    // mov edx, [0x8008] / hlt
    let code = [
        0x90, 0xB9, 0xC8, 0, 0, 0, 0xC7, 5, 0, 0x80, 0, 0, 0xF0, 0xFF, 0xFF, 0x7F, 0xC7, 5, 4,
        0x80, 0, 0, 0x78, 0x56, 0x34, 0x12, 0xC7, 5, 8, 0x80, 0, 0, 0, 0, 0, 0, 1, 0x0D, 0, 0x80,
        0, 0, 0x83, 0x15, 8, 0x80, 0, 0, 0, 0x66, 0x81, 0x2D, 4, 0x80, 0, 0, 0x34, 0x12, 0x18,
        0x0D, 6, 0x80, 0, 0, 0xFE, 5, 5, 0x80, 0, 0, 0x79, 1, 0x47, 0x70, 6, 0xF7, 0x1D, 4, 0x80,
        0, 0, 0x66, 0xFF, 0x0D, 2, 0x80, 0, 0, 0x79, 3, 0x83, 0xC7, 3, 0x74, 6, 0x31, 0x0D, 8,
        0x80, 0, 0, 0xF6, 0x15, 9, 0x80, 0, 0, 0x81, 0x25, 4, 0x80, 0, 0, 0xFF, 0xFF, 0xF0, 0xFF,
        8, 0x2D, 0x0A, 0x80, 0, 0, 3, 0x35, 4, 0x80, 0, 0, 0x49, 0x75, 0xA0, 0xA1, 0, 0x80, 0, 0,
        0x8B, 0x1D, 4, 0x80, 0, 0, 0x8B, 0x15, 8, 0x80, 0, 0, 0xF4,
    ];
    let r = same_runs(&code);
    assert_eq!(r[1], 0);
    assert!(
        r[0] != 0 && r[2] != 0 && r[3] != 0 && r[6] != 0 && r[7] != 0,
        "{r:x?}"
    );
}

/// SHL, SHR and SAR by a fixed count, in native code as in `step`
#[test]
fn native_code_shifts_as_step() {
    // nop / mov ecx, 150 / mov ebx, 0x9E3779B9 / next: imul ebx, ebx,
    // 0x6C078965 / add ebx, ecx / then for each of SHL, SHR and SAR, each
    // size and a number of counts (for bytes also 8, 16 and 24, and counts
    // past the size): mov eax, ebx / the shift of AL, AX or EAX, or of
    // [0x8000] after mov [0x8000], ebx / each of CF, OF, SF and ZF counted
    // in EDI with a jump around an add / add esi, eax or [0x8000] /
    // at last dec ecx / jnz next / hlt. `step` leaves some of the undefined
    // flags in another way, so EDI is compared with the handlers only.
    let code: &[u8] = &[
        0x90, 0xB9, 0x96, 0, 0, 0, 0xBB, 0xB9, 0x79, 0x37, 0x9E, 0xC7, 5, 0, 0x80, 0, 0, 0xCD,
        0xAB, 0x34, 0x12, 0x69, 0xDB, 0x65, 0x89, 7, 0x6C, 1, 0xCB, 0x89, 0xD8, 0xD0, 0xE0, 0x73,
        3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75,
        6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC0, 0xE0, 3, 0x73, 3, 0x83, 0xC7, 1,
        0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0,
        0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC0, 0x25, 0, 0x80, 0, 0, 7, 0x73, 3, 0x83,
        0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81,
        0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xC0, 0xE0, 8, 0x73, 3, 0x83, 0xC7,
        1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7,
        0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC0, 0xE0, 9, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1,
        0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC0, 0x25, 0, 0x80, 0, 0, 0x10, 0x73, 3, 0x83, 0xC7, 1,
        0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0,
        0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xC0, 0xE0, 0x11, 0x73, 3, 0x83, 0xC7, 1,
        0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0,
        0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC0, 0xE0, 0x18, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1,
        0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC0, 0x25, 0, 0x80, 0, 0, 0x1F, 0x73, 3, 0x83, 0xC7, 1,
        0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0,
        0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0x66, 0xD1, 0xE0, 0x73, 3, 0x83, 0xC7, 1,
        0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0,
        0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0x66, 0xC1, 0xE0, 4, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1,
        0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0x66, 0xC1, 0x25, 0, 0x80, 0, 0, 0x0F, 0x73, 3, 0x83,
        0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81,
        0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0x66, 0xC1, 0xE0, 0x10, 0x73, 3,
        0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6,
        0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0x66, 0xC1, 0xE0, 0x11, 0x73, 3, 0x83, 0xC7,
        1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7,
        0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0x66, 0xC1, 0x25, 0, 0x80, 0, 0, 0x1F,
        0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0,
        0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xD1, 0xE0, 0x73, 3,
        0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6,
        0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC1, 0xE0, 4, 0x73, 3, 0x83, 0xC7, 1, 0x71,
        6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0,
        1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC1, 0x25, 0, 0x80, 0, 0, 0x0F, 0x73, 3, 0x83,
        0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81,
        0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xC1, 0xE0, 0x10, 0x73, 3, 0x83,
        0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81,
        0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC1, 0xE0, 0x11, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6,
        0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1,
        1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC1, 0x25, 0, 0x80, 0, 0, 0x1F, 0x73, 3, 0x83, 0xC7,
        1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7,
        0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xD0, 0xE8, 0x73, 3, 0x83, 0xC7, 1, 0x71,
        6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0,
        1, 1, 0xC6, 0x89, 0xD8, 0xC0, 0xE8, 3, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1,
        0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89,
        0x1D, 0, 0x80, 0, 0, 0xC0, 0x2D, 0, 0x80, 0, 0, 7, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3,
        0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xC0, 0xE8, 8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1,
        0xC6, 0x89, 0xD8, 0xC0, 0xE8, 9, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0,
        0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0,
        0x80, 0, 0, 0xC0, 0x2D, 0, 0x80, 0, 0, 0x10, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7,
        0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0,
        0x80, 0, 0, 0x89, 0xD8, 0xC0, 0xE8, 0x11, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0,
        1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89,
        0xD8, 0xC0, 0xE8, 0x18, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6,
        0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0,
        0, 0xC0, 0x2D, 0, 0x80, 0, 0, 0x1F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0,
        0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0,
        0, 0x89, 0xD8, 0x66, 0xD1, 0xE8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0,
        0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8,
        0x66, 0xC1, 0xE8, 4, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6,
        0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0,
        0, 0x66, 0xC1, 0x2D, 0, 0x80, 0, 0, 0x0F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0,
        1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0,
        0x80, 0, 0, 0x89, 0xD8, 0x66, 0xC1, 0xE8, 0x10, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1,
        0xC6, 0x89, 0xD8, 0x66, 0xC1, 0xE8, 0x11, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0,
        1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89,
        0x1D, 0, 0x80, 0, 0, 0x66, 0xC1, 0x2D, 0, 0x80, 0, 0, 0x1F, 0x73, 3, 0x83, 0xC7, 1, 0x71,
        6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0,
        1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xD1, 0xE8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81,
        0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1,
        0xC6, 0x89, 0xD8, 0xC1, 0xE8, 4, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0,
        0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0,
        0x80, 0, 0, 0xC1, 0x2D, 0, 0x80, 0, 0, 0x0F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7,
        0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0,
        0x80, 0, 0, 0x89, 0xD8, 0xC1, 0xE8, 0x10, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0,
        1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89,
        0xD8, 0xC1, 0xE8, 0x11, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6,
        0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0,
        0, 0xC1, 0x2D, 0, 0x80, 0, 0, 0x1F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0,
        0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0,
        0, 0x89, 0xD8, 0xD0, 0xF8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79,
        6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC0,
        0xF8, 3, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0,
        0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC0, 0x3D,
        0, 0x80, 0, 0, 7, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81,
        0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8,
        0xC0, 0xF8, 8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81,
        0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC0, 0xF8, 9,
        0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0,
        0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC0, 0x3D, 0, 0x80,
        0, 0, 0x10, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7,
        0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xC0,
        0xF8, 0x11, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7,
        0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC0, 0xF8, 0x18, 0x73,
        3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75,
        6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC0, 0x3D, 0, 0x80, 0, 0,
        0x1F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0,
        1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0x66, 0xD1,
        0xF8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0,
        1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0x66, 0xC1, 0xF8, 4, 0x73, 3,
        0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6,
        0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0x66, 0xC1, 0x3D, 0, 0x80, 0,
        0, 0x0F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0,
        0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0x66, 0xC1,
        0xF8, 0x10, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7,
        0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0x66, 0xC1, 0xF8, 0x11,
        0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0,
        0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0x66, 0xC1, 0x3D, 0,
        0x80, 0, 0, 0x1F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81,
        0xC7, 0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8,
        0xD1, 0xF8, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7,
        0, 0, 1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC1, 0xF8, 4, 0x73, 3,
        0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6,
        0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC1, 0x3D, 0, 0x80, 0, 0,
        0x0F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0,
        1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x89, 0xD8, 0xC1, 0xF8,
        0x10, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0,
        1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0xD8, 0xC1, 0xF8, 0x11, 0x73, 3,
        0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0, 1, 0, 0x75, 6,
        0x81, 0xC7, 0, 0, 0, 1, 1, 0xC6, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC1, 0x3D, 0, 0x80, 0, 0,
        0x1F, 0x73, 3, 0x83, 0xC7, 1, 0x71, 6, 0x81, 0xC7, 0, 1, 0, 0, 0x79, 6, 0x81, 0xC7, 0, 0,
        1, 0, 0x75, 6, 0x81, 0xC7, 0, 0, 0, 1, 3, 0x35, 0, 0x80, 0, 0, 0x49, 0x0F, 0x85, 0x10,
        0xF6, 0xFF, 0xFF, 0xF4,
    ];
    let r = same_runs_but(code, Some(7));
    assert!(r[1] == 0 && r[6] != 0 && r[7] != 0, "{r:x?}");
}

/// Native code keeps registers and flags in registers of the host. When a
/// jump leaves the code segment, the block is left before the jump, and
/// what it did so far has to be in the CPU for `step`, which raises the
/// fault.
#[test]
fn native_code_gives_its_registers_back_before_a_fault() {
    crate::cpu_8086::fast::compile_every_block();
    // A code segment of 20000h bytes
    let small = |cpu: &mut Cpu| {
        for (i, byte) in [0xFF, 0xFF, 0, 0, 0, 0x9B, 0x41, 0].iter().enumerate() {
            cpu.memory.write(0x518 + i as u32, *byte);
        }
        cpu.protected_mode_mut().gdtr.limit = 0x1F;
        let d = cpu.read_descriptor(0x18).unwrap();
        cpu.cs = 0x18;
        cpu.seg_cache[1] = d.to_cache(0x18);
    };
    let ways: [&[u8]; 4] = [
        // jmp ecx
        &[0xFF, 0xE1],
        // jmp $ + 0x20005
        &[0xE9, 0, 0, 2, 0],
        // call ecx
        &[0xFF, 0xD1],
        // push ecx / ret
        &[0x51, 0xC3],
    ];
    for way in ways {
        // nop / mov eax, 5 / mov ecx, 0x30000 / add ebx, 7 / sub edx, 1 /
        // then the jump
        let mut code = vec![
            0x90, 0xB8, 5, 0, 0, 0, 0xB9, 0, 0, 3, 0, 0x83, 0xC3, 7, 0x83, 0xEA, 1,
        ];
        code.extend(way);
        let cpu = both(&code, 0x10000, small);
        assert!(cpu.shutdown, "{way:02X?}");
        assert_eq!((cpu.ax, cpu.bx, cpu.dx), (5, 7, u32::MAX), "{way:02X?}");
    }
}

/// A block that goes around keeps its registers and flags in registers of
/// the host between the rounds. Here it reaches new pages of memory all the
/// time, which the handlers take the first time, with the registers and
/// flags in the CPU. CF goes from one round to the next, and is used right
/// after a handler has set it.
#[test]
fn a_loop_over_new_pages_is_step() {
    // nop / mov ecx, 120 / mov esi, 0x20000 / mov edi, 0x40002 /
    // mov ebx, 0x1234567 / next: adc ebx, eax / add eax, [edi - 0x3FC] /
    // add eax, [esi] / adc ebx, eax / mov [edi], ebx /
    // inc byte [edi + 0x1001] / lea esi, [esi + 0x404] /
    // lea edi, [edi + 0x3FC] / dec ecx / jnz next / mov edx, [0x4EF32] / hlt
    let code: &[u8] = &[
        0x90, 0xB9, 0x78, 0, 0, 0, 0xBE, 0, 0, 2, 0, 0xBF, 2, 0, 4, 0, 0xBB, 0x67, 0x45, 0x23, 1,
        0x11, 0xC3, 3, 0x87, 4, 0xFC, 0xFF, 0xFF, 3, 6, 0x11, 0xC3, 0x89, 0x1F, 0xFE, 0x87, 1,
        0x10, 0, 0, 0x8D, 0xB6, 4, 4, 0, 0, 0x8D, 0xBF, 0xFC, 3, 0, 0, 0x49, 0x75, 0xDD, 0x8B,
        0x15, 0x12, 0xEF, 4, 0, 0xF4,
    ];
    let r = same_runs(code);
    assert!(r[0] != 0 && r[1] == 0 && r[2] != 0 && r[3] != 0, "{r:x?}");
}

/// A data segment at 20800h with offsets 0 to FFFh, in DS
fn small_segment(cpu: &mut Cpu, kind: u8) {
    for (i, byte) in [0xFF, 0x0F, 0, 8, 2, kind, 0x40, 0].iter().enumerate() {
        cpu.memory.write(0x518 + i as u32, *byte);
    }
    cpu.protected_mode_mut().gdtr.limit = 0x1F;
    assert!(cpu.load_segment(3, 0x18));
    for i in 0..0x2000u32 {
        cpu.memory.write(0x20000 + i, (i * 7 + (i >> 8)) as u8);
    }
}

/// Native code reads and writes RAM by itself. It has to respect the base
/// and the limit of the segment as `step` does. The pages are read and
/// written once first, because native code leaves a page that the page
/// cache does not have to the handler.
#[test]
fn native_code_keeps_to_the_segment() {
    crate::cpu_8086::fast::compile_every_block();
    // nop / mov edx, es:[0x10] / mov es:[0x20], edx / mov eax, [0x7F0] /
    // mov ebx, [0x800] / mov [0x7E0], eax / mov [0x810], ebx /
    // mov eax, [0xFFC] / mov bx, [0xFFE] / mov [0xFF0], eax /
    // movzx edx, byte [0xFFF] / then one access that reaches offset 1000h /
    // hlt
    let start = [
        0x90, 0x26, 0x8B, 0x15, 0x10, 0, 0, 0, 0x26, 0x89, 0x15, 0x20, 0, 0, 0, 0xA1, 0xF0, 0x07,
        0, 0, 0x8B, 0x1D, 0, 8, 0, 0, 0xA3, 0xE0, 0x07, 0, 0, 0x89, 0x1D, 0x10, 8, 0, 0, 0xA1,
        0xFC, 0x0F, 0, 0, 0x66, 0x8B, 0x1D, 0xFE, 0x0F, 0, 0, 0xA3, 0xF0, 0x0F, 0, 0, 0x0F, 0xB6,
        0x15, 0xFF, 0x0F, 0, 0,
    ];
    let beyond: [&[u8]; 7] = [
        // mov ecx, [0xFFD] / mov [0xFFD], eax / mov cx, [0xFFF]
        &[0x8B, 0x0D, 0xFD, 0x0F, 0, 0],
        &[0xA3, 0xFD, 0x0F, 0, 0],
        &[0x66, 0x8B, 0x0D, 0xFF, 0x0F, 0, 0],
        // movzx ecx, word [0xFFF] / add ecx, [0xFFE] / cmp [0xFFD], eax
        &[0x0F, 0xB7, 0x0D, 0xFF, 0x0F, 0, 0],
        &[0x03, 0x0D, 0xFE, 0x0F, 0, 0],
        &[0x39, 0x05, 0xFD, 0x0F, 0, 0],
        // mov byte [0x1000], 1
        &[0xC6, 0x05, 0, 0x10, 0, 0, 1],
    ];
    for last in beyond {
        let mut code = start.to_vec();
        code.extend(last);
        code.push(0xF4);
        let cpu = both(&code, 0x10000, |cpu| small_segment(cpu, 0x93));
        // The general protection fault has no handler
        assert!(cpu.shutdown, "{last:02X?}");
        let data = &cpu.memory.data;
        assert_eq!(cpu.ax.to_le_bytes(), data[0x217FC..0x21800]);
        assert_eq!(data[0x217F0..0x217F4], data[0x217FC..0x21800]);
        assert_eq!(data[0x21800], 0x18);
        assert_eq!(
            (cpu.bx & 0xFFFF, cpu.dx, cpu.cx),
            (cpu.ax >> 16, cpu.ax >> 24, 0)
        );
    }
    // A segment that can only be read, in a page that has been written:
    // nop / mov es:[0x20900], eax / mov eax, [0] / mov [4], eax / hlt
    let code = [
        0x90, 0x26, 0xA3, 0, 9, 2, 0, 0xA1, 0, 0, 0, 0, 0xA3, 4, 0, 0, 0, 0xF4,
    ];
    let cpu = both(&code, 0x10000, |cpu| small_segment(cpu, 0x91));
    assert!(cpu.shutdown);
    assert_eq!(cpu.ax.to_le_bytes(), cpu.memory.data[0x20800..0x20804]);
    assert_ne!(cpu.ax.to_le_bytes(), cpu.memory.data[0x20804..0x20808]);
    // A segment that grows down, with offsets from 2000h at 20800h:
    // nop / mov edx, es:[0x20010] / mov eax, [0x2000] / mov ecx, [0x1FFE] / hlt
    let code = [
        0x90, 0x26, 0x8B, 0x15, 0x10, 0, 2, 0, 0xA1, 0, 0x20, 0, 0, 0x8B, 0x0D, 0xFE, 0x1F, 0, 0,
        0xF4,
    ];
    let cpu = both(&code, 0x10000, |cpu| {
        small_segment(cpu, 0x93);
        for (i, byte) in [0xFF, 0x1F, 0, 0xE8, 1, 0x97, 0x40, 0].iter().enumerate() {
            cpu.memory.write(0x518 + i as u32, *byte);
        }
        assert!(cpu.load_segment(3, 0x18));
    });
    assert!(cpu.shutdown);
    assert_eq!(cpu.ax.to_le_bytes(), cpu.memory.data[0x20800..0x20804]);
    assert_eq!(cpu.cx, 0);
}

/// An operand in two pages that are not next to each other in the RAM,
/// after its first page has been read or written
#[test]
fn native_code_follows_the_page_tables() {
    crate::cpu_8086::fast::compile_every_block();
    // mov eax, 0x50000 / mov cr3, eax / mov eax, cr0 / or eax, 0x80000000 /
    // mov cr0, eax / mov edx, [0x400000] / mov eax, [0x400FFE] /
    // mov [0x401000], edx / mov [0x401FFD], eax / mov bx, [0x400FFF] /
    // movzx ecx, byte [0x400FFF] / cmp eax, [0x401FFE] / mov edx, [0x401000] /
    // hlt
    let code = [
        0xB8, 0, 0, 5, 0, 0x0F, 0x22, 0xD8, 0x0F, 0x20, 0xC0, 0x0D, 0, 0, 0, 0x80, 0x0F, 0x22,
        0xC0, 0x8B, 0x15, 0, 0, 0x40, 0, 0xA1, 0xFE, 0x0F, 0x40, 0, 0x89, 0x15, 0, 0x10, 0x40, 0,
        0xA3, 0xFD, 0x1F, 0x40, 0, 0x66, 0x8B, 0x1D, 0xFF, 0x0F, 0x40, 0, 0x0F, 0xB6, 0x0D, 0xFF,
        0x0F, 0x40, 0, 0x3B, 0x05, 0xFE, 0x1F, 0x40, 0, 0x8B, 0x15, 0, 0x10, 0x40, 0, 0xF4,
    ];
    let pattern = |i: u32| (i * 5 + (i >> 12)) as u8;
    let cpu = both(&code, 0x10000, |cpu| {
        let mut entry = |at: u32, v: u32| {
            for (i, byte) in v.to_le_bytes().iter().enumerate() {
                cpu.memory.write(at + i as u32, *byte);
            }
        };
        // The first 4 MB as they are, then three pages in another order
        entry(0x50000, 0x51003);
        entry(0x50004, 0x52003);
        for page in 0..256 {
            entry(0x51000 + page * 4, page << 12 | 3);
        }
        entry(0x52000, 0x30003);
        entry(0x52004, 0x38003);
        entry(0x52008, 0x34003);
        for i in 0x30000..0x39000u32 {
            cpu.memory.write(i, pattern(i));
        }
    });
    assert!(cpu.halted);
    let data = &cpu.memory.data;
    let ax = cpu.ax.to_le_bytes();
    assert_eq!(ax, [0x30FFE, 0x30FFF, 0x38000, 0x38001].map(pattern));
    assert_eq!(ax[..3], data[0x38FFD..0x39000]);
    assert_eq!(ax[3], data[0x34000]);
    // The second byte was written in between
    let second = (cpu.dx & 0xFF) << 8;
    assert_eq!(
        (cpu.bx & 0xFFFF, cpu.cx),
        (cpu.ax >> 8 & 0xFF | second, cpu.ax >> 8 & 0xFF)
    );
    assert_eq!(
        cpu.dx.to_le_bytes(),
        [0x30000, 0x30001, 0x30002, 0x30003].map(pattern)
    );
}

/// Native code that writes to its own instructions is decoded again
#[test]
fn native_code_tells_of_changed_code() {
    crate::cpu_8086::fast::compile_every_block();
    // mov ecx, 100 / next: add eax, 1 / mov ebx, [operand of add] / inc ebx /
    // mov [operand of add], ebx / loop next / hlt
    let code = [
        0xB9, 100, 0, 0, 0, 0x05, 1, 0, 0, 0, 0x8B, 0x1D, 6, 0, 1, 0, 0x43, 0x89, 0x1D, 6, 0, 1, 0,
        0xE2, 0xEC, 0xF4,
    ];
    assert_eq!(both(&code, 0x10000, |_| {}).ax, 5050);
}

/// A loop over several blocks, which native code goes through without the
/// run loop
#[test]
fn native_code_goes_from_block_to_block() {
    // nop / mov ecx, 500 / next: add eax, ecx / test cl, 1 / jz even /
    // add ebx, 3 / even: dec ecx / jnz next / hlt
    let code = [
        0x90, 0xB9, 0xF4, 1, 0, 0, 0x01, 0xC8, 0xF6, 0xC1, 0x01, 0x74, 0x03, 0x83, 0xC3, 0x03,
        0x49, 0x75, 0xF3, 0xF4,
    ];
    let r = same_runs(&code);
    assert_eq!((r[0], r[3]), (125_250, 750));
    // With a subroutine that is called from two places: nop / mov ecx, 300 /
    // next: push ecx / call add / push 2 / call add / dec ecx / jnz next /
    // hlt / add: add eax, [esp + 4] / ret 4
    let code = [
        0x90, 0xB9, 0x2C, 1, 0, 0, 0x51, 0xE8, 11, 0, 0, 0, 0x6A, 2, 0xE8, 4, 0, 0, 0, 0x49, 0x75,
        0xF0, 0xF4, 0x03, 0x44, 0x24, 0x04, 0xC2, 4, 0,
    ];
    let r = same_runs(&code);
    assert_eq!((r[0], r[4]), (45_750, 0x9000));
    // The same with addresses in registers and in memory: nop /
    // mov ecx, 300 / mov ebx, add / mov [0x8000], ebx /
    // mov dword [0x8004], last / next: push ecx / call ebx / push 2 /
    // call [0x8000] / mov edx, more / jmp edx / hlt / more: add esi, 5 /
    // jmp [0x8004] / hlt / last: dec ecx / jnz next / hlt /
    // add: add eax, [esp + 4] / ret 4
    let code = [
        0x90, 0xB9, 0x2C, 1, 0, 0, 0xBB, 0x3C, 0, 1, 0, 0x89, 0x1D, 0, 0x80, 0, 0, 0xC7, 5, 4,
        0x80, 0, 0, 0x38, 0, 1, 0, 0x51, 0xFF, 0xD3, 0x6A, 2, 0xFF, 0x15, 0, 0x80, 0, 0, 0xBA,
        0x2E, 0, 1, 0, 0xFF, 0xE2, 0xF4, 0x83, 0xC6, 5, 0xFF, 0x25, 4, 0x80, 0, 0, 0xF4, 0x49,
        0x75, 0xE0, 0xF4, 3, 0x44, 0x24, 4, 0xC2, 4, 0,
    ];
    let r = same_runs(&code);
    assert_eq!((r[0], r[4], r[6]), (45_750, 0x9000, 1500));
}

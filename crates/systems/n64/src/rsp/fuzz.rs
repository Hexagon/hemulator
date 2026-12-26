//! Random microcode: the block engine, with and without native code, against
//! the plain interpreter.
//!
//! `RSP_FUZZ=first..last cargo test -p emu_n64 rsp::fuzz` runs the programs
//! with these numbers instead of the few of a normal test.

use super::vu::VectorUnit;
use super::{jit, Pipeline, Rsp, RspHost};
use crate::random::{chosen, mix, Rng};

const RAM: usize = 1 << 16;

/// RDRAM and an RDP whose registers change with every access. Remembers all
/// accesses to the RDP and when they were.
struct Machine {
    ram: Vec<u8>,
    accesses: u64,
    log: u64,
}

impl Machine {
    fn at(address: u32) -> usize {
        address as usize & (RAM - 4)
    }

    fn remember(&mut self, what: u64, value: u32, behind: i64) {
        self.log = mix(self.log ^ what ^ (behind as u64) << 24).wrapping_add(value.into());
    }
}

impl RspHost for Machine {
    fn rdram_read_u32(&mut self, address: u32) -> u32 {
        let a = Self::at(address);
        u32::from_be_bytes(self.ram[a..a + 4].try_into().expect("4 bytes"))
    }

    fn rdram_write_u32(&mut self, address: u32, value: u32) {
        let a = Self::at(address);
        self.ram[a..a + 4].copy_from_slice(&value.to_be_bytes());
    }

    fn set_sp_interrupt(&mut self, level: bool) {
        self.remember(0x100 | u64::from(level), 0, 0);
    }

    fn dpc_read(&mut self, reg: u32, dmem: &[u8; 4096], behind: i64) -> u32 {
        self.accesses += 1;
        let value = mix(self.accesses ^ u64::from(reg) << 32) as u32;
        let seen = dmem[value as usize & 0xFFF];
        self.remember(u64::from(reg) << 8 | u64::from(seen), value, behind);
        // Polling loops wait for a bit.
        value & 0x0000_0F0F
    }

    fn dpc_write(&mut self, reg: u32, value: u32, dmem: &[u8; 4096], behind: i64) {
        self.accesses += 1;
        let seen = dmem[value as usize & 0xFFF];
        self.remember(u64::from(reg | 8) << 8 | u64::from(seen), value, behind);
    }
}

/// What a program is made of: how many registers it uses, and percentages.
struct Style {
    scalars: u32,
    vectors: u32,
    vector: u32,
    vector_memory: u32,
    memory: u32,
    branch: u32,
    cop0: u32,
    /// Accesses that are not aligned.
    odd: u32,
}

impl Style {
    fn new(rng: &mut Rng) -> Self {
        Self {
            scalars: rng.pick(&[4, 8, 16, 32]),
            vectors: rng.pick(&[3, 6, 12, 32]),
            vector: rng.pick(&[0, 20, 50, 80]),
            vector_memory: rng.pick(&[2, 10, 25]),
            memory: rng.pick(&[2, 10, 25]),
            branch: rng.pick(&[1, 6, 12, 20]),
            cop0: rng.pick(&[0, 1, 3, 8]),
            odd: rng.pick(&[5, 30, 100]),
        }
    }

    fn scalar(&self, rng: &mut Rng) -> u32 {
        let any = rng.chance(3);
        rng.below(if any { 32 } else { self.scalars })
    }

    fn vector(&self, rng: &mut Rng) -> u32 {
        let any = rng.chance(3);
        rng.below(if any { 32 } else { self.vectors })
    }

    /// Instruction for word `at` of IMEM.
    fn instruction(&self, rng: &mut Rng, at: u32) -> u32 {
        let kind = rng.below(100);
        let mut limit = self.branch;
        if kind < limit {
            return self.branch(rng, at);
        }
        limit += self.cop0;
        if kind < limit {
            return self.cop0(rng);
        }
        limit += self.vector_memory;
        if kind < limit {
            return self.vector_memory(rng);
        }
        limit += self.memory;
        if kind < limit {
            return self.memory(rng);
        }
        if rng.chance(self.vector) {
            return self.vector_op(rng);
        }
        match rng.below(200) {
            0 => rng.word(),
            1 => 0x0D, // BREAK
            _ => self.scalar_op(rng),
        }
    }

    fn scalar_op(&self, rng: &mut Rng) -> u32 {
        let [s, t, d] = [(); 3].map(|()| self.scalar(rng));
        if rng.chance(50) {
            let sa = rng.below(32);
            let funct = if rng.chance(5) {
                rng.pick(&[0x01, 0x0C, 0x18, 0x28, 0x3F])
            } else {
                rng.pick(&[
                    0x00, 0x00, 0x02, 0x03, 0x04, 0x06, 0x07, 0x20, 0x21, 0x22, 0x23, 0x24, 0x25,
                    0x26, 0x27, 0x2A, 0x2B,
                ])
            };
            return s << 21 | t << 16 | d << 11 | sa << 6 | funct;
        }
        // Constants make useful addresses.
        let s = if rng.chance(25) { 0 } else { s };
        let op = rng.pick(&[0x08, 0x09, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F]);
        let imm = match rng.below(4) {
            0 => rng.word() & 0xFF0,
            1 => rng.pick(&[0, 1, 8, 16, 0xFFFF, 0xFFF8, 0x7FFF, 0x8000]),
            _ => rng.word() & 0xFFFF,
        };
        op << 26 | s << 21 | t << 16 | imm
    }

    fn branch(&self, rng: &mut Rng, at: u32) -> u32 {
        let [s, t, d] = [(); 3].map(|()| self.scalar(rng));
        let forward = rng.below(24);
        let near = if rng.chance(25) {
            rng.below(12).wrapping_neg()
        } else {
            forward
        } & 0xFFFF;
        let far = rng.word() & 0x3FF;
        match rng.below(20) {
            0 => return s << 21 | 0x08,           // JR
            1 => return s << 21 | d << 11 | 0x09, // JALR
            2 => return 0x02 << 26 | far,
            3 => return 0x03 << 26 | far,
            _ => {}
        }
        // Without a chance to end in a loop for ever.
        let near = if at + 1 + near > 0x3FF && near < 0x8000 {
            0
        } else {
            near
        };
        match rng.below(7) {
            0 => {
                let kind = rng.pick(&[0x00, 0x01, 0x10, 0x11, 0x02]);
                0x01 << 26 | s << 21 | kind << 16 | near
            }
            1 | 2 => 0x04 << 26 | s << 21 | t << 16 | near,
            3 | 4 => 0x05 << 26 | s << 21 | t << 16 | near,
            5 => 0x06 << 26 | s << 21 | near,
            _ => 0x07 << 26 | s << 21 | near,
        }
    }

    fn cop0(&self, rng: &mut Rng) -> u32 {
        let r = if rng.chance(5) {
            rng.below(32)
        } else {
            rng.below(16)
        };
        let write = if rng.chance(40) { 4 } else { 0 };
        0x10 << 26 | write << 21 | self.scalar(rng) << 16 | r << 11
    }

    fn memory(&self, rng: &mut Rng) -> u32 {
        let (op, size) = rng.pick(&[
            (0x20, 1),
            (0x24, 1),
            (0x21, 2),
            (0x25, 2),
            (0x23, 4),
            (0x27, 4),
            (0x28, 1),
            (0x29, 2),
            (0x2B, 4),
        ]);
        let mut offset = rng.word() & 0xFFFF;
        if !rng.chance(self.odd) {
            offset &= !(size - 1);
        }
        let mut base = self.scalar(rng);
        if rng.chance(10) {
            // Around the end of DMEM.
            (base, offset) = (0, 0xFFFC + rng.below(4));
        }
        op << 26 | base << 21 | self.scalar(rng) << 16 | offset
    }

    fn vector_memory(&self, rng: &mut Rng) -> u32 {
        let op = rng.pick(&[0x32, 0x3A]);
        let kind = if rng.chance(80) {
            rng.pick(&[1, 2, 3, 3, 4, 4, 4, 5, 6, 7])
        } else {
            rng.below(13)
        };
        let e = match rng.below(4) {
            0 => rng.below(16),
            1 => rng.below(8) * 2,
            _ => 0,
        };
        let vector = self.vector(rng);
        let offset = rng.below(128);
        op << 26 | self.scalar(rng) << 21 | vector << 16 | kind << 11 | e << 7 | offset
    }

    fn vector_op(&self, rng: &mut Rng) -> u32 {
        let [t, s, d] = [(); 3].map(|()| self.vector(rng));
        if rng.chance(8) {
            // Moves.
            let kind = rng.pick(&[0x00, 0x02, 0x04, 0x06]);
            let e = rng.below(16);
            return 0x12 << 26 | kind << 21 | self.scalar(rng) << 16 | s << 11 | e << 7;
        }
        let e = if rng.chance(30) { 0 } else { rng.below(16) };
        let funct = match rng.below(10) {
            0 => rng.below(64),
            1..=4 => rng.pick(&[
                0x00, 0x01, 0x04, 0x05, 0x06, 0x07, 0x08, 0x09, 0x0C, 0x0D, 0x0E, 0x0F, 0x0D, 0x0E,
                0x0F, 0x1D,
            ]),
            5 | 6 => rng.pick(&[0x10, 0x11, 0x13, 0x14, 0x15, 0x28, 0x2A, 0x2C]),
            7 | 8 => rng.pick(&[0x20, 0x21, 0x22, 0x23, 0x24, 0x25, 0x26, 0x27]),
            _ => rng.pick(&[0x30, 0x31, 0x32, 0x33, 0x34, 0x35, 0x36, 0x37]),
        };
        // Elements of VSAR that exist.
        let e = if funct == 0x1D && !rng.chance(10) {
            8 + rng.below(3)
        } else {
            e
        };
        0x12 << 26 | (16 | e) << 21 | t << 16 | s << 11 | d << 6 | funct
    }
}

fn lane(rng: &mut Rng) -> u16 {
    if rng.chance(60) {
        rng.pick(&[0, 1, 0xFFFF, 0xFFFE, 0x7FFF, 0x7FFF, 0x8000, 0x8001, 0x4000])
    } else {
        rng.word() as u16
    }
}

fn new_vectors(rng: &mut Rng, vu: &mut VectorUnit) {
    let lanes = vu.r.iter_mut().map(|r| &mut r.0);
    for lanes in lanes.chain([&mut vu.acch, &mut vu.accm, &mut vu.accl]) {
        lanes.fill_with(|| lane(rng));
    }
    let flags = [
        &mut vu.vcoh,
        &mut vu.vcol,
        &mut vu.vcch,
        &mut vu.vccl,
        &mut vu.vce,
    ];
    for flags in flags {
        *flags = rng.word() as u8;
    }
}

fn scalar(rng: &mut Rng) -> u32 {
    match rng.below(6) {
        0 => rng.word(),
        1 => rng.word() & 0xFFF,
        2 => rng.pick(&[0, 1, 0xFFFF_FFFF, 0x7FFF_FFFF, 0x8000_0000, 0xFFC]),
        3 => rng.word() & 0xFF8,
        _ => rng.word() & 0xFF0,
    }
}

/// The pipeline without what only counts during an instruction.
fn pipeline(rsp: &Rsp) -> Pipeline {
    Pipeline {
        clocks: 0,
        ..rsp.pipeline
    }
}

/// Program number `seed` on one of the engines.
struct Run {
    rsp: Rsp,
    machine: Machine,
    rng: Rng,
}

impl Run {
    fn new(seed: u64, blocks: bool, native: bool) -> Self {
        let mut rng = Rng(seed);
        let mut rsp = Rsp::new();
        rsp.use_blocks = blocks;
        rsp.native = jit::Native::new(native);
        let mut ram = Vec::with_capacity(RAM);
        while ram.len() < RAM {
            // Code to be swapped in, and in between a bit of data.
            let style = Style::new(&mut rng);
            for at in 0..rng.pick(&[64, 256, 1024]) {
                let word = style.instruction(&mut rng, at);
                ram.extend_from_slice(&word.to_be_bytes());
            }
            for _ in 0..32 {
                ram.extend_from_slice(&lane(&mut rng).to_be_bytes());
            }
        }
        ram.truncate(RAM);
        let style = Style::new(&mut rng);
        for at in 0..1024 {
            rsp.write_imem_word(4 * at, style.instruction(&mut rng, at));
            rsp.write_dmem_word(4 * at, u32::from(lane(&mut rng)) << 16 | rng.word() >> 16);
        }
        for r in &mut rsp.r[1..] {
            *r = scalar(&mut rng);
        }
        new_vectors(&mut rng, &mut rsp.vu);
        rsp.write_register(0x10, 1);
        Self {
            rsp,
            machine: Machine {
                ram,
                accesses: 0,
                log: 0,
            },
            rng,
        }
    }

    /// How long the next time slice is.
    fn units(&mut self) -> u32 {
        match self.rng.below(8) {
            0 => 1 + self.rng.below(8),
            1..=5 => 1 + self.rng.below(300),
            _ => 1 + self.rng.below(5000),
        }
    }

    fn slice(&mut self) {
        let units = self.units();
        self.rsp.run(units, &mut self.machine);
    }

    /// What the CPU does between two time slices.
    fn cpu(&mut self) {
        let (rng, rsp) = (&mut self.rng, &mut self.rsp);
        if rsp.is_halted() || rng.chance(4) {
            // Go on elsewhere, with new values in some registers.
            rsp.write_register(0x10, 2);
            // Mostly at one of a few places, which are compiled soon.
            let pc = rng.word() & 0xFFF;
            rsp.write_pc_register(if rng.chance(20) { pc } else { pc & 0xF00 });
            for _ in 0..4 {
                let r = 1 + rng.below(31) as usize;
                rsp.r[r] = scalar(rng);
            }
            if rng.chance(50) {
                new_vectors(rng, &mut rsp.vu);
            }
            if rng.chance(90) {
                rsp.write_register(0x10, 5);
            }
        }
        match rng.below(60) {
            0 => rsp.write_imem_word(rng.word(), rng.word()),
            1 => rsp.write_imem(rng.word(), rng.word() as u8),
            2 => rsp.write_dmem_word(rng.word(), rng.word()),
            3 => {
                rsp.write_register(rng.below(8) * 4, rng.word());
            }
            4 => {
                // New code.
                rsp.write_register(0x00, 0x1000 | rng.word() & 0xFFF);
                rsp.write_register(0x04, rng.word());
                rsp.write_register(0x08, rng.pick(&[0x3F, 0xFF, 0x3FF, 0xFFF]));
            }
            5 => {
                let state = rsp.save_state();
                rsp.load_state(state);
            }
            _ => {}
        }
    }

    fn differences(&self, other: &Self) -> Vec<String> {
        let (a, b) = (&self.rsp, &other.rsp);
        let mut found = Vec::new();
        let mut compare = |what: String, a: &dyn std::fmt::Debug, b: &dyn std::fmt::Debug| {
            let (a, b) = (format!("{a:X?}"), format!("{b:X?}"));
            if a != b {
                found.push(format!("{what}: {a} is right, not {b}"));
            }
        };
        for r in 0..32 {
            compare(format!("r{r}"), &a.r[r], &b.r[r]);
            compare(format!("v{r}"), &a.vu.r[r].0, &b.vu.r[r].0);
        }
        compare("acch".into(), &a.vu.acch, &b.vu.acch);
        compare("accm".into(), &a.vu.accm, &b.vu.accm);
        compare("accl".into(), &a.vu.accl, &b.vu.accl);
        let flags = |rsp: &Rsp| {
            let vu = &rsp.vu;
            [vu.vcoh, vu.vcol, vu.vcch, vu.vccl, vu.vce]
        };
        compare(
            "flags (coh, col, cch, ccl, ce)".into(),
            &flags(a),
            &flags(b),
        );
        let divide = |rsp: &Rsp| (rsp.vu.divin, rsp.vu.divout, rsp.vu.divdp);
        compare("divide unit".into(), &divide(a), &divide(b));
        compare("PC".into(), &a.pc, &b.pc);
        compare("clock".into(), &a.clock, &b.clock);
        compare("branch".into(), &a.branch, &b.branch);
        compare("pipeline".into(), &pipeline(a), &pipeline(b));
        compare("DMA".into(), &a.dma, &b.dma);
        compare("status".into(), &a.status, &b.status);
        for i in 0..4096 {
            compare(format!("DMEM {i:X}"), &a.dmem[i], &b.dmem[i]);
            compare(format!("IMEM {i:X}"), &a.imem[i], &b.imem[i]);
        }
        let host = |run: &Self| (run.machine.accesses, run.machine.log);
        compare("accesses to the RDP".into(), &host(self), &host(other));
        if self.machine.ram != other.machine.ram {
            compare("RDRAM".into(), &0, &1);
        }
        found
    }

    /// A quick test for [`Self::differences`].
    fn same(&self, other: &Self) -> bool {
        let (a, b) = (&self.rsp, &other.rsp);
        let numbers = |rsp: &Rsp| {
            let vu = &rsp.vu;
            (
                (rsp.pc, rsp.clock, pipeline(rsp)),
                (rsp.branch.pc, rsp.branch.next_pc, rsp.branch.state),
                (vu.acch, vu.accm, vu.accl),
                [vu.vcoh, vu.vcol, vu.vcch, vu.vccl, vu.vce],
                (vu.divin, vu.divout, vu.divdp),
                (rsp.status_word(), rsp.status.semaphore.get()),
                (rsp.dma.clock, rsp.dma.row_done),
            )
        };
        a.r == b.r
            && a.vu.r == b.vu.r
            && numbers(a) == numbers(b)
            && a.dmem == b.dmem
            && a.imem == b.imem
            && self.machine.log == other.machine.log
    }
}

/// The last instructions of time slice `n` of a program.
fn path(seed: u64, n: u32) -> String {
    let mut run = Run::new(seed, false, false);
    for _ in 1..n {
        run.slice();
        run.cpu();
    }
    let units = run.units();
    let rsp = &mut run.rsp;
    rsp.clock += i64::from(units);
    let mut path = Vec::new();
    while rsp.clock > 0 && !rsp.is_halted() {
        let (pc, clock) = (rsp.pc, rsp.clock);
        let used = rsp.instruction(&mut run.machine);
        rsp.clock -= i64::from(used);
        rsp.dma_step(used, &mut run.machine);
        let words = [0, 4].map(|n| rsp.read_imem_word(pc + n));
        path.push(format!(
            "{clock:5} {pc:03X}: {:08X} {:08X}",
            words[0], words[1]
        ));
    }
    path[path.len().saturating_sub(60)..].join("\n")
}

/// Run program `seed` for `slices` time slices. Returns how much of it was
/// compiled.
fn check(seed: u64, native: bool, slices: u32) -> usize {
    let mut a = Run::new(seed, false, false);
    let mut b = Run::new(seed, true, native);
    for n in 1..=slices {
        a.slice();
        b.slice();
        if !a.same(&b) || n % 64 == 0 && a.machine.ram != b.machine.ram {
            let mut found = a.differences(&b);
            found.truncate(24);
            panic!(
                "program {seed}, native {native}, slice {n}:\n{}\n{}",
                found.join("\n"),
                path(seed, n)
            );
        }
        a.cpu();
        b.cpu();
    }
    b.rsp.native.compiled()
}

/// Numbers of the programs to run in place of `few`, and their length.
fn programs(few: std::ops::Range<u64>) -> (std::ops::Range<u64>, u32) {
    match chosen("RSP_FUZZ") {
        Some(range) => (range, 1500),
        None => (few, 300),
    }
}

#[test]
fn fuzz_blocks() {
    let (range, slices) = programs(0..20);
    for seed in range {
        check(seed, false, slices);
    }
}

#[test]
fn fuzz_native() {
    let (range, slices) = programs(100..120);
    let mut compiled = 0;
    for seed in range {
        compiled += check(seed, true, slices);
    }
    if Rsp::new().jit_active() {
        assert!(compiled > 0, "recompiler used");
    }
}

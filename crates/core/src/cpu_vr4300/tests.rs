use super::*;

/// 8 MiB flat RAM at physical address 0.
pub(super) struct Ram(Vec<u8>);

impl Ram {
    fn new() -> Self {
        Ram(vec![0; 8 << 20])
    }
}

impl Vr4300Bus for Ram {
    fn read_u8(&mut self, p: u32) -> u8 {
        self.0[p as usize & 0x7F_FFFF]
    }
    fn read_u16(&mut self, p: u32) -> u16 {
        let p = p as usize & 0x7F_FFFF;
        u16::from_be_bytes([self.0[p], self.0[p + 1]])
    }
    fn read_u32(&mut self, p: u32) -> u32 {
        let p = p as usize & 0x7F_FFFF;
        u32::from_be_bytes(self.0[p..p + 4].try_into().unwrap())
    }
    fn read_u64(&mut self, p: u32) -> u64 {
        let p = p as usize & 0x7F_FFFF;
        u64::from_be_bytes(self.0[p..p + 8].try_into().unwrap())
    }
    fn write_u8(&mut self, p: u32, v: u8) {
        self.0[p as usize & 0x7F_FFFF] = v;
    }
    fn write_u16(&mut self, p: u32, v: u16) {
        let p = p as usize & 0x7F_FFFF;
        self.0[p..p + 2].copy_from_slice(&v.to_be_bytes());
    }
    fn write_u32(&mut self, p: u32, v: u32) {
        let p = p as usize & 0x7F_FFFF;
        self.0[p..p + 4].copy_from_slice(&v.to_be_bytes());
    }
    fn write_u64(&mut self, p: u32, v: u64) {
        let p = p as usize & 0x7F_FFFF;
        self.0[p..p + 8].copy_from_slice(&v.to_be_bytes());
    }
}

const BASE: u64 = 0xFFFF_FFFF_8000_1000;

/// CPU in kernel mode (status CU0|CU1, BEV clear) with `code` at BASE.
pub(super) fn cpu_with(code: &[u32]) -> Vr4300<Ram> {
    let mut cpu = Vr4300::new(Ram::new());
    cpu.cop0.status = 0x3400_0000;
    cpu.update_mode();
    for (n, w) in code.iter().enumerate() {
        cpu.bus.write_u32(0x1000 + 4 * n as u32, *w);
    }
    cpu.set_pc(BASE);
    cpu
}

fn run(cpu: &mut Vr4300<Ram>, n: usize) {
    for _ in 0..n {
        cpu.step();
    }
}

// Encoders
fn i_type(op: u32, rs: u32, rt: u32, imm: u16) -> u32 {
    (op << 26) | (rs << 21) | (rt << 16) | imm as u32
}
fn r_type(rs: u32, rt: u32, rd: u32, sa: u32, funct: u32) -> u32 {
    (rs << 21) | (rt << 16) | (rd << 11) | (sa << 6) | funct
}
const NOP: u32 = 0;

#[test]
fn addiu_lui_ori() {
    let mut cpu = cpu_with(&[
        i_type(0x0F, 0, 1, 0x8000), // lui r1, 0x8000
        i_type(0x0D, 1, 1, 0x1234), // ori r1, r1, 0x1234
        i_type(0x09, 0, 2, 0xFFFF), // addiu r2, r0, -1
    ]);
    run(&mut cpu, 3);
    assert_eq!(cpu.gpr[1], 0xFFFF_FFFF_8000_1234);
    assert_eq!(cpu.gpr[2], u64::MAX);
}

#[test]
fn branch_delay_slot_executes() {
    let mut cpu = cpu_with(&[
        i_type(0x04, 0, 0, 2), // beq r0, r0, +2
        i_type(0x09, 0, 1, 1), // addiu r1, r0, 1 (delay slot)
        i_type(0x09, 0, 2, 2), // skipped
        i_type(0x09, 0, 3, 3), // target
    ]);
    run(&mut cpu, 3);
    assert_eq!(cpu.gpr[1], 1);
    assert_eq!(cpu.gpr[2], 0);
    assert_eq!(cpu.gpr[3], 3);
}

#[test]
fn branch_likely_nullifies_delay_slot() {
    let mut cpu = cpu_with(&[
        i_type(0x15, 0, 0, 2), // bnel r0, r0 (not taken)
        i_type(0x09, 0, 1, 1), // nullified
        i_type(0x09, 0, 2, 2),
    ]);
    run(&mut cpu, 2);
    assert_eq!(cpu.gpr[1], 0);
    assert_eq!(cpu.gpr[2], 2);
}

#[test]
fn overflow_exception_in_delay_slot_sets_bd_and_epc() {
    let mut cpu = cpu_with(&[
        i_type(0x0F, 0, 1, 0x7FFF), // lui r1, 0x7fff
        i_type(0x04, 0, 0, 4),      // beq r0, r0, +4
        r_type(1, 1, 2, 0, 0x20),   // add r2, r1, r1 -> overflow in delay slot
    ]);
    run(&mut cpu, 3);
    assert_eq!(cpu.pc, 0xFFFF_FFFF_8000_0180);
    assert_eq!(cpu.cop0.epc, BASE + 4);
    assert_eq!(cpu.cop0.cause >> 31, 1);
    assert_eq!((cpu.cop0.cause >> 2) & 0x1F, exc::OV as u64);
    assert_eq!(cpu.gpr[2], 0);
}

#[test]
fn unaligned_load_raises_address_error() {
    let mut cpu = cpu_with(&[
        i_type(0x0F, 0, 1, 0x8000), // lui r1, 0x8000
        i_type(0x23, 1, 2, 2),      // lw r2, 2(r1)
    ]);
    run(&mut cpu, 2);
    assert_eq!((cpu.cop0.cause >> 2) & 0x1F, exc::ADEL as u64);
    assert_eq!(cpu.cop0.badvaddr, 0xFFFF_FFFF_8000_0002);
    assert_eq!(cpu.cop0.epc, BASE + 4);
}

#[test]
fn tlb_miss_uses_refill_vector_and_mapping_works() {
    // Map virtual 0x00400000 -> physical 0x00200000 (4 KiB pages)
    let mut cpu = cpu_with(&[i_type(0x23, 0, 2, 0x0000)]); // placeholder
                                                           // lw r2, 0(r3) with r3 = 0x00400004
    cpu.bus.write_u32(0x1000, i_type(0x23, 3, 2, 0));
    cpu.gpr[3] = 0x0040_0004;
    run(&mut cpu, 1);
    assert_eq!(cpu.pc, 0xFFFF_FFFF_8000_0000, "TLB refill vector");
    assert_eq!((cpu.cop0.cause >> 2) & 0x1F, exc::TLBL as u64);
    assert_eq!(cpu.cop0.badvaddr, 0x0040_0004);

    // Install the mapping and retry
    let mut cpu = cpu_with(&[i_type(0x23, 3, 2, 0)]);
    cpu.gpr[3] = 0x0040_0004;
    cpu.bus.write_u32(0x0020_0004, 0xCAFE_BABE);
    cpu.cop0.entryhi = 0x0040_0000;
    cpu.cop0.entrylo0 = ((0x0020_0000 >> 12) << 6) | 0b110; // D|V
    cpu.cop0.entrylo1 = 0;
    cpu.cop0.pagemask = 0;
    cpu.cop0.index = 0;
    cpu.tlb_write(0);
    run(&mut cpu, 1);
    assert_eq!(cpu.gpr[2], 0xFFFF_FFFF_CAFE_BABE);
}

#[test]
fn eret_returns_and_clears_exl() {
    let mut cpu = cpu_with(&[0x4200_0018]); // eret
    cpu.cop0.status |= 2;
    cpu.update_mode();
    cpu.cop0.epc = 0xFFFF_FFFF_8000_2000;
    run(&mut cpu, 1);
    assert_eq!(cpu.pc, 0xFFFF_FFFF_8000_2000);
    assert_eq!(cpu.cop0.status & 2, 0);
}

#[test]
fn interrupt_taken_when_enabled() {
    let mut cpu = cpu_with(&[NOP, NOP]);
    cpu.cop0.status |= 0x401; // IE, IM2
    cpu.set_interrupt_line(2, true);
    run(&mut cpu, 1);
    assert_eq!(cpu.pc, 0xFFFF_FFFF_8000_0180);
    assert_eq!(cpu.cop0.epc, BASE);
    assert_eq!((cpu.cop0.cause >> 2) & 0x1F, 0);
}

#[test]
fn count_runs_at_half_rate_and_compare_fires() {
    let mut cpu = cpu_with(&[NOP; 16]);
    run(&mut cpu, 1); // fills the cache line
    let (cycles, count) = (cpu.cycles, cpu.cop0.count);
    assert_eq!(u64::from(count), cycles / 2);
    cpu.cop0.compare = count + 3;
    run(&mut cpu, 6);
    assert_eq!(cpu.cycles, cycles + 6);
    assert_eq!(cpu.cop0.count, count + 3);
    assert_ne!(cpu.cop0.cause & (1 << 15), 0);
}

#[test]
fn cache_misses_stall() {
    let mut cpu = cpu_with(&[
        i_type(0x0F, 0, 8, 0x8010), // lui r8, 0x8010
        i_type(0x23, 8, 9, 0),      // lw r9, 0(r8): miss
        i_type(0x2B, 8, 9, 4),      // sw r9, 4(r8): hit
        i_type(0x0F, 0, 8, 0x8010), // lui r8, 0x8010
        i_type(0x23, 8, 9, 0x2000), // lw r9, 0x2000(r8): dirty victim
        i_type(0x0F, 0, 8, 0xA010), // lui r8, 0xA010
        i_type(0x23, 8, 9, 0),      // lw r9, 0(r8): uncached
    ]);
    let clocks: Vec<u32> = (0..7).map(|_| cpu.step()).collect();
    let fill = 1 + DCACHE_FILL_PCLOCKS as u32;
    assert_eq!(
        clocks,
        [
            1 + ICACHE_FILL_PCLOCKS as u32,
            fill,
            1,
            1,
            fill + DCACHE_WRITEBACK_PCLOCKS as u32,
            1,
            1 + UNCACHED_READ_PCLOCKS as u32
        ]
    );
}

#[test]
fn lwl_lwr_combine() {
    let mut cpu = cpu_with(&[
        i_type(0x0F, 0, 1, 0x8000), // lui r1, 0x8000
        i_type(0x22, 1, 2, 0x101),  // lwl r2, 0x101(r1)
        i_type(0x26, 1, 2, 0x104),  // lwr r2, 0x104(r1)
    ]);
    cpu.bus.write_u64(0x100, 0x0011_2233_4455_6677);
    run(&mut cpu, 3);
    assert_eq!(cpu.gpr[2], 0x1122_3344);
}

#[test]
fn swl_swr_store_bytes() {
    let mut cpu = cpu_with(&[
        i_type(0x0F, 0, 1, 0x8000), // lui r1, 0x8000
        i_type(0x2A, 1, 2, 0x101),  // swl r2, 0x101(r1)
        i_type(0x2E, 1, 2, 0x104),  // swr r2, 0x104(r1)
    ]);
    cpu.gpr[2] = 0xAABB_CCDD;
    run(&mut cpu, 3);
    // KSEG0 is cached: the stores sit in the data cache until written back.
    assert_eq!(cpu.bus.read_u64(0x100), 0);
    cpu.flush_dcache();
    assert_eq!(cpu.bus.read_u64(0x100), 0x00AA_BBCC_DD00_0000);
}

#[test]
fn cop1_unusable_raises_cpu_exception() {
    let mut cpu = cpu_with(&[0x4482_0000]); // mtc1 r2, f0
    cpu.cop0.status &= !(1 << 29);
    run(&mut cpu, 1);
    assert_eq!((cpu.cop0.cause >> 2) & 0x1F, exc::CPU as u64);
    assert_eq!((cpu.cop0.cause >> 28) & 3, 1);
}

#[test]
fn fpu_add_single() {
    // add.s f4, f0, f2
    let add_s = (0x11 << 26) | (0x10 << 21) | (2 << 16) | (4 << 6);
    let mut cpu = cpu_with(&[add_s]);
    cpu.cop0.status |= 1 << 26; // FR=1
    cpu.update_mode();
    cpu.fpu.fpr[0] = 1.5f32.to_bits() as u64;
    cpu.fpu.fpr[2] = 2.25f32.to_bits() as u64;
    run(&mut cpu, 1);
    assert_eq!(f32::from_bits(cpu.fpu.fpr[4] as u32), 3.75);
}

#[test]
fn fpu_denormal_input_is_unimplemented() {
    let add_s = (0x11 << 26) | (0x10 << 21) | (2 << 16) | (4 << 6);
    let mut cpu = cpu_with(&[add_s]);
    cpu.cop0.status |= 1 << 26;
    cpu.update_mode();
    cpu.fpu.fpr[0] = 1; // denormal
    cpu.fpu.fpr[2] = 1.0f32.to_bits() as u64;
    run(&mut cpu, 1);
    assert_eq!((cpu.cop0.cause >> 2) & 0x1F, exc::FPE as u64);
    assert_ne!(cpu.fpu.fcr31 & (1 << 17), 0);
}

#[test]
fn mult_and_div() {
    let mut cpu = cpu_with(&[
        r_type(1, 2, 0, 0, 0x18), // mult r1, r2
        r_type(0, 0, 3, 0, 0x12), // mflo r3
        r_type(0, 0, 4, 0, 0x10), // mfhi r4
        r_type(1, 2, 0, 0, 0x1A), // div r1, r2
        r_type(0, 0, 5, 0, 0x12), // mflo r5
    ]);
    cpu.gpr[1] = (-7i64) as u64;
    cpu.gpr[2] = 2;
    run(&mut cpu, 5);
    assert_eq!(cpu.gpr[3] as i64, -14);
    assert_eq!(cpu.gpr[4] as i64, -1);
    assert_eq!(cpu.gpr[5] as i64, -3);
}

/// Compare FPU arithmetic against reference vectors produced by an external
/// host-fenv model (`FPU_VECTORS=path cargo test -- --ignored fpu_vectors`).
/// Line format: `dbl op fcr31_in a b result fcr31_out exception`.
#[test]
#[ignore]
fn fpu_vectors() {
    let Ok(path) = std::env::var("FPU_VECTORS") else {
        return;
    };
    let text = std::fs::read_to_string(path).unwrap();
    let mut failures = 0;
    let mut cpu = cpu_with(&[]);
    for line in text.lines() {
        let f: Vec<&str> = line.split_whitespace().collect();
        let dbl = f[0] == "1";
        let op: u32 = f[1].parse().unwrap();
        let fcr_in = u32::from_str_radix(f[2], 16).unwrap();
        let a = u64::from_str_radix(f[3], 16).unwrap();
        let b = u64::from_str_radix(f[4], 16).unwrap();
        let res = u64::from_str_radix(f[5], 16).unwrap();
        let fcr_out = u32::from_str_radix(f[6], 16).unwrap();
        let exc = f[7] == "1";
        let fmt = if dbl { 0x11 } else { 0x10 };
        let funct = [0, 1, 2, 3, 4][op as usize];
        let instr = (0x11 << 26) | (fmt << 21) | (2 << 16) | (4 << 6) | funct;
        cpu.bus.write_u32(0x1000, instr);
        cpu.set_pc(BASE);
        cpu.cop0.status = 0x3400_0000;
        cpu.update_mode();
        cpu.fpu.fcr31 = fcr_in;
        cpu.fpu.fpr[0] = a;
        cpu.fpu.fpr[2] = b;
        cpu.fpu.fpr[4] = 0;
        run(&mut cpu, 1);
        let got_exc = cpu.pc == 0xFFFF_FFFF_8000_0180;
        let got = if dbl {
            cpu.fpu.fpr[4]
        } else {
            cpu.fpu.fpr[4] & 0xFFFF_FFFF
        };
        if got_exc != exc || cpu.fpu.fcr31 != fcr_out || (!exc && got != res) {
            failures += 1;
            if failures <= 40 {
                eprintln!(
                    "{line}  => got res={got:x} fcr31={:x} exc={got_exc}",
                    cpu.fpu.fcr31
                );
            }
        }
    }
    assert_eq!(failures, 0, "{failures} FPU vector mismatches");
}

#[test]
fn idle_skip_matches_executing_the_loop() {
    // b . ; nop
    let code = [0x1000_FFFF, NOP];
    for wired in [0u64, 5, 31, 32, 40, 63] {
        for n in [2u64, 64, 130, 1000] {
            let mut a = cpu_with(&code);
            let mut b = cpu_with(&code);
            a.cop0.wired = wired;
            b.cop0.wired = wired;
            // Once through the loop, so it is in the cache.
            run(&mut a, 2);
            run(&mut b, 2);
            assert!(b.at_idle_loop());
            let start = a.cycles;
            while a.cycles - start < n {
                a.step();
            }
            b.skip_idle(n);
            assert_eq!(a.cycles, b.cycles, "cycles wired={wired} n={n}");
            assert_eq!(a.pc, b.pc, "pc wired={wired} n={n}");
            assert_eq!(a.cop0.count, b.cop0.count, "count wired={wired} n={n}");
            assert_eq!(a.cop0.random, b.cop0.random, "random wired={wired} n={n}");
            assert!(b.at_idle_loop());
        }
    }
}

#[test]
fn idle_loop_is_detected_after_one_iteration() {
    let mut cpu = cpu_with(&[0x1000_FFFF, NOP]);
    // Entering the loop is not enough: the filter needs the back edge.
    assert!(!cpu.in_idle_loop());
    cpu.step(); // b .
    assert!(!cpu.in_idle_loop());
    cpu.step(); // nop (delay slot), back at the branch
    assert!(cpu.in_idle_loop());
}

#[test]
fn idle_loop_requires_nop_delay_slot() {
    let cpu = &mut cpu_with(&[0x1000_FFFF, i_type(0x09, 0, 1, 1)]);
    assert!(!cpu.at_idle_loop());
}

/// Where a CPU is. The instruction before the next one only matters when it
/// is the branch the next one belongs to.
pub(super) fn pipeline<B: Vr4300Bus>(cpu: &Vr4300<B>) -> (u64, u64, bool, Option<(u64, bool)>) {
    let branch = cpu.next_in_delay.then_some((cpu.cur_pc, cpu.cur_in_delay));
    (cpu.pc, cpu.next_pc, cpu.next_in_delay, branch)
}

/// The run engine (and recompiler, where built) gives exactly the state
/// single steps give, whatever cycle budget the caller uses.
#[test]
fn runs_match_single_steps() {
    let j = |op: u32, target: u64| (op << 26) | ((target >> 2) as u32 & 0x03FF_FFFF);
    let code = [
        i_type(0x0F, 0, 8, 0x8010), // 0: lui r8, 0x8010
        i_type(0x09, 0, 9, 3000),   // 1: addiu r9, r0, 3000
        i_type(0x23, 8, 10, 0),     // 2: lw r10, 0(r8)
        r_type(10, 9, 10, 0, 0x21), // 3: addu r10, r10, r9
        i_type(0x2B, 8, 10, 0),     // 4: sw r10, 0(r8)
        r_type(0, 10, 11, 3, 0x00), // 5: sll r11, r10, 3
        r_type(11, 9, 12, 0, 0x26), // 6: xor r12, r11, r9
        i_type(0x3F, 8, 12, 8),     // 7: sd r12, 8(r8)
        i_type(0x20, 8, 13, 9),     // 8: lb r13, 9(r8)
        r_type(10, 9, 0, 0, 0x19),  // 9: multu r10, r9
        r_type(0, 0, 14, 0, 0x12),  // 10: mflo r14
        i_type(0x0A, 9, 15, 1000),  // 11: slti r15, r9, 1000
        i_type(0x04, 15, 0, 2),     // 12: beq r15, r0, 15
        i_type(0x09, 16, 16, 1),    // 13: addiu r16, r16, 1 (delay)
        i_type(0x09, 17, 17, 3),    // 14: addiu r17, r17, 3
        i_type(0x15, 15, 0, 1),     // 15: bnel r15, r0, 17
        i_type(0x09, 18, 18, 1),    // 16: addiu r18, r18, 1 (delay)
        0x4013_4800,                // 17: mfc0 r19, Count
        i_type(0x0C, 9, 20, 7),     // 18: andi r20, r9, 7
        i_type(0x09, 8, 8, 16),     // 19: addiu r8, r8, 16
        i_type(0x09, 9, 9, 0xFFFF), // 20: addiu r9, r9, -1
        i_type(0x05, 9, 0, 0xFFEC), // 21: bne r9, r0, 2
        r_type(0, 9, 21, 2, 0x38),  // 22: dsll r21, r9, 2 (delay)
        j(0x03, BASE + 4 * 26),     // 23: jal 26
        NOP,                        // 24
        i_type(0x04, 0, 0, 0xFFFF), // 25: b . (after return)
        r_type(31, 0, 0, 0, 0x08),  // 26: jr r31
        i_type(0x09, 22, 22, 5),    // 27: addiu r22, r22, 5 (delay)
    ];
    let mut a = cpu_with(&code);
    let mut b = cpu_with(&code);
    a.cop0.compare = 3000;
    b.cop0.compare = 3000;
    a.blocks.enabled = false;
    let mut budget = 1;
    while b.cycles < 500_000 {
        // Native code as soon as a block is hot enough to be compiled.
        #[cfg(vr4300_jit)]
        b.blocks.native.collect(true);
        budget = budget % 13 + 1;
        if b.run_block(budget).is_none() {
            b.step();
        }
        while a.cycles < b.cycles {
            a.step();
        }
        assert_eq!(a.cycles, b.cycles, "cycles at pc {:X}", b.pc);
        assert_eq!(a.gpr, b.gpr, "registers at pc {:X}", b.pc);
        assert_eq!((a.hi, a.lo), (b.hi, b.lo));
        assert_eq!(pipeline(&a), pipeline(&b));
        assert_eq!(
            (a.cop0.count, a.cop0.random, a.cop0.cause, a.count_half),
            (b.cop0.count, b.cop0.random, b.cop0.cause, b.count_half)
        );
    }
    assert_eq!(b.gpr[9], 0, "loop finished");
    #[cfg(vr4300_jit)]
    assert!(b.blocks.native.compiled() > 0, "recompiler used");
    a.flush_dcache();
    b.flush_dcache();
    assert!(a.bus.0 == b.bus.0, "memory");
}

/// Loops of all lengths, up to beyond what is compiled in one piece, with a
/// short cut to the branch at their end.
#[test]
fn loops_of_any_length_match_single_steps() {
    for n in 0..80u16 {
        let mut code = vec![
            i_type(0x09, 0, 9, 200),    // 0: addiu r9, r0, 200
            i_type(0x0C, 9, 10, 1),     // 1: andi r10, r9, 1
            i_type(0x05, 10, 0, n + 1), // 2: bne r10, r0, 4 + n
            i_type(0x09, 8, 8, 1),      // 3: addiu r8, r8, 1 (delay)
        ];
        code.extend((0..n).map(|k| i_type(0x09, 8, 8, k))); // addiu r8, r8, k
        code.extend([
            i_type(0x05, 9, 0, 0u16.wrapping_sub(n + 4)), // 4 + n: bne r9, r0, 1
            i_type(0x09, 9, 9, 0xFFFF),                   // addiu r9, r9, -1 (delay)
            i_type(0x04, 0, 0, 0xFFFF),                   // b .
            NOP,
        ]);
        let mut a = cpu_with(&code);
        let mut b = cpu_with(&code);
        a.blocks.enabled = false;
        while b.gpr[9] != u64::MAX {
            #[cfg(vr4300_jit)]
            b.blocks.native.collect(true);
            if b.run_block(150).is_none() {
                b.step();
            }
            while a.cycles < b.cycles {
                a.step();
            }
            assert_eq!(a.cycles, b.cycles, "length {n}");
            assert_eq!(a.gpr, b.gpr, "length {n}");
            assert_eq!(pipeline(&a), pipeline(&b), "length {n}");
        }
        #[cfg(vr4300_jit)]
        assert!(b.blocks.native.compiled() > 0, "recompiler used");
    }
}

/// FPU loads, stores and register moves in runs (native where the
/// recompiler is built) match single steps: with 64-bit registers, with
/// odd registers as upper halves (Status.FR clear), and with coprocessor 1
/// disabled (every one of them raises an exception).
#[test]
fn fpu_moves_in_runs_match_single_steps() {
    let cop1 = |fmt: u32, rt: u32, fs: u32| (0x11 << 26) | (fmt << 21) | (rt << 16) | (fs << 11);
    let code = [
        i_type(0x0F, 0, 8, 0x8010),  // 0: lui r8, 0x8010
        i_type(0x09, 0, 9, 2000),    // 1: addiu r9, r0, 2000
        cop1(4, 9, 1),               // 2: mtc1 r9, f1
        cop1(4, 8, 2),               // 3: mtc1 r8, f2
        cop1(5, 8, 3),               // 4: dmtc1 r8, f3
        i_type(0x39, 8, 1, 0),       // 5: swc1 f1, 0(r8)
        i_type(0x39, 8, 2, 4),       // 6: swc1 f2, 4(r8)
        i_type(0x3D, 8, 3, 8),       // 7: sdc1 f3, 8(r8)
        i_type(0x31, 8, 5, 4),       // 8: lwc1 f5, 4(r8)
        i_type(0x31, 8, 4, 0),       // 9: lwc1 f4, 0(r8)
        i_type(0x35, 8, 7, 8),       // 10: ldc1 f7, 8(r8)
        cop1(0, 10, 5),              // 11: mfc1 r10, f5
        cop1(0, 11, 4),              // 12: mfc1 r11, f4
        cop1(1, 12, 7),              // 13: dmfc1 r12, f7
        cop1(0, 0, 1),               // 14: mfc1 r0, f1
        r_type(13, 10, 13, 0, 0x21), // 15: addu r13, r13, r10
        i_type(0x09, 8, 8, 16),      // 16: addiu r8, r8, 16
        i_type(0x09, 9, 9, 0xFFFF),  // 17: addiu r9, r9, -1
        i_type(0x05, 9, 0, 0xFFF0),  // 18: bne r9, r0, 2
        cop1(4, 13, 9),              // 19: mtc1 r13, f9 (delay)
        i_type(0x04, 0, 0, 0xFFFF),  // 20: b .
        NOP,
    ];
    for status in [0x3400_0000u64, 0x3000_0000, 0x1000_0000] {
        let mut a = cpu_with(&code);
        let mut b = cpu_with(&code);
        for cpu in [&mut a, &mut b] {
            cpu.cop0.status = status;
            cpu.update_mode();
            for (i, r) in cpu.fpu.fpr.iter_mut().enumerate() {
                *r = 0x1111_1111_2222_2222u64.wrapping_mul(i as u64 + 1);
            }
        }
        a.blocks.enabled = false;
        let mut budget = 1;
        while b.cycles < 300_000 {
            // Native code as soon as the loop is hot enough to be compiled.
            #[cfg(vr4300_jit)]
            b.blocks.native.collect(true);
            budget = budget % 13 + 1;
            if b.run_block(budget).is_none() {
                b.step();
            }
            while a.cycles < b.cycles {
                a.step();
            }
            assert_eq!(a.cycles, b.cycles, "cycles at pc {:X}", b.pc);
            assert_eq!(a.gpr, b.gpr, "registers at pc {:X}", b.pc);
            assert_eq!(a.fpu.fpr, b.fpu.fpr, "FPU registers at pc {:X}", b.pc);
            assert_eq!(pipeline(&a), pipeline(&b));
            assert_eq!(
                (a.cop0.count, a.cop0.cause, a.cop0.epc, a.cop0.status),
                (b.cop0.count, b.cop0.cause, b.cop0.epc, b.cop0.status)
            );
        }
        if status & (1 << 29) != 0 {
            assert_eq!(b.gpr[9], 0, "loop finished");
            #[cfg(vr4300_jit)]
            assert!(b.blocks.native.compiled() > 0, "recompiler used");
        }
        a.flush_dcache();
        b.flush_dcache();
        assert!(a.bus.0 == b.bus.0, "memory");
    }
}

/// Interrupts turned off and on in runs (native where the recompiler is
/// built) match single steps, with Count and Random read in between, an
/// interrupt that comes at any time, and a change of the FPU's mode.
#[test]
fn interrupts_off_and_on_in_runs_match_single_steps() {
    let mfc0 = |rt: u32, rd: u32| (0x10 << 26) | (rt << 16) | (rd << 11);
    let mtc0 = |rt: u32, rd: u32| (0x10 << 26) | (4 << 21) | (rt << 16) | (rd << 11);
    let code = [
        i_type(0x09, 0, 9, 4000),    // 0: addiu r9, r0, 4000
        mfc0(10, 12),                // 1: mfc0 r10, Status
        i_type(0x09, 0, 11, 0xFFFE), // 2: addiu r11, r0, -2
        r_type(10, 11, 11, 0, 0x24), // 3: and r11, r10, r11
        mtc0(11, 12),                // 4: mtc0 r11, Status (off)
        mfc0(13, 9),                 // 5: mfc0 r13, Count
        r_type(14, 13, 14, 0, 0x21), // 6: addu r14, r14, r13
        mfc0(15, 1),                 // 7: mfc0 r15, Random
        r_type(14, 15, 14, 0, 0x21), // 8: addu r14, r14, r15
        r_type(10, 18, 10, 0, 0x26), // 9: xor r10, r10, r18
        mtc0(10, 12),                // 10: mtc0 r10, Status (on)
        i_type(0x09, 9, 9, 0xFFFF),  // 11: addiu r9, r9, -1
        i_type(0x0C, 9, 19, 1),      // 12: andi r19, r9, 1
        i_type(0x05, 19, 0, 0xFFF3), // 13: bne r19, r0, 1
        mfc0(13, 9),                 // 14: mfc0 r13, Count (delay)
        i_type(0x05, 9, 0, 0xFFF1),  // 15: bne r9, r0, 1
        mtc0(10, 12),                // 16: mtc0 r10, Status (delay)
        i_type(0x04, 0, 0, 0xFFFF),  // 17: b .
        NOP,
    ];
    let handler = [
        mfc0(26, 9),              // mfc0 k0, Count
        i_type(0x09, 26, 26, 97), // addiu k0, k0, 97
        mtc0(26, 11),             // mtc0 k0, Compare
        i_type(0x09, 17, 17, 1),  // addiu r17, r17, 1
        0x4200_0018,              // eret
        NOP,
    ];
    // Changed in Status each time: nothing, FR, CU1
    for flip in [0, 1 << 26, 1 << 29] {
        let mut a = cpu_with(&code);
        let mut b = cpu_with(&code);
        for cpu in [&mut a, &mut b] {
            for (n, w) in handler.iter().enumerate() {
                cpu.bus.write_u32(0x180 + 4 * n as u32, *w);
            }
            cpu.cop0.status = 0x3400_8001;
            cpu.cop0.compare = 500;
            cpu.update_mode();
            cpu.gpr[18] = flip;
        }
        a.blocks.enabled = false;
        let mut budget = 1;
        while b.gpr[9] != 0 || b.cycles < 1000 {
            assert!(b.cycles < 1_000_000, "loop finishes");
            // Native code as soon as the loop is hot enough to be compiled.
            #[cfg(vr4300_jit)]
            b.blocks.native.collect(true);
            budget = budget % 61 + 1;
            if b.run_block(budget).is_none() {
                b.step();
            }
            while a.cycles < b.cycles {
                a.step();
            }
            assert_eq!(a.cycles, b.cycles, "cycles at pc {:X}", b.pc);
            assert_eq!(a.gpr, b.gpr, "registers at pc {:X}", b.pc);
            assert_eq!(pipeline(&a), pipeline(&b));
            assert_eq!(
                (a.cop0.count, a.cop0.random, a.cop0.cause, a.count_half),
                (b.cop0.count, b.cop0.random, b.cop0.cause, b.count_half)
            );
            assert_eq!(
                (a.cop0.epc, a.cop0.status, a.fpu_mode),
                (b.cop0.epc, b.cop0.status, b.fpu_mode)
            );
        }
        assert!(b.gpr[17] > 100, "interrupts taken");
        #[cfg(vr4300_jit)]
        assert!(
            b.blocks.native.code_at(BASE + 4).is_some(),
            "the loop is compiled from its first instruction on"
        );
    }
}

/// A branch in the delay slot of a jump: its target is relative to the outer
/// target, where its own delay slot runs, and an exception there reports the
/// inner branch.
#[test]
fn branch_in_delay_slot() {
    let mut cpu = cpu_with(&[
        0x0800_0000 | 0x1010 >> 2, // j 0x10
        i_type(0x04, 0, 0, 2),     // beq r0, r0, +2
        0,
        0,
        i_type(0x09, 0, 8, 1), // 0x10: addiu r8, r0, 1
        i_type(0x09, 0, 9, 1), // 0x14
        i_type(0x09, 0, 9, 2), // 0x18: 0x10 + 2 * 4
    ]);
    let start = cpu.pc;
    run(&mut cpu, 4);
    assert_eq!((cpu.gpr[8], cpu.gpr[9]), (1, 2));

    let mut cpu = cpu_with(&[
        0x0800_0000 | 0x1010 >> 2,
        i_type(0x04, 0, 0, 2),
        0,
        0,
        0x0000_000C, // 0x10: syscall
    ]);
    run(&mut cpu, 3);
    assert_eq!(cpu.cop0.epc, start + 4);
    assert_ne!(cpu.cop0.cause & 1 << 31, 0, "BD");
}

/// Invalidating a data cache line keeps its dirty flag, and creating a dirty
/// line does not set it.
#[test]
fn cache_ops_and_dirty_flag() {
    let mut cpu = cpu_with(&[]);
    let (vaddr, paddr) = (0xFFFF_FFFF_8010_0000, 0x10_0000);
    let line = DCache::index(vaddr);
    assert!(cpu.store_u32(vaddr, 5));
    for op in [0x11, 0x15, 0x01] {
        cpu.dcache.set_tag(line, paddr, true);
        cpu.cache_op(op, vaddr, paddr);
        let l = cpu.dcache.line(line);
        assert_eq!((l.valid, l.dirty), (false, true), "op {op:#X}");
    }
    cpu.cache_op(0x0D, vaddr, paddr);
    let l = cpu.dcache.line(line);
    assert_eq!((l.valid, l.dirty), (true, false));
}

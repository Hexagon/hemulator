use super::*;

#[derive(Default)]
struct TestHost {
    ram: Vec<u8>,
    sp_irq: Option<bool>,
    dpc: [u32; 8],
}

impl TestHost {
    fn new() -> Self {
        Self {
            ram: vec![0; 0x10000],
            ..Default::default()
        }
    }
}

impl RspHost for TestHost {
    fn rdram_read_u32(&mut self, addr: u32) -> u32 {
        let a = addr as usize;
        if a + 4 > self.ram.len() {
            return 0;
        }
        u32::from_be_bytes([
            self.ram[a],
            self.ram[a + 1],
            self.ram[a + 2],
            self.ram[a + 3],
        ])
    }
    fn rdram_write_u32(&mut self, addr: u32, val: u32) {
        let a = addr as usize;
        if a + 4 <= self.ram.len() {
            self.ram[a..a + 4].copy_from_slice(&val.to_be_bytes());
        }
    }
    fn set_sp_interrupt(&mut self, level: bool) {
        self.sp_irq = Some(level);
    }
    fn dpc_read(&mut self, reg: u32, _dmem: &[u8; 4096], _behind: i64) -> u32 {
        self.dpc[reg as usize]
    }
    fn dpc_write(&mut self, reg: u32, val: u32, _dmem: &[u8; 4096], _behind: i64) {
        self.dpc[reg as usize] = val;
    }
}

fn load(rsp: &mut Rsp, program: &[u32]) {
    for (i, w) in program.iter().enumerate() {
        rsp.write_imem_word(i as u32 * 4, *w);
    }
    rsp.write_pc_register(0);
}

fn run_until_break(rsp: &mut Rsp, host: &mut TestHost) {
    rsp.write_register(0x10, 0x5); // clear halt, clear broke
    for _ in 0..10_000 {
        rsp.run(30, host);
        if rsp.is_halted() {
            return;
        }
    }
    panic!("RSP did not halt");
}

const BREAK: u32 = 0x0000_000D;
const NOP: u32 = 0;

fn addiu(rt: u32, rs: u32, imm: u16) -> u32 {
    0x2400_0000 | rs << 21 | rt << 16 | imm as u32
}

#[test]
fn power_on_halted() {
    let rsp = Rsp::new();
    assert!(rsp.is_halted());
    assert_eq!(rsp.read_register(0x10) & 1, 1);
}

#[test]
fn scalar_program_and_break() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    load(
        &mut rsp,
        &[
            addiu(1, 0, 5),
            addiu(2, 1, 0xFFFF), // r2 = 4
            0x0022_1821,         // addu r3, r1, r2
            0xAC03_0010,         // sw r3, 0x10(r0)
            BREAK,
            NOP,
        ],
    );
    run_until_break(&mut rsp, &mut host);
    assert_eq!(rsp.r[3], 9);
    assert_eq!(rsp.read_dmem_word(0x10), 9);
    assert_eq!(rsp.read_register(0x10) & 3, 3, "halted + broke");
}

#[test]
fn break_raises_interrupt_when_enabled() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    load(&mut rsp, &[BREAK, NOP]);
    rsp.write_register(0x10, 1 << 8);
    run_until_break(&mut rsp, &mut host);
    assert_eq!(host.sp_irq, Some(true));
}

#[test]
fn branch_delay_slot_and_link() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    load(
        &mut rsp,
        &[
            0x0C00_0004,    // jal 0x10
            addiu(1, 0, 1), // delay slot
            addiu(2, 0, 2), // skipped
            BREAK,
            addiu(3, 0, 3), // 0x10
            BREAK,
            NOP,
        ],
    );
    run_until_break(&mut rsp, &mut host);
    assert_eq!(rsp.r[1], 1);
    assert_eq!(rsp.r[2], 0);
    assert_eq!(rsp.r[3], 3);
    assert_eq!(rsp.r[31], 8);
}

#[test]
fn dma_read_with_count_and_skip() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    for i in 0..0x100 {
        host.ram[0x1000 + i] = i as u8;
    }
    rsp.write_register(0x00, 0x0000); // DMEM 0
    rsp.write_register(0x04, 0x1000);
    // length 8 (raw 7 -> 0), count 1 (2 rows), skip 8
    rsp.write_register(0x08, 0x7 | 1 << 12 | 8 << 20);
    assert_eq!(rsp.read_register(0x18), 1, "DMA busy");
    rsp.run(1000, &mut host);
    assert_eq!(rsp.read_register(0x18), 0);
    assert_eq!(rsp.read_dmem_word(0), 0x0001_0203);
    assert_eq!(rsp.read_dmem_word(8), 0x1011_1213, "second row after skip");
    assert_eq!(
        rsp.read_register(0x08),
        0xFF8 | 8 << 20,
        "length after completion, skip kept"
    );
}

#[test]
fn semaphore() {
    let rsp = Rsp::new();
    assert_eq!(rsp.read_register(0x1C), 0);
    assert_eq!(rsp.read_register(0x1C), 1);
    let mut rsp = rsp;
    rsp.write_register(0x1C, 0);
    assert_eq!(rsp.read_register(0x1C), 0);
}

#[test]
fn vector_add_and_store() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    for i in 0..8u16 {
        let o = i as usize * 2;
        rsp.write_dmem(o as u32, 0);
        rsp.write_dmem(o as u32 + 1, i as u8 + 1);
    }
    load(
        &mut rsp,
        &[
            0xC801_2000, // lqv v1[0], 0(r0)
            0x4A01_0890, // vadd v2, v1, v1
            0xE802_2001, // sqv v2[0], 0x10(r0)
            BREAK,
            NOP,
        ],
    );
    run_until_break(&mut rsp, &mut host);
    for i in 0..8u32 {
        let v = (rsp.read_dmem(0x10 + i * 2) as u16) << 8 | rsp.read_dmem(0x11 + i * 2) as u16;
        assert_eq!(v, 2 * (i as u16 + 1));
    }
}

#[test]
fn vrcp_matches_reference_table() {
    let vu = VectorUnit::new();
    let mut vu = vu;
    // VRCP of 1 -> 0x7FFF_FFFF style (reciprocal of 1 in 16.16 is 0x10000)
    vu.r[1].0[0] = 1;
    // vrcp v2[0], v1[0]: e=8 (element 0 broadcast)
    let op = 0x4A00_0000 | 1 << 25 | 8 << 21 | 1 << 16 | 2 << 6 | 0x30;
    vu.execute(op);
    assert_eq!(vu.divout, 0x7FFF);
    assert_eq!(vu.r[2].0[0], 0xC000);
}

#[test]
fn mtc0_writes_dpc() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    load(
        &mut rsp,
        &[
            addiu(1, 0, 0x1234),
            0x4081_4800, // mtc0 r1, c9 (DPC_END)
            0x4002_4800, // mfc0 r2, c9
            BREAK,
            NOP,
        ],
    );
    run_until_break(&mut rsp, &mut host);
    assert_eq!(host.dpc[1], 0x1234);
    assert_eq!(rsp.r[2], 0x1234);
}

#[test]
fn load_use_stall_costs_cycles() {
    // lw followed by dependent addu stalls; independent instructions do not.
    let mut a = Rsp::new();
    let mut b = Rsp::new();
    let mut host = TestHost::new();
    load(&mut a, &[0x8C01_0000, 0x0021_1021, BREAK, NOP]); // lw r1; addu r2,r1,r1
    load(&mut b, &[0x8C01_0000, 0x0063_1021, BREAK, NOP]); // lw r1; addu r2,r3,r3
    a.write_register(0x10, 5);
    b.write_register(0x10, 5);
    let ca = a.instruction(&mut host) + a.instruction(&mut host);
    let cb = b.instruction(&mut host) + b.instruction(&mut host);
    assert!(ca > cb, "stall {} vs {}", ca, cb);
}

/// Microcode starts on the first part of a DMA while the rest arrives, by
/// polling SP_MEM_ADDR.
/// The word after a block can decide whether the block's last instruction runs
/// alone.
#[test]
fn word_after_a_block_counts() {
    let run = |blocks: bool| {
        let mut rsp = Rsp::new();
        rsp.use_blocks = blocks;
        let mut host = TestHost::new();
        load(&mut rsp, &[addiu(1, 1, 1); 200]);
        let mut seen = Vec::new();
        for n in 0..20 {
            if n == 10 {
                // VXOR, which runs together with the instruction before it.
                rsp.write_imem_word(4 * 64, 0x4A00_002C);
            }
            rsp.write_register(0x10, 2); // set halt
            rsp.write_pc_register(0);
            rsp.write_register(0x10, 1); // clear halt
            rsp.run(3 * 64, &mut host);
            seen.push((rsp.pc, rsp.clock, rsp.r[1]));
        }
        seen
    };
    let expected = run(false);
    assert_ne!(expected[0].0, expected[19].0);
    assert_eq!(run(true), expected);
}

#[test]
fn dma_progress_is_visible() {
    let mut rsp = Rsp::new();
    let mut host = TestHost::new();
    host.ram[0x1000..0x2000].fill(0xAB);
    rsp.write_register(0x00, 0);
    rsp.write_register(0x04, 0x1000);
    rsp.write_register(0x08, 0xFFF);
    rsp.run(256 * 3, &mut host); // 256 of 512 clocks
    assert_eq!(rsp.read_register(0x18), 1, "DMA busy");
    assert_eq!(rsp.read_register(0x00), 0x800);
    assert_eq!(rsp.read_dmem_word(0x7FC), 0xABAB_ABAB);
    assert_eq!(rsp.read_dmem_word(0x800), 0);
    rsp.run(256 * 3, &mut host);
    assert_eq!(rsp.read_register(0x18), 0);
    assert_eq!(rsp.read_dmem_word(0xFFC), 0xABAB_ABAB);
}

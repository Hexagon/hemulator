//! x87 and MMX instructions in the processor: operand addresses, exceptions
//! and the shared registers. The arithmetic is tested in `x87`.

use crate::cpu_8086::{ArrayMemory, Cpu8086, CpuModel, Memory8086};

const CODE: u32 = 0x1_0000;

fn run(model: CpuModel, code: &[u8], steps: usize) -> Cpu8086<ArrayMemory> {
    let mut cpu = Cpu8086::with_model(ArrayMemory::new(), model);
    cpu.memory.load_program(CODE, code);
    // Vector n points at 0000:1000 + n
    for n in 0..32u32 {
        cpu.memory.write_u16(n * 4, 0x1000 + n as u16);
    }
    cpu.cs = 0x1000;
    cpu.ds = 0x2000;
    cpu.ss = 0x3000;
    cpu.sp = 0x100;
    cpu.ip = 0;
    for _ in 0..steps {
        cpu.step();
    }
    cpu
}

#[test]
fn memory_operands() {
    let cpu = run(
        CpuModel::Intel80486,
        &[
            0xC7, 0x06, 0x10, 0x00, 0x07, 0x00, // mov word [10h],7
            0xDF, 0x06, 0x10, 0x00, // fild word [10h]
            0xD9, 0xFA, // fsqrt
            0xDC, 0xC8, // fmul st0,st0
            0xDB, 0x1E, 0x14, 0x00, // fistp dword [14h]
            0xDF, 0xE0, // fnstsw ax
        ],
        6,
    );
    assert_eq!(cpu.memory.read_u16(0x2_0014), 7);
    assert_eq!(cpu.ax & 0x3800, 0, "the stack is empty again");
}

#[test]
fn without_a_coprocessor_nothing_is_stored() {
    // How programs look for a coprocessor
    let code = [
        0xC7, 0x06, 0x10, 0x00, 0x5A, 0x5A, // mov word [10h],5A5Ah
        0xDB, 0xE3, // fninit
        0xDD, 0x3E, 0x10, 0x00, // fnstsw [10h]
    ];
    for (model, status) in [
        (CpuModel::Intel80386, 0x5A5A),
        (CpuModel::Intel80486SX, 0x5A5A),
        (CpuModel::Intel80486, 0),
        (CpuModel::IntelPentium, 0),
    ] {
        let cpu = run(model, &code, 3);
        assert_eq!(cpu.memory.read_u16(0x2_0010), status, "{model:?}");
    }
}

#[test]
fn math_fault_with_numeric_error_set() {
    let cpu = run(
        CpuModel::Intel80486,
        &[
            0x0F, 0x20, 0xC0, // mov eax,cr0
            0x0C, 0x20, // or al,20h (NE)
            0x0F, 0x22, 0xC0, // mov cr0,eax
            0xC7, 0x06, 0x10, 0x00, 0x7B, 0x03, // mov word [10h],037Bh
            0xD9, 0x2E, 0x10, 0x00, // fldcw [10h]: divide by zero unmasked
            0xD9, 0xE8, // fld1
            0xD9, 0xEE, // fldz
            0xDE, 0xF9, // fdivp
            0x9B, // wait
        ],
        9,
    );
    assert_eq!(cpu.ip, 0x1010);
    assert_eq!(cpu.memory.read_u16(0x3_00FA), 24, "return address: WAIT");
}

#[test]
fn a_waiting_exception_holds_the_processor() {
    /// Counts FERR# and has IGNNE# as a switch
    struct Board {
        memory: ArrayMemory,
        errors: u32,
        ignore: bool,
    }
    impl Memory8086 for Board {
        fn read(&self, addr: u32) -> u8 {
            self.memory.read(addr)
        }
        fn write(&mut self, addr: u32, val: u8) {
            self.memory.write(addr, val);
        }
        fn fpu_error(&mut self, new: bool) -> bool {
            assert_eq!(new, self.errors == 0);
            self.errors += 1;
            self.ignore
        }
    }
    let mut memory = ArrayMemory::new();
    // fldcw [10h] / fld1 / fldz / fdivp / fld1
    let code = [
        0xD9, 0x2E, 0x10, 0x00, 0xD9, 0xE8, 0xD9, 0xEE, 0xDE, 0xF9, 0xD9, 0xE8,
    ];
    memory.load_program(CODE, &code);
    memory.write_u16(0x2_0010, 0x037B);
    let board = Board {
        memory,
        errors: 0,
        ignore: false,
    };
    let mut cpu = Cpu8086::with_model(board, CpuModel::IntelPentium);
    (cpu.cs, cpu.ds, cpu.ip) = (0x1000, 0x2000, 0);
    for _ in 0..6 {
        cpu.step();
    }
    assert_eq!((cpu.ip, cpu.memory.errors), (10, 2));
    cpu.memory.ignore = true;
    cpu.step();
    assert_eq!(cpu.ip, 12);
}

#[test]
fn mmx_uses_the_registers_of_the_fpu() {
    let cpu = run(
        CpuModel::IntelPentiumMMX,
        &[
            0x66, 0xB8, 0x80, 0xFF, 0x01, 0x7F, // mov eax,7F01FF80h
            0x0F, 0x6E, 0xC8, // movd mm1,eax
            0x0F, 0x62, 0xC9, // punpckldq mm1,mm1
            0x0F, 0xEC, 0xC9, // paddsb mm1,mm1
            0x0F, 0x7F, 0x0E, 0x10, 0x00, // movq [10h],mm1
            0x0F, 0x71, 0xE1, 0x04, // psraw mm1,4
        ],
        6,
    );
    let sum = u64::from_le_bytes(std::array::from_fn(|i| {
        cpu.memory.read(0x2_0010 + i as u32)
    }));
    assert_eq!(sum, 0x7F02_FE80_7F02_FE80);
    assert_eq!(cpu.fpu.mmx(1), 0x07F0_FFE8_07F0_FFE8);
    assert_eq!(cpu.fpu.tag_word(), 0x5559, "all registers are used");
}

//! Random programs: [`Vr4300::run_block`], interpreted and compiled, against
//! [`Vr4300::step`].
//!
//! `VR4300_FUZZ=first..last cargo test -p emu_core --features vr4300-jit fuzz`
//! runs the programs with these numbers instead of the few of a normal test.

use super::tests::pipeline;
use super::{Vr4300, Vr4300Bus};

/// Pseudo-random numbers (SplitMix64).
struct Rng(u64);

impl Rng {
    fn next(&mut self) -> u64 {
        self.0 = self.0.wrapping_add(0x9E37_79B9_7F4A_7C15);
        mix(self.0)
    }

    fn below(&mut self, n: u32) -> u32 {
        (self.next() >> 33) as u32 % n
    }

    fn chance(&mut self, percent: u32) -> bool {
        self.below(100) < percent
    }

    fn pick<T: Copy>(&mut self, of: &[T]) -> T {
        of[self.below(of.len() as u32) as usize]
    }
}

fn mix(mut z: u64) -> u64 {
    z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
    z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
    z ^ (z >> 31)
}

const RAM: u32 = 8 << 20;

/// RAM, and above it a device whose registers change with time and every
/// access. Memory is sometimes busy. Remembers all accesses.
struct Machine {
    ram: Vec<u8>,
    now: u64,
    io: u32,
    log: u64,
}

impl Machine {
    fn read(&mut self, p: u32, n: usize) -> u64 {
        let value = if p < RAM {
            let p = p as usize;
            self.ram[p..p + n]
                .iter()
                .fold(0, |v, b| v << 8 | u64::from(*b))
        } else {
            self.io += 1;
            mix(self.now ^ u64::from(p) << 32 ^ u64::from(self.io)) >> (64 - 8 * n)
        };
        self.remember(u64::from(p) << 8 | n as u64, value);
        value
    }

    fn write(&mut self, p: u32, n: usize, value: u64) {
        if p < RAM {
            let p = p as usize;
            self.ram[p..p + n].copy_from_slice(&value.to_be_bytes()[8 - n..]);
        } else {
            self.io += 1;
        }
        self.remember(u64::from(p) << 8 | n as u64 | 0x80, value);
    }

    fn remember(&mut self, access: u64, value: u64) {
        self.log = mix(self.log ^ access ^ self.now << 40).wrapping_add(value);
    }

    /// The device wants attention.
    fn interrupt(&self) -> bool {
        self.io & 0x18 == 0x18
    }
}

impl Vr4300Bus for Machine {
    fn read_u8(&mut self, p: u32) -> u8 {
        self.read(p, 1) as u8
    }
    fn read_u16(&mut self, p: u32) -> u16 {
        self.read(p, 2) as u16
    }
    fn read_u32(&mut self, p: u32) -> u32 {
        self.read(p, 4) as u32
    }
    fn read_u64(&mut self, p: u32) -> u64 {
        self.read(p, 8)
    }
    fn read_line32(&mut self, p: u32) -> [u32; 8] {
        // The recompiler looks at code, too: that leaves no trace.
        let before = (self.io, self.log);
        let line = std::array::from_fn(|n| self.read(p + 4 * n as u32, 4) as u32);
        if p < RAM {
            (self.io, self.log) = before;
        }
        line
    }
    fn write_u8(&mut self, p: u32, v: u8) {
        self.write(p, 1, v.into());
    }
    fn write_u16(&mut self, p: u32, v: u16) {
        self.write(p, 2, v.into());
    }
    fn write_u32(&mut self, p: u32, v: u32) {
        self.write(p, 4, v.into());
    }
    fn write_u64(&mut self, p: u32, v: u64) {
        self.write(p, 8, v);
    }
    fn advance(&mut self, cycles: u32) {
        self.now += u64::from(cycles);
    }
    fn memory_wait(&self) -> u32 {
        if self.now & 0x300 == 0x300 {
            (self.now >> 5) as u32 & 7
        } else {
            0
        }
    }
    fn io_counter(&self) -> u32 {
        self.io
    }
}

fn i_type(op: u32, rs: u32, rt: u32, imm: u32) -> u32 {
    op << 26 | rs << 21 | rt << 16 | imm & 0xFFFF
}

fn r_type(rs: u32, rt: u32, rd: u32, sa: u32, funct: u32) -> u32 {
    rs << 21 | rt << 16 | rd << 11 | sa << 6 | funct
}

fn cop0(rs: u32, rt: u32, rd: u32) -> u32 {
    0x10 << 26 | rs << 21 | rt << 16 | rd << 11
}

/// Words of a program, and its physical address. One page, so it can be
/// mapped as well.
const PROGRAM: u32 = 256;
const CODE: u32 = 0x0001_0000;
/// Where the same page is mapped, for one address space identifier each to
/// this code and to a copy of it.
const MAPPED_CODE: u64 = 0x0040_0000;
/// Data: cached and uncached KSEG addresses, then mapped pages that can be
/// written, that can only be read, and that are not there.
const DATA: u32 = 0x0010_0000;
const POINTERS: [u64; 6] = [
    0xFFFF_FFFF_8010_0100,
    0xFFFF_FFFF_A010_0100,
    0x0050_0100,
    0x0050_1100,
    0x0050_2100,
    0xFFFF_FFFF_A400_0100,
];

/// Registers with a purpose; r1 to r7 and r24, r25 hold anything.
const POINTER: u32 = 8; // to r13: POINTERS
const CODE_POINTER: u32 = 14; // KSEG0 address in the program
const TARGET: u32 = 15; // to r18: addresses in the program to jump to
const STATUS: u32 = 19; // to r21: values for Status
const TAG: u32 = 22; // for TagLo
const FCR31: u32 = 23;
const KERNEL: u32 = 26;
const ENTRYHI: u32 = 28; // and r29: two address spaces

const STATUS_VALUES: [u64; 3] = [
    0x3400_8401, // FPU with 32 registers; timer and device interrupts
    0x3000_8401, // 16 registers
    0x1400_8401, // no FPU
];

fn any(rng: &mut Rng) -> u32 {
    rng.pick(&[0, 1, 2, 3, 4, 5, 6, 7, 24, 25, 31])
}

/// A register to change: none of those with a purpose.
fn target(rng: &mut Rng) -> u32 {
    rng.pick(&[0, 1, 2, 3, 4, 5, 6, 7, 24, 25])
}

fn fpu_instruction(rng: &mut Rng) -> u32 {
    let (fs, ft, fd) = (rng.below(6), rng.below(6), rng.below(6));
    let cop1 = |fmt: u32, ft: u32, fs: u32, fd: u32, op: u32| {
        0x11 << 26 | fmt << 21 | ft << 16 | fs << 11 | fd << 6 | op
    };
    match rng.below(100) {
        0..=54 => {
            let op = rng.pick(&[
                0, 0, 0, 1, 1, 1, 2, 2, 2, 3, 4, 5, 6, 6, 7, 0x0D, 0x0D, 0x20, 0x21, 0x24, 0x08,
                0x0F, 0x25, 0x32, 0x34, 0x3C, 0x3E, 0x3F, 0x31, 0x13,
            ]);
            cop1(rng.pick(&[0x10, 0x10, 0x10, 0x11]), ft, fs, fd, op)
        }
        55..=62 => cop1(
            rng.pick(&[0x14, 0x14, 0x15]),
            0,
            fs,
            fd,
            rng.pick(&[0x20, 0x20, 0x21]),
        ),
        63..=82 => {
            let fmt = rng.pick(&[0, 0, 1, 4, 4, 4, 5, 2]);
            let rt = if fmt < 4 { target(rng) } else { any(rng) };
            let fs = if fmt == 2 { 31 } else { fs };
            cop1(fmt, rt, fs, 0, 0)
        }
        83..=85 => cop1(6, FCR31, 31, 0, 0),
        86 => cop1(rng.pick(&[3, 7, 0x12]), any(rng), fs, 0, 0),
        _ => {
            // BC1x: some way forward or back.
            0x11 << 26 | 8 << 21 | rng.below(4) << 16 | (rng.below(24).wrapping_sub(10) & 0xFFFF)
        }
    }
}

fn instruction(rng: &mut Rng, at: u32) -> u32 {
    let (s, t, d) = (any(rng), any(rng), target(rng));
    let imm = rng.pick(&[0, 1, 4, 0x7FFF, 0x8000, 0xFFFF, 0x1234, 0xFF00]) ^ rng.below(8);
    match rng.below(1000) {
        0..=199 => {
            let op = rng.pick(&[
                0x00, 0x02, 0x03, 0x04, 0x06, 0x07, 0x10, 0x11, 0x12, 0x13, 0x14, 0x16, 0x17, 0x18,
                0x19, 0x20, 0x21, 0x21, 0x21, 0x22, 0x23, 0x24, 0x25, 0x25, 0x26, 0x27, 0x2A, 0x2B,
                0x2D, 0x2F, 0x38, 0x3A, 0x3B, 0x3C, 0x3E, 0x3F, 0x0F, 0x2C, 0x2E,
            ]);
            r_type(s, t, d, rng.below(32), op)
        }
        200..=214 => {
            let op = rng.pick(&[0x1A, 0x1B, 0x1C, 0x1D, 0x1E, 0x1F]);
            r_type(s, t, 0, 0, op)
        }
        215..=319 => {
            let op = rng.pick(&[
                0x08, 0x09, 0x09, 0x0A, 0x0B, 0x0C, 0x0D, 0x0E, 0x0F, 0x18, 0x19,
            ]);
            i_type(op, if op == 0x0F { 0 } else { s }, d, imm)
        }
        // Loads and stores
        320..=569 => {
            let op = rng.pick(&[
                0x20, 0x21, 0x23, 0x23, 0x23, 0x23, 0x24, 0x25, 0x27, 0x37, 0x22, 0x26, 0x1A, 0x1B,
                0x30, 0x34, 0x28, 0x29, 0x2B, 0x2B, 0x2B, 0x2B, 0x3F, 0x3F, 0x2A, 0x2E, 0x2C, 0x2D,
                0x38, 0x3C, 0x31, 0x31, 0x35, 0x39, 0x39, 0x3D,
            ]);
            let base = match rng.below(100) {
                0..=59 => POINTER,
                60..=69 => POINTER + 1,
                70..=89 => POINTER + 2,
                90..=93 => POINTER + 3,
                94..=95 => POINTER + 4,
                96..=98 => POINTER + 5,
                _ => s,
            };
            let mut offset = rng.below(64) * 8;
            if base < POINTER + 2 && rng.chance(40) {
                // Other half of the cache, or another line for the same place.
                offset += rng.pick(&[0x1000, 0x2000, 0x3000]);
            }
            offset += match rng.below(20) {
                0 => rng.below(8),
                1..=7 => 4,
                _ => 0,
            };
            let rt = if !(0x28..=0x2E).contains(&op) {
                d.max(1) & 7
            } else {
                t
            };
            i_type(op, base, rt, offset.wrapping_sub(0x100))
        }
        // Constant addresses
        570..=579 => i_type(0x0F, 0, d, rng.pick(&[0x8010, 0xA010, 0x0050, 0xA400])),
        580..=589 => i_type(
            rng.pick(&[0x23, 0x2B, 0x20, 0x3D, 0x31]),
            d,
            1,
            imm & 0x7FFC,
        ),
        // Branches
        590..=729 => {
            let to = rng.below(PROGRAM);
            let to = if rng.chance(70) {
                (at + rng.below(20)).saturating_sub(9).min(PROGRAM - 1)
            } else {
                to
            };
            let offset = to.wrapping_sub(at + 1);
            match rng.below(12) {
                0..=6 => i_type(
                    rng.pick(&[4, 5, 6, 7, 0x14, 0x15, 0x16, 0x17]),
                    s,
                    t,
                    offset,
                ),
                7..=8 => {
                    let kind = rng.pick(&[0, 1, 2, 3, 0x10, 0x11, 0x12, 0x13]);
                    i_type(1, s, kind, offset)
                }
                9 => i_type(4, 0, 0, offset),
                10 => (2 + rng.below(2)) << 26 | (CODE / 4 + to),
                _ => {
                    let target = rng.pick(&[TARGET, TARGET + 1, TARGET + 2, TARGET + 3, 31]);
                    let link = rng.pick(&[0, 31, 31, 24]);
                    r_type(target, 0, link, 0, 0x08 + rng.below(2))
                }
            }
        }
        730..=899 => fpu_instruction(rng),
        // Traps
        900..=909 => r_type(s, t, 0, 0, rng.pick(&[0x30, 0x31, 0x32, 0x33, 0x34, 0x36])),
        910..=914 => i_type(1, s, rng.pick(&[8, 9, 10, 11, 12, 14]), imm),
        // System calls, breakpoints and nonsense
        915..=918 => rng.pick(&[0x0C, 0x0D, 0x05, 0x01]),
        919..=920 => i_type(rng.pick(&[0x12, 0x13, 0x1F, 0x32, 0x33, 0x3B]), s, t, imm),
        // COP0
        921..=944 => cop0(
            rng.pick(&[0, 0, 1]),
            d,
            rng.pick(&[9, 9, 9, 1, 1, 11, 12, 13, 14, 8, 28, 10, 17]),
        ),
        945..=950 => cop0(4, STATUS + rng.below(3), 12),
        951..=954 => cop0(4, ENTRYHI + rng.below(2), 10),
        955..=956 => cop0(4, rng.pick(&[0, TAG]), 28),
        957..=958 => 0x10 << 26 | 1 << 25 | rng.pick(&[0x01, 0x08]),
        // CACHE: any operation, on data and on the program.
        959..=979 => {
            let op = rng.pick(&[
                0x00, 0x04, 0x08, 0x10, 0x10, 0x14, 0x18, 0x01, 0x05, 0x09, 0x0D, 0x11, 0x15, 0x15,
                0x19, 0x02,
            ]);
            let base = if op & 3 == 0 || rng.chance(20) {
                CODE_POINTER
            } else {
                POINTER
            };
            i_type(0x2F, base, op, rng.below(64) * 16)
        }
        // New code
        980..=983 => i_type(0x2B, CODE_POINTER, any(rng), rng.below(PROGRAM) * 4),
        984..=989 => i_type(0x19, POINTER, POINTER, rng.pick(&[0x10, 0xFFF0])),
        _ => 0,
    }
}

fn is_branch(w: u32) -> bool {
    match w >> 26 {
        0x00 => matches!(w & 0x3F, 0x08 | 0x09),
        0x01 => w >> 16 & 0xC == 0,
        0x02..=0x07 | 0x14..=0x17 => true,
        0x11 => w >> 21 & 31 == 8,
        _ => false,
    }
}

/// The instruction often ends a piece of native code: it can raise an
/// exception, always jumps, or is left to the interpreter.
fn is_eventful(w: u32) -> bool {
    let (rs, rt, funct) = (w >> 21 & 31, w >> 16 & 31, w & 0x3F);
    match w >> 26 {
        0x00 => {
            matches!(funct, 0x01 | 0x05 | 0x08..=0x0D | 0x20 | 0x22 | 0x2C | 0x2E | 0x30..=0x36)
        }
        0x01 => rt & 8 != 0,
        0x02 | 0x03 | 0x08 | 0x10 | 0x12 | 0x13 | 0x18 | 0x1F | 0x2F | 0x32 | 0x33 | 0x3B => true,
        0x04 => rs == rt,
        0x11 => matches!(rs, 3 | 6 | 7 | 0x12) || rs & 0x10 != 0 && matches!(funct, 0x13 | 0x31),
        op @ (0x1A | 0x1B | 0x20..) => {
            let aligned = match op {
                0x21 | 0x25 | 0x29 => w & 1 == 0,
                0x23 | 0x27 | 0x2B | 0x30 | 0x31 | 0x38 | 0x39 => w & 3 == 0,
                0x34 | 0x35 | 0x37 | 0x3C | 0x3D | 0x3F => w & 7 == 0,
                _ => true,
            };
            !aligned || !(POINTER..POINTER + 3).contains(&rs)
        }
        _ => false,
    }
}

/// Exception handlers. An interrupt sets the timer again and goes on
/// anywhere in the program (it may have been stuck); after an exception the
/// program goes on with the next instruction.
fn handlers(machine: &mut Machine, timer: u32) {
    let k = KERNEL;
    let skip = [
        cop0(0, k, 14), // mfc0 k0, EPC
        i_type(0x09, k, k, 4),
        cop0(4, k, 14),
        0x4200_0018, // eret
        0,
    ];
    let general = [
        cop0(0, k, 13), // mfc0 k0, Cause
        i_type(0x0C, k, k, 0x7C),
        i_type(0x05, k, 0, 12),
        cop0(0, k, 9), // mfc0 k0, Count
        i_type(0x09, k, k + 1, timer),
        cop0(4, k + 1, 11), // Compare
        i_type(0x0C, k, k, 0x3FC),
        r_type(k, CODE_POINTER, k, 0, 0x21),
        cop0(4, k, 14),
        i_type(0x23, POINTER + 5, 0, 0), // the device
        0x4200_0018,
        0,
        0,
        0,
        0,
    ];
    let mut put = |at: u32, code: &[u32]| {
        for (n, w) in code.iter().enumerate() {
            machine.write_u32(at + 4 * n as u32, *w);
        }
    };
    put(0x000, &skip);
    put(0x180, &general);
    put(0x180 + 4 * general.len() as u32, &skip);
}

fn random_value(rng: &mut Rng) -> u64 {
    let v = rng.next();
    match rng.below(8) {
        0 => rng.pick(&[
            0,
            1,
            2,
            31,
            32,
            0x7FFF_FFFF,
            0xFFFF_FFFF_8000_0000,
            u64::MAX,
        ]),
        1 => v,
        2 => v & 0xFF,
        3 => u64::MAX << 63 >> rng.below(63),
        _ => v as i32 as u64,
    }
}

fn random_float(rng: &mut Rng, calm: bool) -> u64 {
    let v = rng.next();
    let single = match rng.below(12) {
        0 | 9.. if calm && rng.chance(95) => ((rng.below(200) as f32) / 4.0).to_bits(),
        0 => rng.pick(&[
            0,
            0x8000_0000,
            1,
            0x007F_FFFF,
            0x0080_0000,
            0x0100_0000,
            0x7F7F_FFFF,
            0x7F80_0000,
            0x7FC0_0000,
            0x7FBF_FFFF,
            0x4F00_0000,
            0xCF00_0000,
        ]),
        1..=8 => ((rng.below(2000) as f32 - 1000.0) / 8.0).to_bits(),
        _ => v as u32,
    };
    match rng.below(4) {
        0 => f64::from(f32::from_bits(single)).to_bits(),
        1 if !calm => rng.next(),
        _ => u64::from(single) | v & 0xFFFF_FFFF_0000_0000,
    }
}

fn new_cpu(seed: u64) -> Vr4300<Machine> {
    let mut rng = Rng(mix(seed));
    // Most programs are calm: something eventful is rare, so that native code
    // gets far.
    let calm = !seed.is_multiple_of(4);
    let status_values = &STATUS_VALUES[..if calm { 2 } else { 3 }];
    let mut machine = Machine {
        ram: vec![0; RAM as usize],
        now: 0,
        io: 0,
        log: 0,
    };
    handlers(&mut machine, rng.pick(&[60, 250, 900]));
    for copy in [0, 0x1000] {
        let mut previous = 0;
        for n in 0..PROGRAM {
            let w = if copy != 0 && rng.chance(97) {
                machine.read_u32(CODE + 4 * n)
            } else {
                loop {
                    let w = instruction(&mut rng, n);
                    let eventful = is_eventful(w) || is_branch(w) && is_branch(previous);
                    if !calm || !eventful || rng.chance(3) {
                        break w;
                    }
                }
            };
            previous = w;
            machine.write_u32(CODE + copy + 4 * n, w);
        }
        // The page ends with a jump back.
        let end = CODE + copy + 4 * (PROGRAM - 2);
        machine.write_u32(end, (2 << 26) | (CODE / 4));
    }
    for n in 0..0x4000 / 4 {
        let v = random_float(&mut rng, calm) as u32;
        machine.write_u32(DATA + 4 * n, v);
    }

    let mut cpu = Vr4300::new(machine);
    for r in 1..32 {
        cpu.gpr[r] = random_value(&mut rng);
    }
    for r in 0..32 {
        cpu.fpu.fpr[r] = random_float(&mut rng, calm);
    }
    cpu.gpr[8..14].copy_from_slice(&POINTERS);
    let kseg0 = 0xFFFF_FFFF_8000_0000 | u64::from(CODE);
    cpu.gpr[CODE_POINTER as usize] = kseg0;
    for r in 0..4 {
        let base = if rng.chance(50) { kseg0 } else { MAPPED_CODE };
        cpu.gpr[TARGET as usize + r] = base + 4 * u64::from(rng.below(PROGRAM));
    }
    cpu.gpr[31] = kseg0;
    for (n, r) in cpu.gpr[19..22].iter_mut().enumerate() {
        *r = status_values[n % status_values.len()];
    }
    cpu.gpr[TAG as usize] = u64::from(CODE >> 4 | 0x80);
    let modes = [
        0,
        0x0100_0000,
        1,
        2,
        3,
        0x0100_0002,
        0x80,
        0xF80,
        0x0100_0800,
    ];
    let modes = &modes[..if calm { 6 } else { 9 }];
    cpu.gpr[FCR31 as usize] = rng.pick(modes);
    cpu.gpr[28..30].copy_from_slice(&[1, 2]);

    // Two address spaces map the program's page, from its two copies.
    let page = |paddr: u32, flags: u64| u64::from(paddr >> 12) << 6 | flags;
    let (writable, readable, invalid) = (0x1E, 0x1A, 0x18);
    let entries = [
        (MAPPED_CODE | 1, page(CODE, writable), invalid),
        (MAPPED_CODE | 2, page(CODE + 0x1000, writable), invalid),
        (0x0050_0001, page(DATA, writable), page(DATA, readable)),
        (
            0x0050_0002,
            page(DATA + 0x1000, writable),
            page(DATA, readable),
        ),
    ];
    for (n, (hi, lo0, lo1)) in entries.into_iter().enumerate() {
        cpu.cop0.entryhi = hi;
        cpu.cop0.entrylo0 = lo0;
        cpu.cop0.entrylo1 = lo1;
        cpu.tlb_write(n);
    }
    cpu.cop0.entryhi = 1;
    cpu.cop0.status = rng.pick(status_values);
    cpu.cop0.compare = 1000;
    cpu.cop0.wired = u64::from(rng.pick(&[0u32, 4, 40]));
    cpu.update_mode();
    cpu.set_pc(kseg0);
    cpu
}

/// Compare all that the CPU remembers.
fn assert_same(a: &Vr4300<Machine>, b: &Vr4300<Machine>, all: bool, context: &str) {
    assert_eq!(a.cycles, b.cycles, "cycles, {context}");
    assert_eq!(pipeline(a), pipeline(b), "pipeline, {context}");
    assert_eq!(a.gpr, b.gpr, "registers, {context}");
    assert_eq!((a.hi, a.lo), (b.hi, b.lo), "HI and LO, {context}");
    assert_eq!(a.fpu.fpr, b.fpu.fpr, "FPU registers, {context}");
    assert_eq!(a.fpu.fcr31, b.fpu.fcr31, "FCR31, {context}");
    assert_eq!(
        format!("{:X?}", a.cop0),
        format!("{:X?}", b.cop0),
        "COP0, {context}"
    );
    assert_eq!(
        (a.count_half, a.ll_bit, a.stalled, a.cop2_latch),
        (b.count_half, b.ll_bit, b.stalled, b.cop2_latch),
        "{context}"
    );
    assert_eq!(
        (a.bus.now, a.bus.io, a.bus.log),
        (b.bus.now, b.bus.io, b.bus.log),
        "bus, {context}"
    );
    if !all {
        return;
    }
    for i in 0..512 {
        let (x, y) = (&a.icache.lines[i], &b.icache.lines[i]);
        assert_eq!(
            (x.tag, x.valid, x.words),
            (y.tag, y.valid, y.words),
            "instruction cache line {i}, {context}"
        );
        let (x, y) = (a.dcache.line(i), b.dcache.line(i));
        assert_eq!(
            (x.tag, x.valid, x.dirty, x.bytes),
            (y.tag, y.valid, y.dirty, y.bytes),
            "data cache line {i}, {context}"
        );
    }
    assert!(a.bus.ram == b.bus.ram, "memory, {context}");
}

/// Run program `seed` in both ways for `cycles`. Returns how much of it was
/// compiled.
fn check(seed: u64, native: bool, cycles: u64) -> usize {
    let mut a = new_cpu(seed);
    let mut b = new_cpu(seed);
    a.blocks.enabled = false;
    b.blocks.set_jit(native);
    let mut rng = Rng(seed);
    let mut runs = 0u32;
    let mut trail = Vec::new();
    while b.cycles < cycles {
        #[cfg(vr4300_jit)]
        b.blocks.native.collect(true);
        // Mostly short runs, as emulation has them; some long ones.
        let budget = match rng.below(8) {
            0 => 1 + rng.below(4),
            1..=5 => 1 + rng.below(200),
            _ => 1 + rng.below(3000),
        };
        let start = (b.pc, b.cycles);
        match b.run_block(budget) {
            Some(used) => assert_eq!(b.cycles, start.1 + u64::from(used)),
            None => {
                let used = b.step();
                b.bus.advance(used);
            }
        }
        b.set_interrupt_line(2, b.bus.interrupt());
        while a.cycles < b.cycles {
            let used = a.step();
            a.bus.advance(used);
            a.set_interrupt_line(2, a.bus.interrupt());
            trail.push(a.cur_pc);
        }
        runs += 1;
        let last = trail.len().saturating_sub(40);
        let context = || {
            format!(
                "program {seed}, native {native}, run {runs} from {:X} at {} with budget {budget}, \
                 last {:X?}",
                start.0,
                start.1,
                &trail[last..]
            )
        };
        if a.cycles != b.cycles
            || a.gpr != b.gpr
            || a.bus.log != b.bus.log
            || runs.is_multiple_of(16)
        {
            assert_same(&a, &b, runs.is_multiple_of(256), &context());
        }
        if trail.len() > 10_000 {
            trail.clear();
        }
    }
    assert_same(
        &a,
        &b,
        true,
        &format!("program {seed}, native {native}, end"),
    );
    #[cfg(vr4300_jit)]
    return b.blocks.native.compiled();
    #[cfg(not(vr4300_jit))]
    0
}

/// Numbers of the programs to run in place of `few`, and their length.
fn programs(few: std::ops::Range<u64>) -> (std::ops::Range<u64>, u64) {
    let Ok(range) = std::env::var("VR4300_FUZZ") else {
        return (few, 60_000);
    };
    let (first, last) = range.split_once("..").expect("first..last");
    let number = |s: &str| s.parse().expect("program number");
    (number(first)..number(last), 200_000)
}

#[test]
fn fuzz_interpreted_runs() {
    let (range, cycles) = programs(0..12);
    for seed in range {
        check(seed, false, cycles);
    }
}

#[cfg(vr4300_jit)]
#[test]
fn fuzz_native_runs() {
    let (range, cycles) = programs(100..112);
    let mut compiled = 0;
    for seed in range {
        compiled += check(seed, true, cycles);
    }
    assert!(compiled > 0, "recompiler used");
}

//! The BIOS calls (SWI instructions), carried out by the emulator.
//!
//! The arithmetic is done with integers as in the BIOS itself, so that results
//! are the same to the last bit. Programs can hand the calls any pointers and
//! lengths: all address arithmetic wraps, and nothing here may panic or loop
//! without end.

use crate::GbaBus;
use emu_core::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7, ProcessorMode};
use emu_core::logging::{log, LogCategory, LogLevel};

/// The interrupts that have occurred, for `IntrWait`: in IWRAM, set by the
/// interrupt handler
pub(crate) const INTERRUPT_FLAGS: u32 = 0x0300_7FF8;
/// Where `SoftReset` continues: 0 = cartridge, else EWRAM
const RESET_TARGET: u32 = 0x0300_7FFA;
/// The top of IWRAM, which the BIOS uses itself
const BIOS_RAM: u32 = 0x0300_7E00;

pub(crate) const CARTRIDGE: u32 = 0x0800_0000;
const EWRAM: u32 = 0x0200_0000;
const IO: u32 = 0x0400_0000;

/// The instruction that the BIOS has fetched last when it starts a program, and
/// when it returns from a call
pub(crate) const LATCH_AFTER_START: u32 = 0xE129_F000;
const LATCH_AFTER_CALL: u32 = 0xE3A0_2004;

/// What `GetBiosChecksum` answers on a Game Boy Advance
const CHECKSUM: u32 = 0xBAAE_187F;

/// The flags of `RegisterRamReset` for the serial port, sound and all else
pub(crate) const ALL_REGISTERS: u32 = 0xE0;

/// More entries than this in one affine call would overwrite all memory
const MAX_AFFINE_ENTRIES: u32 = 0x1_0000;

/// Set the registers as the BIOS leaves them, and continue at `entry`
pub(crate) fn start_program(cpu: &mut Arm7Tdmi<GbaBus>, entry: u32) {
    cpu.gpr = [0; 16];
    cpu.cpsr = ProcessorMode::System.to_bits();
    cpu.gpr[13] = 0x0300_7F00;
    cpu.set_banked_sp(ProcessorMode::Irq, 0x0300_7FA0);
    cpu.set_banked_sp(ProcessorMode::Supervisor, 0x0300_7FE0);
    cpu.halted = false;
    cpu.memory.bios_latch = LATCH_AFTER_START;
    cpu.set_pc(entry);
}

/// Carry out call `number`. Returns false for one that is not implemented.
pub(crate) fn call(cpu: &mut Arm7Tdmi<GbaBus>, number: u32) -> bool {
    log(LogCategory::Stubs, LogLevel::Debug, || {
        format!(
            "SWI 0x{:02X} called at PC=${:08X} R0={:08X} R1={:08X} R2={:08X}",
            number, cpu.gpr[15], cpu.gpr[0], cpu.gpr[1], cpu.gpr[2]
        )
    });
    cpu.memory.bios_latch = LATCH_AFTER_CALL;
    let [r0, r1, r2, r3] = [cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]];
    // The BIOS does not copy from itself
    let readable = r0 & 0x0E00_0000 != 0;
    let memory = &mut cpu.memory;
    match number {
        0x00 => soft_reset(cpu),
        0x01 => register_ram_reset(memory, r0),
        // Halt, and Stop which also turns off the clock
        0x02 | 0x03 => cpu.halted = true,
        0x04 => intr_wait(cpu, r0 != 0, r1 as u16),
        0x05 => {
            cpu.gpr[0] = 1;
            cpu.gpr[1] = 1;
            intr_wait(cpu, true, 1);
        }
        0x06 => div(cpu, r0, r1),
        0x07 => div(cpu, r1, r0),
        0x08 => cpu.gpr[0] = r0.isqrt(),
        0x09 => cpu.gpr[0] = arc_tan(r0 as i32) as u32,
        0x0A => cpu.gpr[0] = u32::from(arc_tan2(r0 as i32, r1 as i32)),
        0x0B if readable => cpu_set(memory, r0, r1, r2),
        0x0C if readable => cpu_fast_set(memory, r0, r1, r2),
        0x0D => {
            cpu.gpr[0] = CHECKSUM;
            cpu.gpr[1] = 1;
            cpu.gpr[3] = 0x4000;
        }
        0x0E => bg_affine_set(memory, r0, r1, r2),
        0x0F => obj_affine_set(memory, r0, r1, r2, r3),
        0x10 if readable => bit_unpack(memory, r0, r1, r2),
        0x11 if readable => lz77_uncomp(memory, r0, r1, Unit::Byte),
        0x12 if readable => lz77_uncomp(memory, r0, r1, Unit::Halfword),
        0x13 if readable => huff_uncomp(memory, r0, r1),
        0x14 if readable => rl_uncomp(memory, r0, r1, Unit::Byte),
        0x15 if readable => rl_uncomp(memory, r0, r1, Unit::Halfword),
        0x16 if readable => diff_8bit_unfilter(memory, r0, r1, Unit::Byte),
        0x17 if readable => diff_8bit_unfilter(memory, r0, r1, Unit::Halfword),
        0x18 if readable => diff_16bit_unfilter(memory, r0, r1),
        0x0B | 0x0C | 0x10..=0x18 => {}
        // SoundBias, without the slow change that avoids a click
        0x19 => memory.write_halfword(IO + 0x88, if r0 != 0 { 0x200 } else { 0 }),
        0x1F => cpu.gpr[0] = midi_key_to_freq(memory.read_word(r0.wrapping_add(4)), r1, r2),
        // MultiBoot: no other machine answered
        0x25 => cpu.gpr[0] = 1,
        _ => {
            log(LogCategory::Stubs, LogLevel::Warn, || {
                format!(
                    "Unhandled BIOS SWI 0x{number:02X} at PC={:08X}",
                    cpu.gpr[15]
                )
            });
            return false;
        }
    }
    true
}

// ---- Reset and interrupts ----

fn soft_reset(cpu: &mut Arm7Tdmi<GbaBus>) {
    let entry = if cpu.memory.read_byte(RESET_TARGET) == 0 {
        CARTRIDGE
    } else {
        EWRAM
    };
    fill(&mut cpu.memory, BIOS_RAM, 0x200);
    start_program(cpu, entry);
}

/// Clear `len` bytes from `start`
fn fill(memory: &mut GbaBus, start: u32, len: u32) {
    for addr in (start..start + len).step_by(4) {
        memory.write_word(addr, 0);
    }
}

pub(crate) fn register_ram_reset(memory: &mut GbaBus, what: u32) {
    let clear_registers = |memory: &mut GbaBus, from: u32, to: u32| {
        for register in (from..to).step_by(2) {
            memory.write_halfword(IO + register, 0);
        }
    };

    // The screen is blanked in any case
    memory.write_halfword(IO, 0x0080);
    let memories = [
        (0x01, EWRAM, 0x4_0000),
        (0x02, 0x0300_0000, BIOS_RAM - 0x0300_0000),
        (0x04, 0x0500_0000, 0x400),
        (0x08, 0x0600_0000, 0x1_8000),
        (0x10, 0x0700_0000, 0x400),
    ];
    for (flag, start, len) in memories {
        if what & flag != 0 {
            fill(memory, start, len);
        }
    }
    if what & 0x20 != 0 {
        // Serial port
        clear_registers(memory, 0x120, 0x12C);
        memory.write_halfword(IO + 0x134, 0x8000);
        clear_registers(memory, 0x140, 0x142);
        clear_registers(memory, 0x150, 0x15A);
    }
    if what & 0x40 != 0 {
        // Sound: the wave memory, then the channels, and the master switch last
        clear_registers(memory, 0x90, 0xA0);
        clear_registers(memory, 0x60, 0x86);
        memory.write_halfword(IO + 0x88, 0x0200);
    }
    if what & 0x80 != 0 {
        // Picture, DMA, timers and interrupts
        clear_registers(memory, 0x04, 0x56);
        for scale in [0x20, 0x26, 0x30, 0x36] {
            memory.write_halfword(IO + scale, 0x0100);
        }
        clear_registers(memory, 0xB0, 0xE0);
        clear_registers(memory, 0x100, 0x110);
        memory.write_halfword(IO + 0x200, 0);
        memory.write_halfword(IO + 0x202, 0xFFFF);
        memory.write_halfword(IO + 0x204, 0);
        memory.write_halfword(IO + 0x208, 0);
    }
}

fn intr_wait(cpu: &mut Arm7Tdmi<GbaBus>, discard_old: bool, flags: u16) {
    let occurred = cpu.memory.take_awaited_interrupts(flags);
    if occurred && !discard_old {
        return;
    }
    cpu.memory.write_halfword(IO + 0x208, 1);
    cpu.wait_for_interrupts(flags);
}

// ---- Arithmetic ----

fn div(cpu: &mut Arm7Tdmi<GbaBus>, numerator: u32, denominator: u32) {
    let (n, d) = (numerator as i32, denominator as i32);
    let (quotient, remainder) = if d == 0 {
        // The BIOS only comes back from this for -1, 0 and 1
        (if n < 0 { -1 } else { 1 }, n)
    } else {
        (n.wrapping_div(d), n.wrapping_rem(d))
    };
    cpu.gpr[0] = quotient as u32;
    cpu.gpr[1] = remainder as u32;
    cpu.gpr[3] = quotient.unsigned_abs();
}

/// The arc tangent of a 1.14 fixed-point number, as an angle where 10000h is
/// a full turn
fn arc_tan(tan: i32) -> i32 {
    let square = -(tan.wrapping_mul(tan) >> 14);
    let mut sum = 0xA9;
    for term in [0x390, 0x91C, 0xFB6, 0x16AA, 0x2081, 0x3651, 0xA2F9] {
        sum = (square.wrapping_mul(sum) >> 14).wrapping_add(term);
    }
    i32::from((tan.wrapping_mul(sum) >> 16) as i16)
}

/// The angle of the point (`x`, `y`), 0 to FFFFh
fn arc_tan2(x: i32, y: i32) -> u16 {
    let ratio = |a: i32, b: i32| arc_tan(a.wrapping_shl(14).wrapping_div(b));
    let angle = if y == 0 {
        if x >= 0 {
            0
        } else {
            0x8000
        }
    } else if x == 0 {
        if y > 0 {
            0x4000
        } else {
            0xC000
        }
    } else {
        let (width, height) = (x.unsigned_abs(), y.unsigned_abs());
        // On the diagonal between two halves, the one to the right wins below
        let flat = width > height || (width == height && (y > 0 || x > 0));
        match (flat, x > 0, y > 0) {
            (true, true, _) => ratio(y, x),
            (true, false, _) => ratio(y, x) + 0x8000,
            (false, _, true) => 0x4000 - ratio(x, y),
            (false, _, false) => 0xC000 - ratio(x, y),
        }
    };
    angle as u16
}

/// Sine and cosine in 1.14 fixed point, of an angle where 100h is a full turn
fn sin_cos(angle: u8) -> (i32, i32) {
    // The BIOS has these in a table, rounded towards zero
    let sine = |angle: u8| {
        let turn = f64::from(angle) / 128.0 * std::f64::consts::PI;
        (turn.sin() * 16384.0) as i32
    };
    (sine(angle), sine(angle.wrapping_add(64)))
}

/// The matrix that turns by `angle` and scales by `sx` and `sy`, 8.8 fixed point
fn affine_matrix(sx: u16, sy: u16, angle: u16) -> [i16; 4] {
    let (sin, cos) = sin_cos((angle >> 8) as u8);
    let (sx, sy) = (i32::from(sx as i16), i32::from(sy as i16));
    [sx * cos, -sx * sin, sy * sin, sy * cos].map(|value| (value >> 14) as i16)
}

fn bg_affine_set(memory: &mut GbaBus, mut src: u32, mut dst: u32, count: u32) {
    for _ in 0..count.min(MAX_AFFINE_ENTRIES) {
        let word = |offset: u32| memory.read_word(src.wrapping_add(offset)) as i32;
        let halfword = |offset: u32| memory.read_halfword(src.wrapping_add(offset));
        let signed = |offset: u32| i32::from(halfword(offset) as i16);
        let (texture_x, texture_y) = (word(0), word(4));
        let (screen_x, screen_y) = (signed(8), signed(10));
        let matrix = affine_matrix(halfword(12), halfword(14), halfword(16));
        let [pa, pb, pc, pd] = matrix.map(i32::from);
        let start = |center: i32, x: i32, y: i32| {
            center
                .wrapping_sub(x.wrapping_mul(screen_x))
                .wrapping_sub(y.wrapping_mul(screen_y)) as u32
        };
        let (start_x, start_y) = (start(texture_x, pa, pb), start(texture_y, pc, pd));

        for value in matrix {
            memory.write_halfword(dst, value as u16);
            dst = dst.wrapping_add(2);
        }
        for value in [start_x, start_y] {
            memory.write_word(dst, value);
            dst = dst.wrapping_add(4);
        }
        src = src.wrapping_add(20);
    }
}

fn obj_affine_set(memory: &mut GbaBus, mut src: u32, mut dst: u32, count: u32, stride: u32) {
    for _ in 0..count.min(MAX_AFFINE_ENTRIES) {
        let [sx, sy, angle] = [0, 2, 4].map(|n| memory.read_halfword(src.wrapping_add(n)));
        for value in affine_matrix(sx, sy, angle) {
            memory.write_halfword(dst, value as u16);
            dst = dst.wrapping_add(stride);
        }
        src = src.wrapping_add(8);
    }
}

/// The sample rate that plays the note `key` and `fine` (1/256 semitones),
/// from the rate of the sample at key 180
fn midi_key_to_freq(rate: u32, key: u32, fine: u32) -> u32 {
    let semitones = 180.0 - f64::from(key) - f64::from(fine) / 256.0;
    (f64::from(rate) / (semitones / 12.0).exp2()) as u32
}

// ---- Copying ----

/// The number of units in the third argument of `CpuSet` and `CpuFastSet`
fn copy_count(control: u32) -> u32 {
    control & 0x001F_FFFF
}

/// How far the source moves per unit: not at all when filling
fn source_step(control: u32, size: u32) -> u32 {
    if control & 0x0100_0000 != 0 {
        0
    } else {
        size
    }
}

fn cpu_set(memory: &mut GbaBus, mut src: u32, mut dst: u32, control: u32) {
    if control & 0x0400_0000 != 0 {
        copy_words(memory, src, dst, copy_count(control), control);
        return;
    }
    let step = source_step(control, 2);
    for _ in 0..copy_count(control) {
        let value = memory.read_halfword(src & !1);
        memory.write_halfword(dst & !1, value);
        src = src.wrapping_add(step);
        dst = dst.wrapping_add(2);
    }
}

fn cpu_fast_set(memory: &mut GbaBus, src: u32, dst: u32, control: u32) {
    // Always whole blocks of eight words
    let count = copy_count(control).next_multiple_of(8);
    copy_words(memory, src, dst, count, control);
}

fn copy_words(memory: &mut GbaBus, mut src: u32, mut dst: u32, count: u32, control: u32) {
    let step = source_step(control, 4);
    let fill = memory.read_word(src & !3);
    for _ in 0..count {
        let value = if step == 0 {
            fill
        } else {
            memory.read_word(src & !3)
        };
        memory.write_word(dst & !3, value);
        src = src.wrapping_add(step);
        dst = dst.wrapping_add(4);
    }
}

// ---- Decompression ----

/// How decompressed data is written. Video memory needs halfwords.
#[derive(Clone, Copy, PartialEq)]
enum Unit {
    Byte,
    Halfword,
}

/// Writes decompressed bytes until the length in the header is reached
struct Output {
    unit: Unit,
    dst: u32,
    remaining: u32,
    /// The first half of a halfword, until the second comes
    low: u8,
}

impl Output {
    fn new(dst: u32, len: u32, unit: Unit) -> Self {
        Self {
            unit,
            dst,
            remaining: len,
            low: 0,
        }
    }

    fn done(&self) -> bool {
        self.remaining == 0
    }

    fn push(&mut self, memory: &mut GbaBus, value: u8) {
        if self.done() {
            return;
        }
        match self.unit {
            Unit::Byte => memory.write_byte(self.dst, value),
            Unit::Halfword if self.dst & 1 == 0 => self.low = value,
            Unit::Halfword => {
                memory.write_halfword(self.dst & !1, u16::from_le_bytes([self.low, value]));
            }
        }
        self.dst = self.dst.wrapping_add(1);
        self.remaining -= 1;
    }

    /// Write out the last byte of an odd length
    fn finish(self, memory: &mut GbaBus) {
        if self.unit == Unit::Halfword && self.dst & 1 != 0 {
            memory.write_halfword(self.dst & !1, u16::from(self.low));
        }
    }
}

/// Reads compressed bytes
struct Input {
    src: u32,
}

impl Input {
    fn next(&mut self, memory: &GbaBus) -> u8 {
        let value = memory.read_byte(self.src);
        self.src = self.src.wrapping_add(1);
        value
    }
}

/// Read the header of compressed data. Returns the length after decompression,
/// and the data after the header.
fn read_header(memory: &GbaBus, src: u32) -> (u32, Input) {
    let src = src & !3;
    let len = memory.read_word(src) >> 8;
    let src = src.wrapping_add(4);
    (len, Input { src })
}

fn lz77_uncomp(memory: &mut GbaBus, src: u32, dst: u32, unit: Unit) {
    let (len, mut input) = read_header(memory, src);
    let mut output = Output::new(dst, len, unit);
    while !output.done() {
        let flags = input.next(memory);
        for block in 0..8 {
            if output.done() {
                break;
            }
            if flags & (0x80 >> block) == 0 {
                let value = input.next(memory);
                output.push(memory, value);
                continue;
            }
            let reference = u16::from_be_bytes([input.next(memory), input.next(memory)]);
            let distance = u32::from(reference & 0x0FFF) + 1;
            for _ in 0..(reference >> 12) + 3 {
                // From memory, also when it lies before the start of the output
                let value = memory.read_byte(output.dst.wrapping_sub(distance));
                output.push(memory, value);
            }
        }
    }
    output.finish(memory);
}

fn rl_uncomp(memory: &mut GbaBus, src: u32, dst: u32, unit: Unit) {
    let (len, mut input) = read_header(memory, src);
    let mut output = Output::new(dst, len, unit);
    while !output.done() {
        let control = input.next(memory);
        if control & 0x80 != 0 {
            let value = input.next(memory);
            for _ in 0..(control & 0x7F) + 3 {
                output.push(memory, value);
            }
        } else {
            for _ in 0..=control {
                let value = input.next(memory);
                output.push(memory, value);
            }
        }
    }
    output.finish(memory);
}

fn diff_8bit_unfilter(memory: &mut GbaBus, src: u32, dst: u32, unit: Unit) {
    let (len, mut input) = read_header(memory, src);
    let mut output = Output::new(dst, len, unit);
    let mut value = 0u8;
    while !output.done() {
        value = value.wrapping_add(input.next(memory));
        output.push(memory, value);
    }
    output.finish(memory);
}

fn diff_16bit_unfilter(memory: &mut GbaBus, src: u32, mut dst: u32) {
    let (len, mut input) = read_header(memory, src);
    let mut value = 0u16;
    for _ in 0..len.div_ceil(2) {
        let difference = u16::from_le_bytes([input.next(memory), input.next(memory)]);
        value = value.wrapping_add(difference);
        memory.write_halfword(dst & !1, value);
        dst = dst.wrapping_add(2);
    }
}

fn bit_unpack(memory: &mut GbaBus, src: u32, mut dst: u32, info: u32) {
    let len = memory.read_halfword(info);
    let from = memory.read_byte(info.wrapping_add(2));
    let to = memory.read_byte(info.wrapping_add(3));
    let setting = memory.read_word(info.wrapping_add(4));
    let (offset, offset_zeros) = (setting & 0x7FFF_FFFF, setting >> 31 != 0);
    if !matches!(from, 1 | 2 | 4 | 8) || !matches!(to, 1 | 2 | 4 | 8 | 16 | 32) {
        log(LogCategory::Stubs, LogLevel::Warn, || {
            format!("BitUnPack from {from} to {to} bits")
        });
        return;
    }

    let mut input = Input { src };
    let mask = 0xFF >> (8 - from);
    let (mut word, mut bits) = (0u32, 0);
    for _ in 0..len {
        let packed = input.next(memory);
        for shift in (0..8).step_by(from.into()) {
            let mut value = u32::from(packed >> shift & mask);
            if value != 0 || offset_zeros {
                value = value.wrapping_add(offset);
            }
            word |= value << bits;
            bits += u32::from(to);
            if bits == 32 {
                memory.write_word(dst & !3, word);
                dst = dst.wrapping_add(4);
                (word, bits) = (0, 0);
            }
        }
    }
}

/// Huffman decompression.
///
/// The tree comes after the header: its size (in halfwords, minus one), then
/// the root node. A node is a byte with the distance to its two children in
/// bits 0-5, and bits 7 and 6 set when the first and second child are data. The
/// compressed bits follow in words, highest bit first: 0 picks the first child.
fn huff_uncomp(memory: &mut GbaBus, src: u32, dst: u32) {
    /// A path is never longer than the number of nodes in the largest tree
    const LONGEST_PATH: u32 = 512;

    let width = u32::from(memory.read_byte(src & !3) & 0x0F);
    let (len, Input { src: tree }) = read_header(memory, src);
    if !matches!(width, 1 | 2 | 4 | 8) {
        log(LogCategory::Stubs, LogLevel::Warn, || {
            format!("HuffUnComp: data of {width} bits at {src:08X}")
        });
        return;
    }
    let root = tree.wrapping_add(1);
    let mut stream = tree.wrapping_add((u32::from(memory.read_byte(tree)) + 1) * 2);
    let (mut buffer, mut buffered) = (0, 0);

    let mut dst = dst;
    for _ in 0..len.div_ceil(4) {
        let mut word = 0;
        for shift in (0..32).step_by(width as usize) {
            let mut position = root;
            let mut steps = 0;
            loop {
                if buffered == 0 {
                    buffer = memory.read_word(stream & !3);
                    stream = stream.wrapping_add(4);
                    buffered = 32;
                }
                let bit = buffer >> 31;
                buffer <<= 1;
                buffered -= 1;

                let node = memory.read_byte(position);
                let children = (position & !1).wrapping_add(u32::from(node & 0x3F) * 2 + 2);
                position = children.wrapping_add(bit);
                if node & (0x80 >> bit) != 0 {
                    break;
                }
                steps += 1;
                if steps > LONGEST_PATH {
                    log(LogCategory::Stubs, LogLevel::Warn, || {
                        format!("HuffUnComp: endless tree at {src:08X}")
                    });
                    return;
                }
            }
            let mask = 0xFF >> (8 - width);
            word |= (u32::from(memory.read_byte(position)) & mask) << shift;
        }
        memory.write_word(dst & !3, word);
        dst = dst.wrapping_add(4);
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const SRC: u32 = 0x0200_0000;
    const DST: u32 = 0x0200_4000;

    fn machine() -> Arm7Tdmi<GbaBus> {
        Arm7Tdmi::new(GbaBus::new())
    }

    fn write(cpu: &mut Arm7Tdmi<GbaBus>, addr: u32, bytes: &[u8]) {
        for (addr, &byte) in (addr..).zip(bytes) {
            cpu.memory.write_byte(addr, byte);
        }
    }

    fn read(cpu: &Arm7Tdmi<GbaBus>, addr: u32, len: u32) -> Vec<u8> {
        (addr..addr + len)
            .map(|addr| cpu.memory.read_byte(addr))
            .collect()
    }

    /// Make call `number` with the arguments. Returns R0, R1 and R3.
    fn swi(cpu: &mut Arm7Tdmi<GbaBus>, number: u32, arguments: &[u32]) -> [u32; 3] {
        cpu.gpr[..arguments.len()].copy_from_slice(arguments);
        assert!(call(cpu, number));
        [cpu.gpr[0], cpu.gpr[1], cpu.gpr[3]]
    }

    #[test]
    fn divides_like_the_bios() {
        let cpu = &mut machine();
        let minus = |n: i32| (-n) as u32;
        assert_eq!(swi(cpu, 0x06, &[minus(7), 2]), [minus(3), minus(1), 3]);
        // DivArm takes them the other way round
        assert_eq!(swi(cpu, 0x07, &[2, minus(7)]), [minus(3), minus(1), 3]);
        let lowest = 0x8000_0000;
        assert_eq!(swi(cpu, 0x06, &[lowest, minus(1)]), [lowest, 0, lowest]);
        assert_eq!(swi(cpu, 0x06, &[1, 0]), [1, 1, 1]);
        assert_eq!(swi(cpu, 0x06, &[minus(1), 0]), [minus(1), minus(1), 1]);
    }

    #[test]
    fn angles_are_close_to_the_true_ones_in_all_directions() {
        assert_eq!(arc_tan(0x4000), 0x2000);
        assert_eq!(arc_tan(-0x4000), -0x2000);
        for (x, y, angle) in [(1, 0, 0), (0, 1, 0x4000), (-1, 0, 0x8000), (0, -1, 0xC000)] {
            assert_eq!(arc_tan2(x, y), angle);
        }
        for n in 0..1000 {
            let angle = f64::from(n) / 1000.0 * std::f64::consts::TAU;
            let (y, x) = angle.sin_cos();
            let found = arc_tan2((x * 16000.0) as i32, (y * 16000.0) as i32);
            let error = found.wrapping_sub((f64::from(n) * 65.536) as u16) as i16;
            assert!(error.abs() < 16, "{n}: {error}");
        }
    }

    #[test]
    fn affine_calls_scale_and_turn_the_right_way() {
        let cpu = &mut machine();
        // Scale 2 and 0.5, an eighth of a turn; the low byte is not used
        for (addr, value) in (SRC..).step_by(2).zip([0x200, 0x80, 0x20FF]) {
            cpu.memory.write_halfword(addr, value);
        }
        swi(cpu, 0x0F, &[SRC, DST, 1, 8]);
        let matrix = [0, 8, 16, 24].map(|n| cpu.memory.read_halfword(DST + n) as i16);
        // cos 45° = sin 45° = 11585 / 16384
        assert_eq!(matrix, [362, -363, 90, 90]);

        // A quarter turn round (16, 32) in the picture, at (120, 80) on screen
        cpu.memory.write_word(SRC, 16 << 8);
        cpu.memory.write_word(SRC + 4, 32 << 8);
        for (addr, value) in (SRC + 8..).step_by(2).zip([120, 80, 0x100, 0x100, 0x4000]) {
            cpu.memory.write_halfword(addr, value);
        }
        swi(cpu, 0x0E, &[SRC, DST, 1]);
        let matrix = [0, 2, 4, 6].map(|n| cpu.memory.read_halfword(DST + n) as i16);
        assert_eq!(matrix, [0, -256, 256, 0]);
        assert_eq!(cpu.memory.read_word(DST + 8), (16 + 80) << 8);
        assert_eq!(cpu.memory.read_word(DST + 12) as i32, (32 - 120) << 8);
    }

    #[test]
    fn fast_copy_works_in_blocks_of_eight_words() {
        let cpu = &mut machine();
        write(cpu, SRC, &[0x11; 80]);
        swi(cpu, 0x0C, &[SRC, DST, 9]);
        assert_eq!(read(cpu, DST, 68), [vec![0x11; 64], vec![0; 4]].concat());
        // CpuSet copies what it is told to
        swi(cpu, 0x0B, &[SRC, DST + 0x100, 3]);
        assert_eq!(
            read(cpu, DST + 0x100, 8),
            [0x11, 0x11, 0x11, 0x11, 0x11, 0x11, 0, 0]
        );
    }

    #[test]
    fn checksum_is_that_of_a_game_boy_advance() {
        assert_eq!(swi(&mut machine(), 0x0D, &[]), [0xBAAE_187F, 1, 0x4000]);
    }

    #[test]
    fn unpacks_bits() {
        let cpu = &mut machine();
        write(cpu, SRC, &[0b1000_0001]);
        // One byte, 1 bit to 4, add 2, but not to zeros
        write(cpu, SRC + 0x10, &[1, 0, 1, 4, 2, 0, 0, 0]);
        swi(cpu, 0x10, &[SRC, DST, SRC + 0x10]);
        assert_eq!(cpu.memory.read_word(DST), 0x3000_0003);
        write(cpu, SRC + 0x17, &[0x80]);
        swi(cpu, 0x10, &[SRC, DST, SRC + 0x10]);
        assert_eq!(cpu.memory.read_word(DST), 0x3222_2223);
    }

    #[test]
    fn unpacks_lz77_to_ram_and_video_memory() {
        // "ABC", then 9 bytes from 3 back, then "D"
        let packed = [0x10, 13, 0, 0, 0x10, b'A', b'B', b'C', 0x60, 0x02, b'D'];
        for (number, dst) in [(0x11, DST), (0x12, 0x0600_0000)] {
            let cpu = &mut machine();
            write(cpu, SRC, &packed);
            swi(cpu, number, &[SRC, dst]);
            assert_eq!(read(cpu, dst, 14), b"ABCABCABCABCD\0");
        }
    }

    #[test]
    fn unpacks_run_lengths_and_differences() {
        let cpu = &mut machine();
        write(cpu, SRC, &[0x30, 7, 0, 0, 0x01, 1, 2, 0x82, 9]);
        swi(cpu, 0x14, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 8), [1, 2, 9, 9, 9, 9, 9, 0]);
        swi(cpu, 0x15, &[SRC, 0x0600_0000]);
        assert_eq!(read(cpu, 0x0600_0000, 8), [1, 2, 9, 9, 9, 9, 9, 0]);

        write(cpu, SRC, &[0x81, 4, 0, 0, 5, 1, 0xFF, 2]);
        swi(cpu, 0x16, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 4), [5, 6, 5, 7]);
        swi(cpu, 0x17, &[SRC, 0x0600_0000]);
        assert_eq!(read(cpu, 0x0600_0000, 4), [5, 6, 5, 7]);
        swi(cpu, 0x18, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 4), [5, 1, 4, 4]);
    }

    #[test]
    fn unpacks_huffman() {
        let cpu = &mut machine();
        // A = 0, B = 10, C = 11: "AABC"
        let tree = [0x03, 0x80, b'A', 0xC0, b'B', b'C', 0, 0];
        write(cpu, SRC, &[0x28, 4, 0, 0]);
        write(cpu, SRC + 4, &tree);
        cpu.memory.write_word(SRC + 12, 0b0010_1100 << 24);
        swi(cpu, 0x13, &[SRC, DST]);
        assert_eq!(read(cpu, DST, 4), b"AABC");
    }

    #[test]
    fn soft_reset_starts_the_cartridge_or_the_work_ram() {
        for (target, entry) in [(0, CARTRIDGE), (1, EWRAM)] {
            let cpu = &mut machine();
            cpu.memory.write_byte(RESET_TARGET, target);
            swi(cpu, 0x00, &[]);
            assert_eq!(cpu.gpr[15], entry);
            assert_eq!(cpu.gpr[13], 0x0300_7F00);
            assert_eq!(cpu.memory.read_byte(RESET_TARGET), 0);
        }
    }

    #[test]
    fn ram_reset_clears_only_what_it_is_asked_to() {
        let cpu = &mut machine();
        write(cpu, SRC, &[1]);
        write(cpu, 0x0300_0000, &[2]);
        write(cpu, BIOS_RAM, &[3]);
        cpu.memory.write_halfword(IO + 0x100, 0x1234);
        cpu.memory.write_halfword(IO + 0x200, 0x0001);
        swi(cpu, 0x01, &[0x02]);
        assert_eq!(read(cpu, SRC, 1), [1]);
        assert_eq!(read(cpu, 0x0300_0000, 1), [0]);
        assert_eq!(read(cpu, BIOS_RAM, 1), [3]);
        assert_eq!(cpu.memory.read_halfword(IO + 0x200), 1);
        swi(cpu, 0x01, &[0x80]);
        assert_eq!(cpu.memory.read_halfword(IO + 0x200), 0);
        assert_eq!(cpu.memory.read_halfword(IO), 0x0080);
    }

    /// Every call, with random memory and arguments that point anywhere
    #[test]
    fn no_arguments_crash_or_hang() {
        let mut state = 0x1234_5678_9ABC_DEF1u64;
        let mut random = move || {
            state ^= state << 13;
            state ^= state >> 7;
            state ^= state << 17;
            (state >> 16) as u32
        };
        let cpu = &mut machine();
        for round in 0..3000 {
            if round % 100 == 0 {
                for addr in (EWRAM..EWRAM + 0x4_0000).step_by(4) {
                    // Short lengths in most headers, to get further in the time
                    let long = random() % 64 == 0;
                    let mask = if long { u32::MAX } else { 0x000F_FFFF };
                    cpu.memory.write_word(addr, random() & mask);
                }
            }
            for register in 0..4 {
                let value = random();
                cpu.gpr[register] = match value >> 29 {
                    0 => value,
                    1 => value & 0xF,
                    2 => 0xFFFF_FFF0 | value,
                    3 => 0x8000_0000,
                    _ => EWRAM | (value & 0x3_FFFF),
                };
            }
            if round % 50 != 0 {
                cpu.gpr[2] &= 0x8500_0FFF;
            }
            call(cpu, random() % 0x30);
        }
    }
}

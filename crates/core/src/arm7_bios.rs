//! The BIOS calls that the Game Boy Advance and the Nintendo DS have in common:
//! arithmetic, copying and decompression, carried out by the emulator.
//!
//! The arithmetic is done with integers as in the BIOS itself, so that results
//! are the same to the last bit. Programs can hand the calls any pointers and
//! lengths: all address arithmetic wraps, and nothing here may panic or loop
//! without end.

use crate::cpu_arm7tdmi::{Arm7Tdmi, MemoryArm7};
use crate::logging::{log, LogCategory, LogLevel};

/// More entries than this in one affine call would overwrite all memory
const MAX_AFFINE_ENTRIES: u32 = 0x1_0000;

/// Carry out the call that has this number on the Game Boy Advance. Returns
/// false for one that is not here, as it depends on the system.
pub fn call<M: MemoryArm7>(cpu: &mut Arm7Tdmi<M>, number: u32) -> bool {
    let [r0, r1, r2, r3] = [cpu.gpr[0], cpu.gpr[1], cpu.gpr[2], cpu.gpr[3]];
    let memory = &mut cpu.memory;
    match number {
        0x06 => div(cpu, r0, r1),
        0x07 => div(cpu, r1, r0),
        0x08 => cpu.gpr[0] = r0.isqrt(),
        0x09 => cpu.gpr[0] = arc_tan(r0 as i32) as u32,
        0x0A => cpu.gpr[0] = u32::from(arc_tan2(r0 as i32, r1 as i32)),
        0x0B => cpu_set(memory, r0, r1, r2),
        0x0C => cpu_fast_set(memory, r0, r1, r2),
        0x0E => bg_affine_set(memory, r0, r1, r2),
        0x0F => obj_affine_set(memory, r0, r1, r2, r3),
        0x10 => bit_unpack(memory, r0, r1, r2),
        0x11 => lz77_uncomp(memory, r0, r1, Unit::Byte),
        0x12 => lz77_uncomp(memory, r0, r1, Unit::Halfword),
        0x13 => huff_uncomp(memory, r0, r1),
        0x14 => rl_uncomp(memory, r0, r1, Unit::Byte),
        0x15 => rl_uncomp(memory, r0, r1, Unit::Halfword),
        0x16 => diff_8bit_unfilter(memory, r0, r1, Unit::Byte),
        0x17 => diff_8bit_unfilter(memory, r0, r1, Unit::Halfword),
        0x18 => diff_16bit_unfilter(memory, r0, r1),
        0x1F => cpu.gpr[0] = midi_key_to_freq(memory.read_word(r0.wrapping_add(4)), r1, r2),
        _ => return false,
    }
    true
}

// ---- Arithmetic ----

fn div<M: MemoryArm7>(cpu: &mut Arm7Tdmi<M>, numerator: u32, denominator: u32) {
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

fn bg_affine_set<M: MemoryArm7>(memory: &mut M, mut src: u32, mut dst: u32, count: u32) {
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

fn obj_affine_set<M: MemoryArm7>(
    memory: &mut M,
    mut src: u32,
    mut dst: u32,
    count: u32,
    stride: u32,
) {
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

fn cpu_set<M: MemoryArm7>(memory: &mut M, mut src: u32, mut dst: u32, control: u32) {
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

fn cpu_fast_set<M: MemoryArm7>(memory: &mut M, src: u32, dst: u32, control: u32) {
    // Always whole blocks of eight words
    let count = copy_count(control).next_multiple_of(8);
    copy_words(memory, src, dst, count, control);
}

fn copy_words<M: MemoryArm7>(memory: &mut M, mut src: u32, mut dst: u32, count: u32, control: u32) {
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

    fn push<M: MemoryArm7>(&mut self, memory: &mut M, value: u8) {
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
    fn finish<M: MemoryArm7>(self, memory: &mut M) {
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
    fn next<M: MemoryArm7>(&mut self, memory: &M) -> u8 {
        let value = memory.read_byte(self.src);
        self.src = self.src.wrapping_add(1);
        value
    }
}

/// Read the header of compressed data. Returns the length after decompression,
/// and the data after the header.
fn read_header<M: MemoryArm7>(memory: &M, src: u32) -> (u32, Input) {
    let src = src & !3;
    let len = memory.read_word(src) >> 8;
    let src = src.wrapping_add(4);
    (len, Input { src })
}

fn lz77_uncomp<M: MemoryArm7>(memory: &mut M, src: u32, dst: u32, unit: Unit) {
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

fn rl_uncomp<M: MemoryArm7>(memory: &mut M, src: u32, dst: u32, unit: Unit) {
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

fn diff_8bit_unfilter<M: MemoryArm7>(memory: &mut M, src: u32, dst: u32, unit: Unit) {
    let (len, mut input) = read_header(memory, src);
    let mut output = Output::new(dst, len, unit);
    let mut value = 0u8;
    while !output.done() {
        value = value.wrapping_add(input.next(memory));
        output.push(memory, value);
    }
    output.finish(memory);
}

fn diff_16bit_unfilter<M: MemoryArm7>(memory: &mut M, src: u32, mut dst: u32) {
    let (len, mut input) = read_header(memory, src);
    let mut value = 0u16;
    for _ in 0..len.div_ceil(2) {
        let difference = u16::from_le_bytes([input.next(memory), input.next(memory)]);
        value = value.wrapping_add(difference);
        memory.write_halfword(dst & !1, value);
        dst = dst.wrapping_add(2);
    }
}

fn bit_unpack<M: MemoryArm7>(memory: &mut M, src: u32, mut dst: u32, info: u32) {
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
fn huff_uncomp<M: MemoryArm7>(memory: &mut M, src: u32, dst: u32) {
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
}

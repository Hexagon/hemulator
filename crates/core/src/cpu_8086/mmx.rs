//! MMX arithmetic on 64-bit packed integers.
//!
//! Reference: Intel Architecture MMX Technology Programmer's Reference Manual
//! (1996), chapter 5.

fn bytes(v: u64) -> [u8; 8] {
    v.to_le_bytes()
}

fn words(v: u64) -> [u16; 4] {
    std::array::from_fn(|i| (v >> (16 * i)) as u16)
}

fn dwords(v: u64) -> [u32; 2] {
    [v as u32, (v >> 32) as u32]
}

fn from_words(w: [u16; 4]) -> u64 {
    w.iter().rev().fold(0, |v, &w| v << 16 | w as u64)
}

fn from_dwords(d: [u32; 2]) -> u64 {
    d[0] as u64 | (d[1] as u64) << 32
}

fn map_bytes(a: u64, b: u64, f: impl Fn(u8, u8) -> u8) -> u64 {
    let (a, b) = (bytes(a), bytes(b));
    u64::from_le_bytes(std::array::from_fn(|i| f(a[i], b[i])))
}

fn map_words(a: u64, b: u64, f: impl Fn(u16, u16) -> u16) -> u64 {
    let (a, b) = (words(a), words(b));
    from_words(std::array::from_fn(|i| f(a[i], b[i])))
}

fn map_dwords(a: u64, b: u64, f: impl Fn(u32, u32) -> u32) -> u64 {
    let (a, b) = (dwords(a), dwords(b));
    from_dwords([f(a[0], b[0]), f(a[1], b[1])])
}

/// All ones for true
fn mask<T: Default + std::ops::Not<Output = T>>(set: bool) -> T {
    if set {
        !T::default()
    } else {
        T::default()
    }
}

/// The result of the instruction 0Fh `op` with destination `a` and source `b`
/// (or a shift count)
#[inline(always)]
pub(super) fn operate(op: u8, a: u64, b: u64) -> u64 {
    // Counts beyond the width give 0, or copies of the sign
    let count = b.min(64) as u32;
    match op {
        // PUNPCKLBW, PUNPCKLWD, PUNPCKLDQ
        0x60 => interleave_bytes(a as u32, b as u32),
        0x61 => interleave_words(a as u32, b as u32),
        0x62 => from_dwords([a as u32, b as u32]),
        // PACKSSWB
        0x63 => pack_words(a, b, |w| {
            (w as i16).clamp(i8::MIN as i16, i8::MAX as i16) as u8
        }),
        // PCMPGTB, PCMPGTW, PCMPGTD
        0x64 => map_bytes(a, b, |a, b| mask(a as i8 > b as i8)),
        0x65 => map_words(a, b, |a, b| mask(a as i16 > b as i16)),
        0x66 => map_dwords(a, b, |a, b| mask(a as i32 > b as i32)),
        // PACKUSWB
        0x67 => pack_words(a, b, |w| (w as i16).clamp(0, 255) as u8),
        // PUNPCKHBW, PUNPCKHWD, PUNPCKHDQ
        0x68 => interleave_bytes((a >> 32) as u32, (b >> 32) as u32),
        0x69 => interleave_words((a >> 32) as u32, (b >> 32) as u32),
        0x6A => from_dwords([(a >> 32) as u32, (b >> 32) as u32]),
        // PACKSSDW
        0x6B => {
            let f = |d: u32| (d as i32).clamp(i16::MIN as i32, i16::MAX as i32) as u16;
            let (a, b) = (dwords(a), dwords(b));
            from_words([f(a[0]), f(a[1]), f(b[0]), f(b[1])])
        }
        // PCMPEQB, PCMPEQW, PCMPEQD
        0x74 => map_bytes(a, b, |a, b| mask(a == b)),
        0x75 => map_words(a, b, |a, b| mask(a == b)),
        0x76 => map_dwords(a, b, |a, b| mask(a == b)),
        // PSRLW, PSRLD, PSRLQ
        0xD1 => map_words(a, 0, |a, _| a.checked_shr(count).unwrap_or(0)),
        0xD2 => map_dwords(a, 0, |a, _| a.checked_shr(count).unwrap_or(0)),
        0xD3 => a.checked_shr(count).unwrap_or(0),
        // PSRAW, PSRAD
        0xE1 => map_words(a, 0, |a, _| (a as i16 >> count.min(15)) as u16),
        0xE2 => map_dwords(a, 0, |a, _| (a as i32 >> count.min(31)) as u32),
        // PSLLW, PSLLD, PSLLQ
        0xF1 => map_words(a, 0, |a, _| a.checked_shl(count).unwrap_or(0)),
        0xF2 => map_dwords(a, 0, |a, _| a.checked_shl(count).unwrap_or(0)),
        0xF3 => a.checked_shl(count).unwrap_or(0),
        // PMULLW, PMULHW
        0xD5 => map_words(a, b, u16::wrapping_mul),
        0xE5 => map_words(a, b, |a, b| {
            ((a as i16 as i32 * b as i16 as i32) >> 16) as u16
        }),
        // PMADDWD
        0xF5 => {
            let (a, b) = (words(a), words(b));
            let f = |i: usize| a[i] as i16 as i32 * b[i] as i16 as i32;
            from_dwords([
                f(0).wrapping_add(f(1)) as u32,
                f(2).wrapping_add(f(3)) as u32,
            ])
        }
        // PSUBUSB, PSUBUSW, PSUBSB, PSUBSW
        0xD8 => map_bytes(a, b, u8::saturating_sub),
        0xD9 => map_words(a, b, u16::saturating_sub),
        0xE8 => map_bytes(a, b, |a, b| (a as i8).saturating_sub(b as i8) as u8),
        0xE9 => map_words(a, b, |a, b| (a as i16).saturating_sub(b as i16) as u16),
        // PADDUSB, PADDUSW, PADDSB, PADDSW
        0xDC => map_bytes(a, b, u8::saturating_add),
        0xDD => map_words(a, b, u16::saturating_add),
        0xEC => map_bytes(a, b, |a, b| (a as i8).saturating_add(b as i8) as u8),
        0xED => map_words(a, b, |a, b| (a as i16).saturating_add(b as i16) as u16),
        // PSUBB, PSUBW, PSUBD, PADDB, PADDW, PADDD
        0xF8 => map_bytes(a, b, u8::wrapping_sub),
        0xF9 => map_words(a, b, u16::wrapping_sub),
        0xFA => map_dwords(a, b, u32::wrapping_sub),
        0xFC => map_bytes(a, b, u8::wrapping_add),
        0xFD => map_words(a, b, u16::wrapping_add),
        0xFE => map_dwords(a, b, u32::wrapping_add),
        // Those of the Pentium III: PMINUB, PMAXUB, PMINSW, PMAXSW
        0xDA => map_bytes(a, b, u8::min),
        0xDE => map_bytes(a, b, u8::max),
        0xEA => map_words(a, b, |a, b| (a as i16).min(b as i16) as u16),
        0xEE => map_words(a, b, |a, b| (a as i16).max(b as i16) as u16),
        // PAVGB, PAVGW
        0xE0 => map_bytes(a, b, |a, b| (a as u16 + b as u16).div_ceil(2) as u8),
        0xE3 => map_words(a, b, |a, b| (a as u32 + b as u32).div_ceil(2) as u16),
        // PMULHUW
        0xE4 => map_words(a, b, |a, b| ((a as u32 * b as u32) >> 16) as u16),
        // PSADBW
        0xF6 => {
            let (a, b) = (bytes(a), bytes(b));
            (0..8).map(|i| a[i].abs_diff(b[i]) as u64).sum()
        }
        // PAND, PANDN, POR, PXOR
        0xDB => a & b,
        0xDF => !a & b,
        0xEB => a | b,
        0xEF => a ^ b,
        _ => unreachable!("not an MMX operation"),
    }
}

/// Whether [`operate`] has the instruction only from the Pentium III on
pub(super) fn is_new_operation(op: u8) -> bool {
    matches!(op, 0xDA | 0xDE | 0xE0 | 0xE3 | 0xE4 | 0xEA | 0xEE | 0xF6)
}

/// PSHUFW: two bits of `order` for each word
pub(super) fn shuffle_words(v: u64, order: u8) -> u64 {
    let v = words(v);
    from_words(std::array::from_fn(|i| v[(order >> (2 * i) & 3) as usize]))
}

/// PMOVMSKB: the highest bit of every byte
pub(super) fn signs(v: u64) -> u32 {
    (0..8).fold(0, |mask, i| mask | ((v >> (8 * i + 7) & 1) as u32) << i)
}

fn interleave_bytes(a: u32, b: u32) -> u64 {
    let (a, b) = (a.to_le_bytes(), b.to_le_bytes());
    u64::from_le_bytes(std::array::from_fn(|i| {
        if i % 2 == 0 {
            a[i / 2]
        } else {
            b[i / 2]
        }
    }))
}

fn interleave_words(a: u32, b: u32) -> u64 {
    from_words([a as u16, b as u16, (a >> 16) as u16, (b >> 16) as u16])
}

fn pack_words(a: u64, b: u64, f: impl Fn(u16) -> u8) -> u64 {
    let (a, b) = (words(a), words(b));
    u64::from_le_bytes(std::array::from_fn(|i| {
        f(if i < 4 { a[i] } else { b[i - 4] })
    }))
}

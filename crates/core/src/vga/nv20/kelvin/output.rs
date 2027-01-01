//! What becomes of a pixel at the end: tests, blending and writing

use super::{color, four, limit, Registers};

/// Comparisons of OpenGL, by the lowest bits of their numbers
pub(super) fn compare<T: PartialOrd>(function: u32, a: T, b: T) -> bool {
    match function & 7 {
        0 => false,
        1 => a < b,
        2 => a == b,
        3 => a <= b,
        4 => a > b,
        5 => a != b,
        6 => a >= b,
        _ => true,
    }
}

/// Layout of the pixels
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum ColorFormat {
    R5G6B5,
    X8R8G8B8,
    A8R8G8B8,
    B8,
    /// As X8R8G8B8 and X1R5G5B5, with zeros instead of ones in the bits without a use
    Z8R8G8B8,
    Z1R5G5B5,
    X1R5G5B5,
}

impl ColorFormat {
    pub(super) fn new(v: u32) -> Option<Self> {
        Some(match v & 0xF {
            1 => Self::Z1R5G5B5,
            2 => Self::X1R5G5B5,
            3 => Self::R5G6B5,
            4 => Self::Z8R8G8B8,
            5 => Self::X8R8G8B8,
            8 => Self::A8R8G8B8,
            9 => Self::B8,
            _ => return None,
        })
    }

    pub(super) fn size(self) -> usize {
        match self {
            Self::B8 => 1,
            Self::R5G6B5 | Self::Z1R5G5B5 | Self::X1R5G5B5 => 2,
            _ => 4,
        }
    }

    /// Bits of a pixel that are written, from those of blue, green, red and alpha
    pub(super) fn mask(self, parts: [bool; 4]) -> u32 {
        let all = match self {
            Self::B8 => [0xFF, 0, 0, 0],
            Self::R5G6B5 => [0x1F, 0x7E0, 0xF800, 0],
            Self::Z1R5G5B5 | Self::X1R5G5B5 => [0x1F, 0x3E0, 0x7C00, 0x8000],
            _ => [0xFF, 0xFF00, 0xFF_0000, 0xFF00_0000],
        };
        let parts = all.into_iter().zip(parts);
        parts
            .map(|(bits, is_on)| if is_on { bits } else { 0 })
            .sum()
    }

    fn decode(self, v: u32) -> [f32; 4] {
        match self {
            Self::A8R8G8B8 => color(v),
            Self::X8R8G8B8 | Self::Z8R8G8B8 => color(v | 0xFF00_0000),
            Self::B8 => [0.0, 0.0, (v & 0xFF) as f32 / 255.0, 1.0],
            Self::R5G6B5 => [
                (v >> 11) as f32 / 31.0,
                (v >> 5 & 0x3F) as f32 / 63.0,
                (v & 0x1F) as f32 / 31.0,
                1.0,
            ],
            Self::Z1R5G5B5 | Self::X1R5G5B5 => [
                (v >> 10 & 0x1F) as f32 / 31.0,
                (v >> 5 & 0x1F) as f32 / 31.0,
                (v & 0x1F) as f32 / 31.0,
                1.0,
            ],
        }
    }

    /// `threshold` is what the rest of a number needs for the next step.
    fn encode(self, color: [f32; 4], threshold: f32) -> u32 {
        let part = |i: usize, most: u32, threshold: f32| {
            ((color[i] * most as f32 + threshold) as u32).min(most)
        };
        let mut bytes = [0; 4];
        for (i, v) in bytes.iter_mut().enumerate() {
            *v = part(i, 255, 0.5);
        }
        let [r, g, b, a] = bytes;
        match self {
            Self::A8R8G8B8 => a << 24 | r << 16 | g << 8 | b,
            Self::X8R8G8B8 => 0xFF << 24 | r << 16 | g << 8 | b,
            Self::Z8R8G8B8 => r << 16 | g << 8 | b,
            Self::B8 => b,
            Self::R5G6B5 => {
                part(0, 31, threshold) << 11 | part(1, 63, threshold) << 5 | part(2, 31, threshold)
            }
            Self::Z1R5G5B5 | Self::X1R5G5B5 => {
                let unused = ((self == Self::X1R5G5B5) as u32) << 15;
                let [r, g, b] = [0, 1, 2].map(|i| part(i, 31, threshold));
                unused | r << 10 | g << 5 | b
            }
        }
    }
}

/// Read a pixel with 1, 2 or 4 bytes
pub(super) fn load(bytes: &[u8]) -> u32 {
    match *bytes {
        [a] => a as u32,
        [a, b] => u16::from_le_bytes([a, b]) as u32,
        [a, b, c, d] => u32::from_le_bytes([a, b, c, d]),
        _ => 0,
    }
}

pub(super) fn store(bytes: &mut [u8], v: u32) {
    let size = bytes.len().min(4);
    bytes[..size].copy_from_slice(&v.to_le_bytes()[..size]);
}

#[derive(Debug, Clone, Copy)]
struct Stencil {
    write_mask: u32,
    function: u32,
    reference: u32,
    mask: u32,
    /// If this test fails, if that of the depth does, and if both pass
    operations: [u32; 3],
}

impl Stencil {
    fn operate(&self, which: usize, old: u32) -> u32 {
        let new = match self.operations[which] {
            0 => 0,
            0x150A => !old,
            0x1E01 => self.reference,
            0x1E02 => (old + 1).min(0xFF),
            0x1E03 => old.saturating_sub(1),
            0x8507 => old + 1,
            0x8508 => old.wrapping_sub(1),
            _ => old,
        };
        old & !self.write_mask | new & self.write_mask & 0xFF
    }
}

#[derive(Debug, Clone, Copy)]
struct Blend {
    source: u32,
    destination: u32,
    constant: [f32; 4],
    equation: u32,
}

impl Blend {
    fn factor(&self, factor: u32, source: &[f32; 4], old: &[f32; 4], part: usize) -> f32 {
        match factor {
            0 => 0.0,
            0x300 => source[part],
            0x301 => 1.0 - source[part],
            0x302 => source[3],
            0x303 => 1.0 - source[3],
            0x304 => old[3],
            0x305 => 1.0 - old[3],
            0x306 => old[part],
            0x307 => 1.0 - old[part],
            0x308 if part < 3 => source[3].min(1.0 - old[3]),
            0x8001 => self.constant[part],
            0x8002 => 1.0 - self.constant[part],
            0x8003 => self.constant[3],
            0x8004 => 1.0 - self.constant[3],
            _ => 1.0,
        }
    }

    fn apply(&self, source: [f32; 4], old: [f32; 4]) -> [f32; 4] {
        four(|i| {
            let (a, b) = (source[i], old[i]);
            let new = a * self.factor(self.source, &source, &old, i);
            let kept = b * self.factor(self.destination, &source, &old, i);
            let v = match self.equation {
                0x8007 => a.min(b),
                0x8008 => a.max(b),
                0x800A => new - kept,
                0x800B => kept - new,
                _ => new + kept,
            };
            limit(v, 0.0, 1.0)
        })
    }
}

fn logic(operation: u32, source: u32, old: u32) -> u32 {
    match operation & 0xF {
        0 => 0,
        1 => source & old,
        2 => source & !old,
        3 => source,
        4 => !source & old,
        5 => old,
        6 => source ^ old,
        7 => source | old,
        8 => !(source | old),
        9 => !(source ^ old),
        0xA => !old,
        0xB => source | !old,
        0xC => !source,
        0xD => !source | old,
        0xE => !(source & old),
        _ => u32::MAX,
    }
}

/// Parts of a step for the pixels of a square, in sixteenths
const DITHER: [[u8; 4]; 4] = [[0, 8, 2, 10], [12, 4, 14, 6], [3, 11, 1, 9], [15, 7, 13, 5]];

#[derive(Debug, Clone)]
pub(super) struct Output {
    pub(super) format: ColorFormat,
    /// The depth has 16 bits, not 24 and a stencil.
    pub(super) is_short: bool,
    alpha: Option<(u32, u32)>,
    /// Function, and whether the depth is written
    depth: Option<(u32, bool)>,
    stencil: Option<Stencil>,
    blend: Option<Blend>,
    logic: Option<u32>,
    dither: bool,
    mask: u32,
    /// The mask has all bits.
    is_whole: bool,
}

impl Output {
    /// None if the format is not known
    pub(super) fn new(r: &Registers) -> Option<Self> {
        let format = ColorFormat::new(r.get(0x208))?;
        let is_short = r.get(0x208) >> 4 & 3 == 1;
        let mask = format.mask([0, 8, 16, 24].map(|shift| r.get(0x358) >> shift & 1 != 0));
        Some(Self {
            format,
            is_short,
            alpha: r.on(0x300).then(|| (r.get(0x33C), r.get(0x340) & 0xFF)),
            depth: r.on(0x30C).then(|| (r.get(0x354), r.on(0x35C))),
            stencil: (r.on(0x32C) && !is_short).then(|| Stencil {
                write_mask: r.get(0x360) & 0xFF,
                function: r.get(0x364),
                reference: r.get(0x368) & 0xFF,
                mask: r.get(0x36C) & 0xFF,
                operations: [0x370, 0x374, 0x378].map(|method| r.get(method)),
            }),
            blend: r.on(0x304).then(|| Blend {
                source: r.get(0x344),
                destination: r.get(0x348),
                constant: color(r.get(0x34C)),
                equation: r.get(0x350),
            }),
            logic: r.on(0x17BC).then(|| r.get(0x17C0)),
            dither: r.on(0x310) && format.size() == 2,
            mask,
            is_whole: mask | !format.mask([true; 4]) == u32::MAX,
        })
    }

    /// The first words of a state for the card, as `gpu.wgsl` reads it, with whether there is
    /// a stipple and a fog
    #[cfg(feature = "gpu")]
    pub(super) fn encode(&self, is_early: bool, [has_stipple, has_fog]: [bool; 2]) -> Vec<u32> {
        let (alpha, depth) = (
            self.alpha.unwrap_or_default(),
            self.depth.unwrap_or_default(),
        );
        let flags = [
            self.is_short,
            self.depth.is_some(),
            depth.1,
            self.stencil.is_some(),
            self.blend.is_some(),
            self.logic.is_some(),
            self.dither,
            self.alpha.is_some(),
            is_early,
            has_stipple,
            has_fog,
            self.uses_color(),
            self.uses_depth(),
        ];
        let flags = (0..).zip(flags).map(|(bit, flag)| (flag as u32) << bit);
        let mut words = vec![
            flags.sum(),
            self.format as u32,
            alpha.0 & 7,
            alpha.1,
            depth.0 & 7,
        ];
        words.extend(self.stencil.as_ref().map_or([0; 7], |s| {
            let [a, b, c] = s.operations;
            [s.function & 7, s.reference, s.mask, s.write_mask, a, b, c]
        }));
        words.extend(self.blend.as_ref().map_or([0; 7], |b| {
            let [red, green, blue, alpha] = b.constant.map(f32::to_bits);
            [b.source, b.destination, b.equation, red, green, blue, alpha]
        }));
        words.extend([self.logic.unwrap_or_default(), self.mask]);
        words
    }

    pub(super) fn uses_depth(&self) -> bool {
        self.depth.is_some() || self.stencil.is_some()
    }

    pub(super) fn uses_color(&self) -> bool {
        self.mask != 0
    }

    pub(super) fn has_alpha_test(&self) -> bool {
        self.alpha.is_some()
    }

    pub(super) fn deepest(&self) -> u32 {
        if self.is_short {
            0xFFFF
        } else {
            0xFF_FFFF
        }
    }

    pub(super) fn alpha_passes(&self, alpha: f32) -> bool {
        self.alpha.is_none_or(|(function, reference)| {
            compare(function, (alpha * 255.0 + 0.5) as u32, reference)
        })
    }

    /// Test the depth and the stencil, and write them
    pub(super) fn depth_passes(&self, bytes: &mut [u8], depth: u32) -> bool {
        let old = load(bytes);
        let (old_depth, old_stencil) = if self.is_short {
            (old, 0)
        } else {
            (old >> 8, old & 0xFF)
        };
        let mut stencil = old_stencil;
        let mut new_depth = old_depth;
        let mut passes = true;
        if let Some(s) = &self.stencil {
            if !compare(s.function, s.reference & s.mask, old_stencil & s.mask) {
                stencil = s.operate(0, old_stencil);
                passes = false;
            }
        }
        if passes {
            if let Some((function, is_written)) = self.depth {
                passes = compare(function, depth, old_depth);
                if passes && is_written {
                    new_depth = depth;
                }
            }
            if let Some(s) = &self.stencil {
                stencil = s.operate(1 + passes as usize, old_stencil);
            }
        }
        let new = if self.is_short {
            new_depth
        } else {
            new_depth << 8 | stencil
        };
        if new != old {
            store(bytes, new);
        }
        passes
    }

    pub(super) fn write(&self, bytes: &mut [u8], color: [f32; 4], x: usize, y: usize) {
        let mut color = color;
        let old = if self.is_whole && self.blend.is_none() && self.logic.is_none() {
            0
        } else {
            load(bytes)
        };
        if let Some(blend) = self.blend.as_ref().filter(|_| self.logic.is_none()) {
            color = blend.apply(color, self.format.decode(old));
        }
        let threshold = if self.dither {
            (DITHER[y & 3][x & 3] as f32 + 0.5) / 16.0
        } else {
            0.5
        };
        let mut v = self.format.encode(color, threshold);
        if let Some(operation) = self.logic {
            v = logic(operation, v, old);
        }
        store(
            bytes,
            if self.is_whole {
                v
            } else {
                old & !self.mask | v & self.mask
            },
        );
    }
}

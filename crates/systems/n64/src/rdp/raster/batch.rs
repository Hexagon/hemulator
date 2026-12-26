//! Drawing eight pixels at a time.
//!
//! This gives the same results as the functions of the same names in
//! [`super`], bit for bit, for the kinds of drawing that games mostly do
//! ([`Batch::new`] turns down the others). Every step is done for eight
//! pixels at once, without branches that depend on a pixel: masks say which
//! of them count.
//!
//! A batch starts at a multiple of eight, so it never leaves the line: the
//! neighbouring lines may be another thread's.
//!
//! Everything that calculates with lanes has to end up in one function, the
//! only one that may use the processor's instructions for them. So all of it
//! is `#[inline(always)]`, which closures cannot be.

use super::super::lanes::{self, Lanes};
use super::texture::{FMT_CI, FMT_IA, FMT_RGBA, FMT_YUV};
use super::texture::{TILE_CLAMP_S, TILE_CLAMP_T, TILE_MIRROR_S, TILE_MIRROR_T};
use super::*;
use std::ops::Range;

#[cfg(test)]
thread_local! {
    /// Primitives drawn here.
    pub(super) static TAKEN: std::cell::Cell<u32> = const { std::cell::Cell::new(0) };
}

/// The perspective table as pairs: slope in the low half, base in the high.
const PERSPECTIVE_PAIRS: [i32; 64] = {
    let mut pairs = [0; 64];
    let mut n = 0;
    while n < 64 {
        let (base, slope) = PERSPECTIVE_TABLE[n];
        pairs[n] = (base << 16) | (slope & 0xFFFF);
        n += 1;
    }
    pairs
};

/// How a texture is stored in TMEM.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Texels {
    /// Four bits that are all four components, or (with the palette number
    /// above them) an index.
    I4,
    Ci4,
    Ia4,
    I8,
    Ia8,
    Rgba16,
    Ia16,
    /// Two bytes, for red and green and again for blue and alpha.
    Pairs,
    Rgba32,
    /// Colours from the palette, with IA16 or RGBA16 entries.
    Palette4 {
        ia: bool,
    },
    Palette8 {
        ia: bool,
    },
}

impl Texels {
    fn of(tile: &TileInfo, flags: u32) -> Option<Self> {
        if tile.fmt == FMT_YUV {
            return None;
        }
        if flags & RAST_TLUT != 0 {
            let ia = flags & RAST_TLUT_TYPE != 0;
            return match tile.size {
                0 => Some(Self::Palette4 { ia }),
                1 => Some(Self::Palette8 { ia }),
                _ => None,
            };
        }
        Some(match (tile.fmt, tile.size) {
            (FMT_CI, 0) => Self::Ci4,
            (FMT_IA, 0) => Self::Ia4,
            (_, 0) => Self::I4,
            (FMT_IA, 1) => Self::Ia8,
            (_, 1) => Self::I8,
            (FMT_RGBA, 2) => Self::Rgba16,
            (FMT_IA, 2) => Self::Ia16,
            (FMT_RGBA, _) => Self::Rgba32,
            _ => Self::Pairs,
        })
    }

    fn uses_palette(self) -> bool {
        matches!(self, Self::Palette4 { .. } | Self::Palette8 { .. })
    }
}

/// Numbers that describe a tile, in the order of [`Tiles::tile`].
const TILE_FIELDS: usize = 19;

fn tile_fields(tile: &TileInfo) -> [i32; TILE_FIELDS] {
    let axis = |lo: u32, hi: u32, shift: u8, mask: u8, clamp: bool, mirror: bool| {
        let (lo, hi, shift) = (lo as i32, hi as i32, i32::from(shift));
        [
            // Shift left, then right
            if shift < 11 { 0 } else { 32 - shift },
            if shift < 11 { shift } else { 16 },
            lo << 3,
            // Above this limit comes the last texel; below the floor the first
            if clamp { hi - 1 } else { i32::MAX },
            (((hi >> 2) - (lo >> 2)) & 0x3FF) << 5,
            if clamp { 0 } else { i32::MIN },
            if mask != 0 && mirror { 1 << mask } else { 0 },
            if mask != 0 { (1 << mask) - 1 } else { -1 },
        ]
    };
    let flag = |bit: u8| tile.flags & bit != 0;
    let (clamp_s, mirror_s) = (flag(TILE_CLAMP_S), flag(TILE_MIRROR_S));
    let (clamp_t, mirror_t) = (flag(TILE_CLAMP_T), flag(TILE_MIRROR_T));
    let s = axis(
        tile.slo,
        tile.shi,
        tile.shift_s,
        tile.mask_s,
        clamp_s,
        mirror_s,
    );
    let t = axis(
        tile.tlo,
        tile.thi,
        tile.shift_t,
        tile.mask_t,
        clamp_t,
        mirror_t,
    );
    let mut fields = [0; TILE_FIELDS];
    fields[..8].copy_from_slice(&s);
    fields[8..16].copy_from_slice(&t);
    fields[16..].copy_from_slice(&[
        tile.offset as i32,
        tile.stride as i32,
        i32::from(tile.palette) << 4,
    ]);
    fields
}

/// The tiles that the pixels of a primitive use.
enum Tiles {
    /// The same one for all of them,
    One([i32; TILE_FIELDS]),
    /// or any of the eight, by its number: field by field.
    Any(Box<[[i32; 8]; TILE_FIELDS]>),
}

/// One texture coordinate of a tile.
#[derive(Clone, Copy)]
struct Axis<V> {
    left: V,
    right: V,
    low: V,
    limit: V,
    last: V,
    floor: V,
    mirror: V,
    wrap: V,
}

impl<V: Lanes> Axis<V> {
    /// `clamp_and_shift_coord`.
    #[inline(always)]
    fn place(&self, coordinate: V) -> V {
        let c = coordinate.clamp(-0x8000, 0x7FFF);
        let c = c.shl_by(self.left).sra_by(self.right);
        let beyond = c.sra::<3>().gt(self.limit);
        beyond.select(self.last, c.sub(self.low).max(self.floor))
    }

    /// `texel_mask_s` and `texel_mask_t`.
    #[inline(always)]
    fn wrapped(&self, c: V) -> V {
        let turned = c.and(self.mirror).sub(V::splat(1)).max(V::zero());
        c.xor(turned).and(self.wrap)
    }
}

#[derive(Clone, Copy)]
struct Tile<V> {
    s: Axis<V>,
    t: Axis<V>,
    offset: V,
    stride: V,
    palette: V,
}

impl Tiles {
    #[inline(always)]
    fn field<V: Lanes>(&self, n: usize, number: V) -> V {
        match self {
            Self::One(fields) => V::splat(fields[n]),
            Self::Any(fields) => V::choose(&fields[n], number),
        }
    }

    #[inline(always)]
    fn axis<V: Lanes>(&self, n: usize, number: V) -> Axis<V> {
        Axis {
            left: self.field(n, number),
            right: self.field(n + 1, number),
            low: self.field(n + 2, number),
            limit: self.field(n + 3, number),
            last: self.field(n + 4, number),
            floor: self.field(n + 5, number),
            mirror: self.field(n + 6, number),
            wrap: self.field(n + 7, number),
        }
    }

    #[inline(always)]
    fn tile<V: Lanes>(&self, number: V) -> Tile<V> {
        Tile {
            s: self.axis(0, number),
            t: self.axis(8, number),
            offset: self.field(16, number),
            stride: self.field(17, number),
            palette: self.field(18, number),
        }
    }
}

/// Eight colours: red and green, blue and alpha in 16 bits each.
#[derive(Clone, Copy)]
struct Color<V> {
    rg: V,
    ba: V,
}

impl<V: Lanes> Color<V> {
    #[inline(always)]
    fn splat(c: [i32; 4]) -> Self {
        Self {
            rg: V::splat((c[0] & 0xFFFF) | (c[1] << 16)),
            ba: V::splat((c[2] & 0xFFFF) | (c[3] << 16)),
        }
    }

    /// The low half of `v` for all components.
    #[inline(always)]
    fn gray(v: V) -> Self {
        let both = v.both_low16();
        Self { rg: both, ba: both }
    }

    /// Alpha for all components.
    #[inline(always)]
    fn alphas(self) -> Self {
        let both = self.ba.both_high16();
        Self { rg: both, ba: both }
    }

    #[inline(always)]
    fn alpha(self) -> V {
        self.ba.sra::<16>()
    }

    #[inline(always)]
    fn with_alpha(self, alpha: V) -> Self {
        Self {
            rg: self.rg,
            ba: self.ba.with_high16(alpha.shl::<16>()),
        }
    }

    #[inline(always)]
    fn times(self, weight: V) -> Self {
        let weight = weight.both_low16();
        Self {
            rg: self.rg.mul16(weight),
            ba: self.ba.mul16(weight),
        }
    }

    /// The sum of two weighted colours, divided by 32.
    #[inline(always)]
    fn sum32(self, o: Self) -> Self {
        let byte = V::splat(0xFF_00FF);
        Self {
            rg: self.rg.add16(o.rg).srl16::<5>().and(byte),
            ba: self.ba.add16(o.ba).srl16::<5>().and(byte),
        }
    }

    #[inline(always)]
    fn select(mask: V, a: Self, b: Self) -> Self {
        Self {
            rg: mask.select(a.rg, b.rg),
            ba: mask.select(a.ba, b.ba),
        }
    }
}

/// Colour components of five bits as eight.
#[inline(always)]
fn widen<V: Lanes>(five: V) -> V {
    five.shl16::<3>().or(five.srl16::<2>())
}

/// `convert_rgba16`; other bits of the lanes than the lowest 16 do not matter.
#[inline(always)]
fn rgba16<V: Lanes>(word: V) -> Color<V> {
    let red_green = word.srl::<11>().with_high16(word.shl::<10>());
    let blue = word.srl::<1>().and(V::splat(0x1F));
    let alpha = V::zero().sub(word.and(V::splat(1)));
    Color {
        rg: widen(red_green.and(V::splat(0x1F_001F))),
        ba: widen(blue).or(alpha.and(V::splat(0xFF_0000))),
    }
}

/// `convert_ia16`, for words without other bits.
#[inline(always)]
fn ia16<V: Lanes>(word: V) -> Color<V> {
    let intensity = word.srl::<8>();
    Color {
        rg: intensity.both_low16(),
        ba: intensity.with_high16(word.shl::<16>().and(V::splat(0xFF_0000))),
    }
}

/// The high and the low byte of 16 bits as the two halves of a lane.
#[inline(always)]
fn two_bytes<V: Lanes>(v: V) -> V {
    let halves = v.srl::<8>().with_high16(v.shl::<16>());
    halves.and(V::splat(0xFF_00FF))
}

/// Column and line of a texel.
#[derive(Clone, Copy)]
struct Place<V> {
    column: V,
    /// Byte address of the line.
    line: V,
    /// Odd lines have the halves of each 64-bit word swapped.
    swap: V,
}

impl<V: Lanes> Place<V> {
    #[inline(always)]
    fn new(tile: &Tile<V>, s: V, t: V) -> Self {
        Self {
            column: s,
            line: tile.offset.add(tile.stride.mul_add16(t)),
            swap: t.and(V::splat(1)).shl::<2>(),
        }
    }

    /// `byte_index` of a byte of the line.
    #[inline(always)]
    fn byte(self, column: V, limit: i32) -> V {
        let at = self.line.add(column).and(V::splat(limit));
        at.xor(self.swap).xor(V::splat(3))
    }

    /// The byte address of `half_index`, for texels of 16 bits.
    #[inline(always)]
    fn half(self, limit: i32) -> V {
        let at = self.line.add(self.column.shl::<1>());
        let at = at.and(V::splat(limit & !1));
        at.xor(self.swap).xor(V::splat(2))
    }
}

/// A texture as one of the two texture units sees it.
struct Texture<'a> {
    tmem: &'a [u16; 2048],
    texels: Texels,
    /// The number of the one tile that is stored in another way, and how:
    /// a detail texture before the levels of the real one.
    odd: Option<(i32, Texels)>,
    quad: bool,
    tiles: Tiles,
}

impl Texture<'_> {
    /// The bits of TMEM from byte `at` on (counted as in [`Tmem::r8`]),
    /// moved further to the right by `more`.
    #[inline(always)]
    fn bits<V: Lanes>(&self, at: V, more: V) -> V {
        let within = at.and(V::splat(3)).shl::<3>().add(more);
        V::word_pairs(self.tmem, at.srl::<2>()).srl_by(within)
    }

    #[inline(always)]
    fn half<V: Lanes>(&self, at: V) -> V {
        self.bits(at, V::zero()).and(V::splat(0xFFFF))
    }

    /// Texels of four bits.
    #[inline(always)]
    fn nibble<V: Lanes>(&self, place: Place<V>, limit: i32) -> V {
        let upper = place.column.not().and(V::splat(1)).shl::<2>();
        let at = place.byte(place.column.srl::<1>(), limit);
        self.bits(at, upper).and(V::splat(0xF))
    }

    /// Texels of eight bits.
    #[inline(always)]
    fn byte<V: Lanes>(&self, place: Place<V>, limit: i32) -> V {
        let at = place.byte(place.column, limit);
        self.bits(at, V::zero()).and(V::splat(0xFF))
    }

    /// `lut_lookup`. There are four copies of each colour, of which this
    /// takes number `copy`.
    #[inline(always)]
    fn palette_color<V: Lanes>(&self, index: V, copy: V, ia: bool) -> Color<V> {
        let entry = index.shl::<2>().or(copy).shl::<1>();
        let word = self.half(entry.or(V::splat(0x800)));
        match ia {
            true => ia16(word),
            false => rgba16(word),
        }
    }

    #[inline(always)]
    fn texel<V: Lanes>(&self, texels: Texels, tile: &Tile<V>, (s, t): (V, V), copy: V) -> Color<V> {
        let place = Place::new(tile, s, t);
        match texels {
            Texels::I4 => {
                let v = self.nibble(place, 0xFFF);
                Color::gray(v.or(v.shl::<4>()))
            }
            Texels::Ci4 => Color::gray(self.nibble(place, 0xFFF).or(tile.palette)),
            Texels::Ia4 => {
                let v = self.nibble(place, 0xFFF);
                let i = v.and(V::splat(0xE));
                let i = i.shl::<4>().or(i.shl::<1>()).or(i.srl::<2>());
                let alpha = V::zero().sub(v.and(V::splat(1)));
                Color::gray(i).with_alpha(alpha.and(V::splat(0xFF)))
            }
            Texels::I8 => Color::gray(self.byte(place, 0xFFF)),
            Texels::Ia8 => {
                let v = self.byte(place, 0xFFF);
                let (i, a) = (v.srl::<4>(), v.and(V::splat(0xF)));
                Color::gray(i.or(i.shl::<4>())).with_alpha(a.or(a.shl::<4>()))
            }
            Texels::Rgba16 => rgba16(self.half(place.half(0xFFF))),
            Texels::Ia16 => ia16(self.half(place.half(0xFFF))),
            Texels::Pairs => {
                let pair = two_bytes(self.half(place.half(0xFFF)));
                Color { rg: pair, ba: pair }
            }
            Texels::Rgba32 => {
                let at = place.half(0x7FF);
                Color {
                    rg: two_bytes(self.half(at)),
                    ba: two_bytes(self.half(at.or(V::splat(0x800)))),
                }
            }
            Texels::Palette4 { ia } => {
                let index = self.nibble(place, 0x7FF).or(tile.palette);
                self.palette_color(index, copy, ia)
            }
            Texels::Palette8 { ia } => self.palette_color(self.byte(place, 0x7FF), copy, ia),
        }
    }

    /// `sample_texture`.
    #[inline(always)]
    fn sample<V: Lanes>(&self, number: V, st: (V, V)) -> Color<V> {
        let odd = match self.odd {
            None => V::zero(),
            Some((odd, _)) => number.eq(V::splat(odd)),
        };
        let mut color = Color::splat([0; 4]);
        for (texels, lanes) in [
            (Some(self.texels), odd.not()),
            (self.odd.map(|(_, texels)| texels), odd),
        ] {
            if let (Some(texels), true) = (texels, lanes.signs() != 0) {
                let new = self.sample_as(texels, number, st);
                color = Color::select(lanes, new, color);
            }
        }
        color
    }

    /// The same for tiles that are stored like this.
    #[inline(always)]
    fn sample_as<V: Lanes>(&self, texels: Texels, number: V, st: (V, V)) -> Color<V> {
        let tile = &self.tiles.tile(number);
        let (s, t) = (tile.s.place(st.0), tile.t.place(st.1));
        let (s_whole, t_whole) = (s.sra::<5>(), t.sra::<5>());
        let one = V::splat(1);
        let (s0, s1) = (tile.s.wrapped(s_whole), tile.s.wrapped(s_whole.add(one)));
        let (t0, t1) = (tile.t.wrapped(t_whole), tile.t.wrapped(t_whole.add(one)));
        let further = t1.sub(t0).max(V::splat(-255));
        let t0 = t0.and(V::splat(0xFF));
        let t1 = t0.add(further);
        let palette = texels.uses_palette();
        if !self.quad && !palette {
            return self.texel(texels, tile, (s0, t0), V::zero());
        }
        let (s1, t1) = if self.quad { (s1, t1) } else { (s0, t0) };

        // Three texels: the one at the corner nearest to the point and the
        // two beside it. Each reads its own copy of the palette.
        let (s, t) = (s.and(V::splat(31)), t.and(V::splat(31)));
        let upper = s.add(t).gt(V::splat(31));
        let three = V::splat(3);
        let corner = (upper.select(s1, s0), upper.select(t1, t0));
        let base = self.texel(texels, tile, corner, one);
        let beside = self.texel(texels, tile, (s1, t0), upper.and(three));
        let below = self.texel(texels, tile, (s0, t1), three.without(upper));

        let whole = V::splat(32);
        let along = upper.select(whole.sub(t), s).both_low16();
        let down = upper.select(whole.sub(s), t).both_low16();
        Color {
            rg: filter(base.rg, (beside.rg, along), (below.rg, down)),
            ba: filter(base.ba, (beside.ba, along), (below.ba, down)),
        }
    }
}

/// `bilinear_3tap`: how much of the way to two other texels, in 32nds.
#[inline(always)]
fn filter<V: Lanes>(base: V, beside: (V, V), below: (V, V)) -> V {
    let along = beside.0.sub16(base).mul16(beside.1);
    let down = below.0.sub16(base).mul16(below.1);
    let sum = along.add16(down).add16(V::splat(0x10_0010));
    sum.sra16::<5>().add16(base)
}

/// What [`Self::divide`] multiplies with, for each lane.
struct Divisor<V> {
    reciprocal: V,
    /// How far to shift the product to the right, or one to the left where
    /// `smallest` is set.
    shift: V,
    smallest: V,
    /// These bits of the product are all the same without an overflow.
    mask: V,
    /// The divisor is not positive.
    beyond: V,
}

impl<V: Lanes> Divisor<V> {
    /// `perspective_get_lut`.
    #[inline(always)]
    fn new(w: V) -> Self {
        let beyond = V::splat(1).gt(w);
        let w = w.and(V::splat(0x7FFF));
        let most = V::splat(14);
        let shift = most.sub(w.highest_bit()).min(most);
        let norm = w.shl_by(shift).and(V::splat(0x3FFF));
        let entry = V::lookup(&PERSPECTIVE_PAIRS, norm.srl::<8>());
        // slope * norm + base * 1024
        let factors = norm.and(V::splat(0xFF)).or(V::splat(1024 << 16));
        let mask = V::zero().sub(V::splat(1 << 29).srl_by(shift));
        Self {
            reciprocal: entry.mul_add16(factors).sra::<10>(),
            shift: V::splat(13).sub(shift),
            smallest: shift.eq(most),
            mask: mask.and(V::splat((1 << 30) - 1)),
            beyond,
        }
    }

    /// The quotient, and where there was no overflow.
    #[inline(always)]
    fn divide(&self, v: V) -> (V, V) {
        let product = v.mul_add16(self.reciprocal);
        let outside = product.and(self.mask);
        let inside = outside.eq(self.mask).or(outside.eq(V::zero()));
        let shifted = product.sra_by(self.shift);
        let result = self.smallest.select(product.shl::<1>(), shifted);
        let sign = self.smallest.select(product, shifted);
        let positive = sign.and(V::splat(1 << 29)).eq(V::zero());
        let limit = positive.select(V::splat(0x7FFF), V::splat(-0x8000));
        let result = inside.select(result, limit);
        let result = self.beyond.select(V::splat(0x7FFF), result);
        (result.clamp(-0x10000, 0xFFFF), inside)
    }
}

/// `st_of`. Lanes of the second result are set on an overflow.
#[inline(always)]
fn st_of<V: Lanes>(perspective: bool, s: V, t: V, w: V) -> ((V, V), V) {
    let (s, t, w) = (s.sra::<16>(), t.sra::<16>(), w.sra::<16>());
    if !perspective {
        return ((s, t), V::zero());
    }
    let divisor = Divisor::new(w);
    let ((s, s_inside), (t, t_inside)) = (divisor.divide(s), divisor.divide(t));
    let inside = s_inside.and(t_inside);
    ((s, t), divisor.beyond.or(inside.not()))
}

/// The larger distance along one of the axes.
#[inline(always)]
fn distance<V: Lanes>(a: (V, V), b: (V, V)) -> V {
    let (s, t) = (a.0.sub(b.0), a.1.sub(b.1));
    s.xor(s.sra::<31>()).max(t.xor(t.sra::<31>()))
}

/// The level of detail.
struct Lod {
    first_tile: i32,
    max_level: i32,
    min_lod: i32,
    choose_tiles: bool,
    sharpen: bool,
    detail: bool,
}

impl Lod {
    /// `compute_lod_2cycle`: the numbers of the two tiles, and the fraction.
    #[inline(always)]
    fn compute<V: Lanes>(
        &self,
        st: (V, V),
        st_dx: (V, V),
        st_dy: (V, V),
        overflow: V,
    ) -> ((V, V), V) {
        let size = distance(st_dx, st).max(distance(st_dy, st));
        let (one, max_level) = (V::splat(1), V::splat(self.max_level));
        let plain = !self.sharpen && !self.detail;

        // From the usual case to those that go before it
        let level = size.srl::<5>().highest_bit().max(V::zero());
        let mut distant = max_level.gt(level).not();
        let mut fraction = size.shl::<3>().srl_by(level).and(V::splat(0xFF));
        let mut offset = level;
        if plain {
            fraction = distant.select(V::splat(0xFF), fraction);
        }

        let magnify = V::splat(32).gt(size).without(overflow);
        let close = if plain {
            V::splat(if self.max_level == 0 { 0xFF } else { 0 })
        } else {
            let size = size.max(V::splat(self.min_lod)).shl::<3>();
            size.sub(V::splat(if self.sharpen { 0x100 } else { 0 }))
        };
        distant = magnify.select(V::all_if(self.max_level == 0), distant);
        fraction = magnify.select(close, fraction);
        offset = offset.without(magnify);

        let far = size.gt(V::splat(0x3FFF)).or(overflow);
        distant = distant.or(far);
        fraction = far.select(V::splat(0xFF), fraction);

        if !self.choose_tiles {
            return ((V::zero(), V::zero()), fraction);
        }
        offset = distant.select(max_level, offset);
        let base = V::splat(self.first_tile).add(offset);
        let (tile0, tile1) = if self.detail {
            let near = distant.or(magnify);
            (
                base.add(one.without(magnify)),
                base.add(near.select(one, V::splat(2))),
            )
        } else {
            let same = if self.sharpen {
                distant
            } else {
                distant.or(magnify)
            };
            (base, base.add(one.without(same)))
        };
        let seven = V::splat(7);
        ((tile0.and(seven), tile1.and(seven)), fraction)
    }
}

// What the inputs of the colour combiner can be.
const COMBINED: usize = 0;
const TEXEL0: usize = 1;
const TEXEL1: usize = 2;
const SHADE: usize = 3;
const COMBINED_ALPHA: usize = 4;
const TEXEL0_ALPHA: usize = 5;
const TEXEL1_ALPHA: usize = 6;
const SHADE_ALPHA: usize = 7;
const LOD: usize = 8;
/// Constants, another one for each of the four inputs of both cycles.
const CONSTANT: usize = 16;
const SOURCES: usize = 32;

/// A cycle of the combiner: for each of the inputs A to D where colour and
/// alpha come from, and the constants.
struct Combiner {
    sources: [(usize, usize); 4],
    constants: [[i32; 4]; 4],
}

impl Combiner {
    fn new(prim: &Prim, cycle: usize) -> Self {
        let (c, k) = (&prim.combiner[cycle], &prim.constants[cycle]);
        // The second of two cycles has the texels the other way round.
        let swap = cycle == 1 && prim.flags & RAST_MULTI_CYCLE != 0;
        let texels = [TEXEL0, TEXEL1];
        let texel_alphas = [TEXEL0_ALPHA, TEXEL1_ALPHA];
        let (first, second) = (usize::from(swap), usize::from(!swap));
        let mut constants = [k.muladd, k.mulsub, k.mul, k.add];
        let mut sources = [(0, 0); 4];
        for (n, (rgb, alpha)) in sources.iter_mut().enumerate() {
            let constant = CONSTANT + 4 * cycle + n;
            let color = &mut constants[n];
            let mut every = |v: i32| {
                color[..3].fill(v);
                constant
            };
            *rgb = match (c.rgb[n], n) {
                (0, _) => COMBINED,
                (1, _) => texels[first],
                (2, _) => texels[second],
                (4, _) => SHADE,
                (ZERO, _) => every(0),
                (RGB_MULADD_ONE, 0) | (6, 3) => every(0x100),
                (RGB_MULSUB_K4, 1) => every((k.mulsub[1] << 8) | k.mulsub[2]),
                (RGB_MUL_COMBINED_ALPHA, 2) => COMBINED_ALPHA,
                (RGB_MUL_TEXEL0_ALPHA, 2) => texel_alphas[first],
                (RGB_MUL_TEXEL1_ALPHA, 2) => texel_alphas[second],
                (RGB_MUL_SHADE_ALPHA, 2) => SHADE_ALPHA,
                (RGB_MUL_LOD_FRAC, 2) => LOD,
                (RGB_MUL_K5, 2) => every((k.mul[1] << 8) | k.mul[2]),
                _ => constant,
            };
            let mut only = |v: i32| {
                color[3] = v;
                constant
            };
            *alpha = match (c.alpha[n], n) {
                (ALPHA_MUL_LOD_FRAC, 2) => LOD,
                (0, _) => COMBINED,
                (1, _) => texels[first],
                (2, _) => texels[second],
                (4, _) => SHADE,
                (ZERO, _) => only(0),
                (ALPHA_ONE, 0 | 1 | 3) => only(0x100),
                _ => constant,
            };
        }
        Self { sources, constants }
    }

    fn uses(&self, source: usize) -> bool {
        let mut sources = self.sources.iter();
        sources.any(|&(rgb, alpha)| rgb == source || alpha == source)
    }

    #[inline(always)]
    fn input<V: Lanes>(&self, n: usize, from: &[Color<V>; SOURCES]) -> Color<V> {
        let (rgb, alpha) = self.sources[n];
        let (rgb, alpha) = (&from[rgb % SOURCES], &from[alpha % SOURCES]);
        Color {
            rg: rgb.rg,
            ba: rgb.ba.with_high16(alpha.ba),
        }
    }

    /// `combiner_equation` with the inputs of this cycle.
    #[inline(always)]
    fn combine<V: Lanes>(&self, from: &[Color<V>; SOURCES]) -> Color<V> {
        let (a, b) = (self.input(0, from), self.input(1, from));
        let (c, d) = (self.input(2, from), self.input(3, from));
        Color {
            rg: combiner_equation(a.rg, b.rg, c.rg, d.rg),
            ba: combiner_equation(a.ba, b.ba, c.ba, d.ba),
        }
    }
}

/// `special_expand` without adding the 0x80 again.
#[inline(always)]
fn special_expand<V: Lanes>(v: V) -> V {
    let v = v.sub16(V::splat(0x80_0080));
    v.shl16::<7>().sra16::<7>()
}

#[inline(always)]
fn combiner_equation<V: Lanes>(a: V, b: V, c: V, d: V) -> V {
    let difference = special_expand(a).sub16(special_expand(b));
    let product = difference.mul_round16(c.shl16::<7>());
    product.add16(special_expand(d)).add16(V::splat(0x80_0080))
}

/// `clamp_9bit` of 16-bit numbers.
#[inline(always)]
fn clamp_9bit<V: Lanes>(v: V) -> V {
    let v = special_expand(v).add16(V::splat(0x80_0080));
    v.max16(V::zero()).min16(V::splat(0xFF_00FF))
}

/// Result of [`depth_test`].
struct DepthResult<V> {
    pass: V,
    blend: V,
    coverage_wrap: V,
    blend_shift: (V, V),
    coverage: V,
}

/// A primitive with everything that its pixels share.
pub(super) struct Batch<'a> {
    scissor: &'a Scissor,
    setup: &'a TriangleSetup,
    attr: &'a AttributeSetup,
    prim: &'a Prim,
    fb: &'a Fb,
    multi_cycle: bool,
    texel0: Option<Texture<'a>>,
    texel1: Option<Texture<'a>>,
    lod: Option<Lod>,
    combiner: [Combiner; 2],
    uses_shade: bool,
    uses_depth: bool,
}

/// What does not change from batch to batch, in lanes.
struct Shared<V> {
    /// Sources of the combiner. The constants are always there, the others
    /// belong to the present batch.
    sources: [Color<V>; SOURCES],
    /// What the pixels of a batch add to the first one, per component, and
    /// what each of the samples adds to the first one of a pixel.
    rgba: [(V, [i32; 8]); 4],
    z: (V, [i32; 8]),
    stw: [V; 3],
    fog: Color<V>,
    blend: Color<V>,
}

/// What a line adds to that.
struct LineSetup<V> {
    span: SpanSetup,
    /// All samples of the pixels `inside.0..inside.1` are covered.
    inside: (i32, i32),
    rgb_dither: V,
    alpha_dither: V,
    /// The bytes of the line in the colour and in the depth image.
    colors: Range<usize>,
    depths: Range<usize>,
}

/// `N` bytes of which `len` are there.
#[inline(always)]
fn load<const N: usize>(from: &[u8], len: usize) -> [u8; N] {
    if let (true, Some(all)) = (len == N, from.first_chunk()) {
        return *all;
    }
    let mut part = [0; N];
    part[..len].copy_from_slice(&from[..len]);
    part
}

/// Write `len` pixels of 16 bits.
#[inline(always)]
fn store16<V: Lanes>(pixels: V, to: &mut [u8], len: usize) {
    let to = &mut to[..2 * len];
    if let Some(all) = to.first_chunk_mut() {
        return pixels.store16(all);
    }
    let mut all = [0; 16];
    pixels.store16(&mut all);
    to.copy_from_slice(&all[..2 * len]);
}

/// Write `len` pixels of 32 bits.
#[inline(always)]
fn store32<V: Lanes>(pixels: V, to: &mut [u8], len: usize) {
    let to = &mut to[..4 * len];
    if let Some(all) = to.first_chunk_mut() {
        return pixels.store32(all);
    }
    let mut all = [0; 32];
    pixels.store32(&mut all);
    to.copy_from_slice(&all[..4 * len]);
}

/// Write the 9th bits of `len` numbers of 16 bits.
#[inline(always)]
fn store_bits<V: Lanes>(bits: V, to: &mut [u8]) {
    if let Some(all) = to.first_chunk_mut() {
        return bits.store8(all);
    }
    let mut all = [0; 8];
    bits.store8(&mut all);
    to.copy_from_slice(&all[..to.len()]);
}

/// What the pixels of a batch add to the first one.
#[inline(always)]
fn steps<V: Lanes>(dx: i32) -> V {
    V::splat(dx).mul(V::new([0, 1, 2, 3, 4, 5, 6, 7]))
}

impl<'a> Batch<'a> {
    /// Prepare a primitive, or turn it down: rare kinds of drawing are left
    /// to the pixel by pixel way.
    pub fn new(
        scissor: &'a Scissor,
        tiles: &[TileInfo; 8],
        tmem: &'a Tmem,
        setup: &'a TriangleSetup,
        attr: &'a AttributeSetup,
        prim: &'a Prim,
        fb: &'a Fb,
    ) -> Option<Self> {
        let flag = |bit: u32| prim.flags & bit != 0;
        if !matches!(fb.fmt, FbFormat::Rgba5551 | FbFormat::Rgba8888)
            || flag(RAST_FILL | RAST_COPY)
            || prim.need_noise
            || prim.uses_pipelined_texel1
        {
            return None;
        }
        let textured = prim.uses_texel0 || prim.uses_texel1;
        if (textured && flag(RAST_MID_TEXEL))
            || (prim.uses_texel0 && !flag(RAST_BILERP0))
            || (prim.uses_texel1 && (!flag(RAST_BILERP1) || flag(RAST_CONVERT_ONE)))
        {
            return None;
        }
        let combiner = [0, 1].map(|cycle| Combiner::new(prim, cycle));
        let multi_cycle = flag(RAST_MULTI_CYCLE);
        let cycles = &combiner[usize::from(!multi_cycle)..];
        // That would be the colour of the pixel before.
        if cycles[0].uses(COMBINED) || cycles[0].uses(COMBINED_ALPHA) {
            return None;
        }
        let uses = |source: usize| cycles.iter().any(|cycle| cycle.uses(source));

        let first_tile = i32::from(setup.tile & 7);
        let max_level = i32::from(setup.tile >> 3);
        let choose_tiles = textured && flag(RAST_TEX_LOD);
        let lod = (choose_tiles || uses(LOD)).then(|| Lod {
            first_tile,
            max_level,
            min_lod: prim.min_lod,
            choose_tiles,
            sharpen: flag(RAST_SHARPEN_LOD),
            detail: flag(RAST_DETAIL_LOD),
        });
        let texture = |number: i32| {
            let tile = |n: i32| &tiles[((first_tile + n) & 7) as usize];
            let stored = |n: i32| Texels::of(tile(n), prim.flags);
            let mut texels = stored(number)?;
            let mut odd = None;
            let tiles = if choose_tiles {
                // Any level's tile, but all of them must be of one kind. Only
                // the first one can differ.
                let last = (max_level + i32::from(flag(RAST_DETAIL_LOD))).min(7);
                let first = stored(0)?;
                texels = stored(last.min(1))?;
                if (1..=last).any(|n| stored(n) != Some(texels)) {
                    return None;
                }
                odd = (first != texels).then_some((first_tile, first));
                let all = tiles.each_ref().map(tile_fields);
                Tiles::Any(Box::new(std::array::from_fn(|n| all.map(|tile| tile[n]))))
            } else {
                Tiles::One(tile_fields(tile(number)))
            };
            Some(Texture {
                tmem: &tmem.words,
                texels,
                odd,
                quad: flag(RAST_SAMPLE_QUAD),
                tiles,
            })
        };
        let texel0 = match prim.uses_texel0 {
            true => Some(texture(0)?),
            false => None,
        };
        let texel1 = match prim.uses_texel1 {
            true => Some(texture(1)?),
            false => None,
        };
        let blends_shade = prim.blend_modes.iter().any(|modes| modes[1] == 2);
        let uses_shade = blends_shade || uses(SHADE) || uses(SHADE_ALPHA);
        Some(Self {
            scissor,
            setup,
            attr,
            prim,
            fb,
            multi_cycle,
            texel0,
            texel1,
            lod,
            uses_shade,
            uses_depth: prim.uses_depth(),
            combiner,
        })
    }

    #[inline(always)]
    fn shared<V: Lanes>(&self) -> Shared<V> {
        // Where the samples 0..8 are in the pixel: to the right, and down
        const PLACES: [(i32, i32); 8] = [
            (0, 0),
            (2, 0),
            (1, 1),
            (3, 1),
            (0, 2),
            (2, 2),
            (1, 3),
            (3, 3),
        ];
        let samples = |dx: i32, dy: i32| {
            PLACES.map(|(right, down)| {
                let right = right.wrapping_mul(dx);
                right.wrapping_add(down.wrapping_mul(dy))
            })
        };
        let attr = self.attr;
        let [r, g, b, a] = attr.drgba_dx;
        let rgba = |n: usize| samples(attr.drgba_dx[n] >> 14, attr.drgba_dy[n] >> 14);
        let [dsdx, dtdx, dzdx, dwdx] = attr.dstzw_dx;
        let mut sources = [Color::splat([0; 4]); SOURCES];
        for (cycle, combiner) in self.combiner.iter().enumerate() {
            for (n, constant) in combiner.constants.iter().enumerate() {
                sources[CONSTANT + 4 * cycle + n] = Color::splat(*constant);
            }
        }
        Shared {
            sources,
            rgba: [
                (steps(r & !0x1F), rgba(0)),
                (steps(g & !0x1F), rgba(1)),
                (steps(b & !0x1F), rgba(2)),
                (steps(a & !0x1F), rgba(3)),
            ],
            z: (steps(dzdx), samples(dzdx >> 10, attr.dstzw_dy[2] >> 10)),
            stw: [
                steps(dsdx & !0x1F),
                steps(dtdx & !0x1F),
                steps(dwdx & !0x1F),
            ],
            fog: Color::splat(self.prim.fog_color),
            blend: Color::splat(self.prim.blend_color),
        }
    }

    #[inline(always)]
    fn line_setup<V: Lanes>(&self, y: i32) -> LineSetup<V> {
        let (prim, fb) = (self.prim, self.fb);
        let span = span_setup(self.scissor, self.setup, self.attr, y);
        let interlace = i32::from(prim.flags & RAST_INTERLACE_FIELD != 0);
        let (rgb_mode, alpha_mode) = (i32::from(prim.dither >> 2), i32::from(prim.dither & 3));
        let (mut rgb_dither, mut alpha_dither) = ([0; 8], [0; 8]);
        for x in 0..8 {
            let quiet = Noise::default();
            let (rgb, alpha) =
                dither_coefficients(x as i32, y >> interlace, rgb_mode, alpha_mode, &quiet);
            rgb_dither[x] = (rgb & 7) * 0x1_0001;
            alpha_dither[x] = alpha;
        }
        let left = span.xleft.iter().fold(0, |a, &b| a.max(b));
        let right = span.xright.iter().fold(0xFFFF, |a, &b| a.min(b));
        let (width, y) = (fb.width as usize, y as usize);
        let bytes = |image: u32, pixel_bytes: usize| {
            let start = image as usize + width * y;
            start * pixel_bytes..(start + width) * pixel_bytes
        };
        LineSetup {
            inside: ((left + 7) >> 3, (right + 1) >> 3),
            span,
            rgb_dither: V::new(rgb_dither),
            alpha_dither: V::new(alpha_dither),
            colors: bytes(fb.addr_index, fb.pixel_bytes()),
            depths: bytes(fb.depth_index, 2),
        }
    }

    /// Draw the pixels of `x..x + 8` that have a bit in `bits`.
    #[inline(always)]
    fn draw_batch<V: Lanes>(
        &self,
        k: &mut Shared<V>,
        line: &LineSetup<V>,
        (x, bits): (i32, i32),
        memory: &mut Memory,
    ) {
        let bit_of_lane = V::new([1, 2, 4, 8, 16, 32, 64, 128]);
        let mut mask = V::splat(bits).and(bit_of_lane).gt(V::zero());
        // Coverage, and the first covered sample where that can be another
        // one than sample 0
        let mut coverage = V::splat(8);
        let mut sample = None;
        if x < line.inside.0 || x + 8 > line.inside.1 {
            let (count, first) = compute_coverage::<V>(&line.span, x);
            mask = mask.and(if self.prim.flags & RAST_AA != 0 {
                count.gt(V::zero())
            } else {
                first.eq(V::zero())
            });
            if mask.signs() == 0 {
                return;
            }
            coverage = count;
            sample = Some(first);
        }

        let dx = x - line.span.interpolation_base_x;
        if self.uses_shade {
            let shade = self.interpolate_rgba(k, &line.span, dx, sample);
            k.sources[SHADE] = shade;
            k.sources[SHADE_ALPHA] = shade.alphas();
        }
        self.sample_textures(k, &line.span, dx);
        let color = self.combine(k, line, &mut coverage, &mut mask);
        if mask.signs() == 0 {
            return;
        }
        let z = match self.uses_depth {
            true => self.interpolate_z(k, &line.span, dx, sample),
            false => V::zero(),
        };
        let shade_alpha = k.sources[SHADE].alpha().add(line.alpha_dither);
        let inputs = BlendInputs {
            pixel: color,
            // Comes from the image
            memory: k.fog,
            fog: k.fog,
            blend: k.blend,
            shade_alpha: shade_alpha.min(V::splat(0xFF)),
        };
        self.write(line, x, mask, inputs, coverage, z, memory);
    }

    #[inline(always)]
    fn interpolate_rgba<V: Lanes>(
        &self,
        k: &Shared<V>,
        span: &SpanSetup,
        dx: i32,
        sample: Option<V>,
    ) -> Color<V> {
        let r = self.interpolate_component(k, span, dx, sample, 0);
        let g = self.interpolate_component(k, span, dx, sample, 1);
        let b = self.interpolate_component(k, span, dx, sample, 2);
        let a = self.interpolate_component(k, span, dx, sample, 3);
        Color {
            rg: clamp_9bit(r.srl::<16>().with_high16(g)),
            ba: clamp_9bit(b.srl::<16>().with_high16(a)),
        }
    }

    /// Component `n` of the colour, in the high halves.
    #[inline(always)]
    fn interpolate_component<V: Lanes>(
        &self,
        k: &Shared<V>,
        span: &SpanSetup,
        dx: i32,
        sample: Option<V>,
        n: usize,
    ) -> V {
        let (steps, samples) = &k.rgba[n];
        let step = self.attr.drgba_dx[n] & !0x1F;
        let start = span.rgba[n].wrapping_add(step.wrapping_mul(dx));
        let v = V::splat(start).add(*steps);
        match sample {
            None => v,
            Some(sample) => {
                let v = v.sra::<14>().shl::<2>();
                v.add(V::choose(samples, sample)).shl::<12>()
            }
        }
    }

    #[inline(always)]
    fn interpolate_z<V: Lanes>(
        &self,
        k: &Shared<V>,
        span: &SpanSetup,
        dx: i32,
        sample: Option<V>,
    ) -> V {
        let (steps, samples) = &k.z;
        let start = span.stzw[2].wrapping_add(self.attr.dstzw_dx[2].wrapping_mul(dx));
        let v = V::splat(start).add(*steps);
        clamp_z(match sample {
            None => v.sra::<13>(),
            Some(sample) => {
                let v = v.sra::<10>().shl::<2>();
                v.add(V::choose(samples, sample)).sra::<5>()
            }
        })
    }

    /// Fill in the sources of the combiner that have to do with textures.
    #[inline(always)]
    fn sample_textures<V: Lanes>(&self, k: &mut Shared<V>, span: &SpanSetup, dx: i32) {
        if self.texel0.is_none() && self.texel1.is_none() && self.lod.is_none() {
            return;
        }
        let attr = self.attr;
        let at = |n: usize| {
            let step = attr.dstzw_dx[n] & !0x1F;
            span.stzw[n].wrapping_add(step.wrapping_mul(dx))
        };
        let s = V::splat(at(0)).add(k.stw[0]);
        let t = V::splat(at(1)).add(k.stw[1]);
        let w = V::splat(at(3)).add(k.stw[2]);
        let perspective = self.prim.flags & RAST_PERSPECTIVE != 0;
        let (st, overflow) = st_of(perspective, s, t, w);
        let mut tiles = (V::zero(), V::zero());
        if let Some(lod) = &self.lod {
            // The same for the next pixel and the next line
            let dir = if self.setup.flags & TRI_FLIP != 0 {
                1
            } else {
                -1
            };
            let [ds, dt, _, dw] = attr.dstzw_dx.map(|v| (v & !0x1F).wrapping_mul(dir));
            let (ds, dt, dw) = (V::splat(ds), V::splat(dt), V::splat(dw));
            let (st_dx, overflow_dx) = st_of(perspective, s.add(ds), t.add(dt), w.add(dw));
            let [ds, dt, _, dw] = attr.dstzw_dy.map(|v| v & !0x7FFF);
            let (ds, dt, dw) = (V::splat(ds), V::splat(dt), V::splat(dw));
            let (st_dy, overflow_dy) = st_of(perspective, s.add(ds), t.add(dt), w.add(dw));
            let overflow = overflow.or(overflow_dx).or(overflow_dy);
            let fraction;
            (tiles, fraction) = lod.compute(st, st_dx, st_dy, overflow);
            k.sources[LOD] = Color::gray(fraction);
        }
        if let Some(texture) = &self.texel0 {
            let texel = texture.sample(tiles.0, st);
            k.sources[TEXEL0] = texel;
            k.sources[TEXEL0_ALPHA] = texel.alphas();
        }
        if let Some(texture) = &self.texel1 {
            let texel = texture.sample(tiles.1, st);
            k.sources[TEXEL1] = texel;
            k.sources[TEXEL1_ALPHA] = texel.alphas();
        }
    }

    /// The combiner and the alpha test.
    #[inline(always)]
    fn combine<V: Lanes>(
        &self,
        k: &mut Shared<V>,
        line: &LineSetup<V>,
        coverage: &mut V,
        mask: &mut V,
    ) -> Color<V> {
        let flag = |bit: u32| self.prim.flags & bit != 0;
        let alpha_test = flag(RAST_ALPHA_TEST);
        let cvg_times_alpha = flag(RAST_CVG_TIMES_ALPHA);
        let alpha_cvg_select = flag(RAST_ALPHA_CVG_SELECT);
        let most = V::splat(0xFF);
        let mut reference = V::zero();
        if self.multi_cycle {
            let combined = self.combiner[0].combine(&k.sources);
            k.sources[COMBINED] = combined;
            k.sources[COMBINED_ALPHA] = combined.alphas();
            if alpha_test {
                let alpha = expand_alpha(clamp_9bit(combined.ba));
                reference = match (alpha_cvg_select, cvg_times_alpha) {
                    (true, true) => times_coverage(alpha, *coverage),
                    (true, false) => coverage.shl::<5>(),
                    (false, _) => alpha.add(line.alpha_dither),
                };
            }
        }
        let raw = self.combiner[1].combine(&k.sources);
        let (rg, ba) = (clamp_9bit(raw.rg), clamp_9bit(raw.ba));
        let mut alpha = expand_alpha(ba);
        let mut modulated = coverage.shl::<5>();
        if cvg_times_alpha {
            modulated = times_coverage(alpha, *coverage);
            *coverage = modulated.srl::<5>();
        }
        alpha = match alpha_cvg_select {
            true => modulated,
            false => alpha.add(line.alpha_dither),
        };
        alpha = alpha.min(most);
        if !self.multi_cycle {
            reference = alpha;
        }
        if flag(RAST_AA) {
            *mask = mask.and(coverage.gt(V::zero()));
        }
        if alpha_test {
            let least = V::splat(self.prim.blend_color[3]);
            *mask = mask.without(least.gt(reference.min(most)));
        }
        Color { rg, ba }.with_alpha(alpha)
    }

    /// The depth test, the blender, and what they leave in the images.
    #[inline(always)]
    #[allow(clippy::too_many_arguments)]
    fn write<V: Lanes>(
        &self,
        line: &LineSetup<V>,
        x: i32,
        mut mask: V,
        mut inputs: BlendInputs<V>,
        coverage: V,
        z: V,
        memory: &mut Memory,
    ) {
        let prim = self.prim;
        let flag = |bit: u32| prim.db_flags & bit != 0;
        let (rdram, hidden) = (&mut *memory.rdram, &mut *memory.hidden);
        // The line can end before the batch.
        let len = (self.fb.width as i32 - x).min(8) as usize;
        let small = self.fb.fmt == FbFormat::Rgba5551;
        // Nothing outside the line: that may be another thread's.
        let color_at = line.colors.start + x as usize * if small { 2 } else { 4 };
        let colors = &mut rdram[color_at..line.colors.end];
        let old_color;
        let mut old_hidden = V::zero();
        let mut memory_coverage;
        if small {
            old_color = V::load16(&load(colors, 2 * len));
            old_hidden = V::load8(&load(hidden.get(color_at / 2, len), len));
            memory_coverage = old_hidden.or(old_color.shl::<2>());
            let red_green = old_color.srl::<8>().with_high16(old_color.shl::<13>());
            inputs.memory = Color {
                rg: red_green.and(V::splat(0xF8_00F8)),
                ba: old_color.shl::<2>().and(V::splat(0xF8)),
            };
        } else {
            old_color = V::load32(&load(colors, 4 * len));
            memory_coverage = old_color.srl::<5>();
            let red = old_color.srl::<24>();
            inputs.memory = Color {
                rg: red.with_high16(old_color.and(V::splat(0xFF_0000))),
                ba: old_color.srl::<8>().and(V::splat(0xFF)),
            };
        }
        let full = V::splat(7);
        memory_coverage = match flag(DB_IMAGE_READ) {
            true => memory_coverage.and(full),
            false => full,
        };
        inputs.memory = inputs.memory.with_alpha(memory_coverage.shl::<5>());
        let depth_at = line.depths.start + 2 * x as usize;
        let mut old_depth = (V::zero(), V::zero());
        if self.uses_depth {
            let bits = load(hidden.get(depth_at / 2, len), len);
            old_depth = (
                V::load16(&load(&rdram[depth_at..line.depths.end], 2 * len)),
                V::load8(&bits),
            );
        }

        let depth = depth_test(prim, z, old_depth, coverage, memory_coverage);
        let coverage = depth.coverage;
        mask = mask.and(depth.pass);
        if flag(DB_AA) {
            mask = mask.and(coverage.gt(V::zero()));
        }
        if mask.signs() == 0 {
            return;
        }

        let mut modes = prim.blend_modes[0];
        if flag(DB_MULTI_CYCLE) {
            let (first, second, ..) = inputs.weighted(modes, depth.blend_shift);
            let alpha = inputs.pixel.alpha();
            inputs.pixel = first.sum32(second).with_alpha(alpha);
            modes = prim.blend_modes[1];
        }
        let mut color = final_blend(prim, &inputs, modes, &depth, mask);
        if flag(DB_DITHER) {
            color.rg = rgb_dither(color.rg, line.rgb_dither);
            color.ba = rgb_dither(color.ba, line.rgb_dither);
        }
        let new_coverage = match prim.coverage_mode {
            0 => {
                let more = memory_coverage.add(coverage).min(full);
                let own = coverage.sub(V::splat(1)).and(full);
                depth.blend.select(more, own)
            }
            1 => coverage.add(memory_coverage).and(full),
            2 => full,
            _ => memory_coverage,
        };

        if small {
            let red = color.rg.and(V::splat(0xF8)).shl::<8>();
            let green = color.rg.srl::<13>().and(V::splat(0x7C0));
            let blue = color.ba.and(V::splat(0xF8)).srl::<2>();
            let word = red.or(green).or(blue).or(new_coverage.srl::<2>());
            let word = mask.select(word, old_color);
            store16(word, &mut rdram[color_at..line.colors.end], len);
            let bits = mask.select(new_coverage.and(V::splat(3)), old_hidden);
            store_bits(bits, hidden.get_mut(color_at / 2, len));
        } else {
            let red = color.rg.shl::<24>();
            let green = color.rg.and(V::splat(0xFF_0000));
            let blue = color.ba.and(V::splat(0xFF)).shl::<8>();
            let word = red.or(green).or(blue).or(new_coverage.shl::<5>());
            let word = mask.select(word, old_color);
            store32(word, &mut rdram[color_at..line.colors.end], len);
            // Of both halves of a pixel their lowest bit, twice
            let (words, drawn) = (word.array(), mask.signs());
            for n in (0..len).filter(|n| drawn >> n & 1 != 0) {
                let green = (words[n] >> 16 & 1) as u8;
                let pair = hidden.get_mut(color_at / 2 + 2 * n, 2);
                pair.copy_from_slice(&[3 * green, 0]);
            }
        }
        if flag(DB_DEPTH_UPDATE) {
            let dz = prim.dz_compressed;
            let word = z_compress(z).shl::<2>().or(V::splat(dz >> 2));
            let word = mask.select(word, old_depth.0);
            store16(word, &mut rdram[depth_at..line.depths.end], len);
            let bits = mask.select(V::splat(dz & 3), old_depth.1);
            store_bits(bits, hidden.get_mut(depth_at / 2, len));
        }
    }

    #[inline(always)]
    fn draw_lines<V: Lanes>(&self, lines: Lines, memory: &mut Memory) {
        let k = &mut self.shared::<V>();
        for y in lines {
            let line = &self.line_setup::<V>(y);
            if !line.span.valid_line {
                continue;
            }
            let first = line.span.start_x.max(0);
            let last = line.span.end_x.min(self.fb.width as i32 - 1);
            let mut x = first & !7;
            while x <= last {
                let before = (first - x).max(0);
                let after = (x + 7 - last).max(0);
                let bits = (0xFF << before) & (0xFF >> after);
                self.draw_batch(k, line, (x, bits), memory);
                x += 8;
            }
        }
    }

    pub fn draw(&self, drawing: Drawing, lines: Lines, memory: &mut Memory) {
        #[cfg(test)]
        TAKEN.set(TAKEN.get() + 1);
        #[cfg(target_arch = "x86_64")]
        if drawing == Drawing::Avx2 {
            #[target_feature(enable = "avx2")]
            unsafe fn draw(batch: &Batch, lines: Lines, memory: &mut Memory) {
                batch.draw_lines::<lanes::Avx2>(lines, memory);
            }
            // SAFETY: that is only chosen on processors with AVX2.
            return unsafe { draw(self, lines, memory) };
        }
        let _ = drawing;
        self.draw_lines::<lanes::Portable>(lines, memory);
    }
}

#[inline(always)]
fn depth_test<V: Lanes>(
    prim: &Prim,
    z: V,
    (word, hidden): (V, V),
    coverage: V,
    memory_coverage: V,
) -> DepthResult<V> {
    let flag = |bit: u32| prim.db_flags & bit != 0;
    let coverage_wrap = coverage.add(memory_coverage).gt(V::splat(7));
    // Blend at the edges, or everywhere.
    let mut blend = coverage_wrap.not();
    if !flag(DB_AA) {
        blend = V::zero();
    }
    if flag(DB_FORCE_BLEND) {
        blend = V::splat(-1);
    }
    if !flag(DB_DEPTH_TEST) {
        return DepthResult {
            pass: V::splat(-1),
            blend,
            coverage_wrap,
            blend_shift: (V::zero(), V::splat((0xF - prim.dz_compressed).min(4))),
            coverage,
        };
    }
    let (one, three) = (V::splat(1), V::splat(3));
    let current_dz = hidden.or(word.and(three).shl::<2>());
    let exponent = word.srl::<13>();
    let memory_z = z_decompress(word.srl::<2>());
    let own_dz = V::splat(prim.dz_compressed);
    let blend_shift = (
        own_dz.sub(current_dz).clamp(0, 4),
        current_dz.sub(own_dz).clamp(0, 4),
    );

    // Near the eye the depth in memory is less exact.
    let memory_dz = one.shl_by(current_dz);
    let coarse = three.gt(exponent);
    let coplanar = coarse.and(memory_dz.eq(V::splat(0x8000)));
    let wider = memory_dz.shl::<1>().max(V::splat(16).srl_by(exponent));
    let memory_dz = coarse.select(wider, memory_dz);
    let memory_dz = coplanar.select(V::splat(0xFFFF), memory_dz);
    let highest = memory_dz.or(V::splat(prim.dz)).highest_bit();
    let combined_dz = V::splat(8).shl_by(highest);

    let farther = coplanar.or(memory_z.gt(z.add(combined_dz)).not());
    let nearer = coplanar.or(z.sub(combined_dz).gt(memory_z).not());
    let front = memory_z.gt(z);
    let max_z = memory_z.eq(V::splat(0x3_FFFF));
    let usual = max_z.or(coverage_wrap.select(front, nearer));
    let mut coverage_left = coverage;
    let pass = match prim.z_mode {
        0 => usual,
        1 => {
            let crossing = front.and(farther).and(coverage_wrap);
            let distance = memory_z.sra_by(highest).sub(z.sra_by(highest));
            let part = distance.and(V::splat(0xF)).mul_add16(coverage);
            let part = part.srl::<3>().min(V::splat(8));
            coverage_left = crossing.select(part, coverage);
            crossing.or(usual)
        }
        2 => front.or(max_z),
        _ => farther.and(nearer).without(max_z),
    };
    if !flag(DB_FORCE_BLEND) {
        blend = blend.and(farther);
    }
    DepthResult {
        pass,
        blend,
        coverage_wrap,
        blend_shift,
        coverage: coverage_left,
    }
}

/// `blender` in the last cycle. Only the lanes in `mask` matter.
#[inline(always)]
fn final_blend<V: Lanes>(
    prim: &Prim,
    inputs: &BlendInputs<V>,
    modes: [u8; 4],
    depth: &DepthResult<V>,
    mask: V,
) -> Color<V> {
    let mut color = inputs.pick(modes[0]);
    let mut blend = depth.blend.and(mask);
    if modes[1] == 0 && modes[3] == 0 {
        blend = blend.without(inputs.pixel.alpha().eq(V::splat(0xFF)));
    }
    if blend.signs() != 0 {
        let (first, second, a0, a1) = inputs.weighted(modes, depth.blend_shift);
        let blended = if prim.db_flags & DB_FORCE_BLEND != 0 {
            first.sum32(second)
        } else {
            // Divide by the sum of the weights.
            let weights = a0.srl::<2>().add(a1.srl::<2>()).add(V::splat(1));
            let (rg, ba) = (first.rg.add16(second.rg), first.ba.add16(second.ba));
            let green = divide_sum(rg.srl::<16>(), weights);
            Color {
                rg: divide_sum(rg, weights).with_high16(green.shl::<16>()),
                ba: divide_sum(ba, weights),
            }
        };
        color = Color::select(blend, blended, color);
    }
    if prim.db_flags & DB_COLOR_ON_CVG != 0 {
        color = Color::select(depth.coverage_wrap, color, inputs.pick(modes[2]));
    }
    color
}

#[inline(always)]
fn divide_sum<V: Lanes>(sum: V, weights: V) -> V {
    let index = sum.srl::<2>().and(V::splat(0x7FF));
    V::bytes(BLENDER_LUT, index.or(weights.shl::<11>()))
}

struct BlendInputs<V> {
    pixel: Color<V>,
    memory: Color<V>,
    fog: Color<V>,
    blend: Color<V>,
    shade_alpha: V,
}

impl<V: Lanes> BlendInputs<V> {
    #[inline(always)]
    fn pick(&self, mode: u8) -> Color<V> {
        match mode {
            0 => self.pixel,
            1 => self.memory,
            2 => self.blend,
            _ => self.fog,
        }
    }

    /// The two colours times their weights (without alpha), and the weights.
    #[inline(always)]
    fn weighted(&self, modes: [u8; 4], blend_shift: (V, V)) -> (Color<V>, Color<V>, V, V) {
        let byte = V::splat(0xFF);
        let a0 = match modes[1] {
            0 => self.pixel.alpha(),
            1 => self.fog.alpha(),
            2 => self.shade_alpha,
            _ => V::zero(),
        };
        let a1 = match modes[3] {
            0 => a0.xor(byte),
            1 => self.memory.alpha(),
            2 => byte,
            _ => V::zero(),
        };
        let (mut a0, mut a1) = (a0.srl::<3>(), a1.srl::<3>());
        if modes[3] == 1 {
            a0 = a0.srl_by(blend_shift.0).and(V::splat(0x3C));
            a1 = a1.srl_by(blend_shift.1).or(V::splat(3));
        }
        let first = self.pick(modes[0]).times(a0);
        let second = self.pick(modes[2]).times(a1.add(V::splat(1)));
        (first, second, a0, a1)
    }
}

/// The number of covered samples of the pixels `x..x + 8`, and the first
/// covered one (a negative number if there are none).
#[inline(always)]
fn compute_coverage<V: Lanes>(span: &SpanSetup, x: i32) -> (V, V) {
    let start = V::new([0, 8, 16, 24, 32, 40, 48, 56]).add(V::splat(x << 3));
    let mut count = V::zero();
    let mut bits = V::zero();
    // The samples in the order of their bits: line and offset
    for (n, (line, offset)) in [
        (0, 0),
        (0, 4),
        (1, 2),
        (1, 6),
        (2, 0),
        (2, 4),
        (3, 2),
        (3, 6),
    ]
    .into_iter()
    .enumerate()
    {
        let sample = start.add(V::splat(offset));
        let right = V::splat(span.xright[line]).gt(sample);
        let covered = right.without(V::splat(span.xleft[line]).gt(sample));
        count = count.sub(covered);
        bits = bits.or(covered.and(V::splat(1 << n)));
    }
    let lowest = bits.and(V::zero().sub(bits));
    (count, lowest.highest_bit())
}

/// The alpha of a clamped colour as 0..=256.
#[inline(always)]
fn expand_alpha<V: Lanes>(ba: V) -> V {
    let alpha = ba.srl::<16>();
    alpha.add(alpha.add(V::splat(1)).srl::<8>())
}

#[inline(always)]
fn times_coverage<V: Lanes>(alpha: V, coverage: V) -> V {
    let product = alpha.mul_add16(coverage);
    product.add(V::splat(4)).srl::<3>()
}

#[inline(always)]
fn rgb_dither<V: Lanes>(colors: V, dither: V) -> V {
    let low = colors.and(V::splat(0x7_0007));
    let up = colors.and(V::splat(0xF8_00F8)).add16(V::splat(0x8_0008));
    let up = up.min16(V::splat(0xFF_00FF));
    low.gt16(dither).select(up, colors)
}

#[inline(always)]
fn clamp_z<V: Lanes>(z: V) -> V {
    let center = V::splat(1 << 17);
    let z = z.sub(center).shl::<13>().sra::<13>().add(center);
    z.clamp(0, 0x3_FFFF)
}

#[inline(always)]
fn z_decompress<V: Lanes>(z: V) -> V {
    let exponent = z.srl::<11>();
    let mantissa = z.and(V::splat(0x7FF));
    let shift = V::splat(6).sub(exponent).max(V::zero());
    let all = V::splat(0x4_0000);
    mantissa.shl_by(shift).add(all.sub(all.srl_by(exponent)))
}

#[inline(always)]
fn z_compress<V: Lanes>(z: V) -> V {
    let inverse = V::splat(0x3_FFFF).sub(z).max(V::splat(1));
    let exponent = V::splat(17).sub(inverse.highest_bit()).clamp(0, 7);
    let shift = V::splat(6).sub(exponent).max(V::zero());
    let mantissa = z.srl_by(shift).and(V::splat(0x7FF));
    exponent.shl::<11>().add(mantissa)
}

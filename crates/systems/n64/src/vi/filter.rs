//! What the VI does to the picture on its way from RDRAM to the television.
//!
//! - **Anti-aliasing**: a pixel that a triangle covers only in part is mixed
//!   with its neighbours, as much as the coverage that the RDP left in memory
//!   says.
//! - **Dither filter**: takes away the pattern that the RDP makes to show more
//!   colours than 16 bits can hold.
//! - **Divot filter**: the middle one of three pixels, where edges leave holes.
//! - **Scaling** to the resolution of the television, with the pixels in
//!   between mixed.
//! - **Gamma** and noise on the lowest bits.
//!
//! Ported from parallel-rdp (`extract_vram.comp`, `vi_fetch.frag`,
//! `vi_divot.frag`, `vi_scale.frag`, MIT, see `packaging/licenses/third-party.txt`),
//! which also decides what the odd cases do. The results are the same bit for
//! bit.

use std::sync::LazyLock;

/// A pixel that is covered in full.
const FULL: u8 = 7;

/// How many pixels the filters look to the left and the right.
pub(super) const MARGIN: usize = 3;

/// What `VI_STATUS` asks for.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Look {
    pub bytes_per_pixel: usize,
    /// Mix pixels at edges, by their coverage.
    pub antialias: bool,
    pub undither: bool,
    pub divot: bool,
    /// Mix neighbours when scaling. Otherwise the nearest pixel is shown.
    pub smooth: bool,
    pub gamma: bool,
    pub gamma_noise: bool,
}

impl Look {
    /// From `VI_STATUS`. Without `filters` only what belongs to the colours
    /// is left, and without `noise` a picture that stays the same looks the
    /// same. `None` if there is no picture.
    pub fn new(status: u32, filters: bool, noise: bool) -> Option<Self> {
        let bit = |n: u32| status >> n & 1 != 0;
        let mode = status >> 8 & 3;
        Some(Self {
            bytes_per_pixel: match status & 3 {
                2 => 2,
                3 => 4,
                _ => return None,
            },
            antialias: filters && mode < 2,
            undither: filters && bit(16),
            divot: filters && bit(4),
            smooth: filters && mode < 3,
            gamma: bit(3),
            gamma_noise: filters && noise && bit(2),
        })
    }

    /// Whether a line depends on the ones above and below.
    pub fn looks_around(&self) -> bool {
        self.antialias || self.undither
    }
}

/// A line of pixels: red, green and blue, and the coverage.
#[derive(Clone, Default)]
pub(super) struct Pixels {
    colors: [Vec<u8>; 3],
    coverage: Vec<u8>,
}

impl Pixels {
    fn channels(&mut self) -> impl Iterator<Item = &mut Vec<u8>> {
        self.colors.iter_mut().chain([&mut self.coverage])
    }

    /// Read `len` pixels. The first `missing` ones are not in RDRAM, and
    /// neither are those after the end of `bytes`: nothing covers them.
    pub fn read(&mut self, look: Look, len: usize, missing: usize, bytes: &[u8], hidden: &[u8]) {
        for channel in self.channels() {
            channel.clear();
            channel.resize(len, 0);
        }
        let [r, g, b] = &mut self.colors;
        let out = r.iter_mut().zip(g).zip(b).zip(&mut self.coverage);
        let out = out.skip(missing).map(|(((r, g), b), a)| [r, g, b, a]);
        if look.bytes_per_pixel == 2 {
            let pixels = bytes.as_chunks::<2>().0.iter().zip(hidden);
            for (out, (&pixel, hidden)) in out.zip(pixels) {
                let p = u16::from_be_bytes(pixel);
                let five = |shift: u32| (p >> shift << 3) as u8;
                let [r, g, b, a] = out;
                (*r, *g, *b) = (five(11), five(6), five(1));
                *a = ((p & 1) << 2) as u8 | hidden;
            }
        } else {
            for (out, pixel) in out.zip(bytes.as_chunks::<4>().0) {
                let [r, g, b, a] = out;
                (*r, *g, *b, *a) = (pixel[0], pixel[1], pixel[2], pixel[3] >> 5);
            }
        }
        if !look.antialias {
            self.coverage.fill(FULL);
        }
    }

    /// Filter the line `mid`, which is between `up` and `down`. The first and
    /// last [`MARGIN`] pixels of the result are of no use.
    ///
    /// The VI cannot read the line below when it shows a line for the second
    /// time and the next one for the first, and uses the pixels to the sides
    /// twice (`down` is `None`).
    pub fn filter(&mut self, look: Look, [up, mid]: [&Self; 2], down: Option<&Self>) {
        let len = mid.coverage.len();
        self.clone_from(mid);
        if look.looks_around() && len > 4 {
            for (channel, out) in self.colors.iter_mut().enumerate() {
                edges_and_dither(
                    out,
                    look.undither,
                    [up, mid].map(|line| (&line.colors[channel][..], &line.coverage[..])),
                    down.map(|line| (&line.colors[channel][..], &line.coverage[..])),
                );
            }
        }
        if look.divot && look.antialias && len > 2 {
            for color in &mut self.colors {
                divot(color, &self.coverage);
            }
        }
    }

    /// Become the line `a` with `part` / 32 of `b`.
    pub fn mix(&mut self, a: &Self, b: &Self, part: u8) {
        for (i, out) in self.colors.iter_mut().enumerate() {
            out.clear();
            let pairs = a.colors[i].iter().zip(&b.colors[i]);
            out.extend(pairs.map(|(&a, &b)| mix(a, b, part)));
        }
    }

    /// Scale to the places of `out`, which are `step` apart from `x` on
    /// (22.10 fixed point).
    pub fn scale(&self, look: Look, x: u32, step: u32, out: &mut [u32], noise: Noise) {
        let last = self.colors[0].len() - 2;
        for (n, out) in (0..).step_by(LANES).zip(out.chunks_mut(LANES)) {
            let x: [u32; LANES] = std::array::from_fn(|i| x + step * (n + i as u32));
            // Lanes after the end of `out` are of no use.
            let at = x.map(|x| (x as usize >> 10).min(last));
            let part = each(|i| (x[i] >> 5) as u8 & 31);
            let mut rgb = self.colors.each_ref().map(|color| {
                let near = each(|i| color[at[i]]);
                if !look.smooth {
                    return near;
                }
                let next = each(|i| color[at[i] + 1]);
                each(|i| mix(near[i], next[i], part[i]))
            });
            if look.gamma || look.gamma_noise {
                let noise = match look.gamma_noise {
                    true => noise.at(n),
                    false => [0; LANES],
                };
                rgb = gamma(look, rgb, noise);
            }
            let [r, g, b] = rgb.map(|color| color.map(u32::from));
            let pixels: [u32; LANES] =
                std::array::from_fn(|i| 0xFF00_0000 | r[i] << 16 | g[i] << 8 | b[i]);
            out.copy_from_slice(&pixels[..out.len()]);
        }
    }
}

/// `a` with `part` / 32 of `b`.
#[inline(always)]
fn mix(a: u8, b: u8, part: u8) -> u8 {
    let (a, b) = (i16::from(a), i16::from(b));
    (a + (((b - a) * i16::from(part) + 16) >> 5)) as u8
}

/// The colour and the coverage of a line.
type Channel<'a> = (&'a [u8], &'a [u8]);

/// This many pixels at a time: as many as the smallest vectors that all
/// computers of a kind have can hold.
const LANES: usize = 16;
type Lanes = [u8; LANES];

#[inline(always)]
fn lanes(line: &[u8], start: usize) -> Lanes {
    *line[start..].first_chunk().unwrap()
}

/// Do the same for all lanes. A loop as short as this becomes one or a few
/// vector instructions.
#[inline(always)]
fn each(f: impl Fn(usize) -> u8) -> Lanes {
    let mut out = [0; LANES];
    for (i, out) in out.iter_mut().enumerate() {
        *out = f(i);
    }
    out
}

/// Anti-aliasing where the coverage is not full and the dither filter
/// elsewhere, for all pixels but the two at each end.
#[inline(never)]
fn edges_and_dither(
    out: &mut [u8],
    undither: bool,
    [up, mid]: [Channel; 2],
    down: Option<Channel>,
) {
    let end = out.len() - 2;
    if end - 2 < LANES {
        // Too short for a vector: the same with more pixels at the end.
        let longer = |line: &[u8]| {
            let mut all = [0; LANES + 4];
            all[..line.len()].copy_from_slice(line);
            all
        };
        let [up, mid] = [up, mid].map(|(a, b)| (longer(a), longer(b)));
        let down = down.map(|(a, b)| (longer(a), longer(b)));
        let filtered = some_edges_and_dither(
            2,
            undither,
            [&up, &mid].map(|(a, b)| (&a[..], &b[..])),
            down.as_ref().map(|(a, b)| (&a[..], &b[..])),
        );
        out[2..end].copy_from_slice(&filtered[..end - 2]);
        return;
    }
    let mut start = 2;
    loop {
        let filtered = some_edges_and_dither(start, undither, [up, mid], down);
        out[start..][..LANES].copy_from_slice(&filtered);
        if start + LANES == end {
            return;
        }
        // The last ones may be done twice.
        start = (start + LANES).min(end - LANES);
    }
}

/// [`edges_and_dither`] for the pixels from `start` on.
#[inline(always)]
fn some_edges_and_dither(
    start: usize,
    undither: bool,
    [up, mid]: [Channel; 2],
    down: Option<Channel>,
) -> Lanes {
    let (m, coverage) = (lanes(mid.0, start), lanes(mid.1, start));
    let is_full = coverage == [FULL; LANES];
    let plain = if undither {
        dither(start, m, up.0, mid.0, down.map(|down| down.0))
    } else {
        m
    };
    if is_full {
        return plain;
    }
    let edge = edges(start, m, coverage, [up, mid], down);
    each(|i| {
        if coverage[i] == FULL {
            plain[i]
        } else {
            edge[i]
        }
    })
}

/// One step towards each neighbour that differs.
#[inline(always)]
fn dither(start: usize, m: Lanes, up: &[u8], mid: &[u8], down: Option<&[u8]>) -> Lanes {
    let mut sum = each(|i| m[i] & 0xF8);
    let mut add = |line: &[u8], start: usize| {
        let c = lanes(line, start);
        sum = each(|i| {
            let (c, five) = (c[i] & 0xF8, m[i] & 0xF8);
            sum[i]
                .wrapping_add(u8::from(c > five))
                .wrapping_sub(u8::from(c < five))
        });
    };
    for x in [start - 1, start, start + 1] {
        add(up, x);
    }
    add(mid, start - 1);
    add(mid, start + 1);
    match down {
        Some(down) => {
            for x in [start - 1, start, start + 1] {
                add(down, x);
            }
        }
        None => {
            add(mid, start - 1);
            add(mid, start + 1);
        }
    }
    sum
}

/// Mix with the second lowest and the second highest of the pixel itself
/// (twice) and its neighbours with full coverage.
#[inline(always)]
fn edges(
    start: usize,
    m: Lanes,
    coverage: Lanes,
    [up, mid]: [Channel; 2],
    down: Option<Channel>,
) -> Lanes {
    let (mut lo, mut hi, mut second_lo, mut second_hi) = (m, m, m, m);
    let sides = [(mid, start - 2), (mid, start + 2)];
    let below = down.map_or(sides, |down| [(down, start - 1), (down, start + 1)]);
    for (line, x) in [
        (up, start - 1),
        (up, start + 1),
        sides[0],
        sides[1],
        below[0],
        below[1],
    ] {
        let (color, coverage) = (lanes(line.0, x), lanes(line.1, x));
        let c = each(|i| if coverage[i] == FULL { color[i] } else { m[i] });
        second_lo = each(|i| second_lo[i].min(c[i].max(lo[i])));
        second_hi = each(|i| second_hi[i].max(c[i].min(hi[i])));
        lo = each(|i| lo[i].min(c[i]));
        hi = each(|i| hi[i].max(c[i]));
    }
    each(|i| {
        let around = i16::from(second_lo[i]) + i16::from(second_hi[i]) - 2 * i16::from(m[i]);
        let missing = i16::from(FULL) - i16::from(coverage[i]);
        m[i].wrapping_add(((around * missing + 4) >> 3) as u8)
    })
}

/// The middle one of three pixels, unless all are covered in full.
#[inline(never)]
fn divot(color: &mut [u8], coverage: &[u8]) {
    let source = color.to_owned();
    let len = color.len() - 2;
    let out = &mut color[1..][..len];
    let (a, b, c) = (&source[..len], &source[1..][..len], &source[2..][..len]);
    let covered = (
        &coverage[..len],
        &coverage[1..][..len],
        &coverage[2..][..len],
    );
    for i in 0..len {
        let middle = a[i].min(b[i]).max(a[i].max(b[i]).min(c[i]));
        let all = covered.0[i] & covered.1[i] & covered.2[i];
        out[i] = if all == FULL { b[i] } else { middle };
    }
}

/// Noise of a line. The console has a generator of its own, which nobody can
/// predict; this one only has to be as even.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
pub(super) struct Noise {
    pub line: u32,
    pub field: u32,
    /// Places before the first one that is shown
    pub skip: u32,
}

impl Noise {
    /// Sixteen bits each for places of the line.
    #[inline(always)]
    fn at(self, x: u32) -> [u32; LANES] {
        let x = x + self.skip;
        std::array::from_fn(|i| crate::rdp::noise(x + i as u32, self.line, self.field))
    }
}

#[inline(always)]
fn gamma(look: Look, [r, g, b]: [Lanes; 3], noise: [u32; LANES]) -> [Lanes; 3] {
    if !look.gamma {
        let brighter =
            |color: Lanes, bit: u32| each(|i| color[i].saturating_add((noise[i] >> bit) as u8 & 1));
        return [brighter(r, 0), brighter(g, 1), brighter(b, 2)];
    }
    let table = &*GAMMA;
    let light = |color: Lanes, noise: [u32; LANES]| {
        each(|i| table[(usize::from(color[i]) << 6) + (noise[i] & 0x3F) as usize])
    };
    [
        light(r, noise),
        light(g, noise.map(|noise| noise >> 6)),
        light(b, noise.map(|noise| noise >> 9 & 0x38 | noise & 7)),
    ]
}

/// Twice the square root, of colours with six bits more.
static GAMMA: LazyLock<Vec<u8>> =
    LazyLock::new(|| (0u32..256 << 6).map(|c| 2 * c.isqrt() as u8).collect());

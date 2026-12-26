//! Random primitives in random modes, drawn eight pixels at a time and one
//! by one.
//!
//! `RASTER_FUZZ=first..last cargo test -p emu_n64 raster::fuzz` runs the
//! programs with these numbers instead of the few of a normal test.

use super::*;
use crate::random::{chosen, Rng};

const RAM: usize = 1 << 17;

/// Lines (in quarters) and columns that primitives are in.
const LINES: u32 = 4 * 72;
const COLUMNS: u32 = 90;

/// Commands that set the state for a few primitives.
struct Artist {
    rng: Rng,
    commands: Vec<Vec<u32>>,
    /// The tiles have texels that can use a palette.
    small_texels: bool,
}

impl Artist {
    fn command(&mut self, id: u32, w0: u32, w1: u32) {
        self.commands.push(vec![id << 24 | (w0 & 0xFF_FFFF), w1]);
    }

    /// Bit `n` with a chance of so many percent.
    fn bit(&mut self, n: u32, percent: u32) -> u32 {
        u32::from(self.rng.chance(percent)) << n
    }

    fn images(&mut self) {
        let rng = &mut self.rng;
        let width = rng.pick(&[64, 64, 80, 128, 33, 61, 7]);
        let format = match rng.below(20) {
            0 => 1 << 19,
            1 => 3 << 21 | 2 << 19,
            2..=7 => 3 << 19,
            _ => 2 << 19,
        };
        let color = rng.below(0x400) << 3 | rng.pick(&[0, 0, 0, 4, 2, 6]);
        let depth = match rng.below(40) {
            0 => color,
            1 => color + 2 * width * rng.below(20),
            2 => RAM as u32 - 0x1000,
            _ => 0x1_0000 | rng.below(0x400) << 3 | rng.pick(&[0, 0, 2]),
        };
        let edges = [0, 0, 1, 7, 20, 41].map(|x| 4 * x + rng.pick(&[0, 0, 1, 3]));
        let (left, top) = (rng.pick(&edges), rng.pick(&edges));
        let right = rng.pick(&[4 * width, 4 * width, 4 * width - 5, 2 * width, 1000]);
        let bottom = rng.pick(&[LINES, LINES, LINES - 30, 101]);
        let field = rng.pick(&[0, 0, 0, 0, 2, 3]) << 24;
        self.command(0x3F, format | (width - 1), color);
        self.command(0x3E, 0, depth);
        self.command(0x2D, left << 12 | top, field | right << 12 | bottom);
    }

    fn modes(&mut self) {
        let two_cycles = self.rng.chance(50);
        let fill = self.rng.chance(8);
        let cycle = if fill { 3 } else { u32::from(two_cycles) };
        let mut dither = || match self.rng.below(40) {
            0 => 2,
            n => [0, 1, 3][n as usize % 3],
        };
        let dither = dither() << 2 | dither();
        let high = cycle << 20
            | self.bit(19, 70)
            | self.bit(18, 25)
            | self.bit(17, 25)
            | self.bit(16, 50)
            | self.bit(15, if self.small_texels { 60 } else { 3 })
            | self.bit(14, 40)
            | self.bit(13, 70)
            | self.bit(12, 3)
            | self.bit(11, 98)
            | self.bit(10, 98)
            | self.bit(9, 3)
            | dither << 4;
        let low = self.rng.word() & 0xFFFF_0F00
            | self.bit(14, 40)
            | self.bit(13, 30)
            | self.bit(12, 30)
            | self.bit(7, 20)
            | self.bit(6, 70)
            | self.bit(5, 60)
            | self.bit(4, 70)
            | self.bit(3, 70)
            | self.bit(2, 20)
            | self.bit(1, 3)
            | self.bit(0, 40);
        self.command(0x2F, high, low);

        // The first cycle seldom has the colour of the pixel before, nor
        // noise, nor (where there is no second one) the next pixel's texel.
        let rare = self.rng.chance(5);
        let mut select = |bits: u32, seldom: &[u32]| loop {
            let selector = self.rng.below(1 << bits);
            if rare || !seldom.contains(&selector) {
                break selector;
            }
        };
        let mut cycle = |first: bool, alone: bool| {
            let seldom: &[u32] = match (first, alone) {
                (_, true) => &[0, 2],
                (true, _) => &[0],
                _ => &[],
            };
            let with = |more: &[u32]| [seldom, more].concat();
            let combined_alpha: &[u32] = if first || alone { &[7, 9] } else { &[] };
            let rgb = [
                select(4, &with(&[7])),
                select(4, seldom),
                select(5, &with(combined_alpha)),
                select(3, seldom),
            ];
            let alpha = [
                select(3, seldom),
                select(3, seldom),
                select(3, &[2]),
                select(3, seldom),
            ];
            (rgb, alpha)
        };
        let (a, b) = (cycle(true, false), cycle(false, !two_cycles));
        let high = a.0[0] << 20 | a.0[2] << 15 | a.1[0] << 12 | a.1[2] << 9 | b.0[0] << 5 | b.0[2];
        let low = a.0[1] << 28
            | b.0[1] << 24
            | b.1[0] << 21
            | b.1[2] << 18
            | a.0[3] << 15
            | a.1[1] << 12
            | a.1[3] << 9
            | b.0[3] << 6
            | b.1[1] << 3
            | b.1[3];
        self.command(0x3C, high, low);
    }

    fn tiles(&mut self) {
        let format = self.rng.pick(&[0, 0, 0, 2, 2, 2, 3, 3, 3, 4, 4, 4, 1, 6]);
        let kind = format << 2 | self.rng.below(4);
        self.small_texels = kind & 2 == 0;
        let alike = self.rng.chance(90);
        // Detail textures are often of another kind.
        let detail = self.rng.chance(30);
        let detail = detail.then(|| self.rng.pick(&[0, 0, 2, 7]));
        for tile in 0..8 {
            let rng = &mut self.rng;
            let kind = match alike && detail != Some(tile) {
                true => kind,
                false => rng.below(32),
            };
            let line = rng.pick(&[1, 2, 4, 8, 8, 16, 33, 511]);
            let offset = rng.pick(&[0, 0, 64, 256]) + rng.below(32);
            let shift = |rng: &mut Rng| match rng.below(3) {
                0 => rng.below(16),
                _ => 0,
            };
            let mask = |rng: &mut Rng| rng.pick(&[0, 1, 3, 4, 5, 5, 6, 6, 8, 10, 13]);
            let wrap = rng.word() & 0x00FC_0300
                | shift(rng) << 10
                | mask(rng) << 14
                | shift(rng)
                | mask(rng) << 4;
            self.command(0x35, kind << 19 | line << 9 | offset, tile << 24 | wrap);
            let rng = &mut self.rng;
            let low = [0, 0].map(|_| rng.pick(&[0, 0, 0, 2, 40, 1000]));
            let high = low.map(|v| (v + rng.pick(&[60, 62, 124, 126, 252, 1020, 3, 4000])) & 0xFFF);
            self.command(
                0x32,
                low[0] << 12 | low[1],
                tile << 24 | high[0] << 12 | high[1],
            );
        }
    }

    fn colors(&mut self) {
        for id in [0x37, 0x38, 0x39, 0x3A, 0x3B, 0x2A, 0x2B, 0x2C] {
            let (high, low) = (self.rng.word(), self.rng.word());
            self.command(id, high, low);
        }
        let dz = self.rng.pick(&[0, 1, 0x10, 0x3FF, 0x8000, 0xFFFF]);
        let z = self.rng.word() & 0xFFFF_0000;
        self.command(0x2E, 0, z | dz);
    }

    /// Values and three steps for each of four components, as commands have
    /// them.
    fn coefficients(&mut self, start: [i32; 4], steps: &[u32]) -> [u32; 16] {
        let shift = self.rng.pick(steps);
        let mut step = || [0; 4].map(|_| self.rng.word() as i32 >> shift);
        let (dx, de, dy) = (step(), step(), step());
        let whole = |v: i32| v as u32 >> 16;
        let part = |v: i32| v as u32 & 0xFFFF;
        let pair = |v: [i32; 4], n: usize, of: fn(i32) -> u32| of(v[n]) << 16 | of(v[n + 1]);
        let mut words = [0; 16];
        for (at, v) in [(0, start), (2, dx), (8, de), (10, dy)] {
            for n in [0, 1] {
                words[at + n] = pair(v, 2 * n, whole);
                words[at + 4 + n] = pair(v, 2 * n, part);
            }
        }
        words
    }

    fn triangle(&mut self) {
        let id = 0x08 | self.rng.below(8);
        let rng = &mut self.rng;
        let mut points = [0; 3].map(|_| {
            let y = rng.below(LINES) as i32;
            (y, i64::from(rng.below(COLUMNS << 16)) - (5 << 16))
        });
        points.sort_unstable();
        let [(y0, x0), (y1, x1), (y2, x2)] = points;
        // Slopes per line, and where the edges are at the start of a line
        let slope = |from: (i32, i64), to: (i32, i64)| match to.0 - from.0 {
            0 => 0,
            lines => (to.1 - from.1) * 4 / i64::from(lines),
        };
        let major = slope(points[0], points[2]);
        let (upper, lower) = (slope(points[0], points[1]), slope(points[1], points[2]));
        let start = |slope: i64| (x0 - slope * i64::from(y0 & 3) / 4) as u32;
        let to_the_right = x1 > x0 + major * i64::from(y1 - y0) / 4;
        let flip = to_the_right != rng.chance(5);
        let tile = rng.pick(&[0, 0, 2, 7]) | rng.pick(&[0, 1, 3, 5, 7]) << 3;
        let _ = x2;
        let mut words = vec![
            id << 24 | u32::from(flip) << 23 | tile << 16 | y2 as u32,
            (y1 as u32) << 16 | y0 as u32,
            x1 as u32,
            lower as u32,
            start(major),
            major as u32,
            start(upper),
            upper as u32,
        ];
        if id & 4 != 0 {
            let start = [0; 4].map(|_| (self.rng.word() >> 8) as i32);
            words.extend(self.coefficients(start, &[10, 12, 14, 8, 31, 0]));
        }
        if id & 2 != 0 {
            let (s, t) = (self.rng.word() as i32, self.rng.word() as i32);
            let w = match self.rng.below(10) {
                0 => self.rng.word() as i32,
                1..=3 => (self.rng.word() >> 6) as i32,
                _ => (self.rng.word() >> 1 | 1 << 29) as i32,
            };
            let closer = self.rng.pick(&[0, 0, 3, 6]);
            let start = [s >> closer, t >> closer, w, 0];
            words.extend(self.coefficients(start, &[4, 6, 8, 9, 10, 11, 12, 14]));
        }
        if id & 1 != 0 {
            let shift = self.rng.pick(&[8, 10, 12, 16, 5]);
            words.push(self.rng.word() >> 1);
            words.extend([0; 3].map(|_| (self.rng.word() as i32 >> shift) as u32));
        }
        self.commands.push(words);
    }

    fn rectangle(&mut self) {
        let rng = &mut self.rng;
        let (left, top) = (rng.below(4 * COLUMNS), rng.below(LINES));
        let (right, bottom) = (left + rng.below(200), top + rng.below(150));
        let id = rng.pick(&[0x36, 0x24, 0x25]);
        let tile = rng.below(8) << 24;
        let mut words = vec![id << 24 | right << 12 | bottom, tile | left << 12 | top];
        if id != 0x36 {
            let step = rng.pick(&[0x0400_0400, 0x1000_0400, 0xFC00_0400, 0x0200_0100]);
            words.extend([rng.word(), step]);
        }
        self.commands.push(words);
    }

    /// A few primitives, with the state for them.
    fn draw(&mut self) -> Vec<Vec<u32>> {
        self.commands.clear();
        if self.rng.chance(20) {
            self.images();
        }
        if self.rng.chance(50) {
            self.tiles();
        }
        self.modes();
        if self.rng.chance(50) {
            self.colors();
        }
        for _ in 0..3 {
            match self.rng.below(5) {
                0 => self.rectangle(),
                _ => self.triangle(),
            }
        }
        std::mem::take(&mut self.commands)
    }
}

/// Draw program `seed` in several ways. Returns the numbers of primitives,
/// and of those that were drawn eight pixels at a time.
fn run(seed: u64, ways: &[Drawing]) -> (u32, u32) {
    let mut rng = Rng(seed);
    let mut picture = vec![0; RAM];
    let mut hidden = HiddenRam::new(RAM / 2);
    let mut tmem = Tmem::new();
    tmem.words.fill_with(|| rng.word() as u16);
    // Half of the depths are the most distant one.
    for (n, word) in picture.as_chunks_mut().0.iter_mut().enumerate() {
        let far = n >= 0x8000 && n >> 5 & 1 != 0;
        let value = if far { 0xFFFC } else { rng.word() as u16 };
        *word = value.to_be_bytes();
        hidden[n] = (rng.word() & 3) as u8;
    }
    let mut canvases: Vec<(Renderer, Vec<u8>)> = ways
        .iter()
        .map(|&drawing| {
            let mut r = Renderer::new();
            (r.drawing, r.tmem, r.hidden_rdram) = (drawing, tmem.clone(), hidden.copy());
            (r, picture.clone())
        })
        .collect();
    let mut artist = Artist {
        rng,
        commands: Vec::new(),
        small_texels: false,
    };
    artist.images();
    artist.tiles();
    artist.colors();
    let start = std::mem::take(&mut artist.commands);
    let (mut primitives, before) = (0, batch::TAKEN.get());
    for step in 0..12 {
        let mut commands = artist.draw();
        if step == 0 {
            commands.splice(0..0, start.iter().cloned());
        }
        for w in commands {
            let id = w[0] >> 24;
            for (r, picture) in &mut canvases {
                r.execute(id, &w, picture);
            }
            if !Renderer::is_draw(id) {
                continue;
            }
            primitives += 1;
            let ((r, picture), others) = canvases.split_first().expect("several ways");
            for (other, its_picture) in others {
                let same =
                    picture == its_picture && r.hidden_rdram.bytes() == other.hidden_rdram.bytes();
                assert!(
                    same,
                    "program {seed}, step {step}: {:?}, {w:X?}",
                    other.drawing
                );
            }
        }
    }
    let ways = ways.len() as u32 - 1;
    (primitives, (batch::TAKEN.get() - before) / ways)
}

#[test]
fn all_ways_draw_the_same() {
    #[cfg(target_arch = "x86_64")]
    let fastest = is_x86_feature_detected!("avx2").then_some(Drawing::Avx2);
    #[cfg(not(target_arch = "x86_64"))]
    let fastest = None;
    let ways = [Drawing::Single, Drawing::Portable]
        .into_iter()
        .chain(fastest);
    let ways: Vec<Drawing> = ways.collect();
    let (mut all, mut taken) = (0, 0);
    for seed in chosen("RASTER_FUZZ").unwrap_or(0..300) {
        let (primitives, batches) = run(seed, &ways);
        all += primitives;
        taken += batches;
    }
    // Otherwise this test compares nothing.
    assert!(taken * 3 > all, "{taken} of {all} primitives");
}

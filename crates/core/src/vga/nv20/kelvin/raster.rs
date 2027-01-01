//! Finds the pixels of triangles and draws them, with several threads if it is worth it

use super::output::{load, store, ColorFormat, Output};
use super::shader::Shader;
use super::texture::Blocks;
use super::{Registers, Vertex, COLOR, FOG, TEXTURE};
use crate::vga::nv20::graph::Refused;
use crate::vga::nv20::memory::{DmaObject, Memory};
use crate::vga::nv20::two_d::swizzle;
use std::cell::RefCell;
use std::ops::Range;
use std::sync::Mutex;

/// Places between two pixels that a vertex can have
pub(super) const SUBPIXELS: i64 = 16;
/// In these places, more than any that is left after clipping
const FAR_AWAY: f64 = 1e6;
/// Most threads that draw
const MOST_THREADS: usize = 6;
/// Less work than this is done faster by one thread: pixels, and three more for each that is
/// read from a texture.
const LITTLE_WORK: i64 = 20_000;
/// Triangles that wait at most
const MOST_SHAPES: usize = 10_000;

/// The numbers that are interpolated, all divided by W: one, the colors, the texture
/// coordinates and the distance for the fog
pub(super) const NUMBERS: usize = 26;
pub(super) const COLORS: usize = 1;
pub(super) const TEXTURES: usize = 9;
pub(super) const DISTANCE: usize = 25;
pub(super) type Numbers = [f32; NUMBERS];

/// A number with 32 bits after the point. The graphics card of the computer calculates with
/// the same, so that it gives the same depth to the last bit.
pub(super) fn fixed(v: f64) -> i64 {
    (v * 4_294_967_296.0).round() as i64
}

/// A triangle on the screen
#[derive(Debug)]
pub(super) struct Shape {
    /// The rows and columns that it may be in
    pub(super) rows: Range<i32>,
    columns: Range<i32>,
    /// For each edge a number that is not negative inside: at the center of the pixel
    /// at the origin, and what is added for the next column and row
    edges: [[i64; 3]; 3],
    /// Pixel where the numbers below begin, and what the next column and row add
    pub(super) first: [i32; 2],
    pub(super) start: Numbers,
    pub(super) dx: Numbers,
    pub(super) dy: Numbers,
    /// The same for the depth, as [`fixed`] numbers
    pub(super) depth: [i64; 3],
}

impl Shape {
    /// None if it covers no pixel. `offset` has the factor for the slope and the units
    /// that are added to the depth. Vertices are clipped near the screen before, so one
    /// that is far away has lost its place to rounding.
    pub(super) fn new(vertices: [&Vertex; 3], offset: [f32; 2]) -> Option<Self> {
        let place = |v: &Vertex, i: usize| {
            let v = v[i] as f64 / v[3] as f64 * SUBPIXELS as f64;
            (v.abs() < FAR_AWAY).then_some(v.round() as i64)
        };
        let mut points = [[0; 2]; 3];
        for (point, v) in points.iter_mut().zip(vertices) {
            *point = [place(v, 0)?, place(v, 1)?];
        }
        let [a, b, c] = points;
        let area = (b[0] - a[0]) * (c[1] - a[1]) - (c[0] - a[0]) * (b[1] - a[1]);
        if area == 0 {
            return None;
        }
        // Clockwise on the screen
        let order = if area > 0 { [0, 1, 2] } else { [0, 2, 1] };
        let edges = [0, 1, 2].map(|i| {
            let (from, to) = (points[order[i]], points[order[(i + 1) % 3]]);
            let way = [to[0] - from[0], to[1] - from[1]];
            // A pixel on an edge belongs to the triangle below it or to its right.
            let is_owned = way[1] < 0 || way[1] == 0 && way[0] > 0;
            let half = SUBPIXELS / 2;
            let start = way[0] * (half - from[1]) - way[1] * (half - from[0]);
            [
                start - !is_owned as i64,
                -way[1] * SUBPIXELS,
                way[0] * SUBPIXELS,
            ]
        });
        let range = |i: usize| {
            let least = points.iter().map(|p| p[i]).min().unwrap_or(0);
            let most = points.iter().map(|p| p[i]).max().unwrap_or(0);
            let first = least.div_euclid(SUBPIXELS).max(0) as i32;
            first..(most.div_euclid(SUBPIXELS) + 1).max(0) as i32
        };
        let (columns, rows) = (range(0), range(1));
        if columns.is_empty() || rows.is_empty() {
            return None;
        }

        // Steps of a number along the two sides give those along rows and columns.
        let scale = SUBPIXELS as f64;
        let way = |to: [i64; 2]| [0, 1].map(|i| (to[i] - a[i]) as f64 / scale);
        let (ab, ac) = (way(b), way(c));
        let determinant = area as f64 / (scale * scale);
        let first = [columns.start, rows.start];
        let from = [0, 1].map(|i| first[i] as f64 + 0.5 - a[i] as f64 / scale);
        let plane = |v: [f64; 3]| {
            let (b, c) = (v[1] - v[0], v[2] - v[0]);
            let dx = (b * ac[1] - c * ab[1]) / determinant;
            let dy = (c * ab[0] - b * ac[0]) / determinant;
            [v[0] + dx * from[0] + dy * from[1], dx, dy]
        };
        let over_w = vertices.map(|v| 1.0 / v[3] as f64);
        let [mut start, mut dx, mut dy] = [[0.0; NUMBERS]; 3];
        for i in 0..NUMBERS {
            let v = match i {
                0 => over_w,
                _ => {
                    let source = match i {
                        1..=8 => COLOR + i - COLORS,
                        9..=24 => TEXTURE + i - TEXTURES,
                        _ => FOG,
                    };
                    [0, 1, 2].map(|n| vertices[n][source] as f64 * over_w[n])
                }
            };
            let [at, x, y] = plane(v);
            (start[i], dx[i], dy[i]) = (at as f32, x as f32, y as f32);
        }
        let mut depth = plane([0, 1, 2].map(|n| vertices[n][2] as f64 * over_w[n]));
        let slope = depth[1].abs().max(depth[2].abs());
        depth[0] += slope * offset[0] as f64 + offset[1] as f64;
        Some(Self {
            rows,
            columns,
            edges,
            first,
            start,
            dx,
            dy,
            depth: depth.map(fixed),
        })
    }

    /// The columns of a row that are inside
    pub(super) fn span(&self, y: i32) -> Range<i32> {
        let (mut start, mut end) = (self.columns.start as i64, self.columns.end as i64);
        for [at, dx, dy] in self.edges {
            let v = at + dy * y as i64;
            if dx > 0 {
                start = start.max(-v.div_euclid(dx));
            } else if dx < 0 {
                end = end.min(v.div_euclid(-dx) + 1);
            } else if v < 0 {
                return 0..0;
            }
        }
        start as i32..end.max(start) as i32
    }

    /// About how many pixels it has
    fn size(&self) -> i64 {
        self.rows.len() as i64 * self.columns.len() as i64 / 2
    }
}

/// The parts of the picture that are drawn: ranges of columns for ranges of rows
#[derive(Debug)]
pub(super) struct Clip {
    pub(super) rows: Range<i32>,
    pub(super) columns: Vec<Range<i32>>,
}

/// Work out what is inside one of the eight rectangles, or outside all of them. No
/// pixel may be there twice.
fn clips(r: &Registers, width: [i32; 2], height: [i32; 2]) -> Vec<Clip> {
    let sides = |method: usize| {
        let v = r.get(method);
        (v & 0xFFF) as i32..(v >> 16 & 0xFFF) as i32 + 1
    };
    let rectangles: Vec<_> = (0..8)
        .map(|i| (sides(0x2C0 + i * 4), sides(0x2E0 + i * 4)))
        .collect();
    let is_outside = r.get(0x2B4) & 1 != 0;
    let mut borders = height.to_vec();
    for (_, rows) in &rectangles {
        borders.extend([rows.start, rows.end].map(|y| y.clamp(height[0], height[1])));
    }
    borders.sort_unstable();
    borders.dedup();
    let mut result = Vec::new();
    for rows in borders.windows(2) {
        let mut columns: Vec<_> = rectangles
            .iter()
            .filter(|(_, r)| r.contains(&rows[0]))
            .map(|(columns, _)| columns.clone())
            .collect();
        columns.sort_unstable_by_key(|columns| columns.start);
        // Where the next range may begin
        let mut at = width[0];
        let mut kept = Vec::new();
        for Range { start, end } in columns {
            let part = if is_outside {
                at..start
            } else {
                start.max(at)..end
            };
            kept.push(part.start..part.end.min(width[1]));
            at = at.max(end);
        }
        if is_outside {
            kept.push(at..width[1]);
        }
        kept.retain(|part| !part.is_empty());
        if !kept.is_empty() {
            result.push(Clip {
                rows: rows[0]..rows[1],
                columns: kept,
            });
        }
    }
    result
}

/// Where the pixels of a surface are
#[derive(Debug, Clone, Copy)]
pub(super) struct Layout {
    pub(super) pitch: usize,
    /// Bytes for a pixel
    pub(super) size: usize,
    /// Logarithms of width and height if the bits of X and Y alternate
    pub(super) swizzle: Option<(u32, u32)>,
}

impl Layout {
    /// Offset and length of some rows of a surface. All of it if it is swizzled.
    fn place(&self, offset: u32, rows: &Range<i32>, width: i32) -> (u32, usize) {
        match self.swizzle {
            Some((w, h)) => (offset, self.size << (w + h)),
            None => (
                offset.wrapping_add((rows.start as usize * self.pitch) as u32),
                (rows.len() - 1) * self.pitch + width as usize * self.size,
            ),
        }
    }

    /// The row that [`Self::pixel`] wants, for a band that begins at `first`
    fn row(&self, y: i32, first: i32) -> i32 {
        y - if self.swizzle.is_some() { 0 } else { first }
    }

    /// The bytes of a pixel, from the row where a band begins
    fn pixel(&self, x: i32, row: i32) -> Range<usize> {
        let start = match self.swizzle {
            Some(logs) => swizzle(x as u32, row as u32, logs) as usize * self.size,
            None => row as usize * self.pitch + x as usize * self.size,
        };
        start..start + self.size
    }
}

/// Bytes that are drawn in, straight in the memory of the card or as a copy
struct Plane {
    object: DmaObject,
    offset: u32,
    range: Range<usize>,
    copy: Option<Vec<u8>>,
}

impl Plane {
    fn new(
        layout: Layout,
        object: DmaObject,
        offset: u32,
        rows: &Range<i32>,
        width: i32,
        memory: &mut Memory,
    ) -> Result<Self, Refused> {
        let (offset, length) = layout.place(offset, rows, width);
        let mut plane = Self {
            object,
            offset,
            range: 0..length,
            copy: None,
        };
        match memory.card_range(&object, offset, length) {
            Some(range) => plane.range = range,
            None => plane.take_copy(memory)?,
        }
        Ok(plane)
    }

    fn take_copy(&mut self, memory: &mut Memory) -> Result<(), Refused> {
        let mut bytes = vec![0; self.range.len()];
        if !memory.read(&self.object, self.offset, &mut bytes) {
            return Err(Refused::Protection);
        }
        self.range = 0..0;
        self.copy = Some(bytes);
        Ok(())
    }

    fn give_back(self, memory: &mut Memory) {
        if let Some(bytes) = self.copy {
            memory.write(&self.object, self.offset, &bytes);
        }
    }
}

/// Take two ranges out of a memory. The rest is in parts, with their addresses.
type Parts<'a> = (&'a mut [u8], &'a mut [u8], Vec<(usize, &'a [u8])>);

fn carve(memory: &mut [u8], first: Range<usize>, second: Range<usize>) -> Parts<'_> {
    let is_swapped = second.start < first.start;
    let (a, b) = if is_swapped {
        (second, first)
    } else {
        (first, second)
    };
    let (before, rest) = memory.split_at_mut(a.start);
    let (in_a, rest) = rest.split_at_mut(a.len());
    let (between, rest) = rest.split_at_mut(b.start.max(a.end) - a.end);
    let (in_b, after) = rest.split_at_mut(b.len());
    let rest = vec![
        (0, &*before),
        (a.end, &*between),
        (b.end.max(a.end), &*after),
    ];
    if is_swapped {
        (in_b, in_a, rest)
    } else {
        (in_a, in_b, rest)
    }
}

/// Some rows of the picture, for one thread
struct Band<'a> {
    rows: Range<i32>,
    color: &'a mut [u8],
    depth: &'a mut [u8],
}

thread_local! {
    /// Kept, since many small things are drawn
    static BLOCKS: RefCell<Box<Blocks>> = RefCell::new(Blocks::new());
}

#[derive(Debug, PartialEq)]
struct Target {
    /// Left and right, and top and bottom
    width: [i32; 2],
    height: [i32; 2],
    swizzle: Option<(u32, u32)>,
    pitches: [usize; 2],
    offsets: [u32; 2],
    objects: [DmaObject; 2],
    /// Formats of color and depth
    format: u32,
}

impl Target {
    fn new(r: &Registers, memory: &Memory) -> Self {
        // More than the 12 bits of the rectangles cannot be drawn.
        let sides = |v: u32| [v & 0xFFFF, (v & 0xFFFF) + (v >> 16)].map(|v| v.min(4096) as i32);
        let (width, height) = (sides(r.get(0x200)), sides(r.get(0x204)));
        let logs =
            [width, height].map(|sides| (sides[1].max(1) as u32).next_power_of_two().ilog2());
        Self {
            width,
            height,
            swizzle: (r.get(0x208) >> 8 & 0xF == 2 && logs[0] < 13 && logs[1] < 13)
                .then_some((logs[0], logs[1])),
            pitches: [r.get(0x20C) & 0xFFFF, r.get(0x20C) >> 16].map(|v| v as usize),
            offsets: [r.get(0x210), r.get(0x214)],
            objects: [0x194, 0x198].map(|method| memory.object(r.get(method))),
            format: r.get(0x208) & 0xFF,
        }
    }

    fn layout(&self, which: usize, size: usize) -> Layout {
        Layout {
            pitch: self.pitches[which],
            size,
            swizzle: self.swizzle,
        }
    }

    /// Where a plane is in the memory of the card, if it is in one piece there
    fn card_range(
        &self,
        which: usize,
        size: usize,
        is_used: bool,
        rows: &Range<i32>,
        memory: &Memory,
    ) -> Option<Range<usize>> {
        if !is_used {
            return Some(0..0);
        }
        let layout = self.layout(which, size);
        let (offset, length) = layout.place(self.offsets[which], rows, self.width[1]);
        memory.card_range(&self.objects[which], offset, length)
    }

    /// Color, or depth with `which` 1. A plane that is not used is empty.
    fn plane(
        &self,
        which: usize,
        size: usize,
        is_used: bool,
        rows: &Range<i32>,
        memory: &mut Memory,
    ) -> Result<Plane, Refused> {
        let layout = self.layout(which, size);
        if !is_used {
            return Ok(Plane {
                object: self.objects[which],
                offset: 0,
                range: 0..0,
                copy: None,
            });
        }
        let object = self.objects[which];
        Plane::new(
            layout,
            object,
            self.offsets[which],
            rows,
            self.width[1],
            memory,
        )
    }
}

/// Rows that are drawn, from those that the clips and the shapes have
fn drawn_rows(clips: &[Clip], rows: Range<i32>) -> Range<i32> {
    let start = clips.first().map_or(0, |clip| clip.rows.start);
    let end = clips.last().map_or(0, |clip| clip.rows.end);
    rows.start.max(start)..rows.end.min(end)
}

/// Set the bits of a mask in some columns of a row
fn fill(bytes: &mut [u8], layout: &Layout, row: i32, columns: Range<i32>, mask: u32, value: u32) {
    fn all<const N: usize>(row: &mut [u8], mask: [u8; N], value: [u8; N]) {
        for pixel in row.as_chunks_mut::<N>().0 {
            *pixel = std::array::from_fn(|i| pixel[i] & !mask[i] | value[i] & mask[i]);
        }
    }
    if layout.swizzle.is_some() {
        for x in columns {
            if let Some(pixel) = bytes.get_mut(layout.pixel(x, row)) {
                let old = load(pixel);
                store(pixel, old & !mask | value & mask);
            }
        }
        return;
    }
    let start = layout.pixel(columns.start, row).start;
    let Some(pixels) = bytes.get_mut(start..start + columns.len() * layout.size) else {
        return;
    };
    let (mask, value) = (mask.to_le_bytes(), value.to_le_bytes());
    match layout.size {
        1 => all(pixels, [mask[0]], [value[0]]),
        2 => all(pixels, [mask[0], mask[1]], [value[0], value[1]]),
        _ => all(pixels, mask, value),
    }
}

/// Clear a part of the buffers: bit 0 depth, 1 stencil, 4 to 7 red, green, blue, alpha
// The sources have no rectangle for this, so it is only limited by the clips.
pub(super) fn clear(r: &Registers, what: u32, memory: &mut Memory) -> Result<(), Refused> {
    let format = ColorFormat::new(r.get(0x208)).ok_or(Refused::Value)?;
    let is_short = r.get(0x208) >> 4 & 3 == 1;
    let bit = |i: u32| what >> i & 1 != 0;
    let color_mask = format.mask([bit(6), bit(5), bit(4), bit(7)]);
    let depth_mask = match (is_short, bit(0), bit(1)) {
        (true, true, _) => 0xFFFF,
        (true, ..) => 0,
        (_, depth, stencil) => (depth as u32 * 0xFFFF_FF00) | (stencil as u32 * 0xFF),
    };
    let target = Target::new(r, memory);
    let clips = clips(r, target.width, target.height);
    let rows = drawn_rows(&clips, 0..i32::MAX);
    if rows.is_empty() {
        return Ok(());
    }
    let sizes = [format.size(), if is_short { 2 } else { 4 }];
    let masks = [color_mask, depth_mask];
    let threads = memory.batch.threads;
    let place = join(
        &target,
        sizes,
        masks.map(|mask| mask != 0),
        rows,
        threads,
        memory,
    )?;
    let fill = Fill {
        clips,
        masks,
        values: [r.get(0x1D90), r.get(0x1D8C)],
    };
    // It is a lot faster than drawing.
    memory.batch.work += place.used.iter().map(Range::len).sum::<usize>() as i64 / 32;
    push(Work::Fill(fill), target, place, threads, memory);
    Ok(())
}

/// A rectangle with one value
#[derive(Debug)]
pub(super) struct Fill {
    pub(super) clips: Vec<Clip>,
    /// Bits that change, and their values, of the color and the depth
    pub(super) masks: [u32; 2],
    pub(super) values: [u32; 2],
}

impl Fill {
    fn draw_band(&self, band: &mut Band, layouts: &[Layout; 2]) {
        for clip in &self.clips {
            for y in clip.rows.start.max(band.rows.start)..clip.rows.end.min(band.rows.end) {
                for (i, bytes) in [&mut *band.color, &mut *band.depth].into_iter().enumerate() {
                    if self.masks[i] != 0 {
                        let (layout, mask) = (&layouts[i], self.masks[i]);
                        for columns in &clip.columns {
                            let row = layout.row(y, band.rows.start);
                            fill(bytes, layout, row, columns.clone(), mask, self.values[i]);
                        }
                    }
                }
            }
        }
    }
}

/// Something in a batch
#[derive(Debug)]
pub(super) enum Work<'a> {
    Scene(Box<Scene<'a>>),
    Fill(Fill),
}

/// What is drawn with the same settings
#[derive(Debug)]
pub(super) struct Scene<'a> {
    pub(super) shapes: Vec<Shape>,
    /// Rows that it may be in
    pub(super) rows: Range<i32>,
    pub(super) shader: Shader<'a>,
    output: Output,
    pub(super) clips: Vec<Clip>,
    layouts: [Layout; 2],
    /// For the graphics card of the computer, if there is one
    #[cfg(feature = "gpu")]
    pub(super) state: Vec<u32>,
    stipple: Option<[u32; 32]>,
    /// Limits of the depth, as [`fixed`] numbers
    depth: [i64; 2],
    /// No pixel is left out after its colors are known.
    is_early: bool,
}

/// Scenes that wait, all for the same buffers. They are drawn together, since most are too
/// small to divide among threads.
#[derive(Debug, Default)]
pub(in crate::vga::nv20) struct Batch {
    pub(super) scenes: Vec<Work<'static>>,
    target: Option<Target>,
    pub(super) layouts: Option<[Layout; 2]>,
    /// Rows, and the color and the depth of them in the memory of the card
    pub(super) rows: Range<i32>,
    pub(in crate::vga::nv20) used: [Range<usize>; 2],
    shapes: usize,
    pub(super) pixels: i64,
    /// See [`LITTLE_WORK`]
    work: i64,
    /// Number of threads, or 0 for as many as are worth it
    threads: usize,
}

fn overlap(a: &Range<usize>, b: &Range<usize>) -> bool {
    a.start < b.end && b.start < a.end
}

impl Batch {
    pub(in crate::vga::nv20) fn is_empty(&self) -> bool {
        self.scenes.is_empty()
    }

    /// Whether a range of the memory is drawn in
    pub(in crate::vga::nv20) fn draws_in(&self, range: &Range<usize>) -> bool {
        !self.scenes.is_empty() && self.used.iter().any(|used| overlap(used, range))
    }

    /// Whether a range of the memory is drawn in, or read for it
    pub(in crate::vga::nv20) fn uses(&self, range: &Range<usize>) -> bool {
        self.draws_in(range) || self.reads(range)
    }

    fn reads(&self, range: &Range<usize>) -> bool {
        let scenes = self.scenes.iter().filter_map(|work| match work {
            Work::Scene(scene) => Some(scene),
            Work::Fill(_) => None,
        });
        let mut textures = scenes.flat_map(|scene| scene.shader.ranges());
        textures.any(|texture| overlap(texture, range))
    }

    /// Draw it in the memory of the card
    pub(in crate::vga::nv20) fn draw(self, card: &mut [u8]) {
        self.draw_in(card, [None, None]);
    }

    /// Draw in the memory of the card, or in copies
    fn draw_in(self, card: &mut [u8], copies: [Option<&mut [u8]>; 2]) {
        let (in_color, in_depth, rest) = carve(card, self.used[0].clone(), self.used[1].clone());
        let [color, depth] = copies;
        let in_color = color.unwrap_or(in_color);
        let in_depth = depth.unwrap_or(in_depth);
        let Some(layouts) = self.layouts else {
            return;
        };
        let scenes = self.scenes.into_iter().map(|work| match work {
            Work::Scene(scene) => Work::Scene(Box::new(Scene {
                shader: scene.shader.attach(&rest),
                ..*scene
            })),
            Work::Fill(fill) => Work::Fill(fill),
        });
        let scenes: Vec<Work> = scenes.collect();
        let draw = |mut band: Band| {
            BLOCKS.with_borrow_mut(|blocks| {
                for work in &scenes {
                    match work {
                        Work::Scene(scene) => scene.draw_band(&mut band, blocks),
                        Work::Fill(fill) => fill.draw_band(&mut band, &layouts),
                    }
                }
            });
        };
        let rows = self.rows;
        let threads = match self.threads {
            _ if layouts[0].swizzle.is_some() || layouts[0].pitch == 0 => 1,
            0 if self.work < LITTLE_WORK => 1,
            0 => std::thread::available_parallelism()
                .map_or(1, |cores| cores.get() - 1)
                .clamp(1, MOST_THREADS),
            threads => threads,
        };
        if threads == 1 {
            return draw(Band {
                rows,
                color: in_color,
                depth: in_depth,
            });
        }
        // More bands than threads, since the work is not the same everywhere
        let count = rows.len().div_ceil(threads * 4).max(1);
        let mut colors = in_color.chunks_mut(count * layouts[0].pitch);
        let mut depths = in_depth.chunks_mut((count * layouts[1].pitch).max(1));
        let bands = Mutex::new(rows.clone().step_by(count).map(|start| Band {
            rows: start..(start + count as i32).min(rows.end),
            color: colors.next().unwrap_or_default(),
            depth: depths.next().unwrap_or_default(),
        }));
        std::thread::scope(|scope| {
            let work = || loop {
                let band = bands.lock().unwrap().next();
                match band {
                    Some(band) => draw(band),
                    None => break,
                }
            };
            for _ in 1..threads {
                scope.spawn(work);
            }
            work();
        });
    }
}

/// Where something is drawn together with all that waits
struct Place {
    rows: Range<i32>,
    used: [Range<usize>; 2],
    layouts: [Layout; 2],
    /// Buffers that are not in one piece in the memory of the card
    copies: [Option<Plane>; 2],
}

/// Find the place for something in `rows`, with these sizes of a pixel. What waits is drawn
/// if it cannot be together with it.
fn join(
    target: &Target,
    sizes: [usize; 2],
    is_used: [bool; 2],
    rows: Range<i32>,
    threads: usize,
    memory: &mut Memory,
) -> Result<Place, Refused> {
    let waits = !memory.batch.scenes.is_empty();
    if waits && (memory.batch.target.as_ref() != Some(target) || memory.batch.threads != threads) {
        memory.draw();
    }
    let layouts = [0, 1].map(|i| target.layout(i, sizes[i]));
    // The buffers for this and all that waits
    let mut all_rows = rows.clone();
    let mut all_used = is_used;
    let batch = &memory.batch;
    if !batch.scenes.is_empty() {
        all_rows = rows.start.min(batch.rows.start)..rows.end.max(batch.rows.end);
        all_used = [0, 1].map(|i| is_used[i] || !batch.used[i].is_empty());
    }
    let ranges = [0, 1].map(|i| target.card_range(i, sizes[i], all_used[i], &all_rows, memory));
    let is_apart = |ranges: &[Range<usize>; 2]| {
        !overlap(&ranges[0], &ranges[1]) && !ranges.iter().any(|range| memory.batch.reads(range))
    };
    if let [Some(color), Some(depth)] = ranges {
        let used = [color, depth];
        if is_apart(&used) {
            return Ok(Place {
                rows: all_rows,
                used,
                layouts,
                copies: [None, None],
            });
        }
    }
    memory.draw();
    let color = target.plane(0, sizes[0], is_used[0], &rows, memory)?;
    let mut depth = target.plane(1, sizes[1], is_used[1], &rows, memory)?;
    if overlap(&color.range, &depth.range) {
        depth.take_copy(memory)?;
    }
    Ok(Place {
        rows,
        used: [color.range.clone(), depth.range.clone()],
        layouts,
        copies: [color, depth].map(|plane| plane.copy.is_some().then_some(plane)),
    })
}

/// Add something to what waits. It is drawn at once if it is in copies.
fn push(work: Work<'static>, target: Target, place: Place, threads: usize, memory: &mut Memory) {
    let batch = &mut memory.batch;
    batch.rows = place.rows;
    batch.used = place.used;
    batch.threads = threads;
    batch.target = Some(target);
    batch.layouts = Some(place.layouts);
    batch.scenes.push(work);
    let mut copies = place.copies;
    if copies.iter().any(Option::is_some) {
        let [color, depth] = &mut copies;
        let bytes = [color, depth].map(|plane| plane.as_mut()?.copy.as_deref_mut());
        let batch = std::mem::take(&mut memory.batch);
        memory.prepare_for(&batch);
        batch.draw_in(memory.card, bytes);
        for plane in copies.into_iter().flatten() {
            plane.give_back(memory);
        }
    } else if memory.batch.shapes >= MOST_SHAPES {
        memory.draw();
    }
}

/// Draw triangles, with a number of threads or as many as are worth it for 0. They wait in
/// the batch of the memory if they can.
pub(super) fn draw(
    r: &Registers,
    shapes: Vec<Shape>,
    threads: usize,
    memory: &mut Memory,
) -> Result<(), Refused> {
    if shapes.is_empty() {
        return Ok(());
    }
    let output = Output::new(r).ok_or(Refused::Value)?;
    let target = Target::new(r, memory);
    let clips = clips(r, target.width, target.height);
    let start = shapes.iter().map(|s| s.rows.start).min().unwrap_or(0);
    let end = shapes.iter().map(|s| s.rows.end).max().unwrap_or(0);
    let rows = drawn_rows(&clips, start..end);
    if rows.is_empty() {
        return Ok(());
    }
    let sizes = [output.format.size(), if output.is_short { 2 } else { 4 }];
    let is_used = [output.uses_color(), output.uses_depth()];
    let place = join(&target, sizes, is_used, rows.clone(), threads, memory)?;
    let textures = Shader::describe(r, &place.used, memory)?;
    let work = 1 + 3 * textures.iter().flatten().count() as i64;
    let pixels = shapes.iter().map(Shape::size).sum::<i64>();
    let shader = Shader::new(r, textures);
    let is_depth_limited = r.get(0x1D78) >> 4 & 0xF == 0;
    let depths = if is_depth_limited {
        [0.0, output.deepest() as f32]
    } else {
        [0x394, 0x398].map(|method| r.float(method).clamp(0.0, output.deepest() as f32))
    };
    let depths = depths.map(|v| fixed(v as f64));
    let is_early = !shader.can_discard() && !output.has_alpha_test();
    #[cfg(feature = "gpu")]
    let has_card = memory.graphics.as_ref().is_some_and(|card| card.draws());
    let batch = &mut memory.batch;
    batch.pixels += pixels;
    batch.work += pixels * work;
    batch.shapes += shapes.len();
    let scene = Scene {
        shapes,
        rows,
        is_early,
        #[cfg(feature = "gpu")]
        state: match has_card {
            true => super::gpu::encode_state(r, &output, depths, is_early),
            false => Vec::new(),
        },
        shader,
        output,
        clips,
        layouts: place.layouts,
        stipple: r
            .on(0x147C)
            .then(|| std::array::from_fn(|i| r.get(0x1480 + i * 4))),
        depth: depths,
    };
    push(Work::Scene(Box::new(scene)), target, place, threads, memory);
    Ok(())
}

impl Scene<'_> {
    fn draw_band(&self, band: &mut Band, blocks: &mut Blocks) {
        if self.rows.start >= band.rows.end || band.rows.start >= self.rows.end {
            return;
        }
        for shape in &self.shapes {
            for clip in &self.clips {
                let start = shape.rows.start.max(band.rows.start).max(clip.rows.start);
                let end = shape.rows.end.min(band.rows.end).min(clip.rows.end);
                for y in start..end {
                    let span = shape.span(y);
                    for columns in &clip.columns {
                        let columns = span.start.max(columns.start)..span.end.min(columns.end);
                        if !columns.is_empty() {
                            self.draw_row(band, shape, y, columns, blocks);
                        }
                    }
                }
            }
        }
    }

    fn draw_row(
        &self,
        band: &mut Band,
        shape: &Shape,
        y: i32,
        columns: Range<i32>,
        blocks: &mut Blocks,
    ) {
        let row = (y - shape.first[1]) as f32;
        let start: Numbers = std::array::from_fn(|i| shape.start[i] + shape.dy[i] * row);
        let [depth, depth_dx, depth_dy] = shape.depth;
        let depth_start = depth.wrapping_add(depth_dy.wrapping_mul((y - shape.first[1]) as i64));
        let in_band = [0, 1].map(|i| self.layouts[i].row(y, band.rows.start));
        let stipple = self.stipple.map(|rows| rows[y as usize & 31]);
        for x in columns {
            if stipple.is_some_and(|bits| bits >> (31 - (x & 31)) & 1 == 0) {
                continue;
            }
            let column = x - shape.first[0];
            let limit = |depth: i64| {
                let depth = depth.max(self.depth[0]).min(self.depth[1]);
                ((depth + (1 << 31)) >> 32) as u32
            };
            let depth = limit(depth_start.wrapping_add(depth_dx.wrapping_mul(column as i64)));
            let at_depth = self.layouts[1].pixel(x, in_band[1]);
            if self.is_early && self.output.uses_depth() {
                let Some(bytes) = band.depth.get_mut(at_depth.clone()) else {
                    continue;
                };
                if !self.output.depth_passes(bytes, depth) {
                    continue;
                }
            }
            if self.is_early && !self.output.uses_color() {
                continue;
            }
            let numbers: Numbers = std::array::from_fn(|i| start[i] + shape.dx[i] * column as f32);
            let Some((color, new_depth)) = self.shader.run(&numbers, shape, blocks) else {
                continue;
            };
            if !self.is_early {
                if !self.output.alpha_passes(color[3]) {
                    continue;
                }
                // A depth from a texture is between 0 and 1.
                let depth = match new_depth {
                    Some(v) if !(0.0..=1.0).contains(&v) => continue,
                    Some(v) => limit(fixed(v as f64 * self.output.deepest() as f64)),
                    None => depth,
                };
                if self.output.uses_depth() {
                    let Some(bytes) = band.depth.get_mut(at_depth) else {
                        continue;
                    };
                    if !self.output.depth_passes(bytes, depth) {
                        continue;
                    }
                }
            }
            if self.output.uses_color() {
                if let Some(bytes) = band.color.get_mut(self.layouts[0].pixel(x, in_band[0])) {
                    self.output.write(bytes, color, x as usize, y as usize);
                }
            }
        }
    }
}

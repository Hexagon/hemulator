//! Pixel pipeline: triangles, screen clears and pixels from the CPU
//!
//! The work is given as [`Job`]s with everything they need, so that several
//! threads can draw them. Each thread takes its own lines of the picture.

use super::texture::{Sampler, Texels};
use std::ops::Range;
use std::sync::atomic::{AtomicU16, AtomicU32, Ordering};
use std::sync::{Arc, RwLock};

/// Alpha, red, green, blue
pub(super) type Argb = [i32; 4];

// fbzColorPath
const TEXTURE: u32 = 1 << 27;
const PARAMETER_CLAMP: u32 = 1 << 28;
const SUBPIXEL: u32 = 1 << 26;

// fbzMode
const CLIP: u32 = 1;
const CHROMA_KEY: u32 = 1 << 1;
const STIPPLE: u32 = 1 << 2;
const FLOAT_DEPTH: u32 = 1 << 3;
const DEPTH_TEST: u32 = 1 << 4;
const DITHER: u32 = 1 << 8;
const WRITE_COLOR: u32 = 1 << 9;
const WRITE_AUX: u32 = 1 << 10;
const DITHER_2X2: u32 = 1 << 11;
const STIPPLE_PATTERN: u32 = 1 << 12;
const ALPHA_MASK: u32 = 1 << 13;
const DEPTH_BIAS: u32 = 1 << 16;
const BOTTOM_ORIGIN: u32 = 1 << 17;
const ALPHA_PLANES: u32 = 1 << 18;
const DITHER_SUBTRACT: u32 = 1 << 19;
const DEPTH_CONSTANT: u32 = 1 << 20;
const DEPTH_FROM_Z: u32 = 1 << 21;

// fogMode
const FOG: u32 = 1;
const FOG_NO_COLOR: u32 = 1 << 1;
const FOG_NO_SOURCE: u32 = 1 << 2;
const FOG_CONSTANT: u32 = 1 << 5;
const FOG_DITHER: u32 = 1 << 6;
const FOG_ZONES: u32 = 1 << 7;

// alphaMode
const ALPHA_TEST: u32 = 1;
const ALPHA_BLEND: u32 = 1 << 4;

/// Position of a pixel in the 4x4 pattern, 0 to 15
#[inline]
pub(super) fn dither4(x: i32, y: i32) -> i32 {
    let diagonal = x ^ y;
    (diagonal & 1) << 3 | (y & 1) << 2 | (diagonal & 2) | (y >> 1 & 1)
}

/// Same for the 2x2 pattern
#[inline]
pub(super) fn dither2(x: i32, y: i32) -> i32 {
    ((x ^ y) & 1) << 3 | (y & 1) << 2 | 2
}

/// 16-bit color of a pixel with an addition from the dither pattern
#[inline]
pub(super) fn dithered([_, r, g, b]: Argb, d: i32) -> u16 {
    let five = |v: i32| ((v << 1) - (v >> 4) + (v >> 7) + d) >> 4;
    let six = |v: i32| ((v << 2) - (v >> 4) + (v >> 6) + d) >> 4;
    (five(r) << 11 | six(g) << 5 | five(b)) as u16
}

/// 16-bit color without dithering
#[inline]
pub(super) fn truncated([_, r, g, b]: Argb) -> u16 {
    ((r >> 3) << 11 | (g >> 2) << 5 | b >> 3) as u16
}

/// Color of a 16-bit pixel
#[inline]
pub(super) fn expanded(pixel: u16) -> Argb {
    let pixel = i32::from(pixel);
    let (r, g, b) = (pixel >> 11, pixel >> 5 & 63, pixel & 31);
    [255, r << 3 | r >> 2, g << 2 | g >> 4, b << 3 | b >> 2]
}

/// Settings of one combine unit. The color path, the alpha path and the two
/// paths of a TMU are built the same way.
#[derive(Clone, Copy)]
pub(super) struct Combine {
    zero_other: bool,
    subtract_local: bool,
    pub select: u32,
    reverse: bool,
    add_local: bool,
    add_alpha: bool,
    invert: bool,
}

impl Combine {
    /// From the nine bits of a unit
    pub fn new(bits: u32) -> Self {
        let bit = |shift: u32| bits >> shift & 1 != 0;
        Self {
            zero_other: bit(0),
            subtract_local: bit(1),
            select: bits >> 2 & 7,
            reverse: bit(5),
            add_local: bit(6),
            add_alpha: bit(7),
            invert: bit(8),
        }
    }

    /// The nine bits again
    #[cfg(feature = "gpu")]
    pub fn bits(&self) -> u32 {
        u32::from(self.zero_other)
            | u32::from(self.subtract_local) << 1
            | self.select << 2
            | u32::from(self.reverse) << 5
            | u32::from(self.add_local) << 6
            | u32::from(self.add_alpha) << 7
            | u32::from(self.invert) << 8
    }
}

#[inline]
pub(super) fn combine(
    unit: &Combine,
    other: i32,
    local: i32,
    local_alpha: i32,
    factor: i32,
    reverse: bool,
) -> i32 {
    let mut value = if unit.zero_other { 0 } else { other };
    if unit.subtract_local {
        value -= local;
    }
    let factor = if unit.reverse != reverse {
        factor
    } else {
        factor ^ 0xFF
    };
    value = (value * (factor + 1)) >> 8;
    if unit.add_local {
        value += local;
    } else if unit.add_alpha {
        value += local_alpha;
    }
    let value = value.clamp(0, 255);
    if unit.invert {
        value ^ 0xFF
    } else {
        value
    }
}

/// A buffer in the frame buffer memory, in pixels of 16 bits
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub(super) struct Surface {
    pub base: usize,
    /// Pixels from a line to the next, or tiles from a row of tiles to the next
    pub pitch: usize,
    /// In tiles of 64 pixels and 32 lines, which the Voodoo3 shows to programs. The
    /// tiles of the older cards are hidden, so that their buffers are linear here.
    pub tiled: bool,
}

impl Surface {
    #[inline]
    pub fn at(&self, x: i32, line: i32) -> usize {
        let (x, line) = (x as usize, line as usize);
        if self.tiled {
            let tile = line / 32 * self.pitch + x / 64;
            self.base + tile * 2048 + line % 32 * 64 + x % 64
        } else {
            self.base + line * self.pitch + x
        }
    }

    /// Width in pixels
    pub fn width(&self) -> usize {
        self.pitch * if self.tiled { 64 } else { 1 }
    }

    /// Memory of the first `lines` lines
    pub fn range(&self, lines: usize) -> Range<usize> {
        let lines = if self.tiled {
            lines.next_multiple_of(32)
        } else {
            lines
        };
        self.base..self.base + self.width() * lines
    }
}

/// Where the buffers are
#[derive(Clone, Copy, Default, PartialEq)]
pub(super) struct Layout {
    pub color: Surface,
    /// Depth or alpha buffer, if the memory is divided to have one
    pub aux: Option<Surface>,
    /// Lines that can be drawn on
    pub lines: i32,
    /// Line that is 0 when the origin is at the bottom
    pub y_origin: i32,
}

/// The second clip rectangle, which the Voodoo3 has
#[derive(Clone, Copy)]
pub(super) struct Window {
    /// Left, right, top, bottom
    pub clip: [i32; 4],
    /// Draw outside of it instead of inside
    pub exclusive: bool,
}

/// The registers a job depends on
#[derive(Clone)]
pub(super) struct State {
    pub color_path: u32,
    pub fog_mode: u32,
    pub alpha_mode: u32,
    pub fbz_mode: u32,
    /// Left, right, top, bottom
    pub clip: [i32; 4],
    pub window: Option<Window>,
    pub za_color: u32,
    pub chroma_key: u32,
    pub chroma_range: u32,
    pub fog_color: Argb,
    pub stipple: u32,
    pub color0: Argb,
    pub color1: Argb,
    /// Pairs of the difference to the next entry and the entry
    pub fog_table: [[u8; 2]; 64],
    pub layout: Layout,
    /// TMUs in the order of the data: the last one ends the texture path
    pub samplers: Vec<Sampler>,
}

/// Value at vertex A with the changes per pixel and per line
#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Gradient {
    pub start: i64,
    pub dx: i64,
    pub dy: i64,
}

impl Gradient {
    fn at(&self, dx: i64, dy: i64) -> i64 {
        self.start
            .wrapping_add(self.dx.wrapping_mul(dx))
            .wrapping_add(self.dy.wrapping_mul(dy))
    }

    /// Move the value from the vertex to the middle of its pixel
    fn corrected(mut self, x: i32, y: i32) -> Self {
        let part = |delta: i64, position: i32| delta.wrapping_mul(8 - i64::from(position & 15));
        self.start = self
            .start
            .wrapping_add(part(self.dx, x).wrapping_add(part(self.dy, y)) >> 4);
        self
    }
}

#[derive(Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Triangle {
    /// Corners from top to bottom with four fraction bits
    pub x: [i32; 3],
    pub y: [i32; 3],
    /// Alpha, red, green, blue with 12 fraction bits
    pub color: [Gradient; 4],
    /// 12 fraction bits
    pub z: Gradient,
    /// 32 fraction bits
    pub w: Gradient,
    /// S, T and W of the TMUs, 32 fraction bits
    pub texture: [[Gradient; 3]; 2],
}

pub(super) enum Shape {
    Triangle(Box<Triangle>),
    /// Fill the clip rectangle with color 1 and the constant depth
    Clear,
    /// Pixels that the CPU sends through the pixel pipeline
    Pixels(Vec<(Pixel, Argb)>),
}

#[cfg(feature = "gpu")]
impl Shape {
    /// About how many pixels it has
    pub fn size(&self, state: &State) -> u64 {
        match self {
            Shape::Triangle(triangle) => {
                let side = |v: &[i32; 3], i: usize| i64::from(v[i]) - i64::from(v[0]);
                let (x, y) = (&triangle.x, &triangle.y);
                let area = side(x, 1) * side(y, 2) - side(x, 2) * side(y, 1);
                // Sides have four fraction bits. What is outside of the picture does not count.
                (area.unsigned_abs() >> 9).min(1 << 21)
            }
            Shape::Clear => {
                let [left, right, top, bottom] = state.clip.map(i64::from);
                ((right - left).max(0) * (bottom - top).max(0)) as u64
            }
            Shape::Pixels(pixels) => pixels.len() as u64,
        }
    }
}

/// A value that the CPU writes to the frame buffer
pub(super) struct Store {
    /// The line that it is on, for the choice of the thread
    pub line: i32,
    pub address: usize,
    pub value: u16,
}

pub(super) enum Job {
    Draw { state: Arc<State>, shape: Shape },
    Stores(Vec<Store>),
}

/// The pixel counters
#[derive(Default)]
pub(super) struct Counters {
    pub pixels_in: AtomicU32,
    pub chroma_fail: AtomicU32,
    pub depth_fail: AtomicU32,
    pub alpha_fail: AtomicU32,
    pub pixels_out: AtomicU32,
}

/// Memory that the threads share. Frame buffer lines are divided between
/// them; texture memory changes only while they rest.
pub(super) struct Shared {
    pub frame: Box<[AtomicU16]>,
    /// Empty if the textures are in the frame buffer memory
    pub texture: Vec<RwLock<Vec<u8>>>,
    pub counters: Counters,
    /// Parts of `frame` that a graphics card has not seen
    #[cfg(feature = "gpu")]
    pub changed: super::gpu::Changed,
}

impl Shared {
    pub fn new(frame_bytes: usize, texture_bytes: usize, tmus: usize) -> Self {
        Self {
            frame: (0..frame_bytes / 2).map(|_| AtomicU16::new(0)).collect(),
            texture: (0..tmus)
                .map(|_| RwLock::new(vec![0; texture_bytes]))
                .collect(),
            counters: Counters::default(),
            #[cfg(feature = "gpu")]
            changed: super::gpu::Changed::new(frame_bytes / 2),
        }
    }

    /// The same memory again. Only while the threads rest.
    pub fn copy(&self) -> Self {
        let words = |words: &[AtomicU16]| {
            let words = words.iter().map(|v| v.load(Ordering::Relaxed));
            words.map(AtomicU16::new).collect()
        };
        let count = |counter: &AtomicU32| AtomicU32::new(counter.load(Ordering::Relaxed));
        let counters = &self.counters;
        Self {
            frame: words(&self.frame),
            texture: (self.texture.iter())
                .map(|t| RwLock::new(t.read().unwrap().clone()))
                .collect(),
            counters: Counters {
                pixels_in: count(&counters.pixels_in),
                chroma_fail: count(&counters.chroma_fail),
                depth_fail: count(&counters.depth_fail),
                alpha_fail: count(&counters.alpha_fail),
                pixels_out: count(&counters.pixels_out),
            },
            #[cfg(feature = "gpu")]
            changed: super::gpu::Changed::new(self.frame.len()),
        }
    }

    #[inline]
    pub fn load(&self, address: usize) -> u16 {
        self.frame[address & (self.frame.len() - 1)].load(Ordering::Relaxed)
    }

    /// Write by a thread that draws
    #[inline]
    pub fn draw(&self, address: usize, value: u16) {
        self.frame[address & (self.frame.len() - 1)].store(value, Ordering::Relaxed);
    }

    /// Write by anything else. A graphics card that draws hears of it.
    #[inline]
    pub fn store(&self, address: usize, value: u16) {
        self.draw(address, value);
        #[cfg(feature = "gpu")]
        self.changed.mark(address & (self.frame.len() - 1));
    }

    /// Byte of the frame buffer memory. Only while the threads rest.
    #[inline]
    pub fn byte(&self, address: usize) -> u8 {
        (self.load(address / 2) >> (address % 2 * 8)) as u8
    }

    #[inline]
    pub fn set_byte(&self, address: usize, value: u8) {
        let shift = address % 2 * 8;
        let kept = self.load(address / 2) & !(0xFF << shift);
        self.store(address / 2, kept | u16::from(value) << shift);
    }

    #[inline]
    pub fn dword(&self, address: usize) -> u32 {
        u32::from(self.load(address / 2)) | u32::from(self.load(address / 2 + 1)) << 16
    }

    #[inline]
    pub fn set_dword(&self, address: usize, value: u32) {
        self.store(address / 2, value as u16);
        self.store(address / 2 + 1, (value >> 16) as u16);
    }
}

/// The lines a thread draws: those where the number modulo `threads` is
/// `index`
#[derive(Clone, Copy)]
pub(super) struct Share {
    pub index: usize,
    pub threads: usize,
}

impl Share {
    fn has(&self, line: i32) -> bool {
        self.threads == 1 || line.rem_euclid(self.threads as i32) as usize == self.index
    }
}

/// Counts of one job in one thread
#[derive(Default)]
pub(super) struct Tally {
    pixels_in: u32,
    chroma_fail: u32,
    depth_fail: u32,
    alpha_fail: u32,
    pixels_out: u32,
}

impl Tally {
    pub fn add_to(&self, counters: &Counters) {
        let pairs = [
            (self.pixels_in, &counters.pixels_in),
            (self.chroma_fail, &counters.chroma_fail),
            (self.depth_fail, &counters.depth_fail),
            (self.alpha_fail, &counters.alpha_fail),
            (self.pixels_out, &counters.pixels_out),
        ];
        for (count, counter) in pairs {
            if count != 0 {
                counter.fetch_add(count, Ordering::Relaxed);
            }
        }
    }
}

/// Draw the lines of a job that belong to this share
pub(super) fn draw<T: Texels>(job: &Job, shared: &Shared, textures: &[T], share: Share) -> Tally {
    let mut tally = Tally::default();
    match job {
        Job::Draw { state, shape } => match shape {
            Shape::Triangle(triangle) => {
                triangle.draw(state, shared, textures, share, &mut tally, None);
            }
            Shape::Clear => clear(state, shared, share, &mut tally),
            Shape::Pixels(pixels) => {
                for (pixel, color) in pixels.iter().filter(|(pixel, _)| share.has(pixel.line)) {
                    state.shade(shared, pixel, &mut tally, |tally| {
                        state.tests(*color, tally).then_some(*color)
                    });
                }
            }
        },
        Job::Stores(stores) => {
            for store in stores.iter().filter(|store| share.has(store.line)) {
                shared.draw(store.address, store.value);
            }
        }
    }
    tally
}

fn clear(state: &State, shared: &Shared, share: Share, tally: &mut Tally) {
    let [left, right, top, bottom] = state.clip;
    let mode = state.fbz_mode;
    for y in top..bottom {
        let line = state.line(y);
        if !share.has(line) || line < 0 {
            continue;
        }
        let color: [u16; 4] = std::array::from_fn(|x| state.pixel(state.color1, x as i32, y));
        for x in left.max(0)..right {
            if state.outside_window(x, line) {
                continue;
            }
            if mode & WRITE_COLOR != 0 {
                shared.draw(state.layout.color.at(x, line), color[(x & 3) as usize]);
            }
            if let (Some(aux), true) = (state.layout.aux, mode & WRITE_AUX != 0) {
                shared.draw(aux.at(x, line), state.za_color as u16);
            }
        }
        tally.pixels_out += (right - left).max(0) as u32;
    }
}

/// Smallest pixel whose middle is at or to the right of an edge
fn first_pixel(x0: i32, y0: i32, x1: i32, y1: i32, y: i32) -> i32 {
    let height = i64::from(y1 - y0);
    if height <= 0 {
        return (x0 + 7) >> 4;
    }
    let x = i64::from(x0 - 8) * height + i64::from(x1 - x0) * i64::from(y - y0);
    // Rounded up
    -(-x).div_euclid(16 * height) as i32
}

/// What the pixels of a triangle need, with all corrections
pub(super) struct Prepared {
    pub color: [Gradient; 4],
    pub z: Gradient,
    pub w: Gradient,
    pub texture: [[Gradient; 3]; 2],
    /// Level of detail for each TMU, without W
    pub lod: [i32; 2],
}

impl Triangle {
    pub fn prepared(&self, state: &State) -> Prepared {
        let fix = |gradient: Gradient| {
            if state.color_path & SUBPIXEL != 0 {
                gradient.corrected(self.x[0], self.y[0])
            } else {
                gradient
            }
        };
        let texture = self.texture.map(|gradients| gradients.map(fix));
        let mut lod = [0; 2];
        if state.color_path & TEXTURE != 0 {
            for ((lod, sampler), [s, t, _]) in lod.iter_mut().zip(&state.samplers).zip(texture) {
                *lod = sampler.base_lod([s.dx, t.dx, s.dy, t.dy]);
            }
        }
        Prepared {
            color: self.color.map(fix),
            z: fix(self.z),
            w: fix(self.w),
            texture,
            lod,
        }
    }

    /// The lines with the pixels of each, within the clip rectangle. They can be empty.
    pub fn rows(&self, state: &State) -> impl Iterator<Item = (i32, Range<i32>)> {
        let ([ax, bx, cx], [ay, by, cy]) = (self.x, self.y);
        // The long edge is on the left if B is to the right of it
        let cross =
            i64::from(cx - ax) * i64::from(by - ay) - i64::from(bx - ax) * i64::from(cy - ay);
        let long_left = cross < 0;
        // With clipping off the drawing must still stay on the screen
        let [left, right, top, bottom] = if state.fbz_mode & CLIP != 0 {
            state.clip
        } else {
            [0, state.layout.color.width() as i32, 0, state.layout.lines]
        };
        let (mut first, mut end) = ((ay + 7) >> 4, (cy + 7) >> 4);
        // Lines of the memory from top to bottom
        let (a, b) = (state.line(top), state.line(bottom));
        let inside = if a <= b { a..b } else { b + 1..a + 1 };
        (first, end) = (first.max(inside.start), end.min(inside.end));
        if cross == 0 || cy <= ay {
            end = first;
        }
        (first..end).map(move |y| {
            let middle = y * 16 + 8;
            let long = first_pixel(ax, ay, cx, cy, middle);
            let short = if middle < by {
                first_pixel(ax, ay, bx, by, middle)
            } else {
                first_pixel(bx, by, cx, cy, middle)
            };
            let (from, to) = if long_left {
                (long, short)
            } else {
                (short, long)
            };
            (y, from.max(left)..to.min(right))
        })
    }

    /// Draw the lines of a share. A stipple that turns is given in `rotating`,
    /// which needs all pixels in order and thus a single thread.
    pub fn draw<T: Texels>(
        &self,
        state: &State,
        shared: &Shared,
        textures: &[T],
        share: Share,
        tally: &mut Tally,
        mut rotating: Option<&mut u32>,
    ) {
        let (ax, ay) = (self.x[0], self.y[0]);
        let Prepared {
            color,
            z,
            w,
            texture,
            lod,
        } = self.prepared(state);
        let textured = state.color_path & TEXTURE != 0;
        let count = if textured { state.samplers.len() } else { 0 };
        for (
            y,
            Range {
                start: from,
                end: to,
            },
        ) in self.rows(state)
        {
            let line = state.line(y);
            if from >= to || !share.has(line) {
                continue;
            }
            tally.pixels_in += (to - from) as u32;

            let (dx, dy) = (i64::from(from - (ax >> 4)), i64::from(y - (ay >> 4)));
            let mut values = color.map(|gradient| gradient.at(dx, dy) as i32);
            let mut z_value = z.at(dx, dy) as i32;
            let mut w_value = w.at(dx, dy);
            let mut coordinates = texture.map(|gradients| gradients.map(|g| g.at(dx, dy)));
            for x in from..to {
                let masked = match rotating.as_deref_mut() {
                    Some(pattern) => {
                        let hidden = *pattern >> 31 == 0;
                        *pattern = pattern.rotate_left(1);
                        hidden
                    }
                    None => state.stippled(x, y),
                };
                if !masked && !state.outside_window(x, line) {
                    let pixel = Pixel {
                        x,
                        y,
                        line,
                        z: z_value,
                        w: w_value,
                    };
                    state.shade(shared, &pixel, tally, |tally| {
                        let mut texel = [0; 4];
                        for index in (0..count).rev() {
                            let [s, t, w] = coordinates[index];
                            texel = state.samplers[index].sample(
                                textures[index],
                                (s, t, w),
                                lod[index],
                                (x, y),
                                texel,
                            );
                        }
                        state.combine(values, &pixel, texel, tally)
                    });
                }
                for (value, gradient) in values.iter_mut().zip(&color) {
                    *value = value.wrapping_add(gradient.dx as i32);
                }
                z_value = z_value.wrapping_add(z.dx as i32);
                w_value = w_value.wrapping_add(w.dx);
                for (values, gradients) in coordinates.iter_mut().zip(&texture).take(count) {
                    for (value, gradient) in values.iter_mut().zip(gradients) {
                        *value = value.wrapping_add(gradient.dx);
                    }
                }
            }
        }
    }
}

/// Position and depth of a pixel
pub(super) struct Pixel {
    pub x: i32,
    pub y: i32,
    /// Line in memory
    pub line: i32,
    pub z: i32,
    pub w: i64,
}

impl State {
    /// Line in memory of a line of a drawing command
    #[inline]
    pub fn line(&self, y: i32) -> i32 {
        if self.fbz_mode & BOTTOM_ORIGIN != 0 {
            self.layout.y_origin - y
        } else {
            y
        }
    }

    /// Whether the stipple turns with every pixel instead of being a pattern
    pub fn rotates_stipple(&self) -> bool {
        self.fbz_mode & (STIPPLE | STIPPLE_PATTERN) == STIPPLE
    }

    /// Whether the pattern hides a pixel
    #[inline]
    pub fn stippled(&self, x: i32, y: i32) -> bool {
        self.fbz_mode & (STIPPLE | STIPPLE_PATTERN) == STIPPLE | STIPPLE_PATTERN
            && self.stipple >> ((y & 3) * 8 + 7 - (x & 7)) & 1 == 0
    }

    pub fn clipped(&self, x: i32, line: i32) -> bool {
        let [left, right, top, bottom] = self.clip;
        let outside = !((left..right).contains(&x) && (top..bottom).contains(&line));
        self.fbz_mode & CLIP != 0 && outside || self.outside_window(x, line)
    }

    /// Whether the second clip rectangle hides a pixel
    #[inline]
    pub fn outside_window(&self, x: i32, line: i32) -> bool {
        self.window.is_some_and(|window| {
            let [left, right, top, bottom] = window.clip;
            let inside = (left..right).contains(&x) && (top..bottom).contains(&line);
            inside == window.exclusive
        })
    }

    pub fn dithers(&self) -> bool {
        self.fbz_mode & DITHER != 0
    }

    pub fn has_alpha_planes(&self) -> bool {
        self.fbz_mode & ALPHA_PLANES != 0
    }

    /// The tests before the combine units, for a pixel from the CPU
    pub fn tests(&self, color: Argb, tally: &mut Tally) -> bool {
        if self.fbz_mode & CHROMA_KEY != 0 && self.chroma_hidden(color) {
            tally.chroma_fail += 1;
            return false;
        }
        if self.fbz_mode & ALPHA_MASK != 0 && color[0] & 1 == 0 {
            tally.alpha_fail += 1;
            return false;
        }
        true
    }

    /// Color as it is stored
    #[inline]
    pub fn pixel(&self, color: Argb, x: i32, y: i32) -> u16 {
        match self.fbz_mode & (DITHER | DITHER_2X2) {
            DITHER => dithered(color, dither4(x, y)),
            mode if mode & DITHER != 0 => dithered(color, dither2(x, y)),
            _ => truncated(color),
        }
    }

    /// Chroma key or range test; true if the color is hidden
    #[inline]
    fn chroma_hidden(&self, color: Argb) -> bool {
        let part = |value: u32, index: usize| (value >> (24 - index * 8) & 0xFF) as i32;
        if self.chroma_range & 1 << 28 == 0 {
            return (1..4).all(|index| color[index] == part(self.chroma_key, index));
        }
        let hit = |index: usize| {
            let range = part(self.chroma_key, index)..=part(self.chroma_range, index);
            let exclusive = self.chroma_range >> (27 - index) & 1 != 0;
            range.contains(&color[index]) != exclusive
        };
        if self.chroma_range & 1 << 27 != 0 {
            (1..4).any(hit)
        } else {
            (1..4).all(hit)
        }
    }

    /// Integer Z and the integer part of W for the alpha path and the fog
    #[inline]
    fn depth_parts(&self, pixel: &Pixel) -> (i32, i32) {
        if self.color_path & PARAMETER_CLAMP != 0 {
            let z = (pixel.z >> 12).clamp(0, 0xFFFF);
            return (z, (pixel.w >> 32).clamp(0, 255) as i32);
        }
        let z = match pixel.z as u32 >> 12 {
            0xF_FFFF => 0,
            0x1_0000 => 0xFFFF,
            z => (z & 0xFFFF) as i32,
        };
        let w = match (pixel.w >> 32) as u16 {
            0xFFFF => 0,
            0x100 => 255,
            w => i32::from(w & 0xFF),
        };
        (z, w)
    }

    /// Texture or iterated color through the color and alpha combine units
    #[inline]
    fn combine(
        &self,
        values: [i32; 4],
        pixel: &Pixel,
        texel: Argb,
        tally: &mut Tally,
    ) -> Option<Argb> {
        let path = self.color_path;
        let iterated = if path & PARAMETER_CLAMP != 0 {
            values.map(|value| (value >> 12).clamp(0, 255))
        } else {
            values.map(|value| match value >> 12 & 0xFFF {
                0xFFF => 0,
                0x100 => 255,
                value => value & 0xFF,
            })
        };
        let mut other = match path & 3 {
            0 => iterated,
            1 => texel,
            2 => self.color1,
            _ => [0; 4],
        };
        if self.fbz_mode & CHROMA_KEY != 0 && self.chroma_hidden(other) {
            tally.chroma_fail += 1;
            return None;
        }
        other[0] = match path >> 2 & 3 {
            0 => iterated[0],
            1 => texel[0],
            2 => self.color1[0],
            _ => 0,
        };
        if self.fbz_mode & ALPHA_MASK != 0 && other[0] & 1 == 0 {
            tally.alpha_fail += 1;
            return None;
        }
        let constant = if path & 1 << 7 != 0 {
            texel[0] & 0x80 != 0
        } else {
            path & 1 << 4 != 0
        };
        let mut local = if constant { self.color0 } else { iterated };
        local[0] = match path >> 5 & 3 {
            0 => iterated[0],
            1 => self.color0[0],
            2 => self.depth_parts(pixel).0 >> 8,
            _ => self.depth_parts(pixel).1,
        };

        let unit = Combine::new(path >> 17);
        let factor = match unit.select {
            1 | 3 => local[0],
            2 => other[0],
            4 => texel[0],
            _ => 0,
        };
        let alpha = combine(&unit, other[0], local[0], local[0], factor, false);
        let unit = Combine::new(path >> 8);
        let channel = |index: usize| {
            let factor = match unit.select {
                1 => local[index],
                2 => other[0],
                3 => local[0],
                4 => texel[0],
                5 => texel[index],
                _ => 0,
            };
            combine(&unit, other[index], local[index], local[0], factor, false)
        };
        Some([alpha, channel(1), channel(2), channel(3)])
    }

    /// W as a floating point number with 4 bits of exponent and 12 of
    /// mantissa, turned so that it grows with the distance
    #[inline]
    fn float_depth(value: i64) -> i32 {
        let value = value as u64;
        if value >> 32 & 0xFFFF != 0 {
            return 0;
        }
        let value = value as u32;
        if value >> 16 == 0 {
            return 0xFFFF;
        }
        let exponent = value.leading_zeros();
        let mantissa = !(value >> (19 - exponent)) & 0xFFF;
        ((exponent << 12 | mantissa) + 1).min(0xFFFF) as i32
    }

    #[inline]
    fn fog(&self, color: Argb, pixel: &Pixel, w: i32, iterated_alpha: i32) -> Argb {
        let mode = self.fog_mode;
        if mode & FOG_CONSTANT != 0 {
            return std::array::from_fn(|index| match index {
                0 => color[0],
                _ => (color[index] + self.fog_color[index]).min(255),
            });
        }
        let factor = match mode >> 3 & 3 {
            0 => {
                let [delta, base] = self.fog_table[(w >> 10) as usize].map(i32::from);
                let mut part = (delta & 0xFC) * (w >> 2 & 0xFF);
                if mode & FOG_ZONES != 0 && delta & 2 != 0 {
                    part = -part;
                }
                part >>= 6;
                if mode & FOG_DITHER != 0 {
                    part += dither4(pixel.x, pixel.y);
                }
                base + (part >> 4)
            }
            1 => iterated_alpha,
            2 => self.depth_parts(pixel).0 >> 8,
            _ => self.depth_parts(pixel).1,
        };
        let mut out = color;
        for index in 1..4 {
            let fog = if mode & FOG_NO_COLOR != 0 {
                0
            } else {
                self.fog_color[index]
            };
            let source = if mode & FOG_NO_SOURCE != 0 {
                0
            } else {
                color[index]
            };
            out[index] = ((((fog - source) * (factor + 1)) >> 8) + source).clamp(0, 255);
        }
        out
    }

    #[inline]
    fn blend(&self, color: Argb, before_fog: Argb, target: Argb) -> Argb {
        let mode = self.alpha_mode;
        let scale = |value: i32, factor: i32| (value * (factor + 1)) >> 8;
        let mut out = [0; 4];
        for index in 1..4 {
            let source = color[index];
            let old = target[index];
            let new = match mode >> 8 & 15 {
                1 => scale(source, color[0]),
                2 => scale(source, old),
                3 => scale(source, target[0]),
                4 => source,
                5 => scale(source, 255 - color[0]),
                6 => scale(source, 255 - old),
                7 => scale(source, 255 - target[0]),
                15 => scale(source, color[0].min(255 - target[0])),
                _ => 0,
            };
            let kept = match mode >> 12 & 15 {
                1 => scale(old, color[0]),
                2 => scale(old, source),
                3 => scale(old, target[0]),
                4 => old,
                5 => scale(old, 255 - color[0]),
                6 => scale(old, 255 - source),
                7 => scale(old, 255 - target[0]),
                15 => scale(old, before_fog[index]),
                _ => 0,
            };
            out[index] = (new + kept).min(255);
        }
        let new = if mode >> 16 & 15 == 4 { color[0] } else { 0 };
        let kept = if mode >> 20 & 15 == 4 { target[0] } else { 0 };
        out[0] = (new + kept).min(255);
        out
    }

    /// Color of a stored pixel, in the middle of the values that dithering
    /// turns into it here
    #[inline]
    fn without_dither(&self, color: Argb, x: i32, y: i32) -> Argb {
        let pattern = if self.fbz_mode & DITHER_2X2 != 0 {
            dither2(x, y)
        } else {
            dither4(x, y)
        };
        let part = 8 - pattern;
        let [a, r, g, b] = color;
        [
            a,
            (r + (part >> 1)).clamp(0, 255),
            (g + (part >> 2)).clamp(0, 255),
            (b + (part >> 1)).clamp(0, 255),
        ]
    }

    /// The pipeline of one pixel. `source` gives its color, or nothing if a
    /// test hides the pixel.
    #[inline]
    pub fn shade(
        &self,
        shared: &Shared,
        pixel: &Pixel,
        tally: &mut Tally,
        source: impl FnOnce(&mut Tally) -> Option<Argb>,
    ) {
        let mode = self.fbz_mode;
        let needs_w = mode & (FLOAT_DEPTH | DEPTH_FROM_Z) == FLOAT_DEPTH
            || self.fog_mode & (FOG | FOG_CONSTANT | 3 << 3) == FOG;
        let w = if needs_w {
            Self::float_depth(pixel.w)
        } else {
            0
        };

        let mut depth = if mode & FLOAT_DEPTH == 0 {
            self.depth_parts(pixel).0
        } else if mode & DEPTH_FROM_Z == 0 {
            w
        } else {
            Self::float_depth(i64::from(pixel.z) << 4)
        };
        if mode & DEPTH_BIAS != 0 {
            depth = (depth + i32::from(self.za_color as i16)).clamp(0, 0xFFFF);
        }
        if let (Some(aux), true) = (self.layout.aux, mode & DEPTH_TEST != 0) {
            let new = if mode & DEPTH_CONSTANT != 0 {
                (self.za_color & 0xFFFF) as i32
            } else {
                depth
            };
            if !compare(
                mode >> 5,
                new,
                i32::from(shared.load(aux.at(pixel.x, pixel.line))),
            ) {
                tally.depth_fail += 1;
                return;
            }
        }

        let Some(before_fog) = source(tally) else {
            return;
        };
        if self.alpha_mode & ALPHA_TEST != 0
            && !compare(
                self.alpha_mode >> 1,
                before_fog[0],
                (self.alpha_mode >> 24) as i32,
            )
        {
            tally.alpha_fail += 1;
            return;
        }
        let mut color = before_fog;
        if self.fog_mode & FOG != 0 {
            color = self.fog(color, pixel, w, before_fog[0]);
        }
        let address = self.layout.color.at(pixel.x, pixel.line);
        let planes = mode & ALPHA_PLANES != 0;
        if self.alpha_mode & ALPHA_BLEND != 0 {
            let mut target = expanded(shared.load(address));
            if mode & DITHER_SUBTRACT != 0 && mode & DITHER != 0 {
                target = self.without_dither(target, pixel.x, pixel.y);
            }
            if let (Some(aux), true) = (self.layout.aux, planes) {
                target[0] = i32::from(shared.load(aux.at(pixel.x, pixel.line)) & 0xFF);
            }
            color = self.blend(color, before_fog, target);
        }
        if mode & WRITE_COLOR != 0 {
            shared.draw(address, self.pixel(color, pixel.x, pixel.y));
        }
        if let (Some(aux), true) = (self.layout.aux, mode & WRITE_AUX != 0) {
            let value = if planes { color[0] } else { depth };
            shared.draw(aux.at(pixel.x, pixel.line), value as u16);
        }
        tally.pixels_out += 1;
    }
}

/// The eight functions of the depth and alpha tests
#[inline]
fn compare(function: u32, new: i32, old: i32) -> bool {
    match new.cmp(&old) {
        std::cmp::Ordering::Less => function & 1 != 0,
        std::cmp::Ordering::Equal => function & 2 != 0,
        std::cmp::Ordering::Greater => function & 4 != 0,
    }
}

//! The two 2D engines.
//!
//! Engine A and engine B draw a 256×192 picture each from their registers (engine A at
//! $04000000, B at $04001000), palettes, sprites and VRAM, a line at a time: text
//! backgrounds with 16 or 256 colors, affine and extended backgrounds (tiles or bitmaps),
//! the 3D picture, sprites (tiles or bitmaps, affine too), windows, blending, mosaic and
//! master brightness. Not yet: the display from main memory.

use crate::bgr555;
use crate::gpu::{Region, Vram, HEIGHT, LCDC_OFFSETS, WIDTH};

/// What the engines draw from
pub struct Sources<'a> {
    /// The ARM9's I/O from $04000000
    pub io: &'a [u8],
    pub palette: &'a [u8],
    pub oam: &'a [u8],
    pub vram: &'a Vram,
    /// The 3D engine's picture (15-bit color, alpha from bit 16) for engine A's BG0
    pub three_d: &'a [u32],
}

/// An engine, with what it remembers from line to line
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Engine2d {
    /// Engine B
    b: bool,
    /// The layers before master brightness, in 15-bit color, for the capture: also while the
    /// screen shows VRAM. Only up to date while that capture is on
    #[serde(with = "emu_core::serde_state::blob")]
    pub picture: Vec<u16>,
    /// As it goes to the screen
    #[serde(with = "emu_core::serde_state::blob")]
    pub screen: Vec<u32>,
    /// Where the affine backgrounds 2 and 3 begin on this line, X and Y
    points: [[i32; 2]; 2],
    /// Whether this line is inside window 0 and 1
    window_rows: [bool; 2],
    /// Whether the last pixel was
    window_columns: [bool; 2],
}

/// Opaque, in the colors of a line of a background
const OPAQUE: u16 = 0x8000;
type Line = [u16; WIDTH];

/// The bits of the layers in the registers of the windows and the color effects
const SPRITES: u32 = 4;
const BACKDROP: u32 = 5;
const EFFECTS: u8 = 1 << 5;

/// How a pixel lets the one behind it shine through by itself
#[derive(Clone, Copy, PartialEq, Eq, Default)]
enum Shine {
    #[default]
    No,
    /// A sprite that is blended as BLDALPHA says
    Blended,
    /// A bitmap sprite, with its weight of 16
    Weight(u8),
    /// A pixel of the 3D picture, with its alpha of 31
    ThreeD(u8),
}

/// A pixel that is in front of others
#[derive(Clone, Copy)]
struct Top {
    color: u16,
    layer: u32,
    shine: Shine,
}

#[derive(Clone, Copy, Default)]
struct SpritePixel {
    /// With [`OPAQUE`]
    color: u16,
    priority: u8,
    shine: Shine,
}

impl Engine2d {
    pub fn new(b: bool) -> Self {
        Self {
            b,
            picture: vec![0; WIDTH * HEIGHT],
            screen: vec![0xFF00_0000; WIDTH * HEIGHT],
            points: [[0; 2]; 2],
            window_rows: [false; 2],
            window_columns: [false; 2],
        }
    }

    pub(crate) fn is_valid(&self, b: bool) -> bool {
        self.b == b && self.picture.len() == WIDTH * HEIGHT && self.screen.len() == WIDTH * HEIGHT
    }

    /// The program has written where affine background 2 or 3 (`bg` 0 or 1) begins, or a
    /// new picture starts. The next line begins there.
    pub fn place(&mut self, bg: usize, io: &[u8]) {
        let engine = engine(self.b, io);
        let reference = |i: usize| (engine.reg32(0x28 + 0x10 * bg + 4 * i) << 4) as i32 >> 4;
        self.points[bg] = [reference(0), reference(1)];
    }

    /// Follow the windows on any line, also below the picture.
    pub fn follow_windows(&mut self, line: u16, io: &[u8]) {
        let engine = engine(self.b, io);
        for (i, is_inside) in self.window_rows.iter_mut().enumerate() {
            let rows = engine.reg16(0x44 + 2 * i);
            if line == rows & 0xFF {
                *is_inside = false;
            } else if line == rows >> 8 {
                *is_inside = true;
            }
        }
    }

    /// Draw line `y`, with the registers as they are now.
    pub fn draw_line(&mut self, y: usize, from: &Sources) {
        let engine = engine(self.b, from.io);
        let dispcnt = engine.reg32(0);
        let mode = (dispcnt >> 16) & if self.b { 1 } else { 3 };
        let is_blank = dispcnt & 0x80 != 0;
        // The capture of engine A is on, and not of the 3D picture alone.
        let is_captured = !self.b && engine.reg32(0x64) & (1 << 31 | 1 << 24) == 1 << 31;
        let layers = match mode == 1 || is_captured {
            true if !is_blank => self.draw_layers(&engine, dispcnt, y, from),
            _ => [0x7FFF; WIDTH],
        };
        self.picture[y * WIDTH..][..WIDTH].copy_from_slice(&layers);
        let mut line: Line = match mode {
            1 => layers,
            2 => {
                // VRAM display: a bitmap straight from bank A to D
                let bank = LCDC_OFFSETS[(dispcnt >> 18 & 3) as usize] + (2 * y * WIDTH) as u32;
                std::array::from_fn(|x| from.vram.read16(Region::Lcdc, bank + 2 * x as u32))
            }
            // Display off, blank, or main memory display (not yet): white
            _ => [0x7FFF; WIDTH],
        };
        if mode != 0 {
            master_brightness(engine.reg16(0x6C), &mut line);
        }
        for (pixel, color) in self.screen[y * WIDTH..][..WIDTH].iter_mut().zip(line) {
            *pixel = bgr555(color);
        }
        for (bg, point) in self.points.iter_mut().enumerate() {
            for (i, v) in point.iter_mut().enumerate() {
                let step = engine.reg16(0x22 + 0x10 * bg + 4 * i) as i16;
                *v = v.wrapping_add(step.into());
            }
        }
    }

    fn draw_layers(&mut self, engine: &Engine, dispcnt: u32, y: usize, from: &Sources) -> Line {
        let (bg_palette, obj_palette) =
            from.palette[if self.b { 0x400 } else { 0 }..][..0x400].split_at(0x200);
        let mosaic = engine.reg16(0x4C);
        let mut sprites = [SpritePixel::default(); WIDTH];
        let mut sprite_window = [false; WIDTH];
        if dispcnt & 0x1000 != 0 {
            let oam = &from.oam[if self.b { 0x400 } else { 0 }..][..0x400];
            let out = (&mut sprites, &mut sprite_window);
            draw_sprites(
                engine,
                dispcnt,
                y,
                mosaic >> 8,
                obj_palette,
                oam,
                from.vram,
                out,
            );
        }
        let windows = self.windows(engine, dispcnt, &sprite_window);

        let backdrop = Top {
            color: palette_color(bg_palette, 0),
            layer: BACKDROP,
            shine: Shine::No,
        };
        // The pixel in front and the one behind it
        let mut tops = [[backdrop; 2]; WIDTH];
        let mut put = |x: usize, top: Top| {
            if windows[x] >> top.layer & 1 != 0 {
                tops[x] = [top, tops[x][0]];
            }
        };
        let is_on = |bg: usize| dispcnt & 0x100 << bg != 0;
        let priority = |bg: usize| engine.reg16(8 + 2 * bg) & 3;
        for prio in (0..4).rev() {
            // Of equal priority, the lower number is in front, and sprites are first.
            for bg in (0..4).rev().filter(|&bg| is_on(bg) && priority(bg) == prio) {
                let layer = bg as u32;
                if bg == 0 && !self.b && dispcnt & 8 != 0 {
                    // The 3D picture, which BG0HOFS moves sideways
                    let hofs = (engine.reg16(0x10) << 7) as i16 >> 7;
                    for x in 0..WIDTH {
                        let sx = x as i32 + i32::from(hofs);
                        if !(0..WIDTH as i32).contains(&sx) {
                            continue;
                        }
                        let pixel = from.three_d[y * WIDTH + sx as usize];
                        let alpha = (pixel >> 16) as u8;
                        if alpha != 0 {
                            let color = pixel as u16 & 0x7FFF;
                            let shine = Shine::ThreeD(alpha);
                            put(
                                x,
                                Top {
                                    color,
                                    layer,
                                    shine,
                                },
                            );
                        }
                    }
                    continue;
                }
                let line = self.background(engine, dispcnt, bg, y, mosaic, bg_palette, from.vram);
                for (x, &pixel) in line.iter().enumerate() {
                    if pixel & OPAQUE != 0 {
                        let (color, shine) = (pixel & 0x7FFF, Shine::No);
                        put(
                            x,
                            Top {
                                color,
                                layer,
                                shine,
                            },
                        );
                    }
                }
            }
            for (x, sprite) in sprites.iter().enumerate() {
                if sprite.color & OPAQUE != 0 && u16::from(sprite.priority) == prio {
                    let (color, shine) = (sprite.color & 0x7FFF, sprite.shine);
                    let layer = SPRITES;
                    put(
                        x,
                        Top {
                            color,
                            layer,
                            shine,
                        },
                    );
                }
            }
        }
        let effects = Effects::new(engine);
        std::array::from_fn(|x| effects.color(tops[x], windows[x] & EFFECTS != 0))
    }

    /// What may be drawn at each pixel, as in WININ and WINOUT
    fn windows(&mut self, engine: &Engine, dispcnt: u32, sprites: &[bool; WIDTH]) -> [u8; WIDTH] {
        if dispcnt & 0xE000 == 0 {
            return [0x3F; WIDTH];
        }
        let inside = [0x48, 0x49].map(|at| engine.regs[at]);
        let [outside, in_sprites] = [0x4A, 0x4B].map(|at| engine.regs[at]);
        let columns = [0x40, 0x42].map(|at| engine.reg16(at));
        std::array::from_fn(|x| {
            for (is_inside, columns) in self.window_columns.iter_mut().zip(columns) {
                if x as u16 == columns & 0xFF {
                    *is_inside = false;
                } else if x as u16 == columns >> 8 {
                    *is_inside = true;
                }
            }
            for i in 0..2 {
                let is_on = dispcnt & 0x2000 << i != 0;
                if is_on && self.window_rows[i] && self.window_columns[i] {
                    return inside[i];
                }
            }
            if dispcnt & 0x8000 != 0 && sprites[x] {
                in_sprites
            } else {
                outside
            }
        })
    }

    /// Line `y` of a background that is not the 3D picture, with [`OPAQUE`]
    #[allow(clippy::too_many_arguments)]
    fn background(
        &self,
        engine: &Engine,
        dispcnt: u32,
        bg: usize,
        y: usize,
        mosaic: u16,
        palette: &[u8],
        vram: &Vram,
    ) -> Line {
        let mut line = [0; WIDTH];
        let bgcnt = engine.reg16(8 + 2 * bg);
        let region = engine.region(Region::BgA, Region::BgB);
        let resolve = |pixel: Pixel| {
            OPAQUE
                | match pixel {
                    Pixel::Index(index) => palette_color(palette, index),
                    Pixel::Direct(color) => color,
                }
        };
        // Lines of a mosaic repeat the first one of their block.
        let has_mosaic = bgcnt & 0x40 != 0;
        let down = if has_mosaic {
            y % (usize::from(mosaic >> 4 & 0xF) + 1)
        } else {
            0
        };
        let mode = dispcnt & 7;
        let is_text = bg < 2 || bg == 2 && matches!(mode, 0 | 1 | 3) || bg == 3 && mode == 0;
        if is_text {
            text_line(
                engine,
                dispcnt,
                bg,
                bgcnt,
                y - down,
                vram,
                region,
                |x, pixel| {
                    line[x] = resolve(pixel);
                },
            );
        } else {
            let is_affine = bg == 3 && matches!(mode, 1 | 2) || bg == 2 && matches!(mode, 2 | 4);
            let is_extended = bg == 3 && matches!(mode, 3..=5) || bg == 2 && mode == 5;
            let is_large = bg == 2 && mode == 6 && !self.b;
            let param = |i: usize| i32::from(engine.reg16(0x10 * bg + 2 * i) as i16);
            let [x0, y0] = self.points[bg - 2];
            let back = |step: i32| step.wrapping_mul(down as i32);
            let (x0, y0) = (
                x0.wrapping_sub(back(param(1))),
                y0.wrapping_sub(back(param(3))),
            );
            for (x, out) in line.iter_mut().enumerate() {
                let along = |from: i32, step: i32| {
                    i64::from(from.wrapping_add(step.wrapping_mul(x as i32)) >> 8)
                };
                let point = (along(x0, param(0)), along(y0, param(2)));
                let pixel = if is_large {
                    large_bitmap_pixel(bgcnt, point, vram)
                } else if is_extended && bgcnt & 0x80 != 0 {
                    bitmap_pixel(bgcnt, point, vram, region)
                } else if is_affine || is_extended {
                    affine_tile_pixel(engine, dispcnt, bg, bgcnt, point, vram, is_extended)
                } else {
                    None
                };
                *out = pixel.map_or(0, resolve);
            }
        }
        if has_mosaic {
            let size = usize::from(mosaic & 0xF) + 1;
            for x in 0..WIDTH {
                line[x] = line[x - x % size];
            }
        }
        line
    }
}

/// BLDCNT, BLDALPHA and BLDY
struct Effects {
    control: u16,
    weights: [u32; 2],
    light: u32,
}

impl Effects {
    fn new(engine: &Engine) -> Self {
        let weight = |at: usize| u32::from(engine.regs[at] & 0x1F).min(16);
        Self {
            control: engine.reg16(0x50),
            weights: [weight(0x52), weight(0x53)],
            light: weight(0x54),
        }
    }

    fn color(&self, [top, behind]: [Top; 2], is_on: bool) -> u16 {
        let shines_on = self.control >> 8 >> behind.layer & 1 != 0;
        let [a, b] = self.weights;
        // Each channel of two colors, in parts of 2 to the power of `bits`
        let mix = |a: u32, b: u32, bits: u32| {
            each_channel(top.color, behind.color, |x, y| (x * a + y * b) >> bits)
        };
        match top.shine {
            Shine::Blended if shines_on => return mix(a, b, 4),
            Shine::Weight(weight) if shines_on => {
                return mix(weight.into(), 16 - u32::from(weight), 4)
            }
            Shine::ThreeD(alpha) if shines_on => {
                let a = u32::from(alpha) + 1;
                return mix(a, 32 - a, 5);
            }
            _ => {}
        }
        if !is_on || self.control >> top.layer & 1 == 0 {
            return top.color;
        }
        match self.control >> 6 & 3 {
            1 if shines_on => mix(a, b, 4),
            2 => each_channel(top.color, 0, |x, _| x + (((31 - x) * self.light) >> 4)),
            3 => each_channel(top.color, 0, |x, _| x - ((x * self.light) >> 4)),
            _ => top.color,
        }
    }
}

/// A color made from the red, green and blue of two
fn each_channel(a: u16, b: u16, f: impl Fn(u32, u32) -> u32) -> u16 {
    let channel = |at: u16| {
        let value = f(u32::from(a >> at & 31), u32::from(b >> at & 31));
        (value.min(31) as u16) << at
    };
    channel(0) | channel(5) | channel(10)
}

/// Registers of an engine
struct Engine<'a> {
    regs: &'a [u8],
    /// Engine B
    b: bool,
}

impl Engine<'_> {
    fn reg16(&self, offset: usize) -> u16 {
        u16::from_le_bytes([self.regs[offset], self.regs[offset + 1]])
    }

    fn reg32(&self, offset: usize) -> u32 {
        u32::from_le_bytes(self.regs[offset..offset + 4].try_into().unwrap())
    }

    fn region(&self, a: Region, b: Region) -> Region {
        if self.b {
            b
        } else {
            a
        }
    }
}

fn engine(b: bool, io: &[u8]) -> Engine<'_> {
    let base = if b { 0x1000 } else { 0 };
    Engine {
        regs: &io[base..base + 0x70],
        b,
    }
}

/// Fade a picture to white or black by MASTER_BRIGHT
fn master_brightness(control: u16, line: &mut Line) {
    let factor = u32::from(control & 0x1F).min(16);
    let up = match control >> 14 {
        1 => true,
        2 => false,
        _ => return,
    };
    if factor == 0 {
        return;
    }
    for c in line {
        let channel = |shift: u16| {
            let v = u32::from(*c >> shift & 0x1F);
            let v = if up {
                v + (31 - v) * factor / 16
            } else {
                v - v * factor / 16
            };
            (v as u16) << shift
        };
        *c = channel(0) | channel(5) | channel(10);
    }
}

/// A 15-bit color from palette RAM
fn palette_color(palette: &[u8], index: usize) -> u16 {
    u16::from_le_bytes([palette[2 * index], palette[2 * index + 1]])
}

enum Pixel {
    Index(usize),
    Direct(u16),
}

/// A color of the extended palettes: `slot` (BG 0-3, or 0 for sprites),
/// palette 0-15, index 0-255
fn extended_color(vram: &Vram, region: Region, slot: u32, palette: u32, index: u32) -> u16 {
    vram.read16(region, slot * 0x2000 + palette * 0x200 + index * 2)
}

/// Draw line `y` of a text background, a tile at a time. `put` gets its pixels that are
/// not transparent.
#[allow(clippy::too_many_arguments)]
#[inline(always)]
fn text_line(
    engine: &Engine,
    dispcnt: u32,
    bg: usize,
    bgcnt: u16,
    y: usize,
    vram: &Vram,
    region: Region,
    mut put: impl FnMut(usize, Pixel),
) {
    let (mut char_base, mut screen_base) = (
        u32::from((bgcnt >> 2) & 0xF) * 0x4000,
        u32::from((bgcnt >> 8) & 0x1F) * 0x800,
    );
    if !engine.b {
        char_base += ((dispcnt >> 24) & 7) * 0x1_0000;
        screen_base += ((dispcnt >> 27) & 7) * 0x1_0000;
    }
    let size = bgcnt >> 14;
    let width = if size & 1 != 0 { 512 } else { 256 };
    let height = if size & 2 != 0 { 512 } else { 256 };
    let hofs = usize::from(engine.reg16(0x10 + 4 * bg) & 0x1FF);
    let vofs = usize::from(engine.reg16(0x12 + 4 * bg) & 0x1FF);
    let sy = (y + vofs) % height;
    let mut x = 0;
    while x < WIDTH {
        let sx = (x + hofs) % width;
        let block = sx / 256 + sy / 256 * (width / 256);
        let entry_at =
            screen_base + (block * 0x800 + ((sy % 256) / 8 * 32 + (sx % 256) / 8) * 2) as u32;
        let entry = vram.read16(region, entry_at);
        let tile = u32::from(entry & 0x3FF);
        let flip_x = if entry & 0x400 != 0 { 7 } else { 0 };
        let flip_y = if entry & 0x800 != 0 { 7 } else { 0 };
        let py = (sy % 8) as u32 ^ flip_y;
        let palette = u32::from(entry >> 12);
        let first = sx % 8;
        // A line of a tile is always inside a page of VRAM.
        let pixels = first..8.min(first + WIDTH - x);
        let start = x;
        x += pixels.len();
        if bgcnt & 0x80 != 0 {
            let row = vram.read_row::<8>(region, char_base + tile * 64 + py * 8);
            for px in pixels {
                let index = row[px ^ flip_x];
                if index == 0 {
                    continue;
                }
                let pixel = if dispcnt & (1 << 30) != 0 {
                    // Extended palettes: BG0 and BG1 can take slots 2 and 3
                    let slot = bg as u32 + if bg < 2 && bgcnt & 0x2000 != 0 { 2 } else { 0 };
                    let ext = engine.region(Region::BgExtA, Region::BgExtB);
                    Pixel::Direct(extended_color(vram, ext, slot, palette, u32::from(index)))
                } else {
                    Pixel::Index(usize::from(index))
                };
                put(start + px - first, pixel);
            }
        } else {
            let row = vram.read_row::<4>(region, char_base + tile * 32 + py * 4);
            let row = u32::from_le_bytes(row);
            if row == 0 {
                continue;
            }
            for px in pixels {
                let index = row >> (4 * (px ^ flip_x)) & 0xF;
                if index != 0 {
                    put(
                        start + px - first,
                        Pixel::Index((palette * 16 + index) as usize),
                    );
                }
            }
        }
    }
}

/// A point inside a `width`×`height` background, wrapped if BGCNT says so
fn inside(bgcnt: u16, (tx, ty): (i64, i64), width: i64, height: i64) -> Option<(u32, u32)> {
    if bgcnt & 0x2000 != 0 {
        Some((tx.rem_euclid(width) as u32, ty.rem_euclid(height) as u32))
    } else if (0..width).contains(&tx) && (0..height).contains(&ty) {
        Some((tx as u32, ty as u32))
    } else {
        None
    }
}

/// Pixel of an affine background of tiles: 8-bit map entries, or for an
/// extended one 16-bit entries with flips and a palette
fn affine_tile_pixel(
    engine: &Engine,
    dispcnt: u32,
    bg: usize,
    bgcnt: u16,
    point: (i64, i64),
    vram: &Vram,
    extended: bool,
) -> Option<Pixel> {
    let region = engine.region(Region::BgA, Region::BgB);
    let size = 128i64 << (bgcnt >> 14);
    let (tx, ty) = inside(bgcnt, point, size, size)?;
    let (mut char_base, mut screen_base) = (
        u32::from((bgcnt >> 2) & 0xF) * 0x4000,
        u32::from((bgcnt >> 8) & 0x1F) * 0x800,
    );
    if !engine.b {
        char_base += ((dispcnt >> 24) & 7) * 0x1_0000;
        screen_base += ((dispcnt >> 27) & 7) * 0x1_0000;
    }
    let cell = (ty / 8) * (size as u32 / 8) + tx / 8;
    let (mut px, mut py) = (tx % 8, ty % 8);
    if !extended {
        let tile = u32::from(vram.read_region(region, screen_base + cell));
        let index = vram.read_region(region, char_base + tile * 64 + py * 8 + px);
        return (index != 0).then(|| Pixel::Index(usize::from(index)));
    }
    let entry = vram.read16(region, screen_base + cell * 2);
    if entry & 0x400 != 0 {
        px = 7 - px;
    }
    if entry & 0x800 != 0 {
        py = 7 - py;
    }
    let tile = u32::from(entry & 0x3FF);
    let index = vram.read_region(region, char_base + tile * 64 + py * 8 + px);
    if index == 0 {
        return None;
    }
    if dispcnt & (1 << 30) != 0 {
        let ext = engine.region(Region::BgExtA, Region::BgExtB);
        let color = extended_color(
            vram,
            ext,
            bg as u32,
            u32::from(entry >> 12),
            u32::from(index),
        );
        return Some(Pixel::Direct(color));
    }
    Some(Pixel::Index(usize::from(index)))
}

/// A pixel of the bitmap that fills the VRAM of engine A
fn large_bitmap_pixel(bgcnt: u16, point: (i64, i64), vram: &Vram) -> Option<Pixel> {
    let (width, height) = if bgcnt & 0x4000 != 0 {
        (1024, 512)
    } else {
        (512, 1024)
    };
    let (x, y) = inside(bgcnt, point, width, height)?;
    let index = vram.read_region(Region::BgA, y * width as u32 + x);
    (index != 0).then_some(Pixel::Index(index.into()))
}

/// A pixel of an extended bitmap background through its affine transform
fn bitmap_pixel(bgcnt: u16, point: (i64, i64), vram: &Vram, region: Region) -> Option<Pixel> {
    let (width, height) = match bgcnt >> 14 {
        0 => (128, 128),
        1 => (256, 256),
        2 => (512, 256),
        _ => (512, 512),
    };
    let (tx, ty) = inside(bgcnt, point, width, height)?;
    let base = u32::from((bgcnt >> 8) & 0x1F) * 0x4000;
    let i = ty * width as u32 + tx;
    if bgcnt & 4 != 0 {
        let c = vram.read16(region, base + 2 * i);
        (c & 0x8000 != 0).then_some(Pixel::Direct(c))
    } else {
        let index = vram.read_region(region, base + i);
        (index != 0).then_some(Pixel::Index(usize::from(index)))
    }
}

/// Width and height of a sprite by its shape and size
const SPRITE_SIZES: [[(i32, i32); 4]; 3] = [
    [(8, 8), (16, 16), (32, 32), (64, 64)],
    [(16, 8), (32, 8), (32, 16), (64, 32)],
    [(8, 16), (8, 32), (16, 32), (32, 64)],
];

/// The sprites of line `y`, and where sprites make a window. Of two sprites the one of
/// higher priority wins, then the one earlier in OAM.
#[allow(clippy::too_many_arguments)]
fn draw_sprites(
    engine: &Engine,
    dispcnt: u32,
    y: usize,
    mosaic: u16,
    palette: &[u8],
    oam: &[u8],
    vram: &Vram,
    (out, window): (&mut [SpritePixel; WIDTH], &mut [bool; WIDTH]),
) {
    let region = engine.region(Region::ObjA, Region::ObjB);
    let ext_region = engine.region(Region::ObjExtA, Region::ObjExtB);
    let attr =
        |n: usize, i: usize| u16::from_le_bytes([oam[n * 8 + i * 2], oam[n * 8 + i * 2 + 1]]);
    for n in 0..128 {
        let (a0, a1, a2) = (attr(n, 0), attr(n, 1), attr(n, 2));
        let affine = a0 & 0x100 != 0;
        if !affine && a0 & 0x200 != 0 {
            continue; // Hidden
        }
        let mode = (a0 >> 10) & 3;
        let shape = usize::from(a0 >> 14);
        if shape == 3 {
            continue;
        }
        let (w, h) = SPRITE_SIZES[shape][usize::from(a1 >> 14)];
        let double = affine && a0 & 0x200 != 0;
        let (bw, bh) = if double { (2 * w, 2 * h) } else { (w, h) };
        let mut row = (y as i32 - i32::from(a0 & 0xFF)) & 0xFF;
        if row >= bh {
            continue;
        }
        let sx = i32::from(a1 & 0x1FF);
        let sx = if sx >= 256 { sx - 512 } else { sx };
        let across = if a0 & 0x1000 != 0 {
            row = (row - y as i32 % (i32::from(mosaic >> 4 & 0xF) + 1)).max(0);
            i32::from(mosaic & 0xF) + 1
        } else {
            1
        };
        let priority = (a2 >> 10 & 3) as u8;
        let tile = u32::from(a2 & 0x3FF);
        let color8 = a0 & 0x2000 != 0;
        let shine = match mode {
            1 => Shine::Blended,
            3 if a2 >> 12 == 0 => continue, // Not seen at all
            3 => Shine::Weight((a2 >> 12) as u8 + 1),
            _ => Shine::No,
        };
        // Affine parameters: PA, PB, PC, PD in attribute 3 of 4 entries
        let params = if affine {
            let group = usize::from((a1 >> 9) & 0x1F) * 4;
            [0, 1, 2, 3].map(|i| i32::from(attr(group + i, 3) as i16))
        } else {
            [0x100, 0, 0, 0x100]
        };
        for col in (-sx).max(0)..bw.min(WIDTH as i32 - sx) {
            let x = (sx + col) as usize;
            let old = &out[x];
            if mode != 2 && old.color & OPAQUE != 0 && old.priority <= priority {
                continue;
            }
            let col = (col - x as i32 % across).max(0);
            // The sprite's own pixel
            let (tx, ty) = if affine {
                let (cx, cy) = (col - bw / 2, row - bh / 2);
                let tx = (params[0] * cx + params[1] * cy) >> 8;
                let ty = (params[2] * cx + params[3] * cy) >> 8;
                (tx + w / 2, ty + h / 2)
            } else {
                let tx = if a1 & 0x1000 != 0 { w - 1 - col } else { col };
                let ty = if a1 & 0x2000 != 0 { h - 1 - row } else { row };
                (tx, ty)
            };
            if !(0..w).contains(&tx) || !(0..h).contains(&ty) {
                continue;
            }
            let (tx, ty) = (tx as u32, ty as u32);
            let color = if mode == 3 {
                let at = bitmap_sprite_address(dispcnt, tile, w as u32)
                    + (ty * bitmap_stride(dispcnt, w as u32) + tx) * 2;
                let color = vram.read16(region, at);
                if color & OPAQUE == 0 {
                    continue;
                }
                color
            } else {
                let place = (w as u32, tx, ty);
                let index = sprite_index(dispcnt, engine.b, tile, color8, place, vram, region);
                if index == 0 {
                    continue;
                }
                if mode == 2 {
                    window[x] = true;
                    continue;
                }
                if !color8 {
                    palette_color(palette, usize::from(a2 >> 12) * 16 + index as usize)
                } else if dispcnt & (1 << 31) != 0 {
                    extended_color(vram, ext_region, 0, u32::from(a2 >> 12), index)
                } else {
                    palette_color(palette, index as usize)
                }
            };
            out[x] = SpritePixel {
                color: color | OPAQUE,
                priority,
                shine,
            };
        }
    }
}

/// Palette index of a tiled sprite's pixel (`tx`, `ty`) when it is `w` wide
fn sprite_index(
    dispcnt: u32,
    b: bool,
    tile: u32,
    color8: bool,
    (w, tx, ty): (u32, u32, u32),
    vram: &Vram,
    region: Region,
) -> u32 {
    let tile_bytes = if color8 { 64 } else { 32 };
    let tiles_across = w / 8;
    let n = (ty / 8)
        * if dispcnt & 0x10 != 0 {
            tiles_across
        } else {
            32 / (tile_bytes / 32)
        }
        + tx / 8;
    let base = if dispcnt & 0x10 != 0 {
        // 1D: tile numbers count in steps of the boundary
        let shift = (dispcnt >> 20) & 3;
        let shift = if b { shift.min(2) } else { shift };
        tile * (32 << shift) + n * tile_bytes
    } else {
        tile * 32 + n * tile_bytes
    };
    let (px, py) = (tx % 8, ty % 8);
    if color8 {
        u32::from(vram.read_region(region, base + py * 8 + px))
    } else {
        let byte = vram.read_region(region, base + py * 4 + px / 2);
        u32::from(if px & 1 != 0 { byte >> 4 } else { byte & 0xF })
    }
}

/// Start of a bitmap sprite
fn bitmap_sprite_address(dispcnt: u32, tile: u32, _w: u32) -> u32 {
    if dispcnt & 0x40 != 0 {
        tile * (128 << ((dispcnt >> 22) & 1))
    } else if dispcnt & 0x20 != 0 {
        (tile & 0x1F) * 0x10 + (tile & 0x3E0) * 0x80
    } else {
        (tile & 0xF) * 0x10 + (tile & 0x3F0) * 0x80
    }
}

/// Pixels from one row of a bitmap sprite to the next
fn bitmap_stride(dispcnt: u32, w: u32) -> u32 {
    if dispcnt & 0x40 != 0 {
        w
    } else if dispcnt & 0x20 != 0 {
        256
    } else {
        128
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io() -> Vec<u8> {
        vec![0; 0x2000]
    }

    /// A whole picture with the same registers
    fn render(
        b: bool,
        io: &[u8],
        palette: &[u8],
        oam: &[u8],
        vram: &Vram,
        three_d: &[u32],
    ) -> Vec<u32> {
        let mut engine = Engine2d::new(b);
        let from = Sources {
            io,
            palette,
            oam,
            vram,
            three_d,
        };
        engine.place(0, io);
        engine.place(1, io);
        for y in 0..263 {
            engine.follow_windows(y, io);
            if usize::from(y) < HEIGHT {
                engine.draw_line(y.into(), &from);
            }
        }
        engine.screen
    }

    #[test]
    fn display_off_is_white_and_vram_display_shows_bank_a() {
        let mut vram = Vram::default();
        let mut io = io();
        let palette = vec![0; 0x800];
        assert!(render(false, &io, &palette, &[0; 0x800], &vram, &[])
            .iter()
            .all(|&c| c == 0xFFFF_FFFF));
        vram.set_control(0, 0x80);
        vram.write(0x0680_0002, 0x1F); // second pixel red
        io[2] = 2; // DISPCNT: VRAM display, bank A
        let picture = render(false, &io, &palette, &[0; 0x800], &vram, &[]);
        assert_eq!((picture[0], picture[1]), (0xFF00_0000, 0xFFFF_0000));
    }

    #[test]
    fn text_background_with_scrolling_and_priority() {
        let mut vram = Vram::default();
        vram.set_control(7, 0x81); // H: engine B BG
        let mut io = io();
        let mut palette = vec![0; 0x800];
        // Engine B palette: 0 backdrop blue, 1 red, 17 green
        palette[0x400..0x402].copy_from_slice(&0x7C00u16.to_le_bytes());
        palette[0x402..0x404].copy_from_slice(&0x001Fu16.to_le_bytes());
        palette[0x422..0x424].copy_from_slice(&0x03E0u16.to_le_bytes());
        // Tile 1: every pixel color 1; map at $0800, tiles at $4000
        for i in 0..32 {
            vram.write(0x0620_4000 + 32 + i, 0x11);
        }
        vram.write(0x0620_0800, 1); // BG0 top left tile 1, palette 0
        vram.write(0x0620_0802, 1); // second tile...
        vram.write(0x0620_0803, 0x10); // ...with palette 1
        io[0x1002] = 1; // DISPCNT B: graphics
        io[0x1001] = 1; // BG0 on
        io[0x1008] = 1 << 2; // BG0CNT: tiles at 16 KB
        io[0x1009] = 1; // map at 2 KB
        let picture = render(true, &io, &palette, &[0; 0x800], &vram, &[]);
        assert_eq!(picture[0], 0xFFFF_0000);
        assert_eq!(picture[8], 0xFF00_FF00);
        assert_eq!(picture[16], 0xFF00_00FF, "backdrop");
        // Scrolled 4 pixels right
        io[0x1010] = 4;
        let picture = render(true, &io, &palette, &[0; 0x800], &vram, &[]);
        assert_eq!(picture[4], 0xFF00_FF00);
    }

    #[test]
    fn sprites_in_front_of_the_backdrop_and_master_brightness() {
        let mut vram = Vram::default();
        vram.set_control(1, 0x82); // B: engine A OBJ
        let mut io = io();
        let mut palette = vec![0; 0x800];
        // OBJ palette 2, color 3: red
        palette[0x200 + 2 * (2 * 16 + 3)..][..2].copy_from_slice(&0x001Fu16.to_le_bytes());
        // Tile 4 (2D mapping): every pixel color 3
        for i in 0..32 {
            vram.write(0x0640_0000 + 4 * 32 + i, 0x33);
        }
        let mut oam = vec![0; 0x800];
        // Sprite 0: 8x8 at (10, 20), tile 4, palette 2; the rest hidden
        for n in 1..128 {
            oam[n * 8 + 1] = 0x02;
        }
        oam[0] = 20;
        oam[2] = 10;
        oam[4] = 4;
        oam[5] = 0x20;
        io[2] = 1; // DISPCNT: graphics
        io[1] = 0x10; // OBJ on
        let picture = render(false, &io, &palette, &oam, &vram, &[]);
        assert_eq!(picture[20 * WIDTH + 10], 0xFFFF_0000);
        assert_eq!(picture[20 * WIDTH + 18], 0xFF00_0000, "backdrop");
        assert_eq!(picture[28 * WIDTH + 10], 0xFF00_0000);
        // Flipped and moved: still 8x8 of red
        oam[3] = 0x10;
        assert_eq!(
            render(false, &io, &palette, &oam, &vram, &[])[20 * WIDTH + 17],
            0xFFFF_0000
        );
        // Fully faded to white
        io[0x6C] = 16;
        io[0x6D] = 0x40;
        assert!(render(false, &io, &palette, &oam, &vram, &[])
            .iter()
            .all(|&c| c == 0xFFFF_FFFF));
    }

    /// Alice in Wonderland shows bank D, and captures what engine A draws to it.
    #[test]
    fn the_capture_gets_the_layers_while_vram_is_shown() {
        let mut vram = Vram::default();
        vram.set_control(3, 0x80); // D: for the CPU
        vram.write(0x0686_0000, 0x1F);
        let mut io = io();
        // DISPCNT: VRAM display of bank D
        io[2] = 2 | 3 << 2;
        let mut palette = vec![0; 0x800];
        palette[..2].copy_from_slice(&0x03E0u16.to_le_bytes());
        // DISPCAPCNT: engine A's picture to bank D, 256x192
        io[0x64..0x68].copy_from_slice(&(1u32 << 31 | 3 << 20 | 3 << 16).to_le_bytes());
        let mut engine = Engine2d::new(false);
        let from = Sources {
            io: &io,
            palette: &palette,
            oam: &[2; 0x800],
            vram: &vram,
            three_d: &[],
        };
        engine.draw_line(0, &from);
        assert_eq!(engine.screen[0], 0xFFFF_0000);
        assert_eq!(engine.picture[0], 0x03E0);
    }

    const RED: u32 = 0xFFFF_0000;
    const GREEN: u32 = 0xFF00_FF00;
    const BLUE: u32 = 0xFF00_00FF;

    struct Scene {
        io: Vec<u8>,
        palette: Vec<u8>,
        oam: Vec<u8>,
        vram: Vram,
    }

    impl Scene {
        /// Engine B with a blue backdrop, a red BG0 in front of a green BG1, both of one
        /// color, and a tile for sprites of the same red
        fn new() -> Self {
            let mut vram = Vram::default();
            vram.set_control(2, 0x84); // C: engine B BG
            vram.set_control(3, 0x84); // D: engine B OBJ
            for i in 0..32 {
                vram.write(0x0620_4000 + 32 + i, 0x11);
                vram.write(0x0620_4000 + 64 + i, 0x22);
                vram.write(0x0660_0000 + 32 + i, 0x11);
            }
            for i in 0..0x400 {
                vram.write(0x0620_0000 + 2 * i, 1);
                vram.write(0x0620_0800 + 2 * i, 2);
            }
            let mut palette = vec![0; 0x800];
            for (at, color) in [
                (0x400, 0x7C00u16),
                (0x402, 0x1F),
                (0x404, 0x3E0),
                (0x602, 0x1F),
            ] {
                palette[at..at + 2].copy_from_slice(&color.to_le_bytes());
            }
            let mut oam = vec![0; 0x800];
            (0..256).for_each(|n| oam[n * 8 + 1] = 2); // hidden
            let mut scene = Self {
                io: io(),
                palette,
                oam,
                vram,
            };
            scene.set(0, 0x0300); // BG0 and BG1
            scene.set(2, 1);
            scene.set(8, 1 << 2); // tiles at 16 KB
            scene.set(0xA, 1 << 8 | 1 << 2 | 1); // behind BG0
            scene
        }

        fn set(&mut self, at: usize, value: u16) {
            self.io[0x1000 + at..][..2].copy_from_slice(&value.to_le_bytes());
        }

        /// An 8 x 8 sprite at (x, 0) of tile 1
        fn sprite(&mut self, x: u8, mode: u8) {
            self.oam[0x400..0x406].copy_from_slice(&[0, mode << 2, x, 0, 1, 0]);
        }

        fn line(&self, y: usize) -> Vec<u32> {
            let picture = render(true, &self.io, &self.palette, &self.oam, &self.vram, &[]);
            picture[y * WIDTH..][..WIDTH].to_vec()
        }
    }

    #[test]
    fn windows_hide_layers() {
        let mut scene = Scene::new();
        scene.set(0, 0xA300 | 0x1000); // window 0 and that of sprites
        scene.set(0x40, 10 << 8 | 20);
        scene.set(0x44, 5 << 8 | 7);
        scene.set(0x48, 0x02); // in window 0: BG1
        scene.set(0x4A, 0x3F01); // outside: BG0, and in the sprite's window everything
        let line = scene.line(5);
        assert_eq!(
            [line[9], line[10], line[19], line[20]],
            [RED, GREEN, GREEN, RED]
        );
        assert_eq!(scene.line(4)[10], RED);
        assert_eq!(scene.line(7)[10], RED);
        // From the right side to the left
        scene.set(0x40, 250 << 8 | 4);
        let line = scene.line(6);
        assert_eq!([line[3], line[4], line[250]], [GREEN, RED, GREEN]);
        // A window in the form of a sprite, which is not seen itself
        scene.set(0x4A, 0x0200);
        scene.sprite(30, 2);
        let line = scene.line(0);
        assert_eq!([line[29], line[30], line[38]], [BLUE, GREEN, BLUE]);
    }

    #[test]
    fn colors_are_blended() {
        let mut scene = Scene::new();
        scene.set(0x50, 1 << 9 | 1 << 6 | 1); // BG0 over BG1
        scene.set(0x52, 4 << 8 | 8);
        assert_eq!(scene.line(0)[0], bgr555(7 << 5 | 15));
        // Not where a window turns it off
        scene.set(0, 0x2300);
        scene.set(0x4A, 0x1F);
        assert_eq!(scene.line(0)[0], RED);
        scene.set(0, 0x0300);
        // Brighter and darker
        scene.set(0x50, 2 << 6 | 1);
        scene.set(0x54, 8);
        assert_eq!(scene.line(0)[0], bgr555(15 << 10 | 15 << 5 | 31));
        scene.set(0x50, 3 << 6 | 1);
        assert_eq!(scene.line(0)[0], bgr555(16));
        // A sprite that is blended by itself, over BG1
        scene.set(0, 0x1200);
        scene.set(0x50, 1 << 9);
        scene.sprite(0, 1);
        let line = scene.line(0);
        assert_eq!([line[7], line[8]], [bgr555(7 << 5 | 15), GREEN]);
    }

    #[test]
    fn the_3d_picture_shines_through_by_its_alpha() {
        let mut scene = Scene::new();
        scene.io.copy_within(0x1000..0x1070, 0);
        scene.vram.set_control(2, 0x81); // engine A
        scene.palette.copy_within(0x400.., 0);
        scene.io[0] = 8; // BG0 is 3D
        scene.io[0x50..0x52].copy_from_slice(&[0, 1 << 1]); // over BG1
        let three_d = vec![0x1F | 15 << 16; WIDTH * HEIGHT];
        let Scene {
            io,
            palette,
            oam,
            vram,
        } = &scene;
        let picture = render(false, io, palette, oam, vram, &three_d);
        assert_eq!(picture[0], bgr555(15 << 5 | 15));
    }

    #[test]
    fn mosaic_repeats_pixels() {
        let mut scene = Scene::new();
        scene.set(0, 0x0100);
        // Only the first pixel of the tile, on its first line
        for i in 0..32 {
            let pixel = if i == 0 { 1 } else { 0 };
            scene.vram.write(0x0620_4000 + 32 + i, pixel);
        }
        scene.set(0x4C, 1 << 4 | 2); // 3 x 2
        scene.set(8, 1 << 6 | 1 << 2);
        let line = scene.line(1);
        assert_eq!(line[..5], [RED, RED, RED, BLUE, BLUE]);
        assert_eq!(scene.line(2)[0], BLUE);
        // Blocks begin at the side of the screen: the one of pixel 8 starts at 6.
        assert_eq!(line[8], BLUE);
        assert_eq!(line[24], RED);
    }

    #[test]
    fn affine_backgrounds_move_from_line_to_line() {
        let mut vram = Vram::default();
        vram.set_control(0, 0x81); // A: engine A BG
        for at in 0..0x1_0000 {
            vram.write(0x0600_0000 + at, (at >> 8) as u8); // each line its number
        }
        let palette: Vec<u8> = (0..0x400u16)
            .flat_map(|i| (i & 0xFF).to_le_bytes())
            .collect();
        let mut io = io();
        io[0..4].copy_from_slice(&0x0001_0405u32.to_le_bytes()); // mode 5, BG2
        io[0xC..0xE].copy_from_slice(&0x4080u16.to_le_bytes()); // 256 x 256, 8 bits
        io[0x20..0x28].copy_from_slice(&[0, 1, 0, 0, 0, 0, 0, 1]); // PA and PD 1
        fn from<'a>(io: &'a [u8], palette: &'a [u8], vram: &'a Vram) -> Sources<'a> {
            Sources {
                io,
                palette,
                oam: &[0; 0x800],
                vram,
                three_d: &[],
            }
        }
        let mut engine = Engine2d::new(false);
        engine.place(0, &io);
        (0..10).for_each(|y| engine.draw_line(y, &from(&io, &palette, &vram)));
        // A program moves it in the middle of the picture.
        io[0x2D] = 100;
        engine.place(0, &io);
        (10..12).for_each(|y| engine.draw_line(y, &from(&io, &palette, &vram)));
        let first = |y: usize| engine.picture[y * WIDTH];
        assert_eq!([first(3), first(9), first(10), first(11)], [3, 9, 100, 101]);
    }
}

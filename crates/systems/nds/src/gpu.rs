//! VRAM and the two 2D engines.
//!
//! Engine A and engine B draw a 256×192 picture each from their registers
//! (engine A at $04000000, B at $04001000), BG palettes and VRAM. Done so
//! far: the display modes (off, graphics, VRAM display), text backgrounds
//! with 16 or 256 colors, affine and extended backgrounds (tiles or
//! bitmaps), sprites (tiles or bitmaps, affine too), extended palettes and
//! master brightness. The 3D engine is in `gpu3d`. Not yet:
//! windows, blending and mosaic.

use crate::bgr555;

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 192;

const KB: usize = 1024;
/// Sizes of VRAM banks A to I
const BANK_SIZES: [usize; 9] = [
    128 * KB,
    128 * KB,
    128 * KB,
    128 * KB,
    64 * KB,
    16 * KB,
    16 * KB,
    32 * KB,
    16 * KB,
];
/// Where each bank is in the LCDC area ($06800000), as a plain bank
const LCDC_OFFSETS: [u32; 9] = [
    0, 0x2_0000, 0x4_0000, 0x6_0000, 0x8_0000, 0x9_0000, 0x9_4000, 0x9_8000, 0xA_0000,
];

/// What a bank is mapped as
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Lcdc,
    BgA,
    ObjA,
    BgB,
    ObjB,
    /// Extended palettes: BG slots 0-3 of engine A and B, then OBJ
    BgExtA,
    BgExtB,
    ObjExtA,
    ObjExtB,
    /// 3D textures (512 KB in four slots) and their palettes (96 KB)
    Tex,
    TexPal,
    /// Banks C and D lent to the ARM7, at its $06000000
    Arm7,
}

const REGIONS: usize = 12;
/// Banks are mapped in pages of 16 KB
const PAGE: u32 = 0x4000;
/// Pages of each region, in the order of [`Region`]
const REGION_PAGES: [usize; REGIONS] = [41, 32, 16, 8, 8, 4, 2, 1, 1, 32, 6, 16];

/// Region of an ARM9 address from $06000000, and the offset in it
pub fn region_of(addr: u32) -> (Region, u32) {
    let offset = addr & 0xFF_FFFF;
    match offset >> 21 {
        0 => (Region::BgA, offset & 0x7_FFFF),
        1 => (Region::BgB, offset & 0x1_FFFF),
        2 => (Region::ObjA, offset & 0x3_FFFF),
        3 => (Region::ObjB, offset & 0x1_FFFF),
        _ => (Region::Lcdc, offset & 0xF_FFFF),
    }
}

/// Where VRAMCNT puts a bank, if somewhere the ARM9 or a 2D engine sees
fn mapping(bank: usize, control: u8) -> Option<(Region, u32)> {
    if control & 0x80 == 0 {
        return None;
    }
    let mst = control & if matches!(bank, 0 | 1 | 7 | 8) { 3 } else { 7 };
    let ofs = u32::from((control >> 3) & 3);
    let small = 0x4000 * (ofs & 1) + 0x1_0000 * (ofs >> 1);
    Some(match (bank, mst) {
        (_, 0) => (Region::Lcdc, LCDC_OFFSETS[bank]),
        (0..=3, 1) => (Region::BgA, 0x2_0000 * ofs),
        (0 | 1, 2) => (Region::ObjA, 0x2_0000 * (ofs & 1)),
        (0..=3, 3) => (Region::Tex, 0x2_0000 * ofs),
        (2 | 3, 2) => (Region::Arm7, 0x2_0000 * (ofs & 1)),
        (4, 3) => (Region::TexPal, 0),
        (5 | 6, 3) => (Region::TexPal, small),
        (2, 4) => (Region::BgB, 0),
        (3, 4) => (Region::ObjB, 0),
        (4, 1) => (Region::BgA, 0),
        (4, 2) => (Region::ObjA, 0),
        (4, 4) => (Region::BgExtA, 0),
        (5 | 6, 1) => (Region::BgA, small),
        (5 | 6, 2) => (Region::ObjA, small),
        (5 | 6, 4) => (Region::BgExtA, 0x4000 * (ofs & 1)),
        (5 | 6, 5) => (Region::ObjExtA, 0),
        (7, 1) => (Region::BgB, 0),
        (7, 2) => (Region::BgExtB, 0),
        (8, 1) => (Region::BgB, 0x8000),
        (8, 2) => (Region::ObjB, 0),
        (8, 3) => (Region::ObjExtB, 0),
        _ => return None,
    })
}

/// The nine VRAM banks and their VRAMCNT registers
#[derive(Debug)]
pub struct Vram {
    banks: Vec<Vec<u8>>,
    control: [u8; 9],
    /// For each region and 16 KB page of it: the bank there and where in it
    pages: Vec<Vec<Option<(u8, u32)>>>,
}

impl Default for Vram {
    fn default() -> Self {
        Self {
            banks: BANK_SIZES.iter().map(|&size| vec![0; size]).collect(),
            control: [0; 9],
            pages: REGION_PAGES.iter().map(|&n| vec![None; n]).collect(),
        }
    }
}

impl Vram {
    /// VRAMCNT of a bank (A = 0)
    pub fn set_control(&mut self, bank: usize, val: u8) {
        self.control[bank] = val;
        for pages in &mut self.pages {
            pages.fill(None);
        }
        // The first bank of a page wins where two overlap
        for bank in (0..9).rev() {
            let Some((region, start)) = mapping(bank, self.control[bank]) else {
                continue;
            };
            let pages = &mut self.pages[region as usize];
            for i in 0..BANK_SIZES[bank] as u32 / PAGE {
                if let Some(page) = pages.get_mut(((start / PAGE) + i) as usize) {
                    *page = Some((bank as u8, i * PAGE));
                }
            }
        }
    }

    /// Bank and offset in it of a region's byte
    fn find(&self, region: Region, offset: u32) -> Option<(usize, usize)> {
        let pages = &self.pages[region as usize];
        let (bank, start) = (*pages.get((offset / PAGE) as usize)?)?;
        Some((usize::from(bank), (start + offset % PAGE) as usize))
    }

    /// Byte at an ARM9 address from $06000000; 0 where no bank is
    pub fn read(&self, addr: u32) -> u8 {
        let (region, offset) = region_of(addr);
        self.read_region(region, offset)
    }

    pub fn write(&mut self, addr: u32, val: u8) {
        let (region, offset) = region_of(addr);
        self.write_region(region, offset, val);
    }

    fn write_region(&mut self, region: Region, offset: u32, val: u8) {
        if let Some((bank, at)) = self.find(region, offset) {
            self.banks[bank][at] = val;
        }
    }

    /// Byte at an ARM7 address from $06000000
    pub fn read_arm7(&self, addr: u32) -> u8 {
        self.read_region(Region::Arm7, addr & 0x3_FFFF)
    }

    pub fn write_arm7(&mut self, addr: u32, val: u8) {
        self.write_region(Region::Arm7, addr & 0x3_FFFF, val);
    }

    /// VRAMSTAT: bank C (bit 0) and D (bit 1) lent to the ARM7
    pub fn arm7_banks(&self) -> u16 {
        (0..2)
            .filter(|&i| {
                mapping(2 + i, self.control[2 + i]).is_some_and(|(r, _)| r == Region::Arm7)
            })
            .fold(0, |bits, i| bits | 1 << i)
    }

    pub(crate) fn read_region(&self, region: Region, offset: u32) -> u8 {
        self.find(region, offset)
            .map_or(0, |(bank, at)| self.banks[bank][at])
    }

    /// Bytes at an offset that is a multiple of N, a power of two. 0 where no bank is.
    fn read_row<const N: usize>(&self, region: Region, offset: u32) -> [u8; N] {
        let found = self.find(region, offset);
        found.map_or([0; N], |(bank, at)| {
            *self.banks[bank][at..].first_chunk().unwrap()
        })
    }

    pub(crate) fn read16(&self, region: Region, offset: u32) -> u16 {
        if offset % PAGE == PAGE - 1 {
            // In two pages
            return u16::from_le_bytes([
                self.read_region(region, offset),
                self.read_region(region, offset + 1),
            ]);
        }
        self.find(region, offset).map_or(0, |(bank, at)| {
            u16::from_le_bytes([self.banks[bank][at], self.banks[bank][at + 1]])
        })
    }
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

/// Draw the picture of engine A (`b` false) or B from the ARM9's I/O
/// registers (from $04000000), the palette RAM, OAM and VRAM; `three_d` is
/// the 3D engine's picture (15-bit color, alpha from bit 16) for engine A's BG0
pub fn render(
    b: bool,
    io: &[u8],
    palette: &[u8],
    oam: &[u8],
    vram: &Vram,
    three_d: &[u32],
) -> Vec<u32> {
    finish(b, io, draw(b, io, palette, oam, vram, three_d))
}

/// The picture of an engine before master brightness, in 15-bit color
pub fn draw(
    b: bool,
    io: &[u8],
    palette: &[u8],
    oam: &[u8],
    vram: &Vram,
    three_d: &[u32],
) -> Vec<u16> {
    let engine = engine(b, io);
    let dispcnt = engine.reg32(0);
    match display_mode(b, dispcnt) {
        1 => draw_layers(&engine, dispcnt, palette, oam, vram, three_d),
        2 => {
            // VRAM display: a bitmap straight from bank A to D
            let bank = ((dispcnt >> 18) & 3) as usize;
            (0..WIDTH * HEIGHT)
                .map(|i| vram.read16(Region::Lcdc, LCDC_OFFSETS[bank] + 2 * i as u32))
                .collect()
        }
        // Display off, or main memory display (not yet): white
        _ => vec![0x7FFF; WIDTH * HEIGHT],
    }
}

/// A picture from [`draw`] as it goes to the screen: through master
/// brightness and to 24-bit color
pub fn finish(b: bool, io: &[u8], mut picture: Vec<u16>) -> Vec<u32> {
    let engine = engine(b, io);
    if display_mode(b, engine.reg32(0)) != 0 {
        master_brightness(engine.reg16(0x6C), &mut picture);
    }
    picture.into_iter().map(bgr555).collect()
}

fn engine(b: bool, io: &[u8]) -> Engine<'_> {
    let base = if b { 0x1000 } else { 0 };
    Engine {
        regs: &io[base..base + 0x70],
        b,
    }
}

fn display_mode(b: bool, dispcnt: u32) -> u32 {
    (dispcnt >> 16) & if b { 1 } else { 3 }
}

/// DISPCAPCNT ($04000064): display capture. While bit 31 is on, a frame of
/// engine A's picture or the 3D picture (source A), a bitmap from VRAM
/// (source B) or the two blended is written to a VRAM bank, whatever the
/// bank is mapped to; then bit 31 goes off. `graphics` is engine A's
/// picture before master brightness.
pub fn capture(io: &mut [u8], vram: &mut Vram, graphics: &[u16], three_d: &[u32]) {
    let control = u32::from_le_bytes(io[0x64..0x68].try_into().unwrap());
    if control & (1 << 31) == 0 {
        return;
    }
    let eva = (control & 0x1F).min(16);
    let evb = ((control >> 8) & 0x1F).min(16);
    let bank = ((control >> 16) & 3) as usize;
    let write_offset = ((control >> 18) & 3) * 0x8000;
    let (width, height) = match (control >> 20) & 3 {
        0 => (128, 128),
        1 => (256, 64),
        2 => (256, 128),
        _ => (256, 192),
    };
    let from_3d = control & (1 << 24) != 0;
    let dispcnt = u32::from_le_bytes(io[0..4].try_into().unwrap());
    // Source B from VRAM: the bank of VRAM display, at the read offset
    // (main memory display is not there yet: black)
    let read_bank = ((dispcnt >> 18) & 3) as usize;
    let read_offset = if (control >> 25) & 1 == 0 {
        Some(((control >> 26) & 3) * 0x8000)
    } else {
        None
    };
    let source = (control >> 29) & 3;
    let size = BANK_SIZES[bank] as u32;
    for y in 0..height {
        for x in 0..width {
            let i = y * WIDTH + x;
            let a = if from_3d {
                let p = three_d.get(i).copied().unwrap_or(0);
                (p & 0x7FFF) as u16 | if p >> 16 != 0 { 0x8000 } else { 0 }
            } else {
                graphics.get(i).copied().unwrap_or(0) | 0x8000
            };
            let b = read_offset.map_or(0, |offset| {
                let at = (offset + 2 * i as u32) % size;
                vram.read16(Region::Lcdc, LCDC_OFFSETS[read_bank] + at)
            });
            let out = match source {
                0 => a,
                1 => b,
                _ => blend_capture(a, b, eva, evb),
            };
            let at = (write_offset + 2 * i as u32) % size;
            let [lo, hi] = out.to_le_bytes();
            vram.banks[bank][at as usize] = lo;
            vram.banks[bank][at as usize + 1] = hi;
        }
    }
    io[0x67] &= 0x7F;
}

/// Source A and B mixed by EVA and EVB; a source with its alpha bit off
/// counts as nothing
fn blend_capture(a: u16, b: u16, eva: u32, evb: u32) -> u16 {
    let eva = if a & 0x8000 != 0 { eva } else { 0 };
    let evb = if b & 0x8000 != 0 { evb } else { 0 };
    let mut out = 0;
    for shift in [0, 5, 10] {
        let ca = u32::from(a >> shift) & 0x1F;
        let cb = u32::from(b >> shift) & 0x1F;
        out |= (((ca * eva + cb * evb + 8) / 16).min(31) as u16) << shift;
    }
    let alpha = if eva > 0 || evb > 0 { 0x8000 } else { 0 };
    out | alpha
}

/// Fade a picture to white or black by MASTER_BRIGHT
fn master_brightness(control: u16, picture: &mut [u16]) {
    let factor = u32::from(control & 0x1F).min(16);
    let up = match control >> 14 {
        1 => true,
        2 => false,
        _ => return,
    };
    if factor == 0 {
        return;
    }
    for c in picture {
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

fn draw_layers(
    engine: &Engine,
    dispcnt: u32,
    palette: &[u8],
    oam: &[u8],
    vram: &Vram,
    three_d: &[u32],
) -> Vec<u16> {
    let palettes = &palette[if engine.b { 0x400 } else { 0 }..][..0x400];
    let (bg_palette, obj_palette) = palettes.split_at(0x200);
    let resolve = |p: Pixel| match p {
        Pixel::Index(index) => palette_color(bg_palette, index),
        Pixel::Direct(c) => c,
    };
    let mut out = vec![palette_color(bg_palette, 0); WIDTH * HEIGHT];
    let mut priority = vec![4u16; WIDTH * HEIGHT];
    let region = engine.region(Region::BgA, Region::BgB);
    let bg_mode = dispcnt & 7;
    // Higher numbers first: of equal priority, the lower one is in front
    for bg in (0..4).rev() {
        if dispcnt & (0x100 << bg) == 0 {
            continue;
        }
        let bgcnt = engine.reg16(8 + 2 * bg);
        if bg == 0 && !engine.b && dispcnt & 8 != 0 {
            // The 3D picture, which BG0HOFS moves sideways
            let prio = bgcnt & 3;
            let hofs = i32::from((engine.reg16(0x10) << 7) as i16 >> 7);
            for y in 0..HEIGHT {
                for x in 0..WIDTH {
                    let i = y * WIDTH + x;
                    let sx = x as i32 + hofs;
                    if prio > priority[i] || !(0..WIDTH as i32).contains(&sx) {
                        continue;
                    }
                    let pixel = three_d[y * WIDTH + sx as usize];
                    if pixel >> 16 != 0 {
                        out[i] = pixel as u16 & 0x7FFF;
                        priority[i] = prio;
                    }
                }
            }
            continue;
        }
        let text = bg < 2 || (bg == 2 && bg_mode <= 1) || (bg == 3 && bg_mode == 0);
        let affine = (bg == 3 && matches!(bg_mode, 1 | 2)) || (bg == 2 && matches!(bg_mode, 2..=4));
        let extended = (bg == 3 && (3..=5).contains(&bg_mode)) || (bg == 2 && bg_mode == 5);
        let layer = if text {
            Layer::Text
        } else if affine {
            Layer::Affine
        } else if extended && bgcnt & 0x80 != 0 {
            Layer::Bitmap
        } else if extended {
            Layer::ExtendedTiles
        } else {
            continue; // Large bitmap (mode 6): not yet
        };
        let prio = bgcnt & 3;
        if layer == Layer::Text {
            for y in 0..HEIGHT {
                text_line(engine, dispcnt, bg, bgcnt, y, vram, region, |x, pixel| {
                    let i = y * WIDTH + x;
                    if prio <= priority[i] {
                        out[i] = resolve(pixel);
                        priority[i] = prio;
                    }
                });
            }
            continue;
        }
        for y in 0..HEIGHT {
            for x in 0..WIDTH {
                let i = y * WIDTH + x;
                if prio > priority[i] {
                    continue;
                }
                let pixel = match layer {
                    Layer::Text => unreachable!("drawn above"),
                    Layer::Bitmap => bitmap_pixel(engine, bg, bgcnt, x, y, vram, region),
                    Layer::Affine | Layer::ExtendedTiles => affine_tile_pixel(
                        engine,
                        dispcnt,
                        bg,
                        bgcnt,
                        (x, y),
                        vram,
                        layer == Layer::ExtendedTiles,
                    ),
                };
                if let Some(p) = pixel {
                    out[i] = resolve(p);
                    priority[i] = prio;
                }
            }
        }
    }
    if dispcnt & 0x1000 != 0 {
        let oam = &oam[if engine.b { 0x400 } else { 0 }..][..0x400];
        let sprites = draw_sprites(engine, dispcnt, obj_palette, oam, vram);
        for (i, sprite) in sprites.into_iter().enumerate() {
            if let Some((color, prio)) = sprite {
                if prio <= priority[i] {
                    out[i] = color;
                }
            }
        }
    }
    out
}

#[derive(Clone, Copy, PartialEq, Eq)]
enum Layer {
    Text,
    Affine,
    ExtendedTiles,
    Bitmap,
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

/// Screen point (`x`, `y`) of affine background `bg` through its transform
fn affine_point(engine: &Engine, bg: usize, x: usize, y: usize) -> (i64, i64) {
    let at = 0x20 + 0x10 * (bg - 2);
    let param = |i: usize| i64::from(engine.reg16(at + 2 * i) as i16);
    let reference = |i: usize| i64::from((engine.reg32(at + 8 + 4 * i) << 4) as i32 >> 4);
    let (x, y) = (x as i64, y as i64);
    (
        (reference(0) + param(0) * x + param(1) * y) >> 8,
        (reference(1) + param(2) * x + param(3) * y) >> 8,
    )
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
    (x, y): (usize, usize),
    vram: &Vram,
    extended: bool,
) -> Option<Pixel> {
    let region = engine.region(Region::BgA, Region::BgB);
    let size = 128i64 << (bgcnt >> 14);
    let (tx, ty) = inside(bgcnt, affine_point(engine, bg, x, y), size, size)?;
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

/// A pixel of an extended bitmap background through its affine transform
fn bitmap_pixel(
    engine: &Engine,
    bg: usize,
    bgcnt: u16,
    x: usize,
    y: usize,
    vram: &Vram,
    region: Region,
) -> Option<Pixel> {
    let (width, height) = match bgcnt >> 14 {
        0 => (128, 128),
        1 => (256, 256),
        2 => (512, 256),
        _ => (512, 512),
    };
    let (tx, ty) = inside(bgcnt, affine_point(engine, bg, x, y), width, height)?;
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

/// The sprites' picture: each pixel's color and priority, `None` where no
/// sprite is. Of two sprites the one of higher priority wins, then the one
/// earlier in OAM.
fn draw_sprites(
    engine: &Engine,
    dispcnt: u32,
    obj_palette: &[u8],
    oam: &[u8],
    vram: &Vram,
) -> Vec<Option<(u16, u16)>> {
    let mut out: Vec<Option<(u16, u16)>> = vec![None; WIDTH * HEIGHT];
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
        if mode == 2 || shape == 3 {
            continue; // Window sprites: windows are not there yet
        }
        let (w, h) = SPRITE_SIZES[shape][usize::from(a1 >> 14)];
        let double = affine && a0 & 0x200 != 0;
        let (bw, bh) = if double { (2 * w, 2 * h) } else { (w, h) };
        let sy = i32::from(a0 & 0xFF);
        let sx = i32::from(a1 & 0x1FF);
        let sx = if sx >= 256 { sx - 512 } else { sx };
        let prio = (a2 >> 10) & 3;
        let tile = u32::from(a2 & 0x3FF);
        let color8 = a0 & 0x2000 != 0;
        // Affine parameters: PA, PB, PC, PD in attribute 3 of 4 entries
        let params = if affine {
            let group = usize::from((a1 >> 9) & 0x1F) * 4;
            let p = |i: usize| i32::from(attr(group + i, 3) as i16);
            [p(0), p(1), p(2), p(3)]
        } else {
            [0x100, 0, 0, 0x100]
        };
        for row in 0..bh {
            let y = (sy + row) & 0xFF;
            if y >= HEIGHT as i32 {
                continue;
            }
            for col in 0..bw {
                let x = sx + col;
                if !(0..WIDTH as i32).contains(&x) {
                    continue;
                }
                let i = y as usize * WIDTH + x as usize;
                if out[i].is_some_and(|(_, p)| p <= prio) {
                    continue;
                }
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
                    let c = vram.read16(region, at);
                    if c & 0x8000 == 0 {
                        continue;
                    }
                    c
                } else {
                    let index = sprite_index(
                        dispcnt,
                        engine.b,
                        tile,
                        color8,
                        (w as u32, tx, ty),
                        vram,
                        region,
                    );
                    if index == 0 {
                        continue;
                    }
                    if !color8 {
                        palette_color(obj_palette, usize::from(a2 >> 12) * 16 + index as usize)
                    } else if dispcnt & (1 << 31) != 0 {
                        extended_color(vram, ext_region, 0, u32::from(a2 >> 12), index)
                    } else {
                        palette_color(obj_palette, index as usize)
                    }
                };
                out[i] = Some((color, prio));
            }
        }
    }
    out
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

    #[test]
    fn banks_go_where_vramcnt_puts_them() {
        let mut vram = Vram::default();
        vram.write(0x0600_0000, 1);
        assert_eq!(vram.read(0x0600_0000), 0);
        vram.set_control(0, 0x81); // A: engine A BG at $06000000
        vram.set_control(2, 0x84); // C: engine B BG
        vram.write(0x0600_0010, 0x11);
        vram.write(0x0620_0010, 0x22);
        assert_eq!(vram.read(0x0608_0010), 0x11, "mirrored every 512 KB");
        assert_eq!(vram.read(0x0620_0010), 0x22);
        vram.set_control(0, 0x80); // A: LCDC
        assert_eq!(vram.read(0x0680_0010), 0x11);
        assert_eq!(vram.read(0x0600_0010), 0);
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
    fn a_bank_lent_to_the_arm7_leaves_the_arm9() {
        let mut vram = Vram::default();
        vram.set_control(3, 0x82); // Bank D, ARM7 at $06000000
        assert_eq!(vram.arm7_banks(), 2);
        vram.write_arm7(0x0600_0004, 0x5A);
        assert_eq!(vram.read_arm7(0x0600_0004), 0x5A);
        assert_eq!(vram.read(0x0600_0004), 0);
        vram.set_control(3, 0x80); // To the ARM9, as it is
        assert_eq!(vram.arm7_banks(), 0);
        assert_eq!(vram.read(0x0686_0004), 0x5A);
    }

    #[test]
    fn capture_writes_the_picture_to_a_bank_once() {
        let mut vram = Vram::default();
        let mut io = io();
        let graphics = vec![0x001F; WIDTH * HEIGHT];
        // Capture engine A, 256x192, to bank C
        io[0x64..0x68].copy_from_slice(&(0x8032_0010u32).to_le_bytes());
        capture(&mut io, &mut vram, &graphics, &[]);
        assert_eq!(vram.banks[2][0..2], [0x1F, 0x80]);
        assert_eq!(vram.banks[2][2 * (WIDTH * HEIGHT - 1)], 0x1F);
        assert_eq!(io[0x67] & 0x80, 0);
        // Off now: a second frame is not captured
        capture(&mut io, &mut vram, &vec![0; WIDTH * HEIGHT], &[]);
        assert_eq!(vram.banks[2][0], 0x1F);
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
}

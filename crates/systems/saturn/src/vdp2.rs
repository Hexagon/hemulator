//! VDP2: background screens, rotation, priorities and color calculation
//!
//! A line of the picture is drawn at once, at the end of the line, so changes
//! of registers between lines have their effect. The access cycles of the video
//! memory (CYCxx) are not checked: every screen can read what it needs.

use crate::vdp1::Vdp1;
use emu_core::serde_state::{big_array, blob};
use serde::{Deserialize, Serialize};

pub const VRAM_SIZE: usize = 0x8_0000;
pub const CRAM_SIZE: usize = 0x1000;
pub const MAX_WIDTH: usize = 704;
pub const MAX_HEIGHT: usize = 512;

/// Offsets of registers
mod reg {
    pub const TVMD: usize = 0x00;
    pub const EXTEN: usize = 0x02;
    pub const TVSTAT: usize = 0x04;
    pub const VRSIZE: usize = 0x06;
    pub const HCNT: usize = 0x08;
    pub const VCNT: usize = 0x0A;
    pub const RAMCTL: usize = 0x0E;
    pub const BGON: usize = 0x20;
    pub const MZCTL: usize = 0x22;
    pub const SFSEL: usize = 0x24;
    pub const SFCODE: usize = 0x26;
    pub const CHCTLA: usize = 0x28;
    pub const CHCTLB: usize = 0x2A;
    pub const BMPNA: usize = 0x2C;
    pub const BMPNB: usize = 0x2E;
    pub const PNCN0: usize = 0x30;
    pub const PNCR: usize = 0x38;
    pub const PLSZ: usize = 0x3A;
    pub const MPOFN: usize = 0x3C;
    pub const MPOFR: usize = 0x3E;
    pub const MPABN0: usize = 0x40;
    pub const MPABRA: usize = 0x50;
    pub const SCXIN0: usize = 0x70;
    pub const SCXN2: usize = 0x90;
    pub const SCRCTL: usize = 0x9A;
    pub const VCSTA: usize = 0x9C;
    pub const LSTA0: usize = 0xA0;
    pub const LCTA: usize = 0xA8;
    pub const BKTA: usize = 0xAC;
    pub const RPMD: usize = 0xB0;
    pub const RPRCTL: usize = 0xB2;
    pub const KTCTL: usize = 0xB4;
    pub const KTAOF: usize = 0xB6;
    pub const OVPNRA: usize = 0xB8;
    pub const RPTA: usize = 0xBC;
    pub const WPSX0: usize = 0xC0;
    pub const WCTLA: usize = 0xD0;
    pub const WCTLD: usize = 0xD6;
    pub const LWTA0: usize = 0xD8;
    pub const SPCTL: usize = 0xE0;
    pub const SDCTL: usize = 0xE2;
    pub const CRAOFA: usize = 0xE4;
    pub const CRAOFB: usize = 0xE6;
    pub const LNCLEN: usize = 0xE8;
    pub const SFPRMD: usize = 0xEA;
    pub const CCCTL: usize = 0xEC;
    pub const SFCCMD: usize = 0xEE;
    pub const PRISA: usize = 0xF0;
    pub const PRINA: usize = 0xF8;
    pub const PRIR: usize = 0xFC;
    pub const CCRSA: usize = 0x100;
    pub const CCRNA: usize = 0x108;
    pub const CCRR: usize = 0x10C;
    pub const CCRLB: usize = 0x10E;
    pub const CLOFEN: usize = 0x110;
    pub const CLOFSL: usize = 0x112;
    pub const COAR: usize = 0x114;
}

/// A dot of a screen: RGB in bits 0 to 23, priority in bits 24 to 26 (0: the
/// screen has nothing here)
type Dot = u32;
const DOT_PRIORITY: u32 = 24;
/// The dot takes part in the color calculation
const DOT_CALCULATE: u32 = 1 << 27;
/// Darkens the screens below, without a color of its own
const DOT_SHADOW: u32 = 1 << 28;
/// Is darkened itself
const DOT_DARK: u32 = 1 << 29;
/// Bit 15 of a color, in the cached palette
const COLOR_MSB: u32 = 1 << 31;

/// Number of the screens in register fields, and in the arrays here
const NBG0: usize = 0;
const NBG1: usize = 1;
const RBG0: usize = 4;
const SPRITE: usize = 5;
const SCREENS: usize = 6;
/// The back screen, below all others
const BACK: usize = SCREENS;

type Line = [Dot; MAX_WIDTH];
type Mask = [bool; MAX_WIDTH];

/// How the dots of a scroll screen are found
#[derive(Clone, Copy)]
struct Screen {
    /// 0: 16 colors, 1: 256, 2: 2048, 3: 32 768, 4: 16.7 million
    colors: u16,
    bitmap: bool,
    /// Bitmap size, or size of the plane in dots, as shifts
    width_shift: u32,
    height_shift: u32,
    bitmap_base: u32,
    bitmap_attributes: u16,
    /// Cells of 2 x 2
    large: bool,
    pattern_control: u16,
    /// Pages per plane as shifts
    plane_shifts: (u32, u32),
    /// Addresses of the planes
    planes: [u32; 16],
    /// Planes per row of the map, as a shift
    map_shift: u32,
    color_offset: u32,
    priority: u32,
    priority_mode: u16,
    calculate: bool,
    calculate_mode: u16,
    special_codes: u8,
    /// Show dots with the transparent code
    opaque: bool,
}

/// The last pattern read, since neighbors often use the same
#[derive(Clone, Copy)]
struct Pattern {
    key: u32,
    character: u32,
    palette: u32,
    flip_x: bool,
    flip_y: bool,
    special_priority: bool,
    special_calculate: bool,
}

/// State of a rotation parameter for a line
#[derive(Clone, Copy, Default)]
struct Rotation {
    xsp: i64,
    ysp: i64,
    dxs: i64,
    dys: i64,
    xp: i64,
    yp: i64,
    kx: i64,
    ky: i64,
    /// Number of the entry in the table
    coefficient_address: i64,
    coefficient_step: i64,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Vdp2 {
    #[serde(with = "blob")]
    pub vram: Vec<u8>,
    #[serde(with = "blob")]
    pub cram: Vec<u8>,
    #[serde(with = "big_array")]
    regs: [u16; 0x90],
    /// Color RAM as RGB, with [`COLOR_MSB`]
    #[serde(with = "blob")]
    palette: Vec<u32>,
    pub pal: bool,
    /// The odd field of an interlaced picture is shown
    pub odd_field: bool,
    /// Current line, from 0 for the first of the picture
    line: u32,
    hblank: bool,
    /// Vertical positions of NBG0 and NBG1, with 8 fraction bits
    zoom_y: [u32; 2],
    /// Start positions (X, Y and coefficient address) of the rotation
    /// parameters in the current line, with 16 fraction bits
    rotation_starts: [[i64; 3]; 2],
    width: usize,
    height: usize,
    #[serde(skip, default = "empty_picture")]
    picture: Vec<u32>,
}

fn empty_picture() -> Vec<u32> {
    vec![0; MAX_WIDTH * MAX_HEIGHT]
}

impl Vdp2 {
    pub fn new() -> Self {
        Self {
            vram: vec![0; VRAM_SIZE],
            cram: vec![0; CRAM_SIZE],
            regs: [0; 0x90],
            palette: vec![0; 0x800],
            pal: false,
            odd_field: false,
            line: 0,
            hblank: false,
            zoom_y: [0; 2],
            rotation_starts: [[0; 3]; 2],
            width: 320,
            height: 224,
            picture: empty_picture(),
        }
    }

    pub fn reset(&mut self) {
        self.regs = [0; 0x90];
        self.update_palette();
    }

    #[inline(always)]
    fn reg(&self, offset: usize) -> u16 {
        self.regs[offset / 2]
    }

    /// Address of a table from two registers. They count words, but tables with
    /// longs ignore the lowest bit.
    fn address(&self, offset: usize) -> u32 {
        let words = (self.reg(offset) as u32 & 7) << 16 | self.reg(offset + 2) as u32;
        words << 1
    }

    fn long_address(&self, offset: usize) -> u32 {
        self.address(offset) & !3
    }

    // --- Timing ---

    /// Lines of a field that are shown
    pub fn visible_lines(&self) -> u32 {
        match self.reg(reg::TVMD) >> 4 & 3 {
            0 => 224,
            1 => 240,
            _ if self.pal => 256,
            _ => 240,
        }
    }

    pub fn lines_per_field(&self) -> u32 {
        if self.pal {
            313
        } else {
            263
        }
    }

    /// Both fields have their own lines.
    fn double_density(&self) -> bool {
        self.reg(reg::TVMD) >> 6 & 3 == 3
    }

    fn current_width(&self) -> usize {
        [320, 352, 640, 704][self.reg(reg::TVMD) as usize & 3]
    }

    pub fn set_position(&mut self, line: u32, hblank: bool) {
        self.line = line;
        self.hblank = hblank;
    }

    /// A field begins.
    pub fn start_field(&mut self) {
        let interlaced = self.reg(reg::TVMD) >> 7 & 1 != 0;
        self.odd_field = interlaced && !self.odd_field;
        self.width = self.current_width();
        self.height = self.visible_lines() as usize;
        if self.double_density() {
            self.height *= 2;
        }
        self.zoom_y = [0; 2];
    }

    pub fn size(&self) -> (usize, usize) {
        (self.width, self.height)
    }

    /// The picture, with [`MAX_WIDTH`] dots from line to line
    pub fn picture(&self) -> &[u32] {
        &self.picture
    }

    // --- Memory and registers ---

    pub fn read_register(&mut self, offset: u32) -> u16 {
        let offset = offset as usize & 0x1FE;
        let in_vblank = (self.visible_lines()..self.lines_per_field() - 1).contains(&self.line);
        match offset {
            reg::TVSTAT => {
                let mut val = self.pal as u16;
                val |= (self.hblank as u16) << 2;
                let shown = self.reg(reg::TVMD) & 0x8000 != 0;
                val |= ((in_vblank || !shown) as u16) << 3;
                // The odd bit is always set without interlace
                let interlaced = self.reg(reg::TVMD) & 0x80 != 0;
                val |= ((self.odd_field || !interlaced) as u16) << 1;
                // Counters are latched
                val | 0x200
            }
            reg::VRSIZE => self.reg(offset) & 0x8000,
            reg::HCNT => {
                if self.hblank {
                    0x300
                } else {
                    0x80
                }
            }
            reg::VCNT => {
                if self.double_density() {
                    (self.line << 1 | self.odd_field as u32) as u16
                } else {
                    self.line as u16
                }
            }
            0..0x120 => self.reg(offset),
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u32, val: u16) {
        let offset = offset as usize & 0x1FE;
        match offset {
            reg::TVSTAT | reg::HCNT | reg::VCNT => {}
            0..0x120 => {
                let old = std::mem::replace(&mut self.regs[offset / 2], val);
                if offset == reg::RAMCTL && (old ^ val) & 0x3000 != 0 {
                    self.update_palette();
                }
            }
            _ => {}
        }
    }

    /// Byte write: the other half keeps its value.
    pub fn write_register8(&mut self, offset: u32, val: u8) {
        let offset = offset as usize & 0x1FF;
        if offset < 0x120 {
            let mut bytes = self.regs[offset / 2].to_be_bytes();
            bytes[offset & 1] = val;
            self.write_register(offset as u32, u16::from_be_bytes(bytes));
        }
    }

    #[inline(always)]
    fn vram16(&self, addr: u32) -> u16 {
        let addr = addr as usize & (VRAM_SIZE - 2);
        u16::from_be_bytes([self.vram[addr], self.vram[addr + 1]])
    }

    #[inline(always)]
    fn vram32(&self, addr: u32) -> u32 {
        (self.vram16(addr) as u32) << 16 | self.vram16(addr + 2) as u32
    }

    fn color_mode(&self) -> u16 {
        self.reg(reg::RAMCTL) >> 12 & 3
    }

    pub fn write_cram16(&mut self, addr: u32, val: u16) {
        let addr = addr as usize & (CRAM_SIZE - 2);
        self.cram[addr..addr + 2].copy_from_slice(&val.to_be_bytes());
        match self.color_mode() {
            // Mode 0 has the 1024 colors twice
            0 => {
                let index = (addr / 2) & 0x3FF;
                self.cram[index * 2..index * 2 + 2].copy_from_slice(&val.to_be_bytes());
                let mirror = index * 2 + 0x800;
                self.cram[mirror..mirror + 2].copy_from_slice(&val.to_be_bytes());
                self.palette[index] = rgb555(val);
            }
            1 => self.palette[addr / 2] = rgb555(val),
            _ => self.update_color32(addr / 4),
        }
    }

    fn update_color32(&mut self, index: usize) {
        let bytes = &self.cram[index * 4..index * 4 + 4];
        let msb = (bytes[0] as u32 & 0x80) << 24;
        self.palette[index] = msb | rgb888(u32::from_be_bytes([0, bytes[1], bytes[2], bytes[3]]));
    }

    fn update_palette(&mut self) {
        if self.color_mode() >= 2 {
            (0..0x400).for_each(|i| self.update_color32(i));
        } else {
            for i in 0..0x800 {
                self.palette[i] =
                    rgb555(u16::from_be_bytes([self.cram[i * 2], self.cram[i * 2 + 1]]));
            }
        }
    }

    #[inline(always)]
    fn color(&self, index: u32) -> u32 {
        let mask = if self.color_mode() == 1 { 0x7FF } else { 0x3FF };
        self.palette[(index & mask) as usize]
    }

    // --- Drawing ---

    /// Draw a line of the field.
    pub fn draw_line(&mut self, line: u32, vdp1: &Vdp1) {
        let double = self.double_density();
        let y = if double {
            line * 2 + self.odd_field as u32
        } else {
            line
        };
        if self.width != self.current_width() || y as usize >= self.height {
            // The mode was changed during the field
            self.width = self.current_width();
            if y as usize >= self.height {
                return;
            }
        }
        self.step_rotation(line, double);
        let mut out = [0u32; MAX_WIDTH];
        if self.reg(reg::TVMD) & 0x8000 != 0 {
            self.compose(line, y, vdp1, &mut out);
        }
        let start = y as usize * MAX_WIDTH;
        self.picture[start..start + MAX_WIDTH].copy_from_slice(&out);
        for i in 0..2 {
            let zoom = self.zoom(i, reg::SCXIN0 + 0x0C);
            self.zoom_y[i] += if double { zoom * 2 } else { zoom };
        }
    }

    /// Draw dots without zoom, eight at a time. The screen has 16 or 256 colors
    /// and nothing that depends on single dots.
    fn draw_cells(&self, screen: &Screen, x: u32, y: u32, dots: &mut Line) {
        let mask = if self.color_mode() == 1 { 0x7FF } else { 0x3FF };
        let mut pattern = Pattern::none();
        let mut start = 0;
        while start < self.width {
            let position = x.wrapping_add(start as u32);
            let count = (8 - (position & 7) as usize).min(self.width - start);
            let out = &mut dots[start..start + count];
            start += count;

            let (addr, flip) = self.locate(screen, position, y, &mut pattern);
            let mut flags = screen.priority;
            if screen.priority_mode == 1 {
                flags = flags & 6 | pattern.special_priority as u32;
            }
            if flags == 0 {
                continue;
            }
            flags <<= DOT_PRIORITY;
            if screen.calculate && (screen.calculate_mode == 0 || pattern.special_calculate) {
                flags |= DOT_CALCULATE;
            }
            let flip = if flip { 7 } else { 0 };
            let codes: [u8; 8] = if screen.colors == 0 {
                let addr = (addr / 2) as usize & (VRAM_SIZE - 4);
                std::array::from_fn(|i| self.vram[addr + i / 2] >> (4 - (i & 1) * 4) & 15)
            } else {
                let addr = addr as usize & (VRAM_SIZE - 8);
                std::array::from_fn(|i| self.vram[addr + i])
            };
            let palette = match screen.colors {
                0 => pattern.palette << 4,
                _ => (pattern.palette & 0x70) << 4,
            } + screen.color_offset;
            for (i, dot) in out.iter_mut().enumerate() {
                let code = codes[((position as usize + i) & 7) ^ flip] as u32;
                if code != 0 || screen.opaque {
                    let color = self.palette[((palette + code) & mask) as usize];
                    *dot = color & 0xFF_FFFF | flags;
                }
            }
        }
    }

    /// Zoom of NBG0 or NBG1 with 8 fraction bits
    fn zoom(&self, screen: usize, offset: usize) -> u32 {
        let offset = offset + screen * 0x10;
        (self.reg(offset) as u32 & 7) << 8 | self.reg(offset + 2) as u32 >> 8
    }

    fn compose(&mut self, line: u32, y: u32, vdp1: &Vdp1, out: &mut Line) {
        let width = self.width;
        let mut lines = [[0; MAX_WIDTH]; SCREENS];
        let mut sprite_ratio = [0u8; MAX_WIDTH];
        let mut sprite_window = [false; MAX_WIDTH];
        let mut line_colors = [0u32; MAX_WIDTH];

        // Line color and back screen have one color, or one per line
        let table_color = |offset: usize| {
            let mut addr = self.address(offset);
            if self.reg(offset) & 0x8000 != 0 {
                addr += y * 2;
            }
            self.vram16(addr)
        };
        let line_color = table_color(reg::LCTA) as u32 & 0x7FF;
        line_colors[..width].fill(self.color(line_color));
        let mut back = rgb555(table_color(reg::BKTA)) & 0xFF_FFFF;
        if self.reg(reg::CCCTL) & 0x20 != 0 {
            back |= DOT_CALCULATE;
        }

        let windows = [self.window_line(0, y), self.window_line(1, y)];
        let mut rotations = [Rotation::default(); 2];
        let bgon = self.reg(reg::BGON);
        let rotated_sprites = vdp1.rotated();
        if bgon & 0x30 != 0 || rotated_sprites {
            rotations = [self.rotation(0), self.rotation(1)];
        }

        self.draw_sprites(
            line,
            vdp1,
            rotated_sprites.then_some(&rotations[0]),
            &mut lines[SPRITE],
            &mut sprite_ratio,
            &mut sprite_window,
        );
        let rbg1 = bgon & 0x20 != 0;
        for number in 0..4 {
            if number == NBG0 && rbg1 {
                // RBG1 takes the place of NBG0
                let screen = self.rotation_screen(NBG0, 1);
                self.draw_rotated(
                    &[screen; 2],
                    &rotations,
                    |_, _| 1,
                    &mut lines[NBG0],
                    &mut line_colors,
                    line_color,
                );
            } else if bgon >> number & 1 != 0 && !(rbg1 && number != NBG0) {
                self.draw_scroll(number, y, &mut lines[number]);
            }
        }
        if bgon & 0x10 != 0 {
            let screens = [self.rotation_screen(RBG0, 0), self.rotation_screen(RBG0, 1)];
            let mode = self.reg(reg::RPMD) & 3;
            let mask = if mode == 3 {
                self.window_mask(self.reg(reg::WCTLD) as u8, &windows, &sprite_window)
            } else {
                [true; MAX_WIDTH]
            };
            let select = |x: usize, transparent: bool| match mode {
                0 => 0,
                1 => 1,
                2 => transparent as usize,
                _ => !mask[x] as usize,
            };
            self.draw_rotated(
                &screens,
                &rotations,
                select,
                &mut lines[RBG0],
                &mut line_colors,
                line_color,
            );
        }

        // Windows
        for (number, dots) in lines.iter_mut().enumerate() {
            let control = self.reg(reg::WCTLA + (number & !1));
            let control = control.to_le_bytes()[number & 1];
            if control & 0x2A == 0 {
                continue;
            }
            let mask = self.window_mask(control, &windows, &sprite_window);
            for (dot, &show) in dots[..width].iter_mut().zip(&mask) {
                if !show {
                    *dot = 0;
                }
            }
        }
        let control = (self.reg(reg::WCTLD) >> 8) as u8;
        let calculate = if control & 0x2A == 0 {
            [true; MAX_WIDTH]
        } else {
            self.window_mask(control, &windows, &sprite_window)
        };

        self.mix(&lines, back, &line_colors, &sprite_ratio, &calculate, out);
    }

    /// Find the highest screens of every dot and calculate the color.
    fn mix(
        &self,
        lines: &[Line; SCREENS],
        back: u32,
        line_colors: &Line,
        sprite_ratio: &[u8; MAX_WIDTH],
        calculate: &Mask,
        out: &mut Line,
    ) {
        /// Order for screens of the same priority
        const ORDER: [usize; SCREENS] = [SPRITE, RBG0, 0, 1, 2, 3];
        let control = self.reg(reg::CCCTL);
        let additive = control & 0x100 != 0;
        let ratio_of_second = control & 0x200 != 0;
        let extended = control & 0x400 != 0 && self.reg(reg::TVMD) & 2 == 0;
        let line_calculates = control & 0x20 != 0;
        let line_enable = self.reg(reg::LNCLEN);
        let shadow_enable = self.reg(reg::SDCTL);
        let ratio = |offset: usize, high: bool| {
            (self.reg(offset) >> if high { 8 } else { 0 }) as u32 & 0x1F
        };
        let ratios = [
            ratio(reg::CCRNA, false),
            ratio(reg::CCRNA, true),
            ratio(reg::CCRNA + 2, false),
            ratio(reg::CCRNA + 2, true),
            ratio(reg::CCRR, false),
            0,
            ratio(reg::CCRLB, true),
        ];
        let line_ratio = ratio(reg::CCRLB, false);
        // Color offset A or B for every screen. Bits in the order of the
        // register: the back screen is 5 and the sprites are 6.
        let offsets: [Option<[i32; 3]>; SCREENS + 1] = std::array::from_fn(|number| {
            let bit = [0, 1, 2, 3, 4, 6, 5][number];
            (self.reg(reg::CLOFEN) >> bit & 1 != 0).then(|| {
                let set = self.reg(reg::CLOFSL) as usize >> bit & 1;
                std::array::from_fn(|i| {
                    let val = self.reg(reg::COAR + set * 6 + i * 2) as i32;
                    (val & 0x1FF ^ 0x100) - 0x100
                })
            })
        });
        let used: Vec<usize> = ORDER
            .into_iter()
            .filter(|&i| lines[i][..self.width].iter().any(|&dot| dot != 0))
            .collect();

        for x in 0..self.width {
            let (mut dot, mut number) = (back, BACK);
            let mut priority = 0;
            let mut shadow_priority = 0;
            for &screen in &used {
                let val = lines[screen][x];
                let val_priority = val >> DOT_PRIORITY & 7;
                if val & DOT_SHADOW != 0 {
                    shadow_priority = val_priority;
                } else if val_priority > priority {
                    (dot, number, priority) = (val, screen, val_priority);
                }
            }
            let mut color = dot & 0xFF_FFFF;
            if dot & DOT_CALCULATE != 0 && number != BACK && calculate[x] {
                let [(mut second, second_number), (third, _)] =
                    dots_below(lines, &used, x, number, back);
                let ratio_at = |number: usize| match number {
                    SPRITE => sprite_ratio[x] as u32,
                    _ => ratios[number],
                };
                let mut ratio = ratio_at(if ratio_of_second {
                    second_number
                } else {
                    number
                });
                if line_enable >> number & 1 != 0 {
                    // The line color screen comes between
                    let below = second;
                    second = line_colors[x];
                    if ratio_of_second {
                        ratio = line_ratio;
                    }
                    if extended && line_calculates {
                        second = average(second, below);
                    }
                } else if extended && second & DOT_CALCULATE != 0 {
                    second = average(second, third);
                }
                color = if additive {
                    add(color, second)
                } else {
                    blend(color, second, ratio)
                };
            }
            if let Some(offset) = &offsets[number] {
                color = offset_color(color, offset);
            }
            // Bits of the back screen: 5, sprites have none
            let shadow_bit = if number == BACK { 5 } else { number };
            let shadowed = shadow_priority != 0
                && shadow_priority >= priority
                && number != SPRITE
                && shadow_enable >> shadow_bit & 1 != 0;
            if shadowed || dot & DOT_DARK != 0 {
                color = color >> 1 & 0x7F_7F7F;
            }
            out[x] = color;
        }
    }

    // --- Windows ---

    /// First and last dot of a window in this line
    fn window_line(&self, window: usize, y: u32) -> Option<(i32, i32)> {
        let base = reg::WPSX0 + window * 8;
        let y = y as i32;
        let line = |offset: usize| self.reg(offset) as i32 & 0x1FF;
        if y < line(base + 2) || y > line(base + 6) {
            return None;
        }
        let table = reg::LWTA0 + window * 4;
        let (start, end) = if self.reg(table) & 0x8000 != 0 {
            let addr = self.long_address(table) + y as u32 * 4;
            (self.vram16(addr), self.vram16(addr + 2))
        } else {
            (self.reg(base), self.reg(base + 4))
        };
        if start == 0xFFFF || end == 0xFFFF {
            return None;
        }
        // Positions count dots of the high resolution
        let position = |val: u16| {
            if self.width >= 640 {
                val as i32 & 0x3FF
            } else {
                val as i32 >> 1 & 0x1FF
            }
        };
        Some((position(start), position(end)))
    }

    /// Where a screen with this window control is shown
    fn window_mask(
        &self,
        control: u8,
        windows: &[Option<(i32, i32)>; 2],
        sprite_window: &Mask,
    ) -> Mask {
        let any = control & 0x80 != 0;
        let mut mask = [!any; MAX_WIDTH];
        if control & 0x2A == 0 {
            return [true; MAX_WIDTH];
        }
        for source in 0..3 {
            let bits = control >> (source * 2);
            if bits & 2 == 0 {
                continue;
            }
            let show_inside = bits & 1 != 0;
            for (x, mask) in mask[..self.width].iter_mut().enumerate() {
                let inside = match source {
                    2 => sprite_window[x],
                    _ => windows[source]
                        .is_some_and(|(start, end)| (start..=end).contains(&(x as i32))),
                };
                let show = inside == show_inside;
                if any {
                    *mask |= show;
                } else {
                    *mask &= show;
                }
            }
        }
        mask
    }

    // --- Scroll screens ---

    /// Settings that are the same for all kinds of screens
    fn common_settings(&self, number: usize) -> Screen {
        let priority = match number {
            RBG0 => self.reg(reg::PRIR),
            _ => self.reg(reg::PRINA + (number & 2)) >> ((number & 1) * 8),
        };
        let color_offset = match number {
            RBG0 => self.reg(reg::CRAOFB),
            _ => self.reg(reg::CRAOFA) >> (number * 4),
        };
        let codes = self.reg(reg::SFCODE).to_le_bytes();
        Screen {
            colors: 0,
            bitmap: false,
            width_shift: 0,
            height_shift: 0,
            bitmap_base: 0,
            bitmap_attributes: 0,
            large: false,
            pattern_control: 0,
            plane_shifts: (0, 0),
            planes: [0; 16],
            map_shift: 1,
            color_offset: (color_offset as u32 & 7) << 8,
            priority: priority as u32 & 7,
            priority_mode: self.reg(reg::SFPRMD) >> (number * 2) & 3,
            calculate: self.reg(reg::CCCTL) >> number & 1 != 0,
            calculate_mode: self.reg(reg::SFCCMD) >> (number * 2) & 3,
            special_codes: codes[self.reg(reg::SFSEL) as usize >> number & 1],
            opaque: self.reg(reg::BGON) >> (8 + number) & 1 != 0,
        }
    }

    fn scroll_screen(&self, number: usize) -> Screen {
        let mut screen = self.common_settings(number);
        let control = match number {
            NBG0 | NBG1 => self.reg(reg::CHCTLA) >> (number * 8),
            _ => self.reg(reg::CHCTLB) >> ((number - 2) * 4),
        };
        screen.large = control & 1 != 0;
        let map_offset = self.reg(reg::MPOFN) as u32 >> (number * 4) & 7;
        if number < 2 {
            screen.colors = control >> 4 & 7;
            if control & 2 != 0 {
                let attributes = self.reg(reg::BMPNA) >> (number * 8);
                screen.set_bitmap(control >> 2 & 3, map_offset, attributes);
                return screen;
            }
        } else {
            screen.colors = control >> 1 & 1;
        }
        screen.pattern_control = self.reg(reg::PNCN0 + number * 2);
        screen.set_plane_size(self.reg(reg::PLSZ) >> (number * 2));
        for i in 0..4 {
            let map = self.reg(reg::MPABN0 + number * 4 + (i & 2)) >> ((i & 1) * 8);
            screen.planes[i] = screen.plane_address(map_offset << 6 | map as u32 & 0x3F);
        }
        screen
    }

    fn rotation_screen(&self, number: usize, parameter: usize) -> Screen {
        let mut screen = self.common_settings(number);
        let map_offset = self.reg(reg::MPOFR) as u32 >> (parameter * 4) & 7;
        if number == RBG0 {
            let control = self.reg(reg::CHCTLB) >> 8;
            screen.colors = control >> 4 & 7;
            screen.large = control & 1 != 0;
            screen.pattern_control = self.reg(reg::PNCR);
            if control & 2 != 0 {
                screen.set_bitmap(control >> 2 & 1, map_offset, self.reg(reg::BMPNB));
                return screen;
            }
        } else {
            let control = self.reg(reg::CHCTLA);
            screen.colors = control >> 4 & 7;
            screen.large = control & 1 != 0;
            screen.pattern_control = self.reg(reg::PNCN0);
        }
        screen.set_plane_size(self.reg(reg::PLSZ) >> (8 + parameter * 4));
        screen.map_shift = 2;
        for i in 0..16 {
            let offset = reg::MPABRA + parameter * 0x10 + (i & !1);
            let map = self.reg(offset) >> ((i & 1) * 8);
            screen.planes[i] = screen.plane_address(map_offset << 6 | map as u32 & 0x3F);
        }
        screen
    }

    fn draw_scroll(&self, number: usize, y: u32, dots: &mut Line) {
        let screen = self.scroll_screen(number);
        if screen.priority == 0 && screen.priority_mode == 0 {
            return;
        }
        let mut line = y;
        let mosaic = self.reg(reg::MZCTL);
        let (mut mosaic_x, mosaic_on) = (1, mosaic >> number & 1 != 0);
        if mosaic_on {
            mosaic_x = (mosaic >> 8 & 15) as usize + 1;
            line -= line % ((mosaic >> 12) as u32 + 1);
        }

        // Positions with 8 fraction bits
        let (mut x, mut pos_y, mut step) = if number < 2 {
            let base = reg::SCXIN0 + number * 0x10;
            let scroll = |offset: usize| {
                (self.reg(offset) as u32 & 0x7FF) << 8 | self.reg(offset + 2) as u32 >> 8
            };
            // Mosaic repeats the first line
            let zoom_y = self.zoom(number, reg::SCXIN0 + 0x0C);
            let moved = self.zoom_y[number].wrapping_sub((y - line) * zoom_y);
            // Zoomed positions of the second field are between those of the first
            let field = if self.double_density() && self.odd_field {
                zoom_y
            } else {
                0
            };
            (
                scroll(base),
                scroll(base + 4).wrapping_add(moved).wrapping_add(field),
                self.zoom(number, reg::SCXIN0 + 8),
            )
        } else {
            let base = reg::SCXN2 + (number - 2) * 4;
            (
                (self.reg(base) as u32 & 0x7FF) << 8,
                (self.reg(base + 2) as u32 & 0x7FF).wrapping_add(line) << 8,
                0x100,
            )
        };

        let mut column_table = None;
        if number < 2 {
            let control = self.reg(reg::SCRCTL) >> (number * 8);
            if control & 0xE != 0 {
                let entry = (control >> 1 & 7).count_ones() * 4;
                let interval = control >> 4 & 3;
                let mut addr = self.long_address(reg::LSTA0 + number * 4);
                addr += (line >> interval) * entry;
                let mut next = || {
                    addr += 4;
                    self.vram32(addr - 4) >> 8 & 0x7_FFFF
                };
                if control & 2 != 0 {
                    x = x.wrapping_add(next());
                }
                if control & 4 != 0 {
                    pos_y = pos_y.wrapping_add(next());
                }
                if control & 8 != 0 {
                    step = next() & 0x7FF;
                }
            }
            if control & 1 != 0 && !screen.bitmap {
                // The entries of both screens alternate
                let both = self.reg(reg::SCRCTL) & 0x101 == 0x101;
                let step = if both { 8 } else { 4 };
                let start = if both { number as u32 * 4 } else { 0 };
                column_table = Some((self.long_address(reg::VCSTA) + start, step));
            }
        }

        if step == 0x100 && mosaic_x == 1 && column_table.is_none() && screen.is_simple() {
            self.draw_cells(&screen, x >> 8, pos_y >> 8, dots);
            return;
        }
        let mut pattern = Pattern::none();
        for start in (0..self.width).step_by(mosaic_x) {
            let mut dot_y = pos_y;
            if let Some((addr, entry)) = column_table {
                let column = (start as u32 + (x >> 8 & 7)) >> 3;
                dot_y = dot_y.wrapping_add(self.vram32(addr + column * entry) >> 8 & 0x7_FFFF);
            }
            let position = x.wrapping_add(start as u32 * step);
            let dot = self.fetch(&screen, position >> 8, dot_y >> 8, &mut pattern);
            if mosaic_x == 1 {
                dots[start] = dot;
            } else {
                let end = (start + mosaic_x).min(self.width);
                dots[start..end].fill(dot);
            }
        }
    }

    /// The dot of a screen at a position in its map
    #[inline]
    fn fetch(&self, screen: &Screen, x: u32, y: u32, pattern: &mut Pattern) -> Dot {
        let (index, flip) = self.locate(screen, x & !7, y, pattern);
        let x = if flip { x & 7 ^ 7 } else { x & 7 };
        self.fetch_dot(screen, pattern, index + x)
    }

    /// Find the row of eight dots at a position. `pattern` is updated. Returns
    /// the number of the first dot in the memory, and whether the row is
    /// reversed.
    #[inline(always)]
    fn locate(&self, screen: &Screen, x: u32, y: u32, pattern: &mut Pattern) -> (u32, bool) {
        if screen.bitmap {
            let x = x & ((1 << screen.width_shift) - 1) & !7;
            let y = y & ((1 << screen.height_shift) - 1);
            if pattern.key == u32::MAX {
                let attributes = screen.bitmap_attributes;
                *pattern = Pattern {
                    key: 0,
                    character: 0,
                    palette: (attributes as u32 & 7) << 4,
                    flip_x: false,
                    flip_y: false,
                    special_priority: attributes & 0x20 != 0,
                    special_calculate: attributes & 0x10 != 0,
                };
            }
            let base = screen.first_dot(screen.bitmap_base);
            return (base + (y << screen.width_shift) + x, false);
        }
        let cell_shift = if screen.large { 4 } else { 3 };
        let key = (y >> cell_shift & 0xFFF) << 12 | x >> cell_shift & 0xFFF;
        if pattern.key != key {
            *pattern = self.fetch_pattern(screen, x, y);
            pattern.key = key;
        }
        let size = (1 << cell_shift) - 1;
        let (mut x, mut y) = (x & size, y & size);
        if pattern.flip_x {
            x ^= size;
        }
        if pattern.flip_y {
            y ^= size;
        }
        // The four cells of a large character follow each other
        let index = (y >> 3 << 7) + (x >> 3 << 6) + ((y & 7) << 3);
        (
            screen.first_dot(pattern.character << 5) + index,
            pattern.flip_x,
        )
    }

    fn fetch_pattern(&self, screen: &Screen, x: u32, y: u32) -> Pattern {
        let (plane_x, plane_y) = (x >> screen.width_shift, y >> screen.height_shift);
        let map_mask = (1 << screen.map_shift) - 1;
        let plane = (plane_y & map_mask) << screen.map_shift | plane_x & map_mask;
        // Pages have 512 x 512 dots
        let page = (y >> 9 & ((1 << screen.plane_shifts.1) - 1)) << screen.plane_shifts.0
            | x >> 9 & ((1 << screen.plane_shifts.0) - 1);
        let (cell_shift, page_shift) = if screen.large { (4, 5) } else { (3, 6) };
        let cells = (1 << page_shift) - 1;
        let cell = (y >> cell_shift & cells) << page_shift | x >> cell_shift & cells;
        let index = (page << (page_shift * 2)) + cell;
        let one_word = screen.pattern_control & 0x8000 != 0;
        let base = screen.planes[plane as usize];
        if one_word {
            screen.decode_pattern(self.vram16(base + index * 2))
        } else {
            let addr = base + index * 4;
            Pattern::from_words(self.vram16(addr), self.vram16(addr + 2))
        }
    }

    #[inline(always)]
    fn fetch_dot(&self, screen: &Screen, pattern: &Pattern, index: u32) -> Dot {
        // Code in the character, transparency, and the color
        let (code, visible, color) = match screen.colors {
            0 => {
                let byte = self.vram[(index / 2) as usize & (VRAM_SIZE - 1)] as u32;
                let code = if index & 1 == 0 { byte >> 4 } else { byte & 15 };
                let index = (pattern.palette << 4) + code + screen.color_offset;
                (code, code != 0, self.color(index))
            }
            1 => {
                let code = self.vram[index as usize & (VRAM_SIZE - 1)] as u32;
                let index = ((pattern.palette & 0x70) << 4) + code + screen.color_offset;
                (code, code != 0, self.color(index))
            }
            2 => {
                let code = self.vram16(index * 2) as u32 & 0x7FF;
                (code, code != 0, self.color(code + screen.color_offset))
            }
            3 => {
                let val = self.vram16(index * 2);
                (0, val & 0x8000 != 0, rgb555(val))
            }
            _ => {
                let val = self.vram32(index * 4);
                let visible = val & 0x8000_0000 != 0;
                (0, visible, val & COLOR_MSB | rgb888(val))
            }
        };
        if !visible && !screen.opaque {
            return 0;
        }
        let special = screen.special_codes >> (code >> 1 & 7) & 1 != 0;
        let mut priority = screen.priority;
        match screen.priority_mode {
            0 => {}
            1 => priority = priority & 6 | pattern.special_priority as u32,
            _ => priority = priority & 6 | (pattern.special_priority && special) as u32,
        }
        if priority == 0 {
            return 0;
        }
        let calculate = screen.calculate
            && match screen.calculate_mode {
                0 => true,
                1 => pattern.special_calculate,
                2 => pattern.special_calculate && special,
                _ => color & COLOR_MSB != 0,
            };
        let mut dot = color & 0xFF_FFFF | priority << DOT_PRIORITY;
        if calculate {
            dot |= DOT_CALCULATE;
        }
        dot
    }

    // --- Rotation ---

    fn rotation_table(&self, parameter: usize) -> u32 {
        (self.address(reg::RPTA) & !0xFF) + parameter as u32 * 0x80
    }

    /// Signed number of a rotation table, with 16 fraction bits. The lowest six
    /// do not exist.
    fn rotation_number(&self, addr: u32, bits: u32) -> i64 {
        let val = self.vram32(addr) as i32;
        ((val << (32 - bits) >> (32 - bits)) & !0x3F) as i64
    }

    /// Go to the next line. The start positions are read from the table for the
    /// first line, and when the program asks for it (RPRCTL).
    fn step_rotation(&mut self, line: u32, double: bool) {
        for parameter in 0..2 {
            let table = self.rotation_table(parameter);
            let read = if line == 0 {
                7
            } else {
                self.reg(reg::RPRCTL) >> (parameter * 8) & 7
            };
            let mut starts = self.rotation_starts[parameter];
            for (i, start) in starts.iter_mut().enumerate() {
                let step = match i {
                    0 | 1 => self.rotation_number(table + 0x0C + i as u32 * 4, 19),
                    _ => self.rotation_number(table + 0x58, 26),
                };
                if read >> i & 1 != 0 {
                    *start = match i {
                        0 | 1 => self.rotation_number(table + i as u32 * 4, 29),
                        _ => self.vram32(table + 0x54) as i64 & 0xFFFF_FFC0,
                    };
                    if line == 0 && double && self.odd_field {
                        *start += step;
                    }
                } else {
                    *start += if double { step * 2 } else { step };
                }
            }
            self.rotation_starts[parameter] = starts;
        }
        self.regs[reg::RPRCTL / 2] = 0;
    }

    /// Set up a rotation parameter for the line. All numbers have 16 fraction
    /// bits.
    fn rotation(&self, parameter: usize) -> Rotation {
        let table = self.rotation_table(parameter);
        let number = |offset: u32, bits: u32| self.rotation_number(table + offset, bits);
        let point = |offset: u32| {
            let val = self.vram16(table + offset) as i32;
            ((val << 18 >> 18) as i64) << 16
        };
        let mul = |a: i64, b: i64| (a * b) >> 16;

        let [xst, yst, start] = self.rotation_starts[parameter];
        let zst = number(0x08, 29);
        let (dx, dy) = (number(0x14, 19), number(0x18, 19));
        let matrix: [i64; 6] = std::array::from_fn(|i| number(0x1C + i as u32 * 4, 20));
        let [a, b, c, d, e, f] = matrix;
        let (px, py, pz) = (point(0x34), point(0x36), point(0x38));
        let (cx, cy, cz) = (point(0x3C), point(0x3E), point(0x40));
        let (mx, my) = (number(0x44, 30), number(0x48, 30));
        let scale = |offset: u32| (self.vram32(table + offset) as i32) << 8 >> 8;

        let control = self.reg(reg::KTCTL) >> (parameter * 8);
        let offset = (self.reg(reg::KTAOF) >> (parameter * 8)) as i64 & 7;
        let entries = if control & 2 != 0 { 0x2_0000 } else { 0x1_0000 };
        Rotation {
            xsp: mul(a, xst - px) + mul(b, yst - py) + mul(c, zst - pz),
            ysp: mul(d, xst - px) + mul(e, yst - py) + mul(f, zst - pz),
            dxs: mul(a, dx) + mul(b, dy),
            dys: mul(d, dx) + mul(e, dy),
            xp: mul(a, px - cx) + mul(b, py - cy) + mul(c, pz - cz) + cx + mx,
            yp: mul(d, px - cx) + mul(e, py - cy) + mul(f, pz - cz) + cy + my,
            kx: scale(0x4C) as i64,
            ky: scale(0x50) as i64,
            coefficient_address: ((offset * entries) << 16) + start,
            coefficient_step: number(0x5C, 26),
        }
    }

    /// Coefficient of a dot: transparency, line color and the value with 16
    /// fraction bits
    fn coefficient(&self, control: u16, address: i64) -> (bool, u32, i64) {
        let index = (address >> 16) as u32;
        let from_cram = self.reg(reg::RAMCTL) & 0x8000 != 0;
        let word = |addr: u32| {
            if from_cram {
                let addr = (addr as usize & 0x7FE) + 0x800;
                u16::from_be_bytes([self.cram[addr], self.cram[addr + 1]])
            } else {
                self.vram16(addr)
            }
        };
        if control & 2 != 0 {
            let val = word(index * 2);
            // 5 integer and 10 fraction bits
            let number = ((val << 1) as i16 >> 1) as i64;
            (val & 0x8000 != 0, 0, number << 6)
        } else {
            let val = (word(index * 4) as u32) << 16 | word(index * 4 + 2) as u32;
            let number = (val as i32) << 8 >> 8;
            (val & 0x8000_0000 != 0, val >> 24 & 0x7F, number as i64)
        }
    }

    /// Draw a rotated screen. `select` gives the rotation parameter of a dot,
    /// from whether the coefficient of parameter A is transparent.
    fn draw_rotated(
        &self,
        screens: &[Screen; 2],
        rotations: &[Rotation; 2],
        select: impl Fn(usize, bool) -> usize,
        dots: &mut Line,
        line_colors: &mut Line,
        line_color: u32,
    ) {
        let mut patterns = [Pattern::none(); 2];
        // The rotation counts dots of the low resolution
        let hires = (self.width >= 640) as usize;
        let coefficient_control = self.reg(reg::KTCTL);
        for x in 0..self.width >> hires {
            let coefficient = |parameter: usize| {
                let control = coefficient_control >> (parameter * 8);
                (control & 1 != 0).then(|| {
                    let rotation = &rotations[parameter];
                    let step = rotation.coefficient_step * x as i64;
                    self.coefficient(control, rotation.coefficient_address + step)
                })
            };
            let first = coefficient(0);
            let parameter = select(x << hires, first.is_some_and(|(hidden, ..)| hidden));
            let coefficient = if parameter == 0 {
                first
            } else {
                coefficient(parameter)
            };
            let rotation = &rotations[parameter];
            let (mut kx, mut ky, mut xp) = (rotation.kx, rotation.ky, rotation.xp);
            if let Some((hidden, color, value)) = coefficient {
                if hidden {
                    continue;
                }
                let control = coefficient_control >> (parameter * 8);
                match control >> 2 & 3 {
                    0 => (kx, ky) = (value, value),
                    1 => kx = value,
                    2 => ky = value,
                    // 14 integer and 8 fraction bits
                    _ => xp = value << 8,
                }
                if control & 0x10 != 0 {
                    let color = self.color(line_color & 0x780 | color);
                    line_colors[x << hires..(x + 1) << hires].fill(color);
                }
            }
            let h = x as i64;
            let map_x = ((kx * (rotation.xsp + rotation.dxs * h)) >> 16) + xp;
            let map_y = ((ky * (rotation.ysp + rotation.dys * h)) >> 16) + rotation.yp;
            let (map_x, map_y) = ((map_x >> 16) as i32, (map_y >> 16) as i32);

            let screen = &screens[parameter];
            let over = self.reg(reg::PLSZ) >> (10 + parameter * 4) & 3;
            let (width, height) = if screen.bitmap {
                (1 << screen.width_shift, 1 << screen.height_shift)
            } else if over == 3 {
                (512, 512)
            } else {
                (4 << screen.width_shift, 4 << screen.height_shift)
            };
            let outside = !(0..width).contains(&map_x) || !(0..height).contains(&map_y);
            let dot = if outside && over >= 2 {
                0
            } else if outside && over == 1 && !screen.bitmap {
                // The same character everywhere
                let word = self.reg(reg::OVPNRA + parameter * 2);
                let mut pattern = screen.decode_pattern(word);
                let (x, y) = (map_x as u32, map_y as u32);
                let shift = if screen.large { 4 } else { 3 };
                pattern.key = (y >> shift & 0xFFF) << 12 | x >> shift & 0xFFF;
                self.fetch(screen, x, y, &mut pattern)
            } else {
                let pattern = &mut patterns[parameter];
                self.fetch(screen, map_x as u32, map_y as u32, pattern)
            };
            dots[x << hires..(x + 1) << hires].fill(dot);
        }
    }

    // --- Sprites ---

    fn draw_sprites(
        &self,
        line: u32,
        vdp1: &Vdp1,
        rotation: Option<&Rotation>,
        dots: &mut Line,
        ratios: &mut [u8; MAX_WIDTH],
        window: &mut Mask,
    ) {
        let control = self.reg(reg::SPCTL);
        let sprite_type = control & 15;
        let format = &SPRITE_FORMATS[sprite_type as usize];
        let colors = (1u16 << format.color_bits) - 1;
        let with_rgb = control & 0x20 != 0;
        let window_enable = control & 0x10 != 0;
        let transparent_shadow = self.reg(reg::SDCTL) & 0x100 != 0;
        let color_offset = (self.reg(reg::CRAOFB) as u32 >> 4 & 7) << 8;
        let calculate = self.reg(reg::CCCTL) & 0x40 != 0;
        let condition = control >> 12 & 3;
        let condition_priority = (control >> 8 & 7) as u32;
        let half = |offset: usize, index: usize| {
            self.reg(offset + (index & !1)).to_le_bytes()[index & 1] as u32
        };
        let priorities: [u32; 8] = std::array::from_fn(|i| half(reg::PRISA, i) & 7);
        let ratio_table: [u8; 8] = std::array::from_fn(|i| half(reg::CCRSA, i) as u8 & 0x1F);
        // Sprites have wide dots in the high resolution
        let shift = (self.width >= 640 && !vdp1.narrow_dots()) as u32;

        for x in 0..self.width {
            let val = if let Some(rotation) = rotation {
                let h = (x >> (self.width >= 640) as u32) as i64;
                let fb_x = (rotation.xsp + rotation.dxs * h + rotation.xp) >> 16;
                let fb_y = (rotation.ysp + rotation.dys * h + rotation.yp) >> 16;
                vdp1.displayed(fb_x as i32, fb_y as i32)
            } else {
                vdp1.displayed((x >> shift) as i32, line as i32)
            };
            if val == 0 {
                continue;
            }
            let (color, priority, ratio);
            let mut dark = false;
            if with_rgb && val & 0x8000 != 0 && sprite_type < 8 {
                color = rgb555(val);
                priority = priorities[0];
                ratio = 0;
            } else {
                let code = val & colors;
                priority = priorities[format.priority(val)];
                ratio = format.ratio(val);
                let shadow_bit = format.shadow && val & 0x8000 != 0;
                if shadow_bit && window_enable {
                    window[x] = true;
                    continue;
                }
                let normal_shadow = code == colors - 1;
                if normal_shadow || shadow_bit && code == 0 {
                    if normal_shadow || transparent_shadow {
                        dots[x] = DOT_SHADOW | priority << DOT_PRIORITY;
                    }
                    continue;
                }
                if code == 0 {
                    continue;
                }
                dark = shadow_bit;
                color = self.color(code as u32 + color_offset);
            }
            if priority == 0 {
                continue;
            }
            let calculate = calculate
                && match condition {
                    0 => priority <= condition_priority,
                    1 => priority == condition_priority,
                    2 => priority >= condition_priority,
                    _ => color & COLOR_MSB != 0,
                };
            let mut dot = color & 0xFF_FFFF | priority << DOT_PRIORITY;
            if calculate {
                dot |= DOT_CALCULATE;
            }
            if dark {
                dot |= DOT_DARK;
            }
            dots[x] = dot;
            ratios[x] = ratio_table[ratio];
        }
    }

    /// Text about the settings, for the debugger
    pub fn describe(&self) -> String {
        let (width, height) = self.size();
        let shown = if self.reg(reg::TVMD) & 0x8000 != 0 {
            "on"
        } else {
            "off"
        };
        format!(
            "{width}x{height}, display {shown}, screens on: {:06b}, EXTEN {:04X}",
            self.reg(reg::BGON) & 0x3F,
            self.reg(reg::EXTEN)
        )
    }
}

impl Screen {
    /// 16 or 256 colors, and nothing that depends on single dots
    fn is_simple(&self) -> bool {
        self.colors <= 1 && self.priority_mode <= 1 && self.calculate_mode <= 1
    }

    /// Number of the dot that is stored first at an address
    fn first_dot(&self, address: u32) -> u32 {
        match self.colors {
            0 => address * 2,
            1 => address,
            2 | 3 => address / 2,
            _ => address / 4,
        }
    }

    fn set_bitmap(&mut self, size: u16, map_offset: u32, attributes: u16) {
        self.bitmap = true;
        self.width_shift = 9 + (size as u32 >> 1);
        self.height_shift = 8 + (size as u32 & 1);
        self.bitmap_base = map_offset << 17;
        self.bitmap_attributes = attributes;
    }

    fn set_plane_size(&mut self, size: u16) {
        self.plane_shifts = (size as u32 & 1, size as u32 >> 1 & 1);
        self.width_shift = 9 + self.plane_shifts.0;
        self.height_shift = 9 + self.plane_shifts.1;
    }

    /// Address of a plane from its number in the map registers
    fn plane_address(&self, number: u32) -> u32 {
        let one_word = self.pattern_control & 0x8000 != 0;
        let shift = if self.large { 11 } else { 13 } + !one_word as u32;
        let pages = 1 << (self.plane_shifts.0 + self.plane_shifts.1);
        (number & !(pages - 1)) << shift & (VRAM_SIZE as u32 - 1)
    }

    /// Pattern of one word, with the missing bits from the control register
    fn decode_pattern(&self, word: u16) -> Pattern {
        let control = self.pattern_control;
        let word32 = word as u32;
        let supplement = control as u32 & 0x1F;
        let palette = if self.colors == 0 {
            word32 >> 12 | (control as u32 >> 5 & 7) << 4
        } else {
            (word32 >> 12 & 7) << 4
        };
        // Characters with 12 bits have no flip bits
        let long = control & 0x4000 != 0;
        let (number, high) = if long {
            (word32 & 0xFFF, supplement & 0x1C)
        } else {
            (word32 & 0x3FF, supplement)
        };
        let character = if self.large {
            let high = if long { high & 0x10 } else { high & 0x1C };
            high << 10 | number << 2 | supplement & 3
        } else {
            high << 10 | number
        };
        Pattern {
            key: 0,
            character,
            palette,
            flip_x: !long && word & 0x400 != 0,
            flip_y: !long && word & 0x800 != 0,
            special_priority: control & 0x200 != 0,
            special_calculate: control & 0x100 != 0,
        }
    }
}

impl Pattern {
    fn none() -> Self {
        Self {
            key: u32::MAX,
            character: 0,
            palette: 0,
            flip_x: false,
            flip_y: false,
            special_priority: false,
            special_calculate: false,
        }
    }

    fn from_words(high: u16, low: u16) -> Self {
        Self {
            key: 0,
            character: low as u32 & 0x7FFF,
            palette: high as u32 & 0x7F,
            flip_x: high & 0x4000 != 0,
            flip_y: high & 0x8000 != 0,
            special_priority: high & 0x2000 != 0,
            special_calculate: high & 0x1000 != 0,
        }
    }
}

/// Fields of a dot in the sprite framebuffer
struct SpriteFormat {
    shadow: bool,
    priority_shift: u32,
    priority_bits: u32,
    ratio_shift: u32,
    ratio_bits: u32,
    color_bits: u32,
}

impl SpriteFormat {
    const fn new(shadow: bool, priority: (u32, u32), ratio: (u32, u32), color_bits: u32) -> Self {
        Self {
            shadow,
            priority_shift: priority.0,
            priority_bits: priority.1,
            ratio_shift: ratio.0,
            ratio_bits: ratio.1,
            color_bits,
        }
    }

    fn priority(&self, val: u16) -> usize {
        (val >> self.priority_shift) as usize & ((1 << self.priority_bits) - 1)
    }

    fn ratio(&self, val: u16) -> usize {
        (val >> self.ratio_shift) as usize & ((1 << self.ratio_bits) - 1)
    }
}

/// Shadow bit, first bit and size of the priority and the ratio, color bits
static SPRITE_FORMATS: [SpriteFormat; 16] = [
    SpriteFormat::new(false, (14, 2), (11, 3), 11),
    SpriteFormat::new(false, (13, 3), (11, 2), 11),
    SpriteFormat::new(true, (14, 1), (11, 3), 11),
    SpriteFormat::new(true, (13, 2), (11, 2), 11),
    SpriteFormat::new(true, (13, 2), (10, 3), 10),
    SpriteFormat::new(true, (12, 3), (11, 1), 11),
    SpriteFormat::new(true, (12, 3), (10, 2), 10),
    SpriteFormat::new(true, (12, 3), (9, 3), 9),
    SpriteFormat::new(false, (7, 1), (0, 0), 7),
    SpriteFormat::new(false, (7, 1), (6, 1), 6),
    SpriteFormat::new(false, (6, 2), (0, 0), 6),
    SpriteFormat::new(false, (0, 0), (6, 2), 6),
    SpriteFormat::new(false, (7, 1), (0, 0), 8),
    SpriteFormat::new(false, (7, 1), (6, 1), 8),
    SpriteFormat::new(false, (6, 2), (0, 0), 8),
    SpriteFormat::new(false, (0, 0), (6, 2), 8),
];

// --- Colors ---

/// 5 bits per component, red in the lowest, to RGB with [`COLOR_MSB`]
#[inline(always)]
fn rgb555(val: u16) -> u32 {
    let val = val as u32;
    let rgb = (val & 0x1F) << 19 | (val >> 5 & 0x1F) << 11 | (val >> 10 & 0x1F) << 3;
    rgb | rgb >> 5 & 0x07_0707 | (val & 0x8000) << 16
}

/// 8 bits per component, red in the lowest
#[inline(always)]
fn rgb888(val: u32) -> u32 {
    (val & 0xFF) << 16 | val & 0xFF00 | val >> 16 & 0xFF
}

/// The next two dots below the one of screen `top`, with their screens
#[inline]
fn dots_below(
    lines: &[Line; SCREENS],
    used: &[usize],
    x: usize,
    top: usize,
    back: u32,
) -> [(u32, usize); 2] {
    let mut below = [(back, BACK); 2];
    let mut priorities = [0u32; 2];
    for &number in used {
        let dot = lines[number][x];
        let priority = dot >> DOT_PRIORITY & 7;
        if number == top || dot & DOT_SHADOW != 0 {
            continue;
        }
        if priority > priorities[0] {
            priorities = [priority, priorities[0]];
            below = [(dot, number), below[0]];
        } else if priority > priorities[1] {
            priorities[1] = priority;
            below[1] = (dot, number);
        }
    }
    below
}

fn average(a: u32, b: u32) -> u32 {
    ((a & 0xFE_FEFE) >> 1) + ((b & 0xFE_FEFE) >> 1)
}

fn map_components(a: u32, b: u32, f: impl Fn(u32, u32) -> u32) -> u32 {
    let component = |shift: u32| f(a >> shift & 0xFF, b >> shift & 0xFF) << shift;
    component(16) | component(8) | component(0)
}

fn add(a: u32, b: u32) -> u32 {
    map_components(a, b, |a, b| (a + b).min(255))
}

/// Ratio 0 is 31:1, ratio 31 is 0:32.
fn blend(a: u32, b: u32, ratio: u32) -> u32 {
    map_components(a, b, |a, b| (a * (31 - ratio) + b * (ratio + 1)) >> 5)
}

fn offset_color(color: u32, offset: &[i32; 3]) -> u32 {
    let component = |i: usize| {
        let shift = 16 - i * 8;
        let val = (color >> shift & 0xFF) as i32 + offset[i];
        (val.clamp(0, 255) as u32) << shift
    };
    component(0) | component(1) | component(2)
}

#[cfg(test)]
mod tests {
    use super::*;

    const GREEN: u16 = 0x03E0;

    /// The display is on, NBG0 is a 256 color bitmap of 512 x 256 with
    /// priority 3. Color n of the palette is red with level n.
    fn vdp2() -> Vdp2 {
        let mut vdp2 = Vdp2::new();
        for i in 0..32 {
            vdp2.write_color(i, i as u16);
        }
        for (offset, val) in [
            (reg::TVMD, 0x8000),
            (reg::BGON, 1),
            (reg::CHCTLA, 0x12),
            (reg::PRINA, 3),
            // Black back screen at 0x60000
            (reg::BKTA, 3),
            (reg::SCXIN0 + 8, 1),
            (reg::SCXIN0 + 12, 1),
        ] {
            vdp2.write_register(offset as u32, val);
        }
        // Every dot has the number of its column, from 0 to 31
        for (i, dot) in vdp2.vram[..0x2_0000].iter_mut().enumerate() {
            *dot = (i % 32) as u8;
        }
        vdp2.start_field();
        vdp2
    }

    impl Vdp2 {
        fn write_color(&mut self, index: u32, val: u16) {
            self.cram[index as usize * 2..][..2].copy_from_slice(&val.to_be_bytes());
            self.update_palette();
        }

        fn write_vram32(&mut self, addr: usize, val: u32) {
            self.vram[addr..addr + 4].copy_from_slice(&val.to_be_bytes());
        }

        fn draw(&mut self, line: u32, vdp1: &Vdp1) -> Vec<u32> {
            self.draw_line(line, vdp1);
            let start = line as usize * MAX_WIDTH;
            self.picture[start..start + self.width].to_vec()
        }
    }

    /// The red level from 0 to 31
    fn level(color: u32) -> u32 {
        color >> 19 & 0x1F
    }

    #[test]
    fn zoom_repeats_dots() {
        let mut vdp2 = vdp2();
        let line = vdp2.draw(0, &Vdp1::new());
        assert_eq!(line.len(), 320);
        assert!((0..320).all(|x| level(line[x]) == x as u32 % 32));

        // Steps of half a dot, from dot 4
        vdp2.write_register(reg::SCXIN0 as u32, 4);
        vdp2.write_register(reg::SCXIN0 as u32 + 8, 0);
        vdp2.write_register(reg::SCXIN0 as u32 + 10, 0x8000);
        let line = vdp2.draw(1, &Vdp1::new());
        assert!((0..320).all(|x| level(line[x]) == (4 + x as u32 / 2) % 32));
    }

    #[test]
    fn line_scroll_moves_single_lines() {
        let mut vdp2 = vdp2();
        // Table at 0x40000 with an entry for each line
        vdp2.write_register(reg::SCRCTL as u32, 2);
        vdp2.write_register(reg::LSTA0 as u32, 2);
        for line in 0..4 {
            vdp2.write_vram32(0x4_0000 + line * 4, (line as u32 * 5) << 16);
        }
        for line in 0..4 {
            let dots = vdp2.draw(line, &Vdp1::new());
            assert_eq!(level(dots[3]), 3 + line * 5);
        }
    }

    #[test]
    fn color_offset_is_added_and_limited() {
        let mut vdp2 = vdp2();
        vdp2.write_register(reg::CLOFEN as u32, 1);
        // Red - 16, green + 255 of 255
        vdp2.write_register(reg::COAR as u32, 0x1F0);
        vdp2.write_register(reg::COAR as u32 + 2, 0xFF);
        let line = vdp2.draw(0, &Vdp1::new());
        assert_eq!(line[1], 0x00FF00);
        // Level 10 is 82 of 255
        assert_eq!(line[10], (82 - 16) << 16 | 0x00FF00);
    }

    #[test]
    fn screens_blend_with_the_back_screen() {
        let mut vdp2 = vdp2();
        vdp2.vram[0x6_0000..0x6_0002].copy_from_slice(&GREEN.to_be_bytes());
        let line = vdp2.draw(0, &Vdp1::new());
        assert_eq!((line[0], line[31]), (0x00FF00, 0xFF0000));
        // The address can be odd in words
        vdp2.write_register(reg::BKTA as u32 + 2, 1);
        assert_eq!(vdp2.draw(0, &Vdp1::new())[0], 0);
        vdp2.write_register(reg::BKTA as u32 + 2, 0);

        // Half of each
        vdp2.write_register(reg::CCCTL as u32, 1);
        vdp2.write_register(reg::CCRNA as u32, 15);
        let color = vdp2.draw(0, &Vdp1::new())[31];
        assert!((0x78..=0x7F).contains(&(color >> 16)), "{color:06X}");
        assert!((0x78..=0x7F).contains(&(color >> 8 & 0xFF)), "{color:06X}");
    }

    #[test]
    fn sprites_have_priorities_and_shadows() {
        let mut vdp2 = vdp2();
        let mut vdp1 = Vdp1::new();
        // Type 0: priority register in bits 14 and 15, color in the low 11.
        // Register 0 is behind NBG0, register 1 before it.
        vdp2.write_register(reg::PRISA as u32, 0x0402);
        vdp2.write_register(reg::SDCTL as u32, 0x21);
        vdp2.write_color(0x40, GREEN);
        for (x, val) in [(1, 0x0040), (2, 0x4040), (3, 0x47FE)] {
            vdp1.write_framebuffer(x * 2, val);
        }
        vdp1.start_field();
        let line = vdp2.draw(0, &vdp1);
        assert_eq!(level(line[1]), 1);
        assert_eq!(line[2], 0x00FF00);
        // The shadow halves the color below
        assert_eq!(line[3] >> 16, 3 * 8 / 2);
        assert_eq!(level(line[4]), 4);
    }

    #[test]
    fn windows_hide_dots() {
        let mut vdp2 = vdp2();
        // W0 from (10, 0) to (19, 9), dots outside are not shown
        for (offset, val) in [
            (reg::WPSX0, 20),
            (reg::WPSX0 + 4, 38),
            (reg::WPSX0 + 6, 9),
            (reg::WCTLA, 3),
        ] {
            vdp2.write_register(offset as u32, val);
        }
        let shown = |line: Vec<u32>| (0..32).filter(|&x| level(line[x]) != 0).collect::<Vec<_>>();
        let inside = shown(vdp2.draw(5, &Vdp1::new()));
        let below = shown(vdp2.draw(10, &Vdp1::new()));
        assert_eq!(inside, (10..20).collect::<Vec<_>>());
        assert!(below.is_empty());

        // The other way round
        vdp2.write_register(reg::WCTLA as u32, 2);
        let outside = shown(vdp2.draw(5, &Vdp1::new()));
        assert_eq!(outside, (1..10).chain(20..32).collect::<Vec<_>>());
    }

    #[test]
    fn high_resolution_with_two_fields() {
        let mut vdp2 = vdp2();
        vdp2.write_register(reg::TVMD as u32, 0x80C2);
        vdp2.start_field();
        assert_eq!(vdp2.size(), (640, 448));
        assert!(vdp2.odd_field);
        // 32-bit color RAM
        vdp2.write_register(reg::RAMCTL as u32, 0x2000);
        vdp2.cram[4..8].copy_from_slice(&0x0012_3456u32.to_be_bytes());
        vdp2.update_palette();
        vdp2.draw_line(0, &Vdp1::new());
        assert_eq!(vdp2.picture[MAX_WIDTH + 1], 0x56_3412);
    }
}

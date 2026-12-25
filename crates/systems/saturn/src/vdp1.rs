//! VDP1: draws sprites, polygons and lines into two framebuffers
//!
//! A command is drawn at once, and the next one after a time estimated from the
//! number of dots.

use emu_core::serde_state::{big_array, blob};
use serde::{Deserialize, Serialize};

pub const VRAM_SIZE: usize = 0x8_0000;
/// Words of a framebuffer
const FB_WORDS: usize = 0x2_0000;

mod reg {
    pub const TVMR: usize = 0;
    pub const FBCR: usize = 1;
    pub const PTMR: usize = 2;
    pub const EWDR: usize = 3;
    pub const EWLR: usize = 4;
    pub const EWRR: usize = 5;
    pub const ENDR: usize = 6;
    pub const EDSR: usize = 8;
    pub const LOPR: usize = 9;
    pub const COPR: usize = 10;
    pub const MODR: usize = 11;
}

/// A corner, or another point on the screen
type Point = (i32, i32);

/// A color with 16 fraction bits per component
type Shade = [i32; 3];

/// Area that is erased in the framebuffer that is shown, as set when the
/// framebuffers changed
#[derive(Clone, Default, Serialize, Deserialize)]
struct EraseArea {
    /// The framebuffer has 512 x 512 bytes.
    square: bool,
    left: usize,
    right: usize,
    top: usize,
    bottom: usize,
    val: u16,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Vdp1 {
    #[serde(with = "blob")]
    pub vram: Vec<u8>,
    #[serde(with = "blob")]
    framebuffers: Vec<u16>,
    /// Number of the framebuffer that is drawn to
    drawing: usize,
    #[serde(with = "big_array")]
    regs: [u16; 12],
    /// The program has asked for an erase or a change (FBCR).
    manual: bool,
    erase_area: EraseArea,
    /// Next line to erase, behind the one that is shown
    erase_line: Option<usize>,
    /// The next vertical blank is used for the erase.
    erase_in_vblank: bool,
    /// A command list is being drawn.
    active: bool,
    /// Clock cycles until the next command
    wait: i64,
    system_clip: (i32, i32),
    user_clip: (i32, i32, i32, i32),
    local: Point,
    /// Address of the current command, and the one to return to
    command: u32,
    return_to: Option<u32>,
}

/// A command from the list
struct Command {
    control: u16,
    mode: u16,
    color: u16,
    /// Address of the character
    character: u32,
    /// Width and height of the character
    size: (i32, i32),
    points: [Point; 4],
    gouraud: Option<[Shade; 4]>,
}

/// Where the colors of a line come from
#[derive(Clone, Copy)]
enum Source {
    Color,
    /// A row of the character
    Row(i32),
}

impl Vdp1 {
    pub fn new() -> Self {
        Self {
            vram: vec![0; VRAM_SIZE],
            framebuffers: vec![0; FB_WORDS * 2],
            drawing: 0,
            regs: [0; 12],
            manual: false,
            erase_area: EraseArea::default(),
            erase_line: None,
            erase_in_vblank: false,
            active: false,
            wait: 0,
            system_clip: (0, 0),
            user_clip: (0, 0, 0, 0),
            local: (0, 0),
            command: 0,
            return_to: None,
        }
    }

    pub fn reset(&mut self) {
        self.regs = [0; 12];
        self.active = false;
        self.manual = false;
        self.erase_line = None;
        self.erase_in_vblank = false;
    }

    // --- Registers and memory ---

    pub fn read_register(&self, offset: u32) -> u16 {
        match offset as usize >> 1 & 0xF {
            i @ (reg::EDSR | reg::LOPR | reg::COPR) => self.regs[i],
            reg::MODR => {
                // Version and copies of write-only bits
                let bit = |reg: usize, from: u32, to: u32| (self.regs[reg] >> from & 1) << to;
                0x1000
                    | self.regs[reg::TVMR] & 0xF
                    | bit(reg::FBCR, 1, 4)
                    | bit(reg::FBCR, 2, 5)
                    | bit(reg::FBCR, 3, 6)
                    | bit(reg::FBCR, 4, 7)
                    | bit(reg::PTMR, 1, 8)
            }
            _ => 0,
        }
    }

    pub fn write_register(&mut self, offset: u32, val: u16) {
        let index = offset as usize >> 1 & 0xF;
        if index > reg::ENDR {
            return;
        }
        self.regs[index] = val;
        match index {
            reg::FBCR => self.manual |= val & 2 != 0,
            reg::PTMR if val & 1 != 0 => self.start(),
            reg::ENDR => self.active = false,
            _ => {}
        }
    }

    /// Dots of the framebuffer have 8 bits.
    fn bytes(&self) -> bool {
        self.regs[reg::TVMR] & 1 != 0
    }

    /// The picture is shown with one dot of the framebuffer per dot in the high
    /// resolution.
    pub fn narrow_dots(&self) -> bool {
        self.bytes()
    }

    /// The framebuffer is shown through the rotation of the VDP2.
    pub fn rotated(&self) -> bool {
        self.regs[reg::TVMR] & 2 != 0
    }

    /// Fields alternate between the even and the odd lines (DIE).
    fn interlaced(&self) -> bool {
        self.regs[reg::FBCR] & 8 != 0
    }

    /// Address of a dot in a framebuffer, in dots
    #[inline(always)]
    fn dot_address(&self, x: usize, y: usize) -> usize {
        match self.regs[reg::TVMR] & 3 {
            // 1024 x 256 bytes
            1 => (y & 0xFF) << 10 | x & 0x3FF,
            // 512 x 512 bytes
            3 => (y & 0x1FF) << 9 | x & 0x1FF,
            _ => (y & 0xFF) << 9 | x & 0x1FF,
        }
    }

    /// Dot of the framebuffer that is shown
    #[inline(always)]
    pub fn displayed(&self, x: i32, y: i32) -> u16 {
        let height = if self.regs[reg::TVMR] & 3 == 3 {
            512
        } else {
            256
        };
        let width = if self.regs[reg::TVMR] & 3 == 1 {
            1024
        } else {
            512
        };
        if x < 0 || x >= width || y < 0 || y >= height {
            return 0;
        }
        let addr = self.dot_address(x as usize, y as usize);
        let base = (self.drawing ^ 1) * FB_WORDS;
        if self.bytes() {
            self.framebuffers[base + addr / 2].to_be_bytes()[addr & 1] as u16
        } else {
            self.framebuffers[base + addr]
        }
    }

    pub fn read_framebuffer(&self, addr: u32) -> u16 {
        self.framebuffers[self.drawing * FB_WORDS + (addr as usize >> 1 & (FB_WORDS - 1))]
    }

    pub fn write_framebuffer(&mut self, addr: u32, val: u16) {
        self.framebuffers[self.drawing * FB_WORDS + (addr as usize >> 1 & (FB_WORDS - 1))] = val;
    }

    #[inline(always)]
    fn vram16(&self, addr: u32) -> u16 {
        let addr = addr as usize & (VRAM_SIZE - 2);
        u16::from_be_bytes([self.vram[addr], self.vram[addr + 1]])
    }

    // --- Frames ---

    /// The last vertical blank line ends: change the framebuffers, or begin to
    /// erase the one that is shown.
    pub fn start_field(&mut self) {
        let mode = self.regs[reg::FBCR];
        let every_field = mode & 2 == 0;
        let manual = std::mem::take(&mut self.manual);
        if every_field || manual && mode & 1 != 0 {
            self.drawing ^= 1;
            self.regs[reg::EDSR] >>= 1;
            self.regs[reg::LOPR] = self.regs[reg::COPR];
            // An unfinished drawing is given up
            self.active = false;
            self.set_erase_area();
            if self.regs[reg::PTMR] & 2 != 0 {
                self.start();
            }
        }
        self.erase_line = None;
        if every_field || manual && mode & 1 == 0 {
            if self.rotated() {
                self.erase_in_vblank = true;
            } else {
                self.erase_line = Some(self.erase_area.top);
            }
        }
    }

    fn set_erase_area(&mut self) {
        let start = self.regs[reg::EWLR] as usize;
        let end = self.regs[reg::EWRR] as usize;
        // Horizontal positions count 8 words
        self.erase_area = EraseArea {
            square: self.regs[reg::TVMR] & 3 == 3,
            left: (start >> 9 & 0x3F) * 8,
            right: (end >> 9 & 0x7F) * 8,
            top: start & 0x1FF,
            bottom: end & 0x1FF,
            val: self.regs[reg::EWDR],
        };
    }

    /// Erase a line in the framebuffer that is shown.
    fn erase_row(&mut self, y: usize, right: usize) {
        let area = &self.erase_area;
        let (row, mask) = if area.square {
            ((y & 0x1FF) << 8, 0xFF)
        } else {
            ((y & 0xFF) << 9, 0x1FF)
        };
        let base = (self.drawing ^ 1) * FB_WORDS + row;
        for x in area.left..right {
            self.framebuffers[base + (x & mask)] = area.val;
        }
    }

    /// A line of the picture has been shown, and one is erased behind it.
    pub fn finish_line(&mut self) {
        if let Some(y) = self.erase_line {
            let area = &self.erase_area;
            if y <= area.bottom {
                // Two words are the least
                self.erase_row(y, area.right.max(area.left + 2));
                self.erase_line = Some(y + 1);
            }
        }
    }

    /// The vertical blank begins, with this number of clock cycles. The program
    /// can have the framebuffer erased in it (VBE).
    pub fn start_vblank(&mut self, mut cycles: u32) {
        let wanted = std::mem::take(&mut self.erase_in_vblank);
        if !wanted && self.regs[reg::TVMR] & 8 == 0 {
            return;
        }
        let area = &self.erase_area;
        let width = area.right.saturating_sub(area.left).max(8);
        for y in area.top..=area.bottom.max(area.top) {
            // The time may be too short for all of it.
            let time = 8 + width as u32;
            if cycles < time {
                break;
            }
            cycles -= time;
            self.erase_row(y, self.erase_area.left + width);
        }
    }

    /// Let time pass. Returns true when the drawing has ended.
    pub fn advance(&mut self, cycles: u32) -> bool {
        if !self.active {
            return false;
        }
        self.wait -= cycles as i64;
        while self.wait <= 0 {
            let addr = self.command;
            let control = self.vram16(addr);
            self.regs[reg::COPR] = (addr >> 3) as u16;
            self.wait += 16;
            if control & 0x8000 != 0 {
                self.active = false;
                self.regs[reg::EDSR] |= 2;
                return true;
            }
            if control & 0x4000 == 0 {
                self.wait += self.execute(control) as i64;
            }
            let link = (self.vram16(addr + 2) as u32) << 3 & (VRAM_SIZE as u32 - 1) & !0x1F;
            let next = (addr + 0x20) & (VRAM_SIZE as u32 - 1);
            self.command = match control >> 12 & 3 {
                0 => next,
                1 => link,
                2 => {
                    // Calls do not nest
                    self.return_to.get_or_insert(next);
                    link
                }
                _ => self.return_to.take().unwrap_or(next),
            };
        }
        false
    }

    /// Begin with the command list.
    fn start(&mut self) {
        self.regs[reg::EDSR] &= !2;
        self.command = 0;
        self.return_to = None;
        self.active = true;
        self.wait = 16;
    }

    /// Execute a command. Returns the time for it.
    fn execute(&mut self, control: u16) -> u32 {
        let addr = self.command;
        let word = |offset: u32| self.vram16(addr + offset);
        let coordinate = |offset: u32| ((word(offset) << 3) as i16 >> 3) as i32;
        match control & 15 {
            8 | 11 => {
                self.user_clip = (
                    word(0x0C) as i32 & 0x3FF,
                    word(0x0E) as i32 & 0x1FF,
                    word(0x14) as i32 & 0x3FF,
                    word(0x16) as i32 & 0x1FF,
                );
                return 0;
            }
            9 => {
                self.system_clip = (word(0x14) as i32 & 0x3FF, word(0x16) as i32 & 0x1FF);
                return 0;
            }
            10 => {
                self.local = (coordinate(0x0C), coordinate(0x0E));
                return 0;
            }
            _ => {}
        }
        let points = std::array::from_fn(|i| {
            let offset = 0x0C + i as u32 * 4;
            (
                coordinate(offset) + self.local.0,
                coordinate(offset + 2) + self.local.1,
            )
        });
        let size = word(0x0A) as i32;
        let mode = word(0x04);
        let gouraud = (mode & 4 != 0).then(|| {
            let table = (word(0x1C) as u32) << 3;
            std::array::from_fn(|i| {
                let color = self.vram16(table + i as u32 * 2) as i32;
                [0, 5, 10].map(|shift| (color >> shift & 0x1F) << 16)
            })
        });
        let mut command = Command {
            control,
            mode,
            color: word(0x06),
            character: (word(0x08) as u32) << 3,
            size: ((size >> 8 & 0x3F) * 8, size & 0xFF),
            points,
            gouraud,
        };
        let (width, height) = command.size;
        match control & 15 {
            0 => {
                let (x, y) = points[0];
                let (right, bottom) = (x + width - 1, y + height - 1);
                command.points = [(x, y), (right, y), (right, bottom), (x, bottom)];
            }
            1 => command.points = command.scaled_points(word(0x10) as i16, word(0x12) as i16),
            _ => {}
        }
        match control & 15 {
            0..=3 if width == 0 || height == 0 => 0,
            0..=3 => self.draw_quad(&command, true),
            4 => self.draw_quad(&command, false),
            5 | 7 => {
                let mut time = 0;
                for i in 0..4 {
                    let next = (i + 1) & 3;
                    time += self.draw_edge(&command, i, next);
                }
                time
            }
            6 => self.draw_edge(&command, 0, 1),
            _ => 0,
        }
    }

    fn draw_edge(&mut self, command: &Command, from: usize, to: usize) -> u32 {
        let shades = command.gouraud.map(|table| (table[from], table[to]));
        let (from, to) = (command.points[from], command.points[to]);
        self.draw_line(command, from, to, Source::Color, shades, false)
    }

    /// Draw a quad as lines from the edge A-D to the edge B-C.
    fn draw_quad(&mut self, command: &Command, textured: bool) -> u32 {
        let [a, b, c, d] = command.points;
        // Nothing to see of it
        let (right, bottom) = self.system_clip;
        let points = &command.points;
        if points.iter().all(|p| p.0 < 0)
            || points.iter().all(|p| p.0 > right)
            || points.iter().all(|p| p.1 < 0)
            || points.iter().all(|p| p.1 > self.last_line(bottom))
        {
            return 16;
        }
        let length = |from: Point, to: Point| (to.0 - from.0).abs().max((to.1 - from.1).abs());
        let steps = length(a, d).max(length(b, c));
        let mut left = Interpolator::points(a, d, steps);
        let mut right = Interpolator::points(b, c, steps);
        let mut shades = command.gouraud.map(|table| {
            (
                ShadeInterpolator::new(table[0], table[3], steps),
                ShadeInterpolator::new(table[1], table[2], steps),
            )
        });
        let height = command.size.1;
        let flip = command.control & 0x20 != 0;
        let mut time = 0;
        for step in 0..=steps {
            let source = if textured {
                let row = texture_position(step, steps, height);
                Source::Row(if flip { height - 1 - row } else { row })
            } else {
                Source::Color
            };
            let line_shades = shades.map(|(left, right)| (left.current, right.current));
            time += self.draw_line(
                command,
                left.point(),
                right.point(),
                source,
                line_shades,
                true,
            );
            left.step();
            right.step();
            if let Some((left, right)) = &mut shades {
                left.step();
                right.step();
            }
        }
        time
    }

    /// Last line in the coordinates of the commands
    fn last_line(&self, bottom: i32) -> i32 {
        if self.interlaced() {
            bottom * 2 + 1
        } else {
            bottom
        }
    }

    /// Draw a line of dots. Quads get additional dots at the steps, so that
    /// there are no holes between their lines.
    fn draw_line(
        &mut self,
        command: &Command,
        from: Point,
        to: Point,
        source: Source,
        shades: Option<(Shade, Shade)>,
        fill_steps: bool,
    ) -> u32 {
        let (right, bottom) = self.system_clip;
        let bottom = self.last_line(bottom);
        if from.0.min(to.0) > right
            || from.1.min(to.1) > bottom
            || from.0.max(to.0) < 0
            || from.1.max(to.1) < 0
        {
            return 8;
        }
        let (dx, dy) = ((to.0 - from.0).abs(), (to.1 - from.1).abs());
        let (step_x, step_y) = ((to.0 - from.0).signum(), (to.1 - from.1).signum());
        let steps = dx.max(dy);
        let mut shade = shades.map(|(from, to)| ShadeInterpolator::new(from, to, steps));
        let width = command.size.0;
        let flip = command.control & 0x10 != 0;
        let mut end_codes = 0;
        let mut last_column = -1;
        let mut dot = Some(command.color);
        let mut error = steps / 2;
        let (mut x, mut y) = from;
        for step in 0..=steps {
            if let Source::Row(row) = source {
                let column = texture_position(step, steps, width);
                // Every column that is passed is read
                while last_column < column {
                    last_column += 1;
                    let u = if flip {
                        width - 1 - last_column
                    } else {
                        last_column
                    };
                    match self.fetch(command, row * width + u) {
                        Texel::Color(color) => dot = Some(color),
                        Texel::Transparent => dot = None,
                        Texel::End => {
                            dot = None;
                            end_codes += 1;
                        }
                    }
                    if end_codes == 2 {
                        return step as u32 + 8;
                    }
                }
            }
            if let Some(color) = dot {
                let shade = shade.as_ref().map(|shade| &shade.current);
                self.plot(command, x, y, color, shade);
            }
            if step == steps {
                break;
            }
            let (old_x, old_y) = (x, y);
            let minor_step;
            if dx >= dy {
                x += step_x;
                error -= dy;
                minor_step = error < 0;
                if minor_step {
                    error += dx;
                    y += step_y;
                }
            } else {
                y += step_y;
                error -= dx;
                minor_step = error < 0;
                if minor_step {
                    error += dy;
                    x += step_x;
                }
            }
            if minor_step && fill_steps {
                if let Some(color) = dot {
                    let shade = shade.as_ref().map(|shade| &shade.current);
                    // The corner is on the same side for all lines of a quad
                    let (x, y) = if step_x == step_y {
                        (x, old_y)
                    } else {
                        (old_x, y)
                    };
                    self.plot(command, x, y, color, shade);
                }
            }
            if let Some(shade) = &mut shade {
                shade.step();
            }
        }
        steps as u32 + 8
    }

    /// Read a dot of the character.
    #[inline]
    fn fetch(&self, command: &Command, index: i32) -> Texel {
        let mode = command.mode;
        let (show_all, ignore_end) = (mode & 0x40 != 0, mode & 0x80 != 0);
        let color = command.color;
        let index = index as u32;
        let addr = command.character;
        let byte = |offset: u32| self.vram[(addr + offset) as usize & (VRAM_SIZE - 1)] as u16;
        let (code, end, val) = match mode >> 3 & 7 {
            bits @ (0 | 1) => {
                let byte = byte(index / 2);
                let code = if index & 1 == 0 { byte >> 4 } else { byte & 15 };
                let val = if bits == 0 {
                    color & 0xFFF0 | code
                } else {
                    self.vram16(((color as u32) << 3) + code as u32 * 2)
                };
                (code, 15, val)
            }
            2 => {
                let code = byte(index);
                (code, 0xFF, color & 0xFFC0 | code & 0x3F)
            }
            3 => {
                let code = byte(index);
                (code, 0xFF, color & 0xFF80 | code & 0x7F)
            }
            4 => {
                let code = byte(index);
                (code, 0xFF, color & 0xFF00 | code)
            }
            _ => {
                let code = self.vram16(addr + index * 2);
                (code, 0x7FFF, code)
            }
        };
        if code == end && !ignore_end {
            Texel::End
        } else if code == 0 && !show_all {
            Texel::Transparent
        } else {
            Texel::Color(val)
        }
    }

    #[inline]
    fn plot(&mut self, command: &Command, x: i32, y: i32, mut color: u16, shade: Option<&Shade>) {
        let mode = command.mode;
        let (right, bottom) = self.system_clip;
        let line = if self.interlaced() {
            // Only the lines of the field (DIL)
            if y & 1 != (self.regs[reg::FBCR] >> 2 & 1) as i32 {
                return;
            }
            y >> 1
        } else {
            y
        };
        if x < 0 || line < 0 || x > right || line > bottom {
            return;
        }
        if mode & 0x100 != 0 && (x ^ y) & 1 != 0 {
            return;
        }
        if mode & 0x400 != 0 {
            let (left, top, right, bottom) = self.user_clip;
            let inside = (left..=right).contains(&x) && (top..=bottom).contains(&y);
            // Bit 9 shows what is outside
            if inside == (mode & 0x200 != 0) {
                return;
            }
        }
        let addr = self.dot_address(x as usize, line as usize);
        let base = self.drawing * FB_WORDS;
        if self.bytes() {
            let word = &mut self.framebuffers[base + addr / 2];
            let mut bytes = word.to_be_bytes();
            bytes[addr & 1] = color as u8;
            if mode & 0x8000 != 0 {
                bytes[addr & 1] |= 0x80;
            }
            *word = u16::from_be_bytes(bytes);
            return;
        }
        let old = &mut self.framebuffers[base + addr];
        if mode & 0x8000 != 0 {
            // MSB on: only this bit of the old dot changes
            *old |= 0x8000;
            return;
        }
        if let Some(shade) = shade {
            let component = |i: usize| {
                let val = (color >> (i * 5) & 0x1F) as i32 + (shade[i] >> 16) - 16;
                (val.clamp(0, 31) as u16) << (i * 5)
            };
            color = color & 0x8000 | component(0) | component(1) | component(2);
        }
        let half = |color: u16| color >> 1 & 0x3DEF;
        *old = match mode & 3 {
            0 => color,
            1 if *old & 0x8000 != 0 => half(*old) | 0x8000,
            1 => *old,
            2 => half(color) | color & 0x8000,
            _ if *old & 0x8000 != 0 => {
                let (a, b) = (color & 0x7FFF, *old & 0x7FFF);
                // Average without a carry between components
                ((a & b) + half(a ^ b)) | 0x8000
            }
            _ => color,
        };
    }

    /// Text about the state, for the debugger
    pub fn describe(&self) -> String {
        format!(
            "TVMR {:04X}, FBCR {:04X}, PTMR {:04X}, EDSR {:04X}, clip {:?}, local {:?}",
            self.regs[reg::TVMR],
            self.regs[reg::FBCR],
            self.regs[reg::PTMR],
            self.regs[reg::EDSR],
            self.system_clip,
            self.local
        )
    }
}

enum Texel {
    Color(u16),
    Transparent,
    /// End code: the second one in a line ends it
    End,
}

/// Position in the character for a step of a line
#[inline(always)]
fn texture_position(step: i32, steps: i32, size: i32) -> i32 {
    (step * size) / (steps + 1)
}

impl Command {
    /// Corners of a scaled sprite
    fn scaled_points(&self, width: i16, height: i16) -> [Point; 4] {
        let zoom_point = self.control >> 8 & 15;
        let (x, y) = self.points[0];
        if zoom_point == 0 {
            let (right, bottom) = self.points[2];
            return [(x, y), (right, y), (right, bottom), (x, bottom)];
        }
        let (width, height) = (width as i32, height as i32);
        // Position of the fixed point: start, center or end of the sprite
        let start = |position: i32, size: i32, point: u16| match point & 3 {
            2 => position - size / 2,
            3 => position - size,
            _ => position,
        };
        let left = start(x, width, zoom_point);
        let top = start(y, height, zoom_point >> 2);
        let (right, bottom) = (left + width, top + height);
        [(left, top), (right, top), (right, bottom), (left, bottom)]
    }
}

/// Goes from one point to another with the same number of steps as another line
struct Interpolator {
    current: [i32; 2],
    signs: [i32; 2],
    lengths: [i32; 2],
    errors: [i32; 2],
    steps: i32,
}

impl Interpolator {
    fn points(from: Point, to: Point, steps: i32) -> Self {
        let deltas = [to.0 - from.0, to.1 - from.1];
        Self {
            current: [from.0, from.1],
            signs: deltas.map(i32::signum),
            lengths: deltas.map(i32::abs),
            errors: [steps / 2; 2],
            steps,
        }
    }

    fn point(&self) -> Point {
        (self.current[0], self.current[1])
    }

    fn step(&mut self) {
        for i in 0..2 {
            self.errors[i] -= self.lengths[i];
            if self.errors[i] < 0 {
                self.errors[i] += self.steps;
                self.current[i] += self.signs[i];
            }
        }
    }
}

#[derive(Clone, Copy)]
struct ShadeInterpolator {
    current: Shade,
    step: Shade,
}

impl ShadeInterpolator {
    fn new(from: Shade, to: Shade, steps: i32) -> Self {
        let steps = steps.max(1);
        Self {
            current: from.map(|val| val + 0x8000),
            step: std::array::from_fn(|i| (to[i] - from[i]) / steps),
        }
    }

    #[inline(always)]
    fn step(&mut self) {
        for i in 0..3 {
            self.current[i] += self.step[i];
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: u16 = 0xFFFF;

    /// Words of a command: control, link, mode, color, character, size and the
    /// corners
    fn command(vdp1: &mut Vdp1, number: usize, words: [u16; 6], corners: &[i16]) {
        let corners = corners.iter().map(|&val| val as u16);
        for (i, word) in words.into_iter().chain(corners).enumerate() {
            let addr = number * 0x20 + i * 2;
            vdp1.vram[addr..addr + 2].copy_from_slice(&word.to_be_bytes());
        }
    }

    /// A VDP1 with the system clipping of 320 x 224 as the first command
    fn vdp1() -> Vdp1 {
        let mut vdp1 = Vdp1::new();
        command(&mut vdp1, 0, [9, 0, 0, 0, 0, 0], &[0, 0, 0, 0, 319, 223]);
        vdp1
    }

    /// Draw the list, and show it
    fn draw(vdp1: &mut Vdp1) {
        vdp1.write_register(4, 1);
        assert!(!vdp1.advance(1));
        assert!(vdp1.advance(10_000_000), "not finished");
        assert_eq!(vdp1.read_register(0x10) & 2, 2);
        vdp1.start_field();
    }

    fn count(vdp1: &Vdp1, color: u16) -> usize {
        (0..224)
            .flat_map(|y| (0..320).map(move |x| (x, y)))
            .filter(|&(x, y)| vdp1.displayed(x, y) == color)
            .count()
    }

    #[test]
    fn polygon_is_clipped() {
        let mut vdp1 = vdp1();
        // User clipping from (10, 10) to (19, 19)
        command(&mut vdp1, 1, [8, 0, 0, 0, 0, 0], &[10, 10, 0, 0, 19, 19]);
        let corners = [0, 0, 29, 0, 29, 29, 0, 29];
        command(&mut vdp1, 2, [4, 0, 0x400 | 0xC0, WHITE, 0, 0], &corners);
        command(&mut vdp1, 3, [0x8000, 0, 0, 0, 0, 0], &[]);
        let mut outside = vdp1.clone();
        draw(&mut vdp1);
        assert_eq!(count(&vdp1, WHITE), 100);
        assert_eq!(vdp1.displayed(10, 10), WHITE);
        assert_eq!(vdp1.displayed(9, 10), 0);

        // Only the part outside of the user clipping
        command(&mut outside, 2, [4, 0, 0x600 | 0xC0, WHITE, 0, 0], &corners);
        draw(&mut outside);
        assert_eq!(count(&outside, WHITE), 800);
    }

    #[test]
    fn sprite_with_transparent_dots_and_local_coordinates() {
        let mut vdp1 = vdp1();
        // 16 colors, 8 x 2 dots at 0x1000
        vdp1.vram[0x1000..0x1008].copy_from_slice(&[0x12, 0x30, 0, 4, 0x55, 0x55, 0x55, 0x55]);
        command(&mut vdp1, 1, [10, 0, 0, 0, 0, 0], &[100, 50]);
        command(&mut vdp1, 2, [0, 0, 0x80, 0x0700, 0x200, 0x0102], &[-4, 2]);
        command(&mut vdp1, 3, [0x8000, 0, 0, 0, 0, 0], &[]);
        draw(&mut vdp1);
        let row = |y| (96..104).map(|x| vdp1.displayed(x, y)).collect::<Vec<_>>();
        assert_eq!(row(52), [0x701, 0x702, 0x703, 0, 0, 0, 0, 0x704]);
        assert_eq!(row(53), [0x705; 8]);
        assert_eq!(row(54), [0; 8]);
    }

    #[test]
    fn list_with_calls_and_skipped_commands() {
        let mut vdp1 = vdp1();
        let dot = |x| [x, 0, x, 0, x, 0, x, 0];
        // 1 calls 5, which returns. 2 is skipped, and 3 jumps to 6.
        command(&mut vdp1, 1, [0x2004, 5 * 4, 0xC0, 1, 0, 0], &dot(1));
        command(&mut vdp1, 2, [0x4004, 0, 0xC0, 2, 0, 0], &dot(2));
        command(&mut vdp1, 3, [0x1004, 6 * 4, 0xC0, 3, 0, 0], &dot(3));
        command(&mut vdp1, 4, [4, 0, 0xC0, 4, 0, 0], &dot(4));
        command(&mut vdp1, 5, [0x3004, 0, 0xC0, 5, 0, 0], &dot(5));
        command(&mut vdp1, 6, [0x8000, 0, 0, 0, 0, 0], &[]);
        draw(&mut vdp1);
        let row: Vec<_> = (0..7).map(|x| vdp1.displayed(x, 0)).collect();
        assert_eq!(row, [0, 1, 0, 3, 0, 5, 0]);
    }

    #[test]
    fn framebuffer_with_bytes() {
        let mut vdp1 = vdp1();
        vdp1.write_register(0, 1);
        command(&mut vdp1, 0, [9, 0, 0, 0, 0, 0], &[0, 0, 0, 0, 1023, 255]);
        let corners = [601, 3, 603, 3, 603, 3, 601, 3];
        command(&mut vdp1, 1, [4, 0, 0xC0, 0x1234, 0, 0], &corners);
        command(&mut vdp1, 2, [0x8000, 0, 0, 0, 0, 0], &[]);
        draw(&mut vdp1);
        let row: Vec<_> = (600..605).map(|x| vdp1.displayed(x, 3)).collect();
        assert_eq!(row, [0, 0x34, 0x34, 0x34, 0]);
    }

    #[test]
    fn shown_framebuffer_is_erased() {
        let mut vdp1 = vdp1();
        command(&mut vdp1, 1, [0x8000, 0, 0, 0, 0, 0], &[]);
        // From (8, 1) to (15, 2)
        for (offset, val) in [(6, 0x8421), (8, 1 << 9 | 1), (10, 2 << 9 | 2)] {
            vdp1.write_register(offset, val);
        }
        vdp1.start_field();
        assert_eq!(count(&vdp1, 0x8421), 0);
        // Line by line behind the picture
        vdp1.finish_line();
        assert_eq!(count(&vdp1, 0x8421), 8);
        (0..223).for_each(|_| vdp1.finish_line());
        assert_eq!(count(&vdp1, 0x8421), 16);
        assert_eq!(vdp1.displayed(8, 1), 0x8421);
        vdp1.start_field();
        assert_eq!(count(&vdp1, 0x8421), 0);
        // In the vertical blank, for one line only
        vdp1.write_register(0, 8);
        vdp1.start_vblank(20);
        assert_eq!(count(&vdp1, 0x8421), 8);
    }

    #[test]
    fn end_flag_stays_until_the_change() {
        let mut vdp1 = vdp1();
        command(&mut vdp1, 1, [0x8000, 0, 0, 0, 0, 0], &[]);
        vdp1.write_register(4, 2);
        vdp1.start_field();
        assert_eq!(vdp1.read_register(0x10), 0);
        assert!(vdp1.advance(1000));
        assert_eq!(vdp1.read_register(0x10), 2);
        // Without a change, the program waits for one by itself
        vdp1.write_register(2, 2);
        vdp1.start_field();
        assert_eq!(vdp1.read_register(0x10), 2);
        vdp1.write_register(2, 3);
        vdp1.start_field();
        assert_eq!(vdp1.read_register(0x10), 1);
    }
}

//! HuC6260 video color encoder (VCE)
//!
//! It has the 512 colours, and gives the clock for the dots and the start of every
//! line and field to the video controller. [`Picture`] collects the dots of a field.

use crate::vdc::Vdc;
use emu_core::options::OptionValue;
use emu_core::types::Frame;
use serde::{Deserialize, Serialize};
use std::sync::OnceLock;

/// The clock that everything else is made of
pub const MASTER_HZ: f64 = 236.25e6 / 11.0;
pub const LINE_CLOCKS: u32 = 1365;
/// Lines of the sync pulse, which are the last ones of a field here
const VSYNC_LINES: u16 = 3;

/// Bits of the control register
const MORE_LINES: u8 = 0x04;
const GRAY: u8 = 0x80;

/// Added to a colour that is shown without its colour burst
const GRAY_COLOR: u16 = 0x200;

/// HuC6260 state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Vce {
    control: u8,
    /// Colour that the program accesses
    address: u16,
    /// 9 bits each: green, red, blue
    #[serde(with = "emu_core::serde_state::blob")]
    colors: Vec<u16>,
    /// Current line, clocks since its start, and until its next dot
    line: u16,
    clock: u32,
    next_dot: u32,
    /// Clocks for a dot on this line
    divider: u32,
    /// Fields since power on
    fields: u64,
}

impl Default for Vce {
    fn default() -> Self {
        Self::new()
    }
}

impl Vce {
    pub fn new() -> Self {
        Self {
            control: 0,
            address: 0,
            colors: vec![0; 512],
            line: 0,
            clock: 0,
            next_dot: 0,
            divider: 4,
            fields: 0,
        }
    }

    pub fn colors(&self) -> &[u16] {
        &self.colors
    }

    pub fn control(&self) -> u8 {
        self.control
    }

    pub fn line(&self) -> u16 {
        self.line
    }

    pub fn fields(&self) -> u64 {
        self.fields
    }

    /// Lines of a field
    pub fn lines(&self) -> u16 {
        262 + (self.control & MORE_LINES != 0) as u16
    }

    // --- Registers ---

    pub fn read(&mut self, address: u8) -> u8 {
        let val = self.peek(address);
        if address & 7 == 5 {
            self.address = (self.address + 1) & 0x1FF;
        }
        val
    }

    /// Read without side effects. Only the colours can be read.
    pub fn peek(&self, address: u8) -> u8 {
        let color = self.colors[self.address as usize];
        match address & 7 {
            4 => color as u8,
            5 => 0xFE | (color >> 8) as u8,
            _ => 0xFF,
        }
    }

    pub fn write(&mut self, address: u8, val: u8) {
        match address & 7 {
            0 => self.control = val,
            2 => self.address = self.address & 0x100 | val as u16,
            3 => self.address = self.address & 0xFF | (val as u16 & 1) << 8,
            4 => {
                let color = &mut self.colors[self.address as usize];
                *color = *color & 0x100 | val as u16;
            }
            5 => {
                let color = &mut self.colors[self.address as usize];
                *color = *color & 0xFF | (val as u16 & 1) << 8;
                self.address = (self.address + 1) & 0x1FF;
            }
            _ => {}
        }
    }

    // --- Timing ---

    /// Run for a number of clocks, less than a line. `mix` makes one colour number of
    /// those of all video controllers.
    #[inline]
    pub fn run(
        &mut self,
        clocks: u32,
        chips: &mut [Vdc],
        picture: &mut Picture,
        mix: impl Fn(u16, [u16; 2]) -> u16,
    ) {
        self.clock += clocks;
        self.run_dots(self.clock.min(LINE_CLOCKS), chips, picture, &mix);
        if self.clock >= LINE_CLOCKS {
            self.clock -= LINE_CLOCKS;
            self.start_line(chips, picture);
            self.run_dots(self.clock, chips, picture, &mix);
        }
    }

    #[inline]
    fn run_dots(
        &mut self,
        end: u32,
        chips: &mut [Vdc],
        picture: &mut Picture,
        mix: &impl Fn(u16, [u16; 2]) -> u16,
    ) {
        while self.next_dot < end {
            self.next_dot += self.divider;
            let is_shown = chips[0].is_displaying();
            let number = match chips {
                [chip] => chip.dot(),
                [first, second] => {
                    let dots = [first.dot(), second.dot()];
                    if is_shown {
                        mix(picture.shown_dots(), dots)
                    } else {
                        dots[0]
                    }
                }
                _ => 0,
            };
            let gray = if self.control & GRAY != 0 {
                GRAY_COLOR
            } else {
                0
            };
            picture.push(self.colors[number as usize & 0x1FF] | gray, is_shown);
        }
    }

    fn start_line(&mut self, chips: &mut [Vdc], picture: &mut Picture) {
        self.next_dot = 0;
        self.divider = [4, 3, 2, 2][(self.control & 3) as usize];
        self.line += 1;
        if self.line >= self.lines() {
            self.line = 0;
        }
        let is_sync = self.line == self.lines() - VSYNC_LINES;
        if is_sync {
            self.fields += 1;
        }
        picture.start_line(self.line, self.divider);
        // The sync pulse is longer with the middle clock.
        let dots = if self.divider == 3 { 32 } else { 24 };
        for chip in chips {
            chip.hsync(dots);
            if is_sync {
                chip.vsync();
            }
        }
    }
}

/// Which output of the console the television is connected to
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum Colors {
    /// What the chip gives as red, green and blue. No console has a socket for it.
    #[default]
    Rgb,
    /// The video signal that the consoles were made for
    Composite,
}

impl OptionValue for Colors {
    fn choices() -> Vec<Self> {
        vec![Self::Rgb, Self::Composite]
    }

    fn label(self) -> String {
        match self {
            Self::Rgb => "RGB",
            Self::Composite => "Composite, as on a television",
        }
        .into()
    }
}

impl Colors {
    /// All colours of the chip as 0xAARRGGBB, with [`GRAY_COLOR`] too
    fn table(self) -> &'static [u32; 0x400] {
        static TABLES: [OnceLock<[u32; 0x400]>; 2] = [const { OnceLock::new() }; 2];
        TABLES[self as usize].get_or_init(|| {
            std::array::from_fn(|color| match self {
                Self::Rgb => rgb(color as u16),
                Self::Composite => composite(color as u16),
            })
        })
    }
}

/// Green, red and blue of a colour, 0 to 7
fn levels(color: u16) -> [i32; 3] {
    [6, 3, 0].map(|shift| (color >> shift & 7) as i32)
}

/// A colour of the chip as 0xAARRGGBB
fn rgb(color: u16) -> u32 {
    let [green, red, blue] = levels(color).map(|level| level as u32 * 255 / 7);
    if color & GRAY_COLOR != 0 {
        let gray = (red * 299 + green * 587 + blue * 114) / 1000;
        return 0xFF00_0000 | (gray * 0x01_0101);
    }
    0xFF00_0000 | red << 16 | green << 8 | blue
}

/// A colour as it comes out of the composite output, as 0xAARRGGBB
///
/// The chip has a table with the brightness, 0 to 31, and two colour differences, -15 to
/// 15, for each colour. The differences are not those of the television standard, and what
/// comes out is turned a little. The table was read from a picture of the chip (Furrtek);
/// the simple sums here give the same, but for one step of the brightness in two colours.
/// The angle and the strength are those that Jamie Blanks found from measurements of a
/// console (Artemio Urbina).
fn composite(color: u16) -> u32 {
    const ANGLE: f64 = -10.4;
    const STRENGTH: f64 = 192.0 / 255.0;
    let [green, red, blue] = levels(color);
    let brightness = ((30 * red + 59 * green + 11 * blue) * 31 + 350) / 700;
    let y = brightness as f64 / 31.0;
    let (mut u, mut v) = (0.0, 0.0);
    if color & GRAY_COLOR == 0 {
        u = (2 * blue - red - green) as f64 / 15.0 * 0.436;
        v = (2 * (red - green)) as f64 / 15.0 * 0.615 * 0.96;
    }
    let (sin, cos) = ANGLE.to_radians().sin_cos();
    let (u, v) = (u * cos - v * sin, v * cos + u * sin);
    // Back to red, green and blue, as a television does it
    let [red, blue] = [v * 0.701 / 0.615, u * 0.886 / 0.436].map(|part| part * STRENGTH);
    let green = -(red * 0.299 + blue * 0.114) / 0.587;
    [red, green, blue].iter().fold(0xFF, |color, part| {
        let level = ((y + part).clamp(0.0, 1.0) * 255.0).round() as u32;
        color << 8 | level
    })
}

/// All 512 colours as 0xAARRGGBB
pub fn palette(colors: &[u16], output: Colors) -> Vec<u32> {
    let table = output.table();
    colors.iter().map(|&n| table[n as usize & 0x3FF]).collect()
}

const MAX_LINES: usize = 263;
/// Most dots in a line
const MAX_DOTS: usize = LINE_CLOCKS as usize / 2 + 1;

/// Where the picture is when nothing else is known: 224 lines
const FIRST_LINE: usize = 25;
const LINES: usize = 224;

/// The usual start and width of the picture in dots, for each length of a dot
fn usual_width(divider: u32) -> (usize, usize) {
    match divider {
        4 => (48, 256),
        3 => (64, 336),
        _ => (120, 512),
    }
}

/// Clocks for a dot of a picture with this width
pub fn divider_of(width: usize) -> u32 {
    // More than the usual width does not reach the next one.
    match width {
        0..=335 => 4,
        336..=511 => 3,
        _ => 2,
    }
}

#[derive(Debug, Clone, Copy)]
struct Line {
    divider: u32,
    dots: usize,
    /// First and last dot, plus one, that the video controller has drawn
    shown: Option<(usize, usize)>,
}

const NO_LINE: Line = Line {
    divider: 4,
    dots: 0,
    shown: None,
};

/// The dots of a field with the border around them
#[derive(Debug, Clone)]
pub struct Picture {
    pub colors: Colors,
    dots: Vec<u16>,
    lines: Vec<Line>,
    current: usize,
}

impl Default for Picture {
    fn default() -> Self {
        Self {
            colors: Colors::default(),
            dots: vec![0; MAX_LINES * MAX_DOTS],
            lines: vec![NO_LINE; MAX_LINES],
            current: 0,
        }
    }
}

impl Picture {
    fn start_line(&mut self, line: u16, divider: u32) {
        self.current = line as usize;
        self.lines[self.current] = Line { divider, ..NO_LINE };
    }

    /// Go on in the middle of a field that began in another picture.
    pub fn resume(&mut self, vce: &Vce) {
        self.current = (vce.line as usize).min(MAX_LINES - 1);
        self.lines[self.current] = Line {
            divider: vce.divider,
            dots: (vce.next_dot / vce.divider.max(1)) as usize,
            shown: None,
        };
    }

    /// Dots of the picture on this line so far
    fn shown_dots(&self) -> u16 {
        let shown = self.lines[self.current].shown;
        shown.map_or(0, |(first, end)| (end - first) as u16)
    }

    #[inline]
    fn push(&mut self, color: u16, is_shown: bool) {
        let line = &mut self.lines[self.current];
        if line.dots >= MAX_DOTS {
            return;
        }
        self.dots[self.current * MAX_DOTS + line.dots] = color;
        line.dots += 1;
        if is_shown {
            let first = line.shown.map_or(line.dots - 1, |(first, _)| first);
            line.shown = Some((first, line.dots));
        }
    }

    /// The last field without most of its border. All of what the program shows is in
    /// it, and the size only changes if that does not fit in the usual one.
    pub fn frame(&self) -> Frame {
        let shown = || {
            let lines = self.lines.iter().enumerate();
            lines.filter_map(|(n, line)| line.shown.map(|shown| (n, line.divider, shown)))
        };
        // Lines with other dots are drawn with the shortest ones.
        let divider = shown().map(|(_, divider, _)| divider).min().unwrap_or(4);
        let (mut left, width) = usual_width(divider);
        let mut right = left + width;
        let (mut top, mut bottom) = (FIRST_LINE, FIRST_LINE + LINES);
        for (n, line_divider, (first, end)) in shown() {
            let scaled = |dot: usize| dot * line_divider as usize / divider as usize;
            left = left.min(scaled(first));
            right = right.max(scaled(end));
            top = top.min(n);
            bottom = bottom.max(n + 1);
        }
        let colors = self.colors.table();
        let mut pixels = Vec::with_capacity((right - left) * (bottom - top));
        for n in top..bottom {
            let line = self.lines.get(n).unwrap_or(&NO_LINE);
            let dots = &self.dots[n.min(MAX_LINES - 1) * MAX_DOTS..][..line.dots];
            pixels.extend((left..right).map(|x| {
                let dot = x * divider as usize / line.divider as usize;
                colors[dots.get(dot).copied().unwrap_or(0) as usize & 0x3FF]
            }));
        }
        Frame {
            width: (right - left) as u32,
            height: (bottom - top) as u32,
            pixels,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn colors() {
        assert_eq!(rgb(0), 0xFF00_0000);
        assert_eq!(rgb(0x1FF), 0xFFFF_FFFF);
        assert_eq!(rgb(7 << 6), 0xFF00_FF00);
        assert_eq!(rgb(7 << 3), 0xFFFF_0000);
        assert_eq!(rgb(7), 0xFF00_00FF);
        assert_eq!(rgb(GRAY_COLOR | 0x1FF), 0xFFFF_FFFF);
        assert_eq!(rgb(GRAY_COLOR | 7), 0xFF1D_1D1D);
    }

    #[test]
    fn composite_colors() {
        let colors = Colors::Composite.table();
        // From the palette of Jamie Blanks
        for (color, expected) in [
            (0x000, 0xFF00_0000),
            (0x007, 0xFF09_03B5),
            (0x038, 0xFFC9_1123),
            (0x1C0, 0xFF25_E31F),
            (0x1FF, 0xFFFF_FFFF),
            (0x092, 0xFF4A_4A4A),
            (0x155, 0xFF5E_ACA5),
        ] {
            assert_eq!(colors[color], expected, "{color:#x}");
        }
        // Without the colour burst there is only the brightness.
        for color in &colors[0x200..] {
            let [_, red, green, blue] = color.to_be_bytes();
            assert!(red == green && green == blue);
        }
    }

    #[test]
    fn the_program_reads_and_writes_colors() {
        let mut vce = Vce::new();
        for (address, val) in [(2, 0xFF), (3, 1), (4, 0x34), (5, 0xFF), (4, 0x56)] {
            vce.write(address, val);
        }
        assert_eq!(vce.colors()[0x1FF], 0x134);
        assert_eq!(vce.colors()[0], 0x056);
        vce.write(2, 0xFF);
        vce.write(3, 1);
        assert_eq!([vce.read(4), vce.read(5), vce.read(4)], [0x34, 0xFF, 0x56]);
    }

    #[test]
    fn wide_pictures_make_the_frame_wider() {
        let mut picture = Picture::default();
        let frame = picture.frame();
        assert_eq!((frame.width, frame.height), (256, 224));
        // 272 dots from dot 40 on line 20
        picture.start_line(20, 4);
        for n in 0..341 {
            let is_shown = (40..312).contains(&n);
            picture.push(if is_shown { 7 } else { 0 }, is_shown);
        }
        assert_eq!(picture.shown_dots(), 272);
        let frame = picture.frame();
        assert_eq!((frame.width, frame.height), (272, 229));
        assert!(frame.pixels[..272].iter().all(|&pixel| pixel == rgb(7)));
        // Another line with dots of half the length: both have the same width.
        picture.start_line(21, 2);
        for n in 0..682 {
            picture.push(7, (120..632).contains(&n));
        }
        let frame = picture.frame();
        assert_eq!((frame.width, frame.height), (552, 229));
    }
}

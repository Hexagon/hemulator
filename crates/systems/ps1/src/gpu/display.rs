//! Display: sends VRAM to the screen line by line.
//!
//! Each line is read when the beam reaches it, so programs can change the display
//! address, the resolution or the picture itself further down the screen.
//!
//! The screen has a fixed window like a television set, and the picture lies in it
//! where the display ranges (GP1(06h) and GP1(07h)) put it. The window follows a
//! picture that would not be seen whole.

use super::{pixel15_to_argb, Gpu, VRes, VRAM_HEIGHT, VRAM_WIDTH};
use emu_core::types::Frame;

const BLACK: u32 = 0xFF00_0000;

/// Video clocks from the left to the right edge of the window
const WINDOW_CLOCKS: i32 = 2560;
/// The same for programs that fill more than a normal television shows
const MAX_CLOCKS: i32 = 2816;
/// Where the window normally begins: video clocks after the horizontal sync, and
/// lines after the vertical sync
const WINDOW_LEFT: i32 = 608;
const WINDOW_TOP_NTSC: i32 = 16;
const WINDOW_TOP_PAL: i32 = 35;
const WINDOW_LINES_NTSC: i32 = 240;
const WINDOW_LINES_PAL: i32 = 256;
const MAX_LINES: i32 = 288;

/// The part of the video signal that the current picture shows
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
pub(super) struct Window {
    /// The picture has begun.
    is_open: bool,
    left: i32,
    top: i32,
    /// Lines shown since the start of the picture
    lines_shown: u32,
}

/// Start of a window with this size that contains the range from `first` to `last`
fn window_start(normal: i32, size: i32, first: i32, last: i32) -> i32 {
    if last - first >= size {
        first
    } else {
        normal.clamp(last - size, first)
    }
}

impl Gpu {
    pub(super) fn has_two_fields(&self) -> bool {
        self.interlace && matches!(self.vres, VRes::V480)
    }

    /// The field that the display reads (true = odd lines). It changes when the
    /// vertical blanking starts, before `odd_field`, which changes at line 0.
    pub(super) fn field_on_display(&self) -> bool {
        let is_next_field = self.in_vblank && self.scanline >= self.vblank_start_line();
        self.odd_field ^ is_next_field
    }

    /// Pixels in this number of video clocks
    fn pixels_in(&self, clocks: i32) -> i32 {
        (clocks / self.dot_clock_divider() as i32 + 2) & !3
    }

    /// Where the window is with the present settings: its left edge and width in
    /// video clocks, and its first line and height in lines
    fn place_window(&self) -> [i32; 4] {
        let (first, last) = (
            self.display_horiz_start as i32,
            self.display_horiz_end as i32,
        );
        let clocks = (last - first).clamp(WINDOW_CLOCKS, MAX_CLOCKS);
        let left = window_start(WINDOW_LEFT, WINDOW_CLOCKS, first, last);

        let (first, last) = (self.display_vert_start as i32, self.display_vert_end as i32);
        let (normal_top, normal_lines) = if self.is_pal {
            (WINDOW_TOP_PAL, WINDOW_LINES_PAL)
        } else {
            (WINDOW_TOP_NTSC, WINDOW_LINES_NTSC)
        };
        let lines = (last - first).clamp(normal_lines, MAX_LINES);
        let top = window_start(normal_top, lines, first, last);
        [left, clocks, top, lines]
    }

    /// When the beam is at a place on the picture, with both axes from 0 to 1:
    /// video clocks since the horizontal sync, and lines since the vertical sync
    pub fn beam_at(&self, position: [f32; 2]) -> (u32, u32) {
        let [left, clocks, top, lines] = self.place_window();
        let at = |start: i32, size: i32, part: f32| {
            (start as f32 + size as f32 * part.clamp(0.0, 1.0)).max(0.0) as u32
        };
        (at(left, clocks, position[0]), at(top, lines, position[1]))
    }

    fn open_window(&mut self) {
        let [left, clocks, top, lines] = self.place_window();
        let width = self.pixels_in(clocks) as u32;
        let has_two_fields = self.has_two_fields();
        let height = (lines as u32) << u32::from(has_two_fields);
        if (self.frame.width, self.frame.height) != (width, height) {
            self.frame = Frame::new(width, height);
            self.frame.pixels.fill(BLACK);
        } else if !has_two_fields {
            // The lines of the other field stay otherwise.
            self.frame.pixels.fill(BLACK);
        }
        self.window = Window {
            is_open: true,
            left,
            top,
            lines_shown: 0,
        };
    }

    /// The beam reaches the left edge of the picture in the current line.
    pub(super) fn show_line(&mut self) {
        if !(self.display_vert_start..self.display_vert_end).contains(&self.scanline) {
            return;
        }
        if !self.window.is_open {
            self.open_window();
        }
        let (step, field) = if self.has_two_fields() {
            (2, u32::from(self.odd_field))
        } else {
            (1, 0)
        };
        let source_line = self.display_vram_y + self.window.lines_shown * step + field;
        self.window.lines_shown += 1;

        let width = self.frame.width as usize;
        let line = (self.scanline as i32 - self.window.top) * step as i32 + field as i32;
        if !(0..self.frame.height as i32).contains(&line) {
            return;
        }
        let divider = self.dot_clock_divider() as i32;
        let first = self.display_horiz_start as i32;
        let count = self.pixels_in((self.display_horiz_end as i32 - first).max(0));
        let offset = ((first - self.window.left).max(0) / divider) as usize;
        let row = &mut self.frame.pixels[line as usize * width..][..width];
        row.fill(BLACK);
        if self.display_disabled {
            return;
        }
        let vram = &self.vram[source_line as usize % VRAM_HEIGHT * VRAM_WIDTH..][..VRAM_WIDTH];
        let start = self.display_vram_x as usize;
        for (x, pixel) in row.iter_mut().skip(offset).take(count as usize).enumerate() {
            *pixel = if self.display_24bit {
                // Three bytes per pixel in 16-bit words
                let byte = start * 2 + x * 3;
                let word = |n: usize| u32::from(vram[(byte / 2 + n) % VRAM_WIDTH]);
                let color = (word(0) | word(1) << 16) >> (byte % 2 * 8);
                let [r, g, b, _] = color.to_le_bytes();
                u32::from_be_bytes([0xFF, r, g, b])
            } else {
                pixel15_to_argb(vram[(start + x) % VRAM_WIDTH])
            };
        }
    }

    /// The picture is finished. Without a visible line it is black.
    pub(super) fn close_window(&mut self) {
        if !std::mem::take(&mut self.window).is_open {
            self.frame.pixels.fill(BLACK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const RED: u32 = 0xFFFF_0000;

    /// Run until a picture is finished.
    fn next_picture(gpu: &mut Gpu) -> Frame {
        while !gpu.step_scanline().vblank_started {}
        gpu.frame.clone()
    }

    /// A display that is switched on, with one red pixel per line on a diagonal
    fn gpu(mode: u32, lines: std::ops::Range<u32>) -> Gpu {
        let mut gpu = Gpu::new();
        for y in 0..VRAM_HEIGHT {
            gpu.vram[y * VRAM_WIDTH + y] = 0x001F;
        }
        gpu.gp1_write(0x0800_0000 | mode);
        gpu.gp1_write(0x0600_0000 | 3168 << 12 | 608);
        gpu.gp1_write(0x0700_0000 | lines.end << 10 | lines.start);
        gpu.gp1_write(0x0300_0000);
        next_picture(&mut gpu);
        gpu
    }

    #[test]
    fn window_has_the_size_of_the_standard() {
        let picture = next_picture(&mut gpu(0x01, 0x10..0x100));
        assert_eq!((picture.width, picture.height), (320, 240));
        assert_eq!(picture.pixels[5 * 320 + 5], RED);
        let picture = next_picture(&mut gpu(0x09, 0x23..0x123));
        assert_eq!((picture.width, picture.height), (320, 256));
        assert_eq!(picture.pixels[255 * 320 + 255], RED);
    }

    #[test]
    fn the_beam_is_where_the_picture_is() {
        let gpu = gpu(0x01, 0x10..0x100);
        assert_eq!(gpu.beam_at([0.0, 0.0]), (608, 16));
        assert_eq!(gpu.beam_at([0.5, 0.5]), (608 + 1280, 16 + 120));
    }

    #[test]
    fn a_small_picture_has_borders() {
        let mut gpu = gpu(0x01, 0x18..0xF8);
        gpu.gp1_write(0x0600_0000 | (3168 - 80) << 12 | (608 + 80));
        let picture = next_picture(&mut gpu);
        assert_eq!((picture.width, picture.height), (320, 240));
        assert_eq!(picture.pixels[8 * 320 + 10], RED);
        assert!(picture.pixels[..8 * 320].iter().all(|&p| p == BLACK));
    }

    #[test]
    fn the_address_can_change_between_lines() {
        let mut gpu = gpu(0x01, 0x10..0x100);
        while gpu.scanline() != 0x10 + 100 {
            gpu.step_scanline();
        }
        gpu.gp1_write(0x0500_0000 | 2);
        let picture = next_picture(&mut gpu);
        assert_eq!(picture.pixels[50 * 320 + 50], RED);
        assert_eq!(picture.pixels[150 * 320 + 148], RED);
    }

    #[test]
    fn two_fields_make_a_picture() {
        let mut gpu = gpu(0x27, 0x10..0x100);
        next_picture(&mut gpu);
        let picture = next_picture(&mut gpu);
        assert_eq!((picture.width, picture.height), (640, 480));
        for y in [100, 101] {
            assert_eq!(picture.pixels[y * 640 + y], RED);
        }
    }
}

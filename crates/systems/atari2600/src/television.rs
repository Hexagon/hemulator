//! The TV set: television standards, and making pictures out of the TIA's
//! scanlines.
//!
//! The TIA has no notion of a frame. The program turns the vertical sync
//! signal on and off, and the TV starts a new picture there. The number of
//! lines is up to the program too; it also tells whether a game was made for
//! 60 Hz (NTSC) or 50 Hz (PAL, SECAM).

use crate::tia::{BLACK, LINE_CLOCKS, LINE_WIDTH};
use serde::{Deserialize, Serialize};

/// Television standard of the console
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub enum Standard {
    #[default]
    Ntsc,
    Pal,
    Secam,
}

impl emu_core::options::OptionValue for Standard {
    fn choices() -> Vec<Self> {
        vec![Self::Ntsc, Self::Pal]
    }

    fn label(self) -> String {
        match self {
            Self::Ntsc => "NTSC",
            Self::Pal => "PAL",
            Self::Secam => "SECAM",
        }
        .into()
    }
}

impl Standard {
    /// Color clock in Hz; the CPU runs at a third of it
    pub fn color_clock(self) -> f64 {
        match self {
            Standard::Ntsc => 3_579_545.0,
            Standard::Pal => 3_546_894.0,
            Standard::Secam => 3_562_500.0,
        }
    }

    /// Clock of the CPU in Hz, rounded
    #[inline]
    pub fn cpu_clock(self) -> u32 {
        match self {
            Standard::Ntsc => 1_193_182,
            Standard::Pal => 1_182_298,
            Standard::Secam => 1_187_500,
        }
    }

    /// Lines per frame as recommended to programmers
    pub fn scanlines(self) -> u32 {
        match self {
            Standard::Ntsc => 262,
            _ => 312,
        }
    }

    pub fn frame_rate(self) -> f64 {
        self.color_clock() / 228.0 / self.scanlines() as f64
    }

    /// Lines shown, and the first one counted from the end of vertical sync.
    /// They are centered on the picture area of a standard program.
    fn window(self) -> (u32, u32) {
        match self {
            Standard::Ntsc => (NTSC_HEIGHT as u32, 21),
            _ => (PAL_HEIGHT as u32, 24),
        }
    }

    pub fn height(self) -> usize {
        self.window().0 as usize
    }
}

const NTSC_HEIGHT: usize = 228;
const PAL_HEIGHT: usize = 274;

/// Without vertical sync, a picture ends after this many lines.
const MAX_LINES: u32 = 350;

/// Frames with more lines than this are for 50 Hz
const MAX_NTSC_LINES: u32 = 287;
/// Frames in a row that decide the standard
const DECIDING_FRAMES: u8 = 8;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Television {
    standard: Standard,
    /// Choose between NTSC and PAL by the number of lines
    automatic: bool,
    /// Frames in a row that suggest the other standard
    votes: u8,

    /// Lines since the end of vertical sync
    line: u32,
    /// Lines since the start of the last vertical sync
    lines_in_frame: u32,
    last_lines: u32,
    in_sync: bool,
    frames: u64,

    /// Picture being drawn and the last complete one, as color register values
    #[serde(with = "emu_core::serde_state::blob")]
    drawing: Vec<u8>,
    #[serde(with = "emu_core::serde_state::blob")]
    picture: Vec<u8>,
}

impl Television {
    /// `standard` = `None` finds out by itself.
    pub fn new(standard: Option<Standard>) -> Self {
        let automatic = standard.is_none();
        let standard = standard.unwrap_or_default();
        let blank = vec![BLACK; LINE_WIDTH * standard.height()];
        Self {
            standard,
            automatic,
            votes: 0,
            line: 0,
            lines_in_frame: 0,
            last_lines: 0,
            in_sync: false,
            frames: 0,
            drawing: blank.clone(),
            picture: blank,
        }
    }

    pub fn standard(&self) -> Standard {
        self.standard
    }

    /// Number of finished pictures
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Lines of the last frame, vertical sync included
    pub fn scanlines(&self) -> u32 {
        self.last_lines
    }

    /// Current line, counted from the end of vertical sync
    pub fn line(&self) -> u32 {
        self.line
    }

    /// Position of the beam in the picture, `clock` color clocks after the
    /// first pixel of the current line. Before it, the position continues that
    /// of the line before.
    pub fn beam(&self, clock: f32) -> (f32, f32) {
        let line = self.line as f32 - self.standard.window().1 as f32;
        if clock < 0.0 {
            (line - 1.0, clock + LINE_CLOCKS as f32)
        } else {
            (line, clock)
        }
    }

    /// The last picture, one color register value per pixel
    pub fn picture(&self) -> &[u8] {
        &self.picture
    }

    /// Take a scanline. `sync` is the state of vertical sync at its end.
    pub fn scanline(&mut self, pixels: &[u8; LINE_WIDTH], sync: bool) {
        if sync && !self.in_sync {
            self.finish_frame(true);
        } else if !sync && self.in_sync {
            self.line = 0;
        }
        self.in_sync = sync;
        self.lines_in_frame += 1;

        if !sync {
            let (height, first) = self.standard.window();
            if (first..first + height).contains(&self.line) {
                let start = (self.line - first) as usize * LINE_WIDTH;
                self.drawing[start..start + LINE_WIDTH].copy_from_slice(pixels);
            }
            self.line += 1;
        }
        if self.lines_in_frame >= MAX_LINES {
            self.finish_frame(false);
            self.line = 0;
        }
    }

    fn finish_frame(&mut self, synced: bool) {
        self.frames += 1;
        std::mem::swap(&mut self.drawing, &mut self.picture);
        self.drawing.fill(BLACK);
        self.last_lines = std::mem::take(&mut self.lines_in_frame);
        if self.automatic && synced {
            self.vote();
        }
    }

    fn vote(&mut self) {
        let suggested = if self.last_lines > MAX_NTSC_LINES {
            Standard::Pal
        } else {
            Standard::Ntsc
        };
        if suggested == self.standard {
            self.votes = 0;
            return;
        }
        self.votes += 1;
        if self.votes >= DECIDING_FRAMES {
            self.votes = 0;
            self.standard = suggested;
            let size = LINE_WIDTH * suggested.height();
            self.drawing.resize(size, BLACK);
            self.picture.resize(size, BLACK);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn frame(tv: &mut Television, lines: u32) {
        for line in 0..lines {
            tv.scanline(&[line as u8; LINE_WIDTH], line < 3);
        }
    }

    #[test]
    fn picture_is_placed_by_vertical_sync() {
        let mut tv = Television::new(None);
        for _ in 0..3 {
            frame(&mut tv, 262);
        }
        assert_eq!((tv.frames(), tv.scanlines()), (3, 262));
        assert_eq!(tv.picture().len(), LINE_WIDTH * NTSC_HEIGHT);
        assert_eq!(tv.picture()[0], 3 + 21);
        assert_eq!(tv.picture()[LINE_WIDTH * 10], 3 + 31);
    }

    #[test]
    fn number_of_lines_selects_the_standard() {
        let mut tv = Television::new(None);
        for _ in 0..DECIDING_FRAMES {
            frame(&mut tv, 312);
        }
        assert_eq!(tv.standard(), Standard::Ntsc);
        frame(&mut tv, 312);
        assert_eq!(tv.standard(), Standard::Pal);
        // A single odd frame changes nothing
        frame(&mut tv, 262);
        frame(&mut tv, 312);
        assert_eq!(tv.standard(), Standard::Pal);

        let mut fixed = Television::new(Some(Standard::Ntsc));
        for _ in 0..20 {
            frame(&mut fixed, 312);
        }
        assert_eq!(fixed.standard(), Standard::Ntsc);
    }

    #[test]
    fn frames_end_without_sync() {
        let mut tv = Television::new(None);
        for _ in 0..2 * MAX_LINES {
            tv.scanline(&[0; LINE_WIDTH], false);
        }
        assert_eq!(tv.frames(), 2);
    }
}

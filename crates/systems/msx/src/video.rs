//! Video: the TMS9918A of the MSX or the V9938 of the MSX2, with the border that
//! a television shows

use crate::Model;
use emu_core::renderer::Renderer;
use emu_core::tms9918a::{Tms9918a, LINES_PER_FRAME, LINES_PER_FRAME_PAL};
use emu_core::types::Frame;
use emu_core::v9938::V9938;
use serde::Deserialize;
use serde_json::{json, Value};

/// CPU cycles per line
const LINE_CYCLES: u32 = 228;
/// The V9938 and the CPU share a crystal
const V9938_TICKS: u32 = 6;

/// Display of the TMS9918A
const WIDTH: usize = 256;
const LINES: usize = 192;
/// Dots of border at each side, as the V9938 component has
const SIDE: usize = 8;
/// Lines of border above and below
const TOP: usize = 24;
const PICTURE_WIDTH: usize = WIDTH + 2 * SIDE;
const PICTURE_LINES: usize = LINES + 2 * TOP;

/// TMS9918A with its place in the frame
pub struct Msx1Video {
    chip: Box<Tms9918a>,
    /// CPU cycles since the start of the line
    cycles: u32,
    lines: u16,
    frames: u64,
    picture: Frame,
}

pub enum Video {
    Msx1(Msx1Video),
    Msx2(Box<V9938>),
}

impl Msx1Video {
    fn new() -> Self {
        Self {
            chip: Box::default(),
            cycles: 0,
            lines: LINES_PER_FRAME,
            frames: 0,
            picture: Frame::new(PICTURE_WIDTH as u32, PICTURE_LINES as u32),
        }
    }

    fn advance(&mut self, cycles: u32) {
        self.cycles += cycles;
        while self.cycles >= LINE_CYCLES {
            self.cycles -= LINE_CYCLES;
            self.finish_line();
        }
    }

    fn finish_line(&mut self) {
        let line = self.chip.scanline() as usize;
        self.chip.set_scanline((line as u16 + 1) % self.lines);

        // The picture begins in the border above the first line
        let y = (line + TOP) % self.lines as usize;
        if y < PICTURE_LINES {
            let row = &mut self.picture.pixels[y * PICTURE_WIDTH..][..PICTURE_WIDTH];
            row.fill(self.chip.backdrop_color());
            if line < LINES {
                let display = &self.chip.get_frame().pixels[line * WIDTH..][..WIDTH];
                row[SIDE..SIDE + WIDTH].copy_from_slice(display);
            }
        }
        if y == PICTURE_LINES - 1 {
            self.frames += 1;
        }
    }
}

impl Video {
    pub fn new(model: Model) -> Self {
        match model {
            Model::Msx => Self::Msx1(Msx1Video::new()),
            Model::Msx2 => Self::Msx2(Box::default()),
        }
    }

    /// Reset the chip. The TMS9918A is made for one television standard, while
    /// the BIOS selects it in the V9938.
    pub fn reset(&mut self, is_50_hz: bool) {
        match self {
            Self::Msx1(video) => {
                *video = Msx1Video::new();
                if is_50_hz {
                    video.lines = LINES_PER_FRAME_PAL;
                }
                video.chip.set_lines_per_frame(video.lines);
            }
            Self::Msx2(chip) => **chip = V9938::new(),
        }
    }

    /// Let CPU cycles pass
    #[inline]
    pub fn advance(&mut self, cycles: u32) {
        match self {
            Self::Msx1(video) => video.advance(cycles),
            Self::Msx2(chip) => chip.advance(cycles * V9938_TICKS),
        }
    }

    /// Number of finished pictures
    #[inline]
    pub fn frames(&self) -> u64 {
        match self {
            Self::Msx1(video) => video.frames,
            Self::Msx2(chip) => chip.frames(),
        }
    }

    pub fn picture(&self) -> &Frame {
        match self {
            Self::Msx1(video) => &video.picture,
            Self::Msx2(chip) => chip.picture(),
        }
    }

    pub fn lines_per_frame(&self) -> u16 {
        match self {
            Self::Msx1(video) => video.lines,
            Self::Msx2(chip) => chip.lines_per_frame(),
        }
    }

    pub fn cycles_per_frame(&self) -> u32 {
        self.lines_per_frame() as u32 * LINE_CYCLES
    }

    pub fn is_50_hz(&self) -> bool {
        self.lines_per_frame() == LINES_PER_FRAME_PAL
    }

    #[inline]
    pub fn interrupt_line(&self) -> bool {
        match self {
            Self::Msx1(video) => video.chip.interrupt_line(),
            Self::Msx2(chip) => chip.interrupt_line(),
        }
    }

    /// Read one of the ports 98h-9Bh
    pub fn read(&mut self, port: u8) -> u8 {
        match self {
            Self::Msx1(video) => match port & 3 {
                0 => video.chip.read_data(),
                1 => video.chip.read_status(),
                _ => 0xFF,
            },
            Self::Msx2(chip) => chip.read_port(port),
        }
    }

    pub fn write(&mut self, port: u8, value: u8) {
        match self {
            Self::Msx1(video) => match port & 3 {
                0 => video.chip.write_data(value),
                1 => video.chip.write_control(value),
                _ => {}
            },
            Self::Msx2(chip) => chip.write_port(port, value),
        }
    }

    /// Video RAM and registers
    pub fn memory(&self) -> (&[u8], &[u8]) {
        match self {
            Self::Msx1(video) => video.chip.memory(),
            Self::Msx2(chip) => (chip.vram(), chip.registers()),
        }
    }

    /// The 16 colors as ARGB
    pub fn palette(&self) -> Vec<u32> {
        match self {
            Self::Msx1(video) => video.chip.get_tile_viewer_data().1,
            Self::Msx2(chip) => chip.palette().to_vec(),
        }
    }

    pub fn state(&self) -> Value {
        match self {
            Self::Msx1(video) => json!({
                "tms9918a": video.chip.get_state(),
                "cycles": video.cycles,
                "frames": video.frames,
                "picture": video.picture,
            }),
            Self::Msx2(chip) => json!({ "v9938": chip }),
        }
    }

    pub fn set_state(&mut self, state: &Value) -> Result<(), serde_json::Error> {
        use serde::de::Error;
        match self {
            Self::Msx1(video) => {
                let picture = Frame::deserialize(&state["picture"])?;
                if picture.pixels.len() != video.picture.pixels.len() {
                    return Err(Error::custom("the picture has the wrong size"));
                }
                video.chip.set_state(&state["tms9918a"])?;
                video.chip.set_lines_per_frame(video.lines);
                video.picture = picture;
                video.cycles = u32::deserialize(&state["cycles"])? % LINE_CYCLES;
                video.frames = u64::deserialize(&state["frames"])?;
            }
            Self::Msx2(chip) => {
                let state = V9938::deserialize(&state["v9938"])?;
                chip.restore(state).map_err(Error::custom)?;
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn border_changes_color_from_line_to_line() {
        let mut video = Video::new(Model::Msx);
        video.reset(false);
        let color = |video: &mut Video, color: u8| {
            video.write(1, color);
            video.write(1, 0x87);
        };
        color(&mut video, 4);
        video.advance(100 * LINE_CYCLES);
        color(&mut video, 6);
        while video.frames() == 0 {
            video.advance(4);
        }
        let palette = video.palette();
        let picture = video.picture();
        assert_eq!((picture.width, picture.height), (272, 240));
        // The first frame begins at the display
        assert_eq!(picture.pixels[(TOP + 99) * PICTURE_WIDTH], palette[4]);
        assert_eq!(picture.pixels[(TOP + 100) * PICTURE_WIDTH], palette[6]);
        assert_eq!(picture.pixels[239 * PICTURE_WIDTH], palette[6]);
    }
}

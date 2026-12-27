//! Motorola 6845 CRT controller: its registers, and where its beam is.
//!
//! The adapter around it decides how many dots a character has, and what is drawn
//! when a line has been shown (see [`crate::cga`] and [`crate::mda`]).
//!
//! # References
//! - Motorola MC6845 data sheet

/// Lines of the vertical sync signal
const VSYNC_LINES: u32 = 16;

/// The programmable registers
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Crtc6845 {
    index: u8,
    registers: [u8; 18],
}

impl Crtc6845 {
    pub fn select(&mut self, index: u8) {
        self.index = index & 0x1F;
    }

    /// Write the selected register
    pub fn write(&mut self, value: u8) {
        const MASKS: [u8; 16] = [
            0xFF, 0xFF, 0xFF, 0x0F, 0x7F, 0x1F, 0x7F, 0x7F, 0x03, 0x1F, 0x7F, 0x1F, 0x3F, 0xFF,
            0x3F, 0xFF,
        ];
        if let Some(mask) = MASKS.get(self.index as usize) {
            self.registers[self.index as usize] = value & mask;
        }
    }

    /// Only the cursor and light pen positions can be read.
    pub fn read(&self) -> u8 {
        match self.index {
            14..=17 => self.registers[self.index as usize],
            _ => 0,
        }
    }

    /// Set a register as a program does, but without changing the selected one
    pub fn set(&mut self, register: u8, value: u8) {
        let index = std::mem::replace(&mut self.index, register);
        self.write(value);
        self.index = index;
    }

    pub fn register(&self, register: u8) -> u8 {
        self.registers[register as usize]
    }

    pub fn columns_total(&self) -> u32 {
        self.registers[0] as u32 + 1
    }
    pub fn columns_shown(&self) -> u32 {
        self.registers[1] as u32
    }
    pub fn hsync_column(&self) -> u32 {
        self.registers[2] as u32
    }
    /// Columns of the horizontal sync signal
    pub fn hsync_width(&self) -> u32 {
        self.registers[3] as u32
    }
    fn last_row(&self) -> u32 {
        self.registers[4] as u32
    }
    fn adjust_lines(&self) -> u32 {
        self.registers[5] as u32
    }
    fn rows_shown(&self) -> u32 {
        self.registers[6] as u32
    }
    fn vsync_row(&self) -> u32 {
        self.registers[7] as u32
    }
    fn last_line_of_row(&self) -> u32 {
        self.registers[9] as u32
    }
    fn start_address(&self) -> u16 {
        u16::from_be_bytes([self.registers[12], self.registers[13]])
    }
    pub fn cursor_address(&self) -> u16 {
        u16::from_be_bytes([self.registers[14], self.registers[15]])
    }

    /// Whether the cursor is on, and has this line of the characters
    pub fn cursor_on_line(&self, line: u32) -> bool {
        let start = self.registers[10];
        start & 0x60 != 0x20
            && (start as u32 & 0x1F..=self.registers[11] as u32 & 0x1F).contains(&line)
    }
}

/// What the beam has come to
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum BeamEvent {
    /// The end of the shown part of a line
    LineShown,
    /// A new line
    NextLine,
    /// A new line, where the vertical sync starts
    VerticalSync,
}

/// Where the 6845 is in the picture it generates
#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
pub struct Beam {
    /// Dots since the start of the line
    pub dot: u32,
    /// The shown part of this line is finished
    drawn: bool,
    row: u32,
    /// Line in the row
    pub line: u32,
    /// In the extra lines after the last row
    adjusting: bool,
    /// Address of the first character in the row
    pub address: u16,
    /// Lines since the vertical sync started
    pub since_vsync: u32,
}

impl Beam {
    pub fn in_vsync(&self) -> bool {
        self.since_vsync < VSYNC_LINES
    }

    /// Whether the row of the beam is one of those that are shown
    pub fn row_shown(&self, crtc: &Crtc6845) -> bool {
        self.row < crtc.rows_shown() && !self.adjusting
    }

    /// Move on until something happens or no `dots` are left. A character has
    /// `column_dots`. A monitor starts the next picture by itself if the sync does
    /// not come in `max_lines`.
    pub fn advance(
        &mut self,
        crtc: &Crtc6845,
        column_dots: u32,
        max_lines: u32,
        dots: &mut u32,
    ) -> Option<BeamEvent> {
        if *dots == 0 {
            return None;
        }
        let line_end = crtc.columns_total() * column_dots;
        let shown_end = (crtc.columns_shown() * column_dots).min(line_end);
        let next = if self.drawn { line_end } else { shown_end };
        // Registers may have changed so that the beam is past the end
        let step = next.saturating_sub(self.dot).min(*dots);
        self.dot += step;
        *dots -= step;
        if self.dot < next {
            return None;
        }
        if !self.drawn {
            self.drawn = true;
            return Some(BeamEvent::LineShown);
        }
        self.dot = 0;
        self.drawn = false;
        Some(if self.next_line(crtc, max_lines) {
            BeamEvent::VerticalSync
        } else {
            BeamEvent::NextLine
        })
    }

    /// Returns whether the vertical sync starts.
    fn next_line(&mut self, crtc: &Crtc6845, max_lines: u32) -> bool {
        self.since_vsync += 1;
        self.line += 1;
        if self.adjusting {
            if self.line >= crtc.adjust_lines() {
                self.start_picture(crtc);
            }
        } else if self.line > crtc.last_line_of_row() {
            self.line = 0;
            self.address = self.address.wrapping_add(crtc.columns_shown() as u16);
            if self.row == crtc.last_row() {
                if crtc.adjust_lines() > 0 {
                    self.adjusting = true;
                } else {
                    self.start_picture(crtc);
                }
            } else {
                // Seven bits: a row past the last one goes all the way round
                self.row = (self.row + 1) & 0x7F;
            }
        }
        let sync =
            !self.adjusting && self.line == 0 && self.row == crtc.vsync_row() && !self.in_vsync();
        if sync || self.since_vsync >= max_lines {
            self.since_vsync = 0;
            return true;
        }
        false
    }

    fn start_picture(&mut self, crtc: &Crtc6845) {
        self.adjusting = false;
        self.row = 0;
        self.line = 0;
        self.address = crtc.start_address();
    }
}

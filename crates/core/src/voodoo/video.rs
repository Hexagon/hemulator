//! Video timing, gamma and the picture

use super::registers::*;
use super::Chip;

/// Refresh rates that a monitor of the time could show, in Hz
const REFRESH: std::ops::RangeInclusive<u64> = 45..=125;

#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct Video {
    /// Length of a picture in nanoseconds
    period: u64,
    /// Time since the start of the vertical sync
    position: u64,
    /// Clocks per line, and lines per picture with those of the sync
    line_clocks: u64,
    lines: u64,
    sync_lines: u64,
    #[serde(with = "crate::serde_state::big_array")]
    gamma: [[u8; 3]; 33],
    /// Gamma for all values of a channel: red, green, blue
    #[serde(with = "crate::serde_state::big_array2")]
    curves: [[u8; 256]; 3],
    /// Retraces since the last swap
    pub retraces: u32,
    /// Retraces between the last swaps, 4 bits each
    pub history: u32,
}

impl Video {
    pub fn new() -> Self {
        let mut video = Self {
            period: 1_000_000_000 / 60,
            position: 0,
            line_clocks: 800,
            lines: 525,
            sync_lines: 2,
            // The last entry stands for 256
            gamma: std::array::from_fn(|index| [(index * 8) as u8; 3]),
            curves: [[0; 256]; 3],
            retraces: 0,
            history: 0,
        };
        video.update_curves();
        video
    }

    /// Work out the timing of section 13 from the registers
    pub fn set_timing(&mut self, registers: &[u32; 256], clock: u64) {
        let (h, v) = (registers[H_SYNC], registers[V_SYNC]);
        self.line_clocks = u64::from((h & 0x1FF) + (h >> 16 & 0x7FF) + 2);
        self.sync_lines = u64::from(v & 0x1FFF).max(1);
        self.lines = self.sync_lines + u64::from(v >> 16 & 0x1FFF);
        let clocks = self.line_clocks * self.lines;
        // The generator can run at twice the rate of the pixels. The chip
        // divides it in ways that depend on the board.
        let refresh = [clock, clock / 2]
            .map(|clock| clock / clocks)
            .into_iter()
            .find(|refresh| REFRESH.contains(refresh) && self.lines > 100);
        self.period = match refresh {
            Some(refresh) if clock / clocks == refresh => 1_000_000_000 * clocks / clock,
            Some(_) => 2_000_000_000 * clocks / clock,
            None => 1_000_000_000 / 60,
        };
    }

    /// Returns the number of retraces that began
    pub fn advance(&mut self, nanoseconds: u64) -> u64 {
        self.position += nanoseconds;
        let count = self.position / self.period;
        self.position %= self.period;
        count
    }

    fn raw_line(&self) -> u64 {
        self.position * self.lines / self.period
    }

    pub fn in_retrace(&self) -> bool {
        self.raw_line() < self.sync_lines
    }

    /// Lines since the end of the vertical sync, 0 during it
    pub fn line(&self) -> u32 {
        self.raw_line().saturating_sub(self.sync_lines) as u32
    }

    /// Clocks since the start of the line
    pub fn column(&self) -> u32 {
        let clocks = self.position * self.lines % self.period * self.line_clocks / self.period;
        clocks as u32 & 0x7FF
    }

    pub fn swapped(&mut self) {
        self.history = self.history << 4 | self.retraces.min(15);
        self.retraces = 0;
    }

    /// Write to the color lookup table
    pub fn set_gamma(&mut self, value: u32) {
        let index = (value >> 24 & 0x3F) as usize;
        if let Some(entry) = self.gamma.get_mut(index) {
            let [_, r, g, b] = value.to_be_bytes();
            *entry = [r, g, b];
            self.update_curves();
        }
    }

    /// The table has every eighth value and those between are interpolated
    fn update_curves(&mut self) {
        for (channel, curve) in self.curves.iter_mut().enumerate() {
            for (value, out) in curve.iter_mut().enumerate() {
                let [low, high] = [0, 1].map(|next| self.gamma[(value >> 3) + next][channel]);
                // Values rise, so that the difference is positive. That
                // way the last entry can be 256, stored as 0.
                let step = (u32::from(high.wrapping_sub(low)) * (value as u32 & 7)) >> 3;
                *out = low.wrapping_add(step as u8);
            }
        }
    }
}

impl Chip {
    pub fn drives_display(&self) -> bool {
        self.registers[FBI_INIT0] & 1 != 0 && self.registers[FBI_INIT1] & (1 << 8 | 1 << 12) == 0
    }

    /// Width and height of the buffer that is shown
    fn shown_size(&self) -> (usize, usize) {
        let dimensions = self.registers[VIDEO_DIMENSIONS];
        // Programs give the width less one
        let width = (((dimensions & 0x7FF) + 1) & !1) as usize;
        let height = (dimensions >> 16 & 0x7FF) as usize;
        (width.max(2), height.max(1))
    }

    /// Whether pixels and lines are shown twice
    fn doubling(&self) -> [bool; 2] {
        [20, 21].map(|bit| self.voodoo2() && self.registers[FBI_INIT5] >> bit & 1 != 0)
    }

    pub fn resolution(&self) -> (usize, usize) {
        self.shown_size()
    }

    pub fn render(&mut self, pixels: &mut Vec<u32>) -> (usize, usize) {
        let (width, height) = self.shown_size();
        let [double_x, double_y] = self.doubling();
        let base = self.buffer(self.front).unwrap_or_default().base;
        // The next picture may still be drawn in another buffer
        self.pool.sync_buffer(base);
        let pitch = self.pitch();
        let gamma = !self.voodoo2() || self.registers[FBI_INIT5] & 1 << 22 != 0;
        let curves = &self.video.curves;
        let shared = &self.pool.shared;
        pixels.clear();
        pixels.reserve(width * height);
        for y in 0..height {
            let start = base + (y >> usize::from(double_y)) * pitch;
            pixels.extend((0..width).map(|x| {
                let pixel = shared.load(start + (x >> usize::from(double_x)));
                let [_, r, g, b] = super::render::expanded(pixel);
                let [r, g, b] = if gamma {
                    [
                        curves[0][r as usize],
                        curves[1][g as usize],
                        curves[2][b as usize],
                    ]
                } else {
                    [r as u8, g as u8, b as u8]
                };
                u32::from_be_bytes([255, r, g, b])
            }));
        }
        (width, height)
    }
}

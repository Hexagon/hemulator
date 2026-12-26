//! How long the RDP is busy.
//!
//! Commands are read and take effect at most [`LOOKAHEAD_CLOCKS`] before the
//! RDP would get to them, so programs may still write what later commands
//! read. `SYNC_FULL` (and the DP interrupt it raises) waits until the RDP
//! would have finished. Games time
//! their main loop by that: with an RDP that needs no time, Donkey Kong 64
//! completes two pictures within one video frame and divides by zero.
//!
//! The model counts RCP clocks (62.5 MHz) from the peak rates of the chip:
//! one pixel per clock in 1-cycle mode, one per two clocks in 2-cycle mode,
//! eight bytes per clock in FILL and COPY mode. Memory often takes longer:
//! every line reads and writes colour and depth in separate RDRAM transfers
//! of at most 128 bytes, each with a start-up delay, which makes many small
//! triangles far more expensive than their area suggests. It is an estimate
//! and has not been measured against a console.

use std::collections::VecDeque;

use serde::{Deserialize, Serialize};

use super::*;

/// Timing units (see `N64Bus::tick_rsp`) per RCP clock.
const UNITS_PER_CLOCK: u32 = 3;
/// Clocks to set up the edge walker for a primitive.
const PRIMITIVE_CLOCKS: u32 = 8;
/// Clocks to step the edge walker to the next line.
const LINE_CLOCKS: u32 = 4;
/// Longest RDRAM transfer in bytes, and the clocks before its first byte.
const TRANSFER_BYTES: u32 = 128;
const TRANSFER_START_CLOCKS: u32 = 8;

/// Clocks to move `bytes` consecutive bytes to or from RDRAM.
fn transfer_clocks(bytes: u32) -> u32 {
    bytes.div_ceil(8) + bytes.div_ceil(TRANSFER_BYTES) * TRANSFER_START_CLOCKS
}

/// How far ahead commands are read. Taking them in groups keeps the cost of
/// handing work to the drawing threads low.
const LOOKAHEAD_CLOCKS: u32 = 2048;

/// With less accepted work than this (in units), more commands are read.
const LOW: u64 = (LOOKAHEAD_CLOCKS * UNITS_PER_CLOCK / 2) as u64;

/// Work the RDP has accepted but not finished.
#[derive(Clone, Debug, Default, Serialize, Deserialize)]
pub(crate) struct Busy {
    /// Timing units until all accepted work is done.
    remaining: u64,
    /// The same for each `SYNC_FULL` not yet reached, in order.
    syncs: VecDeque<u64>,
}

impl Busy {
    pub fn add_clocks(&mut self, clocks: u32) {
        self.remaining += u64::from(clocks * UNITS_PER_CLOCK);
    }

    /// A `SYNC_FULL` follows the work added so far.
    pub fn add_sync(&mut self) {
        self.syncs.push_back(self.remaining);
    }

    /// Let `units` pass. Returns true when a `SYNC_FULL` was reached.
    pub fn tick(&mut self, units: u64) -> bool {
        if self.idle() {
            return false;
        }
        self.remaining = self.remaining.saturating_sub(units);
        for s in &mut self.syncs {
            *s = s.saturating_sub(units);
        }
        let waiting = self.syncs.len();
        while self.syncs.front() == Some(&0) {
            self.syncs.pop_front();
        }
        self.syncs.len() != waiting
    }

    /// There is enough accepted work to read no more commands for now.
    pub fn full(&self) -> bool {
        self.remaining >= u64::from(LOOKAHEAD_CLOCKS * UNITS_PER_CLOCK)
    }

    /// Accepted work is running low: time to read more commands.
    pub fn low(&self) -> bool {
        self.remaining < LOW
    }

    /// Units until it is.
    pub fn until_low(&self) -> u64 {
        (self.remaining + 1).saturating_sub(LOW)
    }

    /// Units until the next `SYNC_FULL`.
    pub fn until_sync(&self) -> Option<u64> {
        self.syncs.front().copied()
    }

    pub fn idle(&self) -> bool {
        self.remaining == 0 && self.syncs.is_empty()
    }

    /// There is work for more than `units`.
    pub fn lasts(&self, units: u32) -> bool {
        self.remaining > u64::from(units)
    }
}

impl Renderer {
    /// RCP clocks the command keeps the RDP busy, in the current state (call
    /// before [`Self::execute`]).
    pub(super) fn command_clocks(&self, cmd_id: u32, w: &[u32]) -> u32 {
        // Reading the command itself.
        let fetch = w.len() as u32 / 2;
        let work = match cmd_id {
            0x08..=0x0F => PRIMITIVE_CLOCKS + self.draw_clocks(&self.triangle_edges(w)),
            0x24 | 0x25 | 0x36 => PRIMITIVE_CLOCKS + self.draw_clocks(&self.rect_coords(w)),
            0x30 | 0x33 | 0x34 => self
                .load_source(cmd_id, w)
                .map_or(0, |(_, len)| transfer_clocks(len)),
            _ => 0,
        };
        fetch + work
    }

    /// Clocks for the lines of a primitive inside the scissor box, sampled
    /// at the middle of each line.
    fn draw_clocks(&self, setup: &TriangleSetup) -> u32 {
        let line_clocks = self.line_clocks();
        let sc = &self.scissor;
        let first = (setup.yh.max(sc.ylo) >> 2).max(0);
        let last = ((setup.yl.min(sc.yhi) - 1) >> 2).min(first + 1023);
        let left_limit = i64::from(sc.xlo >> 2);
        let right_limit = i64::from((sc.xhi + 3) >> 2).min(i64::from(self.fb_width));
        let at = |x: i32, slope: i32, sub_lines: i32| {
            (i64::from(x) + i64::from(slope) * i64::from(sub_lines)) >> 15
        };
        let top = setup.yh & !3;
        let mut clocks = 0;
        for y in first..=last {
            let sub = y * 4 + 2;
            let major = at(setup.xh, setup.dxhdy, sub - top);
            let minor = if sub < setup.ym {
                at(setup.xm, setup.dxmdy, sub - top)
            } else {
                at(setup.xl, setup.dxldy, sub - setup.ym)
            };
            let (left, right) = if setup.flags & TRI_FLIP != 0 {
                (major, minor)
            } else {
                (minor, major)
            };
            let width = right.min(right_limit) - left.max(left_limit);
            clocks += LINE_CLOCKS + line_clocks(width.max(0) as u32);
        }
        clocks
    }

    /// Clocks for one line of the given number of pixels in this state.
    fn line_clocks(&self) -> impl Fn(u32) -> u32 {
        let color = match self.fb_fmt {
            FbFormat::I4 | FbFormat::I8 => 1,
            FbFormat::Rgba5551 | FbFormat::Ia88 => 2,
            FbFormat::Rgba8888 => 4,
        };
        let pipeline = match (self.blend_mode(), self.static_flags & RAST_MULTI_CYCLE != 0) {
            (false, _) => 0,
            (true, false) => 1,
            (true, true) => 2,
        };
        let reads_color = self.blend_mode() && self.depth_blend_flags & DB_IMAGE_READ != 0;
        let color_transfers = 1 + u32::from(reads_color);
        let depth_transfers = u32::from(self.reads_depth()) + u32::from(self.writes_depth());
        move |pixels| {
            let memory = color_transfers * transfer_clocks(pixels * color)
                + depth_transfers * transfer_clocks(pixels * 2);
            memory.max(pixels * pipeline)
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn renderer(other_modes: u32) -> Renderer {
        let mut r = Renderer::new();
        // 16-bit colour image, 320 pixels wide; scissor 320x240.
        r.execute(0x3F, &[0x3F10_013F, 0x1000], &mut []);
        r.execute(0x2D, &[0x2D00_0000, (320 << 14) | (240 << 2)], &mut []);
        r.execute(0x2F, &[0x2F00_0000 | other_modes, 0], &mut []);
        r
    }

    /// FILL_RECTANGLE (0, 0)-(319, `last_line`).
    fn rectangle(last_line: u32) -> [u32; 2] {
        [0x3600_0000 | (319 << 14) | (last_line << 2), 0]
    }

    #[test]
    fn drawing_mode_sets_the_cost() {
        let clocks = |modes| renderer(modes).command_clocks(0x36, &rectangle(239));
        let (fill, one, two) = (clocks(3 << 20), clocks(0), clocks(1 << 20));
        // 320 x 240 pixels at 4, 1 and 1/2 pixels per clock.
        assert!((19_200..40_000).contains(&fill), "{fill}");
        assert!((76_000..90_000).contains(&one), "{one}");
        assert!((153_000..170_000).contains(&two), "{two}");
    }

    #[test]
    fn only_lines_inside_the_scissor_box_count() {
        let r = renderer(0);
        let inside = r.command_clocks(0x36, &rectangle(240));
        assert_eq!(r.command_clocks(0x36, &rectangle(900)), inside);
    }

    #[test]
    fn syncs_are_reached_in_order() {
        let mut busy = Busy::default();
        assert!(!busy.tick(100), "nothing queued");
        busy.add_clocks(10);
        busy.add_sync();
        busy.add_clocks(20);
        busy.add_sync();
        assert!(!busy.tick(29));
        assert!(busy.tick(1), "first sync after 10 clocks");
        assert!(!busy.idle());
        assert!(!busy.tick(59));
        assert!(busy.tick(1));
        assert!(busy.idle());
    }
}

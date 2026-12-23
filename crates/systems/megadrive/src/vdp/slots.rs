//! What the VDP does with each memory access of a line.
//!
//! A line of 3420 master clocks holds 210 accesses in the mode with 40 cells and
//! 171 in the mode with 32. They follow a fixed schedule. The H counter counts
//! them, with a jump in the horizontal sync, so a line is described here from H
//! counter 0. (The V counter counts before that, see [`Layout::line_change`].)

/// An access to VRAM
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Slot {
    /// Both name table entries of plane A (0) or B (1) for the cells before `column`
    Map { plane: u8, column: u8 },
    /// Pixels of the left (0) or right (1) cell of a pair
    Pattern { plane: u8, cell: u8 },
    /// Second pattern of plane B. After it the cells before `column` can be drawn.
    LastPattern { column: u8 },
    /// Tile and X position of a sprite on the next line
    SpriteInfo,
    /// Four bytes of sprite pixels for the next line
    SpritePattern,
    /// Horizontal scroll of both planes
    HScroll,
    /// Free for the processor and DMA
    External,
    /// Refresh of the memory chips
    Refresh,
}

/// Schedule and positions for one of the two widths
#[derive(Debug)]
pub struct Layout {
    pub count: usize,
    pub active: [Slot; 210],
    /// The same accesses while the display is off
    pub blank: [Slot; 210],
    /// H counter value of each access
    pub h_counter: [u8; 210],
    /// Length in master clocks
    pub clocks: [u8; 210],
    /// Width of the picture in pixels
    pub width: usize,
    /// The V counter counts and the horizontal interrupt counter too
    pub line_change: usize,
    /// The search for the sprites of the next line begins
    pub sprite_scan: usize,
    /// The sprites are drawn into the line buffer from here on
    pub sprite_draw: usize,
    /// VSRAM is read for the scroll of the whole planes
    pub vscroll_latch: usize,
    /// The horizontal blank of the status register begins after this
    pub h_blank: usize,
    pub sprites_per_line: usize,
    pub sprites_per_frame: usize,
}

const fn layout(is_wide: bool) -> Layout {
    let columns = if is_wide { 20 } else { 16 };
    let count = if is_wide { 210 } else { 171 };
    // The H counter jumps over these values.
    let (last, next) = if is_wide { (182, 229) } else { (147, 233) };
    let mut result = Layout {
        count,
        active: [Slot::SpritePattern; 210],
        blank: [Slot::External; 210],
        h_counter: [0; 210],
        clocks: [if is_wide { 16 } else { 20 }; 210],
        width: columns * 16,
        line_change: columns * 8 + 5,
        sprite_scan: columns * 8 + 7,
        sprite_draw: columns * 8 + 3,
        vscroll_latch: if is_wide { 165 } else { 158 },
        h_blank: if is_wide { 178 } else { 148 },
        sprites_per_line: columns,
        sprites_per_frame: columns * 4,
    };

    // The columns, each two cells wide. Column 0 is only partly visible.
    let mut column = 0;
    while column <= columns {
        // Column 0 is fetched at the end of the line before.
        let start = if column == 0 {
            count - 7
        } else {
            column * 8 - 7
        };
        let id = column as u8 * 2;
        let every_fourth = column > 0 && column % 4 == 0;
        result.active[start] = Slot::Map {
            plane: 0,
            column: id,
        };
        if column > 0 {
            result.active[start + 1] = if every_fourth {
                Slot::Refresh
            } else {
                Slot::External
            };
            result.active[start + 5] = Slot::SpriteInfo;
        }
        result.active[start + 2] = Slot::Pattern { plane: 0, cell: 0 };
        result.active[start + 3] = Slot::Pattern { plane: 0, cell: 1 };
        result.active[start + 4] = Slot::Map {
            plane: 1,
            column: id,
        };
        result.active[start + 6] = Slot::Pattern { plane: 1, cell: 0 };
        result.active[(start + 7) % count] = Slot::LastPattern { column: id };
        column += 1;
    }
    result.active[columns * 8 + 1] = Slot::External;
    result.active[columns * 8 + 2] = Slot::External;
    if is_wide {
        result.active[232 - 46] = Slot::External;
    } else {
        result.active[145] = Slot::External;
        result.active[243 - 85] = Slot::External;
    }

    let mut n = 0;
    while n < count {
        let counter = if n <= last { n } else { n + next - last - 1 };
        result.h_counter[n] = counter as u8;
        match (is_wide, counter) {
            (true, 26 | 59 | 90 | 122 | 154 | 250) | (false, 19 | 51 | 83 | 115 | 243) => {
                result.blank[n] = Slot::Refresh;
            }
            (_, 244) => result.active[n] = Slot::HScroll,
            _ => {}
        }
        // The pixel clock is slower in the horizontal sync.
        if is_wide && counter >= 230 && counter < 247 {
            result.clocks[n] = match counter - 230 {
                0 | 16 => 19,
                4 | 8 | 12 => 18,
                _ => 20,
            };
        }
        n += 1;
    }
    result
}

pub static NARROW: Layout = layout(false);
pub static WIDE: Layout = layout(true);

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_line_is_3420_clocks() {
        for layout in [&NARROW, &WIDE] {
            let clocks: u32 = layout.clocks[..layout.count]
                .iter()
                .map(|&n| n as u32)
                .sum();
            assert_eq!(clocks, 3420);
            assert_eq!(layout.h_counter[layout.count - 1], 255);
        }
    }

    #[test]
    fn accesses_per_line() {
        for (layout, columns, external) in [(&NARROW, 16, 16), (&WIDE, 20, 18)] {
            let count = |wanted: fn(&Slot) -> bool| {
                layout.active[..layout.count]
                    .iter()
                    .filter(|&slot| wanted(slot))
                    .count()
            };
            assert_eq!(count(|slot| *slot == Slot::External), external);
            assert_eq!(count(|slot| *slot == Slot::SpriteInfo), columns);
            assert_eq!(count(|slot| *slot == Slot::SpritePattern), columns * 2);
            assert_eq!(count(|slot| *slot == Slot::HScroll), 1);
        }
    }
}

//! GTIA (CO14805): colors, player/missile graphics, collisions and priority.
//!
//! GTIA receives playfield codes from ANTIC, two per machine cycle, merges
//! them with its four players and four missiles and looks up the color. It
//! works on color clocks (228 per scan line); high resolution modes give two
//! pixels per color clock.
//!
//! # Registers ($C000-$C01F on the 5200, $D000-$D01F on the computers)
//!
//! | Offset  | Write      | Read                      |
//! |---------|------------|---------------------------|
//! | $00-$03 | HPOSP0-3   | M0PF-M3PF                 |
//! | $04-$07 | HPOSM0-3   | P0PF-P3PF                 |
//! | $08-$0B | SIZEP0-3   | M0PL-M3PL                 |
//! | $0C     | SIZEM      | P0PL                      |
//! | $0D-$0F | GRAFP0-2   | P1PL-P3PL                 |
//! | $10     | GRAFP3     | TRIG0                     |
//! | $11     | GRAFM      | TRIG1                     |
//! | $12-$13 | COLPM0-1   | TRIG2-3                   |
//! | $14     | COLPM2     | PAL                       |
//! | $15     | COLPM3     |                           |
//! | $16-$19 | COLPF0-3   |                           |
//! | $1A     | COLBK      |                           |
//! | $1B     | PRIOR      |                           |
//! | $1C     | VDELAY     |                           |
//! | $1D     | GRACTL     |                           |
//! | $1E     | HITCLR     |                           |
//! | $1F     | CONSOL     | CONSOL                    |
//!
//! Reference: Altirra Hardware Reference Manual, chapter 6.

use serde::{Deserialize, Serialize};
use std::collections::VecDeque;

use super::antic::{AN_BACKGROUND, AN_PLAYFIELD};

/// Visible width in high resolution pixels (color clocks $2C-$D3)
pub const FRAME_WIDTH: usize = 336;
/// Visible scan lines (8-247)
pub const FRAME_HEIGHT: usize = 240;
/// Color clock at the left edge of the frame
const FRAME_LEFT: i16 = 0x2C;

/// Color clocks outside horizontal blank
const ACTIVE_FIRST: i16 = 0x22;
const ACTIVE_LAST: i16 = 0xDD;

/// Playfield layers
const PF0: u8 = 0x01;
const PF1: u8 = 0x02;
const PF2: u8 = 0x04;
const PF3: u8 = 0x08;

/// PRIOR bits
const PRIOR_FIFTH_PLAYER: u8 = 0x10;
const PRIOR_MULTICOLOR: u8 = 0x20;

/// GRACTL bits
const GRACTL_MISSILES: u8 = 0x01;
const GRACTL_PLAYERS: u8 = 0x02;
const GRACTL_LATCH_TRIGGERS: u8 = 0x04;

/// Shift register of a player (8 bits) or missile (2 bits, at the top).
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Object {
    hpos: u8,
    size: u8,
    graphics: u8,
    shift: u8,
    state: u8,
}

impl Object {
    /// Advance one color clock and return whether the object is visible.
    #[inline(always)]
    fn clock(&mut self, x: u8) -> bool {
        if self.hpos == x {
            // Going back to state 0 shifts the rest of the previous image
            if self.state != 0 {
                self.shift <<= 1;
                self.state = 0;
            }
            self.shift |= self.graphics;
        }
        let out = self.shift & 0x80 != 0;
        self.state = (self.state + 1) & self.size;
        if self.state == 0 {
            self.shift <<= 1;
        }
        out
    }
}

/// A register write on its way through the chip
#[derive(Debug, Clone, Copy, Serialize, Deserialize)]
struct DelayedWrite {
    /// Color clocks left
    delay: u8,
    reg: u8,
    val: u8,
    mask: u8,
}

/// Position of the machine cycle being drawn, and bus state seen by GTIA
#[derive(Debug, Clone, Copy)]
pub struct CycleInput {
    /// Playfield codes for the two color clocks
    pub codes: [u8; 2],
    /// Horizontal position of the first color clock
    pub color_clock: i16,
    /// ANTIC's current scan line and cycle
    pub line: u16,
    pub cycle: u8,
    pub vblank: bool,
    /// ANTIC sends high resolution data
    pub hires: bool,
    /// The CPU was halted for DMA in this cycle
    pub halted: bool,
    /// Value on the data bus
    pub data: u8,
}

/// GTIA chip state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Gtia {
    /// Players 0-3 followed by missiles 0-3
    objects: [Object; 8],
    /// COLPM0-3, COLPF0-3, COLBK
    colors: [u8; 9],
    prior: u8,
    vdelay: u8,
    gractl: u8,
    consol: u8,
    sizem: u8,
    /// Collisions: missile/playfield, player/playfield, missile/player,
    /// player/player
    collisions: [[u8; 4]; 4],
    /// Trigger lines (true = pressed) and latches
    triggers: [bool; 4],
    /// Console keys: bits 0-2 pull the CONSOL lines low
    #[serde(default)]
    console_keys: u8,
    trigger_latch: [bool; 4],
    pal: bool,

    delayed: VecDeque<DelayedWrite>,
    /// High resolution flip-flop, set in horizontal blank
    hires: bool,
    /// Cycles since the missile fetch of this line
    dma_step: Option<u8>,
    /// Previous four-bit pixel (mode 10 is one color clock late)
    last_pixel: u8,

    #[serde(skip, default = "new_frame")]
    frame: Vec<u8>,
}

fn new_frame() -> Vec<u8> {
    vec![0; FRAME_WIDTH * FRAME_HEIGHT]
}

impl Default for Gtia {
    fn default() -> Self {
        Self::new()
    }
}

impl Gtia {
    pub fn new() -> Self {
        Self {
            objects: [Object::default(); 8],
            colors: [0; 9],
            prior: 0,
            vdelay: 0,
            gractl: 0,
            consol: 0,
            sizem: 0,
            collisions: [[0; 4]; 4],
            triggers: [false; 4],
            console_keys: 0,
            trigger_latch: [false; 4],
            pal: false,
            delayed: VecDeque::new(),
            hires: false,
            dma_step: None,
            last_pixel: 0,
            frame: new_frame(),
        }
    }

    /// GTIA has no reset line; this is the power-on state.
    pub fn reset(&mut self) {
        *self = Self {
            triggers: self.triggers,
            console_keys: self.console_keys,
            pal: self.pal,
            ..Self::new()
        };
    }

    /// Color register values of the picture, one byte per high resolution
    /// pixel. See [`palette`].
    pub fn frame(&self) -> &[u8] {
        &self.frame
    }

    /// Press or release a trigger
    pub fn set_trigger(&mut self, index: usize, pressed: bool) {
        self.triggers[index] = pressed;
        self.update_trigger_latches();
    }

    fn update_trigger_latches(&mut self) {
        for (latch, pressed) in self.trigger_latch.iter_mut().zip(self.triggers) {
            *latch = pressed || (*latch && self.gractl & GRACTL_LATCH_TRIGGERS != 0);
        }
    }

    /// Hold the console keys: bit 0 Start, 1 Select, 2 Option.
    pub fn set_console_keys(&mut self, keys: u8) {
        self.console_keys = keys & 0x07;
    }

    /// Use the PAL version of the chip.
    pub fn set_pal(&mut self, pal: bool) {
        self.pal = pal;
    }

    /// The four output lines written through CONSOL
    pub fn console_output(&self) -> u8 {
        self.consol
    }

    /// COLPM0-3, COLPF0-3 and COLBK
    pub fn colors(&self) -> &[u8; 9] {
        &self.colors
    }

    pub fn priority(&self) -> u8 {
        self.prior
    }

    /// Horizontal positions of players 0-3 and missiles 0-3
    pub fn positions(&self) -> [u8; 8] {
        self.objects.map(|o| o.hpos)
    }

    /// Read a register. Reads have no side effects.
    pub fn read(&self, addr: u16) -> u8 {
        let reg = (addr & 0x1F) as usize;
        match reg {
            0x00..=0x0F => self.collisions[reg >> 2][reg & 3],
            0x10..=0x13 => !self.trigger_latch[reg & 3] as u8,
            0x14 if self.pal => 0x01,
            // A line that is driven low reads as 0
            0x1F => !(self.consol | self.console_keys) & 0x0F,
            _ => 0x0F,
        }
    }

    /// Write a register. Most writes become visible after some color clocks.
    pub fn write(&mut self, addr: u16, val: u8) {
        let reg = (addr & 0x1F) as u8;
        // Counted from the first color clock drawn after the write
        let mut delay = |delay: u8, mask: u8| {
            self.delayed.push_back(DelayedWrite {
                delay,
                reg,
                val,
                mask,
            })
        };
        match reg {
            0x00..=0x07 => delay(6, 0xFF),
            0x08..=0x0C => delay(4, 0xFF),
            0x0D..=0x11 => delay(4, 0xFF),
            0x12..=0x1A => delay(2, 0xFF),
            0x1B => {
                delay(3, 0x3F);
                delay(5, 0xC0);
            }
            0x1C => self.vdelay = val,
            0x1D => {
                self.gractl = val;
                self.update_trigger_latches();
            }
            0x1E => self.collisions = [[0; 4]; 4],
            _ => self.consol = val & 0x0F,
        }
    }

    fn apply_write(&mut self, w: DelayedWrite) {
        let reg = w.reg as usize;
        match reg {
            0x00..=0x07 => self.objects[reg].hpos = w.val,
            0x08..=0x0B => self.objects[reg - 8].size = w.val & 3,
            0x0C => {
                self.sizem = w.val;
                for i in 0..4 {
                    self.objects[4 + i].size = w.val >> (2 * i) & 3;
                }
            }
            0x0D..=0x10 => self.objects[reg - 0x0D].graphics = w.val,
            0x11 => self.set_missile_graphics(w.val, 0),
            0x12..=0x1A => self.colors[reg - 0x12] = w.val & 0xFE,
            _ => self.prior = (self.prior & !w.mask) | (w.val & w.mask),
        }
    }

    /// Load GRAFM, keeping the missiles set in `keep`.
    fn set_missile_graphics(&mut self, val: u8, keep: u8) {
        for i in 0..4 {
            if keep & 1 << i == 0 {
                self.objects[4 + i].graphics = val >> (2 * i) << 6;
            }
        }
    }

    /// Pick up player/missile data from the bus. GTIA takes the first halted
    /// cycle in horizontal blank as the missile fetch; the players follow two
    /// to five cycles later, whatever is on the bus.
    #[inline]
    fn graphics_dma(&mut self, input: &CycleInput) {
        if input.cycle > 22 || input.vblank {
            self.dma_step = None;
            return;
        }
        // VDELAY ignores the data of even lines
        let masked = if input.line & 1 == 0 { self.vdelay } else { 0 };
        match self.dma_step {
            None if input.halted => {
                self.dma_step = Some(0);
                if self.gractl & GRACTL_MISSILES != 0 {
                    self.set_missile_graphics(input.data, masked & 0x0F);
                }
            }
            None => {}
            Some(step) => {
                let step = step + 1;
                self.dma_step = Some(step.min(6));
                if (2..=5).contains(&step) && self.gractl & GRACTL_PLAYERS != 0 {
                    let player = step as usize - 2;
                    if masked & 0x10 << player == 0 {
                        self.objects[player].graphics = input.data;
                    }
                }
            }
        }
    }

    /// Run one machine cycle (two color clocks).
    pub fn tick(&mut self, input: &CycleInput) {
        self.graphics_dma(input);
        let pixel = (input.codes[0] & 3) << 2 | (input.codes[1] & 3);
        // The background code mutes the playfield colors of mode 10
        let pixel10 = if input.codes[1] & AN_PLAYFIELD == 0 && pixel & 4 != 0 && !input.hires {
            8
        } else {
            pixel
        };
        for i in 0..2 {
            self.apply_delayed_writes();
            let x = input.color_clock + i as i16;
            let mut objects = 0u8;
            let position = if x < 0 { x + 228 } else { x } as u8;
            for (n, object) in self.objects.iter_mut().enumerate() {
                objects |= (object.clock(position) as u8) << n;
            }

            let active = (ACTIVE_FIRST..=ACTIVE_LAST).contains(&x)
                && (!input.vblank || input.codes[i] != AN_BACKGROUND);
            if x <= ACTIVE_FIRST || !active {
                self.hires = input.hires;
            }
            if self.prior & 0xC0 != 0 {
                self.hires = false;
            }
            if active {
                let special = match self.prior >> 6 {
                    0 => 0,
                    2 if i == 0 => self.last_pixel,
                    2 => pixel10,
                    _ => pixel,
                };
                self.draw(x, input.line, input.codes[i], special, objects);
            } else {
                self.blank(x, input.line);
            }
        }
        self.last_pixel = pixel10;
    }

    #[inline]
    fn apply_delayed_writes(&mut self) {
        if self.delayed.is_empty() {
            return;
        }
        for w in self.delayed.iter_mut() {
            w.delay -= 1;
        }
        while let Some(i) = self.delayed.iter().position(|w| w.delay == 0) {
            if let Some(w) = self.delayed.remove(i) {
                self.apply_write(w);
            }
        }
    }

    #[inline]
    fn frame_index(x: i16, line: u16) -> Option<usize> {
        let column = usize::try_from(x - FRAME_LEFT).ok()? * 2;
        let row = (line as usize).checked_sub(8)?;
        (column < FRAME_WIDTH && row < FRAME_HEIGHT).then_some(row * FRAME_WIDTH + column)
    }

    #[inline]
    fn blank(&mut self, x: i16, line: u16) {
        if let Some(at) = Self::frame_index(x, line) {
            self.frame[at..at + 2].fill(0);
        }
    }

    /// Draw one color clock.
    #[inline]
    fn draw(&mut self, x: i16, line: u16, code: u8, pixel: u8, objects: u8) {
        let mode = self.prior >> 6;
        // Playfield layers seen by the priority and collision logic
        let mut players = objects;
        let (mut playfield, collision) = match mode {
            0 if code & AN_PLAYFIELD == 0 => (0, 0),
            0 if self.hires => (PF2, if code & 3 != 0 { PF2 } else { 0 }),
            0 => (1 << (code & 3), 1 << (code & 3)),
            2 if pixel & 4 != 0 => (1 << (pixel & 3), 1 << (pixel & 3)),
            2 if pixel & 8 == 0 => {
                players |= 1 << pixel;
                (0, 0)
            }
            _ => (0, 0),
        };
        if objects != 0 {
            self.collide(objects, collision);
        }

        let missiles = players >> 4;
        let mut p = players & 0x0F;
        if self.prior & PRIOR_FIFTH_PLAYER != 0 {
            if missiles != 0 {
                playfield |= PF3;
            }
        } else {
            p |= missiles;
        }

        let mut color = self.resolve(p, playfield);
        if p == 0 {
            // The special modes put their data on top of the background, or of
            // the fifth player
            match mode {
                1 => color |= pixel,
                3 if pixel == 0 => color &= 0xF0,
                3 => color |= pixel << 4,
                _ => {}
            }
        }
        let mut colors = [color; 2];
        if self.hires && code & AN_PLAYFIELD != 0 {
            let luminance = self.colors[5] & 0x0F;
            for (i, c) in colors.iter_mut().enumerate() {
                if code & 2 >> i != 0 {
                    *c = *c & 0xF0 | luminance;
                }
            }
        }
        if let Some(at) = Self::frame_index(x, line) {
            self.frame[at..at + 2].copy_from_slice(&colors);
        }
    }

    fn collide(&mut self, objects: u8, playfield: u8) {
        let [missile_pf, player_pf, missile_pl, player_pl] = &mut self.collisions;
        let players = objects & 0x0F;
        for i in 0..4 {
            if objects & 0x10 << i != 0 {
                missile_pf[i] |= playfield;
                missile_pl[i] |= players;
            }
            if objects & 1 << i != 0 {
                player_pf[i] |= playfield;
                player_pl[i] |= players & !(1 << i);
            }
        }
    }

    /// Priority logic: the color of a set of players and playfields.
    #[inline]
    fn resolve(&self, p: u8, pf: u8) -> u8 {
        let c = &self.colors;
        if p == 0 {
            return match pf {
                0 => c[8],
                PF0 => c[4],
                PF1 => c[5],
                PF2 => c[6],
                _ => c[7], // PF3 hides the other playfields
            };
        }
        let on = |bits: u8| bits != 0;
        let pri = self.prior;
        let (pri0, pri1, pri2, pri3) = (on(pri & 1), on(pri & 2), on(pri & 4), on(pri & 8));
        let multi = on(pri & PRIOR_MULTICOLOR);
        let (p0, p1, p2, p3) = (on(p & 1), on(p & 2), on(p & 4), on(p & 8));
        let (p01, p23) = (p0 || p1, p2 || p3);
        let (pf01, pf23) = (on(pf & (PF0 | PF1)), on(pf & (PF2 | PF3)));

        let hide01 = (pf01 && (pri2 || pri3)) || (pri2 && pf23);
        let hide23 = p01 || (pf23 && (pri1 || pri2)) || (pf01 && !pri0);
        let sf3 = on(pf & PF3) && !(p23 && (pri0 || pri3)) && !(p01 && !pri2);
        let show01 = !(p23 && pri0) && !(p01 && (pri0 || pri1)) && !sf3;

        let mut color = 0;
        let mut add = |visible: bool, index: usize| {
            if visible {
                color |= c[index];
            }
        };
        add(p0 && !hide01, 0);
        add(p1 && !hide01 && (!p0 || multi), 1);
        add(p2 && !hide23, 2);
        add(p3 && !hide23 && (!p2 || multi), 3);
        add(on(pf & PF0) && show01, 4);
        add(on(pf & PF1) && show01, 5);
        add(
            on(pf & PF2) && !(p23 && (pri0 || pri3)) && !(p01 && !pri2) && !sf3,
            6,
        );
        add(sf3, 7);
        color
    }
}

/// RGB values (0xFFRRGGBB) of the 256 NTSC colors: hue in the high nibble,
/// luminance in the low.
///
/// GTIA makes its hues by delaying the color subcarrier in equal steps from
/// the color burst. The colors are decoded from that signal, with the step
/// adjusted (as with the console's trimmer) so hue 15 is close to hue 1. TV
/// sets show the burst phase itself, hue 1, as gold.
pub fn palette() -> Vec<u32> {
    const HUE_STEP: f32 = 25.7;
    palette_of(|hue| (hue - 1) as f32 * HUE_STEP)
}

/// The same for the PAL version of the chip.
///
/// It has no trimmer: the hues are the 16 phases that delays of half a cycle of the
/// chip's clock give, 22.5 degrees apart, without the two between hue 6 and 7 and
/// between hue 10 and 11. Hue 15 is the same as hue 1.
pub fn pal_palette() -> Vec<u32> {
    const PHASE_STEP: f32 = 360.0 / 16.0;
    palette_of(|hue| {
        let skipped = (hue >= 7) as u32 + (hue >= 11) as u32;
        (hue - 1 + skipped) as f32 * PHASE_STEP
    })
}

/// `delay` gives the phase of a hue after hue 1, in degrees.
fn palette_of(delay: impl Fn(u32) -> f32) -> Vec<u32> {
    const HUE_1_PHASE: f32 = 165.0;
    const SATURATION: f32 = 0.17;
    const GAMMA: f32 = 0.9;
    (0..256u32)
        .map(|color| {
            let hue = color >> 4;
            let y = (color & 15) as f32 / 15.0;
            let (u, v) = if hue == 0 {
                (0.0, 0.0)
            } else {
                let angle = (HUE_1_PHASE - delay(hue)).to_radians();
                (SATURATION * angle.cos(), SATURATION * angle.sin())
            };
            let level = |v: f32| (v.clamp(0.0, 1.0).powf(GAMMA) * 255.0).round() as u32;
            let r = level(y + 1.140 * v);
            let g = level(y - 0.395 * u - 0.581 * v);
            let b = level(y + 2.032 * u);
            0xFF00_0000 | r << 16 | g << 8 | b
        })
        .collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const LINE: u16 = 101;

    /// Draw a scan line with constant playfield codes.
    fn draw_line(g: &mut Gtia, code: u8, hires: bool) -> Vec<u8> {
        for cycle in 0..114u8 {
            let color_clock = cycle as i16 * 2;
            let on = (0x30..0xD0).contains(&color_clock);
            g.tick(&CycleInput {
                codes: [if on { code } else { 0 }; 2],
                color_clock,
                line: LINE,
                cycle,
                vblank: false,
                hires,
                halted: false,
                data: 0xFF,
            });
        }
        let row = (LINE as usize - 8) * FRAME_WIDTH;
        g.frame[row..row + FRAME_WIDTH].to_vec()
    }

    fn at(line: &[u8], x: usize) -> [u8; 2] {
        let i = (x - 0x2C) * 2;
        [line[i], line[i + 1]]
    }

    fn write_all(g: &mut Gtia, writes: &[(u16, u8)]) {
        for &(reg, val) in writes {
            g.write(reg, val);
        }
        draw_line(g, 0, false);
    }

    fn colored() -> Gtia {
        let mut g = Gtia::new();
        for i in 0..9 {
            g.write(0x12 + i, 0x12 + 0x10 * i as u8);
        }
        draw_line(&mut g, 0, false);
        g
    }

    #[test]
    fn playfield_colors() {
        let mut g = colored();
        for (code, color) in [(0, 0x92), (4, 0x52), (5, 0x62), (6, 0x72), (7, 0x82)] {
            assert_eq!(at(&draw_line(&mut g, code, false), 0x80), [color; 2]);
        }
        assert_eq!(at(&draw_line(&mut g, 7, false), 0x2F), [0x92; 2]);
    }

    #[test]
    fn hires_uses_pf2_hue_and_pf1_luminance() {
        let mut g = colored();
        write_all(&mut g, &[(0x17, 0x6E)]);
        assert_eq!(at(&draw_line(&mut g, 5, true), 0x80), [0x72, 0x7E]);
        assert_eq!(at(&draw_line(&mut g, 6, true), 0x80), [0x7E, 0x72]);
    }

    #[test]
    fn special_modes() {
        let mut g = colored();
        write_all(&mut g, &[(0x1B, 0x40), (0x1A, 0x30)]);
        // Two pixel pairs %01 make %0101
        assert_eq!(at(&draw_line(&mut g, 5, true), 0x80), [0x35; 2]);
        write_all(&mut g, &[(0x1B, 0xC0), (0x1A, 0x04)]);
        assert_eq!(at(&draw_line(&mut g, 5, true), 0x80), [0x54; 2]);
        write_all(&mut g, &[(0x1B, 0x80), (0x1A, 0x04)]);
        assert_eq!(at(&draw_line(&mut g, 5, true), 0x80), [0x62; 2]);
        assert_eq!(at(&draw_line(&mut g, 6, true), 0x80), [0x04; 2]);
        // Pixel value 0 and the border are player 0
        assert_eq!(at(&draw_line(&mut g, 4, true), 0x80), [0x12; 2]);
    }

    #[test]
    fn player_position_and_size() {
        let mut g = colored();
        for (size, width) in [(0, 1), (1, 2), (2, 1), (3, 4)] {
            write_all(&mut g, &[(0x00, 0x60), (0x08, size), (0x0D, 0xA1)]);
            let line = draw_line(&mut g, 0, false);
            let expected: Vec<bool> = (0..8 * width)
                .map(|i| 0xA1u8 & 0x80 >> (i / width) != 0)
                .collect();
            let drawn: Vec<bool> = (0..8 * width)
                .map(|i| at(&line, 0x60 + i)[0] == 0x12)
                .collect();
            assert_eq!(drawn, expected, "size {size}");
            assert_eq!(at(&line, 0x5F), [0x92; 2]);
            assert_eq!(at(&line, 0x60 + 8 * width), [0x92; 2]);
        }
    }

    #[test]
    fn missiles_share_player_colors_or_form_a_fifth_player() {
        let mut g = colored();
        write_all(&mut g, &[(0x05, 0x60), (0x11, 0x08)]);
        let line = draw_line(&mut g, 0, false);
        assert_eq!(at(&line, 0x60), [0x22; 2]);
        assert_eq!(at(&line, 0x61), [0x92; 2]);
        write_all(&mut g, &[(0x1B, 0x10)]);
        assert_eq!(at(&draw_line(&mut g, 0, false), 0x60), [0x82; 2]);
    }

    #[test]
    fn priority_orders() {
        // Player 0, player 2 and one playfield at the same place
        let expected = [
            // PRIOR, PF0 with P0, PF2 with P0, PF0 with P2, PF2 with P2
            (1, 0x12, 0x12, 0x32, 0x32),
            (2, 0x12, 0x12, 0x52, 0x72),
            (4, 0x52, 0x72, 0x52, 0x72),
            (8, 0x52, 0x12, 0x52, 0x32),
            (0, 0x12 | 0x52, 0x12, 0x52, 0x32 | 0x72),
        ];
        for (prior, pf0p0, pf2p0, pf0p2, pf2p2) in expected {
            let mut g = colored();
            write_all(&mut g, &[(0x1B, prior)]);
            assert_eq!(g.resolve(1, PF0), pf0p0, "PRIOR {prior} PF0/P0");
            assert_eq!(g.resolve(1, PF2), pf2p0, "PRIOR {prior} PF2/P0");
            assert_eq!(g.resolve(4, PF0), pf0p2, "PRIOR {prior} PF0/P2");
            assert_eq!(g.resolve(4, PF2), pf2p2, "PRIOR {prior} PF2/P2");
            assert_eq!(g.resolve(3, 0), 0x12);
        }
        let mut g = colored();
        write_all(&mut g, &[(0x1B, 0x21)]);
        assert_eq!(g.resolve(3, 0), 0x12 | 0x22);
    }

    #[test]
    fn collisions_accumulate_until_cleared() {
        let mut g = colored();
        write_all(
            &mut g,
            &[
                (0x00, 0x60),
                (0x02, 0x64),
                (0x04, 0x60),
                (0x0D, 0xFF),
                (0x0F, 0xFF),
                (0x11, 0x03),
                (0x1E, 0),
            ],
        );
        g.write(0x1E, 0);
        draw_line(&mut g, 6, false);
        assert_eq!(g.read(0x00), 0x04); // M0PF
        assert_eq!(g.read(0x04), 0x04); // P0PF
        assert_eq!(g.read(0x05), 0x00); // P1PF
        assert_eq!(g.read(0x08), 0x01); // M0PL
        assert_eq!(g.read(0x0C), 0x04); // P0PL
        assert_eq!(g.read(0x0E), 0x01); // P2PL
        g.write(0x1E, 0);
        assert!((0..16).all(|r| g.read(r) == 0));
    }

    #[test]
    fn trigger_latch() {
        let mut g = Gtia::new();
        g.write(0x1D, 4);
        assert_eq!(g.read(0x11), 1);
        g.set_trigger(1, true);
        g.set_trigger(1, false);
        assert_eq!(g.read(0x11), 0);
        g.write(0x1D, 0);
        assert_eq!(g.read(0x11), 1);
    }

    #[test]
    fn vertical_delay_masks_even_lines() {
        let mut g = Gtia::new();
        g.write(0x1D, 3);
        g.write(0x1C, 0x10);
        let mut dma = |line: u16, data: u8| {
            for cycle in 0..30 {
                g.tick(&CycleInput {
                    codes: [0; 2],
                    color_clock: cycle as i16 * 2,
                    line,
                    cycle,
                    vblank: false,
                    hires: false,
                    halted: cycle == 0,
                    data,
                });
            }
            (g.objects[0].graphics, g.objects[1].graphics)
        };
        assert_eq!(dma(100, 0x11), (0x00, 0x11));
        assert_eq!(dma(101, 0x22), (0x22, 0x22));
        assert_eq!(dma(102, 0x33), (0x22, 0x33));
    }

    #[test]
    fn pal_hues() {
        let pal = pal_palette();
        assert_eq!(pal[0x18], pal[0xF8], "the last hue is the first one");
        assert_eq!(pal[..0x20], palette()[..0x20], "gray and hue 1");
        // Opposite colors are 180 degrees apart: hue 1 and 8, hue 2 and 9
        let channels = |c: u32| [16, 8, 0].map(|shift| (c >> shift & 255) as i32);
        for hue in [1, 2] {
            let [a, b] = [hue, hue + 7].map(|hue| channels(pal[hue * 16 + 8]));
            let gray = channels(pal[8]);
            for i in 0..3 {
                assert!((a[i] + b[i] - 2 * gray[i]).abs() < 8, "{a:?} {b:?}");
            }
        }
    }

    #[test]
    fn palette_is_ordered_by_luminance() {
        for p in [palette(), pal_palette()] {
            check_luminance(p);
        }
    }

    fn check_luminance(p: Vec<u32>) {
        assert_eq!(p[0x00], 0xFF00_0000);
        assert_eq!(p[0x0F], 0xFFFF_FFFF);
        let sum = |c: u32| (c >> 16 & 255) + (c >> 8 & 255) + (c & 255);
        for hue in 0..16 {
            for l in 0..15 {
                assert!(sum(p[hue * 16 + l + 1]) > sum(p[hue * 16 + l]));
            }
        }
    }
}

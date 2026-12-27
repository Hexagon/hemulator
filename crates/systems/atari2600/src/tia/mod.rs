//! Television Interface Adapter (TIA): video, sound and input ports.
//!
//! The chip is modelled one color clock at a time and knows nothing about the
//! console around it: call [`Tia::tick`] for every color clock, take the
//! finished line from [`Tia::line`] when it returns `true`, and access the
//! registers with [`Tia::read`] and [`Tia::write`].
//!
//! # A scanline
//!
//! A line has 228 color clocks. The first 68 are the horizontal blank, or the
//! first 76 when HMOVE was strobed. The movable objects ([`objects`]) get one
//! clock per visible pixel; an object's position is nothing but the state its
//! counter happens to be in when the visible part begins.
//!
//! # HMOVE
//!
//! HMOVE starts a counter that steps through 16 values, one every four color
//! clocks. On each step, every object whose motion register has not matched
//! the counter yet gets one more clock. In the horizontal blank that moves
//! the object left. In the visible part the extra clock falls together with
//! the regular one, which only makes that one arrive early. An object whose
//! register is rewritten so that the match never happens keeps getting clocks
//! forever.
//!
//! # References
//!
//! - Andrew Towers, "Atari 2600 TIA Hardware Notes"
//!   (<https://www.atarihq.com/danb/files/TIA_HW_Notes.txt>)
//! - Steve Wright, "Stella Programmer's Guide"
//!   (<https://alienbill.com/2600/101/docs/stella.html>)
//! - <https://problemkaputt.de/2k6specs.htm>

pub mod input;
pub mod objects;
mod palette;

use emu_core::apu::tia::Audio;
use emu_core::serde_state::big_array;
use input::InputPorts;
use objects::{Ball, Missile, Player};
use serde::{Deserialize, Serialize};

pub use palette::palette;

use crate::television::Standard;

/// Visible pixels per line
pub const LINE_WIDTH: usize = 160;
/// Color clocks per line
pub const LINE_CLOCKS: u8 = 228;

/// Horizontal blank, normally and after HMOVE
pub const HBLANK: u8 = 68;
const LATE_HBLANK: u8 = 76;
/// The length of the horizontal blank is decided here
const HBLANK_DECISION: u8 = 64;

/// Color of blanked pixels: black
pub const BLACK: u8 = 0;

/// Register numbers of the write registers
pub mod reg {
    pub const VSYNC: u8 = 0x00;
    pub const VBLANK: u8 = 0x01;
    pub const WSYNC: u8 = 0x02;
    pub const RSYNC: u8 = 0x03;
    pub const NUSIZ0: u8 = 0x04;
    pub const NUSIZ1: u8 = 0x05;
    pub const COLUP0: u8 = 0x06;
    pub const COLUP1: u8 = 0x07;
    pub const COLUPF: u8 = 0x08;
    pub const COLUBK: u8 = 0x09;
    pub const CTRLPF: u8 = 0x0A;
    pub const REFP0: u8 = 0x0B;
    pub const REFP1: u8 = 0x0C;
    pub const PF0: u8 = 0x0D;
    pub const PF1: u8 = 0x0E;
    pub const PF2: u8 = 0x0F;
    pub const RESP0: u8 = 0x10;
    pub const RESP1: u8 = 0x11;
    pub const RESM0: u8 = 0x12;
    pub const RESM1: u8 = 0x13;
    pub const RESBL: u8 = 0x14;
    pub const AUDC0: u8 = 0x15;
    pub const AUDC1: u8 = 0x16;
    pub const AUDF0: u8 = 0x17;
    pub const AUDF1: u8 = 0x18;
    pub const AUDV0: u8 = 0x19;
    pub const AUDV1: u8 = 0x1A;
    pub const GRP0: u8 = 0x1B;
    pub const GRP1: u8 = 0x1C;
    pub const ENAM0: u8 = 0x1D;
    pub const ENAM1: u8 = 0x1E;
    pub const ENABL: u8 = 0x1F;
    pub const HMP0: u8 = 0x20;
    pub const HMBL: u8 = 0x24;
    pub const VDELP0: u8 = 0x25;
    pub const VDELP1: u8 = 0x26;
    pub const VDELBL: u8 = 0x27;
    pub const RESMP0: u8 = 0x28;
    pub const RESMP1: u8 = 0x29;
    pub const HMOVE: u8 = 0x2A;
    pub const HMCLR: u8 = 0x2B;
    pub const CXCLR: u8 = 0x2C;
}

/// CTRLPF bits
const CTRL_REFLECT: u8 = 0x01;
const CTRL_SCORE: u8 = 0x02;
const CTRL_PRIORITY: u8 = 0x04;

/// Objects that overlap in a pixel
const P0: u8 = 0x01;
const P1: u8 = 0x02;
const M0: u8 = 0x04;
const M1: u8 = 0x08;
const BL: u8 = 0x10;
const PF: u8 = 0x20;

/// The object pairs of the collision registers, bits 7 and 6 of each
const COLLISION_PAIRS: [[u8; 2]; 8] = [
    [M0 | P1, M0 | P0],
    [M1 | P0, M1 | P1],
    [P0 | PF, P0 | BL],
    [P1 | PF, P1 | BL],
    [M0 | PF, M0 | BL],
    [M1 | PF, M1 | BL],
    [BL | PF, 0xFF],
    [P0 | P1, M0 | M1],
];

/// Collision latches (bit 2n = D7, 2n+1 = D6 of register n) that a
/// combination of objects sets
const COLLISIONS: [u16; 64] = {
    let mut table = [0; 64];
    let mut objects = 0;
    while objects < 64 {
        let mut i = 0;
        while i < 16 {
            let pair = COLLISION_PAIRS[i / 2][i % 2];
            if objects as u8 & pair == pair {
                table[objects] |= 1 << i;
            }
            i += 1;
        }
        objects += 1;
    }
    table
};

/// Horizontal motion
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
struct Motion {
    /// Motion registers as the number of extra clocks (0-15), in the order
    /// P0, P1, M0, M1, BL, and their values at the previous step
    clocks: [u8; 5],
    sampled: [u8; 5],
    /// Objects that still get extra clocks
    moving: [bool; 5],
    /// Step counter; it rests at 0
    step: u8,
    running: bool,
    /// Color clocks until a strobed HMOVE starts, 0 = none
    start: u8,
}

/// Color clocks from the HMOVE strobe to the earliest step, and to the
/// extension of the horizontal blank
const HMOVE_START: u8 = 8;
const HMOVE_BLANK: u8 = 3;
/// Phase within four color clocks at which the steps occur
const MOTION_PHASE: u8 = 2;

impl Motion {
    /// One step: returns the objects that get an extra clock.
    fn step(&mut self) -> [bool; 5] {
        for i in 0..5 {
            if self.sampled[i] == self.step {
                self.moving[i] = false;
            }
        }
        self.sampled = self.clocks;
        if self.running {
            self.step = (self.step + 1) & 15;
            self.running = self.step != 0;
        }
        self.moving
    }
}

/// A register write that has not reached the chip's logic yet
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct PendingWrite {
    /// Color clocks left; 0 = no write
    delay: u8,
    register: u8,
    val: u8,
}

/// TIA chip
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Tia {
    /// Color clock within the line
    clock: u8,
    hblank: bool,
    /// HMOVE was strobed in this line, and it extends the horizontal blank
    late_hblank: bool,
    extended_hblank: bool,
    late_hblank_delay: u8,

    vsync: bool,
    vblank: bool,
    vblank_register: u8,

    /// Colors of player 0, player 1, playfield and background
    colors: [u8; 4],
    ctrlpf: u8,
    /// Playfield registers in display order, leftmost bit in bit 19
    playfield: u32,
    playfield_registers: [u8; 3],
    playfield_bit: bool,
    reflected: bool,

    pub players: [Player; 2],
    pub missiles: [Missile; 2],
    pub ball: Ball,
    motion: Motion,

    collisions: u16,

    pub audio: Audio,
    pub input: InputPorts,

    pending: [PendingWrite; 4],

    #[serde(with = "big_array")]
    line: [u8; LINE_WIDTH],
}

impl Tia {
    pub fn new(standard: Standard) -> Self {
        Self {
            clock: 0,
            hblank: true,
            late_hblank: false,
            extended_hblank: false,
            late_hblank_delay: 0,
            vsync: false,
            vblank: false,
            vblank_register: 0,
            colors: [0; 4],
            ctrlpf: 0,
            playfield: 0,
            playfield_registers: [0; 3],
            playfield_bit: false,
            reflected: false,
            players: Default::default(),
            missiles: Default::default(),
            ball: Default::default(),
            motion: Default::default(),
            collisions: 0,
            audio: Audio::new(standard.color_clock()),
            input: InputPorts::new(),
            pending: Default::default(),
            line: [BLACK; LINE_WIDTH],
        }
    }

    /// Color clock within the line (0-227)
    pub fn clock(&self) -> u8 {
        self.clock
    }

    pub fn vsync(&self) -> bool {
        self.vsync
    }

    pub fn vblank(&self) -> bool {
        self.vblank
    }

    /// Pixels of the current line as color register values
    pub fn line(&self) -> &[u8; LINE_WIDTH] {
        &self.line
    }

    /// Run one color clock. Returns `true` at the end of a line.
    #[inline]
    pub fn tick(&mut self) -> bool {
        self.run_pending_writes();

        if self.late_hblank_delay != 0 {
            self.late_hblank_delay -= 1;
            if self.late_hblank_delay == 0 {
                self.late_hblank = true;
            }
        }
        if self.motion.start != 0 {
            self.motion.start -= 1;
            if self.motion.start == 0 {
                self.motion.running = true;
                self.motion.step = 0;
                self.motion.moving = [true; 5];
            }
        }
        match self.clock {
            HBLANK_DECISION => self.extended_hblank = self.late_hblank,
            HBLANK if !self.extended_hblank => self.hblank = false,
            LATE_HBLANK => self.hblank = false,
            _ => {}
        }

        let mut early = [false; 5];
        if self.clock & 3 == MOTION_PHASE
            && (self.motion.running || self.motion.moving != [false; 5])
        {
            early = self.motion.step();
            self.clock_objects(early);
        } else if self.clock & 3 == MOTION_PHASE {
            self.motion.sampled = self.motion.clocks;
        }

        if self.clock >= HBLANK {
            self.draw_pixel(self.clock - HBLANK);
        }
        if !self.hblank {
            self.clock_objects(early.map(|e| !e));
        }
        self.end_color_clock();

        self.audio.tick(self.clock);
        self.clock += 1;
        if self.clock >= LINE_CLOCKS {
            self.clock = 0;
            self.hblank = true;
            self.late_hblank = false;
            return true;
        }
        false
    }

    #[inline]
    fn clock_objects(&mut self, clocked: [bool; 5]) {
        if clocked[0] {
            self.players[0].clock();
        }
        if clocked[1] {
            self.players[1].clock();
        }
        if clocked[2] {
            self.missiles[0].clock();
        }
        if clocked[3] {
            self.missiles[1].clock();
        }
        if clocked[4] {
            self.ball.clock();
        }
    }

    #[inline]
    fn end_color_clock(&mut self) {
        for i in 0..2 {
            self.missiles[i].follow(&self.players[i]);
            self.missiles[i].end_color_clock();
            self.players[i].end_color_clock();
        }
        self.ball.end_color_clock();
    }

    #[inline]
    fn draw_pixel(&mut self, x: u8) {
        if x & 3 == 0 {
            if x == 80 {
                self.reflected = self.ctrlpf & CTRL_REFLECT != 0;
            }
            let bit = match x / 4 {
                n @ 0..=19 => 19 - n,
                n if self.reflected => n - 20,
                n => 39 - n,
            };
            self.playfield_bit = self.playfield >> bit & 1 != 0;
        }
        let objects = (self.players[0].output() as u8 * P0)
            | (self.players[1].output() as u8 * P1)
            | (self.missiles[0].output() as u8 * M0)
            | (self.missiles[1].output() as u8 * M1)
            | (self.ball.output() as u8 * BL)
            | (self.playfield_bit as u8 * PF);
        self.line[x as usize] = if self.hblank || self.vblank {
            BLACK
        } else {
            self.colors[self.color_source(objects, x)]
        };
        if !self.vblank {
            self.collisions |= COLLISIONS[objects as usize];
        }
    }

    /// Color register shown for a combination of objects
    #[inline]
    fn color_source(&self, mut objects: u8, x: u8) -> usize {
        const PLAYFIELD: usize = 2;
        const BACKGROUND: usize = 3;
        if self.ctrlpf & CTRL_PRIORITY != 0 {
            if objects & (PF | BL) != 0 {
                return PLAYFIELD;
            }
        } else if self.ctrlpf & CTRL_SCORE != 0 && objects & PF != 0 {
            // The playfield becomes a part of player 0 or 1, priority included
            objects |= if x < 80 { P0 } else { P1 };
        }
        if objects & (P0 | M0) != 0 {
            0
        } else if objects & (P1 | M1) != 0 {
            1
        } else if objects & (BL | PF) != 0 {
            PLAYFIELD
        } else {
            BACKGROUND
        }
    }

    #[inline]
    fn run_pending_writes(&mut self) {
        for i in 0..self.pending.len() {
            if self.pending[i].delay == 0 {
                continue;
            }
            self.pending[i].delay -= 1;
            if self.pending[i].delay == 0 {
                match self.pending[i] {
                    PendingWrite { register, .. } if register & 0x3E == reg::NUSIZ0 => {
                        self.players[(register - reg::NUSIZ0) as usize].change_size()
                    }
                    PendingWrite { register, val, .. } => self.apply_write(register, val),
                }
            }
        }
    }

    /// Whether the capacitors of the paddles are discharged, as VBLANK was written last.
    /// The register itself follows two color clocks later.
    pub fn dumps_paddles(&self) -> bool {
        let mut pending = self.pending.iter();
        let write = pending.find(|w| w.delay != 0 && w.register == reg::VBLANK);
        write.map_or(self.input.dumped(), |write| write.val & 0x80 != 0)
    }

    /// Write a register (0x00-0x3F). WSYNC is up to the CPU's bus.
    pub fn write(&mut self, register: u8, val: u8) {
        use reg::*;
        let delay = match register {
            VBLANK | REFP0 | REFP1 | GRP0 | GRP1 | ENAM0 | ENAM1 | ENABL => 2,
            PF0 | PF1 | PF2 => 3,
            // The size of a player; the rest changes at once
            NUSIZ0 | NUSIZ1 => {
                self.apply_write(register, val);
                2
            }
            _ => 0,
        };
        if delay == 0 {
            self.apply_write(register, val);
            return;
        }
        // Writes are at least three color clocks apart
        if let Some(slot) = self.pending.iter_mut().find(|w| w.delay == 0) {
            *slot = PendingWrite {
                delay,
                register,
                val,
            };
        }
    }

    fn apply_write(&mut self, register: u8, val: u8) {
        use reg::*;
        let bit = |n: u8| val >> n & 1 != 0;
        match register {
            VSYNC => self.vsync = bit(1),
            VBLANK => {
                self.vblank_register = val;
                self.vblank = bit(1);
                self.input.write_vblank(val);
            }
            RSYNC => self.clock = LINE_CLOCKS - 3,
            NUSIZ0 | NUSIZ1 => {
                let i = (register - NUSIZ0) as usize;
                self.players[i].nusiz = val & 0x37;
                self.missiles[i].nusiz = val & 0x37;
            }
            COLUP0..=COLUBK => self.colors[(register - COLUP0) as usize] = val & 0xFE,
            CTRLPF => {
                self.ctrlpf = val;
                self.ball.size = val >> 4 & 3;
            }
            REFP0 | REFP1 => self.players[(register - REFP0) as usize].reflect = bit(3),
            PF0..=PF2 => {
                self.playfield_registers[(register - PF0) as usize] = val;
                let [pf0, pf1, pf2] = self.playfield_registers;
                self.playfield = ((pf0 >> 4).reverse_bits() as u32 >> 4) << 16
                    | (pf1 as u32) << 8
                    | pf2.reverse_bits() as u32;
            }
            RESP0 | RESP1 => self.players[(register - RESP0) as usize].reset_position(),
            RESM0 | RESM1 => self.missiles[(register - RESM0) as usize].reset_position(),
            RESBL => self.ball.reset_position(),
            AUDC0 | AUDC1 => self.audio.write_control((register - AUDC0) as usize, val),
            AUDF0 | AUDF1 => self.audio.write_frequency((register - AUDF0) as usize, val),
            AUDV0 | AUDV1 => self.audio.write_volume((register - AUDV0) as usize, val),
            GRP0 => {
                self.players[0].graphics = val;
                self.players[1].old_graphics = self.players[1].graphics;
            }
            GRP1 => {
                self.players[1].graphics = val;
                self.players[0].old_graphics = self.players[0].graphics;
                self.ball.old_enabled = self.ball.enabled;
            }
            ENAM0 | ENAM1 => self.missiles[(register - ENAM0) as usize].enabled = bit(1),
            ENABL => self.ball.enabled = bit(1),
            // Bit 7 is stored inverted: the number of extra clocks
            HMP0..=HMBL => self.motion.clocks[(register - HMP0) as usize] = val >> 4 ^ 8,
            VDELP0 | VDELP1 => self.players[(register - VDELP0) as usize].delay = bit(0),
            VDELBL => self.ball.delay = bit(0),
            RESMP0 | RESMP1 => self.missiles[(register - RESMP0) as usize].locked = bit(1),
            HMOVE => {
                self.motion.start = HMOVE_START + 1;
                self.late_hblank_delay = HMOVE_BLANK + 1;
            }
            HMCLR => self.motion.clocks = [8; 5],
            CXCLR => self.collisions = 0,
            _ => {}
        }
    }

    /// Read a register (address bits 0-3). The bits the chip does not drive
    /// keep the value of `bus`.
    pub fn read(&self, register: u8, bus: u8) -> u8 {
        match register & 0x0F {
            n @ 0..=7 => {
                let latches = self.collisions >> (2 * n);
                let val = (latches as u8 & 1) << 7 | (latches as u8 & 2) << 5;
                if n == 6 {
                    val & 0x80 | bus & 0x7F
                } else {
                    val | bus & 0x3F
                }
            }
            n @ 8..=13 => (self.input.read(n as usize - 8) as u8) << 7 | bus & 0x7F,
            _ => bus,
        }
    }

    /// Register values and positions for debugging
    pub fn inspect(&self) -> TiaState {
        let into_line = self.clock.saturating_sub(HBLANK);
        TiaState {
            playfield: self.playfield_registers,
            ctrlpf: self.ctrlpf,
            colors: self.colors,
            player_x: [0, 1].map(|i| self.players[i].column(into_line)),
            missile_x: [0, 1].map(|i| self.missiles[i].column(into_line)),
            ball_x: self.ball.column(into_line),
            collisions: std::array::from_fn(|i| self.read(i as u8, 0)),
            vblank: self.vblank,
            vsync: self.vsync,
        }
    }
}

/// Snapshot for debuggers
#[derive(Debug, Clone)]
pub struct TiaState {
    pub playfield: [u8; 3],
    pub ctrlpf: u8,
    /// Player 0, player 1, playfield, background
    pub colors: [u8; 4],
    pub player_x: [u8; 2],
    pub missile_x: [u8; 2],
    pub ball_x: u8,
    pub collisions: [u8; 8],
    pub vblank: bool,
    pub vsync: bool,
}

#[cfg(test)]
mod tests;

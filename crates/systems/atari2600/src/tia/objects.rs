//! The five movable objects: two players, two missiles and the ball.
//!
//! Each object has a position counter of 40 counts, clocked by a two-phase
//! clock that divides the object's motion clock by four. The counter's
//! decodes start the drawing of a copy; the START signal is as long as one
//! count. A position reset restarts the two-phase clock and clears the
//! counter at its next count.

use serde::{Deserialize, Serialize};

/// Counts of the position counter per line
const COUNTS: u8 = 40;
/// Decodes for the copies selected by NUSIZ
const MAIN: u8 = 39;
const CLOSE: u8 = 3;
const MEDIUM: u8 = 7;
const FAR: u8 = 15;

/// Phase of the two-phase clock after a reset
const RESET_PHASE: u8 = 2;
/// Color clocks for which the reset holds the object's clock
const RESET_HOLD: u8 = 2;

/// Clocks until a change of a player's size takes effect
const SCAN_SIZE_DELAY: u8 = 2;

/// Which copies NUSIZ asks for besides the main one
fn copy_enabled(nusiz: u8, count: u8) -> bool {
    match count {
        MAIN => true,
        CLOSE => matches!(nusiz & 7, 1 | 3),
        MEDIUM => matches!(nusiz & 7, 2 | 3 | 6),
        FAR => matches!(nusiz & 7, 4 | 6),
        _ => false,
    }
}

/// Position counter with its two-phase clock
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Position {
    phase: u8,
    count: u8,
    /// The count starts a copy. Decided when it begins; the copy starts
    /// with the next count.
    decoded: bool,
    /// A reset waits for the next count
    resetting: bool,
    /// Color clocks left in which the reset blocks the clock
    hold: u8,
}

/// What a clock did to the counter
enum Step {
    /// Same count
    Phase,
    /// Next count; the value is the one that was decoded
    Count {
        decoded: bool,
        main: bool,
        reset: bool,
    },
}

impl Position {
    fn reset(&mut self) {
        self.phase = RESET_PHASE;
        self.resetting = true;
        self.hold = RESET_HOLD;
    }

    fn clock(&mut self, nusiz: u8) -> Step {
        if self.hold != 0 {
            return Step::Phase;
        }
        self.phase = (self.phase + 1) & 3;
        if self.phase != 0 {
            return Step::Phase;
        }
        let decoded = self.decoded;
        let main = self.count == MAIN;
        let reset = std::mem::take(&mut self.resetting);
        self.count = if reset || self.count + 1 >= COUNTS {
            0
        } else {
            self.count + 1
        };
        self.decoded = copy_enabled(nusiz, self.count);
        Step::Count {
            decoded,
            main,
            reset,
        }
    }

    /// Position in clocks since the start of the main copy's START signal
    fn clocks(&self) -> u8 {
        self.count * 4 + self.phase
    }

    fn set_clocks(&mut self, clocks: u8) {
        let clocks = clocks % (COUNTS * 4);
        self.count = clocks / 4;
        self.phase = clocks % 4;
        self.decoded = self.count == MAIN;
        self.resetting = false;
        self.hold = 0;
    }

    /// The blocking of the clock by a reset passes with time, not with clocks.
    fn end_color_clock(&mut self) {
        self.hold = self.hold.saturating_sub(1);
    }

    /// Screen column at which the first pixel of a one clock wide object
    /// appears, `into_line` color clocks into the visible line
    fn column(&self, into_line: u8, delay: u8) -> u8 {
        let clocks = if self.resetting {
            156 + self.phase
        } else {
            self.clocks()
        };
        ((into_line as u16 + 320 + delay as u16 - clocks as u16) % 160) as u8
    }
}

/// A player: 8 pixels, optionally stretched
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Player {
    position: Position,
    /// START signal, and whether it belongs to the main copy
    start: bool,
    start_main: bool,
    /// Graphics scan counter
    scanning: bool,
    scanning_main: bool,
    bit: u8,

    pub nusiz: u8,
    /// Stretching in use. It follows NUSIZ after two clocks, which do not
    /// pass during horizontal blank.
    scan_size: u8,
    scan_size_delay: u8,
    pub reflect: bool,
    pub graphics: u8,
    pub old_graphics: u8,
    pub delay: bool,
}

impl Player {
    pub fn reset_position(&mut self) {
        self.position.reset();
    }

    /// NUSIZ was changed; take over the size.
    pub fn change_size(&mut self) {
        if self.scan_size != self.nusiz & 7 {
            self.scan_size_delay = SCAN_SIZE_DELAY;
        }
    }

    /// Whether the graphics scan counter gets a clock in this phase
    fn scan_clock(&self) -> bool {
        match self.scan_size {
            5 => self.position.phase & 1 != 0,
            7 => self.position.phase == 1,
            _ => true,
        }
    }

    #[inline]
    pub fn clock(&mut self) {
        if self.scan_size_delay != 0 {
            self.scan_size_delay -= 1;
            if self.scan_size_delay == 0 {
                self.scan_size = self.nusiz & 7;
            }
        }
        if self.scan_clock() {
            if self.scanning {
                self.bit = (self.bit + 1) & 7;
                self.scanning = self.bit != 0;
            }
            if !self.scanning && self.start {
                self.scanning = true;
                self.scanning_main = self.start_main;
                self.bit = 0;
            }
        }
        if let Step::Count { decoded, main, .. } = self.position.clock(self.nusiz) {
            self.start = decoded;
            self.start_main = main;
            // The next copy cuts off one that is still being drawn
            self.scanning &= !self.position.decoded;
        } else if self.position.phase == 2 {
            // NUSIZ can still take a copy back
            self.position.decoded &= copy_enabled(self.nusiz, self.position.count);
        }
    }

    pub fn end_color_clock(&mut self) {
        self.position.end_color_clock();
    }

    pub fn current_graphics(&self) -> u8 {
        if self.delay {
            self.old_graphics
        } else {
            self.graphics
        }
    }

    #[inline]
    pub fn output(&self) -> bool {
        if !self.scanning {
            return false;
        }
        let shift = if self.reflect { self.bit } else { 7 - self.bit };
        self.current_graphics() >> shift & 1 != 0
    }

    /// The scan counter is in the middle of the main copy, which is where a
    /// missile locked to the player is put.
    #[inline]
    fn at_center(&self) -> bool {
        self.scanning && self.scanning_main && self.bit == 4
    }

    /// The player's middle in clocks since its START signal
    fn center(&self) -> u8 {
        match self.scan_size {
            5 => 8,
            7 => 12,
            _ => 5,
        }
    }

    pub fn column(&self, into_line: u8) -> u8 {
        let stretched = matches!(self.nusiz & 7, 5 | 7);
        self.position.column(into_line, 1 + stretched as u8)
    }
}

/// Output of the width logic shared by missiles and ball
#[inline]
fn width_gate(size: u8, phase: u8, start: bool, late_start: bool) -> bool {
    match size & 3 {
        0 => start && phase == 0,
        1 => start && phase < 2,
        2 => start,
        _ => start || late_start,
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Missile {
    position: Position,
    /// The pixel at a position reset is still drawn with the old phase
    phase_before_reset: Option<u8>,
    start: bool,
    late_start: bool,

    pub nusiz: u8,
    pub enabled: bool,
    pub locked: bool,
}

impl Missile {
    pub fn reset_position(&mut self) {
        self.phase_before_reset = Some(self.position.phase);
        self.position.reset();
    }

    #[inline]
    pub fn clock(&mut self) {
        if let Step::Count { decoded, .. } = self.position.clock(self.nusiz) {
            self.late_start = self.start;
            self.start = decoded;
        }
    }

    /// Follow the player while locked to it (RESMP).
    #[inline]
    pub fn follow(&mut self, player: &Player) {
        if self.locked && player.at_center() {
            // The missile ends up in the player's middle
            self.position
                .set_clocks(player.position.clocks() + 160 - player.center());
            self.start = false;
            self.late_start = false;
        }
    }

    pub fn end_color_clock(&mut self) {
        self.phase_before_reset = None;
        self.position.end_color_clock();
    }

    #[inline]
    pub fn output(&self) -> bool {
        self.enabled
            && !self.locked
            && width_gate(
                self.nusiz >> 4,
                self.phase_before_reset.unwrap_or(self.position.phase),
                self.start,
                self.late_start,
            )
    }

    pub fn column(&self, into_line: u8) -> u8 {
        self.position.column(into_line, 0)
    }
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct Ball {
    position: Position,
    start: bool,
    late_start: bool,

    pub size: u8,
    pub enabled: bool,
    pub old_enabled: bool,
    pub delay: bool,
}

impl Ball {
    pub fn reset_position(&mut self) {
        self.position.reset();
        self.start = false;
        self.late_start = false;
    }

    #[inline]
    pub fn clock(&mut self) {
        if let Step::Count { decoded, reset, .. } = self.position.clock(0) {
            self.late_start = self.start;
            // Unlike for the other objects, a reset starts a copy
            self.start = decoded || reset;
        }
    }

    pub fn end_color_clock(&mut self) {
        self.position.end_color_clock();
    }

    #[inline]
    pub fn output(&self) -> bool {
        let enabled = if self.delay {
            self.old_enabled
        } else {
            self.enabled
        };
        enabled && width_gate(self.size, self.position.phase, self.start, self.late_start)
    }

    pub fn column(&self, into_line: u8) -> u8 {
        self.position.column(into_line, 0)
    }
}

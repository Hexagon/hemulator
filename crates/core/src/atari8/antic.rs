//! ANTIC (C012296): display list processor and DMA controller.
//!
//! ANTIC generates the frame timing (114 machine cycles per scan line, 262
//! lines per frame, or 312 for PAL), steals bus cycles from the CPU to fetch the display
//! list, playfield and player/missile graphics and refresh the RAM, and sends
//! the playfield to GTIA as three-bit codes, two per machine cycle.
//!
//! The model works one machine cycle at a time. [`Antic::begin_cycle`] says
//! what ANTIC does with the bus in that cycle; after the bus access (its own
//! or the CPU's) the value on the data bus is passed to [`Antic::end_cycle`].
//! Playfield DMA is driven by a model of the chip's DMA clock, a recirculating
//! shift register, so scrolling, mid-line register changes and the resulting
//! abnormal DMA patterns follow from the same mechanism as on the hardware.
//!
//! # Registers ($D400-$D40F)
//!
//! | Address | Write    | Read   |
//! |---------|----------|--------|
//! | $D400   | DMACTL   |        |
//! | $D401   | CHACTL   |        |
//! | $D402/3 | DLISTL/H |        |
//! | $D404   | HSCROL   |        |
//! | $D405   | VSCROL   |        |
//! | $D407   | PMBASE   |        |
//! | $D409   | CHBASE   |        |
//! | $D40A   | WSYNC    |        |
//! | $D40B   |          | VCOUNT |
//! | $D40C/D |          | PENH/V |
//! | $D40E   | NMIEN    |        |
//! | $D40F   | NMIRES   | NMIST  |
//!
//! Reference: Altirra Hardware Reference Manual, chapter 4.

use serde::{Deserialize, Serialize};

/// Machine cycles per scan line
pub const CYCLES_PER_LINE: u8 = 114;
/// Scan lines per NTSC frame
pub const LINES_PER_FRAME: u16 = 262;
/// Scan lines per frame of the PAL version (C014887)
pub const PAL_LINES_PER_FRAME: u16 = 312;
/// First scan line with display list and player/missile DMA
pub const FIRST_VISIBLE_LINE: u16 = 8;
/// First scan line of the vertical blank
pub const VBLANK_LINE: u16 = 248;

/// Cycle on which the WSYNC latch is cleared; the CPU resumes on the next one
pub const WSYNC_CLEAR_CYCLE: u8 = 104;
/// Playfield DMA stops taking bus cycles here (it goes on internally)
const LAST_PLAYFIELD_CYCLE: u8 = 105;
/// Cycle of the first character name fetch for narrow, normal and wide lines
const PLAYFIELD_START: [u8; 4] = [0, 26, 18, 10];
/// Cycle on which the playfield DMA clock is stopped
const PLAYFIELD_STOP: [u8; 4] = [0, 90, 98, 106];
/// Cycles from a bitmap or character data fetch until the byte is displayed
const BITMAP_DELAY: usize = 4;
const CHARACTER_DELAY: usize = 3;

/// DMACTL bits
mod dmactl {
    pub const PLAYFIELD: u8 = 0x03;
    pub const MISSILES: u8 = 0x04;
    pub const PLAYERS: u8 = 0x08;
    pub const PM_ONE_LINE: u8 = 0x10;
    pub const DISPLAY_LIST: u8 = 0x20;
}

/// NMIEN/NMIST bits
const NMI_DLI: u8 = 0x80;
const NMI_VBI: u8 = 0x40;
/// The Reset key of the 400 and 800
const NMI_RESET: u8 = 0x20;

/// Playfield codes sent to GTIA: background, or `PLAYFIELD | 0..=3`
pub const AN_BACKGROUND: u8 = 0;
pub const AN_PLAYFIELD: u8 = 4;

/// What ANTIC does with the bus in a cycle.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Dma {
    /// The CPU may use the bus
    None,
    /// RAM refresh; no data on the bus
    Refresh,
    /// ANTIC reads this address
    Fetch(u16),
}

/// Destination of the data on the bus in the current cycle.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Pending {
    instruction: bool,
    address_low: bool,
    address_high: bool,
    /// Character name or bitmap byte, stored in or read from the line buffer
    name: bool,
    bitmap: bool,
    character: bool,
}

/// A graphics byte on its way to the shift register.
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
struct Graphics {
    valid: bool,
    data: u8,
    /// Character name the byte belongs to (bits 6 and 7 are attributes)
    name: u8,
}

/// Static properties of the playfield modes
#[derive(Clone, Copy)]
struct Mode {
    rows: u8,
    /// Playfield fetch period in cycles
    period: u8,
    /// Shift clock taps: color clocks (mod 4) on which pixels advance
    taps: u8,
    /// Bits per pixel
    bits: u8,
}

const fn mode(rows: u8, period: u8, taps: u8, bits: u8) -> Mode {
    Mode {
        rows,
        period,
        taps,
        bits,
    }
}

const MODES: [Mode; 16] = [
    mode(1, 2, 0b1111, 2), // blank lines
    mode(1, 2, 0b1111, 2), // jump
    mode(8, 2, 0b1111, 2),
    mode(10, 2, 0b1111, 2),
    mode(8, 2, 0b1111, 2),
    mode(16, 2, 0b1111, 2),
    mode(8, 4, 0b1111, 1),
    mode(16, 4, 0b1111, 1),
    mode(8, 8, 0b0001, 2),
    mode(4, 8, 0b0101, 1),
    mode(4, 4, 0b0101, 2),
    mode(2, 4, 0b1111, 1),
    mode(1, 4, 0b1111, 1),
    mode(2, 2, 0b1111, 2),
    mode(1, 2, 0b1111, 2),
    mode(1, 2, 0b1111, 2),
];

/// ANTIC chip state
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Antic {
    #[serde(default)]
    pal: bool,
    dmactl: u8,
    chactl: u8,
    dlist: u16,
    hscrol: u8,
    vscrol: u8,
    pmbase: u8,
    chbase: u8,
    nmien: u8,
    nmist: u8,
    /// DMACTL one cycle ago
    dmactl_prev: u8,
    /// DMACTL and HSCROL as the playfield DMA clock sees them: two cycles ago
    dmactl_playfield: u8,
    hscrol_playfield: u8,
    hscrol_prev: u8,
    /// CHBASE one and two cycles ago
    chbase_prev: [u8; 2],

    /// Current machine cycle within the line and scan line
    cycle: u8,
    line: u16,
    frames: u64,

    /// Instruction register
    ir: u8,
    /// First scan line of the mode line
    first_line: bool,
    /// The next scan line starts a new mode line
    line_done: bool,
    row: u8,
    /// Vertical scroll bit of the current mode line
    vscroll: bool,
    /// This mode line ends a vertical scrolling region
    vscroll_end: bool,
    vscrol_start: u8,
    /// A jump-and-wait instruction suspended the display list
    waiting: bool,
    address_low: u8,
    /// NMI to raise in this line (NMIST bit)
    nmi_source: u8,
    /// NMIEN as it was one cycle before the NMI
    nmi_early: bool,
    nmi_late: bool,
    nmi: bool,

    memory_scan: u16,
    dma_clock: u8,
    #[serde(with = "crate::serde_state::big_array")]
    line_buffer: [u8; 48],
    line_pos: u8,
    /// Character names of the last cycles, newest first
    names: [u8; 4],
    pending: Pending,
    graphics: [Graphics; 5],
    shift: u8,
    shift_clock: u8,
    shift_name: u8,
    /// Code of the previous color clock, for odd HSCROL values
    last_code: u8,
    refresh: bool,
}

impl Default for Antic {
    fn default() -> Self {
        Self::new()
    }
}

impl Antic {
    pub fn new() -> Self {
        Self {
            pal: false,
            dmactl: 0,
            chactl: 0,
            dlist: 0,
            hscrol: 0,
            vscrol: 0,
            pmbase: 0,
            chbase: 0,
            nmien: 0,
            nmist: 0,
            dmactl_prev: 0,
            dmactl_playfield: 0,
            hscrol_playfield: 0,
            hscrol_prev: 0,
            chbase_prev: [0; 2],
            cycle: 0,
            line: 0,
            frames: 0,
            ir: 0,
            first_line: false,
            line_done: true,
            row: 0,
            vscroll: false,
            vscroll_end: false,
            vscrol_start: 0,
            waiting: false,
            address_low: 0,
            nmi_source: 0,
            nmi_early: false,
            nmi_late: false,
            nmi: false,
            memory_scan: 0,
            dma_clock: 0,
            line_buffer: [0; 48],
            line_pos: 0,
            names: [0; 4],
            pending: Pending::default(),
            graphics: [Graphics::default(); 5],
            shift: 0,
            shift_clock: 0,
            shift_name: 0,
            last_code: 0,
            refresh: false,
        }
    }

    pub fn reset(&mut self) {
        *self = Self {
            pal: self.pal,
            frames: self.frames,
            ..Self::new()
        };
    }

    /// Low level on the reset pin. The picture goes on.
    pub fn reset_line(&mut self) {
        self.dmactl = 0;
        self.nmien = 0;
    }

    /// Low level on the RNMI pin, where the 400 and 800 have their Reset key.
    /// Unlike the other sources, this one cannot be turned off.
    pub fn reset_nmi(&mut self) {
        self.nmist |= NMI_RESET;
        self.nmi = true;
    }

    /// Use the PAL version of the chip.
    pub fn set_pal(&mut self, pal: bool) {
        self.pal = pal;
        self.line %= self.lines_per_frame();
    }

    /// Scan lines per frame
    pub fn lines_per_frame(&self) -> u16 {
        if self.pal {
            PAL_LINES_PER_FRAME
        } else {
            LINES_PER_FRAME
        }
    }

    /// Current scan line (0-261, or 0-311 for PAL)
    pub fn scanline(&self) -> u16 {
        self.line
    }

    /// Machine cycle within the scan line (0-113)
    pub fn cycle(&self) -> u8 {
        self.cycle
    }

    /// Number of times the vertical blank has been reached
    pub fn frames(&self) -> u64 {
        self.frames
    }

    /// Display list pointer
    pub fn display_list(&self) -> u16 {
        self.dlist
    }

    /// Display list instruction being executed
    pub fn instruction(&self) -> u8 {
        self.ir
    }

    pub fn dma_control(&self) -> u8 {
        self.dmactl
    }

    /// Whether this line is within the vertical blank
    pub fn in_vblank(&self) -> bool {
        !(FIRST_VISIBLE_LINE..VBLANK_LINE).contains(&self.line)
    }

    /// Read a register. Reads have no side effects.
    pub fn read(&self, addr: u16) -> u8 {
        match addr & 0x0F {
            0x0B => {
                // VCOUNT increments on cycle 111; the end of the frame is only
                // detected one cycle later.
                let mut line = self.line;
                if self.cycle >= 111 {
                    line += 1;
                    if line == self.lines_per_frame() && self.cycle > 111 {
                        line = 0;
                    }
                }
                (line >> 1) as u8
            }
            0x0C => 0x00, // TODO: PENH and PENV of a light pen
            0x0D => 0xFF, // PENV
            0x0F => self.nmist | 0x1F,
            _ => 0xFF,
        }
    }

    /// Write a register. WSYNC is handled by the bus.
    pub fn write(&mut self, addr: u16, val: u8) {
        match addr & 0x0F {
            0x00 => self.dmactl = val,
            0x01 => self.chactl = val,
            0x02 => self.dlist = (self.dlist & 0xFF00) | val as u16,
            0x03 => self.dlist = (self.dlist & 0x00FF) | (val as u16) << 8,
            0x04 => self.hscrol = val & 0x0F,
            0x05 => self.vscrol = val & 0x0F,
            0x07 => self.pmbase = val,
            0x09 => self.chbase = val,
            0x0E => self.nmien = val,
            0x0F => self.nmist = 0,
            _ => {}
        }
    }

    /// Take the NMI raised in the cycle that just ended.
    #[inline]
    pub fn take_nmi(&mut self) -> bool {
        std::mem::take(&mut self.nmi)
    }

    #[inline]
    fn mode_number(&self) -> u8 {
        self.ir & 0x0F
    }

    #[inline]
    fn is_character_mode(&self) -> bool {
        matches!(self.mode_number(), 2..=7)
    }

    /// Modes 2, 3 and F send two pixels per color clock.
    #[inline]
    pub fn is_hires(&self) -> bool {
        matches!(self.mode_number(), 2 | 3 | 15)
    }

    #[inline]
    fn hscroll(&self) -> bool {
        self.mode_number() >= 2 && self.ir & 0x10 != 0
    }

    /// Row counter value of the last scan line of the mode line.
    fn last_row(&self) -> u8 {
        if self.vscroll_end {
            self.vscrol
        } else if self.mode_number() == 0 {
            self.ir >> 4 & 0x07
        } else {
            MODES[self.mode_number() as usize].rows - 1
        }
    }

    /// Next display list address: only the low ten bits count.
    fn fetch_display_list(&mut self) -> u16 {
        let addr = self.dlist;
        self.dlist = (addr & 0xFC00) | (addr.wrapping_add(1) & 0x03FF);
        addr
    }

    /// Next playfield address: only the low twelve bits count.
    fn fetch_memory_scan(&mut self) -> u16 {
        let addr = self.memory_scan;
        self.memory_scan = (addr & 0xF000) | (addr.wrapping_add(1) & 0x0FFF);
        addr
    }

    /// Start a machine cycle and return ANTIC's use of the bus.
    pub fn begin_cycle(&mut self) -> Dma {
        let cycle = self.cycle;
        let visible = !self.in_vblank();
        // Combined address of all fetches in this cycle: if abnormal playfield
        // DMA collides with another fetch, the addresses are ANDed together.
        let mut fetch: Option<u16> = None;
        let mut add = |addr: u16| fetch = Some(fetch.map_or(addr, |a| a & addr));

        if cycle == 0 {
            self.begin_line(visible);
        }
        if cycle < 9 {
            if visible {
                if let Some(addr) = self.special_dma(cycle) {
                    add(addr);
                }
            }
            self.nmi_timing(cycle, visible);
        } else if cycle == 109 {
            self.line_done = !visible || self.row == self.last_row();
        }

        // Playfield DMA clock
        let mode = self.mode_number();
        if !visible || mode < 2 {
            self.dma_clock = 0;
        } else {
            let period = MODES[mode as usize].period;
            self.dma_clock = self.dma_clock << 1 | (self.dma_clock >> (period - 1) & 1);

            let width = self.dmactl_playfield & dmactl::PLAYFIELD;
            let (fetch_width, delay) = if self.hscroll() {
                (
                    if width > 0 { (width + 1).min(3) } else { 0 },
                    self.hscrol_playfield >> 1,
                )
            } else {
                (width, 0)
            };
            if fetch_width > 0 && cycle == PLAYFIELD_START[fetch_width as usize] + delay {
                if self.dma_clock == 0 {
                    self.line_pos = 0;
                }
                self.dma_clock |= 1;
            }
            // The stop position of the wide playfield is always active
            if cycle == PLAYFIELD_STOP[3] + delay
                || (fetch_width > 0 && cycle == PLAYFIELD_STOP[fetch_width as usize] + delay)
            {
                self.dma_clock &= !1;
            }

            if self.dma_clock != 0 {
                let on_bus = width > 0 && cycle > 0 && cycle <= LAST_PLAYFIELD_CYCLE;
                let character_mode = self.is_character_mode();
                let tap = if character_mode { 0x01 } else { 0x04 };
                if self.dma_clock & tap != 0 {
                    if character_mode {
                        self.pending.name = true;
                    } else {
                        self.pending.bitmap = true;
                    }
                    if self.first_line {
                        let addr = self.fetch_memory_scan();
                        if on_bus {
                            add(addr);
                        }
                    }
                }
                if character_mode && self.dma_clock & 0x08 != 0 {
                    self.pending.character = true;
                    if on_bus {
                        add(self.character_address(self.names[2]));
                    }
                }
            }
        }

        // Nine refresh cycles per line, each delayed while the bus is busy
        if (25..=57).contains(&cycle) && cycle % 4 == 1 {
            self.refresh = true;
        }
        match fetch {
            Some(addr) => Dma::Fetch(addr),
            None if self.refresh => {
                self.refresh = false;
                Dma::Refresh
            }
            None => Dma::None,
        }
    }

    fn begin_line(&mut self, visible: bool) {
        if self.line == VBLANK_LINE {
            self.waiting = false;
            self.line_done = true;
            self.ir &= !0x40;
        }
        if visible {
            self.first_line = self.line_done;
            if !self.line_done {
                self.row = (self.row + 1) & 0x0F;
            }
        }
        self.shift = 0;
        self.shift_clock = 0;
    }

    /// Player/missile and display list DMA on cycles 0-7.
    fn special_dma(&mut self, cycle: u8) -> Option<u16> {
        let ctl = self.dmactl_prev;
        let list_dma = ctl & dmactl::DISPLAY_LIST != 0 && !self.waiting;
        match cycle {
            // Missile DMA is forced on by player DMA
            0 if ctl & (dmactl::MISSILES | dmactl::PLAYERS) != 0 => {
                return Some(self.player_missile_address(3));
            }
            1 if self.first_line => {
                self.vscrol_start = self.vscrol;
                self.pending.instruction = true;
                if list_dma {
                    return Some(self.fetch_display_list());
                }
            }
            2..=5 if ctl & dmactl::PLAYERS != 0 => {
                return Some(self.player_missile_address(cycle as u16 + 2));
            }
            6 | 7 if list_dma => {
                let mode = self.mode_number();
                // Jumps stretched by vertical scrolling repeat the fetch
                let load = mode == 1 || (mode >= 2 && self.ir & 0x40 != 0 && self.first_line);
                if load {
                    if cycle == 6 {
                        self.pending.address_low = true;
                    } else {
                        self.pending.address_high = true;
                    }
                    return Some(self.fetch_display_list());
                }
            }
            _ => {}
        }
        None
    }

    /// Address of the current byte of a player/missile section (3 = missiles,
    /// 4-7 = players).
    fn player_missile_address(&self, section: u16) -> u16 {
        if self.dmactl_prev & dmactl::PM_ONE_LINE != 0 {
            ((self.pmbase & 0xF8) as u16) << 8 | section << 8 | self.line
        } else {
            ((self.pmbase & 0xFC) as u16) << 8 | section << 7 | self.line >> 1
        }
    }

    fn nmi_timing(&mut self, cycle: u8, visible: bool) {
        match cycle {
            6 => {
                self.nmi_source = if self.line == VBLANK_LINE {
                    NMI_VBI
                } else if visible && self.ir & 0x80 != 0 && self.row == self.last_row() {
                    NMI_DLI
                } else {
                    0
                };
            }
            7 => {
                if self.nmi_source != 0 {
                    self.nmist = self.nmi_source;
                }
                self.nmi_early = self.nmien & self.nmi_source != 0;
            }
            8 => self.nmi_late = !self.nmi_early && self.nmien & self.nmi_source != 0,
            _ => {}
        }
    }

    fn character_address(&self, name: u8) -> u16 {
        let base = self.chbase_prev[1];
        let mode = self.mode_number();
        let mut row = match mode {
            5 | 7 => self.row >> 1,
            _ => self.row & 7,
        } as u16;
        if self.chactl & 0x04 != 0 {
            row ^= 7;
        }
        if mode >= 6 {
            ((base & 0xFE) as u16) << 8 | ((name & 0x3F) as u16) << 3 | row
        } else {
            ((base & 0xFC) as u16) << 8 | ((name & 0x7F) as u16) << 3 | row
        }
    }

    /// Finish a machine cycle with the value on the data bus. Returns the
    /// playfield codes of its two color clocks.
    pub fn end_cycle(&mut self, data: u8) -> [u8; 2] {
        let pending = std::mem::take(&mut self.pending);
        if pending.instruction {
            if self.dmactl_prev & dmactl::DISPLAY_LIST != 0 && !self.waiting {
                self.ir = data;
            }
            self.start_mode_line();
        }
        if pending.address_low {
            self.address_low = data;
        }
        if pending.address_high {
            let addr = (data as u16) << 8 | self.address_low as u16;
            if self.mode_number() == 1 {
                self.dlist = addr;
                self.waiting = self.ir & 0x40 != 0;
            } else {
                self.memory_scan = addr;
            }
        }

        let mut name = self.names[0];
        if pending.name || pending.bitmap {
            let byte = self.line_buffer_access(data);
            if pending.name {
                name = byte;
            } else {
                self.graphics[BITMAP_DELAY] = Graphics {
                    valid: true,
                    data: byte,
                    name: 0,
                };
            }
        }
        if pending.character {
            let char_name = self.names[2];
            self.graphics[CHARACTER_DELAY] = Graphics {
                valid: true,
                data: self.character_data(data, char_name),
                name: char_name,
            };
        }
        self.names = [name, self.names[0], self.names[1], self.names[2]];

        let codes = self.output();
        self.graphics.copy_within(1.., 0);
        self.graphics[BITMAP_DELAY].valid = false;

        if self.cycle == 7 && self.nmi_source != 0 {
            // Wins over a write to NMIRES in this cycle
            self.nmist = self.nmi_source;
        } else if self.cycle == 8 {
            self.nmi |= self.nmi_early;
        } else if self.cycle == 9 {
            self.nmi |= self.nmi_late;
            self.nmi_late = false;
        }

        self.dmactl_playfield = self.dmactl_prev;
        self.hscrol_playfield = self.hscrol_prev;
        self.dmactl_prev = self.dmactl;
        self.hscrol_prev = self.hscrol;
        self.chbase_prev = [self.chbase, self.chbase_prev[0]];
        self.cycle += 1;
        if self.cycle == CYCLES_PER_LINE {
            self.cycle = 0;
            self.line += 1;
            if self.line == VBLANK_LINE {
                self.frames += 1;
            } else if self.line == self.lines_per_frame() {
                self.line = 0;
            }
        }
        codes
    }

    fn start_mode_line(&mut self) {
        let vscroll = self.mode_number() >= 2 && self.ir & 0x20 != 0;
        self.vscroll_end = self.vscroll && !vscroll;
        self.row = if vscroll && !self.vscroll {
            self.vscrol_start
        } else {
            0
        };
        self.vscroll = vscroll;
    }

    /// Store a playfield byte in the line buffer (first line) or replay it.
    fn line_buffer_access(&mut self, data: u8) -> u8 {
        let pos = self.line_pos as usize;
        // The address is a 6-bit polynomial counter with 63 states
        self.line_pos = (self.line_pos + 1) % 63;
        if self.first_line {
            if let Some(slot) = self.line_buffer.get_mut(pos) {
                *slot = data;
            }
            data
        } else {
            self.line_buffer.get(pos).copied().unwrap_or(0xFF)
        }
    }

    /// Apply the descender blanking and the CHACTL inversion of modes 2 and 3.
    fn character_data(&self, data: u8, name: u8) -> u8 {
        let mode = self.mode_number();
        if mode > 3 {
            return data;
        }
        let blank = if name & 0x60 == 0x60 {
            mode == 3 && self.row < 2
        } else {
            matches!(self.row, 8 | 9)
        };
        let mut data = if blank { 0 } else { data };
        if name & 0x80 != 0 {
            if self.chactl & 0x01 != 0 {
                data = 0;
            }
            if self.chactl & 0x02 != 0 {
                data = !data;
            }
        }
        data
    }

    /// First and last color clock of the displayed playfield.
    fn window(&self) -> (i16, i16) {
        match self.dmactl & dmactl::PLAYFIELD {
            0 => (1, 0),
            1 => (0x40, 0xBF),
            2 => (0x30, 0xCF),
            _ => (0x2C, 0xDD),
        }
    }

    /// Horizontal position of the first color clock of the current cycle.
    #[inline]
    pub fn color_clock(&self) -> i16 {
        self.cycle as i16 * 2
    }

    #[inline]
    fn output(&mut self) -> [u8; 2] {
        let next = self.graphics[0];
        if next.valid {
            self.shift |= next.data;
            self.shift_name = next.name;
            self.shift_clock |= 1;
        }
        let mode = self.mode_number();
        if mode < 2 || self.in_vblank() {
            self.last_code = AN_BACKGROUND;
            // Leaving a hires mode in the instruction register keeps ANTIC
            // sending playfield codes through the vertical blank.
            if self.in_vblank() && self.is_hires() {
                let (first, last) = self.window();
                let x = self.color_clock();
                return [x, x + 1].map(|x| {
                    if (first..=last).contains(&x) {
                        AN_PLAYFIELD
                    } else {
                        AN_BACKGROUND
                    }
                });
            }
            return [AN_BACKGROUND; 2];
        }

        let props = MODES[mode as usize];
        let (first, last) = self.window();
        let x = self.color_clock();
        let odd_scroll = self.hscroll() && self.hscrol & 1 != 0;
        let mut codes = [0; 2];
        for (i, out) in codes.iter_mut().enumerate() {
            let code = self.pixel_code(mode, props.bits);
            self.shift_clock = (self.shift_clock << 1 | self.shift_clock >> 3) & 0x0F;
            if self.shift_clock & props.taps != 0 {
                self.shift = if props.bits == 2 {
                    self.shift << 2
                } else {
                    self.shift << 1
                };
            }
            let shown = if odd_scroll { self.last_code } else { code };
            self.last_code = code;
            *out = if (first..=last).contains(&(x + i as i16)) {
                shown
            } else {
                AN_BACKGROUND
            };
        }
        codes
    }

    /// Encode the pixel at the end of the shift register.
    #[inline]
    fn pixel_code(&self, mode: u8, bits: u8) -> u8 {
        let pixel = if bits == 2 {
            self.shift >> 6
        } else {
            self.shift >> 7
        };
        match mode {
            2 | 3 | 15 => AN_PLAYFIELD | pixel,
            _ if pixel == 0 => AN_BACKGROUND,
            4 | 5 if pixel == 3 && self.shift_name & 0x80 != 0 => AN_PLAYFIELD | 3,
            6 | 7 => AN_PLAYFIELD | self.shift_name >> 6,
            _ => AN_PLAYFIELD | (pixel - 1),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Run ANTIC alone on a 64 KB memory and record its bus use.
    struct Bench {
        antic: Antic,
        mem: Vec<u8>,
    }

    impl Bench {
        fn new(display_list: &[u8]) -> Self {
            let mut mem = vec![0; 0x10000];
            mem[0x1000..0x1000 + display_list.len()].copy_from_slice(display_list);
            let mut antic = Antic::new();
            antic.write(2, 0x00);
            antic.write(3, 0x10);
            Self { antic, mem }
        }

        fn cycle(&mut self) -> (Dma, [u8; 2]) {
            let dma = self.antic.begin_cycle();
            let data = match dma {
                Dma::Fetch(addr) => self.mem[addr as usize],
                _ => 0xFF,
            };
            (dma, self.antic.end_cycle(data))
        }

        fn run_to_line(&mut self, line: u16) {
            while self.antic.line != line || self.antic.cycle != 0 {
                self.cycle();
            }
        }

        /// DMA of one line, one character per cycle: R(efresh), F(etch), '.'
        fn line_pattern(&mut self) -> String {
            (0..CYCLES_PER_LINE)
                .map(|_| match self.cycle().0 {
                    Dma::None => '.',
                    Dma::Refresh => 'R',
                    Dma::Fetch(_) => 'F',
                })
                .collect()
        }

        fn line_codes(&mut self) -> Vec<u8> {
            (0..CYCLES_PER_LINE).flat_map(|_| self.cycle().1).collect()
        }
    }

    fn fetches(pattern: &str) -> usize {
        pattern.matches('F').count()
    }

    #[test]
    fn blank_line_only_refreshes() {
        let mut b = Bench::new(&[0x70, 0x70, 0x41, 0x00, 0x10]);
        b.antic.write(0, 0x22);
        b.run_to_line(9);
        let p = b.line_pattern();
        assert_eq!(p.matches('R').count(), 9);
        assert_eq!(fetches(&p), 0);
        assert_eq!(p.find('R'), Some(25));
    }

    #[test]
    fn mode_2_dma_counts() {
        // LMS + 40 names + 40 character data on the first line
        for (width, bytes) in [(1, 32), (2, 40), (3, 48)] {
            let mut b = Bench::new(&[0x42, 0x00, 0x20, 0x02, 0x41, 0x00, 0x10]);
            b.antic.write(0, 0x20 | width);
            b.run_to_line(8);
            let first = b.line_pattern();
            let second = b.line_pattern();
            // The last wide fetches fall after cycle 105 and are not on the bus
            let lost = if width == 3 { (0, 1) } else { (0, 0) };
            assert_eq!(fetches(&first), 3 + 2 * bytes - lost.0 - lost.1);
            assert_eq!(fetches(&second), bytes - lost.1);
            assert_eq!(b.antic.memory_scan, 0x2000 + bytes as u16);
        }
    }

    #[test]
    fn bitmap_modes_fetch_once() {
        for (mode, rows, bytes) in [
            (8, 8, 10),
            (9, 4, 10),
            (10, 4, 20),
            (11, 2, 20),
            (12, 1, 20),
            (13, 2, 40),
            (14, 1, 40),
            (15, 1, 40),
        ] {
            let mut b = Bench::new(&[0x40 | mode, 0x00, 0x20, 0x41, 0x00, 0x10]);
            b.antic.write(0, 0x22);
            b.run_to_line(8);
            assert_eq!(fetches(&b.line_pattern()), 3 + bytes, "mode {mode}");
            for _ in 1..rows {
                assert_eq!(fetches(&b.line_pattern()), 0, "mode {mode}");
            }
            // Jump: three display list bytes
            assert_eq!(fetches(&b.line_pattern()), 3, "mode {mode}");
        }
    }

    #[test]
    fn normal_playfield_position() {
        let mut b = Bench::new(&[0x4E, 0x00, 0x20, 0x41, 0x00, 0x10]);
        b.antic.write(0, 0x22);
        b.mem[0x2000..0x2028].fill(0xFF);
        b.mem[0x2000] = 0x6C; // PF0 PF1 PF2 BAK
        b.run_to_line(8);
        let codes = b.line_codes();
        assert_eq!(codes[0x30 - 1..0x30 + 5], [0, 4, 5, 6, 0, 6]);
        assert_eq!(codes.iter().filter(|&&c| c != 0).count(), 159);
    }

    #[test]
    fn mode_8_pixels_are_four_color_clocks_wide() {
        let mut b = Bench::new(&[0x48, 0x00, 0x20, 0x41, 0x00, 0x10]);
        b.antic.write(0, 0x22);
        b.mem[0x2000] = 0x40;
        b.mem[0x2009] = 0x01;
        b.run_to_line(8);
        for _ in 0..8 {
            let codes = b.line_codes();
            let set: Vec<_> = (0..codes.len()).filter(|&i| codes[i] != 0).collect();
            assert_eq!(set, [48, 49, 50, 51, 204, 205, 206, 207]);
        }
    }

    #[test]
    fn horizontal_scroll_moves_right() {
        for scroll in 0..16 {
            let mut b = Bench::new(&[0x5E, 0x00, 0x20, 0x41, 0x00, 0x10]);
            b.antic.write(0, 0x22);
            b.antic.write(4, scroll);
            b.mem[0x2008] = 0x40;
            b.run_to_line(8);
            let codes = b.line_codes();
            assert_eq!(
                codes.iter().position(|&c| c != 0),
                Some(0x40 + scroll as usize),
                "HSCROL {scroll}"
            );
            assert_eq!(b.antic.memory_scan, 0x2030);
        }
    }

    #[test]
    fn vertical_scroll_region_height() {
        for scroll in 0..8 {
            let mut b = Bench::new(&[0x22, 0x22, 0x02, 0x41, 0x00, 0x10]);
            b.antic.write(0, 0x22);
            b.antic.write(5, scroll);
            b.run_to_line(8);
            let mut lines = 0;
            while b.antic.ir != 0x41 {
                b.line_pattern();
                lines += 1;
            }
            assert_eq!(lines - 1, 8 - scroll + 8 + scroll + 1);
        }
    }

    #[test]
    fn display_list_wraps_within_1k_and_scan_within_4k() {
        let mut b = Bench::new(&[]);
        b.antic.write(0, 0x22);
        b.antic.write(2, 0xFF);
        b.antic.write(3, 0x07);
        b.mem[0x07FF] = 0x4E;
        b.mem[0x0400] = 0xF0;
        b.mem[0x0401] = 0x2F;
        b.run_to_line(9);
        assert_eq!(b.antic.dlist, 0x0402);
        assert_eq!(b.antic.memory_scan, 0x2018);
    }

    #[test]
    fn nmi_sources() {
        let mut b = Bench::new(&[0xF0, 0x41, 0x00, 0x10]);
        b.antic.write(0, 0x22);
        b.antic.write(14, 0xC0);
        let mut nmis = Vec::new();
        for _ in 0..262 * 114 {
            let (line, cycle) = (b.antic.line, b.antic.cycle);
            b.cycle();
            if b.antic.take_nmi() {
                nmis.push((line, cycle, b.antic.read(15)));
            }
        }
        assert_eq!(nmis, [(15, 8, 0x9F), (248, 8, 0x5F)]);
    }

    #[test]
    fn vcount_rolls_over_at_the_end_of_the_frame() {
        let mut b = Bench::new(&[]);
        b.run_to_line(261);
        let mut values = Vec::new();
        for _ in 0..114 {
            values.push(b.antic.read(11));
            b.cycle();
        }
        assert_eq!(values[110..], [130, 131, 0, 0]);
    }

    #[test]
    fn player_missile_addresses() {
        let mut a = Antic::new();
        a.line = 100;
        a.pmbase = 0x3C;
        a.dmactl_prev = 0x1C;
        assert_eq!(a.player_missile_address(3), 0x3B64);
        assert_eq!(a.player_missile_address(7), 0x3F64);
        a.dmactl_prev = 0x0C;
        assert_eq!(a.player_missile_address(3), 0x3DB2);
        assert_eq!(a.player_missile_address(4), 0x3E32);
    }
}

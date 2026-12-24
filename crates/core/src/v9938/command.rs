//! Command engine of the V9938: block moves, fills, lines and single dots,
//! done by the VDP while the CPU does something else.

use serde::{Deserialize, Serialize};

use super::{planar, Mode, LINE_TICKS, VRAM_SIZE};

/// Bits of the argument register, R45
const ARG_MAJOR_Y: u8 = 0x01;
const ARG_EQUAL: u8 = 0x02;
const ARG_LEFT: u8 = 0x04;
const ARG_UP: u8 = 0x08;
/// The source or the destination is in expansion RAM, which no machine here has
const ARG_SOURCE_EXPANSION: u8 = 0x10;
const ARG_DESTINATION_EXPANSION: u8 = 0x20;

/// When the engine can reach the VRAM: the moments in a line that neither the
/// picture nor the refresh needs.
///
/// Measured by Joost Yervante Damad, Alex Wulms and Wouter Vermaelen, see
/// <https://map.grauw.nl/articles/vdp-vram-timing/vdp-timing.html>
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Slots {
    /// No picture: blanked, or above and below the display
    Blank,
    WithoutSprites,
    WithSprites,
}

type Distances = [u8; LINE_TICKS as usize];

/// Ticks from each position in a line to the next slot
const fn distances(slots: &[u16]) -> Distances {
    let line = LINE_TICKS as usize;
    let mut table = [0; LINE_TICKS as usize];
    let mut slot = 0;
    let mut position = 0;
    while position < line {
        while slot < slots.len() && (slots[slot] as usize) < position {
            slot += 1;
        }
        table[position] = if slot < slots.len() {
            slots[slot] as usize - position
        } else {
            line + slots[0] as usize - position
        } as u8;
        position += 1;
    }
    table
}

static BLANK: Distances = distances(&[
    0, 8, 16, 24, 32, 40, 48, 56, 64, 72, 80, 88, 96, 104, 112, 120, 164, 172, 180, 188, 196, 204,
    212, 220, 228, 236, 244, 252, 260, 268, 276, 292, 300, 308, 316, 324, 332, 340, 348, 356, 364,
    372, 380, 388, 396, 404, 420, 428, 436, 444, 452, 460, 468, 476, 484, 492, 500, 508, 516, 524,
    532, 548, 556, 564, 572, 580, 588, 596, 604, 612, 620, 628, 636, 644, 652, 660, 676, 684, 692,
    700, 708, 716, 724, 732, 740, 748, 756, 764, 772, 780, 788, 804, 812, 820, 828, 836, 844, 852,
    860, 868, 876, 884, 892, 900, 908, 916, 932, 940, 948, 956, 964, 972, 980, 988, 996, 1004,
    1012, 1020, 1028, 1036, 1044, 1060, 1068, 1076, 1084, 1092, 1100, 1108, 1116, 1124, 1132, 1140,
    1148, 1156, 1164, 1172, 1188, 1196, 1204, 1212, 1220, 1228, 1268, 1276, 1284, 1292, 1300, 1308,
    1316, 1324, 1334, 1344, 1352, 1360,
]);

static WITHOUT_SPRITES: Distances = distances(&[
    6, 14, 22, 30, 38, 46, 54, 62, 70, 78, 86, 94, 102, 110, 118, 162, 170, 182, 188, 214, 220,
    246, 252, 278, 310, 316, 342, 348, 374, 380, 406, 438, 444, 470, 476, 502, 508, 534, 566, 572,
    598, 604, 630, 636, 662, 694, 700, 726, 732, 758, 764, 790, 822, 828, 854, 860, 886, 892, 918,
    950, 956, 982, 988, 1014, 1020, 1046, 1078, 1084, 1110, 1116, 1142, 1148, 1174, 1206, 1212,
    1266, 1274, 1282, 1290, 1298, 1306, 1314, 1322, 1332, 1342, 1350, 1358, 1366,
]);

static WITH_SPRITES: Distances = distances(&[
    28, 92, 162, 170, 188, 220, 252, 316, 348, 380, 444, 476, 508, 572, 604, 636, 700, 732, 764,
    828, 860, 892, 956, 988, 1020, 1084, 1116, 1148, 1212, 1264, 1330,
]);

impl Slots {
    /// First slot at least a number of ticks after another access
    fn after(self, time: u64, delay: u64) -> u64 {
        // The chip fills its line up to 1368 ticks by making some accesses longer.
        // The delays do not count these ticks. With sprites, every access needs
        // one tick more.
        const BLANK_PADS: [(u64, u64); 2] = [(1334, 2), (1344, 2)];
        const WITHOUT_SPRITES_PADS: [(u64, u64); 2] = [(1332, 2), (1342, 2)];
        const WITH_SPRITES_PADS: [(u64, u64); 3] = [(1330, 2), (1337, 1), (1348, 1)];
        let (table, pads, extra): (_, &[_], _) = match self {
            Self::Blank => (&BLANK, &BLANK_PADS, 0),
            Self::WithoutSprites => (&WITHOUT_SPRITES, &WITHOUT_SPRITES_PADS, 0),
            Self::WithSprites => (&WITH_SPRITES, &WITH_SPRITES_PADS, 1),
        };
        let next = |time: u64| time + table[(time % LINE_TICKS) as usize] as u64;

        let position = time % LINE_TICKS;
        // An access right behind another one ends a tick late
        let is_slot = |position: u64| table[(position % LINE_TICKS) as usize] == 0;
        let late = is_slot(position) && is_slot(position + LINE_TICKS - 6);

        let mut earliest = time + delay + extra + late as u64;
        let mut slot = next(earliest);
        if slot - time + position < pads[0].0 {
            return slot;
        }
        for (at, ticks) in pads {
            let distance = (at + LINE_TICKS - position - 1) % LINE_TICKS + 1;
            if time + distance <= slot {
                earliest += ticks;
                slot = next(earliest);
            }
        }
        slot
    }
}

/// Command codes: the upper half of R46
mod code {
    pub const POINT: u8 = 0x4;
    pub const PSET: u8 = 0x5;
    pub const SEARCH: u8 = 0x6;
    pub const LINE: u8 = 0x7;
    pub const LOGICAL_FILL: u8 = 0x8;
    pub const LOGICAL_MOVE: u8 = 0x9;
    pub const LOGICAL_TO_CPU: u8 = 0xA;
    pub const LOGICAL_FROM_CPU: u8 = 0xB;
    pub const FILL: u8 = 0xC;
    pub const MOVE: u8 = 0xD;
    pub const MOVE_Y: u8 = 0xE;
    pub const FROM_CPU: u8 = 0xF;
}

/// The registers R32-R46 and the state of the command
#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
pub(super) struct CommandEngine {
    source_x: u16,
    source_y: u16,
    destination_x: u16,
    destination_y: u16,
    count_x: u16,
    count_y: u16,
    pub color: u8,
    argument: u8,
    command: u8,

    /// CE in S2
    pub busy: bool,
    /// TR in S2: ready for the next byte to or from the CPU
    pub transfer_ready: bool,
    /// BD in S2: the search found something
    pub border_found: bool,
    /// The CPU has written a byte, or taken the last one
    transfer: bool,

    /// Position in the line of the source and the destination
    x: (u16, u16),
    /// Dots or bytes left in the line; steps done for a line
    left: u16,
    /// Distance to the next step in the minor direction of a line
    error: u16,

    /// When the next access takes place
    time: u64,
}

/// How the dots of a bitmap mode are stored
#[derive(Clone, Copy)]
struct Layout {
    /// Dots per line: 256 or 512
    width: u16,
    bits: u8,
    planar: bool,
}

impl Layout {
    fn of(mode: Mode) -> Option<Self> {
        let (width, bits, planar) = match mode {
            Mode::Graphic4 => (256, 4, false),
            Mode::Graphic5 => (512, 2, false),
            Mode::Graphic6 => (512, 4, true),
            Mode::Graphic7 => (256, 8, true),
            _ => return None,
        };
        Some(Self {
            width,
            bits,
            planar,
        })
    }

    fn dots_per_byte(self) -> u16 {
        8 / self.bits as u16
    }

    fn address(self, x: u16, y: u16) -> usize {
        let byte = (x & (self.width - 1)) / self.dots_per_byte();
        if self.planar {
            planar((y as usize & 0x1FF) << 8 | byte as usize)
        } else {
            (y as usize & 0x3FF) << 7 | byte as usize
        }
    }

    fn shift(self, x: u16) -> u8 {
        let dots = self.dots_per_byte();
        (dots - 1 - x % dots) as u8 * self.bits
    }

    fn mask(self) -> u8 {
        0xFF >> (8 - self.bits)
    }

    fn dot(self, vram: &[u8], x: u16, y: u16) -> u8 {
        vram[self.address(x, y) % VRAM_SIZE] >> self.shift(x) & self.mask()
    }

    fn set_dot(self, vram: &mut [u8], x: u16, y: u16, color: u8, operation: u8) {
        let (shift, mask) = (self.shift(x), self.mask());
        let cell = &mut vram[self.address(x, y) % VRAM_SIZE];
        let old = *cell >> shift & mask;
        // The upper operations leave the dot alone if the color is 0
        if operation & 0x08 != 0 && color == 0 {
            return;
        }
        let new = match operation & 0x07 {
            0 => color,
            1 => color & old,
            2 => color | old,
            3 => color ^ old,
            4 => !color & mask,
            _ => return,
        };
        *cell = *cell & !(mask << shift) | new << shift;
    }
}

impl CommandEngine {
    /// Write register R32-R46, given as 0-14. The engine must be up to date.
    pub fn write(&mut self, register: u8, value: u8, mode: Mode, now: u64, slots: Slots) {
        let set = |target: &mut u16, high: bool, mask: u8| {
            let [mut upper, mut lower] = target.to_be_bytes();
            if high {
                upper = value & mask;
            } else {
                lower = value;
            }
            *target = u16::from_be_bytes([upper, lower]);
        };
        let high = register & 1 != 0;
        match register {
            0 | 1 => set(&mut self.source_x, high, 1),
            2 | 3 => set(&mut self.source_y, high, 3),
            4 | 5 => set(&mut self.destination_x, high, 1),
            6 | 7 => set(&mut self.destination_y, high, 3),
            8 | 9 => set(&mut self.count_x, high, 3),
            10 | 11 => set(&mut self.count_y, high, 3),
            12 => {
                self.color = value;
                self.byte_transferred();
            }
            13 => self.argument = value,
            14 => {
                self.command = value;
                self.start(mode, now, slots);
            }
            _ => {}
        }
    }

    /// The CPU has written R44 or read S7
    pub fn byte_transferred(&mut self) {
        if !self.busy {
            self.transfer_ready = false;
        }
        self.transfer = true;
    }

    /// End the command, also when the display mode no longer allows it
    pub fn stop(&mut self) {
        self.busy = false;
        self.command = 0;
    }

    fn start(&mut self, mode: Mode, now: u64, slots: Slots) {
        let Some(layout) = Layout::of(mode) else {
            return self.stop();
        };
        self.busy = true;
        self.x = (self.source_x, self.destination_x);
        self.left = self.line_length(layout);
        // Time from the write of the command to its first access
        let delay = match self.command >> 4 {
            code::POINT => 63,
            code::PSET | code::LOGICAL_FILL => 88,
            code::SEARCH => {
                self.border_found = false;
                88
            }
            code::LINE => {
                self.left = 0;
                self.error = self.count_x.wrapping_sub(1) >> 1 & 0x3FF;
                112
            }
            code::LOGICAL_MOVE => 64,
            code::LOGICAL_TO_CPU => {
                self.transfer = true;
                self.transfer_ready = true;
                76
            }
            code::LOGICAL_FROM_CPU => {
                self.transfer_ready = true;
                88
            }
            code::FROM_CPU => {
                self.transfer_ready = true;
                112
            }
            code::FILL => 112,
            code::MOVE | code::MOVE_Y => 100,
            _ => return self.stop(),
        };
        self.time = slots.after(now, delay);
    }

    /// Dots or bytes in a line of the block, cut off at the edge of the screen
    fn line_length(&self, layout: Layout) -> u16 {
        let command = self.command >> 4;
        let unit = match command {
            code::FILL | code::MOVE | code::MOVE_Y | code::FROM_CPU => layout.dots_per_byte(),
            _ => 1,
        };
        let width = layout.width / unit;
        let (source, destination) = (self.source_x / unit, self.destination_x / unit);
        let (first, last) = match command {
            code::LOGICAL_MOVE | code::MOVE => (source.min(destination), source.max(destination)),
            code::LOGICAL_TO_CPU => (source, source),
            _ => (destination, destination),
        };
        if last >= width {
            return 1;
        }
        let count = match (command, self.count_x / unit) {
            (code::MOVE_Y, _) | (_, 0) => width,
            (_, count) => count,
        };
        count.min(if self.argument & ARG_LEFT != 0 {
            first + 1
        } else {
            width - last
        })
    }

    /// Do everything that happens before `until`
    pub fn run(&mut self, vram: &mut [u8], mode: Mode, slots: Slots, until: u64) {
        if !self.busy {
            return;
        }
        let Some(layout) = Layout::of(mode) else {
            return self.stop();
        };
        let operation = self.command & 0x0F;
        // Transfers wait for the CPU, not for the VRAM
        match self.command >> 4 {
            code::LOGICAL_TO_CPU if self.time < until && self.transfer => {
                self.transfer = false;
                self.color = self.read_dot(vram, layout, self.x.0, self.source_y);
                self.step(layout);
                return;
            }
            code::LOGICAL_FROM_CPU if self.transfer => {
                self.transfer = false;
                self.write_dot(vram, layout, self.color & layout.mask(), operation);
                self.step(layout);
                return;
            }
            code::FROM_CPU if self.transfer => {
                self.transfer = false;
                self.write_byte(vram, layout, self.color);
                self.step(layout);
                return;
            }
            code::LOGICAL_TO_CPU | code::LOGICAL_FROM_CPU | code::FROM_CPU => return,
            _ => {}
        }
        while self.busy && self.time < until {
            let time = self.time;
            let after = |delays: &[u64]| {
                let next = |time, &delay: &u64| slots.after(time, delay);
                delays.iter().fold(time, next)
            };
            // The delays are those from access to access. Some are longer when
            // the next access is in another line.
            self.time = match self.command >> 4 {
                code::POINT => {
                    self.color = self.read_dot(vram, layout, self.source_x, self.source_y);
                    self.stop();
                    time
                }
                code::PSET => {
                    self.write_dot(vram, layout, self.color & layout.mask(), operation);
                    self.stop();
                    time
                }
                code::SEARCH => {
                    self.search(vram, layout);
                    after(&[88])
                }
                code::LINE => {
                    self.write_dot(vram, layout, self.color & layout.mask(), operation);
                    let turned = self.step_line(layout);
                    after(&[24, if turned { 120 } else { 84 }])
                }
                code::LOGICAL_FILL => {
                    self.write_dot(vram, layout, self.color & layout.mask(), operation);
                    let new_line = self.step(layout);
                    after(&[24, if new_line { 130 } else { 72 }])
                }
                code::LOGICAL_MOVE => {
                    let color = self.read_dot(vram, layout, self.x.0, self.source_y);
                    self.write_dot(vram, layout, color, operation);
                    let new_line = self.step(layout);
                    after(&[32, 24, if new_line { 128 } else { 60 }])
                }
                code::FILL => {
                    self.write_byte(vram, layout, self.color);
                    let new_line = self.step(layout);
                    after(&[if new_line { 104 } else { 46 }])
                }
                code::MOVE => {
                    let byte = self.read_byte(vram, layout, self.x.0);
                    self.write_byte(vram, layout, byte);
                    let new_line = self.step(layout);
                    after(&[24, if new_line { 128 } else { 60 }])
                }
                _ => {
                    let byte = self.read_byte(vram, layout, self.x.1);
                    self.write_byte(vram, layout, byte);
                    let new_line = self.step(layout);
                    after(&[24, if new_line { 104 } else { 36 }])
                }
            };
        }
    }

    fn read_dot(&self, vram: &[u8], layout: Layout, x: u16, y: u16) -> u8 {
        if self.argument & ARG_SOURCE_EXPANSION != 0 {
            return layout.mask();
        }
        layout.dot(vram, x, y)
    }

    fn write_dot(&self, vram: &mut [u8], layout: Layout, color: u8, operation: u8) {
        if self.argument & ARG_DESTINATION_EXPANSION == 0 {
            let (x, y) = (self.x.1, self.destination_y);
            layout.set_dot(vram, x, y, color, operation);
        }
    }

    fn read_byte(&self, vram: &[u8], layout: Layout, x: u16) -> u8 {
        if self.argument & ARG_SOURCE_EXPANSION != 0 {
            return 0xFF;
        }
        vram[layout.address(x, self.source_y) % VRAM_SIZE]
    }

    fn write_byte(&self, vram: &mut [u8], layout: Layout, value: u8) {
        if self.argument & ARG_DESTINATION_EXPANSION == 0 {
            vram[layout.address(self.x.1, self.destination_y) % VRAM_SIZE] = value;
        }
    }

    /// Move `value` one unit in the direction of an argument bit
    fn moved(&self, value: u16, unit: u16, direction: u8) -> u16 {
        if self.argument & direction != 0 {
            value.wrapping_sub(unit)
        } else {
            value.wrapping_add(unit)
        }
    }

    /// Go to the next dot or byte of a block. Returns true if it is in another line.
    fn step(&mut self, layout: Layout) -> bool {
        let command = self.command >> 4;
        let unit = match command {
            code::FILL | code::MOVE | code::MOVE_Y | code::FROM_CPU => layout.dots_per_byte(),
            _ => 1,
        };
        self.left = self.left.saturating_sub(1);
        if self.left != 0 {
            self.x.0 = self.moved(self.x.0, unit, ARG_LEFT);
            self.x.1 = self.moved(self.x.1, unit, ARG_LEFT);
            return false;
        }

        // The registers follow the lines, so that a program can go on where a
        // command ended
        let uses_source = matches!(
            command,
            code::LOGICAL_MOVE | code::MOVE | code::MOVE_Y | code::LOGICAL_TO_CPU
        );
        let uses_destination = command != code::LOGICAL_TO_CPU;
        // Above the screen the command ends; below it, it goes on at the top
        let at_top = self.argument & ARG_UP != 0
            && (uses_source && self.source_y == 0 || uses_destination && self.destination_y == 0);
        if uses_source {
            self.source_y = self.moved(self.source_y, 1, ARG_UP) & 0x3FF;
        }
        if uses_destination {
            self.destination_y = self.moved(self.destination_y, 1, ARG_UP) & 0x3FF;
        }
        self.count_y = self.count_y.wrapping_sub(1) & 0x3FF;
        self.x = (self.source_x, self.destination_x);
        self.left = self.line_length(layout);
        if self.count_y == 0 || at_top {
            self.stop();
        }
        true
    }

    /// Go to the next dot of a line. Returns true if it also moved in the minor
    /// direction.
    fn step_line(&mut self, layout: Layout) -> bool {
        let last = self.left == self.count_x;
        self.left += 1;
        let turn = self.error < self.count_y;
        let mut above = false;
        let mut move_y = |engine: &mut Self| {
            above = engine.argument & ARG_UP != 0 && engine.destination_y == 0;
            engine.destination_y = engine.moved(engine.destination_y, 1, ARG_UP) & 0x3FF;
        };
        let done;
        if self.argument & ARG_MAJOR_Y == 0 {
            self.x.1 = self.moved(self.x.1, 1, ARG_LEFT);
            done = last || self.x.1 & layout.width != 0;
            if !done && turn {
                move_y(self);
            }
        } else {
            move_y(self);
            if turn {
                self.x.1 = self.moved(self.x.1, 1, ARG_LEFT);
            }
            done = last || self.x.1 & layout.width != 0;
        }
        if turn {
            self.error += self.count_x;
        }
        self.error = self.error.wrapping_sub(self.count_y) & 0x3FF;
        if done || above {
            self.stop();
        }
        turn
    }

    fn search(&mut self, vram: &[u8], layout: Layout) {
        let dot = self.read_dot(vram, layout, self.x.0, self.source_y);
        let equal = dot == self.color & layout.mask();
        // EQ looks for a dot of another color
        if equal != (self.argument & ARG_EQUAL != 0) {
            self.border_found = true;
            return self.stop();
        }
        let next = self.moved(self.x.0, 1, ARG_LEFT);
        if next & layout.width != 0 {
            return self.stop();
        }
        self.x.0 = next;
    }

    /// Where the search is, for S8 and S9
    pub fn border_x(&self) -> u16 {
        self.x.0
    }
}

//! The instructions

use crate::variant::{Chip8Mode, IndexStep};
use crate::{
    Chip8System, BIG_DIGIT_HEIGHT, BIG_FONT_START, DIGIT_HEIGHT, PROGRAM_START, STACK_SIZE,
};
use emu_core::breakpoints::BreakpointType::{self, Read, Write};
use emu_core::logging::{log, LogCategory, LogLevel};

/// Where the machine code of the two-page interpreter ends and the program starts
const HIRES_PROGRAM_START: u16 = 0x2C0;

/// What a program waits for before it goes on
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub(crate) enum KeyWait {
    /// FX0A waits for any key to be pressed
    Press { register: u8 },
    /// ... and then for this key to be released
    Release { register: u8, key: u8 },
}

/// The interpreter that the first extension used by a program came with
fn needed_mode(opcode: u16) -> Option<Chip8Mode> {
    match opcode {
        0x00C1..=0x00CF | 0x00FB..=0x00FF => Some(Chip8Mode::SuperChip),
        0x00D1..=0x00DF | 0xF000 | 0xF002 => Some(Chip8Mode::XoChip),
        _ => match (opcode >> 12, opcode & 0xFF) {
            (0xF, 0x30 | 0x75 | 0x85) => Some(Chip8Mode::SuperChip),
            (0xF, 0x01 | 0x3A) => Some(Chip8Mode::XoChip),
            (0x5, _) if matches!(opcode & 0xF, 2 | 3) => Some(Chip8Mode::XoChip),
            _ => None,
        },
    }
}

impl Chip8System {
    /// Addresses wrap at the end of memory, whose size is a power of two
    fn address_mask(&self) -> u16 {
        (self.memory.len() - 1) as u16
    }

    fn read(&self, address: u16, offset: usize) -> u8 {
        self.memory[(address as usize + offset) & (self.memory.len() - 1)]
    }

    fn write(&mut self, address: u16, offset: usize, value: u8) {
        let mask = self.memory.len() - 1;
        self.memory[(address as usize + offset) & mask] = value;
    }

    /// Look at the breakpoints for `size` bytes of data from `address`.
    fn watch(&mut self, kind: BreakpointType, address: u16, size: usize) {
        if self.breakpoint_manager.watches_data() {
            let mask = self.address_mask().into();
            let manager = &mut self.breakpoint_manager;
            if let Some(hit) = manager.find_data(kind, address.into(), size as u32, mask) {
                manager.hit_data(hit);
            }
        }
    }

    fn opcode_at(&self, address: u16) -> u16 {
        u16::from_be_bytes([self.read(address, 0), self.read(address, 1)])
    }

    fn advance_pc(&mut self) {
        self.pc = self.pc.wrapping_add(2) & self.address_mask();
    }

    /// Skip the next instruction. XO-CHIP has one of four bytes.
    fn skip_if(&mut self, condition: bool) {
        if condition {
            if self.mode == Chip8Mode::XoChip && self.opcode_at(self.pc) == 0xF000 {
                self.advance_pc();
            }
            self.advance_pc();
        }
    }

    fn is_key_down(&self, key: u8) -> bool {
        self.keys[key as usize & 0xF]
    }

    /// Next step of a xorshift generator
    pub(crate) fn next_random(&mut self) -> u8 {
        self.random ^= self.random << 13;
        self.random ^= self.random >> 17;
        self.random ^= self.random << 5;
        (self.random >> 8) as u8
    }

    /// Set VX to a result and VF to a flag. VF is written last, so it holds the
    /// flag also when X is F.
    fn set_with_flag(&mut self, x: usize, result: u8, flag: bool) {
        self.v[x] = result;
        self.v[0xF] = flag as u8;
    }

    fn keep_waiting(&mut self, wait: KeyWait) {
        match wait {
            KeyWait::Press { register } => {
                if let Some(key) = self.keys.iter().position(|&down| down) {
                    let key = key as u8;
                    self.key_wait = Some(KeyWait::Release { register, key });
                }
            }
            KeyWait::Release { register, key } => {
                if !self.is_key_down(key) {
                    self.v[register as usize & 0xF] = key;
                    self.key_wait = None;
                }
            }
        }
    }

    /// Execute one instruction. Returns whether the program has more to do in
    /// this frame.
    pub(crate) fn execute_instruction(&mut self) -> bool {
        if let Some(wait) = self.key_wait {
            self.keep_waiting(wait);
            return self.key_wait.is_none();
        }
        if self.halted {
            return false;
        }

        let opcode = self.opcode_at(self.pc);
        let address = self.pc;
        self.advance_pc();
        log(LogCategory::CPU, LogLevel::Trace, || {
            format!("CHIP-8: {address:04X}: {opcode:04X} I={:04X}", self.i)
        });

        if let Some(mode) = needed_mode(opcode) {
            let enough = match mode {
                Chip8Mode::XoChip => self.mode == Chip8Mode::XoChip,
                _ => self.mode.has_super_chip(),
            };
            if !enough {
                if self.chosen_mode.is_some() {
                    return true; // Unknown to the interpreter the user chose
                }
                self.upgrade(mode);
            }
        }

        let nnn = opcode & 0x0FFF;
        let nn = opcode as u8;
        let n = nn & 0xF;
        let x = (opcode >> 8) as usize & 0xF;
        let y = (opcode >> 4) as usize & 0xF;
        let (vx, vy) = (self.v[x], self.v[y]);

        match (opcode >> 12, nn) {
            (0x0, _) => self.execute_system(opcode),
            (0x1, _) => {
                self.pc = if self.mode == Chip8Mode::Chip8Hires
                    && address == PROGRAM_START as u16
                    && nnn == 0x260
                    && self.opcode_at(0x260) == 0x02AC
                {
                    // The interpreter patches itself with machine code first
                    HIRES_PROGRAM_START
                } else {
                    nnn
                };
                // A jump to itself is how programs end
                return self.pc != address;
            }
            (0x2, _) => {
                // The seventeenth nested call overwrites the oldest return address
                let level = self.sp as usize % STACK_SIZE;
                self.stack[level] = self.pc;
                self.sp = level as u8 + 1;
                self.pc = nnn;
            }
            (0x3, _) => self.skip_if(vx == nn),
            (0x4, _) => self.skip_if(vx != nn),
            (0x5, _) => match n {
                0x0 => self.skip_if(vx == vy),
                0x2 | 0x3 => {
                    // A range of registers, in either direction. I stays.
                    let count = x.abs_diff(y);
                    self.watch(if n == 0x2 { Write } else { Read }, self.i, count + 1);
                    for offset in 0..=count {
                        let register = if x <= y { x + offset } else { x - offset };
                        if n == 0x2 {
                            self.write(self.i, offset, self.v[register]);
                        } else {
                            self.v[register] = self.read(self.i, offset);
                        }
                    }
                }
                _ => {}
            },
            (0x6, _) => self.v[x] = nn,
            (0x7, _) => self.v[x] = vx.wrapping_add(nn),
            (0x8, _) => self.execute_arithmetic(x, n, vx, vy),
            (0x9, _) if n == 0 => self.skip_if(vx != vy),
            (0xA, _) => self.i = nnn,
            (0xB, _) => {
                let offset = self.v[if self.quirks.jump_with_vx { x } else { 0 }];
                self.pc = (nnn + offset as u16) & self.address_mask();
            }
            (0xC, _) => self.v[x] = self.next_random() & nn,
            (0xD, _) => {
                self.draw_sprite(vx, vy, n);
                let low_res_waits = self.mode == Chip8Mode::SuperChip11 && !self.is_high_res();
                return !(self.quirks.wait_for_vblank || low_res_waits);
            }
            (0xE, 0x9E) => self.skip_if(self.is_key_down(vx)),
            (0xE, 0xA1) => self.skip_if(!self.is_key_down(vx)),
            (0xF, _) => return self.execute_misc(x, nn),
            _ => {}
        }
        true
    }

    /// The instructions 0NNN. Those that are not known called machine code.
    fn execute_system(&mut self, opcode: u16) {
        // Half as far in the low resolution of SUPER-CHIP 1.1, which counted
        // the pixels of the high resolution
        let halved = self.mode == Chip8Mode::SuperChip11 && !self.is_high_res();
        let distance = |n: u16| (if halved { n / 2 } else { n }) as isize;
        let planes = self.planes;
        match opcode {
            0x00C0..=0x00CF => self.display.scroll(planes, 0, distance(opcode & 0xF)),
            0x00D0..=0x00DF => self.display.scroll(planes, 0, -distance(opcode & 0xF)),
            0x00E0 => self.display.clear(planes),
            0x00EE => {
                // Without a call before it, the stack wraps around
                self.sp = self.sp.checked_sub(1).unwrap_or(STACK_SIZE as u8 - 1);
                self.pc = self.stack[self.sp as usize] & self.address_mask();
            }
            0x00FB => self.display.scroll(planes, distance(4), 0),
            0x00FC => self.display.scroll(planes, -distance(4), 0),
            0x00FD => self.halted = true,
            0x00FE => self.set_high_res(false),
            0x00FF => self.set_high_res(true),
            0x0230 if self.mode == Chip8Mode::Chip8Hires => self.display.clear(planes),
            _ => log(LogCategory::Stubs, LogLevel::Debug, || {
                format!("CHIP-8: machine code at {opcode:03X} is not run")
            }),
        }
    }

    fn execute_arithmetic(&mut self, x: usize, operation: u8, vx: u8, vy: u8) {
        let shifted = if self.quirks.shift_in_place { vx } else { vy };
        match operation {
            0x0 => self.v[x] = vy,
            0x1..=0x3 => {
                self.v[x] = match operation {
                    0x1 => vx | vy,
                    0x2 => vx & vy,
                    _ => vx ^ vy,
                };
                if self.quirks.logic_clears_vf {
                    self.v[0xF] = 0;
                }
            }
            0x4 => {
                let (sum, carry) = vx.overflowing_add(vy);
                self.set_with_flag(x, sum, carry);
            }
            0x5 => self.set_with_flag(x, vx.wrapping_sub(vy), vx >= vy),
            0x6 => self.set_with_flag(x, shifted >> 1, shifted & 1 != 0),
            0x7 => self.set_with_flag(x, vy.wrapping_sub(vx), vy >= vx),
            0xE => self.set_with_flag(x, shifted << 1, shifted & 0x80 != 0),
            _ => {}
        }
    }

    /// The instructions FXNN. Returns whether the program has more to do in this
    /// frame.
    fn execute_misc(&mut self, x: usize, nn: u8) -> bool {
        let vx = self.v[x];
        match nn {
            0x00 if x == 0 => {
                self.i = self.opcode_at(self.pc);
                self.advance_pc();
            }
            0x01 => self.planes = x as u8 & 3,
            0x02 if x == 0 => {
                self.watch(Read, self.i, 16);
                let pattern = std::array::from_fn(|offset| self.read(self.i, offset));
                self.sound.set_pattern(pattern);
            }
            0x07 => self.v[x] = self.delay_timer,
            0x0A => {
                let register = x as u8;
                self.key_wait = Some(KeyWait::Press { register });
                return false;
            }
            0x15 => self.delay_timer = vx,
            0x18 => self.sound_timer = vx,
            0x1E => self.i = self.i.wrapping_add(vx as u16),
            0x29 => self.i = (vx as u16 & 0xF) * DIGIT_HEIGHT as u16,
            0x30 => {
                self.i = BIG_FONT_START as u16 + (vx as u16 & 0xF) * BIG_DIGIT_HEIGHT as u16;
            }
            0x33 => {
                self.watch(Write, self.i, 3);
                for (offset, digit) in [vx / 100, vx / 10 % 10, vx % 10].into_iter().enumerate() {
                    self.write(self.i, offset, digit);
                }
            }
            0x3A => self.sound.set_pitch(vx),
            0x55 | 0x65 => {
                self.watch(if nn == 0x55 { Write } else { Read }, self.i, x + 1);
                for register in 0..=x {
                    if nn == 0x55 {
                        self.write(self.i, register, self.v[register]);
                    } else {
                        self.v[register] = self.read(self.i, register);
                    }
                }
                let step = match self.quirks.index_after_transfer {
                    IndexStep::PastEnd => x as u16 + 1,
                    IndexStep::AtEnd => x as u16,
                    IndexStep::Unchanged => 0,
                };
                self.i = self.i.wrapping_add(step);
            }
            0x75 => self.flags[..=x].copy_from_slice(&self.v[..=x]),
            0x85 => self.v[..=x].copy_from_slice(&self.flags[..=x]),
            _ => {}
        }
        true
    }

    /// Draw a sprite of `height` rows of 8 pixels, or of 16x16 pixels if
    /// `height` is 0, from the address in I. With two planes selected, the
    /// second one's sprite follows the first one's.
    fn draw_sprite(&mut self, x: u8, y: u8, height: u8) {
        let high_res = self.is_high_res();
        // SUPER-CHIP 1.1 drew big sprites only half as wide in low resolution
        let (width, height) = match height {
            0 if !self.mode.has_super_chip() => return,
            0 if self.mode == Chip8Mode::SuperChip11 && !high_res => (8, 16),
            0 => (16, 16),
            _ => (8, height as usize),
        };
        let row_bytes = width / 8;
        let mut address = self.i;
        let mut rows_hit = 0;
        let planes = self.planes;
        for plane in (0..2).filter(|plane| planes & (1 << plane) != 0) {
            self.watch(Read, address, height * row_bytes);
            let rows: [u16; 16] = std::array::from_fn(|row| {
                let first = self.read(address, row * row_bytes);
                let second = self.read(address, row * row_bytes + 1);
                let second = if width == 16 { second } else { 0 };
                u16::from_be_bytes([first, second])
            });
            let rows = rows.into_iter().take(height);
            let wrap = self.quirks.wrap_sprites;
            rows_hit += self.display.draw(plane, (x, y), width, rows, wrap);
            address = address.wrapping_add((height * row_bytes) as u16);
        }
        self.v[0xF] = if self.mode == Chip8Mode::SuperChip11 && high_res {
            // The number of rows that hit something or are below the screen
            let bottom = y as usize % 64 + height;
            rows_hit + bottom.saturating_sub(64) as u8
        } else {
            (rows_hit > 0) as u8
        };
    }
}

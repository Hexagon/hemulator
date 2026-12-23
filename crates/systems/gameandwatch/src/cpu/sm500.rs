//! SM500 and SM5A instruction decoder.
//!
//! These chips have no LCD RAM. The program shifts segment patterns into the
//! W' register and transfers them to the W latch; the LCD shows both.

use super::{Model, Pins, Sm5xx};

/// Digit patterns for the DTW instruction. The first half is used while the
/// CN flag is clear.
const DIGITS: [u8; 32] = [
    0xE, 0x0, 0xC, 0x8, 0x2, 0xA, 0xE, 0x2, 0xE, 0xA, 0x0, 0x0, 0x2, 0xA, 0x2, 0x2, //
    0xB, 0x9, 0x7, 0xF, 0xD, 0xE, 0xE, 0xB, 0xF, 0xF, 0x4, 0x0, 0xD, 0xE, 0x4, 0x0,
];

impl Sm5xx {
    /// Execute `self.op` and return the extra machine cycles it takes.
    pub(super) fn execute_sm500<P: Pins>(&mut self, pins: &P) -> u32 {
        let sm5a = self.model == Model::Sm5a;
        let last = self.model.o_groups() - 1;
        match self.op as u8 {
            0x00 => {}
            0x01 => {
                // ATR
                self.r = self.acc;
                self.clock_sound();
            }
            0x02 if sm5a => self.bm |= 4, // SBM
            0x03 => self.bp = self.acc,
            0x04..=0x07 => self.op_rm(),
            0x08 => self.op_add(),
            0x09 => self.op_add11(),
            0x0A => self.op_coma(),
            0x0B => self.op_exbla(),
            0x0C..=0x0F => self.op_sm(),
            0x10..=0x13 => self.op_exc(),
            0x14..=0x17 => self.op_exci(),
            0x18..=0x1B => self.op_lda(),
            0x1C..=0x1F => self.op_excd(),
            0x20..=0x2F => self.op_lax(),
            0x30 if !sm5a => {} // ATS: S is not bonded out on known boards
            0x30..=0x3F => self.op_adx(),
            0x40..=0x4F => {
                // LB x
                self.bm = self.op_bits(3);
                let low = self.op_bits(0xF) >> 2;
                self.bl = low | if low != 0 { 8 } else { 0 };
            }
            0x50 => self.skip = pins.read_ba(),
            0x51 => self.skip = pins.read_b(),
            0x52 => self.skip = !self.carry,
            0x53 => self.op_tam(),
            0x54..=0x57 => self.op_tmi(),
            0x58 => self.op_tis(),
            0x59 => self.o[last - 1..=last].copy_from_slice(&self.ox[last - 1..=last]), // PTW
            0x5A => self.skip = self.acc == 0,
            0x5B => self.skip = self.acc == self.bl,
            0x5C => self.o = self.ox, // TW
            0x5D => {
                // DTW
                let digit = self.digit();
                self.shift_lcd(digit);
            }
            0x5E => {
                self.op = self.op << 8 | u16::from(self.param);
                match self.param {
                    0x00 => self.halted = true, // CEND
                    0x04 => self.op_dta(),
                    _ => self.note_undefined(),
                }
            }
            0x5F => self.op_lbl(),
            0x60 => self.bp ^= 8, // COMCN
            0x61 => {
                // PDTW
                self.ox[last - 1] = self.ox[last];
                self.ox[last] = self.digit();
            }
            0x62 => self.shift_lcd(self.acc & 7), // WR
            0x63 => self.shift_lcd(self.acc | 8), // WS
            0x64 => self.op_incb(),
            0x65 => self.op_idiv(),
            0x66 => self.carry = false,
            0x67 => self.carry = true,
            0x68 => {
                // RMF
                self.mx = 0;
                self.acc = 0;
            }
            0x69 => self.mx = 1, // SMF
            0x6A => self.acc = self.read_k(pins),
            0x6B if sm5a => self.bm &= !4, // RBM
            0x6C => self.op_decb(),
            0x6D => self.cb ^= 1, // COMCB
            0x6E => {
                self.pop_stack();
                self.rsub = false;
            }
            0x6F => self.op_rtn1(),
            0x70..=0x7F => {
                // SSR x: preload the page for the next TR or TRS
                self.stack[0] = (self.stack[0] & !0x3C0) | u16::from(self.op_bits(0xF)) << 6;
            }
            0x80..=0xBF => self.op_tr(),
            0xC0..=0xFF => self.op_trs(),
            _ => self.note_undefined(),
        }
        0
    }

    fn stack_page(&self) -> u8 {
        (self.stack[0] >> 6) as u8 & 0xF
    }

    fn digit(&self) -> u8 {
        let cn = self.bp >> 3 & 1;
        DIGITS[usize::from(cn << 4 | self.acc)] | (!cn & self.mx)
    }

    fn shift_lcd(&mut self, value: u8) {
        let groups = self.model.o_groups();
        self.ox.copy_within(1..groups, 0);
        self.ox[groups - 1] = value;
    }

    /// TR x: jump. Outside a subroutine it goes to the page set by SSR.
    fn op_tr(&mut self) {
        let step = self.op_bits(0x3F);
        if self.rsub {
            self.pc = (self.pc & !0x3F) | u16::from(step);
        } else {
            self.branch(self.cb, self.stack_page(), step);
        }
    }

    /// TRS x: call a subroutine, or jump within the subroutine pages when
    /// already in one.
    fn op_trs(&mut self) {
        if self.rsub {
            let op = self.op;
            self.pc = (self.pc & !0xFF) | (op << 2 & 0xC0) | (op & 0xF);
            return;
        }
        self.rsub = true;
        let page = self.stack_page();
        let step = self.op_bits(0x3F);
        self.push_stack();
        if self.prev_op & 0xF0 == 0x70 {
            // Right after SSR this is a long call
            self.branch(self.cb, page, step);
        } else {
            self.branch(u8::from(self.model == Model::Sm5a), 0, step);
        }
    }
}

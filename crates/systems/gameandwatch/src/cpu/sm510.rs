//! SM510 instruction decoder, and the instructions it shares with the SM511.

use super::{Pins, Sm5xx};

impl Sm5xx {
    /// Execute `self.op` and return the extra machine cycles it takes.
    pub(super) fn execute_sm510<P: Pins>(&mut self, pins: &P) -> u32 {
        let mut extra = 0;
        match self.op as u8 {
            0x00 => {}
            0x01 => self.bp = self.acc,
            0x02 => {} // SBM: handled below
            0x03 => self.op_atpl(),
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
            0x30..=0x3F => self.op_adx(),
            0x40..=0x4F => self.op_lb(),
            0x51 => self.skip = pins.read_b(),
            0x52 => self.skip = !self.carry,
            0x53 => self.op_tam(),
            0x54..=0x57 => self.op_tmi(),
            0x58 => self.op_tis(),
            0x59 => self.l = self.acc,
            0x5A => self.skip = self.acc == 0,
            0x5B => self.skip = self.acc == self.bl,
            0x5D => self.halted = true,
            0x5E => self.skip = pins.read_ba(),
            0x5F => self.op_lbl(),
            0x60 => self.y = self.acc,
            0x61 => {
                // ATR
                self.r = self.acc;
                self.clock_sound();
            }
            // W is wired straight to the S pins
            0x62 | 0x63 => {
                self.shift_w();
                self.s_out = self.w;
            }
            0x64 => self.op_incb(),
            0x65 => self.op_idiv(),
            0x66 => self.carry = false,
            0x67 => self.carry = true,
            0x68 => self.skip = self.div & 0x4000 != 0, // TF1
            0x69 => self.skip = self.div & 0x0800 != 0, // TF4
            0x6A => self.acc = self.read_k(pins),
            0x6B => self.op_rot(),
            0x6C => self.op_decb(),
            0x6D => self.bc = self.carry,
            0x6E => self.pop_stack(),
            0x6F => self.op_rtn1(),
            0x70..=0x7B => self.op_tl(),
            0x7C..=0x7F => self.op_tml(),
            0x80..=0xBF => self.op_t(),
            0xC0..=0xFF => {
                self.op_tm();
                extra = 1;
            }
            _ => self.note_undefined(),
        }
        self.bm_high = if self.op == 0x02 { 0x40 } else { 0 };
        extra
    }

    /// LB x: load BM and BL from a packed nibble.
    pub(super) fn op_lb(&mut self) {
        self.bm = (self.bm & 4) | self.op_bits(3);
        let low = self.op_bits(0xF) >> 2;
        self.bl = low | if low != 0 { 0xC } else { 0 };
    }

    /// ATPL: load the low four bits of the program counter from ACC.
    pub(super) fn op_atpl(&mut self) {
        self.pc = (self.prev_pc & !0xF) | u16::from(self.acc);
    }

    /// ROT: rotate ACC right through carry.
    pub(super) fn op_rot(&mut self) {
        let carry_out = self.acc & 1 != 0;
        self.acc = self.acc >> 1 | u8::from(self.carry) << 3;
        self.carry = carry_out;
    }

    /// WR/WS: shift a 0 (WR) or 1 (WS) into the W register.
    pub(super) fn shift_w(&mut self) {
        self.w = self.w << 1 | self.op_bits(1);
    }

    /// T xy: jump within the page.
    pub(super) fn op_t(&mut self) {
        self.pc = (self.pc & !0x3F) | u16::from(self.op_bits(0x3F));
    }

    /// TL xyz: long jump.
    pub(super) fn op_tl(&mut self) {
        self.branch(self.param >> 6, self.op_bits(0xF), self.param);
    }

    /// TML xyz: long call.
    pub(super) fn op_tml(&mut self) {
        self.push_stack();
        self.branch(self.param >> 6, self.op_bits(3), self.param);
    }

    /// TM x: call through the pointer table in page 0.
    pub(super) fn op_tm(&mut self) {
        self.push_stack();
        let pointer = self.read_rom(u16::from(self.op_bits(0x3F)));
        self.branch(pointer >> 6, 4, pointer);
    }
}

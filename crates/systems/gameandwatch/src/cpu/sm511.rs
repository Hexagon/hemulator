//! SM511 and SM512 instruction decoder.

use super::{Pins, Sm5xx};

impl Sm5xx {
    /// Execute `self.op` and return the extra machine cycles it takes.
    pub(super) fn execute_sm511<P: Pins>(&mut self, pins: &P) -> u32 {
        let mut extra = 0;
        match self.op as u8 {
            0x00 => self.op_rot(),
            0x01 => self.op_dta(),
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
            0x50 => self.acc = self.read_k(pins),
            0x51 => self.skip = pins.read_b(),
            0x52 => self.skip = !self.carry,
            0x53 => self.op_tam(),
            0x54..=0x57 => self.op_tmi(),
            0x58 => self.op_tis(),
            0x59 => self.l = self.acc,
            0x5A => self.skip = self.acc == 0,
            0x5B => self.skip = self.acc == self.bl,
            0x5C => self.x = self.acc,
            0x5D => self.halted = true,
            0x5E => self.skip = pins.read_ba(),
            0x5F => self.op_lbl(),
            0x60 => self.execute_sm511_extended(),
            0x61 => {
                // PRE: preset the melody ROM pointer
                self.melody_address = self.param;
                self.melody_step_count = 0;
            }
            0x62 | 0x63 => self.shift_w(),
            0x64 => self.op_incb(),
            0x65 => self.op_idiv(),
            0x66 => self.carry = false,
            0x67 => self.carry = true,
            0x68..=0x6B => self.op_tml(),
            0x6C => self.op_decb(),
            0x6D => self.s_out = self.w, // PTW
            0x6E => self.pop_stack(),
            0x6F => self.op_rtn1(),
            0x70..=0x7F => self.op_tl(),
            0x80..=0xBF => self.op_t(),
            0xC0..=0xFF => {
                self.op_tm();
                extra = 1;
            }
        }
        self.bm_high = if self.op == 0x02 { 0x40 } else { 0 };
        extra
    }

    fn execute_sm511_extended(&mut self) {
        self.op = self.op << 8 | u16::from(self.param);
        match self.param {
            0x30 => self.melody_rd &= !1, // RME
            0x31 => self.melody_rd |= 1,  // SME
            0x32 => {
                // TMEL: skip if the melody reached its end
                self.skip = self.melody_rd & 2 != 0;
                self.melody_rd &= !2;
            }
            0x33 => self.y = self.acc,    // ATFC
            0x34 => self.bc = self.carry, // BDC
            0x35 => self.bp = self.acc,   // ATBP
            0x36 => self.clock_div = 2,   // CLKHI
            0x37 => self.clock_div = 4,   // CLKLO
            _ => self.note_undefined(),
        }
    }
}

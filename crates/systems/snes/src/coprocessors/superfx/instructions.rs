//! GSU instruction set.
//!
//! Opcodes are modified by the ALT1/ALT2 prefixes and by the B flag set by
//! WITH. Semantics and flag behaviour follow the ares GSU core (ISC licence).

use super::registers::sfr;
use super::SuperFx;

impl SuperFx {
    /// Execute one opcode (already taken from the pipeline).
    pub(super) fn instruction(&mut self, opcode: u8) {
        let n = (opcode & 0x0F) as usize;
        match opcode {
            0x00 => self.op_stop(),
            0x01 => self.regs.reset_prefix(),
            0x02 => self.op_cache(),
            0x03 => self.op_lsr(),
            0x04 => self.op_rol(),
            0x05 => self.op_branch(true),
            0x06 => self.op_branch(self.regs.flag(sfr::S) == self.regs.flag(sfr::OV)), // BGE
            0x07 => self.op_branch(self.regs.flag(sfr::S) != self.regs.flag(sfr::OV)), // BLT
            0x08 => self.op_branch(!self.regs.flag(sfr::Z)),
            0x09 => self.op_branch(self.regs.flag(sfr::Z)),
            0x0A => self.op_branch(!self.regs.flag(sfr::S)),
            0x0B => self.op_branch(self.regs.flag(sfr::S)),
            0x0C => self.op_branch(!self.regs.flag(sfr::CY)),
            0x0D => self.op_branch(self.regs.flag(sfr::CY)),
            0x0E => self.op_branch(!self.regs.flag(sfr::OV)),
            0x0F => self.op_branch(self.regs.flag(sfr::OV)),
            0x10..=0x1F => self.op_to_move(n),
            0x20..=0x2F => self.op_with(n),
            0x30..=0x3B => self.op_store(n),
            0x3C => self.op_loop(),
            0x3D => self.op_alt(sfr::ALT1),
            0x3E => self.op_alt(sfr::ALT2),
            0x3F => self.op_alt(sfr::ALT1 | sfr::ALT2),
            0x40..=0x4B => self.op_load(n),
            0x4C => self.op_plot_rpix(),
            0x4D => self.op_swap(),
            0x4E => self.op_color_cmode(),
            0x4F => self.op_not(),
            0x50..=0x5F => self.op_add_adc(n),
            0x60..=0x6F => self.op_sub_sbc_cmp(n),
            0x70 => self.op_merge(),
            0x71..=0x7F => self.op_and_bic(n),
            0x80..=0x8F => self.op_mult_umult(n),
            0x90 => self.op_sbk(),
            0x91..=0x94 => self.op_link(n as u16),
            0x95 => self.op_sex(),
            0x96 => self.op_asr_div2(),
            0x97 => self.op_ror(),
            0x98..=0x9D => self.op_jmp_ljmp(n),
            0x9E => self.op_lob(),
            0x9F => self.op_fmult_lmult(),
            0xA0..=0xAF => self.op_ibt_lms_sms(n),
            0xB0..=0xBF => self.op_from_moves(n),
            0xC0 => self.op_hib(),
            0xC1..=0xCF => self.op_or_xor(n),
            0xD0..=0xDE => self.op_inc(n),
            0xDF => self.op_getc_ramb_romb(),
            0xE0..=0xEE => self.op_dec(n),
            0xEF => self.op_getb(),
            0xF0..=0xFF => self.op_iwt_lm_sm(n),
        }
    }

    #[inline]
    fn alt1(&self) -> bool {
        self.regs.flag(sfr::ALT1)
    }

    #[inline]
    fn alt2(&self) -> bool {
        self.regs.flag(sfr::ALT2)
    }

    fn op_stop(&mut self) {
        if !self.regs.cfgr.irq {
            self.regs.set_flag(sfr::IRQ, true);
            self.irq_line = true;
        }
        self.regs.set_flag(sfr::G, false);
        self.regs.pipeline = 0x01; // NOP
        self.regs.reset_prefix();
    }

    fn op_cache(&mut self) {
        let base = self.regs.r[15] & 0xFFF0;
        if self.regs.cbr != base {
            self.regs.cbr = base;
            self.flush_cache();
        }
        self.regs.reset_prefix();
    }

    fn op_lsr(&mut self) {
        let sr = self.regs.sr();
        self.regs.set_flag(sfr::CY, sr & 1 != 0);
        let r = sr >> 1;
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_rol(&mut self) {
        let sr = self.regs.sr();
        let r = (sr << 1) | self.regs.flag(sfr::CY) as u16;
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.set_flag(sfr::CY, sr & 0x8000 != 0);
        self.regs.reset_prefix();
    }

    /// Branches leave the prefix state alone; the byte after the
    /// displacement (delay slot) always executes.
    fn op_branch(&mut self, take: bool) {
        let displacement = self.pipe() as i8;
        if take {
            let target = self.regs.r[15].wrapping_add(displacement as u16);
            self.regs.set_r(15, target);
        }
    }

    fn op_to_move(&mut self, n: usize) {
        if !self.regs.flag(sfr::B) {
            self.regs.dreg = n;
        } else {
            let v = self.regs.sr();
            self.regs.set_r(n, v);
            self.regs.reset_prefix();
        }
    }

    fn op_with(&mut self, n: usize) {
        self.regs.sreg = n;
        self.regs.dreg = n;
        self.regs.set_flag(sfr::B, true);
    }

    fn op_store(&mut self, n: usize) {
        self.regs.ramaddr = self.regs.r[n];
        let sr = self.regs.sr();
        self.write_ram_buffer(self.regs.ramaddr, sr as u8);
        if !self.alt1() {
            self.write_ram_buffer(self.regs.ramaddr ^ 1, (sr >> 8) as u8);
        }
        self.regs.reset_prefix();
    }

    fn op_loop(&mut self) {
        let r12 = self.regs.r[12].wrapping_sub(1);
        self.regs.set_r(12, r12);
        self.regs.set_sz(r12);
        if r12 != 0 {
            self.regs.set_r(15, self.regs.r[13]);
        }
        self.regs.reset_prefix();
    }

    fn op_alt(&mut self, mask: u16) {
        self.regs.set_flag(sfr::B, false);
        self.regs.sfr |= mask;
    }

    fn op_load(&mut self, n: usize) {
        self.regs.ramaddr = self.regs.r[n];
        let mut v = self.read_ram_buffer(self.regs.ramaddr) as u16;
        if !self.alt1() {
            v |= (self.read_ram_buffer(self.regs.ramaddr ^ 1) as u16) << 8;
        }
        self.regs.set_dr(v);
        self.regs.reset_prefix();
    }

    fn op_plot_rpix(&mut self) {
        let (x, y) = (self.regs.r[1] as u8, self.regs.r[2] as u8);
        if !self.alt1() {
            self.plot(x, y);
            self.regs.set_r(1, self.regs.r[1].wrapping_add(1));
        } else {
            let v = self.rpix(x, y) as u16;
            self.regs.set_dr(v);
            self.regs.set_sz(v);
        }
        self.regs.reset_prefix();
    }

    fn op_swap(&mut self) {
        let r = self.regs.sr().rotate_left(8);
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_color_cmode(&mut self) {
        let sr = self.regs.sr();
        if !self.alt1() {
            self.regs.colr = self.color(sr as u8);
        } else {
            self.regs.por = super::registers::Por::from_byte(sr as u8);
        }
        self.regs.reset_prefix();
    }

    fn op_not(&mut self) {
        let r = !self.regs.sr();
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_add_adc(&mut self, n: usize) {
        let operand = if !self.alt2() {
            self.regs.r[n] as i32
        } else {
            n as i32
        };
        let sr = self.regs.sr() as i32;
        let carry = if self.alt1() {
            self.regs.flag(sfr::CY) as i32
        } else {
            0
        };
        let r = sr + operand + carry;
        self.regs
            .set_flag(sfr::OV, (!(sr ^ operand) & (operand ^ r) & 0x8000) != 0);
        self.regs.set_flag(sfr::CY, r >= 0x10000);
        self.regs.set_dr(r as u16);
        self.regs.set_sz(r as u16);
        self.regs.reset_prefix();
    }

    fn op_sub_sbc_cmp(&mut self, n: usize) {
        let (alt1, alt2) = (self.alt1(), self.alt2());
        let operand = if !alt2 || alt1 {
            self.regs.r[n] as i32
        } else {
            n as i32
        };
        let sr = self.regs.sr() as i32;
        let borrow = if !alt2 && alt1 {
            !self.regs.flag(sfr::CY) as i32
        } else {
            0
        };
        let r = sr - operand - borrow;
        self.regs
            .set_flag(sfr::OV, ((sr ^ operand) & (sr ^ r) & 0x8000) != 0);
        self.regs.set_flag(sfr::CY, r >= 0);
        self.regs.set_sz(r as u16);
        if !alt2 || !alt1 {
            self.regs.set_dr(r as u16);
        }
        self.regs.reset_prefix();
    }

    fn op_merge(&mut self) {
        let r = (self.regs.r[7] & 0xFF00) | (self.regs.r[8] >> 8);
        self.regs.set_dr(r);
        self.regs.set_flag(sfr::OV, r & 0xC0C0 != 0);
        self.regs.set_flag(sfr::S, r & 0x8080 != 0);
        self.regs.set_flag(sfr::CY, r & 0xE0E0 != 0);
        self.regs.set_flag(sfr::Z, r & 0xF0F0 != 0);
        self.regs.reset_prefix();
    }

    fn op_and_bic(&mut self, n: usize) {
        let operand = if !self.alt2() {
            self.regs.r[n]
        } else {
            n as u16
        };
        let operand = if self.alt1() { !operand } else { operand };
        let r = self.regs.sr() & operand;
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_mult_umult(&mut self, n: usize) {
        let operand = if !self.alt2() {
            self.regs.r[n]
        } else {
            n as u16
        };
        let sr = self.regs.sr();
        let r = if !self.alt1() {
            ((sr as u8 as i8 as i16) * (operand as u8 as i8 as i16)) as u16
        } else {
            (sr as u8 as u16) * (operand as u8 as u16)
        };
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
        if !self.regs.cfgr.ms0 {
            self.step(self.regs.cycle());
        }
    }

    fn op_sbk(&mut self) {
        let sr = self.regs.sr();
        self.write_ram_buffer(self.regs.ramaddr, sr as u8);
        self.write_ram_buffer(self.regs.ramaddr ^ 1, (sr >> 8) as u8);
        self.regs.reset_prefix();
    }

    fn op_link(&mut self, n: u16) {
        self.regs.set_r(11, self.regs.r[15].wrapping_add(n));
        self.regs.reset_prefix();
    }

    fn op_sex(&mut self) {
        let r = self.regs.sr() as u8 as i8 as i16 as u16;
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_asr_div2(&mut self) {
        let sr = self.regs.sr();
        self.regs.set_flag(sfr::CY, sr & 1 != 0);
        let mut r = ((sr as i16) >> 1) as u16;
        // DIV2: -1 / 2 = 0 instead of -1.
        if self.alt1() && sr == 0xFFFF {
            r = r.wrapping_add(1);
        }
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_ror(&mut self) {
        let sr = self.regs.sr();
        let r = ((self.regs.flag(sfr::CY) as u16) << 15) | (sr >> 1);
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.set_flag(sfr::CY, sr & 1 != 0);
        self.regs.reset_prefix();
    }

    fn op_jmp_ljmp(&mut self, n: usize) {
        if !self.alt1() {
            self.regs.set_r(15, self.regs.r[n]);
        } else {
            self.regs.pbr = (self.regs.r[n] & 0x7F) as u8;
            let target = self.regs.sr();
            self.regs.set_r(15, target);
            self.regs.cbr = target & 0xFFF0;
            self.flush_cache();
        }
        self.regs.reset_prefix();
    }

    fn op_lob(&mut self) {
        let r = self.regs.sr() & 0xFF;
        self.regs.set_dr(r);
        self.regs.set_flag(sfr::S, r & 0x80 != 0);
        self.regs.set_flag(sfr::Z, r == 0);
        self.regs.reset_prefix();
    }

    fn op_fmult_lmult(&mut self) {
        let result = ((self.regs.sr() as i16 as i32) * (self.regs.r[6] as i16 as i32)) as u32;
        if self.alt1() {
            self.regs.set_r(4, result as u16);
        }
        let hi = (result >> 16) as u16;
        self.regs.set_dr(hi);
        self.regs.set_sz(hi);
        self.regs.set_flag(sfr::CY, result & 0x8000 != 0);
        self.regs.reset_prefix();
        let mult = if self.regs.cfgr.ms0 { 3 } else { 7 };
        self.step(mult * self.regs.cycle());
    }

    fn op_ibt_lms_sms(&mut self, n: usize) {
        if self.alt1() {
            self.regs.ramaddr = (self.pipe() as u16) << 1;
            let lo = self.read_ram_buffer(self.regs.ramaddr) as u16;
            let hi = self.read_ram_buffer(self.regs.ramaddr ^ 1) as u16;
            self.regs.set_r(n, (hi << 8) | lo);
        } else if self.alt2() {
            self.regs.ramaddr = (self.pipe() as u16) << 1;
            let v = self.regs.r[n];
            self.write_ram_buffer(self.regs.ramaddr, v as u8);
            self.write_ram_buffer(self.regs.ramaddr ^ 1, (v >> 8) as u8);
        } else {
            let v = self.pipe() as i8 as i16 as u16;
            self.regs.set_r(n, v);
        }
        self.regs.reset_prefix();
    }

    fn op_from_moves(&mut self, n: usize) {
        if !self.regs.flag(sfr::B) {
            self.regs.sreg = n;
        } else {
            let v = self.regs.r[n];
            self.regs.set_dr(v);
            self.regs.set_flag(sfr::OV, v & 0x80 != 0);
            self.regs.set_sz(v);
            self.regs.reset_prefix();
        }
    }

    fn op_hib(&mut self) {
        let r = self.regs.sr() >> 8;
        self.regs.set_dr(r);
        self.regs.set_flag(sfr::S, r & 0x80 != 0);
        self.regs.set_flag(sfr::Z, r == 0);
        self.regs.reset_prefix();
    }

    fn op_or_xor(&mut self, n: usize) {
        let operand = if !self.alt2() {
            self.regs.r[n]
        } else {
            n as u16
        };
        let sr = self.regs.sr();
        let r = if !self.alt1() {
            sr | operand
        } else {
            sr ^ operand
        };
        self.regs.set_dr(r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_inc(&mut self, n: usize) {
        let r = self.regs.r[n].wrapping_add(1);
        self.regs.set_r(n, r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_dec(&mut self, n: usize) {
        let r = self.regs.r[n].wrapping_sub(1);
        self.regs.set_r(n, r);
        self.regs.set_sz(r);
        self.regs.reset_prefix();
    }

    fn op_getc_ramb_romb(&mut self) {
        if !self.alt2() {
            let v = self.read_rom_buffer();
            self.regs.colr = self.color(v);
        } else if !self.alt1() {
            self.sync_ram_buffer();
            self.regs.rambr = (self.regs.sr() & 0x01) as u8;
        } else {
            self.sync_rom_buffer();
            self.regs.rombr = (self.regs.sr() & 0x7F) as u8;
        }
        self.regs.reset_prefix();
    }

    fn op_getb(&mut self) {
        let sr = self.regs.sr();
        let byte = self.read_rom_buffer();
        let r = match (self.alt2(), self.alt1()) {
            (false, false) => byte as u16,                         // GETB
            (false, true) => ((byte as u16) << 8) | (sr & 0x00FF), // GETBH
            (true, false) => (sr & 0xFF00) | byte as u16,          // GETBL
            (true, true) => byte as i8 as i16 as u16,              // GETBS
        };
        self.regs.set_dr(r);
        self.regs.reset_prefix();
    }

    fn op_iwt_lm_sm(&mut self, n: usize) {
        if self.alt1() {
            let lo = self.pipe() as u16;
            self.regs.ramaddr = lo | ((self.pipe() as u16) << 8);
            let lo = self.read_ram_buffer(self.regs.ramaddr) as u16;
            let hi = self.read_ram_buffer(self.regs.ramaddr ^ 1) as u16;
            self.regs.set_r(n, (hi << 8) | lo);
        } else if self.alt2() {
            let lo = self.pipe() as u16;
            self.regs.ramaddr = lo | ((self.pipe() as u16) << 8);
            let v = self.regs.r[n];
            self.write_ram_buffer(self.regs.ramaddr, v as u8);
            self.write_ram_buffer(self.regs.ramaddr ^ 1, (v >> 8) as u8);
        } else {
            let lo = self.pipe() as u16;
            let hi = self.pipe() as u16;
            self.regs.set_r(n, (hi << 8) | lo);
        }
        self.regs.reset_prefix();
    }
}

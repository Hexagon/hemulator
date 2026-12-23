//! RSP vector unit (COP2): 32 x 128-bit registers, 48-bit accumulators,
//! VCO/VCC/VCE flags and the divide unit.
//!
//! Semantics follow the ares N64 core (ISC licence), which is verified
//! against hardware by n64-systemtest. Element 0 is the most significant
//! (first in memory) 16-bit lane, byte 0 the most significant byte.

use serde::{Deserialize, Serialize};

/// One 128-bit vector register as eight 16-bit lanes (lane 0 first).
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Serialize, Deserialize)]
pub struct VReg(pub [u16; 8]);

impl VReg {
    #[inline]
    pub fn byte(&self, i: usize) -> u8 {
        let i = i & 15;
        (self.0[i >> 1] >> (if i & 1 == 0 { 8 } else { 0 })) as u8
    }

    #[inline]
    pub fn set_byte(&mut self, i: usize, v: u8) {
        let i = i & 15;
        let lane = &mut self.0[i >> 1];
        if i & 1 == 0 {
            *lane = (*lane & 0x00FF) | (v as u16) << 8;
        } else {
            *lane = (*lane & 0xFF00) | v as u16;
        }
    }

    #[inline]
    pub fn s(&self, i: usize) -> i16 {
        self.0[i] as i16
    }

    /// Element-select broadcast (`vt[e]`).
    #[inline]
    pub fn sel(&self, e: u32) -> VReg {
        let v = &self.0;
        match e & 15 {
            0 | 1 => *self,
            2 | 3 => {
                let k = (e & 1) as usize;
                let (a, b, c, d) = (v[k], v[2 + k], v[4 + k], v[6 + k]);
                VReg([a, a, b, b, c, c, d, d])
            }
            4..=7 => {
                let k = (e & 3) as usize;
                let (a, b) = (v[k], v[4 + k]);
                VReg([a, a, a, a, b, b, b, b])
            }
            _ => VReg([v[(e & 7) as usize]; 8]),
        }
    }
}

#[inline]
fn clamp16(v: i64) -> u16 {
    v.clamp(-32768, 32767) as i16 as u16
}

/// Sign-extend the low 48 bits.
#[inline]
fn sclip48(v: i64) -> i64 {
    (v << 16) >> 16
}

/// How a multiply instruction forms its result lane from the accumulator.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Out {
    /// Low 16 bits.
    L,
    /// Middle 16 bits.
    M,
    /// Bits 31..16 clamped to a signed 16-bit value.
    SatM,
    /// Low 16 bits, 0 / 0xFFFF when bits 47..16 overflow a signed 16-bit value.
    SatL,
    /// VMULU.
    Unsigned,
    /// VMACU.
    UnsignedAcc,
}

/// Vector unit state.
#[derive(Clone, Serialize, Deserialize)]
pub struct VectorUnit {
    pub r: [VReg; 32],
    pub acch: [u16; 8],
    pub accm: [u16; 8],
    pub accl: [u16; 8],
    /// Flags, bit n = lane n.
    pub vcoh: u8,
    pub vcol: u8,
    pub vcch: u8,
    pub vccl: u8,
    pub vce: u8,
    pub divin: i16,
    pub divout: i16,
    pub divdp: bool,
    #[serde(skip, default = "reciprocal_table")]
    reciprocals: Box<[u16; 512]>,
    #[serde(skip, default = "inverse_square_root_table")]
    inverse_square_roots: Box<[u16; 512]>,
}

/// ROM of the reciprocal instructions (VRCP).
fn reciprocal_table() -> Box<[u16; 512]> {
    let mut reciprocals = Box::new([0u16; 512]);
    reciprocals[0] = 0xFFFF;
    for (index, r) in reciprocals.iter_mut().enumerate().skip(1) {
        let a = index as u64 + 512;
        let b = (1u64 << 34) / a;
        *r = ((b + 1) >> 8) as u16;
    }
    reciprocals
}

/// ROM of the reciprocal square root instructions (VRSQ).
fn inverse_square_root_table() -> Box<[u16; 512]> {
    let mut inverse_square_roots = Box::new([0u16; 512]);
    for (index, r) in inverse_square_roots.iter_mut().enumerate() {
        let a = (index as u64 + 512) >> (index & 1);
        let mut b = 1u64 << 17;
        // largest b where b < 1.0 / sqrt(a)
        while a * (b + 1) * (b + 1) < (1u64 << 44) {
            b += 1;
        }
        *r = (b >> 1) as u16;
    }
    inverse_square_roots
}

impl Default for VectorUnit {
    fn default() -> Self {
        Self::new()
    }
}

impl VectorUnit {
    pub fn new() -> Self {
        Self {
            r: [VReg::default(); 32],
            acch: [0; 8],
            accm: [0; 8],
            accl: [0; 8],
            vcoh: 0,
            vcol: 0,
            vcch: 0,
            vccl: 0,
            vce: 0,
            divin: 0,
            divout: 0,
            divdp: false,
            reciprocals: reciprocal_table(),
            inverse_square_roots: inverse_square_root_table(),
        }
    }

    pub fn reset(&mut self) {
        self.r = [VReg::default(); 32];
        self.acch = [0; 8];
        self.accm = [0; 8];
        self.accl = [0; 8];
        self.vcoh = 0;
        self.vcol = 0;
        self.vcch = 0;
        self.vccl = 0;
        self.vce = 0;
        self.divin = 0;
        self.divout = 0;
        self.divdp = false;
    }

    #[inline]
    fn acc_get(&self, n: usize) -> u64 {
        (self.acch[n] as u64) << 32 | (self.accm[n] as u64) << 16 | self.accl[n] as u64
    }

    #[inline]
    fn acc_set(&mut self, n: usize, v: u64) {
        self.acch[n] = (v >> 32) as u16;
        self.accm[n] = (v >> 16) as u16;
        self.accl[n] = v as u16;
    }

    /// Signed 48-bit accumulator value.
    #[inline]
    fn acc_signed(&self, n: usize) -> i64 {
        sclip48(self.acc_get(n) as i64)
    }

    #[inline]
    fn flag(bits: u8, n: usize) -> bool {
        bits >> n & 1 != 0
    }

    // ------------------------------------------------------------------
    // Moves between scalar and vector unit

    pub fn cfc2(&self, rd: u32) -> u32 {
        let (hi, lo) = match rd & 3 {
            0 => (self.vcoh, self.vcol),
            1 => (self.vcch, self.vccl),
            _ => (0, self.vce),
        };
        let v = (hi as u32) << 8 | lo as u32;
        v as u16 as i16 as i32 as u32
    }

    pub fn ctc2(&mut self, rd: u32, rt: u32) {
        let lo = rt as u8;
        let hi = (rt >> 8) as u8;
        match rd & 3 {
            0 => {
                self.vcol = lo;
                self.vcoh = hi;
            }
            1 => {
                self.vccl = lo;
                self.vcch = hi;
            }
            _ => self.vce = lo,
        }
    }

    pub fn mfc2(&self, vs: usize, e: u32) -> u32 {
        let v = &self.r[vs];
        let hi = v.byte(e as usize) as u16;
        let lo = v.byte((e as usize + 1) & 15) as u16;
        (hi << 8 | lo) as i16 as i32 as u32
    }

    pub fn mtc2(&mut self, vs: usize, e: u32, rt: u32) {
        let v = &mut self.r[vs];
        v.set_byte(e as usize, (rt >> 8) as u8);
        if e != 15 {
            v.set_byte(e as usize + 1, rt as u8);
        }
    }

    // ------------------------------------------------------------------
    // Computational instructions

    /// Execute a COP2 computational instruction (bit 25 set).
    pub fn execute(&mut self, op: u32) {
        let e = op >> 21 & 15;
        let vd = (op >> 6 & 31) as usize;
        let vsn = (op >> 11 & 31) as usize;
        let vtn = (op >> 16 & 31) as usize;
        let de = (op >> 11 & 7) as usize;
        let vs = self.r[vsn];
        let vte = self.r[vtn].sel(e);
        match op & 0x3F {
            0x00 => self.vmulf(vd, &vs, &vte, false),
            0x01 => self.vmulf(vd, &vs, &vte, true),
            0x02 => self.vrnd(vd, vsn, &vte, true),
            0x03 => self.vmulq(vd, &vs, &vte),
            0x04 => self.vmudl(vd, &vs, &vte),
            0x05 => self.vmudm(vd, &vs, &vte),
            0x06 => self.vmudn(vd, &vs, &vte),
            0x07 => self.vmudh(vd, &vs, &vte),
            0x08 => self.vmacf(vd, &vs, &vte, false),
            0x09 => self.vmacf(vd, &vs, &vte, true),
            0x0A => self.vrnd(vd, vsn, &vte, false),
            0x0B => self.vmacq(vd),
            0x0C => self.vmadl(vd, &vs, &vte),
            0x0D => self.vmadm(vd, &vs, &vte),
            0x0E => self.vmadn(vd, &vs, &vte),
            0x0F => self.vmadh(vd, &vs, &vte),
            0x10 => self.vadd(vd, &vs, &vte),
            0x11 => self.vsub(vd, &vs, &vte),
            0x13 => self.vabs(vd, &vs, &vte),
            0x14 => self.vaddc(vd, &vs, &vte),
            0x15 => self.vsubc(vd, &vs, &vte),
            0x1D => self.vsar(vd, e),
            0x20 => self.vlt(vd, &vs, &vte),
            0x21 => self.veq(vd, &vs, &vte),
            0x22 => self.vne(vd, &vs, &vte),
            0x23 => self.vge(vd, &vs, &vte),
            0x24 => self.vcl(vd, &vs, &vte),
            0x25 => self.vch(vd, &vs, &vte),
            0x26 => self.vcr(vd, &vs, &vte),
            0x27 => self.vmrg(vd, &vs, &vte),
            0x28 => self.logic(vd, &vs, &vte, |a, b| a & b),
            0x29 => self.logic(vd, &vs, &vte, |a, b| !(a & b)),
            0x2A => self.logic(vd, &vs, &vte, |a, b| a | b),
            0x2B => self.logic(vd, &vs, &vte, |a, b| !(a | b)),
            0x2C => self.logic(vd, &vs, &vte, |a, b| a ^ b),
            0x2D => self.logic(vd, &vs, &vte, |a, b| !(a ^ b)),
            0x30 => self.vrcp(vd, de, vtn, e, false),
            0x31 => self.vrcp(vd, de, vtn, e, true),
            0x32 | 0x36 => self.vrcph(vd, de, vtn, e),
            0x33 => self.vmov(vd, de, &vte),
            0x34 => self.vrsq(vd, de, vtn, e, false),
            0x35 => self.vrsq(vd, de, vtn, e, true),
            0x37 | 0x3F => {} // VNOP / VNULL
            // Unimplemented opcodes (VSUT, VADDB, VSUBB, VACCB, VSUCB, VSAD,
            // VSAC, VSUM, VEXTT/Q/N, VINST/Q/N and gaps) behave as VZERO.
            _ => self.vzero(vd, &vs, &vte),
        }
    }

    fn vabs(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let mut out = [0u16; 8];
        for n in 0..8 {
            let s = vs.s(n);
            let t = vte.s(n);
            let (acc, d) = if s < 0 {
                if t == i16::MIN {
                    (i16::MIN, i16::MAX)
                } else {
                    (-t, -t)
                }
            } else if s > 0 {
                (t, t)
            } else {
                (0, 0)
            };
            self.accl[n] = acc as u16;
            out[n] = d as u16;
        }
        self.r[vd] = VReg(out);
    }

    fn vadd(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let mut out = [0u16; 8];
        for n in 0..8 {
            let r = vs.s(n) as i64 + vte.s(n) as i64 + Self::flag(self.vcol, n) as i64;
            self.accl[n] = r as u16;
            out[n] = clamp16(r);
        }
        self.vcol = 0;
        self.vcoh = 0;
        self.r[vd] = VReg(out);
    }

    fn vaddc(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let mut col = 0u8;
        for n in 0..8 {
            let r = vs.0[n] as u32 + vte.0[n] as u32;
            self.accl[n] = r as u16;
            col |= ((r >> 16) as u8 & 1) << n;
        }
        self.vcol = col;
        self.vcoh = 0;
        self.r[vd] = VReg(self.accl);
    }

    fn vsub(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let mut out = [0u16; 8];
        for n in 0..8 {
            let r = vs.s(n) as i64 - vte.s(n) as i64 - Self::flag(self.vcol, n) as i64;
            self.accl[n] = r as u16;
            out[n] = clamp16(r);
        }
        self.vcol = 0;
        self.vcoh = 0;
        self.r[vd] = VReg(out);
    }

    fn vsubc(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let mut col = 0u8;
        let mut coh = 0u8;
        for n in 0..8 {
            let r = (vs.0[n] as u32).wrapping_sub(vte.0[n] as u32);
            self.accl[n] = r as u16;
            col |= ((r >> 16) as u8 & 1) << n;
            coh |= ((r != 0) as u8) << n;
        }
        self.vcol = col;
        self.vcoh = coh;
        self.r[vd] = VReg(self.accl);
    }

    fn logic(&mut self, vd: usize, vs: &VReg, vte: &VReg, f: impl Fn(u16, u16) -> u16) {
        for n in 0..8 {
            self.accl[n] = f(vs.0[n], vte.0[n]);
        }
        self.r[vd] = VReg(self.accl);
    }

    fn vzero(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        for n in 0..8 {
            self.accl[n] = (vs.s(n) as i32 + vte.s(n) as i32) as u16;
        }
        self.r[vd] = VReg([0; 8]);
    }

    fn vch(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let (mut ccl, mut cch, mut col, mut coh, mut ce) = (0u8, 0u8, 0u8, 0u8, 0u8);
        for n in 0..8 {
            let s = vs.s(n);
            let t = vte.s(n);
            let bit = 1u8 << n;
            let neq = vs.0[n] != (vte.0[n] ^ 0xFFFF);
            if (s ^ t) < 0 {
                let result = s.wrapping_add(t);
                self.accl[n] = if result <= 0 { t.wrapping_neg() } else { s } as u16;
                if result <= 0 {
                    ccl |= bit;
                }
                if t < 0 {
                    cch |= bit;
                }
                col |= bit;
                if result != 0 && neq {
                    coh |= bit;
                }
                if result == -1 {
                    ce |= bit;
                }
            } else {
                let result = s.wrapping_sub(t);
                self.accl[n] = if result >= 0 { t } else { s } as u16;
                if t < 0 {
                    ccl |= bit;
                }
                if result >= 0 {
                    cch |= bit;
                }
                if result != 0 && neq {
                    coh |= bit;
                }
            }
        }
        self.vccl = ccl;
        self.vcch = cch;
        self.vcol = col;
        self.vcoh = coh;
        self.vce = ce;
        self.r[vd] = VReg(self.accl);
    }

    fn vcl(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        for n in 0..8 {
            let s = vs.0[n];
            let t = vte.0[n];
            let bit = 1u8 << n;
            let set = |flags: &mut u8, v: bool| {
                if v {
                    *flags |= bit;
                } else {
                    *flags &= !bit;
                }
                v
            };
            if Self::flag(self.vcol, n) {
                if Self::flag(self.vcoh, n) {
                    self.accl[n] = if Self::flag(self.vccl, n) {
                        t.wrapping_neg()
                    } else {
                        s
                    };
                } else {
                    let sum = s.wrapping_add(t);
                    let carry = (s as u32 + t as u32) != sum as u32;
                    let cond = if Self::flag(self.vce, n) {
                        sum == 0 || !carry
                    } else {
                        sum == 0 && !carry
                    };
                    self.accl[n] = if set(&mut self.vccl, cond) {
                        t.wrapping_neg()
                    } else {
                        s
                    };
                }
            } else if Self::flag(self.vcoh, n) {
                self.accl[n] = if Self::flag(self.vcch, n) { t } else { s };
            } else {
                let cond = s as i32 - t as i32 >= 0;
                self.accl[n] = if set(&mut self.vcch, cond) { t } else { s };
            }
        }
        self.vcol = 0;
        self.vcoh = 0;
        self.vce = 0;
        self.r[vd] = VReg(self.accl);
    }

    fn vcr(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let (mut ccl, mut cch) = (0u8, 0u8);
        for n in 0..8 {
            let s = vs.s(n);
            let t = vte.s(n);
            let bit = 1u8 << n;
            if (s ^ t) < 0 {
                if t < 0 {
                    cch |= bit;
                }
                let c = (s as i32 + t as i32) < 0;
                if c {
                    ccl |= bit;
                }
                self.accl[n] = if c { !vte.0[n] } else { vs.0[n] };
            } else {
                if t < 0 {
                    ccl |= bit;
                }
                let c = s as i32 - t as i32 >= 0;
                if c {
                    cch |= bit;
                }
                self.accl[n] = if c { vte.0[n] } else { vs.0[n] };
            }
        }
        self.vccl = ccl;
        self.vcch = cch;
        self.vcol = 0;
        self.vcoh = 0;
        self.vce = 0;
        self.r[vd] = VReg(self.accl);
    }

    fn select(&mut self, vd: usize, vs: &VReg, vte: &VReg, cond: impl Fn(usize) -> bool) {
        let mut ccl = 0u8;
        for n in 0..8 {
            let c = cond(n);
            if c {
                ccl |= 1 << n;
            }
            self.accl[n] = if c { vs.0[n] } else { vte.0[n] };
        }
        self.vccl = ccl;
        self.vcch = 0;
        self.vcol = 0;
        self.vcoh = 0;
        self.r[vd] = VReg(self.accl);
    }

    fn veq(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let coh = self.vcoh;
        self.select(vd, vs, vte, |n| !Self::flag(coh, n) && vs.0[n] == vte.0[n]);
    }

    fn vne(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let coh = self.vcoh;
        self.select(vd, vs, vte, |n| vs.0[n] != vte.0[n] || Self::flag(coh, n));
    }

    fn vge(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let (col, coh) = (self.vcol, self.vcoh);
        self.select(vd, vs, vte, |n| {
            vs.s(n) > vte.s(n)
                || (vs.s(n) == vte.s(n) && (!Self::flag(col, n) || !Self::flag(coh, n)))
        });
    }

    fn vlt(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let (col, coh) = (self.vcol, self.vcoh);
        self.select(vd, vs, vte, |n| {
            vs.s(n) < vte.s(n) || (vs.s(n) == vte.s(n) && Self::flag(col, n) && Self::flag(coh, n))
        });
    }

    fn vmrg(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        for n in 0..8 {
            self.accl[n] = if Self::flag(self.vccl, n) {
                vs.0[n]
            } else {
                vte.0[n]
            };
        }
        self.vcoh = 0;
        self.vcol = 0;
        self.r[vd] = VReg(self.accl);
    }

    fn vmulf(&mut self, vd: usize, vs: &VReg, vte: &VReg, unsigned: bool) {
        let o = if unsigned { Out::Unsigned } else { Out::SatM };
        self.mul_acc(vd, vs, vte, false, o, |s, t| {
            (s as i16 as i32 * t as i16 as i32) as i64 * 2 + 0x8000
        });
    }

    fn vmacf(&mut self, vd: usize, vs: &VReg, vte: &VReg, unsigned: bool) {
        let o = if unsigned {
            Out::UnsignedAcc
        } else {
            Out::SatM
        };
        self.mul_acc(vd, vs, vte, true, o, |s, t| {
            (s as i16 as i32 * t as i16 as i32) as i64 * 2
        });
    }

    fn vmulq(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        let mut out = [0u16; 8];
        for n in 0..8 {
            let mut p = vs.s(n) as i32 * vte.s(n) as i32;
            if p < 0 {
                p += 31;
            }
            self.acch[n] = (p >> 16) as u16;
            self.accm[n] = p as u16;
            self.accl[n] = 0;
            out[n] = clamp16((p >> 1) as i64) & !15;
        }
        self.r[vd] = VReg(out);
    }

    fn vmacq(&mut self, vd: usize) {
        let mut out = [0u16; 8];
        for n in 0..8 {
            let mut p = ((self.acch[n] as u32) << 16 | self.accm[n] as u32) as i32;
            if p < 0 && p & (1 << 5) == 0 {
                p = p.wrapping_add(32);
            } else if p >= 32 && p & (1 << 5) == 0 {
                p -= 32;
            }
            self.acch[n] = (p >> 16) as u16;
            self.accm[n] = p as u16;
            out[n] = clamp16((p >> 1) as i64) & !15;
        }
        self.r[vd] = VReg(out);
    }

    fn vmudl(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, false, Out::L, |s, t| {
            ((s as u32 * t as u32) >> 16) as i64
        });
    }

    fn vmudm(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, false, Out::M, |s, t| {
            (s as i16 as i32 * t as i32) as i64
        });
    }

    fn vmudn(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, false, Out::L, |s, t| {
            (s as i32 * t as i16 as i32) as i64
        });
    }

    fn vmudh(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, false, Out::SatM, |s, t| {
            ((s as i16 as i32 * t as i16 as i32) as i64) << 16
        });
    }

    fn vmadl(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, true, Out::SatL, |s, t| {
            ((s as u32 * t as u32) >> 16) as i64
        });
    }

    fn vmadm(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, true, Out::SatM, |s, t| {
            (s as i16 as i32 * t as i32) as i64
        });
    }

    fn vmadn(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        self.mul_acc(vd, vs, vte, true, Out::SatL, |s, t| {
            (s as i32 * t as i16 as i32) as i64
        });
    }

    fn vmadh(&mut self, vd: usize, vs: &VReg, vte: &VReg) {
        // Only the upper 32 bits of the accumulator take part.
        let (mut h, mut m) = (self.acch, self.accm);
        let mut out = [0u16; 8];
        for n in 0..8 {
            let hm = ((h[n] as u32) << 16 | m[n] as u32) as i32;
            let r = hm.wrapping_add(vs.0[n] as i16 as i32 * vte.0[n] as i16 as i32);
            h[n] = (r >> 16) as u16;
            m[n] = r as u16;
            out[n] = r.clamp(-32768, 32767) as u16;
        }
        self.acch = h;
        self.accm = m;
        self.r[vd] = VReg(out);
    }

    /// Multiply (and accumulate) lane by lane: the 48-bit accumulator is
    /// set to (or incremented by) `prod(vs[n], vt[n])` and the result lane
    /// taken from it as `out` says. Written without data-dependent branches
    /// so the compiler can vectorize it.
    #[inline(always)]
    fn mul_acc(
        &mut self,
        vd: usize,
        vs: &VReg,
        vte: &VReg,
        accumulate: bool,
        out: Out,
        prod: impl Fn(u16, u16) -> i64,
    ) {
        let (mut h, mut m, mut l) = (self.acch, self.accm, self.accl);
        let mut o = [0u16; 8];
        for n in 0..8 {
            let a = if accumulate {
                (h[n] as i64) << 32 | (m[n] as i64) << 16 | l[n] as i64
            } else {
                0
            };
            let r = a.wrapping_add(prod(vs.0[n], vte.0[n]));
            h[n] = (r >> 32) as u16;
            m[n] = (r >> 16) as u16;
            l[n] = r as u16;
            let hm = (r >> 16) as i32;
            o[n] = match out {
                Out::L => l[n],
                Out::M => m[n],
                Out::SatM => hm.clamp(-32768, 32767) as u16,
                Out::SatL => {
                    if hm < -32768 {
                        0
                    } else if hm > 32767 {
                        0xFFFF
                    } else {
                        l[n]
                    }
                }
                Out::Unsigned => {
                    let (hh, mm) = (h[n] as i16, m[n] as i16);
                    if hh < 0 {
                        0
                    } else if (hh ^ mm) < 0 {
                        0xFFFF
                    } else {
                        m[n]
                    }
                }
                Out::UnsignedAcc => {
                    let (hh, mm) = (h[n] as i16, m[n] as i16);
                    if hh < 0 {
                        0
                    } else if hh != 0 || mm < 0 {
                        0xFFFF
                    } else {
                        m[n]
                    }
                }
            };
        }
        self.acch = h;
        self.accm = m;
        self.accl = l;
        self.r[vd] = VReg(o);
    }

    fn vmov(&mut self, vd: usize, de: usize, vte: &VReg) {
        self.r[vd].0[de] = vte.0[de];
        self.accl = vte.0;
    }

    fn vrnd(&mut self, vd: usize, vsn: usize, vte: &VReg, positive: bool) {
        let mut out = [0u16; 8];
        for n in 0..8 {
            let mut product = vte.s(n) as i64;
            if vsn & 1 != 0 {
                product <<= 16;
            }
            let mut acc = self.acc_signed(n);
            if (!positive && acc < 0) || (positive && acc >= 0) {
                acc = sclip48(acc + product);
            }
            self.acc_set(n, acc as u64);
            out[n] = clamp16(acc >> 16);
        }
        self.r[vd] = VReg(out);
    }

    fn vsar(&mut self, vd: usize, e: u32) {
        self.r[vd] = VReg(match e {
            8 => self.acch,
            9 => self.accm,
            10 => self.accl,
            _ => [0; 8],
        });
    }

    fn div_input(&self, vtn: usize, e: u32, double: bool) -> i32 {
        let el = self.r[vtn].0[(e & 7) as usize];
        if double && self.divdp {
            ((self.divin as i32) << 16) | el as i32
        } else {
            el as i16 as i32
        }
    }

    fn vrcp(&mut self, vd: usize, de: usize, vtn: usize, e: u32, double: bool) {
        let input = self.div_input(vtn, e, double);
        let mask = input >> 31;
        let mut data = input ^ mask;
        if input > -32768 {
            data = data.wrapping_sub(mask);
        }
        let result: i32 = if data == 0 {
            0x7FFF_FFFF
        } else if input == -32768 {
            0xFFFF_0000u32 as i32
        } else {
            let shift = (data as u32).leading_zeros();
            let index = (((data as u32 as u64) << shift) & 0x7FC0_0000) >> 22;
            let r = self.reciprocals[index as usize] as i32;
            let r = (0x10000 | r) << 14;
            (r >> (31 - shift)) ^ mask
        };
        self.divdp = false;
        self.divout = (result >> 16) as i16;
        self.accl = self.r[vtn].sel(e).0;
        self.r[vd].0[de] = result as u16;
    }

    fn vrsq(&mut self, vd: usize, de: usize, vtn: usize, e: u32, double: bool) {
        let input = self.div_input(vtn, e, double);
        let mask = input >> 31;
        let mut data = input ^ mask;
        if input > -32768 {
            data = data.wrapping_sub(mask);
        }
        let result: i32 = if data == 0 {
            0x7FFF_FFFF
        } else if input == -32768 {
            0xFFFF_0000u32 as i32
        } else {
            let shift = (data as u32).leading_zeros();
            let index = ((((data as u32 as u64) << shift) & 0x7FC0_0000) >> 22) as u32;
            let r = self.inverse_square_roots[((index & 0x1FE) | (shift & 1)) as usize] as i32;
            let r = (0x10000 | r) << 14;
            (r >> ((31 - shift) >> 1)) ^ mask
        };
        self.divdp = false;
        self.divout = (result >> 16) as i16;
        self.accl = self.r[vtn].sel(e).0;
        self.r[vd].0[de] = result as u16;
    }

    /// VRCPH / VRSQH.
    fn vrcph(&mut self, vd: usize, de: usize, vtn: usize, e: u32) {
        self.accl = self.r[vtn].sel(e).0;
        self.divdp = true;
        self.divin = self.r[vtn].0[(e & 7) as usize] as i16;
        self.r[vd].0[de] = self.divout as u16;
    }

    // ------------------------------------------------------------------
    // Loads and stores (LWC2 / SWC2). `dmem` is the 4 KiB data memory.

    /// LWC2. `rs` is the base register value, `op` the instruction.
    pub fn load(&mut self, op: u32, rs: u32, dmem: &[u8; 4096]) {
        let vt = (op >> 16 & 31) as usize;
        let e = (op >> 7 & 15) as usize;
        let imm = ((op as i32) << 25 >> 25) as u32; // signed 7 bits
        let rd = |a: u32| dmem[(a & 0xFFF) as usize];
        let v = &mut self.r[vt];
        match op >> 11 & 31 {
            0x00 => v.set_byte(e, rd(rs.wrapping_add(imm))), // LBV
            0x01..=0x03 => {
                // LSV / LLV / LDV
                let size = 1u32 << (op >> 11 & 31);
                let mut address = rs.wrapping_add(imm.wrapping_mul(size));
                for offset in e..(e + size as usize).min(16) {
                    v.set_byte(offset, rd(address));
                    address = address.wrapping_add(1);
                }
            }
            0x04 => {
                // LQV
                let mut address = rs.wrapping_add(imm.wrapping_mul(16));
                if e == 0 && address & 15 == 0 {
                    let a = (address & 0xFF0) as usize;
                    for (n, lane) in v.0.iter_mut().enumerate() {
                        *lane = u16::from_be_bytes([dmem[a + 2 * n], dmem[a + 2 * n + 1]]);
                    }
                    return;
                }
                let end = (16 + e).saturating_sub((address & 15) as usize).min(16);
                for offset in e..end {
                    v.set_byte(offset, rd(address));
                    address = address.wrapping_add(1);
                }
            }
            0x05 => {
                // LRV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let start = 16i32 - ((address & 15) as i32 - e as i32);
                let mut a = address & !15;
                for offset in start.max(0)..16 {
                    v.set_byte(offset as usize, rd(a));
                    a = a.wrapping_add(1);
                }
            }
            0x06 | 0x07 => {
                // LPV / LUV
                let address = rs.wrapping_add(imm.wrapping_mul(8));
                let index = (address & 7).wrapping_sub(e as u32);
                let base = address & !7;
                let shift = if op >> 11 & 31 == 0x06 { 8 } else { 7 };
                for offset in 0..8u32 {
                    v.0[offset as usize] =
                        (rd(base.wrapping_add(index.wrapping_add(offset) & 15)) as u16) << shift;
                }
            }
            0x08 => {
                // LHV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let index = (address & 7).wrapping_sub(e as u32);
                let base = address & !7;
                for offset in 0..8u32 {
                    v.0[offset as usize] =
                        (rd(base.wrapping_add(index.wrapping_add(offset * 2) & 15)) as u16) << 7;
                }
            }
            0x09 => {
                // LFV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let index = (address & 7).wrapping_sub(e as u32);
                let base = address & !7;
                let mut tmp = VReg::default();
                for offset in 0..4u32 {
                    tmp.0[offset as usize] =
                        (rd(base.wrapping_add(index.wrapping_add(offset * 4) & 15)) as u16) << 7;
                    tmp.0[offset as usize + 4] =
                        (rd(base.wrapping_add(index.wrapping_add(offset * 4 + 8) & 15)) as u16)
                            << 7;
                }
                for offset in e..(e + 8).min(16) {
                    v.set_byte(offset, tmp.byte(offset));
                }
            }
            0x0B => {
                // LTV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let begin = address & !7;
                let mut a = begin.wrapping_add((e as u32 + (address & 8)) & 15);
                let wrap = begin.wrapping_add(16);
                let vtbase = vt & !7;
                let mut vtoff = e >> 1;
                for i in 0..8 {
                    let r = &mut self.r[vtbase + vtoff];
                    r.set_byte(i * 2, rd(a));
                    a = a.wrapping_add(1);
                    if a == wrap {
                        a = begin;
                    }
                    r.set_byte(i * 2 + 1, rd(a));
                    a = a.wrapping_add(1);
                    if a == wrap {
                        a = begin;
                    }
                    vtoff = (vtoff + 1) & 7;
                }
            }
            _ => {} // LWV and others do not exist on the N64 RSP
        }
    }

    /// SWC2.
    pub fn store(&self, op: u32, rs: u32, dmem: &mut [u8; 4096]) {
        let vt = (op >> 16 & 31) as usize;
        let e = (op >> 7 & 15) as usize;
        let imm = ((op as i32) << 25 >> 25) as u32;
        let v = &self.r[vt];
        let mut wr = |a: u32, b: u8| dmem[(a & 0xFFF) as usize] = b;
        match op >> 11 & 31 {
            0x00 => wr(rs.wrapping_add(imm), v.byte(e)), // SBV
            0x01..=0x03 => {
                // SSV / SLV / SDV
                let size = 1u32 << (op >> 11 & 31);
                let mut address = rs.wrapping_add(imm.wrapping_mul(size));
                for offset in e..e + size as usize {
                    wr(address, v.byte(offset));
                    address = address.wrapping_add(1);
                }
            }
            0x04 => {
                // SQV
                let mut address = rs.wrapping_add(imm.wrapping_mul(16));
                if e == 0 && address & 15 == 0 {
                    let a = (address & 0xFF0) as usize;
                    for (n, lane) in v.0.iter().enumerate() {
                        dmem[a + 2 * n..a + 2 * n + 2].copy_from_slice(&lane.to_be_bytes());
                    }
                    return;
                }
                let end = e + (16 - (address & 15) as usize);
                for offset in e..end {
                    wr(address, v.byte(offset));
                    address = address.wrapping_add(1);
                }
            }
            0x05 => {
                // SRV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let end = e + (address & 15) as usize;
                let base = 16 - (address & 15) as usize;
                let mut a = address & !15;
                for offset in e..end {
                    wr(a, v.byte(offset + base));
                    a = a.wrapping_add(1);
                }
            }
            0x06 | 0x07 => {
                // SPV / SUV
                let mut address = rs.wrapping_add(imm.wrapping_mul(8));
                let packed_first = op >> 11 & 31 == 0x06;
                for offset in e..e + 8 {
                    let low_half = (offset & 15) < 8;
                    let b = if low_half == packed_first {
                        v.byte((offset & 7) << 1)
                    } else {
                        (v.0[offset & 7] >> 7) as u8
                    };
                    wr(address, b);
                    address = address.wrapping_add(1);
                }
            }
            0x08 => {
                // SHV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let index = address & 7;
                let base = address & !7;
                for offset in 0..8u32 {
                    let byte = e + offset as usize * 2;
                    let value = v.byte(byte) << 1 | v.byte(byte + 1) >> 7;
                    wr(base.wrapping_add((index + offset * 2) & 15), value);
                }
            }
            0x09 => {
                // SFV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let index = address & 7;
                let base = address & !7;
                let lanes: Option<[usize; 4]> = match e {
                    0 | 15 => Some([0, 1, 2, 3]),
                    1 => Some([6, 7, 4, 5]),
                    4 => Some([1, 2, 3, 0]),
                    5 => Some([7, 4, 5, 6]),
                    8 => Some([4, 5, 6, 7]),
                    11 => Some([3, 0, 1, 2]),
                    12 => Some([5, 6, 7, 4]),
                    _ => None,
                };
                for (i, k) in [0u32, 4, 8, 12].iter().enumerate() {
                    let b = lanes.map_or(0, |l| (v.0[l[i]] >> 7) as u8);
                    wr(base.wrapping_add((index + k) & 15), b);
                }
            }
            0x0A => {
                // SWV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let start = address & 7;
                let base = address & !7;
                for (i, offset) in (e..e + 16).enumerate() {
                    wr(base.wrapping_add((start + i as u32) & 15), v.byte(offset));
                }
            }
            0x0B => {
                // STV
                let address = rs.wrapping_add(imm.wrapping_mul(16));
                let start = vt & !7;
                let mut element = 16 - (e & !1);
                let mut index = (address & 7).wrapping_sub((e & !1) as u32);
                let base = address & !7;
                for reg in &self.r[start..start + 8] {
                    for _ in 0..2 {
                        wr(base.wrapping_add(index & 15), reg.byte(element));
                        index = index.wrapping_add(1);
                        element += 1;
                    }
                }
            }
            _ => {}
        }
    }
}

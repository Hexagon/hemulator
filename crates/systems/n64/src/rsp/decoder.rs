//! RSP instruction decoder for the pipeline model: register uses/defs and
//! instruction classes that decide stalls and dual issue.
//!
//! Ported from ares (ISC licence) `n64/rsp/decoder.cpp`.

pub const LOAD: u32 = 1 << 0;
pub const STORE: u32 = 1 << 1;
pub const BRANCH: u32 = 1 << 2;
pub const VECTOR: u32 = 1 << 3;
/// Dual issue conflicts with VNOP.
pub const VNOP_GROUP: u32 = 1 << 4;
/// Result is available through the bypass network (no load-use stall).
pub const BYPASS: u32 = 1 << 5;

#[derive(Clone, Copy, Default, Debug)]
pub struct OpInfo {
    pub flags: u32,
    /// Register fields that only affect dual issue.
    pub vfake: u32,
    pub r_use: u32,
    pub r_def: u32,
    pub v_use: u32,
    pub v_def: u32,
    pub vc_use: u32,
    pub vc_def: u32,
}

impl OpInfo {
    #[inline]
    pub fn vector(&self) -> bool {
        self.flags & VECTOR != 0
    }

    #[inline]
    pub fn branch(&self) -> bool {
        self.flags & BRANCH != 0
    }

    fn r(mut self, n: u32) -> Self {
        self.r_use |= 1 << n;
        self
    }
    fn rd(mut self, n: u32) -> Self {
        self.r_def |= 1 << n;
        self
    }
    fn rdb(self, n: u32) -> Self {
        let mut s = self.rd(n);
        s.flags |= BYPASS;
        s
    }
    fn v(mut self, n: u32) -> Self {
        self.v_use |= 1 << n;
        self
    }
    fn vd(mut self, n: u32) -> Self {
        self.v_def |= 1 << n;
        self
    }
    fn vc(mut self, n: u32) -> Self {
        self.vc_use |= 1 << n;
        self.vc_def |= 1 << n;
        self
    }
    fn f(mut self, flags: u32) -> Self {
        self.flags |= flags;
        self
    }
    fn fake(mut self, n: u32) -> Self {
        self.vfake |= 1 << n;
        self
    }
}

const VCO: u32 = 0;
const VCC: u32 = 1;
const VCE: u32 = 2;

pub fn decode(op: u32) -> OpInfo {
    let rd = op >> 11 & 31;
    let rt = op >> 16 & 31;
    let rs = op >> 21 & 31;
    let i = OpInfo::default();
    match op >> 26 {
        0x00 => match op & 0x3F {
            0x00 | 0x02 | 0x03 => i.rdb(rd).r(rt),
            0x04 | 0x06 | 0x07 => i.rdb(rd).r(rt).r(rs),
            0x08 => i.r(rs).f(BRANCH),
            0x09 => i.rdb(rd).r(rs).f(BRANCH),
            0x0D => i.f(BRANCH),
            0x20..=0x27 | 0x2A | 0x2B => i.rdb(rd).r(rs).r(rt),
            _ => i,
        },
        0x01 => match rt {
            0x00 | 0x01 => i.r(rs).f(BRANCH),
            0x10 | 0x11 => i.rdb(31).r(rs).f(BRANCH),
            _ => i,
        },
        0x02 => i.f(BRANCH),
        0x03 => i.rdb(31).f(BRANCH),
        0x04 | 0x05 => i.r(rs).r(rt).f(BRANCH),
        0x06 | 0x07 => i.r(rs).f(BRANCH),
        0x08..=0x0E => i.rdb(rt).r(rs),
        0x0F => i.rdb(rt),
        0x10 => match rs {
            0x00 => i.rd(rt).f(LOAD | STORE),
            0x04 => i.r(rt).f(LOAD | STORE),
            _ => i,
        },
        0x12 => decode_vu(op, i),
        0x20 | 0x21 | 0x23 | 0x24 | 0x25 | 0x27 => i.rd(rt).r(rs).f(LOAD),
        0x28 | 0x29 | 0x2B => i.r(rt).r(rs).f(STORE),
        0x32 => match rd {
            0x00..=0x09 => i.vd(rt).r(rs).f(LOAD),
            0x0B => {
                let mut i = i.r(rs).f(LOAD | VNOP_GROUP);
                i.v_def |= 0xFF << (rt & !7);
                i
            }
            _ => i,
        },
        0x3A => match rd {
            0x00..=0x0A => i.v(rt).r(rs).f(STORE),
            0x0B => {
                let mut i = i.r(rs).f(STORE);
                i.v_use |= 0xFF << (rt & !7);
                i
            }
            _ => i,
        },
        _ => i,
    }
}

fn decode_vu(op: u32, i: OpInfo) -> OpInfo {
    let rd = op >> 11 & 31;
    let rt = op >> 16 & 31;
    let rs = op >> 21 & 31;
    let vd = op >> 6 & 31;
    let vs = op >> 11 & 31;
    let vt = rt;
    if rs < 0x10 {
        return match rs {
            0x00 => i.rd(rt).v(vs).f(LOAD | STORE),
            0x02 => {
                let mut i = i.rd(rt).f(LOAD | STORE);
                i.vc_use |= 1 << (rd & 3);
                i
            }
            0x04 => i.r(rt).vd(vs).f(LOAD | STORE | VNOP_GROUP),
            0x06 => {
                let mut i = i.r(rt).f(LOAD | STORE);
                i.vc_def |= 1 << (rd & 3);
                i
            }
            _ => i,
        };
    }
    let i = i.f(VECTOR);
    let arith = |i: OpInfo| i.vd(vd).v(vs).v(vt);
    match op & 0x3F {
        0x00 | 0x01 | 0x03..=0x09 | 0x0C..=0x0F => arith(i),
        0x02 | 0x0A => i.vd(vd).v(vt),
        0x0B => i.vd(vd),
        0x10 | 0x11 | 0x13 | 0x14 | 0x15 => arith(i).vc(VCO),
        0x1D => i.vd(vd),
        0x20..=0x23 | 0x27 => arith(i).vc(VCO).vc(VCC),
        0x24..=0x26 => arith(i).vc(VCO).vc(VCC).vc(VCE),
        0x28..=0x2D => arith(i),
        0x30..=0x36 => i.vd(vd).fake(vs).v(vt),
        0x37 => i.fake(vd).f(VNOP_GROUP),
        _ => i,
    }
}

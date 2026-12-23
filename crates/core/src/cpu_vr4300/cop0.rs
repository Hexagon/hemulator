//! System control coprocessor (COP0) register file.

use serde::{Deserialize, Serialize};

/// COP0 registers. Values are stored in their architectural layout and
/// masked on write.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Cop0 {
    pub index: u64,
    /// Random register; decremented each instruction between 31 and Wired.
    pub random: u64,
    pub entrylo0: u64,
    pub entrylo1: u64,
    pub context: u64,
    pub pagemask: u64,
    pub wired: u64,
    pub badvaddr: u64,
    pub count: u32,
    pub entryhi: u64,
    pub compare: u32,
    pub status: u64,
    pub cause: u64,
    pub epc: u64,
    pub config: u64,
    pub lladdr: u64,
    pub watchlo: u64,
    pub watchhi: u64,
    pub xcontext: u64,
    pub parity_error: u64,
    pub taglo: u64,
    pub errorepc: u64,
    /// Last value written to any COP0 register; unused registers read it back.
    pub latch: u64,
}

/// Processor revision identifier of the VR4300.
pub const PRID: u64 = 0x0000_0B22;

const ENTRYLO_MASK: u64 = 0x3FFF_FFFF;
const ENTRYHI_MASK: u64 = 0xC000_00FF_FFFF_E0FF;
const PAGEMASK_MASK: u64 = 0x01FF_E000;

impl Default for Cop0 {
    fn default() -> Self {
        Self::new()
    }
}

impl Cop0 {
    /// Power-on state: kernel mode, ERL and BEV set.
    pub fn new() -> Self {
        Self {
            index: 0,
            random: 31,
            entrylo0: 0,
            entrylo1: 0,
            context: 0,
            pagemask: 0,
            wired: 0,
            badvaddr: 0xFFFF_FFFF_FFFF_FFFF,
            count: 0,
            entryhi: 0,
            compare: 0,
            status: 0x0040_0004, // BEV | ERL
            cause: 0,
            epc: 0xFFFF_FFFF_FFFF_FFFF,
            config: 0x7006_E463,
            lladdr: 0,
            watchlo: 0,
            watchhi: 0,
            xcontext: 0,
            parity_error: 0,
            taglo: 0,
            errorepc: 0xFFFF_FFFF_FFFF_FFFF,
            latch: 0,
        }
    }

    /// An enabled interrupt is pending and interrupts are not masked by IE/EXL/ERL.
    #[inline]
    pub fn interrupt_ready(&self) -> bool {
        let s = self.status;
        (s & 0b111) == 0b001 && (self.cause & s & 0xFF00) != 0
    }

    #[inline]
    pub(crate) fn tick_random(&mut self) {
        // 6-bit down counter that reloads 31 when it reaches Wired. With
        // Wired > 31 it never matches before wrapping, so it walks 63..Wired.
        let wired = self.wired & 0x3F;
        if self.random == wired {
            self.random = 31;
        } else {
            self.random = (self.random.wrapping_sub(1)) & 0x3F;
        }
    }

    /// `n` [`Self::tick_random`] steps at once.
    pub(crate) fn tick_random_n(&mut self, mut n: u64) {
        let wired = self.wired & 0x3F;
        while n > 0 {
            if self.random == wired {
                self.random = 31;
                n -= 1;
                continue;
            }
            // Decrements until Random reaches Wired.
            let d = self.random.wrapping_sub(wired) & 0x3F;
            if n < d {
                self.random = self.random.wrapping_sub(n) & 0x3F;
                return;
            }
            self.random = wired;
            n -= d;
        }
    }

    /// Read a register as seen by DMFC0 (MFC0 sign-extends the low word).
    pub fn read(&self, reg: usize) -> u64 {
        match reg {
            0 => self.index & 0x8000_003F,
            1 => self.random & 0x3F,
            2 => self.entrylo0 & ENTRYLO_MASK,
            3 => self.entrylo1 & ENTRYLO_MASK,
            4 => self.context,
            5 => self.pagemask & PAGEMASK_MASK,
            6 => self.wired & 0x3F,
            8 => self.badvaddr,
            9 => self.count as u64,
            10 => self.entryhi & ENTRYHI_MASK,
            11 => self.compare as u64,
            12 => self.status,
            13 => self.cause & 0xB000_FF7C,
            14 => self.epc,
            15 => PRID,
            16 => self.config,
            17 => self.lladdr & 0xFFFF_FFFF,
            18 => self.watchlo & 0xFFFF_FFFB,
            19 => self.watchhi & 0xF,
            20 => self.xcontext,
            26 => self.parity_error & 0xFF,
            27 => 0,
            28 => self.taglo & 0xFFFF_FFFF,
            29 => 0,
            30 => self.errorepc,
            _ => self.latch,
        }
    }

    /// Write a register (MTC0/DMTC0). Returns true if Status changed in a way
    /// that affects the operating mode.
    pub fn write(&mut self, reg: usize, val: u64) -> bool {
        self.latch = val;
        match reg {
            0 => self.index = val & 0x8000_003F,
            1 => {}
            2 => self.entrylo0 = val & ENTRYLO_MASK,
            3 => self.entrylo1 = val & ENTRYLO_MASK,
            4 => self.context = (self.context & 0x7F_FFF0) | (val & !0x7F_FFFF),
            5 => self.pagemask = val & PAGEMASK_MASK,
            6 => {
                self.wired = val & 0x3F;
                self.random = 31;
            }
            8 => {}
            9 => self.count = val as u32,
            10 => self.entryhi = val & ENTRYHI_MASK,
            11 => {
                self.compare = val as u32;
                self.cause &= !(1 << 15);
            }
            12 => {
                // Bits 19 and 23 are reserved, 21 (TS) is read-only.
                self.status = (val & 0xFFFF_FFFF & !((1 << 19) | (1 << 21) | (1 << 23)))
                    | (self.status & (1 << 21));
                return true;
            }
            13 => self.cause = (self.cause & !0x300) | (val & 0x300),
            14 => self.epc = val,
            15 => {}
            16 => self.config = (self.config & !0x0F00_800F) | (val & 0x0F00_800F),
            17 => self.lladdr = val & 0xFFFF_FFFF,
            18 => self.watchlo = val & 0xFFFF_FFFB,
            19 => self.watchhi = val & 0xF,
            20 => self.xcontext = (self.xcontext & 0x1_FFFF_FFF0) | (val & !0x1_FFFF_FFFF),
            26 => self.parity_error = val & 0xFF,
            27 => {}
            28 => self.taglo = val & 0xFFFF_FFFF,
            29 => {}
            30 => self.errorepc = val,
            _ => {}
        }
        false
    }

    /// EntryHi.VPN2/R take the faulting address on TLB and address errors.
    pub(crate) fn set_entryhi_vpn(&mut self, vaddr: u64) {
        let vpn = vaddr & 0xC000_00FF_FFFF_E000;
        self.entryhi = (self.entryhi & 0xFF) | vpn;
    }

    /// Context.BadVPN2 and XContext.BadVPN2/R from the faulting address.
    pub(crate) fn set_context_badvpn(&mut self, vaddr: u64) {
        let vpn2 = (vaddr >> 13) & 0x7_FFFF;
        self.context = (self.context & !0x7F_FFF0) | (vpn2 << 4);
        let xvpn2 = (vaddr >> 13) & 0x7FF_FFFF;
        let region = vaddr >> 62;
        self.xcontext = (self.xcontext & !0x1_FFFF_FFF0) | (xvpn2 << 4) | (region << 31);
    }
}

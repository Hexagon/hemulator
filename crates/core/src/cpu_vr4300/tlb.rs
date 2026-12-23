//! VR4300 joint TLB: 32 entries, each mapping an even/odd page pair.

use serde::{Deserialize, Serialize};

/// Number of TLB entries.
pub const TLB_ENTRIES: usize = 32;

/// One TLB entry in decoded form.
#[derive(Clone, Copy, Debug, Default, Serialize, Deserialize)]
pub struct TlbEntry {
    /// PageMask register value (bits 24..13).
    pub page_mask: u64,
    /// EntryHi (R, VPN2, ASID) as written, VPN2 masked by the page size.
    pub entry_hi: u64,
    /// EntryLo0/1 as written (PFN, C, D, V, G).
    pub entry_lo: [u64; 2],
    // Derived lookup fields
    global: bool,
    vpn_mask: u64,
    offset_mask: u64,
    select_bit: u64,
}

impl TlbEntry {
    /// Build an entry from the COP0 register values (TLBWI/TLBWR).
    pub fn from_regs(page_mask: u64, entry_hi: u64, lo0: u64, lo1: u64) -> Self {
        // Only aligned mask pairs are meaningful: the hardware uses the odd
        // bit of each pair.
        let mut mask = page_mask & (0b1010_1010_1010 << 13);
        mask |= mask >> 1;
        let offset_mask = (mask | 0x1FFF) >> 1;
        let vpn_mask = !(mask | 0x1FFF) & 0xFF_FFFF_FFFF; // bits 39..13
        let global = lo0 & lo1 & 1 != 0;
        Self {
            page_mask: mask,
            entry_hi: (entry_hi & (0xC000_0000_0000_00FF | vpn_mask)),
            entry_lo: [lo0 & 0x03FF_FFFE, lo1 & 0x03FF_FFFE],
            global,
            vpn_mask,
            offset_mask,
            select_bit: offset_mask + 1,
        }
    }

    /// EntryLo value as read back by TLBR (G is reported in both halves).
    pub fn read_lo(&self, odd: usize) -> u64 {
        self.entry_lo[odd] | self.global as u64
    }

    pub fn is_global(&self) -> bool {
        self.global
    }

    fn matches(&self, vaddr: u64, asid: u8) -> bool {
        if !self.global && (self.entry_hi as u8) != asid {
            return false;
        }
        if (vaddr & self.vpn_mask) != (self.entry_hi & self.vpn_mask) {
            return false;
        }
        (vaddr >> 62) == (self.entry_hi >> 62)
    }
}

/// Result of a TLB lookup.
pub(crate) enum Lookup {
    Hit {
        paddr: u32,
        dirty: bool,
        cached: bool,
    },
    Invalid,
    Miss,
}

/// The joint TLB.
#[derive(Clone, Debug, Serialize, Deserialize)]
pub struct Tlb {
    pub entries: [TlbEntry; TLB_ENTRIES],
    /// Index of the most recently matched entry (lookup accelerator).
    #[serde(skip)]
    last: usize,
}

impl Default for Tlb {
    fn default() -> Self {
        Self::new()
    }
}

impl Tlb {
    pub fn new() -> Self {
        let mut entries = [TlbEntry::default(); TLB_ENTRIES];
        for e in entries.iter_mut() {
            *e = TlbEntry::from_regs(0, 0, 0, 0);
        }
        Self { entries, last: 0 }
    }

    pub fn write(&mut self, index: usize, entry: TlbEntry) {
        if index < TLB_ENTRIES {
            self.entries[index] = entry;
        }
    }

    pub(crate) fn lookup(&self, vaddr: u64, asid: u8) -> Lookup {
        let e = &self.entries[self.last];
        if e.matches(vaddr, asid) {
            return Self::resolve(e, vaddr);
        }
        for e in self.entries.iter() {
            if e.matches(vaddr, asid) {
                return Self::resolve(e, vaddr);
            }
        }
        Lookup::Miss
    }

    /// Same as `lookup` but remembers the matching entry for the next access.
    pub(crate) fn lookup_mut(&mut self, vaddr: u64, asid: u8) -> Lookup {
        for (i, e) in self.entries.iter().enumerate() {
            if e.matches(vaddr, asid) {
                self.last = i;
                return Self::resolve(e, vaddr);
            }
        }
        Lookup::Miss
    }

    fn resolve(e: &TlbEntry, vaddr: u64) -> Lookup {
        let odd = (vaddr & e.select_bit != 0) as usize;
        let lo = e.entry_lo[odd];
        if lo & 2 == 0 {
            return Lookup::Invalid;
        }
        let pfn = (lo >> 6) & 0xFF_FFFF;
        let paddr = ((pfn << 12) | (vaddr & e.offset_mask)) as u32;
        Lookup::Hit {
            paddr,
            dirty: lo & 4 != 0,
            cached: (lo >> 3) & 7 != 2,
        }
    }

    /// TLBP: find the entry matching EntryHi (VPN2, R and ASID unless global).
    pub fn probe(&self, entry_hi: u64) -> Option<usize> {
        let asid = entry_hi as u8;
        self.entries.iter().position(|e| {
            let mask = !(e.page_mask | 0x1FFF) & 0xFF_FFFF_FFFF;
            (e.entry_hi & mask) == (entry_hi & mask)
                && (e.entry_hi >> 62) == (entry_hi >> 62)
                && (e.global || (e.entry_hi as u8) == asid)
        })
    }
}

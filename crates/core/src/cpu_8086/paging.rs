//! Paging: two-level page tables, TLB and page faults
//!
//! With CR0.PG set every linear address goes through the page directory at
//! CR3 and a page table to a physical 4 KB frame. Translations are cached in
//! a direct-mapped TLB that CR3 writes, CR0 writes and INVLPG flush.
//!
//! A failed translation records #PF (vector 14) with CR2 = linear address
//! and the error code (P, W/R, U/S). The access itself reads 0 or is
//! dropped; `step` rolls the instruction back and delivers the fault, so the
//! instruction restarts once the handler has mapped the page.
//!
//! Accessed bits are set in both levels on a walk, the dirty bit in the
//! page table entry on the first write through it. Supervisor writes ignore
//! read-only pages unless CR0.WP is set (486+).
//!
//! With CR4.PSE an entry of the page directory can map 4 MB itself. The TLB
//! has them in pieces of 4 KB. With CR4.PGE (Pentium II) global pages stay in
//! the TLB when CR3 is written.
//!
//! With CR4.PAE (Pentium II) entries have 64 bits, for physical addresses of 36,
//! and there is a third level: the four entries of the page directory pointer
//! table, which the processor reads when CR3 is written. Large pages have 2 MB
//! then. Without it an entry for 4 MB can have an address of 36 bits (PSE-36).
//! No machine here has anything above 4 GB.

use super::{Cpu8086, Memory8086};

/// Page fault vector
pub(crate) const EXC_PF: u8 = 14;

const PTE_P: u32 = 0x001;
const PTE_W: u32 = 0x002;
const PTE_U: u32 = 0x004;
const PTE_A: u32 = 0x020;
const PTE_D: u32 = 0x040;
/// In the page directory: a page of 4 MB
const PDE_PS: u32 = 0x080;
const PTE_G: u32 = 0x100;

/// CR0.PG
pub(crate) const CR0_PG: u32 = 0x8000_0000;
/// CR4.PSE: pages of 4 MB
pub(crate) const CR4_PSE: u32 = 1 << 4;
/// CR4.PAE: entries of 64 bits
pub(crate) const CR4_PAE: u32 = 1 << 5;
/// CR4.PGE: global pages
pub(crate) const CR4_PGE: u32 = 1 << 7;
/// The bits of CR4 that change what the page tables mean
pub(crate) const CR4_PAGING: u32 = CR4_PSE | CR4_PAE | CR4_PGE;
/// Where physical addresses above 4 GB lead: a page without memory or device
const NOWHERE: u32 = 0xFEFF_F000;
/// CR0.WP (486+): supervisor writes honour read-only pages
const CR0_WP: u32 = 0x0001_0000;

const TLB_SIZE: usize = 256;

/// One cached translation
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct TlbEntry {
    /// Linear page number + 1 (0 = empty)
    tag: u32,
    /// Physical frame base
    frame: u32,
    /// Effective user/writable bits of both levels
    user: bool,
    writable: bool,
    /// The dirty bit is already set in the page table entry
    dirty: bool,
    /// Part of a 4 MB page
    #[serde(default)]
    large: bool,
    /// Stays when CR3 is written
    #[serde(default)]
    global: bool,
}

/// The entries of the page tables for a linear address
struct Entries {
    /// In the page directory, with its address
    directory: (u32, u64),
    /// The last one, which has the address of the page. It is the same one for a
    /// large page.
    last: (u32, u64),
    large: bool,
}

impl Entries {
    fn is_present(&self) -> bool {
        self.last.1 & PTE_P as u64 != 0
    }
}

/// Direct-mapped translation lookaside buffer
#[derive(Debug, Clone)]
pub struct Tlb {
    entries: Box<[TlbEntry; TLB_SIZE]>,
}

impl Default for Tlb {
    fn default() -> Self {
        Self {
            entries: Box::new([TlbEntry::default(); TLB_SIZE]),
        }
    }
}

/// In a save state: the entries that are in use
impl serde::Serialize for Tlb {
    fn serialize<S: serde::Serializer>(&self, s: S) -> Result<S::Ok, S::Error> {
        s.collect_seq(self.entries.iter().filter(|entry| entry.tag != 0))
    }
}

impl<'de> serde::Deserialize<'de> for Tlb {
    fn deserialize<D: serde::Deserializer<'de>>(d: D) -> Result<Self, D::Error> {
        let mut tlb = Self::default();
        for entry in Vec::<TlbEntry>::deserialize(d)? {
            if let Some(page) = entry.tag.checked_sub(1) {
                tlb.entries[page as usize % TLB_SIZE] = entry;
            }
        }
        Ok(tlb)
    }
}

impl Tlb {
    /// Drop every cached translation
    pub fn flush(&mut self) {
        self.entries.fill(TlbEntry::default());
    }

    /// Drop every cached translation but those of global pages
    fn flush_local(&mut self) {
        for entry in self.entries.iter_mut().filter(|entry| !entry.global) {
            *entry = TlbEntry::default();
        }
    }

    /// Drop all pieces of the 4 MB page holding `lin`
    fn flush_large_page(&mut self, lin: u32) {
        for entry in self.entries.iter_mut() {
            if entry.large && entry.tag.wrapping_sub(1) >> 10 == lin >> 22 {
                *entry = TlbEntry::default();
            }
        }
    }

    /// Drop the translation of the page holding `lin`
    pub fn flush_page(&mut self, lin: u32) {
        let page = lin >> 12;
        let e = &mut self.entries[page as usize % TLB_SIZE];
        if e.tag == page + 1 {
            *e = TlbEntry::default();
        }
    }
}

/// Kind of memory access, for the page fault error code
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(crate) enum Access {
    Read,
    Write,
}

/// The segment registers at the start of an emulated firmware routine
/// ([`Cpu8086::begin_firmware_call`])
#[derive(Debug, Clone, Copy)]
pub struct FirmwareCall {
    segments: [u16; 6],
    caches: [super::SegmentCache; 6],
    cache_dirty: bool,
}

impl<M: Memory8086> Cpu8086<M> {
    /// Drop every cached translation
    pub(crate) fn flush_tlb(&mut self) {
        self.tlb.flush();
        self.fast.flush_pages();
    }

    /// CR3 was written: drop every cached translation but the global ones
    pub(crate) fn flush_local_tlb(&mut self) {
        self.tlb.flush_local();
        self.fast.flush_pages();
    }

    /// Drop the translation of the page holding `lin`
    pub(crate) fn flush_tlb_page(&mut self, lin: u32) {
        self.tlb.flush_page(lin);
        if self.cr4 & (CR4_PSE | CR4_PAE) == 0 {
            self.fast.flush_page(lin);
        } else {
            self.tlb.flush_large_page(lin);
            self.fast.flush_pages();
        }
    }

    fn has_long_entries(&self) -> bool {
        self.cr4 & CR4_PAE != 0
    }

    /// Read the page directory pointers for a new value of a control register, if
    /// CR4 says that paging uses them. False, with #GP, if one of them has bits that
    /// must be 0.
    pub(crate) fn load_page_directory_pointers(&mut self, cr3: u32, cr4: u32) -> bool {
        if cr4 & CR4_PAE == 0 {
            return true;
        }
        let table = cr3 & !31;
        let entries: [u64; 4] = std::array::from_fn(|i| self.phys_read64(table + 8 * i as u32));
        const RESERVED: u64 = !0xF_FFFF_FE19;
        if entries.iter().any(|e| e & 1 != 0 && e & RESERVED != 0) {
            self.raise_gp(0);
            return false;
        }
        self.pdpt = entries;
        true
    }

    /// Walk through the page tables. If the page is not present, neither is
    /// [`Entries::last`].
    fn entries(&self, lin: u32) -> Entries {
        let missing = Entries {
            directory: (0, 0),
            last: (0, 0),
            large: false,
        };
        let long = self.has_long_entries();
        let read = |at: u32| {
            if long {
                self.phys_read64(at)
            } else {
                self.phys_read32(at) as u64
            }
        };
        // Tables above 4 GB are nowhere
        let table = |entry: u64| (entry & 0xF_FFFF_F000).try_into().unwrap_or(NOWHERE);
        let at = if long {
            let pointer = self.pdpt[lin as usize >> 30];
            if pointer & PTE_P as u64 == 0 {
                return missing;
            }
            table(pointer) | (lin >> 18) & 0xFF8
        } else {
            (self.cr3 & 0xFFFF_F000) | (lin >> 20) & 0xFFC
        };
        let directory = (at, read(at));
        if directory.1 & PTE_P as u64 == 0 {
            return missing;
        }
        if directory.1 & PDE_PS as u64 != 0 && (long || self.cr4 & CR4_PSE != 0) {
            return Entries {
                directory,
                last: directory,
                large: true,
            };
        }
        let at = if long {
            table(directory.1) | (lin >> 9) & 0xFF8
        } else {
            table(directory.1) | (lin >> 10) & 0xFFC
        };
        Entries {
            directory,
            last: (at, read(at)),
            large: false,
        }
    }

    /// Paging is enabled (CR0.PG with CR0.PE)
    #[inline]
    pub(crate) fn paging(&self) -> bool {
        self.cr0_high & CR0_PG != 0 && self.in_protected_mode()
    }

    /// Translate a linear address. `supervisor` forces a CPL 0 access
    /// (descriptor tables, TSS, stacks during privilege changes). Returns
    /// `None` and records #PF when the page is not accessible.
    #[inline]
    pub(crate) fn translate(&mut self, lin: u32, access: Access, supervisor: bool) -> Option<u32> {
        if !self.paging() {
            return Some(lin & self.address_mask());
        }
        let user = !supervisor && self.cpl() == 3;
        let write = access == Access::Write;
        let page = lin >> 12;
        let idx = page as usize % TLB_SIZE;
        let e = self.tlb.entries[idx];
        if e.tag == page + 1
            && (!user || e.user)
            && (!write || (e.dirty && self.write_allowed(e.writable, user)))
        {
            return Some(e.frame | (lin & 0xFFF));
        }
        self.walk(lin, write, user)
    }

    fn write_allowed(&self, writable: bool, user: bool) -> bool {
        writable
            || (!user && (self.cr0_high & CR0_WP == 0 || !self.model.supports_80486_instructions()))
    }

    fn walk(&mut self, lin: u32, write: bool, user: bool) -> Option<u32> {
        let entries = self.entries(lin);
        if !entries.is_present() {
            return self.page_fault(lin, false, write, user);
        }
        let large = entries.large;
        // All bits but the address are in the lower half
        let (pde_addr, pde) = (entries.directory.0, entries.directory.1 as u32);
        let (pte_addr, pte) = (entries.last.0, entries.last.1 as u32);
        let u = pde & pte & PTE_U != 0;
        let w = pde & pte & PTE_W != 0;
        if (user && !u) || (write && !self.write_allowed(w, user)) {
            return self.page_fault(lin, true, write, user);
        }
        if pde & PTE_A == 0 && !large {
            self.phys_write32(pde_addr, pde | PTE_A);
        }
        let new_pte = pte | PTE_A | if write { PTE_D } else { 0 };
        if new_pte != pte {
            self.phys_write32(pte_addr, new_pte);
        }
        let frame = self.frame(&entries, lin);
        let page = lin >> 12;
        self.tlb.entries[page as usize % TLB_SIZE] = TlbEntry {
            tag: page + 1,
            frame,
            user: u,
            writable: w,
            dirty: new_pte & PTE_D != 0,
            large,
            global: pte & PTE_G != 0 && self.cr4 & CR4_PGE != 0,
        };
        Some(frame | (lin & 0xFFF))
    }

    /// The 4 KB at `lin` in its page
    fn frame(&self, entries: &Entries, lin: u32) -> u32 {
        let (entry, lin) = (entries.last.1, lin as u64);
        let frame = match (entries.large, self.has_long_entries()) {
            (false, _) => entry & 0xF_FFFF_F000,
            (true, true) => entry & 0xF_FFE0_0000 | lin & 0x001F_F000,
            // Bits 32 to 35 of the address are in bits 13 to 16
            (true, false) if self.model.supports_p6_instructions() => {
                entry & 0xFFC0_0000 | (entry & 0x1_E000) << 19 | lin & 0x003F_F000
            }
            (true, false) => entry & 0xFFC0_0000 | lin & 0x003F_F000,
        };
        frame.try_into().unwrap_or(NOWHERE)
    }

    fn page_fault(&mut self, lin: u32, present: bool, write: bool, user: bool) -> Option<u32> {
        if self.pending_fault.is_none() {
            self.cr2 = lin;
            let err = present as u16 | (write as u16) << 1 | (user as u16) << 2;
            self.raise(EXC_PF, Some(err));
        }
        None
    }

    fn phys_read32(&self, addr: u32) -> u32 {
        (0..4).fold(0, |v, i| {
            v | (self.memory.read(addr.wrapping_add(i)) as u32) << (8 * i)
        })
    }

    fn phys_read64(&self, addr: u32) -> u64 {
        self.phys_read32(addr) as u64 | (self.phys_read32(addr.wrapping_add(4)) as u64) << 32
    }

    fn phys_write32(&mut self, addr: u32, v: u32) {
        for i in 0..4 {
            self.memory
                .write(addr.wrapping_add(i), (v >> (8 * i)) as u8);
        }
    }

    /// Read a byte at a linear address (paged)
    #[inline]
    pub(crate) fn paged_read8(&mut self, lin: u32, supervisor: bool) -> u8 {
        match self.translate(lin, Access::Read, supervisor) {
            Some(p) => self.memory.read(p),
            None => 0,
        }
    }

    /// Write a byte at a linear address (paged). Dropped while a fault is
    /// pending so a faulting instruction leaves memory unchanged after it.
    #[inline]
    pub(crate) fn paged_write8(&mut self, lin: u32, v: u8, supervisor: bool) {
        if self.pending_fault.is_some() && self.paging() {
            return;
        }
        if let Some(p) = self.translate(lin, Access::Write, supervisor) {
            self.memory.write(p, v);
        }
    }

    /// Physical address for a write at `lin` made on behalf of the running
    /// code by an emulated firmware routine (HLE BIOS in virtual-8086
    /// mode). Sets the accessed and dirty bits like a CPU write but never
    /// faults; `None` if the page is not present.
    pub fn firmware_write_address(&mut self, lin: u32) -> Option<u32> {
        if !self.paging() {
            return Some(lin & self.address_mask());
        }
        let entries = self.entries(lin);
        if !entries.is_present() {
            return None;
        }
        let (pde_addr, pde) = (entries.directory.0, entries.directory.1 as u32);
        let (pte_addr, pte) = (entries.last.0, entries.last.1 as u32);
        if pde & PTE_A == 0 && !entries.large {
            self.phys_write32(pde_addr, pde | PTE_A);
        }
        if pte & (PTE_A | PTE_D) != PTE_A | PTE_D {
            self.phys_write32(pte_addr, pte | PTE_A | PTE_D);
        }
        Some(self.frame(&entries, lin) | (lin & 0xFFF))
    }

    /// An emulated firmware routine is about to run in place of the
    /// instruction at CS:IP. Returns the state [`Self::firmware_page_fault`]
    /// needs to undo it.
    pub fn begin_firmware_call(&mut self) -> FirmwareCall {
        self.instruction_start_ip = self.ip;
        self.instruction_start_sp = self.sp;
        self.fault_snapshot = [
            self.ax, self.bx, self.cx, self.dx, self.si, self.di, self.bp, self.flags,
        ];
        FirmwareCall {
            segments: std::array::from_fn(|i| self.seg_value(i)),
            caches: self.seg_cache,
            cache_dirty: self.cache_dirty,
        }
    }

    /// The firmware routine started with [`Self::begin_firmware_call`]
    /// touched a page at `lin` that is not present: page fault at its first
    /// instruction, with the general and segment registers it was called
    /// with. The operating system maps the page and the routine runs again.
    pub fn firmware_page_fault(&mut self, call: FirmwareCall, lin: u32, write: bool) {
        for (idx, v) in call.segments.into_iter().enumerate() {
            self.set_seg_value(idx, v);
        }
        (self.seg_cache, self.cache_dirty) = (call.caches, call.cache_dirty);
        self.page_fault(lin, false, write, true);
        self.deliver_pending_fault();
    }

    /// Linear address to physical without side effects (debuggers);
    /// `None` if not mapped
    pub fn debug_translate(&self, lin: u32) -> Option<u32> {
        if !self.paging() {
            return Some(lin & self.address_mask());
        }
        let entries = self.entries(lin);
        entries
            .is_present()
            .then(|| self.frame(&entries, lin) | (lin & 0xFFF))
    }
}

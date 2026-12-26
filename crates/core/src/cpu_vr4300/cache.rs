//! VR4300 primary caches.
//!
//! - Instruction cache: 16 KiB, direct mapped, 512 lines of 32 bytes.
//! - Data cache: 8 KiB, direct mapped, write-back, 512 lines of 16 bytes.
//!
//! Both are virtually indexed and physically tagged. Lines are filled and
//! written back with burst accesses on the system bus. The cache contents
//! are only visible to software through stale data (e.g. after DMA or
//! uncached writes) and the CACHE instruction, but games rely on the
//! write-back behaviour, so they are modelled exactly.
//!
//! Next to what the hardware has, both caches keep a value per line with
//! which native code (`jit.rs`) recognises a hit in one comparison: the
//! number of an instruction line's contents and the virtual page of a data
//! line.

use serde::{Deserialize, Serialize};
#[cfg(vr4300_jit)]
use std::collections::HashMap;

/// Tag of a physical address (bits 31..12).
#[inline]
pub(crate) fn tag_of(paddr: u32) -> u32 {
    paddr & !0xFFF
}

/// One instruction cache line.
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct ILine {
    pub tag: u32,
    pub valid: bool,
    pub words: [u32; 8],
}

impl ILine {
    #[inline]
    pub fn hit(&self, paddr: u32) -> bool {
        self.valid && self.tag == tag_of(paddr)
    }
}

/// One data cache line (bytes in big-endian memory order).
#[derive(Clone, Copy, Default, Serialize, Deserialize)]
pub struct DLine {
    pub tag: u32,
    pub valid: bool,
    pub dirty: bool,
    pub bytes: [u8; 16],
}

/// Instruction cache.
pub struct ICache {
    pub(crate) lines: Box<[ILine; 512]>,
    /// Number of what each line holds (see [`Contents`]). 0: the line is not
    /// valid, or holds nothing the recompiler can use.
    #[cfg(vr4300_jit)]
    pub(crate) ids: [u32; 512],
    #[cfg(vr4300_jit)]
    contents: Contents,
}

impl ICache {
    pub fn new() -> Self {
        Self {
            lines: Box::new([ILine::default(); 512]),
            #[cfg(vr4300_jit)]
            ids: [0; 512],
            #[cfg(vr4300_jit)]
            contents: Contents::new(),
        }
    }

    /// Replace all lines (cold reset, save states). Contents keep the
    /// numbers they got before, and with them their native code.
    pub(crate) fn load(&mut self, lines: &[ILine; 512]) {
        *self.lines = *lines;
        #[cfg(vr4300_jit)]
        for (idx, l) in lines.iter().enumerate() {
            self.ids[idx] = if l.valid {
                self.contents.number(Self::line_addr(idx, l.tag), &l.words)
            } else {
                0
            };
        }
    }

    /// Put `words`, read from the line at `paddr`, into line `idx`.
    pub(crate) fn fill(&mut self, idx: usize, paddr: u32, words: [u32; 8]) {
        #[cfg(vr4300_jit)]
        {
            self.ids[idx] = self.contents.number(paddr, &words);
        }
        self.lines[idx] = ILine {
            tag: tag_of(paddr),
            valid: true,
            words,
        };
    }

    /// The tag or the valid flag of line `idx` changed without a fill.
    #[inline]
    pub(crate) fn retagged(&mut self, idx: usize) {
        #[cfg(vr4300_jit)]
        {
            self.ids[idx] = 0;
        }
        #[cfg(not(vr4300_jit))]
        let _ = idx;
    }

    /// Number of `words` at the line of `paddr`, in the cache or not.
    #[cfg(vr4300_jit)]
    pub(crate) fn number(&mut self, paddr: u32, words: &[u32; 8]) -> u32 {
        self.contents.number(paddr, words)
    }

    #[inline]
    pub fn index(vaddr: u64) -> usize {
        (vaddr >> 5) as usize & 0x1FF
    }

    /// Physical address of the line at `index` with tag `tag`.
    #[inline]
    pub fn line_addr(index: usize, tag: u32) -> u32 {
        tag | ((index as u32) << 5 & 0xFE0)
    }
}

impl Default for ICache {
    fn default() -> Self {
        Self::new()
    }
}

/// Memory the recompiler takes code from: the most RAM a Nintendo 64 has.
#[cfg(vr4300_jit)]
pub(crate) const CODE_MEMORY: usize = 8 << 20;

/// Numbers the contents of instruction cache lines: eight words at one
/// physical address always get the same number, other words or another
/// address another one. Native code is made from numbered lines, so it can
/// see that a line holds its code again after the line was replaced (the
/// cache is far smaller than a game's code) without comparing the words.
#[cfg(vr4300_jit)]
struct Contents {
    /// Per line of memory the words it was last seen with and their number
    /// (0: none yet). Zeroed memory costs nothing until it is written.
    last: Vec<u32>,
    /// What lines were seen with before (code overlays).
    older: HashMap<(u32, [u32; 8]), u32>,
    count: u32,
}

#[cfg(vr4300_jit)]
impl Contents {
    /// Entries of `older` at which it starts again: what is forgotten gets a
    /// new number, and with it new native code, when it comes back.
    const MAX_OLDER: usize = 1 << 17;

    fn new() -> Self {
        Self {
            last: vec![0; CODE_MEMORY / 32 * 9],
            older: HashMap::new(),
            count: 0,
        }
    }

    #[inline]
    fn number(&mut self, paddr: u32, words: &[u32; 8]) -> u32 {
        let line = paddr as usize >> 5;
        let Some(last) = self.last.get(9 * line..9 * line + 9) else {
            return 0;
        };
        if last[8] != 0 && last[..8] == words[..] {
            return last[8];
        }
        self.changed(line, words)
    }

    /// `line` holds other words than when it was last seen.
    #[cold]
    fn changed(&mut self, line: usize, words: &[u32; 8]) -> u32 {
        let last = &mut self.last[9 * line..9 * line + 9];
        if last[8] != 0 {
            if self.older.len() >= Self::MAX_OLDER {
                self.older.clear();
            }
            let mut old = [0; 8];
            old.copy_from_slice(&last[..8]);
            self.older.insert((line as u32, old), last[8]);
        }
        let number = match self.older.remove(&(line as u32, *words)) {
            Some(n) => n,
            None if self.count == u32::MAX => 0,
            None => {
                self.count += 1;
                self.count
            }
        };
        last[..8].copy_from_slice(words);
        last[8] = number;
        number
    }
}

/// State of a data cache line, without its bytes.
#[derive(Clone, Copy)]
#[repr(C)]
pub(crate) struct DTag {
    /// Virtual page (bits 63..12) at which kernel code reaches the line for
    /// loads and stores without an exception, [`Self::NO_PAGE`] for none: an
    /// aligned address in this page that has this line's index is a hit.
    pub(crate) page: u64,
    pub(crate) tag: u32,
    pub(crate) valid: bool,
    pub(crate) dirty: bool,
}

impl DTag {
    /// Differs from every page, also with alignment bits added.
    pub(crate) const NO_PAGE: u64 = 0x10;

    const EMPTY: Self = Self {
        page: Self::NO_PAGE,
        tag: 0,
        valid: false,
        dirty: false,
    };

    /// The KSEG0 page of a valid line.
    #[inline]
    fn kseg0_page(&self) -> u64 {
        if self.valid && self.tag < 0x2000_0000 {
            0xFFFF_FFFF_8000_0000 | u64::from(self.tag)
        } else {
            Self::NO_PAGE
        }
    }
}

/// Data cache.
#[repr(C, align(16))]
pub struct DCache {
    pub(crate) tags: [DTag; 512],
    pub(crate) data: [u8; 8192],
    /// Some line's page may be TLB-mapped.
    mapped: bool,
}

impl DCache {
    pub fn new() -> Self {
        Self {
            tags: [DTag::EMPTY; 512],
            data: [0; 8192],
            mapped: false,
        }
    }

    #[inline]
    pub fn index(vaddr: u64) -> usize {
        (vaddr >> 4) as usize & 0x1FF
    }

    #[inline]
    pub fn line_addr(index: usize, tag: u32) -> u32 {
        tag | ((index as u32) << 4 & 0xFF0)
    }

    /// Line `idx` holds the memory at `paddr`.
    #[inline]
    pub(crate) fn hit(&self, idx: usize, paddr: u32) -> bool {
        self.tags[idx].valid && self.tags[idx].tag == tag_of(paddr)
    }

    /// Bytes of line `idx`.
    #[inline]
    pub(crate) fn bytes(&self, idx: usize) -> &[u8; 16] {
        self.data[16 * idx..16 * idx + 16].try_into().unwrap()
    }

    /// `N` bytes at `paddr` from line `idx`, which holds them.
    #[inline(always)]
    pub(crate) fn read<const N: usize>(&self, idx: usize, paddr: u32) -> [u8; N] {
        let at = 16 * idx + (paddr & 15) as usize;
        self.data[at..at + N].try_into().unwrap()
    }

    /// Store `bytes` at `paddr` in line `idx`, which holds that memory.
    #[inline(always)]
    pub(crate) fn write<const N: usize>(&mut self, idx: usize, paddr: u32, bytes: [u8; N]) {
        let at = 16 * idx + (paddr & 15) as usize;
        self.data[at..at + N].copy_from_slice(&bytes);
        self.tags[idx].dirty = true;
    }

    /// Put `bytes`, read from the line at `paddr`, into line `idx`.
    #[inline]
    pub(crate) fn fill(&mut self, idx: usize, paddr: u32, bytes: &[u8; 16]) {
        self.data[16 * idx..16 * idx + 16].copy_from_slice(bytes);
        self.set_tag(idx, tag_of(paddr), true);
        self.tags[idx].dirty = false;
    }

    /// Change tag and valid flag of line `idx`.
    #[inline]
    pub(crate) fn set_tag(&mut self, idx: usize, tag: u32, valid: bool) {
        let t = &mut self.tags[idx];
        t.tag = tag;
        t.valid = valid;
        t.page = t.kseg0_page();
    }

    /// Kernel code reached the valid line `idx` at `vaddr`, in a page it can
    /// read and write.
    #[inline]
    pub(crate) fn reached_at(&mut self, idx: usize, vaddr: u64) {
        let page = vaddr & !0xFFF;
        let t = &mut self.tags[idx];
        if t.page != page {
            t.page = page;
            self.mapped = true;
        }
    }

    /// The address translation changed: forget TLB-mapped pages.
    #[inline]
    pub(crate) fn translation_changed(&mut self) {
        if self.mapped {
            self.mapped = false;
            for t in self.tags.iter_mut() {
                t.page = t.kseg0_page();
            }
        }
    }

    /// Contents of line `idx`, for save states.
    pub fn line(&self, idx: usize) -> DLine {
        let t = &self.tags[idx];
        DLine {
            tag: t.tag,
            valid: t.valid,
            dirty: t.dirty,
            bytes: *self.bytes(idx),
        }
    }

    /// Set line `idx` to what [`Self::line`] gave.
    pub(crate) fn set_line(&mut self, idx: usize, line: &DLine) {
        self.data[16 * idx..16 * idx + 16].copy_from_slice(&line.bytes);
        self.set_tag(idx, line.tag, line.valid);
        self.tags[idx].dirty = line.dirty;
    }
}

impl Default for DCache {
    fn default() -> Self {
        Self::new()
    }
}

/// TagLo value for a line: PTagLo (bits 27..8) and PState (bits 7..6).
#[inline]
pub(crate) fn tag_lo(tag: u32, state: u32) -> u64 {
    (((tag >> 4) & 0x0FFF_FF00) | (state << 6)) as u64
}

/// Physical tag stored in TagLo.
#[inline]
pub(crate) fn tag_from_tag_lo(tag_lo: u64) -> u32 {
    ((tag_lo as u32) & 0x0FFF_FF00) << 4
}

#[cfg(all(test, vr4300_jit))]
mod tests {
    use super::*;

    /// Contents keep their number while other code takes their place.
    #[test]
    fn contents_are_recognised_again() {
        let mut c = Contents::new();
        let (a, b) = ([1; 8], [2; 8]);
        let first = c.number(0x1000, &a);
        assert_ne!(first, 0);
        assert_eq!(c.number(0x1000, &a), first);
        let elsewhere = c.number(0x1020, &a);
        let second = c.number(0x1000, &b);
        assert!(second != first && elsewhere != first && second != elsewhere);
        assert_eq!(c.number(0x1000, &a), first);
        assert_eq!(c.number(0x1000, &b), second);
        // Not RAM.
        assert_eq!(c.number(0x1FC0_0000, &a), 0);
    }
}

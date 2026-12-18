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

/// Tag of a physical address (bits 31..12).
#[inline]
pub(crate) fn tag_of(paddr: u32) -> u32 {
    paddr & !0xFFF
}

/// One instruction cache line.
#[derive(Clone, Copy, Default)]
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
#[derive(Clone, Copy, Default)]
pub struct DLine {
    pub tag: u32,
    pub valid: bool,
    pub dirty: bool,
    pub bytes: [u8; 16],
}

impl DLine {
    #[inline]
    pub fn hit(&self, paddr: u32) -> bool {
        self.valid && self.tag == tag_of(paddr)
    }
}

/// Instruction cache.
pub struct ICache {
    pub lines: Box<[ILine; 512]>,
}

impl ICache {
    pub fn new() -> Self {
        Self {
            lines: Box::new([ILine::default(); 512]),
        }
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

/// Data cache.
pub struct DCache {
    pub lines: Box<[DLine; 512]>,
}

impl DCache {
    pub fn new() -> Self {
        Self {
            lines: Box::new([DLine::default(); 512]),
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

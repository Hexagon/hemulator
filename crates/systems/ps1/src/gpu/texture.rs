//! Texture fetching through the texture cache and the CLUT cache.
//!
//! Both caches keep what they hold when VRAM changes. Programs clear them with
//! GP0(01h). Transfers and copies clear the texture cache too, fills and drawing
//! do not.

use super::{raster::TexSource, Gpu, TextureDepth, VRAM_WIDTH};

const LINES: usize = 256;
/// VRAM halfwords in a line
const LINE_SIZE: usize = 4;
/// Tag of an empty line
const EMPTY: u32 = u32::MAX;

/// 2 KB, direct mapped. A line holds four halfwords of VRAM. The cache covers
/// 64x64 texels of a 4-bit texture, 64x32 of an 8-bit one and 32x32 of a 15-bit one.
#[derive(Clone, serde::Serialize, serde::Deserialize)]
pub(super) struct TextureCache {
    /// Per line: index in VRAM of its first halfword
    #[serde(with = "emu_core::serde_state::big_array")]
    tags: [u32; LINES],
    #[serde(with = "emu_core::serde_state::big_array")]
    data: [u16; LINES * LINE_SIZE],
}

impl Default for TextureCache {
    fn default() -> Self {
        Self {
            tags: [EMPTY; LINES],
            data: [0; LINES * LINE_SIZE],
        }
    }
}

impl TextureCache {
    pub(super) fn clear(&mut self) {
        self.tags = [EMPTY; LINES];
    }

    /// The halfword at a position in VRAM
    #[inline]
    fn read(&mut self, vram: &[u16], x: u32, y: u32, depth: TextureDepth) -> u16 {
        let (x, y) = ((x & 0x3FF) as usize, (y & 0x1FF) as usize);
        let line = match depth {
            TextureDepth::T4Bit => (y % 64) * 4 + x / LINE_SIZE % 4,
            TextureDepth::T8Bit | TextureDepth::T15Bit => (y % 32) * 8 + x / LINE_SIZE % 8,
        };
        let start = y * VRAM_WIDTH + x / LINE_SIZE * LINE_SIZE;
        let cached = &mut self.data[line * LINE_SIZE..][..LINE_SIZE];
        if self.tags[line] != start as u32 {
            self.tags[line] = start as u32;
            cached.copy_from_slice(&vram[start..][..LINE_SIZE]);
        }
        cached[x % LINE_SIZE]
    }
}

impl Gpu {
    /// Fetch a texel (16-bit VRAM value, CLUT resolved) after the texture
    /// window.
    #[inline]
    pub(super) fn fetch_texel(&mut self, u: i32, v: i32, tex: &TexSource) -> u16 {
        let window = |at: i32, mask: u8, offset: u8| {
            u32::from(at as u8 & !(mask * 8) | ((offset & mask) * 8))
        };
        let u = window(u, self.tex_window_mask_x, self.tex_window_offset_x);
        let v = window(v, self.tex_window_mask_y, self.tex_window_offset_y);
        let texels_per_halfword = match tex.depth {
            TextureDepth::T4Bit => 4,
            TextureDepth::T8Bit => 2,
            TextureDepth::T15Bit => 1,
        };
        let x = tex.page_x + u / texels_per_halfword;
        let halfword = self
            .texture_cache
            .read(&self.vram, x, tex.page_y + v, tex.depth);
        // Palette entries come from the CLUT cache (see `load_clut`).
        let index = match tex.depth {
            TextureDepth::T4Bit => halfword >> (u % 4 * 4) & 0xF,
            TextureDepth::T8Bit => halfword >> (u % 2 * 8) & 0xFF,
            TextureDepth::T15Bit => return halfword,
        };
        self.clut_cache.get(index as usize).copied().unwrap_or(0)
    }

    /// Fill the CLUT cache for a 4/8-bit textured primitive: reload when
    /// the CLUT position differs or more entries are needed than cached.
    pub(super) fn load_clut(&mut self, tex: &TexSource) {
        let needed = match tex.depth {
            TextureDepth::T4Bit => 16,
            TextureDepth::T8Bit => 256,
            TextureDepth::T15Bit => return,
        };
        if self.clut_cache.len() >= needed && self.clut_cache_tag == tex.clut_attr {
            return;
        }
        let row = (tex.clut_y & 0x1FF) as usize * VRAM_WIDTH;
        self.clut_cache = (0..needed as u32)
            .map(|i| self.vram[row + ((tex.clut_x + i) & 0x3FF) as usize])
            .collect();
        self.clut_cache_tag = tex.clut_attr;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_cache_keeps_old_texels() {
        let mut vram = vec![1u16; VRAM_WIDTH * 512];
        let mut cache = TextureCache::default();
        let depth = TextureDepth::T4Bit;
        assert_eq!(cache.read(&vram, 5, 9, depth), 1);
        vram.fill(2);
        assert_eq!(cache.read(&vram, 7, 9, depth), 1, "same line");
        assert_eq!(cache.read(&vram, 8, 9, depth), 2, "next line");
        assert_eq!(cache.read(&vram, 5 + 16, 9, depth), 2, "takes the place");
        assert_eq!(cache.read(&vram, 5, 9, depth), 2);
        vram.fill(3);
        assert_eq!(cache.read(&vram, 5, 9 + 32, depth), 3);
        assert_eq!(cache.read(&vram, 5, 9, depth), 2, "64 rows in 4-bit mode");
        cache.clear();
        assert_eq!(cache.read(&vram, 5, 9, depth), 3);
    }
}

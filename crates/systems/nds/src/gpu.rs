//! VRAM and the display capture. The 2D engines are in `gpu2d`, the 3D engine in `gpu3d`.

pub const WIDTH: usize = 256;
pub const HEIGHT: usize = 192;

const KB: usize = 1024;
/// Sizes of VRAM banks A to I
const BANK_SIZES: [usize; 9] = [
    128 * KB,
    128 * KB,
    128 * KB,
    128 * KB,
    64 * KB,
    16 * KB,
    16 * KB,
    32 * KB,
    16 * KB,
];
/// Where each bank is in the LCDC area ($06800000), as a plain bank
pub(crate) const LCDC_OFFSETS: [u32; 9] = [
    0, 0x2_0000, 0x4_0000, 0x6_0000, 0x8_0000, 0x9_0000, 0x9_4000, 0x9_8000, 0xA_0000,
];

/// What a bank is mapped as
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Region {
    Lcdc,
    BgA,
    ObjA,
    BgB,
    ObjB,
    /// Extended palettes: BG slots 0-3 of engine A and B, then OBJ
    BgExtA,
    BgExtB,
    ObjExtA,
    ObjExtB,
    /// 3D textures (512 KB in four slots) and their palettes (96 KB)
    Tex,
    TexPal,
    /// Banks C and D lent to the ARM7, at its $06000000
    Arm7,
}

const REGIONS: usize = 12;
/// Banks are mapped in pages of 16 KB
const PAGE: u32 = 0x4000;
/// Pages of each region, in the order of [`Region`]
const REGION_PAGES: [usize; REGIONS] = [41, 32, 16, 8, 8, 4, 2, 1, 1, 32, 6, 16];

/// Region of an ARM9 address from $06000000, and the offset in it
pub fn region_of(addr: u32) -> (Region, u32) {
    let offset = addr & 0xFF_FFFF;
    match offset >> 21 {
        0 => (Region::BgA, offset & 0x7_FFFF),
        1 => (Region::BgB, offset & 0x1_FFFF),
        2 => (Region::ObjA, offset & 0x3_FFFF),
        3 => (Region::ObjB, offset & 0x1_FFFF),
        _ => (Region::Lcdc, offset & 0xF_FFFF),
    }
}

/// Where VRAMCNT puts a bank, if somewhere the ARM9 or a 2D engine sees
fn mapping(bank: usize, control: u8) -> Option<(Region, u32)> {
    if control & 0x80 == 0 {
        return None;
    }
    let mst = control & if matches!(bank, 0 | 1 | 7 | 8) { 3 } else { 7 };
    let ofs = u32::from((control >> 3) & 3);
    let small = 0x4000 * (ofs & 1) + 0x1_0000 * (ofs >> 1);
    Some(match (bank, mst) {
        (_, 0) => (Region::Lcdc, LCDC_OFFSETS[bank]),
        (0..=3, 1) => (Region::BgA, 0x2_0000 * ofs),
        (0 | 1, 2) => (Region::ObjA, 0x2_0000 * (ofs & 1)),
        (0..=3, 3) => (Region::Tex, 0x2_0000 * ofs),
        (2 | 3, 2) => (Region::Arm7, 0x2_0000 * (ofs & 1)),
        (4, 3) => (Region::TexPal, 0),
        (5 | 6, 3) => (Region::TexPal, small),
        (2, 4) => (Region::BgB, 0),
        (3, 4) => (Region::ObjB, 0),
        (4, 1) => (Region::BgA, 0),
        (4, 2) => (Region::ObjA, 0),
        (4, 4) => (Region::BgExtA, 0),
        (5 | 6, 1) => (Region::BgA, small),
        (5 | 6, 2) => (Region::ObjA, small),
        (5 | 6, 4) => (Region::BgExtA, 0x4000 * (ofs & 1)),
        (5 | 6, 5) => (Region::ObjExtA, 0),
        (7, 1) => (Region::BgB, 0),
        (7, 2) => (Region::BgExtB, 0),
        (8, 1) => (Region::BgB, 0x8000),
        (8, 2) => (Region::ObjB, 0),
        (8, 3) => (Region::ObjExtB, 0),
        _ => return None,
    })
}

/// The nine VRAM banks and their VRAMCNT registers
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct Vram {
    #[serde(with = "bank_state")]
    banks: Vec<Vec<u8>>,
    control: [u8; 9],
    /// For each region and 16 KB page of it: the bank there and where in it
    #[serde(skip)]
    pages: Vec<Vec<Option<(u8, u32)>>>,
}

// Each bank is a separate compressed blob.
mod bank_state {
    use emu_core::serde_state::{blob, Blob};
    use serde::{ser::SerializeSeq, Deserialize, Deserializer, Serialize, Serializer};

    #[derive(Serialize)]
    struct Bank<'a>(#[serde(with = "blob")] &'a [u8]);

    pub fn serialize<S: Serializer>(banks: &[Vec<u8>], s: S) -> Result<S::Ok, S::Error> {
        let mut seq = s.serialize_seq(Some(banks.len()))?;
        for bank in banks {
            seq.serialize_element(&Bank(bank))?;
        }
        seq.end()
    }

    pub fn deserialize<'de, D: Deserializer<'de>>(d: D) -> Result<Vec<Vec<u8>>, D::Error> {
        Ok(Vec::<Blob<u8>>::deserialize(d)?
            .into_iter()
            .map(|b| b.0)
            .collect())
    }
}

impl Default for Vram {
    fn default() -> Self {
        Self {
            banks: BANK_SIZES.iter().map(|&size| vec![0; size]).collect(),
            control: [0; 9],
            pages: REGION_PAGES.iter().map(|&n| vec![None; n]).collect(),
        }
    }
}

impl Vram {
    pub(crate) fn prepare_state(&mut self) -> bool {
        if self.banks.len() != BANK_SIZES.len()
            || self
                .banks
                .iter()
                .zip(BANK_SIZES)
                .any(|(bank, size)| bank.len() != size)
        {
            return false;
        }
        self.pages = REGION_PAGES.iter().map(|&n| vec![None; n]).collect();
        self.set_control(0, self.control[0]);
        true
    }

    /// VRAMCNT of a bank (A = 0)
    pub fn set_control(&mut self, bank: usize, val: u8) {
        self.control[bank] = val;
        for pages in &mut self.pages {
            pages.fill(None);
        }
        // The first bank of a page wins where two overlap
        for bank in (0..9).rev() {
            let Some((region, start)) = mapping(bank, self.control[bank]) else {
                continue;
            };
            let pages = &mut self.pages[region as usize];
            for i in 0..BANK_SIZES[bank] as u32 / PAGE {
                if let Some(page) = pages.get_mut(((start / PAGE) + i) as usize) {
                    *page = Some((bank as u8, i * PAGE));
                }
            }
        }
    }

    /// Take over the textures and their palettes of another one.
    pub(crate) fn copy_textures(&mut self, from: &Self) {
        for region in [Region::Tex, Region::TexPal] {
            let pages = &from.pages[region as usize];
            self.pages[region as usize].clone_from(pages);
            for (bank, start) in pages.iter().flatten() {
                let (bank, start) = (usize::from(*bank), *start as usize);
                let page = start..start + PAGE as usize;
                self.banks[bank][page.clone()].copy_from_slice(&from.banks[bank][page]);
            }
        }
    }

    /// Bank and offset in it of a region's byte
    fn find(&self, region: Region, offset: u32) -> Option<(usize, usize)> {
        let pages = &self.pages[region as usize];
        let (bank, start) = (*pages.get((offset / PAGE) as usize)?)?;
        Some((usize::from(bank), (start + offset % PAGE) as usize))
    }

    /// Byte at an ARM9 address from $06000000; 0 where no bank is
    pub fn read(&self, addr: u32) -> u8 {
        let (region, offset) = region_of(addr);
        self.read_region(region, offset)
    }

    pub fn write(&mut self, addr: u32, val: u8) {
        let (region, offset) = region_of(addr);
        self.write_region(region, offset, val);
    }

    fn write_region(&mut self, region: Region, offset: u32, val: u8) {
        if let Some((bank, at)) = self.find(region, offset) {
            self.banks[bank][at] = val;
        }
    }

    /// Byte at an ARM7 address from $06000000
    pub fn read_arm7(&self, addr: u32) -> u8 {
        self.read_region(Region::Arm7, addr & 0x3_FFFF)
    }

    pub fn write_arm7(&mut self, addr: u32, val: u8) {
        self.write_region(Region::Arm7, addr & 0x3_FFFF, val);
    }

    /// VRAMSTAT: bank C (bit 0) and D (bit 1) lent to the ARM7
    pub fn arm7_banks(&self) -> u16 {
        (0..2)
            .filter(|&i| {
                mapping(2 + i, self.control[2 + i]).is_some_and(|(r, _)| r == Region::Arm7)
            })
            .fold(0, |bits, i| bits | 1 << i)
    }

    pub(crate) fn read_region(&self, region: Region, offset: u32) -> u8 {
        self.find(region, offset)
            .map_or(0, |(bank, at)| self.banks[bank][at])
    }

    /// Bytes at an offset that is a multiple of N, a power of two. 0 where no bank is.
    pub(crate) fn read_row<const N: usize>(&self, region: Region, offset: u32) -> [u8; N] {
        let found = self.find(region, offset);
        found.map_or([0; N], |(bank, at)| {
            *self.banks[bank][at..].first_chunk().unwrap()
        })
    }

    pub(crate) fn read16(&self, region: Region, offset: u32) -> u16 {
        if offset % PAGE == PAGE - 1 {
            // In two pages
            return u16::from_le_bytes([
                self.read_region(region, offset),
                self.read_region(region, offset + 1),
            ]);
        }
        self.find(region, offset).map_or(0, |(bank, at)| {
            u16::from_le_bytes([self.banks[bank][at], self.banks[bank][at + 1]])
        })
    }
}

/// DISPCAPCNT ($04000064): display capture. While bit 31 is on, a frame of
/// engine A's picture or the 3D picture (source A), a bitmap from VRAM
/// (source B) or the two blended is written to a VRAM bank, whatever the
/// bank is mapped to; then bit 31 goes off. `graphics` is engine A's
/// picture before master brightness.
pub fn capture(io: &mut [u8], vram: &mut Vram, graphics: &[u16], three_d: &[u32]) {
    let control = u32::from_le_bytes(io[0x64..0x68].try_into().unwrap());
    if control & (1 << 31) == 0 {
        return;
    }
    let eva = (control & 0x1F).min(16);
    let evb = ((control >> 8) & 0x1F).min(16);
    let bank = ((control >> 16) & 3) as usize;
    let write_offset = ((control >> 18) & 3) * 0x8000;
    let (width, height) = match (control >> 20) & 3 {
        0 => (128, 128),
        1 => (256, 64),
        2 => (256, 128),
        _ => (256, 192),
    };
    let from_3d = control & (1 << 24) != 0;
    let dispcnt = u32::from_le_bytes(io[0..4].try_into().unwrap());
    // Source B from VRAM: the bank of VRAM display, at the read offset
    // (main memory display is not there yet: black)
    let read_bank = ((dispcnt >> 18) & 3) as usize;
    let read_offset = if (control >> 25) & 1 == 0 {
        Some(((control >> 26) & 3) * 0x8000)
    } else {
        None
    };
    let source = (control >> 29) & 3;
    let size = BANK_SIZES[bank] as u32;
    for y in 0..height {
        for x in 0..width {
            let i = y * WIDTH + x;
            let a = if from_3d {
                let p = three_d.get(i).copied().unwrap_or(0);
                (p & 0x7FFF) as u16 | if p >> 16 != 0 { 0x8000 } else { 0 }
            } else {
                graphics.get(i).copied().unwrap_or(0) | 0x8000
            };
            let b = read_offset.map_or(0, |offset| {
                let at = (offset + 2 * i as u32) % size;
                vram.read16(Region::Lcdc, LCDC_OFFSETS[read_bank] + at)
            });
            let out = match source {
                0 => a,
                1 => b,
                _ => blend_capture(a, b, eva, evb),
            };
            let at = (write_offset + 2 * i as u32) % size;
            let [lo, hi] = out.to_le_bytes();
            vram.banks[bank][at as usize] = lo;
            vram.banks[bank][at as usize + 1] = hi;
        }
    }
    io[0x67] &= 0x7F;
}

/// Source A and B mixed by EVA and EVB; a source with its alpha bit off
/// counts as nothing
fn blend_capture(a: u16, b: u16, eva: u32, evb: u32) -> u16 {
    let eva = if a & 0x8000 != 0 { eva } else { 0 };
    let evb = if b & 0x8000 != 0 { evb } else { 0 };
    let mut out = 0;
    for shift in [0, 5, 10] {
        let ca = u32::from(a >> shift) & 0x1F;
        let cb = u32::from(b >> shift) & 0x1F;
        out |= (((ca * eva + cb * evb + 8) / 16).min(31) as u16) << shift;
    }
    let alpha = if eva > 0 || evb > 0 { 0x8000 } else { 0 };
    out | alpha
}

#[cfg(test)]
mod tests {
    use super::*;

    fn io() -> Vec<u8> {
        vec![0; 0x2000]
    }

    #[test]
    fn banks_go_where_vramcnt_puts_them() {
        let mut vram = Vram::default();
        vram.write(0x0600_0000, 1);
        assert_eq!(vram.read(0x0600_0000), 0);
        vram.set_control(0, 0x81); // A: engine A BG at $06000000
        vram.set_control(2, 0x84); // C: engine B BG
        vram.write(0x0600_0010, 0x11);
        vram.write(0x0620_0010, 0x22);
        assert_eq!(vram.read(0x0608_0010), 0x11, "mirrored every 512 KB");
        assert_eq!(vram.read(0x0620_0010), 0x22);
        vram.set_control(0, 0x80); // A: LCDC
        assert_eq!(vram.read(0x0680_0010), 0x11);
        assert_eq!(vram.read(0x0600_0010), 0);
    }

    #[test]
    fn a_bank_lent_to_the_arm7_leaves_the_arm9() {
        let mut vram = Vram::default();
        vram.set_control(3, 0x82); // Bank D, ARM7 at $06000000
        assert_eq!(vram.arm7_banks(), 2);
        vram.write_arm7(0x0600_0004, 0x5A);
        assert_eq!(vram.read_arm7(0x0600_0004), 0x5A);
        assert_eq!(vram.read(0x0600_0004), 0);
        vram.set_control(3, 0x80); // To the ARM9, as it is
        assert_eq!(vram.arm7_banks(), 0);
        assert_eq!(vram.read(0x0686_0004), 0x5A);
    }

    #[test]
    fn capture_writes_the_picture_to_a_bank_once() {
        let mut vram = Vram::default();
        let mut io = io();
        let graphics = vec![0x001F; WIDTH * HEIGHT];
        // Capture engine A, 256x192, to bank C
        io[0x64..0x68].copy_from_slice(&(0x8032_0010u32).to_le_bytes());
        capture(&mut io, &mut vram, &graphics, &[]);
        assert_eq!(vram.banks[2][0..2], [0x1F, 0x80]);
        assert_eq!(vram.banks[2][2 * (WIDTH * HEIGHT - 1)], 0x1F);
        assert_eq!(io[0x67] & 0x80, 0);
        // Off now: a second frame is not captured
        capture(&mut io, &mut vram, &vec![0; WIDTH * HEIGHT], &[]);
        assert_eq!(vram.banks[2][0], 0x1F);
    }
}

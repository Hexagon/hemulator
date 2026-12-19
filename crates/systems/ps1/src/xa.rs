//! XA-ADPCM decoder (CD-ROM real-time audio), per psx-spx "CDROM XA Audio
//! ADPCM Compression".
//!
//! Decodes 4-bit or 8-bit, mono or stereo, 37.8 kHz or 18.9 kHz sectors and
//! resamples them to 44.1 kHz with the decoder's 25-point zigzag filter.

/// Coding-info flags from subheader byte 3.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct XaCoding {
    pub stereo: bool,
    pub half_rate: bool,
    pub eight_bit: bool,
}

impl XaCoding {
    pub fn from_byte(b: u8) -> Self {
        Self {
            stereo: b & 0x03 == 0x01,
            half_rate: b & 0x0C == 0x04,
            eight_bit: b & 0x30 == 0x10,
        }
    }
}

const POS: [i32; 4] = [0, 60, 115, 98];
const NEG: [i32; 4] = [0, 0, -52, -55];

/// Decoder state: ADPCM history per channel and the resampler ring buffers.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct XaDecoder {
    old: [i32; 2],
    older: [i32; 2],
    ring: [[i16; 32]; 2],
    pos: usize,
    sixstep: u8,
}

impl Default for XaDecoder {
    fn default() -> Self {
        Self::new()
    }
}

impl XaDecoder {
    pub fn new() -> Self {
        Self {
            old: [0; 2],
            older: [0; 2],
            ring: [[0; 32]; 2],
            pos: 0,
            sixstep: 6,
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Decode the 0x900-byte audio data of a form-2 sector (starting right
    /// after the subheader) and push 44.1 kHz stereo frames to `out`.
    pub fn decode_sector(&mut self, data: &[u8], coding: XaCoding, out: &mut impl FnMut(i16, i16)) {
        let units = if coding.eight_bit { 4 } else { 8 };
        let mut left: Vec<i16> = Vec::with_capacity(18 * 8 * 28);
        let mut right: Vec<i16> = Vec::with_capacity(if coding.stereo { 18 * 4 * 28 } else { 0 });
        for portion in data.as_chunks::<128>().0.iter().take(18) {
            for u in 0..units {
                let ch = if coding.stereo { u & 1 } else { 0 };
                let header = portion[4 + u];
                let mut shift = (header & 0x0F) as i32;
                if shift > 12 {
                    shift = 9;
                }
                let filter = ((header >> 4) & 3) as usize;
                let (f0, f1) = (POS[filter], NEG[filter]);
                for j in 0..28 {
                    let t = if coding.eight_bit {
                        ((portion[16 + u + j * 4] as i8 as i32) << 8) >> shift
                    } else {
                        let b = portion[16 + u / 2 + j * 4];
                        let nib = (b >> ((u & 1) * 4)) & 0x0F;
                        (((nib as i32) << 28) >> 16) >> shift
                    };
                    let s = t + ((self.old[ch] * f0 + self.older[ch] * f1 + 32) >> 6);
                    let s = s.clamp(-0x8000, 0x7FFF);
                    self.older[ch] = self.old[ch];
                    self.old[ch] = s;
                    if ch == 0 {
                        left.push(s as i16);
                    } else {
                        right.push(s as i16);
                    }
                }
            }
        }
        let reps = if coding.half_rate { 2 } else { 1 };
        for (i, &l) in left.iter().enumerate() {
            let r = if coding.stereo {
                right.get(i).copied().unwrap_or(0)
            } else {
                l
            };
            for _ in 0..reps {
                self.push_37800(l, r, out);
            }
        }
    }

    fn push_37800(&mut self, l: i16, r: i16, out: &mut impl FnMut(i16, i16)) {
        self.ring[0][self.pos & 0x1F] = l;
        self.ring[1][self.pos & 0x1F] = r;
        self.pos = self.pos.wrapping_add(1);
        self.sixstep -= 1;
        if self.sixstep == 0 {
            self.sixstep = 6;
            for table in &ZIGZAG {
                out(self.zigzag(0, table), self.zigzag(1, table));
            }
        }
    }

    fn zigzag(&self, ch: usize, table: &[i32; 29]) -> i16 {
        let ring = &self.ring[ch];
        let mut sum = 0i32;
        for (i, &k) in table.iter().enumerate() {
            let s = ring[self.pos.wrapping_sub(i + 1) & 0x1F] as i32;
            sum += (s * k) >> 15;
        }
        sum.clamp(-0x8000, 0x7FFF) as i16
    }
}

/// XA-ADPCM 37.8 kHz to 44.1 kHz zigzag interpolation tables (psx-spx), indexed
/// [table][i - 1] for i = 1..=29.
#[rustfmt::skip]
pub(crate) const ZIGZAG: [[i32; 29]; 7] = [
    [0, 0, 0, 0, 0, -2, 10, -34, 65, -84, 52, 9, -266, 1024, -2680, 9036, 26516, -6016, 3021, -1571, 848, -365, 107, 10, -16, 17, -8, 3, -1],
    [0, 0, 0, -2, 0, 3, -19, 60, -75, 162, -227, 306, -67, -615, 3229, 29883, -4532, 2488, -1471, 882, -424, 166, -27, 5, 6, -8, 3, -1, 0],
    [0, 0, -1, 3, -2, -5, 31, -74, 179, -402, 689, -926, 1272, -1446, 31033, -1446, 1272, -926, 689, -402, 179, -74, 31, -5, -2, 3, -1, 0, 0],
    [0, -1, 3, -8, 6, 5, -27, 166, -424, 882, -1471, 2488, -4532, 29883, 3229, -615, -67, 306, -227, 162, -75, 60, -19, 3, 0, -2, 0, 0, 0],
    [-1, 3, -8, 17, -16, 10, 107, -365, 848, -1571, 3021, -6016, 26516, 9036, -2680, 1024, -266, 9, 52, -84, 65, -34, 10, -1, 0, 1, 0, 0, 0],
    [2, -8, 16, -35, 43, 26, -235, 635, -1352, 2810, -5882, 21472, 15367, -4681, 2062, -839, 347, -68, -23, 70, -35, 17, -5, 0, 0, 0, 0, 0, 0],
    [-5, 17, -35, 70, -23, -68, 347, -839, 2062, -4681, 15367, 21472, -5882, 2810, -1352, 635, -235, 26, 43, -35, 16, -8, 2, 0, 0, 0, 0, 0, 0],
];

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn zigzag_tables_have_equal_gain() {
        // The hardware tables all have a DC gain of about 0.907.
        for t in &ZIGZAG {
            let sum: i32 = t.iter().sum();
            assert!((sum - 0x7400).abs() < 0x40, "table sum {sum:#x}");
        }
    }

    #[test]
    fn coding_flags() {
        let c = XaCoding::from_byte(0x05);
        assert!(c.stereo && c.half_rate && !c.eight_bit);
        let c = XaCoding::from_byte(0x10);
        assert!(!c.stereo && !c.half_rate && c.eight_bit);
    }

    fn portion_with(header: u8, nibble: u8) -> [u8; 128] {
        let mut p = [0u8; 128];
        for b in &mut p[0..16] {
            *b = header;
        }
        for b in &mut p[16..128] {
            *b = nibble | (nibble << 4);
        }
        p
    }

    #[test]
    fn mono_37k_sector_yields_4704_frames_and_dc_level() {
        // Shift 0, filter 0, every nibble +7: constant level 7 << 12.
        let data: Vec<u8> = (0..18).flat_map(|_| portion_with(0x00, 7)).collect();
        let mut dec = XaDecoder::new();
        let mut frames = Vec::new();
        dec.decode_sector(&data, XaCoding::from_byte(0), &mut |l, r| {
            frames.push((l, r))
        });
        // 18 * 8 * 28 = 4032 samples at 37.8 kHz -> 4704 at 44.1 kHz.
        assert_eq!(frames.len(), 4704);
        let (l, r) = frames[frames.len() - 1];
        assert_eq!(l, r);
        let expected = 0x7000 * 0x73EB / 0x8000;
        assert!((l as i32 - expected).abs() < 0x100, "level {l:#x}");
    }

    #[test]
    fn stereo_half_rate_frame_count() {
        let data: Vec<u8> = (0..18).flat_map(|_| portion_with(0x00, 1)).collect();
        let mut dec = XaDecoder::new();
        let mut n = 0;
        dec.decode_sector(&data, XaCoding::from_byte(0x05), &mut |_, _| n += 1);
        // 2016 frames per channel, doubled to 37.8 kHz, x7/6.
        assert_eq!(n, 2016 * 2 * 7 / 6);
    }
}

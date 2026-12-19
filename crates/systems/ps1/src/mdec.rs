//! MDEC: macroblock decoder (FMV pictures), per psx-spx "Macroblock Decoder".
//!
//! Commands arrive at 1F801820h, either written by the CPU or by DMA0, and
//! decode parameters go through a 32-word input FIFO. The decoder runs in
//! CPU time ([`Mdec::advance`]): it takes halfwords from the FIFO and spends
//! [`BLOCK_CYCLES`] on every finished 8x8 block. Decoded macroblocks wait in
//! a small output queue (the decoder stalls while it is full, which in turn
//! fills the input FIFO and holds off DMA0). Manual reads (1F801820h) return
//! each 8x8 block in turn, DMA1 reads return colour macroblocks re-ordered
//! to a 16x16 bitmap, as the hardware's DMA1 does.

use std::collections::VecDeque;

/// Output depth from command bits 27-28.
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Depth {
    Bit4,
    Bit8,
    Bit24,
    Bit15,
}

impl Depth {
    fn from_bits(b: u32) -> Self {
        match b & 3 {
            0 => Self::Bit4,
            1 => Self::Bit8,
            2 => Self::Bit24,
            _ => Self::Bit15,
        }
    }

    fn is_color(self) -> bool {
        matches!(self, Self::Bit24 | Self::Bit15)
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum Command {
    Idle,
    Decode,
    SetQuant { color: bool },
    SetScale,
}

/// Zigzag scan order: `ZIGZAG[raster] = scan index`.
#[rustfmt::skip]
const ZIGZAG: [usize; 64] = [
    0, 1, 5, 6, 14, 15, 27, 28,
    2, 4, 7, 13, 16, 26, 29, 42,
    3, 8, 12, 17, 25, 30, 41, 43,
    9, 11, 18, 24, 31, 40, 44, 53,
    10, 19, 23, 32, 39, 45, 52, 54,
    20, 22, 33, 38, 46, 51, 55, 60,
    21, 34, 37, 47, 50, 56, 59, 61,
    35, 36, 48, 49, 57, 58, 62, 63,
];

/// Reverse zigzag: `ZAGZIG[scan index] = raster`.
const ZAGZIG: [usize; 64] = {
    let mut t = [0usize; 64];
    let mut i = 0;
    while i < 64 {
        t[ZIGZAG[i]] = i;
        i += 1;
    }
    t
};

/// End-of-block / padding code.
const EOB: u16 = 0xFE00;

/// Input FIFO size in halfwords (32 words, psx-spx).
const IN_FIFO_HALFWORDS: usize = 64;

/// CPU cycles the decoder spends per run-length halfword.
const HALFWORD_CYCLES: i64 = 1;

/// CPU cycles the decoder spends per finished 8x8 block (IDCT and colour
/// conversion). No hardware measurement is available; this gives roughly
/// 2700 cycles per colour macroblock (about 12500 macroblocks per second,
/// enough for 320x240 video at 30 fps with headroom, as on hardware).
pub const BLOCK_CYCLES: i64 = 448;

/// Decoded 8x8 blocks waiting behind the run-length stage: one in the
/// output FIFO and one in the IDCT stage. While both are taken the
/// run-length stage keeps decoding but holds the halfword that would
/// complete its block (Jakub mdec/step-by-step-log: the input FIFO fills
/// one word before the third block's data is complete).
const OUT_QUEUE_BLOCKS: usize = 2;

/// Run-length block decoder state (one 8x8 block in progress).
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct RlBlock {
    #[serde(with = "emu_core::serde_state::big_array")]
    coef: [i32; 64],
    k: usize,
    q_scale: i32,
    started: bool,
}

impl RlBlock {
    fn new() -> Self {
        Self {
            coef: [0; 64],
            k: 0,
            q_scale: 0,
            started: false,
        }
    }
}

/// One decoded 8x8 block waiting in the output FIFO.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct OutBlock {
    /// Output words of the 8x8 block (manual reads get them in this order).
    words: Vec<u32>,
    /// Word offset of each word within its macroblock's 16x16 bitmap, used
    /// by DMA1 to re-order colour macroblocks in RAM.
    raster: Vec<u16>,
    /// Size of the macroblock in words (DMA1 moves to the next one after
    /// the last block).
    mb_words: u16,
    /// Last block of its macroblock.
    mb_end: bool,
    /// Status "current block" value (Y1..Y4 = 0..3, mono 4).
    id: u8,
    pos: usize,
}

/// A word read by DMA1: data, its offset in the macroblock and whether the
/// macroblock is complete (then the next one starts `mb_words` further on).
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct DmaOutWord {
    pub data: u32,
    pub offset: u32,
    pub mb_end: Option<u32>,
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Mdec {
    command: Command,
    /// Parameter words still expected by the current command.
    remaining: u32,
    depth: Depth,
    signed: bool,
    bit15: bool,
    /// Command bits 25-28 as reflected in status bits 23-26.
    status_bits: u32,
    /// Bits 0-15 of the last no-function command.
    nop_count: u16,
    enable_in: bool,
    enable_out: bool,

    #[serde(with = "emu_core::serde_state::big_array")]
    iq_y: [u8; 64],
    #[serde(with = "emu_core::serde_state::big_array")]
    iq_uv: [u8; 64],
    #[serde(with = "emu_core::serde_state::big_array")]
    scale: [i16; 64],
    table_pos: usize,

    /// Halfwords of the current command waiting to be processed.
    input: VecDeque<u16>,
    rl: RlBlock,
    /// Block being decoded: colour order Cr, Cb, Y1..Y4 = 0..5; mono uses 0.
    block_index: usize,
    #[serde(with = "emu_core::serde_state::big_array")]
    cr: [i32; 64],
    #[serde(with = "emu_core::serde_state::big_array")]
    cb: [i32; 64],
    /// Output FIFO: decoded blocks (one being read, one finished).
    output: VecDeque<OutBlock>,
    /// Input FIFO filled (or all parameters received): the decoder may take
    /// halfwords until the FIFO runs empty.
    #[serde(default)]
    in_latched: bool,
    /// Decoder cycle budget (negative while a block's decode time is due)
    #[serde(default)]
    budget: i64,
}

impl Default for Mdec {
    fn default() -> Self {
        Self::new()
    }
}

impl Mdec {
    pub fn new() -> Self {
        Self {
            command: Command::Idle,
            remaining: 0,
            depth: Depth::Bit4,
            signed: false,
            bit15: false,
            status_bits: 0,
            nop_count: 0xFFFF,
            enable_in: false,
            enable_out: false,
            iq_y: [0; 64],
            iq_uv: [0; 64],
            scale: [0; 64],
            table_pos: 0,
            input: VecDeque::new(),
            rl: RlBlock::new(),
            block_index: 0,
            cr: [0; 64],
            cb: [0; 64],
            output: VecDeque::new(),
            in_latched: false,
            budget: 0,
        }
    }

    /// Abort any command (control bit 31); tables are kept.
    fn soft_reset(&mut self) {
        self.command = Command::Idle;
        self.remaining = 0;
        self.status_bits = 0;
        self.nop_count = 0xFFFF;
        self.input.clear();
        self.rl = RlBlock::new();
        self.block_index = 0;
        self.in_latched = false;
        self.output.clear();
        self.budget = 0;
        self.depth = Depth::Bit4;
        self.signed = false;
        self.bit15 = false;
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    // ------------------------------------------------------------------
    // Registers
    // ------------------------------------------------------------------

    /// 1F801820h write: command or parameter word.
    pub fn write_command(&mut self, val: u32) {
        if self.command == Command::Idle || self.remaining == 0 {
            self.start_command(val);
        } else {
            self.parameter(val);
        }
    }

    /// 1F801824h write: control/reset.
    pub fn write_control(&mut self, val: u32) {
        if val & (1 << 31) != 0 {
            self.soft_reset();
        }
        self.enable_in = val & (1 << 30) != 0;
        self.enable_out = val & (1 << 29) != 0;
    }

    /// 1F801820h read: next output word (block order).
    pub fn read_data(&mut self) -> u32 {
        self.pop_word().data
    }

    /// DMA1 read: next output word with its place in the macroblock (DMA1
    /// stores colour macroblocks as 16x16 bitmaps).
    pub fn dma_read(&mut self) -> DmaOutWord {
        self.pop_word()
    }

    /// DMA0 write: a parameter word.
    pub fn dma_write(&mut self, val: u32) {
        self.write_command(val);
    }

    /// Words ready for DMA1.
    pub fn output_words(&self) -> usize {
        self.output.iter().map(|m| m.words.len() - m.pos).sum()
    }

    /// The current command still accepts parameter words and the input
    /// FIFO has room (DMA0 request).
    pub fn wants_input(&self) -> bool {
        self.command != Command::Idle
            && self.remaining > 0
            && !self.input_full()
            && !(self.in_latched && !self.input.is_empty())
    }

    fn input_full(&self) -> bool {
        self.input.len() + 2 > IN_FIFO_HALFWORDS
    }

    /// Run the decoder for `cycles` CPU cycles. Returns true when it moved
    /// data (the DMA request lines may have changed).
    pub fn advance(&mut self, cycles: u32) -> bool {
        if self.command != Command::Decode {
            return false;
        }
        self.budget += cycles as i64;
        if self.input.len() >= IN_FIFO_HALFWORDS || self.remaining == 0 {
            self.in_latched = true;
        }
        let mut moved = false;
        while self.budget > 0 && self.in_latched {
            let Some(&n) = self.input.front() else {
                break;
            };
            if self.completes_block(n) && !self.block_has_room() {
                break;
            }
            self.input.pop_front();
            if self.input.is_empty() && self.remaining > 0 {
                // Wait for the next full FIFO.
                self.in_latched = false;
            }
            moved = true;
            self.budget -= HALFWORD_CYCLES;
            let color = self.depth.is_color();
            let qt = if color && self.block_index < 2 {
                self.iq_uv
            } else {
                self.iq_y
            };
            if self.rl_step(n, &qt) {
                self.finish_block();
                self.budget -= BLOCK_CYCLES;
            }
        }
        if self.budget > 0 {
            // Waiting for input or output space: no credit builds up.
            self.budget = 0;
        }
        self.check_done();
        moved
    }

    /// A decode command ends once all parameters are in, decoded and read.
    fn check_done(&mut self) {
        if self.command == Command::Decode
            && self.remaining == 0
            && self.input.is_empty()
            && self.output.is_empty()
        {
            self.command = Command::Idle;
            self.nop_count = 0xFFFF;
        }
    }

    /// 1F801824h read.
    pub fn status(&self) -> u32 {
        let mut s = self.status_bits << 23;
        let out_empty = self.output_words() == 0;
        if out_empty {
            s |= 1 << 31;
        }
        let busy = self.command != Command::Idle || !out_empty;
        if busy {
            s |= 1 << 29;
        }
        let decoding = self.command == Command::Decode;
        if self.input_full()
            || decoding && (self.in_latched && !self.input.is_empty() || self.remaining == 0)
        {
            // Data-in FIFO full (held until the decoder has drained it), or
            // last parameter word received
            s |= 1 << 30;
        }
        if self.enable_in && self.wants_input() {
            s |= 1 << 28;
        }
        if self.enable_out && !out_empty {
            s |= 1 << 27;
        }
        // The block in the IDCT stage behind the output FIFO, else the one
        // the decoder works on (Cr=4, Cb=5, Y1..Y4=0..3; mono 4).
        let block = if let Some(b) = self.output.get(1) {
            b.id as u32
        } else if self.depth.is_color() {
            match self.block_index {
                0 => 4,
                1 => 5,
                n => (n - 2) as u32,
            }
        } else {
            4
        };
        s |= block << 16;
        let count = match self.command {
            Command::Idle => self.nop_count as u32,
            _ => self.remaining.wrapping_sub(1) & 0xFFFF,
        };
        s | count
    }

    fn pop_word(&mut self) -> DmaOutWord {
        let Some(m) = self.output.front_mut() else {
            return DmaOutWord {
                data: 0,
                offset: 0,
                mb_end: None,
            };
        };
        let mut w = DmaOutWord {
            data: m.words[m.pos],
            offset: m.raster[m.pos] as u32,
            mb_end: None,
        };
        m.pos += 1;
        if m.pos >= m.words.len() {
            if m.mb_end {
                w.mb_end = Some(m.mb_words as u32);
            }
            self.output.pop_front();
            self.check_done();
        }
        w
    }

    // ------------------------------------------------------------------
    // Commands
    // ------------------------------------------------------------------

    fn start_command(&mut self, val: u32) {
        self.status_bits = (val >> 25) & 0xF;
        self.input.clear();
        match val >> 29 {
            1 => {
                self.command = Command::Decode;
                self.remaining = val & 0xFFFF;
                self.depth = Depth::from_bits(val >> 27);
                self.signed = val & (1 << 26) != 0;
                self.bit15 = val & (1 << 25) != 0;
                self.rl = RlBlock::new();
                self.block_index = 0;
                self.in_latched = false;
                self.budget = 0;
                if self.remaining == 0 {
                    self.command = Command::Idle;
                }
            }
            2 => {
                let color = val & 1 != 0;
                self.command = Command::SetQuant { color };
                self.remaining = if color { 32 } else { 16 };
                self.table_pos = 0;
            }
            3 => {
                self.command = Command::SetScale;
                self.remaining = 32;
                self.table_pos = 0;
            }
            _ => {
                // No function: bits 0-15 shown in status as they are.
                self.command = Command::Idle;
                self.remaining = 0;
                self.nop_count = val as u16;
            }
        }
    }

    fn parameter(&mut self, val: u32) {
        self.remaining -= 1;
        match self.command {
            Command::Idle => {}
            Command::SetQuant { color } => {
                for b in val.to_le_bytes() {
                    let i = self.table_pos;
                    if i < 64 {
                        self.iq_y[i] = b;
                    } else if color && i < 128 {
                        self.iq_uv[i - 64] = b;
                    }
                    self.table_pos += 1;
                }
            }
            Command::SetScale => {
                for h in [val as u16, (val >> 16) as u16] {
                    if self.table_pos < 64 {
                        self.scale[self.table_pos] = h as i16;
                    }
                    self.table_pos += 1;
                }
            }
            Command::Decode => {
                // Software should wait while the FIFO is full (status bit
                // 30); words written anyway are kept rather than lost.
                self.input.push_back(val as u16);
                self.input.push_back((val >> 16) as u16);
            }
        }
        if self.remaining == 0 && self.command != Command::Decode {
            self.command = Command::Idle;
            self.nop_count = 0xFFFF;
        }
    }

    // ------------------------------------------------------------------
    // Decoding
    // ------------------------------------------------------------------

    /// Whether a block finished now can move on: two blocks may wait, and a
    /// new colour macroblock's Cr block waits until the previous one has
    /// been read out completely (the colour stage still needs its Cr/Cb).
    fn block_has_room(&self) -> bool {
        if self.depth.is_color() && self.block_index == 0 {
            self.output.is_empty()
        } else {
            self.output.len() < OUT_QUEUE_BLOCKS
        }
    }

    /// Whether halfword `n` would complete the block being decoded.
    fn completes_block(&self, n: u16) -> bool {
        let rl = &self.rl;
        rl.started && rl.k + ((n >> 10) & 0x3F) as usize + 1 >= 63
    }

    /// Feed one halfword to the run-length decoder; true when the block is
    /// complete.
    fn rl_step(&mut self, n: u16, qt: &[u8; 64]) -> bool {
        let rl = &mut self.rl;
        if !rl.started {
            if n == EOB {
                return false; // padding before a block
            }
            rl.started = true;
            rl.coef = [0; 64];
            rl.k = 0;
            rl.q_scale = ((n >> 10) & 0x3F) as i32;
            let v = signed10(n);
            let val = if rl.q_scale == 0 {
                v * 2
            } else {
                v * qt[0] as i32
            };
            Self::store(rl, val);
            return false;
        }
        rl.k += ((n >> 10) & 0x3F) as usize + 1;
        if rl.k > 63 {
            rl.started = false;
            return true;
        }
        let v = signed10(n);
        let val = if rl.q_scale == 0 {
            v * 2
        } else {
            (v * qt[rl.k] as i32 * rl.q_scale + 4) >> 3
        };
        Self::store(rl, val);
        if rl.k == 63 {
            // Fully defined: a following EOB is consumed as padding.
            rl.started = false;
            return true;
        }
        false
    }

    fn store(rl: &mut RlBlock, val: i32) {
        let val = val.clamp(-0x400, 0x3FF);
        if rl.q_scale == 0 {
            rl.coef[rl.k] = val;
        } else {
            rl.coef[ZAGZIG[rl.k]] = val;
        }
    }

    fn finish_block(&mut self) {
        let mut blk = self.rl.coef;
        idct(&mut blk, &self.scale);
        if !self.depth.is_color() {
            self.output_mono(&blk);
            return;
        }
        match self.block_index {
            0 => self.cr = blk,
            1 => self.cb = blk,
            n => self.output_color(&blk, n - 2),
        }
        self.block_index = (self.block_index + 1) % 6;
    }

    /// Colour-convert luma block `b` (Y1..Y4 = 0..3) with the macroblock's
    /// Cr/Cb and queue it.
    fn output_color(&mut self, y: &[i32; 64], b: usize) {
        let (xx, yy) = ((b & 1) * 8, (b >> 1) * 8);
        let mut rgb = [[0u8; 3]; 64];
        for py in 0..8 {
            for px in 0..8 {
                let ci = (px + xx) / 2 + ((py + yy) / 2) * 8;
                let (r, b) = (self.cr[ci], self.cb[ci]);
                let g = ((-0x0B0 * b) + (-0x16E * r)) >> 9; // -0.3437 B - 0.7143 R
                let r = (0x2CE * r) >> 9; // 1.402 R
                let b = (0x38B * b) >> 9; // 1.772 B
                let l = sign_extend9(y[px + py * 8]);
                let mut c = [
                    (l + r).clamp(-128, 127),
                    (l + g).clamp(-128, 127),
                    (l + b).clamp(-128, 127),
                ];
                if !self.signed {
                    for v in &mut c {
                        *v ^= 0x80;
                    }
                }
                rgb[px + py * 8] = [c[0] as u8, c[1] as u8, c[2] as u8];
            }
        }
        let (words, row_words): (Vec<u32>, usize) = match self.depth {
            Depth::Bit15 => {
                let pix = |p: [u8; 3]| -> u32 {
                    // Rounded to 5 bits (matches real-hardware frames).
                    let [r, g, b] = p.map(|c| ((c as u16 + 4) >> 3).min(31));
                    (r | (g << 5) | (b << 10) | if self.bit15 { 0x8000 } else { 0 }) as u32
                };
                let words = rgb
                    .as_chunks::<2>()
                    .0
                    .iter()
                    .map(|p| pix(p[0]) | pix(p[1]) << 16)
                    .collect();
                (words, 4)
            }
            _ => {
                let bytes: Vec<u8> = rgb.iter().flatten().copied().collect();
                let words = bytes
                    .as_chunks::<4>()
                    .0
                    .iter()
                    .map(|c| u32::from_le_bytes(*c))
                    .collect();
                (words, 6)
            }
        };
        // Within the 16x16 bitmap a row is two blocks wide.
        let raster = (0..words.len())
            .map(|i| {
                ((yy + i / row_words) * row_words * 2 + (xx / 8) * row_words + i % row_words) as u16
            })
            .collect();
        self.output.push_back(OutBlock {
            words,
            raster,
            mb_words: (row_words * 2 * 16) as u16,
            mb_end: b == 3,
            id: b as u8,
            pos: 0,
        });
    }

    fn output_mono(&mut self, blk: &[i32; 64]) {
        let four = self.depth == Depth::Bit4;
        let mut px = [0u8; 64];
        for (o, &v) in px.iter_mut().zip(blk.iter()) {
            let y = sign_extend9(v).clamp(-128, 127);
            *o = if four {
                // 4-bit output is rounded from the 8-bit value.
                let n = ((y + 8) >> 4).min(7);
                (if self.signed { n } else { n ^ 8 }) as u8 & 0xF
            } else if self.signed {
                y as u8
            } else {
                (y ^ 0x80) as u8
            };
        }
        let words: Vec<u32> = match self.depth {
            Depth::Bit8 => px
                .as_chunks::<4>()
                .0
                .iter()
                .map(|c| u32::from_le_bytes(*c))
                .collect(),
            _ => px
                .as_chunks::<8>()
                .0
                .iter()
                .map(|c| {
                    c.iter()
                        .enumerate()
                        .fold(0u32, |w, (i, &p)| w | (p as u32) << (i * 4))
                })
                .collect(),
        };
        let n = words.len();
        self.output.push_back(OutBlock {
            words,
            raster: (0..n as u16).collect(),
            mb_words: n as u16,
            mb_end: true,
            id: 4,
            pos: 0,
        });
    }
}

fn signed10(n: u16) -> i32 {
    (((n & 0x3FF) as i32) << 22) >> 22
}

fn sign_extend9(v: i32) -> i32 {
    ((v & 0x1FF) << 23) >> 23
}

/// Inverse DCT with the MDEC(3) scale table: two column passes with the
/// upper 13 bits of each entry (psx-spx "real_idct_core"). The first pass
/// keeps two fraction bits, the second rounds; this matches real-hardware
/// output to within one step (Jakub mdec tests).
// TODO: The hardware's exact intermediate rounding is unknown; about one
// sample in six differs by 1 from real hardware.
fn idct(blk: &mut [i32; 64], scale: &[i16; 64]) {
    let mut tmp = [0i32; 64];
    idct_pass(blk, &mut tmp, scale, 11, 0);
    idct_pass(&tmp, blk, scale, 15, 1 << 14);
}

fn idct_pass(src: &[i32; 64], dst: &mut [i32; 64], scale: &[i16; 64], shift: u32, round: i64) {
    for x in 0..8 {
        for y in 0..8 {
            let mut sum: i64 = 0;
            for z in 0..8 {
                sum += src[y + z * 8] as i64 * (scale[x + z * 8] >> 3) as i64;
            }
            dst[x + y * 8] = ((sum + round) >> shift) as i32;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    // Test data from JaCzekanski/ps1-tests (MIT): mdec/8bit and mdec/4bit,
    // expected output from their real-hardware psx.log.
    #[rustfmt::skip]
    const HEART: [u8; 128] = [0x1e, 0x04, 0x74, 0x00, 0xbd, 0x00, 0x93, 0x03, 0x24, 0x00, 0x2b, 0x03, 0x15, 0x00, 0xf9, 0x03, 0xe9, 0x03, 0xda, 0x03, 0xee, 0x03, 0xfe, 0x03, 0x2b, 0x00, 0x3f, 0x00, 0xc0, 0x03, 0xfe, 0x03, 0xbe, 0x03, 0xfe, 0x03, 0xca, 0x03, 0xfd, 0x03, 0xf3, 0x03, 0xf3, 0x03, 0xfd, 0x03, 0x07, 0x00, 0xd7, 0x03, 0x00, 0x00, 0xe0, 0x03, 0xf5, 0x03, 0x05, 0x00, 0x02, 0x00, 0xec, 0x03, 0x07, 0x00, 0x0c, 0x00, 0x08, 0x00, 0xfe, 0x03, 0xf7, 0x03, 0xff, 0x03, 0xf9, 0x03, 0x01, 0x00, 0xdd, 0x03, 0xd8, 0x03, 0x09, 0x00, 0x16, 0x00, 0x01, 0x00, 0x13, 0x00, 0xca, 0x03, 0x04, 0x00, 0xfa, 0x03, 0xfc, 0x03, 0xfe, 0x03, 0x00, 0x00, 0x09, 0x00, 0x0f, 0x00, 0x06, 0x00, 0xfe, 0x03, 0xfc, 0x03, 0xf2, 0x03, 0xfa, 0x03, 0xf6, 0x03, 0x08, 0x00, 0xfa, 0x03, 0x15, 0x00, 0x01, 0x00, 0xf5, 0x03];
    #[rustfmt::skip]
    const IDCT: [i16; 64] = [23170, 23170, 23170, 23170, 23170, 23170, 23170, 23170, 32138, 27245, 18204, 6392, -6393, -18205, -27246, -32139, 30273, 12539, -12540, -30274, -30274, -12540, 12539, 30273, 27245, -6393, -32139, -18205, 18204, 32138, 6392, -27246, 23170, -23171, -23171, 23170, 23170, -23171, -23171, 23170, 18204, -32139, 6392, 27245, -27246, -6393, 32138, -18205, 12539, -30274, 30273, -12540, -12540, 30273, -30274, 12539, 6392, -18205, 27245, -32139, 32138, -27246, 18204, -6393];
    #[rustfmt::skip]
    const QUANT: [u8; 128] = [0x02, 0x10, 0x10, 0x13, 0x10, 0x13, 0x16, 0x16, 0x16, 0x16, 0x16, 0x16, 0x1a, 0x18, 0x1a, 0x1b, 0x1b, 0x1b, 0x1a, 0x1a, 0x1a, 0x1a, 0x1b, 0x1b, 0x1b, 0x1d, 0x1d, 0x1d, 0x22, 0x22, 0x22, 0x1d, 0x1d, 0x1d, 0x1b, 0x1b, 0x1d, 0x1d, 0x20, 0x20, 0x22, 0x22, 0x25, 0x26, 0x25, 0x23, 0x23, 0x22, 0x23, 0x26, 0x26, 0x28, 0x28, 0x28, 0x30, 0x30, 0x2e, 0x2e, 0x38, 0x38, 0x3a, 0x45, 0x45, 0x53, 0x02, 0x10, 0x10, 0x13, 0x10, 0x13, 0x16, 0x16, 0x16, 0x16, 0x16, 0x16, 0x1a, 0x18, 0x1a, 0x1b, 0x1b, 0x1b, 0x1a, 0x1a, 0x1a, 0x1a, 0x1b, 0x1b, 0x1b, 0x1d, 0x1d, 0x1d, 0x22, 0x22, 0x22, 0x1d, 0x1d, 0x1d, 0x1b, 0x1b, 0x1d, 0x1d, 0x20, 0x20, 0x22, 0x22, 0x25, 0x26, 0x25, 0x23, 0x23, 0x22, 0x23, 0x26, 0x26, 0x28, 0x28, 0x28, 0x30, 0x30, 0x2e, 0x2e, 0x38, 0x38, 0x3a, 0x45, 0x45, 0x53];
    #[rustfmt::skip]
    const HEART_8BIT: [u8; 64] = [0x00, 0xff, 0xff, 0x00, 0xff, 0xff, 0x04, 0x00, 0xc9, 0xec, 0xef, 0xed, 0xef, 0xfc, 0xf2, 0x00, 0xd5, 0xdb, 0xfa, 0xe8, 0xfe, 0xe8, 0xff, 0x00, 0xb7, 0xf3, 0xec, 0xef, 0xeb, 0xff, 0xe3, 0x00, 0x00, 0xfb, 0xff, 0xf5, 0xf2, 0xff, 0x03, 0x00, 0x00, 0x05, 0xff, 0xfc, 0xff, 0x08, 0x1a, 0x00, 0x0f, 0x28, 0x1e, 0xff, 0x05, 0x2a, 0x23, 0x00, 0x10, 0x38, 0x40, 0x29, 0x32, 0x32, 0x16, 0x0f];
    #[rustfmt::skip]
    const HEART_4BIT: [u8; 32] = [0xf0, 0x0f, 0xff, 0x00, 0xfd, 0xff, 0xff, 0x0f, 0xed, 0xff, 0xff, 0x0f, 0xfb, 0xff, 0xff, 0x0e, 0xf0, 0xff, 0xff, 0x00, 0x00, 0xff, 0x1f, 0x02, 0x31, 0xf2, 0x30, 0x02, 0x41, 0x34, 0x33, 0x11];

    fn setup() -> Mdec {
        let mut m = Mdec::new();
        m.write_control(0x8000_0000);
        m.write_command(2 << 29 | 1);
        for c in QUANT.as_chunks::<4>().0 {
            m.write_command(u32::from_le_bytes(*c));
        }
        m.write_command(3 << 29);
        for c in IDCT.as_chunks::<2>().0 {
            m.write_command(c[0] as u16 as u32 | (c[1] as u16 as u32) << 16);
        }
        m
    }

    fn decode(m: &mut Mdec, depth: u32, words_out: usize) -> Vec<u8> {
        let words = HEART.len() / 4;
        m.write_command(1 << 29 | depth << 27 | words as u32);
        for c in HEART.as_chunks::<4>().0 {
            m.write_command(u32::from_le_bytes(*c));
        }
        assert_eq!(m.output_words(), 0, "decoding takes time");
        m.advance(10_000);
        assert_eq!(m.output_words(), words_out);
        (0..words_out)
            .flat_map(|_| m.dma_read().data.to_le_bytes())
            .collect()
    }

    #[test]
    fn mono_8bit_matches_hardware() {
        let mut m = setup();
        let out = decode(&mut m, 1, 16);
        // Exact IDCT rounding is unknown: allow off-by-one samples.
        let off: Vec<i32> = out
            .iter()
            .zip(HEART_8BIT.iter())
            .map(|(&a, &b)| a as i32 - b as i32)
            .collect();
        assert!(off.iter().all(|d| d.abs() <= 1), "{off:?}");
        assert!(off.iter().filter(|d| **d != 0).count() <= 12, "{off:?}");
        assert_ne!(m.status() & (1 << 31), 0, "output empty after read");
    }

    #[test]
    fn mono_4bit_matches_hardware() {
        let mut m = setup();
        assert_eq!(decode(&mut m, 0, 8), HEART_4BIT);
    }

    #[test]
    fn status_reflects_command() {
        let mut m = Mdec::new();
        m.write_control(0x8000_0000);
        assert_eq!(m.status(), 0x8004_0000 | 0xFFFF);
        m.write_control(0x6000_0000);
        m.write_command(1 << 29 | 3 << 27 | 0x100);
        let s = m.status();
        assert_eq!(s, 0xB604_00FF, "{s:08X}");
        m.write_command(0); // no-function command bits are copied
        assert_eq!(m.status() & 0xFFFF, 0xFE);
    }

    /// Decode one colour macroblock whose Y1..Y4 DC levels differ;
    /// returns (manual reads, DMA1 bitmap).
    fn decode_color() -> (Vec<u32>, Vec<u32>) {
        let feed = |m: &mut Mdec| {
            // Cr, Cb = 0; Y1..Y4 DC levels differ (q_scale 0: value * 2).
            let mut hw: Vec<u16> = vec![0x0000, EOB, 0x0000, EOB];
            for dc in [0x040u16, 0x080, 0x0C0, 0x100] {
                hw.extend([dc, EOB]);
            }
            m.write_command(1 << 29 | 3 << 27 | (hw.len() / 2) as u32);
            for c in hw.as_chunks::<2>().0 {
                m.write_command(c[0] as u32 | (c[1] as u32) << 16);
            }
        };
        let mut m = setup();
        feed(&mut m);
        let mut blocks = Vec::new();
        while blocks.len() < 128 {
            m.advance(10_000);
            assert!(m.output_words() > 0);
            // At most two decoded blocks wait.
            assert!(m.output_words() <= 64);
            blocks.push(m.read_data());
        }
        assert_ne!(m.status() & (1 << 31), 0, "output empty");
        assert_eq!(m.status() & (1 << 29), 0, "command done");

        let mut m = setup();
        feed(&mut m);
        let mut raster = vec![0u32; 128];
        let mut ends = 0;
        for _ in 0..128 {
            m.advance(10_000);
            let w = m.dma_read();
            raster[w.offset as usize] = w.data;
            if let Some(n) = w.mb_end {
                assert_eq!(n, 128);
                ends += 1;
            }
        }
        assert_eq!(ends, 1);
        (blocks, raster)
    }

    #[test]
    fn color_macroblock_block_and_raster_order() {
        let (blocks, raster) = decode_color();
        // Block order: 32 words per 8x8 block, Y1 first.
        assert_ne!(blocks[0], blocks[32]);
        assert_eq!(blocks[0], blocks[31]);
        // Raster: first row is Y1 (words 0-3) then Y2 (words 4-7).
        assert_eq!(raster[0], blocks[0]);
        assert_eq!(raster[4], blocks[32]);
        assert_eq!(raster[64], blocks[64]); // row 8 starts with Y3
        assert_eq!(raster[127], blocks[96]);
    }

    #[test]
    fn save_state_mid_decode() {
        let mut m = setup();
        let words = HEART.len() / 4;
        m.write_command(1 << 29 | 1 << 27 | words as u32);
        for c in HEART.as_chunks::<4>().0.iter().take(20) {
            m.write_command(u32::from_le_bytes(*c));
        }
        let state = serde_json::to_value(&m).unwrap();
        let mut copy: Mdec = serde_json::from_value(state).unwrap();
        for mdec in [&mut m, &mut copy] {
            for c in HEART.as_chunks::<4>().0.iter().skip(20) {
                mdec.write_command(u32::from_le_bytes(*c));
            }
            mdec.advance(10_000);
        }
        let a: Vec<u32> = (0..16).map(|_| m.read_data()).collect();
        let b: Vec<u32> = (0..16).map(|_| copy.read_data()).collect();
        assert_eq!(a, b);
        assert_eq!(m.status(), copy.status());
    }

    #[test]
    fn decoder_waits_for_full_input_fifo() {
        let mut m = setup();
        m.write_command(1 << 29 | 3 << 27 | 100);
        for _ in 0..31 {
            m.write_command(0xFE00_FE00);
        }
        m.advance(10_000);
        assert_eq!(m.input.len(), 62, "not started before 32 words");
        assert_eq!(m.status() & (1 << 30), 0);
        m.write_command(0xFE00_FE00);
        assert_ne!(m.status() & (1 << 30), 0, "input FIFO full");
        m.advance(10_000);
        assert!(m.input.is_empty());
        assert_eq!(m.status() & (1 << 30), 0);
    }
}

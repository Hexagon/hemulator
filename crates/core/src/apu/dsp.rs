//! S-DSP (Digital Signal Processor) for SNES audio
//!
//! The S-DSP generates all SNES audio. It runs at 32 kHz (one output sample per
//! 32 SPC700 clocks) and provides:
//! - 8 voices playing BRR-compressed (ADPCM) samples from APU RAM
//! - 4-point Gaussian interpolation (hardware coefficient table)
//! - ADSR and GAIN envelopes driven by the global rate counter
//! - Pitch modulation (voice N modulated by the output of voice N-1)
//! - A 15-bit LFSR noise generator
//! - Echo: ring buffer in APU RAM, 8-tap FIR filter and feedback
//! - Stereo main/echo volumes, mute and soft reset (FLG)
//!
//! The emulation is clock-accurate: [`Dsp::step`] runs one of the 32 clocks
//! of a sample, doing the same part of the work as the hardware pipeline at
//! that clock (staggered voice steps, echo steps, KON/KOFF polling, rate
//! counter). All arithmetic (BRR filters, interpolation, envelope steps,
//! FIR, clamping and the low-bit masking) follows the hardware bit for bit.
//!
//! **DSP Register Map** (128 registers, accessed via SPC700 $F2/$F3):
//!
//! Per voice (x = voice 0-7): $x0 VOLL, $x1 VOLR, $x2 PITCHL, $x3 PITCHH,
//! $x4 SRCN, $x5 ADSR1, $x6 ADSR2, $x7 GAIN, $x8 ENVX, $x9 OUTX.
//!
//! Global: $0C MVOLL, $1C MVOLR, $2C EVOLL, $3C EVOLR, $4C KON, $5C KOFF,
//! $6C FLG, $7C ENDX, $0D EFB, $2D PMON, $3D NON, $4D EON, $5D DIR,
//! $6D ESA, $7D EDL, $xF FIR0-FIR7.
//!
//! **References**:
//! - [Fullsnes: SNES APU DSP](https://problemkaputt.de/fullsnes.htm#snesapudspdigitalsignalprocessor)
//! - [S-DSP Registers](https://snes.nesdev.org/wiki/S-DSP_registers)
//! - [DSP Envelopes](https://snes.nesdev.org/wiki/DSP_envelopes)
//! - [BRR Samples](https://snes.nesdev.org/wiki/BRR_samples)
//! - Anomie's S-DSP documentation (timing of KON/KOFF polling and the rate counter)

// Global register addresses
const R_MVOLL: usize = 0x0C;
const R_EVOLL: usize = 0x2C;
const R_KON: usize = 0x4C;
const R_KOFF: usize = 0x5C;
const R_FLG: usize = 0x6C;
const R_ENDX: usize = 0x7C;
const R_EFB: usize = 0x0D;
const R_PMON: usize = 0x2D;
const R_NON: usize = 0x3D;
const R_EON: usize = 0x4D;
const R_DIR: usize = 0x5D;
const R_ESA: usize = 0x6D;
const R_EDL: usize = 0x7D;
const R_FIR: usize = 0x0F;

// Per-voice register offsets
const V_VOLL: usize = 0x0;
const V_PITCHL: usize = 0x2;
const V_PITCHH: usize = 0x3;
const V_SRCN: usize = 0x4;
const V_ADSR0: usize = 0x5;
const V_ADSR1: usize = 0x6;
const V_GAIN: usize = 0x7;
const V_ENVX: usize = 0x8;
const V_OUTX: usize = 0x9;

/// Size of one BRR block in bytes (1 header + 8 data bytes = 16 samples)
const BRR_BLOCK_SIZE: u16 = 9;
/// Decoded-sample ring buffer per voice (12 samples = three groups of four)
const BRR_BUF_SIZE: usize = 12;

/// The rate counter cycles through this many values (LCM of all rate periods).
const COUNTER_RANGE: u32 = 2048 * 5 * 3;

/// Period (in samples) of each of the 32 envelope/noise rates.
/// Rate 0 never fires.
const COUNTER_RATES: [u32; 32] = [
    COUNTER_RANGE + 1, // never
    2048,
    1536,
    1280,
    1024,
    768,
    640,
    512,
    384,
    320,
    256,
    192,
    160,
    128,
    96,
    80,
    64,
    48,
    40,
    32,
    24,
    20,
    16,
    12,
    10,
    8,
    6,
    5,
    4,
    3,
    2,
    1,
];

/// Phase offset of each rate relative to the shared counter. Rates with the
/// same period base (multiples of 1, 3, 5) fire at fixed relative phases.
const COUNTER_OFFSETS: [u32; 32] = [
    1, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 536, 0, 1040,
    536, 0, 1040, 536, 0, 1040, 536, 0, 1040, 0, 0,
];

/// Gaussian interpolation table (hardware ROM contents, 512 entries).
/// Index 0..255 is the outer tail of the curve, 256..511 the centre part.
const GAUSSIAN_TABLE: [i16; 512] = [
    0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000, 0x000,
    0x000, 0x000, 0x000, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001, 0x001,
    0x001, 0x002, 0x002, 0x002, 0x002, 0x002, 0x002, 0x002, 0x003, 0x003, 0x003, 0x003, 0x003,
    0x004, 0x004, 0x004, 0x004, 0x004, 0x005, 0x005, 0x005, 0x005, 0x006, 0x006, 0x006, 0x006,
    0x007, 0x007, 0x007, 0x008, 0x008, 0x008, 0x009, 0x009, 0x009, 0x00A, 0x00A, 0x00A, 0x00B,
    0x00B, 0x00B, 0x00C, 0x00C, 0x00D, 0x00D, 0x00E, 0x00E, 0x00F, 0x00F, 0x00F, 0x010, 0x010,
    0x011, 0x011, 0x012, 0x013, 0x013, 0x014, 0x014, 0x015, 0x015, 0x016, 0x017, 0x017, 0x018,
    0x018, 0x019, 0x01A, 0x01B, 0x01B, 0x01C, 0x01D, 0x01D, 0x01E, 0x01F, 0x020, 0x020, 0x021,
    0x022, 0x023, 0x024, 0x024, 0x025, 0x026, 0x027, 0x028, 0x029, 0x02A, 0x02B, 0x02C, 0x02D,
    0x02E, 0x02F, 0x030, 0x031, 0x032, 0x033, 0x034, 0x035, 0x036, 0x037, 0x038, 0x03A, 0x03B,
    0x03C, 0x03D, 0x03E, 0x040, 0x041, 0x042, 0x043, 0x045, 0x046, 0x047, 0x049, 0x04A, 0x04C,
    0x04D, 0x04E, 0x050, 0x051, 0x053, 0x054, 0x056, 0x057, 0x059, 0x05A, 0x05C, 0x05E, 0x05F,
    0x061, 0x063, 0x064, 0x066, 0x068, 0x06A, 0x06B, 0x06D, 0x06F, 0x071, 0x073, 0x075, 0x076,
    0x078, 0x07A, 0x07C, 0x07E, 0x080, 0x082, 0x084, 0x086, 0x089, 0x08B, 0x08D, 0x08F, 0x091,
    0x093, 0x096, 0x098, 0x09A, 0x09C, 0x09F, 0x0A1, 0x0A3, 0x0A6, 0x0A8, 0x0AB, 0x0AD, 0x0AF,
    0x0B2, 0x0B4, 0x0B7, 0x0BA, 0x0BC, 0x0BF, 0x0C1, 0x0C4, 0x0C7, 0x0C9, 0x0CC, 0x0CF, 0x0D2,
    0x0D4, 0x0D7, 0x0DA, 0x0DD, 0x0E0, 0x0E3, 0x0E6, 0x0E9, 0x0EC, 0x0EF, 0x0F2, 0x0F5, 0x0F8,
    0x0FB, 0x0FE, 0x101, 0x104, 0x107, 0x10B, 0x10E, 0x111, 0x114, 0x118, 0x11B, 0x11E, 0x122,
    0x125, 0x129, 0x12C, 0x130, 0x133, 0x137, 0x13A, 0x13E, 0x141, 0x145, 0x148, 0x14C, 0x150,
    0x153, 0x157, 0x15B, 0x15F, 0x162, 0x166, 0x16A, 0x16E, 0x172, 0x176, 0x17A, 0x17D, 0x181,
    0x185, 0x189, 0x18D, 0x191, 0x195, 0x19A, 0x19E, 0x1A2, 0x1A6, 0x1AA, 0x1AE, 0x1B2, 0x1B7,
    0x1BB, 0x1BF, 0x1C3, 0x1C8, 0x1CC, 0x1D0, 0x1D5, 0x1D9, 0x1DD, 0x1E2, 0x1E6, 0x1EB, 0x1EF,
    0x1F3, 0x1F8, 0x1FC, 0x201, 0x205, 0x20A, 0x20F, 0x213, 0x218, 0x21C, 0x221, 0x226, 0x22A,
    0x22F, 0x233, 0x238, 0x23D, 0x241, 0x246, 0x24B, 0x250, 0x254, 0x259, 0x25E, 0x263, 0x267,
    0x26C, 0x271, 0x276, 0x27B, 0x280, 0x284, 0x289, 0x28E, 0x293, 0x298, 0x29D, 0x2A2, 0x2A6,
    0x2AB, 0x2B0, 0x2B5, 0x2BA, 0x2BF, 0x2C4, 0x2C9, 0x2CE, 0x2D3, 0x2D8, 0x2DC, 0x2E1, 0x2E6,
    0x2EB, 0x2F0, 0x2F5, 0x2FA, 0x2FF, 0x304, 0x309, 0x30E, 0x313, 0x318, 0x31D, 0x322, 0x326,
    0x32B, 0x330, 0x335, 0x33A, 0x33F, 0x344, 0x349, 0x34E, 0x353, 0x357, 0x35C, 0x361, 0x366,
    0x36B, 0x370, 0x374, 0x379, 0x37E, 0x383, 0x388, 0x38C, 0x391, 0x396, 0x39B, 0x39F, 0x3A4,
    0x3A9, 0x3AD, 0x3B2, 0x3B7, 0x3BB, 0x3C0, 0x3C5, 0x3C9, 0x3CE, 0x3D2, 0x3D7, 0x3DC, 0x3E0,
    0x3E5, 0x3E9, 0x3ED, 0x3F2, 0x3F6, 0x3FB, 0x3FF, 0x403, 0x408, 0x40C, 0x410, 0x415, 0x419,
    0x41D, 0x421, 0x425, 0x42A, 0x42E, 0x432, 0x436, 0x43A, 0x43E, 0x442, 0x446, 0x44A, 0x44E,
    0x452, 0x455, 0x459, 0x45D, 0x461, 0x465, 0x468, 0x46C, 0x470, 0x473, 0x477, 0x47A, 0x47E,
    0x481, 0x485, 0x488, 0x48C, 0x48F, 0x492, 0x496, 0x499, 0x49C, 0x49F, 0x4A2, 0x4A6, 0x4A9,
    0x4AC, 0x4AF, 0x4B2, 0x4B5, 0x4B7, 0x4BA, 0x4BD, 0x4C0, 0x4C3, 0x4C5, 0x4C8, 0x4CB, 0x4CD,
    0x4D0, 0x4D2, 0x4D5, 0x4D7, 0x4D9, 0x4DC, 0x4DE, 0x4E0, 0x4E3, 0x4E5, 0x4E7, 0x4E9, 0x4EB,
    0x4ED, 0x4EF, 0x4F1, 0x4F3, 0x4F5, 0x4F6, 0x4F8, 0x4FA, 0x4FB, 0x4FD, 0x4FF, 0x500, 0x502,
    0x503, 0x504, 0x506, 0x507, 0x508, 0x50A, 0x50B, 0x50C, 0x50D, 0x50E, 0x50F, 0x510, 0x511,
    0x511, 0x512, 0x513, 0x514, 0x514, 0x515, 0x516, 0x516, 0x517, 0x517, 0x517, 0x518, 0x518,
    0x518, 0x518, 0x518, 0x519, 0x519,
];

#[derive(Clone, Copy, Debug, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum EnvMode {
    Release,
    Attack,
    Decay,
    Sustain,
}

/// One of the eight DSP voices.
#[derive(Clone, Debug, serde::Serialize, serde::Deserialize)]
struct Voice {
    /// Decoded samples, doubled in size so 4-point reads never need to wrap.
    /// Values are stored the way the hardware keeps them: 15-bit samples
    /// shifted left by one (16-bit range, low bit clear).
    buf: [i32; BRR_BUF_SIZE * 2],
    /// Where the next group of four decoded samples is written (0, 4 or 8).
    buf_pos: usize,
    /// Fractional sample position (0x1000 = one sample).
    interp_pos: i32,
    /// Address of the current BRR block.
    brr_addr: u16,
    /// Offset of the next data byte pair within the block (1, 3, 5 or 7).
    brr_offset: u16,
    /// Key-on setup countdown (5..1 while starting, 0 when running).
    kon_delay: u8,
    env_mode: EnvMode,
    /// Current envelope level (0..0x7FF).
    env: i32,
    /// Envelope value before clamping; used by GAIN bent-line mode.
    hidden_env: i32,
    /// ENVX value computed in step 3, written to the register in step 9.
    envx_out: u8,
}

impl Voice {
    fn new() -> Self {
        Self {
            buf: [0; BRR_BUF_SIZE * 2],
            buf_pos: 0,
            interp_pos: 0,
            brr_addr: 0,
            brr_offset: 1,
            kon_delay: 0,
            env_mode: EnvMode::Release,
            env: 0,
            hidden_env: 0,
            envx_out: 0,
        }
    }
}

#[inline]
fn clamp16(v: i32) -> i32 {
    v.clamp(-0x8000, 0x7FFF)
}

#[inline]
fn read_le16(ram: &[u8; 0x10000], addr: u16) -> u16 {
    ram[addr as usize] as u16 | (ram[addr.wrapping_add(1) as usize] as u16) << 8
}

/// S-DSP state.
///
/// The DSP is clocked once per SPC700 cycle ([`Dsp::step`]). Each 32 kHz
/// sample is 32 clocks, and every clock performs the same small piece of work
/// the hardware does at that point (voice steps 1-9 staggered across the
/// eight voices, echo steps 22-30 and global steps 27-30). This makes the
/// exact moment a register write takes effect match the hardware.
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Dsp {
    /// The 128 DSP registers as seen by the SPC700.
    #[serde(with = "crate::serde_state::big_array")]
    regs: [u8; 128],
    voices: [Voice; 8],
    /// Clock within the current sample (0-31).
    phase: u8,

    /// Shared envelope/noise rate counter (counts down, wraps at COUNTER_RANGE).
    counter: u32,
    /// Noise LFSR (15 bits).
    noise: i32,
    /// KON/KOFF are only polled every other sample (16 kHz).
    every_other_sample: bool,
    /// KON bits latched at the last poll.
    kon: u8,
    /// KON bits written by the CPU and not yet acted on.
    new_kon: u8,
    /// KOFF register value latched at the last poll.
    t_koff: u8,

    // Values latched from registers/RAM by earlier pipeline steps
    t_pmon: u8,
    t_non: u8,
    t_eon: u8,
    t_dir: u8,
    t_esa: u8,
    t_echo_enabled: u8,
    t_dir_addr: u16,
    t_brr_next_addr: u16,
    t_adsr0: u8,
    t_brr_header: u8,
    t_brr_byte: u8,
    t_srcn: u8,
    t_pitch: i32,
    /// Output of the voice processed most recently (feeds pitch modulation).
    t_output: i32,
    t_looped: u8,
    endx_buf: u8,
    envx_buf: u8,
    outx_buf: u8,

    // Mixing
    t_main_out: [i32; 2],
    t_echo_out: [i32; 2],
    t_echo_in: [i32; 2],

    // Echo
    /// FIR history, doubled so the 8 taps can be read without wrapping.
    echo_hist: [[i32; 2]; 16],
    echo_hist_pos: usize,
    /// Byte offset of the current echo sample from ESA.
    echo_offset: u32,
    /// Echo buffer size in bytes (latched when echo_offset wraps to 0).
    echo_length: u32,
    t_echo_ptr: u16,

    /// Sample finished by the last call to `step`, if any.
    output: Option<(i16, i16)>,
}

impl Dsp {
    /// Create a DSP in its power-on state.
    pub fn new() -> Self {
        let mut dsp = Self {
            regs: [0; 128],
            voices: std::array::from_fn(|_| Voice::new()),
            phase: 0,
            counter: 0,
            noise: 0x4000,
            every_other_sample: true,
            kon: 0,
            new_kon: 0,
            t_koff: 0,
            t_pmon: 0,
            t_non: 0,
            t_eon: 0,
            t_dir: 0,
            t_esa: 0,
            t_echo_enabled: 0,
            t_dir_addr: 0,
            t_brr_next_addr: 0,
            t_adsr0: 0,
            t_brr_header: 0,
            t_brr_byte: 0,
            t_srcn: 0,
            t_pitch: 0,
            t_output: 0,
            t_looped: 0,
            endx_buf: 0,
            envx_buf: 0,
            outx_buf: 0,
            t_main_out: [0; 2],
            t_echo_out: [0; 2],
            t_echo_in: [0; 2],
            echo_hist: [[0; 2]; 16],
            echo_hist_pos: 0,
            echo_offset: 0,
            echo_length: 0,
            t_echo_ptr: 0,
            output: None,
        };
        // Power-on: soft reset, mute and echo writes disabled.
        dsp.regs[R_FLG] = 0xE0;
        dsp
    }

    /// Reset to power-on state.
    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Load a full register snapshot (e.g. from an SPC file) and reset the
    /// internal pipeline state around it.
    pub fn load_registers(&mut self, regs: &[u8; 128]) {
        *self = Self::new();
        self.regs = *regs;
        // Pending KON from the snapshot is acted on at the next poll.
        self.new_kon = regs[R_KON];
        self.t_dir = regs[R_DIR];
        self.t_esa = regs[R_ESA];
    }

    /// Write to a DSP register ($F3 with $F2 < $80).
    pub fn write_register(&mut self, addr: u8, value: u8) {
        let addr = (addr & 0x7F) as usize;
        self.regs[addr] = value;
        match addr & 0x0F {
            V_ENVX => self.envx_buf = value,
            V_OUTX => self.outx_buf = value,
            0x0C if addr == R_KON => self.new_kon = value,
            0x0C if addr == R_ENDX => {
                // Any write to ENDX clears all bits.
                self.endx_buf = 0;
                self.regs[R_ENDX] = 0;
            }
            _ => {}
        }
    }

    /// Read a DSP register ($F3).
    pub fn read_register(&self, addr: u8) -> u8 {
        self.regs[(addr & 0x7F) as usize]
    }

    /// Run the DSP for one clock (one SPC700 cycle). Returns the stereo
    /// output sample when one is completed (every 32 clocks).
    pub fn step(&mut self, ram: &mut [u8; 0x10000]) -> Option<(i16, i16)> {
        self.output = None;
        match self.phase {
            0 => {
                self.v5(0);
                self.v2(1, ram);
            }
            1 => {
                self.v6();
                self.v3(1, ram);
            }
            // Phases 2-16: voices 0-4 run steps 7/8/9 while the following
            // voices run steps 4/5/6 and 1/2/3.
            2..=16 => {
                let v = ((self.phase - 2) / 3) as usize;
                match (self.phase - 2) % 3 {
                    0 => {
                        self.v7(v);
                        self.v1(v + 3);
                        self.v4(v + 1, ram);
                    }
                    1 => {
                        self.v8(v);
                        self.v5(v + 1);
                        self.v2(v + 2, ram);
                    }
                    _ => {
                        self.v9(v);
                        self.v6();
                        self.v3(v + 2, ram);
                    }
                }
            }
            17 => {
                self.v1(0);
                self.v7(5);
                self.v4(6, ram);
            }
            18 => {
                self.v8(5);
                self.v5(6);
                self.v2(7, ram);
            }
            19 => {
                self.v9(5);
                self.v6();
                self.v3(7, ram);
            }
            20 => {
                self.v1(1);
                self.v7(6);
                self.v4(7, ram);
            }
            21 => {
                self.v8(6);
                self.v5(7);
                self.v2(0, ram);
            }
            22 => {
                self.v3a(0);
                self.v9(6);
                self.v6();
                self.echo_22(ram);
            }
            23 => {
                self.v7(7);
                self.echo_23(ram);
            }
            24 => {
                self.v8(7);
                self.echo_24();
            }
            25 => {
                self.v3b(0, ram);
                self.v9(7);
                self.echo_25();
            }
            26 => self.echo_26(),
            27 => {
                self.t_pmon = self.regs[R_PMON] & 0xFE;
                self.echo_27();
            }
            28 => {
                self.t_non = self.regs[R_NON];
                self.t_eon = self.regs[R_EON];
                self.t_dir = self.regs[R_DIR];
                self.t_echo_enabled = self.regs[R_FLG];
            }
            29 => {
                self.every_other_sample = !self.every_other_sample;
                if self.every_other_sample {
                    // KON bits acted on at the previous poll are cleared.
                    self.new_kon &= !self.kon;
                }
                self.echo_29(ram);
            }
            30 => {
                self.misc_30();
                self.v3c(0);
                self.echo_write(1, ram);
            }
            _ => {
                self.v4(0, ram);
                self.v1(2);
            }
        }
        self.phase = (self.phase + 1) & 31;
        self.output
    }

    /// Run whole samples (32 clocks each) and return the last one.
    /// Convenience for tests and tools that don't need clock precision.
    pub fn clock(&mut self, ram: &mut [u8; 0x10000]) -> (i16, i16) {
        let mut last = (0, 0);
        for _ in 0..32 {
            if let Some(s) = self.step(ram) {
                last = s;
            }
        }
        last
    }

    // ----------------------------------------------------------------- misc

    fn misc_30(&mut self) {
        if self.every_other_sample {
            self.kon = self.new_kon;
            self.t_koff = self.regs[R_KOFF];
        }
        self.counter = if self.counter == 0 {
            COUNTER_RANGE - 1
        } else {
            self.counter - 1
        };
        if rate_fires(self.counter, (self.regs[R_FLG] & 0x1F) as usize) {
            let feedback = (self.noise << 13) ^ (self.noise << 14);
            self.noise = (feedback & 0x4000) ^ (self.noise >> 1);
        }
    }

    // --------------------------------------------------------------- voices

    #[inline]
    fn vreg(&self, v: usize, reg: usize) -> u8 {
        self.regs[v * 0x10 + reg]
    }

    /// Step 1: sample directory address.
    fn v1(&mut self, v: usize) {
        self.t_dir_addr = (self.t_dir as u16) * 0x100 + (self.t_srcn as u16) * 4;
        self.t_srcn = self.vreg(v, V_SRCN);
    }

    /// Step 2: read start/loop address, ADSR1 and pitch low.
    fn v2(&mut self, v: usize, ram: &[u8; 0x10000]) {
        // Start address while keying on, else loop address.
        let entry = if self.voices[v].kon_delay != 0 {
            self.t_dir_addr
        } else {
            self.t_dir_addr.wrapping_add(2)
        };
        self.t_brr_next_addr = read_le16(ram, entry);
        self.t_adsr0 = self.vreg(v, V_ADSR0);
        self.t_pitch = self.vreg(v, V_PITCHL) as i32;
    }

    /// Step 3a: pitch high.
    fn v3a(&mut self, v: usize) {
        self.t_pitch += (self.vreg(v, V_PITCHH) as i32 & 0x3F) << 8;
    }

    /// Step 3b: read the BRR header and the next data byte.
    fn v3b(&mut self, v: usize, ram: &[u8; 0x10000]) {
        let voice = &self.voices[v];
        self.t_brr_byte = ram[voice.brr_addr.wrapping_add(voice.brr_offset) as usize];
        self.t_brr_header = ram[voice.brr_addr as usize];
    }

    /// Step 3c: pitch modulation, key-on setup, interpolation, envelope.
    fn v3c(&mut self, v: usize) {
        let vbit = 1u8 << v;
        if self.t_pmon & vbit != 0 {
            self.t_pitch += ((self.t_output >> 5) * self.t_pitch) >> 10;
        }

        let voice = &mut self.voices[v];
        if voice.kon_delay != 0 {
            // Key-on: 5 samples of silence while the first BRR data is decoded.
            if voice.kon_delay == 5 {
                voice.brr_addr = self.t_brr_next_addr;
                voice.brr_offset = 1;
                voice.buf_pos = 0;
                self.t_brr_header = 0; // header is ignored on this sample
            }
            voice.env = 0;
            voice.hidden_env = 0;
            voice.kon_delay -= 1;
            // Decode during the last three setup samples.
            voice.interp_pos = if voice.kon_delay & 3 != 0 { 0x4000 } else { 0 };
            self.t_pitch = 0;
        }

        let sample = if self.t_non & vbit != 0 {
            (self.noise * 2) as i16 as i32
        } else {
            interpolate(voice)
        };
        self.t_output = ((sample * voice.env) >> 11) & !1;
        voice.envx_out = (voice.env >> 4) as u8;

        // Soft reset or end of a non-looping sample silences the voice at once.
        if self.regs[R_FLG] & 0x80 != 0 || self.t_brr_header & 3 == 1 {
            voice.env_mode = EnvMode::Release;
            voice.env = 0;
        }

        if self.every_other_sample {
            if self.t_koff & vbit != 0 {
                voice.env_mode = EnvMode::Release;
            }
            if self.kon & vbit != 0 {
                voice.kon_delay = 5;
                voice.env_mode = EnvMode::Attack;
            }
        }

        if voice.kon_delay == 0 {
            let rb = v * 0x10;
            run_envelope(
                voice,
                self.t_adsr0,
                self.regs[rb + V_ADSR1],
                self.regs[rb + V_GAIN],
                self.counter,
            );
        }
    }

    fn v3(&mut self, v: usize, ram: &[u8; 0x10000]) {
        self.v3a(v);
        self.v3b(v, ram);
        self.v3c(v);
    }

    /// Step 4: BRR decoding, pitch advance, left output.
    fn v4(&mut self, v: usize, ram: &[u8; 0x10000]) {
        self.t_looped = 0;
        let voice = &mut self.voices[v];
        if voice.interp_pos >= 0x4000 {
            let byte2 = ram[voice.brr_addr.wrapping_add(voice.brr_offset + 1) as usize];
            let nibbles = ((self.t_brr_byte as i32) << 8) | byte2 as i32;
            decode_brr(voice, self.t_brr_header, nibbles);
            voice.brr_offset += 2;
            if voice.brr_offset >= BRR_BLOCK_SIZE {
                voice.brr_addr = voice.brr_addr.wrapping_add(BRR_BLOCK_SIZE);
                if self.t_brr_header & 1 != 0 {
                    voice.brr_addr = self.t_brr_next_addr;
                    self.t_looped = 1 << v;
                }
                voice.brr_offset = 1;
            }
        }
        voice.interp_pos = ((voice.interp_pos & 0x3FFF) + self.t_pitch).min(0x7FFF);
        self.voice_output(v, 0);
    }

    /// Step 5: right output, ENDX update.
    fn v5(&mut self, v: usize) {
        self.voice_output(v, 1);
        let mut endx = self.regs[R_ENDX] | self.t_looped;
        if self.voices[v].kon_delay == 5 {
            endx &= !(1 << v);
        }
        self.endx_buf = endx;
    }

    /// Step 6: latch OUTX.
    fn v6(&mut self) {
        self.outx_buf = (self.t_output >> 8) as u8;
    }

    /// Step 7: write ENDX, latch ENVX.
    fn v7(&mut self, v: usize) {
        self.regs[R_ENDX] = self.endx_buf;
        self.envx_buf = self.voices[v].envx_out;
    }

    /// Step 8: write OUTX.
    fn v8(&mut self, v: usize) {
        self.regs[v * 0x10 + V_OUTX] = self.outx_buf;
    }

    /// Step 9: write ENVX.
    fn v9(&mut self, v: usize) {
        self.regs[v * 0x10 + V_ENVX] = self.envx_buf;
    }

    fn voice_output(&mut self, v: usize, ch: usize) {
        let vol = self.vreg(v, V_VOLL + ch) as i8 as i32;
        let amp = (self.t_output * vol) >> 7;
        self.t_main_out[ch] = clamp16(self.t_main_out[ch] + amp);
        if self.t_eon & (1 << v) != 0 {
            self.t_echo_out[ch] = clamp16(self.t_echo_out[ch] + amp);
        }
    }

    // ----------------------------------------------------------------- echo

    /// FIR tap `i` (0 = oldest history sample, 7 = newest).
    #[inline]
    fn fir_tap(&self, i: usize, ch: usize) -> i32 {
        let coef = self.regs[R_FIR + i * 0x10] as i8 as i32;
        (self.echo_hist[self.echo_hist_pos + i + 1][ch] * coef) >> 6
    }

    fn echo_read(&mut self, ch: usize, ram: &[u8; 0x10000]) {
        let s = read_le16(ram, self.t_echo_ptr.wrapping_add(ch as u16 * 2)) as i16 as i32;
        self.echo_hist[self.echo_hist_pos][ch] = s >> 1;
        self.echo_hist[self.echo_hist_pos + 8][ch] = s >> 1;
    }

    fn echo_22(&mut self, ram: &[u8; 0x10000]) {
        self.echo_hist_pos = (self.echo_hist_pos + 1) & 7;
        self.t_echo_ptr = ((self.t_esa as u32) * 0x100 + self.echo_offset) as u16;
        self.echo_read(0, ram);
        self.t_echo_in = [self.fir_tap(0, 0), self.fir_tap(0, 1)];
    }

    fn echo_23(&mut self, ram: &[u8; 0x10000]) {
        for ch in 0..2 {
            self.t_echo_in[ch] += self.fir_tap(1, ch) + self.fir_tap(2, ch);
        }
        self.echo_read(1, ram);
    }

    fn echo_24(&mut self) {
        for ch in 0..2 {
            self.t_echo_in[ch] += self.fir_tap(3, ch) + self.fir_tap(4, ch) + self.fir_tap(5, ch);
        }
    }

    fn echo_25(&mut self) {
        for ch in 0..2 {
            // The first seven taps wrap at 16 bits; only the last add clamps.
            let mut sum = (self.t_echo_in[ch] + self.fir_tap(6, ch)) as i16 as i32;
            sum += self.fir_tap(7, ch) as i16 as i32;
            self.t_echo_in[ch] = clamp16(sum) & !1;
        }
    }

    /// Main volume + echo volume for one channel.
    fn echo_output(&self, ch: usize) -> i32 {
        let mvol = self.regs[R_MVOLL + ch * 0x10] as i8 as i32;
        let evol = self.regs[R_EVOLL + ch * 0x10] as i8 as i32;
        clamp16(
            ((self.t_main_out[ch] * mvol) >> 7) as i16 as i32
                + ((self.t_echo_in[ch] * evol) >> 7) as i16 as i32,
        )
    }

    fn echo_26(&mut self) {
        // Left output is computed here, right one clock later.
        self.t_main_out[0] = self.echo_output(0);
        let efb = self.regs[R_EFB] as i8 as i32;
        for ch in 0..2 {
            let fb = self.t_echo_out[ch] + ((self.t_echo_in[ch] * efb) >> 7) as i16 as i32;
            self.t_echo_out[ch] = clamp16(fb) & !1;
        }
    }

    fn echo_27(&mut self) {
        let mut l = self.t_main_out[0];
        let mut r = self.echo_output(1);
        self.t_main_out = [0; 2];
        if self.regs[R_FLG] & 0x40 != 0 {
            l = 0;
            r = 0;
        }
        self.output = Some((l as i16, r as i16));
    }

    fn echo_29(&mut self, ram: &mut [u8; 0x10000]) {
        self.t_esa = self.regs[R_ESA];
        if self.echo_offset == 0 {
            self.echo_length = (self.regs[R_EDL] as u32 & 0x0F) * 0x800;
        }
        self.echo_offset += 4;
        if self.echo_offset >= self.echo_length {
            self.echo_offset = 0;
        }
        self.echo_write(0, ram);
        self.t_echo_enabled = self.regs[R_FLG];
    }

    fn echo_write(&mut self, ch: usize, ram: &mut [u8; 0x10000]) {
        if self.t_echo_enabled & 0x20 == 0 {
            let addr = self.t_echo_ptr.wrapping_add(ch as u16 * 2);
            let val = self.t_echo_out[ch];
            ram[addr as usize] = val as u8;
            ram[addr.wrapping_add(1) as usize] = (val >> 8) as u8;
        }
        self.t_echo_out[ch] = 0;
    }
}

/// True when `rate` fires at this value of the shared rate counter.
#[inline]
fn rate_fires(counter: u32, rate: usize) -> bool {
    (counter + COUNTER_OFFSETS[rate]).is_multiple_of(COUNTER_RATES[rate])
}

/// 4-point Gaussian interpolation of the voice's decoded samples.
fn interpolate(v: &Voice) -> i32 {
    let offset = ((v.interp_pos >> 4) & 0xFF) as usize;
    let base = (v.interp_pos >> 12) as usize + v.buf_pos;
    let s = &v.buf[base..base + 4];
    let g = |i: usize| GAUSSIAN_TABLE[i] as i32;
    let mut out = (g(255 - offset) * s[0]) >> 11;
    out += (g(511 - offset) * s[1]) >> 11;
    out += (g(256 + offset) * s[2]) >> 11;
    out = out as i16 as i32;
    out += (g(offset) * s[3]) >> 11;
    clamp16(out) & !1
}

/// Decode four BRR nibbles (`nibbles` holds two data bytes, high nibble first).
fn decode_brr(v: &mut Voice, header: u8, mut nibbles: i32) {
    let shift = (header >> 4) as i32;
    let filter = header & 0x0C;
    let pos = v.buf_pos;
    v.buf_pos = if pos + 4 >= BRR_BUF_SIZE { 0 } else { pos + 4 };

    for i in pos..pos + 4 {
        // Sign-extended top nibble.
        let mut s = ((nibbles as i16) >> 12) as i32;
        nibbles <<= 4;
        s = (s << shift) >> 1;
        if shift >= 0xD {
            // Invalid shift: result is 0 or -2048 depending on sign.
            s = (s >> 25) << 11;
        }

        // Previous two samples (the mirrored half avoids wrapping).
        let p1 = v.buf[i + BRR_BUF_SIZE - 1];
        let p2 = v.buf[i + BRR_BUF_SIZE - 2] >> 1;
        match filter {
            0x04 => {
                s += p1 >> 1;
                s += (-p1) >> 5;
            }
            0x08 => {
                s += p1;
                s -= p2;
                s += p2 >> 4;
                s += (p1 * -3) >> 6;
            }
            0x0C => {
                s += p1;
                s -= p2;
                s += (p1 * -13) >> 7;
                s += (p2 * 3) >> 4;
            }
            _ => {}
        }
        s = clamp16(s);
        s = (s * 2) as i16 as i32; // keep 15 bits, stored doubled
        v.buf[i] = s;
        v.buf[i + BRR_BUF_SIZE] = s;
    }
}

/// Run one envelope step (once per sample while not keying on).
fn run_envelope(v: &mut Voice, adsr0: u8, adsr1: u8, gain: u8, counter: u32) {
    let mut env = v.env;
    if v.env_mode == EnvMode::Release {
        env -= 8;
        v.env = env.max(0);
        return;
    }

    let rate: usize;
    let mut env_data = adsr1 as i32;
    if adsr0 & 0x80 != 0 {
        // ADSR
        match v.env_mode {
            EnvMode::Attack => {
                rate = ((adsr0 & 0x0F) as usize) * 2 + 1;
                env += if rate < 31 { 0x20 } else { 0x400 };
            }
            EnvMode::Decay => {
                env -= 1;
                env -= env >> 8;
                rate = (((adsr0 >> 3) & 0x0E) + 0x10) as usize;
            }
            _ => {
                env -= 1;
                env -= env >> 8;
                rate = (adsr1 & 0x1F) as usize;
            }
        }
    } else {
        // GAIN
        env_data = gain as i32;
        let mode = gain >> 5;
        if mode < 4 {
            // Direct
            env = (gain as i32) * 0x10;
            rate = 31;
        } else {
            rate = (gain & 0x1F) as usize;
            match mode {
                // Linear decrease
                4 => env -= 0x20,
                // Exponential decrease
                5 => {
                    env -= 1;
                    env -= env >> 8;
                }
                // Linear increase
                6 => env += 0x20,
                // Bent line increase
                _ => {
                    env += if (v.hidden_env as u32) < 0x600 {
                        0x20
                    } else {
                        0x08
                    }
                }
            }
        }
    }

    // Sustain level reached (top 3 bits of ADSR2, or of GAIN in GAIN mode).
    if (env >> 8) == (env_data >> 5) && v.env_mode == EnvMode::Decay {
        v.env_mode = EnvMode::Sustain;
    }
    v.hidden_env = env;

    if !(0..=0x7FF).contains(&env) {
        env = if env < 0 { 0 } else { 0x7FF };
        if v.env_mode == EnvMode::Attack {
            v.env_mode = EnvMode::Decay;
        }
    }

    if rate_fires(counter, rate) {
        v.env = env;
    }
}

impl Default for Dsp {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// RAM with a sample directory at $0100 and one looping BRR sample
    /// (constant value) at $0200.
    fn ram_with_sample() -> Box<[u8; 0x10000]> {
        let mut ram = Box::new([0u8; 0x10000]);
        ram[0x0100..0x0104].copy_from_slice(&[0x00, 0x02, 0x00, 0x02]);
        // shift 12, filter 0, loop + end; all nibbles 1 -> 0x1000 >> 1 = 0x800
        ram[0x0200] = 0xC3;
        for b in &mut ram[0x0201..0x0209] {
            *b = 0x11;
        }
        ram
    }

    fn setup_voice0(dsp: &mut Dsp) {
        dsp.write_register(0x6C, 0x20); // FLG: no reset/mute, echo writes off
        dsp.write_register(0x5D, 0x01); // DIR = $0100
        dsp.write_register(0x0C, 0x7F); // MVOLL
        dsp.write_register(0x1C, 0x7F); // MVOLR
        dsp.write_register(0x00, 0x7F); // V0 VOLL
        dsp.write_register(0x01, 0x7F); // V0 VOLR
        dsp.write_register(0x03, 0x10); // pitch $1000 (1:1)
        dsp.write_register(0x05, 0x8F); // ADSR, attack rate 15 (instant)
        dsp.write_register(0x06, 0xE0); // sustain level 7, no sustain decay
    }

    #[test]
    fn test_brr_filter0_and_invalid_shift() {
        let mut v = Voice::new();
        // shift 12, nibbles 7 and -8: (7 << 12) >> 1 = 0x3800, doubled
        decode_brr(&mut v, 0xC0, 0x78_00);
        assert_eq!(v.buf[0], 0x3800 * 2);
        assert_eq!(v.buf[1], (-0x4000i32 * 2) as i16 as i32);
        // shift 13+ gives 0 or -2048 (doubled: -4096)
        let mut v = Voice::new();
        decode_brr(&mut v, 0xD0, 0x7F_00);
        assert_eq!(v.buf[0], 0);
        assert_eq!(v.buf[1], -4096);
        // the mirror half is kept in sync
        assert_eq!(v.buf[1 + BRR_BUF_SIZE], -4096);
    }

    #[test]
    fn test_key_on_plays_sample_and_clears_endx() {
        let mut ram = ram_with_sample();
        let mut dsp = Dsp::new();
        setup_voice0(&mut dsp);
        dsp.regs[R_ENDX] = 0xFF;
        dsp.write_register(0x4C, 0x01);
        let mut peak = 0;
        for _ in 0..64 {
            let (l, r) = dsp.clock(&mut ram);
            assert_eq!(l, r);
            peak = peak.max(l);
        }
        assert!(peak > 0x0500, "voice should be audible, peak {peak:#x}");
        // The one-block sample loops, so ENDX gets set again after KON cleared it
        assert_eq!(dsp.read_register(0x7C) & 0x01, 0x01);
        assert_eq!(dsp.read_register(0x08), 0x7F, "ENVX at full level");
        // Writing ENDX clears it
        dsp.write_register(0x7C, 0x55);
        assert_eq!(dsp.read_register(0x7C), 0);
    }

    #[test]
    fn test_key_off_releases() {
        let mut ram = ram_with_sample();
        let mut dsp = Dsp::new();
        setup_voice0(&mut dsp);
        dsp.write_register(0x4C, 0x01);
        for _ in 0..16 {
            dsp.clock(&mut ram);
        }
        dsp.write_register(0x5C, 0x01);
        // Release: -8 per sample from 0x7FF reaches 0 within 256 samples
        for _ in 0..260 {
            dsp.clock(&mut ram);
        }
        assert_eq!(dsp.read_register(0x08), 0);
        assert_eq!(dsp.clock(&mut ram), (0, 0));
    }

    #[test]
    fn test_soft_reset_and_mute() {
        let mut ram = ram_with_sample();
        let mut dsp = Dsp::new();
        setup_voice0(&mut dsp);
        dsp.write_register(0x4C, 0x01);
        for _ in 0..16 {
            dsp.clock(&mut ram);
        }
        dsp.write_register(0x6C, 0x60); // mute
        assert_eq!(dsp.clock(&mut ram), (0, 0));
        dsp.write_register(0x6C, 0xA0); // soft reset: envelopes to 0
                                        // ENVX shows it after the pipeline latency (a little over 2 samples)
        for _ in 0..3 {
            dsp.clock(&mut ram);
        }
        assert_eq!(dsp.read_register(0x08), 0);
    }

    #[test]
    fn test_echo_writes_buffer() {
        let mut ram = ram_with_sample();
        let mut dsp = Dsp::new();
        setup_voice0(&mut dsp);
        dsp.write_register(0x6D, 0x80); // ESA $8000
        dsp.write_register(0x7D, 0x01); // EDL 1 = 2 KB
        dsp.write_register(0x4D, 0x01); // EON voice 0
        dsp.write_register(0x6C, 0x00); // echo writes on
        dsp.write_register(0x4C, 0x01);
        for _ in 0..64 {
            dsp.clock(&mut ram);
        }
        assert!(ram[0x8000..0x8800].iter().any(|&b| b != 0));
        assert!(ram[0x8800..0x9000].iter().all(|&b| b == 0));
    }

    #[test]
    fn test_noise_lfsr_changes() {
        let mut dsp = Dsp::new();
        let mut ram = Box::new([0u8; 0x10000]);
        dsp.write_register(0x6C, 0x3F); // fastest noise rate
        let start = dsp.noise;
        dsp.clock(&mut ram);
        assert_ne!(dsp.noise, start);
        assert!(dsp.noise < 0x8000);
    }

    #[test]
    fn test_output_every_32_clocks() {
        let mut dsp = Dsp::new();
        let mut ram = Box::new([0u8; 0x10000]);
        let produced = (0..32 * 10)
            .filter(|_| dsp.step(&mut ram).is_some())
            .count();
        assert_eq!(produced, 10);
    }
}

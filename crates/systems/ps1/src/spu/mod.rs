//! PlayStation SPU (Sound Processing Unit).
//!
//! - 24 voices playing SPU-ADPCM from 512 KB sound RAM, 4-point Gaussian
//!   interpolation, pitch modulation, noise, ADSR envelopes, volume sweeps
//! - Reverb unit at 22.05 kHz with the 39-tap FIR resampler
//! - CD audio input (CD-DA and XA-ADPCM from the CD-ROM controller)
//! - Capture buffers (CD left/right, voice 1 and 3) and the SPU IRQ
//! - Sound RAM transfers through the FIFO and DMA channel 4
//!
//! One call to [`Spu::tick`] produces one 44.1 kHz stereo sample (every
//! 768 CPU cycles).
//!
//! References:
//! - psx-spx Sound Processing Unit: <https://psx-spx.consoledev.net/soundprocessingunitspu/>

pub(crate) mod tables;

use tables::{ADPCM_NEG, ADPCM_POS, GAUSS, REVERB_FIR};

/// SPU RAM size: 512 KB
pub const SPU_RAM_SIZE: usize = 512 * 1024;
const RAM_MASK: u32 = SPU_RAM_SIZE as u32 - 1;
/// Number of voices
pub const NUM_VOICES: usize = 24;
/// Output sample rate
pub const SPU_SAMPLE_RATE: u32 = 44100;
/// Audio kept for the frontend before old samples are dropped (stereo pairs).
const MAX_BUFFERED: usize = SPU_SAMPLE_RATE as usize;

// ============================================================================
// Envelopes (ADSR and volume sweep share the same generator)
// ============================================================================

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
struct EnvParams {
    shift: u8,
    step: u8,
    exponential: bool,
    decreasing: bool,
    phase_negative: bool,
}

/// One 44.1 kHz step of the envelope generator (psx-spx "Envelope
/// Operation depending on Shift/Step/Mode/Direction").
fn envelope_tick(level: i16, p: EnvParams, counter: &mut u32) -> i16 {
    let shift = p.shift as i32;
    let mut step: i32 = 7 - p.step as i32;
    if p.decreasing ^ p.phase_negative {
        step = !step;
    }
    step <<= (11 - shift).max(0);
    let mut inc: u32 = 0x8000 >> (shift - 11).clamp(0, 31);
    let level32 = level as i32;
    if p.exponential && !p.decreasing && level32 > 0x6000 {
        if shift < 10 {
            step >>= 2;
        } else if shift >= 11 {
            inc >>= 2;
        } else {
            step >>= 1;
            inc >>= 1;
        }
    } else if p.exponential && p.decreasing {
        // Rounded down, so that the level still falls when it is low.
        step = (step * level32) >> 15;
    }
    let rate = p.step as u32 | (p.shift as u32) << 2;
    if rate != 0x7F {
        inc = inc.max(1);
    }
    *counter += inc;
    if *counter & 0x8000 == 0 {
        return level;
    }
    *counter = 0;
    let new = level32 + step;
    let new = if !p.decreasing {
        new.clamp(-0x8000, 0x7FFF)
    } else if p.phase_negative {
        new.clamp(-0x8000, 0)
    } else {
        new.max(0)
    };
    new as i16
}

/// A volume register: fixed level or sweep.
#[derive(Debug, Clone, Copy, Default, serde::Serialize, serde::Deserialize)]
struct Volume {
    reg: u16,
    level: i16,
    counter: u32,
}

impl Volume {
    fn write(&mut self, val: u16) {
        self.reg = val;
        if val & 0x8000 == 0 {
            self.level = (val << 1) as i16;
        }
        self.counter = 0;
    }

    fn tick(&mut self) {
        if self.reg & 0x8000 == 0 {
            return;
        }
        let p = EnvParams {
            exponential: self.reg & 0x4000 != 0,
            decreasing: self.reg & 0x2000 != 0,
            phase_negative: self.reg & 0x1000 != 0,
            shift: ((self.reg >> 2) & 0x1F) as u8,
            step: (self.reg & 3) as u8,
        };
        self.level = envelope_tick(self.level, p, &mut self.counter);
    }
}

#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum AdsrPhase {
    #[default]
    Off,
    Attack,
    Decay,
    Sustain,
    Release,
}

// ============================================================================
// Voice
// ============================================================================

#[derive(Debug, Clone, Default, serde::Serialize, serde::Deserialize)]
struct Voice {
    vol_l: Volume,
    vol_r: Volume,
    pitch: u16,
    start_addr: u16,
    adsr1: u16,
    adsr2: u16,
    envx: i16,
    repeat_addr: u16,
    /// The program wrote the repeat address after key on: loop start flags
    /// in the sample data no longer change it.
    #[serde(default)]
    is_repeat_fixed: bool,
    /// Current block address in bytes.
    cur_addr: u32,
    /// Pitch counter: bits 12+ = sample in block, bits 4-11 = interpolation.
    counter: u32,
    /// Three samples of the previous block, then the 28 of the current one.
    samples: [i16; 31],
    block_flags: u8,
    adpcm_old: i32,
    adpcm_older: i32,
    phase: AdsrPhase,
    env_counter: u32,
    /// VxOUTX: last output after the envelope (used for pitch modulation).
    out: i16,
}

impl Voice {
    fn adsr_params(&self) -> EnvParams {
        let (a1, a2) = (self.adsr1, self.adsr2);
        match self.phase {
            AdsrPhase::Attack => EnvParams {
                exponential: a1 & 0x8000 != 0,
                shift: ((a1 >> 10) & 0x1F) as u8,
                step: ((a1 >> 8) & 3) as u8,
                ..Default::default()
            },
            AdsrPhase::Decay => EnvParams {
                exponential: true,
                decreasing: true,
                shift: ((a1 >> 4) & 0xF) as u8,
                step: 0,
                ..Default::default()
            },
            AdsrPhase::Sustain => EnvParams {
                exponential: a2 & 0x8000 != 0,
                decreasing: a2 & 0x4000 != 0,
                shift: ((a2 >> 8) & 0x1F) as u8,
                step: ((a2 >> 6) & 3) as u8,
                ..Default::default()
            },
            AdsrPhase::Release | AdsrPhase::Off => EnvParams {
                exponential: a2 & 0x20 != 0,
                decreasing: true,
                shift: (a2 & 0x1F) as u8,
                step: 0,
                ..Default::default()
            },
        }
    }

    fn sustain_level(&self) -> i16 {
        (((self.adsr1 & 0xF) as i32 + 1) * 0x800).min(0x7FFF) as i16
    }

    fn tick_adsr(&mut self) {
        if self.phase == AdsrPhase::Off {
            self.envx = 0;
            return;
        }
        let p = self.adsr_params();
        self.envx = envelope_tick(self.envx, p, &mut self.env_counter);
        match self.phase {
            AdsrPhase::Attack if self.envx == 0x7FFF => {
                self.phase = AdsrPhase::Decay;
                self.env_counter = 0;
            }
            AdsrPhase::Decay if self.envx <= self.sustain_level() => {
                self.phase = AdsrPhase::Sustain;
                self.env_counter = 0;
            }
            AdsrPhase::Release if self.envx <= 0 => {
                self.phase = AdsrPhase::Off;
                self.envx = 0;
            }
            _ => {}
        }
    }

    fn decode_block(&mut self, block: &[u8; 16]) {
        let shift = match block[0] & 0xF {
            s @ 0..=12 => s,
            _ => 9,
        };
        let filter = ((block[0] >> 4) & 7).min(4) as usize;
        self.block_flags = block[1];
        // Keep the last three samples for interpolation.
        self.samples.copy_within(28..31, 0);
        let (f0, f1) = (ADPCM_POS[filter], ADPCM_NEG[filter]);
        for i in 0..28 {
            let byte = block[2 + i / 2];
            let nibble = if i & 1 == 0 { byte & 0xF } else { byte >> 4 };
            let t = (((nibble as i16) << 12) >> shift) as i32;
            let s = t + ((self.adpcm_old * f0 + self.adpcm_older * f1 + 32) >> 6);
            let s = s.clamp(-0x8000, 0x7FFF);
            self.samples[3 + i] = s as i16;
            self.adpcm_older = self.adpcm_old;
            self.adpcm_old = s;
        }
    }

    fn interpolate(&self) -> i32 {
        let i = ((self.counter >> 4) & 0xFF) as usize;
        let idx = (self.counter >> 12) as usize + 3;
        let s = |k: usize| self.samples[idx - k] as i32;
        let mut out = (GAUSS[0xFF - i] * s(3)) >> 15;
        out += (GAUSS[0x1FF - i] * s(2)) >> 15;
        out += (GAUSS[0x100 + i] * s(1)) >> 15;
        out += (GAUSS[i] * s(0)) >> 15;
        out
    }
}

// ============================================================================
// SPU
// ============================================================================

/// Reverb register indices (offset 0x1C0 + 2*n).
mod rv {
    pub const DAPF1: usize = 0;
    pub const DAPF2: usize = 1;
    pub const VIIR: usize = 2;
    pub const VCOMB1: usize = 3;
    pub const VCOMB2: usize = 4;
    pub const VCOMB3: usize = 5;
    pub const VCOMB4: usize = 6;
    pub const VWALL: usize = 7;
    pub const VAPF1: usize = 8;
    pub const VAPF2: usize = 9;
    pub const MLSAME: usize = 10;
    pub const MRSAME: usize = 11;
    pub const MLCOMB1: usize = 12;
    pub const MRCOMB1: usize = 13;
    pub const MLCOMB2: usize = 14;
    pub const MRCOMB2: usize = 15;
    pub const DLSAME: usize = 16;
    pub const DRSAME: usize = 17;
    pub const MLDIFF: usize = 18;
    pub const MRDIFF: usize = 19;
    pub const MLCOMB3: usize = 20;
    pub const MRCOMB3: usize = 21;
    pub const MLCOMB4: usize = 22;
    pub const MRCOMB4: usize = 23;
    pub const DLDIFF: usize = 24;
    pub const DRDIFF: usize = 25;
    pub const MLAPF1: usize = 26;
    pub const MRAPF1: usize = 27;
    pub const MLAPF2: usize = 28;
    pub const MRAPF2: usize = 29;
    pub const VLIN: usize = 30;
    pub const VRIN: usize = 31;
}

// ATTR (SPUCNT) bits
const CNT_CD_ENABLE: u16 = 1 << 0;
const CNT_CD_REVERB: u16 = 1 << 2;
const CNT_IRQ_ENABLE: u16 = 1 << 6;
const CNT_REVERB_ENABLE: u16 = 1 << 7;
const CNT_UNMUTE: u16 = 1 << 14;
const CNT_ENABLE: u16 = 1 << 15;

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Spu {
    #[serde(with = "emu_core::serde_state::blob")]
    ram: Vec<u8>,
    #[serde(with = "emu_core::serde_state::big_array")]
    voices: [Voice; NUM_VOICES],
    /// Raw register file (offsets 0x000-0x3FF from 1F801C00h), for reads
    /// of registers without side effects.
    regs: Vec<u16>,
    main_vol: [Volume; 2],
    reverb_vol: [i16; 2],
    cd_vol: [i16; 2],
    ext_vol: [i16; 2],
    pmon: u32,
    non: u32,
    eon: u32,
    endx: u32,
    ctrl: u16,
    irq_addr: u16,
    irq_flag: bool,
    irq_pending: bool,
    transfer_addr: u16,
    transfer_cur: u32,
    fifo: Vec<u16>,
    noise_level: u16,
    noise_timer: i32,
    capture_pos: u32,
    // Reverb
    reverb: [u16; 32],
    reverb_base: u32,
    reverb_cur: u32,
    #[serde(with = "emu_core::serde_state::big_array2")]
    reverb_in: [[i16; 64]; 2],
    #[serde(with = "emu_core::serde_state::big_array2")]
    reverb_out: [[i16; 64]; 2],
    reverb_pos: usize,
    reverb_odd: bool,
    /// Not in states of version 0.0.44 and older
    #[serde(default)]
    audio_buffer: Vec<i16>,
}

impl Default for Spu {
    fn default() -> Self {
        Self::new()
    }
}

impl Spu {
    pub fn new() -> Self {
        Self {
            ram: vec![0; SPU_RAM_SIZE],
            voices: Default::default(),
            regs: vec![0; 0x200],
            main_vol: Default::default(),
            reverb_vol: [0; 2],
            cd_vol: [0; 2],
            ext_vol: [0; 2],
            pmon: 0,
            non: 0,
            eon: 0,
            endx: 0,
            ctrl: 0,
            irq_addr: 0,
            irq_flag: false,
            irq_pending: false,
            transfer_addr: 0,
            transfer_cur: 0,
            fifo: Vec::with_capacity(32),
            noise_level: 1,
            noise_timer: 0,
            capture_pos: 0,
            reverb: [0; 32],
            reverb_base: 0,
            reverb_cur: 0,
            reverb_in: [[0; 64]; 2],
            reverb_out: [[0; 64]; 2],
            reverb_pos: 0,
            reverb_odd: false,
            audio_buffer: Vec::new(),
        }
    }

    pub fn reset(&mut self) {
        *self = Self::new();
    }

    /// Sound RAM (for debugging and tests).
    pub fn ram(&self) -> &[u8] {
        &self.ram
    }

    /// SPUSTAT (1F801DAEh).
    pub fn spustat(&self) -> u16 {
        let mode = (self.ctrl >> 4) & 3;
        let mut s = self.ctrl & 0x3F;
        if self.irq_flag {
            s |= 1 << 6;
        }
        if self.ctrl & 0x20 != 0 {
            s |= 1 << 7;
        }
        match mode {
            2 => s |= 1 << 8,
            3 => s |= 1 << 9,
            _ => {}
        }
        if self.capture_pos >= 0x100 {
            s |= 1 << 11;
        }
        s
    }

    /// Returns true once for each rising edge of the SPU interrupt.
    pub fn take_irq(&mut self) -> bool {
        std::mem::take(&mut self.irq_pending)
    }

    /// Check an SPU RAM access against the IRQ address.
    fn check_irq(&mut self, addr: u32, len: u32) {
        if self.ctrl & CNT_IRQ_ENABLE == 0 || self.irq_flag {
            return;
        }
        let irq = (self.irq_addr as u32 * 8) & RAM_MASK;
        if irq >= addr && irq < addr + len {
            self.irq_flag = true;
            self.irq_pending = true;
        }
    }

    fn ram16(&self, addr: u32) -> u16 {
        let a = (addr & RAM_MASK & !1) as usize;
        u16::from_le_bytes([self.ram[a], self.ram[a + 1]])
    }

    fn write_ram16(&mut self, addr: u32, val: u16) {
        let a = (addr & RAM_MASK & !1) as usize;
        self.ram[a..a + 2].copy_from_slice(&val.to_le_bytes());
    }

    // ------------------------------------------------------------------
    // Registers
    // ------------------------------------------------------------------

    pub fn read_register(&self, offset: u32) -> u16 {
        let offset = offset & 0x3FE;
        match offset {
            0x000..=0x17F => {
                let v = &self.voices[(offset >> 4) as usize];
                match offset & 0xF {
                    0xC => v.envx as u16,
                    0xE => v.repeat_addr,
                    _ => self.regs[(offset >> 1) as usize],
                }
            }
            0x19C => self.endx as u16,
            0x19E => (self.endx >> 16) as u16,
            0x1AA => self.ctrl,
            0x1AE => self.spustat(),
            0x1B8 => self.main_vol[0].level as u16,
            0x1BA => self.main_vol[1].level as u16,
            0x200..=0x25F => {
                let v = &self.voices[((offset - 0x200) >> 2) as usize];
                if offset & 2 == 0 {
                    v.vol_l.level as u16
                } else {
                    v.vol_r.level as u16
                }
            }
            _ => self.regs.get((offset >> 1) as usize).copied().unwrap_or(0),
        }
    }

    pub fn write_register(&mut self, offset: u32, val: u16) {
        let offset = offset & 0x3FE;
        if let Some(r) = self.regs.get_mut((offset >> 1) as usize) {
            *r = val;
        }
        match offset {
            0x000..=0x17F => {
                let v = &mut self.voices[(offset >> 4) as usize];
                match offset & 0xF {
                    0x0 => v.vol_l.write(val),
                    0x2 => v.vol_r.write(val),
                    0x4 => v.pitch = val,
                    0x6 => v.start_addr = val,
                    0x8 => v.adsr1 = val,
                    0xA => v.adsr2 = val,
                    0xC => v.envx = val as i16,
                    0xE => {
                        v.repeat_addr = val;
                        v.is_repeat_fixed = true;
                    }
                    _ => {}
                }
            }
            0x180 => self.main_vol[0].write(val),
            0x182 => self.main_vol[1].write(val),
            0x184 => self.reverb_vol[0] = val as i16,
            0x186 => self.reverb_vol[1] = val as i16,
            0x188 => self.key_on(val as u32),
            0x18A => self.key_on((val as u32 & 0xFF) << 16),
            0x18C => self.key_off(val as u32),
            0x18E => self.key_off((val as u32 & 0xFF) << 16),
            0x190 => self.pmon = (self.pmon & 0xFF_0000) | (val as u32 & 0xFFFE),
            0x192 => self.pmon = (self.pmon & 0xFFFF) | (val as u32 & 0xFF) << 16,
            0x194 => self.non = (self.non & 0xFF_0000) | val as u32,
            0x196 => self.non = (self.non & 0xFFFF) | (val as u32 & 0xFF) << 16,
            0x198 => self.eon = (self.eon & 0xFF_0000) | val as u32,
            0x19A => self.eon = (self.eon & 0xFFFF) | (val as u32 & 0xFF) << 16,
            0x1A2 => {
                self.reverb_base = val as u32 * 8;
                self.reverb_cur = self.reverb_base;
            }
            0x1A4 => self.irq_addr = val,
            0x1A6 => {
                self.transfer_addr = val;
                self.transfer_cur = val as u32 * 8;
            }
            0x1A8 => {
                if self.fifo.len() < 32 {
                    self.fifo.push(val);
                }
                if (self.ctrl >> 4) & 3 == 1 {
                    self.flush_fifo();
                }
            }
            0x1AA => {
                self.ctrl = val;
                if val & CNT_IRQ_ENABLE == 0 {
                    self.irq_flag = false;
                }
                if (val >> 4) & 3 == 1 {
                    self.flush_fifo();
                }
            }
            0x1B0 => self.cd_vol[0] = val as i16,
            0x1B2 => self.cd_vol[1] = val as i16,
            0x1B4 => self.ext_vol[0] = val as i16,
            0x1B6 => self.ext_vol[1] = val as i16,
            0x1C0..=0x1FE => self.reverb[((offset - 0x1C0) >> 1) as usize] = val,
            _ => {}
        }
    }

    fn flush_fifo(&mut self) {
        let data = std::mem::take(&mut self.fifo);
        for v in data {
            self.write_transfer(v);
        }
    }

    fn write_transfer(&mut self, val: u16) {
        let addr = self.transfer_cur;
        self.check_irq(addr, 2);
        self.write_ram16(addr, val);
        self.transfer_cur = (addr + 2) & RAM_MASK;
    }

    /// DMA channel 4, RAM to SPU.
    pub fn dma_write(&mut self, word: u32) {
        self.write_transfer(word as u16);
        self.write_transfer((word >> 16) as u16);
    }

    /// DMA channel 4, SPU to RAM.
    pub fn dma_read(&mut self) -> u32 {
        let mut w = 0;
        for i in 0..2 {
            let addr = self.transfer_cur;
            self.check_irq(addr, 2);
            w |= (self.ram16(addr) as u32) << (16 * i);
            self.transfer_cur = (addr + 2) & RAM_MASK;
        }
        w
    }

    fn key_on(&mut self, bits: u32) {
        for i in 0..NUM_VOICES {
            if bits & (1 << i) == 0 {
                continue;
            }
            let addr = self.voices[i].start_addr as u32 * 8;
            let v = &mut self.voices[i];
            v.cur_addr = addr;
            v.counter = 0;
            v.samples = [0; 31];
            v.adpcm_old = 0;
            v.adpcm_older = 0;
            v.phase = AdsrPhase::Attack;
            v.envx = 0;
            v.env_counter = 0;
            v.is_repeat_fixed = false;
            self.endx &= !(1 << i);
            self.load_block(i);
        }
    }

    fn key_off(&mut self, bits: u32) {
        for (i, v) in self.voices.iter_mut().enumerate() {
            if bits & (1 << i) != 0 && v.phase != AdsrPhase::Off {
                v.phase = AdsrPhase::Release;
                v.env_counter = 0;
            }
        }
    }

    /// Read and decode the block at the voice's current address.
    fn load_block(&mut self, i: usize) {
        let addr = self.voices[i].cur_addr & RAM_MASK & !0xF;
        self.check_irq(addr, 16);
        let mut block = [0u8; 16];
        block.copy_from_slice(&self.ram[addr as usize..addr as usize + 16]);
        let v = &mut self.voices[i];
        if block[1] & 4 != 0 && !v.is_repeat_fixed {
            v.repeat_addr = (addr / 8) as u16;
        }
        v.decode_block(&block);
    }

    /// The current block finished playing: follow its loop flags.
    fn next_block(&mut self, i: usize) {
        let v = &mut self.voices[i];
        let flags = v.block_flags;
        if flags & 1 != 0 {
            self.endx |= 1 << i;
            v.cur_addr = v.repeat_addr as u32 * 8;
            if flags & 2 == 0 {
                v.phase = AdsrPhase::Off;
                v.envx = 0;
            }
        } else {
            v.cur_addr = (v.cur_addr + 16) & RAM_MASK;
        }
        self.load_block(i);
    }

    fn tick_noise(&mut self) {
        let shift = (self.ctrl >> 10) & 0xF;
        let step = 4 + ((self.ctrl >> 8) & 3) as i32;
        self.noise_timer -= step;
        let l = self.noise_level;
        let parity = ((l >> 15) ^ (l >> 12) ^ (l >> 11) ^ (l >> 10) ^ 1) & 1;
        if self.noise_timer < 0 {
            self.noise_level = l.wrapping_mul(2) | parity;
            self.noise_timer += 0x20000 >> shift;
            if self.noise_timer < 0 {
                self.noise_timer += 0x20000 >> shift;
            }
        }
    }

    // ------------------------------------------------------------------
    // Sample generation
    // ------------------------------------------------------------------

    /// Produce one 44.1 kHz output sample. `cd` is the CD audio input
    /// (CD-DA or XA-ADPCM after the CD-ROM volume matrix).
    pub fn tick(&mut self, cd: (i16, i16)) {
        let (l, r) = self.generate_sample(cd);
        if self.audio_buffer.len() >= MAX_BUFFERED * 2 {
            self.audio_buffer.drain(..2);
        }
        self.audio_buffer.push(l);
        self.audio_buffer.push(r);
    }

    fn generate_sample(&mut self, cd: (i16, i16)) -> (i16, i16) {
        let (mut sum_l, mut sum_r) = (0i32, 0i32);
        let (mut rev_l, mut rev_r) = (0i32, 0i32);
        let mut prev_out: i16 = 0;
        for i in 0..NUM_VOICES {
            let noise = self.non & (1 << i) != 0;
            let v = &mut self.voices[i];
            let sample = if noise {
                self.noise_level as i16 as i32
            } else {
                v.interpolate()
            };
            v.tick_adsr();
            v.out = ((sample * v.envx as i32) >> 15) as i16;
            v.vol_l.tick();
            v.vol_r.tick();
            let l = (v.out as i32 * v.vol_l.level as i32) >> 15;
            let r = (v.out as i32 * v.vol_r.level as i32) >> 15;
            sum_l += l;
            sum_r += r;
            if self.eon & (1 << i) != 0 {
                rev_l += l;
                rev_r += r;
            }

            // Pitch counter (always runs, even for silent voices)
            let mut step = v.pitch as u32;
            if i > 0 && self.pmon & (1 << i) != 0 {
                let factor = (prev_out as i32 + 0x8000) as u32;
                let s = (v.pitch as i16 as i32 as i64 * factor as i64) >> 15;
                step = (s as u32) & 0xFFFF;
            }
            step = step.min(0x4000);
            prev_out = v.out;
            v.counter += step;
            let mut blocks = 0;
            while v.counter >> 12 >= 28 {
                v.counter -= 28 << 12;
                blocks += 1;
            }
            for _ in 0..blocks {
                self.next_block(i);
            }
        }
        self.tick_noise();

        // Capture buffers: CD left/right, voice 1 and voice 3
        let pos = self.capture_pos * 2;
        let captures = [
            (0x000, cd.0),
            (0x400, cd.1),
            (0x800, self.voices[1].out),
            (0xC00, self.voices[3].out),
        ];
        for (base, val) in captures {
            self.check_irq(base + pos, 2);
            self.write_ram16(base + pos, val as u16);
        }
        self.capture_pos = (self.capture_pos + 1) & 0x1FF;

        let enabled = self.ctrl & CNT_ENABLE != 0;
        if !enabled || self.ctrl & CNT_UNMUTE == 0 {
            sum_l = 0;
            sum_r = 0;
        }
        if !enabled {
            rev_l = 0;
            rev_r = 0;
        }

        // CD audio input
        if self.ctrl & CNT_CD_ENABLE != 0 {
            let cl = (cd.0 as i32 * self.cd_vol[0] as i32) >> 15;
            let cr = (cd.1 as i32 * self.cd_vol[1] as i32) >> 15;
            sum_l += cl;
            sum_r += cr;
            if self.ctrl & CNT_CD_REVERB != 0 {
                rev_l += cl;
                rev_r += cr;
            }
        }
        // TODO: External audio input (PIO, BVOL) has no source.

        let (out_l, out_r) = self.reverb_tick(clamp16(rev_l), clamp16(rev_r));
        sum_l += out_l as i32;
        sum_r += out_r as i32;

        self.main_vol[0].tick();
        self.main_vol[1].tick();
        let l = (clamp16(sum_l) as i32 * self.main_vol[0].level as i32) >> 15;
        let r = (clamp16(sum_r) as i32 * self.main_vol[1].level as i32) >> 15;
        (clamp16(l), clamp16(r))
    }

    // ------------------------------------------------------------------
    // Reverb
    // ------------------------------------------------------------------

    fn rv_addr(&self, offset: i64) -> u32 {
        let base = self.reverb_base as i64;
        let size = 0x80000 - base;
        if size <= 0 {
            return 0x7FFFE;
        }
        let rel = (self.reverb_cur as i64 - base + offset).rem_euclid(size);
        ((base + rel) as u32) & 0x7FFFE
    }

    fn rv_read(&mut self, offset: i64) -> i32 {
        let a = self.rv_addr(offset);
        self.check_irq(a, 2);
        self.ram16(a) as i16 as i32
    }

    fn rv_write(&mut self, offset: i64, val: i32) {
        if self.ctrl & CNT_REVERB_ENABLE == 0 {
            return;
        }
        let a = self.rv_addr(offset);
        self.check_irq(a, 2);
        self.write_ram16(a, clamp16(val) as u16);
    }

    fn reg_addr(&self, r: usize) -> i64 {
        self.reverb[r] as i64 * 8
    }

    fn vol(&self, r: usize) -> i32 {
        self.reverb[r] as i16 as i32
    }

    /// Resample the reverb input down to 22.05 kHz, run the reverb on every
    /// other sample and resample its output back up.
    fn reverb_tick(&mut self, in_l: i16, in_r: i16) -> (i16, i16) {
        let pos = self.reverb_pos;
        self.reverb_in[0][pos] = in_l;
        self.reverb_in[1][pos] = in_r;

        let fir = |buf: &[i16; 64]| -> i32 {
            REVERB_FIR
                .iter()
                .enumerate()
                .map(|(k, &c)| buf[(pos + 64 - k) & 63] as i32 * c)
                .sum::<i32>()
                >> 15
        };

        let (mut new_l, mut new_r) = (0, 0);
        if self.reverb_odd {
            let lin = (clamp16(fir(&self.reverb_in[0])) as i32 * self.vol(rv::VLIN)) >> 15;
            let rin = (clamp16(fir(&self.reverb_in[1])) as i32 * self.vol(rv::VRIN)) >> 15;
            let (l, r) = self.reverb_compute(lin, rin);
            new_l = l;
            new_r = r;
        }
        self.reverb_odd = !self.reverb_odd;
        self.reverb_out[0][pos] = new_l;
        self.reverb_out[1][pos] = new_r;
        // Zero-stuffed upsampling: the FIR gain is doubled.
        let out_l = clamp16(fir(&self.reverb_out[0]) * 2);
        let out_r = clamp16(fir(&self.reverb_out[1]) * 2);
        self.reverb_pos = (pos + 1) & 63;
        let l = (out_l as i32 * self.reverb_vol[0] as i32) >> 15;
        let r = (out_r as i32 * self.reverb_vol[1] as i32) >> 15;
        (clamp16(l), clamp16(r))
    }

    /// One 22.05 kHz reverb step (psx-spx "Reverb Formula").
    fn reverb_compute(&mut self, lin: i32, rin: i32) -> (i16, i16) {
        let m = |s: &Self, r| s.reg_addr(r);
        let viir = self.vol(rv::VIIR);
        let vwall = self.vol(rv::VWALL);
        let mul = |a: i32, b: i32| (a * b) >> 15;

        if self.ctrl & CNT_REVERB_ENABLE != 0 {
            // Same side reflection
            for (msame, dsame, input) in
                [(rv::MLSAME, rv::DLSAME, lin), (rv::MRSAME, rv::DRSAME, rin)]
            {
                let d = self.rv_read(m(self, dsame));
                let prev = self.rv_read(m(self, msame) - 2);
                let v = mul(clamp16(input + mul(d, vwall) - prev) as i32, viir) + prev;
                self.rv_write(m(self, msame), v);
            }
            // Different side reflection
            for (mdiff, ddiff, input) in
                [(rv::MLDIFF, rv::DRDIFF, lin), (rv::MRDIFF, rv::DLDIFF, rin)]
            {
                let d = self.rv_read(m(self, ddiff));
                let prev = self.rv_read(m(self, mdiff) - 2);
                let v = mul(clamp16(input + mul(d, vwall) - prev) as i32, viir) + prev;
                self.rv_write(m(self, mdiff), v);
            }
        }

        let mut outs = [0i32; 2];
        let combs = [
            [rv::MLCOMB1, rv::MLCOMB2, rv::MLCOMB3, rv::MLCOMB4],
            [rv::MRCOMB1, rv::MRCOMB2, rv::MRCOMB3, rv::MRCOMB4],
        ];
        let vcomb = [rv::VCOMB1, rv::VCOMB2, rv::VCOMB3, rv::VCOMB4];
        let apf = [[rv::MLAPF1, rv::MLAPF2], [rv::MRAPF1, rv::MRAPF2]];
        for ch in 0..2 {
            let mut out = 0;
            for k in 0..4 {
                let s = self.rv_read(m(self, combs[ch][k]));
                out += mul(self.vol(vcomb[k]), s);
            }
            let mut out = clamp16(out) as i32;
            for (stage, (vapf, dapf)) in [(rv::VAPF1, rv::DAPF1), (rv::VAPF2, rv::DAPF2)]
                .into_iter()
                .enumerate()
            {
                let maddr = m(self, apf[ch][stage]);
                let delayed = self.rv_read(maddr - m(self, dapf));
                let x = clamp16(out - mul(self.vol(vapf), delayed)) as i32;
                self.rv_write(maddr, x);
                out = clamp16(mul(x, self.vol(vapf)) + delayed) as i32;
            }
            outs[ch] = out;
        }

        self.reverb_cur += 2;
        if self.reverb_cur >= 0x80000 {
            self.reverb_cur = self.reverb_base;
        }
        (clamp16(outs[0]), clamp16(outs[1]))
    }

    // ------------------------------------------------------------------
    // Output buffer
    // ------------------------------------------------------------------

    /// Drain `count` stereo samples (interleaved). Missing samples are
    /// filled with silence.
    pub fn get_audio_samples(&mut self, count: usize) -> Vec<i16> {
        let needed = count * 2;
        let take = needed.min(self.audio_buffer.len());
        let mut out: Vec<i16> = self.audio_buffer.drain(..take).collect();
        out.resize(needed, 0);
        out
    }

    /// Buffered samples (interleaved).
    pub fn get_audio_buffer(&self) -> &[i16] {
        &self.audio_buffer
    }

    pub fn clear_audio_buffer(&mut self) {
        self.audio_buffer.clear();
    }
}

fn clamp16(v: i32) -> i16 {
    v.clamp(-0x8000, 0x7FFF) as i16
}

#[cfg(test)]
mod tests {
    use super::*;

    fn block(shift: u8, filter: u8, flags: u8, nibbles: &[u8; 28]) -> [u8; 16] {
        let mut b = [0u8; 16];
        b[0] = (filter << 4) | shift;
        b[1] = flags;
        for i in 0..14 {
            b[2 + i] = (nibbles[i * 2] & 0xF) | (nibbles[i * 2 + 1] << 4);
        }
        b
    }

    fn spu_with_block(addr: usize, b: [u8; 16]) -> Spu {
        let mut spu = Spu::new();
        spu.ram[addr..addr + 16].copy_from_slice(&b);
        spu.write_register(0x1AA, CNT_ENABLE | CNT_UNMUTE);
        spu.write_register(0x180, 0x3FFF);
        spu.write_register(0x182, 0x3FFF);
        spu
    }

    #[test]
    fn adpcm_decode() {
        let mut v = Voice::default();
        v.decode_block(&block(12, 0, 0, &[1; 28]));
        assert_eq!(v.samples[3], 1);
        v.decode_block(&block(0, 0, 0, &[0xF; 28]));
        assert_eq!(v.samples[3], -4096);
        // Filter 1 adds old * 60/64
        let mut v = Voice::default();
        v.decode_block(&block(4, 1, 0, &[1; 28]));
        assert_eq!(v.samples[3], 256);
        assert_eq!(v.samples[4], 256 + ((256 * 60 + 32) >> 6));
    }

    #[test]
    fn gauss_table_sums() {
        for i in 0..256 {
            let s = GAUSS[i] + GAUSS[0xFF - i] + GAUSS[0x100 + i] + GAUSS[0x1FF - i];
            assert!((0x7F7F..=0x7F81).contains(&s), "i={i} sum={s:X}");
        }
    }

    #[test]
    fn attack_reaches_max_then_decays_to_sustain() {
        let mut v = Voice {
            adsr1: 7, // fastest attack/decay, sustain 0x4000
            adsr2: 0,
            phase: AdsrPhase::Attack,
            ..Default::default()
        };
        let mut n = 0;
        while v.phase == AdsrPhase::Attack {
            v.tick_adsr();
            n += 1;
            assert!(n < 10000);
        }
        assert_eq!(v.envx, 0x7FFF);
        while v.phase == AdsrPhase::Decay {
            v.tick_adsr();
            n += 1;
            assert!(n < 100000);
        }
        assert!(v.envx <= 0x4000);
        v.phase = AdsrPhase::Release;
        v.adsr2 = 0; // fastest linear release
        while v.phase == AdsrPhase::Release {
            v.tick_adsr();
        }
        assert_eq!(v.envx, 0);
    }

    #[test]
    fn a_repeat_address_written_after_key_on_wins_over_loop_flags() {
        let mut spu = spu_with_block(0x1000, block(0, 0, 0, &[1; 28]));
        // The second block has the loop start, repeat and end flags.
        let end = block(0, 0, 7, &[1; 28]);
        spu.ram[0x1010..0x1020].copy_from_slice(&end);
        spu.write_register(0x06, 0x1000 / 8);
        spu.write_register(0x0E, 0x3000 / 8);
        spu.key_on(1);
        spu.next_block(0);
        assert_eq!(spu.voices[0].repeat_addr, 0x1010 / 8);
        spu.key_on(1);
        spu.write_register(0x0E, 0x3000 / 8);
        spu.next_block(0);
        assert_eq!(spu.voices[0].repeat_addr, 0x3000 / 8);
        spu.next_block(0);
        assert_eq!(spu.voices[0].cur_addr, 0x3000);
    }

    #[test]
    fn exponential_release_reaches_silence() {
        let release = EnvParams {
            shift: 11,
            exponential: true,
            decreasing: true,
            ..Default::default()
        };
        let mut level = 0x7FFF;
        let mut counter = 0;
        for _ in 0..40_000 {
            level = envelope_tick(level, release, &mut counter);
        }
        assert_eq!(level, 0);
    }

    #[test]
    fn rate_7f_never_steps() {
        let p = EnvParams {
            shift: 0x1F,
            step: 3,
            ..Default::default()
        };
        let mut c = 0;
        let mut level = 0x1234;
        for _ in 0..100_000 {
            level = envelope_tick(level, p, &mut c);
        }
        assert_eq!(level, 0x1234);
    }

    #[test]
    fn voice_plays_and_sets_endx() {
        // One-shot block (end without repeat) at 0x1000 with a loud DC value
        let mut spu = spu_with_block(0x1000, block(0, 0, 1, &[0x7; 28]));
        spu.write_register(0x000, 0x3FFF); // vol L
        spu.write_register(0x002, 0x3FFF); // vol R
        spu.write_register(0x004, 0x1000); // 44.1 kHz
        spu.write_register(0x006, 0x1000 / 8);
        spu.write_register(0x008, 0x000F); // fast attack, sustain max
        spu.write_register(0x00A, 0x0000);
        spu.write_register(0x188, 1);
        let mut peak = 0i16;
        for _ in 0..20 {
            spu.tick((0, 0));
            peak = peak.max(spu.audio_buffer[spu.audio_buffer.len() - 2]);
        }
        assert!(peak > 0, "voice produced sound");
        // After 28 samples the end flag mutes the voice and sets ENDX
        for _ in 0..20 {
            spu.tick((0, 0));
        }
        assert_eq!(spu.read_register(0x19C) & 1, 1);
        assert_eq!(spu.voices[0].phase, AdsrPhase::Off);
        // Key on clears ENDX
        spu.write_register(0x188, 1);
        assert_eq!(spu.read_register(0x19C) & 1, 0);
    }

    #[test]
    fn loop_start_and_repeat() {
        let mut spu = Spu::new();
        // Block 0: loop start; block 1: loop end + repeat
        spu.ram[0x2000..0x2010].copy_from_slice(&block(0, 0, 4, &[1; 28]));
        spu.ram[0x2010..0x2020].copy_from_slice(&block(0, 0, 3, &[2; 28]));
        spu.write_register(0x004, 0x4000); // 4 samples per tick
        spu.write_register(0x006, 0x2000 / 8);
        spu.write_register(0x188, 1);
        assert_eq!(spu.voices[0].repeat_addr, 0x2000 / 8);
        for _ in 0..30 {
            spu.tick((0, 0));
        }
        assert_eq!(spu.endx & 1, 1);
        assert_ne!(spu.voices[0].phase, AdsrPhase::Off);
        assert!(spu.voices[0].cur_addr == 0x2000 || spu.voices[0].cur_addr == 0x2010);
    }

    #[test]
    fn transfers_fifo_dma_and_irq() {
        let mut spu = Spu::new();
        spu.write_register(0x1A6, 0x100); // address 0x800
        spu.write_register(0x1A8, 0x1234);
        spu.write_register(0x1A8, 0x5678);
        spu.write_register(0x1AA, 0x0010); // manual write
        assert_eq!(&spu.ram[0x800..0x804], &[0x34, 0x12, 0x78, 0x56]);
        spu.write_register(0x1AA, 0x0000);
        spu.write_register(0x1A4, 0x2000 / 8);
        spu.write_register(0x1AA, CNT_IRQ_ENABLE | 0x20); // DMA write + IRQ
        spu.write_register(0x1A6, 0x2000 / 8 - 1);
        spu.dma_write(0xAAAA_BBBB);
        spu.dma_write(0xCCCC_DDDD);
        assert!(!spu.take_irq());
        spu.dma_write(0xEEEE_FFFF); // reaches the IRQ address 0x2000
        assert!(spu.take_irq());
        assert_ne!(spu.spustat() & 0x40, 0);
        spu.write_register(0x1A6, 0x2000 / 8 - 1);
        assert_eq!(spu.dma_read(), 0xAAAA_BBBB);
        // Disabling IRQ acknowledges
        spu.write_register(0x1AA, 0);
        assert_eq!(spu.spustat() & 0x40, 0);
    }

    #[test]
    fn cd_audio_mixed_and_captured() {
        let mut spu = Spu::new();
        spu.write_register(0x1AA, CNT_ENABLE | CNT_UNMUTE | CNT_CD_ENABLE);
        spu.write_register(0x180, 0x3FFF);
        spu.write_register(0x182, 0x3FFF);
        spu.write_register(0x1B0, 0x7FFF);
        spu.write_register(0x1B2, 0x7FFF);
        spu.tick((1000, -1000));
        let n = spu.audio_buffer.len();
        assert!((990..=1000).contains(&spu.audio_buffer[n - 2]));
        assert!((-1000..=-990).contains(&spu.audio_buffer[n - 1]));
        assert_eq!(spu.ram16(0x000) as i16, 1000);
        assert_eq!(spu.ram16(0x400) as i16, -1000);
    }

    #[test]
    fn noise_changes_level() {
        let mut spu = Spu::new();
        spu.write_register(0x1AA, CNT_ENABLE | (0xF << 10) | (3 << 8));
        let start = spu.noise_level;
        for _ in 0..10 {
            spu.tick_noise();
        }
        assert_ne!(spu.noise_level, start);
    }

    #[test]
    fn reverb_produces_echo() {
        let mut spu = Spu::new();
        spu.write_register(
            0x1AA,
            CNT_ENABLE | CNT_UNMUTE | CNT_CD_ENABLE | CNT_CD_REVERB | CNT_REVERB_ENABLE,
        );
        spu.write_register(0x180, 0x3FFF);
        spu.write_register(0x182, 0x3FFF);
        spu.write_register(0x1B0, 0x7FFF);
        spu.write_register(0x1B2, 0x7FFF);
        spu.write_register(0x184, 0x7FFF);
        spu.write_register(0x186, 0x7FFF);
        spu.write_register(0x1A2, (0x70000u32 / 8) as u16);
        // Simple preset: same-side reflection feeding comb 1
        spu.write_register(0x1C4, 0x7000); // vIIR
        spu.write_register(0x1C6, 0x7000); // vCOMB1
        spu.write_register(0x1D4, 0x100); // mLSAME
        spu.write_register(0x1D6, 0x200); // mRSAME
        spu.write_register(0x1D8, 0x100); // mLCOMB1
        spu.write_register(0x1DA, 0x200); // mRCOMB1
        spu.write_register(0x1FC, 0x7000); // vLIN
        spu.write_register(0x1FE, 0x7000); // vRIN
        for _ in 0..200 {
            spu.tick((8000, 8000));
        }
        spu.clear_audio_buffer();
        // Input stops: the reverb tail keeps sounding for a while.
        for _ in 0..4000 {
            spu.tick((0, 0));
        }
        let tail = spu
            .audio_buffer
            .iter()
            .map(|s| s.unsigned_abs())
            .max()
            .unwrap();
        assert!(tail > 100, "reverb tail {tail}");
    }
}

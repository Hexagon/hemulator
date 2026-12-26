//! AI (Audio Interface).
//!
//! The AI streams 16-bit stereo PCM from RDRAM to the DAC. Software queues
//! up to two DMA buffers (a 2-entry FIFO): writing AI_LENGTH pushes the
//! buffer at AI_DRAM_ADDR. The DAC consumes one 32-bit stereo frame every
//! `(AI_DACRATE + 1)` video clocks; when the current buffer runs out the
//! next one starts and the AI interrupt fires (it also fires when a buffer
//! is pushed into an empty FIFO).
//!
//! Registers (0x0450_0000):
//! - 0x00 AI_DRAM_ADDR (W): address for the next buffer (8-byte aligned)
//! - 0x04 AI_LENGTH (R/W): write pushes a buffer; read = bytes left in the
//!   current one (all addresses other than AI_STATUS mirror this on read)
//! - 0x08 AI_CONTROL (W): bit 0 = DMA enable
//! - 0x0C AI_STATUS (R/W): bit 31/0 FIFO full, bit 30 busy, bit 25 enable,
//!   bits 24/20 always set; write acknowledges the interrupt
//! - 0x10 AI_DACRATE (W), 0x14 AI_BITRATE (W)
//!
//! Behaviour follows ares (`ares/n64/ai`), including the DMA address carry
//! quirk (bit 13 carry is applied on the next sample).
//!
//! The emulated DAC is resampled to the frontend rate ([`OUTPUT_RATE`])
//! with a sample-and-hold.

use crate::memory::Rdram;
use emu_core::apu::TimingMode;
use serde::{Deserialize, Serialize};

/// Video clock (Hz) that AI_DACRATE divides, on NTSC and PAL consoles.
const VIDEO_CLOCK: u64 = 48_681_812;
pub const VIDEO_CLOCK_PAL: u64 = 49_656_530;
/// CPU clock (Hz): `tick` is called with CPU cycles.
const CPU_CLOCK: u64 = 93_750_000;
/// Output sample rate delivered to the frontend.
pub const OUTPUT_RATE: u64 = 44_100;
/// Upper bound for buffered output frames (~0.75 s) so a paused frontend
/// can't grow the buffer without limit.
const MAX_BUFFERED_FRAMES: usize = 32_768;

#[derive(Clone, Serialize, Deserialize)]
pub struct AudioInterface {
    dma_enable: bool,
    dma_address: [u32; 2],
    dma_length: [u32; 2],
    dma_count: u8,
    dma_address_carry: bool,
    dac_rate: u32,
    bit_rate: u32,
    /// CPU cycles per DAC sample.
    dac_period: u64,
    /// CPU cycles accumulated towards the next DAC sample.
    dac_phase: u64,
    /// Output clock accumulator in units of CPU_CLOCK / OUTPUT_RATE.
    out_phase: u64,
    left: i16,
    right: i16,
    /// Interleaved stereo output at OUTPUT_RATE.
    output: std::collections::VecDeque<i16>,
    irq: bool,
    /// Television standard of the console, which decides the video clock.
    #[serde(default)]
    timing: TimingMode,
}

impl AudioInterface {
    pub fn new() -> Self {
        let mut ai = Self {
            dma_enable: false,
            dma_address: [0; 2],
            dma_length: [0; 2],
            dma_count: 0,
            dma_address_carry: false,
            dac_rate: 0,
            bit_rate: 0,
            dac_period: 0,
            dac_phase: 0,
            out_phase: 0,
            left: 0,
            right: 0,
            output: std::collections::VecDeque::with_capacity(8192),
            irq: false,
            timing: TimingMode::Ntsc,
        };
        ai.set_frequency(44_100);
        ai
    }

    /// Set the television standard of the console.
    pub fn set_timing(&mut self, timing: TimingMode) {
        self.timing = timing;
    }

    fn set_frequency(&mut self, freq: u64) {
        self.dac_period = (CPU_CLOCK / freq.max(1)).max(1);
    }

    /// DAC sample rate in Hz.
    #[allow(dead_code)] // inspection/tests
    pub fn get_sample_rate(&self) -> u32 {
        (CPU_CLOCK / self.dac_period) as u32
    }

    pub fn read_register(&self, offset: u32) -> u32 {
        if (offset >> 2) & 7 == 3 {
            ((self.dma_count > 1) as u32)
                | (1 << 20)
                | (1 << 24)
                | ((self.dma_enable as u32) << 25)
                | (((self.dma_count > 0) as u32) << 30)
                | (((self.dma_count > 1) as u32) << 31)
        } else {
            self.dma_length[0] & 0x3_FFFF
        }
    }

    pub fn write_register(&mut self, offset: u32, value: u32) {
        match (offset >> 2) & 7 {
            0 => {
                if self.dma_count < 2 {
                    self.dma_address[self.dma_count as usize] = value & 0xFF_FFF8;
                }
            }
            1 => {
                if self.dma_count < 2 {
                    if self.dma_count == 0 {
                        self.irq = true;
                    }
                    self.dma_length[self.dma_count as usize] = value & 0x3_FFF8;
                    self.dma_count += 1;
                }
            }
            2 => self.dma_enable = value & 1 != 0,
            3 => self.irq = false,
            4 => {
                self.dac_rate = value & 0x3FFF;
                let clock = match self.timing {
                    TimingMode::Pal => VIDEO_CLOCK_PAL,
                    _ => VIDEO_CLOCK,
                };
                self.set_frequency(clock / (self.dac_rate as u64 + 1));
            }
            5 => self.bit_rate = value & 0xF,
            _ => {}
        }
    }

    /// Interrupt requested by a register write (buffer pushed into an
    /// empty FIFO).
    pub fn take_irq(&mut self) -> bool {
        std::mem::take(&mut self.irq)
    }

    /// Advance by `cycles` CPU cycles. Returns true when the AI interrupt
    /// should be raised.
    pub fn tick(&mut self, cycles: u32, rdram: &Rdram) -> bool {
        let mut raise = self.take_irq();
        let mut left = u64::from(cycles);
        loop {
            // The DAC takes a sample or the output does, whichever is first.
            let to_dac = self.dac_period.saturating_sub(self.dac_phase);
            let to_output = (CPU_CLOCK - self.out_phase).div_ceil(OUTPUT_RATE);
            let step = to_dac.min(to_output).min(left);
            left -= step;
            self.dac_phase += step;
            self.out_phase += step * OUTPUT_RATE;
            let (dac, output) = (step == to_dac, step == to_output);
            if dac {
                self.dac_phase -= self.dac_period;
                raise |= self.sample(rdram);
            }
            if output {
                self.out_phase -= CPU_CLOCK;
                if self.output.len() < MAX_BUFFERED_FRAMES * 2 {
                    self.output.push_back(self.left);
                    self.output.push_back(self.right);
                }
            }
            if !dac && !output {
                return raise;
            }
        }
    }

    /// CPU cycles until [`Self::tick`] raises the interrupt, if it will.
    pub fn cycles_until_interrupt(&self) -> Option<u32> {
        // It does when the first buffer is used up and the second one starts.
        if self.dma_count < 2 || !self.dma_enable && self.dma_length[0] != 0 {
            return None;
        }
        let samples = u64::from(self.dma_length[0] / 4).max(1);
        let cycles = (samples * self.dac_period).saturating_sub(self.dac_phase);
        Some(u32::try_from(cycles).unwrap_or(u32::MAX))
    }

    /// One DAC sample (ares `AI::sample`). Returns true on buffer switch.
    fn sample(&mut self, rdram: &Rdram) -> bool {
        let mut raise = false;
        if self.dma_count > 0 && self.dma_length[0] > 0 && self.dma_enable {
            if self.dma_address_carry {
                let hi = ((self.dma_address[0] >> 13) + 1) & 0x7FF;
                self.dma_address[0] = (self.dma_address[0] & 0x1FFF) | (hi << 13);
            }
            let a = (self.dma_address[0] as usize) & (rdram.len() - 1) & !3;
            let lr = rdram.read_u32(a);
            self.left = (lr >> 16) as i16;
            self.right = lr as i16;
            let lo = ((self.dma_address[0] & 0x1FFF) + 4) & 0x1FFF;
            self.dma_address[0] = (self.dma_address[0] & !0x1FFF) | lo;
            self.dma_address_carry = lo == 0;
            self.dma_length[0] -= 4;
        }
        if self.dma_count > 0 && self.dma_length[0] == 0 {
            self.dma_count -= 1;
            if self.dma_count > 0 {
                self.dma_address[0] = self.dma_address[1];
                self.dma_length[0] = self.dma_length[1];
                raise = true;
            }
        }
        raise
    }

    /// Take up to `frames` stereo frames (interleaved L/R) at
    /// [`OUTPUT_RATE`]. Always returns `frames * 2` samples; an underrun is
    /// padded with the last DAC value.
    pub fn get_audio_samples(&mut self, frames: usize) -> Vec<i16> {
        let mut out = Vec::with_capacity(frames * 2);
        let n = (frames * 2).min(self.output.len()) & !1;
        out.extend(self.output.drain(..n));
        while out.len() < frames * 2 {
            out.push(self.left);
            out.push(self.right);
        }
        out
    }

    /// Buffered output frames.
    #[allow(dead_code)]
    pub fn buffered_frames(&self) -> usize {
        self.output.len() / 2
    }
}

impl Default for AudioInterface {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn ram_with_frames(frames: &[(i16, i16)], at: usize) -> Rdram {
        let mut ram = Rdram::alone(1 << 20);
        for (i, &(l, r)) in frames.iter().enumerate() {
            ram.write_u16(at + i * 4, l as u16);
            ram.write_u16(at + i * 4 + 2, r as u16);
        }
        ram
    }

    #[test]
    fn fifo_status_and_interrupts() {
        let ram = ram_with_frames(&[(1, 2); 8], 0x1000);
        let mut ai = AudioInterface::new();
        ai.write_register(0x08, 1);
        assert_eq!(ai.read_register(0x0C) & 0xC000_0001, 0);
        ai.write_register(0x00, 0x1000);
        ai.write_register(0x04, 16);
        assert!(ai.tick(0, &ram), "push into empty FIFO raises AI");
        assert_eq!(ai.read_register(0x0C) >> 30, 0b01, "busy, not full");
        ai.write_register(0x00, 0x1010);
        ai.write_register(0x04, 16);
        assert!(!ai.tick(0, &ram));
        assert_eq!(ai.read_register(0x0C) >> 30, 0b11, "full");
        assert_eq!(ai.read_register(0x04), 16);
        // A third push while full is ignored.
        ai.write_register(0x04, 8);
        assert_eq!(ai.read_register(0x0C) >> 30, 0b11);

        // 4 samples drain the first buffer and start the second.
        let p = ai.dac_period as u32;
        let mut raised = false;
        for _ in 0..4 {
            raised |= ai.tick(p, &ram);
        }
        assert!(raised, "buffer switch raises AI");
        assert_eq!(ai.read_register(0x0C) >> 30, 0b01);
        assert_eq!(ai.read_register(0x04), 16);
        for _ in 0..4 {
            assert!(!ai.tick(p, &ram), "last buffer ending raises nothing");
        }
        assert_eq!(ai.read_register(0x0C) >> 30, 0);
    }

    #[test]
    fn dacrate_sets_frequency() {
        let mut ai = AudioInterface::new();
        // libultra: dacrate = VI clock / freq - 1 (32 kHz)
        ai.write_register(0x10, (VIDEO_CLOCK / 32_000 - 1) as u32);
        let f = ai.get_sample_rate();
        assert!((31_900..=32_100).contains(&f), "{}", f);

        // The same with the clock of a European console
        ai.set_timing(TimingMode::Pal);
        ai.write_register(0x10, (VIDEO_CLOCK_PAL / 32_000 - 1) as u32);
        let f = ai.get_sample_rate();
        assert!((31_950..=32_050).contains(&f), "{}", f);
    }

    #[test]
    fn output_is_resampled_stereo() {
        let frames: Vec<(i16, i16)> = (0..64).map(|i| (i * 10, -i * 10)).collect();
        let ram = ram_with_frames(&frames, 0x2000);
        let mut ai = AudioInterface::new();
        ai.write_register(0x10, (VIDEO_CLOCK / 22_050 - 1) as u32);
        ai.write_register(0x08, 1);
        ai.write_register(0x00, 0x2000);
        ai.write_register(0x04, 64 * 4);
        // 3.2 ms in small steps: plays all 64 frames (~2.9 ms at 22 kHz).
        for _ in 0..3000 {
            ai.tick(100, &ram);
        }
        let n = ai.buffered_frames();
        assert_eq!(
            n,
            (300_000 * OUTPUT_RATE / CPU_CLOCK) as usize,
            "44.1 kHz output"
        );
        let out = ai.get_audio_samples(n);
        assert_eq!(out.len(), n * 2);
        assert!(out.chunks(2).all(|c| c[0] == -c[1]), "channels stay paired");
        assert!(out.windows(2).step_by(2).all(|w| w[0] >= 0));
        assert_eq!(out[out.len() - 2], 630, "holds the last sample");
        // Underrun pads with the held value.
        assert_eq!(ai.get_audio_samples(2), vec![630, -630, 630, -630]);
    }
}

//! SCU: interrupts, DMA channels, timers and the DSP

use crate::scu_dsp::ScuDsp;
use serde::{Deserialize, Serialize};

/// Numbers of the interrupts, which are bits of the status and mask registers
pub mod source {
    pub const VBLANK_IN: u32 = 0;
    pub const VBLANK_OUT: u32 = 1;
    pub const HBLANK_IN: u32 = 2;
    pub const TIMER_0: u32 = 3;
    pub const TIMER_1: u32 = 4;
    pub const DSP_END: u32 = 5;
    pub const SOUND: u32 = 6;
    pub const SMPC: u32 = 7;
    /// DMA channel 0; the other channels have lower numbers
    pub const DMA_0: u32 = 11;
    pub const DRAW_END: u32 = 13;
    pub const CD: u32 = 16;
}

/// Levels of the internal and external interrupts
const LEVELS: [u8; 32] = [
    15, 14, 13, 12, 11, 10, 9, 8, 8, 6, 6, 5, 3, 2, 0, 0, //
    7, 7, 7, 7, 4, 4, 4, 4, 1, 1, 1, 1, 1, 1, 1, 1,
];

/// Events that can start a DMA channel. Number 7 is the program itself.
#[derive(Clone, Copy, PartialEq, Eq)]
pub enum Trigger {
    VBlankIn = 0,
    VBlankOut = 1,
    HBlankIn = 2,
    Timer0 = 3,
    Timer1 = 4,
    Sound = 5,
    DrawEnd = 6,
}

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct DmaChannel {
    pub source: u32,
    pub destination: u32,
    pub count: u32,
    pub step: u32,
    enabled: bool,
    pub mode: u32,
    /// Clock cycles until the end is reported
    busy: u32,
}

#[derive(Clone, Serialize, Deserialize)]
pub struct Scu {
    pub dma: [DmaChannel; 3],
    pub dsp: ScuDsp,
    status: u32,
    mask: u32,
    timer0_compare: u32,
    timer1_set: u32,
    timer1_mode: u32,
    timer0: u32,
    /// Clock cycles until timer 1 fires
    timer1: u32,
    /// Bus settings that are only stored
    bus_settings: [u32; 4],
    ram_select: u32,
}

impl Scu {
    pub fn new() -> Self {
        Self {
            dma: Default::default(),
            dsp: ScuDsp::new(),
            status: 0,
            mask: 0xBFFF,
            timer0_compare: 0,
            timer1_set: 0,
            timer1_mode: 0,
            timer0: 0,
            timer1: 0,
            bus_settings: [0; 4],
            ram_select: 0,
        }
    }

    // --- Interrupts ---

    pub fn request(&mut self, source: u32) {
        self.status |= 1 << source;
    }

    fn highest(&self) -> Option<u32> {
        let mut active = self.status & !(self.mask & 0x3FFF);
        if self.mask & 0x8000 != 0 {
            active &= 0xFFFF;
        }
        // The lower number wins for the same level
        (0..32)
            .filter(|&i| active >> i & 1 != 0)
            .max_by_key(|&i| (LEVELS[i as usize], 32 - i))
    }

    /// Level for the master CPU
    #[inline]
    pub fn level(&self) -> u8 {
        if self.status == 0 {
            return 0;
        }
        self.highest().map_or(0, |source| LEVELS[source as usize])
    }

    /// The master accepts the interrupt. Returns its vector.
    pub fn acknowledge(&mut self) -> Option<u8> {
        let source = self.highest()?;
        self.status &= !(1 << source);
        Some(0x40 + source as u8)
    }

    // --- Timers ---

    /// The horizontal blank of a line begins. Returns true when timer 0 fires.
    pub fn start_hblank(&mut self) -> bool {
        self.timer0 += 1;
        let enabled = self.timer1_mode & 1 != 0;
        let hit = self.timer0 == self.timer0_compare;
        if enabled && (self.timer1_mode & 0x100 == 0 || hit) {
            // Timer 1 counts at a quarter of the clock
            self.timer1 = self.timer1_set * 4 + 1;
        }
        let fires = enabled && hit;
        if fires {
            self.request(source::TIMER_0);
        }
        fires
    }

    /// The picture begins, where timer 0 starts from 0.
    pub fn start_picture(&mut self) {
        self.timer0 = 0;
    }

    /// Let time pass. Returns true when timer 1 fires.
    pub fn advance(&mut self, cycles: u32) -> bool {
        for (i, channel) in self.dma.iter_mut().enumerate() {
            if channel.busy != 0 {
                channel.busy = channel.busy.saturating_sub(cycles);
                if channel.busy == 0 {
                    self.status |= 1 << (source::DMA_0 - i as u32);
                }
            }
        }
        if self.timer1 == 0 {
            return false;
        }
        self.timer1 = self.timer1.saturating_sub(cycles);
        if self.timer1 == 0 {
            self.request(source::TIMER_1);
            return true;
        }
        false
    }

    // --- DMA ---

    /// Channels that an event starts, as bits
    pub fn triggered(&self, trigger: Trigger) -> u32 {
        (0..3)
            .filter(|&i| {
                let channel = &self.dma[i];
                channel.enabled && channel.mode & 7 == trigger as u32
            })
            .fold(0, |bits, i| bits | 1 << i)
    }

    /// A channel has moved its data: report the end after this time.
    pub fn finish_dma(&mut self, channel: usize, cycles: u32) {
        self.dma[channel].busy = cycles.max(1);
    }

    // --- Registers ---

    pub fn read_register(&mut self, offset: u32) -> u32 {
        let offset = offset & 0xFC;
        match offset {
            0x00..0x60 => {
                let channel = &self.dma[offset as usize >> 5];
                match offset & 0x1C {
                    0x00 => channel.source,
                    0x04 => channel.destination,
                    0x08 => channel.count,
                    _ => 0,
                }
            }
            0x7C => {
                // Channels at work
                let busy = |i: usize, bit: u32| ((self.dma[i].busy != 0) as u32) << bit;
                busy(0, 4) | busy(1, 8) | busy(2, 12)
            }
            0x80 => self.dsp.read_control(),
            0x8C => self.dsp.read_data(),
            0xA0 => self.mask,
            0xA4 => self.status,
            0xB0..=0xBC => self.bus_settings[(offset as usize - 0xB0) / 4],
            0xC4 => self.ram_select,
            0xC8 => 4,
            _ => 0,
        }
    }

    /// Write a register. Returns the number of a DMA channel that is started.
    pub fn write_register(&mut self, offset: u32, val: u32) -> Option<usize> {
        let offset = offset & 0xFC;
        match offset {
            0x00..0x60 => {
                let index = offset as usize >> 5;
                let channel = &mut self.dma[index];
                match offset & 0x1C {
                    0x00 => channel.source = val & 0x7FF_FFFF,
                    0x04 => channel.destination = val & 0x7FF_FFFF,
                    0x08 => {
                        // Channel 0 has a longer counter
                        channel.count = val & if index == 0 { 0xF_FFFF } else { 0xFFF };
                    }
                    0x0C => channel.step = val & 0x107,
                    0x10 => {
                        channel.enabled = val & 0x100 != 0;
                        if val & 0x101 == 0x101 && channel.mode & 7 == 7 {
                            return Some(index);
                        }
                    }
                    0x14 => channel.mode = val & 0x101_0107,
                    _ => {}
                }
            }
            0x60 if val & 1 != 0 => self.dma.iter_mut().for_each(|channel| channel.busy = 0),
            0x80 => self.dsp.write_control(val),
            0x84 => self.dsp.write_program(val),
            0x88 => self.dsp.write_address(val),
            0x8C => self.dsp.write_data(val),
            0x90 => self.timer0_compare = val & 0x3FF,
            0x94 => self.timer1_set = val & 0x1FF,
            0x98 => self.timer1_mode = val & 0x101,
            0xA0 => self.mask = val & 0xBFFF,
            // Zeros clear
            0xA4 => self.status &= val,
            0xB0..=0xBC => self.bus_settings[(offset as usize - 0xB0) / 4] = val,
            0xC4 => self.ram_select = val & 1,
            _ => {}
        }
        None
    }

    /// Text about the state, for the debugger
    pub fn describe(&self) -> String {
        format!(
            "status {:08X}, mask {:04X}, DSP {}",
            self.status,
            self.mask,
            if self.dsp.running { "running" } else { "off" }
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn interrupt_priority_and_mask() {
        let mut scu = Scu::new();
        scu.request(source::VBLANK_IN);
        scu.request(source::SMPC);
        assert_eq!(scu.level(), 0);
        scu.write_register(0xA0, 0);
        assert_eq!(scu.level(), 15);
        assert_eq!(scu.acknowledge(), Some(0x40));
        assert_eq!(scu.level(), 8);
        assert_eq!(scu.acknowledge(), Some(0x47));
        assert_eq!(scu.level(), 0);
        scu.request(source::CD);
        assert_eq!((scu.level(), scu.acknowledge()), (7, Some(0x50)));
        scu.request(source::CD);
        scu.write_register(0xA0, 0x8000);
        assert_eq!(scu.level(), 0);
    }

    #[test]
    fn timers() {
        let mut scu = Scu::new();
        scu.write_register(0x90, 3);
        scu.write_register(0x94, 10);
        scu.write_register(0x98, 0x101);
        scu.start_picture();
        assert!(!scu.start_hblank());
        assert!(!scu.advance(100));
        assert!(!scu.start_hblank());
        assert!(scu.start_hblank());
        assert!(!scu.advance(30));
        assert!(scu.advance(30));
    }
}

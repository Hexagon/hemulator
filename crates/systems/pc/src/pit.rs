//! PC wiring of the Intel 8254 Programmable Interval Timer
//!
//! The chip itself is [`emu_core::pit_8254::Pit8254`]. In the PC/AT:
//! - CLK of all counters: 1.193182 MHz, independent of the CPU clock
//! - Counter 0: GATE tied high, OUT0 drives IRQ 0 (system timer, INT 08h)
//! - Counter 1: GATE tied high, DRAM refresh request
//! - Counter 2: GATE from port 61h bit 0, OUT2 to the speaker and to port
//!   61h bit 5
//!
//! Ports 40h-42h are the counters and 43h the control word.

use emu_core::apu::speaker::Speaker;
use emu_core::pit_8254::{Pit8254, CONTROL};

/// PIT input clock in Hz (1.193182 MHz)
pub const PIT_FREQUENCY: f64 = 1_193_182.0;

/// The PC's 8254 with its clock and IRQ 0 wiring
#[derive(serde::Serialize, serde::Deserialize)]
pub struct Pit {
    chip: Pit8254,
    /// Fractional PIT clocks not yet applied
    accumulated_ticks: f64,
    /// The speaker sounds only while this is on (port 61h bit 1)
    speaker_data: bool,
    speaker: Speaker,
}

impl Pit {
    pub fn new() -> Self {
        let mut pit = Self {
            chip: Pit8254::new(),
            accumulated_ticks: 0.0,
            speaker_data: false,
            speaker: Speaker::default(),
        };
        pit.reset();
        pit
    }

    /// Reset, then program counter 0 as the BIOS POST does: mode 3 with a
    /// count of 65536 (18.2 Hz). Counter 2's gate follows port 61h, which
    /// is 0 after reset.
    pub fn reset(&mut self) {
        self.chip.reset();
        self.accumulated_ticks = 0.0;
        self.chip.set_gate(2, false);
        self.speaker_data = false;
        self.write_control(0x36);
        self.write_channel(0, 0x00);
        self.write_channel(0, 0x00);
    }

    /// Port 43h
    ///
    /// The chip sits on the ISA side, where an access takes about 1 us, more
    /// than its clock pulse. A fast CPU gets from the gate or the last count
    /// to the latch command in less emulated time than that, and would latch
    /// the old count. 3dfx's Windows 95 driver waits for ever on it.
    pub fn write_control(&mut self, value: u8) {
        self.chip.finish_loads();
        self.chip.write(CONTROL, value);
    }

    /// Ports 40h-42h
    pub fn write_channel(&mut self, channel: usize, value: u8) {
        if channel < 3 {
            self.chip.write(channel as u8, value);
        }
    }

    /// Ports 40h-42h
    pub fn read_channel(&mut self, channel: usize) -> u8 {
        if channel < 3 {
            self.chip.finish_loads();
            self.chip.read(channel as u8)
        } else {
            0xFF
        }
    }

    /// Port 61h bit 0
    pub fn set_speaker_gate(&mut self, level: bool) {
        self.chip.set_gate(2, level);
    }

    /// Port 61h bit 1
    pub fn set_speaker_data(&mut self, level: bool) {
        self.speaker_data = level;
    }

    /// Drop sound that nobody fetched
    pub fn start_frame(&mut self) {
        self.speaker.start_frame();
    }

    /// The sound since the last call, as `count` samples
    pub fn speaker_samples(&mut self, count: usize) -> Vec<i16> {
        self.speaker.samples(count)
    }

    /// How many cycles of a CPU running at `cpu_hz` go by until IRQ 0, if it comes. With
    /// `before`, the cycles after which it is about to come.
    pub fn cycles_until_irq(&self, cpu_hz: u64, before: bool) -> Option<u32> {
        let clocks = self.chip.clocks_until_rise(0)? - before as u32;
        let clocks = (clocks as f64 - self.accumulated_ticks).max(0.0);
        Some((clocks * cpu_hz as f64 / PIT_FREQUENCY).ceil() as u32)
    }

    /// Clock the PIT for `cpu_cycles` of a CPU running at `cpu_hz`.
    /// Returns true if OUT0 rose (IRQ 0).
    pub fn clock_at(&mut self, cpu_cycles: u32, cpu_hz: u64) -> bool {
        let hz = if cpu_hz == 0 { 4_772_727 } else { cpu_hz };
        self.accumulated_ticks += cpu_cycles as f64 * PIT_FREQUENCY / hz as f64;
        let n = self.accumulated_ticks as u32;
        if n == 0 {
            return false;
        }
        self.accumulated_ticks -= n as f64;
        if !self.speaker_data {
            self.speaker.push(false, n);
            return self.chip.tick(n)[0] > 0;
        }
        let mut irq = false;
        for _ in 0..n {
            irq |= self.chip.tick(1)[0] > 0;
            self.speaker.push(self.chip.out(2), 1);
        }
        irq
    }

    /// OUT2 (speaker, port 61h bit 5)
    pub fn speaker_output(&self) -> bool {
        self.chip.out(2)
    }

    /// Frequency counter 0 is programmed for
    #[cfg(test)]
    pub fn system_timer_frequency(&self) -> f64 {
        PIT_FREQUENCY / self.chip.divisor(0) as f64
    }
}

impl Default for Pit {
    fn default() -> Self {
        Self::new()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_fast_cpu_reads_the_new_count_after_opening_the_gate() {
        let mut pit = Pit::new();
        pit.write_control(0xB4); // counter 2, mode 2
        pit.write_channel(2, 0xFF);
        pit.write_channel(2, 0xFF);
        pit.set_speaker_gate(true);
        // Less than one clock of the timer passes
        pit.clock_at(20, 233_000_000);
        pit.write_control(0x80);
        let start = u16::from_le_bytes([pit.read_channel(2), pit.read_channel(2)]);
        assert_eq!(start, 0xFFFF);
        pit.clock_at(233_000, 233_000_000); // 1 ms
        pit.write_control(0x80);
        let now = u16::from_le_bytes([pit.read_channel(2), pit.read_channel(2)]);
        assert!((1190..=1195).contains(&(start - now)), "{}", start - now);
    }

    #[test]
    fn system_timer_is_18_2_hz_after_reset() {
        let mut pit = Pit::new();
        assert!((pit.system_timer_frequency() - 18.2065).abs() < 0.01);
        // one second of a 4.77 MHz CPU gives 18 or 19 IRQ 0 edges
        let mut irqs = 0;
        for _ in 0..4_772_727 / 1000 {
            if pit.clock_at(1000, 4_772_727) {
                irqs += 1;
            }
        }
        assert!((18..=19).contains(&irqs), "{irqs}");
    }

    #[test]
    fn speaker_needs_gate() {
        let mut pit = Pit::new();
        pit.write_control(0xB6);
        pit.write_channel(2, 0x00);
        pit.write_channel(2, 0x10);
        pit.set_speaker_gate(true);
        let mut toggles = 0;
        let mut last = pit.speaker_output();
        for _ in 0..10_000 {
            pit.clock_at(4, 4_772_727);
            if pit.speaker_output() != last {
                toggles += 1;
                last = pit.speaker_output();
            }
        }
        assert!(toggles >= 2);
    }

    #[test]
    fn readback_latch_sees_running_counter() {
        let mut pit = Pit::new();
        let mut values = Vec::new();
        for _ in 0..3 {
            pit.write_control(0xD2);
            let lo = pit.read_channel(0) as u16;
            let hi = pit.read_channel(0) as u16;
            values.push(hi << 8 | lo);
            pit.clock_at(400, 4_772_727);
        }
        assert!(values[0] != values[1] && values[1] != values[2]);
    }

    /// Rising edges through the middle
    fn periods(samples: &[i16]) -> usize {
        samples.windows(2).filter(|w| w[0] < 0 && w[1] >= 0).count()
    }

    fn run(pit: &mut Pit, cycles: u32) {
        (0..cycles / 5).for_each(|_| {
            pit.clock_at(5, 4_772_727);
        });
    }

    #[test]
    fn a_tone_goes_on_from_frame_to_frame() {
        let mut pit = Pit::new();
        pit.write_control(0xB6);
        pit.write_channel(2, (1193 & 0xFF) as u8); // 1 kHz
        pit.write_channel(2, (1193 >> 8) as u8);
        pit.set_speaker_gate(true);
        let second = |pit: &mut Pit| -> Vec<i16> {
            (0..60)
                .flat_map(|_| {
                    pit.start_frame();
                    run(pit, 4_772_727 / 60);
                    pit.speaker_samples(735)
                })
                .collect()
        };
        // Nothing is heard without the data bit
        assert!(second(&mut pit).iter().all(|&s| s == 0));
        pit.set_speaker_data(true);
        assert!(periods(&second(&mut pit)).abs_diff(1000) <= 2);
    }

    #[test]
    fn the_data_bit_alone_moves_the_speaker() {
        let mut pit = Pit::new();
        pit.write_control(0xB6); // OUT2 is high while the gate is closed
        for i in 0..200 {
            pit.set_speaker_data(i % 2 == 0);
            run(&mut pit, 4_772_727 / 1000);
        }
        let samples = pit.speaker_samples(8820);
        assert!(periods(&samples).abs_diff(100) <= 1);
    }
}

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

use emu_core::pit_8254::{Pit8254, CONTROL};

/// PIT input clock in Hz (1.193182 MHz)
pub const PIT_FREQUENCY: f64 = 1_193_182.0;

/// The PC's 8254 with its clock and IRQ 0 wiring
pub struct Pit {
    chip: Pit8254,
    /// Fractional PIT clocks not yet applied
    accumulated_ticks: f64,
}

impl Pit {
    pub fn new() -> Self {
        let mut pit = Self {
            chip: Pit8254::new(),
            accumulated_ticks: 0.0,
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
        self.write_control(0x36);
        self.write_channel(0, 0x00);
        self.write_channel(0, 0x00);
    }

    /// Port 43h
    pub fn write_control(&mut self, value: u8) {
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
            self.chip.read(channel as u8)
        } else {
            0xFF
        }
    }

    /// Port 61h bit 0
    pub fn set_speaker_gate(&mut self, level: bool) {
        self.chip.set_gate(2, level);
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
        self.chip.tick(n)[0] > 0
    }

    /// OUT2 (speaker, port 61h bit 5)
    pub fn speaker_output(&self) -> bool {
        self.chip.out(2)
    }

    /// Frequency counter 2 is programmed for
    pub fn speaker_frequency(&self) -> f64 {
        PIT_FREQUENCY / self.chip.divisor(2) as f64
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
        assert!((pit.speaker_frequency() - PIT_FREQUENCY / 4096.0).abs() < 0.01);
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
}

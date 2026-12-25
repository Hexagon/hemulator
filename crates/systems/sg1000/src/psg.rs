//! SG-1000 PSG wrapper.
//!
//! Thin wrapper around [`emu_core::apu::sn76489::Sn76489Adapter`] using the
//! SG-1000 CPU clock rate. PAL machines run at the same 3.579545 MHz.

use emu_core::apu::{Sn76489Adapter, Sn76489Variant, TimingMode};

/// CPU and PSG clock frequency (Hz)
pub const CPU_HZ: f64 = 3_579_545.0;

/// SG-1000 PSG (Texas Instruments SN76489).
pub struct Sg1000Psg(Sn76489Adapter);

impl Sg1000Psg {
    /// Create a new SG-1000 PSG.
    pub fn new() -> Self {
        Self(Sn76489Adapter::with_variant(
            Sn76489Variant::Discrete,
            TimingMode::Ntsc,
            CPU_HZ,
            CPU_HZ,
        ))
    }

    /// Write to the PSG data port.
    pub fn write(&mut self, data: u8) {
        self.0.write(data);
    }

    /// CPU cycles that the CPU has to wait after a write: the READY output of the
    /// chip is connected to its WAIT input.
    pub fn clocks_to_ready(&self) -> u32 {
        self.0.clocks_to_ready()
    }

    /// Advance the chip by a number of CPU cycles.
    pub fn run(&mut self, cycles: u32) {
        self.0.run(cycles);
    }

    /// Reset the PSG to its initial state.
    pub fn reset(&mut self) {
        self.0.reset();
    }

    /// Generate `count` audio samples at 44.1 kHz.
    pub fn generate_samples(&mut self, count: usize) -> Vec<i16> {
        self.0.generate_samples(count)
    }

    /// Serialise PSG state for save states.
    pub fn get_state(&self) -> serde_json::Value {
        self.0.get_state()
    }

    /// Restore PSG state from a save state.
    pub fn set_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        self.0.set_state(state)
    }
}

impl Default for Sg1000Psg {
    fn default() -> Self {
        Self::new()
    }
}

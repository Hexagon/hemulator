//! The choice between the emulated processor and that of the host

use emu_core::cpu_8086::CpuModel;
use emu_core::options::OptionValue;

/// Who runs the programs of the PC
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcessorMode {
    #[default]
    Emulated,
    Virtual,
}

impl ProcessorMode {
    /// The processor of the host can stand in for a Pentium or later from Intel. It has
    /// no 3DNow!, which even AMD left out after some years.
    pub fn fits_cpu(self, cpu: CpuModel) -> bool {
        self == Self::Emulated
            || cpu.supports_pentium_instructions() && !cpu.supports_3dnow_instructions()
    }
}

impl OptionValue for ProcessorMode {
    fn choices() -> Vec<Self> {
        vec![Self::Emulated, Self::Virtual]
    }

    fn label(self) -> String {
        match self {
            Self::Emulated => "Emulator",
            Self::Virtual => "Virtual CPU",
        }
        .into()
    }
}

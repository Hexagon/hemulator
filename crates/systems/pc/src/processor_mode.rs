//! The choice between the emulated processor and that of the host

use emu_core::options::OptionValue;

/// Who runs the programs of the PC
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub enum ProcessorMode {
    #[default]
    Emulated,
    Virtual,
}

impl OptionValue for ProcessorMode {
    fn choices() -> Vec<Self> {
        vec![Self::Emulated, Self::Virtual]
    }

    fn label(self) -> String {
        match self {
            Self::Emulated => "Emulator",
            Self::Virtual => "Virtual machine (Pentium and later)",
        }
        .into()
    }
}

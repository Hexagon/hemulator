//! Description of *how* a system is emulated, for display in frontends.
//!
//! Every [`System`](crate::System) reports an [`EmulationInfo`]: one entry per
//! emulated component (CPU, video, audio, coprocessors, firmware) saying
//!
//! - its [`Level`]: low-level (the real hardware is modelled and the original
//!   code/firmware runs on it) or high-level (the emulator replaces the
//!   component's behaviour or firmware with its own implementation), and
//! - for processors that run guest code, its [`Execution`] method:
//!   interpreter or dynamic recompiler (JIT).
//!
//! The info is computed at runtime, so it reflects the current state: whether
//! a real BIOS is mounted or a built-in replacement is used, and whether a
//! recompiler is active on this host (it can be disabled or unsupported).

use std::borrow::Cow;

/// How close to the hardware a component is emulated.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Level {
    /// Low-level emulation: the hardware is modelled and the original
    /// code or firmware runs on it.
    Lle,
    /// High-level emulation: the emulator implements the component's
    /// behaviour or firmware services itself.
    Hle,
    /// Not emulated yet: only a placeholder (e.g. registers or RAM without
    /// the logic behind them).
    Stub,
}

impl Level {
    /// Short label ("LLE" / "HLE").
    pub fn label(self) -> &'static str {
        match self {
            Level::Lle => "LLE",
            Level::Hle => "HLE",
            Level::Stub => "Stub",
        }
    }
}

/// How guest code is executed on a processor.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash)]
pub enum Execution {
    /// Each instruction is decoded and executed in turn (possibly with a
    /// cache of decoded instructions or blocks).
    Interpreter,
    /// Hot code is recompiled to native host code (dynamic recompiler).
    Jit,
    /// The processor of the host runs the code, in a virtual machine.
    Virtual,
}

impl Execution {
    /// Short label ("Interpreter" / "JIT").
    pub fn label(self) -> &'static str {
        match self {
            Execution::Interpreter => "Interpreter",
            Execution::Jit => "JIT",
            Execution::Virtual => "Virtual machine",
        }
    }
}

/// How one component is emulated.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Component {
    /// Role of the component, e.g. "CPU", "Video", "BIOS".
    pub role: Cow<'static, str>,
    /// Chip or part name, e.g. "Ricoh 2A03", "RSP".
    pub chip: Cow<'static, str>,
    /// Emulation level.
    pub level: Level,
    /// Execution method, for components that run guest code.
    pub execution: Option<Execution>,
    /// Short extra detail, e.g. "built-in replacement, mount a real BIOS for LLE".
    pub note: Cow<'static, str>,
}

impl Component {
    /// A processor that runs guest code.
    pub fn processor(
        role: impl Into<Cow<'static, str>>,
        chip: impl Into<Cow<'static, str>>,
        execution: Execution,
    ) -> Self {
        Self {
            role: role.into(),
            chip: chip.into(),
            level: Level::Lle,
            execution: Some(execution),
            note: Cow::Borrowed(""),
        }
    }

    /// A low-level emulated component that does not run guest code
    /// (video, audio, timers, ...).
    pub fn lle(role: impl Into<Cow<'static, str>>, chip: impl Into<Cow<'static, str>>) -> Self {
        Self {
            role: role.into(),
            chip: chip.into(),
            level: Level::Lle,
            execution: None,
            note: Cow::Borrowed(""),
        }
    }

    /// A high-level emulated component.
    pub fn hle(role: impl Into<Cow<'static, str>>, chip: impl Into<Cow<'static, str>>) -> Self {
        Self {
            role: role.into(),
            chip: chip.into(),
            level: Level::Hle,
            execution: None,
            note: Cow::Borrowed(""),
        }
    }

    /// A component that is not emulated yet.
    pub fn stub(role: impl Into<Cow<'static, str>>, chip: impl Into<Cow<'static, str>>) -> Self {
        Self {
            role: role.into(),
            chip: chip.into(),
            level: Level::Stub,
            execution: None,
            note: Cow::Borrowed(""),
        }
    }

    /// Firmware: LLE when the real ROM is used, otherwise the emulator's
    /// built-in replacement (HLE).
    pub fn firmware(
        role: impl Into<Cow<'static, str>>,
        chip: impl Into<Cow<'static, str>>,
        real_rom: bool,
    ) -> Self {
        if real_rom {
            Self::lle(role, chip).with_note("real ROM")
        } else {
            Self::hle(role, chip).with_note("built-in replacement")
        }
    }

    /// Add a short note.
    pub fn with_note(mut self, note: impl Into<Cow<'static, str>>) -> Self {
        self.note = note.into();
        self
    }
}

/// How a whole system is emulated.
#[derive(Debug, Clone, Default, PartialEq, Eq)]
pub struct EmulationInfo {
    pub components: Vec<Component>,
    /// What the user has chosen and does not get, and why, or empty. Frontends tell it when
    /// it changes.
    pub problem: Cow<'static, str>,
}

impl EmulationInfo {
    pub fn new(components: Vec<Component>) -> Self {
        Self {
            components,
            problem: "".into(),
        }
    }

    pub fn with_problem(mut self, problem: impl Into<Cow<'static, str>>) -> Self {
        self.problem = problem.into();
        self
    }

    /// Execution methods in use, in a fixed order (interpreter first).
    pub fn executions(&self) -> Vec<Execution> {
        [Execution::Interpreter, Execution::Jit]
            .into_iter()
            .filter(|e| self.components.iter().any(|c| c.execution == Some(*e)))
            .collect()
    }

    /// Components emulated at high level.
    pub fn hle_components(&self) -> impl Iterator<Item = &Component> {
        self.components.iter().filter(|c| c.level == Level::Hle)
    }

    /// Roles of the components at `level`.
    fn roles(&self, level: Level) -> Vec<&str> {
        self.components
            .iter()
            .filter(|c| c.level == level)
            .map(|c| c.role.as_ref())
            .collect()
    }

    /// One-line summary, e.g. "LLE · Interpreter" or
    /// "LLE + HLE BIOS · Interpreter + JIT".
    pub fn summary(&self) -> String {
        if self.components.is_empty() {
            return String::new();
        }
        let mut parts = Vec::new();
        for level in [Level::Lle, Level::Hle, Level::Stub] {
            let roles = self.roles(level);
            if roles.is_empty() {
                continue;
            }
            // The dominant level is named alone, the others with their components.
            if parts.is_empty() {
                parts.push(level.label().to_string());
            } else {
                parts.push(format!("{} {}", level.label(), roles.join(", ")));
            }
        }
        let level = parts.join(" + ");
        let exec: Vec<&str> = self.executions().iter().map(|e| e.label()).collect();
        if exec.is_empty() {
            level
        } else {
            format!("{} · {}", level, exec.join(" + "))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn summary_all_lle() {
        let info = EmulationInfo::new(vec![
            Component::processor("CPU", "6502", Execution::Interpreter),
            Component::lle("Video", "PPU"),
        ]);
        assert_eq!(info.summary(), "LLE · Interpreter");
    }

    #[test]
    fn summary_mixed() {
        let info = EmulationInfo::new(vec![
            Component::processor("CPU", "VR4300", Execution::Interpreter),
            Component::processor("RSP", "RSP", Execution::Jit),
            Component::firmware("BIOS", "BIOS", false),
        ]);
        assert_eq!(info.summary(), "LLE + HLE BIOS · Interpreter + JIT");
    }

    #[test]
    fn summary_stub() {
        let info = EmulationInfo::new(vec![
            Component::processor("CPU", "68000", Execution::Interpreter),
            Component::stub("Sound CPU", "Z80"),
        ]);
        assert_eq!(info.summary(), "LLE + Stub Sound CPU · Interpreter");
    }

    #[test]
    fn firmware_level_follows_rom() {
        assert_eq!(Component::firmware("BIOS", "x", true).level, Level::Lle);
        assert_eq!(Component::firmware("BIOS", "x", false).level, Level::Hle);
    }

    #[test]
    fn empty_summary() {
        assert_eq!(EmulationInfo::default().summary(), "");
    }
}

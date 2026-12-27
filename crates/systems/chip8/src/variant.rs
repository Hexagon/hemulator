//! The members of the CHIP-8 family and how they differ

use serde::{Deserialize, Serialize};

/// A machine or interpreter that CHIP-8 programs were written for
#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
pub enum Chip8Mode {
    /// The interpreter of the COSMAC VIP (64x32)
    Chip8,
    /// As most emulators run CHIP-8: like the original, without its limits on
    /// speed and its side effects on VF (64x32)
    ModernChip8,
    /// The two-page interpreter of the COSMAC VIP (64x64)
    Chip8Hires,
    /// CHIP-48 on the HP48 calculator (64x32)
    Chip48,
    /// SUPER-CHIP 1.1 on the HP48 calculator (64x32 or 128x64). In the low
    /// resolution, it waits for the next frame after a sprite and scrolls by half
    /// pixels; the picture stays when the resolution changes; in the high one, VF tells how many rows of a sprite hit something.
    SuperChip11,
    /// SUPER-CHIP as most emulators run it (64x32 or 128x64)
    SuperChip,
    /// XO-CHIP (64x32 or 128x64, four colors, sampled sound, 64 KB)
    XoChip,
}

/// Instructions that do different things on different interpreters
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub struct Quirks {
    /// 8XY6 and 8XYE shift VX, not VY
    pub shift_in_place: bool,
    /// What FX55 and FX65 add to I
    pub index_after_transfer: IndexStep,
    /// Sprites that leave the screen come back on the other side
    pub wrap_sprites: bool,
    /// BXNN jumps to XNN + VX, not to NNN + V0
    pub jump_with_vx: bool,
    /// DXYN waits for the next frame
    pub wait_for_vblank: bool,
    /// 8XY1, 8XY2 and 8XY3 clear VF
    pub logic_clears_vf: bool,
}

/// What FX55 and FX65 add to I
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq, Serialize, Deserialize)]
pub enum IndexStep {
    /// X + 1, so that I points past the registers
    #[default]
    PastEnd,
    /// X
    AtEnd,
    /// Nothing
    Unchanged,
}

impl Chip8Mode {
    pub const ALL: [Chip8Mode; 7] = [
        Chip8Mode::Chip8,
        Chip8Mode::ModernChip8,
        Chip8Mode::Chip8Hires,
        Chip8Mode::Chip48,
        Chip8Mode::SuperChip11,
        Chip8Mode::SuperChip,
        Chip8Mode::XoChip,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Chip8Mode::Chip8 => "CHIP-8 (COSMAC VIP)",
            Chip8Mode::ModernChip8 => "CHIP-8 (modern)",
            Chip8Mode::Chip8Hires => "CHIP-8 Hires (64x64)",
            Chip8Mode::Chip48 => "CHIP-48",
            Chip8Mode::SuperChip11 => "SUPER-CHIP 1.1",
            Chip8Mode::SuperChip => "SUPER-CHIP",
            Chip8Mode::XoChip => "XO-CHIP",
        }
    }

    /// Short name, for settings files
    pub fn id(self) -> &'static str {
        match self {
            Chip8Mode::Chip8 => "chip8",
            Chip8Mode::ModernChip8 => "modern",
            Chip8Mode::Chip8Hires => "hires",
            Chip8Mode::Chip48 => "chip48",
            Chip8Mode::SuperChip11 => "schip11",
            Chip8Mode::SuperChip => "schip",
            Chip8Mode::XoChip => "xo",
        }
    }

    pub fn from_id(id: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|mode| mode.id() == id)
    }

    pub fn quirks(self) -> Quirks {
        match self {
            Chip8Mode::Chip8 | Chip8Mode::Chip8Hires => Quirks {
                wait_for_vblank: true,
                logic_clears_vf: true,
                ..Quirks::default()
            },
            Chip8Mode::ModernChip8 => Quirks::default(),
            Chip8Mode::Chip48 => Quirks {
                shift_in_place: true,
                index_after_transfer: IndexStep::AtEnd,
                jump_with_vx: true,
                ..Quirks::default()
            },
            Chip8Mode::SuperChip11 | Chip8Mode::SuperChip => Quirks {
                shift_in_place: true,
                index_after_transfer: IndexStep::Unchanged,
                jump_with_vx: true,
                ..Quirks::default()
            },
            Chip8Mode::XoChip => Quirks {
                wrap_sprites: true,
                ..Quirks::default()
            },
        }
    }

    /// Speed that suits most programs, in instructions per frame
    pub fn default_speed(self) -> u32 {
        match self {
            Chip8Mode::Chip8 | Chip8Mode::Chip8Hires => 15,
            Chip8Mode::ModernChip8 => 12,
            Chip8Mode::Chip48 | Chip8Mode::SuperChip11 | Chip8Mode::SuperChip => 30,
            Chip8Mode::XoChip => 100,
        }
    }

    pub(crate) fn memory_size(self) -> usize {
        match self {
            Chip8Mode::XoChip => 0x10000,
            _ => 0x1000,
        }
    }

    /// Size of the display before the program changes it
    pub(crate) fn display_size(self) -> (usize, usize) {
        match self {
            Chip8Mode::Chip8Hires => (64, 64),
            _ => (64, 32),
        }
    }

    /// The instructions that came with SUPER-CHIP
    pub(crate) fn has_super_chip(self) -> bool {
        matches!(
            self,
            Chip8Mode::SuperChip11 | Chip8Mode::SuperChip | Chip8Mode::XoChip
        )
    }
}

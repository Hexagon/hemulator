//! How loud each system is, before the volume that the user chose.

use crate::rom_detect::SystemType;

/// Gain that makes a system about as loud as the others.
///
/// The target is an integrated loudness (ITU-R BS.1770) of -18 LUFS for a typical
/// game, which is where systems that play recorded music at full scale end up by
/// themselves. The gains come from the median of several games for each system.
/// They are a little lower where the target would clip the loudest game measured.
pub fn system_gain(system: SystemType) -> f32 {
    match system {
        SystemType::NES | SystemType::Chip8 => 3.0,
        SystemType::MegaDrive => 2.2,
        SystemType::MSX | SystemType::MSX2 => 2.0,
        // All with an SN76489
        SystemType::SMS
        | SystemType::GameGear
        | SystemType::SG1000
        | SystemType::SC3000
        | SystemType::ColecoVision => 1.1,
        SystemType::Atari5200 | SystemType::Atari800 | SystemType::GameAndWatch => 1.2,
        // For the games that were sold. Free homebrew is often much quieter
        SystemType::GBA => 1.2,
        SystemType::Atari2600 => 0.8,
        SystemType::GameBoy => 0.7,
        // The software decides how much of the full range it uses
        SystemType::PC
        | SystemType::PC64
        | SystemType::SNES
        | SystemType::N64
        | SystemType::PS1
        | SystemType::Saturn => 1.0,
        // Many games use the full range all the time
        SystemType::NDS => 0.7,
        SystemType::Atari7800 | SystemType::C64 => 1.0,
        // Many games are quieter, but the loudest ones have no room for more
        SystemType::PcEngine | SystemType::Starling => 1.4,
    }
}

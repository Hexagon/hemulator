//! Complete PCs to choose from, for the New PC guide, and those of [`PC_PRESETS`] for the
//! Machine section too.

use crate::display_filter::DisplayFilter;
use emu_core::options::OptionValue;
use emu_pc::MachineType;

/// Which of the systems a preset is for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum PcKind {
    /// `emu_pc`, for DOS and Windows up to XP
    Classic,
    /// `emu_pc64`, with the processor of this computer
    Pc64,
}

impl PcKind {
    /// Id of the system in a project
    pub fn system(self) -> &'static str {
        match self {
            Self::Classic => "pc",
            Self::Pc64 => "pc64",
        }
    }
}

/// A PC with hardware that suits an operating system or a kind of programs
#[derive(Debug, PartialEq)]
pub struct PcPreset {
    pub name: &'static str,
    pub kind: PcKind,
    /// The hardware in a few words, for the user
    pub hardware: &'static str,
    /// Ids and values of [`emu_core::options`], the type of the machine first. What
    /// is not here, such as the boot order, stays as it is. See [`Self::options`].
    machine: &'static [(&'static str, &'static str)],
    /// Use the processor of this computer, where it has the virtual CPU.
    virtual_cpu: bool,
    /// The screen that belongs to the machine
    pub filter: DisplayFilter,
    /// Suitable size of the hard disk
    pub hard_disk_mb: u32,
    /// The machine has a controller for the CD-ROM drive.
    pub has_cd_rom: bool,
    /// How to start, for the New PC guide
    pub first_step: &'static str,
}

impl PcPreset {
    /// Ids and values of everything in the preset, for this computer
    pub fn options(&self) -> impl Iterator<Item = (&'static str, &'static str)> {
        let is_virtual = self.virtual_cpu && emu_pc::virtual_cpu().is_ok();
        let mode = if is_virtual { "Virtual" } else { "Emulated" };
        let mode = (self.kind == PcKind::Classic).then_some(("processor_mode", mode));
        self.machine.iter().copied().chain(mode)
    }

    /// What this computer lacks for the preset, and what the user can do about it
    pub fn missing(&self) -> Option<String> {
        match self.kind {
            PcKind::Classic if self.virtual_cpu => {
                let why = emu_pc::virtual_cpu().err()?;
                Some(format!(
                    "{why} The processor is emulated instead, which is slow."
                ))
            }
            PcKind::Classic => None,
            PcKind::Pc64 => {
                let why = emu_pc64::available().err()?;
                Some(format!("{why} This PC cannot start without it."))
            }
        }
    }

    /// Name of the motherboard, where there are several to choose from
    pub fn motherboard(&self) -> Option<&'static str> {
        if self.kind == PcKind::Pc64 {
            return None;
        }
        let value = self.machine.iter().find(|(id, _)| *id == "machine_type");
        let machine = value.and_then(|(_, value)| MachineType::from_value(value));
        Some(machine.unwrap_or_default().name())
    }
}

/// From the oldest to the newest
pub const PC_PRESETS: [PcPreset; 9] = [
    PcPreset {
        name: "IBM XT",
        kind: PcKind::Classic,
        hardware: "8088, 640 KB, CGA, PC speaker",
        machine: &[
            ("machine_type", "Xt"),
            ("cpu_model", "Intel8088"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "640"),
            ("video_mode", "CGA"),
            ("accelerator", "None"),
            ("sound_card", "None"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::Commodore1702,
        hard_disk_mb: 20,
        has_cd_rom: false,
        first_step: "Start from a DOS floppy, or from a game that starts by itself.",
    },
    PcPreset {
        name: "IBM AT",
        kind: PcKind::Classic,
        hardware: "80286, 8 MHz, 1 MB, EGA, PC speaker",
        machine: &[
            ("machine_type", "At"),
            ("cpu_model", "Intel80286"),
            ("cpu_speed", "8"),
            ("coprocessor", "off"),
            ("memory_kb", "1024"),
            ("video_mode", "EGA"),
            ("accelerator", "None"),
            ("sound_card", "None"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::Commodore1702,
        hard_disk_mb: 20,
        has_cd_rom: false,
        first_step: "Start from a DOS floppy, or from a game that starts by itself.",
    },
    PcPreset {
        name: "386 PC",
        kind: PcKind::Classic,
        hardware: "80386, 33 MHz, math coprocessor, 8 MB, VGA, Sound Blaster 16",
        machine: &[
            ("machine_type", "Isa386"),
            ("cpu_model", "Intel80386"),
            ("cpu_speed", "33"),
            ("coprocessor", "on"),
            ("memory_kb", "8192"),
            ("video_mode", "VGA"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 250,
        has_cd_rom: false,
        first_step: "Install DOS from its first floppy. A folder with your games can be drive D:.",
    },
    PcPreset {
        name: "DOS gaming",
        kind: PcKind::Classic,
        hardware: "486DX2, 16 MB, VGA, Sound Blaster 16",
        machine: &[
            ("machine_type", "Intel420"),
            ("cpu_model", "Intel80486DX2"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "16384"),
            ("video_mode", "VGA"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 504,
        has_cd_rom: true,
        first_step: "Install DOS from its first floppy. A folder with your games can be drive D:.",
    },
    PcPreset {
        name: "Windows 3.1",
        kind: PcKind::Classic,
        hardware: "486DX2, 16 MB, VGA, Sound Blaster 16, modem",
        machine: &[
            ("machine_type", "Intel420"),
            ("cpu_model", "Intel80486DX2"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "16384"),
            ("video_mode", "VGA"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "Sportster28800"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 250,
        has_cd_rom: true,
        first_step: "Install DOS from its first floppy, and then Windows.",
    },
    PcPreset {
        name: "Windows 95",
        kind: PcKind::Classic,
        hardware: "486DX2, 32 MB, SVGA, Sound Blaster 16, modem",
        machine: &[
            ("machine_type", "Intel420"),
            ("cpu_model", "Intel80486DX2"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "32768"),
            ("video_mode", "SVGA"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "Sportster28800"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 504,
        has_cd_rom: true,
        first_step: WINDOWS_95_FIRST_STEP,
    },
    PcPreset {
        name: "Windows 95 3D",
        kind: PcKind::Classic,
        hardware: "Pentium MMX, 64 MB, Voodoo3, Sound Blaster 16, modem. \
                   Needs a fast computer",
        machine: &[
            ("machine_type", "PciPentium"),
            ("cpu_model", "IntelPentiumMMX"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "65536"),
            ("video_mode", "Voodoo3"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "Sportster28800"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        virtual_cpu: false,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 504,
        has_cd_rom: true,
        first_step: WINDOWS_95_FIRST_STEP,
    },
    PcPreset {
        name: "Windows 98",
        kind: PcKind::Classic,
        hardware: "Pentium II, 128 MB, Voodoo3, Sound Blaster 16, network card. \
                   Uses the virtual CPU",
        machine: &[
            ("machine_type", "Pentium440Bx"),
            ("cpu_model", "IntelPentiumII"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "131072"),
            ("video_mode", "Voodoo3"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "None"),
            ("network_card", "Rtl8029"),
            ("mouse", "Ps2"),
        ],
        virtual_cpu: true,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 4 * 1024,
        has_cd_rom: true,
        first_step: "Start from the CD, if it is a bootable one. Install 3dfx's driver for the \
                     Voodoo3 when Windows is there.",
    },
    PcPreset {
        name: "Windows XP",
        kind: PcKind::Classic,
        hardware: "Pentium III, 512 MB, GeForce 3, Sound Blaster 16, network card. \
                   Uses the virtual CPU",
        machine: &[
            ("machine_type", "Pentium440Bx"),
            ("cpu_model", "IntelPentiumIII"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "524288"),
            ("video_mode", "GeForce 3"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("port_sound", "None"),
            ("midi_card", "None"),
            ("modem", "None"),
            ("network_card", "Rtl8029"),
            ("mouse", "Ps2"),
        ],
        virtual_cpu: true,
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 16 * 1024,
        has_cd_rom: true,
        first_step: "Start from the CD. Windows XP has its own driver for the GeForce 3.",
    },
];

/// The computer of today. It is the same for all systems.
const fn pc64(name: &'static str, first_step: &'static str) -> PcPreset {
    PcPreset {
        name,
        kind: PcKind::Pc64,
        hardware: "PC (64-bit): the processor of your own computer, 4 cores, 8 GB, UEFI, NVMe, \
                   USB, network. No sound yet",
        machine: &[("cores", "4"), ("memory_gb", "8")],
        virtual_cpu: true,
        filter: DisplayFilter::None,
        hard_disk_mb: 64 * 1024,
        has_cd_rom: true,
        first_step,
    }
}

/// What the computer of today is for
pub const PC64_PRESETS: [PcPreset; 2] = [
    pc64(
        "Windows 10",
        "Start from the .iso file of 64-bit Windows 10, and press a key when it asks for one.",
    ),
    pc64(
        "Modern Linux",
        "Start from the .iso file of a 64-bit Linux.",
    ),
];

/// All of them, oldest system first
pub fn all() -> impl Iterator<Item = &'static PcPreset> {
    PC_PRESETS.iter().chain(&PC64_PRESETS)
}

const WINDOWS_95_FIRST_STEP: &str =
    "Start from the CD, if it is a bootable one. Otherwise start from \
     a Windows 95 boot floppy, and as drive D: choose the folder on your computer that has the \
     WIN95 folder of the CD in it.";

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn every_preset_has_a_real_motherboard() {
        for preset in &PC_PRESETS {
            let name = preset.motherboard();
            assert_ne!(
                name,
                Some(MachineType::Unrestricted.name()),
                "{}",
                preset.name
            );
        }
    }
}

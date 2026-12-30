//! Complete PCs to choose from, for the Machine section and the New PC guide.

use crate::display_filter::DisplayFilter;
use emu_core::options::OptionValue;
use emu_pc::MachineType;

/// A PC with hardware that suits an operating system or a kind of programs
#[derive(Debug, PartialEq)]
pub struct PcPreset {
    pub name: &'static str,
    /// The hardware in a few words, for the user
    pub hardware: &'static str,
    /// Ids and values of [`emu_core::options`], the type of the machine first. What
    /// is not here, such as the boot order, stays as it is.
    pub machine: &'static [(&'static str, &'static str)],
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
    /// Name of the motherboard
    pub fn motherboard(&self) -> &'static str {
        let value = self.machine.iter().find(|(id, _)| *id == "machine_type");
        let machine = value.and_then(|(_, value)| MachineType::from_value(value));
        machine.unwrap_or_default().name()
    }
}

pub const PC_PRESETS: [PcPreset; 9] = [
    PcPreset {
        name: "IBM XT",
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
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::Commodore1702,
        hard_disk_mb: 20,
        has_cd_rom: false,
        first_step: "Start from a DOS floppy, or from a game that starts by itself.",
    },
    PcPreset {
        name: "DOS gaming",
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
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 504,
        has_cd_rom: true,
        first_step: "Install DOS from its first floppy. A folder with your games can be drive D:.",
    },
    PcPreset {
        name: "Windows 3.1",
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
            ("modem", "Sportster28800"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 250,
        has_cd_rom: true,
        first_step: "Install DOS from its first floppy, and then Windows.",
    },
    PcPreset {
        name: "Windows 95",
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
            ("modem", "Sportster28800"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 504,
        has_cd_rom: true,
        first_step: WINDOWS_95_FIRST_STEP,
    },
    PcPreset {
        name: "Windows 95 3D",
        hardware: "Pentium MMX, 64 MB, SVGA, 3dfx Voodoo, Sound Blaster 16, modem. \
                   Needs a fast computer",
        machine: &[
            ("machine_type", "PciPentium"),
            ("cpu_model", "IntelPentiumMMX"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "65536"),
            ("video_mode", "SVGA"),
            ("accelerator", "Voodoo"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("modem", "Sportster28800"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 504,
        has_cd_rom: true,
        first_step: WINDOWS_95_FIRST_STEP,
    },
    PcPreset {
        name: "IBM AT",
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
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::Commodore1702,
        hard_disk_mb: 20,
        has_cd_rom: false,
        first_step: "Start from a DOS floppy, or from a game that starts by itself.",
    },
    PcPreset {
        name: "386 PC",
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
            ("modem", "None"),
            ("network_card", "None"),
            ("mouse", "Serial"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 250,
        has_cd_rom: false,
        first_step: "Install DOS from its first floppy. A folder with your games can be drive D:.",
    },
    PcPreset {
        name: "Pentium II PC",
        hardware: "Pentium II, 128 MB, SVGA, Sound Blaster 16, network card. \
                   Needs a fast computer",
        machine: &[
            ("machine_type", "Pentium440Bx"),
            ("cpu_model", "IntelPentiumII"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "131072"),
            ("video_mode", "SVGA"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("modem", "None"),
            ("network_card", "Rtl8029"),
            ("mouse", "Ps2"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 4 * 1024,
        has_cd_rom: true,
        first_step: "Start from the CD of the system, if it is a bootable one.",
    },
    PcPreset {
        name: "Pentium III PC",
        hardware: "Pentium III, 512 MB, SVGA, Sound Blaster 16, network card. \
                   Needs a fast computer",
        machine: &[
            ("machine_type", "Pentium440Bx"),
            ("cpu_model", "IntelPentiumIII"),
            ("cpu_speed", "Automatic"),
            ("memory_kb", "524288"),
            ("video_mode", "SVGA"),
            ("accelerator", "None"),
            ("sound_card", "SoundBlaster16"),
            ("ultrasound", "off"),
            ("modem", "None"),
            ("network_card", "Rtl8029"),
            ("mouse", "Ps2"),
        ],
        filter: DisplayFilter::VgaMonitor,
        hard_disk_mb: 16 * 1024,
        has_cd_rom: true,
        first_step: "Start from the CD of the system, if it is a bootable one.",
    },
];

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
            assert_ne!(name, MachineType::Unrestricted.name(), "{}", preset.name);
        }
    }
}

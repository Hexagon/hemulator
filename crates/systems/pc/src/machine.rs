//! The motherboard of the machine.
//!
//! It decides which chips there are, which parts fit, and what the BIOS offers.
//! Everything that differs between the types is in this file: the bus, the BIOS
//! and the list of settings ask [`Hardware`] and [`MachineType`], and never look
//! at the processor to guess what kind of machine it is in.
//!
//! What a type is, is a promise to the systems that are installed on it. A new
//! chipset or BIOS that an operating system can see is a new type, not a change
//! of an old one.
//!
//! What a motherboard can have is what was made for it: the `fits` functions. A
//! part that an earlier version offered stays in the machines that have it, which
//! the `keeps` functions tell.
//!
//! # References
//! - IBM Personal Computer XT Technical Reference (6936808), April 1983
//! - IBM Personal Computer AT Technical Reference (6139362), September 1985
//! - Chips and Technologies, CS8230 AT/386 CHIPSet data sheet: up to 16 MB
//! - Intel 430VX (290553): up to 128 MB, and 430TX (290559): up to 256 MB, both for
//!   the Pentium
//! - Intel 82420 PCIset (1993) and 82378ZB (290571): the chips of a 486 with PCI.
//!   The board is like the ASUS PCI/I-486SP3G, with its IDE on the ISA bus
//! - Intel 82443BX (290633): the Pentium II and III, AGP, and up to 1 GB
//! - Orchid Righteous 3D user's guide: a Voodoo card for Pentium systems with PCI

use crate::bus::{AcceleratorType, MouseType, SoundCardType, VideoAdapterType};
use crate::network::NetworkCardType;
use crate::processor_mode::ProcessorMode;
use emu_core::cpu_8086::CpuModel;
use emu_core::options::OptionValue;

/// The names of the variants are stored in projects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum MachineType {
    /// Any processor with any parts, as every PC was before there were types.
    /// Projects from that time depend on it.
    #[default]
    Unrestricted,
    /// IBM PC/XT: 8-bit bus, one interrupt controller, no clock
    Xt,
    /// IBM PC/AT
    At,
    /// Successor of the AT with a 386. It has the same hardware as [`Self::At`],
    /// which had this processor too before there was this type.
    Isa386,
    /// 486 with the chipset of the Pentium (430VX), which no real one had. Only for
    /// the machines that have it: [`Self::Intel420`] took its place.
    Pci486,
    /// 486 with PCI and the chipset that Intel made for it (420ZX), from about 1995
    Intel420,
    /// Pentium with PCI
    PciPentium,
    /// Pentium with PCI and ACPI, from about 1998
    AcpiPentium,
    /// Pentium with the chipset and the layout that open BIOSes such as SeaBIOS
    /// are made for
    Pentium440Fx,
    /// Pentium II or III with AGP and ACPI, from about 1998 on: the typical PC for
    /// Windows 98, 2000 and early XP
    Pentium440Bx,
}

impl OptionValue for MachineType {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        self.name().into()
    }
}

/// Clock of the processor in hundredths of a MHz
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct ClockSpeed(u32);

impl ClockSpeed {
    /// Speeds that processors were sold with
    const ALL: [Self; 28] = [
        Self(477),
        Self(600),
        Self(800),
        Self(1000),
        Self(1200),
        Self(1600),
        Self(2000),
        Self(2500),
        Self(3300),
        Self(4000),
        Self(5000),
        Self(6000),
        Self(6600),
        Self(7500),
        Self(9000),
        Self(10_000),
        Self(12_000),
        Self(13_300),
        Self(15_000),
        Self(16_600),
        Self(20_000),
        Self(23_300),
        Self(26_600),
        Self(30_000),
        Self(33_300),
        Self(35_000),
        Self(40_000),
        Self(45_000),
    ];

    pub fn mhz(self) -> f64 {
        self.0 as f64 / 100.0
    }
}

impl OptionValue for ClockSpeed {
    fn choices() -> Vec<Self> {
        Self::ALL.into()
    }

    fn label(self) -> String {
        format!("{} MHz", self.mhz())
    }

    fn value(self) -> String {
        self.mhz().to_string()
    }
}

/// What is on the motherboard, and what its BIOS knows
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub struct Hardware {
    /// The chips of the AT: second interrupt and DMA controllers, 8042 keyboard
    /// controller and clock with CMOS memory. Their BIOS services come with
    /// them. Without, there is the 8255 of the XT.
    pub at_chips: bool,
    /// Port 92h: reset and the A20 gate without the keyboard controller
    pub port_92: bool,
    pub pci: bool,
    /// Extended INT 13h, starting from a CD, and INT 15h E801h and E820h
    pub bios_extensions: bool,
    /// Model and submodel in the BIOS
    pub model: [u8; 2],
    /// The BIOS of a machine from the late 1990s: it keeps its data area out of the
    /// memory for programs, and has power management and the tables that newer
    /// systems look for.
    pub modern_bios: bool,
    /// The IDE controller moves data without the CPU (bus master)
    pub ide_dma: bool,
    /// The chipset and the BIOS have ACPI.
    pub acpi: bool,
    /// The chipset is the 440FX. Not in older save states.
    #[serde(default)]
    pub is_440fx: bool,
    /// The chipset is the 420ZX, which has no IDE controller: the disks are on the
    /// ISA bus. Not in older save states.
    #[serde(default)]
    pub is_420zx: bool,
    /// The chipset is the 440BX: an AGP slot, the SMBus with the memory modules on it,
    /// and Ultra DMA. The memory ends at its size. In the older machines it ends 384 KB
    /// later, because all but 640 KB of it is above 1 MB. Not in older save states.
    #[serde(default)]
    pub is_440bx: bool,
}

const PC_XT: u8 = 0xFE;
const PC_AT: u8 = 0xFC;
const PS2_MODEL_80: u8 = 0xF8;

impl Hardware {
    /// Whether the BIOS describes the machine (SMBIOS), which came with the Pentium
    pub fn has_smbios(&self) -> bool {
        self.modern_bios && !self.is_420zx
    }

    /// The address after the last of the memory
    pub fn memory_end(&self, memory_kb: u32) -> u32 {
        let hidden_kb = if self.is_440bx { 0 } else { 384 };
        (memory_kb + hidden_kb) * 1024
    }

    /// Whether a chip of the motherboard can answer at the port. Others than
    /// those that some machines lack are always there.
    pub fn has_port(&self, port: u16) -> bool {
        match port {
            // The 8255 of the XT is at 60h-63h, in place of the 8042.
            0x62 | 0x63 => !self.at_chips,
            0x64 | 0x70 | 0x71 | 0xA0 | 0xA1 | 0xC0..=0xDF | 0xF0 | 0xF1 => self.at_chips,
            0x92 => self.port_92,
            // Management interrupt of the chipset
            0xB2 | 0xB3 => self.modern_bios,
            0x4D0 | 0x4D1 | 0xCF8..=0xCFF => self.pci,
            _ => true,
        }
    }
}

impl MachineType {
    pub const ALL: [Self; 10] = [
        Self::Xt,
        Self::At,
        Self::Isa386,
        Self::Intel420,
        Self::Pci486,
        Self::PciPentium,
        Self::AcpiPentium,
        Self::Pentium440Fx,
        Self::Pentium440Bx,
        Self::Unrestricted,
    ];

    pub fn name(self) -> &'static str {
        match self {
            Self::Unrestricted => "Generic (no limits)",
            Self::Xt => "IBM XT (8088)",
            Self::At => "IBM AT (80286)",
            Self::Isa386 => "386 ISA",
            Self::Intel420 => "420ZX (486)",
            Self::Pci486 => "486 PCI",
            Self::PciPentium => "430VX (Pentium)",
            Self::AcpiPentium => "430TX (Pentium, ACPI)",
            Self::Pentium440Fx => "440FX (external BIOS)",
            Self::Pentium440Bx => "440BX (Pentium II and III, AGP)",
        }
    }

    /// Whether a new machine can have it. The others stay in the machines that have
    /// them.
    pub fn is_offered(self) -> bool {
        self != Self::Pci486
    }

    /// The motherboard with a processor, which only matters to
    /// [`Self::Unrestricted`]
    pub fn hardware(self, cpu: CpuModel) -> Hardware {
        let pci_board = Hardware {
            at_chips: true,
            port_92: true,
            pci: true,
            bios_extensions: true,
            // As the AT with 512 KB of 1985, which AT compatible machines give
            model: [PC_AT, 0x01],
            modern_bios: true,
            ide_dma: true,
            acpi: false,
            is_440fx: false,
            is_420zx: false,
            is_440bx: false,
        };
        match self {
            Self::Unrestricted => Hardware {
                pci: fits_pci_board(cpu),
                model: match cpu {
                    _ if is_8086_class(cpu) => [PC_XT, 0],
                    CpuModel::Intel80286 => [PC_AT, 0],
                    _ => [PS2_MODEL_80, 0],
                },
                modern_bios: false,
                ide_dma: false,
                ..pci_board
            },
            Self::Xt => Hardware {
                at_chips: false,
                port_92: false,
                pci: false,
                bios_extensions: false,
                model: [PC_XT, 0],
                modern_bios: false,
                ide_dma: false,
                acpi: false,
                is_440fx: false,
                is_420zx: false,
                is_440bx: false,
            },
            Self::At | Self::Isa386 => Hardware {
                port_92: false,
                pci: false,
                bios_extensions: false,
                modern_bios: false,
                ide_dma: false,
                ..pci_board
            },
            Self::Intel420 => Hardware {
                ide_dma: false,
                is_420zx: true,
                ..pci_board
            },
            Self::Pci486 | Self::PciPentium => pci_board,
            Self::AcpiPentium => Hardware {
                acpi: true,
                ..pci_board
            },
            Self::Pentium440Fx => Hardware {
                is_440fx: true,
                ..pci_board
            },
            Self::Pentium440Bx => Hardware {
                acpi: true,
                is_440bx: true,
                ..pci_board
            },
        }
    }

    pub fn fits_cpu(self, cpu: CpuModel) -> bool {
        let is_pentium = cpu.supports_pentium_instructions();
        match self {
            Self::Unrestricted => true,
            Self::Xt => cpu == CpuModel::Intel8088,
            Self::At => cpu == CpuModel::Intel80286,
            Self::Isa386 => cpu == CpuModel::Intel80386,
            Self::Intel420 | Self::Pci486 => fits_pci_board(cpu) && !is_pentium,
            Self::PciPentium | Self::AcpiPentium => is_pentium && !cpu.supports_p6_instructions(),
            // Made for the Pentium Pro and the Pentium II. The Pentium has no place in
            // it, but was the only choice here at first. The Pentium III is too fast
            // for its bus, and the K6-2 has another socket.
            Self::Pentium440Fx => {
                is_pentium && !cpu.supports_sse_instructions() && !cpu.supports_3dnow_instructions()
            }
            Self::Pentium440Bx => cpu.supports_p6_instructions(),
        }
    }

    /// Whether a machine that has the processor keeps it. Version 0.0.46 and
    /// 0.0.47 offered more of them.
    pub fn keeps_cpu(self, cpu: CpuModel) -> bool {
        self.fits_cpu(cpu)
            || match self {
                Self::Xt => is_8086_class(cpu),
                Self::At => cpu == CpuModel::Intel80386,
                _ => false,
            }
    }

    /// Whether a processor for the motherboard can run programs that way
    pub fn fits_processor_mode(self, mode: ProcessorMode) -> bool {
        let mut models = CpuModel::ALL.into_iter();
        models.any(|cpu| mode.fits_cpu(cpu) && self.fits_cpu(cpu))
    }

    /// Clocks that the processors for the motherboard had. `None` is the usual one of the
    /// processor.
    pub fn fits_clock(self, clock: Option<ClockSpeed>) -> bool {
        let Some(clock) = clock else { return true };
        match self {
            Self::Unrestricted => true,
            Self::Xt => (4.0..=10.0).contains(&clock.mhz()),
            Self::At => (6.0..=20.0).contains(&clock.mhz()),
            Self::Isa386 => (16.0..=40.0).contains(&clock.mhz()),
            Self::Intel420 | Self::Pci486 => (16.0..=133.0).contains(&clock.mhz()),
            Self::PciPentium | Self::AcpiPentium => (60.0..=233.0).contains(&clock.mhz()),
            Self::Pentium440Fx => (60.0..=333.0).contains(&clock.mhz()),
            Self::Pentium440Bx => (233.0..=1100.0).contains(&clock.mhz()),
        }
    }

    pub fn fits_memory(self, kb: u32) -> bool {
        const MB: u32 = 1024;
        match self {
            Self::Unrestricted => kb <= 256 * MB,
            Self::Xt => kb <= 640,
            // The 286 and the DMA controllers reach no more.
            Self::At => (512..=16 * MB).contains(&kb),
            Self::Isa386 => (MB..=16 * MB).contains(&kb),
            Self::Intel420 => (2 * MB..=128 * MB).contains(&kb),
            Self::Pci486 => (MB..=64 * MB).contains(&kb),
            Self::PciPentium => (8 * MB..=128 * MB).contains(&kb),
            Self::AcpiPentium | Self::Pentium440Fx => (16 * MB..=256 * MB).contains(&kb),
            // Whole modules
            Self::Pentium440Bx => (16 * MB..=1024 * MB).contains(&kb) && kb.is_multiple_of(16 * MB),
        }
    }

    pub fn fits_video(self, adapter: VideoAdapterType) -> bool {
        use VideoAdapterType::*;
        match self {
            Self::Unrestricted => true,
            // The SVGA adapter, the Voodoo3 and the GeForce are PCI cards.
            Self::Xt | Self::At | Self::Isa386 => !matches!(adapter, Svga | Voodoo3 | GeForce3),
            // Drivers for the last two need a Pentium.
            Self::Intel420 | Self::Pci486 => {
                !matches!(adapter, Mda | Hercules | Cga | Voodoo3 | GeForce3)
            }
            Self::PciPentium | Self::AcpiPentium | Self::Pentium440Bx => {
                matches!(adapter, Vga | Svga | Voodoo3 | GeForce3)
            }
            // Its BIOSes look for the adapter on the PCI bus.
            Self::Pentium440Fx => matches!(adapter, Svga | Voodoo3 | GeForce3),
        }
    }

    pub fn fits_accelerator(self, card: AcceleratorType) -> bool {
        // The cards are for PCI, and for a Pentium.
        card == AcceleratorType::None
            || matches!(
                self,
                Self::Unrestricted
                    | Self::PciPentium
                    | Self::AcpiPentium
                    | Self::Pentium440Fx
                    | Self::Pentium440Bx
            )
    }

    /// As [`Self::keeps_cpu`], for the 3D card
    pub fn keeps_accelerator(self, card: AcceleratorType) -> bool {
        self.fits_accelerator(card) || self == Self::Pci486
    }

    pub fn fits_mouse(self, mouse: MouseType) -> bool {
        match mouse {
            MouseType::Serial => true,
            // The BIOS functions for a PS/2 mouse need the extended data area.
            MouseType::Ps2 => !matches!(
                self,
                Self::Unrestricted | Self::Xt | Self::At | Self::Isa386
            ),
            // The chipsets with a PIIX3 or PIIX4
            MouseType::Usb => matches!(
                self,
                Self::PciPentium | Self::AcpiPentium | Self::Pentium440Fx | Self::Pentium440Bx
            ),
        }
    }

    pub fn fits_network_card(self, card: NetworkCardType) -> bool {
        match card {
            NetworkCardType::None => true,
            // The card needs a slot with 16 bits and an interrupt of the
            // second controller.
            NetworkCardType::Ne2000 => self != Self::Xt,
            NetworkCardType::Rtl8029 | NetworkCardType::Rtl8139 => self.has_pci_slots(),
        }
    }

    fn has_pci_slots(self) -> bool {
        !matches!(self, Self::Xt | Self::At | Self::Isa386)
    }

    pub fn fits_sound_card(self, card: SoundCardType) -> bool {
        match card {
            SoundCardType::None => true,
            // It needs a slot with 16 bits.
            SoundCardType::SoundBlaster16 => self != Self::Xt,
            SoundCardType::AudioPci => self.has_pci_slots(),
        }
    }

    pub fn fits_ultrasound(self, fitted: bool) -> bool {
        // It needs an interrupt of the second controller here.
        !fitted || self != Self::Xt
    }
}

/// Processors with the 20 address lines of the 8086
fn is_8086_class(cpu: CpuModel) -> bool {
    cpu.address_lines() == 20
}

fn fits_pci_board(cpu: CpuModel) -> bool {
    cpu.supports_80486_instructions()
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_virtual_processor_stands_in_for_a_pentium() {
        use emu_core::options::OptionError;
        use emu_core::System;
        for machine in MachineType::ALL {
            let is_virtual = machine.fits_processor_mode(ProcessorMode::Virtual);
            let is_new = !matches!(
                machine,
                MachineType::Xt
                    | MachineType::At
                    | MachineType::Isa386
                    | MachineType::Intel420
                    | MachineType::Pci486
            );
            assert_eq!(is_virtual, is_new, "{machine:?}");
        }
        let mut pc = crate::PcSystem::new();
        let error = pc.set_machine_option("processor_mode", "Virtual");
        assert!(matches!(error, Err(OptionError::DoesNotFit { .. })));
        pc.set_machine_option("cpu_model", "IntelPentiumIII")
            .unwrap();
        // Not every computer has a virtual machine, but the PC could have one.
        let result = pc.set_machine_option("processor_mode", "Virtual");
        assert!(matches!(result, Ok(()) | Err(OptionError::NotHere(_))));
        let clock = |pc: &crate::PcSystem| {
            let mut options = pc.machine_options().into_iter();
            options.find(|option| option.id == "cpu_speed").unwrap()
        };
        assert_eq!(clock(&pc).unused.is_empty(), result.is_err());
        // No host has the 3DNow! of the K6-2.
        let mut amd = crate::PcSystem::new();
        amd.set_machine_option("cpu_model", "AmdK62").unwrap();
        let error = amd.set_machine_option("processor_mode", "Virtual");
        assert!(matches!(error, Err(OptionError::DoesNotFit { .. })));
        // An older processor is emulated again.
        pc.set_machine_option("cpu_model", "Intel80486").unwrap();
        assert_eq!(pc.processor_mode(), ProcessorMode::Emulated);
        assert!(clock(&pc).unused.is_empty());
    }

    /// Installed systems depend on this. A changed line breaks them.
    #[test]
    fn unrestricted_machines_stay_as_they_were() {
        for cpu in CpuModel::ALL {
            let hardware = MachineType::Unrestricted.hardware(cpu);
            let (pci, model) = match cpu {
                CpuModel::Intel8086
                | CpuModel::Intel8088
                | CpuModel::Intel80186
                | CpuModel::Intel80188 => (false, 0xFE),
                CpuModel::Intel80286 => (false, 0xFC),
                CpuModel::Intel80386 => (false, 0xF8),
                _ => (true, 0xF8),
            };
            let before = Hardware {
                at_chips: true,
                port_92: true,
                pci,
                bios_extensions: true,
                model: [model, 0],
                modern_bios: false,
                ide_dma: false,
                acpi: false,
                is_440fx: false,
                is_420zx: false,
                is_440bx: false,
            };
            assert_eq!(hardware, before, "{cpu:?}");
        }
    }

    #[test]
    fn every_type_has_parts() {
        for machine in MachineType::ALL {
            assert!(CpuModel::ALL.iter().any(|c| machine.fits_cpu(*c)));
            assert!(VideoAdapterType::ALL.iter().any(|v| machine.fits_video(*v)));
            let sizes = crate::PcSystem::MEMORY_SIZES_KB;
            assert!(sizes.iter().any(|kb| machine.fits_memory(*kb)));
        }
        // The motherboards for each processor, besides the one without limits
        for cpu in CpuModel::ALL {
            let offered = MachineType::ALL.iter().filter(|m| m.is_offered());
            let types = offered.filter(|m| m.fits_cpu(cpu));
            let expected = match cpu {
                CpuModel::Intel8086 | CpuModel::Intel80186 | CpuModel::Intel80188 => 0,
                CpuModel::IntelPentiumIII => 1,
                CpuModel::IntelPentiumII | CpuModel::AmdK62 => 2,
                _ if cpu.supports_pentium_instructions() => 3,
                _ => 1,
            };
            assert_eq!(types.count(), 1 + expected, "{cpu:?}");
        }
    }

    /// What the released versions offered must still open. A changed line breaks
    /// projects. Types that came later are not here.
    #[test]
    fn released_machines_keep_their_parts() {
        use MachineType::*;
        let later = CpuModel::AmdK62;
        for cpu in CpuModel::ALL.into_iter().filter(|cpu| *cpu != later) {
            // The Pentium II came later.
            let is_pentium = matches!(cpu, CpuModel::IntelPentium | CpuModel::IntelPentiumMMX);
            let is_486 = fits_pci_board(cpu) && !cpu.supports_pentium_instructions();
            for (machine, offered) in [
                (Unrestricted, true),
                (Xt, is_8086_class(cpu)),
                (
                    At,
                    matches!(cpu, CpuModel::Intel80286 | CpuModel::Intel80386),
                ),
                (Pci486, is_486),
                (PciPentium, is_pentium),
                (AcpiPentium, is_pentium),
            ] {
                assert_eq!(machine.keeps_cpu(cpu), offered, "{machine:?} {cpu:?}");
            }
        }
        for card in [AcceleratorType::Voodoo, AcceleratorType::Voodoo2] {
            for machine in [Unrestricted, Pci486, PciPentium, AcpiPentium] {
                assert!(machine.keeps_accelerator(card), "{machine:?}");
            }
        }
        // Moving from the old AT with a 386 changes nothing for the system in it.
        let cpu = CpuModel::Intel80386;
        assert_eq!(At.hardware(cpu), Isa386.hardware(cpu));
    }
}

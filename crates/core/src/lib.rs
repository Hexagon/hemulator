//! Core emulator primitives and traits.

pub mod ac97;
pub mod apu;
pub mod arm7_bios;
pub mod ata;
pub mod atari8;
pub mod atari_input;
pub mod breakpoint_check;
pub mod breakpoints;
pub mod cassette;
pub mod cga;
pub mod code_watch;
#[cfg(any(vr4300_jit, x86_jit))]
pub mod codegen;
pub mod commodore;
pub mod cpu_6502;
pub mod cpu_65c816;
pub mod cpu_68000;
pub mod cpu_8080;
pub mod cpu_8080_common;
pub mod cpu_8086;
pub mod cpu_8086_protected;
pub mod cpu_arm7tdmi;
pub mod cpu_huc6280;
pub mod cpu_lr35902;
pub mod cpu_mips_r3000a;
pub mod cpu_sh2;
pub mod cpu_spc700;
pub mod cpu_vr4300;
pub mod cpu_z80;
pub mod crtc_6845;
pub mod data_watch;
pub mod ddc;
pub mod debug;
pub mod disasm_6502;
pub mod disasm_65c816;
pub mod disasm_68000;
pub mod disasm_8086;
pub mod disasm_arm7tdmi;
pub mod disasm_chip8;
pub mod disasm_huc6280;
pub mod disasm_lr35902;
pub mod disasm_mips_r3000a;
pub mod disasm_mips_r4300i;
pub mod disasm_sh2;
pub mod disasm_z80;
pub mod disk_storage;
pub mod dma_8237;
pub mod dp8390;
pub mod eeprom_24c;
pub mod eeprom_93c;
pub mod emulation;
pub mod es1371;
pub mod fat;
pub mod fdc_82077;
pub mod flash_28f;
pub mod flash_29f0x0;
pub mod floppy;
pub mod fw_cfg;
pub mod game_port;
pub mod graphics;
pub mod gte;
pub mod huc6202;
pub mod huc6260;
pub mod huc6270;
pub mod i82574;
pub mod instruction_tracer;
pub mod interrupts_6502;
pub mod io_apic;
pub mod kbc_8042;
pub mod key_matrix;
pub mod logging;
pub mod mda;
pub mod media;
pub mod midi;
pub mod modem;
pub mod mos_6520;
pub mod mos_6522;
pub mod mos_6526;
pub mod mos_6532;
pub mod mos_8726;
pub mod msix;
pub mod ne2000;
pub mod net;
pub mod nvme;
pub mod optical;
pub mod options;
pub mod parallel_port;
pub mod pci;
pub mod pci_device;
pub mod pic_8259;
pub mod piix4_power;
pub mod piix4_smbus;
pub mod pit_8254;
pub mod pixel_aspect;
pub mod ppi_8255;
pub mod ppu;
pub mod printer;
pub mod printer_port_sound;
pub mod ps2_mouse;
pub mod renderer;
pub mod rolling_ball;
pub mod rtc_joybus;
pub mod rtc_mc146818;
pub mod rtc_rp5c01;
pub mod rtc_seiko;
pub mod rtl8029;
pub mod rtl8139;
pub mod save_key;
pub mod serde_state;
pub mod serial_mouse;
pub mod sound_blaster;
pub mod sound_check;
pub mod state_check;
pub mod superfx;
pub mod tms9918a;
pub mod uart_8250;
pub mod ultrasound;
pub mod usb;
pub mod v9938;
pub mod vga;
pub mod voodoo;
pub mod wd2793;
pub mod x87;
pub mod types {
    use serde::{Deserialize, Serialize};

    #[derive(Debug, Clone, Serialize, Deserialize)]
    pub struct Frame {
        pub width: u32,
        pub height: u32,
        #[serde(with = "crate::serde_state::blob")]
        pub pixels: Vec<u32>,
    }

    impl Frame {
        pub fn new(width: u32, height: u32) -> Self {
            Self {
                width,
                height,
                pixels: vec![0; (width * height) as usize],
            }
        }
    }

    pub type AudioSample = i16;
}

use serde_json::Value;
use std::borrow::Cow;

/// A CPU-like component that can be stepped; returns cycles consumed.
pub trait Cpu {
    fn reset(&mut self);
    fn step(&mut self) -> u32;
}

/// What a mount point is for. Every system declares it, since it decides what
/// is packed with a project.
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum MountKind {
    /// A ROM of the machine itself, such as a BIOS
    Firmware,
    /// A cartridge or program, which the system does not write to
    Game,
    /// A disk or tape that the system can write to
    Disk,
    /// A CD-ROM or similar, which can consist of several files
    Disc,
    /// Battery RAM or a memory card
    Save,
}

/// Description of a mount point (media slot) that a system supports
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct MountPointInfo {
    /// Unique identifier for this mount point (e.g., "Cartridge", "BIOS", "Floppy1")
    pub id: String,
    /// User-friendly name for display (e.g., "Cartridge Slot", "BIOS ROM")
    pub name: String,
    /// File extensions accepted by this mount point (e.g., ["nes", "unf"])
    pub extensions: Vec<String>,
    /// Whether this mount point is required for the system to function
    pub required: bool,
    /// What it is for
    pub kind: MountKind,
}

/// A high-level System trait tying components together.
pub trait System {
    type Error: std::error::Error + Send + Sync + 'static;

    /// Reset to initial power-on state
    fn reset(&mut self);

    /// Emulate until a frame is produced and return a framebuffer.
    fn step_frame(&mut self) -> Result<types::Frame, Self::Error>;

    /// How many frames of [`Self::step_frame`] there are in a second, computed
    /// from the clocks of the system. The speed of the emulation and the number
    /// of samples per frame follow from it.
    fn frame_rate_hz(&self) -> f64 {
        apu::TimingMode::Ntsc.frame_rate_hz()
    }

    /// Emulated time in seconds that the last [`Self::step_frame`] took. It
    /// differs from the frame rate on systems where the program decides how
    /// long a frame is. The caller waits this long, and takes the samples of
    /// this time.
    fn last_frame_seconds(&self) -> f64 {
        1.0 / self.frame_rate_hz()
    }

    /// Width of a pixel of `frame` divided by its height, on the screen that
    /// the system was made for. See [`pixel_aspect`].
    fn pixel_aspect(&self, _frame: &types::Frame) -> f64 {
        1.0
    }

    /// Return a JSON-serializable save state for debugging.
    /// Note: Save states should NOT include ROM/cartridge data.
    /// Only save emulator state (CPU, RAM, PPU state, etc.)
    fn save_state(&self) -> Value;

    /// Load a JSON save state.
    /// Returns error if the state is incompatible or requires different mounted media.
    fn load_state(&mut self, v: &Value) -> Result<(), serde_json::Error>;

    /// Check if this system supports save/load state functionality
    fn supports_save_states(&self) -> bool {
        false // Default: no save state support
    }

    /// Settings of the machine that the user can choose, see [`options`]
    fn machine_options(&self) -> Vec<options::MachineOption> {
        Vec::new()
    }

    /// Change one of [`Self::machine_options`]. If the value is another than
    /// before, the machine may restart; its media stay.
    fn set_machine_option(&mut self, id: &str, _value: &str) -> Result<(), options::OptionError> {
        Err(options::OptionError::unknown_option(id))
    }

    /// Get the list of mount points this system supports
    fn mount_points(&self) -> Vec<MountPointInfo>;

    /// Load media into a specific mount point
    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Self::Error>;

    /// Unload media from a specific mount point
    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Self::Error>;

    /// Check if a mount point has media loaded
    fn is_mounted(&self, mount_point_id: &str) -> bool;

    /// Contents of writable media (e.g. a disk image) that the guest has written
    /// to since it was mounted or last saved, so the frontend can persist it.
    /// Default: `None` (no writable media).
    fn modified_media(&self, _mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        None
    }

    /// Mount point for the save file of the inserted game, if it can save to RAM
    /// that a battery keeps. The frontend should mount the file before the game
    /// runs, with no data when there is none yet.
    fn save_ram_mount(&self) -> Option<&'static str> {
        None
    }

    /// The parts of [`Self::modified_media`] that have changed. `None` when that is
    /// not known, so the frontend saves all of it.
    fn modified_ranges(&self, _mount_point_id: &str) -> Option<Vec<std::ops::Range<usize>>> {
        None
    }

    /// Mark writable media as saved after the frontend has persisted it.
    fn mark_media_saved(&mut self, _mount_point_id: &str) {}

    /// Get the debugger interface for this system (if available)
    /// Default implementation returns None (no debug support)
    fn debugger(&self) -> Option<&dyn debug::Debugger> {
        None
    }

    /// Get the total number of CPU cycles executed since reset
    /// Default implementation returns 0 (not tracking cycles)
    fn get_total_cycles(&self) -> u64 {
        0
    }

    /// How each component of this system is emulated (LLE/HLE, interpreter
    /// or JIT), for display in the frontend. Reflects the current state,
    /// e.g. whether a real BIOS is mounted or a recompiler is active.
    fn emulation_info(&self) -> emulation::EmulationInfo;
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn frame_initialization() {
        let f = types::Frame::new(10, 10);
        assert_eq!(f.pixels.len(), 100);
        assert_eq!(f.width, 10);
        assert_eq!(f.height, 10);
    }

    struct MockSystem;

    impl System for MockSystem {
        type Error = std::convert::Infallible;

        fn reset(&mut self) {}

        fn step_frame(&mut self) -> Result<types::Frame, Self::Error> {
            Ok(types::Frame::new(2, 2))
        }

        fn save_state(&self) -> serde_json::Value {
            serde_json::json!({"mock": true, "version": 1})
        }

        fn load_state(&mut self, _v: &serde_json::Value) -> Result<(), serde_json::Error> {
            Ok(())
        }

        fn mount_points(&self) -> Vec<MountPointInfo> {
            vec![MountPointInfo {
                id: "test".to_string(),
                name: "Test Slot".to_string(),
                extensions: vec!["bin".to_string()],
                required: false,
                kind: MountKind::Game,
            }]
        }

        fn mount(&mut self, _mount_point_id: &str, _data: &[u8]) -> Result<(), Self::Error> {
            Ok(())
        }

        fn unmount(&mut self, _mount_point_id: &str) -> Result<(), Self::Error> {
            Ok(())
        }

        fn emulation_info(&self) -> crate::emulation::EmulationInfo {
            crate::emulation::EmulationInfo::default()
        }

        fn is_mounted(&self, _mount_point_id: &str) -> bool {
            false
        }
    }

    #[test]
    fn mock_system_save_load_roundtrip() {
        let sys = MockSystem;
        let v = sys.save_state();
        let s = serde_json::to_string(&v).expect("serialize");
        let v2: serde_json::Value = serde_json::from_str(&s).expect("deserialize");
        let mut sys2 = MockSystem;
        assert!(sys2.load_state(&v2).is_ok());
    }

    #[test]
    fn test_mount_point_info() {
        let mp = MountPointInfo {
            id: "Cartridge".to_string(),
            name: "Cartridge Slot".to_string(),
            extensions: vec!["nes".to_string(), "unf".to_string()],
            required: true,
            kind: MountKind::Game,
        };

        assert_eq!(mp.id, "Cartridge");
        assert_eq!(mp.name, "Cartridge Slot");
        assert_eq!(mp.extensions.len(), 2);
        assert!(mp.required);
    }

    #[test]
    fn test_system_mount_points() {
        let sys = MockSystem;
        let mount_points = sys.mount_points();

        assert_eq!(mount_points.len(), 1);
        assert_eq!(mount_points[0].id, "test");
        assert_eq!(mount_points[0].name, "Test Slot");
        assert!(!mount_points[0].required);
    }

    #[test]
    fn test_system_supports_save_states() {
        let sys = MockSystem;
        // Default implementation returns false
        assert!(!sys.supports_save_states());
    }

    #[test]
    fn test_system_mount_operations() {
        let mut sys = MockSystem;

        // Initially not mounted
        assert!(!sys.is_mounted("test"));

        // Mount should succeed
        assert!(sys.mount("test", &[1, 2, 3]).is_ok());

        // Unmount should succeed
        assert!(sys.unmount("test").is_ok());
    }
}

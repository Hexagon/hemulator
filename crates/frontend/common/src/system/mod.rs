//! The emulated systems as the frontend sees them.
//!
//! [`Machine`] is what the frontend can do with any of them. The part that the
//! systems themselves define comes from [`emu_core::System`] through
//! [`AnySystem`]. The rest is how the frontend shows and controls each system,
//! with one file per system in this folder.

use crate::input::{PadState, VirtualButton};
use crate::rom_detect::SystemType;
use crate::settings::Settings;
use emu_core::breakpoints::{Breakpoint, BreakpointManager, BreakpointType};
use emu_core::instruction_tracer::InstructionTracer;
use emu_core::options::{MachineOption, OptionError};
use emu_core::{types::Frame, MountPointInfo, System};
use std::borrow::Cow;
use std::error::Error;
use std::ops::{BitOr, Deref, DerefMut, Range};
use std::path::Path;

/// The methods that most systems have under the same names
macro_rules! common_parts {
    () => {
        fn audio_samples(&mut self, count: usize) -> Vec<i16> {
            self.get_audio_samples(count)
        }

        fn breakpoint_manager(&self, _: usize) -> &emu_core::breakpoints::BreakpointManager {
            self.get_breakpoint_manager()
        }

        fn breakpoint_manager_mut(
            &mut self,
            _: usize,
        ) -> &mut emu_core::breakpoints::BreakpointManager {
            self.breakpoint_manager_mut()
        }

        fn instruction_tracer(&self) -> Option<&emu_core::instruction_tracer::InstructionTracer> {
            Some(self.get_instruction_tracer())
        }

        fn instruction_tracers_mut(
            &mut self,
        ) -> Vec<&mut emu_core::instruction_tracer::InstructionTracer> {
            vec![self.get_instruction_tracer_mut()]
        }
    };
}

mod atari2600;
mod atari5200;
mod atari7800;
mod atari800;
mod c64;
mod chip8;
mod colecovision;
mod gameandwatch;
mod gb;
mod gba;
mod megadrive;
mod msx;
mod n64;
mod nds;
mod nes;
mod pc;
mod pc64;
mod pcengine;
mod ps1;
mod saturn;
mod sg1000;
mod sms;
mod snes;
mod starling;

/// [`System`] with one type of error, so that all systems can be used alike. See
/// there for the methods.
pub trait AnySystem {
    fn reset(&mut self);
    fn step_frame(&mut self) -> Result<Frame, Box<dyn Error>>;
    fn frame_rate_hz(&self) -> f64;
    fn last_frame_seconds(&self) -> f64;
    fn pixel_aspect(&self, frame: &Frame) -> f64;
    fn save_state(&self) -> serde_json::Value;
    fn load_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error>;
    fn supports_save_states(&self) -> bool;
    fn machine_options(&self) -> Vec<MachineOption>;
    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError>;
    fn mount_points(&self) -> Vec<MountPointInfo>;
    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Box<dyn Error>>;
    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Box<dyn Error>>;
    fn is_mounted(&self, mount_point_id: &str) -> bool;
    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>>;
    fn save_ram_mount(&self) -> Option<&'static str>;
    fn modified_ranges(&self, mount_point_id: &str) -> Option<Vec<Range<usize>>>;
    fn mark_media_saved(&mut self, mount_point_id: &str);
    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger>;
    fn get_total_cycles(&self) -> u64;
    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo;
}

impl<T: System> AnySystem for T {
    fn reset(&mut self) {
        System::reset(self)
    }

    fn step_frame(&mut self) -> Result<Frame, Box<dyn Error>> {
        Ok(System::step_frame(self)?)
    }

    fn frame_rate_hz(&self) -> f64 {
        System::frame_rate_hz(self)
    }

    fn last_frame_seconds(&self) -> f64 {
        System::last_frame_seconds(self)
    }

    fn pixel_aspect(&self, frame: &Frame) -> f64 {
        System::pixel_aspect(self, frame)
    }

    fn save_state(&self) -> serde_json::Value {
        System::save_state(self)
    }

    fn load_state(&mut self, state: &serde_json::Value) -> Result<(), serde_json::Error> {
        System::load_state(self, state)
    }

    fn supports_save_states(&self) -> bool {
        System::supports_save_states(self)
    }

    fn machine_options(&self) -> Vec<MachineOption> {
        System::machine_options(self)
    }

    fn set_machine_option(&mut self, id: &str, value: &str) -> Result<(), OptionError> {
        System::set_machine_option(self, id, value)
    }

    fn mount_points(&self) -> Vec<MountPointInfo> {
        System::mount_points(self)
    }

    fn mount(&mut self, mount_point_id: &str, data: &[u8]) -> Result<(), Box<dyn Error>> {
        Ok(System::mount(self, mount_point_id, data)?)
    }

    fn unmount(&mut self, mount_point_id: &str) -> Result<(), Box<dyn Error>> {
        Ok(System::unmount(self, mount_point_id)?)
    }

    fn is_mounted(&self, mount_point_id: &str) -> bool {
        System::is_mounted(self, mount_point_id)
    }

    fn modified_media(&self, mount_point_id: &str) -> Option<Cow<'_, [u8]>> {
        System::modified_media(self, mount_point_id)
    }

    fn save_ram_mount(&self) -> Option<&'static str> {
        System::save_ram_mount(self)
    }

    fn modified_ranges(&self, mount_point_id: &str) -> Option<Vec<Range<usize>>> {
        System::modified_ranges(self, mount_point_id)
    }

    fn mark_media_saved(&mut self, mount_point_id: &str) {
        System::mark_media_saved(self, mount_point_id)
    }

    fn debugger(&self) -> Option<&dyn emu_core::debug::Debugger> {
        System::debugger(self)
    }

    fn get_total_cycles(&self) -> u64 {
        System::get_total_cycles(self)
    }

    fn emulation_info(&self) -> emu_core::emulation::EmulationInfo {
        System::emulation_info(self)
    }
}

/// An emulated system in the frontend
pub trait Machine: AnySystem {
    fn system_type(&self) -> SystemType;

    /// Size of the picture before the first frame
    fn resolution(&self) -> (usize, usize);

    /// Clock of the main processor in MHz, for display
    fn cpu_mhz(&self) -> f64;

    /// Number of controller ports the frontend feeds
    fn controller_ports(&self) -> usize;

    /// Feed a virtual controller to emulated controller port `port`.
    /// `connected` tells systems that detect controllers (N64) whether a
    /// controller is plugged into that port.
    fn set_pad(&mut self, port: usize, pad: &PadState, connected: bool);

    /// How strongly the controller in `port` shakes now: its slow and its fast motor
    fn rumble(&self, _port: usize) -> [u16; 2] {
        [0; 2]
    }

    fn audio_samples(&mut self, count: usize) -> Vec<i16>;

    /// The breakpoints of a processor, by its place in `processors`
    fn breakpoint_manager(&self, processor: usize) -> &BreakpointManager;

    /// The breakpoints of a processor, to change them
    fn breakpoint_manager_mut(&mut self, processor: usize) -> &mut BreakpointManager;

    /// The instruction tracer for dumping the trace to a file
    fn instruction_tracer(&self) -> Option<&InstructionTracer>;

    /// The instruction tracers, one for each processor
    fn instruction_tracers_mut(&mut self) -> Vec<&mut InstructionTracer>;

    /// Mount media that was read from `path`, which can be in a zip archive.
    /// Disc images for systems with a CD drive are opened by path (CUE sheets reference other files and
    /// large images are read lazily); everything else goes through `mount`.
    fn mount_file(
        &mut self,
        mount_point_id: &str,
        data: &[u8],
        _path: &Path,
    ) -> Result<(), Box<dyn Error>> {
        self.mount(mount_point_id, data)
    }

    /// Whether the system has a keyboard that gets every key press. Shortcuts of the
    /// emulator then need the host key.
    fn has_keyboard(&self) -> bool {
        false
    }

    /// Whether a program turned the machine off
    fn is_off(&self) -> bool {
        false
    }

    /// Whether the picture may have noise that is another one each time, although the program
    /// shows the same. Somebody who sends the picture over a network wants none.
    fn set_picture_noise(&mut self, _on: bool) {}

    /// Choose the processor that the debugger shows
    fn select_processor(&mut self, _processor: usize) {}

    /// Update what the screen says about the media before the machine starts (PC)
    fn update_post_screen(&mut self) {}
}

impl dyn Machine {
    pub fn system_name(&self) -> &'static str {
        self.system_type().id()
    }

    /// Name for the user
    pub fn display_name(&self) -> &'static str {
        self.system_type().name()
    }

    /// Check if all required mount points have media loaded
    pub fn has_required_mounts(&self) -> bool {
        let mounts = self.mount_points().into_iter();
        mounts
            .filter(|mount| mount.required)
            .all(|mount| self.is_mounted(&mount.id))
    }

    /// Names of the processors that the debugger can show, if there are several
    pub fn processors(&self) -> &'static [&'static str] {
        self.debugger()
            .map_or(&[], |debugger| debugger.processors())
    }

    /// The one of them that it shows
    pub fn processor(&self) -> usize {
        self.debugger().map_or(0, |debugger| debugger.processor())
    }

    /// The breakpoint that stopped the last frame before its end, as text: "the
    /// breakpoint at $8000", or "$8000, after a write to $0200". With several
    /// processors, "ARM7: " and so on goes first.
    pub fn check_breakpoint(&self) -> Option<String> {
        // The debugger shows the processor that stopped
        let manager = self.breakpoint_manager(self.processor());
        let pc = manager.stopped_at()?;
        let processor = self.processors().get(self.processor());
        let processor = processor.map_or(String::new(), |name| format!("{name}: "));
        let stop = match manager.stopped_by() {
            None => format!("the breakpoint at ${pc:04X}"),
            Some(data) => {
                let access = match data.breakpoint_type {
                    BreakpointType::Write => "write to",
                    _ => "read from",
                };
                format!("${pc:04X}, after a {access} ${:04X}", data.address)
            }
        };
        Some(processor + &stop)
    }

    /// All breakpoints, with their processors
    pub fn get_breakpoints(&self) -> Vec<(usize, Breakpoint)> {
        let processors = 0..self.processors().len().max(1);
        let of = |processor| self.breakpoint_manager(processor).get_all();
        processors
            .flat_map(|processor| of(processor).into_iter().map(move |bp| (processor, bp)))
            .collect()
    }
}

/// The bits in `map` whose buttons are pressed
fn pressed_bits<T: Copy + Default + BitOr<Output = T>>(
    pad: &PadState,
    map: &[(VirtualButton, T)],
) -> T {
    map.iter()
        .filter(|(button, _)| pad.pressed(*button))
        .fold(T::default(), |all, (_, bit)| all | *bit)
}

/// Defines [`EmulatorSystem`]: a machine of a known type, for what only one
/// system has. Everything else goes through [`Machine`].
macro_rules! systems {
    ($($variant:ident($system:ty),)*) => {
        // Box large variants to prevent stack overflow
        #[allow(clippy::upper_case_acronyms)]
        pub enum EmulatorSystem {
            $($variant(Box<$system>),)*
        }

        impl Deref for EmulatorSystem {
            type Target = dyn Machine;

            fn deref(&self) -> &Self::Target {
                match self {
                    $(Self::$variant(system) => system.as_ref(),)*
                }
            }
        }

        impl DerefMut for EmulatorSystem {
            fn deref_mut(&mut self) -> &mut Self::Target {
                match self {
                    $(Self::$variant(system) => system.as_mut(),)*
                }
            }
        }
    };
}

systems! {
    NES(emu_nes::NesSystem),
    GameBoy(emu_gb::GbSystem),
    GBA(hemu_gba::GbaSystem),
    Atari2600(emu_atari2600::Atari2600System),
    PC(emu_pc::PcSystem),
    PC64(emu_pc64::Pc64System),
    SNES(emu_snes::SnesSystem),
    N64(emu_n64::N64System),
    SMS(emu_sms::SmsSystem),
    Chip8(emu_chip8::Chip8System),
    ColecoVision(emu_colecovision::ColecoVisionSystem),
    SG1000(emu_sg1000::Sg1000System),
    MSX(emu_msx::MsxSystem),
    PS1(emu_ps1::Ps1System),
    Saturn(emu_saturn::SaturnSystem),
    GameAndWatch(emu_gameandwatch::GameAndWatchSystem),
    NDS(emu_nds::NdsSystem),
    Atari5200(emu_atari5200::Atari5200System),
    Atari800(emu_atari800::Atari800System),
    Atari7800(emu_atari7800::Atari7800System),
    MegaDrive(emu_megadrive::MegaDriveSystem),
    PcEngine(emu_pcengine::PcEngineSystem),
    C64(emu_c64::C64System),
    Starling(emu_starling::StarlingSystem),
}

/// Create a system without media.
pub fn create_system(system: SystemType, settings: &Settings) -> EmulatorSystem {
    use emu_msx::MsxSystem;
    use emu_sg1000::{Model, Sg1000System};
    let mut sys = match system {
        SystemType::NES => EmulatorSystem::NES(Box::default()),
        SystemType::GameBoy => EmulatorSystem::GameBoy(Box::new(emu_gb::GbSystem::new())),
        SystemType::GBA => EmulatorSystem::GBA(Box::new(hemu_gba::GbaSystem::new())),
        SystemType::Atari2600 => {
            EmulatorSystem::Atari2600(Box::new(emu_atari2600::Atari2600System::new()))
        }
        SystemType::PC => EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new())),
        SystemType::PC64 => EmulatorSystem::PC64(Box::new(emu_pc64::Pc64System::new())),
        SystemType::SNES => EmulatorSystem::SNES(Box::new(emu_snes::SnesSystem::new())),
        SystemType::N64 => EmulatorSystem::N64(Box::new(n64::create(settings))),
        SystemType::SMS => EmulatorSystem::SMS(Box::new(emu_sms::SmsSystem::new())),
        SystemType::GameGear => EmulatorSystem::SMS(Box::new(emu_sms::SmsSystem::new_game_gear())),
        SystemType::Chip8 => EmulatorSystem::Chip8(Box::new(emu_chip8::Chip8System::new())),
        SystemType::ColecoVision => {
            EmulatorSystem::ColecoVision(Box::new(emu_colecovision::ColecoVisionSystem::new()))
        }
        SystemType::SG1000 => {
            EmulatorSystem::SG1000(Box::new(Sg1000System::with_model(Model::Sg1000)))
        }
        SystemType::SC3000 => {
            EmulatorSystem::SG1000(Box::new(Sg1000System::with_model(Model::Sc3000)))
        }
        SystemType::MSX => EmulatorSystem::MSX(Box::new(MsxSystem::new(emu_msx::Model::Msx))),
        SystemType::MSX2 => EmulatorSystem::MSX(Box::new(MsxSystem::new(emu_msx::Model::Msx2))),
        SystemType::PS1 => EmulatorSystem::PS1(Box::new(emu_ps1::Ps1System::new())),
        SystemType::Saturn => {
            let mut sys = emu_saturn::SaturnSystem::new();
            let now = chrono::Local::now();
            sys.set_clock(now.timestamp() + i64::from(now.offset().local_minus_utc()));
            EmulatorSystem::Saturn(Box::new(sys))
        }
        SystemType::GameAndWatch => {
            EmulatorSystem::GameAndWatch(Box::new(emu_gameandwatch::GameAndWatchSystem::new()))
        }
        SystemType::NDS => EmulatorSystem::NDS(Box::new(emu_nds::NdsSystem::new())),
        SystemType::Atari5200 => {
            EmulatorSystem::Atari5200(Box::new(emu_atari5200::Atari5200System::new()))
        }
        SystemType::Atari800 => {
            EmulatorSystem::Atari800(Box::new(emu_atari800::Atari800System::new()))
        }
        SystemType::Atari7800 => {
            EmulatorSystem::Atari7800(Box::new(emu_atari7800::Atari7800System::new()))
        }
        SystemType::MegaDrive => {
            EmulatorSystem::MegaDrive(Box::new(emu_megadrive::MegaDriveSystem::new()))
        }
        SystemType::PcEngine => {
            EmulatorSystem::PcEngine(Box::new(emu_pcengine::PcEngineSystem::new()))
        }
        SystemType::C64 => EmulatorSystem::C64(Box::new(emu_c64::C64System::new())),
        SystemType::Starling => EmulatorSystem::Starling(Box::default()),
    };
    crate::machine::restore(&mut sys, settings);
    sys
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Proportions of the whole picture, which is how one notices an error
    #[test]
    fn systems_have_the_pixels_of_their_screens() {
        use SystemType as S;
        for (system, width, height, expected) in [
            (S::NES, 256, 240, 8.0 / 7.0),
            (S::SNES, 256, 224, 8.0 / 7.0),
            (S::SNES, 512, 224, 4.0 / 7.0),
            (S::SMS, 256, 192, 8.0 / 7.0),
            (S::ColecoVision, 256, 192, 8.0 / 7.0),
            (S::SG1000, 256, 192, 8.0 / 7.0),
            (S::MSX, 272, 240, 8.0 / 7.0),
            (S::MSX2, 544, 240, 4.0 / 7.0),
            (S::MSX2, 544, 480, 8.0 / 7.0),
            (S::MegaDrive, 320, 224, 32.0 / 35.0),
            (S::MegaDrive, 256, 224, 8.0 / 7.0),
            (S::MegaDrive, 320, 448, 64.0 / 35.0),
            (S::PcEngine, 256, 224, 8.0 / 7.0),
            (S::PcEngine, 512, 224, 4.0 / 7.0),
            (S::Atari2600, 320, 228, 6.0 / 7.0),
            (S::Atari5200, 336, 240, 6.0 / 7.0),
            (S::Atari800, 336, 240, 6.0 / 7.0),
            (S::Atari7800, 320, 240, 6.0 / 7.0),
            (S::PC, 320, 200, 5.0 / 6.0),
            (S::PC, 720, 400, 20.0 / 27.0),
            (S::PC, 640, 480, 1.0),
            (S::GameBoy, 160, 144, 1.0),
            (S::GBA, 240, 160, 1.0),
            (S::N64, 640, 480, 1.0),
        ] {
            let sys = create_system(system, &Settings::default());
            let aspect = sys.pixel_aspect(&Frame::new(width, height));
            assert!(
                (aspect - expected).abs() < 0.002,
                "{} {width}x{height}: {aspect}, not {expected}",
                system.name()
            );
        }
        // Their first model or mode decides here
        for system in [S::C64, S::PS1, S::Saturn] {
            let sys = create_system(system, &Settings::default());
            let aspect = sys.pixel_aspect(&Frame::new(320, 240));
            assert!((0.74..1.12).contains(&aspect), "{}", system.name());
        }
    }
    /// Systems run without a window, and are what they were created as
    #[test]
    fn every_system_runs_as_itself() {
        for system in SystemType::ALL {
            let mut sys = create_system(system, &Settings::default());
            assert_eq!(sys.system_type(), system);
            assert!(sys.debugger().is_some(), "{}", system.name());
            assert!(sys.controller_ports() > 0);
            for port in 0..sys.controller_ports() {
                sys.set_pad(port, &PadState::default(), true);
            }
            // This one is a virtual machine, which not every computer has.
            let runs = system != SystemType::PC64;
            if runs && sys.has_required_mounts() {
                let frame = sys.step_frame().unwrap();
                assert!(!frame.pixels.is_empty(), "{}", system.name());
                sys.audio_samples(100);
            }
        }
    }
}

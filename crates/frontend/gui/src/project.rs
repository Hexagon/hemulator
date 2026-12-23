//! Opening and saving projects: from a [`HemuProject`] to a running system and
//! back. Every way to open a project (menu, recent files, command line) goes
//! through [`open`], and every system works the same way.

use crate::hemu_project::{absolute, relative_path, DisplaySettings, HemuProject, VERSION};
use crate::rom_detect::SystemType;
use crate::save_state::GameSaves;
use crate::settings::Settings;
use crate::{c64, create_system, EmulatorSystem, RuntimeState};
use emu_core::cpu_8086::CpuModel;
use emu_pc::{BootPriority, PcSystem, VideoAdapter};
use serde::{de::DeserializeOwned, Deserialize, Serialize};
use std::fs;
use std::path::Path;

/// Mount points for the game itself. Save states belong to the first of them
/// that is used.
const GAME_MOUNTS: [&str; 5] = ["cartridge", "program", "disc", "disk", "tape"];

/// A project that has been opened
pub struct Opened {
    pub sys: EmulatorSystem,
    pub runtime_state: RuntimeState,
    pub rom_hash: Option<String>,
    pub display: Option<DisplaySettings>,
    /// What could not be restored, for the user
    pub problems: Vec<String>,
}

/// Build the system of a project and insert its media. Missing files and
/// unknown settings are reported in [`Opened::problems`]; the project opens
/// without them.
pub fn open(path: &Path, settings: &Settings, gl: Option<glow::Context>) -> Result<Opened, String> {
    let path = absolute(path);
    let project = HemuProject::load(&path).map_err(|e| e.to_string())?;
    let mut problems = Vec::new();
    if project.version > VERSION {
        problems.push("Made by a newer version of Hemulator, some settings may be missing".into());
    }

    let mut runtime_state = RuntimeState::new();
    let system = SystemType::from_name(&project.system)
        .ok_or_else(|| format!("Unknown system: {}", project.system))?;
    let mut sys = match system {
        SystemType::PC => EmulatorSystem::PC(Box::new(create_pc(&project, &mut problems))),
        _ => create_system(system, settings, gl),
    };
    if let Some(machine) = &project.machine {
        let result = apply_machine(machine, &mut sys, &mut runtime_state.c64_input);
        if let Err(e) = result {
            problems.push(format!("Machine settings not used ({e})"));
        }
    }

    let rom_hash = mount_files(
        &project,
        path.parent().unwrap_or(Path::new(".")),
        &mut sys,
        &mut runtime_state,
        &mut problems,
    );
    sys.update_post_screen();
    runtime_state.input_override = project.input;
    runtime_state.display_filter = project.display.as_ref().map(|d| d.display_filter);
    runtime_state.current_project_path = Some(path);
    Ok(Opened {
        sys,
        runtime_state,
        rom_hash,
        display: project.display,
        problems,
    })
}

/// Describe the running system as a project that is saved in `dir`.
pub fn capture(
    sys: &EmulatorSystem,
    runtime_state: &RuntimeState,
    settings: &Settings,
    window: (usize, usize),
    dir: &Path,
) -> HemuProject {
    let mut project = HemuProject::new(sys.system_name());
    project.display = Some(DisplaySettings {
        window_width: window.0,
        window_height: window.1,
        display_filter: runtime_state.display_filter(settings),
    });
    project.input = runtime_state.input_override.clone();
    // Files that were missing stay in the project, unless something else is
    // in their place.
    let missing = runtime_state.missing_mounts.iter();
    for (id, file) in missing.chain(&runtime_state.current_mounts) {
        // Files that Hemulator keeps for each game are found without a project.
        if !is_own_save(file) {
            let file = relative_path(Path::new(file), dir);
            project.mounts.insert(id.clone(), file);
        }
    }
    if let EmulatorSystem::PC(pc) = sys {
        project.boot_priority = Some(name_of(&pc.boot_priority()));
        project.cpu_model = Some(name_of(&pc.cpu_model()));
        project.memory_kb = Some(pc.memory_kb());
        let video = pc.video_adapter_name();
        let video = ["VGA", "EGA"].into_iter().find(|v| video.contains(v));
        project.video_mode = Some(video.unwrap_or("CGA").to_string());
    }
    project.machine = machine(sys, runtime_state.c64_input);
    project
}

/// A save file that belongs to a game and not to a project
pub fn is_own_save(file: &str) -> bool {
    Path::new(file).starts_with(GameSaves::saves_dir())
}

/// Insert the media. Returns the hash of the game.
fn mount_files(
    project: &HemuProject,
    dir: &Path,
    sys: &mut EmulatorSystem,
    runtime_state: &mut RuntimeState,
    problems: &mut Vec<String>,
) -> Option<String> {
    let mut mounts: Vec<_> = project.mounts.iter().collect();
    mounts.sort_by_key(|(id, _)| mount_order(id));
    let mut game: Option<(usize, String)> = None;
    for (id, file) in mounts {
        let path = absolute(&dir.join(file));
        let path_str = path.to_string_lossy().into_owned();
        let mounted = fs::read(&path).map_err(|e| e.to_string()).and_then(|data| {
            sys.mount_file(id, &data, &path)
                .map_err(|e| e.to_string())?;
            Ok(data)
        });
        match mounted {
            Ok(data) => {
                runtime_state.set_mount(id.clone(), path_str);
                if let Some(rank) = game_mount(id) {
                    if game.as_ref().is_none_or(|(other, _)| rank < *other) {
                        game = Some((rank, GameSaves::rom_hash(&data)));
                    }
                }
            }
            Err(e) => {
                problems.push(format!("{id} not mounted: {path_str} ({e})"));
                runtime_state.missing_mounts.insert(id.clone(), path_str);
            }
        }
    }
    let hash = game.map(|(_, hash)| hash);
    if let EmulatorSystem::N64(n64) = sys {
        // A pak of the project is not replaced by the one of the game.
        if runtime_state
            .get_mount(emu_n64::CONTROLLER_PAK1_MOUNT)
            .is_some()
        {
            n64.set_controller_pak_tag(hash.clone());
        }
    }
    hash
}

/// Rank of a mount point among those for the game itself
pub fn game_mount(id: &str) -> Option<usize> {
    GAME_MOUNTS.iter().position(|m| m.eq_ignore_ascii_case(id))
}

/// ROMs of the machine first, then the game, then what the game saves to:
/// a new cartridge comes with its own RAM.
fn mount_order(id: &str) -> usize {
    match id {
        "SaveRam" | emu_n64::CONTROLLER_PAK1_MOUNT => 2,
        _ if game_mount(id).is_some() => 1,
        _ => 0,
    }
}

fn create_pc(project: &HemuProject, problems: &mut Vec<String>) -> PcSystem {
    let cpu: CpuModel = named("CPU", &project.cpu_model, problems);
    let priority: BootPriority = named("boot priority", &project.boot_priority, problems);
    let video: Box<dyn VideoAdapter> = match project.video_mode.as_deref() {
        Some("VGA") => Box::new(emu_pc::SoftwareVgaAdapter::new()),
        Some("EGA") => Box::new(emu_pc::SoftwareEgaAdapter::new()),
        Some("CGA") | None => Box::new(emu_pc::SoftwareCgaAdapter::new()),
        Some(other) => {
            problems.push(format!("Unknown video mode {other}, using CGA"));
            Box::new(emu_pc::SoftwareCgaAdapter::new())
        }
    };
    let mut pc = PcSystem::with_config(cpu, project.memory_kb.unwrap_or(640), video);
    pc.set_boot_priority(priority);
    pc
}

/// The value with the given name, or the default
fn named<T: DeserializeOwned + Serialize + Default>(
    what: &str,
    name: &Option<String>,
    problems: &mut Vec<String>,
) -> T {
    let Some(name) = name else {
        return T::default();
    };
    serde_json::from_value(name.as_str().into()).unwrap_or_else(|_| {
        let default = T::default();
        let used = name_of(&default);
        problems.push(format!("Unknown {what} {name}, using {used}"));
        default
    })
}

fn name_of<T: Serialize>(value: &T) -> String {
    match serde_json::to_value(value) {
        Ok(serde_json::Value::String(name)) => name,
        _ => String::new(),
    }
}

/// Choices in the "Machine" section; without one it is automatic.
#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct Atari2600Machine {
    controllers: [Option<emu_atari2600::controller::ControllerKind>; 2],
    standard: Option<emu_atari2600::television::Standard>,
    black_and_white: bool,
    difficulty_a: [bool; 2],
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct GameBoyMachine {
    model: Option<emu_gb::Model>,
}

#[derive(Debug, Default, Serialize, Deserialize)]
#[serde(default)]
struct C64Machine {
    model: emu_c64::Model,
    expansion: emu_c64::ExpansionKind,
    joysticks_swapped: bool,
    joystick_keys: c64::JoystickKeys,
}

fn machine(sys: &EmulatorSystem, c64_input: c64::InputConfig) -> Option<serde_json::Value> {
    let value = match sys {
        EmulatorSystem::Atari2600(s) => serde_json::to_value(Atari2600Machine {
            controllers: [0, 1].map(|port| s.chosen_controller(port)),
            standard: s.chosen_standard(),
            black_and_white: s.switches().black_and_white,
            difficulty_a: s.switches().difficulty_a,
        }),
        EmulatorSystem::GameBoy(s) => serde_json::to_value(GameBoyMachine {
            model: s.chosen_model(),
        }),
        EmulatorSystem::C64(s) => serde_json::to_value(C64Machine {
            model: s.model(),
            expansion: s.expansion(),
            joysticks_swapped: c64_input.swapped,
            joystick_keys: c64_input.keys,
        }),
        _ => return None,
    };
    value.ok()
}

fn apply_machine(
    machine: &serde_json::Value,
    sys: &mut EmulatorSystem,
    c64_input: &mut c64::InputConfig,
) -> Result<(), serde_json::Error> {
    match sys {
        EmulatorSystem::Atari2600(s) => {
            let machine = Atari2600Machine::deserialize(machine)?;
            for (port, kind) in machine.controllers.into_iter().enumerate() {
                s.choose_controller(port, kind);
            }
            s.set_standard(machine.standard);
            s.set_switches(emu_atari2600::Switches {
                black_and_white: machine.black_and_white,
                difficulty_a: machine.difficulty_a,
                ..s.switches()
            });
        }
        EmulatorSystem::GameBoy(s) => s.set_model(GameBoyMachine::deserialize(machine)?.model),
        EmulatorSystem::C64(s) => {
            let machine = C64Machine::deserialize(machine)?;
            s.set_model(machine.model);
            s.set_expansion(machine.expansion);
            c64_input.swapped = machine.joysticks_swapped;
            c64_input.keys = machine.joystick_keys;
        }
        _ => {}
    }
    Ok(())
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_filter::DisplayFilter;
    use crate::storage::test_dir;

    /// Save the system in `dir` and open the file.
    fn reopen(sys: &EmulatorSystem, state: &RuntimeState, dir: &Path) -> Opened {
        let file = dir.join("p.hemu");
        let project = capture(sys, state, &Settings::default(), (800, 600), dir);
        project.save(&file).unwrap();
        open(&file, &Settings::default(), None).unwrap()
    }

    #[test]
    fn every_system_can_be_saved_and_opened() {
        let dir = test_dir("project-systems");
        for system in SystemType::ALL {
            assert_eq!(SystemType::from_name(system.name()), Some(system));
            assert_eq!(SystemType::from_name(system.id()), Some(system));
            let sys = create_system(system, &Settings::default(), None);
            assert_eq!(sys.system_type(), system);
            let opened = reopen(&sys, &RuntimeState::new(), &dir);
            assert_eq!(opened.sys.system_type(), system);
            assert!(opened.problems.is_empty(), "{:?}", opened.problems);
            assert_eq!(opened.display.unwrap().window_width, 800);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_game_keeps_its_files_and_save_ram() {
        let dir = test_dir("project-game");
        let mut rom = vec![0u8; 16 + 0x8000 + 0x2000];
        rom[..7].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 2, 1, 2]);
        fs::create_dir_all(dir.join("roms")).unwrap();
        fs::write(dir.join("roms/a.nes"), &rom).unwrap();
        fs::write(dir.join("mine.sav"), [0x77; 0x2000]).unwrap();

        let sys = create_system(SystemType::NES, &Settings::default(), None);
        let mut state = RuntimeState::new();
        for (id, file) in [("Cartridge", "roms/a.nes"), ("SaveRam", "mine.sav")] {
            state.set_mount(id.into(), dir.join(file).to_string_lossy().into());
        }
        state.display_filter = Some(DisplayFilter::Ibm5151);
        let project = capture(&sys, &state, &Settings::default(), (1, 1), &dir);
        assert_eq!(project.mounts["Cartridge"], "roms/a.nes");

        // The folder can be moved.
        project.save(&dir.join("p.hemu")).unwrap();
        let moved = dir.with_extension("moved");
        fs::rename(&dir, &moved).unwrap();
        let opened = open(&moved.join("p.hemu"), &Settings::default(), None).unwrap();
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        assert!(opened.sys.is_mounted("Cartridge") && opened.sys.is_mounted("SaveRam"));
        assert!(opened.sys.modified_media("SaveRam").is_none());
        assert_eq!(opened.rom_hash, Some(GameSaves::rom_hash(&rom)));
        let filter = opened.runtime_state.display_filter;
        assert_eq!(filter, Some(DisplayFilter::Ibm5151));

        // The save file that a game gets by itself is not part of a project.
        let own = GameSaves::saves_dir().join("x").join("saveram.srm");
        state.set_mount("SaveRam".into(), own.to_string_lossy().into());
        let project = capture(&sys, &state, &Settings::default(), (1, 1), &moved);
        assert!(!project.mounts.contains_key("SaveRam"));
        fs::remove_dir_all(moved).unwrap();
    }

    #[test]
    fn missing_files_and_unknown_settings_are_reported_and_kept() {
        let dir = test_dir("project-missing");
        fs::write(dir.join("b.img"), vec![0u8; 1_474_560]).unwrap();
        let file = dir.join("p.hemu");
        fs::write(
            &file,
            r#"{"version": 9, "system": "pc", "cpu_model": "Intel80586", "video_mode": "XGA",
                "mounts": {"FloppyB": "b.img", "HardDrive": "missing.img"}}"#,
        )
        .unwrap();
        let opened = open(&file, &Settings::default(), None).unwrap();
        for text in ["newer", "Intel80586", "XGA", "missing.img"] {
            let found = opened.problems.iter().any(|p| p.contains(text));
            assert!(found, "{text}: {:?}", opened.problems);
        }
        assert!(opened.display.is_none());
        let mut state = opened.runtime_state;
        assert!(state.display_filter.is_none());
        assert_eq!(state.current_mounts.len(), 1);
        let window = (1, 1);
        let project = capture(&opened.sys, &state, &Settings::default(), window, &dir);
        assert_eq!(project.mounts["HardDrive"], "missing.img");
        assert_eq!(project.mounts["FloppyB"], "b.img");

        state.set_mount("HardDrive".into(), "/other/c.img".into());
        let project = capture(&opened.sys, &state, &Settings::default(), window, &dir);
        // By components: Windows writes a full path with backslashes.
        let hard_drive = Path::new(&project.mounts["HardDrive"]);
        assert!(hard_drive.ends_with("other/c.img"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn machine_settings_are_kept() {
        let dir = test_dir("project-machine");
        let settings = Settings::default();
        let mut state = RuntimeState::new();

        let mut sys = create_system(SystemType::Atari2600, &settings, None);
        if let EmulatorSystem::Atari2600(s) = &mut sys {
            s.choose_controller(1, Some(emu_atari2600::controller::ControllerKind::Paddles));
            s.set_standard(Some(emu_atari2600::television::Standard::Pal));
            s.set_switches(emu_atari2600::Switches {
                difficulty_a: [true, false],
                ..Default::default()
            });
        }
        let saved = machine(&sys, state.c64_input).unwrap();
        fs::write(dir.join("a.bin"), vec![0u8; 4096]).unwrap();
        let cartridge = dir.join("a.bin").to_string_lossy().into_owned();
        state.set_mount("Cartridge".into(), cartridge);
        let opened = reopen(&sys, &state, &dir);
        assert!(opened.sys.is_mounted("Cartridge"));
        assert_eq!(machine(&opened.sys, state.c64_input), Some(saved));
        state.clear_mounts();

        let mut sys = create_system(SystemType::GameBoy, &settings, None);
        if let EmulatorSystem::GameBoy(s) = &mut sys {
            s.set_model(Some(emu_gb::Model::Cgb));
        }
        let saved = machine(&sys, state.c64_input).unwrap();
        let opened = reopen(&sys, &state, &dir);
        assert_eq!(machine(&opened.sys, state.c64_input), Some(saved));

        let mut sys = create_system(SystemType::C64, &settings, None);
        if let EmulatorSystem::C64(s) = &mut sys {
            s.set_model(emu_c64::Model::C64cNtsc);
            s.set_expansion(emu_c64::ExpansionKind::Reu(512));
        }
        state.c64_input.swapped = true;
        state.c64_input.keys = c64::JoystickKeys::Type;
        let opened = reopen(&sys, &state, &dir);
        assert_eq!(opened.runtime_state.c64_input, state.c64_input);
        let saved = machine(&sys, state.c64_input);
        let input = opened.runtime_state.c64_input;
        assert_eq!(machine(&opened.sys, input), saved);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_no_project_is_refused() {
        let dir = test_dir("project-bad");
        let file = dir.join("p.hemu");
        assert!(open(&file, &Settings::default(), None).is_err());
        fs::write(&file, r#"{"version": 1, "system": "amiga"}"#).unwrap();
        let error = open(&file, &Settings::default(), None).err().unwrap();
        assert!(error.contains("amiga"));
        fs::remove_dir_all(dir).unwrap();
    }
}

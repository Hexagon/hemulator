//! Opening and saving projects: from a [`HemuProject`] to a running system and
//! back. Every way to open a project (menu, recent files, command line) goes
//! through [`open`], and every system works the same way.

use crate::hemu_project::{absolute, relative_path, DisplaySettings, HemuProject, VERSION};
use crate::loader::game_hash;
use crate::rom_detect::SystemType;
use crate::save_state::GameSaves;
use crate::settings::Settings;
use crate::{create_system, machine, media, EmulatorSystem, RuntimeState};
use emu_core::options::OptionError;
use std::path::Path;

/// Mount points for the game itself. Save states belong to the first of them
/// that is used.
const GAME_MOUNTS: [&str; 8] = [
    "cartridge",
    "program",
    "disc",
    "disk",
    "diska",
    "disk1",
    "tape",
    "cassette",
];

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
pub fn open(path: &Path, settings: &Settings) -> Result<Opened, String> {
    let path = absolute(path);
    let project = HemuProject::load(&path).map_err(|e| e.to_string())?;
    let dir = path.parent().unwrap_or(Path::new("."));
    build(project, dir, Some(&path), settings)
}

/// [`open`] for a project that has been read. `path` is its file, if it has one. Without
/// it, this is a machine that the user has set up here.
pub fn build(
    project: HemuProject,
    dir: &Path,
    path: Option<&Path>,
    settings: &Settings,
) -> Result<Opened, String> {
    let mut problems = Vec::new();
    if project.version > VERSION {
        problems.push("Made by a newer version of Hemulator, some settings may be missing".into());
    }

    let mut runtime_state = RuntimeState::new();
    let system = SystemType::from_name(&project.system)
        .ok_or_else(|| format!("Unknown system: {}", project.system))?;
    // The project describes the machine, not what was chosen for other games.
    let settings = Settings {
        machine: Default::default(),
        ..settings.clone()
    };
    let mut sys = create_system(system, &settings);
    machine::model_of_project(&project, &sys)?;
    let mut values = machine::of_project(&project);
    // Released Atari 7800 projects always had a joystick in the right port.
    if system == SystemType::Atari7800 && path.is_some() {
        values
            .entry("controllers2".into())
            .or_insert_with(|| "Joystick".into());
    }
    if let Some(path) = path {
        let closed = &mut runtime_state.closed_options;
        let is_allowed = |permission| settings.allows(permission, path);
        problems.extend(machine::close(&mut values, closed, is_allowed));
    }
    let errors = machine::set_all(&mut sys, &mut runtime_state.c64_input, &values);
    for (id, error) in errors {
        problems.push(match &error {
            OptionError::NotWorking(why) => why.clone(),
            error => format!("Machine setting not used: {error}"),
        });
        if let OptionError::NotHere(_) = error {
            let value = values[&id].clone();
            runtime_state.not_here.insert(id, value);
        }
    }

    let rom_hash = mount_files(&project, dir, &mut sys, &mut runtime_state, &mut problems);
    sys.update_post_screen();
    runtime_state.input_override = project.input;
    runtime_state.stream = project.stream;
    runtime_state.display_filter = project.display.as_ref().map(|d| d.display_filter);
    runtime_state.current_project_path = path.map(Path::to_path_buf);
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
    project.stream = runtime_state.stream.clone();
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
    let mut machine = machine::values(sys, runtime_state.c64_input);
    machine::keep_closed(&mut machine, &runtime_state.closed_options);
    machine.extend(runtime_state.not_here.clone());
    let machine = machine.into_iter();
    project.machine = machine.map(|(id, value)| (id, value.into())).collect();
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
        match media::insert(sys, id, &path) {
            Ok(media::Inserted {
                path,
                data,
                messages,
            }) => {
                problems.extend(messages);
                runtime_state.set_mount(id.clone(), path.to_string_lossy().into_owned());
                if let Some(rank) = game_mount(id) {
                    if game.as_ref().is_none_or(|(other, _)| rank < *other) {
                        game = Some((rank, game_hash(sys.system_type(), &data, &path)));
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
        for (channel, id) in emu_n64::CONTROLLER_PAK_MOUNTS.into_iter().enumerate() {
            if runtime_state.get_mount(id).is_some() {
                n64.set_controller_pak_tag(channel, hash.clone());
            }
        }
    }
    hash
}

/// Rank of a mount point among those for the game itself
pub fn game_mount(id: &str) -> Option<usize> {
    GAME_MOUNTS.iter().position(|m| m.eq_ignore_ascii_case(id))
}

/// ROMs of the machine first, then the game, then what the game saves to:
/// a new cartridge comes with its own RAM, and a new disk with its own UEFI settings.
fn mount_order(id: &str) -> usize {
    match id {
        "SaveRam" | "HighScoreRam" | emu_nes::SECOND_COMPUTER | emu_pc64::UEFI_MOUNT => 2,
        _ if emu_n64::CONTROLLER_PAK_MOUNTS.contains(&id) => 2,
        _ if game_mount(id).is_some() => 1,
        _ => 0,
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_filter::DisplayFilter;
    use crate::machine::Permission;
    use crate::storage::test_dir;
    use crate::{media, Session};
    use std::fs;

    /// Save the system in `dir` and open the file.
    fn reopen(sys: &EmulatorSystem, state: &RuntimeState, dir: &Path) -> Opened {
        let file = dir.join("p.hemu");
        let project = capture(sys, state, &Settings::default(), (800, 600), dir);
        project.save(&file).unwrap();
        open(&file, &Settings::default()).unwrap()
    }

    fn value(sys: &EmulatorSystem, id: &str) -> Option<String> {
        let options = sys.machine_options();
        options.into_iter().find(|o| o.id == id).map(|o| o.value)
    }

    #[test]
    fn old_atari7800_project_keeps_right_joystick() {
        let dir = test_dir("atari7800-old-controller");
        let project = HemuProject::new("atari7800");
        let file = dir.join("old.hemu");
        project.save(&file).unwrap();
        let opened = open(&file, &Settings::default()).unwrap();
        assert_eq!(
            value(&opened.sys, "controllers2").as_deref(),
            Some("Joystick")
        );
        let fresh = create_system(SystemType::Atari7800, &Settings::default());
        assert_eq!(value(&fresh, "controllers2").as_deref(), Some("Automatic"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_project_cannot_open_the_local_network_by_itself() {
        let dir = test_dir("project-local-network");
        let mut sys = create_system(SystemType::PC, &Settings::default());
        for (id, value) in [
            ("network_card", "Ne2000"),
            ("network_local_network", "on"),
            ("modem", "Sportster28800"),
            ("internet_local_network", "on"),
        ] {
            sys.set_machine_option(id, value).unwrap();
        }
        let address = value(&sys, "network_address").unwrap();
        let file = dir.join("p.hemu");
        let state = RuntimeState::new();
        let project = capture(&sys, &state, &Settings::default(), (800, 600), &dir);
        assert_eq!(project.machine["network_local_network"], "on");
        project.save(&file).unwrap();
        let saved = fs::read(&file).unwrap();

        // As when it comes from someone else, or was unpacked from a package
        let opened = open(&file, &Settings::default()).unwrap();
        for id in ["network_local_network", "internet_local_network"] {
            assert_eq!(value(&opened.sys, id).as_deref(), Some("off"), "{id}");
        }
        assert_eq!(opened.problems.len(), 1, "{:?}", opened.problems);
        assert!(opened.problems[0].contains("View → Machine"));
        // The rest of the machine is there, and the file is as it was
        assert_eq!(value(&opened.sys, "network").as_deref(), Some("Nat"));
        assert_eq!(value(&opened.sys, "network_address"), Some(address));
        assert_eq!(fs::read(&file).unwrap(), saved);
        // Saved again it still has what it had, until the user chooses
        let mut state = RuntimeState::new();
        state.closed_options = [("network_local_network", "on")]
            .map(|(id, value)| (id.to_string(), value.to_string()))
            .into();
        let again = capture(&opened.sys, &state, &Settings::default(), (800, 600), &dir);
        assert_eq!(again.machine["network_local_network"], "on");
        assert_eq!(again.machine["internet_local_network"], "off");

        // The user turned it on for this project
        let mut settings = Settings::default();
        settings.allow(Permission::LocalNetwork, &dir.join("other.hemu"));
        assert!(!settings.allows(Permission::LocalNetwork, &file));
        settings.allow(Permission::LocalNetwork, &dir.join(".").join("p.hemu"));
        let opened = open(&file, &settings).unwrap();
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        for id in ["network_local_network", "internet_local_network"] {
            assert_eq!(value(&opened.sys, id).as_deref(), Some("on"), "{id}");
        }
        assert!(!machine::used_permissions(&opened.sys).is_empty());
        // A copy elsewhere is another project
        let copy = dir.join("copy.hemu");
        fs::copy(&file, &copy).unwrap();
        let opened = open(&copy, &settings).unwrap();
        assert!(machine::used_permissions(&opened.sys).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    /// The bridge has a permission of its own: it opens more than the router.
    #[test]
    fn a_project_cannot_turn_on_the_bridge_by_itself() {
        let dir = test_dir("project-bridge");
        let mut sys = create_system(SystemType::PC, &Settings::default());
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        let state = RuntimeState::new();
        let mut project = capture(&sys, &state, &Settings::default(), (800, 600), &dir);
        // Also not with the name written in another way
        project.machine.insert("network".into(), "bridge".into());
        let file = dir.join("p.hemu");
        project.save(&file).unwrap();

        let mut settings = Settings::default();
        settings.allow(Permission::LocalNetwork, &file);
        let opened = open(&file, &settings).unwrap();
        assert_eq!(value(&opened.sys, "network").as_deref(), Some("None"));
        assert!(machine::used_permissions(&opened.sys).is_empty());
        assert_eq!(opened.problems.len(), 1, "{:?}", opened.problems);
        assert!(opened.problems[0].contains("View → Machine"));
        // Saved again it is still for the bridge, and still without permission.
        let state = &opened.runtime_state;
        let again = capture(&opened.sys, state, &settings, (800, 600), &dir);
        assert_eq!(again.machine["network"], "bridge");

        settings.allow(Permission::Bridge, &file);
        let opened = open(&file, &settings).unwrap();
        // Also on a computer that has no bridge: then it says so.
        assert_eq!(value(&opened.sys, "network").as_deref(), Some("Bridge"));
        let used = machine::used_permissions(&opened.sys);
        assert_eq!(used, [Permission::Bridge]);
        for problem in opened.problems {
            assert!(problem.contains("is not plugged in"), "{problem}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_connection_of_a_later_version_is_a_cable_that_is_not_plugged_in() {
        let dir = test_dir("project-network");
        let mut sys = create_system(SystemType::PC, &Settings::default());
        // Without the settings there is no card
        let opened = reopen(&sys, &RuntimeState::new(), &dir);
        assert_eq!(value(&opened.sys, "network_card").as_deref(), Some("None"));
        assert_eq!(value(&opened.sys, "network"), None);

        sys.set_machine_option("network_card", "Ne2000").unwrap();
        let state = RuntimeState::new();
        let mut project = capture(&sys, &state, &Settings::default(), (800, 600), &dir);
        assert_eq!(project.machine["network"], "Nat");
        project.machine.insert("network".into(), "Satellite".into());
        let file = dir.join("p.hemu");
        project.save(&file).unwrap();
        let opened = open(&file, &Settings::default()).unwrap();
        assert_eq!(
            value(&opened.sys, "network_card").as_deref(),
            Some("Ne2000")
        );
        assert_eq!(value(&opened.sys, "network").as_deref(), Some("None"));
        assert_eq!(opened.problems.len(), 1, "{:?}", opened.problems);
        assert!(opened.problems[0].contains("network cannot be Satellite"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn every_system_can_be_saved_and_opened() {
        let dir = test_dir("project-systems");
        for system in SystemType::ALL {
            assert_eq!(SystemType::from_name(system.name()), Some(system));
            assert_eq!(SystemType::from_name(system.id()), Some(system));
            let sys = create_system(system, &Settings::default());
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

        let sys = create_system(SystemType::NES, &Settings::default());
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
        let opened = open(&moved.join("p.hemu"), &Settings::default()).unwrap();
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

    /// Files that the user gives to a PC are on a CD. A folder comes back with the project,
    /// and loose files do not.
    #[test]
    fn files_for_a_pc() {
        let dir = test_dir("project-files");
        fs::create_dir_all(dir.join("files")).unwrap();
        for file in ["files/setup.exe", "game.nes", "disk.img"] {
            fs::write(dir.join(file), b"text").unwrap();
        }
        let mut session = Session::new();
        assert!(!media::is_for_guest(&session.sys, &dir.join("files")));
        assert!(session.insert_files(&[dir.join("game.nes")]).is_err());
        session.sys = create_system(SystemType::PC, &Settings::default());
        for (file, expected) in [("files", true), ("game.nes", true), ("disk.img", false)] {
            let file = dir.join(file);
            assert_eq!(media::is_for_guest(&session.sys, &file), expected);
        }

        let mounted = session.insert_files(&[dir.join("files")]).unwrap();
        assert_eq!((&mounted.name[..], mounted.left_out.len()), ("files", 0));
        assert!(session.sys.is_mounted(media::FILES_MOUNT));
        let (sys, state) = (&session.sys, &session.runtime);
        let project = capture(sys, state, &Settings::default(), (1, 1), &dir);
        assert_eq!(project.mounts[media::FILES_MOUNT], "files");
        let opened = reopen(sys, state, &dir);
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        assert!(opened.sys.is_mounted(media::FILES_MOUNT));

        let files = [dir.join("game.nes"), dir.join("files")];
        assert_eq!(session.insert_files(&files).unwrap().name, "2 files");
        assert!(session.sys.is_mounted(media::FILES_MOUNT));
        assert!(session.runtime.get_mount(media::FILES_MOUNT).is_none());
        session.eject(media::FILES_MOUNT).unwrap();
        assert!(!session.sys.is_mounted(media::FILES_MOUNT));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_folder_is_mounted_again() {
        let dir = test_dir("project-folder");
        fs::create_dir_all(dir.join("shared")).unwrap();
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        let folder = dir.join("shared").to_string_lossy().into_owned();
        state.set_mount(emu_pc::FOLDER_MOUNT.into(), folder);
        let project = capture(&sys, &state, &Settings::default(), (1, 1), &dir);
        assert_eq!(project.mounts[emu_pc::FOLDER_MOUNT], "shared");
        let opened = reopen(&sys, &state, &dir);
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        assert!(opened.sys.is_mounted(emu_pc::FOLDER_MOUNT));
        fs::remove_dir_all(dir).unwrap();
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
        let opened = open(&file, &Settings::default()).unwrap();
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

        for (system, choices) in [
            (
                SystemType::Atari2600,
                &[("controllers2", "Paddles"), ("difficulty_a1", "on")][..],
            ),
            (SystemType::GameBoy, &[("model", "Cgb")]),
            (
                SystemType::C64,
                &[("expansion", "Reu(512)"), ("joystick_keys", "Type")],
            ),
            (
                SystemType::PC,
                &[("video_mode", "VGA"), ("memory_kb", "8192")],
            ),
            // In the order of the ids, these come before the type.
            (
                SystemType::PC,
                &[
                    ("machine_type", "PciPentium"),
                    ("accelerator", "Voodoo"),
                    ("cpu_model", "IntelPentiumMMX"),
                ],
            ),
        ] {
            let mut sys = create_system(system, &settings);
            for (id, value) in choices {
                machine::set(&mut sys, &mut state.c64_input, id, value).unwrap();
            }
            let saved = machine::values(&sys, state.c64_input);
            let opened = reopen(&sys, &state, &dir);
            assert!(opened.problems.is_empty(), "{:?}", opened.problems);
            let input = opened.runtime_state.c64_input;
            assert_eq!(machine::values(&opened.sys, input), saved);
        }

        // A new cartridge leaves them as they are.
        fs::write(dir.join("a.bin"), vec![0u8; 4096]).unwrap();
        let cartridge = dir.join("a.bin").to_string_lossy().into_owned();
        state.set_mount("Cartridge".into(), cartridge);
        let mut sys = create_system(SystemType::Atari2600, &settings);
        sys.set_machine_option("standard", "Pal").unwrap();
        let opened = reopen(&sys, &state, &dir);
        assert!(opened.sys.is_mounted("Cartridge"));
        let option = opened.sys.machine_options().into_iter();
        let standard = option.filter(|o| o.id == "standard").map(|o| o.value);
        assert_eq!(standard.collect::<String>(), "Pal");
        fs::remove_dir_all(dir).unwrap();
    }

    /// Saved on a computer without virtual machines, it still has one on the others.
    #[test]
    fn a_project_keeps_what_this_computer_cannot_do() {
        let dir = test_dir("project-not-here");
        let file = dir.join("p.hemu");
        let project = r#"{"version": 2, "system": "pc", "machine": {
            "machine_type": "Pentium440Bx", "cpu_model": "IntelPentiumIII",
            "cpu_speed": "300", "processor_mode": "Virtual"}}"#;
        fs::write(&file, project).unwrap();
        let mut settings = Settings::default();
        let opened = open(&file, &settings).unwrap();
        let is_here = value(&opened.sys, "processor_mode").as_deref() == Some("Virtual");
        assert_eq!(opened.problems.is_empty(), is_here);
        assert_eq!(opened.runtime_state.not_here.is_empty(), is_here);

        let mut session = Session::new();
        session.sys = opened.sys;
        session.runtime = opened.runtime_state;
        let saved = |session: &Session| {
            let window = (800, 600);
            let settings = Settings::default();
            capture(&session.sys, &session.runtime, &settings, window, &dir).machine
        };
        assert_eq!(saved(&session)["processor_mode"], "Virtual");
        assert_eq!(saved(&session)["cpu_speed"], "300");
        session.set_options(vec![("memory_kb", "65536".into())], &mut settings);
        assert_eq!(saved(&session)["processor_mode"], "Virtual");
        // Another processor is a new choice.
        let changes = vec![
            ("cpu_model", "IntelPentiumII".into()),
            ("processor_mode", "Emulated".into()),
        ];
        session.set_options(changes, &mut settings);
        assert_eq!(saved(&session)["processor_mode"], "Emulated");
        fs::remove_dir_all(dir).unwrap();
    }

    /// Projects from version 0.0.46 and 0.0.47, with parts that are not offered for
    /// these motherboards any more
    #[test]
    fn a_pc_keeps_parts_that_are_not_offered_any_more() {
        let dir = test_dir("project-old-parts");
        let file = dir.join("p.hemu");
        for (machine, id, kept) in [
            ("Xt", "cpu_model", "Intel8086"),
            ("Xt", "cpu_model", "Intel80186"),
            ("Xt", "cpu_model", "Intel80188"),
            ("At", "cpu_model", "Intel80386"),
            ("Pci486", "accelerator", "Voodoo"),
            ("Pci486", "accelerator", "Voodoo2"),
        ] {
            let project = format!(
                r#"{{"version": 2, "system": "pc",
                    "machine": {{"machine_type": "{machine}", "{id}": "{kept}"}}}}"#
            );
            fs::write(&file, project).unwrap();
            let opened = open(&file, &Settings::default()).unwrap();
            assert!(opened.problems.is_empty(), "{:?}", opened.problems);
            let state = RuntimeState::new();
            for sys in [&opened.sys, &reopen(&opened.sys, &state, &dir).sys] {
                assert_eq!(value(sys, "machine_type").as_deref(), Some(machine));
                assert_eq!(value(sys, id).as_deref(), Some(kept), "{machine}");
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn what_is_no_project_is_refused() {
        let dir = test_dir("project-bad");
        let file = dir.join("p.hemu");
        assert!(open(&file, &Settings::default()).is_err());
        fs::write(&file, r#"{"version": 1, "system": "amiga"}"#).unwrap();
        let error = open(&file, &Settings::default()).err().unwrap();
        assert!(error.contains("amiga"));
        // Another machine in its place could damage what is installed.
        let project = r#"{"version": 2, "system": "pc", "machine": {"machine_type": "Uefi"}}"#;
        fs::write(&file, project).unwrap();
        let error = open(&file, &Settings::default()).err().unwrap();
        assert!(error.contains("newer version"), "{error}");
        fs::remove_dir_all(dir).unwrap();
    }
}

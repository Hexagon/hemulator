//! Tests that projects and packages from every released version still work.
//!
//! The files in `tests/packages/` are what earlier versions wrote. A package in
//! there never changes, and the text files only get new lines: a line that is
//! gone or changed means that somebody's files no longer open as they did. See
//! "Project and Package Format" in `AGENTS.md`.

use crate::display_filter::DisplayFilter;
use crate::hemu_project;
use crate::rom_detect::SystemType;
use crate::save_state::GameSaves;
use crate::settings::Settings;
use crate::storage::test_dir;
use crate::{c64, create_system, machine, package, project, RuntimeState};
use std::collections::BTreeSet;
use std::fs;
use std::path::{Path, PathBuf};

fn folder() -> PathBuf {
    Path::new(env!("CARGO_MANIFEST_DIR")).join("../gui/tests/packages")
}

fn lines(file: &Path) -> BTreeSet<String> {
    let text = fs::read_to_string(file).unwrap();
    let lines = text.lines().filter(|line| !line.starts_with('#'));
    lines.map(String::from).collect()
}

fn assert_same(file: &Path, now: &BTreeSet<String>) {
    let before = lines(file);
    let show = |lines: Vec<&String>| lines.iter().map(|l| format!("{l}\n")).collect::<String>();
    let gone = show(before.difference(now).collect());
    let new = show(now.difference(&before).collect());
    let file = file.display();
    assert!(
        gone.is_empty(),
        "projects of earlier versions no longer work the same.\n\
         These lines of {file} are not true any more:\n{gone}These are true instead:\n{new}"
    );
    assert!(new.is_empty(), "add these lines to {file}:\n{new}");
}

/// Everything that a project can contain by name, and what a project without a
/// setting gets. A name can be replaced by another one, but the old one has to be
/// understood forever.
#[test]
fn names_in_projects_are_kept() {
    let file = folder().join("names.txt");
    let mut now = BTreeSet::new();
    for filter in DisplayFilter::ALL {
        now.insert(format!("filter {filter:?}"));
    }
    for system in SystemType::ALL {
        let id = system.id();
        let sys = create_system(system, &Settings::default());
        now.insert(format!("system {id} {}", sys.system_name()));
        for point in sys.mount_points() {
            now.insert(format!("mount {id} {}", point.id));
        }
        let mut options = machine::options(&sys, c64::InputConfig::default());
        if system == SystemType::PC {
            // Those that are only listed with a modem, a network card, a monochrome
            // adapter or a processor that takes a coprocessor
            let mut sys = create_system(system, &Settings::default());
            sys.set_machine_option("cpu_model", "Intel80286").unwrap();
            sys.set_machine_option("video_mode", "MDA").unwrap();
            sys.set_machine_option("modem", "Sportster28800").unwrap();
            sys.set_machine_option("network_card", "Ne2000").unwrap();
            let listed: Vec<&str> = options.iter().map(|option| option.id).collect();
            let more = machine::options(&sys, c64::InputConfig::default()).into_iter();
            // The address is different in every machine.
            let more = more.filter(|o| !listed.contains(&o.id) && o.id != "network_address");
            options.extend(more);
        }
        for option in options {
            let line = format!("default {id} {} {}", option.id, option.value);
            // A text can be empty.
            now.insert(line.trim_end().into());
            for choice in option.choices {
                now.insert(format!("option {id} {} {}", option.id, choice.value));
            }
        }
    }
    for name in hemu_project::stream::ALL {
        now.insert(format!("stream {name}"));
    }
    // An old name is not offered any more, but it still has to work.
    for line in lines(&file) {
        let words: Vec<&str> = line.splitn(4, ' ').collect();
        let works = match words[..] {
            ["system", id, ..] => {
                let name = line.splitn(3, ' ').last().unwrap();
                let system = SystemType::from_name(name);
                system.is_some_and(|system| system.id() == id)
            }
            ["option", id, option, value] => {
                let system = SystemType::from_name(id).unwrap();
                let mut sys = create_system(system, &Settings::default());
                let mut input = c64::InputConfig::default();
                machine::set(&mut sys, &mut input, option, value).is_ok()
            }
            ["filter", name] => {
                serde_json::from_value::<DisplayFilter>(name.to_string().into()).is_ok()
            }
            // Those have to be the same.
            _ => false,
        };
        if works {
            now.insert(line);
        }
    }
    assert_same(&file, &now);
}

/// What a package gives when it is unpacked and opened
fn describe(package: &Path, dir: &Path) -> BTreeSet<String> {
    let path = package::unpack(package, dir).unwrap();
    let folder = path.parent().unwrap();
    let opened = project::open(&path, &Settings::default()).unwrap();
    let RuntimeState {
        current_mounts,
        missing_mounts,
        c64_input,
        input_override,
        display_filter,
        ..
    } = opened.runtime_state;
    // Nothing else is wrong.
    let problems = opened.problems;
    assert_eq!(problems.len(), missing_mounts.len(), "{problems:?}");

    let relative = |file: &str| {
        let file = Path::new(file).strip_prefix(folder).unwrap();
        file.to_string_lossy().replace('\\', "/")
    };
    let mut lines = BTreeSet::from([
        format!("system {}", opened.sys.system_type().id()),
        format!("filter {:?}", display_filter.unwrap()),
    ]);
    for (id, file) in &current_mounts {
        assert!(opened.sys.is_mounted(id), "{id}");
        lines.insert(format!("mount {id} {}", relative(file)));
    }
    for (id, file) in &missing_mounts {
        lines.insert(format!("missing {id} {}", relative(file)));
    }
    for (id, value) in machine::values(&opened.sys, c64_input) {
        lines.insert(format!("option {id} {value}").trim_end().into());
    }
    if let Some(input) = input_override {
        lines.insert(format!("key a {}", input.player1.a));
        lines.insert(format!("host key {}", input.host_modifier));
    }
    let mut folders = vec![folder.to_path_buf()];
    while let Some(folder) = folders.pop() {
        for entry in fs::read_dir(folder).unwrap() {
            let file = entry.unwrap().path();
            if file.is_dir() {
                folders.push(file);
            } else if file != path {
                let hash = GameSaves::rom_hash(&fs::read(&file).unwrap());
                let name = relative(&file.to_string_lossy());
                lines.insert(format!("file {name} {hash}"));
            }
        }
    }
    lines
}

/// Each sample has a text file that says what is in it. A new setting needs a
/// line there with what the program did before there was a choice.
#[test]
fn packages_of_earlier_versions_open_the_same() {
    let dir = test_dir("package-samples");
    let mut count = 0;
    for entry in fs::read_dir(folder()).unwrap() {
        let sample = entry.unwrap().path();
        if package::is_package(&sample) {
            assert_same(&sample.with_extension("txt"), &describe(&sample, &dir));
            count += 1;
        }
    }
    assert!(count >= 2);
    fs::remove_dir_all(dir).unwrap();
}

/// Makes the samples, with a name that says why there are new ones:
/// `HEMU_SAMPLE=format-2 cargo test -p emu_gui --bin hemu make_samples -- --ignored`.
///
/// Everything in them is generated here. Never put a commercial ROM or operating
/// system in a sample; `AGENTS.md` lists what is allowed.
#[test]
#[ignore = "writes to the repository"]
fn make_samples() {
    let name = std::env::var("HEMU_SAMPLE").unwrap();
    let pattern = |size: usize| (0..size).map(|i| (i / 512) as u8).collect::<Vec<u8>>();
    let dir = test_dir("package-make");
    fs::create_dir_all(dir.join("files/sub")).unwrap();
    let mut nes = vec![0u8; 16 + 0x8000 + 0x2000];
    nes[..7].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 2, 1, 2]);
    let sheet = "FILE \"track.bin\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n";
    let files = [
        ("bios.bin", pattern(0x10000)),
        ("floppy.img", pattern(1_474_560)),
        ("disk.img", pattern(20 * 16 * 63 * 512)),
        ("track.bin", pattern(2048 * 20)),
        ("cd.cue", sheet.into()),
        ("files/sub/a.txt", b"text".into()),
        ("game.nes", nes),
        ("game.sav", pattern(0x2000)),
        (
            "game.chd",
            include_bytes!("../../../../test_roms/chd/saturn.chd").into(),
        ),
    ];
    for (file, data) in files {
        fs::write(dir.join(file), data).unwrap();
    }

    let pc: [&[(&str, &str)]; 2] = [
        &[
            ("BIOS", "bios.bin"),
            ("FloppyA", "floppy.img"),
            ("HardDrive", "disk.img"),
            ("CDROM", "cd.cue"),
            (emu_pc::FOLDER_MOUNT, "files"),
        ],
        &[
            ("cpu_model", "Intel80486"),
            ("memory_kb", "8192"),
            ("video_mode", "VGA"),
        ],
    ];
    let nes: [&[(&str, &str)]; 2] = [&[("Cartridge", "game.nes"), ("SaveRam", "game.sav")], &[]];
    let saturn: [&[(&str, &str)]; 2] = [&[("disc", "game.chd")], &[]];
    for (system, [mounts, options]) in [
        (SystemType::PC, pc),
        (SystemType::NES, nes),
        (SystemType::Saturn, saturn),
    ] {
        let mut sys = create_system(system, &Settings::default());
        let mut state = RuntimeState::new();
        for (id, value) in options {
            machine::set(&mut sys, &mut state.c64_input, id, value).unwrap();
        }
        for (id, file) in mounts {
            let file = dir.join(file).to_string_lossy().into_owned();
            state.set_mount(id.to_string(), file);
        }
        state.display_filter = Some(DisplayFilter::Commodore1702);
        let mut input = crate::settings::InputConfig::default();
        input.player1.a = "Q".into();
        state.input_override = Some(input);
        let mut items = package::contents(&sys, &state);
        for item in &mut items {
            // Without the BIOS, as it is suggested
            item.included = item.mount_id != "BIOS";
        }
        let project = project::capture(&sys, &state, &Settings::default(), (800, 600), &dir);
        let id = system.id();
        let sample = folder().join(format!("{name}-{id}.{}", package::EXTENSION));
        assert!(!sample.exists(), "samples are never changed");
        let package = package::prepare(&sys, project, &items, id).unwrap();
        package.write(&sample, env!("CARGO_PKG_VERSION")).unwrap();
        let text: String = describe(&sample, &dir)
            .iter()
            .map(|l| format!("{l}\n"))
            .collect();
        fs::write(sample.with_extension("txt"), text).unwrap();
    }
    fs::remove_dir_all(dir).unwrap();
}

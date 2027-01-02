//! Making the PC of the New PC guide: a project file with a new hard disk.

use crate::hemu_project::{relative_path, DisplaySettings, HemuProject};
use crate::pc_presets::{PcKind, PcPreset};
use crate::storage;
use std::collections::BTreeMap;
use std::fs::{self, OpenOptions};
use std::io;
use std::path::{Path, PathBuf};

/// The PC that the user asked for
#[derive(Debug, Clone, PartialEq)]
pub struct NewPcRequest {
    pub preset: &'static PcPreset,
    /// Size of the new hard disk
    pub hard_disk_mb: Option<u32>,
    /// Files and folders by mount point
    pub media: BTreeMap<&'static str, PathBuf>,
}

/// Save the PC as the project `path`, with its hard disk in the same folder.
/// `window` is the size of the window.
pub fn create(
    request: &NewPcRequest,
    path: &Path,
    window: (usize, usize),
    volume_serial: u32,
) -> Result<(), String> {
    let folder = request.media.get(emu_pc::FOLDER_MOUNT);
    if folder.is_some_and(|folder| path.starts_with(folder)) {
        return Err("Save the PC outside the folder that is its drive D:".into());
    }
    let dir = path.parent().unwrap_or(Path::new("."));

    let mut project = HemuProject::new(request.preset.kind.system());
    project.display = Some(DisplaySettings {
        window_width: window.0,
        window_height: window.1,
        display_filter: request.preset.filter,
    });
    let options = request.preset.options();
    project.machine = options.map(|(id, v)| (id.into(), v.into())).collect();
    for (id, file) in &request.media {
        let file = relative_path(file, dir);
        project.mounts.insert(id.to_string(), file);
    }

    let mut hard_disk = None;
    if let Some(size_mb) = request.hard_disk_mb {
        let disk = match request.preset.kind {
            PcKind::Classic => {
                emu_pc::new_hard_disk(size_mb, emu_pc::DiskFilesystem::Fat, volume_serial)
                    .map_err(|e| e.to_string())?
            }
            // The system that is installed makes its own partitions.
            PcKind::Pc64 => emu_pc::NewHardDisk {
                start: Vec::new(),
                size: u64::from(size_mb) << 20,
            },
        };
        let file = write_new(path, &disk).map_err(|e| format!("Cannot save hard disk: {e}"))?;
        let name = relative_path(&file, dir);
        project.mounts.insert("HardDrive".into(), name);
        hard_disk = Some(file);
    }
    project.save(path).map_err(|e| {
        if let Some(file) = hard_disk {
            let _ = fs::remove_file(file);
        }
        format!("Cannot save project: {e}")
    })
}

/// Write a disk image named after the project. An existing file is never
/// replaced: it can be the hard disk of another PC.
fn write_new(project: &Path, disk: &emu_pc::NewHardDisk) -> io::Result<PathBuf> {
    let stem = project.file_stem().unwrap_or_default().to_string_lossy();
    let mut number = 1;
    let (path, mut file) = loop {
        let name = match number {
            1 => format!("{stem}.img"),
            n => format!("{stem} {n}.img"),
        };
        let path = project.with_file_name(name);
        match OpenOptions::new().write(true).create_new(true).open(&path) {
            Ok(file) => break (path, file),
            Err(e) if e.kind() == io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    };
    if let Err(e) = storage::write_start(&mut file, &disk.start, disk.size) {
        drop(file);
        let _ = fs::remove_file(&path);
        return Err(e);
    }
    Ok(path)
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::display_filter::DisplayFilter;
    use crate::pc_presets::{self, PcPreset, PC_PRESETS};
    use crate::project::{self, Opened};
    use crate::settings::Settings;
    use crate::storage::test_dir;

    fn request(preset: &'static PcPreset) -> NewPcRequest {
        NewPcRequest {
            preset,
            hard_disk_mb: Some(20),
            media: Default::default(),
        }
    }

    fn open(path: &Path) -> Opened {
        let opened = project::open(path, &Settings::default()).unwrap();
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        opened
    }

    #[test]
    fn every_preset_becomes_the_machine_it_describes() {
        let dir = test_dir("new-pc-presets");
        for preset in pc_presets::all() {
            let path = dir.join(format!("{}.hemu", preset.name));
            create(&request(preset), &path, (800, 600), 1).unwrap();
            let opened = project::open(&path, &Settings::default()).unwrap();
            // Another test may have the only virtual CPU of this program.
            let is_not_here = opened.runtime_state.not_here.contains_key("processor_mode");
            let problems = &opened.problems;
            assert_eq!(problems.len(), is_not_here as usize, "{problems:?}");
            // The values are written as the PC itself writes them, which the
            // Machine section needs to recognize a preset.
            assert_eq!(opened.sys.system_name(), preset.kind.system());
            let options = opened.sys.machine_options();
            for (id, value) in preset.options() {
                if id == "processor_mode" && is_not_here {
                    continue;
                }
                let option = options.iter().find(|option| option.id == id);
                assert_eq!(option.unwrap().value, value, "{}: {id}", preset.name);
            }
            // The boot order is not a part of the preset, nor is what the network
            // card is connected to.
            let is_apart = |id| {
                let network = ["network", "network_local_network", "network_address"];
                id == "boot_priority" || network.contains(&id)
            };
            let mut hardware = options.iter().filter(|option| option.restarts);
            let in_preset = |id| preset.options().any(|(other, _)| other == id);
            assert!(hardware.all(|o| in_preset(o.id) || is_apart(o.id)));
            assert_eq!(opened.runtime_state.display_filter, Some(preset.filter));
            assert!(opened.sys.is_mounted("HardDrive"));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn install_media_are_mounted() {
        let dir = test_dir("new-pc-media");
        let shared = dir.join("shared");
        fs::create_dir_all(&shared).unwrap();
        fs::write(shared.join("a.txt"), "a").unwrap();
        let floppy = dir.join("boot.img");
        fs::write(&floppy, vec![0; 1_474_560]).unwrap();
        let mut request = request(&PC_PRESETS[5]);
        request.media.insert("FloppyA", floppy);
        request.media.insert(emu_pc::FOLDER_MOUNT, shared.clone());

        let path = dir.join("pc.hemu");
        create(&request, &path, (800, 600), 1).unwrap();
        let opened = open(&path);
        for id in ["FloppyA", "HardDrive", emu_pc::FOLDER_MOUNT] {
            assert!(opened.sys.is_mounted(id), "{id}");
        }

        // The hard disk would be a file on drive D: of the same PC.
        assert!(create(&request, &shared.join("pc.hemu"), (1, 1), 1).is_err());
        assert_eq!(fs::read_dir(&shared).unwrap().count(), 1);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_hard_disk_is_never_replaced() {
        let dir = test_dir("new-pc-again");
        let path = dir.join("pc.hemu");
        fs::write(dir.join("pc.img"), "Windows").unwrap();
        create(&request(&PC_PRESETS[0]), &path, (1, 1), 1).unwrap();
        assert_eq!(fs::read(dir.join("pc.img")).unwrap(), b"Windows");
        let project = HemuProject::load(&path).unwrap();
        assert_eq!(project.mounts["HardDrive"], "pc 2.img");

        let mut without = request(&PC_PRESETS[0]);
        without.hard_disk_mb = None;
        create(&without, &path, (1, 1), 1).unwrap();
        let project = HemuProject::load(&path).unwrap();
        assert!(project.mounts.is_empty());
        let filter = project.display.unwrap().display_filter;
        assert_eq!(filter, DisplayFilter::Commodore1702);
        fs::remove_dir_all(dir).unwrap();
    }
}

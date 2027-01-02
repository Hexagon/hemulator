//! The packages in the folder of the server, and the machines that were unpacked from them.
//!
//! A package is never changed. The first time that somebody starts one, it is unpacked to a
//! machine in the data folder, and from then on that machine is used, with all it has saved.
//!
//! The cover of a package is an image with the same name beside it. Without one, it is what
//! the machine showed when it was last played.

use emu_frontend::rom_detect::SystemType;
use emu_frontend::{package, storage};
use emu_stream::App;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeMap, HashMap};
use std::path::{Path, PathBuf};
use std::sync::{Mutex, PoisonError};
use std::time::{SystemTime, UNIX_EPOCH};
use std::{fs, io};

/// Folders in folders, so that a link to a parent does not go on forever
const DEEPEST: usize = 8;
const IMAGES: [&str; 4] = ["png", "jpg", "jpeg", "webp"];
/// In bytes. A cover is shown small, and a phone loads all that are seen.
const LARGEST_IMAGE: u64 = 4 << 20;

pub struct Catalog {
    packages: PathBuf,
    machines: PathBuf,
    covers: PathBuf,
    /// What is known of the packages by their names, since the list is asked for often
    systems: Mutex<HashMap<String, (Stamp, Option<SystemType>)>>,
}

/// The size of a package and its time, to notice another one with the same name
type Stamp = (u64, Option<SystemTime>);

/// A package in the folder
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Entry {
    pub app: App,
    /// From the folder of the server, with `/` between the names
    name: String,
}

/// The machine of a package
#[derive(Serialize, Deserialize)]
struct Unpacked {
    /// Of the package, to notice another one with the same name
    size: u64,
    modified: u64,
    /// Its project, from the folder with the machines
    project: PathBuf,
}

impl Catalog {
    pub fn new(packages: PathBuf, data: &Path) -> Self {
        Self {
            packages,
            machines: data.join("machines"),
            covers: data.join("covers"),
            systems: Mutex::default(),
        }
    }

    /// The packages that are there now, sorted by folder and name
    pub fn entries(&self) -> Vec<Entry> {
        let mut names = Vec::new();
        find(&self.packages, "", DEEPEST, &mut names);
        names.sort_by_cached_key(|name| name.to_lowercase());
        let mut entries: Vec<Entry> = Vec::new();
        for name in names {
            let mut id = id(&name);
            while entries.iter().any(|entry| entry.app.id == id) {
                id = id % 0x7fff_ffff + 1;
            }
            let title = name.rsplit_once('.').map_or(&*name, |(title, _)| title);
            let title = title.replace('/', " / ");
            let app = App {
                id,
                title,
                cover: None,
                group: None,
            };
            entries.push(Entry { app, name });
        }
        entries
    }

    /// The system that a package is for
    pub fn system(&self, entry: &Entry) -> Option<SystemType> {
        let package = self.packages.join(&entry.name);
        let file = fs::metadata(&package).ok()?;
        let stamp = (file.len(), file.modified().ok());
        let mut systems = self.systems.lock().unwrap_or_else(PoisonError::into_inner);
        match systems.get(&entry.name) {
            Some((known, system)) if *known == stamp => *system,
            _ => {
                let system = package::system(&package);
                systems.insert(entry.name.clone(), (stamp, system));
                system
            }
        }
    }

    /// The image that the owner of the server put beside a package
    pub fn own_cover(&self, entry: &Entry) -> Option<PathBuf> {
        let package = self.packages.join(&entry.name);
        let files = IMAGES.iter().map(|kind| package.with_extension(kind));
        let mut files = files.filter_map(|file| Some((fs::metadata(&file).ok()?, file)));
        let (_, file) = files.find(|(about, _)| about.is_file() && about.len() <= LARGEST_IMAGE)?;
        Some(file)
    }

    /// Where the last picture of a package is
    pub fn last_picture(&self, entry: &Entry) -> PathBuf {
        self.covers.join(format!("{}.png", entry.app.id))
    }

    /// The project to open for a package
    pub fn machine(&self, entry: &Entry) -> Result<PathBuf, String> {
        let text = |error: io::Error| error.to_string();
        let package = self.packages.join(&entry.name);
        let file = fs::metadata(&package).map_err(text)?;
        let modified = file.modified().ok();
        let modified = modified.and_then(|time| time.duration_since(UNIX_EPOCH).ok());
        let (size, modified) = (file.len(), modified.map_or(0, |time| time.as_secs()));

        fs::create_dir_all(&self.machines).map_err(text)?;
        let list = self.machines.join("machines.json");
        let mut known: BTreeMap<String, Unpacked> = match fs::read(&list) {
            Ok(list) => serde_json::from_slice(&list).map_err(|error| {
                format!("{} cannot be read: {error}", list_name(&self.machines))
            })?,
            Err(error) if error.kind() == io::ErrorKind::NotFound => BTreeMap::new(),
            Err(error) => return Err(error.to_string()),
        };
        if let Some(machine) = known.get(&entry.name) {
            let project = self.machines.join(&machine.project);
            if (machine.size, machine.modified) == (size, modified) && project.exists() {
                return Ok(project);
            }
        }
        log::info!("Unpacking {}", entry.name);
        let project = package::unpack(&package, &self.machines)?;
        let machine = Unpacked {
            size,
            modified,
            project: project
                .strip_prefix(&self.machines)
                .unwrap_or(&project)
                .to_path_buf(),
        };
        known.insert(entry.name.clone(), machine);
        let known = serde_json::to_vec_pretty(&known).map_err(|error| error.to_string())?;
        storage::write_atomic(&list, &known).map_err(text)?;
        Ok(project)
    }
}

/// A text that is another one when the file is, or `None` without a file
pub fn version(file: &Path) -> Option<String> {
    let changed = fs::metadata(file).ok()?.modified().ok()?;
    Some(time_version(changed))
}

pub fn time_version(time: SystemTime) -> String {
    let time = time.duration_since(UNIX_EPOCH).unwrap_or_default();
    format!("{:x}", time.as_millis())
}

fn list_name(machines: &Path) -> String {
    machines.join("machines.json").display().to_string()
}

fn find(folder: &Path, name: &str, depth: usize, found: &mut Vec<String>) {
    let entries = match fs::read_dir(folder) {
        Ok(entries) => entries,
        Err(error) => return log::warn!("{}: {error}", folder.display()),
    };
    for entry in entries.flatten() {
        // Another program could not write such a name into a list either
        let Some(file) = entry.file_name().to_str().map(str::to_string) else {
            continue;
        };
        let path = entry.path();
        let name = format!("{name}{file}");
        if path.is_dir() {
            if depth > 0 && !file.starts_with('.') {
                find(&path, &format!("{name}/"), depth - 1, found);
            }
        } else if package::is_package(&path) {
            found.push(name);
        }
    }
}

/// From 1 to 2³¹ - 1, and the same each time. Clients read it as an `int`. (FNV-1a)
fn id(name: &str) -> u32 {
    let hash = name.bytes().fold(0x811c_9dc5u32, |hash, byte| {
        (hash ^ u32::from(byte)).wrapping_mul(0x0100_0193)
    });
    hash % 0x7fff_ffff + 1
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn packages_are_found_in_folders() {
        let folder = tempfile::tempdir().unwrap();
        for file in [
            "b.hemupack",
            "Consoles/A.HEMUPACK",
            "Consoles/a.nes",
            "c.hemu",
        ] {
            let path = folder.path().join(file);
            fs::create_dir_all(path.parent().unwrap()).unwrap();
            fs::write(path, "").unwrap();
        }
        let catalog = Catalog::new(folder.path().into(), folder.path());
        let entries = catalog.entries();
        let titles: Vec<_> = entries.iter().map(|entry| &*entry.app.title).collect();
        assert_eq!(titles, ["b", "Consoles / A"]);
        // Clients keep the number, so it must never change
        assert_eq!(entries[0].app.id, id("b.hemupack"));
        assert_eq!(id("b.hemupack"), 1_703_444_274);
    }

    #[test]
    fn a_package_tells_its_system() {
        let samples = Path::new(env!("CARGO_MANIFEST_DIR")).join("../gui/tests/packages");
        let folder = tempfile::tempdir().unwrap();
        let game = folder.path().join("game.hemupack");
        let catalog = Catalog::new(folder.path().into(), folder.path());
        for (sample, system) in [("nes", SystemType::NES), ("pc", SystemType::PC)] {
            fs::copy(samples.join(format!("format-1-{sample}.hemupack")), &game).unwrap();
            // The second one has the same name
            assert_eq!(catalog.system(&catalog.entries()[0]), Some(system));
        }
        fs::write(&game, "no package").unwrap();
        assert_eq!(catalog.system(&catalog.entries()[0]), None);
    }

    #[test]
    fn an_image_beside_a_package_is_its_cover() {
        let folder = tempfile::tempdir().unwrap();
        for file in ["v1.0 a.hemupack", "v1.0 a.jpg", "b.hemupack", "v1.png"] {
            fs::write(folder.path().join(file), "").unwrap();
        }
        let catalog = Catalog::new(folder.path().into(), folder.path());
        let entries = catalog.entries();
        assert_eq!(catalog.own_cover(&entries[0]), None);
        let cover = folder.path().join("v1.0 a.jpg");
        assert_eq!(catalog.own_cover(&entries[1]), Some(cover.clone()));
        assert!(version(&cover).is_some() && version(&folder.path().join("no")).is_none());
        assert_ne!(
            catalog.last_picture(&entries[0]),
            catalog.last_picture(&entries[1])
        );
    }

    #[test]
    fn a_machine_is_unpacked_once_and_keeps_what_it_saved() {
        let sample = Path::new(env!("CARGO_MANIFEST_DIR")).join("../gui/tests/packages");
        let sample = fs::read_dir(sample)
            .unwrap()
            .flatten()
            .map(|entry| entry.path());
        let sample = sample
            .filter(|path| package::is_package(path))
            .min()
            .unwrap();
        let (packages, data) = (tempfile::tempdir().unwrap(), tempfile::tempdir().unwrap());
        fs::copy(&sample, packages.path().join("a.hemupack")).unwrap();
        let catalog = Catalog::new(packages.path().into(), data.path());
        let entry = &catalog.entries()[0];
        let project = catalog.machine(entry).unwrap();
        fs::write(project.with_file_name("saved"), "").unwrap();
        assert_eq!(catalog.machine(entry).unwrap(), project);

        // Another package with the same name does not replace the machine
        let file = fs::File::options()
            .write(true)
            .open(packages.path().join("a.hemupack"));
        file.unwrap().set_modified(UNIX_EPOCH).unwrap();
        let other = catalog.machine(entry).unwrap();
        assert_ne!(other, project);
        assert!(project.with_file_name("saved").exists());
    }
}

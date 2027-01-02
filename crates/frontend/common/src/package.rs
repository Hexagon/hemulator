//! Packages: a project and its files in one `.hemupack` file, to keep, move or
//! share. The format is described in `docs/src/developer/package-format.md`;
//! `AGENTS.md` says what to do when something is added to projects.
//!
//! A package is a zip archive with a project and everything it refers to,
//! wherever the files were. It is never run or changed: [`unpack`] makes a new
//! folder with a project of its own, and [`prepare`] makes a new package.
//!
//! Packages come from other people. One must not reach files outside itself: a
//! mount point with the path of a folder would give a stranger's PC that folder
//! as drive D:. So everything is checked before anything is written.

use crate::hemu_project::{absolute, is_project, HemuProject, VERSION};
use crate::rom_detect::SystemType;
use crate::settings::Settings;
use crate::{
    archive, create_system, machine, media, project, storage, EmulatorSystem, RuntimeState,
};
use emu_core::optical::cue::CueSheet;
use emu_core::MountKind;
use serde::{Deserialize, Serialize};
use std::collections::{BTreeSet, HashMap, HashSet};
use std::fs::{self, File, OpenOptions};
use std::io::{self, BufReader, BufWriter, Read, Write};
use std::path::{Path, PathBuf};
use zip::write::SimpleFileOptions;
use zip::{ZipArchive, ZipWriter};

/// A file of the running system that can go in a package
#[derive(Debug, Clone, PartialEq)]
pub struct PackageItem {
    pub mount_id: String,
    /// Name of the mount point
    pub mount: String,
    pub kind: MountKind,
    /// The file, or the folder that is a drive of the PC
    pub path: PathBuf,
    /// `None` if the file is missing
    pub size: Option<u64>,
    pub included: bool,
    /// Why it is not included unless the user wants it
    pub note: Option<&'static str>,
    /// The other disks in the same archive
    pub others: Option<OtherDisks>,
}

/// Disks that are not in a drive, but in the same archive as one that is: a game
/// can ask for them later.
#[derive(Debug, Clone, PartialEq)]
pub struct OtherDisks {
    pub archive: PathBuf,
    pub paths: Vec<PathBuf>,
    pub size: u64,
    pub included: bool,
}

/// An archive with more disks than this is probably a collection of games, whose
/// other disks only come along if the user wants them.
const MOST_DISKS_OF_A_GAME: usize = 12;
/// With more than this it certainly is.
const MOST_OTHER_DISKS: usize = 100;

/// Extension of the files
pub const EXTENSION: &str = "hemupack";

/// Layout of the container. Almost nothing needs a new one: see [`FEATURES`].
const FORMAT: u32 = 1;
/// What a package can require of its reader, by the names in
/// [`Manifest::requires`]. A name is added for something that an older version
/// would misread or lose, and it is never removed. Only packages that use it
/// name it, so that older versions can open all the others.
const FEATURES: [&str; 4] = [MACHINE_TYPE, PC_ENGINE_DISC, PC_MONOCHROME, CHD];
/// The machine is of a type that older versions would replace by another one.
const MACHINE_TYPE: &str = "machine-type";
/// A PC Engine with a disc or a system card. Older versions have no place for them.
const PC_ENGINE_DISC: &str = "pc-engine-disc";
/// A PC with an MDA or a Hercules. Older versions would put in a CGA.
const PC_MONOCHROME: &str = "pc-monochrome-video";
/// A disc in a CHD file. Older versions would take the file for an ISO.
const CHD: &str = "chd";
const MANIFEST: &str = "hemupack.json";
/// Reserved for save states
const SAVES: &str = "saves";

/// All files of a package. The largest PC has two hard disks of 127 GB and a disc.
/// These limits are not part of the format. They can be raised, never lowered.
const MAX_SIZE: u64 = 512 << 30;
const MAX_FILES: usize = 100_000;
/// The manifest, the project or a CUE sheet
const MAX_TEXT_SIZE: u64 = 1 << 20;
/// Files from here on get the 64-bit form of the zip format. It is needed from
/// 4 GB, also for one that grows a little when it is compressed.
const LARGE_FILE: u64 = 2 << 30;

/// What the package itself is, in [`MANIFEST`]
#[derive(Serialize, Deserialize)]
struct Manifest {
    /// See [`FORMAT`]
    format: u32,
    /// See [`FEATURES`]
    #[serde(default)]
    requires: Vec<String>,
    /// Version of Hemulator, for people
    #[serde(default)]
    made_by: String,
    /// File name of the project
    #[serde(default)]
    project: String,
    /// Files of the mounts that were left out, for the user to add
    #[serde(default)]
    left_out: Vec<String>,
}

/// Whether a file is a package, by its name
pub fn is_package(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default();
    extension.eq_ignore_ascii_case(EXTENSION)
}

/// The files of the running system. What it has written has to be saved first.
pub fn contents(sys: &EmulatorSystem, runtime_state: &RuntimeState) -> Vec<PackageItem> {
    let mut items = Vec::new();
    for point in sys.mount_points() {
        let mounted = runtime_state.current_mounts.get(&point.id);
        let missing = runtime_state.missing_mounts.get(&point.id);
        let Some(path) = mounted.or(missing).map(PathBuf::from) else {
            continue;
        };
        let is_own_save = project::is_own_save(&path.to_string_lossy());
        // A game that has saved nothing gets an empty file. Without it, the
        // unpacked project would use the save file of this one.
        let size = match size(&path) {
            Err(_) if is_own_save => Some(0),
            size => size.ok(),
        };
        let note = if point.kind == MountKind::Firmware {
            Some("ROM of the machine, usually protected by copyright")
        } else if path.is_dir() {
            Some("Your own files")
        } else if is_own_save && media::is_shared_card(&path) {
            Some("Shared by all your games")
        } else {
            None
        };
        let others = other_disks(sys, &point.id, point.kind, &path);
        items.push(PackageItem {
            mount_id: point.id,
            mount: point.name,
            kind: point.kind,
            path,
            size,
            included: note.is_none(),
            note,
            others,
        });
    }
    items
}

/// Choose the settings of the machine alone, or everything that is suggested.
pub fn include_media(items: &mut [PackageItem], yes: bool) {
    for item in items {
        if item.kind != MountKind::Firmware {
            item.included = yes && item.note.is_none();
        }
    }
}

fn other_disks(
    sys: &EmulatorSystem,
    mount_id: &str,
    kind: MountKind,
    path: &Path,
) -> Option<OtherDisks> {
    if !matches!(kind, MountKind::Disk | MountKind::Disc) {
        return None;
    }
    let archive = archive::archive_of(path)?;
    let mut paths = media::choices(sys, mount_id, archive).ok()?;
    paths.retain(|other| other != path);
    if paths.is_empty() || paths.len() > MOST_OTHER_DISKS {
        return None;
    }
    let sizes = paths.iter().map(|path| size(path).ok());
    Some(OtherDisks {
        archive: archive.to_path_buf(),
        size: sizes.sum::<Option<u64>>()?,
        included: paths.len() < MOST_DISKS_OF_A_GAME,
        paths,
    })
}

fn is_cue_sheet(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default();
    extension.eq_ignore_ascii_case("cue")
}

/// Size of a file with those that belong to it, or of a folder
fn size(path: &Path) -> Result<u64, String> {
    if path.is_dir() {
        let mut files = Vec::new();
        list_folder(path, "", &mut files).map_err(|e| e.to_string())?;
        let sizes = files.iter().map(|(_, source)| source.size());
        return sizes.sum::<io::Result<u64>>().map_err(|e| e.to_string());
    }
    let mut size = archive::size(path).map_err(|e| e.to_string())?;
    if is_cue_sheet(path) {
        let sheet = archive::read(path).map_err(|e| e.to_string())?;
        for (name, track) in archive::tracks(path, &sheet)? {
            size += archive::size(&track).map_err(|e| format!("{name}: {e}"))?;
        }
    }
    Ok(size)
}

/// Everything in a folder, with the names below `prefix`. Links are left out, as
/// on the drive of the PC.
fn list_folder(folder: &Path, prefix: &str, files: &mut Vec<(String, Source)>) -> io::Result<()> {
    for entry in fs::read_dir(folder)? {
        let entry = entry?;
        let name = format!("{prefix}{}", entry.file_name().to_string_lossy());
        let kind = entry.file_type()?;
        if kind.is_dir() {
            files.push((name.clone(), Source::Folder));
            list_folder(&entry.path(), &format!("{name}/"), files)?;
        } else if kind.is_file() {
            files.push((name, Source::File(entry.path())));
        }
    }
    Ok(())
}

/// A package that is ready to be written. The system must not write to its files
/// until that is done.
pub struct Package {
    project_name: String,
    project: HemuProject,
    left_out: Vec<String>,
    files: Vec<(String, Source)>,
    has_chd: bool,
}

enum Source {
    Data(Vec<u8>),
    File(PathBuf),
    Folder,
}

impl Source {
    fn size(&self) -> io::Result<u64> {
        match self {
            Source::Data(data) => Ok(data.len() as u64),
            Source::File(path) => archive::size(path),
            Source::Folder => Ok(0),
        }
    }
}

/// Collect a package with the included items. `project` describes the system;
/// `name` is that of the project in the package.
pub fn prepare(
    sys: &EmulatorSystem,
    mut project: HemuProject,
    items: &[PackageItem],
    name: &str,
) -> Result<Package, String> {
    let project_name = format!("{}.hemu", clean_name(name));
    let mut names = Names::in_root();
    names.add(&project_name);
    let mut files = Vec::new();
    let mut left_out = Vec::new();
    let mut packed: HashMap<PathBuf, String> = HashMap::new();
    let mut has_chd = false;
    project.mounts.clear();
    for item in items {
        let file_name = item.path.file_name().unwrap_or_default().to_string_lossy();
        if !item.included {
            // The project says which file the user has to add.
            if item.kind == MountKind::Firmware {
                let name = names.add(&file_name);
                left_out.push(name.clone());
                project.mounts.insert(item.mount_id.clone(), name);
            }
            continue;
        }
        let path = absolute(&item.path);
        has_chd |= item.kind == MountKind::Disc && archive::is_chd(&path);
        let name = match packed.get(&path) {
            Some(name) => name.clone(),
            None if item.others.as_ref().is_some_and(|others| others.included) => {
                has_chd |= add_archive(sys, item, items, &mut names, &mut files, &mut packed)?;
                packed[&path].clone()
            }
            None => {
                let name = add_file(sys, item, &file_name, &mut names, &mut files)
                    .map_err(|e| format!("{}: {e}", item.path.display()))?;
                packed.insert(path, name.clone());
                name
            }
        };
        project.mounts.insert(item.mount_id.clone(), name);
    }
    let sizes = files.iter().map(|(_, source)| source.size());
    let size = sizes.sum::<io::Result<u64>>().map_err(|e| e.to_string())?;
    if size > MAX_SIZE || files.len() > MAX_FILES {
        return Err("the files are too many or too large for a package".into());
    }
    Ok(Package {
        project_name,
        project,
        left_out,
        files,
        has_chd,
    })
}

/// Add a disk and the others in its archive, in a folder of their own. A reader
/// unpacks the whole folder. Returns whether one of the others is a CHD.
fn add_archive(
    sys: &EmulatorSystem,
    item: &PackageItem,
    items: &[PackageItem],
    names: &mut Names,
    files: &mut Vec<(String, Source)>,
    packed: &mut HashMap<PathBuf, String>,
) -> Result<bool, String> {
    let Some(others) = &item.others else {
        return Ok(false);
    };
    let folder = names.add(
        &others
            .archive
            .file_stem()
            .unwrap_or_default()
            .to_string_lossy(),
    );
    let mut disk_names = Names::default();
    let mut has_chd = false;
    // This one first, so that it keeps its name
    for path in std::iter::once(&item.path).chain(&others.paths) {
        let key = absolute(path);
        // One that is in another drive can have changes, or was left out there.
        let in_drive = items.iter().find(|item| absolute(&item.path) == key);
        if packed.contains_key(&key) || in_drive.is_some_and(|item| !item.included) {
            continue;
        }
        let failed = |e: String| format!("{}: {e}", path.display());
        let file_name = path.file_name().unwrap_or_default().to_string_lossy();
        let name = if is_cue_sheet(path) {
            add_disc(path, &file_name, &folder, &mut disk_names, files).map_err(failed)?
        } else {
            let source = match in_drive {
                Some(item) => source_of(sys, item).map_err(failed)?,
                None => Source::File(path.clone()),
            };
            let name = format!("{folder}/{}", disk_names.add(&file_name));
            files.push((name.clone(), source));
            name
        };
        has_chd |= item.kind == MountKind::Disc && archive::is_chd(path);
        packed.insert(key, name);
    }
    Ok(has_chd)
}

/// Add the file or folder of an item, and return its name in the package.
fn add_file(
    sys: &EmulatorSystem,
    item: &PackageItem,
    file_name: &str,
    names: &mut Names,
    files: &mut Vec<(String, Source)>,
) -> Result<String, String> {
    if is_cue_sheet(&item.path) {
        let stem = Path::new(file_name).file_stem().unwrap_or_default();
        let folder = names.add(&stem.to_string_lossy());
        return add_disc(&item.path, file_name, &folder, &mut Names::default(), files);
    }
    let name = names.add(file_name);
    if item.path.is_dir() {
        let mut found = Vec::new();
        list_folder(&item.path, &format!("{name}/"), &mut found).map_err(|e| e.to_string())?;
        let mut lower = HashSet::new();
        for (file, _) in &found {
            if !is_plain(file) || !lower.insert(file.to_lowercase()) {
                return Err(format!("{file} has a name that not every system can use"));
            }
        }
        files.push((name.clone(), Source::Folder));
        files.append(&mut found);
        return Ok(name);
    }
    files.push((name.clone(), source_of(sys, item)?));
    Ok(name)
}

/// The contents of a file that is in the system
fn source_of(sys: &EmulatorSystem, item: &PackageItem) -> Result<Source, String> {
    if media::has_unsaved_file(sys, &item.mount_id) {
        return Err("what the PC has written could not be saved".into());
    }
    if let Some(data) = sys.modified_media(&item.mount_id) {
        // It could not be saved to its file.
        return Ok(Source::Data(data.into_owned()));
    }
    match archive::size(&item.path) {
        Ok(_) => Ok(Source::File(item.path.clone())),
        Err(_) if item.size == Some(0) => Ok(Source::Data(Vec::new())),
        Err(e) => Err(e.to_string()),
    }
}

/// Add a CUE sheet and its tracks to `folder`, which has the files
/// `disc_names`. The sheet is only changed if a track cannot keep its name.
fn add_disc(
    path: &Path,
    file_name: &str,
    folder: &str,
    disc_names: &mut Names,
    files: &mut Vec<(String, Source)>,
) -> Result<String, String> {
    let mut sheet = archive::read(path).map_err(|e| e.to_string())?;
    let sheet_name = disc_names.add(file_name);
    for (track, track_path) in archive::tracks(path, &sheet)? {
        archive::size(&track_path).map_err(|e| format!("{track}: {e}"))?;
        let last = track.rsplit(['/', '\\']).next().unwrap_or(&track);
        let name = disc_names.add(last);
        if name != track {
            sheet = rename_track(&sheet, &track, &name);
        }
        files.push((format!("{folder}/{name}"), Source::File(track_path)));
    }
    let name = format!("{folder}/{sheet_name}");
    files.push((name.clone(), Source::Data(sheet)));
    Ok(name)
}

/// Change the name of a file in the `FILE` lines of a CUE sheet.
fn rename_track(sheet: &[u8], from: &str, to: &str) -> Vec<u8> {
    let text = String::from_utf8_lossy(sheet);
    let lines = text.split_inclusive('\n').map(|line| {
        let command = line
            .trim_start_matches('\u{feff}')
            .split_whitespace()
            .next();
        if !command.is_some_and(|command| command.eq_ignore_ascii_case("FILE")) {
            return line.to_string();
        }
        let quoted = format!("\"{from}\"");
        let from = if line.contains(&quoted) {
            &quoted
        } else {
            from
        };
        line.replacen(from, &format!("\"{to}\""), 1)
    });
    lines.collect::<String>().into_bytes()
}

/// What older versions would get wrong, see [`FEATURES`]
fn requirements(project: &HemuProject, has_chd: bool) -> Vec<String> {
    let system = SystemType::from_name(&project.system);
    let sys = system.map(|system| create_system(system, &Settings::default()));
    let model = sys.map(|sys| machine::model_of_project(project, &sys));
    let has_disc = system == Some(SystemType::PcEngine)
        && ["disc", "bios"]
            .iter()
            .any(|id| project.mounts.contains_key(*id));
    let options = machine::of_project(project);
    let adapter = options
        .get("video_mode")
        .filter(|_| system == Some(SystemType::PC));
    let adapter = adapter.and_then(|name| emu_pc::VideoAdapterType::from_name(name));
    let is_monochrome = adapter.is_some_and(|adapter| adapter.is_monochrome());
    let needs = [
        (matches!(model, Some(Ok(Some(_)))), MACHINE_TYPE),
        (has_disc, PC_ENGINE_DISC),
        (is_monochrome, PC_MONOCHROME),
        (has_chd, CHD),
    ];
    let needed = needs.into_iter().filter(|(is_needed, _)| *is_needed);
    needed.map(|(_, name)| name.to_string()).collect()
}

impl Package {
    /// Write the package. A file that is there is replaced when the new one is
    /// complete. `made_by` is the version of the program.
    pub fn write(self, path: &Path, made_by: &str) -> Result<(), String> {
        storage::replace(path, |file| {
            let mut zip = ZipWriter::new(BufWriter::new(file));
            let manifest = Manifest {
                format: FORMAT,
                requires: requirements(&self.project, self.has_chd),
                made_by: made_by.to_string(),
                project: self.project_name.clone(),
                left_out: self.left_out,
            };
            zip.start_file(MANIFEST, SimpleFileOptions::default())?;
            zip.write_all(&serde_json::to_vec_pretty(&manifest)?)?;
            zip.start_file(self.project_name.as_str(), SimpleFileOptions::default())?;
            zip.write_all(&serde_json::to_vec_pretty(&self.project)?)?;
            for (name, source) in &self.files {
                let options = SimpleFileOptions::default().large_file(source.size()? >= LARGE_FILE);
                if let Source::Folder = source {
                    zip.add_directory(name.as_str(), options)?;
                    continue;
                }
                zip.start_file(name.as_str(), options)?;
                match source {
                    Source::Data(data) => zip.write_all(data)?,
                    Source::File(path) => archive::copy_to(path, &mut zip)?,
                    Source::Folder => {}
                }
            }
            zip.finish()?.flush()?;
            // The user may delete the originals now.
            file.sync_all()
        })
        .map_err(|e| e.to_string())
    }
}

/// Unpack a package to a new folder in `parent`. Returns the project in it.
pub fn unpack(package: &Path, parent: &Path) -> Result<PathBuf, String> {
    let mut package_file = PackageFile::open(package)?;
    let (project, wanted) = package_file.check()?;

    let stem = package.file_stem().unwrap_or_default().to_string_lossy();
    let name = clean_name(&stem);
    // Under another name until it is complete
    let unfinished = free_path(parent, &format!("{name}.hemu-tmp"));
    let failed = |e: io::Error| e.to_string();
    fs::create_dir(&unfinished).map_err(failed)?;
    let unpacked = package_file.extract(&wanted, &unfinished).and_then(|()| {
        let folder = free_path(parent, &name);
        fs::rename(&unfinished, &folder).map_err(failed)?;
        Ok(folder.join(project))
    });
    if unpacked.is_err() {
        let _ = fs::remove_dir_all(&unfinished);
    }
    unpacked
}

/// The system of a package, without unpacking it. `None` if it cannot be opened or is for a
/// system that this version does not have.
pub fn system(package: &Path) -> Option<SystemType> {
    let mut file = PackageFile::open(package).ok()?;
    let manifest = file.find(MANIFEST)?;
    let manifest: Manifest = serde_json::from_slice(&file.read_text(manifest).ok()?).ok()?;
    let project = file.find(&manifest.project)?;
    let project: HemuProject = serde_json::from_slice(&file.read_text(project).ok()?).ok()?;
    SystemType::from_name(&project.system)
}

/// A package that is being read
struct PackageFile {
    zip: ZipArchive<BufReader<File>>,
    /// Names in lower case, with the index in the archive. Those of folders end
    /// with a slash.
    index: HashMap<String, usize>,
}

impl PackageFile {
    fn open(path: &Path) -> Result<Self, String> {
        let file = File::open(path).map_err(|e| e.to_string())?;
        let mut zip = ZipArchive::new(BufReader::new(file)).map_err(|e| e.to_string())?;
        if zip.len() > MAX_FILES + 2 {
            return Err("the package has too many files".into());
        }
        let mut index = HashMap::new();
        for i in 0..zip.len() {
            let entry = zip.by_index_raw(i).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?;
            if index.insert(name.to_lowercase(), i).is_some() {
                return Err(format!("the package has two files named {name}"));
            }
        }
        Ok(Self { zip, index })
    }

    fn find(&self, name: &str) -> Option<usize> {
        self.index.get(&name.to_lowercase()).copied()
    }

    fn read_text(&mut self, index: usize) -> Result<Vec<u8>, String> {
        let entry = self.zip.by_index(index).map_err(|e| e.to_string())?;
        let mut text = Vec::new();
        let read = entry.take(MAX_TEXT_SIZE + 1).read_to_end(&mut text);
        read.map_err(|e| e.to_string())?;
        if text.len() as u64 > MAX_TEXT_SIZE {
            return Err("the package is damaged".into());
        }
        Ok(text)
    }

    /// Check that everything is in the package. Returns the name of the project,
    /// and the files that it needs.
    fn check(&mut self) -> Result<(String, BTreeSet<usize>), String> {
        let manifest = self.find(MANIFEST).ok_or("this is not a package")?;
        let manifest: Manifest = serde_json::from_slice(&self.read_text(manifest)?)
            .map_err(|e| format!("this is not a package ({e})"))?;
        const NEWER: &str = "it was made by a newer version of Hemulator. Update to open it";
        if manifest.format > FORMAT {
            return Err(NEWER.into());
        }
        let mut unknown = manifest.requires;
        unknown.retain(|name| !FEATURES.contains(&name.as_str()));
        if !unknown.is_empty() {
            return Err(format!("{NEWER} (it needs: {})", unknown.join(", ")));
        }
        let name = manifest.project;
        let is_name = is_plain(&name) && !name.contains('/') && is_project(Path::new(&name));
        let project_index = self.find(&name).filter(|_| is_name);
        let project_index = project_index.ok_or("the package has no project")?;
        let project: HemuProject = serde_json::from_slice(&self.read_text(project_index)?)
            .map_err(|e| format!("not a valid project ({e})"))?;
        if project.version > VERSION {
            return Err(NEWER.into());
        }
        let system = SystemType::from_name(&project.system)
            .ok_or_else(|| format!("unknown system: {}", project.system))?;
        machine::model_of_project(&project, &create_system(system, &Settings::default()))?;

        // This does not depend on which mount points there are: they can change
        // from one version to the next.
        let mut wanted = BTreeSet::from([project_index]);
        for file in project.mounts.values() {
            let outside = || format!("the package refers to a file that is not in it: {file}");
            if !is_plain(file) {
                return Err(outside());
            }
            // A folder belongs together: files that this version does not know of
            // come with the one that is mounted.
            let top = file.split('/').next().unwrap_or(file).to_lowercase() + "/";
            let inside = self.index.iter().filter(|(n, _)| n.starts_with(&top));
            wanted.extend(inside.map(|(_, index)| *index));
            if let Some(index) = self.find(file) {
                wanted.insert(index);
                if is_cue_sheet(Path::new(file)) {
                    self.add_tracks(file, index, &mut wanted)?;
                }
                continue;
            }
            let prefix = file.to_lowercase() + "/";
            let is_folder = self.index.keys().any(|name| name.starts_with(&prefix));
            if !is_folder && !manifest.left_out.contains(file) {
                return Err(outside());
            }
        }

        let mut left = MAX_SIZE;
        for &index in &wanted {
            let entry = self.zip.by_index_raw(index).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?;
            if entry.is_symlink() || !is_plain(name.trim_end_matches('/')) {
                return Err(format!(
                    "the package has a file that is not allowed: {name}"
                ));
            }
            let rest = left.checked_sub(entry.size());
            left = rest.ok_or("the package is too large")?;
        }
        Ok((name, wanted))
    }

    /// The tracks of a disc are beside its CUE sheet.
    fn add_tracks(
        &mut self,
        sheet: &str,
        index: usize,
        wanted: &mut BTreeSet<usize>,
    ) -> Result<(), String> {
        let text = self.read_text(index)?;
        let parsed = CueSheet::parse(&String::from_utf8_lossy(&text));
        let folder = sheet.rsplit_once('/').map_or("", |(folder, _)| folder);
        for file in parsed.map_err(|e| format!("{sheet}: {e}"))?.files {
            let name = file.name;
            let path = format!("{folder}/{name}");
            let track = self.find(path.trim_start_matches('/'));
            let track = track.filter(|_| is_plain(&name) && !name.contains('/'));
            wanted.insert(track.ok_or_else(|| {
                format!("the package refers to a file that is not in it: {name}")
            })?);
        }
        Ok(())
    }

    fn extract(&mut self, wanted: &BTreeSet<usize>, folder: &Path) -> Result<(), String> {
        for &index in wanted {
            let mut entry = self.zip.by_index(index).map_err(|e| e.to_string())?;
            let name = entry.name().map_err(|e| e.to_string())?.to_string();
            let failed = |e: io::Error| format!("{name}: {e}");
            let path = folder.join(&name);
            if entry.is_dir() {
                fs::create_dir_all(&path).map_err(failed)?;
                continue;
            }
            fs::create_dir_all(path.parent().unwrap_or(folder)).map_err(failed)?;
            let mut options = OpenOptions::new();
            let file = options.write(true).create_new(true).open(&path);
            let mut file = file.map_err(failed)?;
            // One byte more, to reach the end, where the checksum is checked
            let size = entry.size();
            let mut source = (&mut entry).take(size + 1);
            let copied = storage::copy_with_holes(&mut source, &mut file);
            if copied.map_err(failed)? != size {
                return Err(format!("{name}: the package is damaged"));
            }
        }
        Ok(())
    }
}

/// A path that stays in its folder, with names that every platform can use
fn is_plain(path: &str) -> bool {
    path.split('/').all(|part| clean_name(part) == part)
}

/// A file name that every platform can use
fn clean_name(name: &str) -> String {
    let is_bad = |c: char| c.is_control() || r#"<>:"/\|?*"#.contains(c);
    let name = name.replace(is_bad, "_");
    let name = name.trim_end_matches(['.', ' ']);
    // Devices on Windows, whatever the extension is
    let device = name.split('.').next().unwrap_or_default().trim_end();
    let device = device.to_uppercase();
    let is_numbered = ["COM", "LPT"].iter().any(|port| {
        let number = device.strip_prefix(port);
        number.is_some_and(|n| n.chars().count() == 1 && !n.starts_with(char::is_alphabetic))
    });
    if name.is_empty() || is_numbered || ["CON", "PRN", "AUX", "NUL"].contains(&&*device) {
        return format!("_{name}");
    }
    name.to_string()
}

/// `name` for the first number, then `name 2` and so on, before the extension
fn numbered(name: &str, number: u32) -> String {
    match (number, name.rsplit_once('.')) {
        (1, _) => name.to_string(),
        (n, Some((stem, extension))) if !stem.is_empty() => format!("{stem} {n}.{extension}"),
        (n, _) => format!("{name} {n}"),
    }
}

/// The names in one folder of a package, in lower case
#[derive(Default)]
struct Names(HashSet<String>);

impl Names {
    fn in_root() -> Self {
        Self([MANIFEST, SAVES].map(String::from).into())
    }
}

impl Names {
    /// Returns the name to use: another one if it is taken.
    fn add(&mut self, name: &str) -> String {
        let name = clean_name(name);
        let mut names = (1..).map(|number| numbered(&name, number));
        names
            .find(|name| self.0.insert(name.to_lowercase()))
            .expect("unlimited names")
    }
}

fn free_path(parent: &Path, name: &str) -> PathBuf {
    let mut paths = (1..).map(|number| match number {
        1 => parent.join(name),
        n => parent.join(format!("{name} {n}")),
    });
    paths.find(|path| !path.exists()).expect("unlimited names")
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::archive::write_zip;
    use crate::create_system;
    use crate::settings::Settings;
    use crate::storage::test_dir;
    use emu_core::optical::Disc;

    /// Every folder and file below `dir`, with the contents of the files
    fn files_in(dir: &Path) -> Vec<(String, Vec<u8>)> {
        let mut files = Vec::new();
        list_folder(dir, "", &mut files).unwrap();
        let read = |(name, source)| match source {
            Source::File(path) => (name, fs::read(path).unwrap()),
            _ => (name + "/", Vec::new()),
        };
        let mut files: Vec<_> = files.into_iter().map(read).collect();
        files.sort();
        files
    }

    /// Export the system to `dir/name.hemupack`.
    fn export(
        sys: &EmulatorSystem,
        state: &RuntimeState,
        items: &[PackageItem],
        dir: &Path,
        name: &str,
    ) -> Result<PathBuf, String> {
        let project = project::capture(sys, state, &Settings::default(), (800, 600), dir);
        let path = dir.join(format!("{name}.{EXTENSION}"));
        prepare(sys, project, items, name)?.write(&path, "0.0.0")?;
        Ok(path)
    }

    fn mount(state: &mut RuntimeState, id: &str, path: &Path) {
        state.set_mount(id.into(), path.to_string_lossy().into_owned());
    }

    /// A new mount point, on a new system too, is covered by this test. The files
    /// are all named the same, in folders of their own.
    #[test]
    fn every_mount_point_comes_back_the_same() {
        let dir = test_dir("package-mounts");
        for system in SystemType::ALL {
            let dir = dir.join(system.id());
            let sys = create_system(system, &Settings::default());
            let mut state = RuntimeState::new();
            for point in sys.mount_points() {
                let folder = dir.join(&point.id);
                fs::create_dir_all(&folder).unwrap();
                let mut file = folder.join("same.bin");
                fs::write(&file, &point.id).unwrap();
                if media::takes_folder(&point.id) {
                    file = folder;
                }
                mount(&mut state, &point.id, &file);
            }
            let mut items = contents(&sys, &state);
            assert_eq!(items.len(), sys.mount_points().len());

            // As it is suggested: without the ROMs of the machine
            let package = export(&sys, &state, &items, &dir, "suggested").unwrap();
            let path = unpack(&package, &dir).unwrap();
            let project = HemuProject::load(&path).unwrap();
            for item in &items {
                let id = &item.mount_id;
                let is_firmware = item.kind == MountKind::Firmware;
                let is_folder = media::takes_folder(id);
                assert_eq!(item.included, !is_firmware && !is_folder, "{id}");
                assert_eq!(project.mounts.contains_key(id), !is_folder, "{id}");
                if let Some(file) = project.mounts.get(id) {
                    let exists = path.with_file_name(file).exists();
                    assert_eq!(exists, item.included, "{id}");
                }
            }

            // With everything
            items.iter_mut().for_each(|item| item.included = true);
            let package = export(&sys, &state, &items, &dir, "all").unwrap();
            let path = unpack(&package, &dir).unwrap();
            assert_eq!(path, dir.join("all").join("all.hemu"));
            let project = HemuProject::load(&path).unwrap();
            for point in sys.mount_points() {
                let mut file = path.with_file_name(&project.mounts[&point.id]);
                if media::takes_folder(&point.id) {
                    file = file.join("same.bin");
                }
                assert_eq!(fs::read(file).unwrap(), point.id.as_bytes());
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A new field of a project stops this from compiling. Decide what a package
    /// does with it, see "Project and Package Format" in AGENTS.md: a path in it
    /// has to be packed by `prepare` and checked by `PackageFile::check`.
    #[test]
    fn every_field_of_a_project_is_packed() {
        let dir = test_dir("package-fields");
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        state.input_override = Some(Default::default());
        state.stream = Some("from a newer version".to_string());
        fs::write(dir.join("a.img"), "a").unwrap();
        mount(&mut state, "FloppyA", &dir.join("a.img"));
        let before = project::capture(&sys, &state, &Settings::default(), (800, 600), &dir);
        let package = export(&sys, &state, &contents(&sys, &state), &dir, "a").unwrap();
        let project = HemuProject::load(&unpack(&package, &dir).unwrap()).unwrap();
        let HemuProject {
            version,
            system,
            mounts,
            display,
            input,
            stream,
            machine,
            // Only in files of version 1, which are never written
            boot_priority: _,
            cpu_model: _,
            memory_kb: _,
            video_mode: _,
        } = project;
        assert_eq!(version, before.version);
        assert_eq!(system, before.system);
        assert_eq!(mounts, before.mounts);
        assert_eq!(display, before.display);
        assert_eq!(machine, before.machine);
        assert!(stream.is_some());
        assert_eq!(stream, before.stream);
        let json = |input| serde_json::to_value(input).unwrap();
        assert_eq!(json(input), json(before.input));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn files_are_collected_once_with_names_of_their_own() {
        let dir = test_dir("package-names");
        for (name, text) in [("a/Disk.img", "one"), ("b/disk.img", "two")] {
            fs::create_dir_all(dir.join(name).parent().unwrap()).unwrap();
            fs::write(dir.join(name), text).unwrap();
        }
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        mount(&mut state, "FloppyA", &dir.join("a/Disk.img"));
        mount(&mut state, "FloppyB", &dir.join("b/../a/Disk.img"));
        mount(&mut state, "HardDrive", &dir.join("b/disk.img"));
        let package = export(&sys, &state, &contents(&sys, &state), &dir, "pc").unwrap();
        let path = unpack(&package, &dir).unwrap();
        let project = HemuProject::load(&path).unwrap();
        assert_eq!(project.mounts["FloppyA"], "Disk.img");
        assert_eq!(project.mounts["FloppyB"], "Disk.img");
        assert_eq!(project.mounts["HardDrive"], "disk 2.img");
        assert_eq!(files_in(path.parent().unwrap()).len(), 3);
        assert_eq!(fs::read(path.with_file_name("disk 2.img")).unwrap(), b"two");
        // Again: another machine
        let again = unpack(&package, &dir).unwrap();
        assert_eq!(again, dir.join("pc 2").join("pc.hemu"));
        // The files that were packed are as they were.
        assert_eq!(fs::read(dir.join("a/Disk.img")).unwrap(), b"one");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_disc_brings_its_tracks() {
        let dir = test_dir("package-disc");
        let sheet = b"\xEF\xBB\xBFREM track 1.bin\nFILE \"data/track 1.bin\" BINARY\n TRACK 01 MODE1/2048\n \
                      INDEX 01 00:00:00\nFILE two.bin BINARY\n TRACK 02 AUDIO\n INDEX 01 00:00:00\n";
        let data: Vec<u8> = (0..2048 * 20).map(|i| (i / 2048) as u8).collect();
        let tracks = [("data/track 1.bin", &data[..]), ("TWO.BIN", &[7; 2352 * 3])];
        fs::create_dir_all(dir.join("cd/data")).unwrap();
        fs::write(dir.join("cd/Game.cue"), sheet).unwrap();
        for (name, data) in tracks {
            fs::write(dir.join("cd").join(name), data).unwrap();
        }
        write_zip(
            &dir.join("cd.zip"),
            &[("Game.cue", sheet), ("track 1.bin", tracks[0].1), tracks[1]],
        );
        let sys = create_system(SystemType::PC, &Settings::default());
        for folder in ["cd", "cd.zip"] {
            let mut state = RuntimeState::new();
            mount(&mut state, "CDROM", &dir.join(folder).join("Game.cue"));
            let items = contents(&sys, &state);
            let expected = sheet.len() + data.len() + 2352 * 3;
            assert_eq!(items[0].size, Some(expected as u64));
            let package = export(&sys, &state, &items, &dir, "disc").unwrap();
            let path = unpack(&package, &dir).unwrap();
            let project = HemuProject::load(&path).unwrap();
            assert_eq!(project.mounts["CDROM"], "Game/Game.cue");
            let disc = Disc::open(&path.with_file_name("Game").join("Game.cue")).unwrap();
            assert_eq!(disc.leadout(), 23);
            assert_eq!(disc.read_data(19).unwrap(), [19; 2048]);
            assert_eq!(disc.read_sector(22).unwrap().0, [7; 2352]);
        }

        // A track that is missing: the disc is not complete.
        fs::remove_file(dir.join("cd/TWO.BIN")).unwrap();
        let mut state = RuntimeState::new();
        mount(&mut state, "CDROM", &dir.join("cd/Game.cue"));
        let items = contents(&sys, &state);
        assert_eq!(items[0].size, None);
        let old = fs::read(dir.join("disc.hemupack")).unwrap();
        assert!(export(&sys, &state, &items, &dir, "disc").is_err());
        assert!(fs::read(dir.join("disc.hemupack")).unwrap() == old);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_disk_in_an_archive_is_packed_with_its_changes() {
        let dir = test_dir("package-archive");
        // Of its own, so that no other run has saved to it
        let original = format!("{:?}", std::time::SystemTime::now());
        write_zip(&dir.join("a.zip"), &[("d.img", original.as_bytes())]);
        let disk = dir.join("a.zip").join("d.img");
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        mount(&mut state, "FloppyA", &disk);
        let packed = |name| {
            let package = export(&sys, &state, &contents(&sys, &state), &dir, name).unwrap();
            fs::read_to_string(unpack(&package, &dir).unwrap().with_file_name("d.img")).unwrap()
        };
        assert_eq!(packed("before"), original);
        let copy = archive::save_path(&disk).unwrap();
        storage::write_atomic(&copy, b"changed").unwrap();
        assert_eq!(packed("after"), "changed");
        fs::remove_file(copy).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    /// A game asks for its second disk later, so it comes along with its changes.
    #[test]
    fn the_other_disks_of_an_archive_come_along() {
        let dir = test_dir("package-other-disks");
        // Of its own, so that no other run has saved to it
        let second = format!("{:?}", std::time::SystemTime::now());
        write_zip(
            &dir.join("My Game.zip"),
            &[
                ("disk 1.d64", b"one"),
                ("side b/disk 2.d64", second.as_bytes()),
                ("side c/disk 2.d64", b"three"),
                ("readme.txt", b"text"),
            ],
        );
        let archive = dir.join("My Game.zip");
        let sys = create_system(SystemType::C64, &Settings::default());
        let drive = sys
            .mount_points()
            .into_iter()
            .find(|point| point.extensions.iter().any(|extension| extension == "d64"))
            .unwrap();
        let mut state = RuntimeState::new();
        mount(&mut state, &drive.id, &archive.join("disk 1.d64"));
        let copy = archive::save_path(&archive.join("side b/disk 2.d64")).unwrap();
        storage::write_atomic(&copy, b"two, changed").unwrap();

        let mut items = contents(&sys, &state);
        let others = items[0].others.clone().unwrap();
        assert!(others.included);
        assert_eq!((others.paths.len(), others.size), (2, 12 + 5));
        let package = export(&sys, &state, &items, &dir, "all").unwrap();
        let path = unpack(&package, &dir).unwrap();
        let project = HemuProject::load(&path).unwrap();
        assert_eq!(project.mounts[&drive.id], "My Game/disk 1.d64");
        let expected = [
            ("disk 1.d64", "one"),
            ("disk 2 2.d64", "three"),
            ("disk 2.d64", "two, changed"),
        ];
        let expected = expected.map(|(name, text)| (name.to_string(), text.into()));
        assert_eq!(files_in(&path.with_file_name("My Game")), expected);

        // Only the one in the drive, where it was before there was a choice
        items[0].others.as_mut().unwrap().included = false;
        let package = export(&sys, &state, &items, &dir, "one").unwrap();
        let path = unpack(&package, &dir).unwrap();
        let project = HemuProject::load(&path).unwrap();
        assert_eq!(project.mounts[&drive.id], "disk 1.d64");
        assert_eq!(files_in(path.parent().unwrap()).len(), 2);
        fs::remove_file(copy).unwrap();
        fs::remove_dir_all(dir).unwrap();
    }

    /// Two drives with disks of one archive share its folder. A disk that the
    /// user leaves out does not come along with the other one.
    #[test]
    fn two_drives_share_an_archive() {
        let dir = test_dir("package-two-drives");
        let names = ["a.img", "b.img", "c.img"];
        let archive = dir.join("disks.zip");
        write_zip(&archive, &names.map(|name| (name, name.as_bytes())));
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        mount(&mut state, "FloppyA", &archive.join("a.img"));
        mount(&mut state, "FloppyB", &archive.join("b.img"));
        let mut items = contents(&sys, &state);
        for (name, included, expected) in [("both", true, 3), ("one", false, 2)] {
            let second = items.iter_mut().find(|item| item.mount_id == "FloppyB");
            second.unwrap().included = included;
            let package = export(&sys, &state, &items, &dir, name).unwrap();
            let path = unpack(&package, &dir).unwrap();
            let project = HemuProject::load(&path).unwrap();
            assert_eq!(project.mounts["FloppyA"], "disks/a.img");
            let second = project.mounts.get("FloppyB").map(String::as_str);
            assert_eq!(second, included.then_some("disks/b.img"));
            assert_eq!(files_in(&path.with_file_name("disks")).len(), expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// Discs with tracks of the same name stay apart in the one folder.
    #[test]
    fn all_discs_of_a_game_come_along() {
        let dir = test_dir("package-discs");
        let sheet = b"FILE \"track.bin\" BINARY\n TRACK 01 MODE1/2048\n INDEX 01 00:00:00\n";
        let archive = dir.join("Game.zip");
        write_zip(
            &archive,
            &[
                ("1/disc 1.cue", sheet),
                ("1/track.bin", &[1; 2048 * 4]),
                ("2/disc 2.cue", sheet),
                ("2/track.bin", &[2; 2048 * 4]),
            ],
        );
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        mount(&mut state, "CDROM", &archive.join("1/disc 1.cue"));
        let items = contents(&sys, &state);
        let package = export(&sys, &state, &items, &dir, "game").unwrap();
        let path = unpack(&package, &dir).unwrap();
        for number in [1, 2] {
            let sheet = path.with_file_name(format!("Game/disc {number}.cue"));
            let disc = Disc::open(&sheet).unwrap();
            assert_eq!(disc.read_data(0).unwrap(), [number; 2048]);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_collection_of_games_stays_out() {
        let dir = test_dir("package-collection");
        let sys = create_system(SystemType::PC, &Settings::default());
        for (count, expected) in [(1, None), (3, Some(true)), (40, Some(false)), (200, None)] {
            let names: Vec<_> = (0..count).map(|n| format!("game {n}.img")).collect();
            let files: Vec<_> = names.iter().map(|name| (&**name, &b"x"[..])).collect();
            write_zip(&dir.join("games.zip"), &files);
            let mut state = RuntimeState::new();
            mount(&mut state, "FloppyA", &dir.join("games.zip/game 0.img"));
            let others = contents(&sys, &state)[0].others.clone();
            assert_eq!(others.map(|others| others.included), expected, "{count}");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_machine_can_go_without_its_media() {
        let dir = test_dir("package-machine");
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        for (id, name) in [("BIOS", "bios.bin"), ("HardDrive", "c.img")] {
            fs::write(dir.join(name), name).unwrap();
            mount(&mut state, id, &dir.join(name));
        }
        let suggested = contents(&sys, &state);
        let mut items = suggested.clone();
        include_media(&mut items, false);
        assert!(items.iter().all(|item| !item.included));
        let package = export(&sys, &state, &items, &dir, "machine").unwrap();
        let project = HemuProject::load(&unpack(&package, &dir).unwrap()).unwrap();
        // Its own BIOS is a part of the machine, and is named.
        assert_eq!(project.mounts.keys().collect::<Vec<_>>(), ["BIOS"]);
        let before = project::capture(&sys, &state, &Settings::default(), (800, 600), &dir);
        assert_eq!(project.machine, before.machine);
        include_media(&mut items, true);
        assert_eq!(items, suggested);
        fs::remove_dir_all(dir).unwrap();
    }

    /// Without a file of its own, the unpacked game would save to that of the
    /// first one.
    #[test]
    fn a_game_that_has_not_saved_gets_a_save_file_of_its_own() {
        let dir = test_dir("package-save");
        let mut rom = vec![0u8; 16 + 0x8000 + 0x2000];
        rom[..7].copy_from_slice(&[b'N', b'E', b'S', 0x1A, 2, 1, 2]);
        fs::write(dir.join("a.nes"), &rom).unwrap();
        let sys = create_system(SystemType::NES, &Settings::default());
        let mut state = RuntimeState::new();
        mount(&mut state, "Cartridge", &dir.join("a.nes"));
        let own = crate::save_state::GameSaves::saves_dir().join("no such game/saveram.srm");
        mount(&mut state, "SaveRam", &own);
        let package = export(&sys, &state, &contents(&sys, &state), &dir, "game").unwrap();
        let path = unpack(&package, &dir).unwrap();
        let opened = project::open(&path, &Settings::default()).unwrap();
        assert!(opened.problems.is_empty(), "{:?}", opened.problems);
        let save = opened.runtime_state.get_mount("SaveRam").unwrap();
        assert_eq!(Path::new(save), path.with_file_name("saveram.srm"));
        assert!(opened.sys.is_mounted("SaveRam"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_package_cannot_reach_outside_itself() {
        let dir = test_dir("package-hostile");
        let secret = dir.join("secret.img");
        fs::write(&secret, "secret").unwrap();
        let secret = secret.to_string_lossy().replace('\\', "\\\\");
        let target = dir.join("target");
        fs::create_dir(&target).unwrap();
        let path = dir.join("a.hemupack");
        let manifest = br#"{"format": 1, "project": "a.hemu"}"#;
        let refuse = |files: &[(&str, &[u8])], reason: &str| {
            write_zip(&path, files);
            let error = unpack(&path, &target).unwrap_err();
            assert!(error.contains(reason), "{error}");
            assert!(files_in(&target).is_empty());
        };
        let project =
            |mounts: &str| format!(r#"{{"version": 2, "system": "pc", "mounts": {{{mounts}}}}}"#);

        for file in [
            secret.as_str(),
            "../secret.img",
            "x/../../secret.img",
            "..\\\\secret.img",
            "C:secret.img",
            "/",
            ".",
            "",
            "missing.img",
        ] {
            for id in ["FloppyA", emu_pc::FOLDER_MOUNT] {
                let project = project(&format!(r#""{id}": "{file}""#));
                let files = [(MANIFEST, &manifest[..]), ("a.hemu", project.as_bytes())];
                refuse(&files, "not in it");
            }
        }
        // Not even the name of a file that the user is to add
        let bios = project(r#""BIOS": "../secret.img""#);
        let left_out = br#"{"format": 1, "project": "a.hemu", "left_out": ["../secret.img"]}"#;
        refuse(
            &[(MANIFEST, left_out), ("a.hemu", bios.as_bytes())],
            "not in it",
        );
        for name in ["f/../../out.txt", "f/a:b", "f/NUL.txt", "f/x\\y"] {
            let folder = project(&format!(r#""{}": "f""#, emu_pc::FOLDER_MOUNT));
            refuse(
                &[
                    (MANIFEST, manifest),
                    ("a.hemu", folder.as_bytes()),
                    (name, b"x"),
                ],
                "not allowed",
            );
        }
        let disc = project(r#""CDROM": "a.cue""#);
        for track in [secret.as_str(), "../secret.img", "missing.bin"] {
            let sheet =
                format!("FILE \"{track}\" BINARY\nTRACK 01 MODE1/2048\nINDEX 01 00:00:00\n");
            refuse(
                &[
                    (MANIFEST, manifest),
                    ("a.hemu", disc.as_bytes()),
                    ("a.cue", sheet.as_bytes()),
                ],
                "not in it",
            );
        }

        let empty = project("");
        let newer = br#"{"format": 99, "something": "new"}"#;
        refuse(&[(MANIFEST, newer)], "newer version");
        let feature = br#"{"format": 1, "requires": ["sparse-disks"], "project": "a.hemu"}"#;
        refuse(
            &[(MANIFEST, feature), ("a.hemu", empty.as_bytes())],
            "newer version of Hemulator. Update to open it (it needs: sparse-disks)",
        );
        let newer = br#"{"version": 99, "system": "pc"}"#;
        refuse(&[(MANIFEST, manifest), ("a.hemu", newer)], "newer version");
        let machine = br#"{"version": 2, "system": "pc", "machine": {"machine_type": "Uefi"}}"#;
        refuse(
            &[(MANIFEST, manifest), ("a.hemu", machine)],
            "newer version",
        );
        refuse(&[("a.hemu", empty.as_bytes())], "not a package");
        refuse(&[(MANIFEST, manifest)], "no project");
        let same = [
            (MANIFEST, &manifest[..]),
            ("a.hemu", empty.as_bytes()),
            ("A.hemu", b"{}"),
        ];
        refuse(&same, "two files");

        // What the project does not use is left where it is.
        let files = [
            (MANIFEST, &manifest[..]),
            ("a.hemu", empty.as_bytes()),
            ("../out.txt", b"x"),
            ("saves/state1.json", b"{}"),
        ];
        write_zip(&path, &files);
        let unpacked = unpack(&path, &target).unwrap();
        assert_eq!(files_in(unpacked.parent().unwrap()).len(), 1);
        assert_eq!(files_in(&target).len(), 2);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_versions_are_told_of_a_monochrome_adapter() {
        let dir = test_dir("package-monochrome");
        for (value, requires) in [
            ("CGA", vec![]),
            ("MDA", vec![PC_MONOCHROME]),
            ("Hercules", vec![PC_MONOCHROME]),
        ] {
            let mut sys = create_system(SystemType::PC, &Settings::default());
            sys.set_machine_option("video_mode", value).unwrap();
            sys.set_machine_option("monitor_color", "Amber").unwrap();
            let before = sys.machine_options();
            let package = export(&sys, &RuntimeState::new(), &[], &dir, value).unwrap();
            let mut zip = ZipArchive::new(File::open(&package).unwrap()).unwrap();
            let manifest: Manifest =
                serde_json::from_reader(zip.by_name(MANIFEST).unwrap()).unwrap();
            assert_eq!(manifest.requires, requires);
            let project = unpack(&package, &dir).unwrap();
            let opened = project::open(&project, &Settings::default()).unwrap();
            assert_eq!(opened.sys.machine_options(), before);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_versions_are_told_of_a_machine_type() {
        let dir = test_dir("package-type");
        for (value, requires) in [
            ("Unrestricted", vec![]),
            ("Xt", vec![MACHINE_TYPE]),
            ("Pentium440Bx", vec![MACHINE_TYPE]),
        ] {
            let mut sys = create_system(SystemType::PC, &Settings::default());
            sys.set_machine_option("machine_type", value).unwrap();
            let package = export(&sys, &RuntimeState::new(), &[], &dir, value).unwrap();
            let mut zip = ZipArchive::new(File::open(&package).unwrap()).unwrap();
            let manifest: Manifest =
                serde_json::from_reader(zip.by_name(MANIFEST).unwrap()).unwrap();
            assert_eq!(manifest.requires, requires);
            let project = unpack(&package, &dir).unwrap();
            let opened = project::open(&project, &Settings::default()).unwrap();
            let options = opened.sys.machine_options();
            assert_eq!(
                emu_core::options::machine_model(&options).unwrap().value,
                value
            );
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_pc_engine_brings_its_disc() {
        let dir = test_dir("package-pc-engine");
        let card = include_bytes!("../../../../test_roms/pcengine/cd/card.pce");
        fs::write(dir.join("syscard3.pce"), card).unwrap();
        fs::write(dir.join("a.iso"), vec![0; 2048 * 20]).unwrap();
        for (mounts, requires) in [
            (vec![("Cartridge", "syscard3.pce")], vec![]),
            (
                vec![("bios", "syscard3.pce"), ("disc", "a.iso")],
                vec![PC_ENGINE_DISC],
            ),
        ] {
            let mut sys = create_system(SystemType::PcEngine, &Settings::default());
            sys.set_machine_option("cd_memory", "SuperCdRom").unwrap();
            let mut state = RuntimeState::new();
            for (id, file) in &mounts {
                mount(&mut state, id, &dir.join(file));
            }
            let mut items = contents(&sys, &state);
            // A system card is left out unless the user wants it.
            assert!(items.iter().any(|item| item.included));
            assert_eq!(items[0].mount_id == "Cartridge", requires.is_empty());
            items.iter_mut().for_each(|item| item.included = true);
            let package = export(&sys, &state, &items, &dir, "pce").unwrap();
            let mut zip = ZipArchive::new(File::open(&package).unwrap()).unwrap();
            let manifest: Manifest =
                serde_json::from_reader(zip.by_name(MANIFEST).unwrap()).unwrap();
            assert_eq!(manifest.requires, requires);
            let project = unpack(&package, &dir).unwrap();
            let opened = project::open(&project, &Settings::default()).unwrap();
            assert!(opened.problems.is_empty(), "{:?}", opened.problems);
            assert!(mounts.iter().all(|(id, _)| opened.sys.is_mounted(id)));
            assert!(opened.sys.has_required_mounts() && opened.rom_hash.is_some());
            let options = opened.sys.machine_options();
            let memory = options.iter().find(|option| option.id == "cd_memory");
            assert_eq!(memory.unwrap().value, "SuperCdRom");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn older_versions_are_told_of_a_chd() {
        let dir = test_dir("package-chd");
        let chd = include_bytes!("../../../../test_roms/chd/saturn.chd");
        let iso = include_bytes!("../../../../test_roms/saturn/test.iso");
        write_zip(&dir.join("a.zip"), &[("a.chd", chd), ("a.iso", iso)]);
        // The name does not tell.
        fs::write(dir.join("a.bin"), chd).unwrap();
        fs::write(dir.join("b.iso"), iso).unwrap();
        for (file, requires) in [
            ("a.zip/a.chd", vec![CHD]),
            ("a.bin", vec![CHD]),
            // The other disc in the archive comes along.
            ("a.zip/a.iso", vec![CHD]),
            ("b.iso", vec![]),
        ] {
            let sys = create_system(SystemType::Saturn, &Settings::default());
            let mut state = RuntimeState::new();
            mount(&mut state, "disc", &dir.join(file));
            let package = export(&sys, &state, &contents(&sys, &state), &dir, "a").unwrap();
            let mut zip = ZipArchive::new(File::open(&package).unwrap()).unwrap();
            let manifest: Manifest =
                serde_json::from_reader(zip.by_name(MANIFEST).unwrap()).unwrap();
            assert_eq!(manifest.requires, requires, "{file}");
            let project = unpack(&package, &dir).unwrap();
            let opened = project::open(&project, &Settings::default()).unwrap();
            assert!(opened.problems.is_empty(), "{:?}", opened.problems);
            assert!(opened.sys.is_mounted("disc"));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// What a later version can add without a word in `requires`
    #[test]
    fn unknown_additions_do_not_stop_a_package() {
        let dir = test_dir("package-additions");
        let path = dir.join("a.hemupack");
        let files: [(&str, &[u8]); 5] = [
            (
                MANIFEST,
                br#"{"format": 1, "project": "a.hemu", "left_out": ["key.bin"], "new": {"a": 1}}"#,
            ),
            (
                "a.hemu",
                br#"{"version": 2, "system": "pc", "new": [1], "machine": {"new": "x"},
                    "mounts": {"FloppyA": "a.img", "Nvme1": "disk/a.new", "Keys": "key.bin"}}"#,
            ),
            ("a.img", &[0; 368_640]),
            ("disk/a.new", b"index"),
            ("disk/more/a.part2", b"data"),
        ];
        write_zip(&path, &files);
        let path = unpack(&path, &dir).unwrap();
        let part = path.with_file_name("disk").join("more/a.part2");
        assert_eq!(fs::read(part).unwrap(), b"data");
        let opened = project::open(&path, &Settings::default()).unwrap();
        assert!(opened.sys.is_mounted("FloppyA"));
        // The setting and two mounts
        assert_eq!(opened.problems.len(), 3, "{:?}", opened.problems);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_damaged_package_leaves_nothing() {
        let dir = test_dir("package-damaged");
        let sys = create_system(SystemType::PC, &Settings::default());
        let mut state = RuntimeState::new();
        fs::write(dir.join("a.img"), [5; 5000]).unwrap();
        mount(&mut state, "FloppyA", &dir.join("a.img"));
        let package = export(&sys, &state, &contents(&sys, &state), &dir, "a").unwrap();
        let mut data = fs::read(&package).unwrap();
        let name = data.windows(5).position(|w| w == b"a.img").unwrap();
        data[name + 8] ^= 0x55;
        fs::write(&package, data).unwrap();
        let target = dir.join("target");
        fs::create_dir(&target).unwrap();
        assert!(unpack(&package, &target).is_err());
        assert!(files_in(&target).is_empty());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn names_fit_every_platform() {
        for (name, expected) in [
            ("Disk 1.img", "Disk 1.img"),
            ("åäö (日本).cue", "åäö (日本).cue"),
            ("a:b?.img", "a_b_.img"),
            ("..", "_"),
            ("", "_"),
            ("name. ", "name"),
            ("nul", "_nul"),
            ("Com1.txt", "_Com1.txt"),
            ("Command.com", "Command.com"),
        ] {
            assert_eq!(clean_name(name), expected);
            assert!(is_plain(expected));
        }
        let mut names = Names::in_root();
        assert_eq!(names.add("a.img"), "a.img");
        assert_eq!(names.add("A.IMG"), "A 2.IMG");
        assert_eq!(names.add("Saves"), "Saves 2");
    }
}

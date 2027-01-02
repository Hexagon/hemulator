//! The files of the media in the running system: save files that belong to a game
//! are attached by themselves, and what the guest writes is saved while it runs.

use crate::save_state::{self, GameSaves};
use crate::{archive, storage, EmulatorSystem, RuntimeState};
use emu_core::disk_storage::DiskFile;
use emu_core::printer::Document;
use emu_core::{MountKind, System};
use std::fs;
use std::io::Write;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Keeps the files up to date. Every loop that runs a system calls [`Self::update`]
/// before each frame, and [`flush_disk_images`] at the end.
pub struct MediaFiles {
    last_save: Instant,
}

/// What [`MediaFiles::update`] has to tell
#[derive(Default)]
pub struct Update {
    pub log: Vec<String>,
    /// Files that could not be read or written
    pub errors: Vec<String>,
    /// [`SAVE_INTERVAL`] has passed, and changes were saved
    pub saved: bool,
}

impl Default for MediaFiles {
    fn default() -> Self {
        Self::new()
    }
}

impl MediaFiles {
    pub fn new() -> Self {
        Self {
            last_save: Instant::now(),
        }
    }

    /// Attach the save files of a new game, and save what was written if it is time.
    pub fn update(
        &mut self,
        sys: &mut EmulatorSystem,
        rom_hash: Option<&str>,
        runtime_state: &mut RuntimeState,
    ) -> Update {
        let mut update = Update::default();
        sync_shared_card(sys, runtime_state, &mut update);
        sync_save_ram(sys, rom_hash, runtime_state, &mut update);
        sync_uefi_settings(sys, runtime_state, &mut update);
        sync_n64_controller_paks(sys, rom_hash, runtime_state, &mut update);
        // After the files of a new game are attached
        update.errors.extend(claim_files(sys, runtime_state));
        if self.last_save.elapsed() >= SAVE_INTERVAL {
            self.last_save = Instant::now();
            update.errors.extend(autosave_media(sys, runtime_state));
            let folder = save_folder(sys, runtime_state, false);
            update.log.extend(folder.messages);
            update.errors.extend(folder.errors);
            update.saved = true;
        }
        update.log.extend(save_printouts(sys, false));
        update
    }
}

/// Read the image of a memory card. The first time it gets a file of its own,
/// with the contents of `blank`.
fn read_card(path: &Path, blank: &[u8]) -> Result<Vec<u8>, String> {
    match fs::read(path) {
        Ok(data) if data.len() == blank.len() => Ok(data),
        // The path is last, as the status bar has no room for all of it.
        Ok(data) => Err(format!(
            "the file has {} bytes, not {}: {}",
            data.len(),
            blank.len(),
            path.display()
        )),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {
            storage::write_atomic(path, blank).map_err(|e| format!("{e}: {}", path.display()))?;
            Ok(blank.to_vec())
        }
        Err(e) => Err(format!("{e}: {}", path.display())),
    }
}

/// Insert the memory card `path` in the mount point `id`. If it can't be read,
/// the slot is left empty: the file is not overwritten, and the game says that
/// there is no card instead of saving to one that is lost.
fn insert_card(
    sys: &mut EmulatorSystem,
    id: &str,
    path: &Path,
    blank: &[u8],
    runtime_state: &mut RuntimeState,
    update: &mut Update,
) {
    let name = match id {
        _ if id == MSX2_CLOCK.0 => "settings in the clock",
        _ if id == HIGH_SCORE_CART.0 => "scores of the High Score Cart",
        _ => "memory card",
    };
    let inserted =
        read_card(path, blank).and_then(|image| sys.mount(id, &image).map_err(|e| e.to_string()));
    match inserted {
        Ok(()) => {
            runtime_state.set_mount(id.to_string(), path.to_string_lossy().into_owned());
            update
                .log
                .push(format!("Loaded {name}: {}", path.display()));
        }
        Err(e) => {
            runtime_state.current_mounts.remove(id);
            let _ = sys.unmount(id);
            update.errors.push(format!("No {name}: {e}"));
        }
    }
}

/// Attach the Controller Pak images of the game (`saves/<rom hash>/controller_pak1.mpk`
/// to `controller_pak4.mpk`) to a running N64 system.
///
/// The paks are writable mount points, so what the game writes is saved every
/// [`SAVE_INTERVAL`], on exit, and before the system is replaced. Those of
/// controllers 2-4 are seldom used, and get a file when the game first writes.
fn sync_n64_controller_paks(
    sys: &mut EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &mut RuntimeState,
    update: &mut Update,
) {
    let Some(hash) = rom_hash else {
        return;
    };
    for (channel, id) in emu_n64::CONTROLLER_PAK_MOUNTS.into_iter().enumerate() {
        let EmulatorSystem::N64(n64) = sys else {
            return;
        };
        if !n64.is_mounted("Cartridge") || n64.controller_pak_tag(channel) == Some(hash) {
            continue;
        }
        let is_replaced = n64.controller_pak_tag(channel).is_some();
        n64.set_controller_pak_tag(channel, Some(hash.to_string()));
        if is_replaced {
            // Same system, another game: save the previous game's pak first.
            let saved = flush_disk_images(sys, runtime_state, Some(id));
            update.log.extend(saved);
        }
        let path = GameSaves::saves_dir()
            .join(hash)
            .join(format!("controller_pak{}.mpk", channel + 1));
        let blank = emu_n64::ControllerPak::formatted();
        if channel > 0 && !path.exists() && sys.mount(id, blank.image()).is_ok() {
            runtime_state.set_mount(id.to_string(), path.to_string_lossy().into_owned());
        } else {
            insert_card(sys, id, &path, blank.image(), runtime_state, update);
        }
    }
}

/// Memory cards that all games of a system share: mount point and file. The clock
/// of the MSX2 has a few bytes for the settings of the machine.
const PS1_CARD: (&str, &str) = ("memcard1", "ps1/memcard1.mcr");
const PC_ENGINE_CARD: (&str, &str) = ("memory_base", "pcengine/memory_base.mb128");
const MSX2_CLOCK: (&str, &str) = ("ClockRam", "msx2/clock.ram");
const HIGH_SCORE_CART: (&str, &str) = ("HighScoreRam", "atari7800/high_score_cart.ram");

fn shared_card((_, file): (&str, &str)) -> PathBuf {
    // From its parts, for the separators of Windows
    let path = GameSaves::saves_dir();
    file.split('/').fold(path, |path, part| path.join(part))
}

/// Whether a file is a memory card that all games use
pub fn is_shared_card(path: &Path) -> bool {
    [PS1_CARD, PC_ENGINE_CARD, MSX2_CLOCK, HIGH_SCORE_CART]
        .map(shared_card)
        .contains(&path.to_path_buf())
}

/// Insert the memory card that all games share, unless the user mounted one: slot 1 of the
/// PS1, the Memory Base 128 of the PC Engine when it is connected, the memory in the
/// clock of the MSX2, and that of the High Score Cart of the Atari 7800. The file is created
/// formatted on first use. What games write is saved every [`SAVE_INTERVAL`] while
/// running, and by [`flush_disk_images`] on exit and before the system is replaced.
fn sync_shared_card(
    sys: &mut EmulatorSystem,
    runtime_state: &mut RuntimeState,
    update: &mut Update,
) {
    let card = match sys {
        EmulatorSystem::PS1(_) => PS1_CARD,
        EmulatorSystem::PcEngine(_) => PC_ENGINE_CARD,
        EmulatorSystem::MSX(sys) if sys.model() == emu_msx::Model::Msx2 => MSX2_CLOCK,
        EmulatorSystem::Atari7800(_) => HIGH_SCORE_CART,
        _ => return,
    };
    let (id, _) = card;
    if runtime_state.get_mount(id).is_some() && !sys.is_mounted(id) {
        // The user has taken it away in the settings. A project with its file would put it
        // back.
        update
            .log
            .extend(flush_disk_images(sys, runtime_state, Some(id)));
        runtime_state.current_mounts.remove(id);
    }
    if runtime_state.get_mount(id).is_none() && sys.is_mounted(id) {
        let blank = match sys {
            EmulatorSystem::PS1(_) => emu_ps1::memcard::MemoryCard::formatted().image().to_vec(),
            EmulatorSystem::MSX(_) => vec![0; emu_msx::CLOCK_RAM_SIZE],
            EmulatorSystem::Atari7800(_) => vec![0; emu_atari7800::high_score::RAM_SIZE],
            _ => emu_pcengine::memory_base::MemoryBase::formatted(),
        };
        insert_card(sys, id, &shared_card(card), &blank, runtime_state, update);
    }
}

/// Give a cartridge with a battery its save file `saves/<ROM hash>/saveram.srm`
/// unless the user mounted another one, and save its writes every
/// [`SAVE_INTERVAL`] while running. The file is created when the game
/// first writes to its RAM.
fn sync_save_ram(
    sys: &mut EmulatorSystem,
    rom_hash: Option<&str>,
    runtime_state: &mut RuntimeState,
    update: &mut Update,
) {
    let Some(id) = sys.save_ram_mount() else {
        return;
    };
    let Some(hash) = rom_hash else {
        return;
    };
    if !sys.is_mounted(id) {
        let path = GameSaves::saves_dir()
            .join(hash)
            .join(save_state::SAVE_RAM_FILE);
        // No data leaves the RAM as it is.
        let loaded = match fs::read(&path) {
            Ok(data) => sys.mount(id, &data).map(|_| {
                update.log.push(format!("Save RAM: {}", path.display()));
            }),
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => sys.mount(id, &[]),
            Err(e) => Err(e.into()),
        };
        match loaded {
            Ok(()) => runtime_state.set_mount(id.to_string(), path.to_string_lossy().into_owned()),
            Err(e) => {
                update.errors.push(format!(
                    "Failed to load {}: {}. This game will not be saved",
                    path.display(),
                    e
                ));
                // Without a path nothing overwrites the file, and with a
                // mount it is not tried again.
                runtime_state.current_mounts.remove(id);
                let _ = sys.mount(id, &[]);
            }
        }
    }
}

/// Keep the UEFI settings of a PC (64-bit) in a file next to its hard disk, with the same
/// name, unless the user mounted another one. So a disk that is moved with its file still
/// starts, as most systems store there how they start. The file is created when the
/// firmware first writes.
fn sync_uefi_settings(
    sys: &mut EmulatorSystem,
    runtime_state: &mut RuntimeState,
    update: &mut Update,
) {
    use emu_pc64::{DISK_MOUNT, UEFI_MOUNT};
    let EmulatorSystem::PC64(_) = sys else {
        return;
    };
    if sys.is_mounted(UEFI_MOUNT) && runtime_state.get_mount(UEFI_MOUNT).is_some() {
        return;
    }
    // Those of the last disk are gone with it.
    runtime_state.current_mounts.remove(UEFI_MOUNT);
    let Some(disk) = runtime_state.get_mount(DISK_MOUNT).map(PathBuf::from) else {
        return;
    };
    // Its file could not be used.
    if runtime_state.missing_mounts.contains_key(UEFI_MOUNT) {
        return;
    }
    let Ok(path) = archive::save_path(&disk) else {
        return;
    };
    let path = path.with_extension("nvram");
    if !sys.is_mounted(UEFI_MOUNT) {
        let Ok(data) = fs::read(&path) else {
            return;
        };
        if let Err(e) = sys.mount(UEFI_MOUNT, &data) {
            // The firmware starts with new settings, and the file stays as it is.
            update.errors.push(format!("{}: {e}", path.display()));
            let path = path.to_string_lossy().into_owned();
            let missing = &mut runtime_state.missing_mounts;
            missing.insert(UEFI_MOUNT.to_string(), path);
            return;
        }
        let message = format!("UEFI settings: {}", path.display());
        update.log.push(message);
    }
    let path = path.to_string_lossy().into_owned();
    runtime_state.set_mount(UEFI_MOUNT.to_string(), path);
}

/// Whether a mount point also takes a folder
pub fn takes_folder(mount_id: &str) -> bool {
    mount_id == emu_pc::FOLDER_MOUNT
}

/// The drive of a PC that takes files and folders as a disc
pub const FILES_MOUNT: &str = "CDROM";

/// Whether a dropped file goes in the running system as a file, and does not start as a
/// program or an image of its own: everything for a PC but projects and images.
pub fn is_for_guest(sys: &EmulatorSystem, path: &Path) -> bool {
    const IMAGES: [&str; 10] = [
        "img", "ima", "vhd", "vfd", "iso", "cue", "bin", "chd", "hemu", "hemupack",
    ];
    let extension = path.extension().unwrap_or_default();
    let is_image = IMAGES
        .iter()
        .any(|image| extension.eq_ignore_ascii_case(image));
    matches!(sys, EmulatorSystem::PC(_)) && (path.is_dir() || !is_image)
}

/// The files that can go in a mount point when the user chooses `path`: the file
/// itself, or those in a zip archive that fit.
pub fn choices(sys: &EmulatorSystem, mount_id: &str, path: &Path) -> Result<Vec<PathBuf>, String> {
    // Its ROM sets are archives.
    let takes_archive = matches!(sys, EmulatorSystem::GameAndWatch(_));
    if takes_archive || !archive::is_archive(path) {
        return Ok(vec![path.to_path_buf()]);
    }
    let points = sys.mount_points();
    let point = points.iter().find(|point| point.id == mount_id);
    let extensions = point.iter().flat_map(|point| &point.extensions);
    archive::files(path, &extensions.map(String::as_str).collect::<Vec<_>>())
}

/// A file or folder that has been put in a mount point
pub struct Inserted {
    /// The file that was used, which can be one in an archive
    pub path: PathBuf,
    pub data: Vec<u8>,
    /// For the log
    pub messages: Vec<String>,
}

/// Put a file, or a folder where that is possible, in a mount point. Of an
/// archive with several files that fit, the first is used.
pub fn insert(sys: &mut EmulatorSystem, mount_id: &str, path: &Path) -> Result<Inserted, String> {
    if let (EmulatorSystem::PC(pc), true) = (&mut *sys, path.is_dir() && takes_folder(mount_id)) {
        let messages = pc.mount_folder(path).map_err(|e| e.to_string())?;
        return Ok(Inserted {
            path: path.to_path_buf(),
            data: Vec::new(),
            messages,
        });
    }
    if let (EmulatorSystem::PC(pc), true) = (&mut *sys, path.is_dir() && mount_id == FILES_MOUNT) {
        let messages = pc.insert_files(&[path.to_path_buf()]);
        return Ok(Inserted {
            path: path.to_path_buf(),
            data: Vec::new(),
            messages: messages.map_err(|e| e.to_string())?,
        });
    }
    let path = choices(sys, mount_id, path)?.swap_remove(0);
    if let (EmulatorSystem::PC(pc), true) = (&mut *sys, is_large_disk(mount_id, &path)) {
        let file = DiskFile::open(&path).map_err(|e| e.to_string())?;
        pc.mount_disk_file(mount_id, file)
            .map_err(|e| e.to_string())?;
        return Ok(Inserted {
            path,
            data: Vec::new(),
            messages: Vec::new(),
        });
    }
    if let (EmulatorSystem::PC64(pc), emu_pc64::DISK_MOUNT) = (&mut *sys, mount_id) {
        // One in an archive is read into memory.
        if path.is_file() {
            let file = DiskFile::open(&path).map_err(|e| e.to_string())?;
            pc.mount_disk_file(file).map_err(|e| e.to_string())?;
            return Ok(Inserted {
                path,
                data: Vec::new(),
                messages: Vec::new(),
            });
        }
    }
    let data = match &*sys {
        // It can have more than 4 GB, and is read from its file.
        EmulatorSystem::PC64(_) if mount_id == emu_pc64::DISC_MOUNT && path.is_file() => Vec::new(),
        _ => archive::read(&path).map_err(|e| e.to_string())?,
    };
    sys.mount_file(mount_id, &data, &path)
        .map_err(|e| e.to_string())?;
    Ok(Inserted {
        path,
        data,
        messages: Vec::new(),
    })
}

/// Hard disks from this size are used straight from their file. Smaller ones are
/// read into memory.
const LARGE_DISK: u64 = 2 << 30;

/// Whether a file is a hard disk of a PC that is too large for the memory. In an
/// archive it cannot be read in any order.
pub fn is_large_disk(mount_id: &str, path: &Path) -> bool {
    let is_hard_disk = ["HardDrive", emu_pc::FOLDER_MOUNT].contains(&mount_id);
    is_hard_disk && fs::metadata(path).is_ok_and(|m| m.is_file() && m.len() >= LARGE_DISK)
}

/// Whether a disk that is used from its file has changes that are not in it
pub fn has_unsaved_file(sys: &EmulatorSystem, mount_id: &str) -> bool {
    match sys {
        EmulatorSystem::PC(pc) => pc.is_disk_file_changed(mount_id),
        EmulatorSystem::PC64(pc) => mount_id == emu_pc64::DISK_MOUNT && pc.is_disk_file_changed(),
        _ => false,
    }
}

/// Save what the PC has written to its folder. Without `now`, wait until it has
/// stopped writing.
fn save_folder(
    sys: &mut EmulatorSystem,
    runtime_state: &RuntimeState,
    now: bool,
) -> emu_pc::SyncReport {
    match sys {
        EmulatorSystem::PC(pc) if runtime_state.may_write(emu_pc::FOLDER_MOUNT) => {
            pc.save_folder(now)
        }
        _ => Default::default(),
    }
}

/// Save everything the guest has changed, or only the medium `only`. Done before
/// the media are replaced and before the emulator exits.
pub fn flush_disk_images(
    sys: &mut EmulatorSystem,
    runtime_state: &mut RuntimeState,
    only: Option<&str>,
) -> Vec<String> {
    let mut log = claim_files(sys, runtime_state);
    log.extend(store_disk_pieces(sys, runtime_state).err());
    for mp in sys.mount_points() {
        if only.is_some_and(|o| o != mp.id) || !runtime_state.may_write(&mp.id) {
            continue;
        }
        if let Some(path) = runtime_state.get_mount(&mp.id) {
            if let Some(Ok(message) | Err(message)) = save_medium(sys, &mp, Path::new(path)) {
                log.push(message);
            }
        }
    }
    if only.is_none_or(takes_folder) {
        let folder = save_folder(sys, runtime_state, true);
        log.extend(folder.messages.into_iter().chain(folder.errors));
    }
    if only.is_none() {
        log.extend(save_printouts(sys, true));
    }
    log
}

/// Save what the printer of a PC or an MSX has printed since the last call, each
/// document in a file of its own. With `all`, also the one it is working on.
fn save_printouts(sys: &mut EmulatorSystem, all: bool) -> Vec<String> {
    let (documents, folder) = match sys {
        EmulatorSystem::PC(pc) => (pc.take_printed(all), "pc"),
        EmulatorSystem::MSX(msx) => (msx.take_printed(all), "msx"),
        _ => return Vec::new(),
    };
    let folder = storage::data_dir().join("printouts").join(folder);
    let saved = documents.iter().map(|document| {
        let path = write_printout(&folder, document);
        path.map_or_else(
            |e| format!("Could not save what was printed: {e}"),
            |path| format!("Printed to {}", path.display()),
        )
    });
    saved.collect()
}

/// Write `document` to a new file with the time in its name
fn write_printout(folder: &Path, document: &Document) -> std::io::Result<PathBuf> {
    fs::create_dir_all(folder)?;
    let time = chrono::Local::now().format("%Y%m%d%H%M%S");
    let (extension, content) = document.file();
    let mut number = 1;
    loop {
        let path = folder.join(format!("{time}-{number}.{extension}"));
        match fs::File::create_new(&path) {
            Ok(mut file) => {
                file.write_all(&content)?;
                return Ok(path);
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => number += 1,
            Err(e) => return Err(e),
        }
    }
}

/// Claim the files of new media. Returns what to tell about those that belong to another
/// machine.
fn claim_files(sys: &EmulatorSystem, runtime_state: &mut RuntimeState) -> Vec<String> {
    let taken = runtime_state.claim_files();
    if taken.is_empty() {
        return Vec::new();
    }
    // Nothing writes to the others.
    let points = sys.mount_points().into_iter();
    let points = points.filter(|p| matches!(p.kind, MountKind::Disk | MountKind::Save));
    points
        .filter(|point| taken.contains(&point.id))
        .map(|point| {
            let path = runtime_state.get_mount(&point.id).map(Path::new);
            let file = path.and_then(Path::file_name).unwrap_or_default();
            format!(
                "Changes to {} are not saved: another machine uses {}",
                point.name.trim_end_matches(':'),
                file.to_string_lossy()
            )
        })
        .collect()
}

/// Write one medium to its file if the guest has changed it. One from an archive
/// goes to a file of its own.
fn save_medium(
    sys: &mut EmulatorSystem,
    mount: &emu_core::MountPointInfo,
    path: &Path,
) -> Option<Result<String, String>> {
    let written = match sys {
        EmulatorSystem::PC(pc) if pc.is_disk_file_changed(&mount.id) => {
            pc.save_disk_file(&mount.id).map(|()| path.to_path_buf())
        }
        EmulatorSystem::PC64(pc)
            if mount.id == emu_pc64::DISK_MOUNT && pc.is_disk_file_changed() =>
        {
            pc.save_disk_file().map(|()| path.to_path_buf())
        }
        _ => {
            let image = sys.modified_media(&mount.id)?;
            archive::save_path(path).and_then(|path| {
                match sys.modified_ranges(&mount.id) {
                    Some(ranges) => storage::write_ranges(&path, &image, &ranges)?,
                    None => storage::write_atomic(&path, &image)?,
                }
                Ok(path)
            })
        }
    };
    Some(match written {
        Ok(path) => {
            sys.mark_media_saved(&mount.id);
            Ok(format!("Saved {} to {}", mount.name, path.display()))
        }
        Err(e) => Err(format!(
            "Failed to save {} to {}: {}",
            mount.name,
            path.display(),
            e
        )),
    })
}

/// Before a hard disk of a PC is saved: store what its save states need of the
/// disk as it was
fn store_disk_pieces(sys: &mut EmulatorSystem, runtime_state: &RuntimeState) -> Result<(), String> {
    if !matches!(sys, EmulatorSystem::PC(_)) {
        return Ok(());
    }
    let owner = crate::slots::pc_state_owner(runtime_state);
    crate::slots::store_pc_disk_pieces(sys, owner.as_deref())
}

/// How often changed media are saved while a system runs
const SAVE_INTERVAL: Duration = Duration::from_secs(2);

/// Save what the guest has written to disks, memory cards and battery RAM, so
/// that it is not lost if the emulator does not exit normally. Returns new
/// errors. A file that could not be written is tried again by
/// [`flush_disk_images`] only.
fn autosave_media(sys: &mut EmulatorSystem, runtime_state: &mut RuntimeState) -> Vec<String> {
    let mut errors = claim_files(sys, runtime_state);
    errors.extend(store_disk_pieces(sys, runtime_state).err());
    for mp in sys.mount_points() {
        let Some(path) = runtime_state.get_mount(&mp.id).cloned() else {
            continue;
        };
        if runtime_state.failed_saves.contains(&path) || !runtime_state.may_write(&mp.id) {
            continue;
        }
        if let Some(Err(e)) = save_medium(sys, &mp, Path::new(&path)) {
            errors.push(e);
            runtime_state.failed_saves.insert(path);
        }
    }
    errors
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn each_printout_gets_a_file_of_its_own() {
        let name = format!("hemulator-printouts-{}", std::process::id());
        let folder = std::env::temp_dir().join(name);
        let _ = fs::remove_dir_all(&folder);
        let print = |bytes: &[u8]| {
            let bytes = bytes.to_vec();
            write_printout(&folder, &Document { bytes }).unwrap()
        };
        let files = [print(b"one\r\n"), print(b"two\r\n"), print(b"%!PS three")];
        let contents = files.each_ref().map(|file| fs::read(file).unwrap());
        assert_eq!(contents, [&b"one\n"[..], b"two\n", b"%!PS three"]);
        let types = files.each_ref().map(|file| file.extension().unwrap());
        assert_eq!(types, ["txt", "txt", "ps"]);
        fs::remove_dir_all(&folder).unwrap();
    }

    #[test]
    fn each_n64_controller_keeps_a_pak_for_each_game() {
        let games = ["test-paks-a", "test-paks-b"];
        let dirs = games.map(|game| GameSaves::saves_dir().join(game));
        for dir in &dirs {
            let _ = fs::remove_dir_all(dir);
        }
        let file = |game: usize, pak: usize| dirs[game].join(format!("controller_pak{pak}.mpk"));
        let mut rom = vec![0; 0x2000];
        rom[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
        let start = || {
            let mut n64 = emu_n64::N64System::new();
            n64.mount("Cartridge", &rom).unwrap();
            EmulatorSystem::N64(Box::new(n64))
        };
        let sync = |sys: &mut EmulatorSystem, state: &mut RuntimeState, game: usize| {
            let mut update = Update::default();
            sync_n64_controller_paks(sys, Some(games[game]), state, &mut update);
            assert!(update.errors.is_empty(), "{:?}", update.errors);
        };
        let first_byte = |sys: &EmulatorSystem| match sys {
            EmulatorSystem::N64(n64) => n64.get_mempak_data(1).unwrap()[0],
            _ => unreachable!(),
        };

        let mut state = RuntimeState::new();
        let mut sys = start();
        sync(&mut sys, &mut state, 0);
        assert!(file(0, 1).exists() && !file(0, 2).exists());
        let blank = first_byte(&sys);

        // A pak from a state differs from the file: it is saved
        let saved = blank ^ 0x55;
        let mut other = start();
        let image = vec![saved; emu_n64::CONTROLLER_PAK_SIZE];
        other.mount("ControllerPak2", &image).unwrap();
        let snapshot = other.save_state();
        sys.load_state(&snapshot).unwrap();
        // The other game has paks of its own
        sync(&mut sys, &mut state, 1);
        assert_eq!(fs::read(file(0, 2)).unwrap(), image);
        assert_eq!(first_byte(&sys), blank);
        assert!(!file(1, 2).exists());

        let mut sys = start();
        sync(&mut sys, &mut RuntimeState::new(), 0);
        assert_eq!(first_byte(&sys), saved, "it is there the next time");
        for dir in &dirs {
            fs::remove_dir_all(dir).unwrap();
        }
    }

    #[test]
    fn a_card_that_cannot_be_read_is_not_replaced() {
        let dir = storage::test_dir("card");
        let path = dir.join("saves").join("card.mcr");
        let blank = emu_ps1::memcard::MemoryCard::formatted();
        let id = "memcard1";
        let mut sys = EmulatorSystem::PS1(Box::new(emu_ps1::Ps1System::new()));
        let mut state = RuntimeState::new();
        let mut update = Update::default();

        insert_card(&mut sys, id, &path, blank.image(), &mut state, &mut update);
        assert!(update.errors.is_empty());
        assert_eq!(fs::read(&path).unwrap(), blank.image());
        assert!(sys.is_mounted(id) && state.get_mount(id).is_some());

        fs::write(&path, b"short").unwrap();
        insert_card(&mut sys, id, &path, blank.image(), &mut state, &mut update);
        assert_eq!(update.errors.len(), 1);
        assert_eq!(fs::read(&path).unwrap(), b"short");
        assert!(!sys.is_mounted(id) && state.get_mount(id).is_none());

        // A folder cannot be read.
        assert!(read_card(&dir, blank.image()).is_err());
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn pc_engine_games_share_a_memory_base() {
        let path = shared_card(PC_ENGINE_CARD);
        let _ = fs::remove_file(&path);
        assert!(is_shared_card(&path) && !is_shared_card(Path::new("memory_base.mb128")));
        let (id, _) = PC_ENGINE_CARD;
        let mut state = RuntimeState::new();
        let mut sys = EmulatorSystem::PcEngine(Box::new(emu_pcengine::PcEngineSystem::new()));
        let sync = |sys: &mut EmulatorSystem, state: &mut RuntimeState| {
            let mut update = Update::default();
            sync_shared_card(sys, state, &mut update);
            assert!(update.errors.is_empty(), "{:?}", update.errors);
        };
        sync(&mut sys, &mut state);
        assert!(state.get_mount(id).is_none() && !path.exists());

        sys.set_machine_option(id, "on").unwrap();
        sync(&mut sys, &mut state);
        let mut image = fs::read(&path).unwrap();
        assert_eq!(image, emu_pcengine::memory_base::MemoryBase::formatted());
        assert!(state.get_mount(id).is_some());

        // Another game finds what is in the file.
        image[0x1000] = 0x55;
        fs::write(&path, &image).unwrap();
        let (mut sys, mut state) = (
            EmulatorSystem::PcEngine(Box::new(emu_pcengine::PcEngineSystem::new())),
            RuntimeState::new(),
        );
        sys.set_machine_option(id, "on").unwrap();
        sync(&mut sys, &mut state);
        let EmulatorSystem::PcEngine(system) = &sys else {
            unreachable!()
        };
        assert_eq!(system.memory_base().data(), image);
        // Without it, projects do not have it either.
        sys.set_machine_option(id, "off").unwrap();
        sync(&mut sys, &mut state);
        assert!(state.get_mount(id).is_none());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn msx2_programs_share_the_settings_in_the_clock() {
        let path = shared_card(MSX2_CLOCK);
        let _ = fs::remove_file(&path);
        let (id, _) = MSX2_CLOCK;
        let start = |model| {
            let mut sys = EmulatorSystem::MSX(Box::new(emu_msx::MsxSystem::new(model)));
            let mut state = RuntimeState::new();
            let mut update = Update::default();
            sync_shared_card(&mut sys, &mut state, &mut update);
            assert!(update.errors.is_empty(), "{:?}", update.errors);
            (sys, state)
        };
        let (_, state) = start(emu_msx::Model::Msx);
        assert!(state.get_mount(id).is_none() && !path.exists());

        let (sys, state) = start(emu_msx::Model::Msx2);
        assert_eq!(fs::read(&path).unwrap(), [0; emu_msx::CLOCK_RAM_SIZE]);
        assert!(state.get_mount(id).is_some() && sys.modified_media(id).is_none());

        fs::write(&path, [5; emu_msx::CLOCK_RAM_SIZE]).unwrap();
        let (mut sys, mut state) = start(emu_msx::Model::Msx2);
        assert!(sys.modified_media(id).is_none());
        let EmulatorSystem::MSX(msx) = &sys else {
            unreachable!()
        };
        assert_eq!(msx.clock_ram(), Some([5; emu_msx::CLOCK_RAM_SIZE]));
        // Taken away in the settings, it does not come back
        sys.unmount(id).unwrap();
        for _ in 0..2 {
            sync_shared_card(&mut sys, &mut state, &mut Update::default());
        }
        assert!(state.get_mount(id).is_none() && !sys.is_mounted(id));
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn atari_7800_games_share_a_high_score_cart() {
        let path = shared_card(HIGH_SCORE_CART);
        let _ = fs::remove_file(&path);
        let (id, _) = HIGH_SCORE_CART;
        let mut state = RuntimeState::new();
        let mut sys = EmulatorSystem::Atari7800(Box::new(emu_atari7800::Atari7800System::new()));
        let sync = |sys: &mut EmulatorSystem, state: &mut RuntimeState| {
            let mut update = Update::default();
            sync_shared_card(sys, state, &mut update);
            assert!(update.errors.is_empty(), "{:?}", update.errors);
        };
        sync(&mut sys, &mut state);
        assert!(state.get_mount(id).is_none() && !path.exists());

        sys.mount("HighScoreCart", &[0; emu_atari7800::high_score::ROM_SIZE])
            .unwrap();
        sync(&mut sys, &mut state);
        assert!(path.exists() && state.get_mount(id).is_some());
        sys.unmount("HighScoreCart").unwrap();
        sync(&mut sys, &mut state);
        assert!(state.get_mount(id).is_none());
        fs::remove_file(&path).unwrap();
    }

    #[test]
    fn flush_leaves_unmodified_media_alone() {
        let dir = std::env::temp_dir().join(format!("hemu-flush-{}", std::process::id()));
        fs::create_dir_all(&dir).unwrap();
        let path = dir.join("a.img");
        let original = vec![0x11u8; 1_474_560];
        fs::write(&path, &original).unwrap();

        let mut sys = EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new()));
        let mut state = RuntimeState::new();
        state.set_mount("FloppyA".into(), path.to_string_lossy().into_owned());

        // Mounting is not a guest write: nothing is flushed, the file is untouched
        sys.mount("FloppyA", &[0u8; 1_474_560]).unwrap();
        assert!(flush_disk_images(&mut sys, &mut state, None).is_empty());
        assert_eq!(fs::read(&path).unwrap(), original);

        fs::remove_dir_all(&dir).unwrap();
    }

    /// Boots a disk whose boot sector writes "SAVED" to a file in a folder.
    #[test]
    fn a_folder_is_saved_when_the_pc_has_stopped_writing() {
        let dir = storage::test_dir("folder");
        let folder = dir.join("shared");
        fs::create_dir_all(&folder).unwrap();
        fs::write(folder.join("a.txt"), "empty").unwrap();
        let mut sys = EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new()));
        let mut state = RuntimeState::new();
        let id = emu_pc::FOLDER_MOUNT;
        assert!(insert(&mut sys, "HardDrive", &folder).is_err());
        assert!(insert(&mut sys, id, &folder).unwrap().messages.is_empty());
        state.set_mount(id.into(), folder.to_string_lossy().into_owned());

        // The data starts after the MBR track, boot sector, FATs and root directory
        let sector = 63 + 1 + 2 * 252 + 64;
        #[rustfmt::skip]
        let mut code = vec![
            0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xC0, // DS = ES = 0
            0xBE, 0x40, 0x7C,                   // SI = packet
            0xB4, 0x43, 0xB2, 0x80,             // write sectors to 80h
            0xCD, 0x13, 0xEB, 0xFE,
        ];
        code.resize(0x20, 0);
        code.extend(b"SAVED");
        code.resize(0x40, 0);
        code.extend([16, 0, 1, 0, 0x20, 0x7C, 0, 0]);
        code.extend(u64::to_le_bytes(sector));
        let mut boot = vec![0u8; 1_474_560];
        boot[..code.len()].copy_from_slice(&code);
        boot[510..512].copy_from_slice(&[0x55, 0xAA]);
        sys.mount("FloppyA", &boot).unwrap();
        for _ in 0..310 {
            sys.step_frame().unwrap();
        }
        let text = || fs::read_to_string(folder.join("a.txt")).unwrap();
        // It could write more
        assert!(state.claim_files().is_empty());
        assert!(save_folder(&mut sys, &state, false).messages.is_empty());
        assert_eq!(text(), "empty");
        assert_eq!(save_folder(&mut sys, &state, false).messages.len(), 1);
        assert_eq!(text(), "SAVED");
        assert!(flush_disk_images(&mut sys, &mut state, None).is_empty());
        assert!(sys.modified_media(id).is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// A disk whose boot sector writes "SAVED" to the second sector
    fn saving_disk() -> Vec<u8> {
        #[rustfmt::skip]
        let code = [
            0x31, 0xC0, 0x8E, 0xC0,       // ES = 0
            0xBB, 0x20, 0x7C,             // BX = text
            0xB8, 0x01, 0x03,             // write one sector
            0xB9, 0x02, 0x00, 0x31, 0xD2, // C/H/S 0/0/2 on A:
            0xCD, 0x13, 0xEB, 0xFE,
        ];
        let mut image = vec![0u8; 1_474_560];
        image[..code.len()].copy_from_slice(&code);
        image[0x20..0x25].copy_from_slice(b"SAVED");
        image[510..512].copy_from_slice(&[0x55, 0xAA]);
        image
    }

    fn run_until_saved(sys: &mut EmulatorSystem) {
        for _ in 0..600 {
            sys.step_frame().unwrap();
            if sys.modified_media("FloppyA").is_some() {
                break;
            }
        }
    }

    #[test]
    fn a_disk_in_an_archive_is_saved_beside_it() {
        let dir = storage::test_dir("archive-disk");
        let path = dir.join("game.zip");
        // Of its own, so that no other run has saved to it
        let mut image = saving_disk();
        let unique = format!("{:?}", std::time::SystemTime::now());
        image[1024..1024 + unique.len()].copy_from_slice(unique.as_bytes());
        archive::write_zip(&path, &[("READ.TXT", b"text"), ("Disk 1.img", &image)]);
        let archive_before = fs::read(&path).unwrap();
        let hash = |file: &Inserted| {
            crate::loader::game_hash(crate::rom_detect::SystemType::PC, &file.data, &file.path)
        };

        let mut sys = EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new()));
        let inserted = insert(&mut sys, "FloppyA", &path).unwrap();
        assert_eq!(inserted.path, path.join("Disk 1.img"));
        assert!(inserted.data == image);
        let first_hash = hash(&inserted);
        let mut state = RuntimeState::new();
        let file = inserted.path.to_string_lossy().into_owned();
        state.set_mount("FloppyA".into(), file);
        run_until_saved(&mut sys);
        assert!(autosave_media(&mut sys, &mut state).is_empty());
        assert!(sys.modified_media("FloppyA").is_none());
        assert!(fs::read(&path).unwrap() == archive_before);

        // The next time, the disk has what was saved, and is the same game.
        let again = insert(&mut sys, "FloppyA", &path).unwrap();
        assert_eq!(&again.data[512..517], b"SAVED");
        assert_eq!(hash(&again), first_hash);
        let copy = archive::save_path(&again.path).unwrap();
        assert!(copy.starts_with(GameSaves::saves_dir()));
        fs::remove_file(copy).unwrap();
        fs::remove_dir_all(&dir).unwrap();
    }

    /// Boots a disk of 5 GB whose boot sector writes "SAVED" to its last sector.
    #[test]
    fn a_large_disk_is_saved_to_its_file() {
        let dir = storage::test_dir("large-disk");
        let path = dir.join("c.img");
        let size = 5 << 30;
        #[rustfmt::skip]
        let mut boot = vec![
            0x31, 0xC0, 0x8E, 0xD8, 0x8E, 0xC0, // DS = ES = 0
            0xBE, 0x40, 0x7C,                   // SI = packet
            0xB8, 0x00, 0x43, 0xCD, 0x13,       // write a sector
            0xEB, 0xFE,
        ];
        boot.resize(0x20, 0);
        boot.extend(b"SAVED");
        boot.resize(0x40, 0);
        boot.extend([16, 0, 1, 0, 0x20, 0x7C, 0, 0]);
        boot.extend(u64::to_le_bytes(size / 512 - 1));
        boot.resize(512, 0);
        boot[510..].copy_from_slice(&[0x55, 0xAA]);
        let mut file = fs::File::create(&path).unwrap();
        storage::write_start(&mut file, &boot, size).unwrap();
        drop(file);

        let mut sys = EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new()));
        let mut state = RuntimeState::new();
        let id = "HardDrive";
        assert!(insert(&mut sys, id, &path).unwrap().data.is_empty());
        assert!(sys.is_mounted(id));
        state.set_mount(id.into(), path.to_string_lossy().into_owned());
        assert!((0..600).any(|_| {
            sys.step_frame().unwrap();
            has_unsaved_file(&sys, id)
        }));
        assert!(autosave_media(&mut sys, &mut state).is_empty());
        assert!(!has_unsaved_file(&sys, id));
        assert!(flush_disk_images(&mut sys, &mut state, None).is_empty());
        let mut end = [0; 5];
        let saved = DiskFile::open(&path).unwrap();
        assert!(emu_core::disk_storage::DiskStorage::read_at(
            &saved,
            size - 512,
            &mut end
        ));
        assert_eq!(&end, b"SAVED");
        fs::remove_dir_all(&dir).unwrap();
    }

    #[test]
    fn autosave_writes_what_the_guest_changed() {
        let image = saving_disk();
        let dir = storage::test_dir("autosave");
        let path = dir.join("a.img");
        fs::write(&path, &image).unwrap();
        let mut sys = EmulatorSystem::PC(Box::new(emu_pc::PcSystem::new()));
        let mut state = RuntimeState::new();
        sys.mount("FloppyA", &image).unwrap();
        state.set_mount("FloppyA".into(), path.to_string_lossy().into_owned());
        run_until_saved(&mut sys);
        assert_eq!(
            sys.modified_ranges("FloppyA").unwrap().first(),
            Some(&(0..0x1_0000))
        );

        // A file that cannot be written gives one message, not one every time.
        state.set_mount("FloppyA".into(), dir.to_string_lossy().into_owned());
        assert_eq!(autosave_media(&mut sys, &mut state).len(), 1);
        assert!(autosave_media(&mut sys, &mut state).is_empty());

        state.set_mount("FloppyA".into(), path.to_string_lossy().into_owned());
        assert!(autosave_media(&mut sys, &mut state).is_empty());
        assert_eq!(&fs::read(&path).unwrap()[512..517], b"SAVED");
        assert!(sys.modified_media("FloppyA").is_none());
        fs::remove_dir_all(&dir).unwrap();
    }

    /// The settings of the firmware are in a file next to the disk, and follow it.
    #[test]
    fn uefi_settings_are_next_to_the_disk() {
        use emu_pc64::{DISK_MOUNT, UEFI_MOUNT};
        let dir = storage::test_dir("uefi-settings");
        let mut sys = EmulatorSystem::PC64(Box::default());
        let mut state = RuntimeState::new();
        let mut update = |name: &str, settings: &[u8]| {
            let disk = dir.join(name);
            fs::write(&disk, vec![0; 4096]).unwrap();
            if !settings.is_empty() {
                fs::write(disk.with_extension("nvram"), settings).unwrap();
            }
            insert(&mut sys, DISK_MOUNT, &disk).unwrap();
            let path = disk.to_string_lossy().into_owned();
            state.set_mount(DISK_MOUNT.into(), path);
            let mut files = MediaFiles::new();
            let errors = files.update(&mut sys, None, &mut state).errors;
            // Only once
            assert!(files.update(&mut sys, None, &mut state).errors.is_empty());
            let file = state.get_mount(UEFI_MOUNT).cloned();
            (sys.is_mounted(UEFI_MOUNT), file, errors.len())
        };
        let file = |name: &str| Some(dir.join(name).to_string_lossy().into_owned());
        let settings = emu_pc64::new_settings();
        assert_eq!(update("a.img", &settings), (true, file("a.nvram"), 0));
        // A new disk has none yet.
        assert_eq!(update("b.img", &[]), (false, None, 0));
        assert_eq!(update("c.img", &settings), (true, file("c.nvram"), 0));
        // Something else with that name is left alone.
        assert_eq!(update("d.img", b"notes"), (false, None, 1));
        assert_eq!(fs::read(dir.join("d.nvram")).unwrap(), b"notes");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn only_one_machine_writes_to_a_disk() {
        let dir = storage::test_dir("two-machines");
        let path = dir.join("a.img");
        fs::write(&path, vec![0; 368_640]).unwrap();
        let start = || {
            let mut sys = EmulatorSystem::PC(Box::default());
            let mut state = RuntimeState::new();
            insert(&mut sys, "FloppyA", &path).unwrap();
            state.set_mount("FloppyA".into(), path.to_string_lossy().into_owned());
            let update = MediaFiles::new().update(&mut sys, None, &mut state);
            (sys, state, update.errors)
        };
        let (_sys, first, errors) = start();
        assert!(
            first.may_write("FloppyA") && errors.is_empty(),
            "{errors:?}"
        );
        let (mut sys, mut second, errors) = start();
        assert!(!second.may_write("FloppyA"));
        assert_eq!(errors.len(), 1, "{errors:?}");
        assert!(errors[0].contains("a.img"), "{errors:?}");
        // Told once
        let update = MediaFiles::new().update(&mut sys, None, &mut second);
        assert!(update.errors.is_empty(), "{:?}", update.errors);
        // Its contents are old when the first is gone, so it must be mounted again.
        drop(first);
        second.claim_files();
        assert!(!second.may_write("FloppyA"));
        second.set_mount("FloppyA".into(), path.to_string_lossy().into_owned());
        second.claim_files();
        assert!(second.may_write("FloppyA"));
        fs::remove_dir_all(dir).unwrap();
    }
}

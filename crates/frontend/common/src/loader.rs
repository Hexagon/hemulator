//! Starting a game from a file. The command line, the file dialog and the
//! recent files all go through [`load`].
//!
//! A new system needs nothing here: its game goes in the first of the mount
//! points for games (`project::game_mount`), and a mount point that is
//! required but empty is reported. Only a BIOS that is to be found by its file
//! name has to be added to [`bios_files`].

use crate::archive;
use crate::hemu_project::absolute;
use crate::rom_detect::{
    detect_rom_type_with_extension, is_pc_engine_disc, is_pc_engine_sector, is_ps1_bios_file,
    is_saturn_disc, pc_disk_mount_target, SystemType, UnsupportedRomError,
};
use crate::save_state::GameSaves;
use crate::settings::Settings;
use crate::{c64, create_system, media, project, EmulatorSystem, RuntimeState};
use emu_core::optical::{chd, Disc};
use std::fs;
use std::ops::RangeInclusive;
use std::path::{Path, PathBuf};

/// Larger archives are not looked at as a ROM set of a Game & Watch.
const MAX_ROM_SET_SIZE: u64 = 64 << 20;

/// What to load
pub struct Request<'a> {
    pub path: &'a Path,
    /// The system to use; without one it is found from the file.
    pub system: Option<SystemType>,
    /// The running system. It decides what an ambiguous file is, and a C64
    /// passes its ROMs on to the next one.
    pub current: Option<(&'a EmulatorSystem, &'a RuntimeState)>,
    /// BIOS file chosen by the user, preferred to those next to the game
    pub bios: Option<&'a Path>,
}

/// A system with a game that has not replaced the running one yet
pub struct Loaded {
    pub sys: EmulatorSystem,
    /// Absolute path of the game
    pub path: PathBuf,
    /// Mount points and their files
    mounts: Vec<(String, String)>,
    /// `None` for a PC, whose disks are not a game with saves of its own
    rom_hash: Option<String>,
    message: String,
}

impl Loaded {
    /// Replace the running system. Returns a message for the user.
    pub fn start(
        self,
        sys: &mut EmulatorSystem,
        runtime_state: &mut RuntimeState,
        rom_hash: &mut Option<String>,
    ) -> String {
        *sys = self.sys;
        *rom_hash = self.rom_hash;
        runtime_state.clear_mounts();
        for (id, file) in self.mounts {
            runtime_state.set_mount(id, file);
        }
        self.message
    }
}

/// The games that can be loaded when the user opens `path`: the file itself, or
/// those in a zip archive.
pub fn choices(path: &Path, system: Option<SystemType>) -> Result<Vec<PathBuf>, String> {
    let is_set = || match system {
        Some(system) => system == SystemType::GameAndWatch,
        None => {
            let is_small = fs::metadata(path).is_ok_and(|m| m.len() <= MAX_ROM_SET_SIZE);
            is_small && fs::read(path).is_ok_and(|data| emu_gameandwatch::mame::is_set(&data))
        }
    };
    if !archive::is_archive(path) || is_set() {
        return Ok(vec![path.to_path_buf()]);
    }
    archive::files(path, &archive::GAME_EXTENSIONS)
}

/// Build a system with a game in it. Of an archive with several games, the first
/// is used. After an error the running system is as
/// it was.
pub fn load(request: Request, settings: &Settings) -> Result<Loaded, String> {
    let path = absolute(request.path);
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let failed = |e: &dyn std::fmt::Display| format!("Failed to load {name}: {e}");

    let path = choices(&path, request.system)
        .map_err(|e| failed(&e))?
        .swap_remove(0);
    if matches!(request.system, None | Some(SystemType::PC)) && is_large_pc_disk(&path) {
        return load_large_pc_disk(&path, settings).map_err(|e| failed(&e));
    }
    if request.system == Some(SystemType::PC64) {
        return load_pc64(&path, settings).map_err(|e| failed(&e));
    }
    let data = archive::read(&path).map_err(|e| failed(&e))?;
    let system = match request.system {
        Some(system) => system,
        None => {
            let current = request.current.as_ref().map(|(sys, _)| sys.system_type());
            system_of(&data, &path, current).map_err(|e| failed(&e))?
        }
    };
    match system {
        SystemType::C64 => load_c64(&data, &path, request, settings),
        SystemType::PC => load_pc(&data, &path, request, settings),
        _ => load_game(system, &data, &path, request, settings),
    }
    .map_err(|e| failed(&e))
}

/// The system that a game is for. `current` decides when it can be for several.
pub fn system_of(
    data: &[u8],
    path: &Path,
    current: Option<SystemType>,
) -> Result<SystemType, UnsupportedRomError> {
    let extension = path.extension().and_then(|e| e.to_str());
    if chd::is_chd(data) {
        let disc = archive::peek_disc(path, data).map_err(|e| UnsupportedRomError {
            reason: e.to_string(),
        })?;
        return Ok(system_of_disc(&disc).unwrap_or_else(|| any_system_of_disc(&disc, current)));
    }
    if extension.is_some_and(|e| e.eq_ignore_ascii_case("cue")) {
        let disc = archive::peek_disc(path, data).ok();
        if let Some(system) = disc.as_ref().and_then(system_of_disc) {
            return Ok(system);
        }
    }
    detect_rom_type_with_extension(data, extension, current)
}

/// A system for a disc that does not tell which one it is for
fn any_system_of_disc(disc: &Disc, current: Option<SystemType>) -> SystemType {
    use SystemType::{PcEngine, Saturn, PC, PS1};
    let volume = disc.read_data(16).unwrap_or_default();
    let is_volume = volume.get(1..6) == Some(b"CD001");
    if is_volume && volume[8..].starts_with(b"PLAYSTATION") {
        return PS1;
    }
    match current {
        Some(current @ (PcEngine | Saturn | PC | PS1)) => current,
        _ if is_volume => PC,
        _ => PS1,
    }
}

/// The system that a disc is for, if the start of its tracks tells
fn system_of_disc(disc: &Disc) -> Option<SystemType> {
    if disc.read_data(0).is_ok_and(|data| is_saturn_disc(&data)) {
        return Some(SystemType::Saturn);
    }
    // Only the PC Engine has its data after a track with sound. In an archive that is
    // all there is to see when the tracks share a file.
    let is_data: Vec<bool> = disc.tracks().iter().map(|t| t.kind.is_data()).collect();
    let mut data_tracks = disc.tracks().iter().filter(|t| t.kind.is_data());
    let has_signature = data_tracks.any(|track| {
        let sector = disc.read_data(track.start + 1);
        sector.is_ok_and(|data| is_pc_engine_sector(&data))
    });
    (has_signature || is_data.starts_with(&[false, true])).then_some(SystemType::PcEngine)
}

fn load_game(
    system: SystemType,
    data: &[u8],
    path: &Path,
    request: Request,
    settings: &Settings,
) -> Result<Loaded, String> {
    let mut sys = create_system(system, settings);
    let mut mounts = Vec::new();
    let points = sys.mount_points();
    let bios_point = points.iter().find(|p| p.id.eq_ignore_ascii_case("bios"));

    let is_bios = system == SystemType::PS1 && is_ps1_bios_file(data);
    let game_point = if is_bios {
        bios_point
    } else {
        // A cartridge slot, unless the file is for another one, such as a tape
        let extension = path.extension().unwrap_or_default().to_string_lossy();
        let is_disc = system == SystemType::PcEngine && is_pc_engine_disc(data);
        let takes_file = |p: &emu_core::MountPointInfo| {
            if is_disc {
                return p.kind == emu_core::MountKind::Disc;
            }
            let mut extensions = p.extensions.iter();
            extensions.any(|e| e.eq_ignore_ascii_case(&extension))
        };
        let games = points
            .iter()
            .filter(|p| project::game_mount(&p.id).is_some());
        games.min_by_key(|p| (!takes_file(p), project::game_mount(&p.id)))
    };
    let game_point = game_point.ok_or("this system takes no games")?;

    // The system card brings the CD-ROM unit, which a game on a card does not expect.
    let is_card = system == SystemType::PcEngine && game_point.kind != emu_core::MountKind::Disc;
    let takes_bios = !is_bios && (!is_card || request.bios.is_some());
    if let (Some(point), Some(files), true) = (bios_point, bios_files(system), takes_bios) {
        if let Some((bios, file)) = files.find(request.bios, path) {
            match sys.mount(&point.id, &bios) {
                Ok(()) => mounts.push((point.id.clone(), text(&file))),
                Err(e) => eprintln!("Failed to mount BIOS {}: {e}", file.display()),
            }
        }
    }
    sys.mount_file(&game_point.id, data, path)
        .map_err(|e| e.to_string())?;
    mounts.push((game_point.id.clone(), text(path)));
    mounts.extend(mount_other_half(&mut sys, data.len(), path));

    let name = path.file_name().unwrap_or_default().to_string_lossy();
    let mut message = format!("{}: {name} loaded", system.name());
    // What is needed can depend on the game.
    for point in sys.mount_points().iter().filter(|p| p.required) {
        if !sys.is_mounted(&point.id) {
            message += &format!(
                ". {} is missing: put it next to the game or mount it",
                point.name
            );
        }
    }
    Ok(Loaded {
        sys,
        path: path.to_path_buf(),
        mounts,
        rom_hash: Some(game_hash(system, data, path)),
        message,
    })
}

/// Some arcade games are in two files of the same size, one for each of the computers in
/// the machine. Mount the other one if it is next to `path`.
fn mount_other_half(
    sys: &mut EmulatorSystem,
    size: usize,
    path: &Path,
) -> Option<(String, String)> {
    let mut points = sys.mount_points().into_iter();
    let point = points
        .find(|p| p.required && p.kind == emu_core::MountKind::Game && !sys.is_mounted(&p.id))?;
    let files = fs::read_dir(path.parent()?).ok()?.flatten();
    files
        .filter(|file| file.metadata().is_ok_and(|m| m.len() == size as u64))
        .map(|file| file.path())
        .filter(|file| file != path)
        .find(|file| fs::read(file).is_ok_and(|data| sys.mount(&point.id, &data).is_ok()))
        .map(|file| (point.id.clone(), text(&file)))
}

fn load_pc(
    data: &[u8],
    path: &Path,
    request: Request,
    settings: &Settings,
) -> Result<Loaded, String> {
    let mut sys = create_system(SystemType::PC, settings);
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let extension = match chd::is_chd(data) {
        true => "chd".into(),
        false => extension.to_lowercase(),
    };
    let (point, message) = match pc_disk_mount_target(&extension, data.len()) {
        disc @ ("CDROM", _) => disc,
        // A disk of any kind, next to the one to start from
        _ if request.system.is_some() => ("FloppyB", "PC floppy B: loaded"),
        target => target,
    };
    let mut mounts = Vec::new();
    if !point.is_empty() {
        sys.mount_file(point, data, path)
            .map_err(|e| e.to_string())?;
        mounts.push((point.to_string(), text(path)));
    }
    sys.update_post_screen();
    Ok(Loaded {
        sys,
        path: path.to_path_buf(),
        mounts,
        rom_hash: None,
        message: message.to_string(),
    })
}

/// A disc, or a hard disk
fn load_pc64(path: &Path, settings: &Settings) -> Result<Loaded, String> {
    let mut sys = create_system(SystemType::PC64, settings);
    let extension = path.extension().unwrap_or_default().to_ascii_lowercase();
    let is_disc = ["iso", "cue", "chd"].iter().any(|disc| extension == *disc);
    let point = match is_disc {
        true => emu_pc64::DISC_MOUNT,
        false => emu_pc64::DISK_MOUNT,
    };
    media::insert(&mut sys, point, path)?;
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    Ok(Loaded {
        message: format!("{}: {name} loaded", SystemType::PC64.name()),
        sys,
        path: path.to_path_buf(),
        mounts: vec![(point.to_string(), text(path))],
        rom_hash: None,
    })
}

/// Whether a file is a hard disk that is not read into memory. No other system has
/// media of this size with these names.
fn is_large_pc_disk(path: &Path) -> bool {
    let extension = path.extension().unwrap_or_default().to_string_lossy();
    let (point, _) = pc_disk_mount_target(&extension.to_lowercase(), usize::MAX);
    media::is_large_disk(point, path)
}

fn load_large_pc_disk(path: &Path, settings: &Settings) -> Result<Loaded, String> {
    let (point, message) = pc_disk_mount_target("img", usize::MAX);
    let mut sys = create_system(SystemType::PC, settings);
    media::insert(&mut sys, point, path)?;
    sys.update_post_screen();
    Ok(Loaded {
        sys,
        path: path.to_path_buf(),
        mounts: vec![(point.to_string(), text(path))],
        rom_hash: None,
        message: message.to_string(),
    })
}

fn load_c64(
    data: &[u8],
    path: &Path,
    request: Request,
    settings: &Settings,
) -> Result<Loaded, String> {
    let (current, state) = match request.current {
        Some((EmulatorSystem::C64(sys), state)) => (Some(sys.as_ref()), Some(state)),
        _ => (None, None),
    };
    let bios = request.bios.map(text);
    let loaded = c64::load(data, &text(path), bios.as_deref(), current, settings)?;
    let sys = EmulatorSystem::C64(Box::new(loaded.system));
    let mut mounts = loaded.mounts;
    // ROMs that came from the last machine
    for (id, file) in state.iter().flat_map(|state| &state.current_mounts) {
        if sys.is_mounted(id) && !mounts.iter().any(|(mounted, _)| mounted == id) {
            mounts.push((id.clone(), file.clone()));
        }
    }
    Ok(Loaded {
        sys,
        path: path.to_path_buf(),
        mounts,
        rom_hash: Some(game_hash(SystemType::C64, data, path)),
        message: loaded.message,
    })
}

/// Hash of the game in a file, which its saves belong to. It stays the same for a
/// disk in an archive when the game saves to it.
pub fn game_hash(system: SystemType, data: &[u8], path: &Path) -> String {
    let original = archive::read_original(path);
    let data = original.as_deref().unwrap_or(data);
    let hash = GameSaves::rom_hash(data);
    if system == SystemType::NES && is_european(path) {
        if let Some(former) = former_european_nes_hash(data) {
            if let Err(e) = GameSaves::adopt(&former, &hash) {
                eprintln!("Saves of {former} not taken over: {e}");
            }
        }
    }
    hash
}

/// v0.0.40-4 set the PAL flag in the iNES 1.0 header of European games before
/// it made the hash, so what was saved with it belongs to this one.
fn former_european_nes_hash(data: &[u8]) -> Option<String> {
    let is_ines1 = data.len() > 16 && data[..4] == *b"NES\x1A" && data[7] & 0x0C != 0x08;
    if !is_ines1 || data[9] & 1 != 0 {
        return None;
    }
    let mut data = data.to_vec();
    data[9] |= 1;
    Some(GameSaves::rom_hash(&data))
}

/// Whether a file name has a European region tag: "(E)", "(Europe)", "(PAL)".
/// Few images say so themselves; those that do state their region decide.
pub fn is_european(path: &Path) -> bool {
    let name = path.file_name().unwrap_or_default().to_string_lossy();
    ["(E)", "(Europe", "(PAL)", "(EU)"]
        .iter()
        .any(|tag| name.contains(tag))
}

fn text(path: &Path) -> String {
    path.to_string_lossy().into_owned()
}

/// How to recognize the BIOS of a system
struct BiosFiles {
    /// File names, the best first
    names: &'static [&'static str],
    sizes: RangeInclusive<usize>,
}

/// BIOS files that are looked for next to a game
fn bios_files(system: SystemType) -> Option<BiosFiles> {
    let (names, sizes): (&[&str], _) = match system {
        SystemType::Atari5200 => (
            &[
                "5200.rom",
                "5200.bin",
                "ataribas.rom",
                "bios.rom",
                "bios.bin",
            ],
            0x800..=0x800,
        ),
        // The built-in one runs nearly everything, but not all
        SystemType::Atari800 => (
            &["atarixl.rom", "atariosb.rom", "atariosa.rom"],
            0x2800..=0x4000,
        ),
        // Only if chosen: it does nothing for the games, and does not start
        // homebrew without a signature
        SystemType::Atari7800 => (&[], 0x1000..=0x4000),
        // Only if chosen: C-BIOS is built in
        SystemType::MSX | SystemType::MSX2 => (&[], 0x8000..=0x8000),
        SystemType::SMS => (
            &["bios.sms", "sms.rom", "sms.bin", "bios.rom", "bios.bin"],
            1..=0x4_0000,
        ),
        SystemType::ColecoVision => (
            &[
                "ColecoVision BIOS (1982).col",
                "coleco.rom",
                "coleco.bin",
                "bios.rom",
                "bios.bin",
            ],
            0x2000..=0x2000,
        ),
        SystemType::PS1 => (
            &[
                "scph1001.bin",
                "scph5501.bin",
                "scph5500.bin",
                "scph5502.bin",
                "scph7001.bin",
                "scph7502.bin",
                "ps1.bin",
                "psx.bin",
                "bios.bin",
                "bios.rom",
            ],
            0x8_0000..=0x8_0000,
        ),
        SystemType::Saturn => (
            &[
                "saturn_bios.bin",
                "saturn.bin",
                "sega_101.bin",
                "mpr-17933.bin",
                "bios.bin",
                "bios.rom",
            ],
            0x8_0000..=0x8_0000,
        ),
        // System cards, the newest first. They are cards like the games.
        SystemType::PcEngine => (
            &[
                "syscard3.pce",
                "syscard3u.pce",
                "[BIOS] Super CD-ROM System (Japan) (v3.0).pce",
                "[BIOS] TurboGrafx CD Super System Card (USA) (v3.0).pce",
                "Super CD-ROM System (Japan) (v3.0).pce",
                "TurboGrafx CD Super System Card (USA) (v3.0).pce",
                "syscard2.pce",
                "syscard2u.pce",
                "syscard1.pce",
                "syscard.pce",
                "bios.pce",
                "bios.bin",
            ],
            0x2000..=0x4_0200,
        ),
        _ => return None,
    };
    Some(BiosFiles { names, sizes })
}

impl BiosFiles {
    /// The file chosen by the user if it fits, or else one next to the game
    fn find(&self, chosen: Option<&Path>, game: &Path) -> Option<(Vec<u8>, PathBuf)> {
        if let Some(chosen) = chosen {
            match self.read(chosen) {
                Ok(data) => return Some((data, absolute(chosen))),
                Err(e) => eprintln!("BIOS {} not used: {e}", chosen.display()),
            }
        }
        let folder = archive::folder(game);
        let files = self.names.iter().map(|name| folder.join(name));
        files
            .filter(|file| file != game)
            .find_map(|file| Some((self.read(&file).ok()?, file)))
    }

    fn read(&self, file: &Path) -> Result<Vec<u8>, String> {
        let size = fs::metadata(file).map_err(|e| e.to_string())?.len();
        if !usize::try_from(size).is_ok_and(|size| self.sizes.contains(&size)) {
            return Err(format!("wrong size for this system ({size} bytes)"));
        }
        fs::read(file).map_err(|e| e.to_string())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::storage::test_dir;

    #[test]
    fn a_large_disk_starts_a_pc() {
        let dir = test_dir("large-pc-disk");
        let path = dir.join("Windows.IMG");
        let mut file = fs::File::create(&path).unwrap();
        crate::storage::write_start(&mut file, b"start", 9 << 30).unwrap();
        for system in [None, Some(SystemType::PC)] {
            let request = Request {
                path: &path,
                system,
                current: None,
                bios: None,
            };
            let loaded = load(request, &Settings::default()).unwrap();
            assert_eq!(loaded.sys.system_type(), SystemType::PC);
            assert!(loaded.sys.is_mounted("HardDrive"));
            assert_eq!(loaded.mounts[0].0, "HardDrive");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// What the clocks of each system give, by documentation of its video chip
    #[test]
    fn systems_run_at_their_own_speed() {
        for (system, rate) in [
            (SystemType::NES, 60.0988),
            (SystemType::GameBoy, 59.7275),
            (SystemType::GBA, 59.7275),
            (SystemType::Atari2600, 59.9227),
            (SystemType::Atari5200, 59.9227),
            (SystemType::Atari800, 59.9227),
            (SystemType::Atari7800, 59.9584),
            (SystemType::PC, 60.0),
            (SystemType::SNES, 60.0988),
            (SystemType::N64, 60.0),
            (SystemType::SMS, 59.9227),
            (SystemType::SG1000, 59.9227),
            (SystemType::MSX, 59.9227),
            (SystemType::MSX2, 59.9227),
            (SystemType::ColecoVision, 59.9227),
            (SystemType::MegaDrive, 59.9227),
            (SystemType::PcEngine, 60.0545),
            (SystemType::C64, 50.1245),
            (SystemType::Chip8, 60.0),
        ] {
            let hz = crate::create_system(system, &Settings::default()).frame_rate_hz();
            assert!((hz - rate).abs() < 0.001, "{system:?} runs at {hz} Hz");
        }
    }

    /// The region comes from the file name, and leaves the hash alone.
    #[test]
    fn european_master_system_game_runs_as_pal() {
        let dir = test_dir("loader-european-sms");
        let (_, data) = sample(SystemType::SMS);
        for (name, rate) in [
            ("Game (USA, Europe).sms", 59.92),
            ("Game (Europe).sms", 49.70),
        ] {
            let path = dir.join(name);
            fs::write(&path, &data).unwrap();
            let hz = open(request(&path)).unwrap().sys.frame_rate_hz();
            assert!((hz - rate).abs() < 0.01, "{name} runs at {hz} Hz");
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn european_nes_game_runs_as_pal_and_keeps_its_saves() {
        use emu_core::apu::TimingMode;
        let dir = test_dir("loader-european");
        let (_, mut data) = sample(SystemType::NES);
        data[16..32].copy_from_slice(b"loader-european!");
        let hash = GameSaves::rom_hash(&data);
        let former = former_european_nes_hash(&data).unwrap();
        let folders = [&hash, &former].map(|hash| GameSaves::saves_dir().join(hash));
        folders.iter().for_each(|dir| drop(fs::remove_dir_all(dir)));
        // Saved with v0.0.40-4
        GameSaves::of(&former).save(1, b"state").unwrap();

        for (name, timing) in [
            ("Game (USA).nes", TimingMode::Ntsc),
            ("Game (Europe).nes", TimingMode::Pal),
        ] {
            let path = dir.join(name);
            fs::write(&path, &data).unwrap();
            let loaded = open(request(&path)).unwrap();
            assert_eq!(loaded.rom_hash.as_ref(), Some(&hash));
            let EmulatorSystem::NES(nes) = &loaded.sys else {
                panic!("not a NES");
            };
            assert_eq!(nes.timing(), timing);
            let saved = GameSaves::of(&hash).load(1).is_ok();
            assert_eq!(saved, timing == TimingMode::Pal);
        }
        folders
            .iter()
            .for_each(|dir| fs::remove_dir_all(dir).unwrap());
        fs::remove_dir_all(dir).unwrap();
    }

    fn request(path: &Path) -> Request<'_> {
        Request {
            path,
            system: None,
            current: None,
            bios: None,
        }
    }

    fn open(request: Request) -> Result<Loaded, String> {
        load(request, &Settings::default())
    }

    fn file_of<'a>(loaded: &'a Loaded, id: &str) -> Option<&'a Path> {
        let mount = loaded.mounts.iter().find(|m| m.0 == id)?;
        Some(Path::new(&mount.1))
    }

    /// A file that is accepted by the system, and its name
    fn sample(system: SystemType) -> (&'static str, Vec<u8>) {
        let mut data = vec![0u8; 0x8000];
        let name = match system {
            SystemType::NES => {
                data.resize(16 + 0x8000 + 0x2000, 0);
                data[..6].copy_from_slice(b"NES\x1A\x02\x01");
                "a.nes"
            }
            SystemType::GameBoy => {
                data[0x104..0x108].copy_from_slice(&[0xCE, 0xED, 0x66, 0x66]);
                "a.gb"
            }
            SystemType::GBA => "a.gba",
            SystemType::NDS => "a.nds",
            SystemType::Atari2600 => {
                data.truncate(4096);
                "a.a26"
            }
            SystemType::Atari5200 => "a.a52",
            SystemType::Atari800 => {
                data[..6].copy_from_slice(&[0xFF, 0xFF, 0x00, 0x20, 0x00, 0x20]);
                "a.xex"
            }
            SystemType::Atari7800 => "a.a78",
            SystemType::PC => {
                data.resize(1_474_560, 0);
                "a.img"
            }
            SystemType::SNES => "a.sfc",
            SystemType::N64 => {
                data[..4].copy_from_slice(&[0x80, 0x37, 0x12, 0x40]);
                "a.z64"
            }
            SystemType::SMS => "a.sms",
            SystemType::GameGear => "a.gg",
            SystemType::SG1000 => "a.sg",
            SystemType::SC3000 => "a.sc",
            SystemType::MSX => "a.mx1",
            SystemType::MSX2 => {
                data[..4].copy_from_slice(b"AB\x10\x40");
                "a.rom"
            }
            SystemType::MegaDrive => {
                data[0x100..0x104].copy_from_slice(b"SEGA");
                "a.md"
            }
            SystemType::PS1 => {
                data.truncate(0x1000);
                data[..8].copy_from_slice(b"PS-X EXE");
                data[0x10..0x14].copy_from_slice(&0x8001_0000u32.to_le_bytes());
                data[0x18..0x1C].copy_from_slice(&0x8001_0000u32.to_le_bytes());
                data[0x1C..0x20].copy_from_slice(&0x800u32.to_le_bytes());
                "a.exe"
            }
            SystemType::Saturn => {
                data = include_bytes!("../../../../test_roms/saturn/test.iso").to_vec();
                "a.iso"
            }
            SystemType::ColecoVision => "a.col",
            SystemType::PcEngine => "a.pce",
            SystemType::C64 => {
                data = vec![1, 8, 0, 0];
                "a.prg"
            }
            SystemType::Chip8 => {
                data = vec![0x12, 0x00];
                "a.ch8"
            }
            SystemType::Starling => {
                data = b"function draw() cls(1) end".to_vec();
                "a.s16"
            }
            SystemType::GameAndWatch => unreachable!("needs a ROM set"),
            SystemType::PC64 => unreachable!("has to be chosen"),
        };
        (name, data)
    }

    #[test]
    fn every_system_starts_from_a_file() {
        let dir = test_dir("loader-systems");
        for system in SystemType::ALL {
            if [SystemType::GameAndWatch, SystemType::PC64].contains(&system) {
                continue;
            }
            let (name, data) = sample(system);
            let path = dir.join(name);
            fs::write(&path, &data).unwrap();
            // Found from the file, and chosen by the user
            for chosen in [None, Some(system)] {
                let loaded = open(Request {
                    system: chosen,
                    ..request(&path)
                });
                let loaded = loaded.unwrap_or_else(|e| panic!("{system:?}: {e}"));
                assert_eq!(loaded.sys.system_type(), system);
                assert_eq!(loaded.rom_hash.is_some(), system != SystemType::PC);
                let (id, file) = loaded.mounts.last().unwrap();
                assert!(loaded.sys.is_mounted(id), "{system:?}: {id}");
                assert_eq!(Path::new(file), absolute(&path));
            }
        }
        fs::remove_dir_all(dir).unwrap();
    }

    /// A disk and a disc are for the older PC, unless the user chooses this one.
    #[test]
    fn a_pc_64_bit_starts_from_a_disk_or_a_disc() {
        let dir = test_dir("loader-pc64");
        for (name, size, mount) in [
            ("disk.img", 1 << 20, emu_pc64::DISK_MOUNT),
            ("disc.iso", 20 * 2048, emu_pc64::DISC_MOUNT),
        ] {
            let path = dir.join(name);
            fs::write(&path, vec![0; size]).unwrap();
            let loaded = open(Request {
                system: Some(SystemType::PC64),
                ..request(&path)
            });
            let loaded = loaded.unwrap();
            assert_eq!(loaded.sys.system_type(), SystemType::PC64);
            assert!(loaded.sys.is_mounted(mount), "{name}");
            assert_eq!(file_of(&loaded, mount), Some(&*path));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn games_start_from_an_archive() {
        let dir = test_dir("loader-archive");
        let (_, nes) = sample(SystemType::NES);
        let zip = dir.join("Game.zip");
        archive::write_zip(
            &zip,
            &[("Read me.txt", b"text"), ("Game (Europe).nes", &nes)],
        );
        for path in [&zip, &zip.join("Game (Europe).nes")] {
            let loaded = open(request(path)).unwrap();
            assert_eq!(loaded.path, absolute(&zip.join("Game (Europe).nes")));
            assert_eq!(file_of(&loaded, "Cartridge"), Some(&*loaded.path));
            // Like the same file outside the archive
            assert_eq!(loaded.rom_hash, Some(GameSaves::rom_hash(&nes)));
            assert!((loaded.sys.frame_rate_hz() - 50.0).abs() < 0.1);
        }

        // A BIOS is found next to the archive.
        let zip = dir.join("b.zip");
        archive::write_zip(&zip, &[("b/b.col", &[0u8; 0x2000])]);
        fs::write(dir.join("coleco.rom"), [0u8; 0x2000]).unwrap();
        let loaded = open(request(&zip)).unwrap();
        assert_eq!(loaded.sys.system_type(), SystemType::ColecoVision);
        assert!(loaded.sys.is_mounted("BIOS"));

        // Of several, the first
        let zip = dir.join("c.zip");
        let (_, chip8) = sample(SystemType::Chip8);
        archive::write_zip(&zip, &[("2.ch8", &chip8), ("1.ch8", &chip8)]);
        assert_eq!(choices(&zip, None).unwrap().len(), 2);
        assert!(open(request(&zip)).unwrap().path.ends_with("1.ch8"));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_bios_is_found_next_to_the_game_or_chosen() {
        let dir = test_dir("loader-bios");
        let game = dir.join("a.col");
        fs::write(&game, [0u8; 0x2000]).unwrap();
        let loaded = open(request(&game)).unwrap();
        assert!(loaded.message.contains("BIOS"), "{}", loaded.message);

        // Of another system
        fs::write(dir.join("coleco.rom"), [0u8; 0x4000]).unwrap();
        fs::write(dir.join("bios.bin"), [0u8; 0x2000]).unwrap();
        let loaded = open(request(&game)).unwrap();
        assert!(file_of(&loaded, "BIOS").unwrap().ends_with("bios.bin"));
        assert!(!loaded.message.contains("BIOS"), "{}", loaded.message);

        let chosen = dir.join("mine.rom");
        for (size, used) in [(0x2000, "mine.rom"), (0x100, "bios.bin")] {
            fs::write(&chosen, vec![0u8; size]).unwrap();
            let loaded = open(Request {
                bios: Some(&chosen),
                ..request(&game)
            });
            assert!(file_of(&loaded.unwrap(), "BIOS").unwrap().ends_with(used));
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_kind_of_file_selects_the_mount() {
        let dir = test_dir("loader-tape");
        let path = dir.join("a.CAS");
        fs::write(&path, emu_core::cassette::cas::SIGNATURE).unwrap();
        let loaded = open(request(&path)).unwrap();
        assert_eq!(loaded.sys.system_type(), SystemType::MSX);
        assert!(file_of(&loaded, "Tape").is_some());
        let path = dir.join("a.dsk");
        fs::write(&path, emu_msx::create_disk(1)).unwrap();
        let loaded = open(request(&path)).unwrap();
        assert!(file_of(&loaded, "DiskA").is_some());
        let path = dir.join("a.atr");
        fs::write(&path, emu_atari800::Atari800System::blank_disk()).unwrap();
        let loaded = open(request(&path)).unwrap();
        assert!(file_of(&loaded, "Disk1").is_some());
        let path = dir.join("b.cas");
        let tape = include_bytes!("../../../../test_roms/atari800/test.cas");
        fs::write(&path, tape).unwrap();
        let loaded = open(request(&path)).unwrap();
        assert!(file_of(&loaded, "Cassette").is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn the_extension_selects_the_supergrafx() {
        let dir = test_dir("loader-supergrafx");
        let card = include_bytes!("../../../../test_roms/pcengine/test.pce");
        for (name, expected) in [
            ("a.pce", emu_pcengine::Model::PcEngine),
            ("a.SGX", emu_pcengine::Model::SuperGrafx),
        ] {
            let path = dir.join(name);
            fs::write(&path, card).unwrap();
            let loaded = open(request(&path)).unwrap();
            let EmulatorSystem::PcEngine(sys) = &loaded.sys else {
                panic!("{name} runs on {}", loaded.sys.display_name());
            };
            assert_eq!(sys.model(), expected);
        }
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn discs_of_the_pc_engine() {
        let dir = test_dir("loader-pc-engine-disc");
        // Three sectors of sound, and data with the name of the console in its second
        // sector
        let sound = vec![0; 2352 * 3];
        let mut data = vec![0; 2048 * 20];
        data[0x820..0x837].copy_from_slice(b"PC Engine CD-ROM SYSTEM");
        let mut raw = sound.clone();
        raw.resize(sound.len() + 2352 * 20, 0);
        let sheet = "FILE \"a.bin\" BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
            FILE \"b.iso\" BINARY\nTRACK 02 MODE1/2048\nINDEX 01 00:00:00\n";
        let one_file = "FILE \"c.bin\" BINARY\nTRACK 01 AUDIO\nINDEX 01 00:00:00\n\
            TRACK 02 MODE1/2352\nINDEX 01 00:00:03\n";
        fs::write(dir.join("a.bin"), &sound).unwrap();
        fs::write(dir.join("b.iso"), &data).unwrap();
        fs::write(dir.join("a.cue"), sheet).unwrap();
        archive::write_zip(
            &dir.join("c.zip"),
            &[("c.cue", one_file.as_bytes()), ("c.bin", &raw)],
        );
        for name in ["a.cue", "b.iso", "c.zip"] {
            let path = dir.join(name);
            let loaded = open(request(&path)).unwrap();
            assert_eq!(loaded.sys.system_type(), SystemType::PcEngine, "{name}");
            assert!(file_of(&loaded, "disc").is_some(), "{name}");
            assert!(!loaded.sys.has_required_mounts());
            let message = &loaded.message;
            assert!(message.contains("System Card is missing"), "{message}");
        }
        // With a system card next to it, or one that the user chose
        let card = include_bytes!("../../../../test_roms/pcengine/cd/card.pce");
        fs::create_dir(dir.join("other")).unwrap();
        let chosen = dir.join("other/mine.pce");
        fs::write(&chosen, card).unwrap();
        fs::write(dir.join("syscard3.pce"), card).unwrap();
        let path = dir.join("a.cue");
        for bios in [None, Some(&*chosen)] {
            let loaded = open(Request {
                bios,
                ..request(&path)
            });
            let loaded = loaded.unwrap();
            let expected = bios.unwrap_or(&dir.join("syscard3.pce")).to_path_buf();
            assert_eq!(file_of(&loaded, "bios"), Some(&*absolute(&expected)));
            assert!(loaded.sys.has_required_mounts());
            assert!(!loaded.message.contains("missing"), "{}", loaded.message);
        }
        // A game on a card does without it.
        let path = dir.join("game.pce");
        fs::write(
            &path,
            include_bytes!("../../../../test_roms/pcengine/test.pce"),
        )
        .unwrap();
        assert_eq!(file_of(&open(request(&path)).unwrap(), "bios"), None);
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn discs_in_chd_files() {
        let dir = test_dir("loader-chd");
        let files: [(SystemType, &str, &[u8]); 4] = [
            (
                SystemType::Saturn,
                "disc",
                include_bytes!("../../../../test_roms/chd/saturn.chd"),
            ),
            (
                SystemType::PS1,
                "disc",
                include_bytes!("../../../../test_roms/chd/ps1.chd"),
            ),
            (
                SystemType::PcEngine,
                "disc",
                include_bytes!("../../../../test_roms/chd/pcengine.chd"),
            ),
            (
                SystemType::PC,
                "CDROM",
                include_bytes!("../../../../test_roms/chd/pc.chd"),
            ),
        ];
        for (system, point, data) in files {
            let path = dir.join(format!("{}.chd", system.id()));
            fs::write(&path, data).unwrap();
            let zip = path.with_extension("zip");
            archive::write_zip(&zip, &[("Game.chd", data)]);
            for path in [&path, &zip] {
                for chosen in [None, Some(system)] {
                    let loaded = open(Request {
                        system: chosen,
                        ..request(path)
                    });
                    let loaded = loaded.unwrap();
                    assert_eq!(loaded.sys.system_type(), system);
                    assert!(loaded.sys.is_mounted(point), "{}", system.id());
                    assert!(file_of(&loaded, point).is_some());
                }
            }
            // The library reads only the start of a large file.
            assert_eq!(system_of(&data[..200], &path, None).unwrap(), system);
        }
        let path = dir.join("disk.chd");
        fs::write(
            &path,
            include_bytes!("../../../../test_roms/chd/hard_disk.chd"),
        )
        .unwrap();
        let error = open(request(&path)).err().unwrap();
        assert!(error.contains("hard disk"), "{error}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_new_game_replaces_the_last_one_and_leaves_the_project() {
        let dir = test_dir("loader-start");
        let (name, data) = sample(SystemType::NES);
        let path = dir.join(name);
        fs::write(&path, &data).unwrap();

        let mut sys = create_system(SystemType::PC, &Settings::default());
        let mut hash = None;
        let mut state = RuntimeState::new();
        state.set_mount("FloppyA".into(), "a.img".into());
        state.current_project_path = Some("p.hemu".into());
        let loaded = open(request(&path)).unwrap();
        loaded.start(&mut sys, &mut state, &mut hash);
        assert_eq!(sys.system_type(), SystemType::NES);
        assert_eq!(hash, Some(GameSaves::rom_hash(&data)));
        assert!(state.current_project_path.is_none());
        assert_eq!(state.current_mounts.len(), 1);
        assert!(state.get_mount("Cartridge").is_some());
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn a_c64_passes_its_roms_on_but_keeps_them_after_an_error() {
        let dir = test_dir("loader-c64");
        let mut sys = create_system(SystemType::C64, &Settings::default());
        let mut state = RuntimeState::new();
        for (id, size) in [
            ("KERNAL", 0x2000),
            ("BASIC", 0x2000),
            ("Characters", 0x1000),
        ] {
            sys.mount(id, &vec![1u8; size]).unwrap();
            state.set_mount(id.into(), format!("/roms/{id}"));
        }

        let bad = dir.join("bad.crt");
        fs::write(&bad, b"no cartridge").unwrap();
        let result = open(Request {
            current: Some((&sys, &state)),
            ..request(&bad)
        });
        assert!(result.is_err());
        assert!(sys.is_mounted("KERNAL") && sys.is_mounted("BASIC"));

        let good = dir.join("a.prg");
        fs::write(&good, [1, 8, 0, 0]).unwrap();
        let loaded = open(Request {
            current: Some((&sys, &state)),
            ..request(&good)
        })
        .unwrap();
        assert!(loaded.sys.is_mounted("KERNAL"));
        assert_eq!(file_of(&loaded, "BASIC"), Some(Path::new("/roms/BASIC")));
        assert_eq!(file_of(&loaded, "Program"), Some(&*absolute(&good)));
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn errors_name_the_file() {
        let dir = test_dir("loader-errors");
        let missing = open(request(&dir.join("gone.nes"))).err().unwrap();
        assert!(missing.contains("gone.nes"), "{missing}");
        let zip = dir.join("a.zip");
        fs::write(&zip, b"PK").unwrap();
        let unknown = open(request(&zip)).err().unwrap();
        assert!(unknown.contains("a.zip"), "{unknown}");
        fs::remove_dir_all(dir).unwrap();
    }

    #[test]
    fn cue_sheet_of_a_saturn_disc_starts_the_saturn() {
        let dir = test_dir("loader-saturn-cue");
        let iso = include_bytes!("../../../../test_roms/saturn/test.iso");
        fs::write(dir.join("a.bin"), iso).unwrap();
        let cue = dir.join("a.cue");
        let sheet = "FILE \"a.bin\" BINARY\n  TRACK 01 MODE1/2048\n    INDEX 01 00:00:00\n";
        fs::write(&cue, sheet).unwrap();
        let zip = dir.join("a.zip");
        archive::write_zip(&zip, &[("a.cue", sheet.as_bytes()), ("A.BIN", iso)]);
        for path in [cue, zip] {
            let loaded = open(request(&path)).unwrap();
            assert_eq!(loaded.sys.system_type(), SystemType::Saturn);
            assert!(loaded.sys.is_mounted("disc"));
        }
        fs::remove_dir_all(dir).unwrap();
    }
}

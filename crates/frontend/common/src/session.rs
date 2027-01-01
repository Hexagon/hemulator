//! One machine and all that belongs to it: the system, its media, project and saves,
//! and how far it has run.
//!
//! A frontend has one [`Session`] for each machine. It calls [`Session::run`] again
//! and again, which runs the frames that are due and gives back their pictures and
//! sound.

use crate::frame_pacing;
use crate::hemu_project::{absolute, DisplaySettings, HemuProject};
use crate::loader::{self, Request};
use crate::media::{self, flush_disk_images, MediaFiles, Update};
use crate::rom_detect::SystemType;
use crate::settings::Settings;
use crate::system::{create_system, EmulatorSystem};
use crate::{machine, project, slots, RuntimeState};
use emu_core::options::OptionError;
use emu_core::types::Frame;
use emu_pc::ProcessorMode;
use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

/// Sample rate of the sound of every system (stereo)
pub const SAMPLE_RATE: u32 = 44100;

pub struct Session {
    pub sys: EmulatorSystem,
    /// There is a machine. Without one `sys` is only a placeholder.
    pub loaded: bool,
    /// Hash of the game, which its saves belong to. A PC has none.
    pub rom_hash: Option<String>,
    /// Its project, media and settings
    pub runtime: RuntimeState,
    /// How many times as fast as the real machine it runs. It is paused at 0.
    pub speed: f64,
    /// What the lines that it logs begin with, for when several machines run
    pub label: String,
    /// Run as many frames as there is time for
    pub benchmark: bool,
    files: MediaFiles,
    /// What saving its media had to tell since [`Self::update_files`]
    log: Vec<String>,
    clock: Clock,
}

// A machine can run in a thread of its own, whatever its system is.
const _: () = {
    const fn is_send<T: Send>() {}
    is_send::<Session>();
};

/// A frame that the machine has run
pub struct Played<'a> {
    pub picture: Frame,
    pub pixel_aspect: f64,
    /// Interleaved stereo samples, at [`SAMPLE_RATE`]. A system can give fewer
    /// than [`Self::sound_frames`].
    pub samples: &'a [i16],
    /// Stereo frames that the picture lasts
    pub sound_frames: usize,
}

/// What [`Session::run`] did
pub struct Ran {
    pub frames: usize,
    /// When the next frame is due
    pub next: Instant,
    pub stop: Option<Stop>,
}

/// Why the machine does not go on by itself
#[derive(Debug, PartialEq)]
pub enum Stop {
    /// The breakpoint, for the user. The machine is paused.
    Breakpoint(String),
    /// The emulation goes no further. [`Session::run`] does nothing until the
    /// frontend clears [`RuntimeState::stopped`], after the next thing the user does,
    /// such as a reset.
    Error(String),
}

/// A file that was put in a mount point
pub struct Mounted {
    /// Name of the file
    pub name: String,
    /// Files in a folder that did not fit on its disk
    pub left_out: Vec<String>,
}

/// A project that was opened with [`Session::open_project`]
pub struct OpenedProject {
    pub display: Option<DisplaySettings>,
    /// What could not be restored, for the user
    pub problems: Vec<String>,
}

/// A machine that is to be there the next time the program starts, also if it has not
/// been saved as a project
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct SavedMachine {
    /// The machine as it was, with absolute paths
    project: HemuProject,
    /// The file of its project
    path: Option<PathBuf>,
}

/// What [`Session::set_options`] did
#[derive(Default)]
pub struct Changed {
    /// The new values, for the user
    pub log: Vec<String>,
    /// What was not changed, and why
    pub errors: Vec<String>,
    /// What was changed but does not work on this computer yet
    pub warnings: Vec<String>,
    /// The machine has started again
    pub restarted: bool,
}

/// Emulated time compared with the clock on the wall
struct Clock {
    /// The machine ran in the last call
    active: bool,
    speed: f64,
    start: Instant,
    /// Emulated since `start`
    emulated: Duration,
    /// Part of a sample that is left from the last frame
    sample_remainder: f64,
}

/// Smallest difference that counts as another speed
const SPEED_CHANGE: f64 = 0.001;

impl Clock {
    fn new() -> Self {
        Self {
            active: false,
            speed: 1.0,
            start: Instant::now(),
            emulated: Duration::ZERO,
            sample_remainder: 0.0,
        }
    }

    /// The machine runs at `speed`. It does not catch up with a pause, nor with the
    /// time at another speed.
    fn go(&mut self, speed: f64) {
        if !self.active || (speed - self.speed).abs() > SPEED_CHANGE {
            self.start = Instant::now();
            self.emulated = Duration::ZERO;
            self.speed = speed;
        }
        self.active = true;
    }

    /// Emulated time that the machine should have reached
    fn target(&self) -> Duration {
        self.start.elapsed().mul_f64(self.speed)
    }

    /// Add a frame. Returns how many stereo samples belong to it.
    fn advance(&mut self, seconds: f64) -> usize {
        self.emulated += Duration::from_secs_f64(seconds);
        let samples = f64::from(SAMPLE_RATE) * seconds + self.sample_remainder;
        self.sample_remainder = samples.fract();
        samples as usize
    }
}

impl Default for Session {
    fn default() -> Self {
        Self::new()
    }
}

impl Session {
    /// Without a machine
    pub fn new() -> Self {
        Self {
            sys: EmulatorSystem::NES(Box::default()),
            loaded: false,
            rom_hash: None,
            runtime: RuntimeState::new(),
            speed: 1.0,
            label: String::new(),
            benchmark: false,
            files: MediaFiles::new(),
            log: Vec::new(),
            clock: Clock::new(),
        }
    }

    /// Start a machine without a game.
    pub fn start_system(&mut self, system: SystemType, settings: &Settings) {
        self.save_media();
        self.sys = create_system(system, settings);
        self.rom_hash = None;
        self.runtime.clear_mounts();
        self.loaded = true;
    }

    /// Start a game in a new machine. `system` is the system to use, or else it is
    /// found from the file. Returns the path of the game and a message for the user.
    /// After an error the machine goes on as before.
    pub fn open_game(
        &mut self,
        path: &Path,
        system: Option<SystemType>,
        bios: Option<&Path>,
        settings: &Settings,
    ) -> Result<(PathBuf, String), String> {
        self.save_media();
        // A machine that the user has just asked for has nothing to pass on.
        let current = (self.loaded && system.is_none()).then_some((&self.sys, &self.runtime));
        let game = Self::load_game(path, system, bios, current, settings)?;
        Ok(self.start_game(game))
    }

    /// Start a game beside another machine, which passes on what it has of its own, such
    /// as the ROMs of a C64.
    pub fn open_game_like(
        &mut self,
        other: &Session,
        path: &Path,
        bios: Option<&Path>,
        settings: &Settings,
    ) -> Result<(PathBuf, String), String> {
        let current = other.loaded.then_some((&other.sys, &other.runtime));
        let game = Self::load_game(path, None, bios, current, settings)?;
        Ok(self.start_game(game))
    }

    fn load_game(
        path: &Path,
        system: Option<SystemType>,
        bios: Option<&Path>,
        current: Option<(&EmulatorSystem, &RuntimeState)>,
        settings: &Settings,
    ) -> Result<loader::Loaded, String> {
        let request = Request {
            path,
            system,
            current,
            bios,
        };
        loader::load(request, settings)
    }

    fn start_game(&mut self, game: loader::Loaded) -> (PathBuf, String) {
        let path = game.path.clone();
        let message = game.start(&mut self.sys, &mut self.runtime, &mut self.rom_hash);
        self.loaded = true;
        (path, message)
    }

    /// Let the emulator run the PC from now on. Returns whether the virtual CPU did.
    fn leave_virtual_cpu(&mut self) -> bool {
        match &mut self.sys {
            EmulatorSystem::PC(pc) if pc.processor_mode() == ProcessorMode::Virtual => {
                pc.set_processor_mode(ProcessorMode::Emulated).is_ok()
            }
            _ => false,
        }
    }

    fn take_virtual_cpu(&mut self) {
        if let EmulatorSystem::PC(pc) = &mut self.sys {
            let _ = pc.set_processor_mode(ProcessorMode::Virtual);
        }
    }

    /// Start the machine of a project. After an error the last one goes on as before.
    pub fn open_project(
        &mut self,
        path: &Path,
        settings: &Settings,
    ) -> Result<OpenedProject, String> {
        self.save_media();
        // Windows has one virtual CPU for each program, so the new PC cannot have it
        // while this one does.
        let gives_up_cpu = self.leave_virtual_cpu();
        let opened = project::open(path, settings).inspect_err(|_| {
            if gives_up_cpu {
                // If it fails, the PC goes on with the emulated one.
                self.take_virtual_cpu();
            }
        })?;
        self.sys = opened.sys;
        self.runtime = opened.runtime_state;
        self.rom_hash = opened.rom_hash;
        self.loaded = true;
        Ok(OpenedProject {
            display: opened.display,
            problems: opened.problems,
        })
    }

    /// What [`Self::reopen`] needs to build the machine again
    pub fn describe(&self, settings: &Settings) -> SavedMachine {
        let dir = Path::new(".");
        let mut project = project::capture(&self.sys, &self.runtime, settings, (0, 0), dir);
        for file in project.mounts.values_mut() {
            *file = absolute(Path::new(file)).to_string_lossy().into_owned();
        }
        if self.runtime.display_filter.is_none() {
            project.display = None;
        }
        SavedMachine {
            project,
            path: self.runtime.current_project_path.clone(),
        }
    }

    /// Build a machine from an earlier run of the program. It has just been turned on.
    /// Returns what could not be restored, for the user.
    pub fn reopen(
        &mut self,
        saved: SavedMachine,
        settings: &Settings,
    ) -> Result<Vec<String>, String> {
        self.save_media();
        let path = saved.path.as_deref();
        let opened = project::build(saved.project, Path::new("."), path, settings)?;
        self.sys = opened.sys;
        self.runtime = opened.runtime_state;
        self.rom_hash = opened.rom_hash;
        self.loaded = true;
        Ok(opened.problems)
    }

    /// Save the machine as a project, which it belongs to from now on. `window` is the
    /// size of the window. The caller saves `settings`.
    pub fn save_project(
        &mut self,
        path: PathBuf,
        settings: &mut Settings,
        window: (usize, usize),
    ) -> Result<(), String> {
        let dir = path.parent().unwrap_or(Path::new("."));
        project::capture(&self.sys, &self.runtime, settings, window, dir)
            .save(&path)
            .map_err(|e| format!("Failed to save project: {e}"))?;
        settings.add_recent_file(path.to_string_lossy().into_owned());
        // It is on in the running machine because the user turned it on.
        for permission in machine::used_permissions(&self.sys) {
            settings.allow(permission, &path);
        }
        // From now on the filter is the project's own.
        self.runtime.display_filter = Some(self.runtime.display_filter(settings));
        self.runtime.current_project_path = Some(path);
        Ok(())
    }

    /// Attach the save files of a new game, and save what was written if it is time.
    /// To be called before every [`Self::run`].
    pub fn update_files(&mut self) -> Update {
        let hash = self.rom_hash.as_deref();
        let mut update = self.files.update(&mut self.sys, hash, &mut self.runtime);
        update.log.splice(..0, self.log.drain(..));
        update
    }

    /// Save all that the machine has written to its media. The session does it by
    /// itself before the machine or a medium is replaced. [`Self::update_files`] tells
    /// how it went.
    pub fn save_media(&mut self) {
        let log = flush_disk_images(&mut self.sys, &mut self.runtime, None);
        self.log.extend(log);
    }

    /// Save the media before the program ends. Returns lines for the log.
    pub fn close(mut self) -> Vec<String> {
        self.save_media();
        self.log
    }

    /// Put a file or folder in a mount point.
    pub fn mount(&mut self, id: &str, path: &Path) -> Result<Mounted, String> {
        self.save_media();
        let name = |path: &Path| {
            let name = path.file_name().unwrap_or_default();
            name.to_string_lossy().into_owned()
        };
        let inserted = media::insert(&mut self.sys, id, path)
            .map_err(|e| format!("Failed to mount {}: {e}", name(path)))?;
        // The game's saves belong to its hash.
        if ["cartridge", "program", "disc"].contains(&id.to_lowercase().as_str()) {
            let system = self.sys.system_type();
            let hash = loader::game_hash(system, &inserted.data, &inserted.path);
            self.rom_hash = Some(hash);
        }
        self.runtime.drop_unmounted(&self.sys);
        let file = inserted.path.to_string_lossy().into_owned();
        self.runtime.set_mount(id.to_string(), file);
        Ok(Mounted {
            name: name(&inserted.path),
            left_out: inserted.messages,
        })
    }

    /// Put files of the user in the running PC, as a disc in its CD-ROM drive.
    pub fn insert_files(&mut self, paths: &[PathBuf]) -> Result<Mounted, String> {
        let id = media::FILES_MOUNT;
        if let [folder] = paths {
            if folder.is_dir() {
                return self.mount(id, folder);
            }
        }
        let EmulatorSystem::PC(pc) = &mut self.sys else {
            return Err("only a PC takes files".into());
        };
        let left_out = pc.insert_files(paths).map_err(|e| e.to_string())?;
        // A project cannot have this disc: it has no file of its own.
        self.runtime.current_mounts.remove(id);
        self.runtime.missing_mounts.remove(id);
        let name = match paths {
            [file] => {
                let name = file.file_name().unwrap_or_default();
                name.to_string_lossy().into_owned()
            }
            _ => format!("{} files", paths.len()),
        };
        Ok(Mounted { name, left_out })
    }

    /// Take the medium out of a mount point.
    pub fn eject(&mut self, id: &str) -> Result<(), String> {
        self.save_media();
        self.sys.unmount(id).map_err(|e| e.to_string())?;
        self.runtime.current_mounts.remove(id);
        self.runtime.missing_mounts.remove(id);
        self.runtime.drop_unmounted(&self.sys);
        Ok(())
    }

    /// Change options of the machine, given as id and value. The caller saves
    /// `settings`.
    pub fn set_options(
        &mut self,
        mut changes: Vec<(&'static str, String)>,
        settings: &mut Settings,
    ) -> Changed {
        let mut changed = Changed::default();
        // The type of the machine decides what the others can be.
        let options = self.sys.machine_options();
        let model = emu_core::options::machine_model(&options).map(|option| option.id);
        changes.sort_by_key(|(id, _)| model != Some(*id));
        for (id, value) in changes {
            let input = &mut self.runtime.c64_input;
            match machine::set(&mut self.sys, input, id, &value) {
                Ok(()) => {}
                Err(OptionError::NotWorking(why)) => changed.warnings.push(why),
                Err(e) => {
                    changed.errors.push(e.to_string());
                    continue;
                }
            }
            let options = machine::options(&self.sys, self.runtime.c64_input);
            let Some(option) = options.iter().find(|option| option.id == id) else {
                continue;
            };
            changed.restarted |= option.restarts;
            // The choice is the user's from now on.
            self.runtime.closed_options.remove(id);
            // So is what depends on it.
            self.runtime.not_here.retain(|other, _| {
                let other = options.iter().find(|option| option.id == other);
                let list = other.and_then(|other| other.joins.as_ref());
                !option.defines_machine
                    && other.is_some_and(|other| other.id != id)
                    && list.is_none_or(|list| list.id != id)
            });
            // The user allows it for this project.
            if let (Some(permission), Some(project)) = (
                machine::permission_for(id, &option.value),
                &self.runtime.current_project_path,
            ) {
                settings.allow(permission, project);
            }
            let value = option.label_of(&option.value);
            changed.log.push(format!("{}: {value}", option.label));
            // A project has settings of its own.
            if self.runtime.current_project_path.is_none() {
                machine::remember(settings, &self.sys, option);
            }
        }
        changed
    }

    /// Name of the folder with the save states that can be used now
    pub fn state_owner(&self) -> Result<String, String> {
        slots::state_owner(&self.sys, self.rom_hash.as_deref(), &self.runtime)
    }

    /// Save the state in a slot. Returns a message for the user.
    pub fn save_state(&mut self, slot: u8) -> Result<String, String> {
        let hash = self.rom_hash.as_deref();
        slots::save_state_to_slot(&mut self.sys, hash, &self.runtime, slot)
    }

    /// Load the state in a slot. Returns a message for the user.
    pub fn load_state(&mut self, slot: u8) -> Result<String, String> {
        let hash = self.rom_hash.as_deref();
        slots::load_state_from_slot(&mut self.sys, hash, &self.runtime, slot)
    }

    /// Its project, game or disk
    pub fn main_file(&self) -> Option<PathBuf> {
        let project = self.runtime.current_project_path.as_deref();
        let rank = |id: &str| {
            let disks = ["HardDrive", "FloppyA"].iter().position(|disk| *disk == id);
            project::game_mount(id).or(disks.map(|rank| 100 + rank))
        };
        let mounts = self.runtime.current_mounts.iter();
        let main = mounts
            .filter_map(|(id, file)| Some((rank(id)?, Path::new(file))))
            .min();
        project
            .or(main.map(|(_, file)| file))
            .map(Path::to_path_buf)
    }

    /// Name of its project, game or disk. Empty without any.
    pub fn title(&self) -> String {
        let file = self.main_file().unwrap_or_default();
        let name = file.file_stem().unwrap_or_default();
        name.to_string_lossy().into_owned()
    }

    /// Whether there is anything to run
    pub fn can_run(&self) -> bool {
        self.loaded && !self.runtime.stopped && self.sys.has_required_mounts()
    }

    /// The machine does not catch up with the time it has stood still.
    pub fn rest(&mut self) {
        self.clock.active = false;
    }

    /// Whether [`Self::run`] runs anything
    pub fn is_running(&self) -> bool {
        self.speed > 0.0 && self.can_run()
    }

    /// Run the frames that are due and give each to `play`. Returns nothing if the
    /// machine stands still.
    ///
    /// It takes about one picture on the screen at most, so a machine that is too heavy
    /// for the computer runs slower and does not stop the frontend.
    pub fn run(&mut self, mut play: impl FnMut(Played)) -> Option<Ran> {
        if !self.is_running() {
            self.rest();
            return None;
        }
        let speed = self.speed;
        self.clock.go(speed);
        let frame_time = Duration::from_secs_f64(1.0 / self.sys.frame_rate_hz());
        let target = self.clock.target();
        let behind = target.saturating_sub(self.clock.emulated).as_secs_f64();
        let due = (behind / frame_time.as_secs_f64()) as usize;

        let start = Instant::now();
        let mut frames = 0;
        let mut stop = None;
        while stop.is_none() {
            let spent = start.elapsed();
            let another = if self.benchmark {
                frame_pacing::step_another_in_benchmark(spent)
            } else {
                frame_pacing::step_another(frames, due, spent)
            };
            if !another {
                break;
            }
            frames += 1;
            stop = match self.frame() {
                Ok(picture) => {
                    let sound_frames = self.clock.advance(self.sys.last_frame_seconds());
                    play(Played {
                        pixel_aspect: self.sys.pixel_aspect(&picture),
                        picture,
                        samples: &self.sys.audio_samples(sound_frames),
                        sound_frames,
                    });
                    self.sys.check_breakpoint().map(Stop::Breakpoint)
                }
                Err(e) => Some(Stop::Error(e)),
            };
        }

        if matches!(stop, Some(Stop::Breakpoint(_))) {
            self.speed = 0.0;
        }
        self.clock.emulated = frame_pacing::drop_backlog(self.clock.emulated, target);
        let next = (self.clock.emulated + frame_time).div_f64(speed);
        Some(Ran {
            frames,
            next: self.clock.start + next,
            stop,
        })
    }

    /// Run one frame, also when the machine is paused. Returns its picture, the shape
    /// of its pixels and the breakpoint that it stopped at.
    pub fn step(&mut self) -> Result<(Frame, f64, Option<String>), String> {
        let picture = self.frame()?;
        let pixel_aspect = self.sys.pixel_aspect(&picture);
        Ok((picture, pixel_aspect, self.sys.check_breakpoint()))
    }

    fn frame(&mut self) -> Result<Frame, String> {
        self.sys.step_frame().map_err(|e| {
            self.runtime.stopped = true;
            format!("Emulation stopped: {e}")
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn nes() -> Session {
        let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test_roms/nes/test.nes");
        let mut session = Session::new();
        session
            .open_game(&game, None, None, &Settings::default())
            .unwrap();
        session
    }

    #[test]
    fn the_machine_keeps_time_with_the_wall_clock() {
        let mut session = nes();
        for speed in [1.0, 2.0] {
            session.speed = speed;
            session.run(|_| {});
            // Half a second has passed
            session.clock.start -= Duration::from_millis(500);
            session.clock.emulated = Duration::from_millis(300);
            let (mut frames, mut sound) = (0, 0);
            loop {
                let ran = session.run(|played| {
                    frames += 1;
                    sound += played.sound_frames;
                });
                if ran.unwrap().frames == 0 {
                    break;
                }
            }
            // 200 or 700 ms behind, where more than 250 ms is given up
            let behind = session
                .clock
                .target()
                .saturating_sub(session.clock.emulated);
            assert!(behind < Duration::from_millis(17), "{behind:?}");
            assert!(frames >= 1 && sound >= frames * 730, "{frames} {sound}");
        }
    }

    #[test]
    fn a_pause_is_not_caught_up_with() {
        let mut session = nes();
        assert!(session.run(|_| {}).is_some());
        session.clock.start -= Duration::from_secs(10);
        session.speed = 0.0;
        assert!(session.run(|_| panic!()).is_none());
        session.speed = 1.0;
        let ran = session.run(|_| panic!()).unwrap();
        assert_eq!(ran.frames, 0);
        assert!(ran.next > Instant::now());
    }

    #[test]
    fn sound_lasts_as_long_as_the_pictures() {
        let mut clock = Clock::new();
        let samples: usize = (0..600).map(|_| clock.advance(1.0 / 59.94)).sum();
        let expected = 600.0 / 59.94 * f64::from(SAMPLE_RATE);
        assert!((samples as f64 - expected).abs() <= 1.0);
    }

    #[test]
    fn nothing_runs_without_a_machine_or_after_an_error() {
        let mut session = Session::new();
        assert!(session.run(|_| panic!()).is_none());
        let mut session = nes();
        session.runtime.stopped = true;
        session.benchmark = true;
        assert!(session.run(|_| panic!()).is_none());
    }

    #[test]
    fn a_machine_is_built_again_from_its_description() {
        let settings = Settings::default();
        let session = nes();
        let text = serde_json::to_string(&session.describe(&settings)).unwrap();
        let mut again = Session::new();
        let saved = serde_json::from_str(&text).unwrap();
        assert!(again.reopen(saved, &settings).unwrap().is_empty());
        assert_eq!(again.rom_hash, session.rom_hash);
        assert_eq!(again.title(), "test");
        assert!(again.can_run() && again.runtime.current_project_path.is_none());
        assert!(again.runtime.display_filter.is_none());
    }

    #[test]
    fn a_breakpoint_stops_the_machine() {
        let mut session = nes();
        let pc = session.sys.debugger().unwrap().get_cpu_state().pc;
        let breakpoint = emu_core::breakpoints::Breakpoint::new_execute(pc);
        session.sys.breakpoint_manager_mut(0).add(breakpoint);
        session.sys.reset();
        session.benchmark = true;
        let ran = session.run(|_| {}).unwrap();
        assert!(
            matches!(ran.stop, Some(Stop::Breakpoint(_))),
            "{:?}",
            ran.stop
        );
    }
}

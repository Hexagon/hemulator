//! The machines in the tabs. One of them is active: it gets the input and is heard.

use crate::audio_out::AudioQueue;
use crate::egui_ui::{EguiApp, MachineId, MachineView, Tab};
use crate::screen::Screen;
use crate::snapshot;
use egui_dock::DockState;
use emu_frontend::input::PadState;
use emu_frontend::session::{SavedMachine, Stop};
use emu_frontend::settings::Settings;
use emu_frontend::volume::system_gain;
use emu_frontend::{library, storage, EmulatorSystem, Runner, Session};
use serde::{Deserialize, Serialize};
use std::fs;
use std::io;
use std::path::PathBuf;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;

/// A machine in a tab
pub struct Machine {
    pub id: MachineId,
    pub runner: Runner,
    heard: Arc<AtomicBool>,
    /// The speed that the user has chosen, 0 when paused. That of the active machine is
    /// in the settings.
    pub speed: f64,
    /// The speed before the pause
    pub resume_speed: f64,
    /// What its session was told last, when it is not active
    given_speed: Option<f64>,
    /// Whose save states the menu had
    pub save_slots_of: Option<String>,
    /// It comes from the last time the program ran, and starts when it is seen first.
    pub waits: bool,
    /// Its project, when it was active last
    pub project: Option<PathBuf>,
}

impl Machine {
    pub fn start(id: MachineId, session: Session, audio: &AudioQueue) -> io::Result<Self> {
        let heard = Arc::new(AtomicBool::new(false));
        let project = session.runtime.current_project_path.clone();
        let (audio, is_heard) = (audio.clone(), heard.clone());
        let runner = Runner::start(session, move |system, samples, frames| {
            if is_heard.load(Ordering::Relaxed) {
                audio.push_frame_samples(samples, frames, system_gain(system));
            }
        })?;
        Ok(Self {
            id,
            runner,
            heard,
            speed: 1.0,
            resume_speed: 1.0,
            given_speed: None,
            save_slots_of: None,
            waits: false,
            project,
        })
    }

    /// It gets the input and is heard from now on.
    pub fn activate(&mut self) {
        self.waits = false;
        self.heard.store(true, Ordering::Relaxed);
    }

    /// Another machine gets the input. All keys and buttons are released.
    pub fn deactivate(&mut self) {
        self.heard.store(false, Ordering::Relaxed);
        self.given_speed = None;
        let mut session = self.runner.lock();
        self.project
            .clone_from(&session.runtime.current_project_path);
        release_input(&mut session.sys);
    }

    /// Show what a machine that is not active does, and let it run or wait. Returns
    /// whether it is seen running.
    pub fn follow(&mut self, app: &mut EguiApp) -> bool {
        let news = self.runner.news();
        let Some(view) = app.machine_of(self.id) else {
            return false;
        };
        let name = view.name().to_string();
        if let Some((picture, pixel_aspect)) = news.picture {
            view.screen.show(picture, pixel_aspect);
        }
        if news.crash.is_some() {
            view.screen.clear();
            view.loaded = false;
        }
        if matches!(news.stop, Some(Stop::Breakpoint(_))) {
            self.speed = 0.0;
        }
        self.waits &= !view.visible;
        let runs = view.visible || view.runs_hidden() && !self.waits;
        let speed = if runs { self.speed } else { 0.0 };
        let is_seen = view.visible && view.loaded && speed > 0.0;
        if self.given_speed != Some(speed) {
            let mut session = self.runner.lock();
            session.speed = speed;
            session.label.clone_from(&name);
            self.given_speed = Some(speed);
        }

        for line in news.log {
            app.tab_manager.add_log(format!("{name}: {line}"));
        }
        let stop = news.stop.map(|stop| match stop {
            Stop::Breakpoint(place) => format!("Paused at {place}"),
            Stop::Error(message) => message,
        });
        for error in news.errors.into_iter().chain(stop).chain(news.crash) {
            let message = format!("{name}: {error}");
            app.tab_manager.add_log(message.clone());
            app.status_bar.set_error(message);
        }
        is_seen
    }
}

/// Keep the picture on the screen of a machine for the library.
pub fn save_picture(app: &mut EguiApp, session: &Session, screen: &Screen) {
    let (Some(frame), Some(game)) = (screen.frame(), session.main_file()) else {
        return;
    };
    if let Err(e) = library::save_picture(&game, frame, screen.pixel_aspect()) {
        app.tab_manager
            .add_log(format!("The picture for the library was not saved: {e}"));
    }
    app.library_tab.forget_picture(Some(&game));
}

/// The tabs with machines, for the next time the program starts
#[derive(Serialize, Deserialize)]
struct SavedTabs {
    machines: Vec<SavedTab>,
    active: MachineId,
    layout: DockState<Tab>,
}

#[derive(Serialize, Deserialize)]
struct SavedTab {
    id: MachineId,
    machine: SavedMachine,
    runs_hidden: Option<bool>,
}

/// The file in the data folder
const TABS_FILE: &str = "tabs.json";

/// Save which machines are open. Only the program itself reads it.
pub fn save_tabs(
    machines: &[Machine],
    app: &mut EguiApp,
    settings: &Settings,
) -> Result<(), String> {
    let saved = machines.iter().filter_map(|machine| {
        let session = machine.runner.lock();
        session.loaded.then(|| SavedTab {
            id: machine.id,
            machine: session.describe(settings),
            runs_hidden: app.machine_of(machine.id).and_then(|view| view.runs_hidden),
        })
    });
    let tabs = SavedTabs {
        machines: saved.collect(),
        active: app.tab_manager.active_machine,
        layout: app.dock_layout.main_state.clone(),
    };
    let text = serde_json::to_vec_pretty(&tabs).map_err(|e| e.to_string())?;
    let path = storage::data_dir().join(TABS_FILE);
    storage::write_atomic(&path, &text).map_err(|e| format!("{e}: {}", path.display()))
}

/// Open the machines of the last time. Returns none if there were none.
pub fn reopen_tabs(app: &mut EguiApp, settings: &Settings, audio: &AudioQueue) -> Vec<Machine> {
    let Ok(text) = fs::read(storage::data_dir().join(TABS_FILE)) else {
        return Vec::new();
    };
    let tabs: SavedTabs = match serde_json::from_slice(&text) {
        Ok(tabs) => tabs,
        Err(e) => {
            app.tab_manager
                .add_log(format!("The last machines were not opened: {e}"));
            return Vec::new();
        }
    };
    let mut machines = Vec::new();
    let mut views = Vec::new();
    for tab in tabs.machines {
        let mut session = Session::new();
        // They start when their tab is known.
        session.speed = 0.0;
        let problems = match session.reopen(tab.machine, settings) {
            Ok(problems) => problems,
            Err(e) => {
                app.tab_manager
                    .add_log(format!("A machine was not opened: {e}"));
                continue;
            }
        };
        let mut view = MachineView::new(tab.id);
        view.loaded = true;
        view.system_name = session.sys.display_name().to_string();
        view.title = session.title();
        view.mounts = snapshot::mounts(&session);
        view.is_computer = session.sys.has_keyboard();
        view.runs_hidden = tab.runs_hidden;
        app.report_machine_warnings(
            problems
                .into_iter()
                .map(|problem| format!("{}: {problem}", view.name()))
                .collect(),
        );
        match Machine::start(tab.id, session, audio) {
            Ok(mut machine) => {
                machine.waits = true;
                machines.push(machine);
                views.push(view);
            }
            Err(e) => app.tab_manager.add_log(e.to_string()),
        }
    }
    if !machines.is_empty() {
        app.set_machines(views, tabs.layout, tabs.active);
    }
    machines
}

fn release_input(sys: &mut EmulatorSystem) {
    for port in 0..sys.controller_ports() {
        sys.set_pad(port, &PadState::default(), port == 0);
    }
    match sys {
        EmulatorSystem::SG1000(sys) => sys.release_all_keys(),
        EmulatorSystem::MSX(sys) => sys.release_all_keys(),
        EmulatorSystem::Atari800(sys) => sys.release_all_keys(),
        EmulatorSystem::C64(sys) => sys.release_all_keys(),
        EmulatorSystem::PC(sys) => {
            sys.release_all_keys();
            sys.mouse_buttons(false, false, false);
        }
        EmulatorSystem::PcEngine(sys) => sys.set_mouse_buttons(false, false),
        EmulatorSystem::NDS(sys) => sys.set_pen(None),
        EmulatorSystem::PC64(sys) => {
            sys.release_all_keys();
            sys.mouse([false; 3], 0);
        }
        _ => {}
    }
}

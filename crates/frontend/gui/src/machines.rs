//! The machines in the tabs. One of them is active: it gets the input and is heard.

use crate::audio_out::{system_gain, AudioQueue};
use crate::egui_ui::{EguiApp, MachineId};
use emu_frontend::input::PadState;
use emu_frontend::session::Stop;
use emu_frontend::{EmulatorSystem, Runner, Session};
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
            project,
        })
    }

    /// It gets the input and is heard from now on.
    pub fn activate(&self) {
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
        let runs = view.visible || view.runs_hidden();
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
        _ => {}
    }
}

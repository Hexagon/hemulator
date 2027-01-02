//! The machine that runs, and the client that plays it

use crate::awake::Awake;
use crate::menu;
use crate::player::Player;
use crate::touch;
use crate::video;
use emu_core::types::Frame;
use emu_frontend::hemu_project::stream;
use emu_frontend::session::Stop;
use emu_frontend::settings::Settings;
use emu_frontend::{screenshot, storage, volume, Runner, Session};
use emu_stream::{Choice, Controls, Speaker, Stream, Way};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, SystemTime};

/// How often to look whether the client is still there
const LOOK: Duration = Duration::from_millis(50);
/// The height of the picture in the list of packages
const SMALL: u32 = 240;

/// A machine that stands still while nobody plays
pub struct Machine {
    pub app: u32,
    /// With its files
    folder: PathBuf,
    shared: Arc<Shared>,
    player: Option<JoinHandle<()>>,
}

struct Picture {
    frame: Frame,
    aspect: f64,
    since: SystemTime,
}

struct Shared {
    runner: Runner,
    settings: Settings,
    /// Where the sound goes while a client is there
    speaker: Arc<Mutex<Option<Speaker>>>,
    /// The last one, for a client that comes to a machine that shows nothing new
    picture: Mutex<Option<Picture>>,
    /// The file that keeps a small one for the list of packages
    last_picture: PathBuf,
    quit: AtomicBool,
    /// Why it cannot go on
    ended: Mutex<Option<String>>,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Machine {
    pub fn open(
        app: u32,
        project: &Path,
        last_picture: PathBuf,
        settings: &Settings,
    ) -> Result<Self, String> {
        let mut session = Session::new();
        let opened = session.open_project(project, settings)?;
        for problem in opened.problems {
            log::warn!("{problem}");
        }
        // It would make a new picture of each that the game shows twice
        session.sys.set_picture_noise(false);
        session.speed = 0.0;
        session.label = session.title();
        let speaker: Arc<Mutex<Option<Speaker>>> = Arc::default();
        let plays = speaker.clone();
        let play = move |system, samples: &[i16], frames| {
            if let Some(speaker) = &*lock(&plays) {
                speaker.play(&stereo(samples, frames, volume::system_gain(system)));
            }
        };
        let runner = Runner::start(session, play).map_err(|error| error.to_string())?;
        let shared = Shared {
            runner,
            settings: settings.clone(),
            speaker,
            picture: Mutex::default(),
            last_picture,
            quit: AtomicBool::new(false),
            ended: Mutex::default(),
        };
        Ok(Self {
            app,
            folder: project.parent().unwrap_or(Path::new("")).to_path_buf(),
            shared: Arc::new(shared),
            player: None,
        })
    }

    pub fn has_ended(&self) -> bool {
        lock(&self.shared.ended).is_some()
    }

    /// Since when the machine shows what it shows, if that is something
    pub fn picture_time(&self) -> Option<SystemTime> {
        if self.has_ended() {
            return None;
        }
        let picture = lock(&self.shared.picture);
        let picture = picture.as_ref()?;
        screenshot::shows_something(&picture.frame).then_some(picture.since)
    }

    /// What the machine shows, as a small PNG
    pub fn picture(&self) -> Option<Vec<u8>> {
        self.picture_time()?;
        self.shared.small_picture()
    }

    /// Let a client play. The one before it has to be cut off already.
    pub fn play(&mut self, stream: Stream) {
        self.wait_for_player();
        let shared = self.shared.clone();
        let thread = thread::Builder::new().name("player".into());
        match thread.spawn(move || shared.play(stream)) {
            Ok(thread) => self.player = Some(thread),
            Err(error) => log::error!("No thread for the client: {error}"),
        }
    }

    pub fn controls(&self) -> Controls {
        touch::controls(&self.shared.runner.lock())
    }

    pub fn menu(&self) -> Vec<Choice> {
        menu::choices(&self.shared.runner.lock(), &self.folder)
    }

    pub fn choose(&self, id: &str) -> Result<String, String> {
        menu::choose(&mut self.shared.runner.lock(), &self.folder, id)
    }

    /// Turn the machine off, and save what it has written
    pub fn close(mut self) {
        self.shared.quit.store(true, Ordering::Relaxed);
        self.wait_for_player();
        if let Some(shared) = Arc::into_inner(self.shared) {
            for line in shared.runner.close() {
                log::info!("{line}");
            }
        }
    }

    fn wait_for_player(&mut self) {
        if let Some(player) = self.player.take() {
            // A panic there is in the log already
            let _ = player.join();
        }
    }
}

impl Shared {
    /// Until the client leaves
    fn play(&self, stream: Stream) {
        let Stream {
            mut screen,
            speaker,
            input,
            connection,
        } = stream;
        let _awake = Awake::new();
        *lock(&self.speaker) = Some(speaker);
        let player = Mutex::new(Player::default());
        self.runner.lock().speed = 1.0;

        thread::scope(|scope| {
            // In a thread of its own, so that it does not wait for a picture
            let acts = &player;
            scope.spawn(move || {
                for input in input {
                    let mut session = self.runner.lock();
                    lock(acts).act(&input, &mut session, &self.settings);
                }
            });
            // The client has not seen the last one yet
            let mut waits = true;
            let mut way = None;
            while connection.is_open() && self.goes_on() {
                self.runner.wait_for_picture(LOOK);
                let rumble = {
                    let mut session = self.runner.lock();
                    let now = way_of(session.runtime.stream.as_deref());
                    if way != Some(now) {
                        way = Some(now);
                        screen.set_way(now, video::opener());
                    }
                    lock(&player).hold(&mut session, &self.settings)
                };
                for rumble in rumble {
                    connection.rumble(rumble);
                }
                let is_new = self.look();
                if is_new && waits {
                    screen.skip();
                }
                waits |= is_new;
                // This also finds out whether the client still answers
                if screen.is_ready() && (waits || screen.wants_more()) {
                    if let Some(Picture { frame, aspect, .. }) = &*lock(&self.picture) {
                        let size = (frame.width as usize, frame.height as usize);
                        screen.show(&frame.pixels, size, *aspect);
                        waits = false;
                    }
                }
            }
            let reason = lock(&self.ended).clone();
            if let Some(reason) = reason {
                connection.end(&reason);
            }
            // This also ends the input
            drop(connection);
        });

        let mut session = self.runner.lock();
        session.speed = 0.0;
        let player = player.into_inner().unwrap_or_else(PoisonError::into_inner);
        player.leave(&mut session, &self.settings);
        session.rest();
        session.save_media();
        drop(session);
        *lock(&self.speaker) = None;
        // What a PC shows as it turns itself off says little
        if lock(&self.ended).is_some() && self.last_picture.exists() {
            return;
        }
        if let Some(picture) = self.small_picture() {
            if let Err(error) = storage::write_atomic(&self.last_picture, &picture) {
                log::warn!("{}: {error}", self.last_picture.display());
            }
        }
    }

    fn small_picture(&self) -> Option<Vec<u8>> {
        let picture = lock(&self.picture);
        let Picture { frame, aspect, .. } = picture.as_ref()?;
        screenshot::thumbnail(frame, *aspect, SMALL)
    }

    /// Log what happened, and keep the picture. True if there is a new one.
    fn look(&self) -> bool {
        let (news, off) = {
            let session = self.runner.lock();
            let sys = &session.sys;
            (self.runner.news(), sys.is_off().then(|| sys.display_name()))
        };
        for line in news.log {
            log::info!("{line}");
        }
        for error in news.errors {
            log::error!("{error}");
        }
        let stop = match news.stop {
            Some(Stop::Error(error)) => Some(error),
            Some(Stop::Breakpoint(at)) => Some(format!("Stopped at {at}")),
            None => off
                .filter(|_| news.frames > 0)
                .map(|name| format!("The {name} was turned off")),
        };
        if let Some(reason) = news.crash.or(stop) {
            log::warn!("{reason}");
            *lock(&self.ended) = Some(reason);
        }
        let new = news.picture.is_some();
        if new {
            *lock(&self.picture) = news.picture.map(|(frame, aspect)| Picture {
                frame,
                aspect,
                since: SystemTime::now(),
            });
        }
        new
    }

    fn goes_on(&self) -> bool {
        lock(&self.ended).is_none() && !self.quit.load(Ordering::Relaxed)
    }
}

fn way_of(stream: Option<&str>) -> Way {
    match stream {
        Some(stream::H264) => Way::Video,
        Some(stream::EXACT) => Way::Exact,
        _ => Way::Automatic,
    }
}

/// `samples` as a machine gives them for `frames` stereo frames: interleaved stereo if the
/// length fits, and otherwise mono, which may be too short
fn stereo(samples: &[i16], frames: usize, gain: f32) -> Vec<i16> {
    let value = |at| samples.get(at).map_or(0.0, |&s: &i16| f32::from(s) * gain) as i16;
    if samples.len() == frames * 2 {
        (0..samples.len()).map(value).collect()
    } else {
        (0..frames).flat_map(|at| [value(at); 2]).collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn mono_goes_to_both_sides_and_loud_sound_is_cut_off() {
        assert_eq!(stereo(&[1, 2, 3, 4], 2, 2.0), [2, 4, 6, 8]);
        assert_eq!(stereo(&[30_000], 2, 2.0), [i16::MAX, i16::MAX, 0, 0]);
    }
}

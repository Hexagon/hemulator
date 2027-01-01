//! The machine that runs, and the client that plays it

use crate::encoder::{self, Encoder};
use crate::picture::Painter;
use crate::player::Player;
use crate::sound::Converter;
use emu_core::types::Frame;
use emu_frontend::session::Stop;
use emu_frontend::settings::Settings;
use emu_frontend::{volume, Runner, Session};
use emu_stream::{Audio, Event, Stream, Video};
use std::path::Path;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How often to look whether the client is still there
const LOOK: Duration = Duration::from_millis(50);
/// A machine that shows nothing new still gets a picture through, for a client that missed one
const REPEAT: Duration = Duration::from_millis(500);
/// What the packets that replace lost ones take, for 100 with picture
const PARITY_PERCENT: u32 = 20;
/// What sound takes with its packets
const SOUND_KILOBITS: u32 = 300;

/// A machine that stands still while nobody plays
pub struct Machine {
    pub app: u32,
    shared: Arc<Shared>,
    player: Option<JoinHandle<()>>,
}

struct Shared {
    runner: Runner,
    settings: Settings,
    sound: Arc<Mutex<Option<Sound>>>,
    /// The last one, for a client that comes to a machine that shows nothing new
    picture: Mutex<Option<(Frame, f64)>>,
    quit: AtomicBool,
    /// It cannot go on
    ended: AtomicBool,
}

/// Where the sound goes while a client is there
struct Sound {
    audio: Audio,
    converter: Converter,
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Machine {
    pub fn open(app: u32, project: &Path, settings: &Settings) -> Result<Self, String> {
        let mut session = Session::new();
        let opened = session.open_project(project, settings)?;
        for problem in opened.problems {
            log::warn!("{problem}");
        }
        session.speed = 0.0;
        session.label = session.title();
        let sound: Arc<Mutex<Option<Sound>>> = Arc::default();
        let speaker = sound.clone();
        let play = move |system, samples: &[i16], frames| {
            if let Some(sound) = &mut *lock(&speaker) {
                let gain = volume::system_gain(system);
                let samples = sound.converter.convert(samples, frames, gain);
                sound.audio.send(&samples);
            }
        };
        let runner = Runner::start(session, play).map_err(|error| error.to_string())?;
        let shared = Shared {
            runner,
            settings: settings.clone(),
            sound,
            picture: Mutex::default(),
            quit: AtomicBool::new(false),
            ended: AtomicBool::new(false),
        };
        Ok(Self {
            app,
            shared: Arc::new(shared),
            player: None,
        })
    }

    pub fn has_ended(&self) -> bool {
        self.shared.ended.load(Ordering::Relaxed)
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
            config,
            video,
            audio,
            events,
            connection,
        } = stream;
        let kilobits =
            config.kilobits.saturating_sub(SOUND_KILOBITS) * 100 / (100 + PARITY_PERCENT);
        let encoder = match encoder::open(&config, kilobits.max(300)) {
            Ok(encoder) => encoder,
            Err(error) => return log::error!("No pictures: {error}"),
        };
        let mut screen = Screen {
            video,
            encoder,
            painter: Painter::new(config.width as usize, config.height as usize, config.colors),
            needs_key: true,
            // Some machines have a little more than 60 pictures per second
            pause: Duration::from_secs(1) * 3 / 4 / config.fps,
            last: None,
            slow: 0,
        };
        let converter = Converter::new();
        *lock(&self.sound) = Some(Sound { audio, converter });
        let player = Mutex::new(Player::default());
        let needs_key = AtomicBool::new(false);
        self.runner.lock().speed = 1.0;

        thread::scope(|scope| {
            // In a thread of its own, so that it does not wait for a picture
            let (asks, acts) = (&needs_key, &player);
            scope.spawn(move || {
                for event in events {
                    match event {
                        Event::NeedsKeyFrame => asks.store(true, Ordering::Relaxed),
                        Event::Input(input) => {
                            let mut session = self.runner.lock();
                            lock(acts).act(&input, &mut session, &self.settings);
                        }
                    }
                }
            });
            while connection.is_open() && self.goes_on() {
                self.runner.wait_for_picture(LOOK);
                let rumble = {
                    let mut session = self.runner.lock();
                    lock(&player).hold(&mut session, &self.settings)
                };
                for rumble in rumble {
                    connection.rumble(rumble);
                }
                screen.needs_key |= needs_key.swap(false, Ordering::Relaxed);
                let new = self.look();
                if let Some((frame, aspect)) = &*lock(&self.picture) {
                    screen.show(frame, *aspect, new);
                }
            }
            // This also ends the events
            drop(connection);
        });

        let mut session = self.runner.lock();
        session.speed = 0.0;
        let player = player.into_inner().unwrap_or_else(PoisonError::into_inner);
        player.leave(&mut session, &self.settings);
        session.rest();
        session.save_media();
        *lock(&self.sound) = None;
    }

    /// Log what happened, and keep the picture. True if there is a new one.
    fn look(&self) -> bool {
        let (news, is_off) = {
            let session = self.runner.lock();
            (self.runner.news(), session.sys.is_off())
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
            None if news.frames > 0 && is_off => Some("The PC was turned off".to_string()),
            None => None,
        };
        if let Some(reason) = news.crash.or(stop) {
            log::warn!("{reason}");
            self.ended.store(true, Ordering::Relaxed);
        }
        let new = news.picture.is_some();
        if new {
            *lock(&self.picture) = news.picture;
        }
        new
    }

    fn goes_on(&self) -> bool {
        !self.ended.load(Ordering::Relaxed) && !self.quit.load(Ordering::Relaxed)
    }
}

/// The picture of the client
struct Screen {
    video: Video,
    encoder: Box<dyn Encoder>,
    painter: Painter,
    needs_key: bool,
    /// The shortest time between two pictures
    pause: Duration,
    last: Option<Instant>,
    /// Pictures that took longer than there is time for
    slow: u32,
}

impl Screen {
    fn show(&mut self, frame: &Frame, pixel_aspect: f64, new: bool) {
        let waited = self.last.map_or(Duration::MAX, |last| last.elapsed());
        let due = new && waited >= self.pause || self.needs_key || waited >= REPEAT;
        if !due || !self.video.is_ready() {
            return;
        }
        let start = Instant::now();
        self.last = Some(start);
        let picture = self.painter.paint(frame, pixel_aspect);
        match self.encoder.encode(&picture, self.needs_key) {
            Ok((data, key)) => self.needs_key = !self.video.send(&data, key),
            Err(error) => {
                self.needs_key = true;
                log::error!("A picture was not encoded: {error}");
            }
        }
        if start.elapsed() > self.pause * 4 / 3 {
            self.slow += 1;
            if self.slow == 100 {
                log::warn!("The pictures take too long to encode. Choose a lower resolution in the client.");
            }
        }
    }
}

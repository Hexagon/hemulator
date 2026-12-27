//! A machine that runs in a thread of its own.
//!
//! The thread runs the frames that are due and saves what the machine writes. The
//! frontend borrows the [`Session`] with [`Runner::lock`] to change something or to look
//! at it, and gets pictures and messages with [`Runner::news`]. A fault in the program
//! that ends the thread's work ends this machine only.

use crate::rom_detect::SystemType;
use crate::session::{Session, Stop};
use emu_core::types::Frame;
use std::any::Any;
use std::ops::{Deref, DerefMut};
use std::panic::{catch_unwind, AssertUnwindSafe};
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Condvar, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// Name of the threads that machines run in
pub const THREAD_NAME: &str = "machine";

/// As large as that of the main thread on most systems
const STACK_SIZE: usize = 8 << 20;

/// Longest time between two looks at the files of a machine that stands still
const MAX_IDLE: Duration = Duration::from_millis(500);

/// Longest sleep between two frames, so that a new speed is noticed soon
const MAX_SLEEP: Duration = Duration::from_millis(20);

pub struct Runner {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

/// What has happened since the last call of [`Runner::news`]
#[derive(Default)]
pub struct News {
    /// The latest picture and the shape of its pixels
    pub picture: Option<(Frame, f64)>,
    /// Frames that have run
    pub frames: usize,
    pub stop: Option<Stop>,
    /// The machine is gone because of a fault in the program. For the user.
    pub crash: Option<String>,
    /// Lines for the log
    pub log: Vec<String>,
    pub errors: Vec<String>,
    /// It was time to save what the machine has written.
    pub saved: bool,
}

struct Shared {
    machine: Mutex<Machine>,
    /// The frontend has given the session back
    returned: Condvar,
    /// Threads of the frontend that want the session
    waiting: AtomicUsize,
    news: Mutex<News>,
    new_picture: Condvar,
}

struct Machine {
    session: Session,
    quit: bool,
}

/// The [`Session`], which stands still as long as this exists
pub struct Borrowed<'a> {
    machine: MutexGuard<'a, Machine>,
    returned: &'a Condvar,
}

impl Deref for Borrowed<'_> {
    type Target = Session;

    fn deref(&self) -> &Session {
        &self.machine.session
    }
}

impl DerefMut for Borrowed<'_> {
    fn deref_mut(&mut self) -> &mut Session {
        &mut self.machine.session
    }
}

impl Drop for Borrowed<'_> {
    fn drop(&mut self) {
        self.returned.notify_one();
    }
}

/// Lock it also after a panic in a thread that had it. Then the program is about to end.
fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

impl Runner {
    /// Let a machine run. `play` gets the sound of each frame: the system, its samples
    /// and how many stereo frames they last, as in [`Played`](crate::session::Played).
    pub fn start(
        session: Session,
        play: impl FnMut(SystemType, &[i16], usize) + Send + 'static,
    ) -> std::io::Result<Self> {
        let shared = Arc::new(Shared {
            machine: Mutex::new(Machine {
                session,
                quit: false,
            }),
            returned: Condvar::new(),
            waiting: AtomicUsize::new(0),
            news: Mutex::default(),
            new_picture: Condvar::new(),
        });
        let worker = shared.clone();
        let thread = thread::Builder::new()
            .name(THREAD_NAME.to_string())
            .stack_size(STACK_SIZE)
            .spawn(move || worker.work(play))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    /// Borrow the session, after the frame that is running now.
    pub fn lock(&self) -> Borrowed<'_> {
        self.shared.waiting.fetch_add(1, Ordering::SeqCst);
        let machine = lock(&self.shared.machine);
        self.shared.waiting.fetch_sub(1, Ordering::SeqCst);
        Borrowed {
            machine,
            returned: &self.shared.returned,
        }
    }

    /// What has happened since the last call. Nothing is added while the session is
    /// borrowed.
    pub fn news(&self) -> News {
        std::mem::take(&mut lock(&self.shared.news))
    }

    /// Wait until there is a picture that [`Self::news`] has not given.
    pub fn wait_for_picture(&self, timeout: Duration) {
        let news = lock(&self.shared.news);
        let _ = self
            .shared
            .new_picture
            .wait_timeout_while(news, timeout, |news| news.picture.is_none());
    }

    /// End the thread and save what the machine has written. Returns lines for the log.
    pub fn close(mut self) -> Vec<String> {
        self.stop();
        std::mem::take(&mut lock(&self.shared.machine).session).close()
    }

    fn stop(&mut self) {
        if let Some(thread) = self.thread.take() {
            lock(&self.shared.machine).quit = true;
            self.shared.returned.notify_one();
            let _ = thread.join();
        }
    }
}

impl Drop for Runner {
    fn drop(&mut self) {
        self.stop();
    }
}

impl Shared {
    fn work(&self, mut play: impl FnMut(SystemType, &[i16], usize)) {
        let mut machine = lock(&self.machine);
        while !machine.quit {
            let session = &mut machine.session;
            let turn = catch_unwind(AssertUnwindSafe(|| self.turn(session, &mut play)));
            let next = turn.unwrap_or_else(|panic| {
                self.crashed(session, &*panic);
                None
            });
            machine = match next {
                Some(next) => {
                    drop(machine);
                    // A lock does not have to go to the one that has waited for it.
                    while self.waiting.load(Ordering::SeqCst) > 0 {
                        thread::yield_now();
                    }
                    let due_in = next.saturating_duration_since(Instant::now());
                    thread::sleep(due_in.min(MAX_SLEEP));
                    lock(&self.machine)
                }
                None => {
                    let woken = self.returned.wait_timeout(machine, MAX_IDLE);
                    woken.unwrap_or_else(PoisonError::into_inner).0
                }
            };
        }
    }

    /// Run the frames that are due. Returns when the next one is, if the machine runs.
    fn turn(
        &self,
        session: &mut Session,
        play: &mut impl FnMut(SystemType, &[i16], usize),
    ) -> Option<Instant> {
        emu_core::logging::set_machine(&session.label);
        let update = session.update_files();
        {
            let mut news = lock(&self.news);
            news.log.extend(update.log);
            news.errors.extend(update.errors);
            news.saved |= update.saved;
        }
        let system = session.sys.system_type();
        let ran = session.run(|played| {
            play(system, played.samples, played.sound_frames);
            let mut news = lock(&self.news);
            news.picture = Some((played.picture, played.pixel_aspect));
            news.frames += 1;
            self.new_picture.notify_all();
        })?;
        if ran.stop.is_some() {
            lock(&self.news).stop = ran.stop;
        }
        Some(ran.next)
    }

    /// Put away a machine that can be in any state, but save what it had written.
    fn crashed(&self, session: &mut Session, panic: &(dyn Any + Send)) {
        let name = session.sys.display_name();
        let reason = panic
            .downcast_ref::<String>()
            .map(String::as_str)
            .or_else(|| panic.downcast_ref::<&str>().copied())
            .unwrap_or("unknown fault");
        let crash = format!("{name} stopped because of a fault in the program: {reason}");
        let broken = std::mem::take(session);
        let saved = catch_unwind(AssertUnwindSafe(|| broken.close()));
        let mut news = lock(&self.news);
        news.crash = Some(crash);
        match saved {
            Ok(log) => news.log.extend(log),
            Err(_) => news
                .errors
                .push("What it wrote last could not be saved".to_string()),
        }
        self.new_picture.notify_all();
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::settings::Settings;
    use std::path::Path;

    fn nes() -> Session {
        let game = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../../test_roms/nes/test.nes");
        let mut session = Session::new();
        session
            .open_game(&game, None, None, &Settings::default())
            .unwrap();
        session
    }

    /// Collect news until `done`, for a few seconds at most.
    fn wait(runner: &Runner, done: impl Fn(&News) -> bool) -> News {
        let start = Instant::now();
        let mut all = News::default();
        while !done(&all) {
            assert!(start.elapsed() < Duration::from_secs(20));
            runner.wait_for_picture(Duration::from_millis(5));
            let news = runner.news();
            all.frames += news.frames;
            all.picture = news.picture.or(all.picture);
            all.stop = news.stop.or(all.stop);
            all.crash = news.crash.or(all.crash);
        }
        all
    }

    #[test]
    fn machines_run_by_themselves_at_the_same_time() {
        let runners = [(); 2].map(|()| Runner::start(nes(), |_, _, _| {}).unwrap());
        for runner in &runners {
            let news = wait(runner, |news| news.frames >= 5);
            assert!(news.picture.is_some());
        }
        runners[0].lock().speed = 0.0;
        runners[0].news();
        let cycles = runners[0].lock().sys.get_total_cycles();
        wait(&runners[1], |news| news.frames >= 5);
        assert_eq!(runners[0].lock().sys.get_total_cycles(), cycles);
        assert_eq!(runners[0].news().frames, 0);
    }

    #[test]
    fn a_busy_machine_can_be_borrowed() {
        let mut session = nes();
        session.benchmark = true;
        let runner = Runner::start(session, |_, _, _| {}).unwrap();
        wait(&runner, |news| news.frames > 0);
        let start = Instant::now();
        for _ in 0..5 {
            drop(runner.lock());
        }
        assert!(start.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn a_breakpoint_pauses_the_machine() {
        let mut session = nes();
        let pc = session.sys.debugger().unwrap().get_cpu_state().pc;
        let breakpoint = emu_core::breakpoints::Breakpoint::new_execute(pc);
        session.sys.breakpoint_manager_mut(0).add(breakpoint);
        session.sys.reset();
        let runner = Runner::start(session, |_, _, _| {}).unwrap();
        let news = wait(&runner, |news| news.stop.is_some());
        assert!(matches!(news.stop, Some(Stop::Breakpoint(_))));
        assert_eq!(runner.lock().speed, 0.0);
    }

    #[test]
    fn a_fault_ends_one_machine_only() {
        let broken = Runner::start(nes(), |_, _, _| panic!("a fault")).unwrap();
        let other = Runner::start(nes(), |_, _, _| {}).unwrap();
        let news = wait(&broken, |news| news.crash.is_some());
        assert!(news.crash.unwrap().ends_with("a fault"));
        assert!(!broken.lock().loaded);
        wait(&other, |news| news.frames >= 5);
        // The thread is there for the next machine.
        *broken.lock() = nes();
        wait(&broken, |news| news.crash.is_some());
    }
}

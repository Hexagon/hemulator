//! Takes the processor of the host back from the program after a while.

use std::io;
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::Duration;

/// How long the program runs at most before the devices get their time
const SLICE: Duration = Duration::from_millis(1);

/// Stops the processor when it has run for a while
pub struct Timer {
    shared: Arc<TimerShared>,
    thread: Option<JoinHandle<()>>,
}

struct TimerShared {
    is_running: AtomicBool,
    is_asleep: AtomicBool,
    ends: AtomicBool,
}

impl Timer {
    /// `stop` ends the run. It can come too late, when the next one has begun.
    pub fn new(stop: impl Fn() + Send + 'static) -> io::Result<Self> {
        let shared = Arc::new(TimerShared {
            is_running: AtomicBool::new(false),
            is_asleep: AtomicBool::new(false),
            ends: AtomicBool::new(false),
        });
        let own = shared.clone();
        let work = move || {
            let mut unused = 0;
            while !own.ends.load(Ordering::Acquire) {
                if own.is_running.load(Ordering::SeqCst) {
                    unused = 0;
                } else {
                    unused += 1;
                }
                // Without work, such as in a pause, it does not wake the host.
                if unused > 100 {
                    own.is_asleep.store(true, Ordering::SeqCst);
                    if !own.is_running.load(Ordering::SeqCst) && !own.ends.load(Ordering::Acquire) {
                        thread::park();
                    }
                    own.is_asleep.store(false, Ordering::SeqCst);
                    unused = 0;
                }
                thread::sleep(SLICE);
                if own.is_running.load(Ordering::SeqCst) {
                    stop();
                }
            }
        };
        let thread = thread::Builder::new().name("pc-vm-timer".into());
        Ok(Self {
            shared,
            thread: Some(thread.spawn(work)?),
        })
    }

    /// Whether the program runs from now on
    pub fn run(&self, is_running: bool) {
        self.shared.is_running.store(is_running, Ordering::SeqCst);
        if is_running && self.shared.is_asleep.load(Ordering::SeqCst) {
            if let Some(thread) = &self.thread {
                thread.thread().unpark();
            }
        }
    }
}

impl Drop for Timer {
    fn drop(&mut self) {
        self.shared.ends.store(true, Ordering::Release);
        if let Some(thread) = self.thread.take() {
            thread.thread().unpark();
            let _ = thread.join();
        }
    }
}

//! The whole computer: it runs by itself on threads of its own, as long as it is on.

use crate::board::{lock, memory_ranges, Board, Parts, Reach};
use crate::firmware;
use emu_core::optical::Disc;
use emu_core::usb::keyboard::Keyboard;
use emu_core::usb::tablet::Tablet;
use emu_hypervisor::{Machine, Processor, Stop, Stopper};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

/// How often the chips look at the time when no processor asks for them
const PACE: Duration = Duration::from_micros(500);

/// How long it runs on by itself
const PATIENCE: Duration = Duration::from_millis(500);

/// How often a machine that is paused looks whether it goes on
const PAUSE: Duration = Duration::from_millis(5);

/// What the user chooses
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Options {
    pub cores: u32,
    /// In bytes, whole megabytes
    pub memory: u64,
}

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum State {
    On,
    /// Software has turned it off.
    Off,
    /// The hypervisor cannot go on, and says why.
    Failed(String),
}

/// What is on the screen, in pixels from the top left: unused, red, green, blue
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Picture {
    pub width: u32,
    pub height: u32,
    pub pixels: Vec<u32>,
}

struct Shared {
    board: Arc<Mutex<Board>>,
    /// The machine that runs now. Each start makes a new one.
    machine: Mutex<Option<Machine>>,
    state: Mutex<State>,
    /// The user wants it off, or started over.
    stop: AtomicBool,
    reset: AtomicBool,
    /// When somebody has last let it run on
    looked: Mutex<Instant>,
}

impl Shared {
    fn is_paused(&self) -> bool {
        locked(&self.looked).elapsed() > PATIENCE
    }
}

fn locked<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    // Nothing can fail halfway while these are locked.
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A computer that is on. Dropping it turns it off.
pub struct Computer {
    shared: Arc<Shared>,
    thread: Option<JoinHandle<()>>,
}

impl Computer {
    /// Turn it on.
    pub fn start(options: Options, mut parts: Parts) -> Result<Self, String> {
        let firmware = firmware::code();
        let variables = parts.variables.take();
        let variables = variables.unwrap_or_else(firmware::variables);
        if variables.len() != firmware::VARIABLES_SIZE {
            return Err(
                "the file with the settings of the firmware is not one of this machine".into(),
            );
        }
        let first = machine(options, &firmware)?;
        let Options { cores, memory } = options;
        let board = Board::new(parts, variables, firmware.len() as u64, cores, memory);
        let shared = Arc::new(Shared {
            board: Arc::new(Mutex::new(board)),
            machine: Mutex::new(Some(first.0.clone())),
            state: Mutex::new(State::On),
            stop: AtomicBool::new(false),
            reset: AtomicBool::new(false),
            looked: Mutex::new(Instant::now()),
        });
        let inner = shared.clone();
        let thread = thread::Builder::new()
            .name("pc64".into())
            .spawn(move || {
                let end = live(&inner, options, &firmware, first);
                *locked(&inner.machine) = None;
                *locked(&inner.state) = end.map_or_else(State::Failed, |()| State::Off);
            })
            .map_err(|error| format!("thread: {error}"))?;
        Ok(Self {
            shared,
            thread: Some(thread),
        })
    }

    pub fn state(&self) -> State {
        locked(&self.shared.state).clone()
    }

    /// Press the reset button.
    pub fn reset(&self) {
        self.shared.reset.store(true, Ordering::SeqCst);
    }

    /// Press the power button for a moment, which asks the system to shut down. Returns false,
    /// and does nothing, if it does not listen.
    pub fn press_power_button(&self) -> bool {
        lock(&self.shared.board).press_power_button()
    }

    /// Whether the system wants to know of the power button
    pub fn hears_power_button(&self) -> bool {
        lock(&self.shared.board).hears_power_button()
    }

    /// Let it run on. It stands still when nobody has called this for half a second, so it
    /// needs nothing of the host while Hemulator is paused.
    pub fn keep_running(&self) {
        *locked(&self.shared.looked) = Instant::now();
    }

    pub fn with_keyboard(&self, work: impl FnOnce(&mut Keyboard)) {
        work(lock(&self.shared.board).keyboard());
    }

    pub fn with_tablet(&self, work: impl FnOnce(&mut Tablet)) {
        work(lock(&self.shared.board).tablet());
    }

    pub fn set_disc(&self, disc: Option<Disc>) {
        lock(&self.shared.board).set_disc(disc);
    }

    /// Turn it off, and take the disc out.
    pub fn take_disc(self) -> Option<Disc> {
        let shared = self.shared.clone();
        drop(self);
        let disc = lock(&shared.board).take_disc();
        disc
    }

    /// What is in the memory now. `None` if not all of it is there.
    pub fn read_memory(&self, address: u64, length: usize) -> Option<Vec<u8>> {
        let machine = locked(&self.shared.machine);
        let mut data = vec![0; length];
        let is_there = machine.as_ref()?.memory().read(address, &mut data);
        is_there.then_some(data)
    }

    /// The settings of the firmware, if they have changed since the last call
    pub fn changed_variables(&self) -> Option<Vec<u8>> {
        let mut board = lock(&self.shared.board);
        let flash = board.flash();
        flash.take_changed().then(|| flash.contents().to_vec())
    }

    /// What the guest has sent to the serial port since the last call
    pub fn take_text(&self) -> Vec<u8> {
        lock(&self.shared.board).take_text()
    }

    /// What is on the screen. `None` until the firmware has one.
    pub fn picture(&self) -> Option<Picture> {
        let place = lock(&self.shared.board).picture()?;
        let machine = locked(&self.shared.machine);
        let memory = machine.as_ref()?.memory();
        let mut row = vec![0; place.width as usize * 4];
        let mut pixels = Vec::with_capacity((place.width * place.height) as usize);
        for y in 0..u64::from(place.height) {
            let address = place.address.checked_add(y * u64::from(place.stride))?;
            if !memory.read(address, &mut row) {
                return None;
            }
            let (parts, _) = row.as_chunks::<4>();
            pixels.extend(parts.iter().map(|part| u32::from_le_bytes(*part)));
        }
        Some(Picture {
            width: place.width,
            height: place.height,
            pixels,
        })
    }
}

impl Drop for Computer {
    fn drop(&mut self) {
        self.shared.stop.store(true, Ordering::SeqCst);
        if let Some(thread) = self.thread.take() {
            // It reports its faults in the state.
            let _ = thread.join();
        }
    }
}

/// New processors and empty memory, with the firmware at the end of the first 4 GB
fn machine(options: Options, firmware: &[u8]) -> Result<(Machine, Vec<Processor>), String> {
    let size = firmware.len() as u64;
    let start = (1 << 32) - size;
    let mut memory = memory_ranges(options.memory);
    memory.push((start, size));
    let (machine, processors) = Machine::new(options.cores, &memory)?;
    if !machine.memory().write(start, firmware) {
        return Err("there is no room for the firmware".into());
    }
    Ok((machine, processors))
}

/// Run until it is turned off, with new processors each time it starts over.
fn live(
    shared: &Shared,
    options: Options,
    firmware: &[u8],
    first: (Machine, Vec<Processor>),
) -> Result<(), String> {
    let mut next = Some(first);
    loop {
        let (machine, processors) = match next.take() {
            Some(first) => first,
            None => {
                // The one before has to be gone first: Windows has one at a time.
                let new = self::machine(options, firmware)?;
                *locked(&shared.machine) = Some(new.0.clone());
                new
            }
        };
        if !run(shared, machine, processors)? {
            return Ok(());
        }
        *locked(&shared.machine) = None;
        lock(&shared.board).reset();
    }
}

/// Why the processors have stopped
enum End {
    Off,
    StartOver,
    Pause,
}

/// Returns whether it starts over.
fn run(shared: &Shared, machine: Machine, mut processors: Vec<Processor>) -> Result<bool, String> {
    let reach = Reach {
        machine,
        board: shared.board.clone(),
    };
    let is_set = |flag: &AtomicBool| flag.load(Ordering::SeqCst);
    loop {
        match run_until_stopped(shared, &reach, &mut processors)? {
            End::Off => return Ok(false),
            End::StartOver => return Ok(true),
            End::Pause => {}
        }
        while shared.is_paused() && !is_set(&shared.stop) && !is_set(&shared.reset) {
            thread::sleep(PAUSE);
        }
        lock(&shared.board).resume();
    }
}

fn run_until_stopped(
    shared: &Shared,
    reach: &Reach,
    processors: &mut [Processor],
) -> Result<End, String> {
    let stoppers: Vec<_> = processors.iter().map(Processor::stopper).collect();
    thread::scope(|scope| {
        let runs: Vec<_> = processors
            .iter_mut()
            .map(|processor| scope.spawn(|| processor.run(reach)))
            .collect();
        // The chips go on while no processor asks for them.
        let mut end = loop {
            let (is_off, is_reset) = reach.with(|board| (board.is_off(), board.is_reset()));
            if is_off || shared.stop.load(Ordering::SeqCst) {
                break End::Off;
            }
            if shared.reset.swap(false, Ordering::SeqCst) || is_reset {
                break End::StartOver;
            }
            // A processor that stops by itself has given up, or failed.
            if shared.is_paused() || runs.iter().any(|run| run.is_finished()) {
                break End::Pause;
            }
            thread::sleep(PACE);
        };
        stoppers.iter().for_each(Stopper::stop);
        for run in runs {
            let stop = run.join().map_err(|_| "a fault in Hemulator")??;
            // A processor that gives up starts a PC over.
            if stop == Stop::Reset && matches!(end, End::Pause) {
                end = End::StartOver;
            }
        }
        Ok(end)
    })
}

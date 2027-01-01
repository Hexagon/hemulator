//! The graphics card of the computer, for the 3D of emulated cards.
//!
//! [`Gpu`] is a connection of its own, without a window, so that the emulator's thread can
//! use it while the window draws, and tests can use it without a screen. What is drawn is up
//! to the emulated card, which brings its programs.
//!
//! Emulated cards draw with the processor when there is no [`Gpu`], and when [`Choice`] finds
//! that it is faster.

mod choice;
mod work;

use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver};
use std::sync::{Arc, Once, OnceLock};
use std::time::{Duration, Instant};

pub use choice::Choice;
pub use wgpu;
pub use work::{span, Changed, Lists, Tiles, TILE};

/// A card that takes longer than this has stopped. Operating systems restart it after a few
/// seconds.
const LONGEST_WAIT: Duration = Duration::from_secs(10);
/// The same for a program that acts as a card, in tests. That of Direct3D can need a quarter
/// of a minute for the first picture.
const LONGEST_WAIT_IN_TESTS: Duration = Duration::from_secs(600);

static IS_ALLOWED: AtomicBool = AtomicBool::new(false);
/// That of [`Gpu::chosen`]
static CARD: OnceLock<Result<Arc<Gpu>, String>> = OnceLock::new();

/// Whether emulated cards may draw with the graphics card of the computer. They may not
/// until a program says so, so that tests give the same everywhere.
pub fn allow(is_allowed: bool) {
    IS_ALLOWED.store(is_allowed, Ordering::Relaxed);
}

/// Why [`Gpu::chosen`] has no card
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum Obstacle {
    /// The user does not let emulated cards have it.
    NotAllowed,
    /// There is none that can be used.
    Missing(String),
    /// It has stopped working.
    Lost(String),
}

/// What is in the way of drawing with the graphics card, as far as is known. Nothing while it
/// is being opened, or if nobody has asked for it.
pub fn obstacle() -> Option<Obstacle> {
    if !IS_ALLOWED.load(Ordering::Relaxed) {
        return Some(Obstacle::NotAllowed);
    }
    match CARD.get()? {
        Ok(gpu) => gpu.lost().map(|reason| Obstacle::Lost(reason.into())),
        Err(reason) => Some(Obstacle::Missing(reason.clone())),
    }
}

/// An open graphics card
pub struct Gpu {
    device: wgpu::Device,
    queue: wgpu::Queue,
    name: String,
    /// It has stopped if it does not answer for so long.
    longest_wait: Duration,
    /// Why it stopped working
    lost: Arc<OnceLock<String>>,
}

impl std::fmt::Debug for Gpu {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_tuple("Gpu").field(&self.name).finish()
    }
}

/// Contents of buffers that are on their way, from [`Gpu::start_read`]
pub struct Reading {
    target: wgpu::Buffer,
    done: Receiver<Result<(), wgpu::BufferAsyncError>>,
    submission: wgpu::SubmissionIndex,
}

/// Which cards [`Gpu::open`] takes
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Kind {
    /// A real one. Programs that act as a card are slower than drawing with the processor.
    Real,
    /// Any, for tests
    Any,
}

impl Gpu {
    /// Open the fastest card. The environment variable WGPU_BACKEND can choose the interface:
    /// `vulkan`, `dx12` or `metal`.
    pub fn open(kind: Kind) -> Result<Arc<Self>, String> {
        let mut descriptor = wgpu::InstanceDescriptor::new_without_display_handle();
        // With it, Direct3D's compiler does not optimize in debug builds, and tests miss what it
        // gets wrong in the program that users have.
        descriptor.flags.remove(wgpu::InstanceFlags::DEBUG);
        let instance = wgpu::Instance::new(descriptor);
        let backends = wgpu::Backends::from_env().unwrap_or(wgpu::Backends::PRIMARY);
        let rank = |info: &wgpu::AdapterInfo| match info.device_type {
            wgpu::DeviceType::DiscreteGpu => 0,
            wgpu::DeviceType::IntegratedGpu => 1,
            wgpu::DeviceType::VirtualGpu => 2,
            wgpu::DeviceType::Other => 3,
            wgpu::DeviceType::Cpu => 4,
        };
        let adapter = pollster::block_on(instance.enumerate_adapters(backends))
            .into_iter()
            .filter(|a| kind == Kind::Any || a.get_info().device_type != wgpu::DeviceType::Cpu)
            // The same card can be there twice. Vulkan builds programs faster than Direct3D.
            .min_by_key(|a| {
                (
                    rank(&a.get_info()),
                    a.get_info().backend != wgpu::Backend::Vulkan,
                )
            })
            .ok_or("no graphics card with Vulkan, Direct3D 12 or Metal")?;
        let info = adapter.get_info();
        let descriptor = wgpu::DeviceDescriptor {
            label: Some("hemulator"),
            ..Default::default()
        };
        let (device, queue) =
            pollster::block_on(adapter.request_device(&descriptor)).map_err(|e| e.to_string())?;
        let lost = Arc::new(OnceLock::new());
        let flag = lost.clone();
        device.on_uncaptured_error(Arc::new(move |error: wgpu::Error| {
            let _ = flag.set(error.to_string());
        }));
        let flag = lost.clone();
        device.set_device_lost_callback(move |_, text| {
            let _ = flag.set(text);
        });
        Ok(Arc::new(Self {
            device,
            queue,
            name: format!("{} ({})", info.name, info.backend),
            longest_wait: match info.device_type {
                wgpu::DeviceType::Cpu => LONGEST_WAIT_IN_TESTS,
                _ => LONGEST_WAIT,
            },
            lost,
        }))
    }

    /// The card for the emulated cards: the fastest real one, if the user lets them have it
    /// and it works. The first call starts to open it, which takes a moment, so later calls
    /// have it.
    pub fn chosen() -> Option<Arc<Self>> {
        static OPENING: Once = Once::new();
        if !IS_ALLOWED.load(Ordering::Relaxed) {
            return None;
        }
        OPENING.call_once(|| {
            std::thread::spawn(|| CARD.set(Self::open(Kind::Real)));
        });
        let gpu = CARD.get()?.as_ref().ok()?;
        gpu.lost().is_none().then(|| gpu.clone())
    }

    /// The name for the user, with the interface
    pub fn name(&self) -> &str {
        &self.name
    }

    /// Why the card has stopped working, such as when its driver is replaced. What it has
    /// drawn since the last [`Gpu::read`] is gone.
    pub fn lost(&self) -> Option<&str> {
        self.lost.get().map(String::as_str)
    }

    /// The card cannot be used any more.
    fn stop(&self, reason: impl Into<String>) {
        let _ = self.lost.set(reason.into());
    }

    pub fn device(&self) -> &wgpu::Device {
        &self.device
    }

    pub fn queue(&self) -> &wgpu::Queue {
        &self.queue
    }

    /// A buffer filled with zeros
    pub fn buffer(&self, label: &str, size: u64, usage: wgpu::BufferUsages) -> wgpu::Buffer {
        self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some(label),
            size,
            usage: usage | wgpu::BufferUsages::COPY_DST,
            mapped_at_creation: false,
        })
    }

    /// Wait until the commands before are carried out, and give the contents of parts of
    /// buffers, one after the other. Offsets and sizes are in bytes and divisible by 4.
    /// Nothing if the card is lost.
    pub fn read(&self, parts: &[(&wgpu::Buffer, std::ops::Range<u64>)]) -> Option<Vec<u8>> {
        match self.start_read(parts) {
            Some(reading) => self.finish_read(reading),
            // There was nothing to read.
            None => self.lost().is_none().then(Vec::new),
        }
    }

    /// The same without the wait. The contents are those after the commands so far. Nothing
    /// if the parts are empty or the card is lost.
    pub fn start_read(&self, parts: &[(&wgpu::Buffer, std::ops::Range<u64>)]) -> Option<Reading> {
        let size: u64 = parts.iter().map(|(_, range)| range.end - range.start).sum();
        if size == 0 {
            return None;
        }
        let target = self.device.create_buffer(&wgpu::BufferDescriptor {
            label: Some("read"),
            size,
            usage: wgpu::BufferUsages::COPY_DST | wgpu::BufferUsages::MAP_READ,
            mapped_at_creation: false,
        });
        let mut commands = self.device.create_command_encoder(&Default::default());
        let mut at = 0;
        for (buffer, range) in parts {
            let size = range.end - range.start;
            commands.copy_buffer_to_buffer(buffer, range.start, &target, at, size);
            at += size;
        }
        let Some(submission) = self.queue.submit([commands.finish()]) else {
            self.stop("it takes no commands");
            return None;
        };
        let (sender, done) = channel();
        target.map_async(wgpu::MapMode::Read, .., move |result| {
            // Nobody listens if the contents are not needed after all.
            let _ = sender.send(result);
        });
        Some(Reading {
            target,
            done,
            submission,
        })
    }

    /// Wait for the contents, but not longer than this. Are they there, or the card lost?
    pub fn wait_for(&self, reading: &Reading, longest: Duration) -> bool {
        let wait = wgpu::PollType::Wait {
            submission_index: Some(reading.submission.clone()),
            timeout: Some(longest),
        };
        !matches!(self.device.poll(wait), Err(wgpu::PollError::Timeout))
    }

    /// Wait for the contents. Commands after [`Gpu::start_read`] are not waited for. Nothing
    /// if the card is lost, and then it stays so.
    pub fn finish_read(&self, reading: Reading) -> Option<Vec<u8>> {
        let wait = wgpu::PollType::Wait {
            submission_index: Some(reading.submission),
            timeout: Some(self.longest_wait),
        };
        let bytes = self.device.poll(wait).map_err(|e| e.to_string());
        let bytes = bytes.and_then(|_| {
            // Another thread that waits for the card may be the one that says so.
            let result = reading.done.recv_timeout(self.longest_wait);
            let result = result.map_err(|e| e.to_string())?;
            result.map_err(|e| e.to_string())?;
            let bytes = reading.target.get_mapped_range(..);
            Ok(bytes.map_err(|e| e.to_string())?.to_vec())
        });
        match bytes {
            Ok(bytes) => self.lost().is_none().then_some(bytes),
            Err(reason) => {
                self.stop(reason);
                None
            }
        }
    }
}

/// The card for tests. Computers without any skip them, unless HEMU_TEST_GPU says that
/// there must be one, as in CI.
///
/// All tests have the same one, as the emulated cards of the program do. Programs that act as
/// a card can crash when one is closed while another draws.
pub fn for_tests() -> Option<Arc<Gpu>> {
    static CARD: OnceLock<Result<Arc<Gpu>, String>> = OnceLock::new();
    match CARD.get_or_init(|| Gpu::open(Kind::Any)) {
        Ok(gpu) => Some(gpu.clone()),
        Err(error) => {
            assert!(!must_be_tested(), "{error}");
            None
        }
    }
}

/// Run an ignored test in a process of its own, with a card that it can take away from itself.
/// `name` is its whole name.
pub fn test_alone(name: &str) {
    if for_tests().is_none() {
        return;
    }
    let program = std::env::current_exe().expect("the tests have a file");
    let status = std::process::Command::new(program)
        .args([name, "--exact", "--ignored", "--nocapture"])
        .status()
        .expect("it starts");
    assert!(status.success(), "{name}: {status}");
}

fn must_be_tested() -> bool {
    std::env::var("HEMU_TEST_GPU").is_ok_and(|value| !value.is_empty())
}

/// The rounds of a test that compares a card with the processor. HEMU_TEST_ROUNDS asks for
/// another number of them.
///
/// Programs that act as a card can take minutes for what others do in seconds, so there are
/// no more after half a minute, unless HEMU_TEST_GPU asks for all.
pub fn test_rounds(most: u64) -> impl Iterator<Item = u64> {
    let asked = std::env::var("HEMU_TEST_ROUNDS").map(|rounds| rounds.parse().unwrap());
    let has_all = asked.is_ok() || must_be_tested();
    let start = Instant::now();
    (0..asked.unwrap_or(most))
        .take_while(move |_| has_all || start.elapsed() < Duration::from_secs(30))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn nothing_is_opened_before_the_program_allows_it() {
        assert!(Gpu::chosen().is_none());
    }

    #[test]
    fn what_is_written_can_be_read() {
        let Some(gpu) = for_tests() else { return };
        assert!(!gpu.name().is_empty());
        let buffer = gpu.buffer("test", 64, wgpu::BufferUsages::COPY_SRC);
        gpu.queue().write_buffer(&buffer, 8, &[1, 2, 3, 4]);
        let bytes = gpu.read(&[(&buffer, 4..16), (&buffer, 8..12)]).unwrap();
        assert_eq!(bytes, [0, 0, 0, 0, 1, 2, 3, 4, 0, 0, 0, 0, 1, 2, 3, 4]);
        // What is written later is not in it.
        let reading = gpu.start_read(&[(&buffer, 8..12)]).unwrap();
        gpu.queue().write_buffer(&buffer, 8, &[5; 4]);
        gpu.queue().submit([]);
        assert_eq!(gpu.finish_read(reading).unwrap(), [1, 2, 3, 4]);
        assert_eq!(gpu.read(&[(&buffer, 8..12)]).unwrap(), [5; 4]);
        assert_eq!(gpu.lost(), None);
    }

    #[test]
    fn a_card_that_stops_is_lost() {
        test_alone("tests::alone_a_card_stops");
    }

    #[test]
    #[ignore = "takes the card away: run by a_card_that_stops_is_lost"]
    fn alone_a_card_stops() {
        let gpu = for_tests().unwrap();
        let buffer = gpu.buffer("test", 64, wgpu::BufferUsages::COPY_SRC);
        gpu.device().destroy();
        assert_eq!(gpu.read(&[(&buffer, 0..4)]), None);
        assert!(gpu.lost().is_some());
        // Nothing of this stops the program.
        let buffer = gpu.buffer("test", 64, wgpu::BufferUsages::COPY_SRC);
        gpu.queue().write_buffer(&buffer, 8, &[1, 2, 3, 4]);
        assert_eq!(gpu.read(&[(&buffer, 0..4)]), None);
        assert_eq!(gpu.read(&[]), None);
    }
}

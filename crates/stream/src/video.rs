//! When the picture goes as video instead of the exact tiles of [`crate::picture`].
//!
//! Video has the same size whatever moves, and a screen unpacks it with a chip. But it is never
//! exact, so a picture that stands still is sent exactly after a moment, and simple pictures
//! always are. How video is encoded is not known here: a [`crate::Host`] brings that along.

use serde::{Deserialize, Serialize};
use std::time::{Duration, Instant};

/// How the picture is sent
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Way {
    /// Video for pictures that need much, if both sides can do that
    #[default]
    Automatic,
    /// Video for all that moves, if both sides can do that
    Video,
    /// Never video
    Exact,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct VideoFormat {
    pub width: usize,
    pub height: usize,
    /// Pictures a second
    pub rate: u32,
    /// Bits a second, at that rate
    pub bit_rate: u32,
}

/// Makes H.264 (Annex B) in which each picture only needs the ones before it
pub trait VideoEncoder: Send {
    /// False while it is being opened. An error if it does not work.
    fn is_ready(&mut self) -> Result<bool, String>;

    /// The next picture can be read without the ones before it
    fn start_again(&mut self);

    fn set_bit_rate(&mut self, bit_rate: u32);

    /// One picture with 0xRRGGBB pixels, and whether it can be read without others
    fn encode(&mut self, pixels: &[u32]) -> Result<(Vec<u8>, bool), String>;
}

/// Starts to open an encoder, without waiting for it
pub type OpenVideo = Box<dyn Fn(VideoFormat) -> Result<Box<dyn VideoEncoder>, String> + Send>;

/// The pictures a second that the bit rate is for
const RATE: u32 = 60;
/// Bytes for each pixel at 60 pictures a second. 640 x 480 gets 10 Mbit/s.
const BYTES: f64 = 0.07;
/// The most of what the network can take, as some pictures are larger than others
const SHARE: f64 = 0.8;
/// The network has to change so much before the bit rate does
const CHANGE: f64 = 1.2;
/// Exact pictures that are larger than this at 60 a second are heavy: 8 Mbit/s
const HEAVY: f64 = 16_000.0;
/// So many more heavy ones than others, and video takes over
const ENOUGH: u32 = 6;
/// Milliseconds to encode a picture that are too long, as the next one comes soon
const LONG: f64 = 14.0;
const REST: Duration = Duration::from_secs(30);
/// How many times the same picture comes until it is sent exactly
const STILL: u32 = 12;
/// Encoders of chips do not take less, and nobody has more
const LEAST: (usize, usize) = (160, 128);
const MOST: usize = 4096;
/// Video has a color for four pixels, so a picture that is no wider than this is doubled
const NARROW: usize = 400;

/// What to do with a picture
#[derive(Debug, PartialEq, Eq)]
pub enum Step {
    Exact,
    /// Exactly, from the beginning, if it fits
    Settle,
    Video,
    /// The client has it
    Nothing,
}

#[derive(Default)]
pub struct Video {
    way: Way,
    open: Option<OpenVideo>,
    encoder: Option<Box<dyn VideoEncoder>>,
    /// Of the encoder
    size: (usize, usize),
    bit_rate: u32,
    /// It did not work, so do without
    has_failed: bool,
    /// Milliseconds to encode a picture, and until when to do without as that is too long
    work: f64,
    rests_until: Option<Instant>,
    /// The last picture went as video
    pub is_on: bool,
    last: Vec<u32>,
    last_size: (usize, usize),
    still: u32,
    heavy: u32,
    doubled: Vec<u32>,
}

impl Video {
    pub fn set(&mut self, way: Way, open: Option<OpenVideo>) {
        self.way = way;
        self.open = open;
        self.heavy = 0;
        self.has_failed = false;
        self.rests_until = None;
    }

    /// Whether the last picture should be shown again, as the client does not have it exactly
    pub fn wants_more(&self) -> bool {
        self.is_on && self.still < STILL
    }

    /// Do without from now on
    pub fn fail(&mut self, error: &str) {
        if !self.has_failed {
            log::warn!("Without video from now on: {error}");
        }
        self.has_failed = true;
        self.encoder = None;
    }

    /// A picture took so many bytes without video, or would have taken more if it `is_rough`.
    /// `every` is how many 60ths of a second lie between two pictures.
    pub fn sent_exactly(&mut self, bytes: usize, is_rough: bool, every: f64) {
        if is_rough || bytes as f64 > HEAVY * every {
            self.heavy = (self.heavy + 1).min(ENOUGH);
        } else {
            self.heavy = self.heavy.saturating_sub(1);
        }
    }

    /// A picture was encoded in `time` milliseconds. Another program can need the graphics chip,
    /// such as a game on the same computer.
    pub fn took(&mut self, time: f64, now: Instant) {
        self.work += (time.min(LONG * 3.0) - self.work) * 0.1;
        if self.way == Way::Automatic && self.work > LONG {
            log::info!("The graphics chip is busy, so there is no video for a while");
            self.work = 0.0;
            self.heavy = 0;
            self.rests_until = Some(now + REST);
        }
    }

    /// What to do with this picture. `can_show` is whether the client knows video.
    pub fn next(&mut self, pixels: &[u32], size: (usize, usize), can_show: bool) -> Step {
        if !can_show || self.open.is_none() || self.has_failed || self.way == Way::Exact {
            return self.leave();
        }
        if let Some(until) = self.rests_until {
            if Instant::now() < until {
                return self.leave();
            }
            self.rests_until = None;
        }
        let pixels = &pixels[..size.0 * size.1];
        let is_same = size == self.last_size && pixels == self.last;
        if is_same {
            self.still = self.still.saturating_add(1);
            return match self.still {
                _ if !self.is_on => Step::Exact,
                STILL => Step::Settle,
                _ => Step::Nothing,
            };
        }
        self.still = 0;
        self.last.clear();
        self.last.extend_from_slice(pixels);
        self.last_size = size;
        if !self.is_on && self.way == Way::Automatic && self.heavy < ENOUGH {
            return Step::Exact;
        }
        match self.is_ready(size) {
            Ok(true) => {
                self.is_on = true;
                Step::Video
            }
            Ok(false) => self.leave(),
            Err(error) => {
                self.fail(&error);
                self.leave()
            }
        }
    }

    /// It was sent exactly after all
    pub fn settled(&mut self) {
        self.is_on = false;
        self.heavy = 0;
    }

    fn leave(&mut self) -> Step {
        if std::mem::take(&mut self.is_on) {
            self.last_size = (0, 0);
        }
        Step::Exact
    }

    fn is_ready(&mut self, size: (usize, usize)) -> Result<bool, String> {
        let times = if size.0 <= NARROW { 2 } else { 1 };
        let wanted = (size.0 * times, size.1 * times);
        let (width, height) = wanted;
        let fits = width % 2 + height % 2 == 0
            && width >= LEAST.0
            && height >= LEAST.1
            && width.max(height) <= MOST;
        if !fits {
            return Ok(false);
        }
        if self.encoder.is_none() || self.size != wanted {
            let open = self.open.as_ref().ok_or("There is no video")?;
            self.bit_rate = (bytes(wanted, 1.0) * 8.0) as u32 * RATE;
            // The old one goes first, as some chips have few
            self.encoder = None;
            self.encoder = Some(open(VideoFormat {
                width,
                height,
                rate: RATE,
                bit_rate: self.bit_rate,
            })?);
            self.size = wanted;
        }
        self.encoder.as_mut().map_or(Ok(false), |it| it.is_ready())
    }

    /// The picture that [`Video::next`] got last. `budget` is how many bytes it may have.
    pub fn encode(&mut self, budget: usize, every: f64) -> Result<(Vec<u8>, bool), String> {
        let encoder = self.encoder.as_mut().ok_or("There is no video")?;
        let wanted = bytes(self.size, every).min(budget as f64 * SHARE) * 8.0 * f64::from(RATE);
        let change = wanted / f64::from(self.bit_rate.max(1));
        if !(1.0 / CHANGE..CHANGE).contains(&change) {
            self.bit_rate = wanted as u32;
            encoder.set_bit_rate(self.bit_rate);
        }
        if self.size == self.last_size {
            return encoder.encode(&self.last);
        }
        self.doubled.clear();
        for row in self.last.chunks_exact(self.last_size.0) {
            let start = self.doubled.len();
            self.doubled
                .extend(row.iter().flat_map(|&pixel| [pixel; 2]));
            self.doubled.extend_from_within(start..);
        }
        encoder.encode(&self.doubled)
    }

    /// Of what is encoded
    pub fn size(&self) -> (usize, usize) {
        self.size
    }

    /// The client has nothing of the video
    pub fn start_again(&mut self) {
        if let Some(encoder) = &mut self.encoder {
            encoder.start_again();
        }
    }
}

fn bytes((width, height): (usize, usize), every: f64) -> f64 {
    (width * height) as f64 * BYTES * every
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::sync::{Arc, Mutex};

    /// Is ready the second time, and gives what it got
    #[derive(Default)]
    struct Fake {
        asked: u32,
        rates: Arc<Mutex<Vec<u32>>>,
    }

    impl VideoEncoder for Fake {
        fn is_ready(&mut self) -> Result<bool, String> {
            self.asked += 1;
            Ok(self.asked > 1)
        }
        fn start_again(&mut self) {}
        fn set_bit_rate(&mut self, bit_rate: u32) {
            self.rates.lock().unwrap().push(bit_rate);
        }
        fn encode(&mut self, pixels: &[u32]) -> Result<(Vec<u8>, bool), String> {
            Ok((vec![pixels[1] as u8, pixels[2] as u8], false))
        }
    }

    const SIZE: (usize, usize) = (640, 480);

    fn video(way: Way) -> Video {
        let mut video = Video::default();
        video.set(way, Some(Box::new(|_| Ok(Box::new(Fake::default())))));
        video
    }

    fn picture(number: u32) -> Vec<u32> {
        (0..640 * 480).map(|at| at + number).collect()
    }

    #[test]
    fn video_begins_when_it_is_open_and_ends_when_all_stands_still() {
        let mut video = video(Way::Video);
        assert_eq!(video.next(&picture(0), SIZE, true), Step::Exact);
        assert_eq!(video.next(&picture(1), SIZE, true), Step::Video);
        assert_eq!(video.next(&picture(2), SIZE, true), Step::Video);
        assert!(video.wants_more());
        for _ in 1..STILL {
            assert_eq!(video.next(&picture(2), SIZE, true), Step::Nothing);
        }
        assert_eq!(video.next(&picture(2), SIZE, true), Step::Settle);
        assert!(!video.wants_more());
        // It did not fit, so the client keeps the video
        assert_eq!(video.next(&picture(2), SIZE, true), Step::Nothing);
        assert_eq!(video.next(&picture(3), SIZE, true), Step::Video);
        video.settled();
        assert_eq!(video.next(&picture(3), SIZE, true), Step::Exact);
        assert_eq!(video.next(&picture(4), SIZE, true), Step::Video);
    }

    #[test]
    fn simple_pictures_stay_exact() {
        let mut video = video(Way::Automatic);
        for number in 0..20 {
            assert_eq!(video.next(&picture(number), SIZE, true), Step::Exact);
            // A large one now and then is nothing
            video.sent_exactly(if number % 2 == 0 { 50_000 } else { 9_000 }, false, 1.0);
        }
        // As much as at 60 a second is not heavy when there are 30
        for number in 20..40 {
            assert_eq!(video.next(&picture(number), SIZE, true), Step::Exact);
            video.sent_exactly(20_000, false, 2.0);
        }
        let mut steps = (40..60).map(|number| {
            video.sent_exactly(
                if number % 2 == 0 { 50_000 } else { 9_000 },
                number % 2 == 1,
                1.0,
            );
            video.next(&picture(number), SIZE, true)
        });
        assert!(steps.any(|step| step == Step::Video));
        assert!(steps.all(|step| step == Step::Video));
    }

    #[test]
    fn a_busy_chip_gets_a_rest() {
        for (way, step) in [(Way::Automatic, Step::Exact), (Way::Video, Step::Video)] {
            let mut video = video(way);
            for number in 0..10 {
                video.sent_exactly(50_000, false, 1.0);
                video.next(&picture(number), SIZE, true);
            }
            assert!(video.is_on);
            for _ in 0..30 {
                video.took(6.0, Instant::now());
            }
            // One that takes long is nothing
            video.took(100.0, Instant::now());
            assert_eq!(video.next(&picture(10), SIZE, true), Step::Video);
            for _ in 0..15 {
                video.took(25.0, Instant::now());
            }
            for number in 11..30 {
                video.sent_exactly(50_000, false, 1.0);
                assert_eq!(video.next(&picture(number), SIZE, true), step);
            }
            video.rests_until = video.rests_until.map(|_| Instant::now());
            video.sent_exactly(50_000, false, 1.0);
            assert_eq!(video.next(&picture(30), SIZE, true), Step::Video);
        }
    }

    #[test]
    fn it_goes_on_without_video() {
        for (way, can_show) in [(Way::Exact, true), (Way::Video, false)] {
            let mut video = video(way);
            for number in 0..5 {
                assert_eq!(video.next(&picture(number), SIZE, can_show), Step::Exact);
            }
        }
        let mut video = video(Way::Video);
        video.next(&picture(0), SIZE, true);
        assert_eq!(video.next(&picture(1), SIZE, true), Step::Video);
        video.fail("broken");
        assert_eq!(video.next(&picture(2), SIZE, true), Step::Exact);
        // Odd or tiny
        let mut video = self::video(Way::Video);
        for size in [(639, 480), (70, 60)] {
            for number in 0..5 {
                assert_eq!(video.next(&picture(number), size, true), Step::Exact);
            }
        }
    }

    #[test]
    fn small_pictures_are_doubled_and_the_bit_rate_follows_the_network() {
        let rates = Arc::<Mutex<Vec<u32>>>::default();
        let copy = rates.clone();
        let mut video = Video::default();
        let open = move |_| -> Result<Box<dyn VideoEncoder>, String> {
            let rates = copy.clone();
            Ok(Box::new(Fake { asked: 1, rates }))
        };
        video.set(Way::Video, Some(Box::new(open)));
        assert_eq!(video.next(&picture(7), (320, 240), true), Step::Video);
        assert_eq!(video.encode(100_000, 1.0), Ok((vec![7, 8], false)));
        assert_eq!(video.size(), SIZE);
        assert!(rates.lock().unwrap().is_empty());
        video.encode(10_000, 1.0).unwrap();
        video.encode(10_100, 1.0).unwrap();
        assert_eq!(*rates.lock().unwrap(), [8_000 * 8 * 60]);
    }
}

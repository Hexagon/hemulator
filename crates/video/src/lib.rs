//! H.264 by the graphics chip of this computer, with little delay.
//!
//! There is no encoder in here, and none comes with it: the one of the chip is used through the
//! driver of its maker. A computer without one gives an error, and the caller has to do without.
//!
//! - Windows: Media Foundation, which has the chips of all makers
//! - Elsewhere nothing yet

mod colors;
#[cfg(windows)]
#[path = "windows.rs"]
mod system;

#[cfg(not(windows))]
mod system {
    pub enum Chip {}

    impl Chip {
        pub fn new(_: super::Format) -> Result<Self, String> {
            Err("No H.264 encoder is known for this system".to_string())
        }
        pub fn name(&self) -> &str {
            match *self {}
        }
        pub fn encode(&mut self, _: &[u8], _: bool) -> Result<Vec<u8>, String> {
            match *self {}
        }
        pub fn set_bit_rate(&mut self, _: u32) {
            match *self {}
        }
    }
}

use std::sync::mpsc::{channel, Receiver, RecvTimeoutError, Sender, TryRecvError};
use std::time::Duration;

/// A driver that takes longer than this for a picture hangs
const PATIENCE: Duration = Duration::from_secs(1);

/// Whether there is a way to encoders on this system. This computer may have none all the same.
pub const IS_KNOWN: bool = cfg!(windows);

/// What is to be encoded
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Format {
    /// In pixels, both even
    pub width: usize,
    pub height: usize,
    /// Pictures a second
    pub rate: u32,
    /// Bits a second
    pub bit_rate: u32,
}

/// The encoder on the thread that it was made on
struct Worker {
    chip: system::Chip,
    format: Format,
    /// The picture as the chip takes it
    planes: Vec<u8>,
    needs_key: bool,
}

impl Worker {
    fn new(format: Format) -> Result<Self, String> {
        let Format { width, height, .. } = format;
        if width == 0 || height == 0 || width % 2 + height % 2 > 0 {
            return Err(format!("{width} x {height} pixels cannot be encoded"));
        }
        Ok(Self {
            chip: system::Chip::new(format)?,
            format,
            planes: vec![0; width * height * 3 / 2],
            needs_key: true,
        })
    }

    fn encode(&mut self, order: &Order) -> Result<Encoded, String> {
        let Format { width, height, .. } = self.format;
        let pixels = order.pixels.get(..width * height);
        let pixels = pixels.ok_or("Too few pixels")?;
        if self.format.bit_rate != order.bit_rate {
            self.format.bit_rate = order.bit_rate;
            self.chip.set_bit_rate(order.bit_rate);
        }
        self.needs_key |= order.is_first;
        colors::to_planes(pixels, width, &mut self.planes);
        let data = self.chip.encode(&self.planes, self.needs_key)?;
        let is_whole = parts(&data).any(|kind| kind == part::KEY);
        if self.needs_key && !is_whole {
            return Err("The encoder did not begin anew".to_string());
        }
        self.needs_key = false;
        Ok(Encoded { data, is_whole })
    }
}

/// A picture to encode
struct Order {
    pixels: Vec<u32>,
    bit_rate: u32,
    is_first: bool,
}

/// A picture that is encoded
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Encoded {
    /// The parts of the stream, each with a start code (Annex B)
    pub data: Vec<u8>,
    /// It can be read without the pictures before it
    pub is_whole: bool,
}

/// Each picture becomes one message, and none waits for the next one. The chip is opened and
/// used on a thread of its own, as opening it takes about half a second and a driver can hang.
/// The thread ends by itself after the encoder is dropped.
pub struct Encoder {
    format: Format,
    orders: Sender<Order>,
    answers: Receiver<Result<(Encoded, Vec<u32>), String>>,
    opened: Receiver<Result<String, String>>,
    name: Option<String>,
    /// Used again for the next picture
    pixels: Vec<u32>,
    is_first: bool,
}

impl Encoder {
    /// Start to open one. See [`Encoder::name`] for whether that worked.
    pub fn open(format: Format) -> Result<Self, String> {
        let (orders, todo) = channel::<Order>();
        let (done, answers) = channel();
        let (tell, opened) = channel();
        let work = move || {
            let mut worker = match Worker::new(format) {
                Ok(worker) => worker,
                Err(error) => {
                    let _ = tell.send(Err(error));
                    return;
                }
            };
            let _ = tell.send(Ok(worker.chip.name().to_string()));
            for order in todo {
                let answer = worker.encode(&order);
                if done.send(answer.map(|data| (data, order.pixels))).is_err() {
                    return;
                }
            }
        };
        let thread = std::thread::Builder::new().name("video".into());
        thread.spawn(work).map_err(|error| error.to_string())?;
        Ok(Self {
            format,
            orders,
            answers,
            opened,
            name: None,
            pixels: Vec::new(),
            is_first: true,
        })
    }

    /// The name that the maker of the chip gave the encoder, or `None` while it is being opened.
    /// An error if this computer cannot do it. It does not wait.
    pub fn name(&mut self) -> Result<Option<&str>, String> {
        if self.name.is_none() {
            match self.opened.try_recv() {
                Ok(name) => self.name = Some(name?),
                Err(TryRecvError::Empty) => {}
                Err(TryRecvError::Disconnected) => return Err("The encoder is gone".to_string()),
            }
        }
        Ok(self.name.as_deref())
    }

    pub fn format(&self) -> Format {
        self.format
    }

    /// The next picture can be read without the ones before it
    pub fn start_again(&mut self) {
        self.is_first = true;
    }

    /// From the next picture on
    pub fn set_bit_rate(&mut self, bit_rate: u32) {
        self.format.bit_rate = bit_rate;
    }

    /// Encode 0xRRGGBB pixels, which waits until that is done. Do without the encoder after an
    /// error.
    pub fn encode(&mut self, pixels: &[u32]) -> Result<Encoded, String> {
        let gone = "The encoder is gone";
        let mut copy = std::mem::take(&mut self.pixels);
        copy.clear();
        copy.extend_from_slice(pixels);
        let order = Order {
            pixels: copy,
            bit_rate: self.format.bit_rate,
            is_first: std::mem::take(&mut self.is_first),
        };
        self.orders.send(order).map_err(|_| gone)?;
        let answer = self.answers.recv_timeout(PATIENCE);
        let (encoded, pixels) = answer.map_err(|error| match error {
            RecvTimeoutError::Timeout => "The encoder hangs",
            RecvTimeoutError::Disconnected => gone,
        })??;
        self.pixels = pixels;
        Ok(encoded)
    }
}

/// Kinds of parts of a stream
mod part {
    /// A picture that needs no other
    pub const KEY: u8 = 5;
    /// What a decoder has to know first, such as the size
    #[cfg_attr(not(windows), allow(dead_code))]
    pub const SEQUENCE: u8 = 7;
}

/// The kinds of the parts in a stream with start codes
fn parts(data: &[u8]) -> impl Iterator<Item = u8> + '_ {
    let starts = data.windows(4).filter(|four| four[..3] == [0, 0, 1]);
    starts.map(|four| four[3] & 31)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_parts_of_a_stream_are_found() {
        let data = [0, 0, 0, 1, 0x67, 9, 0, 0, 1, 0x68, 0, 0, 1, 0x65, 1, 0, 0];
        assert_eq!(parts(&data).collect::<Vec<_>>(), [7, 8, 5]);
    }

    #[test]
    fn it_says_when_there_is_none() {
        let format = Format {
            width: 3,
            height: 2,
            rate: 60,
            bit_rate: 1,
        };
        let mut encoder = Encoder::open(format).unwrap();
        // Only the first error counts, as the thread may not have ended by then
        let has_opened = loop {
            match encoder.name() {
                Ok(None) => std::thread::yield_now(),
                result => break result.is_ok(),
            }
        };
        assert!(!has_opened);
        assert!(encoder.encode(&[0; 6]).is_err());
    }

    #[test]
    fn an_odd_size_is_refused() {
        let format = |width, height| Format {
            width,
            height,
            rate: 60,
            bit_rate: 1,
        };
        for (width, height) in [(3, 2), (2, 3), (0, 2)] {
            assert!(Worker::new(format(width, height)).is_err());
        }
    }
}

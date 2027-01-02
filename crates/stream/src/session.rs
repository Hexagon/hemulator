//! One client that plays, from when it comes until it leaves

use crate::input::Input;
use crate::pace::Pace;
use crate::picture::{Encoder, VIDEO};
use crate::rows::Rows;
use crate::video::{OpenVideo, Step, Video, Way};
use crate::{lock, web_socket, Shared};
use serde::Deserialize;
use std::io::{BufReader, Write};
use std::net::{IpAddr, Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, AtomicU32, AtomicU64, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};
use web_socket::Between;

/// A client says something at least every second. One that is silent for so long is gone.
const SILENCE: Duration = Duration::from_secs(6);
/// A picture that takes longer does not arrive any more
const STUCK: Duration = Duration::from_secs(10);
/// In characters
const LONGEST_PROBLEM: usize = 300;
/// How often the way to the client and back is measured, if no picture is in front then
const ASK: Duration = Duration::from_millis(250);
/// How often the client gets the numbers that only the server knows
const TELL: Duration = Duration::from_secs(1);
/// A picture that stands still may have so many times the bytes of others to be exact
const SETTLE: usize = 6;
/// Parts of sound that wait for the network, each as long as a picture. More are left out.
const MOST_SOUND: usize = 30;

/// Shake a gamepad, from 0 to 65535 for the slow and the fast motor
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rumble {
    pub pad: u16,
    pub strength: [u16; 2],
}

fn add(count: &AtomicU32) {
    count.fetch_add(1, Ordering::Relaxed);
}

/// A client that is ready. The parts can go to different threads.
pub struct Stream {
    pub screen: Screen,
    pub speaker: Speaker,
    /// Has no more when the client is gone
    pub input: Receiver<Input>,
    pub connection: Connection,
}

/// A WebSocket that several threads write to
struct Socket {
    stream: Mutex<TcpStream>,
    /// Ends all that waits for it
    handle: TcpStream,
}

impl Socket {
    fn new(stream: &TcpStream) -> std::io::Result<Self> {
        stream.set_nodelay(true)?;
        stream.set_read_timeout(Some(SILENCE))?;
        stream.set_write_timeout(Some(SILENCE))?;
        Ok(Self {
            stream: Mutex::new(stream.try_clone()?),
            handle: stream.try_clone()?,
        })
    }

    fn write_raw(&self, data: &[u8]) -> std::io::Result<()> {
        lock(&self.stream).write_all(data)
    }

    fn write(&self, data: &[u8], is_text: bool) -> bool {
        web_socket::write(&mut *lock(&self.stream), data, is_text).is_ok()
    }

    fn tell(&self, message: &serde_json::Value) {
        self.write(message.to_string().as_bytes(), true);
    }

    fn tell_end(&self, reason: &str) {
        self.tell(&serde_json::json!({ "kind": "end", "reason": reason }));
    }

    fn close(&self) {
        let _ = self.handle.shutdown(Shutdown::Both);
    }
}

pub struct Session {
    pub client: IpAddr,
    socket: Socket,
    /// The sound has a connection of its own, so that it never waits for a picture
    sound: Mutex<Option<Sound>>,
    pace: Mutex<Pace>,
    /// For [`Stream::input`], until the client is gone
    input: Mutex<Option<Sender<Input>>>,
    closed: AtomicBool,
    counts: Counts,
    /// The client can show video
    has_video: AtomicBool,
    /// Of the sound, a second
    rate: u32,
    /// For the times in what is sent
    start: Instant,
}

/// What happened to the pictures and the sound, for finding out why it is not smooth
#[derive(Default)]
struct Counts {
    sent: AtomicU32,
    /// Too much was on its way already
    skipped: AtomicU32,
    /// The client showed it already
    same: AtomicU32,
    /// Sent, but not exactly, as there was too little room
    rough: AtomicU32,
    /// Sent as video
    video: AtomicU32,
    /// Samples that the machine made, for how fast it runs
    samples: AtomicU64,
    /// Parts of sound that had no room
    sound: AtomicU32,
    /// How often the client had no sound in time, and the most milliseconds that waited there
    gaps: AtomicU32,
    most_wait: AtomicU32,
    /// How long the client took to unpack JPEG images: how many pictures, and the sum and the
    /// most of the milliseconds
    unpacked: Mutex<(u32, f64, f64)>,
    /// The same for how long the server took to pack pictures
    packed: Mutex<(u32, f64, f64)>,
    /// When the last part of the sound was made, and the longest time in milliseconds between two
    /// of them: since the client was told, and ever. That is when the machine itself stops.
    sound_pause: Mutex<(Option<Instant>, u32, u32)>,
}

struct Sound {
    parts: SyncSender<Vec<u8>>,
    socket: Arc<Socket>,
}

impl Session {
    pub fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Relaxed)
    }

    /// Show the player why it ends
    pub fn tell_end(&self, reason: &str) {
        self.socket.tell_end(reason);
    }

    fn summary(&self) -> String {
        let Counts {
            sent,
            skipped,
            same,
            rough,
            video,
            sound,
            gaps,
            most_wait,
            unpacked,
            packed,
            sound_pause,
            samples,
        } = &self.counts;
        let speed = self.speed(samples.load(Ordering::Relaxed), self.start.elapsed());
        let [sent, skipped, same, rough, video, sound, gaps, most_wait] =
            [sent, skipped, same, rough, video, sound, gaps, most_wait]
                .map(|count| count.load(Ordering::Relaxed));
        let (trip, longest) = {
            let pace = lock(&self.pace);
            (pace.longest_trip(), pace.longest())
        };
        let times = |who: &str, times: &Mutex<(u32, f64, f64)>| {
            let (count, sum, most) = *lock(times);
            if count == 0 {
                return String::new();
            }
            let usual = sum / f64::from(count);
            format!(" {who} {usual:.1} ms, and at most {most:.0} ms.")
        };
        let pause = lock(sound_pause).2;
        let packed = times("Packing a picture took", packed);
        let unpacked = times("Unpacking JPEG took the client", unpacked);
        format!(
            "In {} s: {sent} pictures ({video} of them video and {rough} rough), {skipped} skipped, {same} unchanged, {sound} parts of \
             sound left out. The sound had {gaps} gaps, and at most {most_wait} ms of it waited. \
             The longest wait was {} ms for a picture and {} ms for an answer from the network. The machine ran at {speed} % of its speed, and stopped for at most {pause} ms.{packed}{unpacked}",
            self.start.elapsed().as_secs(),
            longest.as_millis(),
            trip.as_millis(),
        )
    }

    /// How fast the machine ran to make so many samples, in percent
    fn speed(&self, samples: u64, time: Duration) -> u32 {
        let wanted = f64::from(self.rate) * time.as_secs_f64();
        (samples as f64 / wanted.max(1.0) * 100.0).round() as u32
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        self.socket.close();
        // Not when the thread that reads notices, which can take until [`SILENCE`] on Windows
        lock(&self.input).take();
        if let Some(sound) = lock(&self.sound).take() {
            sound.socket.close();
        }
    }
}

/// Sends the picture to a client
pub struct Screen {
    session: Arc<Session>,
    encoder: Encoder,
    video: Video,
    rows: Rows,
    asked: Instant,
    told: Instant,
    /// The client has got video already
    has_begun: bool,
    /// Skipped, the same, rough and video, at that time
    before: [u32; 4],
    samples_before: u64,
    /// Of the pictures since then: how many, and the milliseconds to pack and to send them
    work: [f64; 3],
}

impl Screen {
    fn new(session: Arc<Session>) -> Self {
        let now = Instant::now();
        Self {
            session,
            encoder: Encoder::new(),
            video: Video::default(),
            rows: Rows::default(),
            asked: now,
            told: now,
            has_begun: false,
            before: [0; 4],
            samples_before: 0,
            work: [0.0; 3],
        }
    }

    /// Whether the client has shown enough of what it got. A picture that comes too early is
    /// better left out than sent, as it would only wait.
    pub fn is_ready(&mut self) -> bool {
        self.measure();
        let pace = lock(&self.session.pace);
        if pace.silence(Instant::now()) > STUCK {
            log::warn!(
                "The client {} does not show the picture",
                self.session.client
            );
            drop(pace);
            let reason = "This device did not show the picture in time";
            self.session.tell_end(reason);
            self.session.close();
            return false;
        }
        pace.is_ready()
    }

    /// A new picture came before the last one could be sent
    pub fn skip(&mut self) {
        add(&self.session.counts.skipped);
        lock(&self.session.pace).made(Instant::now());
    }

    fn measure(&mut self) {
        let (session, now) = (&self.session, Instant::now());
        let waits = now - self.asked;
        if waits >= ASK * 4 || waits >= ASK && lock(&session.pace).is_idle() {
            self.asked = now;
            let time = (now - session.start).as_micros() as u64;
            // The one who reads notices if this fails
            let _ = web_socket::ping(&mut *lock(&session.socket.stream), &time.to_le_bytes());
        }
        let time = now - self.told;
        if time >= TELL {
            self.told = now;
            let samples = session.counts.samples.load(Ordering::Relaxed);
            let speed = session.speed(samples - self.samples_before, time);
            self.samples_before = samples;
            let counts = &session.counts;
            let counts = [&counts.skipped, &counts.same, &counts.rough, &counts.video];
            let counts = counts.map(|count| count.load(Ordering::Relaxed));
            let [skipped, same, rough, video] =
                [0, 1, 2, 3].map(|i| counts[i].wrapping_sub(self.before[i]));
            self.before = counts;
            let (trip, budget) = {
                let pace = lock(&session.pace);
                (pace.trip().as_secs_f64() * 1000.0, pace.budget())
            };
            let [count, pack, send] = std::mem::take(&mut self.work);
            let usual = |time: f64| (time / count.max(1.0) * 10.0).round() / 10.0;
            session.socket.tell(&serde_json::json!({
                "kind": "facts", "skipped": skipped, "same": same, "rough": rough,
                "video": video, "speed": speed,
                "pause": std::mem::take(&mut lock(&session.counts.sound_pause).1),
                "trip": trip.round(), "pack": usual(pack), "send": usual(send),
                "quality": self.encoder.quality(), "budget": budget,
            }));
        }
    }

    /// Whether the last picture is worth showing again, since the client does not have it
    /// exactly yet
    pub fn wants_more(&self) -> bool {
        self.encoder.is_rough() || self.video.wants_more()
    }

    /// How the pictures go from now on. `open` is for video, if there is any.
    pub fn set_way(&mut self, way: Way, open: Option<OpenVideo>) {
        self.video.set(way, open);
    }

    /// Show a picture with 0xRRGGBB pixels. `pixel_aspect` is the width of a pixel divided by
    /// its height.
    pub fn show(&mut self, pixels: &[u32], size: (usize, usize), pixel_aspect: f64) {
        let (budget, every) = {
            let pace = lock(&self.session.pace);
            if pace.is_client_slow() && self.encoder.quality() > 0 {
                self.encoder.use_few_colors();
            }
            (pace.budget(), pace.every())
        };
        let time = self.session.start.elapsed().as_millis() as u32;
        let start = Instant::now();
        let was_on = self.video.is_on;
        let can_show = self.session.has_video.load(Ordering::Relaxed);
        let mut step = self.video.next(pixels, size, can_show);
        let mut message = None;
        if step == Step::Video {
            if !self.has_begun {
                self.video.start_again();
            }
            match self.video.encode(budget, every) {
                Ok((data, is_whole)) => {
                    self.has_begun = true;
                    self.video
                        .took(start.elapsed().as_secs_f64() * 1000.0, start);
                    message = Some(self.video_message(&data, is_whole, pixel_aspect));
                }
                Err(error) => {
                    self.video.fail(&error);
                    step = self.video.next(pixels, size, can_show);
                }
            }
        }
        if was_on && matches!(step, Step::Exact | Step::Settle) || step == Step::Settle {
            // The client forgets its exact picture when it gets video
            self.encoder.start_again();
        }
        match step {
            Step::Exact => {
                message = self.exact(pixels, size, pixel_aspect, budget, false);
                let bytes = message.as_ref().map_or(0, |(_, message)| message.len());
                if bytes > 0 {
                    self.video
                        .sent_exactly(bytes, self.encoder.quality() > 0, every);
                }
            }
            Step::Settle => {
                message = self.exact(pixels, size, pixel_aspect, budget * SETTLE, true);
                if message.is_some() {
                    self.video.settled();
                }
            }
            Step::Video | Step::Nothing => {}
        }
        let pack = start.elapsed().as_secs_f64() * 1000.0;
        {
            let (count, sum, most) = &mut *lock(&self.session.counts.packed);
            *count += 1;
            *sum += pack;
            *most = most.max(pack);
        }
        self.work[0] += 1.0;
        self.work[1] += pack;
        let Some((number, mut message)) = message else {
            return add(&self.session.counts.same);
        };
        message.extend(time.to_le_bytes());
        add(&self.session.counts.sent);
        if self.video.is_on {
            add(&self.session.counts.video);
        } else if self.encoder.is_rough() {
            add(&self.session.counts.rough);
        }
        {
            let (mut pace, now) = (lock(&self.session.pace), Instant::now());
            pace.made(now);
            pace.sent(number, message.len(), now);
        }
        let start = Instant::now();
        if !self.session.socket.write(&message, false) {
            self.session.close();
        }
        self.work[2] += start.elapsed().as_secs_f64() * 1000.0;
    }

    /// The message with the tiles of a picture. With `only`, nothing if it does not fit exactly.
    fn exact(
        &mut self,
        pixels: &[u32],
        size: (usize, usize),
        pixel_aspect: f64,
        budget: usize,
        only: bool,
    ) -> Option<(u32, Vec<u8>)> {
        let (pixels, size, pixel_aspect) = match self.rows.halve(pixels, size) {
            Some((half, (width, height))) => {
                let larger = size.0 as f64 / width as f64 * height as f64 / size.1 as f64;
                (half, (width, height), pixel_aspect * larger)
            }
            None => (pixels, size, pixel_aspect),
        };
        if only {
            self.encoder
                .encode_exactly(pixels, size, pixel_aspect, budget)
        } else {
            self.encoder.encode(pixels, size, pixel_aspect, budget)
        }
    }

    fn video_message(&mut self, data: &[u8], is_whole: bool, pixel_aspect: f64) -> (u32, Vec<u8>) {
        let number = self.encoder.next_number();
        let (width, height) = self.video.size();
        let mut message = Vec::with_capacity(data.len() + 32);
        message.extend([VIDEO, is_whole.into()]);
        message.extend((width as u16).to_le_bytes());
        message.extend((height as u16).to_le_bytes());
        message.extend((pixel_aspect as f32).to_le_bytes());
        message.extend(number.to_le_bytes());
        message.extend((data.len() as u32).to_le_bytes());
        message.extend(data);
        (number, message)
    }
}

/// Sends the sound to a client
pub struct Speaker(Arc<Session>);

impl Speaker {
    /// Play stereo samples with the rate from [`crate::Options`]. It never waits.
    pub fn play(&self, samples: &[i16]) {
        let counts = &self.0.counts;
        counts
            .samples
            .fetch_add(samples.len() as u64 / 2, Ordering::Relaxed);
        if let Some(sound) = &*lock(&self.0.sound) {
            {
                let now = Instant::now();
                let (last, longest, longest_ever) = &mut *lock(&self.0.counts.sound_pause);
                let pause = last.map_or(0, |last| now.duration_since(last).as_millis() as u32);
                *last = Some(now);
                *longest = pause.max(*longest);
                *longest_ever = pause.max(*longest_ever);
            }
            let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            if sound.parts.try_send(data).is_err() {
                add(&self.0.counts.sound);
            }
        }
    }
}

/// The client is let go when this is dropped
pub struct Connection(Arc<Session>);

impl Connection {
    pub fn rumble(&self, rumble: Rumble) {
        let [slow, fast] = rumble.strength;
        self.0.socket.tell(&serde_json::json!({
            "kind": "rumble", "pad": rumble.pad, "slow": slow, "fast": fast,
        }));
    }

    /// End it, and show the player why
    pub fn end(&self, reason: &str) {
        self.0.tell_end(reason);
        // The client closes the connection, or else the time is up
        let start = Instant::now();
        while self.is_open() && start.elapsed() < Duration::from_secs(1) {
            std::thread::sleep(Duration::from_millis(10));
        }
    }

    /// Whether the client is still there
    pub fn is_open(&self) -> bool {
        self.0.is_open()
    }

    /// The address of the client
    pub fn client(&self) -> IpAddr {
        self.0.client
    }
}

impl Drop for Connection {
    fn drop(&mut self) {
        self.0.close();
    }
}

/// What a client says
#[derive(Deserialize)]
#[serde(untagged)]
enum Said {
    Shown {
        shown: u32,
        /// Milliseconds that the JPEG images took, if there were any
        unpacked: Option<f64>,
        /// And to draw the picture before this one
        #[serde(default)]
        drawn: f64,
    },
    /// Whether it can show video after all
    Video {
        video: bool,
    },
    /// Each second: how often there was no sound in time, and how many milliseconds of it wait
    Sound {
        gaps: u32,
        wait: u32,
    },
    /// An error in the page, which nobody sees on a TV
    Problem {
        problem: String,
    },
    Input(Input),
    // Anything else says that it is there
    Other(serde::de::IgnoredAny),
}

/// What a client says first
#[derive(Deserialize)]
struct Hello {
    #[serde(default)]
    token: String,
    /// It can show H.264
    #[serde(default)]
    video: bool,
}

/// Read the first message, and check that the client may come in, if `comes_in` does not say so
fn let_in(
    stream: &TcpStream,
    socket: &Socket,
    comes_in: bool,
    shared: &Shared,
) -> Option<(BufReader<TcpStream>, Hello)> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let pong = |between: Between| match between {
        Between::Answer(data) => socket.write_raw(data),
        Between::Pong(_) => Ok(()),
    };
    let hello = web_socket::read(&mut reader, pong).ok()??;
    let hello: Hello = serde_json::from_str(&hello).ok()?;
    (comes_in || shared.pairings.is_known(&hello.token)).then_some((reader, hello))
}

/// A client wants the picture of the app that runs. Returns when it is gone.
pub fn play(
    stream: &TcpStream,
    client: IpAddr,
    comes_in: bool,
    shared: &Shared,
) -> std::io::Result<()> {
    let socket = Socket::new(stream)?;
    let Some((mut reader, hello)) = let_in(stream, &socket, comes_in, shared) else {
        log::warn!("The client {client} may not play, as the server does not know it");
        socket.tell_end("The server does not know this client");
        return Ok(());
    };
    let (sender, input) = channel();
    let session = Arc::new(Session {
        client,
        socket,
        sound: Mutex::default(),
        pace: Mutex::new(Pace::new()),
        input: Mutex::new(Some(sender)),
        closed: AtomicBool::new(false),
        counts: Counts::default(),
        has_video: AtomicBool::new(hello.video),
        rate: shared.options.sound_rate,
        start: Instant::now(),
    });
    shared.set_session(Some(session.clone()));
    shared.host.connect(Stream {
        screen: Screen::new(session.clone()),
        speaker: Speaker(session.clone()),
        input,
        connection: Connection(session.clone()),
    });
    let between = |between: Between| match between {
        Between::Answer(data) => session.socket.write_raw(data),
        Between::Pong(data) => {
            if let Ok(time) = data.try_into() {
                let sent = Duration::from_micros(u64::from_le_bytes(time));
                let trip = session.start.elapsed().saturating_sub(sent);
                lock(&session.pace).answered(trip);
            }
            Ok(())
        }
    };
    let why = loop {
        let text = match web_socket::read(&mut reader, between) {
            Ok(Some(text)) => text,
            Ok(None) => break "it said good-bye".to_string(),
            Err(error) => break error.to_string(),
        };
        match serde_json::from_str(&text) {
            Ok(Said::Shown {
                shown,
                unpacked,
                drawn,
            }) => {
                lock(&session.pace).shown(shown, [unpacked.unwrap_or(0.0), drawn], Instant::now());
                if let Some(time) = unpacked {
                    let (count, sum, most) = &mut *lock(&session.counts.unpacked);
                    *count += 1;
                    *sum += time;
                    *most = most.max(time);
                }
            }
            Ok(Said::Video { video }) => session.has_video.store(video, Ordering::Relaxed),
            Ok(Said::Sound { gaps, wait }) => {
                session.counts.gaps.store(gaps, Ordering::Relaxed);
                session.counts.most_wait.fetch_max(wait, Ordering::Relaxed);
            }
            Ok(Said::Problem { problem }) => {
                let problem: String = problem.chars().take(LONGEST_PROBLEM).collect();
                log::warn!("The page of {client}: {problem:?}");
            }
            Ok(Said::Input(input)) => {
                let Some(sender) = &*lock(&session.input) else {
                    break "the server let it go".to_string();
                };
                let _ = sender.send(input);
            }
            Ok(Said::Other(_)) => {}
            Err(error) => break error.to_string(),
        }
    };
    log::info!("The client {client} is gone: {why}");
    log::info!("{}", session.summary());
    session.close();
    Ok(())
}

/// The client that plays wants the sound too. Returns when it is gone.
pub fn listen(
    stream: &TcpStream,
    client: IpAddr,
    comes_in: bool,
    shared: &Shared,
) -> std::io::Result<()> {
    let socket = Socket::new(stream)?;
    let Some((mut reader, _)) = let_in(stream, &socket, comes_in, shared) else {
        return Ok(());
    };
    let Some(session) = shared.session().filter(|session| session.client == client) else {
        return Ok(());
    };
    let hello = serde_json::json!({ "rate": shared.options.sound_rate }).to_string();
    socket.write(hello.as_bytes(), true);
    let (parts, to_send) = sync_channel::<Vec<u8>>(MOST_SOUND);
    let socket = Arc::new(socket);
    *lock(&session.sound) = Some(Sound {
        parts,
        socket: socket.clone(),
    });
    // The session may have ended in the meantime
    if !session.is_open() {
        session.close();
    }
    crate::spawn("sound", move || {
        for part in to_send {
            if !socket.write(&part, false) {
                break;
            }
        }
        socket.close();
    })?;
    // It has nothing to say, and ends with the session
    loop {
        match web_socket::read(&mut reader, |_| Ok(())) {
            Ok(Some(_)) => {}
            Err(error) if is_timeout(&error) && session.is_open() => {}
            _ => return Ok(()),
        }
    }
}

fn is_timeout(error: &std::io::Error) -> bool {
    use std::io::ErrorKind::{TimedOut, WouldBlock};
    matches!(error.kind(), TimedOut | WouldBlock)
}

//! One client that plays, from when it comes until it leaves

use crate::input::Input;
use crate::pace::Pace;
use crate::picture::Encoder;
use crate::{lock, web_socket, Shared};
use serde::Deserialize;
use std::io::BufReader;
use std::net::{IpAddr, Shutdown, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, sync_channel, Receiver, Sender, SyncSender};
use std::sync::{Arc, Mutex};
use std::time::{Duration, Instant};

/// A client says something at least every second. One that is silent for so long is gone.
const SILENCE: Duration = Duration::from_secs(6);
/// A picture that takes longer does not arrive any more
const STUCK: Duration = Duration::from_secs(10);
/// In characters
const LONGEST_PROBLEM: usize = 300;
/// Parts of sound that wait for the network, each as long as a picture. More are left out.
const MOST_SOUND: usize = 30;

/// Shake a gamepad, from 0 to 65535 for the slow and the fast motor
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rumble {
    pub pad: u16,
    pub strength: [u16; 2],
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

    fn write(&self, data: &[u8], is_text: bool) -> bool {
        web_socket::write(&mut *lock(&self.stream), data, is_text).is_ok()
    }

    fn tell_end(&self, reason: &str) {
        let message = serde_json::json!({ "kind": "end", "reason": reason });
        self.write(message.to_string().as_bytes(), true);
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
}

impl Screen {
    /// Whether the client has shown enough of what it got. A picture that comes too early is
    /// better left out than sent, as it would only wait.
    pub fn is_ready(&self) -> bool {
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

    /// Whether the last picture is worth showing again, since the client does not have it
    /// exactly yet
    pub fn wants_more(&self) -> bool {
        self.encoder.is_rough()
    }

    /// Show a picture with 0xRRGGBB pixels. `pixel_aspect` is the width of a pixel divided by
    /// its height.
    pub fn show(&mut self, pixels: &[u32], size: (usize, usize), pixel_aspect: f64) {
        let budget = lock(&self.session.pace).budget();
        let message = self.encoder.encode(pixels, size, pixel_aspect, budget);
        if let Some((number, message)) = message {
            lock(&self.session.pace).sent(number, message.len(), Instant::now());
            if !self.session.socket.write(&message, false) {
                self.session.close();
            }
        }
    }
}

/// Sends the sound to a client
pub struct Speaker(Arc<Session>);

impl Speaker {
    /// Play stereo samples with the rate from [`crate::Options`]. It never waits.
    pub fn play(&self, samples: &[i16]) {
        if let Some(sound) = &*lock(&self.0.sound) {
            let data = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
            let _ = sound.parts.try_send(data);
        }
    }
}

/// The client is let go when this is dropped
pub struct Connection(Arc<Session>);

impl Connection {
    pub fn rumble(&self, rumble: Rumble) {
        let [slow, fast] = rumble.strength;
        self.tell(&serde_json::json!({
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

    fn tell(&self, message: &serde_json::Value) {
        self.0.socket.write(message.to_string().as_bytes(), true);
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
}

/// Read the first message, and check that the client may come in, if `comes_in` does not say so
fn let_in(
    stream: &TcpStream,
    socket: &Socket,
    comes_in: bool,
    shared: &Shared,
) -> Option<BufReader<TcpStream>> {
    let mut reader = BufReader::new(stream.try_clone().ok()?);
    let pong = |data: &[u8]| std::io::Write::write_all(&mut *lock(&socket.stream), data);
    let hello = web_socket::read(&mut reader, pong).ok()??;
    let hello: Hello = serde_json::from_str(&hello).ok()?;
    (comes_in || shared.pairings.is_known(&hello.token)).then_some(reader)
}

/// A client wants the picture of the app that runs. Returns when it is gone.
pub fn play(
    stream: &TcpStream,
    client: IpAddr,
    comes_in: bool,
    shared: &Shared,
) -> std::io::Result<()> {
    let socket = Socket::new(stream)?;
    let Some(mut reader) = let_in(stream, &socket, comes_in, shared) else {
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
    });
    shared.set_session(Some(session.clone()));
    shared.host.connect(Stream {
        screen: Screen {
            session: session.clone(),
            encoder: Encoder::new(),
        },
        speaker: Speaker(session.clone()),
        input,
        connection: Connection(session.clone()),
    });
    let pong = |data: &[u8]| std::io::Write::write_all(&mut *lock(&session.socket.stream), data);
    let why = loop {
        let text = match web_socket::read(&mut reader, pong) {
            Ok(Some(text)) => text,
            Ok(None) => break "it said good-bye".to_string(),
            Err(error) => break error.to_string(),
        };
        match serde_json::from_str(&text) {
            Ok(Said::Shown { shown }) => lock(&session.pace).shown(shown, Instant::now()),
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
    let Some(mut reader) = let_in(stream, &socket, comes_in, shared) else {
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

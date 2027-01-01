//! One client that is let in, from its launch until it leaves

use crate::audio::Audio;
use crate::crypto::{self, Key};
use crate::input::Input;
use crate::video::Video;
use crate::{lock, spawn, Shared};
use std::io;
use std::net::{IpAddr, SocketAddr, UdpSocket};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::mpsc::{channel, Receiver, Sender};
use std::sync::{Arc, Mutex};

/// What the client wants to get
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Config {
    pub width: u32,
    pub height: u32,
    pub fps: u32,
    /// For picture and sound together
    pub kilobits: u32,
    pub colors: Colors,
}

/// How the client turns the picture into red, green and blue
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Colors {
    /// As for HD television (BT.709), and otherwise for the older kind (BT.601)
    pub hd: bool,
    /// Brightness goes from 0 to 255, and otherwise from 16 to 235
    pub full: bool,
}

/// What comes from the client
#[derive(Debug, Clone, PartialEq)]
pub enum Event {
    Input(Input),
    /// It cannot show the picture until it gets one that does not build on others
    NeedsKeyFrame,
}

/// Shake a gamepad, from 0 to 65535 for the slow and the fast motor
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Rumble {
    pub pad: u16,
    pub strength: [u16; 2],
}

/// A client that is ready. The parts can go to different threads.
pub struct Stream {
    pub config: Config,
    pub video: Video,
    pub audio: Audio,
    /// Has no more when the client is gone
    pub events: Receiver<Event>,
    pub connection: Connection,
}

/// The client is let go when this is dropped
pub struct Connection(Arc<Session>);

impl Connection {
    pub fn rumble(&self, rumble: Rumble) {
        let _ = self.0.outgoing.send(Outgoing::Rumble(rumble));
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

/// What the control stream sends
pub enum Outgoing {
    Rumble(Rumble),
}

/// What the client and the server agreed on in [`crate::rtsp`]
#[derive(Debug, Clone, Copy)]
pub struct Agreed {
    pub config: Config,
    /// The size of a video packet, without the headers of RTP
    pub packet_size: usize,
    pub least_parity: usize,
    pub encrypt_audio: bool,
    /// Milliseconds of sound in a packet
    pub audio_packet: u32,
}

/// Where a stream goes: the client shows it with a packet from there
pub struct Route {
    /// What the client sends, so that nobody else can take the stream
    pub password: String,
    pub address: Mutex<Option<SocketAddr>>,
}

impl Route {
    fn new() -> Self {
        Self {
            password: crypto::hex(&crypto::random::<8>()),
            address: Mutex::default(),
        }
    }

    pub fn address(&self) -> Option<SocketAddr> {
        *lock(&self.address)
    }
}

pub struct Session {
    pub client: IpAddr,
    pub key: Key,
    pub key_id: u32,
    pub video: Route,
    pub audio: Route,
    /// What the client sends when it connects the control stream
    pub password: u32,
    pub agreed: Mutex<Option<Agreed>>,
    /// For the control stream, until the client leaves
    pub events: Mutex<Option<Sender<Event>>>,
    pub outgoing: Sender<Outgoing>,
    pub to_send: Mutex<Receiver<Outgoing>>,
    closed: AtomicBool,
}

impl Session {
    pub fn new(client: IpAddr, key: Option<Vec<u8>>, key_id: Option<&str>) -> Option<Self> {
        let (outgoing, to_send) = channel();
        Some(Self {
            client,
            key: key?.try_into().ok()?,
            // Clients write it with a sign
            key_id: key_id?.parse::<i64>().ok()? as u32,
            video: Route::new(),
            audio: Route::new(),
            // Clients read it as a positive i32, and 0 means none
            password: u32::from_le_bytes(crypto::random()) >> 1 | 1,
            agreed: Mutex::default(),
            events: Mutex::default(),
            outgoing,
            to_send: Mutex::new(to_send),
            closed: AtomicBool::new(false),
        })
    }

    pub fn is_open(&self) -> bool {
        !self.closed.load(Ordering::Relaxed)
    }

    pub fn close(&self) {
        self.closed.store(true, Ordering::Relaxed);
        *lock(&self.events) = None;
    }

    /// The client is ready: tell the host. `None` if it is not agreed what to send.
    pub fn start(self: &Arc<Self>, shared: &Shared) -> Option<Stream> {
        let agreed = (*lock(&self.agreed))?;
        let (sender, events) = channel();
        *lock(&self.events) = Some(sender);
        Some(Stream {
            config: agreed.config,
            video: Video::new(self.clone(), shared.video.try_clone().ok()?, agreed),
            audio: Audio::new(self.clone(), shared.audio.try_clone().ok()?, agreed),
            events,
            connection: Connection(self.clone()),
        })
    }

    pub fn tell(&self, event: Event) {
        if let Some(events) = &*lock(&self.events) {
            let _ = events.send(event);
        }
    }
}

/// The client sends packets to the ports of picture and sound, also through a router. They
/// say where its streams go.
pub fn listen_for_pings(shared: &Arc<Shared>) -> io::Result<()> {
    type Of = fn(&Session) -> &Route;
    let listen = |socket: &UdpSocket, route: Of| -> io::Result<()> {
        let (socket, shared) = (socket.try_clone()?, shared.clone());
        spawn("pings", move || loop {
            let mut packet = [0; 64];
            let Ok((length, from)) = socket.recv_from(&mut packet) else {
                // Windows reports here that an earlier packet did not arrive
                std::thread::sleep(std::time::Duration::from_millis(1));
                continue;
            };
            let Some(session) = shared.session() else {
                continue;
            };
            let route = route(&session);
            if packet[..length].starts_with(route.password.as_bytes()) {
                *lock(&route.address) = Some(from);
            }
        });
        Ok(())
    };
    listen(&shared.video, |session| &session.video)?;
    listen(&shared.audio, |session| &session.audio)
}

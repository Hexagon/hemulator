//! Streams picture and sound to clients on the network, and takes their input.
//!
//! It speaks the protocol of Moonlight, so that its clients work as well as our own. This
//! crate knows nothing about emulators: a [`Host`] has the apps to choose from, and gets a
//! [`Stream`] when a client is ready. The picture arrives here already as H.264.
//!
//! A client goes through these steps, each in its module:
//! 1. [`http`]: it pairs once with a PIN ([`pairing`]), then reads the apps and starts one
//! 2. [`rtsp`]: it agrees with the server about picture and sound
//! 3. [`control`]: input comes in and rumble goes out, encrypted, over ENet
//! 4. [`video`] and [`audio`]: RTP over UDP, with extra packets that replace lost ones
//!
//! Sources: the protocol documentation of Wolf (games-on-whales.github.io, MIT), and
//! Moonshine (github.com/hgaiser/moonshine, BSD-2-Clause) for the facts that it leaves out.
//! No code comes from them. Never use the source code of Moonlight or Sunshine: it is GPL.

mod audio;
mod control;
mod crypto;
mod der;
mod http;
mod identity;
mod input;
mod pairing;
mod rtsp;
mod session;
mod video;
mod xml;

pub use audio::{Audio, RATE as SOUND_RATE};
pub use input::{buttons, Input, Pad};
pub use session::{Colors, Config, Connection, Event, Rumble, Stream};
pub use video::Video;

use identity::Identity;
use pairing::Pairings;
use session::Session;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener, UdpSocket};
use std::path::PathBuf;
use std::sync::{Arc, Mutex};

/// Something that a client can start
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    /// Not 0, and the same each time: clients remember it
    pub id: u32,
    pub title: String,
}

/// What the server shows to its clients. It is called from several threads.
pub trait Host: Send + Sync + 'static {
    fn apps(&self) -> Vec<App>;

    /// The app that runs now. It goes on without a client until [`Host::quit`].
    fn running(&self) -> Option<u32>;

    /// Start an app, and end the one that runs. The error is shown to the player.
    fn launch(&self, app: u32) -> Result<(), String>;

    /// A client is ready for the picture of the app that runs. An earlier stream has ended.
    fn connect(&self, stream: Stream);

    fn quit(&self);

    /// A picture of the app as PNG, for the list
    fn cover(&self, _app: u32) -> Option<Vec<u8>> {
        None
    }
}

/// The ports as clients expect them. All but `http` are told to the client, but some
/// clients assume the others from it.
#[derive(Debug, Clone, Copy)]
pub struct Ports {
    pub http: u16,
    pub https: u16,
    pub rtsp: u16,
    pub video: u16,
    pub control: u16,
    pub audio: u16,
}

impl Default for Ports {
    fn default() -> Self {
        Self {
            http: 47989,
            https: 47984,
            rtsp: 48010,
            video: 47998,
            control: 47999,
            audio: 48000,
        }
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    /// The name of the server in the list of a client
    pub name: String,
    pub address: IpAddr,
    pub ports: Ports,
    /// Where the key of the server and the list of paired clients are kept
    pub folder: PathBuf,
}

impl Options {
    pub fn new(name: impl Into<String>, folder: impl Into<PathBuf>) -> Self {
        Self {
            name: name.into(),
            address: Ipv4Addr::UNSPECIFIED.into(),
            ports: Ports::default(),
            folder: folder.into(),
        }
    }
}

/// What the threads of the server share
struct Shared {
    name: String,
    ports: Ports,
    host: Box<dyn Host>,
    identity: Identity,
    pairings: Pairings,
    /// The client that was last let in
    session: Mutex<Option<Arc<Session>>>,
    video: UdpSocket,
    audio: UdpSocket,
}

impl Shared {
    fn session(&self) -> Option<Arc<Session>> {
        lock(&self.session).clone()
    }

    /// Let a client in. The one before it is cut off.
    fn set_session(&self, session: Option<Arc<Session>>) {
        let old = std::mem::replace(&mut *lock(&self.session), session);
        if let Some(old) = old {
            old.close();
        }
    }
}

/// A server that runs until the program ends
pub struct Server {
    shared: Arc<Shared>,
}

impl Server {
    pub fn start(options: Options, host: impl Host) -> io::Result<Self> {
        let Options {
            name,
            address,
            ports,
            folder,
        } = options;
        let at = |port| SocketAddr::new(address, port);
        let http = TcpListener::bind(at(ports.http))?;
        let https = TcpListener::bind(at(ports.https))?;
        let rtsp = TcpListener::bind(at(ports.rtsp))?;
        let control = UdpSocket::bind(at(ports.control))?;
        let shared = Arc::new(Shared {
            name,
            ports,
            host: Box::new(host),
            identity: Identity::open(&folder)?,
            pairings: Pairings::open(&folder)?,
            session: Mutex::default(),
            video: UdpSocket::bind(at(ports.video))?,
            audio: UdpSocket::bind(at(ports.audio))?,
        });
        http::listen(&shared, http, https)?;
        rtsp::listen(&shared, rtsp);
        control::listen(&shared, control)?;
        session::listen_for_pings(&shared)?;
        Ok(Self { shared })
    }

    /// The address of a client that waits for somebody to enter its PIN here
    pub fn waits_for_pin(&self) -> Option<IpAddr> {
        self.shared.pairings.waiting()
    }

    /// The PIN that the waiting client shows. False if no client waits. Whether it is the
    /// right one turns out later, on the client.
    pub fn enter_pin(&self, pin: &str) -> bool {
        self.shared.pairings.enter_pin(pin)
    }

    /// Cut the client off and end the app, before the program ends
    pub fn stop(&self) {
        self.shared.set_session(None);
        self.shared.host.quit();
    }
}

/// A panic in one thread does not make the data of the others unusable
fn lock<T>(mutex: &Mutex<T>) -> std::sync::MutexGuard<'_, T> {
    mutex
        .lock()
        .unwrap_or_else(|poisoned| poisoned.into_inner())
}

/// Run `work` in a thread with a name, which a crash report shows
fn spawn(name: &str, work: impl FnOnce() + Send + 'static) {
    let thread = std::thread::Builder::new().name(name.to_string());
    if let Err(error) = thread.spawn(work) {
        log::error!("No thread for {name}: {error}");
    }
}

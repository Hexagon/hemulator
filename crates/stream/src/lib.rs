//! Shows pictures and plays sound in a browser on the network, and takes its input.
//!
//! This crate knows nothing about emulators: a [`Host`] has the apps to choose from, and gets
//! a [`Stream`] when a client is ready. The client is a web page (`web/`) that the server
//! itself has, so that any device with a browser can play.
//!
//! - [`http`]: the page, the list of apps and starting one
//! - [`identity`]: how a client knows the server again at another address
//! - [`neighbor`]: who comes straight in, from the local network
//! - [`pairing`]: all others need the code of the server, once
//! - [`session`]: a client that plays. It has one connection for the picture and the input, and
//!   one for the sound
//! - [`picture`]: packs the picture, and [`pace`] says how small it has to be
//! - [`video`]: when the picture goes as video instead, if the host can encode that

mod http;
mod identity;
mod input;
mod neighbor;
mod pace;
mod pairing;
mod picture;
mod rows;
mod session;
mod touch;
mod video;
mod web_socket;

pub use input::{buttons, Input, Pad};
pub use picture::Encoder;
pub use session::{Connection, Rumble, Screen, Speaker, Stream};
pub use touch::{Button, Controls, Group, Kind, Place};
pub use video::{OpenVideo, VideoEncoder, VideoFormat, Way};

use pairing::Pairings;
use serde::Serialize;
use session::Session;
use std::io;
use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};
use std::path::PathBuf;
use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};

/// Where the page is, if nothing else is chosen
pub const PORT: u16 = 8640;
/// A browser has a few at once
const MOST_CONNECTIONS: usize = 64;

/// Something that a client can start
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct App {
    pub id: u32,
    pub title: String,
    /// Another text whenever the picture of the app is another one. `None` if it has none.
    pub cover: Option<String>,
    /// Clients show a long list by groups, with this as the heading. `None` if it has none.
    pub group: Option<String>,
}

/// Something in the menu of the app that runs
#[derive(Debug, Clone, PartialEq, Eq, Serialize)]
pub struct Choice {
    /// For [`Host::choose`]. Not used if there are `choices`.
    pub id: String,
    pub title: String,
    /// Small text below it
    pub note: String,
    /// A menu of its own
    pub choices: Vec<Choice>,
}

/// What the server shows to its clients. It is called from several threads.
pub trait Host: Send + Sync + 'static {
    fn apps(&self) -> Vec<App>;

    /// The app that runs now. It goes on without a client until [`Host::quit`].
    fn running(&self) -> Option<u32>;

    /// The picture of an app in the list, as a file: PNG, JPEG or WebP
    fn cover(&self, _app: u32) -> Option<Vec<u8>> {
        None
    }

    /// Start an app, and end the one that runs. The error is shown to the player.
    fn launch(&self, app: u32) -> Result<(), String>;

    /// A client is ready for the picture of the app that runs. An earlier stream has ended.
    fn connect(&self, stream: Stream);

    fn quit(&self);

    /// What a client with a touch screen shows over the picture
    fn controls(&self) -> Controls {
        Controls::default()
    }

    /// What the player can do with the app that runs, besides leaving it
    fn menu(&self) -> Vec<Choice> {
        Vec::new()
    }

    /// The player chose something in the menu. Both texts are shown to the player.
    fn choose(&self, _id: &str) -> Result<String, String> {
        Err("It is not there any more".to_string())
    }
}

#[derive(Debug, Clone)]
pub struct Options {
    /// What the clients call the server
    pub name: String,
    pub address: IpAddr,
    /// 0 takes a free one
    pub port: u16,
    /// Where the list of clients is kept
    pub folder: PathBuf,
    /// The address of a page from elsewhere that clients may use instead of that of the
    /// server, such as `https://example.com`
    pub app: Option<String>,
    /// Every new client needs the code, also in the local network
    pub code: bool,
    /// Stereo frames per second of what [`Speaker::play`] gets
    pub sound_rate: u32,
}

impl Options {
    pub fn new(name: impl Into<String>, folder: impl Into<PathBuf>, sound_rate: u32) -> Self {
        Self {
            name: name.into(),
            address: Ipv4Addr::UNSPECIFIED.into(),
            port: PORT,
            folder: folder.into(),
            app: None,
            code: false,
            sound_rate,
        }
    }
}

/// What the threads of the server share
struct Shared {
    options: Options,
    host: Box<dyn Host>,
    /// `None` if it could not be kept: one that changes would be of no use
    id: Option<String>,
    pairings: Pairings,
    /// The client that was last let in
    session: Mutex<Option<Arc<Session>>>,
    connections: AtomicUsize,
}

impl Shared {
    fn session(&self) -> Option<Arc<Session>> {
        lock(&self.session).clone()
    }

    /// Let a client in. The one before it is cut off.
    fn set_session(&self, session: Option<Arc<Session>>) {
        let old = std::mem::replace(&mut *lock(&self.session), session);
        if let Some(old) = old.filter(|old| old.is_open()) {
            old.tell_end("Another device plays now");
            old.close();
        }
    }
}

fn lock<T>(mutex: &Mutex<T>) -> MutexGuard<'_, T> {
    mutex.lock().unwrap_or_else(PoisonError::into_inner)
}

/// A server that runs until the program ends
pub struct Server {
    shared: Arc<Shared>,
    address: SocketAddr,
}

impl Server {
    pub fn start(options: Options, host: impl Host) -> io::Result<Self> {
        std::fs::create_dir_all(&options.folder)?;
        let listener = TcpListener::bind((options.address, options.port))?;
        let address = listener.local_addr()?;
        let id = identity::open(&options.folder)
            .inspect_err(|error| log::warn!("Clients cannot find a new address: {error}"))
            .ok();
        let shared = Arc::new(Shared {
            id,
            pairings: Pairings::open(&options.folder)?,
            options,
            host: Box::new(host),
            session: Mutex::default(),
            connections: AtomicUsize::new(0),
        });
        let server = Self {
            shared: shared.clone(),
            address,
        };
        spawn("server", move || {
            for stream in listener.incoming() {
                let Ok(stream) = stream else {
                    // Too many files are open, most likely
                    std::thread::sleep(std::time::Duration::from_millis(50));
                    continue;
                };
                if shared.connections.fetch_add(1, Ordering::Relaxed) >= MOST_CONNECTIONS {
                    shared.connections.fetch_sub(1, Ordering::Relaxed);
                    continue;
                }
                let of_thread = shared.clone();
                let result = spawn("client", move || {
                    if let Err(error) = http::serve(stream, &of_thread) {
                        log::debug!("A client: {error}");
                    }
                    of_thread.connections.fetch_sub(1, Ordering::Relaxed);
                });
                if let Err(error) = result {
                    shared.connections.fetch_sub(1, Ordering::Relaxed);
                    log::error!("No thread for a client: {error}");
                }
            }
        })?;
        Ok(server)
    }

    /// Where it listens
    pub fn address(&self) -> SocketAddr {
        self.address
    }

    /// What a new client has to type, if it does not come straight in. It is another one each time that it was used.
    pub fn code(&self) -> String {
        self.shared.pairings.code()
    }

    /// Cut the client off and end the app that runs
    pub fn stop(&self) {
        self.shared.set_session(None);
        self.shared.host.quit();
    }
}

fn spawn(name: &str, work: impl FnOnce() + Send + 'static) -> io::Result<()> {
    let thread = std::thread::Builder::new().name(name.into());
    thread.spawn(work).map(drop)
}

//! Input from the client and rumble to it, encrypted, over ENet

use crate::crypto::{Gcm, TAG};
use crate::input::Input;
use crate::session::{Event, Outgoing, Rumble, Session};
use crate::{lock, spawn, Shared};
use rusty_enet as enet;
use std::io;
use std::net::{SocketAddr, UdpSocket};
use std::sync::Arc;
use std::time::Duration;

/// How long to sleep for a packet. What goes out waits as long.
const WAIT: Duration = Duration::from_millis(2);
/// A client that is quiet for so long is gone, in milliseconds
const GONE: u32 = 10_000;

const ENCRYPTED: u16 = 0x0001;
const TERMINATION: u16 = 0x0109;
const RUMBLE: u16 = 0x010b;
const INPUT: u16 = 0x0206;
const LOST_FRAMES: u16 = 0x0301;
const NEEDS_KEY_FRAME: u16 = 0x0302;
const START: u16 = 0x0307;
/// The code of an end that is not an error
const ENDED: u32 = 0x8003_0023;

pub fn listen(shared: &Arc<Shared>, socket: UdpSocket) -> io::Result<()> {
    socket.set_read_timeout(Some(WAIT))?;
    let shared = shared.clone();
    spawn("control", move || {
        let settings = enet::HostSettings {
            peer_limit: 4,
            ..Default::default()
        };
        let socket = Socket {
            socket,
            may_wait: true,
        };
        match enet::Host::new(socket, settings) {
            Ok(host) => Control {
                shared,
                host,
                connected: None,
            }
            .run(),
            Err(error) => log::error!("No control stream: {error:?}"),
        }
    });
    Ok(())
}

/// A socket that sleeps until something comes, so that input does not wait for a timer
struct Socket {
    socket: UdpSocket,
    /// Once for each round of the host
    may_wait: bool,
}

impl enet::Socket for Socket {
    type Address = SocketAddr;
    type Error = io::Error;

    fn init(&mut self, _: enet::SocketOptions) -> io::Result<()> {
        Ok(())
    }

    fn send(&mut self, address: SocketAddr, buffer: &[u8]) -> io::Result<usize> {
        // A client that is gone must not stop the others
        Ok(self.socket.send_to(buffer, address).unwrap_or(0))
    }

    fn receive(
        &mut self,
        buffer: &mut [u8; enet::MTU_MAX],
    ) -> io::Result<Option<(SocketAddr, enet::PacketReceived)>> {
        let wait = std::mem::take(&mut self.may_wait);
        self.socket.set_nonblocking(!wait)?;
        // Windows also reports here that an earlier packet did not arrive
        Ok(self
            .socket
            .recv_from(buffer)
            .ok()
            .map(|(length, from)| (from, enet::PacketReceived::Complete(length))))
    }
}

/// The client that is connected, which may not be the one that was let in last
struct Connected {
    peer: enet::PeerID,
    session: Arc<Session>,
    cipher: Gcm,
    started: bool,
    /// The number of the next message to it
    sequence: u32,
}

struct Control {
    shared: Arc<Shared>,
    host: enet::Host<Socket>,
    connected: Option<Connected>,
}

impl Control {
    fn run(mut self) {
        loop {
            self.host.socket_mut().may_wait = true;
            loop {
                let event = match self.host.service() {
                    Ok(Some(event)) => event.no_ref(),
                    Ok(None) => break,
                    Err(error) => {
                        log::debug!("Control: {error}");
                        std::thread::sleep(WAIT);
                        break;
                    }
                };
                self.handle(event);
            }
            self.send_waiting();
        }
    }

    fn handle(&mut self, event: enet::EventNoRef) {
        match event {
            enet::EventNoRef::Connect { peer, data } => {
                let session = self
                    .shared
                    .session()
                    .filter(|session| session.password == data);
                let Some(session) = session else {
                    self.host.peer_mut(peer).disconnect_now(0);
                    return;
                };
                self.leave();
                self.host.peer_mut(peer).set_timeout(32, GONE, GONE);
                self.connected = Some(Connected {
                    peer,
                    cipher: Gcm::new(&session.key),
                    session,
                    started: false,
                    sequence: 0,
                });
            }
            enet::EventNoRef::Disconnect { peer, .. } => {
                if let Some(gone) = self.connected.take_if(|connected| connected.peer == peer) {
                    log::info!("{} left", gone.session.client);
                    gone.session.close();
                }
            }
            enet::EventNoRef::Receive { peer, packet, .. } => {
                let connected = self.connected.as_mut().filter(|c| c.peer == peer);
                if let Some(connected) = connected {
                    connected.receive(&self.shared, packet.data());
                }
            }
        }
    }

    /// Send what waits, and end a connection that the server closed
    fn send_waiting(&mut self) {
        let Some(connected) = &mut self.connected else {
            return;
        };
        let peer = self.host.peer_mut(connected.peer);
        let waiting: Vec<_> = lock(&connected.session.to_send).try_iter().collect();
        for Outgoing::Rumble(rumble) in waiting {
            connected.send(peer, RUMBLE, &rumble_body(rumble));
        }
        if !connected.session.is_open() {
            self.leave();
        }
        self.host.flush();
    }

    /// Tell the client that the stream ended
    fn leave(&mut self) {
        if let Some(mut connected) = self.connected.take() {
            connected.session.close();
            let peer = self.host.peer_mut(connected.peer);
            connected.send(peer, TERMINATION, &ENDED.to_be_bytes());
            peer.disconnect_later(0);
        }
    }
}

impl Connected {
    fn send(&mut self, peer: &mut enet::Peer<Socket>, kind: u16, body: &[u8]) {
        let message = seal(&self.cipher, self.sequence, kind, body);
        self.sequence += 1;
        if let Err(error) = peer.send(0, &enet::Packet::reliable(message)) {
            log::debug!("Control: {error:?}");
        }
    }

    fn receive(&mut self, shared: &Shared, packet: &[u8]) {
        let Some((kind, body)) = open(&self.cipher, packet) else {
            log::debug!("A message that is not from the client");
            return;
        };
        match kind {
            START if !self.started => {
                self.started = true;
                match self.session.start(shared) {
                    Some(stream) => shared.host.connect(stream),
                    None => self.session.close(),
                }
            }
            INPUT => {
                // The length again, as big-endian
                let input = body.get(4..).and_then(Input::parse);
                if let Some(input) = input {
                    self.session.tell(Event::Input(input));
                }
            }
            LOST_FRAMES | NEEDS_KEY_FRAME => self.session.tell(Event::NeedsKeyFrame),
            // Pings and statistics
            _ => {}
        }
    }
}

/// Both sides count their own messages, so their names keep the nonces apart
fn nonce(sequence: u32, sender: u8) -> [u8; 12] {
    let mut nonce = [0; 12];
    nonce[..4].copy_from_slice(&sequence.to_le_bytes());
    nonce[10] = sender;
    nonce[11] = b'C';
    nonce
}

fn seal(cipher: &Gcm, sequence: u32, kind: u16, body: &[u8]) -> Vec<u8> {
    let length = body.len() as u16;
    let message = [&kind.to_le_bytes()[..], &length.to_le_bytes(), body].concat();
    let sealed = cipher.seal(nonce(sequence, b'H'), &message);
    let length = 4 + sealed.len() as u16;
    [
        &ENCRYPTED.to_le_bytes()[..],
        &length.to_le_bytes(),
        &sequence.to_le_bytes(),
        &sealed,
    ]
    .concat()
}

/// The kind and the body of a message from the client
fn open(cipher: &Gcm, packet: &[u8]) -> Option<(u16, Vec<u8>)> {
    let (header, sealed) = packet.split_first_chunk::<8>()?;
    let number = |at: usize| u16::from_le_bytes([header[at], header[at + 1]]);
    if number(0) != ENCRYPTED || usize::from(number(2)) != 4 + sealed.len() || sealed.len() < TAG {
        return None;
    }
    let sequence = u32::from_le_bytes([header[4], header[5], header[6], header[7]]);
    let message = cipher.open(nonce(sequence, b'C'), sealed)?;
    let (kind, rest) = message.split_first_chunk::<2>()?;
    Some((u16::from_le_bytes(*kind), rest.get(2..)?.to_vec()))
}

fn rumble_body(rumble: Rumble) -> [u8; 10] {
    let mut body = [0; 10];
    body[4..6].copy_from_slice(&rumble.pad.to_le_bytes());
    body[6..8].copy_from_slice(&rumble.strength[0].to_le_bytes());
    body[8..10].copy_from_slice(&rumble.strength[1].to_le_bytes());
    body
}

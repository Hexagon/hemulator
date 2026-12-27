//! A router with address translation (NAT) between an emulated machine and the
//! internet of this computer
//!
//! The emulated machine (the guest) has an address that nobody else knows. Its
//! TCP connections end here, and what is said in them goes on through ordinary
//! connections of this program, so it needs no rights that other programs do not
//! have. UDP goes on in the same way.
//!
//! [`Nat`] takes and gives IP packets. It knows nothing of what carries them (a
//! telephone line with PPP, an Ethernet card) or of what is said in the
//! connections. [`Rules`] decide which connections pass, and can answer one
//! themselves.
//!
//! [`Router`] is the whole of it for a network card: Ethernet frames in and out,
//! with ARP, a DHCP server, and [`Open`] rules that let everything through and
//! pass questions about names on to the name server of the host.
//!
//! # Not implemented
//! - Connections to the guest, such as those of active FTP
//! - Other protocols than TCP, UDP and ping, and IPv6
//! - Broadcasts and multicast
//! - Ping of other computers than the router on Windows
//! - Errors of ICMP, such as "time exceeded": `traceroute` shows nothing
//!
//! # References
//! - RFC 791 (IP), RFC 768 (UDP), RFC 792 (ICMP), RFC 9293 (TCP)

mod access;
pub mod dns;
mod fragments;
mod open;
#[cfg_attr(windows, path = "ping_windows.rs")]
mod ping;
mod router;

pub use access::Access;
pub use open::{Open, SharedAccess};
pub use router::Router;

use fragments::Fragments;
use ping::Pings;

use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::phy::{self, Device, DeviceCapabilities, Medium};
use smoltcp::socket::tcp;
use smoltcp::time::{Duration as TcpDuration, Instant};
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::collections::VecDeque;
use std::io::{self, ErrorKind, Read, Write};
use std::net::{Ipv4Addr, Ipv6Addr, Shutdown, SocketAddr, TcpStream, UdpSocket};
use std::sync::mpsc::{channel, Receiver, TryRecvError};
use std::time::Duration;

/// What differs between a fast and a slow way to the guest
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Params {
    /// Largest packet that is sent to the guest
    pub mtu: usize,
    /// TCP connections at once, and as many UDP flows
    pub connections: usize,
    /// Packets that wait for the guest before TCP holds back. What waits longer
    /// than the guest expects looks like a lost packet.
    pub queue: usize,
    /// Bytes of a TCP connection that wait for the guest, and for the other end
    pub buffers: (usize, usize),
    /// Put IP fragments from the guest together, and send UDP packets that are
    /// longer than `mtu` in fragments. Without it those are lost, or cut off.
    pub fragments: bool,
}

/// How often the connections are looked after
const INTERVAL_NS: u64 = 2_000_000;
/// UDP flows end after this time without a packet
const UDP_LIFETIME_NS: u64 = 120_000_000_000;
const CONNECT_TIMEOUT: Duration = Duration::from_secs(20);

#[cfg(test)]
pub(crate) const PROTOCOL_ICMP: u8 = protocol::ICMP;

mod protocol {
    pub const ICMP: u8 = 1;
    pub const TCP: u8 = 6;
    pub const UDP: u8 = 17;
}

/// The checksum of IP, over the parts one after the other
pub(crate) fn checksum(parts: &[&[u8]]) -> u16 {
    let mut sum = 0u32;
    for part in parts {
        for pair in part.chunks(2) {
            let low = pair.get(1).copied().unwrap_or(0);
            sum += u32::from(u16::from_be_bytes([pair[0], low]));
        }
    }
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    !sum as u16
}

/// An IP packet around `data`
pub(crate) fn ip_packet(kind: u8, from: Ipv4Addr, to: Ipv4Addr, data: &[u8]) -> Vec<u8> {
    let mut packet = vec![0x45, 0, 0, 0, 0, 0, 0x40, 0, 64, kind, 0, 0];
    packet[2..4].copy_from_slice(&(20 + data.len() as u16).to_be_bytes());
    packet.extend(from.octets());
    packet.extend(to.octets());
    let sum = checksum(&[&packet]);
    packet[10..12].copy_from_slice(&sum.to_be_bytes());
    packet.extend(data);
    packet
}

/// The part of the checksums of TCP and UDP that is about the addresses
fn pseudo_header(kind: u8, from: Ipv4Addr, to: Ipv4Addr, length: usize) -> [u8; 12] {
    let ([a, b, c, d], [e, f, g, h]) = (from.octets(), to.octets());
    let [high, low] = (length as u16).to_be_bytes();
    [a, b, c, d, e, f, g, h, 0, kind, high, low]
}

/// A UDP packet in an IP packet
pub fn udp_packet(from: (Ipv4Addr, u16), to: (Ipv4Addr, u16), data: &[u8]) -> Vec<u8> {
    let length = 8 + data.len();
    let [ports_from, ports_to] = [from.1, to.1].map(u16::to_be_bytes);
    let mut udp = [ports_from, ports_to, (length as u16).to_be_bytes(), [0; 2]].concat();
    udp.extend(data);
    let sum = checksum(&[&pseudo_header(protocol::UDP, from.0, to.0, length), &udp]);
    // 0 means that there is none
    udp[6..8].copy_from_slice(&if sum == 0 { 0xFFFF } else { sum }.to_be_bytes());
    ip_packet(protocol::UDP, from.0, to.0, &udp)
}

/// The addresses and ports of a packet from the guest
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct Flow {
    /// Port of the guest
    pub port: u16,
    pub to: Ipv4Addr,
    pub to_port: u16,
}

/// What a connection of the guest goes on to
pub trait Peer: Send {
    /// Read without waiting. 0 is the end.
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize>;
    /// Write without waiting
    fn write(&mut self, data: &[u8]) -> io::Result<usize>;
    /// The guest will send no more
    fn finish(&mut self);
}

impl Peer for TcpStream {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Read::read(self, buffer)
    }
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Write::write(self, data)
    }
    fn finish(&mut self) {
        // It may be closed already
        let _ = self.shutdown(Shutdown::Write);
    }
}

/// What happens to a TCP connection that the guest asks for
pub enum Connect {
    /// It goes on to the address that the guest asked for
    Pass,
    /// The guest is told that the port is closed
    Refuse,
    /// It is answered here
    Answer(Box<dyn Peer>),
    /// It goes on to another address than the guest asked for
    To(SocketAddr),
}

/// What happens to a UDP packet from the guest that does not belong to a flow
/// that is open
pub enum Datagram {
    /// It goes on to the address that the guest asked for, as do those that
    /// follow, and answers come back
    Pass,
    /// It is lost
    Drop,
    /// It is answered here
    Answer(Vec<u8>),
    /// As `Pass`, to another address than the guest asked for
    To(SocketAddr),
}

/// Who decides what the guest reaches
pub trait Rules {
    /// A TCP connection that the guest asks for
    fn connect(&mut self, flow: Flow) -> Connect;

    /// A UDP packet from the guest that does not belong to a flow
    fn datagram(&mut self, flow: Flow, data: &[u8]) -> Datagram;

    /// Whether the guest may ping the address
    fn allows_ping(&mut self, _to: Ipv4Addr) -> bool {
        false
    }

    /// A UDP packet for the guest that the rules have made themselves, such as
    /// a late answer: the port of the router that it comes from, the port of
    /// the guest, and the content
    fn poll(&mut self) -> Option<(u16, u16, Vec<u8>)> {
        None
    }
}

struct Connection {
    flow: Flow,
    socket: SocketHandle,
    peer: Box<dyn Peer>,
    /// The guest has ended its half, and the peer knows
    finished: bool,
    /// The peer has ended its half
    ended: bool,
}

/// A connection that the other end has not accepted yet
struct Attempt {
    flow: Flow,
    /// The packet that asked for it
    packet: Vec<u8>,
    stream: Receiver<io::Result<TcpStream>>,
}

struct UdpFlow {
    flow: Flow,
    socket: UdpSocket,
    /// Time since the last packet
    idle_ns: u64,
}

/// The network card of the TCP implementation: IP packets in both directions
pub struct Packets {
    pub input: VecDeque<Vec<u8>>,
    pub output: VecDeque<Vec<u8>>,
    mtu: usize,
    /// Packets in `output` before no more are made
    queue: usize,
}

impl Packets {
    pub fn new(mtu: usize, queue: usize) -> Self {
        Self {
            input: VecDeque::new(),
            output: VecDeque::new(),
            mtu,
            queue,
        }
    }
}

pub struct Received(Vec<u8>);

impl phy::RxToken for Received {
    fn consume<R, F: FnOnce(&[u8]) -> R>(self, f: F) -> R {
        f(&self.0)
    }
}

pub struct Room<'a>(&'a mut VecDeque<Vec<u8>>);

impl phy::TxToken for Room<'_> {
    fn consume<R, F: FnOnce(&mut [u8]) -> R>(self, length: usize, f: F) -> R {
        let mut packet = vec![0; length];
        let result = f(&mut packet);
        self.0.push_back(packet);
        result
    }
}

impl Device for Packets {
    type RxToken<'a> = Received;
    type TxToken<'a> = Room<'a>;

    fn receive(&mut self, _now: Instant) -> Option<(Received, Room<'_>)> {
        let packet = self.input.pop_front()?;
        Some((Received(packet), Room(&mut self.output)))
    }

    fn transmit(&mut self, _now: Instant) -> Option<Room<'_>> {
        (self.output.len() < self.queue).then_some(Room(&mut self.output))
    }

    fn capabilities(&self) -> DeviceCapabilities {
        let mut capabilities = DeviceCapabilities::default();
        capabilities.medium = Medium::Ip;
        capabilities.max_transmission_unit = self.mtu;
        capabilities
    }
}

pub struct Nat<R> {
    pub rules: R,
    params: Params,
    /// Address of this end
    router: Ipv4Addr,
    /// Address of the guest
    guest: Ipv4Addr,
    now_ns: u64,
    next_ns: u64,
    packets: Packets,
    interface: Interface,
    sockets: SocketSet<'static>,
    connections: Vec<Connection>,
    attempts: Vec<Attempt>,
    udp: Vec<UdpFlow>,
    fragments: Fragments,
    pings: Pings,
}

impl<R: Rules> Nat<R> {
    pub fn new(rules: R, router: Ipv4Addr, guest: Ipv4Addr, params: Params) -> Self {
        let mut packets = Packets::new(params.mtu, params.queue);
        let config = Config::new(HardwareAddress::Ip);
        let mut interface = Interface::new(config, &mut packets, Instant::ZERO);
        interface.update_ip_addrs(|addresses| {
            let own = IpCidr::new(IpAddress::Ipv4(router), 24);
            addresses.push(own).expect("there is room for one address");
        });
        // Take packets to all addresses
        interface.set_any_ip(true);
        let route = interface.routes_mut().add_default_ipv4_route(router);
        route.expect("there is room for one route");
        Self {
            rules,
            params,
            router,
            guest,
            now_ns: 0,
            next_ns: 0,
            packets,
            interface,
            sockets: SocketSet::new(Vec::new()),
            connections: Vec::new(),
            attempts: Vec::new(),
            udp: Vec::new(),
            fragments: Fragments::default(),
            pings: Pings::default(),
        }
    }

    /// The next packet for the guest
    pub fn poll(&mut self) -> Option<Vec<u8>> {
        self.packets.output.pop_front()
    }

    pub fn advance(&mut self, ns: u64) {
        self.now_ns += ns;
        if self.now_ns < self.next_ns {
            return;
        }
        self.next_ns = self.now_ns + INTERVAL_NS;
        while let Some((from, port, data)) = self.rules.poll() {
            self.send_udp((self.router, from), port, &data);
        }
        self.fragments.advance(INTERVAL_NS);
        for (from, reply) in self.pings.poll(INTERVAL_NS) {
            let packet = ip_packet(protocol::ICMP, from, self.guest, &reply);
            self.packets.output.push_back(packet);
        }
        self.finish_attempts();
        self.move_udp();
        self.run_tcp();
        self.move_tcp();
    }

    fn run_tcp(&mut self) {
        let now = Instant::from_micros((self.now_ns / 1000) as i64);
        self.interface
            .poll(now, &mut self.packets, &mut self.sockets);
    }

    /// A packet from the guest
    pub fn receive(&mut self, packet: &[u8]) {
        let Some(&first) = packet.first() else {
            return;
        };
        let header = usize::from(first & 15) * 4;
        if first >> 4 != 4 || header < 20 || packet.len() < header {
            return;
        }
        let length = usize::from(u16::from_be_bytes([packet[2], packet[3]]));
        let Some(data) = packet.get(header..length) else {
            return;
        };
        let address = |at: usize| Ipv4Addr::from(<[u8; 4]>::try_from(&packet[at..at + 4]).unwrap());
        let (from, to) = (address(12), address(16));
        if from != self.guest || checksum(&[&packet[..header]]) != 0 {
            return;
        }
        if u16::from_be_bytes([packet[6], packet[7]]) & 0x3FFF != 0 {
            if self.params.fragments {
                if let Some(whole) = self.fragments.add(&packet[..length], header) {
                    self.receive(&whole);
                }
            }
            return;
        }
        match packet[9] {
            protocol::ICMP => self.receive_icmp(to, data),
            protocol::UDP if data.len() >= 8 => self.receive_udp(to, data),
            protocol::TCP if data.len() >= 20 => self.receive_tcp(to, data, &packet[..length]),
            _ => {}
        }
    }

    // --------------------------------------------------------------
    // ICMP and UDP
    // --------------------------------------------------------------

    /// Answer a ping, or pass it on
    fn receive_icmp(&mut self, to: Ipv4Addr, data: &[u8]) {
        if data.len() < 8 || data[0] != 8 {
            return;
        }
        if to != self.router {
            if checksum(&[data]) == 0 && self.rules.allows_ping(to) {
                self.pings.send(to, data);
            }
            return;
        }
        let mut reply = data.to_vec();
        reply[0] = 0;
        reply[2..4].fill(0);
        let sum = checksum(&[&reply]);
        reply[2..4].copy_from_slice(&sum.to_be_bytes());
        let packet = ip_packet(protocol::ICMP, self.router, self.guest, &reply);
        self.packets.output.push_back(packet);
    }

    /// Send a UDP packet to a port of the guest
    pub fn send_udp(&mut self, from: (Ipv4Addr, u16), port: u16, data: &[u8]) {
        let packet = udp_packet(from, (self.guest, port), data);
        if packet.len() <= self.params.mtu || !self.params.fragments {
            self.packets.output.push_back(packet);
            return;
        }
        let parts = self.fragments.split(&packet, self.params.mtu);
        self.packets.output.extend(parts);
    }

    /// End the connections and flows to the addresses that `closed` names
    pub fn close(&mut self, closed: impl Fn(Ipv4Addr) -> bool) {
        for connection in &self.connections {
            if closed(connection.flow.to) {
                let socket = self.sockets.get_mut::<tcp::Socket>(connection.socket);
                socket.abort();
            }
        }
        self.attempts.retain(|attempt| !closed(attempt.flow.to));
        self.udp.retain(|udp| !closed(udp.flow.to));
        self.pings.close(closed);
        self.run_tcp();
    }

    fn receive_udp(&mut self, to: Ipv4Addr, data: &[u8]) {
        let flow = Flow {
            port: u16::from_be_bytes([data[0], data[1]]),
            to,
            to_port: u16::from_be_bytes([data[2], data[3]]),
        };
        let length = usize::from(u16::from_be_bytes([data[4], data[5]]));
        let Some(content) = data.get(8..length) else {
            return;
        };
        let known = self.udp.iter().position(|udp| udp.flow == flow);
        let index = known.or_else(|| {
            let to = match self.rules.datagram(flow, content) {
                Datagram::Pass => SocketAddr::from((flow.to, flow.to_port)),
                Datagram::To(to) => to,
                Datagram::Drop => return None,
                Datagram::Answer(answer) => {
                    self.send_udp((to, flow.to_port), flow.port, &answer);
                    return None;
                }
            };
            self.open_udp(flow, to)
        });
        if let Some(index) = index {
            let udp = &mut self.udp[index];
            udp.idle_ns = 0;
            // Packets of UDP may get lost
            let _ = udp.socket.send(content);
        }
    }

    fn open_udp(&mut self, flow: Flow, to: SocketAddr) -> Option<usize> {
        if self.udp.len() >= self.params.connections {
            let oldest = (0..self.udp.len()).max_by_key(|&i| self.udp[i].idle_ns)?;
            self.udp.swap_remove(oldest);
        }
        let own: SocketAddr = match to {
            SocketAddr::V4(_) => (Ipv4Addr::UNSPECIFIED, 0).into(),
            SocketAddr::V6(_) => (Ipv6Addr::UNSPECIFIED, 0).into(),
        };
        let socket = UdpSocket::bind(own).ok()?;
        socket.set_nonblocking(true).ok()?;
        // Only this computer can answer
        socket.connect(to).ok()?;
        let idle_ns = 0;
        self.udp.push(UdpFlow {
            flow,
            socket,
            idle_ns,
        });
        Some(self.udp.len() - 1)
    }

    fn move_udp(&mut self) {
        self.udp.retain(|udp| udp.idle_ns < UDP_LIFETIME_NS);
        // Without fragments: what fits in a packet of Ethernet. Longer ones
        // are cut off.
        let size = if self.params.fragments { 65_507 } else { 1472 };
        let mut buffer = vec![0; size];
        for index in 0..self.udp.len() {
            let udp = &mut self.udp[index];
            udp.idle_ns += INTERVAL_NS;
            // The rest waits in the system, or gets lost there
            if self.packets.output.len() > self.params.queue + 3 {
                continue;
            }
            if let Ok(length) = udp.socket.recv(&mut buffer) {
                udp.idle_ns = 0;
                let flow = udp.flow;
                self.send_udp((flow.to, flow.to_port), flow.port, &buffer[..length]);
            }
        }
    }

    // --------------------------------------------------------------
    // TCP
    // --------------------------------------------------------------

    fn receive_tcp(&mut self, to: Ipv4Addr, data: &[u8], packet: &[u8]) {
        const SYN: u8 = 2;
        const ACK: u8 = 0x10;
        const RST: u8 = 4;
        let flow = Flow {
            port: u16::from_be_bytes([data[0], data[1]]),
            to,
            to_port: u16::from_be_bytes([data[2], data[3]]),
        };
        let begins = data[13] & (SYN | ACK | RST) == SYN;
        if begins && !self.knows(flow) {
            self.open_tcp(flow, packet);
        } else if !self.attempts.iter().any(|attempt| attempt.flow == flow) {
            self.packets.input.push_back(packet.to_vec());
            self.run_tcp();
        }
    }

    /// Whether the flow has a connection that is in use
    fn knows(&mut self, flow: Flow) -> bool {
        if let Some(index) = self.connections.iter().position(|c| c.flow == flow) {
            let socket = self
                .sockets
                .get::<tcp::Socket>(self.connections[index].socket);
            if socket.is_open() && socket.state() != tcp::State::TimeWait {
                return true;
            }
            self.remove(index);
        }
        self.attempts.iter().any(|attempt| attempt.flow == flow)
    }

    fn open_tcp(&mut self, flow: Flow, packet: &[u8]) {
        if self.connections.len() + self.attempts.len() >= self.params.connections {
            self.refuse(flow, packet);
            return;
        }
        let address = match self.rules.connect(flow) {
            Connect::Pass => SocketAddr::from((flow.to, flow.to_port)),
            Connect::To(to) => to,
            Connect::Refuse => return self.refuse(flow, packet),
            Connect::Answer(peer) => return self.accept(flow, packet, peer),
        };
        let (sender, stream) = channel();
        std::thread::spawn(move || {
            let connected = TcpStream::connect_timeout(&address, CONNECT_TIMEOUT)
                .and_then(|stream| stream.set_nonblocking(true).map(|()| stream));
            // Nobody listens after the call has ended
            let _ = sender.send(connected);
        });
        self.attempts.push(Attempt {
            flow,
            packet: packet.to_vec(),
            stream,
        });
    }

    fn finish_attempts(&mut self) {
        let mut index = 0;
        while index < self.attempts.len() {
            let result = match self.attempts[index].stream.try_recv() {
                Err(TryRecvError::Empty) => {
                    index += 1;
                    continue;
                }
                Err(TryRecvError::Disconnected) => None,
                Ok(result) => result.ok(),
            };
            let Attempt { flow, packet, .. } = self.attempts.swap_remove(index);
            match result {
                Some(stream) => self.accept(flow, &packet, Box::new(stream)),
                None => self.refuse(flow, &packet),
            }
        }
    }

    /// Let the connection that `packet` asks for through to `peer`
    fn accept(&mut self, flow: Flow, packet: &[u8], peer: Box<dyn Peer>) {
        let buffer = |size: usize| tcp::SocketBuffer::new(vec![0; size]);
        let (to_guest, to_peer) = self.params.buffers;
        let mut socket = tcp::Socket::new(buffer(to_peer), buffer(to_guest));
        socket.set_timeout(Some(TcpDuration::from_secs(120)));
        socket.set_keep_alive(Some(TcpDuration::from_secs(50)));
        if socket
            .listen((IpAddress::Ipv4(flow.to), flow.to_port))
            .is_err()
        {
            self.refuse(flow, packet);
            return;
        }
        let socket = self.sockets.add(socket);
        self.connections.push(Connection {
            flow,
            socket,
            peer,
            finished: false,
            ended: false,
        });
        self.packets.input.push_back(packet.to_vec());
        self.run_tcp();
    }

    /// Answer that the port is closed
    fn refuse(&mut self, flow: Flow, packet: &[u8]) {
        let tcp = &packet[usize::from(packet[0] & 15) * 4..];
        let sequence = u32::from_be_bytes([tcp[4], tcp[5], tcp[6], tcp[7]]);
        let mut reply = [flow.to_port, flow.port].map(u16::to_be_bytes).concat();
        reply.extend([0; 4]);
        reply.extend(sequence.wrapping_add(1).to_be_bytes());
        reply.extend([0x50, 0x14, 0, 0, 0, 0, 0, 0]);
        let pseudo = pseudo_header(protocol::TCP, flow.to, self.guest, reply.len());
        let sum = checksum(&[&pseudo, &reply]);
        reply[16..18].copy_from_slice(&sum.to_be_bytes());
        let packet = ip_packet(protocol::TCP, flow.to, self.guest, &reply);
        self.packets.output.push_back(packet);
    }

    fn remove(&mut self, index: usize) {
        let connection = self.connections.swap_remove(index);
        self.sockets.remove(connection.socket);
    }

    /// Move data between the guest and the peers
    fn move_tcp(&mut self) {
        let mut index = 0;
        while index < self.connections.len() {
            let connection = &mut self.connections[index];
            let socket = self.sockets.get_mut::<tcp::Socket>(connection.socket);
            if !socket.is_open() {
                self.remove(index);
                continue;
            }
            if connection.exchange(socket).is_err() {
                socket.abort();
            }
            index += 1;
        }
    }
}

impl Connection {
    fn exchange(&mut self, socket: &mut tcp::Socket) -> io::Result<()> {
        let blocked = |error: &io::Error| {
            matches!(
                error.kind(),
                ErrorKind::WouldBlock | ErrorKind::Interrupted | ErrorKind::NotConnected
            )
        };
        while socket.can_recv() {
            let written = socket.recv(|data| match self.peer.write(data) {
                Ok(length) => (length, Ok(length)),
                Err(error) => (0, Err(error)),
            });
            match written {
                Ok(Ok(length)) if length > 0 => {}
                Ok(Err(error)) if !blocked(&error) => return Err(error),
                _ => break,
            }
        }
        // Only a socket that got the end of the other half is in these states
        let ending = matches!(
            socket.state(),
            tcp::State::CloseWait | tcp::State::LastAck | tcp::State::Closing
        ) || self.ended && !socket.may_recv();
        if ending && !socket.can_recv() && !self.finished {
            self.finished = true;
            self.peer.finish();
        }
        while !self.ended && socket.can_send() {
            let read = socket.send(|buffer| match self.peer.read(buffer) {
                Ok(length) => (length, Ok(length)),
                Err(error) => (0, Err(error)),
            });
            match read {
                Ok(Ok(0)) => {
                    self.ended = true;
                    socket.close();
                }
                Ok(Ok(_)) => {}
                Ok(Err(error)) if !blocked(&error) => return Err(error),
                _ => break,
            }
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests;

//! Ping of other computers, through sockets for ICMP that need no special
//! rights
//!
//! Linux and macOS have them. Linux lets the groups in
//! `net.ipv4.ping_group_range` use them, which most distributions set to all.
//! Where there are none, a ping gets no answer. Windows has its own way, in
//! `ping_windows.rs`.

use std::net::Ipv4Addr;

/// Computers that are pinged at once
#[cfg(unix)]
const LIMIT: usize = 16;
/// How long an answer is waited for
#[cfg(unix)]
const LIFETIME_NS: u64 = 30_000_000_000;

#[cfg(unix)]
struct Ping {
    to: Ipv4Addr,
    /// The identifier that the guest uses. The host may choose another one.
    id: [u8; 2],
    socket: std::net::UdpSocket,
    idle_ns: u64,
}

#[derive(Default)]
pub struct Pings {
    #[cfg(unix)]
    pings: Vec<Ping>,
}

#[cfg(unix)]
impl Pings {
    fn open(to: Ipv4Addr) -> Option<std::net::UdpSocket> {
        use socket2::{Domain, Protocol, Socket, Type};
        let socket = Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4)).ok()?;
        socket.set_nonblocking(true).ok()?;
        socket
            .connect(&std::net::SocketAddr::from((to, 0)).into())
            .ok()?;
        // It is used as a socket for datagrams, which it is
        Some(socket.into())
    }

    /// Pass on an echo request of the guest
    pub fn send(&mut self, to: Ipv4Addr, request: &[u8]) {
        let id = [request[4], request[5]];
        let known = self
            .pings
            .iter()
            .position(|ping| (ping.to, ping.id) == (to, id));
        let index = match known {
            Some(index) => index,
            None => {
                let Some(socket) = Self::open(to) else {
                    return;
                };
                if self.pings.len() >= LIMIT {
                    let oldest = (0..LIMIT).max_by_key(|&i| self.pings[i].idle_ns);
                    self.pings.swap_remove(oldest.unwrap_or(0));
                }
                let idle_ns = 0;
                self.pings.push(Ping {
                    to,
                    id,
                    socket,
                    idle_ns,
                });
                self.pings.len() - 1
            }
        };
        let ping = &mut self.pings[index];
        ping.idle_ns = 0;
        // A ping may get lost
        let _ = ping.socket.send(request);
    }

    /// The echo replies that have come, and who sent them
    pub fn poll(&mut self, ns: u64) -> Vec<(Ipv4Addr, Vec<u8>)> {
        let mut replies = Vec::new();
        let mut buffer = [0; 2048];
        for ping in &mut self.pings {
            ping.idle_ns += ns;
            while let Ok(length) = ping.socket.recv(&mut buffer) {
                let mut reply = &buffer[..length];
                // macOS gives the IP header too
                let header = usize::from(reply[0] & 15) * 4;
                if reply[0] >> 4 == 4 && reply.len() >= header + 8 && reply.get(9) == Some(&1) {
                    reply = &reply[header..];
                }
                if reply.len() < 8 || reply[0] != 0 {
                    continue;
                }
                let mut reply = reply.to_vec();
                reply[4..6].copy_from_slice(&ping.id);
                reply[2..4].fill(0);
                let sum = crate::checksum(&[&reply]);
                reply[2..4].copy_from_slice(&sum.to_be_bytes());
                ping.idle_ns = 0;
                replies.push((ping.to, reply));
            }
        }
        self.pings.retain(|ping| ping.idle_ns < LIFETIME_NS);
        replies
    }

    pub fn close(&mut self, closed: impl Fn(Ipv4Addr) -> bool) {
        self.pings.retain(|ping| !closed(ping.to));
    }
}

#[cfg(not(unix))]
impl Pings {
    pub fn send(&mut self, _to: Ipv4Addr, _request: &[u8]) {}

    pub fn poll(&mut self, _ns: u64) -> Vec<(Ipv4Addr, Vec<u8>)> {
        Vec::new()
    }

    pub fn close(&mut self, _closed: impl Fn(Ipv4Addr) -> bool) {}
}

//! Questions about names (DNS): the formats, the name servers of the host, and
//! answers through the host's own way of looking names up
//!
//! # References
//! - RFC 1035 (domain names)

use std::net::{IpAddr, Ipv4Addr, SocketAddr, ToSocketAddrs};
use std::sync::mpsc::{channel, Receiver, Sender};

/// How long the guest may remember an address, in seconds
const LIFETIME: u32 = 300;
/// Lookups at once
const LIMIT: usize = 16;

pub const TYPE_A: u16 = 1;
pub const NAME_ERROR: u8 = 3;
pub const SERVER_FAILURE: u8 = 2;

/// Name and type of the only question in `packet`, and where it ends
pub fn question(packet: &[u8]) -> Option<(String, u16, usize)> {
    let header = packet.get(..12)?;
    // A standard query with one question
    if header[2] & 0xF8 != 0 || header[4..6] != [0, 1] {
        return None;
    }
    let mut name = String::new();
    let mut at = 12;
    loop {
        let length = usize::from(*packet.get(at)?);
        at += 1;
        if length == 0 {
            break;
        }
        // A question needs no pointers
        if length > 63 {
            return None;
        }
        if !name.is_empty() {
            name.push('.');
        }
        let label = packet.get(at..at + length)?;
        let good = |b: &u8| b.is_ascii_alphanumeric() || b"-_".contains(b);
        if !label.iter().all(good) {
            return None;
        }
        name.extend(label.iter().map(|&b| b.to_ascii_lowercase() as char));
        at += length;
    }
    let kind = packet.get(at..at + 4)?;
    Some((name, u16::from_be_bytes([kind[0], kind[1]]), at + 4))
}

/// The answer to the question in `packet`
pub fn reply(packet: &[u8], error: u8, addresses: &[Ipv4Addr]) -> Vec<u8> {
    let end = question(packet).map_or(12, |(_, _, end)| end);
    let mut reply = packet[..end].to_vec();
    reply[2] = 0x80 | packet[2] & 1;
    reply[3] = 0x80 | error;
    reply[4..12].fill(0);
    reply[5] = u8::from(end > 12);
    reply[7] = addresses.len() as u8;
    for address in addresses {
        // The name of the question, type A, class IN
        reply.extend([0xC0, 12, 0, 1, 0, 1]);
        reply.extend(LIFETIME.to_be_bytes());
        reply.extend([0, 4]);
        reply.extend(address.octets());
    }
    reply
}

/// The addresses of `name`, as programs of the host get them
pub fn look_up(name: &str) -> Vec<IpAddr> {
    let found = (name, 80).to_socket_addrs().into_iter().flatten();
    found.map(|found| found.ip()).collect()
}

/// The name servers that the host uses, the first choice first
pub fn host_servers() -> Vec<SocketAddr> {
    let servers = system_servers().into_iter();
    servers.map(|server| SocketAddr::new(server, 53)).collect()
}

#[cfg(unix)]
fn system_servers() -> Vec<IpAddr> {
    let file = std::fs::read_to_string("/etc/resolv.conf").unwrap_or_default();
    parse_resolv_conf(&file)
}

/// The servers in a file like `/etc/resolv.conf`
#[cfg(any(unix, test))]
fn parse_resolv_conf(file: &str) -> Vec<IpAddr> {
    let lines = file.lines().filter_map(|line| {
        let mut words = line.split_whitespace();
        (words.next() == Some("nameserver")).then(|| words.next())?
    });
    // An address with the name of a network card after `%` is not understood
    lines.filter_map(|server| server.parse().ok()).collect()
}

#[cfg(windows)]
fn system_servers() -> Vec<IpAddr> {
    let Ok(mut adapters) = ipconfig::get_adapters() else {
        return Vec::new();
    };
    // Those that lead somewhere first
    adapters.retain(|adapter| adapter.oper_status() == ipconfig::OperStatus::IfOperStatusUp);
    adapters.sort_by_key(|adapter| adapter.gateways().is_empty());
    let servers = adapters.iter().flat_map(|adapter| adapter.dns_servers());
    // Windows names these three where no server is known
    let placeholder = |server: &&IpAddr| match server {
        IpAddr::V6(server) => server.segments()[..7] == [0xFEC0, 0, 0, 0xFFFF, 0, 0, 0],
        IpAddr::V4(_) => false,
    };
    servers
        .filter(|server| !placeholder(server))
        .copied()
        .collect()
}

#[cfg(not(any(unix, windows)))]
fn system_servers() -> Vec<IpAddr> {
    Vec::new()
}

/// An answer that is ready: the port of the guest that asked, and the packet
type Answer = (u16, Vec<u8>);

/// A name server for when the host has none that can be asked directly. It
/// only knows the addresses (type A) that the host itself finds for a name.
pub struct Resolver {
    sender: Sender<Answer>,
    receiver: Receiver<Answer>,
    running: usize,
}

impl Default for Resolver {
    fn default() -> Self {
        let (sender, receiver) = channel();
        Self {
            sender,
            receiver,
            running: 0,
        }
    }
}

impl Resolver {
    /// Answer a query from `port`, now or later through [`poll`](Self::poll)
    pub fn ask(&mut self, packet: &[u8], port: u16) -> Option<Vec<u8>> {
        // Something else than a query
        if packet.len() < 12 || packet[2] & 0x80 != 0 {
            return None;
        }
        let Some((name, kind, _)) = question(packet) else {
            return Some(reply(packet, SERVER_FAILURE, &[]));
        };
        if kind != TYPE_A {
            return Some(reply(packet, 0, &[]));
        }
        if self.running >= LIMIT {
            // It asks again
            return None;
        }
        self.running += 1;
        let (sender, packet) = (self.sender.clone(), packet.to_vec());
        std::thread::spawn(move || {
            let mut addresses: Vec<Ipv4Addr> = look_up(&name)
                .into_iter()
                .filter_map(|address| match address {
                    IpAddr::V4(address) => Some(address),
                    IpAddr::V6(_) => None,
                })
                .collect();
            addresses.dedup();
            addresses.truncate(8);
            let error = if addresses.is_empty() { NAME_ERROR } else { 0 };
            // Nobody listens when the machine is gone
            let _ = sender.send((port, reply(&packet, error, &addresses)));
        });
        None
    }

    /// The next answer that is ready
    pub fn poll(&mut self) -> Option<Answer> {
        let answer = self.receiver.try_recv().ok()?;
        self.running -= 1;
        Some(answer)
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub fn query(name: &str, kind: u16) -> Vec<u8> {
        let mut packet = vec![0x12, 0x34, 1, 0, 0, 1, 0, 0, 0, 0, 0, 0];
        for label in name.split('.') {
            packet.push(label.len() as u8);
            packet.extend(label.bytes());
        }
        packet.push(0);
        packet.extend(kind.to_be_bytes());
        packet.extend([0, 1]);
        packet
    }

    #[test]
    fn the_servers_in_resolv_conf() {
        let file = "# comment\nsearch example.org\nnameserver 192.0.2.1\n\
            nameserver  2001:db8::1 \nnameserver fe80::1%eth0\noptions timeout:2\n";
        let servers = parse_resolv_conf(file);
        let expected: [IpAddr; 2] = ["192.0.2.1".parse().unwrap(), "2001:db8::1".parse().unwrap()];
        assert_eq!(servers, expected);
        assert!(parse_resolv_conf("").is_empty());
    }

    #[test]
    fn the_resolver_answers_with_the_addresses_of_the_host() {
        let mut resolver = Resolver::default();
        assert!(resolver.ask(&query("127.0.0.1", TYPE_A), 1000).is_none());
        let answer = loop {
            match resolver.poll() {
                Some(answer) => break answer,
                None => std::thread::yield_now(),
            }
        };
        assert_eq!(answer.0, 1000);
        assert_eq!(answer.1[..8], [0x12, 0x34, 0x81, 0x80, 0, 1, 0, 1]);
        assert_eq!(answer.1[answer.1.len() - 4..], [127, 0, 0, 1]);
        // No other types, and nothing that is not a question
        let answer = resolver.ask(&query("example.org", 15), 1).unwrap();
        assert_eq!((answer[3] & 15, answer[7]), (0, 0));
        assert!(resolver.ask(&[0; 5], 1).is_none());
        let mut broken = query("a.b", 1);
        broken.truncate(15);
        assert_eq!(resolver.ask(&broken, 1).unwrap()[3] & 15, SERVER_FAILURE);
    }
}

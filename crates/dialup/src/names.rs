//! The name server of the provider. It looks names up the way this computer does.
//!
//! # References
//! - RFC 1035 (domain names)

use crate::settings::SharedSettings;
use emu_nat::dns::{self, question, reply, NAME_ERROR, SERVER_FAILURE, TYPE_A};
use emu_nat::Access;
use std::collections::HashMap;
use std::net::{IpAddr, Ipv4Addr};
use std::sync::mpsc::{channel, Receiver, Sender};

/// Lookups at once
const LIMIT: usize = 16;

/// A question that is being looked up
struct Answer {
    packet: Vec<u8>,
    /// Port of the emulated computer that asked
    port: u16,
    name: String,
    addresses: Vec<Ipv4Addr>,
}

pub struct NameServer {
    settings: SharedSettings,
    /// The provider's own address, which its own names have
    provider: Ipv4Addr,
    sender: Sender<Answer>,
    receiver: Receiver<Answer>,
    running: usize,
    /// Names that were looked up by their address, for browsers that do not say
    /// which site they want
    names: HashMap<Ipv4Addr, String>,
}

/// Addresses of `name` that the emulated computer may use
fn look_up(name: &str, access: Access) -> Vec<Ipv4Addr> {
    let mut addresses: Vec<Ipv4Addr> = dns::look_up(name)
        .into_iter()
        .filter(|&found| access.allows(found))
        .filter_map(|found| match found {
            IpAddr::V4(address) => Some(address),
            IpAddr::V6(_) => None,
        })
        .collect();
    addresses.dedup();
    addresses.truncate(8);
    addresses
}

impl NameServer {
    pub fn new(settings: SharedSettings, provider: Ipv4Addr) -> Self {
        let (sender, receiver) = channel();
        Self {
            settings,
            provider,
            sender,
            receiver,
            running: 0,
            names: HashMap::new(),
        }
    }

    /// Answer a query from `port`, now or later through [`poll`](Self::poll)
    pub fn ask(&mut self, packet: &[u8], port: u16) -> Option<Vec<u8>> {
        // Something else than a query
        if packet.len() < 12 || packet[2] & 0x80 != 0 {
            return None;
        }
        let Some((name, kind, _)) = question(packet) else {
            return Some(reply(packet, SERVER_FAILURE, &[]));
        };
        if matches!(name.as_str(), "hemulator" | "www.hemulator") {
            let own = [self.provider];
            let addresses = if kind == TYPE_A { &own[..] } else { &[] };
            return Some(reply(packet, 0, addresses));
        }
        // There are only addresses here, and names of one word are those of
        // Windows networks
        if name.ends_with(".arpa") || !name.contains('.') {
            return Some(reply(packet, NAME_ERROR, &[]));
        }
        if kind != TYPE_A {
            return Some(reply(packet, 0, &[]));
        }
        if self.running >= LIMIT {
            // It asks again
            return None;
        }
        self.running += 1;
        let (sender, access, packet) = (
            self.sender.clone(),
            self.settings.get().access(),
            packet.to_vec(),
        );
        std::thread::spawn(move || {
            let addresses = look_up(&name, access);
            // Nobody listens after the call has ended
            let _ = sender.send(Answer {
                packet,
                port,
                name,
                addresses,
            });
        });
        None
    }

    /// The next answer that is ready, and the port that asked
    pub fn poll(&mut self) -> Option<(Vec<u8>, u16)> {
        let answer = self.receiver.try_recv().ok()?;
        self.running -= 1;
        if self.names.len() > 1000 {
            self.names.clear();
        }
        for &address in &answer.addresses {
            self.names.insert(address, answer.name.clone());
        }
        let error = if answer.addresses.is_empty() {
            NAME_ERROR
        } else {
            0
        };
        let packet = reply(&answer.packet, error, &answer.addresses);
        Some((packet, answer.port))
    }

    /// The name that was looked up last for `address`
    pub fn name_of(&self, address: Ipv4Addr) -> Option<&str> {
        self.names.get(&address).map(String::as_str)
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

    fn server() -> NameServer {
        NameServer::new(SharedSettings::default(), Ipv4Addr::new(10, 56, 0, 1))
    }

    #[test]
    fn own_name() {
        let mut server = server();
        let answer = server.ask(&query("Hemulator", 1), 1000).unwrap();
        assert_eq!(
            answer[..12],
            [0x12, 0x34, 0x81, 0x80, 0, 1, 0, 1, 0, 0, 0, 0]
        );
        assert_eq!(answer[answer.len() - 4..], [10, 56, 0, 1]);
        let answer = server.ask(&query("hemulator", 15), 1000).unwrap();
        assert_eq!(answer[7], 0);
    }

    #[test]
    fn what_cannot_be_answered() {
        let mut server = server();
        for (name, kind) in [("workgroup", 1), ("1.0.56.10.in-addr.arpa", 12)] {
            let answer = server.ask(&query(name, kind), 1000).unwrap();
            assert_eq!((answer[3] & 15, answer[7]), (NAME_ERROR, 0), "{name}");
        }
        assert!(server.ask(&[0; 5], 1000).is_none());
        let mut broken = query("a.b", 1);
        broken.truncate(15);
        assert_eq!(server.ask(&broken, 1).unwrap()[3] & 15, SERVER_FAILURE);
        let mut answer = query("a.b", 1);
        answer[2] |= 0x80;
        assert!(server.ask(&answer, 1000).is_none());
    }

    #[test]
    fn addresses_of_the_local_network_are_left_out() {
        assert!(look_up("127.0.0.1", Access::Internet).is_empty());
        let found = look_up("127.0.0.1", Access::LocalNetwork);
        assert_eq!(found, [Ipv4Addr::LOCALHOST]);
    }
}

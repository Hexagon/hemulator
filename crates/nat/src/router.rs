//! The router as a network card sees it: Ethernet frames, ARP and DHCP in
//! front of [`Nat`]
//!
//! The guest is alone on a network of its own, `10.56.1.0/24`. The router is
//! `10.56.1.1`, which is also the name server, and the DHCP server gives the
//! guest `10.56.1.2`. The router answers ARP for every other address, so that
//! a guest that is set up by hand with another gateway works too.
//!
//! # References
//! - RFC 826 (ARP), RFC 894 (IP over Ethernet)
//! - RFC 951 (BOOTP), RFC 2131 (DHCP), RFC 2132 (DHCP options)

use crate::{udp_packet, Nat, Open, Params, SharedAccess};
use emu_core::net::{MacAddress, NetworkLink};
use std::collections::VecDeque;
use std::net::{IpAddr, Ipv4Addr, SocketAddr};

const PARAMS: Params = Params {
    mtu: 1500,
    connections: 256,
    queue: 32,
    buffers: (65_535, 65_535),
    fragments: true,
};

const TYPE_IP: [u8; 2] = [0x08, 0x00];
const TYPE_ARP: [u8; 2] = [0x08, 0x06];
const UDP: u8 = 17;
const BOOTP_SERVER: u16 = 67;
const BOOTP_CLIENT: u16 = 68;
/// What begins the options of DHCP
const MAGIC: [u8; 4] = [99, 130, 83, 99];
/// How long the guest keeps its address before it asks again: a day
const LEASE: u32 = 86_400;
/// Frames that wait for the guest before new ones are lost
const QUEUE: usize = 64;

/// Messages of DHCP
mod message {
    pub const DISCOVER: u8 = 1;
    pub const OFFER: u8 = 2;
    pub const REQUEST: u8 = 3;
    pub const ACK: u8 = 5;
    pub const NAK: u8 = 6;
    pub const INFORM: u8 = 8;
}

/// Options of DHCP
mod option {
    pub const MASK: u8 = 1;
    pub const ROUTER: u8 = 3;
    pub const NAME_SERVER: u8 = 6;
    pub const BROADCAST: u8 = 28;
    pub const REQUESTED: u8 = 50;
    pub const LEASE: u8 = 51;
    pub const MESSAGE: u8 = 53;
    pub const SERVER: u8 = 54;
    pub const END: u8 = 255;
}

pub struct Router {
    nat: Nat<Open>,
    access: SharedAccess,
    /// What the local network was set to when it was last looked at
    local_network: bool,
    /// The address of the card of the guest, once it has sent something
    guest: Option<[u8; 6]>,
    /// Frames for the guest that were made here
    out: VecDeque<Vec<u8>>,
}

impl Router {
    /// The address of the router, which is also the name server
    pub const ADDRESS: Ipv4Addr = Ipv4Addr::new(10, 56, 1, 1);
    /// The address that the guest gets
    pub const GUEST: Ipv4Addr = Ipv4Addr::new(10, 56, 1, 2);
    pub const MASK: Ipv4Addr = Ipv4Addr::new(255, 255, 255, 0);
    const BROADCAST: Ipv4Addr = Ipv4Addr::new(10, 56, 1, 255);
    /// The address of the card of the router
    pub const MAC: MacAddress = MacAddress([0x02, 0x48, 0x4D, 0x52, 0x54, 0x52]);

    pub fn new(access: SharedAccess) -> Self {
        Self::with_rules(Open::new(access.clone(), Self::ADDRESS), access)
    }

    /// A router that asks these name servers and not those of the host
    pub fn with_name_servers(access: SharedAccess, servers: Vec<SocketAddr>) -> Self {
        let rules = Open::new(access.clone(), Self::ADDRESS).with_name_servers(servers);
        Self::with_rules(rules, access)
    }

    fn with_rules(rules: Open, access: SharedAccess) -> Self {
        Self {
            nat: Nat::new(rules, Self::ADDRESS, Self::GUEST, PARAMS),
            local_network: access.local_network(),
            access,
            guest: None,
            out: VecDeque::new(),
        }
    }

    fn frame(&self, kind: [u8; 2], to: Option<[u8; 6]>, content: &[u8]) -> Vec<u8> {
        let to = to.unwrap_or(MacAddress::BROADCAST.0);
        [&to[..], &Self::MAC.0, &kind, content].concat()
    }

    fn push(&mut self, frame: Vec<u8>) {
        if self.out.len() < QUEUE {
            self.out.push_back(frame);
        }
    }

    /// Answer who has an address: the router has them all, but that of the
    /// guest
    fn receive_arp(&mut self, packet: &[u8]) {
        // Ethernet and IPv4, a request
        if packet.len() < 28 || packet[..8] != [0, 1, 8, 0, 6, 4, 0, 1] {
            return;
        }
        let (sender, sender_ip) = (&packet[8..14], &packet[14..18]);
        let asked = &packet[24..28];
        // A guest that asks for its own address looks for another computer
        // that has it
        if asked == Self::GUEST.octets() || asked == sender_ip || sender_ip == [0; 4] {
            return;
        }
        let reply = [
            &[0, 1, 8, 0, 6, 4, 0, 2],
            &Self::MAC.0[..],
            asked,
            sender,
            sender_ip,
        ];
        let frame = self.frame(TYPE_ARP, self.guest, &reply.concat());
        self.push(frame);
    }

    /// Give the guest its address
    fn receive_dhcp(&mut self, request: &[u8]) {
        // A request over Ethernet, with the fixed part whole
        if request.len() < 236 || request[..3] != [1, 1, 6] {
            return;
        }
        let mut kind = None;
        let mut requested = None;
        if request.get(236..240) == Some(&MAGIC[..]) {
            let mut options = &request[240..];
            while let [code, rest @ ..] = options {
                match (*code, rest) {
                    (option::END, _) => break,
                    (0, rest) => options = rest,
                    (code, [length, rest @ ..]) if rest.len() >= usize::from(*length) => {
                        let (value, rest) = rest.split_at(usize::from(*length));
                        match (code, value) {
                            (option::MESSAGE, [value]) => kind = Some(*value),
                            (option::REQUESTED, &[a, b, c, d]) => {
                                requested = Some(Ipv4Addr::new(a, b, c, d));
                            }
                            _ => {}
                        }
                        options = rest;
                    }
                    _ => break,
                }
            }
        }
        let client = Ipv4Addr::new(request[12], request[13], request[14], request[15]);
        let wanted = requested.or((!client.is_unspecified()).then_some(client));
        let answer = match kind {
            Some(message::DISCOVER) => Some(message::OFFER),
            Some(message::REQUEST) if wanted.is_some_and(|wanted| wanted != Self::GUEST) => {
                Some(message::NAK)
            }
            Some(message::REQUEST | message::INFORM) => Some(message::ACK),
            // Plain BOOTP
            None => None,
            Some(_) => return,
        };
        let mut reply = vec![0; 240];
        reply[..4].copy_from_slice(&[2, 1, 6, 0]);
        // The number of the exchange, and the flags
        reply[4..8].copy_from_slice(&request[4..8]);
        reply[10..12].copy_from_slice(&request[10..12]);
        // A guest that only asks about the network has an address already
        let gives_address = answer != Some(message::NAK) && kind != Some(message::INFORM);
        if gives_address {
            reply[16..20].copy_from_slice(&Self::GUEST.octets());
        }
        reply[20..24].copy_from_slice(&Self::ADDRESS.octets());
        reply[28..44].copy_from_slice(&request[28..44]);
        reply[236..240].copy_from_slice(&MAGIC);
        let router = Self::ADDRESS.octets();
        if let Some(answer) = answer {
            reply.extend([option::MESSAGE, 1, answer]);
            reply.extend([option::SERVER, 4]);
            reply.extend(router);
        }
        if answer != Some(message::NAK) {
            if gives_address && answer.is_some() {
                reply.extend([option::LEASE, 4]);
                reply.extend(LEASE.to_be_bytes());
            }
            for (code, value) in [
                (option::MASK, Self::MASK.octets()),
                (option::ROUTER, router),
                (option::NAME_SERVER, router),
                (option::BROADCAST, Self::BROADCAST.octets()),
            ] {
                reply.extend([code, 4]);
                reply.extend(value);
            }
        }
        reply.push(option::END);
        // The shortest message that every client takes
        reply.resize(reply.len().max(300), 0);
        // To all: the guest may not have its address yet
        let to = (Ipv4Addr::BROADCAST, BOOTP_CLIENT);
        let packet = udp_packet((Self::ADDRESS, BOOTP_SERVER), to, &reply);
        let frame = self.frame(TYPE_IP, None, &packet);
        self.push(frame);
    }

    fn receive_ip(&mut self, packet: &[u8]) {
        let header = usize::from(packet.first().map_or(0, |first| first & 15)) * 4;
        if header < 20 || packet.len() < header + 8 {
            return;
        }
        let to = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
        let port = u16::from_be_bytes([packet[header + 2], packet[header + 3]]);
        let fragment = u16::from_be_bytes([packet[6], packet[7]]) & 0x3FFF != 0;
        if packet[9] == UDP && port == BOOTP_SERVER && !fragment {
            if to.is_broadcast() || to == Self::ADDRESS {
                self.receive_dhcp(&packet[header + 8..]);
            }
            return;
        }
        // What is for all or for a group stays on this network
        if to.is_broadcast() || to.is_multicast() || to == Self::BROADCAST {
            return;
        }
        self.nat.receive(packet);
    }

    /// End what goes to the local network when it is closed
    fn follow_access(&mut self) {
        let local_network = self.access.local_network();
        if self.local_network && !local_network {
            let access = self.access.get();
            self.nat.close(|to| !access.allows(IpAddr::V4(to)));
        }
        self.local_network = local_network;
    }
}

impl NetworkLink for Router {
    fn send(&mut self, frame: &[u8]) {
        if frame.len() < 14 {
            return;
        }
        let (to, from, kind) = (&frame[..6], &frame[6..12], [frame[12], frame[13]]);
        if to != Self::MAC.0 && to != MacAddress::BROADCAST.0 {
            return;
        }
        self.guest = from.try_into().ok();
        match kind {
            TYPE_ARP => self.receive_arp(&frame[14..]),
            TYPE_IP => self.receive_ip(&frame[14..]),
            _ => {}
        }
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        if let Some(frame) = self.out.pop_front() {
            return Some(frame);
        }
        let packet = self.nat.poll()?;
        Some(self.frame(TYPE_IP, self.guest, &packet))
    }

    fn advance(&mut self, ns: u64) {
        self.follow_access();
        self.nat.advance(ns);
    }
}

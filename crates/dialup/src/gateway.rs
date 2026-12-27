//! Between the caller and the internet
//!
//! The router with address translation is [`emu_nat::Nat`]. What makes it the
//! gateway of a provider is here: the web proxy takes every connection to port
//! 80, safe mode stops the others, some ports are closed, and the provider has a
//! name server of its own.

use crate::names::NameServer;
use crate::settings::SharedSettings;
use crate::web::{Web, WebServer};
use emu_nat::{Connect, Datagram, Flow, Nat, Params, Peer, Rules};
use std::io;
use std::net::{IpAddr, Ipv4Addr};

const PARAMS: Params = Params {
    // Smaller than what fits, because a large packet keeps the line busy for
    // half a second
    mtu: 1006,
    connections: 64,
    // The line is slow. What waits would look like a lost packet.
    queue: 1,
    buffers: (16_384, 8192),
    // As it was before the router could do them
    fragments: false,
};

impl Peer for Web {
    fn read(&mut self, buffer: &mut [u8]) -> io::Result<usize> {
        Web::read(self, buffer)
    }
    fn write(&mut self, data: &[u8]) -> io::Result<usize> {
        Web::write(self, data)
    }
    fn finish(&mut self) {
        Web::finish(self);
    }
}

/// Whether programs may connect to the port. Providers close those that worms
/// and senders of spam use: mail between servers, and the shared folders of
/// Windows.
fn is_open_port(port: u16) -> bool {
    !matches!(port, 25 | 135 | 137..=139 | 445)
}

/// What the provider lets through
struct Provider {
    settings: SharedSettings,
    address: Ipv4Addr,
    names: NameServer,
    web: WebServer,
}

impl Provider {
    /// Whether a program may talk to the address directly, past the web proxy
    fn may_pass(&self, flow: Flow) -> bool {
        let settings = self.settings.get();
        !settings.safe_mode
            && settings.access().allows(IpAddr::V4(flow.to))
            && (settings.local_network || is_open_port(flow.to_port))
    }
}

impl Rules for Provider {
    fn connect(&mut self, flow: Flow) -> Connect {
        let own = flow.to == self.address;
        if own && !matches!(flow.to_port, 80 | 8080) {
            return Connect::Refuse;
        }
        if own || flow.to_port == 80 {
            let name = match self.names.name_of(flow.to) {
                Some(name) => name.into(),
                None => flow.to.to_string(),
            };
            // The web proxy looks at the address itself
            let site = (!own).then_some(name);
            return Connect::Answer(Box::new(self.web.open(site)));
        }
        if self.may_pass(flow) {
            Connect::Pass
        } else {
            Connect::Refuse
        }
    }

    fn datagram(&mut self, flow: Flow, data: &[u8]) -> Datagram {
        if flow.to == self.address {
            let answer = (flow.to_port == 53).then(|| self.names.ask(data, flow.port));
            return match answer.flatten() {
                Some(answer) => Datagram::Answer(answer),
                None => Datagram::Drop,
            };
        }
        if self.may_pass(flow) {
            Datagram::Pass
        } else {
            Datagram::Drop
        }
    }

    fn poll(&mut self) -> Option<(u16, u16, Vec<u8>)> {
        let (answer, port) = self.names.poll()?;
        Some((53, port, answer))
    }
}

pub struct Gateway(Nat<Provider>);

impl Gateway {
    pub fn new(settings: SharedSettings, provider: Ipv4Addr, caller: Ipv4Addr) -> Self {
        let rules = Provider {
            address: provider,
            names: NameServer::new(settings.clone(), provider),
            web: WebServer::new(settings.clone()),
            settings,
        };
        Self(Nat::new(rules, provider, caller, PARAMS))
    }

    /// The next packet for the caller
    pub fn poll(&mut self) -> Option<Vec<u8>> {
        self.0.poll()
    }

    pub fn advance(&mut self, ns: u64) {
        self.0.advance(ns);
    }

    /// A packet from the caller
    pub fn receive(&mut self, packet: &[u8]) {
        self.0.receive(packet);
    }
}

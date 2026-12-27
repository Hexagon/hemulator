//! The rules of a plain router: everything passes, unchanged

use crate::dns::{self, Resolver};
use crate::{Access, Connect, Datagram, Flow, Rules};
use std::net::{IpAddr, Ipv4Addr, SocketAddr};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::Arc;
use std::time::{Duration, Instant};

/// How long the name servers of the host are remembered
const SERVERS_LIFETIME: Duration = Duration::from_secs(30);
const DNS: u16 = 53;

/// Whether the guest reaches this computer and its local network. It can
/// change while the machine runs.
#[derive(Debug, Clone, Default)]
pub struct SharedAccess(Arc<AtomicBool>);

impl SharedAccess {
    pub fn new(local_network: bool) -> Self {
        Self(Arc::new(AtomicBool::new(local_network)))
    }

    pub fn local_network(&self) -> bool {
        self.0.load(Ordering::Relaxed)
    }

    pub fn set_local_network(&self, on: bool) {
        self.0.store(on, Ordering::Relaxed);
    }

    pub fn get(&self) -> Access {
        if self.local_network() {
            Access::LocalNetwork
        } else {
            Access::Internet
        }
    }
}

/// Rules that let every connection through to every port. Only the address
/// decides: those of the local network are reached if [`SharedAccess`] says
/// so. Questions to the router about names go on to the name server of the
/// host as they are, whatever they ask, and the answers come back unchanged.
pub struct Open {
    access: SharedAccess,
    router: Ipv4Addr,
    /// The name servers, and when they were asked for
    servers: Option<(Vec<SocketAddr>, Instant)>,
    /// Name servers that are used in place of those of the host
    fixed_servers: Option<Vec<SocketAddr>>,
    resolver: Resolver,
}

impl Open {
    pub fn new(access: SharedAccess, router: Ipv4Addr) -> Self {
        Self {
            access,
            router,
            servers: None,
            fixed_servers: None,
            resolver: Resolver::default(),
        }
    }

    /// Ask these name servers and not those of the host
    pub fn with_name_servers(mut self, servers: Vec<SocketAddr>) -> Self {
        self.fixed_servers = Some(servers);
        self
    }

    /// The name server that questions go to. It is reached whether it is on
    /// the local network or not: the guest cannot choose it.
    fn name_server(&mut self) -> Option<SocketAddr> {
        if let Some(servers) = &self.fixed_servers {
            return servers.first().copied();
        }
        let fresh = |(_, since): &(Vec<SocketAddr>, Instant)| since.elapsed() < SERVERS_LIFETIME;
        if !self.servers.as_ref().is_some_and(fresh) {
            self.servers = Some((dns::host_servers(), Instant::now()));
        }
        let (servers, _) = self.servers.as_ref()?;
        servers.first().copied()
    }

    fn allows(&self, to: Ipv4Addr) -> bool {
        self.access.get().allows(IpAddr::V4(to))
    }
}

impl Rules for Open {
    fn connect(&mut self, flow: Flow) -> Connect {
        if flow.to == self.router {
            // Long answers about names come over TCP
            return match self.name_server() {
                Some(server) if flow.to_port == DNS => Connect::To(server),
                _ => Connect::Refuse,
            };
        }
        if self.allows(flow.to) {
            Connect::Pass
        } else {
            Connect::Refuse
        }
    }

    fn datagram(&mut self, flow: Flow, data: &[u8]) -> Datagram {
        if flow.to == self.router {
            if flow.to_port != DNS {
                return Datagram::Drop;
            }
            return match self.name_server() {
                Some(server) => Datagram::To(server),
                None => match self.resolver.ask(data, flow.port) {
                    Some(answer) => Datagram::Answer(answer),
                    None => Datagram::Drop,
                },
            };
        }
        if self.allows(flow.to) {
            Datagram::Pass
        } else {
            Datagram::Drop
        }
    }

    fn allows_ping(&mut self, to: Ipv4Addr) -> bool {
        self.allows(to)
    }

    fn poll(&mut self) -> Option<(u16, u16, Vec<u8>)> {
        let (port, answer) = self.resolver.poll()?;
        Some((DNS, port, answer))
    }
}

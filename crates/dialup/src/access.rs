//! Which computers the emulated one can reach
//!
//! Old systems have known security holes, and whatever runs in them must not
//! become a way into the network of the user. Every connection is checked here
//! by its address, also those of the web proxy, after names are looked up.

use std::net::{IpAddr, Ipv4Addr, SocketAddr, UdpSocket};

/// How far the emulated computer gets
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default)]
pub(crate) enum Access {
    /// Only addresses of the public internet
    #[default]
    Internet,
    /// Also the local network and this computer
    LocalNetwork,
}

impl Access {
    pub fn allows(self, address: IpAddr) -> bool {
        let address = match address {
            IpAddr::V4(address) => address,
            IpAddr::V6(address) => match address.to_ipv4_mapped() {
                Some(address) => address,
                // The ranges of IPv6 are not known here, and the emulated
                // systems do not need it
                None => return false,
            },
        };
        if address.is_unspecified() || address.is_broadcast() || address.is_multicast() {
            return false;
        }
        self == Access::LocalNetwork || is_public(address) && !is_own(address)
    }

    /// Whether programs may connect to the port. Providers close those that
    /// worms and senders of spam use: mail between servers, and the shared
    /// folders of Windows.
    pub fn allows_port(self, port: u16) -> bool {
        self == Access::LocalNetwork || !matches!(port, 25 | 135 | 137..=139 | 445)
    }
}

/// Whether the address is one of the internet (see the IANA registry of special
/// addresses)
fn is_public(address: Ipv4Addr) -> bool {
    let [a, b, c, _] = address.octets();
    !(address.is_private()
        || address.is_loopback()
        || address.is_link_local()
        || address.is_documentation()
        || a == 0
        || a >= 224
        // Shared by the customers of a provider
        || (a == 100 && b & 0xC0 == 64)
        || (a, b, c) == (192, 0, 0)
        || (a, b, c) == (192, 88, 99)
        // Tests of networks
        || (a == 198 && b & 0xFE == 18))
}

/// Whether this computer itself has the address, as one without a router has
fn is_own(address: Ipv4Addr) -> bool {
    // Nothing is sent: the system only chooses the address to send from, which
    // is the same one when it is its own
    let chosen = || {
        let socket = UdpSocket::bind((Ipv4Addr::UNSPECIFIED, 0)).ok()?;
        socket.connect(SocketAddr::from((address, 9))).ok()?;
        socket.local_addr().ok()
    };
    chosen().is_some_and(|own| own.ip() == IpAddr::V4(address))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_internet() {
        let allows = |access: Access, text: &str| access.allows(text.parse().unwrap());
        for address in ["1.1.1.1", "93.184.215.14", "172.32.0.1", "100.128.0.1"] {
            assert!(allows(Access::Internet, address), "{address}");
        }
        for address in [
            "127.0.0.1",
            "10.0.0.1",
            "172.16.0.1",
            "192.168.1.1",
            "169.254.169.254",
            "100.64.0.1",
            "198.18.0.1",
            "::1",
            "::ffff:192.168.1.1",
            "2001:db8::1",
        ] {
            assert!(!allows(Access::Internet, address), "{address}");
        }
        assert!(allows(Access::LocalNetwork, "192.168.1.1"));
        for address in ["0.0.0.0", "255.255.255.255", "224.0.0.1", "240.0.0.1"] {
            assert!(!allows(Access::Internet, address), "{address}");
        }
        assert!(!allows(Access::LocalNetwork, "224.0.0.1"));
        assert!(!Access::Internet.allows_port(445) && Access::Internet.allows_port(23));
        assert!(is_own(Ipv4Addr::LOCALHOST));
    }
}

//! Who comes straight in: a device in the local network, with the page of the server itself or
//! the app that it trusts.
//! A page from somewhere else that the same browser has open must not get in with it.

use std::net::{IpAddr, Ipv4Addr, Ipv6Addr};

/// `host` and `origin` are what the browser says: the address that it asked for, and the one
/// of the page that asks. A browser always has `origin` for WebSockets and for what changes
/// something. `app` is the address of a page from elsewhere that may ask too.
pub fn is_neighbor(client: IpAddr, host: &str, origin: Option<&str>, app: Option<&str>) -> bool {
    let is_ours = match origin {
        // The app on a TV. No page from the internet has this: one without an address of its
        // own says `null`.
        Some("file://") => true,
        Some(_) if origin == app => true,
        Some(origin) => origin
            .split_once("://")
            .is_some_and(|(_, from)| from == host),
        None => true,
    };
    is_local(client) && is_local_name(host) && is_ours
}

fn is_local(address: IpAddr) -> bool {
    match address {
        IpAddr::V4(v4) => v4.is_loopback() || v4.is_private() || v4.is_link_local(),
        IpAddr::V6(v6) => match v6.to_ipv4_mapped() {
            Some(v4) => is_local(v4.into()),
            None => v6.is_loopback() || v6.is_unique_local() || v6.is_unicast_link_local(),
        },
    }
}

/// Not a name from the internet. Its owner can let it lead to this server, and then the
/// browser takes a page of theirs for one of the server.
fn is_local_name(host: &str) -> bool {
    let name = match host.rsplit_once(':') {
        Some((name, port)) if port.bytes().all(|digit| digit.is_ascii_digit()) => name,
        _ => host,
    };
    if let Some(v6) = name.strip_prefix('[').and_then(|v6| v6.strip_suffix(']')) {
        return v6.parse::<Ipv6Addr>().is_ok();
    }
    let ending = name.rsplit_once('.').map(|(_, ending)| ending);
    let is_kept_local = |ending| ["local", "lan", "home", "internal"].contains(&ending);
    !name.is_empty() && (name.parse::<Ipv4Addr>().is_ok() || ending.is_none_or(is_kept_local))
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn only_the_page_of_the_server_from_the_local_network_gets_in() {
        let comes_in = |client: &str, host: &str, origin: Option<&str>| {
            is_neighbor(client.parse().unwrap(), host, origin, None)
        };
        let here = "192.168.1.20:8640";
        let page = Some("http://192.168.1.20:8640");
        for client in [
            "192.168.1.30",
            "10.0.0.2",
            "127.0.0.1",
            "::1",
            "::ffff:172.16.0.1",
        ] {
            assert!(comes_in(client, here, page), "{client}");
        }
        for client in ["8.8.8.8", "172.32.0.1", "2001:db8::1", "::ffff:8.8.8.8"] {
            assert!(!comes_in(client, here, page), "{client}");
        }

        let me = "192.168.1.30";
        assert!(comes_in(me, here, None));
        for origin in [
            "https://example.com",
            "null",
            "file://example.com",
            "file",
            "http://192.168.1.20:80",
            "",
        ] {
            assert!(!comes_in(me, here, Some(origin)), "{origin}");
        }
        assert!(comes_in(me, here, Some("file://")));
        let app = Some("https://app.example");
        let me_too = me.parse().unwrap();
        assert!(is_neighbor(me_too, here, app, app));
        assert!(!is_neighbor(me_too, here, Some("http://app.example"), app));

        for host in ["localhost:8640", "attic", "attic.local:8640", "[::1]:8640"] {
            assert!(
                comes_in(me, host, Some(&format!("http://{host}"))),
                "{host}"
            );
        }
        for host in [
            "example.com:8640",
            "192.168.1.20.example.com",
            "",
            ":8640",
            "[x]",
        ] {
            assert!(
                !comes_in(me, host, Some(&format!("http://{host}"))),
                "{host}"
            );
        }
    }
}

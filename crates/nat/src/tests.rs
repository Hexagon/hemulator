//! A guest with a network card on the router

use crate::dns::tests::query;
use crate::fragments::Fragments;
use crate::{checksum, udp_packet, Connect, Datagram, Flow, Open, Packets, Router, Rules};
use crate::{SharedAccess, PROTOCOL_ICMP};
use emu_core::net::{MacAddress, NetworkLink};
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::time::Instant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::io::{Read, Write};
use std::net::{Ipv4Addr, SocketAddr, TcpListener, UdpSocket};

const MAC: MacAddress = MacAddress([2, 0x48, 0x4D, 9, 9, 9]);
const TCP: u8 = 6;

struct Guest {
    router: Router,
    access: SharedAccess,
    packets: Packets,
    interface: Interface,
    sockets: SocketSet<'static>,
    time_ms: u64,
    /// Frames from the router that are not TCP
    frames: Vec<Vec<u8>>,
}

impl Guest {
    fn new(local_network: bool, name_servers: Vec<SocketAddr>) -> Self {
        let access = SharedAccess::new(local_network);
        let mut packets = Packets::new(1500, 16);
        let config = Config::new(HardwareAddress::Ip);
        let mut interface = Interface::new(config, &mut packets, Instant::ZERO);
        let own = IpCidr::new(IpAddress::Ipv4(Router::GUEST), 24);
        interface.update_ip_addrs(|addresses| addresses.push(own).unwrap());
        let routes = interface.routes_mut();
        routes.add_default_ipv4_route(Router::ADDRESS).unwrap();
        Self {
            router: Router::with_name_servers(access.clone(), name_servers),
            access,
            packets,
            interface,
            sockets: SocketSet::new(Vec::new()),
            time_ms: 0,
            frames: Vec::new(),
        }
    }

    /// With the local network open, as the tests need to reach their servers
    fn open() -> Self {
        Self::new(true, Vec::new())
    }

    fn send(&mut self, to: MacAddress, kind: [u8; 2], content: &[u8]) {
        let frame = [&to.0[..], &MAC.0, &kind, content].concat();
        self.router.send(&frame);
    }

    fn send_ip(&mut self, packet: &[u8]) {
        self.send(Router::MAC, [8, 0], packet);
    }

    fn step(&mut self) {
        self.time_ms += 1;
        let now = Instant::from_millis(self.time_ms as i64);
        self.interface
            .poll(now, &mut self.packets, &mut self.sockets);
        while let Some(packet) = self.packets.output.pop_front() {
            self.send_ip(&packet);
        }
        self.router.advance(1_000_000);
        while let Some(frame) = self.router.receive() {
            assert_eq!(frame[6..12], Router::MAC.0);
            assert!(frame.len() <= 1514);
            if frame[12..14] == [8, 0] && frame[14 + 9] == TCP {
                self.packets.input.push_back(frame[14..].to_vec());
            } else {
                self.frames.push(frame);
            }
        }
    }

    /// Let at most `ms` pass. The other threads get time too.
    fn run_until(&mut self, ms: u64, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..ms {
            self.step();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_micros(50));
        }
        panic!("it takes too long");
    }

    /// The next frame from the router that is not TCP
    fn frame(&mut self) -> Vec<u8> {
        self.run_until(3000, |guest| !guest.frames.is_empty());
        self.frames.remove(0)
    }

    fn open_tcp(&mut self, to: Ipv4Addr, port: u16) -> SocketHandle {
        let buffer = || SocketBuffer::new(vec![0; 65_535]);
        let mut socket = Socket::new(buffer(), buffer());
        let own = 1024 + self.time_ms as u16;
        let context = self.interface.context();
        socket
            .connect(context, (IpAddress::Ipv4(to), port), own)
            .unwrap();
        self.sockets.add(socket)
    }

    fn socket(&mut self, handle: SocketHandle) -> &mut Socket<'static> {
        self.sockets.get_mut(handle)
    }

    /// Send `request`, and read until the other end closes
    fn exchange(&mut self, to: Ipv4Addr, port: u16, request: &[u8]) -> Vec<u8> {
        let handle = self.open_tcp(to, port);
        self.run_until(5000, |guest| guest.socket(handle).can_send());
        self.socket(handle).send_slice(request).unwrap();
        let mut answer = Vec::new();
        for _ in 0..60_000 {
            self.step();
            std::thread::sleep(std::time::Duration::from_micros(20));
            let socket = self.socket(handle);
            while socket.can_recv() {
                let read = socket.recv(|data| (data.len(), data.to_vec()));
                answer.extend(read.unwrap());
            }
            if !socket.may_recv() {
                socket.close();
                break;
            }
        }
        self.run_until(5000, |guest| {
            matches!(
                guest.socket(handle).state(),
                State::Closed | State::TimeWait
            )
        });
        answer
    }

    /// Whether a connection to the address is refused
    fn is_refused(&mut self, to: Ipv4Addr, port: u16) -> bool {
        let handle = self.open_tcp(to, port);
        self.run_until(3000, |guest| guest.socket(handle).state() != State::SynSent);
        self.socket(handle).state() == State::Closed
    }
}

/// The content of a UDP packet in a frame
fn udp_content(frame: &[u8]) -> &[u8] {
    &frame[14 + 28..]
}

/// A server that sends `content` to who sends it five bytes
fn serve(content: Vec<u8>) -> (u16, std::thread::JoinHandle<[u8; 5]>) {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 5];
        stream.read_exact(&mut request).unwrap();
        stream.write_all(&content).unwrap();
        request
    });
    (port, server)
}

#[test]
fn the_guest_gets_its_address() {
    let mut guest = Guest::open();
    let mut discover = vec![0; 240];
    discover[..4].copy_from_slice(&[1, 1, 6, 0]);
    discover[4..8].copy_from_slice(&[0xDE, 0xAD, 0xBE, 0xEF]);
    discover[28..34].copy_from_slice(&MAC.0);
    discover[236..240].copy_from_slice(&[99, 130, 83, 99]);
    let message = |kind: u8, options: &[u8]| {
        let message = [&discover[..], &[53, 1, kind], options, &[255]].concat();
        let from = (Ipv4Addr::UNSPECIFIED, 68);
        udp_packet(from, (Ipv4Addr::BROADCAST, 67), &message)
    };
    let option = |reply: &[u8], code: u8| {
        let mut options = &reply[240..];
        while options[0] != 255 {
            let (value, rest) = options[2..].split_at(usize::from(options[1]));
            if options[0] == code {
                return Some(value.to_vec());
            }
            options = rest;
        }
        None
    };

    guest.send(MacAddress::BROADCAST, [8, 0], &message(1, &[55, 2, 1, 3]));
    let frame = guest.frame();
    assert_eq!(frame[..6], MacAddress::BROADCAST.0);
    assert_eq!(frame[14 + 12..14 + 20], [10, 56, 1, 1, 255, 255, 255, 255]);
    assert_eq!(frame[14 + 20..14 + 24], [0, 67, 0, 68]);
    let offer = udp_content(&frame);
    assert!(offer.len() >= 300);
    assert_eq!(offer[..8], [2, 1, 6, 0, 0xDE, 0xAD, 0xBE, 0xEF]);
    assert_eq!(offer[16..20], Router::GUEST.octets());
    assert_eq!(offer[28..34], MAC.0);
    assert_eq!(option(offer, 53), Some(vec![2]));
    for (code, value) in [
        (1, [255, 255, 255, 0]),
        (3, [10, 56, 1, 1]),
        (6, [10, 56, 1, 1]),
    ] {
        assert_eq!(option(offer, code), Some(value.to_vec()), "option {code}");
    }
    assert_eq!(option(offer, 51), Some(vec![0, 1, 0x51, 0x80]));

    let request = message(3, &[50, 4, 10, 56, 1, 2, 54, 4, 10, 56, 1, 1]);
    guest.send(MacAddress::BROADCAST, [8, 0], &request);
    let frame = guest.frame();
    assert_eq!(option(udp_content(&frame), 53), Some(vec![5]));
    assert_eq!(udp_content(&frame)[16..20], Router::GUEST.octets());

    // Another address than the one that is given
    let request = message(3, &[50, 4, 192, 168, 0, 7]);
    guest.send(MacAddress::BROADCAST, [8, 0], &request);
    let frame = guest.frame();
    assert_eq!(option(udp_content(&frame), 53), Some(vec![6]));
    assert_eq!(udp_content(&frame)[16..20], [0; 4]);

    // A guest with a fixed address asks about the rest
    guest.send(MacAddress::BROADCAST, [8, 0], &message(8, &[]));
    let frame = guest.frame();
    let ack = udp_content(&frame);
    assert_eq!((option(ack, 53), option(ack, 51)), (Some(vec![5]), None));
    assert_eq!(ack[16..20], [0; 4]);
    assert_eq!(option(ack, 6), Some(vec![10, 56, 1, 1]));
}

#[test]
fn the_router_has_every_address_but_that_of_the_guest() {
    let mut guest = Guest::open();
    let ask = |from: [u8; 4], about: [u8; 4]| {
        let head = [0, 1, 8, 0, 6, 4, 0, 1];
        [&head[..], &MAC.0, &from, &[0; 6], &about].concat()
    };
    let own = Router::GUEST.octets();
    for about in [[10, 56, 1, 1], [10, 56, 1, 77]] {
        guest.send(MacAddress::BROADCAST, [8, 6], &ask(own, about));
        let frame = guest.frame();
        assert_eq!(frame[..14], [&MAC.0[..], &Router::MAC.0, &[8, 6]].concat());
        let reply = [
            &[0, 1, 8, 0, 6, 4, 0, 2],
            &Router::MAC.0[..],
            &about,
            &MAC.0,
            &own,
        ];
        assert_eq!(frame[14..], reply.concat());
    }
    // Its own address, before and after it has it
    guest.send(MacAddress::BROADCAST, [8, 6], &ask([0; 4], own));
    guest.send(MacAddress::BROADCAST, [8, 6], &ask(own, own));
    // Not a question, and a frame for another card
    let mut answer = ask(own, [10, 56, 1, 1]);
    answer[7] = 2;
    guest.send(MacAddress::BROADCAST, [8, 6], &answer);
    guest.send(
        MacAddress([2, 0, 0, 0, 0, 1]),
        [8, 6],
        &ask(own, [10, 56, 1, 1]),
    );
    for _ in 0..20 {
        guest.step();
    }
    assert!(guest.frames.is_empty());
}

#[test]
fn a_download_comes_through_whole() {
    let content: Vec<u8> = (0..300_000u32)
        .map(|i| (i.wrapping_mul(i) >> 7) as u8)
        .collect();
    let (port, server) = serve(content.clone());
    let mut guest = Guest::open();
    let answer = guest.exchange(Ipv4Addr::LOCALHOST, port, b"hello");
    assert_eq!(answer.len(), content.len());
    assert!(answer == content);
    assert_eq!(&server.join().unwrap(), b"hello");
}

#[test]
fn every_port_is_open_and_only_the_address_decides() {
    let router = Router::ADDRESS;
    let internet = Ipv4Addr::new(93, 184, 215, 14);
    let local = Ipv4Addr::new(192, 168, 1, 10);
    let flow = |to, to_port| Flow {
        port: 1025,
        to,
        to_port,
    };
    let access = SharedAccess::default();
    assert!(!access.local_network(), "closed in a new machine");
    let mut rules = Open::new(access.clone(), router).with_name_servers(Vec::new());
    for port in [21, 25, 80, 135, 139, 443, 445, 6667, 65_535] {
        assert!(matches!(rules.connect(flow(internet, port)), Connect::Pass));
        assert!(matches!(
            rules.datagram(flow(internet, port), b""),
            Datagram::Pass
        ));
        assert!(matches!(rules.connect(flow(local, port)), Connect::Refuse));
        assert!(matches!(
            rules.datagram(flow(local, port), b""),
            Datagram::Drop
        ));
    }
    assert!(rules.allows_ping(internet) && !rules.allows_ping(local));
    assert!(!rules.allows_ping(Ipv4Addr::LOCALHOST));
    access.set_local_network(true);
    assert!(matches!(rules.connect(flow(local, 445)), Connect::Pass));
    assert!(matches!(
        rules.datagram(flow(local, 137), b""),
        Datagram::Pass
    ));
    assert!(rules.allows_ping(local));
    // The router itself only answers about names
    assert!(matches!(rules.connect(flow(router, 80)), Connect::Refuse));
    assert!(matches!(
        rules.datagram(flow(router, 137), b""),
        Datagram::Drop
    ));
}

#[test]
fn the_local_network_opens_and_closes_while_the_machine_runs() {
    let (port, server) = serve(b"welcome".to_vec());
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let second = listener.local_addr().unwrap().port();
    let mut guest = Guest::new(false, Vec::new());
    assert!(guest.is_refused(Ipv4Addr::LOCALHOST, port));
    assert!(guest.is_refused(Ipv4Addr::new(192, 168, 1, 1), 80));

    guest.access.set_local_network(true);
    let held = guest.open_tcp(Ipv4Addr::LOCALHOST, second);
    guest.run_until(3000, |guest| {
        guest.socket(held).state() == State::Established
    });
    let answer = guest.exchange(Ipv4Addr::LOCALHOST, port, b"hello");
    assert_eq!(answer, b"welcome");
    server.join().unwrap();

    // Closing it also ends what is open
    guest.access.set_local_network(false);
    guest.run_until(3000, |guest| guest.socket(held).state() == State::Closed);
    assert!(guest.is_refused(Ipv4Addr::LOCALHOST, second));
}

#[test]
fn questions_about_names_reach_the_name_server_unchanged() {
    // A name server that answers with the question and something of its own,
    // with the same port number for UDP and TCP. The system chooses one that
    // is free for the first of them. Windows can keep a hundred ports in a
    // row from the other one, so each of them is the first in turn.
    let (over_udp, address, over_tcp) = (0..1000)
        .find_map(|n| {
            let any = SocketAddr::from((Ipv4Addr::LOCALHOST, 0));
            if n % 2 == 0 {
                let over_tcp = TcpListener::bind(any).ok()?;
                let address = over_tcp.local_addr().ok()?;
                Some((UdpSocket::bind(address).ok()?, address, over_tcp))
            } else {
                let over_udp = UdpSocket::bind(any).ok()?;
                let address = over_udp.local_addr().ok()?;
                Some((over_udp, address, TcpListener::bind(address).ok()?))
            }
        })
        .expect("a port that is free for UDP and TCP");
    // The local network is closed: the name server is reached all the same
    let mut guest = Guest::new(false, vec![address]);

    // A question for a text record, which the router knows nothing about
    let question = query("_service._tcp.example.org", 16);
    let from = (Router::GUEST, 3000);
    guest.send_ip(&udp_packet(from, (Router::ADDRESS, 53), &question));
    // The whole datagram has to fit: Windows refuses to look at a part of one
    guest.run_until(1000, |_| over_udp.peek_from(&mut [0; 5000]).is_ok());
    let mut buffer = [0; 600];
    let (length, back) = over_udp.recv_from(&mut buffer).unwrap();
    assert_eq!(buffer[..length], question[..]);
    let answer = [&question[..], b"\xC0\x0C\x00\x10 any bytes at all"].concat();
    over_udp.send_to(&answer, back).unwrap();
    let frame = guest.frame();
    assert_eq!(udp_content(&frame), answer);
    assert_eq!(frame[14 + 12..14 + 16], Router::ADDRESS.octets());
    assert_eq!(frame[14 + 20..14 + 24], [0, 53, 0x0B, 0xB8]);

    // Long answers are asked for over TCP
    let server = std::thread::spawn(move || {
        let (mut stream, _) = over_tcp.accept().unwrap();
        let mut request = [0; 5];
        stream.read_exact(&mut request).unwrap();
        stream.write_all(b"a long answer").unwrap();
        request
    });
    let answer = guest.exchange(Router::ADDRESS, 53, b"hello");
    assert_eq!(answer, b"a long answer");
    assert_eq!(&server.join().unwrap(), b"hello");
}

#[test]
fn without_a_name_server_the_host_looks_names_up() {
    let mut guest = Guest::new(false, Vec::new());
    let from = (Router::GUEST, 3000);
    let question = query("localhost", 1);
    guest.send_ip(&udp_packet(from, (Router::ADDRESS, 53), &question));
    let frame = guest.frame();
    let answer = udp_content(&frame);
    assert_eq!(answer[..2], question[..2]);
    assert_eq!(answer[answer.len() - 4..], [127, 0, 0, 1]);
}

#[test]
fn udp_passes_also_in_fragments() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = (Ipv4Addr::LOCALHOST, server.local_addr().unwrap().port());
    let from = (Router::GUEST, 2000);
    let mut guest = Guest::open();
    let mut fragments = Fragments::default();
    let content: Vec<u8> = (0..4000u32).map(|i| (i * 3) as u8).collect();
    let packet = udp_packet(from, to, &content);
    let mut parts = fragments.split(&packet, 1500);
    assert_eq!(parts.len(), 3);
    parts.reverse();
    for part in &parts {
        guest.send_ip(part);
    }
    guest.run_until(1000, |_| server.peek_from(&mut [0; 5000]).is_ok());
    let mut buffer = vec![0; 5000];
    let (length, back) = server.recv_from(&mut buffer).unwrap();
    assert_eq!(buffer[..length], content[..]);

    // The answer is too long for one frame as well
    let answer: Vec<u8> = content.iter().map(|byte| !byte).collect();
    server.send_to(&answer, back).unwrap();
    let mut whole = None;
    while whole.is_none() {
        let frame = guest.frame();
        assert_eq!(checksum(&[&frame[14..34]]), 0);
        whole = fragments.add(&frame[14..], 20);
    }
    let whole = whole.unwrap();
    assert_eq!(whole[12..16], [127, 0, 0, 1]);
    assert_eq!(whole[28..], answer[..]);

    // A short one is not cut
    server.send_to(b"short", back).unwrap();
    assert_eq!(udp_content(&guest.frame()), b"short");
}

/// An echo request in an IP packet
fn ping(to: Ipv4Addr, sequence: u8) -> Vec<u8> {
    let mut request = vec![8, 0, 0, 0, 0x12, 0x34, 0, sequence];
    request.extend(b"abcdefghijklmnopqrstuvwabcdefghi");
    let sum = checksum(&[&request]);
    request[2..4].copy_from_slice(&sum.to_be_bytes());
    crate::ip_packet(PROTOCOL_ICMP, Router::GUEST, to, &request)
}

#[test]
fn the_router_answers_a_ping() {
    let mut guest = Guest::new(false, Vec::new());
    let request = ping(Router::ADDRESS, 1);
    guest.send_ip(&request);
    let frame = guest.frame();
    let reply = &frame[14..];
    assert_eq!(reply[12..20], [10, 56, 1, 1, 10, 56, 1, 2]);
    assert_eq!(reply[20], 0);
    assert_eq!(reply[24..], request[24..]);
    assert_eq!(checksum(&[&reply[20..]]), 0);
}

/// Only where the host lets programs ping, which is up to its settings
#[cfg(unix)]
#[test]
fn a_ping_of_another_computer_passes() {
    use socket2::{Domain, Protocol, Socket, Type};
    if Socket::new(Domain::IPV4, Type::DGRAM, Some(Protocol::ICMPV4)).is_err() {
        eprintln!("This host has no sockets for ping without special rights: not tested");
        return;
    }
    let mut guest = Guest::open();
    for sequence in 1..3 {
        let request = ping(Ipv4Addr::LOCALHOST, sequence);
        guest.send_ip(&request);
        let frame = guest.frame();
        let reply = &frame[14..];
        assert_eq!(reply[12..20], [127, 0, 0, 1, 10, 56, 1, 2]);
        assert_eq!(reply[20], 0);
        // With the identifier of the guest, whatever the host used
        assert_eq!(reply[24..], request[24..]);
        assert_eq!(checksum(&[&reply[20..]]), 0);
    }
    // Not with the local network closed
    guest.access.set_local_network(false);
    guest.send_ip(&ping(Ipv4Addr::LOCALHOST, 3));
    for _ in 0..50 {
        guest.step();
    }
    assert!(guest.frames.is_empty());
}

#[test]
fn what_is_for_all_stays_on_the_network_of_the_guest() {
    let mut guest = Guest::open();
    let from = (Router::GUEST, 137);
    for to in [
        Ipv4Addr::BROADCAST,
        Ipv4Addr::new(10, 56, 1, 255),
        Ipv4Addr::new(224, 0, 0, 251),
    ] {
        guest.send(
            MacAddress::BROADCAST,
            [8, 0],
            &udp_packet(from, (to, 137), b"who"),
        );
    }
    // Other protocols than IP and ARP
    guest.send(MacAddress::BROADCAST, [0x81, 0x37], &[0; 50]);
    guest.send(Router::MAC, [0x86, 0xDD], &[0x60; 50]);
    guest.router.send(&[0; 5]);
    for _ in 0..20 {
        guest.step();
    }
    assert!(guest.frames.is_empty());
}

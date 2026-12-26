//! A computer that calls the provider and uses the internet

use super::*;
use crate::gateway::{udp_packet, Packets};
use crate::names::tests::query;
use crate::ppp::tests::Caller;
use smoltcp::iface::{Config, Interface, SocketHandle, SocketSet};
use smoltcp::socket::tcp::{Socket, SocketBuffer, State};
use smoltcp::time::Instant;
use smoltcp::wire::{HardwareAddress, IpAddress, IpCidr};
use std::io::{Read, Write};
use std::net::{TcpListener, UdpSocket};

/// Everything can be reached, and nothing is changed
pub const OPEN: Settings = Settings {
    safe_mode: false,
    https_helper: false,
    small_pictures: false,
    simple_pages: false,
    local_network: true,
};

/// Bytes per second of the line
const SPEED: u64 = 5000;

struct Computer {
    provider: Provider,
    caller: Caller,
    packets: Packets,
    interface: Interface,
    sockets: SocketSet<'static>,
    time_ms: u64,
    /// Bytes that came over the line
    received: u64,
}

impl Computer {
    fn call(settings: Settings) -> Self {
        let mut packets = Packets::default();
        let config = Config::new(HardwareAddress::Ip);
        let mut interface = Interface::new(config, &mut packets, Instant::ZERO);
        let own = IpCidr::new(IpAddress::Ipv4(ACCOUNT.caller), 24);
        interface.update_ip_addrs(|addresses| addresses.push(own).unwrap());
        let route = interface.routes_mut();
        route.add_default_ipv4_route(ACCOUNT.provider).unwrap();
        let mut provider = Provider::new(SharedSettings::new(settings));
        assert_eq!(provider.dial("5550156"), Answer::Modem);
        provider.connect();
        let mut computer = Self {
            provider,
            caller: Caller::new(PASSWORD.as_bytes(), false),
            packets,
            interface,
            sockets: SocketSet::new(Vec::new()),
            time_ms: 0,
            received: 0,
        };
        computer.run_until(10_000, |computer| {
            computer.caller.connected && computer.provider.is_online()
        });
        computer
    }

    fn step(&mut self) {
        self.time_ms += 1;
        let now = Instant::from_millis(self.time_ms as i64);
        self.interface
            .poll(now, &mut self.packets, &mut self.sockets);
        while let Some(packet) = self.packets.output.pop_front() {
            self.caller.send_ip(&packet);
        }
        self.provider.advance(1_000_000);
        for _ in 0..SPEED / 1000 {
            if let Some(byte) = self.caller.out.pop_front() {
                self.provider.receive(byte);
            }
            if let Some(byte) = self.provider.poll() {
                self.received += 1;
                self.caller.receive(byte);
            }
        }
        self.packets.input.extend(self.caller.packets.drain(..));
    }

    /// Let at most `ms` pass on the line. The other threads get time too.
    fn run_until(&mut self, ms: u64, done: impl Fn(&mut Self) -> bool) {
        for _ in 0..ms {
            self.step();
            if done(self) {
                return;
            }
            std::thread::sleep(std::time::Duration::from_micros(20));
        }
        panic!("it takes too long");
    }

    fn open(&mut self, to: Ipv4Addr, port: u16) -> SocketHandle {
        let buffer = || SocketBuffer::new(vec![0; 8192]);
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
        let handle = self.open(to, port);
        self.run_until(5000, |c| c.socket(handle).can_send());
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
        self.run_until(5000, |c| {
            matches!(c.socket(handle).state(), State::Closed | State::TimeWait)
        });
        answer
    }
}

#[test]
fn a_download_comes_through_whole_at_the_speed_of_the_line() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let content: Vec<u8> = (0..40_000u32).map(|i| ((i * i) >> 7) as u8).collect();
    let sent = content.clone();
    let server = std::thread::spawn(move || {
        let (mut stream, _) = listener.accept().unwrap();
        let mut request = [0; 5];
        stream.read_exact(&mut request).unwrap();
        stream.write_all(&sent).unwrap();
        request
    });
    let mut computer = Computer::call(OPEN);
    let (begin, before) = (computer.time_ms, computer.received);
    let answer = computer.exchange(Ipv4Addr::LOCALHOST, port, b"hello");
    assert_eq!(answer.len(), content.len());
    assert!(answer == content);
    assert_eq!(&server.join().unwrap(), b"hello");
    let seconds = (computer.time_ms - begin) as f64 / 1000.0;
    assert!((8.0..13.0).contains(&seconds), "{seconds} s");
    // Little is sent twice
    let received = computer.received - before;
    assert!(received < 47_000, "{received} bytes for 40,000");
}

#[test]
fn web_pages_come_from_the_proxy() {
    let mut computer = Computer::call(Settings::default());
    let page = computer.exchange(ACCOUNT.provider, 80, b"GET / HTTP/1.0\r\n\r\n");
    let page = String::from_utf8(page).unwrap();
    assert!(page.starts_with("HTTP/1.0 200 OK\r\n"));
    assert!(page.ends_with("</html>\n"));
}

#[test]
fn closed_doors() {
    let listener = TcpListener::bind("127.0.0.1:0").unwrap();
    let port = listener.local_addr().unwrap().port();
    let internet = Settings {
        safe_mode: false,
        ..Settings::default()
    };
    let web_only = Settings {
        safe_mode: true,
        ..OPEN
    };
    for (settings, address, port) in [
        (internet, Ipv4Addr::LOCALHOST, port),
        (internet, Ipv4Addr::new(192, 168, 1, 1), 443),
        (internet, Ipv4Addr::new(93, 184, 215, 14), 25),
        (internet, ACCOUNT.provider, 23),
        (web_only, Ipv4Addr::LOCALHOST, port),
    ] {
        let mut computer = Computer::call(settings);
        let handle = computer.open(address, port);
        assert_eq!(computer.socket(handle).state(), State::SynSent);
        computer.run_until(1000, |c| c.socket(handle).state() == State::Closed);
    }
    listener.set_nonblocking(true).unwrap();
    assert!(listener.accept().is_err());
}

#[test]
fn names_and_udp() {
    let server = UdpSocket::bind("127.0.0.1:0").unwrap();
    let to = (Ipv4Addr::LOCALHOST, server.local_addr().unwrap().port());
    let from = (ACCOUNT.caller, 2000);
    let content = |packet: &[u8]| packet[28..].to_vec();

    let mut computer = Computer::call(OPEN);
    let question = query("hemulator", 1);
    computer
        .caller
        .send_ip(&udp_packet(from, (ACCOUNT.provider, 53), &question));
    computer.run_until(1000, |c| !c.packets.input.is_empty());
    let answer = content(&computer.packets.input.pop_front().unwrap());
    assert_eq!(answer[answer.len() - 4..], ACCOUNT.provider.octets());

    computer.caller.send_ip(&udp_packet(from, to, b"ping"));
    for _ in 0..100 {
        computer.step();
    }
    let mut buffer = [0; 10];
    let (length, back) = server.recv_from(&mut buffer).unwrap();
    assert_eq!(&buffer[..length], b"ping");
    server.send_to(b"pong", back).unwrap();
    computer.run_until(1000, |c| !c.packets.input.is_empty());
    let answer = computer.packets.input.pop_front().unwrap();
    assert_eq!(content(&answer), b"pong");
    assert_eq!(answer[12..16], [127, 0, 0, 1]);
}

#[test]
fn the_text_dialog() {
    fn read(provider: &mut Provider) -> String {
        std::iter::from_fn(|| provider.poll().map(char::from)).collect()
    }
    fn write(provider: &mut Provider, text: &str) -> String {
        for byte in text.bytes() {
            provider.receive(byte);
        }
        read(provider)
    }
    let mut provider = Provider::new(SharedSettings::default());
    provider.connect();
    provider.advance(2 * SECOND);
    assert!(read(&mut provider).ends_with("\r\nUsername: "));
    assert_eq!(
        write(&mut provider, "hx\x08e\r"),
        "hx\x08 \x08e\r\nPassword: "
    );
    assert!(write(&mut provider, "x\r").contains("incorrect"));
    let answer = write(&mut provider, "hemulator\rhemulator\r");
    assert!(answer.ends_with("\r\nhemulator> "), "{answer}");
    assert!(write(&mut provider, "slip\r").ends_with("exit\r\nhemulator> "));
    let answer = write(&mut provider, "ppp\r");
    assert!(answer.ends_with("\r\nStarting PPP\r\n"), "{answer}");
    provider.advance(1);
    assert!(read(&mut provider).starts_with("~\u{FF}}#"), "PPP begins");

    provider.connect();
    provider.advance(2 * SECOND);
    for _ in 0..3 {
        assert!(provider.connected());
        write(&mut provider, "a\rb\r");
    }
    assert!(!provider.connected());
}

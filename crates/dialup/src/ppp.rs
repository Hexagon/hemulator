//! The provider's end of a PPP connection: frames on an asynchronous line, the
//! link and its options (LCP), who is calling (PAP or CHAP with MD5) and the
//! addresses (IPCP).
//!
//! # References
//! - RFC 1661 (PPP), RFC 1662 (HDLC-like framing), RFC 1332 (IPCP), RFC 1334
//!   (PAP), RFC 1994 (CHAP), RFC 1877 (name servers)

use md5::{Digest, Md5};
use std::collections::VecDeque;
use std::net::Ipv4Addr;

const FLAG: u8 = 0x7E;
const ESCAPE: u8 = 0x7D;
/// Largest packet that is received
const MRU: usize = 1500;
/// Between two tries to agree on something
const RETRY_NS: u64 = 3_000_000_000;
/// Tries before the caller is thought to be gone
const TRIES: u32 = 20;

mod protocol {
    pub const IP: u16 = 0x0021;
    pub const IPCP: u16 = 0x8021;
    pub const LCP: u16 = 0xC021;
    pub const PAP: u16 = 0xC023;
    pub const CHAP: u16 = 0xC223;
}

mod code {
    pub const CONFIGURE_REQUEST: u8 = 1;
    pub const CONFIGURE_ACK: u8 = 2;
    pub const CONFIGURE_NAK: u8 = 3;
    pub const CONFIGURE_REJECT: u8 = 4;
    pub const TERMINATE_REQUEST: u8 = 5;
    pub const TERMINATE_ACK: u8 = 6;
    pub const CODE_REJECT: u8 = 7;
    pub const PROTOCOL_REJECT: u8 = 8;
    pub const ECHO_REQUEST: u8 = 9;
    pub const ECHO_REPLY: u8 = 10;
    pub const DISCARD_REQUEST: u8 = 11;
}

/// Add a byte to the frame check sequence
fn fcs(fcs: u16, byte: u8) -> u16 {
    let mut v = (fcs ^ u16::from(byte)) & 0xFF;
    for _ in 0..8 {
        v = if v & 1 != 0 { v >> 1 ^ 0x8408 } else { v >> 1 };
    }
    fcs >> 8 ^ v
}

/// Put a frame on the line. Control characters with their bit in `escaped` and
/// the two special ones get an escape in front.
fn write_frame(out: &mut VecDeque<u8>, protocol: u16, data: &[u8], escaped: u32) {
    let head = [0xFF, 0x03, (protocol >> 8) as u8, protocol as u8];
    let bytes = || head.iter().chain(data).copied();
    let check = !bytes().fold(0xFFFF, fcs);
    out.push_back(FLAG);
    for byte in bytes().chain(check.to_le_bytes()) {
        let control = byte < 0x20 && escaped >> byte & 1 != 0;
        if control || byte == FLAG || byte == ESCAPE {
            out.extend([ESCAPE, byte ^ 0x20]);
        } else {
            out.push_back(byte);
        }
    }
    out.push_back(FLAG);
}

/// Finds the frames in what comes over the line
#[derive(Debug, Default)]
struct Deframer {
    frame: Vec<u8>,
    escaped: bool,
}

impl Deframer {
    /// Protocol and data of the frame that `byte` ends
    fn receive(&mut self, byte: u8) -> Option<(u16, Vec<u8>)> {
        match byte {
            FLAG => {
                let escaped = std::mem::take(&mut self.escaped);
                let frame = std::mem::take(&mut self.frame);
                let good = !escaped && frame.iter().copied().fold(0xFFFF, fcs) == 0xF0B8;
                if !good {
                    return None;
                }
                let mut data = &frame[..frame.len() - 2];
                // Both parts can be shortened, see the options of LCP
                data = data.strip_prefix(&[0xFF, 0x03]).unwrap_or(data);
                let (&first, rest) = data.split_first()?;
                if first & 1 != 0 {
                    return Some((first.into(), rest.to_vec()));
                }
                let (&second, rest) = rest.split_first()?;
                Some((u16::from_be_bytes([first, second]), rest.to_vec()))
            }
            ESCAPE => {
                self.escaped = true;
                None
            }
            _ => {
                let byte = if std::mem::take(&mut self.escaped) {
                    byte ^ 0x20
                } else {
                    byte
                };
                // Too long is as wrong as a bad check sequence
                if self.frame.len() < MRU + 100 {
                    self.frame.push(byte);
                }
                None
            }
        }
    }
}

/// Code, identifier and data of a control packet
fn control(data: &[u8]) -> Option<(u8, u8, &[u8])> {
    let &[code, id, high, low, ..] = data else {
        return None;
    };
    let length = usize::from(u16::from_be_bytes([high, low]));
    Some((code, id, data.get(4..length)?))
}

/// The options of a configure packet, each with its two bytes of header
fn options(mut data: &[u8]) -> Vec<&[u8]> {
    let mut options = Vec::new();
    while let [_, length, ..] = *data {
        let length = usize::from(length);
        if length < 2 || length > data.len() {
            break;
        }
        let (option, rest) = data.split_at(length);
        options.push(option);
        data = rest;
    }
    options
}

/// How far the two sides of a control protocol have come
#[derive(Debug, Default)]
struct Negotiation {
    /// The caller has accepted what is asked for here
    acked: bool,
    /// What the caller asks for has been accepted
    accepted: bool,
    /// Identifier of the last request
    id: u8,
    /// Time until the request is sent again
    retry_ns: u64,
    tries: u32,
}

impl Negotiation {
    fn open(&self) -> bool {
        self.acked && self.accepted
    }
}

/// Which proof of the password is asked for
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Proof {
    Pap,
    ChapMd5,
}

/// Who may call, and which addresses the two ends have
#[derive(Debug, Clone, Copy)]
pub struct Account {
    pub user: &'static str,
    pub password: &'static str,
    pub provider: Ipv4Addr,
    pub caller: Ipv4Addr,
}

impl Account {
    pub fn is_right(&self, user: &[u8], password: &[u8]) -> bool {
        // Windows 95 can send the name with other capitals
        user.eq_ignore_ascii_case(self.user.as_bytes()) && password == self.password.as_bytes()
    }
}

/// One connection
#[derive(Debug)]
pub struct Ppp {
    account: Account,
    deframer: Deframer,
    /// Bytes for the line
    pub out: VecDeque<u8>,
    link: Negotiation,
    addresses: Negotiation,
    /// How the caller has to prove who it is; nothing after a login by text
    proof: Option<Proof>,
    proven: bool,
    challenge: [u8; 16],
    /// Options of ours that the caller does not know
    rejected: Vec<u8>,
    /// Control characters that the caller wants escaped
    escaped: u32,
    magic: u32,
    last_id: u8,
    /// Time until the line is hung up
    closing_ns: Option<u64>,
}

impl Ppp {
    /// `seed` makes the magic number and the challenge of the connection
    pub fn new(account: Account, proven: bool, seed: u64) -> Self {
        let challenge = Md5::digest(seed.to_le_bytes()).into();
        Self {
            account,
            deframer: Deframer::default(),
            out: VecDeque::new(),
            link: Negotiation::default(),
            addresses: Negotiation::default(),
            proof: (!proven).then_some(Proof::Pap),
            proven,
            challenge,
            rejected: Vec::new(),
            escaped: 0xFFFF_FFFF,
            magic: (seed ^ seed >> 32) as u32 | 1,
            last_id: 0,
            closing_ns: None,
        }
    }

    /// Whether IP packets can go through
    pub fn is_open(&self) -> bool {
        self.link.open() && self.proven && self.addresses.open()
    }

    /// Whether the line should be hung up
    pub fn is_closed(&self) -> bool {
        self.closing_ns == Some(0)
    }

    pub fn advance(&mut self, ns: u64) {
        if let Some(left) = &mut self.closing_ns {
            *left = left.saturating_sub(ns);
            return;
        }
        let waiting = if !self.link.acked {
            &mut self.link
        } else if self.link.accepted && self.proven && !self.addresses.acked {
            &mut self.addresses
        } else {
            return;
        };
        waiting.retry_ns = waiting.retry_ns.saturating_sub(ns);
        if waiting.retry_ns > 0 {
            return;
        }
        waiting.retry_ns = RETRY_NS;
        waiting.tries += 1;
        if waiting.tries > TRIES {
            self.closing_ns = Some(0);
        } else if !self.link.acked {
            self.request_link();
        } else {
            self.request_addresses();
        }
    }

    /// Take a byte from the line. Returns an IP packet when it is complete.
    pub fn receive(&mut self, byte: u8) -> Option<Vec<u8>> {
        let (protocol, data) = self.deframer.receive(byte)?;
        match protocol {
            protocol::LCP => self.link_packet(&data),
            // Nothing else before the link is open
            _ if !self.link.open() => {}
            protocol::PAP => self.pap_packet(&data),
            protocol::CHAP => self.chap_packet(&data),
            _ if !self.proven => {}
            protocol::IPCP => self.address_packet(&data),
            protocol::IP if self.is_open() => return Some(data),
            protocol::IP => {}
            // Such as NetBEUI and IPX, which Windows 95 also tries
            _ => {
                let mut rejected = protocol.to_be_bytes().to_vec();
                rejected.extend(&data[..data.len().min(MRU - 6)]);
                let id = self.new_id();
                self.send(protocol::LCP, code::PROTOCOL_REJECT, id, &rejected);
            }
        }
        None
    }

    pub fn send_ip(&mut self, packet: &[u8]) {
        if self.is_open() {
            write_frame(&mut self.out, protocol::IP, packet, self.escaped);
        }
    }

    fn new_id(&mut self) -> u8 {
        self.last_id = self.last_id.wrapping_add(1);
        self.last_id
    }

    fn send(&mut self, protocol: u16, code: u8, id: u8, data: &[u8]) {
        let length = (data.len() + 4) as u16;
        let [high, low] = length.to_be_bytes();
        let packet = [&[code, id, high, low], data].concat();
        // The link packets must get through before the options are agreed
        let escaped = if protocol == protocol::LCP {
            0xFFFF_FFFF
        } else {
            self.escaped
        };
        write_frame(&mut self.out, protocol, &packet, escaped);
    }

    fn close(&mut self) {
        let id = self.new_id();
        self.send(protocol::LCP, code::TERMINATE_REQUEST, id, &[]);
        self.closing_ns = Some(RETRY_NS / 3);
    }

    // --------------------------------------------------------------
    // Link (LCP)
    // --------------------------------------------------------------

    fn request_link(&mut self) {
        let mut wanted: Vec<Vec<u8>> = vec![
            // Nothing needs an escape on this line
            vec![2, 6, 0, 0, 0, 0],
            [&[5, 6], &self.magic.to_be_bytes()[..]].concat(),
        ];
        match self.proof {
            Some(Proof::Pap) => wanted.push(vec![3, 4, 0xC0, 0x23]),
            Some(Proof::ChapMd5) => wanted.push(vec![3, 5, 0xC2, 0x23, 5]),
            None => {}
        }
        wanted.retain(|option| !self.rejected.contains(&option[0]));
        let id = self.new_id();
        self.link.id = id;
        let data = wanted.concat();
        self.send(protocol::LCP, code::CONFIGURE_REQUEST, id, &data);
    }

    fn link_packet(&mut self, data: &[u8]) {
        let Some((code, id, body)) = control(data) else {
            return;
        };
        match code {
            code::CONFIGURE_REQUEST => {
                if self.link.open() {
                    // The caller begins again
                    self.link = Negotiation::default();
                    self.addresses = Negotiation::default();
                    self.escaped = 0xFFFF_FFFF;
                }
                let rejected: Vec<&[u8]> = options(body)
                    .into_iter()
                    .filter(|option| {
                        // MRU, control characters, magic number, and leaving
                        // out parts of the header
                        !matches!(option, [1, 4, ..] | [2 | 5, 6, ..] | [7 | 8, 2])
                    })
                    .collect();
                if !rejected.is_empty() {
                    let data = rejected.concat();
                    self.send(protocol::LCP, code::CONFIGURE_REJECT, id, &data);
                    return;
                }
                let mut escaped = 0xFFFF_FFFF;
                for option in options(body) {
                    if let [2, 6, map @ ..] = option {
                        escaped = map.iter().fold(0, |v, &b| v << 8 | u32::from(b));
                    }
                }
                self.send(protocol::LCP, code::CONFIGURE_ACK, id, body);
                self.link.accepted = true;
                self.escaped = escaped;
                if self.link.tries == 0 {
                    self.link.retry_ns = 0;
                }
                self.link_changed();
            }
            code::CONFIGURE_ACK if id == self.link.id => {
                self.link.acked = true;
                self.link_changed();
            }
            code::CONFIGURE_NAK if id == self.link.id => {
                for option in options(body) {
                    match option {
                        [3, _, 0xC2, 0x23, ..] => self.proof = Some(Proof::ChapMd5),
                        [3, _, 0xC0, 0x23, ..] => self.proof = Some(Proof::Pap),
                        [3, ..] => {}
                        [kind, ..] => self.rejected.push(*kind),
                        _ => {}
                    }
                }
                self.request_link();
            }
            code::CONFIGURE_REJECT if id == self.link.id => {
                self.rejected
                    .extend(options(body).iter().map(|option| option[0]));
                if self.rejected.contains(&3) && !self.proven {
                    // The caller will not say who it is
                    self.close();
                } else {
                    self.request_link();
                }
            }
            code::TERMINATE_REQUEST => {
                self.send(protocol::LCP, code::TERMINATE_ACK, id, &[]);
                self.closing_ns = Some(RETRY_NS / 3);
            }
            code::ECHO_REQUEST if self.link.open() => {
                let data = body.get(4..).unwrap_or_default();
                let reply = [&self.magic.to_be_bytes()[..], data].concat();
                self.send(protocol::LCP, code::ECHO_REPLY, id, &reply);
            }
            // Answers, and the request to be ignored
            code::CONFIGURE_ACK..=code::CONFIGURE_REJECT
            | code::TERMINATE_ACK..=code::DISCARD_REQUEST => {}
            _ => {
                let id = self.new_id();
                self.send(protocol::LCP, code::CODE_REJECT, id, data);
            }
        }
    }

    fn link_changed(&mut self) {
        if self.link.open() && !self.proven && self.proof == Some(Proof::ChapMd5) {
            let name = b"hemulator";
            let data = [&[16], &self.challenge[..], name].concat();
            let id = self.new_id();
            self.send(protocol::CHAP, 1, id, &data);
        }
    }

    // --------------------------------------------------------------
    // Who is calling (PAP and CHAP)
    // --------------------------------------------------------------

    fn pap_packet(&mut self, data: &[u8]) {
        let Some((1, id, body)) = control(data) else {
            return;
        };
        let mut rest = body;
        let mut field = || {
            let (&length, after) = rest.split_first()?;
            let (field, after) = after.split_at_checked(length.into())?;
            rest = after;
            Some(field)
        };
        let (Some(user), Some(password)) = (field(), field()) else {
            return;
        };
        let right = self.account.is_right(user, password);
        self.judge(protocol::PAP, id, right);
    }

    fn chap_packet(&mut self, data: &[u8]) {
        let Some((2, id, body)) = control(data) else {
            return;
        };
        let Some((&16, body)) = body.split_first() else {
            return;
        };
        let Some((response, user)) = body.split_at_checked(16) else {
            return;
        };
        let password = self.account.password.as_bytes();
        let expected = Md5::digest([&[id], password, &self.challenge[..]].concat());
        // A user name can have the name of a Windows domain in front
        let user = user.rsplit(|&b| b == b'\\').next().unwrap_or_default();
        let right = self.account.is_right(user, password) && response == &expected[..];
        self.judge(protocol::CHAP, id, right);
    }

    /// Tell the caller whether the name and password were right
    fn judge(&mut self, protocol: u16, id: u8, right: bool) {
        // Success and failure are 2 and 3 in PAP, and 3 and 4 in CHAP
        let success = if protocol == protocol::PAP { 2 } else { 3 };
        let text: &[u8] = if right {
            b"Welcome"
        } else {
            b"Wrong user name or password"
        };
        let mut data = text.to_vec();
        if protocol == protocol::PAP {
            data.insert(0, text.len() as u8);
        }
        self.send(protocol, success + u8::from(!right), id, &data);
        if right {
            self.proven = true;
        } else {
            self.close();
        }
    }

    // --------------------------------------------------------------
    // Addresses (IPCP)
    // --------------------------------------------------------------

    fn request_addresses(&mut self) {
        let id = self.new_id();
        self.addresses.id = id;
        let mut data = Vec::new();
        if !self.rejected.contains(&0x83) {
            data = [&[3, 6], &self.account.provider.octets()[..]].concat();
        }
        self.send(protocol::IPCP, code::CONFIGURE_REQUEST, id, &data);
    }

    fn address_packet(&mut self, data: &[u8]) {
        let Some((code, id, body)) = control(data) else {
            return;
        };
        match code {
            code::CONFIGURE_REQUEST => {
                let mut rejected = Vec::new();
                let mut corrected = Vec::new();
                for option in options(body) {
                    let right = match option {
                        [3, 6, ..] => self.account.caller,
                        // Name servers
                        [129 | 131, 6, ..] => self.account.provider,
                        // Header compression and WINS
                        _ => {
                            rejected.extend(option);
                            continue;
                        }
                    };
                    if option[2..] != right.octets() {
                        corrected.extend([option[0], 6]);
                        corrected.extend(right.octets());
                    }
                }
                if !rejected.is_empty() {
                    self.send(protocol::IPCP, code::CONFIGURE_REJECT, id, &rejected);
                } else if !corrected.is_empty() {
                    self.send(protocol::IPCP, code::CONFIGURE_NAK, id, &corrected);
                } else {
                    self.send(protocol::IPCP, code::CONFIGURE_ACK, id, body);
                    self.addresses.accepted = true;
                }
            }
            code::CONFIGURE_ACK if id == self.addresses.id => self.addresses.acked = true,
            code::CONFIGURE_NAK | code::CONFIGURE_REJECT if id == self.addresses.id => {
                // The caller wants to know nothing about this address. The top
                // bit keeps the options of IPCP apart from those of LCP
                self.rejected.push(0x83);
                self.request_addresses();
            }
            code::TERMINATE_REQUEST => {
                self.send(protocol::IPCP, code::TERMINATE_ACK, id, &[]);
                self.addresses = Negotiation::default();
            }
            _ => {}
        }
    }
}

#[cfg(test)]
pub mod tests {
    use super::*;

    pub const ACCOUNT: Account = Account {
        user: "hemulator",
        password: "secret",
        provider: Ipv4Addr::new(10, 56, 0, 1),
        caller: Ipv4Addr::new(10, 56, 0, 2),
    };

    /// The computer that calls, as Windows does it
    pub struct Caller {
        deframer: Deframer,
        pub out: VecDeque<u8>,
        password: &'static [u8],
        chap: bool,
        pub address: Ipv4Addr,
        pub name_server: Ipv4Addr,
        pub connected: bool,
        pub refused: bool,
        /// Which of the two link requests have been accepted
        link: [bool; 2],
        pub packets: Vec<Vec<u8>>,
    }

    impl Caller {
        pub fn new(password: &'static [u8], chap: bool) -> Self {
            let mut caller = Self {
                deframer: Deframer::default(),
                out: VecDeque::new(),
                password,
                chap,
                address: Ipv4Addr::UNSPECIFIED,
                name_server: Ipv4Addr::UNSPECIFIED,
                connected: false,
                refused: false,
                link: [false; 2],
                packets: Vec::new(),
            };
            // MRU, no escapes, a magic number, both compressions, and callback,
            // which is not known here
            let options = [
                1, 4, 5, 220, 2, 6, 0, 0, 0, 0, 5, 6, 1, 2, 3, 4, 7, 2, 8, 2, 13, 3, 6,
            ];
            caller.send(protocol::LCP, 1, 1, &options);
            caller
        }

        fn send(&mut self, protocol: u16, code: u8, id: u8, data: &[u8]) {
            let [high, low] = (data.len() as u16 + 4).to_be_bytes();
            let packet = [&[code, id, high, low], data].concat();
            write_frame(&mut self.out, protocol, &packet, 0xFFFF_FFFF);
        }

        pub fn send_ip(&mut self, packet: &[u8]) {
            write_frame(&mut self.out, protocol::IP, packet, 0);
        }

        fn log_in(&mut self) {
            if self.link == [true; 2] && !self.chap {
                let mut login = vec![9];
                login.extend(b"Hemulator");
                login.push(self.password.len() as u8);
                login.extend(self.password);
                self.send(protocol::PAP, 1, 5, &login);
            }
        }

        fn request_address(&mut self) {
            let data = [
                &[3, 6],
                &self.address.octets()[..],
                &[129, 6],
                &self.name_server.octets()[..],
            ]
            .concat();
            self.send(protocol::IPCP, 1, 7, &data);
        }

        pub fn receive(&mut self, byte: u8) {
            let Some((protocol, data)) = self.deframer.receive(byte) else {
                return;
            };
            if protocol == protocol::IP {
                self.packets.push(data);
                return;
            }
            let (code, id, body) = control(&data).unwrap();
            match (protocol, code) {
                (protocol::LCP, 1) => {
                    let asks_pap = options(body).contains(&&[3, 4, 0xC0, 0x23][..]);
                    if self.chap && asks_pap {
                        self.send(protocol::LCP, 3, id, &[3, 5, 0xC2, 0x23, 5]);
                    } else {
                        self.send(protocol::LCP, 2, id, body);
                        self.link[0] = true;
                        self.log_in();
                    }
                }
                (protocol::LCP, 2) => {
                    self.link[1] = true;
                    self.log_in();
                }
                (protocol::LCP, 4) => {
                    assert_eq!(body, [13, 3, 6]);
                    self.send(protocol::LCP, 1, 2, &[2, 6, 0, 0, 0, 0, 7, 2, 8, 2]);
                }
                (protocol::CHAP, 1) => {
                    let input = [&[id], self.password, &body[1..17]].concat();
                    let response = [&[16], &Md5::digest(input)[..], b"WG\\hemulator"].concat();
                    self.send(protocol::CHAP, 2, id, &response);
                }
                (protocol::PAP, 2) | (protocol::CHAP, 3) => self.request_address(),
                (protocol::PAP, 3) | (protocol::CHAP, 4) => self.refused = true,
                (protocol::IPCP, 1) => self.send(protocol::IPCP, 2, id, body),
                (protocol::IPCP, 2) => self.connected = true,
                (protocol::IPCP, 3) => {
                    for option in options(body) {
                        let address = <[u8; 4]>::try_from(&option[2..]).unwrap().into();
                        match option[0] {
                            3 => self.address = address,
                            _ => self.name_server = address,
                        }
                    }
                    self.request_address();
                }
                _ => {}
            }
        }
    }

    /// Let the two talk for some seconds
    fn talk(ppp: &mut Ppp, caller: &mut Caller, seconds: u64) -> Vec<Vec<u8>> {
        let mut packets = Vec::new();
        for _ in 0..seconds * 100 {
            ppp.advance(10_000_000);
            while let Some(byte) = caller.out.pop_front() {
                packets.extend(ppp.receive(byte));
            }
            while let Some(byte) = ppp.out.pop_front() {
                caller.receive(byte);
            }
        }
        packets
    }

    #[test]
    fn frames_are_checked() {
        let mut line = VecDeque::new();
        write_frame(&mut line, protocol::IP, &[0x7E, 0x11, 0x7D], 0);
        assert!(line.contains(&0x11));
        let mut deframer = Deframer::default();
        let frames: Vec<_> = line.iter().filter_map(|&b| deframer.receive(b)).collect();
        assert_eq!(frames, [(protocol::IP, vec![0x7E, 0x11, 0x7D])]);
        line[6] ^= 1;
        assert!(line.iter().all(|&b| deframer.receive(b).is_none()));
    }

    #[test]
    fn windows_logs_in_and_gets_its_addresses() {
        for chap in [false, true] {
            let mut ppp = Ppp::new(ACCOUNT, false, 1);
            let mut caller = Caller::new(b"secret", chap);
            talk(&mut ppp, &mut caller, 8);
            assert!(ppp.is_open() && caller.connected, "{chap}");
            assert_eq!(caller.address, ACCOUNT.caller);
            assert_eq!(caller.name_server, ACCOUNT.provider);
            caller.send_ip(b"up");
            ppp.send_ip(b"down");
            assert_eq!(talk(&mut ppp, &mut caller, 1), [b"up"]);
            assert_eq!(caller.packets, [b"down"]);
            caller.send(protocol::LCP, code::TERMINATE_REQUEST, 9, &[]);
            talk(&mut ppp, &mut caller, 2);
            assert!(ppp.is_closed());
        }
    }

    #[test]
    fn a_wrong_password_ends_the_call() {
        for chap in [false, true] {
            let mut ppp = Ppp::new(ACCOUNT, false, 1);
            let mut caller = Caller::new(b"Secret", chap);
            talk(&mut ppp, &mut caller, 8);
            assert!(caller.refused && ppp.is_closed(), "{chap}");
            assert!(!ppp.is_open());
        }
    }

    #[test]
    fn nothing_gets_through_before_the_login() {
        let mut ppp = Ppp::new(ACCOUNT, false, 1);
        let mut caller = Caller::new(b"wrong", false);
        for packet in [protocol::IP, protocol::IPCP] {
            write_frame(&mut caller.out, packet, &[1, 1, 0, 4], 0);
        }
        assert!(talk(&mut ppp, &mut caller, 1).is_empty());
        assert!(!ppp.addresses.accepted);
    }

    #[test]
    fn a_silent_caller_is_given_up() {
        let mut ppp = Ppp::new(ACCOUNT, false, 1);
        let mut caller = Caller::new(b"", false);
        caller.out.clear();
        for _ in 0..70 {
            ppp.advance(1_000_000_000);
        }
        assert!(ppp.is_closed());
    }
}

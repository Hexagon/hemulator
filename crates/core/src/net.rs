//! A network link: what a network chip is plugged into
//!
//! A chip sends and takes whole Ethernet frames, without the preamble and the
//! checksum at the end. What is at the other end is up to the system: a router
//! with address translation, a bridge to a network of the host, or another
//! machine. A chip works with any of them.
//!
//! A link never makes the machine wait. One that needs the host for more than a
//! moment does that on a thread of its own, and one that cannot keep up loses
//! frames, as a network does.

use std::collections::VecDeque;
use std::fmt;
use std::str::FromStr;
use std::sync::{Arc, Mutex};

/// The shortest frame without its checksum. Shorter ones are filled up.
pub const MIN_FRAME: usize = 60;
/// The longest frame without its checksum: 14 bytes of header and 1500 of data
pub const MAX_FRAME: usize = 1514;

/// The checksum that follows a frame on the wire, lowest byte first (IEEE 802.3, 3.2.9:
/// CRC-32 with the polynomial 04C11DB7h)
pub fn checksum(data: &[u8]) -> u32 {
    const TABLE: [u32; 256] = {
        let mut table = [0; 256];
        let mut i = 0;
        while i < 256 {
            let (mut value, mut bit) = (i as u32, 0);
            while bit < 8 {
                // The bits go through in the order of the wire: lowest first
                value = value >> 1 ^ if value & 1 != 0 { 0xEDB8_8320 } else { 0 };
                bit += 1;
            }
            table[i] = value;
            i += 1;
        }
        table
    };
    let next = |sum: u32, byte: &u8| sum >> 8 ^ TABLE[(sum as u8 ^ byte) as usize];
    !data.iter().fold(u32::MAX, next)
}

/// The other end of the cable
pub trait NetworkLink: Send {
    /// Send a frame from the machine
    fn send(&mut self, frame: &[u8]);

    /// The next frame for the machine
    fn receive(&mut self) -> Option<Vec<u8>>;

    /// Whether the cable is plugged in at both ends
    fn is_up(&self) -> bool {
        true
    }

    /// Time of the machine passes. A link that follows the clock of the host
    /// has no use for it.
    fn advance(&mut self, _ns: u64) {}
}

/// No cable
#[derive(Debug, Clone, Copy, Default)]
pub struct Unplugged;

impl NetworkLink for Unplugged {
    fn send(&mut self, _frame: &[u8]) {}

    fn receive(&mut self) -> Option<Vec<u8>> {
        None
    }

    fn is_up(&self) -> bool {
        false
    }
}

/// Frames that wait in one direction
type Queue = Arc<Mutex<VecDeque<Vec<u8>>>>;

/// One end of a cable in memory, between two machines of this program or
/// between a chip and a test
#[derive(Debug)]
pub struct MemoryLink {
    to_other: Queue,
    to_here: Queue,
}

impl MemoryLink {
    /// Frames that wait at one end before new ones are lost
    pub const LIMIT: usize = 256;

    /// The two ends of a cable
    pub fn pair() -> (Self, Self) {
        let (a, b) = (Queue::default(), Queue::default());
        let other = Self {
            to_other: b.clone(),
            to_here: a.clone(),
        };
        let here = Self {
            to_other: a,
            to_here: b,
        };
        (here, other)
    }
}

impl NetworkLink for MemoryLink {
    fn send(&mut self, frame: &[u8]) {
        let mut queue = self.to_other.lock().unwrap_or_else(|e| e.into_inner());
        if queue.len() < Self::LIMIT {
            queue.push_back(frame.to_vec());
        }
    }

    fn receive(&mut self) -> Option<Vec<u8>> {
        let mut queue = self.to_here.lock().unwrap_or_else(|e| e.into_inner());
        queue.pop_front()
    }

    fn is_up(&self) -> bool {
        // The other end is gone when only this one holds the queues
        Arc::strong_count(&self.to_here) > 1
    }
}

/// The address of a network card (MAC address)
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, serde::Serialize, serde::Deserialize)]
pub struct MacAddress(pub [u8; 6]);

impl MacAddress {
    pub const BROADCAST: Self = Self([0xFF; 6]);

    /// An address for an emulated card, from a number that should differ
    /// between cards. It is marked as locally administered, so it is never that
    /// of a real card.
    pub fn local(seed: u64) -> Self {
        // SplitMix64, so that seeds that are close give addresses that are not
        let mut z = seed.wrapping_add(0x9E37_79B9_7F4A_7C15);
        z = (z ^ (z >> 30)).wrapping_mul(0xBF58_476D_1CE4_E5B9);
        z = (z ^ (z >> 27)).wrapping_mul(0x94D0_49BB_1331_11EB);
        let [.., a, b, c] = (z ^ (z >> 31)).to_be_bytes();
        // "HM"
        Self([0x02, 0x48, 0x4D, a, b, c])
    }

    /// Whether it is the address of one card: not of a group, and not zero
    pub fn is_unicast(self) -> bool {
        self.0[0] & 1 == 0 && self.0 != [0; 6]
    }
}

impl fmt::Display for MacAddress {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        let [a, b, c, d, e, g] = self.0;
        write!(f, "{a:02X}:{b:02X}:{c:02X}:{d:02X}:{e:02X}:{g:02X}")
    }
}

impl FromStr for MacAddress {
    type Err = ();

    /// Six bytes in hexadecimal with `:` or `-` between them
    fn from_str(text: &str) -> Result<Self, ()> {
        let mut bytes = [0; 6];
        let mut parts = text.split([':', '-']);
        for byte in &mut bytes {
            let part = parts.next().ok_or(())?;
            if part.len() != 2 || !part.bytes().all(|b| b.is_ascii_hexdigit()) {
                return Err(());
            }
            *byte = u8::from_str_radix(part, 16).map_err(|_| ())?;
        }
        match parts.next() {
            None => Ok(Self(bytes)),
            Some(_) => Err(()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_cable_in_memory_carries_frames_both_ways() {
        let (mut a, mut b) = MemoryLink::pair();
        assert!(a.is_up() && b.is_up());
        a.send(&[1, 2, 3]);
        a.send(&[4]);
        b.send(&[5]);
        assert_eq!(b.receive(), Some(vec![1, 2, 3]));
        assert_eq!(b.receive(), Some(vec![4]));
        assert_eq!(b.receive(), None);
        assert_eq!(a.receive(), Some(vec![5]));
        for _ in 0..MemoryLink::LIMIT + 10 {
            a.send(&[0]);
        }
        let waiting = std::iter::from_fn(|| b.receive()).count();
        assert_eq!(waiting, MemoryLink::LIMIT);
        drop(b);
        assert!(!a.is_up());
        // Nobody takes it
        a.send(&[6]);
        assert!(!Unplugged.is_up());
    }

    #[test]
    fn addresses_as_text() {
        let address: MacAddress = "02:48:4d:0A-ff:00".parse().unwrap();
        assert_eq!(address, MacAddress([2, 0x48, 0x4D, 0x0A, 0xFF, 0]));
        assert_eq!(address.to_string(), "02:48:4D:0A:FF:00");
        for bad in [
            "",
            "02:48:4D:0A:FF",
            "02:48:4D:0A:FF:00:01",
            "0:1:2:3:4:5",
            "02:48:4D:0A:FF:+1",
        ] {
            assert!(bad.parse::<MacAddress>().is_err(), "{bad}");
        }
        assert!(address.is_unicast());
        assert!(!MacAddress::BROADCAST.is_unicast());
        assert!(!MacAddress([0; 6]).is_unicast());
        assert!(!MacAddress([1, 0, 0x5E, 0, 0, 1]).is_unicast());
        let (a, b) = (MacAddress::local(1), MacAddress::local(2));
        assert!(a != b && a.is_unicast() && a.0[0] & 2 != 0);
        assert_eq!(a, MacAddress::local(1));
    }
}

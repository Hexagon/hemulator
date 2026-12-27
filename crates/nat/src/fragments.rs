//! IP packets in fragments (RFC 791, and RFC 815 for putting them together)

use crate::checksum;
use std::net::Ipv4Addr;

/// Packets that are put together at once
const LIMIT: usize = 8;
/// How long the fragments of a packet are waited for
const LIFETIME_NS: u64 = 30_000_000_000;
/// Fragments are counted in blocks of eight bytes
const BLOCK: usize = 8;
/// The longest packet has 8192 blocks
const BLOCKS: usize = 8192;
const MORE_FRAGMENTS: u16 = 0x2000;

/// A packet of which some fragments have come
struct Partial {
    /// Identification, protocol and where it goes
    key: (u16, u8, Ipv4Addr),
    /// The header of the first fragment that came
    header: Vec<u8>,
    data: Vec<u8>,
    /// Which blocks have come
    have: Vec<bool>,
    /// Length of the data, known when the last fragment has come
    length: Option<usize>,
    age_ns: u64,
}

#[derive(Default)]
pub struct Fragments {
    partial: Vec<Partial>,
    /// Identification of the next packet that is sent in fragments
    next: u16,
}

impl Fragments {
    pub fn advance(&mut self, ns: u64) {
        for partial in &mut self.partial {
            partial.age_ns += ns;
        }
        self.partial.retain(|partial| partial.age_ns < LIFETIME_NS);
    }

    /// Take a fragment, which has a valid header of `header` bytes. Returns the
    /// whole packet when this was the last piece of it.
    pub fn add(&mut self, packet: &[u8], header: usize) -> Option<Vec<u8>> {
        let word = |at: usize| u16::from_be_bytes([packet[at], packet[at + 1]]);
        let to = Ipv4Addr::new(packet[16], packet[17], packet[18], packet[19]);
        let key = (word(4), packet[9], to);
        let data = &packet[header..];
        let offset = usize::from(word(6) & 0x1FFF) * BLOCK;
        let last = word(6) & MORE_FRAGMENTS == 0;
        // All but the last are whole blocks, and the packet has a longest size
        let end = offset + data.len();
        if data.is_empty() || (!last && !data.len().is_multiple_of(BLOCK)) || end > 65_515 {
            return None;
        }
        let index = match self.partial.iter().position(|partial| partial.key == key) {
            Some(index) => index,
            None => {
                if self.partial.len() >= LIMIT {
                    let oldest = (0..LIMIT).max_by_key(|&i| self.partial[i].age_ns)?;
                    self.partial.swap_remove(oldest);
                }
                self.partial.push(Partial {
                    key,
                    header: packet[..header].to_vec(),
                    data: Vec::new(),
                    have: vec![false; BLOCKS],
                    length: None,
                    age_ns: 0,
                });
                self.partial.len() - 1
            }
        };
        let partial = &mut self.partial[index];
        if partial.data.len() < end {
            partial.data.resize(end, 0);
        }
        partial.data[offset..end].copy_from_slice(data);
        partial.have[offset / BLOCK..end.div_ceil(BLOCK)].fill(true);
        if last {
            partial.length = Some(end);
        }
        if offset == 0 {
            partial.header = packet[..header].to_vec();
        }
        let length = partial.length?;
        if !partial.have[..length.div_ceil(BLOCK)]
            .iter()
            .all(|&have| have)
        {
            return None;
        }
        let partial = self.partial.swap_remove(index);
        let mut whole = partial.header;
        let total = (whole.len() + length) as u16;
        whole[2..4].copy_from_slice(&total.to_be_bytes());
        // Not a fragment
        whole[6..8].fill(0);
        whole[10..12].fill(0);
        let sum = checksum(&[&whole]);
        whole[10..12].copy_from_slice(&sum.to_be_bytes());
        whole.extend(&partial.data[..length]);
        Some(whole)
    }

    /// Cut a packet with a header of 20 bytes into fragments that are at most
    /// `mtu` bytes long
    pub fn split(&mut self, packet: &[u8], mtu: usize) -> Vec<Vec<u8>> {
        self.next = self.next.wrapping_add(1);
        let (header, data) = packet.split_at(20);
        let size = (mtu - 20) / BLOCK * BLOCK;
        let count = data.len().div_ceil(size);
        let parts = data.chunks(size).enumerate().map(|(i, part)| {
            let mut fragment = header.to_vec();
            let more = if i + 1 < count { MORE_FRAGMENTS } else { 0 };
            let place = more | (i * size / BLOCK) as u16;
            fragment[2..4].copy_from_slice(&(20 + part.len() as u16).to_be_bytes());
            fragment[4..6].copy_from_slice(&self.next.to_be_bytes());
            fragment[6..8].copy_from_slice(&place.to_be_bytes());
            fragment[10..12].fill(0);
            let sum = checksum(&[&fragment]);
            fragment[10..12].copy_from_slice(&sum.to_be_bytes());
            fragment.extend(part);
            fragment
        });
        parts.collect()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::udp_packet;

    #[test]
    fn a_packet_is_cut_and_put_together_again() {
        let content: Vec<u8> = (0..5000u32).map(|i| (i * 7) as u8).collect();
        let from = (Ipv4Addr::new(10, 0, 0, 1), 1000);
        let to = (Ipv4Addr::new(10, 0, 0, 2), 2000);
        let packet = udp_packet(from, to, &content);
        let mut fragments = Fragments::default();
        let mut parts = fragments.split(&packet, 1500);
        assert_eq!(parts.len(), 4);
        for part in &parts {
            assert!(part.len() <= 1500);
            assert_eq!(checksum(&[&part[..20]]), 0);
        }
        assert_eq!(parts[1][6..8], [0x20, 185]);
        assert_eq!(parts[3][6..8], [2, 0x2B]);
        // In another order, and one of them twice
        parts.swap(0, 3);
        parts.insert(1, parts[2].clone());
        let mut whole = None;
        for part in &parts {
            assert!(whole.is_none());
            whole = fragments.add(part, 20);
        }
        let whole = whole.unwrap();
        assert_eq!(whole[20..], packet[20..]);
        assert_eq!(whole[..4], packet[..4]);
        assert_eq!(checksum(&[&whole[..20]]), 0);
        assert!(fragments.partial.is_empty());
    }

    #[test]
    fn what_never_gets_whole_is_forgotten() {
        let from = (Ipv4Addr::new(10, 0, 0, 1), 1000);
        let to = (Ipv4Addr::new(10, 0, 0, 2), 2000);
        let mut fragments = Fragments::default();
        for _ in 0..LIMIT + 3 {
            let parts = fragments.split(&udp_packet(from, to, &[0; 3000]), 1500);
            assert!(fragments.add(&parts[0], 20).is_none());
        }
        assert_eq!(fragments.partial.len(), LIMIT);
        fragments.advance(LIFETIME_NS);
        assert!(fragments.partial.is_empty());
        // A piece that is not a whole number of blocks is not a fragment
        let mut parts = fragments.split(&udp_packet(from, to, &[0; 3000]), 1500);
        parts[0].pop();
        assert!(fragments.add(&parts[0], 20).is_none());
        assert!(fragments.partial.is_empty());
    }
}

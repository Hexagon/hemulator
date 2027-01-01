//! The picture, in packets that fit the network.
//!
//! Each picture is split into packets, with more packets (parity) from which the client can
//! work out those that got lost. A big picture goes in up to four blocks with their own parity.

use crate::session::{Agreed, Session};
use fec_rs::ReedSolomon;
use std::collections::HashMap;
use std::net::UdpSocket;
use std::sync::Arc;
use std::time::Instant;

/// RTP with its extension
const RTP: usize = 16;
/// Nvidia's header, which counts as a part of the packet size
const PACKET: usize = 16;
/// In front of each picture
const FRAME: usize = 8;

const MOST_SHARDS: usize = 255;
const MOST_BLOCKS: usize = 4;
/// Parity packets for 100 packets with data
const PARITY: usize = 20;

const HAS_PICTURE: u8 = 1;
const END: u8 = 2;
const START: u8 = 4;

/// Sends the picture to a client
pub struct Video {
    session: Arc<Session>,
    socket: UdpSocket,
    packets: Packets,
    start: Instant,
}

impl Video {
    pub(crate) fn new(session: Arc<Session>, socket: UdpSocket, agreed: Agreed) -> Self {
        Self {
            session,
            socket,
            packets: Packets::new(agreed.packet_size, agreed.least_parity),
            start: Instant::now(),
        }
    }

    /// Whether the client can get pictures yet
    pub fn is_ready(&self) -> bool {
        self.session.video.address().is_some()
    }

    /// Send a picture as H.264 with start codes. `key` if it does not build on others, as the
    /// first one must be. False if it was not sent: the next one must then be a key frame too.
    pub fn send(&mut self, picture: &[u8], key: bool) -> bool {
        let Some(address) = self.session.video.address() else {
            return false;
        };
        // RTP counts video in 1/90000 seconds
        let time = (self.start.elapsed().as_micros() * 9 / 100) as u32;
        let Some(packets) = self.packets.split(picture, key, time) else {
            log::warn!("A picture of {} bytes is too big to send", picture.len());
            return false;
        };
        for packet in &packets {
            if let Err(error) = self.socket.send_to(packet, address) {
                log::debug!("Video: {error}");
            }
        }
        true
    }
}

struct Packets {
    payload: usize,
    least_parity: usize,
    frame: u32,
    sequence: u32,
    /// The encoders for the numbers of packets seen so far
    parity: HashMap<(usize, usize), ReedSolomon>,
}

impl Packets {
    fn new(packet_size: usize, least_parity: usize) -> Self {
        Self {
            payload: packet_size - PACKET,
            least_parity,
            frame: 0,
            sequence: 0,
            parity: HashMap::new(),
        }
    }

    /// `None` if the picture is too big
    fn split(&mut self, picture: &[u8], key: bool, time: u32) -> Option<Vec<Vec<u8>>> {
        let length = FRAME + picture.len();
        let count = length.div_ceil(self.payload);
        let in_block = MOST_SHARDS * 100 / (100 + PARITY);
        let blocks = count.div_ceil(in_block);
        if blocks > MOST_BLOCKS {
            return None;
        }
        self.frame += 1;
        let last = (length - (count - 1) * self.payload) as u32;
        let mut data = Vec::with_capacity(length);
        data.extend([1, 0, 0, if key { 2 } else { 1 }]);
        data.extend(last.to_le_bytes());
        data.extend(picture);

        let mut packets = Vec::new();
        let mut parts = data.chunks(self.payload);
        for block in 0..blocks {
            // The first blocks take what does not divide evenly
            let size = count / blocks + usize::from(block < count % blocks);
            self.block(
                &mut packets,
                parts.by_ref().take(size),
                size,
                (block, blocks),
                time,
            )?;
        }
        Some(packets)
    }

    fn block<'a>(
        &mut self,
        packets: &mut Vec<Vec<u8>>,
        parts: impl Iterator<Item = &'a [u8]>,
        size: usize,
        (block, blocks): (usize, usize),
        time: u32,
    ) -> Option<()> {
        let parity = (size * PARITY)
            .div_ceil(100)
            .max(self.least_parity)
            .min(MOST_SHARDS - size);
        // The client works the number of parity packets out from this, rounded up
        let percent = parity * 100 / size;
        let blocks = (block << 4 | (blocks - 1) << 6) as u8;
        let info = |shard: usize| ((size << 22 | shard << 12 | percent << 4) as u32).to_le_bytes();

        let first = packets.len();
        for (shard, part) in parts.enumerate() {
            let mut flags = HAS_PICTURE;
            if shard == 0 {
                flags |= START;
            }
            if shard == size - 1 {
                flags |= END;
            }
            let mut packet = Vec::with_capacity(RTP + PACKET + self.payload);
            packet.extend(self.rtp(time));
            packet.extend((self.sequence << 8).to_le_bytes());
            packet.extend(self.frame.to_le_bytes());
            packet.extend([flags, 0, 0x10, blocks]);
            packet.extend(info(shard));
            packet.extend(part);
            packet.resize(RTP + PACKET + self.payload, 0);
            packets.push(packet);
            self.sequence = self.sequence.wrapping_add(1);
        }
        if parity == 0 {
            return Some(());
        }
        packets.resize(first + size + parity, vec![0; RTP + PACKET + self.payload]);
        let encoder = match self.parity.entry((size, parity)) {
            std::collections::hash_map::Entry::Occupied(entry) => entry.into_mut(),
            std::collections::hash_map::Entry::Vacant(entry) => {
                entry.insert(ReedSolomon::new(size, parity).ok()?)
            }
        };
        encoder.encode(&mut packets[first..]).ok()?;
        for (shard, packet) in packets[first + size..].iter_mut().enumerate() {
            packet[..RTP].copy_from_slice(&self.rtp(time));
            packet[RTP + 4..RTP + 8].copy_from_slice(&self.frame.to_le_bytes());
            packet[RTP + 11] = blocks;
            packet[RTP + 12..RTP + 16].copy_from_slice(&info(size + shard));
            self.sequence = self.sequence.wrapping_add(1);
        }
        Some(())
    }

    fn rtp(&self, time: u32) -> [u8; RTP] {
        let mut header = [0; RTP];
        // Version 2, with an extension
        header[0] = 0x90;
        header[2..4].copy_from_slice(&(self.sequence as u16).to_be_bytes());
        header[4..8].copy_from_slice(&time.to_be_bytes());
        header
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Put the picture together as a client does, without the packets that `lost` picks
    fn join(packets: &[Vec<u8>], lost: impl Fn(usize) -> bool) -> Option<Vec<u8>> {
        let info = |packet: &[u8]| u32::from_le_bytes(packet[28..32].try_into().unwrap()) as usize;
        let mut data = Vec::new();
        for block in 0..=packets[0][27] >> 6 {
            let of_block: Vec<_> = packets
                .iter()
                .filter(|packet| packet[27] >> 4 & 3 == block)
                .collect();
            let (size, percent) = (info(of_block[0]) >> 22, info(of_block[0]) >> 4 & 0xff);
            let parity = (size * percent).div_ceil(100);
            assert_eq!(of_block.len(), size + parity);
            let mut shards: Vec<_> = of_block
                .iter()
                .enumerate()
                .map(|(i, packet)| {
                    assert_eq!(info(packet) >> 12 & 0x3ff, i);
                    (!lost(i)).then(|| packet.to_vec())
                })
                .collect();
            if parity > 0 {
                let coder = ReedSolomon::new(size, parity).unwrap();
                coder.reconstruct_data(&mut shards).ok()?;
            }
            for shard in &shards[..size] {
                data.extend(&shard.as_ref()?[RTP + PACKET..]);
            }
        }
        let last = u32::from_le_bytes(data[4..8].try_into().unwrap()) as usize;
        let payload = packets[0].len() - RTP - PACKET;
        data.truncate(data.len() - payload + last);
        Some(data.split_off(FRAME))
    }

    #[test]
    fn a_picture_survives_lost_packets() {
        let mut packets = Packets::new(1024, 2);
        for length in [0, 1, 999, 1000, 1001, 30_000, 250_000, 800_000] {
            let picture: Vec<u8> = (0..length)
                .map(|i: usize| (i * 7 + i / 251) as u8)
                .collect();
            let sent = packets.split(&picture, false, 0).unwrap();
            assert!(sent.iter().all(|packet| packet.len() == RTP + 1024));
            assert_eq!(join(&sent, |_| false).as_ref(), Some(&picture), "{length}");
            assert_eq!(
                join(&sent, |i| i % 7 == 2).as_ref(),
                Some(&picture),
                "{length}"
            );
        }
        assert!(packets.split(&vec![0; 900_000], true, 0).is_none());
    }

    #[test]
    fn packets_are_counted_over_all_pictures() {
        let mut packets = Packets::new(1024, 0);
        let mut next = 0u32;
        for frame in 1..=3u32 {
            for packet in packets.split(&[0; 5000], frame == 1, 90 * frame).unwrap() {
                assert_eq!(packet[2..4], (next as u16).to_be_bytes());
                assert_eq!(packet[4..8], (90 * frame).to_be_bytes());
                assert_eq!(packet[20..24], frame.to_le_bytes());
                next += 1;
            }
        }
        // Five with data and one more
        assert_eq!(next, 3 * 6);
    }
}

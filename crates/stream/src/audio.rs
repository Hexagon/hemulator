//! The sound: Opus in RTP, and after four packets two more that replace lost ones

use crate::crypto::Cbc;
use crate::session::{Agreed, Session};
use std::net::UdpSocket;
use std::sync::Arc;
use unsafe_libopus::{
    opus_encode, opus_encoder_create, opus_encoder_ctl, opus_encoder_destroy, OpusEncoder,
    OPUS_APPLICATION_RESTRICTED_LOWDELAY, OPUS_OK, OPUS_SET_BITRATE_REQUEST, OPUS_SET_VBR_REQUEST,
};

/// Stereo frames per second of what [`Audio::send`] takes
pub const RATE: u32 = 48_000;
const KILOBITS: i32 = 128;
/// More than any packet has at that rate
const LONGEST_PACKET: usize = 1000;

const RTP: usize = 12;
const KIND_OPUS: u8 = 97;
const KIND_PARITY: u8 = 127;
/// Packets with data, and with parity
const DATA: usize = 4;
const PARITY: usize = 2;
/// How the parity is made from the data. Nvidia's choice, not the usual one for these numbers.
const MATRIX: [[u8; DATA]; PARITY] = [[0x77, 0x40, 0x38, 0x0e], [0xc7, 0xa7, 0x0d, 0x6c]];

/// Sends the sound to a client
pub struct Audio {
    session: Arc<Session>,
    socket: UdpSocket,
    encoder: Encoder,
    packets: Packets,
    /// Samples that do not fill a packet yet
    waiting: Vec<i16>,
}

impl Audio {
    pub(crate) fn new(session: Arc<Session>, socket: UdpSocket, agreed: Agreed) -> Self {
        let cipher = agreed.encrypt_audio.then(|| Cbc::new(&session.key));
        Self {
            packets: Packets::new(cipher, session.key_id, agreed.audio_packet),
            session,
            socket,
            encoder: Encoder::new(),
            waiting: Vec::new(),
        }
    }

    /// Send sound in stereo with [`RATE`] frames per second, in parts of any length
    pub fn send(&mut self, samples: &[i16]) {
        let Some(address) = self.session.audio.address() else {
            return;
        };
        self.waiting.extend(samples);
        let size = (RATE / 1000 * self.packets.milliseconds * 2) as usize;
        let full = self.waiting.len() / size * size;
        for part in self.waiting[..full].chunks(size) {
            let Some(data) = self.encoder.encode(part) else {
                continue;
            };
            for packet in self.packets.next(data) {
                if let Err(error) = self.socket.send_to(&packet, address) {
                    log::debug!("Audio: {error}");
                }
            }
        }
        self.waiting.drain(..full);
    }
}

struct Encoder(*mut OpusEncoder);

// SAFETY: the encoder is plain memory that only this value points to
unsafe impl Send for Encoder {}

impl Encoder {
    fn new() -> Self {
        let mut error = 0;
        // SAFETY: the arguments are values that the function allows, and `error` lives through it
        let encoder = unsafe {
            opus_encoder_create(
                RATE as i32,
                2,
                OPUS_APPLICATION_RESTRICTED_LOWDELAY,
                &mut error,
            )
        };
        assert!(error == OPUS_OK && !encoder.is_null(), "Opus: {error}");
        // SAFETY: the encoder was made above. Parity needs packets of the same length, so the
        // bit rate does not vary.
        unsafe {
            opus_encoder_ctl!(encoder, OPUS_SET_BITRATE_REQUEST, KILOBITS * 1000);
            opus_encoder_ctl!(encoder, OPUS_SET_VBR_REQUEST, 0);
        }
        Self(encoder)
    }

    fn encode(&mut self, samples: &[i16]) -> Option<Vec<u8>> {
        let mut out = vec![0; LONGEST_PACKET];
        // SAFETY: both pointers go with the lengths of their slices, in stereo frames and bytes
        let length = unsafe {
            opus_encode(
                self.0,
                samples.as_ptr(),
                samples.len() as i32 / 2,
                out.as_mut_ptr(),
                out.len() as i32,
            )
        };
        out.truncate(usize::try_from(length).ok().filter(|&length| length > 0)?);
        Some(out)
    }
}

impl Drop for Encoder {
    fn drop(&mut self) {
        // SAFETY: nobody else has the encoder, and it is not used again
        unsafe { opus_encoder_destroy(self.0) };
    }
}

struct Packets {
    cipher: Option<Cbc>,
    key_id: u32,
    milliseconds: u32,
    sequence: u16,
    time: u32,
    /// The data of the packets since the last parity
    block: Vec<Vec<u8>>,
}

impl Packets {
    fn new(cipher: Option<Cbc>, key_id: u32, milliseconds: u32) -> Self {
        Self {
            cipher,
            key_id,
            milliseconds,
            sequence: 0,
            time: 0,
            block: Vec::new(),
        }
    }

    /// The packet with `data`, and the parity when it ends a block
    fn next(&mut self, mut data: Vec<u8>) -> Vec<Vec<u8>> {
        if let Some(cipher) = &self.cipher {
            let mut start = [0; 16];
            let number = self.key_id.wrapping_add(self.sequence.into());
            start[..4].copy_from_slice(&number.to_be_bytes());
            data = cipher.encrypt(start, &data);
        }
        let mut packets = vec![[&rtp(KIND_OPUS, self.sequence, self.time)[..], &data].concat()];
        self.block.push(data);
        self.sequence = self.sequence.wrapping_add(1);
        self.time = self.time.wrapping_add(self.milliseconds);
        if self.block.len() == DATA {
            let block = std::mem::take(&mut self.block);
            let first = self.sequence.wrapping_sub(DATA as u16);
            let time = self.time.wrapping_sub(DATA as u32 * self.milliseconds);
            for (i, factors) in MATRIX.iter().enumerate() {
                let sequence = self.sequence.wrapping_add(i as u16);
                let mut packet = rtp(KIND_PARITY, sequence, 0).to_vec();
                packet.extend([i as u8, KIND_OPUS]);
                packet.extend(first.to_be_bytes());
                packet.extend(time.to_be_bytes());
                packet.extend([0; 4]);
                let length = block.iter().map(Vec::len).max().unwrap_or(0);
                packet.extend((0..length).map(|at| {
                    block.iter().zip(factors).fold(0, |sum, (data, &factor)| {
                        sum ^ multiply(data.get(at).copied().unwrap_or(0), factor)
                    })
                }));
                packets.push(packet);
            }
        }
        packets
    }
}

fn rtp(kind: u8, sequence: u16, time: u32) -> [u8; RTP] {
    let mut header = [0; RTP];
    header[0] = 0x80;
    header[1] = kind;
    header[2..4].copy_from_slice(&sequence.to_be_bytes());
    header[4..8].copy_from_slice(&time.to_be_bytes());
    header
}

/// In the field with 256 elements that Reed-Solomon uses here
fn multiply(mut a: u8, mut b: u8) -> u8 {
    let mut product = 0;
    while b != 0 {
        if b & 1 != 0 {
            product ^= a;
        }
        a = a << 1 ^ if a & 0x80 != 0 { 0x1d } else { 0 };
        b >>= 1;
    }
    product
}

#[cfg(test)]
mod tests {
    use super::*;
    use fec_rs::ReedSolomon;

    #[test]
    fn parity_replaces_two_lost_packets() {
        let mut packets = Packets::new(Some(Cbc::new(&[5; 16])), 9, 5);
        let mut coder = ReedSolomon::new(DATA, PARITY).unwrap();
        coder.set_parity_matrix(MATRIX.as_flattened()).unwrap();
        for block in 0..3u16 {
            let sent: Vec<_> = (0..4)
                .flat_map(|i| packets.next(vec![i * 40 + 1; 80]))
                .collect();
            assert_eq!(sent.len(), DATA + PARITY);
            let first = block * DATA as u16;
            for (i, packet) in sent.iter().enumerate() {
                assert_eq!(packet[2..4], (first + i as u16).to_be_bytes());
            }
            assert_eq!(sent[4][14..16], first.to_be_bytes());
            assert_eq!(sent[4][16..20], (u32::from(first) * 5).to_be_bytes());
            let data: Vec<_> = sent
                .iter()
                .enumerate()
                .map(|(i, packet)| packet[if i < DATA { 12 } else { 24 }..].to_vec())
                .collect();
            let mut shards: Vec<_> = data.iter().cloned().map(Some).collect();
            (shards[0], shards[2]) = (None, None);
            coder.reconstruct_data(&mut shards).unwrap();
            assert!((0..DATA).all(|i| shards[i].as_ref() == Some(&data[i])));
        }
    }

    #[test]
    fn all_packets_have_the_same_length() {
        let mut encoder = Encoder::new();
        let mut lengths = (0..50).map(|n| {
            let tone = |i: usize| ((i / 2 * (n + 1)) as f32 * 0.03).sin() * 300.0 * n as f32;
            let samples: Vec<i16> = (0..480).map(|i| tone(i) as i16).collect();
            encoder.encode(&samples).unwrap().len()
        });
        // 128 kbit/s in 5 ms
        assert!(lengths.all(|length| length == 80));
    }
}

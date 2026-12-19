//! PlayStation memory card (SCPH-1020): 128 KB of flash in 1024 frames of
//! 128 bytes, accessed over SIO0 with the Read ("R"), Write ("W") and
//! Get ID ("S") commands.
//!
//! The raw 131072-byte image is the common `.mcr`/`.mcd` format.
//!
//! References:
//! - psx-spx Memory Card Read/Write Commands and Data Format:
//!   <https://psx-spx.consoledev.net/controllersandmemorycards/>

/// Size of a card image.
pub const CARD_SIZE: usize = 128 * 1024;
/// Size of one frame (sector).
pub const FRAME_SIZE: usize = 128;
const FRAMES: u16 = (CARD_SIZE / FRAME_SIZE) as u16;

/// FLAG bit 3: no write since power-on (cleared by a successful write).
const FLAG_NEW: u8 = 0x08;
/// FLAG bit 2: last write had an error.
const FLAG_ERROR: u8 = 0x04;

#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
enum State {
    Idle,
    Command,
    Read(usize),
    Write(usize),
    GetId(usize),
    /// Unknown command: stop answering.
    Done,
}

/// A memory card in one SIO0 slot.
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct MemoryCard {
    #[serde(skip)]
    data: Vec<u8>,
    flag: u8,
    state: State,
    address: u16,
    checksum: u8,
    last_tx: u8,
    #[serde(with = "emu_core::serde_state::big_array")]
    buffer: [u8; FRAME_SIZE],
    /// Set when the card was written since the last save to disk.
    pub dirty: bool,
}

impl Default for MemoryCard {
    fn default() -> Self {
        Self::formatted()
    }
}

impl MemoryCard {
    /// Take the card contents from `media` (the card currently inserted)
    /// while keeping this card's protocol state from a save state. Card data
    /// is not part of save states, so loading a state never rolls back saves.
    pub(crate) fn adopt_media(&mut self, media: MemoryCard) {
        self.data = media.data;
        self.dirty = media.dirty;
    }

    /// A card from a raw image (shorter images are padded with FFh).
    pub fn from_image(image: &[u8]) -> Self {
        let mut data = vec![0xFF; CARD_SIZE];
        let n = image.len().min(CARD_SIZE);
        data[..n].copy_from_slice(&image[..n]);
        Self {
            data,
            flag: FLAG_NEW,
            state: State::Idle,
            address: 0,
            checksum: 0,
            last_tx: 0,
            buffer: [0; FRAME_SIZE],
            dirty: false,
        }
    }

    /// A freshly formatted, empty card.
    pub fn formatted() -> Self {
        let mut data = vec![0u8; CARD_SIZE];
        let mut frame = |n: usize, f: &dyn Fn(&mut [u8])| {
            let d = &mut data[n * FRAME_SIZE..(n + 1) * FRAME_SIZE];
            f(d);
            d[127] = d[..127].iter().fold(0, |a, &b| a ^ b);
        };
        // Header frame and its write-test copy.
        frame(0, &|d| d[..2].copy_from_slice(b"MC"));
        frame(63, &|d| d[..2].copy_from_slice(b"MC"));
        // Directory: 15 free blocks.
        for n in 1..16 {
            frame(n, &|d| {
                d[0] = 0xA0;
                d[8] = 0xFF;
                d[9] = 0xFF;
            });
        }
        // Broken sector list: no broken sectors.
        for n in 16..36 {
            frame(n, &|d| {
                d[..4].fill(0xFF);
                d[8] = 0xFF;
                d[9] = 0xFF;
            });
        }
        Self::from_image(&data)
    }

    /// The raw card image.
    pub fn image(&self) -> &[u8] {
        &self.data
    }

    pub fn deselect(&mut self) {
        self.state = State::Idle;
    }

    /// Exchange one byte. Returns the reply and whether /ACK follows.
    pub fn exchange(&mut self, tx: u8) -> (u8, bool) {
        let prev = self.last_tx;
        self.last_tx = tx;
        match self.state {
            State::Idle => {
                // Address byte 81h (checked by the port).
                self.state = State::Command;
                (0xFF, true)
            }
            State::Command => {
                self.state = match tx {
                    b'R' => State::Read(0),
                    b'W' => State::Write(0),
                    b'S' => State::GetId(0),
                    _ => State::Done,
                };
                (self.flag, self.state != State::Done)
            }
            State::Read(i) => self.read_step(i, tx, prev),
            State::Write(i) => self.write_step(i, tx, prev),
            State::GetId(i) => {
                const REPLY: [u8; 8] = [0x5A, 0x5D, 0x5C, 0x5D, 0x04, 0x00, 0x00, 0x80];
                self.state = State::GetId(i + 1);
                let r = REPLY.get(i).copied().unwrap_or(0xFF);
                (r, i + 1 < REPLY.len())
            }
            State::Done => (0xFF, false),
        }
    }

    fn read_step(&mut self, i: usize, tx: u8, prev: u8) -> (u8, bool) {
        self.state = State::Read(i + 1);
        match i {
            0 => (0x5A, true),
            1 => (0x5D, true),
            2 => {
                self.address = (tx as u16) << 8;
                (0x00, true)
            }
            3 => {
                self.address |= tx as u16;
                (prev, true)
            }
            4 => (0x5C, true),
            5 => (0x5D, true),
            6 => {
                if self.address >= FRAMES {
                    // Invalid sector: FFh FFh and the transfer ends.
                    self.state = State::Done;
                    return (0xFF, false);
                }
                let off = self.address as usize * FRAME_SIZE;
                self.buffer
                    .copy_from_slice(&self.data[off..off + FRAME_SIZE]);
                self.checksum = (self.address >> 8) as u8 ^ self.address as u8;
                ((self.address >> 8) as u8, true)
            }
            7 => (self.address as u8, true),
            8..=135 => {
                let b = self.buffer[i - 8];
                self.checksum ^= b;
                (b, true)
            }
            136 => (self.checksum, true),
            137 => {
                self.state = State::Done;
                (b'G', false)
            }
            _ => (0xFF, false),
        }
    }

    fn write_step(&mut self, i: usize, tx: u8, prev: u8) -> (u8, bool) {
        self.state = State::Write(i + 1);
        match i {
            0 => (0x5A, true),
            1 => (0x5D, true),
            2 => {
                self.address = (tx as u16) << 8;
                self.checksum = tx;
                (0x00, true)
            }
            3 => {
                self.address |= tx as u16;
                self.checksum ^= tx;
                (prev, true)
            }
            4..=131 => {
                self.buffer[i - 4] = tx;
                self.checksum ^= tx;
                (prev, true)
            }
            132 => {
                // Checksum byte from the console.
                self.checksum ^= tx;
                (prev, true)
            }
            133 => (0x5C, true),
            134 => (0x5D, true),
            135 => {
                self.state = State::Done;
                let end = if self.address >= FRAMES {
                    self.flag |= FLAG_ERROR;
                    0xFF
                } else if self.checksum != 0 {
                    self.flag |= FLAG_ERROR;
                    b'N'
                } else {
                    let off = self.address as usize * FRAME_SIZE;
                    self.data[off..off + FRAME_SIZE].copy_from_slice(&self.buffer);
                    self.flag &= !(FLAG_NEW | FLAG_ERROR);
                    self.dirty = true;
                    b'G'
                };
                (end, false)
            }
            _ => (0xFF, false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn run(card: &mut MemoryCard, tx: &[u8]) -> Vec<(u8, bool)> {
        let r = tx.iter().map(|&b| card.exchange(b)).collect();
        card.deselect();
        r
    }

    #[test]
    fn formatted_header() {
        let card = MemoryCard::formatted();
        assert_eq!(&card.image()[..2], b"MC");
        assert_eq!(card.image()[128], 0xA0);
        // Every frame's last byte is the XOR checksum of the rest.
        for f in 0..64 {
            let d = &card.image()[f * 128..(f + 1) * 128];
            assert_eq!(d[..127].iter().fold(0, |a, &b| a ^ b), d[127], "frame {f}");
        }
    }

    #[test]
    fn write_then_read() {
        let mut card = MemoryCard::formatted();
        let data: Vec<u8> = (0..128).map(|i| i as u8 ^ 0x5A).collect();
        let (msb, lsb) = (0x01u8, 0x23u8);
        let chk = data.iter().fold(msb ^ lsb, |a, &b| a ^ b);
        let mut tx = vec![0x81, b'W', 0, 0, msb, lsb];
        tx.extend(&data);
        tx.extend([chk, 0, 0, 0]);
        let r = run(&mut card, &tx);
        assert_eq!(r[1].0, FLAG_NEW);
        assert_eq!(r.last(), Some(&(b'G', false)));
        assert!(card.dirty);

        let mut tx = vec![0x81, b'R', 0, 0, msb, lsb];
        tx.extend([0u8; 4 + 128 + 2]);
        let r = run(&mut card, &tx);
        assert_eq!(r[1].0, 0, "flag cleared by the write");
        assert_eq!((r[8].0, r[9].0), (msb, lsb));
        let got: Vec<u8> = r[10..138].iter().map(|x| x.0).collect();
        assert_eq!(got, data);
        assert_eq!(r[138].0, chk);
        assert_eq!(r[139], (b'G', false));
    }

    #[test]
    fn bad_checksum_and_sector() {
        let mut card = MemoryCard::formatted();
        let mut tx = vec![0x81, b'W', 0, 0, 0x00, 0x05];
        tx.extend([0u8; 128]);
        tx.extend([0xEE, 0, 0, 0]);
        assert_eq!(run(&mut card, &tx).last().unwrap().0, b'N');
        let mut tx = vec![0x81, b'R', 0, 0, 0x04, 0x00, 0, 0, 0];
        tx.extend([0u8; 4]);
        let r = run(&mut card, &tx);
        assert_eq!(r[8], (0xFF, false));
    }
}

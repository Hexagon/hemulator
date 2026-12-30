//! National Semiconductor DP8390 network interface controller (NIC)
//!
//! The Ethernet chip of the NE1000 and NE2000 cards and of their many
//! successors, such as the RTL8029 on the PCI bus. It keeps received frames in
//! a ring of 256 byte pages in a memory beside it, sends a frame that the
//! system has put there, and moves data between that memory and the system
//! through a port (remote DMA).
//!
//! The chip does not know its bus or its system. It reaches the memory through
//! [`PacketMemory`], and whoever owns it maps the registers, wires
//! [`Dp8390::irq`] and gives it the frames of the network.
//!
//! # Not implemented
//! - Collisions and errors on the wire: every frame arrives whole
//! - The loopback tests of the chip. A frame sent in a loopback mode is not
//!   received again, and it does not leave the chip
//! - The tally counters, which stay at zero
//! - The command "send packet" of the remote DMA
//!
//! # References
//! - National Semiconductor: DP8390D/NS32490D NIC Network Interface
//!   Controller (datasheet), July 1995
//! - National Semiconductor: Writing Drivers for the DP8390 NIC Family of
//!   Ethernet Controllers (AN-874)

use crate::net::MIN_FRAME;

/// The memory with the packets, which the chip addresses with 16 bits
pub trait PacketMemory {
    fn read(&mut self, address: u16) -> u8;
    fn write(&mut self, address: u16, value: u8);
}

/// Command register
mod command {
    pub const STOP: u8 = 0x01;
    pub const START: u8 = 0x02;
    pub const TRANSMIT: u8 = 0x04;
    pub const REMOTE_READ: u8 = 0x08;
    pub const REMOTE_WRITE: u8 = 0x10;
    /// Abort or complete: no remote DMA
    pub const REMOTE_NONE: u8 = 0x20;
    pub const REMOTE: u8 = 0x38;
}

/// Interrupt status register
mod interrupt {
    pub const RECEIVED: u8 = 0x01;
    pub const TRANSMITTED: u8 = 0x02;
    pub const REMOTE_DONE: u8 = 0x40;
    pub const RESET: u8 = 0x80;
}

/// Receive configuration register
mod receive {
    pub const BROADCAST: u8 = 0x04;
    pub const MULTICAST: u8 = 0x08;
    pub const PROMISCUOUS: u8 = 0x10;
    pub const MONITOR: u8 = 0x20;
}

/// Receive status register
mod status {
    pub const RECEIVED: u8 = 0x01;
    /// The frame was for a group or for all
    pub const GROUP: u8 = 0x20;
}

/// Data configuration register: transfers of two bytes
const WORD_TRANSFER: u8 = 0x01;
/// Transmit configuration register: the loopback mode
const LOOPBACK: u8 = 0x06;
/// Transmit status register: sent without a collision
const TRANSMIT_OK: u8 = 0x01;
/// Pages that the longest frame takes with its header
const LONGEST_PAGES: u16 = 6;

#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
pub struct Dp8390 {
    command: u8,
    /// First page of the receive ring, and the page after its last
    page_start: u8,
    page_stop: u8,
    /// The last page that the system has read
    boundary: u8,
    /// The page that the next frame goes to
    current: u8,
    transmit_page: u8,
    transmit_count: u16,
    transmit_status: u8,
    interrupts: u8,
    interrupt_mask: u8,
    remote_address: u16,
    remote_count: u16,
    receive_config: u8,
    receive_status: u8,
    transmit_config: u8,
    data_config: u8,
    /// Physical address (PAR0-5)
    address: [u8; 6],
    /// Which groups are listened to (MAR0-7)
    multicast: [u8; 8],
    /// A later chip that is built on this one, with registers of its own
    variant: Option<Variant>,
}

/// What a chip that contains a DP8390 adds to the registers
#[derive(Debug, Clone, serde::Serialize, serde::Deserialize)]
struct Variant {
    /// Read in place of the remote byte count, page 0, registers 0Ah and 0Bh
    id: [u8; 2],
    /// Read at the end of page 3, registers 0Eh and 0Fh
    chip: [u8; 2],
    /// Page 3, which keeps what is written to it
    config: [u8; 16],
}

impl Default for Dp8390 {
    fn default() -> Self {
        Self::new()
    }
}

/// The checksum of Ethernet over `data`, as the chip counts it for the filter
/// of group addresses
fn crc32(data: &[u8]) -> u32 {
    let mut crc = 0xFFFF_FFFFu32;
    for &byte in data {
        for bit in 0..8 {
            let carry = (crc >> 31) ^ u32::from(byte >> bit & 1);
            crc <<= 1;
            if carry != 0 {
                crc ^= 0x04C1_1DB7;
            }
        }
    }
    crc
}

impl Dp8390 {
    pub fn new() -> Self {
        let mut chip = Self {
            command: 0,
            page_start: 0,
            page_stop: 0,
            boundary: 0,
            current: 0,
            transmit_page: 0,
            transmit_count: 0,
            transmit_status: 0,
            interrupts: 0,
            interrupt_mask: 0,
            remote_address: 0,
            remote_count: 0,
            receive_config: 0,
            receive_status: 0,
            transmit_config: 0,
            data_config: 0,
            address: [0; 6],
            multicast: [0; 8],
            variant: None,
        };
        chip.reset();
        chip
    }

    /// The chip inside a later one that names itself: `id` is read in page 0
    /// at registers 0Ah and 0Bh, and `chip` at the end of a fourth page of
    /// registers for its configuration. That page keeps what is written to it,
    /// without effect.
    pub fn with_identity(mut self, id: [u8; 2], chip: [u8; 2]) -> Self {
        let config = [0; 16];
        self.variant = Some(Variant { id, chip, config });
        self
    }

    /// The reset pin. The buffer pointers and the addresses keep their values.
    pub fn reset(&mut self) {
        self.command = command::STOP | command::REMOTE_NONE;
        self.interrupts = interrupt::RESET;
        self.interrupt_mask = 0;
        self.data_config = 0x04;
        self.transmit_config = 0;
        self.receive_config = 0;
        self.remote_count = 0;
    }

    /// The interrupt pin
    pub fn irq(&self) -> bool {
        self.interrupts & self.interrupt_mask & 0x7F != 0
    }

    fn page(&self) -> u8 {
        self.command >> 6
    }

    fn is_running(&self) -> bool {
        self.command & command::STOP == 0
    }

    /// Whether transfers through the data port are two bytes wide
    pub fn word_transfer(&self) -> bool {
        self.data_config & WORD_TRANSFER != 0
    }

    /// Read a register, 0 to 15
    pub fn read(&mut self, register: u8) -> u8 {
        let register = register & 15;
        if register == 0 {
            return self.command;
        }
        match (self.page(), register) {
            (0, 0x01) => self.transmit_address().to_le_bytes()[0],
            (0, 0x02) => self.transmit_address().to_le_bytes()[1],
            (0, 0x03) => self.boundary,
            (0, 0x04) => self.transmit_status,
            // No collisions
            (0, 0x05) => 0,
            (0, 0x07) => self.interrupts,
            (0, 0x08) => self.remote_address.to_le_bytes()[0],
            (0, 0x09) => self.remote_address.to_le_bytes()[1],
            (0, 0x0C) => self.receive_status,
            // The tally counters
            (0, 0x0D..=0x0F) => 0,
            (1, 0x01..=0x06) => self.address[usize::from(register) - 1],
            (1, 0x07) => self.current,
            (1, 0x08..=0x0F) => self.multicast[usize::from(register) - 8],
            (2, 0x01) => self.page_start,
            (2, 0x02) => self.page_stop,
            (2, 0x04) => self.transmit_page,
            (2, 0x0C) => self.receive_config | 0xC0,
            (2, 0x0D) => self.transmit_config | 0xE0,
            (2, 0x0E) => self.data_config | 0x80,
            (2, 0x0F) => self.interrupt_mask | 0x80,
            _ => match (&self.variant, self.page(), register) {
                (Some(variant), 0, 0x0A | 0x0B) => variant.id[usize::from(register) - 0x0A],
                (Some(variant), 3, 0x0E | 0x0F) => variant.chip[usize::from(register) - 0x0E],
                (Some(variant), 3, _) => variant.config[usize::from(register)],
                _ => 0xFF,
            },
        }
    }

    fn transmit_address(&self) -> u16 {
        u16::from(self.transmit_page) << 8
    }

    /// Write a register. A frame that this sends is returned.
    pub fn write(
        &mut self,
        register: u8,
        value: u8,
        memory: &mut impl PacketMemory,
    ) -> Option<Vec<u8>> {
        let register = register & 15;
        if register == 0 {
            return self.write_command(value, memory);
        }
        let low = |word: &mut u16| *word = *word & 0xFF00 | u16::from(value);
        let high = |word: &mut u16| *word = *word & 0x00FF | u16::from(value) << 8;
        match (self.page(), register) {
            (0, 0x01) => self.page_start = value,
            (0, 0x02) => self.page_stop = value,
            (0, 0x03) => self.boundary = value,
            (0, 0x04) => self.transmit_page = value,
            (0, 0x05) => low(&mut self.transmit_count),
            (0, 0x06) => high(&mut self.transmit_count),
            // The reset bit follows the state of the chip
            (0, 0x07) => self.interrupts &= !(value & 0x7F),
            (0, 0x08) => low(&mut self.remote_address),
            (0, 0x09) => high(&mut self.remote_address),
            (0, 0x0A) => low(&mut self.remote_count),
            (0, 0x0B) => high(&mut self.remote_count),
            (0, 0x0C) => self.receive_config = value & 0x3F,
            (0, 0x0D) => self.transmit_config = value & 0x1F,
            (0, 0x0E) => self.data_config = value & 0x7F,
            (0, 0x0F) => self.interrupt_mask = value & 0x7F,
            (1, 0x01..=0x06) => self.address[usize::from(register) - 1] = value,
            (1, 0x07) => self.current = value,
            (1, 0x08..=0x0F) => self.multicast[usize::from(register) - 8] = value,
            (3, _) => {
                if let Some(variant) = &mut self.variant {
                    variant.config[usize::from(register)] = value;
                }
            }
            _ => {}
        }
        None
    }

    fn write_command(&mut self, value: u8, memory: &mut impl PacketMemory) -> Option<Vec<u8>> {
        // The transmit bit stays until the frame is sent, which is at once
        self.command = value & !command::TRANSMIT;
        if value & command::STOP != 0 {
            self.interrupts |= interrupt::RESET;
            return None;
        }
        if value & command::START != 0 {
            self.interrupts &= !interrupt::RESET;
        }
        let transfers = value & (command::REMOTE_READ | command::REMOTE_WRITE) != 0;
        if transfers && value & command::REMOTE_NONE == 0 && self.remote_count == 0 {
            self.interrupts |= interrupt::REMOTE_DONE;
        }
        if value & command::TRANSMIT == 0 {
            return None;
        }
        let start = self.transmit_address();
        let bytes = 0..self.transmit_count;
        let frame: Vec<u8> = bytes.map(|i| memory.read(start.wrapping_add(i))).collect();
        self.transmit_status = TRANSMIT_OK;
        self.interrupts |= interrupt::TRANSMITTED;
        let on_the_wire = self.transmit_config & LOOPBACK == 0 && !frame.is_empty();
        on_the_wire.then_some(frame)
    }

    // --------------------------------------------------------------
    // Remote DMA: the data port of the card
    // --------------------------------------------------------------

    fn remote(&self, direction: u8) -> bool {
        self.command & command::REMOTE == direction
    }

    fn remote_step(&mut self) {
        self.remote_address = self.remote_address.wrapping_add(1);
        // Reading past the end of the ring goes on at its start
        if self.remote_address == u16::from(self.page_stop) << 8 {
            self.remote_address = u16::from(self.page_start) << 8;
        }
        self.remote_count = self.remote_count.saturating_sub(1);
        if self.remote_count == 0 {
            self.interrupts |= interrupt::REMOTE_DONE;
        }
    }

    /// The system reads a byte from the memory through the data port
    pub fn remote_read(&mut self, memory: &mut impl PacketMemory) -> u8 {
        if !self.remote(command::REMOTE_READ) {
            return 0xFF;
        }
        let value = memory.read(self.remote_address);
        self.remote_step();
        value
    }

    /// The system writes a byte to the memory through the data port
    pub fn remote_write(&mut self, value: u8, memory: &mut impl PacketMemory) {
        if self.remote(command::REMOTE_WRITE) && self.remote_count > 0 {
            memory.write(self.remote_address, value);
            self.remote_step();
        }
    }

    // --------------------------------------------------------------
    // Receiving
    // --------------------------------------------------------------

    fn ring(&self) -> Option<(u16, u16)> {
        let (start, stop) = (u16::from(self.page_start), u16::from(self.page_stop));
        (start < stop).then_some((start, stop))
    }

    /// Whether a frame from the network would be listened to now. A chip that
    /// is stopped loses what arrives.
    pub fn is_listening(&self) -> bool {
        self.is_running() && self.transmit_config & LOOPBACK == 0 && self.ring().is_some()
    }

    /// Whether the ring has room for the longest frame. The network waits with
    /// the next frame until it has, so the ring never overflows.
    pub fn has_room(&self) -> bool {
        let Some((start, stop)) = self.ring() else {
            return false;
        };
        let (current, boundary) = (u16::from(self.current), u16::from(self.boundary));
        let free = if current < boundary {
            boundary - current
        } else {
            (stop - start).saturating_sub(current - boundary)
        };
        free > LONGEST_PAGES
    }

    /// Tell software again that there are frames, when the ring is full. A driver may
    /// have cleared the interrupt between looking at the ring and the arrival of the
    /// frames in it. With a network that waits, no further frame would set it again.
    pub fn remind(&mut self) {
        self.interrupts |= interrupt::RECEIVED;
    }

    /// Whether the chip listens to the address that a frame is for
    fn accepts(&self, to: &[u8]) -> bool {
        if to[0] & 1 == 0 {
            return self.receive_config & receive::PROMISCUOUS != 0 || to == self.address;
        }
        if to == [0xFF; 6] {
            return self.receive_config & receive::BROADCAST != 0;
        }
        if self.receive_config & receive::MULTICAST == 0 {
            return false;
        }
        let index = (crc32(to) >> 26) as usize;
        self.multicast[index >> 3] & (1 << (index & 7)) != 0
    }

    /// A frame arrives from the network, without its checksum. True if it was
    /// put in the ring.
    pub fn receive(&mut self, frame: &[u8], memory: &mut impl PacketMemory) -> bool {
        let Some((start, stop)) = self.ring() else {
            return false;
        };
        if !self.is_listening() || frame.len() < 14 || !self.accepts(&frame[..6]) {
            return false;
        }
        // In monitor mode frames are counted, not stored
        if self.receive_config & receive::MONITOR != 0 || !self.has_room() {
            return false;
        }
        let length = frame.len().max(MIN_FRAME);
        // With the header of four bytes
        let total = (length + 4) as u16;
        let mut next = u16::from(self.current) + total.div_ceil(256);
        if next >= stop {
            next -= stop - start;
        }
        self.receive_status = status::RECEIVED;
        if frame[0] & 1 != 0 {
            self.receive_status |= status::GROUP;
        }
        let [low, high] = total.to_le_bytes();
        let header = [self.receive_status, next as u8, low, high];
        let padding = std::iter::repeat_n(0, length - frame.len());
        let bytes = header.into_iter().chain(frame.iter().copied());
        let mut address = u16::from(self.current) << 8;
        for byte in bytes.chain(padding) {
            memory.write(address, byte);
            address = address.wrapping_add(1);
            if address == stop << 8 {
                address = start << 8;
            }
        }
        self.current = next as u8;
        self.interrupts |= interrupt::RECEIVED;
        true
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    struct Memory(Vec<u8>);

    impl PacketMemory for Memory {
        fn read(&mut self, address: u16) -> u8 {
            self.0[usize::from(address)]
        }
        fn write(&mut self, address: u16, value: u8) {
            self.0[usize::from(address)] = value;
        }
    }

    const OWN: [u8; 6] = [2, 0x48, 0x4D, 1, 2, 3];

    /// A chip that is set up as a driver does it: the ring in pages 46h to 7Fh
    fn started() -> (Dp8390, Memory) {
        let mut chip = Dp8390::new();
        let mut memory = Memory(vec![0; 0x10000]);
        let mut write = |register, value| {
            assert!(chip.write(register, value, &mut memory).is_none());
        };
        write(0x00, 0x21);
        write(0x0E, 0x49);
        write(0x0C, 0x04);
        write(0x0D, 0x00);
        write(0x01, 0x46);
        write(0x02, 0x80);
        write(0x03, 0x46);
        write(0x07, 0xFF);
        write(0x0F, 0x0B);
        write(0x00, 0x61);
        for (i, byte) in OWN.into_iter().enumerate() {
            write(1 + i as u8, byte);
        }
        write(0x07, 0x47);
        write(0x00, 0x22);
        (chip, memory)
    }

    fn frame(to: [u8; 6], length: usize) -> Vec<u8> {
        let mut frame = to.to_vec();
        frame.extend((6..length).map(|i| i as u8));
        frame
    }

    #[test]
    fn after_a_reset_the_chip_is_stopped() {
        let mut chip = Dp8390::new();
        assert_eq!(chip.read(0), 0x21);
        assert_eq!(chip.read(7), 0x80);
        assert!(!chip.irq() && !chip.is_listening());
        let (mut chip, mut memory) = started();
        assert_eq!(chip.read(7), 0, "started");
        assert!(chip.is_listening() && chip.word_transfer());
        chip.write(0, 0x62, &mut memory);
        assert_eq!(chip.read(1), OWN[0]);
        assert_eq!(chip.read(7), 0x47);
        chip.write(0, 0xA2, &mut memory);
        assert_eq!((chip.read(1), chip.read(2)), (0x46, 0x80));
    }

    #[test]
    fn a_frame_is_sent_from_the_memory() {
        let (mut chip, mut memory) = started();
        let content = frame([0xFF; 6], 70);
        // Remote write to page 40h
        for (register, value) in [(0x0A, 70), (0x0B, 0), (0x08, 0), (0x09, 0x40), (0, 0x12)] {
            chip.write(register, value, &mut memory);
        }
        for &byte in &content {
            chip.remote_write(byte, &mut memory);
        }
        assert_eq!(chip.read(7), 0x40, "remote DMA is done");
        assert!(!chip.irq(), "it is masked");
        chip.remote_write(0xEE, &mut memory);
        assert_eq!(memory.0[0x4000 + 70], 0);
        chip.write(7, 0x40, &mut memory);
        for (register, value) in [(0x04, 0x40), (0x05, 70), (0x06, 0)] {
            chip.write(register, value, &mut memory);
        }
        let sent = chip.write(0, 0x26, &mut memory);
        assert_eq!(sent, Some(content));
        assert_eq!(chip.read(0), 0x22, "the transmit bit is clear again");
        assert_eq!((chip.read(4), chip.read(7)), (1, 0x02));
        assert!(chip.irq());
        chip.write(7, 0x02, &mut memory);
        assert!(!chip.irq());
        // In a loopback mode nothing leaves the chip
        chip.write(0x0D, 0x02, &mut memory);
        assert_eq!(chip.write(0, 0x26, &mut memory), None);
        assert_eq!(chip.read(7), 0x02);
    }

    #[test]
    fn a_received_frame_goes_to_the_ring_with_a_header() {
        let (mut chip, mut memory) = started();
        let content = frame(OWN, 300);
        assert!(chip.receive(&content, &mut memory));
        assert!(chip.irq());
        assert_eq!(chip.read(7), 0x01);
        assert_eq!(chip.read(0x0C), 0x01);
        chip.write(0, 0x62, &mut memory);
        assert_eq!(chip.read(7), 0x49, "two pages further");
        chip.write(0, 0x22, &mut memory);
        // Read it as a driver does
        for (register, value) in [(0x0A, 4), (0x0B, 0), (0x08, 0), (0x09, 0x47), (0, 0x0A)] {
            chip.write(register, value, &mut memory);
        }
        let header: Vec<u8> = (0..4).map(|_| chip.remote_read(&mut memory)).collect();
        assert_eq!(header, [0x01, 0x49, 0x30, 0x01]);
        assert_eq!(chip.read(7) & 0x40, 0x40);
        assert_eq!(chip.remote_read(&mut memory), content[0]);
        assert_eq!(memory.0[0x4704..0x4704 + 300], content[..]);

        // A short frame is filled up, and one to all is marked
        assert!(chip.receive(&frame([0xFF; 6], 20), &mut memory));
        assert_eq!(memory.0[0x4900..0x4904], [0x21, 0x4A, 64, 0]);
        assert_eq!(memory.0[0x4904 + 20..0x4904 + 60], [0; 40]);
    }

    #[test]
    fn the_ring_wraps_and_never_overflows() {
        let (mut chip, mut memory) = started();
        let content = frame(OWN, 1514);
        // 58 pages, and a frame takes 6
        let mut count = 0;
        while chip.has_room() {
            assert!(chip.receive(&content, &mut memory));
            count += 1;
        }
        assert_eq!(count, 9);
        assert!(!chip.receive(&content, &mut memory));
        // The driver has read all but the last
        chip.write(3, 0x46 + 6 * 8, &mut memory);
        assert!(chip.receive(&content, &mut memory));
        chip.write(0, 0x62, &mut memory);
        assert_eq!(chip.read(7), 0x47 + 60 - 58);
        // The frame went around the end of the ring
        let begin = 0x4700 + 9 * 6 * 256;
        assert_eq!(memory.0[begin..begin + 4], [0x01, 0x49, 0xEE, 0x05]);
        assert_eq!(memory.0[begin + 4..0x8000], content[..0x8000 - begin - 4]);
        assert_eq!(
            memory.0[0x4600..0x4610],
            content[0x8000 - begin - 4..][..16]
        );
        assert_eq!(memory.0[0x8000], 0);
    }

    #[test]
    fn only_frames_for_the_card_are_taken() {
        let (mut chip, mut memory) = started();
        let other = [2, 0, 0, 0, 0, 9];
        // The filter has 64 bits, and this address has number 31
        let group = [1, 0, 0x5E, 0, 0, 1];
        assert_eq!(crc32(&group) >> 26, 31);
        assert!(!chip.receive(&frame(other, 60), &mut memory));
        assert!(!chip.receive(&frame(group, 60), &mut memory));
        assert!(!chip.receive(&frame(OWN, 10), &mut memory), "too short");
        chip.write(0x0C, 0x10, &mut memory);
        assert!(chip.receive(&frame(other, 60), &mut memory));
        assert!(!chip.receive(&frame([0xFF; 6], 60), &mut memory));
        assert!(!chip.receive(&frame(group, 60), &mut memory));
        chip.write(0x0C, 0x08, &mut memory);
        assert!(!chip.receive(&frame(group, 60), &mut memory));
        chip.write(0, 0x62, &mut memory);
        chip.write(0x08 + 3, 0x80, &mut memory);
        chip.write(0, 0x22, &mut memory);
        assert!(chip.receive(&frame(group, 60), &mut memory));
        assert_eq!(chip.read(0x0C), 0x21);
        // Monitor mode, and a stopped chip
        chip.write(0x0C, 0x24, &mut memory);
        assert!(!chip.receive(&frame([0xFF; 6], 60), &mut memory));
        chip.write(0x0C, 0x04, &mut memory);
        chip.write(0, 0x21, &mut memory);
        assert_eq!(chip.read(7) & 0x80, 0x80);
        assert!(!chip.receive(&frame([0xFF; 6], 60), &mut memory));
    }
}

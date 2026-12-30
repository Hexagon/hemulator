//! Novell NE2000 compatible Ethernet card for the ISA bus
//!
//! A [`Dp8390`] with 32 KB of packet memory, a small ROM with the address of
//! the card, a data port and a reset port. Nearly every system of its time has
//! a driver for it: DOS (packet driver, NDIS and ODI), Windows 3.11, Windows 95
//! and later, OS/2 and Linux.
//!
//! The card takes 32 ports. The system chooses where, connects [`Ne2000::irq`]
//! to an interrupt line and calls [`Ne2000::advance`] as time passes.
//!
//! | Port | |
//! | --- | --- |
//! | 00h-0Fh | Registers of the DP8390 |
//! | 10h-17h | Data port: the memory of the card through remote DMA, one or two bytes wide |
//! | 18h-1Fh | Reset port: reading it resets the card |
//!
//! | Address in the card | |
//! | --- | --- |
//! | 0000h-001Fh | ROM: each byte of the address twice, then `57h` four times, which marks a 16-bit card |
//! | 4000h-BFFFh | Packet memory |
//!
//! # Not implemented
//! - Jumpers and the software configuration of later clones: the system gives
//!   the card its ports and its interrupt line
//! - A boot ROM
//!
//! # References
//! - Novell: NE2000 (assembly 810-149) schematics and the NE2000 driver sources
//!   of the Crynwr packet driver collection
//! - National Semiconductor: DP8390D/NS32490D datasheet, and "DP839EB-ATN
//!   IBM PC-AT Compatible DP83901 SNIC Serial Network Interface Controller
//!   Evaluation Board" (AN-729), the reference design that the card follows

use crate::dp8390::{Dp8390, PacketMemory};
use crate::net::{MacAddress, NetworkLink, Unplugged};

const RAM_START: u16 = 0x4000;
const RAM_SIZE: usize = 0x8000;
/// What a byte of a frame takes on the wire at 10 Mbit/s
const BYTE_NS: u64 = 800;
/// Preamble, checksum and the gap between two frames, in bytes
const FRAME_OVERHEAD: u64 = 24;

#[derive(serde::Serialize, serde::Deserialize)]
struct Memory {
    rom: [u8; 32],
    #[serde(with = "crate::serde_state::blob_array")]
    ram: Box<[u8; RAM_SIZE]>,
}

impl Memory {
    fn new(address: MacAddress) -> Self {
        let mut rom = [0x57; 32];
        for (i, byte) in address.0.into_iter().enumerate() {
            rom[i * 2..i * 2 + 2].fill(byte);
        }
        // Nothing between the address and the mark
        rom[12..28].fill(0);
        Self {
            rom,
            ram: Box::new([0; RAM_SIZE]),
        }
    }

    fn ram(address: u16) -> Option<usize> {
        let index = usize::from(address.checked_sub(RAM_START)?);
        (index < RAM_SIZE).then_some(index)
    }
}

impl PacketMemory for Memory {
    fn read(&mut self, address: u16) -> u8 {
        match Self::ram(address) {
            Some(index) => self.ram[index],
            None if address < 32 => self.rom[usize::from(address)],
            None => 0xFF,
        }
    }

    fn write(&mut self, address: u16, value: u8) {
        if let Some(index) = Self::ram(address) {
            self.ram[index] = value;
        }
    }
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Ne2000 {
    chip: Dp8390,
    memory: Memory,
    /// Not saved: connect the card again after loading a state
    #[serde(skip, default = "unplugged")]
    link: Box<dyn NetworkLink>,
    address: MacAddress,
    /// Time until the wire is free for the next frame to the card
    busy_ns: u64,
}

fn unplugged() -> Box<dyn NetworkLink> {
    Box::new(Unplugged)
}

impl Ne2000 {
    /// A card with the address `address` and no cable
    pub fn new(address: MacAddress) -> Self {
        Self {
            chip: Dp8390::new(),
            memory: Memory::new(address),
            link: Box::new(Unplugged),
            address,
            busy_ns: 0,
        }
    }

    /// The same card around a chip that names itself, see
    /// [`Dp8390::with_identity`]
    pub fn with_chip_identity(mut self, id: [u8; 2], chip: [u8; 2]) -> Self {
        self.chip = self.chip.with_identity(id, chip);
        self
    }

    /// The address in the ROM of the card
    pub fn address(&self) -> MacAddress {
        self.address
    }

    /// Plug the cable into something else
    pub fn connect(&mut self, link: Box<dyn NetworkLink>) {
        self.link = link;
    }

    pub fn link(&self) -> &dyn NetworkLink {
        &*self.link
    }

    pub fn link_mut(&mut self) -> &mut dyn NetworkLink {
        &mut *self.link
    }

    /// The interrupt line of the card
    pub fn irq(&self) -> bool {
        self.chip.irq()
    }

    /// Read a port, 0 to 31
    pub fn read(&mut self, port: u8) -> u8 {
        match port & 0x1F {
            port @ 0x00..=0x0F => self.chip.read(port),
            0x10..=0x17 => {
                let low = self.chip.remote_read(&mut self.memory);
                // The chip moves a word when it is set up for that, also when
                // the system only takes half of it
                if self.chip.word_transfer() {
                    self.chip.remote_read(&mut self.memory);
                }
                low
            }
            _ => {
                self.chip.reset();
                0
            }
        }
    }

    /// Write a port, 0 to 31
    pub fn write(&mut self, port: u8, value: u8) {
        match port & 0x1F {
            port @ 0x00..=0x0F => {
                if let Some(frame) = self.chip.write(port, value, &mut self.memory) {
                    self.link.send(&frame);
                }
            }
            0x10..=0x17 => {
                self.chip.remote_write(value, &mut self.memory);
                if self.chip.word_transfer() {
                    self.chip.remote_write(0, &mut self.memory);
                }
            }
            // Only reading resets
            _ => {}
        }
    }

    /// Read two bytes at once. Only the data port is that wide.
    pub fn read_word(&mut self, port: u8) -> u16 {
        match port & 0x1F {
            0x10..=0x17 => {
                let low = self.chip.remote_read(&mut self.memory);
                let high = self.chip.remote_read(&mut self.memory);
                u16::from_le_bytes([low, high])
            }
            _ => u16::from_le_bytes([self.read(port), self.read(port.wrapping_add(1))]),
        }
    }

    pub fn write_word(&mut self, port: u8, value: u16) {
        let [low, high] = value.to_le_bytes();
        match port & 0x1F {
            0x10..=0x17 => {
                self.chip.remote_write(low, &mut self.memory);
                self.chip.remote_write(high, &mut self.memory);
            }
            _ => {
                self.write(port, low);
                self.write(port.wrapping_add(1), high);
            }
        }
    }

    /// Let time pass: frames arrive at the speed of the wire
    pub fn advance(&mut self, ns: u64) {
        self.link.advance(ns);
        let mut left = ns;
        loop {
            if self.busy_ns > left {
                self.busy_ns -= left;
                return;
            }
            left -= self.busy_ns;
            self.busy_ns = 0;
            // A stopped card hears nothing. One whose ring is full lets the
            // network wait, as a busy wire does.
            if self.chip.is_listening() && !self.chip.has_room() {
                self.chip.remind();
                return;
            }
            let Some(frame) = self.link.receive() else {
                return;
            };
            self.chip.receive(&frame, &mut self.memory);
            self.busy_ns = (frame.len() as u64 + FRAME_OVERHEAD) * BYTE_NS;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryLink;

    const OWN: MacAddress = MacAddress([2, 0x48, 0x4D, 1, 2, 3]);

    /// What a driver does to find and start the card
    fn started() -> (Ne2000, MemoryLink) {
        let mut card = Ne2000::new(OWN);
        let (near, far) = MemoryLink::pair();
        card.connect(Box::new(near));
        // Reset, and wait for it in the status
        let value = card.read(0x1F);
        card.write(0x1F, value);
        assert_eq!(card.read(0x07) & 0x80, 0x80);
        for (port, value) in [
            (0x00, 0x21),
            (0x0E, 0x49),
            (0x0A, 0),
            (0x0B, 0),
            (0x0C, 0x04),
            (0x0D, 0x02),
            (0x01, 0x46),
            (0x02, 0xC0),
            (0x03, 0x46),
            (0x07, 0xFF),
            (0x0F, 0x03),
        ] {
            card.write(port, value);
        }
        card.write(0x00, 0x61);
        for i in 0..6 {
            card.write(1 + i, OWN.0[usize::from(i)]);
        }
        card.write(0x07, 0x47);
        card.write(0x00, 0x22);
        card.write(0x0D, 0x00);
        (card, far)
    }

    fn remote(card: &mut Ne2000, address: u16, count: u16, command: u8) {
        let ([address_low, address_high], [low, high]) =
            (address.to_le_bytes(), count.to_le_bytes());
        for (port, value) in [
            (0x0A, low),
            (0x0B, high),
            (0x08, address_low),
            (0x09, address_high),
            (0x00, command),
        ] {
            card.write(port, value);
        }
    }

    #[test]
    fn the_rom_has_the_address() {
        let (mut card, _far) = started();
        remote(&mut card, 0, 32, 0x0A);
        let rom: Vec<u16> = (0..16).map(|_| card.read_word(0x10)).collect();
        for (i, byte) in OWN.0.into_iter().enumerate() {
            assert_eq!(rom[i], u16::from(byte) * 0x0101);
        }
        assert_eq!(rom[14..], [0x5757, 0x5757]);
        assert_eq!(card.read(0x07) & 0x40, 0x40);
        assert_eq!(card.address(), OWN);
    }

    #[test]
    fn frames_go_both_ways_through_the_cable() {
        let (mut card, mut far) = started();
        let mut out: Vec<u8> = vec![0xFF; 6];
        out.extend(OWN.0);
        out.extend((0..52).map(|i| i as u8));
        remote(&mut card, 0x4000, 64, 0x12);
        for pair in out.chunks(2) {
            card.write_word(0x10, u16::from_le_bytes([pair[0], pair[1]]));
        }
        for (port, value) in [(0x04, 0x40), (0x05, 64), (0x06, 0), (0x00, 0x26)] {
            card.write(port, value);
        }
        assert_eq!(far.receive(), Some(out));
        assert!(card.irq());
        card.write(0x07, 0xFF);
        assert!(!card.irq());

        let mut back = OWN.0.to_vec();
        back.extend((0..94).map(|i| i as u8));
        far.send(&back);
        far.send(&back);
        assert!(!card.irq(), "nothing arrives before time passes");
        card.advance(1000);
        assert!(card.irq());
        remote(&mut card, 0x4700, 104, 0x0A);
        let header = [card.read_word(0x10), card.read_word(0x10)];
        assert_eq!(header, [0x4801, 104]);
        let words = (0..50).map(|_| card.read_word(0x10));
        let read: Vec<u8> = words.flat_map(u16::to_le_bytes).collect();
        assert_eq!(read, back);
        // The second frame comes when the first has passed on the wire
        card.write(0x00, 0x62);
        assert_eq!(card.read(0x07), 0x48);
        card.advance(50_000);
        assert_eq!(card.read(0x07), 0x48);
        card.advance(50_000);
        assert_eq!(card.read(0x07), 0x49);
    }

    #[test]
    fn a_full_ring_lets_the_network_wait() {
        let (mut card, mut far) = started();
        let mut frame = OWN.0.to_vec();
        frame.resize(1514, 7);
        for _ in 0..45 {
            far.send(&frame);
        }
        card.advance(1_000_000_000);
        card.write(0x00, 0x62);
        // 122 pages hold 20 frames
        assert_eq!(card.read(0x07), 0xBF);
        // A driver that clears the interrupt and forgets to read them is told again.
        card.write(0x00, 0x22);
        card.write(0x07, 0xFF);
        assert_eq!(card.read(0x07) & 1, 0);
        card.advance(1000);
        assert_eq!(card.read(0x07) & 1, 1);
        // The driver catches up
        card.write(0x00, 0x22);
        card.write(0x03, 0xBE);
        card.advance(1_000_000_000);
        card.write(0x00, 0x62);
        assert_eq!(card.read(0x07), 0xBD);
        // A stopped card loses what arrives
        card.write(0x00, 0x21);
        card.advance(1_000_000_000);
        card.write(0x00, 0x22);
        card.write(0x03, 0xBC);
        card.advance(1_000_000_000);
        card.write(0x00, 0x62);
        assert_eq!(card.read(0x07), 0xBD);
        card.write(0x00, 0x22);
        far.send(&frame);
        card.advance(1_000_000_000);
        card.write(0x00, 0x62);
        assert_eq!(card.read(0x07), 0x49);
    }

    #[test]
    fn reading_the_reset_port_stops_the_card() {
        let (mut card, _far) = started();
        assert_eq!(card.read(0x07) & 0x80, 0);
        card.read(0x18);
        assert_eq!(card.read(0x00), 0x21);
        assert_eq!(card.read(0x07), 0x80);
    }
}

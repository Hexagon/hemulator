//! Realtek RTL8139C, an Ethernet card for the PCI bus with 100 Mbit/s
//!
//! The chip moves frames itself (bus master). Software gives it four places to
//! send from and a ring in the memory to put received frames in, so the processor
//! needs a few accesses for each frame instead of one for every four bytes.
//!
//! The system maps the 256 registers where the base address registers of
//! [`pci_function`] say, as ports (0) and as memory (1), and connects interrupt
//! pin A of the slot, see [`PciDevice`].
//!
//! - Sending: a descriptor is a start address (TSAD) and a status (TSD). Writing
//!   the length into the status clears OWN, which gives the frame to the chip. The
//!   chip takes the four in turn, sets OWN and TOK and raises TOK in ISR.
//! - Receiving: a frame goes into the ring after four bytes with its status and
//!   length, and has its checksum behind it. The next one starts at a multiple of
//!   four. CBR is where the chip writes and CAPR is where software reads, less 16.
//!
//! A frame is sent when it is handed over, and frames arrive at the speed of the
//! wire. When the ring is full, the network waits as a busy wire does, so there is
//! no overflow. ROK is then set again, since software that has cleared it without
//! reading the ring would never hear of the frames: no further one arrives.
//!
//! Windows XP and Linux (`8139too`) have a driver for it.
//!
//! # Not implemented
//! - The C+ mode of the RTL8139C+ with descriptors in memory
//! - Early interrupts, which come before the whole frame is there, and the interrupt
//!   when CAPR is written while the ring is empty
//! - Power management: the chip does not say that it has it, and wakes nothing
//! - Vital product data, a boot ROM, flow control, and frames with errors
//!
//! # References
//! - Realtek: RTL8139D(L) data sheet, revision 1.11 (2001). It lists the versions of
//!   the family. The RTL8139C has the same registers.
//! - Realtek: RTL8139(A/B) Programming Guide, version 0.1 (1999). ISR is as it says:
//!   writing a 1 clears a bit. The data sheet has it the other way round.

use crate::eeprom_93c::Eeprom93c;
use crate::net::{checksum, MacAddress, NetworkLink, Unplugged, MAX_FRAME, MIN_FRAME};
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{DeviceMemory, Master, PciDevice};

const REALTEK: u16 = 0x10EC;
const DEVICE: u16 = 0x8139;

/// Offsets of the registers
mod register {
    pub const ADDRESS: usize = 0x00;
    pub const ADDRESS_END: usize = 0x06;
    pub const MULTICAST: usize = 0x08;
    pub const SEND_STATUS: usize = 0x10;
    pub const SEND_START: usize = 0x20;
    pub const RING_START: usize = 0x30;
    pub const RING_START_END: usize = 0x34;
    pub const COMMAND: usize = 0x37;
    pub const READ_ADDRESS: usize = 0x38;
    pub const WRITE_ADDRESS: usize = 0x3A;
    pub const INTERRUPT_MASK: usize = 0x3C;
    pub const INTERRUPT_STATUS: usize = 0x3E;
    pub const SEND_CONFIG: usize = 0x40;
    pub const RECEIVE_CONFIG: usize = 0x44;
    pub const TIMER: usize = 0x48;
    pub const MISSED: usize = 0x4C;
    pub const EEPROM: usize = 0x50;
    pub const CONFIG_0: usize = 0x51;
    pub const CONFIG_1: usize = 0x52;
    pub const TIMER_INTERRUPT: usize = 0x54;
    pub const MEDIA_STATUS: usize = 0x58;
    pub const CONFIG_3: usize = 0x59;
    pub const REVISION: usize = 0x5E;
    pub const SEND_SUMMARY: usize = 0x60;
    pub const PHY_CONTROL: usize = 0x62;
    pub const PHY_STATUS: usize = 0x64;
    pub const PHY_OWN_ABILITY: usize = 0x66;
    pub const PHY_OTHER_ABILITY: usize = 0x68;
    pub const PHY_EXPANSION: usize = 0x6A;
    pub const PHY_EXPANSION_END: usize = 0x6C;
}

/// Bits of a send status (TSD)
mod send {
    pub const LENGTH: u32 = 0x1FFF;
    pub const OWN: u32 = 1 << 13;
    pub const UNDERRUN: u32 = 1 << 14;
    pub const OK: u32 = 1 << 15;
    pub const THRESHOLD: u32 = 0x003F_0000;
    pub const ABORTED: u32 = 1 << 30;
}

/// Bits of the command register
mod command {
    pub const BUFFER_EMPTY: u8 = 0x01;
    pub const SEND: u8 = 0x04;
    pub const RECEIVE: u8 = 0x08;
    pub const RESET: u8 = 0x10;
}

/// Bits of the interrupt status and mask
mod interrupt {
    pub const RECEIVED: u16 = 0x0001;
    pub const SENT: u16 = 0x0004;
    pub const SEND_ERROR: u16 = 0x0008;
    /// The link has changed.
    pub const LINK: u16 = 0x0020;
    pub const TIMER: u16 = 0x4000;
    pub const ALL: u16 = 0xE07F;
}

/// Bits of the receive configuration
mod receive {
    pub const ALL: u32 = 0x01;
    pub const OWN: u32 = 0x02;
    pub const MULTICAST: u32 = 0x04;
    pub const BROADCAST: u32 = 0x08;
    /// A frame goes on after the end of the ring instead of at its start.
    pub const NO_WRAP: u32 = 0x80;
}

/// Bits of the status before a received frame
mod status {
    pub const OK: u16 = 0x0001;
    pub const BROADCAST: u16 = 0x2000;
    pub const OWN: u16 = 0x4000;
    pub const MULTICAST: u16 = 0x8000;
}

/// Bits 30 to 22 of the send configuration name the chip.
const VERSION_MASK: u32 = 0x7CC0_0000;
const RTL8139C: u32 = 0x7400_0000;
const LOOPBACK: u32 = 0x0006_0000;
/// The operating modes in the EEPROM register
const MODE_PROGRAM: u8 = 0x80;
const MODE_LOAD: u8 = 0x40;
const MODES: u8 = 0xC0;
/// Bits of the PHY control register
const PHY_RESET: u16 = 0x8000;
const PHY_100: u16 = 0x2000;
const PHY_NEGOTIATE: u16 = 0x1000;
const PHY_RESTART: u16 = 0x0200;
const PHY_FULL_DUPLEX: u16 = 0x0100;

/// The timer counts clocks of the PCI bus.
const TIMER_HZ: u64 = 33_000_000;
const SECOND_NS: u64 = 1_000_000_000;
/// Preamble, checksum and the gap between two frames, in bytes
const FRAME_OVERHEAD: u64 = 24;
/// Status, length and checksum of a frame in the ring
const RING_OVERHEAD: usize = 8;

fn unplugged() -> Box<dyn NetworkLink> {
    Box::new(Unplugged)
}

#[derive(serde::Serialize, serde::Deserialize)]
pub struct Rtl8139 {
    /// The address in the EEPROM
    address: MacAddress,
    /// The address that it answers to, which software can change
    own: [u8; 6],
    multicast: [u8; 8],
    send_status: [u32; 4],
    send_start: [u32; 4],
    /// The descriptor that is sent next
    next: u8,
    ring_start: u32,
    command: u8,
    /// Where software reads, as an offset in the ring
    read_at: u16,
    /// Where the next frame goes
    write_at: u16,
    interrupts: u16,
    mask: u16,
    send_config: u32,
    receive_config: u32,
    /// Time since the timer was 0
    timer_ns: u64,
    timer_limit: u32,
    eeprom: Eeprom93c,
    eeprom_control: u8,
    /// The registers from 52h that only keep their value
    config: [u8; register::REVISION - register::CONFIG_1],
    phy_control: u16,
    phy_ability: u16,
    /// Not saved: connect the card again after loading a state
    #[serde(skip, default = "unplugged")]
    link: Box<dyn NetworkLink>,
    /// Whether the cable was plugged in when software last could notice it
    was_up: bool,
    /// Time until the wire is free for the next frame to the card
    busy_ns: u64,
    /// A frame that came back in the loopback test
    looped: Option<Vec<u8>>,
}

/// The configuration space of the card as it is after a reset
pub fn pci_function() -> Function {
    let identity = Identity {
        vendor: REALTEK,
        device: DEVICE,
        // An Ethernet controller
        class: 0x02_0000,
        revision: 0x10,
    };
    let memory = Region::Memory {
        size: 256,
        prefetchable: false,
    };
    let mut function = Function::new(identity)
        .with_bar(0, Region::Io { size: 256 })
        .with_bar(1, memory);
    // Its regions and its access to the memory can be turned on.
    function.set_writable(0x04, &[0x07]);
    // Medium speed of address decoding
    function.set(0x06, &[0x00, 0x02]);
    // The subsystem is the chip itself
    function.set(0x2C, &REALTEK.to_le_bytes());
    function.set(0x2E, &DEVICE.to_le_bytes());
    // Interrupt pin A, and the times that it wants the bus for and waits for it at most
    function.set(0x3D, &[1, 0x20, 0x20]);
    function
}

/// What is in the EEPROM of a card, by words
fn eeprom(address: MacAddress) -> Eeprom93c {
    let [a, b, c, d, e, f] = address.0;
    let pair = |low, high| u16::from_le_bytes([low, high]);
    let words = [
        // Marks the contents as valid
        0x8129,
        REALTEK,
        DEVICE,
        REALTEK,
        DEVICE,
        pair(0x20, 0x20),
        // Negotiates its speed
        pair(0x10, 0x00),
        pair(a, b),
        pair(c, d),
        pair(e, f),
        // CONFIG0 and CONFIG1
        pair(0x10, 0x0C),
    ];
    let mut chip = Eeprom93c::new_93c46();
    let bytes: Vec<u8> = words.iter().flat_map(|word| word.to_be_bytes()).collect();
    chip.load(&bytes);
    chip
}

impl Rtl8139 {
    /// A card with the address `address` and no cable
    pub fn new(address: MacAddress) -> Self {
        let mut card = Self {
            address,
            own: address.0,
            multicast: [0; 8],
            send_status: [0; 4],
            send_start: [0; 4],
            next: 0,
            ring_start: 0,
            command: 0,
            read_at: 0,
            write_at: 0,
            interrupts: 0,
            mask: 0,
            send_config: 0,
            receive_config: 0,
            timer_ns: 0,
            timer_limit: 0,
            eeprom: eeprom(address),
            eeprom_control: 0,
            config: [0; register::REVISION - register::CONFIG_1],
            phy_control: PHY_NEGOTIATE,
            phy_ability: 0x01E1,
            link: unplugged(),
            was_up: false,
            busy_ns: 0,
            looped: None,
        };
        card.reset();
        card
    }

    /// The address in the EEPROM of the card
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

    /// The interrupt pin
    pub fn irq(&self) -> bool {
        self.interrupts & self.mask != 0
    }

    /// The reset of the command register. It leaves the addresses alone.
    fn reset(&mut self) {
        self.send_status = [send::OWN; 4];
        self.next = 0;
        self.command = 0;
        (self.read_at, self.write_at) = (0, 0);
        (self.interrupts, self.mask) = (0, 0);
        (self.send_config, self.receive_config) = (0, 0);
        (self.timer_ns, self.timer_limit) = (0, 0);
        self.busy_ns = 0;
        self.looped = None;
    }

    fn ring_size(&self) -> usize {
        0x2000 << (self.receive_config >> 11 & 3)
    }

    /// Bytes that software has not read yet
    fn unread(&self) -> usize {
        (self.write_at as usize).wrapping_sub(self.read_at as usize) & (self.ring_size() - 1)
    }

    /// Room in the ring. It is never filled up: that would look like an empty one.
    fn has_room(&self, frame: usize) -> bool {
        let needed = (frame + RING_OVERHEAD).next_multiple_of(4);
        self.unread() + needed < self.ring_size()
    }

    fn is_100(&self) -> bool {
        self.phy_control & (PHY_NEGOTIATE | PHY_100) != 0
    }

    fn wants(&self, frame: &[u8]) -> Option<u16> {
        let to = &frame[..6];
        let has = |bit| self.receive_config & bit != 0;
        if to == MacAddress::BROADCAST.0 {
            return has(receive::BROADCAST).then_some(status::BROADCAST);
        }
        if to[0] & 1 != 0 {
            let index = (checksum(to).reverse_bits() ^ u32::MAX) >> 26;
            let is_listed = self.multicast[index as usize >> 3] & 1 << (index & 7) != 0;
            return (has(receive::MULTICAST) && is_listed).then_some(status::MULTICAST);
        }
        let is_own = to == self.own;
        let physical = if is_own { status::OWN } else { 0 };
        (has(receive::ALL) || is_own && has(receive::OWN)).then_some(physical)
    }

    /// Put a frame in the ring. There is room for it.
    fn receive(&mut self, frame: &[u8], memory: &mut dyn DeviceMemory) {
        if frame.len() < 14 || frame.len() > MAX_FRAME {
            return;
        }
        let Some(kind) = self.wants(frame) else {
            return;
        };
        let mut data = Vec::with_capacity(MAX_FRAME + RING_OVERHEAD);
        let length = frame.len().max(MIN_FRAME) + 4;
        data.extend((kind | status::OK).to_le_bytes());
        data.extend((length as u16).to_le_bytes());
        data.extend(frame);
        data.resize(length, 0);
        data.extend(checksum(&data[4..]).to_le_bytes());

        let (size, at) = (self.ring_size(), self.write_at as usize);
        // The bit means nothing with the largest ring.
        let goes_on = self.receive_config & receive::NO_WRAP != 0 && size < 0x1_0000;
        let first = if goes_on {
            data.len()
        } else {
            data.len().min(size - at)
        };
        let (head, tail) = data.split_at(first);
        let start = self.ring_start;
        memory.write_memory(start.wrapping_add(at as u32) as u64, head);
        if !tail.is_empty() {
            memory.write_memory(start as u64, tail);
        }
        self.write_at = ((at + data.len()).next_multiple_of(4) & (size - 1)) as u16;
        self.interrupts |= interrupt::RECEIVED;
    }

    /// Send what software has handed over.
    fn send_waiting(&mut self, memory: &mut dyn DeviceMemory) {
        while self.command & command::SEND != 0 {
            let next = self.next as usize;
            let status = self.send_status[next];
            if status & send::OWN != 0 {
                return;
            }
            let length = (status & send::LENGTH) as usize;
            let mut result = send::OWN;
            if length > MAX_FRAME {
                result |= send::ABORTED;
                self.interrupts |= interrupt::SEND_ERROR;
            } else {
                let mut frame = vec![0; length];
                memory.read_memory(self.send_start[next] as u64, &mut frame);
                frame.resize(length.max(MIN_FRAME), 0);
                if self.send_config & LOOPBACK == LOOPBACK {
                    self.looped = Some(frame);
                } else {
                    self.link.send(&frame);
                }
                result |= send::OK;
                self.interrupts |= interrupt::SENT;
            }
            self.send_status[next] = status | result;
            self.next = (self.next + 1) % 4;
        }
    }

    /// Everything that needs the memory
    fn work(&mut self, ns: u64, memory: &mut dyn DeviceMemory) {
        self.send_waiting(memory);
        let is_listening = self.command & command::RECEIVE != 0;
        if let Some(frame) = self.looped.take() {
            if is_listening && self.has_room(frame.len()) {
                self.receive(&frame, memory);
            }
        }
        let mut left = ns;
        while self.busy_ns <= left {
            left -= self.busy_ns;
            self.busy_ns = 0;
            if is_listening && !self.has_room(MAX_FRAME) {
                self.interrupts |= interrupt::RECEIVED;
                return;
            }
            let Some(frame) = self.link.receive() else {
                return;
            };
            let byte_ns = if self.is_100() { 80 } else { 800 };
            self.busy_ns = (frame.len() as u64 + FRAME_OVERHEAD) * byte_ns;
            // A stopped card hears nothing.
            if is_listening {
                self.receive(&frame, memory);
            }
        }
        self.busy_ns -= left;
    }

    fn timer(&self) -> u64 {
        (self.timer_ns as u128 * TIMER_HZ as u128 / SECOND_NS as u128) as u64
    }

    fn pass_time(&mut self, ns: u64) {
        let before = self.timer();
        self.timer_ns += ns;
        let limit = self.timer_limit as u64;
        if limit != 0 && (before + 1..=self.timer()).contains(&limit) {
            self.interrupts |= interrupt::TIMER;
        }
        // The counter has 32 bits.
        if self.timer() > u32::MAX as u64 {
            self.timer_ns = 0;
        }
        if self.link.is_up() != self.was_up {
            self.was_up = !self.was_up;
            self.interrupts |= interrupt::LINK;
        }
        self.link.advance(ns);
    }

    /// Bit 0 to 3: OWN of each descriptor, then aborted, underrun and sent
    fn send_summary(&self) -> u16 {
        let bits = [send::OWN, send::ABORTED, send::UNDERRUN, send::OK];
        let set = bits.iter().enumerate().flat_map(|(kind, bit)| {
            let statuses = self.send_status.iter().enumerate();
            statuses.map(move |(i, status)| ((status & bit != 0) as u16) << (kind * 4 + i))
        });
        set.sum()
    }

    fn read(&self, offset: usize) -> u8 {
        let long = |value: u32| value.to_le_bytes()[offset & 3];
        let short = |value: u16| value.to_le_bytes()[offset & 1];
        let is_up = self.link.is_up();
        match offset {
            register::ADDRESS..register::ADDRESS_END => self.own[offset],
            register::MULTICAST..register::SEND_STATUS => {
                self.multicast[offset - register::MULTICAST]
            }
            register::SEND_STATUS..register::SEND_START => long(self.send_status[offset >> 2 & 3]),
            register::SEND_START..register::RING_START => long(self.send_start[offset >> 2 & 3]),
            register::RING_START..register::RING_START_END => long(self.ring_start),
            register::COMMAND => {
                let is_empty = self.unread() == 0;
                self.command | if is_empty { command::BUFFER_EMPTY } else { 0 }
            }
            register::READ_ADDRESS..register::WRITE_ADDRESS => short(self.read_at.wrapping_sub(16)),
            register::WRITE_ADDRESS..register::INTERRUPT_MASK => short(self.write_at),
            register::INTERRUPT_MASK..register::INTERRUPT_STATUS => short(self.mask),
            register::INTERRUPT_STATUS..register::SEND_CONFIG => short(self.interrupts),
            register::SEND_CONFIG..register::RECEIVE_CONFIG => {
                long(self.send_config & !VERSION_MASK | RTL8139C)
            }
            register::RECEIVE_CONFIG..register::TIMER => long(self.receive_config),
            register::TIMER..register::MISSED => long(self.timer() as u32),
            register::EEPROM => {
                let output = self.eeprom_control & MODES == MODE_PROGRAM && self.eeprom.output();
                self.eeprom_control & 0xCE | output as u8
            }
            register::CONFIG_0 => 0x10,
            // The registers are ports and memory.
            register::CONFIG_1 => self.config[0] & 0xF2 | 0x0C,
            register::TIMER_INTERRUPT..register::MEDIA_STATUS => long(self.timer_limit),
            register::MEDIA_STATUS => {
                let flow = self.config[offset - register::CONFIG_1] & 0xC0;
                flow | (!is_up as u8) << 2 | (!self.is_100() as u8) << 3
            }
            register::REVISION => 0x10,
            register::CONFIG_3..register::REVISION => self.config[offset - register::CONFIG_1],
            register::SEND_SUMMARY..register::PHY_CONTROL => short(self.send_summary()),
            register::PHY_CONTROL..register::PHY_STATUS => {
                let agreed = match self.phy_control & PHY_NEGOTIATE != 0 && is_up {
                    true => PHY_100 | PHY_FULL_DUPLEX,
                    false => 0,
                };
                short(self.phy_control | agreed)
            }
            // It can do 10 and 100 Mbit/s, both also in full duplex. Bit 2: the link is up,
            // and bit 5: that was negotiated
            register::PHY_STATUS..register::PHY_OWN_ABILITY => {
                let negotiated = is_up && self.phy_control & PHY_NEGOTIATE != 0;
                short(0x7809 | (is_up as u16) << 2 | (negotiated as u16) << 5)
            }
            register::PHY_OWN_ABILITY..register::PHY_OTHER_ABILITY => short(self.phy_ability),
            register::PHY_OTHER_ABILITY..register::PHY_EXPANSION => {
                short(if is_up { 0x41E1 } else { 0 })
            }
            register::PHY_EXPANSION..register::PHY_EXPANSION_END => short(is_up as u16),
            // Among them the counters for errors, which do not happen here
            _ => 0,
        }
    }

    /// Write a byte. What a wider access starts begins with its last byte.
    fn write(&mut self, offset: usize, value: u8) {
        let long = |old: u32| {
            let shift = 8 * (offset as u32 & 3);
            old & !(0xFF << shift) | (value as u32) << shift
        };
        let short = |old: u16| {
            let shift = 8 * (offset as u32 & 1);
            old & !(0xFF << shift) | (value as u16) << shift
        };
        match offset {
            register::ADDRESS..register::ADDRESS_END => self.own[offset] = value,
            register::MULTICAST..register::SEND_STATUS => {
                self.multicast[offset - register::MULTICAST] = value;
            }
            register::SEND_STATUS..register::SEND_START => {
                let status = &mut self.send_status[offset >> 2 & 3];
                const WRITABLE: u32 = send::LENGTH | send::OWN | send::THRESHOLD;
                *status = *status & !WRITABLE | long(*status) & WRITABLE;
                // The byte with OWN and the upper part of the length
                if offset & 3 == 1 {
                    *status &= WRITABLE;
                }
            }
            register::SEND_START..register::RING_START => {
                let start = &mut self.send_start[offset >> 2 & 3];
                *start = long(*start);
            }
            register::RING_START..register::RING_START_END => {
                self.ring_start = long(self.ring_start);
                (self.read_at, self.write_at) = (0, 0);
            }
            register::COMMAND => {
                if value & command::RESET != 0 {
                    self.reset();
                    return;
                }
                let before = self.command;
                self.command = value & (command::SEND | command::RECEIVE);
                if self.command & !before & command::RECEIVE != 0 {
                    (self.read_at, self.write_at) = (0, 0);
                }
            }
            register::READ_ADDRESS..register::WRITE_ADDRESS => {
                self.read_at = short(self.read_at.wrapping_sub(16)).wrapping_add(16);
            }
            register::INTERRUPT_MASK..register::INTERRUPT_STATUS => {
                self.mask = short(self.mask) & interrupt::ALL;
            }
            register::INTERRUPT_STATUS..register::SEND_CONFIG => {
                self.interrupts &= !short(0);
            }
            register::SEND_CONFIG..register::RECEIVE_CONFIG => {
                self.send_config = long(self.send_config);
            }
            register::RECEIVE_CONFIG..register::TIMER => {
                self.receive_config = long(self.receive_config) & 0x0F03_FFBF;
            }
            register::TIMER..register::MISSED => self.timer_ns = 0,
            register::EEPROM => self.write_eeprom(value),
            register::TIMER_INTERRUPT..register::MEDIA_STATUS => {
                self.timer_limit = long(self.timer_limit);
            }
            register::CONFIG_1 | register::MEDIA_STATUS..register::REVISION => {
                self.config[offset - register::CONFIG_1] = value;
            }
            register::PHY_CONTROL..register::PHY_STATUS => {
                self.phy_control = short(self.phy_control) & !PHY_RESTART;
                if self.phy_control & PHY_RESET != 0 {
                    self.phy_control = PHY_NEGOTIATE;
                }
            }
            register::PHY_OWN_ABILITY..register::PHY_OTHER_ABILITY => {
                self.phy_ability = short(self.phy_ability);
            }
            _ => {}
        }
    }

    fn write_eeprom(&mut self, value: u8) {
        self.eeprom_control = value;
        match value & MODES {
            MODE_PROGRAM => {
                let bit = |n: u8| value >> n & 1 != 0;
                self.eeprom.set_pins(bit(3), bit(2), bit(1));
            }
            MODE_LOAD => {
                // As after switching on
                for (i, byte) in self.eeprom.save().skip(14).take(6).enumerate() {
                    // Words come with the upper byte first.
                    self.own[i ^ 1] = byte;
                }
                self.eeprom_control = 0;
                self.reset();
            }
            _ => {
                self.eeprom.set_pins(false, false, false);
            }
        }
    }

    fn read_all(&self, offset: u32, data: &mut [u8]) {
        for (offset, byte) in (offset as usize..).zip(data) {
            *byte = self.read(offset);
        }
    }

    fn write_all(&mut self, offset: u32, data: &[u8], memory: Master) {
        for (offset, byte) in (offset as usize..).zip(data) {
            self.write(offset, *byte);
        }
        if let Some(memory) = memory {
            self.send_waiting(memory);
        }
    }
}

impl PciDevice for Rtl8139 {
    fn read_ports(&mut self, _region: usize, offset: u32, data: &mut [u8]) {
        self.read_all(offset, data);
    }

    fn write_ports(&mut self, _region: usize, offset: u32, data: &[u8], memory: Master) {
        self.write_all(offset, data, memory);
    }

    fn read_region(&self, _region: usize, offset: u32, data: &mut [u8]) {
        self.read_all(offset, data);
    }

    fn write_region(&mut self, _region: usize, offset: u32, data: &[u8], memory: Master) {
        self.write_all(offset, data, memory);
    }

    fn advance(&mut self, ns: u64, memory: Master) {
        self.pass_time(ns);
        if let Some(memory) = memory {
            self.work(ns, memory);
        }
    }

    fn interrupts(&self) -> u8 {
        self.irq() as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryLink;

    const OWN: MacAddress = MacAddress([2, 0x48, 0x4D, 1, 2, 3]);
    const RING: u32 = 0x1000;
    const SEND: u32 = 0x8000;

    struct Memory(Vec<u8>);

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            let at = address as usize;
            data.copy_from_slice(&self.0[at..at + data.len()]);
        }

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            let at = address as usize;
            self.0[at..at + data.len()].copy_from_slice(data);
        }
    }

    struct Machine {
        card: Rtl8139,
        memory: Memory,
        far: MemoryLink,
    }

    impl Machine {
        /// What a driver does to start the card, with a ring of 8 KB
        fn new(receive_config: u32) -> Self {
            let mut card = Rtl8139::new(OWN);
            let (near, far) = MemoryLink::pair();
            card.connect(Box::new(near));
            let memory = Memory(vec![0; 0x1_0000]);
            let mut machine = Self { card, memory, far };
            machine.write(0x37, &[0x10]);
            assert_eq!(machine.read::<1>(0x37), [0x01], "the reset is over");
            machine.write(0x30, &RING.to_le_bytes());
            machine.write(0x37, &[0x0C]);
            machine.write(0x44, &receive_config.to_le_bytes());
            machine.pass(1);
            machine.write(0x3E, &[0xFF, 0xFF]);
            machine.write(0x3C, &[0x05, 0x00]);
            machine
        }

        fn read<const N: usize>(&mut self, offset: u32) -> [u8; N] {
            let (mut ports, mut memory) = ([0; N], [0; N]);
            self.card.read_region(1, offset, &mut memory);
            self.card.read_ports(0, offset, &mut ports);
            assert_eq!(ports, memory);
            ports
        }

        fn word(&mut self, offset: u32) -> u16 {
            u16::from_le_bytes(self.read(offset))
        }

        fn long(&mut self, offset: u32) -> u32 {
            u32::from_le_bytes(self.read(offset))
        }

        fn write(&mut self, offset: u32, data: &[u8]) {
            self.card
                .write_ports(0, offset, data, Some(&mut self.memory));
        }

        fn pass(&mut self, ns: u64) {
            self.card.advance(ns, Some(&mut self.memory));
        }

        /// The status, the length and the data of the frame at an offset in the ring
        fn received(&self, at: usize) -> (u16, Vec<u8>) {
            let ring = &self.memory.0[RING as usize + at..];
            let word = |at: usize| u16::from_le_bytes([ring[at], ring[at + 1]]);
            (word(0), ring[4..4 + word(2) as usize].to_vec())
        }
    }

    fn frame(to: [u8; 6], length: usize) -> Vec<u8> {
        let mut frame = to.to_vec();
        frame.extend((6..length).map(|i| i as u8));
        frame
    }

    #[test]
    fn the_checksum_is_that_of_the_standard() {
        assert_eq!(checksum(b"123456789"), 0xCBF4_3926);
    }

    #[test]
    fn four_descriptors_send_in_turn() {
        let mut machine = Machine::new(0);
        assert_eq!(machine.word(0x60), 0x000F, "all belong to software");
        for i in 0..6u32 {
            let out = frame([0xFF; 6], 70 + i as usize);
            let (start, number) = (SEND + i * 0x100, i % 4);
            machine.memory.write_memory(start as u64, &out);
            machine.write(0x20 + number * 4, &start.to_le_bytes());
            machine.write(0x10 + number * 4, &((70 + i) | (3 << 16)).to_le_bytes());
            assert_eq!(machine.far.receive(), Some(out));
            let status = machine.long(0x10 + number * 4);
            assert_eq!(status, 0x0003_A000 | (70 + i), "sent, with its length");
            assert_eq!(machine.card.interrupts(), 1);
            assert_eq!(machine.word(0x3E), 0x0004);
            machine.write(0x3E, &[0x04, 0x00]);
            assert_eq!(machine.card.interrupts(), 0);
        }
        assert_eq!(machine.word(0x60), 0xF00F);
        // A short one is filled up. This time software writes a byte at a time.
        machine.memory.0[SEND as usize..][..60].fill(0x55);
        machine.write(0x28, &SEND.to_le_bytes());
        for (i, byte) in 20u32.to_le_bytes().into_iter().enumerate() {
            machine.write(0x18 + i as u32, &[byte]);
        }
        let sent = machine.far.receive().unwrap();
        assert_eq!(sent, [[0x55; 20].to_vec(), vec![0; 40]].concat());
        assert_eq!(machine.far.receive(), None);
    }

    #[test]
    fn sending_waits_until_the_chip_may_use_the_memory() {
        let mut machine = Machine::new(0);
        machine.memory.0[SEND as usize..][..64].fill(7);
        for (offset, value) in [(0x20, SEND), (0x10, 64)] {
            machine
                .card
                .write_ports(0, offset, &u32::to_le_bytes(value), None);
        }
        machine.card.advance(1000, None);
        assert_eq!(machine.far.receive(), None);
        assert_eq!(machine.word(0x60), 0x000E);
        machine.pass(1);
        assert_eq!(machine.far.receive(), Some(vec![7; 64]));
        // Longer than any frame
        machine.write(0x14, &2000u32.to_le_bytes());
        assert_eq!(machine.far.receive(), None);
        assert_eq!(machine.word(0x3E), 0x000C);
        assert_eq!(machine.long(0x14) & send::ABORTED, send::ABORTED);
    }

    #[test]
    fn frames_arrive_in_the_ring_at_the_speed_of_the_wire() {
        // For the own address and for all
        let mut machine = Machine::new(0x0A);
        let (first, second) = (frame(OWN.0, 101), frame([0xFF; 6], 60));
        for frame in [&first, &frame([4; 6], 60), &second] {
            machine.far.send(frame);
        }
        machine.pass(100);
        assert_eq!(machine.card.interrupts(), 1);
        assert_eq!([machine.word(0x38), machine.word(0x3A)], [0xFFF0, 112]);
        let (status, data) = machine.received(0);
        assert_eq!((status, data.len()), (0x4001, 105));
        assert_eq!(data[..101], first);
        assert_eq!(data[101..], checksum(&first).to_le_bytes());
        machine.write(0x3E, &[0x01, 0x00]);
        // (101 + 24) bytes at 100 Mbit/s are 10 µs, and the frame for another card 6.7 µs
        machine.pass(16_000);
        assert_eq!(machine.word(0x3A), 112);
        machine.pass(1_000);
        assert_eq!(machine.word(0x3A), 180);
        assert_eq!(machine.received(112).0, 0x2001);
        assert_eq!(machine.read::<1>(0x37), [0x0C]);
        // Software has read both.
        machine.write(0x38, &(180u16 - 16).to_le_bytes());
        assert_eq!(machine.read::<1>(0x37), [0x0D]);
    }

    #[test]
    fn a_full_ring_lets_the_network_wait_and_goes_round() {
        for no_wrap in [false, true] {
            let mut machine = Machine::new(0x02 | (no_wrap as u32) << 7);
            let sent = frame(OWN.0, 1514);
            for _ in 0..8 {
                machine.far.send(&sent);
            }
            machine.pass(SECOND_NS);
            // Each takes 1524 bytes with its status and checksum, so there are five.
            assert_eq!(machine.word(0x3A), 5 * 1524);
            // Software that forgets to read them is told again.
            machine.write(0x3E, &[0xFF, 0xFF]);
            assert_eq!(machine.word(0x3E), 0);
            machine.pass(1000);
            assert_eq!(machine.word(0x3E), 1);
            machine.write(0x38, &(3 * 1524u16 - 16).to_le_bytes());
            machine.pass(SECOND_NS);
            assert_eq!(machine.word(0x3A), 8 * 1524 - 0x2000);
            // The sixth is at the end of the ring. The rest of it is at the start of
            // the ring or after its end.
            let at = RING as usize + 5 * 1524;
            let first = 0x2000 - 5 * 1524;
            let rest = if no_wrap { RING + 0x2000 } else { RING } as usize;
            let memory = &machine.memory.0;
            let read = [&memory[at..at + first], &memory[rest..][..1522 - first]].concat();
            assert_eq!(read[4..1518], sent);
            assert_eq!(read[1518..], checksum(&sent).to_le_bytes());
        }
    }

    #[test]
    fn groups_go_through_the_filter() {
        // 01:00:5E:00:00:01, all hosts, has the number 31, as in the DP8390
        let group = frame([1, 0, 0x5E, 0, 0, 1], 60);
        let mut machine = Machine::new(0x04);
        machine.far.send(&group);
        machine.pass(1_000_000);
        assert_eq!(machine.word(0x3A), 0);
        machine.write(0x08, &[0, 0, 0, 0x80]);
        machine.far.send(&group);
        machine.pass(1_000_000);
        assert_eq!(machine.received(0).0, 0x8001);
    }

    /// The driver of Windows tests the card this way.
    #[test]
    fn loopback_gives_a_frame_back() {
        let mut machine = Machine::new(0x0F);
        machine.write(0x40, &LOOPBACK.to_le_bytes());
        let out = frame([8; 6], 64);
        machine.memory.write_memory(SEND as u64, &out);
        machine.write(0x20, &SEND.to_le_bytes());
        machine.write(0x10, &64u32.to_le_bytes());
        machine.pass(1);
        assert_eq!(machine.far.receive(), None);
        assert_eq!(machine.word(0x3E), 0x0005);
        assert_eq!(machine.received(0).1[..64], out);
    }

    #[test]
    fn the_eeprom_has_the_address() {
        let mut machine = Machine::new(0);
        let mut word = |address: u32| {
            let mut send = |bits: u32, count: u32| {
                let mut value = 0;
                for bit in (0..count).rev() {
                    let pins = 0x88 | ((bits >> bit & 1) as u8 * 2);
                    machine.write(0x50, &[pins]);
                    machine.write(0x50, &[pins | 4]);
                    value = value << 1 | (machine.read::<1>(0x50)[0] & 1) as u16;
                }
                value
            };
            // Start, read, and six bits of address
            send(0b110 << 6 | address, 9);
            let value = send(0, 16);
            machine.write(0x50, &[0]);
            value
        };
        assert_eq!(word(0), 0x8129);
        let address: Vec<u8> = (7..10).flat_map(|i| word(i).to_le_bytes()).collect();
        assert_eq!(address, OWN.0);
        // Software gives it another one, and the chip loads the old one again.
        machine.write(0x00, &[2, 0, 0, 1]);
        assert_eq!(machine.read(0x00), [2, 0, 0, 1, 2, 3]);
        machine.write(0x50, &[0x40]);
        assert_eq!(machine.read(0x00), OWN.0);
        assert_eq!(machine.read::<1>(0x50), [0]);
    }

    #[test]
    fn software_sees_the_link_and_the_version() {
        let mut machine = Machine::new(0);
        assert_eq!(machine.long(0x40), 0x7400_0000);
        assert_eq!(machine.read::<1>(0x58), [0], "100 Mbit/s, and a link");
        assert_eq!(machine.word(0x64), 0x782D);
        assert_eq!(machine.word(0x62), 0x3100);
        machine.write(0x3C, &[0x20, 0]);
        machine.card.connect(Box::new(Unplugged));
        machine.pass(1);
        assert_eq!(machine.card.interrupts(), 1);
        assert_eq!(machine.read::<1>(0x58), [0x04]);
        assert_eq!(machine.word(0x64), 0x7809);
    }

    #[test]
    fn the_timer_counts_clocks_of_the_bus() {
        let mut machine = Machine::new(0);
        machine.write(0x3C, &[0, 0x40]);
        machine.write(0x54, &330u32.to_le_bytes());
        machine.write(0x48, &[0; 4]);
        machine.pass(9_990);
        assert_eq!(machine.long(0x48), 329);
        assert_eq!(machine.card.interrupts(), 0);
        machine.pass(20);
        assert_eq!(machine.card.interrupts(), 1);
        machine.write(0x3E, &[0, 0x40]);
        machine.pass(1_000_000);
        assert_eq!(machine.card.interrupts(), 0, "once for each round");
    }

    #[test]
    fn a_state_has_everything_but_the_cable() {
        let mut machine = Machine::new(0x0A);
        machine.far.send(&frame(OWN.0, 100));
        machine.pass(1000);
        let state = serde_json::to_value(&machine.card).unwrap();
        let card: Rtl8139 = serde_json::from_value(state.clone()).unwrap();
        assert_eq!(serde_json::to_value(&card).unwrap(), state);
        assert_eq!(card.interrupts(), 1);
        assert!(!card.link().is_up());
    }

    #[test]
    fn the_function_asks_for_ports_and_memory() {
        let mut function = pci_function();
        assert_eq!(function.read_dword(0x00), 0x8139_10EC);
        assert_eq!(function.read_dword(0x08), 0x0200_0010);
        for register in 0x10..0x18 {
            function.write(register, 0xFF);
        }
        assert_eq!(function.read_dword(0x10), 0xFFFF_FF01);
        assert_eq!(function.read_dword(0x14), 0xFFFF_FF00);
        assert_eq!(function.read(0x3D), 1);
    }
}

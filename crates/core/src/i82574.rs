//! Intel 82574L: a gigabit network card for PCI Express
//!
//! Systems of today have a driver for it: Linux calls it e1000e, and Windows has one since
//! Windows 8. Software makes rings of descriptors in the memory, which say where a frame is or
//! can go. The card moves the frames itself, and writes back what it is done with. It cuts
//! large pieces of TCP data into frames and adds checksums, so software does neither.
//!
//! The machine puts [`I82574::function`] on its bus and connects the
//! [`PciDevice`]. The cable is a [`NetworkLink`].
//!
//! Frames are sent at once when software has written the end of the ring. What comes is looked
//! for when time passes. Nothing waits to have fewer interrupts.
//!
//! # Not implemented
//! - Interrupts other than messages (MSI-X)
//! - Received headers in a buffer of their own (packet split), several rings for what is
//!   received (RSS): all goes to the first one, and checksums of what is received: the card
//!   says that it has not looked at them
//! - Tags for virtual networks, time stamps, waking the machine, management and the counters
//! - The ports, and the flash. The card says that it has an EEPROM.
//! - Save states
//!
//! # References
//! - Intel 82574 GbE Controller Family Datasheet, revision 3.4 (317694)
//! - For the numbers of the PHY: IEEE 802.3, clause 22, and its data sheet by Marvell

use crate::msix::MsiX;
use crate::net::{MacAddress, NetworkLink, Unplugged, MIN_FRAME};
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{DeviceMemory, Master, PciDevice};
use std::cell::Cell;

const MEMORY_SIZE: u32 = 0x2_0000;
/// The base address registers
const REGISTERS: usize = 0;
const MESSAGES: usize = 3;
const MESSAGES_SIZE: u32 = 0x4000;
const INTERRUPTS: usize = 5;

/// Capabilities in the configuration space
const MSI_X: u8 = 0xA0;
const EXPRESS: u8 = 0xE0;

const DESCRIPTOR: usize = 16;
/// The most that is collected for a frame or for a piece that is cut into frames
const MOST_DATA: usize = 0x4_0000;
/// The most descriptors or frames at a time, so that the others get their turn
const MOST_WORK: usize = 4096;
const MOST_RECEIVED: usize = 256;

/// Offsets of the registers
mod register {
    pub const CONTROL: u32 = 0x0000;
    pub const STATUS: u32 = 0x0008;
    pub const EEPROM: u32 = 0x0010;
    pub const EEPROM_READ: u32 = 0x0014;
    pub const CONTROL_MORE: u32 = 0x0018;
    pub const PHY: u32 = 0x0020;
    pub const CAUSES: u32 = 0x00C0;
    pub const CAUSES_SET: u32 = 0x00C8;
    pub const MASK_SET: u32 = 0x00D0;
    pub const MASK_CLEAR: u32 = 0x00D8;
    pub const CLEAR_WHEN_SENT: u32 = 0x00DC;
    pub const MASK_WHEN_SENT: u32 = 0x00E0;
    pub const VECTORS: u32 = 0x00E4;
    pub const RECEIVE: u32 = 0x0100;
    pub const SEND: u32 = 0x0400;
    pub const MANAGEMENT: u32 = 0x1010;
    pub const RECEIVE_RING: u32 = 0x2800;
    pub const SEND_RINGS: [u32; 2] = [0x3800, 0x3900];
    pub const COUNTERS: std::ops::Range<u32> = 0x4000..0x4128;
    pub const RECEIVE_FORMAT: u32 = 0x5008;
    pub const GROUPS: u32 = 0x5200;
    pub const ADDRESSES: u32 = 0x5400;
}

/// From the start of a ring
mod ring {
    pub const HIGH: u32 = 0x04;
    pub const SIZE: u32 = 0x08;
    pub const HEAD: u32 = 0x10;
    pub const TAIL: u32 = 0x18;
    /// Number of bits that the head and the tail have
    pub const POSITION: u32 = 0xFFFF;
}

/// Causes of interrupts
mod cause {
    pub const SENT: u32 = 1;
    pub const LINK: u32 = 1 << 2;
    pub const RECEIVED: u32 = 1 << 7;
    pub const PHY: u32 = 1 << 9;
    pub const RECEIVE_RINGS: [u32; 2] = [1 << 20, 1 << 21];
    pub const SEND_RINGS: [u32; 2] = [1 << 22, 1 << 23];
    pub const OTHER: u32 = 1 << 24;
    pub const ASSERTED: u32 = 1 << 31;
    /// Those that have a message of their own with MSI-X
    pub const RINGS: u32 = 0xF << 20;
}

mod control {
    pub const NO_MASTER: u32 = 1 << 2;
    pub const RESET: u32 = 1 << 26;
    /// In the second register: mask causes as they are sent, or as they are read
    pub const MASKS_SENT: u32 = 1 << 24;
    pub const MASKS_READ: u32 = 1 << 27;
}

mod receive {
    pub const ON: u32 = 1 << 1;
    pub const ALL: u32 = 1 << 3;
    pub const ALL_GROUPS: u32 = 1 << 4;
    pub const BROADCAST: u32 = 1 << 15;
    pub const LARGE_BUFFERS: u32 = 1 << 25;
    pub const NO_CHECKSUM: u32 = 1 << 26;
}

/// Registers of the PHY
mod phy {
    pub const CONTROL: u8 = 0;
    pub const STATUS: u8 = 1;
    pub const CHIP_STATUS: u8 = 17;
    /// The address that it has
    pub const ADDRESS: u32 = 1;
    pub const RESET: u16 = 1 << 15;
    pub const START_OVER: u16 = 1 << 9;
}

/// What a descriptor to send says, in the byte for commands
mod command {
    pub const END: u8 = 1;
    /// Legacy descriptors: add a checksum. The others: cut into frames
    pub const CHECKSUM: u8 = 1 << 2;
    pub const CUT: u8 = 1 << 2;
    pub const REPORT: u8 = 1 << 3;
    pub const IS_NEW: u8 = 1 << 5;
}

/// What the descriptor for the next frames says about their headers
#[derive(Debug, Clone, Copy, Default)]
struct Headers {
    /// For the checksum of IP and that of TCP or UDP: where it begins, where it goes, and
    /// the last byte that it is for (0: the last one of the frame)
    ip: [usize; 3],
    transport: [usize; 3],
    is_tcp: bool,
    is_ip4: bool,
    /// Length of all headers, and the data in a frame
    length: usize,
    segment: usize,
}

/// A ring to send from, with what has been collected for the next frame
#[derive(Debug, Default)]
struct Sender {
    headers: Headers,
    data: Vec<u8>,
    is_cut: bool,
    adds_ip: bool,
    adds_transport: bool,
}

pub struct I82574 {
    address: MacAddress,
    /// The registers that only keep what software writes, and what they are for
    registers: Vec<u32>,
    /// Software clears the causes by reading them.
    causes: Cell<u32>,
    mask: Cell<u32>,
    /// Causes that software has been told about
    told: Cell<u32>,
    eeprom: [u16; 64],
    phy: [u16; 32],
    senders: [Sender; 2],
    msix: MsiX,
    link: Box<dyn NetworkLink>,
    was_up: bool,
}

/// The sum of 16-bit words, highest byte first, for the checksums of IP, TCP and UDP
fn sum(data: &[u8]) -> u32 {
    let (pairs, rest) = data.as_chunks::<2>();
    let pairs: u64 = pairs
        .iter()
        .map(|pair| u64::from(u16::from_be_bytes(*pair)))
        .sum();
    let rest = rest.first().map_or(0, |byte| u64::from(*byte) << 8);
    fold(pairs + rest).into()
}

fn fold(mut sum: u64) -> u16 {
    while sum > 0xFFFF {
        sum = (sum & 0xFFFF) + (sum >> 16);
    }
    sum as u16
}

/// Put a checksum in the frame. Where it goes has the sum of what is not in the frame.
fn add_checksum(frame: &mut [u8], [start, place, last]: [usize; 3]) {
    let end = match last {
        0 => frame.len(),
        last => frame.len().min(last + 1),
    };
    if start >= end || place + 2 > frame.len() {
        return;
    }
    let value = !(sum(&frame[start..end]) as u16);
    frame[place..place + 2].copy_from_slice(&value.to_be_bytes());
}

/// Change a number in a frame, highest byte first. Nothing if it is not in the frame.
fn change<const N: usize>(frame: &mut [u8], place: usize, work: impl FnOnce([u8; N]) -> [u8; N]) {
    if let Some(bytes) = frame.get_mut(place..).and_then(|f| f.first_chunk_mut()) {
        *bytes = work(*bytes);
    }
}

impl Headers {
    /// From a descriptor for the context
    fn new(descriptor: &[u8; DESCRIPTOR]) -> Self {
        let byte = |at: usize| descriptor[at] as usize;
        let word = |at: usize| byte(at) | byte(at + 1) << 8;
        Self {
            ip: [byte(0), byte(1), word(2)],
            transport: [byte(4), byte(5), word(6)],
            is_tcp: descriptor[11] & 1 != 0,
            is_ip4: descriptor[11] & 2 != 0,
            length: byte(13),
            segment: word(14),
        }
    }

    /// The headers of the frame with number `index` are like the first ones but for this.
    /// `before` is the data that has gone.
    fn fill_in(&self, frame: &mut [u8], index: usize, before: usize, is_last: bool) {
        const FINISH_AND_PUSH: u8 = 0x09;
        let ([ip, ..], [transport, place, _]) = (self.ip, self.transport);
        let length = (frame.len() - ip.min(frame.len())) as u16;
        if self.is_ip4 {
            change(frame, ip + 2, |_| length.to_be_bytes());
            change(frame, ip + 4, |id| {
                u16::from_be_bytes(id)
                    .wrapping_add(index as u16)
                    .to_be_bytes()
            });
        } else {
            change(frame, ip + 4, |_| length.saturating_sub(40).to_be_bytes());
        }
        let length = (frame.len() - transport.min(frame.len())) as u16;
        if self.is_tcp {
            change(frame, transport + 4, |number| {
                u32::from_be_bytes(number)
                    .wrapping_add(before as u32)
                    .to_be_bytes()
            });
            if !is_last {
                change(frame, transport + 13, |[flags]| [flags & !FINISH_AND_PUSH]);
            }
        } else {
            change(frame, transport + 4, |_| length.to_be_bytes());
        }
        // The sum that software has put there is without the length.
        change(frame, place, |sum| {
            fold(u64::from(u16::from_be_bytes(sum)) + u64::from(length)).to_be_bytes()
        });
    }
}

impl Sender {
    /// The frame is complete, or what is to be cut into frames.
    fn send(&mut self, link: &mut dyn NetworkLink) {
        let data = std::mem::take(&mut self.data);
        let headers = self.headers;
        let finish = |mut frame: Vec<u8>, link: &mut dyn NetworkLink| {
            if self.adds_transport {
                add_checksum(&mut frame, headers.transport);
            }
            if self.adds_ip {
                add_checksum(&mut frame, headers.ip);
            }
            frame.resize(frame.len().max(MIN_FRAME), 0);
            link.send(&frame);
        };
        let can_cut = headers.segment > 0 && (1..data.len()).contains(&headers.length);
        if !self.is_cut || !can_cut {
            return finish(data, link);
        }
        let (header, data) = data.split_at(headers.length);
        let count = data.len().div_ceil(headers.segment);
        for (index, part) in data.chunks(headers.segment).enumerate() {
            let mut frame = [header, part].concat();
            let before = index * headers.segment;
            headers.fill_in(&mut frame, index, before, index + 1 == count);
            finish(frame, link);
        }
    }
}

impl I82574 {
    /// A card with its cable not plugged in
    pub fn new(address: MacAddress) -> Self {
        let mut eeprom = [0; 64];
        let (words, _) = address.0.as_chunks::<2>();
        for (place, word) in eeprom.iter_mut().zip(words) {
            *place = u16::from_le_bytes(*word);
        }
        // All words together
        let sum = eeprom.iter().fold(0u16, |sum, v| sum.wrapping_add(*v));
        eeprom[63] = 0xBABAu16.wrapping_sub(sum);
        let mut card = Self {
            address,
            registers: Vec::new(),
            causes: Cell::new(0),
            mask: Cell::new(0),
            told: Cell::new(0),
            eeprom,
            phy: [0; 32],
            senders: Default::default(),
            msix: MsiX::new(MSI_X, INTERRUPTS),
            link: Box::new(Unplugged),
            was_up: false,
        };
        card.reset_registers();
        card.reset_phy();
        card
    }

    /// The configuration space as it is after a reset
    pub fn function(&self) -> Function {
        let identity = Identity {
            vendor: 0x8086,
            device: 0x10D3,
            class: 0x02_0000,
            revision: 0,
        };
        let region = |size| Region::Memory {
            size,
            prefetchable: false,
        };
        let function = Function::new(identity)
            .extended()
            .with_bar(REGISTERS, region(MEMORY_SIZE))
            .with_bar(MESSAGES, region(MESSAGES_SIZE));
        let function = self.msix.add_to(function, MESSAGES as u8, 0);
        let mut function = function.with_express(EXPRESS);
        // Its memory and its access to that of the machine can be turned on, and its pin off.
        function.set_writable(0x04, &[0x06, 0x04]);
        function.set(0x2C, &[0x86, 0x80, 0x1F, 0xA0]);
        // Interrupt pin A
        function.set(0x3D, &[1]);
        function
    }

    /// The machine starts over, with a new [`function`](Self::function). The cable stays.
    pub fn reset(&mut self) {
        let link = std::mem::replace(&mut self.link, Box::new(Unplugged));
        *self = Self::new(self.address);
        self.link = link;
    }

    pub fn address(&self) -> MacAddress {
        self.address
    }

    /// Plug the cable into something else.
    pub fn connect(&mut self, link: Box<dyn NetworkLink>) {
        self.link = link;
    }

    pub fn link(&self) -> &dyn NetworkLink {
        &*self.link
    }

    fn reset_registers(&mut self) {
        self.registers = vec![0; MEMORY_SIZE as usize / 4];
        self.causes.set(0);
        self.mask.set(0);
        self.told.set(0);
        self.senders = Default::default();
        // The EEPROM is there and has been read, and the PHY has been set up.
        self.set(register::EEPROM, 1 << 8 | 1 << 9);
        self.set(register::MANAGEMENT, 1 << 18);
        let [a, b, c, d, e, f] = self.address.0;
        self.set(register::ADDRESSES, u32::from_le_bytes([a, b, c, d]));
        let high = u32::from_le_bytes([e, f, 0, 0x80]);
        self.set(register::ADDRESSES + 4, high);
    }

    fn reset_phy(&mut self) {
        self.phy = [0; 32];
        for (register, value) in [
            // Finds the speed by itself, 1000 Mbit/s and full duplex
            (phy::CONTROL, 0x1140),
            // What it can do
            (phy::STATUS, 0x7949),
            (2, 0x0141),
            (3, 0x0CB1),
            (4, 0x0DE1),
            // What the other end can do
            (5, 0x4DE1),
            (6, 0x000F),
            (9, 0x0E00),
            (10, 0x3C00),
            (15, 0x3000),
        ] {
            self.phy[usize::from(register)] = value;
        }
    }

    fn get(&self, register: u32) -> u32 {
        self.registers[register as usize / 4]
    }

    fn set(&mut self, register: u32, v: u32) {
        self.registers[register as usize / 4] = v;
    }

    // --------------------------------------------------------------
    // Interrupts
    // --------------------------------------------------------------

    /// Something has happened, which software hears if it wants to.
    fn happened(&mut self, causes: u32, memory: Master) {
        self.causes.set(self.causes.get() | causes);
        self.told.set(self.told.get() & !causes);
        self.tell(memory);
    }

    /// Send the messages for what software has not heard of yet.
    fn tell(&mut self, memory: Master) {
        let new = self.causes.get() & self.mask.get() & !self.told.get();
        if new == 0 || !self.msix.is_on() {
            return;
        }
        let vectors = self.get(register::VECTORS);
        let mut all = 0u32;
        let rings = cause::RECEIVE_RINGS.into_iter().chain(cause::SEND_RINGS);
        for (index, causes) in rings.chain([!cause::RINGS]).enumerate() {
            let vector = vectors >> (index * 4) & 0xF;
            if new & causes != 0 && vector & 8 != 0 {
                all |= 1 << (vector & 7);
            }
        }
        self.told.set(self.told.get() | new);
        let clears = self.get(register::CLEAR_WHEN_SENT);
        self.causes.set(self.causes.get() & !(new & clears));
        if self.get(register::CONTROL_MORE) & control::MASKS_SENT != 0 {
            let masks = self.get(register::MASK_WHEN_SENT);
            self.mask.set(self.mask.get() & !(new & masks));
        }
        let Some(memory) = memory else {
            (0..INTERRUPTS)
                .filter(|vector| all >> vector & 1 != 0)
                .for_each(|vector| self.msix.raise(vector, None));
            return;
        };
        for vector in (0..INTERRUPTS).filter(|vector| all >> vector & 1 != 0) {
            self.msix.raise(vector, Some(&mut *memory));
        }
    }

    /// Reading the causes clears them.
    fn take_causes(&self) -> u32 {
        let causes = self.causes.take();
        self.told.set(0);
        let is_asserted = causes & self.mask.get() != 0;
        if is_asserted && self.get(register::CONTROL_MORE) & control::MASKS_READ != 0 {
            let masks = self.get(register::MASK_WHEN_SENT);
            self.mask.set(self.mask.get() & !masks);
        }
        causes | if is_asserted { cause::ASSERTED } else { 0 }
    }

    // --------------------------------------------------------------
    // Registers
    // --------------------------------------------------------------

    fn read_register(&self, register: u32) -> u32 {
        match register {
            // A copy
            0x0004 => self.get(register::CONTROL),
            register::STATUS => {
                // Full duplex and 1000 Mbit/s
                const ALWAYS: u32 = 1 | 2 << 6;
                let may_use_memory = self.get(register::CONTROL) & control::NO_MASTER == 0;
                ALWAYS | (self.link.is_up() as u32) << 1 | (may_use_memory as u32) << 19
            }
            register::CAUSES => self.take_causes(),
            register::CAUSES_SET => self.causes.get(),
            register::MASK_SET => self.mask.get(),
            register::MASK_CLEAR => 0,
            _ if register::COUNTERS.contains(&register) => 0,
            _ => self.get(register),
        }
    }

    fn write_register(&mut self, register: u32, v: u32, mut memory: Master) {
        match register {
            register::CONTROL | 0x0004 => {
                if v & control::RESET != 0 {
                    self.reset_registers();
                }
                self.set(register::CONTROL, v & !control::RESET);
            }
            register::STATUS | register::MANAGEMENT => {}
            register::EEPROM => {
                // Software may ask to use the pins of the EEPROM, and always gets them.
                const ASKS: u32 = 1 << 6;
                let fixed = 1 << 8 | 1 << 9 | (v & ASKS) << 1;
                self.set(register, v & 0x4F | fixed);
            }
            register::EEPROM_READ => {
                const DONE: u32 = 2;
                if v & 1 != 0 {
                    let place = v >> 2 & 0x3FFF;
                    let word = self.eeprom.get(place as usize).copied().unwrap_or(0xFFFF);
                    self.set(register, u32::from(word) << 16 | v & 0xFFFC | DONE);
                }
            }
            register::PHY => self.use_phy(v, memory),
            register::CAUSES => {
                self.causes.set(self.causes.get() & !v);
                self.told.set(self.told.get() & !v);
            }
            register::CAUSES_SET => self.happened(v & !cause::ASSERTED, memory),
            register::MASK_SET => {
                self.mask.set(self.mask.get() | v);
                self.told.set(self.told.get() & !v);
                self.tell(memory);
            }
            register::MASK_CLEAR => self.mask.set(self.mask.get() & !v),
            _ => {
                self.set(register, v);
                let tails = register::SEND_RINGS.map(|ring| ring + ring::TAIL);
                let is_on = register == register::SEND;
                for (index, tail) in tails.into_iter().enumerate() {
                    if is_on || register == tail {
                        self.send(index, memory.as_mut().map(|memory| &mut **memory as _));
                    }
                }
            }
        }
    }

    /// Software reads or writes a register of the PHY.
    fn use_phy(&mut self, v: u32, memory: Master) {
        const WRITE: u32 = 1;
        const READ: u32 = 2;
        const READY: u32 = 1 << 28;
        const WANTS_INTERRUPT: u32 = 1 << 29;
        const FAILED: u32 = 1 << 30;
        let number = (v >> 16 & 31) as u8;
        let mut result = v & !(READY | FAILED);
        match v >> 26 & 3 {
            _ if v >> 21 & 31 != phy::ADDRESS => result |= FAILED,
            READ => {
                let up = self.link.is_up();
                let value = self.phy[usize::from(number)]
                    | match number {
                        // A link, and both ends have agreed
                        phy::STATUS if up => 1 << 2 | 1 << 5,
                        // 1000 Mbit/s, full duplex, agreed, link
                        phy::CHIP_STATUS if up => 0xAC00,
                        _ => 0,
                    };
                result = result & !0xFFFF | u32::from(value);
            }
            WRITE => self.write_phy(number, v as u16),
            _ => {}
        }
        self.set(register::PHY, result | READY);
        let mut causes = 0;
        if v & WANTS_INTERRUPT != 0 {
            causes |= cause::PHY | cause::OTHER;
        }
        let starts_over = (v as u16) & (phy::RESET | phy::START_OVER) != 0;
        if v >> 26 & 3 == WRITE && number == phy::CONTROL && starts_over {
            causes |= cause::LINK | cause::OTHER;
        }
        if causes != 0 {
            self.happened(causes, memory);
        }
    }

    fn write_phy(&mut self, number: u8, v: u16) {
        match number {
            phy::CONTROL if v & phy::RESET != 0 => self.reset_phy(),
            phy::CONTROL => self.phy[0] = v & !phy::START_OVER,
            // What it is, and what it sees
            phy::STATUS | 2 | 3 | 5 | 6 | 10 | 15 | phy::CHIP_STATUS => {}
            _ => self.phy[usize::from(number)] = v,
        }
    }

    // --------------------------------------------------------------
    // Frames
    // --------------------------------------------------------------

    /// The address of a ring and the number of its descriptors
    fn ring(&self, ring: u32) -> (u64, u32) {
        let high = u64::from(self.get(ring + ring::HIGH));
        let address = high << 32 | u64::from(self.get(ring) & !15);
        let count = (self.get(ring + ring::SIZE) & 0xF_FF80) / DESCRIPTOR as u32;
        (address, count)
    }

    /// Send what software has put in a ring.
    fn send(&mut self, index: usize, memory: Master) {
        const ON: u32 = 1 << 1;
        let Some(memory) = memory else { return };
        if self.get(register::SEND) & ON == 0 {
            return;
        }
        let ring = register::SEND_RINGS[index];
        let (address, count) = self.ring(ring);
        let tail = self.get(ring + ring::TAIL) & ring::POSITION;
        let mut head = self.get(ring + ring::HEAD) & ring::POSITION;
        if head >= count || tail >= count {
            return;
        }
        let mut reports = false;
        for _ in 0..MOST_WORK {
            if head == tail {
                break;
            }
            let place = address.wrapping_add(u64::from(head) * DESCRIPTOR as u64);
            let mut descriptor = [0; DESCRIPTOR];
            memory.read_memory(place, &mut descriptor);
            self.take(index, &descriptor, memory);
            if descriptor[11] & command::REPORT != 0 {
                // Done
                memory.write_memory(place + 12, &[descriptor[12] | 1]);
                reports = true;
            }
            head = (head + 1) % count;
        }
        self.set(ring + ring::HEAD, head);
        if reports {
            self.happened(cause::SENT | cause::SEND_RINGS[index], Some(memory));
        }
    }

    /// Do what a descriptor says.
    fn take(&mut self, index: usize, descriptor: &[u8; DESCRIPTOR], memory: &mut dyn DeviceMemory) {
        let sender = &mut self.senders[index];
        let commands = descriptor[11];
        let is_new = commands & command::IS_NEW != 0;
        let is_first = sender.data.is_empty();
        let word = |at: usize| u32::from(descriptor[at]) | u32::from(descriptor[at + 1]) << 8;
        let mut length = word(8);
        if is_new {
            if descriptor[10] >> 4 == 0 {
                sender.headers = Headers::new(descriptor);
                return;
            }
            length |= u32::from(descriptor[10] & 15) << 16;
            if is_first {
                sender.is_cut = commands & command::CUT != 0;
                sender.adds_ip = descriptor[13] & 1 != 0;
                sender.adds_transport = descriptor[13] & 2 != 0;
            }
        } else if is_first {
            (sender.is_cut, sender.adds_ip, sender.adds_transport) = (false, false, false);
        }
        let address = u64::from_le_bytes(std::array::from_fn(|i| descriptor[i]));
        let start = sender.data.len();
        let length = (length as usize).min(MOST_DATA - start);
        sender.data.resize(start + length, 0);
        memory.read_memory(address, &mut sender.data[start..]);
        if commands & command::END != 0 {
            if !is_new && commands & command::CHECKSUM != 0 {
                let place = [descriptor[13].into(), descriptor[10].into(), 0];
                add_checksum(&mut sender.data, place);
            }
            sender.send(&mut *self.link);
        }
    }

    /// Whether the card is to receive a frame with this address
    fn is_for_us(&self, frame: &[u8]) -> bool {
        let receive = self.get(register::RECEIVE);
        let has = |bit| receive & bit != 0;
        let Some(to) = frame.first_chunk::<6>() else {
            return false;
        };
        if has(receive::ALL) {
            return true;
        }
        if *to == MacAddress::BROADCAST.0 {
            return has(receive::BROADCAST);
        }
        let is_listed = (0..16).any(|index| {
            let entry = register::ADDRESSES + index * 8;
            let [a, b, c, d] = self.get(entry).to_le_bytes();
            let [e, f, _, flags] = self.get(entry + 4).to_le_bytes();
            flags & 0x80 != 0 && *to == [a, b, c, d, e, f]
        });
        if is_listed || to[0] & 1 == 0 {
            return is_listed;
        }
        // A group: 12 bits of its address are a place in the table.
        let bits = u32::from(to[4]) | u32::from(to[5]) << 8;
        let place = bits >> [4, 3, 2, 0][(receive >> 12 & 3) as usize] & 0xFFF;
        let word = self.get(register::GROUPS + place / 32 * 4);
        has(receive::ALL_GROUPS) || word >> (place % 32) & 1 != 0
    }

    /// The size of the buffers for what is received
    fn buffer_size(&self) -> usize {
        let receive = self.get(register::RECEIVE);
        let size = 2048 >> (receive >> 16 & 3);
        match (receive >> 27 & 15, receive & receive::LARGE_BUFFERS != 0) {
            (0, false) => size,
            (0, true) => size * 16,
            (kilobytes, _) => kilobytes as usize * 1024,
        }
    }

    /// Put frames in the ring for them, as long as there is room.
    fn receive(&mut self, memory: &mut dyn DeviceMemory) {
        // Done, the end of the frame, and the checksums have not been looked at
        const DONE: u8 = 1;
        const END: u8 = 2;
        const UNCHECKED: u8 = 4;
        let ring = register::RECEIVE_RING;
        let is_extended = self.get(register::RECEIVE_FORMAT) & 1 << 15 != 0;
        let size = self.buffer_size();
        let (address, count) = self.ring(ring);
        let tail = self.get(ring + ring::TAIL) & ring::POSITION;
        let mut head = self.get(ring + ring::HEAD) & ring::POSITION;
        if head >= count || tail >= count {
            return;
        }
        let mut has_received = false;
        for _ in 0..MOST_RECEIVED {
            let room = (tail + count - head) % count;
            // A frame that comes now has to fit, whatever its length.
            if (room as usize) < (crate::net::MAX_FRAME + 4).div_ceil(size) {
                break;
            }
            let Some(mut frame) = self.link.receive() else {
                break;
            };
            if !self.is_for_us(&frame) {
                continue;
            }
            frame.resize(frame.len().max(MIN_FRAME), 0);
            if self.get(register::RECEIVE) & receive::NO_CHECKSUM == 0 {
                let checksum = crate::net::checksum(&frame);
                frame.extend(checksum.to_le_bytes());
            }
            let parts = frame.chunks(size);
            if parts.len() > room as usize {
                continue;
            }
            let last = parts.len() - 1;
            for (index, part) in parts.enumerate() {
                let place = address.wrapping_add(u64::from(head) * DESCRIPTOR as u64);
                let mut descriptor = [0; DESCRIPTOR];
                memory.read_memory(place, &mut descriptor);
                let buffer = u64::from_le_bytes(std::array::from_fn(|i| descriptor[i]));
                memory.write_memory(buffer, part);
                let status = DONE | UNCHECKED | if index == last { END } else { 0 };
                let length = (part.len() as u16).to_le_bytes();
                if is_extended {
                    descriptor = [0; DESCRIPTOR];
                    descriptor[8] = status;
                    descriptor[12..14].copy_from_slice(&length);
                } else {
                    descriptor[8..].fill(0);
                    descriptor[8..10].copy_from_slice(&length);
                    descriptor[12] = status;
                }
                memory.write_memory(place, &descriptor);
                head = (head + 1) % count;
            }
            has_received = true;
        }
        self.set(ring + ring::HEAD, head);
        if has_received {
            self.happened(cause::RECEIVED | cause::RECEIVE_RINGS[0], Some(memory));
        }
    }
}

impl PciDevice for I82574 {
    fn configured(&mut self, function: &Function) {
        self.msix.configured(function);
    }

    /// Reading the causes of interrupts clears them, so a machine must not read ahead here.
    fn read_region(&self, region: usize, offset: u32, data: &mut [u8]) {
        match region {
            REGISTERS if offset % 4 + data.len() as u32 <= 4 => {
                let value = self.read_register(offset & (MEMORY_SIZE - 4)).to_le_bytes();
                let start = offset as usize % 4;
                data.copy_from_slice(&value[start..start + data.len()]);
            }
            MESSAGES if offset as usize + data.len() <= self.msix.size() => {
                self.msix.read(offset as usize, data);
            }
            _ => data.fill(0),
        }
    }

    fn write_region(&mut self, region: usize, offset: u32, data: &[u8], memory: Master) {
        match (region, <[u8; 4]>::try_from(data)) {
            (REGISTERS, Ok(value)) if offset.is_multiple_of(4) => {
                let register = offset & (MEMORY_SIZE - 4);
                self.write_register(register, u32::from_le_bytes(value), memory);
            }
            (MESSAGES, _) => self.msix.write(offset as usize, data, memory),
            _ => {}
        }
    }

    fn advance(&mut self, ns: u64, memory: Master) {
        self.link.advance(ns);
        let Some(memory) = memory else { return };
        let is_up = self.link.is_up();
        if std::mem::replace(&mut self.was_up, is_up) != is_up {
            self.happened(cause::LINK | cause::OTHER, Some(&mut *memory));
        }
        self.msix.deliver(Some(&mut *memory));
        if self.get(register::RECEIVE) & receive::ON != 0 {
            self.receive(memory);
        } else {
            // Nobody listens.
            while self.link.receive().is_some() {}
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::net::MemoryLink;

    const ADDRESS: MacAddress = MacAddress([2, 1, 2, 3, 4, 5]);
    const SEND: u64 = 0x1000;
    const RECEIVE: u64 = 0x2000;
    const DATA: u64 = 0x4000;
    const MESSAGE: u64 = 0xFEE0_0000;

    struct Memory {
        data: Vec<u8>,
        messages: Vec<u32>,
    }

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            let at = address as usize;
            data.copy_from_slice(&self.data[at..at + data.len()]);
        }

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            if address >= MESSAGE {
                let data = u32::from_le_bytes(data.try_into().unwrap());
                return self.messages.push(data);
            }
            self.data[address as usize..][..data.len()].copy_from_slice(data);
        }
    }

    struct Machine {
        card: I82574,
        memory: Memory,
        far: MemoryLink,
        tail: u32,
    }

    impl Machine {
        /// As the driver of Linux sets it up: rings of 8, and messages for what is received,
        /// what is sent, and the rest
        fn new() -> Self {
            let (near, far) = MemoryLink::pair();
            let mut card = I82574::new(ADDRESS);
            card.connect(Box::new(near));
            let mut function = card.function();
            function.write(MSI_X + 3, 0x80);
            card.configured(&function);
            let memory = Memory {
                data: vec![0; 0x2_0000],
                messages: Vec::new(),
            };
            let mut machine = Self {
                card,
                memory,
                far,
                tail: 0,
            };
            for vector in 0..3 {
                for (at, value) in [(0, MESSAGE as u32), (4, 0), (8, 0x40 + vector), (12, 0)] {
                    let offset = vector * 16 + at;
                    let (card, memory) = (&mut machine.card, &mut machine.memory);
                    card.write_region(MESSAGES, offset, &value.to_le_bytes(), Some(memory));
                }
            }
            for (register, value) in [
                (register::VECTORS, 0x000A_0908),
                (register::CLEAR_WHEN_SENT, cause::RINGS),
                (register::RECEIVE_FORMAT, 1 << 15),
                (register::RECEIVE_RING, RECEIVE as u32),
                (register::RECEIVE_RING + ring::SIZE, 128),
                (register::SEND_RINGS[0], SEND as u32),
                (register::SEND_RINGS[0] + ring::SIZE, 128),
                (register::SEND, 2),
            ] {
                machine.write(register, value);
            }
            machine
        }

        fn write(&mut self, register: u32, v: u32) {
            let memory = &mut self.memory;
            self.card
                .write_region(REGISTERS, register, &v.to_le_bytes(), Some(memory));
        }

        fn read(&self, register: u32) -> u32 {
            let mut data = [0; 4];
            self.card.read_region(REGISTERS, register, &mut data);
            u32::from_le_bytes(data)
        }

        fn add(&mut self, descriptor: [u8; 16]) {
            let place = SEND + u64::from(self.tail) * 16;
            self.memory.write_memory(place, &descriptor);
            self.tail = (self.tail + 1) % 8;
        }

        fn ring(&mut self) {
            self.write(register::SEND_RINGS[0] + ring::TAIL, self.tail);
        }

        fn listen(&mut self, flags: u32) {
            for index in 0..8 {
                let buffer = DATA + index * 0x800;
                let place = RECEIVE + index * 16;
                self.memory.write_memory(place, &buffer.to_le_bytes());
                self.memory.write_memory(place + 8, &[0; 8]);
            }
            self.write(register::RECEIVE, receive::ON | flags);
            self.write(register::RECEIVE_RING + ring::TAIL, 7);
        }

        fn advance(&mut self) {
            self.card.advance(1000, Some(&mut self.memory));
        }

        fn phy(&mut self, number: u32) -> u16 {
            self.write(register::PHY, number << 16 | 1 << 21 | 2 << 26);
            self.read(register::PHY) as u16
        }
    }

    /// The checksum of TCP over IPv4 is right if all adds up.
    fn is_right(frame: &[u8]) -> bool {
        let (ip, tcp) = frame[14..].split_at(20);
        let pseudo = sum(&ip[12..20]) + 6 + tcp.len() as u32;
        sum(ip) == 0xFFFF && fold(u64::from(pseudo + sum(tcp))) == 0xFFFF
    }

    /// A frame to send with TCP over IPv4. Where its checksum goes, there is the sum of what
    /// is not in the frame, with `length` as the length of the part with TCP.
    fn tcp(data: &[u8], length: u32) -> Vec<u8> {
        let mut frame = vec![0xAA; 12];
        frame.extend([8, 0]);
        let total = (40 + data.len()) as u16;
        frame.extend([0x45, 0]);
        frame.extend(total.to_be_bytes());
        frame.extend([0x12, 0xFF, 0x40, 0, 64, 6, 0, 0]);
        frame.extend([10, 56, 1, 2, 10, 56, 1, 1]);
        let pseudo = fold(u64::from(sum(&frame[26..34]) + 6 + length));
        frame.extend([0x04, 0xD2, 0, 80]);
        frame.extend(0xFFFF_FF00u32.to_be_bytes());
        frame.extend([0, 0, 0, 1, 0x50, 0x19, 0x10, 0]);
        frame.extend(pseudo.to_be_bytes());
        frame.extend([0, 0]);
        frame.extend(data);
        frame
    }

    /// The descriptor for the headers of [`tcp`]
    fn context(segment: u16, commands: u8) -> [u8; 16] {
        let [low, high] = segment.to_le_bytes();
        [
            14,
            24,
            33,
            0,
            34,
            50,
            0,
            0,
            0,
            0,
            0,
            0x20 | commands,
            0,
            54,
            low,
            high,
        ]
    }

    fn data(address: u64, length: usize, commands: u8, options: u8) -> [u8; 16] {
        let mut descriptor = [0; 16];
        descriptor[..8].copy_from_slice(&address.to_le_bytes());
        descriptor[8..10].copy_from_slice(&(length as u16).to_le_bytes());
        descriptor[10] = 0x10;
        descriptor[11] = 0x20 | commands;
        descriptor[13] = options;
        descriptor
    }

    #[test]
    fn a_driver_finds_the_card() {
        let mut machine = Machine::new();
        let function = machine.card.function();
        assert_eq!(function.read_dword(0), 0x10D3_8086);
        assert_eq!(function.read_dword(8), 0x0200_0000);
        let mut words = [0; 64];
        for (place, word) in (0..).zip(&mut words) {
            machine.write(register::EEPROM_READ, place << 2 | 1);
            let value = machine.read(register::EEPROM_READ);
            assert_eq!(value & 2, 2);
            *word = (value >> 16) as u16;
        }
        assert_eq!(words[..3], [0x0102, 0x0302, 0x0504]);
        assert_eq!(words.iter().fold(0u16, |a, b| a.wrapping_add(*b)), 0xBABA);
        assert_eq!([machine.phy(2), machine.phy(3)], [0x0141, 0x0CB1]);
        assert_eq!(machine.phy(1) & 0x24, 0x24);
        assert_eq!(machine.read(register::STATUS) & 0xC3, 0x83);
        // Another PHY is not there.
        machine.write(register::PHY, 2 << 26 | 2 << 21);
        assert_ne!(machine.read(register::PHY) & 1 << 30, 0);

        machine.write(register::CONTROL, control::RESET | 0x40);
        assert_eq!(machine.read(register::CONTROL), 0x40);
        assert_eq!(machine.read(register::ADDRESSES), 0x0302_0102);
        assert_eq!(machine.read(register::ADDRESSES + 4), 0x8000_0504);
    }

    #[test]
    fn a_frame_goes_out_in_pieces() {
        let mut machine = Machine::new();
        let frame: Vec<u8> = (0..100).collect();
        machine.memory.write_memory(DATA, &frame);
        machine.write(register::MASK_SET, cause::SEND_RINGS[0]);
        // Legacy descriptors, of which the last one wants a report
        let mut first = data(DATA, 40, 0, 0);
        (first[10], first[11]) = (0, 0);
        let mut second = data(DATA + 40, 60, 0, 0);
        (second[10], second[11]) = (0, command::END | command::REPORT);
        machine.add(first);
        machine.add(second);
        assert_eq!(machine.far.receive(), None);
        machine.ring();
        assert_eq!(machine.far.receive(), Some(frame));
        assert_eq!(machine.far.receive(), None);
        assert_eq!(machine.read(register::SEND_RINGS[0] + ring::HEAD), 2);
        let done = [0, 1].map(|i| machine.memory.data[SEND as usize + i * 16 + 12]);
        assert_eq!(done, [0, 1]);
        assert_eq!(machine.memory.messages, [0x41]);
        // The message has cleared the cause, and the other one is there to read.
        assert_eq!(machine.read(register::CAUSES), cause::SENT);
        assert_eq!(machine.read(register::CAUSES), 0);
    }

    #[test]
    fn the_card_adds_checksums() {
        let mut machine = Machine::new();
        let frame = tcp(b"odd", 23);
        machine.memory.write_memory(DATA, &frame);
        machine.add(context(0, 3));
        machine.add(data(DATA, frame.len(), command::END, 3));
        machine.ring();
        let sent = machine.far.receive().unwrap();
        assert_eq!(sent.len(), 60, "filled up");
        assert!(is_right(&sent[..57]));
        assert!(machine.memory.messages.is_empty());
    }

    #[test]
    fn large_data_is_cut_into_frames() {
        let mut machine = Machine::new();
        let content: Vec<u8> = (0..2500).map(|i| (i * 7) as u8).collect();
        let frame = tcp(&content, 0);
        machine.memory.write_memory(DATA, &frame);
        machine.add(context(1000, 3 | command::CUT));
        machine.add(data(DATA, 54, command::CUT, 3));
        let commands = command::CUT | command::END;
        machine.add(data(DATA + 54, 2500, commands, 3));
        machine.ring();
        let mut received: Vec<u8> = Vec::new();
        for (index, length) in [1000, 1000, 500].into_iter().enumerate() {
            let sent = machine.far.receive().unwrap();
            assert_eq!(sent.len(), 54 + length);
            assert!(is_right(&sent), "{index}");
            let id = u16::from_be_bytes([sent[18], sent[19]]);
            assert_eq!(id, 0x12FF + index as u16);
            let number = 0xFFFF_FF00u32.wrapping_add(index as u32 * 1000);
            assert_eq!(sent[38..42], number.to_be_bytes());
            assert_eq!(sent[47], if index == 2 { 0x19 } else { 0x10 });
            received.extend(&sent[54..]);
        }
        assert_eq!(received, content);
        assert_eq!(machine.far.receive(), None);
    }

    #[test]
    fn frames_come_in() {
        let mut machine = Machine::new();
        machine.write(register::MASK_SET, cause::RECEIVE_RINGS[0]);
        machine.far.send(&[9; 60]);
        machine.advance();
        machine.listen(receive::BROADCAST | receive::NO_CHECKSUM);
        machine.advance();
        assert!(machine.memory.messages.is_empty(), "nobody listened then");

        let to = |address: [u8; 6], length: usize| [&address[..], &vec![7; length]].concat();
        machine.far.send(&to([2, 9, 9, 9, 9, 9], 100));
        machine.far.send(&to(ADDRESS.0, 200));
        machine.far.send(&to([1, 0, 0x5E, 0, 0, 0xFB], 100));
        machine.far.send(&to([0xFF; 6], 10));
        machine.advance();
        assert_eq!(machine.read(register::RECEIVE_RING + ring::HEAD), 2);
        let descriptor = |machine: &Machine, index: usize| -> [u8; 16] {
            let at = RECEIVE as usize + index * 16;
            machine.memory.data[at..at + 16].try_into().unwrap()
        };
        let first = descriptor(&machine, 0);
        assert_eq!((first[8], first[12]), (7, 206));
        assert_eq!(machine.memory.data[DATA as usize..][..206], {
            to(ADDRESS.0, 200)
        });
        assert_eq!(descriptor(&machine, 1)[12], 60);
        assert_eq!(machine.memory.messages, [0x40]);

        // The group is in the table now: bits 36 to 47 of its address.
        machine.write(register::GROUPS + 0xFB0 / 32 * 4, 1 << (0xFB0 % 32));
        machine.far.send(&to([1, 0, 0x5E, 0, 0, 0xFB], 100));
        machine.advance();
        assert_eq!(machine.read(register::RECEIVE_RING + ring::HEAD), 3);
        assert_eq!(machine.memory.messages, [0x40, 0x40]);
    }

    #[test]
    fn frames_wait_until_there_is_room() {
        let mut machine = Machine::new();
        machine.listen(receive::ALL);
        for index in 0..10 {
            machine.far.send(&[index; 60]);
        }
        machine.advance();
        assert_eq!(machine.read(register::RECEIVE_RING + ring::HEAD), 7);
        // With the checksum
        assert_eq!(machine.memory.data[RECEIVE as usize + 12], 64);
        // The descriptors that are done have no buffers any more.
        for index in 0..3 {
            let buffer = DATA + index * 0x800;
            let place = RECEIVE + index * 16;
            machine.memory.write_memory(place, &buffer.to_le_bytes());
        }
        machine.write(register::RECEIVE_RING + ring::TAIL, 3);
        machine.advance();
        assert_eq!(machine.read(register::RECEIVE_RING + ring::HEAD), 2);
        assert_eq!(machine.memory.data[DATA as usize + 0x800], 9);
    }

    #[test]
    fn software_hears_of_the_link_once() {
        let mut machine = Machine::new();
        // The other causes are masked when they have been sent.
        machine.write(register::CONTROL_MORE, control::MASKS_SENT);
        machine.write(register::MASK_WHEN_SENT, cause::OTHER | cause::LINK);
        machine.write(register::MASK_SET, cause::OTHER | cause::LINK);
        machine.advance();
        machine.advance();
        assert_eq!(machine.memory.messages, [0x42]);
        assert_eq!(machine.read(register::MASK_SET), 0);
        let causes = machine.read(register::CAUSES);
        assert_eq!(causes, cause::OTHER | cause::LINK);
        machine.write(register::MASK_SET, cause::OTHER | cause::LINK);
        machine.advance();
        assert_eq!(machine.memory.messages.len(), 1);
        // Software can do as if something had happened.
        machine.write(register::CAUSES_SET, cause::LINK);
        assert_eq!(machine.memory.messages.len(), 2);
    }
}

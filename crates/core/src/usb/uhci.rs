//! Universal Host Controller Interface: the USB controller of Intel's chipsets
//!
//! Software makes a list of transfers in memory for each millisecond, and the controller
//! works through it: transfer descriptors that stand alone, and queues of them. Every
//! frame starts at the next of the 1024 entries of the frame list. The controller marks
//! what it has done in the descriptors, so software only has to look there after an
//! interrupt.
//!
//! The whole frame is done at its start. How much fits is counted as on the real bus, so
//! a large transfer takes its time.
//!
//! [`pci_function`] is the controller of the PIIX3 and PIIX4, function 2 of the chip,
//! with its 32 ports at base address register 4 and interrupt pin D.
//!
//! # Not implemented
//! - Stepping through the transfers one by one for debugging (SWDBG)
//! - Devices that wake a suspended controller
//! - The traps for ports 60h and 64h, with which a BIOS lets DOS use a USB keyboard:
//!   their register keeps its value
//!
//! # References
//! - Intel: Universal Host Controller Interface (UHCI) Design Guide, revision 1.1
//! - Intel: 82371SB PIIX3 data sheet (290550), sections 2.4 and 2.8
//! - Intel: specification updates of the PIIX3 (297658) and PIIX4 (297738), for the revisions

use super::{Answer, UsbDevice};
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{DeviceMemory, Master};
use serde::{Deserialize, Serialize};

/// Ports of the controller
pub const PORTS: u32 = 32;
/// Sockets of the controller
pub const SOCKETS: usize = 2;

const FRAME_NS: u64 = 1_000_000;
/// Bytes at full speed in one frame, of which software may plan nine tenths
const FRAME_BYTES: usize = 1500;
/// What a transaction needs beside its data, in bytes at full speed: token, handshake,
/// checksums and turning the bus around
const OVERHEAD: usize = 13;
const LOW_SPEED_FACTOR: usize = 8;
/// More links than this in one frame go round in a circle.
const MOST_LINKS: usize = 1024;

mod command {
    pub const RUN: u16 = 0x01;
    pub const RESET: u16 = 0x02;
    pub const BUS_RESET: u16 = 0x04;
    pub const SUSPEND: u16 = 0x08;
    pub const RESUME: u16 = 0x10;
}

mod status {
    pub const INTERRUPT: u16 = 0x01;
    pub const ERROR: u16 = 0x02;
    pub const RESUME: u16 = 0x04;
    pub const HALTED: u16 = 0x20;
}

mod enable {
    pub const TIMEOUT: u16 = 0x01;
    pub const RESUME: u16 = 0x02;
    pub const COMPLETE: u16 = 0x04;
    pub const SHORT: u16 = 0x08;
}

mod port {
    pub const CONNECTED: u16 = 0x0001;
    pub const CONNECT_CHANGED: u16 = 0x0002;
    pub const ENABLED: u16 = 0x0004;
    pub const ENABLE_CHANGED: u16 = 0x0008;
    /// The two wires. One is up when a device waits, which one tells its speed.
    pub const PLUS: u16 = 0x0010;
    pub const MINUS: u16 = 0x0020;
    pub const RESUME: u16 = 0x0040;
    pub const ALWAYS: u16 = 0x0080;
    pub const LOW_SPEED: u16 = 0x0100;
    pub const RESET: u16 = 0x0200;
    pub const SUSPEND: u16 = 0x1000;
}

/// The control and status word of a transfer descriptor
mod transfer {
    pub const TIMEOUT: u32 = 1 << 18;
    pub const NAK: u32 = 1 << 19;
    pub const BABBLE: u32 = 1 << 20;
    pub const STALLED: u32 = 1 << 22;
    pub const ACTIVE: u32 = 1 << 23;
    pub const INTERRUPT: u32 = 1 << 24;
    pub const ISOCHRONOUS: u32 = 1 << 25;
    pub const LOW_SPEED: u32 = 1 << 26;
    pub const ERRORS: u32 = 3 << 27;
    pub const ONE_ERROR: u32 = 1 << 27;
    pub const STOP_IF_SHORT: u32 = 1 << 29;
    pub const LENGTH: u32 = 0x7FF;
    pub const RESULT: u32 = 0x7F << 17;
}

const TOKEN_IN: u8 = 0x69;
const TOKEN_OUT: u8 = 0xE1;
const TOKEN_SETUP: u8 = 0x2D;

/// The bits of a link
const END: u32 = 1;
const QUEUE: u32 = 2;
const DEPTH: u32 = 4;

/// What happened to a transfer descriptor
enum Outcome {
    /// It is not for the controller, or not any more.
    Inactive,
    /// It is done, and the queue goes on with the next.
    Done,
    /// The queue stays where it is.
    Waits,
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Uhci {
    command: u16,
    /// Without the bit for halted, which follows from the command
    status: u16,
    interrupts: u16,
    frame: u16,
    list: u32,
    frame_length: u8,
    ports: [u16; SOCKETS],
    /// The reasons for the interrupt bit, as they are in the interrupt register
    reasons: u16,
    /// Time since the last frame started
    ns: u64,
}

impl Default for Uhci {
    fn default() -> Self {
        Self {
            command: 0,
            status: 0,
            interrupts: 0,
            frame: 0,
            list: 0,
            frame_length: 64,
            ports: [0; SOCKETS],
            reasons: 0,
            ns: 0,
        }
    }
}

/// The devices in the sockets, which belong to the machine and not to the controller
pub type Sockets<'a> = [Option<&'a mut dyn UsbDevice>; SOCKETS];

/// The configuration space of the controller in the PIIX3 (`0x7020`) or PIIX4
/// (`0x7112`), as after a reset
pub fn pci_function(device: u16) -> Function {
    let identity = Identity {
        vendor: 0x8086,
        device,
        // A serial bus controller, USB, UHCI
        class: 0x0C_0300,
        // All chips that were sold, from stepping B-0. The driver of Windows 98 does not
        // start the one of the PIIX3 with revision 0, which had errors in its USB part.
        revision: 1,
    };
    let mut function = Function::new(identity).with_bar(4, Region::Io { size: PORTS });
    // It takes several transfers at once, and answers at medium speed.
    function.set(0x06, &[0x80, 0x02]);
    function.set_writable(0x0D, &[0xF8]);
    function.set(0x3D, &[4]);
    // USB 1.0
    function.set(0x60, &[0x10]);
    // The traps for the keyboard controller: the interrupt goes to PCI.
    function.set(0xC0, &[0x00, 0x20]);
    function.set_writable(0xC0, &[0xBF, 0x20]);
    function
}

fn read_dword(memory: &mut dyn DeviceMemory, address: u32) -> u32 {
    let mut bytes = [0; 4];
    memory.read_memory(address as u64, &mut bytes);
    u32::from_le_bytes(bytes)
}

fn write_dword(memory: &mut dyn DeviceMemory, address: u32, value: u32) {
    memory.write_memory(address as u64, &value.to_le_bytes());
}

impl Uhci {
    fn is_running(&self) -> bool {
        self.command & command::RUN != 0
    }

    /// Notice devices that were plugged in or taken out.
    fn look_at_sockets(&mut self, sockets: &Sockets) {
        for (state, device) in self.ports.iter_mut().zip(sockets) {
            let is_there = *state & port::CONNECTED != 0;
            if device.is_some() != is_there {
                *state ^= port::CONNECTED;
                *state |= port::CONNECT_CHANGED;
                if *state & port::ENABLED != 0 {
                    *state = *state & !port::ENABLED | port::ENABLE_CHANGED;
                }
            }
        }
    }

    /// Read ports from `offset`.
    pub fn read(&mut self, offset: u32, data: &mut [u8], sockets: &Sockets) {
        self.look_at_sockets(sockets);
        for (offset, byte) in (offset..).zip(data) {
            let word = self.read_word(offset & !1, sockets);
            *byte = word.to_le_bytes()[(offset & 1) as usize];
        }
    }

    fn read_word(&self, offset: u32, sockets: &Sockets) -> u16 {
        match offset {
            0x00 => self.command,
            0x02 if self.is_running() => self.status,
            0x02 => self.status | status::HALTED,
            0x04 => self.interrupts,
            0x06 => self.frame,
            0x08 => self.list as u16,
            0x0A => (self.list >> 16) as u16,
            0x0C => self.frame_length as u16,
            0x10 | 0x12 => {
                let index = (offset as usize - 0x10) / 2;
                let state = self.ports[index] | port::ALWAYS;
                match &sockets[index] {
                    None => state,
                    Some(device) => {
                        let is_low = device.is_low_speed();
                        let speed = if is_low { port::LOW_SPEED } else { 0 };
                        let wire = if is_low { port::MINUS } else { port::PLUS };
                        // Both are down during a reset.
                        let is_reset = state & port::RESET != 0;
                        state | speed | if is_reset { 0 } else { wire }
                    }
                }
            }
            // A word above the last socket has bit 7 clear, so software counts two.
            _ => 0,
        }
    }

    /// Write ports from `offset`. The registers are words, but for the one that adjusts
    /// the length of a frame.
    pub fn write(&mut self, offset: u32, data: &[u8], sockets: &mut Sockets) {
        self.look_at_sockets(sockets);
        if offset == 0x0C {
            self.frame_length = data[0] & 0x7F;
            return;
        }
        if data.len() == 1 {
            // Bits that a write of one clears must not see those of the other byte.
            let word = self.read_word(offset & !1, sockets);
            let mut bytes = if matches!(offset & !1, 0x02) {
                [0; 2]
            } else if offset >= 0x10 {
                (word & !(port::CONNECT_CHANGED | port::ENABLE_CHANGED)).to_le_bytes()
            } else {
                word.to_le_bytes()
            };
            bytes[(offset & 1) as usize] = data[0];
            self.write_word(offset & !1, u16::from_le_bytes(bytes), sockets);
            return;
        }
        for (offset, word) in (offset..).step_by(2).zip(data.as_chunks().0) {
            self.write_word(offset, u16::from_le_bytes(*word), sockets);
        }
    }

    fn write_word(&mut self, offset: u32, value: u16, sockets: &mut Sockets) {
        match offset {
            0x00 => self.write_command(value, sockets),
            0x02 => {
                self.status &= !value;
                if value & status::INTERRUPT != 0 {
                    self.reasons = 0;
                }
            }
            0x04 => self.interrupts = value & 0x0F,
            // Only while it stands still
            0x06 if !self.is_running() => self.frame = value & 0x7FF,
            0x08 => self.list = self.list & 0xFFFF_0000 | (value & 0xF000) as u32,
            0x0A => self.list = self.list & 0xFFFF | (value as u32) << 16,
            0x10 | 0x12 => {
                let index = (offset as usize - 0x10) / 2;
                self.write_port(index, value, sockets);
            }
            _ => {}
        }
    }

    fn write_command(&mut self, value: u16, sockets: &mut Sockets) {
        if value & command::RESET != 0 {
            // The devices are still there, but have to be found again.
            *self = Self::default();
            self.reset_devices(sockets);
            self.look_at_sockets(sockets);
            return;
        }
        if value & command::BUS_RESET != 0 && self.command & command::BUS_RESET == 0 {
            *self = Self::default();
            self.reset_devices(sockets);
            self.look_at_sockets(sockets);
        }
        if value & command::RUN != 0 && !self.is_running() {
            self.ns = 0;
        }
        self.command = value & 0xFF;
    }

    fn reset_devices(&mut self, sockets: &mut Sockets) {
        for device in sockets.iter_mut().flatten() {
            device.reset();
        }
    }

    fn write_port(&mut self, index: usize, value: u16, sockets: &mut Sockets) {
        const KEPT: u16 = port::ENABLED | port::RESUME | port::RESET | port::SUSPEND;
        let old = self.ports[index];
        let mut new = old & !(value & (port::CONNECT_CHANGED | port::ENABLE_CHANGED));
        new = new & !KEPT | value & KEPT;
        if new & port::RESET != 0 {
            if old & port::RESET == 0 {
                if let Some(device) = &mut sockets[index] {
                    device.reset();
                }
            }
            new &= !(port::ENABLED | port::SUSPEND | port::RESUME);
        }
        if new & port::CONNECTED == 0 {
            new &= !port::ENABLED;
        }
        self.ports[index] = new;
    }

    /// Whether these are values that the controller can have, for a save state
    pub fn is_valid(&self) -> bool {
        self.ns < FRAME_NS && self.list & 0xFFF == 0
    }

    /// Whether the interrupt pin is up
    pub fn interrupt(&self) -> bool {
        self.reasons & self.interrupts & (enable::COMPLETE | enable::SHORT) != 0
            || self.status & status::ERROR != 0 && self.interrupts & enable::TIMEOUT != 0
            || self.status & status::RESUME != 0 && self.interrupts & enable::RESUME != 0
    }

    /// Time passes. Without the memory the controller waits.
    pub fn advance(&mut self, ns: u64, mut memory: Master, sockets: &mut Sockets) {
        if !self.is_running() {
            return;
        }
        self.ns += ns;
        while self.ns >= FRAME_NS {
            self.ns -= FRAME_NS;
            self.look_at_sockets(sockets);
            let is_awake = self.command & (command::SUSPEND | command::RESUME) == 0;
            if let (Some(memory), true) = (memory.as_deref_mut(), is_awake) {
                self.run_frame(memory, sockets);
            }
            self.frame = (self.frame + 1) & 0x7FF;
        }
    }

    fn run_frame(&mut self, memory: &mut dyn DeviceMemory, sockets: &mut Sockets) {
        let mut left = FRAME_BYTES;
        let mut link = read_dword(memory, self.list + (self.frame as u32 & 0x3FF) * 4);
        // Queues may be linked in a circle, to use what is left of the frame. It is over
        // when a round has done nothing.
        let mut seen = Vec::new();
        for _ in 0..MOST_LINKS {
            if link & END != 0 {
                return;
            }
            let address = link & !0xF;
            if link & QUEUE == 0 {
                let Some((_, next)) = self.run_transfer(address, false, memory, sockets, &mut left)
                else {
                    return;
                };
                link = next;
                continue;
            }
            if seen.contains(&address) {
                return;
            }
            seen.push(address);
            let head = read_dword(memory, address);
            let mut element = read_dword(memory, address + 4);
            loop {
                if element & END != 0 {
                    link = head;
                    break;
                }
                if element & QUEUE != 0 {
                    link = element;
                    break;
                }
                let transfer = element & !0xF;
                let Some((outcome, next)) =
                    self.run_transfer(transfer, true, memory, sockets, &mut left)
                else {
                    return;
                };
                if !matches!(outcome, Outcome::Done) {
                    link = head;
                    break;
                }
                write_dword(memory, address + 4, next);
                seen.clear();
                seen.push(address);
                element = next;
                if next & DEPTH == 0 {
                    link = head;
                    // The queue has more, for when its turn comes again.
                    if next & END == 0 {
                        seen.clear();
                    }
                    break;
                }
            }
        }
    }

    /// Do what a transfer descriptor says. Returns what became of it and its link, or
    /// `None` if it does not fit in this frame.
    fn run_transfer(
        &mut self,
        address: u32,
        in_queue: bool,
        memory: &mut dyn DeviceMemory,
        sockets: &mut Sockets,
        left: &mut usize,
    ) -> Option<(Outcome, u32)> {
        let next = read_dword(memory, address);
        let mut state = read_dword(memory, address + 4);
        if state & transfer::ACTIVE == 0 {
            return Some((Outcome::Inactive, next));
        }
        let token = read_dword(memory, address + 8);
        let buffer = read_dword(memory, address + 12);
        let length = ((token >> 21) as usize + 1) & transfer::LENGTH as usize;
        let is_low = state & transfer::LOW_SPEED != 0;
        let bytes = (length + OVERHEAD) * if is_low { LOW_SPEED_FACTOR } else { 1 };
        // A full frame takes one that is too large anyway if nothing else was in it.
        if bytes > *left && *left != FRAME_BYTES {
            return None;
        }
        *left = left.saturating_sub(bytes);

        let is_isochronous = state & transfer::ISOCHRONOUS != 0;
        let device_address = (token >> 8) as u8 & 0x7F;
        let endpoint = (token >> 15) as u8 & 0x0F;
        let is_data1 = token & 1 << 19 != 0;
        let mut sockets = self.ports.iter().zip(sockets.iter_mut());
        let device = sockets.find_map(|(state, device)| {
            let device = device.as_mut()?;
            let hears = state & port::ENABLED != 0 && state & port::SUSPEND == 0;
            (hears && device.address() == device_address).then_some(device)
        });

        state &= !(transfer::RESULT & !transfer::ACTIVE);
        let answer = match (device, token as u8) {
            (None, _) => None,
            (Some(device), TOKEN_IN) => {
                let (answer, kind) = device.input(endpoint, length);
                // The controller takes a packet of the wrong kind for one that it has
                // got already, and waits for the right one.
                if matches!(answer, Answer::Data(_)) {
                    device.input_done(endpoint);
                    if kind != is_data1 && !is_isochronous {
                        state |= transfer::TIMEOUT;
                        self.count_error(&mut state);
                        write_dword(memory, address + 4, state);
                        return Some((Outcome::Waits, next));
                    }
                }
                Some(answer)
            }
            (Some(device), pid) => {
                let mut data = vec![0; length];
                memory.read_memory(buffer as u64, &mut data);
                match (pid, <[u8; 8]>::try_from(&data[..])) {
                    (TOKEN_SETUP, Ok(request)) => {
                        device.setup(endpoint, request);
                        Some(Answer::Data(vec![]))
                    }
                    (TOKEN_OUT, _) => Some(device.output(endpoint, &data, is_data1)),
                    _ => None,
                }
            }
        };

        let mut outcome = Outcome::Waits;
        match answer {
            None => {
                state |= transfer::TIMEOUT;
                self.count_error(&mut state);
            }
            Some(Answer::Nak) => state |= transfer::NAK,
            Some(Answer::Stall) => {
                state = state & !transfer::ACTIVE | transfer::STALLED;
                self.status |= status::ERROR;
            }
            Some(Answer::Data(data)) if data.len() > length => {
                state = state & !transfer::ACTIVE | transfer::STALLED | transfer::BABBLE;
                self.status |= status::ERROR;
            }
            Some(Answer::Data(data)) => {
                let is_input = token as u8 == TOKEN_IN;
                if is_input {
                    memory.write_memory(buffer as u64, &data);
                }
                let moved = if is_input { data.len() } else { length };
                state &= !(transfer::ACTIVE | transfer::LENGTH);
                state |= (moved as u32).wrapping_sub(1) & transfer::LENGTH;
                outcome = Outcome::Done;
                if is_input && in_queue && moved < length && state & transfer::STOP_IF_SHORT != 0 {
                    // Software goes on with the queue.
                    self.reasons |= enable::SHORT;
                    self.status |= status::INTERRUPT;
                    outcome = Outcome::Waits;
                }
            }
        }
        if is_isochronous {
            // There is no second try.
            state &= !transfer::ACTIVE;
            outcome = Outcome::Done;
        }
        if state & transfer::ACTIVE == 0 && state & transfer::INTERRUPT != 0 {
            self.reasons |= enable::COMPLETE;
            self.status |= status::INTERRUPT;
        }
        write_dword(memory, address + 4, state);
        Some((outcome, next))
    }

    /// Count down the errors that software allows. At the last one the transfer is over.
    /// Software that starts at 0 allows any number.
    fn count_error(&mut self, state: &mut u32) {
        if *state & transfer::ERRORS == 0 {
            return;
        }
        *state -= transfer::ONE_ERROR;
        if *state & transfer::ERRORS == 0 {
            *state = *state & !transfer::ACTIVE | transfer::STALLED;
            self.status |= status::ERROR;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::super::mouse::{Mouse, UsbMouse};
    use super::*;

    struct Memory(Vec<u8>);

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            let start = address as usize;
            data.copy_from_slice(&self.0[start..start + data.len()]);
        }

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            let start = address as usize;
            self.0[start..start + data.len()].copy_from_slice(data);
        }
    }

    const LIST: u32 = 0x1000;
    const HEAD: u32 = 0x2000;
    const TRANSFERS: u32 = 0x3000;
    const DATA: u32 = 0x4000;
    /// Active, at low speed, with three tries, and an interrupt at the end
    const START: u32 =
        transfer::ACTIVE | transfer::LOW_SPEED | transfer::ERRORS | transfer::INTERRUPT;

    struct Bench {
        chip: Uhci,
        memory: Memory,
        mouse: UsbMouse,
    }

    impl Bench {
        /// A controller that runs, with one queue in every frame
        fn new() -> Self {
            let mut bench = Self {
                chip: Uhci::default(),
                memory: Memory(vec![0; 0x8000]),
                mouse: UsbMouse::new(Mouse::default()),
            };
            for frame in 0..1024 {
                write_dword(&mut bench.memory, LIST + frame * 4, HEAD | QUEUE);
            }
            write_dword(&mut bench.memory, HEAD, END);
            write_dword(&mut bench.memory, HEAD + 4, END);
            bench.write(0x08, LIST as u16);
            bench.write(0x04, 0x0F);
            bench.write(0x10, port::RESET);
            assert_eq!(bench.read(0x10) & (port::PLUS | port::MINUS), 0);
            bench.write(0x10, port::ENABLED | port::CONNECT_CHANGED);
            bench.write(0x00, 0x81);
            bench
        }

        fn read(&mut self, offset: u32) -> u16 {
            let mut data = [0; 2];
            let sockets = [Some(&mut self.mouse as _), None];
            self.chip.read(offset, &mut data, &sockets);
            u16::from_le_bytes(data)
        }

        fn write(&mut self, offset: u32, value: u16) {
            let mut sockets = [Some(&mut self.mouse as _), None];
            self.chip.write(offset, &value.to_le_bytes(), &mut sockets);
        }

        fn frame(&mut self) {
            let mut sockets = [Some(&mut self.mouse as _), None];
            let memory = Some(&mut self.memory as _);
            self.chip.advance(FRAME_NS, memory, &mut sockets);
        }

        /// Put transfers in the queue: token, address and endpoint, kind and length.
        fn queue(&mut self, transfers: &[(u8, u32, bool, u32)], state: u32) {
            for (i, &(token, place, is_data1, length)) in (0..).zip(transfers) {
                let address = TRANSFERS + i * 32;
                let is_last = i as usize == transfers.len() - 1;
                let next = if is_last { END } else { (address + 32) | DEPTH };
                let length = length.wrapping_sub(1) & 0x7FF;
                let token = token as u32 | place << 8 | (is_data1 as u32) << 19 | length << 21;
                let words = [next, state, token, DATA + i * 8];
                for (word, at) in words.into_iter().zip((address..).step_by(4)) {
                    write_dword(&mut self.memory, at, word);
                }
            }
            write_dword(&mut self.memory, HEAD + 4, TRANSFERS);
        }

        fn state(&mut self, index: u32) -> u32 {
            read_dword(&mut self.memory, TRANSFERS + index * 32 + 4)
        }

        /// A request without data, to the device at `address`
        fn request(&mut self, address: u32, bytes: [u8; 8]) {
            self.memory.write_memory(DATA as u64, &bytes);
            let transfers = [
                (TOKEN_SETUP, address, false, 8),
                (TOKEN_IN, address, true, 0),
            ];
            self.queue(&transfers, START);
            self.frame();
            assert_eq!(self.state(1) & (transfer::RESULT | transfer::LENGTH), 0x7FF);
            assert!(self.chip.interrupt());
            self.write(0x02, 0x3F);
            assert!(!self.chip.interrupt());
        }
    }

    #[test]
    fn a_driver_finds_the_device_and_gets_its_reports() {
        let mut bench = Bench::new();
        assert_eq!(bench.read(0x02), 0);
        let expected = port::CONNECTED | port::ENABLED | port::MINUS;
        assert_eq!(bench.read(0x10), expected | port::ALWAYS | port::LOW_SPEED);
        assert_eq!(bench.read(0x12), port::ALWAYS);
        assert_eq!(bench.read(0x14), 0);

        // The first 18 bytes of the device in three packets
        let request = [0x80, 6, 0, 1, 0, 0, 18, 0];
        bench.memory.write_memory(DATA as u64, &request);
        let mut transfers = vec![(TOKEN_SETUP, 0, false, 8)];
        transfers.extend([(TOKEN_IN, 0, true, 8), (TOKEN_IN, 0, false, 8)]);
        transfers.extend([(TOKEN_IN, 0, true, 2), (TOKEN_OUT, 0, true, 0)]);
        bench.queue(&transfers, START);
        bench.frame();
        let start = DATA as usize + 8;
        assert_eq!(bench.memory.0[start..start + 3], [18, 1, 0x10]);
        for (i, length) in [8, 8, 8, 2, 0].into_iter().enumerate() {
            let done = bench.state(i as u32) & (transfer::RESULT | transfer::LENGTH);
            assert_eq!(done, u32::wrapping_sub(length, 1) & 0x7FF, "{i}");
        }
        assert_eq!(read_dword(&mut bench.memory, HEAD + 4), END);

        bench.request(0, [0, 5, 3, 0, 0, 0, 0, 0]);
        bench.request(3, [0, 9, 1, 0, 0, 0, 0, 0]);
        // Nothing new: the transfer stays until there is.
        bench.queue(&[(TOKEN_IN, 3 | 1 << 7, false, 8)], START);
        for _ in 0..3 {
            bench.frame();
            assert_eq!(
                bench.state(0) & transfer::RESULT,
                transfer::ACTIVE | transfer::NAK
            );
            assert!(!bench.chip.interrupt());
        }
        bench.mouse.class.motion(1, 2);
        bench.frame();
        assert_eq!(bench.state(0) & (transfer::RESULT | transfer::LENGTH), 3);
        assert_eq!(bench.memory.0[DATA as usize..][..4], [0, 1, 2, 0]);
        assert!(bench.chip.interrupt());
        // Without the interrupt enabled the bit is there, but not the pin.
        bench.write(0x04, 0);
        assert!(!bench.chip.interrupt());
        assert_eq!(bench.read(0x02), status::INTERRUPT);
    }

    #[test]
    fn what_goes_wrong_is_in_the_transfer() {
        let mut bench = Bench::new();
        // Nobody has this address: three tries, one in each frame.
        bench.queue(&[(TOKEN_IN, 9, false, 8)], START);
        bench.frame();
        bench.frame();
        assert_eq!(
            bench.state(0) & transfer::RESULT,
            transfer::ACTIVE | transfer::TIMEOUT
        );
        assert_eq!(bench.read(0x02), 0);
        bench.frame();
        let failed = transfer::STALLED | transfer::TIMEOUT;
        assert_eq!(bench.state(0) & transfer::RESULT, failed);
        assert_eq!(bench.read(0x02), status::INTERRUPT | status::ERROR);
        // The queue waits for software.
        assert_eq!(read_dword(&mut bench.memory, HEAD + 4), TRANSFERS);
        bench.write(0x02, 0x3F);

        // Endpoint 1 is not there before the device is configured.
        bench.queue(&[(TOKEN_IN, 1 << 7, false, 8)], START);
        bench.frame();
        assert_eq!(bench.state(0) & transfer::RESULT, transfer::STALLED);
        bench.write(0x02, 0x3F);

        // Fewer bytes than there is room for
        bench.request(0, [0, 9, 1, 0, 0, 0, 0, 0]);
        bench.mouse.class.motion(1, 0);
        let short = START & !transfer::INTERRUPT | transfer::STOP_IF_SHORT;
        let place = 1 << 7;
        bench.queue(
            &[(TOKEN_IN, place, false, 8), (TOKEN_IN, place, true, 8)],
            short,
        );
        bench.frame();
        assert_eq!(bench.read(0x02), status::INTERRUPT);
        assert_eq!(bench.state(1), short, "the queue stops");
        assert_eq!(read_dword(&mut bench.memory, HEAD + 4), TRANSFERS);
    }

    #[test]
    fn queues_in_a_circle_do_not_hang() {
        let mut bench = Bench::new();
        write_dword(&mut bench.memory, HEAD, HEAD | QUEUE);
        bench.frame();
        write_dword(&mut bench.memory, HEAD + 4, HEAD | QUEUE);
        bench.frame();
        // Transfers in a circle too
        bench.queue(&[(TOKEN_IN, 5, false, 8)], 0);
        write_dword(&mut bench.memory, TRANSFERS, TRANSFERS);
        write_dword(&mut bench.memory, LIST + 8, TRANSFERS);
        bench.frame();
        assert_eq!(bench.read(0x06), 3);
        // It stands still when it is told to.
        bench.write(0x00, 0);
        bench.frame();
        assert_eq!((bench.read(0x06), bench.read(0x02)), (3, status::HALTED));
        bench.write(0x00, command::RESET);
        assert_eq!((bench.read(0x00), bench.read(0x06)), (0, 0));
        let expected = port::CONNECTED | port::CONNECT_CHANGED | port::MINUS;
        assert_eq!(bench.read(0x10), expected | port::ALWAYS | port::LOW_SPEED);
    }
}

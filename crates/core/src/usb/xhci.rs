//! eXtensible Host Controller Interface: the USB controller of computers of today
//!
//! Software puts what it wants in rings in the memory, of entries with 16 bytes (TRB), and
//! rings a doorbell. There is a ring of commands for the controller, and one for each
//! endpoint of each device. The controller tells what it has done in a ring of events, with
//! one interrupt. It gives the devices their addresses itself, and keeps what it knows of a
//! device (slot) in the memory, where software can read it.
//!
//! [`pci_function`] is its place on the bus: its registers are at base address register 0. The
//! devices belong to the machine, as with the [`uhci`](super::uhci).
//!
//! A transfer is done when software rings, as far as the device has data, and otherwise
//! later in [`Xhci::advance`]. Endpoints for interrupts are asked as often as software wants.
//!
//! # Not implemented
//! - Sockets for USB 3 and devices faster than 12 Mbit/s, which need nothing here but have
//!   no [`UsbDevice`]
//! - Hubs, and endpoints that send at a fixed rate (isochronous)
//! - Several rings of events, and holding back interrupts to send fewer of them: the value
//!   is kept
//! - Devices that wake a suspended computer
//! - Save states
//!
//! # References
//! - Intel: eXtensible Host Controller Interface for Universal Serial Bus, revision 1.2
//!   (2019). The controller says that it follows revision 1.0.

use super::{Answer, UsbDevice};
use crate::msix::MsiX;
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{DeviceMemory, Master};
use std::collections::VecDeque;

/// Sockets of the controller
pub const SOCKETS: usize = 4;
/// Devices that software can use at once
const SLOTS: usize = 16;
/// Endpoints of a device: number 0, and 15 in each direction
const ENDPOINTS: usize = 31;

/// Parts of the memory of the controller
const OPERATION: u32 = 0x40;
const SOCKET_REGISTERS: u32 = OPERATION + 0x400;
const EXTENDED: u32 = 0x800;
const RUNTIME: u32 = 0x1000;
const INTERRUPTER: u32 = RUNTIME + 0x20;
const DOORBELLS: u32 = 0x2000;
const MESSAGES: u32 = 0x3000;
const MEMORY_SIZE: u32 = 0x4000;

/// Capabilities in the configuration space
const EXPRESS: u8 = 0x80;
const MSI_X: u8 = 0xC0;

const MICROFRAME_NS: u64 = 125_000;
const ENTRY: u64 = 16;
const CONTEXT: u64 = 32;
/// A transfer with more entries than this goes round in a circle.
const MOST_ENTRIES: usize = 4096;
/// Commands and transfers that are done in one go, so that a ring which never ends does not
/// hold up the machine
const MOST_WORK: usize = 256;

mod command {
    pub const RUN: u32 = 1;
    pub const RESET: u32 = 2;
    pub const INTERRUPTS: u32 = 4;
}

mod status {
    pub const HALTED: u32 = 1;
    pub const EVENT: u32 = 8;
    pub const SOCKET: u32 = 0x10;
}

/// Status and control of a socket
mod socket {
    pub const CONNECTED: u32 = 1;
    pub const ENABLED: u32 = 1 << 1;
    pub const RESET: u32 = 1 << 4;
    pub const LINK: u32 = 0xF << 5;
    pub const LINK_ON: u32 = 0;
    pub const LINK_SUSPENDED: u32 = 3 << 5;
    pub const LINK_WAITS: u32 = 5 << 5;
    pub const LINK_NEW: u32 = 7 << 5;
    pub const LINK_WAKES: u32 = 15 << 5;
    pub const POWER: u32 = 1 << 9;
    pub const SPEED: u32 = 0xF << 10;
    pub const FULL_SPEED: u32 = 1 << 10;
    pub const LOW_SPEED: u32 = 2 << 10;
    pub const SET_LINK: u32 = 1 << 16;
    pub const CONNECT_CHANGED: u32 = 1 << 17;
    pub const RESET_DONE: u32 = 1 << 21;
    pub const LINK_CHANGED: u32 = 1 << 22;
    pub const CHANGES: u32 = 0x7F << 17;
    /// What wakes the computer
    pub const WAKE: u32 = 7 << 25;
}

/// Kinds of entries in the rings
mod kind {
    pub const NORMAL: u8 = 1;
    pub const SETUP: u8 = 2;
    pub const DATA: u8 = 3;
    pub const STATUS: u8 = 4;
    pub const LINK: u8 = 6;
    pub const EVENT_DATA: u8 = 7;
    pub const NOTHING: u8 = 8;
    pub const ENABLE_SLOT: u8 = 9;
    pub const DISABLE_SLOT: u8 = 10;
    pub const ADDRESS_DEVICE: u8 = 11;
    pub const CONFIGURE: u8 = 12;
    pub const EVALUATE: u8 = 13;
    pub const RESET_ENDPOINT: u8 = 14;
    pub const STOP_ENDPOINT: u8 = 15;
    pub const MOVE_ENDPOINT: u8 = 16;
    pub const RESET_DEVICE: u8 = 17;
    pub const NO_COMMAND: u8 = 23;
    pub const TRANSFER_EVENT: u32 = 32;
    pub const COMMAND_EVENT: u32 = 33;
    pub const SOCKET_EVENT: u32 = 34;
}

/// What an event says of a command or a transfer
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum Code {
    Success = 1,
    /// The device sent more than there is room for.
    Babble = 3,
    /// The device does not answer.
    NoAnswer = 4,
    BadEntry = 5,
    Stall = 6,
    NoSlots = 9,
    SlotOff = 11,
    EndpointOff = 12,
    Short = 13,
    BadParameter = 17,
    WrongState = 19,
    RingStopped = 24,
    Stopped = 26,
    StoppedBetween = 27,
}

/// An entry of a ring
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Entry {
    parameter: u64,
    status: u32,
    control: u32,
}

impl Entry {
    const CYCLE: u32 = 1;
    /// Of a link: the other kind of entries begins there.
    const TOGGLE: u32 = 2;
    /// Tell if the device sends less than what fits.
    const TELL_SHORT: u32 = 1 << 2;
    /// More of the same transfer follows.
    const CHAIN: u32 = 1 << 4;
    /// Tell when it is done.
    const TELL: u32 = 1 << 5;
    /// The data is in the entry itself.
    const IMMEDIATE: u32 = 1 << 6;
    /// Tell without an interrupt.
    const SILENT: u32 = 1 << 9;
    /// Data for the host, in the stages of a control transfer
    const INPUT: u32 = 1 << 16;

    fn kind(&self) -> u8 {
        (self.control >> 10 & 0x3F) as u8
    }

    fn has(&self, flag: u32) -> bool {
        self.control & flag != 0
    }

    fn slot(&self) -> usize {
        (self.control >> 24) as usize
    }

    /// The endpoint that a command is about
    fn endpoint(&self) -> usize {
        (self.control >> 16 & 0x1F) as usize
    }

    /// Bytes of data
    fn length(&self) -> usize {
        match self.kind() {
            kind::NORMAL | kind::DATA => (self.status & 0x1_FFFF) as usize,
            _ => 0,
        }
    }
}

/// A place in a ring, and which entries are new there
#[derive(Debug, Clone, Copy, Default, PartialEq, Eq)]
struct Place {
    address: u64,
    cycle: bool,
}

impl Place {
    /// An address with the cycle in its lowest bit
    fn new(value: u64) -> Self {
        Self {
            address: value & !0xF,
            cycle: value & 1 != 0,
        }
    }

    fn value(&self) -> u64 {
        self.address | self.cycle as u64
    }

    /// The entry here if it is new
    fn entry(&self, memory: &mut dyn DeviceMemory) -> Option<Entry> {
        // Software writes this part last, so it is read first.
        let control = read_dword(memory, self.address.wrapping_add(12));
        if (control & Entry::CYCLE != 0) != self.cycle {
            return None;
        }
        Some(Entry {
            parameter: read_qword(memory, self.address),
            status: read_dword(memory, self.address.wrapping_add(8)),
            control,
        })
    }

    /// The place after an entry, which may be a link
    fn after(&self, entry: &Entry) -> Self {
        if entry.kind() == kind::LINK {
            return Self {
                address: entry.parameter & !0xF,
                cycle: self.cycle ^ entry.has(Entry::TOGGLE),
            };
        }
        Self {
            address: self.address.wrapping_add(ENTRY),
            ..*self
        }
    }
}

/// As software sees it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum EndpointState {
    Running = 1,
    Halted = 2,
    Stopped = 3,
}

#[derive(Debug, Clone, PartialEq, Eq)]
struct Endpoint {
    state: EndpointState,
    /// Number 0, which has both directions
    is_control: bool,
    is_input: bool,
    /// The most bytes in a packet
    packet: usize,
    next: Place,
    /// Software has put something in the ring.
    is_rung: bool,
    /// Bytes of the transfer that are done
    moved: usize,
    /// The next packet to the device is DATA1.
    data1: bool,
    /// For interrupts: how often to ask, and when the next time is
    interval: Option<u64>,
    due: u64,
}

impl Endpoint {
    /// From the description that software made
    fn new(context: [u32; 8]) -> Result<Self, Code> {
        let (is_control, is_input, is_interrupt) = match context[1] >> 3 & 7 {
            2 => (false, false, false),
            3 => (false, false, true),
            4 => (true, false, false),
            6 => (false, true, false),
            7 => (false, true, true),
            _ => return Err(Code::BadParameter),
        };
        let packet = (context[1] >> 16) as usize;
        if packet == 0 {
            return Err(Code::BadParameter);
        }
        let interval = MICROFRAME_NS << (context[0] >> 16 & 0xFF).min(15);
        Ok(Self {
            state: EndpointState::Running,
            is_control,
            is_input,
            packet,
            next: Place::new((context[3] as u64) << 32 | context[2] as u64),
            is_rung: false,
            moved: 0,
            data1: false,
            interval: is_interrupt.then_some(interval),
            due: 0,
        })
    }
}

/// As software sees it
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
enum SlotState {
    Enabled = 0,
    Default = 1,
    Addressed = 2,
    Configured = 3,
}

/// A device that software uses
#[derive(Debug, Clone)]
struct Slot {
    state: SlotState,
    socket: usize,
    endpoints: [Option<Endpoint>; ENDPOINTS],
}

/// A transfer: its entries with their addresses, and the place after it
struct Transfer {
    entries: Vec<(u64, Entry)>,
    after: Place,
}

/// What came of the attempt to do a transfer
enum Progress {
    /// The device has nothing yet.
    Waits,
    /// All bytes, or fewer because the device had no more
    Done {
        is_short: bool,
    },
    Failed(Code),
}

/// The ring of events
#[derive(Debug, Clone, Default)]
struct Events {
    /// The table of the parts of the ring
    table_size: u32,
    table: u64,
    /// The part where the next event goes, and how much room it has. `None` if the table
    /// has not been read yet.
    place: Option<(u32, Place, u32)>,
    /// How far software has read, and that it is reading
    read: u64,
    is_busy: bool,
    /// Management and moderation of the interrupt
    management: u32,
    moderation: u32,
    /// There is something to interrupt for.
    wants: bool,
    /// Events that do not fit
    waiting: VecDeque<(Entry, bool)>,
}

impl Events {
    const PENDING: u32 = 1;
    const ENABLED: u32 = 2;

    fn part(&self, index: u32, memory: &mut dyn DeviceMemory) -> (u64, u32) {
        let at = self.table.wrapping_add(index as u64 * ENTRY);
        let size = read_dword(memory, at.wrapping_add(8)) & 0xFFFF;
        (read_qword(memory, at) & !0x3F, size.max(1))
    }

    /// Write the events that fit.
    fn write(&mut self, memory: &mut dyn DeviceMemory) {
        if self.table_size == 0 {
            return self.waiting.clear();
        }
        while let Some((mut event, is_silent)) = self.waiting.front().copied() {
            let (index, place, room) = self.place.unwrap_or_else(|| {
                let (address, size) = self.part(0, memory);
                let cycle = true;
                (0, Place { address, cycle }, size)
            });
            let next = if room > 1 {
                let address = place.address.wrapping_add(ENTRY);
                (index, Place { address, ..place }, room - 1)
            } else {
                let index = (index + 1) % self.table_size;
                let (address, size) = self.part(index, memory);
                let cycle = place.cycle ^ (index == 0);
                (index, Place { address, cycle }, size)
            };
            if next.1.address == self.read {
                // Full
                return;
            }
            event.control |= place.cycle as u32;
            // The part with the cycle comes last: another processor may be looking.
            let mut content = event.parameter.to_le_bytes().to_vec();
            content.extend(event.status.to_le_bytes());
            memory.write_memory(place.address, &content);
            write_dword(memory, place.address.wrapping_add(12), event.control);
            self.place = Some(next);
            self.wants |= !is_silent;
            self.waiting.pop_front();
        }
    }
}

/// The devices in the sockets, which belong to the machine and not to the controller
pub type Sockets<'a> = [Option<&'a mut dyn UsbDevice>; SOCKETS];

pub struct Xhci {
    command: u32,
    status: u32,
    notifications: u32,
    /// The ring of commands, and whether the controller is at work there
    commands: Place,
    commands_run: bool,
    /// What the doorbell of the commands has said
    commands_rung: bool,
    contexts: u64,
    most_slots: u32,
    sockets: [u32; SOCKETS],
    /// Something has changed there, and software has been told.
    changed: [bool; SOCKETS],
    told: [bool; SOCKETS],
    slots: [Option<Slot>; SLOTS],
    events: Events,
    /// Time since the controller was started
    ns: u64,
    msix: MsiX,
}

impl Default for Xhci {
    fn default() -> Self {
        Self::new()
    }
}

/// The configuration space of a controller as it is after a reset. Systems find their driver
/// by the class, so the numbers of the maker are up to the machine.
pub fn pci_function(vendor: u16, device: u16) -> Function {
    let identity = Identity {
        vendor,
        device,
        // A USB controller with this interface
        class: 0x0C_0330,
        revision: 0,
    };
    let memory = Region::Memory64 {
        size: MEMORY_SIZE,
        prefetchable: false,
    };
    let function = Function::new(identity)
        .extended()
        .with_bar(0, memory)
        .with_express(EXPRESS);
    let mut function = Xhci::messages().add_to(function, 0, MESSAGES);
    // Its memory and its access to that of the machine can be turned on, and its pin off.
    function.set_writable(0x04, &[0x06, 0x04]);
    function.set(0x2C, &vendor.to_le_bytes());
    function.set(0x2E, &device.to_le_bytes());
    // Interrupt pin A
    function.set(0x3D, &[1]);
    // USB 3.0, and frames of the usual length
    function.set(0x60, &[0x30, 0x20]);
    function
}

fn read_dword(memory: &mut dyn DeviceMemory, address: u64) -> u32 {
    let mut data = [0; 4];
    memory.read_memory(address, &mut data);
    u32::from_le_bytes(data)
}

fn read_qword(memory: &mut dyn DeviceMemory, address: u64) -> u64 {
    let mut data = [0; 8];
    memory.read_memory(address, &mut data);
    u64::from_le_bytes(data)
}

fn write_dword(memory: &mut dyn DeviceMemory, address: u64, value: u32) {
    memory.write_memory(address, &value.to_le_bytes());
}

fn read_context(memory: &mut dyn DeviceMemory, address: u64) -> [u32; 8] {
    std::array::from_fn(|i| read_dword(memory, address.wrapping_add(i as u64 * 4)))
}

fn write_context(memory: &mut dyn DeviceMemory, address: u64, context: [u32; 8]) {
    for (i, value) in (0..).zip(context) {
        write_dword(memory, address.wrapping_add(i * 4), value);
    }
}

/// Put one half of a register with 64 bits.
fn set_half(register: &mut u64, offset: u32, v: u32) {
    let shift = (offset & 4) * 8;
    *register = *register & !(0xFFFF_FFFF << shift) | (v as u64) << shift;
}

fn half(register: u64, offset: u32) -> u32 {
    (register >> ((offset & 4) * 8)) as u32
}

impl Xhci {
    pub fn new() -> Self {
        Self {
            command: 0,
            status: status::HALTED,
            notifications: 0,
            commands: Place::default(),
            commands_run: false,
            commands_rung: false,
            contexts: 0,
            most_slots: 0,
            sockets: [socket::POWER | socket::LINK_WAITS; SOCKETS],
            changed: [false; SOCKETS],
            told: [false; SOCKETS],
            slots: std::array::from_fn(|_| None),
            events: Events::default(),
            ns: 0,
            msix: Self::messages(),
        }
    }

    fn messages() -> MsiX {
        MsiX::new(MSI_X, 1)
    }

    fn is_running(&self) -> bool {
        self.command & command::RUN != 0
    }

    /// Software has written to the configuration space.
    pub fn configured(&mut self, function: &Function) {
        self.msix.configured(function);
    }

    /// The controller holds up its interrupt pin.
    pub fn interrupt(&self) -> bool {
        !self.msix.is_on() && self.wants_interrupt()
    }

    fn wants_interrupt(&self) -> bool {
        const BOTH: u32 = Events::PENDING | Events::ENABLED;
        self.events.management & BOTH == BOTH && self.command & command::INTERRUPTS != 0
    }

    // --------------------------------------------------------------
    // Registers
    // --------------------------------------------------------------

    pub fn read(&self, offset: u32, data: &mut [u8]) {
        if let Some(offset) = offset.checked_sub(MESSAGES) {
            let (offset, size) = (offset as usize, self.msix.size());
            data.fill(0);
            if offset < size {
                let length = data.len().min(size - offset);
                self.msix.read(offset, &mut data[..length]);
            }
            return;
        }
        for (offset, byte) in (offset..).zip(data) {
            *byte = self.read_register(offset & !3).to_le_bytes()[offset as usize & 3];
        }
    }

    fn read_register(&self, offset: u32) -> u32 {
        let events = &self.events;
        match offset {
            // Where the other registers begin, and revision 1.0
            0x00 => 0x0100 << 16 | OPERATION,
            // Devices, one interrupt, and sockets
            0x04 => (SOCKETS as u32) << 24 | 1 << 8 | SLOTS as u32,
            // Software stays one frame ahead. The ring of events has up to 16 parts.
            0x08 => 4 << 4 | 1 << 3 | 1,
            // Addresses have 64 bits, and there are extended capabilities.
            0x10 => (EXTENDED / 4) << 16 | 1,
            0x14 => DOORBELLS,
            0x18 => RUNTIME,
            // All sockets are for USB 2.0, from number 1.
            EXTENDED => 0x0200_0002,
            0x804 => u32::from_le_bytes(*b"USB "),
            0x808 => (SOCKETS as u32) << 8 | 1,
            // Microframes since the start
            RUNTIME => (self.ns / MICROFRAME_NS) as u32 & 0x3FFF,
            INTERRUPTER.. if offset < INTERRUPTER + 0x20 => match offset - INTERRUPTER {
                0x00 => events.management,
                0x04 => events.moderation,
                0x08 => events.table_size,
                0x10 | 0x14 => half(events.table, offset),
                0x18 => events.read as u32 | (events.is_busy as u32) << 3,
                0x1C => half(events.read, offset),
                _ => 0,
            },
            SOCKET_REGISTERS.. => {
                let (index, register) = Self::socket_register(offset);
                match (self.sockets.get(index), register) {
                    (Some(state), 0) => *state,
                    _ => 0,
                }
            }
            OPERATION.. => match offset - OPERATION {
                0x00 => self.command,
                0x04 => self.status,
                // Pages of 4 KB
                0x08 => 1,
                0x14 => self.notifications,
                0x18 => (self.commands_run as u32) << 3,
                0x30 | 0x34 => half(self.contexts, offset - OPERATION),
                0x38 => self.most_slots,
                _ => 0,
            },
            _ => 0,
        }
    }

    /// The number of the socket, and its register
    fn socket_register(offset: u32) -> (usize, u32) {
        let offset = offset - SOCKET_REGISTERS;
        ((offset / 16) as usize, offset % 16)
    }

    pub fn write(&mut self, offset: u32, data: &[u8], memory: Master, sockets: &mut Sockets) {
        if let Some(offset) = offset.checked_sub(MESSAGES) {
            return self.msix.write(offset as usize, data, memory);
        }
        // Software writes 32 or 64 bits at once.
        let (parts, rest) = data.as_chunks::<4>();
        if offset.is_multiple_of(4) && rest.is_empty() {
            for (offset, part) in (offset..).step_by(4).zip(parts) {
                self.write_register(offset, u32::from_le_bytes(*part), sockets);
            }
        }
        self.work(memory, sockets);
    }

    fn write_register(&mut self, offset: u32, v: u32, sockets: &mut Sockets) {
        match offset {
            DOORBELLS.. => self.ring(((offset - DOORBELLS) / 4) as usize, v),
            INTERRUPTER.. if offset < INTERRUPTER + 0x20 => {
                self.write_interrupter(offset - INTERRUPTER, v);
            }
            RUNTIME.. => {}
            SOCKET_REGISTERS.. => {
                let (index, register) = Self::socket_register(offset);
                if index < SOCKETS && register == 0 {
                    self.write_socket(index, v, sockets);
                }
            }
            OPERATION.. => self.write_operation(offset - OPERATION, v),
            _ => {}
        }
    }

    fn write_operation(&mut self, offset: u32, v: u32) {
        match offset {
            0x00 if v & command::RESET != 0 => {
                let msix = std::mem::replace(&mut self.msix, Self::messages());
                *self = Self {
                    msix,
                    ..Self::new()
                };
            }
            0x00 => {
                self.command = v & 0xC0F;
                if self.is_running() {
                    self.status &= !status::HALTED;
                } else {
                    self.status |= status::HALTED;
                    self.commands_run = false;
                }
            }
            // Bits that software clears with a 1
            0x04 => self.status &= !(v & (status::EVENT | status::SOCKET | 1 << 2 | 1 << 10)),
            0x14 => self.notifications = v & 0xFFFF,
            0x18 if self.commands_run => {
                // Stop, or give up the command: those here are done already.
                if v & 6 != 0 {
                    self.commands_run = false;
                    self.commands_rung = false;
                    let place = self.commands.address;
                    self.tell_command(place, Code::RingStopped, 0);
                }
            }
            0x18 => {
                set_half(&mut self.commands.address, 0, v & !0x3F);
                self.commands.cycle = v & 1 != 0;
            }
            0x1C if !self.commands_run => set_half(&mut self.commands.address, 4, v),
            0x30 => set_half(&mut self.contexts, 0, v & !0x3F),
            0x34 => set_half(&mut self.contexts, 4, v),
            0x38 => self.most_slots = v & 0xFF,
            _ => {}
        }
    }

    fn write_interrupter(&mut self, offset: u32, v: u32) {
        let events = &mut self.events;
        match offset {
            0x00 => {
                let pending = events.management & !v & Events::PENDING;
                events.management = v & Events::ENABLED | pending;
            }
            0x04 => events.moderation = v,
            0x08 => events.table_size = (v & 0xFFFF).min(16),
            0x10 | 0x14 => {
                let v = if offset == 0x10 { v & !0x3F } else { v };
                set_half(&mut events.table, offset, v);
                // The ring starts over.
                events.place = None;
            }
            0x18 => {
                set_half(&mut events.read, 0, v & !0xF);
                events.is_busy &= v & 8 == 0;
            }
            0x1C => set_half(&mut events.read, 4, v),
            _ => {}
        }
    }

    fn write_socket(&mut self, index: usize, v: u32, sockets: &mut Sockets) {
        let state = &mut self.sockets[index];
        *state &= !(v & socket::CHANGES);
        *state = *state & !socket::WAKE | v & socket::WAKE;
        let is_there = *state & socket::CONNECTED != 0;
        if v & socket::ENABLED != 0 && *state & socket::ENABLED != 0 {
            // Writing a 1 turns it off.
            *state = *state & !(socket::ENABLED | socket::LINK) | socket::LINK_NEW;
        }
        if v & socket::RESET != 0 && is_there {
            if let Some(device) = &mut sockets[index] {
                device.reset();
            }
            *state = *state & !socket::LINK | socket::LINK_ON;
            *state |= socket::ENABLED | socket::RESET_DONE;
        } else if v & socket::SET_LINK != 0 && *state & socket::ENABLED != 0 {
            let (before, link) = (*state & socket::LINK, v & socket::LINK);
            let is_sleeping = [socket::LINK_SUSPENDED, socket::LINK_WAKES].contains(&before);
            match link {
                socket::LINK_SUSPENDED => {}
                socket::LINK_WAKES if before == socket::LINK_SUSPENDED => {}
                socket::LINK_ON if is_sleeping => *state |= socket::LINK_CHANGED,
                _ => return,
            }
            *state = *state & !socket::LINK | link;
        }
    }

    /// Notice devices that were plugged in or taken out, and tell what has changed.
    fn look_at_sockets(&mut self, sockets: &Sockets) {
        for (state, device) in self.sockets.iter_mut().zip(sockets) {
            if device.is_some() == (*state & socket::CONNECTED != 0) {
                continue;
            }
            *state &= !(socket::CONNECTED | socket::ENABLED | socket::LINK | socket::SPEED);
            *state |= socket::CONNECT_CHANGED;
            *state |= match device {
                None => socket::LINK_WAITS,
                Some(device) => {
                    let speed = match device.is_low_speed() {
                        true => socket::LOW_SPEED,
                        false => socket::FULL_SPEED,
                    };
                    socket::CONNECTED | socket::LINK_NEW | speed
                }
            };
        }
        for index in 0..SOCKETS {
            let is_changed = self.sockets[index] & socket::CHANGES != 0;
            if !std::mem::replace(&mut self.changed[index], is_changed) && is_changed {
                self.status |= status::SOCKET;
            }
            let must_tell = is_changed && self.is_running();
            if must_tell && !self.told[index] {
                let entry = Entry {
                    parameter: (index as u64 + 1) << 24,
                    status: (Code::Success as u32) << 24,
                    control: kind::SOCKET_EVENT << 10,
                };
                self.events.waiting.push_back((entry, false));
            }
            self.told[index] = must_tell;
        }
    }

    // --------------------------------------------------------------
    // Work
    // --------------------------------------------------------------

    /// A doorbell: 0 is for the commands, and the others are for the devices.
    fn ring(&mut self, number: usize, v: u32) {
        if !self.is_running() {
            return;
        }
        if number == 0 {
            self.commands_rung = true;
            self.commands_run = true;
        } else if let Some(Some(slot)) = self.slots.get_mut(number - 1) {
            let target = (v as usize & 0xFF).wrapping_sub(1);
            if let Some(Some(endpoint)) = slot.endpoints.get_mut(target) {
                endpoint.is_rung |= endpoint.state != EndpointState::Halted;
            }
        }
    }

    /// Time passes: ask the devices that had nothing yet.
    pub fn advance(&mut self, ns: u64, memory: Master, sockets: &mut Sockets) {
        if self.is_running() {
            self.ns += ns;
        }
        self.work(memory, sockets);
    }

    fn work(&mut self, memory: Master, sockets: &mut Sockets) {
        self.look_at_sockets(sockets);
        let Some(memory) = memory else { return };
        self.events.write(memory);
        let mut left = MOST_WORK;
        while self.is_running() && self.commands_rung && self.events.waiting.is_empty() {
            if left == 0 || !self.next_command(memory, sockets) {
                break;
            }
            self.events.write(memory);
            left -= 1;
        }
        for slot in 0..SLOTS {
            for endpoint in 0..ENDPOINTS {
                while left > 0 && self.is_running() && self.events.waiting.is_empty() {
                    let goes_on = self.next_transfer(slot, endpoint, memory, sockets);
                    self.events.write(memory);
                    if !goes_on {
                        break;
                    }
                    left -= 1;
                }
            }
        }
        self.send_interrupt(memory);
    }

    fn send_interrupt(&mut self, memory: &mut dyn DeviceMemory) {
        let events = &mut self.events;
        // Software may have read them all by now.
        events.wants &= events
            .place
            .is_some_and(|(_, place, _)| place.address != events.read);
        // While software reads events, it sees the new ones too.
        if events.wants && !events.is_busy {
            events.wants = false;
            events.is_busy = true;
            events.management |= Events::PENDING;
            self.status |= status::EVENT;
        }
        if self.msix.is_on() && self.wants_interrupt() {
            self.events.management &= !Events::PENDING;
            self.msix.raise(0, Some(memory));
        }
        self.msix.deliver(Some(memory));
    }

    fn tell_command(&mut self, address: u64, code: Code, slot: usize) {
        let entry = Entry {
            parameter: address,
            status: (code as u32) << 24,
            control: kind::COMMAND_EVENT << 10 | (slot as u32) << 24,
        };
        self.events.waiting.push_back((entry, false));
    }

    // --------------------------------------------------------------
    // Commands
    // --------------------------------------------------------------

    /// Do a command. False if there is none.
    fn next_command(&mut self, memory: &mut dyn DeviceMemory, sockets: &mut Sockets) -> bool {
        let place = self.commands;
        let Some(entry) = place.entry(memory) else {
            self.commands_rung = false;
            return false;
        };
        self.commands = place.after(&entry);
        if entry.kind() == kind::LINK {
            if entry.has(Entry::TELL) {
                self.tell_command(place.address, Code::Success, 0);
            }
            return true;
        }
        let number = entry.slot();
        let (code, number) = match entry.kind() {
            kind::NO_COMMAND => (Code::Success, number),
            kind::ENABLE_SLOT => {
                let count = SLOTS.min(self.most_slots as usize);
                match self.slots[..count].iter().position(Option::is_none) {
                    None => (Code::NoSlots, 0),
                    Some(index) => {
                        self.slots[index] = Some(Slot {
                            state: SlotState::Enabled,
                            socket: 0,
                            endpoints: std::array::from_fn(|_| None),
                        });
                        (Code::Success, index + 1)
                    }
                }
            }
            kind::DISABLE_SLOT..=kind::RESET_DEVICE => {
                let index = number.wrapping_sub(1);
                // Out while the command works on it
                let slot = self.slots.get_mut(index).and_then(Option::take);
                let code = match slot {
                    None => Code::SlotOff,
                    Some(mut slot) => {
                        let result = self.command(&entry, &mut slot, memory, sockets);
                        if entry.kind() != kind::DISABLE_SLOT {
                            self.slots[index] = Some(slot);
                        }
                        result.err().unwrap_or(Code::Success)
                    }
                };
                (code, number)
            }
            _ => (Code::BadEntry, number),
        };
        self.tell_command(place.address, code, number);
        true
    }

    /// Where the controller tells what it knows of a device
    fn context(&self, slot: usize, memory: &mut dyn DeviceMemory) -> u64 {
        read_qword(memory, self.contexts.wrapping_add(slot as u64 * 8)) & !0x3F
    }

    fn command(
        &mut self,
        entry: &Entry,
        slot: &mut Slot,
        memory: &mut dyn DeviceMemory,
        sockets: &mut Sockets,
    ) -> Result<(), Code> {
        let context = self.context(entry.slot(), memory);
        // What software wants comes after a list of what to drop and what to add.
        let input = entry.parameter & !0xF;
        let drop = read_dword(memory, input);
        let add = read_dword(memory, input.wrapping_add(4));
        let wanted = |index: usize| input.wrapping_add((index as u64 + 1) * CONTEXT);
        let at = |index: usize| context.wrapping_add(index as u64 * CONTEXT);

        match entry.kind() {
            kind::DISABLE_SLOT => {
                write_dword(memory, at(0).wrapping_add(12), 0);
            }
            kind::ADDRESS_DEVICE => {
                /// Without the request to the device
                const ONLY_PREPARE: u32 = 1 << 9;
                let is_ready = match slot.state {
                    SlotState::Enabled => true,
                    SlotState::Default => !entry.has(ONLY_PREPARE),
                    _ => false,
                };
                if !is_ready {
                    return Err(Code::WrongState);
                }
                let mut device = read_context(memory, wanted(0));
                let endpoint = read_context(memory, wanted(1));
                let socket = (device[1] >> 16 & 0xFF) as usize;
                // Without hubs, no device has a route.
                if add & 3 != 3 || !(1..=SOCKETS).contains(&socket) || device[0] & 0xF_FFFF != 0 {
                    return Err(Code::BadParameter);
                }
                let control = Endpoint::new(endpoint)?;
                if !control.is_control {
                    return Err(Code::BadParameter);
                }
                let (mut address, mut state) = (0, SlotState::Default);
                if !entry.has(ONLY_PREPARE) {
                    let found = self.device(socket - 1, sockets);
                    let found = found.ok_or(Code::NoAnswer)?;
                    address = entry.slot() as u8;
                    found.setup(0, [0, 5, address, 0, 0, 0, 0, 0]);
                    match found.input(0, 0).0 {
                        Answer::Data(_) => found.input_done(0),
                        _ => return Err(Code::NoAnswer),
                    }
                    state = SlotState::Addressed;
                }
                slot.socket = socket - 1;
                slot.state = state;
                slot.endpoints = std::array::from_fn(|_| None);
                slot.endpoints[0] = Some(control);
                device[3] = address as u32 | (slot.state as u32) << 27;
                write_context(memory, at(0), device);
                write_context(memory, at(1), endpoint);
                Self::write_endpoint(slot, 1, context, memory);
            }
            kind::CONFIGURE => {
                const REMOVE_ALL: u32 = 1 << 9;
                if !matches!(slot.state, SlotState::Addressed | SlotState::Configured) {
                    return Err(Code::WrongState);
                }
                let mut device = read_context(memory, at(0));
                let (drop, add) = match entry.has(REMOVE_ALL) {
                    true => (u32::MAX, 0),
                    false => (drop, add),
                };
                // All are checked before the first one changes.
                let mut new = Vec::new();
                for index in (2..=ENDPOINTS).filter(|index| add >> index & 1 != 0) {
                    let description = read_context(memory, wanted(index));
                    let mut endpoint = Endpoint::new(description)?;
                    if endpoint.is_control || endpoint.is_input != (index % 2 == 1) {
                        return Err(Code::BadParameter);
                    }
                    endpoint.due = self.ns;
                    new.push((index, description, endpoint));
                }
                for index in (2..=ENDPOINTS).filter(|index| drop >> index & 1 != 0) {
                    slot.endpoints[index - 1] = None;
                    Self::write_endpoint(slot, index, context, memory);
                }
                for (index, description, endpoint) in new {
                    slot.endpoints[index - 1] = Some(endpoint);
                    write_context(memory, at(index), description);
                    Self::write_endpoint(slot, index, context, memory);
                }
                let last = slot.endpoints.iter().rposition(Option::is_some);
                let last = last.map_or(0, |last| last as u32 + 1);
                slot.state = match last {
                    2.. => SlotState::Configured,
                    _ => SlotState::Addressed,
                };
                device[0] = device[0] & !(0x1F << 27) | last << 27;
                device[3] = device[3] & 0xFF | (slot.state as u32) << 27;
                write_context(memory, at(0), device);
            }
            kind::EVALUATE => {
                if slot.state == SlotState::Enabled {
                    return Err(Code::WrongState);
                }
                if add & 1 != 0 {
                    // How long the device may take to wake, and the ring of events
                    let new = read_context(memory, wanted(0));
                    let mut device = read_context(memory, at(0));
                    device[1] = device[1] & !0xFFFF | new[1] & 0xFFFF;
                    device[2] = device[2] & !(0x3FF << 22) | new[2] & 0x3FF << 22;
                    write_context(memory, at(0), device);
                }
                if let (true, Some(control)) = (add & 2 != 0, &mut slot.endpoints[0]) {
                    let new = read_dword(memory, wanted(1).wrapping_add(4)) >> 16;
                    if new == 0 {
                        return Err(Code::BadParameter);
                    }
                    control.packet = new as usize;
                    let at = at(1).wrapping_add(4);
                    let before = read_dword(memory, at);
                    write_dword(memory, at, before & 0xFFFF | new << 16);
                }
            }
            kind::RESET_DEVICE => {
                if !matches!(slot.state, SlotState::Addressed | SlotState::Configured) {
                    return Err(Code::WrongState);
                }
                slot.state = SlotState::Default;
                for index in 2..=ENDPOINTS {
                    slot.endpoints[index - 1] = None;
                    Self::write_endpoint(slot, index, context, memory);
                }
                if let Some(control) = &mut slot.endpoints[0] {
                    control.state = EndpointState::Running;
                    control.is_rung = false;
                    control.moved = 0;
                }
                Self::write_endpoint(slot, 1, context, memory);
                let mut device = read_context(memory, at(0));
                device[0] = device[0] & !(0x1F << 27) | 1 << 27;
                device[3] = (slot.state as u32) << 27;
                write_context(memory, at(0), device);
            }
            _ => self.command_endpoint(entry, slot, context, memory)?,
        }
        Ok(())
    }

    /// The commands for one endpoint
    fn command_endpoint(
        &mut self,
        entry: &Entry,
        slot: &mut Slot,
        context: u64,
        memory: &mut dyn DeviceMemory,
    ) -> Result<(), Code> {
        let index = entry.endpoint();
        let target = slot.endpoints.get_mut(index.wrapping_sub(1));
        let Some(Some(endpoint)) = target else {
            return Err(Code::EndpointOff);
        };
        match (entry.kind(), endpoint.state) {
            (kind::RESET_ENDPOINT, EndpointState::Halted) => {
                /// The transfer goes on as if nothing had happened.
                const KEEP: u32 = 1 << 9;
                endpoint.state = EndpointState::Stopped;
                if !entry.has(KEEP) {
                    endpoint.moved = 0;
                    endpoint.data1 = false;
                }
            }
            (kind::STOP_ENDPOINT, EndpointState::Running) => {
                endpoint.state = EndpointState::Stopped;
                endpoint.is_rung = false;
                // Software hears where the ring stopped, and how much of a transfer is left.
                let (place, moved) = (endpoint.next, endpoint.moved);
                let transfer = match moved {
                    0 => None,
                    _ => Self::transfer(endpoint, memory).ok().flatten(),
                };
                let (address, code, left) = match transfer {
                    Some(transfer) => {
                        let (address, left) = transfer.place_of(moved);
                        (address, Code::Stopped, left)
                    }
                    None => (place.address, Code::StoppedBetween, 0),
                };
                self.tell_transfer(entry.slot(), index, address, code, left, 0);
            }
            (kind::MOVE_ENDPOINT, EndpointState::Stopped) => {
                endpoint.next = Place::new(entry.parameter);
                endpoint.moved = 0;
            }
            _ => return Err(Code::WrongState),
        }
        Self::write_endpoint(slot, index, context, memory);
        Ok(())
    }

    /// Tell software the state of an endpoint and how far it is in its ring.
    fn write_endpoint(slot: &Slot, index: usize, context: u64, memory: &mut dyn DeviceMemory) {
        let at = context.wrapping_add(index as u64 * CONTEXT);
        let before = read_dword(memory, at) & !7;
        let Some(endpoint) = &slot.endpoints[index - 1] else {
            return write_dword(memory, at, before);
        };
        let place = endpoint.next.value();
        memory.write_memory(at.wrapping_add(8), &place.to_le_bytes());
        write_dword(memory, at, before | endpoint.state as u32);
    }

    // --------------------------------------------------------------
    // Transfers
    // --------------------------------------------------------------

    /// The device in a socket, if software has turned the socket on
    fn device<'a>(&self, index: usize, sockets: &'a mut Sockets) -> Option<&'a mut dyn UsbDevice> {
        let is_on = self.sockets[index] & socket::ENABLED != 0;
        match &mut sockets[index] {
            Some(device) if is_on => Some(&mut **device),
            _ => None,
        }
    }

    /// The next transfer, when all of it is in the ring
    fn transfer(
        endpoint: &mut Endpoint,
        memory: &mut dyn DeviceMemory,
    ) -> Result<Option<Transfer>, Code> {
        let mut place = endpoint.next;
        let mut entries = Vec::new();
        for _ in 0..MOST_ENTRIES {
            let Some(entry) = place.entry(memory) else {
                return Ok(None);
            };
            let after = place.after(&entry);
            let is_link = entry.kind() == kind::LINK;
            if !is_link || !entries.is_empty() || entry.has(Entry::TELL) {
                entries.push((place.address, entry));
            } else {
                // Between two transfers
                endpoint.next = after;
            }
            place = after;
            if !is_link && !entry.has(Entry::CHAIN) {
                return Ok(Some(Transfer { entries, after }));
            }
        }
        Err(Code::BadEntry)
    }

    /// Do the next transfer of an endpoint. False if it cannot go on now.
    fn next_transfer(
        &mut self,
        slot: usize,
        index: usize,
        memory: &mut dyn DeviceMemory,
        sockets: &mut Sockets,
    ) -> bool {
        let Some(Slot {
            socket, endpoints, ..
        }) = &mut self.slots[slot]
        else {
            return false;
        };
        let Some(endpoint) = &mut endpoints[index] else {
            return false;
        };
        let link = self.sockets[*socket] & socket::LINK;
        let is_asleep = [socket::LINK_SUSPENDED, socket::LINK_WAKES].contains(&link);
        if !endpoint.is_rung || is_asleep || endpoint.interval.is_some() && endpoint.due > self.ns {
            return false;
        }
        if let Some(interval) = endpoint.interval {
            endpoint.due = self.ns + interval;
        }
        let socket = *socket;
        let mut endpoint = endpoint.clone();
        let was_stopped = endpoint.state == EndpointState::Stopped;
        endpoint.state = EndpointState::Running;
        let found = Self::transfer(&mut endpoint, memory);
        let (transfer, progress) = match found {
            Ok(None) => {
                endpoint.is_rung = false;
                (None, Progress::Waits)
            }
            Ok(Some(transfer)) => {
                let progress = match self.device(socket, sockets) {
                    None => Progress::Failed(Code::NoAnswer),
                    Some(device) => {
                        transfer.carry_out(&mut endpoint, index.div_ceil(2) as u8, device, memory)
                    }
                };
                (Some(transfer), progress)
            }
            Err(code) => {
                let entries = Vec::new();
                let after = endpoint.next;
                (Some(Transfer { entries, after }), Progress::Failed(code))
            }
        };
        let mut is_changed = was_stopped;
        let mut goes_on = false;
        match (progress, &transfer) {
            (Progress::Done { is_short }, Some(transfer)) => {
                self.tell_done(slot + 1, index + 1, transfer, endpoint.moved, is_short);
                endpoint.next = transfer.after;
                endpoint.moved = 0;
                goes_on = true;
            }
            (Progress::Failed(code), Some(transfer)) => {
                let (address, left) = match transfer.entries.is_empty() {
                    true => (endpoint.next.address, 0),
                    false => transfer.place_of(endpoint.moved),
                };
                self.tell_transfer(slot + 1, index + 1, address, code, left, 0);
                endpoint.state = EndpointState::Halted;
                endpoint.is_rung = false;
                is_changed = true;
            }
            _ => {}
        }
        if let Some(slot_state) = &mut self.slots[slot] {
            slot_state.endpoints[index] = Some(endpoint);
        }
        if is_changed {
            let context = self.context(slot + 1, memory);
            if let Some(state) = &self.slots[slot] {
                Self::write_endpoint(state, index + 1, context, memory);
            }
        }
        goes_on
    }

    /// Events for the entries of a transfer that is done, where software wants them
    fn tell_done(
        &mut self,
        slot: usize,
        endpoint: usize,
        transfer: &Transfer,
        moved: usize,
        is_short: bool,
    ) {
        // Bytes before the entry, and those that an event has told of
        let (mut before, mut told) = (0, 0);
        // What was left of the entry where the data ended
        let mut short = None;
        let mut has_told_short = false;
        for (address, entry) in &transfer.entries {
            let flags = entry.control & Entry::SILENT;
            if entry.kind() == kind::EVENT_DATA {
                // It tells how much came since the last one, and a number of software.
                const IS_DATA: u32 = 4;
                let code = match short {
                    Some(_) => Code::Short,
                    None => Code::Success,
                };
                let count = before.min(moved) - told;
                told += count;
                if entry.has(Entry::TELL) && !has_told_short {
                    let (number, flags) = (entry.parameter, flags | IS_DATA);
                    self.tell_transfer(slot, endpoint, number, code, count, flags);
                }
                has_told_short = short.is_some();
                continue;
            }
            before += entry.length();
            let is_first = is_short && short.is_none() && before > moved;
            if is_first {
                short = Some(before - moved);
            }
            let (code, left) = match short {
                Some(left) => (Code::Short, left),
                None => (Code::Success, 0),
            };
            if entry.has(Entry::TELL) || is_first && entry.has(Entry::TELL_SHORT) {
                self.tell_transfer(slot, endpoint, *address, code, left, flags);
            }
        }
    }

    fn tell_transfer(
        &mut self,
        slot: usize,
        endpoint: usize,
        parameter: u64,
        code: Code,
        length: usize,
        flags: u32,
    ) {
        let is_silent = flags & Entry::SILENT != 0;
        let control = kind::TRANSFER_EVENT << 10 | flags & !Entry::SILENT;
        let entry = Entry {
            parameter,
            status: (code as u32) << 24 | length as u32 & 0xFF_FFFF,
            control: control | (endpoint as u32) << 16 | (slot as u32) << 24,
        };
        self.events.waiting.push_back((entry, is_silent));
    }
}

impl Transfer {
    /// The entry where the byte after `moved` bytes goes, and how many are left of it
    fn place_of(&self, moved: usize) -> (u64, usize) {
        let mut end = 0;
        let mut last = (0, 0);
        for (address, entry) in &self.entries {
            end += entry.length();
            last = (*address, end.saturating_sub(moved));
            if end > moved {
                break;
            }
        }
        last
    }

    fn length(&self) -> usize {
        self.entries.iter().map(|(_, entry)| entry.length()).sum()
    }

    /// The parts of the memory for `length` bytes from `offset`
    fn parts(&self, offset: usize, length: usize) -> Vec<(u64, usize, usize)> {
        let (mut begin, mut parts) = (0, Vec::new());
        for (address, entry) in &self.entries {
            let end = begin + entry.length();
            let (first, last) = (offset.max(begin), (offset + length).min(end));
            if first < last {
                let start = match entry.has(Entry::IMMEDIATE) {
                    true => *address,
                    false => entry.parameter,
                };
                let at = start.wrapping_add((first - begin) as u64);
                parts.push((at, first - offset, last - offset));
            }
            begin = end;
        }
        parts
    }

    fn carry_out(
        &self,
        endpoint: &mut Endpoint,
        number: u8,
        device: &mut dyn UsbDevice,
        memory: &mut dyn DeviceMemory,
    ) -> Progress {
        const DONE: Progress = Progress::Done { is_short: false };
        let Some((_, first)) = self.entries.first() else {
            return DONE;
        };
        let mut is_input = endpoint.is_input;
        match first.kind() {
            kind::SETUP if endpoint.is_control => {
                device.setup(0, first.parameter.to_le_bytes());
                // What follows starts with DATA1.
                endpoint.data1 = true;
                return DONE;
            }
            kind::DATA if endpoint.is_control => is_input = first.has(Entry::INPUT),
            kind::STATUS if endpoint.is_control => {
                let answer = match first.has(Entry::INPUT) {
                    true => device.input(0, endpoint.packet).0,
                    false => device.output(0, &[], true),
                };
                return match answer {
                    Answer::Data(_) => {
                        if first.has(Entry::INPUT) {
                            device.input_done(0);
                        }
                        DONE
                    }
                    Answer::Nak => Progress::Waits,
                    Answer::Stall => Progress::Failed(Code::Stall),
                };
            }
            kind::NORMAL if !endpoint.is_control => {}
            kind::NOTHING | kind::LINK | kind::EVENT_DATA => return DONE,
            _ => return Progress::Failed(Code::BadEntry),
        }

        let length = self.length();
        loop {
            let left = length - endpoint.moved;
            if is_input {
                let data = match device.input(number, endpoint.packet).0 {
                    Answer::Data(data) => data,
                    Answer::Nak => return Progress::Waits,
                    Answer::Stall => return Progress::Failed(Code::Stall),
                };
                if data.len() > left {
                    return Progress::Failed(Code::Babble);
                }
                for (at, first, last) in self.parts(endpoint.moved, data.len()) {
                    memory.write_memory(at, &data[first..last]);
                }
                device.input_done(number);
                endpoint.moved += data.len();
                if data.len() < endpoint.packet && data.len() < left {
                    return Progress::Done { is_short: true };
                }
            } else {
                let mut data = vec![0; left.min(endpoint.packet)];
                for (at, first, last) in self.parts(endpoint.moved, data.len()) {
                    memory.read_memory(at, &mut data[first..last]);
                }
                match device.output(number, &data, endpoint.data1) {
                    Answer::Data(_) => {}
                    Answer::Nak => return Progress::Waits,
                    Answer::Stall => return Progress::Failed(Code::Stall),
                }
                endpoint.data1 = !endpoint.data1;
                endpoint.moved += data.len();
            }
            if endpoint.moved == length {
                return DONE;
            }
            // One packet each time
            if endpoint.interval.is_some() {
                return Progress::Waits;
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::usb::mouse::UsbMouse;

    // Where things are in the memory
    const CONTEXTS: u64 = 0x1000;
    const COMMANDS: u64 = 0x2000;
    const TABLE: u64 = 0x3000;
    const EVENTS: u64 = 0x4000;
    const INPUT: u64 = 0x5000;
    const DEVICE: u64 = 0x6000;
    const CONTROL: u64 = 0x7000;
    const RING: u64 = 0x8000;
    const DATA: u64 = 0x9000;
    /// Events that fit in the ring, without the one that stays free
    const MOST_EVENTS: u32 = 15;

    const IN: usize = 3;
    const OUT: usize = 2;

    struct Memory {
        content: Vec<u8>,
        messages: usize,
    }

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            let at = address as usize;
            data.copy_from_slice(&self.content[at..at + data.len()]);
        }

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            if address >= 0xFEE0_0000 {
                self.messages += 1;
                return;
            }
            let at = address as usize;
            self.content[at..at + data.len()].copy_from_slice(data);
        }
    }

    /// A device that keeps what it gets at endpoint 1, and gives what it has packets of
    #[derive(Default)]
    struct Store {
        received: Vec<u8>,
        packets: VecDeque<Answer>,
    }

    impl UsbDevice for Store {
        fn is_low_speed(&self) -> bool {
            false
        }

        fn reset(&mut self) {}

        fn address(&self) -> u8 {
            0
        }

        fn setup(&mut self, _endpoint: u8, _request: [u8; 8]) {}

        fn input(&mut self, endpoint: u8, _length: usize) -> (Answer, bool) {
            let answer = match endpoint {
                0 => Answer::Data(vec![]),
                _ => self.packets.front().cloned().unwrap_or(Answer::Nak),
            };
            (answer, false)
        }

        fn input_done(&mut self, endpoint: u8) {
            if endpoint != 0 {
                self.packets.pop_front();
            }
        }

        fn output(&mut self, endpoint: u8, data: &[u8], is_data1: bool) -> Answer {
            if endpoint == 1 {
                let count = self.received.len() / 64;
                assert_eq!(is_data1, count % 2 == 1);
                self.received.extend(data);
            }
            Answer::Data(vec![])
        }
    }

    /// An event: its kind, the code, the parameter, the length, and the number of the slot
    type Event = (u32, u32, u64, u32, u32);

    struct Machine<T> {
        controller: Xhci,
        memory: Memory,
        device: T,
        commands: u64,
        control: u64,
        /// Where software reads the next event, and its cycle
        event: (u32, u32),
    }

    impl<T: UsbDevice> Machine<T> {
        /// What a driver does first
        fn new(device: T) -> Self {
            let mut machine = Self {
                controller: Xhci::new(),
                memory: Memory {
                    content: vec![0; 0x2_0000],
                    messages: 0,
                },
                device,
                commands: COMMANDS,
                control: CONTROL,
                event: (0, 1),
            };
            let size = MOST_EVENTS + 1;
            machine.put(TABLE, [EVENTS as u32, 0, size, 0]);
            machine.write(OPERATION, command::RESET);
            assert_eq!(machine.read(OPERATION), 0);
            assert_eq!(machine.read(OPERATION + 4) & status::HALTED, 1);
            machine.write(OPERATION + 0x38, 8);
            machine.write(OPERATION + 0x30, CONTEXTS as u32);
            machine.write(OPERATION + 0x18, COMMANDS as u32 | 1);
            machine.write(INTERRUPTER + 8, 1);
            machine.write(INTERRUPTER + 0x18, EVENTS as u32);
            machine.write(INTERRUPTER + 0x10, TABLE as u32);
            machine.write(INTERRUPTER, Events::ENABLED);
            machine.write(OPERATION, command::RUN | command::INTERRUPTS);
            machine
        }

        /// With the device in socket 1 at address 1, and its endpoints 1
        fn with_device(device: T, kind: u32, packet: u32) -> Self {
            let mut machine = Self::new(device);
            // The socket has changed.
            let event = (kind::SOCKET_EVENT, 1, 1 << 24, 0, 0);
            assert_eq!(machine.event(), Some(event));
            let state = machine.read(SOCKET_REGISTERS);
            assert_eq!(state & 3, socket::CONNECTED);
            machine.write(SOCKET_REGISTERS, socket::POWER | socket::CONNECT_CHANGED);
            machine.write(SOCKET_REGISTERS, socket::POWER | socket::RESET);
            assert_eq!(machine.event(), Some(event));
            machine.write(SOCKET_REGISTERS, socket::POWER | socket::RESET_DONE);
            let state = machine.read(SOCKET_REGISTERS);
            assert_eq!(state & 0x3FF, 3 | socket::POWER);

            let order = |kind: u8, flags: u32| (kind as u32) << 10 | 1 << 24 | flags;
            let enable = (kind::ENABLE_SLOT as u32) << 10;
            assert_eq!(machine.command(0, enable), Code::Success as u32);
            machine.put(CONTEXTS + 8, [DEVICE as u32, 0, 0, 0]);
            // The device and its control endpoint
            machine.put(INPUT, [0, 3, 0, 0]);
            machine.put(INPUT + 0x20, [1 << 27 | 2 << 20, 1 << 16, 0, 0]);
            machine.put(INPUT + 0x40, [0, 4 << 3 | 8 << 16, CONTROL as u32 | 1, 0]);
            let address = order(kind::ADDRESS_DEVICE, 0);
            assert_eq!(machine.command(INPUT, address), 1);
            assert_eq!(machine.dword(DEVICE + 12), 2 << 27 | 1);
            assert_eq!(machine.dword(DEVICE + 0x20) & 7, 1);
            // Endpoint 1 in both directions, or only for input if it is for interrupts
            let add = if kind == 7 {
                1 << IN
            } else {
                1 << IN | 1 << OUT
            };
            machine.put(INPUT, [0, add | 1, 0, 0]);
            let place = |ring: u64| [3 << 16, kind << 3 | packet << 16, ring as u32 | 1, 0];
            machine.put(INPUT + 0x20 * (IN as u64 + 1), place(RING));
            let mut output = place(RING + 0x800);
            output[1] = 2 << 3 | packet << 16;
            machine.put(INPUT + 0x20 * (OUT as u64 + 1), output);
            let configure = order(kind::CONFIGURE, 0);
            assert_eq!(machine.command(INPUT, configure), 1);
            assert_eq!(machine.dword(DEVICE + 12) >> 27, 3);
            machine
        }

        fn put(&mut self, address: u64, values: [u32; 4]) {
            for (i, value) in (0..).zip(values) {
                write_dword(&mut self.memory, address + i * 4, value);
            }
        }

        fn dword(&mut self, address: u64) -> u32 {
            read_dword(&mut self.memory, address)
        }

        fn read(&self, offset: u32) -> u32 {
            let mut data = [0; 4];
            self.controller.read(offset, &mut data);
            u32::from_le_bytes(data)
        }

        fn write(&mut self, offset: u32, v: u32) {
            let mut sockets = [Some(&mut self.device as _), None, None, None];
            let memory = Some(&mut self.memory as _);
            self.controller
                .write(offset, &v.to_le_bytes(), memory, &mut sockets);
        }

        fn advance(&mut self, ns: u64) {
            let mut sockets = [Some(&mut self.device as _), None, None, None];
            let memory = Some(&mut self.memory as _);
            self.controller.advance(ns, memory, &mut sockets);
        }

        /// The next event. The controller is told that it was read.
        fn event(&mut self) -> Option<Event> {
            let (index, cycle) = self.event;
            let at = EVENTS + index as u64 * ENTRY;
            let [low, high, status, control] =
                std::array::from_fn(|i| self.dword(at + i as u64 * 4));
            if control & 1 != cycle {
                return None;
            }
            let index = (index + 1) % (MOST_EVENTS + 1);
            self.event = (index, cycle ^ (index == 0) as u32);
            self.write(INTERRUPTER + 0x18, (EVENTS as u32 + index * 16) | 8);
            let parameter = (high as u64) << 32 | low as u64;
            let (code, length) = (status >> 24, status & 0xFF_FFFF);
            Some((control >> 10 & 0x3F, code, parameter, length, control >> 24))
        }

        /// Do a command, and return the code.
        fn command(&mut self, parameter: u64, control: u32) -> u32 {
            let at = self.commands;
            self.put(at, [parameter as u32, 0, 0, control | 1]);
            self.commands += ENTRY;
            self.write(DOORBELLS, 0);
            let event = self.event().expect("an event");
            assert_eq!((event.0, event.2), (kind::COMMAND_EVENT, at));
            event.1
        }

        /// A request on the control pipe with data for the host. Returns the code and what
        /// was left of the length.
        fn request(&mut self, request: [u8; 8], length: u32) -> (u32, u32) {
            let mut add = |parameter: u64, length: u32, control: u32| {
                let values = [
                    parameter as u32,
                    (parameter >> 32) as u32,
                    length,
                    control | 1,
                ];
                let at = self.control;
                for (i, value) in (0..).zip(values) {
                    write_dword(&mut self.memory, at + i * 4, value);
                }
                self.control += ENTRY;
                at
            };
            let kind = |kind: u8| (kind as u32) << 10;
            let number = u64::from_le_bytes(request);
            add(number, 8, kind(kind::SETUP) | Entry::IMMEDIATE | 3 << 16);
            let data = kind(kind::DATA) | Entry::INPUT | Entry::TELL_SHORT;
            add(DATA, length, data);
            let last = add(0, 0, kind(kind::STATUS) | Entry::TELL);
            self.write(DOORBELLS + 4, 1);
            let mut event = self.event().expect("an event");
            let first = (event.1, event.3);
            if event.1 == Code::Short as u32 {
                event = self.event().expect("the end");
                assert_eq!((event.1, event.2), (1, last));
            }
            first
        }

        /// Put an entry in a ring of the endpoints.
        fn add(&mut self, at: u64, address: u64, length: u32, flags: u32) {
            let kind = match flags >> 10 {
                0 => (kind::NORMAL as u32) << 10,
                _ => 0,
            };
            self.put(at, [address as u32, 0, length, flags | kind | 1]);
        }
    }

    #[test]
    fn a_driver_finds_the_mouse_and_gets_its_reports() {
        let mut machine = Machine::with_device(UsbMouse::default(), 7, 8);
        assert_eq!(machine.device.address(), 1);
        // The description of the device, in packets of eight bytes
        assert_eq!(machine.request([0x80, 6, 0, 1, 0, 0, 18, 0], 18), (1, 0));
        assert_eq!(machine.memory.content[DATA as usize..][..2], [18, 1]);
        // More than there is: 34 bytes
        assert_eq!(
            machine.request([0x80, 6, 0, 2, 0, 0, 255, 0], 255),
            (13, 221)
        );
        let choose = [0, 9, 1, 0, 0, 0, 0, 0];
        let request = machine.control;
        machine.put(request, [0x0001_0900, 0, 8, 0x0841]);
        machine.put(request + 16, [0, 0, 0, 0x1_1021]);
        machine.control += 32;
        assert_eq!(u64::from_le_bytes(choose), 0x0001_0900);
        machine.write(DOORBELLS + 4, 1);
        assert_eq!(machine.event().map(|event| event.1), Some(1));

        // A report when the mouse moves, and not before
        machine.add(RING, DATA, 8, Entry::TELL | Entry::TELL_SHORT);
        machine.write(DOORBELLS + 4, IN as u32);
        machine.advance(8_000_000);
        assert_eq!(machine.event(), None);
        machine.device.class.motion(5, -3);
        // It is asked every 2^3 microframes.
        machine.advance(900_000);
        assert_eq!(machine.event(), None);
        machine.advance(100_000);
        let event = (kind::TRANSFER_EVENT, Code::Short as u32, RING, 4, 1);
        assert_eq!(machine.event(), Some(event));
        assert_eq!(machine.memory.content[DATA as usize..][..4], [0, 5, 253, 0]);
    }

    /// Flags for an entry with the number of software
    const EVENT_DATA: u32 = (kind::EVENT_DATA as u32) << 10 | Entry::TELL;

    #[test]
    fn transfers_go_over_several_entries() {
        let mut machine = Machine::with_device(Store::default(), 6, 64);
        machine.device.packets = VecDeque::from([
            Answer::Data(vec![1; 64]),
            Answer::Data(vec![2; 64]),
            Answer::Data(vec![3; 10]),
            Answer::Data(vec![4; 64]),
        ]);
        // 100 and 100 bytes, of which 138 come, and the number of software
        machine.add(RING, DATA, 100, Entry::CHAIN);
        machine.add(
            RING + 16,
            DATA + 0x200,
            100,
            Entry::CHAIN | Entry::TELL_SHORT,
        );
        machine.add(RING + 32, 0x1234, 0, EVENT_DATA);
        // The ring goes on at another place, where the entries have the same cycle.
        let link = (kind::LINK as u32) << 10;
        machine.put(RING + 48, [RING as u32 + 0x100, 0, 0, link | 1]);
        machine.add(RING + 0x100, DATA + 0x400, 64, Entry::TELL);
        machine.write(DOORBELLS + 4, IN as u32);
        let event = |code: Code, parameter, length| {
            Some((kind::TRANSFER_EVENT, code as u32, parameter, length, 1))
        };
        assert_eq!(machine.event(), event(Code::Short, RING + 16, 62));
        assert_eq!(machine.event(), event(Code::Short, 0x1234, 138));
        assert_eq!(machine.event(), event(Code::Success, RING + 0x100, 0));
        let data = |at: usize| machine.memory.content[DATA as usize + at];
        assert_eq!([63, 64, 99, 100].map(data), [1, 2, 2, 0]);
        assert_eq!(
            [0x200, 0x21B, 0x21C, 0x225, 0x226].map(data),
            [2, 2, 3, 3, 0]
        );
        assert_eq!(data(0x43F), 4);

        // To the device: 150 bytes from two places
        machine.memory.content[0xA000..0xA096].fill(7);
        machine.add(RING + 0x800, 0xA000, 70, Entry::CHAIN);
        machine.add(RING + 0x810, 0xA046, 80, Entry::TELL);
        machine.write(DOORBELLS + 4, OUT as u32);
        assert_eq!(machine.event(), event(Code::Success, RING + 0x810, 0));
        assert_eq!(machine.device.received, [7; 150]);
    }

    #[test]
    fn goes_on_after_what_goes_wrong() {
        let mut machine = Machine::with_device(Store::default(), 6, 64);
        machine.device.packets = VecDeque::from([Answer::Stall]);
        machine.add(RING, DATA, 64, 0);
        machine.write(DOORBELLS + 4, IN as u32);
        // Software hears of it although it did not ask for an event.
        let event = machine.event().unwrap();
        assert_eq!((event.1, event.2, event.3), (Code::Stall as u32, RING, 64));
        let state = DEVICE + 0x20 * IN as u64;
        assert_eq!(machine.dword(state) & 7, 2);
        // It does nothing until software has looked after it.
        machine.device.packets = VecDeque::from([Answer::Data(vec![5; 64])]);
        machine.write(DOORBELLS + 4, IN as u32);
        assert_eq!(machine.event(), None);
        let order = |kind: u8| (kind as u32) << 10 | (IN as u32) << 16 | 1 << 24;
        let next = RING + 0x100;
        let wrong_state = Code::WrongState as u32;
        assert_eq!(
            machine.command(next | 1, order(kind::MOVE_ENDPOINT)),
            wrong_state
        );
        assert_eq!(machine.command(0, order(kind::RESET_ENDPOINT)), 1);
        assert_eq!(machine.command(next | 1, order(kind::MOVE_ENDPOINT)), 1);
        assert_eq!(machine.dword(state + 8), next as u32 | 1);
        machine.add(next, DATA, 128, Entry::TELL);
        machine.write(DOORBELLS + 4, IN as u32);
        assert_eq!(machine.dword(state) & 7, 1);

        // 64 of the 128 bytes are there. Software stops the endpoint.
        let at = machine.commands;
        machine.put(at, [0, 0, 0, order(kind::STOP_ENDPOINT) | 1]);
        machine.commands += ENTRY;
        machine.write(DOORBELLS, 0);
        let event = machine.event().unwrap();
        assert_eq!(
            (event.1, event.2, event.3),
            (Code::Stopped as u32, next, 64)
        );
        assert_eq!(machine.event().map(|event| event.2), Some(at));
        assert_eq!(machine.dword(state) & 7, 3);
        // And lets it go on.
        machine.device.packets = VecDeque::from([Answer::Data(vec![6; 64])]);
        machine.write(DOORBELLS + 4, IN as u32);
        assert_eq!(
            machine.event().map(|event| (event.1, event.3)),
            Some((1, 0))
        );
        assert_eq!(machine.memory.content[DATA as usize + 127], 6);
    }

    #[test]
    fn events_wait_for_room() {
        let mut machine = Machine::with_device(Store::default(), 6, 64);
        let count = MOST_EVENTS as u64 + 5;
        for i in 0..count {
            machine
                .device
                .packets
                .push_back(Answer::Data(vec![i as u8; 64]));
            machine.add(RING + i * ENTRY, DATA, 64, Entry::TELL);
        }
        machine.write(DOORBELLS + 4, IN as u32);
        // One event does not fit, and the controller stops until it does.
        assert_eq!(machine.device.packets.len(), 4);
        for i in 0..count {
            let event = machine.event().map(|event| event.2);
            assert_eq!(event, Some(RING + i * ENTRY), "{i}");
        }
        assert_eq!(machine.event(), None);
    }

    #[test]
    fn interrupts_once_until_software_has_read() {
        let mut machine = Machine::with_device(Store::default(), 6, 64);
        let nothing = (kind::NO_COMMAND as u32) << 10;
        machine.write(INTERRUPTER, Events::ENABLED | Events::PENDING);
        assert!(!machine.controller.interrupt());
        machine.command(0, nothing);
        assert!(machine.controller.interrupt());
        machine.write(INTERRUPTER, Events::ENABLED | Events::PENDING);
        assert!(!machine.controller.interrupt());

        // With messages
        let mut function = pci_function(0x1234, 0x5678);
        function.write(MSI_X + 3, 0x80);
        machine.controller.configured(&function);
        for (at, v) in [(0, 0xFEE0_0000), (4, 0), (8, 0x31), (12, 0)] {
            machine.write(MESSAGES + at, v);
        }
        let at = machine.commands;
        for i in 0..2 {
            machine.put(at + i * ENTRY, [0, 0, 0, nothing | 1]);
            machine.write(DOORBELLS, 0);
        }
        // One for both events, as software has read none
        assert_eq!(machine.memory.messages, 1);
        assert!(!machine.controller.interrupt());
        // It has read the first one, and the second one is still there.
        machine.event();
        assert_eq!(machine.memory.messages, 2);
        machine.event();
        assert_eq!(machine.memory.messages, 2);
    }

    #[test]
    fn a_device_that_is_taken_out_does_not_answer() {
        let mut machine = Machine::with_device(Store::default(), 6, 64);
        machine.add(RING, DATA, 64, Entry::TELL);
        machine.write(DOORBELLS + 4, IN as u32);
        let memory = Some(&mut machine.memory as _);
        machine
            .controller
            .advance(0, memory, &mut [None, None, None, None]);
        assert_eq!(
            machine.event().map(|event| event.0),
            Some(kind::SOCKET_EVENT)
        );
        let event = machine.event().map(|event| (event.0, event.1));
        assert_eq!(event, Some((kind::TRANSFER_EVENT, Code::NoAnswer as u32)));
    }

    #[test]
    fn refuses_what_is_not_there() {
        let mut machine = Machine::with_device(Store::default(), 6, 64);
        let order = |kind: u8, slot: u32| (kind as u32) << 10 | slot << 24;
        let slot_off = Code::SlotOff as u32;
        assert_eq!(machine.command(0, order(kind::DISABLE_SLOT, 2)), slot_off);
        assert_eq!(machine.command(0, order(kind::DISABLE_SLOT, 0)), slot_off);
        let stop = order(kind::STOP_ENDPOINT, 1) | 9 << 16;
        assert_eq!(machine.command(0, stop), Code::EndpointOff as u32);
        assert_eq!(machine.command(0, order(50, 1)), Code::BadEntry as u32);
        // Software said that it uses eight slots, and has one.
        for _ in 0..7 {
            assert_eq!(machine.command(0, order(kind::ENABLE_SLOT, 0)), 1);
        }
        let no_slots = Code::NoSlots as u32;
        assert_eq!(machine.command(0, order(kind::ENABLE_SLOT, 0)), no_slots);
        assert_eq!(machine.command(0, order(kind::RESET_DEVICE, 1)), 1);
        assert_eq!(machine.dword(DEVICE + 12) >> 27, 1);
        assert_eq!(machine.command(0, order(kind::DISABLE_SLOT, 1)), 1);
        // A ring of links that goes round
        let at = machine.commands;
        let link = (kind::LINK as u32) << 10;
        machine.put(at, [at as u32, 0, 0, link | 1]);
        machine.write(DOORBELLS, 0);
        machine.write(OPERATION, 0);
        assert_eq!(machine.read(OPERATION + 4) & 1, status::HALTED);
    }
}

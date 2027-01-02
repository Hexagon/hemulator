//! An NVMe controller for the PCI bus, with one disk
//!
//! NVM Express is how computers of today reach their disks. Software puts commands of 64
//! bytes in a queue in the memory, and tells the controller where the queue ends with one
//! write (the doorbell). The controller fetches them, moves the data itself, and puts the
//! answers in another queue. There is one pair of queues for the controller (Admin), and
//! software makes more for the data, often one for each processor, with interrupts of their
//! own ([`MsiX`]).
//!
//! The machine puts [`Nvme::function`] on its bus and connects the [`PciDevice`]. What is on
//! the disk is a [`DiskStorage`].
//!
//! A command is done when the doorbell is written, before the processor goes on. If the queue
//! for answers is full, the next ones wait until software has read some.
//!
//! # Not implemented
//! - What the controller says that it does not have: several disks, formatting, new firmware,
//!   lists of pieces of any size (SGL), pages of other sizes than 4 KB, and the commands that
//!   are optional, such as the one for unused blocks (Dataset Management)
//! - Events that the controller tells by itself. It takes the commands that wait for them,
//!   and nothing happens that it has to tell.
//! - Abort: it says that the command was not aborted, which the specification allows
//! - Save states
//!
//! # References
//! - NVM Express Base Specification, revision 1.4 (2019)

use crate::disk_storage::{content_hash, DiskStorage};
use crate::msix::MsiX;
use crate::pci::{Function, Identity, Region};
use crate::pci_device::{DeviceMemory, Master, PciDevice};

/// Pairs of queues for the data, and the one of the controller
const QUEUES: usize = 16;
const ALL_QUEUES: usize = QUEUES + 1;
/// Most entries in a queue
const MOST_ENTRIES: u32 = 1024;
const PAGE: usize = 4096;
const SECTOR: usize = 512;
/// The most data of a command, as a power of two of pages
const MOST_DATA: u8 = 7;
/// How many commands may wait for an event
const MOST_EVENTS: usize = 4;

const COMMAND_SIZE: usize = 64;
const ANSWER_SIZE: usize = 16;

/// Parts of the memory of the controller
const DOORBELLS: u32 = 0x1000;
const MESSAGES: u32 = 0x2000;
const MEMORY_SIZE: u32 = 0x4000;

/// Capabilities in the configuration space
const EXPRESS: u8 = 0x40;
const MSI_X: u8 = 0x80;

/// Offsets of the registers
mod register {
    pub const MASK_SET: u32 = 0x0C;
    pub const MASK_CLEAR: u32 = 0x10;
    pub const CONFIGURATION: u32 = 0x14;
    pub const STATUS: u32 = 0x1C;
    pub const ADMIN_SIZES: u32 = 0x24;
    pub const ADMIN_COMMANDS: u32 = 0x28;
    pub const ADMIN_ANSWERS: u32 = 0x30;
}

/// Controller configuration: on, and which set of commands, size of a page and arbitration
/// (all 0 here)
const ENABLE: u32 = 1;
const CHOICES: u32 = 0x3FF0;
const SHUTDOWN: u32 = 0xC000;
/// Controller status
const READY: u32 = 1;
const FATAL: u32 = 2;
const SHUTDOWN_DONE: u32 = 2 << 2;

/// The temperature in kelvin, and those that are too high
const TEMPERATURE: u16 = 300;
const WARM: u16 = 0x157;
const TOO_WARM: u16 = 0x161;

/// Why a command failed: the type of the status and its code
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
#[repr(u16)]
enum Failure {
    InvalidOpcode = 0x001,
    InvalidField = 0x002,
    InvalidNamespace = 0x00B,
    InvalidPointer = 0x013,
    OutOfRange = 0x080,
    AnswerQueueInvalid = 0x100,
    InvalidQueue = 0x101,
    InvalidQueueSize = 0x102,
    TooManyEvents = 0x105,
    InvalidVector = 0x108,
    InvalidLog = 0x109,
    QueueInUse = 0x10C,
    NotSaveable = 0x10D,
    WriteFault = 0x280,
    ReadError = 0x281,
}

/// What a command gives back: a number for software
type Outcome = Result<u32, Failure>;

/// A queue of commands, which software fills
#[derive(Debug, Clone, Copy)]
struct Commands {
    address: u64,
    entries: u32,
    /// The next command, and where software has put none yet
    head: u32,
    tail: u32,
    answers: usize,
}

/// A queue of answers, which software empties
#[derive(Debug, Clone, Copy)]
struct Answers {
    address: u64,
    entries: u32,
    head: u32,
    tail: u32,
    /// Changes each time the queue starts over, so software sees which answers are new.
    phase: bool,
    /// The interrupt, if it has one
    vector: Option<u16>,
}

impl Answers {
    fn is_full(&self) -> bool {
        (self.tail + 1) % self.entries == self.head
    }
}

/// A command as it is in the queue
struct Command([u8; COMMAND_SIZE]);

impl Command {
    fn dword(&self, index: usize) -> u32 {
        let at = index * 4;
        u32::from_le_bytes(std::array::from_fn(|i| self.0[at + i]))
    }

    fn qword(&self, index: usize) -> u64 {
        (self.dword(index + 1) as u64) << 32 | self.dword(index) as u64
    }

    fn opcode(&self) -> u8 {
        self.0[0]
    }

    fn id(&self) -> u16 {
        (self.dword(0) >> 16) as u16
    }

    fn namespace(&self) -> u32 {
        self.dword(1)
    }
}

/// What the controller counts for its log
#[derive(Debug, Clone, Copy, Default)]
struct Counts {
    sectors_read: u64,
    sectors_written: u64,
    reads: u64,
    writes: u64,
}

/// The values of the features that software can change
#[derive(Debug, Clone, Copy)]
struct Features {
    arbitration: u32,
    /// Too high, and too low
    temperatures: [u16; 2],
    error_recovery: u32,
    coalescing: u32,
    atomicity: u32,
    events: u32,
}

impl Default for Features {
    fn default() -> Self {
        Self {
            arbitration: 0,
            temperatures: [WARM, 0],
            error_recovery: 0,
            coalescing: 0,
            atomicity: 0,
            events: 0,
        }
    }
}

pub struct Nvme {
    disk: Box<dyn DiskStorage + Send>,
    serial: String,
    vendor: u16,
    configuration: u32,
    status: u32,
    mask: u32,
    admin_sizes: u32,
    admin_commands: u64,
    admin_answers: u64,
    commands: [Option<Commands>; ALL_QUEUES],
    answers: [Option<Answers>; ALL_QUEUES],
    /// Commands that wait for an event
    events: usize,
    features: Features,
    counts: Counts,
    msix: MsiX,
}

impl Nvme {
    /// A controller with this disk. `serial` is up to 20 characters, and no two disks of a
    /// machine have the same. The maker is that of [`function`](Self::function).
    pub fn new(vendor: u16, serial: &str, disk: Box<dyn DiskStorage + Send>) -> Self {
        Self {
            disk,
            serial: serial.to_owned(),
            vendor,
            configuration: 0,
            status: 0,
            mask: 0,
            admin_sizes: 0,
            admin_commands: 0,
            admin_answers: 0,
            commands: [None; ALL_QUEUES],
            answers: [None; ALL_QUEUES],
            events: 0,
            features: Features::default(),
            counts: Counts::default(),
            msix: MsiX::new(MSI_X, ALL_QUEUES),
        }
    }

    /// The configuration space of the controller as it is after a reset. Systems find their
    /// driver by the class, so the numbers of the maker are up to the machine.
    pub fn function(&self, device: u16) -> Function {
        let identity = Identity {
            vendor: self.vendor,
            device,
            // A disk controller for memory that keeps its contents, with NVM Express
            class: 0x01_0802,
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
        let mut function = self.msix.add_to(function, 0, MESSAGES);
        // Its memory and its access to that of the machine can be turned on, and its pin off.
        function.set_writable(0x04, &[0x06, 0x04]);
        function.set(0x2C, &self.vendor.to_le_bytes());
        function.set(0x2E, &device.to_le_bytes());
        // Interrupt pin A
        function.set(0x3D, &[1]);
        function
    }

    /// The machine starts over, with a new [`function`](Self::function). The disk stays.
    pub fn reset(&mut self) {
        let disk = std::mem::replace(&mut self.disk, Box::new(Vec::new()));
        *self = Self::new(self.vendor, &self.serial, disk);
    }

    /// What is on the disk
    pub fn disk(&self) -> &(dyn DiskStorage + Send) {
        &*self.disk
    }

    pub fn disk_mut(&mut self) -> &mut (dyn DiskStorage + Send) {
        &mut *self.disk
    }

    fn sectors(&self) -> u64 {
        self.disk.size() / SECTOR as u64
    }

    fn is_ready(&self) -> bool {
        self.status & READY != 0
    }

    // --------------------------------------------------------------
    // Registers
    // --------------------------------------------------------------

    fn read_register(&self, offset: u32) -> u32 {
        match offset {
            // Up to 1024 entries in a queue, which are all in one piece. Ready within ten
            // seconds, in units of half a second.
            0x00 => (MOST_ENTRIES - 1) | 1 << 16 | 20 << 24,
            // The commands are those for disks.
            0x04 => 1 << 5,
            // Revision 1.4
            0x08 => 0x0001_0400,
            register::MASK_SET | register::MASK_CLEAR => self.mask,
            register::CONFIGURATION => self.configuration,
            register::STATUS => self.status,
            register::ADMIN_SIZES => self.admin_sizes,
            _ => {
                let half = |value: u64| (value >> ((offset & 4) * 8)) as u32;
                match offset & !7 {
                    register::ADMIN_COMMANDS => half(self.admin_commands),
                    register::ADMIN_ANSWERS => half(self.admin_answers),
                    _ => 0,
                }
            }
        }
    }

    fn write_register(&mut self, offset: u32, v: u32) {
        match offset {
            register::MASK_SET => self.mask |= v,
            register::MASK_CLEAR => self.mask &= !v,
            register::CONFIGURATION => self.configure(v),
            register::ADMIN_SIZES => self.admin_sizes = v & 0x0FFF_0FFF,
            DOORBELLS..MESSAGES => self.ring(((offset - DOORBELLS) / 4) as usize, v),
            _ => {
                let shift = (offset & 4) * 8;
                let set = |value: &mut u64| {
                    *value = *value & !(0xFFFF_FFFF << shift) | (v as u64) << shift;
                    *value &= !(PAGE as u64 - 1);
                };
                match offset & !7 {
                    register::ADMIN_COMMANDS => set(&mut self.admin_commands),
                    register::ADMIN_ANSWERS => set(&mut self.admin_answers),
                    _ => {}
                }
            }
        }
    }

    fn configure(&mut self, v: u32) {
        let before = std::mem::replace(&mut self.configuration, v);
        match (before & ENABLE != 0, v & ENABLE != 0) {
            (false, true) => self.start(),
            (true, false) => {
                self.status = 0;
                self.mask = 0;
                self.commands = [None; ALL_QUEUES];
                self.answers = [None; ALL_QUEUES];
                self.events = 0;
                self.features = Features::default();
            }
            _ => {}
        }
        // All that was written is on the disk already.
        if v & SHUTDOWN != 0 {
            self.status |= SHUTDOWN_DONE;
        }
    }

    fn start(&mut self) {
        let [commands, answers] = [0, 16].map(|shift| (self.admin_sizes >> shift & 0xFFF) + 1);
        if self.configuration & CHOICES != 0 || commands < 2 || answers < 2 {
            self.status |= FATAL;
            return;
        }
        self.commands[0] = Some(Commands {
            address: self.admin_commands,
            entries: commands,
            head: 0,
            tail: 0,
            answers: 0,
        });
        self.answers[0] = Some(Answers {
            address: self.admin_answers,
            entries: answers,
            head: 0,
            tail: 0,
            phase: true,
            vector: Some(0),
        });
        self.status |= READY;
    }

    /// A doorbell: software has added commands, or has read answers. Others do nothing.
    fn ring(&mut self, number: usize, v: u32) {
        let queue = number / 2;
        if number.is_multiple_of(2) {
            if let Some(Some(commands)) = self.commands.get_mut(queue) {
                if v < commands.entries {
                    commands.tail = v;
                }
            }
        } else if let Some(Some(answers)) = self.answers.get_mut(queue) {
            if v < answers.entries {
                answers.head = v;
            }
        }
    }

    // --------------------------------------------------------------
    // Queues
    // --------------------------------------------------------------

    /// Do all commands that wait, as far as there is room for the answers.
    fn work(&mut self, memory: &mut dyn DeviceMemory) {
        for queue in 0..ALL_QUEUES {
            let mut answered = None;
            while let Some(mut commands) = self.commands[queue] {
                let Some(answers) = self.answers[commands.answers] else {
                    break;
                };
                if commands.head == commands.tail || answers.is_full() {
                    break;
                }
                let mut command = Command([0; COMMAND_SIZE]);
                let at = commands.head as u64 * COMMAND_SIZE as u64;
                memory.read_memory(commands.address.wrapping_add(at), &mut command.0);
                commands.head = (commands.head + 1) % commands.entries;
                self.commands[queue] = Some(commands);

                let outcome = match queue {
                    _ if command.0[1] & 0xC3 != 0 => Err(Failure::InvalidField),
                    0 if command.opcode() == 0x0C && self.events < MOST_EVENTS => {
                        // The answer comes with the event.
                        self.events += 1;
                        continue;
                    }
                    0 => self.manage(&command, memory),
                    _ => self.transfer(&command, memory),
                };
                self.answer(queue, &commands, &command, outcome, memory);
                answered = Some(commands.answers);
            }
            let answers = answered.and_then(|queue| self.answers[queue]);
            if let Some(vector) = answers.and_then(|answers| answers.vector) {
                self.msix.raise(vector.into(), Some(memory));
            }
        }
    }

    fn answer(
        &mut self,
        queue: usize,
        commands: &Commands,
        command: &Command,
        outcome: Outcome,
        memory: &mut dyn DeviceMemory,
    ) {
        /// It would fail again.
        const DO_NOT_RETRY: u32 = 1 << 14;
        let Some(answers) = &mut self.answers[commands.answers] else {
            return;
        };
        let (result, status) = match outcome {
            Ok(result) => (result, 0),
            Err(failure) => (0, failure as u32 | DO_NOT_RETRY),
        };
        let content = [
            result,
            0,
            (queue as u32) << 16 | commands.head,
            status << 17 | (answers.phase as u32) << 16 | command.id() as u32,
        ];
        let mut bytes = [0; ANSWER_SIZE];
        for (part, value) in bytes.as_chunks_mut::<4>().0.iter_mut().zip(content) {
            *part = value.to_le_bytes();
        }
        let at = answers.tail as u64 * ANSWER_SIZE as u64;
        // The phase, which says that the answer is there, comes last: another processor may
        // be looking.
        let at = answers.address.wrapping_add(at);
        let (content, last) = bytes.split_at(12);
        memory.write_memory(at, content);
        memory.write_memory(at.wrapping_add(12), last);
        answers.tail += 1;
        if answers.tail == answers.entries {
            answers.tail = 0;
            answers.phase = !answers.phase;
        }
    }

    // --------------------------------------------------------------
    // Data
    // --------------------------------------------------------------

    /// Where the data of a command is in the memory: addresses and lengths. The first page
    /// is in the command. The second one is too, or the address of a list of the others.
    fn pieces(
        command: &Command,
        length: usize,
        memory: &mut dyn DeviceMemory,
    ) -> Result<Vec<(u64, usize)>, Failure> {
        const ENTRY: usize = 8;
        let offset = |address: u64| address as usize % PAGE;
        let (first, second) = (command.qword(6), command.qword(8));
        if first & 3 != 0 {
            return Err(Failure::InvalidPointer);
        }
        let size = length.min(PAGE - offset(first));
        let mut pieces = vec![(first, size)];
        let mut rest = length - size;
        if rest > PAGE && !second.is_multiple_of(ENTRY as u64) {
            return Err(Failure::InvalidPointer);
        }
        let is_list = rest > PAGE;
        let mut next = second;
        while rest > 0 {
            let mut page = next;
            if is_list {
                let mut entry = [0; ENTRY];
                memory.read_memory(next, &mut entry);
                page = u64::from_le_bytes(entry);
                // The last entry of a page is where the list goes on, unless it is the last
                // of all.
                if offset(next) == PAGE - ENTRY && rest > PAGE {
                    if offset(page) != 0 {
                        return Err(Failure::InvalidPointer);
                    }
                    next = page;
                    continue;
                }
                next = next.wrapping_add(ENTRY as u64);
            }
            if offset(page) != 0 {
                return Err(Failure::InvalidPointer);
            }
            let size = rest.min(PAGE);
            pieces.push((page, size));
            rest -= size;
        }
        Ok(pieces)
    }

    /// Give software the data that a command asks for.
    fn give(command: &Command, data: &[u8], memory: &mut dyn DeviceMemory) -> Outcome {
        let mut data = data;
        for (address, size) in Self::pieces(command, data.len(), memory)? {
            let (part, rest) = data.split_at(size);
            memory.write_memory(address, part);
            data = rest;
        }
        Ok(0)
    }

    /// The commands for the disk
    fn transfer(&mut self, command: &Command, memory: &mut dyn DeviceMemory) -> Outcome {
        const FLUSH: u8 = 0;
        const READ: u8 = 2;
        const ALL: u32 = 0xFFFF_FFFF;
        // 1 is to write.
        let opcode = command.opcode();
        if opcode > READ {
            return Err(Failure::InvalidOpcode);
        }
        match command.namespace() {
            1 => {}
            ALL if opcode == FLUSH => {}
            _ => return Err(Failure::InvalidNamespace),
        }
        if opcode == FLUSH {
            // Nothing waits to be written.
            return Ok(0);
        }
        let (first, count) = (command.qword(10), (command.dword(12) & 0xFFFF) + 1);
        let length = count as usize * SECTOR;
        if length > PAGE << MOST_DATA {
            return Err(Failure::InvalidField);
        }
        let end = first.checked_add(count.into());
        if end.is_none_or(|end| end > self.sectors()) {
            return Err(Failure::OutOfRange);
        }
        let mut data = vec![0; length];
        let at = first * SECTOR as u64;
        if opcode == READ {
            if !self.disk.read_at(at, &mut data) {
                return Err(Failure::ReadError);
            }
            self.counts.reads += 1;
            self.counts.sectors_read += count as u64;
            return Self::give(command, &data, memory);
        }
        let mut rest = &mut data[..];
        for (address, size) in Self::pieces(command, length, memory)? {
            let (part, after) = rest.split_at_mut(size);
            memory.read_memory(address, part);
            rest = after;
        }
        if !self.disk.write_at(at, &data) {
            return Err(Failure::WriteFault);
        }
        self.counts.writes += 1;
        self.counts.sectors_written += count as u64;
        Ok(0)
    }

    // --------------------------------------------------------------
    // The commands for the controller
    // --------------------------------------------------------------

    fn manage(&mut self, command: &Command, memory: &mut dyn DeviceMemory) -> Outcome {
        let value = command.dword(10);
        let queue = value as usize & 0xFFFF;
        match command.opcode() {
            // Delete a queue of commands
            0x00 => {
                let is_there = matches!(self.commands.get(queue), Some(Some(_)));
                if queue == 0 || !is_there {
                    return Err(Failure::InvalidQueue);
                }
                self.commands[queue] = None;
                Ok(0)
            }
            0x01 => self.create_commands(command),
            0x02 => {
                let log = self.log(command)?;
                Self::give(command, &log, memory)
            }
            // Delete a queue of answers
            0x04 => {
                let is_there = matches!(self.answers.get(queue), Some(Some(_)));
                if queue == 0 || !is_there {
                    return Err(Failure::InvalidQueue);
                }
                let mut users = self.commands.iter().flatten();
                if users.any(|commands| commands.answers == queue) {
                    return Err(Failure::QueueInUse);
                }
                self.answers[queue] = None;
                Ok(0)
            }
            0x05 => self.create_answers(command),
            0x06 => {
                let data = self.identify(command)?;
                Self::give(command, &data, memory)
            }
            // Abort: the command was not aborted
            0x08 => Ok(1),
            0x09 => self.set_feature(command),
            0x0A => self.feature(command),
            0x0C => Err(Failure::TooManyEvents),
            _ => Err(Failure::InvalidOpcode),
        }
    }

    /// Number, entries and address of a queue that software makes
    fn new_queue<T>(command: &Command, queues: &[Option<T>]) -> Result<(usize, u32, u64), Failure> {
        const IN_ONE_PIECE: u32 = 1;
        let value = command.dword(10);
        let (queue, entries) = (value as usize & 0xFFFF, (value >> 16) + 1);
        if !matches!(queues.get(queue), Some(None)) {
            return Err(Failure::InvalidQueue);
        }
        if !(2..=MOST_ENTRIES).contains(&entries) {
            return Err(Failure::InvalidQueueSize);
        }
        if command.dword(11) & IN_ONE_PIECE == 0 {
            return Err(Failure::InvalidField);
        }
        let address = command.qword(6);
        if !address.is_multiple_of(PAGE as u64) {
            return Err(Failure::InvalidPointer);
        }
        Ok((queue, entries, address))
    }

    fn create_commands(&mut self, command: &Command) -> Outcome {
        let (queue, entries, address) = Self::new_queue(command, &self.commands)?;
        let answers = (command.dword(11) >> 16) as usize;
        match self.answers.get(answers) {
            Some(Some(_)) if answers != 0 => {}
            Some(None) => return Err(Failure::AnswerQueueInvalid),
            _ => return Err(Failure::InvalidQueue),
        }
        self.commands[queue] = Some(Commands {
            address,
            entries,
            head: 0,
            tail: 0,
            answers,
        });
        Ok(0)
    }

    fn create_answers(&mut self, command: &Command) -> Outcome {
        let (queue, entries, address) = Self::new_queue(command, &self.answers)?;
        let value = command.dword(11);
        let vector = (value >> 16) as u16;
        let vectors = if self.msix.is_on() { ALL_QUEUES } else { 1 };
        if vector as usize >= vectors {
            return Err(Failure::InvalidVector);
        }
        self.answers[queue] = Some(Answers {
            address,
            entries,
            head: 0,
            tail: 0,
            phase: true,
            vector: (value & 2 != 0).then_some(vector),
        });
        Ok(0)
    }

    /// The part of a log that a command asks for
    fn log(&self, command: &Command) -> Result<Vec<u8>, Failure> {
        let mut log = vec![0; SECTOR];
        let mut put = |at: usize, data: &[u8]| log[at..][..data.len()].copy_from_slice(data);
        match command.dword(10) as u8 {
            // Errors: none
            1 => log.truncate(64),
            2 => {
                let high = TEMPERATURE >= self.features.temperatures[0];
                let low = TEMPERATURE <= self.features.temperatures[1];
                put(0, &[((high || low) as u8) << 1]);
                put(1, &TEMPERATURE.to_le_bytes());
                // All of the spare blocks are left, and 10 % would be few.
                put(3, &[100, 10]);
                let counts = &self.counts;
                // Thousands of sectors, and commands
                let values = [
                    counts.sectors_read.div_ceil(1000),
                    counts.sectors_written.div_ceil(1000),
                    counts.reads,
                    counts.writes,
                ];
                for (i, value) in values.into_iter().enumerate() {
                    put(32 + 16 * i, &value.to_le_bytes());
                }
            }
            // The firmware: the first of one is in use.
            3 => {
                put(0, &[1]);
                put(8, &FIRMWARE);
            }
            _ => return Err(Failure::InvalidLog),
        }
        let count = (command.dword(11) as u64 & 0xFFFF) << 16 | (command.dword(10) >> 16) as u64;
        let (length, offset) = ((count + 1) * 4, command.qword(12));
        if length > (PAGE as u64) << MOST_DATA || offset > log.len() as u64 || offset & 3 != 0 {
            return Err(Failure::InvalidField);
        }
        log.drain(..offset as usize);
        log.resize(length as usize, 0);
        Ok(log)
    }

    // --------------------------------------------------------------
    // What the controller and the disk are
    // --------------------------------------------------------------

    /// A number that no other disk has, made of the serial number
    fn unique(&self, what: &str) -> [u8; 16] {
        let hash = |part: u8| content_hash(format!("{what}{part}{}", self.serial).as_bytes());
        let mut id = [0; 16];
        id[..8].copy_from_slice(&hash(0).to_le_bytes());
        id[8..].copy_from_slice(&hash(1).to_le_bytes());
        // A UUID of the kind where the maker chooses the bits
        id[6] = id[6] & 0x0F | 0x80;
        id[8] = id[8] & 0x3F | 0x80;
        id
    }

    fn identify(&self, command: &Command) -> Result<Vec<u8>, Failure> {
        let mut data = vec![0; PAGE];
        let mut put = |at: usize, part: &[u8]| data[at..][..part.len()].copy_from_slice(part);
        let namespace = command.namespace();
        match command.dword(10) as u8 {
            // The disk
            0 => {
                if namespace != 1 {
                    return Err(Failure::InvalidNamespace);
                }
                // Size, capacity and use
                for at in [0, 8, 16] {
                    put(at, &self.sectors().to_le_bytes());
                }
                // One format: sectors of 512 bytes
                put(128, &[0, 0, SECTOR.trailing_zeros() as u8, 0]);
            }
            // The controller
            1 => self.describe(put),
            // The disks after the number: the first one or none
            2 if namespace >= 0xFFFF_FFFE => return Err(Failure::InvalidNamespace),
            2 => put(0, &[(namespace == 0) as u8]),
            3 => {
                if namespace != 1 {
                    return Err(Failure::InvalidNamespace);
                }
                put(0, &[3, 16]);
                put(4, &self.unique("disk"));
            }
            _ => return Err(Failure::InvalidField),
        }
        Ok(data)
    }

    fn describe(&self, mut put: impl FnMut(usize, &[u8])) {
        let text = |text: &str, length: usize| {
            let mut text: Vec<u8> = text.bytes().take(length).collect();
            text.resize(length, b' ');
            text
        };
        for at in [0, 2] {
            put(at, &self.vendor.to_le_bytes());
        }
        put(4, &text(&self.serial, 20));
        put(24, &text("Hemulator NVMe Disk", 40));
        put(64, &FIRMWARE);
        put(77, &[MOST_DATA]);
        put(80, &self.read_register(8).to_le_bytes());
        // A controller for disks
        put(111, &[1]);
        // Up to four commands to abort, and for events; one firmware, which stays as it is;
        // logs from any offset
        put(258, &[3, MOST_EVENTS as u8 - 1, 0b11, 0b100]);
        put(266, &WARM.to_le_bytes());
        put(268, &TOO_WARM.to_le_bytes());
        // Sizes of commands and answers as powers of two: the least and the most
        put(512, &[0x66, 0x44]);
        // One disk
        put(516, &[1]);
        let id = self.unique("controller");
        let hex = |part: &[u8]| -> String { part.iter().map(|v| format!("{v:02x}")).collect() };
        let parts = [&id[..4], &id[4..6], &id[6..8], &id[8..10], &id[10..]].map(hex);
        let name = format!("nqn.2014-08.org.nvmexpress:uuid:{}", parts.join("-"));
        put(768, name.as_bytes());
        // One level of power, with up to 5 W
        put(2048, &500u16.to_le_bytes());
    }

    // --------------------------------------------------------------
    // Features
    // --------------------------------------------------------------

    fn set_feature(&mut self, command: &Command) -> Outcome {
        const SAVE: u32 = 1 << 31;
        let (which, value) = (command.dword(10), command.dword(11));
        if which & SAVE != 0 {
            return Err(Failure::NotSaveable);
        }
        let features = &mut self.features;
        match which as u8 {
            1 => features.arbitration = value,
            // There is one level of power.
            2 if value & 0x1F == 0 => {}
            4 => *Self::temperature(features, value)? = value as u16,
            5 => features.error_recovery = value,
            7 if [value & 0xFFFF, value >> 16].contains(&0xFFFF) => {
                return Err(Failure::InvalidField);
            }
            // The answer is how many there are, whatever software asks for.
            7 => return self.feature(command),
            8 => features.coalescing = value,
            9 if (value & 0xFFFF) < ALL_QUEUES as u32 => {}
            10 => features.atomicity = value,
            11 => features.events = value,
            _ => return Err(Failure::InvalidField),
        }
        Ok(0)
    }

    fn feature(&mut self, command: &Command) -> Outcome {
        let value = command.dword(11);
        // Only the values of now, and not those after a reset
        if command.dword(10) >> 8 & 7 != 0 {
            return Err(Failure::InvalidField);
        }
        let features = &mut self.features;
        Ok(match command.dword(10) as u8 {
            1 => features.arbitration,
            2 => 0,
            4 => (*Self::temperature(features, value)?).into(),
            5 => features.error_recovery,
            7 => (QUEUES as u32 - 1) << 16 | (QUEUES as u32 - 1),
            8 => features.coalescing,
            // No interrupt is held back to come with others.
            9 if (value & 0xFFFF) < ALL_QUEUES as u32 => value & 0xFFFF | 1 << 16,
            10 => features.atomicity,
            11 => features.events,
            _ => return Err(Failure::InvalidField),
        })
    }

    /// The limit that a command is about. There is one thermometer, for the whole.
    fn temperature(features: &mut Features, value: u32) -> Result<&mut u16, Failure> {
        match (value >> 16 & 0xF, value >> 20 & 3) {
            (0 | 0xF, which @ (0 | 1)) => Ok(&mut features.temperatures[which as usize]),
            _ => Err(Failure::InvalidField),
        }
    }
}

const FIRMWARE: [u8; 8] = *b"1.0     ";

impl PciDevice for Nvme {
    fn configured(&mut self, function: &Function) {
        self.msix.configured(function);
    }

    fn read_region(&self, _region: usize, offset: u32, data: &mut [u8]) {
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

    fn write_region(&mut self, _region: usize, offset: u32, data: &[u8], memory: Master) {
        if let Some(offset) = offset.checked_sub(MESSAGES) {
            return self.msix.write(offset as usize, data, memory);
        }
        // Software writes 32 or 64 bits at once.
        let (parts, rest) = data.as_chunks::<4>();
        if offset.is_multiple_of(4) && rest.is_empty() {
            for (offset, part) in (offset..).step_by(4).zip(parts) {
                self.write_register(offset, u32::from_le_bytes(*part));
            }
        }
        if let (Some(memory), true) = (memory, self.is_ready()) {
            self.work(memory);
        }
    }

    fn advance(&mut self, _ns: u64, memory: Master) {
        if let Some(memory) = memory {
            if self.is_ready() {
                self.work(memory);
            }
            self.msix.deliver(Some(memory));
        }
    }

    fn interrupts(&self) -> u8 {
        let waits = |answers: &Answers| {
            let is_masked = |vector: u16| self.mask >> vector & 1 != 0;
            answers.head != answers.tail && answers.vector.is_some_and(|v| !is_masked(v))
        };
        (!self.msix.is_on() && self.answers.iter().flatten().any(waits)) as u8
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pci::COMMAND_MASTER;

    const DISK_SIZE: usize = 2 << 20;
    /// Queues and data in the memory of the machine
    const ADMIN: [u64; 2] = [0x1000, 0x2000];
    const DATA_QUEUES: [u64; 2] = [0x3000, 0x4000];
    const LIST: u64 = 0x5000;
    const DATA: u64 = 0x10_0000;
    /// Entries in a queue, fewer than the commands of the tests so that they start over
    const ENTRIES: u32 = 4;

    struct Memory {
        content: Vec<u8>,
        messages: Vec<(u64, u32)>,
    }

    impl DeviceMemory for Memory {
        fn read_memory(&mut self, address: u64, data: &mut [u8]) {
            let at = address as usize;
            data.copy_from_slice(&self.content[at..at + data.len()]);
        }

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            if address >= 0xFEE0_0000 {
                let data = u32::from_le_bytes(data.try_into().unwrap());
                return self.messages.push((address, data));
            }
            let at = address as usize;
            self.content[at..at + data.len()].copy_from_slice(data);
        }
    }

    /// An answer: the number for software, and the status without the phase
    type Answer = (u32, u32);

    struct Machine {
        disk: Nvme,
        memory: Memory,
        /// For each queue: where the commands end, where the answers begin, and the phase
        places: [(u32, u32, u32); 2],
    }

    impl Machine {
        fn new() -> Self {
            let content: Vec<u8> = (0..DISK_SIZE).map(|i| (i / 512 + i) as u8).collect();
            let mut machine = Self {
                disk: Nvme::new(0x1234, "TEST1", Box::new(content)),
                memory: Memory {
                    content: vec![0; 4 << 20],
                    messages: Vec::new(),
                },
                places: [(0, 0, 1); 2],
            };
            machine.write(register::ADMIN_SIZES, (ENTRIES - 1) << 16 | (ENTRIES - 1));
            // One address in two parts, and one at once
            machine.write(register::ADMIN_COMMANDS, ADMIN[0] as u32);
            machine.write(register::ADMIN_COMMANDS + 4, 0);
            let address = ADMIN[1].to_le_bytes();
            let memory = Some(&mut machine.memory as &mut dyn DeviceMemory);
            let device = &mut machine.disk;
            device.write_region(0, register::ADMIN_ANSWERS, &address, memory);
            machine.write(register::CONFIGURATION, 0x0046_0001);
            assert_eq!(machine.read(register::STATUS), READY);
            machine
        }

        /// With a pair of queues for the data
        fn with_queues() -> Self {
            let mut machine = Self::new();
            let size = (ENTRIES - 1) << 16 | 1;
            let [commands, answers] = DATA_QUEUES;
            assert_eq!(machine.manage(5, 0, answers, &[size, 3]), (0, 0));
            assert_eq!(machine.manage(1, 0, commands, &[size, 1 << 16 | 1]), (0, 0));
            machine
        }

        fn read(&self, offset: u32) -> u32 {
            let mut data = [0; 4];
            self.disk.read_region(0, offset, &mut data);
            u32::from_le_bytes(data)
        }

        fn write(&mut self, offset: u32, v: u32) {
            let memory = Some(&mut self.memory as &mut dyn DeviceMemory);
            self.disk.write_region(0, offset, &v.to_le_bytes(), memory);
        }

        /// Put a command in a queue, and tell the controller.
        fn send(&mut self, queue: usize, opcode: u32, disk: u32, data: [u64; 2], more: &[u32]) {
            let tail = self.places[queue].0;
            let mut command = vec![opcode | (0x100 + tail) << 16, disk, 0, 0, 0, 0];
            for address in data {
                command.extend([address as u32, (address >> 32) as u32]);
            }
            command.extend(more);
            command.resize(16, 0);
            let bytes: Vec<u8> = command.iter().flat_map(|v| v.to_le_bytes()).collect();
            let start = [ADMIN, DATA_QUEUES][queue][0];
            self.memory
                .write_memory(start + tail as u64 * COMMAND_SIZE as u64, &bytes);
            let tail = (tail + 1) % ENTRIES;
            self.places[queue].0 = tail;
            self.write(DOORBELLS + queue as u32 * 8, tail);
        }

        /// The next answer, if there is a new one. The controller is told that it was read.
        fn answer(&mut self, queue: usize) -> Option<Answer> {
            let (_, head, phase) = self.places[queue];
            let at = [ADMIN, DATA_QUEUES][queue][1] + head as u64 * ANSWER_SIZE as u64;
            let mut data = [0; ANSWER_SIZE];
            self.memory.read_memory(at, &mut data);
            let dword = |i: usize| u32::from_le_bytes(data[i * 4..][..4].try_into().unwrap());
            if dword(3) >> 16 & 1 != phase {
                return None;
            }
            assert_eq!(dword(2) >> 16, queue as u32);
            let head = (head + 1) % ENTRIES;
            self.places[queue].1 = head;
            self.places[queue].2 = phase ^ (head == 0) as u32;
            self.write(DOORBELLS + 4 + queue as u32 * 8, head);
            Some((dword(0), dword(3) >> 17 & 0x7FF))
        }

        fn manage(&mut self, opcode: u32, disk: u32, data: u64, more: &[u32]) -> Answer {
            self.send(0, opcode, disk, [data, 0], more);
            self.answer(0).expect("an answer")
        }

        /// Read or write sectors. The data is in one piece.
        fn transfer(&mut self, opcode: u32, first: u32, count: u32, address: u64) -> Answer {
            let length = count as usize * SECTOR;
            let size = length.min(PAGE - address as usize % PAGE);
            let second = address + size as u64;
            let pages = (length - size).div_ceil(PAGE);
            let mut pointer = second;
            if pages > 1 {
                pointer = LIST;
                for i in 0..pages as u64 {
                    let page = second + i * PAGE as u64;
                    self.memory.write_memory(LIST + i * 8, &page.to_le_bytes());
                }
            }
            self.send(1, opcode, 1, [address, pointer], &[first, 0, count - 1]);
            self.answer(1).expect("an answer")
        }

        fn data(&self, address: u64, length: usize) -> &[u8] {
            &self.memory.content[address as usize..][..length]
        }

        fn on_disk(&self, first: u32, count: u32) -> Vec<u8> {
            let mut data = vec![0; count as usize * SECTOR];
            let at = first as u64 * SECTOR as u64;
            assert!(self.disk.disk().read_at(at, &mut data));
            data
        }
    }

    #[test]
    fn says_what_it_is() {
        let mut machine = Machine::new();
        assert_eq!(machine.manage(6, 0, DATA, &[1]), (0, 0));
        let data = machine.data(DATA, PAGE);
        assert_eq!(&data[4..24], b"TEST1               ");
        assert_eq!(&data[24..44], b"Hemulator NVMe Disk ");
        assert!(data[768..].starts_with(b"nqn.2014-08.org.nvmexpress:uuid:"));
        // The disk
        assert_eq!(machine.manage(6, 1, DATA, &[0]), (0, 0));
        let size = (DISK_SIZE / SECTOR) as u64;
        assert_eq!(machine.data(DATA, 8), size.to_le_bytes());
        assert_eq!(machine.data(DATA + 130, 1), [9]);
        // Which disks there are after number 0, and after number 1
        for (after, first) in [(0, 1), (1, 0)] {
            assert_eq!(machine.manage(6, after, DATA, &[2]), (0, 0));
            assert_eq!(machine.data(DATA, 8), [first, 0, 0, 0, 0, 0, 0, 0]);
        }
        assert_eq!(machine.manage(6, 1, DATA, &[3]), (0, 0));
        assert_eq!(machine.data(DATA, 4), [3, 16, 0, 0]);
        // There is no second disk, and no other list.
        assert_eq!(machine.manage(6, 2, DATA, &[0]), (0, 0x0B));
        assert_eq!(machine.manage(6, 0, DATA, &[0x55]), (0, 0x02));
    }

    #[test]
    fn moves_data_of_any_size() {
        let mut machine = Machine::with_queues();
        // Within a page, over two, and with a list, which starts in the middle of a page
        for (first, count, address) in [(3, 1, DATA), (7, 8, DATA + 0x800), (100, 1000, DATA)] {
            assert_eq!(machine.transfer(2, first, count, address), (0, 0));
            let length = count as usize * SECTOR;
            let on_disk = machine.on_disk(first, count);
            assert!(machine.data(address, length) == on_disk);
            // And back to another place
            assert_eq!(machine.transfer(1, first + 2000, count, address), (0, 0));
            assert!(machine.on_disk(first + 2000, count) == on_disk);
        }
        assert_eq!(machine.manage(2, 0, DATA, &[127 << 16 | 2]), (0, 0));
        // The log: 1009 sectors, and three commands each way
        for (offset, value) in [(32, 2), (48, 2), (64, 3), (80, 3)] {
            assert_eq!(machine.data(DATA + offset, 2), [value, 0]);
        }
    }

    #[test]
    fn a_list_goes_on_in_another_page() {
        let mut machine = Machine::with_queues();
        // Two entries fit in the first page: the first page of data and the rest of the list.
        let start = LIST + PAGE as u64 - 16;
        let page = |i: u64| DATA + i * 0x2000;
        let entries = [
            (start, page(1)),
            (start + 8, 0x7000),
            (0x7000, page(2)),
            (0x7008, page(3)),
        ];
        for (at, value) in entries {
            machine.memory.write_memory(at, &value.to_le_bytes());
        }
        machine.send(1, 2, 1, [page(0), start], &[0, 0, 31]);
        assert_eq!(machine.answer(1), Some((0, 0)));
        let on_disk = machine.on_disk(0, 32);
        for (i, part) in on_disk.chunks(PAGE).enumerate() {
            assert!(machine.data(page(i as u64), PAGE) == part, "page {i}");
        }
        // The last entry of a page is data if no more follow. Data begins with the page.
        for (at, outcome) in [(page(4) + 8, 0x13), (page(4), 0)] {
            machine.memory.write_memory(start + 8, &at.to_le_bytes());
            machine.send(1, 2, 1, [page(0), start], &[8, 0, 23]);
            assert_eq!(machine.answer(1), Some((0, outcome)));
        }
        assert!(machine.data(page(4), PAGE) == &machine.on_disk(24, 8)[..]);
    }

    #[test]
    fn refuses_what_is_not_there() {
        let mut machine = Machine::with_queues();
        let sectors = (DISK_SIZE / SECTOR) as u32;
        let out_of_range = (0, Failure::OutOfRange as u32);
        assert_eq!(machine.transfer(2, sectors - 1, 1, DATA), (0, 0));
        assert_eq!(machine.transfer(2, sectors - 1, 2, DATA), out_of_range);
        assert_eq!(machine.transfer(1, sectors, 1, DATA), out_of_range);
        machine.send(1, 2, 1, [DATA, 0], &[u32::MAX, u32::MAX, 0]);
        assert_eq!(machine.answer(1), Some(out_of_range));
        // Another disk, an unknown command, and an address in the middle of a dword
        machine.send(1, 2, 2, [DATA, 0], &[0, 0, 0]);
        assert_eq!(machine.answer(1), Some((0, 0x0B)));
        machine.send(1, 9, 1, [DATA, 0], &[]);
        assert_eq!(machine.answer(1), Some((0, 0x01)));
        machine.send(1, 2, 1, [DATA + 2, 0], &[]);
        assert_eq!(machine.answer(1), Some((0, 0x13)));
        // Flush is for the disk or for all.
        for disk in [1, u32::MAX] {
            machine.send(1, 0, disk, [0, 0], &[]);
            assert_eq!(machine.answer(1), Some((0, 0)));
        }
    }

    #[test]
    fn checks_the_queues_that_software_makes() {
        let mut machine = Machine::with_queues();
        let mut create =
            |opcode, address, size: u32, more| machine.manage(opcode, 0, address, &[size, more]).1;
        // Number 1 is there, 0 is that of the controller, and 17 is too high.
        for queue in [0, 1, 17] {
            assert_eq!(create(5, 0x8000, 3 << 16 | queue, 1), 0x101);
        }
        assert_eq!(create(5, 0x8000, 2, 1), 0x102);
        assert_eq!(create(5, 0x8000, 1024 << 16 | 2, 1), 0x102);
        assert_eq!(create(5, 0x8000, 3 << 16 | 2, 0), 0x02);
        assert_eq!(create(5, 0x8004, 3 << 16 | 2, 1), 0x13);
        // Without messages there is one interrupt.
        assert_eq!(create(5, 0x8000, 3 << 16 | 2, 1 << 16 | 3), 0x108);
        // Answers would go to a queue that is not there.
        assert_eq!(create(1, 0x8000, 3 << 16 | 2, 2 << 16 | 1), 0x100);
        // The queue for answers goes last.
        assert_eq!(create(4, 0, 1, 0), 0x10C);
        assert_eq!(create(0, 0, 1, 0), 0);
        assert_eq!(create(4, 0, 1, 0), 0);
        assert_eq!(create(4, 0, 1, 0), 0x101);
    }

    #[test]
    fn answers_wait_for_room() {
        let mut machine = Machine::with_queues();
        // Three answers fit in a queue of four. Software reads none of them yet.
        for first in 0..3 {
            machine.send(1, 2, 1, [DATA + first * 0x1000, 0], &[first as u32, 0, 0]);
        }
        machine.send(1, 2, 1, [DATA + 0x3000, 0], &[3, 0, 0]);
        assert!(machine.data(DATA + 0x3000, SECTOR) == &[0; SECTOR][..]);
        assert_eq!(machine.answer(1), Some((0, 0)));
        assert!(machine.data(DATA + 0x3000, SECTOR) == &machine.on_disk(3, 1)[..]);
        for _ in 0..3 {
            assert_eq!(machine.answer(1), Some((0, 0)));
        }
        assert_eq!(machine.answer(1), None);
    }

    #[test]
    fn interrupts_with_its_pin_or_with_messages() {
        let mut machine = Machine::with_queues();
        assert_eq!(machine.disk.interrupts(), 0);
        machine.send(1, 2, 1, [DATA, 0], &[]);
        assert_eq!(machine.disk.interrupts(), 1);
        machine.write(register::MASK_SET, 1);
        assert_eq!(machine.disk.interrupts(), 0);
        machine.write(register::MASK_CLEAR, 1);
        assert_eq!(machine.disk.interrupts(), 1);
        machine.answer(1);
        assert_eq!(machine.disk.interrupts(), 0);

        // Messages, with the table in the memory of the controller
        let mut function = machine.disk.function(0x5678);
        function.write(MSI_X + 3, 0x80);
        machine.disk.configured(&function);
        for (at, v) in [(0, 0xFEE0_1000), (4, 0), (8, 0x51), (12, 0)] {
            machine.write(MESSAGES + 5 * 16 + at, v);
        }
        assert_eq!(machine.read(MESSAGES + 5 * 16 + 8), 0x51);
        let size = (ENTRIES - 1) << 16 | 2;
        assert_eq!(machine.manage(5, 0, 0x8000, &[size, 5 << 16 | 3]), (0, 0));
        assert_eq!(machine.manage(0, 0, 0, &[1]), (0, 0));
        let [commands, _] = DATA_QUEUES;
        let create = [(ENTRIES - 1) << 16 | 1, 2 << 16 | 1];
        assert_eq!(machine.manage(1, 0, commands, &create), (0, 0));
        machine.places[1] = (0, 0, 1);
        machine.send(1, 0, 1, [0, 0], &[]);
        assert_eq!(machine.memory.messages, [(0xFEE0_1000, 0x51)]);
        assert_eq!(machine.disk.interrupts(), 0);
    }

    #[test]
    fn waits_until_it_may_use_the_memory() {
        let mut machine = Machine::with_queues();
        let command = [2u32, 1, 0, 0, 0, 0, DATA as u32, 0, 0, 0, 0, 0, 0, 0, 0, 0];
        let bytes: Vec<u8> = command.iter().flat_map(|v| v.to_le_bytes()).collect();
        machine.memory.write_memory(DATA_QUEUES[0], &bytes);
        machine
            .disk
            .write_region(0, DOORBELLS + 8, &[1, 0, 0, 0], None);
        assert_eq!(machine.answer(1), None);
        machine.disk.advance(1000, Some(&mut machine.memory));
        assert_eq!(machine.answer(1), Some((0, 0)));
    }

    #[test]
    fn starts_over() {
        let mut machine = Machine::with_queues();
        // Four commands wait for events, and no more may.
        for _ in 0..4 {
            machine.send(0, 0x0C, 0, [0, 0], &[]);
            assert_eq!(machine.answer(0), None);
        }
        assert_eq!(machine.manage(0x0C, 0, 0, &[]), (0, 0x105));
        // Shut down, and off
        machine.write(register::CONFIGURATION, 0x0046_4001);
        assert_eq!(machine.read(register::STATUS), READY | SHUTDOWN_DONE);
        machine.write(register::CONFIGURATION, 0);
        assert_eq!(machine.read(register::STATUS), 0);
        machine.write(DOORBELLS + 8, 1);
        // A page size that it does not have
        machine.write(register::CONFIGURATION, 0x0046_0081);
        assert_eq!(machine.read(register::STATUS), FATAL);
        machine.write(register::CONFIGURATION, 0);
        machine.write(register::CONFIGURATION, 0x0046_0001);
        assert_eq!(machine.read(register::STATUS), READY);
        machine.places[0] = (0, 0, 1);
        machine.memory.content[ADMIN[1] as usize..][..PAGE].fill(0);
        assert_eq!(machine.manage(6, 1, DATA, &[0]), (0, 0));
    }

    #[test]
    fn keeps_what_software_sets() {
        let mut machine = Machine::new();
        // Queues: 16 pairs, whatever software wants
        assert_eq!(machine.manage(9, 0, 0, &[7, 3 << 16 | 3]), (0x000F_000F, 0));
        assert_eq!(machine.manage(10, 0, 0, &[7]), (0x000F_000F, 0));
        // The temperatures that are too high and too low
        assert_eq!(machine.manage(9, 0, 0, &[4, 290]), (0, 0));
        assert_eq!(machine.manage(10, 0, 0, &[4, 0]), (290, 0));
        assert_eq!(machine.manage(10, 0, 0, &[4, 1 << 20]), (0, 0));
        assert_eq!(machine.manage(2, 0, DATA, &[127 << 16 | 2]), (0, 0));
        assert_eq!(machine.data(DATA, 3), [2, 44, 1]);
        // One that is not there, and one that cannot be saved
        assert_eq!(machine.manage(9, 0, 0, &[6, 1]), (0, 0x02));
        assert_eq!(machine.manage(9, 0, 0, &[1 << 31 | 1]), (0, 0x10D));
    }

    #[test]
    fn has_the_configuration_space_of_a_disk_controller() {
        let machine = Machine::new();
        let mut function = machine.disk.function(0x5678);
        assert_eq!(function.read_dword(0), 0x5678_1234);
        assert_eq!(function.read_dword(8), 0x0108_0200);
        function.write(4, 0xFF);
        assert!(function.is_bus_master());
        assert_eq!(function.read(4), 2 | COMMAND_MASTER);
        // The capabilities: PCI Express, then the messages
        let first = function.read(0x34);
        assert_eq!(function.read(first), 0x10);
        assert_eq!(function.read(function.read(first + 1)), 0x11);
    }
}

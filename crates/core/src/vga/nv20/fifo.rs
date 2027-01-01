//! PFIFO: takes the commands of the channels from memory and gives them to the
//! drawing engine
//!
//! A channel has a push buffer, with commands between the addresses GET and PUT. The
//! pusher reads them and puts methods into a cache, and the puller takes them from
//! there. One channel at a time is in the cache; the others wait with their contexts in
//! the instance memory (RAMFC).

use super::graph::{Graph, Outcome};
use super::memory::{instance_read, instance_write, Memory};
use serde::{Deserialize, Serialize};

/// Where the registers of the channels begin that programs use
pub(super) const USER: u32 = 0x80_0000;
const CHANNELS: u32 = 32;
/// The last one stands for no channel.
const NO_CHANNEL: u32 = CHANNELS - 1;

// Registers, as offsets from 2000h
const INTERRUPT: usize = 0x100;
const INTERRUPT_ENABLE: usize = 0x140;
const RAMHT: usize = 0x210;
const RAMFC: usize = 0x214;
const CACHES: usize = 0x500;
const MODE: usize = 0x504;
const PUSH0: usize = 0x1200;
const PUSH1: usize = 0x1204;
const PUT: usize = 0x1210;
const STATUS: usize = 0x1214;
const DMA_PUSH: usize = 0x1220;
const DMA_FETCH: usize = 0x1224;
const DMA_STATE: usize = 0x1228;
const DMA_INSTANCE: usize = 0x122C;
const DMA_CTL: usize = 0x1230;
const DMA_LIMIT: usize = 0x1234;
const DMA_PUT: usize = 0x1240;
const DMA_GET: usize = 0x1244;
const REFERENCE: usize = 0x1248;
const SUBROUTINE: usize = 0x124C;
const PULL0: usize = 0x1250;
const PULL1: usize = 0x1254;
const ACQUIRE_TIMEOUT: usize = 0x1260;
const ACQUIRE_TIMESTAMP: usize = 0x1264;
const ACQUIRE_VALUE: usize = 0x1268;
const SEMAPHORE: usize = 0x126C;
const GET: usize = 0x1270;
const ENGINE: usize = 0x1280;
const DATA_COUNT: usize = 0x12A0;
const CACHE: usize = 0x1800;

/// Methods that fit in the cache
const ENTRIES: u32 = 128;

// Interrupts
const CACHE_ERROR: u32 = 1 << 0;
const PUSHER_ERROR: u32 = 1 << 12;
const SEMAPHORE_ERROR: u32 = 1 << 20;

// PULL0
const ENABLED: u32 = 1;
const HASH_FAILED: u32 = 1 << 4;
const SOFTWARE: u32 = 1 << 8;

/// DMA_PUSH: stopped by an error
const SUSPENDED: u32 = 1 << 12;
/// DMA_PUSH: nothing is left of what has been read from the push buffer
const FETCHED_ALL: u32 = 1 << 8;

// Errors of the pusher, in bits 29 to 31 of its state
const CALL_ACTIVE: u32 = 1;
const INVALID_METHOD: u32 = 2;
const RETURN_INACTIVE: u32 = 3;
const INVALID_COMMAND: u32 = 4;
const PROTECTION: u32 = 6;

// In the SEMAPHORE register, whose layout is not described: the instance of the DMA
// object in the upper half, the offset in the lower one, and bit 0 while a channel
// waits
const ACQUIRING: u32 = 1;

/// Registers with the state of the channel in the cache, and where each is in the
/// context of 64 bytes
const CONTEXT: [(u32, usize); 12] = [
    (0x00, DMA_PUT),
    (0x04, DMA_GET),
    (0x08, REFERENCE),
    (0x10, DMA_STATE),
    (0x14, DMA_FETCH),
    (0x18, ENGINE),
    (0x1C, PULL1),
    (0x20, ACQUIRE_VALUE),
    (0x24, ACQUIRE_TIMESTAMP),
    (0x28, ACQUIRE_TIMEOUT),
    (0x2C, SEMAPHORE),
    (0x30, SUBROUTINE),
];

/// How much is done before the processor goes on. More comes later.
const STEPS: usize = 4 << 20;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Fifo {
    /// All registers from 2000h to 3FFFh
    #[serde(with = "crate::serde_state::blob")]
    registers: Vec<u32>,
    /// The drawing engine cannot take the next method yet.
    waiting: bool,
    /// Object of the push buffer, read again when the channel changes
    #[serde(skip)]
    push_buffer: Option<super::memory::DmaObject>,
}

impl Default for Fifo {
    fn default() -> Self {
        let mut fifo = Self {
            registers: vec![0; 0x800],
            waiting: false,
            push_buffer: None,
        };
        *fifo.at(PUSH1) = NO_CHANNEL;
        fifo
    }
}

/// What came of a method
enum Pulled {
    Done,
    /// It stays in the cache, and the puller stops
    Stuck,
}

impl Fifo {
    fn at(&mut self, register: usize) -> &mut u32 {
        &mut self.registers[register >> 2]
    }

    fn get(&self, register: usize) -> u32 {
        self.registers[register >> 2]
    }

    fn channel(&self) -> u32 {
        self.get(PUSH1) & (CHANNELS - 1)
    }

    pub(super) fn interrupt(&self) -> bool {
        self.get(INTERRUPT) & self.get(INTERRUPT_ENABLE) != 0
    }

    pub(super) fn is_waiting(&self) -> bool {
        self.waiting
    }

    fn entries(&self) -> u32 {
        (self.get(PUT).wrapping_sub(self.get(GET)) >> 2) % ENTRIES
    }

    pub(super) fn read(&self, register: u32) -> u32 {
        let register = (register & 0x1FFC) as usize;
        match register {
            // Bit 4: empty, bit 8: full
            STATUS => match self.entries() {
                0 => 1 << 4,
                entries if entries == ENTRIES - 1 => 1 << 8,
                _ => 0,
            },
            // Commands go from memory to the cache at once, so the buffer in between is
            // always empty. The XP driver waits for that before it draws by itself.
            DMA_PUSH => self.get(DMA_PUSH) | FETCHED_ALL,
            _ => self.get(register),
        }
    }

    // CACHE1_DMA_CTL fields: envytools rnndb/fifo/nv4_pfifo.xml.
    // The XP driver waits for VALID even when loading instance zero on
    // the idle channel, before it enables the pusher or submits commands.
    fn load_instance(&mut self, instance: u32, card: &[u8]) {
        let instance = instance & 0xFFFF;
        let address = instance << 4;
        let flags = instance_read(card, address);
        let adjust = (flags >> 20) & 0xFFC;
        let target_and_paging = flags & 0x3_3000;
        *self.at(DMA_INSTANCE) = instance;
        *self.at(DMA_CTL) = (1 << 31) | target_and_paging | adjust;
        *self.at(DMA_LIMIT) = instance_read(card, address + 4);
        self.push_buffer = None;
    }

    pub(super) fn write(&mut self, register: u32, v: u32, card: &[u8]) {
        let register = (register & 0x1FFC) as usize;
        self.push_buffer = None;
        match register {
            INTERRUPT => *self.at(INTERRUPT) &= !v,
            DMA_INSTANCE => self.load_instance(v, card),
            // Clearing VALID requests a fresh copy. The XP driver does
            // this with DMA_PUSH off and polls for completion immediately.
            DMA_CTL if v & (1 << 31) == 0 => self.load_instance(self.get(DMA_INSTANCE), card),
            PUT | GET => *self.at(register) = v & (ENTRIES * 4 - 1) & !3,
            _ => *self.at(register) = v,
        }
    }

    /// Address of the context of a channel in the instance memory
    fn context(&self, channel: u32) -> u32 {
        ((self.get(RAMFC) & 0xFFFF) << 8) + channel * 64
    }

    /// Registers that a program has of its channel. PUT and GET of the others are in
    /// their contexts.
    pub(super) fn read_user(&self, address: u32, card: &[u8]) -> u32 {
        let channel = (address - USER) >> 16;
        if channel >= CHANNELS {
            return 0;
        }
        let of_channel = |register: usize, offset: u32| {
            if channel == self.channel() {
                self.get(register)
            } else {
                instance_read(card, self.context(channel) + offset)
            }
        };
        match address & 0x1FFC {
            // Free bytes for methods that the program writes itself
            0x10 => (ENTRIES - 1 - self.entries()) * 4,
            0x40 => of_channel(DMA_PUT, 0),
            0x44 => of_channel(DMA_GET, 4),
            0x48 => of_channel(REFERENCE, 8),
            _ => 0,
        }
    }

    pub(super) fn write_user(&mut self, address: u32, v: u32, card: &mut [u8]) {
        let channel = (address - USER) >> 16;
        if channel >= CHANNELS {
            return;
        }
        if self.get(MODE) >> channel & 1 != 0 {
            if address & 0x1FFC == 0x40 {
                if channel == self.channel() {
                    *self.at(DMA_PUT) = v & !3;
                } else {
                    instance_write(card, self.context(channel), v & !3);
                }
            }
            return;
        }
        // The program writes the methods itself (PIO)
        let method = address & 0x1FFC;
        if self.get(PUSH0) & 1 == 0 || self.get(CACHES) & 1 == 0 {
            return;
        }
        if channel != self.channel() && self.entries() == 0 {
            self.switch(channel, card);
        }
        if channel == self.channel() && (method == 0 || method >= 0x100) {
            self.push(method | (address >> 13 & 7) << 13, v);
        }
    }

    /// Put a method into the cache
    fn push(&mut self, method: u32, v: u32) -> bool {
        if self.entries() == ENTRIES - 1 {
            return false;
        }
        let put = self.get(PUT);
        let entry = CACHE + put as usize * 2;
        *self.at(entry) = method;
        *self.at(entry + 4) = v;
        *self.at(PUT) = (put + 4) & (ENTRIES * 4 - 1);
        true
    }

    /// Save the channel in the cache and take another
    fn switch(&mut self, channel: u32, card: &mut [u8]) {
        let old = self.channel();
        if old != NO_CHANNEL {
            let context = self.context(old);
            for (offset, register) in CONTEXT {
                instance_write(card, context + offset, self.get(register));
            }
            let buffer = self.get(DMA_INSTANCE) & 0xFFFF | self.get(DATA_COUNT) << 16;
            instance_write(card, context + 0x0C, buffer);
        }
        let context = self.context(channel);
        for (offset, register) in CONTEXT {
            *self.at(register) = instance_read(card, context + offset);
        }
        let buffer = instance_read(card, context + 0x0C);
        self.load_instance(buffer, card);
        *self.at(DATA_COUNT) = buffer >> 16;
        let is_dma = self.get(MODE) >> channel & 1;
        *self.at(PUSH1) = channel | is_dma << 8;
        // Drivers turn this off and rely on the switch to turn it on again.
        *self.at(DMA_PUSH) = is_dma;
    }

    /// Another channel with commands, if there is one
    fn next_channel(&self, card: &[u8]) -> Option<u32> {
        if self.get(CACHES) & 1 == 0 || self.get(PUSH0) & 1 == 0 {
            return None;
        }
        let current = self.channel();
        (1..=CHANNELS)
            .map(|i| (current + i) % CHANNELS)
            .filter(|channel| *channel != current && *channel != NO_CHANNEL)
            .filter(|channel| self.get(MODE) >> channel & 1 != 0)
            .find(|channel| {
                let context = self.context(*channel);
                let failed = instance_read(card, context + 0x10) >> 29 != 0;
                !failed && instance_read(card, context) != instance_read(card, context + 4)
            })
    }

    /// Whether the pusher has something to read
    fn has_commands(&self) -> bool {
        self.get(PUSH0) & 1 != 0
            && self.get(DMA_PUSH) & (1 | SUSPENDED) == 1
            && self.get(PUSH1) & 1 << 8 != 0
            && self.get(DMA_PUT) != self.get(DMA_GET)
    }

    /// Go on until there is nothing left to do. True if there will be more
    /// without another write to a register.
    pub(super) fn run(&mut self, graph: &mut Graph, memory: &mut Memory) -> bool {
        self.waiting = false;
        let mut waited = 0;
        for _ in 0..STEPS {
            let mut stuck = false;
            if self.entries() != 0 && self.get(PULL0) & ENABLED != 0 {
                match self.pull(graph, memory) {
                    Pulled::Done => continue,
                    Pulled::Stuck => stuck = true,
                }
            }
            // One at a time, so that a channel can leave at any place in its commands
            if self.entries() == 0 && self.has_commands() {
                self.fetch(memory);
                continue;
            }
            // A channel that waits for a semaphore lets the others go on.
            let acquires =
                stuck && self.get(SEMAPHORE) & ACQUIRING != 0 && self.get(PUSH1) & 1 << 8 != 0;
            if self.entries() == 0 || acquires && waited < CHANNELS {
                if let Some(channel) = self.next_channel(memory.card) {
                    if acquires {
                        // The method that waits is carried out again later.
                        self.take_back();
                        waited += 1;
                    }
                    self.switch(channel, memory.card);
                    continue;
                }
            }
            self.waiting = stuck && self.get(PULL0) & ENABLED != 0;
            return acquires;
        }
        true
    }

    /// Forget the method in the cache, and read it again from the push buffer when the
    /// channel is back
    fn take_back(&mut self) {
        *self.at(DMA_GET) -= 4;
        let state = self.get(DMA_STATE);
        // The count goes up again, and the method down if it went up
        let step = if state & 1 != 0 { 0 } else { 4 };
        *self.at(DMA_STATE) = state + (1 << 18) - step;
        *self.at(PUT) = self.get(GET);
        *self.at(SEMAPHORE) &= !ACQUIRING;
    }

    fn fail(&mut self, error: u32) {
        *self.at(DMA_STATE) = self.get(DMA_STATE) & 0x1FFF_FFFF | error << 29;
        *self.at(DMA_PUSH) |= SUSPENDED;
        *self.at(INTERRUPT) |= PUSHER_ERROR;
    }

    /// Read a dword from the push buffer
    fn fetch(&mut self, memory: &mut Memory) {
        let instance = self.get(DMA_INSTANCE) & 0xFFFF;
        let buffer = *self
            .push_buffer
            .get_or_insert_with(|| memory.object(instance));
        let get = self.get(DMA_GET);
        let Some(word) = memory.read_dword(&buffer, get) else {
            return self.fail(PROTECTION);
        };
        let next = get.wrapping_add(4);
        let state = self.get(DMA_STATE);
        let count = state >> 18 & 0x7FF;
        if count != 0 {
            let method = state & 0xFFFC;
            if !matches!(
                method & 0x1FFC,
                0 | 0x50 | 0x60 | 0x64 | 0x68 | 0x6C | 0x100..
            ) {
                return self.fail(INVALID_METHOD);
            }
            self.push(method, word);
            let step = if state & 1 != 0 { 0 } else { 4 };
            let method = method & 0xE000 | (method + step) & 0x1FFC;
            *self.at(DMA_STATE) = state & 1 | method | (count - 1) << 18;
            *self.at(DMA_GET) = next;
            *self.at(DATA_COUNT) = (self.get(DATA_COUNT) + 1) & 0xFFFF;
            return;
        }
        let subroutine = self.get(SUBROUTINE);
        let next = match word {
            _ if word & 0xE000_0003 == 0x2000_0000 => word & 0x1FFF_FFFC,
            _ if word & 3 == 1 => word & !3,
            _ if word & 3 == 2 => {
                if subroutine & 1 != 0 {
                    return self.fail(CALL_ACTIVE);
                }
                *self.at(SUBROUTINE) = next | 1;
                word & !3
            }
            0x0002_0000 => {
                if subroutine & 1 == 0 {
                    return self.fail(RETURN_INACTIVE);
                }
                *self.at(SUBROUTINE) = 0;
                subroutine & !3
            }
            _ if word & 0xA003_0003 == 0 => {
                let same = word >> 30 & 1;
                *self.at(DMA_STATE) = word & 0x1FFC_FFFC | same;
                *self.at(DATA_COUNT) = 0;
                next
            }
            _ => return self.fail(INVALID_COMMAND),
        };
        *self.at(DMA_GET) = next;
    }

    /// Find an object by its handle: its context, with the engine in bits 16 to 23 and
    /// the address in the instance memory, in units of 16 bytes, below
    fn object(&self, handle: u32, memory: &Memory) -> Option<u32> {
        let ramht = self.get(RAMHT);
        let bits = (ramht >> 16 & 3) + 9;
        let table = (ramht & 0xFFFF) << 8;
        let entries = 1 << bits;
        let channel = self.channel();
        let mut hash = 0;
        let mut rest = handle;
        while rest != 0 {
            hash ^= rest & (entries - 1);
            rest >>= bits;
        }
        hash ^= channel << (bits - 4);
        let searched = 16 << (ramht >> 24 & 3);
        for i in 0..searched {
            let entry = table + ((hash + i) & (entries - 1)) * 8;
            let context = memory.instance(entry + 4);
            // Bit 31: there is an entry
            if context >> 31 == 0 {
                return None;
            }
            if memory.instance(entry) == handle && context >> 24 & 0x1F == channel {
                return Some(context & 0xFF_FFFF);
            }
        }
        None
    }

    /// Stop at a method that the driver has to carry out
    fn stop(&mut self, why: u32) -> Pulled {
        *self.at(PULL0) = self.get(PULL0) & !ENABLED | why;
        *self.at(INTERRUPT) |= CACHE_ERROR;
        Pulled::Stuck
    }

    /// Carry out the oldest method in the cache
    fn pull(&mut self, graph: &mut Graph, memory: &mut Memory) -> Pulled {
        let get = self.get(GET);
        let entry = CACHE + get as usize * 2;
        let (address, v) = (self.get(entry), self.get(entry + 4));
        let subchannel = address >> 13 & 7;
        let method = address & 0x1FFC;
        let engine = |fifo: &Self| fifo.get(ENGINE) >> (subchannel * 4) & 0xF;
        let done = match method {
            0 => {
                let Some(context) = self.object(v, memory) else {
                    return self.stop(HASH_FAILED);
                };
                let shift = subchannel * 4;
                let of_engine = context >> 16 & 0xF;
                *self.at(ENGINE) = self.get(ENGINE) & !(0xF << shift) | of_engine << shift;
                *self.at(PULL1) = context;
                if of_engine == 0 {
                    return self.stop(SOFTWARE);
                }
                graph.method(self.channel(), subchannel, 0, context & 0xFFFF, memory)
            }
            0x50 => {
                *self.at(REFERENCE) = v;
                Outcome::Done
            }
            0x60 => {
                let Some(context) = self.object(v, memory) else {
                    return self.stop(HASH_FAILED);
                };
                *self.at(SEMAPHORE) = context << 16;
                Outcome::Done
            }
            0x64 => {
                *self.at(SEMAPHORE) = self.get(SEMAPHORE) & 0xFFFF_0000 | v & 0xFFC;
                Outcome::Done
            }
            0x68 | 0x6C => {
                let semaphore = self.get(SEMAPHORE);
                let object = memory.object(semaphore >> 16);
                let offset = semaphore & 0xFFC;
                let done = if method == 0x6C {
                    memory.write(&object, offset, &v.to_le_bytes())
                } else {
                    *self.at(ACQUIRE_VALUE) = v;
                    match memory.read_dword(&object, offset) {
                        Some(value) if value != v => {
                            *self.at(SEMAPHORE) = semaphore | ACQUIRING;
                            return Pulled::Stuck;
                        }
                        value => value.is_some(),
                    }
                };
                *self.at(SEMAPHORE) = semaphore & !ACQUIRING;
                if !done {
                    *self.at(INTERRUPT) |= SEMAPHORE_ERROR;
                }
                Outcome::Done
            }
            _ if engine(self) == 0 => return self.stop(SOFTWARE),
            // Handles of objects become their addresses
            0x180..0x200 => {
                let Some(context) = self.object(v, memory) else {
                    return self.stop(HASH_FAILED);
                };
                let object = context & 0xFFFF;
                graph.method(self.channel(), subchannel, method, object, memory)
            }
            _ => graph.method(self.channel(), subchannel, method, v, memory),
        };
        match done {
            Outcome::Done => {
                *self.at(GET) = (get + 4) & (ENTRIES * 4 - 1);
                Pulled::Done
            }
            Outcome::Wait => Pulled::Stuck,
        }
    }
}

//! PGRAPH: the drawing engine. It has a context for each channel and an object for
//! each of its eight subchannels, and gives the methods to the part for their class.

use super::kelvin::Kelvin;
use super::memory::{instance_read, instance_write, DmaObject, Memory};
use super::two_d::{gdi_same, Kind, TwoD};
use serde::{Deserialize, Serialize};
use std::collections::BTreeMap;

// Registers, as offsets from 400000h
const INTERRUPT: usize = 0x100;
const STATUS: usize = 0x104;
const SOURCE: usize = 0x108;
const INTERRUPT_ENABLE: usize = 0x140;
const CONTROL: usize = 0x144;
const CONTEXT_USER: usize = 0x148;
/// The object that has raised an interrupt, with the values of `Object::shown`
const CURRENT: usize = 0x14C;
/// The same of the objects of all subchannels, 20h bytes for each value
const OBJECTS: usize = 0x160;
const BUSY: usize = 0x700;
const TRAPPED_METHOD: usize = 0x704;
const TRAPPED_DATA: usize = 0x708;
/// What became of the notifier. The driver clears `NOTIFIED` when it has seen it.
const NOTIFY_STATE: usize = 0x718;
const FLIP: usize = 0x71C;
const FIFO_ACCESS: usize = 0x720;
/// A window to registers inside the engine
const INNER_INDEX: usize = 0x750;
const INNER_DATA: usize = 0x754;
const CONTEXT_TABLE: usize = 0x780;
const CONTEXT_POINTER: usize = 0x784;
const CONTEXT_TRANSFER: usize = 0x788;

// Interrupts
const NOTIFY: u32 = 1 << 0;
const ERROR: u32 = 1 << 20;

/// CONTROL: there is a channel in the engine
const CHANNEL_VALID: u32 = 1 << 16;

/// A word that the engine leaves in the second dword of a context that it has saved. A
/// driver clears the memory for a new one.
const SAVED: u32 = 0x4845_4D55;

/// Dwords for the parameters of a subchannel
pub(super) const PARAMETERS: usize = 0x800;

/// What came of a method
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Outcome {
    Done,
    /// It has to be given again later
    Wait,
}

/// Bit of the SOURCE register: the program has asked for the interrupt. Without it, the XP
/// driver takes the interrupt for an error and starts the engine again.
const NOTIFICATION: u32 = 1 << 0;

// Bits of the NOTIFY_STATE register. Without the first, the XP driver does not accept
// NOTIFICATION either.
const NOTIFIED: u32 = 1 << 16;
/// The program waits for the interrupt.
const WAKES: u32 = 1 << 20;

/// Why a method was refused, as bits of the SOURCE register
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub(super) enum Refused {
    /// A value that the method does not know
    Value = 1 << 1,
    /// Memory outside its object
    Protection = 1 << 2,
}

/// An object in a subchannel: its words, as in the instance memory
#[derive(Debug, Clone, Copy, Default, Serialize, Deserialize)]
pub(super) struct Object {
    pub(super) instance: u32,
    pub(super) words: [u32; 4],
}

/// Bits of the first word of an object
pub(super) const COLOR_KEY: u32 = 1 << 12;
pub(super) const CLIP: u32 = 1 << 13;
pub(super) const SWIZZLED: u32 = 1 << 14;
/// Bits 15 to 17: the operation
pub(super) const OPERATION: u32 = 7 << 15;

impl Object {
    /// What the registers show of it: three of its words, where it is, and the last word
    fn shown(&self) -> [u32; 5] {
        let [a, b, c, d] = self.words;
        [a, b, c, self.instance, d]
    }

    pub(super) fn class(&self) -> u32 {
        self.words[0] & 0xFF
    }

    /// Change bits of a word, also in the instance memory: they stay with the object.
    pub(super) fn set(&mut self, word: usize, mask: u32, v: u32, memory: &mut Memory) {
        self.words[word] = self.words[word] & !mask | v & mask;
        memory.set_instance((self.instance << 4) + word as u32 * 4, self.words[word]);
    }
}

/// The state that each channel has
#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Context {
    objects: [Object; 8],
    /// The last value of each method of the subchannels
    #[serde(with = "crate::serde_state::blob")]
    parameters: Vec<u32>,
    /// A notifier is written after the next method; 1 also raises an interrupt.
    notify: Option<u32>,
    pub(super) two_d: TwoD,
    /// The 3D objects, if the channel has used them
    #[serde(default)]
    pub(super) kelvin: Option<Box<Kelvin>>,
}

impl Default for Context {
    fn default() -> Self {
        Self {
            objects: Default::default(),
            parameters: vec![0; 8 * PARAMETERS],
            notify: None,
            two_d: TwoD::default(),
            kelvin: None,
        }
    }
}

#[derive(Debug, Clone, Serialize, Deserialize)]
pub(super) struct Graph {
    #[serde(with = "crate::serde_state::blob")]
    registers: Vec<u32>,
    inner: BTreeMap<u32, u32>,
    channel: Option<u32>,
    pub(super) context: Context,
    /// Those of all channels as they were last saved. The hardware has them in the
    /// instance memory.
    saved: BTreeMap<u32, Context>,
    /// What the timer of the card shows
    pub(super) time: u64,
}

impl Default for Graph {
    fn default() -> Self {
        let mut graph = Self {
            registers: vec![0; 0x800],
            inner: BTreeMap::new(),
            channel: None,
            context: Context::default(),
            saved: BTreeMap::new(),
            time: 0,
        };
        *graph.at(FIFO_ACCESS) = 1;
        *graph.at(CONTEXT_USER) = 0x1F00_0000;
        graph
    }
}

impl Graph {
    fn at(&mut self, register: usize) -> &mut u32 {
        &mut self.registers[register >> 2]
    }

    fn get(&self, register: usize) -> u32 {
        self.registers[register >> 2]
    }

    pub(super) fn interrupt(&self) -> bool {
        self.get(INTERRUPT) & self.get(INTERRUPT_ENABLE) != 0
    }

    pub(super) fn read(&self, register: u32) -> u32 {
        let register = (register & 0x1FFC) as usize;
        match register {
            // Nothing takes time.
            BUSY => 0,
            INNER_DATA => {
                let index = self.get(INNER_INDEX);
                self.inner.get(&index).copied().unwrap_or(0)
            }
            _ => self.get(register),
        }
    }

    pub(super) fn write(&mut self, register: u32, v: u32, card: &mut [u8]) {
        let register = (register & 0x1FFC) as usize;
        match register {
            INTERRUPT => {
                *self.at(INTERRUPT) &= !v;
                if self.get(INTERRUPT) == 0 {
                    *self.at(SOURCE) = 0;
                    *self.at(STATUS) = 0;
                }
            }
            INNER_DATA => {
                // The index goes on by itself.
                let index = self.get(INNER_INDEX);
                self.inner.insert(index, v);
                *self.at(INNER_INDEX) = index.wrapping_add(4);
            }
            // Bit 1: a picture has been shown
            FLIP if v & 2 != 0 => self.context.two_d.flip.shown(),
            CONTEXT_TRANSFER => {
                *self.at(register) = v;
                let image = self.get(CONTEXT_POINTER) << 4;
                if v & 2 != 0 {
                    self.save(Some(image), card);
                } else if v & 1 != 0 {
                    let channel = instance_read(card, image) >> 24 & 0x1F;
                    self.save(None, card);
                    self.load(channel, Some(image), card);
                }
            }
            CONTROL => {
                *self.at(CONTROL) = v;
                if v & CHANNEL_VALID == 0 {
                    // The driver takes the channel out, and what it has not saved is lost.
                    self.channel = None;
                    self.context = Context::default();
                }
            }
            _ => *self.at(register) = v,
        }
    }

    /// Where the context of a channel is in the instance memory, from the table of the
    /// driver
    fn image(&self, channel: u32, card: &[u8]) -> Option<u32> {
        let table = self.get(CONTEXT_TABLE) << 4;
        if table == 0 {
            return None;
        }
        let image = instance_read(card, table + channel * 4) & 0xFFFF;
        (image != 0).then_some(image << 4)
    }

    /// The driver turns the engine off, as that of Windows XP does after an error. The
    /// contexts that have been saved are not in the engine.
    pub(super) fn reset(&mut self) {
        let saved = std::mem::take(&mut self.saved);
        *self = Self {
            saved,
            ..Self::default()
        };
    }

    /// Put the channel in the engine aside. The layout of the hardware's context is its
    /// own business, so only a mark is left there.
    fn save(&mut self, image: Option<u32>, card: &mut [u8]) {
        let Some(channel) = self.channel.take() else {
            return;
        };
        if let Some(image) = image.or_else(|| self.image(channel, card)) {
            instance_write(card, image + 4, SAVED);
        }
        let context = std::mem::take(&mut self.context);
        self.saved.insert(channel, context);
    }

    fn load(&mut self, channel: u32, image: Option<u32>, card: &[u8]) {
        let image = image.or_else(|| self.image(channel, card));
        // Without the mark it is a new channel with the number of an old one.
        let is_known = image.is_none_or(|image| instance_read(card, image + 4) == SAVED);
        self.context = match self.saved.get(&channel) {
            Some(context) if is_known => context.clone(),
            _ => Context::default(),
        };
        self.channel = Some(channel);
        *self.at(CONTROL) |= CHANNEL_VALID;
        *self.at(CONTEXT_USER) = self.get(CONTEXT_USER) & !(0x1F << 24) | channel << 24;
        for subchannel in 0..8 {
            self.show_object(subchannel);
        }
    }

    /// The registers with the words of the object in a subchannel
    fn show_object(&mut self, subchannel: usize) {
        let shown = self.context.objects[subchannel].shown();
        for (i, v) in shown.into_iter().enumerate() {
            *self.at(OBJECTS + i * 0x20 + subchannel * 4) = v;
        }
    }

    fn refuse(&mut self, why: Refused, address: u32, v: u32) {
        *self.at(SOURCE) = why as u32;
        self.raise(ERROR, address, v);
    }

    /// Raise an interrupt. The driver finds out from the registers which method of which
    /// object it is for.
    fn raise(&mut self, kind: u32, address: u32, v: u32) {
        *self.at(TRAPPED_METHOD) = address;
        *self.at(TRAPPED_DATA) = v;
        let shown = self.context.objects[address as usize >> 16 & 7].shown();
        for (i, v) in shown.into_iter().enumerate() {
            *self.at(CURRENT + i * 4) = v;
        }
        *self.at(INTERRUPT) |= kind;
    }

    /// Carry out a method. Handles of objects are addresses in the instance memory by
    /// now, in units of 16 bytes.
    pub(super) fn method(
        &mut self,
        channel: u32,
        subchannel: u32,
        method: u32,
        v: u32,
        memory: &mut Memory,
    ) -> Outcome {
        if self.get(FIFO_ACCESS) & 1 == 0 {
            return Outcome::Wait;
        }
        if self.channel != Some(channel) {
            self.save(None, memory.card);
            self.load(channel, None, memory.card);
        }
        let index = subchannel as usize & 7;
        let context = &mut self.context;
        if method == 0 {
            let words = [0, 4, 8, 12].map(|i| memory.instance((v << 4) + i));
            context.objects[index] = Object { instance: v, words };
            context.two_d.stop_upload();
            self.show_object(index);
            return Outcome::Done;
        }
        let object = &mut context.objects[index];
        let parameters = &mut context.parameters[index * PARAMETERS..][..PARAMETERS];
        parameters[method as usize >> 2] = v;
        if Kind::of(object.class()) == Some(Kind::Gdi) {
            for same in gdi_same(method) {
                parameters[same >> 2] = v;
            }
        }
        let result = match method {
            // No operation, and wait until the engine is idle
            0x100 | 0x108 | 0x110 => Ok(Outcome::Done),
            0x104 => {
                context.notify = Some(v);
                return Outcome::Done;
            }
            0x180 => {
                object.set(1, 0xFFFF_0000, v << 16, memory);
                Ok(Outcome::Done)
            }
            _ => match Kind::of(object.class()) {
                Some(kind) => context
                    .two_d
                    .method(kind, method, v, parameters, object, memory),
                None if matches!(object.class(), 0x96 | 0x97) => {
                    let kelvin = context.kelvin.get_or_insert_default();
                    kelvin.method(method, v, &mut context.two_d.flip, memory)
                }
                None => Ok(Outcome::Done),
            },
        };
        let address = channel << 20 | subchannel << 16 | method;
        let result = match result {
            Ok(Outcome::Wait) => return Outcome::Wait,
            Ok(Outcome::Done) => self.notify(address, v, memory),
            Err(why) => Err(why),
        };
        if (0x180..0x300).contains(&method) || method == 0x304 || method == 0x3E4 {
            self.show_object(index);
        }
        if let Err(why) = result {
            self.refuse(why, address, v);
        }
        Outcome::Done
    }

    /// Write the notifiers that are due after a method
    fn notify(
        &mut self,
        address: u32,
        v: u32,
        memory: &mut Memory,
    ) -> Result<Outcome, Refused> {
        let object = &self.context.objects[address as usize >> 16 & 7];
        let method = address & 0x1FFC;
        let place: DmaObject = memory.object(object.words[1] >> 16);
        // The time, no information and no error
        let mut notifier = [0; 16];
        notifier[..8].copy_from_slice(&(self.time & !31).to_le_bytes());
        let mut result = Ok(Outcome::Done);
        // Copies between memories have a notifier of their own.
        if method == 0x328 && object.class() == 0x39 && !place.is_empty() {
            memory.write(&place, 0x10, &notifier);
        }
        if let Some(kind) = self.context.notify.take() {
            if !memory.write(&place, 0, &notifier) {
                result = Err(Refused::Protection);
            }
            if kind == 1 {
                *self.at(SOURCE) |= NOTIFICATION;
                *self.at(NOTIFY_STATE) = NOTIFIED | WAKES;
                self.raise(NOTIFY, address, v);
            }
        }
        result
    }
}

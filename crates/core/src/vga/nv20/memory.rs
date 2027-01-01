//! Memory as the FIFO and the drawing engine see it: through DMA objects, which are
//! descriptions of a range in the instance memory

use super::kelvin::Batch;
#[cfg(feature = "gpu")]
use super::kelvin::Card;
use crate::pci_device::DeviceMemory;
use serde::{Deserialize, Serialize};

/// Where a byte of the instance memory is in the memory of the card: it counts
/// from the end, in blocks of 64 bytes.
// The sources only say that the order is reversed. Programs cannot tell how large the
// blocks are, unless they read the end of the memory directly.
pub(super) fn instance_address(memory: usize, offset: usize) -> usize {
    (memory - 64).wrapping_sub(offset & !63) & (memory - 1) | offset & 63
}

pub(super) fn instance_read(card: &[u8], offset: u32) -> u32 {
    let at = instance_address(card.len(), offset as usize & !3);
    u32::from_le_bytes([card[at], card[at + 1], card[at + 2], card[at + 3]])
}

pub(super) fn instance_write(card: &mut [u8], offset: u32, v: u32) {
    let at = instance_address(card.len(), offset as usize & !3);
    card[at..at + 4].copy_from_slice(&v.to_le_bytes());
}

pub(super) struct Memory<'a> {
    pub(super) card: &'a mut [u8],
    pub(super) system: &'a mut dyn DeviceMemory,
    /// Triangles that are not drawn yet. [`Self::read`] and [`Self::write`] draw them
    /// first if it makes a difference.
    pub(super) batch: Batch,
    /// The graphics card of the computer
    #[cfg(feature = "gpu")]
    pub(super) graphics: Option<&'a mut Card>,
}

/// A range of memory
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, Serialize, Deserialize)]
pub(super) struct DmaObject {
    /// Address of the object in the instance memory
    instance: u32,
    pub(super) class: u32,
    /// In the memory of the computer instead of the card's
    is_system: bool,
    /// One range instead of a table of pages
    is_linear: bool,
    /// Start: the address of the range, or the offset in the first page
    start: u32,
    limit: u32,
}

impl DmaObject {
    pub(super) fn is_empty(&self) -> bool {
        // 30h is the null object
        self.class == 0 || self.class == 0x30
    }
}

impl<'a> Memory<'a> {
    pub(super) fn new(card: &'a mut [u8], system: &'a mut dyn DeviceMemory) -> Self {
        Self {
            card,
            system,
            batch: Batch::default(),
            #[cfg(feature = "gpu")]
            graphics: None,
        }
    }

    /// Draw what waits
    pub(super) fn draw(&mut self) {
        let batch = std::mem::take(&mut self.batch);
        if batch.is_empty() {
            return;
        }
        #[cfg(feature = "gpu")]
        if let Some(card) = &mut self.graphics {
            return card.draw(batch, self.card);
        }
        batch.draw(self.card);
    }

    /// The processor draws a batch.
    pub(super) fn prepare_for(&mut self, _batch: &Batch) {
        #[cfg(feature = "gpu")]
        if let Some(card) = &mut self.graphics {
            card.prepare_for(_batch, self.card);
        }
    }

    pub(super) fn instance(&self, offset: u32) -> u32 {
        instance_read(self.card, offset)
    }

    pub(super) fn set_instance(&mut self, offset: u32, v: u32) {
        instance_write(self.card, offset, v);
    }

    /// The object at an address of the instance memory in units of 16 bytes
    pub(super) fn object(&self, instance: u32) -> DmaObject {
        let at = instance << 4;
        let flags = self.instance(at);
        let adjust = flags >> 20;
        let is_linear = flags & 1 << 13 != 0;
        let page = self.instance(at + 8) & !0xFFF;
        DmaObject {
            instance: at,
            class: flags & 0xFFF,
            is_system: flags >> 16 & 3 >= 2,
            is_linear,
            start: if is_linear { page + adjust } else { adjust },
            limit: self.instance(at + 4),
        }
    }

    /// Call `f` with each part of a range that is in one piece in the memory: the
    /// address and the part of the range. False, without a call, if the range is not in
    /// the object.
    fn parts(
        &mut self,
        object: &DmaObject,
        offset: u32,
        length: usize,
        mut f: impl FnMut(&mut Self, u32, std::ops::Range<usize>),
    ) -> bool {
        if length == 0 {
            return true;
        }
        let last = offset as u64 + length as u64 - 1;
        if object.is_empty() || last > object.limit as u64 {
            return false;
        }
        if object.is_linear {
            f(self, object.start.wrapping_add(offset), 0..length);
            return true;
        }
        let mut done = 0;
        while done < length {
            let at = object.start as u64 + offset as u64 + done as u64;
            let in_page = at as usize & 0xFFF;
            let part = (0x1000 - in_page).min(length - done);
            let entry = self.instance(object.instance + 8 + (at >> 12) as u32 * 4);
            f(self, entry & !0xFFF | in_page as u32, done..done + part);
            done += part;
        }
        true
    }

    /// Where a range of an object is in the memory of the card, if it is in one piece
    /// there. Something may wait to be drawn there.
    pub(super) fn card_range(
        &self,
        object: &DmaObject,
        offset: u32,
        length: usize,
    ) -> Option<std::ops::Range<usize>> {
        let last = offset as u64 + (length as u64).checked_sub(1)?;
        if object.is_empty() || object.is_system || !object.is_linear {
            return None;
        }
        let start = object.start.wrapping_add(offset) as usize & (self.card.len() - 1);
        let range = start..start + length;
        (last <= object.limit as u64 && range.end <= self.card.len()).then_some(range)
    }

    /// Read a range of an object; false if it is not in the object
    pub(super) fn read(&mut self, object: &DmaObject, offset: u32, data: &mut [u8]) -> bool {
        let is_system = object.is_system;
        self.parts(object, offset, data.len(), |memory, address, part| {
            let data = &mut data[part];
            if is_system {
                return memory.system.read_memory(address.into(), data);
            }
            let start = address as usize & (memory.card.len() - 1);
            if memory.batch.draws_in(&(start..start + data.len())) {
                memory.draw();
            }
            #[cfg(feature = "gpu")]
            if let Some(card) = &mut memory.graphics {
                card.bring_back(&(start..start + data.len()), memory.card);
            }
            match memory.card.get(start..start + data.len()) {
                Some(bytes) => data.copy_from_slice(bytes),
                None => data.fill(0),
            }
        })
    }

    /// Write a range of an object; false if it is not in the object
    pub(super) fn write(&mut self, object: &DmaObject, offset: u32, data: &[u8]) -> bool {
        let is_system = object.is_system;
        self.parts(object, offset, data.len(), |memory, address, part| {
            let data = &data[part];
            if is_system {
                return memory.system.write_memory(address.into(), data);
            }
            let start = address as usize & (memory.card.len() - 1);
            if memory.batch.uses(&(start..start + data.len())) {
                memory.draw();
            }
            #[cfg(feature = "gpu")]
            if let Some(card) = &mut memory.graphics {
                card.will_change(start..start + data.len(), memory.card);
            }
            if let Some(bytes) = memory.card.get_mut(start..start + data.len()) {
                bytes.copy_from_slice(data);
            }
        })
    }

    pub(super) fn read_dword(&mut self, object: &DmaObject, offset: u32) -> Option<u32> {
        let mut bytes = [0; 4];
        self.read(object, offset, &mut bytes)
            .then(|| u32::from_le_bytes(bytes))
    }
}

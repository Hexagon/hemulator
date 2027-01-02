//! MSI-X: a PCI device interrupts with messages
//!
//! Instead of holding up a pin, the device writes a number to an address that belongs to
//! the interrupt controller, as if it were memory. Software chooses both for each of up to
//! 2048 interrupts, in a table in the memory of the device. So a disk controller can have
//! an interrupt for each processor, and shares none with other devices.
//!
//! How a device uses it: [`MsiX::add_to`] puts the capability in its configuration space,
//! with the table in one of its regions of memory. Software reaches the table through
//! [`MsiX::read`] and [`MsiX::write`]. The device calls [`MsiX::configured`] from
//! [`PciDevice::configured`](crate::pci_device::PciDevice::configured), and [`MsiX::raise`]
//! when it has something to tell. Without the right to use the memory, or while software
//! has masked it, the interrupt waits ([`MsiX::deliver`]).
//!
//! Reference: PCI Local Bus Specification, revision 3.0, section 6.8.2.

use crate::pci::Function;
use crate::pci_device::Master;
use serde::{Deserialize, Serialize};

const ID: u8 = 0x11;
/// Bytes for each interrupt in the table: the address, the data and the mask
const ENTRY: usize = 16;
/// Message control: on, and all interrupts are masked
const ON: u8 = 0x80;
const ALL_MASKED: u8 = 0x40;

#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct MsiX {
    /// Where the capability is in the configuration space
    register: u8,
    control: u8,
    table: Vec<[u32; 4]>,
    pending: Vec<bool>,
}

impl MsiX {
    /// As many interrupts, all masked. `register` is where the capability goes.
    pub fn new(register: u8, interrupts: usize) -> Self {
        assert!((1..=2048).contains(&interrupts));
        Self {
            register,
            control: 0,
            table: vec![[0, 0, 0, 1]; interrupts],
            pending: vec![false; interrupts],
        }
    }

    /// Size of the table in bytes. What waits comes right after it.
    fn table_size(&self) -> usize {
        self.table.len() * ENTRY
    }

    /// Size of all that is in the memory of the device
    pub fn size(&self) -> usize {
        self.table_size() + self.pending.len().div_ceil(64) * 8
    }

    /// Put the capability in the configuration space. What belongs to it is in base address
    /// register `bar` from `offset`, a multiple of 8.
    pub fn add_to(&self, function: Function, bar: u8, offset: u32) -> Function {
        let [low, high] = (self.table.len() as u16 - 1).to_le_bytes();
        let table = offset | bar as u32;
        let pending = table + self.table_size() as u32;
        let mut content = vec![low, high];
        content.extend(table.to_le_bytes());
        content.extend(pending.to_le_bytes());
        let mut function = function.with_capability(self.register, ID, &content);
        function.set_writable(self.register as usize + 3, &[ON | ALL_MASKED]);
        function
    }

    /// Software has written to the configuration space.
    pub fn configured(&mut self, function: &Function) {
        self.control = function.read(self.register + 3);
    }

    /// Whether software wants messages. Otherwise the device uses its pin.
    pub fn is_on(&self) -> bool {
        self.control & ON != 0
    }

    /// Software reads from the table and what waits. `offset` is from the beginning of it.
    pub fn read(&self, offset: usize, data: &mut [u8]) {
        for (offset, byte) in (offset..).zip(data) {
            *byte = match offset.checked_sub(self.table_size()) {
                None => self.table[offset / ENTRY][offset % ENTRY / 4].to_le_bytes()[offset % 4],
                // Eight to a byte, the first one lowest
                Some(offset) => (0..8).fold(0, |byte, bit| {
                    let waits = self.pending.get(offset * 8 + bit) == Some(&true);
                    byte | (waits as u8) << bit
                }),
            };
        }
    }

    /// Software writes to the table. An interrupt that waits may be sent then.
    pub fn write(&mut self, offset: usize, data: &[u8], memory: Master) {
        for (offset, v) in (offset..).zip(data) {
            if offset < self.table_size() {
                let value = &mut self.table[offset / ENTRY][offset % ENTRY / 4];
                let mut bytes = value.to_le_bytes();
                bytes[offset % 4] = *v;
                *value = u32::from_le_bytes(bytes);
            }
        }
        self.deliver(memory);
    }

    /// The device has something to tell.
    pub fn raise(&mut self, interrupt: usize, memory: Master) {
        if self.is_on() {
            self.pending[interrupt] = true;
            self.deliver(memory);
        }
    }

    /// Send what waits, if it may be sent now.
    pub fn deliver(&mut self, memory: Master) {
        let Some(memory) = memory else { return };
        if self.control & (ON | ALL_MASKED) != ON {
            return;
        }
        for ([low, high, data, control], pending) in self.table.iter().zip(&mut self.pending) {
            if *pending && control & 1 == 0 {
                *pending = false;
                let address = (*high as u64) << 32 | (*low & !3) as u64;
                memory.write_memory(address, &data.to_le_bytes());
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pci::Identity;
    use crate::pci_device::DeviceMemory;

    /// What is written to the memory: the address and the data
    #[derive(Default)]
    struct Sent(Vec<(u64, u32)>);

    impl DeviceMemory for Sent {
        fn read_memory(&mut self, _address: u64, _data: &mut [u8]) {}

        fn write_memory(&mut self, address: u64, data: &[u8]) {
            self.0
                .push((address, u32::from_le_bytes(data.try_into().unwrap())));
        }
    }

    fn device(interrupts: usize) -> (MsiX, Function) {
        let messages = MsiX::new(0x80, interrupts);
        let identity = Identity {
            vendor: 1,
            device: 2,
            class: 0x01_0802,
            revision: 0,
        };
        let function = messages.add_to(Function::new(identity).extended(), 4, 0x1000);
        (messages, function)
    }

    fn control(messages: &mut MsiX, function: &mut Function, value: u8) {
        function.write(0x83, value);
        messages.configured(function);
    }

    /// Set the address, the data and the mask of an interrupt.
    fn set(messages: &mut MsiX, interrupt: usize, entry: [u32; 4], sent: &mut Sent) {
        for (i, value) in entry.into_iter().enumerate() {
            let offset = interrupt * ENTRY + i * 4;
            messages.write(offset, &value.to_le_bytes(), Some(sent));
        }
    }

    #[test]
    fn software_finds_the_table() {
        let (messages, mut function) = device(65);
        assert_eq!(function.read_dword(0x80), 0x0040_0011);
        assert_eq!(function.read_dword(0x84), 0x1004);
        assert_eq!(function.read_dword(0x88), 0x1000 + 65 * 16 + 4);
        assert_eq!(messages.size(), 65 * 16 + 16);
        for register in 0x80..0x8C {
            function.write(register, 0xFF);
        }
        assert_eq!(function.read_dword(0x80), 0xC040_0011, "the size stays");
        let mut mask = [0; 4];
        messages.read(64 * 16 + 12, &mut mask);
        assert_eq!(mask, [1, 0, 0, 0]);
    }

    #[test]
    fn messages_wait_until_they_may_be_sent() {
        let (mut messages, mut function) = device(10);
        let mut sent = Sent::default();
        messages.raise(9, Some(&mut sent));
        control(&mut messages, &mut function, ON);
        set(&mut messages, 9, [0xFEE0_1000, 0, 0x45, 1], &mut sent);
        assert!(sent.0.is_empty(), "it was off");

        // Masked by itself
        messages.raise(9, Some(&mut sent));
        let mut waits = [0; 8];
        messages.read(160, &mut waits);
        assert_eq!(waits, [0, 2, 0, 0, 0, 0, 0, 0]);
        set(&mut messages, 9, [0xFEE0_1000, 0, 0x45, 0], &mut sent);
        assert_eq!(std::mem::take(&mut sent.0), [(0xFEE0_1000, 0x45)]);
        messages.read(160, &mut waits);
        assert_eq!(waits, [0; 8]);

        // All are masked, and then the device may not use the memory. Two become one.
        control(&mut messages, &mut function, ON | ALL_MASKED);
        messages.raise(9, Some(&mut sent));
        control(&mut messages, &mut function, ON);
        messages.raise(9, None);
        assert!(sent.0.is_empty());
        messages.deliver(Some(&mut sent));
        messages.deliver(Some(&mut sent));
        assert_eq!(sent.0, [(0xFEE0_1000, 0x45)]);
    }
}

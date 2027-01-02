//! What a device on a PCI bus and the rest of the machine have to do with each other
//!
//! A device has a [`Function`](crate::pci::Function) with its configuration space,
//! which the [`PciBus`](crate::pci::PciBus) keeps. The [`PciDevice`] is what is behind
//! it: it answers at the ports and the memory that software gave to its base address
//! registers, holds up its interrupt pins, and reads and writes the memory of the
//! machine by itself if software lets it (bus master).
//!
//! Nothing here belongs to a certain machine, and a device keeps no reference to it.
//! The machine hands over its memory for the time of a call and asks for the interrupt
//! pins afterwards. So a machine can run its processor on another thread, or let the
//! processor of the host run the programs, and only has to stop or lock what
//! [`DeviceMemory`] reaches.
//!
//! What the machine has to do:
//! - Find the device for an address, with [`Windows`], after every write to a
//!   configuration space.
//! - Join the pins of all devices to the inputs of its interrupt controller. Pins are
//!   level triggered, and several devices may share an input: it is up as long as one
//!   of them holds it.
//! - Notice in [`DeviceMemory::write_memory`] that memory with decoded or recompiled
//!   instructions has changed, for example with [`CodeWatch`](crate::code_watch).
//!
//! An interrupt can also be a message, which is a write to an address that belongs to
//! the interrupt controller. A device sends it through [`DeviceMemory`] like any other
//! data ([`MsiX`](crate::msix::MsiX)), so the machine only has to look at the address.
//!
//! References: PCI Local Bus Specification, revision 2.1, chapters 2.2.6, 3 and 6.

use crate::pci::{Function, PciBus};

/// The memory of the machine as devices see it: physical addresses, without what the
/// processor has between itself and the memory
pub trait DeviceMemory {
    /// Read from an address and those after it. Where nothing answers there are ones.
    fn read_memory(&mut self, address: u64, data: &mut [u8]);
    fn write_memory(&mut self, address: u64, data: &[u8]);
}

/// The memory, if the device may use it now: its function has the bus master bit
pub type Master<'a> = Option<&'a mut dyn DeviceMemory>;

/// A device behind a function on the bus. `region` is the number of the base address
/// register, and `offset` where in it the data begins. The data is as long as the
/// access of the processor, or a part of it.
pub trait PciDevice: Send {
    /// Software has written to the configuration space
    fn configured(&mut self, _function: &Function) {}

    /// Software is about to read the configuration space: bring registers up to date
    /// that change by themselves.
    fn refresh(&self, _function: &mut Function) {}

    fn read_ports(&mut self, _region: usize, _offset: u32, data: &mut [u8]) {
        data.fill(0xFF);
    }

    fn write_ports(&mut self, _region: usize, _offset: u32, _data: &[u8], _memory: Master) {}

    /// Read memory of the device. Processors read ahead, so it changes nothing that
    /// software can notice.
    fn read_region(&self, _region: usize, _offset: u32, data: &mut [u8]) {
        data.fill(0xFF);
    }

    fn write_region(&mut self, _region: usize, _offset: u32, _data: &[u8], _memory: Master) {}

    /// Time passes. What the device could not do yet because it may not use the memory
    /// waits.
    fn advance(&mut self, _ns: u64, _memory: Master) {}

    /// The interrupt pins that the device holds up now: bit 0 is pin A
    fn interrupts(&self) -> u8 {
        0
    }
}

/// Where a base address register has put a part of a device
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct Window<T> {
    first: u64,
    size: u32,
    region: usize,
    device: T,
}

/// The ports and the memory of all devices, to find the one that answers. `T` is the
/// name that the machine has for a device.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct Windows<T> {
    ports: Vec<Window<T>>,
    memory: Vec<Window<T>>,
}

impl<T> Default for Windows<T> {
    fn default() -> Self {
        Self {
            ports: Vec::new(),
            memory: Vec::new(),
        }
    }
}

impl<T: Copy> Windows<T> {
    /// The windows that are open now. `devices` has the bus, the function and the name
    /// of each device.
    pub fn new(pci: &PciBus, devices: impl Iterator<Item = (u8, u8, T)>) -> Self {
        let mut windows = Self::default();
        for (bus, number, device) in devices {
            let Some(function) = pci.function_on(bus, number) else {
                continue;
            };
            for (region, is_ports, first, size) in function.open_regions() {
                let list = if is_ports {
                    &mut windows.ports
                } else {
                    &mut windows.memory
                };
                list.push(Window {
                    first,
                    size,
                    region,
                    device,
                });
            }
        }
        windows
    }

    /// The device that has all `length` ports from `port`, with the number of the
    /// region and the offset in it
    pub fn at_port(&self, port: u16, length: usize) -> Option<(T, usize, u32)> {
        Self::find(&self.ports, port.into(), length)
    }

    /// The same for memory
    pub fn at_memory(&self, address: impl Into<u64>, length: usize) -> Option<(T, usize, u32)> {
        Self::find(&self.memory, address.into(), length)
    }

    fn find(list: &[Window<T>], address: u64, length: usize) -> Option<(T, usize, u32)> {
        list.iter().find_map(|window| {
            let offset = address.checked_sub(window.first)?;
            let fits = offset.checked_add(length as u64)? <= window.size as u64;
            fits.then_some((window.device, window.region, offset as u32))
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::pci::{function_number, Identity, Region};

    fn function() -> Function {
        let identity = Identity {
            vendor: 0x1234,
            device: 0x5678,
            class: 0x04_0100,
            revision: 0,
        };
        let memory = Region::Memory {
            size: 1 << 20,
            prefetchable: false,
        };
        Function::new(identity)
            .with_bar(0, Region::Io { size: 64 })
            .with_bar(1, memory)
    }

    fn write(bus: &mut PciBus, device: (u8, u8), register: u8, value: u32) {
        for (i, byte) in value.to_le_bytes().into_iter().enumerate() {
            bus.write_config(device.0, device.1, register + i as u8, byte);
        }
    }

    #[test]
    fn windows_are_where_software_puts_them() {
        let bridge = function_number(1, 0);
        let (first, second) = ((0, function_number(5, 0)), (1, function_number(0, 0)));
        let mut bus = PciBus::new(vec![(bridge, function().bridge()), (first.1, function())]);
        bus.add_behind(bridge, second.1, function());
        let devices = [(first.0, first.1, 'a'), (second.0, second.1, 'b')];
        let find = |bus: &PciBus| Windows::new(bus, devices.into_iter());
        assert_eq!(find(&bus), Windows::default(), "nothing is turned on");

        write(&mut bus, (0, bridge), 0x18, 0x0001_0100);
        for (device, port, memory) in [(first, 0xD000, 0xE000_0000), (second, 0xD400, 0xE010_0000)]
        {
            write(&mut bus, device, 0x10, port);
            write(&mut bus, device, 0x14, memory);
            write(&mut bus, device, 0x04, 0x03);
        }
        let windows = find(&bus);
        assert_eq!(windows.at_port(0xCFFF, 1), None);
        assert_eq!(windows.at_port(0xD03C, 4), Some(('a', 0, 0x3C)));
        assert_eq!(windows.at_port(0xD03E, 4), None, "the end is not its own");
        assert_eq!(windows.at_port(0xD400, 1), Some(('b', 0, 0)));
        assert_eq!(
            windows.at_memory(0xE00F_FFFFu32, 1),
            Some(('a', 1, 0xF_FFFF))
        );
        assert_eq!(windows.at_memory(0xE010_0000u32, 4), Some(('b', 1, 0)));
        assert_eq!(windows.at_memory(0xE020_0000u32, 1), None);
        // Only the ports of the first
        write(&mut bus, first, 0x04, 0x01);
        let windows = find(&bus);
        assert_eq!(windows.at_memory(0xE000_0000u32, 1), None);
        assert_eq!(windows.at_port(0xD000, 1), Some(('a', 0, 0)));
    }
}

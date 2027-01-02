//! PCI bus: configuration space and the ports that reach it
//!
//! A [`PciBus`] has the functions of the devices on bus 0, and of those behind a
//! bridge to another bus, each with 256 bytes of configuration space. Software
//! reads and writes it with configuration mechanism 1: it writes an address to [`CONFIG_ADDRESS`] and transfers the
//! data at [`CONFIG_DATA`].
//!
//! The bus only holds the registers. The system asks for them, for example
//! [`Function::bar`] when it decodes an address. What is behind them is a
//! [`PciDevice`](crate::pci_device::PciDevice).
//!
//! PCI Express is the same for software, with more room: a function can have 4096 bytes
//! ([`Function::extended`]), which are also in the memory ([`PciBus::read_express`]), and
//! says what it is in a capability ([`Function::with_express`]). Interrupts as messages are
//! in [`msix`](crate::msix).
//!
//! Not implemented: bridges behind bridges, the address windows of a bridge (a
//! device behind one answers wherever its own registers say), and what writes to
//! registers of a single chipset do.
//!
//! References:
//! - PCI Local Bus Specification, revision 2.1, chapter 6 and section 3.7.4.1
//!   (mechanism 1)
//! - PCI Express Base Specification, revision 3.0, sections 7.2.2 (configuration in the
//!   memory) and 7.8 (the capability)
//! - PCI-to-PCI Bridge Architecture Specification, revision 1.0, chapter 3

use serde::{Deserialize, Serialize};

/// Port of the address register (32 bits)
pub const CONFIG_ADDRESS: u16 = 0xCF8;
/// First of the four data ports
pub const CONFIG_DATA: u16 = 0xCFC;

const ENABLE: u32 = 1 << 31;

/// Command register: answers at I/O and at memory addresses
pub const COMMAND_IO: u8 = 1;
pub const COMMAND_MEMORY: u8 = 2;
/// Command register: may use the memory of the machine
pub const COMMAND_MASTER: u8 = 4;

const COMMAND: usize = 0x04;
const STATUS: usize = 0x06;
const HEADER_TYPE: usize = 0x0E;
const BARS: usize = 0x10;
/// Number of the bus behind a bridge
const SECONDARY_BUS: usize = 0x19;
/// Expansion ROM base address
const ROM: usize = 0x30;
/// Where the list of capabilities begins
const CAPABILITIES: usize = 0x34;
/// In the lowest bits of a base address register: it has 64 bits.
const WIDE: u32 = 4;

/// What a base address register asks for
#[derive(Debug, Clone, Copy, PartialEq, Eq, serde::Serialize, serde::Deserialize)]
pub enum Region {
    /// Bytes of memory, a power of two; whether reading has no side effects
    Memory { size: u32, prefetchable: bool },
    /// The same, anywhere in 64 bits. It takes the next base address register too.
    Memory64 { size: u32, prefetchable: bool },
    /// I/O ports, a power of two
    Io { size: u32 },
}

/// Identity of a function
#[derive(Debug, Clone, Copy, serde::Serialize, serde::Deserialize)]
pub struct Identity {
    pub vendor: u16,
    pub device: u16,
    /// Class, subclass and programming interface
    pub class: u32,
    pub revision: u8,
}

/// The configuration space of a function of a device
#[derive(Debug, Clone, Serialize, Deserialize)]
pub struct Function {
    registers: Vec<u8>,
    /// Bits that software can change
    writable: Vec<u8>,
}

impl Function {
    pub fn new(identity: Identity) -> Self {
        let mut function = Self {
            registers: vec![0; 256],
            writable: vec![0; 256],
        };
        function.set(0x00, &identity.vendor.to_le_bytes());
        function.set(0x02, &identity.device.to_le_bytes());
        function.set(0x08, &(identity.class << 8).to_le_bytes());
        function.set(0x08, &[identity.revision]);
        // The interrupt line is a note from the BIOS to the operating system
        function.writable[0x3C] = 0xFF;
        function
    }

    /// One of several functions of the device
    pub fn multifunction(mut self) -> Self {
        self.registers[0x0E] |= 0x80;
        self
    }

    /// Room for the registers of PCI Express after the first 256
    pub fn extended(mut self) -> Self {
        self.registers.resize(4096, 0);
        self.writable.resize(4096, 0);
        self
    }

    /// Add a capability to the end of the list. `content` is what comes after its number
    /// and the link to the next. `register` is a multiple of 4, from 40h.
    pub fn with_capability(mut self, register: u8, id: u8, content: &[u8]) -> Self {
        let mut link = CAPABILITIES;
        while self.registers[link] != 0 {
            link = self.registers[link] as usize + 1;
        }
        self.registers[link] = register;
        self.registers[STATUS] |= 0x10;
        let at = register as usize;
        self.set(at, &[id, 0]);
        self.set(at + 2, content);
        self
    }

    /// Say that this is a device of PCI Express. It is a part of the board, and not behind
    /// a link, which software would want to know the speed of.
    pub fn with_express(self, register: u8) -> Self {
        const ID: u8 = 0x10;
        const PART_OF_THE_BOARD: u8 = 9 << 4;
        const VERSION: u8 = 2;
        let mut content = [0; 0x3A];
        content[0] = PART_OF_THE_BOARD | VERSION;
        // Device capabilities: errors are told as in revision 1.1 and later.
        content[3] = 0x80;
        let mut function = self.with_capability(register, ID, &content);
        // Device control: which errors to tell, and the sizes of transfers
        function.set_writable(register as usize + 8, &[0xFF, 0x7F]);
        function
    }

    /// A bridge to another bus. The function begins with the registers for that
    /// closed: no bus number, and windows that end before they begin.
    pub fn bridge(mut self) -> Self {
        self.registers[HEADER_TYPE] |= 0x01;
        self.writable[COMMAND] |= COMMAND_IO | COMMAND_MEMORY | COMMAND_MASTER;
        // Bus numbers: the primary one belongs to the device.
        self.set_writable(SECONDARY_BUS, &[0xFF, 0xFF, 0xF8]);
        // I/O ports, memory, and memory that can be read ahead: base and limit
        self.set(0x1C, &[0xF0, 0x00]);
        self.set_writable(0x1C, &[0xF0, 0xF0]);
        for window in [0x20, 0x24] {
            self.set(window, &[0xF0, 0xFF, 0x00, 0x00]);
            self.set_writable(window, &[0xF0, 0xFF, 0xF0, 0xFF]);
        }
        // Parity, SERR#, ISA and VGA
        self.set_writable(0x3E, &[0x0F]);
        self
    }

    fn is_bridge(&self) -> bool {
        self.registers[HEADER_TYPE] & 0x7F == 1
    }

    /// Add base address register `index`, which software finds the size of,
    /// and lets it turn the decoding on
    pub fn with_bar(mut self, index: usize, region: Region) -> Self {
        let (size, flags, command) = match region {
            Region::Memory { size, prefetchable } => {
                (size, (prefetchable as u32) << 3, COMMAND_MEMORY)
            }
            Region::Memory64 { size, prefetchable } => {
                let flags = (prefetchable as u32) << 3 | WIDE;
                (size, flags, COMMAND_MEMORY)
            }
            Region::Io { size } => (size, 1, COMMAND_IO),
        };
        let at = BARS + index * 4;
        if matches!(region, Region::Memory64 { .. }) {
            self.set_writable(at + 4, &[0xFF; 4]);
        }
        self.set(at, &flags.to_le_bytes());
        self.set_writable(at, &(!(size - 1)).to_le_bytes());
        self.writable[COMMAND] |= command;
        self
    }

    /// Add an expansion ROM. Its size is a power of two of at least 2 KB.
    pub fn with_rom(mut self, size: u32) -> Self {
        self.set_writable(ROM, &(!(size - 1) | 1).to_le_bytes());
        self
    }

    /// The address of the expansion ROM, if the function answers there
    pub fn rom(&self) -> Option<u32> {
        let v = self.read_dword(ROM as u8);
        let is_on = v & 1 != 0 && self.registers[COMMAND] & COMMAND_MEMORY != 0;
        is_on.then_some(v & !0x7FF)
    }

    /// Whether the device may use the memory of the machine by itself
    pub fn is_bus_master(&self) -> bool {
        self.registers[COMMAND] & COMMAND_MASTER != 0
    }

    /// The base address registers where the function answers now: number, whether
    /// they are ports, first address and size. None is at address 0.
    pub fn open_regions(&self) -> impl Iterator<Item = (usize, bool, u64, u32)> + '_ {
        let count = if self.is_bridge() { 2 } else { 6 };
        let is_wide = |index: usize| self.registers[BARS + index * 4] & 7 == WIDE as u8;
        (0..count).filter_map(move |index| {
            // The upper half of the one before
            if index > 0 && is_wide(index - 1) {
                return None;
            }
            let at = BARS + index * 4;
            let bits: [u8; 4] = std::array::from_fn(|i| self.writable[at + i]);
            let bits = u32::from_le_bytes(bits);
            let high = match is_wide(index) {
                true => self.read_dword((at + 4) as u8),
                false => 0,
            };
            let first = (high as u64) << 32 | self.bar(index)? as u64;
            if first == 0 || bits == 0 {
                return None;
            }
            let is_ports = self.registers[at] & 1 != 0;
            Some((index, is_ports, first, bits.wrapping_neg()))
        })
    }

    /// Set registers from the side of the device
    pub fn set(&mut self, register: usize, bytes: &[u8]) {
        self.registers[register..register + bytes.len()].copy_from_slice(bytes);
    }

    /// Choose the bits that software can change
    pub fn set_writable(&mut self, register: usize, bits: &[u8]) {
        self.writable[register..register + bits.len()].copy_from_slice(bits);
    }

    pub fn read(&self, register: u8) -> u8 {
        self.registers[register as usize]
    }

    /// A write by software
    pub fn write(&mut self, register: u8, v: u8) {
        let bits = self.writable[register as usize];
        let register = &mut self.registers[register as usize];
        *register = *register & !bits | v & bits;
    }

    pub fn read_dword(&self, register: u8) -> u32 {
        let at = register as usize & 0xFC;
        u32::from_le_bytes(std::array::from_fn(|i| self.registers[at + i]))
    }

    /// Registers from any of the 4096 of PCI Express. There are ones where the function has
    /// none.
    pub fn read_express(&self, register: u16, data: &mut [u8]) {
        for (at, byte) in (register as usize..).zip(data) {
            *byte = self.registers.get(at).copied().unwrap_or(0xFF);
        }
    }

    /// A write by software to them
    pub fn write_express(&mut self, register: u16, data: &[u8]) {
        for (at, v) in (register as usize..).zip(data) {
            if let Some(register) = self.registers.get_mut(at) {
                let bits = self.writable[at];
                *register = *register & !bits | v & bits;
            }
        }
    }

    /// The address in base address register `index`, if the function answers
    /// there. Of one with 64 bits it is the lower half.
    pub fn bar(&self, index: usize) -> Option<u32> {
        let v = self.read_dword((BARS + index * 4) as u8);
        let (enable, flags) = if v & 1 != 0 {
            (COMMAND_IO, 3)
        } else {
            (COMMAND_MEMORY, 0xF)
        };
        (self.registers[COMMAND] & enable != 0).then_some(v & !flags)
    }
}

/// Number of a function on the bus: device in the upper five bits
pub const fn function_number(device: u8, function: u8) -> u8 {
    device << 3 | function
}

/// Bus 0, what is behind its bridges, and the ports for the configuration spaces
#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub struct PciBus {
    address: u32,
    functions: Vec<(u8, Function)>,
    /// Functions behind a bridge: the number of the bridge, and theirs
    #[serde(default)]
    behind: Vec<(u8, u8, Function)>,
}

impl PciBus {
    /// A bus with functions, by [`function_number`]
    pub fn new(functions: Vec<(u8, Function)>) -> Self {
        Self {
            address: 0,
            functions,
            behind: Vec::new(),
        }
    }

    /// Put a function on the bus behind the bridge that is function `bridge` of
    /// bus 0.
    pub fn add_behind(&mut self, bridge: u8, number: u8, function: Function) {
        self.behind.push((bridge, number, function));
    }

    /// Put a function on bus 0.
    pub fn add(&mut self, number: u8, function: Function) {
        self.functions.push((number, function));
    }

    /// The number that software gave the bus behind a bridge, if it did
    fn bus_behind(&self, bridge: u8) -> Option<u8> {
        let bridge = self.function(bridge).filter(|f| f.is_bridge())?;
        Some(bridge.read(SECONDARY_BUS as u8)).filter(|bus| *bus != 0)
    }

    /// The number of the last bus
    pub fn last_bus(&self) -> u8 {
        let bridges = self.functions.iter();
        let buses = bridges.filter_map(|(number, _)| self.bus_behind(*number));
        buses.max().unwrap_or(0)
    }

    /// The functions of all buses that have a number, with the bus
    pub fn all_functions(&self) -> impl Iterator<Item = (u8, u8, &Function)> {
        let behind = self.behind.iter().filter_map(|(bridge, number, f)| {
            let bus = self.bus_behind(*bridge)?;
            Some((bus, *number, f))
        });
        self.functions()
            .map(|(number, f)| (0, number, f))
            .chain(behind)
    }

    /// Where a function behind a bridge is in the list
    fn behind_at(&self, bus: u8, function: u8) -> Option<usize> {
        self.behind.iter().position(|(bridge, number, _)| {
            *number == function && self.bus_behind(*bridge) == Some(bus)
        })
    }

    pub fn functions(&self) -> impl Iterator<Item = (u8, &Function)> {
        self.functions.iter().map(|(number, f)| (*number, f))
    }

    pub fn function(&self, number: u8) -> Option<&Function> {
        self.functions
            .iter()
            .find_map(|(n, f)| (*n == number).then_some(f))
    }

    pub fn function_mut(&mut self, number: u8) -> Option<&mut Function> {
        self.functions
            .iter_mut()
            .find_map(|(n, f)| (*n == number).then_some(f))
    }

    /// A function by the number of its bus
    pub fn function_on(&self, bus: u8, number: u8) -> Option<&Function> {
        match bus {
            0 => self.function(number),
            _ => self.behind_at(bus, number).map(|at| &self.behind[at].2),
        }
    }

    pub fn function_on_mut(&mut self, bus: u8, number: u8) -> Option<&mut Function> {
        match bus {
            0 => self.function_mut(number),
            _ => self.behind_at(bus, number).map(|at| &mut self.behind[at].2),
        }
    }

    /// Read a register; all ones if there is nothing
    pub fn read_config(&self, bus: u8, function: u8, register: u8) -> u8 {
        let function = self.function_on(bus, function);
        function.map_or(0xFF, |f| f.read(register))
    }

    pub fn write_config(&mut self, bus: u8, function: u8, register: u8, v: u8) {
        if let Some(function) = self.function_on_mut(bus, function) {
            function.write(register, v);
        }
    }

    /// Bus, function and register in the memory of PCI Express, which has 4096 bytes for
    /// each function
    pub fn express_address(offset: u32) -> (u8, u8, u16) {
        let (bus, function) = ((offset >> 20) as u8, (offset >> 12) as u8);
        (bus, function, offset as u16 & 0xFFF)
    }

    /// Read from that memory. The data is in one function.
    pub fn read_express(&self, offset: u32, data: &mut [u8]) {
        let (bus, function, register) = Self::express_address(offset);
        match self.function_on(bus, function) {
            Some(function) => function.read_express(register, data),
            None => data.fill(0xFF),
        }
    }

    pub fn write_express(&mut self, offset: u32, data: &[u8]) {
        let (bus, function, register) = Self::express_address(offset);
        if let Some(function) = self.function_on_mut(bus, function) {
            function.write_express(register, data);
        }
    }

    /// The address register, which only 32-bit accesses reach
    pub fn address(&self) -> u32 {
        self.address
    }

    pub fn set_address(&mut self, v: u32) {
        self.address = v & 0x80FF_FFFC;
    }

    /// Bus, function and register at one of the data ports
    fn target(&self, port: u16) -> Option<(u8, u8, u8)> {
        let [register, function, bus, _] = self.address.to_le_bytes();
        (self.address & ENABLE != 0).then_some((bus, function, register | port as u8 & 3))
    }

    /// Read a byte from [`CONFIG_DATA`] or the ports after it
    pub fn read_data(&self, port: u16) -> u8 {
        self.target(port).map_or(0xFF, |(bus, function, register)| {
            self.read_config(bus, function, register)
        })
    }

    pub fn write_data(&mut self, port: u16, v: u8) {
        if let Some((bus, function, register)) = self.target(port) {
            self.write_config(bus, function, register, v);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn bus() -> PciBus {
        let identity = Identity {
            vendor: 0x1013,
            device: 0x00B8,
            class: 0x03_0000,
            revision: 2,
        };
        let display = Function::new(identity).with_bar(
            0,
            Region::Memory {
                size: 16 << 20,
                prefetchable: true,
            },
        );
        PciBus::new(vec![(function_number(2, 0), display)])
    }

    fn read(bus: &mut PciBus, address: u32) -> u32 {
        bus.set_address(address);
        u32::from_le_bytes([0, 1, 2, 3].map(|i| bus.read_data(CONFIG_DATA + i)))
    }

    fn write(bus: &mut PciBus, address: u32, v: u32) {
        bus.set_address(address);
        for (i, byte) in v.to_le_bytes().into_iter().enumerate() {
            bus.write_data(CONFIG_DATA + i as u16, byte);
        }
    }

    #[test]
    fn devices_are_found() {
        let mut bus = bus();
        assert_eq!(read(&mut bus, 0x8000_1000), 0x00B8_1013);
        assert_eq!(read(&mut bus, 0x8000_1008), 0x0300_0002);
        // Another device, function and bus, and with the enable bit off
        for address in [0x8000_0000, 0x8000_1100, 0x8001_1000, 0x1000] {
            assert_eq!(read(&mut bus, address), !0, "{address:X}");
        }
    }

    #[test]
    fn a_bridge_leads_to_another_bus() {
        let mut bus = bus();
        let intel = |device, class| Identity {
            vendor: 0x8086,
            device,
            class,
            revision: 2,
        };
        let number = function_number(1, 0);
        let bridge = Function::new(intel(0x7191, 0x06_0400)).bridge();
        bus.functions.push((number, bridge));
        let card = Function::new(intel(0x1234, 0x03_0000)).with_bar(
            0,
            Region::Memory {
                size: 1 << 20,
                prefetchable: false,
            },
        );
        bus.add_behind(number, function_number(0, 0), card);
        // Nothing gets there before the bridge has a number for it.
        assert_eq!((bus.last_bus(), bus.all_functions().count()), (0, 2));
        assert_eq!(read(&mut bus, 0x8001_0000), !0);
        assert_eq!(read(&mut bus, 0x8000_0818), 0);
        write(&mut bus, 0x8000_0818, 0x0002_0205);
        assert_eq!(read(&mut bus, 0x8000_0818), 0x0002_0200);
        assert_eq!(bus.last_bus(), 2);
        assert_eq!(read(&mut bus, 0x8002_0000), 0x1234_8086);
        write(&mut bus, 0x8002_0010, !0);
        assert_eq!(read(&mut bus, 0x8002_0010), 0xFFF0_0000);
        // Not on the bus in between, not another device, and bus 0 stays.
        assert_eq!(read(&mut bus, 0x8001_0000), !0);
        assert_eq!(read(&mut bus, 0x8002_0800), !0);
        assert_eq!(read(&mut bus, 0x8000_1000), 0x00B8_1013);
        let found: Vec<_> = bus.all_functions().map(|(b, n, _)| (b, n)).collect();
        assert_eq!(found, [(0, 0x10), (0, 0x08), (2, 0)]);
        // Closed windows
        assert_eq!(read(&mut bus, 0x8000_081C) as u16, 0x00F0);
        assert_eq!(read(&mut bus, 0x8000_0820), 0x0000_FFF0);
    }

    #[test]
    fn express_has_more_registers() {
        let mut bus = bus();
        let mut function = bus.functions.remove(0).1.extended().with_express(0x40);
        function = function.with_capability(0x80, 0x11, &[7, 0]);
        function.set(0x100, &[1, 2, 3, 4]);
        function.set_writable(0x101, &[0xF0]);
        bus.add(function_number(3, 1), function);
        let read = |bus: &PciBus, offset| {
            let mut data = [0; 4];
            bus.read_express(offset, &mut data);
            u32::from_le_bytes(data)
        };
        assert_eq!(read(&bus, 0x1_9000), 0x00B8_1013);
        assert_eq!(read(&bus, 0x1_9100), 0x0403_0201);
        bus.write_express(0x1_9100, &[0xFF; 4]);
        assert_eq!(read(&bus, 0x1_9100), 0x0403_F201);
        assert_eq!(read(&bus, 0x1_8000), !0, "no such function");
        assert_eq!(read(&bus, 0x11_9000), !0, "no such bus");
        // The list: status, the first, the next and the end
        assert_eq!(read(&bus, 0x1_9004) >> 16, 0x10);
        assert_eq!(read(&bus, 0x1_9034), 0x40);
        assert_eq!(read(&bus, 0x1_9040), 0x0092_8010);
        assert_eq!(read(&bus, 0x1_9080), 0x0007_0011);
        // A function without them
        let old = Function::new(Identity {
            vendor: 1,
            device: 2,
            class: 0,
            revision: 0,
        });
        bus.add(0, old);
        assert_eq!((read(&bus, 0), read(&bus, 0x100)), (0x0002_0001, !0));
    }

    #[test]
    fn a_base_address_can_have_64_bits() {
        let mut bus = bus();
        let (size, number) = (0x4000, function_number(4, 0));
        let wide = Region::Memory64 {
            size,
            prefetchable: false,
        };
        let function = bus.functions.remove(0).1;
        let function = function
            .with_bar(0, wide)
            .with_bar(2, Region::Io { size: 16 });
        bus.add(number, function);
        for (address, size) in [(0x8000_2010, 0xFFFF_C004), (0x8000_2014, !0)] {
            write(&mut bus, address, !0);
            assert_eq!(read(&mut bus, address), size);
        }
        write(&mut bus, 0x8000_2010, 0xE000_0000);
        write(&mut bus, 0x8000_2014, 0x12);
        write(&mut bus, 0x8000_2018, 0xC000);
        write(&mut bus, 0x8000_2004, 3);
        let regions: Vec<_> = bus.function(number).unwrap().open_regions().collect();
        let expected = [(0, false, 0x12_E000_0000, size), (2, true, 0xC000, 16)];
        assert_eq!(regions, expected);
    }

    #[test]
    fn base_address_tells_its_size() {
        let mut bus = bus();
        write(&mut bus, 0x8000_1010, !0);
        assert_eq!(read(&mut bus, 0x8000_1010), 0xFF00_0008);
        write(&mut bus, 0x8000_1010, 0xE000_0000);
        let number = function_number(2, 0);
        assert_eq!(bus.function(number).unwrap().bar(0), None);
        write(&mut bus, 0x8000_1004, !0);
        assert_eq!(read(&mut bus, 0x8000_1004), COMMAND_MEMORY as u32);
        assert_eq!(bus.function(number).unwrap().bar(0), Some(0xE000_0000));
        // The identity does not change
        write(&mut bus, 0x8000_1000, 0);
        assert_eq!(read(&mut bus, 0x8000_1000), 0x00B8_1013);
    }
}

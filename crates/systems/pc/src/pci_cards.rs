//! The PCI devices of the machine that are behind the general interface of
//! [`emu_core::pci_device`]: where they answer, their interrupts and their way to the
//! memory
//!
//! [`PcBus`] asks most display adapters and the 3D card directly, since every access to
//! their memory counts. Only the interrupt of the GeForce joins those of the others
//! here, and it gets the RAM as [`DeviceMemory`] too.

use crate::bus::{PcBus, EXTENDED_RAM};
use crate::network::NetworkCardType;
use emu_core::cpu_8086::Memory8086;
use emu_core::pci_device::{DeviceMemory, Master, PciDevice, Windows};

/// A device by its place in the machine
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub enum Card {
    /// The display adapter, if it is a Voodoo3
    Display,
    Ide,
    Network,
    FastNetwork,
    Sound,
    Usb,
    #[cfg(test)]
    Test(usize),
}

/// The interrupts of the motherboard, which no slot can have: IRQ 0, 1, 2, 8 and 13
const BOARD_IRQS: u16 = 0x2107;

/// A device for tests, with its bus and function
#[cfg(test)]
pub(crate) struct TestSlot {
    pub bus: u8,
    pub function: u8,
    pub device: Option<Box<dyn PciDevice>>,
}

impl PcBus {
    /// The devices with their bus and function
    fn cards(&self) -> impl Iterator<Item = (u8, u8, Card)> {
        let places = self.places();
        let has_pci = self.pci.is_some();
        let has_ide = has_pci && self.hardware().ide_dma;
        let is_pci = self.network().card == NetworkCardType::Rtl8029;
        let has_network = has_pci && is_pci && self.network_card.is_some();
        let has_fast = has_pci && self.fast_network_card.is_some();
        let has_sound = has_pci && self.pci_sound.is_some();
        let usb = places.usb.filter(|_| has_pci && self.usb.is_some());
        let has_display = has_pci && self.has_voodoo3();
        let cards = [
            has_display.then_some((0, places.display, Card::Display)),
            has_ide.then_some((0, places.ide, Card::Ide)),
            has_network.then_some((0, places.network, Card::Network)),
            has_fast.then_some((0, places.network, Card::FastNetwork)),
            has_sound.then_some((0, places.sound, Card::Sound)),
            usb.map(|number| (0, number, Card::Usb)),
        ];
        let cards = cards.into_iter().flatten();
        #[cfg(test)]
        let cards = {
            let slots = self.test_cards.iter().enumerate();
            let slots = slots.map(|(i, slot)| (slot.bus, slot.function, Card::Test(i)));
            cards.chain(slots.collect::<Vec<_>>())
        };
        cards
    }

    fn card(&self, card: Card) -> Option<&dyn PciDevice> {
        match card {
            Card::Display => Some(&self.vga),
            Card::Ide => Some(&self.ide),
            Card::Network => self.network_card.as_deref().map(|card| card as _),
            Card::FastNetwork => self.fast_network_card.as_deref().map(|card| card as _),
            Card::Sound => self.pci_sound.as_deref().map(|card| card as _),
            Card::Usb => self.usb.as_deref().map(|card| card as _),
            #[cfg(test)]
            Card::Test(i) => self.test_cards[i].device.as_deref().map(|card| card as _),
        }
    }

    fn place_of(&self, card: Card) -> Option<(u8, u8)> {
        let mut cards = self.cards();
        cards.find_map(|(bus, number, other)| (other == card).then_some((bus, number)))
    }

    /// Let a device do something, with the memory if it may use it. It is out of the
    /// machine meanwhile, so it cannot reach itself.
    fn with_card<R>(
        &mut self,
        card: Card,
        call: impl FnOnce(&mut dyn PciDevice, Master) -> R,
    ) -> Option<R> {
        let (bus, number) = self.place_of(card)?;
        let function = self.pci.as_ref()?.function_on(bus, number)?;
        let is_master = function.is_bus_master();
        match card {
            // It does not use the memory by itself.
            Card::Display => Some(call(&mut self.vga, None)),
            Card::Ide => {
                let mut ide = std::mem::take(&mut self.ide);
                let result = call(&mut ide, is_master.then_some(&mut *self as _));
                self.ide = ide;
                Some(result)
            }
            Card::Network => {
                let mut device = self.network_card.take()?;
                let result = call(&mut *device, is_master.then_some(&mut *self as _));
                self.network_card = Some(device);
                Some(result)
            }
            Card::FastNetwork => {
                let mut device = self.fast_network_card.take()?;
                let result = call(&mut *device, is_master.then_some(&mut *self as _));
                self.fast_network_card = Some(device);
                Some(result)
            }
            Card::Sound => {
                let mut device = self.pci_sound.take()?;
                let result = call(&mut *device, is_master.then_some(&mut *self as _));
                self.pci_sound = Some(device);
                Some(result)
            }
            Card::Usb => {
                let mut device = self.usb.take()?;
                let result = call(&mut *device, is_master.then_some(&mut *self as _));
                self.usb = Some(device);
                Some(result)
            }
            #[cfg(test)]
            Card::Test(i) => {
                let mut device = self.test_cards[i].device.take()?;
                let result = call(&mut *device, is_master.then_some(&mut *self as _));
                self.test_cards[i].device = Some(device);
                Some(result)
            }
        }
    }

    /// Find out where the devices answer now.
    pub(crate) fn find_cards(&mut self) {
        let pci = self.pci.as_ref();
        self.pci_windows = pci.map_or_else(Windows::default, |pci| Windows::new(pci, self.cards()));
    }

    /// Software has written to the configuration space
    pub(crate) fn configure_cards(&mut self) {
        self.find_cards();
        for (bus, number, card) in self.cards() {
            let function = self
                .pci
                .as_ref()
                .and_then(|pci| pci.function_on(bus, number));
            if let Some(function) = function.cloned() {
                self.with_card(card, |device, _| device.configured(&function));
            }
        }
    }

    /// Software is about to read the configuration space
    pub(crate) fn refresh_cards(&mut self) {
        let cards: Vec<_> = self.cards().collect();
        let Some(mut pci) = self.pci.take() else {
            return;
        };
        for (bus, number, card) in cards {
            let function = pci.function_on_mut(bus, number);
            if let (Some(device), Some(function)) = (self.card(card), function) {
                device.refresh(function);
            }
        }
        self.pci = Some(pci);
    }

    /// Read ports that belong to one of the devices.
    pub(crate) fn read_card_ports<const N: usize>(&mut self, port: u16) -> Option<[u8; N]> {
        let (card, region, offset) = self.pci_windows.at_port(port, N)?;
        self.port_access();
        let mut data = [0xFF; N];
        self.with_card(card, |device, _| {
            device.read_ports(region, offset, &mut data)
        });
        self.update_irq_lines();
        Some(data)
    }

    /// Whether the ports belong to one of the devices
    pub(crate) fn write_card_ports(&mut self, port: u16, data: &[u8]) -> bool {
        let Some((card, region, offset)) = self.pci_windows.at_port(port, data.len()) else {
            return false;
        };
        self.port_access();
        self.with_card(card, |device, memory| {
            device.write_ports(region, offset, data, memory)
        });
        self.update_irq_lines();
        true
    }

    /// Read a byte of the memory of a device, where there is no RAM.
    pub(crate) fn read_card_memory(&self, address: u32) -> Option<u8> {
        let (card, region, offset) = self.pci_windows.at_memory(address, 1)?;
        let mut data = [0xFF];
        self.card(card)?.read_region(region, offset, &mut data);
        Some(data[0])
    }

    /// Whether the address belongs to a device
    pub(crate) fn write_card_memory(&mut self, address: u32, v: u8) -> bool {
        let Some((card, region, offset)) = self.pci_windows.at_memory(address, 1) else {
            return false;
        };
        self.with_card(card, |device, memory| {
            device.write_region(region, offset, &[v], memory)
        });
        self.update_irq_lines();
        true
    }

    /// Let the time that has passed reach the devices.
    pub(crate) fn advance_cards(&mut self, ns: u64) {
        if self.pci.is_none() {
            return;
        }
        let cards: [Option<Card>; 6] = {
            let mut cards = self.cards().map(|(_, _, card)| card);
            std::array::from_fn(|_| cards.next())
        };
        for card in cards.into_iter().flatten() {
            // Every access to a port comes here, and the drives are idle most often. The
            // display adapter has its time already.
            if card != Card::Display && (card != Card::Ide || self.ide.has_work()) {
                self.with_card(card, |device, memory| device.advance(ns, memory));
            }
        }
    }

    /// The lines of the interrupt controllers that devices hold up now, as a set of
    /// bits. The ISA bridge joins the pins of the slots to them.
    pub(crate) fn pci_lines(&self) -> u16 {
        let Some(pci) = &self.pci else {
            return 0;
        };
        let mut lines = 0;
        let display = (0, self.places().display, self.vga.nv_interrupt() as u8);
        let cards = self.cards().map(|(bus, number, card)| {
            let pins = self.card(card).map_or(0, |device| device.interrupts());
            (bus, number, pins)
        });
        for (bus, number, pins) in cards.chain([display]) {
            for pin in (0..4).filter(|pin| pins & 1 << pin != 0) {
                if let Some(line) = crate::pci::irq_of(pci, self.places(), bus, number, pin) {
                    lines |= 1 << line;
                }
            }
        }
        lines & !BOARD_IRQS
    }

    /// Where the bytes from a physical address are in the RAM, if they are all there
    fn ram_offset(&self, address: u64, length: usize) -> Option<usize> {
        let end = address.checked_add(length as u64)?;
        let (offset, end, limit) = if end <= 0xA_0000 {
            (address, end, self.conventional_size)
        } else {
            let above = |address: u64| Some(address.checked_sub(0x10_0000)? + EXTENDED_RAM as u64);
            (above(address)?, above(end)?, self.ram().len())
        };
        (end <= limit as u64).then_some(offset as usize)
    }
}

/// The gate of address line 20 is between the processor and the memory, so it does not
/// change what devices see.
impl DeviceMemory for PcBus {
    fn read_memory(&mut self, address: u64, data: &mut [u8]) {
        if let Some(offset) = self.ram_offset(address, data.len()) {
            data.copy_from_slice(&self.ram()[offset..offset + data.len()]);
            return;
        }
        for (address, byte) in (address..).zip(data) {
            let address = u32::try_from(address);
            *byte = address.map_or(0xFF, |address| self.read_physical(address, false));
        }
    }

    fn write_memory(&mut self, address: u64, data: &[u8]) {
        if let Some(offset) = self.ram_offset(address, data.len()) {
            self.write_ram(offset, data);
            return;
        }
        for (address, byte) in (address..).zip(data) {
            if let Ok(address) = u32::try_from(address) {
                self.write_physical(address, *byte);
            }
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::PcSystem;
    use emu_core::pci::{function_number, Function, Identity, Region};
    use emu_core::System;

    /// A device whose first port sets its interrupt pins. Each write to the port at 4
    /// makes it write `data` to the memory at `address`. It has memory of its own too.
    struct TestCard {
        pins: u8,
        address: u64,
        data: Vec<u8>,
        memory: [u8; 256],
    }

    impl PciDevice for TestCard {
        fn read_ports(&mut self, _: usize, offset: u32, data: &mut [u8]) {
            data.fill(0);
            if offset == 0 {
                data[0] = self.pins;
            }
        }

        fn write_ports(&mut self, _: usize, offset: u32, data: &[u8], memory: Master) {
            match (offset, memory) {
                (0, _) => self.pins = data[0],
                (4, Some(memory)) => memory.write_memory(self.address, &self.data),
                _ => {}
            }
        }

        fn read_region(&self, _: usize, offset: u32, data: &mut [u8]) {
            let at = offset as usize % 256;
            data.copy_from_slice(&self.memory[at..at + data.len()]);
        }

        fn write_region(&mut self, _: usize, offset: u32, data: &[u8], _: Master) {
            let at = offset as usize % 256;
            self.memory[at..at + data.len()].copy_from_slice(data);
        }

        fn refresh(&self, function: &mut Function) {
            function.set(0x40, &[self.pins]);
        }

        fn interrupts(&self) -> u8 {
            self.pins
        }
    }

    /// Put a card in that has ports from `port` and memory from `memory`.
    fn insert(sys: &mut PcSystem, device: u8, port: u32, memory: u32, card: TestCard) {
        let identity = Identity {
            vendor: 0x1234,
            device: 0x5678,
            class: 0x04_0100,
            revision: 0,
        };
        let region = Region::Memory {
            size: 0x1000,
            prefetchable: false,
        };
        let mut function = Function::new(identity)
            .with_bar(0, Region::Io { size: 16 })
            .with_bar(1, region);
        function.set_writable(0x04, &[0x07]);
        function.set(0x04, &[0x07]);
        function.set(0x10, &(port | 1).to_le_bytes());
        function.set(0x14, &memory.to_le_bytes());
        let number = function_number(device, 0);
        let bus = sys.cpu.bus_mut();
        bus.pci.as_mut().unwrap().add(number, function);
        bus.test_cards.push(TestSlot {
            bus: 0,
            function: number,
            device: Some(Box::new(card)),
        });
        bus.pci_configured();
    }

    fn card() -> TestCard {
        TestCard {
            pins: 0,
            address: 0,
            data: Vec::new(),
            memory: [0; 256],
        }
    }

    fn machine() -> PcSystem {
        let mut sys = PcSystem::new();
        sys.set_machine_option("machine_type", "PciPentium")
            .unwrap();
        sys
    }

    fn write_config(bus: &mut PcBus, function: u8, register: u8, value: u8) {
        let address = 0x8000_0000 | (function as u32) << 8 | (register & 0xFC) as u32;
        bus.io_write_dword(0xCF8, address);
        bus.io_write(0xCFC + (register & 3) as u16, value);
    }

    /// The request of IRQ 11
    fn requested(bus: &mut PcBus) -> bool {
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0) & 0x08 != 0
    }

    #[test]
    fn devices_share_an_interrupt() {
        let mut sys = machine();
        // Pin B of one slot and pin A of the next are the same line.
        insert(&mut sys, 9, 0xD000, 0xE800_0000, card());
        insert(&mut sys, 10, 0xD100, 0xE900_0000, card());
        let bus = sys.cpu.bus_mut();
        let isa = bus.places().isa_bridge;
        write_config(bus, isa, 0x62, 11);
        // Both interrupt controllers with nothing masked, and IRQ 11 level triggered
        for (port, value) in [(0x20, 0x11), (0x21, 0x08), (0x21, 0x04), (0x21, 0x01)] {
            bus.io_write(port, value);
            bus.io_write(port + 0x80, if value == 0x04 { 0x02 } else { value | 0x60 });
        }
        bus.io_write(0x21, 0x00);
        bus.io_write(0xA1, 0x00);
        bus.io_write(0x4D1, 0x08);
        assert!(!requested(bus));

        bus.io_write(0xD000, 0b0010);
        bus.io_write(0xD100, 0b0001);
        assert_eq!(bus.pci_lines(), 1 << 11);
        assert_eq!(bus.pic.acknowledge(), 0x68 + 3);
        // The handler of the first device ends, and the second still asks.
        bus.io_write(0xD000, 0);
        bus.io_write(0xA0, 0x20);
        bus.io_write(0x20, 0x20);
        assert!(requested(bus) && bus.pic.interrupt_pending());
        assert_eq!(bus.pic.acknowledge(), 0x68 + 3);
        bus.io_write(0xD100, 0);
        bus.io_write(0xA0, 0x20);
        bus.io_write(0x20, 0x20);
        assert!(!requested(bus) && !bus.pic.interrupt_pending());

        // Another pin is another line, and an unconnected one leads nowhere.
        bus.io_write(0xD000, 0b0001);
        assert_eq!(bus.pci_lines(), 0);
        write_config(bus, isa, 0x61, 9);
        assert_eq!(bus.pci_lines(), 1 << 9);
        // The lines of the motherboard are not for devices.
        write_config(bus, isa, 0x61, 8);
        assert_eq!(bus.pci_lines(), 0);
    }

    #[test]
    fn a_device_has_ports_memory_and_changing_registers() {
        let mut sys = machine();
        insert(&mut sys, 11, 0xD000, 0xE800_0000, card());
        let bus = sys.cpu.bus_mut();
        let number = function_number(11, 0);
        bus.io_write_word(0xD000, 0x1204);
        assert_eq!(bus.io_read_dword(0xD000), 4);
        assert_eq!(bus.io_read(0xD001), 0);
        bus.io_write_dword(0xCF8, 0x8000_0040 | (number as u32) << 8);
        assert_eq!(bus.io_read(0xCFC), 4, "the register follows the device");

        Memory8086::write(bus, 0xE800_0010, 0x5A);
        assert_eq!(Memory8086::read(bus, 0xE800_0010), 0x5A);
        // It moves, and is turned off.
        write_config(bus, number, 0x15, 0x20);
        assert_eq!(Memory8086::read(bus, 0xE800_0010), 0xFF);
        assert_eq!(Memory8086::read(bus, 0xE800_2010), 0x5A);
        write_config(bus, number, 0x04, 0);
        assert_eq!(Memory8086::read(bus, 0xE800_2010), 0xFF);
        assert_eq!(bus.io_read(0xD000), 0xFF);
    }

    #[test]
    fn a_device_uses_the_memory_if_it_may() {
        let mut sys = machine();
        sys.set_machine_option("memory_kb", "8192").unwrap();
        let writer = TestCard {
            address: 0x10_0FFE,
            data: vec![1, 2, 3, 4],
            ..card()
        };
        insert(&mut sys, 11, 0xD000, 0xE800_0000, writer);
        let bus = sys.cpu.bus_mut();
        let number = function_number(11, 0);
        let read = |bus: &mut PcBus, address| {
            let mut data = [0; 4];
            bus.read_memory(address, &mut data);
            data
        };
        write_config(bus, number, 0x04, 0x03);
        bus.io_write(0xD004, 0);
        assert_eq!(read(bus, 0x10_0FFE), [0; 4]);
        write_config(bus, number, 0x04, 0x07);
        // The gate of line 20 is the business of the processor.
        bus.io_write(0x92, 0x00);
        bus.io_write(0xD004, 0);
        assert_eq!(read(bus, 0x10_0FFE), [1, 2, 3, 4]);
        assert_eq!(read(bus, 0x00_0FFE), [0; 4]);
        // Over the end of the memory, and above 4 GB, where there is nothing
        let end = 0x10_0000 + (bus.ram().len() - EXTENDED_RAM) as u64;
        assert_eq!(read(bus, end - 2), [0, 0, 0xFF, 0xFF]);
        assert_eq!(read(bus, 1 << 32), [0xFF; 4]);
        // To the display memory in text mode
        bus.write_memory(0xB_8000, b"H\x07i\x07");
        assert_eq!(read(bus, 0xB_8000), *b"H\x07i\x07");
    }

    /// The processor has run a loop so often that it is recompiled, when a device
    /// changes an instruction in it.
    #[test]
    fn a_device_writes_over_running_code() {
        let mut sys = machine();
        #[rustfmt::skip]
        let program = [
            0x6A, 0x00, 0x1F,                   // push 0; pop ds
            0x80, 0x3E, 0x04, 0x05, 0x00,       // wait: cmp byte [504h], 0
            0x74, 0xF9,                         // je wait
            0x31, 0xDB,                         // xor bx, bx
            0xBA, 0x04, 0xD0,                   // mov dx, D004h
            0xBD, 0x02, 0x00,                   // mov bp, 2
            0xB9, 0x00, 0x40,                   // again: mov cx, 4000h
            0x43,                               // count: inc bx, which becomes dec bx
            0x90,                               // nop
            0xE2, 0xFC,                         // loop count
            0xEE,                               // out dx, al
            0x4D,                               // dec bp
            0x75, 0xF5,                         // jnz again
            0x89, 0x1E, 0x00, 0x05,             // mov [500h], bx
            0xC6, 0x06, 0x05, 0x05, 0x01,       // mov byte [505h], 1
            0xEB, 0xFE,                         // jmp $
        ];
        let count = 0x7C00 + program.iter().position(|b| *b == 0x43).unwrap() as u64;
        let mut floppy = vec![0; 1_474_560];
        floppy[..program.len()].copy_from_slice(&program);
        floppy[510..512].copy_from_slice(&[0x55, 0xAA]);
        sys.mount("FloppyA", &floppy).unwrap();
        sys.boot_delay_frames = 1;
        let frames = |sys: &mut PcSystem| (0..60).for_each(|_| drop(sys.step_frame().unwrap()));
        Memory8086::write(sys.cpu.bus_mut(), 0x504, 0);
        frames(&mut sys);
        let writer = TestCard {
            address: count,
            data: vec![0x4B],
            ..card()
        };
        insert(&mut sys, 11, 0xD000, 0xE800_0000, writer);
        let bus = sys.cpu.bus_mut();
        assert_eq!(Memory8086::read(bus, 0x7C00), 0x6A, "started");
        Memory8086::write(bus, 0x505, 0);
        Memory8086::write(bus, 0x504, 1);
        frames(&mut sys);
        let result = [0x505, 0x500, 0x501].map(|at| Memory8086::read(sys.cpu.bus(), at));
        assert_eq!(
            result,
            [1, 0, 0],
            "up in the first round, down in the second"
        );
    }
}

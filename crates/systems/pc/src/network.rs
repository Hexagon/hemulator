//! The network card of the PC and what its cable is plugged into
//!
//! An NE2000 compatible card on the ISA bus at ports 300h-31Fh with IRQ 10,
//! which is what its drivers try first or can be told, or a Realtek RTL8029AS
//! on the PCI bus, which has the same chip behind a PCI function: the BIOS
//! gives it ports and an interrupt, and the system can move both. The third is a
//! Realtek RTL8139 for PCI, which is faster and moves its data itself. The card is
//! an option: a machine without it has nothing at these ports and nothing on
//! the interrupt lines, as before the card existed.
//!
//! The cable goes to a router with address translation inside this program
//! (`emu_nat::Router`), to a network of the host (`emu_bridge`), or nowhere. The
//! router needs no rights or drivers on the host, the bridge does.

use crate::bus::PcBus;
use emu_core::ne2000::Ne2000;
use emu_core::net::{MacAddress, NetworkLink, Unplugged};
use emu_core::options::OptionValue;
use emu_core::rtl8139::Rtl8139;
use emu_nat::{Router, SharedAccess};

/// The ports of the card
pub const PORTS: std::ops::Range<u16> = 0x300..0x320;
/// Its interrupt line
pub const IRQ: u8 = 10;

/// The network card. The names of the variants are stored in projects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NetworkCardType {
    #[default]
    None,
    /// NE2000 compatible, ISA
    Ne2000,
    /// Realtek RTL8029AS, PCI
    Rtl8029,
    /// Realtek RTL8139, PCI, 100 Mbit/s
    Rtl8139,
}

impl OptionValue for NetworkCardType {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::Ne2000, Self::Rtl8029, Self::Rtl8139]
    }

    fn label(self) -> String {
        match self {
            Self::None => "None",
            Self::Ne2000 => "NE2000 compatible (ISA, port 300h, IRQ 10)",
            Self::Rtl8029 => "Realtek RTL8029AS (PCI)",
            Self::Rtl8139 => "Realtek RTL8139 (PCI, 100 Mbit/s)",
        }
        .into()
    }
}

/// What the cable of the network card is plugged into. The names of the
/// variants are stored in projects.
#[derive(Debug, Clone, Copy, PartialEq, Eq, Default, serde::Serialize, serde::Deserialize)]
pub enum NetworkType {
    /// No cable
    None,
    /// A router with address translation in this program
    #[default]
    Nat,
    /// A network of the host, where the machine is a computer of its own
    Bridge,
}

impl OptionValue for NetworkType {
    fn choices() -> Vec<Self> {
        vec![Self::None, Self::Nat, Self::Bridge]
    }

    fn label(self) -> String {
        match self {
            Self::None => "Not connected",
            Self::Nat => "Internet through this computer (NAT)",
            Self::Bridge => "Straight to your local network (bridge)",
        }
        .into()
    }
}

/// The settings of the network, which stay when the machine is rebuilt
#[derive(Debug, Clone, Default)]
pub struct NetworkSettings {
    pub card: NetworkCardType,
    pub connection: NetworkType,
    /// Whether the guest reaches this computer and its local network
    pub access: SharedAccess,
    /// The address of the card. It is made when the first card is put in, and
    /// stays the same after that: systems remember the card by it.
    pub address: Option<MacAddress>,
    /// Why the cable is not plugged in although it should be, and what the user can
    /// do about it
    pub problem: Option<String>,
}

/// An address that no other card has got, as far as chance goes
pub fn new_address() -> MacAddress {
    use std::hash::{BuildHasher, RandomState};
    use std::time::{SystemTime, UNIX_EPOCH};
    let now = SystemTime::now().duration_since(UNIX_EPOCH);
    let nanos = now.map_or(0, |now| now.as_nanos() as u64);
    // The state is different in every process, and for every call
    MacAddress::local(RandomState::new().hash_one(nanos))
}

impl PcBus {
    pub fn network(&self) -> &NetworkSettings {
        &self.network
    }

    /// The interrupts that the PCI slots can have, as a set of bits: IRQ 9, 10
    /// and 11, less those that cards on the ISA bus have taken
    pub fn pci_irqs(&self) -> u16 {
        let network = match self.network.card {
            NetworkCardType::Ne2000 => 1 << IRQ,
            _ => 0,
        };
        let ultrasound = (self.has_ultrasound() as u16) << crate::bus::ULTRASOUND_IRQ;
        let has_midi = self.midi_card() != crate::MidiCardType::None;
        let midi = (has_midi as u16) << crate::midi_card::IRQ;
        crate::pci::PCI_IRQS & !(network | ultrasound | midi)
    }

    /// Put in another network card, or none, and plug its cable in. A machine
    /// without the second interrupt controller has no line for the card.
    pub fn set_network(&mut self, settings: NetworkSettings) {
        self.network = settings;
        // A card for PCI is one of the devices on the bus
        self.set_pci(self.pci.is_some());
        self.build_network_card();
    }

    /// The PCI function of the network card, if it is one for PCI
    pub(crate) fn network_function(&self) -> Option<emu_core::pci::Function> {
        match self.network.card {
            NetworkCardType::None | NetworkCardType::Ne2000 => None,
            NetworkCardType::Rtl8029 => Some(emu_core::rtl8029::pci_function()),
            NetworkCardType::Rtl8139 => Some(emu_core::rtl8139::pci_function()),
        }
    }

    /// A new card, as when the machine is switched on
    pub(crate) fn build_network_card(&mut self) {
        self.network_card = None;
        self.fast_network_card = None;
        self.network_port = None;
        let fits = match self.network.card {
            NetworkCardType::None => false,
            NetworkCardType::Ne2000 => self.hardware().at_chips,
            NetworkCardType::Rtl8029 | NetworkCardType::Rtl8139 => self.pci.is_some(),
        };
        if !fits {
            return;
        }
        let address = *self.network.address.get_or_insert_with(new_address);
        let slow = match self.network.card {
            NetworkCardType::Rtl8139 => {
                self.fast_network_card = Some(Box::new(Rtl8139::new(address)));
                None
            }
            NetworkCardType::Rtl8029 => Some(emu_core::rtl8029::card(address)),
            _ => Some(Ne2000::new(address)),
        };
        self.network_card = slow.map(Box::new);
        self.place_network_card();
        self.find_cards();
        self.connect_network(self.network.connection);
    }

    /// The ports of a card on the ISA bus. One for PCI is among [`crate::pci_cards`].
    pub(crate) fn place_network_card(&mut self) {
        let is_isa = self.network.card == NetworkCardType::Ne2000;
        self.network_port = (is_isa && self.network_card.is_some()).then_some(PORTS.start);
    }

    pub fn has_network_card(&self) -> bool {
        self.network_card.is_some() || self.fast_network_card.is_some()
    }

    /// Plug the cable into something else. The machine keeps running.
    pub fn connect_network(&mut self, connection: NetworkType) {
        self.network.connection = connection;
        self.network.problem = None;
        if !self.has_network_card() {
            return;
        }
        // A bridge is free for the new link only when the old one is gone.
        self.unplug_network();
        let link: Box<dyn NetworkLink> = match connection {
            NetworkType::None => Box::new(Unplugged),
            NetworkType::Nat => Box::new(Router::new(self.network.access.clone())),
            NetworkType::Bridge => emu_bridge::open().unwrap_or_else(|problem| {
                self.network.problem = Some(format!(
                    "{problem}. The cable of the network card is not plugged in"
                ));
                Box::new(Unplugged)
            }),
        };
        self.plug_in(link);
    }

    /// Take the cable out, before another machine takes the place of this one. The
    /// setting stays.
    pub(crate) fn unplug_network(&mut self) {
        self.plug_in(Box::new(Unplugged));
    }

    fn plug_in(&mut self, link: Box<dyn NetworkLink>) {
        if let Some(card) = &mut self.fast_network_card {
            card.connect(link);
        } else if let Some(card) = &mut self.network_card {
            card.connect(link);
        }
    }

    /// The ROM with the BIOS
    #[cfg(test)]
    pub(crate) fn rom(&self) -> &[u8] {
        &self.rom
    }

    pub(crate) fn read_network(&mut self, port: u16) -> Option<u8> {
        let at = port.checked_sub(self.network_port?)?;
        let card = self.network_card.as_mut()?;
        (at < 32).then(|| card.read(at as u8))
    }

    /// Whether the port is one of the card
    pub(crate) fn write_network(&mut self, port: u16, value: u8) -> bool {
        let at = self.network_port.and_then(|first| port.checked_sub(first));
        match (&mut self.network_card, at) {
            (Some(card), Some(at)) if at < 32 => {
                card.write(at as u8, value);
                true
            }
            _ => false,
        }
    }

    /// The card, if two bytes can be moved at once through the port: only its
    /// data port is that wide
    pub(crate) fn network_data_port(&mut self, port: u16) -> Option<&mut Ne2000> {
        let at = port.checked_sub(self.network_port?)?;
        let card = self.network_card.as_deref_mut()?;
        (0x10..0x18).contains(&at).then_some(card)
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::machine::MachineType;
    use crate::{PcCpuModel, PcSystem, VideoAdapterType, NEW_ADDRESS};
    use emu_core::cpu_8086::Memory8086;
    use emu_core::System;
    use emu_nat::udp_packet;
    use std::net::Ipv4Addr;

    fn option(sys: &PcSystem, id: &str) -> Option<String> {
        let options = sys.machine_options();
        options.into_iter().find(|o| o.id == id).map(|o| o.value)
    }

    /// The frame of a card that asks for an address (DHCP)
    fn discover(address: MacAddress) -> Vec<u8> {
        let mut discover = vec![0; 240];
        discover[..4].copy_from_slice(&[1, 1, 6, 0]);
        discover[28..34].copy_from_slice(&address.0);
        discover[236..240].copy_from_slice(&[99, 130, 83, 99]);
        discover.extend([53, 1, 1, 255]);
        let from = (Ipv4Addr::UNSPECIFIED, 68);
        let packet = udp_packet(from, (Ipv4Addr::BROADCAST, 67), &discover);
        [&[0xFF; 6][..], &address.0, &[8, 0], &packet].concat()
    }

    fn with_card() -> PcSystem {
        let mut sys = PcSystem::new();
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        sys
    }

    /// The request of the slave interrupt controller for IRQ 10
    fn irq(sys: &mut PcSystem) -> bool {
        let bus = sys.cpu.bus_mut();
        bus.update_irq_lines();
        bus.io_write(0xA0, 0x0A);
        bus.io_read(0xA0) & 0x04 != 0
    }

    #[test]
    fn a_machine_has_no_card_until_one_is_put_in() {
        let mut sys = PcSystem::new();
        assert_eq!(option(&sys, "network_card").as_deref(), Some("None"));
        for id in ["network", "network_local_network", "network_address"] {
            assert_eq!(option(&sys, id), None, "{id}");
        }
        let bus = sys.cpu.bus_mut();
        // Nothing answers at the ports, and reading does not reset anything
        let ports: Vec<u8> = PORTS.map(|port| bus.io_read(port)).collect();
        assert_eq!(ports, [0xFF; 32]);
        assert_eq!(bus.pci_irqs(), crate::pci::PCI_IRQS);
        assert!(bus.network().address.is_none());
        assert!(!irq(&mut sys));

        // The settings of the card can be there without it, as in a project
        // whose card was taken out
        sys.set_machine_option("network", "None").unwrap();
        sys.set_machine_option("network_local_network", "on")
            .unwrap();
        assert!(sys.cpu.bus_mut().network_card.is_none());
        assert_eq!(option(&sys, "network"), None);
    }

    /// Each device is followed by its own settings, and the last ones are those of the
    /// network.
    #[test]
    fn settings_are_with_their_device() {
        let mut sys = with_card();
        let network = |sys: &PcSystem| {
            let options = sys.machine_options();
            let start = options.iter().position(|o| o.group == "Network").unwrap();
            assert!(options[start..].iter().all(|o| o.group == "Network"));
            let labels: Vec<_> = options[start..].iter().map(|o| o.label).collect();
            labels
        };
        let card = [
            "Network card",
            "Network card: network",
            "Network card: reach local network",
            "Network card: address",
        ];
        assert_eq!(network(&sys), [&["Modem"], &card[..]].concat());
        sys.set_machine_option("modem", "Sportster56K").unwrap();
        let modem = [
            "Modem",
            "Modem: safe mode",
            "Modem: HTTPS helper",
            "Modem: smaller pictures",
            "Modem: simpler pages",
            "Modem: reach local network",
        ];
        assert_eq!(network(&sys), [&modem[..], &card[..]].concat());
        sys.set_machine_option("network_card", "None").unwrap();
        assert_eq!(network(&sys), [&modem[..], &["Network card"]].concat());
    }

    /// The provider of the modem has nothing to do with the network card.
    #[test]
    fn settings_of_the_modem_leave_the_card_alone() {
        let mut sys = with_card();
        sys.set_machine_option("modem", "Sportster56K").unwrap();
        let of = |sys: &PcSystem, start: &str| {
            let options = sys.machine_options().into_iter();
            let options = options.filter(|o| o.id.starts_with(start));
            options.map(|o| (o.id, o.value)).collect::<Vec<_>>()
        };
        let card = of(&sys, "network");
        for (id, value) in of(&sys, "internet_") {
            let other = if value == "on" { "off" } else { "on" };
            sys.set_machine_option(id, other).unwrap();
            assert_eq!(option(&sys, id).as_deref(), Some(other));
            assert_eq!(of(&sys, "network"), card, "{id}");
            assert!(!sys.cpu.bus().network().access.local_network(), "{id}");
        }
        let modem = of(&sys, "internet_");
        sys.set_machine_option("internet_local_network", "off")
            .unwrap();
        sys.set_machine_option("network_local_network", "on")
            .unwrap();
        assert!(!sys.internet().local_network);
        sys.set_machine_option("internet_local_network", "on")
            .unwrap();
        assert_eq!(of(&sys, "internet_"), modem);
    }

    #[test]
    fn the_card_answers_at_its_ports_with_its_address() {
        let mut sys = with_card();
        assert_eq!(option(&sys, "network").as_deref(), Some("Nat"));
        assert_eq!(
            option(&sys, "network_local_network").as_deref(),
            Some("off")
        );
        let address = sys.network_address().unwrap();
        assert_eq!(option(&sys, "network_address"), Some(address.to_string()));
        assert!(address.is_unicast());

        let bus = sys.cpu.bus_mut();
        bus.io_read(0x31F);
        assert_eq!(bus.io_read(0x307) & 0x80, 0x80);
        for (port, value) in [
            (0x300, 0x21),
            (0x30E, 0x49),
            (0x30A, 12),
            (0x30B, 0),
            (0x308, 0),
            (0x309, 0),
            (0x300, 0x0A),
        ] {
            bus.io_write(port, value);
        }
        let rom: Vec<u16> = (0..6).map(|_| bus.io_read_word(0x310)).collect();
        let expected: Vec<u16> = address.0.iter().map(|&b| u16::from(b) * 0x0101).collect();
        assert_eq!(rom, expected);

        // The same card after a reset and after another part is changed
        sys.reset();
        assert_eq!(sys.network_address(), Some(address));
        sys.set_machine_option("memory_kb", "1024").unwrap();
        assert_eq!(sys.network_address(), Some(address));
        assert!(sys.cpu.bus_mut().network_card.is_some());
        // Out and in again
        sys.set_machine_option("network_card", "None").unwrap();
        assert_eq!(sys.cpu.bus_mut().io_read(0x300), 0xFF);
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        assert_eq!(sys.network_address(), Some(address));
    }

    /// Without a bridge on this computer the setting stays and says what is wrong, and
    /// the cable is not in the router instead.
    #[test]
    fn the_bridge_works_or_says_why_not() {
        let mut sys = with_card();
        let is_up = |sys: &PcSystem| sys.cpu.bus().network_card.as_ref().unwrap().link().is_up();
        for (id, value) in [("network", "Bridge"), ("memory_kb", "512")] {
            let result = sys.set_machine_option(id, value);
            assert_eq!(option(&sys, "network").as_deref(), Some("Bridge"));
            assert_eq!(option(&sys, id).as_deref(), Some(value));
            let problem = sys.cpu.bus().network().problem.clone();
            assert_eq!(is_up(&sys), problem.is_none());
            // Said once: other changes do not bring it up again.
            let expected = problem.filter(|_| id == "network");
            assert_eq!(result.err().map(|e| e.to_string()), expected);
        }
        sys.set_machine_option("network", "Nat").unwrap();
        assert!(is_up(&sys) && sys.cpu.bus().network().problem.is_none());
    }

    #[test]
    fn the_router_gives_the_machine_an_address_and_the_card_interrupts() {
        let mut sys = with_card();
        let address = sys.network_address().unwrap();
        let bus = sys.cpu.bus_mut();
        // Start the card with the ring in pages 46h to BFh, as a driver does
        bus.io_read(0x31F);
        for (port, value) in [
            (0x300, 0x21),
            (0x30E, 0x49),
            (0x30C, 0x04),
            (0x30D, 0x00),
            (0x301, 0x46),
            (0x302, 0xC0),
            (0x303, 0x46),
            (0x307, 0xFF),
            (0x30F, 0x01),
            (0x300, 0x61),
            (0x307, 0x47),
            (0x300, 0x22),
        ] {
            bus.io_write(port, value);
        }
        let frame = discover(address);
        let [low, high] = (frame.len() as u16).to_le_bytes();
        for (port, value) in [
            (0x30A, low),
            (0x30B, high),
            (0x308, 0),
            (0x309, 0x40),
            (0x300, 0x12),
        ] {
            bus.io_write(port, value);
        }
        for pair in frame.chunks(2) {
            bus.io_write_word(0x310, u16::from_le_bytes([pair[0], pair[1]]));
        }
        for (port, value) in [(0x304, 0x40), (0x305, low), (0x306, high), (0x300, 0x26)] {
            bus.io_write(port, value);
        }
        assert!(!irq(&mut sys), "sending is masked");
        // The offer comes when time has passed
        sys.cpu.bus_mut().tick(100_000, 4_770_000);
        assert!(irq(&mut sys));
        let bus = sys.cpu.bus_mut();
        assert_eq!(bus.io_read(0x307) & 0x03, 0x03);
        for (port, value) in [
            (0x30A, 80),
            (0x30B, 0),
            (0x308, 0),
            (0x309, 0x47),
            (0x300, 0x0A),
        ] {
            bus.io_write(port, value);
        }
        let words = (0..40).map(|_| bus.io_read_word(0x310));
        let read: Vec<u8> = words.flat_map(u16::to_le_bytes).collect();
        assert_eq!(read[0], 0x21, "received, and it was for all");
        // From the router, with the address for the machine
        assert_eq!(read[4 + 26..4 + 30], [10, 56, 1, 1]);
        assert_eq!(read[4 + 42..4 + 44], [2, 1]);
        assert_eq!(read[4 + 42 + 16..4 + 42 + 20], [10, 56, 1, 2]);
        bus.io_write(0x307, 0xFF);
        assert!(!irq(&mut sys));

        // With the cable out the same request gets no answer
        sys.set_machine_option("network", "None").unwrap();
        let bus = sys.cpu.bus_mut();
        bus.io_write(0x300, 0x26);
        bus.tick(100_000, 4_770_000);
        assert_eq!(bus.io_read(0x307), 0x02);
    }

    /// Read and write the configuration space of the card for PCI
    fn config(sys: &mut PcSystem, register: u8) -> u8 {
        let bus = sys.cpu.bus_mut();
        let function = u32::from(crate::pci::COMMON_PLACES.network) << 8;
        bus.io_write_dword(0xCF8, 0x8000_0000 | function | u32::from(register & 0xFC));
        bus.io_read(0xCFC + u16::from(register & 3))
    }

    fn set_config(sys: &mut PcSystem, function: u8, register: u8, value: u8) {
        let bus = sys.cpu.bus_mut();
        let function = u32::from(function) << 8;
        bus.io_write_dword(0xCF8, 0x8000_0000 | function | u32::from(register & 0xFC));
        bus.io_write(0xCFC + u16::from(register & 3), value);
    }

    /// The requests of both interrupt controllers, as a set of bits
    fn requests(sys: &mut PcSystem) -> u16 {
        let bus = sys.cpu.bus_mut();
        bus.update_irq_lines();
        bus.io_write(0x20, 0x0A);
        bus.io_write(0xA0, 0x0A);
        // The line between the two is not one of a device
        u16::from_le_bytes([bus.io_read(0x20) & !0x04, bus.io_read(0xA0)])
    }

    /// Send a frame from the card at `port`, with the interrupt for that on
    fn send(sys: &mut PcSystem, port: u16) {
        let bus = sys.cpu.bus_mut();
        for (register, value) in [
            (0x00, 0x21),
            (0x0E, 0x49),
            (0x0D, 0x00),
            (0x0F, 0x02),
            (0x04, 0x40),
            (0x05, 64),
            (0x06, 0),
            (0x00, 0x26),
        ] {
            bus.io_write(port + register, value);
        }
    }

    fn pci_machine(card: &str) -> PcSystem {
        let mut sys = PcSystem::new();
        sys.set_machine_option("machine_type", "PciPentium")
            .unwrap();
        sys.set_machine_option("network_card", card).unwrap();
        sys
    }

    #[test]
    fn the_card_for_pci_is_where_the_bios_put_it() {
        let mut sys = pci_machine("Rtl8029");
        let id: Vec<u8> = (0..4).map(|register| config(&mut sys, register)).collect();
        assert_eq!(id, [0xEC, 0x10, 0x29, 0x80]);
        assert_eq!(config(&mut sys, 0x04) & 1, 1, "the ports are on");
        assert_eq!(
            [config(&mut sys, 0x10), config(&mut sys, 0x11)],
            [0x01, 0xC0]
        );
        assert_eq!([config(&mut sys, 0x3C), config(&mut sys, 0x3D)], [11, 1]);
        // The slots keep all their interrupts, and the BIOS its tables
        assert_eq!(sys.cpu.bus().pci_irqs(), crate::pci::PCI_IRQS);
        let plain = pci_machine("None");
        assert_eq!(sys.cpu.bus().rom(), plain.cpu.bus().rom());

        let bus = sys.cpu.bus_mut();
        // Nothing at the ports of the card for ISA
        assert_eq!(bus.io_read(0x300), 0xFF);
        bus.io_read(0xC01F);
        assert_eq!(bus.io_read(0xC007) & 0x80, 0x80);
        assert_eq!([bus.io_read(0xC00A), bus.io_read(0xC00B)], [0x50, 0x43]);
        // Interrupt 11 is marked as one that PCI devices share
        assert_eq!([bus.io_read(0x4D0), bus.io_read(0x4D1)], [0x00, 0x08]);

        assert_eq!(requests(&mut sys), 0);
        send(&mut sys, 0xC000);
        assert_eq!(requests(&mut sys), 1 << 11);
        sys.cpu.bus_mut().io_write(0xC007, 0xFF);
        assert_eq!(requests(&mut sys), 0);

        // The system moves the ports
        set_config(&mut sys, crate::pci::COMMON_PLACES.network, 0x11, 0xD0);
        let bus = sys.cpu.bus_mut();
        assert_eq!(bus.io_read(0xC00A), 0xFF);
        assert_eq!(bus.io_read(0xD00A), 0x50);
        // Or turns them off
        set_config(&mut sys, crate::pci::COMMON_PLACES.network, 0x04, 0x00);
        assert_eq!(sys.cpu.bus_mut().io_read(0xD00A), 0xFF);
        set_config(&mut sys, crate::pci::COMMON_PLACES.network, 0x04, 0x01);

        // And connects the interrupt line of the slot to another interrupt
        send(&mut sys, 0xD000);
        assert_eq!(requests(&mut sys), 1 << 11);
        set_config(&mut sys, crate::pci::COMMON_PLACES.isa_bridge, 0x62, 5);
        assert_eq!(requests(&mut sys), 1 << 5);
        set_config(&mut sys, crate::pci::COMMON_PLACES.isa_bridge, 0x62, 0x80);
        assert_eq!(requests(&mut sys), 0);
        set_config(&mut sys, crate::pci::COMMON_PLACES.isa_bridge, 0x62, 10);
        assert_eq!(requests(&mut sys), 1 << 10);

        // After a reset it is as the BIOS left it
        sys.reset();
        assert_eq!(sys.cpu.bus_mut().io_read(0xC00A), 0x50);
    }

    #[test]
    fn an_interrupt_that_pci_devices_share_stays_until_the_card_lets_go() {
        let mut sys = pci_machine("Rtl8029");
        send(&mut sys, 0xC000);
        let bus = sys.cpu.bus_mut();
        // Both controllers as the BIOS starts them, with nothing masked
        for (port, value) in [(0x20, 0x11), (0x21, 0x08), (0x21, 0x04), (0x21, 0x01)] {
            bus.io_write(port, value);
            bus.io_write(port + 0x80, if value == 0x04 { 0x02 } else { value | 0x60 });
        }
        bus.io_write(0x21, 0x00);
        bus.io_write(0xA1, 0x00);
        assert_eq!(requests(&mut sys), 1 << 11);
        let bus = sys.cpu.bus_mut();
        assert!(bus.pic.interrupt_pending());
        assert_eq!(bus.pic.acknowledge(), 0x68 + 3);
        // The handler ends, and the card still asks
        bus.io_write(0xA0, 0x20);
        bus.io_write(0x20, 0x20);
        assert_eq!(requests(&mut sys), 1 << 11);
        sys.cpu.bus_mut().io_write(0xC007, 0xFF);
        assert_eq!(requests(&mut sys), 0);
    }

    #[test]
    fn a_machine_without_the_card_for_pci_has_its_lines_unconnected() {
        for card in ["None", "Ne2000"] {
            let mut sys = pci_machine(card);
            assert_eq!(config(&mut sys, 0x00), 0xFF, "{card}");
            let bus = sys.cpu.bus_mut();
            assert_eq!([bus.io_read(0x4D0), bus.io_read(0x4D1)], [0, 0]);
            let isa = bus
                .pci
                .as_ref()
                .unwrap()
                .function(crate::pci::COMMON_PLACES.isa_bridge);
            let lines: Vec<u8> = (0x60..0x64).map(|r| isa.unwrap().read(r)).collect();
            assert_eq!(lines, [0x80; 4], "{card}");
        }
        // The card needs the bus
        for machine in ["Xt", "At"] {
            let mut sys = PcSystem::new();
            sys.set_machine_option("machine_type", machine).unwrap();
            assert!(sys.set_machine_option("network_card", "Rtl8029").is_err());
        }
        // In a machine that has none for its processor, the card is not there
        let mut sys = PcSystem::new();
        sys.set_machine_option("cpu_model", "Intel80386").unwrap();
        sys.set_machine_option("network_card", "Rtl8029").unwrap();
        assert!(sys.cpu.bus().network_card.is_none());
    }

    #[test]
    fn an_unknown_connection_is_a_cable_that_is_not_plugged_in() {
        let mut sys = with_card();
        assert_eq!(sys.network(), NetworkType::Nat);
        assert!(sys.cpu.bus().network_card.as_ref().unwrap().link().is_up());
        // As a later version may write it
        assert!(sys.set_machine_option("network", "Satellite").is_err());
        assert_eq!(sys.network(), NetworkType::None);
        assert!(!sys.cpu.bus().network_card.as_ref().unwrap().link().is_up());
        assert_eq!(option(&sys, "network").as_deref(), Some("None"));
        sys.reset();
        assert!(!sys.cpu.bus().network_card.as_ref().unwrap().link().is_up());
        sys.set_machine_option("network", "nat").unwrap();
        assert!(sys.cpu.bus().network_card.as_ref().unwrap().link().is_up());

        // Whatever the order in which a project names its settings
        let mut sys = PcSystem::new();
        assert!(sys.set_machine_option("network", "Satellite").is_err());
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        assert_eq!(sys.network(), NetworkType::None);
    }

    #[test]
    fn the_local_network_opens_without_a_restart() {
        let mut sys = with_card();
        let access = sys.cpu.bus().network().access.clone();
        assert!(!access.local_network());
        sys.cpu.bus_mut().io_write(0x300, 0x22);
        sys.set_machine_option("network_local_network", "on")
            .unwrap();
        assert!(access.local_network() && sys.network_local_network());
        // The card was not replaced
        assert_eq!(sys.cpu.bus_mut().io_read(0x300), 0x22);
        sys.set_machine_option("network", "None").unwrap();
        sys.set_machine_option("network", "Nat").unwrap();
        assert_eq!(sys.cpu.bus_mut().io_read(0x300), 0x22);
        sys.set_machine_option("network_local_network", "off")
            .unwrap();
        assert!(!access.local_network());
        // It stays as it is through a restart
        sys.set_machine_option("network_local_network", "on")
            .unwrap();
        sys.set_machine_option("memory_kb", "1024").unwrap();
        assert!(sys.network_local_network());
    }

    #[test]
    fn the_address_is_kept_in_the_settings_and_can_be_made_anew() {
        let mut sys = with_card();
        let first = sys.network_address().unwrap();
        sys.set_machine_option("network_address", NEW_ADDRESS)
            .unwrap();
        let second = sys.network_address().unwrap();
        assert_ne!(first, second);
        assert_eq!(option(&sys, "network_address"), Some(second.to_string()));

        // A project gives its settings to a new machine in the order of their names
        let mut values: Vec<(&str, String)> = sys
            .machine_options()
            .into_iter()
            .map(|option| (option.id, option.value))
            .collect();
        values.sort();
        let mut opened = PcSystem::new();
        for (id, value) in values {
            opened.set_machine_option(id, &value).unwrap();
        }
        assert_eq!(opened.network_address(), Some(second));
        assert_eq!(opened.network_card(), NetworkCardType::Ne2000);

        for bad in [
            "",
            "address",
            "FF:FF:FF:FF:FF:FF",
            "01:00:5E:00:00:01",
            "00:00:00:00:00:00",
        ] {
            assert!(
                sys.set_machine_option("network_address", bad).is_err(),
                "{bad}"
            );
        }
        assert_eq!(sys.network_address(), Some(second));
        sys.set_machine_option("network_address", "02-48-4d-00-00-07")
            .unwrap();
        assert_eq!(
            option(&sys, "network_address").as_deref(),
            Some("02:48:4D:00:00:07")
        );
        assert_ne!(new_address(), new_address());
    }

    #[test]
    fn the_card_takes_its_interrupt_from_the_pci_slots() {
        let pir = |sys: &PcSystem| -> Vec<u8> {
            let rom = sys.cpu.bus().rom();
            let at = rom.windows(4).position(|w| w == b"$PIR").unwrap();
            rom[at..at + 32 + 4 * 16].to_vec()
        };
        let mut sys = PcSystem::with_machine(
            MachineType::AcpiPentium,
            PcCpuModel::IntelPentium,
            32768,
            VideoAdapterType::Svga,
        );
        let before = pir(&sys);
        assert_eq!(before[32 + 3..32 + 5], [0x00, 0x0E]);
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        assert_eq!(sys.cpu.bus().pci_irqs(), 0x0A00);
        let table = pir(&sys);
        for slot in 0..4 {
            for pin in 0..4 {
                let at = 32 + slot * 16 + 3 + pin * 3;
                assert_eq!(table[at..at + 2], [0x00, 0x0A]);
            }
        }
        assert_eq!(table.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)), 0);
        // The description for ACPI says the same
        let hardware = sys.cpu.bus().hardware();
        let plain = crate::acpi::description(hardware, 0x0E00);
        let changed = crate::acpi::description(hardware, 0x0A00);
        let differing: Vec<usize> = (0..plain.len())
            .filter(|&i| plain[i] != changed[i])
            .collect();
        assert_eq!(differing.len(), 5, "four links and the checksum");
        assert!(differing[1..]
            .iter()
            .all(|&i| (plain[i], changed[i]) == (0x0C, 0x08)));
        assert_eq!(changed.iter().fold(0u8, |sum, b| sum.wrapping_add(*b)), 0);

        // Without the card the BIOS is as it was
        sys.set_machine_option("network_card", "None").unwrap();
        assert_eq!(pir(&sys), before);
    }

    #[test]
    fn the_xt_has_no_slot_for_the_card() {
        let mut sys = with_card();
        sys.set_machine_option("machine_type", "Xt").unwrap();
        assert_eq!(sys.network_card(), NetworkCardType::None);
        assert!(sys.set_machine_option("network_card", "Ne2000").is_err());
        assert!(sys.cpu.bus().network_card.is_none());
        sys.set_machine_option("machine_type", "At").unwrap();
        sys.set_machine_option("network_card", "Ne2000").unwrap();
        assert!(sys.cpu.bus().network_card.is_some());
    }

    /// It sends a frame from the memory, and its registers are ports and memory.
    #[test]
    fn the_fast_card_uses_the_memory_by_itself() {
        let mut sys = pci_machine("Rtl8139");
        let id: Vec<u8> = (0..4).map(|register| config(&mut sys, register)).collect();
        assert_eq!(id, [0xEC, 0x10, 0x39, 0x81]);
        assert_eq!(config(&mut sys, 0x04), 0x07);
        let place = [0x11, 0x17].map(|register| config(&mut sys, register));
        assert_eq!(place, [0xC0, 0xE3]);
        let address = sys.network_address().unwrap();

        let bus = sys.cpu.bus_mut();
        let (base, ports) = (0xE300_0000, 0xC000);
        let read: Vec<u8> = (0..6).map(|i| bus.read(base + i)).collect();
        assert_eq!(read, address.0);
        assert_eq!(bus.io_read(ports), address.0[0]);
        let request = discover(address);
        bus.write_ram(0x9000, &request);
        bus.io_write(ports + 0x37, 0x0C);
        bus.io_write_dword(ports + 0x30, 0x5000);
        bus.io_write_dword(ports + 0x44, 0x0A);
        bus.io_write_dword(ports + 0x3C, 0xFFFF_0005);
        bus.io_write_dword(ports + 0x20, 0x9000);
        bus.io_write_dword(ports + 0x10, request.len() as u32);
        assert_eq!(bus.io_read_word(ports + 0x3E) & 0x04, 0x04);
        // The offer comes when some time has passed.
        bus.tick(100_000, 4_770_000);
        assert_eq!(bus.io_read_word(ports + 0x3E), 0x05);
        assert_eq!(requests(&mut sys), 1 << 11);
        // Software takes note of both through the memory, which lets go of the interrupt.
        let bus = sys.cpu.bus_mut();
        bus.write(base + 0x3E, 0x05);
        assert_eq!(bus.io_read_word(ports + 0x3E), 0);
        assert_eq!(requests(&mut sys), 0);
        let bus = sys.cpu.bus_mut();
        let ring = &bus.ram()[0x5000..];
        assert_eq!(ring[..2], [0x01, 0x20], "received, and it was for all");
        assert_eq!(ring[4 + 26..][..4], [10, 56, 1, 1]);
        assert_eq!(ring[4 + 42 + 16..][..4], [10, 56, 1, 2]);
    }
}

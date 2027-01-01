//! PCI devices of the machine and the PCI BIOS (INT 1Ah AH=B1h)
//!
//! The machine types with PCI have the Intel 430VX chipset: a host bridge and the
//! PIIX3 with an ISA bridge and the IDE channels. The SVGA adapter and the 3D
//! card are on the bus too. Those with ACPI have the 430TX and the PIIX4, which
//! adds power management.
//!
//! The type with the 420ZX, for the 486, has the 82424ZX and the 82378ZB. That is an
//! ISA bridge alone: the IDE channels are on the ISA bus, where no PCI function
//! tells of them.
//!
//! The type with the 440FX has the 82441FX and the PIIX3, with the devices where
//! open BIOSes such as SeaBIOS look for them.
//!
//! The type with the 440BX has the 82443BX and the PIIX4E. The host bridge has a
//! second function, the bridge to the AGP slot, which is a bus of its own. No
//! card for that slot is here yet, so the aperture for its textures is only an
//! address: nothing translates it.
//!
//! The PIIX3 and the PIIX4 have a USB controller, function 2. It is only there when
//! something is plugged into it ([`crate::usb`]).
//!
//! The registers for shadow memory keep their values. They only have an effect
//! with a BIOS from a file ([`crate::external_bios`]): the built-in one needs no
//! shadow memory, and installed systems have never seen any with it. The
//! registers for interrupt routing connect the interrupts of the network cards for
//! PCI, the GeForce, the sound card for PCI and the USB controller, the only
//! devices that raise one; without them the BIOS
//! leaves the lines unconnected.
//!
//! # References
//! - PCI BIOS Specification, revision 2.1
//! - Intel 82437VX (290553) and 82371SB PIIX3 (290550) data sheets
//! - Intel 82441FX PMC (290549) data sheet
//! - Intel 82439TX (290559) and 82371AB PIIX4 (290562) data sheets
//! - Intel 82443BX (290633) data sheet, and its specification update (290639)
//! - Intel 82378ZB SIO (290571) data sheet
//! - ASUS PCI/I-486SP3G: which slot has which interrupt line. The IDs of the
//!   82424ZX and what its registers have after a reset are as other emulators have
//!   them, since its data sheet was not found.
//! - Cirrus Logic, CL-GD5446 Technical Reference Manual, chapter 7

use crate::bus::{PcBus, VideoAdapterType};
use crate::cpu::PcCpu;
use crate::machine::Hardware;
use crate::memory_modules::{Module, SLOTS};
use emu_core::pci::{function_number, Function, Identity, PciBus, Region};
use emu_core::usb::uhci;
use emu_core::vga::{avenger, gd5446, nv20};

const HOST_BRIDGE: u8 = function_number(0, 0);

/// Which device is where on the bus of a motherboard
#[derive(Debug, PartialEq, Eq)]
pub struct Places {
    pub isa_bridge: u8,
    pub ide: u8,
    /// The USB controller, on chipsets that have one
    pub usb: Option<u8>,
    power: u8,
    pub display: u8,
    pub accelerator: u8,
    pub network: u8,
    pub sound: u8,
    /// Devices that can have an interrupt: the display and three slots
    pub irq_slots: [u8; 4],
    /// The interrupt line that pin A of the first of them is connected to
    first_line: u8,
    /// There is an AGP slot behind [`AGP_BRIDGE`]. Pin A has the first line.
    pub has_agp: bool,
}

impl Places {
    const fn new(isa: u8, first_slot: u8, first_line: u8) -> Self {
        Self {
            isa_bridge: function_number(isa, 0),
            ide: function_number(isa, 1),
            usb: Some(function_number(isa, 2)),
            power: function_number(isa, 3),
            display: function_number(first_slot, 0),
            accelerator: function_number(first_slot + 1, 0),
            network: function_number(first_slot + 2, 0),
            sound: function_number(first_slot + 3, 0),
            irq_slots: [first_slot, first_slot + 1, first_slot + 2, first_slot + 3],
            first_line,
            has_agp: false,
        }
    }

    /// The register of [`Self::irq_register`] for a device by its bus
    fn irq_register_of(&self, bus: u8, device: u8, pin: u8) -> Option<u8> {
        match bus {
            // The pins of the chip itself go straight to its four lines.
            0 if self.usb.is_some_and(|usb| usb >> 3 == device) => Some(0x60 + pin % 4),
            0 => {
                let slot = self.irq_slots.iter().position(|slot| *slot == device)?;
                Some(self.irq_register(slot, pin))
            }
            AGP_BUS if self.has_agp && device == 0 => Some(0x60 + pin % 4),
            _ => None,
        }
    }

    /// The register of the ISA bridge that chooses the interrupt of pin `pin`
    /// (0 is A) of the device in slot `slot`: the slots share four lines, each
    /// slot starting one further
    pub fn irq_register(&self, slot: usize, pin: u8) -> u8 {
        0x60 + (pin + slot as u8 + self.first_line) % 4
    }
}

pub const COMMON_PLACES: Places = Places::new(7, 8, 0);
const PLACES_440BX: Places = Places {
    has_agp: true,
    ..COMMON_PLACES
};
/// The motherboard of the 440FX: device 1 to 5, wired the way that open BIOSes
/// for this chipset expect
const PLACES_440FX: Places = Places::new(1, 2, 1);

/// The slots of the 486 count down from device 6.
const PLACES_420ZX: Places = Places {
    isa_bridge: function_number(2, 0),
    ide: function_number(2, 1),
    usb: None,
    power: function_number(2, 3),
    display: function_number(6, 0),
    accelerator: function_number(5, 0),
    network: function_number(4, 0),
    sound: function_number(3, 0),
    irq_slots: [6, 5, 4, 3],
    first_line: 0,
    has_agp: false,
};

pub fn places(hardware: &Hardware) -> &'static Places {
    if hardware.is_440fx {
        &PLACES_440FX
    } else if hardware.is_420zx {
        &PLACES_420ZX
    } else if hardware.is_440bx {
        &PLACES_440BX
    } else {
        &COMMON_PLACES
    }
}

/// First of the seven registers of the host bridge for shadow memory. They are
/// the same in the 420, 430 and 440 chipsets.
const SHADOW: u8 = 0x59;

/// The function of the 82443BX that is the bridge to the AGP slot, and the number
/// that the BIOS gives the bus behind it
pub const AGP_BRIDGE: u8 = function_number(1, 0);
pub const AGP_BUS: u8 = 1;

/// The aperture of the 82443BX as the BIOS leaves it, and the register for its size
const APERTURE_ADDRESS: u32 = 0xD000_0000;
const APERTURE_64_MB: u8 = 0x30;
const APERTURE_SIZE: u8 = 0xB4;

/// Registers of the PIIX4 for the SMBus: the address of the ports, and whether
/// it is on
const SMBUS_ADDRESS: u8 = 0x90;
const SMBUS_ON: u8 = 0xD2;
/// Where the BIOS puts the ports
pub const SMBUS_PORT: u16 = 0x5000;

/// Where the BIOS maps the display memory
const DISPLAY_ADDRESS: u32 = 0xE000_0000;

/// Same for the 3D card
const ACCELERATOR_ADDRESS: u32 = 0xE200_0000;

/// The registers and the memory of the GeForce, which are larger
const GEFORCE_REGISTERS: u32 = 0xE400_0000;
const GEFORCE_MEMORY: u32 = 0xE800_0000;

/// The ports of a Voodoo3. Its memory ranges are where a GeForce has them.
const VOODOO3_PORT: u16 = avenger::BIOS_PORTS;

/// Where the BIOS puts the ports of a network card
const NETWORK_PORT: u16 = 0xC000;

/// Where it puts the registers of one that has them in memory too
const NETWORK_ADDRESS: u32 = 0xE300_0000;

/// Where the BIOS puts the ports of a sound card
const SOUND_PORT: u16 = 0xC400;

/// Where the BIOS puts the ports of the USB controller
const USB_PORT: u16 = 0xC800;

/// The interrupt that the BIOS gives all of them
pub const NETWORK_IRQ: u8 = 11;

/// Where the BIOS puts the DMA registers of the IDE channels
const IDE_DMA_PORT: u16 = 0xF000;

/// The interrupts that the slots can have: IRQ 9, 10 and 11, as a set of bits
pub const PCI_IRQS: u16 = 0x0E00;

const INTEL: u16 = 0x8086;
const CIRRUS: u16 = 0x1013;

/// The cards in the slots, those that are there
#[derive(Default)]
pub struct Cards {
    pub accelerator: Option<Function>,
    pub network: Option<Function>,
    pub sound: Option<Function>,
}

/// The registers of the USB controller: the PIIX4 has a newer number for it, and the
/// PIIX4E is a later revision.
fn usb_controller(hardware: &Hardware, irq: u8) -> Function {
    let mut usb = if hardware.is_440bx {
        uhci::pci_function(0x7112, 1)
    } else if hardware.acpi {
        uhci::pci_function(0x7112, 0)
    } else {
        uhci::pci_function(0x7020, 0)
    };
    usb.set(0x04, &[0x05]);
    usb.set(0x20, &(USB_PORT as u32 | 1).to_le_bytes());
    usb.set(0x3C, &[irq]);
    usb
}

/// The devices as the BIOS leaves them. `display_rom` is the size of the ROM of
/// the display adapter, if a BIOS is to find it on the bus, and `irq` the interrupt
/// for the devices that raise one.
pub fn devices(
    video: VideoAdapterType,
    cards: Cards,
    hardware: &Hardware,
    display_rom: Option<u32>,
    irq: u8,
    has_usb: bool,
    modules: &[Module],
) -> PciBus {
    let places = places(hardware);
    let identity = |vendor, device, class| Identity {
        vendor,
        device,
        class,
        revision: 0,
    };
    // The 82378ZB is older than the classes: it has zero there.
    let isa_class = if hardware.is_420zx { 0 } else { 0x06_0100 };
    // The machine types with ACPI have newer chips with the same registers.
    let (host_id, isa_id, ide_id) = if hardware.is_440bx {
        (0x7190, 0x7110, 0x7111)
    } else if hardware.acpi {
        (0x7100, 0x7110, 0x7111)
    } else if hardware.is_440fx {
        (0x1237, 0x7000, 0x7010)
    } else if hardware.is_420zx {
        // No IDE
        (0x0483, 0x0484, 0)
    } else {
        (0x7030, 0x7000, 0x7010)
    };
    // The PIIX4E is a later revision of the PIIX4.
    let newer = |revision| if hardware.is_440bx { revision } else { 0 };
    let mut host = Function::new(Identity {
        // The 82424TX has revision 0.
        revision: hardware.is_420zx as u8 | newer(2),
        ..identity(INTEL, host_id, 0x06_0000)
    });
    host.set(0x04, &[0x06, 0x00, 0x00, 0x02]);
    // Shadow memory
    host.set_writable(SHADOW as usize, &[0xFF; 7]);
    if hardware.is_440bx {
        host = host_440bx(host, modules);
    }

    let mut isa = Function::new(Identity {
        revision: newer(2),
        ..identity(INTEL, isa_id, isa_class)
    });
    if !hardware.is_420zx {
        isa = isa.multifunction();
    }
    isa.set(0x04, &[0x07, 0x00, 0x00, 0x02]);
    // The interrupt lines go nowhere
    isa.set(0x60, &[0x80; 4]);
    isa.set_writable(0x60, &[0x8F; 4]);

    // At the ISA addresses
    let mut ide = if hardware.ide_dma {
        let ports = Region::Io { size: 16 };
        let mut ide = Function::new(Identity {
            revision: newer(1),
            ..identity(INTEL, ide_id, 0x01_0180)
        })
        .with_bar(4, ports);
        ide.set(0x20, &(IDE_DMA_PORT as u32 | 1).to_le_bytes());
        ide.set(0x04, &[0x05]);
        // Both channels on, with the timing of PIO mode 4 and DMA mode 2
        ide.set(0x40, &[0x07, 0xA3, 0x07, 0xA3]);
        ide
    } else {
        let mut ide = Function::new(identity(INTEL, ide_id, 0x01_0100));
        ide.set(0x04, &[0x01]);
        // Both channels on, with the slowest timing
        ide.set(0x40, &[0x00, 0x80, 0x00, 0x80]);
        ide
    };
    ide.set(0x06, &[0x80, 0x02]);
    ide.set_writable(0x04, &[0x05]);
    ide.set_writable(0x40, &[0xFF; 4]);
    if hardware.is_440bx {
        // On for all four drives, with the shortest time
        ide.set(0x48, &[0x0F, 0x00, 0x22, 0x22]);
        ide.set_writable(0x48, &[0x0F, 0x00, 0x33, 0x33]);
    }

    let mut functions = vec![(HOST_BRIDGE, host), (places.isa_bridge, isa)];
    if !hardware.is_420zx {
        functions.push((places.ide, ide));
    }
    let usb = places.usb.filter(|_| has_usb);
    if let Some(place) = usb {
        functions.push((place, usb_controller(hardware, irq)));
    }
    if hardware.acpi {
        let mut power = Function::new(Identity {
            revision: newer(2),
            ..identity(INTEL, 0x7113, 0x06_8000)
        });
        power.set(0x04, &[0x01, 0x00, 0x80, 0x02]);
        // The registers are on, at an address that cannot be changed.
        power.set(0x40, &(crate::acpi::POWER_PORT as u32 | 1).to_le_bytes());
        power.set(0x80, &[0x01]);
        if hardware.is_440bx {
            // The SMBus is on, with IRQ 9. The others have none.
            let at = SMBUS_ADDRESS as usize;
            power.set(at, &(SMBUS_PORT as u32 | 1).to_le_bytes());
            power.set_writable(at, &[0xF0, 0xFF]);
            power.set(SMBUS_ON as usize, &[0x09]);
            power.set_writable(SMBUS_ON as usize, &[0x0F]);
        }
        functions.push((places.power, power));
    }
    if places.has_agp {
        let mut bridge = Function::new(Identity {
            revision: 2,
            ..identity(INTEL, 0x7191, 0x06_0400)
        })
        .bridge();
        bridge.set(0x06, &[0x20, 0x02]);
        bridge.set(0x18, &[0, AGP_BUS, AGP_BUS]);
        bridge.set(0x1E, &[0xA0, 0x02]);
        bridge.set(0x3E, &[0x80]);
        functions.push((AGP_BRIDGE, bridge));
    }
    if video == VideoAdapterType::Svga {
        let memory = Region::Memory {
            size: gd5446::LINEAR_SIZE,
            prefetchable: true,
        };
        let mut display = Function::new(identity(CIRRUS, 0x00B8, 0x03_0000)).with_bar(0, memory);
        display.set_writable(0x04, &[0x23]);
        display.set(0x04, &[0x03, 0x00, 0x00, 0x02]);
        display.set(0x10, &(DISPLAY_ADDRESS | 8).to_le_bytes());
        if let Some(size) = display_rom {
            display = display.with_rom(size);
        }
        functions.push((places.display, display));
    }
    // Slots with a device that raises an interrupt
    let mut irq_places = Vec::new();
    if video == VideoAdapterType::GeForce3 {
        let memory = |size, prefetchable| Region::Memory { size, prefetchable };
        let mut display = Function::new(Identity {
            revision: nv20::REVISION,
            ..identity(nv20::VENDOR, nv20::DEVICE, 0x03_0000)
        })
        .with_bar(0, memory(nv20::REGISTERS_SIZE, false))
        .with_bar(1, memory(nv20::MEMORY_SIZE as u32, true));
        // It gets its commands from the memory by itself.
        display.set_writable(0x04, &[0x27]);
        display.set(0x04, &[0x07, 0x00, 0xA0, 0x02]);
        display.set(0x10, &GEFORCE_REGISTERS.to_le_bytes());
        display.set(0x14, &(GEFORCE_MEMORY | 8).to_le_bytes());
        // Pin A, and how long it may have the bus
        display.set(0x3C, &[irq, 0x01, 0x05, 0x01]);
        display.set_writable(0x3C, &[0xFF]);
        if let Some(size) = display_rom {
            display = display.with_rom(size);
        }
        functions.push((places.display, display));
        irq_places.push(places.display);
    }
    if video == VideoAdapterType::Voodoo3 {
        let mut display = avenger::pci_function();
        display.set(0x04, &[0x03]);
        display.set(0x10, &GEFORCE_REGISTERS.to_le_bytes());
        display.set(0x14, &(GEFORCE_MEMORY | 8).to_le_bytes());
        display.set(0x18, &(VOODOO3_PORT as u32 | 1).to_le_bytes());
        display.set(0x3C, &[irq]);
        if let Some(size) = display_rom {
            display = display.with_rom(size);
        }
        functions.push((places.display, display));
        irq_places.push(places.display);
    }
    if let Some(mut card) = cards.accelerator {
        card.set_writable(0x04, &[0x02]);
        card.set(0x04, &[0x02]);
        card.set(0x10, &(ACCELERATOR_ADDRESS | 8).to_le_bytes());
        functions.push((places.accelerator, card));
    }
    if let Some(mut card) = cards.network {
        card.set(0x04, &[0x01]);
        card.set(0x10, &(NETWORK_PORT as u32 | 1).to_le_bytes());
        card.set(0x3C, &[irq]);
        for (register, byte) in (0x14..).zip(NETWORK_ADDRESS.to_le_bytes()) {
            card.write(register, byte);
        }
        // Without that region, nothing has stayed there.
        if card.read_dword(0x14) != 0 {
            card.set(0x04, &[0x07]);
        }
        functions.push((places.network, card));
        irq_places.push(places.network);
    }
    if let Some(mut card) = cards.sound {
        card.set(0x04, &[0x01]);
        card.set(0x10, &(SOUND_PORT as u32 | 1).to_le_bytes());
        card.set(0x3C, &[irq]);
        functions.push((places.sound, card));
        irq_places.push(places.sound);
    }
    // The BIOS connects the interrupt lines of these slots. Without a card that
    // uses one, the lines stay as they always were: unconnected.
    for place in irq_places {
        let (_, isa) = &mut functions[1];
        isa.set(usize::from(irq_link(places, place)), &[irq]);
    }
    if usb.is_some() {
        // Pin D
        functions[1].1.set(0x63, &[irq]);
    }
    PciBus::new(functions)
}

/// What the host bridge of the 440BX has besides the registers of the older ones
fn host_440bx(host: Function, modules: &[Module]) -> Function {
    let aperture = Region::Memory {
        size: 64 << 20,
        prefetchable: true,
    };
    // Access to memory and as bus master cannot be turned off.
    let mut host = host.with_bar(0, aperture);
    host.set_writable(0x04, &[0x40, 0x01]);
    host.set(0x06, &[0x10, 0x02]);
    host.set(0x10, &(APERTURE_ADDRESS | 8).to_le_bytes());
    host.set(APERTURE_SIZE as usize, &[APERTURE_64_MB]);
    host.set_writable(APERTURE_SIZE as usize, &[0x3F]);
    // One processor with a deep queue at 100 MHz, memory without ECC, and the
    // aperture closed until the operating system has a table for it
    host.set(0x50, &[0x04, 0x80, 0x00, 0xFF]);
    host.set_writable(0x50, &[0x68, 0xC6, 0x04, 0xFF]);
    // SDRAM, refreshed every 15.6 us
    host.set(0x57, &[0x09]);
    host.set_writable(0x57, &[0x1F]);
    // Where each of the eight rows ends, in units of 8 MB, and its page size. Two rows
    // are for each slot.
    let (mut end, mut pages) = (0, 0u16);
    for slot in 0..SLOTS {
        for side in 0..2 {
            let row = slot * 2 + side;
            if let Some(module) = modules.get(slot).filter(|m| side < m.rows as usize) {
                end += module.row_mb / 8;
                pages |= (module.page_size() as u16) << (row * 2);
            }
            host.set(0x60 + row, &[end as u8]);
        }
    }
    host.set_writable(0x60, &[0xFF; 8]);
    host.set(0x74, &pages.to_le_bytes());
    host.set_writable(0x74, &[0xFF; 2]);
    // The memory for system management: it is where the display memory is, and closed.
    host.set(0x72, &[0x02, 0x38]);
    // The capability AGP 1.0: 32 requests, side band addresses, 1x and 2x
    host.set(0x34, &[0xA0]);
    host.set(0xA0, &0x0010_0002u32.to_le_bytes());
    host.set(0xA4, &0x1F00_0203u32.to_le_bytes());
    host.set_writable(0xA8, &[0x03, 0x03]);
    host.set_writable(0xB0, &[0x80, 0xA0]);
    // The table of the aperture
    host.set_writable(0xB8, &[0x00, 0xF0, 0xFF, 0xFF]);
    // Notes of the BIOS
    host.set_writable(0xD0, &[0xFF; 8]);
    host
}

/// The size of the aperture decides which bits of its address there are. Call it after
/// software changed registers.
pub fn update_aperture(pci: &mut PciBus) {
    let Some(host) = pci.function_mut(HOST_BRIDGE) else {
        return;
    };
    let [_, _, middle, high] = host.read_dword(0x10).to_le_bytes();
    // Bits 0 to 5 stand for address bits 22 to 27.
    let size = host.read(APERTURE_SIZE);
    let bits = [size << 6, 0xF0 | size >> 2 & 0x0F];
    host.set_writable(0x12, &bits);
    host.set(0x12, &[middle & bits[0], high & bits[1]]);
}

/// The first port of the SMBus if it is on, and whether it uses IRQ 9
pub fn smbus(pci: &PciBus, places: &Places) -> Option<(u16, bool)> {
    let power = pci.function(places.power)?;
    let on = power.read(SMBUS_ON);
    let port = power.read_dword(SMBUS_ADDRESS) as u16 & 0xFFF0;
    (on & 1 != 0 && port != 0).then_some((port, on >> 1 == 4))
}

/// The register of the ISA bridge that chooses the interrupt of pin A of the
/// device with function `function`, as the routing table of the BIOS and the ACPI
/// tables say
fn irq_link(places: &Places, function: u8) -> u8 {
    let device = function >> 3;
    let slot = places.irq_slots.iter().position(|slot| *slot == device);
    places.irq_register(slot.unwrap_or(0), 0)
}

/// The interrupt that pin `pin` (0 is A) of the device with function `function` on bus
/// `bus` raises: what the ISA bridge has for its line, if that is connected
pub fn irq_of(pci: &PciBus, places: &Places, bus: u8, function: u8, pin: u8) -> Option<u8> {
    let bridge = pci.function(places.isa_bridge)?;
    let route = bridge.read(places.irq_register_of(bus, function >> 3, pin)?);
    (route & 0x80 == 0).then_some(route & 0x0F)
}

/// Results of the PCI BIOS, in AH
const UNSUPPORTED: u8 = 0x81;
const NOT_FOUND: u8 = 0x86;
const BAD_REGISTER: u8 = 0x87;
const SET_FAILED: u8 = 0x88;
const BUFFER_TOO_SMALL: u8 = 0x89;

/// The registers for shadow memory
pub fn shadow_registers(pci: &PciBus) -> [u8; 7] {
    let bridge = pci.function(HOST_BRIDGE);
    std::array::from_fn(|i| bridge.map_or(0, |bridge| bridge.read(SHADOW + i as u8)))
}

impl PcCpu {
    /// INT 1Ah AH=B1h. The carry flag tells whether the function failed; so it
    /// does if the machine has no PCI.
    pub(crate) fn pci_bios(&mut self) {
        let result = self.pci_function();
        self.cpu.memory.pci_configured();
        let status = result.err().unwrap_or(0);
        self.set_carry_flag(result.is_err());
        self.cpu.ax = self.cpu.ax & 0xFFFF_00FF | (status as u32) << 8;
    }

    fn pci_function(&mut self) -> Result<(), u8> {
        let function = self.cpu.ax as u8 & 0x7F;
        let index = self.cpu.si as usize & 0xFFFF;
        let id = (self.cpu.cx & 0xFFFF) << 16 | self.cpu.dx & 0xFFFF;
        let class = self.cpu.cx & 0xFF_FFFF;
        let is_protected = self.cpu.in_protected_mode() && !self.cpu.in_v86_mode();
        let bus: &mut PcBus = &mut self.cpu.memory;
        bus.refresh_pci();
        let modern = bus.hardware().modern_bios;
        let irqs = bus.pci_irqs();
        let places = places(bus.hardware());
        let has_usb = bus.has_usb();
        let pci = bus.pci.as_mut().ok_or(UNSUPPORTED)?;
        match function {
            0x01 => {
                // Mechanism 1, version 2.10, and the last bus
                self.cpu.ax = self.cpu.ax & !0xFF | 0x01;
                self.cpu.bx = self.cpu.bx & 0xFFFF_0000 | 0x0210;
                self.cpu.cx = self.cpu.cx & !0xFF | pci.last_bus() as u32;
                self.cpu.dx = u32::from_le_bytes(*b"PCI ");
            }
            0x02 | 0x03 => {
                let matches = |f: &Function| match function {
                    0x02 => f.read_dword(0x00) == id,
                    _ => f.read_dword(0x08) >> 8 == class,
                };
                let (bus, number, _) = pci
                    .all_functions()
                    .filter(|(_, _, f)| matches(f))
                    .nth(index)
                    .ok_or(NOT_FOUND)?;
                self.cpu.bx = self.cpu.bx & 0xFFFF_0000 | (bus as u32) << 8 | number as u32;
            }
            0x08..=0x0D => {
                let size = 1 << ((function - 0x08) % 3);
                let register = self.cpu.di & 0xFFFF;
                if !register.is_multiple_of(size) || register > 0xFF {
                    return Err(BAD_REGISTER);
                }
                let [number, bus, ..] = self.cpu.bx.to_le_bytes();
                let mut bytes = self.cpu.cx.to_le_bytes();
                for (i, byte) in bytes[..size as usize].iter_mut().enumerate() {
                    let register = register as u8 + i as u8;
                    if function < 0x0B {
                        *byte = pci.read_config(bus, number, register);
                    } else {
                        pci.write_config(bus, number, register, *byte);
                    }
                }
                self.cpu.cx = u32::from_le_bytes(bytes);
            }
            // Special cycle, which no device listens to
            0x06 if modern => {}
            0x0E if modern && !is_protected => {
                // ES:DI = size of the buffer and a far pointer to it. The answer is
                // the slots of the routing table.
                let table = crate::bios_tables::routing_entries(irqs, places, has_usb);
                let at = ((self.cpu.es as u32) << 4) + (self.cpu.di & 0xFFFF);
                let word = |at| u16::from_le_bytes([self.mem_read(at), self.mem_read(at + 1)]);
                let space = word(at) as usize;
                let buffer = ((word(at + 4) as u32) << 4) + word(at + 2) as u32;
                for (i, byte) in (table.len() as u16).to_le_bytes().into_iter().enumerate() {
                    self.mem_write(at + i as u32, byte);
                }
                if space < table.len() {
                    return Err(BUFFER_TOO_SMALL);
                }
                for (address, byte) in (buffer..).zip(table) {
                    self.mem_write(address, byte);
                }
                // No interrupt is for PCI alone.
                self.cpu.bx &= 0xFFFF_0000;
            }
            0x0F if modern => {
                // CL = pin (0Ah for A), CH = interrupt, BH = bus, BL = device. The
                // motherboards with one bus never looked at that.
                let [pin, irq, ..] = self.cpu.cx.to_le_bytes();
                let [device, bus, ..] = self.cpu.bx.to_le_bytes();
                let bus = if places.has_agp { bus } else { 0 };
                let register = match pin {
                    0x0A..=0x0D => places.irq_register_of(bus, device >> 3, pin - 0x0A),
                    _ => None,
                };
                let register = register.ok_or(SET_FAILED)?;
                if irq > 15 || irqs & 1 << irq == 0 {
                    return Err(SET_FAILED);
                }
                pci.write_config(0, places.isa_bridge, register, irq);
            }
            _ => return Err(UNSUPPORTED),
        }
        Ok(())
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::bus::AcceleratorType;
    use emu_core::cpu_8086::{CpuModel, Memory8086};
    use emu_core::pci::{CONFIG_ADDRESS, CONFIG_DATA};

    fn machine(model: CpuModel) -> PcCpu {
        let mut bus = PcBus::with_memory_kb(8192);
        bus.set_video_adapter_type(VideoAdapterType::Svga);
        PcCpu::with_model(bus, model)
    }

    #[test]
    fn the_bios_finds_devices() {
        let mut cpu = machine(CpuModel::Intel80486);
        cpu.cpu.ax = 0xB101;
        cpu.pci_bios();
        assert_eq!((cpu.cpu.ax, cpu.cpu.dx), (0x0001, 0x2049_4350));
        cpu.cpu.ax = 0xB102;
        (cpu.cpu.cx, cpu.cpu.dx, cpu.cpu.si) = (0x00B8, 0x1013, 0);
        cpu.pci_bios();
        assert_eq!(
            (cpu.cpu.ax >> 8, cpu.cpu.bx),
            (0, COMMON_PLACES.display as u32)
        );
        cpu.cpu.ax = 0xB10A;
        cpu.cpu.di = 0x10;
        cpu.pci_bios();
        assert_eq!(cpu.cpu.cx, 0xE000_0008);
        // There is only one
        cpu.cpu.ax = 0xB103;
        (cpu.cpu.cx, cpu.cpu.si) = (0x03_0000, 1);
        cpu.pci_bios();
        assert_eq!((cpu.cpu.ax >> 8, cpu.cpu.flags & 1), (0x86, 1));
    }

    #[test]
    fn a_386_has_no_pci() {
        let mut cpu = machine(CpuModel::Intel80386);
        cpu.cpu.ax = 0xB101;
        cpu.cpu.dx = 0;
        cpu.pci_bios();
        assert_eq!((cpu.cpu.dx, cpu.cpu.flags & 1), (0, 1));
        cpu.cpu.memory.io_write_dword(CONFIG_ADDRESS, 0x8000_0000);
        assert_eq!(cpu.cpu.memory.io_read_dword(CONFIG_DATA), !0);
    }

    #[test]
    fn the_display_memory_can_move() {
        let mut cpu = machine(CpuModel::IntelPentium);
        let bus = &mut cpu.cpu.memory;
        let config = 0x8000_0000 | (COMMON_PLACES.display as u32) << 8;
        bus.write(0xE000_0123, 0x55);
        bus.io_write_dword(CONFIG_ADDRESS, config | 0x10);
        assert_eq!(bus.io_read_dword(CONFIG_ADDRESS), config | 0x10);
        bus.io_write_dword(CONFIG_DATA, 0xC000_0000);
        assert_eq!(bus.read(0xC000_0123), 0x55);
        assert_eq!(bus.read(0xE000_0123), 0xFF);
        // Memory decoding off
        bus.io_write_dword(CONFIG_ADDRESS, config | 0x04);
        bus.io_write_word(CONFIG_DATA, 0x0001);
        assert_eq!(bus.read(0xC000_0123), 0xFF);
    }

    #[test]
    fn the_3d_card_is_on_the_bus() {
        for (card, id) in [
            (AcceleratorType::Voodoo, 0x0001_121A),
            (AcceleratorType::Voodoo2, 0x0002_121A),
        ] {
            let mut cpu = machine(CpuModel::IntelPentiumMMX);
            let config = 0x8000_0000 | (COMMON_PLACES.accelerator as u32) << 8;
            let bus = &mut cpu.cpu.memory;
            bus.io_write_dword(CONFIG_ADDRESS, config);
            assert_eq!(bus.io_read_dword(CONFIG_DATA), !0);
            bus.set_accelerator(card);
            bus.io_write_dword(CONFIG_ADDRESS, config);
            assert_eq!(bus.io_read_dword(CONFIG_DATA), id);
            // The BIOS has given it an address with 16 MB
            bus.io_write_dword(CONFIG_ADDRESS, config | 0x10);
            assert_eq!(bus.io_read_dword(CONFIG_DATA), ACCELERATOR_ADDRESS | 8);
            bus.io_write_dword(CONFIG_DATA, !0);
            assert_eq!(bus.io_read_dword(CONFIG_DATA), 0xFF00_0008);
            // It can move, and is not at the old address then
            bus.io_write_dword(CONFIG_DATA, 0xD000_0000);
            assert_eq!(bus.read(ACCELERATOR_ADDRESS), 0xFF);
            assert_ne!(bus.read(0xD000_0000) & 0x3F, 0);
            assert_eq!(bus.accelerator(), card);
        }
    }

    /// The card takes over the monitor when a program switches VGA off
    #[test]
    fn the_3d_card_shows_its_picture() {
        let mut cpu = machine(CpuModel::IntelPentiumMMX);
        let bus = &mut cpu.cpu.memory;
        bus.set_accelerator(AcceleratorType::Voodoo);
        let vga = bus.resolution();
        // initEnable: writes to the init registers and the FIFO
        bus.io_write_dword(
            CONFIG_ADDRESS,
            0x8000_0040 | (COMMON_PLACES.accelerator as u32) << 8,
        );
        bus.io_write_dword(CONFIG_DATA, 3);
        let mut write = |offset: u32, value: u32| {
            for (at, byte) in (ACCELERATOR_ADDRESS + offset..).zip(value.to_le_bytes()) {
                bus.write(at, byte);
            }
        };
        // fbiInit1 with 640 pixels per line and videoDimensions, then a pixel
        // in red. fbiInit0 switches the monitor over.
        write(0x214, 0xA << 4);
        write(0x20C, 480 << 16 | 639);
        write(0x40_0000 + 2048 * 2 + 4, 0xF800);
        write(0x210, 0x411);
        let mut pixels = Vec::new();
        assert_eq!(bus.render(&mut pixels), (640, 480));
        assert_eq!(bus.resolution(), (640, 480));
        assert_eq!(pixels[640 * 2 + 2], 0xFFFF_0000);
        assert_eq!(pixels[640 * 2 + 3], 0xFF00_0000);
        // Back to the video adapter with a reset
        bus.reset();
        assert_eq!(bus.resolution(), vga);
        assert_eq!(bus.accelerator(), AcceleratorType::Voodoo);
    }
}

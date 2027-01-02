//! The chips of the machine, and where they are
//!
//! | address | |
//! |---------|---|
//! | 0 | memory, up to 2 GB |
//! | 80000000h | the memory of the devices on PCI Express |
//! | E0000000h | the configuration of PCI Express |
//! | FEC00000h | I/O APIC |
//! | FEE00000h | the local APICs, in the hypervisor |
//! | the last 4 MB below 4 GB | the settings of the firmware in flash, then the firmware |
//! | 4 GB | the rest of the memory |
//!
//! References: EDK2 (BSD-2-Clause-Patent), OvmfPkg: Library/PlatformInitLib/Platform.c and
//! Include/IndustryStandard/Q35MchIch9.h, for what the firmware looks for; Intel 3 Series
//! Chipset (316966) and I/O Controller Hub 9 (316972) data sheets, for the two parts of the
//! chipset.

use crate::tables;
use emu_core::disk_storage::DiskStorage;
use emu_core::flash_28f::Flash28f;
use emu_core::fw_cfg::{self, FwCfg};
use emu_core::i82574::I82574;
use emu_core::io_apic::{self, IoApic};
use emu_core::net::{MacAddress, NetworkLink};
use emu_core::nvme::Nvme;
use emu_core::optical::Disc;
use emu_core::pci::{self, function_number, Function, Identity, PciBus};
use emu_core::pci_device::{DeviceMemory, Master, PciDevice, Windows};
use emu_core::pic_8259::DualPic8259;
use emu_core::piix4_power::PowerManagement;
use emu_core::pit_8254::Pit8254;
use emu_core::rtc_mc146818::{Mc146818, RtcDateTime};
use emu_core::uart_8250::{Uart8250, UartModel};
use emu_core::usb::cdrom::{UsbCdrom, UsbDrive};
use emu_core::usb::keyboard::{Keyboard, UsbKeyboard};
use emu_core::usb::tablet::{Tablet, UsbTablet};
use emu_core::usb::xhci::{self, Sockets, Xhci};
use emu_hypervisor::{Devices, Machine, Message};
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

/// Memory below 4 GB. The rest is above.
pub const LOW_MEMORY: u64 = 2 << 30;
/// Where the devices are in the memory and in the ports: as in the firmware
pub const DEVICES: u32 = 0x8000_0000;
pub const DEVICE_PORTS: u16 = 0x6000;
pub const EXPRESS: u64 = 0xE000_0000;
pub const EXPRESS_SIZE: u64 = 256 << 20;
pub const IO_APIC: u64 = 0xFEC0_0000;
/// The network card of each machine has the same address. They never meet, as each has a
/// network of its own.
const CARD_ADDRESS: MacAddress = MacAddress([0x02, 0x48, 0x45, 0x4D, 0x55, 0x01]);
/// How often to look for frames in nanoseconds, as that asks the host
const NETWORK_PACE: u64 = 100_000;

/// Messages to the processors
const MESSAGES: std::ops::Range<u64> = 0xFEE0_0000..0xFEF0_0000;
const END_OF_FIRMWARE: u64 = 1 << 32;

pub const SERIAL: u16 = 0x3F8;
pub const POWER: u16 = 0x600;
pub const POWER_LINE: u8 = 9;
/// The register that starts the machine over
pub const RESET: u16 = 0xCF9;
pub const RESET_VALUE: u8 = 6;
const FIRMWARE_CONFIGURATION: u16 = 0x510;
pub const CENTURY: u8 = 0x32;

const BRIDGE: u8 = function_number(0x1F, 0);
const DISK: u8 = function_number(1, 0);
const USB: u8 = function_number(2, 0);
const NETWORK: u8 = function_number(3, 0);

/// The blocks of the flash, as the firmware has been built for
const FLASH_BLOCK: usize = 4096;

/// Text that nobody has taken. What comes after it is lost.
const MOST_TEXT: usize = 0x1_0000;

const PICTURE: &str = "etc/ramfb";
const PICTURE_SIZE: usize = 28;

/// What the machine is made of, apart from its processors and its memory
#[derive(Default)]
pub struct Parts {
    /// What the firmware has saved ([`Computer::changed_variables`](crate::Computer::changed_variables)),
    /// or `None` for a new machine
    pub variables: Option<Vec<u8>>,
    pub disk: Option<Box<dyn DiskStorage + Send>>,
    pub disc: Option<Disc>,
    /// What the network card is plugged into
    pub network: Option<Box<dyn NetworkLink>>,
}

/// The USB controller and what is in its sockets
struct Usb {
    controller: Xhci,
    keyboard: UsbKeyboard,
    tablet: UsbTablet,
    drive: UsbCdrom,
}

impl Usb {
    fn split(&mut self) -> (&mut Xhci, Sockets<'_>) {
        let sockets = [
            Some(&mut self.keyboard as _),
            Some(&mut self.tablet as _),
            Some(&mut self.drive as _),
            None,
        ];
        (&mut self.controller, sockets)
    }
}

impl PciDevice for Usb {
    fn configured(&mut self, function: &Function) {
        self.controller.configured(function);
    }

    fn read_region(&self, _region: usize, offset: u32, data: &mut [u8]) {
        self.controller.read(offset, data);
    }

    fn write_region(&mut self, _region: usize, offset: u32, data: &[u8], memory: Master) {
        let (controller, mut sockets) = self.split();
        controller.write(offset, data, memory, &mut sockets);
    }

    fn advance(&mut self, ns: u64, memory: Master) {
        self.drive.class.advance(ns);
        let (controller, mut sockets) = self.split();
        controller.advance(ns, memory, &mut sockets);
    }
}

/// A picture in the memory: where, and its size in pixels of 32 bits
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct PicturePlace {
    pub address: u64,
    pub width: u32,
    pub height: u32,
    pub stride: u32,
}

pub struct Board {
    /// The size of the firmware, which is right after the flash
    firmware_size: u64,
    flash: Flash28f,
    configuration: FwCfg,
    serial: Uart8250,
    io_apic: IoApic,
    /// Connected to nothing, as all interrupts go through the I/O APIC. Linux uses the timer
    /// only where it finds these chips, and it needs the timer when it could not measure the
    /// clock of the processor, as on a busy host.
    old_interrupts: DualPic8259,
    timer: Pit8254,
    clock: Mc146818,
    power: PowerManagement,
    pci: PciBus,
    windows: Windows<u8>,
    disk: Option<Nvme>,
    usb: Usb,
    network: I82574,
    /// What the cable has not been looked at for
    network_ns: u64,
    /// When the machine was turned on, and what the clocks have counted since
    start: Instant,
    now_ns: u64,
    ticks: u64,
    is_reset: bool,
    /// What the guest has sent to the serial port
    text: Vec<u8>,
}

fn function(vendor: u16, device: u16, class: u32) -> Function {
    Function::new(Identity {
        vendor,
        device,
        class,
        revision: 0,
    })
}

/// The bus with the two parts of the chipset that the firmware knows the machine by. What it
/// sets there is fixed here, so the registers only keep the values.
fn bus(disk: Option<&Nvme>, network: &I82574) -> PciBus {
    let mut host = function(0x8086, 0x29C0, 0x06_0000);
    // Where the configuration of PCI Express is
    host.set_writable(0x60, &[0xFF; 8]);
    let mut bridge = function(0x8086, 0x2918, 0x06_0100).multifunction();
    bridge.set_writable(0x04, &[0x03]);
    // Where the power management is, and the root complex
    bridge.set(0x40, &[1, 0, 0, 0]);
    bridge.set_writable(0x40, &[0x80, 0xFF]);
    bridge.set_writable(0x44, &[0x87]);
    bridge.set_writable(0xF0, &[0x01, 0xC0, 0xFF, 0xFF]);
    let mut functions = vec![
        (0, host),
        (USB, xhci::pci_function(0x1234, 3)),
        (NETWORK, network.function()),
        (BRIDGE, bridge),
    ];
    functions.extend(disk.map(|disk| (DISK, disk.function(2))));
    PciBus::new(functions)
}

impl Board {
    /// `memory` in bytes. `flash` has the settings of the firmware.
    pub fn new(
        parts: Parts,
        flash: Vec<u8>,
        firmware_size: u64,
        processors: u32,
        memory: u64,
    ) -> Self {
        let mut configuration = FwCfg::default();
        for key in [fw_cfg::PROCESSORS, fw_cfg::MOST_PROCESSORS] {
            configuration.set(key, (processors as u16).to_le_bytes().to_vec());
        }
        let ranges = memory_ranges(memory);
        let mut map = Vec::new();
        for (address, length) in ranges {
            map.extend(address.to_le_bytes());
            map.extend(length.to_le_bytes());
            map.extend(1u32.to_le_bytes());
        }
        configuration.add_file("etc/e820", map);
        // No room for devices above 4 GB, so that all of it is where the tables say
        configuration.add_file("opt/ovmf/X-PciMmio64Mb", b"0".to_vec());
        configuration.add_writable_file(PICTURE, PICTURE_SIZE);
        tables::add_to(&mut configuration, processors);

        let maker = 0x1234;
        let disk = parts.disk.map(|disk| Nvme::new(maker, "HEMU0001", disk));
        let mut drive = UsbDrive::default();
        drive.drive().set_disc(parts.disc);
        let mut network = I82574::new(CARD_ADDRESS);
        if let Some(link) = parts.network {
            network.connect(link);
        }
        let mut board = Self {
            firmware_size,
            flash: Flash28f::new(flash, FLASH_BLOCK),
            configuration,
            serial: Uart8250::new(UartModel::Ns16550A),
            io_apic: IoApic::new(),
            old_interrupts: DualPic8259::new(),
            timer: Pit8254::new(),
            clock: Mc146818::new(RtcDateTime::now()),
            power: PowerManagement::default(),
            pci: bus(disk.as_ref(), &network),
            windows: Windows::default(),
            disk,
            usb: Usb {
                controller: Xhci::new(),
                keyboard: UsbKeyboard::new(Keyboard::default()),
                tablet: UsbTablet::new(Tablet::default()),
                drive: UsbCdrom::new(drive),
            },
            network,
            network_ns: 0,
            start: Instant::now(),
            now_ns: 0,
            ticks: 0,
            is_reset: false,
            text: Vec::new(),
        };
        board.reset();
        board
    }

    /// The machine starts over, or is turned on.
    pub fn reset(&mut self) {
        self.flash.reset();
        self.configuration.reset();
        self.serial = Uart8250::new(UartModel::Ns16550A);
        self.io_apic = IoApic::new();
        self.old_interrupts.reset();
        self.timer = Pit8254::new();
        self.timer.set_gate(0, true);
        self.timer.set_gate(2, false);
        self.clock = Mc146818::new(RtcDateTime::now());
        self.clock.set_century_register(Some(CENTURY.into()));
        self.power = PowerManagement::default();
        // There is no mode without ACPI.
        self.power.set_enabled(true);
        if let Some(disk) = &mut self.disk {
            disk.reset();
        }
        self.network.reset();
        self.network_ns = 0;
        self.pci = bus(self.disk.as_ref(), &self.network);
        self.windows = Windows::default();
        let (controller, sockets) = self.usb.split();
        *controller = Xhci::new();
        for device in sockets.into_iter().flatten() {
            device.reset();
        }
        self.start = Instant::now();
        (self.now_ns, self.ticks) = (0, 0);
        self.is_reset = false;
    }

    /// The machine stood still, so its clocks go on from where they were.
    pub fn resume(&mut self) {
        let now = Instant::now();
        let before = std::time::Duration::from_nanos(self.now_ns);
        self.start = now.checked_sub(before).unwrap_or(now);
    }

    /// Press the power button for a moment. Returns false, and does nothing, if no system
    /// has asked for it: a real PC would go off at once then, and lose what is not saved.
    pub fn press_power_button(&mut self) -> bool {
        let is_heard = self.hears_power_button();
        if is_heard {
            self.power.press_power_button();
        }
        is_heard
    }

    pub fn hears_power_button(&self) -> bool {
        self.power.hears_power_button()
    }

    pub fn is_off(&self) -> bool {
        self.power.is_off()
    }

    /// Whether software has started the machine over
    pub fn is_reset(&self) -> bool {
        self.is_reset
    }

    pub fn keyboard(&mut self) -> &mut Keyboard {
        &mut self.usb.keyboard.class
    }

    pub fn tablet(&mut self) -> &mut Tablet {
        &mut self.usb.tablet.class
    }

    pub fn set_disc(&mut self, disc: Option<Disc>) {
        self.usb.drive.class.drive().set_disc(disc);
    }

    pub fn take_disc(&mut self) -> Option<Disc> {
        self.usb.drive.class.drive().take_disc()
    }

    pub fn flash(&mut self) -> &mut Flash28f {
        &mut self.flash
    }

    pub fn take_text(&mut self) -> Vec<u8> {
        std::mem::take(&mut self.text)
    }

    /// Where the guest has put its picture
    pub fn picture(&self) -> Option<PicturePlace> {
        let data = self.configuration.file(PICTURE)?;
        let dword = |at: usize| u32::from_be_bytes(std::array::from_fn(|i| data[at + i]));
        let address = u64::from(dword(0)) << 32 | u64::from(dword(4));
        let place = PicturePlace {
            address,
            width: dword(16),
            height: dword(20),
            stride: dword(24),
        };
        // 32 bits for a pixel: unused, red, green, blue
        let is_known = data[8..12] == *b"42RX";
        let fits = (1..=8192).contains(&place.width)
            && (1..=8192).contains(&place.height)
            && (place.width * 4..=65536).contains(&place.stride);
        (is_known && fits).then_some(place)
    }

    fn device(&mut self, number: u8) -> Option<&mut dyn PciDevice> {
        match number {
            USB => Some(&mut self.usb),
            DISK => Some(self.disk.as_mut()?),
            NETWORK => Some(&mut self.network),
            _ => None,
        }
    }

    /// Let a device work, with the memory if it may use it.
    fn with_device(
        &mut self,
        machine: &Machine,
        number: u8,
        work: impl FnOnce(&mut dyn PciDevice, Master),
    ) {
        let function = self.pci.function(number);
        let is_master = function.is_some_and(Function::is_bus_master);
        let mut memory = BoardMemory(machine);
        if let Some(device) = self.device(number) {
            work(device, is_master.then_some(&mut memory));
        }
    }

    /// Software has written to the configuration of a device.
    fn configured(&mut self, machine: &Machine) {
        let devices = [DISK, USB, NETWORK];
        let names = devices.iter().map(|number| (0, *number, *number));
        self.windows = Windows::new(&self.pci, names);
        for number in devices {
            let Some(function) = self.pci.function(number).cloned() else {
                continue;
            };
            self.with_device(machine, number, |device, memory| {
                device.configured(&function);
                device.advance(0, memory);
            });
        }
    }

    /// Bring the clocks up to now.
    fn catch_up(&mut self, machine: &Machine) {
        let now_ns = self.start.elapsed().as_nanos() as u64;
        let passed = now_ns - std::mem::replace(&mut self.now_ns, now_ns);
        self.serial.advance(passed);
        self.clock.advance(passed);
        self.power.set_time(now_ns);
        self.with_device(machine, USB, |usb, memory| usb.advance(passed, memory));
        self.network_ns += passed;
        if self.network_ns >= NETWORK_PACE {
            let passed = std::mem::take(&mut self.network_ns);
            self.with_device(machine, NETWORK, |card, memory| {
                card.advance(passed, memory)
            });
        }
        let ticks = (u128::from(now_ns) * 1_193_182 / 1_000_000_000) as u64;
        let passed = ticks - std::mem::replace(&mut self.ticks, ticks);
        let [timer, ..] = self.timer.tick(passed as u32);
        if timer > 0 {
            self.io_apic.set_line(2, true, |m| send(machine, m));
            self.io_apic.set_line(2, false, |m| send(machine, m));
        }
    }

    /// Pass the interrupts of the chips on.
    fn finish(&mut self, machine: &Machine) {
        while let Some(byte) = self.serial.take_transmitted() {
            if self.text.len() < MOST_TEXT {
                self.text.push(byte);
            }
        }
        for (line, is_up) in [
            (4, self.serial.interrupt()),
            (8, self.clock.irq()),
            (POWER_LINE.into(), self.power.irq()),
        ] {
            self.io_apic.set_line(line, is_up, |m| send(machine, m));
        }
    }

    fn read_port(&mut self, port: u16, data: &mut [u8]) {
        const LAST: u16 = FIRMWARE_CONFIGURATION + fw_cfg::PORTS - 1;
        match port {
            pci::CONFIG_ADDRESS if data.len() == 4 => {
                return data.copy_from_slice(&self.pci.address().to_le_bytes());
            }
            FIRMWARE_CONFIGURATION..=LAST => {
                return self.configuration.read(port - FIRMWARE_CONFIGURATION, data);
            }
            _ => {}
        }
        for (port, byte) in (port..).zip(data) {
            *byte = match port {
                0x20 | 0x21 | 0xA0 | 0xA1 => self.old_interrupts.io_read(port),
                0x40..0x44 => self.timer.read(port as u8 & 3),
                0x61 => (self.timer.gate(2) as u8) | (self.timer.out(2) as u8) << 5,
                0x71 => self.clock.read_data(),
                // The address line 20 is always on.
                0x92 => 2,
                SERIAL..0x400 => self.serial.read(port as u8 & 7),
                pci::CONFIG_DATA..0xD00 => self.pci.read_data(port),
                POWER..0x640 => self.power.read(port - POWER, u32::MAX),
                _ => 0xFF,
            };
        }
    }

    fn write_port(&mut self, port: u16, data: &[u8], machine: &Machine) {
        const LAST: u16 = FIRMWARE_CONFIGURATION + fw_cfg::PORTS - 1;
        match (port, data) {
            (pci::CONFIG_ADDRESS, &[a, b, c, d]) => {
                return self.pci.set_address(u32::from_le_bytes([a, b, c, d]));
            }
            (FIRMWARE_CONFIGURATION..=LAST, _) => {
                let offset = port - FIRMWARE_CONFIGURATION;
                let memory = &mut BoardMemory(machine);
                return self.configuration.write(offset, data, memory);
            }
            (RESET, [v]) => {
                self.is_reset |= v & 4 != 0;
                return;
            }
            _ => {}
        }
        for (port, byte) in (port..).zip(data) {
            match port {
                0x20 | 0x21 | 0xA0 | 0xA1 => self.old_interrupts.io_write(port, *byte),
                0x40..0x44 => self.timer.write(port as u8 & 3, *byte),
                0x61 => self.timer.set_gate(2, byte & 1 != 0),
                0x70 => self.clock.write_index(*byte),
                0x71 => self.clock.write_data(*byte),
                SERIAL..0x400 => self.serial.write(port as u8 & 7, *byte),
                POWER..0x640 => self.power.write(port - POWER, *byte),
                pci::CONFIG_DATA..0xD00 => self.pci.write_data(port, *byte),
                _ => {}
            }
        }
        if (pci::CONFIG_DATA..0xD00).contains(&port) {
            self.configured(machine);
        }
    }

    /// The offset in the flash, which is right before the firmware
    fn flash_offset(&self, address: u64) -> Option<usize> {
        let end = END_OF_FIRMWARE - self.firmware_size;
        let start = end - self.flash.contents().len() as u64;
        (start..end)
            .contains(&address)
            .then(|| (address - start) as usize)
    }

    fn read_memory(&mut self, address: u64, data: &mut [u8]) {
        data.fill(0xFF);
        if let Some(offset) = express(address) {
            self.pci.read_express(offset, data);
        } else if let Some(offset) = self.flash_offset(address) {
            self.flash.read(offset, data);
        } else if let Some((number, region, offset)) = self.windows.at_memory(address, data.len()) {
            if let Some(device) = self.device(number) {
                device.read_region(region, offset, data);
            }
        } else if (IO_APIC..IO_APIC + 0x1000).contains(&address) && data.len() == 4 {
            let value = self.io_apic.read((address - IO_APIC) as u32);
            data.copy_from_slice(&value.to_le_bytes());
        }
    }

    fn write_memory(&mut self, address: u64, data: &[u8], machine: &Machine) {
        if let Some(offset) = express(address) {
            self.pci.write_express(offset, data);
            self.configured(machine);
        } else if let Some(offset) = self.flash_offset(address) {
            for (offset, byte) in (offset..).zip(data) {
                self.flash.write(offset, *byte);
            }
        } else if let Some((number, region, offset)) = self.windows.at_memory(address, data.len()) {
            self.with_device(machine, number, |device, memory| {
                device.write_region(region, offset, data, memory);
            });
        } else if let (IO_APIC..0xFEC0_1000, Ok(value)) = (address, data.try_into()) {
            self.write_io_apic((address - IO_APIC) as u32, value, machine);
        }
    }

    fn write_io_apic(&mut self, offset: u32, value: [u8; 4], machine: &Machine) {
        let before = self.io_apic.messages();
        let mut sent = Vec::new();
        let value = u32::from_le_bytes(value);
        self.io_apic
            .write(offset, value, |message| sent.push(message));
        // The hypervisor has to know the line before its first interrupt.
        let messages = self.io_apic.messages();
        if messages != before {
            let messages = messages.map(|message| message.map(convert));
            if let Err(problem) = machine.set_lines(&messages) {
                emu_core::logging::log(
                    emu_core::logging::LogCategory::Interrupts,
                    emu_core::logging::LogLevel::Error,
                    || problem,
                );
            }
        }
        sent.into_iter().for_each(|message| send(machine, message));
    }
}

/// The memory of the machine: addresses and lengths
pub fn memory_ranges(size: u64) -> Vec<(u64, u64)> {
    let low = size.min(LOW_MEMORY);
    let mut ranges = vec![(0, low)];
    if size > low {
        ranges.push((1 << 32, size - low));
    }
    ranges
}

/// The offset in the configuration of PCI Express
fn express(address: u64) -> Option<u32> {
    let offset = address.checked_sub(EXPRESS)?;
    (offset < EXPRESS_SIZE).then_some(offset as u32)
}

fn convert(message: io_apic::Message) -> Message {
    let io_apic::Message { address, data } = message;
    Message { address, data }
}

/// A message that the hypervisor refuses names no processor, so it is lost as on a real bus.
fn send(machine: &Machine, message: io_apic::Message) {
    let _ = machine.interrupt(convert(message));
}

/// The memory as a device sees it
struct BoardMemory<'a>(&'a Machine);

impl DeviceMemory for BoardMemory<'_> {
    fn read_memory(&mut self, address: u64, data: &mut [u8]) {
        if !self.0.memory().read(address, data) {
            data.fill(0xFF);
        }
    }

    fn write_memory(&mut self, address: u64, data: &[u8]) {
        match data.try_into() {
            Ok(data) if MESSAGES.contains(&address) => {
                let data = u32::from_le_bytes(data);
                let _ = self.0.interrupt(Message { address, data });
            }
            _ => {
                // Where there is no memory, it is lost.
                let _ = self.0.memory().write(address, data);
            }
        }
    }
}

pub fn lock(board: &Mutex<Board>) -> MutexGuard<'_, Board> {
    board.lock().unwrap_or_else(PoisonError::into_inner)
}

/// What the processors reach: the board, and the machine that they are in
pub struct Reach {
    pub machine: Machine,
    pub board: Arc<Mutex<Board>>,
}

impl Reach {
    /// Use the chips as they are now, and then pass their interrupts on.
    pub fn with<T>(&self, work: impl FnOnce(&mut Board) -> T) -> T {
        let mut board = lock(&self.board);
        board.catch_up(&self.machine);
        let result = work(&mut board);
        board.finish(&self.machine);
        result
    }
}

impl Devices for Reach {
    fn read_port(&self, port: u16, data: &mut [u8]) {
        self.with(|board| board.read_port(port, data));
    }

    fn write_port(&self, port: u16, data: &[u8]) {
        self.with(|board| board.write_port(port, data, &self.machine));
    }

    fn read_memory(&self, address: u64, data: &mut [u8]) {
        self.with(|board| board.read_memory(address, data));
    }

    fn write_memory(&self, address: u64, data: &[u8]) {
        self.with(|board| board.write_memory(address, data, &self.machine));
    }

    fn interrupt_done(&self, vector: u8) {
        self.with(|board| {
            let machine = &self.machine;
            board.io_apic.end_of_interrupt(vector, |m| send(machine, m));
        });
    }
}

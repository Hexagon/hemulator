//! The USB controller of the PIIX3 and PIIX4, with a mouse in the first socket
//!
//! It is in the machine only when something is plugged in, so that systems which were
//! installed without it find the hardware that they know. The BIOS has no functions for
//! USB: DOS needs a driver, and so does the setup of older systems.

use emu_core::pci_device::{Master, PciDevice};
use emu_core::usb::mouse::UsbMouse;
use emu_core::usb::uhci::Uhci;
use emu_core::usb::UsbDevice;
use serde::{Deserialize, Serialize};

/// The interrupt pin of the controller, pin D, as [`PciDevice::interrupts`] has it
const PIN: u8 = 1 << 3;

#[derive(Debug, Clone, Default, Serialize, Deserialize)]
pub(crate) struct Usb {
    controller: Uhci,
    pub mouse: UsbMouse,
}

impl Usb {
    pub fn reset(&mut self) {
        self.controller = Uhci::default();
        self.mouse.reset();
    }

    /// Whether what a save state has can be true
    pub fn is_valid(&self) -> bool {
        self.controller.is_valid()
    }
}

impl PciDevice for Usb {
    fn read_ports(&mut self, _region: usize, offset: u32, data: &mut [u8]) {
        let sockets = [Some(&mut self.mouse as _), None];
        self.controller.read(offset, data, &sockets);
    }

    fn write_ports(&mut self, _region: usize, offset: u32, data: &[u8], _memory: Master) {
        let mut sockets = [Some(&mut self.mouse as _), None];
        self.controller.write(offset, data, &mut sockets);
    }

    fn advance(&mut self, ns: u64, memory: Master) {
        let mut sockets = [Some(&mut self.mouse as _), None];
        self.controller.advance(ns, memory, &mut sockets);
    }

    fn interrupts(&self) -> u8 {
        if self.controller.interrupt() {
            PIN
        } else {
            0
        }
    }
}

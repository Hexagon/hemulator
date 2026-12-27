//! PC serial ports (COM1-COM4)
//!
//! Board glue around the core [`Uart8250`]: the I/O base address, the IRQ
//! line gated by OUT2 (as on the IBM Asynchronous Communications Adapter)
//! and the device plugged into the connector.
//!
//! # References
//! - IBM PC/AT Technical Reference, "Serial/Parallel Adapter"
//! - Ralf Brown's Interrupt List, INT 14h

use emu_core::modem::Modem;
use emu_core::serial_mouse::{SerialMouse, SerialMouseModel};
use emu_core::uart_8250::{SerialDevice, Uart8250, UartModel};

/// Device plugged into a serial port
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub enum SerialAttachment {
    /// Nothing connected (the receive line stays idle)
    None,
    /// Microsoft / Logitech serial mouse
    Mouse(SerialMouse),
    /// A modem with its telephone line
    Modem(Box<Modem>),
}

impl SerialAttachment {
    fn device(&mut self) -> Option<&mut dyn SerialDevice> {
        match self {
            SerialAttachment::None => None,
            SerialAttachment::Mouse(m) => Some(m),
            SerialAttachment::Modem(m) => Some(m.as_mut()),
        }
    }
}

/// One COM port: UART, base address, IRQ and attached device
#[derive(Debug, serde::Serialize, serde::Deserialize)]
pub struct SerialPort {
    pub uart: Uart8250,
    pub base: u16,
    pub irq: u8,
    pub device: SerialAttachment,
}

impl SerialPort {
    pub fn new(base: u16, irq: u8) -> Self {
        Self {
            uart: Uart8250::new(UartModel::Ns16550A),
            base,
            irq,
            device: SerialAttachment::None,
        }
    }

    /// Whether `port` is one of this UART's eight registers
    pub fn handles_port(&self, port: u16) -> bool {
        port.wrapping_sub(self.base) < 8
    }

    pub fn io_read(&mut self, port: u16) -> u8 {
        self.uart.read((port - self.base) as u8)
    }

    pub fn io_write(&mut self, port: u16, value: u8) {
        self.uart.write((port - self.base) as u8, value);
        self.sync_device();
    }

    /// The IRQ line: INTR reaches the bus only while OUT2 is set
    pub fn irq_line(&self) -> bool {
        self.uart.interrupt() && self.uart.out2()
    }

    pub fn reset(&mut self) {
        self.uart.reset();
        // The host dropped DTR/RTS; tell the device so it powers down.
        self.sync_device();
        if let Some(dev) = self.device.device() {
            dev.modem_control(false, false);
        }
    }

    /// Pass control line changes and transmitted characters to the device
    fn sync_device(&mut self) {
        while let Some((dtr, rts)) = self.uart.take_control_change() {
            if let Some(dev) = self.device.device() {
                dev.modem_control(dtr, rts);
            }
        }
        while let Some(byte) = self.uart.take_transmitted() {
            if let Some(dev) = self.device.device() {
                dev.receive(byte);
            }
        }
    }

    /// Advance the line by `ns` nanoseconds
    pub fn advance(&mut self, ns: u64) {
        self.uart.advance(ns);
        self.sync_device();
        let Some(dev) = self.device.device() else {
            return;
        };
        dev.advance(ns);
        let (cts, dsr, ri, dcd) = dev.modem_status();
        if self.uart.wire_idle() {
            if let Some(byte) = dev.poll() {
                self.uart.receive(byte);
            }
        }
        self.uart.set_modem_inputs(cts, dsr, ri, dcd);
    }

    /// Plug a serial mouse into this port
    pub fn attach_mouse(&mut self, model: SerialMouseModel) {
        let mut mouse = SerialMouse::new(model);
        mouse.modem_control(self.uart.dtr(), self.uart.rts());
        self.device = SerialAttachment::Mouse(mouse);
    }

    /// Take out what is in this port
    pub fn detach(&mut self) {
        self.device = SerialAttachment::None;
    }

    pub fn mouse_mut(&mut self) -> Option<&mut SerialMouse> {
        match &mut self.device {
            SerialAttachment::Mouse(m) => Some(m),
            _ => None,
        }
    }

    /// Plug a modem into this port, or take it out
    pub fn attach_modem(&mut self, modem: Option<Modem>) {
        self.device = match modem {
            Some(mut modem) => {
                modem.modem_control(self.uart.dtr(), self.uart.rts());
                SerialAttachment::Modem(Box::new(modem))
            }
            None => SerialAttachment::None,
        };
    }

    pub fn modem_mut(&mut self) -> Option<&mut Modem> {
        match &mut self.device {
            SerialAttachment::Modem(m) => Some(m),
            _ => None,
        }
    }
}
